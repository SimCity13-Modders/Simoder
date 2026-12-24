#![forbid(unsafe_code)]

//! Fixture B region and city unit tables: one six-city component
//! three attached Great Works, cluster markers, cyclic trade partners and Tier C2 links.

mod common;

use common::egb_assert::*;
use common::egb_fixtures::*;
use simoder_mods::schema4::{
    IDENTITY_ROTATION, REGION_UNIT_MAP_HALF, SCHEMATIC_UNIT_Z, UnitOptions, UnitTable,
    build_regional_egb,
};

#[test]
fn fixture_b_region_and_city_units_minimal_and_full() {
    let minimal = build_regional_egb(&fixture_b(UnitOptions::minimal())).unwrap();
    let table = UnitTable::parse(&minimal.region.unit_table).unwrap();
    // 6 plot anchors + 3 GW sites + 6 GW aux + 12 plot aux = 27 units.
    assert_eq!(table.units.len(), 27);
    assert_eq!(table.next_uid(), 0x534D_001B);
    assert_unique_uids(&table);
    let plot_aux_z = Z + 800.0;
    for (index, &[x, y]) in ORIGINS_B.iter().enumerate() {
        let unit = &table.units[index];
        assert_eq!(unit.id, 0x8C9C_3F0F, "plot anchor family");
        assert_eq!(unit.position, [x, y, Z]);
        assert_eq!(unit.rotation, IDENTITY_ROTATION);
        assert_eq!(unit.uid, CITY_UID_BASE + index as u32);
        assert_eq!(unit.site_uid(), None);
        assert_eq!(unit.flags, 14);
        assert_eq!(unit.control16, [0, 0, 0xFFFF_FFFF, 0]);
        assert_eq!(unit.bins.len(), 22, "retail anchor 22-bin table");
        assert_map_xy(unit, REGION_UNIT_MAP_HALF);
    }
    for (work_index, &[x, y]) in WORKS_B.iter().enumerate() {
        let base = 6 + 3 * work_index;
        assert_eq!(table.units[base].id, 0x0EAA_3965);
        assert_eq!(table.units[base + 1].id, 0xDA9F_C2BA);
        assert_eq!(table.units[base + 2].id, 0xDA9F_C2BA);
        for unit in &table.units[base..base + 3] {
            assert_eq!(unit.position, [x, y, Z]);
            assert_eq!(unit.rotation, IDENTITY_ROTATION);
            assert_eq!(unit.site_uid(), None);
            assert_map_xy(unit, REGION_UNIT_MAP_HALF);
        }
        assert_eq!(table.units[base].uid, CITY_UID_BASE + 6 + work_index as u32);
    }
    for (city_index, &[x, y]) in ORIGINS_B.iter().enumerate() {
        let south = &table.units[15 + 2 * city_index];
        let north = &table.units[16 + 2 * city_index];
        assert_eq!(south.id, 0x752D_7FDD, "south plot aux family");
        assert_eq!(north.id, 0x133D_5E11, "north plot aux family");
        assert_eq!(south.position, [x, y - 4000.0, plot_aux_z]);
        assert_eq!(north.position, [x, y + 4000.0, plot_aux_z]);
        for unit in [south, north] {
            assert_eq!(unit.rotation, IDENTITY_ROTATION);
            assert_eq!(unit.flags, 14);
            assert_eq!(unit.control16, [0, 0, 0xFFFF_FFFF, 3]);
            assert!(unit.bins.is_empty());
            assert_eq!(unit.connections, vec![city_index as u32]);
            assert_eq!(unit.site_uid(), None);
            assert_map_xy(unit, REGION_UNIT_MAP_HALF);
        }
    }
    let uids: Vec<u32> = table.units.iter().map(|unit| unit.uid).collect();
    assert_eq!(
        uids,
        vec![
            0x534D_0000,
            0x534D_0001,
            0x534D_0002,
            0x534D_0003,
            0x534D_0004,
            0x534D_0005,
            0x534D_0006,
            0x534D_0009,
            0x534D_000A,
            0x534D_0007,
            0x534D_000B,
            0x534D_000C,
            0x534D_0008,
            0x534D_000D,
            0x534D_000E,
            0x534D_000F,
            0x534D_0010,
            0x534D_0011,
            0x534D_0012,
            0x534D_0013,
            0x534D_0014,
            0x534D_0015,
            0x534D_0016,
            0x534D_0017,
            0x534D_0018,
            0x534D_0019,
            0x534D_001A,
        ]
    );
    let conns: Vec<Vec<u32>> = table
        .units
        .iter()
        .map(|unit| unit.connections.clone())
        .collect();
    assert_eq!(
        conns,
        vec![
            vec![6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16],
            vec![6, 7, 8, 9, 10, 11, 12, 13, 14, 17, 18],
            vec![6, 7, 8, 9, 10, 11, 12, 13, 14, 19, 20],
            vec![6, 7, 8, 9, 10, 11, 12, 13, 14, 21, 22],
            vec![6, 7, 8, 9, 10, 11, 12, 13, 14, 23, 24],
            vec![6, 7, 8, 9, 10, 11, 12, 13, 14, 25, 26],
            vec![7, 8, 0, 1, 2, 3, 4, 5],
            vec![0, 6],
            vec![1, 6],
            vec![10, 11, 0, 1, 2, 3, 4, 5],
            vec![0, 9],
            vec![1, 9],
            vec![13, 14, 0, 1, 2, 3, 4, 5],
            vec![0, 12],
            vec![1, 12],
            vec![0],
            vec![0],
            vec![1],
            vec![1],
            vec![2],
            vec![2],
            vec![3],
            vec![3],
            vec![4],
            vec![4],
            vec![5],
            vec![5],
        ]
    );
    // One six-city component emits no pair markers: full region table equals minimal.
    let full = build_regional_egb(&fixture_b(UnitOptions::full())).unwrap();
    assert_eq!(full.region.unit_table, minimal.region.unit_table);
    assert_eq!(full.region.next_uid, 0x534D_001B);
    let attached_b: [&[usize]; 6] = [&[0, 1, 2]; 6];
    for city_index in 0..6 {
        let table = UnitTable::parse(
            &minimal.cities[city_index]
                .as_ref()
                .expect("city tail")
                .unit_table,
        )
        .unwrap();
        assert_city_core(
            &table,
            city_index,
            &ORIGINS_B,
            &WORKS_B,
            attached_b[city_index],
            PORTAL_ROTATION_B[city_index],
            MARKER_LOCAL_B[city_index],
            PARTNERS_B[city_index],
            None,
            0x534D_0018,
        );
    }
    assert!(
        minimal
            .cities
            .iter()
            .all(|city| city.as_ref().expect("tail").unit_count == 24)
    );
    for city_index in 0..6 {
        let table = UnitTable::parse(
            &full.cities[city_index]
                .as_ref()
                .expect("city tail")
                .unit_table,
        )
        .unwrap();
        assert_city_core(
            &table,
            city_index,
            &ORIGINS_B,
            &WORKS_B,
            attached_b[city_index],
            PORTAL_ROTATION_B[city_index],
            MARKER_LOCAL_B[city_index],
            PARTNERS_B[city_index],
            Some(&LINK_IDS_B[city_index]),
            0x534D_0024,
        );
    }
    assert!(
        full.cities
            .iter()
            .all(|city| city.as_ref().expect("tail").unit_count == 36)
    );
    // Explicit T1 (top-left) link targets/positions: T3, B1, B2, B3 at 10% offsets.
    let t1 = UnitTable::parse(&full.cities[0].as_ref().expect("tail").unit_table).unwrap();
    assert_eq!(t1.units[18].id, 0x4109_A3CD);
    assert_eq!(
        t1.units[18].site_uid(),
        Some(CITY_UID_BASE + 1),
        "T1 partner is T2"
    );
    let expected_t1 = [
        (
            0x4109_A3CE,
            [1638.4, 0.0, SCHEMATIC_UNIT_Z],
            CITY_UID_BASE + 2,
        ),
        (
            0x4109_A3CF,
            [0.0, -1638.4, SCHEMATIC_UNIT_Z],
            CITY_UID_BASE + 3,
        ),
        (
            0x4109_A3C8,
            [819.2, -1638.4, SCHEMATIC_UNIT_Z],
            CITY_UID_BASE + 4,
        ),
        (
            0x4109_A3C9,
            [1638.4, -1638.4, SCHEMATIC_UNIT_Z],
            CITY_UID_BASE + 5,
        ),
    ];
    for (offset, &(id, position, site)) in expected_t1.iter().enumerate() {
        let link = &t1.units[23 + 3 * offset];
        assert_eq!(link.id, id);
        assert_eq!(link.position, position);
        assert_eq!(link.site_uid(), Some(site));
        assert_eq!(
            link.connections,
            vec![(24 + 3 * offset) as u32, (25 + 3 * offset) as u32]
        );
    }
    assert_eq!(t1.units[33].connections, vec![32]);
    // Explicit B3 (bottom-right): partner wraps to T1; targets T2, T3, B1, B2.
    let b3 = UnitTable::parse(&full.cities[5].as_ref().expect("tail").unit_table).unwrap();
    assert_eq!(
        b3.units[18].site_uid(),
        Some(CITY_UID_BASE),
        "B3 partner wraps to T1"
    );
    let expected_b3 = [
        (
            0x4109_A3CE,
            [-819.2, 1638.4, SCHEMATIC_UNIT_Z],
            CITY_UID_BASE + 1,
        ),
        (
            0x4109_A3CF,
            [0.0, 1638.4, SCHEMATIC_UNIT_Z],
            CITY_UID_BASE + 2,
        ),
        (
            0x4109_A3C8,
            [-1638.4, 0.0, SCHEMATIC_UNIT_Z],
            CITY_UID_BASE + 3,
        ),
        (
            0x4109_A3C9,
            [-819.2, 0.0, SCHEMATIC_UNIT_Z],
            CITY_UID_BASE + 4,
        ),
    ];
    for (offset, &(id, position, site)) in expected_b3.iter().enumerate() {
        let link = &b3.units[23 + 3 * offset];
        assert_eq!(link.id, id);
        assert_eq!(link.position, position);
        assert_eq!(link.site_uid(), Some(site));
    }
}
