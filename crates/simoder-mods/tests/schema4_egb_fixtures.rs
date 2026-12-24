#![forbid(unsafe_code)]

//! End-to-end EGB synthesis for Fixtures A and B: path-set hashes
//! graph contract, portal/marker transforms, and the Fixture A region/city unit tables (Tier R1/R2,
//! core city units, Tier C2 trade links). Fixture B unit tables live in `schema4_egb_fixtures_b.rs`;
//! full-state assembly and error paths live in `schema4_egb_state.rs`.

mod common;

use common::egb_assert::*;
use common::egb_fixtures::*;
use simoder_mods::schema4::{
    CITY_UNIT_MAP_HALF, IDENTITY_ROTATION, REGION_UNIT_MAP_HALF, ROAD_PORTAL_ID, SCHEMATIC_UNIT_Z,
    UnitOptions, UnitRecord, UnitTable, build_regional_egb, decode_pathset, sha256_hex,
};

const REGION_PATH_SHA_A: &str = "297db926be7e8af40054277a1b0073d5a9e80d3e6da532973488308531be43c6";
const CITY_PATH_SHA_A: [&str; 6] = [
    "b29a0130150c177d1a23ed5fe26efcc13bd4ae98ac8506741766498ea2e02135",
    "166135cd2a9b2b7348143b3aa2f062257a7917950e7e2fd88e4f3ba576159f31",
    "583348bfdcdc2b1672ba8871872a5b44ea010d7f1228177bfe75d26ab8260f32",
    "bb49c2b814f9e8b32035a8aecfce8853d8be1143800127954a6fe75a3f1e9192",
    "08d626b5a4d7a0ee43e5d74e91b16017039158bbb18c61ffb28dc46317f3e21d",
    "9e6cbb680cd980f781638610e93ae525eb6826fadb2425541de493e6802fbe0a",
];
const REGION_PATH_SHA_B: &str = "61d9c057aa44c8baefb89be7ce8a1a7aff0fd37f8b368b9128fdc576b50fccb8";
const CITY_PATH_SHA_B: [&str; 6] = [
    "f834de1f7e937365c14f812e7a58c56ae385fabb1689937c3617a7a6cfd81a19",
    "6daf15adcb85f3b46cdec536ca57e6d8bb68456d95579201af41f887c37a7c35",
    "352ed4b96529fa1d45cda42e5ad2ac05f9380dfffb9c3c6f214582ade5b2313a",
    "03b7ee85e64c981c969ec8717ebb0ca92fb6c8178ec12a87dbc871189f352aea",
    "039cae57598e75bd290f2b38c774173d4ac868efef0f9c50cac88cf823fa89a1",
    "9d9bee53037695822209826f40101313d6aede83f520b8b7b2bfe29de223dcfa",
];

#[test]
fn fixture_a_path_sets_match_prototype_and_graph_contract() {
    let output = build_regional_egb(&fixture_a(UnitOptions::minimal())).unwrap();
    assert_eq!(output.region.path_set.len(), 1132);
    assert_eq!(sha256_hex(&output.region.path_set), REGION_PATH_SHA_A);
    let region = decode_pathset(&output.region.path_set).unwrap();
    // Junction splitting: the B spine (junction at (6144, 4096)) and C spine (junction at
    // (-2048, -12288)) each become two paths; 11 segments, 18 per-path tangents, 7 paths.
    assert_graph_contract(
        &region,
        (14, 18, 11, 7),
        &[(1, 8), (2, 4), (3, 2)],
        &[4, 5, 5],
        81920.0,
        4,
    );
    assert_eq!(output.cities.len(), 6);
    for (index, &origin) in ORIGINS_A.iter().enumerate() {
        assert_city_path_translation(
            &region,
            &output.cities[index].as_ref().expect("city tail").path_set,
            1132,
            origin,
            CITY_PATH_SHA_A[index],
        );
    }
}

#[test]
fn fixture_b_path_sets_match_prototype_and_graph_contract() {
    let output = build_regional_egb(&fixture_b(UnitOptions::minimal())).unwrap();
    assert_eq!(output.region.path_set.len(), 2816);
    assert_eq!(sha256_hex(&output.region.path_set), REGION_PATH_SHA_B);
    let region = decode_pathset(&output.region.path_set).unwrap();
    // Junction splitting: three junctions per spine, the chord/ring junctions and the chord interior
    // yield 21 paths over the same 30 segments; 51 tangents = 30 segments + 21 paths.
    assert_graph_contract(
        &region,
        (29, 51, 30, 21),
        &[(1, 8), (2, 13), (3, 6), (4, 2)],
        &[29],
        150448.0,
        9,
    );
    assert_eq!(output.cities.len(), 6);
    for (index, &origin) in ORIGINS_B.iter().enumerate() {
        assert_city_path_translation(
            &region,
            &output.cities[index].as_ref().expect("city tail").path_set,
            2816,
            origin,
            CITY_PATH_SHA_B[index],
        );
    }
}

#[test]
fn fixture_portals_and_edge_markers() {
    for (label, input, origins, markers, rotations) in [
        (
            "A",
            fixture_a(UnitOptions::minimal()),
            ORIGINS_A,
            MARKER_LOCAL_A,
            PORTAL_ROTATION_A,
        ),
        (
            "B",
            fixture_b(UnitOptions::minimal()),
            ORIGINS_B,
            MARKER_LOCAL_B,
            PORTAL_ROTATION_B,
        ),
    ] {
        let output = build_regional_egb(&input).unwrap();
        let region_table = UnitTable::parse(&output.region.unit_table).unwrap();
        assert!(
            region_table.units.iter().all(|unit| unit.id != 0x22DD_0345),
            "{label}: region state has no edge-marker units"
        );
        for (city_index, &origin) in origins.iter().enumerate() {
            let tail = output.cities[city_index].as_ref().expect("city tail");
            let table = UnitTable::parse(&tail.unit_table).unwrap();
            let pathset = decode_pathset(&tail.path_set).unwrap();
            let road_portals: Vec<&UnitRecord> = table
                .units
                .iter()
                .filter(|unit| unit.id == ROAD_PORTAL_ID)
                .collect();
            assert_eq!(road_portals.len(), 1, "{label} city {city_index}");
            let portal = road_portals[0];
            assert_eq!(portal.position, [PORTAL_LOCAL[0], PORTAL_LOCAL[1], Z]);
            assert_eq!(
                portal.rotation, rotations[city_index],
                "{label} city {city_index} portal rotation"
            );
            assert_eq!(portal.connections.len(), 1);
            assert_eq!(
                portal.map_x,
                (2048.0 + CITY_UNIT_MAP_HALF) / (2.0 * CITY_UNIT_MAP_HALF)
            );
            let markers_found: Vec<&UnitRecord> = table
                .units
                .iter()
                .filter(|unit| unit.id == 0x22DD_0345)
                .collect();
            assert_eq!(
                markers_found.len(),
                1,
                "{label} city {city_index} marker count"
            );
            let expected = expected_marker(markers[city_index]);
            let marker = markers_found[0];
            assert_eq!(
                marker.position, expected.position,
                "{label} city {city_index} marker position"
            );
            assert_eq!(
                marker.rotation, expected.rotation,
                "{label} city {city_index} marker rotation"
            );
            assert_eq!(marker.flags, 14);
            assert_eq!(marker.site_uid(), None);
            assert!(marker.connections.is_empty());
            assert_eq!(marker.position[2], Z);
            assert_eq!(
                marker.position[0], 2048.0,
                "{label} city {city_index} marker on the spine"
            );
            assert_eq!(
                marker.position[1].abs(),
                4016.0,
                "{label} city {city_index} marker 80 m inside the border"
            );
            assert!(
                marker.position[1].abs() >= 0.95 * 4096.0 && marker.position[1].abs() <= 4096.0
            );
            let distance = distance_to_path_set([marker.position[0], marker.position[1]], &pathset);
            assert!(
                distance < 1e-3,
                "{label} city {city_index} marker must sit on a road (distance {distance})"
            );
            let region_marker = [
                origin[0] + marker.position[0],
                origin[1] + marker.position[1],
            ];
            assert_eq!(
                region_marker,
                [origin[0] + 2048.0, origin[1] + markers[city_index][1]]
            );
        }
    }
    // Fixture A B2/C2: the portal rotation at the T-junction is identity (literal OpenSCP walk),
    // while the marker 4,096 m away on the same spine has the outward `-Y` rotation.
    assert_eq!(PORTAL_ROTATION_A[3], IDENTITY_ROTATION);
    assert_eq!(PORTAL_ROTATION_A[5], IDENTITY_ROTATION);
    assert_eq!(expected_marker(MARKER_LOCAL_A[3]).rotation, ROT_NEGATED);
    assert_eq!(expected_marker(MARKER_LOCAL_A[5]).rotation, ROT_NEGATED);
    assert_eq!(PORTAL_ROTATION_B[3], ROT_NEGATED);
    assert_eq!(expected_marker(MARKER_LOCAL_B[3]).rotation, ROT_NEGATED);
}

#[test]
fn fixture_a_region_units_minimal_and_full() {
    let output_min = build_regional_egb(&fixture_a(UnitOptions::minimal())).unwrap();
    let table_min = UnitTable::parse(&output_min.region.unit_table).unwrap();
    // 6 plot anchors + 2 GW sites + 4 GW aux + 12 plot aux = 24 units.
    assert_eq!(table_min.units.len(), 24);
    assert_eq!(table_min.next_uid(), 0x534D_0018);
    assert_unique_uids(&table_min);
    let plot_aux_z = Z + 800.0;
    for (index, &[x, y]) in ORIGINS_A.iter().enumerate() {
        let unit = &table_min.units[index];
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
    for (work_index, &[x, y]) in WORKS_A.iter().enumerate() {
        let base = 6 + 3 * work_index;
        // The Caspiar template extraction supplies the GW site/aux records (0EAA/DA9).
        assert_eq!(table_min.units[base].id, 0x0EAA_3965);
        assert_eq!(table_min.units[base + 1].id, 0xDA9F_C2BA);
        assert_eq!(table_min.units[base + 2].id, 0xDA9F_C2BA);
        for unit in &table_min.units[base..base + 3] {
            assert_eq!(unit.position, [x, y, Z]);
            assert_eq!(unit.rotation, IDENTITY_ROTATION);
            assert_eq!(unit.site_uid(), None);
            assert_map_xy(unit, REGION_UNIT_MAP_HALF);
        }
        assert_eq!(
            table_min.units[base].uid,
            CITY_UID_BASE + 6 + work_index as u32
        );
    }
    for (city_index, &[x, y]) in ORIGINS_A.iter().enumerate() {
        let south = &table_min.units[12 + 2 * city_index];
        let north = &table_min.units[13 + 2 * city_index];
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
    let uids_min: Vec<u32> = table_min.units.iter().map(|unit| unit.uid).collect();
    assert_eq!(
        uids_min,
        vec![
            0x534D_0000,
            0x534D_0001,
            0x534D_0002,
            0x534D_0003,
            0x534D_0004,
            0x534D_0005,
            0x534D_0006,
            0x534D_0008,
            0x534D_0009,
            0x534D_0007,
            0x534D_000A,
            0x534D_000B,
            0x534D_000C,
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
        ]
    );
    let conns_min: Vec<Vec<u32>> = table_min
        .units
        .iter()
        .map(|unit| unit.connections.clone())
        .collect();
    assert_eq!(
        conns_min,
        vec![
            vec![12, 13],
            vec![14, 15],
            vec![6, 7, 8, 16, 17],
            vec![6, 7, 8, 18, 19],
            vec![9, 10, 11, 20, 21],
            vec![9, 10, 11, 22, 23],
            vec![7, 2, 8, 3],
            vec![2, 6],
            vec![3, 6],
            vec![10, 4, 11, 5],
            vec![4, 9],
            vec![5, 9],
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

    // Full tier: pair markers for the three two-city components, after the plot-aux block.
    let output_full = build_regional_egb(&fixture_a(UnitOptions::full())).unwrap();
    let table_full = UnitTable::parse(&output_full.region.unit_table).unwrap();
    assert_eq!(table_full.units.len(), 30);
    assert_eq!(table_full.next_uid(), 0x534D_001E);
    assert_unique_uids(&table_full);
    for pair in 0..6 {
        let unit = &table_full.units[24 + pair];
        template_matches(unit, 0x9822_2E3C, 0);
        assert_eq!(unit.position[2], SCHEMATIC_UNIT_Z);
        assert_eq!(unit.rotation, IDENTITY_ROTATION);
        assert_eq!(unit.site_uid(), None);
        assert_map_xy(unit, REGION_UNIT_MAP_HALF);
        assert_eq!(unit.uid, 0x534D_0018 + pair as u32);
    }
    assert_eq!(
        table_full.units[24].position,
        [-12288.0, 11468.8, SCHEMATIC_UNIT_Z]
    );
    assert_eq!(
        table_full.units[25].position,
        [-12288.0, 4915.2, SCHEMATIC_UNIT_Z]
    );
    assert_eq!(
        table_full.units[26].position,
        [4096.0, 11468.8, SCHEMATIC_UNIT_Z]
    );
    assert_eq!(
        table_full.units[27].position,
        [4096.0, 4915.2, SCHEMATIC_UNIT_Z]
    );
    assert_eq!(
        table_full.units[28].position,
        [-4096.0, -4915.2, SCHEMATIC_UNIT_Z]
    );
    assert_eq!(
        table_full.units[29].position,
        [-4096.0, -11468.8, SCHEMATIC_UNIT_Z]
    );
    let conns_full: Vec<Vec<u32>> = table_full
        .units
        .iter()
        .map(|unit| unit.connections.clone())
        .collect();
    assert_eq!(
        conns_full,
        vec![
            vec![24, 25, 12, 13],
            vec![25, 24, 14, 15],
            vec![26, 27, 6, 7, 8, 16, 17],
            vec![27, 26, 6, 7, 8, 18, 19],
            vec![28, 29, 9, 10, 11, 20, 21],
            vec![29, 28, 9, 10, 11, 22, 23],
            vec![7, 2, 8, 3],
            vec![2, 6],
            vec![3, 6],
            vec![10, 4, 11, 5],
            vec![4, 9],
            vec![5, 9],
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
            vec![0, 25],
            vec![1, 24],
            vec![2, 27],
            vec![3, 26],
            vec![4, 29],
            vec![5, 28],
        ]
    );
}

#[test]
fn fixture_a_city_units_minimal_and_full() {
    let attached_a: [&[usize]; 6] = [&[], &[], &[0], &[0], &[1], &[1]];
    let minimal = build_regional_egb(&fixture_a(UnitOptions::minimal())).unwrap();
    let expected_next_min = [
        0x534D_0014,
        0x534D_0014,
        0x534D_0015,
        0x534D_0015,
        0x534D_0015,
        0x534D_0015,
    ];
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
            &ORIGINS_A,
            &WORKS_A,
            attached_a[city_index],
            PORTAL_ROTATION_A[city_index],
            MARKER_LOCAL_A[city_index],
            PARTNERS_A[city_index],
            None,
            expected_next_min[city_index],
        );
    }
    assert_eq!(minimal.cities[0].as_ref().expect("tail").unit_count, 20);
    assert_eq!(minimal.cities[2].as_ref().expect("tail").unit_count, 21);
    let full = build_regional_egb(&fixture_a(UnitOptions::full())).unwrap();
    let expected_next_full = [
        0x534D_0020,
        0x534D_0020,
        0x534D_0021,
        0x534D_0021,
        0x534D_0021,
        0x534D_0021,
    ];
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
            &ORIGINS_A,
            &WORKS_A,
            attached_a[city_index],
            PORTAL_ROTATION_A[city_index],
            MARKER_LOCAL_A[city_index],
            PARTNERS_A[city_index],
            Some(&LINK_IDS_A[city_index]),
            expected_next_full[city_index],
        );
    }
    assert_eq!(full.cities[0].as_ref().expect("tail").unit_count, 32);
    assert_eq!(full.cities[2].as_ref().expect("tail").unit_count, 33);
}
