#![deny(unsafe_code)]
#![warn(missing_docs)]

//! Integrated 32-bit x86 Simoder runtime for the shipped `d3d9.dll` (`i686-pc-windows-msvc`).
//!
//! Although the crate name reflects its entry point, this crate is not a thin proxy: it is the
//! unified runtime that hosts every native Simoder subsystem in one DLL, alongside the `simoder-core`,
//! `simoder-formats`, `simoder-mods`, `simoder-scripting`, `simoder-typescript` and `simoder-crash`
//! workspace crates. Its main axes of responsibility are:
//!
//! - **Proxy, loading and build identity:** Direct3D 9 export forwarding (`exports`, `proxy_ffi`),
//!   PE32 retail build verification (`pe`), COM vftable/shader checks (`vftable`), single-owner
//!   bootstrap and teardown (`bootstrap`, `win32_loader`, `win32_console`, `win32_crash*`), and
//!   unified runtime orchestration (`runtime`, `config`, `win32_ui_sync`, `win32_window_dispatch`,
//!   `win32_native`, `win32_script_runtime`, `eawebkit_bridge`, `engine_observations`).
//! - **x86 hook engine:** `hooks` (seam catalogue, registry, chains, typed x86 adapters and
//!   detours), `hooks_native`, `hooks_native_frame`, `hooks_script_bridge`, `native_vehicle_hook`,
//!   and the shared memory/pointer/trampoline primitives (`win32_memory`, `win32_pointer_slot`,
//!   `win32_trampoline`, `win32_detour_install`).
//! - **Region engine:** `region_engine` owns per-environment city dimension profiles, region
//!   declarations and slot/env/uid/box allocation, the installed-build detour/stub catalogue,
//!   load-failure diagnostics, map-icon scaling, forest render-target invalidation, claim ratings
//!   and zoning-grid capture.
//! - **Render and resource pipeline:** `device_proxy` and `chunk_renderer` provide the production
//!   D3D9 device-vtable proxy and chunked layer renderer; `renderer_bridge` hosts release-enabled
//!   shader packs (HLSL compile/cache, program catalogue, alias hot-swap, host tools);
//!   `resource_bridge` mounts in-memory DBPF overlays and digest-pinned compiled surface lanes;
//!   `shader_bytecode` analyses and rewrites PS30/VS30 programs; `prop_host` owns the shared
//!   `GlobalPropHost`, live building feed, instance overrides and PROP refresh hooks.
//! - **Scripting and Simoder-Base host:** `base_bridge` (`BaseRuntimeHost`) runs the sandboxed
//!   `mlua` Luau Base VM and binds per-mod `api.*` tables and Base-private capabilities;
//!   `base_hot_reload`, `base_ui_js_host`, `script_assets`, `ui_patch_host`, `typescript_build`,
//!   `typescript_worker` and `dev_ui_mods` support script hot reload, UI composition, embedded
//!   TypeScript/JSX compilation and developer UI mods. `luau_mod_enable` enables admitted Luau
//!   mods through the scheduler.
//! - **App windows and WebView2:** `app_windows` hosts standalone developer/mod windows through
//!   `tao`/`wry`/WebView2, and the opt-in EAWebKit inspection/transport surface
//!   (`win32_eawebkit_inspector`, `win32_eawebkit_debuglog_hook`, `win32_ods_hook`).
//! - **Automation host (product functionality in every build):** `automation_scope`, `consent`,
//!   `game_operations`, `game_operation_state`, `renderer_frame`, `win32_frame_capture`,
//!   `win32_game_operations` and `win32_semantic_abi` publish semantic table v7 with the
//!   owner-bound game-operation callbacks. They are compiled unconditionally and require runtime
//!   opt-in (armed `automation` scope, owner/client grant, consent and admission). The semantic host
//!   also exposes native mod tool/hook/observation/settings tables through `native_host_ext`,
//!   `native_mod_tools`, `native_observation` and `native_settings`; `diagnostics_observation` and
//!   `net` serve bounded read-only observations and transport helpers for that surface. The generic
//!   runtime-armed diagnostic seam (`diagnostic_seams`), exposed through
//!   `SimoderModule_SetDiagnosticSeamsV1`, lets a separately installed diagnostic mod arm renderer
//!   layer-scaling overrides, native hook profiling and the generic render-target capture seam; the
//!   host is inert until an admitted mod arms a seam and disarms on owner teardown.
//!
//! The crate is `#![deny(unsafe_code)]`; FFI boundaries are isolated in the dedicated C adapter and
//! audited Win32 modules. The MCP protocol, transport and tool registry, developer CLIs and example
//! mods live in their own repositories (`Simoder-DevTools-MCP`/`Simoder-MCP`, `Simoder-DevTools`,
//! `Simoder-Mod-Examples`). See `docs/architecture.md`, `docs/architecture/mcp-devtool.md` and
//! `docs/architecture/native-module-boundary.md` for the supported contracts.

pub mod app_windows;
#[cfg(any(windows, test))]
mod automation_scope;
pub mod base_bridge;
pub mod base_hot_reload;
/// Host-owned optional Base budget override configuration (`SIMODER_BASE_LIMITS`).
mod base_limits;
pub mod base_ui_js_host;
pub mod bootstrap;
pub mod chunk_renderer;
pub mod config;
#[cfg(any(windows, test))]
mod consent;
#[cfg(feature = "dev-ui-overlays")]
pub mod dev_ui_mods;
pub mod device_proxy;
#[cfg(windows)]
mod diagnostics_observation;
#[cfg(all(windows, not(test)))]
pub(crate) mod eawebkit_bridge;
#[cfg(any(windows, test))]
#[cfg_attr(test, allow(dead_code))]
mod engine_observations;
pub mod exports;
#[cfg(any(windows, test))]
mod game_operation_state;
#[cfg(any(windows, test))]
mod game_operations;
pub mod hooks;
pub(crate) mod hooks_abi;
#[cfg(windows)]
pub(crate) mod hooks_native;
#[cfg(windows)]
pub(crate) mod hooks_native_frame;
pub(crate) mod hooks_script_bridge;
#[cfg(any(all(windows, not(test)), test))]
mod luau_mod_enable;
#[cfg(any(test, all(windows, not(test))))]
mod native_candidate_scan;
/// Pure Schema 4 route skip for the native-host mod scan.
mod native_scan_policy;
pub mod net;
pub mod pe;
#[cfg(all(windows, target_pointer_width = "32", not(test)))]
#[path = "prop_host/building_feed_native.rs"]
mod prop_building_feed_native;
pub mod prop_host;
#[path = "prop_host/instance_hook.rs"]
mod prop_instance_hook;
#[path = "prop_host/native_refresh.rs"]
mod prop_native_refresh;
pub mod proxy_ffi;
pub mod region_engine;
pub mod renderer_bridge;
#[cfg(any(windows, test))]
mod renderer_frame;
pub mod resource_bridge;
pub mod runtime;
mod script_assets;
#[cfg(windows)]
mod script_scanner;
mod shader_bytecode;
/// Rust projection of the shared C/Rust D3D9 limits header (`src/shared_limits.h`).
mod shared_limits;
pub mod ui_patch_host;
/// Configurable UI sync timer policy for the Win32 window dispatch loop.
pub(crate) mod ui_sync_limits;
pub mod vftable;
#[cfg(all(windows, not(test)))]
pub(crate) mod win32_console;
#[cfg(all(windows, not(test)))]
pub(crate) mod win32_crash;
#[cfg(all(windows, not(test)))]
pub(crate) mod win32_crash_ui;
#[cfg(windows)]
pub(crate) mod win32_cstr;
#[cfg(all(windows, not(test), feature = "dev-ui-overlays"))]
pub(crate) mod win32_dev_ui;
#[cfg(all(windows, not(test), not(feature = "dev-ui-overlays")))]
#[path = "win32_dev_ui_stub.rs"]
pub(crate) mod win32_dev_ui;
#[cfg(windows)]
pub(crate) mod win32_eawebkit_debuglog_hook;
#[cfg(all(windows, target_arch = "x86", not(test)))]
mod win32_eawebkit_inspector;
#[cfg(all(windows, not(test)))]
mod win32_game_operations;

#[cfg(windows)]
mod diagnostic_seams;
#[cfg(windows)]
mod mod_updates;
#[cfg(windows)]
mod native_host_ext;
#[cfg(windows)]
mod native_mod_tools;
#[cfg(windows)]
mod native_observation;
#[cfg(windows)]
mod native_renderer;
#[cfg(windows)]
mod native_settings;
#[cfg(windows)]
mod native_ui_actions;
#[cfg(windows)]
mod native_vehicle_hook;
#[cfg(windows)]
mod script_host_api;
#[cfg(windows)]
mod typescript_build;
#[cfg(windows)]
#[allow(unsafe_code)]
mod typescript_worker;
#[cfg(all(windows, target_arch = "x86", not(test)))]
mod win32_detour_install;
#[cfg(test)]
#[path = "win32_eawebkit_inspector/session.rs"]
mod win32_eawebkit_inspector_session_tests;
#[cfg(all(windows, not(test)))]
mod win32_frame_capture;
#[cfg(all(windows, not(test)))]
pub(crate) mod win32_hook_util;
#[cfg(all(windows, not(test)))]
pub(crate) mod win32_loader;
#[cfg(all(windows, any(not(test), target_arch = "x86")))]
mod win32_memory;
#[cfg(all(windows, not(test)))]
pub(crate) mod win32_native;
#[cfg(all(windows, not(test)))]
pub(crate) mod win32_ods_hook;
#[cfg(all(windows, any(not(test), target_arch = "x86")))]
mod win32_pointer_slot;
#[cfg(all(windows, not(test)))]
pub(crate) mod win32_script_runtime;
#[cfg(all(windows, not(test)))]
pub(crate) mod win32_semantic_abi;
#[cfg(all(windows, target_arch = "x86", not(test)))]
mod win32_trampoline;
#[cfg(all(windows, not(test)))]
pub(crate) mod win32_ui_sync;
#[cfg(all(windows, not(test)))]
pub(crate) mod win32_window_dispatch;

use std::path::Path;

pub use {
    app_windows::{AppWindowEvent, AppWindowFrame, AppWindowSpec},
    base_bridge::*,
    base_hot_reload::*,
    bootstrap::*,
    chunk_renderer::*,
    config::*,
    device_proxy::*,
    exports::*,
    hooks::*,
    pe::*,
    prop_host::*,
    proxy_ffi::*,
    region_engine::*,
    resource_bridge::*,
    runtime::*,
    ui_patch_host::*,
    vftable::*,
};

#[cfg(feature = "dev-ui-overlays")]
pub use dev_ui_mods::*;

/// Errors returned by `simoder-d3d9` installation path checks, PE32 parsing, and bootstrap orchestration.
#[derive(Debug, thiserror::Error)]
pub enum D3d9Error {
    /// Proxy installation directory or system DLL path failed validation.
    #[error("invalid install path layout: {0}")]
    InvalidInstallPath(String),
    /// Host or fixture executable failed 32-bit PE32 header or section bounds checks.
    #[error("invalid PE32 binary: {0}")]
    InvalidPe(String),
    /// Failure seeding or validating `config.toon`.
    #[error("format/config error: {0}")]
    Format(#[from] simoder_formats::FormatError),
    /// Filesystem I/O failure while inspecting host binaries or paths.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

/// Verify whether `executable_path` matches the configured target [`TARGET_EXECUTABLE_NAME`] (`SimCity.exe`).
pub fn is_simcity_executable(executable_path: &Path) -> bool {
    executable_path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case(TARGET_EXECUTABLE_NAME))
}

/// Return the compiled Rust runtime ABI version from [`config::SIMODER_RUST_ABI_VERSION`].
pub const fn runtime_abi_version() -> u32 {
    SIMODER_RUST_ABI_VERSION
}
