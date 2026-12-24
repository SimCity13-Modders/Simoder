#![forbid(unsafe_code)]

//! Integrated top-level runtime coordinator uniting `simoder-core`, `simoder-formats`,
//! `simoder-mods`, `simoder-scripting`, and `simoder-crash` inside the single `d3d9.dll` proxy.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use serde::Serialize;
use simoder_core::{DiagnosticLogPipeline, LogLevel, LogSourceType};
use simoder_crash::{BridgeCorrelationTracker, CrashHandlerCoordinator, SymbolCatalog};
use simoder_mods::{
    HostToolRegistry, KEYBINDS_TOON_FILE_NAME, KeybindDescriptor, KeybindRegistry,
    KeybindSnapshotEntry, ModManager, NativeModStatus, NativeModUiRecord, NativeModuleCallbacks,
    NativeModuleHost, NativeModuleRegistration, PatchRegistry, RESERVED_BASE_MOD_ID,
    RuntimeCapability, SD_READY_MENU, SD_READY_RUNTIME, SdHandle, SdLifecycleState, SdResult,
    StateLogLevel, UiPatchDescriptor, UiPatchEvent, UiPatchRegistry, UiViewObservation,
    load_base_mod_definition,
};
use simoder_scripting::{FaultPolicy, PropAccessPolicy, ScriptScheduler};

use crate::D3d9Error;
use crate::app_windows::{AppWindowEvent, AppWindowSpec};
use crate::bootstrap::{BootstrapCoordinator, BootstrapOutcome};
use crate::prop_host::GlobalPropHost;

/// Default maximum number of pending UI and app-window events retained per queue.
pub(crate) const MAX_PENDING_UI_EVENTS: usize = 256;
/// Environment override for the pending UI/app-window event queue bound (`1..=65536`).
pub(crate) const MAX_PENDING_UI_EVENTS_ENV: &str = "SIMODER_MAX_PENDING_UI_EVENTS";
/// Safety ceiling for the configured pending UI event queue (`65 536` events).
pub(crate) const MAX_PENDING_UI_EVENTS_CEILING: usize = 65_536;

/// Resolve the pending UI event queue bound from an explicit override string; absent or invalid
/// values use [`MAX_PENDING_UI_EVENTS`] and accepted values clamp to
/// `1..=MAX_PENDING_UI_EVENTS_CEILING`.
pub(crate) fn max_pending_ui_events_from(value: Option<&str>) -> usize {
    value
        .and_then(|raw| raw.trim().parse::<usize>().ok())
        .map_or(MAX_PENDING_UI_EVENTS, |events| {
            events.clamp(1, MAX_PENDING_UI_EVENTS_CEILING)
        })
}

/// Effective process-lifetime pending UI event queue bound (environment read once).
pub(crate) fn max_pending_ui_events() -> usize {
    static LIMIT: OnceLock<usize> = OnceLock::new();
    *LIMIT.get_or_init(|| {
        let configured = std::env::var(MAX_PENDING_UI_EVENTS_ENV).ok();
        max_pending_ui_events_from(configured.as_deref())
    })
}

/// Verified native `.dll` mod candidate tracked by [`IntegratedSimoderRuntime`] for deferred UI trust approval.
#[derive(Debug, Clone)]
pub struct NativeModCandidateState {
    /// UI-facing metadata and current approval/admission status.
    pub record: NativeModUiRecord,
    /// Absolute source `.dll` path under the mod directory.
    pub dll_path: PathBuf,
    /// Parsed PE32 virtual image size (`SizeOfImage`).
    pub mapped_image_bytes: u32,
    /// On-disk byte length of the source `.dll`.
    pub source_size_bytes: u64,
    /// Live `ABI v2` handle when [`NativeModStatus::Active`].
    pub owner: Option<SdHandle>,
    /// Persistent `native_trust.toon` path governing this candidate.
    pub trust_path: PathBuf,
}

/// UI-safe summary of a discovered script/data mod serialized to `Simoder-Base`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthoringModUiRecord {
    /// Canonical mod identifier (empty on early discovery errors).
    pub id: String,
    /// Display name.
    pub name: String,
    /// Mod version string.
    pub version: String,
    /// Mod author string.
    pub author: String,
    /// Kebab/lowercase lifecycle state name.
    pub state: String,
    /// Whether enabling is valid right now.
    pub can_enable: bool,
    /// Whether disabling is valid right now.
    pub can_disable: bool,
    /// Optional diagnostic detail.
    pub diagnostic: Option<String>,
    /// Region-declaration failure reason when this mod's region did not load.
    ///
    /// `Some(reason)` means the mod's scripts may still be active, but its region declaration
    /// failed validation/mount; the Mods list shows a `Failed` badge with this bounded reason.
    pub region_failure: Option<String>,
}

/// Maximum characters kept from one region-failure reason in the Mods UI snapshot.
pub const MAX_REGION_FAILURE_REASON_CHARS: usize = 512;

/// Bound a region-failure reason for the Mods UI (UTF-8 safe, `…` suffix).
pub fn bound_region_failure_reason(reason: &str) -> String {
    let trimmed = reason.trim();
    if trimmed.chars().count() <= MAX_REGION_FAILURE_REASON_CHARS {
        return trimmed.to_string();
    }
    let mut out: String = trimmed
        .chars()
        .take(MAX_REGION_FAILURE_REASON_CHARS - 1)
        .collect();
    out.push('…');
    out
}

/// UI-facing region-declaration failure (`ModsUiSnapshot.regionFailures`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RegionUiFailure {
    /// Mod identifier (matches `authoringMods[].id` when the mod is also a ModManager entry).
    pub mod_id: String,
    /// Region name, when the declaration parsed far enough to name one.
    pub region: Option<String>,
    /// Stable rule / reason id (`RuleId` or compact loader reason id).
    pub rule: String,
    /// Bounded one-line reason (`[rule] region 'x': message`), safe for the Mods list.
    pub reason: String,
}

/// Map loader failure records to bounded UI failure records.
pub(crate) fn region_ui_failures(
    failures: &[crate::region_engine::RegionDeclarationFailure],
) -> Vec<RegionUiFailure> {
    failures
        .iter()
        .map(|failure| RegionUiFailure {
            mod_id: failure.mod_id().to_string(),
            region: failure.region().map(str::to_string),
            rule: failure.rule().to_string(),
            reason: bound_region_failure_reason(&failure.reason()),
        })
        .collect()
}

/// Attach each failure reason to the matching authoring-mod record (first failure wins); the full
/// list stays in `ModsUiSnapshot.regionFailures` for mods without a ModManager entry.
pub(crate) fn attach_region_failures(
    mods: &mut [AuthoringModUiRecord],
    failures: &[RegionUiFailure],
) {
    for failure in failures {
        if let Some(record) = mods
            .iter_mut()
            .find(|record| record.id == failure.mod_id && record.region_failure.is_none())
        {
            record.region_failure = Some(failure.reason.clone());
        }
    }
}

/// Combined mod snapshot consumed by `Simoder-Base`'s `mods-ui` service.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModsUiSnapshot {
    /// Discovered native `.dll` mods awaiting approval, active, denied, or failed.
    pub native_mods: Vec<NativeModUiRecord>,
    /// Discovered `dev_ui` script overlays awaiting approval, active, or denied.
    pub dev_ui_mods: Vec<NativeModUiRecord>,
    /// Discovered authoring/property/script mods managed by [`ModManager`] (excluding native/`dev_ui`).
    pub authoring_mods: Vec<AuthoringModUiRecord>,
    /// True once `mods/simoder.base` passed startup validation.
    pub base_ready: bool,
    /// Region declarations that failed, were refused or were skipped, in failure
    /// order. Includes schema-4 mods without a `ModManager` entry and legacy region mods.
    pub region_failures: Vec<RegionUiFailure>,
    /// Latest failed city-load alert with the concrete reason/code/hint,
    /// `None` when the most recent `load-result` succeeded (Vanilla/retail stays quiet). The Base
    /// Mods UI shows it as a modal instead of the retail generic load-failure message.
    pub load_failure: Option<crate::region_engine::LoadFailureAlert>,
}

/// Unified runtime state uniting all Simoder subsystems inside the integrated x86 `d3d9.dll`.
pub struct IntegratedSimoderRuntime {
    bootstrap: BootstrapCoordinator,
    logs: Arc<DiagnosticLogPipeline>,
    bridge_tracker: Mutex<BridgeCorrelationTracker>,
    crash_handler: Mutex<Option<CrashHandlerCoordinator>>,
    mod_manager: Mutex<Option<ModManager>>,
    native_host: Mutex<NativeModuleHost>,
    /// Failed native admissions whose cleanup drain was still `Busy` (in-flight tool callback);
    /// retried before the next admission and during shutdown.
    pending_native_drains: Mutex<Vec<SdHandle>>,
    tool_registry: Mutex<HostToolRegistry>,
    script_scheduler: Mutex<ScriptScheduler>,
    base_ready: AtomicBool,
    ui_patches: Mutex<UiPatchRegistry>,
    ui_observation: Mutex<UiViewObservation>,
    pending_ui_events: Mutex<VecDeque<UiPatchEvent>>,
    native_candidates: Mutex<BTreeMap<String, NativeModCandidateState>>,
    dev_ui_candidates: Mutex<BTreeMap<String, NativeModCandidateState>>,
    region_mod_overrides: Mutex<BTreeMap<String, BTreeMap<String, bool>>>,
    region_mods_path: Mutex<Option<PathBuf>>,
    active_region_id: Mutex<Option<String>>,
    active_region_template: Mutex<Option<String>>,
    active_city_uid: Mutex<Option<String>>,
    declared_region_templates: Mutex<crate::region_engine::DeclaredRegionTemplates>,
    declared_region_packages: Mutex<Arc<Vec<crate::region_engine::DeclaredRegionPackage>>>,
    /// Last region-declaration pass failures shared with the Mods list snapshot.
    region_failures: Mutex<Vec<crate::region_engine::RegionDeclarationFailure>>,
    /// Loader runtime-state directory recorded by the last region-declaration pass, so a live
    /// enable/disable can re-run that pass against the same `region_slots.toon` / allocation state.
    region_state_dir: Mutex<Option<PathBuf>>,
    /// Enabled region-declaring mods (`mod id -> root directory`) as of the last declaration pass.
    /// A changed snapshot is what triggers a live re-apply; toggling ordinary mods changes nothing.
    region_declaration_mods: Mutex<BTreeMap<String, PathBuf>>,
    /// Mod owners that may hold declaration-registered profiles (`apply_region` owner ids).
    region_declaration_owners: Mutex<BTreeSet<String>>,
    /// Monotonic region-declaration pass counter; the UI refresh watches it for template changes.
    region_declaration_epoch: AtomicU64,
    keybinds: Mutex<KeybindRegistry>,
    keybinds_path: Mutex<Option<PathBuf>>,
    /// Owner-bound generic UI action requests (`mod_id -> enabled action ids`).
    ///
    /// The host stores only boolean request state; action identifiers and their meaning are
    /// Base-owned UI policy and are never interpreted by the host.
    mod_ui_actions: Mutex<BTreeMap<String, BTreeSet<String>>>,
    app_windows: Mutex<BTreeMap<String, AppWindowSpec>>,
    pending_app_window_events: Mutex<VecDeque<AppWindowEvent>>,
    /// Events evicted from the bounded pending UI/app-window queues (oldest-first policy).
    dropped_pending_events: AtomicU64,
    game_layout_overrides: Mutex<BTreeMap<String, serde_json::Value>>,
    game_root: Mutex<Option<PathBuf>>,
    mods_root: Mutex<Option<PathBuf>>,
    debug_tool_overlay: Mutex<Vec<simoder_mods::ActiveRawResource>>,
    /// Shared PROP patch registry also handed to [`ModManager`].
    patch_registry: Arc<PatchRegistry>,
    /// Shared authoritative PROP host for both QuickJS and `Simoder-Base` Luau.
    prop_host: Arc<GlobalPropHost>,
}

impl Default for IntegratedSimoderRuntime {
    fn default() -> Self {
        Self::new()
    }
}

impl IntegratedSimoderRuntime {
    /// Construct a fresh, unbooted [`IntegratedSimoderRuntime`] instance.
    pub fn new() -> Self {
        let patch_registry = Arc::new(PatchRegistry::new());
        let prop_host = Arc::new(GlobalPropHost::new(Arc::clone(&patch_registry)));
        Self {
            bootstrap: BootstrapCoordinator::new(),
            logs: Arc::new(DiagnosticLogPipeline::new()),
            bridge_tracker: Mutex::new(BridgeCorrelationTracker::new()),
            crash_handler: Mutex::new(None),
            mod_manager: Mutex::new(None),
            native_host: Mutex::new(NativeModuleHost::new()),
            pending_native_drains: Mutex::new(Vec::new()),
            tool_registry: Mutex::new(HostToolRegistry::new()),
            script_scheduler: Mutex::new(ScriptScheduler::new(FaultPolicy::Regular)),
            base_ready: AtomicBool::new(false),
            ui_patches: Mutex::new(UiPatchRegistry::new()),
            ui_observation: Mutex::new(UiViewObservation {
                phase: "cold".into(),
                active_views: Vec::new(),
                locale: "en-us".into(),
            }),
            pending_ui_events: Mutex::new(VecDeque::new()),
            native_candidates: Mutex::new(BTreeMap::new()),
            dev_ui_candidates: Mutex::new(BTreeMap::new()),
            region_mod_overrides: Mutex::new(BTreeMap::new()),
            region_mods_path: Mutex::new(None),
            active_region_id: Mutex::new(None),
            active_region_template: Mutex::new(None),
            active_city_uid: Mutex::new(None),
            declared_region_templates: Mutex::new(
                crate::region_engine::DeclaredRegionTemplates::new(),
            ),
            declared_region_packages: Mutex::new(Arc::new(Vec::new())),
            region_failures: Mutex::new(Vec::new()),
            region_state_dir: Mutex::new(None),
            region_declaration_mods: Mutex::new(BTreeMap::new()),
            region_declaration_owners: Mutex::new(BTreeSet::new()),
            region_declaration_epoch: AtomicU64::new(0),
            keybinds: Mutex::new(KeybindRegistry::new()),
            keybinds_path: Mutex::new(None),
            mod_ui_actions: Mutex::new(BTreeMap::new()),
            app_windows: Mutex::new(BTreeMap::new()),
            pending_app_window_events: Mutex::new(VecDeque::new()),
            dropped_pending_events: AtomicU64::new(0),
            game_layout_overrides: Mutex::new(BTreeMap::new()),
            game_root: Mutex::new(None),
            mods_root: Mutex::new(None),
            debug_tool_overlay: Mutex::new(Vec::new()),
            patch_registry,
            prop_host,
        }
    }

    /// Borrow the shared [`PatchRegistry`] used by both the mod manager and PROP host.
    pub fn patch_registry(&self) -> Arc<PatchRegistry> {
        Arc::clone(&self.patch_registry)
    }

    /// Borrow the shared authoritative [`GlobalPropHost`].
    pub fn prop_host(&self) -> Arc<GlobalPropHost> {
        Arc::clone(&self.prop_host)
    }

    /// Borrow the single authoritative cross-mod interface registry shared with every runtime.
    ///
    /// The registry lives inside [`ScriptScheduler`]; the Base Luau host receives the same
    /// handle at startup so Base-hosted Luau mods and standalone Luau/JS/TS mods share one
    /// interface namespace. Callers must not hold this lock while calling into a VM.
    pub fn interface_registry(&self) -> Arc<Mutex<simoder_scripting::InterfaceRegistry>> {
        self.script_scheduler.lock().interface_registry()
    }

    /// Resolve the live PROP read/write capability policy for `mod_id` (`Q2 Option A`).
    pub fn prop_access_policy_for_mod(&self, mod_id: &str) -> PropAccessPolicy {
        self.with_mod_manager_mut(|manager| {
            manager.map_or_else(PropAccessPolicy::default, |manager| PropAccessPolicy {
                can_read: manager.mod_has_capability(mod_id, RuntimeCapability::PropsRead),
                can_write: manager.mod_has_capability(mod_id, RuntimeCapability::PropsWrite),
            })
        })
    }

    /// Return `true` after `simoder.base` validation succeeded during startup.
    pub fn is_base_ready(&self) -> bool {
        self.base_ready.load(Ordering::Acquire)
    }

    /// Access the compositional [`UiPatchRegistry`] under its mutex.
    pub fn with_ui_patches_mut<R>(&self, f: impl FnOnce(&mut UiPatchRegistry) -> R) -> R {
        let mut guard = self.ui_patches.lock();
        f(&mut guard)
    }

    /// Replace active composed patches committed by `Simoder-Base`'s `ui-manager`.
    pub fn commit_composed_ui_patches(
        &self,
        revision_hint: u64,
        patches: Vec<UiPatchDescriptor>,
    ) -> Result<u64, String> {
        self.ui_patches
            .lock()
            .replace_composed_snapshot(revision_hint, patches)
            .map_err(|e| e.to_string())
    }

    /// Snapshot current UI revision and composed patch list for EAWebKit DOM synchronization.
    pub fn composed_ui_snapshot(&self) -> (u64, Vec<UiPatchDescriptor>) {
        let (rev, patches, _conflicts) = self.ui_patches.lock().all_composed();
        (rev, patches)
    }

    /// Store the latest EAWebKit view observation reported from the game UI thread.
    pub fn set_ui_observation(&self, observation: UiViewObservation) {
        *self.ui_observation.lock() = observation;
    }

    /// Read the latest cached EAWebKit view observation.
    pub fn get_ui_observation(&self) -> UiViewObservation {
        self.ui_observation.lock().clone()
    }

    /// Queue DOM interaction events emitted by the ES5 applicator for `Simoder-Base` polling.
    pub fn push_ui_events(&self, events: impl IntoIterator<Item = UiPatchEvent>) {
        let patches = self.ui_patches.lock();
        let mut queue = self.pending_ui_events.lock();
        for ev in events {
            if ev.owner_generation.is_some_and(|generation| {
                patches
                    .owner_for_patch(&ev.patch_id)
                    .map(|(_, current)| current)
                    != Some(generation)
            }) {
                continue;
            }
            if queue.len() >= max_pending_ui_events() {
                queue.pop_front();
                self.dropped_pending_events.fetch_add(1, Ordering::Relaxed);
            }
            queue.push_back(ev);
        }
    }

    /// Drain all queued UI interaction events since the last tick.
    pub fn drain_ui_events(&self) -> Vec<UiPatchEvent> {
        let mut queue = self.pending_ui_events.lock();
        queue.drain(..).collect()
    }

    /// Register a declarative `.layout` JSON tree override (used by tests and authoring hooks).
    pub fn register_game_layout(&self, key: impl Into<String>, layout: serde_json::Value) {
        self.game_layout_overrides.lock().insert(key.into(), layout);
    }

    /// Return the raw declarative `.layout` JSON root for `reference` from overrides or `SimCityData`.
    ///
    /// The host performs no module inlining or `#controlID` selection; Base UI composes raw
    /// resources delivered in sync packets.
    pub fn resolve_game_layout(&self, reference: &str) -> Option<serde_json::Value> {
        if let Some(found) = self.game_layout_overrides.lock().get(reference).cloned() {
            return Some(found);
        }
        let base = reference.split('#').next().unwrap_or(reference);
        let tree = crate::app_windows::game_assets::shared_game_assets()?
            .load_layout(base)
            .ok()?;
        Some(tree)
    }

    /// List available declarative `.layout` summaries from `SimCityData` and registered overrides.
    pub fn list_game_layouts(&self) -> Vec<crate::app_windows::game_assets::GameLayoutSummary> {
        let mut out: Vec<_> = crate::app_windows::game_assets::shared_game_assets()
            .map(|p| p.list_layouts().to_vec())
            .unwrap_or_default();
        for (key, val) in self.game_layout_overrides.lock().iter() {
            let comment = val
                .get("comment")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .to_string();
            out.push(crate::app_windows::game_assets::GameLayoutSummary {
                instance: key.clone(),
                comment,
                size_bytes: 0,
            });
        }
        out
    }

    /// Create or update a standalone non-modal [`AppWindowSpec`] owned by a mod.
    pub fn upsert_app_window(&self, spec: AppWindowSpec) -> Result<u64, String> {
        let mut guard = self.app_windows.lock();
        if let Some(existing) = guard.get(&spec.window_id)
            && existing.owner_mod_id != spec.owner_mod_id
        {
            return Err(format!(
                "AppWindow ID collision '{}': owned by '{}'",
                spec.window_id, existing.owner_mod_id
            ));
        }
        let rev = spec.revision;
        guard.insert(spec.window_id.clone(), spec);
        Ok(rev)
    }

    /// Close a single standalone [`AppWindowSpec`] owned by `owner_mod_id`.
    pub fn close_app_window(&self, owner_mod_id: &str, window_id: &str) -> bool {
        let mut guard = self.app_windows.lock();
        if guard
            .get(window_id)
            .is_some_and(|w| w.owner_mod_id == owner_mod_id)
        {
            guard.remove(window_id);
            true
        } else {
            false
        }
    }

    /// Close all standalone [`AppWindowSpec`]s owned by `owner_mod_id`.
    pub fn close_mod_app_windows(&self, owner_mod_id: &str) -> usize {
        let mut guard = self.app_windows.lock();
        let before = guard.len();
        guard.retain(|_, w| w.owner_mod_id != owner_mod_id);
        before - guard.len()
    }

    /// Snapshot all currently desired standalone [`AppWindowSpec`]s.
    pub fn app_windows_snapshot(&self) -> Vec<AppWindowSpec> {
        self.app_windows.lock().values().cloned().collect()
    }

    /// Atomically replace one mod's desired windows while keeping reused window IDs.
    pub fn replace_mod_app_windows(
        &self,
        owner: &str,
        generation: u64,
        specs: Vec<AppWindowSpec>,
    ) -> Result<(), String> {
        self.replace_mod_authoring_effects(owner, generation, specs, None, None)
    }

    /// Publish the composed UI, bindings, windows and game flags of one Luau generation together.
    pub(crate) fn replace_mod_authoring_effects(
        &self,
        owner: &str,
        generation: u64,
        specs: Vec<AppWindowSpec>,
        effects: Option<(Vec<KeybindDescriptor>, BTreeMap<String, bool>)>,
        ui_patches: Option<(u64, Vec<UiPatchDescriptor>)>,
    ) -> Result<(), String> {
        if generation == 0 {
            return Err("invalid generation in reload".into());
        }
        let prefix = format!("{owner}.");
        let mut next = BTreeMap::new();
        for spec in specs {
            if spec.owner_mod_id != owner
                || spec.owner_generation != generation
                || !spec.window_id.starts_with(&prefix)
                || spec.window_id.len() == prefix.len()
            {
                return Err("invalid window owner or generation in reload".into());
            }
            if next.insert(spec.window_id.clone(), spec).is_some() {
                return Err("duplicate window ID in reload".into());
            }
        }
        let mut keybinds = self.keybinds.lock();
        let prepared = effects
            .map(|(descriptors, ui_actions)| {
                keybinds
                    .prepare_mod_replacement(owner, descriptors)
                    .map(|registry| (registry, ui_actions))
            })
            .transpose()?;
        let mut mod_ui_actions = self.mod_ui_actions.lock();
        let mut windows = self.app_windows.lock();
        if next.keys().any(|id| {
            windows
                .get(id)
                .is_some_and(|spec| spec.owner_mod_id != owner)
        }) {
            return Err("window ID collision in reload".into());
        }
        let mut events = self.pending_app_window_events.lock();
        let mut registry = self.ui_patches.lock();
        let mut ui_events = self.pending_ui_events.lock();
        if let Some((revision, patches)) = ui_patches {
            if patches
                .iter()
                .any(|patch| patch.owner_mod_id == owner && patch.owner_generation != generation)
            {
                return Err("invalid UI patch generation in reload".into());
            }
            registry
                .replace_composed_snapshot(revision, patches)
                .map_err(|error| error.to_string())?;
            ui_events.retain(|event| {
                registry
                    .owner_for_patch(&event.patch_id)
                    .is_some_and(|(active_owner, _)| active_owner != owner)
            });
        }
        events.retain(|event| {
            !windows
                .get(&event.window_id)
                .is_some_and(|spec| spec.owner_mod_id == owner)
        });
        windows.retain(|_, spec| spec.owner_mod_id != owner);
        windows.extend(next);
        if let Some((registry, ui_actions)) = prepared {
            *keybinds = registry;
            let requested: BTreeSet<String> = ui_actions
                .into_iter()
                .filter_map(|(action_id, enabled)| enabled.then_some(action_id))
                .collect();
            if requested.is_empty() {
                mod_ui_actions.remove(owner);
            } else {
                mod_ui_actions.insert(owner.to_owned(), requested);
            }
        }
        Ok(())
    }

    /// Enqueue an interaction or lifecycle event from an external [`AppWindowSpec`].
    pub fn push_app_window_events(&self, events: impl IntoIterator<Item = AppWindowEvent>) {
        let windows = self.app_windows.lock();
        let mut queue = self.pending_app_window_events.lock();
        for ev in events {
            if ev.owner_generation.is_some_and(|generation| {
                windows
                    .get(&ev.window_id)
                    .map(|window| window.owner_generation)
                    != Some(generation)
            }) {
                continue;
            }
            if queue.len() >= max_pending_ui_events() {
                queue.pop_front();
                self.dropped_pending_events.fetch_add(1, Ordering::Relaxed);
            }
            queue.push_back(ev);
        }
    }

    /// Drain all queued external [`AppWindowEvent`]s.
    pub fn drain_app_window_events(&self) -> Vec<AppWindowEvent> {
        self.pending_app_window_events.lock().drain(..).collect()
    }

    /// Count pending UI/app-window events evicted oldest-first because a queue was full.
    pub fn dropped_pending_event_count(&self) -> u64 {
        self.dropped_pending_events.load(Ordering::Relaxed)
    }

    /// Register or replace a discovered native `.dll` candidate for `Mods` UI inspection/approval.
    pub fn register_native_candidate(&self, candidate: NativeModCandidateState) {
        let key = candidate.record.mod_id.clone();
        self.native_candidates.lock().insert(key, candidate);
    }

    /// Fetch a cloned [`NativeModCandidateState`] by `mod_id`.
    pub fn get_native_candidate(&self, mod_id: &str) -> Option<NativeModCandidateState> {
        self.native_candidates.lock().get(mod_id).cloned()
    }

    /// Update trust/admission status, optional live `SdHandle`, and optional diagnostic for `mod_id`.
    pub fn update_native_candidate_status(
        &self,
        mod_id: &str,
        status: NativeModStatus,
        sha256: Option<String>,
        owner: Option<SdHandle>,
        diagnostic: Option<String>,
    ) -> bool {
        let mut guard = self.native_candidates.lock();
        let Some(entry) = guard.get_mut(mod_id) else {
            return false;
        };
        entry.record.status = status;
        if let Some(hash) = sha256 {
            entry.record.sha256 = hash;
        }
        entry.owner = owner;
        entry.record.diagnostic = diagnostic;
        true
    }

    /// Reconcile the runtime's `[native]` candidate list with a fresh Mods UI Refresh scan.
    ///
    /// Already-[`NativeModStatus::Active`] candidates are preserved completely untouched (live
    /// `owner`, `status`, `sha256`, and record stay intact; Refresh never unloads, reloads, or
    /// overwrites an active module). Every scanned candidate whose `mod_id` is not currently
    /// active is upserted so newly added, previously skipped, or fixed `[native]` mods appear in
    /// the Mods UI as `PendingApproval`, `Denied`, or `Failed`; existing non-active candidates
    /// whose `mod_id` is absent from `scanned` are removed.
    pub fn reconcile_refreshed_native_candidates(&self, scanned: Vec<NativeModCandidateState>) {
        let mut guard = self.native_candidates.lock();
        let scanned_ids: BTreeSet<String> = scanned
            .iter()
            .map(|candidate| candidate.record.mod_id.clone())
            .collect();
        guard.retain(|mod_id, existing| {
            existing.record.status == NativeModStatus::Active || scanned_ids.contains(mod_id)
        });
        for candidate in scanned {
            let mod_id = candidate.record.mod_id.clone();
            if guard
                .get(&mod_id)
                .is_some_and(|existing| existing.record.status == NativeModStatus::Active)
            {
                continue;
            }
            guard.insert(mod_id, candidate);
        }
    }

    /// Return all registered native `.dll` candidate summaries sorted by `mod_id`.
    pub fn list_native_mods(&self) -> Vec<NativeModUiRecord> {
        self.native_candidates
            .lock()
            .values()
            .map(|c| c.record.clone())
            .collect()
    }

    /// Register or replace a discovered `dev_ui` script overlay candidate for `Mods` UI consent.
    pub fn register_dev_ui_candidate(&self, candidate: NativeModCandidateState) {
        let key = candidate.record.mod_id.clone();
        self.dev_ui_candidates.lock().insert(key, candidate);
    }

    /// Fetch a cloned `dev_ui` candidate state by `mod_id`.
    pub fn get_dev_ui_candidate(&self, mod_id: &str) -> Option<NativeModCandidateState> {
        self.dev_ui_candidates.lock().get(mod_id).cloned()
    }

    /// Update trust/admission status and optional diagnostic for a `dev_ui` candidate `mod_id`.
    pub fn update_dev_ui_candidate_status(
        &self,
        mod_id: &str,
        status: NativeModStatus,
        sha256: Option<String>,
        diagnostic: Option<String>,
    ) -> bool {
        let mut guard = self.dev_ui_candidates.lock();
        let Some(entry) = guard.get_mut(mod_id) else {
            return false;
        };
        entry.record.status = status;
        if let Some(hash) = sha256 {
            entry.record.sha256 = hash;
        }
        entry.record.diagnostic = diagnostic;
        true
    }

    /// Return all registered `dev_ui` candidate summaries sorted by `mod_id`.
    pub fn list_dev_ui_mods(&self) -> Vec<NativeModUiRecord> {
        self.dev_ui_candidates
            .lock()
            .values()
            .map(|c| c.record.clone())
            .collect()
    }

    /// Build a combined [`ModsUiSnapshot`] keeping `native_mods`, `dev_ui_mods`, and `authoring_mods`
    /// cleanly separated without duplicate entries in `Installed Mods`.
    pub fn mods_ui_snapshot(&self) -> ModsUiSnapshot {
        let native_mods = self.list_native_mods();
        let dev_ui_mods = self.list_dev_ui_mods();
        let excluded_ids: std::collections::BTreeSet<&str> = native_mods
            .iter()
            .chain(dev_ui_mods.iter())
            .map(|m| m.mod_id.as_str())
            .collect();
        let mut authoring_mods: Vec<AuthoringModUiRecord> = self
            .mod_manager
            .lock()
            .as_ref()
            .map(|mgr| {
                mgr.snapshot()
                    .into_iter()
                    .filter(|entry| !excluded_ids.contains(entry.id.as_str()))
                    .map(|entry| AuthoringModUiRecord {
                        id: entry.id,
                        name: entry.name,
                        version: entry.version,
                        author: entry.author,
                        state: entry.state.as_str().to_string(),
                        can_enable: entry.can_enable,
                        can_disable: entry.can_disable,
                        diagnostic: entry.diagnostic,
                        region_failure: None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        let region_failures = region_ui_failures(&self.region_failures.lock());
        attach_region_failures(&mut authoring_mods, &region_failures);
        ModsUiSnapshot {
            native_mods,
            dev_ui_mods,
            authoring_mods,
            base_ready: self.is_base_ready(),
            region_failures,
            load_failure: crate::region_engine::latest_load_failure(),
        }
    }

    /// Serialize the loader's current mod/runtime snapshot without mutating runtime state.
    ///
    /// Returns `None` until the `ModManager` exists. The result keeps the established
    /// `ModsUiSnapshot` fields and adds the script generation/reload status arrays and
    /// `activeRegionId`. It contains no raw configuration, trust or log file text, so it is
    /// safe to serve through the bounded read-only observation API.
    pub fn mods_runtime_snapshot_json(&self) -> Option<serde_json::Value> {
        if !self.with_mod_manager_mut(|manager| manager.is_some()) {
            return None;
        }
        let mods = self.mods_ui_snapshot();
        let scripts: Vec<_> = self.with_script_scheduler_mut(|scheduler| {
            mods.authoring_mods
                .iter()
                .filter_map(|item| {
                    scheduler.status_snapshot(&item.id).map(|status| {
                        serde_json::json!({
                            "modId": item.id,
                            "generation": status.identity.generation.get(),
                            "language": format!("{:?}", status.language),
                            "state": format!("{:?}", status.state),
                        })
                    })
                })
                .collect()
        });
        let mut snapshot = serde_json::to_value(mods).ok()?;
        snapshot["scriptStatuses"] = serde_json::json!(scripts);
        #[cfg(all(windows, not(test)))]
        {
            snapshot["scriptReloadStatuses"] =
                serde_json::json!(crate::win32_ui_sync::script_reload_statuses());
        }
        #[cfg(not(all(windows, not(test))))]
        {
            snapshot["scriptReloadStatuses"] = serde_json::json!([]);
        }
        snapshot["activeRegionId"] = serde_json::json!(self.active_region());
        Some(snapshot)
    }

    /// Read per-region mod enablement overrides (`mod_id -> enabled`) for `region_id`.
    pub fn get_region_mods(&self, region_id: &str) -> BTreeMap<String, bool> {
        self.region_mod_overrides
            .lock()
            .get(region_id)
            .cloned()
            .unwrap_or_default()
    }

    /// Set and persist a per-region mod enablement override (`region_id`, `mod_id`, `enabled`).
    pub fn set_region_mod_enabled(
        &self,
        region_id: &str,
        mod_id: &str,
        enabled: bool,
    ) -> Result<(), String> {
        let reg = region_id.trim();
        let mid = mod_id.trim();
        if reg.is_empty()
            || reg.contains(',')
            || reg.contains('\n')
            || mid.is_empty()
            || mid.contains(',')
            || mid.contains('\n')
        {
            return Err("Invalid region_id or mod_id for region mod context".into());
        }
        let mut guard = self.region_mod_overrides.lock();
        guard
            .entry(reg.to_string())
            .or_default()
            .insert(mid.to_string(), enabled);
        if let Some(path) = self.region_mods_path.lock().as_ref() {
            let mut lines = Vec::new();
            for (r, mods) in guard.iter() {
                for (m, &en) in mods {
                    lines.push(format!("{r},{m},{en}"));
                }
            }
            let body = if lines.is_empty() {
                String::new()
            } else {
                format!("{}\n", lines.join("\n"))
            };
            simoder_formats::write_atomic(path, body.as_bytes())
                .map_err(|e| format!("Failed saving region_mods.toon: {e}"))?;
        }
        Ok(())
    }

    /// Set the currently active **UI-reported** region context (or `None` when absent/blank).
    ///
    /// Fed from the Base UI sync reply in `win32_ui_sync.rs`; it is not the native `city_readiness_v1`
    /// identity. The Base UI drops its region context outside the main menu, so `None` is normal
    /// for a loaded city and must not be treated as a load-state signal.
    pub fn set_active_region(&self, region_id: Option<String>) {
        *self.active_region_id.lock() = region_id.and_then(|s| {
            let trimmed = s.trim().to_string();
            (!trimmed.is_empty()).then_some(trimmed)
        });
    }

    /// Return the currently UI-reported region ID, if any.
    ///
    /// May be `None` even while a city is loaded (Base UI region context is main-menu oriented);
    /// see [`Self::set_active_region`] and `engine_observations::observed_city_identity` for the
    /// separate native identity.
    pub fn active_region(&self) -> Option<String> {
        self.active_region_id.lock().clone()
    }

    /// Record the active region **template name** reported by the UI host.
    ///
    /// The template name is the key the loader resolves a city `environment` with
    /// (`simoder_formats::region_environment`); the region id identifies the player's region save and
    /// matches nothing in `SimCityDataEP1.package`.
    pub fn set_active_region_template(&self, template: Option<String>) {
        *self.active_region_template.lock() = template.and_then(|name| {
            let trimmed = name.trim().to_string();
            (!trimmed.is_empty()).then_some(trimmed)
        });
    }

    /// Return the active region template name, if the UI host reported one.
    pub fn active_region_template(&self) -> Option<String> {
        self.active_region_template.lock().clone()
    }

    /// Replace the declared region-template table with the one this startup pass resolved.
    ///
    /// The table is the fresh-city fallback for a city environment: it maps the template display
    /// name the UI reports to the registered environment the declaring mod's package bakes.
    pub fn set_declared_region_templates(
        &self,
        templates: crate::region_engine::DeclaredRegionTemplates,
    ) {
        *self.declared_region_templates.lock() = templates;
    }

    /// Replace the validated declared region-package list to mount into `IResourceManager`.
    ///
    /// The snapshot is published as one shared `Arc<Vec<…>>`; each in-memory package buffer is
    /// itself an `Arc<[u8]>`, so replacing the list never copies package bytes.
    pub fn set_declared_region_packages(
        &self,
        packages: Vec<crate::region_engine::DeclaredRegionPackage>,
    ) {
        *self.declared_region_packages.lock() = Arc::new(packages);
    }

    /// Borrow the current declared region-package snapshot for the per-tick resource sync.
    ///
    /// Returns a shared `Arc<Vec<…>>`; calling this each UI tick is O(1) and never copies package
    /// bytes or the package list.
    pub fn declared_region_packages(
        &self,
    ) -> Arc<Vec<crate::region_engine::DeclaredRegionPackage>> {
        Arc::clone(&self.declared_region_packages.lock())
    }

    /// Resolve the environment a declared region template bakes for `template`/`site`.
    ///
    /// `site` is the city slot (`uid`) the save directory uses; passing `None` resolves a template
    /// only when it declares one single city environment, which is the region-view case that runs
    /// before the city is picked. An unknown template (every retail region) answers
    /// [`crate::region_engine::DeclaredEnvironment::UnknownTemplate`], so vanilla regions never
    /// select a custom profile.
    pub fn resolve_declared_city_environment(
        &self,
        template: &str,
        site: Option<u32>,
    ) -> crate::region_engine::DeclaredEnvironment {
        self.declared_region_templates
            .lock()
            .resolve(template, site)
    }

    /// Record the city slot (`uid`) of the city the player is entering, as reported by the UI host.
    ///
    /// The slot is the `uid` of the selected box in `GetRegionDetails/<regionId>`, and it names the
    /// `<regionId>/<cityUid>/` save directory the loader adopts an environment from
    /// `None` clears the identity so a caller falls back to the
    /// region-wide scan instead of guessing a city slot.
    pub fn set_active_city_uid(&self, city_uid: Option<String>) {
        let cleaned = city_uid.and_then(|uid| {
            let trimmed = uid.trim().to_string();
            (!trimmed.is_empty()).then_some(trimmed)
        });
        let has_city = cleaned.is_some();
        *self.active_city_uid.lock() = cleaned;
        #[cfg(windows)]
        crate::native_host_ext::set_city_ready(has_city);
    }

    /// Return the active city slot (`uid`), if the UI host reported one.
    pub fn active_city_uid(&self) -> Option<String> {
        self.active_city_uid.lock().clone()
    }

    /// Return a UI snapshot of all registered keybinds and any active conflicts.
    pub fn list_keybinds(&self) -> Vec<KeybindSnapshotEntry> {
        self.keybinds.lock().snapshot()
    }

    /// Register or update a mod keybind descriptor.
    pub fn register_keybind(&self, desc: KeybindDescriptor) -> Result<String, String> {
        self.keybinds.lock().register(desc)
    }

    /// Remove all keybind descriptors owned by `mod_id`.
    pub fn revoke_mod_keybinds(&self, mod_id: &str) -> usize {
        self.keybinds.lock().revoke_mod(mod_id)
    }

    /// Remove only one owner's Dev UI descriptors, preserving its script bindings.
    #[cfg(all(windows, not(test)))]
    #[allow(dead_code)]
    pub(crate) fn revoke_dev_ui_keybinds(&self, mod_id: &str) -> usize {
        self.keybinds.lock().revoke_dev_ui(mod_id)
    }

    /// Rebind `id` to `chord_opt` and persist `keybinds.toon` when configured.
    pub fn rebind_keybind(
        &self,
        id: &str,
        chord_opt: Option<&str>,
    ) -> Result<Option<String>, String> {
        let mut reg = self.keybinds.lock();
        let res = reg.rebind(id, chord_opt)?;
        if let Some(path) = self.keybinds_path.lock().as_ref() {
            reg.save_overrides(path)?;
        }
        Ok(res)
    }

    /// Reset `id` to its default chord and persist `keybinds.toon` when configured.
    pub fn reset_keybind(&self, id: &str) -> Result<(), String> {
        let mut reg = self.keybinds.lock();
        reg.reset(id)?;
        if let Some(path) = self.keybinds_path.lock().as_ref() {
            reg.save_overrides(path)?;
        }
        Ok(())
    }

    /// Return the current keybind registry revision counter.
    pub fn keybinds_revision(&self) -> u64 {
        self.keybinds.lock().revision()
    }

    /// Return `short_action_id -> canonical_chord` for all active keybinds owned by `mod_id`.
    pub fn mod_keybinds_map(&self, mod_id: &str) -> BTreeMap<String, String> {
        self.keybinds.lock().effective_map_for_mod(mod_id)
    }

    /// Access the [`KeybindRegistry`] under its lock.
    pub fn with_keybinds_mut<R>(&self, f: impl FnOnce(&mut KeybindRegistry) -> R) -> R {
        let mut guard = self.keybinds.lock();
        f(&mut guard)
    }

    /// Compute effective enablement for `mod_id` in `region_id` (`region_override.unwrap_or(global_enabled)`).
    pub fn effective_mod_enabled(&self, region_id: Option<&str>, mod_id: &str) -> bool {
        if let Some(reg) = region_id
            && let Some(overridden) = self
                .region_mod_overrides
                .lock()
                .get(reg)
                .and_then(|m| m.get(mod_id))
                .copied()
        {
            return overridden;
        }
        self.mod_manager
            .lock()
            .as_ref()
            .is_some_and(|mgr| mgr.enabled_order().iter().any(|id| id == mod_id))
    }

    /// Resolve effective in-memory Schema 3 raw resources for `region_id` (falling back to global state).
    /// Collect active raw DBPF resources for the current region context.
    pub fn effective_active_raw_resources(
        &self,
        region_id: Option<&str>,
    ) -> Vec<simoder_mods::ActiveRawResource> {
        let overrides = region_id
            .map(|reg| self.get_region_mods(reg))
            .unwrap_or_default();
        let mut resources = self
            .mod_manager
            .lock()
            .as_ref()
            .map_or_else(Vec::new, |mgr| mgr.effective_raw_resources(&overrides));
        resources.extend(self.debug_tool_overlay.lock().iter().cloned());
        resources
    }

    /// Record the validated game installation root during one-shot bootstrap.
    pub fn set_game_root(&self, root: Option<PathBuf>) {
        let host = root.as_ref().map(|r| {
            simoder_scripting::DiskModSettingsHost::new(r.join(crate::SIMODER_DATA_DIR_NAME))
                as Arc<dyn simoder_scripting::ModSettingsHost>
        });
        self.script_scheduler.lock().set_mod_settings_host(host);
        self.prop_host.set_game_root(root.clone());
        *self.game_root.lock() = root;
    }

    /// Return the validated game installation root recorded at bootstrap.
    pub fn game_root(&self) -> Option<PathBuf> {
        self.game_root.lock().clone()
    }

    /// Return the mods directory recorded at bootstrap, used by the host-owned update service.
    pub fn mods_root(&self) -> Option<PathBuf> {
        self.mods_root.lock().clone()
    }

    /// Replace the session-scoped retail debug-tool overlay resources (`simoder.devtools.debug_tools`).
    pub fn set_debug_tool_overlay(&self, resources: Vec<simoder_mods::ActiveRawResource>) {
        *self.debug_tool_overlay.lock() = resources;
    }

    /// Return the current session-scoped debug-tool overlay resources.
    pub fn debug_tool_overlay(&self) -> Vec<simoder_mods::ActiveRawResource> {
        self.debug_tool_overlay.lock().clone()
    }

    /// Request or withdraw one generic UI action (`action_id`) for `mod_id`.
    ///
    /// The host validates only the action identifier shape and stores owner-bound boolean state;
    /// Simoder-Base owns the set of action identifiers and performs the requested presentation.
    /// Passing `enabled = false` removes the request.
    pub fn set_mod_ui_action(&self, mod_id: &str, action_id: &str, enabled: bool) {
        let mut guard = self.mod_ui_actions.lock();
        if enabled {
            guard
                .entry(mod_id.to_owned())
                .or_default()
                .insert(action_id.to_owned());
        } else if let Some(actions) = guard.get_mut(mod_id) {
            actions.remove(action_id);
            if actions.is_empty() {
                guard.remove(mod_id);
            }
        }
    }

    /// Clear every UI action request owned by `mod_id` (disable, reload rollback or revoke).
    pub fn revoke_mod_ui_actions(&self, mod_id: &str) {
        self.mod_ui_actions.lock().remove(mod_id);
    }

    /// Return the aggregated enabled UI actions of every active mod (`action_id -> true`).
    ///
    /// The result is a deterministic snapshot consumed by the Base UI sync payload; an action is
    /// enabled while at least one active mod requests it.
    pub fn ui_actions(&self) -> BTreeMap<String, bool> {
        let guard = self.mod_ui_actions.lock();
        let mut actions = BTreeSet::new();
        for requested in guard.values() {
            actions.extend(requested.iter().cloned());
        }
        actions
            .into_iter()
            .map(|action_id| (action_id, true))
            .collect()
    }

    /// Collect `(mod_id, entry_path)` for enabled third-party Luau authoring mods.
    pub fn enabled_luau_authoring_mods(&self, region_id: Option<&str>) -> Vec<(String, PathBuf)> {
        let overrides = region_id
            .map(|reg| self.get_region_mods(reg))
            .unwrap_or_default();
        self.mod_manager
            .lock()
            .as_ref()
            .map_or_else(Vec::new, |mgr| {
                mgr.effective_luau_scripts(&overrides)
                    .into_iter()
                    .filter(|(id, _)| id != RESERVED_BASE_MOD_ID)
                    .collect()
            })
    }

    /// Borrow the one-shot [`BootstrapCoordinator`].
    pub const fn bootstrap(&self) -> &BootstrapCoordinator {
        &self.bootstrap
    }

    /// Borrow the shared central [`DiagnosticLogPipeline`].
    pub fn logs(&self) -> &Arc<DiagnosticLogPipeline> {
        &self.logs
    }

    /// Access the Backend <-> Frontend [`BridgeCorrelationTracker`] under its lock.
    pub fn with_bridge_tracker_mut<R>(
        &self,
        f: impl FnOnce(&mut BridgeCorrelationTracker) -> R,
    ) -> R {
        let mut guard = self.bridge_tracker.lock();
        f(&mut guard)
    }

    /// Access the [`NativeModuleHost`] (`ABI v2`) under its lock.
    pub fn with_native_host_mut<R>(&self, f: impl FnOnce(&mut NativeModuleHost) -> R) -> R {
        let mut guard = self.native_host.lock();
        f(&mut guard)
    }

    /// Check native admission without waiting on shutdown that may be draining this request.
    #[cfg(all(windows, not(test)))]
    pub(crate) fn native_owner_active_now(&self, owner: SdHandle) -> bool {
        self.native_host.try_lock().is_some_and(|host| {
            host.generation_state(owner) == Some(simoder_mods::NativeModuleScopeState::Active)
        })
    }

    /// Access the decoupled [`HostToolRegistry`] under its lock.
    pub fn with_tool_registry_mut<R>(&self, f: impl FnOnce(&mut HostToolRegistry) -> R) -> R {
        let mut guard = self.tool_registry.lock();
        f(&mut guard)
    }

    /// Access the [`ScriptScheduler`] (`Luau` + `QuickJS`) under its lock.
    pub fn with_script_scheduler_mut<R>(&self, f: impl FnOnce(&mut ScriptScheduler) -> R) -> R {
        let mut guard = self.script_scheduler.lock();
        f(&mut guard)
    }

    /// Access the [`ModManager`] if the runtime booted for `SimCity.exe`.
    pub fn with_mod_manager_mut<R>(&self, f: impl FnOnce(Option<&mut ModManager>) -> R) -> R {
        let mut guard = self.mod_manager.lock();
        f(guard.as_mut())
    }

    /// Access the [`CrashHandlerCoordinator`] if the runtime booted for `SimCity.exe`.
    pub fn with_crash_handler_mut<R>(
        &self,
        f: impl FnOnce(Option<&mut CrashHandlerCoordinator>) -> R,
    ) -> R {
        let mut guard = self.crash_handler.lock();
        f(guard.as_mut())
    }

    /// Execute the one-shot bootstrap sequence and initialize all runtime subsystems when running inside `SimCity.exe`.
    pub fn boot(
        &self,
        proxy_dll_path: &Path,
        executable_path: &Path,
        system_dir: &Path,
        timestamp_ms: u64,
    ) -> Result<BootstrapOutcome, D3d9Error> {
        let outcome =
            self.bootstrap
                .try_begin_bootstrap(proxy_dll_path, executable_path, system_dir)?;

        if let BootstrapOutcome::Initialized {
            ref paths,
            ref config,
            ..
        } = outcome
        {
            let _ = self.logs.push(
                timestamp_ms,
                LogSourceType::Loader,
                "simoder-d3d9",
                LogLevel::Info,
                1,
                &format!(
                    "Simoder runtime initialized (mods_dir='{}', enabled={}, dev_mode={})",
                    config.mods_dir, config.enabled, config.dev_mode
                ),
            );

            for key in &config.unknown_config_keys {
                let _ = self.logs.push(
                    timestamp_ms,
                    LogSourceType::Loader,
                    "simoder-d3d9",
                    LogLevel::Warning,
                    1,
                    &format!(
                        "Unknown 'config.toon' key '{key}' ignored; accepted keys are documented in docs/logging.md"
                    ),
                );
            }

            let crashes_dir = paths.data_root.join("crashes");
            let fallback_crashes_dir = paths.data_root.join("crashes-fallback");
            let logs_dir = paths.data_root.join("logs");
            *self.crash_handler.lock() = Some(CrashHandlerCoordinator::new(
                &crashes_dir,
                &fallback_crashes_dir,
                &logs_dir,
                SymbolCatalog::default(),
            ));

            let mods_root = paths.game_root.join(&config.mods_dir);
            self.set_game_root(Some(paths.game_root.clone()));
            let state_path = paths.data_root.join("state.toon");
            let region_mods_path = paths.data_root.join("region_mods.toon");
            if let Ok(raw) = fs::read_to_string(&region_mods_path) {
                let mut loaded: BTreeMap<String, BTreeMap<String, bool>> = BTreeMap::new();
                for line in raw.lines() {
                    let parts: Vec<&str> = line.trim().splitn(3, ',').collect();
                    if parts.len() == 3
                        && !parts[0].is_empty()
                        && !parts[1].is_empty()
                        && let Ok(en) = parts[2].parse::<bool>()
                    {
                        loaded
                            .entry(parts[0].to_string())
                            .or_default()
                            .insert(parts[1].to_string(), en);
                    }
                }
                *self.region_mod_overrides.lock() = loaded;
            }
            *self.region_mods_path.lock() = Some(region_mods_path);
            let keybinds_path = paths.data_root.join(KEYBINDS_TOON_FILE_NAME);
            if let Err(err) = self.keybinds.lock().load_overrides(&keybinds_path) {
                let _ = self.logs.push(
                    timestamp_ms,
                    LogSourceType::Loader,
                    "simoder-d3d9",
                    LogLevel::Warning,
                    1,
                    &format!("Failed loading keybinds.toon: {err}"),
                );
            }
            *self.keybinds_path.lock() = Some(keybinds_path);
            let patch_registry = Arc::clone(&self.patch_registry);
            let state_logs = Arc::clone(&self.logs);
            let state_log = Box::new(move |level: StateLogLevel, message: &str| {
                let now_ms = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
                let level = match level {
                    StateLogLevel::Info => LogLevel::Info,
                    StateLogLevel::Warning => LogLevel::Warning,
                };
                let _ = state_logs.push(
                    now_ms,
                    LogSourceType::Loader,
                    "simoder-mods",
                    level,
                    1,
                    message,
                );
            });
            *self.mod_manager.lock() = Some(
                ModManager::new(&mods_root, &state_path, patch_registry).with_state_log(state_log),
            );

            self.native_host.lock().set_runtime_readiness(
                false,
                SdLifecycleState::Starting,
                SD_READY_RUNTIME,
            );
            #[cfg(windows)]
            crate::native_host_ext::sync_lifecycle_state(
                SdLifecycleState::Starting,
                SD_READY_RUNTIME,
            );
        }

        Ok(outcome)
    }

    /// Load and apply every enabled mod's region declaration against the process-wide registry.
    ///
    /// `runtime_state_dir` is the loader's runtime state directory, which receives
    /// `region_slots.toon`. Every outcome is logged through [`Self::logs`]; the ordering rules, the
    /// reserved retail slot range, and the corrupt-sidecar policy belong to
    /// [`crate::region_engine::load_and_apply_region_declarations`].
    ///
    /// This runs at loader startup and again from
    /// [`Self::refresh_region_declarations_after_mod_change`] whenever the enabled region-declaring
    /// mod set changes. The pass records the state directory, the enabled region-mod snapshot, the
    /// owners it applied, and bumps [`Self::region_declaration_epoch`].
    pub fn apply_region_declarations(
        &self,
        runtime_state_dir: &Path,
        timestamp_ms: u64,
    ) -> crate::region_engine::RegionDeclarationReport {
        *self.region_state_dir.lock() = Some(runtime_state_dir.to_path_buf());
        let enrolled: Vec<(String, PathBuf)> = self
            .mod_manager
            .lock()
            .as_ref()
            .map(ModManager::enabled_mod_directories)
            .unwrap_or_default();
        *self.region_declaration_mods.lock() = Self::region_declaring_mods(&enrolled);
        let mods: Vec<crate::region_engine::EnrolledModDirectory> = enrolled
            .into_iter()
            .map(|(mod_id, directory)| {
                crate::region_engine::EnrolledModDirectory::new(mod_id, directory)
            })
            .collect();
        let report = crate::region_engine::load_and_apply_region_declarations(
            &mods,
            runtime_state_dir,
            crate::region_engine::global_region_registry(),
            &self.logs,
            timestamp_ms,
        );
        self.set_declared_region_templates(report.declared_templates().clone());
        self.set_declared_region_packages(report.declared_packages().to_vec());
        self.record_region_declaration_failures(report.failures());
        *self.region_declaration_owners.lock() = report
            .applied()
            .iter()
            .map(|applied| applied.mod_id.clone())
            .collect();
        self.region_declaration_epoch.fetch_add(1, Ordering::AcqRel);
        report
    }

    /// Return the enabled mods that declare a region (`region.toon` or schema-4 `mod.toml`).
    ///
    /// The region-loader input is the enabled set, not the per-region override map: a declaration
    /// defines which regions exist, so it is global to the session. Reuses the hot-reload guard's
    /// pure detector as the single owner of "does this mod root declare a region".
    fn region_declaring_mods(enrolled: &[(String, PathBuf)]) -> BTreeMap<String, PathBuf> {
        enrolled
            .iter()
            .filter(|(_, directory)| {
                !crate::base_bridge::region_reload_decision(directory).is_allowed()
            })
            .map(|(mod_id, directory)| (mod_id.clone(), directory.clone()))
            .collect()
    }

    /// Return the current enabled region-declaring mod directories (`mod id -> root`).
    fn enabled_region_declaring_mods(&self) -> BTreeMap<String, PathBuf> {
        let enrolled = self
            .mod_manager
            .lock()
            .as_ref()
            .map(ModManager::enabled_mod_directories)
            .unwrap_or_default();
        Self::region_declaring_mods(&enrolled)
    }

    /// Re-apply region declarations after a mod enable, disable or refresh changes the enabled
    /// region-declaring mod set; returns the new pass report when one ran.
    ///
    /// Ordinary mods (no `region.toon` and no schema-4 `mod.toml`) leave the enabled region-mod
    /// snapshot unchanged, so toggling them never re-synthesizes a region. When a region-declaring
    /// mod is disabled, its declaration-registered profiles are unregistered **before** the pass so
    /// a newly enabled mod may claim the same city environment; its slot/allocation pins stay
    /// persisted so re-enabling restores the same identity. A still-enabled mod whose declaration
    /// fails the re-apply keeps its previous profiles (fail-closed: an already-loaded city is never
    /// stripped); its failure is published to the Mods list and its template/package rows are
    /// dropped from the new pass. Re-enabling re-reads the declaration from disk, so a toggle is
    /// also the supported way to apply an edited region mod (script hot reload stays refused).
    ///
    /// Returns `None` before the first startup pass or when the region-declaring set is unchanged.
    pub fn refresh_region_declarations_after_mod_change(
        &self,
    ) -> Option<crate::region_engine::RegionDeclarationReport> {
        let state_dir = self.region_state_dir.lock().clone()?;
        let current = self.enabled_region_declaring_mods();
        if current == *self.region_declaration_mods.lock() {
            return None;
        }
        let previous_owners = self.region_declaration_owners.lock().clone();
        let registry = crate::region_engine::global_region_registry();
        let mut removed_profiles = 0usize;
        for owner in previous_owners
            .iter()
            .filter(|owner| !current.contains_key(*owner))
        {
            removed_profiles =
                removed_profiles.saturating_add(registry.unregister_owner_profiles(owner));
        }
        let timestamp_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| {
                u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
            });
        let report = self.apply_region_declarations(&state_dir, timestamp_ms);
        // Keep previously registered owners that are still enabled even when this pass rejected
        // them, so a later disable unregisters their retained profiles.
        let applied_now: BTreeSet<String> = report
            .applied()
            .iter()
            .map(|applied| applied.mod_id.clone())
            .collect();
        let retained: BTreeSet<String> = previous_owners
            .into_iter()
            .filter(|owner| current.contains_key(owner))
            .chain(applied_now)
            .collect();
        *self.region_declaration_owners.lock() = retained;
        let _ = self.logs.push(
            timestamp_ms,
            LogSourceType::Loader,
            "simoder.region",
            LogLevel::Info,
            1,
            &format!(
                "region declarations refreshed after mod change: enabledRegionMods={} applied={} failed={} removedProfiles={}",
                current.len(),
                report.applied().len(),
                report.failures().len(),
                removed_profiles,
            ),
        );
        Some(report)
    }

    /// Return the region-declaration pass counter.
    ///
    /// `0` before the first pass; increases on startup and on every live re-apply. The UI launcher
    /// template refresh watches this counter so the Play/Create lists follow a mod toggle.
    pub fn region_declaration_epoch(&self) -> u64 {
        self.region_declaration_epoch.load(Ordering::Acquire)
    }

    /// Publish the last region-declaration pass failures to the Mods list snapshot.
    ///
    /// Replaces the previous pass's failures; a later pass that applies the region clears them.
    pub(crate) fn record_region_declaration_failures(
        &self,
        failures: &[crate::region_engine::RegionDeclarationFailure],
    ) {
        *self.region_failures.lock() = failures.to_vec();
    }

    /// Initialize [`ModManager`] under `mods_root` and gate [`NativeModuleHost`] readiness on a valid `simoder.base` Luau installation.
    ///
    /// `runtime_state_dir` is the loader's runtime state directory; enabled mods' region declarations
    /// are applied from it before the mandatory base check, so a declaration never depends on a
    /// packaged script. Returns `Ok(true)` once `mods/simoder.base` is validated with a readable non-symlink Luau entrypoint
    /// and runtime is enabled; returns `Ok(false)` when mods are disabled; returns `Err(reason)` if `simoder.base`
    /// is missing or invalid (keeping `base_ready = false` so [`Self::load_and_admit_native_module`] returns `SdResult::NotReady`).
    pub fn initialize_mods_and_base(
        &self,
        mods_root: &Path,
        runtime_state_dir: &Path,
        enabled: bool,
    ) -> Result<bool, String> {
        *self.mods_root.lock() = Some(mods_root.to_path_buf());
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));

        if let Some(mgr) = self.mod_manager.lock().as_mut()
            && let Err(err) = mgr.initialize()
        {
            let _ = self.logs.push(
                now_ms,
                LogSourceType::Loader,
                "simoder-d3d9",
                LogLevel::Warning,
                1,
                &format!("ModManager initialization reported issues: {err}"),
            );
        }

        if !enabled {
            // No declaration pass will run: settle the control-map boot gate on the current
            // (Vanilla default) side instead of letting the device-creation gate wait out its
            // timeout.
            crate::region_engine::global_region_registry().mark_control_map_rt_side_resolved();
            self.base_ready.store(false, Ordering::Release);
            self.native_host.lock().set_runtime_readiness(
                false,
                SdLifecycleState::Starting,
                SD_READY_RUNTIME,
            );
            #[cfg(windows)]
            crate::native_host_ext::sync_lifecycle_state(
                SdLifecycleState::Starting,
                SD_READY_RUNTIME,
            );
            return Ok(false);
        }

        // Region declarations are mod-root documents, so they are applied as soon as the enabled mod
        // directories exist: no packaged base script is involved. Failures are attributed per mod and
        // never abort startup.
        self.apply_region_declarations(runtime_state_dir, now_ms);

        let base_dir = mods_root.join(RESERVED_BASE_MOD_ID);
        let base_result = (|| -> Result<(), String> {
            let base_def = load_base_mod_definition(&base_dir).map_err(|e| {
                format!(
                    "invalid '{RESERVED_BASE_MOD_ID}' at '{}': {e}",
                    base_dir.display()
                )
            })?;
            let scripts = base_def.scripts().ok_or_else(|| {
                format!("'{RESERVED_BASE_MOD_ID}' manifest must declare a [scripts] table")
            })?;
            if scripts.language != "luau" {
                return Err(format!(
                    "'{RESERVED_BASE_MOD_ID}' must use Luau scripts (found '{}')",
                    scripts.language
                ));
            }
            let src = fs::read_to_string(&scripts.resolved_path).map_err(|e| {
                format!(
                    "failed reading '{RESERVED_BASE_MOD_ID}' entrypoint '{}': {e}",
                    scripts.resolved_path.display()
                )
            })?;
            if src.trim().is_empty() {
                return Err(format!(
                    "'{RESERVED_BASE_MOD_ID}' script entrypoint '{}' is empty",
                    scripts.resolved_path.display()
                ));
            }
            Ok(())
        })();

        match base_result {
            Ok(()) => {
                self.base_ready.store(true, Ordering::Release);
                self.native_host.lock().set_runtime_readiness(
                    true,
                    SdLifecycleState::Ready,
                    SD_READY_RUNTIME | SD_READY_MENU,
                );
                #[cfg(windows)]
                crate::native_host_ext::sync_lifecycle_state(
                    SdLifecycleState::Ready,
                    SD_READY_RUNTIME | SD_READY_MENU,
                );
                let _ = self.logs.push(
                    now_ms,
                    LogSourceType::Mod,
                    RESERVED_BASE_MOD_ID,
                    LogLevel::Info,
                    1,
                    "Verified mandatory Luau base runtime; NativeModuleHost readiness promoted to Ready",
                );
                Ok(true)
            }
            Err(reason) => {
                self.base_ready.store(false, Ordering::Release);
                self.native_host.lock().set_runtime_readiness(
                    false,
                    SdLifecycleState::Starting,
                    SD_READY_RUNTIME,
                );
                #[cfg(windows)]
                crate::native_host_ext::sync_lifecycle_state(
                    SdLifecycleState::Starting,
                    SD_READY_RUNTIME,
                );
                Err(reason)
            }
        }
    }

    /// Stage (`PrepareV2`) and admit (`AdmitV2`) a trusted `ABI v2` native mod `.dll` (such as `simoder_mcp.dll`).
    ///
    /// Failed admissions are quiesced and drained; if a tool callback is still in flight (`Busy`),
    /// the owner is queued in `pending_native_drains` and retried before the next admission (and at
    /// shutdown) so the generation does not remain `Stopping` forever. The retry cannot block the
    /// caller on an MCP callback thread; a still-busy retry leaves the owner queued and the next
    /// admission of the same `mod_id` returns `Conflict` until the callback finishes.
    pub fn load_and_admit_native_module(
        &self,
        reg: &NativeModuleRegistration,
        callbacks: Arc<dyn NativeModuleCallbacks>,
    ) -> Result<SdHandle, SdResult> {
        self.retry_pending_native_drains();
        let mut host = self.native_host.lock();
        let owner = host.prepare_module(reg, callbacks)?;
        let admit_res = host.admit_module(owner);
        if admit_res != SdResult::Ok {
            let _ = host.quiesce_module(owner);
            let drain_res = host.drain_module(owner);
            drop(host);
            if drain_res == SdResult::Busy {
                self.pending_native_drains.lock().push(owner);
            }
            return Err(admit_res);
        }
        Ok(owner)
    }

    /// Retry quiesce/drain for failed native admissions whose cleanup was deferred (`Busy`).
    ///
    /// Owners that are still busy stay queued and are retried on the next admission or shutdown;
    /// completed/failed retries are dropped from the queue. Called by [`Self::load_and_admit_native_module`]
    /// and by the native shutdown path in `win32_native`.
    pub(crate) fn retry_pending_native_drains(&self) {
        let pending: Vec<SdHandle> = {
            let mut guard = self.pending_native_drains.lock();
            if guard.is_empty() {
                return;
            }
            guard.drain(..).collect()
        };
        let mut still_busy = Vec::new();
        for owner in pending {
            if self.shutdown_native_module(owner, false) == SdResult::Busy {
                still_busy.push(owner);
            }
        }
        if !still_busy.is_empty() {
            self.pending_native_drains.lock().extend(still_busy);
        }
    }

    /// Cooperatively quiesce and drain a loaded native module generation, then mark runtime stopped if requested.
    pub fn shutdown_native_module(&self, owner: SdHandle, mark_runtime_stopped: bool) -> SdResult {
        let mut host = self.native_host.lock();
        let _ = host.quiesce_module(owner);
        let drain_res = host.drain_module(owner);
        if mark_runtime_stopped && drain_res == SdResult::Ok {
            host.set_runtime_readiness(false, SdLifecycleState::Stopped, 0);
        }
        drop(host);
        if mark_runtime_stopped && drain_res == SdResult::Ok {
            #[cfg(windows)]
            crate::native_host_ext::sync_lifecycle_state(SdLifecycleState::Stopped, 0);
        }
        drain_res
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_ui_event_override_is_validated_and_clamped() {
        assert_eq!(max_pending_ui_events_from(None), MAX_PENDING_UI_EVENTS);
        assert_eq!(
            max_pending_ui_events_from(Some("invalid")),
            MAX_PENDING_UI_EVENTS
        );
        assert_eq!(max_pending_ui_events_from(Some("1024")), 1024);
        assert_eq!(max_pending_ui_events_from(Some("0")), 1);
        assert_eq!(
            max_pending_ui_events_from(Some("999999")),
            MAX_PENDING_UI_EVENTS_CEILING
        );
    }
}
