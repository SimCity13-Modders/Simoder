#![forbid(unsafe_code)]

//! Owning-thread UI synchronization, `Simoder-Base` host lifecycle, hot-reload,
//! sandboxed third-party Luau mod loading, and `EAWebKit` patch dispatch.

use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use simoder_core::{LogLevel, LogSourceType};
use simoder_mods::{
    DEBUG_TOOL_RESOURCE_OWNER, DEBUG_TOOLS, KeybindDescriptor, KeybindSnapshotEntry, PROP_TYPE_ID,
    RESERVED_BASE_MOD_ID, TOOL_GROUP, build_retail_debug_tool_resources,
};

use crate::base_bridge::{BaseRuntimeHost, ModsActionBackend, UiStateHost};
use crate::base_hot_reload::{
    BaseHotReloadState, ScriptFingerprint, ScriptModChanges, is_javascript_code_edit,
    javascript_definition, javascript_limits, validate_script_candidate,
};
use crate::base_ui_js_host::BaseUiQuickJsHost;
use crate::eawebkit_bridge::{
    eval_active_view_script, execute_eawebkit_packet, is_eawebkit_bridge_ready,
};
use crate::luau_mod_enable;
use crate::proxy_ffi::global_simoder_runtime;
use crate::region_engine::activation::{CityScopeSource, adopt_load_dispatch_decision};
use crate::region_engine::claim_ratings::{ClaimOverlayPayload, global_claim_ratings};
use crate::region_engine::map_icon_scale::MapIconTiming;
use crate::region_engine::region_template_refresh::{
    REGION_TEMPLATE_REFRESH_SCRIPT, RegionTemplateRefreshOutcome, RegionTemplateRefreshState,
    parse_region_template_refresh_reply,
};
use crate::region_engine::{
    CityEnvironmentDecision, DeclaredEnvironment, EnvironmentAdoption, EnvironmentSource,
    adopt_city_environment, adopt_decided_environment, clear_city_scope, decide_city_environment,
    global_region_registry,
    save_environments::{
        ObservedCity, SaveEnvironmentOutcome, SaveFileFailure, SaveScope, ScanLimit,
        adoption_scope, scan_city_environments, scan_region_environments,
    },
    save_root::simcity_save_root,
};
use crate::resource_bridge::{
    drain_retired_databases_on_game_thread, is_resource_bridge_ready,
    sync_declared_region_packages, sync_in_memory_raw_resources,
};
use crate::runtime::{IntegratedSimoderRuntime, ModsUiSnapshot};
use crate::script_scanner::start_script_scan;
use crate::typescript_build::TypeScriptBuild;
use crate::ui_patch_host::{
    CityReadinessObservation, GameAssetsRequest, applicator_body, build_game_css_raw,
    build_sync_packet_raw, parse_sync_reply, prepare_native_ui,
};
use crate::win32_console::unix_time_ms;
use crate::win32_loader::{LOADER_STOPPING, emit_log, try_attach_eawebkit_debuglog_hook};
use crate::win32_native::{
    approve_and_load_native_mod, deny_native_mod, refresh_native_candidates, revoke_native_mod,
};
use crate::win32_script_runtime::{
    init_cross_mod_bridge, publish_javascript, remove_javascript, replace_javascript,
    tick_javascript,
};
use crate::win32_window_dispatch::set_modal_overlay_active;

static EAWEBKIT_VIEW_SEEN: AtomicBool = AtomicBool::new(false);
static LAST_HOT_RELOAD_POLL_MS: AtomicU64 = AtomicU64::new(0);
static BASE_HOST_SLOT: OnceLock<Mutex<Option<BaseRuntimeHost>>> = OnceLock::new();
static BASE_JS_UI_HOST_SLOT: OnceLock<Mutex<Option<BaseUiQuickJsHost>>> = OnceLock::new();
static BASE_HOT_RELOAD: OnceLock<Mutex<Option<BaseHotReloadState>>> = OnceLock::new();
static ACTIVE_LUAU_MODS: OnceLock<Mutex<BTreeMap<String, u64>>> = OnceLock::new();
static LUAU_MODS_DIRTY: AtomicBool = AtomicBool::new(true);
static NEXT_LUAU_GENERATION: AtomicU64 = AtomicU64::new(1);
static PENDING_UI_SOUNDS: OnceLock<Mutex<VecDeque<u32>>> = OnceLock::new();

pub(crate) fn enqueue_ui_sound(sound_id: u32) {
    if sound_id == 0 {
        return;
    }
    let q = PENDING_UI_SOUNDS.get_or_init(|| Mutex::new(VecDeque::with_capacity(16)));
    let mut guard = q.lock();
    if guard.len() >= 16 {
        guard.pop_front();
    }
    guard.push_back(sound_id);
}

fn drain_ui_sounds() -> Vec<u32> {
    let Some(q) = PENDING_UI_SOUNDS.get() else {
        return Vec::new();
    };
    q.lock().drain(..).collect()
}
struct ScriptModPoll {
    hot_reload: bool,
    changes: BTreeMap<String, WatchedScriptMod>,
}

/// Track the active package revision separately from source file edits.
struct WatchedScriptMod {
    path: PathBuf,
    revision: simoder_mods::ModFingerprint,
    is_javascript: bool,
    language: String,
    last_error: Option<String>,
    changes: ScriptModChanges,
    build: Option<(TypeScriptBuild, ScriptFingerprint)>,
    retry_typescript: bool,
    initial_scan: bool,
    scan: Option<Receiver<Result<ScriptFingerprint, String>>>,
}

const MAX_ACTIVE_TYPESCRIPT_BUILDS: usize = 2;

static SCRIPT_MOD_CHANGES: Mutex<Option<ScriptModPoll>> = Mutex::new(None);

/// @summary Observe script build progress separately from package enablement and active VMs.
pub(crate) fn script_reload_statuses() -> Vec<serde_json::Value> {
    let guard = SCRIPT_MOD_CHANGES.lock();
    guard
        .as_ref()
        .map(|watcher| {
            watcher.changes.iter().filter(|(_, status)| status.is_javascript).map(|(id, status)| {
        serde_json::json!({
            "modId": id,
            "language": status.language,
            "pending": status.initial_scan || status.build.is_some() || status.retry_typescript,
            "lastError": status.last_error,
        })
    }).collect()
        })
        .unwrap_or_default()
}

pub(crate) fn base_host_slot() -> &'static Mutex<Option<BaseRuntimeHost>> {
    BASE_HOST_SLOT.get_or_init(|| Mutex::new(None))
}

fn base_js_ui_host_slot() -> &'static Mutex<Option<BaseUiQuickJsHost>> {
    BASE_JS_UI_HOST_SLOT.get_or_init(|| Mutex::new(None))
}

fn base_hot_reload_slot() -> &'static Mutex<Option<BaseHotReloadState>> {
    BASE_HOT_RELOAD.get_or_init(|| Mutex::new(None))
}

struct Win32ModsBackend;

/// Reconcile sandboxed Luau mods and in-memory raw resources with the `ModManager` state.
///
/// `Refresh` can retire a missing active mod and remove its raw entries before returning a
/// persistence error, so this idempotent reconciliation runs even when the manager call fails.
/// Region declarations are applied at startup and re-applied by
/// `Win32ModsBackend::set_enabled` / `refresh_mods_in` whenever the enabled region-declaring mod set
/// changes: this function then publishes the refreshed templates/packages, marks
/// the Luau/raw state dirty and re-mounts the declared region packages on the same game thread.
/// `[native]` DLL discovery is refreshed separately by `refresh_native_candidates` (which never
/// auto-loads or touches active modules).
fn reconcile_live_mod_runtime() {
    LUAU_MODS_DIRTY.store(true, Ordering::Release);
    sync_raw_resources_on_game_thread();
}

/// Re-scan `runtime`'s [`simoder_mods::ModManager`] plus `[native]` DLL candidates and reconcile
/// live state afterwards even on manager error, returning the manager refresh result.
fn refresh_mods_in(runtime: &crate::runtime::IntegratedSimoderRuntime) -> Result<(), String> {
    let result = crate::base_bridge::refresh_mods_and_reconcile(runtime, || {
        runtime.refresh_region_declarations_after_mod_change();
        reconcile_live_mod_runtime();
    });
    refresh_native_candidates();
    result
}

/// Apply a mod toggle through the same game-thread path as the Mods UI.
pub(crate) fn set_mod_enabled_from_host(mod_id: &str, enabled: bool) -> Result<(), String> {
    Win32ModsBackend.set_enabled(mod_id, enabled)
}

impl ModsActionBackend for Win32ModsBackend {
    fn list_mods(&self) -> ModsUiSnapshot {
        global_simoder_runtime().mods_ui_snapshot()
    }

    fn approve_native(&self, mod_id: &str, sha256: &str) -> Result<(), String> {
        if crate::win32_dev_ui::is_dev_ui_mod(mod_id) {
            crate::win32_dev_ui::approve_dev_ui_mod(mod_id, sha256)
        } else {
            approve_and_load_native_mod(mod_id, sha256)
        }
    }

    fn deny_native(&self, mod_id: &str, sha256: &str) -> Result<(), String> {
        if crate::win32_dev_ui::is_dev_ui_mod(mod_id) {
            crate::win32_dev_ui::deny_dev_ui_mod(mod_id, sha256)
        } else {
            deny_native_mod(mod_id, sha256)
        }
    }

    fn revoke_native(&self, mod_id: &str) -> Result<(), String> {
        if crate::win32_dev_ui::is_dev_ui_mod(mod_id) {
            crate::win32_dev_ui::revoke_dev_ui_mod(mod_id)
        } else {
            revoke_native_mod(mod_id)
        }
    }

    fn refresh_mods(&self) -> Result<(), String> {
        refresh_mods_in(global_simoder_runtime())
    }

    fn set_enabled(&self, mod_id: &str, enabled: bool) -> Result<(), String> {
        let runtime = global_simoder_runtime();
        runtime.with_mod_manager_mut(|maybe| {
            let mgr = maybe.ok_or_else(|| "ModManager unavailable".to_string())?;
            mgr.set_enabled(mod_id, enabled).map_err(|e| e.to_string())
        })?;
        // A region-declaring mod re-applies (or unregisters) its declaration before the package
        // sync below mounts/unmounts the declared packages on this game thread. Ordinary mods
        // leave the region-mod snapshot unchanged, so this is a cheap no-op for them.
        runtime.refresh_region_declarations_after_mod_change();
        reconcile_live_mod_runtime();
        Ok(())
    }

    fn get_region_mods(&self, region_id: &str) -> BTreeMap<String, bool> {
        global_simoder_runtime().get_region_mods(region_id)
    }

    fn set_region_mod_enabled(
        &self,
        region_id: &str,
        mod_id: &str,
        enabled: bool,
    ) -> Result<(), String> {
        global_simoder_runtime().set_region_mod_enabled(region_id, mod_id, enabled)?;
        reconcile_live_mod_runtime();
        Ok(())
    }

    fn list_keybinds(&self) -> Vec<KeybindSnapshotEntry> {
        global_simoder_runtime().list_keybinds()
    }

    fn register_keybind(&self, desc: KeybindDescriptor) -> Result<String, String> {
        global_simoder_runtime().register_keybind(desc)
    }

    fn rebind_keybind(&self, id: &str, chord: Option<&str>) -> Result<Option<String>, String> {
        global_simoder_runtime().rebind_keybind(id, chord)
    }

    fn reset_keybind(&self, id: &str) -> Result<(), String> {
        global_simoder_runtime().reset_keybind(id)
    }
}

/// Boot `Simoder-Base`, initialize hot-reload state, and load enabled Luau authoring mods.
pub(crate) fn start_base_ui_host(mods_root: &Path, config: &simoder_formats::config::LoaderConfig) {
    let script_hot_reload = config.hot_reload_enabled();
    let base_dir = mods_root.join(RESERVED_BASE_MOD_ID);
    match BaseRuntimeHost::start_from_base_dir(
        &base_dir,
        Arc::new(global_simoder_runtime()),
        Arc::new(Win32ModsBackend),
    ) {
        Ok(host) => {
            let watcher = BaseHotReloadState::new(base_dir.clone());
            let ext_app = applicator_body(watcher.applicator_script()).is_some();
            crate::engine_observations::set_ui_bundle(watcher.applicator_script());
            sync_luau_authoring_mods(&host, 0);
            *SCRIPT_MOD_CHANGES.lock() = Some(ScriptModPoll {
                hot_reload: script_hot_reload,
                changes: BTreeMap::new(),
            });
            poll_script_mod_changes(&base_dir, &host);
            *base_host_slot().lock() = Some(host);
            init_cross_mod_bridge();
            match BaseUiQuickJsHost::start_from_base_dir(
                &base_dir,
                Arc::new(global_simoder_runtime()),
                Arc::new(Win32ModsBackend),
            ) {
                Ok(Some(js_host)) => {
                    *base_js_ui_host_slot().lock() = Some(js_host);
                }
                Ok(None) => {}
                Err(err) => emit_log(
                    LogLevel::Warning,
                    LogSourceType::Mod,
                    RESERVED_BASE_MOD_ID,
                    &format!("QuickJS UI host skipped: {err}"),
                ),
            }
            if !ext_app {
                emit_log(
                    LogLevel::Warning,
                    LogSourceType::Mod,
                    RESERVED_BASE_MOD_ID,
                    "Simoder UI suspended: missing or incompatible ui/applicator.js",
                );
            }
            *base_hot_reload_slot().lock() = Some(watcher);
            emit_log(
                LogLevel::Info,
                LogSourceType::Mod,
                RESERVED_BASE_MOD_ID,
                &format!(
                    "Initialized Simoder-Base Luau UI composition & Mods UI services (hot_reload={script_hot_reload}, external_applicator={ext_app})"
                ),
            );
        }
        Err(err) => emit_log(
            LogLevel::Error,
            LogSourceType::Mod,
            RESERVED_BASE_MOD_ID,
            &format!("Failed booting Simoder-Base UI host: {err}"),
        ),
    }
}

/// Release `Simoder-Base` and hot-reload watcher instances during safe DLL teardown.
pub(crate) fn shutdown_base_ui_host() {
    if let Some(mut changes) = SCRIPT_MOD_CHANGES.try_lock()
        && let Some(watcher) = changes.take()
    {
        for (id, status) in watcher.changes {
            if status.is_javascript {
                remove_javascript(&id);
            }
        }
    }
    if let Some(mut js_slot) = base_js_ui_host_slot().try_lock() {
        *js_slot = None;
    }
    if let Some(mut slot) = base_host_slot().try_lock() {
        *slot = None;
    }
    if let Some(mut watcher) = base_hot_reload_slot().try_lock() {
        *watcher = None;
    }
}

/// Reconcile JavaScript enablement and stage stable script edits.
fn poll_script_mod_changes(base_dir: &Path, host: &BaseRuntimeHost) {
    let mut slot = SCRIPT_MOD_CHANGES.lock();
    let Some(watcher) = slot.as_mut() else { return };
    let runtime = global_simoder_runtime();
    let mut desired = BTreeMap::new();
    let overrides = runtime
        .active_region()
        .map(|region| runtime.get_region_mods(&region))
        .unwrap_or_default();
    let packages = runtime.with_mod_manager_mut(|manager| {
        manager
            .map(|mgr| mgr.effective_script_mods(&overrides))
            .unwrap_or_default()
    });
    for (id, root, script, revision) in packages {
        if crate::win32_dev_ui::is_dev_ui_mod(&id) {
            continue;
        }
        let is_ts = script.language == "typescript";
        let is_js = script.language == "js" || is_ts;
        if !is_js && !watcher.hot_reload {
            continue;
        }
        let previous = watcher.changes.remove(&id).filter(|previous| {
            let same = previous.path == root
                && previous.revision == revision
                && previous.is_javascript == is_js;
            if !same && previous.is_javascript && !is_js {
                remove_javascript(&id);
            }
            same
        });
        let compiler_full = is_ts
            && !previous.as_ref().is_some_and(|state| state.build.is_some())
            && watcher
                .changes
                .values()
                .chain(desired.values())
                .filter(|state| state.build.is_some())
                .count()
                >= MAX_ACTIVE_TYPESCRIPT_BUILDS;
        let mut status = previous.unwrap_or_else(|| WatchedScriptMod {
            path: root.clone(),
            revision,
            is_javascript: is_js,
            language: script.language.clone(),
            last_error: None,
            changes: ScriptModChanges::default(),
            build: None,
            retry_typescript: false,
            initial_scan: true,
            scan: None,
        });
        if compiler_full {
            desired.insert(id, status);
            continue;
        }
        let first = status.initial_scan;
        if let Some((mut build, fingerprint)) = status.build.take() {
            match build.poll() {
                Ok(None) => status.build = Some((build, fingerprint)),
                Ok(Some(bundle)) => {
                    let result = javascript_limits(&script).and_then(|limits| {
                        let mut definition = javascript_definition(
                            &id,
                            "scripts/__compiled.js".into(),
                            bundle.javascript,
                            Vec::new(),
                            limits,
                        );
                        crate::prop_host::aliases::populate_script_definition_aliases(
                            &mut definition,
                            &root,
                        )?;
                        publish_javascript(
                            &root,
                            revision,
                            &fingerprint,
                            &definition,
                            Some((&script.entry, &bundle.fingerprint, &bundle.source_map)),
                        )
                    });
                    if result.is_ok() {
                        status.changes.accept(fingerprint);
                    } else if result.as_ref().is_err_and(|error| {
                        error.contains("changed during") || error.contains("files changed during")
                    }) {
                        status.retry_typescript = true;
                    }
                    status.last_error = result.as_ref().err().cloned();
                    log_javascript_activation(&id, result);
                }
                Err(error) => {
                    status.last_error = Some(error.clone());
                    log_javascript_activation(&id, Err(error));
                }
            }
            desired.insert(id, status);
            continue;
        }
        if !first && !watcher.hot_reload && !status.retry_typescript {
            desired.insert(id, status);
            continue;
        }
        let scan = match status.scan.take() {
            Some(scan) => scan,
            None => {
                match start_script_scan(&root, is_ts) {
                    Ok(scan) => status.scan = Some(scan),
                    Err(error) if error == "script scanner is busy" => {}
                    Err(error) => {
                        status.last_error = Some(error.clone());
                        emit_log(LogLevel::Warning, LogSourceType::Mod, &id, &error);
                    }
                }
                desired.insert(id, status);
                continue;
            }
        };
        let result = match scan.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => {
                status.scan = Some(scan);
                desired.insert(id, status);
                continue;
            }
            Err(TryRecvError::Disconnected) => Err("script scanner worker failed".into()),
        };
        match result {
            Ok(fingerprint) => {
                status.initial_scan = false;
                let edits = status.changes.observe(fingerprint.clone());
                let uses_compiler = is_ts
                    || script.entry.to_ascii_lowercase().ends_with(".jsx")
                    || fingerprint.keys().any(|path| {
                        path.starts_with("scripts/") && path.to_ascii_lowercase().ends_with(".jsx")
                    });
                if uses_compiler {
                    if first
                        || status.retry_typescript
                        || edits.as_deref().is_some_and(|paths| {
                            paths.iter().all(|path| {
                                is_script_asset(path) || is_compilable_code_edit(path, is_ts)
                            })
                        })
                    {
                        match start_typescript_build(&root, &script.entry, revision) {
                            Ok(build) => {
                                status.build = Some((build, fingerprint));
                                status.retry_typescript = false;
                            }
                            Err(error) => {
                                if error == "TypeScript compiler is busy" {
                                    status.retry_typescript = true;
                                }
                                status.last_error = Some(error.clone());
                                log_javascript_activation(&id, Err(error));
                            }
                        }
                    } else if edits.is_some() {
                        status.last_error =
                            Some("package data changed; package reload is required".into());
                        log_javascript_activation(
                            &id,
                            Err("package data changed; package reload is required".into()),
                        );
                    }
                } else if is_js
                    && (first
                        || edits.as_deref().is_some_and(|paths| {
                            let code: Vec<_> = paths
                                .iter()
                                .filter(|path| !is_script_asset(path))
                                .cloned()
                                .collect();
                            code.is_empty() || is_javascript_code_edit(&code)
                        }))
                {
                    let result = replace_javascript(&id, &root, &script, revision, &fingerprint);
                    if result.is_ok() {
                        status.changes.accept(fingerprint);
                    }
                    status.last_error = result.as_ref().err().cloned();
                    log_javascript_activation(&id, result);
                } else if let Some(paths) = edits {
                    if !is_js
                        && paths.iter().all(|path| {
                            path == &script.entry
                                || (path.starts_with("scripts/") && path.ends_with(".luau"))
                                || is_script_asset(path)
                        })
                    {
                        let generation = NEXT_LUAU_GENERATION.fetch_add(1, Ordering::Relaxed);
                        let region = runtime.active_region();
                        let result = host.reload_luau_mod(
                            &id,
                            generation,
                            &root,
                            &script.resolved_path,
                            |draft| {
                                crate::win32_script_runtime::publish_if_current(
                                    &id,
                                    &root,
                                    revision,
                                    &fingerprint,
                                    region.as_deref(),
                                    false,
                                    || runtime.publish_mod_reload(draft),
                                )
                            },
                        );
                        if result.is_ok() {
                            status.changes.accept(fingerprint);
                        }
                        let (level, message) = match result {
                            Ok(()) => (
                                LogLevel::Info,
                                format!("Activated Luau generation {generation}"),
                            ),
                            Err(error) => (
                                LogLevel::Warning,
                                format!("Luau generation rejected: {error}"),
                            ),
                        };
                        emit_log(level, LogSourceType::Mod, &id, &message);
                        desired.insert(id, status);
                        continue;
                    }
                    let (level, message) = match validate_script_candidate(
                        base_dir,
                        &id,
                        &root,
                        runtime.get_ui_observation(),
                    ) {
                        Ok(()) => (
                            LogLevel::Info,
                            format!(
                                "Script edit detected ({} files); live generation retained",
                                paths.len()
                            ),
                        ),
                        Err(error) => (LogLevel::Warning, format!("Script edit rejected: {error}")),
                    };
                    emit_log(level, LogSourceType::Mod, &id, &message);
                }
            }
            Err(error) => {
                status.changes.interrupt();
                status.last_error = Some(error.clone());
                if first {
                    emit_log(LogLevel::Warning, LogSourceType::Mod, &id, &error);
                }
            }
        }
        desired.insert(id, status);
    }
    for (id, status) in &watcher.changes {
        if status.is_javascript {
            remove_javascript(id);
        }
    }
    watcher.changes = desired;
}

/// Only source edits can rebuild a TypeScript generation without a package transaction.
fn is_script_asset(path: &str) -> bool {
    (path.starts_with("ui/images/") && path.ends_with(".png"))
        || ((path.starts_with("locs/") || path.starts_with("data/")) && path.ends_with(".toon"))
}

/// Recognize TypeScript or JSX/JS sources handled by the `oxc` compiler.
fn is_compilable_code_edit(path: &str, is_ts: bool) -> bool {
    let extensions = if is_ts {
        simoder_typescript::COMPILER_SCRIPT_EXTENSIONS
    } else {
        simoder_typescript::JS_COMPILER_EXTENSIONS
    };
    path.to_ascii_lowercase().starts_with("scripts/")
        && simoder_typescript::has_script_extension(path, extensions)
}

/// Build only the source entry belonging to the currently admitted package revision.
fn start_typescript_build(
    root: &Path,
    entry: &str,
    revision: simoder_mods::ModFingerprint,
) -> Result<TypeScriptBuild, String> {
    let (_, current) =
        simoder_mods::load_stable_candidate(root).map_err(|error| error.to_string())?;
    if current != revision {
        return Err("manifest or declared assets changed; package reload is required".into());
    }
    TypeScriptBuild::start(root, entry)
}

/// Keep initialization diagnostics attached to the script mod rather than Base.
fn log_javascript_activation(id: &str, outcome: Result<u64, String>) {
    let (level, message) = match outcome {
        Ok(generation) => (
            LogLevel::Info,
            format!("Activated JavaScript generation {generation}"),
        ),
        Err(error) => (
            LogLevel::Warning,
            format!("JavaScript generation rejected: {error}"),
        ),
    };
    emit_log(level, LogSourceType::Mod, id, &message);
}

/// Reconcile the enabled sandboxed Luau authoring mods with the loaded generations.
///
/// The set difference is [`luau_mod_enable::plan_actions`]; this function only performs the
/// filesystem validation and the `Simoder-Base` calls. Enablement is decided by
/// [`IntegratedSimoderRuntime::enabled_luau_authoring_mods`], so a script-only mod without UI
/// patches is loaded like any other. One failing mod is logged and does not stop the pass.
///
/// Renderer shader-pack authorization is reconciled **before** mods are loaded or unloaded so a
/// newly enabled mod's `onEnable` sees its own pack when it calls `api.renderer.select`, and a
/// disabled mod's pack is revoked before `onDisable` clears its selection. Without this ordering
/// the background renderer watcher would discover the pack only after `onEnable`, making the
/// immediate select fail with `unknown shader pack`.
fn sync_luau_authoring_mods(base: &BaseRuntimeHost, reload_gen: u64) {
    if !LUAU_MODS_DIRTY.swap(false, Ordering::AcqRel) {
        return;
    }
    crate::renderer_bridge::runtime::authorization_tick();
    let runtime = global_simoder_runtime();
    let active_region = runtime.active_region();
    let desired: BTreeMap<String, PathBuf> = runtime
        .enabled_luau_authoring_mods(active_region.as_deref())
        .into_iter()
        .collect();
    let mut active = ACTIVE_LUAU_MODS
        .get_or_init(|| Mutex::new(BTreeMap::new()))
        .lock();

    for action in luau_mod_enable::plan_actions(&desired, &active, reload_gen) {
        let (mod_id, entry_path) = match action {
            luau_mod_enable::LuauModAction::Revoke { mod_id } => {
                active.remove(&mod_id);
                base.revoke_mod_in_base(&mod_id);
                emit_log(
                    LogLevel::Info,
                    LogSourceType::Mod,
                    &mod_id,
                    "Unloaded sandboxed Luau mod",
                );
                continue;
            }
            luau_mod_enable::LuauModAction::Enable { mod_id, entry } => (mod_id, entry),
        };
        let meta = match simoder_formats::reject_reparse_or_symlink(&entry_path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                emit_log(
                    LogLevel::Warning,
                    LogSourceType::Mod,
                    &mod_id,
                    &format!("Luau script entry missing: '{}'", entry_path.display()),
                );
                continue;
            }
            Err(error) => {
                emit_log(
                    LogLevel::Warning,
                    LogSourceType::Mod,
                    &mod_id,
                    &format!(
                        "Rejected unsafe Luau entry '{}': {error}",
                        entry_path.display()
                    ),
                );
                continue;
            }
        };
        if !meta.is_file() {
            emit_log(
                LogLevel::Warning,
                LogSourceType::Mod,
                &mod_id,
                &format!("Rejected invalid Luau entry: '{}'", entry_path.display()),
            );
            continue;
        }
        let mod_dir_and_entry = entry_path.ancestors().skip(1).find_map(|scripts_dir| {
            if scripts_dir.file_name()?.to_str()? != "scripts" {
                return None;
            }
            let relative = entry_path.strip_prefix(scripts_dir).ok()?;
            let key = relative.with_extension("");
            Some((scripts_dir.parent()?, key.to_str()?.replace('\\', "/")))
        });
        let generation = NEXT_LUAU_GENERATION.fetch_add(1, Ordering::Relaxed);
        let load_res = if let Some((mod_dir, entry_key)) = mod_dir_and_entry {
            base.run_sandboxed_mod_from_dir(
                &mod_id, &mod_id, generation, mod_dir, &entry_key, "onEnable",
            )
        } else {
            let source = match fs::read_to_string(&entry_path) {
                Ok(s) => s,
                Err(err) => {
                    emit_log(
                        LogLevel::Warning,
                        LogSourceType::Mod,
                        &mod_id,
                        &format!(
                            "Failed reading Luau script '{}': {err}",
                            entry_path.display()
                        ),
                    );
                    continue;
                }
            };
            base.run_sandboxed_mod_script(&mod_id, generation, &source, "onEnable")
        };
        match load_res {
            Ok(()) => {
                active.insert(mod_id.clone(), reload_gen);
                emit_log(
                    LogLevel::Info,
                    LogSourceType::Mod,
                    &mod_id,
                    &format!(
                        "Loaded sandboxed Luau mod (entry='{}', generation={generation})",
                        entry_path.display()
                    ),
                );
            }
            Err(err) => {
                emit_log(
                    LogLevel::Warning,
                    LogSourceType::Mod,
                    &mod_id,
                    &format!("Sandboxed Luau mod error: {err}"),
                );
            }
        }
    }
}

fn build_scrui_bootstrap_resource() -> Option<simoder_mods::ActiveRawResource> {
    const SCRUI_RES_ID: &str = "67771F5C:40464200:000000007D14BE70";
    static SCRUI_BOOTSTRAP_CACHE: OnceLock<Mutex<Option<(u64, simoder_mods::ActiveRawResource)>>> =
        OnceLock::new();
    static INITIAL_BASE_TICK_DONE: AtomicBool = AtomicBool::new(false);

    let runtime = global_simoder_runtime();

    let (reload_gen, applicator_script) = {
        let guard = base_hot_reload_slot().lock();
        let watcher = guard.as_ref()?;
        (
            watcher.reload_gen(),
            watcher.applicator_script().to_string(),
        )
    };
    let cache = SCRUI_BOOTSTRAP_CACHE.get_or_init(|| Mutex::new(None));
    if let Some((cached_gen, cached_res)) = cache.lock().as_ref()
        && *cached_gen == reload_gen
    {
        return Some(cached_res.clone());
    }

    let applicator = applicator_body(&applicator_script)?;
    if !INITIAL_BASE_TICK_DONE.swap(true, Ordering::AcqRel)
        && let Some(base) = base_host_slot().lock().as_ref()
    {
        let lua_gen = base_hot_reload_slot()
            .lock()
            .as_ref()
            .map_or(0, BaseHotReloadState::lua_generation);
        sync_luau_authoring_mods(base, lua_gen);
        let _ = base.tick_ui();
        crate::win32_game_operations::pump_consent_bridge(base);
    }

    let assets = crate::app_windows::game_assets::shared_game_assets()?;
    let mut bytes = assets.read_scrui_runtime_js()?;
    let (revision, patches) = runtime.composed_ui_snapshot();
    let game_layouts_raw = prepare_native_ui(&patches, &applicator_script, true, |r| {
        runtime.resolve_game_layout(r)
    });
    let claim_overlay = claim_overlay_payload();
    let packet = build_sync_packet_raw(
        revision,
        reload_gen,
        &patches,
        runtime.ui_actions(),
        None,
        Some(&game_layouts_raw),
        claim_overlay.as_deref(),
    )
    .ok()?;
    let packet_literal = serde_json::to_string(&packet).ok()?;
    let suffix = format!(
        "\n;(function(){{try{{if(window.scrui&&!window.__simoderBootstrapped){{window.__simoderBootstrapped=true;var fn={applicator};fn({packet_literal});}}}}catch(_e){{}}}})();\n"
    );
    bytes.extend_from_slice(suffix.as_bytes());
    let resource = simoder_mods::ActiveRawResource {
        owner: RESERVED_BASE_MOD_ID.to_string(),
        id: SCRUI_RES_ID.to_string(),
        operation: simoder_mods::RawResourceOperation::Replace,
        sha256: "0".repeat(64),
        bytes,
    };
    *cache.lock() = Some((reload_gen, resource.clone()));
    Some(resource)
}

fn sync_raw_resources_on_game_thread() {
    if !is_resource_bridge_ready() {
        return;
    }
    let runtime = global_simoder_runtime();
    let active_region = runtime.active_region();
    let mut resources = runtime.effective_active_raw_resources(active_region.as_deref());
    if !resources.iter().any(|r| {
        r.id.eq_ignore_ascii_case("67771F5C:40464200:000000007D14BE70")
    }) && let Some(bootstrap) = build_scrui_bootstrap_resource()
    {
        resources.push(bootstrap);
    }
    sync_swarm_wind_resources(runtime, &mut resources);
    sync_patched_prop_resources(runtime, &mut resources);
    match sync_in_memory_raw_resources(&resources) {
        Ok(Some(count)) => {
            emit_log(
                LogLevel::Info,
                LogSourceType::Loader,
                "simoder.resources",
                &format!("Synchronized {count} in-memory raw resources with IResourceManager"),
            );
            refresh_and_log_prop_status(runtime);
        }
        Ok(None) => refresh_and_log_prop_status(runtime),
        Err(err) => emit_log(
            LogLevel::Warning,
            LogSourceType::Loader,
            "simoder.resources",
            &format!("In-memory raw-resources sync deferred/failed: {err}"),
        ),
    }
    let region_packages = runtime.declared_region_packages();
    match sync_declared_region_packages(&region_packages) {
        Ok(Some(count)) if count > 0 => emit_log(
            LogLevel::Info,
            LogSourceType::Loader,
            "simoder.resources",
            &format!(
                "Mounted {count} declared region package(s) into IResourceManager via streaming IStream"
            ),
        ),
        Ok(Some(_)) | Ok(None) => {}
        Err(err) => emit_log(
            LogLevel::Warning,
            LogSourceType::Loader,
            "simoder.resources",
            &format!("Declared region package mount deferred/failed: {err}"),
        ),
    }
}

/// Append synthesized `0x00B1B104` PROP overlay resources unless a raw-resource mod already
/// overrides the same canonical TGI.
fn sync_patched_prop_resources(
    runtime: &IntegratedSimoderRuntime,
    resources: &mut Vec<simoder_mods::ActiveRawResource>,
) {
    let (_, prop_resources) = runtime.prop_host().build_patched_prop_raw_resources();
    for (_, prop_resource) in prop_resources {
        if resources
            .iter()
            .any(|existing| existing.id.eq_ignore_ascii_case(&prop_resource.id))
        {
            continue;
        }
        resources.push(prop_resource);
    }
}

/// Refresh pending PROP resources on the game thread and log one concise line per PROP generation.
fn refresh_and_log_prop_status(runtime: &IntegratedSimoderRuntime) {
    static PROP_STATUS_LOG: OnceLock<Mutex<Option<(u64, u64)>>> = OnceLock::new();
    let summary = runtime.prop_host().refresh_pending_props_on_game_thread();
    let total = summary.applied + summary.pending + summary.failed;
    if total == 0 && summary.reload_dispatched == 0 {
        return;
    }
    let state = PROP_STATUS_LOG.get_or_init(|| Mutex::new(None));
    let mut logged = state.lock();
    let key = (summary.generation, summary.reload_dispatched);
    if *logged == Some(key) {
        return;
    }
    let level = if summary.failed > 0 {
        LogLevel::Warning
    } else {
        LogLevel::Info
    };
    emit_log(
        level,
        LogSourceType::Loader,
        "simoder.props",
        &format!(
            "PROP overlay generation={} liveApplied={} livePending={} liveFailed={} reloadDispatched={}",
            summary.generation,
            summary.applied,
            summary.pending,
            summary.failed,
            summary.reload_dispatched
        ),
    );
    *logged = Some(key);
}

/// Last logged Swarm wind expansion state, so `SWARM_WIND` is emitted once per city side or failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct SwarmWindLogState {
    /// City side of the last successful `SWARM_WIND` expansion log.
    logged_side: Option<u32>,
    /// City side of the last failed `SWARM_WIND` expansion log.
    failed_side: Option<u32>,
}

/// Inject the expanded Swarm wind-arrow resources for the active custom city scope.
///
/// Vanilla, menu and region view have no `side_meters > 2048` city-scoped profile, so no Swarm
/// resource is injected and the retail collections stay untouched. For a custom city the three
/// expanded `EA5118B0:40804300..40804302:622B9CD7` resources are appended only when no active mod
/// already overrides the same canonical TGI. One `SWARM_WIND` info line is logged when the city
/// side changes and one warning line when expansion fails.
fn sync_swarm_wind_resources(
    runtime: &IntegratedSimoderRuntime,
    resources: &mut Vec<simoder_mods::ActiveRawResource>,
) {
    static SWARM_WIND_LOG: OnceLock<Mutex<SwarmWindLogState>> = OnceLock::new();
    let state = SWARM_WIND_LOG.get_or_init(|| Mutex::new(SwarmWindLogState::default()));
    let Some(profile) = global_region_registry()
        .active_city_scope_profile()
        .filter(|profile| profile.side_meters() > 2048)
    else {
        *state.lock() = SwarmWindLogState::default();
        return;
    };
    let Some(game_root) = runtime.game_root() else {
        return;
    };
    let side = profile.side_meters();
    match crate::resource_bridge::swarm_wind::build_swarm_wind_raw_resources(&game_root, side) {
        Ok(swarm_resources) => {
            let mut injected = 0usize;
            for swarm in swarm_resources {
                if resources
                    .iter()
                    .any(|existing| existing.id.eq_ignore_ascii_case(&swarm.id))
                {
                    continue;
                }
                resources.push(swarm);
                injected += 1;
            }
            let mut guard = state.lock();
            if guard.logged_side != Some(side) || guard.failed_side.take().is_some() {
                emit_log(
                    LogLevel::Info,
                    LogSourceType::Loader,
                    "simoder.swarm",
                    &format!(
                        "SWARM_WIND expanded side={side} half={} injected={injected}",
                        side as f32 * 0.5
                    ),
                );
                guard.logged_side = Some(side);
                guard.failed_side = None;
            }
        }
        Err(err) => {
            let mut guard = state.lock();
            if guard.failed_side != Some(side) {
                emit_log(
                    LogLevel::Warning,
                    LogSourceType::Loader,
                    "simoder.swarm",
                    &format!("SWARM_WIND expansion failed side={side}: {err}"),
                );
                guard.failed_side = Some(side);
            }
        }
    }
}

/// Install the retail debug-tool overlay (`simoder.devtools.debug_tools`) by locating the base
/// retail package, building the three owner-scoped replacements, and re-synchronizing in-memory
/// raw resources on the owning game thread. Returns the patch summary and an honest
/// `selectableVerified` flag (`false` until in-game qualification proves the tools execute).
pub(crate) fn install_debug_tool_overlay(
    category: u32,
    ui_category: u32,
) -> Result<String, String> {
    let runtime = global_simoder_runtime();
    let game_root = runtime
        .game_root()
        .ok_or_else(|| "game root is not available yet".to_string())?;
    let base_package =
        locate_debug_tool_base_package(&game_root.join("SimCityData")).ok_or_else(|| {
            "no SimCityData package contains the three retail debug-tool definitions".to_string()
        })?;
    let category = (category != 0).then_some(category);
    let ui_category = (ui_category != 0).then_some(ui_category);
    let (resources, patches) = build_retail_debug_tool_resources(
        &base_package,
        DEBUG_TOOL_RESOURCE_OWNER,
        category,
        ui_category,
    )
    .map_err(|error| format!("debug-tool overlay build failed: {error}"))?;
    runtime.set_debug_tool_overlay(resources);
    let bridge_ready = is_resource_bridge_ready();
    sync_raw_resources_on_game_thread();
    let payload = serde_json::json!({
        "provider": "sc-properties::debug_tools::build_debug_tools_overlay",
        "patches": patches,
        "resourceBridgeReady": bridge_ready,
        "selectableVerified": false,
        "note": if bridge_ready {
            "Overlay synchronized with IResourceManager; menu visibility and executable tool implementations require in-game qualification."
        } else {
            "Overlay staged for the next resource-bridge sync; the resource bridge is not ready yet."
        }
    });
    serde_json::to_string(&payload).map_err(|error| error.to_string())
}

/// Locate the [`Path`] to the `SimCityData` package containing all three retail debug-tool
/// property definitions (`0x00B1B104:0x09878A01:{0x53B77423,0xA2AA4268,0xB65E1F2E}`).
fn locate_debug_tool_base_package(simcity_data: &Path) -> Option<PathBuf> {
    let entries = std::fs::read_dir(simcity_data).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("package"))
        {
            continue;
        }
        let Ok(package) = simoder_formats::Package::open(&path) else {
            continue;
        };
        let has_all = DEBUG_TOOLS.iter().all(|instance| {
            package.entries().iter().any(|entry| {
                entry.id.type_id == PROP_TYPE_ID
                    && entry.id.group == TOOL_GROUP
                    && entry.id.instance == *instance
            })
        });
        if has_all {
            return Some(path);
        }
    }
    None
}

/// Unmount Simoder-owned UI when there is no valid Base renderer.
const SUSPEND_SIMODER_UI: &str = r#"(function() {
    window.__simoderApplicatorV1 = null;
    var host = window.__simoderUiHost;
    if (!host) return "{}";
    var controls = host.nativeLayoutControls || [];
    for (var i = 0; i < controls.length; ++i) {
        if (controls[i] && typeof controls[i].DestroyControl === "function") controls[i].DestroyControl();
    }
    var owned = host.nativeLayoutRegistrations || [];
    for (var j = 0; j < owned.length; ++j) {
        if (owned[j].cache[owned[j].key] === owned[j].tree) delete owned[j].cache[owned[j].key];
    }
    var slots = document.querySelectorAll("[data-simoder-slot]");
    for (var k = 0; k < slots.length; ++k) {
        if (slots[k].parentNode) slots[k].parentNode.removeChild(slots[k]);
    }
    window.__simoderUiHost = null;
    return "{}";
})"#;

/// Normalize a game identity reported by the UI host: trimmed, with an empty report treated as
/// absent.
fn reported_identity(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// Identity of one city-entry decision: the save scope plus the reported region template.
type EnvironmentDecisionKey = (SaveScope, Option<String>);

/// The save scope and reported region template most recently decided in this process.
///
/// A decision runs only when that pair changes, never per UI tick. An absent identity leaves the
/// remembered pair in place: re-entering the same city needs no second scan, and losing the
/// observation must not disturb a selection that is still correct. The template is part of the key
/// because the fresh-city fallback resolves its environment from the declared region template, so a
/// template that arrives after the first observation must still be able to select the profile.
static LAST_ENVIRONMENT_DECISION: OnceLock<Mutex<Option<EnvironmentDecisionKey>>> = OnceLock::new();

/// The `(region id, city uid)` target a load dispatch published a city scope for, consumed by the
/// first UI observation of that city so confirming the early publication does not clear and
/// re-mount the scope it already applied.
static LAST_DISPATCHED_CITY: OnceLock<Mutex<Option<(u32, u32)>>> = OnceLock::new();

/// How long a native `loadGame` dispatch target region counts as the load being entered.
///
/// A dispatch and its `cEcoGame::Read` are milliseconds apart; the bound keeps an old target from
/// naming a later UI load that has no active-region observation.
const LOAD_DISPATCH_REGION_TTL: Duration = Duration::from_secs(15);

/// Region id of the most recent native `loadGame` dispatch, while it is still fresh.
///
/// The instance-gate alias-layout resolver prefers this target region over the UI's cached
/// active-region observation to identify the region whose site-0 state the dispatch is about to
/// read, including MCP/native loads that never pass through the UI region view.
static LAST_DISPATCHED_REGION: OnceLock<Mutex<Option<(u32, Instant)>>> = OnceLock::new();

/// Region id of a fresh native `loadGame` dispatch, when one is in flight.
#[cfg_attr(not(all(windows, target_arch = "x86", not(test))), allow(dead_code))]
pub(crate) fn last_load_dispatch_region() -> Option<u32> {
    let mut slot = LAST_DISPATCHED_REGION
        .get_or_init(|| Mutex::new(None))
        .lock();
    match slot.as_ref() {
        Some((region_id, at)) if at.elapsed() <= LOAD_DISPATCH_REGION_TTL => Some(*region_id),
        Some(_) => {
            *slot = None;
            None
        }
        None => None,
    }
}

/// Source name every `region-profile:` environment decision is attributed to.
const REGION_PROFILE_SOURCE: &str = "simoder.region";

/// The environment source values one city-entry decision saw, and how the save scan resolved.
struct CityEnvironmentInputs<'a> {
    /// Save scope the decision ran for (region, and the city slot when known).
    scope: SaveScope,
    /// Region template name the UI reported, when it reported one.
    template: Option<&'a str>,
    /// Environment the city's own saved state reports, when one was readable.
    saved: Option<u32>,
    /// Environment the declaring mod's region template bakes for this city.
    declared: Option<u32>,
}

/// Report a saved/declared environment disagreement as the `region-load
/// stage=environment-decision` record.
///
/// The decision lines (`city-scope pending …` / `region-profile: …`) name the disagreement but
/// carry no `102` mapping, fix hint or ring entry; the bounded mismatch ledger in
/// `load_diagnostics` admits one record per `(saved, declared, region, city)` so the load dispatch
/// and the UI observation that both see it emit it once. A vanilla/retail save has no declared
/// template environment (`declared=None`), so the quiet retail fallback never reaches this call.
fn report_environment_mismatch(
    decision: CityEnvironmentDecision,
    region_id: Option<u32>,
    city_uid: Option<u32>,
) {
    if let CityEnvironmentDecision::Mismatch { saved, declared } = decision {
        crate::region_engine::load_diagnostics::emit_environment_mismatch(
            saved, declared, region_id, city_uid,
        );
    }
}

/// Adopt the environment of the city the runtime observed, or of its reported fallback.
///
/// [`adoption_scope`] decides the source order: the native `city_readiness_v1` observation first,
/// the UI-reported city slot second, and the region-wide scan last. Only a scope/template change
/// starts a decision; [`decide_city_environment`] alone decides whether the registry may change, so
/// an absent city never clears the active selection and a fresh city without saved state still
/// activates the profile its declared region template bakes.
fn adopt_observed_city_environment(
    runtime: &IntegratedSimoderRuntime,
    observed: Option<ObservedCity>,
    reported_region_id: Option<&str>,
    reported_city_uid: Option<&str>,
) {
    let Some(scope) = adoption_scope(observed, reported_region_id, reported_city_uid) else {
        return;
    };
    let template = runtime.active_region_template();
    {
        let mut last = LAST_ENVIRONMENT_DECISION
            .get_or_init(|| Mutex::new(None))
            .lock();
        if last.as_ref().is_some_and(|(last_scope, last_template)| {
            *last_scope == scope && *last_template == template
        }) {
            return;
        }
        *last = Some((scope, template.clone()));
    }
    let site = match scope {
        SaveScope::City { city_uid, .. } => Some(city_uid),
        SaveScope::Region { .. } => None,
    };
    let declared = template.as_deref().and_then(|template| {
        runtime
            .resolve_declared_city_environment(template, site)
            .environment()
    });
    let inputs = CityEnvironmentInputs {
        scope,
        template: template.as_deref(),
        saved: observe_saved_city_environment(scope),
        declared,
    };
    let decision = decide_city_environment(inputs.saved, inputs.declared);
    let (observed_region, observed_city) = match scope {
        SaveScope::City {
            region_id,
            city_uid,
        } => (Some(region_id), Some(city_uid)),
        SaveScope::Region { region_id } => (Some(region_id), None),
    };
    report_environment_mismatch(decision, observed_region, observed_city);
    // The in-memory data lane is a process-wide mount: its substituted RenderScript/layer bytes
    // must be rebuilt whenever the city-scoped profile changes, so a city switch re-applies the
    // new city's dimensions and a vanilla city gets the retail bytes back.
    let scope_before = global_region_registry().active_city_scope_profile();
    let adoption = adopt_decided_environment(global_region_registry(), decision);
    let scope_after = global_region_registry().active_city_scope_profile();
    if scope_before != scope_after {
        sync_raw_resources_on_game_thread();
        // A fallback publication after the city's resources already exist is a re-mount, not the
        // first-frame mount. Say so explicitly so the log proves whether the load-dispatch
        // publication achieved a full-quality first load.
        emit_log(
            LogLevel::Info,
            LogSourceType::Loader,
            REGION_PROFILE_SOURCE,
            &format!(
                "city-scope remount custom={} source={} reason=late-fallback",
                global_region_registry().is_city_scope_custom(),
                CityScopeSource::CityObservation.as_str(),
            ),
        );
    }
    log_city_environment_decision(&inputs, decision, adoption);
}

/// Activate the profile a declared region template bakes while the player is still in the region
/// view.
///
/// A fresh city's load can begin before its own saved state exists and before the game reports the
/// city readiness, so waiting for the city-entry decision would activate the profile too late for
/// the running `cEcoGame::Read`. The declaring mod's package already names the environment for its
/// single-city template, so the loader adopts it as soon as the UI reports the template name.
///
/// Only declared mod templates are consulted: an unknown template (every retail region) changes
/// nothing, and a template with several city environments is ambiguous until the city slot is known.
fn adopt_declared_template_environment(runtime: &IntegratedSimoderRuntime, template: &str) {
    let lookup = runtime.resolve_declared_city_environment(template, None);
    let Some(environment) = lookup.environment() else {
        if lookup != DeclaredEnvironment::UnknownTemplate {
            emit_log(
                LogLevel::Debug,
                LogSourceType::Loader,
                REGION_PROFILE_SOURCE,
                &format!(
                    "region-profile: source=vanilla reason={} ids=template={template}",
                    lookup.reason()
                ),
            );
        }
        return;
    };
    let adoption = adopt_city_environment(global_region_registry(), u64::from(environment));
    let (source, side) = match adoption {
        EnvironmentAdoption::Activated(profile) => ("template-declaration", profile.side_meters()),
        EnvironmentAdoption::VanillaUnregistered => ("vanilla", 0),
    };
    emit_log(
        LogLevel::Info,
        LogSourceType::Loader,
        REGION_PROFILE_SOURCE,
        &format!(
            "region-profile: source={source} reason={} env=0x{environment:08X} side={} \
             ids=template={template} saved=none declared=0x{environment:08X}",
            if source == "vanilla" {
                "environment-unregistered"
            } else {
                "region-template"
            },
            if source == "vanilla" {
                "vanilla".to_string()
            } else {
                side.to_string()
            },
        ),
    );
}

/// Publish the city scope for the city a load dispatch is about to enter.
///
/// The native host calls this on the owning game thread immediately before it evaluates
/// `loadGame`, so every city-specific `CreateVertexShaderCache`/`D3dxCompileShader*` call and every
/// resource mount of that city's first frame already sees the entered city's profile. The
/// environment is resolved from the same two sources as [`adopt_observed_city_environment`] — the
/// target city's own saved state first, the declared region template second — so a fresh city
/// without a save still gets its declared profile and a vanilla city gets the retail path.
///
/// Returns the adoption so the caller can log/inspect it; `None` means the identity could not be
/// resolved before creation, in which case the scope was cleared (retail, never a leak) and the UI
/// observation re-adopts and re-mounts when the identity arrives.
pub(crate) fn publish_load_dispatch_city_scope(
    region_id: u32,
    city_uid: u32,
) -> Option<EnvironmentAdoption> {
    *LAST_DISPATCHED_REGION
        .get_or_init(|| Mutex::new(None))
        .lock() = Some((region_id, Instant::now()));
    let runtime = global_simoder_runtime();
    let template = runtime.active_region_template();
    let declared = template.as_deref().and_then(|template| {
        runtime
            .resolve_declared_city_environment(template, Some(city_uid))
            .environment()
    });
    let saved = observe_saved_city_environment(SaveScope::City {
        region_id,
        city_uid,
    });
    let decision = decide_city_environment(saved, declared);
    report_environment_mismatch(decision, Some(region_id), Some(city_uid));
    let registry = global_region_registry();
    let scope_before = registry.active_city_scope_profile();
    let adoption = adopt_load_dispatch_decision(registry, decision);
    let scope_after = registry.active_city_scope_profile();
    if scope_before != scope_after {
        sync_raw_resources_on_game_thread();
        emit_log(
            LogLevel::Info,
            LogSourceType::Loader,
            REGION_PROFILE_SOURCE,
            &format!(
                "city-scope remount custom={} source={} reason=pre-create",
                registry.is_city_scope_custom(),
                CityScopeSource::LoadDispatch.as_str(),
            ),
        );
    }
    if adoption.is_some() {
        *LAST_DISPATCHED_CITY.get_or_init(|| Mutex::new(None)).lock() = Some((region_id, city_uid));
    }
    adoption
}

/// Consume the target a load dispatch published a scope for, if any.
fn take_dispatched_city() -> Option<(u32, u32)> {
    LAST_DISPATCHED_CITY
        .get_or_init(|| Mutex::new(None))
        .lock()
        .take()
}

/// Emit the one `region-profile:` line that makes an adopted-or-vanilla decision observable.
fn log_city_environment_decision(
    inputs: &CityEnvironmentInputs<'_>,
    decision: CityEnvironmentDecision,
    adoption: Option<EnvironmentAdoption>,
) {
    let (source, reason) = match adoption {
        Some(EnvironmentAdoption::Activated(_)) => (
            decision
                .source()
                .map_or("vanilla", EnvironmentSource::as_str),
            decision.reason(),
        ),
        Some(EnvironmentAdoption::VanillaUnregistered) => ("vanilla", "environment-unregistered"),
        None => ("vanilla", decision.reason()),
    };
    let side = match adoption {
        Some(EnvironmentAdoption::Activated(profile)) => profile.side_meters().to_string(),
        Some(EnvironmentAdoption::VanillaUnregistered) | None => "vanilla".to_string(),
    };
    let environment = decision.environment().map_or_else(
        || "none".to_string(),
        |environment| format!("0x{environment:08X}"),
    );
    let city = match inputs.scope {
        SaveScope::City { city_uid, .. } => format!(" city={city_uid}"),
        SaveScope::Region { .. } => String::new(),
    };
    let region = match inputs.scope {
        SaveScope::City { region_id, .. } | SaveScope::Region { region_id } => region_id,
    };
    let template = inputs
        .template
        .map_or_else(String::new, |template| format!(" template={template}"));
    let saved = inputs
        .saved
        .map_or_else(|| "none".to_string(), |saved| format!("0x{saved:08X}"));
    let declared = inputs.declared.map_or_else(
        || "none".to_string(),
        |declared| format!("0x{declared:08X}"),
    );
    let level = match decision {
        CityEnvironmentDecision::Mismatch { .. } => LogLevel::Warning,
        CityEnvironmentDecision::Adopt(_) | CityEnvironmentDecision::Unknown => LogLevel::Info,
    };
    emit_log(
        level,
        LogSourceType::Loader,
        REGION_PROFILE_SOURCE,
        &format!(
            "region-profile: source={source} reason={reason} env={environment} side={side} \
             ids=region={region}{city}{template} saved={saved} declared={declared}"
        ),
    );
    if let Some(EnvironmentAdoption::Activated(profile)) = adoption
        && !profile.is_vanilla()
    {
        emit_log(
            LogLevel::Info,
            LogSourceType::Loader,
            REGION_PROFILE_SOURCE,
            &profile.layer_resolutions().log_line(profile.side_meters()),
        );
    }
}

/// Read the environment the city's own saved state reports, without deciding anything.
///
/// Missing directories, unreadable saves, and disagreeing saves log one `Debug` line and report
/// `None`; the city-entry decision then falls back to the declared region template and, absent
/// both, leaves the registry untouched. Save entries that could not contribute are summarized
/// without exposing absolute user paths.
fn observe_saved_city_environment(scope: SaveScope) -> Option<u32> {
    let label = match scope {
        SaveScope::City {
            region_id,
            city_uid,
        } => format!("city {city_uid} of region {region_id}"),
        SaveScope::Region { region_id } => format!("region {region_id}"),
    };
    let Some(save_root) = simcity_save_root() else {
        emit_log(
            LogLevel::Debug,
            LogSourceType::Loader,
            REGION_PROFILE_SOURCE,
            &format!(
                "Saved city environment skipped for {label}: no SimCity save directory could be resolved"
            ),
        );
        return None;
    };
    let scan = match scope {
        SaveScope::City {
            region_id,
            city_uid,
        } => scan_city_environments(save_root, region_id, city_uid),
        SaveScope::Region { region_id } => scan_region_environments(save_root, region_id),
    };
    let scan = match scan {
        Ok(scan) => scan,
        Err(error) => {
            emit_log(
                LogLevel::Debug,
                LogSourceType::Loader,
                REGION_PROFILE_SOURCE,
                &format!("Saved city environment skipped for {label}: {error}"),
            );
            return None;
        }
    };
    let skipped = describe_save_failures(&scan.failures, scan.limit_reached);
    match scan.outcome {
        SaveEnvironmentOutcome::Single(environment) => Some(environment),
        SaveEnvironmentOutcome::None => {
            emit_log(
                LogLevel::Debug,
                LogSourceType::Loader,
                REGION_PROFILE_SOURCE,
                &format!(
                    "Saved city environment skipped for {label}: no readable save state{skipped}"
                ),
            );
            None
        }
        SaveEnvironmentOutcome::Ambiguous { environments } => {
            let candidates = environments
                .iter()
                .map(|environment| format!("{environment:#010X}"))
                .collect::<Vec<_>>()
                .join(", ");
            emit_log(
                LogLevel::Debug,
                LogSourceType::Loader,
                REGION_PROFILE_SOURCE,
                &format!(
                    "Saved city environment skipped for {label}: saved states disagree ({candidates}); \
                     leaving the active selection untouched{skipped}"
                ),
            );
            None
        }
    }
}

/// Summarize why saves were skipped, bounded to three entries plus a remainder count.
fn describe_save_failures(
    failures: &[SaveFileFailure],
    limit_reached: Option<ScanLimit>,
) -> String {
    if failures.is_empty() && limit_reached.is_none() {
        return String::new();
    }
    let mut parts = Vec::new();
    if let Some(limit) = limit_reached {
        parts.push(limit.to_string());
    }
    for failure in failures.iter().take(3) {
        parts.push(format!("{}: {}", failure.save, failure.error));
    }
    let remaining = failures.len().saturating_sub(3);
    if remaining > 0 {
        parts.push(format!("and {remaining} more"));
    }
    format!(" ({})", parts.join("; "))
}

/// Periodic owning-thread UI sync tick registered on `win32_window_dispatch`.
pub(crate) fn on_ui_sync_tick(hwnd: usize) {
    if LOADER_STOPPING.load(Ordering::Acquire) {
        return;
    }
    #[cfg(target_arch = "x86")]
    crate::win32_eawebkit_inspector::tick(hwnd);
    sync_raw_resources_on_game_thread();
    drain_retired_databases_on_game_thread();
    let runtime = global_simoder_runtime();
    runtime.prop_host().poll_building_feed_on_game_thread();
    let now_ms = unix_time_ms();
    let last_poll = LAST_HOT_RELOAD_POLL_MS.load(Ordering::Acquire);
    if now_ms.saturating_sub(last_poll) >= 1000
        && LAST_HOT_RELOAD_POLL_MS
            .compare_exchange(last_poll, now_ms, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        && let (Some(watcher), Some(host)) = (
            base_hot_reload_slot().lock().as_mut(),
            base_host_slot().lock().as_mut(),
        )
    {
        poll_script_mod_changes(watcher.base_dir(), host);
        let enabled = SCRIPT_MOD_CHANGES
            .lock()
            .as_ref()
            .is_some_and(|state| state.hot_reload);
        match if enabled {
            watcher.check_and_reload(host, Arc::new(runtime), Arc::new(Win32ModsBackend))
        } else {
            Ok(None)
        } {
            Ok(Some(report)) => {
                crate::engine_observations::set_ui_bundle(watcher.applicator_script());
                if !report.external_applicator {
                    emit_log(
                        LogLevel::Warning,
                        LogSourceType::Mod,
                        RESERVED_BASE_MOD_ID,
                        "Simoder UI suspended: missing or incompatible ui/applicator.js",
                    );
                }
                if report.lua_reloaded {
                    LUAU_MODS_DIRTY.store(true, Ordering::Release);
                }
                emit_log(
                    LogLevel::Info,
                    LogSourceType::Mod,
                    RESERVED_BASE_MOD_ID,
                    &format!(
                        "Hot-reloaded Simoder-Base (gen={}, external_applicator={})",
                        report.reload_gen, report.external_applicator
                    ),
                );
            }
            Ok(None) => {}
            Err(err) => emit_log(
                LogLevel::Warning,
                LogSourceType::Mod,
                RESERVED_BASE_MOD_ID,
                &format!("Simoder-Base hot-reload rejected (keeping previous version): {err}"),
            ),
        }
    }
    let lua_generation = base_hot_reload_slot()
        .lock()
        .as_ref()
        .map_or(0, BaseHotReloadState::lua_generation);
    if let Some(base) = base_host_slot().lock().as_ref() {
        sync_luau_authoring_mods(base, lua_generation);
    }
    let (observations, dropped) = crate::engine_observations::take();
    if dropped > 0 {
        emit_log(
            LogLevel::Warning,
            LogSourceType::Loader,
            "engine-events",
            &format!("Native engine event queue evicted {dropped} observations"),
        );
    }
    for payload in &observations {
        let outcome =
            runtime.with_script_scheduler_mut(|scheduler| scheduler.publish_engine_event(payload));
        for error in outcome.diagnostics {
            emit_log(
                LogLevel::Warning,
                LogSourceType::Mod,
                "engine-events",
                &error,
            );
        }
    }
    let errors = base_host_slot()
        .lock()
        .as_ref()
        .map(|base| base.dispatch_engine_observations(&observations))
        .unwrap_or_default();
    for error in errors {
        emit_log(
            LogLevel::Warning,
            LogSourceType::Mod,
            RESERVED_BASE_MOD_ID,
            &error,
        );
    }
    tick_javascript();
    if !is_eawebkit_bridge_ready() {
        return;
    }
    for sound_id in drain_ui_sounds() {
        let script = format!(
            "(function(){{if(window.scrui&&typeof window.scrui.Play2DSound==='function'){{window.scrui.Play2DSound({sound_id});}}return '{{}}';}})"
        );
        let _ = eval_active_view_script(hwnd, &script, "{}");
    }

    static LAST_DEV_UI_VIEW: OnceLock<Mutex<(usize, String)>> = OnceLock::new();
    static LAST_BRIDGE_ERR: OnceLock<Mutex<Option<(String, u64, bool)>>> = OnceLock::new();
    let mut view_changed = false;
    let mut pending_assets_request: Option<GameAssetsRequest> = None;

    // Up to four passes cover Base's raw-asset handshake: request -> raw CSS/fonts -> asset request
    // -> raw assets + composed injection.
    for _pass in 0..4 {
        let (reload_gen, lua_generation, applicator_script) = {
            let guard = base_hot_reload_slot().lock();
            if let Some(watcher) = guard.as_ref() {
                (
                    watcher.reload_gen(),
                    watcher.lua_generation(),
                    watcher.applicator_script().to_string(),
                )
            } else {
                (0, 0, String::new())
            }
        };
        let Some(applicator) = applicator_body(&applicator_script) else {
            set_modal_overlay_active(false);
            let _ = eval_active_view_script(hwnd, SUSPEND_SIMODER_UI, "{}");
            break;
        };
        if let Some(base) = base_host_slot().lock().as_ref() {
            sync_luau_authoring_mods(base, lua_generation);
            if let Err(err) = base.tick_ui() {
                emit_log(
                    LogLevel::Warning,
                    LogSourceType::Mod,
                    RESERVED_BASE_MOD_ID,
                    &format!("Simoder-Base UI tick error: {err}"),
                );
                return;
            }
            crate::win32_game_operations::pump_consent_bridge(base);
        }
        let (revision, patches) = runtime.composed_ui_snapshot();
        set_modal_overlay_active(patches.iter().any(|p| p.slot == "modal.overlay"));
        let game_layouts_raw = prepare_native_ui(&patches, &applicator_script, true, |r| {
            runtime.resolve_game_layout(r)
        });
        let game_css_raw_owned = pending_assets_request
            .take()
            .and_then(|request| build_game_css_raw(&request));
        let claim_overlay = claim_overlay_payload();
        let Ok(packet) = build_sync_packet_raw(
            revision,
            reload_gen,
            &patches,
            runtime.ui_actions(),
            game_css_raw_owned.as_ref(),
            Some(&game_layouts_raw),
            claim_overlay.as_deref(),
        ) else {
            return;
        };
        if !EAWEBKIT_VIEW_SEEN.load(Ordering::Acquire) && packet.len() > 131_072 {
            emit_log(
                LogLevel::Info,
                LogSourceType::Loader,
                "simoder.ui",
                &format!(
                    "UI sync packet {} bytes (raw-asset bootstrap; bounded 4 MiB)",
                    packet.len()
                ),
            );
        }
        match execute_eawebkit_packet(hwnd, applicator, &packet) {
            Ok(raw_reply) => match parse_sync_reply(&raw_reply) {
                Ok(reply) => {
                    let recovered = LAST_BRIDGE_ERR
                        .get_or_init(|| Mutex::new(None))
                        .lock()
                        .take()
                        .is_some();
                    if !EAWEBKIT_VIEW_SEEN.swap(true, Ordering::AcqRel) {
                        emit_log(
                            LogLevel::Info,
                            LogSourceType::Loader,
                            "simoder.ui",
                            "Connected Simoder-Base declarative UI bridge to active EAWebKit view",
                        );
                        try_attach_eawebkit_debuglog_hook(true);
                    }
                    for entry in reply.console_logs {
                        let lvl = LogLevel::parse(&entry.level).unwrap_or(LogLevel::Info);
                        emit_log(lvl, LogSourceType::Game, &entry.source, &entry.message);
                    }
                    if let Some(status) = reply.claim_overlay_v1.as_ref() {
                        log_claim_overlay_status(status);
                    }
                    let next_region = reported_identity(reply.active_region_id);
                    let next_city = reported_identity(reply.active_city_uid);
                    let region_changed = next_region != runtime.active_region();
                    if region_changed {
                        runtime.set_active_region(next_region.clone());
                        sync_raw_resources_on_game_thread();
                    }
                    if next_city != runtime.active_city_uid() {
                        // A new city starts from the retail path: its own environment is adopted
                        // below, in this same tick, from its saved state or declared template. A
                        // previous city's scope must not survive into a different city.
                        //
                        // The instance gate may already have republished this load's scope from the
                        // state header; clearing it here is the pre-observation reset that
                        // makes the adoption below a scope change again, so the resource mount and
                        // the overlay re-mount follow on the normal path instead of being skipped
                        // because the scope already matched.
                        //
                        // Unless the load dispatch already published exactly this target's scope
                        // before the engine created its resources:
                        // then this observation is the confirmation, and clearing would force a
                        // pointless retail re-mount for one tick.
                        let pre_published = match (
                            take_dispatched_city(),
                            next_region.as_deref(),
                            next_city.as_deref(),
                        ) {
                            (Some((region, city)), Some(next_region), Some(next_city)) => {
                                next_region.parse::<u32>() == Ok(region)
                                    && next_city.parse::<u32>() == Ok(city)
                            }
                            _ => false,
                        };
                        if !pre_published {
                            let reason = if next_city.is_none() {
                                "no-active-city"
                            } else {
                                "city-identity-changed"
                            };
                            clear_city_scope(
                                global_region_registry(),
                                reason,
                                CityScopeSource::CityObservation,
                            );
                            sync_raw_resources_on_game_thread();
                        }
                        runtime.set_active_city_uid(next_city.clone());
                    }
                    let observed_city = match reply.city_readiness_v1 {
                        Some(CityReadinessObservation::Ready { city }) => {
                            ObservedCity::new(city.region_id.get(), city.city_uid.get())
                        }
                        _ => None,
                    };
                    let next_template = reported_identity(reply.active_region_template);
                    if next_template != runtime.active_region_template() {
                        if let Some(template) = next_template.as_deref() {
                            emit_log(
                                LogLevel::Info,
                                LogSourceType::Loader,
                                "simoder.region",
                                &format!("Region template reported by the UI host: {template}"),
                            );
                        }
                        runtime.set_active_region_template(next_template.clone());
                        // A fresh city's load can start before its own saved state exists, so the
                        // declared template selects the profile already in the region view.
                        if let Some(template) = next_template.as_deref() {
                            adopt_declared_template_environment(runtime, template);
                        }
                    }
                    adopt_observed_city_environment(
                        runtime,
                        observed_city,
                        next_region.as_deref(),
                        next_city.as_deref(),
                    );
                    let prev_obs = runtime.get_ui_observation();
                    let obs_changed = reply
                        .observation
                        .as_ref()
                        .is_some_and(|obs| *obs != prev_obs);
                    if let Some(obs) = reply.observation {
                        let cur_phase = &obs.phase;
                        let mut last_view = LAST_DEV_UI_VIEW
                            .get_or_init(|| Mutex::new((0, String::new())))
                            .lock();
                        let phase_changed = !last_view.1.is_empty() && last_view.1 != *cur_phase;
                        if recovered || last_view.0 != hwnd || last_view.1 != *cur_phase {
                            emit_log(
                                LogLevel::Debug,
                                LogSourceType::Loader,
                                "simoder.ui",
                                &format!(
                                    "UI view phase -> '{cur_phase}' (hwnd=0x{hwnd:X}, recovered={recovered})"
                                ),
                            );
                            *last_view = (hwnd, cur_phase.clone());
                            view_changed = true;
                        }
                        drop(last_view);
                        if phase_changed {
                            match crate::ui_patch_host::classify_ui_view_phase(cur_phase) {
                                crate::ui_patch_host::UiViewPhase::MainMenu => {
                                    clear_city_scope(
                                        global_region_registry(),
                                        "ui-main-menu",
                                        CityScopeSource::CityObservation,
                                    );
                                    sync_raw_resources_on_game_thread();
                                }
                                crate::ui_patch_host::UiViewPhase::RegionView => {
                                    crate::chunk_renderer::runtime::switch_world_space(
                                        crate::chunk_renderer::ChunkWorldSpace::RegionView {
                                            side_meters: crate::chunk_renderer::DEFAULT_REGION_VIEW_SIDE_METERS,
                                        },
                                        None,
                                        "ui-region-view",
                                    );
                                }
                                crate::ui_patch_host::UiViewPhase::CityView => {
                                    crate::region_engine::activation::restore_city_view_space(
                                        global_region_registry(),
                                        "ui-city-view",
                                    );
                                }
                                crate::ui_patch_host::UiViewPhase::Other => {}
                            }
                        }
                        let stage = (cur_phase == "loading").then(|| {
                            reply
                                .loading_stage_v1
                                .unwrap_or(simoder_scripting::LoadingStage::Waiting)
                        });
                        crate::engine_observations::observe_loading_status(
                            stage,
                            reply.loading_work_v1,
                        );
                        runtime.set_ui_observation(obs);
                        {
                            let phase = runtime.get_ui_observation().phase;
                            // Feed the same native-first active identity the exit/save gate uses
                            // (`city_readiness_v1`, UI region/UID fallback) so the consent store
                            // sees a complete, stable active city even though the UI drops its
                            // region context outside the main menu.
                            let identity = crate::game_operations::exit_active_identity(
                                crate::engine_observations::observed_city_identity(),
                                runtime.active_region().as_deref(),
                                runtime.active_city_uid().as_deref(),
                            );
                            crate::win32_game_operations::observe_consent_context(
                                &phase,
                                identity.region_id,
                                identity.city_uid,
                            );
                        }
                    }
                    for observation in reply
                        .engine_events_v1
                        .into_iter()
                        .filter_map(|event| event.engine_payload())
                    {
                        use simoder_scripting::{EngineEventId, EngineEventPayload, LoadingStage};
                        crate::engine_observations::push(observation);
                        if observation == EngineEventPayload::GameLoaded
                            && !crate::engine_observations::supports_event(EngineEventId::CityReady)
                        {
                            crate::engine_observations::push(EngineEventPayload::loading_stage(
                                LoadingStage::Complete,
                            ));
                        }
                    }
                    if let Some(city) = reply.city_readiness_v1 {
                        crate::engine_observations::observe_city(city);
                    }
                    let has_events = !reply.events.is_empty();
                    if has_events {
                        runtime.push_ui_events(reply.events);
                    }
                    let assets_request = reply.game_assets_request_v1.filter(|request| {
                        !request.stylesheets.is_empty()
                            || request.fonts
                            || !request.assets.is_empty()
                    });
                    let needs_assets_now = assets_request.is_some();
                    if let Some(request) = assets_request {
                        pending_assets_request = Some(request);
                    }
                    if !has_events && !obs_changed && !needs_assets_now {
                        break;
                    }
                }
                Err(err) => {
                    emit_log(LogLevel::Warning, LogSourceType::Loader, "simoder.ui", &err);
                    break;
                }
            },
            Err(err) => {
                let mut err_slot = LAST_BRIDGE_ERR.get_or_init(|| Mutex::new(None)).lock();
                match err_slot.as_mut() {
                    Some((prev_msg, _first_ms, _logged)) if *prev_msg == err => {}
                    _ => {
                        emit_log(
                            LogLevel::Debug,
                            LogSourceType::Loader,
                            "simoder.ui",
                            &format!("EAWebKit UI bridge error: {err}"),
                        );
                        *err_slot = Some((err, now_ms, true));
                    }
                }
                break;
            }
        }
    }
    inject_map_icon_scale(hwnd, view_changed);
    refresh_region_templates_ui(hwnd, view_changed);
    crate::win32_dev_ui::dispatch_dev_ui_drag_move(hwnd);
    crate::win32_dev_ui::sync_dev_ui_mods_on_tick(hwnd, view_changed);
    let app_wins = runtime.app_windows_snapshot();
    let app_script = {
        let guard = base_hot_reload_slot().lock();
        if let Some(watcher) = guard.as_ref() {
            watcher.applicator_script().to_string()
        } else {
            String::new()
        }
    };
    crate::app_windows::sync_win32_app_windows(&app_wins, &app_script);
}

/// Return the cached raw Claim City payload sent to Base UI, keyed by registry content.
///
/// The payload is raw validated data ([`crate::region_engine::claim_ratings`]); Base UI owns the
/// retail Claim City row composition and injection. `None` means no custom template (quiet) so the
/// sync packet omits `claimOverlay`.
fn claim_overlay_payload() -> Option<Arc<ClaimOverlayPayload>> {
    type ClaimOverlayCache = Mutex<Option<(u64, Arc<ClaimOverlayPayload>)>>;
    static CACHE: OnceLock<ClaimOverlayCache> = OnceLock::new();
    let registry = global_claim_ratings().lock();
    if registry.is_empty() {
        return None;
    }
    let signature = registry.content_fingerprint();
    let mut cache = CACHE.get_or_init(|| Mutex::new(None)).lock();
    if let Some((cached, payload)) = cache.as_ref()
        && *cached == signature
    {
        return Some(Arc::clone(payload));
    }
    let payload = Arc::new(registry.overlay_payload()?);
    *cache = Some((signature, Arc::clone(&payload)));
    Some(payload)
}

/// Log Base UI's Claim City overlay outcome once per outcome, like the previous host pipeline.
fn log_claim_overlay_status(status: &crate::ui_patch_host::ClaimOverlayStatus) {
    match status.status.as_str() {
        "applied" => log_ui_once(
            "simoder.region",
            &format!(
                "claim-overlay:applied:{}:{}",
                status.templates, status.cities
            ),
            LogLevel::Info,
            &format!(
                "claim-overlay: Base applied templates={} cities={}",
                status.templates, status.cities
            ),
        ),
        "registry-missing" => log_ui_once(
            "simoder.region",
            "claim-overlay:registry-missing",
            LogLevel::Info,
            "claim-overlay: Base deferred: kRegionalDefaultCityInfo registry missing in the active view",
        ),
        "error" => log_ui_once(
            "simoder.region",
            &format!(
                "claim-overlay:error:{}",
                status.message.as_deref().unwrap_or("unknown")
            ),
            LogLevel::Warning,
            &format!(
                "claim-overlay: Base script error: {}",
                status.message.as_deref().unwrap_or("unknown")
            ),
        ),
        other => log_ui_once(
            "simoder.region",
            &format!("claim-overlay:unexpected:{other}"),
            LogLevel::Warning,
            &format!("claim-overlay: Base returned an unexpected status: {other}"),
        ),
    }
}

/// Per-view retry state for the residual host map-icon scaling adapter.
#[derive(Default)]
struct MapIconOverlayState {
    key: Option<(usize, String, u64)>,
    attempts: u8,
    next_attempt_ms: u64,
}

/// Install the residual host map-icon footprint/art scaling adapter
/// ([`crate::region_engine::map_icon_scale`]) in the active view.
///
/// The Claim City row itself is now composed and applied by Base UI from the sync packet's
/// `claimOverlay` data; the icon footprint/art/zoom presentation remains a documented host-owned
/// residual (BND-07 follow-up). It is evaluated through the generic EAWebKit eval primitive,
/// bounded per view and signature, with periodic re-application after success because a city load
/// can replace the page.
fn inject_map_icon_scale(hwnd: usize, view_changed: bool) {
    if !is_eawebkit_bridge_ready() {
        return;
    }
    let (content_fingerprint, art_available, templates) = {
        let registry = global_claim_ratings().lock();
        if registry.is_empty() {
            return;
        }
        (
            registry.content_fingerprint(),
            crate::resource_bridge::host_icon_overlay_available(),
            registry.templates().to_vec(),
        )
    };
    let signature = content_fingerprint ^ (u64::from(art_available) << 63);
    let timing = MapIconTiming::from_env();
    let phase = global_simoder_runtime().get_ui_observation().phase;
    let now_ms = unix_time_ms();
    static STATE: OnceLock<Mutex<MapIconOverlayState>> = OnceLock::new();
    let state = STATE.get_or_init(|| Mutex::new(MapIconOverlayState::default()));
    let mut state = state.lock();
    if view_changed {
        *state = MapIconOverlayState::default();
    }
    let key = (hwnd, phase, signature);
    if state.key.as_ref() != Some(&key) {
        state.key = Some(key);
        state.attempts = 0;
        state.next_attempt_ms = 0;
    }
    if state.attempts >= timing.max_attempts || now_ms < state.next_attempt_ms {
        return;
    }
    state.attempts = state.attempts.saturating_add(1);
    let body =
        crate::region_engine::map_icon_scale::install_script_with_art(&templates, art_available);
    let script = format!(
        "(function(p){{{body}try{{simoderInstallMapIconScale(simcity);}}catch(ignore){{}}return \"ok\";}})"
    );
    match eval_active_view_script(hwnd, &script, "{}") {
        Ok(_) => {
            state.attempts = 0;
            state.next_attempt_ms = now_ms.saturating_add(timing.reapply_ms);
        }
        Err(_) => {
            state.next_attempt_ms = now_ms.saturating_add(timing.retry_ms);
        }
    }
}

/// Emit one UI-bridge log line per `(source, key)` so a bounded retry loop cannot flood the log.
fn log_ui_once(source: &str, key: &str, level: LogLevel, message: &str) {
    static LAST: OnceLock<Mutex<Option<String>>> = OnceLock::new();
    let mut last = LAST.get_or_init(|| Mutex::new(None)).lock();
    let dedupe_key = format!("{source}:{key}");
    if last.as_deref() == Some(dedupe_key.as_str()) {
        return;
    }
    *last = Some(dedupe_key);
    emit_log(level, LogSourceType::Loader, source, message);
}

/// Refresh the launcher's cached `RegionTemplates` / `PlayingRegions` data after a live region-mod
/// enable/disable (see [`crate:region_engine:region_template_refresh`]).
///
/// The startup declaration pass is already reflected by the launcher preload, so the first observed
/// non-zero declaration epoch only establishes the baseline. A later epoch (a live re-apply)
/// evaluates the strict-ES5 refresh script in the active view; a non-launcher view or a failed
/// refresh retries on a bounded, throttled schedule, and a view change re-arms the attempt budget.
/// Success is logged once per epoch; failures are logged once per epoch and level.
fn refresh_region_templates_ui(hwnd: usize, view_changed: bool) {
    if !is_eawebkit_bridge_ready() {
        return;
    }
    let epoch = global_simoder_runtime().region_declaration_epoch();
    if epoch == 0 {
        return;
    }
    static STATE: OnceLock<Mutex<RegionTemplateRefreshState>> = OnceLock::new();
    let state = STATE.get_or_init(|| Mutex::new(RegionTemplateRefreshState::new()));
    let mut state = state.lock();
    if view_changed {
        state.reset_attempts();
    }
    let now_ms = unix_time_ms();
    if !state.should_attempt(epoch, now_ms) {
        return;
    }
    let (level, kind, message) = match eval_active_view_script(
        hwnd,
        REGION_TEMPLATE_REFRESH_SCRIPT,
        "{}",
    ) {
        Ok(reply) => {
            let outcome = parse_region_template_refresh_reply(&reply);
            let _ = state.record(epoch, &outcome);
            match outcome {
                RegionTemplateRefreshOutcome::Applied { templates, regions } => (
                    LogLevel::Info,
                    "applied",
                    format!(
                        "region-templates: launcher caches refreshed templates={templates} regions={}",
                        regions.map_or_else(|| "unchanged".to_string(), |count| count.to_string())
                    ),
                ),
                RegionTemplateRefreshOutcome::NoClient
                | RegionTemplateRefreshOutcome::NoLauncher => (
                    LogLevel::Debug,
                    "deferred",
                    "region-templates: launcher view not active; refresh deferred".to_string(),
                ),
                RegionTemplateRefreshOutcome::NoTemplates => (
                    LogLevel::Warning,
                    "no-templates",
                    "region-templates: native RegionTemplates query returned no template table"
                        .to_string(),
                ),
                RegionTemplateRefreshOutcome::Error(error) => (
                    LogLevel::Warning,
                    "error",
                    format!("region-templates: refresh script error: {error}"),
                ),
                RegionTemplateRefreshOutcome::Unexpected(reply) => (
                    LogLevel::Warning,
                    "unexpected",
                    format!("region-templates: refresh returned an unexpected reply: {reply}"),
                ),
            }
        }
        Err(err) => (
            LogLevel::Debug,
            "transport",
            format!("region-templates: refresh not evaluated yet: {err}"),
        ),
    };
    log_ui_once(
        "simoder.region",
        &format!("region-templates:{epoch}:{kind}"),
        level,
        &message,
    );
}

/// Immediately process pending `AppWindow` events in `Simoder-Base` and push
/// updated window specs to WebView2 without waiting for the game thread's WndProc.
pub(crate) fn dispatch_app_window_events_now() {
    if LOADER_STOPPING.load(Ordering::Acquire) {
        return;
    }
    let runtime = global_simoder_runtime();
    let (reload_gen, applicator_script) = {
        let guard = base_hot_reload_slot().lock();
        if let Some(watcher) = guard.as_ref() {
            (
                watcher.lua_generation(),
                watcher.applicator_script().to_string(),
            )
        } else {
            (0, String::new())
        }
    };
    if let Some(base) = base_host_slot().lock().as_ref() {
        sync_luau_authoring_mods(base, reload_gen);
        if let Err(err) = base.tick_ui() {
            emit_log(
                LogLevel::Warning,
                LogSourceType::Mod,
                RESERVED_BASE_MOD_ID,
                &format!("Simoder-Base AppWindow tick error: {err}"),
            );
            return;
        }
        crate::win32_game_operations::pump_consent_bridge(base);
    }
    let app_wins = runtime.app_windows_snapshot();
    crate::app_windows::sync_win32_app_windows(&app_wins, &applicator_script);
}
