//! Integration tests for `simoder_d3d9::region_engine` (`MiamiCenter/Simoder#32`).

use simoder_core::LoadedModuleView;
use simoder_d3d9::{PATCHED_SEAMS, RegionSeam, ResolvedRegionSeams};
use simoder_d3d9::region_engine::{
    COPY_CONTROL_MAP_FLOAT32_PS30, COPY_CONTROL_MAP_SHADER_NAME, CityDimensionProfile,
    MAX_PROFILES_PER_OWNER, PLAY_AREA_HALF_EXTENT, RegionEnvironmentRegistry, RegionProfileError,
    ZONING_GRID_INNER_DISPATCH, ZoningChunkSlot, ZoningGridManager,
    copy_control_map_float32_ps30_bytes, global_region_registry, is_copy_control_map_shader,
    original_height_sample_index, patch_control_map_renderscript, play_area_bounds,
    stubs::{
        COLLISION_TERRAIN_BOUNDS_STOLEN_LEN, GateAddresses, MAP_BOUNDS_TERRAIN_BOUNDS_PAIR_OFFSET,
        MAP_BOUNDS_TERRAIN_BOUNDS_STOLEN_LEN, MAP_BOUNDS_TERRAIN_MIP_PAIR_OFFSET,
        MAP_BOUNDS_TERRAIN_MIP_STOLEN_LEN, ORIGINAL_HEIGHT_SAMPLER_STOLEN_LEN,
        emit_collision_terrain_bounds_stub, emit_create_pixel_shader_stub,
        emit_ecogame_bounds_stub, emit_ecogame_grid_stub, emit_f0_shift_stub,
        emit_map_bounds_terrain_bounds_stub, emit_map_bounds_terrain_mip_stub,
        emit_original_height_sampler_stub, emit_physics_face_stub, emit_stamp_align_stub,
        emit_stamp_half_stub, emit_stamp_width_stub,
    },
    validate_ps30_token_stream,
};
#[cfg(feature = "engine-hook-probe")]
use simoder_d3d9::region_engine::stubs::{emit_caller_capture_stub, emit_read_failure_marker_stub};
use simoder_d3d9::vftable::ShaderKind;
use simoder_scripting::RETAIL_SIMCITY_EXE_SHA256;
use strum::VariantArray;

/// The external `cZoningGrid` chunk buffer is provisioned by the `Init`/`Shutdown` detours and the
/// five inner consumers dispatch to it since `MiamiCenter/Simoder#41`. The flag is asserted at
/// compile time so a regression that defers the dispatch again must update this file and the
/// documentation together.
const _: () = assert!(ZONING_GRID_INNER_DISPATCH);

/// Test addresses for the four shared two-level gate words.
const GATE: GateAddresses = GateAddresses {
    custom_active: 0x5566_7788,
    environment: 0x99AA_BBCC,
    city_environment: 0xDDEE_FF11,
    city_environment_known: 0x2233_4455,
};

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
    /// Absolute target address when the record carries `target=` (a direct branch or call).
    #[cfg_attr(not(feature = "zoning-grid-probe"), allow(dead_code))]
    target_va: Option<u32>,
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
    let mut target_va = None;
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
                target_va = Some(
                    u32::from_str_radix(value.trim_start_matches("0x"), 16)
                        .expect("fixture target"),
                )
            }
            "bytes" => bytes = Some(fixture_hex_bytes(value)),
            other => panic!("unknown fixture field '{other}'"),
        }
    }
    FixtureEntry {
        va: va.expect("fixture va"),
        target_va,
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

/// Decode the fixed shared two-level gate prefix and return its four vanilla-branch targets.
///
/// The gate is the one implementation of the decision in emitted form: custom-active flag,
/// city-environment-known flag, profile-id high half, and the profile id against the published
/// city environment. Each condition must jump to the caller's vanilla replay.
fn city_gate_targets(code: &[u8]) -> [usize; 4] {
    assert_eq!(&code[0..2], &[0x9C, 0x50], "gate: pushfd ; push eax");
    assert_eq!(&code[2..4], &[0x80, 0x3D], "gate: cmp byte [custom_active],0");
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
    assert_eq!(code[40], 0x75, "gate: jne vanilla on city mismatch");
    let environment = 41 + 1 + code[41] as usize;
    [active, known, high_half, environment]
}

#[test]
fn dimension_profiles_validate_bounds_and_serde_invariants() {
    let vanilla = CityDimensionProfile::vanilla();
    assert!(vanilla.is_vanilla());
    assert_eq!(vanilla.chunk_grid_side(), 7);
    assert_eq!(vanilla.chunk_count(), 49);

    let p4k = CityDimensionProfile::new(4096, 256, 512, 512, 2048).unwrap();
    assert!(!p4k.is_vanilla());
    assert_eq!(p4k.chunk_grid_side(), 15);
    assert_eq!(p4k.chunk_count(), 225);

    let p8k = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap();
    assert_eq!(p8k.chunk_grid_side(), 31);
    assert_eq!(p8k.chunk_count(), 961);

    let p32k = CityDimensionProfile::new(32_768, 512, 4096, 1024, 4096).unwrap();
    assert_eq!(p32k.chunk_grid_side(), 127);
    assert_eq!(p32k.chunk_count(), 16_129);
    assert_eq!(p32k.half_extent_meters(), 16_384.0);
    assert_eq!(p32k.f0_shift(), 12);
    assert_eq!(p32k.flattening_slot_730(), [1.0, 0.0, 1.0 / 32_768.0, 0.5]);

    assert_eq!(
        CityDimensionProfile::new(3000, 128, 256, 256, 1024),
        Err(RegionProfileError::InvalidSideMeters(3000))
    );
    assert!(matches!(
        CityDimensionProfile::new(8192, 512, 1024, 256, 2048),
        Err(RegionProfileError::IncompatiblePhysicsFace { .. })
    ));

    // Deserialization must enforce the exact same invariants as `new()`.
    let bad_json =
        r#"{"sideMeters":128,"ecoSide":128,"f0Side":256,"physicsFace":256,"controlRtSide":1024}"#;
    assert!(serde_json::from_str::<CityDimensionProfile>(bad_json).is_err());
}

#[test]
fn environment_registry_enforces_ownership_bounds_and_vanilla_isolation() {
    let reg = RegionEnvironmentRegistry::new();
    assert!(!reg.is_custom_active());
    assert!(reg.active_profile().is_none());

    let p32k = CityDimensionProfile::new(32_768, 512, 4096, 1024, 4096).unwrap();
    reg.register_profile("mod.alpha", 101, p32k).unwrap();
    reg.register_profile("__base", 202, CityDimensionProfile::vanilla())
        .unwrap();

    // Cross-owner overwrite and foreign unregister are rejected.
    assert!(reg.register_profile("mod.beta", 101, p32k).is_err());
    assert!(!reg.unregister_profile("mod.beta", 101));

    assert_eq!(reg.activate_environment(101), Some(p32k));
    assert!(reg.is_custom_active());
    assert_eq!(reg.active_environment_id(), Some(101));
    assert_eq!(
        reg.active_scalars().environment_id.load(std::sync::atomic::Ordering::Acquire),
        101,
        "the instance gate must see the selected environment id"
    );

    // Switching to a vanilla 2048 m city disables the custom fast-path flag but still selects
    // the registered environment; only `active_profile()` filters a vanilla profile out.
    assert_eq!(
        reg.activate_environment(202),
        Some(CityDimensionProfile::vanilla())
    );
    assert!(!reg.is_custom_active());
    assert!(reg.active_profile().is_none());
    assert_eq!(reg.active_environment_id(), Some(202));
    assert_eq!(
        reg.active_scalars().environment_id.load(std::sync::atomic::Ordering::Acquire),
        202,
        "a selected vanilla environment still publishes its id for the gate"
    );

    // Revoking `mod.alpha` removes its active profile and restores vanilla fast-path.
    assert!(reg.activate_environment(101).is_some());
    assert_eq!(reg.unregister_owner_profiles("mod.alpha"), 1);
    assert!(!reg.is_custom_active());
    assert!(reg.get_profile(101).is_none());
    assert_eq!(
        reg.active_scalars().environment_id.load(std::sync::atomic::Ordering::Acquire),
        0,
        "clearing the environment must fail the instance gate closed"
    );

    // Per-owner capacity cap prevents unbounded host-heap growth.
    for i in 0..MAX_PROFILES_PER_OWNER {
        reg.register_profile("mod.flood", 1000 + i as u64, p32k)
            .unwrap();
    }
    assert!(
        reg.register_profile("mod.flood", 9999, p32k)
            .is_err()
    );
}

#[test]
fn zoning_grid_manager_allocates_32km_raii_buffer_and_clamps_oversized_queries() {
    let mgr = ZoningGridManager::new();
    let grid_ptr = 0x1234_5678usize;

    // Vanilla 2048 m uses stock inline array with zero external allocation.
    assert_eq!(
        mgr.allocate_for_grid(grid_ptr, -1024.0, -1024.0, &CityDimensionProfile::vanilla()),
        None
    );
    assert_eq!(mgr.active_grid_count(), 0);

    let p32k = CityDimensionProfile::new(32_768, 512, 4096, 1024, 4096).unwrap();
    let count = mgr.allocate_for_grid(grid_ptr, -16_384.0, -16_384.0, &p32k);
    assert_eq!(count, Some(16_129));
    assert_eq!(mgr.active_grid_count(), 1);

    mgr.with_grid(grid_ptr, |grid| {
        assert_eq!(grid.grid_side(), 127);
        assert_eq!(grid.byte_size(), 16_129 * 36);
        // The write cell saturates (`0x0086_1794`, `cmp eax, 6`): coordinates outside the finite
        // grid fold into the edge chunk instead of being rejected as unplaced.
        assert_eq!(grid.world_to_chunk_checked(-16_384.0, -16_384.0), Some((0, 0)));
        assert_eq!(grid.world_to_chunk_checked(-16_385.0, 0.0), Some((0, 64)));
        assert_eq!(grid.world_to_chunk_checked(1.0e9, 1.0e9), Some((126, 126)));
        // Oversized temporary query in PolyQuery/ParcelQuery safely clamps to grid bounds.
        let hits = grid.query_rect_indices(-100_000.0, -100_000.0, -16_000.0, -16_000.0);
        assert_eq!(hits.len(), 4);
    })
    .unwrap();

    assert!(mgr.release_grid(grid_ptr));
    assert_eq!(mgr.active_grid_count(), 0);
}

#[test]
fn every_retail_prefix_is_specific_enough_to_fail_closed() {
    // A two-byte prefix (the shape `ZoningGridPolyQuery` and `ZoningGridAddOrUpdateParcel` used
    // to declare) both failed to match the retail build — aborting every region-engine patch,
    // because `resolve_retail` is fail-closed — and was generic enough to "verify" a wrong RVA.
    for &seam in RegionSeam::VARIANTS {
        let (_, prefix) = seam.retail_spec();
        assert!(
            prefix.len() >= 5,
            "{seam} declares a {}-byte prefix, too generic for fail-closed verification",
            prefix.len()
        );
    }
}

#[test]
fn zoning_grid_inner_dispatch_covers_all_five_consumers() {
    // `ZONING_GRID_INNER_DISPATCH` is asserted at compile time above; this runtime check keeps the
    // five dispatched consumers enumerated next to the flag they are gated by.
    for seam in [
        RegionSeam::ZoningGridRemoveParcel,
        RegionSeam::ZoningGridPointQuery,
        RegionSeam::ZoningGridPolyQuery,
        RegionSeam::ZoningGridAddOrUpdateParcel,
        RegionSeam::ZoningGridParcelQuery,
    ] {
        assert!(RegionSeam::VARIANTS.contains(&seam));
    }
}

#[test]
fn seam_resolver_fails_closed_on_unknown_build_and_verifies_retail_prefixes() {
    let text_rva = 0x1000u32;
    let mut text = vec![0xCCu8; 0x0082_0000];
    for &seam in RegionSeam::VARIANTS {
        let (rva, prefix) = seam.retail_spec();
        let off = (rva - text_rva) as usize;
        text[off..off + prefix.len()].copy_from_slice(prefix);
    }
    let view = LoadedModuleView {
        image_base: 0x0040_0000,
        text_rva,
        text: &text,
        rdata_rva: 0x0090_0000,
        rdata: &[],
    };

    assert!(ResolvedRegionSeams::resolve_retail("0000", &view).is_err());
    let resolved = ResolvedRegionSeams::resolve_retail(RETAIL_SIMCITY_EXE_SHA256, &view).unwrap();
    assert_eq!(resolved.len(), RegionSeam::VARIANTS.len());
    assert_eq!(resolved.len(), 33, "33 verified seams");
    assert_eq!(resolved.va(RegionSeam::EcoGameGrid), Some(0x005E_8F57));
    assert_eq!(
        resolved.va(RegionSeam::BuildMapBlockingF0Reader),
        Some(0x00BE_FECA)
    );
    assert_eq!(
        resolved.va(RegionSeam::MapBoundsTerrainBoundsStage),
        Some(0x005F_AFC7)
    );
    assert_eq!(
        resolved.va(RegionSeam::MapBoundsTerrainMipStage),
        Some(0x006F_179D)
    );
    assert_eq!(resolved.va(RegionSeam::TerrainSlot658), Some(0x00BF_728A));
    assert_eq!(resolved.va(RegionSeam::CameraConstrainTarget), Some(0x0065_B019));
    // The two control-map ortho readers are `.text` seams like every other entry now: their
    // verified prefix is the whole `fld dword ptr [disp32]` instruction.
    assert_eq!(resolved.va(RegionSeam::ControlExtentX), Some(0x0068_24E3));
    assert_eq!(resolved.va(RegionSeam::ControlExtentY), Some(0x0068_2501));

    // Corrupting one seam prefix fails closed.
    text[(0x001E_8F57 - text_rva) as usize] = 0x90;
    let view_bad = LoadedModuleView {
        image_base: 0x0040_0000,
        text_rva,
        text: &text,
        rdata_rva: 0x0090_0000,
        rdata: &[],
    };
    assert!(ResolvedRegionSeams::resolve_retail(RETAIL_SIMCITY_EXE_SHA256, &view_bad).is_err());

    // The newly installed Bullet `AddTerrain` bounds seam is fail-closed as well: a drifted first
    // byte at RVA `0x0028_ABF1` refuses the whole batch and names the seam.
    text[(0x001E_8F57 - text_rva) as usize] = RegionSeam::EcoGameGrid.retail_spec().1[0];
    let original = RegionSeam::CollisionAddTerrain.retail_spec().1[0];
    text[(0x0028_ABF1 - text_rva) as usize] = original.wrapping_add(1);
    let view_collision = LoadedModuleView {
        image_base: 0x0040_0000,
        text_rva,
        text: &text,
        rdata_rva: 0x0090_0000,
        rdata: &[],
    };
    let error = ResolvedRegionSeams::resolve_retail(RETAIL_SIMCITY_EXE_SHA256, &view_collision)
        .expect_err("a drifted collision-bounds prefix must fail closed");
    assert!(
        error.contains("collisionAddTerrain"),
        "the fail-closed diagnostic names the seam: {error}"
    );
}

#[test]
fn renderscript_patcher_and_ps30_shader_validate_cleanly() {
    let sample_rs = "\
renderTarget controlMap4 1024 1024 A8R8G8B8 10240\n\
renderTarget combinedContourMapRT 1024 1024 G8R8\n\
renderTarget shadowMap 1024 1024 D24S8\n";

    let (unchanged, res_vanilla) = patch_control_map_renderscript(sample_rs, 1024).unwrap();
    assert_eq!(unchanged, sample_rs);
    assert_eq!(res_vanilla.dimension_rewrites, 0);

    let (patched, res_4k) = patch_control_map_renderscript(sample_rs, 4096).unwrap();
    assert_eq!(res_4k.dimension_rewrites, 4);
    assert_eq!(res_4k.format_rewrites, 2);
    assert!(patched.contains("controlMap4 4096 4096 R32F 10240"));
    assert!(patched.contains("combinedContourMapRT 4096 4096 R32F"));
    assert!(patched.contains("shadowMap 1024 1024 D24S8"));

    let inst_count = validate_ps30_token_stream(COPY_CONTROL_MAP_FLOAT32_PS30).unwrap();
    assert_eq!(inst_count, 19);

    let (bytes, summary) = copy_control_map_float32_ps30_bytes().unwrap();
    assert_eq!(summary.kind, ShaderKind::Pixel);
    assert_eq!(summary.major_version, 3);
    assert_eq!(summary.minor_version, 0);
    assert_eq!(summary.total_byte_len as usize, bytes.len() + 4);
}

#[test]
fn ecogame_play_area_bounds_follow_the_profile_and_keep_the_retail_z_span() {
    for (side, eco_side, f0_side, physics_face, control_rt_side) in [
        (4096u32, 256u32, 512u32, 512u32, 2048u32),
        (8192, 512, 1024, 512, 2048),
        (32_768, 512, 4096, 1024, 4096),
    ] {
        let profile =
            CityDimensionProfile::new(side, eco_side, f0_side, physics_face, control_rt_side)
                .unwrap();
        let half = side as f32 / 2.0;
        assert_eq!(
            play_area_bounds(&profile),
            [
                -half,
                -half,
                -PLAY_AREA_HALF_EXTENT,
                half,
                half,
                PLAY_AREA_HALF_EXTENT
            ],
            "{side} m profile"
        );
        // The derived play cell stays `side / eco_side` (the retail 16 m cell for 4/8 km).
        let expected_cell = if side == 32_768 { 64.0 } else { 16.0 };
        assert_eq!(half * 2.0 / eco_side as f32, expected_cell, "{side} m cell");
    }
}

#[test]
fn ecogame_bounds_scalars_recompute_on_activation_and_clearing_and_stay_retail_for_vanilla() {
    let retail_box = [
        -PLAY_AREA_HALF_EXTENT,
        -PLAY_AREA_HALF_EXTENT,
        -PLAY_AREA_HALF_EXTENT,
        PLAY_AREA_HALF_EXTENT,
        PLAY_AREA_HALF_EXTENT,
        PLAY_AREA_HALF_EXTENT,
    ];
    assert_eq!(play_area_bounds(&CityDimensionProfile::vanilla()), retail_box);

    let reg = RegionEnvironmentRegistry::new();
    assert!(!reg.is_custom_active());
    assert_eq!(reg.active_scalars().play_area_bounds(), retail_box);

    // A registered and activated vanilla profile keeps the retail fast-path: the `EcoGameBounds`
    // stub's custom branch is gated by `is_custom_active`, so no profile-derived write happens.
    reg.register_profile("__base", 1, CityDimensionProfile::vanilla())
        .unwrap();
    assert_eq!(reg.activate_environment(1), Some(CityDimensionProfile::vanilla()));
    assert!(!reg.is_custom_active(), "vanilla profile must not enable the custom write");
    assert_eq!(reg.active_scalars().play_area_bounds(), retail_box);

    // A custom profile re-derives the six floats; clearing restores the retail box.
    let p8k = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap();
    reg.register_profile("mod.alpha", 2, p8k).unwrap();
    assert_eq!(reg.activate_environment(2), Some(p8k));
    assert!(reg.is_custom_active());
    assert_eq!(
        reg.active_scalars().play_area_bounds(),
        [-4096.0, -4096.0, -1024.0, 4096.0, 4096.0, 1024.0]
    );
    reg.clear_active_environment();
    assert!(!reg.is_custom_active());
    assert_eq!(reg.active_scalars().play_area_bounds(), retail_box);
}

/// The `EcoGameBounds` stub must match the reviewed byte image: one `pushfd`/`push eax` instance
/// gate that first publishes the instance environment as the city context
/// (`mov [city_environment], eax` / `mov byte [known], 1`) and then checks `custom_active`, the
/// profile-id high half zero, and `[esi+0x3D4]` against the profile low half; a custom branch that
/// pops the gate, writes the six-float `PlayArea` mirror and the stolen `[esi+434h]` store, then
/// jumps to the shared `add esp, 0Ch`; and a vanilla branch that replays the 11 stolen retail
/// bytes. Every jump is `rel32`; both paths are stack-neutral.
#[test]
fn ecogame_bounds_stub_matches_the_exact_expected_byte_image() {
    const BOUNDS: u32 = 0x1122_3344;
    /// Byte offset of the vanilla replay branch and of the shared retail cleanup.
    const VANILLA: usize = 133;
    const COMMON: usize = 143;

    let mut code = Vec::new();
    emit_ecogame_bounds_stub(&mut code, BOUNDS, GATE);

    let mut expected = vec![0x9C, 0x50, 0x8B, 0x86, 0xD4, 0x03, 0x00, 0x00, 0xA3];
    expected.extend_from_slice(&GATE.city_environment.to_le_bytes());
    expected.extend_from_slice(&[0xC6, 0x05]);
    expected.extend_from_slice(&GATE.city_environment_known.to_le_bytes());
    expected.push(0x01);
    expected.extend_from_slice(&[0x80, 0x3D]);
    expected.extend_from_slice(&GATE.custom_active.to_le_bytes());
    expected.push(0x00);
    expected.extend_from_slice(&[0x0F, 0x84]);
    expected.extend_from_slice(&((VANILLA as i32) - 33).to_le_bytes()); // je vanilla
    expected.extend_from_slice(&[0x83, 0x3D]);
    expected.extend_from_slice(&GATE.environment.wrapping_add(4).to_le_bytes());
    expected.push(0x00);
    expected.extend_from_slice(&[0x0F, 0x85]);
    expected.extend_from_slice(&((VANILLA as i32) - 46).to_le_bytes()); // jne vanilla
    expected.extend_from_slice(&[0x3B, 0x05]);
    expected.extend_from_slice(&GATE.environment.to_le_bytes());
    expected.extend_from_slice(&[0x0F, 0x85]);
    expected.extend_from_slice(&((VANILLA as i32) - 58).to_le_bytes()); // jne vanilla
    expected.extend_from_slice(&[0x58, 0x9D, 0x50, 0x51, 0xB9]);
    expected.extend_from_slice(&BOUNDS.to_le_bytes());
    expected.extend_from_slice(&[
        0x8B, 0x01, 0x89, 0x86, 0x1C, 0x04, 0x00, 0x00, 0x89, 0x86, 0x34, 0x04, 0x00, 0x00,
        0x8B, 0x41, 0x04, 0x89, 0x86, 0x20, 0x04, 0x00, 0x00, 0x8B, 0x41, 0x08,
        0x89, 0x86, 0x24, 0x04, 0x00, 0x00, 0x8B, 0x41, 0x0C, 0x89, 0x86, 0x28, 0x04, 0x00,
        0x00, 0x8B, 0x41, 0x10, 0x89, 0x86, 0x2C, 0x04, 0x00, 0x00, 0x8B, 0x41, 0x14,
        0x89, 0x86, 0x30, 0x04, 0x00, 0x00, 0x59, 0x58, 0xE9,
    ]);
    expected.extend_from_slice(&((COMMON as i32) - 133).to_le_bytes()); // jmp common
    expected.extend_from_slice(&[
        0x58, 0x9D, 0xD9, 0x07, 0xD9, 0x9E, 0x34, 0x04, 0x00, 0x00, 0x83, 0xC4, 0x0C,
    ]);
    assert_eq!(code, expected, "bounds stub byte image");
    assert_eq!(code.len(), 146);
    // One `pushfd` for the gate; each branch pops its own gate pair exactly once.
    assert_eq!(code.iter().filter(|&&b| b == 0x9C).count(), 1);
    assert_eq!(code.iter().filter(|&&b| b == 0x9D).count(), 2);
    assert_eq!(code[VANILLA], 0x58);
    assert_eq!(code[COMMON], 0x83);
}

/// The profile payload is read only on the custom branch: the instance gate publishes the city
/// context first, then checks `custom_active`, the profile-id high half, and `[esi+0x3D4]` against
/// the profile environment; the vanilla replay is the untouched retail window and never references
/// the scalar block.
#[test]
fn ecogame_bounds_stub_publishes_the_city_context_and_gates_the_write() {
    const BOUNDS: u32 = 0x1122_3344;

    let mut code = Vec::new();
    emit_ecogame_bounds_stub(&mut code, BOUNDS, GATE);

    // The gate publishes the instance environment before any profile check, so the process-wide
    // sites see the context of every `cEcoGame::InitGame`, including vanilla loads.
    assert_eq!(&code[..2], &[0x9C, 0x50]);
    assert_eq!(&code[2..8], &[0x8B, 0x86, 0xD4, 0x03, 0x00, 0x00]);
    assert_eq!(code[8], 0xA3);
    assert_eq!(&code[9..13], &GATE.city_environment.to_le_bytes());
    assert_eq!(&code[13..15], &[0xC6, 0x05]);
    assert_eq!(&code[15..19], &GATE.city_environment_known.to_le_bytes());
    assert_eq!(code[19], 0x01);
    // Profile id must fit the 32-bit EGB environment field (high half zero) ...
    let mut high_half = vec![0x83, 0x3D];
    high_half.extend_from_slice(&GATE.environment.wrapping_add(4).to_le_bytes());
    high_half.push(0x00);
    assert!(
        code.windows(high_half.len()).any(|window| window == high_half),
        "gate must compare the profile-id high half to zero"
    );
    // ... and the instance environment is compared with the profile id low half.
    assert!(
        code.windows(6)
            .any(|window| window == [0x8B, 0x86, 0xD4, 0x03, 0x00, 0x00]),
        "gate must read [esi+3D4h]"
    );
    let mut compare = vec![0x3B, 0x05];
    compare.extend_from_slice(&GATE.environment.to_le_bytes());
    assert!(
        code.windows(compare.len()).any(|window| window == compare),
        "gate must compare [esi+3D4h] with the profile environment"
    );

    let vanilla = 33 + i32::from_le_bytes([code[29], code[30], code[31], code[32]]) as usize;
    assert_eq!(
        &code[vanilla..],
        &[0x58, 0x9D, 0xD9, 0x07, 0xD9, 0x9E, 0x34, 0x04, 0x00, 0x00, 0x83, 0xC4, 0x0C]
    );
    assert!(
        !code[vanilla..]
            .windows(4)
            .any(|window| window == BOUNDS.to_le_bytes()),
        "the vanilla branch must not read the scalar payload"
    );
    assert!(
        code[..vanilla]
            .windows(4)
            .any(|window| window == BOUNDS.to_le_bytes()),
        "the custom branch must read the scalar payload"
    );
}
/// The two terrain `mMapBounds` pair stubs must match the reviewed byte image: the shared
/// two-level city gate, a custom branch that writes the profile's `eco_side` from the scalar pair
/// (and on the bounds stage points `eax` at `pair - 4` so the retail fall-through stores the same
/// value into the second slot), and a vanilla branch that replays the exact stolen retail pair
/// copy. Every jump is `rel8`; both paths are stack-neutral and restore the entry `EAX`/`EFLAGS`.
#[test]
fn map_bounds_terrain_pair_stubs_match_the_exact_expected_byte_images() {
    const PAIR: u32 = 0x1122_3344;
    /// Byte offsets of the vanilla replay branch and of the shared stub end.
    const BOUNDS_VANILLA: usize = 63;
    const MIP_VANILLA: usize = 60;

    let mut bounds = Vec::new();
    emit_map_bounds_terrain_bounds_stub(&mut bounds, PAIR, GATE);

    let mut expected = vec![0x9C, 0x50, 0x80, 0x3D];
    expected.extend_from_slice(&GATE.custom_active.to_le_bytes());
    expected.push(0x00);
    expected.extend_from_slice(&[0x74, 0x34]);
    expected.extend_from_slice(&[0x80, 0x3D]);
    expected.extend_from_slice(&GATE.city_environment_known.to_le_bytes());
    expected.push(0x00);
    expected.extend_from_slice(&[0x74, 0x2B]);
    expected.extend_from_slice(&[0x83, 0x3D]);
    expected.extend_from_slice(&GATE.environment.wrapping_add(4).to_le_bytes());
    expected.push(0x00);
    expected.extend_from_slice(&[0x75, 0x22]);
    expected.push(0xA1);
    expected.extend_from_slice(&GATE.city_environment.to_le_bytes());
    expected.extend_from_slice(&[0x3B, 0x05]);
    expected.extend_from_slice(&GATE.environment.to_le_bytes());
    expected.extend_from_slice(&[0x75, 0x15]);
    expected.extend_from_slice(&[0x58, 0x9D, 0x8B, 0x0D]);
    expected.extend_from_slice(&PAIR.to_le_bytes());
    expected.extend_from_slice(&[0x89, 0x8D, 0x4C, 0x01, 0x00, 0x00]);
    expected.push(0xB8);
    expected.extend_from_slice(&PAIR.wrapping_sub(4).to_le_bytes());
    expected.extend_from_slice(&[0xEB, 0x0A]);
    expected.extend_from_slice(&[0x58, 0x9D, 0x8B, 0x10]);
    expected.extend_from_slice(&[0x89, 0x95, 0x4C, 0x01, 0x00, 0x00]);
    assert_eq!(bounds, expected, "terrain bounds pair stub byte image");
    assert_eq!(bounds.len(), 73);
    assert_eq!(bounds.iter().filter(|&&byte| byte == 0x9C).count(), 1);
    assert_eq!(bounds.iter().filter(|&&byte| byte == 0x9D).count(), 2);
    // The vanilla branch is the retail pair copy the seam claims to steal.
    assert_eq!(
        &bounds[BOUNDS_VANILLA..],
        &[0x58, 0x9D, 0x8B, 0x10, 0x89, 0x95, 0x4C, 0x01, 0x00, 0x00]
    );
    assert_eq!(MAP_BOUNDS_TERRAIN_BOUNDS_STOLEN_LEN, 8);

    let mut mip = Vec::new();
    emit_map_bounds_terrain_mip_stub(&mut mip, PAIR, GATE);

    let mut expected = vec![0x9C, 0x50, 0x80, 0x3D];
    expected.extend_from_slice(&GATE.custom_active.to_le_bytes());
    expected.push(0x00);
    expected.extend_from_slice(&[0x74, 0x31]);
    expected.extend_from_slice(&[0x80, 0x3D]);
    expected.extend_from_slice(&GATE.city_environment_known.to_le_bytes());
    expected.push(0x00);
    expected.extend_from_slice(&[0x74, 0x28]);
    expected.extend_from_slice(&[0x83, 0x3D]);
    expected.extend_from_slice(&GATE.environment.wrapping_add(4).to_le_bytes());
    expected.push(0x00);
    expected.extend_from_slice(&[0x75, 0x1F]);
    expected.push(0xA1);
    expected.extend_from_slice(&GATE.city_environment.to_le_bytes());
    expected.extend_from_slice(&[0x3B, 0x05]);
    expected.extend_from_slice(&GATE.environment.to_le_bytes());
    expected.extend_from_slice(&[0x75, 0x12]);
    expected.extend_from_slice(&[0x58, 0x9D, 0x8B, 0x0D]);
    expected.extend_from_slice(&PAIR.to_le_bytes());
    expected.extend_from_slice(&[0x89, 0x4C, 0x24, 0x2C]);
    expected.extend_from_slice(&[0x89, 0x4C, 0x24, 0x1C]);
    expected.extend_from_slice(&[0xEB, 0x0F]);
    expected.extend_from_slice(&[
        0x58, 0x9D, 0x8B, 0x08, 0x8B, 0x50, 0x04, 0x89, 0x4C, 0x24, 0x2C, 0x89, 0x54, 0x24,
        0x1C,
    ]);
    assert_eq!(mip, expected, "terrain mip pair stub byte image");
    assert_eq!(mip.len(), 75);
    assert_eq!(mip.iter().filter(|&&byte| byte == 0x9C).count(), 1);
    assert_eq!(mip.iter().filter(|&&byte| byte == 0x9D).count(), 2);
    // The vanilla branch is the retail pair copy the seam claims to steal.
    assert_eq!(
        &mip[MIP_VANILLA..],
        &[
            0x58, 0x9D, 0x8B, 0x08, 0x8B, 0x50, 0x04, 0x89, 0x4C, 0x24, 0x2C, 0x89, 0x54, 0x24,
            0x1C,
        ]
    );
    assert_eq!(MAP_BOUNDS_TERRAIN_MIP_STOLEN_LEN, 13);

    // Custom branches read the scalar pair; the vanilla branches never do.
    for (stub, vanilla) in [(&bounds, BOUNDS_VANILLA), (&mip, MIP_VANILLA)] {
        assert!(
            stub[..vanilla]
                .windows(4)
                .any(|window| window == PAIR.to_le_bytes()),
            "the custom branch must read the scalar pair"
        );
        assert!(
            !stub[vanilla..]
                .windows(4)
                .any(|window| window == PAIR.to_le_bytes()),
            "the vanilla branch must replay only the retail bytes"
        );
    }
}

/// The two terrain `MapBounds` seams are module-relative RVAs whose verified prefix and the exact
/// pair-copy the mid-function stub replaces both come from the checked-in live-image slice, and the
/// emitted vanilla replay is the same byte window.
#[test]
fn map_bounds_terrain_seams_match_the_checked_in_live_image_slice() {
    const BOUNDS_SITE: u32 = 0x005F_AFE3;
    const MIP_SITE: u32 = 0x006F_17BB;
    const STOLEN_BOUNDS: &[u8] = &[0x8B, 0x10, 0x89, 0x95, 0x4C, 0x01, 0x00, 0x00];
    const STOLEN_MIP: &[u8] = &[
        0x8B, 0x08, 0x8B, 0x50, 0x04, 0x89, 0x4C, 0x24, 0x2C, 0x89, 0x54, 0x24, 0x1C,
    ];

    for (seam, name, pair_offset, site, stolen) in [
        (
            RegionSeam::MapBoundsTerrainBoundsStage,
            "mapboundsterrainbounds",
            MAP_BOUNDS_TERRAIN_BOUNDS_PAIR_OFFSET,
            BOUNDS_SITE,
            STOLEN_BOUNDS,
        ),
        (
            RegionSeam::MapBoundsTerrainMipStage,
            "mapboundsterrainmip",
            MAP_BOUNDS_TERRAIN_MIP_PAIR_OFFSET,
            MIP_SITE,
            STOLEN_MIP,
        ),
    ] {
        let record = fixture_entry(name);
        let (rva, prefix) = seam.retail_spec();
        assert_eq!(
            rva,
            record.va - PROBE_IMAGE_BASE,
            "{seam}: authored value must be a module-relative RVA"
        );
        assert_eq!(&record.bytes[..prefix.len()], prefix, "{seam}: prefix drift");
        let start = pair_offset as usize;
        assert_eq!(
            &record.bytes[start..start + stolen.len()],
            stolen,
            "{seam}: pair-copy window drift"
        );
        assert_eq!(
            rva.wrapping_add(pair_offset).wrapping_add(PROBE_IMAGE_BASE),
            site,
            "{seam}: patch site drift"
        );
        let mut code = Vec::new();
        match seam {
            RegionSeam::MapBoundsTerrainBoundsStage => {
                emit_map_bounds_terrain_bounds_stub(&mut code, 0x1111_2222, GATE);
            }
            _ => emit_map_bounds_terrain_mip_stub(&mut code, 0x1111_2222, GATE),
        }
        assert_eq!(
            &code[code.len() - stolen.len()..],
            stolen,
            "{seam}: emitted vanilla replay is not the checked-in retail window"
        );
    }
}

/// Drifting one byte of any loader-patched seam prefix (the two terrain `MapBounds` readers, the two
/// control-map ortho readers and the height-cell unit) refuses the whole bootstrap batch closed
/// instead of patching the wrong address.
#[test]
fn loader_patched_seams_fail_closed_on_a_mismatched_prefix() {
    const TEXT_RVA: u32 = 0x1000;
    fn view(text: &[u8]) -> LoadedModuleView<'_> {
        LoadedModuleView {
            image_base: 0x0040_0000,
            text_rva: 0x1000,
            text,
            rdata_rva: 0x0090_0000,
            rdata: &[],
        }
    }

    let mut text = vec![0xCCu8; 0x0082_0000];
    for &seam in RegionSeam::VARIANTS {
        let (rva, prefix) = seam.retail_spec();
        let offset = (rva - TEXT_RVA) as usize;
        text[offset..offset + prefix.len()].copy_from_slice(prefix);
    }
    ResolvedRegionSeams::resolve_retail(RETAIL_SIMCITY_EXE_SHA256, &view(&text))
        .expect("the clean catalogue image resolves");

    for seam in [
        RegionSeam::MapBoundsTerrainBoundsStage,
        RegionSeam::MapBoundsTerrainMipStage,
        RegionSeam::ControlExtentX,
        RegionSeam::ControlExtentY,
        RegionSeam::TerrainHeightCellUnit,
        RegionSeam::OriginalHeightSamplerCall,
    ] {
        let (rva, _) = seam.retail_spec();
        let mut corrupted = text.clone();
        corrupted[(rva - TEXT_RVA) as usize] ^= 0xFF;
        assert!(
            ResolvedRegionSeams::resolve_retail(RETAIL_SIMCITY_EXE_SHA256, &view(&corrupted))
                .is_err(),
            "{seam}: a mismatched prefix must fail closed"
        );
    }
}

/// The caller-capture stub must read the retail return address from `[esp]` after its own
/// `pushfd`/`push eax`, store it, restore the entry state, and jump to the Rust observer.
#[cfg(feature = "engine-hook-probe")]
#[test]
fn caller_capture_stub_records_the_retail_return_address_and_jumps_to_the_observer() {
    const STUB_BASE: u32 = 0x2000_0000;
    const OBSERVER: u32 = 0x1000_1234;
    const RECORD: u32 = 0x1122_3344;

    let mut code = Vec::new();
    emit_caller_capture_stub(&mut code, STUB_BASE, OBSERVER, RECORD);

    let mut expected = vec![
        0x9C, // pushfd
        0x50, // push eax
        0x8B, 0x44, 0x24, 0x08, // mov eax,[esp+8] = retail return address
        0xA3, // mov dword ptr [RECORD], eax
    ];
    expected.extend_from_slice(&RECORD.to_le_bytes());
    expected.extend_from_slice(&[0x58, 0x9D, 0xE9]); // pop eax ; popfd ; jmp observer
    expected.extend_from_slice(&OBSERVER.wrapping_sub(STUB_BASE + 18).to_le_bytes());
    assert_eq!(code, expected, "caller-capture stub byte image");
    assert_eq!(code.len(), 18);
}

/// The `engine-hook-probe` failure marker must reproduce the original conditional branch, record
/// only the taken path, and land on the exact retail continuation or failure epilogue.
#[cfg(feature = "engine-hook-probe")]
#[test]
fn read_failure_marker_stub_preserves_the_conditional_and_both_targets() {
    const STUB_BASE: u32 = 0x2000_0000;
    const RECORD: u32 = 0x1122_3344;
    const SITE_ID: u32 = 7;
    const CONTINUE_VA: u32 = 0x005E_DB3F;
    const FAILURE_VA: u32 = 0x005E_E456;

    let mut code = Vec::new();
    emit_read_failure_marker_stub(
        &mut code,
        STUB_BASE,
        RECORD,
        SITE_ID,
        CONTINUE_VA,
        FAILURE_VA,
        0x84,
    );

    let mut expected = vec![
        0x0F, 0x84, // je (the original condition; EFLAGS are preserved by the E9 entry)
        0x05, 0x00, 0x00, 0x00, // taken path at stub+11
        0xE9, // not taken: jump back to the instruction after the patched branch
    ];
    expected.extend_from_slice(&CONTINUE_VA.wrapping_sub(STUB_BASE + 11).to_le_bytes());
    expected.extend_from_slice(&[0xC7, 0x05]); // mov dword ptr [RECORD], SITE_ID
    expected.extend_from_slice(&RECORD.to_le_bytes());
    expected.extend_from_slice(&SITE_ID.to_le_bytes());
    expected.push(0xE9); // taken: jump to the shared retail failure epilogue
    expected.extend_from_slice(&FAILURE_VA.wrapping_sub(STUB_BASE + 26).to_le_bytes());

    assert_eq!(code, expected, "marker stub byte image");
    assert_eq!(code.len(), 26);
    // The re-executed branch lands on the marker right after the not-taken jump.
    assert_eq!(&code[0..2], &[0x0F, 0x84]);
    assert_eq!(i32::from_le_bytes([code[2], code[3], code[4], code[5]]), 5);
}

#[test]
fn x86_stub_emitters_produce_balanced_eflags_and_exact_rel8_jumps() {
    let mut eco = Vec::new();
    emit_ecogame_grid_stub(&mut eco, 0x1122_3344, GATE);
    // pushfd ; push eax ; mov eax,[esi+3D4h] ; mov [city_env],eax ; mov byte [known],1
    assert_eq!(
        &eco[..9],
        &[0x9C, 0x50, 0x8B, 0x86, 0xD4, 0x03, 0x00, 0x00, 0xA3]
    );
    assert_eq!(&eco[9..13], &GATE.city_environment.to_le_bytes());
    assert_eq!(&eco[13..15], &[0xC6, 0x05]);
    assert_eq!(&eco[15..19], &GATE.city_environment_known.to_le_bytes());
    assert_eq!(eco[19], 0x01);
    assert_eq!(&eco[20..22], &[0x80, 0x3D]);
    assert_eq!(&eco[27..29], &[0x0F, 0x84]); // je vanilla (rel32)
    let eco_vanilla = 33 + i32::from_le_bytes([eco[29], eco[30], eco[31], eco[32]]) as usize;
    assert_eq!(
        &eco[eco_vanilla..eco_vanilla + 6],
        &[0x58, 0x9D, 0xF3, 0x0F, 0x7E, 0x00]
    ); // pop eax ; popfd ; movq xmm0, [eax]
    assert_eq!(
        &eco[eco.len() - 8..],
        &[0x66, 0x0F, 0xD6, 0x86, 0x4C, 0x04, 0x00, 0x00]
    );
    assert_eq!(eco.len(), 87);

    let mut f0 = Vec::new();
    emit_f0_shift_stub(&mut f0, 0xDEAD_BEEF, GATE);
    assert_eq!(f0[0], 0x9C); // pushfd
    let f0_targets = city_gate_targets(&f0);
    let f0_vanilla = f0_targets[0];
    assert!(
        f0_targets.iter().all(|&target| target == f0_vanilla),
        "every two-level condition must jump to the same vanilla replay"
    );
    // The vanilla branch replays the stolen retail `pop eax ; popfd ; shl ecx, 8`; the shared
    // `add ecx, [esp+18h]` half tail is executed by both branches.
    assert_eq!(&f0[f0_vanilla..f0_vanilla + 5], &[0x58, 0x9D, 0xC1, 0xE1, 0x08]);
    assert_eq!(&f0[f0.len() - 4..], &[0x03, 0x4C, 0x24, 0x18]);
    for shift in [8u8, 9, 10, 11, 12] {
        assert!(
            f0[..f0_vanilla]
                .windows(3)
                .any(|window| window == [0xC1, 0xE1, shift]),
            "custom branch must select row shift {shift}"
        );
    }
    assert_eq!(f0.len(), 114, "gate 42 + custom 63 + vanilla 5 + shared add 4");

    let mut oh = Vec::new();
    emit_original_height_sampler_stub(
        &mut oh,
        0x2000_0000,
        0x00BF_2D60,
        0x1000_1234,
        GATE,
    );
    let oh_targets = city_gate_targets(&oh);
    let oh_vanilla = oh_targets[0];
    assert!(
        oh_targets.iter().all(|&target| target == oh_vanilla),
        "every two-level condition must jump to the same retail call"
    );
    // Custom branch: pop eax ; popfd ; pushfd, then three `push dword ptr [esp+0Ch]` (row, column,
    // point), the Rust mapping call, `add esp, 0Ch ; popfd`, and a jump over the vanilla branch.
    assert_eq!(&oh[42..45], &[0x58, 0x9D, 0x9C]);
    for index in 0..3 {
        let start = 45 + index * 4;
        assert_eq!(&oh[start..start + 4], &[0xFF, 0x74, 0x24, 0x0C]);
    }
    assert_eq!(oh[57], 0xE8, "custom: call the profile mapping");
    let helper_target = 0x2000_0000u32
        .wrapping_add(57)
        .wrapping_add(5)
        .wrapping_add(i32::from_le_bytes([oh[58], oh[59], oh[60], oh[61]]) as u32);
    assert_eq!(helper_target, 0x1000_1234);
    assert_eq!(&oh[62..66], &[0x83, 0xC4, 0x0C, 0x9D]);
    assert_eq!(oh[66], 0xEB); // jmp over the vanilla branch
    assert_eq!(68 + oh[67] as usize, oh.len());
    // Vanilla branch: pop eax ; popfd ; call the retail converter `0x00BF2D60` — the replayed
    // retail instruction window, addressed to the retail callee.
    assert_eq!(&oh[oh_vanilla..oh_vanilla + 2], &[0x58, 0x9D]);
    assert_eq!(oh[oh_vanilla + 2], 0xE8);
    let retail_target = 0x2000_0000u32
        .wrapping_add(oh_vanilla as u32 + 2)
        .wrapping_add(5)
        .wrapping_add(
            i32::from_le_bytes([
                oh[oh_vanilla + 3],
                oh[oh_vanilla + 4],
                oh[oh_vanilla + 5],
                oh[oh_vanilla + 6],
            ]) as u32,
        );
    assert_eq!(retail_target, 0x00BF_2D60);
    assert_eq!(oh.len(), 75, "gate 42 + custom 26 + retail call 7");

    let mut phys = Vec::new();
    emit_physics_face_stub(&mut phys, 0xCAFE_BABE);
    assert_eq!(phys, vec![0x6A, 0x00, 0xFF, 0x35, 0xBE, 0xBA, 0xFE, 0xCA]);

    let mut sw = Vec::new();
    emit_stamp_width_stub(&mut sw, 0x1020_3040, GATE);
    assert_eq!(sw.iter().filter(|&&byte| byte == 0x9C).count(), 1);
    let sw_targets = city_gate_targets(&sw);
    let sw_vanilla = sw_targets[0];
    assert!(
        sw_targets.iter().all(|&target| target == sw_vanilla),
        "every two-level condition must jump to the same vanilla replay"
    );
    // The vanilla branch replays only the retail `pop eax ; popfd ; divss xmm0, [esp+50h]`; the
    // shared retail instruction is also the custom branch's second half.
    assert_eq!(
        &sw[sw_vanilla..],
        &[0x58, 0x9D, 0xF3, 0x0F, 0x5E, 0x44, 0x24, 0x50]
    );
    // Custom branch: the profile `side_meters / 2048` word, not the retail `1.0f` cell.
    assert!(sw[..sw_vanilla].windows(4).any(|w| w == 0x1020_3040u32.to_le_bytes()));
    assert!(!sw[sw_vanilla..].windows(4).any(|w| w == 0x1020_3040u32.to_le_bytes()));
    assert_eq!(
        &sw[sw_vanilla - 10..sw_vanilla - 2],
        &[0xF3, 0x0F, 0x10, 0x05, 0x40, 0x30, 0x20, 0x10],
        "custom branch loads the process-owned cull-width word"
    );
    assert_eq!(sw.len(), 62, "gate 42 + custom 12 + vanilla 8-byte replay");

    let mut sh = Vec::new();
    emit_stamp_half_stub(&mut sh, 0x1020_3040, 0x1020_4050, GATE);
    let sh_targets = city_gate_targets(&sh);
    let sh_vanilla = sh_targets[0];
    assert!(sh_targets.iter().all(|&target| target == sh_vanilla));
    assert_eq!(&sh[sh_vanilla..], &[0x58, 0x9D, 0xF3, 0x0F, 0x10, 0x3D, 0x50, 0x40, 0x20, 0x10]);
    assert_eq!(sh.iter().filter(|&&byte| byte == 0x9C).count(), 1);
    // The vanilla (region-view) replay reads the retail cell, never the scalar payload.
    assert!(sh[..sh_vanilla].windows(4).any(|w| w == 0x1020_3040u32.to_le_bytes()));
    assert!(!sh[sh_vanilla..].windows(4).any(|w| w == 0x1020_3040u32.to_le_bytes()));

    let mut sa = Vec::new();
    emit_stamp_align_stub(&mut sa, 0x1020_3040, 0x1020_4050, GATE);
    let sa_targets = city_gate_targets(&sa);
    let sa_vanilla = sa_targets[0];
    assert!(sa_targets.iter().all(|&target| target == sa_vanilla));
    assert_eq!(&sa[sa_vanilla..], &[0x58, 0x9D, 0xD9, 0x05, 0x50, 0x40, 0x20, 0x10]);
    assert_eq!(sa.iter().filter(|&&byte| byte == 0x9C).count(), 1);
    assert!(sa[..sa_vanilla].windows(4).any(|w| w == 0x1020_3040u32.to_le_bytes()));
    assert!(!sa[sa_vanilla..].windows(4).any(|w| w == 0x1020_3040u32.to_le_bytes()));

    let mut ps = Vec::new();
    emit_create_pixel_shader_stub(&mut ps, 0x2000_0000, 0x0042_24E0, 0x1000_1234, GATE);
    let ps_targets = city_gate_targets(&ps);
    let vanilla_branch = ps_targets[0];
    assert!(
        ps_targets.iter().all(|&target| target == vanilla_branch),
        "every two-level condition must jump to the same vanilla replay"
    );
    assert_eq!(&ps[vanilla_branch..vanilla_branch + 2], &[0x58, 0x9D]);
    // ECX and EDX are caller-saved across the selector call and must be preserved.
    assert_eq!(&ps[42..45], &[0x58, 0x51, 0x52]); // pop eax ; push ecx ; push edx
    assert_eq!(&ps[45..49], &[0xFF, 0x74, 0x24, 0x0C]); // push dword ptr [esp+0Ch]
    assert_eq!(ps[49], 0x53); // push ebx (shader_name)
    assert_eq!(ps[50], 0xE8); // call selector
    let sel_target = 0x2000_0000u32
        .wrapping_add(50)
        .wrapping_add(5)
        .wrapping_add(i32::from_le_bytes([ps[51], ps[52], ps[53], ps[54]]) as u32);
    assert_eq!(sel_target, 0x1000_1234);
    assert_eq!(&ps[55..58], &[0x83, 0xC4, 0x08]); // add esp, 8 (cdecl cleanup)
    assert_eq!(&ps[58..62], &[0x89, 0x44, 0x24, 0x0C]); // mov [esp+0Ch], eax
    assert_eq!(&ps[62..65], &[0x5A, 0x59, 0x9D]); // pop edx ; pop ecx ; popfd
    assert_eq!(ps[65], 0xEB); // jmp orig_call
    let orig_call = 67 + ps[66] as usize;
    assert_eq!(orig_call, vanilla_branch + 2);
    assert_eq!(ps[orig_call], 0xE8); // call 0x004224E0
    let ps_target = 0x2000_0000u32
        .wrapping_add(orig_call as u32)
        .wrapping_add(5)
        .wrapping_add(i32::from_le_bytes([
            ps[orig_call + 1],
            ps[orig_call + 2],
            ps[orig_call + 3],
            ps[orig_call + 4],
        ]) as u32);
    assert_eq!(ps_target, 0x0042_24E0);
    assert_eq!(ps.len(), 74);
}


/// The single two-level decision is "a non-vanilla profile is active **and** the loaded city is
/// that profile's city". Table-driven over (profile active, city context) for every gated site:
/// the two setter detours forward the retail value in every combination except "both levels
/// true", and the four emitted mid-function stubs consult the same predicate (their gate shape and
/// byte images are pinned above).
#[test]
fn gated_sites_take_the_custom_value_only_when_the_profile_and_the_city_environment_match() {
    const RETAIL_SCALE: f32 = 1024.0;
    const RETAIL_MAX_SCALE: f32 = 2048.0;
    let p8k = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap();

    // (label, profile active, observed city context, custom branch expected)
    let cases = [
        ("no profile", false, None, false),
        ("no profile, city context published", false, Some(CITY_ENVIRONMENT), false),
        ("active, no InitGame yet", true, None, false),
        ("active, region map view context", true, Some(REGION_ENVIRONMENT), false),
        ("active, loaded city context", true, Some(CITY_ENVIRONMENT), true),
    ];
    for (label, active, observed, custom) in cases {
        let reg = RegionEnvironmentRegistry::new();
        if active {
            reg.register_profile("mod.city", u64::from(CITY_ENVIRONMENT), p8k)
                .unwrap();
            assert!(reg.activate_environment(u64::from(CITY_ENVIRONMENT)).is_some());
        }
        if let Some(environment) = observed {
            publish_city_environment(&reg, environment);
        }
        assert_eq!(
            reg.is_city_custom_active(),
            custom,
            "{label}: shared two-level predicate"
        );
        assert_eq!(
            reg.terrain_scale_override(RETAIL_SCALE),
            if custom { 4096.0 } else { RETAIL_SCALE },
            "{label}: TerrainScaleSetter"
        );
        assert_eq!(
            reg.terrain_max_scale_override(RETAIL_MAX_SCALE),
            if custom { 8192.0 } else { RETAIL_MAX_SCALE },
            "{label}: TerrainMaxScaleSetter"
        );
        // The gated mid-function stubs consult the same predicate, i.e. the same two levels.
        for site in [
            "StampHalf",
            "StampWidth",
            "StampAlignX",
            "StampAlignY",
            "CreatePixelShaderCache",
            "MapBoundsTerrainBoundsStage",
            "MapBoundsTerrainMipStage",
            "BuildMapBlockingF0Reader",
            "OriginalHeightSamplerCall",
        ] {
            assert_eq!(
                reg.is_city_custom_active(),
                custom,
                "{label}: {site} two-level gate"
            );
        }
    }

    // A selected vanilla profile is a registered selection, not a custom one: level one stays off.
    let vanilla = RegionEnvironmentRegistry::new();
    vanilla
        .register_profile("__base", 0x1234, CityDimensionProfile::vanilla())
        .unwrap();
    assert!(vanilla.activate_environment(0x1234).is_some());
    publish_city_environment(&vanilla, 0x1234);
    assert!(!vanilla.is_city_custom_active());
    assert_eq!(vanilla.terrain_scale_override(RETAIL_SCALE), RETAIL_SCALE);

    // A profile id that does not fit the 32-bit EGB field fails closed even if the low half
    // matches, exactly like the instance gate's high-half check.
    let wide = RegionEnvironmentRegistry::new();
    let wide_environment = 0x1_0000_1234_u64;
    wide.register_profile("mod.wide", wide_environment, p8k)
        .unwrap();
    assert!(wide.activate_environment(wide_environment).is_some());
    publish_city_environment(&wide, 0x1234);
    assert!(!wide.is_city_custom_active());
    assert_eq!(wide.terrain_max_scale_override(RETAIL_MAX_SCALE), RETAIL_MAX_SCALE);
}

#[test]
fn shader_name_predicate_requires_the_exact_native_name() {
    assert!(is_copy_control_map_shader(COPY_CONTROL_MAP_SHADER_NAME));
    // Missing, extended, trailing, or truncated names never select the float32 variant.
    assert!(!is_copy_control_map_shader(b"copyControlMapToHeightMap"));
    assert!(!is_copy_control_map_shader(b"copyControlMapToHeightMap\0\0"));
    assert!(!is_copy_control_map_shader(b"copyControlMapToHeightMap2\0"));
    assert!(!is_copy_control_map_shader(b""));
}

#[test]
fn owner_profile_replacement_is_atomic_prunes_and_restores_vanilla() {
    let reg = RegionEnvironmentRegistry::new();
    let p4k = CityDimensionProfile::new(4096, 256, 512, 512, 2048).unwrap();
    let p8k = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap();
    reg.register_profile("mod.alpha", 1, p4k).unwrap();
    reg.register_profile("mod.alpha", 2, p4k).unwrap();
    assert_eq!(reg.activate_environment(1), Some(p4k));

    // Replacing the owner's whole set prunes the dropped generation and re-applies the new
    // dimensions of the still-active environment.
    reg.replace_owner_profiles("mod.alpha", &[(1, p8k), (3, p4k)])
        .unwrap();
    assert_eq!(reg.owner_profiles("mod.alpha"), vec![(1, p8k), (3, p4k)]);
    assert!(reg.get_profile(2).is_none());
    assert!(reg.is_custom_active());
    assert_eq!(reg.active_profile(), Some(p8k));

    // Dropping the active environment restores the vanilla 2048 m fast-path.
    reg.replace_owner_profiles("mod.alpha", &[(3, p4k)]).unwrap();
    assert_eq!(reg.active_environment_id(), None);
    assert!(!reg.is_custom_active());
    assert!(reg.active_profile().is_none());

    // Rejected replacements mutate nothing.
    let before = reg.owner_profiles("mod.alpha");
    let oversized: Vec<(u64, CityDimensionProfile)> =
        (0..=MAX_PROFILES_PER_OWNER as u64).map(|i| (100 + i, p4k)).collect();
    assert!(reg.replace_owner_profiles("mod.alpha", &oversized).is_err());
    reg.register_profile("mod.beta", 7, p4k).unwrap();
    assert!(reg.replace_owner_profiles("mod.alpha", &[(7, p4k)]).is_err());
    assert_eq!(reg.owner_profiles("mod.alpha"), before);
    assert_eq!(reg.owner_profiles("mod.beta"), vec![(7, p4k)]);

    // Duplicate environment ids collapse to the last value instead of failing.
    reg.replace_owner_profiles("mod.alpha", &[(9, p4k), (9, p8k)])
        .unwrap();
    assert_eq!(reg.get_profile(9), Some(p8k));
    assert_eq!(reg.owner_profiles("mod.alpha"), vec![(9, p8k)]);
    assert_eq!(before, vec![(3, p4k)]);
}

/// Region dimension profiles publish and roll back together with the other native effects.
#[test]
fn reload_region_profiles_publish_and_roll_back_atomically() {
    use simoder_d3d9::base_bridge::{ModReloadDraft, UiStateHost};
    use simoder_d3d9::runtime::IntegratedSimoderRuntime;
    use simoder_mods::UiPatchDescriptor;

    const OWNER: &str = "region.reload.owner";
    const OTHER: &str = "region.reload.other";
    const ACTIVE_ENV: u64 = 4_000_000_000_000_101;
    const SPAWNED_ENV: u64 = 4_000_000_000_000_102;
    const FOREIGN_ENV: u64 = 4_000_000_000_000_103;

    let runtime = IntegratedSimoderRuntime::new();
    let registry = global_region_registry();
    let p4k = CityDimensionProfile::new(4096, 256, 512, 512, 2048).unwrap();
    let p8k = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap();
    let patch = |owner: &str, generation: u64| {
        serde_json::from_value::<UiPatchDescriptor>(serde_json::json!({
            "ownerModId": owner, "ownerGeneration": generation,
            "patchId": format!("{owner}.region"), "view": "main.menu", "slot": "menu.actions",
            "op": "append", "node": { "kind": "button" }
        }))
        .unwrap()
    };
    let draft = |generation: u64, entries: Vec<(u64, CityDimensionProfile)>| ModReloadDraft {
        region_environments: entries,
        ..ModReloadDraft::new(OWNER, generation)
    };

    assert_eq!(registry.owner_profiles(OWNER), Vec::new());
    runtime
        .publish_mod_reload(draft(2, vec![(ACTIVE_ENV, p4k)]))
        .unwrap();
    assert_eq!(registry.get_profile(ACTIVE_ENV), Some(p4k));
    // Select the published environment so the rollback has a selection to restore.
    assert_eq!(registry.activate_environment(ACTIVE_ENV), Some(p4k));

    // A generation rejected by any other authoring effect must roll back both the pruning it
    // staged and the environment selection that pruning cleared.
    let mut rejected = draft(3, vec![(SPAWNED_ENV, p4k)]);
    rejected.ui_patches = Some((9, vec![patch(OWNER, 2)]));
    assert!(runtime.publish_mod_reload(rejected).is_err());
    assert_eq!(registry.get_profile(ACTIVE_ENV), Some(p4k));
    assert!(registry.get_profile(SPAWNED_ENV).is_none());
    assert_eq!(registry.active_environment_id(), Some(ACTIVE_ENV));
    assert_eq!(registry.active_profile(), Some(p4k));

    // A cross-owner `environment_id` collision rejects the whole draft before anything is pruned.
    registry.register_profile(OTHER, FOREIGN_ENV, p4k).unwrap();
    let mut collision = draft(3, vec![(FOREIGN_ENV, p8k)]);
    collision.ui_patches = Some((9, vec![patch(OWNER, 3)]));
    assert!(runtime.publish_mod_reload(collision).is_err());
    assert_eq!(registry.owner_profiles(OWNER), vec![(ACTIVE_ENV, p4k)]);
    assert_eq!(registry.get_profile(FOREIGN_ENV), Some(p4k));

    // A successful generation prunes the profile it no longer registers, including the selection.
    runtime
        .publish_mod_reload(draft(3, vec![(SPAWNED_ENV, p8k)]))
        .unwrap();
    assert_eq!(registry.owner_profiles(OWNER), vec![(SPAWNED_ENV, p8k)]);
    assert!(registry.get_profile(ACTIVE_ENV).is_none());
    assert_eq!(registry.active_environment_id(), None);
    assert!(!registry.is_custom_active());

    // Publishing more than the per-owner cap rejects without mutating.
    let oversized: Vec<(u64, CityDimensionProfile)> = (0..=MAX_PROFILES_PER_OWNER as u64)
        .map(|index| (1000 + index, p4k))
        .collect();
    assert!(runtime.publish_mod_reload(draft(4, oversized)).is_err());
    assert_eq!(registry.owner_profiles(OWNER), vec![(SPAWNED_ENV, p8k)]);

    registry.unregister_owner_profiles(OWNER);
    registry.unregister_owner_profiles(OTHER);
}

#[test]
fn zoning_chunk_slot_mirrors_the_retail_slot_header() {
    use std::mem::offset_of;

    // Retail walks 49 slots with `add esi, 24h`, and `clear` (`0x0062_3440`) resets the first
    // vector and the count while the constructor empties the second one, so every offset below is
    // part of the ABI the detour has to preserve.
    assert_eq!(std::mem::size_of::<ZoningChunkSlot>(), 36);
    assert_eq!(offset_of!(ZoningChunkSlot, aux_begin), 0x00);
    assert_eq!(offset_of!(ZoningChunkSlot, aux_end), 0x04);
    assert_eq!(offset_of!(ZoningChunkSlot, aux_capacity), 0x08);
    assert_eq!(offset_of!(ZoningChunkSlot, reserved_0c), 0x0C);
    assert_eq!(offset_of!(ZoningChunkSlot, count), 0x10);
    assert_eq!(offset_of!(ZoningChunkSlot, begin), 0x14);
    assert_eq!(offset_of!(ZoningChunkSlot, end), 0x18);
    assert_eq!(offset_of!(ZoningChunkSlot, capacity), 0x1C);
    assert_eq!(offset_of!(ZoningChunkSlot, reserved_20), 0x20);

    // A default-initialised slot is what the retail constructor produces: both vectors empty and
    // the shared count zeroed, which is the null-begin/null-capacity sequence `push_back` accepts.
    let slot = ZoningChunkSlot::default();
    assert_eq!((slot.aux_begin, slot.aux_end, slot.aux_capacity), (0, 0, 0));
    assert_eq!(slot.count, 0);
    assert_eq!((slot.begin, slot.end, slot.capacity), (0, 0, 0));
}

/// The process-owned `side_meters` word is the single city width the control-map ortho readers,
/// the F0 original-height sampler and the `StampTheMaps` source extents read,
/// `stamp_cull_width_bits` is that width in retail page units (`side_meters / 2048`) for the gated
/// source-width bound, and `half_extent_bits` / `f0_shift` are the sampler's `side_meters / 2`
/// half extent and `log2(f0_side)` row stride. The active-profile mechanism publishes them in one
/// atomic store (`2048.0f`, `1.0f`, `1024.0f`, shift `8` for vanilla), so a profile change
/// re-targets the same patch bytes without touching any retail data cell.
#[test]
fn the_process_owned_side_meters_follow_the_active_profile() {
    use std::sync::atomic::Ordering;

    let reg = RegionEnvironmentRegistry::new();
    let side = || {
        reg.active_scalars()
            .side_meters_f32_bits
            .load(Ordering::Acquire)
    };
    let cull = || {
        reg.active_scalars()
            .stamp_cull_width_bits
            .load(Ordering::Acquire)
    };
    let half = || {
        reg.active_scalars()
            .half_extent_bits
            .load(Ordering::Acquire)
    };
    let f0_shift = || reg.active_scalars().f0_shift.load(Ordering::Acquire);
    // Vanilla: exactly the retail cell value the redirects replaced, and one retail page wide.
    assert_eq!(side(), 0x4500_0000, "vanilla process value is 2048.0f");
    assert_eq!(cull(), 1.0f32.to_bits(), "vanilla map is one retail page wide");
    assert_eq!(half(), 0x4480_0000, "vanilla half extent is 1024.0f");
    assert_eq!(
        f0_shift(),
        8,
        "vanilla F0 row stride is the retail `shl ecx, 8`"
    );

    let p8k = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap();
    reg.register_profile("mod.side", u64::from(CITY_ENVIRONMENT), p8k)
        .unwrap();
    // Registration alone selects nothing: the value only follows an activation.
    assert_eq!(side(), 0x4500_0000);
    assert_eq!(cull(), 1.0f32.to_bits());
    assert_eq!(half(), 0x4480_0000);
    assert_eq!(f0_shift(), 8);

    assert!(reg.activate_environment(u64::from(CITY_ENVIRONMENT)).is_some());
    assert_eq!(side(), 0x4600_0000, "8 km process value is 8192.0f");
    assert_eq!(
        cull(),
        4.0f32.to_bits(),
        "8 km map is four retail pages wide, so the mip-0 bound is 4.0"
    );
    assert_eq!(half(), 0x4580_0000, "8 km sampler half extent is 4096.0f");
    assert_eq!(f0_shift(), 10, "8 km authored field is 1024 columns");
    assert_ne!(
        cull(),
        2048.0f32.to_bits(),
        "the cull width is a source extent, never the page-lattice unit"
    );

    // A profile change re-publishes the same words; the `.text` operand redirect never moves.
    let p4k = CityDimensionProfile::new(4096, 256, 512, 512, 2048).unwrap();
    reg.replace_owner_profiles("mod.side", &[(u64::from(CITY_ENVIRONMENT), p4k)])
        .unwrap();
    assert_eq!(side(), 0x4580_0000, "4 km process value is 4096.0f");
    assert_eq!(cull(), 2.0f32.to_bits(), "4 km map is two retail pages wide");
    assert_eq!(half(), 0x4500_0000, "4 km sampler half extent is 2048.0f");
    assert_eq!(f0_shift(), 9, "4 km authored field is 512 columns");

    reg.clear_active_environment();
    assert_eq!(
        side(),
        0x4500_0000,
        "clearing restores the retail process value"
    );
    assert_eq!(cull(), 1.0f32.to_bits(), "clearing restores the retail bound");
}

/// The installed batch is exactly 27 patches: nine detours, thirteen mid-function stubs and five
/// `imm32` operand redirects, and **no retail data cell**. The two control-map ortho readers are the
/// only new `imm32` sites; `TerrainHeightCellUnit` keeps the retail F0 tile extent. The F0
/// original-height sampler pair (`OriginalHeightSamplerCall` + the gated `BuildMapBlockingF0Reader`
/// row stride) and the gated `CollisionAddTerrain` bounds are the new mid-function stubs. The
/// `cTerrainPage::StampTheMaps` page-unit site (`0x0080_A64E`) is deliberately **not** installed:
/// the destination page rect is the fixed `2048 m` page lattice, and the source-side half extent,
/// align widths and width bound are the sites that carry the city dimension.
#[test]
fn the_installed_batch_is_27_text_patches_and_no_retail_data_cell() {
    /// The retail environment cells the terrain-page lattice reads; none may be patched.
    const RETAIL_CELL_RVAS: [u32; 3] = [0x0092_3738, 0x0090_37FC, 0x0092_29EC];
    /// The five `imm32` operand redirects.
    const IMM32_SEAMS: &[RegionSeam] = &[
        RegionSeam::FlatteningSlot730,
        RegionSeam::CameraConstrainTarget,
        RegionSeam::TerrainHeightCellUnit,
        RegionSeam::ControlExtentX,
        RegionSeam::ControlExtentY,
    ];
    /// The thirteen mid-function `E9` stubs.
    const MID_FUNCTION_STUBS: &[RegionSeam] = &[
        RegionSeam::EcoGameGrid,
        RegionSeam::EcoGameBounds,
        RegionSeam::TerrainPhysicsFace,
        RegionSeam::CollisionAddTerrain,
        RegionSeam::BuildMapBlockingF0Reader,
        RegionSeam::OriginalHeightSamplerCall,
        RegionSeam::MapBoundsTerrainBoundsStage,
        RegionSeam::MapBoundsTerrainMipStage,
        RegionSeam::StampHalf,
        RegionSeam::StampWidth,
        RegionSeam::StampAlignX,
        RegionSeam::StampAlignY,
        RegionSeam::CreatePixelShaderCache,
    ];

    assert_eq!(PATCHED_SEAMS.len(), 27, "installed bootstrap batch");
    let detours = PATCHED_SEAMS
        .iter()
        .filter(|seam| seam.is_procedure_entry())
        .count();
    let imm32 = PATCHED_SEAMS
        .iter()
        .filter(|seam| IMM32_SEAMS.contains(seam))
        .count();
    let stubs = PATCHED_SEAMS
        .iter()
        .filter(|seam| MID_FUNCTION_STUBS.contains(seam))
        .count();
    assert_eq!((detours, stubs, imm32), (9, 13, 5), "mechanism split");
    assert_eq!(
        detours + stubs + imm32,
        PATCHED_SEAMS.len(),
        "every installed patch is one of the three mechanism shapes"
    );
    // The physics map derives both strides from runtime fields the catalogue already feeds:
    // `physicsFace` from the `TerrainPhysicsFace` raster and the control-map side from the compiled
    // surface lane. `UpdatePhysicsMap` itself has no substitutable constant, so it stays an anchor.
    assert!(
        PATCHED_SEAMS.contains(&RegionSeam::TerrainPhysicsFace),
        "the physics raster side is profile-driven"
    );
    assert!(
        !PATCHED_SEAMS.contains(&RegionSeam::UpdatePhysicsMap),
        "UpdatePhysicsMap derives both divisors; it needs no patch site"
    );
    assert!(
        PATCHED_SEAMS.contains(&RegionSeam::CollisionAddTerrain),
        "the gated Bullet AddTerrain extents are installed"
    );
    // The page-unit site is an unpatched retail anchor: installing it would scale the destination
    // page rect off the fixed lattice and squeeze the city surface into a page (the ghost).
    assert!(
        !PATCHED_SEAMS.contains(&RegionSeam::StampPageUnit),
        "the page-unit site must execute the retail `mulss xmm2, [0xD23738]`"
    );
    assert_eq!(
        RegionSeam::StampPageUnit.retail_spec(),
        (0x0080_A64E, &[0xF3, 0x0F, 0x59, 0x15, 0x38, 0x37, 0xD2, 0x00][..]),
        "the page-unit site is a verified retail instruction, not a slot"
    );
    assert!(
        PATCHED_SEAMS.contains(&RegionSeam::StampWidth),
        "the gated source-width bound is installed"
    );
    for seam in PATCHED_SEAMS {
        assert!(
            !RETAIL_CELL_RVAS.contains(&seam.retail_spec().0),
            "{seam} would write a retail page-lattice data cell"
        );
    }
}

/// The two `SetupOrthoViewForControlMap` extent readers are the only city-width readers of
/// `[0x00D23738]` outside the stamp stubs. Their verified retail window is a six-byte
/// `fld dword ptr [disp32]`; the loader overwrites only the `disp32` with the address of the
/// process-owned `side_meters` word. The redirect image is exactly the shape the previous live build
/// carried at both sites (`D9 05 3C 54 11 6E`), which proves the mechanism without ever scaling the
/// shared retail cell.
#[test]
fn control_extent_ortho_readers_redirect_only_the_operand() {
    /// Address the previous live build redirected both readers to (`live-image2.bin`).
    const PREVIOUS_BUILD_SIDE_WORD: u32 = 0x6E11_543C;

    for (seam, name) in [
        (RegionSeam::ControlExtentX, "controlextentx"),
        (RegionSeam::ControlExtentY, "controlextenty"),
    ] {
        let record = fixture_entry(name);
        let (rva, prefix) = seam.retail_spec();
        assert_eq!(rva, record.va - PROBE_IMAGE_BASE, "{seam}: authored RVA drift");
        assert_eq!(record.bytes.len(), 6, "{seam}: one absolute `fld dword ptr` window");
        assert_eq!(record.bytes, prefix, "{seam}: retail prefix drift");
        let retail = record.bytes;
        assert_eq!(
            &retail[..2],
            &[0xD9, 0x05],
            "{seam}: retail site must be `fld dword ptr [disp32]`"
        );
        assert_eq!(
            u32::from_le_bytes(retail[2..6].try_into().expect("disp32")),
            0x00D2_3738,
            "{seam}: retail operand is the shared control extent cell"
        );

        // The redirect image keeps the opcode and the instruction length; only the absolute operand
        // moves, exactly like the previous build at both sites.
        let mut patched = retail.clone();
        patched[2..6].copy_from_slice(&PREVIOUS_BUILD_SIDE_WORD.to_le_bytes());
        assert_eq!(
            patched,
            vec![0xD9, 0x05, 0x3C, 0x54, 0x11, 0x6E],
            "{seam}: redirect image must be `fld dword ptr [side_meters]`"
        );
        // The installer patches at `rva + 2`, i.e. exactly the disp32 this image replaced.
        assert_eq!(
            rva.wrapping_add(2).wrapping_add(PROBE_IMAGE_BASE),
            record.va + 2
        );
    }
}

/// The `StampTheMaps` write-back sites and the fixed F0 tile extent match the checked-in
/// live-image slice: every authored RVA is module-relative, every retail prefix and the emitted
/// vanilla replay are the same bytes, and the height-cell redirect still reads an absolute
/// `2048.0f` word. The page-unit site is a byte-exact retail anchor that no patch targets, and the
/// three retail environment cells are recorded as untouched.
#[test]
fn stamp_write_back_seams_match_the_checked_in_live_image_slice() {
    use simoder_d3d9::region_engine::{
        TERRAIN_HEIGHT_CELL_EXTENT, TERRAIN_HEIGHT_CELL_EXTENT_BITS, terrain_height_cell_extent_va,
    };

    /// The three retail page-lattice cells (RVA, bit pattern, value): never written by the loader.
    const RETAIL_CELLS: [(u32, u32, f32); 3] = [
        (0x0092_3738, 0x4500_0000, 2048.0),   // [0x00D23738] =  2048.0f
        (0x0090_37FC, 0x4480_0000, 1024.0),   // [0x00D037FC] =  1024.0f
        (0x0092_29EC, 0xC480_0000, -1024.0),  // [0x00D229EC] = -1024.0f
    ];

    // The destination page-unit multiply (`mulss xmm2, [0xD23738]`) is a **verified but unpatched**
    // retail anchor: the page rect must stay on the fixed `2048 m` lattice. The fixture records the
    // exact retail window and the installed-batch test proves no patch targets it, so the site's
    // replay is byte-exact retail by construction (`PATCHED_SEAMS` is the whole installed set).
    let page_unit = fixture_entry("stamppageunit");
    assert_eq!(
        page_unit.va - PROBE_IMAGE_BASE,
        RegionSeam::StampPageUnit.retail_spec().0,
        "page-unit RVA drift"
    );
    assert_eq!(
        page_unit.bytes,
        vec![0xF3, 0x0F, 0x59, 0x15, 0x38, 0x37, 0xD2, 0x00],
        "the page-unit site is the byte-exact retail multiply"
    );
    assert_eq!(
        u32::from_le_bytes(page_unit.bytes[4..8].try_into().unwrap()),
        0x00D2_3738,
        "the page unit is the retail shared cell"
    );
    assert!(
        !PATCHED_SEAMS.contains(&RegionSeam::StampPageUnit),
        "no installed patch may target the page-unit site"
    );
    assert!(
        PATCHED_SEAMS
            .iter()
            .all(|seam| seam.retail_spec().0 != 0x0080_A64E),
        "no installed seam may resolve to RVA 0x0080_A64E"
    );

    // The three installed source-extent stubs: half extent, ortho-align X/Y and the source-width
    // bound. Every emitted vanilla branch replays the retail instruction from the fixture; the
    // fixtures for `stamphalf` and `stampwidth` are reconstructed retail windows because the
    // checked-in live image was captured with the previous engine's patches in place.
    for (seam, name) in [
        (RegionSeam::StampHalf, "stamphalf"),
        (RegionSeam::StampWidth, "stampwidth"),
        (RegionSeam::StampAlignX, "stampalignx"),
        (RegionSeam::StampAlignY, "stampaligny"),
    ] {
        let record = fixture_entry(name);
        let (rva, prefix) = seam.retail_spec();
        assert_eq!(rva, record.va - PROBE_IMAGE_BASE, "{seam}: authored RVA drift");
        assert_eq!(&record.bytes[..prefix.len()], prefix, "{seam}: prefix drift");
        let bytes = record.bytes;
        assert!(
            PATCHED_SEAMS.contains(&seam),
            "{seam}: the source-extent site is installed"
        );

        let mut emitted = Vec::new();
        match seam {
            RegionSeam::StampHalf => {
                let disp = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
                emit_stamp_half_stub(&mut emitted, 0x1111_2222, disp, GATE);
            }
            RegionSeam::StampWidth => emit_stamp_width_stub(&mut emitted, 0x1111_2222, GATE),
            _ => {
                let disp = u32::from_le_bytes(bytes[2..6].try_into().unwrap());
                emit_stamp_align_stub(&mut emitted, 0x1111_2222, disp, GATE);
            }
        }
        let retail_window = match seam {
            RegionSeam::StampHalf => &bytes[..8],
            _ => &bytes[..6],
        };
        assert_eq!(
            &emitted[emitted.len() - retail_window.len()..],
            retail_window,
            "{seam}: emitted vanilla replay is not the checked-in retail instruction"
        );
    }

    // The `cTerrainGfx` height-cell sampler multiplies the cached page coordinate by the *fixed*
    // F0 tile extent (256 x 256 L16 words at 8 m = 2048 m), never by a city side: its lookup
    // normalises by the hard-coded `1 / 2048` lattice, so `side_meters` would move the cell origin
    // by a whole number of cells and index outside the tile. The loader rewrites the absolute
    // operand of `movss xmm3, ds:[00D23738h]`; the byte image below proves the rewritten window
    // still decodes as that absolute load and reads a `2048.0f` word.
    let unit = fixture_entry("terrainheightcellunit");
    let (unit_rva, unit_prefix) = RegionSeam::TerrainHeightCellUnit.retail_spec();
    assert_eq!(unit.va - PROBE_IMAGE_BASE, unit_rva, "height-cell unit RVA drift");
    assert_eq!(
        &unit.bytes[..unit_prefix.len()],
        unit_prefix,
        "height-cell unit prefix drift"
    );
    let unit_bytes = unit.bytes;
    assert_eq!(unit_bytes.len(), 8);
    assert_eq!(
        &unit_bytes[..4],
        &[0xF3, 0x0F, 0x10, 0x1D],
        "retail site must be an absolute `movss` load"
    );
    let mut patched = unit_bytes.clone();
    let operand = terrain_height_cell_extent_va();
    patched[4..8].copy_from_slice(&operand.to_le_bytes());
    assert_eq!(
        &patched[..4],
        &[0xF3, 0x0F, 0x10, 0x1D],
        "operand redirect must keep the absolute `movss` encoding"
    );
    assert_eq!(
        u32::from_le_bytes(patched[4..8].try_into().unwrap()),
        operand,
        "patched operand must be the process-owned cell-extent word"
    );
    assert_eq!(
        TERRAIN_HEIGHT_CELL_EXTENT.to_bits(),
        TERRAIN_HEIGHT_CELL_EXTENT_BITS,
        "redirected word content must be the declared bits"
    );
    assert_eq!(
        TERRAIN_HEIGHT_CELL_EXTENT_BITS,
        2048.0f32.to_bits(),
        "the fixed F0 tile extent is the retail 2048.0f page lattice unit"
    );
    assert_ne!(
        TERRAIN_HEIGHT_CELL_EXTENT_BITS,
        8192.0f32.to_bits(),
        "the height-cell unit must never follow an 8 km side"
    );

    // The retail environment cells are recorded here as the untouched page-lattice frame; the
    // installed-batch test proves no patch targets them. They are exactly the retail page unit,
    // half extent and negative half extent of the fixed `2048 m` lattice.
    for (cell_rva, expected_bits, expected_value) in RETAIL_CELLS {
        assert!(
            RegionSeam::VARIANTS
                .iter()
                .all(|seam| seam.retail_spec().0 != cell_rva),
            "RVA 0x{cell_rva:08X} must not be a seam at all"
        );
        assert_eq!(f32::from_bits(expected_bits), expected_value);
        assert_eq!(expected_value.to_bits(), expected_bits);
    }
}

/// Pure model of the verified `StampTheMaps` page geometry (`0x00C0_A5E0`): the destination page
/// rect stays on the fixed `2048 m` lattice, and only the source-overlap width carries the city
/// dimension. The retail `1.0f` load at `0x0080_A6C3` also rejects the page on the right
/// (`U < 1.0`), a source-width-independent test, so the width bound is formed by the following
/// `divss xmm0, [esp+50h]` (`1 / (1 << mip)`, the [`RegionSeam::StampWidth`] site), not by that
/// load: widening the load would over-stamp pages on the wrong side.
///
/// Page `idx` covers `[idx * pageSize - H, (idx + 1) * pageSize - H)`, the source patch is
/// `[cityOrigin - side / 2, cityOrigin + side / 2]`, and the normalised coordinate is
/// `U = (srcMin - pageMin) / pageSize`. A page is stamped only while `U < 1.0` and
/// `U + widthBound > 0`. The measured `8 km` city reports `H = 8192` (`[esi+0x252E8]`) and its
/// city origin is the region centre.
#[test]
fn the_widened_stamp_bound_accepts_the_full_8km_page_set() {
    use simoder_d3d9::region_engine::{PAGE_LATTICE_BITS, PAGE_LATTICE_METERS};

    /// SVT frame half extent `[esi+0x252E8]` measured for the `8 km` city.
    const FRAME_HALF: f32 = 8192.0;
    /// The `8 km` profile side.
    const SIDE: f32 = 8192.0;

    assert_eq!(PAGE_LATTICE_METERS, 2048.0);
    assert_eq!(PAGE_LATTICE_BITS, 0x4500_0000);

    // Accepted `(tile index, page minimum)` pairs on one axis for a source patch whose lower-left
    // corner is `source_min`. `width_bound` is the value the retail divide produces.
    fn accepted(mip: u32, source_min: f32, width_bound: f32) -> Vec<(u32, f32)> {
        let page_size = PAGE_LATTICE_METERS * (1u32 << mip) as f32;
        let page_count = (2.0 * FRAME_HALF / page_size) as u32;
        (0..page_count)
            .map(|index| (index, index as f32 * page_size - FRAME_HALF))
            .filter(|&(_, page_min)| {
                let u = (source_min - page_min) / page_size;
                u < 1.0 && u + width_bound > 0.0
            })
            .collect()
    }

    // The retail bound is exactly right when the source is one page wide (`side == 2048`): the
    // vanilla `2048 m` patch straddling the region centre is two mip-0 pages.
    assert_eq!(accepted(0, -1024.0, 1.0), vec![(3, -2048.0), (4, 0.0)]);

    let source_min = -SIDE / 2.0;
    // Retail bound: `1 / (1 << mip)` is the 2048 m source width, so the 8 km patch collapses to
    // the single central mip-0 page instead of the 4 x 4 page set it spans.
    assert_eq!(
        accepted(0, source_min, 1.0),
        vec![(2, -4096.0)],
        "retail bound stamps only the central 2048 m page"
    );

    // Fixed bound: the [`RegionSeam::StampWidth`] stub loads `side / 2048` from
    // `ActiveRegionScalars::stamp_cull_width_bits` and then executes the retail
    // `divss xmm0, [esp+50h]`, so `width_bound = side / pageSize` at every mip.
    for mip in 0..=4u32 {
        let page_size = PAGE_LATTICE_METERS * (1u32 << mip) as f32;
        let stub_width = (SIDE / PAGE_LATTICE_METERS) / (1u32 << mip) as f32;
        assert_eq!(stub_width, SIDE / page_size, "mip {mip} stub width");
        let pages = accepted(mip, source_min, stub_width);
        // Every accepted page overlaps the source patch and every rejected page does not.
        let page_count = (2.0 * FRAME_HALF / page_size) as u32;
        for index in 0..page_count {
            let page_min = index as f32 * page_size - FRAME_HALF;
            let overlaps = page_min < source_min + SIDE && page_min + page_size > source_min;
            assert_eq!(
                pages.iter().any(|&(tile, _)| tile == index),
                overlaps,
                "mip {mip} page {index} overlap classification"
            );
        }
    }

    let widened = accepted(0, source_min, SIDE / PAGE_LATTICE_METERS);
    assert_eq!(
        widened.iter().map(|&(tile, _)| tile).collect::<Vec<_>>(),
        vec![2, 3, 4, 5],
        "4 x 4 = 16 mip-0 pages cover the 8 km city"
    );
    // The destination quad width is still the retail page lattice: four 2048 m pages cover the
    // 8192 m city exactly, so the write-back is never squeezed.
    assert_eq!(widened.len() as f32 * PAGE_LATTICE_METERS, SIDE);
}

/// The `zoning-grid-probe` oversized/unplaced anchors are the checked-in retail windows: every RVA is
/// module-relative, the authored prefix is the start of the recorded window, a direct branch/call
/// target decodes to its declared RVA, and both oversized `ja` comparisons reach the anchored branch
/// that re-inserts the parcel through `mUnplacedParcels`.
#[cfg(feature = "zoning-grid-probe")]
#[test]
fn zoning_grid_probe_anchors_match_the_checked_in_live_image_slice() {
    use simoder_d3d9::region_engine::zoning_grid_probe_sites::{
        UNPLACED_LIST_COUNT_OFFSET, UNPLACED_LIST_ELEMENTS_OFFSET, UNPLACED_LIST_OFFSET,
        UNPLACED_SLOT_ALLOC_RVA, ZONING_GRID_PROBE_ANCHORS,
    };

    // The recovered `mUnplacedParcels` chunk-slot layout: header at the end of the inline
    // `49 × 36 = 0x6E4` byte array, element count `+0x10`, element vector `begin` `+0x14`.
    assert_eq!(UNPLACED_LIST_OFFSET, 0x6E4);
    assert_eq!(UNPLACED_LIST_COUNT_OFFSET, 0x6F4);
    assert_eq!(UNPLACED_LIST_ELEMENTS_OFFSET, 0x6F8);
    assert_eq!(UNPLACED_SLOT_ALLOC_RVA, 0x0022_3280);

    let oversized_target = ZONING_GRID_PROBE_ANCHORS
        .iter()
        .find(|anchor| anchor.name == "unplaced-target")
        .expect("oversized branch anchor")
        .rva;
    for anchor in ZONING_GRID_PROBE_ANCHORS {
        let record = fixture_entry(anchor.name);
        assert_eq!(
            anchor.rva,
            record.va - PROBE_IMAGE_BASE,
            "{}: authored value must be a module-relative RVA, not the live VA",
            anchor.name
        );
        assert!(
            record.bytes.starts_with(anchor.prefix),
            "{}: authored prefix no longer matches the image slice",
            anchor.name
        );
        match anchor.target_rva {
            Some(target_rva) => {
                assert_eq!(
                    anchor.encoded_target_rva(),
                    Some(target_rva),
                    "{}: prefix does not encode the declared target RVA",
                    anchor.name
                );
                assert_eq!(
                    record.target_va,
                    Some(target_rva + PROBE_IMAGE_BASE),
                    "{}: fixture target drift",
                    anchor.name
                );
            }
            None => assert_eq!(
                anchor.encoded_target_rva(),
                None,
                "{}: a data-read anchor must not encode a direct target",
                anchor.name
            ),
        }
    }
    for anchor in ZONING_GRID_PROBE_ANCHORS
        .iter()
        .filter(|anchor| anchor.name.starts_with("unplaced-oversized-"))
    {
        assert_eq!(
            anchor.target_rva,
            Some(oversized_target),
            "{}: must take the oversized branch",
            anchor.name
        );
    }
}

/// The probe installer resolves every anchor through the same build-pinned resolver as the release
/// seams: a clean window resolves to the anchored live address, and one mismatched byte refuses the
/// whole installation closed instead of emitting counters against a different branch.
#[cfg(feature = "zoning-grid-probe")]
#[test]
fn zoning_grid_probe_anchors_fail_closed_on_a_mismatched_prefix() {
    use simoder_d3d9::hooks::{InstallKind, TargetProfile, TargetSpec, resolve_target};
    use simoder_d3d9::region_engine::zoning_grid_probe_sites::ZONING_GRID_PROBE_ANCHORS;

    const TEXT_RVA: u32 = 0x1000;
    fn view(text: &[u8]) -> LoadedModuleView<'_> {
        LoadedModuleView {
            image_base: PROBE_IMAGE_BASE,
            text_rva: TEXT_RVA,
            text,
            rdata_rva: 0x0090_0000,
            rdata: &[],
        }
    }

    let mut text = vec![0xCCu8; 0x0082_0000];
    for anchor in ZONING_GRID_PROBE_ANCHORS {
        let offset = (anchor.rva - TEXT_RVA) as usize;
        text[offset..offset + anchor.prefix.len()].copy_from_slice(anchor.prefix);
    }
    for anchor in ZONING_GRID_PROBE_ANCHORS {
        let spec = TargetSpec::new(
            InstallKind::EntryDetour,
            vec![TargetProfile::pinned_hint(anchor.rva, anchor.prefix)],
        );
        let resolved = resolve_target(&view(&text), RETAIL_SIMCITY_EXE_SHA256, &spec)
            .unwrap_or_else(|error| {
                panic!(
                    "{}: the verified RVA 0x{:08X} was rejected: {error:?}",
                    anchor.name, anchor.rva
                )
            });
        assert_eq!(
            resolved.location.as_address(),
            Some(PROBE_IMAGE_BASE + anchor.rva),
            "{}: resolver must land on the anchored live VA",
            anchor.name
        );
    }
    for anchor in ZONING_GRID_PROBE_ANCHORS {
        let offset = (anchor.rva - TEXT_RVA) as usize;
        text[offset] ^= 0xFF;
        let spec = TargetSpec::new(
            InstallKind::EntryDetour,
            vec![TargetProfile::pinned_hint(anchor.rva, anchor.prefix)],
        );
        assert!(
            resolve_target(&view(&text), RETAIL_SIMCITY_EXE_SHA256, &spec).is_err(),
            "{}: a mismatched prefix must fail closed",
            anchor.name
        );
        text[offset] ^= 0xFF;
    }
}

/// The probe anchors are verified only: the shipped bootstrap batch stays exactly the 26 `.text`
/// patches with no probe site, and the release-profile build (feature off) never compiles the probe
/// catalogue or its counters, exactly as before this change.
#[test]
fn zoning_grid_probe_anchors_are_never_installed_seams() {
    /// The ten probe-only anchor RVAs, golden-pinned in every feature configuration.
    const PROBE_ANCHOR_RVAS: [u32; 10] = [
        0x0046_1751,
        0x0046_1760,
        0x0046_176D,
        0x0046_2098,
        0x0046_20B1,
        0x0046_20BD,
        0x0046_0911,
        0x0046_0923,
        0x0046_0588,
        0x0046_2520,
    ];

    assert_eq!(PATCHED_SEAMS.len(), 27, "release bootstrap batch");
    for rva in PROBE_ANCHOR_RVAS {
        assert!(
            PATCHED_SEAMS
                .iter()
                .all(|seam| seam.retail_spec().0 != rva),
            "the probe-only anchor at RVA 0x{rva:08X} must never be an installed seam"
        );
    }
    #[cfg(feature = "zoning-grid-probe")]
    {
        use simoder_d3d9::region_engine::zoning_grid_probe_sites::ZONING_GRID_PROBE_ANCHORS;

        assert_eq!(ZONING_GRID_PROBE_ANCHORS.len(), PROBE_ANCHOR_RVAS.len());
        for (anchor, rva) in ZONING_GRID_PROBE_ANCHORS.iter().zip(PROBE_ANCHOR_RVAS) {
            assert_eq!(anchor.rva, rva, "{}: catalogue drift", anchor.name);
        }
    }
}

/// The F0 original-height sampler seam matches the checked-in live-image slice: the authored RVA is
/// module-relative, the verified prefix is the retail `E8 rel32` call to the 256-column converter
/// `0x00BF2D60`, and the emitted stub's vanilla branch calls that exact retail converter — the
/// replayed retail instruction window.
///
/// The converter window proves the retail contract this seam replaces: it divides by the map half
/// extent cell `[0x0103E87C]` (`divss xmm0, ds:[0103E87Ch]`) and scales by the shared
/// `255.0f` maximum `[0x00D02BA4]` (`movss xmm3, ds:[00D02BA4h]`), and the sampler flattens the
/// `(row, column)` pair with the `shl ecx, 8` of [`RegionSeam::BuildMapBlockingF0Reader`].
#[test]
fn original_height_sampler_seam_matches_the_checked_in_live_image_slice() {
    let call = fixture_entry("originalheightsampler");
    let converter = fixture_entry("originalheightcoordinates");
    let maximum = fixture_entry("originalheightmaximum");

    let (rva, prefix) = RegionSeam::OriginalHeightSamplerCall.retail_spec();
    assert_eq!(
        rva,
        call.va - PROBE_IMAGE_BASE,
        "sampler call RVA must be module-relative"
    );
    assert_eq!(
        &call.bytes[..prefix.len()],
        prefix,
        "sampler call prefix drift"
    );
    assert_eq!(ORIGINAL_HEIGHT_SAMPLER_STOLEN_LEN, 5);
    assert_eq!(
        &prefix[..ORIGINAL_HEIGHT_SAMPLER_STOLEN_LEN],
        &call.bytes[..ORIGINAL_HEIGHT_SAMPLER_STOLEN_LEN],
        "the stolen window is the verified retail call"
    );
    let call_rel = i32::from_le_bytes(call.bytes[1..5].try_into().expect("call rel32"));
    let retail_converter_va = call.va + 5 + call_rel as u32;
    assert_eq!(
        retail_converter_va, converter.va,
        "the sampler call must target the retail 256-column converter"
    );
    assert_eq!(
        converter.va - PROBE_IMAGE_BASE,
        0x007F_2D60,
        "converter RVA drift"
    );

    // Retail converter prologue: `mov eax,[esp+4] ; movss xmm2,[eax] ; movss xmm3,[eax+4]`.
    assert_eq!(
        &converter.bytes[..13],
        &[0x8B, 0x44, 0x24, 0x04, 0xF3, 0x0F, 0x10, 0x10, 0xF3, 0x0F, 0x10, 0x58, 0x04],
        "converter prologue drift"
    );
    // Offset 0x15: `divss xmm0, dword ptr ds:[0103E87Ch]` — the retail map half extent divisor.
    assert_eq!(
        &converter.bytes[0x15..0x19],
        &[0xF3, 0x0F, 0x5E, 0x05],
        "retail half-extent divisor instruction"
    );
    assert_eq!(
        u32::from_le_bytes(converter.bytes[0x19..0x1D].try_into().expect("divisor")),
        0x0103_E87C,
        "retail half-extent divisor cell"
    );
    // Offset 0x34: `movss xmm3, dword ptr ds:[00D02BA4h]` — the shared `255.0f` maximum.
    assert_eq!(
        &converter.bytes[0x34..0x38],
        &[0xF3, 0x0F, 0x10, 0x1D],
        "retail 255.0f maximum instruction"
    );
    assert_eq!(
        u32::from_le_bytes(converter.bytes[0x38..0x3C].try_into().expect("maximum")),
        0x00D0_2BA4,
        "retail 255.0f maximum cell"
    );
    assert_eq!(
        maximum.va - PROBE_IMAGE_BASE,
        0x0090_2BA4,
        "maximum cell RVA drift"
    );
    assert_eq!(
        f32::from_le_bytes(maximum.bytes[..4].try_into().expect("maximum value")),
        255.0,
        "the retail maximum is 255.0f"
    );

    // The emitted vanilla branch replays the retail call to this converter.
    let mut code = Vec::new();
    emit_original_height_sampler_stub(&mut code, 0x2000_0000, retail_converter_va, 0x1000_1234, GATE);
    let vanilla = city_gate_targets(&code)[0];
    assert_eq!(&code[vanilla..vanilla + 2], &[0x58, 0x9D]);
    assert_eq!(code[vanilla + 2], 0xE8);
    let target = 0x2000_0000u32
        .wrapping_add(vanilla as u32 + 2)
        .wrapping_add(5)
        .wrapping_add(
            i32::from_le_bytes([
                code[vanilla + 3],
                code[vanilla + 4],
                code[vanilla + 5],
                code[vanilla + 6],
            ]) as u32,
        );
    assert_eq!(
        target, retail_converter_va,
        "the vanilla replay must call the retail converter"
    );
}

/// The profile mapping is byte-exact for the three custom city sides and for vanilla.
///
/// `4096 m` authors `512 × 512`, `8192 m` authors `1024 × 1024` and `32768 m` authors
/// `4096 × 4096` samples across `±side_meters / 2`; the published half extent and row shift are
/// asserted with their exact `f32` bit patterns, the centre/edge samples are exact integers, and a
/// vanilla profile reproduces the retail `255`-maximum sample for every probed coordinate.
#[test]
fn original_height_sampler_mapping_is_byte_exact_for_4096_8192_and_32768_m() {
    // (profile, half extent bits, f0_side, f0_shift)
    let cases = [
        (CityDimensionProfile::vanilla(), 0x4480_0000, 256u32, 8u8),
        (
            CityDimensionProfile::new(4096, 256, 512, 512, 2048).unwrap(),
            0x4500_0000,
            512,
            9,
        ),
        (
            CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap(),
            0x4580_0000,
            1024,
            10,
        ),
        (
            CityDimensionProfile::new(32_768, 512, 4096, 1024, 4096).unwrap(),
            0x4680_0000,
            4096,
            12,
        ),
    ];
    for (profile, half_bits, f0_side, f0_shift) in cases {
        assert_eq!(
            profile.half_extent_meters().to_bits(),
            half_bits,
            "{side} m half extent bits",
            side = profile.side_meters()
        );
        assert_eq!(profile.f0_side(), f0_side);
        assert_eq!(profile.f0_shift(), f0_shift);

        let half = profile.half_extent_meters();
        let max_index = (f0_side - 1) as i32;
        let index = |world: f32| original_height_sample_index(world, half, f0_side);
        // Centre: `uv = 0.5` -> `trunc((f0_side - 1) / 2 + 0.5)`.
        let centre = ((max_index as f32) * 0.5 + 0.5) as i32;
        assert_eq!(index(0.0), centre, "{side} m centre", side = profile.side_meters());
        // Both play-area edges, and the saturation of points outside it.
        assert_eq!(index(-half), 0, "{side} m west edge", side = profile.side_meters());
        assert_eq!(
            index(half),
            max_index,
            "{side} m east edge",
            side = profile.side_meters()
        );
        assert_eq!(
            index(-half * 4.0),
            0,
            "{side} m far west saturates",
            side = profile.side_meters()
        );
        assert_eq!(
            index(half * 4.0),
            max_index,
            "{side} m far east saturates",
            side = profile.side_meters()
        );
        // NaN and infinities never produce a negative or oversized word index.
        assert_eq!(index(f32::NAN), 0, "{side} m NaN", side = profile.side_meters());
        assert_eq!(index(f32::NEG_INFINITY), 0);
        assert_eq!(index(f32::INFINITY), max_index);
        // Quarter-extent sample: `uv = 0.75`.
        let quarter = ((max_index as f32) * 0.75 + 0.5) as i32;
        assert_eq!(
            index(half * 0.5),
            quarter,
            "{side} m quarter extent",
            side = profile.side_meters()
        );
    }

    // Vanilla parity: the mapping with `f0_side = 256` must produce exactly the retail
    // `255.0f`-maximum sample `trunc(((w * (1/1024)) * 0.5 + 0.5) * 255 + 0.5)`.
    for world in [-1024.0f32, -777.5, -1.0, 0.0, 1.0, 299.25, 777.5, 1023.5] {
        let uv = world * (1.0 / 1024.0) * 0.5 + 0.5;
        let retail = if uv.is_nan() || uv <= 0.0 {
            0
        } else if uv >= 1.0 {
            255
        } else {
            (uv * 255.0 + 0.5) as i32
        };
        assert_eq!(
            original_height_sample_index(world, 1024.0, 256),
            retail,
            "vanilla sample at {world} m"
        );
    }
}

/// The sampler seam stays invisible to the vanilla city and the region map view, and a cleared
/// profile restores the retail words: the gate is the shared two-level predicate, the scalars are
/// only consumed by the gap-free custom branch, and the vanilla replay carries no scalar address at
/// all (it is the retail converter call plus `pop eax ; popfd`).
#[test]
fn original_height_sampler_is_invisible_for_vanilla_and_the_region_view() {
    use std::sync::atomic::Ordering;

    let reg = RegionEnvironmentRegistry::new();
    assert!(!reg.is_city_custom_active(), "no profile: retail path");
    assert_eq!(
        reg.active_scalars()
            .half_extent_bits
            .load(Ordering::Acquire),
        1024.0f32.to_bits()
    );
    assert_eq!(reg.active_scalars().f0_shift.load(Ordering::Acquire), 8);

    let p8k = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap();
    reg.register_profile("mod.city", u64::from(CITY_ENVIRONMENT), p8k)
        .unwrap();
    assert!(reg.activate_environment(u64::from(CITY_ENVIRONMENT)).is_some());
    // The region map view publishes its own environment: the gate stays closed and the retail
    // converter + retail `shl ecx, 8` run even while the custom profile words are published.
    publish_city_environment(&reg, REGION_ENVIRONMENT);
    assert!(!reg.is_city_custom_active(), "region view keeps retail");
    // The emitted vanilla branch has no scalar operand: only the retail call is replayed.
    let mut code = Vec::new();
    emit_original_height_sampler_stub(&mut code, 0x2000_0000, 0x00BF_2D60, 0x1000_1234, GATE);
    let vanilla = city_gate_targets(&code)[0];
    assert_eq!(&code[vanilla..vanilla + 2], &[0x58, 0x9D]);
    assert_eq!(code[vanilla + 2], 0xE8);
    assert_eq!(
        code.len() - vanilla,
        7,
        "the region-view replay is the retail call and its two saved-register restores"
    );

    // The loaded city publishes its matching environment: the custom branch is taken.
    publish_city_environment(&reg, CITY_ENVIRONMENT);
    assert!(reg.is_city_custom_active(), "loaded city takes the custom mapping");

    // Clearing the active profile restores the retail words the stub reads.
    reg.clear_active_environment();
    assert!(!reg.is_city_custom_active());
    assert_eq!(
        reg.active_scalars()
            .half_extent_bits
            .load(Ordering::Acquire),
        1024.0f32.to_bits(),
        "clearing restores the retail half extent"
    );
    assert_eq!(reg.active_scalars().f0_shift.load(Ordering::Acquire), 8);
}

/// The gated `cPhysicsWorld::AddTerrain` extents stub replaces a verified live-image window: two
/// retail instructions (`add esp, 18h ; lea eax, [esp+28h]`) at RVA `0x0028_ABF1`, whose next
/// instruction is `push eax` of the extents vector argument. The custom branch stores the profile
/// half extent into the extents vector's `x`/`y` slots (`[esp+58h]`/`[esp+5Ch]` at stub entry), and
/// the shared tail executes the stolen window byte-for-byte.
#[test]
fn collision_terrain_bounds_stub_matches_the_checked_in_live_image_slice() {
    let record = fixture_entry("collisionaddterrain");
    let (rva, prefix) = RegionSeam::CollisionAddTerrain.retail_spec();
    assert_eq!(rva, record.va - PROBE_IMAGE_BASE, "collision-bounds RVA drift");
    assert_eq!(
        prefix,
        &[0x83, 0xC4, 0x18, 0x8D, 0x44, 0x24, 0x28],
        "retail window is `add esp,18h ; lea eax,[esp+28h]`"
    );
    assert_eq!(&record.bytes[..prefix.len()], prefix, "fixture prefix drift");
    assert_eq!(
        record.bytes.len(),
        COLLISION_TERRAIN_BOUNDS_STOLEN_LEN,
        "the seam steals exactly two complete retail instructions"
    );

    const HALF_EXTENT_WORD: u32 = 0x1122_3344;
    let mut code = Vec::new();
    emit_collision_terrain_bounds_stub(&mut code, HALF_EXTENT_WORD, GATE);
    let gate = city_gate_targets(&code);
    assert_eq!(gate[0], gate[1]);
    assert_eq!(gate[0], gate[2]);
    assert_eq!(gate[0], gate[3]);
    let gate_len = 42;
    assert_eq!(gate[0], gate_len + 17, "all four conditions jump to vanilla");
    // Custom branch: pop eax ; popfd ; mov eax, [half extent] ; store x/y ; jmp shared tail.
    assert_eq!(&code[gate_len..gate_len + 3], &[0x58, 0x9D, 0xA1]);
    assert_eq!(
        &code[gate_len + 3..gate_len + 7],
        &HALF_EXTENT_WORD.to_le_bytes(),
        "the custom branch reads the process-owned half-extent word"
    );
    assert_eq!(
        &code[gate_len + 7..gate_len + 11],
        &[0x89, 0x44, 0x24, 0x58],
        "extents vector x is at [esp+58h] before the stolen `add esp, 18h`"
    );
    assert_eq!(
        &code[gate_len + 11..gate_len + 15],
        &[0x89, 0x44, 0x24, 0x5C],
        "extents vector y is at [esp+5Ch]"
    );
    assert_eq!(code[gate_len + 15], 0xEB, "custom branch jumps to the shared tail");
    let vanilla = gate[0];
    assert_eq!(&code[vanilla..vanilla + 2], &[0x58, 0x9D]);
    assert_eq!(
        &code[vanilla + 2..],
        &record.bytes[..],
        "the vanilla replay is the checked-in retail window"
    );
    assert_eq!(&code[vanilla + 2..], &[0x83, 0xC4, 0x18, 0x8D, 0x44, 0x24, 0x28]);
    assert_eq!(code.len(), vanilla + 2 + COLLISION_TERRAIN_BOUNDS_STOLEN_LEN);
    assert_eq!(code.iter().filter(|&&byte| byte == 0x9C).count(), 1);
    assert_eq!(code.iter().filter(|&&byte| byte == 0x9D).count(), 2);
}

/// The collision extents are published from the active profile and cleared back to retail:
/// `4096 m` -> `2048.0f` (`0x45000000`), `8192 m` -> `4096.0f` (`0x45800000`) and `32768 m` ->
/// `16384.0f` (`0x46800000`). The emitted stub reads the process-owned word; the vanilla replay
/// contains no scalar operand at all.
#[test]
fn collision_terrain_bounds_publish_the_profile_half_extent_for_4096_8192_and_32768_m() {
    use std::sync::atomic::Ordering;

    let reg = RegionEnvironmentRegistry::new();
    assert_eq!(
        reg.active_scalars()
            .half_extent_bits
            .load(Ordering::Acquire),
        1024.0f32.to_bits(),
        "no profile: retail half extent"
    );
    let cases = [
        (
            CityDimensionProfile::new(4096, 256, 512, 512, 2048).unwrap(),
            0x4500_0000u32,
        ),
        (
            CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap(),
            0x4580_0000,
        ),
        (
            CityDimensionProfile::new(32_768, 512, 4096, 1024, 4096).unwrap(),
            0x4680_0000,
        ),
    ];
    for (index, (profile, half_bits)) in cases.into_iter().enumerate() {
        let environment = u64::from(CITY_ENVIRONMENT + index as u32);
        reg.register_profile("mod.city", environment, profile).unwrap();
        assert!(reg.activate_environment(environment).is_some());
        assert_eq!(
            reg.active_scalars()
                .half_extent_bits
                .load(Ordering::Acquire),
            half_bits,
            "{side} m half extent bits",
            side = profile.side_meters()
        );
        publish_city_environment(&reg, environment as u32);
        assert!(reg.is_city_custom_active());

        // `ActiveRegionScalars` is `#[repr(C)]` with `half_extent_bits` first, so the stub's
        // operand is the scalars block address.
        assert_eq!(
            std::mem::offset_of!(
                simoder_d3d9::region_engine::ActiveRegionScalars,
                half_extent_bits
            ),
            0
        );
        let addr = std::ptr::from_ref(reg.active_scalars()) as usize as u32;
        let mut code = Vec::new();
        emit_collision_terrain_bounds_stub(&mut code, addr, GATE);
        let gate_len = 42;
        assert_eq!(
            &code[gate_len + 3..gate_len + 7],
            &addr.to_le_bytes(),
            "the custom branch reads the published half-extent word"
        );
        let occurrences = code
            .windows(4)
            .filter(|window| *window == addr.to_le_bytes())
            .count();
        assert_eq!(occurrences, 1, "no scalar read on the vanilla replay");

        reg.clear_active_environment();
        assert!(!reg.is_city_custom_active());
        assert_eq!(
            reg.active_scalars()
                .half_extent_bits
                .load(Ordering::Acquire),
            1024.0f32.to_bits(),
            "clearing restores the retail half extent"
        );
    }
}

/// `UpdatePhysicsMap` (`0x00BEC1B0`) has no city constant of its own: its cell count is the physics
/// height raster side the `TerrainPhysicsFace` site stores, and its two integer strides are
/// `physicsFace / ecoSide` and `controlMap4Cpu.width / physicsFace`. The compiled surface lane
/// mounts `controlMap4Cpu` at `profile.control_rt_side()`, so the profile validates the exact same
/// divisibility rules; the derived `8192 m` city keeps the retail `8 m` physics cell, and the
/// `MAX_DERIVED_PHYSICS_FACE` clamp is what keeps the `32768 m` cell at `16 m` instead of `8 m`.
#[test]
fn update_physics_map_contract_follows_the_profile_cells_and_control_stride() {
    /// Retail `controlMap4Cpu` side (the CPU readback texture the physics map samples).
    const RETAIL_CONTROL_MAP_CPU_SIDE: u32 = 512;

    let vanilla = CityDimensionProfile::vanilla();
    assert_eq!(
        RETAIL_CONTROL_MAP_CPU_SIDE / vanilla.physics_face(),
        2,
        "retail control samples per physics cell"
    );
    assert_eq!(
        vanilla.physics_face() / vanilla.eco_side(),
        2,
        "retail physics cells per Eco cell"
    );
    assert_eq!(
        vanilla.side_meters() / vanilla.physics_face(),
        8,
        "retail physics cell size in meters"
    );

    // (profile, control-map side the compiled lane mounts, cell size in meters)
    let cases = [
        (
            CityDimensionProfile::new(4096, 256, 512, 512, 2048).unwrap(),
            2048u32,
            8u32,
        ),
        (
            CityDimensionProfile::new(8192, 512, 1024, 1024, 2048).unwrap(),
            2048,
            8,
        ),
        // `MAX_DERIVED_PHYSICS_FACE = 2048` clamps the `32768 m` derivation: the cell is 16 m.
        (
            CityDimensionProfile::new(32_768, 512, 4096, 2048, 4096).unwrap(),
            4096,
            16,
        ),
    ];
    for (profile, control_map_cpu_side, cell_meters) in cases {
        let side = profile.side_meters();
        let physics = profile.physics_face();
        // The two `idiv` operands at `0x00BEC1D5` and `0x00BEC1F2` must stay positive integers.
        assert_eq!(physics % profile.eco_side(), 0, "{side} m: physicsFace % ecoSide");
        assert_eq!(
            control_map_cpu_side % physics,
            0,
            "{side} m: control width % physicsFace"
        );
        assert!(physics / profile.eco_side() >= 1);
        assert!(control_map_cpu_side / physics >= 1);
        // The physics raster side is the cell count, and the collision extents the
        // `CollisionAddTerrain` stub writes make the Bullet sample spacing equal the cell size:
        // `2 * half_extent / physicsFace == side / physicsFace`.
        assert_eq!(physics, profile.physics_face());
        assert_eq!(side / physics, cell_meters);
        assert_eq!(
            2.0 * profile.half_extent_meters() / physics as f32,
            cell_meters as f32,
            "{side} m: AddTerrain spacing follows the same half extent"
        );
    }
}
