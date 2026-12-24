#![forbid(unsafe_code)]

//! Prepare a declared custom region's EcoGame state overlay at the profile's map side
//! (cache/overlay split).
//!
//! A custom region has two EcoGame state resources (`08068AED`): the regional site-`0` state and one
//! state per city. The engine reads the region state with the profile's dimensions once its
//! environment is accepted as the profile's provisioned region alias, and `cEcoMap::Read` refuses a
//! map whose serialized cell count is not `eco_side * eco_side`. The create-region flow copies the
//! mounted state into the new region's save directory, so the state the engine first reads is
//! exactly the mounted one — a fresh custom region therefore failed with
//! `SC_CITY_LOAD_FAILED_ERROR 102` before the city instance ever existed.
//!
//! Under the derived package carries **no** `08068AED` entries: the host synthesizes
//! the region and city states in memory (`simoder_mods::schema4::synthesize_generated_states`) and
//! [`prepare_region_bootstrap_overlay`] merges them into one in-memory DBPF overlay mounted at
//! priority 950 above the package (`REGION_BOOTSTRAP_PRIORITY`). Package-authored state resources
//! from legacy declarations are still handled: for every state resource whose environment is a
//! **provisioned region alias of a registered non-vanilla profile**, the serialized maps are resized
//! to that profile's `eco_side` (`simoder_formats::region_city_state::resize_state_maps`) and served
//! under the same resource identity. The authored package bytes and every other resource are
//! untouched.
//!
//! # Generated states
//!
//! Every generated state gets its target side from the explicit [`BootstrapIntent`] (the region's
//! owning profile: region extent/city profile for the site-`0` state, the allocated city profile for
//! each city state), falling back to the registry's unique environment owner only when no intent
//! names it. A generated state already at the target side is mounted **unchanged** (its packed bytes
//! are never recompressed); an opaque authored city state (non-EGB pass-through bytes) is likewise
//! mounted unchanged. A state whose side differs is resized to the target side. When a
//! package-authored state and a generated state share a TGI, the generated state wins.
//!
//! # Gating and fail-closed behavior
//!
//! - A vanilla registry, an environment without a profile, a profile's own city environment (the
//!   city state is already authored at the profile side) and an already profile-side package region
//!   state produce **no** package-derived overlay entry, so a vanilla or RegionView byte stream is
//!   unchanged.
//! - A declared region alias claimed by more than one profile (the shared Schema-4 donor site-0
//!   group in a multi-region session) is ambiguous for package-authored state and produces **no**
//!   overlay entry for it, so one region's state is never resized to another region's profile side
//!   generated states are resolved by the explicit intent instead.
//! - The transform refuses bytes it cannot prove: a package regional site-0 state (`0x7439CB9C`)
//!   without a valid EcoGame frame, a checksum that disagrees with its values, a truncated
//!   unit/path-set tail, an unsupported target side and an over-budget resized state all surface as
//!   an error, and the caller then mounts the declared package unchanged instead of serving guessed
//!   bytes. An unreadable **non-regional** package state resource (for example an opaque authored
//!   `city.egb`) is skipped and left untouched; a generated regional state that is not readable is an
//!   error. Resized state bytes are bounded by [`MAX_RESIZED_STATE_BYTES`] (128 MiB), which covers
//!   the `4 km` and `8 km` profiles; a profile whose `eco_side` would need a larger decompressed
//!   region state (the `32 km` profile's `2048`-side maps) keeps the authored layout and the
//!   instance gate's retail fallback.
//! - Every overlay state records its delivery lane and the SHA-256 of the source and mounted packed
//!   bytes, so the loader line is a digest-pinned record of exactly what the mount serves.

use std::io::{Read, Write};

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use simoder_core::Tgi;
use simoder_core::{Digest, Sha256};
use simoder_formats::Package;
use simoder_formats::build_resource_overlay;
use simoder_formats::region_city_state::{
    MAX_RESIZED_STATE_BYTES, resize_state_maps, state_map_sides,
};
use simoder_formats::region_state::environment_from_state_bytes;
use simoder_mods::schema4::{GeneratedState, RETAIL_REGION_STATE_INSTANCE};

use crate::region_engine::RegionEnvironmentRegistry;

/// EcoGame state resource type shared by a region's site states and its city states
/// (`type.egb_state` in the canonical dictionary).
pub const STATE_RESOURCE_TYPE_ID: u32 = simoder_formats::symbol_dictionary::EGB_STATE_TYPE_ID;

/// Largest packed (gzip) state resource accepted for one resource.
pub const MAX_PACKED_STATE_BYTES: u64 = 64 * 1024 * 1024;

/// Largest packed state bytes read from one package across all of its state resources.
pub const MAX_TOTAL_PACKED_STATE_BYTES: u64 = 256 * 1024 * 1024;

/// Where one overlay state resource came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateDelivery {
    /// Authored in the declared package and resized (or copied) into the overlay.
    Package,
    /// Synthesized in memory by `simoder-mods` and delivered only by the overlay.
    Generated,
}

impl StateDelivery {
    /// Stable lowercase delivery name used in the loader `region-bootstrap` line.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Package => "package",
            Self::Generated => "generated",
        }
    }
}

/// Explicit target sides for generated states, derived from the region's owning profile.
///
/// Generated region/city states are synthesized at their serialized side and must be mounted at
/// the profile side the engine will read them with. The loader builds this intent from the region
/// declaration (region extent and per-city profiles); it lets generated states mount even when a
/// region alias is claimed by more than one profile, while package-authored state keeps the
/// registry's shared-alias guard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootstrapIntent {
    /// Region (site-`0`) environment group the generated region state carries.
    pub region_environment: u32,
    /// Target `eco_side` for the generated region state.
    pub region_side: u32,
    /// Target `eco_side` for each generated city state, keyed by allocated city environment.
    pub city_sides: Vec<(u32, u32)>,
}

impl BootstrapIntent {
    /// Build an intent; city target sides are sorted by environment for deterministic behavior.
    pub fn new(
        region_environment: u32,
        region_side: u32,
        city_sides: impl IntoIterator<Item = (u32, u32)>,
    ) -> Self {
        let mut city_sides: Vec<(u32, u32)> = city_sides.into_iter().collect();
        city_sides.sort_unstable();
        city_sides.dedup();
        Self {
            region_environment,
            region_side,
            city_sides,
        }
    }

    /// Target `eco_side` for a generated city state carrying `environment`.
    pub fn city_side(&self, environment: u32) -> Option<u32> {
        self.city_sides
            .iter()
            .find(|(env, _)| *env == environment)
            .map(|(_, side)| *side)
    }
}

/// One declared region state resource resized from its authored side to the profile side.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegionBootstrapState {
    /// Resource identity the overlay replaces, identical to the authored package entry.
    pub resource: Tgi,
    /// `environment` group the authored state declares (the profile's region alias).
    pub environment: u32,
    /// Delivery lane: resized package-authored state or generated overlay-only state.
    pub delivery: StateDelivery,
    /// Authored serialized map side, or `None` when the state's maps disagree on a side.
    pub source_side: Option<u32>,
    /// Profile `eco_side` every resized map now has.
    pub target_side: u32,
    /// Number of maps in the state.
    pub maps: usize,
    /// SHA-256 of the authored packed (gzip) state bytes.
    pub source_sha256: [u8; 32],
    /// SHA-256 of the resized packed (gzip) state bytes the overlay serves.
    pub resized_sha256: [u8; 32],
}

impl RegionBootstrapState {
    /// Human-readable `side=`/`digest=` fragment for the loader's `region-bootstrap` line.
    pub fn describe(&self) -> String {
        let side = self
            .source_side
            .map_or_else(|| "mixed".to_string(), |side| side.to_string());
        format!(
            "delivery={} env=0x{:08X} side={side}->{} maps={} sha={}->{}",
            self.delivery.as_str(),
            self.environment,
            self.target_side,
            self.maps,
            short_hex(&self.source_sha256),
            short_hex(&self.resized_sha256)
        )
    }
}

/// In-memory DBPF overlay replacing a declared package's region states with profile-side ones.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegionBootstrapOverlay {
    overlay: Vec<u8>,
    states: Vec<RegionBootstrapState>,
}

impl RegionBootstrapOverlay {
    /// Deterministic DBPF v3 bytes to mount above the declared package.
    pub fn overlay_bytes(&self) -> &[u8] {
        &self.overlay
    }

    /// Every resource the overlay replaces, with its provenance.
    pub fn states(&self) -> &[RegionBootstrapState] {
        &self.states
    }

    /// One line naming every replaced resource, for the loader log.
    pub fn describe(&self) -> String {
        self.states
            .iter()
            .map(RegionBootstrapState::describe)
            .collect::<Vec<_>>()
            .join("; ")
    }
}

/// Build the profile-side region-state overlay for one declared package.
///
/// `package` is the already validated declared resource package, or `None` when the region's
/// derived package is held only in memory (Schema 4, whose derived package never carries a
/// `08068AED` state resource); `registry` supplies the provisioned region aliases and their profile
/// dimensions. The returned overlay replaces exactly the state resources whose environment is a
/// non-vanilla profile's region alias and whose maps are not already at that profile's side, then
/// adds every generated region/city state (`generated`).
///
/// # Errors
///
/// Returns a diagnostic when a state resource cannot be read, does not carry a supported EcoGame
/// environment, its resized form cannot be proven structurally valid, or its packed size exceeds
/// this module's bounds. An error makes the caller keep the authored package unmounted-by-overlay
/// (fail closed), never serve unproven bytes.
pub fn prepare_region_bootstrap_overlay(
    package: Option<&Package>,
    registry: &RegionEnvironmentRegistry,
    generated: &[GeneratedState],
    intent: Option<&BootstrapIntent>,
) -> Result<Option<RegionBootstrapOverlay>, String> {
    let mut entries: Vec<(Tgi, Vec<u8>)> = Vec::new();
    let mut states = Vec::new();
    let mut packed_total = 0u64;
    if let Some(package) = package {
        for entry in package
            .entries()
            .iter()
            .filter(|entry| entry.id.type_id == STATE_RESOURCE_TYPE_ID)
        {
            let packed = package
                .read(entry)
                .map_err(|error| format!("state resource {} is unreadable: {error}", entry.id))?;
            let packed_len = u64::try_from(packed.len()).unwrap_or(u64::MAX);
            packed_total = packed_total.saturating_add(packed_len);
            if packed_len > MAX_PACKED_STATE_BYTES || packed_total > MAX_TOTAL_PACKED_STATE_BYTES {
                return Err(format!(
                    "state resource {} is {} bytes, above the state resource bounds",
                    entry.id,
                    packed.len()
                ));
            }
            let environment = match environment_from_state_bytes(&packed) {
                Ok(environment) => environment,
                // An opaque authored non-regional state (e.g. a pass-through non-8 km `city.egb`)
                // cannot be a provisioned region alias; leave it untouched and keep scanning so the
                // regional site-0 state can still receive its profile-side overlay.
                Err(_) if entry.id.instance != RETAIL_REGION_STATE_INSTANCE => continue,
                Err(error) => {
                    return Err(format!(
                        "state resource {} does not carry a supported EcoGame environment: {error}",
                        entry.id
                    ));
                }
            };
            let Some((profile_environment, profile)) =
                registry.state_environment_owner(environment)
            else {
                continue;
            };
            // The region state is the profile's provisioned region alias; the profile's own city
            // environment state is authored at the profile side already, and a registered vanilla
            // profile never takes a custom layout. A **declared** `2 km` custom city is custom despite
            // its retail-equal dimensions, so its region alias still takes the profile-side layout.
            if u64::from(environment) == profile_environment
                || !registry.state_environment_is_custom(environment)
            {
                continue;
            }
            let target_side = profile.eco_side();
            let state = decompress_state(&packed, entry.id)?;
            let sides = state_map_sides(&state).map_err(|error| {
                format!("state resource {} cannot be walked: {error}", entry.id)
            })?;
            if sides.is_empty() || sides.iter().all(|side| *side == target_side) {
                continue;
            }
            let resized = resize_state_maps(&state, target_side).map_err(|error| {
                format!(
                    "state resource {} cannot be resized to side {target_side}: {error}",
                    entry.id
                )
            })?;
            let resized_packed = compress_state(&resized)?;
            states.push(RegionBootstrapState {
                resource: entry.id,
                environment,
                delivery: StateDelivery::Package,
                source_side: uniform_side(&sides),
                target_side,
                maps: sides.len(),
                source_sha256: digest_of(&packed),
                resized_sha256: digest_of(&resized_packed),
            });
            entries.push((entry.id, resized_packed));
        }
    }
    // Pass 2: generated states synthesized in memory. Generated states win over a same-TGI
    // package-authored state; after the package carries none.
    for state in generated {
        let packed_len = u64::try_from(state.packed.len()).unwrap_or(u64::MAX);
        packed_total = packed_total.saturating_add(packed_len);
        if packed_len > MAX_PACKED_STATE_BYTES || packed_total > MAX_TOTAL_PACKED_STATE_BYTES {
            return Err(format!(
                "generated state {} is {} bytes, above the state resource bounds",
                state.tgi,
                state.packed.len()
            ));
        }
        if state.side.is_none() && state.is_region() {
            return Err(format!(
                "generated regional state {} is not a readable EcoGame state",
                state.tgi
            ));
        }
        let target_side = generated_target_side(state, registry, intent)?;
        entries.retain(|(resource, _)| *resource != state.tgi);
        states.retain(|existing| existing.resource != state.tgi);
        let source_sha256 = digest_of(&state.packed);
        match state.side {
            Some(source_side) if source_side != target_side => {
                let raw = decompress_state(&state.packed, state.tgi)?;
                let resized = resize_state_maps(&raw, target_side).map_err(|error| {
                    format!(
                        "generated state {} cannot be resized to side {target_side}: {error}",
                        state.tgi
                    )
                })?;
                let resized_packed = compress_state(&resized)?;
                states.push(RegionBootstrapState {
                    resource: state.tgi,
                    environment: state.environment,
                    delivery: StateDelivery::Generated,
                    source_side: Some(source_side),
                    target_side,
                    maps: state.maps,
                    source_sha256,
                    resized_sha256: digest_of(&resized_packed),
                });
                entries.push((state.tgi, resized_packed));
            }
            // Same side: mount the generated packed bytes unchanged. Opaque authored city state
            // (non-EGB pass-through bytes) is likewise mounted unchanged.
            _ => {
                states.push(RegionBootstrapState {
                    resource: state.tgi,
                    environment: state.environment,
                    delivery: StateDelivery::Generated,
                    source_side: state.side,
                    target_side,
                    maps: state.maps,
                    source_sha256,
                    resized_sha256: source_sha256,
                });
                entries.push((state.tgi, state.packed.clone()));
            }
        }
    }
    if entries.is_empty() {
        return Ok(None);
    }
    let overlay = build_resource_overlay(&entries)
        .map_err(|error| format!("bootstrap overlay cannot be built: {error}"))?;
    Ok(Some(RegionBootstrapOverlay { overlay, states }))
}

/// Resolve a generated state's target side from the bootstrap intent, falling back to the
/// registry's unique environment owner. Fails closed when neither names a profile.
fn generated_target_side(
    state: &GeneratedState,
    registry: &RegionEnvironmentRegistry,
    intent: Option<&BootstrapIntent>,
) -> Result<u32, String> {
    if let Some(intent) = intent {
        if state.is_region() && intent.region_environment == state.environment {
            return Ok(intent.region_side);
        }
        if let Some(side) = intent.city_side(state.environment) {
            return Ok(side);
        }
    }
    if let Some((_, profile)) = registry.state_environment_owner(state.environment) {
        return Ok(profile.eco_side());
    }
    Err(format!(
        "generated state {} has no owning profile or bootstrap intent for environment 0x{:08X}",
        state.tgi, state.environment
    ))
}

/// The one side every map shares, or `None` when they disagree.
fn uniform_side(sides: &[u32]) -> Option<u32> {
    let first = *sides.first()?;
    sides.iter().all(|side| *side == first).then_some(first)
}

/// Decompress one packed EcoGame state under the resized-state byte bound.
fn decompress_state(packed: &[u8], resource: Tgi) -> Result<Vec<u8>, String> {
    let mut state = Vec::new();
    GzDecoder::new(packed)
        .take(u64::try_from(MAX_RESIZED_STATE_BYTES).unwrap_or(u64::MAX) + 1)
        .read_to_end(&mut state)
        .map_err(|error| format!("state resource {resource} is not readable gzip: {error}"))?;
    if state.len() > MAX_RESIZED_STATE_BYTES {
        return Err(format!(
            "state resource {resource} exceeds the {MAX_RESIZED_STATE_BYTES} byte state bound"
        ));
    }
    Ok(state)
}

/// Compress one resized EcoGame state deterministically (the gzip header carries no timestamp).
fn compress_state(state: &[u8]) -> Result<Vec<u8>, String> {
    let mut packed = Vec::new();
    let mut encoder = GzEncoder::new(&mut packed, Compression::default());
    encoder
        .write_all(state)
        .map_err(|error| format!("resized state cannot be compressed: {error}"))?;
    encoder
        .finish()
        .map_err(|error| format!("resized state cannot be compressed: {error}"))?;
    Ok(packed)
}

/// SHA-256 of one byte slice.
fn digest_of(bytes: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher.finalize().into()
}

/// First eight bytes of a digest as lowercase hex, for one bounded log line.
fn short_hex(digest: &[u8; 32]) -> String {
    let mut text = String::with_capacity(16);
    for byte in &digest[..8] {
        text.push_str(&format!("{byte:02x}"));
    }
    text
}
