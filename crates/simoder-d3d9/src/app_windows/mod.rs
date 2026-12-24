#![forbid(unsafe_code)]

//! Standalone non-modal OS application windows (`tao` + `wry` WebView2) running on a lazy
//! background STA thread with multi-monitor support and direct `dbpf` game-asset serving.

pub mod game_assets;
pub mod shell;

use serde::{Deserialize, Serialize};
use simoder_mods::UiNode;

/// Map an undecorated window's existing UI controls to native window operations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppWindowFrame {
    /// ID of the UI node used to drag the window.
    pub drag_target: Option<String>,
    /// Action that minimizes the window.
    pub minimize_action: Option<String>,
    /// Action that toggles maximization.
    pub maximize_action: Option<String>,
    /// Action that closes the window through the native close lifecycle.
    pub close_action: String,
}

/// Declarative specification of a standalone OS application window owned by a mod.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppWindowSpec {
    /// Globally namespaced window identifier (`"<owner_mod_id>.<local_id>"`).
    pub window_id: String,
    /// Owning mod identifier.
    pub owner_mod_id: String,
    /// Owning mod generation (`>= 1`).
    pub owner_generation: u64,
    /// Opt in to the isolated inspection origin. Dev UI approval is still required.
    #[serde(default)]
    pub inspection: bool,
    /// Window titlebar text.
    pub title: String,
    /// Initial width in logical pixels.
    pub width: u32,
    /// Initial height in logical pixels.
    pub height: u32,
    /// Minimum width in logical pixels.
    pub min_width: u32,
    /// Minimum height in logical pixels.
    pub min_height: u32,
    /// Optional frame controlled by the mod's own UI.
    #[serde(default)]
    pub frame: Option<AppWindowFrame>,
    /// Monotonic revision bumped whenever `node` or `title` changes.
    pub revision: u64,
    /// Root declarative [`UiNode`] rendered via `Simoder-Base`'s `applicator.js`.
    pub node: UiNode,
}

/// Interaction or lifecycle event emitted from an external [`AppWindowSpec`] back to `Simoder-Base`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppWindowEvent {
    /// Mounted script generation, or None for OS window lifecycle notifications.
    #[serde(default)]
    pub owner_generation: Option<u64>,
    /// Window identifier emitting the event.
    pub window_id: String,
    /// Action name (e.g. `"click"`, `"change"`, `"window_closed"`).
    pub action: String,
    /// Optional control `id` inside the window's [`UiNode`] tree.
    #[serde(default)]
    pub target_id: Option<String>,
    /// Optional payload string.
    #[serde(default)]
    pub value: Option<String>,
}

#[cfg(all(windows, not(test)))]
mod host;

/// Scope privileged bootstrap code to one trusted source, including after a hot reload.
/// Ordinary windows continue to accept all active Dev UI overlays.
#[cfg(any(test, windows))]
#[allow(dead_code)]
fn accepts_overlay(pin: Option<(&str, &str)>, id: &str, script: &str) -> bool {
    pin.is_none_or(|(owner, approved)| owner == id && approved == script)
}

#[cfg(all(windows, target_arch = "x86", not(test)))]
mod inspector_bundle;

#[cfg(all(windows, target_arch = "x86", not(test)))]
pub(crate) use host::owns_inspector_window;

/// Configure `SimCityData` and WebView2 cache directories for standalone OS windows.
#[cfg(all(windows, not(test)))]
pub(crate) fn configure_app_window_paths(
    game_data_dir: &std::path::Path,
    data_root: &std::path::Path,
) {
    host::configure_paths(game_data_dir, data_root);
}

/// Synchronize desired standalone OS windows with the background STA WebView2 worker.
#[cfg(all(windows, not(test)))]
pub(crate) fn sync_win32_app_windows(windows: &[AppWindowSpec], applicator_script: &str) {
    host::sync_windows(windows, applicator_script);
}

/// Gracefully close all standalone OS windows and stop the worker thread on DLL detach.
#[cfg(all(windows, not(test)))]
pub(crate) fn shutdown_app_windows() {
    host::shutdown();
}

/// Return `true` when `tid` is the STA worker thread hosting standalone `AppWindow`s.
#[cfg_attr(test, allow(dead_code))]
pub(crate) fn is_app_window_thread(tid: u32) -> bool {
    #[cfg(all(windows, not(test)))]
    {
        host::is_worker_thread(tid)
    }
    #[cfg(not(all(windows, not(test))))]
    {
        let _ = tid;
        false
    }
}

/// Dispatch an approved Dev UI command within a standalone window.
pub(crate) fn invoke_app_window_dev_ui(
    owner: &str,
    window: &str,
    mod_id: &str,
    command: &str,
) -> &'static str {
    #[cfg(all(windows, not(test)))]
    {
        host::invoke_dev_ui(owner, window, mod_id, command)
    }
    #[cfg(any(not(windows), test))]
    {
        let _ = (owner, window, mod_id, command);
        "unavailable"
    }
}

#[cfg(test)]
mod bootstrap_tests {
    /// A second approved mod or stale cached script cannot share inspection authority.
    #[test]
    fn inspection_parent_only_executes_the_approved_owner_script() {
        let pin = Some(("owner", "approved"));
        assert!(super::accepts_overlay(pin, "owner", "approved"));
        assert!(!super::accepts_overlay(pin, "other", "approved"));
        assert!(!super::accepts_overlay(pin, "owner", "stale"));
        assert!(super::accepts_overlay(None, "other", "approved"));
    }
}
