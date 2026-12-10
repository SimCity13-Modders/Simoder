//! Unit tests for the persistent region slot map and its `region,slot` sidecar.

use super::*;

#[test]
fn the_reserved_predicate_covers_the_observed_retail_range() {
    assert_eq!(VANILLA_SLOT_COUNT, 16);
    assert!(!is_vanilla_slot(VANILLA_SLOT_FIRST - 1), "1025 is assignable");
    for slot in VANILLA_SLOT_FIRST..=VANILLA_SLOT_LAST {
        assert!(is_vanilla_slot(slot), "retail slot {slot} is reserved");
    }
    assert!(!is_vanilla_slot(VANILLA_SLOT_LAST + 1), "1042 is assignable");
    assert!(!is_vanilla_slot(0));
    assert!(!is_vanilla_slot(u32::MAX));
}

#[test]
fn no_preference_allocates_the_lowest_free_slot() {
    let mut map = RegionSlotMap::new();
    assert_eq!(
        map.assign("superflat", None),
        Ok((0, SlotOutcome::Reassigned(Reassignment::NoPreference)))
    );
    assert_eq!(
        map.assign("other", None),
        Ok((1, SlotOutcome::Reassigned(Reassignment::NoPreference)))
    );
}

#[test]
fn a_free_preference_is_honoured() {
    let mut map = RegionSlotMap::new();
    assert_eq!(map.assign("superflat", Some(7)), Ok((7, SlotOutcome::Preferred)));
    assert_eq!(map.assigned("superflat"), Some(7));
}

#[test]
fn a_reserved_preference_is_remapped_and_reported() {
    let mut map = RegionSlotMap::new();
    let outcome = map.assign("superflat", Some(1030)).unwrap();
    assert_eq!(
        outcome,
        (
            0,
            SlotOutcome::Reassigned(Reassignment::ReservedVanillaSlot { preferred: 1030 })
        ),
        "a typo'd retail preference must not make the region unusable"
    );
    assert_eq!(map.assigned("superflat"), Some(0));
}

#[test]
fn a_taken_preference_is_a_suggestion_only() {
    let mut map = RegionSlotMap::new();
    assert_eq!(map.assign("first", Some(3)), Ok((3, SlotOutcome::Preferred)));
    assert_eq!(
        map.assign("second", Some(3)),
        Ok((0, SlotOutcome::Reassigned(Reassignment::SlotTaken { preferred: 3 }))),
        "the second claim falls through to allocation"
    );
    assert_eq!(
        map.assign("third", Some(1036)),
        Ok((
            1,
            SlotOutcome::Reassigned(Reassignment::ReservedVanillaSlot { preferred: 1036 })
        ))
    );
}

#[test]
fn re_assigning_a_region_is_idempotent_and_ignores_a_new_preference() {
    let mut map = RegionSlotMap::new();
    assert_eq!(
        map.assign("superflat", None),
        Ok((0, SlotOutcome::Reassigned(Reassignment::NoPreference)))
    );
    assert_eq!(map.assign("superflat", Some(42)), Ok((0, SlotOutcome::Existing)));
    assert_eq!(map.assign("superflat", Some(1030)), Ok((0, SlotOutcome::Existing)));
    assert_eq!(map.assignments().count(), 1);
}

#[test]
fn allocation_skips_the_whole_retail_range() {
    let mut map = RegionSlotMap::new();
    for index in 0..VANILLA_SLOT_FIRST {
        let region = format!("region-{index}");
        assert_eq!(map.assign(&region, None).unwrap().0, index);
    }
    assert_eq!(
        map.assign("after-vanilla", None).unwrap().0,
        VANILLA_SLOT_LAST + 1,
        "the 16 retail slots are not handed out"
    );
}

#[test]
fn releasing_a_slot_makes_it_available_again() {
    let mut map = RegionSlotMap::new();
    assert_eq!(map.assign("superflat", Some(5)), Ok((5, SlotOutcome::Preferred)));
    assert!(map.release("superflat"));
    assert!(!map.release("superflat"));
    assert_eq!(
        map.assign("other", None),
        Ok((0, SlotOutcome::Reassigned(Reassignment::NoPreference)))
    );
    assert_eq!(map.assign("third", Some(5)), Ok((5, SlotOutcome::Preferred)));
}

#[test]
fn assignments_are_ordered_for_persistence() {
    let mut map = RegionSlotMap::new();
    map.assign("zeta", None).unwrap();
    map.assign("alpha", None).unwrap();
    let pairs: Vec<(&str, u32)> = map.assignments().collect();
    assert_eq!(pairs, vec![("alpha", 1), ("zeta", 0)], "ordered by region id, not by slot");
}

#[test]
fn ids_the_sidecar_cannot_represent_are_refused() {
    let mut map = RegionSlotMap::new();
    for id in ["", " padded", "trailing ", "two,parts"] {
        assert!(
            matches!(map.assign(id, None), Err(RegionSlotError::InvalidRegionId { .. })),
            "{id:?} must be refused"
        );
    }
    assert_eq!(map.assignments().count(), 0, "a refused id assigns nothing");
}

#[test]
fn a_map_round_trips_through_its_text_form() {
    let mut map = RegionSlotMap::new();
    map.assign("superflat", None).unwrap();
    map.assign("mountains", Some(4)).unwrap();
    let text = map.to_text();
    assert_eq!(text, "mountains,4\nsuperflat,0\n", "ordered by region id");

    let restored = RegionSlotMap::parse_text(&text).unwrap();
    assert_eq!(restored, map, "the same bytes restore the same slots");
}

#[test]
fn blank_lines_are_ignored() {
    let map = RegionSlotMap::parse_text("\n\n  superflat,1\n\n").unwrap();
    assert_eq!(map.assigned("superflat"), Some(1));
}

#[test]
fn a_corrupt_file_is_rejected_whole() {
    for (text, needle) in [
        ("not-a-line", "expected 'region,slot'"),
        ("superflat,x", "expected 'region,slot'"),
        ("superflat,1\nsuperflat,2", "assigned twice"),
        ("a,1\nb,1", "assigned twice"),
        ("a ,1", "not a persistable region id"),
    ] {
        let error = RegionSlotMap::parse_text(text).unwrap_err();
        assert!(error.to_string().contains(needle), "{text}: {error}");
    }
    for text in ["superflat,1026", "superflat,1041"] {
        let error = RegionSlotMap::parse_text(text).unwrap_err();
        assert!(error.to_string().contains("retail city"), "{error}");
    }
}
