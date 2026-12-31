//! Thematic Schema 4 allocation tests: allocation shared plot.

use super::*;

#[test]
fn low_pinned_shared_plot_great_work_takes_the_retail_slot_uid() {
    // The native region view clamps a Great Work site uid at or above 1,000,000 to the
    // `1000000` placeholder, so a retail-pinned region must bind the retail region-unit slot uid
    // `1024 + slot` (Confluence Great Work at slot 8 → `1032`), not the Simoder namespace.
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
        1,
    );
    confluence.shared_plot = true;
    let requests = [
        confluence,
        request_with_works("mod.pack", "custom", &[("x1", 8192)], 1),
    ];
    let report = allocate_locally(&requests, &state);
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
    assert!(is_region_view_box_uid(confluence.great_work_uids[0]));
    assert_eq!(shared_plot_great_work_slot_uid(5, 0), Some(1032));
    assert_eq!(shared_plot_great_work_slot_uid(6, 0), Some(1033));
    assert_eq!(
        shared_plot_great_work_slot_uid(REGION_VIEW_BOX_UID_LIMIT as usize, 0),
        None,
        "a slot uid at the native box-id limit is not a region-view box uid"
    );
    // Other regions in a shared-plot batch start at the reserved block end, keeping their low
    // uids disjoint from the shared-plot generated regular/tail uids.
    let custom = by_claim(&report, "mod.pack", "custom");
    assert_eq!(custom.cities[0].city_uid, SHARED_PLOT_LOW_UID_BLOCK_END);
    assert_eq!(
        custom.great_work_uids,
        vec![SHARED_PLOT_LOW_UID_BLOCK_END + 1]
    );
}

#[test]
fn low_pinned_non_shared_plot_great_works_take_the_next_free_low_uids() {
    // A low-uid region without a shared-plot declaration uses the next free box uids after its
    // pinned city uids (Caspiar: cities 1026..=1031, slots 1032/1033).
    let state = AllocationState {
        city_uids: (0..6)
            .map(|index| (format!("caspiar/c{index}"), 1026 + index))
            .collect(),
        ..AllocationState::default()
    };
    let requests = [request_with_works(
        "mod.pack",
        "caspiar",
        &[
            ("c0", 2048),
            ("c1", 2048),
            ("c2", 2048),
            ("c3", 2048),
            ("c4", 2048),
            ("c5", 2048),
        ],
        2,
    )];
    let report = allocate_locally(&requests, &state);
    let caspiar = by_claim(&report, "mod.pack", "caspiar");
    assert_eq!(caspiar.great_work_uids, vec![1032, 1033]);
    assert!(
        caspiar
            .great_work_uids
            .iter()
            .all(|&uid| is_region_view_box_uid(uid))
    );
}

#[test]
fn low_pinned_shared_plot_refuses_an_occupied_retail_slot_uid() {
    // The shared-plot table hard-wires the Great Work to the retail slot uid (Confluence 1032)
    // and generates regular slot uids from 1033 upward; substituting the next low uid (1033)
    // would duplicate the first regular slot uid and fail synthesis. The region is refused with
    // a typed conflict instead, and never allocates 1033.
    let mut state = pinned_confluence_state();
    state.city_uids.insert("other/city".to_string(), 1032);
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
    let report = allocate_locally(&[confluence], &state);
    let confluence = by_claim(&report, "mod.pack", "confluence");
    assert!(
        !confluence.active,
        "occupied retail slot uid must refuse the region"
    );
    assert!(confluence.cities.is_empty());
    assert!(confluence.great_work_uids.is_empty());
    let conflict = failure(&report, confluence);
    assert_eq!(conflict.id(), "shared-plot-uid");
    assert!(matches!(
        conflict.kind,
        ConflictKind::SharedPlotUid { uid: 1032, .. }
    ));
    assert_eq!(conflict.winner, None);
    assert!(conflict.resolution.contains("1032"));
    assert!(
        report
            .regions
            .iter()
            .all(|region| !region.great_work_uids.contains(&1033)),
        "the allocator must not substitute 1033 (first regular slot uid)"
    );
    assert!(
        report
            .regions
            .iter()
            .all(|region| !region.cities.iter().any(|city| city.city_uid == 1033)),
        "no city may take 1033 either"
    );
}

#[test]
fn low_pinned_shared_plot_refuses_an_anchor_outside_the_retail_anchor_range() {
    // N=5 shared-plot anchors may use region-view box uids 1026..=1031 only: 1032 is the Great
    // Work slot uid and 1033+ are generated regular/tail slot uids (1033 = slot 9 route
    // controller); 1024/1025 are the controller/telemetry uids. Any low anchor outside that
    // range would duplicate a table uid, so allocation fails closed.
    for (anchor_uid, note) in [
        (1024, "controller uid 1024"),
        (1025, "telemetry uid 1025"),
        (1032, "Great Work slot uid 1032"),
        (1033, "first regular slot uid 1033 (slot 9)"),
    ] {
        let mut state = pinned_confluence_state();
        state
            .city_uids
            .insert("confluence/c5".to_string(), anchor_uid);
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
        let report = allocate_locally(&[confluence], &state);
        let confluence = by_claim(&report, "mod.pack", "confluence");
        assert!(
            !confluence.active,
            "anchor ({note}) must be refused"
        );
        let conflict = failure(&report, confluence);
        assert_eq!(
            conflict.id(),
            "shared-plot-uid",
            "anchor must be refused as a shared-plot uid conflict"
        );
        assert!(matches!(
            conflict.kind,
            ConflictKind::SharedPlotUid { uid, .. } if uid == anchor_uid
        ));
        assert_eq!(conflict.winner, None);
    }
    // The boundary values remain valid: anchors 1026..=1031 are the retail anchor/tail low slots.
    for uid in 1026..=1031 {
        assert!(
            is_shared_plot_anchor_low_uid(5, uid),
            "shared-plot low anchor must be accepted"
        );
    }
    for uid in [
        0,
        1,
        1024,
        1025,
        1032,
        1033,
        1_000_000,
        SIMODER_CITY_UID_BASE,
    ] {
        assert!(
            !is_shared_plot_anchor_low_uid(5, uid),
            "shared-plot low anchor must be rejected"
        );
    }
    assert!(is_shared_plot_anchor_low_uid(6, 1032));
    assert!(!is_shared_plot_anchor_low_uid(6, 1033));
}

#[test]
fn low_pinned_non_shared_plot_great_work_never_falls_back_to_the_simoder_range() {
    // The 1033 substitution is wrong only for shared-plot tables. A non-shared low-uid region
    // still skips an occupied low uid and stays in the box range.
    let mut state = AllocationState {
        city_uids: (0..6)
            .map(|index| (format!("caspiar/c{index}"), 1026 + index))
            .collect(),
        ..AllocationState::default()
    };
    state.city_uids.insert("other/city".to_string(), 1032);
    let report = allocate_locally(
        &[request_with_works(
            "mod.pack",
            "caspiar",
            &[
                ("c0", 2048),
                ("c1", 2048),
                ("c2", 2048),
                ("c3", 2048),
                ("c4", 2048),
                ("c5", 2048),
            ],
            2,
        )],
        &state,
    );
    let caspiar = by_claim(&report, "mod.pack", "caspiar");
    assert!(caspiar.active);
    assert_eq!(caspiar.great_work_uids, vec![1033, 1034]);
    assert!(
        caspiar
            .great_work_uids
            .iter()
            .all(|&uid| is_region_view_box_uid(uid))
    );
}
