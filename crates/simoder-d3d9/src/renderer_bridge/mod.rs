#![deny(unsafe_code)]
#![cfg_attr(test, allow(dead_code))]
// The D3DX9 compiler module is the only child that locally allows `unsafe` for the SDK COM/FFI calls.

//! Renderer bridge: external HLSL shader packs, program catalogue, creation-time overrides and
//! live alias-based hot-swap with automatic hot reload.
//!
//! The production DLL always compiles this module: a mod declares the closed `renderer.shader`
//! capability, ships a strict HLSL-only shader pack under its own `shader-packs/` directory (or
//! the host ships standalone packs under `<data_root>/shader-packs/`), and enables the mod. Mod
//! authorization is re-evaluated live; the host discovers and validates packs at bootstrap and on
//! refresh, selects one in memory through the host renderer tools, applies its creation-time
//! override after every built-in `device_proxy` transform, and swaps existing handles at the
//! Present boundary through a C alias table while the hot-reload poller watches the active pack.
//!
//! # Fail-closed contract
//!
//! - No pack, no capability, no selected pack, or any rejected pack leaves the retail/built-in
//!   program untouched.
//! - Every pack manifest and payload is strict (`deny_unknown_fields`), digest-pinned and bounded.
//! - An override is applied only after stage/version/legality validation and is finally validated
//!   by the real `CreateVertexShader` / `CreatePixelShader` call; D3D rejection falls back to the
//!   built-in baseline and then to the original program (`BRIDGE create-fallback`).
//! - The render thread never performs file I/O or HLSL compilation: compilation, pack I/O, cache
//!   I/O and live authorization resolution happen on bootstrap/tool/watcher threads and only
//!   immutable generations are read at creation and Present; a swap failure rolls back created
//!   handles and keeps the previous generation and alias table.

use simoder_core::LogLevel;

#[cfg(test)]
mod tests;

pub(crate) mod cache;
pub(crate) mod catalogue;
pub(crate) mod hlsl;
pub(crate) mod hot_reload;
pub(crate) mod ledger;
pub(crate) mod limits;
pub(crate) mod manifest;
pub(crate) mod pack;
pub(crate) mod program;
pub(crate) mod runtime;
pub(crate) mod swap;
pub(crate) mod tools;

/// Logger source used by every `BRIDGE` diagnostic line.
pub(crate) const LOG_SOURCE: &str = "simoder.renderer";

/// Maximum length of a pack identifier (`[a-z0-9][a-z0-9._-]{0,63}`).
pub(crate) const MAX_PACK_ID_LEN: usize = 64;
/// Safety bound on discovered packs across all allowed roots. Packs beyond this bound are
/// recorded as rejected (reported to their owning mod/tools) instead of silently dropped; use a
/// higher value through `SIMODER_RENDERER_MAX_PACKS` only if the global payload/byte budgets still
/// hold (see [`limits`]).
pub(crate) const MAX_PACKS: usize = 512;
/// Maximum overrides declared by one pack. The manifest byte budget
/// ([`MAX_MANIFEST_BYTES`]) is the primary safety bound; 256 overrides fit within it. Overridable
/// with `SIMODER_RENDERER_MAX_OVERRIDES_PER_PACK` (see [`limits`]).
pub(crate) const MAX_OVERRIDES_PER_PACK: usize = 256;
/// Maximum `pack.toml` byte length (256 KiB safety bound for one manifest).
pub(crate) const MAX_MANIFEST_BYTES: usize = 256 * 1024;
/// Maximum total bytes of one pack directory tree.
pub(crate) const MAX_PACK_TOTAL_BYTES: u64 = 8 * 1024 * 1024;
/// Maximum number of regular files in one pack directory tree (count guard beside the 8 MiB
/// tree byte bound). Overridable with `SIMODER_RENDERER_MAX_PACK_FILES` (see [`limits`]).
pub(crate) const MAX_PACK_FILES: usize = 2048;
/// Maximum number of directory entries (files, directories and links) in one pack tree.
/// Overridable with `SIMODER_RENDERER_MAX_PACK_ENTRIES` (see [`limits`]).
pub(crate) const MAX_PACK_ENTRIES: usize = 4096;
/// Maximum number of discovery warnings retained and logged.
pub(crate) const MAX_DISCOVERY_WARNINGS: usize = 256;
/// Maximum cumulative unique HLSL payload bytes retained across all loaded packs.
pub(crate) const MAX_TOTAL_LOADED_PAYLOAD_BYTES: usize = 64 * 1024 * 1024;
/// Maximum HLSL source payload length.
pub(crate) const MAX_PAYLOAD_BYTES: usize = 1024 * 1024;
/// Maximum compiled D3D9 program length (matches the region-engine cache cap).
pub(crate) const MAX_PROGRAM_BYTES: usize = 32 * 1024;
/// Maximum length of an HLSL entry-point identifier.
pub(crate) const MAX_ENTRY_LEN: usize = 64;
/// Maximum length of an advisory role token.
pub(crate) const MAX_ROLE_LEN: usize = 64;
/// Maximum number of program entries retained in the run catalogue (memory safety bound beside
/// the retained-baseline byte budget; 65 536 entries fit the x86 process with the byte budgets).
/// Overridable with `SIMODER_RENDERER_MAX_PROGRAMS` (see [`limits`]).
pub(crate) const MAX_PROGRAMS: usize = 65_536;
/// Maximum catalogue page size returned for one `programs()`/status page request.
/// Overridable with `SIMODER_RENDERER_MAX_CATALOGUE_PAGE` (see [`limits`]).
pub(crate) const MAX_CATALOGUE_PAGE: usize = 4096;
/// Maximum number of distinct strings extracted as a program's marker hints.
pub(crate) const MAX_MARKERS: usize = 24;
/// Maximum length of one extracted marker identifier.
pub(crate) const MAX_MARKER_LEN: usize = 48;
/// Maximum number of tracked shader handles retained for the live-swap ledger.
///
/// This is a memory/alias-table safety bound owned by `src/shared_limits.h`
/// (`SIMODER_SHADER_ALIAS_MAX`), which `d3d9_frame.c` includes and Rust reads through
/// [`crate::shared_limits`], so the alias table and ledger share one limit.
pub(crate) const MAX_HANDLES: usize = crate::shared_limits::SIMODER_SHADER_ALIAS_MAX;
/// Maximum number of live shader alias entries; the shared header owner of [`MAX_HANDLES`].
pub(crate) const MAX_SHADER_ALIASES: usize = crate::shared_limits::SIMODER_SHADER_ALIAS_MAX;
/// Maximum total baseline bytes retained for live swap/rollback.
pub(crate) const MAX_RETAINED_BASELINE_BYTES: usize = 16 * 1024 * 1024;
/// Hot-reload poll period in milliseconds for the active pack source tree.
pub(crate) const HOT_RELOAD_POLL_MS: u64 = 750;
/// Consecutive matching source scans required before hot-reload stages a pending generation.
pub(crate) const HOT_RELOAD_SETTLE_SCANS: u32 = 2;
/// Maximum number of recent bridge errors retained in memory.
pub(crate) const MAX_ERRORS: usize = 32;
/// Maximum number of `BRIDGE program` diagnostic lines emitted per process.
pub(crate) const MAX_PROGRAM_LOG_LINES: u32 = 64;
/// Maximum number of `BRIDGE target-miss` diagnostic lines emitted per process.
pub(crate) const MAX_TARGET_MISS_LOG_LINES: u32 = 16;
/// Maximum length of one error diagnostic stored in the bridge ring.
pub(crate) const MAX_ERROR_CHARS: usize = 512;

/// Emit one bounded `simoder.renderer` loader log line.
pub(crate) fn emit_bridge_log(level: LogLevel, message: &str) {
    #[cfg(test)]
    test_log::record(level, message);
    let _ = (level, message);
    #[cfg(all(windows, not(test)))]
    crate::win32_loader::emit_log(
        level,
        simoder_core::LogSourceType::Loader,
        LOG_SOURCE,
        message,
    );
}

/// Thread-local capture of emitted bridge lines for focused host tests.
///
/// Production builds write only through the loader log sink. Tests run on their own threads, so
/// a thread-local sink keeps assertions isolated without introducing global mutable state.
#[cfg(test)]
pub(crate) mod test_log {
    use std::cell::RefCell;

    use simoder_core::LogLevel;

    thread_local! {
        static LINES: RefCell<Vec<(LogLevel, String)>> = const { RefCell::new(Vec::new()) };
    }

    /// Record one emitted line on the current test thread.
    pub(crate) fn record(level: LogLevel, message: &str) {
        LINES.with(|lines| lines.borrow_mut().push((level, message.to_owned())));
    }

    /// Drop captured lines on the current test thread.
    pub(crate) fn clear() {
        LINES.with(|lines| lines.borrow_mut().clear());
    }

    /// Drain captured lines on the current test thread.
    pub(crate) fn take() -> Vec<(LogLevel, String)> {
        LINES.with(|lines| std::mem::take(&mut *lines.borrow_mut()))
    }
}
