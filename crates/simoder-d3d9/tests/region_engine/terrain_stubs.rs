#![forbid(unsafe_code)]

//! UpdatePhysicsMap, terrain height/normal RT side and region-grid scale seams.

use super::*;

/// `UpdatePhysicsMap` (`0x00BEC1B0`) has no city constant of its own: its cell count is the physics
/// height raster side the `TerrainPhysicsFace` site stores, and its two integer strides are
/// `physicsFace / ecoSide` and `controlMap4Cpu.width / physicsFace`. The compiled surface lane
/// mounts `controlMap4Cpu` at `profile.layer_resolutions().control_rt_side` (the policy side, which
/// raises a coarser `controlRtSide` declaration), so the profile validates the exact same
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
            4096,
            8,
        ),
        // `MAX_DERIVED_PHYSICS_FACE = 2048` clamps the `32768 m` derivation: the cell is 16 m.
        (
            CityDimensionProfile::new(32_768, 512, 4096, 2048, 4096).unwrap(),
            8192,
            16,
        ),
    ];
    for (profile, control_map_cpu_side, cell_meters) in cases {
        let side = profile.side_meters();
        let physics = profile.physics_face();
        // The two `idiv` operands at `0x00BEC1D5` and `0x00BEC1F2` must stay positive integers.
        assert_eq!(
            physics % profile.eco_side(),
            0,
            "{side} m: physicsFace % ecoSide"
        );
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

/// Seams 31 & 32 (`TerrainHeightRtSide` / `TerrainNormalRtSide`, H6/H7): verify the paired
/// `cTerrainHeightMap::Init` `push 0x100` seams keep their `+0x58` delta, emit a profile-gated
/// `push [terrain_height_rt_side]` vs retail `push 0x100` replay, and follow
/// `profile.height_rt_side()` (the Vanilla `8 m/px` density, `side / 8` = `f0_side`, so `8 km` is
/// `1024`) while restoring the retail `256` on clear. The F0 field (`f0_side` / `f0_shift`) keeps
/// the same `8 m/px` density.
#[test]
fn terrain_height_and_normal_rt_side_seams_follow_height_rt_side_and_keep_pair_delta() {
    use simoder_d3d9::region_engine::stubs::{
        GateAddresses, TERRAIN_HEIGHT_RT_SIDE_STOLEN_LEN, TERRAIN_RT_SIDE_PAIR_DELTA,
        emit_terrain_rt_side_stub,
    };
    use std::sync::atomic::Ordering;

    let (height_rva, height_prefix) = RegionSeam::TerrainHeightRtSide.retail_spec();
    let (normal_rva, normal_prefix) = RegionSeam::TerrainNormalRtSide.retail_spec();
    assert_eq!(height_rva, 0x0080_8946);
    assert_eq!(normal_rva, 0x0080_899E);
    assert_eq!(normal_rva - height_rva, TERRAIN_RT_SIDE_PAIR_DELTA);
    assert_eq!(
        &height_prefix[..TERRAIN_HEIGHT_RT_SIDE_STOLEN_LEN],
        &[0x68, 0x00, 0x01, 0x00, 0x00]
    );
    assert_eq!(
        &normal_prefix[..TERRAIN_HEIGHT_RT_SIDE_STOLEN_LEN],
        &[0x68, 0x00, 0x01, 0x00, 0x00]
    );

    let reg = RegionEnvironmentRegistry::new();
    assert_eq!(
        reg.active_scalars()
            .terrain_height_rt_side
            .load(Ordering::Acquire),
        256
    );
    // (city side m, f0 side, expected height/normal RTT side, expected f0_shift)
    let cases = [
        (4096u32, 512u32, 512u32, 9u8),
        (8192, 1024, 1024, 10),
        (16_384, 2048, 2048, 11),
        (32_768, 4096, 4096, 12),
    ];
    for (index, (side, f0_side, height_rt_side, f0_shift)) in cases.into_iter().enumerate() {
        let profile = CityDimensionProfile::new(side, 512, f0_side, 1024, 2048).unwrap();
        assert_eq!(profile.f0_side(), f0_side, "{side} m: F0 side stays side/8");
        assert_eq!(
            profile.f0_shift(),
            f0_shift,
            "{side} m: F0 stride unchanged"
        );
        let environment = 0xE11F_2425 + index as u64;
        reg.register_profile("mod.superflat", environment, profile)
            .unwrap();
        reg.activate_environment(environment).unwrap();
        assert_eq!(
            reg.active_scalars()
                .terrain_height_rt_side
                .load(Ordering::Acquire),
            height_rt_side,
            "{side} m: near height/normal RTT side follows the Vanilla 8 m/px density"
        );
        assert_eq!(
            reg.active_scalars().f0_shift.load(Ordering::Acquire),
            f0_shift,
            "{side} m: F0 row stride unchanged"
        );
        reg.clear_active_environment();
        assert_eq!(
            reg.active_scalars()
                .terrain_height_rt_side
                .load(Ordering::Acquire),
            256,
            "{side} m: clear restores the retail 256 anchor"
        );
    }

    let mut code = Vec::new();
    let gate = GateAddresses {
        custom_active: 0x1000_0001,
        environment: 0x1000_0010,
        alternate_environment: 0x1000_0018,
        city_environment: 0x1000_0020,
        city_environment_known: 0x1000_0024,
        render_alias_environment: 0x1000_0028,
        state_environment_adopter: 0,
        instance_reject_log: 0,
        city_reject_log: 0,
    };
    let side_addr = 0x1234_5678;
    emit_terrain_rt_side_stub(&mut code, side_addr, gate);
    assert!(
        code.windows(6)
            .any(|w| w[0..2] == [0xFF, 0x35] && w[2..6] == side_addr.to_le_bytes()),
        "custom branch must push dword ptr [terrain_height_rt_side]"
    );
    assert!(
        code.ends_with(&[0x58, 0x9D, 0x68, 0x00, 0x01, 0x00, 0x00]),
        "vanilla branch must restore EAX/EFLAGS and replay retail push 0x100"
    );
}

/// Seam `TerrainRegionGridScale` (Phase B): the live-verified `cTerrainRegion` LOD grid clamp
/// at RVA `0x007F_BB66` is replaced by a profile-gated stub that scales the region's retail
/// `60`/`40` X/Z cell counts by the renderer preset's terrain-mesh factor (Low 1, Balanced 2,
/// High/Ultra 4) only when a field equals its retail base, then replays the retail clamp `cmp`
/// and returns to `0x007F_BB6D`. A `Low` preset or any non-custom context replays retail.
#[test]
fn terrain_region_grid_scale_seam_follows_the_renderer_preset_and_replays_retail() {
    use simoder_d3d9::region_engine::profile::set_terrain_mesh_scale;
    use simoder_d3d9::region_engine::stubs::{
        TERRAIN_REGION_GRID_SCALE_STOLEN_LEN, emit_terrain_region_grid_scale_stub,
    };
    use simoder_d3d9::region_engine::terrain_mesh::{
        TERRAIN_REGION_BASE_X_CELLS, TERRAIN_REGION_BASE_Z_CELLS,
        TERRAIN_REGION_GRID_EDGE_MAX_VERTICES, TERRAIN_REGION_INDEX16_MAX_VERTICES,
        region_grid_edges, region_grid_fits_index16,
    };
    use simoder_formats::RendererPreset;
    use std::sync::atomic::Ordering;

    let (rva, prefix) = RegionSeam::TerrainRegionGridScale.retail_spec();
    assert_eq!(rva, 0x007F_BB66, "cTerrainRegion region-grid clamp RVA");
    assert_eq!(
        prefix,
        &[0x83, 0xBE, 0x10, 0x51, 0x02, 0x00, 0x06],
        "retail window is `cmp dword ptr [esi+0x25110], 6`"
    );
    assert_eq!(prefix.len(), TERRAIN_REGION_GRID_SCALE_STOLEN_LEN);
    assert!(PATCHED_SEAMS.contains(&RegionSeam::TerrainRegionGridScale));
    assert!(!RegionSeam::TerrainRegionGridScale.is_procedure_entry());

    // Preset-driven factor: Low 1 (retail 61×61/41×41), Balanced 2 (121×121/81×81, ~17 m),
    // High and Ultra 4 (241×241/161×161, ~8.5 m), Custom 2.
    let presets = [
        (RendererPreset::Low, 1u32, (61u32, 41u32)),
        (RendererPreset::Balanced, 2, (121, 81)),
        (RendererPreset::High, 4, (241, 161)),
        (RendererPreset::Ultra, 4, (241, 161)),
        (RendererPreset::Custom, 2, (121, 81)),
    ];
    let scalars = global_region_registry().active_scalars();
    for (preset, factor, edges) in presets {
        set_terrain_mesh_scale(preset.terrain_mesh_scale());
        assert_eq!(
            scalars.terrain_mesh_scale.load(Ordering::Acquire),
            factor,
            "{preset:?}"
        );
        assert_eq!(
            region_grid_edges(factor),
            edges,
            "{preset:?}: LOD0 X/Z edges"
        );
        let (grid_x, grid_z) = edges;
        assert_eq!(grid_x, TERRAIN_REGION_BASE_X_CELLS * factor + 1);
        assert_eq!(grid_z, TERRAIN_REGION_BASE_Z_CELLS * factor + 1);
        assert!(
            grid_x <= TERRAIN_REGION_GRID_EDGE_MAX_VERTICES
                && grid_z <= TERRAIN_REGION_GRID_EDGE_MAX_VERTICES
        );
        assert!(grid_x * grid_x <= TERRAIN_REGION_INDEX16_MAX_VERTICES);
        assert!(grid_z * grid_z <= TERRAIN_REGION_INDEX16_MAX_VERTICES);
        assert!(region_grid_fits_index16(factor));
    }
    // The derived 8 km draw sizes match the live geometry capture (ROUND4): 121×121 = 29,158
    // prims / 14,641 verts; 241×241 = 115,918 prims / 58,081 verts (16-bit index safe).
    // Empirical triangle-strip count from the live capture: 61×61 = 7,378, 121×121 = 29,158,
    // 241×241 = 115,918 (all prims = 2·e² − e − 3).
    let grid_prims = |edge: u32| 2 * edge * edge - edge - 3;
    assert_eq!(grid_prims(61), 7_378);
    assert_eq!(grid_prims(121), 29_158);
    assert_eq!(grid_prims(241), 115_918);
    assert_eq!(121 * 121, 14_641);
    assert_eq!(241 * 241, 58_081);
    // Clamp: an out-of-range factor falls back to 4 (the safe ceiling), never 8.
    set_terrain_mesh_scale(8);
    assert_eq!(scalars.terrain_mesh_scale.load(Ordering::Acquire), 4);
    set_terrain_mesh_scale(2);

    // Emitted stub: profile-level custom gate, factor 2/4 branches, guarded 60/40 compares and
    // the replayed retail clamp `cmp`; no city-context words are read.
    let mut code = Vec::new();
    emit_terrain_region_grid_scale_stub(&mut code, 0x2000_0020u32, GATE);
    assert_eq!(code.len(), 120);
    assert_eq!(&code[0..2], &[0x9C, 0x50], "gate saves EFLAGS/EAX");
    assert_eq!(&code[2..4], &[0x80, 0x3D]);
    assert_eq!(&code[4..8], &GATE.custom_active.to_le_bytes());
    assert_eq!(&code[8..11], &[0x00, 0x74, 100]);
    assert_eq!(&code[11..13], &[0x58, 0x9D], "custom restores EAX/EFLAGS");
    assert_eq!(&code[13..20], &[0x83, 0x3D, 0x20, 0x00, 0x00, 0x20, 0x02]);
    assert_eq!(code[20], 0x74);
    assert_eq!(code[29], 0x75);
    assert_eq!(
        &code[111..113],
        &[0x58, 0x9D],
        "vanilla restores EAX/EFLAGS"
    );
    assert_eq!(
        &code[113..],
        &[0x83, 0xBE, 0x10, 0x51, 0x02, 0x00, 0x06],
        "replayed retail cmp"
    );
    assert_eq!(code.windows(2).filter(|w| *w == [0x58, 0x9D]).count(), 2);
    for city_word in [
        GATE.environment,
        GATE.alternate_environment,
        GATE.city_environment,
        GATE.city_environment_known,
    ] {
        assert_eq!(
            code.windows(4)
                .filter(|w| *w == city_word.to_le_bytes())
                .count(),
            0,
            "the region-grid stub must not read the city context"
        );
    }
}
