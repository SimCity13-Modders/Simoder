//! Local SimCity package catalog and highest-version EcoGame package selection.
//!
//! This module is the single owner of the installed-game package selection policy shared by
//! [`crate::symbol_dictionary`] declaration generation and `simoder-d3d9`'s lazy vanilla base
//! loader. It scans `SimCityUserData/EcoGame/*_<digits>.package` (keeping the highest numeric
//! version per lowercase prefix, with DLC/EP1/Sandbox overrides ahead of base `SimCity-Scripts`)
//! plus `SimCityData/` packages, opens local DBPF containers with bounded index/entry checks, and
//! indexes every `0x00B1B104` PROP definition it can parse.
//!
//! The catalog stores only metadata and canonical dictionary symbol names; it never copies local
//! resource descriptions or arbitrary package strings into generated declarations.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use dbpf::Package;
use sc_properties::{PARENT_HASH, ParseLimits, PropertyFile};
use simoder_core::Tgi;
use thiserror::Error;

use super::{find_property_by_id, find_resource_by_tgi};
use crate::game_data::{
    MAX_PACKAGE_INDEX_ENTRIES, MAX_RESOURCE_DECOMPRESSED_BYTES, MAX_RESOURCE_STORED_BYTES,
};
use crate::sc_properties::PROPERTY_RESOURCE_TYPE;

/// Lowercase script prefix of the base game script package checked after override packages.
const BASE_SCRIPT_PREFIX: &str = "simcity-scripts";
/// Upper bound on package files admitted to one catalog scan.
const MAX_CATALOG_PACKAGES: usize = 4096;
/// Upper bound on indexed PROP definitions admitted to one catalog scan.
const MAX_CATALOG_ENTRIES: usize = 131_072;

/// One indexed `0x00B1B104` PROP resource definition discovered in a local package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalPropEntry {
    /// Exact resource TGI of the PROP definition.
    pub tgi: Tgi,
    /// Canonical symbol when the static dictionary knows this resource TGI.
    pub canonical_symbol: Option<&'static str>,
    /// Parent PROP resource TGI from the `0x00B2CCCB` `Parent` property, when present.
    pub parent: Option<Tgi>,
    /// Number of parsed property entries in the definition.
    pub property_count: usize,
    /// Canonical dictionary names for the property hashes present in the definition.
    pub known_property_symbols: Vec<&'static str>,
    /// File name of the package that supplied this definition.
    pub source_package: String,
}

/// Deterministic result of scanning local game packages for PROP definitions.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocalGameCatalog {
    /// Indexed PROP definitions sorted deterministically by `(type_id, group, instance)`.
    pub entries: Vec<LocalPropEntry>,
    /// Number of local packages successfully opened and scanned.
    pub package_count: usize,
    /// Number of corrupt, oversized, or unparseable candidate entries that were skipped.
    pub skipped_entries: usize,
    /// Packages that could not be opened or admitted, with concise diagnostics.
    pub failed_packages: Vec<String>,
}

/// Errors returned when a game root cannot be scanned at all.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum LocalCatalogError {
    /// The supplied game root does not exist or is not a directory.
    #[error("game root '{path}' does not exist or is not a directory")]
    MissingGameRoot {
        /// Offending game root path.
        path: PathBuf,
    },
    /// No local game packages were discovered below the game root.
    #[error("no local game packages found under '{path}'")]
    NoPackages {
        /// Scanned game root path.
        path: PathBuf,
    },
    /// Package discovery itself failed unexpectedly.
    #[error("failed discovering packages under '{path}': {detail}")]
    ScanFailed {
        /// Directory whose discovery failed.
        path: PathBuf,
        /// Concise failure detail.
        detail: String,
    },
}

impl LocalGameCatalog {
    /// Scan the installed game root's EcoGame and `SimCityData` packages.
    ///
    /// # Errors
    ///
    /// Returns [`LocalCatalogError::MissingGameRoot`] when `game_root` is not a directory and
    /// [`LocalCatalogError::NoPackages`] when neither source yields a package path. Individual
    /// corrupt or unreadable packages/entries are skipped and counted instead of failing the scan.
    pub fn scan_game_root(game_root: &Path) -> Result<Self, LocalCatalogError> {
        if !game_root.is_dir() {
            return Err(LocalCatalogError::MissingGameRoot {
                path: game_root.to_path_buf(),
            });
        }
        let ecogame_dir = game_root.join("SimCityUserData").join("EcoGame");
        let mut paths: Vec<PathBuf> = select_ecogame_script_packages(&ecogame_dir)
            .into_iter()
            .map(|(_, path)| path)
            .collect();
        let data_dir = game_root.join("SimCityData");
        if data_dir.is_dir() {
            match crate::game_data::GameDataProvider::discover_packages(&data_dir) {
                Ok(mut data_paths) => {
                    // The provider returns ascending precedence; first-wins catalog indexing must
                    // see the highest-precedence package first.
                    data_paths.reverse();
                    paths.extend(data_paths);
                }
                Err(crate::game_data::GameDataError::MissingDirectory { .. })
                | Err(crate::game_data::GameDataError::NoPackages { .. }) => {}
                Err(error) => {
                    return Err(LocalCatalogError::ScanFailed {
                        path: data_dir,
                        detail: error.to_string(),
                    });
                }
            }
        }
        if paths.is_empty() {
            return Err(LocalCatalogError::NoPackages {
                path: game_root.to_path_buf(),
            });
        }
        Self::scan_packages(&paths)
    }

    /// Scan an explicit ordered list of local DBPF packages for PROP definitions.
    ///
    /// Paths are processed in the supplied order; the first package containing a TGI wins.
    /// Corrupt headers, invalid index ranges, oversized resources, and unparseable property
    /// payloads are skipped without panicking, with corrupt entries counted in
    /// [`Self::skipped_entries`] and unreadable packages recorded in [`Self::failed_packages`].
    pub fn scan_packages(paths: &[PathBuf]) -> Result<Self, LocalCatalogError> {
        let mut catalog = Self::default();
        let mut by_tgi: BTreeMap<(u32, u32, u32), LocalPropEntry> = BTreeMap::new();
        for path in paths.iter().take(MAX_CATALOG_PACKAGES) {
            let file_len = match crate::game_data::preflight_package(path) {
                Ok(file_len) => file_len,
                Err(detail) => {
                    catalog
                        .failed_packages
                        .push(format!("{}: {detail}", path.display()));
                    continue;
                }
            };
            let package = match Package::open(path) {
                Ok(package) => package,
                Err(error) => {
                    catalog
                        .failed_packages
                        .push(format!("{}: {error}", path.display()));
                    continue;
                }
            };
            if package.entries().len() > MAX_PACKAGE_INDEX_ENTRIES as usize {
                catalog.failed_packages.push(format!(
                    "{}: index has more than {MAX_PACKAGE_INDEX_ENTRIES} entries",
                    path.display()
                ));
                continue;
            }
            catalog.package_count += 1;
            let source_package = path
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_owned)
                .unwrap_or_else(|| path.display().to_string());
            for entry in package.entries() {
                if entry.id.type_id != PROPERTY_RESOURCE_TYPE {
                    continue;
                }
                if by_tgi.len() >= MAX_CATALOG_ENTRIES {
                    break;
                }
                let stored_len = entry.stored_len();
                if stored_len > MAX_RESOURCE_STORED_BYTES
                    || u64::from(entry.decompressed_size) > MAX_RESOURCE_DECOMPRESSED_BYTES
                {
                    catalog.skipped_entries += 1;
                    continue;
                }
                let end = entry.offset.checked_add(stored_len);
                if !end.is_some_and(|end| end <= file_len) {
                    catalog.skipped_entries += 1;
                    continue;
                }
                let Ok(bytes) = package.read(entry) else {
                    catalog.skipped_entries += 1;
                    continue;
                };
                let Ok(file) = PropertyFile::parse_with_limits(&bytes, ParseLimits::default())
                else {
                    catalog.skipped_entries += 1;
                    continue;
                };
                let key = (entry.id.type_id, entry.id.group, entry.id.instance);
                if by_tgi.contains_key(&key) {
                    continue;
                }
                let tgi = Tgi {
                    type_id: entry.id.type_id,
                    group: entry.id.group,
                    instance: entry.id.instance,
                };
                let parent = file
                    .get(PARENT_HASH)
                    .and_then(|property| property.keys().next())
                    .map(|key| Tgi {
                        type_id: key.type_id,
                        group: key.group,
                        instance: key.instance,
                    });
                let mut known_property_symbols: Vec<&'static str> = file
                    .values
                    .iter()
                    .filter_map(|property| {
                        find_property_by_id(property.hash).map(|symbol| symbol.symbol)
                    })
                    .collect();
                known_property_symbols.sort_unstable();
                known_property_symbols.dedup();
                by_tgi.insert(
                    key,
                    LocalPropEntry {
                        tgi,
                        canonical_symbol: find_resource_by_tgi(tgi).map(|symbol| symbol.symbol),
                        parent,
                        property_count: file.values.len(),
                        known_property_symbols,
                        source_package: source_package.clone(),
                    },
                );
            }
            if by_tgi.len() >= MAX_CATALOG_ENTRIES {
                break;
            }
        }
        catalog.entries = by_tgi.into_values().collect();
        Ok(catalog)
    }

    /// Indexed PROP definitions sorted deterministically by TGI.
    pub fn entries(&self) -> &[LocalPropEntry] {
        &self.entries
    }

    /// Number of local packages successfully opened and scanned.
    pub fn package_count(&self) -> usize {
        self.package_count
    }

    /// Number of skipped corrupt or unreadable candidate entries.
    pub fn skipped_entries(&self) -> usize {
        self.skipped_entries
    }

    /// Whether no PROP definitions were indexed.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Find one indexed definition by exact TGI.
    pub fn find_by_tgi(&self, tgi: Tgi) -> Option<&LocalPropEntry> {
        let key = (tgi.type_id, tgi.group, tgi.instance);
        self.entries
            .binary_search_by_key(&key, |entry| {
                (entry.tgi.type_id, entry.tgi.group, entry.tgi.instance)
            })
            .ok()
            .map(|index| &self.entries[index])
    }
}

/// Candidate EcoGame script package before per-prefix version selection.
struct ScriptCandidate {
    prefix: String,
    digits: String,
    path: PathBuf,
}

/// Scan `ecogame_dir` for `<prefix>_<digits>.package` files, keeping the highest numeric version
/// per lowercase prefix and sorting overrides ahead of the base `SimCity-Scripts` prefix.
pub fn select_ecogame_script_packages(ecogame_dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = fs::read_dir(ecogame_dir) else {
        return Vec::new();
    };
    let mut best: BTreeMap<String, ScriptCandidate> = BTreeMap::new();
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_file() {
            continue;
        }
        let path = entry.path();
        if !has_package_extension(&path) {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        let Some((prefix, digits)) = parse_script_stem(stem) else {
            continue;
        };
        let candidate = ScriptCandidate {
            prefix: prefix.to_ascii_lowercase(),
            digits: digits.to_string(),
            path,
        };
        let replace = match best.get(&candidate.prefix) {
            None => true,
            Some(current) => match compare_versions(&candidate.digits, &current.digits) {
                Ordering::Greater => true,
                Ordering::Less => false,
                Ordering::Equal => path_sort_key(&candidate.path) > path_sort_key(&current.path),
            },
        };
        if replace {
            best.insert(candidate.prefix.clone(), candidate);
        }
    }
    let mut selected: Vec<(String, PathBuf)> = best
        .into_iter()
        .map(|(prefix, candidate)| (prefix, candidate.path))
        .collect();
    selected.sort_by(|(left_prefix, left_path), (right_prefix, right_path)| {
        (
            u8::from(left_prefix == BASE_SCRIPT_PREFIX),
            left_prefix.as_str(),
            path_sort_key(left_path),
        )
            .cmp(&(
                u8::from(right_prefix == BASE_SCRIPT_PREFIX),
                right_prefix.as_str(),
                path_sort_key(right_path),
            ))
    });
    selected
}

/// Parse `<prefix>_<digits>` from a package file stem.
fn parse_script_stem(stem: &str) -> Option<(&str, &str)> {
    let (prefix, digits) = stem.rsplit_once('_')?;
    if prefix.is_empty() || digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some((prefix, digits))
}

/// Case-insensitive `*.package` extension test.
fn has_package_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("package"))
}

/// Compare two non-empty decimal digit strings numerically without integer overflow.
fn compare_versions(left: &str, right: &str) -> Ordering {
    let left = left.trim_start_matches('0');
    let right = right.trim_start_matches('0');
    left.len().cmp(&right.len()).then_with(|| left.cmp(right))
}

/// Deterministic path tie-breaker independent of filesystem enumeration order.
fn path_sort_key(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default()
}
