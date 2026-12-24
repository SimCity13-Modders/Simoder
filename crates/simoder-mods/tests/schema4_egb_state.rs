#![forbid(unsafe_code)]

//! Full EcoGame state assembly for network-authored EGB tails:
//! byte-exact raw/gzip pins, header/`next_uid` wiring, determinism, connectivity cross-check
//! failures and facade input validation.

mod common;

use common::egb_fixtures::*;
use common::game_data::ensure_game_data;
use simoder_mods::schema4::{
    ConnectivitySummary, DepositLayerMasks, EgbError, REGION_STATE_ENVIRONMENT,
    RegionCityPlacement, RegionalEgbInput, RegionalPortal, RoadClass, RoadNetwork,
    RoadNetworkError, RoadSpec, StateEgbTail, StateMap, UnitOptions, UnitTable, build_regional_egb,
    city_state_maps, decode_pathset, decode_state_prefix, donor_city_zones_stock,
    donor_region_zones_stock, encode_city_state_with_tail, encode_region_state_with_tail,
    gunzip_state, gzip_state, region_state_maps, sha256_hex,
};

const REGION_ZONES_BYTES: usize = 21_404;
const CITY_ZONES_BYTES: usize = 26_012;
const REGION_SIDE_METERS: u32 = 32_768;

struct StatePin {
    raw_len: usize,
    raw_sha: &'static str,
    packed_len: usize,
    packed_sha: &'static str,
    unit_sha: &'static str,
}

const REGION_A_MIN_PIN: StatePin = StatePin {
    raw_len: 2_194_232,
    raw_sha: "05e007e7a257581f5f176e86785239d23c4460555d1970e31526740679f7f857",
    packed_len: 18_496,
    packed_sha: "5a66a27fceb9cb2a5d2d4afef99dcbe5e32d0dad295c7192117d200c4e212541",
    unit_sha: "fca8858bddd0461b3cb28050e8003c0470aa9146fe6032aaca65d6c479df5e21",
};
const REGION_A_FULL_PIN: StatePin = StatePin {
    raw_len: 2_223_356,
    raw_sha: "456405c2eae9d58eb3dc29a8d0559e294ce173349acaeaa547e097069274cbe0",
    packed_len: 21_735,
    packed_sha: "40ed81da8d5b341447fc855ad549ff7089774a5e9950434bf62a382840db2422",
    unit_sha: "60b323c9d9d899b8e1ce705373b1b2f7caaa97452880cb96c059ccc02023fa70",
};
const REGION_B_MIN_PIN: StatePin = StatePin {
    raw_len: 2_198_822,
    raw_sha: "63db9d832fa569890125ed48a4d9fdd66ad02ce865a1418eebbc076770d3932d",
    packed_len: 19_030,
    packed_sha: "2c37851197e5502129533781108e485eb92f6ae6fc55bdc3a484e4667ea7e23b",
    unit_sha: "cd164b8310cc35e1660a9be34254bcb1d09189a47afbb84f3b87a9bffdef9f74",
};
const CITY_A_FULL_0_PIN: StatePin = StatePin {
    raw_len: 34_685_476,
    raw_sha: "43c0d18d9070bf06035b7505c986955a329a99dae14921a030dacc7b7779bd9f",
    packed_len: 63_315,
    packed_sha: "f60c710df42bf82ec692fefe6c451ab11331b10b0f4f02be8fb3dbc7b4de3237",
    unit_sha: "ad39c93ee72c527a495711bbf7205a58a866a8b9be7f3ab7f63056b44105f8c1",
};
const CITY_B_FULL_0_PIN: StatePin = StatePin {
    raw_len: 34_690_640,
    raw_sha: "e7d891a7091af0721e724910309f211b6c8545b011723c135f3a97dbec993fa3",
    packed_len: 64_420,
    packed_sha: "9c400b3fa046285bd176528e578e7aeeb085f0089e1f350ef5124597f348e412",
    unit_sha: "ba37d6f69371a2afc3ea4f3f6332337818963f48c75a72d71c4fbe3bcb596f30",
};

fn check_region_state(
    tail: &StateEgbTail,
    maps: &[StateMap],
    pin: &StatePin,
    expected_units: u32,
) -> Vec<u8> {
    assert_eq!(tail.unit_count, expected_units);
    assert_eq!(sha256_hex(&tail.unit_table), pin.unit_sha);
    let table = UnitTable::parse(&tail.unit_table).unwrap();
    assert_eq!(table.units.len() as u32, expected_units);
    assert_eq!(table.next_uid(), tail.next_uid);
    let raw =
        encode_region_state_with_tail(REGION_SIDE_METERS, maps, &tail.unit_table, &tail.path_set)
            .unwrap();
    assert_eq!(raw.len(), pin.raw_len);
    assert_eq!(sha256_hex(&raw), pin.raw_sha);
    let packed = gzip_state(&raw);
    assert_eq!(packed.len(), pin.packed_len);
    assert_eq!(sha256_hex(&packed), pin.packed_sha);
    assert_eq!(gunzip_state(&packed).unwrap(), raw);
    assert_eq!(
        gzip_state(&raw),
        packed,
        "gzip writer must be deterministic"
    );
    let (header, decoded_maps, offset) = decode_state_prefix(&raw).unwrap();
    assert_eq!(header.environment, REGION_STATE_ENVIRONMENT);
    assert_eq!(header.next_uid, tail.next_uid);
    assert_eq!(decoded_maps.len(), 33);
    let tail_bytes = &raw[offset..];
    let units_len = tail.unit_table.len();
    let path_len = tail.path_set.len();
    assert_eq!(&tail_bytes[..units_len], &tail.unit_table[..]);
    assert_eq!(
        &tail_bytes[units_len..units_len + path_len],
        &tail.path_set[..]
    );
    let zones = &tail_bytes[units_len + path_len..];
    assert_eq!(zones.len(), REGION_ZONES_BYTES);
    assert!(
        zones.ends_with(&donor_region_zones_stock().expect("region zones stock")),
        "region zones header/rows must end with the donor stock tail"
    );
    assert!(decode_pathset(&tail.path_set).is_ok());
    raw
}

fn check_city_state(
    city_index: usize,
    tail: &StateEgbTail,
    maps: &[StateMap],
    pin: &StatePin,
    expected_units: u32,
) {
    assert_eq!(tail.unit_count, expected_units);
    assert_eq!(sha256_hex(&tail.unit_table), pin.unit_sha);
    let table = UnitTable::parse(&tail.unit_table).unwrap();
    assert_eq!(table.units.len() as u32, expected_units);
    assert_eq!(table.next_uid(), tail.next_uid);
    let environment = CITY_UID_BASE + city_index as u32;
    let raw =
        encode_city_state_with_tail(maps, environment, &tail.unit_table, &tail.path_set).unwrap();
    assert_eq!(raw.len(), pin.raw_len);
    assert_eq!(sha256_hex(&raw), pin.raw_sha);
    let packed = gzip_state(&raw);
    assert_eq!(packed.len(), pin.packed_len);
    assert_eq!(sha256_hex(&packed), pin.packed_sha);
    assert_eq!(gunzip_state(&packed).unwrap(), raw);
    let (header, decoded_maps, offset) = decode_state_prefix(&raw).unwrap();
    assert_eq!(header.environment, environment);
    assert_eq!(header.next_uid, tail.next_uid);
    assert_eq!(decoded_maps.len(), 33);
    let tail_bytes = &raw[offset..];
    let units_len = tail.unit_table.len();
    let path_len = tail.path_set.len();
    assert_eq!(&tail_bytes[..units_len], &tail.unit_table[..]);
    assert_eq!(
        &tail_bytes[units_len..units_len + path_len],
        &tail.path_set[..]
    );
    let zones = &tail_bytes[units_len + path_len..];
    assert_eq!(zones.len(), CITY_ZONES_BYTES);
    assert!(
        zones.ends_with(&donor_city_zones_stock().expect("city zones stock")),
        "city zones header/rows must end with the donor stock tail"
    );
    assert!(decode_pathset(&tail.path_set).is_ok());
}

#[test]
fn fixture_state_assembly_pins_and_determinism() {
    let real = ensure_game_data();
    let a_min = build_regional_egb(&fixture_a(UnitOptions::minimal())).unwrap();
    assert_eq!(
        a_min,
        build_regional_egb(&fixture_a(UnitOptions::minimal())).unwrap(),
        "deterministic A-min"
    );
    let a_full = build_regional_egb(&fixture_a(UnitOptions::full())).unwrap();
    assert_eq!(
        a_full,
        build_regional_egb(&fixture_a(UnitOptions::full())).unwrap(),
        "deterministic A-full"
    );
    let b_min = build_regional_egb(&fixture_b(UnitOptions::minimal())).unwrap();
    assert_eq!(
        b_min,
        build_regional_egb(&fixture_b(UnitOptions::minimal())).unwrap(),
        "deterministic B-min"
    );
    let b_full = build_regional_egb(&fixture_b(UnitOptions::full())).unwrap();
    assert_eq!(
        b_full,
        build_regional_egb(&fixture_b(UnitOptions::full())).unwrap(),
        "deterministic B-full"
    );
    // Tier options never change the path sets.
    assert_eq!(a_min.region.path_set, a_full.region.path_set);
    for city_index in 0..6 {
        let a_min_tail = a_min.cities[city_index].as_ref().expect("A-min city tail");
        let a_full_tail = a_full.cities[city_index]
            .as_ref()
            .expect("A-full city tail");
        let b_min_tail = b_min.cities[city_index].as_ref().expect("B-min city tail");
        let b_full_tail = b_full.cities[city_index]
            .as_ref()
            .expect("B-full city tail");
        assert_eq!(a_min_tail.path_set, a_full_tail.path_set);
        assert_eq!(b_min_tail.path_set, b_full_tail.path_set);
    }
    if !real {
        // The byte pins below include the installed EP1 Caspiar unit records. A clean checkout
        // without installed game data uses authored synthetic templates, so verify the
        // structural/deterministic contract instead of EA-derived state SHA-256 values.
        eprintln!(
            "skipping EA-template state SHA-256 pins: installed SimCity game data unavailable"
        );
        assert_eq!(a_min.region.unit_count, 24);
        assert_eq!(a_full.region.unit_count, 30);
        assert_eq!(a_min.region.next_uid, 0x534D_0018);
        assert_eq!(a_full.region.next_uid, 0x534D_001E);
        assert_eq!(b_min.region.next_uid, 0x534D_001B);
        assert_eq!(a_min.cities[0].as_ref().unwrap().unit_count, 20);
        assert_eq!(a_full.cities[0].as_ref().unwrap().unit_count, 32);
        assert_eq!(a_full.cities[0].as_ref().unwrap().next_uid, 0x534D_0020);
        return;
    }
    let region_maps = region_state_maps();
    let a_min_region_raw = check_region_state(&a_min.region, &region_maps, &REGION_A_MIN_PIN, 24);
    assert_eq!(a_min.region.next_uid, 0x534D_0018);
    let a_full_region_raw =
        check_region_state(&a_full.region, &region_maps, &REGION_A_FULL_PIN, 30);
    assert_eq!(a_full.region.next_uid, 0x534D_001E);
    assert_ne!(a_min_region_raw, a_full_region_raw);
    let b_min_region_raw = check_region_state(&b_min.region, &region_maps, &REGION_B_MIN_PIN, 27);
    assert_eq!(b_min.region.next_uid, 0x534D_001B);
    // Fixture B full has no pair markers: its region state equals the minimal region state.
    assert_eq!(b_full.region.unit_table, b_min.region.unit_table);
    assert_eq!(b_full.region.next_uid, b_min.region.next_uid);
    assert_eq!(
        encode_region_state_with_tail(
            REGION_SIDE_METERS,
            &region_maps,
            &b_full.region.unit_table,
            &b_full.region.path_set
        )
        .unwrap(),
        b_min_region_raw
    );
    let city_maps = city_state_maps(512, &DepositLayerMasks::empty()).unwrap();
    let a0 = a_full.cities[0].as_ref().expect("A-full city 0 tail");
    assert_eq!(a0.next_uid, 0x534D_0020);
    check_city_state(0, a0, &city_maps, &CITY_A_FULL_0_PIN, 32);
    let b0 = b_full.cities[0].as_ref().expect("B-full city 0 tail");
    assert_eq!(b0.next_uid, 0x534D_0024);
    check_city_state(0, b0, &city_maps, &CITY_B_FULL_0_PIN, 36);
}

#[test]
fn connectivity_cross_check_rejects_missing_junctions_and_off_road_portals() {
    // Fixture A: omit the explicit vertex where the B crossbar meets the B spine. The weld-only
    // graph detaches GW0 from cluster B; the check names the disagreeing Great Work.
    let mut missing_junction = fixture_a(UnitOptions::minimal());
    missing_junction.roads[1].points = vec![[6144.0, 0.0], [6144.0, 12288.0], [6144.0, 16384.0]];
    let error = build_regional_egb(&missing_junction).unwrap_err();
    match error {
        EgbError::RoadNetwork(RoadNetworkError::ConnectivityMismatch { detail }) => {
            assert!(detail.contains("Great Work 0"), "detail: {detail}");
            assert!(detail.contains("component 1"), "detail: {detail}");
        }
        other => panic!("unexpected error: {other:?}"),
    }
    // Fixture B: detach the T2 spur from the north spine; the city partition disagrees.
    let mut detached_spur = fixture_b(UnitOptions::minimal());
    detached_spur.roads[6].points = vec![[2048.0, 8192.0], [2048.0, 12288.0]];
    let error = build_regional_egb(&detached_spur).unwrap_err();
    match error {
        EgbError::RoadNetwork(RoadNetworkError::ConnectivityMismatch { detail }) => {
            assert!(detail.contains("city 1"), "detail: {detail}");
        }
        other => panic!("unexpected error: {other:?}"),
    }
    // External-flag disagreements are reported per city and per Great Work.
    let mut external_city = fixture_a(UnitOptions::minimal());
    external_city.connectivity.city_reaches_external[0] = false;
    match build_regional_egb(&external_city).unwrap_err() {
        EgbError::RoadNetwork(RoadNetworkError::ConnectivityMismatch { detail }) => {
            assert!(
                detail.contains("city 0 reaches external"),
                "detail: {detail}"
            );
        }
        other => panic!("unexpected error: {other:?}"),
    }
    let mut external_work = fixture_a(UnitOptions::minimal());
    external_work.connectivity.great_work_reaches_external[1] = false;
    match build_regional_egb(&external_work).unwrap_err() {
        EgbError::RoadNetwork(RoadNetworkError::ConnectivityMismatch { detail }) => {
            assert!(
                detail.contains("Great Work 1 reaches external"),
                "detail: {detail}"
            );
        }
        other => panic!("unexpected error: {other:?}"),
    }
    // A portal displaced 5 m from the road is rejected with its distance.
    let mut off_road = fixture_a(UnitOptions::minimal());
    off_road.portals[4].x_meters += 5.0;
    match build_regional_egb(&off_road).unwrap_err() {
        EgbError::RoadNetwork(RoadNetworkError::PortalOffRoad { city, distance }) => {
            assert_eq!(city, 4);
            assert!((distance - 5.0).abs() < 1e-3, "distance {distance}");
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn connectivity_cross_check_accepts_relabelled_and_cityless_great_work_components() {
    // Relabelled partition: RegionConnectivity labels are arbitrary; the same Fixture A partition
    // with A=2, B=0, C=1 must produce the same minimal unit tables and city tails.
    let original = build_regional_egb(&fixture_a(UnitOptions::minimal())).unwrap();
    let mut relabelled = fixture_a(UnitOptions::minimal());
    relabelled.connectivity.city_components = vec![2, 2, 0, 0, 1, 1];
    relabelled.connectivity.great_work_components = vec![Some(0), Some(1)];
    let output = build_regional_egb(&relabelled).unwrap();
    assert_eq!(output.region.unit_table, original.region.unit_table);
    assert_eq!(output.region.next_uid, original.region.next_uid);
    for city_index in 0..6 {
        let tail = output.cities[city_index]
            .as_ref()
            .expect("relabelled city tail");
        let original_tail = original.cities[city_index]
            .as_ref()
            .expect("original city tail");
        assert_eq!(tail.unit_table, original_tail.unit_table);
    }
    // Great Work in a city-less component: omitting the B-spine junction detaches the crossbar
    // (and GW0) into its own component 3 in RegionConnectivity; external = false there.
    let mut cityless = fixture_a(UnitOptions::minimal());
    cityless.roads[1].points = vec![[6144.0, 0.0], [6144.0, 12288.0], [6144.0, 16384.0]];
    cityless.connectivity.great_work_components = vec![Some(3), Some(2)];
    cityless.connectivity.great_work_reaches_external = vec![false, true];
    let output = build_regional_egb(&cityless).unwrap();
    let table = UnitTable::parse(&output.region.unit_table).unwrap();
    // 6 anchors + 2 GW sites + 4 GW aux + 12 plot aux = 24 units.
    assert_eq!(table.units.len(), 24);
    assert_eq!(table.next_uid(), 0x534D_0018);
    assert_eq!(
        table.units.iter().map(|unit| unit.id).collect::<Vec<_>>(),
        vec![
            0x8C9C_3F0F,
            0x8C9C_3F0F,
            0x8C9C_3F0F,
            0x8C9C_3F0F,
            0x8C9C_3F0F,
            0x8C9C_3F0F,
            0x0EAA_3965,
            0xDA9F_C2BA,
            0xDA9F_C2BA,
            0x0EAA_3965,
            0xDA9F_C2BA,
            0xDA9F_C2BA,
            0x752D_7FDD,
            0x133D_5E11,
            0x752D_7FDD,
            0x133D_5E11,
            0x752D_7FDD,
            0x133D_5E11,
            0x752D_7FDD,
            0x133D_5E11,
            0x752D_7FDD,
            0x133D_5E11,
            0x752D_7FDD,
            0x133D_5E11,
        ]
    );
    // A1/A2 and B1/B2 now have no Great Work in their component; C1/C2 keep GW1.
    // Slots: anchors 0..5, GW0 (6,7,8), GW1 (9,10,11), plot aux 12..23.
    assert_eq!(table.units[0].connections, vec![12, 13]);
    assert_eq!(table.units[1].connections, vec![14, 15]);
    assert_eq!(table.units[2].connections, vec![16, 17]);
    assert_eq!(table.units[3].connections, vec![18, 19]);
    assert_eq!(table.units[4].connections, vec![9, 10, 11, 20, 21]);
    assert_eq!(table.units[5].connections, vec![9, 10, 11, 22, 23]);
    // GW0 (slot 6) has no anchors in its component: [DA9a, DA9b]; DA9 conns are [GW].
    assert_eq!(table.units[6].connections, vec![7, 8]);
    assert_eq!(table.units[7].connections, vec![6]);
    assert_eq!(table.units[8].connections, vec![6]);
    assert_eq!(table.units[9].connections, vec![10, 4, 11, 5]);
    assert_eq!(table.units[10].connections, vec![4, 9]);
    assert_eq!(table.units[11].connections, vec![5, 9]);
    for (city_index, slots) in [
        (0usize, 12usize),
        (1, 14),
        (2, 16),
        (3, 18),
        (4, 20),
        (5, 22),
    ] {
        assert_eq!(table.units[slots].connections, vec![city_index as u32]);
        assert_eq!(table.units[slots + 1].connections, vec![city_index as u32]);
    }
    // B1's component has no attached Great Work: no 8C214A11 link and empty proxy connections.
    let b1 =
        UnitTable::parse(&output.cities[2].as_ref().expect("B1 city tail").unit_table).unwrap();
    assert_eq!(b1.units.len(), 20);
    assert!(b1.units.iter().all(|unit| unit.id != 0x8C21_4A11));
    assert!(b1.units[8].connections.is_empty());
    assert!(b1.units[9].connections.is_empty());
    assert_eq!(b1.units[8].site_uid(), Some(CITY_UID_BASE + 6));
    assert_eq!(b1.units[9].site_uid(), Some(CITY_UID_BASE + 7));
}

#[test]
fn facade_rejects_invalid_inputs() {
    let base = fixture_a(UnitOptions::minimal());
    // Portal bindings: last city's portal removed -> MissingPortal; duplicate -> DuplicatePortal;
    // out-of-range city index -> PortalCityOutOfRange.
    let mut missing_last = base.clone();
    missing_last.portals.pop();
    assert!(matches!(
        build_regional_egb(&missing_last),
        Err(EgbError::MissingPortal { city: 5 })
    ));
    let mut missing_middle = base.clone();
    missing_middle
        .portals
        .retain(|portal| portal.city_index != 3);
    assert!(matches!(
        build_regional_egb(&missing_middle),
        Err(EgbError::MissingPortal { city: 3 })
    ));
    let mut duplicate = base.clone();
    duplicate.portals[1].city_index = 0;
    assert!(matches!(
        build_regional_egb(&duplicate),
        Err(EgbError::DuplicatePortal { city: 0 })
    ));
    let mut out_of_range = base.clone();
    out_of_range.portals[0].city_index = 6;
    assert!(matches!(
        build_regional_egb(&out_of_range),
        Err(EgbError::PortalCityOutOfRange {
            city_index: 6,
            cities: 6
        })
    ));
    // Connectivity summary lengths.
    let mut short_city_external = base.clone();
    short_city_external.connectivity.city_reaches_external.pop();
    assert!(matches!(
        build_regional_egb(&short_city_external),
        Err(EgbError::ConnectivityLength {
            field: "city_reaches_external",
            expected: 6,
            actual: 5
        })
    ));
    let mut short_city_components = base.clone();
    short_city_components.connectivity.city_components.pop();
    assert!(matches!(
        build_regional_egb(&short_city_components),
        Err(EgbError::ConnectivityLength {
            field: "city_components",
            expected: 6,
            actual: 5
        })
    ));
    let mut short_work_components = base.clone();
    short_work_components
        .connectivity
        .great_work_components
        .pop();
    assert!(matches!(
        build_regional_egb(&short_work_components),
        Err(EgbError::ConnectivityLength {
            field: "great_work_components",
            expected: 2,
            actual: 1
        })
    ));
    let mut short_work_external = base.clone();
    short_work_external
        .connectivity
        .great_work_reaches_external
        .pop();
    assert!(matches!(
        build_regional_egb(&short_work_external),
        Err(EgbError::ConnectivityLength {
            field: "great_work_reaches_external",
            expected: 2,
            actual: 1
        })
    ));
    // Coordinates and extents.
    let mut nan_city = base.clone();
    nan_city.cities[0].x_meters = f32::NAN;
    assert!(matches!(
        build_regional_egb(&nan_city),
        Err(EgbError::NonFiniteCity { city: 0 })
    ));
    // City box half extents: finite, positive and larger than the 80 m marker inset.
    let mut zero_box = base.clone();
    zero_box.cities[0].box_half_meters = [0.0, 4096.0];
    assert!(matches!(
        build_regional_egb(&zero_box),
        Err(EgbError::BadCityBox { city: 0, .. })
    ));
    let mut nan_box = base.clone();
    nan_box.cities[1].box_half_meters = [4096.0, f32::NAN];
    assert!(matches!(
        build_regional_egb(&nan_box),
        Err(EgbError::BadCityBox { city: 1, .. })
    ));
    let mut tiny_box = base.clone();
    tiny_box.cities[2].box_half_meters = [40.0, 40.0];
    assert!(matches!(
        build_regional_egb(&tiny_box),
        Err(EgbError::BadCityBox { city: 2, .. })
    ));
    let mut inf_work = base.clone();
    inf_work.great_works[0].y_meters = f32::INFINITY;
    assert!(matches!(
        build_regional_egb(&inf_work),
        Err(EgbError::NonFiniteGreatWork { index: 0 })
    ));
    let mut nan_portal = base.clone();
    nan_portal.portals[0].y_meters = f64::NAN;
    assert!(matches!(
        build_regional_egb(&nan_portal),
        Err(EgbError::NonFinitePortal { city: 0 })
    ));
    let mut nan_marker = base.clone();
    nan_marker.edge_markers[2].x_meters = f64::NAN;
    assert!(matches!(
        build_regional_egb(&nan_marker),
        Err(EgbError::NonFiniteEdgeMarker { index: 2 })
    ));
    let mut zero_extent = base.clone();
    zero_extent.region_extent = [0.0, 32768.0];
    assert!(matches!(
        build_regional_egb(&zero_extent),
        Err(EgbError::BadRegionExtent(_))
    ));
    let mut nan_extent = base.clone();
    nan_extent.region_extent = [32768.0, f64::NAN];
    assert!(matches!(
        build_regional_egb(&nan_extent),
        Err(EgbError::BadRegionExtent(_))
    ));
    // Road errors propagate from the network builder.
    let mut no_roads = base.clone();
    no_roads.roads.clear();
    assert!(matches!(
        build_regional_egb(&no_roads),
        Err(EgbError::RoadNetwork(RoadNetworkError::NoRoads))
    ));
    // A road network that never reaches the city box border yields no edge marker -> fail closed.
    let short_road = RegionalEgbInput {
        region_extent: [8192.0, 8192.0],
        cities: vec![RegionCityPlacement {
            uid: CITY_UID_BASE,
            x_meters: 0.0,
            y_meters: 0.0,
            anchor_z: Z,
            box_half_meters: [4096.0, 4096.0],
            deposit_ratings: None,
        }],
        great_works: Vec::new(),
        roads: vec![RoadSpec {
            class: RoadClass::Highway,
            points: vec![[2048.0, -100.0], [2048.0, 100.0]],
            order: None,
            z_meters: None,
        }],
        portals: vec![RegionalPortal {
            city_index: 0,
            x_meters: 2048.0,
            y_meters: 0.0,
        }],
        edge_markers: Vec::new(),
        connectivity: ConnectivitySummary {
            city_components: vec![0],
            great_work_components: Vec::new(),
            city_reaches_external: vec![false],
            great_work_reaches_external: Vec::new(),
        },
        options: UnitOptions::minimal(),
        road_elevation: Z,
        internal_unit_uid_base: None,
        rail: Vec::new(),
        waterways: Vec::new(),
    };
    assert!(matches!(
        build_regional_egb(&short_road),
        Err(EgbError::MissingEdgeMarker { city: 0 })
    ));
}

#[test]
fn four_km_city_with_road_to_its_own_border_builds_egb() {
    ensure_game_data();
    // Edge-marker probe: a 4 km city at the origin of a 32 km region, with a road ending at the
    // city's own border (y = +-2048). The edge-marker walk must be bounded by the city's box half
    // [2048, 2048], not by the 8 km donor constant, and must not require a road to the region
    // border. The EGB layer must still build without a false MissingEdgeMarker error for any city
    // width.
    let four_km = RegionalEgbInput {
        region_extent: [32_768.0, 32_768.0],
        cities: vec![RegionCityPlacement {
            uid: CITY_UID_BASE,
            x_meters: 0.0,
            y_meters: 0.0,
            anchor_z: Z,
            box_half_meters: [2048.0, 2048.0],
            deposit_ratings: None,
        }],
        great_works: Vec::new(),
        roads: vec![RoadSpec {
            class: RoadClass::Highway,
            points: vec![[0.0, -2048.0], [0.0, 2048.0]],
            order: None,
            z_meters: None,
        }],
        portals: vec![RegionalPortal {
            city_index: 0,
            x_meters: 0.0,
            y_meters: 0.0,
        }],
        edge_markers: Vec::new(),
        connectivity: ConnectivitySummary {
            city_components: vec![0],
            great_work_components: Vec::new(),
            city_reaches_external: vec![false],
            great_work_reaches_external: Vec::new(),
        },
        options: UnitOptions::minimal(),
        road_elevation: Z,
        internal_unit_uid_base: None,
        rail: Vec::new(),
        waterways: Vec::new(),
    };
    let output = build_regional_egb(&four_km).expect("4 km authored city + roads builds EGB");
    // Region tail: one plot anchor + two plot auxiliaries, authored path set with the two-point
    // road. The anchor uses the input's city-origin terrain (Z here).
    let region_units = UnitTable::parse(&output.region.unit_table).unwrap();
    assert_eq!(region_units.units.len(), 3);
    assert_eq!(region_units.units[0].id, 0x8C9C_3F0F);
    assert_eq!(region_units.units[0].uid, CITY_UID_BASE);
    assert_eq!(region_units.units[0].site_uid(), None);
    assert_eq!(region_units.units[0].position, [0.0, 0.0, Z]);
    assert_eq!(region_units.units[0].connections, vec![1, 2]);
    assert_eq!(region_units.units[1].id, 0x752D_7FDD);
    assert_eq!(region_units.units[2].id, 0x133D_5E11);
    assert_eq!(region_units.units[1].position, [0.0, -4000.0, Z + 800.0]);
    assert_eq!(region_units.units[2].position, [0.0, 4000.0, Z + 800.0]);
    assert_eq!(region_units.units[1].connections, vec![0]);
    assert_eq!(region_units.units[2].connections, vec![0]);
    let region_path = decode_pathset(&output.region.path_set).unwrap();
    assert_eq!(region_path.paths.len(), 1);
    assert_eq!(
        region_path.points,
        vec![[0.0, -2048.0, Z], [0.0, 2048.0, Z]]
    );
    // City tail: the marker is 80 m inside the 4 km border at (0, -1968), rotation -I; the hub
    // binds the city's own uid because the city is alone in its road component.
    let city_tail = output.cities[0].as_ref().expect("synthesized city tail");
    let city_units = UnitTable::parse(&city_tail.unit_table).unwrap();
    assert_eq!(city_units.units.len(), 13);
    let hub = &city_units.units[7];
    assert_eq!(hub.id, 0x4109_A3CD);
    assert_eq!(hub.site_uid(), Some(CITY_UID_BASE));
    let marker = city_units
        .units
        .iter()
        .find(|unit| unit.id == 0x22DD_0345)
        .expect("edge-marker unit");
    assert_eq!(marker.position, [0.0, -1968.0, Z]);
    assert_eq!(
        marker.rotation,
        [-1.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 1.0]
    );
    // City unit map coordinates normalize by the city's own half extent (2048), not the 8 km 4096.
    assert_eq!(marker.map_x, 0.5);
    assert_eq!(marker.map_y, (-1968.0 + 2048.0) / 4096.0);
    let city_path = decode_pathset(&city_tail.path_set).unwrap();
    assert_eq!(city_path.points, region_path.points);
}

#[test]
fn synthesized_short_road_fails_closed_but_region_path_set_keeps_the_roads() {
    ensure_game_data();
    // A synthesized city whose portal road never reaches its box border passes format
    // validation but fails EGB synthesis with MissingEdgeMarker; the region path set itself is
    // independent of the per-city marker requirement and still contains the authored roads.
    let input = RegionalEgbInput {
        region_extent: [32_768.0, 32_768.0],
        cities: vec![RegionCityPlacement {
            uid: CITY_UID_BASE,
            x_meters: 0.0,
            y_meters: 0.0,
            anchor_z: Z,
            box_half_meters: [4096.0, 4096.0],
            deposit_ratings: None,
        }],
        great_works: Vec::new(),
        roads: vec![RoadSpec {
            class: RoadClass::Highway,
            points: vec![[0.0, -1000.0], [0.0, 1000.0]],
            order: None,
            z_meters: None,
        }],
        portals: vec![RegionalPortal {
            city_index: 0,
            x_meters: 0.0,
            y_meters: 0.0,
        }],
        edge_markers: Vec::new(),
        connectivity: ConnectivitySummary {
            city_components: vec![0],
            great_work_components: Vec::new(),
            city_reaches_external: vec![false],
            great_work_reaches_external: Vec::new(),
        },
        options: UnitOptions::minimal(),
        road_elevation: Z,
        internal_unit_uid_base: None,
        rail: Vec::new(),
        waterways: Vec::new(),
    };
    let error = build_regional_egb(&input).expect_err("short synthesized road fails closed");
    assert!(matches!(&error, EgbError::MissingEdgeMarker { city: 0 }));
    assert!(
        error
            .to_string()
            .contains("does not reach the city box border"),
        "clear failure message: {error}"
    );
    let network = RoadNetwork::from_roads(&input.roads, Z).unwrap();
    let region_path = decode_pathset(&network.region_path_set().unwrap()).unwrap();
    assert_eq!(
        region_path.points,
        vec![[0.0, -1000.0, Z], [0.0, 1000.0, Z]],
        "region path set keeps the roads even though the synthesized city marker is missing"
    );
}
