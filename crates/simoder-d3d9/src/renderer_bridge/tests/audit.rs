//! Regression tests for the renderer-bridge audit fixes.

use std::sync::{Arc, Mutex};

use super::*;
use crate::renderer_bridge::pack::discover_packs;
use crate::renderer_bridge::runtime::run_validate;

fn core_with_live_roots(fx: &Fixture, live: Arc<Mutex<Vec<(String, PathBuf)>>>) -> BridgeCore {
    let roots = live.lock().unwrap().clone();
    let provider_live = Arc::clone(&live);
    let paths = BridgePaths::with_live_mod_roots(
        &fx.data_root,
        roots.clone(),
        Arc::new(move || provider_live.lock().unwrap().clone()),
    );
    let discovery = discover_packs(Some(&paths.standalone_root), &roots, &build_pin());
    BridgeCore::from_discovery(paths, build_pin(), discovery)
}

#[test]
fn validate_runs_off_lock_and_records_failures_without_holding_core() {
    let fx = Fixture::new();
    let baseline = ps_with_comment();
    write_pack(&fx.standalone, "tint", "ps", "baseline", &baseline, "hlsl");
    write_pack(&fx.standalone, "other", "ps", "baseline", &ps_min(), "hlsl");
    let mut core = fx.core();
    // The job owns cloned paths/build; running it does not borrow the core, proving the global
    // entry point can execute load_pack/build_generation outside the core lock (M01).
    let job = core.prepare_validate("tint").expect("job");
    let compiler = FakeCompiler::always(ps_min());
    let report = run_validate(&job, &compiler).expect("validation report");
    assert_eq!(report["ok"], true);
    core.commit_validate(&job, Ok(report)).expect("commit");
    let failing = FakeCompiler::failing("boom");
    let job = core.prepare_validate("other").expect("job");
    let error = run_validate(&job, &failing).expect_err("compile must fail");
    assert!(error.contains("boom"), "{error}");
    assert!(core.commit_validate(&job, Err(error.clone())).is_err());
    assert!(
        core.status_json()["lastError"]
            .as_str()
            .unwrap()
            .contains("validate-failed pack=other")
    );
}

#[test]
fn disabled_mod_revokes_packs_active_override_and_authorization() {
    let fx = Fixture::new();
    let mod_shader_root = fx
        .data_root
        .join("mods")
        .join("author.poc")
        .join("shader-packs");
    let baseline = ps_with_comment();
    write_pack(
        &mod_shader_root,
        "modtint",
        "ps",
        "baseline",
        &baseline,
        "hlsl",
    );
    let live = Arc::new(Mutex::new(vec![(
        "author.poc".to_string(),
        mod_shader_root.clone(),
    )]));
    let mut core = core_with_live_roots(&fx, Arc::clone(&live));
    assert_eq!(core.packs_json()["packs"].as_array().unwrap().len(), 1);
    let compiler = FakeCompiler::always(ps_min());
    select_with(&mut core, &compiler, Some("author.poc"), Some("modtint"));
    let (outcome, program) = observe(&mut core, &baseline);
    assert!(outcome.override_dwords.is_some());
    core.on_shader_created(
        0x100,
        Stage::Ps,
        HandleOrigin::Override,
        0,
        false,
        Some(program),
    );
    assert_eq!(core.status_json()["programs"]["activeOverrides"], 1);

    // Disable the mod: the next live authorization evaluation drops its packs and stages a Clear.
    live.lock().unwrap().clear();
    let live_roots = live.lock().unwrap().clone();
    assert!(
        core.prepare_validate_with_roots("modtint", &live_roots)
            .is_err()
    );
    core.reconcile_authorization(&live_roots);
    assert!(core.packs_json()["packs"].as_array().unwrap().is_empty());
    assert_eq!(core.status_json()["pendingAction"], "authorization");
    assert!(
        core.prepare_select(Some("author.poc"), Some("modtint"))
            .is_err()
    );
    let mut ops = FakeHandleOps::new();
    present(&mut core, &mut ops);
    let status = core.status_json();
    assert!(status["activePack"].is_null());
    assert_eq!(status["programs"]["activeOverrides"], 0);
    assert!(
        !ops.created.is_empty(),
        "clear must create a baseline handle for the active override"
    );
    // A pending selection of a revoked pack is also replaced by Clear.
    let baseline_two = ps_with_comment();
    write_pack(
        &mod_shader_root,
        "modtint",
        "ps",
        "baseline",
        &baseline_two,
        "hlsl",
    );
    live.lock()
        .unwrap()
        .push(("author.poc".to_string(), mod_shader_root.clone()));
    let plan = core.prepare_refresh(None).expect("refresh plan");
    let executed = execute_plan(plan, &compiler).expect("refresh execute");
    core.commit_executed(executed).expect("refresh commit");
    live.lock().unwrap().clear();
    assert!(
        core.prepare_select_with_roots(None, Some("modtint"), &[])
            .is_err()
    );
}

#[test]
fn mod_enabled_after_bootstrap_is_discovered_by_refresh() {
    let fx = Fixture::new();
    let mod_shader_root = fx
        .data_root
        .join("mods")
        .join("author.poc")
        .join("shader-packs");
    let baseline = ps_with_comment();
    let live = Arc::new(Mutex::new(Vec::<(String, PathBuf)>::new()));
    let mut core = core_with_live_roots(&fx, Arc::clone(&live));
    assert!(core.packs_json()["packs"].as_array().unwrap().is_empty());
    write_pack(
        &mod_shader_root,
        "modtint",
        "ps",
        "baseline",
        &baseline,
        "hlsl",
    );
    live.lock()
        .unwrap()
        .push(("author.poc".to_string(), mod_shader_root));
    let compiler = FakeCompiler::always(ps_min());
    let plan = core.prepare_refresh(None).expect("refresh plan");
    let executed = execute_plan(plan, &compiler).expect("refresh executes live roots");
    core.commit_executed(executed).expect("refresh commit");
    assert_eq!(core.packs_json()["packs"].as_array().unwrap().len(), 1);
    let plan = core
        .prepare_select(Some("author.poc"), Some("modtint"))
        .expect("select plan");
    let executed = execute_plan(plan, &compiler).expect("select execute");
    core.commit_executed(executed).expect("select commit");
    let mut ops = FakeHandleOps::new();
    present(&mut core, &mut ops);
    assert_eq!(core.status_json()["activeOwner"], "author.poc");
}

#[test]
fn override_status_is_derived_after_clear_switch_and_reload() {
    let fx = Fixture::new();
    let baseline = ps_with_comment();
    let other_baseline = ps_min();
    write_pack(&fx.standalone, "tint", "ps", "baseline", &baseline, "hlsl");
    write_pack(
        &fx.standalone,
        "other",
        "ps",
        "baseline",
        &other_baseline,
        "hlsl",
    );
    let mut core = fx.core();
    let compiler = FakeCompiler::always(ps_min());
    select_with(&mut core, &compiler, None, Some("tint"));
    let (outcome, program) = observe(&mut core, &baseline);
    assert!(outcome.override_dwords.is_some());
    core.on_shader_created(
        0x100,
        Stage::Ps,
        HandleOrigin::Override,
        0,
        false,
        Some(program),
    );
    assert_eq!(core.status_json()["programs"]["activeOverrides"], 1);
    assert_eq!(
        core.programs_json(0, 10)["programs"][0]["override"]["status"],
        "active"
    );

    // Clear to retail: no stale active override remains in status or catalogue projection.
    stage_select(&mut core, &compiler, None, None).unwrap();
    present(&mut core, &mut FakeHandleOps::new());
    let status = core.status_json();
    assert!(status["activePack"].is_null());
    assert_eq!(status["programs"]["activeOverrides"], 0);
    assert!(core.programs_json(0, 10)["programs"][0]["override"].is_null());

    // Switch to a pack that does not target the observed program.
    stage_select(&mut core, &compiler, None, Some("other")).unwrap();
    present(&mut core, &mut FakeHandleOps::new());
    assert_eq!(core.status_json()["activePack"], "other");
    assert_eq!(core.status_json()["programs"]["activeOverrides"], 0);
    assert!(core.programs_json(0, 10)["programs"][0]["override"].is_null());

    // Failed override then reload without re-observe: failed state is derived/cleared, not stale.
    stage_select(&mut core, &compiler, None, Some("tint")).unwrap();
    present(&mut core, &mut FakeHandleOps::new());
    let (_, program) = observe(&mut core, &baseline);
    core.on_shader_created(
        0x101,
        Stage::Ps,
        HandleOrigin::Baseline,
        0x8000_4005u32 as i32,
        false,
        Some(program),
    );
    assert_eq!(core.status_json()["programs"]["failedOverrides"], 1);
    stage_reload(&mut core, &compiler).unwrap();
    present(&mut core, &mut FakeHandleOps::new());
    let status = core.status_json();
    assert_eq!(status["programs"]["failedOverrides"], 0);
    assert_eq!(status["programs"]["failedTargets"], 0);
    assert_eq!(
        core.programs_json(0, 10)["programs"][0]["override"]["status"],
        "active"
    );
}

#[test]
fn rejected_pack_reasons_and_error_ring_do_not_leak_absolute_paths() {
    let fx = Fixture::new();
    let pack = fx.standalone.join("bad");
    fs::create_dir_all(pack.join("shaders")).unwrap();
    fs::write(
        pack.join("pack.toml"),
        vec![b'a'; crate::renderer_bridge::MAX_MANIFEST_BYTES + 1],
    )
    .unwrap();
    let core = fx.core();
    let packs = core.packs_json().to_string();
    let errors = core.errors_json().to_string();
    let root_text = fx.data_root.to_string_lossy().into_owned();
    assert!(packs.contains("rejected"), "{packs}");
    assert!(packs.contains("pack manifest"), "{packs}");
    assert!(
        !packs.contains(&root_text),
        "packs leaked absolute root: {packs}"
    );
    assert!(
        !errors.contains(&root_text),
        "errors leaked absolute root: {errors}"
    );
}
