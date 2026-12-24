#![forbid(unsafe_code)]

//! Shared-plot region anchor/unit synthesis parity (`EGB removal).
//!
//! Builds a 5-city Confluence-shape descriptor from the pinned layout facts
//! (no EA record bytes are stored in the repository) and asserts the
//! full 157-record/158-slot layout: family/slot/uid histogram, anchors, ordered-pair markers and
//! auxiliaries, Great-Work site/supports, tail markers, singletons, the derived-cache capture seam
//! and fail-closed descriptor validation.

mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::game_data::{ensure_game_data, using_real_game_data};
use simoder_mods::schema4::{
    ANCHOR_EAFB3FE5_BIN_ID, APPROACH_MARKER_ID, CONFLUENCE_SHAPE_TEMPLATE_SLOTS,
    CONFLUENCE_SINGLETONS, ClaimRatings, IDENTITY_ROTATION, INTERCHANGE_MARKER_ID,
    JUNCTION_MARKER_ID, NORTH_PLOT_AUX_ID, PAIR_ACTIVE_FLAG_BIN_ID, PAIR_ACTIVE_MARKER_BIN_ID,
    PAIR_APPROACH_1_ID, PAIR_APPROACH_2_ID, PAIR_APPROACH_3_ID, PAIR_PARTNER_SHADOW_ID,
    ROAD_AUX_TAIL_ID, ROUTE_CONTROLLER_ID, SHARED_PLOT_ANCHOR_ID, SOUTH_PLOT_AUX_ID,
    SharedPlotCapture, SharedPlotCity, SharedPlotDescriptor, SharedPlotError, SharedPlotGreatWork,
    SharedPlotPair, SharedPlotPairAux, SharedPlotRoadMarker, SparseUnitTable, UnitRecord,
    extract_region_shape_templates, pair_marker_family, shared_plot_region_unit_table,
};

const CITY_UIDS: [u32; 5] = [1026, 1027, 1028, 1029, 1030];
const CITY_XY: [(f32, f32, f32); 5] = [
    (-1536.0, 2560.0, -870.0),
    (1024.0, 760.0, -870.0),
    (2550.0, -1856.0, -870.0),
    (0.0, -2584.0, -870.0),
    (-2560.0, -1656.0, -855.0),
];
/// Deposit ratings in binding order: coal, ore, oil, water, EAFB3FE5, route-controller z.
const CITY_BINS: [(u8, u8, u8, u8, i32, f32); 5] = [
    (2, 3, 1, 2, 1, -66.875),
    (3, 2, 0, 2, 1, -66.875),
    (0, 0, 0, 3, 0, -66.875),
    (3, 1, 3, 2, 0, -66.875),
    (2, 3, 2, 3, 0, -65.9375),
];
/// Junction-marker count per city (2,1,2,2,2 = 9 in retail 69).
const JUNCTION_COUNTS: [usize; 5] = [2, 1, 2, 2, 2];

fn marker(position: [f32; 3]) -> SharedPlotRoadMarker {
    SharedPlotRoadMarker {
        position,
        rotation: IDENTITY_ROTATION,
    }
}

fn city(index: usize) -> SharedPlotCity {
    let (x, y, z) = CITY_XY[index];
    let (coal, ore, oil, water, eafb, route_z) = CITY_BINS[index];
    let approaches = vec![
        marker([x - 40.0 + 10.0 * index as f32, y + 40.0, -846.0]),
        marker([x + 30.0, y - 20.0 - 5.0 * index as f32, -846.0]),
    ];
    let junctions = (0..JUNCTION_COUNTS[index])
        .map(|k| marker([x + 10.0 + 5.0 * k as f32, y + 20.0, -846.0]))
        .collect();
    let interchange = (index == 1).then(|| SharedPlotRoadMarker {
        position: [2097.4954, 621.4406, -854.7467],
        rotation: [
            0.012712, -0.999919, 0.0, 0.999919, 0.012712, 0.0, 0.0, 0.0, 1.0,
        ],
    });
    SharedPlotCity {
        uid: CITY_UIDS[index],
        x_meters: x,
        y_meters: y,
        anchor_z: z,
        deposit_ratings: ClaimRatings {
            coal,
            ore,
            oil,
            water,
        },
        eafb3fe5: eafb,
        route_controller_z: route_z,
        approaches,
        junctions,
        interchange,
    }
}

/// Confluence-shape descriptor built from the contract facts (5 cities, 1 Great Work, 20 ordered
/// pairs with the XOR trade-family mapping, explicit road-marker placements and control words).
fn confluence_descriptor() -> SharedPlotDescriptor {
    let cities: Vec<_> = (0..5).map(city).collect();
    let mut pairs = Vec::with_capacity(20);
    for from in 0..5 {
        for (to, &(tx, ty, _)) in CITY_XY.iter().enumerate().take(5) {
            if from == to {
                continue;
            }
            let r = from ^ to;
            let trade_family = ((r + 4) % 8) as u8;
            let aux = |dx: f32, dy: f32, z: f32, word1: u32| SharedPlotPairAux {
                position: [tx + dx, ty + dy, z],
                rotation: IDENTITY_ROTATION,
                control_word1: word1,
            };
            pairs.push(SharedPlotPair {
                from_city: from,
                to_city: to,
                trade_family,
                pair_z: 230.0,
                active_destination: to == 0 || to == 1,
                marker_1: aux(10.0, 20.0, -854.7467, 0x70),
                marker_2: aux(30.0, 20.0, -839.3704, 0x60),
                marker_3: aux(50.0, -20.0, -863.0, 0x50),
                shadow_control_word1: 0x40,
            });
        }
    }
    SharedPlotDescriptor {
        cities,
        great_works: vec![SharedPlotGreatWork {
            site_uid: 1032,
            x_meters: 2684.0,
            y_meters: 2773.0,
            z_meters: -646.96,
            rotation: [
                -0.422618, 0.906308, 0.0, -0.906308, -0.422618, 0.0, 0.0, 0.0, 1.0,
            ],
            access_position: [2091.51, 2_502.32, -643.59],
            access_rotation: [
                -0.913423, -0.407011, 0.0, 0.407011, -0.913423, 0.0, 0.0, 0.0, 1.0,
            ],
            component_cities: vec![0, 1, 2, 3, 4],
        }],
        pairs,
        road_aux_tail: [
            [-3725.9932, -2066.7197, -858.8725],
            [-3526.0, -2066.72, -858.7787],
        ],
        singletons: CONFLUENCE_SINGLETONS.to_vec(),
        capture: SharedPlotCapture::default(),
    }
}

fn close(actual: f32, expected: f32, what: &str) {
    assert!(
        (actual - expected).abs() <= 1e-3,
        "{what}: {actual} != {expected}"
    );
}

fn close3(actual: [f32; 3], expected: [f32; 3], what: &str) {
    for axis in 0..3 {
        close(actual[axis], expected[axis], what);
    }
}

fn close9(actual: [f32; 9], expected: [f32; 9], what: &str) {
    for index in 0..9 {
        assert!(
            (actual[index] - expected[index]).abs() <= 1e-4,
            "{what}[{index}]: {} != {}",
            actual[index],
            expected[index]
        );
    }
}

fn assert_identity(record: &UnitRecord, what: &str) {
    close9(record.rotation, IDENTITY_ROTATION, what);
}

fn slot_record(table: &SparseUnitTable, slot: u32) -> &UnitRecord {
    let index = table
        .slot_index(slot)
        .unwrap_or_else(|| panic!("slot {slot} is absent"));
    &table.table.units[index]
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes(bytes[offset..offset + 4].try_into().expect("four bytes"))
}

#[test]
fn confluence_shape_shared_plot_units_match_contract() {
    ensure_game_data();
    let real = using_real_game_data();
    let descriptor = confluence_descriptor();
    let table = shared_plot_region_unit_table(&descriptor).expect("shared-plot table");
    let encoded = table.encode();
    // Header: [count=157, max_slots=158, version=13].
    assert_eq!(read_u32(&encoded, 0), 157, "record count");
    assert_eq!(read_u32(&encoded, 4), 158, "max_slots");
    assert_eq!(read_u32(&encoded, 8), 13, "unit-table version");
    let (parsed, consumed) = SparseUnitTable::parse_prefix(&encoded).expect("round-trip parse");
    assert_eq!(consumed, encoded.len(), "sparse encode consumes exactly");
    assert_eq!(parsed, table, "sparse encode round-trips");
    assert_eq!(parsed.table.units.len(), 157);
    assert_eq!(parsed.max_slots, 158);
    assert_eq!(parsed.table.next_uid(), 1183, "next_uid");
    // Slots 0..=157 with only slot 153 absent.
    let occupied: BTreeSet<u32> = parsed.slots.iter().copied().collect();
    let expected_slots: BTreeSet<u32> = (0..=157).filter(|&slot| slot != 153).collect();
    assert_eq!(occupied, expected_slots, "slot histogram");
    assert!(parsed.slot_index(153).is_none());
    // Family histogram.
    let mut histogram: BTreeMap<u32, usize> = BTreeMap::new();
    for unit in &parsed.table.units {
        *histogram.entry(unit.id).or_default() += 1;
    }
    let mut expected_histogram: BTreeMap<u32, usize> = BTreeMap::new();
    for (family, count) in [
        (0xE970_8DA6, 1),
        (0x484E_6E46, 1),
        (SHARED_PLOT_ANCHOR_ID, 5),
        (ROUTE_CONTROLLER_ID, 5),
        (SOUTH_PLOT_AUX_ID, 5),
        (NORTH_PLOT_AUX_ID, 5),
        (APPROACH_MARKER_ID, 10),
        (JUNCTION_MARKER_ID, 9),
        (INTERCHANGE_MARKER_ID, 1),
        (PAIR_APPROACH_1_ID, 20),
        (PAIR_APPROACH_2_ID, 20),
        (PAIR_APPROACH_3_ID, 20),
        (PAIR_PARTNER_SHADOW_ID, 20),
        (0x0EAA_3965, 1),
        (0xDA9F_C2BA, 5),
        (ROAD_AUX_TAIL_ID, 2),
    ] {
        expected_histogram.insert(family, count);
    }
    for &(family, count) in &[
        (0x9822_2E38, 2),
        (0x9822_2E39, 2),
        (0x9822_2E3A, 2),
        (0x9822_2E3B, 2),
        (0x9822_2E3C, 4),
        (0x9822_2E3E, 4),
        (0x9822_2E3F, 4),
    ] {
        expected_histogram.insert(family, count);
    }
    for family in CONFLUENCE_SINGLETONS {
        expected_histogram.insert(family, 1);
    }
    assert_eq!(histogram, expected_histogram, "family histogram");
    assert_eq!(histogram.values().sum::<usize>(), 157);
    // Uid histogram: anchors keep city uids; slot 7 = 1173; 8..=148 = 1024+slot; 149..=157 =
    // 1025+slot.
    for &slot in &parsed.slots {
        let expected_uid = match slot {
            7 => 1173,
            8..=148 => 1024 + slot,
            149..=157 => 1025 + slot,
            _ => 1024 + slot,
        };
        assert_eq!(
            slot_record(&parsed, slot).uid,
            expected_uid,
            "uid at slot {slot}"
        );
    }
    let uids: BTreeSet<u32> = parsed.table.units.iter().map(|unit| unit.uid).collect();
    assert_eq!(uids.len(), 157, "uids are unique");
    // Every connection is an occupied slot, never self, never duplicated.
    for (unit, &slot) in parsed.table.units.iter().zip(&parsed.slots) {
        assert!(
            unit.connections.len() <= 29,
            "slot {slot} has too many connections"
        );
        let mut seen = BTreeSet::new();
        for &connection in &unit.connections {
            assert!(connection != slot, "slot {slot} connects to itself");
            assert!(
                occupied.contains(&connection),
                "slot {slot} -> {connection}"
            );
            assert!(
                seen.insert(connection),
                "slot {slot} duplicates {connection}"
            );
        }
    }
    // Controllers and telemetry.
    let controller = slot_record(&parsed, 0);
    assert_eq!(controller.id, 0xE970_8DA6);
    assert_eq!(controller.flags, 12);
    assert_eq!(controller.control16, [0, 0, 0xFFFF_FFFF, 0]);
    assert!(controller.bins.is_empty() && controller.connections.is_empty());
    assert_eq!(controller.position, [0.0, 0.0, 0.0]);
    assert_identity(controller, "controller");
    let telemetry = slot_record(&parsed, 1);
    assert_eq!(telemetry.id, 0x484E_6E46);
    assert_eq!(telemetry.flags, 12);
    assert_eq!(telemetry.control16, [0, 0, 0xFFFF_FFFF, 0]);
    assert_eq!(telemetry.bins, vec![(0x65C3_43AB, 1)]);
    // Anchors: slots 2..=6, uid=city uid, absolute position, 22 bins, 29 connections.
    let anchor_slots: Vec<u32> = (2..=6).collect();
    for (index, &slot) in anchor_slots.iter().enumerate() {
        let anchor = slot_record(&parsed, slot);
        let (x, y, z) = CITY_XY[index];
        let (coal, ore, oil, water, eafb, _) = CITY_BINS[index];
        assert_eq!(anchor.id, SHARED_PLOT_ANCHOR_ID);
        assert_eq!(anchor.uid, CITY_UIDS[index], "anchor uid = city uid");
        close3(anchor.position, [x, y, z], "anchor position");
        close(anchor.map_x, (x + 1024.0) / 2048.0, "anchor map_x");
        close(anchor.map_y, (y + 1024.0) / 2048.0, "anchor map_y");
        assert_eq!(anchor.flags, 14);
        assert_identity(anchor, "anchor");
        assert_eq!(anchor.control16, [0, 0, 0xFFFF_FFFF, 0]);
        assert_eq!(anchor.bins.len(), 22, "anchor bin count");
        let bin = |key: u32| {
            anchor
                .bins
                .iter()
                .find(|(candidate, _)| *candidate == key)
                .map(|&(_, value)| value)
                .unwrap_or_else(|| panic!("anchor {index} missing bin 0x{key:08X}"))
        };
        assert_eq!(bin(0x5A06_8F86), i32::from(coal), "coal");
        assert_eq!(bin(0x4FAD_14C9), i32::from(ore), "ore");
        assert_eq!(bin(0x6AAD_3F41), i32::from(oil), "oil");
        assert_eq!(bin(0x6AA4_AD48), i32::from(water), "water");
        assert_eq!(bin(ANCHOR_EAFB3FE5_BIN_ID), eafb, "EAFB3FE5");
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
        ] {
            assert_eq!(bin(key), value, "fixed anchor bin 0x{key:08X}");
        }
        assert_eq!(
            anchor.connections.len(),
            29,
            "anchor {index} connection count"
        );
    }
    // Local units: 7C69400A, junctions, plot aux, approaches, interchange.
    for (index, &anchor_slot) in anchor_slots.iter().enumerate() {
        let (x, y, z) = CITY_XY[index];
        let (_, _, _, _, _, route_z) = CITY_BINS[index];
        let route = parsed
            .table
            .units
            .iter()
            .zip(&parsed.slots)
            .find(|(unit, _)| unit.id == ROUTE_CONTROLLER_ID && unit.connections == [anchor_slot])
            .map(|(unit, _)| unit)
            .unwrap_or_else(|| panic!("city {index} route controller"));
        close3(
            route.position,
            [x / 16.0, y / 16.0, route_z],
            "route controller",
        );
        assert_eq!(route.flags, 14);
        assert_identity(route, "route controller");
        assert_eq!(route.control16, [0, 0, 0xFFFF_FFFF, 3]);
        if real {
            assert_eq!(
                route.bins.len(),
                107,
                "EP1 7C69400A base keys (155-key capture gap)"
            );
        }
        let south = parsed
            .table
            .units
            .iter()
            .find(|unit| unit.id == SOUTH_PLOT_AUX_ID && unit.connections == [anchor_slot])
            .expect("south plot aux");
        close3(south.position, [x, y - 4000.0, z + 800.0], "south plot aux");
        let north = parsed
            .table
            .units
            .iter()
            .find(|unit| unit.id == NORTH_PLOT_AUX_ID && unit.connections == [anchor_slot])
            .expect("north plot aux");
        close3(north.position, [x, y + 4000.0, z + 800.0], "north plot aux");
        let junctions: Vec<&UnitRecord> = parsed
            .table
            .units
            .iter()
            .filter(|unit| unit.id == JUNCTION_MARKER_ID && unit.connections == [anchor_slot])
            .collect();
        assert_eq!(junctions.len(), JUNCTION_COUNTS[index], "junction count");
        let approaches: Vec<&UnitRecord> = parsed
            .table
            .units
            .iter()
            .filter(|unit| unit.id == APPROACH_MARKER_ID && unit.connections == [anchor_slot])
            .collect();
        assert_eq!(approaches.len(), 2, "approach count");
        for (marker, record) in [
            &descriptor.cities[index].approaches[0],
            &descriptor.cities[index].approaches[1],
        ]
        .into_iter()
        .zip(&approaches)
        {
            close3(record.position, marker.position, "approach position");
            close9(record.rotation, marker.rotation, "approach rotation");
        }
        for (marker, record) in descriptor.cities[index].junctions.iter().zip(&junctions) {
            close3(record.position, marker.position, "junction position");
            close9(record.rotation, marker.rotation, "junction rotation");
        }
    }
    // Interchange: only city 1027 (anchor slot 3), connected to its anchor.
    let interchange = slot_record(&parsed, 16);
    assert_eq!(interchange.id, INTERCHANGE_MARKER_ID);
    assert_eq!(interchange.connections, [3]);
    close3(
        interchange.position,
        [2097.4954, 621.4406, -854.7467],
        "interchange",
    );
    assert_eq!(interchange.control16, [0, 0, 0xFFFF_FFFF, 3]);
    // Pair blocks and anchor connection ordering.
    let pair_markers: Vec<(u32, &UnitRecord)> = parsed
        .table
        .units
        .iter()
        .zip(&parsed.slots)
        .filter(|(unit, _)| {
            (0x9822_2E38..=0x9822_2E3F).contains(&unit.id) && unit.id != 0x9822_2E3D
        })
        .map(|(unit, &slot)| (slot, unit))
        .collect();
    assert_eq!(pair_markers.len(), 20, "20 ordered-pair markers");
    let mut pair_by_source_dest: BTreeMap<(usize, usize), (u32, &UnitRecord)> = BTreeMap::new();
    for &(slot, pair) in &pair_markers {
        assert_eq!(pair.flags, 14);
        assert_eq!(pair.control16, [0, 0, 0xFFFF_FFFF, 3]);
        assert_eq!(pair.connections.len(), 6, "pair {slot} connection count");
        let from = pair.connections[0]
            .checked_sub(2)
            .and_then(|index| usize::try_from(index).ok())
            .filter(|&index| index < 5 && anchor_slots[index] == pair.connections[0])
            .unwrap_or_else(|| panic!("pair {slot} first connection is not an anchor"));
        let own_aux = &pair.connections[2..6];
        let shadow = slot_record(&parsed, own_aux[3]);
        assert_eq!(shadow.id, PAIR_PARTNER_SHADOW_ID);
        assert_eq!(shadow.flags, 12);
        assert_identity(shadow, "partner shadow");
        assert_eq!(shadow.control16, [0, 0x40, 0xFFFF_FFFF, 3]);
        assert_eq!(shadow.connections, [pair.connections[0], slot]);
        let to = (0..5)
            .find(|&index| {
                let (x, y, z) = CITY_XY[index];
                (shadow.position[0] - x).abs() <= 1e-3
                    && (shadow.position[1] - y).abs() <= 1e-3
                    && (shadow.position[2] - (z + 700.0)).abs() <= 1e-3
            })
            .unwrap_or_else(|| {
                panic!("pair {slot} shadow does not match a destination anchor z+700")
            });
        assert_ne!(from, to);
        let (sx, sy, _) = CITY_XY[from];
        let (tx, ty, _) = CITY_XY[to];
        let dx = tx - sx;
        let dy = ty - sy;
        let length = (dx * dx + dy * dy).sqrt();
        let ux = dx / length;
        let uy = dy / length;
        close3(
            pair.position,
            [sx + 0.1 * dx, sy + 0.1 * dy, 230.0],
            "pair 10% position",
        );
        let rotation = [-uy, ux, 0.0, 0.0, 0.0, 1.0, ux, uy, 0.0];
        close9(pair.rotation, rotation, "pair rotation");
        let determinant = pair.rotation[0] * pair.rotation[4] * pair.rotation[8]
            + pair.rotation[1] * pair.rotation[5] * pair.rotation[6]
            + pair.rotation[2] * pair.rotation[3] * pair.rotation[7]
            - pair.rotation[2] * pair.rotation[4] * pair.rotation[6]
            - pair.rotation[1] * pair.rotation[3] * pair.rotation[8]
            - pair.rotation[0] * pair.rotation[5] * pair.rotation[7];
        close(determinant, 1.0, "pair rotation det");
        let expected_family = 0x9822_2E38 + ((u32::from(((from ^ to) + 4) as u8 % 8)) ^ 1);
        assert_eq!(
            pair.id, expected_family,
            "pair family from XOR trade mapping"
        );
        assert_eq!(
            pair_marker_family((((from ^ to) + 4) % 8) as u8),
            Some(expected_family)
        );
        // Auxiliary families/order/control words and connections.
        let expected_aux = [
            (PAIR_APPROACH_1_ID, 0x70),
            (PAIR_APPROACH_2_ID, 0x60),
            (PAIR_APPROACH_3_ID, 0x50),
        ];
        for (aux_slot, (expected_id, expected_w1)) in own_aux.iter().zip(expected_aux) {
            let aux = slot_record(&parsed, *aux_slot);
            assert_eq!(aux.id, expected_id);
            assert_eq!(aux.flags, 14);
            assert_eq!(aux.control16, [0, expected_w1, 0xFFFF_FFFF, 3]);
            assert_eq!(aux.connections, [pair.connections[0], slot]);
        }
        // Active-destination dynamic bins (when the template carries the keys, as EP1 does).
        let active = to == 0 || to == 1;
        for (key, active_value) in [
            (PAIR_ACTIVE_MARKER_BIN_ID, 1_000_000),
            (PAIR_ACTIVE_FLAG_BIN_ID, 1),
        ] {
            if let Some((_, value)) = pair.bins.iter().find(|(candidate, _)| *candidate == key) {
                assert_eq!(
                    *value,
                    if active { active_value } else { 0 },
                    "pair dynamic bin"
                );
            }
        }
        assert!(
            pair_by_source_dest
                .insert((from, to), (slot, pair))
                .is_none()
        );
    }
    assert_eq!(pair_by_source_dest.len(), 20);
    for from in 0..5 {
        for to in 0..5 {
            if from == to {
                continue;
            }
            let (slot, pair) = pair_by_source_dest[&(from, to)];
            let (partner_slot, _) = pair_by_source_dest[&(to, from)];
            assert_eq!(pair.connections[1], partner_slot, "pair partner connection");
            assert_eq!(pair.connections[0], anchor_slots[from]);
            assert_eq!(pair.connections[2], slot + 2);
            assert_eq!(pair.connections[3], slot + 4);
            assert_eq!(pair.connections[4], slot + 6);
            assert_eq!(pair.connections[5], slot + 8);
        }
    }
    // Anchor connections: local prefix (slot order), pair groups per destination, DA9, GW.
    for (index, &anchor_slot) in anchor_slots.iter().enumerate() {
        let anchor = slot_record(&parsed, anchor_slot);
        let local_families = [
            INTERCHANGE_MARKER_ID,
            ROUTE_CONTROLLER_ID,
            JUNCTION_MARKER_ID,
            SOUTH_PLOT_AUX_ID,
            NORTH_PLOT_AUX_ID,
            APPROACH_MARKER_ID,
        ];
        let local: Vec<u32> = parsed
            .slots
            .iter()
            .zip(&parsed.table.units)
            .filter(|(_, unit)| {
                local_families.contains(&unit.id) && unit.connections == [anchor_slot]
            })
            .map(|(&slot, _)| slot)
            .collect();
        let mut expected: Vec<u32> = local;
        for to in 0..5 {
            if to == index {
                continue;
            }
            let (slot, pair) = pair_by_source_dest[&(index, to)];
            expected.push(slot);
            expected.extend_from_slice(&pair.connections[2..6]);
        }
        expected.push(144 + index as u32);
        expected.push(8);
        assert_eq!(anchor.connections, expected, "anchor {index} connections");
    }
    // Great-Works site and DA9 supports.
    let work = &descriptor.great_works[0];
    let site = slot_record(&parsed, 8);
    assert_eq!(site.id, 0x0EAA_3965);
    assert_eq!(site.uid, work.site_uid);
    close3(
        site.position,
        [work.x_meters, work.y_meters, work.z_meters],
        "GW site position",
    );
    close9(site.rotation, work.rotation, "GW site rotation");
    assert_eq!(site.flags, 14);
    assert_eq!(site.control16, [0, 0, 0xFFFF_FFFF, 1]);
    if real {
        assert_eq!(site.bins.len(), 54, "EP1 Great-Works site bin table");
    }
    assert_eq!(
        site.connections,
        vec![144_u32, 2, 145, 3, 146, 4, 147, 5, 148, 6],
        "GW connections interleave DA9 and anchors"
    );
    for index in 0..5 {
        let slot = 144 + index as u32;
        let support = slot_record(&parsed, slot);
        assert_eq!(support.id, 0xDA9F_C2BA);
        assert_eq!(support.uid, 1024 + slot);
        close3(support.position, work.access_position, "DA9 position");
        close9(support.rotation, work.access_rotation, "DA9 rotation");
        assert_eq!(support.flags, 14);
        assert_eq!(support.control16, [0, 0, 0xFFFF_FFFF, 3]);
        if real {
            assert_eq!(
                support.bins.len(),
                120,
                "EP1 DA9 base keys (121-key capture gap)"
            );
        }
        assert_eq!(
            support.connections,
            [2 + index as u32, 8],
            "DA9 = [anchor, GW]"
        );
    }
    // 53EC1697 tail markers and singletons.
    for (position, slot) in descriptor.road_aux_tail.iter().zip([7_u32, 149_u32]) {
        let tail = slot_record(&parsed, slot);
        assert_eq!(tail.id, ROAD_AUX_TAIL_ID);
        close3(tail.position, *position, "53EC position");
        assert_eq!(tail.flags, 12);
        assert_identity(tail, "53EC");
        assert_eq!(tail.control16, [0, 0, 0xFFFF_FFFF, 4]);
        assert_eq!(tail.bins, vec![(0xBE83_17B6, 1), (0xA9EC_EDE4, 0)]);
        assert!(tail.connections.is_empty());
    }
    let singleton_slots = [150_u32, 151, 152, 154, 155, 156, 157];
    for (family, slot) in CONFLUENCE_SINGLETONS.into_iter().zip(singleton_slots) {
        let singleton = slot_record(&parsed, slot);
        assert_eq!(singleton.id, family);
        assert_eq!(singleton.uid, 1025 + slot);
        assert_eq!(singleton.position, [0.0, 0.0, 0.0]);
        assert_eq!(singleton.flags, 12);
        assert_identity(singleton, "singleton");
        let expected_w3 = if family == 0x1594_EC44 { 6 } else { 0xF };
        assert_eq!(singleton.control16, [0, 0, 0xFFFF_FFFF, expected_w3]);
        assert!(singleton.bins.is_empty() && singleton.connections.is_empty());
    }
}

#[test]
fn capture_seam_replaces_ep1_bases_and_dynamic_bins_apply() {
    ensure_game_data();
    let mut descriptor = confluence_descriptor();
    descriptor.capture = SharedPlotCapture {
        route_controller_bins: Some(vec![(0x1111_0001, 7), (0x1111_0002, 0)]),
        pair_marker_bins: Some(vec![
            (0x2222_0001, 0),
            (PAIR_ACTIVE_MARKER_BIN_ID, 0),
            (PAIR_ACTIVE_FLAG_BIN_ID, 0),
        ]),
        great_work_aux_bins: Some(vec![(0x3333_0001, 0), (0x3333_0002, 5)]),
    };
    let table = shared_plot_region_unit_table(&descriptor).expect("captured table");
    let route = table
        .table
        .units
        .iter()
        .find(|unit| unit.id == ROUTE_CONTROLLER_ID)
        .expect("route controller");
    assert_eq!(route.bins, vec![(0x1111_0001, 7), (0x1111_0002, 0)]);
    let supports: Vec<_> = table
        .table
        .units
        .iter()
        .filter(|unit| unit.id == 0xDA9F_C2BA)
        .collect();
    assert_eq!(supports.len(), 5);
    for support in supports {
        assert_eq!(support.bins, vec![(0x3333_0001, 0), (0x3333_0002, 5)]);
    }
    let pairs: Vec<_> = table
        .table
        .units
        .iter()
        .filter(|unit| (0x9822_2E38..=0x9822_2E3F).contains(&unit.id))
        .collect();
    assert_eq!(pairs.len(), 20);
    for pair in pairs {
        assert_eq!(
            pair.bins.len(),
            3,
            "captured 641-key table seam is replaced verbatim"
        );
        assert_eq!(pair.bins[0], (0x2222_0001, 0));
        let active = pair.bins[1].1 == 1_000_000;
        let inactive = pair.bins[1].1 == 0;
        assert!(
            active || inactive,
            "dynamic marker bin is either active or zero"
        );
        assert_eq!(pair.bins[2].1, if active { 1 } else { 0 });
    }
}

#[test]
fn shared_plot_rejects_incomplete_descriptors() {
    ensure_game_data();
    let mut missing = confluence_descriptor();
    missing
        .pairs
        .retain(|pair| !(pair.from_city == 0 && pair.to_city == 1));
    assert!(matches!(
        shared_plot_region_unit_table(&missing).unwrap_err(),
        SharedPlotError::MissingPair { from: 0, to: 1 }
    ));
    let mut duplicate = confluence_descriptor();
    let clone = duplicate.pairs[0].clone();
    duplicate.pairs.push(clone);
    assert!(matches!(
        shared_plot_region_unit_table(&duplicate).unwrap_err(),
        SharedPlotError::DuplicatePair { .. }
    ));
    let mut no_work = confluence_descriptor();
    no_work.great_works.clear();
    assert!(matches!(
        shared_plot_region_unit_table(&no_work).unwrap_err(),
        SharedPlotError::UnsupportedGreatWorkCount { count: 0 }
    ));
    let mut bad_family = confluence_descriptor();
    bad_family.pairs[0].trade_family = 9;
    assert!(matches!(
        shared_plot_region_unit_table(&bad_family).unwrap_err(),
        SharedPlotError::UnsupportedPairFamily { .. }
    ));
    let mut coincident = confluence_descriptor();
    coincident.cities[1].x_meters = coincident.cities[0].x_meters;
    coincident.cities[1].y_meters = coincident.cities[0].y_meters;
    assert!(matches!(
        shared_plot_region_unit_table(&coincident).unwrap_err(),
        SharedPlotError::CoincidentPair { .. }
    ));
    let mut empty = confluence_descriptor();
    empty.cities.clear();
    assert!(matches!(
        shared_plot_region_unit_table(&empty).unwrap_err(),
        SharedPlotError::NoCities
    ));
}

#[test]
fn region_shape_templates_load_all_three_states() {
    ensure_game_data();
    let configured = simoder_mods::schema4::configured_game_data_dir().expect("configured dir");
    let states = extract_region_shape_templates(Some(&configured)).expect("shape templates");
    assert_eq!(
        (
            states.confluence.table.units.len(),
            states.confluence.max_slots
        ),
        (150, 150),
        "Confluence-shape template"
    );
    assert_eq!(
        (states.gallia.table.units.len(), states.gallia.max_slots),
        (421, 435),
        "Gallia-shape template"
    );
    assert_eq!(
        (
            states.singletons.table.units.len(),
            states.singletons.max_slots
        ),
        (288, 288),
        "singleton telemetry state"
    );
    for &(family, slot) in &CONFLUENCE_SHAPE_TEMPLATE_SLOTS {
        let index = states
            .confluence
            .slot_index(slot as u32)
            .unwrap_or_else(|| panic!("template slot {slot} present"));
        assert_eq!(
            states.confluence.table.units[index].id, family,
            "template slot {slot} family"
        );
    }
    let cached = simoder_mods::schema4::region_shape_templates().expect("cached shape templates");
    assert_eq!(*cached, states);
}
