#![forbid(unsafe_code)]

//! Generic declarative DOM patch transport DTOs and embedded strict-ES5 applicator script
//! executed inside verified `EAWebKit` view contexts (`SimCity.exe 10.3.6.0`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use simoder_mods::{UiNode, UiNodeKind, UiPatchDescriptor, UiPatchEvent, UiViewObservation};

/// Generic pure-ES5 EAWebKit DOM patch reconciler source (contains zero game-screen business logic).
pub const UI_PATCH_APPLICATOR_ES5: &str = include_str!("ui_patch_applicator.js");

/// Read-only view probe packet sent to identify an active ready EAWebKit view without mutating DOM.
pub const UI_OBSERVE_PACKET_JSON: &str = r#"{"op":"observe"}"#;

/// Declarative synchronization payload dispatched from Rust to [`UI_PATCH_APPLICATOR_ES5`].
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UiSyncRequest<'a> {
    /// Wire operation (`"sync"`).
    pub op: &'static str,
    /// Monotonic UI composition revision owned by [`simoder_mods::UiPatchRegistry`].
    pub revision: u64,
    /// Hot-reload generation counter bumped whenever `Simoder-Base` reloads on disk.
    pub reload_gen: u64,
    /// Ordered composed patches ready to render for the active phase.
    pub patches: &'a [UiPatchDescriptor],
    /// Whether any active sandboxed Luau mod requested skipping the startup intro movie.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub skip_intro: bool,
    /// Optional compact SimCity stylesheet fallback injected when Launcher lacks native CSS.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game_css: Option<&'a str>,
    /// Declarative `.layout` JSON trees referenced by active [`UiNodeKind::GameLayout`] nodes.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub game_layouts: BTreeMap<String, serde_json::Value>,
}

/// One bounded console or `window.Client` bridge log entry captured inside `EAWebKit`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiConsoleLogEntry {
    /// Severity string (`"trace"`, `"debug"`, `"info"`, `"warn"`, `"error"`).
    pub level: String,
    /// Origin identifier (for example `"EAWebKit::Console"` or `"EAWebKit::ClientBridge"`).
    pub source: String,
    /// Bounded UTF-8 log message text.
    pub message: String,
}

/// Reply returned by [`UI_PATCH_APPLICATOR_ES5`] containing current view observation and user events.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiSyncReply {
    /// Whether execution succeeded inside the EAWebKit view context.
    pub ok: bool,
    /// Observed current UI phase, active view identifiers, and game locale.
    #[serde(default)]
    pub observation: Option<UiViewObservation>,
    /// Bounded user interaction events raised since the previous sync tick.
    #[serde(default)]
    pub events: Vec<UiPatchEvent>,
    /// Bounded game console and `window.Client` bridge logs drained during this sync tick.
    #[serde(default)]
    pub console_logs: Vec<UiConsoleLogEntry>,
    /// Currently selected or active region identifier reported by the UI host, if any.
    #[serde(default)]
    pub active_region_id: Option<String>,
    /// Optional JS-side failure message when `ok == false`.
    #[serde(default)]
    pub error: Option<String>,
    /// True when the active DOM view (e.g. Launcher) lacks native SimCity CSS stylesheets.
    #[serde(default)]
    pub needs_game_css: bool,
}

/// Serialize a bounded [`UiSyncRequest`] packet for EAWebKit dispatch (`reload_gen = 0`).
pub fn build_sync_packet(revision: u64, patches: &[UiPatchDescriptor]) -> Result<String, String> {
    build_sync_packet_with_reload(revision, 0, patches)
}

/// Serialize a bounded [`UiSyncRequest`] packet with an explicit hot-reload generation counter.
pub fn build_sync_packet_with_reload(
    revision: u64,
    reload_gen: u64,
    patches: &[UiPatchDescriptor],
) -> Result<String, String> {
    build_sync_packet_full(revision, reload_gen, patches, false)
}

/// Collect all declarative `.layout` trees referenced by [`UiNodeKind::GameLayout`] nodes.
pub fn collect_referenced_game_layouts(
    patches: &[UiPatchDescriptor],
    resolver: impl Fn(&str) -> Option<serde_json::Value>,
) -> BTreeMap<String, serde_json::Value> {
    fn walk_node(
        node: &UiNode,
        resolver: &dyn Fn(&str) -> Option<serde_json::Value>,
        out: &mut BTreeMap<String, serde_json::Value>,
    ) {
        let reference = if node.kind == UiNodeKind::GameLayout { node.value.as_deref() } else { node.source.as_deref() };
        if let Some(reference) = reference
            && !reference.trim().is_empty()
            && !out.contains_key(reference)
            && let Some(val) = resolver(reference)
        {
            out.insert(reference.to_string(), val);
        }
        for child in &node.children {
            walk_node(child, resolver, out);
        }
    }
    let mut out = BTreeMap::new();
    for patch in patches {
        walk_node(&patch.node, &resolver, &mut out);
    }
    out
}

#[cfg(test)]
mod layout_reference_tests {
    use super::*;

    /// @summary Widget source references and nested layouts are resolved once without replacing values.
    #[test]
    fn collects_widget_source_and_layout_value() {
        let patch: UiPatchDescriptor = serde_json::from_value(serde_json::json!({
            "patchId": "example.patch", "ownerModId": "example", "ownerGeneration": 1,
            "view": "launcher.menu", "slot": "modal.overlay", "op": "append",
            "node": { "kind": "input", "source": "input-ref", "value": "query", "children": [
                { "kind": "game_layout", "value": "button-ref" }, { "kind": "keybind", "source": "input-ref" }
            ] }
        })).unwrap();
        let layouts = collect_referenced_game_layouts(&[patch], |reference| Some(serde_json::json!(reference)));
        assert_eq!(layouts.len(), 2);
        assert!(layouts.contains_key("input-ref"));
        assert!(layouts.contains_key("button-ref"));
        assert!(!layouts.contains_key("query"));
    }
}

/// Serialize a bounded [`UiSyncRequest`] packet with hot-reload generation and game-action flags.
pub fn build_sync_packet_full(
    revision: u64,
    reload_gen: u64,
    patches: &[UiPatchDescriptor],
    skip_intro: bool,
) -> Result<String, String> {
    build_sync_packet_ext(revision, reload_gen, patches, skip_intro, None, BTreeMap::new())
}

/// Serialize a bounded [`UiSyncRequest`] packet including optional Launcher CSS and `.layout` payloads.
pub fn build_sync_packet_ext(
    revision: u64,
    reload_gen: u64,
    patches: &[UiPatchDescriptor],
    skip_intro: bool,
    game_css: Option<&str>,
    game_layouts: BTreeMap<String, serde_json::Value>,
) -> Result<String, String> {
    serde_json::to_string(&UiSyncRequest {
        op: "sync",
        revision,
        reload_gen,
        patches,
        skip_intro,
        game_css,
        game_layouts,
    })
    .map_err(|e| format!("failed serializing UI sync packet: {e}"))
}

/// Parse and validate a JSON reply emitted by [`UI_PATCH_APPLICATOR_ES5`].
pub fn parse_sync_reply(raw_json: &str) -> Result<UiSyncReply, String> {
    let reply: UiSyncReply = serde_json::from_str(raw_json)
        .map_err(|e| format!("invalid UI sync JSON reply: {e}"))?;
    if !reply.ok {
        return Err(reply
            .error
            .unwrap_or_else(|| "EAWebKit UI sync failed without diagnostic".into()));
    }
    Ok(reply)
}
