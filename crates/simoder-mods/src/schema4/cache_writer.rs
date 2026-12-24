#![forbid(unsafe_code)]

//! Derived-cache writer for synthesized Schema 4 regions.
//!
//! The mount plan only *planned* the derived-cache directory. This module publishes a [`MountedRegion`]'s
//! cache receipt into that planned directory. The cache is **receipt-only**: the derived package
//! stays in memory ([`MountedRegion::package`]) and is rebuilt by synthesis on every mount, so the
//! cache directory never contains a DBPF `.package`/`.scmod` container:
//!
//! - `manifest.json` — the deterministic receipt bytes ([`DerivedManifest::to_json_bytes`]) with
//!   the v3 per-entry `delivery` lane and the overlay state-bundle `state_digest`. The receipt
//!   records every planned entry's TGI, size and SHA-256 (and the digest of the in-memory derived
//!   package) but stores no payload bytes. EcoGame state (`08068AED`) entries are overlay-delivered
//!   and never part of the derived package (cache/overlay split).
//!
//! # Safety and idempotence
//!
//! - **Containment**: the planned `cache_directory` must equal
//!   [`derived_cache_directory`](super::derived_cache_directory)`(mods_directory, mod_id,
//!   &mounted.cache_key)` — the leaf is [`CacheKey::digest_hex`](super::CacheKey::digest_hex),
//!   covering the source tree, policy/dictionary/synthesizer revisions and the allocation binding —
//!   and be a plain subpath of `mods_directory` (no `..`, root or prefix components). Any mismatch
//!   is [`CacheWriteError::UnsafePath`].
//! - **Reparse/symlink rejection**: every existing ancestor from `mods_directory` to the cache
//!   directory, plus existing target files, is checked through the single owner
//!   [`simoder_formats::reject_reparse_or_symlink`]; a link/reparse point is refused before any
//!   write.
//! - **Idempotent**: when `manifest.json` already equals the expected receipt bytes, nothing is
//!   written and the call succeeds (`manifest_written = false`).
//! - **Stale receipt of our own**: an existing `manifest.json` that parses as a
//!   [`DerivedManifest`] with the same schema, source digest and cache key, but differs from the
//!   expected receipt, is an older derivation under the same key (a synthesis change whose revision
//!   was not bumped, or an interrupted replacement) and is replaced atomically. A retired v3
//!   receipt under the same key is healed the same way, deleting the retired `region.package` file
//!   it owned when that file still matches the receipt's own digest/size (so an upgrade leaves no
//!   DBPF container in the active cache directory). This is what lets a cache from an older
//!   synthesis or cache contract heal without a manual delete.
//! - **Fail-closed on a state in the derived package**: a `08068AED` resource in
//!   `mounted.package`, or a receipt that declares a state role/TGI as package-delivered, is
//!   refused with [`CacheWriteError::StateInPackage`] before anything is written.
//! - **Fail-closed on a foreign/corrupt payload**: any other differing receipt, a differing
//!   `region.package` under the active key that does not match its own retired v3 receipt, or a
//!   package that disagrees with its own digest/receipt, is never overwritten; the call returns
//!   [`CacheWriteError::Conflict`] naming the expected and found digests.
//! - Writes go through the single owner [`simoder_formats::write_atomic`] (temp file in the target
//!   directory, fsync, atomic persist) and nothing else.

use std::fs;
use std::path::{Component, Path, PathBuf};

use simoder_formats::{MemoryPackage, reject_reparse_or_symlink, write_atomic};
use thiserror::Error;

use super::cache::{DERIVED_CACHE_SCHEMA, DerivedManifest, sha256_hex};
use super::{EGB_STATE_RESOURCE_TYPE, MountedRegion, derived_cache_directory};

/// Name of the manifest receipt inside the derived-cache directory.
pub const DERIVED_MANIFEST_FILE_NAME: &str = "manifest.json";

/// Retired v3 cache layout payload file name.
///
/// The v3 layout persisted the synthesized DBPF package under this name. The current writer never
/// creates it; it is recognized only to validate and remove a stale v3 artifact of our own so the
/// active cache directory holds no DBPF container after an upgrade.
const LEGACY_DERIVED_PACKAGE_FILE_NAME: &str = "region.package";

/// Retired v3 receipt schema recognized only to heal a stale own cache directory.
const LEGACY_DERIVED_CACHE_SCHEMA: &str = "simoder.region-cache.v3";

/// Paths and write flags returned by [`write_mounted_region_cache`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrittenCache {
    /// Published receipt path (`<cache_directory>/manifest.json`).
    pub manifest_path: PathBuf,
    /// `true` when this call wrote the receipt; `false` when an identical one already existed.
    pub manifest_written: bool,
    /// `true` when this call removed the retired v3 `region.package` payload of a stale own cache.
    pub legacy_package_removed: bool,
}

/// Why a mounted region's derived cache could not be published.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CacheWriteError {
    /// The cache path escaped the mods directory, disagreed with the derived path, or crossed a
    /// symlink/reparse point.
    #[error("unsafe derived-cache path '{path}': {reason}")]
    UnsafePath {
        /// Offending path.
        path: String,
        /// Why it was refused.
        reason: String,
    },
    /// Filesystem failure while inspecting or writing the cache.
    #[error("derived-cache i/o error: {0}")]
    Io(String),
    /// The mounted region's manifest/derived-package consistency checks failed.
    #[error("derived-cache manifest error: {0}")]
    Manifest(String),
    /// A foreign/corrupt payload exists under the cache key; it was left untouched.
    #[error("derived-cache conflict at '{path}': expected {expected}, found {actual}")]
    Conflict {
        /// Offending file.
        path: String,
        /// Expected digest, or `absent` when the path must not exist.
        expected: String,
        /// Digest of the existing file.
        actual: String,
    },
    /// An EcoGame state (`08068AED`) entry reached the in-memory derived package, or the receipt
    /// declares a state entry as package-delivered. State bytes are delivered by the host overlay
    /// (`Delivery:Overlay`) and must never enter the derived package (split).
    #[error(
        "derived cache refuses state entry '{entry}' in the derived package: state bytes are overlay-delivered"
    )]
    StateInPackage {
        /// Role or TGI of the offending state entry.
        entry: String,
    },
}

/// Publish `mounted`'s receipt into its planned derived-cache directory.
///
/// `mods_directory` is the directory that contains the mod directories (the same value used to
/// plan [`MountedRegion::cache_directory`]). The planned directory is re-derived from
/// `mounted.cache_key` and compared, the whole existing ancestor chain is reparse-checked, existing
/// files are compared before any write, and a missing/stale receipt is published atomically. A
/// retired v3 own cache under the same key is healed (its `region.package` removed when it matches
/// its own receipt); a foreign/corrupt payload is never overwritten. The derived package itself is
/// never written to disk.
///
/// # Errors
///
/// - [`CacheWriteError::UnsafePath`] when the planned directory disagrees with the derived path,
///   escapes `mods_directory`, or an existing ancestor/target is a symlink or reparse point;
/// - [`CacheWriteError::Manifest`] when the manifest/derived-package/cache-key fields disagree
///   internally;
/// - [`CacheWriteError::Conflict`] when an existing receipt or retired package file differs from
///   the expected payload and is not a stale/legacy receipt of our own (foreign/corrupt content);
/// - [`CacheWriteError::StateInPackage`] when an EcoGame state entry reaches the derived package or
///   is declared package-delivered;
/// - [`CacheWriteError::Io`] on a filesystem failure.
pub fn write_mounted_region_cache(
    mods_directory: &Path,
    mounted: &MountedRegion,
) -> Result<WrittenCache, CacheWriteError> {
    let planned = &mounted.cache_directory;
    let expected = derived_cache_directory(mods_directory, &mounted.mod_id, &mounted.cache_key)
        .map_err(|error| CacheWriteError::UnsafePath {
            path: planned.display().to_string(),
            reason: error.to_string(),
        })?;
    if expected != *planned {
        return Err(CacheWriteError::UnsafePath {
            path: planned.display().to_string(),
            reason: format!(
                "planned cache directory does not match the derived path '{}'",
                expected.display()
            ),
        });
    }
    let relative =
        planned
            .strip_prefix(mods_directory)
            .map_err(|_| CacheWriteError::UnsafePath {
                path: planned.display().to_string(),
                reason: "cache directory is outside the mods directory".to_string(),
            })?;
    let mut components: Vec<std::ffi::OsString> = Vec::new();
    for component in relative.components() {
        match component {
            Component::Normal(name) => components.push(name.to_os_string()),
            other => {
                return Err(CacheWriteError::UnsafePath {
                    path: planned.display().to_string(),
                    reason: format!("unexpected path component {other:?}"),
                });
            }
        }
    }
    if components.is_empty() {
        return Err(CacheWriteError::UnsafePath {
            path: planned.display().to_string(),
            reason: "cache directory must be a subdirectory of the mods directory".to_string(),
        });
    }
    reject_if_linked(mods_directory)?;
    let mut current = mods_directory.to_path_buf();
    for component in &components {
        current.push(component);
        if fs::symlink_metadata(&current).is_err() {
            break;
        }
        reject_if_linked(&current)?;
    }

    // Internal consistency before touching the disk.
    if mounted.manifest.package_digest != mounted.package_digest {
        return Err(CacheWriteError::Manifest(format!(
            "manifest package digest '{}' does not match the mounted package digest '{}'",
            mounted.manifest.package_digest, mounted.package_digest
        )));
    }
    let actual_digest = sha256_hex(&mounted.package);
    if actual_digest != mounted.package_digest {
        return Err(CacheWriteError::Manifest(format!(
            "derived package digest '{actual_digest}' does not match the declared digest '{}'",
            mounted.package_digest
        )));
    }
    if mounted.manifest.cache_key != mounted.cache_key.digest_hex() {
        return Err(CacheWriteError::Manifest(
            "manifest cache key does not match the mounted cache key".to_string(),
        ));
    }
    if mounted.manifest.source_digest != mounted.cache_key.source_digest {
        return Err(CacheWriteError::Manifest(
            "manifest source digest does not match the cache key source digest".to_string(),
        ));
    }
    // Fail closed on any state/`08068AED` entry reaching the derived package or being declared as
    // package-delivered: EcoGame states belong to the host overlay only (cache/overlay split).
    for entry in &mounted.manifest.entries {
        let is_state = entry.role == "region.state"
            || entry.role == "city.egb"
            || entry.tgi.starts_with("08068AED:");
        if is_state && entry.delivery != "overlay" {
            return Err(CacheWriteError::StateInPackage {
                entry: format!("{} ({})", entry.role, entry.tgi),
            });
        }
    }
    let parsed_package = MemoryPackage::parse(&mounted.package).map_err(|error| {
        CacheWriteError::Manifest(format!(
            "derived package cannot be inspected for state entries: {error}"
        ))
    })?;
    if let Some(entry) = parsed_package
        .entries()
        .iter()
        .find(|entry| entry.id.type_id == EGB_STATE_RESOURCE_TYPE)
    {
        return Err(CacheWriteError::StateInPackage {
            entry: entry.id.to_string(),
        });
    }
    if mounted.manifest.computed_state_digest() != mounted.manifest.state_digest {
        return Err(CacheWriteError::Manifest(
            "manifest state digest does not match its overlay entry digests".to_string(),
        ));
    }
    let manifest_bytes = mounted
        .manifest
        .to_json_bytes()
        .map_err(|error| CacheWriteError::Manifest(error.to_string()))?;

    let manifest_path = planned.join(DERIVED_MANIFEST_FILE_NAME);
    let legacy_package_path = planned.join(LEGACY_DERIVED_PACKAGE_FILE_NAME);

    // Compare existing files first: an identical receipt is idempotent, a stale/retired receipt of
    // our own under the same key is replaced, and everything else that differs conflicts fail-closed.
    let existing_manifest = existing_bytes(&manifest_path)?;
    let existing_legacy_package = existing_bytes(&legacy_package_path)?;
    let manifest_matches = existing_manifest
        .as_deref()
        .is_some_and(|bytes| bytes == manifest_bytes.as_slice());
    let parsed_existing = existing_manifest
        .as_deref()
        .and_then(|bytes| serde_json::from_slice::<DerivedManifest>(bytes).ok());
    let same_identity = parsed_existing.as_ref().is_some_and(|parsed| {
        parsed.source_digest == mounted.manifest.source_digest
            && parsed.cache_key == mounted.manifest.cache_key
    });
    let stale_own = !manifest_matches
        && same_identity
        && parsed_existing
            .as_ref()
            .is_some_and(|parsed| parsed.schema == DERIVED_CACHE_SCHEMA);
    let legacy_own = !manifest_matches
        && same_identity
        && parsed_existing
            .as_ref()
            .is_some_and(|parsed| parsed.schema == LEGACY_DERIVED_CACHE_SCHEMA);

    if let Some(bytes) = existing_manifest.as_deref()
        && !manifest_matches
        && !stale_own
        && !legacy_own
    {
        return Err(CacheWriteError::Conflict {
            path: manifest_path.display().to_string(),
            expected: sha256_hex(&manifest_bytes),
            actual: sha256_hex(bytes),
        });
    }
    // A retired `region.package` may only be removed when a retired v3 receipt of ours under the
    // same key proves it is our own artifact; anything else is a foreign payload and conflicts.
    let legacy_package_removable = match existing_legacy_package.as_deref() {
        None => false,
        Some(bytes) => {
            let digest = sha256_hex(bytes);
            let size = bytes.len() as u64;
            let matches_v3 = legacy_own
                && parsed_existing.as_ref().is_some_and(|parsed| {
                    parsed.package_digest == digest && parsed.package_size == size
                });
            if !matches_v3 {
                let expected = if legacy_own {
                    parsed_existing
                        .as_ref()
                        .map(|parsed| parsed.package_digest.clone())
                        .unwrap_or_else(|| "absent".to_string())
                } else {
                    "absent".to_string()
                };
                return Err(CacheWriteError::Conflict {
                    path: legacy_package_path.display().to_string(),
                    expected,
                    actual: digest,
                });
            }
            true
        }
    };

    // Publish: remove a provably-own retired payload first, then atomically write the receipt. A
    // crash between the two leaves a retired receipt with no payload, which a later call heals.
    let legacy_package_removed = if legacy_package_removable {
        fs::remove_file(&legacy_package_path).map_err(|error| {
            CacheWriteError::Io(format!("{}: {error}", legacy_package_path.display()))
        })?;
        true
    } else {
        false
    };
    let manifest_written = if manifest_matches {
        false
    } else {
        write_atomic(&manifest_path, &manifest_bytes).map_err(|error| {
            CacheWriteError::Io(format!("{}: {error}", manifest_path.display()))
        })?;
        true
    };
    Ok(WrittenCache {
        manifest_path,
        manifest_written,
        legacy_package_removed,
    })
}

/// Reject a symlink/reparse point at `path` through the shared owner.
fn reject_if_linked(path: &Path) -> Result<(), CacheWriteError> {
    match reject_reparse_or_symlink(path) {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(CacheWriteError::UnsafePath {
            path: path.display().to_string(),
            reason: error.to_string(),
        }),
    }
}

/// Read an existing target after rejecting links/reparse points; `Ok(None)` when absent.
fn existing_bytes(path: &Path) -> Result<Option<Vec<u8>>, CacheWriteError> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(CacheWriteError::Io(format!("{}: {error}", path.display()))),
        Ok(_) => {
            reject_if_linked(path)?;
            fs::read(path)
                .map(Some)
                .map_err(|error| CacheWriteError::Io(format!("{}: {error}", path.display())))
        }
    }
}
