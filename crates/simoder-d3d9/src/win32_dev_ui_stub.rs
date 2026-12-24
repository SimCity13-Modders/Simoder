#![forbid(unsafe_code)]
#![allow(dead_code)]

//! Release-off stub for the `[dev_ui]` direct-DOM developer overlay pipeline.
//!
//! Production builds compile no overlay discovery, SHA-256 trust registration, keybind/tool
//! manifest, or overlay-rect/clipboard policy. The generic host primitives it consumes remain
//! available to DevTools: `SdSemanticHostApiV2::eval_ui_js`, `SdToolApiV2::register_tool` and
//! `NativeTrustStore`/`NativeModUiRecord` admission. Enable the `dev-ui-overlays` Cargo feature
//! only for developer builds; full policy ownership by a DevTools/diagnostic mod is tracked in
//! ADR-0015.

use std::collections::BTreeMap;
use std::path::Path;
#[cfg(all(target_arch = "x86", not(test)))]
use std::path::PathBuf;

/// No-op when the developer overlay pipeline is disabled.
pub(crate) fn init_dev_ui_mods(_data_root: &Path, _mods_root: &Path, _dev_hot_reload: bool) {}

/// No `dev_ui` mods exist when the pipeline is disabled.
pub(crate) fn is_dev_ui_mod(_mod_id: &str) -> bool {
    false
}

/// Reject approval when the developer overlay pipeline is disabled.
pub(crate) fn approve_dev_ui_mod(_mod_id: &str, _expected_sha256: &str) -> Result<(), String> {
    Err("dev_ui overlay pipeline is disabled in this build (dev-ui-overlays feature off)".into())
}

/// Reject denial when the developer overlay pipeline is disabled.
pub(crate) fn deny_dev_ui_mod(_mod_id: &str, _expected_sha256: &str) -> Result<(), String> {
    Err("dev_ui overlay pipeline is disabled in this build (dev-ui-overlays feature off)".into())
}

/// Reject revocation when the developer overlay pipeline is disabled.
pub(crate) fn revoke_dev_ui_mod(_mod_id: &str) -> Result<(), String> {
    Err("dev_ui overlay pipeline is disabled in this build (dev-ui-overlays feature off)".into())
}

/// No active overlay bundles when the developer overlay pipeline is disabled.
pub(crate) fn active_dev_ui_bundles() -> Vec<(String, String, BTreeMap<String, String>)> {
    Vec::new()
}

/// No active overlay script when the developer overlay pipeline is disabled.
pub(crate) fn active_dev_ui_script(_mod_id: &str) -> Option<String> {
    None
}

/// Inspector assets require an approved `dev_ui` owner; unavailable when the pipeline is disabled.
#[cfg(all(target_arch = "x86", not(test)))]
pub(crate) fn inspector_bundle_source(_mod_id: &str) -> Result<(PathBuf, String, String), String> {
    Err("dev_ui overlay pipeline is disabled in this build (dev-ui-overlays feature off)".into())
}

/// No `dev_ui` status exists when the pipeline is disabled.
pub(crate) fn dev_ui_mod_status(_mod_id: &str) -> &'static str {
    "missing"
}

/// No `dev_ui` command is available when the pipeline is disabled.
pub(crate) fn dev_ui_window_command_status(_mod_id: &str, _command: &str) -> &'static str {
    "missing"
}

/// No drag forwarding when the pipeline is disabled.
pub(crate) fn dispatch_dev_ui_drag_move(_hwnd: usize) {}

/// No overlay state to revoke when the pipeline is disabled.
pub(crate) fn shutdown_dev_ui_mods() {}

/// No overlay polling when the pipeline is disabled.
pub(crate) fn sync_dev_ui_mods_on_tick(_hwnd: usize, _view_changed: bool) {}
