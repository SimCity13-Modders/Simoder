#![forbid(unsafe_code)]

//! Adopt a city's environment from its on-disk saves.
//!
//! A region's cities are stored below
//! `<Documents>\SimCity\Games\<accountHash>\<regionId>\<cityUid>\state_file_<ticks>_<epochMs>.egb`.
//! [`super::save_root::simcity_save_root`] resolves the prefix; this module owns the scan from the
//! account directory down, and the private `scan` submodule owns the walk and the state-file
//! framing. Each save is one gzip member whose decompressed prefix carries the city's `environment`
//! group, read and anchored by
//! [`simoder_formats::region_city_state::environment_from_city_state`].
//!
//! # Scans
//!
//! [`adoption_scope`] decides which of the two scans applies, in the order the runtime actually
//! knows the city: the native `city_readiness_v1` observation first, the UI-reported city slot as
//! the fallback, and the region-wide scan as the last resort.
//!
//! - [`scan_city_environments`] reads only the saves of one city slot. Real multi-city regions
//!   store a different environment per city, so this is the join that normally succeeds.
//! - [`scan_region_environments`] reads every city directory of a region. It is the fallback for
//!   when no city identity is available, and remains valid for single-city regions.
//!
//! [`alias_state_layout`] is the separate layout probe the instance-gate adopter uses for a
//! custom region's site-0 state: a region created by an earlier build carries the package's retail
//! `128 x 128` maps, while a region created by this build (the profile-side mount overlay prepared
//! by [`crate::resource_bridge::region_bootstrap`]) or saved by the engine carries the active
//! profile's `eco_side` maps. It reuses the same walk, bounds and state-prefix framing as the
//! environment scans.
//!
//! # Outcome
//!
//! [`SaveEnvironmentScan`] never guesses. It reports:
//!
//! - [`SaveEnvironmentOutcome::None`] when no save could be read; the caller keeps whatever the
//!   registry selected — absence of data is not evidence that the city is vanilla, and clearing a
//!   selection on it would silently change another city's dimensions. A fresh city that has no save
//!   yet therefore falls back to the environment its declared region template bakes (see
//!   [`super::activation::decide_city_environment`]),
//! - [`SaveEnvironmentOutcome::Single`] when every readable save agrees on one environment,
//! - [`SaveEnvironmentOutcome::Ambiguous`] when readable saves disagree; the distinct environments
//!   are returned so a caller can log them, and nothing is activated. One city may have several
//!   saves, so the city-scoped scan reports this for a city whose own saves disagree.
//!
//! Every save that could not contribute is returned in [`SaveEnvironmentScan::failures`] with a
//! relative `<cityUid>/<file>` identity, never an absolute user path, and a typed
//! [`SaveFileError`]. A defensive limit that stopped the scan is reported through
//! [`SaveEnvironmentScan::limit_reached`] instead of being silently applied.
//!
//! # Bounds
//!
//! A save directory is player-controlled input. Each scan reads at most [`MAX_SAVE_FILES`] saves,
//! inspects at most [`MAX_DIRECTORY_ENTRIES`] entries per directory and [`MAX_CITY_DIRECTORIES`]
//! slot directories, rejects a compressed save above [`MAX_SAVE_FILE_BYTES`] before opening it, and
//! decompresses at most [`MAX_DECOMPRESSED_PREFIX_BYTES`] per save. Only the state prefix is
//! needed (the largest supported environment offset is `16 + 256 * 8 + 16 = 2080` bytes), so a
//! multi-megabyte save is never decompressed in full and a gzip bomb cannot allocate without
//! bound. Symbolic links and Windows reparse points are rejected through
//! [`simoder_formats::reject_reparse_or_symlink`] on the region directory, every city directory,
//! and every save, so a link out of the save root is never followed.

use std::collections::BTreeSet;
use std::fmt;
use std::path::{Path, PathBuf};

use simoder_formats::region_city_state::CityStateError;
use thiserror::Error;

use scan::{
    classify_directory, describe_io, io_failure, list_city_saves, numeric_name, read_directory,
    read_environments, region_directory,
};

mod alias_layout;
mod scan;
mod scope;

pub use alias_layout::{
    AliasStateDecision, AliasStateLayout, AliasStateSource, FRESH_REGION_STATE_WINDOW,
    MAX_REGION_DIRECTORIES, RETAIL_CITY_STATE_MAP_SIDE, RegionSiteState, SavedCityStateLayout,
    alias_state_layout, alias_state_layout_for_alias_sharing, saved_city_states_for_environment,
    scan_region_site_states,
};
pub use scope::{ObservedCity, SaveScope, adoption_scope};

/// Maximum number of city saves whose environment one scan reads.
pub const MAX_SAVE_FILES: usize = 64;

/// Maximum number of city slot directories one region scan inspects.
pub const MAX_CITY_DIRECTORIES: usize = 256;

/// Maximum number of entries read from one directory while looking for saves.
pub const MAX_DIRECTORY_ENTRIES: usize = 4096;

/// Maximum compressed size of a city save accepted for reading.
pub const MAX_SAVE_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// Maximum decompressed bytes read from one city save.
///
/// The largest environment offset the shared framing accepts is `16 + 256 * 8` bytes after the
/// header, followed by the 16-byte skill anchor; 8 KiB leaves ample headroom without letting a
/// crafted gzip stream allocate more.
pub const MAX_DECOMPRESSED_PREFIX_BYTES: u64 = 8 * 1024;

/// What the saved cities a scan read agree on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveEnvironmentOutcome {
    /// No save file could be read; nothing may be inferred.
    None,
    /// Every readable save reports this environment group.
    Single(u32),
    /// Readable saves disagree; the sorted distinct environments are reported and no guess is made.
    Ambiguous {
        /// Distinct environments found across the readable saves, ascending.
        environments: Vec<u32>,
    },
}

/// A defensive bound that stopped a scan early.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanLimit {
    /// A directory had more entries than [`MAX_DIRECTORY_ENTRIES`].
    DirectoryEntries {
        /// The applied limit.
        limit: usize,
    },
    /// A region had more city slot directories than [`MAX_CITY_DIRECTORIES`].
    CityDirectories {
        /// The applied limit.
        limit: usize,
    },
    /// A region or city had more saves than [`MAX_SAVE_FILES`].
    SaveFiles {
        /// The applied limit.
        limit: usize,
    },
}

impl fmt::Display for ScanLimit {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DirectoryEntries { limit } => {
                write!(formatter, "stopped after {limit} directory entries")
            }
            Self::CityDirectories { limit } => {
                write!(formatter, "stopped after {limit} city directories")
            }
            Self::SaveFiles { limit } => write!(formatter, "stopped after {limit} save files"),
        }
    }
}

/// Why one save file or city directory did not contribute an environment.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SaveFileError {
    /// The path is a symbolic link or a Windows reparse point and is never followed.
    #[error("is a symbolic link or reparse point")]
    UnsafeLink,
    /// The entry is not a regular file.
    #[error("is not a regular file")]
    NotRegularFile,
    /// The compressed save is larger than [`MAX_SAVE_FILE_BYTES`].
    #[error("compressed size {bytes} bytes is above the {MAX_SAVE_FILE_BYTES} byte limit")]
    TooLarge {
        /// Observed compressed size in bytes.
        bytes: u64,
    },
    /// The file system refused to open or read the entry.
    #[error("is not readable ({0})")]
    Unreadable(std::io::ErrorKind),
    /// The bytes are not a readable gzip stream.
    #[error("is not a readable gzip stream: {0}")]
    Decompression(String),
    /// The decompressed prefix is not a city state with a valid environment anchor.
    #[error(transparent)]
    State(#[from] CityStateError),
}

/// One save file or city directory that contributed no environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveFileFailure {
    /// Identity relative to the region directory: `<cityUid>/<file>`, or `<cityUid>/` when the
    /// city directory itself could not be entered.
    pub save: String,
    /// Why the entry contributed nothing.
    pub error: SaveFileError,
}

/// Result of scanning one region's or one city's saves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveEnvironmentScan {
    /// What the readable saves agree on.
    pub outcome: SaveEnvironmentOutcome,
    /// Every entry that could not contribute, in scan order.
    pub failures: Vec<SaveFileFailure>,
    /// The first defensive bound that stopped the scan, when one did.
    pub limit_reached: Option<ScanLimit>,
}

impl SaveEnvironmentScan {
    /// An empty, unremarkable scan: no readable save data exists in scope.
    fn empty() -> Self {
        Self {
            outcome: SaveEnvironmentOutcome::None,
            failures: Vec::new(),
            limit_reached: None,
        }
    }

    /// Assemble a scan from its parts, deriving the outcome from the readable environments.
    fn from_parts(
        environments: &BTreeSet<u32>,
        failures: Vec<SaveFileFailure>,
        limit_reached: Option<ScanLimit>,
    ) -> Self {
        Self {
            outcome: scan::outcome_of(environments),
            failures,
            limit_reached,
        }
    }
}

/// Why a region's or city's save directory could not be scanned at all.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SaveScanError {
    /// The save root directory itself could not be listed.
    #[error("save root directory is unusable: {reason}")]
    UnreadableSaveRoot {
        /// Path-free reason, suitable for a log line.
        reason: String,
    },
    /// The region directory exists but could not be read, or is not a plain directory.
    #[error("region {region} save directory is unusable: {reason}")]
    UnreadableRegion {
        /// Numeric region id that was scanned.
        region: u32,
        /// Path-free reason, suitable for a log line.
        reason: String,
    },
    /// The city directory exists but could not be read, or is not a plain directory.
    #[error("city {city_uid} save directory in region {region} is unusable: {reason}")]
    UnreadableCity {
        /// Numeric region id whose city was scanned.
        region: u32,
        /// City slot id (`uid`) that was scanned.
        city_uid: u32,
        /// Path-free reason, suitable for a log line.
        reason: String,
    },
}

/// Scan `save_root/<region_id>` for state files and report what their environments agree on.
///
/// `save_root` is `<Documents>\SimCity\Games\<accountHash>`, as resolved by
/// [`super::save_root::simcity_save_root`]. The directory layout below it is
/// `<region_id>/<cityUid>/state_file_*.egb`.
///
/// This is the region-wide fallback used when no city identity is available. A region with
/// several saved cities whose environments differ reports
/// [`SaveEnvironmentOutcome::Ambiguous`] rather than guessing; prefer [`scan_city_environments`]
/// whenever the city slot is known.
///
/// # Errors
///
/// Returns [`SaveScanError::UnreadableRegion`] when the region directory exists but cannot be
/// listed or is not a plain directory. A missing region directory is not an error: it is simply a
/// scan with [`SaveEnvironmentOutcome::None`].
pub fn scan_region_environments(
    save_root: &Path,
    region_id: u32,
) -> Result<SaveEnvironmentScan, SaveScanError> {
    let Some(region_dir) = region_directory(save_root, region_id)? else {
        return Ok(SaveEnvironmentScan::empty());
    };

    let mut failures = Vec::new();
    let mut limit_reached = None;

    let entries = read_directory(&region_dir, MAX_DIRECTORY_ENTRIES).map_err(|error| {
        SaveScanError::UnreadableRegion {
            region: region_id,
            reason: describe_io(&error),
        }
    })?;
    if entries.capped {
        limit_reached = Some(ScanLimit::DirectoryEntries {
            limit: MAX_DIRECTORY_ENTRIES,
        });
    }

    let mut city_directories = Vec::new();
    for entry in entries.entries {
        let Some(city_uid) = numeric_name(&entry.file_name()) else {
            continue;
        };
        let city_dir = entry.path();
        match classify_directory(&city_dir) {
            Ok(scan::DirectoryState::Plain) => city_directories.push((city_uid, city_dir)),
            // Anything else is not a city directory and holds no save to read.
            Ok(_) => {}
            Err(error) => failures.push(SaveFileFailure {
                save: format!("{city_uid}/"),
                error: io_failure(&error),
            }),
        }
    }
    city_directories.sort_by_key(|(city_uid, _)| *city_uid);
    if city_directories.len() > MAX_CITY_DIRECTORIES {
        city_directories.truncate(MAX_CITY_DIRECTORIES);
        limit_reached = Some(ScanLimit::CityDirectories {
            limit: MAX_CITY_DIRECTORIES,
        });
    }

    let mut candidates: Vec<(u32, PathBuf)> = Vec::new();
    'directories: for (city_uid, city_dir) in city_directories {
        match list_city_saves(&city_dir) {
            Ok((saves, limit)) => {
                if limit.is_some() {
                    limit_reached = limit;
                }
                candidates.extend(saves.into_iter().map(|path| (city_uid, path)));
            }
            Err(error) => failures.push(SaveFileFailure {
                save: format!("{city_uid}/"),
                error: io_failure(&error),
            }),
        }
        if candidates.len() > MAX_SAVE_FILES {
            limit_reached = Some(ScanLimit::SaveFiles {
                limit: MAX_SAVE_FILES,
            });
            break 'directories;
        }
    }
    candidates.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)));
    candidates.truncate(MAX_SAVE_FILES);

    let (environments, read_failures) = read_environments(&candidates);
    failures.extend(read_failures);
    let scan = SaveEnvironmentScan::from_parts(&environments, failures, limit_reached);
    super::load_diagnostics::warn_unknown_saved_environment(
        SaveScope::Region { region_id },
        &scan.outcome,
        super::global_region_registry(),
        save_root,
    );
    Ok(scan)
}

/// Scan `save_root/<region_id>/<city_uid>` for the saves of one city.
///
/// The city slot is the `uid` of the box the player entered. [`adoption_scope`] supplies it from
/// the runtime's native `city_readiness_v1` observation, falling back to the UI-reported
/// [`crate::ui_patch_host::UiSyncReply::active_city_uid`] only when that observation has no city.
/// Several saves of the same city may exist; they must agree, and disagreeing saves report
/// [`SaveEnvironmentOutcome::Ambiguous`].
///
/// # Errors
///
/// Returns [`SaveScanError::UnreadableRegion`] when the region directory exists but is unusable,
/// and [`SaveScanError::UnreadableCity`] likewise for the city directory. A missing region or city
/// directory is not an error: it is simply a scan with [`SaveEnvironmentOutcome::None`].
pub fn scan_city_environments(
    save_root: &Path,
    region_id: u32,
    city_uid: u32,
) -> Result<SaveEnvironmentScan, SaveScanError> {
    let Some(region_dir) = region_directory(save_root, region_id)? else {
        return Ok(SaveEnvironmentScan::empty());
    };
    let city_dir = region_dir.join(city_uid.to_string());
    match classify_directory(&city_dir) {
        Ok(scan::DirectoryState::Plain) => {}
        Ok(scan::DirectoryState::Missing) => return Ok(SaveEnvironmentScan::empty()),
        Ok(scan::DirectoryState::NotPlain) => {
            return Err(SaveScanError::UnreadableCity {
                region: region_id,
                city_uid,
                reason: "not a directory".to_string(),
            });
        }
        Err(error) => {
            return Err(SaveScanError::UnreadableCity {
                region: region_id,
                city_uid,
                reason: describe_io(&error),
            });
        }
    }

    let mut failures = Vec::new();
    let (saves, mut limit_reached) = match list_city_saves(&city_dir) {
        Ok((saves, limit)) => (saves, limit),
        Err(error) => {
            return Err(SaveScanError::UnreadableCity {
                region: region_id,
                city_uid,
                reason: describe_io(&error),
            });
        }
    };
    let mut candidates: Vec<(u32, PathBuf)> =
        saves.into_iter().map(|path| (city_uid, path)).collect();
    candidates.sort();
    if candidates.len() > MAX_SAVE_FILES {
        limit_reached = Some(ScanLimit::SaveFiles {
            limit: MAX_SAVE_FILES,
        });
        candidates.truncate(MAX_SAVE_FILES);
    }

    let (environments, read_failures) = read_environments(&candidates);
    failures.extend(read_failures);
    let scan = SaveEnvironmentScan::from_parts(&environments, failures, limit_reached);
    super::load_diagnostics::warn_unknown_saved_environment(
        SaveScope::City {
            region_id,
            city_uid,
        },
        &scan.outcome,
        super::global_region_registry(),
        save_root,
    );
    Ok(scan)
}

#[cfg(test)]
mod tests;
