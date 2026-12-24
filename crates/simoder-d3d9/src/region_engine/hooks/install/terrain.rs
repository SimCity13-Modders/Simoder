//! Gated EcoGame, terrain, stamp and collision mid-function stubs for the fixed-base bootstrap.
//!
//! Every stub below is prepared on the shared trampoline page before the W^X seal. Each reads one
//! process-owned scalar or gate address, so the retail data cells and `.text` constants stay
//! untouched; the matching `E9` detours are written only after the seal.

use crate::hooks::seams::{RegionSeam, ResolvedRegionSeams};
use crate::region_engine::profile::ActiveRegionScalars;
use crate::region_engine::stubs::{
    COLLISION_TERRAIN_BOUNDS_STOLEN_LEN, CONTROL_MAP_RT_SIDE_STOLEN_LEN, CONTROL_MAP_SIDE_TAGS,
    GateAddresses, MAP_BOUNDS_TERRAIN_BOUNDS_PAIR_OFFSET, MAP_BOUNDS_TERRAIN_BOUNDS_STOLEN_LEN,
    MAP_BOUNDS_TERRAIN_MIP_PAIR_OFFSET, MAP_BOUNDS_TERRAIN_MIP_STOLEN_LEN,
    ORIGINAL_HEIGHT_SAMPLER_STOLEN_LEN, TERRAIN_HEIGHT_RT_SIDE_STOLEN_LEN,
    TERRAIN_REGION_GRID_SCALE_STOLEN_LEN, TERRAIN_RT_SIDE_PAIR_DELTA,
    control_map_rt_created_side_slot, emit_collision_terrain_bounds_stub,
    emit_control_map_rt_side_stub, emit_ecogame_bounds_stub, emit_ecogame_grid_stub,
    emit_f0_shift_stub, emit_map_bounds_terrain_bounds_stub, emit_map_bounds_terrain_mip_stub,
    emit_original_height_sampler_stub, emit_physics_face_stub, emit_stamp_align_stub,
    emit_stamp_half_stub, emit_stamp_width_stub, emit_terrain_region_grid_scale_stub,
    emit_terrain_rt_side_stub,
};
use crate::win32_trampoline::TrampolinePage;

use super::super::{original_height_coordinates, prepare_mid_stub};
use super::{PreparedBootstrap, call_rel32_target, read_disp32};

/// Prepare the fourteen gated terrain/zoning stubs and record their patch sites.
pub(super) fn prepare_terrain_stubs(
    page: &mut TrampolinePage,
    seams: &ResolvedRegionSeams,
    scalars: &ActiveRegionScalars,
    gate: GateAddresses,
    prepared: &mut PreparedBootstrap,
) -> Result<(), String> {
    let va = |s: RegionSeam| seams.va(s).ok_or_else(|| format!("missing {s} seam"));

    // Instance gate: `cEcoGame::InitGame` may only take the custom dimensions when the instance
    // is the city game; `cEcoGame::Read` stores the EGB environment at `[this+0x3D4]` before
    // InitGame, so the stub compares it with the active profile id and publishes it as the city
    // context every process-wide site consults.
    let eco_va = va(RegionSeam::EcoGameGrid)?;
    let eco_stub = prepare_mid_stub(page, eco_va, 12, |code| {
        emit_ecogame_grid_stub(code, scalars.eco_side_pair.as_ptr() as u32, gate);
    })?;
    prepared.push_stub(eco_va, 12, eco_stub);

    let bounds_va = va(RegionSeam::EcoGameBounds)?;
    let bounds_stub = prepare_mid_stub(page, bounds_va, 11, |code| {
        emit_ecogame_bounds_stub(code, scalars.play_area_bounds.as_ptr() as u32, gate);
    })?;
    prepared.push_stub(bounds_va, 11, bounds_stub);

    let phys_va = va(RegionSeam::TerrainPhysicsFace)?;
    let phys_stub = prepare_mid_stub(page, phys_va, 7, |code| {
        emit_physics_face_stub(code, (&raw const scalars.physics_face) as u32);
    })?;
    prepared.push_stub(phys_va, 7, phys_stub);

    // Paired `cTerrainHeightMap::Init` height & normal RTT side pushes (`push 0x100` -> the
    // profile's control-map density; the retail `2 km` replay stays `256`).
    let terrain_height_rt_va = va(RegionSeam::TerrainHeightRtSide)?;
    let terrain_normal_rt_va = va(RegionSeam::TerrainNormalRtSide)?;
    if terrain_normal_rt_va.wrapping_sub(terrain_height_rt_va) != TERRAIN_RT_SIDE_PAIR_DELTA {
        return Err(format!(
            "cTerrainHeightMap::Init height/normal RTT pair delta mismatch: height=0x{terrain_height_rt_va:08X}, normal=0x{terrain_normal_rt_va:08X}, expected +0x{TERRAIN_RT_SIDE_PAIR_DELTA:X}"
        ));
    }
    let terrain_rt_side_ptr = (&raw const scalars.terrain_height_rt_side) as u32;
    let terrain_height_rt_stub = prepare_mid_stub(
        page,
        terrain_height_rt_va,
        TERRAIN_HEIGHT_RT_SIDE_STOLEN_LEN,
        |code| {
            emit_terrain_rt_side_stub(code, terrain_rt_side_ptr, gate);
        },
    )?;
    prepared.push_stub(
        terrain_height_rt_va,
        TERRAIN_HEIGHT_RT_SIDE_STOLEN_LEN,
        terrain_height_rt_stub,
    );
    let terrain_normal_rt_stub = prepare_mid_stub(
        page,
        terrain_normal_rt_va,
        TERRAIN_HEIGHT_RT_SIDE_STOLEN_LEN,
        |code| {
            emit_terrain_rt_side_stub(code, terrain_rt_side_ptr, gate);
        },
    )?;
    prepared.push_stub(
        terrain_normal_rt_va,
        TERRAIN_HEIGHT_RT_SIDE_STOLEN_LEN,
        terrain_normal_rt_stub,
    );

    // `controlMapRT` and its control-family siblings (`controlMapRT2`, `controlMap4Cpu`): keep the
    // engine's shared terrain control map at the configured texel density instead of the retail
    // 512 px record size, and scale the stock road-stamp mip chain with the same stub.
    let control_map_rt_va = va(RegionSeam::ControlMapRtSide)?;
    let control_map_rt_stub_va = page.cursor_va() as u32;
    let control_map_rt_stub = prepare_mid_stub(
        page,
        control_map_rt_va,
        CONTROL_MAP_RT_SIDE_STOLEN_LEN,
        |code| {
            emit_control_map_rt_side_stub(
                code,
                control_map_rt_stub_va,
                &CONTROL_MAP_SIDE_TAGS,
                (&raw const scalars.control_map_rt_side) as u32,
                control_map_rt_created_side_slot(),
                (&raw const scalars.control_mip_scale) as u32,
                control_map_rt_va.wrapping_add(CONTROL_MAP_RT_SIDE_STOLEN_LEN as u32),
            );
        },
    )?;
    prepared.push_stub(
        control_map_rt_va,
        CONTROL_MAP_RT_SIDE_STOLEN_LEN,
        control_map_rt_stub,
    );

    // Visible `cTerrainRegion` LOD region-grid cell scaling (Phase B): the clamp block RVA
    // `0x007F_BB66` reads the region's X/Z cell counts and scales them by the renderer preset's
    // terrain-mesh factor for custom cities; Vanilla/menu keep the retail 61×61 grid.
    let terrain_region_grid_scale_va = va(RegionSeam::TerrainRegionGridScale)?;
    let terrain_region_grid_scale_stub = prepare_mid_stub(
        page,
        terrain_region_grid_scale_va,
        TERRAIN_REGION_GRID_SCALE_STOLEN_LEN,
        |code| {
            emit_terrain_region_grid_scale_stub(
                code,
                (&raw const scalars.terrain_mesh_scale) as u32,
                gate,
            );
        },
    )?;
    prepared.push_stub(
        terrain_region_grid_scale_va,
        TERRAIN_REGION_GRID_SCALE_STOLEN_LEN,
        terrain_region_grid_scale_stub,
    );

    // `PointSampleOriginalHeight` row stride: the retail `row << 8` is only the 256-column field.
    // While the two-level city gate holds, the stub selects the profile's `f0_shift`.
    let f0_va = va(RegionSeam::BuildMapBlockingF0Reader)?;
    let f0_stub = prepare_mid_stub(page, f0_va, 7, |code| {
        emit_f0_shift_stub(code, (&raw const scalars.f0_shift) as u32, gate);
    })?;
    prepared.push_stub(f0_va, 7, f0_stub);

    // `PointSampleOriginalHeight` coordinate converter call (`E8 rel32`): the gated stub replaces
    // the retail converter with the authored `f0_side` sampler while every other context calls
    // the retail converter.
    let original_height_va = va(RegionSeam::OriginalHeightSamplerCall)?;
    // SAFETY: The seam catalogue verified `0x007E_FEB9` is a 5-byte `E8 rel32` call instruction.
    let retail_coordinates_va = unsafe { call_rel32_target(original_height_va) };
    let original_height_stub_va = page.cursor_va();
    let original_height_stub = prepare_mid_stub(
        page,
        original_height_va,
        ORIGINAL_HEIGHT_SAMPLER_STOLEN_LEN,
        |code| {
            emit_original_height_sampler_stub(
                code,
                original_height_stub_va as u32,
                retail_coordinates_va,
                original_height_coordinates as *const () as usize as u32,
                gate,
            );
        },
    )?;
    prepared.push_stub(
        original_height_va,
        ORIGINAL_HEIGHT_SAMPLER_STOLEN_LEN,
        original_height_stub,
    );

    // The two terrain `MapBounds` property-pair readers.
    let eco_pair_ptr = scalars.eco_side_pair.as_ptr() as u32;
    let bounds_pair_va = va(RegionSeam::MapBoundsTerrainBoundsStage)?;
    let bounds_pair_site = bounds_pair_va.wrapping_add(MAP_BOUNDS_TERRAIN_BOUNDS_PAIR_OFFSET);
    let bounds_pair_stub = prepare_mid_stub(
        page,
        bounds_pair_site,
        MAP_BOUNDS_TERRAIN_BOUNDS_STOLEN_LEN,
        |code| {
            emit_map_bounds_terrain_bounds_stub(code, eco_pair_ptr, gate);
        },
    )?;
    prepared.push_stub(
        bounds_pair_site,
        MAP_BOUNDS_TERRAIN_BOUNDS_STOLEN_LEN,
        bounds_pair_stub,
    );
    let mip_pair_va = va(RegionSeam::MapBoundsTerrainMipStage)?;
    let mip_pair_site = mip_pair_va.wrapping_add(MAP_BOUNDS_TERRAIN_MIP_PAIR_OFFSET);
    let mip_pair_stub = prepare_mid_stub(
        page,
        mip_pair_site,
        MAP_BOUNDS_TERRAIN_MIP_STOLEN_LEN,
        |code| {
            emit_map_bounds_terrain_mip_stub(code, eco_pair_ptr, gate);
        },
    )?;
    prepared.push_stub(
        mip_pair_site,
        MAP_BOUNDS_TERRAIN_MIP_STOLEN_LEN,
        mip_pair_stub,
    );

    // `cTerrainPage::StampTheMaps` write-back geometry: the destination page rect stays on the
    // fixed `2048 m` lattice; only the source extents and ortho alignments scale with the profile.
    let side_meters_ptr = (&raw const scalars.side_meters_f32_bits) as u32;
    let half_extent_ptr = (&raw const scalars.half_extent_bits) as u32;
    let stamp_half_va = va(RegionSeam::StampHalf)?;
    // SAFETY: The seam catalogue verified the `disp32` at instruction offset 4 of `StampHalf`.
    let stamp_half_disp = unsafe { read_disp32(stamp_half_va, 4) };
    let stamp_half_stub = prepare_mid_stub(page, stamp_half_va, 8, |code| {
        emit_stamp_half_stub(code, half_extent_ptr, stamp_half_disp, gate);
    })?;
    prepared.push_stub(stamp_half_va, 8, stamp_half_stub);
    let stamp_width_va = va(RegionSeam::StampWidth)?;
    let stamp_width_stub = prepare_mid_stub(page, stamp_width_va, 6, |code| {
        emit_stamp_width_stub(
            code,
            (&raw const scalars.stamp_cull_width_bits) as u32,
            gate,
        );
    })?;
    prepared.push_stub(stamp_width_va, 6, stamp_width_stub);
    let stamp_align_x_va = va(RegionSeam::StampAlignX)?;
    // SAFETY: The seam catalogue verified the `disp32` at instruction offset 2 of `StampAlignX`.
    let stamp_align_x_disp = unsafe { read_disp32(stamp_align_x_va, 2) };
    let stamp_align_x_stub = prepare_mid_stub(page, stamp_align_x_va, 6, |code| {
        emit_stamp_align_stub(code, side_meters_ptr, stamp_align_x_disp, gate);
    })?;
    prepared.push_stub(stamp_align_x_va, 6, stamp_align_x_stub);
    let stamp_align_y_va = va(RegionSeam::StampAlignY)?;
    // SAFETY: The seam catalogue verified the `disp32` at instruction offset 2 of `StampAlignY`.
    let stamp_align_y_disp = unsafe { read_disp32(stamp_align_y_va, 2) };
    let stamp_align_y_stub = prepare_mid_stub(page, stamp_align_y_va, 6, |code| {
        emit_stamp_align_stub(code, side_meters_ptr, stamp_align_y_disp, gate);
    })?;
    prepared.push_stub(stamp_align_y_va, 6, stamp_align_y_stub);

    // `cPhysicsWorld::AddTerrain` collision bounds: the profile-level gate widens the horizontal
    // extents to `side_meters / 2`; the vertical z extent and centre stay retail.
    let collision_va = va(RegionSeam::CollisionAddTerrain)?;
    let collision_stub = prepare_mid_stub(
        page,
        collision_va,
        COLLISION_TERRAIN_BOUNDS_STOLEN_LEN,
        |code| {
            emit_collision_terrain_bounds_stub(code, half_extent_ptr, gate);
        },
    )?;
    prepared.push_stub(
        collision_va,
        COLLISION_TERRAIN_BOUNDS_STOLEN_LEN,
        collision_stub,
    );
    Ok(())
}
