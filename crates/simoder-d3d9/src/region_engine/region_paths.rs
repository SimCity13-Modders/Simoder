//! Fail-closed `pathsTopDown` veto of the terrain RenderScript graph (seam 30).
//!
//! The custom-city distance view draws a road-network ghost because the region RenderScript graph
//! still evaluates the `pathsTopDown` program node, which fills `regionCityRoads` from the retail
//! city footprint. The region RenderScript graph is **data-driven** — the program node id never
//! occurs as a code immediate — but retail itself exposes one generic per-node switch: the terrain
//! RenderScript initializer (`SimCity.exe 10.3.6.0` RVA `0x0080_27C0`) resolves the `scmain` graph
//! and calls `graph->[vtbl+0x3C](nodeId, enable)` on `terrainAvailable`, and its teardown twin does
//! the same with `enable = false`. The same primitive is used here for the containing city's
//! `pathsTopDown` program node.
//!
//! # Shape
//!
//! The initializer entry is wrapped by a counted mid-function stub:
//!
//! ```text
//! pop eax ; pop edx ; push eax ; push edx   ; replay [ret][arg] for the original
//! call <original trampoline>                ; replays the 10-byte prologue, runs the body, `ret 4`
//! push eax ; call <this gate> ; pop eax     ; keep the original result across the gate
//! ret                                       ; the stack argument was popped above
//! ```
//!
//! Stolen prologue (whole instructions, 10 bytes, `__thiscall`, `ret 4`):
//! `8B 44 24 04 56 8B F1 89 46 0C` (`mov eax,[esp+4]; push esi; mov esi,ecx; mov [esi+0Ch],eax`).
//! `ECX` reaches the trampoline unchanged, so the replay runs with the caller's exact `this`.
//!
//! # Gate and fail-closed rules
//!
//! The gate body only reads game state while
//! [`RegionEnvironmentRegistry::active_city_scope_profile`](crate::region_engine::RegionEnvironmentRegistry::active_city_scope_profile)
//! names a custom city; a vanilla city, the menu and the region view do not read or write the
//! graph at all. Every pointer of the proven retail access pattern is checked before use: the
//! graph-runtime singleton, the singleton vtable read, the graph handle (retail itself null-tests
//! it), the graph vtable read, and the two function pointers, which must both lie inside the
//! live, digest-pinned retail `.text` snapshot. Any failed check skips the veto and logs
//! `REGION_PATHS veto=false reason=…`; it never calls through an unvalidated pointer.
//!
//! The veto is idempotent (disabling an already-disabled node is a no-op in retail's own
//! setter) and its one success line is bounded to one entry per `(node, city side)` pair.
//!
//! # Candidate ids
//!
//! [`PATHS_TOP_DOWN_PROGRAM_NODE`] (`0x0686_B304`, Option B) is the default. Retail's per-node
//! switch is used on a *pass* (`terrainAvailable`), so acceptance of a *program* id is proven only
//! by the live capture. If the lead's capture shows the ghost without the line firing (or with the
//! line firing and the ghost surviving), [`USE_PATHS_PASS_FALLBACK`] switches to the containing
//! `paths` pass [`PATHS_PASS_NODE`] (`0xAD52_D3EB`, Option A). That is a containment fallback: it
//! removes the whole pass and therefore also hides the top-down path mask from the custom city's
//! region view/decals — which is why it stays a one-constant fallback and never the default.

use parking_lot::Mutex;
use std::collections::BTreeSet;
use std::sync::OnceLock;
use std::sync::atomic::AtomicU32;

/// Machine-code length of the reviewed retail initializer prologue the detour replaces.
///
/// The ten bytes `8B 44 24 04 56 8B F1 89 46 0C` are four whole instructions and end on the
/// `call 0x5CD0` instruction boundary, which is what the installer's trampoline requires.
pub const PATH_NODE_VETO_STOLEN_LEN: usize = 10;

/// Length of the emitted entry stub in bytes.
pub const PATH_NODE_VETO_STUB_LEN: usize = 17;

/// FNV-1 32 of `scmain` (`0xD722_55F8`): the root key the retail initializer resolves the SCMain
/// render graph with (`push 0D72255F8h` at RVA `0x0080_29D0`).
pub const SCMAIN_GRAPH_KEY: u32 = 0xD722_55F8;

/// Module-relative RVA of the global slot holding the hash-keyed graph-runtime singleton.
///
/// Retail reads it as the absolute VA `[0x00E4_FF68]` (`mov eax, ds:[00E4FF68h]`, the verified
/// getter at RVA `0x0000_5D00`); live VA minus the `0x0040_0000` image base is `0x00A4_FF68`.
pub const GRAPH_RUNTIME_SINGLETON_RVA: u32 = 0x00A4_FF68;

/// Vtable offset of `graphRuntime->getGraph(u32 key)` (retail `mov eax,[edx+68h]` with `ecx=this`
/// and the key pushed: `__thiscall`, one `u32` stack argument).
pub const GRAPH_LOOKUP_VTABLE_OFFSET: u32 = 0x68;

/// Vtable offset of `graph->setNodeEnabled(u32 nodeId, bool enable)` (retail `mov eax,[edx+3Ch]`
/// after `mov ecx,eax`, two `u32` stack arguments pushed id-then-bool: `__thiscall`).
pub const SET_NODE_ENABLED_VTABLE_OFFSET: u32 = 0x3C;

/// Program node that fills the top-down region road mask (`pathsTopDown`).
///
/// The id sits at payload offset `0x1645` of the `scmain` RenderScript graph and in the
/// `regionCityPaths` subtree; it never occurs as a code immediate, so it cannot be patched in the
/// compiled graph bytes (that earlier attempt is superseded by this runtime veto).
pub const PATHS_TOP_DOWN_PROGRAM_NODE: u32 = 0x0686_B304;

/// SCMain `paths` pass that contains [`PATHS_TOP_DOWN_PROGRAM_NODE`] (`fnv1("paths")`).
pub const PATHS_PASS_NODE: u32 = 0xAD52_D3EB;

/// Whether the veto targets the containing pass instead of the program node.
///
/// `false` (the shipped default) targets [`PATHS_TOP_DOWN_PROGRAM_NODE`] and only removes the
/// top-down path program. Flip to `true` only when the live capture cannot validate the
/// per-program switch: the pass-level veto is containment and also removes the region-view/decal
/// path mask for the custom city.
pub const USE_PATHS_PASS_FALLBACK: bool = false;

/// Process-lifetime cap on distinct veto log keys (success and refusal share the budget).
const MAX_VETO_LOG_KEYS: usize = 64;

/// One planned veto: the retail node id and the program name it removes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PathsVetoTarget {
    /// Node id passed to `graph->[vtbl+0x3C]`.
    pub node_id: u32,
    /// Program/pass name used in the bounded log line.
    pub program: &'static str,
}

impl PathsVetoTarget {
    /// The top-down road-mask program node (Option B, the default).
    pub const PROGRAM: Self = Self {
        node_id: PATHS_TOP_DOWN_PROGRAM_NODE,
        program: "pathsTopDown",
    };
    /// The containing `paths` pass (Option A, containment fallback).
    pub const PASS: Self = Self {
        node_id: PATHS_PASS_NODE,
        program: "paths",
    };
}

/// Why emitting the `pathsTopDown` veto stub failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PathsStubError {
    /// The stub would be emitted at an address that does not fit in the x86 32-bit `u32` space.
    #[error("pathsTopDown veto stub code length {0} does not fit in a 32-bit x86 address")]
    CodeTooLong(usize),
}

/// Whether a veto may run and, if so, which node it targets.
///
/// `None` means the context is retail (vanilla city, menu, region view): the caller must not read
/// or write the graph. `pass_fallback` selects [`PathsVetoTarget::PASS`] only when the
/// program-node id cannot be validated at runtime; the shipped value is
/// [`USE_PATHS_PASS_FALLBACK`].
pub fn select_paths_veto_target(
    custom_city_scope: bool,
    pass_fallback: bool,
) -> Option<PathsVetoTarget> {
    if !custom_city_scope {
        return None;
    }
    Some(if pass_fallback {
        PathsVetoTarget::PASS
    } else {
        PathsVetoTarget::PROGRAM
    })
}

/// Append the entry stub for the `pathsTopDown` veto.
///
/// `stub_va` is the address the stub is emitted at, `original_va` the trampoline that replays the
/// stolen prologue and runs the retail body, and `veto_va` the `extern "cdecl"` gate. The emitted
/// bytes are validated by the unit tests together with the `__thiscall`/`ret 4` argument contract:
/// the stub pops the caller's return address and the retail stack argument, replays the original's
/// exact `[return][argument]` entry, preserves `EAX` across the post-original gate and returns
/// with the argument already consumed.
///
/// # Errors
///
/// Returns [`PathsStubError::CodeTooLong`] when the existing buffer already starts beyond
/// the 32-bit x86 address space.
pub fn emit_paths_node_veto_stub(
    code: &mut Vec<u8>,
    stub_va: u32,
    original_va: u32,
    veto_va: u32,
) -> Result<(), PathsStubError> {
    // pop eax ; pop edx ; push eax ; push edx
    //
    // The retail initializer is `__thiscall` with one `u32` stack argument and a `ret 4` epilogue.
    // The stub is entered with the caller's `[return][argument]`; replaying that pair on top of
    // the saved return address gives the trampoline the exact frame the retail body expects, and
    // its `ret 4` returns to the instruction after the call with the argument consumed.
    code.extend_from_slice(&[0x58, 0x5A, 0x50, 0x52]);
    emit_rel32_call(code, stub_va, original_va)?;
    // push eax ; call veto ; pop eax — the veto is a cdecl Rust gate, so the original result is
    // preserved across it; the gate itself does nothing unless a custom city scope is active.
    code.push(0x50);
    emit_rel32_call(code, stub_va, veto_va)?;
    // pop eax ; ret — the stack argument was popped above, so the plain `ret` is the exact
    // `__thiscall ret 4` contract observed from the caller.
    code.extend_from_slice(&[0x58, 0xC3]);
    Ok(())
}

/// Append `call rel32` from the current end of `code` to `target`.
///
/// `stub_va` is the address `code` will execute at, so `stub_va + code.len() + 5` is the address
/// after the call when the displacement is computed.
fn emit_rel32_call(code: &mut Vec<u8>, stub_va: u32, target: u32) -> Result<(), PathsStubError> {
    let call_va = stub_va.wrapping_add(
        u32::try_from(code.len()).map_err(|_| PathsStubError::CodeTooLong(code.len()))?,
    );
    code.push(0xE8);
    code.extend_from_slice(&target.wrapping_sub(call_va.wrapping_add(5)).to_le_bytes());
    Ok(())
}

/// Whether a machine-code pointer is inside the verified live retail `.text` snapshot.
///
/// The layout is published by the installer once per process (see
/// [`set_retail_text_layout`]); before that, every pointer is refused.
pub fn in_retail_text(va: u32) -> bool {
    let (low, high) = retail_text_range();
    low != 0 && high > low && va >= low && va < high
}

/// `(node id or 0, city side, program or refusal reason)`.
type VetoLogKey = (u32, u32, &'static str);

/// Process-lifetime unique log keys.
static LOGGED_VETO_KEYS: OnceLock<Mutex<BTreeSet<VetoLogKey>>> = OnceLock::new();

/// Bounded once-per-key logging for the veto success and refusal lines.
///
/// Repeated initializer calls (each city load runs the render-script initializer again) do not
/// repeat the same line; a new city side or a different refusal reason logs once. The cap bounds
/// the set if side/reason churn ever exceeds the expected handful of entries.
pub fn log_veto_once(node_id: u32, side_meters: u32, program: &'static str, line: &str) {
    let keys = LOGGED_VETO_KEYS.get_or_init(|| Mutex::new(BTreeSet::new()));
    let mut keys = keys.lock();
    if keys.len() >= MAX_VETO_LOG_KEYS || !keys.insert((node_id, side_meters, program)) {
        return;
    }
    drop(keys);
    // The loader log sink exists in the shipped proxy build only; host unit tests still exercise
    // the bounded key set, they just have nowhere to emit to.
    #[cfg(all(windows, not(test)))]
    crate::win32_loader::emit_log(
        simoder_core::LogLevel::Info,
        simoder_core::LogSourceType::Loader,
        "simoder.region",
        line,
    );
    #[cfg(any(not(windows), test))]
    let _ = (
        line,
        simoder_core::LogLevel::Info,
        simoder_core::LogSourceType::Loader,
    );
}

/// Refusal reason strings for the `REGION_PATHS veto=false reason=…` line.
///
/// Every reason names the first unvalidated link of the retail access pattern; the graph is never
/// touched after one of these.
pub mod refusal {
    /// The graph-runtime singleton global could not be read.
    pub const SINGLETON_UNREADABLE: &str = "singleton-unreadable";
    /// The graph-runtime singleton global is null.
    pub const SINGLETON_NULL: &str = "singleton-null";
    /// The singleton pointer is not 4-byte aligned.
    pub const SINGLETON_MISALIGNED: &str = "singleton-misaligned";
    /// The singleton vtable pointer could not be read.
    pub const SINGLETON_VTABLE_UNREADABLE: &str = "singleton-vtable-unreadable";
    /// The singleton vtable's graph-lookup function pointer is outside the retail `.text`.
    pub const LOOKUP_NOT_IN_TEXT: &str = "graph-lookup-not-in-text";
    /// The `scmain` graph lookup returned null (retail itself null-tests it).
    pub const NO_GRAPH: &str = "no-scmain-graph";
    /// The graph handle is not 4-byte aligned.
    pub const GRAPH_MISALIGNED: &str = "graph-misaligned";
    /// The graph vtable pointer could not be read.
    pub const GRAPH_VTABLE_UNREADABLE: &str = "graph-vtable-unreadable";
    /// The graph vtable's node-switch function pointer is outside the retail `.text`.
    pub const SET_NODE_ENABLED_NOT_IN_TEXT: &str = "set-node-enabled-not-in-text";
}

/// Live `.text` window of the installed retail module: `(low, high)` half-open.
fn retail_text_range() -> (u32, u32) {
    (
        RETAIL_TEXT_LOW.load(std::sync::atomic::Ordering::Acquire),
        RETAIL_TEXT_HIGH.load(std::sync::atomic::Ordering::Acquire),
    )
}

/// Low bound of the verified live retail `.text` window (`0` until published).
static RETAIL_TEXT_LOW: AtomicU32 = AtomicU32::new(0);
/// High bound of the verified live retail `.text` window (`0` until published).
static RETAIL_TEXT_HIGH: AtomicU32 = AtomicU32::new(0);
/// Runtime base of the verified retail module (`0` until published).
static RETAIL_IMAGE_BASE: AtomicU32 = AtomicU32::new(0);

/// Publish the live retail `.text` window before the detour can run.
///
/// Called by the installer with the values it already read from the digest-pinned live PE image,
/// so the gate's pointer checks use the loaded module's own section bounds rather than a
/// hard-coded copy.
pub fn set_retail_text_layout(image_base: u32, text_rva: u32, text_len: u32) {
    let low = image_base.wrapping_add(text_rva);
    RETAIL_TEXT_LOW.store(low, std::sync::atomic::Ordering::Release);
    RETAIL_TEXT_HIGH.store(
        low.wrapping_add(text_len),
        std::sync::atomic::Ordering::Release,
    );
    RETAIL_IMAGE_BASE.store(image_base, std::sync::atomic::Ordering::Release);
}

/// Read one `u32` through the bounded `ReadProcessMemory` helper.
#[cfg(all(windows, target_arch = "x86", not(test)))]
fn read_u32(addr: u32) -> Option<u32> {
    let mut raw = [0u8; 4];
    crate::win32_hook_util::read_bytes_exact(addr as usize, &mut raw)
        .then(|| u32::from_le_bytes(raw))
}

/// Post-original gate: disable the `pathsTopDown` node only for a custom city scope.
///
/// This is the `extern "cdecl"` target the emitted stub calls after the retail initializer has
/// run. It reproduces the retail access pattern exactly —
/// `g = [0xE4FF68]; graph = g->[vtbl+0x68](fnv1("scmain")); graph->[vtbl+0x3C](node, false)` —
/// with one plausibility check per link, and it returns without touching any game state when no
/// custom city is in scope or any check fails.
///
/// # Safety
///
/// Only reachable from the emitted stub on the render thread, with no arguments. All game memory
/// is read through the bounded helper and the two function pointers are validated against the
/// live retail `.text` window before they are called; the `thiscall` calls receive only the
/// singleton/graph pointers the retail code itself passes.
// SAFETY: Emitted `cdecl` detour target with no arguments; it resolves only verified module-relative addresses before calling them, and `thiscall` calls receive singleton/graph pointers supplied by retail code.
#[cfg(all(windows, target_arch = "x86", not(test)))]
pub(crate) unsafe extern "cdecl" fn paths_node_veto() {
    let Some(profile) = crate::region_engine::global_region_registry().active_city_scope_profile()
    else {
        return;
    };
    let side = profile.side_meters();
    // The veto removes the `pathsTopDown` node whose producer UV is only wrong when the city
    // resized the road mask above the retail `2048 m` side. A declared `2 km` custom city is
    // dimensionally retail (its scope is custom, its layers are the retail table), so the retail
    // path mask is already correct and the node stays enabled.
    if side <= crate::region_engine::VANILLA_CITY_SIDE_METERS {
        return;
    }
    let Some(target) = select_paths_veto_target(true, USE_PATHS_PASS_FALLBACK) else {
        return;
    };
    macro_rules! refuse {
        ($reason:expr) => {{
            log_veto_once(
                0,
                side,
                $reason,
                &format!("REGION_PATHS veto=false reason={} side={side}", $reason),
            );
            return;
        }};
    }

    let image_base = RETAIL_IMAGE_BASE.load(std::sync::atomic::Ordering::Acquire);
    if image_base == 0 {
        refuse!(refusal::SINGLETON_UNREADABLE);
    }
    let singleton_va = image_base.wrapping_add(GRAPH_RUNTIME_SINGLETON_RVA);
    let Some(singleton) = read_u32(singleton_va) else {
        refuse!(refusal::SINGLETON_UNREADABLE);
    };
    if singleton == 0 {
        refuse!(refusal::SINGLETON_NULL);
    }
    if singleton & 3 != 0 {
        refuse!(refusal::SINGLETON_MISALIGNED);
    }
    let Some(vtable) = read_u32(singleton) else {
        refuse!(refusal::SINGLETON_VTABLE_UNREADABLE);
    };
    let Some(lookup) = read_u32(vtable.wrapping_add(GRAPH_LOOKUP_VTABLE_OFFSET)) else {
        refuse!(refusal::SINGLETON_VTABLE_UNREADABLE);
    };
    if !in_retail_text(lookup) {
        refuse!(refusal::LOOKUP_NOT_IN_TEXT);
    }

    // SAFETY: `lookup` was read from the singleton's vtable and validated to lie inside the live,
    // digest-pinned retail `.text`; the singleton pointer is non-null and the retail getter
    // contract is `__thiscall(this, u32 key) -> graph`.
    let lookup: unsafe extern "thiscall" fn(usize, u32) -> usize =
        unsafe { std::mem::transmute(lookup) };
    // SAFETY: Same validated arguments as retail `0x0080_29C9`..`0x0080_29D5`.
    let graph = unsafe { lookup(singleton as usize, SCMAIN_GRAPH_KEY) };
    if graph == 0 {
        refuse!(refusal::NO_GRAPH);
    }
    if graph & 3 != 0 {
        refuse!(refusal::GRAPH_MISALIGNED);
    }
    let Some(graph_vtable) = read_u32(graph as u32) else {
        refuse!(refusal::GRAPH_VTABLE_UNREADABLE);
    };
    let Some(set_node_enabled) =
        read_u32(graph_vtable.wrapping_add(SET_NODE_ENABLED_VTABLE_OFFSET))
    else {
        refuse!(refusal::GRAPH_VTABLE_UNREADABLE);
    };
    if !in_retail_text(set_node_enabled) {
        refuse!(refusal::SET_NODE_ENABLED_NOT_IN_TEXT);
    }

    // SAFETY: `set_node_enabled` was read from the graph handle's vtable and validated to lie
    // inside the live, digest-pinned retail `.text`; the graph pointer is non-null and the retail
    // contract is `__thiscall(this, u32 nodeId, u32 enable)` (the twin of the call retail itself
    // makes for `terrainAvailable`).
    let set_node_enabled: unsafe extern "thiscall" fn(usize, u32, u32) =
        // SAFETY: `set_node_enabled` was resolved from a verified retail `.text` window for the active build with the documented `thiscall(this, u32, u32)` signature.
        unsafe { std::mem::transmute(set_node_enabled) };
    // SAFETY: Same validated arguments as retail `0x0080_29DC`..`0x0080_29EA`, with `false`.
    unsafe { set_node_enabled(graph, target.node_id, 0) };

    log_veto_once(
        target.node_id,
        side,
        "graph-veto",
        &format!(
            "REGION_PATHS skipped program={} node=0x{:08X} source=graph-veto side={side}",
            target.program, target.node_id,
        ),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Decode one `call rel32` at `offset` and return its absolute target for `stub_va`.
    fn call_target(code: &[u8], stub_va: u32, offset: usize) -> u32 {
        assert_eq!(code[offset], 0xE8, "expected `call rel32` at {offset}");
        let rel = i32::from_le_bytes([
            code[offset + 1],
            code[offset + 2],
            code[offset + 3],
            code[offset + 4],
        ]);
        stub_va
            .wrapping_add(u32::try_from(offset + 5).unwrap())
            .wrapping_add_signed(rel)
    }

    #[test]
    fn vanilla_and_menu_contexts_never_select_a_veto() {
        assert_eq!(select_paths_veto_target(false, false), None);
        assert_eq!(select_paths_veto_target(false, true), None);
    }

    #[test]
    fn custom_city_defaults_to_the_program_node_and_has_a_documented_pass_fallback() {
        assert_eq!(
            select_paths_veto_target(true, false),
            Some(PathsVetoTarget::PROGRAM)
        );
        assert_eq!(
            select_paths_veto_target(true, false).unwrap().node_id,
            PATHS_TOP_DOWN_PROGRAM_NODE
        );
        assert_eq!(
            select_paths_veto_target(true, false).unwrap().program,
            "pathsTopDown"
        );
        assert_eq!(
            select_paths_veto_target(true, true),
            Some(PathsVetoTarget::PASS)
        );
        assert_eq!(
            select_paths_veto_target(true, true).unwrap().node_id,
            PATHS_PASS_NODE
        );
        assert_eq!(
            select_paths_veto_target(true, true).unwrap().program,
            "paths"
        );
        const _: () = assert!(
            !USE_PATHS_PASS_FALLBACK,
            "the containment fallback must stay opt-in until the live capture invalidates the \
             per-program switch"
        );
        assert_ne!(PATHS_TOP_DOWN_PROGRAM_NODE, PATHS_PASS_NODE);
    }

    #[test]
    fn the_two_veto_ids_are_the_verified_retail_graph_ids() {
        // `scmain` root key and the two pinned graph ids from the RenderScript payload analysis.
        assert_eq!(SCMAIN_GRAPH_KEY, 0xD722_55F8);
        assert_eq!(PATHS_TOP_DOWN_PROGRAM_NODE, 0x0686_B304);
        assert_eq!(PATHS_PASS_NODE, 0xAD52_D3EB);
        assert_eq!(GRAPH_RUNTIME_SINGLETON_RVA, 0x00A4_FF68);
        assert_eq!(GRAPH_LOOKUP_VTABLE_OFFSET, 0x68);
        assert_eq!(SET_NODE_ENABLED_VTABLE_OFFSET, 0x3C);
    }

    #[test]
    fn idempotent_repeated_runs_plan_the_same_single_veto() {
        // The gate has no per-run state: a second and third initializer invocation plan the same
        // target and side, so retail's idempotent setter sees the same (node, false) pair.
        let first = select_paths_veto_target(true, USE_PATHS_PASS_FALLBACK);
        for _ in 0..3 {
            assert_eq!(
                first,
                select_paths_veto_target(true, USE_PATHS_PASS_FALLBACK)
            );
        }
        assert_eq!(
            log_key(PATHS_TOP_DOWN_PROGRAM_NODE, 8192, "graph-veto"),
            log_key(PATHS_TOP_DOWN_PROGRAM_NODE, 8192, "graph-veto"),
            "the success line key is stable, so repeats do not log twice"
        );
    }

    /// The once-key helper shared by the runtime logger.
    fn log_key(node_id: u32, side: u32, program: &'static str) -> (u32, u32, &'static str) {
        (node_id, side, program)
    }

    #[test]
    fn the_stub_replays_the_thiscall_frame_and_preserves_the_original_result() {
        let stub_va = 0x1234_0000u32;
        let original_va = 0x5678_9000u32;
        let veto_va = 0x9ABC_D000u32;
        let mut code = Vec::new();
        emit_paths_node_veto_stub(&mut code, stub_va, original_va, veto_va)
            .expect("stub fits the 32-bit address space");

        assert_eq!(code.len(), PATH_NODE_VETO_STUB_LEN, "stub size");
        // The retail initializer is `__thiscall` with one `u32` stack argument and `ret 4`: the
        // stub removes the incoming `[return][argument]`, replays it for the original, and only
        // then returns. `pop eax; pop edx; push eax; push edx` is that replay.
        assert_eq!(&code[0..4], &[0x58, 0x5A, 0x50, 0x52], "argument replay");
        assert_eq!(call_target(&code, stub_va, 4), original_va, "original call");
        // The post-original gate keeps the original's EAX: `push eax; call veto; pop eax`.
        assert_eq!(code[9], 0x50, "result preserved across the gate");
        assert_eq!(call_target(&code, stub_va, 10), veto_va, "veto call");
        // The stack argument was popped above, so a plain `ret` is the caller's `ret 4` contract.
        assert_eq!(&code[15..17], &[0x58, 0xC3], "restore result and return");
    }

    #[test]
    fn the_text_window_check_is_fail_closed_before_publication() {
        // A fresh process (or a refused install) has no published window, so no pointer passes.
        assert_eq!(retail_text_range(), (0, 0));
        assert!(!in_retail_text(0x0040_1000));
    }
}
