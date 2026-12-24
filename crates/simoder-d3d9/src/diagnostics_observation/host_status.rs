//! `host-status` observation: host version, verified game build, and host feature availability.

use serde_json::{Value, json};

use super::OBSERVATION_API_VERSION;
use crate::config::SUPPORTED_GAME_VERSION;
use crate::pe::BuildAssessment;

/// Verified game-build facts published by the loader at bootstrap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BuildInfo {
    /// Lowercase SHA-256 hex digest of the full game executable.
    pub file_sha256: String,
    /// Lowercase SHA-256 hex digest of the **raw on-disk** `.text` section bytes, when present.
    /// Not the loaded/relocated in-memory `.text` digest.
    pub text_sha256: Option<String>,
    /// Whether the full file digest matched `SUPPORTED_GAME_FILE_SHA256`.
    pub verified_file: bool,
    /// Whether the raw on-disk `.text` digest matched `SUPPORTED_GAME_DISK_TEXT_SHA256`.
    pub verified_text: bool,
}

impl BuildInfo {
    /// Project a loader [`BuildAssessment`] into the observation's verified-build facts.
    #[cfg_attr(test, allow(dead_code))]
    pub(crate) fn from_assessment(build: &BuildAssessment) -> Self {
        Self {
            file_sha256: build.file_sha256.clone(),
            text_sha256: build.text_sha256.clone(),
            verified_file: build.verified_retail_file,
            verified_text: build.verified_retail_text,
        }
    }

    /// Render the `game` object, or `null` when the loader has not published an assessment.
    fn to_json(&self) -> Value {
        json!({
            "supportedVersion": SUPPORTED_GAME_VERSION,
            "fileSha256": self.file_sha256,
            "textSha256": self.text_sha256,
            "verifiedFile": self.verified_file,
            "verifiedText": self.verified_text,
        })
    }
}

/// Build the `host-status` observation payload.
///
/// `build` is `None` until the loader publishes its [`BuildAssessment`]. `features` reports host
/// feature availability: `gameAutomation` is always `true` because the automation host surface is
/// compiled into every build; `eawebkitInspector` reflects the target; and `diagnosticSeams` reports
/// the current runtime arming state of the generic inert diagnostic seams (layer-scaling override
/// mask and render-capture sink). No diagnostic probe is a Cargo feature: every seam is disarmed
/// (`armed: false`, `mask: 0`) until an admitted diagnostic mod arms it.
pub(crate) fn host_status_value(observed_at_unix_ms: u64, build: Option<&BuildInfo>) -> Value {
    let (layer_armed, layer_mask, capture_armed) = crate::diagnostic_seams::status();
    json!({
        "available": true,
        "schemaVersion": 1,
        "observedAtUnixMs": observed_at_unix_ms,
        "hostVersion": env!("CARGO_PKG_VERSION"),
        "game": build.map(BuildInfo::to_json),
        "features": {
            "gameAutomation": true,
            "eawebkitInspector": cfg!(all(windows, target_arch = "x86")),
            "diagnosticSeams": {
                "layerScalingArmed": layer_armed,
                "layerScalingMask": layer_mask,
                "renderCaptureArmed": capture_armed,
            },
        },
        "resourceBridgeReady": crate::resource_bridge::is_resource_bridge_ready(),
        "observation": {
            "apiVersion": OBSERVATION_API_VERSION,
            "kinds": super::OBSERVATION_KINDS,
            "maxRequestBytes": super::limits().max_request_bytes,
            "maxResponseBytes": super::limits().max_response_bytes,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_status_reports_build_features_and_limits() {
        let build = BuildInfo {
            file_sha256: "a".repeat(64),
            text_sha256: Some("b".repeat(64)),
            verified_file: true,
            verified_text: true,
        };
        let value = host_status_value(1234, Some(&build));
        assert_eq!(value["available"], true);
        assert_eq!(value["schemaVersion"], 1);
        assert_eq!(value["observedAtUnixMs"], 1234);
        assert_eq!(value["game"]["supportedVersion"], SUPPORTED_GAME_VERSION);
        assert_eq!(value["game"]["verifiedFile"], true);
        assert_eq!(value["game"]["verifiedText"], true);
        assert_eq!(value["features"]["gameAutomation"], true);
        assert_eq!(
            value["features"]["diagnosticSeams"]["layerScalingArmed"],
            false
        );
        assert_eq!(value["features"]["diagnosticSeams"]["layerScalingMask"], 0);
        assert_eq!(
            value["features"]["diagnosticSeams"]["renderCaptureArmed"],
            false
        );
        for retired in [
            "rtDump",
            "engineHookProbe",
            "zoningGridProbe",
            "surfaceLaneProbe",
            "layerProbe",
        ] {
            assert!(
                value["features"].get(retired).is_none(),
                "retired probe feature flag '{retired}' must not be published"
            );
        }
        assert_eq!(value["observation"]["apiVersion"], 1);
        assert_eq!(
            value["observation"]["maxRequestBytes"],
            super::super::MAX_OBSERVATION_REQUEST_BYTES
        );
        assert_eq!(
            value["observation"]["maxResponseBytes"],
            super::super::MAX_OBSERVATION_RESPONSE_BYTES
        );
        let kinds = value["observation"]["kinds"].as_array().expect("kinds");
        assert_eq!(kinds.len(), 5);
        assert!(kinds.iter().any(|kind| kind == "surface-lane"));
    }

    #[test]
    fn host_status_reports_null_game_before_build_publication() {
        let value = host_status_value(5, None);
        assert!(value["game"].is_null());
        assert_eq!(value["available"], true);
    }
}
