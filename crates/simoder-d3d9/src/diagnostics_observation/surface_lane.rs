//! `surface-lane` observation: always-on bounded compiled-surface lane ring.

use serde_json::Value;

use super::ObservationError;

/// Return the current bounded compiled-surface lane ring snapshot.
pub(crate) fn snapshot_at(observed_at_unix_ms: u64) -> Result<Value, ObservationError> {
    let snapshot = crate::resource_bridge::surface_observation::snapshot(observed_at_unix_ms);
    serde_json::to_value(snapshot).map_err(|error| {
        ObservationError::operation(format!("failed serializing surface-lane snapshot: {error}"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource_bridge::surface_observation::{
        self, SURFACE_LANE_OBSERVATION_SCHEMA_VERSION,
    };
    use crate::resource_bridge::surface_targets::SurfaceLaneReport;

    #[test]
    fn snapshot_exposes_the_documented_shape_and_records_mounts() {
        let report = SurfaceLaneReport::default();
        surface_observation::record_mount(4242, 3, &report, None);
        let value = snapshot_at(5555).unwrap();
        assert_eq!(value["available"], true);
        assert_eq!(
            value["schemaVersion"],
            SURFACE_LANE_OBSERVATION_SCHEMA_VERSION
        );
        assert_eq!(value["observedAtUnixMs"], 5555);
        assert_eq!(value["capacity"], 8);
        assert!(value["count"].as_u64().unwrap() >= 1);
        assert!(value["nextSequence"].as_u64().unwrap() >= 1);
        assert!(value["events"].is_array());
        let events = value["events"].as_array().unwrap();
        let recorded = events
            .iter()
            .find(|event| event["recordedAtUnixMs"] == 4242)
            .expect("recorded mount event");
        assert_eq!(recorded["declaredResources"], 3);
        assert_eq!(recorded["compiled"], 0);
        assert_eq!(recorded["profile"], Value::Null);
        assert_eq!(recorded["renderScript"], Value::Null);
    }
}
