//! Host tests for the renderer bridge: discovery, creation-time matching, cache, ledger,
//! fail-closed reload/refresh and status projections. The real D3DX9 compiler is unavailable on
//! x64 hosts, so these tests inject a deterministic fake compiler; the real compiler path is
//! covered by the i686 compile check and live verification.

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::Value;

use super::cache::ShaderCache;
use super::hlsl::HlslCompiler;
use super::ledger::HandleOrigin;
use super::manifest::{BuildPin, parse_manifest};
use super::pack::discover_packs;
use super::program::{ProgramSnapshot, Stage, sha256_hex, validate_program_bytes};
use super::runtime::{
    BridgeCore, BridgePaths, ExecutedPlan, ProgramRef, SelectionOutcome, execute_plan,
};
use super::swap::{RawShaderAlias, ShaderHandleOps};
use super::{MAX_PROGRAM_BYTES, MAX_PROGRAM_LOG_LINES};

mod audit;
mod ledger_log;
mod limits_parity;
mod recovery;

fn build_pin() -> BuildPin {
    BuildPin::from_config()
}

fn ps_min() -> Vec<u8> {
    [0xFFFF_0300u32, 0x0000_FFFF]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect()
}

fn ps_with_comment() -> Vec<u8> {
    [0xFFFF_0300u32, 0xFFFE_0001, 0x1122_3344, 0x0000_FFFF]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect()
}

fn vs_min() -> Vec<u8> {
    [0xFFFE_0300u32, 0x0000_FFFF]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect()
}

fn ps_comment(value: u32) -> Vec<u8> {
    [0xFFFF_0300u32, 0xFFFE_0001, value, 0x0000_FFFF]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect()
}

fn ps_copy(side: u32) -> Vec<u8> {
    let mut bytes = 0xFFFF_0300u32.to_le_bytes().to_vec();
    bytes.extend_from_slice(
        &crate::region_engine::shader_ps30::copy_control_map_instruction_bytes(side),
    );
    bytes
}

fn vs_comment(value: u32) -> Vec<u8> {
    [0xFFFE_0300u32, 0xFFFE_0001, value, 0x0000_FFFF]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect()
}

#[derive(Default)]
struct FakeCompiler {
    calls: AtomicUsize,
    outputs: Mutex<VecDeque<Result<Vec<u8>, String>>>,
    default_output: Mutex<Vec<u8>>,
    identity: &'static str,
}

impl FakeCompiler {
    fn always(output: Vec<u8>) -> Self {
        Self {
            calls: AtomicUsize::new(0),
            outputs: Mutex::new(VecDeque::new()),
            default_output: Mutex::new(output),
            identity: "fake-hlsl",
        }
    }

    fn failing(message: &str) -> Self {
        Self {
            calls: AtomicUsize::new(0),
            outputs: Mutex::new(VecDeque::from([Err(message.to_string())])),
            default_output: Mutex::new(ps_min()),
            identity: "fake-hlsl",
        }
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    fn queue_output(&self, output: Vec<u8>) {
        self.outputs.lock().unwrap().push_back(Ok(output));
    }
}

impl HlslCompiler for FakeCompiler {
    fn identity(&self) -> &'static str {
        self.identity
    }

    fn compile(&self, _source: &[u8], _entry: &str, _stage: Stage) -> Result<Vec<u8>, String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if let Some(output) = self.outputs.lock().unwrap().pop_front() {
            return output;
        }
        Ok(self.default_output.lock().unwrap().clone())
    }
}

fn write_pack(
    root: &Path,
    id: &str,
    stage: &str,
    match_mode: &str,
    target_bytes: &[u8],
    hlsl: &str,
) -> PathBuf {
    let pack = root.join(id);
    fs::create_dir_all(pack.join("shaders")).unwrap();
    let source = "shaders/main.hlsl";
    fs::write(pack.join(source), hlsl).unwrap();
    let manifest = format!(
        r#"schema = 1
[pack]
id = "{id}"
name = "Test pack"
version = "0.1.0"
game_build = "{game}"
game_file_sha256 = "{file}"
game_text_sha256 = "{text}"

[[overrides]]
[overrides.target]
stage = "{stage}"
match = "{match_mode}"
sha256 = "{target}"
bytes = {bytes}
[overrides.payload]
kind = "hlsl"
source = "{source}"
entry = "main"
sha256 = "{payload}"
"#,
        game = crate::config::SUPPORTED_GAME_VERSION,
        file = crate::config::SUPPORTED_GAME_FILE_SHA256,
        text = crate::config::SUPPORTED_GAME_TEXT_SHA256,
        target = sha256_hex(target_bytes),
        bytes = target_bytes.len(),
        payload = sha256_hex(hlsl.as_bytes()),
    );
    fs::write(pack.join("pack.toml"), manifest).unwrap();
    pack
}

struct Fixture {
    _temp: tempfile::TempDir,
    data_root: PathBuf,
    standalone: PathBuf,
    mod_roots: Vec<(String, PathBuf)>,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let data_root = temp.path().join("data");
        let standalone = data_root.join("shader-packs");
        fs::create_dir_all(&standalone).unwrap();
        Self {
            _temp: temp,
            data_root,
            standalone,
            mod_roots: Vec::new(),
        }
    }

    fn core(&self) -> BridgeCore {
        let discovery = discover_packs(Some(&self.standalone), &self.mod_roots, &build_pin());
        let paths = BridgePaths::new(&self.data_root, self.mod_roots.clone());
        BridgeCore::from_discovery(paths, build_pin(), discovery)
    }
}

/// In-memory `ShaderHandleOps` used to drive the Present swap without COM/D3D9.
struct FakeHandleOps {
    created: Vec<(Stage, Vec<u8>, bool, usize)>,
    aliases: Vec<RawShaderAlias>,
    alias_commits: usize,
    released: Vec<(Stage, usize)>,
    planned_handles: VecDeque<usize>,
    fail_create_at: Option<usize>,
    create_attempts: usize,
    fail_replace: bool,
}

impl FakeHandleOps {
    fn new() -> Self {
        Self {
            created: Vec::new(),
            aliases: Vec::new(),
            alias_commits: 0,
            released: Vec::new(),
            planned_handles: VecDeque::new(),
            fail_create_at: None,
            create_attempts: 0,
            fail_replace: false,
        }
    }

    fn queue_handle(&mut self, handle: usize) {
        self.planned_handles.push_back(handle);
    }
}

impl ShaderHandleOps for FakeHandleOps {
    fn create_shader(
        &mut self,
        _device: usize,
        stage: Stage,
        bytes: &[u8],
        is_shadow: bool,
    ) -> Result<usize, String> {
        let attempt = self.create_attempts;
        self.create_attempts += 1;
        if self.fail_create_at == Some(attempt) {
            return Err("simulated Create*Shader failure".into());
        }
        static NEXT_HANDLE: AtomicUsize = AtomicUsize::new(0x1000);
        let handle = self
            .planned_handles
            .pop_front()
            .unwrap_or_else(|| NEXT_HANDLE.fetch_add(0x10, Ordering::SeqCst));
        self.created
            .push((stage, bytes.to_vec(), is_shadow, handle));
        Ok(handle)
    }

    fn replace_aliases(&mut self, aliases: &[RawShaderAlias]) -> Result<(), String> {
        if self.fail_replace {
            return Err("simulated alias table rejection".into());
        }
        self.aliases = aliases.to_vec();
        self.alias_commits += 1;
        Ok(())
    }

    fn release_shader(&mut self, stage: Stage, handle: usize) -> bool {
        self.released.push((stage, handle));
        true
    }
}

fn present(core: &mut BridgeCore, ops: &mut FakeHandleOps) {
    core.on_present_before_with(0, ops);
}

fn stage_select(
    core: &mut BridgeCore,
    compiler: &dyn HlslCompiler,
    owner: Option<&str>,
    id: Option<&str>,
) -> Result<(), String> {
    let plan = core.prepare_select(owner, id)?;
    let executed = execute_plan(plan, compiler)?;
    core.commit_executed(executed).map(|_| ())
}

fn stage_reload(core: &mut BridgeCore, compiler: &dyn HlslCompiler) -> Result<(), String> {
    let plan = core.prepare_reload(None)?;
    let executed = execute_plan(plan, compiler)?;
    core.commit_executed(executed).map(|_| ())
}

fn select_with(
    core: &mut BridgeCore,
    compiler: &dyn HlslCompiler,
    owner: Option<&str>,
    id: Option<&str>,
) {
    let plan = core.prepare_select(owner, id).expect("prepare select");
    let executed = execute_plan(plan, compiler).expect("execute select");
    core.commit_executed(executed).expect("commit select");
    let mut ops = FakeHandleOps::new();
    present(core, &mut ops);
}

fn snapshot(stage: Stage, input: &[u8], baseline: &[u8]) -> ProgramSnapshot {
    ProgramSnapshot::observe(stage, input, baseline)
}

fn observe(core: &mut BridgeCore, baseline: &[u8]) -> (SelectionOutcome, ProgramRef) {
    let snap = snapshot(Stage::Ps, baseline, baseline);
    let outcome = core.observe_and_select(Stage::Ps, snap.clone(), false);
    let program = outcome.program.clone().expect("program ref");
    (outcome, program)
}

fn override_dwords(outcome: &SelectionOutcome) -> Vec<u32> {
    outcome.override_dwords.clone().expect("override selected")
}

#[test]
fn standalone_and_mod_packs_are_owner_bound() {
    let fx = Fixture::new();
    write_pack(
        &fx.standalone,
        "tint",
        "ps",
        "baseline",
        &ps_min(),
        "hlsl-a",
    );
    let mod_packs = fx._temp.path().join("mods/author.poc/shader-packs");
    write_pack(&mod_packs, "modtint", "ps", "baseline", &ps_min(), "hlsl-b");
    let mut fx = fx;
    fx.mod_roots = vec![("author.poc".into(), mod_packs)];
    let mut core = fx.core();
    let compiler = FakeCompiler::always(ps_min());

    assert!(
        core.prepare_select(Some("author.poc"), Some("tint"))
            .is_err()
    );
    assert!(
        core.prepare_select(Some("other.mod"), Some("modtint"))
            .is_err()
    );
    assert!(
        core.prepare_select(Some("author.poc"), Some("modtint"))
            .is_ok()
    );
    select_with(&mut core, &compiler, Some("author.poc"), Some("modtint"));
    let status = core.status_json();
    assert_eq!(status["activePack"], "modtint");
    assert_eq!(status["activeOwner"], "author.poc");
    assert!(core.prepare_select(Some("author.poc"), None).is_ok());
    assert!(core.prepare_select(Some("other.mod"), None).is_err());
    assert!(core.prepare_select(None, Some("tint")).is_ok());
    let packs = core.packs_json();
    assert_eq!(packs["packs"].as_array().unwrap().len(), 2);
}

#[test]
fn creation_time_override_matches_baseline_and_input_and_leaves_retail_on_miss() {
    let fx = Fixture::new();
    let baseline = ps_with_comment();
    let override_bytes = ps_min();
    write_pack(&fx.standalone, "base", "ps", "baseline", &baseline, "hlsl");
    let mut core = fx.core();
    let compiler = FakeCompiler::always(override_bytes.clone());
    select_with(&mut core, &compiler, None, Some("base"));
    let (outcome, program) = observe(&mut core, &baseline);
    assert_eq!(
        override_dwords(&outcome),
        crate::shader_bytecode::bytes_to_dwords(&override_bytes).unwrap()
    );
    assert_eq!(
        program.id,
        snapshot(Stage::Ps, &baseline, &baseline).baseline_id
    );
    assert!(validate_program_bytes(&override_bytes, Stage::Ps).is_ok());
    core.on_shader_created(
        0x100,
        Stage::Ps,
        HandleOrigin::Override,
        0,
        false,
        Some(program),
    );
    let status = core.status_json();
    assert_eq!(status["programs"]["activeOverrides"], 1);
    assert_eq!(status["handles"], 1);
    assert_eq!(status["handleDetails"]["count"], 1);

    // A different baseline misses and keeps retail.
    let other = ps_min();
    let (miss, _) = observe(&mut core, &other);
    assert!(miss.override_dwords.is_none());
    assert_eq!(core.status_json()["counters"]["targetMisses"], 1);

    // Input-mode targeting matches the pre-built-in stream even when the baseline was transformed.
    let fx = Fixture::new();
    assert_ne!(baseline, other);
    write_pack(
        &fx.standalone,
        "inputpack",
        "ps",
        "input",
        &baseline,
        "hlsl",
    );
    let mut core = fx.core();
    select_with(&mut core, &compiler, None, Some("inputpack"));
    let input_snapshot = snapshot(Stage::Ps, &baseline, &other);
    let outcome = core.observe_and_select(Stage::Ps, input_snapshot, false);
    assert!(outcome.override_dwords.is_some());
}

#[test]
fn failed_override_falls_back_marks_failed_and_is_retried_after_reload() {
    let fx = Fixture::new();
    let baseline = ps_with_comment();
    write_pack(&fx.standalone, "tint", "ps", "baseline", &baseline, "hlsl");
    let mut core = fx.core();
    let compiler = FakeCompiler::always(ps_min());
    select_with(&mut core, &compiler, None, Some("tint"));
    let (outcome, program) = observe(&mut core, &baseline);
    assert!(outcome.override_dwords.is_some());
    core.on_shader_created(
        0x101,
        Stage::Ps,
        HandleOrigin::Baseline,
        0x8000_4005u32 as i32,
        false,
        Some(program),
    );
    let status = core.status_json();
    assert_eq!(status["counters"]["createFallbacks"], 1);
    assert_eq!(status["programs"]["failedOverrides"], 1);
    assert_eq!(status["programs"]["failedTargets"], 1);
    let (retry, _) = observe(&mut core, &baseline);
    assert!(
        retry.override_dwords.is_none(),
        "failed target is skipped until reload/refresh"
    );

    let plan = core.prepare_reload(None).expect("reload plan");
    let executed = execute_plan(plan, &compiler).expect("reload execute");
    core.commit_executed(executed).expect("reload commit");
    let mut ops = FakeHandleOps::new();
    present(&mut core, &mut ops);
    let (again, _) = observe(&mut core, &baseline);
    assert!(
        again.override_dwords.is_some(),
        "reload clears failed targets"
    );
    assert_eq!(core.status_json()["programs"]["failedTargets"], 0);
}

#[test]
fn cache_hit_tamper_and_refresh_invalidate_are_observed() {
    let fx = Fixture::new();
    let baseline = ps_with_comment();
    write_pack(
        &fx.standalone,
        "tint",
        "ps",
        "baseline",
        &baseline,
        "hlsl-v1",
    );
    let mut core = fx.core();
    let compiler = FakeCompiler::always(ps_min());
    select_with(&mut core, &compiler, None, Some("tint"));
    assert_eq!(compiler.calls(), 1);
    let cache_root = fx.data_root.join("cache/shader-packs/tint");
    let entries: Vec<PathBuf> = fs::read_dir(&cache_root)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(entries.len(), 1);
    assert!(entries[0].join("program.bin").exists());
    assert!(entries[0].join("entry.json").exists());

    // Re-selecting the same content hits the verified cache: no second compile.
    select_with(&mut core, &compiler, None, None);
    select_with(&mut core, &compiler, None, Some("tint"));
    assert_eq!(
        compiler.calls(),
        1,
        "unchanged source must be served from the cache"
    );

    // Tampered bytecode is a miss and is recompiled from the authoritative source.
    fs::write(entries[0].join("program.bin"), [0u8; 8]).unwrap();
    select_with(&mut core, &compiler, None, None);
    select_with(&mut core, &compiler, None, Some("tint"));
    assert_eq!(compiler.calls(), 2, "tampered cache must be rejected");

    // Refresh invalidates the pack cache and recompiles from source.
    let plan = core.prepare_refresh(None).expect("refresh plan");
    let executed = execute_plan(plan, &compiler).expect("refresh execute");
    core.commit_executed(executed).expect("refresh commit");
    let mut ops = FakeHandleOps::new();
    present(&mut core, &mut ops);
    assert_eq!(
        compiler.calls(),
        3,
        "refresh must bypass/invalidate the cache"
    );
    assert_eq!(core.status_json()["counters"]["refreshes"], 1);
    assert_eq!(core.status_json()["activePack"], "tint");
}

#[test]
fn reload_re_reads_disk_and_keeps_previous_generation_on_invalid_pack() {
    let fx = Fixture::new();
    let baseline = ps_with_comment();
    let pack = write_pack(
        &fx.standalone,
        "tint",
        "ps",
        "baseline",
        &baseline,
        "hlsl-v1",
    );
    write_pack(
        &fx.standalone,
        "otherpack",
        "ps",
        "baseline",
        &baseline,
        "hlsl",
    );
    let mut core = fx.core();
    let compiler = FakeCompiler::always(ps_min());
    select_with(&mut core, &compiler, None, Some("tint"));
    let first_generation = core.status_json()["generation"].as_u64().unwrap();
    assert_eq!(compiler.calls(), 1);

    // A changed source with a matching manifest digest triggers a new compile on reload.
    write_pack(
        &fx.standalone,
        "tint",
        "ps",
        "baseline",
        &baseline,
        "hlsl-v2",
    );
    let plan = core.prepare_reload(None).expect("reload plan");
    let executed = execute_plan(plan, &compiler).expect("reload execute");
    core.commit_executed(executed).expect("reload commit");
    let mut ops = FakeHandleOps::new();
    present(&mut core, &mut ops);
    assert_eq!(compiler.calls(), 2);
    let second_generation = core.status_json()["generation"].as_u64().unwrap();
    assert!(second_generation > first_generation);

    // A broken edit is rejected and the previous active generation stays selected.
    fs::write(pack.join("shaders/main.hlsl"), "changed-without-digest").unwrap();
    let plan = core.prepare_reload(None).expect("reload plan");
    let error = execute_plan(plan, &compiler).expect_err("broken reload must fail");
    assert!(error.contains("sha256 mismatch"), "{error}");
    assert_eq!(core.status_json()["activePack"], "tint");
    assert_eq!(core.status_json()["generation"], second_generation);
    assert_eq!(core.status_json()["counters"]["reloads"], 1);

    // Compile failure during a new selection also keeps the previous active pack.
    let failing = FakeCompiler::failing("syntax error near line 3");
    let plan = core
        .prepare_select(None, Some("otherpack"))
        .expect("select other plan");
    let error = execute_plan(plan, &failing).expect_err("compile failure must fail selection");
    assert!(error.contains("compile failed"), "{error}");
    assert_eq!(core.status_json()["activePack"], "tint");
}

#[test]
fn refresh_clears_active_when_pack_was_removed_and_reports_validation() {
    let fx = Fixture::new();
    let baseline = ps_with_comment();
    let pack = write_pack(&fx.standalone, "tint", "ps", "baseline", &baseline, "hlsl");
    let mut core = fx.core();
    let compiler = FakeCompiler::always(ps_min());
    select_with(&mut core, &compiler, None, Some("tint"));

    let report = core.validate_json("tint", &compiler).expect("validate");
    assert_eq!(report["ok"], true);
    assert_eq!(report["overrides"], 1);
    assert_eq!(report["targets"][0]["compiledBytes"], 8);
    // A newly discovered, never-compiled pack has no cache entry, so validation exercises the
    // compiler and returns its concrete failure without changing the active generation.
    write_pack(
        &fx.standalone,
        "otherpack",
        "ps",
        "baseline",
        &baseline,
        "hlsl-other",
    );
    let plan = core
        .prepare_refresh(None)
        .expect("refresh plan to discover other pack");
    let executed = execute_plan(plan, &compiler).expect("refresh execute");
    core.commit_executed(executed).expect("refresh commit");
    let mut ops = FakeHandleOps::new();
    present(&mut core, &mut ops);
    let failing = FakeCompiler::failing("compile error");
    let error = core
        .validate_json("otherpack", &failing)
        .expect_err("validate failure");
    assert!(error.contains("compile failed"), "{error}");
    assert_eq!(core.status_json()["activePack"], "tint");

    fs::remove_dir_all(&pack).unwrap();
    let plan = core.prepare_refresh(None).expect("refresh plan");
    let executed = execute_plan(plan, &compiler).expect("refresh execute");
    assert!(matches!(
        executed,
        ExecutedPlan::PacksOnly {
            clear_active: true,
            ..
        }
    ));
    core.commit_executed(executed).expect("refresh commit");
    let mut ops = FakeHandleOps::new();
    present(&mut core, &mut ops);
    assert!(core.status_json()["activePack"].is_null());
    // `otherpack` remains discovered; only the removed active pack is gone.
    assert_eq!(core.status_json()["packs"]["total"], 1);
}

#[test]
fn ledger_lifecycle_and_catalogue_are_bounded_and_serializable() {
    let fx = Fixture::new();
    let baseline = ps_with_comment();
    let mut core = fx.core();
    let (outcome, program) = observe(&mut core, &baseline);
    assert!(outcome.override_dwords.is_none());
    core.on_shader_created(
        0x200,
        Stage::Ps,
        HandleOrigin::Function,
        0,
        false,
        Some(program.clone()),
    );
    core.on_shader_created(
        0x200,
        Stage::Ps,
        HandleOrigin::Function,
        0,
        false,
        Some(program),
    );
    assert_eq!(core.status_json()["handles"], 1);
    let mut ops = FakeHandleOps::new();
    core.on_present_before_with(0, &mut ops);
    core.on_present_before_with(0, &mut ops);
    assert_eq!(core.status_json()["presentOrdinal"], 2);
    let programs = core.programs_json(0, 10);
    assert_eq!(programs["total"], 1);
    assert_eq!(
        programs["programs"][0]["sha256"],
        programs["programs"][0]["sha256"]
    );
    assert_eq!(programs["programs"][0]["creationCount"], 1);
    assert!(programs["programs"][0]["markers"].is_array());
    assert!(programs["programs"][0]["roles"].is_array());
    core.on_reset_before_with(&mut ops);
    assert_eq!(
        core.status_json()["handles"],
        1,
        "D3D9 Reset keeps shader handles"
    );
    assert!(ops.released.is_empty());
    core.on_device_created();
    assert_eq!(
        core.status_json()["handles"],
        0,
        "a new device clears the ledger"
    );
}

#[test]
fn disabled_core_is_retail_and_does_not_hash_programs() {
    let mut core = BridgeCore::empty();
    let baseline = ps_with_comment();
    let snap = snapshot(Stage::Ps, &baseline, &baseline);
    let outcome = core.observe_and_select(Stage::Ps, snap, false);
    assert!(outcome.override_dwords.is_none());
    assert!(outcome.program.is_none());
    assert_eq!(core.status_json()["bootstrapped"], false);
    assert_eq!(core.status_json()["programs"]["total"], 0);
    assert!(core.prepare_select(None, Some("missing")).is_err());
}

#[test]
fn program_log_budget_is_bounded_and_target_misses_are_counted() {
    let fx = Fixture::new();
    let baseline = ps_with_comment();
    write_pack(&fx.standalone, "tint", "ps", "baseline", &baseline, "hlsl");
    let mut core = fx.core();
    let compiler = FakeCompiler::always(ps_min());
    select_with(&mut core, &compiler, None, Some("tint"));
    for index in 0..(MAX_PROGRAM_LOG_LINES as usize + 4) {
        let mut bytes = ps_with_comment();
        bytes[8] = index as u8;
        let snap = snapshot(Stage::Ps, &bytes, &bytes);
        let outcome = core.observe_and_select(Stage::Ps, snap, false);
        assert!(outcome.override_dwords.is_none());
    }
    let status = core.status_json();
    assert_eq!(
        status["counters"]["targetMisses"],
        MAX_PROGRAM_LOG_LINES as u64 + 4
    );
    assert!(
        core.programs_json(0, 1000)["limit"].as_u64().unwrap()
            <= crate::renderer_bridge::MAX_CATALOGUE_PAGE as u64
    );
    assert!(
        core.programs_json(0, 1000)["programs"]
            .as_array()
            .unwrap()
            .len()
            <= crate::renderer_bridge::MAX_CATALOGUE_PAGE
    );
}

#[test]
fn manifest_rejects_unknown_fields_and_invalid_hlsl_output_is_not_published() {
    let fx = Fixture::new();
    let baseline = ps_with_comment();
    write_pack(&fx.standalone, "tint", "ps", "baseline", &baseline, "hlsl");
    let manifest_path = fx.standalone.join("tint/pack.toml");
    let text = fs::read_to_string(&manifest_path).unwrap();
    assert!(parse_manifest(&text, &build_pin()).is_ok());
    fs::write(&manifest_path, format!("{text}\nextra = 1\n")).unwrap();
    let discovery = discover_packs(Some(&fx.standalone), &[], &build_pin());
    assert!(matches!(
        discovery.packs[0].state,
        super::pack::PackState::Rejected { .. }
    ));

    let fx = Fixture::new();
    write_pack(&fx.standalone, "bad", "ps", "baseline", &baseline, "hlsl");
    let core = fx.core();
    let bad_output = vec![0u8; 8];
    let compiler = FakeCompiler::always(bad_output);
    let plan = core.prepare_select(None, Some("bad")).expect("plan");
    let error = execute_plan(plan, &compiler).expect_err("invalid compiled output must fail");
    assert!(error.contains("invalid program"), "{error}");
    assert!(core.status_json()["activePack"].is_null());
}

#[test]
fn status_and_packs_projections_are_bounded_and_path_free() {
    let fx = Fixture::new();
    let baseline = ps_with_comment();
    write_pack(&fx.standalone, "tint", "ps", "baseline", &baseline, "hlsl");
    write_pack(&fx.standalone, "bad", "ps", "baseline", &baseline, "hlsl");
    fs::write(fx.standalone.join("bad/pack.toml"), "schema = 9").unwrap();
    let core = fx.core();
    let packs = core.packs_json();
    let array = packs["packs"].as_array().unwrap();
    assert_eq!(array.len(), 2);
    assert!(array.iter().any(|pack| pack["status"] == "rejected"));
    let rendered = serde_json::to_string(&packs).unwrap();
    assert!(!rendered.contains(&fx.data_root.to_string_lossy().to_string()));
    let status: Value = core.status_json();
    assert_eq!(status["packs"]["total"], 2);
    assert_eq!(status["packs"]["rejected"], 1);
    assert!(status["lastError"].is_string());
    let errors = core.errors_json();
    assert!(!errors["errors"].as_array().unwrap().is_empty());
}

#[test]
fn shader_cache_round_trip_is_digest_verified_and_atomic() {
    let temp = tempfile::tempdir().unwrap();
    let cache = ShaderCache::new(temp.path());
    let source_sha = sha256_hex(b"source");
    let fingerprint = cache.fingerprint("pack", &source_sha, "main", Stage::Ps, "fake-hlsl");
    let program = ps_min();
    let entry = cache
        .write(
            "pack",
            &fingerprint,
            Stage::Ps,
            &source_sha,
            "main",
            &program,
        )
        .unwrap();
    assert!(entry.join("entry.json").is_file());
    assert!(entry.join("program.bin").is_file());
    assert_eq!(
        cache
            .read("pack", &fingerprint, Stage::Ps, &source_sha, "main")
            .unwrap(),
        Some(program)
    );
    // No staging directory remains after the atomic rename.
    let siblings: Vec<_> = fs::read_dir(entry.parent().unwrap()).unwrap().collect();
    assert_eq!(siblings.len(), 1);
}

#[test]
fn full_program_size_bound_is_enforced_by_validation() {
    let mut oversized = ps_min();
    oversized.resize(MAX_PROGRAM_BYTES + 4, 0);
    assert!(validate_program_bytes(&oversized, Stage::Ps).is_err());
    assert!(validate_program_bytes(&vs_min(), Stage::Vs).is_ok());
}

#[test]
fn pending_select_swaps_existing_handle_on_present_and_reset_keeps_handles_until_new_device() {
    let fx = Fixture::new();
    let baseline = ps_with_comment();
    let override_bytes = ps_min();
    write_pack(&fx.standalone, "base", "ps", "baseline", &baseline, "hlsl");
    let mut core = fx.core();
    let compiler = FakeCompiler::always(override_bytes.clone());
    let (initial, program) = observe(&mut core, &baseline);
    assert!(initial.override_dwords.is_none());
    core.on_shader_created(
        0x10,
        Stage::Ps,
        HandleOrigin::Function,
        0,
        false,
        Some(program),
    );

    stage_select(&mut core, &compiler, None, Some("base")).unwrap();
    let status = core.status_json();
    assert!(
        status["activePack"].is_null(),
        "select stages a pending generation"
    );
    assert_eq!(status["pendingAction"], "select");
    assert_eq!(status["pendingPack"], "base");
    assert_eq!(status["pendingHot"], false);
    assert_eq!(status["handles"], 1);
    assert_eq!(status["counters"]["swaps"], 0);

    let mut ops = FakeHandleOps::new();
    present(&mut core, &mut ops);
    assert_eq!(ops.created.len(), 1);
    let stage = ops.created[0].0;
    let bytes = ops.created[0].1.clone();
    let is_shadow = ops.created[0].2;
    let new_handle = ops.created[0].3;
    assert_eq!(stage, Stage::Ps);
    assert_eq!(bytes, override_bytes);
    assert!(!is_shadow);
    assert_eq!(
        ops.aliases,
        vec![RawShaderAlias::new(Stage::Ps, 0x10, new_handle)]
    );
    assert!(
        ops.released.is_empty(),
        "old game-owned handle is not released by a swap"
    );
    let status = core.status_json();
    assert_eq!(status["activePack"], "base");
    assert!(status["pendingAction"].is_null());
    assert!(status["pendingPack"].is_null());
    assert_eq!(status["counters"]["swaps"], 1);
    assert_eq!(status["overridesCompiled"], 1);
    assert_eq!(status["handles"], 2);
    assert_eq!(status["handleDetails"]["trackedPrograms"], 1);
    assert_eq!(
        status["handleDetails"]["retainedBaselineBytes"],
        baseline.len()
    );

    // D3D9 Reset keeps shader objects: both handles stay tracked and the active generation stays.
    core.on_reset_before_with(&mut ops);
    assert!(ops.released.is_empty(), "Reset releases no shader handle");
    let status = core.status_json();
    assert_eq!(status["handles"], 2);
    assert_eq!(status["handleDetails"]["trackedPrograms"], 1);
    assert_eq!(status["activePack"], "base");
    assert_eq!(status["counters"]["swaps"], 1);

    // After Reset, new creations still receive the creation-time override from the retained generation.
    let (after_reset, program) = observe(&mut core, &baseline);
    assert!(after_reset.override_dwords.is_some());
    core.on_shader_created(
        0x30,
        Stage::Ps,
        HandleOrigin::Override,
        0,
        false,
        Some(program),
    );
    assert_eq!(core.status_json()["handles"], 3);

    // Only a new device drops handles that belonged to the previous device.
    core.on_device_created();
    assert_eq!(core.status_json()["handles"], 0);
    assert_eq!(core.status_json()["activePack"], "base");
}

#[test]
fn reload_swaps_override_then_clear_restores_baseline_and_keeps_old_handles() {
    let fx = Fixture::new();
    let baseline = ps_min();
    let v1 = ps_copy(2048);
    let v2 = ps_copy(4096);
    write_pack(
        &fx.standalone,
        "tint",
        "ps",
        "baseline",
        &baseline,
        "hlsl-v1",
    );
    let mut core = fx.core();
    let compiler = FakeCompiler::always(v1.clone());
    select_with(&mut core, &compiler, None, Some("tint"));
    let (first, program) = observe(&mut core, &baseline);
    assert_eq!(
        override_dwords(&first),
        crate::shader_bytecode::bytes_to_dwords(&v1).unwrap()
    );
    core.on_shader_created(
        0x100,
        Stage::Ps,
        HandleOrigin::Override,
        0,
        false,
        Some(program.clone()),
    );
    assert_eq!(core.status_json()["handles"], 1);

    // Hot-reload content change: reload stages a pending generation and Present creates a new
    // bridge-owned override handle, aliasing the old game-owned handle to it.
    compiler.queue_output(v2.clone());
    write_pack(
        &fx.standalone,
        "tint",
        "ps",
        "baseline",
        &baseline,
        "hlsl-v2",
    );
    stage_reload(&mut core, &compiler).unwrap();
    assert_eq!(core.status_json()["pendingAction"], "reload");
    let mut ops = FakeHandleOps::new();
    present(&mut core, &mut ops);
    assert_eq!(ops.created.len(), 1);
    assert_eq!(ops.created[0].1, v2);
    let new_handle = ops.created[0].3;
    assert_eq!(
        ops.aliases,
        vec![RawShaderAlias::new(Stage::Ps, 0x100, new_handle)]
    );
    assert!(ops.released.is_empty());
    let status = core.status_json();
    assert_eq!(status["activePack"], "tint");
    assert_eq!(status["handles"], 2);
    assert_eq!(status["counters"]["reloads"], 1);
    assert_eq!(status["counters"]["swaps"], 2);

    // Reloading unchanged content is a no-op swap: no new handle, aliases stay the same.
    stage_reload(&mut core, &compiler).unwrap();
    let mut ops_noop = FakeHandleOps::new();
    present(&mut core, &mut ops_noop);
    assert!(
        ops_noop.created.is_empty(),
        "unchanged override bytes must not churn handles"
    );
    assert_eq!(
        ops_noop.aliases,
        vec![RawShaderAlias::new(Stage::Ps, 0x100, new_handle)]
    );
    assert_eq!(core.status_json()["handles"], 2);
    assert_eq!(core.status_json()["counters"]["swaps"], 3);

    // Clear to retail: the current override is replaced by a baseline handle; all historical
    // handles alias to it and old handles remain live until a new device is created.
    stage_select(&mut core, &compiler, None, None).unwrap();
    assert_eq!(core.status_json()["pendingAction"], "select");
    let mut ops_clear = FakeHandleOps::new();
    present(&mut core, &mut ops_clear);
    assert_eq!(ops_clear.created.len(), 1);
    assert_eq!(ops_clear.created[0].0, Stage::Ps);
    assert_eq!(ops_clear.created[0].1, baseline);
    let baseline_handle = ops_clear.created[0].3;
    assert_eq!(
        ops_clear.aliases,
        vec![
            RawShaderAlias::new(Stage::Ps, 0x100, baseline_handle),
            RawShaderAlias::new(Stage::Ps, new_handle, baseline_handle),
        ]
    );
    assert!(ops_clear.released.is_empty());
    let status = core.status_json();
    assert!(status["activePack"].is_null());
    assert_eq!(status["handles"], 3);
    assert_eq!(status["counters"]["swaps"], 4);
    let (retail, _) = observe(&mut core, &baseline);
    assert!(
        retail.override_dwords.is_none(),
        "clear returns new creations to retail"
    );

    // D3D9 Reset keeps shader objects and aliases: all three handles stay tracked, activePack stays
    // null (Clear committed), and only a new device drops the handles.
    let mut ops_reset = FakeHandleOps::new();
    core.on_reset_before_with(&mut ops_reset);
    assert!(
        ops_reset.released.is_empty(),
        "Reset releases no bridge-owned handle"
    );
    assert_eq!(core.status_json()["handles"], 3);
    assert!(core.status_json()["activePack"].is_null());
    core.on_device_created();
    assert_eq!(core.status_json()["handles"], 0);
}

#[test]
fn failed_swap_rolls_back_created_handles_and_keeps_previous_generation() {
    let fx = Fixture::new();
    let baseline = ps_min();
    let v1 = ps_copy(2048);
    let v2 = ps_copy(4096);
    write_pack(
        &fx.standalone,
        "tint",
        "ps",
        "baseline",
        &baseline,
        "hlsl-v1",
    );
    let mut core = fx.core();
    let compiler = FakeCompiler::always(v1.clone());
    select_with(&mut core, &compiler, None, Some("tint"));
    let (first, program) = observe(&mut core, &baseline);
    assert!(first.override_dwords.is_some());
    core.on_shader_created(
        0x100,
        Stage::Ps,
        HandleOrigin::Override,
        0,
        false,
        Some(program),
    );
    let old_generation = core.status_json()["generation"].as_u64().unwrap();

    compiler.queue_output(v2.clone());
    write_pack(
        &fx.standalone,
        "tint",
        "ps",
        "baseline",
        &baseline,
        "hlsl-v2",
    );

    // Create*Shader failure: pending is rejected, no alias commit, ledger/active untouched.
    stage_reload(&mut core, &compiler).unwrap();
    let mut ops = FakeHandleOps::new();
    ops.fail_create_at = Some(0);
    present(&mut core, &mut ops);
    assert!(ops.created.is_empty());
    assert!(ops.released.is_empty());
    assert_eq!(ops.alias_commits, 0);
    let status = core.status_json();
    assert_eq!(status["activePack"], "tint");
    assert_eq!(status["generation"], old_generation);
    assert!(status["pendingAction"].is_null());
    assert_eq!(
        status["counters"]["reloads"], 0,
        "a rejected pending swap is not a reload"
    );
    assert_eq!(status["handles"], 1);
    assert!(
        status["lastError"]
            .as_str()
            .unwrap()
            .contains("swap-rejected")
    );

    // Alias commit failure: the created handle is released and the previous aliases/ledger stay.
    stage_reload(&mut core, &compiler).unwrap();
    let mut ops_alias = FakeHandleOps::new();
    ops_alias.fail_replace = true;
    present(&mut core, &mut ops_alias);
    assert_eq!(ops_alias.created.len(), 1);
    assert_eq!(
        ops_alias.released,
        vec![(Stage::Ps, ops_alias.created[0].3)]
    );
    assert_eq!(ops_alias.alias_commits, 0);
    let status = core.status_json();
    assert_eq!(status["activePack"], "tint");
    assert_eq!(status["generation"], old_generation);
    assert_eq!(status["handles"], 1);
    assert!(status["pendingAction"].is_null());
    let (still_old, _) = observe(&mut core, &baseline);
    assert_eq!(
        override_dwords(&still_old),
        crate::shader_bytecode::bytes_to_dwords(&v1).unwrap()
    );

    // A subsequent healthy swap succeeds and replaces the old override bytes.
    stage_reload(&mut core, &compiler).unwrap();
    let mut ops_ok = FakeHandleOps::new();
    present(&mut core, &mut ops_ok);
    assert_eq!(ops_ok.created.len(), 1);
    assert_eq!(ops_ok.created[0].1, v2);
    assert_eq!(core.status_json()["activePack"], "tint");
    assert!(core.status_json()["generation"].as_u64().unwrap() > old_generation);
    assert_eq!(core.status_json()["counters"]["reloads"], 1);
    assert_eq!(core.status_json()["handles"], 2);
}

#[test]
fn shadow_vs_swap_passes_shadow_flag_and_aliases_history() {
    let fx = Fixture::new();
    let baseline = vs_comment(0x1234_5678);
    let override_bytes = vs_min();
    write_pack(
        &fx.standalone,
        "shadow",
        "vs",
        "baseline",
        &baseline,
        "hlsl",
    );
    let mut core = fx.core();
    let compiler = FakeCompiler::always(override_bytes.clone());
    let snap = snapshot(Stage::Vs, &baseline, &baseline);
    let outcome = core.observe_and_select(Stage::Vs, snap, true);
    let program = outcome.program.clone().expect("program ref");
    assert!(outcome.override_dwords.is_none());
    core.on_shader_created(
        0x300,
        Stage::Vs,
        HandleOrigin::Function,
        0,
        true,
        Some(program),
    );
    stage_select(&mut core, &compiler, None, Some("shadow")).unwrap();
    let mut ops = FakeHandleOps::new();
    present(&mut core, &mut ops);
    assert_eq!(ops.created.len(), 1);
    assert_eq!(ops.created[0].0, Stage::Vs);
    assert_eq!(ops.created[0].1, override_bytes);
    assert!(
        ops.created[0].2,
        "live shadow VS handle must be created as shadow"
    );
    let new_handle = ops.created[0].3;
    assert_eq!(
        ops.aliases,
        vec![RawShaderAlias::new(Stage::Vs, 0x300, new_handle)]
    );
    let status = core.status_json();
    assert_eq!(status["activePack"], "shadow");
    assert_eq!(status["programs"]["activeOverrides"], 1);
    assert_eq!(status["handleDetails"]["handles"][0]["isShadow"], true);
    let mut reset = FakeHandleOps::new();
    core.on_reset_before_with(&mut reset);
    assert!(
        reset.released.is_empty(),
        "Reset keeps the bridge-owned shadow handle"
    );
    assert_eq!(core.status_json()["handles"], 2);
    core.on_device_created();
    assert_eq!(core.status_json()["handles"], 0);
}

#[test]
fn function_fallback_with_transformed_baseline_restores_baseline_on_clear() {
    let fx = Fixture::new();
    let baseline = ps_min();
    let input = ps_with_comment();
    let mut core = fx.core();
    let snap = snapshot(Stage::Ps, &input, &baseline);
    let outcome = core.observe_and_select(Stage::Ps, snap, false);
    let program = outcome.program.clone().expect("program ref");
    assert!(outcome.override_dwords.is_none());
    // The built-in baseline changed, but creation fell back to the original function stream.
    core.on_shader_created(
        0x500,
        Stage::Ps,
        HandleOrigin::Function,
        0,
        false,
        Some(program),
    );
    let compiler = FakeCompiler::always(ps_min());
    stage_select(&mut core, &compiler, None, None).unwrap();
    let mut ops = FakeHandleOps::new();
    present(&mut core, &mut ops);
    assert_eq!(ops.created.len(), 1);
    assert_eq!(
        ops.created[0].1, baseline,
        "clear restores the transformed baseline, not the input"
    );
    assert_eq!(
        ops.aliases,
        vec![RawShaderAlias::new(Stage::Ps, 0x500, ops.created[0].3)]
    );
}
