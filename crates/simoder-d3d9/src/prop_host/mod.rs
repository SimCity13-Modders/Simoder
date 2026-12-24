#![forbid(unsafe_code)]

//! Shared `GlobalPropHost` owning vanilla `0x00B1B104` PROP reads, owner-scoped script
//! overrides (definition and ephemeral per-instance), DBPF overlay synthesis, read-only
//! building feed snapshots, and honest live-apply status tracking for every script language
//! (`Luau`, `JavaScript`, `TypeScript`, `TSX`, `JSX`).
//!
//! One instance is held by [`crate::runtime::IntegratedSimoderRuntime`] and shared by the QuickJS
//! `simoder.props` bridge and the `Simoder-Base` Luau `api.props` bridge. Reads are computed from
//! the active [`PatchRegistry`] snapshot layered over vanilla `PropertyFile` data (the lazily
//! opened highest-version EcoGame script packages plus `SimCityData` fallback and a bounded
//! in-memory cache, or a test-injected synthetic base).
//! Per-instance overrides are ephemeral: they live only for the active city generation and are
//! applied at runtime through the verified `cEcoUnit::ApplyRule` detour.

pub(crate) mod aliases;
mod base_loader;
pub(crate) mod building_feed;
#[cfg(test)]
mod building_feed_tests;
mod instance;
#[cfg(test)]
mod instance_tests;
mod overlay;
mod owner;
mod read;
#[cfg(test)]
mod scale_tests;
#[cfg(test)]
mod tests;

pub(crate) use crate::prop_instance_hook::drain_instance_apply_observations;
pub use crate::prop_instance_hook::initialize_instance_hook;
#[cfg(test)]
pub(crate) use crate::prop_instance_hook::record_synthetic_apply_observation;
pub use crate::prop_native_refresh::reload_dispatched_count;
pub use crate::prop_native_refresh::{NativeResourceKey, initialize_prop_live_refresh};
pub use building_feed::initialize_building_feed;
pub use instance::{
    ActiveInstanceBinScale, BIN_SCALE_RULES, BinScaleRule, PROP_SC_UNIT_MAINTENANCE_COST,
    PROP_WATER_PRODUCER_AMOUNT_MINIMUM, PROP_WATER_PRODUCER_AMOUNT_PER_STEP,
    RESOURCE_ID_EXPENSES_FROM_MAINTENANCE, RESOURCE_ID_WATER_MIN, RESOURCE_ID_WATER_PRODUCTION,
    bin_scale_rule, compute_bin_scale_delta, compute_scale_ratio,
};
pub use owner::{OwnerOverrideSnapshot, PropOverrideKey};

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use simoder_core::{Digest, Sha256, Tgi, tgi_key};
use simoder_formats::{
    BuildingInstanceSnapshot, BuildingRef, PropApplyStatus, PropObservation,
    PropResourceInspection, PropScope, PropertyFile, flatten_parent_inheritance,
};
use simoder_mods::{PatchRegistry, PatchRegistrySnapshot, apply_patches_to_property_file};
use simoder_scripting::{PropObserver, ScriptError, ScriptOverrideEntry};

/// Maximum number of raw vanilla `PropertyFile` documents retained in the in-memory cache.
const MAX_BASE_CACHE_ENTRIES: usize = 256;

/// Per-target live application status recorded by mutations, overlay synthesis, and refresh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TargetLiveStatus {
    /// Patch registry generation when this status was observed/recorded.
    pub generation: u64,
    /// Current honest apply status for the target.
    pub status: PropApplyStatus,
    /// Registry generation for which `OnDatabaseRecordChanged` was already dispatched, if any.
    ///
    /// Reset to `None` whenever a mutation marks the target [`PropApplyStatus::LivePending`]
    /// for a new generation so the game-thread refresh dispatches at most once per generation.
    pub dispatched_generation: Option<u64>,
    /// Observation timestamp in milliseconds since the Unix epoch.
    pub observed_at_unix_ms: u64,
}

/// Counts returned by [`GlobalPropHost::refresh_pending_props_on_game_thread`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PropRefreshSummary {
    /// Patch registry generation current at refresh time.
    pub generation: u64,
    /// Targets reported [`PropApplyStatus::LiveApplied`].
    pub applied: usize,
    /// Targets still waiting for a live resource reload.
    pub pending: usize,
    /// Targets whose overlay synthesis or native application failed.
    pub failed: usize,
    /// Count of `OnDatabaseRecordChanged` (`0xF62ADF`) reload dispatches accepted so far.
    pub reload_dispatched: u64,
}

/// Process-wide vanilla files, override state, live status, and overlay synthesis cache.
struct HostState {
    /// Validated game installation root, when known.
    game_root: Option<PathBuf>,
    /// Lazily opened EcoGame script packages plus the `SimCityData` fallback provider.
    base_loader: Option<Arc<base_loader::BaseLoader>>,
    /// Whether opening `base_loader` for the current `game_root` has already been attempted.
    base_loader_attempted: bool,
    /// Bounded raw parsed vanilla cache keyed by canonical TGI tuple.
    base_cache: BTreeMap<(u32, u32, u32), Option<Arc<PropertyFile>>>,
    /// Test-injected vanilla files shadowing provider reads, keyed by canonical TGI tuple.
    synthetic_bases: BTreeMap<(u32, u32, u32), PropertyFile>,
    /// Monotonic revision bumped whenever synthetic bases change.
    synthetic_revision: u64,
    /// Fingerprint of `(game_root, synthetic_revision)` invalidating the overlay cache.
    base_root_fingerprint: u64,
    /// Reduced script overrides per owning mod.
    owner_overrides: BTreeMap<String, BTreeMap<PropOverrideKey, ScriptOverrideEntry>>,
    /// Honest per-target live application status keyed by canonical TGI tuple.
    target_status: BTreeMap<(u32, u32, u32), TargetLiveStatus>,
    /// Last synthesized overlay resources keyed by `(registry generation, base fingerprint)`.
    overlay_cache: Option<overlay::OverlayCacheEntry>,
    /// Latest read-only building feed snapshot indexed by canonical [`BuildingRef`].
    building_feed: building_feed::BuildingFeedState,
    /// Distinct live building-feed errors already logged for the current continuous error episode.
    logged_building_feed_errors: BTreeSet<String>,
    /// Ephemeral per-instance override state and compiled hook scale list.
    instance_store: instance::InstanceOverrideStore,
    /// Whether instance state must be rebuilt from owner maps and the building feed.
    instance_dirty: bool,
    /// Patch registry generation captured by the last instance-state rebuild.
    instance_registry_generation: u64,
}

/// Shared authoritative PROP host for all script runtimes.
pub struct GlobalPropHost {
    patch_registry: Arc<PatchRegistry>,
    state: Mutex<HostState>,
}

impl GlobalPropHost {
    /// Construct a host wired to `patch_registry` with no game root, bases, or overrides.
    pub fn new(patch_registry: Arc<PatchRegistry>) -> Self {
        Self {
            patch_registry,
            state: Mutex::new(HostState {
                game_root: None,
                base_loader: None,
                base_loader_attempted: false,
                base_cache: BTreeMap::new(),
                synthetic_bases: BTreeMap::new(),
                synthetic_revision: 0,
                base_root_fingerprint: root_fingerprint(None, 0),
                owner_overrides: BTreeMap::new(),
                target_status: BTreeMap::new(),
                overlay_cache: None,
                building_feed: building_feed::BuildingFeedState::new(),
                logged_building_feed_errors: BTreeSet::new(),
                instance_store: instance::InstanceOverrideStore::default(),
                instance_dirty: false,
                instance_registry_generation: 0,
            }),
        }
    }

    /// Borrow the shared [`PatchRegistry`] backing this host.
    pub fn patch_registry(&self) -> Arc<PatchRegistry> {
        Arc::clone(&self.patch_registry)
    }

    /// Update the validated game root, invalidating the provider, vanilla cache, and overlay cache.
    pub fn set_game_root(&self, root: Option<PathBuf>) {
        let mut state = self.state.lock();
        state.game_root = root;
        state.base_loader = None;
        state.base_loader_attempted = false;
        state.base_cache.clear();
        state.base_root_fingerprint =
            root_fingerprint(state.game_root.as_deref(), state.synthetic_revision);
        state.overlay_cache = None;
    }

    /// Inject one synthetic vanilla PROP definition used by offline unit/integration tests.
    pub fn set_synthetic_base(&self, target: Tgi, file: PropertyFile) {
        let mut state = self.state.lock();
        state.synthetic_bases.insert(tgi_key(target), file);
        state.synthetic_revision = state.synthetic_revision.wrapping_add(1);
        state.base_cache.clear();
        state.base_root_fingerprint =
            root_fingerprint(state.game_root.as_deref(), state.synthetic_revision);
        state.overlay_cache = None;
    }

    /// Remove every test-injected synthetic vanilla base.
    pub fn clear_synthetic_bases(&self) {
        let mut state = self.state.lock();
        state.synthetic_bases.clear();
        state.synthetic_revision = state.synthetic_revision.wrapping_add(1);
        state.base_cache.clear();
        state.base_root_fingerprint =
            root_fingerprint(state.game_root.as_deref(), state.synthetic_revision);
        state.overlay_cache = None;
    }

    /// Return the cached base-root fingerprint used to key overlay synthesis.
    pub fn base_root_fingerprint(&self) -> u64 {
        self.state.lock().base_root_fingerprint
    }

    /// Inject synthetic building snapshots for `city_gen` (offline tests and standalone hosts).
    ///
    /// Changing `city_gen` (including `0` for no active city) or dropping a snapshot
    /// automatically purges every stale per-instance override.
    pub fn set_synthetic_instances(&self, city_gen: u64, instances: Vec<BuildingInstanceSnapshot>) {
        let mut state = self.state.lock();
        let update = state
            .building_feed
            .set_synthetic_instances(city_gen, instances);
        if update.generation_changed || update.changed {
            state.instance_dirty = true;
        }
        instance::refresh_instance_state_locked(self, &mut state);
    }

    /// Return the latest read-only building snapshot list for script `instances()` calls.
    pub fn building_instances(&self) -> Vec<BuildingInstanceSnapshot> {
        self.state.lock().building_feed.instances().to_vec()
    }

    /// Poll the live game-thread building feed, purge stale instance overrides, refresh compiled
    /// hook scales, and promote observed hook applications to [`PropApplyStatus::LiveApplied`].
    ///
    /// Must run on the game thread; on x64/tests the retail collector is skipped so synthetic
    /// feeds remain authoritative while hook observation promotion still runs.
    pub fn poll_building_feed_on_game_thread(&self) {
        let mut state = self.state.lock();
        let mut building_feed_warning = None;
        match building_feed::collect_live_building_observation() {
            Ok(observation) => {
                state.logged_building_feed_errors.clear();
                let update = state.building_feed.apply_live_observation(observation);
                if update.generation_changed || update.changed {
                    state.instance_dirty = true;
                }
            }
            Err(error) => {
                if state.logged_building_feed_errors.insert(error.clone()) {
                    building_feed_warning = Some(error);
                }
            }
        }
        let registry_generation = self.patch_registry.generation();
        if state.instance_dirty || state.instance_registry_generation != registry_generation {
            instance::refresh_instance_state_locked(self, &mut state);
        }
        let observations = drain_instance_apply_observations();
        state.instance_store.promote_observations(observations);
        drop(state);
        if let Some(error) = building_feed_warning {
            log_building_feed_error(&error);
        }
    }

    /// Return the honest live status of one active `(building_ref, property_id)` instance override.
    pub fn instance_live_status(
        &self,
        building_ref: &str,
        property_id: u32,
    ) -> Option<PropApplyStatus> {
        let reference = BuildingRef::parse(building_ref).ok()?;
        self.state
            .lock()
            .instance_store
            .status_for(&reference, property_id)
    }

    /// Return the compiled active per-instance bin-scale list (diagnostics/tests).
    #[cfg(test)]
    pub(crate) fn active_instance_scales(&self) -> Vec<ActiveInstanceBinScale> {
        self.state.lock().instance_store.scales().to_vec()
    }

    /// Probe every target still marked [`PropApplyStatus::LivePending`] on the game thread.
    ///
    /// On verified x86 `SimCity.exe 10.3.6.0`, once all readiness checks pass, this invokes the
    /// verified `OnDatabaseRecordChanged` (`RVA 0x0005_E240`, `cdecl`) callback with the live
    /// mounted database pointer and the `0x00B1B104` resource key so retail enqueues `0xF62ADF` →
    /// `cAppSystem::HandleMessage` → `Manager::ReloadResource` asynchronously. Because dispatch is
    /// queued, every target honestly remains [`PropApplyStatus::LivePending`] until a later
    /// readback confirms the reload; `reload_dispatched` counts accepted dispatches. Any readiness
    /// failure fails closed without calling. Each `(target, generation)` pair is dispatched at
    /// most once: targets whose [`TargetLiveStatus::dispatched_generation`] already equals the
    /// current registry generation are skipped, preventing 30–60 Hz UI ticks from re-enqueuing
    /// `OnDatabaseRecordChanged` until a new mutation advances the generation. The
    /// `resource_bridge` priority-1000 DBPF overlay continues serving every `0x00B1B104` open.
    pub fn refresh_pending_props_on_game_thread(&self) -> PropRefreshSummary {
        let generation = self.patch_registry.generation();
        let pending: Vec<Tgi> = {
            let state = self.state.lock();
            state
                .target_status
                .iter()
                .filter(|(_, entry)| {
                    entry.status == PropApplyStatus::LivePending
                        && entry.dispatched_generation != Some(generation)
                })
                .map(|(&key, _)| tgi_from_key(key))
                .collect()
        };
        for target in pending {
            let refreshed =
                crate::prop_native_refresh::try_reload_prop_resource_on_game_thread(target);
            let mut state = self.state.lock();
            let key = tgi_key(target);
            if let Some(entry) = state.target_status.get_mut(&key) {
                entry.generation = generation;
                entry.status = refreshed;
                entry.dispatched_generation = Some(generation);
                entry.observed_at_unix_ms = now_unix_ms();
            }
        }
        let state = self.state.lock();
        let mut summary = PropRefreshSummary {
            generation,
            reload_dispatched: reload_dispatched_count(),
            ..PropRefreshSummary::default()
        };
        for entry in state.target_status.values() {
            match entry.status {
                PropApplyStatus::LiveApplied => summary.applied += 1,
                PropApplyStatus::LivePending => summary.pending += 1,
                PropApplyStatus::LiveFailed => summary.failed += 1,
                PropApplyStatus::Active => {}
            }
        }
        summary
    }

    /// Record one live application status for `target` (used by tests to simulate native apply).
    #[cfg(test)]
    pub(crate) fn record_status(&self, target: Tgi, generation: u64, status: PropApplyStatus) {
        let mut state = self.state.lock();
        state.target_status.insert(
            tgi_key(target),
            TargetLiveStatus {
                generation,
                status,
                dispatched_generation: None,
                observed_at_unix_ms: now_unix_ms(),
            },
        );
    }
}

impl PropObserver for GlobalPropHost {
    /// Resolve layered vanilla + patched PROP values for the shared scripting codec.
    fn read_prop(
        &self,
        target: Tgi,
        property_id: u32,
        scope: &PropScope,
        live: bool,
    ) -> Result<Option<PropObservation>, ScriptError> {
        self.read_observation(target, property_id, scope, live)
    }

    /// Resolve the patched property catalog for one PROP resource.
    fn inspect_resource(&self, target: Tgi) -> Result<Option<PropResourceInspection>, ScriptError> {
        self.inspect_target(target)
    }

    /// Return the latest read-only placed-building snapshot list.
    fn list_instances(&self) -> Result<Vec<BuildingInstanceSnapshot>, ScriptError> {
        Ok(self.building_instances())
    }
}

/// Reconstruct a [`Tgi`] from its canonical `(type_id, group, instance)` tuple.
fn tgi_from_key(key: (u32, u32, u32)) -> Tgi {
    Tgi {
        type_id: key.0,
        group: key.1,
        instance: key.2,
    }
}

/// Current wall-clock Unix timestamp in milliseconds (saturating on clock errors).
fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
        })
}

/// Deterministic fingerprint over the game root path and synthetic base revision.
fn root_fingerprint(game_root: Option<&Path>, synthetic_revision: u64) -> u64 {
    let mut hasher = Sha256::new();
    if let Some(root) = game_root {
        hasher.update(root.to_string_lossy().as_bytes());
    }
    hasher.update(synthetic_revision.to_le_bytes());
    let digest: [u8; 32] = hasher.finalize().into();
    u64::from_le_bytes(digest[..8].try_into().expect("SHA-256 digest is 32 bytes"))
}

/// Load a raw (unflattened) vanilla `PropertyFile` from synthetic bases or the lazy provider.
fn load_raw_locked(state: &mut HostState, target: Tgi) -> Option<PropertyFile> {
    let key = tgi_key(target);
    if let Some(file) = state.synthetic_bases.get(&key) {
        return Some(file.clone());
    }
    if let Some(cached) = state.base_cache.get(&key) {
        return cached.as_ref().map(|file| (**file).clone());
    }
    if !state.base_loader_attempted
        && let Some(root) = state.game_root.clone()
    {
        state.base_loader_attempted = true;
        if let Ok(loader) = base_loader::BaseLoader::open(&root) {
            state.base_loader = Some(Arc::new(loader));
        }
    }
    let parsed = state.base_loader.clone().and_then(|loader| {
        loader
            .read_resource_bytes(target)
            .and_then(|bytes| PropertyFile::parse(&bytes).ok())
            .map(Arc::new)
    });
    if state.base_cache.len() >= MAX_BASE_CACHE_ENTRIES && !state.base_cache.contains_key(&key) {
        state.base_cache.clear();
    }
    state.base_cache.insert(key, parsed.clone());
    parsed.map(|file| (*file).clone())
}

/// Log one live building-feed collection failure when the Windows loader logger is available.
fn log_building_feed_error(error: &str) {
    #[cfg(all(windows, not(test)))]
    crate::win32_loader::emit_log(
        simoder_core::LogLevel::Warning,
        simoder_core::LogSourceType::Loader,
        "simoder.props",
        &format!("PROP building feed unavailable: {error}"),
    );
    #[cfg(any(not(windows), test))]
    let _ = error;
}

/// Load a vanilla `PropertyFile` with its parent inheritance flattened (missing parents stop cleanly).
fn load_flattened_locked(state: &mut HostState, target: Tgi) -> Option<PropertyFile> {
    let root = load_raw_locked(state, target)?;
    Some(flatten_parent_inheritance(root, |parent| {
        let parent_target = Tgi {
            type_id: parent.type_id,
            group: parent.group,
            instance: parent.instance,
        };
        load_raw_locked(state, parent_target)
    }))
}

/// Compute the effective `PropertyFile` for `target` after ordered active patches.
fn effective_file_locked(
    snapshot: &PatchRegistrySnapshot,
    target: Tgi,
    vanilla: Option<PropertyFile>,
) -> Result<Option<PropertyFile>, String> {
    let patches = snapshot.find(target);
    if patches.is_none() && vanilla.is_none() {
        return Ok(None);
    }
    let base = vanilla.unwrap_or_default();
    match patches {
        Some(patches) => apply_patches_to_property_file(&base, patches)
            .map(Some)
            .map_err(|error| format!("PROP patch application failed on {target}: {error}")),
        None => Ok(Some(base)),
    }
}
