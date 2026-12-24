//! Thematic EGB unit-table and state-tail tests: egb state tail.

use super::*;

#[test]
fn state_tail_assemblers_validate_tail_and_reproduce_donor_bytes() {
    ensure_game_data();
    let region_maps = region_state_maps();
    let donor_region_path = encode_highway_path_set(
        SHIPPED_SIDE_METERS,
        HIGHWAY_ENTRY_ID,
        HIGHWAY_X,
        HIGHWAY_FIRST_Y,
        HIGHWAY_Z,
        false,
    )
    .unwrap();
    let empty_units = UnitTable::from_units(Vec::new()).unwrap().encode();
    assert_eq!(
        empty_units,
        [0_u8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 13],
        "12-byte empty table: 0 units, 0 slots, version 13"
    );
    let generic_region =
        encode_region_state_with_tail(8192, &region_maps, &empty_units, &donor_region_path)
            .unwrap();
    assert_eq!(
        generic_region,
        encode_region_state(8192, &region_maps).unwrap()
    );
    assert_eq!(
        generic_region,
        encode_donor_region_state(&region_maps).unwrap()
    );
    assert!(matches!(
        encode_region_state_with_tail(8192, &region_maps, b"bad", &donor_region_path),
        Err(StateError::InvalidUnitTable(_))
    ));
    assert!(matches!(
        encode_region_state_with_tail(8192, &region_maps, &empty_units, &[0; 4]),
        Err(StateError::InvalidPathSet(_))
    ));
    assert!(matches!(
        encode_region_state_with_tail(1000, &region_maps, &empty_units, &donor_region_path),
        Err(StateError::HighwaySide(1000))
    ));
    let city_maps = city_state_maps(512, &DepositLayerMasks::empty()).unwrap();
    let donor_units = donor_city_units_raw().expect("donor city units");
    let donor_city_path = encode_highway_path_set(
        SHIPPED_SIDE_METERS,
        HIGHWAY_ENTRY_ID,
        HIGHWAY_X,
        HIGHWAY_FIRST_Y,
        HIGHWAY_Z,
        true,
    )
    .unwrap();
    let generic_city = encode_city_state_with_tail(
        &city_maps,
        CITY_STATE_ENVIRONMENT,
        &donor_units,
        &donor_city_path,
    )
    .unwrap();
    assert_eq!(
        generic_city,
        encode_donor_city_state_with_environment(&city_maps, CITY_STATE_ENVIRONMENT).unwrap()
    );
    let (header, maps, offset) = decode_state_prefix(&generic_city).unwrap();
    assert_eq!(header.environment, CITY_STATE_ENVIRONMENT);
    assert_eq!(header.next_uid, 1063);
    assert_eq!(maps.len(), 33);
    assert_eq!(
        &generic_city[offset..offset + donor_units.len()],
        &donor_units[..]
    );
    let path_offset = offset + donor_units.len();
    assert_eq!(
        &generic_city[path_offset..path_offset + donor_city_path.len()],
        &donor_city_path[..]
    );
    let packed = gzip_state(&generic_city);
    assert_eq!(gunzip_state(&packed).unwrap(), generic_city);
    assert!(matches!(
        encode_city_state_with_tail(&city_maps, CITY_STATE_ENVIRONMENT, b"bad", &donor_city_path),
        Err(StateError::InvalidUnitTable(_))
    ));
    assert!(matches!(
        encode_city_state_with_tail(&city_maps, CITY_STATE_ENVIRONMENT, &donor_units, &[0; 4]),
        Err(StateError::InvalidPathSet(_))
    ));
    assert!(matches!(
        encode_city_state_with_tail(
            &region_maps,
            CITY_STATE_ENVIRONMENT,
            &donor_units,
            &donor_city_path
        ),
        Err(StateError::UnexpectedLayerLayout {
            expected_side: 512,
            ..
        })
    ));
}
