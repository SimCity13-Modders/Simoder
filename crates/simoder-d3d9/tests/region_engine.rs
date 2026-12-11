//! Integration tests for `simoder_d3d9::region_engine` (`MiamiCenter/Simoder#32`).

use simoder_core::LoadedModuleView;
use simoder_d3d9::{RegionSeam, ResolvedRegionSeams};
use simoder_d3d9::region_engine::{
    COPY_CONTROL_MAP_FLOAT32_PS30, COPY_CONTROL_MAP_SHADER_NAME, CityDimensionProfile,
    MAX_PROFILES_PER_OWNER, PLAY_AREA_HALF_EXTENT, RegionEnvironmentRegistry, RegionProfileError,
    ZONING_GRID_INNER_DISPATCH, ZoningChunkSlot, ZoningGridManager,
    copy_control_map_float32_ps30_bytes, global_region_registry, is_copy_control_map_shader,
    patch_control_map_renderscript, play_area_bounds,
    stubs::{
        GateAddresses, MAP_BOUNDS_TERRAIN_BOUNDS_PAIR_OFFSET, MAP_BOUNDS_TERRAIN_BOUNDS_STOLEN_LEN,
        MAP_BOUNDS_TERRAIN_MIP_PAIR_OFFSET, MAP_BOUNDS_TERRAIN_MIP_STOLEN_LEN,
        emit_create_pixel_shader_stub, emit_ecogame_bounds_stub, emit_ecogame_grid_stub,
        emit_f0_shift_stub, emit_map_bounds_terrain_bounds_stub, emit_map_bounds_terrain_mip_stub,
        emit_physics_face_stub, emit_stamp_align_stub, emit_stamp_half_stub,
        emit_stamp_page_unit_stub,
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

/// Test address for the `cEcoGame::InitGame` instance-gate environment-data callback.
const SYNC: u32 = 0x6677_8899;

/// City EGB environment of the measured custom city (`0xE11F2425`).
const CITY_ENVIRONMENT: u32 = 0xE11F_2425;
/// Region-game EGB environment measured in `10.3.6.0` (`0x6BEC5DFF`).
const REGION_ENVIRONMENT: u32 = 0x6BEC_5DFF;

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
        assert_eq!(grid.world_to_chunk_checked(-16_384.0, -16_384.0), Some((0, 0)));
        assert_eq!(grid.world_to_chunk_checked(-16_385.0, 0.0), None);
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
        if seam.is_environment_cell() {
            // Data cells declare the expected 32-bit retail value, not a code prefix; the value is
            // verified against live memory by the installer (see the environment-cell tests).
            assert_eq!(prefix.len(), 4, "{seam} must declare one verified f32 word");
            continue;
        }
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
        if seam.is_environment_cell() {
            continue;
        }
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
    // Environment data cells are data slots: resolution maps the RVA onto the live image base and
    // the installer then verifies the value before any write.
    assert_eq!(
        resolved.va(RegionSeam::ControlExtentCell),
        Some(0x0040_0000 + 0x0092_3738)
    );
    assert_eq!(
        resolved.va(RegionSeam::StampHalfCell),
        Some(0x0040_0000 + 0x0090_37FC)
    );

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
    const VANILLA: usize = 146;
    const COMMON: usize = 156;

    let mut code = Vec::new();
    emit_ecogame_bounds_stub(&mut code, BOUNDS, GATE, SYNC);

    let mut expected = vec![0x9C, 0x50, 0x8B, 0x86, 0xD4, 0x03, 0x00, 0x00, 0xA3];
    expected.extend_from_slice(&GATE.city_environment.to_le_bytes());
    expected.extend_from_slice(&[0xC6, 0x05]);
    expected.extend_from_slice(&GATE.city_environment_known.to_le_bytes());
    expected.push(0x01);
    // Environment-data context callback, preserving EAX/ECX/EDX and EFLAGS.
    expected.extend_from_slice(&[0x9C, 0x50, 0x51, 0x52, 0xE8]);
    expected.extend_from_slice(&((SYNC as i32) - 29).to_le_bytes());
    expected.extend_from_slice(&[0x5A, 0x59, 0x58, 0x9D]);
    expected.extend_from_slice(&[0x80, 0x3D]);
    expected.extend_from_slice(&GATE.custom_active.to_le_bytes());
    expected.push(0x00);
    expected.extend_from_slice(&[0x0F, 0x84]);
    expected.extend_from_slice(&((VANILLA as i32) - 46).to_le_bytes()); // je vanilla
    expected.extend_from_slice(&[0x83, 0x3D]);
    expected.extend_from_slice(&GATE.environment.wrapping_add(4).to_le_bytes());
    expected.push(0x00);
    expected.extend_from_slice(&[0x0F, 0x85]);
    expected.extend_from_slice(&((VANILLA as i32) - 59).to_le_bytes()); // jne vanilla
    expected.extend_from_slice(&[0x3B, 0x05]);
    expected.extend_from_slice(&GATE.environment.to_le_bytes());
    expected.extend_from_slice(&[0x0F, 0x85]);
    expected.extend_from_slice(&((VANILLA as i32) - 71).to_le_bytes()); // jne vanilla
    expected.extend_from_slice(&[0x58, 0x9D, 0x50, 0x51, 0xB9]);
    expected.extend_from_slice(&BOUNDS.to_le_bytes());
    expected.extend_from_slice(&[
        0x8B, 0x01, 0x89, 0x86, 0x1C, 0x04, 0x00, 0x00, 0x89, 0x86, 0x34, 0x04, 0x00, 0x00,
        0x8B, 0x41, 0x04, 0x89, 0x86, 0x20, 0x04, 0x00, 0x00, 0x8B, 0x41, 0x08,
        0x89, 0x86, 0x24, 0x04, 0x00, 0x00, 0x8B, 0x41, 0x0C, 0x89, 0x86, 0x28, 0x04, 0x00,
        0x00, 0x8B, 0x41, 0x10, 0x89, 0x86, 0x2C, 0x04, 0x00, 0x00, 0x8B, 0x41, 0x14,
        0x89, 0x86, 0x30, 0x04, 0x00, 0x00, 0x59, 0x58, 0xE9,
    ]);
    expected.extend_from_slice(&((COMMON as i32) - 146).to_le_bytes()); // jmp common
    expected.extend_from_slice(&[
        0x58, 0x9D, 0xD9, 0x07, 0xD9, 0x9E, 0x34, 0x04, 0x00, 0x00, 0x83, 0xC4, 0x0C,
    ]);
    assert_eq!(code, expected, "bounds stub byte image");
    assert_eq!(code.len(), 159);
    // Two `pushfd`s (gate + environment-data context callback); each branch pops its own gate pair
    // exactly once and the callback pops its saved EFLAGS.
    assert_eq!(code.iter().filter(|&&b| b == 0x9C).count(), 2);
    assert_eq!(code.iter().filter(|&&b| b == 0x9D).count(), 3);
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
    emit_ecogame_bounds_stub(&mut code, BOUNDS, GATE, SYNC);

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

    let vanilla = 46 + i32::from_le_bytes([code[42], code[43], code[44], code[45]]) as usize;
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
    const IMAGE_BASE: u32 = 0x0040_0000;
    const BOUNDS_SITE: u32 = 0x005F_AFE3;
    const MIP_SITE: u32 = 0x006F_17BB;
    const STOLEN_BOUNDS: &[u8] = &[0x8B, 0x10, 0x89, 0x95, 0x4C, 0x01, 0x00, 0x00];
    const STOLEN_MIP: &[u8] = &[
        0x8B, 0x08, 0x8B, 0x50, 0x04, 0x89, 0x4C, 0x24, 0x2C, 0x89, 0x54, 0x24, 0x1C,
    ];
    const FIXTURE: &str = include_str!("fixtures/simcity-10.3.6.0-probe-slices.txt");

    fn hex_bytes(value: &str) -> Vec<u8> {
        assert_eq!(value.len() % 2, 0, "fixture byte string {value}");
        (0..value.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&value[index..index + 2], 16).expect("hex byte"))
            .collect()
    }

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
        let marker = format!("entry {name} ");
        let record = FIXTURE
            .lines()
            .map(str::trim)
            .find(|line| line.starts_with(&marker))
            .unwrap_or_else(|| panic!("missing fixture entry '{name}'"));
        let mut va = 0u32;
        let mut bytes = Vec::new();
        for field in record.split_whitespace() {
            let Some((key, value)) = field.split_once('=') else {
                continue;
            };
            match key {
                "va" => {
                    va = u32::from_str_radix(value.trim_start_matches("0x"), 16)
                        .expect("fixture va")
                }
                "bytes" => bytes = hex_bytes(value),
                _ => {}
            }
        }

        let (rva, prefix) = seam.retail_spec();
        assert_eq!(rva, va - IMAGE_BASE, "{seam}: authored value must be a module-relative RVA");
        assert_eq!(&bytes[..prefix.len()], prefix, "{seam}: prefix drift");
        let start = pair_offset as usize;
        assert_eq!(
            &bytes[start..start + stolen.len()],
            stolen,
            "{seam}: pair-copy window drift"
        );
        assert_eq!(
            rva.wrapping_add(pair_offset).wrapping_add(IMAGE_BASE),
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

/// Drifting one byte of either terrain `MapBounds` reader prefix refuses the whole bootstrap batch
/// closed instead of patching the wrong address.
#[test]
fn map_bounds_terrain_seams_fail_closed_on_a_mismatched_prefix() {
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
        if seam.is_environment_cell() {
            continue;
        }
        let (rva, prefix) = seam.retail_spec();
        let offset = (rva - TEXT_RVA) as usize;
        text[offset..offset + prefix.len()].copy_from_slice(prefix);
    }
    ResolvedRegionSeams::resolve_retail(RETAIL_SIMCITY_EXE_SHA256, &view(&text))
        .expect("the clean catalogue image resolves");

    for seam in [
        RegionSeam::MapBoundsTerrainBoundsStage,
        RegionSeam::MapBoundsTerrainMipStage,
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
    emit_ecogame_grid_stub(&mut eco, 0x1122_3344, GATE, SYNC);
    // pushfd ; push eax ; mov eax,[esi+3D4h] ; mov [city_env],eax ; mov byte [known],1
    assert_eq!(
        &eco[..9],
        &[0x9C, 0x50, 0x8B, 0x86, 0xD4, 0x03, 0x00, 0x00, 0xA3]
    );
    assert_eq!(&eco[9..13], &GATE.city_environment.to_le_bytes());
    assert_eq!(&eco[13..15], &[0xC6, 0x05]);
    assert_eq!(&eco[15..19], &GATE.city_environment_known.to_le_bytes());
    assert_eq!(eco[19], 0x01);
    // Context callback: the instance gate re-evaluates the environment-scoped data cells inside
    // `cEcoGame::InitGame`, preserving the entry EAX/ECX/EDX and EFLAGS across the cdecl call.
    assert_eq!(&eco[20..25], &[0x9C, 0x50, 0x51, 0x52, 0xE8]);
    let callback = 25usize + 4 + i32::from_le_bytes([eco[25], eco[26], eco[27], eco[28]]) as usize;
    assert_eq!(callback, SYNC as usize, "context callback target");
    assert_eq!(&eco[29..33], &[0x5A, 0x59, 0x58, 0x9D]);
    assert_eq!(&eco[40..42], &[0x0F, 0x84]); // je vanilla (rel32)
    let eco_vanilla = 46 + i32::from_le_bytes([eco[42], eco[43], eco[44], eco[45]]) as usize;
    assert_eq!(
        &eco[eco_vanilla..eco_vanilla + 6],
        &[0x58, 0x9D, 0xF3, 0x0F, 0x7E, 0x00]
    ); // pop eax ; popfd ; movq xmm0, [eax]
    assert_eq!(
        &eco[eco.len() - 8..],
        &[0x66, 0x0F, 0xD6, 0x86, 0x4C, 0x04, 0x00, 0x00]
    );
    assert_eq!(eco.len(), 100);

    let mut f0 = Vec::new();
    emit_f0_shift_stub(&mut f0, 0xDEAD_BEEF);
    assert_eq!(f0[0], 0x9C); // pushfd
    assert_eq!(&f0[f0.len() - 4..], &[0x03, 0x4C, 0x24, 0x18]);

    let mut phys = Vec::new();
    emit_physics_face_stub(&mut phys, 0xCAFE_BABE);
    assert_eq!(phys, vec![0x6A, 0x00, 0xFF, 0x35, 0xBE, 0xBA, 0xFE, 0xCA]);

    let mut sw = Vec::new();
    emit_stamp_page_unit_stub(&mut sw, 0x1020_3040, 0x1020_4050, GATE);
    assert_eq!(sw.iter().filter(|&&byte| byte == 0x9C).count(), 1);
    let sw_targets = city_gate_targets(&sw);
    let sw_vanilla = sw_targets[0];
    assert!(
        sw_targets.iter().all(|&target| target == sw_vanilla),
        "every two-level condition must jump to the same vanilla replay"
    );
    assert_eq!(&sw[sw_vanilla..sw_vanilla + 2], &[0x58, 0x9D]);
    assert_eq!(
        &sw[sw_vanilla + 2..],
        &[0xF3, 0x0F, 0x59, 0x15, 0x50, 0x40, 0x20, 0x10]
    );
    // Custom branch: the profile `side_meters` word, not the retail cell.
    assert!(sw[..sw_vanilla].windows(4).any(|w| w == 0x1020_3040u32.to_le_bytes()));
    assert!(!sw[sw_vanilla..].windows(4).any(|w| w == 0x1020_3040u32.to_le_bytes()));

    let mut sh = Vec::new();
    emit_stamp_half_stub(&mut sh, 0x1020_3040, 0x1020_4050, GATE);
    let sh_targets = city_gate_targets(&sh);
    let sh_vanilla = sh_targets[0];
    assert!(sh_targets.iter().all(|&target| target == sh_vanilla));
    assert_eq!(&sh[sh_vanilla..], &[0x58, 0x9D, 0xF3, 0x0F, 0x10, 0x3D, 0x50, 0x40, 0x20, 0x10]);
    assert_eq!(sh.iter().filter(|&&byte| byte == 0x9C).count(), 1);

    let mut sa = Vec::new();
    emit_stamp_align_stub(&mut sa, 0x1020_3040, 0x1020_4050, GATE);
    let sa_targets = city_gate_targets(&sa);
    let sa_vanilla = sa_targets[0];
    assert!(sa_targets.iter().all(|&target| target == sa_vanilla));
    assert_eq!(&sa[sa_vanilla..], &[0x58, 0x9D, 0xD9, 0x05, 0x50, 0x40, 0x20, 0x10]);
    assert_eq!(sa.iter().filter(|&&byte| byte == 0x9C).count(), 1);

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
        // The four mid-function stubs gate on the same predicate, i.e. on the same two levels.
        for site in [
            "StampPageUnit",
            "StampHalf",
            "StampAlignX",
            "StampAlignY",
            "CreatePixelShaderCache",
            "MapBoundsTerrainBoundsStage",
            "MapBoundsTerrainMipStage",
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

/// The environment-scoped data cells have exactly one owner: the patch verifies the live retail
/// pair, then writes only on a real context transition and restores the pair for the region map
/// view or a vanilla city, so a custom city's extents cannot leak across sessions.
#[test]
fn environment_data_cells_fail_closed_and_track_the_city_context() {
    use simoder_d3d9::region_engine::{
        CellWords, CONTROL_EXTENT_CELL_VA, EnvironmentDataPatch, HALF_EXTENT_CELL_VA,
        RETAIL_CONTROL_EXTENT_BITS, RETAIL_HALF_EXTENT_BITS, desired_cells,
    };

    // The verified live anchors: VA 0x00D23738 = 2048.0f and VA 0x00D037FC = 1024.0f.
    assert_eq!(CONTROL_EXTENT_CELL_VA, 0x00D2_3738);
    assert_eq!(HALF_EXTENT_CELL_VA, 0x00D0_37FC);
    assert_eq!(RETAIL_CONTROL_EXTENT_BITS, 2048.0f32.to_bits());
    assert_eq!(RETAIL_HALF_EXTENT_BITS, 1024.0f32.to_bits());

    // A moved cell refuses the whole install; nothing is written.
    for observed in [
        CellWords::from_live(RETAIL_CONTROL_EXTENT_BITS ^ 1, RETAIL_HALF_EXTENT_BITS),
        CellWords::from_live(RETAIL_CONTROL_EXTENT_BITS, RETAIL_HALF_EXTENT_BITS ^ 1),
    ] {
        let error = EnvironmentDataPatch::install(observed).expect_err("must fail closed");
        assert!(error.contains("not retail"), "unexpected error: {error}");
    }

    let mut patch = EnvironmentDataPatch::install(CellWords::retail()).expect("retail cells");
    assert_eq!(patch.applied(), None, "installation must not write by itself");
    let custom = desired_cells(true, 8192.0f32.to_bits(), 4096.0f32.to_bits());
    assert_eq!(custom.control_extent_bits, 8192.0f32.to_bits());
    assert_eq!(custom.half_extent_bits, 4096.0f32.to_bits());

    let mut writes = Vec::new();
    fn record(writes: &mut Vec<CellWords>, words: CellWords) -> Result<(), String> {
        writes.push(words);
        Ok(())
    }
    assert!(patch.sync(custom, &mut |words| record(&mut writes, words)).unwrap());
    assert_eq!(writes, vec![custom], "one transition writes the pair once");
    // The registry sink and the `cEcoGame::InitGame` callback can both request the same sync.
    assert!(!patch.sync(custom, &mut |words| record(&mut writes, words)).unwrap());
    assert_eq!(writes, vec![custom], "a duplicate apply must not write twice");

    // Region map view / vanilla city: the retail pair is written back, never the custom one.
    let vanilla = desired_cells(false, 8192.0f32.to_bits(), 4096.0f32.to_bits());
    assert_eq!(vanilla, CellWords::retail());
    assert!(patch.sync(vanilla, &mut |words| record(&mut writes, words)).unwrap());
    assert_eq!(writes, vec![custom, CellWords::retail()]);
    assert_eq!(patch.applied(), Some(CellWords::retail()));
    assert!(
        !patch
            .restore(&mut |words| record(&mut writes, words))
            .unwrap(),
        "already restored"
    );
    assert_eq!(writes.len(), 2);
}

/// A profile mutation re-publishes the environment-cell target through the registry's single data
/// sink; the two-level predicate keeps a region-map / pre-InitGame context on the retail pair.
#[test]
fn profile_mutations_republish_the_environment_cell_targets() {
    use std::sync::Mutex;
    use simoder_d3d9::region_engine::CellWords;

    static SINK_TARGETS: Mutex<Vec<CellWords>> = Mutex::new(Vec::new());
    fn recording_sink(registry: &RegionEnvironmentRegistry) {
        SINK_TARGETS
            .lock()
            .expect("sink targets")
            .push(registry.environment_cell_target());
    }

    SINK_TARGETS.lock().unwrap().clear();
    let reg = RegionEnvironmentRegistry::new();
    reg.set_data_sync_sink(recording_sink);
    let p8k = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap();

    reg.register_profile("mod.data", u64::from(CITY_ENVIRONMENT), p8k)
        .unwrap();
    assert_eq!(*SINK_TARGETS.lock().unwrap(), vec![CellWords::retail()]);
    reg.activate_environment(u64::from(CITY_ENVIRONMENT));
    // Level one is active but no `cEcoGame::InitGame` published the city context yet.
    assert_eq!(
        *SINK_TARGETS.lock().unwrap(),
        vec![CellWords::retail(), CellWords::retail()]
    );

    publish_city_environment(&reg, CITY_ENVIRONMENT);
    assert_eq!(
        reg.environment_cell_target(),
        CellWords::from_live(8192.0f32.to_bits(), 4096.0f32.to_bits())
    );
    // The region game's own InitGame publishes a different environment; the consumer restores.
    publish_city_environment(&reg, REGION_ENVIRONMENT);
    assert_eq!(reg.environment_cell_target(), CellWords::retail());
    reg.clear_active_environment();
    assert_eq!(
        SINK_TARGETS.lock().unwrap().last().copied(),
        Some(CellWords::retail()),
        "clearing a profile must restore the retail pair"
    );
}

/// The five `StampTheMaps` write-back seams and the two data cells match the checked-in live-image
/// slice: every authored RVA is module-relative, every retail prefix and the emitted vanilla replay
/// are the same bytes, and the cells carry the verified `2048.0f` / `1024.0f` values.
#[test]
fn stamp_write_back_seams_and_cells_match_the_checked_in_live_image_slice() {
    use simoder_d3d9::region_engine::{
        CONTROL_EXTENT_CELL_RVA, CellWords, HALF_EXTENT_CELL_RVA, RETAIL_CONTROL_EXTENT_BITS,
        RETAIL_HALF_EXTENT_BITS,
    };

    const IMAGE_BASE: u32 = 0x0040_0000;
    const FIXTURE: &str = include_str!("fixtures/simcity-10.3.6.0-probe-slices.txt");

    fn hex_bytes(value: &str) -> Vec<u8> {
        (0..value.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&value[index..index + 2], 16).expect("hex byte"))
            .collect()
    }

    fn entry(name: &str) -> (u32, Vec<u8>) {
        let marker = format!("entry {name} ");
        let record = FIXTURE
            .lines()
            .map(str::trim)
            .find(|line| line.starts_with(&marker))
            .unwrap_or_else(|| panic!("missing fixture entry '{name}'"));
        let mut va = 0u32;
        let mut bytes = Vec::new();
        for field in record.split_whitespace() {
            let Some((key, value)) = field.split_once('=') else {
                continue;
            };
            match key {
                "va" => va = u32::from_str_radix(value.trim_start_matches("0x"), 16).unwrap(),
                "bytes" => bytes = hex_bytes(value),
                _ => {}
            }
        }
        (va, bytes)
    }

    for (seam, name) in [
        (RegionSeam::StampPageUnit, "stamppageunit"),
        (RegionSeam::StampHalf, "stamphalf"),
        (RegionSeam::StampAlignX, "stampalignx"),
        (RegionSeam::StampAlignY, "stampaligny"),
    ] {
        let (va, bytes) = entry(name);
        let (rva, prefix) = seam.retail_spec();
        assert_eq!(rva, va - IMAGE_BASE, "{seam}: authored RVA drift");
        assert_eq!(&bytes[..prefix.len()], prefix, "{seam}: prefix drift");

        // The vanilla replay is the exact retail instruction from the fixture; `stamphalf` is the
        // pre-patch stock window recorded in `.analysis/issue31/STATUS.md` (the checked-in live
        // image was captured with the previous engine's imm32 redirect in place).
        let retail_disp = match seam {
            RegionSeam::StampPageUnit | RegionSeam::StampHalf => {
                u32::from_le_bytes(bytes[4..8].try_into().unwrap())
            }
            _ => u32::from_le_bytes(bytes[2..6].try_into().unwrap()),
        };
        let mut emitted = Vec::new();
        match seam {
            RegionSeam::StampPageUnit => {
                emit_stamp_page_unit_stub(&mut emitted, 0x1111_2222, retail_disp, GATE);
            }
            RegionSeam::StampHalf => {
                emit_stamp_half_stub(&mut emitted, 0x1111_2222, retail_disp, GATE);
            }
            _ => {
                emit_stamp_align_stub(&mut emitted, 0x1111_2222, retail_disp, GATE);
            }
        }
        let retail_window = match seam {
            RegionSeam::StampPageUnit | RegionSeam::StampHalf => &bytes[..8],
            _ => &bytes[..6],
        };
        assert_eq!(
            &emitted[emitted.len() - retail_window.len()..],
            retail_window,
            "{seam}: emitted vanilla replay is not the checked-in retail instruction"
        );
    }

    let (control_va, control_bytes) = entry("controlextentcell");
    assert_eq!(control_va - IMAGE_BASE, CONTROL_EXTENT_CELL_RVA);
    assert_eq!(
        u32::from_le_bytes(control_bytes[..4].try_into().unwrap()),
        RETAIL_CONTROL_EXTENT_BITS
    );
    let (half_va, half_bytes) = entry("stamphalfcell");
    assert_eq!(half_va - IMAGE_BASE, HALF_EXTENT_CELL_RVA);
    assert_eq!(
        u32::from_le_bytes(half_bytes[..4].try_into().unwrap()),
        RETAIL_HALF_EXTENT_BITS
    );
    assert_eq!(CellWords::retail().control_extent_bits, RETAIL_CONTROL_EXTENT_BITS);
}

