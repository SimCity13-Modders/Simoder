#![forbid(unsafe_code)]

//! Versioned requests for the native host's background game operations.

use std::borrow::Cow;
use std::num::NonZeroU32;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use simoder_core::parse_tgi;
use simoder_formats::symbol_dictionary::find_resource_by_tgi;

use crate::automation_scope::{AutomationScope, Scope};
use crate::game_operation_state::{OperationId, parse_capture_id};

pub(crate) const ROUTER: &str = include_str!("game_operation_router.js");
/// Default maximum UTF-8 request bytes accepted by one game operation (`64 KiB`).
pub(crate) const MAX_REQUEST_BYTES: usize = 64 * 1024;
/// Default maximum operation timeout in milliseconds (`30 s`).
pub(crate) const MAX_TIMEOUT_MS: u32 = 30_000;
/// Environment override for [`GameOperationLimits::max_request_bytes`].
pub(crate) const GAME_OPERATION_REQUEST_LIMIT_ENV: &str =
    "SIMODER_GAME_OPERATION_MAX_REQUEST_BYTES";
/// Environment override for [`GameOperationLimits::max_timeout_ms`].
pub(crate) const GAME_OPERATION_TIMEOUT_LIMIT_ENV: &str = "SIMODER_GAME_OPERATION_TIMEOUT_MS";
/// Safety floor for an operator request limit (`1 KiB`).
pub(crate) const MIN_REQUEST_BYTES: usize = 1024;
/// Safety ceiling for an operator request limit (`16 MiB`).
pub(crate) const MAX_REQUEST_SAFETY_BYTES: usize = 16 * 1024 * 1024;
/// Safety floor for an operator timeout limit (`1 s`).
pub(crate) const MIN_TIMEOUT_MS: u32 = 1_000;
/// Safety ceiling for an operator timeout limit (`120 s`).
pub(crate) const MAX_TIMEOUT_SAFETY_MS: u32 = 120_000;

/// Effective request-size and timeout policy for the game-operation surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct GameOperationLimits {
    /// Accepted request byte count.
    pub(crate) max_request_bytes: usize,
    /// Longest timeout a caller may request (longer caller values clamp to this cap).
    pub(crate) max_timeout_ms: u32,
}

impl GameOperationLimits {
    /// Resolve limits from explicit override strings; invalid values use defaults and accepted
    /// values clamp to the documented safety ranges.
    pub(crate) fn from_values(request: Option<&str>, timeout: Option<&str>) -> Self {
        let max_request_bytes = request
            .and_then(|raw| raw.trim().parse::<usize>().ok())
            .map_or(MAX_REQUEST_BYTES, |bytes| {
                bytes.clamp(MIN_REQUEST_BYTES, MAX_REQUEST_SAFETY_BYTES)
            });
        let max_timeout_ms = timeout
            .and_then(|raw| raw.trim().parse::<u32>().ok())
            .map_or(MAX_TIMEOUT_MS, |ms| {
                ms.clamp(MIN_TIMEOUT_MS, MAX_TIMEOUT_SAFETY_MS)
            });
        Self {
            max_request_bytes,
            max_timeout_ms,
        }
    }

    /// Resolve limits from the process environment.
    pub(crate) fn from_env() -> Self {
        let request = std::env::var(GAME_OPERATION_REQUEST_LIMIT_ENV).ok();
        let timeout = std::env::var(GAME_OPERATION_TIMEOUT_LIMIT_ENV).ok();
        Self::from_values(request.as_deref(), timeout.as_deref())
    }

    /// Project the effective limits into the capabilities reply.
    fn to_json(self) -> Value {
        json!({
            "maxRequestBytes": self.max_request_bytes,
            "maxTimeoutMs": self.max_timeout_ms,
        })
    }
}

/// Effective process-lifetime game-operation limits (environment read once).
pub(crate) fn limits() -> GameOperationLimits {
    static LIMITS: OnceLock<GameOperationLimits> = OnceLock::new();
    *LIMITS.get_or_init(GameOperationLimits::from_env)
}

/// Negotiated version of the owner-bound game-operation contract.
///
/// The module lifecycle ABI stays at v2; this number versions the *operation* surface a client
/// negotiates through `capabilities`. A client that does not see a version it understands must
/// treat the owner-bound operations as unavailable instead of dispatching them. Version 1 is the
/// first negotiated surface: typed requests, a per-operation readiness catalogue, an operation
/// handle from the synchronous call and a separate status read.
pub(crate) const CONTRACT_VERSION: u32 = 1;

/// Read-only Simoder-side region-load diagnostics; answered by the shipped loader without a game
/// router call, a sandbox scope, or an authorization permit (`simcity_get_diagnostics`).
const REGION_DIAGNOSTICS: &str = "region-diagnostics";

/// Read-only Simoder-side region runtime snapshot; answered without a game router call, a sandbox
/// scope, or an authorization permit.
const REGION_RUNTIME: &str = "region-runtime";

/// Read-only Simoder-side region mod validation; answered without a game router call, a sandbox
/// scope, or an authorization permit.
const REGION_VALIDATE: &str = "region-validate";

/// Read-only Simoder-side region metadata snapshot; answered without a game router call, a sandbox
/// scope, or an authorization permit.
const REGION_METADATA: &str = "region-metadata";

/// Read-only Simoder-side per-mod settings snapshot; answered without a game router call, a sandbox
/// scope, or an authorization permit.
const MOD_SETTINGS_GET: &str = "mod-settings-get";

/// Owner-bound per-mod settings write; requires an authorization permit but no sandbox scope.
const MOD_SETTINGS_SET: &str = "mod-settings-set";

/// Owner-bound per-mod settings reset; requires an authorization permit but no sandbox scope.
const MOD_SETTINGS_RESET: &str = "mod-settings-reset";

const ROUTED: &[&str] = &[
    "observe",
    REGION_DIAGNOSTICS,
    REGION_RUNTIME,
    REGION_VALIDATE,
    REGION_METADATA,
    MOD_SETTINGS_GET,
    "regions",
    "region-details",
    "region-templates",
    "world-units",
    "world-unit",
    "zone-lots",
    "unit-snapshot",
    "get-build-tools",
    "inspect-ui-tree",
    "query-ui-dom",
    "simoder-ui-state",
    "bridge-telemetry",
    "eval-ui-bridge",
];

const MISSING_SCOPE: &[&str] = &[
    "create-sandbox-region",
    "claim-city",
    "load-city",
    "save-city",
    "return-to-menu",
    "close-game",
    "select-tool",
    "move-camera",
];
/// Generic UI action route forwarded to the Base-owned page handler without host semantics.
const UI_ACTION: &str = "ui-action";
const AUTHORIZED_ROUTES: &[&str] = &[
    "enter-menu",
    UI_ACTION,
    "operation-status",
    MOD_SETTINGS_SET,
    MOD_SETTINGS_RESET,
];
/// The only route gated on a renderer-observed frame rather than on admission.
const CAPTURE_FRAME: &str = "capture-frame";
const LOAD_CITY: &str = "load-city";
const SANDBOX_ROUTES: &[&str] = &[
    LOAD_CITY,
    "create-sandbox-region",
    "claim-city",
    "save-city",
    "return-to-menu",
    "close-game",
    "move-camera",
    "select-tool",
];
/// Concrete reasons reported by the per-operation readiness catalogue.
const SANDBOX_UNCONFIGURED: &str = "sandbox-unconfigured";
const RENDERER_NOT_OBSERVED: &str = "renderer-not-observed";
const MISSING_EXECUTION_SCOPE_REASON: &str = "missing-execution-scope";

/// One named operation in the negotiated contract with its readiness on this host instance.
///
/// `unavailable` is `None` exactly when the host would accept the operation now. The MCP catalog
/// filters tools against this list and reports the reason for every operation it does not publish.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OperationReadiness {
    /// Operation name as the client spells it.
    pub(crate) operation: &'static str,
    /// Concrete refusal reason, or `None` when the operation is ready.
    pub(crate) unavailable: Option<&'static str>,
}

impl OperationReadiness {
    /// Project the entry into the capabilities reply.
    fn to_json(self) -> Value {
        json!({"operation": self.operation, "ready": self.unavailable.is_none(), "reason": self.unavailable})
    }
}

/// Build the complete per-operation readiness catalogue for this host instance.
///
/// The list is exhaustive over the negotiated operation names, so a client can report an
/// unpublished tool's concrete reason instead of inferring it from an absent route.
pub(crate) fn operation_readiness(
    sandbox_configured: bool,
    capture_ready: bool,
) -> Vec<OperationReadiness> {
    let mut catalogue = Vec::new();
    let mut push = |operation: &'static str, unavailable: Option<&'static str>| {
        catalogue.push(OperationReadiness {
            operation,
            unavailable,
        });
    };
    for operation in ROUTED {
        push(operation, None);
    }
    for operation in AUTHORIZED_ROUTES {
        push(operation, None);
    }
    push(
        CAPTURE_FRAME,
        (!capture_ready).then_some(RENDERER_NOT_OBSERVED),
    );
    for operation in SANDBOX_ROUTES {
        push(
            operation,
            (!sandbox_configured).then_some(SANDBOX_UNCONFIGURED),
        );
    }
    for operation in MISSING_SCOPE {
        // The sandbox mutations are catalogued above by scope readiness; only the operations with
        // no execution-time scope at all remain here.
        if SANDBOX_ROUTES.contains(operation) {
            continue;
        }
        push(operation, Some(MISSING_EXECUTION_SCOPE_REASON));
    }
    catalogue
}

/// Strict request for the read-only `region-runtime` snapshot.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RegionRuntimeRequest {
    #[serde(rename = "op")]
    _operation: String,
    #[serde(default)]
    sample_x: Option<f32>,
    #[serde(default)]
    sample_y: Option<f32>,
}

/// Strict request for the read-only `region-validate` snapshot.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RegionValidateRequest {
    #[serde(rename = "op")]
    _operation: String,
    mod_id: String,
}

/// Strict request for the read-only `region-metadata` snapshot.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RegionMetadataRequest {
    #[serde(rename = "op")]
    _operation: String,
    #[serde(default)]
    template: Option<String>,
}

/// Strict request for the read-only `mod-settings-get` snapshot.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ModSettingsGetRequest {
    #[serde(rename = "op")]
    _operation: String,
    #[serde(rename = "modId")]
    mod_id: String,
}

/// Exact request for a renderer frame. No external window identity is accepted.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CaptureRequest {
    #[serde(rename = "op")]
    _operation: String,
    target: Option<CaptureTarget>,
}

/// Both legacy and current selectors name the same game renderer.
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum CaptureTarget {
    Auto,
    Game,
}

/// Shape of one admitted router packet. The host verifies field types before EAWebKit sees it.
#[derive(Deserialize)]
#[serde(
    tag = "op",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Operation {
    Observe {},
    Regions {},
    RegionDetails {
        region_id: u32,
    },
    RegionTemplates {},
    WorldUnits {
        region_id: u32,
        city_id: u32,
        argument: String,
    },
    WorldUnit {
        region_id: u32,
        city_id: u32,
        argument: String,
    },
    /// Reported lot counts for the three RCI zoning tools in the active city.
    ZoneLots {},
    /// Complete keyed unit listing of the active city.
    UnitSnapshot {},
    GetBuildTools {
        category: Option<String>,
    },
    InspectUiTree {
        control_id: Option<u32>,
        max_depth: u32,
        #[serde(rename = "visibleOnly")]
        _visible_only: bool,
        max_nodes: u32,
    },
    QueryUiDom {
        selector: String,
        limit: u32,
        #[serde(rename = "includeComputedStyle")]
        _include_computed_style: bool,
    },
    SimoderUiState {},
    BridgeTelemetry {
        channel: Option<String>,
    },
    EvalUiBridge {
        method: String,
        verb: String,
    },
}

impl Operation {
    /// Validate inputs that would otherwise yield ambiguous identities or unbounded UI work.
    fn validate(&self) -> bool {
        match self {
            Self::RegionDetails { region_id } => *region_id != 0,
            Self::WorldUnits {
                region_id,
                city_id,
                argument,
            }
            | Self::WorldUnit {
                region_id,
                city_id,
                argument,
            } => *region_id != 0 && *city_id != 0 && argument.len() <= 24,
            Self::GetBuildTools { category } | Self::BridgeTelemetry { channel: category } => {
                category.as_ref().is_none_or(|value| value.len() <= 64)
            }
            Self::InspectUiTree {
                control_id,
                max_depth,
                max_nodes,
                ..
            } => *control_id != Some(0) && *max_depth <= 8 && (1..=300).contains(max_nodes),
            Self::QueryUiDom {
                selector, limit, ..
            } => !selector.is_empty() && selector.len() <= 256 && (1..=100).contains(limit),
            Self::EvalUiBridge { method, verb } => {
                method == "RequestGameData"
                    && matches!(
                        verb.as_str(),
                        "LatestBox"
                            | "RegionID"
                            | "ActiveCityUID"
                            | "activeBoxId"
                            | "isLoadingFinalized"
                            | "camera"
                    )
            }
            _ => true,
        }
    }
}

/// Outcome used by the FFI callback. A rejected packet never reaches the owning thread.
#[derive(Debug)]
pub(crate) enum DispatchError {
    Invalid,
    /// Request exceeds the effective request byte cap; the payload carries that cap.
    RequestTooLarge {
        /// Effective maximum request bytes.
        max_request_bytes: usize,
    },
    Unavailable(&'static str),
    Executor(String),
}

/// Default for optional boolean fields that should be enabled when omitted.
const fn default_true() -> bool {
    true
}

/// Named requests admitted only by the owner- and session-bound v7 callback.
#[derive(Deserialize)]
#[serde(
    tag = "op",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum ScopedOperation {
    CaptureFrame {
        #[serde(rename = "target")]
        _target: Option<CaptureTarget>,
    },
    CaptureStatus {
        #[serde(rename = "captureId", deserialize_with = "deserialize_capture_id")]
        capture_id: u64,
    },
    EnterMenu {},
    /// Generic owner-supplied UI action request; semantics (for example `intro.skip`) are Base-owned.
    UiAction {
        action: String,
        #[serde(default = "default_true")]
        enabled: bool,
    },
    LoadCity {
        region_id: NonZeroU32,
        city_id: NonZeroU32,
        city_uid: Option<NonZeroU32>,
        /// Consent id from a previous `pendingConsent` reply.
        #[serde(default, rename = "consentId")]
        consent_id: Option<String>,
    },
    SaveCity {},
    ReturnToMenu {},
    CloseGame {},
    MoveCamera {
        x: f32,
        y: f32,
        z: f32,
        rotate: Option<f32>,
    },
    SelectTool {
        tool_id: Option<NonZeroU32>,
        deselect: bool,
        road_draw_type: Option<u8>,
    },
    OperationStatus {
        #[serde(rename = "operationId", deserialize_with = "parse_operation_id")]
        operation_id: OperationId,
    },
    /// Create a new offline Sandbox region from an active template.
    CreateSandboxRegion {
        template_id: NonZeroU32,
        region_name: String,
    },
    /// Claim an unclaimed city box in an existing Sandbox region.
    ClaimCity {
        region_id: NonZeroU32,
        city_id: NonZeroU32,
        city_name: String,
    },
    /// Persist per-mod settings.
    ///
    /// `win32_game_operations.rs` reads `mod_id`, `values` and `merge`, but compiles only under
    /// `cfg(all(windows, not(test)))`; the per-field `allow(dead_code)` keeps test builds
    /// warning-free while the fields remain the serde wire contract.
    ModSettingsSet {
        #[cfg_attr(test, allow(dead_code))]
        #[serde(rename = "modId")]
        mod_id: String,
        #[cfg_attr(test, allow(dead_code))]
        values: simoder_formats::ModSettingsObject,
        #[cfg_attr(test, allow(dead_code))]
        #[serde(default)]
        merge: bool,
    },
    /// Delete persisted per-mod settings.
    ///
    /// `mod_id` is read by `win32_game_operations.rs` (compiled only under
    /// `cfg(all(windows, not(test)))`), so it is dead code in test builds.
    ModSettingsReset {
        #[cfg_attr(test, allow(dead_code))]
        #[serde(rename = "modId")]
        mod_id: String,
    },
}

/// Exact game-side sandbox authorized by the operator of this Simoder process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SandboxTarget {
    region_id: NonZeroU32,
    city_id: NonZeroU32,
    city_uid: NonZeroU32,
}

impl SandboxTarget {
    /// Build the exact scope from positive identifiers declared by `simoder/config.toon`.
    pub(crate) const fn new(
        region_id: NonZeroU32,
        city_id: NonZeroU32,
        city_uid: NonZeroU32,
    ) -> Self {
        Self {
            region_id,
            city_id,
            city_uid,
        }
    }

    /// Region id of the authorized sandbox city.
    pub(crate) const fn region_id(self) -> u32 {
        self.region_id.get()
    }

    /// Box/city identifier of the authorized sandbox city inside [`Self::region_id`].
    pub(crate) const fn city_id(self) -> u32 {
        self.city_id.get()
    }

    /// City box uid of the authorized sandbox city.
    pub(crate) const fn city_uid(self) -> u32 {
        self.city_uid.get()
    }
}

fn parse_operation_id<'de, D: serde::Deserializer<'de>>(input: D) -> Result<OperationId, D::Error> {
    let text = <&str>::deserialize(input)?;
    OperationId::parse(text).ok_or_else(|| serde::de::Error::custom("Invalid game operation ID"))
}

/// Decode a renderer-issued identity from its canonical text form.
fn deserialize_capture_id<'de, D: serde::Deserializer<'de>>(input: D) -> Result<u64, D::Error> {
    let text = <&str>::deserialize(input)?;
    parse_capture_id(text).ok_or_else(|| serde::de::Error::custom("Invalid capture ID"))
}

/// Why an otherwise well-formed owner-bound request cannot be dispatched.
///
/// The two arms map to different ABI results so the client can distinguish "you are not allowed
/// and may not retry" from "this host or build cannot perform the operation at all".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PacketRefusal {
    /// The caller's request is outside its authorized scope or is inconsistent.
    Denied(&'static str),
    /// The host has no qualified capability for this operation on this build.
    #[allow(dead_code)]
    Unavailable(&'static str),
}

impl PacketRefusal {
    /// The concrete, client-visible reason.
    #[allow(dead_code)]
    pub(crate) const fn reason(self) -> &'static str {
        match self {
            Self::Denied(reason) | Self::Unavailable(reason) => reason,
        }
    }
}

impl ScopedOperation {
    /// Create the private first-stage packet for the retail save-and-quit sequence.
    pub(crate) fn prepare_exit_save(&self, scope: Option<Scope>) -> Option<String> {
        match self {
            Self::ReturnToMenu {} | Self::CloseGame {} => Some(match scope? {
                Scope::Exact(target) => {
                    json!({"op":"save-before-exit", "target":target}).to_string()
                }
                Scope::SandboxClass => {
                    json!({"op":"save-before-exit", "sandboxClass":true}).to_string()
                }
            }),
            _ => None,
        }
    }

    /// Return the exact city a `load-city` dispatch will enter, once admitted.
    ///
    /// In an exact scope this is the configured city. In a sandbox-class scope it is the complete
    /// target the request names, which the router validates against native Sandbox region data
    /// before it posts `loadGame`. Other operations act on the active city and return `None`.
    pub(crate) fn load_dispatch_target(&self, scope: Option<Scope>) -> Option<SandboxTarget> {
        match (self, scope) {
            (Self::LoadCity { .. }, Some(Scope::Exact(target))) => Some(target),
            (
                Self::LoadCity {
                    region_id,
                    city_id,
                    city_uid: Some(city_uid),
                    ..
                },
                Some(Scope::SandboxClass),
            ) => Some(SandboxTarget::new(*region_id, *city_id, *city_uid)),
            _ => None,
        }
    }

    /// Return whether the action requires a configured city before it can dispatch.
    pub(crate) fn requires_sandbox(&self) -> bool {
        matches!(
            self,
            Self::LoadCity { .. }
                | Self::CreateSandboxRegion { .. }
                | Self::ClaimCity { .. }
                | Self::SaveCity {}
                | Self::ReturnToMenu {}
                | Self::CloseGame {}
                | Self::MoveCamera { .. }
                | Self::SelectTool { .. }
        )
    }

    /// Whether this operation is an exit/save action that a consent-admitted active city may
    /// perform even though it is outside the configured Sandbox.
    pub(crate) fn is_exit_operation(&self) -> bool {
        matches!(
            self,
            Self::SaveCity {} | Self::ReturnToMenu {} | Self::CloseGame {}
        )
    }

    /// Build the consented-target packet for `save-city`/`return-to-menu`/`close-game`.
    ///
    /// `consentedTarget` carries the city the host admitted under a consent grant; the router
    /// validates the active city's identity against it instead of the configured Sandbox. The
    /// field is only produced by the host after [`crate::consent::ConsentStore::admit_exit`]
    /// matched the active `(region, cityUid)` to the admitted load.
    pub(crate) fn consented_router_packet(
        &self,
        target: SandboxTarget,
    ) -> Option<Cow<'static, str>> {
        let op = match self {
            Self::SaveCity {} => "save-city",
            Self::ReturnToMenu {} => "return-to-menu",
            Self::CloseGame {} => "close-game",
            _ => return None,
        };
        Some(
            json!({"op":op, "consentedTarget":target})
                .to_string()
                .into(),
        )
    }

    /// First-stage `save-before-exit` packet for a consented exit.
    pub(crate) fn consented_exit_save(&self, target: SandboxTarget) -> Option<String> {
        matches!(self, Self::ReturnToMenu {} | Self::CloseGame {})
            .then(|| json!({"op":"save-before-exit", "consentedTarget":target}).to_string())
    }

    /// Return the locally scoped router packet. Status inspection has no game-side packet.
    ///
    /// An admitted operation that this build cannot perform is reported as
    /// [`PacketRefusal::Unavailable`] with a concrete reason, never as an approximate dispatch.
    pub(crate) fn router_packet(
        &self,
        scope: Option<Scope>,
    ) -> Result<Option<Cow<'static, str>>, PacketRefusal> {
        match self {
            Self::EnterMenu {} => Ok(Some(r#"{"op":"enter-menu"}"#.into())),
            Self::UiAction { action, enabled } => {
                if !simoder_scripting::valid_ui_action_id(action) {
                    return Err(PacketRefusal::Denied(
                        "The UI action identifier must be 1..=64 ASCII letters, digits, dot, underscore, colon or hyphen",
                    ));
                }
                Ok(Some(
                    json!({"op":UI_ACTION, "action":action, "enabled":enabled})
                        .to_string()
                        .into(),
                ))
            }
            Self::OperationStatus { .. }
            | Self::CaptureFrame { .. }
            | Self::CaptureStatus { .. }
            | Self::ModSettingsSet { .. }
            | Self::ModSettingsReset { .. } => Ok(None),
            Self::SaveCity {} => sandbox_router_packet("save-city", scope),
            Self::ReturnToMenu {} => sandbox_router_packet("return-to-menu", scope),
            Self::CloseGame {} => sandbox_router_packet("close-game", scope),
            Self::LoadCity {
                region_id,
                city_id,
                city_uid,
                consent_id,
            } => {
                // The host admission gate consumes the resume id before dispatch;
                // the router packet itself carries only the resolved target.
                let _ = consent_id;
                let scope = scope.ok_or(PacketRefusal::Denied(
                    "No automation Sandbox is configured in Simoder",
                ))?;
                let target = match scope {
                    Scope::Exact(approved) => {
                        if *region_id != approved.region_id
                            || *city_id != approved.city_id
                            || city_uid.is_some_and(|uid| uid != approved.city_uid)
                        {
                            return Err(PacketRefusal::Denied(
                                "The requested city is outside the configured automation Sandbox (an exact city scope admits only its configured regionId/cityId/cityUid; use a sandboxClass-only automation scope to load any claimed Sandbox city)",
                            ));
                        }
                        approved
                    }
                    Scope::SandboxClass => {
                        let city_uid = city_uid.ok_or(PacketRefusal::Denied(
                            "A sandbox-class load requires regionId, cityId and cityUid",
                        ))?;
                        SandboxTarget::new(*region_id, *city_id, city_uid)
                    }
                };
                Ok(Some(
                    json!({"op":LOAD_CITY, "target":target}).to_string().into(),
                ))
            }
            Self::MoveCamera { x, y, z, rotate } => {
                let scope = scope.ok_or(PacketRefusal::Denied(
                    "No automation Sandbox is configured in Simoder",
                ))?;
                if ![x, y, z]
                    .into_iter()
                    .all(|coordinate| coordinate.is_finite())
                    || rotate.is_some_and(|angle| !angle.is_finite())
                {
                    return Err(PacketRefusal::Denied(
                        "The camera target is outside the game's numeric range",
                    ));
                }
                let packet = match scope {
                    Scope::Exact(target) => json!({"op":"move-camera", "target":target,
                        "x":x, "y":y, "z":z, "rotate":rotate}),
                    Scope::SandboxClass => json!({"op":"move-camera", "sandboxClass":true,
                        "x":x, "y":y, "z":z, "rotate":rotate}),
                };
                Ok(Some(packet.to_string().into()))
            }
            Self::SelectTool {
                tool_id,
                deselect,
                road_draw_type,
            } => {
                let scope = scope.ok_or(PacketRefusal::Denied(
                    "No automation Sandbox is configured in Simoder",
                ))?;
                if *deselect == tool_id.is_some()
                    || road_draw_type.is_some_and(|mode| *deselect || mode > 4)
                {
                    return Err(PacketRefusal::Denied(
                        "Supply a tool ID and optional road mode, or request deselection",
                    ));
                }
                let packet = match scope {
                    Scope::Exact(target) => json!({"op":"select-tool", "target":target,
                    "toolId":tool_id, "deselect":deselect, "roadDrawType":road_draw_type}),
                    Scope::SandboxClass => json!({"op":"select-tool", "sandboxClass":true,
                    "toolId":tool_id, "deselect":deselect, "roadDrawType":road_draw_type}),
                };
                Ok(Some(packet.to_string().into()))
            }
            Self::CreateSandboxRegion {
                template_id,
                region_name,
            } => {
                let scope = scope.ok_or(PacketRefusal::Denied(
                    "No automation Sandbox is configured in Simoder",
                ))?;
                if matches!(scope, Scope::Exact(_)) {
                    return Err(PacketRefusal::Denied(
                        "Creating a Sandbox region requires a sandboxClass-only automation scope (automation.sandbox: true and automation.sandboxClass: true with no regionId/cityId/cityUid; explicit identifiers or SIMODER_AUTOMATION_SANDBOX stay exact-city)",
                    ));
                }
                let safe_name = validate_safe_game_name(region_name)?;
                Ok(Some(
                    json!({"op":"create-sandbox-region","templateId":template_id,"regionName":safe_name})
                        .to_string()
                        .into(),
                ))
            }
            Self::ClaimCity {
                region_id,
                city_id,
                city_name,
            } => {
                let scope = scope.ok_or(PacketRefusal::Denied(
                    "No automation Sandbox is configured in Simoder",
                ))?;
                match scope {
                    Scope::SandboxClass => {}
                    Scope::Exact(approved) => {
                        if approved.region_id != *region_id || approved.city_id != *city_id {
                            return Err(PacketRefusal::Denied(
                                "The requested city is outside the configured automation Sandbox (an exact city scope admits only its configured region/city; use a sandboxClass-only automation scope to claim a box in any game-created Sandbox region)",
                            ));
                        }
                    }
                }
                let safe_name = validate_safe_game_name(city_name)?;
                Ok(Some(
                    json!({"op":"claim-city","regionId":region_id,"cityId":city_id,"cityName":safe_name})
                        .to_string()
                        .into(),
                ))
            }
        }
    }
}

/// Validate a caller-supplied region or city name against the strict allowlist.
///
/// The name is trimmed of surrounding whitespace, must be 1..=64 bytes, must contain at least one
/// ASCII alphanumeric character, and every byte must be an ASCII letter, digit, space, hyphen,
/// underscore or dot. Anything else is refused with a concrete reason; this is an allowlist, never
/// a denylist.
fn validate_safe_game_name(raw: &str) -> Result<&str, PacketRefusal> {
    let trimmed = raw.trim();
    let valid = !trimmed.is_empty()
        && trimmed.len() <= 64
        && trimmed.bytes().any(|byte| byte.is_ascii_alphanumeric())
        && trimmed
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b' ' | b'-' | b'_' | b'.'));
    if valid {
        Ok(trimmed)
    } else {
        Err(PacketRefusal::Denied(
            "Region and city names must be 1..=64 ASCII letters, digits, spaces, hyphens, underscores or dots",
        ))
    }
}

/// Active SinglePlayer city identity observed for consent-aware save/exit authorization.
///
/// Each component is optional because the observation sources are partial: the native
/// `city_readiness_v1` observation carries all three identifiers (`RegionID`, active box/city id,
/// `ActiveCityUID`), while the UI-reported region/city strings carry only region and city UID (and
/// are empty outside the main menu). A `None` component is unread, not zero, and
/// [`crate::consent::ConsentStore::admit_exit`] treats it as unobserved rather than mismatching.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ActiveCityIdentity {
    /// Active region id, when observed.
    pub(crate) region_id: Option<u32>,
    /// Active box/city id inside the region, when observed.
    pub(crate) city_id: Option<u32>,
    /// Active city's persistent UID, when observed.
    pub(crate) city_uid: Option<u32>,
}

impl ActiveCityIdentity {
    /// Whether this observation is empty (no component was read).
    pub(crate) const fn is_empty(self) -> bool {
        self.region_id.is_none() && self.city_id.is_none() && self.city_uid.is_none()
    }
}

/// Resolve the active city identity used by the consent-aware exit/save authorization.
///
/// The native `city_readiness_v1` observation (`RegionID`, active box/city id, `ActiveCityUID`) is
/// authoritative for a loaded city, including a retail (non-custom-scope) one where the
/// UI-reported active-region/active-city strings can be empty (`city=-/-/-` regression). The
/// UI-reported identity is a region+UID fallback only: it never supplies the box/city id. Zero and
/// malformed values are unread (`None`).
pub(crate) fn exit_active_identity(
    native: Option<(u32, u32, u32)>,
    ui_region_id: Option<&str>,
    ui_city_uid: Option<&str>,
) -> ActiveCityIdentity {
    let positive = |value: u32| (value != 0).then_some(value);
    if let Some((region_id, city_id, city_uid)) = native {
        let identity = ActiveCityIdentity {
            region_id: positive(region_id),
            city_id: positive(city_id),
            city_uid: positive(city_uid),
        };
        if !identity.is_empty() {
            return identity;
        }
    }
    let parse = |value: Option<&str>| {
        value
            .and_then(|text| text.trim().parse::<u32>().ok())
            .and_then(positive)
    };
    ActiveCityIdentity {
        region_id: parse(ui_region_id),
        city_id: None,
        city_uid: parse(ui_city_uid),
    }
}

/// Attach the locally approved city or the sandbox-class marker to a fixed action without
/// caller-supplied arguments.
///
/// Exact scope keeps the configured target. A sandbox-class scope names no city here: the router
/// resolves the finalized active city on the game thread and validates that it is a claimed
/// SinglePlayer Sandbox city before dispatch.
fn sandbox_router_packet(
    op: &'static str,
    scope: Option<Scope>,
) -> Result<Option<Cow<'static, str>>, PacketRefusal> {
    let scope = scope.ok_or(PacketRefusal::Denied(
        "No automation Sandbox is configured in Simoder",
    ))?;
    let packet = match scope {
        Scope::Exact(target) => json!({"op":op, "target":target}),
        Scope::SandboxClass => json!({"op":op, "sandboxClass":true}),
    };
    Ok(Some(packet.to_string().into()))
}

/// Leave the city only after the engine confirms a save and the permit remains current.
pub(crate) fn exit_after_save(
    save_packet: &str,
    exit_packet: &str,
    authorize_exit: impl FnOnce() -> bool,
    mut evaluate: impl FnMut(&str) -> Result<String, String>,
) -> Result<String, String> {
    let save_reply = evaluate(save_packet)?;
    let save = serde_json::from_str::<Value>(&save_reply).map_err(|error| error.to_string())?;
    if save["ok"] != true || save["result"]["saved"] != true {
        return Ok(save_reply);
    }

    let mut result = save["result"].clone();
    result["queued"] = json!(false);
    if authorize_exit() {
        match evaluate(exit_packet).and_then(|reply| {
            serde_json::from_str::<Value>(&reply).map_err(|error| error.to_string())
        }) {
            Ok(reply) if reply["ok"] == true && reply["result"]["queued"] == true => {
                result["queued"] = json!(true);
                result["exitDispatchState"] = json!("returned");
            }
            Ok(reply) => {
                result["exitDispatchState"] = if reply["dispatched"] == false {
                    json!("rejected")
                } else {
                    json!("indeterminate")
                };
                result["reason"] = reply["error"].clone();
            }
            Err(error) => {
                result["exitDispatchState"] = json!("indeterminate");
                result["reason"] = json!(error);
            }
        }
    } else {
        result["exitDispatchState"] = json!("cancelled");
        result["reason"] = json!("The authorization or deadline expired after saving");
    }
    Ok(json!({"ok":true, "result":result}).to_string())
}

/// Drop top-level members the sender explicitly set to JSON `null`.
///
/// The host still tolerates an envelope that names every optional identity field and sets the
/// unused ones to `null`: such a member carries no value, so it is removed before the
/// per-operation `deny_unknown_fields` decode. Any non-null field the operation does not declare is
/// still rejected, so the accepted request surface stays exactly as narrow as the typed
/// [`Operation`] enum. Current MCP clients send only the members their operation declares.
fn without_absent_members(packet: &mut Value) {
    if let Some(fields) = packet.as_object_mut() {
        fields.retain(|_, value| !value.is_null());
    }
}

/// Submit a validated packet to a host-owned evaluator. The caller supplies data only.
pub(crate) fn dispatch(
    request: &[u8],
    timeout_ms: u32,
    sandbox_configured: bool,
    evaluate: impl FnOnce(&'static str, &str, u32) -> Result<String, String>,
) -> Result<String, DispatchError> {
    dispatch_with_limits(request, timeout_ms, sandbox_configured, evaluate, limits())
}

/// Dispatch with explicit limits (the production entry point uses [`limits`]).
fn dispatch_with_limits(
    request: &[u8],
    timeout_ms: u32,
    sandbox_configured: bool,
    evaluate: impl FnOnce(&'static str, &str, u32) -> Result<String, String>,
    bounds: GameOperationLimits,
) -> Result<String, DispatchError> {
    if request.is_empty() || timeout_ms == 0 {
        return Err(DispatchError::Invalid);
    }
    if request.len() > bounds.max_request_bytes {
        return Err(DispatchError::RequestTooLarge {
            max_request_bytes: bounds.max_request_bytes,
        });
    }
    let mut packet: Value = serde_json::from_slice(request).map_err(|_| DispatchError::Invalid)?;
    // `capabilities` is the one packet whose exact single-member shape is part of the contract.
    let requested_fields = packet.as_object().map_or(0, |fields| fields.len());
    without_absent_members(&mut packet);
    let op = packet
        .get("op")
        .and_then(Value::as_str)
        .ok_or(DispatchError::Invalid)?;
    if op == "capabilities" && requested_fields == 1 {
        let capture_ready = renderer_observed();
        let routes: Vec<&str> = ROUTED
            .iter()
            .copied()
            .chain(capture_ready.then_some(CAPTURE_FRAME))
            .collect();
        let authorized = AUTHORIZED_ROUTES
            .iter()
            .copied()
            .chain(
                sandbox_configured
                    .then_some(SANDBOX_ROUTES)
                    .into_iter()
                    .flatten()
                    .copied(),
            )
            .collect::<Vec<_>>();
        let missing_scope = MISSING_SCOPE
            .iter()
            .copied()
            .filter(|route| !sandbox_configured || !SANDBOX_ROUTES.contains(route))
            .collect::<Vec<_>>();
        return Ok(json!({
            "ok": true,
            "result": {
                "contractVersion": CONTRACT_VERSION,
                "moduleLifecycleAbi": 2,
                "operations": operation_readiness(sandbox_configured, capture_ready)
                    .into_iter()
                    .map(OperationReadiness::to_json)
                    .collect::<Vec<Value>>(),
                "routes": routes,
                "authorizedRoutes": authorized,
                "blockedMissingScope": missing_scope,
                "captureFrame": if capture_ready { "renderer" } else { "no_frame" },
                "ownedCaptureReceipts": true,
                "runtimeQualified": false,
                "limits": bounds.to_json()
            }
        })
        .to_string());
    }
    if op == "capture-frame" {
        let CaptureRequest {
            target: _target, ..
        } = serde_json::from_value(packet).map_err(|_| DispatchError::Invalid)?;
        return capture_frame(timeout_ms.min(bounds.max_timeout_ms))
            .ok_or(DispatchError::Unavailable("no_frame"));
    }
    // `region-diagnostics` reads the process-local bounded ring in `load_diagnostics`; it never
    // reaches the game evaluator and needs no sandbox scope, authorization permit, or session grant.
    if op == REGION_DIAGNOSTICS {
        return Ok(json!({
            "ok": true,
            "result": crate::region_engine::load_diagnostics::load_diagnostics_snapshot()
        })
        .to_string());
    }
    // The three read-only region routes below answer from the shipped loader and never reach the
    // game evaluator; they need no sandbox scope, authorization permit, or session grant.
    if op == REGION_RUNTIME {
        let RegionRuntimeRequest {
            sample_x, sample_y, ..
        } = serde_json::from_value(packet).map_err(|_| DispatchError::Invalid)?;
        if sample_x.is_some() != sample_y.is_some()
            || sample_x.is_some_and(|value| !value.is_finite())
            || sample_y.is_some_and(|value| !value.is_finite())
        {
            return Err(DispatchError::Invalid);
        }
        let snapshot =
            crate::region_engine::mcp_introspection::region_runtime_snapshot(sample_x, sample_y);
        return Ok(json!({"ok": true, "result": snapshot}).to_string());
    }
    if op == REGION_VALIDATE {
        let RegionValidateRequest { mod_id, .. } =
            serde_json::from_value(packet).map_err(|_| DispatchError::Invalid)?;
        let game_root = crate::proxy_ffi::global_simoder_runtime().game_root();
        let snapshot = crate::region_engine::mcp_introspection::validate_region_mod_snapshot(
            game_root.as_deref(),
            &mod_id,
        )
        .map_err(DispatchError::Unavailable)?;
        return Ok(json!({"ok": true, "result": snapshot}).to_string());
    }
    if op == REGION_METADATA {
        let RegionMetadataRequest { template, .. } =
            serde_json::from_value(packet).map_err(|_| DispatchError::Invalid)?;
        if template
            .as_ref()
            .is_some_and(|value| value.is_empty() || value.len() > 128)
        {
            return Err(DispatchError::Invalid);
        }
        let snapshot =
            crate::region_engine::mcp_introspection::region_metadata_snapshot(template.as_deref());
        return Ok(json!({"ok": true, "result": snapshot}).to_string());
    }
    if op == MOD_SETTINGS_GET {
        let ModSettingsGetRequest { mod_id, .. } =
            serde_json::from_value(packet).map_err(|_| DispatchError::Invalid)?;
        let game_root = crate::proxy_ffi::global_simoder_runtime().game_root();
        let snapshot = crate::region_engine::mcp_introspection::get_mod_settings_snapshot(
            game_root.as_deref(),
            &mod_id,
        )
        .map_err(DispatchError::Executor)?;
        return Ok(json!({"ok": true, "result": snapshot}).to_string());
    }
    if AUTHORIZED_ROUTES.contains(&op) || (SANDBOX_ROUTES.contains(&op) && sandbox_configured) {
        return Err(DispatchError::Unavailable(
            "This game operation requires an owner-bound authorization permit",
        ));
    }
    if MISSING_SCOPE.contains(&op) {
        return Err(DispatchError::Unavailable(
            "Simoder has no execution-time authorization scope for this operation",
        ));
    }
    let operation: Operation =
        serde_json::from_value(packet.clone()).map_err(|_| DispatchError::Invalid)?;
    if !operation.validate() {
        return Err(DispatchError::Invalid);
    }
    let cache_catalog = matches!(op, "regions" | "region-details");
    let packet = serde_json::to_string(&packet).map_err(|_| DispatchError::Invalid)?;
    let reply = evaluate(ROUTER, &packet, timeout_ms.min(bounds.max_timeout_ms))
        .map_err(DispatchError::Executor)?;
    let reply = enrich_symbol_fields(&reply);
    #[cfg(all(windows, not(test)))]
    if cache_catalog {
        crate::win32_game_operations::cache_catalog_reply(&reply);
    }
    #[cfg(not(all(windows, not(test))))]
    let _ = cache_catalog;
    Ok(reply)
}

/// Attach optional `"targetSymbol"` to JSON objects carrying a unit/building definition TGI.
///
/// Any object with a string `target` or `definitionTgi` field that resolves to a canonical
/// resource TGI gains an auxiliary `"targetSymbol"` string; unmapped TGIs omit the field so the
/// enrichment is 100% backward-compatible. Unknown replies are returned byte-for-byte unchanged.
pub(crate) fn enrich_symbol_fields(reply: &str) -> String {
    let Ok(mut value) = serde_json::from_str::<Value>(reply) else {
        return reply.to_owned();
    };
    if !enrich_symbol_value(&mut value) {
        return reply.to_owned();
    }
    serde_json::to_string(&value).unwrap_or_else(|_| reply.to_owned())
}

/// Recursively enrich JSON objects that carry a string unit definition TGI.
fn enrich_symbol_value(value: &mut Value) -> bool {
    let mut changed = false;
    match value {
        Value::Object(map) => {
            let symbol = ["target", "definitionTgi"]
                .into_iter()
                .find_map(|field| {
                    map.get(field)
                        .and_then(Value::as_str)
                        .and_then(resource_symbol_for_tgi)
                })
                .map(str::to_owned);
            for child in map.values_mut() {
                changed |= enrich_symbol_value(child);
            }
            if let Some(symbol) = symbol
                && !map.contains_key("targetSymbol")
            {
                map.insert("targetSymbol".into(), Value::String(symbol));
                changed = true;
            }
        }
        Value::Array(items) => {
            for item in items {
                changed |= enrich_symbol_value(item);
            }
        }
        _ => {}
    }
    changed
}

/// Resolve a canonical resource symbol name from one JSON TGI string.
fn resource_symbol_for_tgi(raw: &str) -> Option<&'static str> {
    let tgi = parse_tgi(raw).ok()?;
    find_resource_by_tgi(tgi).map(|entry| entry.symbol)
}

/// Expose capture only on the native host that has run a render callback.
fn renderer_observed() -> bool {
    #[cfg(all(windows, not(test)))]
    return crate::win32_frame_capture::renderer_observed();
    #[cfg(any(not(windows), test))]
    false
}

/// Obtain a renderer frame without sending work to the EAWebKit evaluator.
fn capture_frame(_timeout_ms: u32) -> Option<String> {
    #[cfg(all(windows, not(test)))]
    return crate::win32_frame_capture::capture(_timeout_ms);
    #[cfg(any(not(windows), test))]
    None
}

/// One-line catalogue of the named routes the MCP catalog filters its tools against.
///
/// `contract` is the negotiated operation-contract version the client must understand. `advertised`
/// is exactly what the `capabilities` reply exposes: the routed observations, the
/// always-authorized routes, the sandbox mutations while a local sandbox scope is configured, and
/// `capture-frame` once the renderer has observed a frame. `blocked-*` names the operations the host
/// refuses, so a live log proves both what the MCP can see and what it must not expect. `sandbox`
/// reports the effective scope with its kind and origin (`configured(env)`, `configured(config)`,
/// `class(config)` or `unconfigured`) so a live probe shows which declaration armed the mutation
/// routes and whether it pins one city or admits the Sandbox class.
pub(crate) fn route_catalogue_probe(
    scope: Option<&AutomationScope>,
    capture_ready: bool,
) -> String {
    let mut advertised: Vec<&str> = ROUTED.to_vec();
    advertised.extend_from_slice(AUTHORIZED_ROUTES);
    if scope.is_some() {
        advertised.extend_from_slice(SANDBOX_ROUTES);
    }
    if capture_ready {
        advertised.push(CAPTURE_FRAME);
    }
    let sandbox = scope.map_or_else(
        || "unconfigured".to_owned(),
        |scope| format!("{}({})", scope.scope.describe(), scope.source.as_str()),
    );
    format!(
        "contract={} advertised=[{}] sandbox={} capture-frame={} blocked-missing-scope=[{}]",
        CONTRACT_VERSION,
        advertised.join(","),
        sandbox,
        if capture_ready {
            "advertised"
        } else {
            "after-renderer"
        },
        MISSING_SCOPE.join(","),
    )
}

/// Startup probe of [`route_catalogue_probe`] with the live configuration and readiness gates.
#[cfg(all(windows, not(test)))]
pub(crate) fn startup_route_catalogue() -> String {
    let scope = crate::automation_scope::effective();
    route_catalogue_probe(scope.as_ref(), renderer_observed())
}

#[cfg(test)]
mod tests;
