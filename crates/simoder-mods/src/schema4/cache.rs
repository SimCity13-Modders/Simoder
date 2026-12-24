#![forbid(unsafe_code)]

//! Schema 4 derived-cache key, derived path, manifest and supplied-vs-derived digest comparison
//! (ADR-0004 "Supplied vs derived").
//!
//! Derived artifacts (the synthesized in-memory DBPF package, derived normal/control maps, the
//! region terrain pyramid) are **never authoritative and never distributed**; the author's source
//! tree is the only input. Their receipt is cached under
//! `mods/cache/regions/<mod-id>/<cache-key-digest>/`, where the leaf is
//! [`CacheKey::digest_hex`]; any change to the source tree, the synthesis contract, the raster
//! policy, the resource dictionary or the allocation binding therefore yields a new directory and
//! never collides with an older receipt. The cache is receipt-only: the DBPF package stays in
//! memory and is never persisted as a `.package` file (`DERIVED_CACHE_SCHEMA` v4).
//!
//! # Cache key
//!
//! [`CacheKey`] hashes the deterministic source-tree digest together with the revisions that change
//! the derived bytes:
//!
//! - [`SYNTHESIZER_REVISION`] — the in-memory synthesis contract revision (currently `v15`; see the
//!   constant for what each revision covers);
//! - [`simoder_formats::region_profile::RASTER_POLICY_VERSION`] — the data-raster policy;
//! - [`crate::schema4::RESOURCE_DICTIONARY_VERSION`] — the resource-role dictionary.
//!
//! The source digest ([`source_tree_digest`]) covers every regular file under the mod directory in
//! sorted relative-path order (path, byte length and content), so editing any raster, mask, `toml`
//! or image changes the key and invalidates the cache. The key never includes a timestamp, clock,
//! environment or absolute path.
//!
//! # Manifest and digest comparison
//!
//! [`DerivedManifest`] is the cache receipt: source digest, cache key, revisions, package digest and
//! size, every planned entry with its TGI/size/SHA-256, and every derived-capable artifact with the
//! author-supplied digest (when one exists) and the derived digest (recorded by the derivation
//! stage). When an author supplies an artifact that is normally derived (`control.png`,
//! `terrain.png`), [`compare_supplied_with_derived`] reports a digest disagreement instead of
//! silently preferring either side; [`compare_derived_artifacts`] is the pure single-artifact
//! comparison.

use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use simoder_core::{Digest as _, Sha256, hex};
use simoder_formats::region_profile::RASTER_POLICY_VERSION;
use walkdir::WalkDir;

use crate::config;

use super::support::is_safe_identifier;
use super::{RESOURCE_DICTIONARY_VERSION, SynthesisError, SynthesisPlan};

/// Revision of the Schema 4 in-memory synthesis contract (bump when planned entries or payload
/// encoding change, so cached derivations invalidate).
///
/// `v2` covers the multi-city slice (per-city F0/state/environment/icon emission, per-city
/// binding and city-list payloads, the class→F0 downsample and the state-map policy), whose
/// emitted manifest and package differ from `v1` for the same source tree.
///
/// `v3` adds the per-city claim-card image (`2F7D0004:0:fnv1_lower("{template}_{uid}_Zoom")`,
/// authored `city.toml icon` or the region `ui.thumb`/`ui.browseSellSheet` fallback) so the
/// region map stops showing the missing-image "?" placeholder for custom templates.
///
/// `v4` covers the authored-road regional synthesis (EcoPathSet v6 road networks, portals, edge
/// markers, regional/city units) and the junction-split path encoding; those derived payloads
/// changed after `v3` without a bump, so `v4` re-keys every authored-road mod.
///
/// `v5` normalizes the retail declaration `boxes`/`map.cities`/`map.greatWorks` into the
/// launcher's 16 km claim-map frame and derives the per-city claim-card Zoom from
/// `ui.isometricMap` (or resizes the `ui.thumb`/`ui.browseSellSheet` fallback to 350×245); the
/// emitted declaration and Zoom bytes change for every mod with authored `[map]`/artwork.
///
/// `v6` is the integrated revision: (`v5`) and authored-`city.egb` CityBox augmentation
/// independently claimed the same `v5` label with different derived bytes, so a `v5`
/// cache from one branch must not satisfy the other. `v6` combines the 16 km claim-map / Zoom
/// changes with CityBox augmentation (a recognized authored state gets one CityBox per region
/// city; old CityBoxes are replaced, other units/connections remapped, header `next_uid` updated),
/// re-keying every affected mod.
///
/// `v7` populates the city EGB Global Resource Bin Table `HasCoal`/`HasOre`/`HasOil` deposit
/// tiers from the state deposit EcoMaps for every synthesized 8 km city
/// recognized authored `city.egb`, and mirrors per-city claim ratings onto region cluster marker
/// unit bins; the emitted city/region state bytes change for affected mods.
///
/// `v8` is the region-identity and state-conversion revision. It derives the region environment
/// group from the region numeric id (`fnv1_lower(region_numeric_id)`; the shipped `1840525230`
/// identity hashes to `0x6BEC5DFF`) and re-keys region F0/ED tiles, region props, the region state
/// header environment and the region environment alias by that per-region group. It rewrites an
/// authored `region.egb` header environment to the derived group and augments/re-encodes authored
/// `city.egb` state (CityBox/slot/uid and deposit-bin changes), and writes each city's 0-based
/// city-list index into its city environment prop `1B53D525` so native `cTerrainGfx` setup selects
/// that city's own terrain F0 map instead of always city 0's. The emitted region/city
/// state bytes, region-scope TGI groups and per-city environment prop bytes change. It also keeps
/// canonical region-space metres in the declaration claim-map rows for regions up to 16 km
/// (downscaling only larger regions instead of the previous fixed 16 km frame), so the emitted
/// region declaration bytes change too; these derived-byte changes re-key affected caches.
///
/// `v9` is the cache/overlay split: EcoGame state entries (`region.state`, `city.egb`) are
/// `Delivery::Overlay` and are no longer serialized into the derived package; the receipt schema bumps
/// to `v3` with per-entry `delivery` and a `state_digest` pinning the overlay-delivered state
/// bundle. The emitted package bytes therefore change for every region even though the state
/// bytes themselves are unchanged.
///
/// `v10` removes the authored EcoGame-state input surface: the validator rejects any `*.egb` file
/// in a mod with `disallowed-egb` (no authored `region.egb`/`city.egb` preference, opaque
/// pass-through or CityBox-augmentation accept path). Derived bytes for mods that never shipped
/// `.egb` are unchanged; the revision is bumped so a cache produced while authored state was still
/// accepted is re-keyed as a whole and never reused for the changed input contract.
///
/// `v11` covers the payload changes since `v10` in the EGB-removal/transport series: the
/// shared-plot region-unit builder and declaration-aware anchors, the authored-height
/// terrain EcoMap layer, the derived water-depth and static water/oil base layers, the edge-marker
/// placement fix for portals outside the city box, the road/rail/water regional transport network
/// (entry classes, `order`-preserving paths and per-path Z), and the Confluence EP1 bootstrap
/// city states with their identity rewrite, layer overrides and EP1 anchor deposit ratings. These
/// change emitted region/city EGB bytes for shared-plot and transport mods, so a `v10` cache
/// cannot satisfy a `v11` derivation.
///
/// `v12` replaces the road-authored region site-0 cluster markers with the retail shared-plot
/// `0x8C9C3F0F` plot anchors (uid = city uid, 22 retail bins, `z` = the city's plot-anchor
/// terrain) and emits two plot auxiliaries (`0x752D7FDD`/`0x133D5E11`) per city; every
/// road-authored region state therefore changes bytes and a `v11` receipt cannot describe a
/// `v12` derivation.
///
/// `v13` authors optional anchor modes (`[[map.cities]] anchor`: `mid-mid` default, `top-left`, …;
/// validation converts authored coordinates to the plot centre) and emits the city-state
/// DATA_VIEW (`0x9085E5AC`) region-spaced at the city centre instead of the donor-local
/// `(1600, -1856)`.
///
/// `v14` removes the per-city height raster: city F0, the state EcoMap terrain and the plot-anchor
/// elevation are derived from the region `terrain.png` at each city's `[map.cities]` position
/// (aligned 4/8 km boxes are bit-identical region crops; 2 km off-grid boxes use bilinear cell
/// centres), `[map.cities].z` in the declaration uses each city's derived anchor height, and
/// `height.png` / `[rasters] terrain.height` are rejected (`retired-city-height`). Every city's
/// F0 and state terrain bytes can change, so a `v13` receipt cannot describe a `v14` derivation.
///
/// `v15` stores the synthesized city-state EcoMap layers (terrain, water depth, forest, soil) in
/// the native south-first row order of the F0 field and `eco.png`; the `v14` row-reversed terrain
/// layer rendered cities mirrored against the region and broke river continuity at plot borders.
pub const SYNTHESIZER_REVISION: &str = "schema4-synthesis-v15";

/// Cache layout version for the derived path under
/// `mods/cache/regions/<mod-id>/<cache-key-digest>/` and the receipt schema.
///
/// `v2` keys the directory by the full [`CacheKey::digest_hex`] (previously the leaf was the bare
/// source digest, which collided whenever only the synthesis contract changed).
///
/// `v3` records each entry's delivery lane (`package` or `overlay`) and the manifest-level
/// `state_digest` of the overlay-delivered EcoGame state bundle; the derived package contains only
/// `package` entries and never a `08068AED` state resource.
///
/// `v4` removes the persisted DBPF payload from the derived cache: the cache directory holds only
/// `manifest.json`, and the derived package is rebuilt in memory by synthesis and mounted through
/// an in-memory resource stream. The receipt still pins the in-memory derived package
/// (`package_digest`/`package_size`) and every entry's digest, but no `.package`/`.scmod` file is
/// written, read or required.
pub const DERIVED_CACHE_SCHEMA: &str = "simoder.region-cache.v4";

/// Deterministic digest of the mod's source tree (all regular files, sorted by relative path).
///
/// The digest is a lowercase SHA-256 hex string over the domain tag `simoder.schema4.source.v1`,
/// the file count, and for every file its `/`-separated relative path, byte length and content.
/// Symlinks/reparse points are refused; directories and the `mods/cache` tree outside the mod
/// directory are never included. No timestamp, locale or absolute path enters the digest.
///
/// # Errors
///
/// Returns [`SynthesisError::UnsafePath`] for a symlink/reparse point,
/// [`SynthesisError::Io`] when the directory cannot be walked, and
/// [`SynthesisError::SourceDigest`] for an unreadable or unstably sized file.
pub fn source_tree_digest(mod_directory: &Path) -> Result<String, SynthesisError> {
    let metadata = crate::assets::reject_reparse_or_symlink(mod_directory).map_err(|error| {
        SynthesisError::UnsafePath {
            path: mod_directory.display().to_string(),
            reason: error.to_string(),
        }
    })?;
    if !metadata.is_dir() {
        return Err(SynthesisError::SourceDigest(format!(
            "mod path is not a directory: {}",
            mod_directory.display()
        )));
    }
    let mut files: Vec<(String, PathBuf, u64)> = Vec::new();
    for entry in WalkDir::new(mod_directory)
        .follow_links(false)
        .sort_by_file_name()
    {
        let entry = entry
            .map_err(|error| SynthesisError::Io(format!("{}: {error}", mod_directory.display())))?;
        if entry.file_type().is_symlink() {
            return Err(SynthesisError::UnsafePath {
                path: entry.path().display().to_string(),
                reason: "symlinks/reparse points are not allowed in a mod source tree".to_string(),
            });
        }
        if !entry.file_type().is_file() {
            continue;
        }
        let relative = entry
            .path()
            .strip_prefix(mod_directory)
            .unwrap_or(entry.path())
            .components()
            .map(|component| component.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        let length = entry
            .metadata()
            .map_err(|error| SynthesisError::SourceDigest(format!("{relative}: {error}")))?
            .len();
        files.push((relative, entry.path().to_path_buf(), length));
    }
    files.sort_by(|left, right| left.0.cmp(&right.0));

    let mut hasher = Sha256::new();
    hasher.update(b"simoder.schema4.source.v1\0");
    hasher.update((files.len() as u64).to_le_bytes());
    for (relative, path, length) in &files {
        hasher.update((relative.len() as u64).to_le_bytes());
        hasher.update(relative.as_bytes());
        hasher.update(length.to_le_bytes());
        let mut file = fs::File::open(path)
            .map_err(|error| SynthesisError::SourceDigest(format!("{relative}: {error}")))?;
        let mut buffer = [0_u8; 64 * 1024];
        let mut read_total = 0_u64;
        loop {
            let read = file
                .read(&mut buffer)
                .map_err(|error| SynthesisError::SourceDigest(format!("{relative}: {error}")))?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
            read_total += read as u64;
        }
        if read_total != *length {
            return Err(SynthesisError::SourceDigest(format!(
                "{relative}: size changed while digesting ({length} declared, {read_total} read)"
            )));
        }
    }
    let digest: [u8; 32] = hasher.finalize().into();
    Ok(hex::encode(digest))
}

/// Key of one derived-cache entry: source digest + policy/dictionary/synthesizer revisions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheKey {
    /// Deterministic source-tree digest (lowercase SHA-256 hex).
    pub source_digest: String,
    /// Data-raster policy revision that shaped the derived bytes.
    pub raster_policy_version: u32,
    /// Resource-role dictionary revision that shaped the derived bytes.
    pub dictionary_version: u32,
    /// Synthesis contract revision.
    pub synthesizer_revision: &'static str,
    /// Allocated per-city binding value (`cities=<name>:<env>:<uid>;…`); empty for a source-only
    /// key, non-empty for every mount/synthesis key so env/uid changes re-synthesize.
    pub allocation: String,
}

impl CacheKey {
    /// Build the key for a source digest under the current policy, dictionary and synthesizer.
    pub fn for_source(source_digest: impl Into<String>) -> Self {
        Self::for_source_with_allocation(source_digest, "")
    }

    /// Build the key for a source digest and an allocated synthesis binding value
    /// (`SynthesisBinding::cache_string()`); env/uid changes therefore invalidate the cache key.
    pub fn for_source_with_allocation(
        source_digest: impl Into<String>,
        allocation: impl Into<String>,
    ) -> Self {
        Self {
            source_digest: source_digest.into(),
            raster_policy_version: RASTER_POLICY_VERSION,
            dictionary_version: RESOURCE_DICTIONARY_VERSION,
            synthesizer_revision: SYNTHESIZER_REVISION,
            allocation: allocation.into(),
        }
    }

    /// Stable digest of the full key (source digest + all three revisions + allocation binding).
    ///
    /// This is the derived-cache directory leaf ([`derived_cache_directory`]), the receipt's
    /// `cache_key` field and the `cache=<digest>` mount log field; editing any source file, bumping
    /// any revision or changing the allocation binding changes it.
    pub fn digest_hex(&self) -> String {
        let canonical = format!(
            "simoder.schema4.cache-key.v1\nsource={}\npolicy={}\ndictionary={}\nsynthesizer={}\nallocation={}\n",
            self.source_digest,
            self.raster_policy_version,
            self.dictionary_version,
            self.synthesizer_revision,
            self.allocation
        );
        let digest: [u8; 32] = Sha256::digest(canonical.as_bytes()).into();
        hex::encode(digest)
    }
}

/// Derived-cache directory for one cache key:
/// `mods/cache/regions/<mod-id>/<cache-key-digest>/`.
///
/// The leaf is [`CacheKey::digest_hex`], so a source edit, a synthesis-contract revision bump, a
/// policy/dictionary bump or an allocation binding change all yield a different directory. The mod
/// id and the key's source digest are validated so the derived path cannot escape the cache root;
/// a malformed key source digest is refused before any path is formed. Nothing is created on disk
/// by this function; it only computes the path.
///
/// # Errors
///
/// Returns [`SynthesisError::InvalidModId`] for a mod id that is not a safe identifier and
/// [`SynthesisError::SourceDigest`] for a key source digest that is not 64 lowercase hex
/// characters.
pub fn derived_cache_directory(
    mods_directory: &Path,
    mod_id: &str,
    cache_key: &CacheKey,
) -> Result<PathBuf, SynthesisError> {
    if !is_safe_identifier(mod_id) {
        return Err(SynthesisError::InvalidModId(mod_id.to_string()));
    }
    let source_digest = &cache_key.source_digest;
    if source_digest.len() != 64
        || !source_digest
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(SynthesisError::SourceDigest(format!(
            "source digest '{source_digest}' must be 64 lowercase hex characters"
        )));
    }
    Ok(mods_directory
        .join(config::SHARED_CACHE_DIR_NAME)
        .join("regions")
        .join(mod_id)
        .join(cache_key.digest_hex()))
}

/// Origin of one planned entry's payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryOrigin {
    /// Payload bytes came verbatim from a mod source file (`*.png`, image, locale, `city.egb`).
    Supplied,
    /// Payload bytes were synthesized from declared metadata (`region.toml` / `city.toml`).
    Synthesized,
}

impl EntryOrigin {
    /// Stable lowercase origin name used in the cache manifest.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Supplied => "supplied",
            Self::Synthesized => "synthesized",
        }
    }
}

/// One planned entry in the derived-cache manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestEntry {
    /// Role key (`terrain.height`, `city.deposits.coal`, `ui.thumb`, `locale.mod.en`, …).
    pub role: String,
    /// City the entry belongs to, when it is per-city.
    pub city: Option<String>,
    /// Canonical `TYPE:GROUP:INSTANCE` of the planned entry.
    pub tgi: String,
    /// `supplied` or `synthesized`.
    pub origin: String,
    /// Delivery lane: `package` (present in the in-memory derived DBPF package) or `overlay`
    /// (EcoGame state mounted by the host state overlay, never in the derived package).
    pub delivery: String,
    /// Dictionary native instance carried by the entry (deposit maps), when pinned.
    pub native_instance: Option<u32>,
    /// Payload size in bytes.
    pub size: u64,
    /// Lowercase SHA-256 hex of the payload bytes.
    pub sha256: String,
}

/// One derived-capable artifact in the cache manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestDerived {
    /// Artifact role (`terrain.control`, `terrain.normal`, `region.terrain`).
    pub role: String,
    /// City the artifact belongs to, when it is per-city.
    pub city: Option<String>,
    /// Algorithm revision that produces the derived bytes.
    pub algorithm: String,
    /// SHA-256 of the author-supplied artifact, when the author supplied one.
    pub supplied_digest: Option<String>,
    /// SHA-256 of the derived artifact, recorded when the derivation stage runs.
    pub derived_digest: Option<String>,
}

/// Cache receipt for one synthesized region snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DerivedManifest {
    /// Cache layout schema identifier ([`DERIVED_CACHE_SCHEMA`]).
    pub schema: String,
    /// Source-tree digest the receipt belongs to.
    pub source_digest: String,
    /// Full cache key digest ([`CacheKey::digest_hex`]).
    pub cache_key: String,
    /// Synthesis contract revision.
    pub synthesizer_revision: String,
    /// Data-raster policy revision.
    pub raster_policy_version: u32,
    /// Resource-role dictionary revision.
    pub dictionary_version: u32,
    /// Allocated per-city binding the synthesized package was built for
    /// (`cities=<name>:<env>:<uid>;…`; the full value also enters `cache_key`).
    pub allocation_binding: String,
    /// Lowercase SHA-256 hex of the in-memory synthesized DBPF package bytes (never persisted).
    pub package_digest: String,
    /// In-memory synthesized DBPF package size in bytes (never persisted).
    pub package_size: u64,
    /// SHA-256 hex of the canonical overlay-delivered state bundle (`None` when the plan carries no
    /// overlay state entries); pins the generated region/city state bytes outside the package.
    pub state_digest: Option<String>,
    /// Planned entries in canonical `(role, city)` order.
    pub entries: Vec<ManifestEntry>,
    /// Derived-capable artifacts in canonical order.
    pub derived: Vec<ManifestDerived>,
}

impl DerivedManifest {
    /// Build the receipt for one plan, cache key and in-memory synthesized package.
    pub fn from_plan(plan: &SynthesisPlan, cache_key: &CacheKey, package: &[u8]) -> Self {
        let mut entries: Vec<ManifestEntry> = plan
            .entries
            .iter()
            .map(|entry| ManifestEntry {
                role: entry.role(),
                city: entry.city().map(str::to_string),
                tgi: entry.resource.to_string(),
                origin: entry.origin.as_str().to_string(),
                delivery: entry.delivery.as_str().to_string(),
                native_instance: entry.native_instance,
                size: entry.data.len() as u64,
                sha256: sha256_hex(&entry.data),
            })
            .collect();
        entries.sort_by(|left, right| {
            left.role
                .cmp(&right.role)
                .then_with(|| left.city.cmp(&right.city))
                .then_with(|| left.tgi.cmp(&right.tgi))
        });
        let mut derived: Vec<ManifestDerived> = plan
            .derived
            .iter()
            .map(|artifact| ManifestDerived {
                role: artifact.role(),
                city: artifact.city().map(str::to_string),
                algorithm: artifact.algorithm.to_string(),
                supplied_digest: artifact.supplied_digest.clone(),
                derived_digest: None,
            })
            .collect();
        derived.sort_by(|left, right| {
            left.role
                .cmp(&right.role)
                .then_with(|| left.city.cmp(&right.city))
        });
        let state_digest = state_bundle_digest(&entries);
        Self {
            schema: DERIVED_CACHE_SCHEMA.to_string(),
            source_digest: cache_key.source_digest.clone(),
            cache_key: cache_key.digest_hex(),
            synthesizer_revision: cache_key.synthesizer_revision.to_string(),
            raster_policy_version: cache_key.raster_policy_version,
            dictionary_version: cache_key.dictionary_version,
            allocation_binding: cache_key.allocation.clone(),
            package_digest: sha256_hex(package),
            package_size: package.len() as u64,
            state_digest,
            entries,
            derived,
        }
    }

    /// Deterministic JSON bytes of the receipt (field order fixed, no maps, no timestamps).
    pub fn to_json_bytes(&self) -> Result<Vec<u8>, SynthesisError> {
        serde_json::to_vec(self)
            .map_err(|error| SynthesisError::Manifest(format!("manifest JSON: {error}")))
    }

    /// Digest of the receipt's JSON bytes.
    pub fn digest_hex(&self) -> Result<String, SynthesisError> {
        Ok(sha256_hex(&self.to_json_bytes()?))
    }

    /// Recompute the canonical overlay state-bundle digest from [`Self::entries`].
    ///
    /// Returns `None` when no entry has `delivery == "overlay"`. Used by the cache writer to
    /// verify that `state_digest` matches the entries it pins; returns `Some` for a bundle even
    /// when `Self::state_digest` is absent so a missing digest is detectable.
    pub fn computed_state_digest(&self) -> Option<String> {
        state_bundle_digest(&self.entries)
    }

    /// Record the digest of a derived artifact (from the derivation stage or a previous cache).
    ///
    /// Returns `true` when a matching `(role, city)` artifact exists and its `derived_digest` was
    /// set, `false` when the artifact is not in the manifest.
    pub fn record_derived_digest(&mut self, role: &str, city: Option<&str>, digest: &str) -> bool {
        if let Some(artifact) = self
            .derived
            .iter_mut()
            .find(|artifact| artifact.role == role && artifact.city.as_deref() == city)
        {
            artifact.derived_digest = Some(digest.to_string());
            true
        } else {
            false
        }
    }
}

/// Canonical digest of the overlay-delivered entries in `entries` (sorted manifest order).
///
/// The digest covers the domain tag, then for every `delivery == "overlay"` entry its role, city,
/// TGI and payload SHA-256; it is independent of map iteration order and pins exactly the state
/// bytes the host overlay must mount. `None` when the plan carries no overlay entries.
fn state_bundle_digest(entries: &[ManifestEntry]) -> Option<String> {
    let overlay: Vec<&ManifestEntry> = entries
        .iter()
        .filter(|entry| entry.delivery == "overlay")
        .collect();
    if overlay.is_empty() {
        return None;
    }
    let mut hasher = Sha256::new();
    hasher.update(b"simoder.schema4.state-bundle.v1\0");
    for entry in overlay {
        hasher.update(entry.role.as_bytes());
        hasher.update(b"\0");
        hasher.update(entry.city.as_deref().unwrap_or("").as_bytes());
        hasher.update(b"\0");
        hasher.update(entry.tgi.as_bytes());
        hasher.update(b"\0");
        hasher.update(entry.sha256.as_bytes());
        hasher.update(b"\n");
    }
    let digest: [u8; 32] = hasher.finalize().into();
    Some(hex::encode(digest))
}

/// Outcome of comparing one author-supplied derived-class artifact with a derived one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DerivedComparison {
    /// Neither side supplied nor derived.
    Neither,
    /// Only the author supplied the artifact; the derived stage has not run.
    SuppliedOnly {
        /// SHA-256 of the supplied bytes.
        supplied_digest: String,
    },
    /// Only the derived stage produced the artifact.
    DerivedOnly {
        /// SHA-256 of the derived bytes.
        derived_digest: String,
    },
    /// Both sides exist and are byte-identical.
    Match {
        /// SHA-256 of both sides.
        digest: String,
    },
    /// Both sides exist and differ; neither is silently preferred.
    Mismatch {
        /// SHA-256 of the author-supplied bytes.
        supplied_digest: String,
        /// SHA-256 of the derived bytes.
        derived_digest: String,
    },
}

/// Compare an author-supplied derived-class artifact with a derived artifact by digest.
///
/// ADR-0004 "Supplied vs derived": when both exist, the difference is reported instead of silently
/// preferring either side. This is the pure single-artifact comparison.
pub fn compare_derived_artifacts(
    supplied: Option<&[u8]>,
    derived: Option<&[u8]>,
) -> DerivedComparison {
    match (supplied, derived) {
        (None, None) => DerivedComparison::Neither,
        (Some(supplied), None) => DerivedComparison::SuppliedOnly {
            supplied_digest: sha256_hex(supplied),
        },
        (None, Some(derived)) => DerivedComparison::DerivedOnly {
            derived_digest: sha256_hex(derived),
        },
        (Some(supplied), Some(derived)) => {
            let supplied_digest = sha256_hex(supplied);
            let derived_digest = sha256_hex(derived);
            if supplied_digest == derived_digest {
                DerivedComparison::Match {
                    digest: supplied_digest,
                }
            } else {
                DerivedComparison::Mismatch {
                    supplied_digest,
                    derived_digest,
                }
            }
        }
    }
}

/// One supplied-vs-derived digest disagreement found between a plan and a cached receipt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DerivedDisagreement {
    /// Artifact role (`terrain.control`, `region.terrain`).
    pub role: String,
    /// City the artifact belongs to, when it is per-city.
    pub city: Option<String>,
    /// SHA-256 of the author-supplied artifact in the plan.
    pub supplied_digest: String,
    /// SHA-256 of the derived artifact recorded in the cached receipt.
    pub derived_digest: String,
}

/// Compare authored supplied artifacts in `plan` with derived digests recorded in `cached`.
///
/// For every derived-capable artifact the plan supplied (for example `control.png` or
/// `terrain.png`), a cached receipt that records a `derived_digest` for the same `(role, city)`
/// is compared. A differing digest is returned in [`DerivedDisagreement`] rather than choosing one
/// side; identical digests and artifacts with no recorded derivation produce no disagreement.
pub fn compare_supplied_with_derived(
    plan: &SynthesisPlan,
    cached: &DerivedManifest,
) -> Vec<DerivedDisagreement> {
    let mut disagreements = Vec::new();
    for artifact in &plan.derived {
        let Some(supplied_digest) = &artifact.supplied_digest else {
            continue;
        };
        let role = artifact.role();
        let city = artifact.city();
        let Some(recorded) = cached.derived.iter().find(|entry| {
            entry.role == role && entry.city.as_deref() == city && entry.derived_digest.is_some()
        }) else {
            continue;
        };
        let derived_digest = recorded.derived_digest.clone().unwrap_or_default();
        if derived_digest != *supplied_digest {
            disagreements.push(DerivedDisagreement {
                role,
                city: city.map(str::to_string),
                supplied_digest: supplied_digest.clone(),
                derived_digest,
            });
        }
    }
    disagreements
}

/// Lowercase SHA-256 hex of a byte slice.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest: [u8; 32] = Sha256::digest(bytes).into();
    hex::encode(digest)
}
