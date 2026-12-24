//! Thematic EGB unit-table and state-tail tests: egb city tables.

use super::*;

#[test]
fn city_unit_table_core_hub_conflict_links_and_markers() {
    ensure_game_data();
    let cities = cities(&[(0.0, 0.0), (8192.0, 0.0), (16384.0, 0.0)]);
    let gws = works(&[(8192.0, 4096.0)]);
    let city_components = [0usize, 0, 0];
    let work_components = [Some(0usize)];
    let graph = UnitGraphInput {
        city_components: &city_components,
        great_work_components: &work_components,
    };
    let elevation = -846.0_f32;
    let tangent = [0.0, 1.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 1.0];
    let marker_a = marker(2048.0, 4016.0, IDENTITY_ROTATION);
    let marker_b = marker(
        1024.0,
        4016.0,
        [-1.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 1.0],
    );
    let markers = [marker_a, marker_b];
    // Portal far from the donor trading local point (2048,0): hub stays at donor (2048,0,244.7).
    let minimal = city_unit_table(&CityUnitInputs {
        city_index: 0,
        cities: &cities,
        great_works: &gws,
        graph,
        road_elevation: elevation,
        portal_position: [2048.0, 3000.0, elevation],
        portal_rotation: tangent,
        edge_markers: &markers,
        options: UnitOptions::minimal(),
    })
    .unwrap();
    assert_eq!(minimal.units.len(), 18);
    assert_eq!(minimal.next_uid(), 215);
    assert_eq!(
        unit_ids(&minimal),
        vec![
            0x484E_6E46,
            0xE970_8DA6,
            0xEAD3_8A03,
            0xEAD3_8A03,
            0xEAD3_8A03,
            0x3232_4E80,
            0x8C21_4A11,
            0xFDC1_2539,
            0xF9CB_4467,
            0xC557_A5D1,
            0x9085_E5AC,
            0x4109_A3CD,
            0xA70F_D2CA,
            0xA30B_4F58,
            0xB942_6ECA,
            0xC069_767C,
            0x22DD_0345,
            0x22DD_0345,
        ]
    );
    for (slot, &(x, y)) in [(0.0, 0.0), (8192.0, 0.0), (16384.0, 0.0)]
        .iter()
        .enumerate()
    {
        let unit = &minimal.units[2 + slot];
        assert_eq!(unit.position, [x, y, elevation]);
        assert_eq!(unit.site_uid(), Some(CITY_BASE + slot as u32));
        assert_eq!(unit.uid, CITY_BASE + slot as u32);
        assert_eq!(unit.rotation, IDENTITY_ROTATION);
        assert_eq!(
            unit.map_x,
            (x + CITY_UNIT_MAP_HALF) / (2.0 * CITY_UNIT_MAP_HALF)
        );
    }
    assert_eq!(minimal.units[5].position, [8192.0, 4096.0, elevation]);
    assert_eq!(minimal.units[5].site_uid(), Some(WORK_BASE));
    assert_eq!(minimal.units[5].uid, WORK_BASE);
    assert_eq!(minimal.units[5].connections, vec![6]);
    assert_eq!(minimal.units[6].position, [8192.0, 4096.0, elevation]);
    assert_eq!(minimal.units[6].site_uid(), Some(WORK_BASE));
    assert_eq!(minimal.units[6].uid, 203);
    assert_eq!(minimal.units[6].connections, vec![5]);
    // Hub: partner is the cyclic next city in the component (city 1); portal far from (2048,0).
    let hub = &minimal.units[11];
    assert_eq!(hub.position, [2048.0, 0.0, SCHEMATIC_UNIT_Z]);
    assert_eq!(hub.site_uid(), Some(CITY_BASE + 1));
    assert_eq!(hub.uid, 208);
    assert_eq!(hub.connections, vec![12, 13, 14, 15]);
    assert_eq!(
        hub.map_x,
        (2048.0 + CITY_UNIT_MAP_HALF) / (2.0 * CITY_UNIT_MAP_HALF)
    );
    // Road portal carries the authored position and rotation; local portals keep donor transforms.
    let road = &minimal.units[12];
    assert_eq!(road.position, [2048.0, 3000.0, elevation]);
    assert_eq!(road.rotation, tangent);
    assert_eq!(road.uid, 209);
    assert_eq!(
        road.map_y,
        (3000.0 + CITY_UNIT_MAP_HALF) / (2.0 * CITY_UNIT_MAP_HALF)
    );
    assert_eq!(road.connections, vec![11]);
    assert_eq!(minimal.units[13].position, [2112.0, -4032.0, elevation]);
    assert_eq!(minimal.units[14].position, [-1024.0, 0.0, -863.0]);
    assert_eq!(minimal.units[15].position, [2048.0, 3800.0, -155.3]);
    for unit in &minimal.units[13..=15] {
        assert_eq!(unit.connections, vec![11]);
    }
    // Explicit edge markers, in supplied order; flags 14, no site bin, no connections.
    for (offset, expected) in [(16usize, marker_a), (17usize, marker_b)].into_iter() {
        let unit = &minimal.units[offset];
        assert_eq!(unit.id, 0x22DD_0345);
        assert_eq!(unit.position, expected.position);
        assert_eq!(unit.rotation, expected.rotation);
        assert_eq!(unit.flags, 14);
        assert_eq!(unit.site_uid(), None);
        assert!(unit.connections.is_empty());
    }
    assert_eq!(minimal.units[16].uid, 213);
    assert_eq!(minimal.units[17].uid, 214);
    // Site-bound units keep site uids; allocated uids run from max(site uid)+1 in slot order.
    assert_eq!(minimal.units[0].uid, 201);
    assert_eq!(minimal.units[1].uid, 202);
    assert_eq!(minimal.units[7].uid, 204);
    // Portal within 256 m of (2048,0) moves the hub to (2048,1024,244.7).
    let near = city_unit_table(&CityUnitInputs {
        city_index: 0,
        cities: &cities,
        great_works: &gws,
        graph,
        road_elevation: elevation,
        portal_position: [2048.0, 250.0, elevation],
        portal_rotation: IDENTITY_ROTATION,
        edge_markers: &[],
        options: UnitOptions::minimal(),
    })
    .unwrap();
    assert_eq!(
        near.units[11].position,
        [2048.0, 1024.0, SCHEMATIC_UNIT_Z],
        "within 256 m of (2048,0)"
    );
    assert_eq!(near.units[12].position, [2048.0, 250.0, elevation]);
    assert_eq!(
        near.units.len(),
        16,
        "no markers supplied -> no marker units"
    );
    // Full Tier C2: one non-partner target (city 2, uid 102) adds link + remote boat/air proxies.
    let full = city_unit_table(&CityUnitInputs {
        city_index: 0,
        cities: &cities,
        great_works: &gws,
        graph,
        road_elevation: elevation,
        portal_position: [2048.0, 3000.0, elevation],
        portal_rotation: tangent,
        edge_markers: &[marker_a],
        options: UnitOptions::full(),
    })
    .unwrap();
    // 16 core units + 3 trade-link units + 1 marker = 20.
    assert_eq!(full.units.len(), 20);
    assert_eq!(full.next_uid(), 217);
    assert_eq!(
        full.units[16].id, 0x4109_A3CE,
        "3-city fallback: first non-partner target gets CE"
    );
    assert_eq!(full.units[16].position, [1638.4, 0.0, SCHEMATIC_UNIT_Z]);
    assert_eq!(full.units[16].site_uid(), Some(CITY_BASE + 2));
    assert_eq!(full.units[16].uid, 213);
    assert_eq!(full.units[16].connections, vec![17, 18]);
    assert_eq!(full.units[17].id, 0xB942_6ECA);
    assert_eq!(full.units[17].position, [16384.0, 0.0, -863.0]);
    assert_eq!(
        full.units[17].site_uid(),
        Some(0),
        "remote proxies clone the donor portal's zero site bin"
    );
    assert_eq!(full.units[17].connections, vec![16]);
    assert_eq!(full.units[18].id, 0xC069_767C);
    assert_eq!(full.units[18].position, [16384.0, 0.0, -155.3]);
    assert_eq!(full.units[18].connections, vec![16]);
    assert_eq!(full.units[19].id, 0x22DD_0345);
    assert_eq!(full.units[19].position, marker_a.position);
    assert_eq!(full.units[19].uid, 216);
    // City 1 (middle): partner is the cyclic next city (city 2); CityBoxes are relative to city 1.
    let middle = city_unit_table(&CityUnitInputs {
        city_index: 1,
        cities: &cities,
        great_works: &gws,
        graph,
        road_elevation: elevation,
        portal_position: [2048.0, 0.0, elevation],
        portal_rotation: IDENTITY_ROTATION,
        edge_markers: &[],
        options: UnitOptions::minimal(),
    })
    .unwrap();
    assert_eq!(middle.units.len(), 16);
    assert_eq!(middle.units[2].position, [-8192.0, 0.0, elevation]);
    assert_eq!(middle.units[3].position, [0.0, 0.0, elevation]);
    assert_eq!(middle.units[4].position, [8192.0, 0.0, elevation]);
    assert_eq!(middle.units[5].position, [0.0, 4096.0, elevation]);
    assert_eq!(middle.units[6].position, [0.0, 4096.0, elevation]);
    assert_eq!(
        middle.units[11].position,
        [2048.0, 1024.0, SCHEMATIC_UNIT_Z]
    );
    assert_eq!(
        middle.units[11].site_uid(),
        Some(CITY_BASE + 2),
        "city 1 partner is city 2"
    );
    // City 2 (last): partner wraps to city 0.
    let last = city_unit_table(&CityUnitInputs {
        city_index: 2,
        cities: &cities,
        great_works: &gws,
        graph,
        road_elevation: elevation,
        portal_position: [2048.0, 0.0, elevation],
        portal_rotation: IDENTITY_ROTATION,
        edge_markers: &[],
        options: UnitOptions::minimal(),
    })
    .unwrap();
    assert_eq!(
        last.units[11].site_uid(),
        Some(CITY_BASE),
        "city 2 partner wraps to city 0"
    );
}

#[test]
fn city_unit_table_rejects_invalid_inputs() {
    ensure_game_data();
    let cities = cities(&[(0.0, 0.0), (8192.0, 0.0)]);
    let gws = works(&[(0.0, 0.0)]);
    let graph = UnitGraphInput {
        city_components: &[0, 0],
        great_work_components: &[Some(0)],
    };
    let base = |city_index: usize| CityUnitInputs {
        city_index,
        cities: &cities,
        great_works: &gws,
        graph,
        road_elevation: -846.0,
        portal_position: [2048.0, 0.0, -846.0],
        portal_rotation: IDENTITY_ROTATION,
        edge_markers: &[],
        options: UnitOptions::minimal(),
    };
    assert!(matches!(
        city_unit_table(&base(2)),
        Err(UnitPlanError::CityOutOfRange {
            index: 2,
            cities: 2
        })
    ));
    let mut zero_city = cities.clone();
    zero_city[1].uid = 0;
    let mut input = base(0);
    input.cities = &zero_city;
    assert!(matches!(
        city_unit_table(&input),
        Err(UnitPlanError::ZeroSiteUid {
            kind: "city",
            index: 1
        })
    ));
    let mut zero_work = gws.clone();
    zero_work[0].site_uid = 0;
    let mut input = base(0);
    input.great_works = &zero_work;
    assert!(matches!(
        city_unit_table(&input),
        Err(UnitPlanError::ZeroSiteUid {
            kind: "great work",
            index: 0
        })
    ));
    let mut input = base(0);
    let bad_components = [0usize];
    input.graph = UnitGraphInput {
        city_components: &bad_components,
        great_work_components: &[Some(0)],
    };
    assert!(matches!(
        city_unit_table(&input),
        Err(UnitPlanError::GraphLength {
            field: "city_components",
            expected: 2,
            actual: 1
        })
    ));
    // Colliding city/Great-Work site uids are rejected by the table's uid uniqueness check.
    let mut colliding = cities.clone();
    colliding[0].uid = WORK_BASE;
    let mut input = base(0);
    input.cities = &colliding;
    assert!(matches!(
        city_unit_table(&input),
        Err(UnitPlanError::Unit(UnitError::DuplicateUid { uid: 200 }))
    ));
    let empty_cities: [RegionCityPlacement; 0] = [];
    let empty_gws: [GreatWorkPlacement; 0] = [];
    let no_cities = CityUnitInputs {
        city_index: 0,
        cities: &empty_cities,
        great_works: &empty_gws,
        graph: UnitGraphInput {
            city_components: &[],
            great_work_components: &[],
        },
        road_elevation: -846.0,
        portal_position: [0.0, 0.0, -846.0],
        portal_rotation: IDENTITY_ROTATION,
        edge_markers: &[],
        options: UnitOptions::minimal(),
    };
    assert!(matches!(
        city_unit_table(&no_cities),
        Err(UnitPlanError::NoCities)
    ));
    let mut bad_box = cities.clone();
    bad_box[0].box_half_meters = [0.0, 4096.0];
    let mut input = base(0);
    input.cities = &bad_box;
    assert!(matches!(
        city_unit_table(&input),
        Err(UnitPlanError::BadCityBox { index: 0, .. })
    ));
}

#[test]
fn isolated_city_binds_own_hub_and_emits_no_trade_links() {
    ensure_game_data();
    // Fixture B2 shape: cities [T1, T2, T3, B1, B2, B3]; T2 (index 1) is detached from the
    // component holding the other five. T2's trade rows carry no B/D/E rows, so its hub must not
    // bind an unconnected partner and Tier C2 must not emit links for it or to it.
    let cities = cities(&[
        (0.0, 0.0),
        (8192.0, 0.0),
        (16384.0, 0.0),
        (0.0, 8192.0),
        (8192.0, 8192.0),
        (16384.0, 8192.0),
    ]);
    let gws: [GreatWorkPlacement; 0] = [];
    let city_components = [0usize, 1, 0, 0, 0, 0];
    let graph = UnitGraphInput {
        city_components: &city_components,
        great_work_components: &[],
    };
    let inputs = |city_index: usize, options: UnitOptions| CityUnitInputs {
        city_index,
        cities: &cities,
        great_works: &gws,
        graph,
        road_elevation: -846.0,
        portal_position: [2048.0, 0.0, -846.0],
        portal_rotation: IDENTITY_ROTATION,
        edge_markers: &[],
        options,
    };
    // Isolated T2 (index 1): hub binds its own uid, and full() adds no trade links.
    let isolated_min = city_unit_table(&inputs(1, UnitOptions::minimal())).unwrap();
    let isolated_full = city_unit_table(&inputs(1, UnitOptions::full())).unwrap();
    assert_eq!(isolated_min.units.len(), 17);
    assert_eq!(isolated_min.units[12].id, 0x4109_A3CD);
    assert_eq!(isolated_min.units[12].site_uid(), Some(CITY_BASE + 1));
    assert_eq!(
        isolated_full.units.len(),
        17,
        "no links for an isolated city"
    );
    assert_eq!(isolated_full.units[12].site_uid(), Some(CITY_BASE + 1));
    // Connected T1 (index 0): partner is the cyclic next city of component {0, 2, 3, 4, 5} = T3
    // (index 2), never the detached T2 (index 1). Full adds links to T3? no: to B1, B2, B3 only;
    // no link target is the isolated T2.
    let connected_min = city_unit_table(&inputs(0, UnitOptions::minimal())).unwrap();
    assert_eq!(connected_min.units[12].site_uid(), Some(CITY_BASE + 2));
    let connected_full = city_unit_table(&inputs(0, UnitOptions::full())).unwrap();
    assert_eq!(connected_full.units[12].site_uid(), Some(CITY_BASE + 2));
    assert_eq!(connected_full.units.len(), 17 + 3 * 3);
    let mut link_sites = Vec::new();
    let mut link_ids = Vec::new();
    for unit in &connected_full.units[17..] {
        if (0x4109_A3C8..=0x4109_A3CF).contains(&unit.id) {
            link_sites.push(unit.site_uid().unwrap());
            link_ids.push(unit.id);
        }
    }
    assert_eq!(
        link_sites,
        vec![CITY_BASE + 3, CITY_BASE + 4, CITY_BASE + 5],
        "links go to the connected non-partner cities only"
    );
    assert_eq!(link_ids, vec![0x4109_A3CE, 0x4109_A3CF, 0x4109_A3C8]);
}

#[test]
fn site_uids_outside_i32_site_bin_range_are_rejected() {
    ensure_game_data();
    let max = i32::MAX as u32;
    let mut over_city = cities(&[(0.0, 0.0)]);
    over_city[0].uid = max + 1;
    assert!(matches!(
        region_unit_table(&RegionUnitInputs {
            cities: &over_city,
            great_works: &[],
            graph: UnitGraphInput {
                city_components: &[0],
                great_work_components: &[],
            },
            road_elevation: -846.0,
            options: UnitOptions::minimal(),
        }),
        Err(UnitPlanError::SiteUidOutOfRange {
            kind: "city",
            index: 0,
            uid,
        }) if uid == max + 1
    ));
    let normal_cities = cities(&[(0.0, 0.0)]);
    let over_work = [GreatWorkPlacement {
        site_uid: max + 1,
        x_meters: 0.0,
        y_meters: 0.0,
    }];
    assert!(matches!(
        region_unit_table(&RegionUnitInputs {
            cities: &normal_cities,
            great_works: &over_work,
            graph: UnitGraphInput {
                city_components: &[0],
                great_work_components: &[Some(0)],
            },
            road_elevation: -846.0,
            options: UnitOptions::minimal(),
        }),
        Err(UnitPlanError::SiteUidOutOfRange {
            kind: "great work",
            index: 0,
            uid,
        }) if uid == max + 1
    ));
    // The record API rejects out-of-range site uids instead of saturating them to i32::MAX.
    let mut record = donor_city_units().unwrap().units[2].clone();
    assert!(matches!(
        record.set_site_uid(max + 1),
        Err(UnitError::SiteUidOutOfRange { site_uid }) if site_uid == max + 1
    ));
    // A negative 0x29BFE583 bin (a wrapped u32) is rejected when a table is built from records.
    let mut negative = donor_city_units().unwrap().units[2].clone();
    negative.set_site_uid(1028).unwrap();
    for (key, value) in &mut negative.bins {
        if *key == SITE_UID_BIN_KEY {
            *value = -1;
        }
    }
    assert!(matches!(
        UnitTable::from_units(vec![negative]),
        Err(UnitError::SiteUidOutOfRange { site_uid }) if site_uid == u32::MAX
    ));
}
