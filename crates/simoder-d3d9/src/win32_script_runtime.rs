//! Run ordinary JavaScript mods in the shared scheduler on the game thread.

use std::path::Path;
use std::time::Instant;

use simoder_core::{LogLevel, LogSourceType};
use simoder_mods::{ModFingerprint, ScriptModConfig, load_stable_candidate};
use simoder_scripting::{
    DueDelayedCall, ModIdentity, PropHostAccess, SchedulerTickSink, ScriptError,
    ScriptDefinition, ScriptPatchCommand, SimulationClockSample,
};

use crate::base_hot_reload::{ScriptFingerprint, is_typescript_runtime_input, read_javascript_definition, scan_script_mod_fingerprint, scan_typescript_runtime_inputs};
use crate::proxy_ffi::global_simoder_runtime;
use crate::win32_loader::emit_log;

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

/// Commit a scheduler candidate from direct JS or a completed TypeScript build.
pub(crate) fn publish_javascript(
    root: &Path,
    revision: ModFingerprint,
    fingerprint: &ScriptFingerprint,
    definition: &ScriptDefinition,
    typescript: Option<(&str, &str)>,
) -> Result<u64, String> {
    let mut definition = definition.clone();
    definition.assets = crate::script_assets::load(root)?;
    let id = &definition.mod_id;
    let runtime = global_simoder_runtime();
    let region = runtime.active_region();
    let outcome = runtime.with_script_scheduler_mut(|scheduler| {
        let candidate = scheduler.stage_script(&definition, PropHostAccess::Detached)
            .map_err(|error| error.to_string())?;
        let result = (|| {
            if let Some((entry, expected)) = typescript {
                let current = simoder_typescript::source_fingerprint(root, entry)
                    .map_err(|error| error.to_string())?;
                if current != expected { return Err("TypeScript inputs changed during initialization".into()); }
            }
            publish_if_current(id, root, revision, fingerprint, region.as_deref(), typescript.is_some(), || {
                scheduler.commit_staged_checked(&candidate, |commands| {
                    if commands.is_empty() {
                        Ok(())
                    } else {
                        Err(ScriptError::PermissionDenied("JavaScript PROP host is unavailable".into()))
                    }
                }).map_err(|error| error.to_string())
            })
        })();
        if result.is_err() {
            let _ = scheduler.discard_staged(&candidate);
        }
        result
    })?;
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
        fingerprint.iter().filter(|(name, _)| is_typescript_runtime_input(name)).map(|(name, hash)| (name.clone(), *hash)).collect()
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
    let overrides = region.map(|region| runtime.get_region_mods(region)).unwrap_or_default();
    runtime.with_mod_manager_mut(|manager| {
        let active = manager.into_iter().flat_map(|manager| manager.effective_script_mods(&overrides))
            .any(|(owner, path, _, version)| owner == id && path == root && version == revision);
        if !active {
            return Err("mod enablement or revision changed during script initialization".into());
        }
        commit()
    })
}


/// Revoke the active JavaScript generation on effective disable.
pub(crate) fn remove_javascript(id: &str) {
    let outcome = global_simoder_runtime().with_script_scheduler_mut(|scheduler| scheduler.remove_mod(id));
    if let Some(outcome) = outcome {
        for line in outcome.final_logs {
            emit_log(LogLevel::Info, LogSourceType::Mod, id, &line);
        }
        if let Some(error) = outcome.disable_error {
            emit_log(LogLevel::Warning, LogSourceType::Mod, id, &error.to_string());
        }
    }
}

struct LiveScriptSink;

impl SchedulerTickSink for LiveScriptSink {
    fn on_log(&mut self, identity: &ModIdentity, message: &str) {
        emit_log(LogLevel::Info, LogSourceType::Mod, &identity.mod_id, message);
    }

    fn on_patch_commands(&mut self, _: &ModIdentity, _: Vec<ScriptPatchCommand>) -> Result<(), String> {
        Err("JavaScript PROP host is unavailable".into())
    }

    fn on_delayed_call(&mut self, _: DueDelayedCall) -> Result<(), String> {
        Err("JavaScript delayed call host is unavailable".into())
    }
}

/// Tick live JavaScript and report bounded callback faults.
pub(crate) fn tick_javascript() {
    let report = global_simoder_runtime().with_script_scheduler_mut(|scheduler| {
        scheduler.tick_cycle(Instant::now(), SimulationClockSample::NoCity, &mut LiveScriptSink)
    });
    for (identity, error) in report.faulted_mods {
        emit_log(LogLevel::Warning, LogSourceType::Mod, &identity.mod_id, &error);
    }
}
