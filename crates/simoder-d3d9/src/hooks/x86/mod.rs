//! Milestone 0b x86 entry dispatchers and target lifecycle.
//!
//! Platform-independent entry helpers live in `entry` (host-testable); the typed `thiscall`/
//! `stdcall`/`cdecl` adapters, the loader-entry handshake and the `TargetInstaller` live in the
//! adapter modules and `installer`, compiled only for the shipped 32-bit Windows target.

#[cfg(any(test, all(windows, target_arch = "x86", not(test))))]
mod entry;

#[cfg(all(windows, target_arch = "x86", not(test)))]
mod adapters;
#[cfg(all(windows, target_arch = "x86", not(test)))]
mod fixed_adapters;
#[cfg(all(windows, target_arch = "x86", not(test)))]
mod free_adapters;
#[cfg(all(windows, target_arch = "x86", not(test)))]
mod installer;

#[cfg(all(windows, target_arch = "x86", not(test)))]
pub(crate) use installer::{
    bootstrap_free_entry_adapters, dispatch_traffic_dt_update, is_seam_ready, live_installer,
    register_base_invokers, shutdown, traffic_dt_update_has_mods, verify_clock_free_entry,
};
#[cfg(all(windows, target_arch = "x86", not(test)))]
pub(crate) use installer::{loader_entry_destination, loader_entry_installed};

#[cfg(test)]
mod host_tests;
