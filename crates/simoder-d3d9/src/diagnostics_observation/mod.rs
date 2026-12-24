#![forbid(unsafe_code)]

//! Generic read-only host observations for native mods.
//!
//! The observation surface is intentionally shaped as bounded, host-owned data rather than
//! per-diagnostic tool handlers: the host owns extraction, redaction and limits; a mod owns its
//! tool schemas, filtering and presentation. All five kinds (`host-status`, `region-load`,
//! `surface-lane`, `runtime`, `logs`) are compiled in the default/release feature set and never
//! call the game or EAWebKit thread.

use std::path::Path;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use serde_json::Value;

use crate::pe::BuildAssessment;

mod host_status;
mod logs;
mod runtime;
mod surface_lane;

/// Version of the observation API semantics exposed in `host-status.observation.apiVersion`.
pub(crate) const OBSERVATION_API_VERSION: u32 = 1;
/// Default maximum accepted UTF-8 request bytes for one observation call (`64 KiB`).
pub(crate) const MAX_OBSERVATION_REQUEST_BYTES: usize = 64 * 1024;
/// Default maximum response bytes for one observation call (`256 KiB`).
pub(crate) const MAX_OBSERVATION_RESPONSE_BYTES: usize = 256 * 1024;
/// Environment override for [`ObservationLimits::max_request_bytes`].
pub(crate) const OBSERVATION_REQUEST_LIMIT_ENV: &str = "SIMODER_OBSERVATION_MAX_REQUEST_BYTES";
/// Environment override for [`ObservationLimits::max_response_bytes`].
pub(crate) const OBSERVATION_RESPONSE_LIMIT_ENV: &str = "SIMODER_OBSERVATION_MAX_RESPONSE_BYTES";
/// Smallest accepted request limit (`1 KiB`).
pub(crate) const MIN_OBSERVATION_REQUEST_BYTES: usize = 1024;
/// Safety ceiling for an operator request limit (`16 MiB`, one bounded host buffer).
pub(crate) const MAX_OBSERVATION_REQUEST_SAFETY_BYTES: usize = 16 * 1024 * 1024;
/// Smallest accepted response limit (`4 KiB`).
pub(crate) const MIN_OBSERVATION_RESPONSE_BYTES: usize = 4 * 1024;
/// Safety ceiling for an operator response limit (`16 MiB`, one bounded host buffer).
pub(crate) const MAX_OBSERVATION_RESPONSE_SAFETY_BYTES: usize = 16 * 1024 * 1024;

/// Safety byte bounds in effect for one observation request/response pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ObservationLimits {
    /// Accepted UTF-8 request bytes.
    pub(crate) max_request_bytes: usize,
    /// Response bytes written to the caller buffer.
    pub(crate) max_response_bytes: usize,
}

impl ObservationLimits {
    /// Resolve limits from explicit override strings; absent/invalid values use the defaults and
    /// accepted values clamp to the documented safety ranges.
    pub(crate) fn from_values(request: Option<&str>, response: Option<&str>) -> Self {
        fn parse(value: Option<&str>, default: usize, min: usize, max: usize) -> usize {
            value
                .and_then(|raw| raw.trim().parse::<usize>().ok())
                .map_or(default, |bytes| bytes.clamp(min, max))
        }
        Self {
            max_request_bytes: parse(
                request,
                MAX_OBSERVATION_REQUEST_BYTES,
                MIN_OBSERVATION_REQUEST_BYTES,
                MAX_OBSERVATION_REQUEST_SAFETY_BYTES,
            ),
            max_response_bytes: parse(
                response,
                MAX_OBSERVATION_RESPONSE_BYTES,
                MIN_OBSERVATION_RESPONSE_BYTES,
                MAX_OBSERVATION_RESPONSE_SAFETY_BYTES,
            ),
        }
    }

    /// Resolve limits from the process environment.
    pub(crate) fn from_env() -> Self {
        let request = std::env::var(OBSERVATION_REQUEST_LIMIT_ENV).ok();
        let response = std::env::var(OBSERVATION_RESPONSE_LIMIT_ENV).ok();
        Self::from_values(request.as_deref(), response.as_deref())
    }
}

/// Effective process-lifetime observation limits (environment read once).
pub(crate) fn limits() -> ObservationLimits {
    static LIMITS: OnceLock<ObservationLimits> = OnceLock::new();
    *LIMITS.get_or_init(ObservationLimits::from_env)
}
/// Stable list of observation kinds available in this build.
pub(crate) const OBSERVATION_KINDS: [&str; 5] = [
    "host-status",
    "region-load",
    "surface-lane",
    "runtime",
    "logs",
];

/// Failure of one observation request; mapped to an `SdResult` by the ABI callback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ObservationError {
    /// Malformed kind/request or unknown request fields.
    Invalid(String),
    /// Host-side read/serialization failure.
    OperationFailed(String),
}

impl ObservationError {
    /// Construct an invalid-request error.
    fn invalid(reason: impl Into<String>) -> Self {
        Self::Invalid(reason.into())
    }

    /// Construct a host-side operation failure.
    fn operation(reason: impl Into<String>) -> Self {
        Self::OperationFailed(reason.into())
    }
}

/// Build assessment published by the loader at bootstrap (`None` before publication).
static BUILD_INFO: Mutex<Option<host_status::BuildInfo>> = Mutex::new(None);

/// Publish the loader's verified-game-build assessment for `host-status` observations.
///
/// Called once during x86 bootstrap after the runtime boots; `None` publishes an unassessed
/// host (`game: null`).
#[cfg_attr(test, allow(dead_code))]
pub(crate) fn publish_build_assessment(build: Option<&BuildAssessment>) {
    *BUILD_INFO.lock() = build.map(host_status::BuildInfo::from_assessment);
}

/// Read the published build assessment, if any.
fn build_info() -> Option<host_status::BuildInfo> {
    BUILD_INFO.lock().clone()
}

/// Current Unix time in milliseconds.
pub(crate) fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| u64::try_from(duration.as_millis()).ok())
        .unwrap_or(0)
}

/// Reject a non-empty request for the fixed-shape observations.
fn ensure_empty_request(kind: &str, request: &Value) -> Result<(), ObservationError> {
    match request.as_object() {
        Some(object) if object.is_empty() => Ok(()),
        _ => Err(ObservationError::invalid(format!(
            "{kind} accepts only an empty JSON object request"
        ))),
    }
}

/// Evaluate one read-only observation request.
///
/// `kind` is the already-validated ASCII token; `request` is a parsed JSON value; `logs_dir` is
/// the host-owned logs directory from the active owner (used only by `logs`).
pub(crate) fn snapshot(
    kind: &str,
    request: &Value,
    logs_dir: &Path,
) -> Result<Value, ObservationError> {
    let now = now_unix_ms();
    match kind {
        "host-status" => {
            ensure_empty_request(kind, request)?;
            Ok(host_status::host_status_value(now, build_info().as_ref()))
        }
        "region-load" => {
            ensure_empty_request(kind, request)?;
            Ok(crate::region_engine::load_diagnostics::load_diagnostics_snapshot())
        }
        "surface-lane" => {
            ensure_empty_request(kind, request)?;
            surface_lane::snapshot_at(now)
        }
        "runtime" => {
            ensure_empty_request(kind, request)?;
            runtime::snapshot_at(now)
        }
        "logs" => logs::snapshot(request, logs_dir, now),
        _ => Err(ObservationError::invalid(format!(
            "unknown observation kind '{kind}'"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tempfile::tempdir;

    #[test]
    fn unknown_kind_and_non_empty_fixed_requests_are_rejected() {
        let root = tempdir().unwrap();
        assert!(matches!(
            snapshot("unknown", &json!({}), root.path()),
            Err(ObservationError::Invalid(_))
        ));
        assert!(matches!(
            snapshot("host-status", &json!({"extra": true}), root.path()),
            Err(ObservationError::Invalid(_))
        ));
        assert!(matches!(
            snapshot("region-load", &json!([]), root.path()),
            Err(ObservationError::Invalid(_))
        ));
    }

    #[test]
    fn fixed_observations_return_their_documented_shapes() {
        let root = tempdir().unwrap();
        let status = snapshot("host-status", &json!({}), root.path()).unwrap();
        assert_eq!(status["available"], true);
        assert_eq!(status["schemaVersion"], 1);
        assert_eq!(status["observation"]["kinds"].as_array().unwrap().len(), 5);
        let region = snapshot("region-load", &json!({}), root.path()).unwrap();
        assert_eq!(region["available"], true);
        assert_eq!(region["capacity"], 32);
        assert!(region["entries"].is_array());
        let surface = snapshot("surface-lane", &json!({}), root.path()).unwrap();
        assert_eq!(surface["available"], true);
        assert_eq!(surface["capacity"], 8);
        let runtime = snapshot("runtime", &json!({}), root.path()).unwrap();
        assert_eq!(runtime["available"], false);
        assert_eq!(runtime["reason"], "loader-not-ready");
    }
}
