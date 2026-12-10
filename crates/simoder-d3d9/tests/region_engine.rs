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
        emit_create_pixel_shader_stub, emit_ecogame_bounds_stub, emit_ecogame_grid_stub,
        emit_f0_shift_stub, emit_physics_face_stub, emit_stamp_width_stub,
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
    assert_eq!(resolved.va(RegionSeam::EcoGameGrid), Some(0x005E_8F57));
    assert_eq!(
        resolved.va(RegionSeam::BuildMapBlockingF0Reader),
        Some(0x00BE_FECA)
    );
    assert_eq!(resolved.va(RegionSeam::TerrainSlot658), Some(0x00BF_728A));
    assert_eq!(resolved.va(RegionSeam::CameraConstrainTarget), Some(0x0065_B019));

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
/// gate (`custom_active`, profile-id high half zero, `[esi+0x3D4]` equals the profile low half);
/// a custom branch that pops the gate, writes the six-float `PlayArea` mirror and the stolen
/// `[esi+434h]` store, then jumps to the shared `add esp, 0Ch`; and a vanilla branch that replays
/// the 11 stolen retail bytes. Every jump is `rel32`; both paths are stack-neutral.
#[test]
fn ecogame_bounds_stub_matches_the_exact_expected_byte_image() {
    const BOUNDS: u32 = 0x1122_3344;
    const FLAG: u32 = 0x5566_7788;
    const ENV: u32 = 0x99AA_BBCC;
    /// Byte offset of the vanilla replay branch and of the shared retail cleanup.
    const VANILLA: usize = 121;
    const COMMON: usize = 131;

    let mut code = Vec::new();
    emit_ecogame_bounds_stub(&mut code, BOUNDS, FLAG, ENV);

    let mut expected = vec![0x9C, 0x50, 0x80, 0x3D];
    expected.extend_from_slice(&FLAG.to_le_bytes());
    expected.push(0x00);
    expected.extend_from_slice(&[0x0F, 0x84]);
    expected.extend_from_slice(&((VANILLA as i32) - 15).to_le_bytes()); // je vanilla
    expected.extend_from_slice(&[0x83, 0x3D]);
    expected.extend_from_slice(&ENV.wrapping_add(4).to_le_bytes());
    expected.push(0x00);
    expected.extend_from_slice(&[0x0F, 0x85]);
    expected.extend_from_slice(&((VANILLA as i32) - 28).to_le_bytes()); // jne vanilla
    expected.extend_from_slice(&[0x8B, 0x86, 0xD4, 0x03, 0x00, 0x00]);
    expected.extend_from_slice(&[0x3B, 0x05]);
    expected.extend_from_slice(&ENV.to_le_bytes());
    expected.extend_from_slice(&[0x0F, 0x85]);
    expected.extend_from_slice(&((VANILLA as i32) - 46).to_le_bytes()); // jne vanilla
    expected.extend_from_slice(&[0x58, 0x9D, 0x50, 0x51, 0xB9]);
    expected.extend_from_slice(&BOUNDS.to_le_bytes());
    expected.extend_from_slice(&[
        0x8B, 0x01, 0x89, 0x86, 0x1C, 0x04, 0x00, 0x00, 0x89, 0x86, 0x34, 0x04, 0x00, 0x00,
        0x8B, 0x41, 0x04, 0x89, 0x86, 0x20, 0x04, 0x00, 0x00, 0x8B, 0x41, 0x08,
        0x89, 0x86, 0x24, 0x04, 0x00, 0x00, 0x8B, 0x41, 0x0C, 0x89, 0x86, 0x28, 0x04, 0x00,
        0x00, 0x8B, 0x41, 0x10, 0x89, 0x86, 0x2C, 0x04, 0x00, 0x00, 0x8B, 0x41, 0x14,
        0x89, 0x86, 0x30, 0x04, 0x00, 0x00, 0x59, 0x58, 0xE9,
    ]);
    expected.extend_from_slice(&((COMMON as i32) - 121).to_le_bytes()); // jmp common
    expected.extend_from_slice(&[
        0x58, 0x9D, 0xD9, 0x07, 0xD9, 0x9E, 0x34, 0x04, 0x00, 0x00, 0x83, 0xC4, 0x0C,
    ]);
    assert_eq!(code, expected, "bounds stub byte image");
    assert_eq!(code.len(), 134);
    // One `pushfd`; each branch pops its own gate pair exactly once.
    assert_eq!(code.iter().filter(|&&b| b == 0x9C).count(), 1);
    assert_eq!(code.iter().filter(|&&b| b == 0x9D).count(), 2);
    assert_eq!(code[VANILLA], 0x58);
    assert_eq!(code[COMMON], 0x83);
}

/// The profile payload is read only on the custom branch: the instance gate (`custom_active`, the
/// profile-id high half, and `[esi+0x3D4]` against the profile environment) runs first, and the
/// vanilla replay is the untouched retail window and never references the scalar block.
#[test]
fn ecogame_bounds_stub_gates_the_write_behind_the_custom_flag_and_instance_environment() {
    const BOUNDS: u32 = 0x1122_3344;
    const FLAG: u32 = 0x5566_7788;
    const ENV: u32 = 0x99AA_BBCC;

    let mut code = Vec::new();
    emit_ecogame_bounds_stub(&mut code, BOUNDS, FLAG, ENV);

    // Gate order: pushfd ; push eax ; cmp byte ptr [FLAG], 0.
    assert_eq!(&code[..4], &[0x9C, 0x50, 0x80, 0x3D]);
    assert_eq!(&code[4..8], &FLAG.to_le_bytes());
    // Profile id must fit the 32-bit EGB environment field (high half zero) ...
    let mut high_half = vec![0x83, 0x3D];
    high_half.extend_from_slice(&ENV.wrapping_add(4).to_le_bytes());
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
    compare.extend_from_slice(&ENV.to_le_bytes());
    assert!(
        code.windows(compare.len()).any(|window| window == compare),
        "gate must compare [esi+3D4h] with the profile environment"
    );

    let vanilla = 15 + i32::from_le_bytes([code[11], code[12], code[13], code[14]]) as usize;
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
    emit_ecogame_grid_stub(&mut eco, 0x1122_3344, 0x5566_7788, 0x99AA_BBCC);
    assert_eq!(&eco[..2], &[0x9C, 0x50]); // pushfd ; push eax
    assert_eq!(&eco[9..11], &[0x0F, 0x84]); // je vanilla (rel32)
    let eco_vanilla = 15 + i32::from_le_bytes([eco[11], eco[12], eco[13], eco[14]]) as usize;
    assert_eq!(
        &eco[eco_vanilla..eco_vanilla + 6],
        &[0x58, 0x9D, 0xF3, 0x0F, 0x7E, 0x00]
    ); // pop eax ; popfd ; movq xmm0, [eax]
    assert_eq!(
        &eco[eco.len() - 8..],
        &[0x66, 0x0F, 0xD6, 0x86, 0x4C, 0x04, 0x00, 0x00]
    );

    let mut f0 = Vec::new();
    emit_f0_shift_stub(&mut f0, 0xDEAD_BEEF);
    assert_eq!(f0[0], 0x9C); // pushfd
    assert_eq!(&f0[f0.len() - 4..], &[0x03, 0x4C, 0x24, 0x18]);

    let mut phys = Vec::new();
    emit_physics_face_stub(&mut phys, 0xCAFE_BABE);
    assert_eq!(phys, vec![0x6A, 0x00, 0xFF, 0x35, 0xBE, 0xBA, 0xFE, 0xCA]);

    let mut sw = Vec::new();
    emit_stamp_width_stub(&mut sw, 0x1020_3040, 0x5060_7080);
    assert_eq!(sw[0], 0x9C); // pushfd
    assert_eq!(sw[8], 0x74); // je vanilla
    let sw_je_rel = sw[9] as usize;
    assert_eq!(sw[10 + sw_je_rel], 0x9D); // lands on popfd
    assert_eq!(
        &sw[10 + sw_je_rel + 1..10 + sw_je_rel + 7],
        &[0xF3, 0x0F, 0x5E, 0x44, 0x24, 0x50]
    );

    let mut ps = Vec::new();
    emit_create_pixel_shader_stub(&mut ps, 0x2000_0000, 0x0042_24E0, 0x1000_1234, 0x3000_0000);
    // The flag test must not leak EFLAGS into the retail call.
    assert_eq!(ps[0], 0x9C); // pushfd
    assert_eq!(&ps[1..3], &[0x80, 0x3D]); // cmp byte ptr [flag], 0
    assert_eq!(&ps[3..7], &0x3000_0000u32.to_le_bytes());
    assert_eq!(ps[7], 0x00);
    assert_eq!(ps[8], 0x74); // je vanilla
    let vanilla_branch = 10 + ps[9] as usize;
    assert_eq!(ps[vanilla_branch], 0x9D); // popfd restores entry EFLAGS
    // ECX and EDX are caller-saved across the selector call and must be preserved.
    assert_eq!(&ps[10..12], &[0x51, 0x52]); // push ecx ; push edx
    assert_eq!(&ps[12..16], &[0xFF, 0x74, 0x24, 0x0C]); // push dword ptr [esp+0Ch]
    assert_eq!(ps[16], 0x53); // push ebx (shader_name)
    assert_eq!(ps[17], 0xE8); // call selector
    let sel_target = 0x2000_0000u32
        .wrapping_add(17)
        .wrapping_add(5)
        .wrapping_add(i32::from_le_bytes([ps[18], ps[19], ps[20], ps[21]]) as u32);
    assert_eq!(sel_target, 0x1000_1234);
    assert_eq!(&ps[22..25], &[0x83, 0xC4, 0x08]); // add esp, 8 (cdecl cleanup)
    assert_eq!(&ps[25..29], &[0x89, 0x44, 0x24, 0x0C]); // mov [esp+0Ch], eax
    assert_eq!(&ps[29..32], &[0x5A, 0x59, 0x9D]); // pop edx ; pop ecx ; popfd
    assert_eq!(ps[32], 0xEB); // jmp orig_call
    let orig_call = 34 + ps[33] as usize;
    assert_eq!(orig_call, vanilla_branch + 1);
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
