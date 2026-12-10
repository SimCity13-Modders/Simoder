#![forbid(unsafe_code)]

//! Owning-thread UI synchronization, `Simoder-Base` host lifecycle, hot-reload,
//! sandboxed third-party Luau mod loading, and `EAWebKit` patch dispatch.

use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, OnceLock};

use parking_lot::Mutex;
use simoder_core::{LogLevel, LogSourceType};
use simoder_mods::{
    DEBUG_TOOLS, DEBUG_TOOL_RESOURCE_OWNER, KeybindDescriptor, KeybindSnapshotEntry, PROP_TYPE_ID,
    RESERVED_BASE_MOD_ID, TOOL_GROUP, build_retail_debug_tool_resources,
};

use crate::base_bridge::{BaseRuntimeHost, ModsActionBackend, UiStateHost};
use crate::base_hot_reload::{
    BaseHotReloadState, ScriptFingerprint, ScriptModChanges, is_javascript_code_edit,
    javascript_definition, javascript_limits,
    validate_script_candidate,
};
use crate::base_ui_js_host::BaseUiQuickJsHost;
use crate::eawebkit_bridge::{
    eval_active_view_script, execute_eawebkit_packet, is_eawebkit_bridge_ready,
};
use crate::luau_mod_enable;
use crate::proxy_ffi::global_simoder_runtime;
use crate::region_engine::{
    EnvironmentAdoption, adopt_city_environment, global_region_registry,
    save_environments::{
        ObservedCity, SaveEnvironmentOutcome, SaveFileFailure, SaveScope, ScanLimit,
        adoption_scope, scan_city_environments, scan_region_environments,
    },
    save_root::simcity_save_root,
};
use crate::resource_bridge::{is_resource_bridge_ready, sync_in_memory_raw_resources};
use crate::script_scanner::start_script_scan;
use crate::runtime::ModsUiSnapshot;
use crate::ui_patch_host::{
    CityReadinessObservation, applicator_body, build_sync_packet_ext, parse_sync_reply,
    prepare_native_ui,
};
use crate::win32_console::unix_time_ms;
use crate::win32_loader::{LOADER_STOPPING, emit_log, try_attach_eawebkit_debuglog_hook};
use crate::win32_native::{approve_and_load_native_mod, deny_native_mod, revoke_native_mod};
use crate::win32_script_runtime::{
    init_cross_mod_bridge, publish_javascript, remove_javascript, replace_javascript, tick_javascript,
};
use crate::typescript_build::TypeScriptBuild;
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
    guard.as_ref().map(|watcher| watcher.changes.iter().filter(|(_, status)| status.is_javascript).map(|(id, status)| {
        serde_json::json!({
            "modId": id,
            "language": status.language,
            "pending": status.initial_scan || status.build.is_some() || status.retry_typescript,
            "lastError": status.last_error,
        })
    }).collect()).unwrap_or_default()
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

    fn set_enabled(&self, mod_id: &str, enabled: bool) -> Result<(), String> {
        global_simoder_runtime().with_mod_manager_mut(|maybe| {
            let mgr = maybe.ok_or_else(|| "ModManager unavailable".to_string())?;
            mgr.set_enabled(mod_id, enabled).map_err(|e| e.to_string())
        })?;
        LUAU_MODS_DIRTY.store(true, Ordering::Release);
        sync_raw_resources_on_game_thread();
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
        LUAU_MODS_DIRTY.store(true, Ordering::Release);
        sync_raw_resources_on_game_thread();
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
    let overrides = runtime.active_region().map(|region| runtime.get_region_mods(&region)).unwrap_or_default();
    let packages = runtime.with_mod_manager_mut(|manager| {
        manager.map(|mgr| mgr.effective_script_mods(&overrides)).unwrap_or_default()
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
            let same = previous.path == root && previous.revision == revision
                && previous.is_javascript == is_js;
            if !same && previous.is_javascript && !is_js {
                remove_javascript(&id);
            }
            same
        });
        let compiler_full = is_ts && !previous.as_ref().is_some_and(|state| state.build.is_some())
            && watcher.changes.values().chain(desired.values()).filter(|state| state.build.is_some()).count()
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
                        let definition = javascript_definition(
                            &id, "scripts/__compiled.js".into(), bundle.javascript, Vec::new(), limits,
                        );
                        publish_javascript(&root, revision, &fingerprint, &definition, Some((&script.entry, &bundle.fingerprint, &bundle.source_map)))
                    });
                    if result.is_ok() {
                        status.changes.accept(fingerprint);
                    } else if result.as_ref().is_err_and(|error| error.contains("changed during") || error.contains("files changed during")) {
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
                    Err(error) if error == "script scanner is busy" => {},
                    Err(error) => { status.last_error = Some(error.clone()); emit_log(LogLevel::Warning, LogSourceType::Mod, &id, &error); },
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
                    || fingerprint.keys().any(|path| path.starts_with("scripts/") && path.to_ascii_lowercase().ends_with(".jsx"));
                if uses_compiler {
                    if first || status.retry_typescript || edits.as_deref().is_some_and(|paths| paths.iter().all(|path|
                        is_script_asset(path) || is_compilable_code_edit(path, is_ts))) {
                        match start_typescript_build(&root, &script.entry, revision) {
                            Ok(build) => { status.build = Some((build, fingerprint)); status.retry_typescript = false; },
                            Err(error) => {
                                if error == "TypeScript compiler is busy" { status.retry_typescript = true; }
                                status.last_error = Some(error.clone());
                                log_javascript_activation(&id, Err(error));
                            },
                        }
                    } else if edits.is_some() {
                        status.last_error = Some("package data changed; package reload is required".into());
                        log_javascript_activation(&id, Err("package data changed; package reload is required".into()));
                    }
                } else if is_js && (first || edits.as_deref().is_some_and(|paths| {
                    let code: Vec<_> = paths.iter().filter(|path| !is_script_asset(path)).cloned().collect();
                    code.is_empty() || is_javascript_code_edit(&code)
                })) {
                    let result = replace_javascript(&id, &root, &script, revision, &fingerprint);
                    if result.is_ok() {
                        status.changes.accept(fingerprint);
                    }
                    status.last_error = result.as_ref().err().cloned();
                    log_javascript_activation(&id, result);
                } else if let Some(paths) = edits {
                    if !is_js && paths.iter().all(|path| path == &script.entry
                        || (path.starts_with("scripts/") && path.ends_with(".luau"))
                        || is_script_asset(path)) {
                        let generation = NEXT_LUAU_GENERATION.fetch_add(1, Ordering::Relaxed);
                        let region = runtime.active_region();
                        let result = host.reload_luau_mod(
                            &id, generation, &root, &script.resolved_path, |draft| {
                                crate::win32_script_runtime::publish_if_current(
                                    &id, &root, revision, &fingerprint, region.as_deref(), false,
                                    || runtime.publish_mod_reload(draft),
                                )
                            },
                        );
                        if result.is_ok() {
                            status.changes.accept(fingerprint);
                        }
                        let (level, message) = match result {
                            Ok(()) => (LogLevel::Info, format!("Activated Luau generation {generation}")),
                            Err(error) => (LogLevel::Warning, format!("Luau generation rejected: {error}")),
                        };
                        emit_log(level, LogSourceType::Mod, &id, &message);
                        desired.insert(id, status);
                        continue;
                    }
                    let (level, message) = match validate_script_candidate(
                        base_dir, &id, &root, runtime.get_ui_observation(),
                    ) {
                        Ok(()) => (LogLevel::Info, format!(
                            "Script edit detected ({} files); live generation retained",
                            paths.len()
                        )),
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
    let (_, current) = simoder_mods::load_stable_candidate(root).map_err(|error| error.to_string())?;
    if current != revision {
        return Err("manifest or declared assets changed; package reload is required".into());
    }
    TypeScriptBuild::start(root, entry)
}

/// Keep initialization diagnostics attached to the script mod rather than Base.
fn log_javascript_activation(id: &str, outcome: Result<u64, String>) {
    let (level, message) = match outcome {
        Ok(generation) => (LogLevel::Info, format!("Activated JavaScript generation {generation}")),
        Err(error) => (LogLevel::Warning, format!("JavaScript generation rejected: {error}")),
    };
    emit_log(level, LogSourceType::Mod, id, &message);
}

/// Reconcile the enabled sandboxed Luau authoring mods with the loaded generations.
///
/// The set difference is [`luau_mod_enable::plan_actions`]; this function only performs the
/// filesystem validation and the `Simoder-Base` calls. Enablement is decided by
/// [`IntegratedSimoderRuntime::enabled_luau_authoring_mods`], so a script-only mod without UI
/// patches is loaded like any other. One failing mod is logged and does not stop the pass.
fn sync_luau_authoring_mods(base: &BaseRuntimeHost, reload_gen: u64) {
    if !LUAU_MODS_DIRTY.swap(false, Ordering::AcqRel) {
        return;
    }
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
        let Ok(meta) = fs::symlink_metadata(&entry_path) else {
            emit_log(
                LogLevel::Warning,
                LogSourceType::Mod,
                &mod_id,
                &format!("Luau script entry missing: '{}'", entry_path.display()),
            );
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            emit_log(
                LogLevel::Warning,
                LogSourceType::Mod,
                &mod_id,
                &format!(
                    "Rejected invalid/symlink Luau entry: '{}'",
                    entry_path.display()
                ),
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
                &mod_id,
                &mod_id,
                generation,
                mod_dir,
                &entry_key,
                "onEnable",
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
            base.run_sandboxed_mod_script(
                &mod_id,
                generation,
                &source,
                "onEnable",
            )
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
        (watcher.reload_gen(), watcher.applicator_script().to_string())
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
    }

    let assets = crate::app_windows::game_assets::shared_game_assets()?;
    let mut bytes = assets.read_scrui_runtime_js()?;
    let (revision, patches) = runtime.composed_ui_snapshot();
    let game_layouts = prepare_native_ui(&patches, &applicator_script, true, |r| {
        runtime.resolve_game_layout(r)
    });
    let packet = build_sync_packet_ext(
        revision,
        reload_gen,
        &patches,
        runtime.skip_intro_requested(),
        None,
        game_layouts,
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
    if !resources
        .iter()
        .any(|r| r.id.eq_ignore_ascii_case("67771F5C:40464200:000000007D14BE70"))
        && let Some(bootstrap) = build_scrui_bootstrap_resource()
    {
        resources.push(bootstrap);
    }
    match sync_in_memory_raw_resources(&resources) {
        Ok(Some(count)) => emit_log(
            LogLevel::Info,
            LogSourceType::Loader,
            "simoder.resources",
            &format!("Synchronized {count} in-memory raw resources with IResourceManager"),
        ),
        Ok(None) => {}
        Err(err) => emit_log(
            LogLevel::Warning,
            LogSourceType::Loader,
            "simoder.resources",
            &format!("In-memory raw-resources sync deferred/failed: {err}"),
        ),
    }
}

/// Install the retail debug-tool overlay (`simoder.devtools.debug_tools`) by locating the base
/// retail package, building the three owner-scoped replacements, and re-synchronizing in-memory
/// raw resources on the owning game thread. Returns the patch summary and an honest
/// `selectableVerified` flag (`false` until in-game qualification proves the tools execute).
pub(crate) fn install_debug_tool_overlay(category: u32, ui_category: u32) -> Result<String, String> {
    let runtime = global_simoder_runtime();
    let game_root = runtime
        .game_root()
        .ok_or_else(|| "game root is not available yet".to_string())?;
    let base_package = locate_debug_tool_base_package(&game_root.join("SimCityData"))
        .ok_or_else(|| {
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

/// The save scope most recently adopted in this process.
///
/// A scan runs only when the scope changes, never per UI tick. An absent identity leaves the
/// remembered scope in place: re-entering the same city needs no second scan, and losing the
/// observation must not disturb a selection that is still correct.
static LAST_ADOPTION_SCOPE: OnceLock<Mutex<Option<SaveScope>>> = OnceLock::new();

/// Adopt the environment of the city the runtime observed, or of its reported fallback (`#52`).
///
/// [`adoption_scope`] decides the source order: the native `city_readiness_v1` observation first,
/// the UI-reported city slot second, and the region-wide scan last. Only a scope change starts a
/// scan; [`adopt_saved_city_environment`] alone decides whether the registry may change, so an
/// absent city never clears the active selection.
fn adopt_observed_city_environment(
    observed: Option<ObservedCity>,
    reported_region_id: Option<&str>,
    reported_city_uid: Option<&str>,
) {
    let Some(scope) = adoption_scope(observed, reported_region_id, reported_city_uid) else {
        return;
    };
    {
        let mut last = LAST_ADOPTION_SCOPE
            .get_or_init(|| Mutex::new(None))
            .lock();
        if *last == Some(scope) {
            return;
        }
        *last = Some(scope);
    }
    adopt_saved_city_environment(scope);
}

/// Adopt the environment stored in the saves of the city or region the runtime just entered
/// (`#52`).
///
/// The save root is resolved and cached by [`simcity_save_root`].
///
/// [`SaveScope::City`] reads only that city's `<regionId>/<cityUid>/` saves — real multi-city
/// regions store a different environment per city, so the region-wide scan reports ambiguity
/// there. [`SaveScope::Region`] stays as the fallback for when no city identity is available,
/// which remains valid for single-city regions.
///
/// Adoption is deliberately narrow: only [`SaveEnvironmentOutcome::Single`] touches the registry.
/// A missing directory, unreadable saves, or disagreeing saves log one `Debug` line and leave the
/// registry untouched — absence of data is not evidence that the city is vanilla, and clearing a
/// selection on it would silently change another city's dimensions. Save entries that could not
/// contribute are summarized without exposing absolute user paths.
fn adopt_saved_city_environment(scope: SaveScope) {
    const SOURCE: &str = "simoder.region";
    let label = match scope {
        SaveScope::City { region_id, city_uid } => format!("city {city_uid} of region {region_id}"),
        SaveScope::Region { region_id } => format!("region {region_id}"),
    };
    let Some(save_root) = simcity_save_root() else {
        emit_log(
            LogLevel::Debug,
            LogSourceType::Loader,
            SOURCE,
            &format!(
                "Saved city environment skipped for {label}: no SimCity save directory could be resolved"
            ),
        );
        return;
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
                SOURCE,
                &format!("Saved city environment skipped for {label}: {error}"),
            );
            return;
        }
    };
    let skipped = describe_save_failures(&scan.failures, scan.limit_reached);
    match scan.outcome {
        SaveEnvironmentOutcome::Single(environment) => {
            let adoption = adopt_city_environment(global_region_registry(), u64::from(environment));
            let outcome = match adoption {
                EnvironmentAdoption::Activated(profile) => format!(
                    "activated its registered {}-m profile",
                    profile.side_meters()
                ),
                EnvironmentAdoption::VanillaUnregistered => {
                    "no mod registered that environment, so vanilla dimensions apply".to_string()
                }
            };
            emit_log(
                LogLevel::Info,
                LogSourceType::Loader,
                SOURCE,
                &format!(
                    "Adopted environment {environment:#010X} from the saved city state of {label}: {outcome}{skipped}"
                ),
            );
        }
        SaveEnvironmentOutcome::None => emit_log(
            LogLevel::Debug,
            LogSourceType::Loader,
            SOURCE,
            &format!(
                "Saved city environment skipped for {label}: no readable save state{skipped}"
            ),
        ),
        SaveEnvironmentOutcome::Ambiguous { environments } => {
            let candidates = environments
                .iter()
                .map(|environment| format!("{environment:#010X}"))
                .collect::<Vec<_>>()
                .join(", ");
            emit_log(
                LogLevel::Debug,
                LogSourceType::Loader,
                SOURCE,
                &format!(
                    "Saved city environment skipped for {label}: saved states disagree ({candidates}); leaving the active selection untouched{skipped}"
                ),
            );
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
    #[cfg(all(target_arch = "x86", feature = "engine-hook-probe"))]
    crate::win32_engine_hook_probe::report();
    sync_raw_resources_on_game_thread();
    let runtime = global_simoder_runtime();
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
        let enabled = SCRIPT_MOD_CHANGES.lock().as_ref().is_some_and(|state| state.hot_reload);
        match if enabled {
            watcher.check_and_reload(host, Arc::new(runtime), Arc::new(Win32ModsBackend))
        } else { Ok(None) } {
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
            LogLevel::Warning, LogSourceType::Loader, "engine-events",
            &format!("Native engine event queue evicted {dropped} observations"),
        );
    }
    for payload in &observations {
        let outcome = runtime.with_script_scheduler_mut(|scheduler| {
            scheduler.publish_engine_event(payload)
        });
        for error in outcome.diagnostics {
            emit_log(LogLevel::Warning, LogSourceType::Mod, "engine-events", &error);
        }
    }
    let errors = base_host_slot().lock().as_ref()
        .map(|base| base.dispatch_engine_observations(&observations))
        .unwrap_or_default();
    for error in errors {
        emit_log(LogLevel::Warning, LogSourceType::Mod, RESERVED_BASE_MOD_ID, &error);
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
    let mut send_game_css = false;

    for _pass in 0..2 {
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
        }
        let (revision, patches) = runtime.composed_ui_snapshot();
        set_modal_overlay_active(patches.iter().any(|p| p.slot == "modal.overlay"));
        let game_layouts = prepare_native_ui(&patches, &applicator_script, true, |r| {
            runtime.resolve_game_layout(r)
        });
        let game_css_owned = if send_game_css {
            send_game_css = false;
            crate::app_windows::game_assets::shared_game_assets()
                .map(|p| p.launcher_stylesheet_bundle().to_string())
                .filter(|s| !s.is_empty())
        } else {
            None
        };
        let Ok(packet) = build_sync_packet_ext(
            revision,
            reload_gen,
            &patches,
            runtime.skip_intro_requested(),
            game_css_owned.as_deref(),
            game_layouts,
        ) else {
            return;
        };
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
                    let next_region = reported_identity(reply.active_region_id);
                    let next_city = reported_identity(reply.active_city_uid);
                    let region_changed = next_region != runtime.active_region();
                    if region_changed {
                        runtime.set_active_region(next_region.clone());
                        sync_raw_resources_on_game_thread();
                    }
                    if next_city != runtime.active_city_uid() {
                        runtime.set_active_city_uid(next_city.clone());
                    }
                    let observed_city = match reply.city_readiness_v1 {
                        Some(CityReadinessObservation::Ready { city }) => {
                            ObservedCity::new(city.region_id.get(), city.city_uid.get())
                        }
                        _ => None,
                    };
                    adopt_observed_city_environment(
                        observed_city,
                        next_region.as_deref(),
                        next_city.as_deref(),
                    );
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
                        runtime.set_active_region_template(next_template);
                    }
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
                        let stage = (cur_phase == "loading")
                            .then(|| reply.loading_stage_v1.unwrap_or(simoder_scripting::LoadingStage::Waiting));
                        crate::engine_observations::observe_loading_status(stage, reply.loading_work_v1);
                        runtime.set_ui_observation(obs);
                    }
                    for observation in reply.engine_events_v1.into_iter().filter_map(|event| event.engine_payload()) {
                        use simoder_scripting::{EngineEventId, EngineEventPayload, LoadingStage};
                        crate::engine_observations::push(observation);
                        if observation == EngineEventPayload::GameLoaded
                            && !crate::engine_observations::supports_event(EngineEventId::CityReady)
                        {
                            crate::engine_observations::push(EngineEventPayload::loading_stage(LoadingStage::Complete));
                        }
                    }
                    if let Some(city) = reply.city_readiness_v1 {
                        crate::engine_observations::observe_city(city);
                    }
                    let has_events = !reply.events.is_empty();
                    if has_events {
                        runtime.push_ui_events(reply.events);
                    }
                    let needs_css_now = reply.needs_game_css
                        && crate::app_windows::game_assets::shared_game_assets()
                            .is_some_and(|p| !p.launcher_stylesheet_bundle().is_empty());
                    if needs_css_now {
                        send_game_css = true;
                    }
                    if !has_events && !obs_changed && !needs_css_now {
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
    }
    let app_wins = runtime.app_windows_snapshot();
    crate::app_windows::sync_win32_app_windows(&app_wins, &applicator_script);
}
