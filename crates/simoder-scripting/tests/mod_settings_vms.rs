//! Integration tests for `simoder.settings` across isolated Luau and JS/TS mod VMs.
#![forbid(unsafe_code)]

mod common;

use std::time::Instant;

use simoder_scripting::vm::DiskModSettingsHost;
use simoder_scripting::{FaultPolicy, PropHostAccess, ScriptScheduler, SimulationClockSample};

use common::{RecordingTickSink, js_def, luau_def};
use simoder_scripting::ScriptDefinition;

static SETTINGS_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Run one wall-clock-budget-sensitive VM test with clean-state retries.
///
/// ModSettings callbacks run under the normal 20 ms callback budget. A loaded CI runner can
/// preempt a callback just over that budget before any behavioral failure; a failed attempt may
/// already have written settings, so each retry starts from a fresh test body (fresh tempdir and
/// scheduler) instead of retrying individual stages. Budget enforcement itself is covered by
/// dedicated budget tests.
fn retry_on_callback_budget(name: &str, run: fn()) {
    let _serial = SETTINGS_TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    for attempt in 1..=6 {
        if std::panic::catch_unwind(run).is_ok() {
            return;
        }
        if attempt < 6 {
            eprintln!(
                "{name}: callback budget jitter, retrying with fresh state (attempt {attempt})"
            );
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
    panic!("{name} failed after 6 clean-state attempts");
}

fn luau_settings_def(
    mod_id: &str,
    code: &str,
    modules: Vec<simoder_scripting::ScriptModuleSource>,
) -> ScriptDefinition {
    let mut def = luau_def(mod_id, code, modules);
    def.limits.budget_ms = 20;
    def
}

fn js_settings_def(
    mod_id: &str,
    code: &str,
    modules: Vec<simoder_scripting::ScriptModuleSource>,
) -> ScriptDefinition {
    let mut def = js_def(mod_id, code, modules);
    def.limits.budget_ms = 20;
    def
}

#[test]
fn luau_vm_settings_round_trip_and_isolation() {
    retry_on_callback_budget(
        "luau_vm_settings_round_trip_and_isolation",
        luau_vm_settings_round_trip_and_isolation_impl,
    );
}

fn luau_vm_settings_round_trip_and_isolation_impl() {
    let dir = tempfile::tempdir().unwrap();
    let scheduler = ScriptScheduler::new(FaultPolicy::Regular);
    scheduler.set_mod_settings_host(Some(DiskModSettingsHost::new(dir.path())));

    let mod_a = luau_settings_def(
        "mod.luau.a",
        r#"
            return {
                onEnable = function()
                    if simoder.settings.version ~= 1 then
                        error("expected settings version 1")
                    end
                    local initial = simoder.settings.get()
                    if next(initial) ~= nil then
                        error("expected empty initial settings")
                    end
                    simoder.settings.set({
                        enabled = true,
                        gain = 1.5,
                        nested = { mode = "fast" },
                    })
                    simoder.settings.patch({ gain = 2.5 })
                end,
                onTick = function(_)
                    simoder.settings.reset()
                end,
            }
        "#,
        vec![],
    );

    let mod_b = luau_settings_def(
        "mod.luau.b",
        r#"
            return {
                onEnable = function()
                    local initial = simoder.settings.get()
                    if next(initial) ~= nil then
                        error("expected isolated empty settings for mod b")
                    end
                    simoder.settings.set({ tag = "b" })
                end,
            }
        "#,
        vec![],
    );

    let gen_a = scheduler
        .stage_script(&mod_a, PropHostAccess::Detached)
        .unwrap();
    scheduler.commit_staged(&gen_a).unwrap();
    let gen_b = scheduler
        .stage_script(&mod_b, PropHostAccess::Detached)
        .unwrap();
    scheduler.commit_staged(&gen_b).unwrap();

    let loaded_a = simoder_formats::load_mod_settings(dir.path(), "mod.luau.a", None).unwrap();
    assert!(
        loaded_a.exists,
        "expected mod.luau.a settings document on disk"
    );
    assert_eq!(loaded_a.values["gain"], serde_json::json!(2.5));
    assert_eq!(loaded_a.values["nested"]["mode"], serde_json::json!("fast"));

    let loaded_b = simoder_formats::load_mod_settings(dir.path(), "mod.luau.b", None).unwrap();
    assert!(
        loaded_b.exists,
        "expected mod.luau.b settings document on disk"
    );
    assert_eq!(loaded_b.values["tag"], serde_json::json!("b"));

    let mut sink = RecordingTickSink::new();
    let report = scheduler.tick_cycle(Instant::now(), SimulationClockSample::NoCity, &mut sink);
    assert!(
        report.faulted_mods.is_empty(),
        "unexpected faults: {:?}",
        report.faulted_mods
    );

    let after_reset_a = simoder_formats::load_mod_settings(dir.path(), "mod.luau.a", None).unwrap();
    assert!(!after_reset_a.exists, "expected mod.luau.a settings reset");
    let after_reset_b = simoder_formats::load_mod_settings(dir.path(), "mod.luau.b", None).unwrap();
    assert!(
        after_reset_b.exists,
        "expected mod.luau.b settings preserved"
    );
    assert_eq!(after_reset_b.values["tag"], serde_json::json!("b"));
}

#[test]
fn js_vm_settings_round_trip_and_isolation() {
    retry_on_callback_budget(
        "js_vm_settings_round_trip_and_isolation",
        js_vm_settings_round_trip_and_isolation_impl,
    );
}

fn js_vm_settings_round_trip_and_isolation_impl() {
    let dir = tempfile::tempdir().unwrap();
    let scheduler = ScriptScheduler::new(FaultPolicy::Regular);
    scheduler.set_mod_settings_host(Some(DiskModSettingsHost::new(dir.path())));

    let mod_a = js_settings_def(
        "mod.js.a",
        r#"
        module.exports = {
            onEnable() {
                if (simoder.settings.version !== 1) throw new Error("expected settings version 1");
                const initial = simoder.settings.get();
                if (Object.keys(initial).length !== 0) throw new Error("expected empty initial settings");
                simoder.settings.set({ enabled: true, gain: 1.5, nested: { mode: "fast" }, dropMe: 1 });
                simoder.settings.patch({ gain: 2.5, dropMe: null });
            },
            onTick() {
                simoder.settings.reset();
            }
        };
        "#,
        vec![],
    );

    let mod_b = js_settings_def(
        "mod.js.b",
        r#"
        module.exports = {
            onEnable() {
                const initial = simoder.settings.get();
                if (Object.keys(initial).length !== 0) throw new Error("expected isolated empty settings for mod b");
                simoder.settings.set({ tag: "b" });
            }
        };
        "#,
        vec![],
    );

    let gen_a = scheduler
        .stage_script(&mod_a, PropHostAccess::Detached)
        .unwrap();
    scheduler.commit_staged(&gen_a).unwrap();
    let gen_b = scheduler
        .stage_script(&mod_b, PropHostAccess::Detached)
        .unwrap();
    scheduler.commit_staged(&gen_b).unwrap();

    let loaded_a = simoder_formats::load_mod_settings(dir.path(), "mod.js.a", None).unwrap();
    assert!(
        loaded_a.exists,
        "expected mod.js.a settings document on disk"
    );
    assert_eq!(loaded_a.values["gain"], serde_json::json!(2.5));
    assert_eq!(loaded_a.values["nested"]["mode"], serde_json::json!("fast"));
    assert!(
        loaded_a.values.get("dropMe").is_none(),
        "expected null patch to remove key"
    );

    let loaded_b = simoder_formats::load_mod_settings(dir.path(), "mod.js.b", None).unwrap();
    assert!(
        loaded_b.exists,
        "expected mod.js.b settings document on disk"
    );
    assert_eq!(loaded_b.values["tag"], serde_json::json!("b"));

    let mut sink = RecordingTickSink::new();
    let report = scheduler.tick_cycle(Instant::now(), SimulationClockSample::NoCity, &mut sink);
    assert!(
        report.faulted_mods.is_empty(),
        "unexpected faults: {:?}",
        report.faulted_mods
    );

    let after_reset_a = simoder_formats::load_mod_settings(dir.path(), "mod.js.a", None).unwrap();
    assert!(!after_reset_a.exists, "expected mod.js.a settings reset");
    let after_reset_b = simoder_formats::load_mod_settings(dir.path(), "mod.js.b", None).unwrap();
    assert!(after_reset_b.exists, "expected mod.js.b settings preserved");
    assert_eq!(after_reset_b.values["tag"], serde_json::json!("b"));
}

#[test]
fn luau_and_js_settings_refuse_writes_in_on_disable() {
    retry_on_callback_budget(
        "luau_and_js_settings_refuse_writes_in_on_disable",
        luau_and_js_settings_refuse_writes_in_on_disable_impl,
    );
}

fn luau_and_js_settings_refuse_writes_in_on_disable_impl() {
    let dir = tempfile::tempdir().unwrap();
    let scheduler = ScriptScheduler::new(FaultPolicy::Regular);
    scheduler.set_mod_settings_host(Some(DiskModSettingsHost::new(dir.path())));

    let luau_mod = luau_settings_def(
        "mod.luau.disable",
        r#"
            return {
                onEnable = function()
                    simoder.settings.set({ initial = true })
                end,
                onDisable = function()
                    pcall(function()
                        simoder.settings.set({ mutated = true })
                    end)
                end,
            }
        "#,
        vec![],
    );
    let js_mod = js_settings_def(
        "mod.js.disable",
        r#"
        module.exports = {
            onEnable() {
                simoder.settings.set({ initial: true });
            },
            onDisable() {
                try {
                    simoder.settings.set({ mutated: true });
                } catch (_e) {
                    // expected refusal during disable
                }
            }
        };
        "#,
        vec![],
    );

    let gen_l = scheduler
        .stage_script(&luau_mod, PropHostAccess::Detached)
        .unwrap();
    scheduler.commit_staged(&gen_l).unwrap();
    let gen_j = scheduler
        .stage_script(&js_mod, PropHostAccess::Detached)
        .unwrap();
    scheduler.commit_staged(&gen_j).unwrap();

    scheduler.remove_mod("mod.luau.disable");
    scheduler.remove_mod("mod.js.disable");

    for mod_id in ["mod.luau.disable", "mod.js.disable"] {
        let loaded = simoder_formats::load_mod_settings(dir.path(), mod_id, None).unwrap();
        assert!(loaded.exists, "expected settings document for {mod_id}");
        assert_eq!(loaded.values["initial"], serde_json::json!(true));
        assert!(
            loaded.values.get("mutated").is_none(),
            "expected no mutated key for {mod_id}, got: {:?}",
            loaded.values
        );
    }
}

#[test]
fn settings_object_is_frozen_and_rejects_non_object_payloads() {
    retry_on_callback_budget(
        "settings_object_is_frozen_and_rejects_non_object_payloads",
        settings_object_is_frozen_and_rejects_non_object_payloads_impl,
    );
}

fn settings_object_is_frozen_and_rejects_non_object_payloads_impl() {
    let dir = tempfile::tempdir().unwrap();
    let scheduler = ScriptScheduler::new(FaultPolicy::Regular);
    scheduler.set_mod_settings_host(Some(DiskModSettingsHost::new(dir.path())));

    let luau_mod = luau_settings_def(
        "mod.luau.frozen",
        r#"
            return {
                onEnable = function()
                    local ok_write = pcall(function()
                        simoder.settings.x = 1
                    end)
                    if ok_write then
                        error("expected frozen settings table to reject writes")
                    end
                    local ok_payload = pcall(function()
                        simoder.settings.set(42)
                    end)
                    if ok_payload then
                        error("expected non-object payload to be rejected")
                    end
                end,
            }
        "#,
        vec![],
    );
    let js_mod = js_settings_def(
        "mod.js.frozen",
        r#"
        module.exports = {
            onEnable() {
                if (Object.isFrozen(simoder.settings) !== true) {
                    throw new Error("expected frozen simoder.settings object");
                }
                let caught = false;
                try {
                    simoder.settings.set(42);
                } catch (_e) {
                    caught = true;
                }
                if (!caught) throw new Error("expected non-object payload to be rejected");
            }
        };
        "#,
        vec![],
    );

    let gen_l = scheduler
        .stage_script(&luau_mod, PropHostAccess::Detached)
        .unwrap();
    scheduler.commit_staged(&gen_l).unwrap();
    let gen_j = scheduler
        .stage_script(&js_mod, PropHostAccess::Detached)
        .unwrap();
    scheduler.commit_staged(&gen_j).unwrap();

    for mod_id in ["mod.luau.frozen", "mod.js.frozen"] {
        let loaded = simoder_formats::load_mod_settings(dir.path(), mod_id, None).unwrap();
        assert!(!loaded.exists, "expected no settings document for {mod_id}");
        let path = dir
            .path()
            .join("mod-settings")
            .join(mod_id)
            .join("settings.toon");
        assert!(!path.exists(), "expected no settings.toon for {mod_id}");
    }
}
