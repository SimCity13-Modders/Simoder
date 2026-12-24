#![allow(unsafe_code)]

//! Typed x86 adapters for the hooks-owned free entry seams and the `TrafficDtUpdate` base frame.

use crate::hooks::frame::HookFrame;
use crate::hooks::targets::ids;
use crate::hooks::value::{HookFault, NativeValue};
use crate::hooks::x86::adapters::{frame_f32, frame_ptr, frame_u32, set_eax, set_f64};
use crate::hooks::x86::entry::{entry_return_f64, entry_return_u32, run_entry_fn};
use crate::hooks::x86::installer::stock_trampoline_va;

// --- region.UpdatePhysicsMap ---------------------------------------------------------

/// Call the stock `UpdatePhysicsMap` trampoline at `va`.
// SAFETY: `va` must be the armed stock trampoline address for this seam, and the caller must pass arguments matching the original x86 `cdecl`/`thiscall` signature.
unsafe fn call_stock_update_physics_map(
    va: u32,
    arg0: usize,
    arg1: usize,
    arg2: usize,
    arg3: usize,
    arg4: usize,
    arg5: usize,
) {
    let call: unsafe extern "C" fn(usize, usize, usize, usize, usize, usize) =
        // SAFETY: `va` is the non-zero armed stock trampoline address for this seam; the transmuted signature matches the original x86 calling convention.
        unsafe { std::mem::transmute(va as usize) };
    // SAFETY: `call` was transmuted from the armed stock trampoline and receives the seam's original ABI arguments.
    unsafe { call(arg0, arg1, arg2, arg3, arg4, arg5) };
}

/// Run the stock `UpdatePhysicsMap` body from the frame's six positional pointer arguments.
pub(super) fn base_from_frame_update_physics_map(frame: &mut HookFrame) -> Result<(), HookFault> {
    let va = stock_trampoline_va(ids::UPDATE_PHYSICS_MAP);
    if va == 0 {
        return Err(HookFault::TargetUnavailable(
            "stock trampoline for 'region.UpdatePhysicsMap' is not armed".into(),
        ));
    }
    let args = [
        frame_ptr(frame, 0)?,
        frame_ptr(frame, 1)?,
        frame_ptr(frame, 2)?,
        frame_ptr(frame, 3)?,
        frame_ptr(frame, 4)?,
        frame_ptr(frame, 5)?,
    ];
    // SAFETY: `va` is the non-zero armed stock trampoline for this seam (checked above), and the receiver/arguments match the original x86 ABI.
    unsafe {
        call_stock_update_physics_map(va, args[0], args[1], args[2], args[3], args[4], args[5])
    };
    Ok(())
}

/// `cdecl` entry adapter for `UpdatePhysicsMap(arg0..arg5)`.
///
/// The retail body reads six stack arguments (`[esp+0x44]`..`[esp+0x58]` after its frame) and
/// returns void; the caller cleans the stack. It does not consume `ECX` as a receiver.
// SAFETY: Entry detour target invoked by the x86 `E9` stub with the seam's original `C` ABI; it reads the hook frame and forwards to the stock trampoline or hook chain.
pub(super) unsafe extern "C" fn adapter_update_physics_map(
    arg0: usize,
    arg1: usize,
    arg2: usize,
    arg3: usize,
    arg4: usize,
    arg5: usize,
) {
    let registry = crate::hooks::global_hook_registry();
    let target = ids::UPDATE_PHYSICS_MAP;
    if !registry.target_has_mods(target) {
        let va = stock_trampoline_va(target);
        if va != 0 {
            // SAFETY: `va` is the non-zero armed stock trampoline for this seam (checked above), and the receiver/arguments match the original x86 ABI.
            unsafe { call_stock_update_physics_map(va, arg0, arg1, arg2, arg3, arg4, arg5) };
        }
        return;
    }
    let args = [
        NativeValue::Ptr(arg0),
        NativeValue::Ptr(arg1),
        NativeValue::Ptr(arg2),
        NativeValue::Ptr(arg3),
        NativeValue::Ptr(arg4),
        NativeValue::Ptr(arg5),
    ];
    match run_entry_fn(
        registry,
        target,
        0,
        &args,
        base_from_frame_update_physics_map,
    ) {
        Ok(_) => {}
        Err(_) => {
            let va = stock_trampoline_va(target);
            if va != 0 {
                // SAFETY: `va` is the non-zero armed stock trampoline for this seam (checked above), and the receiver/arguments match the original x86 ABI.
                unsafe { call_stock_update_physics_map(va, arg0, arg1, arg2, arg3, arg4, arg5) };
            }
        }
    }
}

// --- traffic.cTrafficEntryLaneChoice -------------------------------------------------

/// Call the stock `EntryLaneChoice` trampoline at `va`.
// SAFETY: `va` must be the armed stock trampoline address for this seam, and the caller must pass arguments matching the original x86 `cdecl`/`thiscall` signature.
unsafe fn call_stock_traffic_entry_lane_choice(
    va: u32,
    this: usize,
    arg0: u32,
    arg1: u32,
    arg2: u32,
) -> u32 {
    let call: unsafe extern "thiscall" fn(usize, u32, u32, u32) -> u32 =
        // SAFETY: `va` is the non-zero armed stock trampoline address for this seam; the transmuted signature matches the original x86 calling convention.
        unsafe { std::mem::transmute(va as usize) };
    // SAFETY: `call` was transmuted from the armed stock trampoline and receives the seam's original ABI arguments.
    unsafe { call(this, arg0, arg1, arg2) }
}

/// Run the stock `EntryLaneChoice` body from the frame's receiver and arguments.
pub(super) fn base_from_frame_traffic_entry_lane_choice(
    frame: &mut HookFrame,
) -> Result<(), HookFault> {
    let va = stock_trampoline_va(ids::TRAFFIC_ENTRY_LANE_CHOICE);
    if va == 0 {
        return Err(HookFault::TargetUnavailable(
            "stock trampoline for 'trafficEntryLaneChoice' is not armed".into(),
        ));
    }
    let arg0 = frame_u32(frame, 0)?;
    let arg1 = frame_u32(frame, 1)?;
    let arg2 = frame_u32(frame, 2)?;
    // SAFETY: `va` is the non-zero armed stock trampoline for this seam (checked above), and the receiver/arguments match the original x86 ABI.
    let result = unsafe { call_stock_traffic_entry_lane_choice(va, frame.this, arg0, arg1, arg2) };
    set_eax(frame, result)
}

/// `thiscall` entry adapter for `EntryLaneChoice(this, u32, u32, u32) -> u32`.
// SAFETY: Entry detour target invoked by the x86 `E9` stub with the seam's original `thiscall` ABI; it reads the hook frame and forwards to the stock trampoline or hook chain.
pub(super) unsafe extern "thiscall" fn adapter_traffic_entry_lane_choice(
    this: usize,
    arg0: u32,
    arg1: u32,
    arg2: u32,
) -> u32 {
    let registry = crate::hooks::global_hook_registry();
    let target = ids::TRAFFIC_ENTRY_LANE_CHOICE;
    if !registry.target_has_mods(target) {
        let va = stock_trampoline_va(target);
        if va == 0 {
            return 0;
        }
        // SAFETY: `va` is the non-zero armed stock trampoline for this seam (checked above), and the receiver/arguments match the original x86 ABI.
        return unsafe { call_stock_traffic_entry_lane_choice(va, this, arg0, arg1, arg2) };
    }
    let args = [
        NativeValue::U32(arg0),
        NativeValue::U32(arg1),
        NativeValue::U32(arg2),
    ];
    match run_entry_fn(
        registry,
        target,
        this,
        &args,
        base_from_frame_traffic_entry_lane_choice,
    ) {
        Ok(outcome) => entry_return_u32(&outcome),
        Err(_) => {
            let va = stock_trampoline_va(target);
            if va == 0 {
                0
            } else {
                // SAFETY: `va` is the non-zero armed stock trampoline for this seam (checked above), and the receiver/arguments match the original x86 ABI.
                unsafe { call_stock_traffic_entry_lane_choice(va, this, arg0, arg1, arg2) }
            }
        }
    }
}

// --- clock.SimCity appTimeCallback ---------------------------------------------------

/// Call the stock `SimCity.exe` `appTimeCallback` trampoline at `va`.
// SAFETY: `va` must be the armed stock trampoline address for this seam, and the caller must pass arguments matching the original x86 `cdecl`/`thiscall` signature.
unsafe fn call_stock_clock_simcity_callback(va: u32) -> f64 {
    // SAFETY: `va` is the non-zero armed stock trampoline address for this seam; the transmuted signature matches the original x86 calling convention.
    let call: unsafe extern "C" fn() -> f64 = unsafe { std::mem::transmute(va as usize) };
    // SAFETY: `call` was transmuted from the armed stock trampoline and receives the seam's original ABI arguments.
    unsafe { call() }
}

/// Run the stock `SimCity` clock callback from the frame (no arguments).
pub(super) fn base_from_frame_clock_simcity_time_callback(
    frame: &mut HookFrame,
) -> Result<(), HookFault> {
    let va = stock_trampoline_va(ids::CLOCK_SIMCITY_TIME_CALLBACK);
    if va == 0 {
        return Err(HookFault::TargetUnavailable(
            "stock trampoline for 'clockSimCityTimeCallback' is not armed".into(),
        ));
    }
    // SAFETY: `va` is the non-zero armed stock trampoline for this seam (checked above), and the receiver/arguments match the original x86 ABI.
    let value = unsafe { call_stock_clock_simcity_callback(va) };
    set_f64(frame, value)
}

/// `cdecl` entry adapter for `SimCity.exe appTimeCallback() -> f64`.
// SAFETY: Entry detour target invoked by the x86 `E9` stub with the seam's original `C` ABI; it reads the hook frame and forwards to the stock trampoline or hook chain.
pub(super) unsafe extern "C" fn adapter_clock_simcity_time_callback() -> f64 {
    let registry = crate::hooks::global_hook_registry();
    let target = ids::CLOCK_SIMCITY_TIME_CALLBACK;
    if !registry.target_has_mods(target) {
        let va = stock_trampoline_va(target);
        if va == 0 {
            return 0.0;
        }
        // SAFETY: `va` is the non-zero armed stock trampoline for this seam (checked above), and the receiver/arguments match the original x86 ABI.
        return unsafe { call_stock_clock_simcity_callback(va) };
    }
    match run_entry_fn(
        registry,
        target,
        0,
        &[],
        base_from_frame_clock_simcity_time_callback,
    ) {
        Ok(outcome) => entry_return_f64(&outcome),
        Err(_) => {
            let va = stock_trampoline_va(target);
            if va == 0 {
                0.0
            } else {
                // SAFETY: `va` is the non-zero armed stock trampoline for this seam (checked above), and the receiver/arguments match the original x86 ABI.
                unsafe { call_stock_clock_simcity_callback(va) }
            }
        }
    }
}

// --- traffic.cTransportVehicle::DtUpdate ---------------------------------------------

/// Run the `cTransportVehicle::DtUpdate` base body (native subscribers plus original).
pub(super) fn call_dt_update_base_frame(frame: &mut HookFrame) -> Result<(), HookFault> {
    let dt = frame_f32(frame, 0)?;
    crate::native_vehicle_hook::call_dt_update_base(frame.this as u32, dt);
    Ok(())
}
