//! Thematic Schema 4 allocation tests: allocation regions.

use super::*;

#[test]
fn the_retail_catalogue_and_reservations_have_one_canonical_owner() {
    assert_eq!(RETAIL_REGION_NAMES.len(), 21);
    assert_eq!(RETAIL_REGION_SLOT_COUNT, 15);
    assert_eq!(FIRST_CUSTOM_REGION_SLOT, 15);
    assert_eq!(RETAIL_BOX_SLOT_FIRST, 1026);
    assert_eq!(RETAIL_BOX_SLOT_LAST, 1041);
    assert_eq!(FIRST_CUSTOM_BOX_SLOT, 1042);
    assert!(!is_reserved_id(
        AllocationSpace::Environment,
        SIMODER_ENVIRONMENT_BASE
    ));
    assert!(!is_reserved_id(
        AllocationSpace::CityUid,
        REGION_VIEW_BOX_UID_BASE
    ));

    assert!(is_retail_region_slot(0));
    assert!(is_retail_region_slot(14));
    assert!(!is_retail_region_slot(15));
    assert!(is_retail_box_slot(1026));
    assert!(is_retail_box_slot(1041));
    assert!(!is_retail_box_slot(1025));
    assert!(!is_retail_box_slot(1042));
    assert!(is_reserved_id(AllocationSpace::RegionSlot, 14));
    assert!(!is_reserved_id(AllocationSpace::RegionSlot, 15));
    assert!(is_reserved_id(AllocationSpace::BoxSlot, 1030));
    assert!(!is_reserved_id(AllocationSpace::BoxSlot, 1042));
    assert!(is_reserved_id(AllocationSpace::Environment, 0));
    assert!(!is_reserved_id(AllocationSpace::Environment, 1));
    assert!(is_reserved_id(AllocationSpace::CityUid, 0));
    assert!(!is_reserved_id(AllocationSpace::CityUid, 1));

    assert_eq!(retail_name_collision("Granite Lake"), Some("Granite Lake"));
    assert_eq!(retail_name_collision("granite-lake"), Some("Granite Lake"));
    assert_eq!(retail_name_collision("TITAN_GORGE"), Some("Titan Gorge"));
    assert_eq!(retail_name_collision("superflat"), None);
}

#[test]
fn two_mods_are_allocated_deterministically_in_activation_order() {
    let requests = [
        request("mod.alpha", "alpha", &[("city-b", 8192), ("city-a", 8192)]),
        request("mod.beta", "beta", &[("city-c", 4096)]),
    ];
    let state = AllocationState::default();
    let report = allocate_regions(&requests, &state);
    assert_eq!(report.conflicts.len(), 0);
    assert_eq!(
        report
            .regions
            .iter()
            .map(|r| r.region.as_str())
            .collect::<Vec<_>>(),
        ["alpha", "beta"],
        "activation order is preserved"
    );
    let alpha = by_claim(&report, "mod.alpha", "alpha");
    assert!(alpha.active);
    assert_eq!(alpha.region_slot, Some(15));
    assert_eq!(
        alpha
            .cities
            .iter()
            .map(|c| c.city.as_str())
            .collect::<Vec<_>>(),
        ["city-a", "city-b"],
        "cities are allocated in name order"
    );
    assert_eq!(
        alpha
            .cities
            .iter()
            .map(|c| c.environment)
            .collect::<Vec<_>>(),
        [SIMODER_ENVIRONMENT_BASE, SIMODER_ENVIRONMENT_BASE + 1]
    );
    assert_eq!(
        alpha.cities.iter().map(|c| c.city_uid).collect::<Vec<_>>(),
        [REGION_VIEW_BOX_UID_BASE, REGION_VIEW_BOX_UID_BASE + 1]
    );
    assert_eq!(
        alpha.cities.iter().map(|c| c.box_slot).collect::<Vec<_>>(),
        [FIRST_CUSTOM_BOX_SLOT, FIRST_CUSTOM_BOX_SLOT + 1]
    );
    let beta = by_claim(&report, "mod.beta", "beta");
    assert_eq!(beta.region_slot, Some(16));
    // Box slots are independent per region; environment and uid are unique globally.
    assert_eq!(beta.cities[0].box_slot, FIRST_CUSTOM_BOX_SLOT);
    assert_eq!(beta.cities[0].environment, SIMODER_ENVIRONMENT_BASE + 2);
    assert_eq!(beta.cities[0].city_uid, REGION_VIEW_BOX_UID_BASE + 2);
    assert_eq!(beta.cities[0].width_meters, 4096);

    assert_eq!(
        report.log_line(),
        "region-framework regions=2 slots=2 conflicts=0"
    );
    assert_eq!(
        report.allocated_region_slots(),
        BTreeMap::from([("alpha".to_string(), 15), ("beta".to_string(), 16)])
    );

    // Same inputs and order always produce the same report.
    assert_eq!(allocate_regions(&requests, &state), report);

    // Activation order decides who gets the first free region slot and environment.
    let reversed = [requests[1].clone(), requests[0].clone()];
    let reversed_report = allocate_regions(&reversed, &state);
    assert_eq!(
        reversed_report
            .regions
            .iter()
            .map(|r| (r.region.as_str(), r.region_slot))
            .collect::<Vec<_>>(),
        [("beta", Some(15)), ("alpha", Some(16))]
    );
    assert_eq!(
        reversed_report.regions[0].cities[0].environment,
        SIMODER_ENVIRONMENT_BASE
    );
}

#[test]
fn a_multi_region_mod_gets_independent_allocations_without_shadowing() {
    let requests = [request(
        "mod.pack",
        "north",
        &[("city-a", 8192), ("city-b", 4096)],
    )];
    let mut both = requests.to_vec();
    both.push(request("mod.pack", "south", &[("city-c", 8192)]));
    let report = allocate_regions(&both, &AllocationState::default());
    let north = by_claim(&report, "mod.pack", "north");
    let south = by_claim(&report, "mod.pack", "south");
    assert_eq!(north.region_slot, Some(15));
    assert_eq!(south.region_slot, Some(16));
    // `north` sorts before `south`; independent per-region box slot counters restart at 1042.
    assert_eq!(north.cities[0].box_slot, 1042);
    assert_eq!(north.cities[1].box_slot, 1043);
    assert_eq!(south.cities[0].box_slot, 1042);
    // Environments and uids stay globally unique.
    assert_eq!(north.cities[0].environment, SIMODER_ENVIRONMENT_BASE);
    assert_eq!(north.cities[1].environment, SIMODER_ENVIRONMENT_BASE + 1);
    assert_eq!(south.cities[0].environment, SIMODER_ENVIRONMENT_BASE + 2);

    // A failure in one region does not shadow or consume the sibling region's allocations.
    let state = AllocationState {
        box_slots: BTreeMap::from([("north/city-a".to_string(), 1030)]),
        ..AllocationState::default()
    };
    let report = allocate_regions(&both, &state);
    assert!(!by_claim(&report, "mod.pack", "north").active);
    let south = by_claim(&report, "mod.pack", "south");
    assert!(south.active);
    assert_eq!(
        south.region_slot,
        Some(15),
        "a failed region consumes no slot"
    );
    assert_eq!(south.cities[0].box_slot, 1042);
}

#[test]
fn two_mods_claiming_one_region_name_first_wins_with_both_resolutions() {
    let requests = [
        request("mod.alpha", "shared", &[("city-a", 8192)]),
        request("mod.beta", "shared", &[("city-b", 4096)]),
        request("mod.gamma", "other", &[("city-c", 8192)]),
    ];
    let report = allocate_regions(&requests, &AllocationState::default());
    let winner = by_claim(&report, "mod.alpha", "shared");
    let loser = by_claim(&report, "mod.beta", "shared");
    let other = by_claim(&report, "mod.gamma", "other");
    assert!(winner.active);
    assert_eq!(winner.region_slot, Some(15));
    assert!(!loser.active);
    assert_eq!(loser.region_slot, None);
    assert!(loser.cities.is_empty());
    assert_eq!(other.region_slot, Some(16), "the loser consumes no slot");

    let conflict = failure(&report, loser);
    assert_eq!(conflict.id(), "region-name");
    assert_eq!(
        conflict.kind,
        ConflictKind::RegionName {
            region: "shared".to_string(),
            winner_mod: "mod.alpha".to_string(),
            loser_mod: "mod.beta".to_string(),
        }
    );
    assert_eq!(
        conflict.winner.as_ref().map(|w| w.describe()),
        Some("mod.alpha:shared".to_string())
    );
    assert_eq!(conflict.loser.describe(), "mod.beta:shared");
    for needle in ["disable", "rename", "mod.alpha:shared", "mod.beta:shared"] {
        assert!(
            conflict.resolution.contains(needle),
            "{needle}: {}",
            conflict.resolution
        );
    }
    assert_eq!(
        report.log_line(),
        "region-framework regions=3 slots=2 conflicts=1"
    );
    assert_eq!(report.conflicts.len(), 1);

    // First-wins follows activation order, not manifest-id order.
    let reversed = [requests[1].clone(), requests[0].clone()];
    let reversed_report = allocate_regions(&reversed, &AllocationState::default());
    assert!(by_claim(&reversed_report, "mod.beta", "shared").active);
    let loser = by_claim(&reversed_report, "mod.alpha", "shared");
    assert!(!loser.active);
    assert_eq!(
        loser
            .conflict
            .map(|index| reversed_report.conflicts[index].id()),
        Some("region-name")
    );
}

#[test]
fn retail_region_and_city_names_are_refused_without_a_winner() {
    let report = allocate_regions(
        &[request("mod.x", "granite-lake", &[("city-a", 8192)])],
        &AllocationState::default(),
    );
    let region = by_claim(&report, "mod.x", "granite-lake");
    assert!(!region.active);
    let conflict = failure(&report, region);
    assert_eq!(conflict.id(), "retail-name");
    assert_eq!(
        conflict.kind,
        ConflictKind::RetailName {
            name: "granite-lake".to_string(),
            retail: "Granite Lake",
            city: None,
        }
    );
    assert!(conflict.winner.is_none());
    assert!(
        conflict.resolution.contains("rename"),
        "{}",
        conflict.resolution
    );
    assert_eq!(
        report.log_line(),
        "region-framework regions=1 slots=0 conflicts=1"
    );

    let report = allocate_regions(
        &[request("mod.x", "my-region", &[("titan-gorge", 8192)])],
        &AllocationState::default(),
    );
    let region = by_claim(&report, "mod.x", "my-region");
    assert!(!region.active);
    let conflict = failure(&report, region);
    assert_eq!(conflict.id(), "retail-name");
    assert_eq!(
        conflict.kind,
        ConflictKind::RetailName {
            name: "titan-gorge".to_string(),
            retail: "Titan Gorge",
            city: Some("titan-gorge".to_string()),
        }
    );
    assert_eq!(conflict.loser.describe(), "mod.x:my-region/titan-gorge");
}

#[test]
fn retail_positions_are_never_allocated_and_persisted_reserved_ids_are_refused() {
    // A persisted reserved region slot refuses that region; a stale reserved entry for another
    // region does not leak into fresh allocations.
    let state = AllocationState {
        region_slots: BTreeMap::from([("legacy".to_string(), 9), ("old".to_string(), 3)]),
        ..AllocationState::default()
    };
    let report = allocate_regions(
        &[
            request("mod.x", "legacy", &[("city-a", 8192)]),
            request("mod.y", "fresh", &[("city-b", 8192)]),
        ],
        &state,
    );
    let legacy = by_claim(&report, "mod.x", "legacy");
    assert!(!legacy.active);
    let conflict = failure(&report, legacy);
    assert_eq!(conflict.id(), "retail-slot");
    assert_eq!(
        conflict.kind,
        ConflictKind::RetailSlot {
            space: AllocationSpace::RegionSlot,
            value: 9,
            holder: "mod.x:legacy".to_string(),
        }
    );
    assert!(conflict.winner.is_none());
    let fresh = by_claim(&report, "mod.y", "fresh");
    assert!(fresh.active);
    assert_eq!(
        fresh.region_slot,
        Some(15),
        "reserved positions 0..=14 are never allocated"
    );
    assert_eq!(fresh.cities[0].box_slot, 1042);

    // Reserved persisted box slot, environment 0 and uid 0 are refused as retail-slot conflicts.
    for (state, space, value) in [
        (
            AllocationState {
                box_slots: BTreeMap::from([("r/c".to_string(), 1030)]),
                ..AllocationState::default()
            },
            AllocationSpace::BoxSlot,
            1030,
        ),
        (
            AllocationState {
                environments: BTreeMap::from([("r/c".to_string(), 0)]),
                ..AllocationState::default()
            },
            AllocationSpace::Environment,
            0,
        ),
        (
            AllocationState {
                city_uids: BTreeMap::from([("r/c".to_string(), 0)]),
                ..AllocationState::default()
            },
            AllocationSpace::CityUid,
            0,
        ),
    ] {
        let report = allocate_regions(&[request("mod.x", "r", &[("c", 8192)])], &state);
        let region = by_claim(&report, "mod.x", "r");
        assert!(!region.active);
        let conflict = failure(&report, region);
        assert_eq!(conflict.id(), "retail-slot");
        assert_eq!(
            conflict.kind,
            ConflictKind::RetailSlot {
                space,
                value,
                holder: "mod.x:r/c".to_string(),
            }
        );
    }

    // No active allocation ever lands in a reserved space.
    let report = allocate_regions(
        &[
            request("mod.a", "first", &[("c1", 8192)]),
            request("mod.b", "second", &[("c1", 8192)]),
        ],
        &AllocationState::default(),
    );
    for region in report.active_regions() {
        assert!(!is_reserved_id(
            AllocationSpace::RegionSlot,
            region.region_slot.unwrap()
        ));
        for city in &region.cities {
            assert!(!is_reserved_id(
                AllocationSpace::Environment,
                city.environment
            ));
            assert!(!is_reserved_id(AllocationSpace::CityUid, city.city_uid));
            assert!(!is_reserved_id(AllocationSpace::BoxSlot, city.box_slot));
        }
    }
}

#[test]
fn duplicate_persisted_ids_are_first_wins_conflicts() {
    // Region slot.
    let state = AllocationState {
        region_slots: BTreeMap::from([("alpha".to_string(), 20), ("beta".to_string(), 20)]),
        ..AllocationState::default()
    };
    let report = allocate_regions(
        &[
            request("mod.alpha", "alpha", &[("c", 8192)]),
            request("mod.beta", "beta", &[("c", 8192)]),
        ],
        &state,
    );
    let alpha = by_claim(&report, "mod.alpha", "alpha");
    let beta = by_claim(&report, "mod.beta", "beta");
    assert!(alpha.active);
    assert_eq!(alpha.region_slot, Some(20));
    assert!(!beta.active);
    let conflict = failure(&report, beta);
    assert_eq!(conflict.id(), "region-slot");
    assert!(matches!(
        &conflict.kind,
        ConflictKind::RegionSlot { slot: 20, first, second }
            if first == "mod.alpha:alpha" && second == "mod.beta:beta"
    ));
    assert_eq!(
        report.log_line(),
        "region-framework regions=2 slots=1 conflicts=1"
    );

    // Environment.
    let state = AllocationState {
        environments: BTreeMap::from([
            ("alpha/c".to_string(), SIMODER_ENVIRONMENT_BASE + 7),
            ("beta/c".to_string(), SIMODER_ENVIRONMENT_BASE + 7),
        ]),
        ..AllocationState::default()
    };
    let report = allocate_regions(
        &[
            request("mod.alpha", "alpha", &[("c", 8192)]),
            request("mod.beta", "beta", &[("c", 8192)]),
        ],
        &state,
    );
    assert!(by_claim(&report, "mod.alpha", "alpha").active);
    let beta = by_claim(&report, "mod.beta", "beta");
    assert!(!beta.active);
    let conflict = failure(&report, beta);
    assert_eq!(conflict.id(), "environment");
    assert!(matches!(
        &conflict.kind,
        ConflictKind::Environment { environment, first, second }
            if *environment == SIMODER_ENVIRONMENT_BASE + 7
                && first == "mod.alpha:alpha/c"
                && second == "mod.beta:beta/c"
    ));
    // The losing region's persisted environment is not consumed by the next city.
    assert_eq!(report.active_regions().count(), 1);

    // City uid.
    let state = AllocationState {
        city_uids: BTreeMap::from([
            ("alpha/c".to_string(), REGION_VIEW_BOX_UID_BASE + 3),
            ("beta/c".to_string(), REGION_VIEW_BOX_UID_BASE + 3),
        ]),
        ..AllocationState::default()
    };
    let report = allocate_regions(
        &[
            request("mod.alpha", "alpha", &[("c", 8192)]),
            request("mod.beta", "beta", &[("c", 8192)]),
        ],
        &state,
    );
    let beta = by_claim(&report, "mod.beta", "beta");
    assert!(!beta.active);
    let conflict = failure(&report, beta);
    assert_eq!(conflict.id(), "city-uid");
    assert!(matches!(
        &conflict.kind,
        ConflictKind::CityUid { uid, first, second }
            if *uid == REGION_VIEW_BOX_UID_BASE + 3
                && first == "mod.alpha:alpha/c"
                && second == "mod.beta:beta/c"
    ));

    // Box slot duplicate within one region.
    let state = AllocationState {
        box_slots: BTreeMap::from([
            ("alpha/city-a".to_string(), 1050),
            ("alpha/city-b".to_string(), 1050),
        ]),
        ..AllocationState::default()
    };
    let report = allocate_regions(
        &[request(
            "mod.alpha",
            "alpha",
            &[("city-a", 8192), ("city-b", 8192)],
        )],
        &state,
    );
    let alpha = by_claim(&report, "mod.alpha", "alpha");
    assert!(!alpha.active);
    let conflict = failure(&report, alpha);
    assert_eq!(conflict.id(), "box-slot");
    assert!(matches!(
        &conflict.kind,
        ConflictKind::BoxSlot { slot: 1050, first, second }
            if first == "mod.alpha:alpha/city-a" && second == "mod.alpha:alpha/city-b"
    ));
    assert!(alpha.cities.is_empty());
    assert_eq!(alpha.region_slot, None);
}

#[test]
fn allocation_is_stable_across_passes_and_stale_values_are_skipped() {
    let requests = [
        request("mod.alpha", "alpha", &[("city-a", 8192)]),
        request("mod.beta", "beta", &[("city-a", 8192)]),
    ];
    let state0 = AllocationState::default();
    let report1 = allocate_regions(&requests, &state0);
    let state1 = state0.apply(&report1);
    assert_eq!(
        state1.region_slots,
        BTreeMap::from([("alpha".to_string(), 15), ("beta".to_string(), 16)])
    );
    let report2 = allocate_regions(&requests, &state1);
    assert_eq!(
        report2, report1,
        "re-running on the persisted state is a no-op"
    );

    // Adding a region keeps every existing allocation and takes the next free values.
    let mut extended = requests.to_vec();
    extended.push(request("mod.gamma", "gamma", &[("city-a", 8192)]));
    let report3 = allocate_regions(&extended, &state1);
    let alpha = by_claim(&report3, "mod.alpha", "alpha");
    let beta = by_claim(&report3, "mod.beta", "beta");
    let gamma = by_claim(&report3, "mod.gamma", "gamma");
    assert_eq!(alpha.region_slot, Some(15));
    assert_eq!(beta.region_slot, Some(16));
    assert_eq!(gamma.region_slot, Some(17));
    assert_eq!(alpha.cities[0].environment, SIMODER_ENVIRONMENT_BASE);
    assert_eq!(beta.cities[0].environment, SIMODER_ENVIRONMENT_BASE + 1);
    assert_eq!(gamma.cities[0].environment, SIMODER_ENVIRONMENT_BASE + 2);
    assert_eq!(gamma.cities[0].city_uid, REGION_VIEW_BOX_UID_BASE + 2);
    assert_eq!(gamma.cities[0].box_slot, FIRST_CUSTOM_BOX_SLOT);

    // Stale values from removed regions keep their positions; fresh regions skip them.
    let stale = AllocationState {
        region_slots: BTreeMap::from([("removed".to_string(), 15)]),
        environments: BTreeMap::from([("removed/city".to_string(), SIMODER_ENVIRONMENT_BASE)]),
        city_uids: BTreeMap::from([("removed/city".to_string(), REGION_VIEW_BOX_UID_BASE)]),
        box_slots: BTreeMap::from([("alpha/city-a".to_string(), FIRST_CUSTOM_BOX_SLOT)]),
    };
    let report = allocate_regions(&requests, &stale);
    let alpha = by_claim(&report, "mod.alpha", "alpha");
    let beta = by_claim(&report, "mod.beta", "beta");
    assert_eq!(alpha.region_slot, Some(16), "stale slot 15 stays occupied");
    assert_eq!(beta.region_slot, Some(17));
    assert_eq!(alpha.cities[0].environment, SIMODER_ENVIRONMENT_BASE + 1);
    assert_eq!(beta.cities[0].environment, SIMODER_ENVIRONMENT_BASE + 2);
    assert_eq!(alpha.cities[0].city_uid, REGION_VIEW_BOX_UID_BASE + 1);
    assert_eq!(
        alpha.cities[0].box_slot, FIRST_CUSTOM_BOX_SLOT,
        "pinned box slot is kept"
    );
    assert_eq!(
        beta.cities[0].box_slot, FIRST_CUSTOM_BOX_SLOT,
        "box slots are independent per region, so beta restarts at 1042"
    );
}
