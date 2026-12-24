//! End-to-end backend regression for the Mods UI Refresh action: a mod directory added to
//! `mods/` after startup must be discovered by `RuntimeOnlyModsBackend::refresh_mods`
//! (`ModManager::refresh`) and appear as `Inactive` in the next `mods_ui_snapshot`.

use std::fs;
use std::path::Path;
use std::sync::Arc;

use simoder_d3d9::{
    BaseRuntimeHost, IntegratedSimoderRuntime, ModsActionBackend, RuntimeOnlyModsBackend,
};
use simoder_mods::{UiPatchEvent, UiViewObservation};

fn write_authoring_patch_mod(dir: &Path, id: &str, name: &str) {
    fs::create_dir_all(dir).expect("create mod directory");
    let manifest = format!(
        "schemaVersion = 2\nformat = \"simoder.authoring\"\n\n\
         [metadata]\nid = \"{id}\"\nname = \"{name}\"\nversion = \"1.0.0\"\nauthor = \"tester\"\n\n\
         [[patches]]\n\
         target = {{ type = \"0x00B1B104\", group = \"0x61EFC000\", instance = \"0x719436BD\" }}\n\
         [[patches.properties]]\nid = \"0x09AE19D7\"\ntype = \"float\"\noperation = \"set\"\nvalue = 345.0\n"
    );
    fs::write(dir.join("mod.toml"), manifest).expect("write mod.toml");
}

#[test]
fn refresh_mods_discovers_new_mod_directory_through_backend() {
    let temp = tempfile::tempdir().expect("tempdir");
    let game_root = temp.path();
    let game_dir = game_root.join("SimCity");
    let sys_dir = game_root.join("System32");
    fs::create_dir_all(&game_dir).unwrap();
    fs::create_dir_all(&sys_dir).unwrap();
    let proxy_dll = game_dir.join("d3d9.dll");
    let simcity_exe = game_dir.join("SimCity.exe");

    // Without a booted runtime the backend reports an explicit error rather than a silent no-op.
    let unbooted: Arc<dyn ModsActionBackend> = Arc::new(RuntimeOnlyModsBackend::new(Arc::new(
        IntegratedSimoderRuntime::new(),
    )));
    let error = unbooted
        .refresh_mods()
        .expect_err("unbooted runtime must refuse refresh");
    assert!(error.contains("ModManager unavailable"), "{error}");

    let runtime = Arc::new(IntegratedSimoderRuntime::new());
    runtime
        .boot(&proxy_dll, &simcity_exe, &sys_dir, 1000)
        .expect("boot runtime with temporary game root");
    runtime
        .with_mod_manager_mut(|maybe| maybe.expect("boot must create ModManager").initialize())
        .expect("initialize ModManager");
    let backend: Arc<dyn ModsActionBackend> =
        Arc::new(RuntimeOnlyModsBackend::new(runtime.clone()));

    let before = backend.list_mods();
    assert!(
        before.authoring_mods.is_empty(),
        "fresh mods directory starts empty"
    );

    // Drop a new valid authoring mod on disk after startup; the in-memory snapshot cannot see it
    // until Refresh re-scans the directory.
    let mod_dir = game_root.join("mods").join("RefreshProbe");
    write_authoring_patch_mod(&mod_dir, "refresh.probe", "Refresh Probe");
    let stale = backend.list_mods();
    assert!(
        stale
            .authoring_mods
            .iter()
            .all(|entry| entry.id != "refresh.probe"),
        "list_mods reports the in-memory snapshot and must not rescan by itself"
    );

    backend
        .refresh_mods()
        .expect("refresh_mods must rescan the mods directory");
    let refreshed = backend.list_mods();
    let discovered = refreshed
        .authoring_mods
        .iter()
        .find(|entry| entry.id == "refresh.probe")
        .expect("new mod must appear after refresh_mods");
    assert_eq!(discovered.name, "Refresh Probe");
    assert_eq!(
        discovered.state, "inactive",
        "Refresh never enables a new mod"
    );
    assert!(discovered.can_enable && !discovered.can_disable);
    let runtime_snapshot = runtime.mods_ui_snapshot();
    assert!(
        runtime_snapshot
            .authoring_mods
            .iter()
            .any(|entry| entry.id == "refresh.probe" && entry.state == "inactive"),
        "the Mods UI snapshot must expose the refreshed record"
    );

    // A second refresh is idempotent: the same mod stays Inactive and is not duplicated.
    backend.refresh_mods().expect("second refresh");
    let again = backend.list_mods();
    assert_eq!(
        again
            .authoring_mods
            .iter()
            .filter(|entry| entry.id == "refresh.probe")
            .count(),
        1
    );
    assert_eq!(
        again
            .authoring_mods
            .iter()
            .find(|entry| entry.id == "refresh.probe")
            .map(|entry| entry.state.as_str()),
        Some("inactive")
    );
}

/// Resolve the Simoder-Base source used by the end-to-end Refresh test.
fn simoder_base_dir() -> std::path::PathBuf {
    if let Ok(dir) = std::env::var("SIMODER_BASE_DIR") {
        return std::path::PathBuf::from(dir);
    }
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .join("Simoder-Base")
}

/// End-to-end Refresh through the real Simoder-Base UI and the real host binding/ModManager.
///
/// Ignored by default because it requires a Simoder-Base worktree that calls `hostMods.refresh`
/// (the Base half of this paired change). Reproduce with an updated Base checkout:
/// `SIMODER_BASE_DIR=<updated Simoder-Base> cargo test -p simoder-d3d9 --test mods_refresh --offline -- --ignored`.
#[test]
#[ignore = "requires Simoder-Base with hostMods.refresh; run explicitly with SIMODER_BASE_DIR and --ignored"]
fn refresh_mods_discovers_new_directory_through_real_base_ui() {
    let temp = tempfile::tempdir().expect("tempdir");
    let game_root = temp.path();
    fs::create_dir_all(game_root.join("SimCity")).unwrap();
    fs::create_dir_all(game_root.join("System32")).unwrap();
    let runtime = Arc::new(IntegratedSimoderRuntime::new());
    runtime
        .boot(
            &game_root.join("SimCity").join("d3d9.dll"),
            &game_root.join("SimCity").join("SimCity.exe"),
            &game_root.join("System32"),
            1000,
        )
        .expect("boot temporary runtime");
    runtime
        .with_mod_manager_mut(|maybe| maybe.expect("ModManager").initialize())
        .expect("initialize ModManager");
    let backend: Arc<dyn ModsActionBackend> =
        Arc::new(RuntimeOnlyModsBackend::new(runtime.clone()));
    let host = BaseRuntimeHost::start_from_base_dir(&simoder_base_dir(), runtime.clone(), backend)
        .expect("start Simoder-Base from the selected worktree");
    runtime.set_ui_observation(UiViewObservation {
        phase: "launcher.menu".into(),
        active_views: vec!["launcher.menu".into()],
        locale: "en-us".into(),
    });
    host.tick_ui().expect("initial launcher tick");
    runtime.push_ui_events([UiPatchEvent {
        owner_generation: None,
        patch_id: "simoder.base.mods-trigger-launcher".into(),
        action: "open_mods".into(),
        target_id: Some("mods_trigger_btn".into()),
        value: None,
    }]);
    host.tick_ui().expect("open Mods modal");
    let (_, patches) = runtime.composed_ui_snapshot();
    assert!(
        patches
            .iter()
            .any(|patch| patch.patch_id == "simoder.base.mods-modal"),
        "mods modal must be open"
    );

    // Add a valid authoring mod after startup; it stays invisible until the Refresh button runs.
    write_authoring_patch_mod(
        &game_root.join("mods").join("RefreshE2E"),
        "refresh.e2e",
        "Refresh E2E",
    );
    assert!(
        runtime.mods_ui_snapshot().authoring_mods.is_empty(),
        "new directory must not appear before Refresh"
    );
    runtime.push_ui_events([UiPatchEvent {
        owner_generation: None,
        patch_id: "simoder.base.mods-modal".into(),
        action: "refresh_mods".into(),
        target_id: Some("mods_refresh".into()),
        value: None,
    }]);
    host.tick_ui().expect("click Refresh");

    let snapshot = runtime.mods_ui_snapshot();
    let discovered = snapshot
        .authoring_mods
        .iter()
        .find(|entry| entry.id == "refresh.e2e")
        .expect("Refresh click must discover the new mod");
    assert_eq!(discovered.state, "inactive");
    let (_, patches) = runtime.composed_ui_snapshot();
    let modal = patches
        .iter()
        .find(|patch| patch.patch_id == "simoder.base.mods-modal")
        .expect("mods modal patch");
    let json = serde_json::to_string(&modal.node).expect("serialize modal");
    assert!(
        json.contains("Refresh E2E") && json.contains("auth_card_refresh.e2e"),
        "refreshed modal must render the new mod card and row"
    );
}
