//! Filesystem walk and state-file framing shared by both save-environment scans.
//!
//! This is the single owner of the walk: directory listing bounds, reparse-point refusal, save-name
//! recognition and the gzip/state read. [`super`] decides *which* directories are in scope; this
//! module never guesses a city or region identity.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

use flate2::read::GzDecoder;
use simoder_formats::region_city_state::{
    CityStateLayout, city_state_layout, environment_from_city_state,
};
use simoder_formats::reject_reparse_or_symlink;

use super::{
    MAX_DECOMPRESSED_PREFIX_BYTES, MAX_DIRECTORY_ENTRIES, MAX_SAVE_FILE_BYTES,
    SaveEnvironmentOutcome, SaveFileError, SaveFileFailure, SaveScanError, ScanLimit,
};

const STATE_FILE_PREFIX: &str = "state_file_";
const STATE_FILE_SUFFIX: &str = ".egb";

/// How a path exists on disk, after refusing symbolic links and Windows reparse points.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DirectoryState {
    /// The path does not exist.
    Missing,
    /// The path exists and is a plain directory that is safe to enter.
    Plain,
    /// The path exists but is not a plain directory.
    NotPlain,
}

/// Classify `path` without following a symbolic link or reparse point.
pub(super) fn classify_directory(path: &Path) -> Result<DirectoryState, std::io::Error> {
    match reject_reparse_or_symlink(path) {
        Ok(metadata) if metadata.is_dir() => Ok(DirectoryState::Plain),
        Ok(_) => Ok(DirectoryState::NotPlain),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(DirectoryState::Missing),
        Err(error) => Err(error),
    }
}

/// Resolve `save_root/<region_id>` to a plain directory, or report why it is unusable.
///
/// `Ok(None)` means the directory does not exist, which is an empty scan rather than an error.
pub(super) fn region_directory(
    save_root: &Path,
    region_id: u32,
) -> Result<Option<PathBuf>, SaveScanError> {
    let region_dir = save_root.join(region_id.to_string());
    match classify_directory(&region_dir) {
        Ok(DirectoryState::Plain) => Ok(Some(region_dir)),
        Ok(DirectoryState::Missing) => Ok(None),
        Ok(DirectoryState::NotPlain) => Err(SaveScanError::UnreadableRegion {
            region: region_id,
            reason: "not a directory".to_string(),
        }),
        Err(error) => Err(SaveScanError::UnreadableRegion {
            region: region_id,
            reason: describe_io(&error),
        }),
    }
}

/// One directory listing bounded to `limit` entries, with whether more entries existed.
pub(super) struct BoundedEntries {
    /// Entries read, at most the applied limit.
    pub(super) entries: Vec<fs::DirEntry>,
    /// Whether at least one further entry existed beyond the limit.
    pub(super) capped: bool,
}

/// Read at most `limit` entries from `directory`, reporting whether at least one more existed.
pub(super) fn read_directory(directory: &Path, limit: usize) -> std::io::Result<BoundedEntries> {
    let mut entries = Vec::new();
    let mut capped = false;
    for entry in fs::read_dir(directory)? {
        if entries.len() == limit {
            capped = true;
            break;
        }
        entries.push(entry?);
    }
    Ok(BoundedEntries { entries, capped })
}

/// List the `state_file_*.egb` saves directly inside one city directory.
///
/// Unrelated files are ignored. The returned [`ScanLimit`] is set when the directory held more
/// entries than [`MAX_DIRECTORY_ENTRIES`].
pub(super) fn list_city_saves(
    city_dir: &Path,
) -> std::io::Result<(Vec<PathBuf>, Option<ScanLimit>)> {
    let entries = read_directory(city_dir, MAX_DIRECTORY_ENTRIES)?;
    let limit = entries.capped.then_some(ScanLimit::DirectoryEntries {
        limit: MAX_DIRECTORY_ENTRIES,
    });
    let saves = entries
        .entries
        .into_iter()
        .filter(|entry| is_state_save_name(&entry.file_name()))
        .map(|entry| entry.path())
        .collect();
    Ok((saves, limit))
}

/// Read every candidate save's environment, collecting the distinct environments and failures.
pub(super) fn read_environments(
    candidates: &[(u32, PathBuf)],
) -> (BTreeSet<u32>, Vec<SaveFileFailure>) {
    let mut environments = BTreeSet::new();
    let mut failures = Vec::new();
    for (city_uid, path) in candidates {
        let file_name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        match read_city_environment(path) {
            Ok(environment) => {
                environments.insert(environment);
            }
            Err(error) => failures.push(SaveFileFailure {
                save: format!("{city_uid}/{file_name}"),
                error,
            }),
        }
    }
    (environments, failures)
}

/// What a set of readable environments means.
pub(super) fn outcome_of(environments: &BTreeSet<u32>) -> SaveEnvironmentOutcome {
    match environments.len() {
        0 => SaveEnvironmentOutcome::None,
        1 => environments
            .first()
            .copied()
            .map_or(SaveEnvironmentOutcome::None, SaveEnvironmentOutcome::Single),
        _ => SaveEnvironmentOutcome::Ambiguous {
            environments: environments.iter().copied().collect(),
        },
    }
}

/// Read one save's decompressed prefix, refusing links, non-files and oversized files.
fn read_state_prefix(
    path: &Path,
) -> Result<(Vec<u8>, Option<std::time::SystemTime>), SaveFileError> {
    let metadata = reject_reparse_or_symlink(path).map_err(|error| io_failure(&error))?;
    if !metadata.is_file() {
        return Err(SaveFileError::NotRegularFile);
    }
    if metadata.len() > MAX_SAVE_FILE_BYTES {
        return Err(SaveFileError::TooLarge {
            bytes: metadata.len(),
        });
    }
    let file = fs::File::open(path).map_err(|error| io_failure(&error))?;
    let mut prefix = Vec::new();
    GzDecoder::new(file)
        .take(MAX_DECOMPRESSED_PREFIX_BYTES)
        .read_to_end(&mut prefix)
        .map_err(|error| SaveFileError::Decompression(error.to_string()))?;
    Ok((prefix, metadata.modified().ok()))
}

/// Read one save's environment from its decompressed prefix.
fn read_city_environment(path: &Path) -> Result<u32, SaveFileError> {
    let (prefix, _) = read_state_prefix(path)?;
    environment_from_city_state(&prefix).map_err(SaveFileError::State)
}

/// Read one save's environment and first serialized EcoMap side plus its modification time.
pub(super) fn read_state_layout(
    path: &Path,
) -> Result<(CityStateLayout, Option<std::time::SystemTime>), SaveFileError> {
    let (prefix, modified) = read_state_prefix(path)?;
    let layout = city_state_layout(&prefix).map_err(SaveFileError::State)?;
    Ok((layout, modified))
}

/// Classify a file-system failure without repeating the absolute path it carries.
pub(super) fn io_failure(error: &std::io::Error) -> SaveFileError {
    if error.kind() == ErrorKind::InvalidInput {
        // `reject_reparse_or_symlink` reports both links and reparse points as `InvalidInput`.
        SaveFileError::UnsafeLink
    } else {
        SaveFileError::Unreadable(error.kind())
    }
}

/// Describe a directory failure without leaking its absolute path into a log line.
pub(super) fn describe_io(error: &std::io::Error) -> String {
    if error.kind() == ErrorKind::InvalidInput {
        "symbolic link or reparse point".to_string()
    } else {
        error.kind().to_string()
    }
}

/// Parse a directory name as a numeric city slot id.
pub(super) fn numeric_name(name: &OsStr) -> Option<u32> {
    name.to_str()?.parse::<u32>().ok()
}

/// Whether `name` matches `state_file_<digits>_<digits>.egb`.
fn is_state_save_name(name: &OsStr) -> bool {
    let Some(name) = name.to_str() else {
        return false;
    };
    let Some(stem) = name
        .strip_prefix(STATE_FILE_PREFIX)
        .and_then(|rest| rest.strip_suffix(STATE_FILE_SUFFIX))
    else {
        return false;
    };
    let Some((ticks, epoch_ms)) = stem.split_once('_') else {
        return false;
    };
    !epoch_ms.contains('_') && all_digits(ticks) && all_digits(epoch_ms)
}

/// Whether `text` is a non-empty run of ASCII digits.
fn all_digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}
