#![forbid(unsafe_code)]

//! Shader-pack discovery, bounded file loading, path containment and digest verification.
//!
//! Two roots are trusted: `<data_root>/shader-packs/<id>/` (standalone host packs) and
//! `<mods_root>/<mod_id>/shader-packs/<id>/` (packs owned by an enabled mod that declared the
//! `renderer.shader` capability). There is no allowlist or separate per-pack consent; a valid,
//! strict pack at an allowed root is accepted, and every file read rejects symlinks/reparse points
//! and enforces the shared byte/entry limits.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use walkdir::WalkDir;

use super::limits::limits;
use super::manifest::{BuildPin, PackManifest, parse_manifest};
use super::program::sha256_hex;
use super::runtime::authorization::redact_path;
use super::{
    MAX_DISCOVERY_WARNINGS, MAX_MANIFEST_BYTES, MAX_PACK_TOTAL_BYTES, MAX_PAYLOAD_BYTES,
    MAX_TOTAL_LOADED_PAYLOAD_BYTES,
};

/// A fully validated pack loaded into memory (manifest plus HLSL source bytes).
#[derive(Debug, Clone)]
pub(crate) struct LoadedPack {
    /// Pack id, equal to its directory name and manifest id.
    pub(crate) id: String,
    /// Owning mod id for a mod-owned pack; `None` for a standalone host pack.
    pub(crate) owner: Option<String>,
    /// Pack root directory (the directory containing `pack.toml`).
    pub(crate) root: PathBuf,
    /// Validated manifest.
    pub(crate) manifest: PackManifest,
    /// Lowercase SHA-256 of the exact `pack.toml` bytes.
    pub(crate) manifest_sha256: String,
    /// HLSL payload bytes, aligned with `manifest.overrides` by index. Repeated sources share one
    /// allocation, so in-memory payload bytes stay bounded by the unique pack tree bytes.
    pub(crate) payload_sources: Vec<Arc<[u8]>>,
    /// Unique in-memory HLSL payload bytes held by this pack.
    pub(crate) payload_bytes: usize,
    /// Total regular-file bytes under the pack root.
    pub(crate) total_bytes: u64,
}

/// Loaded or rejected state of one discovered pack id.
#[derive(Debug, Clone)]
pub(crate) enum PackState {
    /// Validated pack ready for selection/compilation.
    Loaded(Arc<LoadedPack>),
    /// Pack rejected at discovery/validation; the reason is shown in status and logs.
    Rejected {
        /// Human-readable fail-closed rejection reason.
        reason: String,
    },
}

/// One discovered pack record (including rejected packs for diagnostics).
#[derive(Debug, Clone)]
pub(crate) struct PackRecord {
    /// Pack id (directory name).
    pub(crate) id: String,
    /// Owning mod id for a mod-owned pack; `None` for standalone.
    pub(crate) owner: Option<String>,
    /// Pack root directory.
    pub(crate) root: PathBuf,
    /// Loaded or rejected state.
    pub(crate) state: PackState,
}

impl PackRecord {
    /// Return the loaded pack when validation succeeded.
    pub(crate) fn loaded(&self) -> Option<&Arc<LoadedPack>> {
        match &self.state {
            PackState::Loaded(pack) => Some(pack),
            PackState::Rejected { .. } => None,
        }
    }
}

/// Result of one discovery pass.
#[derive(Debug, Default)]
pub(crate) struct Discovery {
    /// Packs in deterministic id order (first occurrence wins on duplicate ids).
    pub(crate) packs: Vec<PackRecord>,
    /// Non-fatal discovery warnings (duplicates, truncated pack count).
    pub(crate) warnings: Vec<String>,
}

/// Read one regular file bounded by `max` bytes, rejecting symlinks and reparse points.
pub(crate) fn read_bounded_bytes(path: &Path, max: usize, what: &str) -> Result<Vec<u8>, String> {
    let metadata = simoder_formats::reject_reparse_or_symlink(path).map_err(|error| {
        format!(
            "{what} '{}' is not a readable regular file: {error}",
            path.display()
        )
    })?;
    if !metadata.is_file() {
        return Err(format!("{what} '{}' is not a regular file", path.display()));
    }
    if metadata.len() > max as u64 {
        return Err(format!(
            "{what} '{}' is {} bytes, exceeding the {max} byte limit",
            path.display(),
            metadata.len()
        ));
    }
    let file = File::open(path)
        .map_err(|error| format!("cannot open {what} '{}': {error}", path.display()))?;
    let mut bytes = Vec::new();
    file.take(max as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("cannot read {what} '{}': {error}", path.display()))?;
    if bytes.len() > max {
        return Err(format!(
            "{what} '{}' exceeds the {max} byte limit",
            path.display()
        ));
    }
    Ok(bytes)
}

/// Load and strictly validate one pack rooted at `root` with expected directory id.
pub(crate) fn load_pack(
    root: &Path,
    expected_id: &str,
    owner: Option<&str>,
    build: &BuildPin,
) -> Result<LoadedPack, String> {
    load_pack_inner(root, expected_id, owner, build).map_err(|error| redact_path(&error, root))
}

/// Inner pack loader; diagnostics are sanitized by [`load_pack`] before leaving this module.
fn load_pack_inner(
    root: &Path,
    expected_id: &str,
    owner: Option<&str>,
    build: &BuildPin,
) -> Result<LoadedPack, String> {
    let limits = limits();
    let root_metadata = simoder_formats::reject_reparse_or_symlink(root)
        .map_err(|error| format!("pack root '{}' is unusable: {error}", root.display()))?;
    if !root_metadata.is_dir() {
        return Err(format!("pack root '{}' is not a directory", root.display()));
    }
    let manifest_bytes =
        read_bounded_bytes(&root.join("pack.toml"), MAX_MANIFEST_BYTES, "pack manifest")?;
    let manifest_text = String::from_utf8(manifest_bytes.clone())
        .map_err(|error| format!("pack manifest is not UTF-8: {error}"))?;
    let manifest = parse_manifest(&manifest_text, build)?;
    if manifest.id != expected_id {
        return Err(format!(
            "pack id '{}' does not match its directory name '{expected_id}'",
            manifest.id
        ));
    }

    let mut entries_seen = 0usize;
    let mut files = 0usize;
    let mut total_bytes = 0u64;
    for entry in WalkDir::new(root).follow_links(false) {
        let entry = entry.map_err(|error| format!("cannot scan pack root: {error}"))?;
        if entry.depth() == 0 {
            continue;
        }
        entries_seen += 1;
        if entries_seen > limits.max_pack_entries {
            return Err(format!(
                "pack contains more than {} directory entries",
                limits.max_pack_entries
            ));
        }
        let metadata = simoder_formats::reject_reparse_or_symlink(entry.path())
            .map_err(|error| format!("unsafe pack entry '{}': {error}", entry.path().display()))?;
        if metadata.is_dir() {
            continue;
        }
        if !metadata.is_file() {
            return Err(format!(
                "unsupported pack entry '{}'",
                entry.path().display()
            ));
        }
        files += 1;
        if files > limits.max_pack_files {
            return Err(format!(
                "pack contains more than {} files",
                limits.max_pack_files
            ));
        }
        total_bytes = total_bytes
            .checked_add(metadata.len())
            .ok_or_else(|| "pack byte count overflow".to_string())?;
        if total_bytes > MAX_PACK_TOTAL_BYTES {
            return Err(format!(
                "pack tree exceeds the {MAX_PACK_TOTAL_BYTES} byte limit"
            ));
        }
        let relative = entry
            .path()
            .strip_prefix(root)
            .map_err(|_| "pack entry escaped its root".to_string())?;
        let name = relative
            .to_str()
            .ok_or_else(|| "non-UTF-8 path in pack tree".to_string())?
            .replace('\\', "/");
        if name != "pack.toml" && !name.starts_with("shaders/") {
            return Err(format!(
                "unexpected pack file '{name}'; only pack.toml and shaders/** are allowed"
            ));
        }
    }

    let mut payload_sources = Vec::with_capacity(manifest.overrides.len());
    let mut shared_sources: BTreeMap<PathBuf, Arc<[u8]>> = BTreeMap::new();
    let mut payload_bytes = 0usize;
    for (index, override_entry) in manifest.overrides.iter().enumerate() {
        let source = &override_entry.payload.source;
        let resolved = simoder_mods::resolve_safe_relative_path(root, source, Some("shaders/"))
            .map_err(|error| format!("overrides[{index}].payload.source: {error}"))?;
        let bytes = match shared_sources.get(&resolved) {
            Some(existing) => Arc::clone(existing),
            None => {
                let read = read_bounded_bytes(&resolved, MAX_PAYLOAD_BYTES, "HLSL payload")
                    .map_err(|error| format!("overrides[{index}]: {error}"))?;
                payload_bytes = payload_bytes
                    .checked_add(read.len())
                    .ok_or_else(|| "pack payload byte count overflow".to_string())?;
                if payload_bytes as u64 > MAX_PACK_TOTAL_BYTES {
                    return Err(format!(
                        "unique HLSL payloads exceed the {MAX_PACK_TOTAL_BYTES} byte in-memory limit"
                    ));
                }
                let shared: Arc<[u8]> = Arc::from(read.into_boxed_slice());
                shared_sources.insert(resolved.clone(), Arc::clone(&shared));
                shared
            }
        };
        let actual = sha256_hex(&bytes);
        if actual != override_entry.payload.sha256 {
            return Err(format!(
                "overrides[{index}].payload.sha256 mismatch: manifest {}, file {actual}",
                override_entry.payload.sha256
            ));
        }
        payload_sources.push(bytes);
    }

    Ok(LoadedPack {
        id: manifest.id.clone(),
        owner: owner.map(str::to_string),
        root: root.to_path_buf(),
        manifest_sha256: sha256_hex(&manifest_bytes),
        manifest,
        payload_sources,
        payload_bytes,
        total_bytes,
    })
}

/// One scan root and its pack ownership.
struct ScanRoot<'a> {
    root: &'a Path,
    owner: Option<&'a str>,
}

/// Append one discovery warning while keeping the list bounded.
fn push_warning(warnings: &mut Vec<String>, warning: String) {
    if warnings.len() >= MAX_DISCOVERY_WARNINGS {
        const TRUNCATED: &str = "further discovery warnings suppressed";
        if warnings.last().map(String::as_str) != Some(TRUNCATED) {
            if warnings.len() == MAX_DISCOVERY_WARNINGS {
                warnings.pop();
            }
            warnings.push(TRUNCATED.to_string());
        }
        return;
    }
    warnings.push(warning);
}

/// Discover and validate packs under the standalone and capability-approved mod roots.
pub(crate) fn discover_packs(
    standalone_root: Option<&Path>,
    mod_roots: &[(String, PathBuf)],
    build: &BuildPin,
) -> Discovery {
    let mut roots = Vec::new();
    if let Some(root) = standalone_root {
        roots.push(ScanRoot { root, owner: None });
    }
    for (mod_id, root) in mod_roots {
        roots.push(ScanRoot {
            root: root.as_path(),
            owner: Some(mod_id.as_str()),
        });
    }
    let mut discovery = Discovery::default();
    let mut by_id = BTreeMap::new();
    let mut total_payload_bytes = 0usize;
    let limits = limits();
    for scan in roots {
        if !scan.root.exists() {
            continue;
        }
        if let Err(error) = simoder_formats::reject_reparse_or_symlink(scan.root) {
            push_warning(
                &mut discovery.warnings,
                redact_path(&format!("pack root rejected: {error}"), scan.root),
            );
            continue;
        }
        let entries = match fs::read_dir(scan.root) {
            Ok(entries) => entries,
            Err(error) => {
                push_warning(
                    &mut discovery.warnings,
                    redact_path(&format!("cannot scan pack root: {error}"), scan.root),
                );
                continue;
            }
        };
        let mut children: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .collect();
        children.sort();
        for child in children {
            let Ok(metadata) = simoder_formats::reject_reparse_or_symlink(&child) else {
                let name = child
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("<non-utf8>");
                push_warning(
                    &mut discovery.warnings,
                    format!("skipping non-regular pack entry '{name}'"),
                );
                continue;
            };
            if !metadata.is_dir() {
                continue;
            }
            if !child.join("pack.toml").exists() {
                continue;
            }
            let id = child
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("<non-utf8>")
                .to_string();
            if by_id.contains_key(&id) {
                push_warning(
                    &mut discovery.warnings,
                    format!("duplicate pack id '{id}' ignored from a later root"),
                );
                continue;
            }
            if by_id.len() >= limits.max_packs {
                push_warning(
                    &mut discovery.warnings,
                    format!(
                        "pack count reached the {} limit; ignoring pack '{id}'",
                        limits.max_packs
                    ),
                );
                // Report the ignored pack as a rejected record owned by the same mod instead of
                // silently dropping it from discovery/status.
                by_id.insert(
                    id.clone(),
                    PackRecord {
                        id,
                        owner: scan.owner.map(str::to_string),
                        root: child,
                        state: PackState::Rejected {
                            reason: format!(
                                "pack count reached the {} pack limit; raise {} or reduce packs",
                                limits.max_packs,
                                super::limits::MAX_PACKS_ENV
                            ),
                        },
                    },
                );
                continue;
            }
            let record = match load_pack(&child, &id, scan.owner, build) {
                Ok(pack) => {
                    let next_total = total_payload_bytes.saturating_add(pack.payload_bytes);
                    if next_total > MAX_TOTAL_LOADED_PAYLOAD_BYTES {
                        PackRecord {
                            id,
                            owner: scan.owner.map(str::to_string),
                            root: child,
                            state: PackState::Rejected {
                                reason: format!(
                                    "global loaded HLSL payload budget ({MAX_TOTAL_LOADED_PAYLOAD_BYTES} bytes) exceeded"
                                ),
                            },
                        }
                    } else {
                        total_payload_bytes = next_total;
                        PackRecord {
                            id: pack.id.clone(),
                            owner: pack.owner.clone(),
                            root: child,
                            state: PackState::Loaded(Arc::new(pack)),
                        }
                    }
                }
                Err(reason) => PackRecord {
                    id,
                    owner: scan.owner.map(str::to_string),
                    root: child,
                    state: PackState::Rejected { reason },
                },
            };
            by_id.insert(record.id.clone(), record);
        }
    }
    discovery.packs = by_id.into_values().collect();
    discovery
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{
        SUPPORTED_GAME_FILE_SHA256, SUPPORTED_GAME_TEXT_SHA256, SUPPORTED_GAME_VERSION,
    };
    use crate::renderer_bridge::MAX_OVERRIDES_PER_PACK;
    use crate::renderer_bridge::program::sha256_hex as digest;

    fn pin() -> BuildPin {
        BuildPin::from_config()
    }

    fn write_pack(root: &Path, id: &str, source: &str, hlsl: &str) {
        let pack = root.join(id);
        fs::create_dir_all(pack.join("shaders")).unwrap();
        let source_path = pack.join(source);
        if let Some(parent) = source_path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&source_path, hlsl).unwrap();
        let manifest = format!(
            r#"schema = 1
[pack]
id = "{id}"
name = "Test pack"
version = "0.1.0"
game_build = "{game}"
game_file_sha256 = "{file}"
game_text_sha256 = "{text}"

[[overrides]]
[overrides.target]
stage = "ps"
match = "baseline"
sha256 = "{target}"
bytes = 8
[overrides.payload]
kind = "hlsl"
source = "{source}"
entry = "main"
sha256 = "{payload}"
"#,
            game = SUPPORTED_GAME_VERSION,
            file = SUPPORTED_GAME_FILE_SHA256,
            text = SUPPORTED_GAME_TEXT_SHA256,
            target = "a".repeat(64),
            payload = digest(hlsl.as_bytes()),
        );
        fs::write(pack.join("pack.toml"), manifest).unwrap();
    }

    #[test]
    fn standalone_pack_loads_with_digest_and_metadata() {
        let temp = tempfile::tempdir().unwrap();
        write_pack(
            temp.path(),
            "terrain-tint",
            "shaders/tint.hlsl",
            "float4 main() : COLOR0 { return 0; }",
        );
        let discovery = discover_packs(Some(temp.path()), &[], &pin());
        assert!(discovery.warnings.is_empty(), "{:?}", discovery.warnings);
        assert_eq!(discovery.packs.len(), 1);
        let record = &discovery.packs[0];
        assert_eq!(record.id, "terrain-tint");
        assert!(record.owner.is_none());
        let pack = record.loaded().expect("loaded pack");
        assert_eq!(pack.manifest.id, "terrain-tint");
        assert_eq!(pack.payload_sources.len(), 1);
        assert_eq!(
            &*pack.payload_sources[0],
            b"float4 main() : COLOR0 { return 0; }"
        );
    }

    #[test]
    fn mod_root_assigns_owner_and_duplicate_ids_are_rejected_from_second_root() {
        let temp = tempfile::tempdir().unwrap();
        let mods = temp.path().join("mods");
        let standalone = temp.path().join("shader-packs");
        let mod_packs = mods.join("author.poc").join("shader-packs");
        write_pack(&mod_packs, "modtint", "shaders/a.hlsl", "hlsl-a");
        write_pack(&mod_packs, "dup", "shaders/a.hlsl", "hlsl-dup-mod");
        write_pack(&standalone, "standalone", "shaders/a.hlsl", "hlsl-b");
        write_pack(&standalone, "dup", "shaders/a.hlsl", "hlsl-dup-standalone");
        let discovery = discover_packs(
            Some(&standalone),
            &[(
                "author.poc".into(),
                mods.join("author.poc").join("shader-packs"),
            )],
            &pin(),
        );
        assert_eq!(discovery.packs.len(), 3);
        let modtint = discovery
            .packs
            .iter()
            .find(|record| record.id == "modtint")
            .unwrap();
        assert_eq!(modtint.owner.as_deref(), Some("author.poc"));
        let standalone = discovery
            .packs
            .iter()
            .find(|record| record.id == "standalone")
            .unwrap();
        assert!(standalone.owner.is_none());
        // Standalone roots are scanned first, so the duplicate keeps the standalone owner.
        let duplicate = discovery
            .packs
            .iter()
            .find(|record| record.id == "dup")
            .unwrap();
        assert!(duplicate.owner.is_none());
        assert!(
            discovery
                .warnings
                .iter()
                .any(|line| line.contains("duplicate pack id"))
        );
    }

    #[test]
    fn digest_mismatch_unexpected_file_and_traversal_are_rejected() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("pack");
        write_pack(temp.path(), "pack", "shaders/a.hlsl", "original");
        fs::write(root.join("shaders/a.hlsl"), "tampered").unwrap();
        let error = load_pack(&root, "pack", None, &pin()).unwrap_err();
        assert!(error.contains("sha256 mismatch"), "{error}");

        let temp = tempfile::tempdir().unwrap();
        write_pack(temp.path(), "pack", "shaders/a.hlsl", "original");
        fs::write(temp.path().join("pack/README.txt"), "extra").unwrap();
        let error = load_pack(&temp.path().join("pack"), "pack", None, &pin()).unwrap_err();
        assert!(error.contains("unexpected pack file"), "{error}");

        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("pack");
        fs::create_dir_all(root.join("shaders")).unwrap();
        fs::write(root.join("pack.toml"), "schema = 1").unwrap();
        let error = load_pack(&root, "pack", None, &pin()).unwrap_err();
        assert!(!error.is_empty());
    }

    #[test]
    fn payload_limit_is_enforced() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("big.hlsl");
        fs::write(&path, vec![b'a'; MAX_PAYLOAD_BYTES + 1]).unwrap();
        let error = read_bounded_bytes(&path, MAX_PAYLOAD_BYTES, "HLSL payload").unwrap_err();
        assert!(error.contains("exceeding"), "{error}");
    }

    #[test]
    fn repeated_sources_share_one_allocation_within_the_tree_budget() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("shared");
        fs::create_dir_all(root.join("shaders")).unwrap();
        let hlsl = vec![b'x'; 4096];
        fs::write(root.join("shaders/main.hlsl"), &hlsl).unwrap();
        let payload_sha = digest(&hlsl);
        let mut manifest = format!(
            "schema = 1\n[pack]\nid = \"shared\"\nname = \"Shared\"\nversion = \"0.1.0\"\ngame_build = \"{game}\"\ngame_file_sha256 = \"{file}\"\ngame_text_sha256 = \"{text}\"\n",
            game = SUPPORTED_GAME_VERSION,
            file = SUPPORTED_GAME_FILE_SHA256,
            text = SUPPORTED_GAME_TEXT_SHA256,
        );
        for index in 0..MAX_OVERRIDES_PER_PACK {
            let target = format!("{:064x}", index + 1);
            manifest.push_str(&format!(
                "[[overrides]]\n[overrides.target]\nstage = \"ps\"\nmatch = \"baseline\"\nsha256 = \"{target}\"\nbytes = 8\n[overrides.payload]\nkind = \"hlsl\"\nsource = \"shaders/main.hlsl\"\nentry = \"main\"\nsha256 = \"{payload_sha}\"\n"
            ));
        }
        fs::write(root.join("pack.toml"), manifest).unwrap();
        let pack = load_pack(&root, "shared", None, &pin()).expect("64 shared overrides load");
        assert_eq!(pack.payload_sources.len(), MAX_OVERRIDES_PER_PACK);
        assert!(
            pack.payload_sources
                .iter()
                .all(|source| Arc::ptr_eq(source, &pack.payload_sources[0]))
        );
        assert_eq!(pack.payload_bytes, hlsl.len());
        assert!(pack.payload_bytes <= MAX_PACK_TOTAL_BYTES as usize);
    }

    #[test]
    fn oversized_manifest_reason_is_root_relative() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("pack");
        fs::create_dir_all(root.join("shaders")).unwrap();
        fs::write(root.join("pack.toml"), vec![b'a'; MAX_MANIFEST_BYTES + 1]).unwrap();
        let error = load_pack(&root, "pack", None, &pin()).unwrap_err();
        assert!(error.contains("pack manifest"), "{error}");
        let absolute = temp.path().to_string_lossy().into_owned();
        assert!(!error.contains(&absolute), "absolute root leaked: {error}");
    }
}
