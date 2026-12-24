#![allow(unsafe_code)]

//! Typed x86 adapters for the ten loader-owned region entry seams.
//!
//! Each adapter mirrors the row in `entry::ENTRY_ADAPTER_ABIS` and the loader hook signature in
//! `region_engine::hooks`; the loader-owned `E9` detour targets the adapter, and the adapter either
//! fast-paths the loader body (no mod nodes) or runs the v2 chain with the loader body as base.

use crate::hooks::frame::HookFrame;
use crate::hooks::targets::ids;
use crate::hooks::value::{HookFault, NativeValue};
use crate::hooks::x86::adapters::{frame_f32, frame_ptr, frame_u32, set_eax};
use crate::hooks::x86::entry::{entry_return_u32, run_entry_fn};
use crate::hooks::x86::installer::loader_hook_va;

// --- cZoningGrid::Init ---------------------------------------------------------------

/// Call the loader-owned `cZoningGrid::Init` body at `va`.
// SAFETY: `va` must be the active loader-owned entry for this seam, and the caller must pass a live engine receiver plus arguments matching the documented x86 ABI.
unsafe fn call_loader_zoning_grid_init(
    va: u32,
    this: usize,
    min_x: f32,
    min_z: f32,
    max_x: f32,
    max_z: f32,
    chunk_size: f32,
) -> usize {
    let call: unsafe extern "thiscall" fn(usize, f32, f32, f32, f32, f32) -> usize =
        // SAFETY: `va` is the non-zero loader-owned entry address for this seam, resolved by `loader_hook_va`; the transmuted signature matches the target's documented x86 ABI.
        unsafe { std::mem::transmute(va as usize) };
    // SAFETY: `call` was transmuted from the loader-verified entry address and receives the live receiver plus ABI-matching arguments from the caller.
    unsafe { call(this, min_x, min_z, max_x, max_z, chunk_size) }
}

/// Run the loader-owned `cZoningGrid::Init` body from the frame's (possibly mutated) arguments.
pub(super) fn base_from_frame_zoning_grid_init(frame: &mut HookFrame) -> Result<(), HookFault> {
    let va = loader_hook_va(ids::ZONING_GRID_INIT);
    if va == 0 {
        return Err(HookFault::TargetUnavailable(
            "loader base body for 'cZoningGrid.Init' is not active".into(),
        ));
    }
    let min_x = frame_f32(frame, 0)?;
    let min_z = frame_f32(frame, 1)?;
    let max_x = frame_f32(frame, 2)?;
    let max_z = frame_f32(frame, 3)?;
    let chunk_size = frame_f32(frame, 4)?;
    // SAFETY: `va` is the non-zero active loader entry for this seam (checked above), and the receiver/arguments come from the hook frame or the seam's verified ABI.
    let result = unsafe {
        call_loader_zoning_grid_init(va, frame.this, min_x, min_z, max_x, max_z, chunk_size)
    };
    set_eax(frame, result as u32)
}

/// `thiscall` entry adapter for `cZoningGrid::Init(this, f32, f32, f32, f32, f32) -> usize`.
// SAFETY: Entry detour target invoked by the x86 `E9` stub with the seam's `thiscall` ABI and a live engine receiver; the body only reads the hook frame and forwards to the loader body or hook chain.
pub(super) unsafe extern "thiscall" fn adapter_zoning_grid_init(
    this: usize,
    min_x: f32,
    min_z: f32,
    max_x: f32,
    max_z: f32,
    chunk_size: f32,
) -> usize {
    let registry = crate::hooks::global_hook_registry();
    let target = ids::ZONING_GRID_INIT;
    if !registry.target_has_mods(target) {
        let va = loader_hook_va(target);
        if va == 0 {
            return 0;
        }
        // SAFETY: `va` is the non-zero active loader entry for this seam (checked above), and the receiver/arguments come from the hook frame or the seam's verified ABI.
        return unsafe {
            call_loader_zoning_grid_init(va, this, min_x, min_z, max_x, max_z, chunk_size)
        };
    }
    let args = [
        NativeValue::F32(min_x),
        NativeValue::F32(min_z),
        NativeValue::F32(max_x),
        NativeValue::F32(max_z),
        NativeValue::F32(chunk_size),
    ];
    match run_entry_fn(
        registry,
        target,
        this,
        &args,
        base_from_frame_zoning_grid_init,
    ) {
        Ok(outcome) => entry_return_u32(&outcome) as usize,
        Err(_) => {
            let va = loader_hook_va(target);
            if va == 0 {
                0
            } else {
                // SAFETY: `va` is the non-zero active loader entry for this seam (checked above), and the receiver/arguments come from the hook frame or the seam's verified ABI.
                unsafe {
                    call_loader_zoning_grid_init(va, this, min_x, min_z, max_x, max_z, chunk_size)
                }
            }
        }
    }
}

// --- cZoningGrid::Shutdown -----------------------------------------------------------

/// Call the loader-owned `cZoningGrid::Shutdown` body at `va`.
// SAFETY: `va` must be the active loader-owned entry for this seam, and the caller must pass a live engine receiver plus arguments matching the documented x86 ABI.
unsafe fn call_loader_zoning_grid_shutdown(va: u32, this: usize) {
    // SAFETY: `va` is the non-zero loader-owned entry address for this seam, resolved by `loader_hook_va`; the transmuted signature matches the target's documented x86 ABI.
    let call: unsafe extern "thiscall" fn(usize) = unsafe { std::mem::transmute(va as usize) };
    // SAFETY: `call` was transmuted from the loader-verified entry address and receives the live receiver plus ABI-matching arguments from the caller.
    unsafe { call(this) };
}

/// Run the loader-owned `cZoningGrid::Shutdown` body from the frame's receiver.
pub(super) fn base_from_frame_zoning_grid_shutdown(frame: &mut HookFrame) -> Result<(), HookFault> {
    let va = loader_hook_va(ids::ZONING_GRID_SHUTDOWN);
    if va == 0 {
        return Err(HookFault::TargetUnavailable(
            "loader base body for 'cZoningGrid.Shutdown' is not active".into(),
        ));
    }
    // SAFETY: `va` is the non-zero active loader entry for this seam (checked above), and the receiver/arguments come from the hook frame or the seam's verified ABI.
    unsafe { call_loader_zoning_grid_shutdown(va, frame.this) };
    Ok(())
}

/// `thiscall` entry adapter for `cZoningGrid::Shutdown(this)`.
// SAFETY: Entry detour target invoked by the x86 `E9` stub with the seam's `thiscall` ABI and a live engine receiver; the body only reads the hook frame and forwards to the loader body or hook chain.
pub(super) unsafe extern "thiscall" fn adapter_zoning_grid_shutdown(this: usize) {
    let registry = crate::hooks::global_hook_registry();
    let target = ids::ZONING_GRID_SHUTDOWN;
    if !registry.target_has_mods(target) {
        let va = loader_hook_va(target);
        if va != 0 {
            // SAFETY: `va` is the non-zero active loader entry for this seam (checked above), and the receiver/arguments come from the hook frame or the seam's verified ABI.
            unsafe { call_loader_zoning_grid_shutdown(va, this) };
        }
        return;
    }
    match run_entry_fn(
        registry,
        target,
        this,
        &[],
        base_from_frame_zoning_grid_shutdown,
    ) {
        Ok(_) => {}
        Err(_) => {
            let va = loader_hook_va(target);
            if va != 0 {
                // SAFETY: `va` is the non-zero active loader entry for this seam (checked above), and the receiver/arguments come from the hook frame or the seam's verified ABI.
                unsafe { call_loader_zoning_grid_shutdown(va, this) };
            }
        }
    }
}

// --- cZoningGrid::RemoveParcel -------------------------------------------------------

/// Call the loader-owned `cZoningGrid::RemoveParcel` body at `va`.
// SAFETY: `va` must be the active loader-owned entry for this seam, and the caller must pass a live engine receiver plus arguments matching the documented x86 ABI.
unsafe fn call_loader_zoning_grid_remove_parcel(va: u32, this: usize, parcel: usize) {
    let call: unsafe extern "thiscall" fn(usize, usize) =
        // SAFETY: `va` is the non-zero loader-owned entry address for this seam, resolved by `loader_hook_va`; the transmuted signature matches the target's documented x86 ABI.
        unsafe { std::mem::transmute(va as usize) };
    // SAFETY: `call` was transmuted from the loader-verified entry address and receives the live receiver plus ABI-matching arguments from the caller.
    unsafe { call(this, parcel) };
}

/// Run the loader-owned `RemoveParcel` body from the frame's receiver and parcel pointer.
pub(super) fn base_from_frame_zoning_grid_remove_parcel(
    frame: &mut HookFrame,
) -> Result<(), HookFault> {
    let va = loader_hook_va(ids::ZONING_GRID_REMOVE_PARCEL);
    if va == 0 {
        return Err(HookFault::TargetUnavailable(
            "loader base body for 'cZoningGrid.RemoveParcel' is not active".into(),
        ));
    }
    let parcel = frame_ptr(frame, 0)?;
    // SAFETY: `va` is the non-zero active loader entry for this seam (checked above), and the receiver/arguments come from the hook frame or the seam's verified ABI.
    unsafe { call_loader_zoning_grid_remove_parcel(va, frame.this, parcel) };
    Ok(())
}

/// `thiscall` entry adapter for `cZoningGrid::RemoveParcel(this, cLotParcel*)`.
// SAFETY: Entry detour target invoked by the x86 `E9` stub with the seam's `thiscall` ABI and a live engine receiver; the body only reads the hook frame and forwards to the loader body or hook chain.
pub(super) unsafe extern "thiscall" fn adapter_zoning_grid_remove_parcel(
    this: usize,
    parcel: usize,
) {
    let registry = crate::hooks::global_hook_registry();
    let target = ids::ZONING_GRID_REMOVE_PARCEL;
    if !registry.target_has_mods(target) {
        let va = loader_hook_va(target);
        if va != 0 {
            // SAFETY: `va` is the non-zero active loader entry for this seam (checked above), and the receiver/arguments come from the hook frame or the seam's verified ABI.
            unsafe { call_loader_zoning_grid_remove_parcel(va, this, parcel) };
        }
        return;
    }
    let args = [NativeValue::Ptr(parcel)];
    match run_entry_fn(
        registry,
        target,
        this,
        &args,
        base_from_frame_zoning_grid_remove_parcel,
    ) {
        Ok(_) => {}
        Err(_) => {
            let va = loader_hook_va(target);
            if va != 0 {
                // SAFETY: `va` is the non-zero active loader entry for this seam (checked above), and the receiver/arguments come from the hook frame or the seam's verified ABI.
                unsafe { call_loader_zoning_grid_remove_parcel(va, this, parcel) };
            }
        }
    }
}

// --- cZoningGrid::AddOrUpdateParcel --------------------------------------------------

/// Call the loader-owned `cZoningGrid::AddOrUpdateParcel` body at `va`.
// SAFETY: `va` must be the active loader-owned entry for this seam, and the caller must pass a live engine receiver plus arguments matching the documented x86 ABI.
unsafe fn call_loader_zoning_grid_add_or_update_parcel(va: u32, this: usize, parcel: usize) {
    let call: unsafe extern "thiscall" fn(usize, usize) =
        // SAFETY: `va` is the non-zero loader-owned entry address for this seam, resolved by `loader_hook_va`; the transmuted signature matches the target's documented x86 ABI.
        unsafe { std::mem::transmute(va as usize) };
    // SAFETY: `call` was transmuted from the loader-verified entry address and receives the live receiver plus ABI-matching arguments from the caller.
    unsafe { call(this, parcel) };
}

/// Run the loader-owned `AddOrUpdateParcel` body from the frame's receiver and parcel pointer.
pub(super) fn base_from_frame_zoning_grid_add_or_update_parcel(
    frame: &mut HookFrame,
) -> Result<(), HookFault> {
    let va = loader_hook_va(ids::ZONING_GRID_ADD_OR_UPDATE_PARCEL);
    if va == 0 {
        return Err(HookFault::TargetUnavailable(
            "loader base body for 'cZoningGrid.AddOrUpdateParcel' is not active".into(),
        ));
    }
    let parcel = frame_ptr(frame, 0)?;
    // SAFETY: `va` is the non-zero active loader entry for this seam (checked above), and the receiver/arguments come from the hook frame or the seam's verified ABI.
    unsafe { call_loader_zoning_grid_add_or_update_parcel(va, frame.this, parcel) };
    Ok(())
}

/// `thiscall` entry adapter for `cZoningGrid::AddOrUpdateParcel(this, cLotParcel*)`.
// SAFETY: Entry detour target invoked by the x86 `E9` stub with the seam's `thiscall` ABI and a live engine receiver; the body only reads the hook frame and forwards to the loader body or hook chain.
pub(super) unsafe extern "thiscall" fn adapter_zoning_grid_add_or_update_parcel(
    this: usize,
    parcel: usize,
) {
    let registry = crate::hooks::global_hook_registry();
    let target = ids::ZONING_GRID_ADD_OR_UPDATE_PARCEL;
    if !registry.target_has_mods(target) {
        let va = loader_hook_va(target);
        if va != 0 {
            // SAFETY: `va` is the non-zero active loader entry for this seam (checked above), and the receiver/arguments come from the hook frame or the seam's verified ABI.
            unsafe { call_loader_zoning_grid_add_or_update_parcel(va, this, parcel) };
        }
        return;
    }
    let args = [NativeValue::Ptr(parcel)];
    match run_entry_fn(
        registry,
        target,
        this,
        &args,
        base_from_frame_zoning_grid_add_or_update_parcel,
    ) {
        Ok(_) => {}
        Err(_) => {
            let va = loader_hook_va(target);
            if va != 0 {
                // SAFETY: `va` is the non-zero active loader entry for this seam (checked above), and the receiver/arguments come from the hook frame or the seam's verified ABI.
                unsafe { call_loader_zoning_grid_add_or_update_parcel(va, this, parcel) };
            }
        }
    }
}

// --- cZoningGrid::PointQuery ---------------------------------------------------------

/// Call the loader-owned `PointQuery` body at `va`.
// SAFETY: `va` must be the active loader-owned entry for this seam, and the caller must pass a live engine receiver plus arguments matching the documented x86 ABI.
unsafe fn call_loader_zoning_grid_point_query(
    va: u32,
    this: usize,
    point: usize,
    max_results: u32,
    out: usize,
) -> usize {
    let call: unsafe extern "thiscall" fn(usize, usize, usize, usize) -> usize =
        // SAFETY: `va` is the non-zero loader-owned entry address for this seam, resolved by `loader_hook_va`; the transmuted signature matches the target's documented x86 ABI.
        unsafe { std::mem::transmute(va as usize) };
    // SAFETY: `call` was transmuted from the loader-verified entry address and receives the live receiver plus ABI-matching arguments from the caller.
    unsafe { call(this, point, max_results as usize, out) }
}

/// Run the loader-owned `PointQuery` body from the frame's arguments.
pub(super) fn base_from_frame_zoning_grid_point_query(
    frame: &mut HookFrame,
) -> Result<(), HookFault> {
    let va = loader_hook_va(ids::ZONING_GRID_POINT_QUERY);
    if va == 0 {
        return Err(HookFault::TargetUnavailable(
            "loader base body for 'cZoningGrid.PointQuery' is not active".into(),
        ));
    }
    let point = frame_ptr(frame, 0)?;
    let max_results = frame_u32(frame, 1)?;
    let out = frame_ptr(frame, 2)?;
    let result =
        // SAFETY: `va` is the non-zero active loader entry for this seam (checked above), and the receiver/arguments come from the hook frame or the seam's verified ABI.
        unsafe { call_loader_zoning_grid_point_query(va, frame.this, point, max_results, out) };
    set_eax(frame, result as u32)
}

/// `thiscall` entry adapter for `cZoningGrid::PointQuery(this, Vec2*, u32, u32*) -> usize`.
// SAFETY: Entry detour target invoked by the x86 `E9` stub with the seam's `thiscall` ABI and a live engine receiver; the body only reads the hook frame and forwards to the loader body or hook chain.
pub(super) unsafe extern "thiscall" fn adapter_zoning_grid_point_query(
    this: usize,
    point: usize,
    max_results: u32,
    out: usize,
) -> usize {
    let registry = crate::hooks::global_hook_registry();
    let target = ids::ZONING_GRID_POINT_QUERY;
    if !registry.target_has_mods(target) {
        let va = loader_hook_va(target);
        if va == 0 {
            return 0;
        }
        // SAFETY: `va` is the non-zero active loader entry for this seam (checked above), and the receiver/arguments come from the hook frame or the seam's verified ABI.
        return unsafe { call_loader_zoning_grid_point_query(va, this, point, max_results, out) };
    }
    let args = [
        NativeValue::Ptr(point),
        NativeValue::U32(max_results),
        NativeValue::Ptr(out),
    ];
    match run_entry_fn(
        registry,
        target,
        this,
        &args,
        base_from_frame_zoning_grid_point_query,
    ) {
        Ok(outcome) => entry_return_u32(&outcome) as usize,
        Err(_) => {
            let va = loader_hook_va(target);
            if va == 0 {
                0
            } else {
                // SAFETY: `va` is the non-zero active loader entry for this seam (checked above), and the receiver/arguments come from the hook frame or the seam's verified ABI.
                unsafe { call_loader_zoning_grid_point_query(va, this, point, max_results, out) }
            }
        }
    }
}

// --- cZoningGrid::PolyQuery ----------------------------------------------------------

/// Call the loader-owned `PolyQuery` body at `va`.
// SAFETY: `va` must be the active loader-owned entry for this seam, and the caller must pass a live engine receiver plus arguments matching the documented x86 ABI.
unsafe fn call_loader_zoning_grid_poly_query(
    va: u32,
    this: usize,
    points: usize,
    count: u32,
    max_results: u32,
    out: usize,
) -> usize {
    let call: unsafe extern "thiscall" fn(usize, usize, usize, usize, usize) -> usize =
        // SAFETY: `va` is the non-zero loader-owned entry address for this seam, resolved by `loader_hook_va`; the transmuted signature matches the target's documented x86 ABI.
        unsafe { std::mem::transmute(va as usize) };
    // SAFETY: `call` was transmuted from the loader-verified entry address and receives the live receiver plus ABI-matching arguments from the caller.
    unsafe { call(this, points, count as usize, max_results as usize, out) }
}

/// Run the loader-owned `PolyQuery` body from the frame's arguments.
pub(super) fn base_from_frame_zoning_grid_poly_query(
    frame: &mut HookFrame,
) -> Result<(), HookFault> {
    let va = loader_hook_va(ids::ZONING_GRID_POLY_QUERY);
    if va == 0 {
        return Err(HookFault::TargetUnavailable(
            "loader base body for 'cZoningGrid.PolyQuery' is not active".into(),
        ));
    }
    let points = frame_ptr(frame, 0)?;
    let count = frame_u32(frame, 1)?;
    let max_results = frame_u32(frame, 2)?;
    let out = frame_ptr(frame, 3)?;
    // SAFETY: `va` is the non-zero active loader entry for this seam (checked above), and the receiver/arguments come from the hook frame or the seam's verified ABI.
    let result = unsafe {
        call_loader_zoning_grid_poly_query(va, frame.this, points, count, max_results, out)
    };
    set_eax(frame, result as u32)
}

/// `thiscall` entry adapter for `cZoningGrid::PolyQuery(this, Vec2*, u32, u32, u32*) -> usize`.
// SAFETY: Entry detour target invoked by the x86 `E9` stub with the seam's `thiscall` ABI and a live engine receiver; the body only reads the hook frame and forwards to the loader body or hook chain.
pub(super) unsafe extern "thiscall" fn adapter_zoning_grid_poly_query(
    this: usize,
    points: usize,
    count: u32,
    max_results: u32,
    out: usize,
) -> usize {
    let registry = crate::hooks::global_hook_registry();
    let target = ids::ZONING_GRID_POLY_QUERY;
    if !registry.target_has_mods(target) {
        let va = loader_hook_va(target);
        if va == 0 {
            return 0;
        }
        // SAFETY: `va` is the non-zero active loader entry for this seam (checked above), and the receiver/arguments come from the hook frame or the seam's verified ABI.
        return unsafe {
            call_loader_zoning_grid_poly_query(va, this, points, count, max_results, out)
        };
    }
    let args = [
        NativeValue::Ptr(points),
        NativeValue::U32(count),
        NativeValue::U32(max_results),
        NativeValue::Ptr(out),
    ];
    match run_entry_fn(
        registry,
        target,
        this,
        &args,
        base_from_frame_zoning_grid_poly_query,
    ) {
        Ok(outcome) => entry_return_u32(&outcome) as usize,
        Err(_) => {
            let va = loader_hook_va(target);
            if va == 0 {
                0
            } else {
                // SAFETY: `va` is the non-zero active loader entry for this seam (checked above), and the receiver/arguments come from the hook frame or the seam's verified ABI.
                unsafe {
                    call_loader_zoning_grid_poly_query(va, this, points, count, max_results, out)
                }
            }
        }
    }
}

// --- cZoningGrid::ParcelQuery --------------------------------------------------------

/// Call the loader-owned `ParcelQuery` body at `va`.
// SAFETY: `va` must be the active loader-owned entry for this seam, and the caller must pass a live engine receiver plus arguments matching the documented x86 ABI.
unsafe fn call_loader_zoning_grid_parcel_query(
    va: u32,
    this: usize,
    parcel: usize,
    max_results: u32,
    out: usize,
) -> usize {
    let call: unsafe extern "thiscall" fn(usize, usize, usize, usize) -> usize =
        // SAFETY: `va` is the non-zero loader-owned entry address for this seam, resolved by `loader_hook_va`; the transmuted signature matches the target's documented x86 ABI.
        unsafe { std::mem::transmute(va as usize) };
    // SAFETY: `call` was transmuted from the loader-verified entry address and receives the live receiver plus ABI-matching arguments from the caller.
    unsafe { call(this, parcel, max_results as usize, out) }
}

/// Run the loader-owned `ParcelQuery` body from the frame's arguments.
pub(super) fn base_from_frame_zoning_grid_parcel_query(
    frame: &mut HookFrame,
) -> Result<(), HookFault> {
    let va = loader_hook_va(ids::ZONING_GRID_PARCEL_QUERY);
    if va == 0 {
        return Err(HookFault::TargetUnavailable(
            "loader base body for 'cZoningGrid.ParcelQuery' is not active".into(),
        ));
    }
    let parcel = frame_ptr(frame, 0)?;
    let max_results = frame_u32(frame, 1)?;
    let out = frame_ptr(frame, 2)?;
    let result =
        // SAFETY: `va` is the non-zero active loader entry for this seam (checked above), and the receiver/arguments come from the hook frame or the seam's verified ABI.
        unsafe { call_loader_zoning_grid_parcel_query(va, frame.this, parcel, max_results, out) };
    set_eax(frame, result as u32)
}

/// `thiscall` entry adapter for `cZoningGrid::ParcelQuery(this, cLotParcel*, u32, u32*) -> usize`.
// SAFETY: Entry detour target invoked by the x86 `E9` stub with the seam's `thiscall` ABI and a live engine receiver; the body only reads the hook frame and forwards to the loader body or hook chain.
pub(super) unsafe extern "thiscall" fn adapter_zoning_grid_parcel_query(
    this: usize,
    parcel: usize,
    max_results: u32,
    out: usize,
) -> usize {
    let registry = crate::hooks::global_hook_registry();
    let target = ids::ZONING_GRID_PARCEL_QUERY;
    if !registry.target_has_mods(target) {
        let va = loader_hook_va(target);
        if va == 0 {
            return 0;
        }
        // SAFETY: `va` is the non-zero active loader entry for this seam (checked above), and the receiver/arguments come from the hook frame or the seam's verified ABI.
        return unsafe { call_loader_zoning_grid_parcel_query(va, this, parcel, max_results, out) };
    }
    let args = [
        NativeValue::Ptr(parcel),
        NativeValue::U32(max_results),
        NativeValue::Ptr(out),
    ];
    match run_entry_fn(
        registry,
        target,
        this,
        &args,
        base_from_frame_zoning_grid_parcel_query,
    ) {
        Ok(outcome) => entry_return_u32(&outcome) as usize,
        Err(_) => {
            let va = loader_hook_va(target);
            if va == 0 {
                0
            } else {
                // SAFETY: `va` is the non-zero active loader entry for this seam (checked above), and the receiver/arguments come from the hook frame or the seam's verified ABI.
                unsafe { call_loader_zoning_grid_parcel_query(va, this, parcel, max_results, out) }
            }
        }
    }
}

// --- cTerrainGfx::TerrainScaleSetter -------------------------------------------------

/// Call the loader-owned `TerrainScaleSetter` body at `va`.
// SAFETY: `va` must be the active loader-owned entry for this seam, and the caller must pass a live engine receiver plus arguments matching the documented x86 ABI.
unsafe fn call_loader_terrain_scale_setter(va: u32, this: usize, scale: f32) {
    // SAFETY: `va` is the non-zero loader-owned entry address for this seam, resolved by `loader_hook_va`; the transmuted signature matches the target's documented x86 ABI.
    let call: unsafe extern "thiscall" fn(usize, f32) = unsafe { std::mem::transmute(va as usize) };
    // SAFETY: `call` was transmuted from the loader-verified entry address and receives the live receiver plus ABI-matching arguments from the caller.
    unsafe { call(this, scale) };
}

/// Run the loader-owned `TerrainScaleSetter` body from the frame's receiver and (mutated) scale.
pub(super) fn base_from_frame_terrain_scale_setter(frame: &mut HookFrame) -> Result<(), HookFault> {
    let va = loader_hook_va(ids::TERRAIN_SCALE_SETTER);
    if va == 0 {
        return Err(HookFault::TargetUnavailable(
            "loader base body for 'cTerrainGfx.TerrainScaleSetter' is not active".into(),
        ));
    }
    let scale = frame_f32(frame, 0)?;
    // SAFETY: `va` is the non-zero active loader entry for this seam (checked above), and the receiver/arguments come from the hook frame or the seam's verified ABI.
    unsafe { call_loader_terrain_scale_setter(va, frame.this, scale) };
    Ok(())
}

/// `thiscall` entry adapter for `cTerrainGfx::TerrainScaleSetter(this, f32)`.
// SAFETY: Entry detour target invoked by the x86 `E9` stub with the seam's `thiscall` ABI and a live engine receiver; the body only reads the hook frame and forwards to the loader body or hook chain.
pub(super) unsafe extern "thiscall" fn adapter_terrain_scale_setter(this: usize, scale: f32) {
    let registry = crate::hooks::global_hook_registry();
    let target = ids::TERRAIN_SCALE_SETTER;
    if !registry.target_has_mods(target) {
        let va = loader_hook_va(target);
        if va != 0 {
            // SAFETY: `va` is the non-zero active loader entry for this seam (checked above), and the receiver/arguments come from the hook frame or the seam's verified ABI.
            unsafe { call_loader_terrain_scale_setter(va, this, scale) };
        }
        return;
    }
    let args = [NativeValue::F32(scale)];
    match run_entry_fn(
        registry,
        target,
        this,
        &args,
        base_from_frame_terrain_scale_setter,
    ) {
        Ok(_) => {}
        Err(_) => {
            let va = loader_hook_va(target);
            if va != 0 {
                // SAFETY: `va` is the non-zero active loader entry for this seam (checked above), and the receiver/arguments come from the hook frame or the seam's verified ABI.
                unsafe { call_loader_terrain_scale_setter(va, this, scale) };
            }
        }
    }
}

// --- SC::cGameAppMode::SendRegionLoadResult ------------------------------------------

/// Call the loader-owned `SendRegionLoadResult` body at `va`.
// SAFETY: `va` must be the active loader-owned entry for this seam, and the caller must pass a live engine receiver plus arguments matching the documented x86 ABI.
unsafe fn call_loader_send_region_load_result(va: u32, result: u32) -> u32 {
    // SAFETY: `va` is the non-zero loader-owned entry address for this seam, resolved by `loader_hook_va`; the transmuted signature matches the target's documented x86 ABI.
    let call: unsafe extern "stdcall" fn(u32) -> u32 = unsafe { std::mem::transmute(va as usize) };
    // SAFETY: `call` was transmuted from the loader-verified entry address and receives the live receiver plus ABI-matching arguments from the caller.
    unsafe { call(result) }
}

/// Run the loader-owned `SendRegionLoadResult` body from the frame's result argument.
pub(super) fn base_from_frame_send_region_load_result(
    frame: &mut HookFrame,
) -> Result<(), HookFault> {
    let va = loader_hook_va(ids::SEND_REGION_LOAD_RESULT);
    if va == 0 {
        return Err(HookFault::TargetUnavailable(
            "loader base body for 'cGameAppMode.SendRegionLoadResult' is not active".into(),
        ));
    }
    let result = frame_u32(frame, 0)?;
    // SAFETY: `va` is the non-zero active loader entry for this seam (checked above), and the receiver/arguments come from the hook frame or the seam's verified ABI.
    let output = unsafe { call_loader_send_region_load_result(va, result) };
    set_eax(frame, output)
}

/// `stdcall` entry adapter for `cGameAppMode::SendRegionLoadResult(u32) -> u32`.
// SAFETY: Entry detour target invoked by the x86 `E9` stub with the seam's `stdcall` ABI and a live engine receiver; the body only reads the hook frame and forwards to the loader body or hook chain.
pub(super) unsafe extern "stdcall" fn adapter_send_region_load_result(result: u32) -> u32 {
    let registry = crate::hooks::global_hook_registry();
    let target = ids::SEND_REGION_LOAD_RESULT;
    if !registry.target_has_mods(target) {
        let va = loader_hook_va(target);
        if va == 0 {
            return 0;
        }
        // SAFETY: `va` is the non-zero active loader entry for this seam (checked above), and the receiver/arguments come from the hook frame or the seam's verified ABI.
        return unsafe { call_loader_send_region_load_result(va, result) };
    }
    let args = [NativeValue::U32(result)];
    match run_entry_fn(
        registry,
        target,
        0,
        &args,
        base_from_frame_send_region_load_result,
    ) {
        Ok(outcome) => entry_return_u32(&outcome),
        Err(_) => {
            let va = loader_hook_va(target);
            if va == 0 {
                0
            } else {
                // SAFETY: `va` is the non-zero active loader entry for this seam (checked above), and the receiver/arguments come from the hook frame or the seam's verified ABI.
                unsafe { call_loader_send_region_load_result(va, result) }
            }
        }
    }
}

// --- SC::cGameAppMode::EndRegionLoad -------------------------------------------------

/// Call the loader-owned `EndRegionLoad` body at `va`.
// SAFETY: `va` must be the active loader-owned entry for this seam, and the caller must pass a live engine receiver plus arguments matching the documented x86 ABI.
unsafe fn call_loader_end_region_load(va: u32, this: usize, result: u32, flag: u32) -> u32 {
    let call: unsafe extern "thiscall" fn(usize, u32, u32) -> u32 =
        // SAFETY: `va` is the non-zero loader-owned entry address for this seam, resolved by `loader_hook_va`; the transmuted signature matches the target's documented x86 ABI.
        unsafe { std::mem::transmute(va as usize) };
    // SAFETY: `call` was transmuted from the loader-verified entry address and receives the live receiver plus ABI-matching arguments from the caller.
    unsafe { call(this, result, flag) }
}

/// Run the loader-owned `EndRegionLoad` body from the frame's receiver and arguments.
pub(super) fn base_from_frame_end_region_load(frame: &mut HookFrame) -> Result<(), HookFault> {
    let va = loader_hook_va(ids::END_REGION_LOAD);
    if va == 0 {
        return Err(HookFault::TargetUnavailable(
            "loader base body for 'cGameAppMode.EndRegionLoad' is not active".into(),
        ));
    }
    let result = frame_u32(frame, 0)?;
    let flag = frame_u32(frame, 1)?;
    // SAFETY: `va` is the non-zero active loader entry for this seam (checked above), and the receiver/arguments come from the hook frame or the seam's verified ABI.
    let output = unsafe { call_loader_end_region_load(va, frame.this, result, flag) };
    set_eax(frame, output)
}

/// `thiscall` entry adapter for `cGameAppMode::EndRegionLoad(this, u32, u32) -> u32`.
// SAFETY: Entry detour target invoked by the x86 `E9` stub with the seam's `thiscall` ABI and a live engine receiver; the body only reads the hook frame and forwards to the loader body or hook chain.
pub(super) unsafe extern "thiscall" fn adapter_end_region_load(
    this: usize,
    result: u32,
    flag: u32,
) -> u32 {
    let registry = crate::hooks::global_hook_registry();
    let target = ids::END_REGION_LOAD;
    if !registry.target_has_mods(target) {
        let va = loader_hook_va(target);
        if va == 0 {
            return 0;
        }
        // SAFETY: `va` is the non-zero active loader entry for this seam (checked above), and the receiver/arguments come from the hook frame or the seam's verified ABI.
        return unsafe { call_loader_end_region_load(va, this, result, flag) };
    }
    let args = [NativeValue::U32(result), NativeValue::U32(flag)];
    match run_entry_fn(
        registry,
        target,
        this,
        &args,
        base_from_frame_end_region_load,
    ) {
        Ok(outcome) => entry_return_u32(&outcome),
        Err(_) => {
            let va = loader_hook_va(target);
            if va == 0 {
                0
            } else {
                // SAFETY: `va` is the non-zero active loader entry for this seam (checked above), and the receiver/arguments come from the hook frame or the seam's verified ABI.
                unsafe { call_loader_end_region_load(va, this, result, flag) }
            }
        }
    }
}
