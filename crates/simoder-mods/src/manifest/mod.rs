//! Schema 2 authoring and Schema 3 raw-resources `mod.toml` deserialization, validation,
//! and candidate stability fingerprinting.

mod authoring;
mod raw;

use std::fs::{self, File};
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Deserializer};
use simoder_core::{Digest, Sha256, Tgi, hex, parse_tgi};

use crate::{assets, config, types::*};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManifestProbe {
    schema_version: Option<i64>,
    contract: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct HexOrU32(pub(super) u32);

impl<'de> Deserialize<'de> for HexOrU32 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Int(i64),
            Str(String),
        }
        match Raw::deserialize(deserializer)? {
            Raw::Int(num) => u32::try_from(num)
                .map(Self)
                .map_err(|_| serde::de::Error::custom(format!("integer {num} out of u32 range"))),
            Raw::Str(text) => {
                let trimmed = text.trim();
                let digits = trimmed
                    .strip_prefix("0x")
                    .or_else(|| trimmed.strip_prefix("0X"))
                    .ok_or_else(|| {
                        serde::de::Error::custom(format!("hex string '{text}' must start with 0x"))
                    })?;
                if digits.is_empty() || digits.len() > 8 {
                    return Err(serde::de::Error::custom(format!(
                        "hex string '{text}' has invalid width"
                    )));
                }
                u32::from_str_radix(digits, 16)
                    .map(Self)
                    .map_err(|_| serde::de::Error::custom(format!("invalid hex '{text}'")))
            }
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub(super) enum TgiSpec {
    Text(String),
    Table {
        #[serde(rename = "type")]
        type_id: HexOrU32,
        group: HexOrU32,
        instance: HexOrU32,
    },
}

impl TgiSpec {
    pub(super) fn resolve(self) -> Result<Tgi, ModError> {
        match self {
            Self::Text(raw) => Ok(parse_tgi(&raw)?),
            Self::Table {
                type_id,
                group,
                instance,
            } => Ok(Tgi {
                type_id: type_id.0,
                group: group.0,
                instance: instance.0,
            }),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct MetadataDto {
    id: String,
    name: String,
    version: String,
    #[serde(default)]
    author: String,
    #[serde(default)]
    description: String,
}

impl MetadataDto {
    pub(super) fn into_manifest(self, allow_reserved_base: bool) -> Result<ModManifest, ModError> {
        check_bounded_non_empty(&self.id, "metadata.id", config::MAX_MOD_ID_LEN)?;
        if !is_valid_mod_id(&self.id) {
            return Err(ModError::InvalidModId(self.id));
        }
        if !allow_reserved_base && self.id == config::RESERVED_BASE_MOD_ID {
            return Err(ModError::ManifestValidation(format!(
                "reserved mod ID '{}' cannot be claimed by third-party mods",
                config::RESERVED_BASE_MOD_ID
            )));
        }
        if !allow_reserved_base && self.id == config::RESERVED_RENDERER_TOOL_OWNER {
            return Err(ModError::ManifestValidation(format!(
                "reserved mod ID '{}' cannot be claimed by third-party mods",
                config::RESERVED_RENDERER_TOOL_OWNER
            )));
        }
        if allow_reserved_base && self.id != config::RESERVED_BASE_MOD_ID {
            return Err(ModError::ManifestValidation(format!(
                "base mod manifest must declare reserved ID '{}', got '{}'",
                config::RESERVED_BASE_MOD_ID,
                self.id
            )));
        }
        check_bounded_non_empty(&self.name, "metadata.name", config::MAX_FIELD_LEN)?;
        check_bounded_non_empty(&self.version, "metadata.version", config::MAX_FIELD_LEN)?;
        check_bounded(&self.author, "metadata.author", config::MAX_FIELD_LEN)?;
        check_bounded(
            &self.description,
            "metadata.description",
            config::MAX_DESCRIPTION_LEN,
        )?;
        Ok(ModManifest {
            id: self.id,
            name: self.name,
            version: self.version,
            author: self.author,
            description: self.description,
        })
    }
}

pub(super) fn check_bounded_non_empty(
    value: &str,
    field: &str,
    max_len: usize,
) -> Result<(), ModError> {
    if value.is_empty() || value.len() > max_len {
        return Err(ModError::ManifestValidation(format!(
            "field '{field}' length must be within 1..={max_len}"
        )));
    }
    Ok(())
}

pub(super) fn check_bounded(value: &str, field: &str, max_len: usize) -> Result<(), ModError> {
    if value.len() > max_len {
        return Err(ModError::ManifestValidation(format!(
            "optional field '{field}' exceeds {max_len} bytes"
        )));
    }
    Ok(())
}

/// Read the declared `[localization] defaultFallback` for `directory` without validating the manifest.
///
/// The runtime rebuilds a mod's translation catalog on every locale change, so this deliberately parses
/// only the localization block: full [`load_mod_definition`] validation would re-hash every asset for one
/// string. A `None` result means "no usable declaration", and the caller applies the loader default;
/// [`load_mod_definition`] stays authoritative and rejects an unreachable fallback at load time.
pub fn read_localization_fallback(directory: &Path) -> Option<String> {
    let manifest_path = directory.join("mod.toml");
    let metadata = fs::metadata(&manifest_path).ok()?;
    if metadata.len() > config::MAX_MANIFEST_BYTES as u64 {
        return None;
    }
    let raw = fs::read_to_string(&manifest_path).ok()?;
    let probe: LocalizationProbe = toml::from_str(&raw).ok()?;
    let tag = probe.localization?.default_fallback?;
    simoder_core::is_valid_locale_tag(&tag).then_some(tag)
}

/// Projection that reads only the `[localization]` block of `mod.toml`.
#[derive(Deserialize)]
struct LocalizationProbe {
    #[serde(default)]
    localization: Option<LocalizationProbeBlock>,
}

/// `[localization]` block as read by [`read_localization_fallback`].
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LocalizationProbeBlock {
    #[serde(default)]
    default_fallback: Option<String>,
}

/// Load and strictly validate a mod directory's `mod.toml` (Schema 2 authoring or Schema 3 raw-resources).
///
/// Rejects retired manifest coexistence (`mod.toon`, `project.toml`), reserved `simoder.base` IDs,
/// symlinks/reparse points, missing or corrupted assets, vanilla copies disguised as new assets, and
/// inconsistent symbol/property definitions.
pub fn load_mod_definition(directory: &Path) -> Result<ModDefinition, ModError> {
    let (definition, _) = load_mod_definition_with_bytes(directory, false)?;
    Ok(definition)
}

/// Load and strictly validate the mandatory bootstrap base mod manifest (`simoder.base`).
///
/// Mirrors [`load_mod_definition`] while permitting only [`config::RESERVED_BASE_MOD_ID`].
pub fn load_base_mod_definition(directory: &Path) -> Result<ModDefinition, ModError> {
    let (definition, _) = load_mod_definition_with_bytes(directory, true)?;
    Ok(definition)
}

fn read_checked_manifest_bytes(directory: &Path) -> Result<Vec<u8>, ModError> {
    let dir_meta = assets::reject_reparse_or_symlink(directory)?;
    if !dir_meta.is_dir() {
        return Err(ModError::ManifestValidation(format!(
            "mod path is not a directory: {}",
            directory.display()
        )));
    }
    let manifest_path = directory.join(config::MOD_MANIFEST_FILE_NAME);
    let manifest_meta = match fs::symlink_metadata(&manifest_path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return Err(ModError::ManifestValidation(format!(
                "missing '{}'; migrate retired manifests to Schema 2 TOML",
                config::MOD_MANIFEST_FILE_NAME
            )));
        }
        Err(err) => return Err(err.into()),
        Ok(_) => assets::reject_reparse_or_symlink(&manifest_path)?,
    };
    if !manifest_meta.is_file() {
        return Err(ModError::ManifestValidation(format!(
            "'{}' is not a regular file",
            config::MOD_MANIFEST_FILE_NAME
        )));
    }
    if manifest_meta.len() > config::MAX_MANIFEST_BYTES as u64 {
        return Err(ModError::ManifestValidation(format!(
            "'{}' exceeds {} bytes limit",
            config::MOD_MANIFEST_FILE_NAME,
            config::MAX_MANIFEST_BYTES
        )));
    }
    let file = File::open(&manifest_path)?;
    let mut bytes = Vec::with_capacity(manifest_meta.len() as usize);
    file.take(config::MAX_MANIFEST_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > config::MAX_MANIFEST_BYTES {
        return Err(ModError::ManifestValidation(format!(
            "'{}' exceeds {} bytes limit",
            config::MOD_MANIFEST_FILE_NAME,
            config::MAX_MANIFEST_BYTES
        )));
    }
    Ok(bytes)
}

fn load_mod_definition_with_bytes(
    directory: &Path,
    allow_reserved_base: bool,
) -> Result<(ModDefinition, Vec<u8>), ModError> {
    let manifest_bytes = read_checked_manifest_bytes(directory)?;
    for retired in config::RETIRED_MANIFEST_FILES {
        if directory.join(retired).try_exists()? {
            return Err(ModError::ManifestValidation(format!(
                "ambiguous mod directory: '{}' cannot coexist with retired '{retired}'",
                config::MOD_MANIFEST_FILE_NAME
            )));
        }
    }

    let raw_toml = std::str::from_utf8(&manifest_bytes).map_err(|err| {
        ModError::ManifestValidation(format!(
            "'{}' is not valid UTF-8: {err}",
            config::MOD_MANIFEST_FILE_NAME
        ))
    })?;
    let probe: ManifestProbe = toml::from_str(raw_toml)?;
    let is_raw = probe.contract.as_deref() == Some(config::RAW_RESOURCES_CONTRACT)
        || probe.schema_version == Some(config::RAW_RESOURCES_SCHEMA_VERSION);

    let definition = if is_raw {
        if allow_reserved_base {
            return Err(ModError::ManifestValidation(format!(
                "reserved base mod '{}' cannot use raw-resources manifest",
                config::RESERVED_BASE_MOD_ID
            )));
        }
        raw::parse(directory, raw_toml)?
    } else {
        authoring::parse(directory, raw_toml, allow_reserved_base)?
    };
    Ok((definition, manifest_bytes))
}

/// Build a discovered candidate for a Schema 4 region mod directory (`mod.toml`
/// `schemaVersion = 4`, `contract = "simoder.region"`).
///
/// The generic Schema 2/3 parser is intentionally bypassed: a Schema 4 manifest has
/// `schemaVersion`/`contract`/`[[regions]]` only (no `[metadata]`, scripts, patches or assets).
/// The mod id is the **directory name** — `state.toon` and the region loader key mods by it — and
/// the display name defaults to the same id (`version = "0.0.0"`, empty author). No generic
/// manifest/asset/vanilla validation runs here: the Schema 4 validator is the single rule source
/// and reports its typed findings through the region declaration pass (a malformed `mod.toml` is
/// still discovered so the region loader can attribute `invalid-manifest` to the mod). Only
/// unreadable/unsafe paths (symlink/reparse root, missing/oversized manifest, non-UTF-8 directory
/// name) fail discovery.
///
/// The fingerprint covers the manifest bytes plus a bounded, deterministic tree digest (sorted
/// relative path + SHA-256 per regular file) so change detection notices region/raster edits.
pub fn load_schema4_candidate(
    directory: &Path,
) -> Result<(ModDefinition, ModFingerprint), ModError> {
    let dir_meta = assets::reject_reparse_or_symlink(directory)?;
    if !dir_meta.is_dir() {
        return Err(ModError::ManifestValidation(format!(
            "mod path is not a directory: {}",
            directory.display()
        )));
    }
    let manifest_bytes = read_checked_manifest_bytes(directory)?;
    let id = directory
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .ok_or_else(|| {
            ModError::ManifestValidation(format!(
                "Schema 4 mod directory '{}' has no usable UTF-8 name",
                directory.display()
            ))
        })?
        .to_string();
    if id.eq_ignore_ascii_case(config::RESERVED_BASE_MOD_ID) {
        return Err(ModError::ManifestValidation(format!(
            "reserved base mod '{}' cannot be a Schema 4 region mod",
            config::RESERVED_BASE_MOD_ID
        )));
    }
    let fingerprint = schema4_tree_fingerprint(directory, &manifest_bytes)?;
    let definition = ModDefinition {
        directory: directory.to_path_buf(),
        manifest: ModManifest {
            id: id.clone(),
            name: id,
            version: "0.0.0".to_string(),
            author: String::new(),
            description: "Schema 4 region mod".to_string(),
        },
        localization: None,
        payload: ModPayload::Schema4(Schema4ModData::default()),
    };
    Ok((definition, fingerprint))
}

/// Maximum regular files examined for a Schema 4 tree fingerprint.
const SCHEMA4_FINGERPRINT_MAX_FILES: usize = 2048;
/// Maximum total bytes examined for a Schema 4 tree fingerprint.
const SCHEMA4_FINGERPRINT_MAX_BYTES: u64 = 256 * 1024 * 1024;

/// Deterministic SHA-256 fingerprint over `mod.toml` and the sorted Schema 4 source tree.
///
/// Read-only and bounded: only regular files are hashed (symlinks/reparse points are refused),
/// at most [`SCHEMA4_FINGERPRINT_MAX_FILES`] files and [`SCHEMA4_FINGERPRINT_MAX_BYTES`] bytes.
fn schema4_tree_fingerprint(
    directory: &Path,
    manifest_bytes: &[u8],
) -> Result<ModFingerprint, ModError> {
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    let mut pending = vec![directory.to_path_buf()];
    while let Some(current) = pending.pop() {
        let entries = fs::read_dir(&current)?;
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            let meta = assets::reject_reparse_or_symlink(&path)?;
            if meta.is_dir() {
                pending.push(path);
            } else if meta.is_file() {
                if files.len() >= SCHEMA4_FINGERPRINT_MAX_FILES {
                    return Err(ModError::UnstableInputs(format!(
                        "Schema 4 mod '{}' exceeds the {SCHEMA4_FINGERPRINT_MAX_FILES}-file fingerprint bound",
                        directory.display()
                    )));
                }
                let relative = path
                    .strip_prefix(directory)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                files.push((relative, path));
            }
        }
    }
    files.sort_by(|left, right| left.0.cmp(&right.0));

    let mut hasher = Sha256::new();
    hasher.update(b"simoder.mod.schema4.fingerprint.v1\0");
    hasher.update((manifest_bytes.len() as u64).to_le_bytes());
    hasher.update(manifest_bytes);
    let mut total_bytes = 0_u64;
    for (relative, path) in files {
        if relative == config::MOD_MANIFEST_FILE_NAME {
            continue;
        }
        let meta = fs::metadata(&path)?;
        total_bytes = total_bytes.saturating_add(meta.len());
        if total_bytes > SCHEMA4_FINGERPRINT_MAX_BYTES {
            return Err(ModError::UnstableInputs(format!(
                "Schema 4 mod '{}' exceeds the {} MiB fingerprint bound",
                directory.display(),
                SCHEMA4_FINGERPRINT_MAX_BYTES / (1024 * 1024)
            )));
        }
        let digest = assets::sha256_file(&path)?;
        hasher.update(b"file\0");
        hasher.update((relative.len() as u64).to_le_bytes());
        hasher.update(relative.as_bytes());
        hasher.update(hex::encode(digest).as_bytes());
    }
    Ok(ModFingerprint(hasher.finalize().into()))
}

/// Compute a deterministic SHA-256 fingerprint covering `mod.toml` bytes and all bundled asset digests.
pub fn compute_definition_fingerprint(
    definition: &ModDefinition,
) -> Result<ModFingerprint, ModError> {
    let manifest_bytes = read_checked_manifest_bytes(&definition.directory)?;
    if matches!(definition.payload, ModPayload::Schema4(_)) {
        return schema4_tree_fingerprint(&definition.directory, &manifest_bytes);
    }
    Ok(fingerprint_with_manifest_bytes(definition, &manifest_bytes))
}

fn fingerprint_with_manifest_bytes(
    definition: &ModDefinition,
    manifest_bytes: &[u8],
) -> ModFingerprint {
    let mut hasher = Sha256::new();
    hasher.update(b"simoder.mod.fingerprint.v1\0");
    hasher.update((manifest_bytes.len() as u64).to_le_bytes());
    hasher.update(manifest_bytes);

    let mut asset_entries: Vec<(&str, &str)> = match &definition.payload {
        ModPayload::Authoring(data) => data
            .new_assets
            .iter()
            .map(|a| (a.relative_path.as_str(), a.sha256.as_str()))
            .collect(),
        ModPayload::RawResources(data) => data
            .resources
            .iter()
            .map(|r| (r.relative_path.as_str(), r.sha256.as_str()))
            .collect(),
        ModPayload::Schema4(_) => Vec::new(),
    };
    asset_entries.sort();
    for (rel, digest) in asset_entries {
        hasher.update(b"asset\0");
        hasher.update((rel.len() as u64).to_le_bytes());
        hasher.update(rel.as_bytes());
        hasher.update(digest.as_bytes());
    }
    if let Some(scripts) = definition.scripts() {
        hasher.update(b"scripts\0");
        hasher.update(scripts.language.as_bytes());
        hasher.update(scripts.entry.as_bytes());
    }
    if let Some(dev_ui) = definition.dev_ui() {
        hasher.update(b"dev_ui\0");
        hasher.update(dev_ui.entry.as_bytes());
    }
    if let Some(native) = definition.native() {
        hasher.update(b"native\0");
        hasher.update(native.entry.as_bytes());
        hasher.update(native.abi.to_le_bytes());
        hasher.update(native.abi_minor.to_le_bytes());
        if let Some(sha) = &native.expected_sha256 {
            hasher.update(sha.as_bytes());
        }
    }

    ModFingerprint(hasher.finalize().into())
}

/// Load a mod candidate while guarding against concurrent file edits across [`config::CANDIDATE_STABILITY_ATTEMPTS`].
pub fn load_stable_candidate(
    directory: &Path,
) -> Result<(ModDefinition, ModFingerprint), ModError> {
    for _ in 0..config::CANDIDATE_STABILITY_ATTEMPTS {
        let before_bytes = read_checked_manifest_bytes(directory)?;
        let before_hash = assets::sha256_bytes(&before_bytes);
        let (definition, parsed_bytes) = load_mod_definition_with_bytes(directory, false)?;
        if before_hash != assets::sha256_bytes(&parsed_bytes) {
            continue;
        }
        let payload_paths: Vec<(&Path, &str)> = match &definition.payload {
            ModPayload::Authoring(data) => data
                .new_assets
                .iter()
                .map(|a| (a.resolved_path.as_path(), a.sha256.as_str()))
                .collect(),
            ModPayload::RawResources(data) => data
                .resources
                .iter()
                .map(|r| (r.resolved_path.as_path(), r.sha256.as_str()))
                .collect(),
            ModPayload::Schema4(_) => Vec::new(),
        };
        let mut payloads_stable = true;
        for (path, expected) in payload_paths {
            assets::reject_reparse_or_symlink(path)?;
            let digest = hex::encode(assets::sha256_file(path)?);
            if digest != expected {
                payloads_stable = false;
                break;
            }
        }
        if payloads_stable && let Some(scripts) = definition.scripts() {
            assets::reject_reparse_or_symlink(&scripts.resolved_path)?;
        }
        if payloads_stable && let Some(dev_ui) = definition.dev_ui() {
            assets::reject_reparse_or_symlink(&dev_ui.resolved_path)?;
        }
        if payloads_stable && let Some(native) = definition.native() {
            assets::reject_reparse_or_symlink(&native.resolved_path)?;
            if let Some(expected) = &native.expected_sha256
                && hex::encode(assets::sha256_file(&native.resolved_path)?) != *expected
            {
                payloads_stable = false;
            }
        }
        if !payloads_stable {
            continue;
        }
        let after_bytes = read_checked_manifest_bytes(directory)?;
        if before_hash != assets::sha256_bytes(&after_bytes) {
            continue;
        }
        let fingerprint = fingerprint_with_manifest_bytes(&definition, &parsed_bytes);
        return Ok((definition, fingerprint));
    }

    Err(ModError::UnstableInputs(format!(
        "mod files in '{}' changed repeatedly while being validated",
        directory.display()
    )))
}
