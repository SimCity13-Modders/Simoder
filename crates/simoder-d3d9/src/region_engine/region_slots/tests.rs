//! Unit tests for the persistent region slot map and its `region,slot` sidecar.

use super::*;

#[test]
fn the_reserved_predicate_covers_the_observed_retail_ranges() {
    assert_eq!(VANILLA_SLOT_COUNT, 16);
    for slot in VANILLA_SLOT_FIRST..=VANILLA_SLOT_LAST {
        assert!(is_vanilla_slot(slot), "retail city box {slot} is reserved");
    }
    assert!(
        !is_vanilla_slot(VANILLA_SLOT_FIRST - 1),
        "1025 is not a city box"
    );
    assert!(
        !is_vanilla_slot(VANILLA_SLOT_LAST + 1),
        "1042 is not a city box"
    );
    assert!(!is_vanilla_slot(0));

    assert_eq!(VANILLA_REGION_SLOT_COUNT, 15);
    for slot in 0..VANILLA_REGION_SLOT_COUNT {
        assert!(
            is_vanilla_region_slot(slot),
            "retail region-list position {slot} is reserved"
        );
        assert!(is_reserved_slot(slot));
    }
    assert!(!is_vanilla_region_slot(VANILLA_REGION_SLOT_COUNT));
    assert!(
        !is_reserved_slot(VANILLA_REGION_SLOT_COUNT),
        "slot 15 is the first free region-list position"
    );
    assert!(
        is_reserved_slot(VANILLA_SLOT_FIRST),
        "city boxes stay reserved too"
    );
}

#[test]
fn no_preference_allocates_the_lowest_free_slot_above_the_retail_positions() {
    let mut map = RegionSlotMap::new();
    assert_eq!(
        map.assign("superflat", None),
        Ok((
            VANILLA_REGION_SLOT_COUNT,
            SlotOutcome::Reassigned(Reassignment::NoPreference)
        ))
    );
    assert_eq!(
        map.assign("other", None),
        Ok((
            VANILLA_REGION_SLOT_COUNT + 1,
            SlotOutcome::Reassigned(Reassignment::NoPreference)
        ))
    );
}

#[test]
fn a_free_preference_is_honoured() {
    let mut map = RegionSlotMap::new();
    assert_eq!(
        map.assign("superflat", Some(20)),
        Ok((20, SlotOutcome::Preferred))
    );
    assert_eq!(map.assigned("superflat"), Some(20));
}

#[test]
fn a_retail_region_list_preference_is_remapped_and_reported() {
    let mut map = RegionSlotMap::new();
    assert_eq!(
        map.assign("superflat", Some(9)),
        Ok((
            VANILLA_REGION_SLOT_COUNT,
            SlotOutcome::Reassigned(Reassignment::ReservedVanillaRegionSlot { preferred: 9 })
        )),
        "a retail region-list position must never be handed to a mod"
    );
    assert_eq!(map.assigned("superflat"), Some(VANILLA_REGION_SLOT_COUNT));
}

#[test]
fn a_reserved_city_box_preference_is_remapped_and_reported() {
    let mut map = RegionSlotMap::new();
    let outcome = map.assign("superflat", Some(1030)).unwrap();
    assert_eq!(
        outcome,
        (
            VANILLA_REGION_SLOT_COUNT,
            SlotOutcome::Reassigned(Reassignment::ReservedVanillaSlot { preferred: 1030 })
        ),
        "a typo'd retail preference must not make the region unusable"
    );
    assert_eq!(map.assigned("superflat"), Some(VANILLA_REGION_SLOT_COUNT));
}

#[test]
fn a_taken_preference_is_a_suggestion_only() {
    let mut map = RegionSlotMap::new();
    let free = VANILLA_REGION_SLOT_COUNT;
    assert_eq!(
        map.assign("first", Some(free)),
        Ok((free, SlotOutcome::Preferred))
    );
    assert_eq!(
        map.assign("second", Some(free)),
        Ok((
            free + 1,
            SlotOutcome::Reassigned(Reassignment::SlotTaken { preferred: free })
        )),
        "the second claim falls through to allocation"
    );
    assert_eq!(
        map.assign("third", Some(1036)),
        Ok((
            free + 2,
            SlotOutcome::Reassigned(Reassignment::ReservedVanillaSlot { preferred: 1036 })
        ))
    );
}

#[test]
fn re_assigning_a_region_is_idempotent_and_ignores_a_new_preference() {
    let mut map = RegionSlotMap::new();
    let free = VANILLA_REGION_SLOT_COUNT;
    assert_eq!(
        map.assign("superflat", None),
        Ok((free, SlotOutcome::Reassigned(Reassignment::NoPreference)))
    );
    assert_eq!(
        map.assign("superflat", Some(42)),
        Ok((free, SlotOutcome::Existing))
    );
    assert_eq!(
        map.assign("superflat", Some(1030)),
        Ok((free, SlotOutcome::Existing))
    );
    assert_eq!(map.assignments().count(), 1);
}

#[test]
fn a_stored_retail_region_list_slot_is_migrated_once() {
    let mut map =
        RegionSlotMap::parse_text("superflat,9\n").expect("a legacy sidecar still parses");
    assert_eq!(
        map.assign("superflat", Some(9)),
        Ok((
            VANILLA_REGION_SLOT_COUNT,
            SlotOutcome::Reassigned(Reassignment::VanillaStoredSlot { stored: 9 })
        )),
        "a stored retail position must not survive a reload"
    );
    assert_eq!(map.assigned("superflat"), Some(VANILLA_REGION_SLOT_COUNT));
    assert_eq!(
        map.assign("superflat", Some(9)),
        Ok((VANILLA_REGION_SLOT_COUNT, SlotOutcome::Existing)),
        "the migrated slot is then stable"
    );
}

#[test]
fn a_stored_city_box_slot_is_migrated_once() {
    let error = RegionSlotMap::parse_text("superflat,1030\n").unwrap_err();
    assert!(
        error.to_string().contains("retail city"),
        "a sidecar can never claim a retail city box: {error}"
    );

    let mut map = RegionSlotMap::new();
    map.commit("superflat", 1030);
    assert_eq!(
        map.assign("superflat", None),
        Ok((
            VANILLA_REGION_SLOT_COUNT,
            SlotOutcome::Reassigned(Reassignment::VanillaStoredSlot { stored: 1030 })
        ))
    );
    assert_eq!(map.assigned("superflat"), Some(VANILLA_REGION_SLOT_COUNT));
}

#[test]
fn allocation_never_hands_out_a_retail_position() {
    let mut map = RegionSlotMap::new();
    for index in 0..8 {
        let slot = map.assign(&format!("region-{index}"), None).unwrap().0;
        assert!(!is_reserved_slot(slot), "slot {slot} is retail-owned");
    }
    let mut taken: Vec<u32> = map.assignments().map(|(_, slot)| slot).collect();
    taken.sort_unstable();
    assert_eq!(
        taken,
        (VANILLA_REGION_SLOT_COUNT..VANILLA_REGION_SLOT_COUNT + 8).collect::<Vec<_>>(),
        "allocation starts at the first free region-list position and never skips into retail"
    );
}

#[test]
fn releasing_a_slot_makes_it_available_again() {
    let mut map = RegionSlotMap::new();
    let free = VANILLA_REGION_SLOT_COUNT;
    assert_eq!(
        map.assign("superflat", Some(free)),
        Ok((free, SlotOutcome::Preferred))
    );
    assert!(map.release("superflat"));
    assert!(!map.release("superflat"));
    assert_eq!(
        map.assign("other", None),
        Ok((free, SlotOutcome::Reassigned(Reassignment::NoPreference)))
    );
    assert_eq!(
        map.assign("third", Some(free + 1)),
        Ok((free + 1, SlotOutcome::Preferred))
    );
}

#[test]
fn assignments_are_ordered_for_persistence() {
    let mut map = RegionSlotMap::new();
    map.assign("zeta", None).unwrap();
    map.assign("alpha", None).unwrap();
    let pairs: Vec<(&str, u32)> = map.assignments().collect();
    assert_eq!(
        pairs,
        vec![
            ("alpha", VANILLA_REGION_SLOT_COUNT + 1),
            ("zeta", VANILLA_REGION_SLOT_COUNT)
        ],
        "ordered by region id, not by slot"
    );
}

#[test]
fn ids_the_sidecar_cannot_represent_are_refused() {
    let mut map = RegionSlotMap::new();
    for id in ["", " padded", "trailing ", "two,parts"] {
        assert!(
            matches!(
                map.assign(id, None),
                Err(RegionSlotError::InvalidRegionId { .. })
            ),
            "{id:?} must be refused"
        );
    }
    assert_eq!(map.assignments().count(), 0, "a refused id assigns nothing");
}

#[test]
fn a_map_round_trips_through_its_text_form() {
    let mut map = RegionSlotMap::new();
    map.assign("superflat", None).unwrap();
    map.assign("mountains", Some(20)).unwrap();
    let text = map.to_text();
    assert_eq!(
        text,
        format!("mountains,20\nsuperflat,{}\n", VANILLA_REGION_SLOT_COUNT),
        "ordered by region id"
    );

    let restored = RegionSlotMap::parse_text(&text).unwrap();
    assert_eq!(restored, map, "the same bytes restore the same slots");
}

#[test]
fn blank_lines_are_ignored_and_legacy_region_positions_parse() {
    let map = RegionSlotMap::parse_text("\n\n  superflat,1\n\n").unwrap();
    assert_eq!(
        map.assigned("superflat"),
        Some(1),
        "a legacy region-list slot parses so it can be migrated"
    );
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
