#![forbid(unsafe_code)]

//! Dimension-profile, raster-policy, environment-registry, zoning-grid, seam-resolver and EcoGame bounds coverage.

use super::*;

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

/// The authored data-raster policy: every family derives its side
/// from the policy density, the retail table is unchanged, and an active custom profile exposes the
/// same table through the registry. Expected sizes come from the policy constants, never from a
/// per-side literal.
#[test]
fn authored_data_rasters_follow_the_resolution_policy() {
    let vanilla = CityDimensionProfile::vanilla().raster_resolutions();
    assert_eq!(
        vanilla.side_px(RasterFamily::TerrainHeight),
        CityDimensionProfile::vanilla().f0_side(),
        "retail height is the F0 tile: no size changes on the vanilla mount"
    );

    for side_meters in [4096_u32, 8192, 16_384, 32_768] {
        let eco = side_meters / AUTHORED_RASTER_METERS_PER_PIXEL / 2;
        let profile = CityDimensionProfile::new(side_meters, eco, side_meters / 8, eco, 2048)
            .expect("profile valid");
        let rasters = profile.raster_resolutions();
        assert_eq!(rasters.side_meters(), side_meters);
        assert_eq!(rasters.policy_version(), RASTER_POLICY_VERSION);
        let expected = side_meters / AUTHORED_RASTER_METERS_PER_PIXEL;
        for family in RasterFamily::ALL {
            assert_eq!(
                rasters.side_px(family),
                expected,
                "{side_meters} m {}",
                family.role()
            );
            assert!(
                rasters.validate(family, expected).is_ok(),
                "the policy accepts its own side"
            );
            assert!(
                rasters.validate(family, expected * 2).is_err(),
                "a resized authored raster is refused, not silently accepted"
            );
        }
        assert_eq!(
            rasters.total_bytes(),
            (expected as u64).pow(2) * rasters.bytes_per_pixel_total() as u64
        );
    }

    // The registry is the "resolved" path: an active custom profile publishes the table and the
    // vanilla fast path publishes nothing to validate.
    let registry = RegionEnvironmentRegistry::new();
    assert!(registry.active_raster_resolutions().is_none());
    let profile = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap();
    registry
        .register_profile("mod::raster-test", 8192, profile)
        .unwrap();
    registry.activate_environment(8192);
    let active = registry
        .active_raster_resolutions()
        .expect("custom profile publishes its raster table");
    assert_eq!(
        active.side_px(RasterFamily::DepositsOil),
        8192 / AUTHORED_RASTER_METERS_PER_PIXEL
    );
    assert!(active.log_line().contains("policy=1"));
}

#[test]
fn environment_registry_enforces_ownership_bounds_and_vanilla_isolation() {
    let reg = RegionEnvironmentRegistry::new();
    assert!(!reg.is_custom_active());
    assert!(reg.active_profile().is_none());

    let p32k = resolved(CityDimensionProfile::new(32_768, 512, 4096, 1024, 4096).unwrap());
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
        reg.active_scalars()
            .environment_id
            .load(std::sync::atomic::Ordering::Acquire),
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
        reg.active_scalars()
            .environment_id
            .load(std::sync::atomic::Ordering::Acquire),
        202,
        "a selected vanilla environment still publishes its id for the gate"
    );

    // Revoking `mod.alpha` removes its active profile and restores vanilla fast-path.
    assert!(reg.activate_environment(101).is_some());
    assert_eq!(reg.unregister_owner_profiles("mod.alpha"), 1);
    assert!(!reg.is_custom_active());
    assert!(reg.get_profile(101).is_none());
    assert_eq!(
        reg.active_scalars()
            .environment_id
            .load(std::sync::atomic::Ordering::Acquire),
        0,
        "clearing the environment must fail the instance gate closed"
    );

    // LMT-16: the registry is dynamic; >64 profiles for one owner and >512 total are accepted.
    for i in 0..96_u64 {
        reg.register_profile("mod.flood", 1000 + i, p32k).unwrap();
    }
    assert_eq!(reg.owner_profiles("mod.flood").len(), 96);
    for owner in 0..8_u64 {
        for i in 0..96_u64 {
            let environment = 10_000 + owner * 1000 + i;
            reg.register_profile(&format!("mod.multi.{owner}"), environment, p32k)
                .unwrap();
        }
    }
    assert!(reg.owner_profiles("mod.multi.7").len() == 96);
    assert!(
        reg.register_profile("mod.after", 99_999, p32k).is_ok(),
        "a ninth owner still registers after >512 total profiles"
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
        assert_eq!(
            grid.world_to_chunk_checked(-16_384.0, -16_384.0),
            Some((0, 0))
        );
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
    for &seam in RegionSeam::VARIANTS
        .iter()
        .filter(|seam| !seam.install_kind().is_slot())
    {
        let (_, prefix) = seam.retail_spec();
        assert!(
            prefix.len() >= 5,
            "{seam} declares a {}-byte prefix, too generic for fail-closed verification",
            prefix.len()
        );
    }
    // A dispatch slot is the one seam whose expected value is another module's ASLR-dependent
    // pointer; it declares no prefix and the installer verifies the live value instead.
    let slot = RegionSeam::D3dxCompileShaderIat;
    assert!(slot.install_kind().is_slot());
    assert_eq!(
        slot.retail_spec(),
        (0x008E_E88C, &[][..]),
        "the IAT slot RVA is verified, the pointer is not a static prefix"
    );
}

/// The two forest top-down invalidation entry seams are prefix-verified against the checked-in
/// live `10.3.6.0` image slice; both are installed loader-owned entry detours that are not
/// mod-hookable procedure seams.
#[test]
fn forest_top_down_invalidation_seams_match_the_checked_in_live_image_slice() {
    for (seam, name, rva, prefix, window_len) in [
        (
            RegionSeam::TerrainForestTopDownTextures,
            "terrainforesttopdowntextures",
            0x007F_FEF0u32,
            &[0x55u8, 0x8B, 0xEC, 0x83, 0xE4, 0xF0][..],
            16usize,
        ),
        (
            RegionSeam::TerrainPageUpdate,
            "terrainpageupdate",
            0x0080_C0C0u32,
            &[0x56u8, 0x8B, 0xF1, 0x8B, 0x46, 0x44][..],
            16usize,
        ),
    ] {
        let record = fixture_entry(name);
        assert_eq!(
            record.va - PROBE_IMAGE_BASE,
            rva,
            "{seam}: authored RVA drift"
        );
        assert_eq!(
            record.bytes.len(),
            window_len,
            "{seam}: fixture window length"
        );
        assert_eq!(
            &record.bytes[..prefix.len()],
            prefix,
            "{seam}: prefix drift"
        );
        assert_eq!(seam.retail_spec(), (rva, prefix));
        assert!(PATCHED_SEAMS.contains(&seam), "{seam}: installed");
        assert!(
            !seam.is_procedure_entry(),
            "{seam}: loader-owned entry detour"
        );
        assert_eq!(
            seam.install_kind(),
            simoder_d3d9::hooks::spec::InstallKind::OperandPatch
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
    for &seam in RegionSeam::VARIANTS
        .iter()
        .filter(|seam| !seam.install_kind().is_slot())
    {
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
    assert_eq!(resolved.len(), 51, "51 verified seams");
    assert_eq!(
        resolved.va(RegionSeam::TerrainHeightRtSide),
        Some(0x0040_0000 + 0x0080_8946),
        "H6 cTerrainHeightMap::Init height RTT push resolves to its verified RVA"
    );
    assert_eq!(
        resolved.va(RegionSeam::TerrainNormalRtSide),
        Some(0x0040_0000 + 0x0080_899E),
        "H7 cTerrainHeightMap::Init normal RTT push resolves to its verified RVA"
    );
    assert_eq!(
        resolved.va(RegionSeam::TerrainRenderScriptInit),
        Some(0x0040_0000 + 0x0080_27C0),
        "the seam-30 initializer resolves to its verified RVA"
    );
    assert_eq!(
        resolved.va(RegionSeam::D3dxCompileShaderIat),
        Some(0x0040_0000 + 0x008E_E88C),
        "the IAT seam resolves to the image-relative slot address; the installer verifies its value"
    );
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
    assert_eq!(
        resolved.va(RegionSeam::CameraConstrainTarget),
        Some(0x0065_B019)
    );
    // The two control-map ortho readers are `.text` seams like every other entry now: their
    // verified prefix is the whole `fld dword ptr [disp32]` instruction.
    assert_eq!(resolved.va(RegionSeam::ControlExtentX), Some(0x0068_24E3));
    assert_eq!(resolved.va(RegionSeam::ControlExtentY), Some(0x0068_2501));
    // The six `cRegionDecals` extent readers are `.text` seams too (`BuildVertexBuffer` at
    // `0x0044_3330`, `SetTransform` at `0x0044_3750`).
    assert_eq!(
        resolved.va(RegionSeam::RegionDecalBoxDepth),
        Some(0x0084_3401)
    );
    assert_eq!(
        resolved.va(RegionSeam::RegionDecalBoxMin),
        Some(0x0084_340C)
    );
    assert_eq!(
        resolved.va(RegionSeam::RegionDecalBoxMax),
        Some(0x0084_3414)
    );
    assert_eq!(
        resolved.va(RegionSeam::RegionDecalTransformOffset),
        Some(0x0084_379A)
    );
    assert_eq!(
        resolved.va(RegionSeam::RegionDecalTransformScale),
        Some(0x0084_38DB)
    );
    assert_eq!(
        resolved.va(RegionSeam::RegionDecalTransformMatrixOffset),
        Some(0x0084_38FB)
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

    let (unchanged, res_vanilla) =
        patch_control_map_renderscript(sample_rs, &CityDimensionProfile::vanilla()).unwrap();
    assert_eq!(unchanged, sample_rs);
    assert_eq!(res_vanilla.dimension_rewrites, 0);
    assert_eq!(res_vanilla.billboard_rewrites, 0);

    let control_4k = CityDimensionProfile::new(8192, 512, 1024, 512, 4096).unwrap();
    let (patched, res_4k) = patch_control_map_renderscript(sample_rs, &control_4k).unwrap();
    assert_eq!(res_4k.dimension_rewrites, 4);
    assert_eq!(res_4k.format_rewrites, 2);
    assert!(patched.contains("controlMap4 4096 4096 R32F 10240"));
    assert!(patched.contains("combinedContourMapRT 512 512 R32F"));
    assert!(patched.contains("shadowMap 1024 1024 D24S8"));

    let words = copy_control_map_ps30_words(4096);
    let inst_count = validate_ps30_token_stream(&words).unwrap();
    assert_eq!(
        inst_count, 34,
        "neutral 4-tap RG-decode body instruction count"
    );

    let (bytes, summary) = copy_control_map_float32_ps30_bytes(4096).unwrap();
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
    assert_eq!(
        play_area_bounds(&CityDimensionProfile::vanilla()),
        retail_box
    );

    let reg = RegionEnvironmentRegistry::new();
    assert!(!reg.is_custom_active());
    assert_eq!(reg.active_scalars().play_area_bounds(), retail_box);

    // A registered and activated vanilla profile keeps the retail fast-path: the `EcoGameBounds`
    // stub's custom branch is gated by `is_custom_active`, so no profile-derived write happens.
    reg.register_profile("__base", 1, CityDimensionProfile::vanilla())
        .unwrap();
    assert_eq!(
        reg.activate_environment(1),
        Some(CityDimensionProfile::vanilla())
    );
    assert!(
        !reg.is_custom_active(),
        "vanilla profile must not enable the custom write"
    );
    assert_eq!(reg.active_scalars().play_area_bounds(), retail_box);

    // A custom profile re-derives the six floats; clearing restores the retail box.
    let p8k = resolved(CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap());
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
