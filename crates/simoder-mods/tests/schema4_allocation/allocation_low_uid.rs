//! Thematic Schema 4 allocation tests: allocation low uid.

use super::*;

#[test]
fn shared_plot_requires_exactly_one_great_work() {
    for great_work_count in [0_usize, 2] {
        let state = pinned_confluence_state();
        let mut confluence = request_with_works(
            "mod.pack",
            "confluence",
            &[
                ("c1", 2048),
                ("c2", 2048),
                ("c3", 2048),
                ("c4", 2048),
                ("c5", 2048),
            ],
            great_work_count,
        );
        confluence.shared_plot = true;
        let report = allocate_regions(&[confluence], &state);
        let confluence = by_claim(&report, "mod.pack", "confluence");
        assert!(!confluence.active, "great_work_count {great_work_count}");
        let conflict = failure(&report, confluence);
        assert_eq!(conflict.id(), "shared-plot-uid");
        assert!(matches!(
            conflict.kind,
            ConflictKind::SharedPlotUid { uid: 1032, .. }
        ));
    }
}

#[test]
fn shared_plot_great_work_slot_uid_rejects_a_later_index() {
    assert_eq!(shared_plot_great_work_slot_uid(5, 0), Some(1032));
    assert_eq!(
        shared_plot_great_work_slot_uid(5, 1),
        None,
        "a second Great Work index would equal the first regular slot uid 1033"
    );
    assert_eq!(shared_plot_great_work_slot_uid(5, 2), None);
}

#[test]
fn low_uid_exhaustion_reports_the_region_view_box_limit() {
    // A low-uid region whose pinned city uid is the last box uid has no low Great Work uid;
    // the conflict reports the low box limit instead of the high site-uid limit.
    let state = AllocationState {
        city_uids: BTreeMap::from([("last/city".to_string(), REGION_VIEW_BOX_UID_LIMIT - 1)]),
        ..AllocationState::default()
    };
    let report = allocate_regions(
        &[request_with_works("mod.pack", "last", &[("city", 2048)], 1)],
        &state,
    );
    let region = by_claim(&report, "mod.pack", "last");
    assert!(!region.active);
    let conflict = failure(&report, region);
    assert_eq!(conflict.id(), "uid-range");
    assert!(matches!(
        conflict.kind,
        ConflictKind::UidRange { value, .. } if value == REGION_VIEW_BOX_UID_LIMIT
    ));
    assert!(
        conflict.resolution.contains("region-view box uid"),
        "resolution should name the low box range: {}",
        conflict.resolution
    );
}

#[test]
fn fresh_default_allocation_uses_low_region_view_box_uids() {
    // No persisted pins: a fresh non-shared region gets city uids 1026.. and Great Work slots
    // after them, all inside the native region-view box range, so CityBox/GW proxy 0x29BFE583
    // bins resolve instead of clamping to 1000000.
    let report = allocate_regions(
        &[request_with_works(
            "mod.pack",
            "poznan",
            &[
                ("komorniki", 2048),
                ("lubon", 4096),
                ("poznan", 8192),
                ("suchy-las", 2048),
                ("swarzedz", 4096),
            ],
            3,
        )],
        &AllocationState::default(),
    );
    assert_eq!(report.conflicts.len(), 0);
    let poznan = by_claim(&report, "mod.pack", "poznan");
    assert_eq!(
        poznan
            .cities
            .iter()
            .map(|city| city.city_uid)
            .collect::<Vec<_>>(),
        [1026, 1027, 1028, 1029, 1030]
    );
    assert_eq!(poznan.great_work_uids, vec![1031, 1032, 1033]);
    assert!(
        poznan
            .cities
            .iter()
            .map(|city| city.city_uid)
            .chain(poznan.great_work_uids.iter().copied())
            .all(is_region_view_box_uid),
        "fresh default city and Great Work uids stay below the native region-view clamp"
    );
}

#[test]
fn shared_plot_fresh_allocation_gets_retail_slot_uids_and_keeps_other_regions_disjoint() {
    // A shared-plot region needs no pre-seeded pins: it gets the retail anchor uids 1026..=1030
    // and Great Work 1032, while every other region in the batch starts at the reserved block end
    // (F-11: a non-shared low region can never equal a generated shared-plot regular/tail uid).
    // Order does not matter: the non-shared region comes first here.
    let mut confluence = request_with_works(
        "mod.pack",
        "confluence",
        &[
            ("c1", 2048),
            ("c2", 2048),
            ("c3", 2048),
            ("c4", 2048),
            ("c5", 2048),
        ],
        1,
    );
    confluence.shared_plot = true;
    let report = allocate_regions(
        &[
            request_with_works("mod.pack", "custom", &[("x1", 8192), ("x2", 8192)], 2),
            confluence,
        ],
        &AllocationState::default(),
    );
    assert_eq!(report.conflicts.len(), 0);
    let confluence = by_claim(&report, "mod.pack", "confluence");
    assert_eq!(
        confluence
            .cities
            .iter()
            .map(|city| city.city_uid)
            .collect::<Vec<_>>(),
        [1026, 1027, 1028, 1029, 1030]
    );
    assert_eq!(confluence.great_work_uids, vec![1032]);
    let custom = by_claim(&report, "mod.pack", "custom");
    assert_eq!(
        custom
            .cities
            .iter()
            .map(|city| city.city_uid)
            .collect::<Vec<_>>(),
        [
            SHARED_PLOT_LOW_UID_BLOCK_END,
            SHARED_PLOT_LOW_UID_BLOCK_END + 1
        ]
    );
    assert_eq!(
        custom.great_work_uids,
        vec![
            SHARED_PLOT_LOW_UID_BLOCK_END + 2,
            SHARED_PLOT_LOW_UID_BLOCK_END + 3
        ]
    );
    let mut all: Vec<u32> = confluence
        .cities
        .iter()
        .map(|city| city.city_uid)
        .chain(confluence.great_work_uids.iter().copied())
        .chain(custom.cities.iter().map(|city| city.city_uid))
        .chain(custom.great_work_uids.iter().copied())
        .collect();
    let total = all.len();
    all.sort_unstable();
    all.dedup();
    assert_eq!(
        all.len(),
        total,
        "shared-plot and other-region uids are disjoint"
    );
    assert!(all.iter().all(|&uid| is_region_view_box_uid(uid)));
}

#[test]
fn legacy_high_pinned_region_keeps_the_high_namespace_for_new_siblings() {
    // A region created before the region-view box-uid rule keeps its high pins; a new sibling
    // city and its Great Work stay high instead of mixing low and high ids. The low pool is still
    // available to fresh regions.
    let state = AllocationState {
        city_uids: BTreeMap::from([
            ("legacy/c1".to_string(), SIMODER_CITY_UID_BASE),
            ("legacy/c2".to_string(), SIMODER_CITY_UID_BASE + 1),
        ]),
        ..AllocationState::default()
    };
    let report = allocate_regions(
        &[
            request_with_works(
                "mod.pack",
                "legacy",
                &[("c1", 8192), ("c2", 8192), ("c3", 8192)],
                1,
            ),
            request_with_works("mod.pack", "fresh", &[("f1", 8192)], 1),
        ],
        &state,
    );
    assert_eq!(report.conflicts.len(), 0);
    let legacy = by_claim(&report, "mod.pack", "legacy");
    assert_eq!(
        legacy
            .cities
            .iter()
            .map(|city| city.city_uid)
            .collect::<Vec<_>>(),
        [
            SIMODER_CITY_UID_BASE,
            SIMODER_CITY_UID_BASE + 1,
            SIMODER_CITY_UID_BASE + 2,
        ]
    );
    assert_eq!(legacy.great_work_uids, vec![SIMODER_CITY_UID_BASE + 3]);
    assert!(
        legacy
            .cities
            .iter()
            .map(|city| city.city_uid)
            .chain(legacy.great_work_uids.iter().copied())
            .all(|uid| !is_region_view_box_uid(uid)),
        "legacy region pins and new siblings stay in the high Simoder namespace"
    );
    let fresh = by_claim(&report, "mod.pack", "fresh");
    assert_eq!(fresh.cities[0].city_uid, REGION_VIEW_BOX_UID_BASE);
    assert_eq!(fresh.great_work_uids, vec![REGION_VIEW_BOX_UID_BASE + 1]);
}
