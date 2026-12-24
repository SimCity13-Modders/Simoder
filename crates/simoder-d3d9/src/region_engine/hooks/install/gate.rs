//! FP-preserving callback thunks and the shared gate addresses for the fixed-base bootstrap.
//!
//! All three mid-function Rust callbacks are wrapped in `fxsave`/`fxrstor` thunks so live
//! `XMM0..XMM7`, `MXCSR` and x87 FPU registers inside `cTerrainPage::StampTheMaps` and
//! `cEcoGame::InitGame` are never clobbered across the `cdecl` Rust call.

use std::sync::atomic::Ordering;

use crate::region_engine::gate_log::{log_city_gate_reject, log_instance_gate_reject};
use crate::region_engine::profile::{ActiveRegionScalars, RegionEnvironmentRegistry};
use crate::region_engine::stubs::{
    CITY_GATE_REJECT_LOG_SLOT, FP_PRESERVING_THUNK_LEN, GateAddresses,
    INSTANCE_GATE_REJECT_LOG_SLOT, STATE_ENVIRONMENT_ADOPTER_SLOT, city_gate_reject_log_slot,
    emit_fp_preserving_thunk, instance_gate_reject_log_slot, state_environment_adopter_slot,
};
use crate::win32_trampoline::TrampolinePage;

use super::super::adopt_state_environment_from_state_header;

/// Emit one FP-preserving thunk on `page` that calls `target_va` and return its page address.
fn emit_fp_thunk(page: &mut TrampolinePage, target_va: u32) -> Result<u32, String> {
    let slice = page.alloc_slice(FP_PRESERVING_THUNK_LEN)?;
    let thunk_va = slice as usize as u32;
    let mut code = Vec::with_capacity(FP_PRESERVING_THUNK_LEN);
    emit_fp_preserving_thunk(&mut code, thunk_va, target_va);
    if code.len() != FP_PRESERVING_THUNK_LEN {
        return Err(format!(
            "FP-preserving thunk is {} bytes, expected {FP_PRESERVING_THUNK_LEN}",
            code.len()
        ));
    }
    // SAFETY: `slice` has FP_PRESERVING_THUNK_LEN committed RW bytes in TrampolinePage and
    // `code` has exactly that length.
    unsafe {
        std::ptr::copy_nonoverlapping(code.as_ptr(), slice, code.len());
    }
    Ok(thunk_va)
}

/// Install the callback thunks and return the shared [`GateAddresses`] used by every gated stub.
///
/// The state-environment adopter and both gate-rejection loggers are stored in their process-wide
/// slots before the trampoline page is sealed, so every emitted gate calls a prepared thunk.
pub(super) fn prepare_gate_addresses(
    page: &mut TrampolinePage,
    registry: &RegionEnvironmentRegistry,
    scalars: &ActiveRegionScalars,
) -> Result<GateAddresses, String> {
    let adopter_thunk = emit_fp_thunk(
        page,
        adopt_state_environment_from_state_header as *const () as usize as u32,
    )?;
    let instance_reject_thunk =
        emit_fp_thunk(page, log_instance_gate_reject as *const () as usize as u32)?;
    let city_reject_thunk = emit_fp_thunk(page, log_city_gate_reject as *const () as usize as u32)?;
    STATE_ENVIRONMENT_ADOPTER_SLOT.store(adopter_thunk, Ordering::Release);
    INSTANCE_GATE_REJECT_LOG_SLOT.store(instance_reject_thunk, Ordering::Release);
    CITY_GATE_REJECT_LOG_SLOT.store(city_reject_thunk, Ordering::Release);
    Ok(GateAddresses {
        state_environment_adopter: state_environment_adopter_slot(),
        custom_active: (&raw const *registry.custom_active_flag()) as usize as u32,
        environment: (&raw const scalars.environment_id) as usize as u32,
        alternate_environment: (&raw const scalars.alternate_environment_id) as usize as u32,
        city_environment: (&raw const scalars.city_environment) as usize as u32,
        city_environment_known: (&raw const scalars.city_environment_known) as usize as u32,
        render_alias_environment: (&raw const scalars.render_alias_environment) as usize as u32,
        instance_reject_log: instance_gate_reject_log_slot(),
        city_reject_log: city_gate_reject_log_slot(),
    })
}
