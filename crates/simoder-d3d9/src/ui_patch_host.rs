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
    /// Allowlisted observations from the game-to-EAWebKit bridge.
    #[serde(default, deserialize_with = "deserialize_ui_engine_events")]
    pub(crate) engine_events_v1: Vec<UiEngineObservation>,
    /// Finalization evidence from the selected game view, when available.
    #[serde(default, deserialize_with = "deserialize_optional_observation")]
    pub(crate) city_readiness_v1: Option<CityReadinessObservation>,
    /// Work counts for a verified launcher loading stage.
    #[serde(default, deserialize_with = "deserialize_optional_observation")]
    pub(crate) loading_work_v1: Option<LoadingWorkObservation>,
    /// Current loading stage observed in the selected UI view.
    #[cfg_attr(test, allow(dead_code))]
    #[serde(default, deserialize_with = "deserialize_optional_observation")]
    pub(crate) loading_stage_v1: Option<simoder_scripting::LoadingStage>,
    /// Bounded game console and `window.Client` bridge logs drained during this sync tick.
    #[serde(default)]
    pub console_logs: Vec<UiConsoleLogEntry>,
    /// Currently selected or active region identifier reported by the UI host, if any.
    #[serde(default)]
    pub active_region_id: Option<String>,
    /// Region template name reported by the UI host, if any.
    ///
    /// The template name, not the region id, is what the loader needs to resolve a city
    /// `environment` from installed data (`MiamiCenter/Simoder#52`); the id identifies the player's
    /// region save and joins to nothing in `SimCityDataEP1.package`.
    #[serde(default)]
    pub active_region_template: Option<String>,
    /// City slot (`uid`) of the box the player selected in the reported region, if any.
    ///
    /// The city saves live under `<regionId>/<cityUid>/`, so this identity is what lets the loader
    /// adopt the environment of the city being entered instead of every saved city in the region
    /// (`MiamiCenter/Simoder#52`). Absent while nothing is selected yet, and also when the region
    /// details that map a box id to its `uid` did not load.
    #[serde(default)]
    pub active_city_uid: Option<String>,
    /// Optional JS-side failure message when `ok == false`.
    #[serde(default)]
    pub error: Option<String>,
    /// True when the active DOM view (e.g. Launcher) lacks native SimCity CSS stylesheets.
    #[serde(default)]
    pub needs_game_css: bool,
}

/// An explicit transition out of a ready city or the verified identity of a ready city.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub(crate) enum CityReadinessObservation {
    /// The engine reports an unfinished load, or the menu confirms no active city.
    NotReady,
    /// The engine confirms finalization and all three city identifiers.
    Ready {
        /// Identity of the finalized city.
        #[serde(flatten)]
        city: simoder_scripting::engine_events::ReadyCity,
    },
    /// Identifies an unrecognized observation from a newer bundle.
    #[serde(other)]
    Unknown,
}

/// Ignore malformed optional evidence without discarding the rest of the reply.
fn deserialize_optional_observation<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Packet<T> {
        Observation(T),
        Invalid(serde::de::IgnoredAny),
    }
    match Packet::deserialize(deserializer)? {
        Packet::Observation(observation) => Ok(Some(observation)),
        Packet::Invalid(_) => Ok(None),
    }
}

/// Work counts read from an observable loading stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub(crate) struct LoadingWorkObservation {
    /// Stage measured by the counters.
    pub stage: simoder_scripting::LoadingStage,
    /// Units already accounted for by the game.
    pub completed: u32,
    /// Units in the same fixed batch.
    pub total: u32,
}

impl LoadingWorkObservation {
    /// Verify that the units belong to a recognized launcher batch.
    pub(crate) fn is_valid(self) -> bool {
        use simoder_scripting::LoadingStage;
        self.completed <= self.total && match self.stage {
            LoadingStage::LauncherPanels => self.total == 3,
            LoadingStage::LauncherData => (1..=64).contains(&self.total),
            _ => false,
        }
    }
}

/// Supported game signals carried by the Base UI synchronization packet.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(tag = "event", rename_all = "kebab-case")]
pub(crate) enum UiEngineObservation {
    /// Completion notification received by the game UI.
    GameLoaded,
    /// Region update notification received by the game UI.
    RegionUpdated,
    /// Consecutive beat notifications received by the game UI.
    SimulationBeats {
        /// Observed notifications in this batch.
        count: u32,
    },
    /// Observation type from a newer Base bundle.
    #[serde(other)]
    Unknown,
}

impl UiEngineObservation {
    /// Convert a validated bridge observation to the public engine payload.
    pub(crate) fn engine_payload(self) -> Option<simoder_scripting::EngineEventPayload> {
        use simoder_scripting::EngineEventPayload;
        match self {
            Self::GameLoaded => Some(EngineEventPayload::GameLoaded),
            Self::RegionUpdated => Some(EngineEventPayload::RegionUpdated),
            Self::SimulationBeats { count } if (1..=4096).contains(&count) => {
                Some(EngineEventPayload::SimulationBeats { count })
            }
            Self::SimulationBeats { .. } | Self::Unknown => None,
        }
    }
}

/// Isolate an incompatible optional packet without losing independent SCRUI events.
fn deserialize_ui_engine_events<'de, D>(deserializer: D) -> Result<Vec<UiEngineObservation>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Packet {
        Observations(Vec<UiEngineObservation>),
        Invalid(serde::de::IgnoredAny),
    }
    match Packet::deserialize(deserializer)? {
        Packet::Observations(observations) if observations.len() <= 32 => Ok(observations),
        Packet::Observations(_) | Packet::Invalid(_) => Ok(Vec::new()),
    }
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
    // The loading control is mounted by the Base applicator itself, outside mod patches.
    const LOADING_BAR: &str = "Layouts/Region/ProgressBar_horizontal.js";
    if game_view && script.contains("loading.status") && !layouts.contains_key(LOADING_BAR)
        && let Some(tree) = resolve(LOADING_BAR)
    {
        layouts.insert(LOADING_BAR.to_owned(), tree);
    }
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
    fn game_loading_status_resolves_its_native_layout_without_mod_patches() {
        let expected = "Layouts/Region/ProgressBar_horizontal.js";
        assert!(prepare_native_ui(&[], "loading.status", true, |key| {
            (key == expected).then(|| serde_json::json!({"native": true}))
        }).contains_key(expected));
        assert!(prepare_native_ui(&[], "loading.status", false, |_| {
            Some(serde_json::json!({}))
        }).is_empty());
    }

    #[test]
    fn loading_work_uses_only_valid_counts_from_documented_stages() {
        for (stage, completed, total, valid) in [
            ("launcher-panels", 2, 3, true), ("launcher-data", 3, 4, true),
            ("launcher-panels", 2, 4, false), ("launcher-data", 5, 4, false),
            ("launcher-data", 0, 0, false), ("waiting", 1, 2, false),
        ] {
            let reply = serde_json::json!({
                "ok": true, "loadingWorkV1": {"stage": stage, "completed": completed, "total": total}
            });
            let parsed = parse_sync_reply(&reply.to_string()).unwrap();
            assert_eq!(parsed.loading_work_v1.is_some_and(|work| work.is_valid()), valid);
        }
    }

    #[test]
    fn city_readiness_requires_a_complete_positive_identity() {
        let valid = parse_sync_reply(r#"{"ok":true,"cityReadinessV1":{
            "state":"ready","cityId":34,"cityUid":1026,"regionId":6
        }}"#).unwrap();
        let Some(CityReadinessObservation::Ready { city }) = valid.city_readiness_v1 else {
            panic!("expected finalized city");
        };
        assert_eq!((city.city_id.get(), city.city_uid.get(), city.region_id.get()), (34, 1026, 6));
        for invalid in [
            r#"{"ok":true}"#,
            r#"{"ok":true,"cityReadinessV1":null}"#,
            r#"{"ok":true,"cityReadinessV1":{"state":"ready","cityId":34,"cityUid":0,"regionId":6}}"#,
            r#"{"ok":true,"cityReadinessV1":{"state":"ready","cityId":34,"regionId":6}}"#,
        ] {
            assert!(parse_sync_reply(invalid).unwrap().city_readiness_v1.is_none());
        }
    }

    #[test]
    fn sync_accepts_only_valid_allowlisted_engine_observations() {
        use simoder_scripting::EngineEventPayload;
        let reply = parse_sync_reply(r#"{
            "ok": true,
            "engineEventsV1": [
                {"event":"game-loaded"},
                {"event":"region-updated"},
                {"event":"simulation-beats","count":42},
                {"event":"simulation-beats","count":0},
                {"event":"simulation-beats","count":4097},
                {"event":"resource-overlay-mounted"}
            ]
        }"#).unwrap();
        let observations = reply.engine_events_v1.into_iter()
            .filter_map(UiEngineObservation::engine_payload).collect::<Vec<_>>();
        assert_eq!(observations, [
            EngineEventPayload::GameLoaded,
            EngineEventPayload::RegionUpdated,
            EngineEventPayload::SimulationBeats { count: 42 },
        ]);
        assert!(parse_sync_reply(r#"{"ok":true}"#).unwrap().engine_events_v1.is_empty());
        let oversized = serde_json::json!({
            "ok": true,
            "engineEventsV1": vec![serde_json::json!({"event": "game-loaded"}); 33]
        });
        assert!(parse_sync_reply(&oversized.to_string()).unwrap().engine_events_v1.is_empty());
        assert!(parse_sync_reply(r#"{"ok":true,"engineEventsV1":[{"event":"simulation-beats"}]}"#)
            .unwrap().engine_events_v1.is_empty());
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
