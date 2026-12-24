#![forbid(unsafe_code)]

//! Read-only index and resource reader for the installed SimCity `SimCityData` packages.
//!
//! [GameDataProvider] is the shared game-data reader for Simoder crates: it walks a `SimCityData`
//! directory, opens each DBPF package index once, orders packages by the retail precedence used by
//! the UI asset provider (EP1 > DLC > graphics > game > other, then path), and serves resources by
//! exact TGI, `(type, instance)` or `instance` using bounded file I/O and RefPack decompression.
//! It never writes to the game directory and does not retain full-file mappings.
//!
//! # Package scan policy
//!
//! Mirrors the indexing policy of `simoder-d3d9`'s `GameUiAssetProvider`: recursive walk up to
//! depth 4, symlinks and directories named `mods`, `simoder`, `simcityuserdata`, `saves`,
//! `backup`, `backups` or `cache` are skipped, and `*.package` matching is case-insensitive.
//! Packages are indexed from lowest to highest precedence so later entries win: `ep1` (rank 4) >
//! `dlc` (3) > `graphics` (2) > `game` (1) > any other package (0); ties break by lowercased
//! path, so a lexicographically later path wins. Duplicate package paths are indexed once.
//!
//! # Bounds and fail-closed reads
//!
//! Package files are untrusted input: a corrupt or crafted DBPF header/index must fail closed
//! with a typed [`GameDataError`], never drive an unbounded allocation. Before mapping a package
//! the header is preflighted (DBPF/DBBF magic, reserved word, `index_count` at most
//! [`MAX_PACKAGE_INDEX_ENTRIES`], index range inside the file). Every indexed entry's
//! `offset + stored_len` is then checked against the actual file length before the package is
//! admitted. Reads re-check the range against the current file length and enforce
//! [`MAX_RESOURCE_STORED_BYTES`] and [`MAX_RESOURCE_DECOMPRESSED_BYTES`] before any buffer or
//! RefPack output is allocated. Corrupt packages are recorded in `failed_packages` and skipped;
//! a corrupt entry read returns [`GameDataError::ReadFailed`] with the violating bound. The caps
//! cover the region-template, UI and control-map resources the provider serves; oversized retail
//! audio/app resources are intentionally refused rather than materialized on the x86 host.
//!
//! # Adoption
//!
//! The region synthesizer consumes this provider for runtime Caspiar unit-template extraction (see
//! `simoder-mods::schema4::synthesis::game_data`). The UI asset provider and the control-map/region
//! loaders can migrate to it in a follow-up; that consolidation is intentionally out of scope here
//! and requires no crate-boundary change.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use dbpf::{IndexEntry, Package, ResourceId};
use thiserror::Error;
use walkdir::WalkDir;

/// DBPF package file suffix (matched case-insensitively).
pub const PACKAGE_SUFFIX: &str = "package";
/// Maximum directory depth walked below the `SimCityData` root.
pub const PACKAGE_SCAN_MAX_DEPTH: usize = 4;
/// Largest DBPF index entry count accepted before opening a package (`262_144`; the largest
/// installed `SimCityData` package indexes 17,512 entries). Bounds the index allocation in the
/// DBPF parser before any entry is read.
pub const MAX_PACKAGE_INDEX_ENTRIES: u32 = 262_144;
/// Largest stored payload (compressed or uncompressed) a single resource read may allocate
/// (`64 MiB`). Checked against the index entry and the current file length before allocation.
pub const MAX_RESOURCE_STORED_BYTES: u64 = 64 * 1024 * 1024;
/// Largest declared decompressed payload a compressed resource read may allocate (`64 MiB`).
/// Checked before `dbpf::refpack_decompress` allocates its output buffer (the installed EP1
/// template states are ~2.4 MiB raw).
pub const MAX_RESOURCE_DECOMPRESSED_BYTES: u64 = 64 * 1024 * 1024;
/// Non-game directory names skipped during the package scan.
pub const IGNORED_PACKAGE_DIRS: [&str; 7] = [
    "mods",
    "simoder",
    "simcityuserdata",
    "saves",
    "backup",
    "backups",
    "cache",
];

/// Errors returned while opening or reading the installed game-data packages.
#[derive(Debug, Error)]
pub enum GameDataError {
    /// The configured `SimCityData` path is absent or not a directory.
    #[error("SimCityData directory '{path}' does not exist or is not a directory")]
    MissingDirectory {
        /// Offending path.
        path: PathBuf,
    },
    /// No `*.package` files were found under the directory.
    #[error("no *.{PACKAGE_SUFFIX} files under '{path}'")]
    NoPackages {
        /// Scanned directory.
        path: PathBuf,
    },
    /// Packages were found but none could be opened as DBPF.
    #[error("no readable *.{PACKAGE_SUFFIX} under '{path}': {details}")]
    NoReadablePackages {
        /// Scanned directory.
        path: PathBuf,
        /// Per-package open failures.
        details: String,
    },
    /// An indexed resource could not be read or decompressed.
    #[error("failed reading resource {tgi} from '{path}': {detail}")]
    ReadFailed {
        /// Requested resource id.
        tgi: ResourceId,
        /// Package that owns the index entry.
        path: PathBuf,
        /// I/O or RefPack failure detail.
        detail: String,
    },
}

/// Canonical package ordering key: `(rank, lowercased path)`.
///
/// Higher rank wins (EP1 4, DLC 3, graphics 2, game 1, other 0). Among equal ranks the
/// lexicographically later path wins because packages are indexed in ascending key order.
pub fn package_sort_key(path: &Path) -> (u8, String) {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let rank = if name.contains("ep1") {
        4
    } else if name.contains("dlc") {
        3
    } else if name.contains("graphics") {
        2
    } else if name.contains("game") {
        1
    } else {
        0
    };
    (rank, path.to_string_lossy().to_ascii_lowercase())
}

/// Precedence rank of a package path: EP1 4, DLC 3, graphics 2, game 1, other 0.
pub fn package_rank(path: &Path) -> u8 {
    package_sort_key(path).0
}

/// Read a little-endian `u32` from a fixed header buffer at `offset`.
fn header_u32(header: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(
        header[offset..offset + 4]
            .try_into()
            .expect("four header bytes"),
    )
}

/// Validate the DBPF/DBBF header of `path` before `dbpf::Package::open` maps and indexes it.
///
/// The DBPF crate allocates its index entry vector from the header's `index_count`; a crafted
/// count (or an index pointing outside the file) must be refused here, before that allocation,
/// and reported as an unreadable package. Returns the file length for the post-open entry-range
/// check.
pub(crate) fn preflight_package(path: &Path) -> Result<u64, String> {
    let mut file = File::open(path).map_err(|error| format!("open failed: {error}"))?;
    let file_len = file
        .metadata()
        .map_err(|error| format!("metadata failed: {error}"))?
        .len();
    let mut header = [0u8; 120];
    let read_len = usize::try_from(file_len.min(header.len() as u64)).unwrap_or(header.len());
    file.read_exact(&mut header[..read_len])
        .map_err(|error| format!("header read failed: {error}"))?;
    let is_dbbf = match &header[..4] {
        b"DBPF" => false,
        b"DBBF" => true,
        _ => return Err("not a DBPF/DBBF package (bad magic)".to_string()),
    };
    let (header_len, reserved_at) = if is_dbbf {
        (120u64, 0x34)
    } else {
        (96u64, 0x3C)
    };
    if file_len < header_len {
        return Err(format!(
            "file truncated: DBPF/DBBF header needs {header_len} bytes, file is {file_len}"
        ));
    }
    let reserved = header_u32(&header, reserved_at);
    if reserved != 3 {
        return Err(format!(
            "corrupt header: reserved field at 0x{reserved_at:X} is {reserved}, expected 3"
        ));
    }
    let index_count = header_u32(&header, 0x24);
    if index_count == 0 {
        return Ok(file_len);
    }
    if index_count > MAX_PACKAGE_INDEX_ENTRIES {
        return Err(format!(
            "index declares {index_count} entries (limit {MAX_PACKAGE_INDEX_ENTRIES})"
        ));
    }
    let (index_offset, index_size) = if is_dbbf {
        (
            i64::from_le_bytes(header[0x38..0x40].try_into().expect("eight header bytes")) as u64,
            i64::from_le_bytes(header[0x28..0x30].try_into().expect("eight header bytes")) as u64,
        )
    } else {
        (
            u64::from(header_u32(&header, 0x40)),
            u64::from(header_u32(&header, 0x2C)),
        )
    };
    let index_end = index_offset
        .checked_add(index_size)
        .ok_or_else(|| "index range overflows u64".to_string())?;
    if index_offset < header_len || index_end > file_len {
        return Err(format!(
            "index range {index_offset}+{index_size} is outside the file (length {file_len})"
        ));
    }
    Ok(file_len)
}

/// File-backed package index: path plus indexed entries; the package file is reopened per read.
#[derive(Debug)]
struct PackageIndex {
    path: PathBuf,
    entries: HashMap<ResourceId, IndexEntry>,
}

impl PackageIndex {
    /// Read and decode one indexed resource using bounded file I/O.
    fn read(&self, tgi: ResourceId) -> Result<Option<Vec<u8>>, GameDataError> {
        let Some(entry) = self.entries.get(&tgi) else {
            return Ok(None);
        };
        let failed = |detail: String| GameDataError::ReadFailed {
            tgi,
            path: self.path.clone(),
            detail,
        };
        let stored_len = entry.stored_len();
        if stored_len > MAX_RESOURCE_STORED_BYTES {
            return Err(failed(format!(
                "stored length {stored_len} exceeds the {MAX_RESOURCE_STORED_BYTES}-byte resource cap"
            )));
        }
        let len = usize::try_from(stored_len)
            .map_err(|_| failed(format!("stored length {stored_len} overflows usize")))?;
        if entry.compressed && u64::from(entry.decompressed_size) > MAX_RESOURCE_DECOMPRESSED_BYTES
        {
            return Err(failed(format!(
                "declared decompressed size {} exceeds the {MAX_RESOURCE_DECOMPRESSED_BYTES}-byte resource cap",
                entry.decompressed_size
            )));
        }
        let mut file = File::open(&self.path).map_err(|error| failed(error.to_string()))?;
        let file_len = file
            .metadata()
            .map_err(|error| failed(format!("metadata failed: {error}")))?
            .len();
        let end = entry.offset.checked_add(stored_len).ok_or_else(|| {
            failed(format!(
                "resource offset {} + stored length {stored_len} overflows",
                entry.offset
            ))
        })?;
        if end > file_len {
            return Err(failed(format!(
                "resource range {}..{end} exceeds the file length {file_len}",
                entry.offset
            )));
        }
        file.seek(SeekFrom::Start(entry.offset))
            .map_err(|error| failed(error.to_string()))?;
        let mut bytes = vec![0; len];
        file.read_exact(&mut bytes)
            .map_err(|error| failed(error.to_string()))?;
        if entry.compressed {
            let output_len = usize::try_from(entry.decompressed_size).map_err(|_| {
                failed(format!(
                    "declared decompressed size {} overflows usize",
                    entry.decompressed_size
                ))
            })?;
            let decoded = dbpf::refpack_decompress(&bytes, output_len)
                .map_err(|error| failed(format!("RefPack decode failed: {error}")))?;
            if decoded.len() as u64 > MAX_RESOURCE_DECOMPRESSED_BYTES {
                return Err(failed(format!(
                    "decompressed length {} exceeds the {MAX_RESOURCE_DECOMPRESSED_BYTES}-byte resource cap",
                    decoded.len()
                )));
            }
            Ok(Some(decoded))
        } else {
            Ok(Some(bytes))
        }
    }
}

/// Read-only index over `<SimCityData>/*.package` and resource reader.
///
/// The index is built once per directory; resource payloads are read through the owning package
/// file only when requested. Lookup precedence is the package ranking documented at module level.
#[derive(Debug, Default)]
pub struct GameDataProvider {
    packages: Vec<PackageIndex>,
    by_tgi: HashMap<ResourceId, (usize, ResourceId)>,
    by_type_instance: HashMap<(u32, u32), (usize, ResourceId)>,
    by_instance: HashMap<u32, (usize, ResourceId)>,
    failed_packages: Vec<String>,
}

impl GameDataProvider {
    /// Discover the `SimCityData` package paths in deterministic provider precedence order.
    ///
    /// The returned list is sorted from lowest to highest precedence (EP1 > DLC > graphics > game
    /// and other last, ties by lowercased path) and deduplicated by case-insensitive path, matching
    /// [`GameDataProvider::open_data_dir`]'s indexing order. It does not open or validate packages.
    ///
    /// # Errors
    ///
    /// Returns [`GameDataError::MissingDirectory`] when `simcity_data_dir` is not a directory and
    /// [`GameDataError::NoPackages`] when the scan finds no `*.package` files.
    pub fn discover_packages(simcity_data_dir: &Path) -> Result<Vec<PathBuf>, GameDataError> {
        if !simcity_data_dir.is_dir() {
            return Err(GameDataError::MissingDirectory {
                path: simcity_data_dir.to_path_buf(),
            });
        }
        let mut paths = Vec::new();
        for entry in WalkDir::new(simcity_data_dir)
            .follow_links(false)
            .max_depth(PACKAGE_SCAN_MAX_DEPTH)
            .into_iter()
            .filter_map(Result::ok)
        {
            if entry.file_type().is_symlink() {
                continue;
            }
            let path = entry.path();
            if path.is_dir() {
                continue;
            }
            // Only components below the scanned SimCityData root are ignored; an install/custom
            // path whose ancestor happens to be named `mods`, `cache`, etc. still scans normally.
            let in_ignored_dir = path.strip_prefix(simcity_data_dir).is_ok_and(|relative| {
                relative.components().any(|component| {
                    let name = component.as_os_str().to_string_lossy().to_ascii_lowercase();
                    IGNORED_PACKAGE_DIRS.contains(&name.as_str())
                })
            });
            if in_ignored_dir {
                continue;
            }
            if path
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| extension.eq_ignore_ascii_case(PACKAGE_SUFFIX))
            {
                paths.push(path.to_path_buf());
            }
        }
        if paths.is_empty() {
            return Err(GameDataError::NoPackages {
                path: simcity_data_dir.to_path_buf(),
            });
        }
        paths.sort_by_key(|path| package_sort_key(path));
        let mut seen = HashSet::new();
        paths.retain(|path| seen.insert(path.to_string_lossy().to_ascii_lowercase()));
        Ok(paths)
    }

    /// Index every `*.package` under `simcity_data_dir` without extracting files to disk.
    ///
    /// # Errors
    ///
    /// Returns [GameDataError::MissingDirectory] when `simcity_data_dir` is not a directory,
    /// [GameDataError::NoPackages] when the scan finds no packages, and
    /// [GameDataError::NoReadablePackages] when every discovered package fails to open.
    pub fn open_data_dir(simcity_data_dir: &Path) -> Result<Self, GameDataError> {
        let paths = Self::discover_packages(simcity_data_dir)?;

        let mut provider = Self::default();
        for path in paths {
            let file_len = match preflight_package(&path) {
                Ok(len) => len,
                Err(detail) => {
                    provider
                        .failed_packages
                        .push(format!("{}: {detail}", path.display()));
                    continue;
                }
            };
            let package = match Package::open(&path) {
                Ok(package) => package,
                Err(error) => {
                    provider
                        .failed_packages
                        .push(format!("{}: {error}", path.display()));
                    continue;
                }
            };
            if package.entries().len() > MAX_PACKAGE_INDEX_ENTRIES as usize {
                provider.failed_packages.push(format!(
                    "{}: index has more than {MAX_PACKAGE_INDEX_ENTRIES} entries",
                    path.display()
                ));
                continue;
            }
            let entries_out_of_range = package.entries().iter().find_map(|entry| {
                let stored_len = entry.stored_len();
                match entry.offset.checked_add(stored_len) {
                    Some(end) if end <= file_len => None,
                    Some(end) => Some(format!(
                        "index entry {} range {}..{end} is outside the file (length {file_len})",
                        entry.id, entry.offset
                    )),
                    None => Some(format!(
                        "index entry {} range {}..+{stored_len} overflows",
                        entry.id, entry.offset
                    )),
                }
            });
            if let Some(detail) = entries_out_of_range {
                provider
                    .failed_packages
                    .push(format!("{}: {detail}", path.display()));
                continue;
            }
            let package_index = provider.packages.len();
            let mut entries = HashMap::new();
            for entry in package.entries() {
                let id = entry.id;
                // Index in ascending precedence, so later packages overwrite lower-ranked ones.
                provider.by_tgi.insert(id, (package_index, id));
                provider
                    .by_type_instance
                    .insert((id.type_id, id.instance), (package_index, id));
                provider
                    .by_instance
                    .insert(id.instance, (package_index, id));
                entries.entry(id).or_insert_with(|| entry.clone());
            }
            provider.packages.push(PackageIndex { path, entries });
        }
        if provider.packages.is_empty() {
            return Err(GameDataError::NoReadablePackages {
                path: simcity_data_dir.to_path_buf(),
                details: provider.failed_packages.join("; "),
            });
        }
        Ok(provider)
    }

    /// Number of readable packages in the index.
    pub fn package_count(&self) -> usize {
        self.packages.len()
    }

    /// Per-package open failures recorded while indexing (non-fatal).
    pub fn failed_packages(&self) -> &[String] {
        &self.failed_packages
    }

    /// Whether the index contains no readable packages.
    pub fn is_empty(&self) -> bool {
        self.packages.is_empty()
    }

    /// Resolve an exact TGI to the highest-precedence indexed package entry, if present.
    pub fn lookup(&self, tgi: ResourceId) -> Option<ResourceId> {
        self.by_tgi.get(&tgi).map(|&(_, id)| id)
    }

    /// Whether an exact TGI is indexed.
    pub fn contains(&self, tgi: ResourceId) -> bool {
        self.by_tgi.contains_key(&tgi)
    }

    /// Decompressed size of an exact TGI, when indexed.
    pub fn resource_size(&self, tgi: ResourceId) -> Option<u32> {
        let &(package_index, id) = self.by_tgi.get(&tgi)?;
        self.packages[package_index]
            .entries
            .get(&id)
            .map(|entry| entry.decompressed_size)
    }

    /// Read and decompress an exact TGI, discarding read errors as `None`.
    ///
    /// Prefer [Self::try_read_resource] when the caller must distinguish a missing resource from
    /// an unreadable/corrupt one.
    pub fn read_resource(&self, tgi: ResourceId) -> Option<Vec<u8>> {
        self.try_read_resource(tgi).ok().flatten()
    }

    /// Read and decompress an exact TGI, reporting I/O or RefPack failures.
    ///
    /// Returns `Ok(None)` when no package indexes the TGI.
    ///
    /// # Errors
    ///
    /// Returns [GameDataError::ReadFailed] when the owning package file cannot be opened, seeked
    /// or read, or its RefPack payload cannot be decoded.
    pub fn try_read_resource(&self, tgi: ResourceId) -> Result<Option<Vec<u8>>, GameDataError> {
        let Some(&(package_index, id)) = self.by_tgi.get(&tgi) else {
            return Ok(None);
        };
        self.packages[package_index].read(id)
    }

    /// Resolve `(type, instance)` to the highest-precedence indexed TGI, ignoring group.
    pub fn lookup_type_instance(&self, type_id: u32, instance: u32) -> Option<ResourceId> {
        self.by_type_instance
            .get(&(type_id, instance))
            .map(|&(_, id)| id)
    }

    /// Read a resource by `(type, instance)` from the highest-precedence package.
    pub fn read_type_instance(&self, type_id: u32, instance: u32) -> Option<(ResourceId, Vec<u8>)> {
        let id = self.lookup_type_instance(type_id, instance)?;
        let bytes = self.read_resource(id)?;
        Some((id, bytes))
    }

    /// Resolve an `instance` to the highest-precedence indexed TGI, ignoring type and group.
    pub fn lookup_instance(&self, instance: u32) -> Option<ResourceId> {
        self.by_instance.get(&instance).map(|&(_, id)| id)
    }

    /// Read a resource by `instance` from the highest-precedence package (UI font fallback).
    pub fn read_instance(&self, instance: u32) -> Option<(ResourceId, Vec<u8>)> {
        let id = self.lookup_instance(instance)?;
        let bytes = self.read_resource(id)?;
        Some((id, bytes))
    }
}
