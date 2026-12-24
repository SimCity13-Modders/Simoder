//! Run ordinary JavaScript mods in the shared scheduler on the game thread.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use parking_lot::Mutex;
use simoder_core::{LogLevel, LogSourceType};
use simoder_mods::{ModFingerprint, ScriptModConfig, load_stable_candidate};
use simoder_scripting::vm::ExternalCrossModBridge;
use simoder_scripting::{
    DueDelayedCall, HookValue, InterfaceDescriptor, ModIdentity, PropHostAccess, SchedulerTickSink,
    ScriptDefinition, ScriptError, ScriptPatchCommand, SimulationClockSample,
};

use crate::base_hot_reload::{
    ScriptFingerprint, is_typescript_runtime_input, read_javascript_definition,
    scan_script_mod_fingerprint, scan_typescript_runtime_inputs,
};
use crate::proxy_ffi::global_simoder_runtime;
use crate::win32_loader::emit_log;

const COMPILED_JS_ENTRY: &str = "scripts/__compiled.js";
const QUICKJS_WRAPPER_LINES: u32 = 3;

static SCRIPT_SOURCE_MAPS: OnceLock<Mutex<BTreeMap<String, String>>> = OnceLock::new();

fn source_maps() -> &'static Mutex<BTreeMap<String, String>> {
    SCRIPT_SOURCE_MAPS.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn remap_mod_error(mod_id: &str, source_map: Option<&str>, error: String) -> String {
    if let Some(map) = source_map {
        return simoder_typescript::remap_stack_trace(
            &error,
            COMPILED_JS_ENTRY,
            map,
            QUICKJS_WRAPPER_LINES,
        );
    }
    let guard = source_maps().lock();
    if let Some(map) = guard.get(mod_id) {
        return simoder_typescript::remap_stack_trace(
            &error,
            COMPILED_JS_ENTRY,
            map,
            QUICKJS_WRAPPER_LINES,
        );
    }
    error
}

/// Publish code only when the package and active declarative definition still match.
pub(crate) fn replace_javascript(
    id: &str,
    root: &Path,
    script: &ScriptModConfig,
    revision: ModFingerprint,
    fingerprint: &ScriptFingerprint,
) -> Result<u64, String> {
    let definition = read_javascript_definition(root, id, script)?;
    publish_javascript(root, revision, fingerprint, &definition, None)
}

/// Commit a scheduler candidate from direct JS or a completed TypeScript/JSX build.
pub(crate) fn publish_javascript(
    root: &Path,
    revision: ModFingerprint,
    fingerprint: &ScriptFingerprint,
    definition: &ScriptDefinition,
    typescript: Option<(&str, &str, &str)>,
) -> Result<u64, String> {
    let mut definition = definition.clone();
    definition.assets = crate::script_assets::load(root)?;
    let id = &definition.mod_id;
    let source_map = typescript.map(|(_, _, map)| map);
    let runtime = global_simoder_runtime();
    let region = runtime.active_region();
    let prop_policy = runtime.prop_access_policy_for_mod(id);
    let prop_host = runtime.prop_host();
    let outcome = runtime.with_script_scheduler_mut(|scheduler| {
        let candidate = scheduler
            .stage_script(
                &definition,
                PropHostAccess::Attached {
                    observer: Arc::clone(&prop_host)
                        as Arc<dyn simoder_scripting::PropObserver>,
                    policy: prop_policy,
                },
            )
            .map_err(|error| remap_mod_error(id, source_map, error.to_string()))?;
        let result = (|| {
            if let Some((entry, expected, _)) = typescript {
                let current = simoder_typescript::source_fingerprint(root, entry)
                    .map_err(|error| error.to_string())?;
                if current != expected {
                    return Err("TypeScript inputs changed during initialization".into());
                }
            }
            publish_if_current(
                id,
                root,
                revision,
                fingerprint,
                region.as_deref(),
                typescript.is_some(),
                || {
                    scheduler
                        .commit_staged_checked(&candidate, |commands| {
                            if !prop_policy.can_write && !commands.is_empty() {
                                return Err(ScriptError::PermissionDenied(format!(
                                    "PermissionDenied: mod '{id}' does not declare the 'props.write' capability in its manifest"
                                )));
                            }
                            prop_host
                                .replace_owner_script_commands(id, commands)
                                .map(|_| ())
                        })
                        .map_err(|error| remap_mod_error(id, source_map, error.to_string()))
                },
            )
        })();
        if result.is_err() {
            let _ = scheduler.discard_staged(&candidate);
        }
        result
    })?;
    {
        let mut maps = source_maps().lock();
        if let Some(map) = source_map {
            maps.insert(id.clone(), map.to_owned());
        } else {
            maps.remove(id);
        }
    }
    for line in outcome.startup_logs {
        emit_log(LogLevel::Info, LogSourceType::Mod, id, &line);
    }
    Ok(outcome.identity.generation.get())
}

/// Commit a generation only while its package, active region and effective enablement match.
pub(crate) fn publish_if_current<T>(
    id: &str,
    root: &Path,
    revision: ModFingerprint,
    fingerprint: &ScriptFingerprint,
    region: Option<&str>,
    typescript: bool,
    commit: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    let (_, current) = load_stable_candidate(root).map_err(|error| error.to_string())?;
    if current != revision {
        return Err("manifest or game resource changed; package reload required".into());
    }
    let current = if typescript {
        scan_typescript_runtime_inputs(root)?
    } else {
        scan_script_mod_fingerprint(root)?
    };
    let expected = if typescript {
        fingerprint
            .iter()
            .filter(|(name, _)| is_typescript_runtime_input(name))
            .map(|(name, hash)| (name.clone(), *hash))
            .collect()
    } else {
        fingerprint.clone()
    };
    if current != expected {
        return Err("files changed during script initialization".into());
    }
    let runtime = global_simoder_runtime();
    if runtime.active_region().as_deref() != region {
        return Err("active region changed during script initialization".into());
    }
    let overrides = region
        .map(|region| runtime.get_region_mods(region))
        .unwrap_or_default();
    runtime.with_mod_manager_mut(|manager| {
        let active = manager
            .into_iter()
            .flat_map(|manager| manager.effective_script_mods(&overrides))
            .any(|(owner, path, _, version)| owner == id && path == root && version == revision);
        if !active {
            return Err("mod enablement or revision changed during script initialization".into());
        }
        commit()
    })
}

/// Revoke the active JavaScript generation on effective disable.
pub(crate) fn remove_javascript(id: &str) {
    source_maps().lock().remove(id);
    let outcome =
        global_simoder_runtime().with_script_scheduler_mut(|scheduler| scheduler.remove_mod(id));
    global_simoder_runtime()
        .prop_host()
        .clear_owner_script_overrides(id);
    if let Some(outcome) = outcome {
        for line in outcome.final_logs {
            emit_log(LogLevel::Info, LogSourceType::Mod, id, &line);
        }
        if let Some(error) = outcome.disable_error {
            emit_log(
                LogLevel::Warning,
                LogSourceType::Mod,
                id,
                &error.to_string(),
            );
        }
    }
}

struct LiveScriptSink;

impl SchedulerTickSink for LiveScriptSink {
    fn on_log(&mut self, identity: &ModIdentity, message: &str) {
        emit_log(
            LogLevel::Info,
            LogSourceType::Mod,
            &identity.mod_id,
            message,
        );
    }

    fn on_patch_commands(
        &mut self,
        identity: &ModIdentity,
        commands: Vec<ScriptPatchCommand>,
    ) -> Result<(), String> {
        let runtime = global_simoder_runtime();
        let policy = runtime.prop_access_policy_for_mod(&identity.mod_id);
        if !policy.can_write {
            return Err(format!(
                "PermissionDenied: mod '{}' does not declare the 'props.write' capability in its manifest",
                identity.mod_id
            ));
        }
        runtime
            .prop_host()
            .commit_script_commands(&identity.mod_id, &commands)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    fn on_delayed_call(&mut self, _: DueDelayedCall) -> Result<(), String> {
        Ok(())
    }
}

/// Register the `Simoder-Base` Luau bridge on the shared `ScriptScheduler` for cross-mod calls.
pub(crate) fn init_cross_mod_bridge() {
    global_simoder_runtime().with_script_scheduler_mut(|scheduler| {
        scheduler.set_engine_event_support(crate::engine_observations::supports_event);
        scheduler.set_external_cross_mod_bridge(Some(Arc::new(BaseCrossModBridge)));
        scheduler.set_seam_hooks_host(Some(Arc::new(
            crate::hooks_script_bridge::GlobalSeamHooksHost::new(),
        )));
        scheduler.set_renderer_host(Some(Arc::new(crate::script_host_api::ScriptRendererHost)));
        scheduler.set_ui_actions_host(Some(Arc::new(crate::script_host_api::ScriptUiActionsHost)));
    });
}

struct BaseCrossModBridge;

impl ExternalCrossModBridge for BaseCrossModBridge {
    fn resolve_interface(
        &self,
        target_mod_id: &str,
        name: &str,
        min_version: Option<u32>,
    ) -> Option<InterfaceDescriptor> {
        let guard = crate::win32_ui_sync::base_host_slot().try_lock()?;
        guard
            .as_ref()?
            .resolve_luau_interface(target_mod_id, name, min_version)
    }

    fn call_interface(
        &self,
        _caller: &ModIdentity,
        target_mod_id: &str,
        name: &str,
        method: &str,
        args: Vec<HookValue>,
    ) -> Result<HookValue, ScriptError> {
        let guard = crate::win32_ui_sync::base_host_slot()
            .try_lock()
            .ok_or_else(|| ScriptError::SchedulerError("Simoder-Base Luau host is busy".into()))?;
        let host = guard.as_ref().ok_or_else(|| {
            ScriptError::StaleHandle("Simoder-Base Luau host is not active".into())
        })?;
        host.call_luau_interface(target_mod_id, name, method, args)
    }

    fn deliver_event(
        &self,
        _subscriber: &ModIdentity,
        _callback_id: &str,
        _payload: &HookValue,
    ) -> Result<Option<HookValue>, ScriptError> {
        Ok(None)
    }
}

/// Tick live JavaScript and report bounded callback faults.
pub(crate) fn tick_javascript() {
    let report = global_simoder_runtime().with_script_scheduler_mut(|scheduler| {
        scheduler.tick_cycle(
            Instant::now(),
            SimulationClockSample::NoCity,
            &mut LiveScriptSink,
        )
    });
    for (identity, error) in report.faulted_mods {
        let remapped = remap_mod_error(&identity.mod_id, None, error);
        emit_log(
            LogLevel::Warning,
            LogSourceType::Mod,
            &identity.mod_id,
            &remapped,
        );
    }
}
