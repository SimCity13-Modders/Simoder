#![deny(unsafe_code)]

//! Thin 32-bit x86 `d3d9.dll` proxy and integrated runtime foundation for Simoder (`i686-pc-windows-msvc`):
//! export forwarding contract, PE32 retail build verification, COM vftable/shader validation,
//! single-owner pinned bootstrap coordination, and unified runtime orchestration (`simoder-core`,
//! `simoder-formats`, `simoder-mods`, `simoder-scripting`, `simoder-crash`).

pub mod app_windows;
pub mod base_bridge;
pub mod base_hot_reload;
pub mod base_ui_js_host;
pub mod bootstrap;
pub mod config;
pub mod dev_ui_mods;
#[cfg(all(feature = "game-automation", any(windows, test)))]
mod game_operations;
#[cfg(all(feature = "game-automation", any(windows, test)))]
mod game_operation_state;
#[cfg(all(windows, feature = "game-automation", not(test)))]
mod win32_game_operations;
#[cfg(any(windows, test))]
#[cfg_attr(test, allow(dead_code))]
mod engine_observations;
pub mod exports;
pub mod hooks;
#[cfg(any(all(windows, not(test)), test))]
mod luau_mod_enable;
pub mod net;
pub mod pe;
pub mod proxy_ffi;
#[cfg(all(feature = "game-automation", any(windows, test)))]
mod renderer_frame;
pub mod region_engine;
pub mod resource_bridge;
pub mod runtime;
mod script_assets;
#[cfg(windows)]
mod script_scanner;
pub mod ui_patch_host;
pub mod vftable;
#[cfg(all(windows, not(test)))]
pub(crate) mod eawebkit_bridge;
#[cfg(all(windows, not(test)))]
pub(crate) mod win32_console;
#[cfg(windows)]
pub(crate) mod win32_cstr;
#[cfg(all(windows, not(test)))]
pub(crate) mod win32_crash;
#[cfg(all(windows, not(test)))]
pub(crate) mod win32_crash_ui;
#[cfg(all(windows, not(test)))]
pub(crate) mod win32_dev_ui;
#[cfg(all(windows, not(test)))]
pub(crate) mod win32_eawebkit_debuglog_hook;
#[cfg(all(windows, feature = "game-automation", not(test)))]
mod win32_frame_capture;
#[cfg(all(windows, not(test)))]
pub(crate) mod win32_hook_util;
#[cfg(all(windows, any(not(test), target_arch = "x86")))]
mod win32_memory;
#[cfg(all(windows, any(not(test), target_arch = "x86")))]
mod win32_pointer_slot;
#[cfg(all(windows, target_arch = "x86", not(test)))]
mod win32_trampoline;
#[cfg(all(windows, target_arch = "x86", not(test)))]
mod win32_detour_install;
#[cfg(all(windows, target_arch = "x86", any(test, feature = "engine-hook-probe")))]
mod win32_engine_hook_probe;
#[cfg(all(windows, not(test)))]
pub(crate) mod win32_loader;
#[cfg(all(windows, not(test)))]
pub(crate) mod win32_native;
#[cfg(all(windows, not(test)))]
pub(crate) mod win32_ods_hook;
#[cfg(all(windows, not(test)))]
pub(crate) mod win32_semantic_abi;
#[cfg(all(windows, not(test)))]
pub(crate) mod win32_ui_sync;
#[cfg(all(windows, not(test)))]
pub(crate) mod win32_script_runtime;
#[cfg(windows)]
mod typescript_build;
#[cfg(windows)]
#[allow(unsafe_code)]
mod typescript_worker;
#[cfg(all(windows, not(test)))]
pub(crate) mod win32_window_dispatch;

use std::path::Path;

pub use {
    app_windows::{AppWindowEvent, AppWindowFrame, AppWindowSpec},
    base_bridge::*, base_hot_reload::*, bootstrap::*, config::*, dev_ui_mods::*, exports::*,
    hooks::*, pe::*, proxy_ffi::*, region_engine::*, resource_bridge::*, runtime::*,
    ui_patch_host::*, vftable::*,
};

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
