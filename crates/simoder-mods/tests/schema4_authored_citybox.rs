#![forbid(unsafe_code)]

//! CityBox contract for synthesized city states.
//!
//! Region-view city items are created from one CityBox (`0xEAD38A03`) per region city in every
//! synthesized city-state tail, at `(other - own)` in city-local metres with the city's allocated
//! uid in both the record uid and the `0x29BFE583` site bin. Authored `city.egb` files are not a
//! Schema 4 input: the validator rejects them with `disallowed-egb`.

mod common;

use common::game_data::ensure_game_data;
use common::schema4::{write, write_complete_mod};
use simoder_mods::schema4::{
    CITY_BOX_ID, CityUnitInputs, IDENTITY_ROTATION, RegionCityPlacement, UnitGraphInput,
    UnitOptions, UnitPlanError, city_box_records, city_unit_table, load_region_mod, map_xy,
};

const Z: f32 = -846.0;

fn placements() -> Vec<RegionCityPlacement> {
    [
        ("mid-a", -2048.0_f32, -2048.0_f32, 2048.0_f32, 2048.0_f32),
        ("mid-b", 2048.0, -2048.0, 2048.0, 2048.0),
        ("mid-c", -2048.0, 2048.0, 2048.0, 2048.0),
        ("small-a", 1024.0, 1024.0, 1024.0, 1024.0),
        ("small-b", 3072.0, 1024.0, 1024.0, 1024.0),
    ]
    .into_iter()
    .enumerate()
    .map(
        |(index, (_name, x, y, half_x, half_y))| RegionCityPlacement {
            uid: 0x534D_0000 + index as u32,
            x_meters: x,
            y_meters: y,
            anchor_z: Z,
            box_half_meters: [half_x, half_y],
            deposit_ratings: None,
        },
    )
    .collect()
}

#[test]
fn city_box_records_place_one_box_per_city_with_bound_uid_and_relative_position() {
    ensure_game_data();
    let cities = placements();
    let own_index = 1;
    let own = cities[own_index];
    let records = city_box_records(&cities, own_index, Z).expect("city boxes");
    assert_eq!(records.len(), cities.len(), "one CityBox per region city");
    for (record, city) in records.iter().zip(&cities) {
        assert_eq!(record.id, CITY_BOX_ID);
        assert_eq!(record.uid, city.uid);
        assert_eq!(record.site_uid(), Some(city.uid));
        let expected = [
            city.x_meters - own.x_meters,
            city.y_meters - own.y_meters,
            Z,
        ];
        assert_eq!(record.position, expected, "position is other - own");
        let expected_map = map_xy(expected, own.box_half_meters[0]);
        assert_eq!(
            record.map_x, expected_map[0],
            "map X normalizes by own half"
        );
        assert_eq!(
            record.map_y, expected_map[1],
            "map Y normalizes by own half"
        );
    }
}

#[test]
fn single_city_gets_its_own_city_box_at_the_origin() {
    ensure_game_data();
    let one = [RegionCityPlacement {
        uid: 0x534D_0007,
        x_meters: 1024.0,
        y_meters: 1024.0,
        anchor_z: Z,
        box_half_meters: [1024.0, 1024.0],
        deposit_ratings: None,
    }];
    let records = city_box_records(&one, 0, Z).expect("city box");
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].site_uid(), Some(0x534D_0007));
    assert_eq!(records[0].uid, 0x534D_0007);
    assert_eq!(records[0].position, [0.0, 0.0, Z]);
}

#[test]
fn city_box_inputs_fail_closed() {
    ensure_game_data();
    let some = placements();
    assert!(matches!(
        city_box_records(&[], 0, Z),
        Err(UnitPlanError::NoCities)
    ));
    assert!(matches!(
        city_box_records(&some, some.len(), Z),
        Err(UnitPlanError::CityOutOfRange { index, cities }) if index == some.len() && cities == some.len()
    ));
    let mut zero_uid = some.clone();
    zero_uid[0].uid = 0;
    assert!(matches!(
        city_box_records(&zero_uid, 0, Z),
        Err(UnitPlanError::ZeroSiteUid {
            kind: "city",
            index: 0
        })
    ));
    let mut oversized_uid = some.clone();
    oversized_uid[2].uid = i32::MAX as u32 + 1;
    assert!(matches!(
        city_box_records(&oversized_uid, 0, Z),
        Err(UnitPlanError::SiteUidOutOfRange {
            kind: "city",
            index: 2,
            ..
        })
    ));
    let mut bad_box = some.clone();
    bad_box[0].box_half_meters = [0.0, 2048.0];
    assert!(matches!(
        city_box_records(&bad_box, 0, Z),
        Err(UnitPlanError::BadCityBox { index: 0, .. })
    ));
}

#[test]
fn synthesized_city_tail_carries_one_city_box_per_region_city() {
    ensure_game_data();
    let cities = [
        RegionCityPlacement {
            uid: 0x534D_0000,
            x_meters: 0.0,
            y_meters: 0.0,
            anchor_z: Z,
            box_half_meters: [2048.0, 2048.0],
            deposit_ratings: None,
        },
        RegionCityPlacement {
            uid: 0x534D_0001,
            x_meters: 4096.0,
            y_meters: 1024.0,
            anchor_z: Z,
            box_half_meters: [2048.0, 2048.0],
            deposit_ratings: None,
        },
    ];
    let table = city_unit_table(&CityUnitInputs {
        city_index: 0,
        cities: &cities,
        great_works: &[],
        graph: UnitGraphInput {
            city_components: &[0, 0],
            great_work_components: &[],
        },
        road_elevation: Z,
        portal_position: [0.0, 0.0, Z],
        portal_rotation: IDENTITY_ROTATION,
        edge_markers: &[],
        options: UnitOptions::minimal(),
    })
    .expect("synthesized city table");
    let boxes: Vec<_> = table
        .units
        .iter()
        .filter(|unit| unit.id == CITY_BOX_ID)
        .collect();
    assert_eq!(boxes.len(), 2, "one CityBox per region city");
    for (record, city) in boxes.iter().zip(&cities) {
        assert_eq!(record.uid, city.uid);
        assert_eq!(record.site_uid(), Some(city.uid));
        assert_eq!(record.position, [city.x_meters, city.y_meters, Z]);
    }
}

#[test]
fn authored_city_egb_file_is_rejected_by_the_validator() {
    ensure_game_data();
    // Schema 4 mods never ship authored EcoGame state: the authored CityBox augmentation path is
    // gone and `city.egb` is refused mod-wide with `disallowed-egb`.
    let dir = tempfile::tempdir().expect("temp dir");
    let mod_root = write_complete_mod(dir.path(), "example.region", &["egbcity"]);
    write(
        &mod_root,
        "regions/egbcity/cities/egbcity-city/city.egb",
        b"EGB\x01authored-city",
    );
    let error = load_region_mod(&mod_root).expect_err("authored city.egb must be rejected");
    assert_eq!(error.rule().as_str(), "disallowed-egb");
    assert!(
        error.location().ends_with("egbcity-city/city.egb"),
        "location names the rejected city state: {}",
        error.location()
    );
    assert!(
        error.message().contains("synthesized from the declared"),
        "message explains the declaration-only input contract: {}",
        error.message()
    );
}
