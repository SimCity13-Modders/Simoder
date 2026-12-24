#![forbid(unsafe_code)]

//! Pure routing for the native-host mod scan (`win32_native::scan_and_load_native_mods`).
//!
//! The startup log has two discovery passes: `ModManager` (schema-aware, enrols Schema 4 region
//! mods and hands them to the region loader) and the native-host scan in `win32_native.rs`, which
//! looks for `[native]` DLL declarations in schema-2/3 `mod.toml` files. The native scan used to
//! feed Schema 4 `mod.toml` (`schemaVersion = 4`, `contract = "simoder.region"`) to the generic
//! parser and logged the misleading `Skipped mod directory … manifest TOML parse error: unknown
//! field 'contract'` warning. Schema 4 has no `[native]`/script
//! block at all, so the native scan must never parse those manifests: it skips Schema 4
//! directories (Debug line) and leaves them to the ModManager/region loader. Native loading for
//! schema-2/3 mods is unchanged.

use std::path::Path;

use simoder_mods::schema4::detect_mod_route;

/// How the native-host scan treats one `mods/<dir>` entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NativeScanDisposition {
    /// Schema 4 region mod: no `[native]` declaration exists in Schema 4; skip it before the
    /// generic manifest parser and let the region loader own it.
    Schema4Region,
    /// Generic schema-2/3 (or `simoder.base`) mod: existing generic manifest/native path.
    Generic,
}

/// Classify one `mods/<dir>` entry for the native-host scan using the shared route detector.
///
/// Read-only and infallible: a malformed Schema 4 manifest still detects as Schema 4 (tolerant
/// `schemaVersion = 4` scan) and is skipped here; the validator reports `invalid-manifest` through
/// the ModManager/region-loader path instead of the native scan's generic parse error.
pub(crate) fn native_scan_disposition(directory: &Path) -> NativeScanDisposition {
    if detect_mod_route(directory).is_schema4() {
        NativeScanDisposition::Schema4Region
    } else {
        NativeScanDisposition::Generic
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, relative: &str, text: &str) {
        let path = root.join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn schema4_directories_are_skipped_before_the_generic_parser() {
        let root = tempfile::tempdir().unwrap();
        let valid = root.path().join("simoder.schema4-superflat");
        write(
            &valid,
            "mod.toml",
            "schemaVersion = 4\ncontract = \"simoder.region\"\n\n[[regions]]\nname = \"superflat\"\n",
        );
        assert_eq!(
            native_scan_disposition(&valid),
            NativeScanDisposition::Schema4Region
        );

        // Malformed Schema 4 manifest: tolerant route detection still returns Schema4, so the
        // native scan skips it silently (the validator reports invalid-manifest via the loader).
        let broken = root.path().join("simoder.schema4-broken");
        write(
            &broken,
            "mod.toml",
            "schemaVersion = 4\ncontract = [broken\n",
        );
        assert_eq!(
            native_scan_disposition(&broken),
            NativeScanDisposition::Schema4Region
        );
    }

    #[test]
    fn generic_and_legacy_mods_keep_the_existing_native_scan_path() {
        let root = tempfile::tempdir().unwrap();
        // Schema 2 authoring mod with a native declaration stays on the generic path.
        let schema2 = root.path().join("native-mod");
        write(
            &schema2,
            "mod.toml",
            "schemaVersion = 2\nformat = \"simoder.authoring\"\n\n[metadata]\nid = \"example.native\"\nname = \"Native\"\nversion = \"1.0.0\"\nauthor = \"t\"\n",
        );
        assert_eq!(
            native_scan_disposition(&schema2),
            NativeScanDisposition::Generic
        );

        // Legacy region.toon mod (schema-2 manifest + region.toon) keeps the generic path.
        let legacy = root.path().join("simoder.superflat-region");
        write(
            &legacy,
            "mod.toml",
            "schemaVersion = 2\nformat = \"simoder.authoring\"\n\n[metadata]\nid = \"simoder.superflat-region\"\nname = \"SuperFlat\"\nversion = \"1.0.0\"\nauthor = \"t\"\n",
        );
        write(&legacy, "region.toon", "region:\n  id: superflat\n");
        assert_eq!(
            native_scan_disposition(&legacy),
            NativeScanDisposition::Generic
        );

        // A plain/empty directory is not Schema 4: the generic scan reports it as before.
        let empty = root.path().join("empty-dir");
        std::fs::create_dir_all(&empty).unwrap();
        assert_eq!(
            native_scan_disposition(&empty),
            NativeScanDisposition::Generic
        );
    }
}
