#![forbid(unsafe_code)]

//! EGB synthesis primitives: EcoPathSet v6 codec parity with the
//! shipped 8 km corridor, donor unit-table round-trip, runtime unit-template extraction, and
//! road-network portal-rotation / edge-marker primitives.

mod common;

use common::egb_assert::routes_from_pathset;
use common::game_data::ensure_game_data;
use simoder_mods::schema4::{
    CITY_PATH_SET_BYTES, CITY_PATH_SET_SHA256, HIGHWAY_ENTRY_ID, HIGHWAY_FIRST_Y, HIGHWAY_X,
    HIGHWAY_Z, IDENTITY_ROTATION, PathSetError, PathSetRoute, PathSetTangentMode,
    REGION_PATH_SET_BYTES, REGION_PATH_SET_SHA256, ROAD_PORTAL_ID, RoadClass, RoadNetwork,
    RoadNetworkError, RoadSegment2, RoadSpec, TEMPLATE_RECORDS, UnitError, UnitRecord, UnitTable,
    decode_pathset, donor_city_units, donor_city_units_raw, encode_highway_path_set,
    encode_pathset, portal_rotation_for_segments, sha256_hex, template,
};

fn corridor_route() -> PathSetRoute {
    PathSetRoute {
        entry_id: HIGHWAY_ENTRY_ID,
        vertices: (0..=32)
            .map(|step| [HIGHWAY_X, HIGHWAY_FIRST_Y + 256.0 * step as f32, HIGHWAY_Z])
            .collect(),
    }
}

#[test]
fn pathset_chord_mode_reproduces_shipped_region_corridor_bytes() {
    let encoded = encode_pathset(&[corridor_route()], PathSetTangentMode::Chord).unwrap();
    let expected = encode_highway_path_set(
        8192,
        HIGHWAY_ENTRY_ID,
        HIGHWAY_X,
        HIGHWAY_FIRST_Y,
        HIGHWAY_Z,
        false,
    )
    .unwrap();
    assert_eq!(encoded, expected);
    assert_eq!(encoded.len(), REGION_PATH_SET_BYTES);
    assert_eq!(sha256_hex(&encoded), REGION_PATH_SET_SHA256);
}

#[test]
fn pathset_smooth_mode_reproduces_shipped_city_corridor_bytes() {
    let encoded = encode_pathset(&[corridor_route()], PathSetTangentMode::Smooth).unwrap();
    let expected = encode_highway_path_set(
        8192,
        HIGHWAY_ENTRY_ID,
        HIGHWAY_X,
        HIGHWAY_FIRST_Y,
        HIGHWAY_Z,
        true,
    )
    .unwrap();
    assert_eq!(encoded, expected);
    assert_eq!(encoded.len(), CITY_PATH_SET_BYTES);
    assert_eq!(sha256_hex(&encoded), CITY_PATH_SET_SHA256);
}

#[test]
fn pathset_junction_rings_shared_tangents_and_lossless_roundtrip() {
    let routes = vec![
        PathSetRoute {
            entry_id: HIGHWAY_ENTRY_ID,
            vertices: vec![[0.0, 0.0, -846.0], [0.0, 100.0, -846.0]],
        },
        PathSetRoute {
            entry_id: HIGHWAY_ENTRY_ID,
            vertices: vec![[0.0, 100.0, -846.0], [100.0, 100.0, -846.0]],
        },
    ];
    let encoded = encode_pathset(&routes, PathSetTangentMode::Smooth).unwrap();
    let decoded = decode_pathset(&encoded).unwrap();
    assert_eq!(decoded.points.len(), 3);
    assert_eq!(decoded.tangents.len(), 4);
    assert_eq!(decoded.segments.len(), 2);
    assert_eq!(decoded.paths.len(), 2);
    // Path 0: points 0 -> 1, tangents 0 -> 1; Path 1: points 1 -> 2, tangents 2 -> 3.
    assert_eq!(decoded.tangents[0], [0.0, 100.0, 0.0]);
    assert_eq!(decoded.tangents[1], [0.0, 100.0, 0.0]);
    assert_eq!(decoded.tangents[2], [100.0, 0.0, 0.0]);
    assert_eq!(decoded.tangents[3], [100.0, 0.0, 0.0]);
    let first = decoded.segments[0];
    let second = decoded.segments[1];
    assert_eq!(
        (
            first.start_point,
            first.end_point,
            first.start_tangent,
            first.end_tangent,
            first.path
        ),
        (0, 1, 0, 1, 0)
    );
    assert_eq!(
        (
            second.start_point,
            second.end_point,
            second.start_tangent,
            second.end_tangent,
            second.path
        ),
        (1, 2, 2, 3, 1)
    );
    // Junction point 1 has half-edges [1 (path 0 end), 2 (path 1 start)] in insertion order:
    // the ring is 1 -> 2 -> 1 and its head is the last inserted half-edge (2). Point 0's ring is
    // [0] (head 0); point 2's ring is [3] (head 3, self-linked).
    assert_eq!(first.end_ring_next, 2);
    assert_eq!(second.start_ring_next, 1);
    assert_eq!(decoded.point_meta[0].head, 0);
    assert_eq!(decoded.point_meta[1].head, 2);
    assert_eq!(decoded.point_meta[2].head, 3);
    assert_eq!(
        decoded.segments[1].end_ring_next, 3,
        "degree-1 point 2's end half-edge links to itself"
    );
    // Point metadata groups are empty for ungrouped paths.
    for meta in &decoded.point_meta {
        assert_eq!((meta.entry, meta.group, meta.next), (0, u32::MAX, u32::MAX));
    }
    // Re-encoding the decoded graph reproduces the container byte-for-byte.
    assert_eq!(
        encode_pathset(&routes_from_pathset(&decoded), PathSetTangentMode::Smooth).unwrap(),
        encoded
    );
    // Chord mode stores two chord tangents per segment and keeps the same ring topology.
    let chord =
        decode_pathset(&encode_pathset(&routes, PathSetTangentMode::Chord).unwrap()).unwrap();
    assert_eq!(chord.tangents.len(), 4);
    assert_eq!(chord.tangents[0], chord.tangents[1]);
    assert_eq!(chord.tangents[2], chord.tangents[3]);
    assert_eq!(
        (
            chord.segments[0].start_tangent,
            chord.segments[0].end_tangent
        ),
        (0, 1)
    );
    assert_eq!(
        (
            chord.segments[1].start_tangent,
            chord.segments[1].end_tangent
        ),
        (2, 3)
    );
}

#[test]
fn pathset_encode_and_decode_reject_invalid_input() {
    let valid = vec![PathSetRoute {
        entry_id: HIGHWAY_ENTRY_ID,
        vertices: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]],
    }];
    assert!(matches!(
        encode_pathset(
            &[PathSetRoute {
                entry_id: 0,
                vertices: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]]
            }],
            PathSetTangentMode::Smooth
        ),
        Err(PathSetError::ZeroEntryId { route: 0 })
    ));
    assert!(matches!(
        encode_pathset(
            &[PathSetRoute {
                entry_id: 0x017A430A,
                vertices: vec![[0.0, 0.0, 0.0]]
            }],
            PathSetTangentMode::Smooth
        ),
        Err(PathSetError::RouteTooShort {
            route: 0,
            vertices: 1
        })
    ));
    assert!(matches!(
        encode_pathset(
            &[PathSetRoute {
                entry_id: 0x017A430A,
                vertices: vec![[0.0, 0.0, 0.0], [f32::NAN, 0.0, 0.0]]
            }],
            PathSetTangentMode::Smooth
        ),
        Err(PathSetError::NonFinite {
            route: 0,
            vertex: 1
        })
    ));
    assert!(matches!(
        encode_pathset(
            &[PathSetRoute {
                entry_id: 0x017A430A,
                vertices: vec![[5.0, 5.0, 5.0], [5.0, 5.0, 5.0]]
            }],
            PathSetTangentMode::Smooth
        ),
        Err(PathSetError::ZeroLengthSegment {
            route: 0,
            segment: 0
        })
    ));
    let bytes = encode_pathset(&valid, PathSetTangentMode::Smooth).unwrap();
    assert!(matches!(
        decode_pathset(&bytes[..bytes.len() - 4]),
        Err(PathSetError::Truncated { .. })
    ));
    let mut wrong_version = bytes.clone();
    wrong_version[..4].copy_from_slice(&7_u32.to_be_bytes());
    assert!(matches!(
        decode_pathset(&wrong_version),
        Err(PathSetError::Version(7))
    ));
    let mut trailing = bytes.clone();
    trailing.push(0);
    assert!(matches!(
        decode_pathset(&trailing),
        Err(PathSetError::TrailingBytes(1))
    ));
    // Laid-out offsets for one 2-point/2-tangent/1-segment/path-set graph:
    // version 4 + point header 8 + 2*12 = 36; tangent header starts at 36, free_n at 40.
    let mut free_slots = bytes.clone();
    free_slots[40..44].copy_from_slice(&1_u32.to_be_bytes());
    assert!(matches!(
        decode_pathset(&free_slots),
        Err(PathSetError::FreeSlots {
            field: "tangent",
            count: 1
        })
    ));
    // Point metadata count: 36 + tangent header 8 + 2*12 (68) + segment header 8 + 1*28 = 104.
    let mut wrong_meta = bytes.clone();
    wrong_meta[104..108].copy_from_slice(&1_u32.to_be_bytes());
    assert!(matches!(
        decode_pathset(&wrong_meta),
        Err(PathSetError::PointMetadataCount {
            expected: 2,
            actual: 1
        })
    ));
}

#[test]
fn pathset_encoder_enforces_branch_and_sc_map_limits() {
    // More than four incident half-edges at a welded point is the native/map-editor limit
    // (`mapEditor.tooManyBranches`); the local pre-check reports the welded point and degree.
    let arms = [
        [100.0, 0.0],
        [30.0, 90.0],
        [-80.0, 60.0],
        [-80.0, -60.0],
        [30.0, -90.0],
    ];
    let star: Vec<PathSetRoute> = arms
        .iter()
        .map(|&[x, y]| PathSetRoute {
            entry_id: HIGHWAY_ENTRY_ID,
            vertices: vec![[0.0, 0.0, 0.0], [x, y, 0.0]],
        })
        .collect();
    assert!(matches!(
        encode_pathset(&star, PathSetTangentMode::Smooth),
        Err(PathSetError::TooManyBranches {
            point: 0,
            degree: 5
        })
    ));
    // Four incident half-edges (an X crossing) remain valid and split both routes.
    let crossing = vec![
        PathSetRoute {
            entry_id: HIGHWAY_ENTRY_ID,
            vertices: vec![[-10.0, 0.0, 0.0], [0.0, 0.0, 0.0], [10.0, 0.0, 0.0]],
        },
        PathSetRoute {
            entry_id: HIGHWAY_ENTRY_ID,
            vertices: vec![[0.0, -10.0, 0.0], [0.0, 0.0, 0.0], [0.0, 10.0, 0.0]],
        },
    ];
    let decoded =
        decode_pathset(&encode_pathset(&crossing, PathSetTangentMode::Smooth).unwrap()).unwrap();
    assert_eq!(decoded.paths.len(), 4);
    // `sc-map` accepts at most 4096 emitted paths: 4097 one-segment routes exceed the limit.
    let too_many_paths: Vec<PathSetRoute> = (0..=4096)
        .map(|index| PathSetRoute {
            entry_id: HIGHWAY_ENTRY_ID,
            vertices: vec![
                [index as f32 * 10.0, 0.0, 0.0],
                [index as f32 * 10.0, 10.0, 0.0],
            ],
        })
        .collect();
    assert!(matches!(
        encode_pathset(&too_many_paths, PathSetTangentMode::Smooth),
        Err(PathSetError::LimitExceeded {
            routes: 4097,
            vertices: 8194
        })
    ));
    // `sc-map` accepts at most 65536 route vertices after junction splitting.
    let too_many_vertices = vec![PathSetRoute {
        entry_id: HIGHWAY_ENTRY_ID,
        vertices: (0..=65_536)
            .map(|index| [index as f32 * 0.5, 0.0, 0.0])
            .collect(),
    }];
    assert!(matches!(
        encode_pathset(&too_many_vertices, PathSetTangentMode::Smooth),
        Err(PathSetError::LimitExceeded {
            routes: 1,
            vertices: 65_537
        })
    ));
    // Finite coordinates whose chord overflows f32 are rejected by `sc-map`
    // (`map.routes.invalidTangent`) and surfaced with the upstream code.
    let overflow = vec![PathSetRoute {
        entry_id: HIGHWAY_ENTRY_ID,
        vertices: vec![[-f32::MAX, 0.0, 0.0], [f32::MAX, 0.0, 0.0]],
    }];
    for mode in [PathSetTangentMode::Smooth, PathSetTangentMode::Chord] {
        assert!(matches!(
            encode_pathset(&overflow, mode),
            Err(PathSetError::ScMapRejected {
                code: "map.routes.invalidTangent"
            })
        ));
    }
}
#[test]
fn donor_city_unit_table_reencodes_byte_exact() {
    let real = ensure_game_data();
    let raw = donor_city_units_raw().expect("donor city units");
    let table = donor_city_units().unwrap();
    assert_eq!(table.units.len(), 14);
    let ids: Vec<u32> = table.units.iter().map(|unit| unit.id).collect();
    assert_eq!(
        ids,
        vec![
            0x484E_6E46,
            0xE970_8DA6,
            0xEAD3_8A03,
            0xFDC1_2539,
            0x9085_E5AC,
            0xF9CB_4467,
            0xC557_A5D1,
            0x4109_A3CD,
            0xA70F_D2CA,
            0xA30B_4F58,
            0xB942_6ECA,
            0xC069_767C,
            0x22DD_0345,
            0x22DD_0345,
        ]
    );
    let flags: Vec<u16> = table.units.iter().map(|unit| unit.flags).collect();
    assert_eq!(
        flags,
        vec![12, 8, 14, 14, 14, 14, 14, 14, 14, 14, 14, 14, 14, 14]
    );
    assert_eq!(table.encode(), raw);
    assert_eq!(table.next_uid(), 1063);
    if real {
        assert_eq!(
            sha256_hex(&raw),
            simoder_mods::schema4::CITY_UNITS_RAW_SHA256
        );
    }
    // Every donor record survives an encode/parse round-trip.
    for (slot, unit) in table.units.iter().enumerate() {
        assert_eq!(&UnitRecord::parse(&unit.encode(slot as u32)).unwrap(), unit);
    }
    assert_eq!(table.units[2].site_uid(), Some(1026));
    assert_eq!(table.units[7].site_uid(), Some(1027));
    let ids_on_markers: Vec<u32> = table.units[12..].iter().map(|unit| unit.id).collect();
    assert_eq!(ids_on_markers, vec![0x22DD_0345, 0x22DD_0345]);
}

#[test]
fn unit_records_and_tables_reject_invalid_bytes() {
    ensure_game_data();
    let raw = donor_city_units_raw().expect("donor city units");
    assert!(matches!(
        UnitTable::parse(&raw[..raw.len() - 1]),
        Err(UnitError::Truncated { .. }) | Err(UnitError::CountExceedsBuffer { .. })
    ));
    let mut wrong_version = raw.clone();
    wrong_version[8..12].copy_from_slice(&12_u32.to_be_bytes());
    assert!(matches!(
        UnitTable::parse(&wrong_version),
        Err(UnitError::Version { actual: 12 })
    ));
    let mut small_slots = raw.clone();
    small_slots[4..8].copy_from_slice(&13_u32.to_be_bytes());
    assert!(matches!(
        UnitTable::parse(&small_slots),
        Err(UnitError::MaxSlotsTooSmall {
            count: 14,
            max_slots: 13
        })
    ));
    // First record's slot word is at byte 12.
    let mut wrong_slot = raw.clone();
    wrong_slot[12..16].copy_from_slice(&1_u32.to_be_bytes());
    assert!(matches!(
        UnitTable::parse(&wrong_slot),
        Err(UnitError::SlotOrder { index: 0, slot: 1 })
    ));
    let mut trailing = raw.clone();
    trailing.push(0);
    assert!(matches!(
        UnitTable::parse(&trailing),
        Err(UnitError::TrailingBytes(1))
    ));
    // Record 0 has flags 12 at record offset 28 (five u32 + two f32), bytes 40..42 of the table.
    let mut bad_flags = raw.clone();
    bad_flags[40..42].copy_from_slice(&0x0010_u16.to_be_bytes());
    assert!(matches!(
        UnitRecord::parse(&bad_flags[12..]),
        Err(UnitError::UnsupportedFlags { flags: 0x0010, .. })
    ));
    let table = donor_city_units().unwrap();
    let mut duplicate = table.units.clone();
    duplicate[1].uid = duplicate[0].uid;
    assert!(matches!(
        UnitTable::from_units(duplicate),
        Err(UnitError::DuplicateUid { .. })
    ));
    let mut flagged = table.units[0].clone();
    flagged.flags = 0x0100;
    assert!(matches!(
        UnitTable::from_units(vec![flagged]),
        Err(UnitError::UnsupportedFlags { .. })
    ));
}

#[test]
fn runtime_unit_templates_cover_required_families_and_records_roundtrip() {
    let real = ensure_game_data();
    assert!(real || template(0x0EAA_3965, 0).is_ok());
    let expectations: &[(u32, u32, usize)] = &[
        (0x0EAA_3965, 0, 54),
        (0xDA9F_C2BA, 0, 120),
        (0xCF25_1A6B, 0, 22),
        (0xCF25_1A6B, 1, 22),
        (0xD804_F93F, 0, 22),
        (0xD804_F93F, 1, 22),
        (0xDD4F_A6FA, 0, 22),
        (0xDD4F_A6FA, 1, 22),
        (0x9822_2E3C, 0, 592),
        (0x3232_4E80, 0, 12),
        (0x8C21_4A11, 0, 123),
        (0x4109_A3C8, 0, 945),
    ];
    for &(family, variant, bins) in expectations {
        let record = template(family, variant).unwrap();
        assert_eq!(record.id, family, "template 0x{family:08X}/{variant} id");
        if real {
            // The installed EP1 Caspiar records are the structural parity reference; the synthetic
            // test fixture carries authored records with fewer bins.
            assert_eq!(
                record.bins.len(),
                bins,
                "template 0x{family:08X}/{variant} bins"
            );
        }
        assert_eq!(record.flags, 14, "template 0x{family:08X}/{variant} flags");
        let encoded = record.encode(0);
        assert_eq!(UnitRecord::parse(&encoded).unwrap(), record);
        let table = UnitTable::from_units(vec![record.clone()]).unwrap();
        assert_eq!(
            UnitTable::parse(&table.encode()).unwrap().units,
            vec![record.clone()]
        );
        assert_eq!(record.encode(0), encoded);
    }
    if real {
        // Byte-pinned raw records from the shipped EP1 Caspiar unit tables (the former tracked
        // asset's twelve blocks). Re-encoding each extracted record with its source slot must
        // reproduce the original record bytes exactly; the synthetic fixture skips these EA pins.
        const RAW_RECORD_SHA256: [&str; 12] = [
            "08e4db6a865ecbc66b0d25ee5b25f08194505dde2a0a4d31b061e63af17c1b5f",
            "e2d908203d5da0cd43e70eb5635f8358834aaede7295253a9ef1d279807c00f9",
            "7aa48d5f553228f8eb018a51c071c0336b9e754663c8ff26948cae4dabad01b1",
            "dd3c0c27ad70086adf41aaf315aa3e7edde149439dbbc03cddef508ce787144b",
            "166cfe93179c8155e46c5a5b45d9f94d0ac94288fe15698c90f7bdbefdfb332b",
            "cd7bdba4170c093367ca4b7cd296a3c0821a50fea78f651eafc6168abfa95a7b",
            "590737bee90b52d98a25e427b84f6c2e865841007e2201af483f3aca436aa9b4",
            "f3e99770cb320a234ed102c559eed5abb029e30207cb7311606e4392edce5414",
            "331a8613d45796119fed12b27abbf4b26dd62fc80d6ef348b4f61ef5c8f7d22a",
            "0345b382b0a053888da848c5f7ffb28913daefdd0eca02d17a4cde275fb0fab3",
            "f9b5bfc9012cad90c81c2efd95ba18876d1b1cddc198912f1df7376c61523eb0",
            "2fb88abb9c5cde476990562461994bb9116a739970e78e59d0087cdf915e1316",
        ];
        for (&(family, variant, _, slot), expected) in
            TEMPLATE_RECORDS.iter().zip(RAW_RECORD_SHA256.iter())
        {
            let record = template(family, variant).unwrap();
            assert_eq!(
                sha256_hex(&record.encode(slot as u32)),
                *expected,
                "template 0x{family:08X}/{variant} raw EGB record parity"
            );
        }
    }
    // The Great-Works site unit and cluster/pair templates carry no site bin; the city proxy, city
    // link and regional link template carry the Caspiar site uid that the planners patch. Both the
    // installed EP1 records and the synthetic test fixture follow this contract.
    assert_eq!(template(0x0EAA_3965, 0).unwrap().site_uid(), None);
    assert_eq!(template(0x3232_4E80, 0).unwrap().site_uid(), Some(1032));
    assert_eq!(template(0x8C21_4A11, 0).unwrap().site_uid(), Some(1032));
    assert_eq!(template(0x4109_A3C8, 0).unwrap().site_uid(), Some(1030));
    assert!(matches!(
        template(0x0EAA_3965, 1),
        Err(UnitError::MissingTemplate {
            family: 0x0EAA_3965,
            variant: 1
        })
    ));
    assert!(matches!(
        template(0x1234_5678, 0),
        Err(UnitError::MissingTemplate { .. })
    ));
}

#[test]
fn road_network_welds_shared_vertices_and_maps_both_classes() {
    let roads = vec![
        RoadSpec {
            class: RoadClass::Highway,
            points: vec![[0.0, 0.0], [100.0, 0.0]],
            order: None,
            z_meters: None,
        },
        RoadSpec {
            class: RoadClass::Connector,
            points: vec![[100.0, 0.0], [100.0, 100.0]],
            order: None,
            z_meters: None,
        },
    ];
    let network = RoadNetwork::from_roads(&roads, -846.0).unwrap();
    assert_eq!(network.point_count(), 3);
    assert_eq!(network.road_count(), 2);
    assert_eq!(network.segment_count(), 2);
    let components = network.components();
    assert_eq!(components.len(), 3);
    assert!(
        components
            .iter()
            .all(|&component| component == components[0])
    );
    let region = decode_pathset(&network.region_path_set().unwrap()).unwrap();
    assert_eq!(region.points.len(), 3);
    assert_eq!(region.segments.len(), 2);
    assert_eq!(region.paths.len(), 2);
    assert!(
        region
            .paths
            .iter()
            .all(|path| path.entry_id == HIGHWAY_ENTRY_ID)
    );
    assert_eq!(region.points[0], [0.0, 0.0, -846.0]);
    assert_eq!(region.points[2], [100.0, 100.0, -846.0]);
    assert_eq!(
        region.point_meta[1].head, 2,
        "shared vertex keeps both half-edges in insertion order"
    );
    // City translation shifts only X/Y.
    let city = decode_pathset(&network.city_path_set([40.0, 60.0]).unwrap()).unwrap();
    assert_eq!(city.points[0], [-40.0, -60.0, -846.0]);
    assert_eq!(city.points[1], [60.0, -60.0, -846.0]);
    assert_eq!(city.points[2], [60.0, 40.0, -846.0]);
    for (region_segment, city_segment) in region.segments.iter().zip(&city.segments) {
        let a = region.points[region_segment.start_point as usize];
        let b = region.points[region_segment.end_point as usize];
        let ca = city.points[city_segment.start_point as usize];
        let cb = city.points[city_segment.end_point as usize];
        assert_eq!(ca, [a[0] - 40.0, a[1] - 60.0, a[2]]);
        assert_eq!(cb, [b[0] - 40.0, b[1] - 60.0, b[2]]);
    }
}

#[test]
fn road_network_rejects_invalid_roads() {
    assert!(matches!(
        RoadNetwork::from_roads(&[], -846.0),
        Err(RoadNetworkError::NoRoads)
    ));
    let short = vec![RoadSpec {
        class: RoadClass::Highway,
        points: vec![[0.0, 0.0]],
        order: None,
        z_meters: None,
    }];
    assert!(matches!(
        RoadNetwork::from_roads(&short, -846.0),
        Err(RoadNetworkError::RoadTooShort { road: 0, points: 1 })
    ));
    let non_finite = vec![RoadSpec {
        class: RoadClass::Highway,
        points: vec![[0.0, 0.0], [f64::NAN, 1.0]],
        order: None,
        z_meters: None,
    }];
    assert!(matches!(
        RoadNetwork::from_roads(&non_finite, -846.0),
        Err(RoadNetworkError::NonFinite { road: 0, vertex: 1 })
    ));
    let repeated = vec![RoadSpec {
        class: RoadClass::Highway,
        points: vec![[0.0, 0.0], [0.0, 0.0]],
        order: None,
        z_meters: None,
    }];
    assert!(matches!(
        RoadNetwork::from_roads(&repeated, -846.0),
        Err(RoadNetworkError::ZeroLengthSegment {
            road: 0,
            segment: 0
        })
    ));
    let ok = vec![RoadSpec {
        class: RoadClass::Highway,
        points: vec![[0.0, 0.0], [10.0, 0.0]],
        order: None,
        z_meters: None,
    }];
    assert!(matches!(
        RoadNetwork::from_roads(&ok, f32::INFINITY),
        Err(RoadNetworkError::NonFiniteElevation(_))
    ));
}

#[test]
fn portal_rotation_matches_openscp_chain_walk() {
    let corridor = [
        RoadSegment2 {
            start: [0.0, 0.0],
            end: [100.0, 0.0],
            entry_id: HIGHWAY_ENTRY_ID,
        },
        RoadSegment2 {
            start: [100.0, 0.0],
            end: [200.0, 0.0],
            entry_id: HIGHWAY_ENTRY_ID,
        },
    ];
    let west_tangent = [0.0, 1.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 1.0];
    let east_tangent = [0.0, -1.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];
    // On the west segment the nearer chain endpoint is west (0,0); on the east segment it is east.
    assert_eq!(
        portal_rotation_for_segments(ROAD_PORTAL_ID, [50.0, 0.0], &corridor),
        Some(west_tangent)
    );
    assert_eq!(
        portal_rotation_for_segments(ROAD_PORTAL_ID, [150.0, 0.0], &corridor),
        Some(east_tangent)
    );
    // Exactly on the degree-2 joint both walks are 100 m; the tie keeps the start-side direction.
    assert_eq!(
        portal_rotation_for_segments(ROAD_PORTAL_ID, [100.0, 0.0], &corridor),
        Some(west_tangent)
    );
    // Unsupported portal kind and non-attachable entries yield None.
    assert_eq!(
        portal_rotation_for_segments(0xDEAD_BEEF, [50.0, 0.0], &corridor),
        None
    );
    let other = [RoadSegment2 {
        start: [0.0, 0.0],
        end: [100.0, 0.0],
        entry_id: 0x1234_5678,
    }];
    assert_eq!(
        portal_rotation_for_segments(ROAD_PORTAL_ID, [50.0, 0.0], &other),
        None
    );
    // At a T-junction the literal OpenSCP walk stops at the branch: for a portal exactly on the
    // branch vertex, d_b = 0, so the rotation points along the nearest segment's stored direction.
    let tee = [
        RoadSegment2 {
            start: [0.0, 0.0],
            end: [100.0, 0.0],
            entry_id: HIGHWAY_ENTRY_ID,
        },
        RoadSegment2 {
            start: [100.0, 0.0],
            end: [200.0, 0.0],
            entry_id: HIGHWAY_ENTRY_ID,
        },
        RoadSegment2 {
            start: [100.0, 0.0],
            end: [100.0, 100.0],
            entry_id: HIGHWAY_ENTRY_ID,
        },
    ];
    assert_eq!(
        portal_rotation_for_segments(ROAD_PORTAL_ID, [100.0, 0.0], &tee),
        Some(east_tangent)
    );
}

#[test]
fn edge_marker_walks_to_nearest_chain_endpoint_and_steps_inside_the_box() {
    // Portal vertex at local (2048,0); the north chain endpoint (4500 m) is nearer than the south
    // endpoint (5000 m), so the marker is placed 80 m inside the north border at (2048,4016).
    let roads = vec![RoadSpec {
        class: RoadClass::Highway,
        points: vec![[2048.0, -5000.0], [2048.0, 0.0], [2048.0, 4500.0]],
        order: None,
        z_meters: None,
    }];
    let network = RoadNetwork::from_roads(&roads, -846.0).unwrap();
    let marker = network
        .edge_marker([0.0, 0.0], [2048.0, 0.0], [4096.0, 4096.0])
        .unwrap();
    assert_eq!(marker.position, [2048.0, 4016.0, -846.0]);
    assert_eq!(marker.rotation, IDENTITY_ROTATION);
    // Portal rotation at the same vertex is the literal OpenSCP result: the north chain is longer
    // from the portal (4500 m) than the south (5000 m)? No: nearest segment ends at the portal, so
    // d_a = 5000 (south endpoint), d_b = 0 + 4500 (north endpoint) -> north wins (identity).
    assert_eq!(
        network.portal_rotation(ROAD_PORTAL_ID, [0.0, 0.0], [2048.0, 0.0]),
        Some(IDENTITY_ROTATION)
    );
    // Same road from the southern side of the box: portal at (2048,-2000) is no vertex; the north
    // endpoint 6500 m vs south endpoint 3000 m -> south border at -4096, marker at (2048,-4016).
    let south_marker = network
        .edge_marker([0.0, 0.0], [2048.0, -2000.0], [4096.0, 4096.0])
        .unwrap();
    assert_eq!(south_marker.position, [2048.0, -4016.0, -846.0]);
    assert_eq!(
        south_marker.rotation,
        [-1.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 1.0]
    );
    // A short road wholly inside the city box has no border exit and no marker.
    let short = RoadNetwork::from_roads(
        &[RoadSpec {
            class: RoadClass::Highway,
            points: vec![[0.0, 0.0], [100.0, 0.0]],
            order: None,
            z_meters: None,
        }],
        -846.0,
    )
    .unwrap();
    assert_eq!(
        short.edge_marker([0.0, 0.0], [0.0, 0.0], [4096.0, 4096.0]),
        None
    );
    assert_eq!(
        short.edge_marker([0.0, 0.0], [500.0, 500.0], [4096.0, 4096.0]),
        None,
        "off-road portal"
    );
    // A 4 km city box (half 2048) bounds the same road at its own border: the portal at the centre
    // walks south to (0, -2048) and steps 80 m inside to (0, -1968).
    let four_km = RoadNetwork::from_roads(
        &[RoadSpec {
            class: RoadClass::Highway,
            points: vec![[0.0, -2048.0], [0.0, 2048.0]],
            order: None,
            z_meters: None,
        }],
        -846.0,
    )
    .unwrap();
    let four_km_marker = four_km
        .edge_marker([0.0, 0.0], [0.0, 0.0], [2048.0, 2048.0])
        .expect("4 km city border is reached");
    assert_eq!(four_km_marker.position, [0.0, -1968.0, -846.0]);
    assert_eq!(
        four_km_marker.rotation,
        [-1.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 1.0]
    );
    // The same road does not reach an 8 km border: fail closed (no marker).
    assert_eq!(
        four_km.edge_marker([0.0, 0.0], [0.0, 0.0], [4096.0, 4096.0]),
        None
    );
    // Non-rectangular boxes are bounded per axis: a road ending at x = 2048 exits a 2048 x 4096 box.
    let wide = RoadNetwork::from_roads(
        &[RoadSpec {
            class: RoadClass::Highway,
            points: vec![[0.0, 0.0], [2048.0, 0.0]],
            order: None,
            z_meters: None,
        }],
        -846.0,
    )
    .unwrap();
    let wide_marker = wide
        .edge_marker([0.0, 0.0], [0.0, 0.0], [2048.0, 4096.0])
        .expect("X border reached");
    assert_eq!(wide_marker.position, [1968.0, 0.0, -846.0]);
}
