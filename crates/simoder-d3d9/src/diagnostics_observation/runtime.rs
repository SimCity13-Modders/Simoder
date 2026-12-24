//! `runtime` observation: bounded projection of loader/runtime state without raw files or secrets.

use serde_json::{Value, json};

use super::ObservationError;

/// Schema version of the `runtime` observation payload.
pub(crate) const RUNTIME_OBSERVATION_SCHEMA_VERSION: u32 = 1;

/// Build the `runtime` observation from the live loader snapshot.
///
/// When the loader has not booted (`ModManager` absent), returns an `available:false` object
/// instead of failing so the tool can report a concrete reason. Only the already-public
/// `ModsUiSnapshot` fields, script statuses and `activeRegionId` are included; no raw
/// `config.toon`, `native_trust.toon`, `state.toon`, tokens or files are read or returned.
pub(crate) fn snapshot_at(observed_at_unix_ms: u64) -> Result<Value, ObservationError> {
    let runtime = crate::proxy_ffi::global_simoder_runtime();
    let Some(mut snapshot) = runtime.mods_runtime_snapshot_json() else {
        return Ok(json!({
            "available": false,
            "schemaVersion": RUNTIME_OBSERVATION_SCHEMA_VERSION,
            "observedAtUnixMs": observed_at_unix_ms,
            "reason": "loader-not-ready",
        }));
    };
    let Some(object) = snapshot.as_object_mut() else {
        return Err(ObservationError::operation(
            "runtime snapshot was not a JSON object",
        ));
    };
    object.insert("available".to_owned(), Value::Bool(true));
    object.insert(
        "schemaVersion".to_owned(),
        Value::from(RUNTIME_OBSERVATION_SCHEMA_VERSION),
    );
    object.insert(
        "observedAtUnixMs".to_owned(),
        Value::from(observed_at_unix_ms),
    );
    Ok(snapshot)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unbooted_runtime_is_available_false_without_error() {
        // The test binary never boots the global runtime's ModManager.
        let value = snapshot_at(77).unwrap();
        assert_eq!(value["available"], false);
        assert_eq!(value["schemaVersion"], 1);
        assert_eq!(value["observedAtUnixMs"], 77);
        assert_eq!(value["reason"], "loader-not-ready");
        assert!(value.get("configToon").is_none());
        assert!(value.get("nativeTrustToon").is_none());
    }
}
