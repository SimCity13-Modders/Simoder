#![forbid(unsafe_code)]

//! Private `cZoningGrid` `Override` consumer (`MiamiCenter/Simoder#48`, tracks `#41`).
//!
//! The last piece of the `Override` path: the region engine owns the game `cZoningGrid` instance and
//! a private one, and redirects the game grid's query calls to the private grid through the emitted
//! routing stubs ([`crate::hooks::stub_emit::emit_override_route_stub`]). [`set_owner`] and
//! [`set_grid`] are called by the code that already captures those instances (the
//! `cZoningGrid::Init` detour and the zoning-grid manager); [`install_overrides`] patches the seams
//! and is fail-soft per seam, so one method the relocator cannot copy never breaks the bootstrap.
//!
//! Activation order matters: install at bootstrap with both slots still zero (the routing stubs then
//! always take the stock path), then let `Init`/the manager fill the slots; from that point a call on
//! the owned grid is redirected to the private one. The final activation must be verified on a live
//! city before it is enabled in the shipping build.

use std::sync::atomic::{AtomicU32, Ordering};

use crate::hooks::seams::RegionSeam;
use crate::win32_detour_install::install_override_hook;

/// Slot holding the game's `cZoningGrid` instance the Override was installed against.
static OWNER_SLOT: AtomicU32 = AtomicU32::new(0);
/// Slot holding the private `cZoningGrid` the owned instance is redirected to.
static GRID_SLOT: AtomicU32 = AtomicU32::new(0);

/// Verified retail method lengths for the `cZoningGrid` seams an `Override` replaces.
///
/// Each length ends exactly on the last `ret imm16` of the method (see `.analysis/abi/FINDINGS.md`);
/// a method that no longer matches fails to relocate and is skipped.
const OVERRIDE_SEAMS: &[(RegionSeam, usize)] = &[
    (RegionSeam::ZoningGridPointQuery, 0x266),
    (RegionSeam::ZoningGridPolyQuery, 0xA3F),
    (RegionSeam::ZoningGridAddOrUpdateParcel, 0xA9C),
    (RegionSeam::ZoningGridParcelQuery, 0x454),
    (RegionSeam::ZoningGridRemoveParcel, 0x6E),
];

/// Address of the owner slot, for the routing stub.
pub fn owner_slot_va() -> u32 {
    &OWNER_SLOT as *const AtomicU32 as usize as u32
}

/// Address of the private-grid slot, for the routing stub.
pub fn grid_slot_va() -> u32 {
    &GRID_SLOT as *const AtomicU32 as usize as u32
}

/// Record `this` — the game `cZoningGrid` — as the instance the Override replaces.
///
/// Called from the `cZoningGrid::Init` detour, which already has the instance in `ECX`.
pub fn set_owner(this: u32) {
    OWNER_SLOT.store(this, Ordering::SeqCst);
}

/// Record the private `cZoningGrid` the owned instance is redirected to.
pub fn set_grid(grid: u32) {
    GRID_SLOT.store(grid, Ordering::SeqCst);
}

/// Install every `cZoningGrid` `Override`, returning the seams that could not be installed.
///
/// Fail-soft: a method whose bytes the relocator cannot copy is reported, not fatal.
pub fn install_overrides() -> Vec<(RegionSeam, String)> {
    let mut failed = Vec::new();
    for &(seam, method_len) in OVERRIDE_SEAMS {
        if let Err(reason) =
            install_override_hook(seam, method_len, owner_slot_va(), grid_slot_va())
        {
            failed.push((seam, reason));
        }
    }
    failed
}
