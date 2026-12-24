//! Regression: a script-only (no UI patch, no native module) Luau mod is enabled once and keeps
//! its documented lifecycle — `onEnable(api)` once, `onTick(deltaSeconds)` per host tick, and
//! `onDisable()` when the generation is revoked.
//!
//! The defect this pins: the loader only ever ran `onEnable`, so a script-only mod that reports
//! through `onTick` (the pattern the shipped region probes use) looked like it never started, and
//! `onDisable()` — the only place a mod can clear an engine selection it made — never ran.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use simoder_d3d9::{BaseRuntimeHost, IntegratedSimoderRuntime, RuntimeOnlyModsBackend};
use simoder_mods::UiViewObservation;

/// Locate the checked-out `Simoder-Base` package used by the loader in production.
fn base_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("SIMODER_BASE_DIR") {
        return PathBuf::from(dir);
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    root.join("Simoder-Base")
}

/// Boot one Base host over a fresh runtime and a launcher observation.
fn boot() -> (Arc<IntegratedSimoderRuntime>, BaseRuntimeHost) {
    let runtime = Arc::new(IntegratedSimoderRuntime::new());
    runtime.set_ui_observation(UiViewObservation {
        phase: "launcher.menu".into(),
        active_views: vec!["launcher.menu".into()],
        locale: "en-us".into(),
    });
    let backend = Arc::new(RuntimeOnlyModsBackend::new(runtime.clone()));
    let host = BaseRuntimeHost::start_from_base_dir(&base_dir(), runtime.clone(), backend)
        .expect("Simoder-Base should boot");
    (runtime, host)
}

/// Write one single-file script-only mod into `root`.
fn write_script_mod(root: &Path, source: &str) {
    let scripts = root.join("scripts");
    std::fs::create_dir_all(&scripts).unwrap();
    std::fs::write(scripts.join("init.luau"), source).unwrap();
}

/// A mod that reports every lifecycle step through the frozen API only.
const PROBE: &str = r#"
local apiRef = nil
local ticks = 0
return {
    onEnable = function(api)
        apiRef = api
        api.uiActions.set("intro.skip", true)
        api.keybinds.register({ id = "enable", title = "Enabled" })
    end,
    onTick = function(deltaSeconds)
        ticks = ticks + 1
        apiRef.keybinds.register({
            id = "tick" .. tostring(ticks),
            title = "Tick " .. tostring(deltaSeconds),
        })
    end,
    onDisable = function()
        apiRef.uiActions.set("intro.skip", false)
    end,
}
"#;

#[test]
fn a_script_only_mod_enables_once_ticks_and_disables() {
    let (runtime, host) = boot();
    let package = tempfile::tempdir().unwrap();
    write_script_mod(package.path(), PROBE);
    let id = "test.script-only";

    host.run_sandboxed_mod_from_dir(id, id, 1, package.path(), "init", "onEnable")
        .expect("onEnable should run for a mod with no UI patches");

    // Exactly one enable: the mod registered one keybind and requested the intro skip.
    assert_eq!(
        runtime.ui_actions().get("intro.skip"),
        Some(&true),
        "onEnable(api) did not run"
    );
    assert_eq!(runtime.keybinds_revision(), 1, "onEnable must run once");

    // Two host ticks deliver two `onTick` callbacks carrying the elapsed delta.
    host.tick_ui().expect("Base UI tick");
    assert_eq!(runtime.keybinds_revision(), 2, "onTick did not run");
    host.tick_ui().expect("Base UI tick");
    assert_eq!(runtime.keybinds_revision(), 3, "onTick did not run again");

    // Revoking the generation runs `onDisable()` while the frozen API is still bound.
    host.revoke_mod_in_base(id);
    assert!(
        !runtime.ui_actions().contains_key("intro.skip"),
        "onDisable() did not run on revoke"
    );
}

#[test]
fn a_failing_enable_is_isolated_and_an_enabled_mod_still_ticks() {
    let (runtime, host) = boot();
    let broken = tempfile::tempdir().unwrap();
    write_script_mod(
        broken.path(),
        r#"return { onEnable = function() error("boom") end }"#,
    );
    let healthy = tempfile::tempdir().unwrap();
    write_script_mod(healthy.path(), PROBE);

    let error = host
        .run_sandboxed_mod_from_dir(
            "test.broken",
            "test.broken",
            1,
            broken.path(),
            "init",
            "onEnable",
        )
        .expect_err("a throwing onEnable must be reported, not swallowed");
    assert!(error.contains("boom"), "unexpected error: {error}");

    host.run_sandboxed_mod_from_dir(
        "test.healthy",
        "test.healthy",
        2,
        healthy.path(),
        "init",
        "onEnable",
    )
    .expect("a failing mod must not prevent another mod from enabling");
    assert_eq!(runtime.ui_actions().get("intro.skip"), Some(&true));

    host.tick_ui().expect("Base UI tick");
    assert_eq!(
        runtime.keybinds_revision(),
        2,
        "the healthy mod must keep ticking after a failed enable"
    );
}

#[test]
fn a_failing_tick_is_isolated() {
    let (runtime, host) = boot();
    let noisy = tempfile::tempdir().unwrap();
    write_script_mod(
        noisy.path(),
        r#"return { onEnable = function() end, onTick = function() error("tick boom") end }"#,
    );
    let healthy = tempfile::tempdir().unwrap();
    write_script_mod(healthy.path(), PROBE);

    host.run_sandboxed_mod_from_dir(
        "test.noisy",
        "test.noisy",
        1,
        noisy.path(),
        "init",
        "onEnable",
    )
    .unwrap();
    host.run_sandboxed_mod_from_dir(
        "test.healthy",
        "test.healthy",
        2,
        healthy.path(),
        "init",
        "onEnable",
    )
    .unwrap();

    host.tick_ui()
        .expect("a throwing onTick must not fail the host tick");
    assert_eq!(
        runtime.keybinds_revision(),
        2,
        "another mod's onTick must still run after one mod throws"
    );
}
