//! Pure-Rust building feed validation, generation bump, and live-observation tests.

use simoder_core::Tgi;
use simoder_formats::BuildingRef;

use super::building_feed::{BuildingFeedState, LiveBuildingObservation, RawBuildingInstance};
use super::instance_tests::{CITY_GEN, INSTANCE_REF_1, tower_snapshot, water_target};

#[test]
fn building_feed_validate_instance_reports_typed_errors_and_live_observation_bumps_generation() {
    let mut feed = BuildingFeedState::new();
    assert!(
        feed.validate_instance(INSTANCE_REF_1, water_target())
            .unwrap_err()
            .starts_with("StaleContext")
    );
    let update =
        feed.set_synthetic_instances(CITY_GEN, vec![tower_snapshot(CITY_GEN, 0, 1, 100, 500)]);
    assert!(update.generation_changed && update.changed);
    assert_eq!(feed.city_generation(), CITY_GEN);
    assert!(feed.contains_ref(&BuildingRef::new(CITY_GEN, 0, 1, 100).unwrap()));
    let (parsed, snapshot) = feed
        .validate_instance(INSTANCE_REF_1, water_target())
        .unwrap();
    assert_eq!(parsed.canonical(), INSTANCE_REF_1);
    assert_eq!(snapshot.unit_id, 500);
    assert!(
        feed.validate_instance(
            INSTANCE_REF_1,
            Tgi {
                type_id: 0x00B1_B104,
                group: 1,
                instance: 2,
            }
        )
        .unwrap_err()
        .contains("InstanceNotFound")
    );
    assert!(
        feed.validate_instance("bad", water_target())
            .unwrap_err()
            .contains("InstanceNotFound")
    );

    // A live observation with a new game pointer allocates a new non-zero city generation.
    let update = feed.apply_live_observation(LiveBuildingObservation {
        game_ptr: 0x1234_5678,
        instances: vec![RawBuildingInstance {
            slot: 2,
            stamp: 3,
            uid: 42,
            unit_id: 77,
            entry_index: 1,
            target: water_target(),
            position: [1.0, 2.0, 3.0],
            map_uv: [0.1, 0.2],
        }],
    });
    assert!(update.generation_changed);
    let generation = feed.city_generation();
    assert!(generation > CITY_GEN);
    assert_eq!(feed.instances().len(), 1);
    assert_eq!(
        feed.instances()[0].building_ref,
        format!("{generation}:2:3:42")
    );
    // Same game pointer, unchanged units: no churn.
    let update = feed.apply_live_observation(LiveBuildingObservation {
        game_ptr: 0x1234_5678,
        instances: vec![RawBuildingInstance {
            slot: 2,
            stamp: 3,
            uid: 42,
            unit_id: 77,
            entry_index: 1,
            target: water_target(),
            position: [1.0, 2.0, 3.0],
            map_uv: [0.1, 0.2],
        }],
    });
    assert!(!update.generation_changed && !update.changed);
    // Leaving the city clears the feed and marks it inactive.
    let update = feed.apply_live_observation(LiveBuildingObservation::inactive());
    assert!(update.generation_changed);
    assert_eq!(feed.city_generation(), 0);
    assert!(feed.instances().is_empty());
}
