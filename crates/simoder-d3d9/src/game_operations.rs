#![forbid(unsafe_code)]

//! Versioned requests for the native host's background game operations.

use std::borrow::Cow;
use std::num::NonZeroU32;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::game_operation_state::{OperationId, parse_capture_id};

pub(crate) const ROUTER: &str = include_str!("game_operation_router.js");
pub(crate) const MAX_REQUEST_BYTES: usize = 16 * 1024;
pub(crate) const MAX_TIMEOUT_MS: u32 = 8_000;

const ROUTED: &[&str] = &[
    "observe",
    "regions",
    "region-details",
    "region-templates",
    "world-units",
    "world-unit",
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
const AUTHORIZED_ROUTES: &[&str] = &["enter-menu", "skip-intro", "operation-status"];
const LOAD_CITY: &str = "load-city";
const SANDBOX_ROUTES: &[&str] = &[
    LOAD_CITY,
    "save-city",
    "return-to-menu",
    "close-game",
    "move-camera",
    "select-tool",
];
const MISSING_SEAM: &[&str] = &[
    "click",
    "drag",
    "build-road",
    "assign-zone",
    "place-building",
];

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
    Unavailable(&'static str),
    Executor(String),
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
    SkipIntro {},
    LoadCity {
        region_id: NonZeroU32,
        city_id: NonZeroU32,
        city_uid: Option<NonZeroU32>,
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
}

/// Exact game-side sandbox authorized by the operator of this Simoder process.
#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SandboxTarget {
    region_id: NonZeroU32,
    city_id: NonZeroU32,
    city_uid: NonZeroU32,
}

impl SandboxTarget {
    /// Read the optional locally configured scope. Malformed input grants nothing.
    #[cfg(all(windows, not(test)))]
    pub(crate) fn configured() -> Option<Self> {
        let value = std::env::var("SIMODER_AUTOMATION_SANDBOX").ok()?;
        (value.len() <= 256).then_some(())?;
        serde_json::from_str(&value).ok()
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

impl ScopedOperation {
    /// Create the private first-stage packet for the retail save-and-quit sequence.
    pub(crate) fn prepare_exit_save(&self, sandbox: Option<SandboxTarget>) -> Option<String> {
        match self {
            Self::ReturnToMenu {} | Self::CloseGame {} => {
                Some(json!({"op":"save-before-exit", "target":sandbox?}).to_string())
            }
            _ => None,
        }
    }

    /// Return whether the action requires a configured city before it can dispatch.
    pub(crate) fn requires_sandbox(&self) -> bool {
        matches!(
            self,
            Self::LoadCity { .. }
                | Self::SaveCity {}
                | Self::ReturnToMenu {}
                | Self::CloseGame {}
                | Self::MoveCamera { .. }
                | Self::SelectTool { .. }
        )
    }

    /// Return the locally scoped router packet. Status inspection has no game-side packet.
    pub(crate) fn router_packet(
        &self,
        sandbox: Option<SandboxTarget>,
    ) -> Result<Option<Cow<'static, str>>, &'static str> {
        match self {
            Self::EnterMenu {} => Ok(Some(r#"{"op":"enter-menu"}"#.into())),
            Self::SkipIntro {} => Ok(Some(r#"{"op":"skip-intro"}"#.into())),
            Self::OperationStatus { .. } | Self::CaptureFrame { .. } | Self::CaptureStatus { .. } => Ok(None),
            Self::SaveCity {} => sandbox_router_packet("save-city", sandbox),
            Self::ReturnToMenu {} => sandbox_router_packet("return-to-menu", sandbox),
            Self::CloseGame {} => sandbox_router_packet("close-game", sandbox),
            Self::LoadCity {
                region_id,
                city_id,
                city_uid,
            } => {
                let approved = sandbox.ok_or("No automation Sandbox is configured in Simoder")?;
                if *region_id != approved.region_id
                    || *city_id != approved.city_id
                    || city_uid.is_some_and(|uid| uid != approved.city_uid)
                {
                    return Err("The requested city is outside the configured automation Sandbox");
                }
                Ok(Some(
                    json!({"op":LOAD_CITY, "target":approved})
                        .to_string()
                        .into(),
                ))
            }
            Self::MoveCamera { x, y, z, rotate } => {
                let approved = sandbox.ok_or("No automation Sandbox is configured in Simoder")?;
                if ![x, y, z]
                    .into_iter()
                    .all(|coordinate| coordinate.is_finite())
                    || rotate.is_some_and(|angle| !angle.is_finite())
                {
                    return Err("The camera target is outside the game's numeric range");
                }
                Ok(Some(
                    json!({"op":"move-camera", "target":approved,
                        "x":x, "y":y, "z":z, "rotate":rotate})
                    .to_string()
                    .into(),
                ))
            }
            Self::SelectTool {
                tool_id,
                deselect,
                road_draw_type,
            } => {
                let approved = sandbox.ok_or("No automation Sandbox is configured in Simoder")?;
                if *deselect == tool_id.is_some()
                    || road_draw_type.is_some_and(|mode| *deselect || mode > 4)
                {
                    return Err("Supply a tool ID and optional road mode, or request deselection");
                }
                Ok(Some(
                    json!({"op":"select-tool", "target":approved,
                    "toolId":tool_id, "deselect":deselect, "roadDrawType":road_draw_type})
                    .to_string()
                    .into(),
                ))
            }
        }
    }
}

/// Attach the locally approved city to a fixed action with no caller-supplied arguments.
fn sandbox_router_packet(
    op: &'static str,
    sandbox: Option<SandboxTarget>,
) -> Result<Option<Cow<'static, str>>, &'static str> {
    let target = sandbox.ok_or("No automation Sandbox is configured in Simoder")?;
    Ok(Some(json!({"op":op, "target":target}).to_string().into()))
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

/// Submit a validated packet to a host-owned evaluator. The caller supplies data only.
pub(crate) fn dispatch(
    request: &[u8],
    timeout_ms: u32,
    sandbox_configured: bool,
    evaluate: impl FnOnce(&'static str, &str, u32) -> Result<String, String>,
) -> Result<String, DispatchError> {
    if request.is_empty() || request.len() > MAX_REQUEST_BYTES || timeout_ms == 0 {
        return Err(DispatchError::Invalid);
    }
    let packet: Value = serde_json::from_slice(request).map_err(|_| DispatchError::Invalid)?;
    let op = packet
        .get("op")
        .and_then(Value::as_str)
        .ok_or(DispatchError::Invalid)?;
    if op == "capabilities" && packet.as_object().is_some_and(|fields| fields.len() == 1) {
        let capture_ready = renderer_observed();
        let routes: Vec<&str> = ROUTED
            .iter()
            .copied()
            .chain(capture_ready.then_some("capture-frame"))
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
                "routes": routes,
                "authorizedRoutes": authorized,
                "blockedMissingScope": missing_scope,
                "blockedMissingSeam": MISSING_SEAM,
                "captureFrame": if capture_ready { "renderer" } else { "no_frame" },
                "ownedCaptureReceipts": true,
                "runtimeQualified": false
            }
        })
        .to_string());
    }
    if op == "capture-frame" {
        let CaptureRequest {
            target: _target, ..
        } = serde_json::from_slice(request).map_err(|_| DispatchError::Invalid)?;
        return capture_frame(timeout_ms.min(MAX_TIMEOUT_MS))
            .ok_or(DispatchError::Unavailable("no_frame"));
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
    if MISSING_SEAM.contains(&op) {
        return Err(DispatchError::Unavailable(
            "Simoder has no qualified background seam for this operation",
        ));
    }
    let operation: Operation =
        serde_json::from_slice(request).map_err(|_| DispatchError::Invalid)?;
    if !operation.validate() {
        return Err(DispatchError::Invalid);
    }
    let packet = serde_json::to_string(&packet).map_err(|_| DispatchError::Invalid)?;
    evaluate(ROUTER, &packet, timeout_ms.min(MAX_TIMEOUT_MS)).map_err(DispatchError::Executor)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoped_schema_allows_only_named_front_end_work_and_status() {
        for (packet, expected) in [
            (r#"{"op":"enter-menu"}"#, Some(r#"{"op":"enter-menu"}"#)),
            (r#"{"op":"skip-intro"}"#, Some(r#"{"op":"skip-intro"}"#)),
            (
                r#"{"op":"operation-status","operationId":"0000000100000001"}"#,
                None,
            ),
        ] {
            let request = serde_json::from_str::<ScopedOperation>(packet).unwrap();
            if let ScopedOperation::OperationStatus { operation_id } = request {
                assert_eq!(operation_id.wire(), "0000000100000001");
            }
            assert_eq!(request.router_packet(None).unwrap().as_deref(), expected);
        }
        for invalid in [
            r#"{"op":"enter-menu","extra":true}"#,
            r#"{"op":"operation-status","operationId":"1"}"#,
            r#"{"op":"operation-status","operationId":"0000000000000001"}"#,
            r#"{"op":"load-city","regionId":0,"cityId":2}"#,
            r#"{"op":"save-before-exit"}"#,
        ] {
            assert!(serde_json::from_str::<ScopedOperation>(invalid).is_err());
        }
    }

    #[test]
    fn load_uses_only_the_configured_region_box_and_uid() {
        let sandbox =
            serde_json::from_str::<SandboxTarget>(r#"{"regionId":6,"cityId":34,"cityUid":1026}"#)
                .unwrap();
        let correct = serde_json::from_str::<ScopedOperation>(
            r#"{"op":"load-city","regionId":6,"cityId":34}"#,
        )
        .unwrap();
        assert!(correct.requires_sandbox());
        assert!(correct.router_packet(None).is_err());
        let approved = correct.router_packet(Some(sandbox)).unwrap().unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&approved).unwrap()["target"]["cityUid"],
            1026
        );
        for request in [
            r#"{"op":"load-city","regionId":7,"cityId":34}"#,
            r#"{"op":"load-city","regionId":6,"cityId":35}"#,
            r#"{"op":"load-city","regionId":6,"cityId":34,"cityUid":1027}"#,
        ] {
            let requested = serde_json::from_str::<ScopedOperation>(request).unwrap();
            assert!(requested.router_packet(Some(sandbox)).is_err());
        }
        let no_authority = dispatch(
            br#"{"op":"load-city"}"#,
            100,
            true,
            |_, _, _| unreachable!(),
        );
        assert!(matches!(no_authority, Err(DispatchError::Unavailable(_))));
    }

    #[test]
    fn camera_move_requires_a_local_scope_and_finite_engine_coordinates() {
        let sandbox =
            serde_json::from_str::<SandboxTarget>(r#"{"regionId":6,"cityId":34,"cityUid":1026}"#)
                .unwrap();
        let camera = serde_json::from_str::<ScopedOperation>(
            r#"{"op":"move-camera","x":10,"y":50,"z":-12,"rotate":90}"#,
        )
        .unwrap();
        assert!(camera.requires_sandbox());
        assert!(camera.router_packet(None).is_err());
        let packet = camera.router_packet(Some(sandbox)).unwrap().unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&packet).unwrap()["target"]["cityUid"],
            1026
        );

        let overflow = serde_json::from_str::<ScopedOperation>(
            r#"{"op":"move-camera","x":1e60,"y":50,"z":-12}"#,
        );
        assert!(overflow.is_err() || overflow.unwrap().router_packet(Some(sandbox)).is_err());
        assert!(matches!(
            dispatch(
                br#"{"op":"move-camera"}"#,
                100,
                true,
                |_, _, _| unreachable!()
            ),
            Err(DispatchError::Unavailable(_))
        ));
    }

    #[test]
    fn menu_return_requires_a_confirmed_save_and_a_fresh_permit() {
        let sandbox =
            serde_json::from_str::<SandboxTarget>(r#"{"regionId":6,"cityId":34,"cityUid":1026}"#)
                .unwrap();
        let request = ScopedOperation::ReturnToMenu {};
        assert!(request.requires_sandbox());
        assert!(request.router_packet(None).is_err());
        let prepare = request.prepare_exit_save(Some(sandbox)).unwrap();
        assert_eq!(
            ScopedOperation::CloseGame {}.prepare_exit_save(Some(sandbox)),
            Some(prepare.clone())
        );
        assert_eq!(
            serde_json::from_str::<Value>(&prepare).unwrap(),
            json!({"op":"save-before-exit", "target":sandbox})
        );

        let failed_save = r#"{"ok":false,"dispatched":true,"error":"save unconfirmed"}"#;
        let reply = exit_after_save(
            "save",
            "exit",
            || panic!("checked exit authority after a failed save"),
            |packet| {
                assert_eq!(packet, "save");
                Ok(failed_save.into())
            },
        )
        .unwrap();
        assert_eq!(reply, failed_save);

        let confirm = r#"{"ok":true,"result":{"saved":true,"cityUid":"1026"}}"#;
        let reply = exit_after_save(
            "save",
            "exit",
            || false,
            |packet| {
                assert_eq!(packet, "save");
                Ok(confirm.into())
            },
        )
        .unwrap();
        let result = &serde_json::from_str::<Value>(&reply).unwrap()["result"];
        assert_eq!(result["saved"], true);
        assert_eq!(result["queued"], false);
        assert_eq!(result["exitDispatchState"], "cancelled");

        let mut calls = Vec::new();
        let reply = exit_after_save(
            "save",
            "exit",
            || true,
            |packet| {
                calls.push(packet.to_owned());
                Ok(if packet == "save" {
                    confirm.into()
                } else {
                    r#"{"ok":true,"result":{"queued":true}}"#.into()
                })
            },
        )
        .unwrap();
        assert_eq!(calls, ["save", "exit"]);
        assert_eq!(
            serde_json::from_str::<Value>(&reply).unwrap()["result"]["queued"],
            true
        );
    }

    /// Unknown fields, unrestricted commands and unavailable seams never call the game.
    #[test]
    fn refuses_unsupported_requests_before_dispatch() {
        for request in [
            br#"{"op":"observe","script":"dangerous"}"#.as_slice(),
            br#"{"op":"eval-ui-bridge","method":"PostGameCommand","verb":"anything"}"#,
            br#"{"op":"eval-ui-bridge","method":"RequestGameData","verb":"CreateRegion/example"}"#,
            br#"{"op":"capture-frame","target":"console"}"#,
            br#"{"op":"drag","captureId":"stale"}"#,
            br#"{"op":"load-city","regionId":1,"cityId":2,"argument":"3"}"#,
            br#"{"op":"enter-menu"}"#,
            br#"{"op":"skip-intro"}"#,
        ] {
            assert!(
                dispatch(request, 100, false, |_, _, _| panic!(
                    "packet reached evaluator"
                ))
                .is_err()
            );
        }
    }

    /// Accepted calls use the embedded function and a bounded deadline.
    #[test]
    fn executor_errors_and_unavailable_reasons_are_preserved() {
        let captured = dispatch(
            br#"{"op":"capture-frame","target":"auto"}"#,
            100,
            false,
            |_, _, _| unreachable!(),
        );
        assert!(matches!(
            captured,
            Err(DispatchError::Unavailable("no_frame"))
        ));

        let failed = dispatch(br#"{"op":"observe"}"#, 100, false, |_, _, _| {
            Err("executor fault".into())
        });
        assert!(
            matches!(failed, Err(DispatchError::Executor(message)) if message == "executor fault")
        );
    }

    /// The caller can supply request data only.
    #[test]
    fn dispatch_owns_the_script_and_deadline() {
        let response = dispatch(
            br#"{"op":"observe"}"#,
            u32::MAX,
            false,
            |script, args, timeout| {
                assert_eq!(script, ROUTER);
                assert_eq!(args, r#"{"op":"observe"}"#);
                assert_eq!(timeout, MAX_TIMEOUT_MS);
                Ok(r#"{"ok":true,"result":{}}"#.into())
            },
        );
        assert!(response.is_ok());
    }
}
