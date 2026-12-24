#![deny(unsafe_code)]

//! Engine hooks layer: seam catalogues, target descriptors, the mod-facing registry, the
//! lock-free invocation chain, and the detour/relocation primitives an installer builds on.
//!
//! One namespace owns the whole hook lifecycle:
//!
//! * [`domains`] — per-domain seam catalogues (qualified `10.3.6.0` / EAWebKit seams);
//!   [`seams`] is the legacy re-export alias.
//! * [`spec`] — build-pinned target resolution and the `pinned`/`shifted`/`unknown` policy.
//! * [`targets`] — mod-facing target descriptors, verified call signatures and base policy.
//! * [`registry`] — owner model, multi-owner target chains, deterministic ordering, generation
//!   takeover, staging, fixed base nodes and native target lifecycle.
//! * [`chain`] — per-target snapshots, per-thread frames, pre/body/post/override dispatch,
//!   GetReturn/GetFunction/next and fail-closed fault isolation.
//! * [`frame`], [`layout`], [`value`] — invocation values, self fields and typed faults.
//! * [`relocate`] / [`detour`] — prologue relocation and detour planning.
//! * [`global`] — the process-wide registry and its diagnostic observer.
//!
//! Mechanism stays in the existing primitives: `win32_memory` (the single `VirtualProtect`/W^X
//! owner), `win32_pointer_slot` (slot exchange), `win32_trampoline` and the region-expansion
//! detour table behind [`domains::region`]. A mod cannot reach any of them directly; it registers
//! a target through `api.hooks` and the registry decides.
//!
//! # Fail-closed policy
//!
//! * Only catalogued targets with verified build-pinned seams and ABI signatures are accepted.
//! * Multiple mods may chain on the same target; ordering is deterministic by
//!   `(priority, load_rank, seq)` and never depends on installation timing.
//! * Fixed loader base seams (the ten region entry seams in `PATCHED_SEAMS`) allow pre/post
//!   composition; override and block are refused. Free entry seams and slot targets allow
//!   override.
//! * There is no per-owner hook limit and no per-seam owner conflict.
//! * A failed native install rolls the registration back; partial state is never observable.

pub mod chain;
pub mod detour;
pub mod domains;
pub mod frame;
pub mod global;
pub mod handlers;
pub mod layout;
pub mod registry;
pub mod relocate;
pub mod relocate_body;
pub mod seams;
pub mod slot_hooks;
pub mod spec;
pub mod stub_emit;
pub mod targets;
pub mod types;
pub mod value;
pub mod x86;
pub mod x86_length;

pub use {
    chain::{
        BaseInvoker, ChainSnapshot, DispatchOutcome, FaultRecord, FnHookCallback, FrameHandle,
        HookCallback, HookContext, HookNode, TargetCell, current_frame,
    },
    detour::{DetourPlan, emit_entry_jump, plan_detour},
    domains::clock::{ClockSeam, ResolvedClockSeams},
    domains::traffic::{ResolvedTrafficSeams, TrafficSeam},
    frame::{HOOK_ARG_INLINE_CAPACITY, HookArgs, HookFrame},
    global::{bootstrap_ready, global_hook_registry, mark_bootstrap_ready},
    handlers::{
        NativeReturn, PostVerdict, PrePostInstaller, PreVerdict, SeamAbi, SeamHandler,
        SeamHandlerRegistry,
    },
    layout::{ClassLayout, FieldAccess, FieldSpec, LOT_PARCEL_LAYOUT, ZONING_GRID_LAYOUT},
    registry::{
        FunctionBody, FunctionHandle, HookInstaller, HookObserver, HookRegistry, TargetInspection,
        TargetInstaller,
    },
    relocate_body::{BodyRelocError, RelocOp, RelocOpKind, RelocatedBody, relocate_body},
    seams::{PATCHED_SEAMS, RegionDecalExtentWord, RegionSeam, ResolvedRegionSeams},
    spec::{
        BuildMatcher, InstallKind, ResolvedLocation, ResolvedTarget, TargetError, TargetProfile,
        TargetSpec, resolve_target,
    },
    stub_emit::{DenyReturn, StubError, emit_override_route_stub, emit_post_stub, emit_pre_stub},
    targets::{
        ArgAccess, ArgSpec, BasePolicy, CallConv, CallSignature, ReturnSpec, TargetAvailability,
        TargetDescriptor, TargetId, ThreadPolicy, hookable_target_ids, resolve_target_name,
        resolve_target_or_seam, target_descriptor, target_for_seam,
    },
    types::{
        BASE_OWNER_ID, DataSlotType, EngineSeam, HookDescriptor, HookError, HookId, HookKind,
        HookOwner, HookRecord, HookState, OwnerOrigin,
    },
    value::{CallbackOutcome, HookFault, NativeValue, ValueType},
};

#[cfg(test)]
mod chain_tests;
#[cfg(test)]
mod tests;
