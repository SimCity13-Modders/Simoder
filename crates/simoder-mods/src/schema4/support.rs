#![forbid(unsafe_code)]

//! Shared Schema 4 rule plumbing: safe-path/identifier checks, TOML/strict-file reading, retail
//! name keys, error location labels, and the no-container scan.

use std::fs;
use std::io::Read as _;
use std::path::Path;

use walkdir::WalkDir;

use crate::{assets, config};

use super::*;
pub(super) fn validate_asset_path(
    location: &str,
    field: &str,
    path: &str,
) -> Result<String, Schema4Error> {
    let field_location = format!("{location}:{field}");
    let trimmed = path.trim();
    let absolute = trimmed.starts_with('/')
        || trimmed.contains('\\')
        || trimmed.contains(':')
        || trimmed.is_empty()
        || trimmed.len() > MAX_ASSET_PATH_LEN;
    let parent = trimmed
        .split('/')
        .any(|segment| segment == ".." || segment == ".");
    let allowed = trimmed.chars().all(|character| {
        character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_' | '/')
    });
    if absolute || parent || !allowed {
        return Err(Schema4Error::new(
            RuleId::UnsafePath,
            field_location,
            format!(
                "asset path '{trimmed}' must be a relative path of [A-Za-z0-9._/-] without '..' \
                 or separators"
            ),
        ));
    }
    Ok(trimmed.to_string())
}

pub(super) fn role_error(location: &str, error: RoleLookupError) -> Schema4Error {
    match error {
        RoleLookupError::Unknown(unknown) => {
            Schema4Error::new(RuleId::UnknownRole, location, unknown.to_string())
        }
        RoleLookupError::WrongKind { .. } => {
            Schema4Error::new(RuleId::RoleKindMismatch, location, error.to_string())
        }
    }
}

pub(super) fn is_safe_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= config::MAX_FIELD_LEN
        && value != "."
        && value != ".."
        && value.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_')
        })
}

pub(super) fn parse_toml<T: serde::de::DeserializeOwned>(
    text: &str,
    location: &str,
) -> Result<T, Schema4Error> {
    toml::from_str(text).map_err(|error| {
        let message = error.to_string();
        let rule = if message.contains("unknown field") {
            RuleId::UnknownField
        } else {
            RuleId::InvalidManifest
        };
        Schema4Error::new(rule, location, message)
    })
}

pub(super) fn read_strict_text(directory: &Path, file_name: &str) -> Result<String, Schema4Error> {
    let path = directory.join(file_name);
    let metadata = fs::symlink_metadata(&path).map_err(|error| {
        Schema4Error::new(
            RuleId::Io,
            file_name,
            format!("{}: {error}", path.display()),
        )
    })?;
    if !metadata.is_file() {
        return Err(Schema4Error::new(
            RuleId::InvalidManifest,
            file_name,
            "is not a regular file",
        ));
    }
    if metadata.len() > config::MAX_MANIFEST_BYTES as u64 {
        return Err(Schema4Error::new(
            RuleId::InvalidManifest,
            file_name,
            format!("exceeds {} bytes", config::MAX_MANIFEST_BYTES),
        ));
    }
    assets::reject_reparse_or_symlink(&path)
        .map_err(|error| Schema4Error::new(RuleId::UnsafePath, file_name, error.to_string()))?;
    let mut text = String::new();
    fs::File::open(&path)
        .and_then(|mut file| file.read_to_string(&mut text).map(|_| ()))
        .map_err(|error| Schema4Error::new(RuleId::Io, file_name, error.to_string()))?;
    Ok(text)
}

/// Keep an error's detail but attribute it to the file the caller was parsing.
pub(super) fn relocate(error: Schema4Error, location: &str) -> Schema4Error {
    if error.location() == config::REGION_FORMAT_REGION_FILE_NAME
        || error.location() == config::REGION_FORMAT_CITY_FILE_NAME
        || error.location() == config::REGION_FORMAT_ROUTES_FILE_NAME
    {
        Schema4Error::new(error.rule(), location, error.message())
    } else {
        error
    }
}

pub(super) fn region_folder_label(region: &str) -> String {
    format!("{}/{region}", config::REGION_FORMAT_REGIONS_DIR_NAME)
}

pub(super) fn region_file_label(region: &str) -> String {
    format!(
        "{}/{region}/{}",
        config::REGION_FORMAT_REGIONS_DIR_NAME,
        config::REGION_FORMAT_REGION_FILE_NAME
    )
}

/// Scan the whole mod folder for forbidden containers, DBPF magic and authored EGB states.
///
/// Any `*.package`, `*.scmod` file or any file starting with the `DBPF` magic is refused with
/// [`RuleId::DisallowedContainer`]; any `*.egb` file (for example `region.egb` or
/// `city.egb`) is refused with [`RuleId::DisallowedEgb`]. EGB is synthesized from the schema-4
/// declarations, so an authored state file is never accepted, ignored or silently replaced. The
/// walk is deterministic (file-name sorted) and rejects symlinks/reparse points.
pub(super) fn scan_disallowed_containers(mod_directory: &Path) -> Result<(), Schema4Error> {
    for entry in WalkDir::new(mod_directory)
        .follow_links(false)
        .sort_by_file_name()
    {
        let entry = entry.map_err(|error| {
            Schema4Error::new(
                RuleId::Io,
                mod_directory.display().to_string(),
                error.to_string(),
            )
        })?;
        if entry.file_type().is_symlink() {
            return Err(Schema4Error::new(
                RuleId::UnsafePath,
                relative_label(mod_directory, entry.path()),
                "symlinks/reparse points are not allowed in a mod",
            ));
        }
        if !entry.file_type().is_file() {
            continue;
        }
        let relative = relative_label(mod_directory, entry.path());
        let lowered = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if lowered.ends_with(".egb") {
            return Err(Schema4Error::new(
                RuleId::DisallowedEgb,
                relative,
                format!(
                    "file '{}' is an authored EcoGame state (`*.egb`); Schema 4 mods never ship \
                     EGB — state is synthesized from the declared region, cities, rasters and \
                     routes, and a present `.egb` is rejected (no fallback or silent ignore)",
                    entry.file_name().to_string_lossy()
                ),
            ));
        }
        if lowered.ends_with(".package") || lowered.ends_with(".scmod") {
            return Err(Schema4Error::new(
                RuleId::DisallowedContainer,
                relative,
                format!(
                    "file '{}' is a `*.package`/`*.scmod` container; Schema 4 mods ship editable \
                     sources and synthesize the runtime DBPF in memory, never a container",
                    entry.file_name().to_string_lossy()
                ),
            ));
        }
        let mut head = [0_u8; 4];
        let read = fs::File::open(entry.path())
            .and_then(|mut file| file.read_exact(&mut head))
            .is_ok();
        if read && &head == b"DBPF" {
            return Err(Schema4Error::new(
                RuleId::DisallowedContainer,
                relative,
                "file carries the `DBPF` package magic; Schema 4 mods may not ship a DBPF container \
                 or a packaged payload",
            ));
        }
    }
    Ok(())
}

fn relative_label(mod_directory: &Path, path: &Path) -> String {
    path.strip_prefix(mod_directory)
        .unwrap_or(path)
        .components()
        .map(|component| component.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}
