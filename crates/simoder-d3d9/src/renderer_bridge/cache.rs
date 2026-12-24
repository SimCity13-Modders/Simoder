#![forbid(unsafe_code)]

//! Content-addressed, digest-verified HLSL compilation cache.
//!
//! One cache entry is `<data_root>/cache/shader-packs/<pack>/<fingerprint>/` with `program.bin`
//! (raw D3D9 SM3 token stream) and `entry.json` (stage, entry, source SHA-256, bytecode SHA-256 and
//! byte length). Entries are written through a same-directory staging directory and renamed into
//! place; reads verify every field, the bytecode digest, stage/version and SM3 legality, and treat
//! any mismatch as a cache miss so the authoritative pack source is recompiled.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use simoder_core::{Digest, Sha256, hex};

use super::MAX_PROGRAM_BYTES;
use super::manifest::is_valid_pack_id;
use super::pack::read_bounded_bytes;
use super::program::{Stage, decode_sha256_hex, sha256_hex, validate_program_bytes};

/// Cache format version included in every fingerprint and descriptor.
const CACHE_VERSION: u32 = 1;
/// Strict descriptor marker written next to `program.bin`.
const CACHE_SCHEMA: &str = "simoder.shader-cache";
/// Maximum descriptor JSON byte length.
const MAX_DESCRIPTOR_BYTES: usize = 4096;

/// Strict cache entry descriptor.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CacheDescriptor {
    schema: String,
    version: u32,
    stage: Stage,
    entry: String,
    source_sha256: String,
    bytecode_sha256: String,
    bytes: u32,
}

/// Shader-pack compilation cache rooted at `<data_root>/cache/shader-packs`.
#[derive(Debug, Clone)]
pub(crate) struct ShaderCache {
    root: PathBuf,
}

impl ShaderCache {
    /// Create a cache handle rooted under `data_root`.
    pub(crate) fn new(data_root: &Path) -> Self {
        Self {
            root: data_root.join("cache").join("shader-packs"),
        }
    }

    /// Compute the content-addressed entry fingerprint for one HLSL override.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn fingerprint(
        &self,
        pack_id: &str,
        source_sha256: &str,
        entry: &str,
        stage: Stage,
        compiler_identity: &str,
    ) -> String {
        let mut hasher = Sha256::new();
        for field in [
            "shader-pack-cache-v1",
            pack_id,
            source_sha256,
            stage.d3dx_profile(),
            entry,
            "flags=0",
            compiler_identity,
        ] {
            hasher.update(field.as_bytes());
            hasher.update([0]);
        }
        hasher.update(CACHE_VERSION.to_le_bytes());
        hex::encode(hasher.finalize())
    }

    /// Directory of one cache entry.
    pub(crate) fn entry_dir(&self, pack_id: &str, fingerprint: &str) -> PathBuf {
        self.root.join(pack_id).join(fingerprint)
    }

    /// Read a verified cached bytecode stream for the requested identity, or `None` on a miss.
    ///
    /// A corrupt/tampered descriptor or bytecode is treated as a miss (`Ok(None)`) so the caller
    /// recompiles from the authoritative pack source. A symbolic link/reparse point in the cache
    /// path is an error and is never followed.
    pub(crate) fn read(
        &self,
        pack_id: &str,
        fingerprint: &str,
        stage: Stage,
        source_sha256: &str,
        entry: &str,
    ) -> Result<Option<Vec<u8>>, String> {
        if !is_valid_pack_id(pack_id) || decode_sha256_hex(fingerprint).is_none() {
            return Err("invalid cache key".into());
        }
        self.check_existing_chain()?;
        let entry_dir = self.entry_dir(pack_id, fingerprint);
        if !entry_dir.exists() {
            return Ok(None);
        }
        let pack_dir = self.root.join(pack_id);
        if pack_dir.exists() {
            check_ordinary_dir(&pack_dir)?;
        }
        check_ordinary_dir(&entry_dir)?;
        let descriptor_path = entry_dir.join("entry.json");
        let bytecode_path = entry_dir.join("program.bin");
        if !descriptor_path.exists() || !bytecode_path.exists() {
            return Ok(None);
        }
        let descriptor_bytes =
            read_bounded_bytes(&descriptor_path, MAX_DESCRIPTOR_BYTES, "cache descriptor")?;
        let Ok(descriptor) = serde_json::from_slice::<CacheDescriptor>(&descriptor_bytes) else {
            return Ok(None);
        };
        if descriptor.schema != CACHE_SCHEMA || descriptor.version != CACHE_VERSION {
            return Ok(None);
        }
        if descriptor.stage != stage
            || descriptor.entry != entry
            || descriptor.source_sha256 != source_sha256
            || descriptor.bytes as usize > MAX_PROGRAM_BYTES
            || descriptor.bytes < 8
            || descriptor.bytes % 4 != 0
        {
            return Ok(None);
        }
        let bytecode = match read_bounded_bytes(&bytecode_path, MAX_PROGRAM_BYTES, "cache bytecode")
        {
            Ok(bytes) => bytes,
            Err(error) => {
                if error.contains("not a regular file") || error.contains("not a readable") {
                    return Err(error);
                }
                return Ok(None);
            }
        };
        if bytecode.len() as u32 != descriptor.bytes
            || sha256_hex(&bytecode) != descriptor.bytecode_sha256
        {
            return Ok(None);
        }
        if validate_program_bytes(&bytecode, stage).is_err() {
            return Ok(None);
        }
        Ok(Some(bytecode))
    }

    /// Atomically persist one validated bytecode stream and return its entry directory.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn write(
        &self,
        pack_id: &str,
        fingerprint: &str,
        stage: Stage,
        source_sha256: &str,
        entry: &str,
        bytecode: &[u8],
    ) -> Result<PathBuf, String> {
        if !is_valid_pack_id(pack_id) || decode_sha256_hex(fingerprint).is_none() {
            return Err("invalid cache key".into());
        }
        self.check_existing_chain()?;
        validate_program_bytes(bytecode, stage)
            .map_err(|error| format!("refusing to cache an invalid program: {error}"))?;
        let entry_dir = self.entry_dir(pack_id, fingerprint);
        if entry_dir.exists() {
            check_ordinary_dir(&entry_dir)?;
            if let Some(existing) = self.read(pack_id, fingerprint, stage, source_sha256, entry)?
                && existing == bytecode
            {
                return Ok(entry_dir);
            }
            remove_ordinary_tree(&entry_dir)?;
        }
        let pack_dir = self.root.join(pack_id);
        if pack_dir.exists() {
            check_ordinary_dir(&pack_dir)?;
        }
        ensure_ordinary_dir(&self.root)?;
        ensure_ordinary_dir(&pack_dir)?;
        let descriptor = CacheDescriptor {
            schema: CACHE_SCHEMA.to_string(),
            version: CACHE_VERSION,
            stage,
            entry: entry.to_string(),
            source_sha256: source_sha256.to_string(),
            bytecode_sha256: sha256_hex(bytecode),
            bytes: bytecode.len() as u32,
        };
        let descriptor_json = serde_json::to_vec(&descriptor)
            .map_err(|error| format!("cannot encode cache descriptor: {error}"))?;
        if descriptor_json.len() > MAX_DESCRIPTOR_BYTES {
            return Err("cache descriptor exceeds its bound".into());
        }
        let staging = tempfile::Builder::new()
            .prefix(".staging-")
            .tempdir_in(&pack_dir)
            .map_err(|error| format!("cannot create cache staging directory: {error}"))?;
        let staging_path = staging.path().to_path_buf();
        // Both staged files go through the shared durable atomic-write owner (temp file, `fsync`,
        // then publish) before the staging directory is renamed into place.
        simoder_formats::write_atomic(&staging_path.join("program.bin"), bytecode)
            .map_err(|error| format!("cannot write cache bytecode: {error}"))?;
        simoder_formats::write_atomic(&staging_path.join("entry.json"), &descriptor_json)
            .map_err(|error| format!("cannot write cache descriptor: {error}"))?;
        let staged = staging.keep();
        if let Err(error) = fs::rename(&staged, &entry_dir) {
            let _ = fs::remove_dir_all(&staged);
            return Err(format!("cannot publish cache entry: {error}"));
        }
        Ok(entry_dir)
    }

    /// Remove the whole cache namespace of one pack (used by `Refresh`); absent is success.
    pub(crate) fn invalidate_pack(&self, pack_id: &str) -> Result<(), String> {
        if !is_valid_pack_id(pack_id) {
            return Err("invalid pack id".into());
        }
        self.check_existing_chain()?;
        let pack_dir = self.root.join(pack_id);
        if !pack_dir.exists() {
            return Ok(());
        }
        if let Err(error) = simoder_formats::reject_reparse_or_symlink(&pack_dir) {
            return Err(format!("cache pack directory is unsafe: {error}"));
        }
        remove_ordinary_tree(&pack_dir)
    }

    /// Verify every existing cache path component from `<data_root>/cache` downward so an
    /// intermediate junction/symlink cannot redirect read, write, quarantine or delete operations.
    fn check_existing_chain(&self) -> Result<(), String> {
        let Some(cache_root) = self.root.parent() else {
            return Err("cache root has no parent".into());
        };
        if cache_root.exists() {
            check_ordinary_dir(cache_root)?;
        }
        if self.root.exists() {
            check_ordinary_dir(&self.root)?;
        }
        Ok(())
    }
}

/// Ensure `path` is an ordinary directory, creating it when absent; reject links/reparse points.
fn ensure_ordinary_dir(path: &Path) -> Result<(), String> {
    fs::create_dir_all(path).map_err(|error| {
        format!(
            "cannot create cache directory '{}': {error}",
            path.display()
        )
    })?;
    check_ordinary_dir(path)
}

/// Verify that `path` is an ordinary directory (never a symlink/reparse point).
fn check_ordinary_dir(path: &Path) -> Result<(), String> {
    let metadata = simoder_formats::reject_reparse_or_symlink(path)
        .map_err(|error| format!("unsafe cache path '{}': {error}", path.display()))?;
    if !metadata.is_dir() {
        return Err(format!(
            "cache path '{}' is not a directory",
            path.display()
        ));
    }
    Ok(())
}

/// Remove an ordinary cache tree, refusing links/reparse points.
fn remove_ordinary_tree(path: &Path) -> Result<(), String> {
    let metadata = simoder_formats::reject_reparse_or_symlink(path)
        .map_err(|error| format!("unsafe cache path '{}': {error}", path.display()))?;
    if metadata.is_dir() {
        fs::remove_dir_all(path).map_err(|error| {
            format!(
                "cannot remove cache directory '{}': {error}",
                path.display()
            )
        })
    } else {
        fs::remove_file(path)
            .map_err(|error| format!("cannot remove cache file '{}': {error}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ps_program() -> Vec<u8> {
        [0xFFFF_0300u32, 0x0000_FFFF]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect()
    }

    #[test]
    fn entry_round_trips_and_tampering_is_a_miss() {
        let temp = tempfile::tempdir().unwrap();
        let cache = ShaderCache::new(temp.path());
        let source_sha = sha256_hex(b"float4 main():COLOR0{return 0;}");
        let fp = cache.fingerprint("pack", &source_sha, "main", Stage::Ps, "fake");
        assert_eq!(fp.len(), 64);
        assert_eq!(
            cache
                .read("pack", &fp, Stage::Ps, &source_sha, "main")
                .unwrap(),
            None
        );
        let program = ps_program();
        let dir = cache
            .write("pack", &fp, Stage::Ps, &source_sha, "main", &program)
            .unwrap();
        assert!(dir.ends_with(fp.as_str()));
        assert_eq!(
            cache
                .read("pack", &fp, Stage::Ps, &source_sha, "main")
                .unwrap(),
            Some(program.clone())
        );
        fs::write(dir.join("program.bin"), [0u8; 8]).unwrap();
        assert_eq!(
            cache
                .read("pack", &fp, Stage::Ps, &source_sha, "main")
                .unwrap(),
            None
        );
        assert!(cache.invalidate_pack("pack").is_ok());
        assert!(!dir.exists());
    }

    #[test]
    fn intermediate_cache_components_must_be_ordinary_directories() {
        let temp = tempfile::tempdir().unwrap();
        // A non-directory (or reparse point) at `<data_root>/cache` must fail closed for every
        // operation, not only for the final pack/entry component.
        fs::write(temp.path().join("cache"), b"not a directory").unwrap();
        let cache = ShaderCache::new(temp.path());
        let source_sha = sha256_hex(b"source");
        let fp = cache.fingerprint("pack", &source_sha, "main", Stage::Ps, "fake");
        let program = ps_program();
        assert!(
            cache
                .read("pack", &fp, Stage::Ps, &source_sha, "main")
                .unwrap_err()
                .contains("not a directory")
        );
        assert!(
            cache
                .write("pack", &fp, Stage::Ps, &source_sha, "main", &program)
                .unwrap_err()
                .contains("not a directory")
        );
        assert!(
            cache
                .invalidate_pack("pack")
                .unwrap_err()
                .contains("not a directory")
        );
    }
}
