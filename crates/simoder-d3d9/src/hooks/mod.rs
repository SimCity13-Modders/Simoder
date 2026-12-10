#![forbid(unsafe_code)]

//! Engine hooks layer: seam catalogues, target resolution, the mod-facing registry, and the
//! detour/relocation primitives an installer builds on.
//!
//! One namespace owns the whole hook lifecycle:
//!
//! * [`domains`] — per-domain seam catalogues (the qualified `10.3.6.0` region seams live in
//!   [`domains::region`]); [`seams`] is the legacy re-export alias.
//! * [`spec`] — build-pinned target resolution and the `pinned`/`shifted`/`unknown` policy.
//! * [`relocate`] — prologue relocation into a trampoline; [`detour`] — the exact entry and
//!   trampoline byte images a `Pre`/`Post` installer writes.
//! * [`registry`] — ownership, conflict, limit and lifecycle policy for every hook, including the
//!   loader's own bootstrap patches.
//! * [`global`] — the process-wide registry and its diagnostic observer.
//! * [`types`] — value types and the closed error set.
//!
//! Mechanism stays in the existing primitives: `win32_memory` (the single `VirtualProtect`/W^X
//! owner), `win32_pointer_slot` (slot exchange), and the region-expansion detour table behind
//! [`domains::region`]. A mod cannot reach any of them directly; it registers a descriptor through
//! `api.hooks` and the registry decides.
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

pub mod detour;
pub mod domains;
pub mod global;
pub mod handlers;
pub mod registry;
pub mod relocate;
pub mod relocate_body;
pub mod seams;
pub mod spec;
pub mod stub_emit;
pub mod types;
pub mod x86_length;

pub use {
    detour::{DetourPlan, emit_entry_jump, plan_detour},
    global::{bootstrap_ready, global_hook_registry, mark_bootstrap_ready},
    handlers::{
        NativeReturn, PostVerdict, PrePostInstaller, PreVerdict, SeamAbi, SeamHandler,
        SeamHandlerRegistry,
    },
    registry::{HookInstaller, HookObserver, HookRegistry},
    relocate_body::{BodyRelocError, RelocOp, RelocOpKind, RelocatedBody, relocate_body},
    seams::{PATCHED_SEAMS, RegionSeam, ResolvedRegionSeams},
    spec::{BuildMatcher, InstallKind, ResolvedLocation, ResolvedTarget, TargetError, TargetProfile, TargetSpec, resolve_target},
    stub_emit::{DenyReturn, StubError, emit_override_route_stub, emit_post_stub, emit_pre_stub},
    types::{
        BASE_OWNER_ID, HookDescriptor, HookError, HookId, HookKind, HookOwner, HookRecord,
        HookState, MAX_HOOKS_PER_OWNER,
    },
};

#[cfg(test)]
mod tests;
