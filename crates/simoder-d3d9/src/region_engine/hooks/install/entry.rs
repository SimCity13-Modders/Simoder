//! Loader entry detours and passive load/forest observers for the fixed-base bootstrap.
//!
//! Ten entry seams (the eight `cZoningGrid`/`cTerrainGfx` state owners, the two `cTerrainForest2`/
//! `cTerrainPage` invalidators and the two passive load-result observers) route through the
//! hooks-v2 typed adapter; their trampolines and `ORIG_*` slots are prepared before the W^X seal.

use crate::hooks::seams::{RegionSeam, ResolvedRegionSeams};
use crate::win32_trampoline::TrampolinePage;

use super::super::{
    EndRegionLoadFn, ForestTopDownTexturesFn, ORIG_END_REGION_LOAD, ORIG_FOREST_TOP_DOWN_TEXTURES,
    ORIG_SEND_REGION_LOAD_RESULT, ORIG_TERRAIN_PAGE_UPDATE, ORIG_TERRAIN_SCALE,
    ORIG_ZONING_ADD_OR_UPDATE, ORIG_ZONING_INIT, ORIG_ZONING_PARCEL_QUERY, ORIG_ZONING_POINT_QUERY,
    ORIG_ZONING_POLY_QUERY, ORIG_ZONING_REMOVE_PARCEL, ORIG_ZONING_SHUTDOWN,
    SendRegionLoadResultFn, TerrainPageUpdateFn, TerrainScaleSetterFn,
    ZoningGridAddOrUpdateParcelFn, ZoningGridInitFn, ZoningGridParcelQueryFn,
    ZoningGridPointQueryFn, ZoningGridPolyQueryFn, ZoningGridRemoveParcelFn, ZoningGridShutdownFn,
    hook_terrain_scale_setter, hook_zoning_grid_add_or_update_parcel, hook_zoning_grid_init,
    hook_zoning_grid_parcel_query, hook_zoning_grid_point_query, hook_zoning_grid_poly_query,
    hook_zoning_grid_remove_parcel, hook_zoning_grid_shutdown, observe_end_region_load,
    observe_forest_top_down_textures, observe_send_region_load_result, observe_terrain_page_update,
    prepare_trampoline,
};

use super::{PreparedBootstrap, PreparedEntryDetour};

/// Record one prepared hooks-v2 entry detour for `seam`.
fn push_entry_detour(
    prepared: &mut PreparedBootstrap,
    seams: &ResolvedRegionSeams,
    seam: RegionSeam,
    stolen_len: usize,
    loader_hook: usize,
) -> Result<(), String> {
    let site_va = seams
        .va(seam)
        .ok_or_else(|| format!("missing {seam} seam"))?;
    prepared.entry_detours.push(PreparedEntryDetour {
        seam,
        site_va,
        stolen_len,
        loader_hook,
    });
    Ok(())
}

/// Prepare the twelve entry detours: ten hooks-v2 entry seams plus the two direct-invalidator
/// observers, each with its trampoline and `ORIG_*` slot stored before any `.text` write.
pub(super) fn prepare_entry_detours(
    page: &mut TrampolinePage,
    seams: &ResolvedRegionSeams,
    prepared: &mut PreparedBootstrap,
) -> Result<(), String> {
    let va = |s: RegionSeam| seams.va(s).ok_or_else(|| format!("missing {s} seam"));
    let init_va = va(RegionSeam::ZoningGridInit)?;
    let shutdown_va = va(RegionSeam::ZoningGridShutdown)?;
    let scale_va = va(RegionSeam::TerrainScaleSetter)?;
    let remove_parcel_va = va(RegionSeam::ZoningGridRemoveParcel)?;
    let point_query_va = va(RegionSeam::ZoningGridPointQuery)?;
    let add_or_update_va = va(RegionSeam::ZoningGridAddOrUpdateParcel)?;
    let poly_query_va = va(RegionSeam::ZoningGridPolyQuery)?;
    let parcel_query_va = va(RegionSeam::ZoningGridParcelQuery)?;
    let send_load_result_va = va(RegionSeam::SendRegionLoadResult)?;
    let end_load_va = va(RegionSeam::EndRegionLoad)?;
    let terrain_forest_top_down_va = va(RegionSeam::TerrainForestTopDownTextures)?;
    let terrain_page_update_va = va(RegionSeam::TerrainPageUpdate)?;

    // SAFETY: Every VA, instruction boundary, and operand offset was verified against `10.3.6.0`.
    // All trampolines are prepared and `ORIG_*` stored BEFORE any `.text` site is patched, and
    // the trampoline page is sealed `PAGE_EXECUTE_READ` (W^X) before writing jumps into `.text`.
    unsafe {
        let init_tramp = prepare_trampoline(page, init_va, 6)?;
        let _ = ORIG_ZONING_INIT.set(std::mem::transmute::<usize, ZoningGridInitFn>(init_tramp));

        let shutdown_tramp = prepare_trampoline(page, shutdown_va, 5)?;
        let _ = ORIG_ZONING_SHUTDOWN.set(std::mem::transmute::<usize, ZoningGridShutdownFn>(
            shutdown_tramp,
        ));

        let scale_tramp = prepare_trampoline(page, scale_va, 6)?;
        let _ = ORIG_TERRAIN_SCALE.set(std::mem::transmute::<usize, TerrainScaleSetterFn>(
            scale_tramp,
        ));

        let remove_parcel_tramp = prepare_trampoline(page, remove_parcel_va, 5)?;
        let _ = ORIG_ZONING_REMOVE_PARCEL.set(
            std::mem::transmute::<usize, ZoningGridRemoveParcelFn>(remove_parcel_tramp),
        );

        let point_query_tramp = prepare_trampoline(page, point_query_va, 6)?;
        let _ = ORIG_ZONING_POINT_QUERY.set(std::mem::transmute::<usize, ZoningGridPointQueryFn>(
            point_query_tramp,
        ));

        let add_or_update_tramp = prepare_trampoline(page, add_or_update_va, 6)?;
        let _ = ORIG_ZONING_ADD_OR_UPDATE
            .set(std::mem::transmute::<usize, ZoningGridAddOrUpdateParcelFn>(
                add_or_update_tramp,
            ));

        let poly_query_tramp = prepare_trampoline(page, poly_query_va, 6)?;
        let _ = ORIG_ZONING_POLY_QUERY.set(std::mem::transmute::<usize, ZoningGridPolyQueryFn>(
            poly_query_tramp,
        ));

        let parcel_query_tramp = prepare_trampoline(page, parcel_query_va, 5)?;
        let _ = ORIG_ZONING_PARCEL_QUERY.set(
            std::mem::transmute::<usize, ZoningGridParcelQueryFn>(parcel_query_tramp),
        );

        // Load-result entry detours: trampolines and `ORIG_*` stored before the W^X seal.
        let send_trampoline = prepare_trampoline(page, send_load_result_va, 6)?;
        let _ = ORIG_SEND_REGION_LOAD_RESULT
            .set(std::mem::transmute::<usize, SendRegionLoadResultFn>(
                send_trampoline,
            ));
        let end_trampoline = prepare_trampoline(page, end_load_va, 7)?;
        let _ = ORIG_END_REGION_LOAD.set(std::mem::transmute::<usize, EndRegionLoadFn>(
            end_trampoline,
        ));

        // Forest top-down render-target invalidation: two loader-owned entry detours. Both
        // trampolines are prepared and their `ORIG_*` slots stored before the W^X seal; the
        // six-byte verified prologues are replayed by the trampolines and the Rust observers forward
        // the `__thiscall` receiver and both stack arguments unchanged.
        let forest_trampoline = prepare_trampoline(page, terrain_forest_top_down_va, 6)?;
        let _ = ORIG_FOREST_TOP_DOWN_TEXTURES
            .set(std::mem::transmute::<usize, ForestTopDownTexturesFn>(
                forest_trampoline,
            ));
        let page_update_trampoline = prepare_trampoline(page, terrain_page_update_va, 6)?;
        let _ = ORIG_TERRAIN_PAGE_UPDATE.set(std::mem::transmute::<usize, TerrainPageUpdateFn>(
            page_update_trampoline,
        ));
    }

    for (seam, stolen_len, loader_hook) in [
        (
            RegionSeam::ZoningGridInit,
            6,
            hook_zoning_grid_init as *const () as usize,
        ),
        (
            RegionSeam::ZoningGridShutdown,
            5,
            hook_zoning_grid_shutdown as *const () as usize,
        ),
        (
            RegionSeam::TerrainScaleSetter,
            6,
            hook_terrain_scale_setter as *const () as usize,
        ),
        (
            RegionSeam::ZoningGridRemoveParcel,
            5,
            hook_zoning_grid_remove_parcel as *const () as usize,
        ),
        (
            RegionSeam::ZoningGridPointQuery,
            6,
            hook_zoning_grid_point_query as *const () as usize,
        ),
        (
            RegionSeam::ZoningGridAddOrUpdateParcel,
            6,
            hook_zoning_grid_add_or_update_parcel as *const () as usize,
        ),
        (
            RegionSeam::ZoningGridPolyQuery,
            6,
            hook_zoning_grid_poly_query as *const () as usize,
        ),
        (
            RegionSeam::ZoningGridParcelQuery,
            5,
            hook_zoning_grid_parcel_query as *const () as usize,
        ),
        (
            RegionSeam::SendRegionLoadResult,
            6,
            observe_send_region_load_result as *const () as usize,
        ),
        (
            RegionSeam::EndRegionLoad,
            7,
            observe_end_region_load as *const () as usize,
        ),
    ] {
        push_entry_detour(prepared, seams, seam, stolen_len, loader_hook)?;
    }
    // Direct invalidation observers: the two passive release-path detours that keep the per-page
    // forest render target in sync and clear one `EcoMapUpdate` after every `Create`.
    prepared.push_stub(
        terrain_forest_top_down_va,
        6,
        observe_forest_top_down_textures as *const () as usize,
    );
    prepared.push_stub(
        terrain_page_update_va,
        6,
        observe_terrain_page_update as *const () as usize,
    );
    Ok(())
}
