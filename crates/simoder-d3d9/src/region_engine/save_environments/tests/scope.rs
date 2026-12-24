//! The observation-first adoption order: native city, reported slot, region, nothing.

use crate::region_engine::save_environments::{ObservedCity, SaveScope, adoption_scope};

const REGION: u32 = 8;
const CITY: u32 = 1027;

#[test]
fn the_observed_city_wins_over_the_reported_slot() {
    let observed = ObservedCity::new(REGION, CITY).expect("observed city is valid");

    let scope = adoption_scope(Some(observed), Some("6"), Some("1026"));

    assert_eq!(
        scope,
        Some(SaveScope::City {
            region_id: REGION,
            city_uid: CITY,
        })
    );
}

#[test]
fn without_an_observation_the_reported_slot_is_the_fallback() {
    let scope = adoption_scope(None, Some("8"), Some("1027"));

    assert_eq!(
        scope,
        Some(SaveScope::City {
            region_id: 8,
            city_uid: 1027,
        })
    );
}

#[test]
fn only_a_region_falls_back_to_the_region_scan() {
    let expected = Some(SaveScope::Region { region_id: 8 });

    assert_eq!(adoption_scope(None, Some("8"), None), expected);
    assert_eq!(adoption_scope(None, Some("8"), Some("0")), expected);
    assert_eq!(
        adoption_scope(None, Some("8"), Some("not-a-slot")),
        expected
    );
}

#[test]
fn an_absent_identity_adopts_nothing() {
    assert_eq!(adoption_scope(None, None, None), None);
    assert_eq!(adoption_scope(None, Some("0"), Some("1027")), None);
    assert_eq!(adoption_scope(None, Some("  "), None), None);
}

#[test]
fn a_zero_id_is_not_a_save_directory() {
    assert_eq!(ObservedCity::new(0, CITY), None);
    assert_eq!(ObservedCity::new(REGION, 0), None);
    assert_eq!(
        ObservedCity::new(REGION, CITY),
        Some(ObservedCity {
            region_id: REGION,
            city_uid: CITY,
        })
    );
}
