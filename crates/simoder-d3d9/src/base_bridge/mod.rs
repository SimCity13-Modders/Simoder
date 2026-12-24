#![forbid(unsafe_code)]

//! Sandboxed `mlua` Luau host running `Simoder-Base` (`init.luau`, `services/ui-manager.luau`,
//! `services/mods-ui.luau`) and binding private `__simoder_base.{ui, mods, keybinds, renderer}`
//! capabilities plus the per-mod `api.{engine, hooks, renderer, ...}` tables.

mod bindings;
mod contract;
pub(crate) mod hook_bindings;
mod hook_luau;
mod prop_bindings;
mod region_reload;
mod reload;
mod renderer_bindings;
mod settings_bindings;
mod symbol_bindings;
pub(crate) mod time_bindings;

pub use region_reload::{
    REGION_HOT_RELOAD_REFUSED, RegionDeclaration, RegionReloadDecision, region_reload_decision,
};

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use mlua::MultiValue;
use mlua::{Function, Lua, Table, Value};
use parking_lot::Mutex;
use simoder_mods::{
    KeybindDescriptor, KeybindSnapshotEntry, UiPatchDescriptor, UiPatchEvent, UiViewObservation,
};
use simoder_scripting::engine_events::EngineEventId;
use simoder_scripting::{PropAccessPolicy, ScriptPatchCommand};
use walkdir::WalkDir;

use self::bindings::{
    EngineEventLuauRegistry, EngineOwner, ModCatalogMap, build_engine_api,
    install_private_host_table, load_mod_catalog,
};
use self::contract::validate_base_service_contract;
use self::hook_bindings::{HookHost, build_hooks_api};
use self::prop_bindings::build_props_api;
use self::reload::{LuauModLifecycle, log_printed_line};
use self::renderer_bindings::build_renderer_api;
use self::settings_bindings::build_settings_api;
use self::symbol_bindings::build_symbols_api;
use self::time_bindings::build_time_api;
use crate::app_windows::{AppWindowEvent, AppWindowSpec};
use crate::prop_host::GlobalPropHost;
use crate::prop_host::aliases::ScriptSymbolAliases;
use crate::runtime::{IntegratedSimoderRuntime, ModsUiSnapshot};

/// Native effects accumulated by one initializer before it is committed.
pub struct ModReloadDraft {
    /// Owner base identifier the draft belongs to.
    pub owner: String,
    /// Owner generation the draft was validated against.
    pub generation: u64,
    /// Standalone app-window specs staged by the initializer, keyed by window id.
    pub windows: BTreeMap<String, AppWindowSpec>,
    /// Keybind descriptors staged by the initializer.
    pub keybinds: Vec<KeybindDescriptor>,
    /// Owner-bound generic UI action requests (`action_id -> enabled`) committed on publish.
    pub ui_actions: BTreeMap<String, bool>,
    /// Composed UI replacement supplied by Base if any pending patches changed.
    pub ui_patches: Option<(u64, Vec<UiPatchDescriptor>)>,
    /// Region dimension profiles staged during hot-reload and committed only on publish.
    pub region_environments: Vec<(u64, crate::region_engine::CityDimensionProfile)>,
    /// Validated PROP commands staged during reload, committed atomically on publish.
    pub prop_commands: Vec<ScriptPatchCommand>,
}

impl ModReloadDraft {
    /// Start an empty draft for `owner` at `generation`.
    ///
    /// Every staged effect collection begins empty, so a candidate that registers nothing
    /// publishes an exact replacement that prunes the previous generation's registrations.
    pub fn new(owner: impl Into<String>, generation: u64) -> Self {
        Self {
            owner: owner.into(),
            generation,
            windows: BTreeMap::new(),
            keybinds: Vec::new(),
            ui_actions: BTreeMap::new(),
            ui_patches: None,
            region_environments: Vec::new(),
            prop_commands: Vec::new(),
        }
    }
}

type ReloadDraftSlot = Arc<Mutex<Option<ModReloadDraft>>>;

/// Report engine sources that are active in the current host.
fn supports_engine_event(event: EngineEventId) -> bool {
    #[cfg(all(windows, not(test)))]
    return crate::engine_observations::supports_event(event);
    #[cfg(any(not(windows), test))]
    {
        let _ = event;
        false
    }
}

/// Host UI transport state contract shared between runtime-owned and static global runtimes.
pub trait UiStateHost: Send + Sync {
    /// Commit the complete set of native effects for one script generation.
    fn publish_mod_reload(&self, _draft: ModReloadDraft) -> Result<(), String> {
        Err("script reload publication is unavailable".into())
    }
    /// Read the latest cached EAWebKit view observation.
    fn get_ui_observation(&self) -> UiViewObservation;
    /// Replace active composed patches committed by `Simoder-Base`'s `ui-manager`.
    fn commit_composed_ui_patches(
        &self,
        revision_hint: u64,
        patches: Vec<UiPatchDescriptor>,
    ) -> Result<u64, String>;
    /// Drain queued DOM click/toggle events.
    fn drain_ui_events(&self) -> Vec<UiPatchEvent>;
    /// Request or withdraw one generic owner-bound UI action consumed by the Base applicator.
    fn set_mod_ui_action(&self, _mod_id: &str, _action_id: &str, _enabled: bool) {}
    /// Clear every UI action request owned by `mod_id`.
    fn revoke_mod_ui_actions(&self, _mod_id: &str) {}
    /// Return the aggregated enabled generic UI actions of every active mod.
    fn ui_actions(&self) -> BTreeMap<String, bool> {
        BTreeMap::new()
    }
    /// Create or update a standalone non-modal OS application window.
    fn upsert_app_window(&self, _spec: AppWindowSpec) -> Result<u64, String> {
        Ok(1)
    }
    /// Close a single standalone OS application window owned by `owner_mod_id`.
    fn close_app_window(&self, _owner_mod_id: &str, _window_id: &str) -> bool {
        false
    }
    /// Close all standalone OS application windows owned by `owner_mod_id`.
    fn close_mod_app_windows(&self, _owner_mod_id: &str) -> usize {
        0
    }
    /// Drain queued events from standalone OS application windows.
    fn drain_app_window_events(&self) -> Vec<AppWindowEvent> {
        Vec::new()
    }
    /// Resolve a declarative `.layout` JSON tree by reference (`0xHEX` or `Layouts/...`).
    fn resolve_game_layout(&self, _reference: &str) -> Option<serde_json::Value> {
        None
    }
    /// List available declarative `.layout` summaries.
    fn list_game_layouts(&self) -> Vec<crate::app_windows::game_assets::GameLayoutSummary> {
        Vec::new()
    }
    /// Borrow the shared authoritative PROP host, when this runtime exposes one.
    fn prop_host(&self) -> Option<Arc<GlobalPropHost>> {
        None
    }
    /// Resolve the live PROP read/write policy for one mod (`props.read` / `props.write`).
    fn prop_access_policy_for_mod(&self, _mod_id: &str) -> PropAccessPolicy {
        PropAccessPolicy::default()
    }
    /// Borrow the single authoritative cross-mod interface registry when the host exposes one.
    ///
    /// The registry is shared by every script runtime (standalone Luau/JS/TS VMs and the Base
    /// Luau host); Base's `mod-interfaces` service mirrors its exports into it.
    fn interface_registry(&self) -> Option<Arc<Mutex<simoder_scripting::InterfaceRegistry>>> {
        None
    }
}

impl UiStateHost for IntegratedSimoderRuntime {
    /// Publish every native effect of one Luau generation as a single transaction.
    ///
    /// The region-environment replacement is validated and committed first, because it is the
    /// only effect that can reject a whole draft on its own (cross-owner `environment_id`
    /// collision, per-owner cap, total cap). If the authoring-effect replacement then fails, the
    /// previous [`crate::region_engine::OwnerProfileSnapshot`] is restored — profiles *and* the
    /// selected environment — so a rejected draft never leaves windows, keybinds, game flags, or
    /// region selection half-applied.
    fn publish_mod_reload(&self, draft: ModReloadDraft) -> Result<(), String> {
        let ModReloadDraft {
            owner,
            generation,
            windows,
            keybinds,
            ui_actions,
            ui_patches,
            region_environments,
            prop_commands,
        } = draft;
        let registry = crate::region_engine::global_region_registry();
        let previous = registry.snapshot_owner(&owner);
        registry.replace_owner_profiles(&owner, &region_environments)?;
        let prop_host = self.prop_host();
        let prop_snapshot = prop_host.snapshot_owner_overrides(&owner);
        if let Err(error) = prop_host.replace_owner_script_commands(&owner, &prop_commands) {
            registry.restore_owner(&owner, &previous);
            return Err(error.to_string());
        }
        let effects = self.replace_mod_authoring_effects(
            &owner,
            generation,
            windows.into_values().collect(),
            Some((keybinds, ui_actions)),
            ui_patches,
        );
        if let Err(error) = effects {
            let _ = prop_host.restore_owner_overrides(&owner, prop_snapshot);
            registry.restore_owner(&owner, &previous);
            return Err(error);
        }
        Ok(())
    }
    fn get_ui_observation(&self) -> UiViewObservation {
        IntegratedSimoderRuntime::get_ui_observation(self)
    }

    fn commit_composed_ui_patches(
        &self,
        revision_hint: u64,
        patches: Vec<UiPatchDescriptor>,
    ) -> Result<u64, String> {
        IntegratedSimoderRuntime::commit_composed_ui_patches(self, revision_hint, patches)
    }

    fn drain_ui_events(&self) -> Vec<UiPatchEvent> {
        IntegratedSimoderRuntime::drain_ui_events(self)
    }

    fn set_mod_ui_action(&self, mod_id: &str, action_id: &str, enabled: bool) {
        IntegratedSimoderRuntime::set_mod_ui_action(self, mod_id, action_id, enabled);
    }

    fn revoke_mod_ui_actions(&self, mod_id: &str) {
        IntegratedSimoderRuntime::revoke_mod_ui_actions(self, mod_id);
    }

    fn ui_actions(&self) -> BTreeMap<String, bool> {
        IntegratedSimoderRuntime::ui_actions(self)
    }

    fn upsert_app_window(&self, spec: AppWindowSpec) -> Result<u64, String> {
        IntegratedSimoderRuntime::upsert_app_window(self, spec)
    }

    fn close_app_window(&self, owner_mod_id: &str, window_id: &str) -> bool {
        IntegratedSimoderRuntime::close_app_window(self, owner_mod_id, window_id)
    }

    fn close_mod_app_windows(&self, owner_mod_id: &str) -> usize {
        IntegratedSimoderRuntime::close_mod_app_windows(self, owner_mod_id)
    }

    fn drain_app_window_events(&self) -> Vec<AppWindowEvent> {
        IntegratedSimoderRuntime::drain_app_window_events(self)
    }

    fn resolve_game_layout(&self, reference: &str) -> Option<serde_json::Value> {
        IntegratedSimoderRuntime::resolve_game_layout(self, reference)
    }

    fn list_game_layouts(&self) -> Vec<crate::app_windows::game_assets::GameLayoutSummary> {
        IntegratedSimoderRuntime::list_game_layouts(self)
    }
    fn prop_host(&self) -> Option<Arc<GlobalPropHost>> {
        Some(IntegratedSimoderRuntime::prop_host(self))
    }
    fn prop_access_policy_for_mod(&self, mod_id: &str) -> PropAccessPolicy {
        IntegratedSimoderRuntime::prop_access_policy_for_mod(self, mod_id)
    }
    fn interface_registry(&self) -> Option<Arc<Mutex<simoder_scripting::InterfaceRegistry>>> {
        Some(IntegratedSimoderRuntime::interface_registry(self))
    }
}

impl UiStateHost for &'static IntegratedSimoderRuntime {
    fn publish_mod_reload(&self, draft: ModReloadDraft) -> Result<(), String> {
        <IntegratedSimoderRuntime as UiStateHost>::publish_mod_reload(self, draft)
    }
    fn get_ui_observation(&self) -> UiViewObservation {
        IntegratedSimoderRuntime::get_ui_observation(self)
    }

    fn commit_composed_ui_patches(
        &self,
        revision_hint: u64,
        patches: Vec<UiPatchDescriptor>,
    ) -> Result<u64, String> {
        IntegratedSimoderRuntime::commit_composed_ui_patches(self, revision_hint, patches)
    }

    fn drain_ui_events(&self) -> Vec<UiPatchEvent> {
        IntegratedSimoderRuntime::drain_ui_events(self)
    }

    fn set_mod_ui_action(&self, mod_id: &str, action_id: &str, enabled: bool) {
        IntegratedSimoderRuntime::set_mod_ui_action(self, mod_id, action_id, enabled);
    }

    fn revoke_mod_ui_actions(&self, mod_id: &str) {
        IntegratedSimoderRuntime::revoke_mod_ui_actions(self, mod_id);
    }

    fn ui_actions(&self) -> BTreeMap<String, bool> {
        IntegratedSimoderRuntime::ui_actions(self)
    }

    fn upsert_app_window(&self, spec: AppWindowSpec) -> Result<u64, String> {
        IntegratedSimoderRuntime::upsert_app_window(self, spec)
    }

    fn close_app_window(&self, owner_mod_id: &str, window_id: &str) -> bool {
        IntegratedSimoderRuntime::close_app_window(self, owner_mod_id, window_id)
    }

    fn close_mod_app_windows(&self, owner_mod_id: &str) -> usize {
        IntegratedSimoderRuntime::close_mod_app_windows(self, owner_mod_id)
    }

    fn drain_app_window_events(&self) -> Vec<AppWindowEvent> {
        IntegratedSimoderRuntime::drain_app_window_events(self)
    }

    fn resolve_game_layout(&self, reference: &str) -> Option<serde_json::Value> {
        IntegratedSimoderRuntime::resolve_game_layout(self, reference)
    }

    fn list_game_layouts(&self) -> Vec<crate::app_windows::game_assets::GameLayoutSummary> {
        IntegratedSimoderRuntime::list_game_layouts(self)
    }
    fn prop_host(&self) -> Option<Arc<GlobalPropHost>> {
        Some(IntegratedSimoderRuntime::prop_host(self))
    }
    fn prop_access_policy_for_mod(&self, mod_id: &str) -> PropAccessPolicy {
        IntegratedSimoderRuntime::prop_access_policy_for_mod(self, mod_id)
    }
    fn interface_registry(&self) -> Option<Arc<Mutex<simoder_scripting::InterfaceRegistry>>> {
        Some(IntegratedSimoderRuntime::interface_registry(self))
    }
}

const BASE_MEMORY_LIMIT_BYTES: usize = 16 * 1024 * 1024;

/// Host callback interface wiring `Simoder-Base` `mods-ui` actions to either Win32 native loading or test doubles.
pub trait ModsActionBackend: Send + Sync {
    /// Return a combined snapshot of discovered native `.dll` and authoring mods.
    fn list_mods(&self) -> ModsUiSnapshot;
    /// Explicitly trust `sha256`, persist `native_trust.toon`, and load/admit `mod_id`.
    fn approve_native(&self, mod_id: &str, sha256: &str) -> Result<(), String>;
    /// Record an explicit refusal in `native_trust.toon` for `(mod_id, sha256)`.
    fn deny_native(&self, mod_id: &str, sha256: &str) -> Result<(), String>;
    /// Cooperatively shut down and deny future loads for `mod_id`.
    fn revoke_native(&self, mod_id: &str) -> Result<(), String>;
    /// Re-scan the `mods/` directory so newly added, changed, or missing mods are reflected in
    /// the next snapshot (without enabling new mods or reloading changed active ones).
    /// When the scan changes the enabled region-declaring mod set, region declarations are
    /// re-applied and the declared templates/packages are refreshed for the next UI tick.
    fn refresh_mods(&self) -> Result<(), String>;
    /// Enable or disable an authoring/script mod in [`simoder_mods::ModManager`].
    /// When a region-declaring mod is toggled, its region declaration is re-applied (or its
    /// profiles unregistered) in the same call, so the region becomes live without a restart.
    fn set_enabled(&self, mod_id: &str, enabled: bool) -> Result<(), String>;
    /// Read per-region mod enablement overrides (`mod_id -> enabled`).
    fn get_region_mods(&self, _region_id: &str) -> BTreeMap<String, bool> {
        BTreeMap::new()
    }
    /// Set a per-region mod enablement override for `region_id`.
    fn set_region_mod_enabled(
        &self,
        _region_id: &str,
        _mod_id: &str,
        _enabled: bool,
    ) -> Result<(), String> {
        Err("Per-region mod contexts are unavailable".into())
    }
    /// List all registered keybinds and any active conflicts.
    fn list_keybinds(&self) -> Vec<KeybindSnapshotEntry> {
        Vec::new()
    }
    /// Register or update a keybind descriptor.
    fn register_keybind(&self, _desc: KeybindDescriptor) -> Result<String, String> {
        Err("Keybind registry is unavailable".into())
    }
    /// Rebind a keybind to `chord` (`None` or empty string unbinds).
    fn rebind_keybind(&self, _id: &str, _chord: Option<&str>) -> Result<Option<String>, String> {
        Err("Keybind registry is unavailable".into())
    }
    /// Reset a keybind back to its default chord.
    fn reset_keybind(&self, _id: &str) -> Result<(), String> {
        Err("Keybind registry is unavailable".into())
    }
}

/// Pure in-memory [`ModsActionBackend`] backed by [`IntegratedSimoderRuntime`] for unit and integration tests.
pub struct RuntimeOnlyModsBackend {
    runtime: Arc<IntegratedSimoderRuntime>,
}

impl RuntimeOnlyModsBackend {
    /// Construct a test/headless backend bound to `runtime`.
    pub const fn new(runtime: Arc<IntegratedSimoderRuntime>) -> Self {
        Self { runtime }
    }
}

/// Re-scan `runtime`'s [`simoder_mods::ModManager`] and run `reconcile` afterwards even when refresh fails.
///
/// `ModManager::refresh` can retire a missing active mod before reporting a persistence error, so
/// callers with live state to reconcile (the Win32 backend's sandboxed Luau/raw-resource sync)
/// must run that idempotent reconciliation regardless of the refresh result.
pub(crate) fn refresh_mods_and_reconcile(
    runtime: &IntegratedSimoderRuntime,
    reconcile: impl FnOnce(),
) -> Result<(), String> {
    let result = runtime.with_mod_manager_mut(|maybe| {
        let mgr = maybe.ok_or_else(|| "ModManager unavailable".to_string())?;
        mgr.refresh().map_err(|e| e.to_string())
    });
    reconcile();
    result
}

impl ModsActionBackend for RuntimeOnlyModsBackend {
    fn list_mods(&self) -> ModsUiSnapshot {
        self.runtime.mods_ui_snapshot()
    }

    fn approve_native(&self, mod_id: &str, sha256: &str) -> Result<(), String> {
        let Some(candidate) = self.runtime.get_native_candidate(mod_id) else {
            return Err(format!("Unknown native mod '{mod_id}'"));
        };
        if !candidate.record.sha256.eq_ignore_ascii_case(sha256) {
            return Err(format!(
                "SHA-256 mismatch for '{mod_id}': expected {}, got {sha256}",
                candidate.record.sha256
            ));
        }
        self.runtime.update_native_candidate_status(
            mod_id,
            simoder_mods::NativeModStatus::Active,
            None,
            None,
            None,
        );
        Ok(())
    }

    fn deny_native(&self, mod_id: &str, sha256: &str) -> Result<(), String> {
        let Some(candidate) = self.runtime.get_native_candidate(mod_id) else {
            return Err(format!("Unknown native mod '{mod_id}'"));
        };
        if !candidate.record.sha256.eq_ignore_ascii_case(sha256) {
            return Err(format!(
                "SHA-256 mismatch for '{mod_id}': expected {}, got {sha256}",
                candidate.record.sha256
            ));
        }
        self.runtime.update_native_candidate_status(
            mod_id,
            simoder_mods::NativeModStatus::Denied,
            None,
            None,
            None,
        );
        Ok(())
    }

    fn revoke_native(&self, mod_id: &str) -> Result<(), String> {
        if !self.runtime.update_native_candidate_status(
            mod_id,
            simoder_mods::NativeModStatus::Denied,
            None,
            None,
            Some("Revoked by user".into()),
        ) {
            return Err(format!("Unknown native mod '{mod_id}'"));
        }
        Ok(())
    }

    fn refresh_mods(&self) -> Result<(), String> {
        refresh_mods_and_reconcile(&self.runtime, || {
            self.runtime.refresh_region_declarations_after_mod_change();
        })
    }

    fn set_enabled(&self, mod_id: &str, enabled: bool) -> Result<(), String> {
        self.runtime.with_mod_manager_mut(|maybe| {
            let mgr = maybe.ok_or_else(|| "ModManager unavailable".to_string())?;
            mgr.set_enabled(mod_id, enabled).map_err(|e| e.to_string())
        })?;
        self.runtime.refresh_region_declarations_after_mod_change();
        Ok(())
    }

    fn get_region_mods(&self, region_id: &str) -> BTreeMap<String, bool> {
        self.runtime.get_region_mods(region_id)
    }

    fn set_region_mod_enabled(
        &self,
        region_id: &str,
        mod_id: &str,
        enabled: bool,
    ) -> Result<(), String> {
        self.runtime
            .set_region_mod_enabled(region_id, mod_id, enabled)
    }

    fn list_keybinds(&self) -> Vec<KeybindSnapshotEntry> {
        self.runtime.list_keybinds()
    }

    fn register_keybind(&self, desc: KeybindDescriptor) -> Result<String, String> {
        self.runtime.register_keybind(desc)
    }

    fn rebind_keybind(&self, id: &str, chord: Option<&str>) -> Result<Option<String>, String> {
        self.runtime.rebind_keybind(id, chord)
    }

    fn reset_keybind(&self, id: &str) -> Result<(), String> {
        self.runtime.reset_keybind(id)
    }
}

struct ModuleLoaderState {
    assets: Arc<simoder_scripting::ScriptAssets>,
    trusted_base: bool,
    /// Mod that owns this table, when `trusted_base` is `false`; used to attribute `print`.
    log_owner: Option<String>,
    scripts: BTreeMap<String, String>,
    loaded: BTreeMap<String, Value>,
    loading: HashSet<String>,
}

/// Embedded sandboxed `mlua` Luau runtime hosting `Simoder-Base` UI composition and `mods-ui`.
pub struct BaseRuntimeHost {
    lua: Arc<Mutex<Lua>>,
    runtime: Arc<dyn UiStateHost>,
    backend: Arc<dyn ModsActionBackend>,
    catalogs: ModCatalogMap,
    _base_loader: Arc<Mutex<ModuleLoaderState>>,
    mod_loaders: Mutex<BTreeMap<String, Arc<Mutex<ModuleLoaderState>>>>,
    /// `onTick`/`onDisable` retained per admitted sandboxed Luau mod generation.
    mod_lifecycles: Mutex<BTreeMap<String, LuauModLifecycle>>,
    /// Start of the previous lifecycle tick, used for one `onTick(deltaSeconds)` per host tick.
    last_mod_tick: Mutex<Option<Instant>>,
    reload_draft: ReloadDraftSlot,
    /// Engine event subscriptions owned by this Base VM generation.
    engine_subscriptions: Arc<EngineEventLuauRegistry>,
    /// Shared authoritative PROP host used by every sandboxed Luau mod's `api.props`.
    prop_host: Arc<GlobalPropHost>,
    /// Single authoritative cross-mod interface registry shared with standalone script VMs.
    interface_registry: Option<Arc<Mutex<simoder_scripting::InterfaceRegistry>>>,
    staging: bool,
}

impl BaseRuntimeHost {
    /// Load every non-symlink `.luau` script under `base_dir/scripts` and boot `Simoder-Base`.
    pub fn start_from_base_dir(
        base_dir: &Path,
        runtime: Arc<dyn UiStateHost>,
        backend: Arc<dyn ModsActionBackend>,
    ) -> Result<Self, String> {
        let scripts_dir = base_dir.join("scripts");
        let scripts = read_luau_scripts_tree(&scripts_dir)?;
        let catalogs: ModCatalogMap = Arc::new(Mutex::new(BTreeMap::new()));
        let loc = runtime.get_ui_observation().locale;
        if let Ok(cat) = load_mod_catalog(simoder_mods::RESERVED_BASE_MOD_ID, base_dir, &loc) {
            catalogs.lock().insert(
                simoder_mods::RESERVED_BASE_MOD_ID.to_string(),
                (base_dir.to_path_buf(), loc, cat),
            );
        }
        Self::start_inner(scripts, runtime, backend, catalogs, false)
    }

    /// Boot `Simoder-Base` from an explicit canonical map (`"init"`, `"services/ui-manager"`, ...).
    pub fn start_from_script_map(
        scripts: BTreeMap<String, String>,
        runtime: Arc<dyn UiStateHost>,
        backend: Arc<dyn ModsActionBackend>,
    ) -> Result<Self, String> {
        Self::start_inner(
            scripts,
            runtime,
            backend,
            Arc::new(Mutex::new(BTreeMap::new())),
            false,
        )
    }

    /// Run a mod initializer against a separate in-memory host before publication.
    #[cfg(windows)]
    pub(crate) fn stage_mod_for_reload(
        base_dir: &Path,
        mod_dir: &Path,
        mod_id: &str,
        entry: &Path,
        mut observation: UiViewObservation,
    ) -> Result<(), String> {
        let runtime = Arc::new(IntegratedSimoderRuntime::new());
        if observation.locale.is_empty() {
            observation.locale = simoder_formats::config::DEFAULT_LOCALE_TAG.into();
        }
        let locale = observation.locale.clone();
        let base_catalog = load_mod_catalog(simoder_mods::RESERVED_BASE_MOD_ID, base_dir, &locale)?;
        load_mod_catalog(mod_id, mod_dir, &locale)?;
        runtime.set_ui_observation(observation);
        let backend = Arc::new(RuntimeOnlyModsBackend::new(runtime.clone()));
        let scripts = read_luau_scripts_tree(&base_dir.join("scripts"))?;
        let catalogs = Arc::new(Mutex::new(BTreeMap::from([(
            simoder_mods::RESERVED_BASE_MOD_ID.to_owned(),
            (base_dir.to_owned(), locale, base_catalog),
        )])));
        let host = Self::start_inner(scripts, runtime, backend, catalogs, true)?;
        let result = if let Ok(relative) = entry.strip_prefix(mod_dir.join("scripts")) {
            let key = relative.with_extension("");
            let key = key
                .to_str()
                .ok_or("non-UTF-8 Luau entry path")?
                .replace('\\', "/");
            host.run_sandboxed_mod_from_dir(mod_id, mod_id, 1, mod_dir, &key, "onEnable")
        } else {
            let source = fs::read_to_string(entry).map_err(|error| error.to_string())?;
            host.run_sandboxed_mod_script(mod_id, 1, &source, "onEnable")
        };
        result.and_then(|()| host.refresh_ui())
    }

    /// Bound candidate startup and initialization without changing the live VM budget.
    fn bound_candidate_execution(lua: &Lua) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(250);
        lua.set_interrupt(move |_| {
            if std::time::Instant::now() >= deadline {
                Err(mlua::Error::runtime(
                    "Luau candidate exceeded its execution budget",
                ))
            } else {
                Ok(mlua::VmState::Continue)
            }
        });
    }

    fn start_inner(
        scripts: BTreeMap<String, String>,
        runtime: Arc<dyn UiStateHost>,
        backend: Arc<dyn ModsActionBackend>,
        catalogs: ModCatalogMap,
        staging: bool,
    ) -> Result<Self, String> {
        if !scripts.contains_key("init") {
            return Err("Simoder-Base script tree is missing 'init.luau'".into());
        }

        let lua = Lua::new();
        let _ = lua.set_memory_limit(BASE_MEMORY_LIMIT_BYTES);
        if staging {
            Self::bound_candidate_execution(&lua);
        }
        let reload_draft = Arc::new(Mutex::new(None));
        let engine_subscriptions = Arc::new(EngineEventLuauRegistry::new());
        let interface_registry = runtime.interface_registry();
        let prop_host = runtime.prop_host().unwrap_or_else(|| {
            Arc::new(GlobalPropHost::new(Arc::new(
                simoder_mods::PatchRegistry::new(),
            )))
        });
        install_private_host_table(
            &lua,
            runtime.clone(),
            backend.clone(),
            catalogs.clone(),
            !staging,
            reload_draft.clone(),
            Arc::clone(&engine_subscriptions),
        )?;

        let loader = Arc::new(Mutex::new(ModuleLoaderState {
            assets: Default::default(),
            trusted_base: true,
            log_owner: None,
            scripts,
            loaded: BTreeMap::new(),
            loading: HashSet::new(),
        }));
        lua.sandbox(true)
            .map_err(|e| format!("failed enabling Luau sandbox: {e}"))?;

        let init_table = load_module(&lua, &loader, "init")?;
        let init_tbl = into_table(init_table)?;
        let on_enable: Function = init_tbl
            .get("onEnable")
            .map_err(|e| format!("Simoder-Base init.onEnable missing: {e}"))?;
        on_enable
            .call::<()>(())
            .map_err(|e| format!("Simoder-Base init.onEnable failed: {e}"))?;
        lua.globals()
            .set("__simoder_base_exports", init_tbl)
            .map_err(|e| format!("failed storing base exports: {e}"))?;
        validate_base_service_contract(&lua)?;

        Ok(Self {
            lua: Arc::new(Mutex::new(lua)),
            runtime,
            backend,
            catalogs,
            _base_loader: loader,
            mod_loaders: Mutex::new(BTreeMap::new()),
            mod_lifecycles: Mutex::new(BTreeMap::new()),
            last_mod_tick: Mutex::new(None),
            reload_draft,
            engine_subscriptions,
            prop_host,
            interface_registry,
            staging,
        })
    }

    /// Execute one UI sync tick (`mods-ui.tick()`) followed by every sandboxed Luau mod's `onTick`.
    ///
    /// The two halves are isolated: a failing `Simoder-Base` UI tick is returned to the caller while
    /// mod lifecycle callbacks still run, and a failing mod callback is logged and never stops the
    /// remaining mods.
    pub fn tick_ui(&self) -> Result<(), String> {
        let lua = self.lua.lock();
        let ui = Self::call_mods_ui_method(&lua, "tick");
        self.tick_luau_mods(&lua);
        ui
    }

    /// Deliver queued host observations to the active Base VM on its serialized lane.
    #[cfg_attr(any(not(windows), test), allow(dead_code))]
    pub(crate) fn dispatch_engine_observations<'a>(
        &self,
        observations: impl IntoIterator<Item = &'a simoder_scripting::EngineEventPayload>,
    ) -> Vec<String> {
        if self.staging {
            return Vec::new();
        }
        let lua = self.lua.lock();
        let mut errors = Vec::new();
        let mut dropped = 0;
        for observation in observations {
            dropped += usize::from(!self.engine_subscriptions.enqueue(*observation));
        }
        if dropped > 0 {
            errors.push(format!(
                "engine event queue full: dropped {dropped} observations"
            ));
        }
        match self.engine_subscriptions.drain(&lua) {
            Ok(callback_errors) => errors.extend(callback_errors),
            Err(error) => errors.push(error.to_string()),
        }
        errors
    }

    /// Force `mods-ui.refresh()` so all active composed patches are re-committed to `IntegratedSimoderRuntime`.
    pub fn refresh_ui(&self) -> Result<(), String> {
        let lua = self.lua.lock();
        Self::call_mods_ui_method(&lua, "refresh")
    }

    fn call_mods_ui_method(lua: &Lua, method: &str) -> Result<(), String> {
        let exports: Table = lua
            .globals()
            .get("__simoder_base_exports")
            .map_err(|e| format!("missing __simoder_base_exports: {e}"))?;
        let services: Table = exports
            .get("services")
            .map_err(|e| format!("Simoder-Base services not started: {e}"))?;
        let mods_ui: Table = services
            .get("mods-ui")
            .map_err(|e| format!("Simoder-Base service 'mods-ui' missing: {e}"))?;
        let fn_ref: Function = mods_ui
            .get(method)
            .map_err(|e| format!("Simoder-Base mods-ui.{method} missing: {e}"))?;
        fn_ref
            .call::<Value>(())
            .map(|_| ())
            .map_err(|e| format!("Simoder-Base mods-ui.{method} failed: {e}"))
    }

    /// Call one `mods-ui` consent method with arguments and return
    /// its raw Luau result tuple (`requestConsent`/`consentStatus` return `value, err`).
    fn call_mods_ui_consent(
        lua: &Lua,
        method: &str,
        args: impl mlua::IntoLua,
    ) -> Result<MultiValue, String> {
        let exports: Table = lua
            .globals()
            .get("__simoder_base_exports")
            .map_err(|e| format!("missing __simoder_base_exports: {e}"))?;
        let services: Table = exports
            .get("services")
            .map_err(|e| format!("Simoder-Base services not started: {e}"))?;
        let mods_ui: Table = services
            .get("mods-ui")
            .map_err(|e| format!("Simoder-Base service 'mods-ui' missing: {e}"))?;
        let fn_ref: Function = mods_ui
            .get(method)
            .map_err(|e| format!("Simoder-Base mods-ui.{method} missing: {e}"))?;
        fn_ref
            .call::<MultiValue>(args)
            .map_err(|e| format!("Simoder-Base mods-ui.{method} failed: {e}"))
    }

    /// Evaluate a third-party Luau script binding it through `Simoder-Base`'s frozen mod facade (no `host.mods`).
    pub fn run_sandboxed_mod_script(
        &self,
        mod_id: &str,
        generation: u64,
        source: &str,
        entry_fn_name: &str,
    ) -> Result<(), String> {
        let lua = self.lua.lock();
        let loader =
            ModuleLoaderState::for_mod(BTreeMap::from([("init".into(), source.into())]), mod_id);
        let aliases = ScriptSymbolAliases::default();
        let lifecycle = self.initialize_mod(
            &lua,
            mod_id,
            mod_id,
            generation,
            &loader,
            "init",
            entry_fn_name,
            &aliases,
        )?;
        self.engine_subscriptions.finish(mod_id, generation, true);
        self.install_mod_lifecycle(&lua, mod_id, lifecycle);
        self.mod_loaders.lock().insert(mod_id.to_owned(), loader);
        Ok(())
    }

    /// Load a multi-file Luau mod from `mod_dir/scripts` with scoped `require`, `locs/*.toon`,
    /// and frozen mod facades (`ui`, `interfaces`, `windows`, `devTools`, `keybinds`, `i18n`, `uiActions`).
    pub fn run_sandboxed_mod_from_dir(
        &self,
        mod_id: &str,
        mod_name: &str,
        generation: u64,
        mod_dir: &Path,
        entry_key: &str,
        entry_fn_name: &str,
    ) -> Result<(), String> {
        let scripts = read_luau_scripts_tree(&mod_dir.join("scripts"))?;
        let lua = self.lua.lock();
        let loc = self.runtime.get_ui_observation().locale;
        if let Ok(cat) = load_mod_catalog(mod_id, mod_dir, &loc) {
            self.catalogs
                .lock()
                .insert(mod_id.to_string(), (mod_dir.to_path_buf(), loc, cat));
        }

        let mod_loader = ModuleLoaderState::for_mod(scripts, mod_id);
        mod_loader.lock().assets = crate::script_assets::load(mod_dir)?;
        let aliases = crate::prop_host::aliases::load_optional_script_symbol_aliases(mod_dir);
        let lifecycle = self.initialize_mod(
            &lua,
            mod_id,
            mod_name,
            generation,
            &mod_loader,
            entry_key,
            entry_fn_name,
            &aliases,
        )?;
        self.engine_subscriptions.finish(mod_id, generation, true);
        self.install_mod_lifecycle(&lua, mod_id, lifecycle);
        self.mod_loaders
            .lock()
            .insert(mod_id.to_owned(), mod_loader);
        Ok(())
    }

    /// Bind the same scoped API and module resolver at startup and on replacement.
    ///
    /// Returns the lifecycle callbacks captured from the entry table. The caller publishes them
    /// only after the generation is admitted, so a rejected candidate never keeps live hooks.
    #[allow(clippy::too_many_arguments)]
    fn initialize_mod(
        &self,
        lua: &Lua,
        mod_id: &str,
        mod_name: &str,
        generation: u64,
        loader: &Arc<Mutex<ModuleLoaderState>>,
        entry_key: &str,
        entry_fn_name: &str,
        aliases: &ScriptSymbolAliases,
    ) -> Result<LuauModLifecycle, String> {
        let api = self.build_mod_api_table(lua, mod_id, mod_name, generation, aliases)?;
        let assets = loader.lock().assets.clone();
        let facade = lua.create_table().map_err(|error| error.to_string())?;
        let images = assets.clone();
        let image = lua
            .create_function(move |_, path: String| Ok(images.images.get(&path).cloned()))
            .map_err(|error| error.to_string())?;
        facade
            .set("image", image)
            .map_err(|error| error.to_string())?;
        let toon = lua
            .create_function(move |lua, path: String| {
                let Some(json) = assets.documents.get(&path) else {
                    return Ok(Value::Nil);
                };
                let value: serde_json::Value =
                    serde_json::from_str(json).map_err(mlua::Error::external)?;
                simoder_scripting::json_to_lua_value(lua, &value)
            })
            .map_err(|error| error.to_string())?;
        facade
            .set("toon", toon)
            .map_err(|error| error.to_string())?;
        facade.set_readonly(true);
        api.set("assets", facade)
            .map_err(|error| error.to_string())?;
        api.set_readonly(true);
        self.engine_subscriptions.begin(mod_id, generation)?;
        if self.staging {
            Self::bound_candidate_execution(lua);
        }
        let result = (|| {
            let mod_table = into_table(load_module(lua, loader, entry_key)?)?;
            let entry: Function = mod_table
                .get(entry_fn_name)
                .map_err(|e| format!("mod '{mod_id}.{entry_fn_name}' missing: {e}"))?;
            entry
                .call::<()>(api)
                .map_err(|e| format!("mod '{mod_id}.{entry_fn_name}' error: {e}"))?;
            LuauModLifecycle::capture(lua, mod_id, generation, &mod_table)
        })();
        if self.staging {
            lua.remove_interrupt();
        }
        if result.is_err() {
            self.engine_subscriptions.finish(mod_id, generation, false);
            // A failed initializer must not leave live detours owned by a generation that never
            // became active.
            let _ = crate::hooks::global_hook_registry().uninstall_generation(mod_id, generation);
        }
        result
    }

    fn build_mod_api_table(
        &self,
        lua: &Lua,
        mod_id: &str,
        mod_name: &str,
        generation: u64,
        aliases: &ScriptSymbolAliases,
    ) -> Result<Table, String> {
        let exports: Table = lua
            .globals()
            .get("__simoder_base_exports")
            .map_err(|e| format!("missing exports: {e}"))?;
        let services: Table = exports
            .get("services")
            .map_err(|e| format!("missing services: {e}"))?;

        let for_mod_3 = |svc_name: &str| -> Result<Table, String> {
            let svc: Table = services
                .get(svc_name)
                .map_err(|e| format!("missing {svc_name}: {e}"))?;
            let f: Function = svc
                .get("forMod")
                .map_err(|e| format!("missing {svc_name}.forMod: {e}"))?;
            f.call((mod_id, generation))
                .map_err(|e| format!("{svc_name}.forMod failed: {e}"))
        };
        let for_mod_named = |svc_name: &str| -> Result<Table, String> {
            let svc: Table = services
                .get(svc_name)
                .map_err(|e| format!("missing {svc_name}: {e}"))?;
            let f: Function = svc
                .get("forMod")
                .map_err(|e| format!("missing {svc_name}.forMod: {e}"))?;
            f.call((mod_id, mod_name, generation))
                .map_err(|e| format!("{svc_name}.forMod failed: {e}"))
        };

        let mod_ui = for_mod_3("ui-manager")?;
        let mod_windows = for_mod_3("window-manager")?;
        let mod_interfaces = wrap_base_interfaces_facade(
            lua,
            for_mod_named("mod-interfaces")?,
            &self.interface_registry,
            mod_id,
            generation,
        )?;
        let mod_dev_tools = for_mod_named("dev-tools")?;

        let i18n_svc: Table = services
            .get("i18n")
            .map_err(|e| format!("missing i18n: {e}"))?;
        let i18n_for_mod: Function = i18n_svc
            .get("forMod")
            .map_err(|e| format!("missing i18n.forMod: {e}"))?;
        let mod_i18n: Table = i18n_for_mod
            .call(mod_id)
            .map_err(|e| format!("i18n.forMod failed: {e}"))?;

        let kb_api = lua.create_table().map_err(|e| e.to_string())?;
        let kb_backend = self.backend.clone();
        let kb_reload = self.reload_draft.clone();
        let kb_mod_id = mod_id.to_string();
        let kb_svc: Table = services
            .get("keybind-dispatcher")
            .map_err(|e| format!("missing keybind-dispatcher: {e}"))?;
        let kb_bind_fn: Function = kb_svc
            .get("register")
            .map_err(|e| format!("missing keybind-dispatcher.register: {e}"))?;
        let kb_bind_key = lua
            .create_registry_value(kb_bind_fn)
            .map_err(|e| e.to_string())?;
        kb_api
            .set(
                "register",
                lua.create_function(move |lua, (spec, handler): (Table, Option<Function>)| {
                    let action_id: String = spec.get("id")?;
                    let title: String = spec.get("title")?;
                    let description: String = spec.get("description").unwrap_or_default();
                    let context_raw: String =
                        spec.get("context").unwrap_or_else(|_| "global".to_string());
                    let default_raw: Option<String> = spec.get("defaultKey").ok();
                    let default_chord = match default_raw
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        Some(raw) => {
                            Some(simoder_mods::KeyChord::parse(raw).map_err(mlua::Error::runtime)?)
                        }
                        None => None,
                    };
                    let desc = simoder_mods::KeybindDescriptor {
                        owner_mod_id: kb_mod_id.clone(),
                        action_id: action_id.clone(),
                        title,
                        description,
                        context: simoder_mods::KeybindContext::parse(&context_raw)
                            .map_err(mlua::Error::runtime)?,
                        default_chord,
                    };
                    let full_id = if let Some(draft) = kb_reload.lock().as_mut() {
                        if draft.owner != kb_mod_id || draft.generation != generation {
                            return Err(mlua::Error::runtime("stale keybind owner during reload"));
                        }
                        let full_id = desc.canonical_id();
                        draft.keybinds.push(desc);
                        full_id
                    } else {
                        kb_backend
                            .register_keybind(desc)
                            .map_err(mlua::Error::runtime)?
                    };
                    if let Some(cb) = handler {
                        let bind_fn: Function = lua.registry_value(&kb_bind_key)?;
                        bind_fn.call::<()>((kb_mod_id.as_str(), action_id.as_str(), cb))?;
                    }
                    Ok(full_id)
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
        kb_api.set_readonly(true);

        let ui_actions_api =
            build_ui_actions_api(lua, &self.runtime, &self.reload_draft, mod_id, generation)?;

        let api = lua.create_table().map_err(|e| e.to_string())?;
        api.set("ui", mod_ui).map_err(|e| e.to_string())?;
        api.set("interfaces", mod_interfaces)
            .map_err(|e| e.to_string())?;
        api.set("windows", mod_windows).map_err(|e| e.to_string())?;
        api.set("devTools", mod_dev_tools)
            .map_err(|e| e.to_string())?;
        api.set("keybinds", kb_api).map_err(|e| e.to_string())?;
        api.set("i18n", mod_i18n).map_err(|e| e.to_string())?;
        api.set("uiActions", ui_actions_api)
            .map_err(|e| e.to_string())?;
        let engine = build_engine_api(
            lua,
            &self.engine_subscriptions,
            EngineOwner::Mod(mod_id.into(), generation),
            supports_engine_event,
            !self.staging,
            self.reload_draft.clone(),
        )
        .map_err(|e| e.to_string())?;
        api.set("engine", engine).map_err(|e| e.to_string())?;
        let hook_host = if self.staging {
            HookHost::Staging
        } else {
            HookHost::Live {
                draft: self.reload_draft.clone(),
                lua: Arc::downgrade(&self.lua),
            }
        };
        let hooks = build_hooks_api(lua, EngineOwner::Mod(mod_id.into(), generation), hook_host)
            .map_err(|e| e.to_string())?;
        api.set("hooks", hooks).map_err(|e| e.to_string())?;
        let time = build_time_api(lua).map_err(|e| e.to_string())?;
        api.set("time", time).map_err(|e| e.to_string())?;
        let renderer = build_renderer_api(
            lua,
            &EngineOwner::Mod(mod_id.into(), generation),
            Arc::clone(&self.engine_subscriptions),
        )
        .map_err(|e| e.to_string())?;
        api.set("renderer", renderer).map_err(|e| e.to_string())?;
        let settings = build_settings_api(
            lua,
            &EngineOwner::Mod(mod_id.into(), generation),
            Arc::clone(&self.engine_subscriptions),
        )
        .map_err(|e| e.to_string())?;
        api.set("settings", settings).map_err(|e| e.to_string())?;
        let props = build_props_api(
            lua,
            &EngineOwner::Mod(mod_id.into(), generation),
            Arc::clone(&self.engine_subscriptions),
            Arc::clone(&self.prop_host),
            Arc::clone(&self.runtime),
            aliases,
            self.reload_draft.clone(),
        )
        .map_err(|e| e.to_string())?;
        api.set("props", props).map_err(|e| e.to_string())?;
        let symbols = build_symbols_api(lua).map_err(|e| e.to_string())?;
        api.set("symbols", symbols).map_err(|e| e.to_string())?;
        Ok(api)
    }

    /// Invoke a registered Luau keybind callback for `(mod_id, action_id)`.
    pub fn dispatch_keybind(&self, mod_id: &str, action_id: &str) -> bool {
        let lua = self.lua.lock();
        if let Ok(exports) = lua.globals().get::<Table>("__simoder_base_exports")
            && let Ok(services) = exports.get::<Table>("services")
            && let Ok(disp) = services.get::<Table>("keybind-dispatcher")
            && let Ok(f) = disp.get::<Function>("dispatch")
        {
            return f.call::<bool>((mod_id, action_id)).unwrap_or(false);
        }
        false
    }

    /// Revoke all UI patches, windows, devTools, interfaces, keybinds, and game flags owned by `mod_id`.
    ///
    /// The mod's `onDisable()` runs first, while its capabilities are still live: a mod that owns a
    /// region environment can only clear its selection through the same frozen `api.engine` table.
    pub fn revoke_mod_in_base(&self, mod_id: &str) {
        let lua = self.lua.lock();
        if let Some(lifecycle) = self.mod_lifecycles.lock().remove(mod_id) {
            let _disable_guard = prop_bindings::begin_mod_disable(mod_id, lifecycle.generation());
            lifecycle.run_on_disable(&lua, mod_id);
        }
        self.prop_host.clear_owner_script_overrides(mod_id);
        self.engine_subscriptions.revoke(mod_id);
        let _ = crate::region_engine::global_region_registry().unregister_owner_profiles(mod_id);
        // Unloading a mod must remove every detour it installed; the registry owns the teardown so
        // no trampoline survives a disable.
        let _ = crate::hooks::global_hook_registry().uninstall_owner(mod_id);
        self.runtime.revoke_mod_ui_actions(mod_id);
        self.retire_owner_interfaces(mod_id);
        self.runtime.close_mod_app_windows(mod_id);
        self.catalogs.lock().remove(mod_id);
        if let Ok(exports) = lua.globals().get::<Table>("__simoder_base_exports")
            && let Ok(services) = exports.get::<Table>("services")
        {
            for svc_name in [
                "ui-manager",
                "window-manager",
                "dev-tools",
                "mod-interfaces",
                "keybind-dispatcher",
            ] {
                if let Ok(svc) = services.get::<Table>(svc_name)
                    && let Ok(revoke) = svc.get::<Function>("revokeMod")
                {
                    let _ = revoke.call::<()>(mod_id);
                }
            }
        }
        self.mod_loaders.lock().remove(mod_id);
    }

    /// Invoke every mod's `onDisable()` and then `exports.onDisable()` during clean shutdown.
    pub fn shutdown(&self) {
        let lua = self.lua.lock();
        let interface_owners: Vec<String> = self.mod_loaders.lock().keys().cloned().collect();
        let lifecycles = std::mem::take(&mut *self.mod_lifecycles.lock());
        let mut owners = Vec::with_capacity(lifecycles.len());
        for (mod_id, lifecycle) in lifecycles {
            owners.push(mod_id.clone());
            let _disable_guard = prop_bindings::begin_mod_disable(&mod_id, lifecycle.generation());
            lifecycle.run_on_disable(&lua, &mod_id);
            let _ = crate::hooks::global_hook_registry().uninstall_owner(&mod_id);
        }
        for mod_id in owners {
            self.prop_host.clear_owner_script_overrides(&mod_id);
        }
        if let Ok(exports) = lua.globals().get::<Table>("__simoder_base_exports")
            && let Ok(on_disable) = exports.get::<Function>("onDisable")
        {
            let _ = on_disable.call::<()>(());
        }
        for owner in interface_owners {
            self.retire_owner_interfaces(&owner);
        }
    }

    /// Remove every shared-registry interface entry owned by `mod_id` across generations.
    fn retire_owner_interfaces(&self, mod_id: &str) {
        if let Some(registry) = &self.interface_registry {
            registry.lock().retire_owner(mod_id);
        }
    }

    /// Remove and return the shared-registry interface entries of `mod_id` for reload rollback.
    fn take_owner_interfaces(&self, mod_id: &str) -> Vec<simoder_scripting::InterfaceDescriptor> {
        self.interface_registry
            .as_ref()
            .map(|registry| registry.lock().take_owner(mod_id))
            .unwrap_or_default()
    }

    /// Restore the previous shared-registry interface entries after a rejected reload.
    fn restore_owner_interfaces(&self, descriptors: Vec<simoder_scripting::InterfaceDescriptor>) {
        if let Some(registry) = &self.interface_registry {
            registry.lock().restore(descriptors);
        }
    }

    /// Resolve a `Simoder-Base` Luau `api.interfaces` entry for external JS/TS callers.
    pub fn resolve_luau_interface(
        &self,
        target_mod_id: &str,
        name: &str,
        min_version: Option<u32>,
    ) -> Option<simoder_scripting::InterfaceDescriptor> {
        if let Some(registry) = &self.interface_registry {
            let guard = registry.lock();
            if let Ok(desc) = guard.resolve(target_mod_id, name, min_version) {
                return Some(desc);
            }
            if let Ok(desc) = guard.resolve(
                target_mod_id,
                simoder_scripting::DEFAULT_INTERFACE_NAME,
                min_version,
            ) {
                return Some(desc);
            }
        }
        let lua = self.lua.lock();
        let exports = lua.globals().get::<Table>("__simoder_base_exports").ok()?;
        let services = exports.get::<Table>("services").ok()?;
        let svc = services.get::<Table>("mod-interfaces").ok()?;
        let get_fn = svc.get::<Function>("get").ok()?;
        let iface: Option<Table> = get_fn.call((target_mod_id, name, min_version)).ok()?;
        let iface = iface?;
        let mut methods = std::collections::BTreeSet::new();
        for pair in iface.pairs::<String, Value>().flatten() {
            if matches!(pair.1, Value::Function(_)) {
                methods.insert(pair.0);
            }
        }
        if methods.is_empty() {
            return None;
        }
        let gen_id = simoder_scripting::VmGeneration::new(1).ok()?;
        let owner = simoder_scripting::ModIdentity::new(target_mod_id, gen_id).ok()?;
        Some(simoder_scripting::InterfaceDescriptor {
            owner,
            name: name.to_owned(),
            version: min_version.unwrap_or(1),
            methods,
        })
    }

    /// Synchronously invoke a `Simoder-Base` Luau `api.interfaces` method from JS/TS.
    pub fn call_luau_interface(
        &self,
        target_mod_id: &str,
        name: &str,
        method: &str,
        args: Vec<simoder_scripting::HookValue>,
    ) -> Result<simoder_scripting::HookValue, simoder_scripting::ScriptError> {
        use mlua::LuaSerdeExt as _;
        let lua = self.lua.lock();
        let exports = lua
            .globals()
            .get::<Table>("__simoder_base_exports")
            .map_err(|e| simoder_scripting::ScriptError::InvocationFailed(e.to_string()))?;
        let services = exports
            .get::<Table>("services")
            .map_err(|e| simoder_scripting::ScriptError::InvocationFailed(e.to_string()))?;
        let svc = services
            .get::<Table>("mod-interfaces")
            .map_err(|e| simoder_scripting::ScriptError::InvocationFailed(e.to_string()))?;
        let get_fn = svc
            .get::<Function>("get")
            .map_err(|e| simoder_scripting::ScriptError::InvocationFailed(e.to_string()))?;
        let iface: Option<Table> = get_fn
            .call((target_mod_id, name))
            .map_err(|e| simoder_scripting::ScriptError::InvocationFailed(e.to_string()))?;
        let iface = iface.ok_or_else(|| {
            simoder_scripting::ScriptError::StaleHandle(format!(
                "Luau interface '{target_mod_id}:{name}' is not registered"
            ))
        })?;
        let func: Function = iface.get(method).map_err(|e| {
            simoder_scripting::ScriptError::InvocationFailed(format!(
                "Luau interface '{target_mod_id}:{name}.{method}' not found: {e}"
            ))
        })?;
        let mut mv = mlua::MultiValue::with_capacity(args.len());
        for arg in args {
            match arg {
                simoder_scripting::HookValue::Data(json) => {
                    let val = lua.to_value(&json).map_err(|e| {
                        simoder_scripting::ScriptError::UnsupportedValue(e.to_string())
                    })?;
                    mv.push_back(val);
                }
                simoder_scripting::HookValue::Proxy(_) => {
                    return Err(simoder_scripting::ScriptError::UnsupportedValue(
                        "mutable proxies into Simoder-Base Luau interfaces are not supported yet"
                            .into(),
                    ));
                }
            }
        }
        let ret: Value = func
            .call(mv)
            .map_err(|e| simoder_scripting::ScriptError::InvocationFailed(e.to_string()))?;
        if matches!(ret, Value::Nil) {
            return Ok(simoder_scripting::HookValue::nil());
        }
        let json: serde_json::Value = lua
            .from_value(ret)
            .map_err(|e| simoder_scripting::ScriptError::UnsupportedValue(e.to_string()))?;
        Ok(simoder_scripting::HookValue::Data(json))
    }
}

/// Validate a generic UI action identifier shape (`[A-Za-z0-9_.:-]{1,64}`).
///
/// Action identifiers are an opaque Base-owned vocabulary; the host enforces only this syntactic
/// allowlist through the single scripting-crate validator and never interprets a specific
/// identifier.
pub(crate) fn is_valid_ui_action_id(action_id: &str) -> bool {
    simoder_scripting::valid_ui_action_id(action_id)
}

/// Build the frozen per-mod `api.uiActions` table (generic owner-bound UI action requests).
///
/// `set(actionId, enabled)` records or withdraws one request; `get(actionId)` reads the
/// effective aggregate state across active mods. During a staged reload, requests are written to
/// the draft and committed atomically on publication.
fn build_ui_actions_api(
    lua: &Lua,
    runtime: &Arc<dyn UiStateHost>,
    reload_draft: &ReloadDraftSlot,
    mod_id: &str,
    generation: u64,
) -> Result<Table, String> {
    let api = lua.create_table().map_err(|e| e.to_string())?;
    api.set("version", 1u32).map_err(|e| e.to_string())?;
    let rt_set = Arc::clone(runtime);
    let draft_set = reload_draft.clone();
    let set_mod_id = mod_id.to_owned();
    api.set(
        "set",
        lua.create_function(move |_, (action_id, enabled): (String, bool)| {
            if !is_valid_ui_action_id(&action_id) {
                return Err(mlua::Error::runtime(format!(
                    "invalid UI action id '{action_id}': expected 1..={} characters from [A-Za-z0-9_.:-]",
                    simoder_scripting::MAX_UI_ACTION_ID_BYTES
                )));
            }
            if let Some(draft) = draft_set.lock().as_mut() {
                if draft.owner != set_mod_id || draft.generation != generation {
                    return Err(mlua::Error::runtime(
                        "stale UI action owner during reload",
                    ));
                }
                if enabled {
                    draft.ui_actions.insert(action_id, true);
                } else {
                    draft.ui_actions.remove(&action_id);
                }
            } else {
                rt_set.set_mod_ui_action(&set_mod_id, &action_id, enabled);
            }
            Ok(())
        })
        .map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    let rt_get = Arc::clone(runtime);
    api.set(
        "get",
        lua.create_function(move |_, action_id: String| {
            Ok(rt_get
                .ui_actions()
                .get(&action_id)
                .copied()
                .unwrap_or(false))
        })
        .map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    api.set_readonly(true);
    Ok(api)
}

/// Wrap one mod's Base `api.interfaces` facade so every export is mirrored into the single
/// authoritative host interface registry.
///
/// Base keeps local method bodies and waiter/notification semantics; metadata (owner, name,
/// version, methods) becomes host-registry state shared with standalone Luau/JS/TS VMs. Unnamed
/// legacy exports are registered under [`simoder_scripting::DEFAULT_INTERFACE_NAME`].
fn wrap_base_interfaces_facade(
    lua: &Lua,
    base: Table,
    registry: &Option<Arc<Mutex<simoder_scripting::InterfaceRegistry>>>,
    mod_id: &str,
    generation: u64,
) -> Result<Table, String> {
    let wrapped = lua.create_table().map_err(|e| e.to_string())?;
    for pair in base.pairs::<Value, Value>() {
        let (key, value) = pair.map_err(|e| e.to_string())?;
        let is_export = matches!(
            &key,
            Value::String(name) if name.to_str().is_ok_and(|text| text == "export")
        );
        if !is_export {
            wrapped.set(key, value).map_err(|e| e.to_string())?;
        }
    }
    let base_export: Function = base.get("export").map_err(|e| e.to_string())?;
    let registry = registry.clone();
    let owner_mod_id = mod_id.to_owned();
    let export = lua
        .create_function(move |_, (methods, options): (Table, Option<Table>)| {
            let mut method_names = Vec::new();
            for pair in methods.pairs::<Value, Value>() {
                let (key, value) = pair?;
                if let Value::String(name) = key
                    && matches!(value, Value::Function(_))
                {
                    method_names.push(name.to_str()?.to_string());
                }
            }
            let name = options
                .as_ref()
                .and_then(|table| table.get::<Option<String>>("name").ok().flatten())
                .unwrap_or_else(|| simoder_scripting::DEFAULT_INTERFACE_NAME.to_owned());
            let version = options
                .as_ref()
                .and_then(|table| table.get::<Option<u32>>("version").ok().flatten())
                .unwrap_or(1);
            let result = base_export.call::<Value>((methods, options))?;
            // A legacy export with no callable methods stays Base-local (the frozen proxy would
            // be empty); the host registry requires at least one non-empty method.
            if !method_names.is_empty()
                && let Some(registry) = &registry
            {
                let generation = simoder_scripting::VmGeneration::new(generation)
                    .map_err(mlua::Error::external)?;
                let owner = simoder_scripting::ModIdentity::new(owner_mod_id.clone(), generation)
                    .map_err(mlua::Error::external)?;
                registry
                    .lock()
                    .upsert(owner, &name, version, method_names)
                    .map_err(mlua::Error::external)?;
            }
            Ok(result)
        })
        .map_err(|e| e.to_string())?;
    wrapped.set("export", export).map_err(|e| e.to_string())?;
    wrapped.set_readonly(true);
    Ok(wrapped)
}

impl Drop for BaseRuntimeHost {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn into_table(val: Value) -> Result<Table, String> {
    match val {
        Value::Table(t) => Ok(t),
        other => Err(format!("expected table module return, found {other:?}")),
    }
}

/// Read the module tree used by the Base host and script candidate validator.
pub(crate) fn read_luau_scripts_tree(
    scripts_dir: &Path,
) -> Result<BTreeMap<String, String>, String> {
    let meta = fs::symlink_metadata(scripts_dir).map_err(|e| {
        format!(
            "Simoder-Base scripts directory unavailable '{}': {e}",
            scripts_dir.display()
        )
    })?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(format!(
            "Simoder-Base scripts path '{}' is invalid or a symlink",
            scripts_dir.display()
        ));
    }

    let mut out = BTreeMap::new();
    for entry in WalkDir::new(scripts_dir).follow_links(false) {
        let entry = entry.map_err(|e| format!("walkdir error under scripts: {e}"))?;
        if entry.file_type().is_symlink() {
            return Err(format!(
                "rejected symlink inside Simoder-Base scripts: '{}'",
                entry.path().display()
            ));
        }
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("luau") {
            continue;
        }
        let rel = path
            .strip_prefix(scripts_dir)
            .map_err(|e| format!("failed normalizing script path: {e}"))?;
        let key = rel.with_extension("").to_string_lossy().replace('\\', "/");
        let text = fs::read_to_string(path)
            .map_err(|e| format!("failed reading '{}': {e}", path.display()))?;
        out.insert(key, text);
    }
    Ok(out)
}

fn resolve_require_path(caller_key: Option<&str>, request: &str) -> Result<String, String> {
    let normalized = request.trim().replace('\\', "/");
    let unaliased = normalized
        .strip_prefix("@simoder.base/")
        .or_else(|| normalized.strip_prefix("@self/"))
        .unwrap_or(&normalized);
    let stripped = unaliased.strip_suffix(".luau").unwrap_or(unaliased);
    let mut parts: Vec<String> = Vec::new();

    if stripped.starts_with("./") || stripped.starts_with("../") {
        if let Some(caller) = caller_key {
            let mut caller_segs: Vec<&str> = caller.split('/').collect();
            caller_segs.pop();
            parts.extend(caller_segs.into_iter().map(str::to_string));
        }
        for seg in stripped.split('/') {
            match seg {
                "" | "." => {}
                ".." => {
                    if parts.pop().is_none() {
                        return Err(format!("require path escapes scripts root: '{request}'"));
                    }
                }
                name => parts.push(name.to_string()),
            }
        }
    } else {
        for seg in stripped.split('/') {
            if seg.is_empty() || seg == "." || seg == ".." {
                return Err(format!("invalid non-relative require path: '{request}'"));
            }
            parts.push(seg.to_string());
        }
    }

    if parts.is_empty() {
        return Err(format!("empty require path: '{request}'"));
    }
    Ok(parts.join("/"))
}

/// Render one Luau value for `print` without invoking a `__tostring` metatable.
///
/// The value arrives from an untrusted module, so only primitives are rendered exactly; any other
/// type falls back to its debug representation.
fn lua_printable(value: &Value) -> String {
    match value {
        Value::Nil => "nil".to_owned(),
        Value::Boolean(flag) => flag.to_string(),
        Value::Integer(number) => number.to_string(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => text
            .to_str()
            .map_or_else(|_| String::new(), |text| text.to_string()),
        other => format!("{other:?}"),
    }
}

fn load_module(
    lua: &Lua,
    state: &Arc<Mutex<ModuleLoaderState>>,
    key: &str,
) -> Result<Value, String> {
    if let Some(cached) = state.lock().loaded.get(key) {
        return Ok(cached.clone());
    }
    let (source, trusted_base, log_owner) = {
        let mut st = state.lock();
        if st.loading.contains(key) {
            return Err(format!("cyclic require detected for '{key}'"));
        }
        let Some(src) = st.scripts.get(key).cloned() else {
            return Err(format!("module '{key}' not found in Simoder-Base scripts"));
        };
        st.loading.insert(key.to_string());
        (src, st.trusted_base, st.log_owner.clone())
    };

    let result = (|| {
        let environment = lua.create_table()?;
        if trusted_base {
            let fallback = lua.create_table()?;
            fallback.set("__index", lua.globals())?;
            fallback.set_readonly(true);
            environment.set_metatable(Some(fallback))?;
        } else {
            // Only copy public sandbox primitives. The shared VM also hosts Base's private capabilities.
            let globals = lua.globals();
            for name in [
                "_VERSION",
                "assert",
                "bit32",
                "buffer",
                "coroutine",
                "error",
                "gcinfo",
                "getmetatable",
                "ipairs",
                "math",
                "next",
                "os",
                "pairs",
                "pcall",
                "print",
                "rawequal",
                "rawget",
                "rawlen",
                "rawset",
                "select",
                "setmetatable",
                "string",
                "table",
                "tonumber",
                "tostring",
                "type",
                "typeof",
                "unpack",
                "utf8",
                "vector",
                "xpcall",
            ] {
                environment.raw_set(name, globals.get::<Value>(name)?)?;
            }
            environment.raw_set("_G", environment.clone())?;
            // A sandboxed mod has no console and cannot write `simoder/logs`; the isolated script
            // VM already forwards `print` to the attributed mod log, so both Luau hosts agree.
            if let Some(owner) = log_owner {
                environment.raw_set(
                    "print",
                    lua.create_function(move |_, args: mlua::MultiValue| {
                        let mut message = String::new();
                        for value in args {
                            if !message.is_empty() {
                                message.push('\t');
                            }
                            message.push_str(&lua_printable(&value));
                        }
                        log_printed_line(&owner, &message);
                        Ok(())
                    })?,
                )?;
            }
        }
        let caller = key.to_owned();
        let resolver = Arc::downgrade(state);
        environment.set(
            "require",
            lua.create_function(move |lua, request: String| {
                let resolver = resolver
                    .upgrade()
                    .ok_or_else(|| mlua::Error::runtime("module generation retired"))?;
                let requested =
                    resolve_require_path(Some(&caller), &request).map_err(mlua::Error::runtime)?;
                load_module(lua, &resolver, &requested).map_err(mlua::Error::runtime)
            })?,
        )?;
        environment.set_readonly(true);
        lua.load(&source)
            .set_name(format!("@{key}.luau"))
            .set_environment(environment)
            .eval::<Value>()
    })();

    let mut st = state.lock();
    st.loading.remove(key);
    let val = result.map_err(|e| format!("error loading '{key}.luau': {e}"))?;
    st.loaded.insert(key.to_string(), val.clone());
    Ok(val)
}

/// Host bridge from the authoritative core consent state to the Simoder-Base modal
/// (`mods-ui.requestConsent`/`consentStatus`/`revokeConsents`).
impl crate::consent::BaseConsentPrompt for BaseRuntimeHost {
    fn open(&self, spec: &crate::consent::ConsentSpec) -> Result<String, String> {
        use mlua::LuaSerdeExt as _;
        let lua = self.lua.lock();
        let request = serde_json::json!({
            "action": spec.action.as_str(),
            "regionId": spec.region_id,
            "cityId": spec.city_id,
            "cityUid": spec.city_uid,
            "regionName": spec.region_name,
            "cityName": spec.city_name,
            "requester": spec.requester,
            "reason": spec.reason,
            "timeoutSeconds": spec.timeout_seconds,
        });
        let args = lua
            .to_value(&request)
            .map_err(|e| format!("consent prompt arguments could not be encoded: {e}"))?;
        let mut values = Self::call_mods_ui_consent(&lua, "requestConsent", args)?;
        let first = values.pop_front();
        let second = values.pop_front();
        match first {
            Some(Value::String(id)) => match id.to_str() {
                Ok(id) if !id.is_empty() => Ok(id.to_owned()),
                _ => Err("Simoder-Base returned an invalid consent id".to_owned()),
            },
            Some(Value::Nil) | None => {
                let detail = match second {
                    Some(Value::String(message)) => message
                        .to_str()
                        .map(|m| m.to_owned())
                        .unwrap_or_else(|_| "unknown error".to_owned()),
                    _ => "unknown error".to_owned(),
                };
                Err(format!("Simoder-Base refused the consent prompt: {detail}"))
            }
            _ => Err("Simoder-Base returned an unexpected consent prompt result".to_owned()),
        }
    }

    fn poll(&self, base_consent_id: &str) -> Result<crate::consent::BridgeState, String> {
        use crate::consent::BridgeState;
        let lua = self.lua.lock();
        let mut values = Self::call_mods_ui_consent(&lua, "consentStatus", base_consent_id)?;
        let Some(Value::Table(receipt)) = values.pop_front() else {
            // `nil, err` (unknown id after a Base reload) → the core deadline stays authoritative.
            return Ok(BridgeState::Unknown);
        };
        let state: Option<String> = receipt.get::<Option<String>>("state").ok().flatten();
        let scope: Option<String> = receipt.get::<Option<String>>("scope").ok().flatten();
        Ok(match state.as_deref() {
            Some("pending") => BridgeState::Pending,
            Some("allowed") if scope.as_deref() == Some("region-session") => {
                BridgeState::AllowedRegion
            }
            Some("allowed") => BridgeState::Allowed,
            Some("denied") => BridgeState::Denied,
            Some("timeout") => BridgeState::Timeout,
            Some("revoked") => BridgeState::Revoked,
            Some("consumed") => BridgeState::Consumed,
            _ => BridgeState::Unknown,
        })
    }

    fn revoke(&self, reason: &str) -> Result<(), String> {
        let lua = self.lua.lock();
        Self::call_mods_ui_consent(&lua, "revokeConsents", reason)?;
        Ok(())
    }
}

#[cfg(test)]
mod module_generation_tests {
    use super::*;

    /// A failing initializer can write to its draft host without touching active state.
    #[cfg(windows)]
    #[test]
    fn stages_luau_with_detached_effects() {
        let package = tempfile::tempdir().unwrap();
        let base = package.path().join("base");
        let base_scripts = base.join("scripts");
        std::fs::create_dir_all(&base_scripts).unwrap();
        std::fs::write(
            base_scripts.join("init.luau"),
            r#"
local host = __simoder_base
assert(host.net == nil and host.system == nil)
assert(type(host.renderer) == "table" and table.isfrozen(host.renderer))
assert(host.windows.invokeDevUi("owner", "window", "inspector", "show") == "unavailable")
local function service()
    return {
        forMod = function()
            return { export = function() return true end }
        end,
        get = function() return nil end,
        beginReload = function() return function() end end,
        revokeMod = function() end,
        stageReloadPatches = function() end,
    }
end
return {
    onEnable = function() end,
    services = {
        ["ui-manager"] = service(),
        ["window-manager"] = service(),
        ["mod-interfaces"] = service(),
        ["dev-tools"] = service(),
        ["i18n"] = service(),
        ["keybind-dispatcher"] = {
            register = function() end,
            dispatch = function() return false end,
            beginReload = function() return function() end end,
            revokeMod = function() end,
        },
        ["mods-ui"] = {
            tick = function() end,
            refresh = function() end,
            requestConsent = function() return nil, "unavailable" end,
            consentStatus = function() return nil end,
            revokeConsents = function() end,
        },
    },
}
"#,
        )
        .unwrap();
        let root = package.path().join("mod");
        let scripts = root.join("scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        let entry = scripts.join("init.luau");
        let stage = || {
            BaseRuntimeHost::stage_mod_for_reload(
                &base,
                &root,
                "test.luau",
                &entry,
                UiViewObservation::default(),
            )
        };
        std::fs::write(&entry, r#"
return { onEnable = function(api)
    assert(api.engine.version == 1 and table.isfrozen(api.engine))
    assert(#api.engine.events() == 0)
    assert(type(api.renderer) == "table" and table.isfrozen(api.renderer) and api.renderer.version == 1)
    local rs, re = api.renderer.status()
    assert(rs == nil and type(re) == "string" and string.find(re, "renderer.shader") ~= nil)
    assert(__simoder_base == nil)
    api.uiActions.set("intro.skip", true)
end }
"#).unwrap();
        stage().unwrap();
        std::fs::write(
            &entry,
            r#"
return { onEnable = function(api)
    api.uiActions.set("intro.skip", true)
    error("initializer rejected")
end }
"#,
        )
        .unwrap();
        let error = stage().unwrap_err();
        assert!(error.contains("initializer rejected"), "{error}");
    }

    /// Resolve a lazy relative import against the function's original generation.
    #[test]
    fn callback_resolves_its_own_modules_after_a_second_generation_loads() {
        let lua = Lua::new();
        let generation = |value: &str| {
            Arc::new(Mutex::new(ModuleLoaderState {
                assets: Default::default(),
                trusted_base: false,
                log_owner: Some("test.generation".into()),
                scripts: BTreeMap::from([
                    (
                        "ui/init".into(),
                        "return function() return require('./value') end".into(),
                    ),
                    ("ui/value".into(), format!("return '{value}'")),
                ]),
                loaded: BTreeMap::new(),
                loading: HashSet::new(),
            }))
        };
        let first = generation("first");
        let second = generation("second");
        let Value::Function(old) = load_module(&lua, &first, "ui/init").unwrap() else {
            panic!("expected function")
        };
        let Value::Function(new) = load_module(&lua, &second, "ui/init").unwrap() else {
            panic!("expected function")
        };
        assert_eq!(new.call::<String>(()).unwrap(), "second");
        assert_eq!(old.call::<String>(()).unwrap(), "first");
        drop(first);
        assert!(old.call::<String>(()).is_err());
    }
}

#[cfg(test)]
#[path = "mods_refresh_tests.rs"]
mod mods_refresh_tests;

#[cfg(test)]
#[path = "prop_bindings_tests.rs"]
mod prop_bindings_tests;

#[cfg(test)]
#[path = "prop_instance_tests.rs"]
mod prop_instance_tests;

#[cfg(test)]
#[path = "prop_instance_ts_tests.rs"]
mod prop_instance_ts_tests;

#[cfg(test)]
#[path = "symbol_dictionary_tests.rs"]
mod symbol_dictionary_tests;
