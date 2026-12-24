//! Canonical `BuildingRef` parse/format/rejection and `BuildingInstanceSnapshot` helper tests.

use simoder_core::Tgi;
use simoder_formats::{BuildingInstanceSnapshot, BuildingRef, parse_building_ref};

#[test]
fn building_ref_round_trips_canonical_encoding() {
    let reference = BuildingRef::new(7, 3, 12, 456).expect("non-zero city generation");
    assert_eq!(reference.to_string(), "7:3:12:456");
    assert_eq!(reference.canonical(), "7:3:12:456");
    assert_eq!(BuildingRef::parse("7:3:12:456").unwrap(), reference);
    assert_eq!(parse_building_ref("7:3:12:456").unwrap(), reference);
    assert_eq!("7:3:12:456".parse::<BuildingRef>().unwrap(), reference);
    assert!(reference.belongs_to_city(7));
    assert!(!reference.belongs_to_city(8));
    assert!(!reference.belongs_to_city(0));
    // Non-zero city generation is enforced by the constructor.
    assert_eq!(BuildingRef::new(0, 3, 12, 456), None);
}

#[test]
fn building_ref_parse_rejects_zero_city_generation_and_malformed_strings() {
    for malformed in [
        "",
        "0:0:1:100",
        "7:0:1",
        "7:0:1:100:9",
        "7::1:100",
        "city:0:1:100",
        "7:-1:1:100",
        "7:0:1:4294967296",
        "7:0:1:100 ",
        "7:0:1:+100",
        "7:0:1:0x10",
        " 7:0:1:100",
    ] {
        assert!(
            BuildingRef::parse(malformed).is_err(),
            "expected '{malformed}' to be rejected"
        );
    }
    let error = BuildingRef::parse("0:0:1:100").unwrap_err();
    assert!(error.contains("city_gen"), "{error}");
}

#[test]
fn building_instance_snapshot_holds_scalar_fields_without_pointers() {
    let target = Tgi {
        type_id: 0x00B1_B104,
        group: 0x40E0_C000,
        instance: 0xBBF2_40B9,
    };
    let snapshot = BuildingInstanceSnapshot {
        building_ref: "7:0:1:100".into(),
        unit_id: 11,
        uid: 100,
        entry_index: 3,
        target,
        target_symbol: None,
        position: [1.0, 2.0, 3.0],
        map_uv: [0.25, 0.75],
    };
    assert_eq!(
        snapshot.building_ref,
        BuildingRef::new(7, 0, 1, 100).unwrap().canonical()
    );
    assert_eq!(snapshot.unit_id, 11);
    assert_eq!(snapshot.uid, 100);
    assert_eq!(snapshot.entry_index, 3);
    assert_eq!(snapshot.target, target);
    assert_eq!(snapshot.position, [1.0, 2.0, 3.0]);
    assert_eq!(snapshot.map_uv, [0.25, 0.75]);
}
