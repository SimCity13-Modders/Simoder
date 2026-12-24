#![forbid(unsafe_code)]
#![warn(missing_docs)]

//! Embedded Luau (`mlua`) and QuickJS-NG (`rquickjs`) mod scripting VMs, scheduler, PROP reducer,
//! and Beta script extensions (synchronous cross-VM hooks, events, delayed calls, localization,
//! and authoritative city/UI/cache bridges).

pub mod bridge;
pub mod config;
pub mod delayed_calls;
pub mod engine_catalog;
pub mod engine_events;
pub mod events;
pub mod hooks;
pub mod interfaces;
pub mod localization;
pub mod native_hooks;
pub mod patch_reducer;
pub mod scheduler;
mod scheduler_cross_mod;
pub mod types;
pub mod vm;

pub use simoder_formats::{
    BuildingInstanceSnapshot, BuildingRef, PropApplyStatus, PropEntryInspection, PropErrorCode,
    PropObservation, PropResourceInspection, PropScope, PropValue,
};
pub use vm::cross_vm::json_to_lua_value;
pub use vm::{
    AggregateMemoryPool, DiskModSettingsHost, ExecutionBudgetTracker, HostBridge,
    MAX_UI_ACTION_ID_BYTES, MemoryReservation, ModSettingsHost, PropBatchCommand, PropertyKey,
    RendererHost, ScriptVm, UiActionsHost, valid_ui_action_id,
};
pub use {
    bridge::*, delayed_calls::*, engine_catalog::*, engine_events::*, events::*, hooks::*,
    interfaces::*, localization::*, patch_reducer::*, scheduler::*, types::*,
};
