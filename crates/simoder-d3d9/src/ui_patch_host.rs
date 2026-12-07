#![forbid(unsafe_code)]

//! Generic declarative DOM patch transport DTOs for the Simoder-Base applicator
//! executed inside verified `EAWebKit` and `WebView2` view contexts (`SimCity.exe 10.3.6.0`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use simoder_mods::{UiPatchDescriptor, UiPatchEvent, UiViewObservation};

/// Read the optional legacy native control catalog header published by older Base renderers.
#[cfg_attr(test, allow(dead_code))]
pub(crate) fn native_control_catalog(script: &str) -> Option<BTreeMap<String, String>> {
    let header = script.lines().next()?.strip_prefix("/* simoder-ui-v1 ")?;
    serde_json::from_str(header.strip_suffix(" */")?).ok()
}

/// Return the renderer IIFE expression, accepting both headerless and legacy `simoder-ui-v1` scripts.
pub(crate) fn applicator_body(script: &str) -> Option<&str> {
    let trimmed = script.trim();
    if trimmed.starts_with("(function") {
        return Some(trimmed);
    }
    let (_, body) = script.split_once('\n')?;
    let body = body.trim();
    body.starts_with("(function").then_some(body)
}

/// Read-only view probe packet sent to identify an active ready EAWebKit view without mutating DOM.
pub const UI_OBSERVE_PACKET_JSON: &str = r#"{"op":"observe"}"#;

/// Declarative synchronization payload dispatched to the Base renderer.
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
    /// Declarative `.layout` JSON trees referenced by active patches.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub game_layouts: BTreeMap<String, Value>,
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

/// Reply returned by the Base renderer containing current view observation and user events.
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

/// Collect all declarative `.layout` trees referenced by `source`, `layoutRefs`,
/// `game_layout` `value` fields, and nested `itemLayoutPath` / `panelLayoutPath` sub-layouts.
pub fn collect_referenced_game_layouts(
    patches: &[UiPatchDescriptor],
    resolver: impl Fn(&str) -> Option<Value>,
) -> BTreeMap<String, Value> {
    fn collect_nested_layout_paths(
        json_node: &Value,
        resolver: &dyn Fn(&str) -> Option<Value>,
        out: &mut BTreeMap<String, Value>,
    ) {
        let Some(obj) = json_node.as_object() else {
            return;
        };
        for key in ["itemLayoutPath", "panelLayoutPath"] {
            if let Some(sub_ref) = obj.get(key).and_then(Value::as_str) {
                insert_resolved(sub_ref, resolver, out);
            }
        }
        if let Some(children) = obj.get("children").and_then(Value::as_array) {
            for ch in children {
                collect_nested_layout_paths(ch, resolver, out);
            }
        }
    }

    fn insert_resolved(
        reference: &str,
        resolver: &dyn Fn(&str) -> Option<Value>,
        out: &mut BTreeMap<String, Value>,
    ) {
        let trimmed = reference.trim();
        if trimmed.is_empty() || out.contains_key(trimmed) {
            return;
        }
        if let Some(val) = resolver(trimmed) {
            out.insert(trimmed.to_string(), val.clone());
            collect_nested_layout_paths(&val, resolver, out);
        }
    }

    fn walk_map(
        obj: &serde_json::Map<String, Value>,
        resolver: &dyn Fn(&str) -> Option<Value>,
        out: &mut BTreeMap<String, Value>,
    ) {
        if let Some(src) = obj.get("source").and_then(Value::as_str) {
            insert_resolved(src, resolver, out);
        }
        if obj.get("kind").and_then(Value::as_str) == Some("game_layout")
            && let Some(v) = obj.get("value").and_then(Value::as_str)
        {
            insert_resolved(v, resolver, out);
        }
        if let Some(refs) = obj.get("layoutRefs").and_then(Value::as_array) {
            for item in refs {
                if let Some(r) = item.as_str() {
                    insert_resolved(r, resolver, out);
                }
            }
        }
        for child in obj.values() {
            walk_value(child, resolver, out);
        }
    }

    fn walk_value(
        val: &Value,
        resolver: &dyn Fn(&str) -> Option<Value>,
        out: &mut BTreeMap<String, Value>,
    ) {
        match val {
            Value::Object(obj) => walk_map(obj, resolver, out),
            Value::Array(arr) => {
                for item in arr {
                    walk_value(item, resolver, out);
                }
            }
            _ => {}
        }
    }

    let mut out = BTreeMap::new();
    for patch in patches {
        walk_map(&patch.node.0, &resolver, &mut out);
    }
    out
}

/// Resolve `.layout` trees referenced by composed patches without mutating or inspecting widget semantics.
pub(crate) fn prepare_native_ui(
    patches: &[UiPatchDescriptor],
    script: &str,
    game_view: bool,
    resolver: impl Fn(&str) -> Option<Value>,
) -> BTreeMap<String, Value> {
    let catalog = native_control_catalog(script);
    let resolve = |reference: &str| {
        if let Some(alias) = reference.strip_prefix("simoder:") {
            let cat = catalog.as_ref()?;
            resolver(cat.get(alias)?)
        } else {
            resolver(reference)
        }
    };
    let mut layouts = collect_referenced_game_layouts(patches, resolve);
    if game_view {
        for (view_name, default_ref) in [
            ("ingame.options", "Layouts/GlobalUI2.js#212665064"),
            ("main.menu", "0x4C4E6600#237051648"),
        ] {
            if patches
                .iter()
                .any(|p| p.view == view_name && p.slot == "menu.actions")
                && !layouts.contains_key(default_ref)
                && let Some(tree) = resolve(default_ref)
            {
                layouts.insert(default_ref.to_owned(), tree);
            }
        }
    }
    if !patches.is_empty() && catalog.is_some() {
        for key in ["launcher.close", "launcher.minimize", "tree.folder"] {
            let alias = format!("simoder:{key}");
            if !layouts.contains_key(&alias)
                && let Some(tree) = resolve(&alias)
            {
                layouts.insert(alias, tree);
            }
        }
    }
    layouts
}

/// Serialize a bounded [`UiSyncRequest`] packet with hot-reload generation and game-action flags.
pub fn build_sync_packet_full(
    revision: u64,
    reload_gen: u64,
    patches: &[UiPatchDescriptor],
    skip_intro: bool,
) -> Result<String, String> {
    build_sync_packet_ext(
        revision,
        reload_gen,
        patches,
        skip_intro,
        None,
        BTreeMap::new(),
    )
}

/// Serialize a bounded [`UiSyncRequest`] packet including optional Launcher CSS and `.layout` payloads.
pub fn build_sync_packet_ext(
    revision: u64,
    reload_gen: u64,
    patches: &[UiPatchDescriptor],
    skip_intro: bool,
    game_css: Option<&str>,
    game_layouts: BTreeMap<String, Value>,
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

/// Parse and validate a JSON reply emitted by the Base renderer.
pub fn parse_sync_reply(raw_json: &str) -> Result<UiSyncReply, String> {
    let reply: UiSyncReply =
        serde_json::from_str(raw_json).map_err(|e| format!("invalid UI sync JSON reply: {e}"))?;
    if !reply.ok {
        return Err(reply
            .error
            .unwrap_or_else(|| "EAWebKit UI sync failed without diagnostic".into()));
    }
    Ok(reply)
}

#[cfg(test)]
mod layout_reference_tests {
    use super::*;

    #[test]
    fn menu_actions_patches_resolve_slot_default_native_layouts() {
        let make_patch = |view: &str| -> UiPatchDescriptor {
            serde_json::from_value(serde_json::json!({
                "patchId": format!("mod.{view}"),
                "ownerModId": "example",
                "ownerGeneration": 1,
                "view": view,
                "slot": "menu.actions",
                "op": "append",
                "node": { "kind": "button", "id": "b1", "label": "Tool" }
            }))
            .unwrap()
        };
        let patches = vec![make_patch("ingame.options"), make_patch("main.menu")];
        let layouts = prepare_native_ui(&patches, "", true, |key| {
            Some(serde_json::json!({ "ref": key }))
        });
        assert!(layouts.contains_key("Layouts/GlobalUI2.js#212665064"));
        assert!(layouts.contains_key("0x4C4E6600#237051648"));
        assert!(prepare_native_ui(&patches, "", false, |_| {
            Some(serde_json::json!({}))
        })
        .is_empty());
    }

    #[test]
    fn collects_layout_refs_without_mutating_nodes() {
        let patch: UiPatchDescriptor = serde_json::from_value(serde_json::json!({
            "patchId": "example.patch",
            "ownerModId": "example",
            "ownerGeneration": 1,
            "view": "launcher.menu",
            "slot": "modal.overlay",
            "op": "append",
            "node": {
                "kind": "input",
                "source": "input-ref",
                "value": "query",
                "layoutRefs": ["tray-ref"],
                "children": [
                    { "kind": "game_layout", "value": "button-ref" },
                    { "kind": "keybind", "source": "input-ref" }
                ]
            }
        }))
        .unwrap();
        let layouts = collect_referenced_game_layouts(&[patch], |reference| {
            Some(serde_json::json!(reference))
        });
        assert_eq!(layouts.len(), 3);
        assert!(layouts.contains_key("input-ref"));
        assert!(layouts.contains_key("button-ref"));
        assert!(layouts.contains_key("tray-ref"));
        assert!(!layouts.contains_key("query"));
    }

    #[test]
    fn accepts_both_headerless_and_legacy_applicator_bodies() {
        assert_eq!(applicator_body("(function(){})"), Some("(function(){})"));
        assert_eq!(
            applicator_body("/* simoder-ui-v1 {\"select\":\"layout#4\"} */\n(function(){})"),
            Some("(function(){})")
        );
    }
}
