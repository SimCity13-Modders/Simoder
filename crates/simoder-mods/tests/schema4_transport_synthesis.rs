#![forbid(unsafe_code)]

//! Regional transport synthesis tests: all classes/orders/z values survive into region and city
//! EcoPathSet encoding, rail/water never change EGB unit tables, junction splitting preserves
//! emission order, and the Confluence 81-path transport proposal validates/plans when present.

mod common;

use common::game_data::ensure_game_data;
use common::schema4::*;
use common::transport::*;
use simoder_mods::schema4::{
    ConnectivityExpectation, RailClass, RailSpec, RoadClass, RoadNetwork, RoadNetworkError,
    RoadSpec, SparseUnitTable, WaterClass, WaterwaySpec, decode_pathset, decode_pathset_prefix,
    decode_state_prefix, gunzip_state, plan_region, sha256_hex,
};

const REGION: &str = "transport-synth";
const CITY: &str = "solo";
const EXTENT: u32 = 32_768;

const ROAD_ONLY_ROUTES: &str = r#"[[roads]]
id = "p0"
class = "highway"
points = [[-4096.0, 0.0], [-2000.0, 0.0]]

[[roads]]
id = "p1"
class = "bridge"
points = [[-2000.0, 0.0], [-1000.0, 0.0]]

[[roads]]
id = "p2"
class = "ramp"
points = [[-1000.0, 0.0], [0.0, 0.0]]

[[roads]]
id = "p3"
class = "highway"
points = [[0.0, 0.0], [1000.0, 0.0]]

[[roads]]
id = "p4"
class = "stub"
points = [[1000.0, 0.0], [2000.0, 0.0]]

[[roads]]
id = "p5"
class = "highway"
points = [[2000.0, 0.0], [4096.0, 0.0]]
"#;
/// Pre-transport authoring surface (highway/connector only): the exact fixture whose region and
/// city EcoPathSet bytes were captured on base `efdd21df` for the roads-only byte-identity pin.
const LEGACY_ROADS_ONLY_ROUTES: &str = r#"[[roads]]
id = "spine"
class = "highway"
points = [[-5000.0, 0.0], [0.0, 0.0], [5000.0, 0.0]]

[[roads]]
id = "branch"
class = "connector"
points = [[3000.0, 0.0], [3000.0, 3000.0]]
"#;
/// SHA-256 of the region/city EcoPathSet prefix bytes produced for `LEGACY_ROADS_ONLY_ROUTES` on
/// pre-transport base `efdd21df` (both states are identical because the city is at the origin).
const LEGACY_ROADS_ONLY_PATH_SET_SHA256: &str =
    "03500519cb8d37dfe18028d2003bd87390965ff5c8e0af0cace67fe7401a5bc4";
const MIXED_ROUTES: &str = r#"[[roads]]
id = "p0"
class = "highway"
order = 0
points = [[-4096.0, 0.0], [-2000.0, 0.0]]

[[roads]]
id = "p1"
class = "bridge"
order = 3
points = [[-2000.0, 0.0], [-1000.0, 0.0]]

[[roads]]
id = "p2"
class = "ramp"
order = 4
points = [[-1000.0, 0.0], [0.0, 0.0]]

[[roads]]
id = "p3"
class = "highway"
order = 6
points = [[0.0, 0.0], [1000.0, 0.0]]

[[roads]]
id = "p4"
class = "stub"
order = 8
points = [[1000.0, 0.0], [2000.0, 0.0]]

[[roads]]
id = "p5"
class = "highway"
order = 12
points = [[2000.0, 0.0], [4096.0, 0.0]]

[[rail]]
id = "rail-a"
class = "rail-a"
order = 1
zMeters = -800.0
points = [[-3000.0, 1000.0], [3000.0, 1000.0]]

[[rail]]
id = "rail-b"
class = "rail-b"
order = 5
points = [[-3000.0, 1200.0], [0.0, 1200.0], [3000.0, 1200.0]]

[[rail]]
id = "rail-c"
class = "rail-c"
order = 9
points = [[-3000.0, 1400.0], [3000.0, 1400.0]]

[[rail]]
id = "rail-d"
class = "rail-d"
order = 11
points = [[-3000.0, 1600.0], [3000.0, 1600.0]]

[[waterways]]
id = "water-a"
class = "water-a"
order = 2
zMeters = -860.0
points = [[-3000.0, -500.0], [3000.0, -500.0]]

[[waterways]]
id = "water-b"
class = "water-b"
order = 7
points = [[-3000.0, -700.0], [3000.0, -700.0]]

[[waterways]]
id = "water-c"
class = "water-c"
order = 10
points = [[-3000.0, -900.0], [3000.0, -900.0]]
"#;

/// Expected entry ids for `MIXED_ROUTES`, ordered by `order` 0..=12.
const MIXED_ENTRY_IDS: [u32; 13] = [
    0x017A_430A, // 0 highway
    0x7B7A_0394, // 1 rail-a
    0x04F9_0CCD, // 2 water-a
    0x4CB8_F48E, // 3 bridge
    0x5203_387D, // 4 ramp
    0x6F14_0E38, // 5 rail-b
    0x017A_430A, // 6 highway
    0xF2C4_6AA3, // 7 water-b
    0x7BCA_0112, // 8 stub
    0xC24E_2FF4, // 9 rail-c
    0xB6D3_0176, // 10 water-c
    0x5509_DDA9, // 11 rail-d
    0x017A_430A, // 12 highway
];

/// Expected point elevation per emitted path (`zMeters` or default: road -846, rail -858, water -863).
const MIXED_Z: [f32; 13] = [
    -846.0, -800.0, -860.0, -846.0, -846.0, -858.0, -846.0, -863.0, -846.0, -858.0, -863.0, -858.0,
    -846.0,
];

fn single_city_mod(routes: &str) -> tempfile::TempDir {
    write_transport_mod(REGION, EXTENT, &[(CITY, 8192, 0.0, 0.0)], &[], routes)
}

/// Decode the full region state path set from a plan entry.
fn region_path_set(plan: &simoder_mods::schema4::SynthesisPlan) -> simoder_mods::schema4::PathSet {
    let raw = gunzip_state(&plan_entry(plan, "region.state", None).data).expect("region gzip");
    state_path_set_prefix(&raw)
}

/// Decode the full city state path set for `city` from a plan entry.
fn city_path_set(
    plan: &simoder_mods::schema4::SynthesisPlan,
    city: &str,
) -> simoder_mods::schema4::PathSet {
    let raw = gunzip_state(&plan_entry(plan, "city.egb", Some(city)).data).expect("city gzip");
    state_path_set_prefix(&raw)
}

/// Point elevation of every emitted path (`z` of its first segment start point).
fn path_z(path_set: &simoder_mods::schema4::PathSet) -> Vec<f32> {
    path_set
        .paths
        .iter()
        .map(|path| {
            let segment = path_set.segments[path.start_segment as usize];
            path_set.points[segment.start_point as usize][2]
        })
        .collect()
}

/// Raw EcoPathSet bytes of a synthesized region/city state (unit table skipped via the shared
/// parser, prefix length from the path-set decoder).
fn state_path_set_bytes(raw: &[u8]) -> Vec<u8> {
    let (_, _, offset) = decode_state_prefix(raw).expect("state prefix");
    let tail = &raw[offset..];
    let (_, table_len) = SparseUnitTable::parse_prefix(tail).expect("unit table");
    let (_, path_len) = decode_pathset_prefix(&tail[table_len..]).expect("path set");
    tail[table_len..table_len + path_len].to_vec()
}

#[test]
fn mixed_road_rail_water_path_set_preserves_order_entry_ids_and_elevations() {
    ensure_game_data();
    let dir = single_city_mod(MIXED_ROUTES);
    let region = only_region(dir.path());
    let roads = region.roads.as_ref().expect("transport network");
    assert_eq!(roads.roads.len(), 6);
    assert_eq!(roads.rail.len(), 4);
    assert_eq!(roads.waterways.len(), 3);
    let plan = plan_region(dir.path(), &region).expect("mixed transport region plans");

    let region_paths = region_path_set(&plan);
    assert_eq!(region_paths.paths.len(), 13);
    assert_eq!(path_entry_ids(&region_paths), MIXED_ENTRY_IDS);
    assert_eq!(path_z(&region_paths), MIXED_Z);
    // Every authored path is a junction-free chain, so path slots follow the order rank; the
    // segment index advances by each path's segment count (rail-b has two segments).
    let mut next_segment = 0_u32;
    for (slot, path) in region_paths.paths.iter().enumerate() {
        assert_eq!(
            path.start_segment, next_segment,
            "path {slot} starts at its own segment"
        );
        assert_eq!(path.end_segment, next_segment + path.segment_count - 1);
        next_segment += path.segment_count;
    }
    assert_eq!(next_segment as usize, region_paths.segments.len());

    // Each synthesized city carries the same transport paths in the same order with the same ids.
    let city_paths = city_path_set(&plan, CITY);
    assert_eq!(path_entry_ids(&city_paths), MIXED_ENTRY_IDS);
    assert_eq!(path_z(&city_paths), MIXED_Z);
    assert_eq!(city_paths.points.len(), region_paths.points.len());
    assert_eq!(city_paths.paths.len(), region_paths.paths.len());
}

#[test]
fn rail_and_water_do_not_change_region_or_city_unit_tables() {
    ensure_game_data();
    let base_dir = single_city_mod(ROAD_ONLY_ROUTES);
    let mixed_dir = single_city_mod(MIXED_ROUTES);
    let base_region = only_region(base_dir.path());
    let mixed_region = only_region(mixed_dir.path());
    let base_plan = plan_region(base_dir.path(), &base_region).expect("roads-only plans");
    let mixed_plan = plan_region(mixed_dir.path(), &mixed_region).expect("mixed plans");

    let base_region_raw = gunzip_state(&plan_entry(&base_plan, "region.state", None).data).unwrap();
    let mixed_region_raw =
        gunzip_state(&plan_entry(&mixed_plan, "region.state", None).data).unwrap();
    let (base_region_units, base_paths) = state_tails(&base_region_raw);
    let (mixed_region_units, mixed_paths) = state_tails(&mixed_region_raw);
    assert_eq!(base_region_units.encode(), mixed_region_units.encode());
    assert_eq!(base_paths.paths.len(), 6);
    assert_eq!(mixed_paths.paths.len(), 13);

    let base_city_raw = gunzip_state(&plan_entry(&base_plan, "city.egb", Some(CITY)).data).unwrap();
    let mixed_city_raw =
        gunzip_state(&plan_entry(&mixed_plan, "city.egb", Some(CITY)).data).unwrap();
    let (base_city_units, base_city_paths) = state_tails(&base_city_raw);
    let (mixed_city_units, mixed_city_paths) = state_tails(&mixed_city_raw);
    assert_eq!(base_city_units.encode(), mixed_city_units.encode());
    assert_eq!(base_city_paths.paths.len(), 6);
    assert_eq!(mixed_city_paths.paths.len(), 13);
}

#[test]
fn road_network_from_transport_covers_every_class_and_translates_city_paths() {
    let road = |class: RoadClass, y: f64, z: Option<f32>| RoadSpec {
        class,
        points: vec![[-1000.0, y], [1000.0, y]],
        order: None,
        z_meters: z,
    };
    let roads = vec![
        road(RoadClass::Highway, 0.0, None),
        road(RoadClass::Connector, 100.0, None),
        road(RoadClass::Bridge, 200.0, Some(-700.0)),
        road(RoadClass::Ramp, 300.0, None),
        road(RoadClass::Access, 400.0, None),
        road(RoadClass::Stub, 500.0, None),
        road(RoadClass::CitySpur, 600.0, None),
        road(RoadClass::GreatWorksAccess, 700.0, None),
    ];
    let rail = vec![
        RailSpec {
            class: RailClass::RailA,
            points: vec![[-1000.0, 1000.0], [1000.0, 1000.0]],
            order: None,
            z_meters: None,
        },
        RailSpec {
            class: RailClass::RailB,
            points: vec![[-1000.0, 1100.0], [1000.0, 1100.0]],
            order: None,
            z_meters: Some(-800.0),
        },
        RailSpec {
            class: RailClass::RailC,
            points: vec![[-1000.0, 1200.0], [1000.0, 1200.0]],
            order: None,
            z_meters: None,
        },
        RailSpec {
            class: RailClass::RailD,
            points: vec![[-1000.0, 1300.0], [1000.0, 1300.0]],
            order: None,
            z_meters: None,
        },
    ];
    let waterways = vec![
        WaterwaySpec {
            class: WaterClass::WaterA,
            points: vec![[-1000.0, -1000.0], [1000.0, -1000.0]],
            order: None,
            z_meters: None,
        },
        WaterwaySpec {
            class: WaterClass::WaterB,
            points: vec![[-1000.0, -1100.0], [1000.0, -1100.0]],
            order: None,
            z_meters: Some(-870.0),
        },
        WaterwaySpec {
            class: WaterClass::WaterC,
            points: vec![[-1000.0, -1200.0], [1000.0, -1200.0]],
            order: None,
            z_meters: None,
        },
    ];
    let network = RoadNetwork::from_transport(&roads, &rail, &waterways, -846.0)
        .expect("transport network welds");
    assert_eq!(network.road_count(), 8);
    assert_eq!(network.segment_count(), 8);
    assert_eq!(network.point_count(), 30);
    let path_set =
        decode_pathset(&network.region_path_set().expect("region path set")).expect("path set");
    assert_eq!(path_set.paths.len(), 15);
    let emitted = path_entry_ids(&path_set);
    assert_eq!(
        emitted
            .iter()
            .filter(|&&id| matches!(id, 0x7B7A_0394 | 0x6F14_0E38 | 0xC24E_2FF4 | 0x5509_DDA9))
            .count(),
        4,
        "rail paths"
    );
    assert_eq!(
        emitted
            .iter()
            .filter(|&&id| matches!(id, 0x04F9_0CCD | 0xF2C4_6AA3 | 0xB6D3_0176))
            .count(),
        3,
        "water paths"
    );
    // Road segments carry only road entry ids; rail/water never enter the road graph.
    let road_entry_ids = [
        0x017A_430A,
        0x017A_430A,
        0x4CB8_F48E,
        0x5203_387D,
        0x173E_62C1,
        0x7BCA_0112,
        0x6F3F_4505,
        0xBFE0_1791,
    ];
    assert_eq!(
        network
            .region_segments()
            .iter()
            .map(|segment| segment.entry_id)
            .collect::<Vec<_>>(),
        road_entry_ids
    );
    let region_bytes = network.region_path_set().expect("region path set");
    assert_eq!(
        region_bytes,
        network.region_path_set().unwrap(),
        "deterministic output"
    );
    let region = decode_pathset(&region_bytes).expect("decode region path set");
    assert_eq!(
        path_entry_ids(&region),
        [
            0x017A_430A,
            0x017A_430A,
            0x4CB8_F48E,
            0x5203_387D,
            0x173E_62C1,
            0x7BCA_0112,
            0x6F3F_4505,
            0xBFE0_1791,
            0x7B7A_0394,
            0x6F14_0E38,
            0xC24E_2FF4,
            0x5509_DDA9,
            0x04F9_0CCD,
            0xF2C4_6AA3,
            0xB6D3_0176,
        ]
    );
    assert_eq!(
        path_z(&region),
        [
            -846.0, -846.0, -700.0, -846.0, -846.0, -846.0, -846.0, -846.0, -858.0, -800.0, -858.0,
            -858.0, -863.0, -870.0, -863.0,
        ]
    );

    // City path set translates every path by -origin and keeps each entry id and elevation.
    let origin = [1000.0_f32, -500.0];
    let city = decode_pathset(&network.city_path_set(origin).expect("city path set")).unwrap();
    assert_eq!(path_entry_ids(&city), path_entry_ids(&region));
    assert_eq!(path_z(&city), path_z(&region));
    assert_eq!(city.points.len(), region.points.len());
    for (region_point, city_point) in region.points.iter().zip(&city.points) {
        assert_eq!(city_point[0], region_point[0] - origin[0]);
        assert_eq!(city_point[1], region_point[1] - origin[1]);
        assert_eq!(city_point[2], region_point[2]);
    }
}

#[test]
fn junction_split_keeps_order_and_welds_roads_by_xy_despite_per_path_z() {
    // Spine (order 1) passes through the junction at (0, 0) with z = -800; branch (order 0) ends
    // there with a different z = -700; the rail path crosses the same XY at z = -850 and must
    // stay a separate point (different mode/elevation, no split).
    let roads = vec![
        RoadSpec {
            class: RoadClass::Highway,
            points: vec![[0.0, 0.0], [0.0, 1000.0]],
            order: Some(0),
            z_meters: Some(-700.0),
        },
        RoadSpec {
            class: RoadClass::Highway,
            points: vec![[-1000.0, 0.0], [0.0, 0.0], [1000.0, 0.0]],
            order: Some(1),
            z_meters: Some(-800.0),
        },
    ];
    let rail = vec![RailSpec {
        class: RailClass::RailA,
        points: vec![[0.0, 0.0], [500.0, 500.0]],
        order: Some(2),
        z_meters: Some(-850.0),
    }];
    let network = RoadNetwork::from_transport(&roads, &rail, &[], -846.0).expect("network");
    assert_eq!(network.road_count(), 2);
    assert_eq!(network.segment_count(), 3);
    let path_set = decode_pathset(&network.region_path_set().unwrap()).unwrap();
    assert_eq!(path_set.paths.len(), 4, "branch + two spine arms + rail");
    assert_eq!(
        path_entry_ids(&path_set),
        [0x017A_430A, 0x017A_430A, 0x017A_430A, 0x7B7A_0394],
        "branch (order 0) first, then the two spine arms (order 1), then rail (order 2)"
    );
    // Branch path is (0,0) -> (0,1000) at z = -700.
    let branch = &path_set.paths[0];
    let start = path_set.segments[branch.start_segment as usize].start_point as usize;
    let end = path_set.segments[branch.end_segment as usize].end_point as usize;
    assert_eq!(path_set.points[start], [0.0, 0.0, -700.0]);
    assert_eq!(path_set.points[end], [0.0, 1000.0, -700.0]);
    // Spine arms meet at the road junction point (0, 0, -800): the first emitted road path at
    // the junction supplies the canonical z, and the rail crossing stays at (0, 0, -850).
    // The spine arms meet the branch at (0, 0, -700): the first emitted road path at the junction
    // (the branch, order 0) supplies the canonical z, so the spine arm interior vertex becomes
    // (0, 0, -700) while its outer vertices keep -800. The rail crossing at the same XY stays a
    // separate point (0, 0, -850) because rail/water weld only within their own mode.
    let at_origin: Vec<[f32; 3]> = path_set
        .points
        .iter()
        .copied()
        .filter(|point| point[0] == 0.0 && point[1] == 0.0)
        .collect();
    assert_eq!(at_origin, vec![[0.0, 0.0, -700.0], [0.0, 0.0, -850.0]]);
    let junction_road = path_set
        .points
        .iter()
        .position(|point| *point == [0.0, 0.0, -700.0])
        .unwrap();
    let junction_rail = path_set
        .points
        .iter()
        .position(|point| *point == [0.0, 0.0, -850.0])
        .unwrap();
    let road_components = network.components();
    assert_eq!(road_components.len(), path_set.points.len());
    assert_ne!(
        road_components[junction_road],
        road_components[junction_rail]
    );
    assert_eq!(road_components[junction_road], road_components[1]);
}

#[test]
fn from_transport_rejects_invalid_order_elevation_and_roadless_input() {
    let road = |order: Option<u32>, z_meters: Option<f32>| RoadSpec {
        class: RoadClass::Highway,
        points: vec![[-1000.0, 0.0], [1000.0, 0.0]],
        order,
        z_meters,
    };
    let rail = |order: Option<u32>, z_meters: Option<f32>| RailSpec {
        class: RailClass::RailA,
        points: vec![[-1000.0, 100.0], [1000.0, 100.0]],
        order,
        z_meters,
    };
    assert!(matches!(
        RoadNetwork::from_transport(&[], &[rail(None, None)], &[], -846.0),
        Err(RoadNetworkError::NoRoads)
    ));
    assert!(matches!(
        RoadNetwork::from_transport(&[road(None, None)], &[], &[], f32::INFINITY),
        Err(RoadNetworkError::NonFiniteElevation(_))
    ));
    match RoadNetwork::from_transport(&[road(Some(0), None)], &[rail(None, None)], &[], -846.0) {
        Err(RoadNetworkError::MissingOrder {
            mode: "rail",
            path: 0,
        }) => {}
        other => panic!("expected MissingOrder for rail, got {other:?}"),
    }
    match RoadNetwork::from_transport(&[road(Some(1), None)], &[rail(Some(1), None)], &[], -846.0) {
        Err(RoadNetworkError::DuplicateOrder {
            mode: "rail",
            path: 0,
            order: 1,
        }) => {}
        other => panic!("expected DuplicateOrder, got {other:?}"),
    }
    match RoadNetwork::from_transport(&[road(Some(4096), None)], &[], &[], -846.0) {
        Err(RoadNetworkError::OrderOutOfRange {
            mode: "road",
            path: 0,
            order: 4096,
        }) => {}
        other => panic!("expected OrderOutOfRange, got {other:?}"),
    }
    match RoadNetwork::from_transport(&[road(None, Some(f32::NAN))], &[], &[], -846.0) {
        Err(RoadNetworkError::NonFinitePathElevation {
            mode: "road",
            path: 0,
            ..
        }) => {}
        other => panic!("expected NonFinitePathElevation, got {other:?}"),
    }
    match RoadNetwork::from_transport(
        &[road(None, None)],
        &[rail(None, Some(f32::INFINITY))],
        &[],
        -846.0,
    ) {
        Err(RoadNetworkError::NonFinitePathElevation {
            mode: "rail",
            path: 0,
            ..
        }) => {}
        other => panic!("expected NonFinitePathElevation for rail, got {other:?}"),
    }
    // Finite elevations outside the shared transport range are rejected by synthesis too.
    match RoadNetwork::from_transport(&[road(None, Some(5000.0))], &[], &[], -846.0) {
        Err(RoadNetworkError::PathElevationOutOfRange {
            mode: "road",
            path: 0,
            z,
        }) => assert_eq!(z, 5000.0),
        other => panic!("expected PathElevationOutOfRange for road, got {other:?}"),
    }
    match RoadNetwork::from_transport(&[road(None, None)], &[], &[], 5000.0) {
        Err(RoadNetworkError::PathElevationOutOfRange {
            mode: "road",
            path: 0,
            z,
        }) => assert_eq!(z, 5000.0),
        other => panic!("expected PathElevationOutOfRange for road default, got {other:?}"),
    }
    match RoadNetwork::from_transport(
        &[road(None, Some(-4096.0))],
        &[rail(None, Some(-4097.0))],
        &[],
        -846.0,
    ) {
        Err(RoadNetworkError::PathElevationOutOfRange {
            mode: "rail",
            path: 0,
            z,
        }) => assert_eq!(z, -4097.0),
        other => panic!("expected PathElevationOutOfRange for rail, got {other:?}"),
    }
    // Duplicate order within one section is rejected by the shared order resolver.
    match RoadNetwork::from_transport(
        &[road(Some(3), None), road(Some(3), None)],
        &[],
        &[],
        -846.0,
    ) {
        Err(RoadNetworkError::DuplicateOrder {
            mode: "road",
            path: 1,
            order: 3,
        }) => {}
        other => panic!("expected DuplicateOrder for roads[1], got {other:?}"),
    }
}

#[test]
fn roads_only_plan_path_sets_match_pre_transport_golden_bytes() {
    ensure_game_data();
    let dir = single_city_mod(LEGACY_ROADS_ONLY_ROUTES);
    let region = only_region(dir.path());
    let plan = plan_region(dir.path(), &region).expect("legacy roads-only region plans");
    let region_raw = gunzip_state(&plan_entry(&plan, "region.state", None).data).unwrap();
    let city_raw = gunzip_state(&plan_entry(&plan, "city.egb", Some(CITY)).data).unwrap();
    assert_eq!(
        sha256_hex(&state_path_set_bytes(&region_raw)),
        LEGACY_ROADS_ONLY_PATH_SET_SHA256,
        "roads-only region EcoPathSet bytes must match pre-transport base efdd21df"
    );
    assert_eq!(
        sha256_hex(&state_path_set_bytes(&city_raw)),
        LEGACY_ROADS_ONLY_PATH_SET_SHA256,
        "roads-only city EcoPathSet bytes must match pre-transport base efdd21df"
    );
    // Legacy highway/connector authoring emits only the pinned highway entry id.
    let region_paths = region_path_set(&plan);
    assert!(!region_paths.paths.is_empty());
    assert!(
        path_entry_ids(&region_paths)
            .iter()
            .all(|&entry| entry == 0x017A_430A),
        "legacy roads-only paths use the highway entry id only: {:?}",
        path_entry_ids(&region_paths)
    );
}

#[test]
fn rail_and_water_border_endpoints_do_not_mark_a_road_component_external() {
    ensure_game_data();
    let routes = "[[roads]]\nid = \"spine\"\nclass = \"highway\"\npoints = [[-4096.0, 0.0], [4096.0, 0.0]]\n\n[[rail]]\nid = \"rail-edge\"\nclass = \"rail-a\"\npoints = [[-16000.0, 1000.0], [-1000.0, 1000.0]]\n\n[[waterways]]\nid = \"water-edge\"\nclass = \"water-a\"\npoints = [[1000.0, -1000.0], [16000.0, -1000.0]]\n";
    let dir = single_city_mod(routes);
    let region = only_region(dir.path());
    let roads = region.roads.as_ref().expect("transport network");
    assert_eq!(roads.roads.len(), 1);
    assert_eq!(roads.rail.len(), 1);
    assert_eq!(roads.waterways.len(), 1);
    assert!(
        roads.edge_markers.is_empty(),
        "rail/water endpoints never derive road edge markers"
    );
    assert!(!roads.connectivity.city_reaches_external(CITY));
    assert!(!roads.connectivity.components()[0].has_external);
    let plan = plan_region(dir.path(), &region).expect("rail/water border endpoints plan");
    let region_paths = region_path_set(&plan);
    assert_eq!(region_paths.paths.len(), 3);
}

#[test]
fn check_connectivity_rejects_a_portal_on_a_non_attachable_road() {
    let expected = ConnectivityExpectation {
        city_components: &[0],
        great_work_components: &[],
        city_reaches_external: &[false],
        great_work_reaches_external: &[],
    };
    let access = RoadNetwork::from_roads(
        &[RoadSpec {
            class: RoadClass::Access,
            points: vec![[-1000.0, 0.0], [1000.0, 0.0]],
            order: None,
            z_meters: None,
        }],
        -846.0,
    )
    .expect("access network");
    match access.check_connectivity([2048.0, 2048.0], &[[0.0, 0.0]], &[], &[], &expected) {
        Err(RoadNetworkError::PortalNotAttachable { city: 0 }) => {}
        other => panic!("expected PortalNotAttachable for access portal, got {other:?}"),
    }
    let highway = RoadNetwork::from_roads(
        &[RoadSpec {
            class: RoadClass::Highway,
            points: vec![[-1000.0, 0.0], [1000.0, 0.0]],
            order: None,
            z_meters: None,
        }],
        -846.0,
    )
    .expect("highway network");
    match highway.check_connectivity([2048.0, 2048.0], &[[0.0, 5.0]], &[], &[], &expected) {
        Err(RoadNetworkError::PortalOffRoad { city: 0, distance }) => {
            assert!((distance - 5.0).abs() < 1e-3, "distance {distance}");
        }
        other => panic!("expected PortalOffRoad for off-road highway portal, got {other:?}"),
    }
}

/// Resolve the local-only Confluence 81-path proposal path. An explicitly configured
/// A dry overpass with curved ramp arms plans without a planar vertex at the crossing: the
/// bridge deck spans the highway mid-segment, the highway keeps its own vertices, and the
/// ramps arrive as multi-vertex curves.
#[test]
fn dry_overpass_with_curved_ramps_keeps_the_highway_crossing_unwelded() {
    ensure_game_data();
    const OVERPASS_ROUTES: &str = r#"[[roads]]
id = "deck"
class = "bridge"
order = 0
zMeters = -842.0
points = [[-635.0, 0.0], [-565.0, 0.0]]

[[roads]]
id = "highway-spine"
class = "highway"
order = 1
zMeters = -850.0
points = [[-600.0, -4096.0], [-600.0, -250.0], [-600.0, 250.0], [-600.0, 4096.0]]

[[roads]]
id = "ramp-poznan-approach"
class = "ramp"
order = 2
zMeters = -850.0
points = [[-5000.0, 0.0], [-635.0, 0.0]]

[[roads]]
id = "ramp-poznan-merge"
class = "ramp"
order = 3
zMeters = -850.0
points = [[-565.0, 0.0], [-500.0, 0.0]]

[[roads]]
id = "ramp-poznan-arc-south"
class = "ramp"
order = 4
zMeters = -849.0
points = [[-500.0, 0.0], [-515.0, -60.0], [-545.0, -120.0], [-580.0, -190.0], [-600.0, -250.0]]

[[roads]]
id = "ramp-poznan-arc-north"
class = "ramp"
order = 5
zMeters = -849.0
points = [[-500.0, 0.0], [-515.0, 60.0], [-545.0, 120.0], [-580.0, 190.0], [-600.0, 250.0]]

[[roads]]
id = "city-spur-poznan"
class = "city-spur"
order = 6
zMeters = -850.0
points = [[-5000.0, 0.0], [-3000.0, 0.0]]

[[portals]]
city = "solo"
xMeters = -5000.0
yMeters = 0.0
"#;
    let dir = single_city_mod(OVERPASS_ROUTES);
    let region = only_region(dir.path());
    let network = region.roads.as_ref().expect("overpass transport network");
    assert_eq!(network.roads.len(), 7);
    let plan = plan_region(dir.path(), &region).expect("dry overpass region plans");
    let paths = region_path_set(&plan);
    let mut bridge_points = Vec::new();
    let mut curved_ramps = 0_usize;
    let mut highway_points = Vec::new();
    let entry_ids = path_entry_ids(&paths);
    for (slot, path) in paths.paths.iter().enumerate() {
        let entry_id = entry_ids[slot];
        let mut points = Vec::new();
        for segment in path.start_segment..=path.end_segment {
            let segment = &paths.segments[segment as usize];
            for index in segment.start_point..=segment.end_point {
                points.push(paths.points[index as usize]);
            }
        }
        match entry_id {
            0x4CB8_F48E => bridge_points = points,
            0x5203_387D => {
                if points.len() >= 5 {
                    curved_ramps += 1;
                }
            }
            0x017A_430A => highway_points.extend(points),
            _ => {}
        }
    }
    assert_eq!(bridge_points.len(), 2, "bridge deck is one straight span");
    assert!((bridge_points[0][2] - -842.0).abs() < 0.01);
    assert!((bridge_points[1][2] - -842.0).abs() < 0.01);
    assert!(curved_ramps >= 2, "both ramp arcs keep multiple vertices");
    for point in highway_points.iter().chain(bridge_points.iter()) {
        assert!(
            (point[0] - -600.0).abs() > 0.01 || (point[1] - 0.0).abs() > 0.01,
            "the crossing must not become a shared planar vertex: {point:?}"
        );
    }
    assert!(
        highway_points.iter().any(|p| (p[1] - -250.0).abs() < 0.01)
            && highway_points.iter().any(|p| (p[1] - 250.0).abs() < 0.01),
        "highway keeps H1/H2 attach vertices"
    );
}

/// Resolve the local-only Confluence 81-path proposal path. An explicitly configured
/// `SIMODER_CONFLUENCE_TRANSPORT_TOML` must exist (a missing file is an error, never a silent
/// skip); the ignored local default is optional so clean clones/CI skip the local-only
/// test, while the committed synthetic 81-path EP1 test covers the same 81-path interaction.
fn resolve_confluence_transport_proposal(
    env_value: Option<std::ffi::OsString>,
    default: &std::path::Path,
) -> Result<Option<std::path::PathBuf>, String> {
    if let Some(value) = env_value {
        let path = std::path::PathBuf::from(value);
        if path.is_file() {
            return Ok(Some(path));
        }
        return Err(format!(
            "SIMODER_CONFLUENCE_TRANSPORT_TOML points to a missing file: {}",
            path.display()
        ));
    }
    Ok(default.is_file().then(|| default.to_path_buf()))
}

fn confluence_transport_proposal() -> Option<std::path::PathBuf> {
    // Optional local-only proposal: never committed; clean clones/CI skip when absent.
    let default = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target/local-only/confluence-routes-full.proposed.toml");
    resolve_confluence_transport_proposal(
        std::env::var_os("SIMODER_CONFLUENCE_TRANSPORT_TOML"),
        &default,
    )
    .unwrap_or_else(|message| panic!("{message}"))
}

#[test]
fn configured_confluence_transport_path_must_exist() {
    let missing = std::env::temp_dir().join("simoder-missing-confluence-routes.toml");
    let error = resolve_confluence_transport_proposal(
        Some(missing.clone().into_os_string()),
        std::path::Path::new("unused-default.toml"),
    )
    .expect_err("configured missing proposal must fail");
    assert!(
        error.contains("SIMODER_CONFLUENCE_TRANSPORT_TOML"),
        "{error}"
    );
    assert!(error.contains("missing file"), "{error}");
    assert!(error.contains(&missing.display().to_string()), "{error}");
    // Absent env and absent ignored default is the documented CI/local skip.
    assert_eq!(
        resolve_confluence_transport_proposal(None, std::path::Path::new("absent.toml")),
        Ok(None)
    );
}

#[test]
fn confluence_transport_proposal_validates_and_plans_when_available() {
    let Some(proposal) = confluence_transport_proposal() else {
        eprintln!(
            "skipping local-only Confluence transport proposal test: no local proposal TOML (set SIMODER_CONFLUENCE_TRANSPORT_TOML; not counted as CI coverage)"
        );
        return;
    };
    ensure_game_data();
    let routes = std::fs::read_to_string(&proposal).expect("read proposal TOML");
    let cities = [
        ("city-1026", 2048, -1536.0, 2560.0),
        ("city-1027", 2048, 1024.0, 760.0),
        ("city-1028", 2048, 2550.0, -1856.0),
        ("city-1029", 2048, 0.0, -2584.0),
        ("city-1030", 2048, -2560.0, -1656.0),
    ];
    let works = [("gw1", 2684.0, 2773.0, 1024.0, 1024.0)];
    let dir = write_transport_mod("confluence", 8192, &cities, &works, &routes);
    let region = only_region(dir.path());
    let roads = region.roads.as_ref().expect("Confluence transport network");
    assert_eq!(roads.roads.len(), 28);
    assert_eq!(roads.rail.len(), 36);
    assert_eq!(roads.waterways.len(), 17);
    let mut orders: Vec<u32> = roads
        .roads
        .iter()
        .map(|path| path.order.expect("all proposal paths declare order"))
        .collect();
    orders.extend(
        roads
            .rail
            .iter()
            .map(|path| path.order.expect("all proposal paths declare order")),
    );
    orders.extend(
        roads
            .waterways
            .iter()
            .map(|path| path.order.expect("all proposal paths declare order")),
    );
    orders.sort_unstable();
    assert_eq!(orders, (0..81).collect::<Vec<u32>>());

    let plan = plan_region(dir.path(), &region).expect("Confluence transport proposal plans");
    let region_paths = region_path_set(&plan);
    assert_eq!(region_paths.paths.len(), 81);
    assert_eq!(path_entry_ids(&region_paths)[0], 0x017A_430A);
    assert_eq!(path_entry_ids(&region_paths)[1], 0x5203_387D);
    assert_eq!(path_entry_ids(&region_paths)[15], 0x04F9_0CCD);
    assert_eq!(path_entry_ids(&region_paths)[32], 0x5509_DDA9);
    assert_eq!(path_entry_ids(&region_paths)[68], 0x173E_62C1);
    assert_eq!(path_entry_ids(&region_paths)[80], 0x173E_62C1);
    let mut histogram = std::collections::BTreeMap::new();
    for entry in path_entry_ids(&region_paths) {
        *histogram.entry(entry).or_insert(0_usize) += 1;
    }
    let expected = [
        (0x017A_430A_u32, 9_usize),
        (0x4CB8_F48E, 2),
        (0x5203_387D, 4),
        (0x173E_62C1, 8),
        (0x7BCA_0112, 3),
        (0x6F3F_4505, 1),
        (0xBFE0_1791, 1),
        (0x7B7A_0394, 11),
        (0x6F14_0E38, 12),
        (0xC24E_2FF4, 6),
        (0x5509_DDA9, 7),
        (0x04F9_0CCD, 10),
        (0xF2C4_6AA3, 4),
        (0xB6D3_0176, 3),
    ];
    assert_eq!(histogram, expected.into_iter().collect());
    // Retail road paths omit `zMeters` (default HIGHWAY_Z = -846).
    assert_eq!(path_z(&region_paths)[0], -846.0);
    assert_eq!(path_z(&region_paths)[1], -846.0);
    assert_eq!(path_z(&region_paths)[68], -846.0);

    // Every synthesized 2 km city carries the same 81 paths translated by -city centre.
    let city_paths_all: Vec<_> = cities
        .iter()
        .map(|&(name, _, x, y)| (name, x, y, city_path_set(&plan, name)))
        .collect();
    for (name, x, y, city_paths) in city_paths_all {
        assert_eq!(
            path_entry_ids(&city_paths),
            path_entry_ids(&region_paths),
            "{name}"
        );
        assert_eq!(city_paths.points.len(), region_paths.points.len(), "{name}");
        for (region_point, city_point) in region_paths.points.iter().zip(&city_paths.points) {
            assert_eq!(city_point[0], region_point[0] - x as f32, "{name}");
            assert_eq!(city_point[1], region_point[1] - y as f32, "{name}");
            assert_eq!(city_point[2], region_point[2], "{name}");
        }
    }
}
