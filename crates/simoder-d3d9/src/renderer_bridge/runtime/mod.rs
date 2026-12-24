#![forbid(unsafe_code)]

//! Renderer-bridge runtime: discovery/selection, generation compilation and live swap.
//!
//! # Threading model
//!
//! - **Render thread:** [`select_override`] (hash/match/record) and lifecycle hooks. They never
//!   perform file I/O or HLSL compilation. The Present fast path is lock-free when no pending
//!   generation exists; a pending swap takes the core lock only for handle creation/ledger/alias
//!   commit (fail-closed rollback).
//! - **Bootstrap / tool / watcher threads:** discovery, pack loading, live ModManager authorization,
//!   HLSL compilation and cache I/O run outside the core lock. Only job preparation and short
//!   commits take the lock, so slow compiles never block shader creation or frames.
//! - **Live hot-swap:** select/reload/refresh/hot-reload stage a pending generation; the Present
//!   boundary creates replacement handles, publishes the alias table, updates the ledger and only
//!   then makes the generation active. Reset keeps the ledger, aliases and bridge-owned handles
//!   (D3D9 shader objects survive Reset); a new device clears them.
//!
//! Modules: [`authorization`] (paths/live mod roots), [`core`] (state/observation/lifecycle),
//! [`transition`] (Present swap transition, commit gating and authorization reconciliation), [`plan`]
//! (off-lock compile/execute/validate), [`projection`] (status/tool JSON with derived override
//! state), [`global`] (singleton, bootstrap, entry points and hooks).

pub(crate) mod authorization;
mod core;
mod global;
mod plan;
mod projection;
mod transition;

pub(crate) use super::program::ProgramRef;
#[cfg(test)]
pub(crate) use authorization::BridgePaths;
pub(crate) use authorization::mod_has_renderer_capability;
#[cfg(test)]
pub(crate) use core::{BridgeCore, SelectionOutcome};
#[cfg(test)]
pub(crate) use global::hot_reload_active_for_test;
#[cfg(test)]
pub(crate) use global::select_pack_with_compiler;
#[cfg(test)]
pub(crate) use global::with_test_core;
#[allow(unused_imports)]
pub(crate) use global::{
    HotReloadResult, active_pack_identity, authorization_tick, bootstrap, ensure_initialized,
    errors_json, hot_reload_active, inspect_pack, on_device_created, on_present_before,
    on_reset_before, on_shader_created, packs_json, programs_json, refresh_packs, reload_active,
    select_override, select_pack, stage_hot_reload_clear, status_json, validate_pack,
};
pub(crate) use plan::Generation;
#[cfg(test)]
pub(crate) use plan::{ExecutedPlan, execute_plan, run_validate};
