//! Thematic EGB unit-table and state-tail tests: egb region tables.

use super::*;

#[test]
fn trade_partner_and_link_ids_follow_component_rules() {
    ensure_game_data();
    // Fixture A shape: three two-city components; exact Caspiar B-trade-row families.
    let paired = [0usize, 0, 1, 1, 2, 2];
    let partners: Vec<usize> = (0..6)
        .map(|city| trade_partner_index(city, &paired))
        .collect();
    assert_eq!(partners, vec![1, 0, 3, 2, 5, 4]);
    let link = |city: usize, target: usize| trade_link_unit_id(city, target, &paired);
    assert_eq!(link(0, 1), 0x4109_A3CD);
    assert_eq!(
        link(0, 2),
        0x4109_A3CE,
        "A1 to B1: component ranks 0-1, both local 0"
    );
    assert_eq!(
        link(0, 3),
        0x4109_A3CF,
        "A1 to B2: component ranks 0-1, local 0 vs 1"
    );
    assert_eq!(
        link(0, 4),
        0x4109_A3C8,
        "A1 to C1: component ranks 0-2, both local 0"
    );
    assert_eq!(
        link(0, 5),
        0x4109_A3C9,
        "A1 to C2: component ranks 0-2, local 0 vs 1"
    );
    assert_eq!(link(1, 0), 0x4109_A3CD);
    assert_eq!(link(1, 2), 0x4109_A3CF, "A2 (local 1) to B1 (local 0)");
    assert_eq!(link(1, 3), 0x4109_A3CE, "A2 to B2: both local 1");
    assert_eq!(link(1, 4), 0x4109_A3C9, "A2 (local 1) to C1 (local 0)");
    assert_eq!(link(1, 5), 0x4109_A3C8, "A2 to C2: both local 1");
    assert_eq!(link(2, 3), 0x4109_A3CD);
    assert_eq!(link(2, 0), 0x4109_A3CE, "B1 to A1: both local 0");
    assert_eq!(link(2, 1), 0x4109_A3CF);
    assert_eq!(link(2, 4), 0x4109_A3CA, "B1 (local 0) to C1 (local 0)");
    assert_eq!(link(2, 5), 0x4109_A3CB);
    assert_eq!(link(4, 5), 0x4109_A3CD);
    assert_eq!(link(4, 0), 0x4109_A3C8, "C1 (local 0) to A1 (local 0)");
    assert_eq!(link(4, 1), 0x4109_A3C9);
    assert_eq!(link(4, 2), 0x4109_A3CA);
    assert_eq!(link(4, 3), 0x4109_A3CB);
    assert_eq!(link(5, 0), 0x4109_A3C9, "C2 (local 1) to A1 (local 0)");
    assert_eq!(link(5, 1), 0x4109_A3C8, "C2 to A2: both local 1");
    assert_eq!(link(5, 2), 0x4109_A3CB);
    assert_eq!(link(5, 3), 0x4109_A3CA);
    // Fixture B shape: one six-city component. Partner is the cyclic next city; the remaining links
    // take CE, CF, C8, C9 in target binding order.
    let single = [0usize; 6];
    let cyclic: Vec<usize> = (0..6)
        .map(|city| trade_partner_index(city, &single))
        .collect();
    assert_eq!(cyclic, vec![1, 2, 3, 4, 5, 0]);
    for (city, &partner) in cyclic.iter().enumerate() {
        let others: Vec<usize> = (0..6)
            .filter(|&index| index != city && index != partner)
            .collect();
        assert_eq!(trade_link_unit_id(city, partner, &single), 0x4109_A3CD);
        let expected = [0x4109_A3CE, 0x4109_A3CF, 0x4109_A3C8, 0x4109_A3C9];
        for (target, want) in others.into_iter().zip(expected) {
            assert_eq!(
                trade_link_unit_id(city, target, &single),
                want,
                "city {city} -> {target}"
            );
        }
    }
    // A city alone in its component is its own partner (no unconnected city is bound); a three-city
    // component cycles.
    assert_eq!(trade_partner_index(0, &[0, 1, 2]), 0);
    assert_eq!(trade_partner_index(1, &[0, 1, 2]), 1);
    assert_eq!(trade_partner_index(2, &[0, 1, 2]), 2);
    // Self-partner: no target is the partner. Every other city is isolated, so there is no
    // fallback target and direct calls return the first fallback id; the facade emits no links for
    // an isolated city or to an isolated target.
    assert_eq!(trade_link_unit_id(0, 1, &[0, 1, 2]), 0x4109_A3CE);
    assert_eq!(trade_link_unit_id(0, 2, &[0, 1, 2]), 0x4109_A3CE);
    assert_eq!(trade_partner_index(0, &[0, 0, 0]), 1);
    assert_eq!(trade_partner_index(1, &[0, 0, 0]), 2);
    assert_eq!(trade_partner_index(2, &[0, 0, 0]), 0);
    assert_eq!(trade_link_unit_id(0, 2, &[0, 0, 0]), 0x4109_A3CE);
    assert_eq!(trade_partner_index(0, &[0]), 0);
    // Fixture B2 shape (T1, T2, T3, B1, B2, B3; only T2 detached): T2 binds itself, every connected
    // city's partner is its cyclic successor inside component {T1, T3, B1, B2, B3}.
    let b2 = [0usize, 1, 0, 0, 0, 0];
    let b2_partners: Vec<usize> = (0..6).map(|city| trade_partner_index(city, &b2)).collect();
    assert_eq!(b2_partners, vec![2, 1, 3, 4, 5, 0]);
}

#[test]
fn region_tiers_cover_plot_anchors_plot_aux_and_great_works() {
    ensure_game_data();
    // Components: 0 = {c0} with GW0, 1 = {c1,c2} with GW1, 2 = {c3} with GW2, 3 = {c4} with no
    // GW. GW3 is unattached. Each city emits one plot anchor + two plot auxiliaries; each Great
    // Work emits one site + two aux units.
    let cities = cities(&[
        (0.0, 0.0),
        (1000.0, 0.0),
        (2000.0, 0.0),
        (3000.0, 0.0),
        (4000.0, 0.0),
    ]);
    let gws = works(&[
        (0.0, 100.0),
        (1000.0, 100.0),
        (2000.0, 100.0),
        (3000.0, 100.0),
    ]);
    let city_components = [0usize, 1, 1, 2, 3];
    let work_components = [Some(0usize), Some(1), Some(2), None];
    let graph = UnitGraphInput {
        city_components: &city_components,
        great_work_components: &work_components,
    };
    let elevation = -846.0_f32;
    let minimal = region_unit_table(&RegionUnitInputs {
        cities: &cities,
        great_works: &gws,
        graph,
        road_elevation: elevation,
        options: UnitOptions::minimal(),
    })
    .unwrap();
    // 5 anchors + 4 GW sites + 8 GW aux + 10 plot aux = 27 units.
    assert_eq!(minimal.units.len(), 27);
    assert_eq!(minimal.next_uid(), 222);
    assert_eq!(
        unit_ids(&minimal),
        vec![
            0x8C9C_3F0F, // anchor c0
            0x8C9C_3F0F, // anchor c1
            0x8C9C_3F0F, // anchor c2
            0x8C9C_3F0F, // anchor c3
            0x8C9C_3F0F, // anchor c4
            0x0EAA_3965,
            0xDA9F_C2BA,
            0xDA9F_C2BA,
            0x0EAA_3965,
            0xDA9F_C2BA,
            0xDA9F_C2BA,
            0x0EAA_3965,
            0xDA9F_C2BA,
            0xDA9F_C2BA,
            0x0EAA_3965,
            0xDA9F_C2BA,
            0xDA9F_C2BA,
            0x752D_7FDD, // plot aux c0 south
            0x133D_5E11, // plot aux c0 north
            0x752D_7FDD, // plot aux c1 south
            0x133D_5E11, // plot aux c1 north
            0x752D_7FDD, // plot aux c2 south
            0x133D_5E11, // plot aux c2 north
            0x752D_7FDD, // plot aux c3 south
            0x133D_5E11, // plot aux c3 north
            0x752D_7FDD, // plot aux c4 south
            0x133D_5E11, // plot aux c4 north
        ]
    );
    let uids: Vec<u32> = minimal.units.iter().map(|unit| unit.uid).collect();
    assert_eq!(
        uids,
        vec![
            100, 101, 102, 103, 104, // anchors keep the city uids
            200, 204, 205, 201, 206, 207, 202, 208, 209, 203, 210, 211, // GW sites + aux
            212, 213, 214, 215, 216, 217, 218, 219, 220, 221, // allocated plot aux
        ]
    );
    let connections = |slot: usize| minimal.units[slot].connections.clone();
    // Slots: anchors 0..4, GW0 (5,6,7), GW1 (8,9,10), GW2 (11,12,13), GW3 (14,15,16), plot aux
    // c0 (17,18), c1 (19,20), c2 (21,22), c3 (23,24), c4 (25,26). Anchor connections list the
    // component Great-Work site/aux units and then the city's south/north plot auxiliaries.
    assert_eq!(connections(0), vec![5, 6, 7, 17, 18], "GW0 + plot aux");
    assert_eq!(connections(1), vec![8, 9, 10, 19, 20], "GW1 + plot aux");
    assert_eq!(connections(2), vec![8, 9, 10, 21, 22]);
    assert_eq!(connections(3), vec![11, 12, 13, 23, 24]);
    assert_eq!(
        connections(4),
        vec![25, 26],
        "component without a Great Work still links its plot auxiliaries"
    );
    assert_eq!(
        connections(5),
        vec![6, 7, 0],
        "one marker: [DA9a, DA9b, M0]"
    );
    assert_eq!(connections(6), vec![0, 5]);
    assert_eq!(connections(7), vec![0, 5]);
    assert_eq!(
        connections(8),
        vec![9, 1, 10, 2],
        "two markers: [DA9a, M0, DA9b, M1]"
    );
    assert_eq!(connections(9), vec![1, 8]);
    assert_eq!(connections(10), vec![2, 8]);
    assert_eq!(connections(11), vec![12, 13, 3]);
    assert_eq!(connections(12), vec![3, 11]);
    assert_eq!(connections(13), vec![3, 11]);
    assert_eq!(connections(14), vec![15, 16], "unattached GW: [DA9a, DA9b]");
    assert_eq!(connections(15), vec![14]);
    assert_eq!(connections(16), vec![14]);
    for (slot, &(x, y)) in [
        (0.0, 0.0),
        (1000.0, 0.0),
        (2000.0, 0.0),
        (3000.0, 0.0),
        (4000.0, 0.0),
    ]
    .iter()
    .enumerate()
    {
        let unit = &minimal.units[slot];
        assert_eq!(unit.position, [x, y, elevation]);
        assert_eq!(unit.rotation, IDENTITY_ROTATION);
        assert_eq!(unit.map_x, (x + 1024.0) / 2048.0);
        assert_eq!(unit.map_y, (y + 1024.0) / 2048.0);
        assert_eq!(unit.site_uid(), None, "plot anchors carry no site bin");
        assert_eq!(unit.flags, 14);
        assert_eq!(unit.control16, [0, 0, 0xFFFF_FFFF, 0]);
        // 22 anchor bins: fixed retail values, zero deposit ratings when None, EAFB3FE5 = 0.
        assert_eq!(unit.bins.len(), 22);
        for (key, value) in [
            (0xD713_0C6F, 1),
            (0xF2F7_F84E, 1),
            (0xD461_8005, 1),
            (0xF37E_8D4C, 1),
            (0xC12A_07C1, 1),
            (0x8A7B_46D8, 1),
            (0xCD99_DB3E, 1),
            (0x533B_3F58, 1),
            (0xF745_B534, 1),
            (0x516F_4218, 1),
            (0x0D2B_068B, 1),
            (0xF53B_BF33, 1),
            (0x8D4E_4210, 1),
            (0x6C70_C8C2, 4),
            (0x02EC_1CAC, 4),
            (0x7EBF_2822, 4),
            (0x065B_BC0E, 4),
            (0xEAFB_3FE5, 0),
        ] {
            assert_eq!(
                unit.bins.iter().find(|(bin, _)| *bin == key),
                Some(&(key, value)),
                "anchor bin 0x{key:08X}"
            );
        }
        for key in [0x5A06_8F86u32, 0x6AAD_3F41, 0x4FAD_14C9, 0x6AA4_AD48] {
            assert_eq!(
                unit.bins.iter().find(|(bin, _)| *bin == key),
                Some(&(key, 0)),
                "anchor deposit bin 0x{key:08X} defaults to zero"
            );
        }
    }
    for (work_index, slot) in [5usize, 8, 11, 14].into_iter().enumerate() {
        let work = gws[work_index];
        let site = &minimal.units[slot];
        assert_eq!(site.id, 0x0EAA_3965);
        assert_eq!(site.position, [work.x_meters, work.y_meters, elevation]);
        assert_eq!(
            site.uid, work.site_uid,
            "Great-Works site unit reuses the GW uid"
        );
        assert_eq!(site.site_uid(), None, "0EAA3965 carries no site bin");
        assert_eq!(site.rotation, IDENTITY_ROTATION);
        assert_eq!(minimal.units[slot + 1].position, site.position);
        assert_eq!(minimal.units[slot + 2].position, site.position);
        assert_eq!(minimal.units[slot + 1].id, 0xDA9F_C2BA);
        assert_eq!(minimal.units[slot + 2].id, 0xDA9F_C2BA);
    }
    // Plot auxiliaries: south at y-4000, north at y+4000, both at anchor z + 800, flags 14,
    // identity rotation, ctrl [0,0,FFFFFFFF,3], connected only to their city anchor.
    for (city_index, &(x, y)) in [
        (0.0, 0.0),
        (1000.0, 0.0),
        (2000.0, 0.0),
        (3000.0, 0.0),
        (4000.0, 0.0),
    ]
    .iter()
    .enumerate()
    {
        let (south_slot, north_slot) = (17 + 2 * city_index, 18 + 2 * city_index);
        let anchor_z = elevation + 800.0;
        assert_eq!(
            minimal.units[south_slot].position,
            [x, y - 4000.0, anchor_z]
        );
        assert_eq!(
            minimal.units[north_slot].position,
            [x, y + 4000.0, anchor_z]
        );
        for slot in [south_slot, north_slot] {
            let unit = &minimal.units[slot];
            assert_eq!(unit.rotation, IDENTITY_ROTATION);
            assert_eq!(unit.flags, 14);
            assert_eq!(unit.control16, [0, 0, 0xFFFF_FFFF, 3]);
            assert!(unit.bins.is_empty(), "plot aux carries no bins");
            assert_eq!(unit.connections, vec![city_index as u32]);
        }
    }
    // Tier R2: only the two-city component emits pair markers; positions are the 10% offsets.
    let full = region_unit_table(&RegionUnitInputs {
        cities: &cities,
        great_works: &gws,
        graph,
        road_elevation: elevation,
        options: UnitOptions::full(),
    })
    .unwrap();
    assert_eq!(full.units.len(), 29);
    assert_eq!(full.next_uid(), 224);
    assert_eq!(&unit_ids(&full)[27..], &[0x9822_2E3C, 0x9822_2E3C]);
    let pair_uids: Vec<u32> = full.units[27..].iter().map(|unit| unit.uid).collect();
    assert_eq!(pair_uids, vec![222, 223]);
    let pair_pos = |slot: usize| full.units[slot].position;
    assert_eq!(
        pair_pos(27),
        [1100.0, 0.0, SCHEMATIC_UNIT_Z],
        "c1 + 0.1 * (c2 - c1)"
    );
    assert_eq!(
        pair_pos(28),
        [1900.0, 0.0, SCHEMATIC_UNIT_Z],
        "c2 + 0.1 * (c1 - c2)"
    );
    assert_eq!(
        full.units[27].map_x,
        (1100.0 + REGION_UNIT_MAP_HALF) / (2.0 * REGION_UNIT_MAP_HALF)
    );
    assert_eq!(full.units[27].position[2], SCHEMATIC_UNIT_Z);
    assert_eq!(full.units[1].connections, vec![27, 28, 8, 9, 10, 19, 20]);
    assert_eq!(full.units[2].connections, vec![28, 27, 8, 9, 10, 21, 22]);
    assert_eq!(full.units[27].connections, vec![1, 28]);
    assert_eq!(full.units[28].connections, vec![2, 27]);
    assert_eq!(
        full.units[0].connections,
        vec![5, 6, 7, 17, 18],
        "GW0 component unchanged"
    );
    assert_eq!(full.units[3].connections, vec![11, 12, 13, 23, 24]);
    assert_eq!(full.units[4].connections, vec![25, 26]);
    assert_eq!(full.units[8].connections, vec![9, 1, 10, 2]);
}

#[test]
fn region_unit_table_rejects_invalid_inputs() {
    ensure_game_data();
    let gws = works(&[(0.0, 0.0)]);
    let cities_one = cities(&[(0.0, 0.0)]);
    let empty_works: [Option<usize>; 0] = [];
    let one = [0usize];
    let some = [Some(0usize)];
    assert!(matches!(
        region_unit_table(&RegionUnitInputs {
            cities: &[],
            great_works: &[],
            graph: UnitGraphInput {
                city_components: &[],
                great_work_components: &[]
            },
            road_elevation: -846.0,
            options: UnitOptions::minimal()
        }),
        Err(UnitPlanError::NoCities)
    ));
    assert!(matches!(
        region_unit_table(&RegionUnitInputs {
            cities: &cities_one,
            great_works: &gws,
            graph: UnitGraphInput {
                city_components: &[0, 0],
                great_work_components: &some
            },
            road_elevation: -846.0,
            options: UnitOptions::minimal()
        }),
        Err(UnitPlanError::GraphLength {
            field: "city_components",
            expected: 1,
            actual: 2
        })
    ));
    assert!(matches!(
        region_unit_table(&RegionUnitInputs {
            cities: &cities_one,
            great_works: &gws,
            graph: UnitGraphInput {
                city_components: &one,
                great_work_components: &empty_works
            },
            road_elevation: -846.0,
            options: UnitOptions::minimal()
        }),
        Err(UnitPlanError::GraphLength {
            field: "great_work_components",
            expected: 1,
            actual: 0
        })
    ));
    let zero_city = [RegionCityPlacement {
        uid: 0,
        x_meters: 0.0,
        y_meters: 0.0,
        anchor_z: -846.0,
        box_half_meters: [4096.0, 4096.0],
        deposit_ratings: None,
    }];
    assert!(matches!(
        region_unit_table(&RegionUnitInputs {
            cities: &zero_city,
            great_works: &[],
            graph: UnitGraphInput {
                city_components: &[0],
                great_work_components: &[]
            },
            road_elevation: -846.0,
            options: UnitOptions::minimal()
        }),
        Err(UnitPlanError::ZeroSiteUid {
            kind: "city",
            index: 0
        })
    ));
    let zero_work = [GreatWorkPlacement {
        site_uid: 0,
        x_meters: 0.0,
        y_meters: 0.0,
    }];
    assert!(matches!(
        region_unit_table(&RegionUnitInputs {
            cities: &cities_one,
            great_works: &zero_work,
            graph: UnitGraphInput {
                city_components: &[0],
                great_work_components: &[Some(0)]
            },
            road_elevation: -846.0,
            options: UnitOptions::minimal()
        }),
        Err(UnitPlanError::ZeroSiteUid {
            kind: "great work",
            index: 0
        })
    ));
    // A city uid colliding with a Great-Work uid is rejected by the table's uniqueness check.
    let colliding_city = [RegionCityPlacement {
        uid: WORK_BASE,
        x_meters: 0.0,
        y_meters: 0.0,
        anchor_z: -846.0,
        box_half_meters: [4096.0, 4096.0],
        deposit_ratings: None,
    }];
    assert!(matches!(
        region_unit_table(&RegionUnitInputs {
            cities: &colliding_city,
            great_works: &gws,
            graph: UnitGraphInput {
                city_components: &[0],
                great_work_components: &[Some(0)]
            },
            road_elevation: -846.0,
            options: UnitOptions::minimal()
        }),
        Err(UnitPlanError::Unit(UnitError::DuplicateUid { uid: 200 }))
    ));
}
