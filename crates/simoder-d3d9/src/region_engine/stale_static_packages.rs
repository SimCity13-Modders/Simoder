#![forbid(unsafe_code)]

//! Read-only detection of stale static `000_*.package` region packages in `SimCityData`.
//!
//! Older Simoder builds copied the mod's region package into `SimCityData\` as a static
//! `000_*.package` (for example `000_superflat_region.package`) so the game would load it. The
//! current loader streams the region package from `mods/<mod>/assets/` (`region.toon ->
//! resources[]` at `REGION_PACKAGE_PRIORITY`), and `region_slots.toon` is a loader-side sidecar,
//! **not** the game's region list. A leftover static `000_*.package` is still discovered by the
//! game as a region template beside the retail catalogue — its `OpenSCPHalfCoast` template has
//! `priority_order 1`, which can make the mod region appear in place of a retail region.
//!
//! The loader's contract stays fail-closed: it **never deletes, moves or renames** game files and
//! does not migrate anything. This module only reports what it sees so the stale deploy is visible
//! in the loader log: [`scan_stale_static_packages`] lists non-stock `000_*.package` files in
//! `SimCityData` (bounded, read-only, no symlink following), [`stale_static_package_warning`]
//! renders the named diagnostic (file name + "not the game's region list" pointer), and
//! [`warn_stale_static_packages`] emits one `Warning` per file through the loader log. The manual
//! repair procedure is documented in `docs/architecture/region-engine.md` ("The slot sidecar is
//! not the game's region list").

use std::fs;
use std::path::Path;

#[cfg(all(windows, not(test)))]
use simoder_core::{LogLevel, LogSourceType};

/// File-name prefix of a stale static region-package deploy (`000_*.package`).
pub const STALE_STATIC_PREFIX: &str = "000_";
/// File-name suffix of a region package.
pub const PACKAGE_SUFFIX: &str = ".package";
/// Maximum directory entries examined in one scan; the diagnostic stays bounded on a huge or
/// hostile `SimCityData` directory.
pub const MAX_SCAN_ENTRIES: usize = 4096;
/// Loader-log context used for the diagnostic (matches the region engine's other lines).
pub const LOG_CONTEXT: &str = "simoder.region";

/// List non-stock static `000_*.package` files directly in `simcity_data`.
///
/// Read-only and infallible: a missing/unreadable directory yields an empty list; only regular
/// files are considered (directories, symlinks and reparse points are not followed or reported);
/// names are matched case-insensitively on the `000_` prefix and `.package` suffix; the result is
/// sorted and deduplicated. At most [`MAX_SCAN_ENTRIES`] directory entries are inspected.
pub fn scan_stale_static_packages(simcity_data: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(simcity_data) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for entry in entries.take(MAX_SCAN_ENTRIES).flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let lower = name.to_ascii_lowercase();
        if lower.starts_with(STALE_STATIC_PREFIX) && lower.ends_with(PACKAGE_SUFFIX) {
            names.push(name);
        }
    }
    names.sort();
    names.dedup();
    names
}

/// Render the named warning line for one non-stock `000_*.package`.
///
/// The message names the file, states that a static package is not the game's region list, warns
/// that it can shadow a retail region, and points to the manual repair without implying that the
/// loader will touch game data.
pub fn stale_static_package_warning(name: &str) -> String {
    format!(
        "non-stock static region package '{name}' detected in SimCityData: it is not the game's \
         region list (a stale pre-streaming deploy; loaded as a region template beside the retail \
         catalogue it can shadow a vanilla region, #78). Move it outside SimCityData manually \
         after closing the game; Simoder never deletes, moves or renames game files (see \
         region-engine 'The slot sidecar is not the game's region list')"
    )
}

/// Emit one read-only `Warning` per non-stock `000_*.package` in `simcity_data`.
///
/// Returns the number of warnings emitted; never writes, deletes or renames anything.
pub fn warn_stale_static_packages(simcity_data: &Path) -> usize {
    let names = scan_stale_static_packages(simcity_data);
    for name in &names {
        emit_stale_static_warning(name);
    }
    names.len()
}

/// Emit one warning through the loader log (Windows runtime only; unit tests and host builds
/// keep the pure scan/format helpers and skip the global log sink).
#[cfg(all(windows, not(test)))]
fn emit_stale_static_warning(name: &str) {
    crate::win32_loader::emit_log(
        LogLevel::Warning,
        LogSourceType::Loader,
        LOG_CONTEXT,
        &stale_static_package_warning(name),
    );
}

/// No-op diagnostic sink outside the Windows loader.
#[cfg(any(not(windows), test))]
fn emit_stale_static_warning(_name: &str) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, bytes: &[u8]) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, bytes).unwrap();
    }

    #[test]
    fn detects_only_non_stock_000_packages_sorted_and_ignores_directories_and_other_files() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("SimCityData");
        // Stock packages and unrelated files are never reported.
        for stock in [
            "SimCity_App.package",
            "SimCity_Game.package",
            "SimCity_RegionTerrain0.package",
            "SimCityDataEP1.package",
        ] {
            write(&data.join(stock), b"stock");
        }
        write(&data.join("notes.txt"), b"not a package");
        write(
            &data.join("100_other.package"),
            b"not the 000_ deploy prefix",
        );
        // A directory named like a stale deploy is ignored (no recursion, no matches).
        fs::create_dir_all(data.join("000_directory.package")).unwrap();
        // Stale static deploys: reported by exact name, case-insensitive on the pattern.
        write(&data.join("000_superflat_region.package"), b"stale");
        write(
            &data.join("000_Simoder_Surface_8192_Override.PACKAGE"),
            b"stale",
        );

        let found = scan_stale_static_packages(&data);
        assert_eq!(
            found,
            vec![
                "000_Simoder_Surface_8192_Override.PACKAGE".to_string(),
                "000_superflat_region.package".to_string(),
            ]
        );
    }

    #[test]
    fn missing_or_non_directory_paths_yield_no_findings() {
        let root = tempfile::tempdir().unwrap();
        assert!(scan_stale_static_packages(&root.path().join("does-not-exist")).is_empty());
        let file = root.path().join("SimCityData");
        fs::write(&file, b"not a directory").unwrap();
        assert!(scan_stale_static_packages(&file).is_empty());
        assert!(scan_stale_static_packages(root.path()).is_empty());
    }

    #[test]
    fn warning_names_the_file_and_the_not_the_region_list_pointer() {
        let line = stale_static_package_warning("000_superflat_region.package");
        for needle in [
            "000_superflat_region.package",
            "not the game's region list",
            "SimCityData",
            "shadow a vanilla region",
            "#78",
            "never deletes, moves or renames game files",
            "The slot sidecar is not the game's region list",
        ] {
            assert!(line.contains(needle), "missing {needle:?} in: {line}");
        }
    }

    #[test]
    fn scan_is_read_only_and_leaves_the_directory_unchanged() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("SimCityData");
        write(&data.join("000_stale.package"), b"stale-bytes");
        write(&data.join("SimCity_App.package"), b"stock-bytes");
        let before: Vec<(String, Vec<u8>)> = {
            let mut entries: Vec<_> = fs::read_dir(&data)
                .unwrap()
                .map(|entry| {
                    let entry = entry.unwrap();
                    let name = entry.file_name().to_string_lossy().into_owned();
                    (name, fs::read(entry.path()).unwrap())
                })
                .collect();
            entries.sort();
            entries
        };
        assert_eq!(
            scan_stale_static_packages(&data),
            vec!["000_stale.package".to_string()]
        );
        let after: Vec<(String, Vec<u8>)> = {
            let mut entries: Vec<_> = fs::read_dir(&data)
                .unwrap()
                .map(|entry| {
                    let entry = entry.unwrap();
                    let name = entry.file_name().to_string_lossy().into_owned();
                    (name, fs::read(entry.path()).unwrap())
                })
                .collect();
            entries.sort();
            entries
        };
        assert_eq!(
            before, after,
            "detection must not create, delete, move or modify files"
        );
    }
}
