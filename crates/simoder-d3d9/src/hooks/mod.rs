#![forbid(unsafe_code)]

//! Engine hooks layer: seam catalogue, mod-facing registry, and the installer boundary.
//!
//! One namespace owns the whole hook lifecycle:
//!
//! * [`seams`] — the qualified `10.3.6.0` seam catalogue and its fail-closed resolution.
//! * [`registry`] — ownership, conflict, limit and lifecycle policy for every hook, including the
//!   loader's own bootstrap patches.
//! * [`global`] — the process-wide registry and its diagnostic observer.
//! * [`types`] — value types and the closed error set.
//!
//! Mechanism stays in the existing primitives: `win32_pointer_slot` (`VirtualProtect` slot
//! exchange), `win32_hook_util` (module snapshot and bounded reads), and the region-expansion
//! detour table in `region_engine::hooks` (Windows x86 only, so intentionally not a doc link here).
//! A mod cannot reach any of them directly; it registers a descriptor through `api.hooks` and the
//! registry decides.
//!
//! # Fail-closed policy
//!
//! * Only seams qualified in [`RegionSeam`] are accepted; there is no address guessing and no way
//!   to hook an unverified target.
//! * [`types::HookKind::Override`] is refused until the relocation primitive ([#48]) can run an
//!   original body; a mod cannot silently replace a function body today.
//! * One hook per seam. A second registration is a conflict, not a stack, so the effective
//!   behaviour never depends on installation order.
//! * A failed native install rolls the registration back; partial state is never observable.
//!
//! [#48]: https://gitea.local/MiamiCenter/Simoder/issues/48

pub mod global;
pub mod registry;
pub mod relocate;
pub mod seams;
pub mod spec;
pub mod types;
pub mod x86_length;
pub mod domains;

pub use {
    global::{bootstrap_ready, global_hook_registry, mark_bootstrap_ready},
    registry::{HookInstaller, HookObserver, HookRegistry},
    seams::{PATCHED_SEAMS, RegionSeam, ResolvedRegionSeams},
    spec::{BuildMatcher, InstallKind, ResolvedLocation, ResolvedTarget, TargetError, TargetProfile, TargetSpec, resolve_target},
    types::{
        BASE_OWNER_ID, HookDescriptor, HookError, HookId, HookKind, HookOwner, HookRecord,
        HookState, MAX_HOOKS_PER_OWNER,
    },
};

#[cfg(test)]
mod tests;
