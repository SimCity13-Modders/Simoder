#![allow(unsafe_code)]

//! Shared adapter helpers, adapter-address map and base-invoker dispatch for the live x86 layer.

use crate::hooks::frame::HookFrame;
use crate::hooks::targets::{TargetId, ids};
use crate::hooks::value::{HookFault, NativeValue};
use crate::hooks::x86::entry::run_entry_fn;
use crate::hooks::x86::fixed_adapters::{
    adapter_end_region_load, adapter_send_region_load_result, adapter_terrain_scale_setter,
    adapter_zoning_grid_add_or_update_parcel, adapter_zoning_grid_init,
    adapter_zoning_grid_parcel_query, adapter_zoning_grid_point_query,
    adapter_zoning_grid_poly_query, adapter_zoning_grid_remove_parcel,
    adapter_zoning_grid_shutdown, base_from_frame_end_region_load,
    base_from_frame_send_region_load_result, base_from_frame_terrain_scale_setter,
    base_from_frame_zoning_grid_add_or_update_parcel, base_from_frame_zoning_grid_init,
    base_from_frame_zoning_grid_parcel_query, base_from_frame_zoning_grid_point_query,
    base_from_frame_zoning_grid_poly_query, base_from_frame_zoning_grid_remove_parcel,
    base_from_frame_zoning_grid_shutdown,
};
use crate::hooks::x86::free_adapters::{
    adapter_clock_simcity_time_callback, adapter_traffic_entry_lane_choice,
    adapter_update_physics_map, base_from_frame_clock_simcity_time_callback,
    base_from_frame_traffic_entry_lane_choice, base_from_frame_update_physics_map,
    call_dt_update_base_frame,
};

/// Read a declared `u32` argument from the invocation frame.
pub(super) fn frame_u32(frame: &HookFrame, index: usize) -> Result<u32, HookFault> {
    match frame.arg(index)? {
        NativeValue::U32(value) => Ok(value),
        other => Err(HookFault::InvalidArgument(format!(
            "argument {index} of '{}' is not u32 (got {})",
            frame.target.id,
            other.value_type()
        ))),
    }
}

/// Read a declared `f32` argument from the invocation frame.
pub(super) fn frame_f32(frame: &HookFrame, index: usize) -> Result<f32, HookFault> {
    match frame.arg(index)? {
        NativeValue::F32(value) => Ok(value),
        other => Err(HookFault::InvalidArgument(format!(
            "argument {index} of '{}' is not f32 (got {})",
            frame.target.id,
            other.value_type()
        ))),
    }
}

/// Read a declared pointer argument from the invocation frame.
pub(super) fn frame_ptr(frame: &HookFrame, index: usize) -> Result<usize, HookFault> {
    match frame.arg(index)? {
        NativeValue::Ptr(value) => Ok(value),
        other => Err(HookFault::InvalidArgument(format!(
            "argument {index} of '{}' is not a pointer (got {})",
            frame.target.id,
            other.value_type()
        ))),
    }
}

/// Set the body's `EAX:u32` return value.
pub(super) fn set_eax(frame: &mut HookFrame, value: u32) -> Result<(), HookFault> {
    frame.set_body_return(NativeValue::U32(value))
}

/// Set the body's `ST0:f64` return value.
pub(super) fn set_f64(frame: &mut HookFrame, value: f64) -> Result<(), HookFault> {
    frame.set_body_return(NativeValue::F64(value))
}

/// Address of the typed adapter for `target`, when the target is a fixed-base or free entry target
/// with a dedicated adapter. `TrafficDtUpdate` has no entry adapter (its dispatcher lives in
/// `native_vehicle_hook`).
pub(super) fn adapter_va(target: TargetId) -> Option<u32> {
    let function: *const () = match target {
        ids::ZONING_GRID_INIT => adapter_zoning_grid_init as *const (),
        ids::ZONING_GRID_SHUTDOWN => adapter_zoning_grid_shutdown as *const (),
        ids::ZONING_GRID_REMOVE_PARCEL => adapter_zoning_grid_remove_parcel as *const (),
        ids::ZONING_GRID_ADD_OR_UPDATE_PARCEL => {
            adapter_zoning_grid_add_or_update_parcel as *const ()
        }
        ids::ZONING_GRID_POINT_QUERY => adapter_zoning_grid_point_query as *const (),
        ids::ZONING_GRID_POLY_QUERY => adapter_zoning_grid_poly_query as *const (),
        ids::ZONING_GRID_PARCEL_QUERY => adapter_zoning_grid_parcel_query as *const (),
        ids::TERRAIN_SCALE_SETTER => adapter_terrain_scale_setter as *const (),
        ids::SEND_REGION_LOAD_RESULT => adapter_send_region_load_result as *const (),
        ids::END_REGION_LOAD => adapter_end_region_load as *const (),
        ids::UPDATE_PHYSICS_MAP => adapter_update_physics_map as *const (),
        ids::TRAFFIC_ENTRY_LANE_CHOICE => adapter_traffic_entry_lane_choice as *const (),
        ids::CLOCK_SIMCITY_TIME_CALLBACK => adapter_clock_simcity_time_callback as *const (),
        _ => return None,
    };
    Some(function as usize as u32)
}

/// Invoke the loader-owned base body from a fixed-base invocation frame (GetFunction/next/body).
pub(super) fn base_from_frame_fixed(
    target: TargetId,
    frame: &mut HookFrame,
) -> Result<(), HookFault> {
    match target {
        ids::ZONING_GRID_INIT => base_from_frame_zoning_grid_init(frame),
        ids::ZONING_GRID_SHUTDOWN => base_from_frame_zoning_grid_shutdown(frame),
        ids::ZONING_GRID_REMOVE_PARCEL => base_from_frame_zoning_grid_remove_parcel(frame),
        ids::ZONING_GRID_ADD_OR_UPDATE_PARCEL => {
            base_from_frame_zoning_grid_add_or_update_parcel(frame)
        }
        ids::ZONING_GRID_POINT_QUERY => base_from_frame_zoning_grid_point_query(frame),
        ids::ZONING_GRID_POLY_QUERY => base_from_frame_zoning_grid_poly_query(frame),
        ids::ZONING_GRID_PARCEL_QUERY => base_from_frame_zoning_grid_parcel_query(frame),
        ids::TERRAIN_SCALE_SETTER => base_from_frame_terrain_scale_setter(frame),
        ids::SEND_REGION_LOAD_RESULT => base_from_frame_send_region_load_result(frame),
        ids::END_REGION_LOAD => base_from_frame_end_region_load(frame),
        other => Err(HookFault::TargetUnavailable(format!(
            "target '{other}' has no fixed-base loader body"
        ))),
    }
}

/// Invoke the stock trampoline for a free entry target from an invocation frame.
pub(super) fn base_from_frame_free(
    target: TargetId,
    frame: &mut HookFrame,
) -> Result<(), HookFault> {
    match target {
        ids::UPDATE_PHYSICS_MAP => base_from_frame_update_physics_map(frame),
        ids::TRAFFIC_ENTRY_LANE_CHOICE => base_from_frame_traffic_entry_lane_choice(frame),
        ids::CLOCK_SIMCITY_TIME_CALLBACK => base_from_frame_clock_simcity_time_callback(frame),
        other => Err(HookFault::TargetUnavailable(format!(
            "target '{other}' has no free entry stock body"
        ))),
    }
}

/// Invoke the `cTransportVehicle::DtUpdate` base body (native subscribers plus original).
pub(super) fn base_from_frame_traffic_dt_update(frame: &mut HookFrame) -> Result<(), HookFault> {
    call_dt_update_base_frame(frame)
}

/// Dispatch one `cTransportVehicle::DtUpdate` invocation through the chain, if any mod node is
/// published; otherwise run the native base directly. On any frame-construction error the native
/// base still runs so traffic keeps simulating.
pub(super) fn dispatch_traffic_dt_update_frame(this: u32, dt: f32) {
    let registry = crate::hooks::global_hook_registry();
    let target = ids::TRAFFIC_DT_UPDATE;
    if !registry.target_has_mods(target) {
        crate::native_vehicle_hook::call_dt_update_base(this, dt);
        return;
    }
    let args = [NativeValue::F32(dt)];
    match run_entry_fn(
        registry,
        target,
        this as usize,
        &args,
        base_from_frame_traffic_dt_update,
    ) {
        Ok(_) => {}
        Err(_) => crate::native_vehicle_hook::call_dt_update_base(this, dt),
    }
}
