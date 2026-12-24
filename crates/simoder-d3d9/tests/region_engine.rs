//! Integration tests for `simoder_d3d9::region_engine`.

use simoder_core::LoadedModuleView;
use simoder_d3d9::region_engine::activation::CityScopeSource;
use simoder_d3d9::region_engine::save_environments::AliasStateSource;
use simoder_d3d9::region_engine::{
    AUTHORED_RASTER_METERS_PER_PIXEL, COPY_CONTROL_MAP_PROGRAM_SLOT_LEN,
    COPY_CONTROL_MAP_RECORD_SAMPLE_LEN, COPY_CONTROL_MAP_SHADER_NAME, COPY_CONTROL_MAP_STOCK_BODY,
    CityDimensionProfile, HEIGHT_SPAN_BITS, HEIGHT_SPAN_METERS, InstanceEnvironmentMatch,
    LayerVariant, PLAY_AREA_HALF_EXTENT, RASTER_POLICY_VERSION, RasterFamily,
    RegionEnvironmentRegistry, RegionProfileError, SharedAliasSiteLayout, StateEnvironmentLayout,
    ZONING_GRID_INNER_DISPATCH, ZoningChunkSlot, ZoningGridManager, adopt_city_environment,
    clear_city_scope, copy_control_map_float32_ps30_bytes, copy_control_map_instruction_bytes,
    copy_control_map_name_offset, copy_control_map_program_kind, copy_control_map_ps30_words,
    global_region_registry, is_copy_control_map_shader, original_height_sample_index,
    patch_control_map_renderscript, play_area_bounds,
    stubs::{
        COLLISION_TERRAIN_BOUNDS_STOLEN_LEN, D3DX_COMPILE_THUNK_RVA, D3DX_COMPILE_WINDOW_LEAD,
        D3DX_COMPILE_WINDOW_LEN, GateAddresses, MAP_BOUNDS_TERRAIN_BOUNDS_PAIR_OFFSET,
        MAP_BOUNDS_TERRAIN_BOUNDS_STOLEN_LEN, MAP_BOUNDS_TERRAIN_MIP_PAIR_OFFSET,
        MAP_BOUNDS_TERRAIN_MIP_STOLEN_LEN, ORIGINAL_HEIGHT_SAMPLER_STOLEN_LEN,
        SHADER_CACHE_LENGTH_STACK_OFFSET, SHADER_CACHE_LENGTH_WINDOW_LEN, SHADER_CACHE_WINDOW_LEAD,
        VERTEX_CREATE_WRAPPER_RVA, d3dx_compile_window, emit_collision_terrain_bounds_stub,
        emit_create_pixel_shader_stub, emit_create_vertex_shader_stub, emit_d3dx_compile_stub,
        emit_ecogame_bounds_stub, emit_ecogame_grid_stub, emit_f0_shift_stub,
        emit_map_bounds_terrain_bounds_stub, emit_map_bounds_terrain_mip_stub,
        emit_original_height_sampler_stub, emit_physics_face_stub, emit_stamp_align_stub,
        emit_stamp_half_stub, emit_stamp_width_stub, shader_cache_length_window,
    },
    validate_ps30_token_stream,
};
use simoder_d3d9::vftable::ShaderKind;
use simoder_d3d9::{PATCHED_SEAMS, RegionSeam, ResolvedRegionSeams};
use simoder_scripting::RETAIL_SIMCITY_EXE_SHA256;
use strum::VariantArray;

/// The external `cZoningGrid` chunk buffer is provisioned by the `Init`/`Shutdown` detours and the
/// five inner consumers dispatch to it. The flag is asserted
/// compile time so a regression that defers the dispatch again must update this file and the
/// documentation together.
const _: () = assert!(ZONING_GRID_INNER_DISPATCH);

/// Test addresses for the four shared two-level gate words.
const GATE: GateAddresses = GateAddresses {
    state_environment_adopter: 0x1122_BB44,
    custom_active: 0x5566_7788,
    environment: 0x99AA_BBCC,
    alternate_environment: 0x99AA_BC44,
    city_environment: 0xDDEE_FF11,
    city_environment_known: 0x2233_4455,
    render_alias_environment: 0x99AA_BD44,
    instance_reject_log: 0x3344_5566,
    city_reject_log: 0x7788_99AA,
};

/// Build a test profile through the production side-based default `layerVariant` resolver
/// 8 km resolves `Balanced`, 4 km `Quality`, 32 km `Minimal`,
/// `source=Default`. Explicit `with_layer_variant` declarations are preserved unchanged.
fn resolved(profile: CityDimensionProfile) -> CityDimensionProfile {
    profile
        .resolve_layer_variant()
        .expect("test profile resolves")
}

/// The shipped replay-branch logger call: `pushad ; pushfd ; call dword ptr [slot] ; popfd ; popad`.
///
/// Appended by every production gate stub to the retail-replay branch, after the `pop eax ; popfd`
/// that restores the entry state.
fn replay_log_call(slot: u32) -> Vec<u8> {
    let mut bytes = vec![0x60, 0x9C, 0xFF, 0x15];
    bytes.extend_from_slice(&slot.to_le_bytes());
    bytes.extend_from_slice(&[0x9D, 0x61]);
    bytes
}

/// City EGB environment of the measured custom city (`0xE11F2425`).
const CITY_ENVIRONMENT: u32 = 0xE11F_2425;
/// Region-game EGB environment measured in `10.3.6.0` (`0x6BEC5DFF`).
const REGION_ENVIRONMENT: u32 = 0x6BEC_5DFF;

/// Checked-in slice of the verified retail `10.3.6.0` image, shared by the byte-exact site tests.
const PROBE_SLICE_FIXTURE: &str = include_str!("fixtures/simcity-10.3.6.0-probe-slices.txt");

/// PE image base of the verified `SimCity.exe 10.3.6.0` (`0x00400000`).
const PROBE_IMAGE_BASE: u32 = 0x0040_0000;

/// One parsed `entry` record of [`PROBE_SLICE_FIXTURE`].
struct FixtureEntry {
    /// Absolute live-image address (`va` field).
    va: u32,
    /// Exact retail instruction bytes the record verified at `va`.
    bytes: Vec<u8>,
}

/// Decode one fixture hex byte string.
fn fixture_hex_bytes(value: &str) -> Vec<u8> {
    assert_eq!(value.len() % 2, 0, "fixture byte string {value}");
    (0..value.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&value[index..index + 2], 16).expect("fixture hex byte"))
        .collect()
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
            "va" => {
                va = Some(
                    u32::from_str_radix(value.trim_start_matches("0x"), 16).expect("fixture va"),
                )
            }
            "target" => {
                let _ = u32::from_str_radix(value.trim_start_matches("0x"), 16)
                    .expect("fixture target");
            }
            "bytes" => bytes = Some(fixture_hex_bytes(value)),
            other => panic!("unknown fixture field '{other}'"),
        }
    }
    FixtureEntry {
        va: va.expect("fixture va"),
        bytes: bytes.expect("fixture bytes"),
    }
}

/// Simulate the shared instance gate's city-context publication for the tests.
fn publish_city_environment(reg: &RegionEnvironmentRegistry, environment: u32) {
    use std::sync::atomic::Ordering;
    reg.active_scalars()
        .city_environment
        .store(environment, Ordering::Release);
    reg.active_scalars()
        .city_environment_known
        .store(true, Ordering::Release);
}

/// Build the emitted-gate address bundle for a live test registry and its scalar block.
fn registry_gate(reg: &RegionEnvironmentRegistry) -> GateAddresses {
    let scalars = reg.active_scalars();
    GateAddresses {
        state_environment_adopter: 0,
        custom_active: (&raw const *reg.custom_active_flag()) as usize as u32,
        environment: (&raw const scalars.environment_id) as usize as u32,
        alternate_environment: (&raw const scalars.alternate_environment_id) as usize as u32,
        city_environment: (&raw const scalars.city_environment) as usize as u32,
        city_environment_known: (&raw const scalars.city_environment_known) as usize as u32,
        render_alias_environment: (&raw const scalars.render_alias_environment) as usize as u32,
        instance_reject_log: 0,
        city_reject_log: 0,
    }
}

/// Test oracle for the emitted render/stamp gate's environment comparison.
///
/// Reads the same scalar words as `emit_render_city_gate` (profile id, unique alias, declared
/// region alias); production has no Rust wrapper for this emitted gate, so the tests evaluate it
/// here while [`render_gate_targets_for`] pins the emitted byte shape.
fn render_gate_match(
    reg: &RegionEnvironmentRegistry,
    environment: u32,
) -> InstanceEnvironmentMatch {
    use std::sync::atomic::Ordering;
    let scalars = reg.active_scalars();
    let accepts =
        |environment_id: u64| u32::try_from(environment_id).is_ok_and(|id| environment == id);
    if accepts(scalars.environment_id.load(Ordering::Acquire)) {
        InstanceEnvironmentMatch::Profile
    } else if accepts(scalars.alternate_environment_id.load(Ordering::Acquire)) {
        InstanceEnvironmentMatch::Alias
    } else {
        let alias = scalars.render_alias_environment.load(Ordering::Acquire);
        if alias == environment {
            InstanceEnvironmentMatch::Alias
        } else {
            InstanceEnvironmentMatch::None
        }
    }
}

/// Test oracle for the complete emitted render/stamp gate decision.
fn render_gate_open(reg: &RegionEnvironmentRegistry) -> bool {
    use std::sync::atomic::Ordering;
    if !reg.is_custom_active() {
        return false;
    }
    let scalars = reg.active_scalars();
    if !scalars.city_environment_known.load(Ordering::Acquire) {
        return false;
    }
    let environment = scalars.city_environment.load(Ordering::Acquire);
    render_gate_match(reg, environment) != InstanceEnvironmentMatch::None
}

/// Decode the fixed shared two-level gate prefix and return its five vanilla-branch targets.
///
/// The gate is the one implementation of the decision in emitted form: custom-active flag,
/// city-environment-known flag, profile-id high half, the profile id against the published city
/// environment, then the **active profile's provisioned region alias** (non-`u32` and mismatch).
/// Each failed condition must jump to the caller's vanilla replay; the profile-id match jumps
/// forward past the alias block and is not one of them.
fn city_gate_targets(code: &[u8]) -> [usize; 5] {
    assert_eq!(&code[0..2], &[0x9C, 0x50], "gate: pushfd ; push eax");
    assert_eq!(
        &code[2..4],
        &[0x80, 0x3D],
        "gate: cmp byte [custom_active],0"
    );
    assert_eq!(&code[4..8], &GATE.custom_active.to_le_bytes());
    assert_eq!(code[8], 0x00);
    assert_eq!(code[9], 0x74, "gate: je vanilla on profile inactive");
    let active = 10 + 1 + code[10] as usize;
    assert_eq!(
        &code[11..13],
        &[0x80, 0x3D],
        "gate: cmp byte [city_environment_known],0"
    );
    assert_eq!(&code[13..17], &GATE.city_environment_known.to_le_bytes());
    assert_eq!(code[17], 0x00);
    assert_eq!(code[18], 0x74, "gate: je vanilla on unknown city context");
    let known = 19 + 1 + code[19] as usize;
    assert_eq!(
        &code[20..22],
        &[0x83, 0x3D],
        "gate: cmp dword [environment+4],0"
    );
    assert_eq!(
        &code[22..26],
        &GATE.environment.wrapping_add(4).to_le_bytes()
    );
    assert_eq!(code[26], 0x00);
    assert_eq!(code[27], 0x75, "gate: jne vanilla on non-u32 profile id");
    let high_half = 28 + 1 + code[28] as usize;
    assert_eq!(code[29], 0xA1, "gate: mov eax,[city_environment]");
    assert_eq!(&code[30..34], &GATE.city_environment.to_le_bytes());
    assert_eq!(&code[34..36], &[0x3B, 0x05], "gate: cmp eax,[environment]");
    assert_eq!(&code[36..40], &GATE.environment.to_le_bytes());
    assert_eq!(
        code[40], 0x74,
        "gate: je matched on the profile environment"
    );
    let profile_match = 41 + 1 + code[41] as usize;
    assert_eq!(
        &code[42..44],
        &[0x83, 0x3D],
        "gate: cmp dword [alternate_environment+4],0"
    );
    assert_eq!(
        &code[44..48],
        &GATE.alternate_environment.wrapping_add(4).to_le_bytes()
    );
    assert_eq!(code[48], 0x00);
    assert_eq!(code[49], 0x75, "gate: jne vanilla on non-u32 alias");
    let alternate_high_half = 50 + 1 + code[50] as usize;
    assert_eq!(
        &code[51..53],
        &[0x3B, 0x05],
        "gate: cmp eax,[alternate_environment]"
    );
    assert_eq!(&code[53..57], &GATE.alternate_environment.to_le_bytes());
    assert_eq!(code[57], 0x75, "gate: jne vanilla on alias mismatch");
    let alternate = 58 + 1 + code[58] as usize;
    assert_eq!(
        profile_match, 59,
        "the accepted branch skips the 17-byte alias block"
    );
    [active, known, high_half, alternate_high_half, alternate]
}

/// Decode the render/stamp gate prefix used by the `StampTheMaps` write-back stubs and return its
/// five vanilla-branch targets.
///
/// The gate is [`city_gate_targets`] widened by one `cmp eax, [render_alias_environment]` after
/// the unique-alias comparison: a unique alias match skips the new comparison, while a shared
/// declared-region alias reaches it and only rejects when it differs from the published city
/// environment. The matched block follows the render-alias reject at byte 67.
fn render_gate_targets_for(code: &[u8], gate: GateAddresses) -> [usize; 5] {
    assert_eq!(&code[0..2], &[0x9C, 0x50], "render gate: pushfd ; push eax");
    assert_eq!(&code[2..4], &[0x80, 0x3D]);
    assert_eq!(&code[4..8], &gate.custom_active.to_le_bytes());
    assert_eq!(code[8], 0x00);
    assert_eq!(code[9], 0x74, "render gate: je vanilla on profile inactive");
    let active = 10 + 1 + code[10] as usize;
    assert_eq!(&code[11..13], &[0x80, 0x3D]);
    assert_eq!(&code[13..17], &gate.city_environment_known.to_le_bytes());
    assert_eq!(code[17], 0x00);
    assert_eq!(
        code[18], 0x74,
        "render gate: je vanilla on unknown city context"
    );
    let known = 19 + 1 + code[19] as usize;
    assert_eq!(&code[20..22], &[0x83, 0x3D]);
    assert_eq!(
        &code[22..26],
        &gate.environment.wrapping_add(4).to_le_bytes()
    );
    assert_eq!(code[26], 0x00);
    assert_eq!(
        code[27], 0x75,
        "render gate: jne vanilla on non-u32 profile id"
    );
    let high_half = 28 + 1 + code[28] as usize;
    assert_eq!(code[29], 0xA1, "render gate: mov eax,[city_environment]");
    assert_eq!(&code[30..34], &gate.city_environment.to_le_bytes());
    assert_eq!(&code[34..36], &[0x3B, 0x05]);
    assert_eq!(&code[36..40], &gate.environment.to_le_bytes());
    assert_eq!(code[40], 0x74, "render gate: je matched on profile env");
    let profile_match = 41 + 1 + code[41] as usize;
    assert_eq!(&code[42..44], &[0x83, 0x3D]);
    assert_eq!(
        &code[44..48],
        &gate.alternate_environment.wrapping_add(4).to_le_bytes()
    );
    assert_eq!(code[48], 0x00);
    assert_eq!(code[49], 0x75, "render gate: jne vanilla on non-u32 alias");
    let alternate_high_half = 50 + 1 + code[50] as usize;
    assert_eq!(&code[51..53], &[0x3B, 0x05]);
    assert_eq!(&code[53..57], &gate.alternate_environment.to_le_bytes());
    assert_eq!(code[57], 0x74, "render gate: je matched on unique alias");
    let unique_alias_match = 58 + 1 + code[58] as usize;
    assert_eq!(
        &code[59..61],
        &[0x3B, 0x05],
        "render gate: cmp eax,[render_alias_environment]"
    );
    assert_eq!(&code[61..65], &gate.render_alias_environment.to_le_bytes());
    assert_eq!(
        code[65], 0x75,
        "render gate: jne vanilla on render alias mismatch"
    );
    let render_alias_mismatch = 66 + 1 + code[66] as usize;
    assert_eq!(profile_match, 67, "profile match skips the alias blocks");
    assert_eq!(
        unique_alias_match, 67,
        "unique alias match skips the render alias check"
    );
    [
        active,
        known,
        high_half,
        alternate_high_half,
        render_alias_mismatch,
    ]
}

/// Decode the render/stamp gate with the shared synthetic [`GATE`] addresses.
fn render_gate_targets(code: &[u8]) -> [usize; 5] {
    render_gate_targets_for(code, GATE)
}
#[path = "region_engine/active_profile_slices.rs"]
mod active_profile_slices;
#[path = "region_engine/gate_activation.rs"]
mod gate_activation;
#[path = "region_engine/map_bounds.rs"]
mod map_bounds;
#[path = "region_engine/profiles.rs"]
mod profiles;
#[path = "region_engine/render_gate.rs"]
mod render_gate;
#[path = "region_engine/runtime_slices.rs"]
mod runtime_slices;
#[path = "region_engine/sampler_collision.rs"]
mod sampler_collision;
#[path = "region_engine/scope_publication.rs"]
mod scope_publication;
#[path = "region_engine/seam_redirects.rs"]
mod seam_redirects;
#[path = "region_engine/shared_alias.rs"]
mod shared_alias;
#[path = "region_engine/stub_emitters.rs"]
mod stub_emitters;
#[path = "region_engine/terrain_stubs.rs"]
mod terrain_stubs;

/// Shared Schema-4 fixture: an 8 km SuperFlat profile and a 4 km MixedSizes profile both
/// provision the donor regional site-0 alias `0x6BEC5DFF`.
fn shared_alias_registry() -> (
    RegionEnvironmentRegistry,
    CityDimensionProfile,
    CityDimensionProfile,
) {
    const SHARED_ALIAS: u32 = REGION_ENVIRONMENT;
    const SUPERFLAT_CITY: u32 = 0x534D_0000;
    const MID_C_CITY: u32 = 0x534D_0003;
    let registry = RegionEnvironmentRegistry::new();
    let superflat_8k = resolved(
        CityDimensionProfile::new(8192, 512, 1024, 512, 2048).expect("8 km profile is valid"),
    );
    let mid_c_4k = resolved(
        CityDimensionProfile::new(4096, 256, 512, 512, 2048).expect("4 km profile is valid"),
    );
    registry
        .register_profile("mod.superflat", u64::from(SUPERFLAT_CITY), superflat_8k)
        .expect("8 km profile registers");
    registry
        .provision_environment_alias(
            "mod.superflat",
            u64::from(SUPERFLAT_CITY),
            u64::from(SHARED_ALIAS),
        )
        .expect("shared alias provisions for the 8 km region");
    registry
        .register_profile("mod.mixedsizes", u64::from(MID_C_CITY), mid_c_4k)
        .expect("4 km profile registers");
    registry
        .provision_environment_alias(
            "mod.mixedsizes",
            u64::from(MID_C_CITY),
            u64::from(SHARED_ALIAS),
        )
        .expect("shared alias provisions for the 4 km region");
    (registry, superflat_8k, mid_c_4k)
}
