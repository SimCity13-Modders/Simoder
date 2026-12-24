#![forbid(unsafe_code)]

//! Pure `[native]` DLL candidate inspection shared by startup admission (`win32_native`) and the
//! Mods UI Refresh path.
//!
//! Both callers must route directories through [`native_scan_policy`], load manifests with the
//! same strict generic parser, and validate DLL bytes with the same PE32 + SHA-256 checks. This
//! module owns that per-directory inspection so Refresh can rebuild candidates without duplicating
//! startup validation or auto-loading a module.

use std::fs;
use std::path::{Path, PathBuf};

use simoder_core::{Digest, Sha256, hex};
use simoder_mods::{
    MAX_NATIVE_SOURCE_DLL_BYTES, NativeModStatus, NativeModUiRecord, NativeTrustDecision,
    NativeTrustStore, RESERVED_BASE_MOD_ID, load_base_mod_definition, load_mod_definition,
    reject_reparse_or_symlink,
};

use crate::native_scan_policy::{NativeScanDisposition, native_scan_disposition};
use crate::pe::Pe32Image;
use crate::runtime::NativeModCandidateState;

/// One validated generic manifest that declares a `[native]` DLL entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DiscoveredNativeMod {
    /// Canonical mod identifier (`metadata.id`).
    pub mod_id: String,
    /// Display name (`metadata.name`).
    pub name: String,
    /// Semantic mod version string (`metadata.version`).
    pub version: String,
    /// Whether the manifest also declares a `[scripts]` entry.
    pub has_scripts: bool,
    /// Normalized relative DLL entry path declared under `[native]`.
    pub entry: String,
    /// Verified safe absolute path to the declared DLL.
    pub dll_path: PathBuf,
    /// Optional manifest SHA-256 pin for the DLL bytes.
    pub expected_sha256: Option<String>,
}

/// Outcome of validating one discovered `[native]` DLL artifact on disk.
pub(crate) enum NativeDllVerification {
    /// PE32 parsing, size bounds, and the optional manifest SHA-256 pin all passed.
    Verified {
        /// Raw DLL bytes available for staging/admission by an explicit approval path.
        bytes: Vec<u8>,
        /// Parsed PE32 `SizeOfImage` in bytes.
        mapped_image_bytes: usize,
        /// Lowercase SHA-256 hex digest of `bytes`.
        sha256: String,
    },
    /// PE32 parsing, size bounds, or the manifest SHA-256 pin failed.
    Failed {
        /// Lowercase SHA-256 when readable, or empty when the file could not be validated.
        sha256: String,
        /// Parsed PE32 `SizeOfImage` when parsing succeeded before a SHA mismatch.
        mapped_image_bytes: u32,
        /// On-disk byte length when the DLL bytes were readable.
        source_size_bytes: u64,
        /// Human-readable failure diagnostic shown in the Mods UI.
        diagnostic: String,
    },
}

/// Classification of one directory entry under the mods root for `[native]` discovery.
pub(crate) enum NativeDirectoryInspection {
    /// Schema 4 region mod skipped before the generic manifest parser.
    Schema4Region {
        /// Directory leaf name.
        dir_name: String,
        /// Whether the directory contains any `.dll` file (startup warns about it).
        has_dll: bool,
    },
    /// Generic manifest failed strict validation.
    InvalidManifest {
        /// Directory leaf name.
        dir_name: String,
        /// Manifest/validation error text.
        error: String,
        /// Whether the directory contains any `.dll` file (startup warns about it).
        has_dll: bool,
    },
    /// Valid generic manifest with no `[native]` declaration.
    NoNativeDeclaration {
        /// Canonical mod identifier.
        mod_id: String,
        /// Semantic mod version string.
        version: String,
        /// Whether the manifest declares a `[scripts]` entry.
        has_scripts: bool,
        /// Whether the directory contains any `.dll` file (startup warns about it).
        has_dll: bool,
    },
    /// Valid generic manifest declaring a `[native]` DLL.
    Native(DiscoveredNativeMod),
}

/// Return `true` when `dir` contains at least one regular `.dll` file.
fn has_any_dll_file(dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let path = entry.path();
        path.is_file()
            && path
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| extension.eq_ignore_ascii_case("dll"))
    })
}

/// Enumerate and inspect every `mods/<dir>` entry for `[native]` declarations in sorted order.
///
/// Symlinks/reparse points, non-directories, and the reserved `cache` directory are ignored.
/// Schema 4 region mods are reported without invoking the generic parser. Generic manifests are
/// loaded strictly; a `[native]` declaration is returned as [`DiscoveredNativeMod`] metadata
/// without reading DLL bytes until [`verify_native_dll`] is called by the caller.
pub(crate) fn scan_native_mod_directories(
    mods_root: &Path,
) -> std::io::Result<Vec<NativeDirectoryInspection>> {
    let entries = fs::read_dir(mods_root)?;
    let mut dirs: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    dirs.sort();

    let mut inspections = Vec::with_capacity(dirs.len());
    for dir in dirs {
        let Ok(meta) = reject_reparse_or_symlink(&dir) else {
            continue;
        };
        if !meta.is_dir() {
            continue;
        }
        let dir_name = dir
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("unknown")
            .to_string();
        if dir_name.eq_ignore_ascii_case("cache") {
            continue;
        }

        if native_scan_disposition(&dir) == NativeScanDisposition::Schema4Region {
            inspections.push(NativeDirectoryInspection::Schema4Region {
                dir_name,
                has_dll: has_any_dll_file(&dir),
            });
            continue;
        }

        let definition = if dir_name.eq_ignore_ascii_case(RESERVED_BASE_MOD_ID) {
            load_base_mod_definition(&dir)
        } else {
            load_mod_definition(&dir)
        };
        let definition = match definition {
            Ok(definition) => definition,
            Err(error) => {
                inspections.push(NativeDirectoryInspection::InvalidManifest {
                    dir_name,
                    error: error.to_string(),
                    has_dll: has_any_dll_file(&dir),
                });
                continue;
            }
        };

        let has_scripts = definition.scripts().is_some();
        if let Some(native) = definition.native() {
            let entry = native.entry.clone();
            let dll_path = native.resolved_path.clone();
            let expected_sha256 = native.expected_sha256.clone();
            inspections.push(NativeDirectoryInspection::Native(DiscoveredNativeMod {
                mod_id: definition.manifest.id,
                name: definition.manifest.name,
                version: definition.manifest.version,
                has_scripts,
                entry,
                dll_path,
                expected_sha256,
            }));
        } else {
            inspections.push(NativeDirectoryInspection::NoNativeDeclaration {
                mod_id: definition.manifest.id,
                version: definition.manifest.version,
                has_scripts,
                has_dll: has_any_dll_file(&dir),
            });
        }
    }
    Ok(inspections)
}

/// Read and validate one DLL as a bounded, non-reparse-point x86 PE32 image.
///
/// Returns `(bytes, mapped_image_bytes, sha256)` on success; all read, size, symlink, and PE32
/// validation failures return a diagnostic string suitable for the Mods UI.
pub(crate) fn read_verified_pe32(dll_path: &Path) -> Result<(Vec<u8>, usize, String), String> {
    let meta = reject_reparse_or_symlink(dll_path).map_err(|error| error.to_string())?;
    if !meta.is_file() {
        return Err("target is not an ordinary file".into());
    }
    let bytes = fs::read(dll_path).map_err(|error| format!("read failed: {error}"))?;
    if bytes.is_empty() || bytes.len() > MAX_NATIVE_SOURCE_DLL_BYTES {
        return Err("file size out of bounds".into());
    }
    let mapped_image_bytes = Pe32Image::parse(&bytes)
        .map_err(|error| format!("PE32 validation failed ({error})"))?
        .image_size() as usize;
    let sha256 = hex::encode(Sha256::digest(&bytes));
    Ok((bytes, mapped_image_bytes, sha256))
}

/// Verify one `[native]` declaration's DLL bytes and optional manifest SHA-256 pin.
///
/// On a SHA-256 pin mismatch the returned failure still carries the observed digest, mapped image
/// size, and source length so startup/refresh candidates report the exact on-disk artifact.
pub(crate) fn verify_native_dll(declaration: &DiscoveredNativeMod) -> NativeDllVerification {
    let (bytes, mapped_image_bytes, sha256) = match read_verified_pe32(&declaration.dll_path) {
        Ok(verified) => verified,
        Err(diagnostic) => {
            return NativeDllVerification::Failed {
                sha256: String::new(),
                mapped_image_bytes: 0,
                source_size_bytes: 0,
                diagnostic,
            };
        }
    };
    if let Some(pinned) = &declaration.expected_sha256
        && !pinned.eq_ignore_ascii_case(&sha256)
    {
        return NativeDllVerification::Failed {
            sha256,
            mapped_image_bytes: mapped_image_bytes as u32,
            source_size_bytes: bytes.len() as u64,
            diagnostic: format!(
                "manifest sha256 mismatch against disk bytes for '{}'",
                declaration.entry
            ),
        };
    }
    NativeDllVerification::Verified {
        bytes,
        mapped_image_bytes,
        sha256,
    }
}

/// Build the non-loading candidate state for one `[native]` declaration during Mods UI Refresh.
///
/// PE32/SHA-256 failures become [`NativeModStatus::Failed`]; an explicit `denied` entry in
/// `native_trust.toon` becomes [`NativeModStatus::Denied`]; every other candidate stays
/// [`NativeModStatus::PendingApproval`] (including previously approved hashes) because Refresh
/// never auto-loads a DLL. The user's approval click performs admission.
fn refreshed_candidate_state(
    declaration: &DiscoveredNativeMod,
    trust_path: &Path,
    trust_store: &NativeTrustStore,
) -> NativeModCandidateState {
    match verify_native_dll(declaration) {
        NativeDllVerification::Failed {
            sha256,
            mapped_image_bytes,
            source_size_bytes,
            diagnostic,
        } => NativeModCandidateState {
            record: NativeModUiRecord {
                mod_id: declaration.mod_id.clone(),
                name: declaration.name.clone(),
                version: declaration.version.clone(),
                entry: declaration.entry.clone(),
                sha256,
                status: NativeModStatus::Failed,
                diagnostic: Some(diagnostic),
            },
            dll_path: declaration.dll_path.clone(),
            mapped_image_bytes,
            source_size_bytes,
            owner: None,
            trust_path: trust_path.to_path_buf(),
        },
        NativeDllVerification::Verified {
            bytes,
            mapped_image_bytes,
            sha256,
        } => {
            let status = match trust_store.decision_for(&declaration.mod_id, &sha256) {
                Some(NativeTrustDecision::Denied) => NativeModStatus::Denied,
                Some(NativeTrustDecision::Approved) | None => NativeModStatus::PendingApproval,
            };
            NativeModCandidateState {
                record: NativeModUiRecord {
                    mod_id: declaration.mod_id.clone(),
                    name: declaration.name.clone(),
                    version: declaration.version.clone(),
                    entry: declaration.entry.clone(),
                    sha256,
                    status,
                    diagnostic: None,
                },
                dll_path: declaration.dll_path.clone(),
                mapped_image_bytes: mapped_image_bytes as u32,
                source_size_bytes: bytes.len() as u64,
                owner: None,
                trust_path: trust_path.to_path_buf(),
            }
        }
    }
}

/// Scan `mods_root` and build the complete non-loading candidate list for Mods UI Refresh.
///
/// Directories without a valid `[native]` declaration are omitted so reconciliation removes any
/// stale non-active candidates. The returned candidates are only `PendingApproval`, `Denied`, or
/// `Failed`; no DLL is staged, loaded, or admitted here.
pub(crate) fn scan_refreshed_native_candidates(
    mods_root: &Path,
    trust_store: &NativeTrustStore,
    trust_path: &Path,
) -> std::io::Result<Vec<NativeModCandidateState>> {
    let mut candidates = Vec::new();
    for inspection in scan_native_mod_directories(mods_root)? {
        if let NativeDirectoryInspection::Native(declaration) = inspection {
            candidates.push(refreshed_candidate_state(
                &declaration,
                trust_path,
                trust_store,
            ));
        }
    }
    Ok(candidates)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, relative: &str, content: &[u8]) {
        let path = root.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create test directory");
        }
        fs::write(path, content).expect("write test file");
    }

    /// Non-native routing keeps its skip/error metadata for startup logging and Refresh omission.
    #[test]
    fn refresh_scan_classifies_schema4_invalid_and_non_native_directories() {
        let temp = tempfile::tempdir().expect("tempdir");
        let mods_root = temp.path().join("mods");

        let schema4 = mods_root.join("a-schema4");
        write(
            &schema4,
            "mod.toml",
            b"schemaVersion = 4\ncontract = \"simoder.region\"\n",
        );
        write(&schema4, "stray.dll", b"not-loaded");

        let invalid = mods_root.join("b-invalid");
        write(&invalid, "mod.toml", b"this = [not valid toml");
        write(&invalid, "broken.dll", b"not-loaded");

        let scripted = mods_root.join("c-script");
        write(
            &scripted,
            "mod.toml",
            b"schemaVersion = 2\nformat = \"simoder.authoring\"\n\n\
              [metadata]\nid = \"refresh.non-native\"\nname = \"Non Native\"\n\
              version = \"1.2.3\"\nauthor = \"tester\"\n\n\
              [scripts]\nlanguage = \"luau\"\nentry = \"scripts/init.luau\"\n",
        );
        write(&scripted, "scripts/init.luau", b"return {}");
        write(&scripted, "stray.dll", b"not-loaded");

        let inspections = scan_native_mod_directories(&mods_root).expect("scan directories");
        assert_eq!(inspections.len(), 3);

        let mut saw_schema4 = false;
        let mut saw_invalid = false;
        let mut saw_non_native = false;
        for inspection in inspections {
            match inspection {
                NativeDirectoryInspection::Schema4Region { dir_name, has_dll } => {
                    assert_eq!(dir_name, "a-schema4");
                    assert!(has_dll);
                    saw_schema4 = true;
                }
                NativeDirectoryInspection::InvalidManifest {
                    dir_name,
                    error,
                    has_dll,
                } => {
                    assert_eq!(dir_name, "b-invalid");
                    assert!(!error.is_empty());
                    assert!(has_dll);
                    saw_invalid = true;
                }
                NativeDirectoryInspection::NoNativeDeclaration {
                    mod_id,
                    version,
                    has_scripts,
                    has_dll,
                } => {
                    assert_eq!(mod_id, "refresh.non-native");
                    assert_eq!(version, "1.2.3");
                    assert!(has_scripts);
                    assert!(has_dll);
                    saw_non_native = true;
                }
                NativeDirectoryInspection::Native(_) => {
                    panic!("scripted directory has no [native] declaration")
                }
            }
        }
        assert!(saw_schema4 && saw_invalid && saw_non_native);

        let trust_path = temp.path().join("native_trust.toon");
        let candidates =
            scan_refreshed_native_candidates(&mods_root, &NativeTrustStore::new(), &trust_path)
                .expect("scan refreshed candidates");
        assert!(candidates.is_empty());
    }
}
