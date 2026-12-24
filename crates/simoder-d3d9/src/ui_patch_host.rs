#![forbid(unsafe_code)]

//! Generic declarative DOM patch transport DTOs for the Simoder-Base applicator
//! executed inside verified `EAWebKit` and `WebView2` view contexts (`SimCity.exe 10.3.6.0`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use simoder_mods::{UiPatchDescriptor, UiPatchEvent, UiViewObservation};

use crate::region_engine::claim_ratings::ClaimOverlayPayload;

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

/// Coarse UI phase family that decides which [`crate::chunk_renderer::ChunkWorldSpace`] is active.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UiViewPhase {
    /// Launcher/main menu: no playable city is in the chunk renderer.
    MainMenu,
    /// Region selection/view: the chunk renderer shows the `8192 m` region world.
    RegionView,
    /// In-game city HUD/options or the managed native city observation (`ingame.hud`,
    /// `ingame.options`, `city`): the chunk renderer must show the active city's world space.
    CityView,
    /// Loading/launcher/unknown phases that do not decide a world-space transition.
    Other,
}

/// Classify the EAWebKit UI observation phase into the world-space family it implies.
///
/// The Base phase observer (`phase-observer.js::detectPhase`) emits `main.menu`, `launcher.menu`,
/// `loading`, `ingame.options` or `ingame.hud`; the managed native observation emits `city` and
/// `main_menu`. The region aliases keep compatibility with the earlier region-view phase spellings.
/// Returning [`UiViewPhase::CityView`] for `ingame.hud`, `ingame.options` and `city` is what lets
/// the sync loop restore `ChunkWorldSpace::City` after Region View.
pub(crate) fn classify_ui_view_phase(phase: &str) -> UiViewPhase {
    match phase {
        "main.menu" | "main_menu" => UiViewPhase::MainMenu,
        "region" | "region.view" | "region_view" => UiViewPhase::RegionView,
        "ingame.hud" | "ingame.options" | "city" => UiViewPhase::CityView,
        _ => UiViewPhase::Other,
    }
}

/// Read-only view probe packet sent to identify an active ready EAWebKit view without mutating DOM.
pub const UI_OBSERVE_PACKET_JSON: &str = r#"{"op":"observe"}"#;

/// Maximum serialized raw-asset UI bootstrap packet accepted by the x86 EAWebKit bridge.
///
/// The raw CSS/font/layout bootstrap for the installed retail UI was observed at 604,491 bytes
/// (BND-08); the historical 128 KiB cap rejected it before Base could mount. The bound stays well
/// below unbounded payloads while covering the delivered raw asset closure.
pub const MAX_UI_BOOTSTRAP_PACKET_BYTES: usize = 4 * 1024 * 1024;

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
    /// Generic mod-requested UI actions (`actionId -> enabled`). Action ids are owned by
    /// Simoder-Base UI; the host only carries owner-bound requests and never interprets them.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub ui_actions: BTreeMap<String, bool>,
    /// Raw validated custom-template claim data; Base UI composes and applies the retail row.
    /// Omitted on retail/Vanilla runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claim_overlay: Option<&'a ClaimOverlayPayload>,
    /// Optional host-provided Base UI event budgets (`{ events: {...} }`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limits: Option<Value>,
    /// Legacy pre-composed CSS transport, retained only for compatibility with older tests/renderers.
    /// Production host packets use `gameCssRaw`; the host no longer composes stylesheets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game_css: Option<&'a str>,
    /// Legacy pre-composed `.layout` transport (compatibility only); production uses `gameLayoutsRaw`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub game_layouts: BTreeMap<String, Value>,
    /// Raw game stylesheet/font/asset payload; Base UI composes and sanitizes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game_css_raw: Option<&'a GameCssRaw>,
    /// Raw declarative `.layout` resources and reference mapping; Base UI inlines them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game_layouts_raw: Option<&'a RawGameLayouts>,
}

/// One raw stylesheet delivered for Base-owned composition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawStylesheet {
    /// Uppercase 8-digit hex stylesheet instance identifier.
    pub instance: String,
    /// Raw stylesheet source text.
    pub text: String,
}

/// Raw font bytes delivered for Base-owned `@font-face` composition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawFont {
    /// Uppercase 8-digit hex font instance identifier.
    pub instance: String,
    /// Standard base64 raw OpenType/TrueType bytes.
    pub bytes_base64: String,
}

/// Raw asset bytes delivered for Base-owned URL rewriting/inlining.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawAsset {
    /// HTTP MIME type.
    pub mime: String,
    /// Standard base64 raw asset bytes.
    pub bytes_base64: String,
}

/// Raw game asset payload from the host read-only asset index; Base owns every transformation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GameCssRaw {
    /// `"inline"` (Launcher fallback) or `"rewrite"` (AppWindow/WebView2).
    pub mode: String,
    /// Raw stylesheet texts in cascade order.
    pub stylesheets: Vec<RawStylesheet>,
    /// Raw font resources.
    #[serde(default)]
    pub fonts: Vec<RawFont>,
    /// Raw image assets keyed by sanitized virtual path.
    #[serde(default)]
    pub assets: BTreeMap<String, RawAsset>,
}

/// Base-to-host request describing the raw game assets Base needs for composition.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GameAssetsRequest {
    /// Requested stylesheet instance identifiers.
    #[serde(default)]
    pub stylesheets: Vec<u32>,
    /// Whether all indexed font resources should be delivered.
    #[serde(default)]
    pub fonts: bool,
    /// Requested virtual asset paths (for inline data-URI composition).
    #[serde(default)]
    pub assets: Vec<String>,
    /// `"inline"` or `"rewrite"`.
    #[serde(default)]
    pub mode: String,
}

/// Raw `.layout` resources plus requested reference mapping delivered by the host asset index.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawGameLayouts {
    /// Requested layout key (including `simoder:` aliases) -> target reference string.
    #[serde(default)]
    pub references: BTreeMap<String, String>,
    /// Raw layout JSON resources keyed by reference path or instance hex.
    #[serde(default)]
    pub resources: BTreeMap<String, Value>,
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
    /// `environment` from installed data; the id identifies the player's
    /// region save and joins to nothing in `SimCityDataEP1.package`.
    #[serde(default)]
    pub active_region_template: Option<String>,
    /// City slot (`uid`) of the box the player selected in the reported region, if any.
    ///
    /// The city saves live under `<regionId>/<cityUid>/`, so this identity is what lets the loader
    /// adopt the environment of the city being entered instead of every saved city in the region
    /// Absent while nothing is selected yet, and also when the region
    /// details that map a box id to its `uid` did not load.
    #[serde(default)]
    pub active_city_uid: Option<String>,
    /// Optional JS-side failure message when `ok == false`.
    #[serde(default)]
    pub error: Option<String>,
    /// True when the active DOM view (e.g. Launcher) lacks native SimCity CSS stylesheets.
    #[serde(default)]
    pub needs_game_css: bool,
    /// Raw game assets Base UI requests from the host for its own composition.
    #[serde(default)]
    pub game_assets_request_v1: Option<GameAssetsRequest>,
    /// Base-owned Claim City overlay outcome for bounded host logging.
    #[serde(default)]
    pub claim_overlay_v1: Option<ClaimOverlayStatus>,
}

/// Bounded outcome of Base UI's Claim City overlay application.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaimOverlayStatus {
    /// `"applied"`, `"registry-missing"` or `"error"`.
    pub status: String,
    /// Number of template rows applied.
    #[serde(default)]
    pub templates: usize,
    /// Number of city rows applied.
    #[serde(default)]
    pub cities: usize,
    /// Bounded error message when `status == "error"`.
    #[serde(default)]
    pub message: Option<String>,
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
        self.completed <= self.total
            && match self.stage {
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
fn deserialize_ui_engine_events<'de, D>(
    deserializer: D,
) -> Result<Vec<UiEngineObservation>, D::Error>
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
    build_sync_packet_full(revision, reload_gen, patches, BTreeMap::new())
}

/// Collect layout references from composed patches without inspecting widget semantics.
fn collect_patch_layout_refs(patches: &[UiPatchDescriptor]) -> Vec<String> {
    fn push_ref(raw: &str, out: &mut Vec<String>) {
        let trimmed = raw.trim();
        if !trimmed.is_empty() && !out.iter().any(|existing| existing == trimmed) {
            out.push(trimmed.to_string());
        }
    }
    fn walk_value(val: &Value, out: &mut Vec<String>) {
        match val {
            Value::Object(obj) => {
                if let Some(src) = obj.get("source").and_then(Value::as_str) {
                    push_ref(src, out);
                }
                if obj.get("kind").and_then(Value::as_str) == Some("game_layout")
                    && let Some(v) = obj.get("value").and_then(Value::as_str)
                {
                    push_ref(v, out);
                }
                if let Some(refs) = obj.get("layoutRefs").and_then(Value::as_array) {
                    for item in refs {
                        if let Some(r) = item.as_str() {
                            push_ref(r, out);
                        }
                    }
                }
                for key in ["itemLayoutPath", "panelLayoutPath"] {
                    if let Some(sub_ref) = obj.get(key).and_then(Value::as_str) {
                        push_ref(sub_ref, out);
                    }
                }
                for child in obj.values() {
                    walk_value(child, out);
                }
            }
            Value::Array(arr) => {
                for item in arr {
                    walk_value(item, out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for patch in patches {
        walk_value(&Value::Object(patch.node.0.clone()), &mut out);
    }
    out
}

/// Collect raw `.layout` resource keys nested in a raw layout payload without merging or inlining.
fn collect_nested_layout_refs(node: &Value, out: &mut Vec<String>) {
    fn push_ref(raw: &str, out: &mut Vec<String>) {
        let trimmed = raw.trim();
        if !trimmed.is_empty()
            && !trimmed.eq_ignore_ascii_case("none")
            && !out.iter().any(|e| e == trimmed)
        {
            out.push(trimmed.to_string());
        }
    }
    match node {
        Value::Object(obj) => {
            if let Some(path) = obj.get("layoutPath").and_then(Value::as_str) {
                push_ref(path, out);
            }
            for key in ["itemLayoutPath", "panelLayoutPath"] {
                if let Some(path) = obj.get(key).and_then(Value::as_str) {
                    push_ref(path, out);
                }
            }
            for child in obj.values() {
                collect_nested_layout_refs(child, out);
            }
        }
        Value::Array(arr) => {
            for item in arr {
                collect_nested_layout_refs(item, out);
            }
        }
        _ => {}
    }
}

/// Bundle the raw `.layout` resource closure for requested references; Base owns inlining.
fn collect_raw_layouts(
    requests: &[(String, String)],
    resolver: &dyn Fn(&str) -> Option<Value>,
) -> RawGameLayouts {
    let mut payload = RawGameLayouts::default();
    for (key, target) in requests {
        if payload
            .references
            .insert(key.clone(), target.clone())
            .is_some()
        {
            continue;
        }
        let base = target.split('#').next().unwrap_or(target);
        if payload.resources.contains_key(base) {
            continue;
        }
        let Some(raw) = resolver(base) else {
            continue;
        };
        let mut nested = Vec::new();
        collect_nested_layout_refs(&raw, &mut nested);
        payload.resources.insert(base.to_string(), raw);
        for child in nested {
            let child_base = child.split('#').next().unwrap_or(&child).to_string();
            if payload.resources.contains_key(&child_base) {
                continue;
            }
            if let Some(child_raw) = resolver(&child_base) {
                let mut more = Vec::new();
                collect_nested_layout_refs(&child_raw, &mut more);
                payload.resources.insert(child_base, child_raw);
                for nested_ref in more {
                    let nested_base = nested_ref
                        .split('#')
                        .next()
                        .unwrap_or(&nested_ref)
                        .to_string();
                    if payload.resources.contains_key(&nested_base) {
                        continue;
                    }
                    if let Some(nested_raw) = resolver(&nested_base) {
                        payload.resources.insert(nested_base, nested_raw);
                    }
                }
            }
        }
    }
    payload
}

/// Collect raw declarative `.layout` resources referenced by patch nodes; Base inlines them.
pub fn collect_referenced_game_layouts(
    patches: &[UiPatchDescriptor],
    resolver: impl Fn(&str) -> Option<Value>,
) -> RawGameLayouts {
    let refs = collect_patch_layout_refs(patches);
    let requests: Vec<(String, String)> = refs.into_iter().map(|r| (r.clone(), r)).collect();
    collect_raw_layouts(&requests, &resolver)
}

/// Bundle raw `.layout` resources for all references used by active patches, loading status and
/// known native slots. The host only resolves the asset scope; Base performs `#controlID` selection,
/// recursive `layoutPath` inlining, module merging and child ID namespacing.
pub(crate) fn prepare_native_ui(
    patches: &[UiPatchDescriptor],
    script: &str,
    game_view: bool,
    resolver: impl Fn(&str) -> Option<Value>,
) -> RawGameLayouts {
    let catalog = native_control_catalog(script);
    let target_for = |reference: &str| -> String {
        if let Some(alias) = reference.strip_prefix("simoder:") {
            catalog
                .as_ref()
                .and_then(|catalog| catalog.get(alias).cloned())
                .unwrap_or_else(|| reference.to_string())
        } else {
            reference.to_string()
        }
    };
    let mut keys = collect_patch_layout_refs(patches);
    const LOADING_BAR: &str = "Layouts/Region/ProgressBar_horizontal.js";
    if game_view && script.contains("loading.status") {
        keys.push(LOADING_BAR.to_string());
    }
    if game_view {
        for (view_name, default_ref) in [
            ("ingame.options", "Layouts/GlobalUI2.js#212665064"),
            ("main.menu", "0x4C4E6600#237051648"),
        ] {
            if patches
                .iter()
                .any(|p| p.view == view_name && p.slot == "menu.actions")
            {
                keys.push(default_ref.to_string());
            }
        }
    }
    if !patches.is_empty() && catalog.is_some() {
        for key in ["launcher.close", "launcher.minimize", "tree.folder"] {
            keys.push(format!("simoder:{key}"));
        }
    }
    let mut seen = BTreeMap::new();
    let mut requests = Vec::new();
    for key in keys {
        if key.is_empty() || seen.contains_key(&key) {
            continue;
        }
        let target = target_for(&key);
        if target.starts_with("simoder:") {
            continue;
        }
        seen.insert(key.clone(), ());
        requests.push((key, target));
    }
    collect_raw_layouts(&requests, &resolver)
}

/// Serialize a bounded [`UiSyncRequest`] packet with hot-reload generation and generic UI actions.
pub fn build_sync_packet_full(
    revision: u64,
    reload_gen: u64,
    patches: &[UiPatchDescriptor],
    ui_actions: BTreeMap<String, bool>,
) -> Result<String, String> {
    build_sync_packet_ext(
        revision,
        reload_gen,
        patches,
        ui_actions,
        None,
        BTreeMap::new(),
        None,
    )
}

/// Serialize a bounded [`UiSyncRequest`] packet carrying raw game assets and raw `.layout` resources.
pub fn build_sync_packet_raw(
    revision: u64,
    reload_gen: u64,
    patches: &[UiPatchDescriptor],
    ui_actions: BTreeMap<String, bool>,
    game_css_raw: Option<&GameCssRaw>,
    game_layouts_raw: Option<&RawGameLayouts>,
    claim_overlay: Option<&ClaimOverlayPayload>,
) -> Result<String, String> {
    serde_json::to_string(&UiSyncRequest {
        op: "sync",
        revision,
        reload_gen,
        patches,
        ui_actions,
        claim_overlay,
        limits: crate::base_limits::ui_packet_limits(),
        game_css: None,
        game_layouts: BTreeMap::new(),
        game_css_raw,
        game_layouts_raw,
    })
    .map_err(|e| format!("failed serializing UI sync packet: {e}"))
}

/// Serialize a legacy pre-composed [`UiSyncRequest`] packet (compatibility transport for older
/// renderers and transport tests; production paths use [`build_sync_packet_raw`]).
pub fn build_sync_packet_ext(
    revision: u64,
    reload_gen: u64,
    patches: &[UiPatchDescriptor],
    ui_actions: BTreeMap<String, bool>,
    game_css: Option<&str>,
    game_layouts: BTreeMap<String, Value>,
    claim_overlay: Option<&ClaimOverlayPayload>,
) -> Result<String, String> {
    serde_json::to_string(&UiSyncRequest {
        op: "sync",
        revision,
        reload_gen,
        patches,
        ui_actions,
        claim_overlay,
        limits: None,
        game_css,
        game_layouts,
        game_css_raw: None,
        game_layouts_raw: None,
    })
    .map_err(|e| format!("failed serializing UI sync packet: {e}"))
}

/// Build the raw CSS/font/asset payload for a Base asset request from the read-only host index.
pub fn build_game_css_raw(request: &GameAssetsRequest) -> Option<GameCssRaw> {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;

    let provider = crate::app_windows::game_assets::shared_game_assets()?;
    let mut stylesheets = Vec::new();
    for &instance in &request.stylesheets {
        if let Some(text) = provider.read_stylesheet(instance) {
            stylesheets.push(RawStylesheet {
                instance: format!("{instance:08X}"),
                text,
            });
        }
    }
    let mut fonts = Vec::new();
    if request.fonts {
        for instance in provider.font_instances() {
            if let Some((_mime, bytes)) = provider.read_font(instance) {
                fonts.push(RawFont {
                    instance: format!("{instance:08X}"),
                    bytes_base64: STANDARD.encode(bytes),
                });
            }
        }
    }
    let mut assets = BTreeMap::new();
    for path in &request.assets {
        if let Some((mime, bytes)) = provider.read_asset(path) {
            let clean = crate::app_windows::game_assets::sanitize_virtual_asset_path(path)
                .unwrap_or_else(|| path.clone());
            assets.insert(
                clean,
                RawAsset {
                    mime: mime.to_string(),
                    bytes_base64: STANDARD.encode(bytes),
                },
            );
        }
    }
    Some(GameCssRaw {
        mode: if request.mode == "inline" {
            "inline".to_string()
        } else {
            "rewrite".to_string()
        },
        stylesheets,
        fonts,
        assets,
    })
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
        assert!(
            layouts
                .references
                .contains_key("Layouts/GlobalUI2.js#212665064")
        );
        assert!(layouts.references.contains_key("0x4C4E6600#237051648"));
        assert!(
            prepare_native_ui(&patches, "", false, |_| { Some(serde_json::json!({})) })
                .references
                .is_empty()
        );
    }

    #[test]
    fn game_loading_status_resolves_its_native_layout_without_mod_patches() {
        let expected = "Layouts/Region/ProgressBar_horizontal.js";
        assert!(
            prepare_native_ui(&[], "loading.status", true, |key| {
                (key == expected).then(|| serde_json::json!({"native": true}))
            })
            .references
            .contains_key(expected)
        );
        assert!(
            prepare_native_ui(&[], "loading.status", false, |_| {
                Some(serde_json::json!({}))
            })
            .references
            .is_empty()
        );
    }

    #[test]
    fn loading_work_uses_only_valid_counts_from_documented_stages() {
        for (stage, completed, total, valid) in [
            ("launcher-panels", 2, 3, true),
            ("launcher-data", 3, 4, true),
            ("launcher-panels", 2, 4, false),
            ("launcher-data", 5, 4, false),
            ("launcher-data", 0, 0, false),
            ("waiting", 1, 2, false),
        ] {
            let reply = serde_json::json!({
                "ok": true, "loadingWorkV1": {"stage": stage, "completed": completed, "total": total}
            });
            let parsed = parse_sync_reply(&reply.to_string()).unwrap();
            assert_eq!(
                parsed.loading_work_v1.is_some_and(|work| work.is_valid()),
                valid
            );
        }
    }

    #[test]
    fn ui_view_phases_classify_city_and_region_transitions() {
        for phase in ["ingame.hud", "ingame.options", "city"] {
            assert_eq!(
                classify_ui_view_phase(phase),
                UiViewPhase::CityView,
                "{phase}"
            );
        }
        for phase in ["main.menu", "main_menu"] {
            assert_eq!(
                classify_ui_view_phase(phase),
                UiViewPhase::MainMenu,
                "{phase}"
            );
        }
        for phase in ["region", "region.view", "region_view"] {
            assert_eq!(
                classify_ui_view_phase(phase),
                UiViewPhase::RegionView,
                "{phase}"
            );
        }
        for phase in [
            "loading",
            "launcher.menu",
            "updater",
            "ingame.options.extra",
        ] {
            assert_eq!(classify_ui_view_phase(phase), UiViewPhase::Other, "{phase}");
        }
    }

    #[test]
    fn city_readiness_requires_a_complete_positive_identity() {
        let valid = parse_sync_reply(
            r#"{"ok":true,"cityReadinessV1":{
            "state":"ready","cityId":34,"cityUid":1026,"regionId":6
        }}"#,
        )
        .unwrap();
        let Some(CityReadinessObservation::Ready { city }) = valid.city_readiness_v1 else {
            panic!("expected finalized city");
        };
        assert_eq!(
            (
                city.city_id.get(),
                city.city_uid.get(),
                city.region_id.get()
            ),
            (34, 1026, 6)
        );
        for invalid in [
            r#"{"ok":true}"#,
            r#"{"ok":true,"cityReadinessV1":null}"#,
            r#"{"ok":true,"cityReadinessV1":{"state":"ready","cityId":34,"cityUid":0,"regionId":6}}"#,
            r#"{"ok":true,"cityReadinessV1":{"state":"ready","cityId":34,"regionId":6}}"#,
        ] {
            assert!(
                parse_sync_reply(invalid)
                    .unwrap()
                    .city_readiness_v1
                    .is_none()
            );
        }
    }

    #[test]
    fn sync_accepts_only_valid_allowlisted_engine_observations() {
        use simoder_scripting::EngineEventPayload;
        let reply = parse_sync_reply(
            r#"{
            "ok": true,
            "engineEventsV1": [
                {"event":"game-loaded"},
                {"event":"region-updated"},
                {"event":"simulation-beats","count":42},
                {"event":"simulation-beats","count":0},
                {"event":"simulation-beats","count":4097},
                {"event":"resource-overlay-mounted"}
            ]
        }"#,
        )
        .unwrap();
        let observations = reply
            .engine_events_v1
            .into_iter()
            .filter_map(UiEngineObservation::engine_payload)
            .collect::<Vec<_>>();
        assert_eq!(
            observations,
            [
                EngineEventPayload::GameLoaded,
                EngineEventPayload::RegionUpdated,
                EngineEventPayload::SimulationBeats { count: 42 },
            ]
        );
        assert!(
            parse_sync_reply(r#"{"ok":true}"#)
                .unwrap()
                .engine_events_v1
                .is_empty()
        );
        let oversized = serde_json::json!({
            "ok": true,
            "engineEventsV1": vec![serde_json::json!({"event": "game-loaded"}); 33]
        });
        assert!(
            parse_sync_reply(&oversized.to_string())
                .unwrap()
                .engine_events_v1
                .is_empty()
        );
        assert!(
            parse_sync_reply(r#"{"ok":true,"engineEventsV1":[{"event":"simulation-beats"}]}"#)
                .unwrap()
                .engine_events_v1
                .is_empty()
        );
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
        assert_eq!(layouts.references.len(), 3);
        assert!(layouts.references.contains_key("input-ref"));
        assert!(layouts.references.contains_key("button-ref"));
        assert!(layouts.references.contains_key("tray-ref"));
        assert!(!layouts.references.contains_key("query"));
        assert!(layouts.resources.contains_key("input-ref"));
        assert!(layouts.resources.contains_key("button-ref"));
        assert!(layouts.resources.contains_key("tray-ref"));
        assert!(!layouts.resources.contains_key("query"));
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

#[cfg(test)]
mod raw_bootstrap_packet_bound_tests {
    use super::MAX_UI_BOOTSTRAP_PACKET_BYTES;

    #[test]
    #[allow(clippy::assertions_on_constants)]
    fn raw_bootstrap_packet_bound_covers_observed_bundle() {
        // Observed live BND-08 bootstrap packet for the retail UI (2026-12-24).
        assert!(MAX_UI_BOOTSTRAP_PACKET_BYTES >= 604_491);
        assert!(MAX_UI_BOOTSTRAP_PACKET_BYTES <= 8 * 1024 * 1024);
    }
}
