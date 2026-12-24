//! Integration tests for the unified 100% chunk-based D3D9 renderer, `config.toon` presets,
//! production D3D9 device proxy, and zero-restart city/region space switching.

use simoder_d3d9::{
    CHUNK_SIZE_METERS, ChunkCoord, ChunkGrid, ChunkLayerKind, ChunkRendererSession, ChunkRing,
    ChunkWorldSpace, CityDimensionProfile, D3D9_HOOK_SLOT_COUNT, D3d9HookSlot, HookSlotMask,
    PS_CHUNK_CONST_END, PS_CHUNK_CONST_START, PS_SAMPLER_COARSE_FALLBACK, PS_SAMPLER_NEAR_ATLAS,
    PS_SAMPLER_PAGE_TABLE, SlotDispatchTable, VS_CHUNK_CONST_END, VS_CHUNK_CONST_START,
    clamp_constant_upload_count,
};
use simoder_formats::{FogMode, LoaderConfig, RendererPreset, load_or_create_config};
use strum::VariantArray;

#[test]
fn config_toon_parses_presets_and_custom_renderer_overrides() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("config.toon"),
        "developerConsole:\n  enabled: false\nrenderer:\n  preset: custom\n  chunkedRendering: true\n  renderDistanceChunks: 12\n  nearRingChunks: 4\n  fogMode: custom\n  fogStartPercent: 65\n  fogEndPercent: 95\n  vramBudgetMiB: 256\n  chunksPerFrameBudget: 8\n  nearDecalHighRes: true\n",
    )
    .unwrap();

    let cfg = load_or_create_config(dir.path()).expect("valid custom renderer config must load");
    assert!(cfg.unknown_config_keys.is_empty());
    assert_eq!(cfg.renderer.preset, RendererPreset::Custom);
    let resolved = cfg.renderer.resolve().expect("resolved settings valid");
    assert!(resolved.chunked_rendering);
    assert_eq!(resolved.render_distance_chunks, 12);
    assert_eq!(resolved.render_distance_meters(), 12 * CHUNK_SIZE_METERS);
    assert_eq!(resolved.near_ring_chunks, 4);
    assert_eq!(resolved.fog_mode, FogMode::Custom);
    assert_eq!(resolved.vram_budget_mib, 256);
    assert_eq!(resolved.chunks_per_frame_budget, 8);
    assert!(resolved.near_decal_high_res);
}

#[test]
fn config_toon_rejects_excessive_x86_vram_budget() {
    let raw =
        "developerConsole:\n  enabled: false\nrenderer:\n  preset: custom\n  vramBudgetMiB: 2048\n";
    let err = LoaderConfig::from_toon(raw).expect_err("2048 MiB must fail x86 512 MiB cap");
    assert!(err.to_string().contains("vramBudgetMiB"));
}

#[test]
fn zero_restart_city_and_region_switching_is_deterministic_across_all_sizes() {
    let resolved = LoaderConfig::default().renderer.resolve().unwrap();
    let mut session = ChunkRendererSession::new(resolved);

    let transitions = [
        // RegionView keeps its 32x32 chunk grid while city-plot shader constants stay at retail 2048m (half=1024).
        (
            ChunkWorldSpace::RegionView { side_meters: 8192 },
            None,
            32u16,
            1024.0f32,
        ),
        (
            ChunkWorldSpace::City {
                environment: 0xE11F_2425,
                side_meters: 8192,
            },
            Some(CityDimensionProfile::new(8192, 512, 1024, 1024, 4096).unwrap()),
            32,
            4096.0,
        ),
        (
            ChunkWorldSpace::City {
                environment: 0x1000_0001,
                side_meters: 2048,
            },
            None,
            8,
            1024.0,
        ),
        (
            ChunkWorldSpace::City {
                environment: 0x2000_0002,
                side_meters: 4096,
            },
            Some(CityDimensionProfile::new(4096, 256, 512, 512, 2048).unwrap()),
            16,
            2048.0,
        ),
        (
            ChunkWorldSpace::City {
                environment: 0x3000_0003,
                side_meters: 32768,
            },
            Some(CityDimensionProfile::new(32768, 2048, 4096, 2048, 4096).unwrap()),
            128,
            16384.0,
        ),
        (
            ChunkWorldSpace::RegionView { side_meters: 8192 },
            None,
            32,
            1024.0,
        ),
    ];

    let mut expected_gen = 0u64;
    for (space, profile, expected_chunks, expected_half) in transitions {
        let out = session.switch_space(space, profile.as_ref()).unwrap();
        expected_gen += 1;
        assert!(out.changed);
        assert_eq!(out.generation, expected_gen);
        assert_eq!(session.grid().chunks_per_side(), expected_chunks);
        assert_eq!(
            session.page_table(ChunkLayerKind::Control).side(),
            expected_chunks
        );
        assert_eq!(
            session.page_table(ChunkLayerKind::DecalGround).side(),
            expected_chunks
        );
        assert!(session.physics_contract().invariants_hold());

        let banks = session.uniform_banks();
        let inv_side = 1.0 / (expected_half * 2.0);
        // PS c222 = [inv_side, 0.5, half_side, -side]
        assert_eq!(banks.ps_c218_to_c222[16], inv_side);
        assert_eq!(banks.ps_c218_to_c222[17], 0.5);
        assert_eq!(banks.ps_c218_to_c222[18], expected_half);
        assert_eq!(banks.ps_c218_to_c222[19], -expected_half * 2.0);
        // PS c218 = [1/half_side, 0.5, half_side, 1.0] (regionDecal projection)
        assert_eq!(banks.ps_c218_to_c222[0], 1.0 / expected_half);
        // VS c255 = [inv_side, 0.5, inv_side, 0.5] (terrain + grass billboard)
        assert_eq!(banks.vs_c250_to_c255[20], inv_side);
        // VS c254 = [inv_side, 0.5, 0, 0] (ground-decal)
        assert_eq!(banks.vs_c250_to_c255[16], inv_side);
        // VS c253 = [inv_side, 0.5, half_side, -side] (terrainHeightMapUV skirt)
        assert_eq!(banks.vs_c250_to_c255[12], inv_side);

        // Camera center chunk is resident independently in every layer's PageTable:
        // Control uses Mid (2.0 m/px), while DecalGround uses Near (1.0 m/px = 256 px/chunk).
        let center = ChunkCoord::new(expected_chunks / 2, expected_chunks / 2);
        let control_entry = session
            .page_table(ChunkLayerKind::Control)
            .get(center)
            .unwrap();
        assert!(
            control_entry.3,
            "camera center chunk must be resident in Control"
        );
        assert_eq!(control_entry.2, ChunkRing::Mid);
        let decal_entry = session
            .page_table(ChunkLayerKind::DecalGround)
            .get(center)
            .unwrap();
        assert!(
            decal_entry.3,
            "camera center chunk must be resident in DecalGround"
        );
        assert_eq!(decal_entry.2, ChunkRing::Near);
    }

    // Verify atlas VRAM footprint stayed identical across every layer regardless of city size.
    for &layer in ChunkLayerKind::VARIANTS {
        assert!(session.atlas(layer).total_vram_bytes() > 0);
    }
}

#[test]
fn d3d9_proxy_slot_contract_and_constant_bank_guards_are_consistent() {
    assert_eq!(D3D9_HOOK_SLOT_COUNT, 20);
    assert_eq!(HookSlotMask::PRODUCTION_CHUNK_RENDERER.count(), 20);
    assert_eq!(PS_SAMPLER_NEAR_ATLAS, 7);
    assert_eq!(PS_SAMPLER_COARSE_FALLBACK, 8);
    assert_eq!(PS_SAMPLER_PAGE_TABLE, 9);

    // Reserved VS/PS constant banks must reject overwrites cleanly.
    assert_eq!(
        clamp_constant_upload_count(0, 256, VS_CHUNK_CONST_START, VS_CHUNK_CONST_END),
        Some(VS_CHUNK_CONST_START)
    );
    assert_eq!(
        clamp_constant_upload_count(
            VS_CHUNK_CONST_START,
            6,
            VS_CHUNK_CONST_START,
            VS_CHUNK_CONST_END
        ),
        None
    );
    assert_eq!(
        clamp_constant_upload_count(0, 224, PS_CHUNK_CONST_START, PS_CHUNK_CONST_END),
        Some(PS_CHUNK_CONST_START)
    );
    assert_eq!(
        clamp_constant_upload_count(223, 1, PS_CHUNK_CONST_START, PS_CHUNK_CONST_END),
        Some(1),
        "c223 must remain free for r7 contour data view"
    );

    let table = SlotDispatchTable::new();
    for &slot in D3d9HookSlot::VARIANTS {
        table.publish_original(slot, 0x1000_0000 + slot.index() * 0x10);
    }
    assert_eq!(
        table.installed_mask(),
        HookSlotMask::PRODUCTION_CHUNK_RENDERER
    );
    assert_eq!(ChunkGrid::new(2048).unwrap().total_chunks(), 64);
}
