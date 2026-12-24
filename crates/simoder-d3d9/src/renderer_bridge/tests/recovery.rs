//! Regression tests for recovery, capacity, address reuse and races.

use std::sync::{Arc, Mutex};

use super::*;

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

// ---- recovery, capacity, address reuse and race regression tests --------------------------------

fn program_ref_for(stage: Stage, input: &[u8], baseline: &[u8]) -> ProgramRef {
    use crate::renderer_bridge::program::{ProgramKey, display_id, fnv1a64_bytes, sha256_bytes};
    let key = ProgramKey::new(stage, sha256_bytes(baseline), baseline.len() as u32);
    let input_key = ProgramKey::new(stage, sha256_bytes(input), input.len() as u32);
    ProgramRef {
        key,
        id: display_id(stage, fnv1a64_bytes(baseline), key.bytes),
        input_key,
        input_id: display_id(stage, fnv1a64_bytes(input), input_key.bytes),
        baseline_bytes: Arc::from(baseline),
        override_sha256: None,
    }
}

#[test]
fn reused_game_handle_is_detached_from_previous_program() {
    let fx = Fixture::new();
    let baseline_a = ps_with_comment();
    let baseline_b = ps_min();
    write_pack(&fx.standalone, "p1", "ps", "baseline", &baseline_a, "hlsl");
    let mut core = fx.core();
    let (_, p1) = observe(&mut core, &baseline_a);
    core.on_shader_created(
        0x10,
        Stage::Ps,
        HandleOrigin::Function,
        0,
        false,
        Some(p1.clone()),
    );
    core.on_shader_created(0x20, Stage::Ps, HandleOrigin::Function, 0, false, Some(p1));
    // Program P2 reuses address 0x20 previously owned by P1.
    let (_, p2) = observe(&mut core, &baseline_b);
    core.on_shader_created(0x20, Stage::Ps, HandleOrigin::Function, 0, false, Some(p2));
    let status = core.status_json();
    assert_eq!(status["handles"], 2);
    assert_eq!(status["handleDetails"]["trackedPrograms"], 2);

    // A swap for P1 must only alias P1's remaining handle; 0x20 belongs to P2 and must not be
    // mapped onto P1's replacement (M08).
    let compiler = FakeCompiler::always(ps_min());
    stage_select(&mut core, &compiler, None, Some("p1")).unwrap();
    let mut ops = FakeHandleOps::new();
    present(&mut core, &mut ops);
    assert_eq!(ops.created.len(), 1);
    let replacement = ops.created[0].3;
    assert_eq!(
        ops.aliases,
        vec![RawShaderAlias::new(Stage::Ps, 0x10, replacement)]
    );
    assert!(
        ops.aliases
            .iter()
            .all(|alias| alias.from != 0x20 && alias.to != 0x20)
    );

    // If the reused address was a program's only handle, the stale program is dropped and its
    // retained baseline budget is released.
    let fx = Fixture::new();
    let mut core = fx.core();
    let (_, p1) = observe(&mut core, &baseline_a);
    core.on_shader_created(0x30, Stage::Ps, HandleOrigin::Function, 0, false, Some(p1));
    assert_eq!(core.status_json()["handleDetails"]["trackedPrograms"], 1);
    assert_eq!(
        core.status_json()["handleDetails"]["retainedBaselineBytes"],
        baseline_a.len()
    );
    let (_, p2) = observe(&mut core, &baseline_b);
    core.on_shader_created(0x30, Stage::Ps, HandleOrigin::Function, 0, false, Some(p2));
    let status = core.status_json();
    assert_eq!(status["handles"], 1);
    assert_eq!(status["handleDetails"]["trackedPrograms"], 1);
    assert_eq!(
        status["handleDetails"]["retainedBaselineBytes"],
        baseline_b.len()
    );
}

#[test]
fn reused_bridge_handle_is_detached_from_previous_program_aliases() {
    let fx = Fixture::new();
    let baseline_a = ps_with_comment();
    let baseline_b = ps_comment(1);
    write_pack(&fx.standalone, "p1", "ps", "baseline", &baseline_a, "hlsl");
    write_pack(&fx.standalone, "p2", "ps", "baseline", &baseline_b, "hlsl");
    let mut core = fx.core();
    let compiler = FakeCompiler::always(ps_min());

    // P1: game handle 0x100, then bridge-owned override 0x200, then Clear baseline 0x300.
    let (_, p1) = observe(&mut core, &baseline_a);
    core.on_shader_created(0x100, Stage::Ps, HandleOrigin::Function, 0, false, Some(p1));
    stage_select(&mut core, &compiler, None, Some("p1")).unwrap();
    let mut p1_ops = FakeHandleOps::new();
    p1_ops.queue_handle(0x200);
    present(&mut core, &mut p1_ops);
    assert_eq!(
        p1_ops.aliases,
        vec![RawShaderAlias::new(Stage::Ps, 0x100, 0x200)]
    );
    stage_select(&mut core, &compiler, None, None).unwrap();
    let mut clear_ops = FakeHandleOps::new();
    clear_ops.queue_handle(0x300);
    present(&mut core, &mut clear_ops);
    assert!(
        clear_ops
            .aliases
            .contains(&RawShaderAlias::new(Stage::Ps, 0x100, 0x300))
    );

    // P2 has game handle 0x400; a swap reuses P1's historical address 0x100 for a bridge-owned
    // P2 handle. Rust must detach 0x100 from P1 before recording it for P2.
    let (_, p2) = observe(&mut core, &baseline_b);
    core.on_shader_created(0x400, Stage::Ps, HandleOrigin::Function, 0, false, Some(p2));
    stage_select(&mut core, &compiler, None, Some("p2")).unwrap();
    let mut p2_ops = FakeHandleOps::new();
    p2_ops.queue_handle(0x100);
    present(&mut core, &mut p2_ops);
    assert_eq!(p2_ops.created.len(), 1);
    assert_eq!(p2_ops.created[0].3, 0x100);
    let mut aliases = p2_ops.aliases.clone();
    aliases.sort_by_key(|alias| (alias.from, alias.to));
    assert_eq!(
        aliases,
        vec![
            RawShaderAlias::new(Stage::Ps, 0x200, 0x300),
            RawShaderAlias::new(Stage::Ps, 0x400, 0x100),
        ]
    );
    assert!(
        !p2_ops
            .aliases
            .contains(&RawShaderAlias::new(Stage::Ps, 0x100, 0x300)),
        "reused P2 bridge handle must not be aliased to P1's baseline"
    );
    let status = core.status_json();
    assert_eq!(status["handles"], 4);
    assert_eq!(status["handleDetails"]["trackedPrograms"], 2);
}

#[test]
fn failed_revocation_clear_fails_closed_and_retries_at_next_present() {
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
        mod_shader_root,
    )]));
    let mut core = core_with_live_roots(&fx, Arc::clone(&live));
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

    // Revocation fails closed immediately: the active generation is dropped before Present so new
    // creations get retail, while the Clear remains pending.
    live.lock().unwrap().clear();
    let live_roots = live.lock().unwrap().clone();
    core.reconcile_authorization(&live_roots);
    let status = core.status_json();
    assert!(status["activePack"].is_null());
    assert_eq!(status["pendingAction"], "authorization");
    let (retail, _) = observe(&mut core, &baseline);
    assert!(retail.override_dwords.is_none());

    // Injected Create*Shader failure: pending Clear is retained (not dropped) and the override is
    // not served.
    let mut failing = FakeHandleOps::new();
    failing.fail_create_at = Some(0);
    present(&mut core, &mut failing);
    assert!(failing.created.is_empty());
    assert_eq!(failing.alias_commits, 0);
    let status = core.status_json();
    assert!(status["activePack"].is_null());
    assert_eq!(status["pendingAction"], "authorization");
    assert_eq!(status["handles"], 1);
    assert!(
        status["lastError"]
            .as_str()
            .unwrap()
            .contains("swap-rejected")
    );
    let (still_retail, _) = observe(&mut core, &baseline);
    assert!(still_retail.override_dwords.is_none());

    // The retry succeeds and restores the baseline handle through the alias table.
    let mut retry = FakeHandleOps::new();
    present(&mut core, &mut retry);
    assert_eq!(retry.created.len(), 1);
    assert_eq!(retry.created[0].1, baseline);
    let baseline_handle = retry.created[0].3;
    assert_eq!(
        retry.aliases,
        vec![RawShaderAlias::new(Stage::Ps, 0x100, baseline_handle)]
    );
    let status = core.status_json();
    assert!(status["activePack"].is_null());
    assert!(status["pendingAction"].is_null());
    assert_eq!(status["programs"]["activeOverrides"], 0);
}

#[test]
fn failed_manual_clear_retries_after_alias_commit_failure() {
    let fx = Fixture::new();
    let baseline = ps_with_comment();
    write_pack(&fx.standalone, "tint", "ps", "baseline", &baseline, "hlsl");
    let mut core = fx.core();
    let compiler = FakeCompiler::always(ps_min());
    select_with(&mut core, &compiler, None, Some("tint"));
    let (_, program) = observe(&mut core, &baseline);
    core.on_shader_created(
        0x100,
        Stage::Ps,
        HandleOrigin::Override,
        0,
        false,
        Some(program),
    );

    stage_select(&mut core, &compiler, None, None).unwrap();
    let mut failing = FakeHandleOps::new();
    failing.fail_replace = true;
    present(&mut core, &mut failing);
    assert_eq!(failing.created.len(), 1);
    assert_eq!(failing.released, vec![(Stage::Ps, failing.created[0].3)]);
    assert_eq!(failing.alias_commits, 0);
    let status = core.status_json();
    assert!(
        status["activePack"].is_null(),
        "failed Clear must fail closed"
    );
    assert_eq!(status["pendingAction"], "select");
    let (retail, _) = observe(&mut core, &baseline);
    assert!(retail.override_dwords.is_none());

    let mut retry = FakeHandleOps::new();
    present(&mut core, &mut retry);
    assert_eq!(retry.created.len(), 1);
    let baseline_handle = retry.created[0].3;
    assert_eq!(
        retry.aliases,
        vec![RawShaderAlias::new(Stage::Ps, 0x100, baseline_handle)]
    );
    let status = core.status_json();
    assert!(status["pendingAction"].is_null());
    assert_eq!(status["programs"]["activeOverrides"], 0);
}

#[test]
fn authorization_tick_reconciles_when_roots_are_unchanged() {
    let fx = Fixture::new();
    let root_a = fx
        .data_root
        .join("mods")
        .join("author.a")
        .join("shader-packs");
    let root_b = fx
        .data_root
        .join("mods")
        .join("author.b")
        .join("shader-packs");
    let baseline = ps_with_comment();
    write_pack(&root_b, "modb", "ps", "baseline", &baseline, "hlsl");

    // Paths/live roots are [author.a], while a pack from author.b was discovered and selected via
    // explicit roots. At tick time live roots equal paths.mod_roots (unchanged), yet the active pack
    // is unauthorized and must be revoked immediately.
    let paths = BridgePaths::new(&fx.data_root, vec![("author.a".to_string(), root_a)]);
    let discovery = discover_packs(
        Some(&paths.standalone_root),
        &[("author.b".to_string(), root_b.clone())],
        &build_pin(),
    );
    let mut core = BridgeCore::from_discovery(paths, build_pin(), discovery);
    let compiler = FakeCompiler::always(ps_min());
    let plan = core
        .prepare_select_with_roots(
            Some("author.b"),
            Some("modb"),
            &[("author.b".to_string(), root_b)],
        )
        .expect("select plan");
    let executed = execute_plan(plan, &compiler).expect("execute select");
    core.commit_executed(executed).expect("commit select");
    present(&mut core, &mut FakeHandleOps::new());
    assert_eq!(core.status_json()["activeOwner"], "author.b");

    let status = crate::renderer_bridge::runtime::with_test_core(core, || {
        crate::renderer_bridge::runtime::authorization_tick();
        crate::renderer_bridge::runtime::status_json()
    });
    assert!(status["activePack"].is_null());
    assert_eq!(status["pendingAction"], "authorization");
}

#[test]
fn authorization_tick_discovers_newly_authorized_pack_before_select() {
    let fx = Fixture::new();
    let root_a = fx
        .data_root
        .join("mods")
        .join("author.a")
        .join("shader-packs");
    write_pack(
        &root_a,
        "moda",
        "ps",
        "baseline",
        &ps_with_comment(),
        "hlsl",
    );

    // The mod is still disabled at startup: its root is not authorized and its pack is unknown.
    let live = Arc::new(Mutex::new(Vec::new()));
    let core = core_with_live_roots(&fx, Arc::clone(&live));
    crate::renderer_bridge::runtime::with_test_core(core, || {
        let before = crate::renderer_bridge::runtime::packs_json();
        assert!(before["packs"].as_array().is_some_and(Vec::is_empty));

        // Enabling the mod changes the live roots; the host must reconcile authorization before
        // running `onEnable`, otherwise an immediate `api.renderer.select` cannot resolve the pack.
        *live.lock().unwrap() = vec![("author.a".to_string(), root_a.clone())];
        crate::renderer_bridge::runtime::authorization_tick();
        let after = crate::renderer_bridge::runtime::packs_json();
        let packs = after["packs"].as_array().expect("packs array");
        assert_eq!(packs.len(), 1);
        assert_eq!(packs[0]["id"], "moda");
        assert_eq!(packs[0]["owner"], "author.a");
        assert_eq!(packs[0]["status"], "loaded");

        // The immediate select an `onEnable` callback performs must resolve the newly discovered
        // pack and stage it for the next Present. This exercises discovery and selection together;
        // the sync-pass call order in `win32_ui_sync::sync_luau_authoring_mods` is additionally
        // covered by the live enable/disable log evidence.
        let compiler = FakeCompiler::always(ps_min());
        let selected = crate::renderer_bridge::runtime::select_pack_with_compiler(
            Some("author.a"),
            Some("moda"),
            &compiler,
        )
        .expect("newly authorized pack selectable immediately after tick");
        assert_eq!(selected["pendingAction"], "select");
        assert!(
            selected["activePack"].is_null(),
            "selection applies at the next Present"
        );
    });
}

#[test]
fn full_ledger_never_applies_an_untracked_override() {
    use crate::renderer_bridge::MAX_HANDLES;

    let fx = Fixture::new();
    let target = ps_comment(0);
    write_pack(&fx.standalone, "tint", "ps", "baseline", &target, "hlsl");
    let mut core = fx.core();
    let compiler = FakeCompiler::always(ps_min());
    stage_select(&mut core, &compiler, None, Some("tint")).unwrap();
    present(&mut core, &mut FakeHandleOps::new());
    assert_eq!(core.status_json()["activePack"], "tint");
    for index in 1..=(MAX_HANDLES as u32 + 8) {
        let baseline = ps_comment(index);
        let (_, program) = observe(&mut core, &baseline);
        core.on_shader_created(
            0x1000 + index as usize,
            Stage::Ps,
            HandleOrigin::Function,
            0,
            false,
            Some(program),
        );
    }
    let status = core.status_json();
    assert_eq!(status["handles"], MAX_HANDLES);
    assert_eq!(status["handleDetails"]["trackedPrograms"], MAX_HANDLES);

    let (outcome, program) = observe(&mut core, &target);
    assert!(
        outcome.override_dwords.is_none(),
        "a full ledger must reject the creation-time override, not apply it untracked"
    );
    let status = core.status_json();
    assert_eq!(status["counters"]["overrideSkips"], 1);
    // The C proxy still creates a handle; the Rust ledger cannot record it and no override exists.
    core.on_shader_created(
        0x9000,
        Stage::Ps,
        HandleOrigin::Function,
        0,
        false,
        Some(program),
    );
    let status = core.status_json();
    assert_eq!(status["handles"], MAX_HANDLES);
    assert_eq!(status["programs"]["activeOverrides"], 0);
}

fn large_program(seed: u32) -> Vec<u8> {
    let max = crate::renderer_bridge::MAX_PROGRAM_BYTES;
    let mut bytes = vec![0u8; max];
    bytes[..4].copy_from_slice(&0xFFFF_0300u32.to_le_bytes());
    bytes[4..8].copy_from_slice(&0xFFFE_0001u32.to_le_bytes());
    bytes[8..12].copy_from_slice(&seed.to_le_bytes());
    bytes[max - 4..].copy_from_slice(&0x0000_FFFFu32.to_le_bytes());
    bytes
}

#[test]
fn exhausted_baseline_budget_skips_overrides_and_clear_still_works() {
    use crate::renderer_bridge::MAX_RETAINED_BASELINE_BYTES;

    let fx = Fixture::new();
    let baseline_late = large_program(512);
    let input_late = ps_min();
    write_pack(
        &fx.standalone,
        "p1",
        "ps",
        "baseline",
        &large_program(0),
        "hlsl",
    );
    write_pack(
        &fx.standalone,
        "miss",
        "ps",
        "baseline",
        &baseline_late,
        "hlsl",
    );
    let mut core = fx.core();

    // Retain exactly 16 MiB of baselines (512 * 32 KiB). Program 0 is observed so the catalogue and
    // pack target exist; the remaining filler programs are recorded directly to keep the test fast.
    let baseline_zero = large_program(0);
    let (_, program_zero) = observe(&mut core, &baseline_zero);
    core.on_shader_created(
        0x2000,
        Stage::Ps,
        HandleOrigin::Function,
        0,
        false,
        Some(program_zero),
    );
    for index in 1..512u32 {
        let baseline = large_program(index);
        let program = program_ref_for(Stage::Ps, &baseline, &baseline);
        core.on_shader_created(
            0x2000 + index as usize,
            Stage::Ps,
            HandleOrigin::Function,
            0,
            false,
            Some(program),
        );
    }
    let status = core.status_json();
    assert_eq!(
        status["handleDetails"]["retainedBaselineBytes"],
        MAX_RETAINED_BASELINE_BYTES
    );

    // 513th program: baseline bytes cannot be retained; it is a function fallback whose baseline
    // differs from its input, so Clear would normally need a baseline handle.
    let late_snapshot = snapshot(Stage::Ps, &input_late, &baseline_late);
    let late_outcome = core.observe_and_select(Stage::Ps, late_snapshot, false);
    let program_late = late_outcome.program.expect("late program");
    core.on_shader_created(
        0x3000,
        Stage::Ps,
        HandleOrigin::Function,
        0,
        false,
        Some(program_late),
    );
    let status = core.status_json();
    assert_eq!(
        status["handleDetails"]["retainedBaselineBytes"],
        MAX_RETAINED_BASELINE_BYTES
    );
    assert_eq!(status["handles"], 513);

    let compiler = FakeCompiler::always(ps_min());
    // Baseline-retained program 0 can be overridden and switched.
    stage_select(&mut core, &compiler, None, Some("p1")).unwrap();
    present(&mut core, &mut FakeHandleOps::new());
    assert_eq!(core.status_json()["activePack"], "p1");
    assert_eq!(core.status_json()["programs"]["activeOverrides"], 1);

    // Switching to a pack targeting the late program skips its override (no baseline to restore)
    // and restores program 0's retained baseline; the swap still succeeds.
    stage_select(&mut core, &compiler, None, Some("miss")).unwrap();
    let mut switch_ops = FakeHandleOps::new();
    present(&mut core, &mut switch_ops);
    assert_eq!(switch_ops.created.len(), 1);
    assert_eq!(switch_ops.created[0].1, large_program(0));
    let status = core.status_json();
    assert_eq!(status["activePack"], "miss");
    assert_eq!(status["programs"]["activeOverrides"], 0);

    // Creation-time override for the late program is rejected because its baseline is not retained.
    let late_snapshot = snapshot(Stage::Ps, &input_late, &baseline_late);
    let late_outcome = core.observe_and_select(Stage::Ps, late_snapshot, true);
    assert!(late_outcome.override_dwords.is_none());
    assert_eq!(core.status_json()["counters"]["overrideSkips"], 1);
    let late_program = late_outcome.program.expect("late program");
    core.on_shader_created(
        0x3001,
        Stage::Ps,
        HandleOrigin::Function,
        0,
        false,
        Some(late_program),
    );

    // Clear skips the un-restorable late program instead of rejecting the whole table and still
    // returns to retail.
    stage_select(&mut core, &compiler, None, None).unwrap();
    let mut clear_ops = FakeHandleOps::new();
    present(&mut core, &mut clear_ops);
    let status = core.status_json();
    assert!(status["activePack"].is_null());
    assert!(status["pendingAction"].is_null());
    assert_eq!(status["programs"]["activeOverrides"], 0);
}

#[test]
fn production_fast_path_ordinal_feeds_status_and_first_present() {
    let fx = Fixture::new();
    let baseline = ps_with_comment();
    let core = fx.core();
    let (status, first_present) = crate::renderer_bridge::runtime::with_test_core(core, || {
        // Production fast path: Present increments the lock-free global ordinal without the core.
        crate::renderer_bridge::runtime::on_present_before(0);
        crate::renderer_bridge::runtime::on_present_before(0);
        let dwords = crate::shader_bytecode::bytes_to_dwords(&baseline).unwrap();
        let outcome =
            crate::renderer_bridge::runtime::select_override(Stage::Ps, &dwords, &dwords, false);
        assert!(outcome.program.is_some());
        let programs = crate::renderer_bridge::runtime::programs_json(0, 10);
        let first = programs["programs"][0]["firstPresent"].as_u64().unwrap();
        let status = crate::renderer_bridge::runtime::status_json();
        (status, first)
    });
    assert_eq!(status["presentOrdinal"], 2);
    assert_eq!(first_present, 2);
}

#[test]
fn automatic_commits_defer_to_manual_pending_and_changed_active() {
    let fx = Fixture::new();
    let baseline = ps_with_comment();
    write_pack(&fx.standalone, "tint", "ps", "baseline", &baseline, "hlsl");
    write_pack(&fx.standalone, "other", "ps", "baseline", &baseline, "hlsl");
    let mut core = fx.core();
    let compiler = FakeCompiler::always(ps_min());
    select_with(&mut core, &compiler, None, Some("tint"));

    // Hot-reload commit must not overwrite a manual pending select that appeared while compiling.
    let plan = core.prepare_reload_with_roots(None, &[]).unwrap();
    let executed = execute_plan(plan, &compiler).unwrap();
    let token = core.active_token();
    stage_select(&mut core, &compiler, None, Some("other")).unwrap();
    assert!(!core.commit_hot_reload_if(executed, &token));
    let status = core.status_json();
    assert_eq!(status["pendingAction"], "select");
    assert_eq!(status["pendingPack"], "other");
    assert_eq!(status["activePack"], "tint");
    present(&mut core, &mut FakeHandleOps::new());
    assert_eq!(core.status_json()["activePack"], "other");

    // Hot-reload commit must be discarded when the active generation changed while compiling.
    let plan = core.prepare_reload_with_roots(None, &[]).unwrap();
    let executed = execute_plan(plan, &compiler).unwrap();
    let stale_token = core.active_token();
    stage_select(&mut core, &compiler, None, Some("tint")).unwrap();
    present(&mut core, &mut FakeHandleOps::new());
    assert_eq!(core.status_json()["activePack"], "tint");
    assert!(!core.commit_hot_reload_if(executed, &stale_token));
    assert!(core.status_json()["pendingAction"].is_null());

    // Automatic authorization refresh defers to a manual pending generation.
    let plan = core.prepare_refresh(None).unwrap();
    let executed = execute_plan(plan, &compiler).unwrap();
    let token = core.active_token();
    stage_select(&mut core, &compiler, None, Some("other")).unwrap();
    assert!(!core.commit_authorization_refresh(executed, &token));
    let status = core.status_json();
    assert_eq!(status["pendingAction"], "select");
    assert_eq!(status["pendingPack"], "other");
    assert_eq!(status["activePack"], "tint");
    present(&mut core, &mut FakeHandleOps::new());
    assert_eq!(core.status_json()["activePack"], "other");

    // Automatic authorization refresh is discarded when the active generation changed.
    let plan = core.prepare_refresh(None).unwrap();
    let executed = execute_plan(plan, &compiler).unwrap();
    let stale_token = core.active_token();
    stage_select(&mut core, &compiler, None, Some("tint")).unwrap();
    present(&mut core, &mut FakeHandleOps::new());
    assert_eq!(core.status_json()["activePack"], "tint");
    assert!(!core.commit_authorization_refresh(executed, &stale_token));
    assert!(core.status_json()["pendingAction"].is_null());
}

#[test]
fn authorization_tick_defers_refresh_to_manual_pending() {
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
    write_pack(&fx.standalone, "other", "ps", "baseline", &baseline, "hlsl");
    let live = Arc::new(Mutex::new(vec![(
        "author.poc".to_string(),
        mod_shader_root,
    )]));
    let mut core = core_with_live_roots(&fx, Arc::clone(&live));
    let compiler = FakeCompiler::always(ps_min());
    select_with(&mut core, &compiler, Some("author.poc"), Some("modtint"));
    stage_select(&mut core, &compiler, None, Some("other")).unwrap();
    live.lock().unwrap().push((
        "author.b".to_string(),
        fx.data_root
            .join("mods")
            .join("author.b")
            .join("shader-packs"),
    ));
    let status = crate::renderer_bridge::runtime::with_test_core(core, || {
        crate::renderer_bridge::runtime::authorization_tick();
        crate::renderer_bridge::runtime::status_json()
    });
    assert_eq!(status["pendingAction"], "select");
    assert_eq!(status["pendingPack"], "other");
    assert_eq!(status["activePack"], "modtint");
}

#[test]
fn hot_reload_resolves_live_authorization_and_manifests_off_lock() {
    use std::sync::Barrier;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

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
    let roots = vec![("author.poc".to_string(), mod_shader_root)];
    let entered = Arc::new(Barrier::new(2));
    let release = Arc::new(Barrier::new(2));
    let calls = Arc::new(AtomicUsize::new(0));
    let provider_roots = roots.clone();
    let provider_calls = Arc::clone(&calls);
    let provider_entered = Arc::clone(&entered);
    let provider_release = Arc::clone(&release);
    let provider = Arc::new(move || {
        if provider_calls.fetch_add(1, Ordering::SeqCst) == 0 {
            // Block the first live-root evaluation (which performs the per-mod manifest reads) to
            // prove that it runs outside the core lock.
            provider_entered.wait();
            provider_release.wait();
        }
        provider_roots.clone()
    });
    let paths = BridgePaths::with_live_mod_roots(&fx.data_root, roots.clone(), provider);
    let discovery = discover_packs(Some(&paths.standalone_root), &roots, &build_pin());
    let mut core = BridgeCore::from_discovery(paths, build_pin(), discovery);
    let compiler = FakeCompiler::always(ps_min());
    let plan = core
        .prepare_select_with_roots(Some("author.poc"), Some("modtint"), &roots)
        .expect("select plan");
    let executed = execute_plan(plan, &compiler).expect("execute select");
    core.commit_executed(executed).expect("commit select");
    present(&mut core, &mut FakeHandleOps::new());

    let (status_free, hot, final_status, provider_calls) =
        crate::renderer_bridge::runtime::with_test_core(core, move || {
            let compiler = FakeCompiler::always(ps_min());
            let hot = std::thread::spawn(move || {
                crate::renderer_bridge::runtime::hot_reload_active_for_test("modtint", &compiler)
            });
            entered.wait();
            let (status_tx, status_rx) = std::sync::mpsc::channel();
            let status_thread = std::thread::spawn(move || {
                let _ = status_tx.send(crate::renderer_bridge::runtime::status_json());
            });
            let status_free = status_rx.recv_timeout(Duration::from_secs(5)).is_ok();
            release.wait();
            let hot = hot
                .join()
                .expect("hot reload thread")
                .expect("hot reload result");
            let _ = status_thread.join();
            (
                status_free,
                hot,
                crate::renderer_bridge::runtime::status_json(),
                calls.load(Ordering::SeqCst),
            )
        });
    assert!(
        status_free,
        "core lock was held while live mod roots/manifests were resolved"
    );
    assert!(
        hot.staged,
        "hot reload should commit after live roots resolve"
    );
    assert_eq!(final_status["pendingAction"], "hot-reload");
    assert_eq!(final_status["pendingHot"], true);
    assert!(
        provider_calls >= 2,
        "live roots are resolved before compile and before commit"
    );
}
