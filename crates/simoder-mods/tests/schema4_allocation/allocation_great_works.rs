//! Thematic Schema 4 allocation tests: allocation great works.

use super::*;

#[test]
fn great_work_site_uids_are_reserved_after_each_regions_city_uids() {
    let requests = [
        request_with_works("mod.pack", "alpha", &[("a1", 8192), ("a2", 8192)], 1),
        request_with_works("mod.pack", "beta", &[("b1", 8192), ("b2", 8192)], 0),
    ];
    let state = AllocationState::default();
    let report = allocate_regions(&requests, &state);
    assert_eq!(report.conflicts.len(), 0);
    let alpha = by_claim(&report, "mod.pack", "alpha");
    let beta = by_claim(&report, "mod.pack", "beta");
    assert_eq!(
        alpha
            .cities
            .iter()
            .map(|city| city.city_uid)
            .collect::<Vec<_>>(),
        [REGION_VIEW_BOX_UID_BASE, REGION_VIEW_BOX_UID_BASE + 1]
    );
    // The slot uid follows alpha's city block, pushing beta's cities past it.
    assert_eq!(alpha.great_work_uids, vec![REGION_VIEW_BOX_UID_BASE + 2]);
    assert_eq!(
        beta.cities
            .iter()
            .map(|city| city.city_uid)
            .collect::<Vec<_>>(),
        [REGION_VIEW_BOX_UID_BASE + 3, REGION_VIEW_BOX_UID_BASE + 4]
    );
    assert!(beta.great_work_uids.is_empty());
    let mut all: Vec<u32> = alpha
        .cities
        .iter()
        .map(|city| city.city_uid)
        .chain(alpha.great_work_uids.iter().copied())
        .chain(beta.cities.iter().map(|city| city.city_uid))
        .chain(beta.great_work_uids.iter().copied())
        .collect();
    let total = all.len();
    all.sort_unstable();
    all.dedup();
    assert_eq!(
        all.len(),
        total,
        "city and Great Work site uids are globally distinct"
    );
    assert!(
        all.iter().all(|uid| (1..=MAX_SITE_UID).contains(uid)),
        "every allocated site uid fits the EGB i32 site bin"
    );

    // Re-running on the persisted city pins reproduces the same report (slot uids are
    // deterministically re-derived from the region allocation).
    let state1 = state.apply(&report);
    assert_eq!(state1.city_uids.len(), 4);
    assert_eq!(allocate_regions(&requests, &state1), report);

    // Adding a later region leaves earlier city and slot uids unchanged.
    let mut extended = requests.to_vec();
    extended.push(request_with_works("mod.pack", "gamma", &[("c1", 4096)], 1));
    let report2 = allocate_regions(&extended, &state1);
    assert_eq!(
        by_claim(&report2, "mod.pack", "alpha").great_work_uids,
        vec![REGION_VIEW_BOX_UID_BASE + 2]
    );
    assert_eq!(
        by_claim(&report2, "mod.pack", "beta").cities[0].city_uid,
        REGION_VIEW_BOX_UID_BASE + 3
    );
    let gamma = by_claim(&report2, "mod.pack", "gamma");
    assert_eq!(gamma.cities[0].city_uid, REGION_VIEW_BOX_UID_BASE + 5);
    assert_eq!(gamma.great_work_uids, vec![REGION_VIEW_BOX_UID_BASE + 6]);
}

#[test]
fn pinned_low_city_uid_reserves_a_slot_after_the_block_and_earlier_gap_is_reused() {
    // A low pinned city uid is kept; its Great Work slot stays in the low box range after the
    // pinned city (`max city uid + 1`, Caspiar/retail convention), and a later region reuses the
    // lower free gap (`REGION_VIEW_BOX_UID_BASE`) without colliding.
    let pinned = REGION_VIEW_BOX_UID_BASE + 5;
    let state = AllocationState {
        city_uids: BTreeMap::from([("alpha/a1".to_string(), pinned)]),
        ..AllocationState::default()
    };
    let requests = [
        request_with_works("mod.pack", "alpha", &[("a1", 8192)], 1),
        request("mod.pack", "beta", &[("b1", 8192)]),
    ];
    let report = allocate_regions(&requests, &state);
    assert_eq!(report.conflicts.len(), 0);
    let alpha = by_claim(&report, "mod.pack", "alpha");
    let beta = by_claim(&report, "mod.pack", "beta");
    assert_eq!(alpha.cities[0].city_uid, pinned);
    assert_eq!(alpha.great_work_uids, vec![pinned + 1]);
    assert_eq!(beta.cities[0].city_uid, REGION_VIEW_BOX_UID_BASE);
    assert!(
        alpha
            .great_work_uids
            .iter()
            .chain(beta.cities.iter().map(|city| &city.city_uid))
            .all(|&uid| is_region_view_box_uid(uid)),
        "pinned-low region and sibling stay in the native region-view box range"
    );
}

#[test]
fn great_work_uids_are_stable_for_later_regions_and_shift_for_earlier_insertion() {
    // documented v1 behaviour: city uids are pinned in AllocationState and never move; Great
    // Work slot uids are re-derived per pass. Adding a region after alpha/beta keeps alpha's slot
    // uid, while inserting a new region *before* alpha lets its unpinned city take the gap that
    // was alpha's slot uid and shifts alpha's slot. The documentation in allocation.rs and
    // docs/formats/region-mods.md records this activation-order dependency (owner: lead; trigger:
    // before multi-region Great Work authoring / ADR-0005 save compatibility).
    let requests = [
        request_with_works("mod.pack", "alpha", &[("a1", 8192), ("a2", 8192)], 1),
        request_with_works("mod.pack", "beta", &[("b1", 8192), ("b2", 8192)], 0),
    ];
    let run1 = allocate_regions(&requests, &AllocationState::default());
    assert_eq!(
        by_claim(&run1, "mod.pack", "alpha").great_work_uids,
        vec![REGION_VIEW_BOX_UID_BASE + 2]
    );
    let state1 = AllocationState::default().apply(&run1);

    // Adding a later region (after alpha/beta in activation order) leaves alpha's slot uid alone.
    let mut later = requests.to_vec();
    later.push(request_with_works("mod.pack", "gamma", &[("g1", 8192)], 1));
    let run2 = allocate_regions(&later, &state1);
    assert_eq!(
        by_claim(&run2, "mod.pack", "alpha").great_work_uids,
        vec![REGION_VIEW_BOX_UID_BASE + 2],
        "later region insertion keeps existing Great Work uid"
    );
    assert_eq!(
        by_claim(&run2, "mod.pack", "gamma").great_work_uids,
        vec![REGION_VIEW_BOX_UID_BASE + 6]
    );

    // Inserting a region *before* alpha: its unpinned city takes the old gap (alpha's slot uid);
    // pinned alpha/beta city uids stay put and alpha's slot shifts to the next free uid.
    let mut earlier = vec![request_with_works(
        "mod.pack",
        "aardvark",
        &[("d1", 8192)],
        0,
    )];
    earlier.extend_from_slice(&requests);
    let run3 = allocate_regions(&earlier, &state1);
    let aardvark = by_claim(&run3, "mod.pack", "aardvark");
    let alpha = by_claim(&run3, "mod.pack", "alpha");
    let beta = by_claim(&run3, "mod.pack", "beta");
    assert_eq!(
        aardvark.cities[0].city_uid,
        REGION_VIEW_BOX_UID_BASE + 2,
        "earlier unpinned region claims the gap that held alpha's Great Work uid"
    );
    assert_eq!(
        alpha
            .cities
            .iter()
            .map(|city| city.city_uid)
            .collect::<Vec<_>>(),
        [REGION_VIEW_BOX_UID_BASE, REGION_VIEW_BOX_UID_BASE + 1],
        "pinned city uids are stable"
    );
    assert_eq!(
        alpha.great_work_uids,
        vec![REGION_VIEW_BOX_UID_BASE + 5],
        "earlier insertion shifts the existing Great Work uid (documented v1 limitation)"
    );
    assert_eq!(
        beta.cities
            .iter()
            .map(|city| city.city_uid)
            .collect::<Vec<_>>(),
        [REGION_VIEW_BOX_UID_BASE + 3, REGION_VIEW_BOX_UID_BASE + 4],
        "pinned beta city uids are stable"
    );
    assert!(beta.great_work_uids.is_empty());
}

#[test]
fn unrepresentable_pinned_site_uids_refuse_the_region_without_consuming_ids() {
    let out_of_range = MAX_SITE_UID + 1;
    let state = AllocationState {
        city_uids: BTreeMap::from([("alpha/a1".to_string(), out_of_range)]),
        ..AllocationState::default()
    };
    let requests = [
        request_with_works("mod.pack", "alpha", &[("a1", 8192)], 1),
        request_with_works("mod.pack", "beta", &[("b1", 8192)], 1),
    ];
    let report = allocate_regions(&requests, &state);
    let alpha = by_claim(&report, "mod.pack", "alpha");
    assert!(!alpha.active);
    assert_eq!(alpha.region_slot, None);
    assert!(alpha.cities.is_empty());
    assert!(alpha.great_work_uids.is_empty());
    let conflict = failure(&report, alpha);
    assert_eq!(conflict.id(), "uid-range");
    assert!(matches!(
        &conflict.kind,
        ConflictKind::UidRange { space: AllocationSpace::CityUid, value, holder }
            if *value == out_of_range && holder == "mod.pack:alpha/a1"
    ));
    assert!(conflict.winner.is_none());
    assert!(conflict.resolution.contains("pinned city uid"));
    assert!(conflict.resolution.contains(&out_of_range.to_string()));
    // The refused region consumed no identifiers: beta starts at the base.
    let beta = by_claim(&report, "mod.pack", "beta");
    assert!(beta.active);
    assert_eq!(beta.cities[0].city_uid, REGION_VIEW_BOX_UID_BASE);
    assert_eq!(beta.great_work_uids, vec![REGION_VIEW_BOX_UID_BASE + 1]);
}

#[test]
fn pinned_city_uid_in_the_internal_unit_namespace_is_refused() {
    let reserved = INTERNAL_UNIT_UID_BASE;
    let state = AllocationState {
        city_uids: BTreeMap::from([("alpha/a1".to_string(), reserved)]),
        ..AllocationState::default()
    };
    let requests = [
        request_with_works("mod.pack", "alpha", &[("a1", 8192)], 1),
        request_with_works("mod.pack", "beta", &[("b1", 8192)], 1),
    ];
    let report = allocate_regions(&requests, &state);
    let alpha = by_claim(&report, "mod.pack", "alpha");
    assert!(!alpha.active);
    assert!(alpha.cities.is_empty());
    let conflict = failure(&report, alpha);
    assert_eq!(conflict.id(), "uid-range");
    assert!(matches!(
        &conflict.kind,
        ConflictKind::UidRange { space: AllocationSpace::CityUid, value, holder }
            if *value == reserved && holder == "mod.pack:alpha/a1"
    ));
    assert!(conflict.winner.is_none());
    assert!(
        conflict
            .resolution
            .contains("reserved for internal EGB unit uids")
    );
    // The refused region consumed nothing: beta still gets the base city uid and the next GW uid.
    let beta = by_claim(&report, "mod.pack", "beta");
    assert!(beta.active);
    assert_eq!(beta.cities[0].city_uid, REGION_VIEW_BOX_UID_BASE);
    assert_eq!(beta.great_work_uids, vec![REGION_VIEW_BOX_UID_BASE + 1]);
}

#[test]
fn pinned_region_slot_above_the_internal_uid_space_is_refused() {
    let too_high = MAX_CUSTOM_REGION_SLOT + 1;
    let state = AllocationState {
        region_slots: BTreeMap::from([("alpha".to_string(), too_high)]),
        ..AllocationState::default()
    };
    let requests = [
        request_with_works("mod.pack", "alpha", &[("a1", 8192)], 1),
        request_with_works("mod.pack", "beta", &[("b1", 8192)], 1),
    ];
    let report = allocate_regions(&requests, &state);
    let alpha = by_claim(&report, "mod.pack", "alpha");
    assert!(!alpha.active);
    assert_eq!(alpha.region_slot, None);
    assert!(alpha.cities.is_empty());
    let conflict = failure(&report, alpha);
    assert_eq!(conflict.id(), "region-slot-range");
    assert!(matches!(
        &conflict.kind,
        ConflictKind::RegionSlotRange { slot } if *slot == too_high
    ));
    assert!(conflict.winner.is_none());
    assert!(conflict.resolution.contains("region slot"));
    assert!(
        conflict
            .resolution
            .contains(&MAX_CUSTOM_REGION_SLOT.to_string())
    );
    // The refused region consumed no slot: beta still allocates the first custom slot.
    let beta = by_claim(&report, "mod.pack", "beta");
    assert!(beta.active);
    assert_eq!(beta.region_slot, Some(FIRST_CUSTOM_REGION_SLOT));
}

#[test]
fn internal_unit_uid_blocks_fit_below_i32_max_and_stay_disjoint() {
    assert_eq!(
        region_internal_unit_uid_base(MAX_CUSTOM_REGION_SLOT).unwrap() + INTERNAL_UNIT_UID_STRIDE
            - 1,
        MAX_SITE_UID,
        "the last region slot's block ends exactly at MAX_SITE_UID"
    );
    assert_eq!(
        city_internal_unit_uid_base(MAX_CUSTOM_REGION_SLOT).unwrap() + 255,
        MAX_SITE_UID,
        "the last city sub-block ends exactly at MAX_SITE_UID"
    );
    assert_eq!(
        region_internal_unit_uid_base(MAX_CUSTOM_REGION_SLOT + 1),
        None
    );
    assert_eq!(
        city_internal_unit_uid_base(MAX_CUSTOM_REGION_SLOT + 1),
        None
    );
    // Site uids stop below the reserved namespace; allocatable values are exactly 1..=base-1.
    assert!(is_allocatable_site_uid(MAX_ALLOCATABLE_SITE_UID));
    assert!(!is_allocatable_site_uid(INTERNAL_UNIT_UID_BASE));
    assert!(!is_allocatable_site_uid(MAX_SITE_UID));
    let first = region_internal_unit_uid_base(FIRST_CUSTOM_REGION_SLOT).unwrap();
    let second = region_internal_unit_uid_base(FIRST_CUSTOM_REGION_SLOT + 1).unwrap();
    assert_eq!(second, first + INTERNAL_UNIT_UID_STRIDE);
    assert!(city_internal_unit_uid_base(FIRST_CUSTOM_REGION_SLOT).unwrap() > first + 255);
    assert!(city_internal_unit_uid_base(FIRST_CUSTOM_REGION_SLOT).unwrap() < second);
}
