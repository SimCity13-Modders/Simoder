//! Integration tests for the terrain RenderScript `pathsTopDown` veto (seam 30).
//!
//! The host test target has no game image, so these tests pin the parts that can be proven
//! offline: the checked-in live-image prologue of RVA `0x0080_27C0`, fail-closed prefix resolution,
//! the counted-batch catalogue guards, the emitted entry stub's `__thiscall` argument contract, and
//! the city-scope/program-vs-pass candidate selection. The live graph mutation is lead-owned.

use simoder_core::LoadedModuleView;
use simoder_d3d9::region_engine::region_paths::{
    PATH_NODE_VETO_STOLEN_LEN, PATH_NODE_VETO_STUB_LEN, PATHS_PASS_NODE,
    PATHS_TOP_DOWN_PROGRAM_NODE, PathsVetoTarget, SCMAIN_GRAPH_KEY, USE_PATHS_PASS_FALLBACK,
    emit_paths_node_veto_stub, select_paths_veto_target,
};
use simoder_d3d9::{PATCHED_SEAMS, RegionSeam, ResolvedRegionSeams};
use simoder_scripting::RETAIL_SIMCITY_EXE_SHA256;
use strum::VariantArray;

/// Checked-in slices of the verified retail `10.3.6.0` live image.
const PROBE_SLICE_FIXTURE: &str = include_str!("fixtures/simcity-10.3.6.0-probe-slices.txt");

/// PE image base of the verified `SimCity.exe 10.3.6.0` (`0x00400000`).
const PROBE_IMAGE_BASE: u32 = 0x0040_0000;

/// Verified RVA of the terrain RenderScript initializer (`0x00C0_27C0` live VA minus the base).
const PATHS_INIT_RVA: u32 = 0x0080_27C0;

/// `.text` section RVA of the loaded retail image the resolver checks prefixes at.
const TEXT_RVA: u32 = 0x1000;

/// Bytes at the seam: the initializer prologue plus the `call 0x5CD0` getter instruction.
const PATHS_INIT_WINDOW_HEX: &str = "8B442404568BF189460CE8013580FF8B106A0068ADD4300D8BC88B4260";

/// Synthetic `.text` large enough for every prefix-carrying seam's RVA.
const SYNTHETIC_TEXT_LEN: usize = 0x0082_0000;

/// One parsed `entry` record of [`PROBE_SLICE_FIXTURE`].
struct FixtureEntry {
    /// Absolute live-image address (`va` field).
    va: u32,
    /// Exact retail instruction bytes the record verified at `va`.
    bytes: Vec<u8>,
}

/// Parse the named `entry` record of [`PROBE_SLICE_FIXTURE`].
fn fixture_entry(name: &str) -> FixtureEntry {
    let marker = format!("entry {name} ");
    let record = PROBE_SLICE_FIXTURE
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with(&marker))
        .unwrap_or_else(|| panic!("missing fixture entry '{name}'"));
    let mut va = None;
    let mut bytes = None;
    for field in record.split_whitespace() {
        let Some((key, value)) = field.split_once('=') else {
            continue;
        };
        match key {
            "va" => va = Some(u32::from_str_radix(value.trim_start_matches("0x"), 16).expect("va")),
            "bytes" => {
                assert_eq!(value.len() % 2, 0, "fixture byte string");
                bytes = Some(
                    (0..value.len())
                        .step_by(2)
                        .map(|index| {
                            u8::from_str_radix(&value[index..index + 2], 16).expect("fixture hex")
                        })
                        .collect::<Vec<u8>>(),
                );
            }
            "target" => {}
            other => panic!("unknown fixture field '{other}'"),
        }
    }
    FixtureEntry {
        va: va.expect("fixture va"),
        bytes: bytes.expect("fixture bytes"),
    }
}

/// Build a synthetic loaded-module view whose `.text` carries every seam's verified prefix.
fn retail_like_view(corrupt_paths_init: bool) -> Vec<u8> {
    let mut text = vec![0xCCu8; SYNTHETIC_TEXT_LEN];
    for &seam in RegionSeam::VARIANTS
        .iter()
        .filter(|seam| !seam.install_kind().is_slot())
    {
        let (rva, prefix) = seam.retail_spec();
        let offset = (rva - TEXT_RVA) as usize;
        text[offset..offset + prefix.len()].copy_from_slice(prefix);
    }
    if corrupt_paths_init {
        let offset = (PATHS_INIT_RVA - TEXT_RVA) as usize;
        text[offset] ^= 0xFF;
    }
    text
}

/// Borrow a synthetic image as a [`LoadedModuleView`].
fn view(text: &[u8]) -> LoadedModuleView<'_> {
    LoadedModuleView {
        image_base: PROBE_IMAGE_BASE,
        text_rva: TEXT_RVA,
        text,
        rdata_rva: PROBE_IMAGE_BASE,
        rdata: &[],
    }
}

/// The catalogue seam resolves to exactly the checked-in live-image prologue.
#[test]
fn paths_init_seam_pins_the_checked_in_live_image_prologue() {
    let entry = fixture_entry("regionrenderscriptinit");
    assert_eq!(
        entry.va - PROBE_IMAGE_BASE,
        PATHS_INIT_RVA,
        "fixture VA must be the module-relative initializer RVA"
    );
    assert_eq!(
        entry.bytes,
        PATHS_INIT_WINDOW_HEX
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect::<Vec<u8>>(),
        "fixture window drift"
    );

    let (rva, prefix) = RegionSeam::TerrainRenderScriptInit.retail_spec();
    assert_eq!(rva, PATHS_INIT_RVA, "seam RVA");
    assert_eq!(
        &entry.bytes[..prefix.len()],
        prefix,
        "seam prefix must be the start of the recorded live-image window"
    );
    // The detour steals the whole prologue and leaves the following instruction intact: the
    // ten-byte reviewed prologue is exactly `PATH_NODE_VETO_STOLEN_LEN`, and the next byte is the
    // `E8` of the `call 0x5CD0` registration-singleton getter.
    assert_eq!(
        prefix.len(),
        PATH_NODE_VETO_STOLEN_LEN,
        "stolen prologue length"
    );
    assert_eq!(
        prefix,
        &[0x8B, 0x44, 0x24, 0x04, 0x56, 0x8B, 0xF1, 0x89, 0x46, 0x0C]
    );
    assert_eq!(
        entry.bytes[prefix.len()],
        0xE8,
        "call boundary after the prologue"
    );
    let rel = i32::from_le_bytes([
        entry.bytes[prefix.len() + 1],
        entry.bytes[prefix.len() + 2],
        entry.bytes[prefix.len() + 3],
        entry.bytes[prefix.len() + 4],
    ]);
    let call_target = entry
        .va
        .wrapping_add(prefix.len() as u32 + 5)
        .wrapping_add_signed(rel)
        - PROBE_IMAGE_BASE;
    assert_eq!(
        call_target, 0x5CD0,
        "retail registration-singleton getter RVA"
    );

    // The same window pins the reviewed graph key used by the veto.
    assert_eq!(SCMAIN_GRAPH_KEY, 0xD722_55F8);
    let mut code = Vec::new();
    emit_paths_node_veto_stub(&mut code, 0x1000_0000, 0x2000_0000, 0x3000_0000)
        .expect("stub fits the 32-bit address space");
    assert_eq!(code.len(), PATH_NODE_VETO_STUB_LEN);
}

/// A drifted prefix makes the whole bootstrap batch fail closed before any byte is patched.
#[test]
fn paths_init_seam_fails_closed_on_a_mismatched_prefix() {
    // The synthetic image resolves the whole catalogue.
    let text = retail_like_view(false);
    let resolved = ResolvedRegionSeams::resolve_retail(RETAIL_SIMCITY_EXE_SHA256, &view(&text))
        .expect("the synthetic image carries every verified prefix");
    assert_eq!(resolved.len(), RegionSeam::VARIANTS.len());
    assert_eq!(
        resolved.va(RegionSeam::TerrainRenderScriptInit),
        Some(PROBE_IMAGE_BASE + PATHS_INIT_RVA)
    );

    // One flipped byte at the initializer's first byte is a refusal, not a re-resolve.
    let corrupted = retail_like_view(true);
    let error = ResolvedRegionSeams::resolve_retail(RETAIL_SIMCITY_EXE_SHA256, &view(&corrupted))
        .expect_err("a drifted initializer prefix must fail the batch closed");
    assert!(
        error.contains("terrainRenderScriptInit"),
        "refusal must name the seam: {error}"
    );

    // An unknown build is refused before any prefix is consulted.
    assert!(ResolvedRegionSeams::resolve_retail("0000", &view(&text)).is_err());
}

/// The seam is seam 30 of the catalogue and stays a loader-owned operand/stub seam.
#[test]
fn paths_init_seam_is_the_thirtieth_catalogued_seam() {
    assert_eq!(PATCHED_SEAMS.len(), 44, "bootstrap batch");
    assert_eq!(RegionSeam::VARIANTS.len(), 51, "catalogued seams");
    let seam = RegionSeam::TerrainRenderScriptInit;
    assert!(PATCHED_SEAMS.contains(&seam), "seam 30 is installed");
    assert!(
        !seam.is_procedure_entry(),
        "the stub owns the call boundary, so no mod Pre/Post hook may wrap it"
    );
    assert_eq!(seam.install_kind(), simoder_d3d9::InstallKind::OperandPatch);
    let (rva, prefix) = seam.retail_spec();
    assert_eq!(rva, PATHS_INIT_RVA);
    assert_eq!(
        prefix,
        &[0x8B, 0x44, 0x24, 0x04, 0x56, 0x8B, 0xF1, 0x89, 0x46, 0x0C]
    );
}

/// Vanilla/menu contexts never select a veto; the custom city uses the program node by default.
#[test]
fn paths_veto_selection_is_city_scoped_and_defaults_to_the_program_node() {
    assert_eq!(select_paths_veto_target(false, false), None);
    assert_eq!(select_paths_veto_target(false, true), None);
    assert_eq!(
        select_paths_veto_target(true, USE_PATHS_PASS_FALLBACK),
        Some(PathsVetoTarget::PROGRAM)
    );
    assert_eq!(
        PathsVetoTarget::PROGRAM.node_id,
        PATHS_TOP_DOWN_PROGRAM_NODE
    );
    assert_eq!(PathsVetoTarget::PROGRAM.program, "pathsTopDown");
    assert_eq!(PathsVetoTarget::PASS.node_id, PATHS_PASS_NODE);
    const _: () = assert!(!USE_PATHS_PASS_FALLBACK, "containment fallback is opt-in");
    // Repeated initializer invocations plan the same veto: the gate has no per-run state, so the
    // retail setter is called with the same `(node, false)` pair every time.
    let first = select_paths_veto_target(true, USE_PATHS_PASS_FALLBACK);
    for _ in 0..3 {
        assert_eq!(
            select_paths_veto_target(true, USE_PATHS_PASS_FALLBACK),
            first
        );
    }
}

/// The emitted stub replays the `__thiscall`/`ret 4` frame and preserves the original result.
#[test]
fn paths_veto_stub_abi_replays_the_thiscall_frame() {
    let stub = 0x1234_0000u32;
    let original = 0x5678_9000u32;
    let veto = 0x9ABC_D000u32;
    let mut code = Vec::new();
    emit_paths_node_veto_stub(&mut code, stub, original, veto)
        .expect("stub fits the 32-bit address space");
    assert_eq!(code.len(), PATH_NODE_VETO_STUB_LEN);

    let call_target = |offset: usize| {
        assert_eq!(code[offset], 0xE8);
        let rel = i32::from_le_bytes([
            code[offset + 1],
            code[offset + 2],
            code[offset + 3],
            code[offset + 4],
        ]);
        stub.wrapping_add(offset as u32 + 5)
            .wrapping_add_signed(rel)
    };
    // pop return ; pop argument ; push return ; push argument
    assert_eq!(&code[0..4], &[0x58, 0x5A, 0x50, 0x52]);
    assert_eq!(call_target(4), original);
    // push eax ; call veto ; pop eax ; ret
    assert_eq!(code[9], 0x50);
    assert_eq!(call_target(10), veto);
    assert_eq!(&code[15..], &[0x58, 0xC3]);
}
