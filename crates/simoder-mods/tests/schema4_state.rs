//! EcoGame state prefix tests: pinned v17 header + 33-layer
//! EcoMap table + deposit inner maps, anchored to the shipped city/region states.

mod common;

use common::symbols::deposit_instance;
use simoder_mods::schema4::{
    CITY_STATE_ENVIRONMENT, CITY_STATE_HEADER_SHA256, CITY_STATE_LAYER_VALUES, CITY_STATE_MAP_SIDE,
    CITY_STATE_MAP_TABLE_SHA256, CITY_STATE_NEXT_UID, DEPOSIT_ORDER, DepositLayerMasks,
    REGION_STATE_ENVIRONMENT, REGION_STATE_HEADER_SHA256, REGION_STATE_LAYER_VALUES,
    REGION_STATE_MAP_SIDE, REGION_STATE_MAP_TABLE_SHA256, REGION_STATE_NEXT_UID, STATE_LAYER_COUNT,
    STATE_LAYER_ORDER, StateError, StateHeader, StateMap, city_state_maps,
    city_state_maps_with_terrain, decode_state_prefix, encode_state_prefix, sha256_hex,
    stock_layer_default,
};

fn flat_maps(side: u32, values: &[i32; 33]) -> Vec<StateMap> {
    STATE_LAYER_ORDER
        .iter()
        .zip(values)
        .map(|(&id, &value)| StateMap {
            id,
            side,
            values: vec![value; (side as usize) * (side as usize)],
        })
        .collect()
}

#[test]
fn shipped_city_and_region_prefixes_reproduce_byte_for_byte() {
    assert_eq!(STATE_LAYER_COUNT, 33);
    assert_eq!(CITY_STATE_MAP_SIDE, 512);
    assert_eq!(REGION_STATE_MAP_SIDE, 128);

    // City state: 52-byte header + 33 × (512² words + 16 B record overhead) = 34,648,108 B total
    // state, of which the map table is 34,603,536 B.
    let city_maps = flat_maps(CITY_STATE_MAP_SIDE, &CITY_STATE_LAYER_VALUES);
    let city_header = StateHeader::shipped_city();
    assert_eq!(city_header.environment, CITY_STATE_ENVIRONMENT);
    assert_eq!(city_header.next_uid, CITY_STATE_NEXT_UID);
    let city = encode_state_prefix(&city_header, &city_maps).expect("city prefix");
    assert_eq!(city.len(), 52 + 34_603_536);
    assert_eq!(sha256_hex(&city[..52]), CITY_STATE_HEADER_SHA256);
    assert_eq!(sha256_hex(&city[52..]), CITY_STATE_MAP_TABLE_SHA256);
    assert_eq!(
        CITY_STATE_MAP_TABLE_SHA256,
        "b09bcefd554273064ff47b573f9851a120e67ce25b6ec333c0b52188f6d2596e"
    );
    let (decoded_header, decoded_maps, offset) =
        decode_state_prefix(&city).expect("city prefix decodes");
    assert_eq!(decoded_header, city_header);
    assert_eq!(decoded_maps, city_maps);
    assert_eq!(offset, city.len());

    // Region state: 02,163,216-byte map table at 128² per layer.
    let region_maps = flat_maps(REGION_STATE_MAP_SIDE, &REGION_STATE_LAYER_VALUES);
    let region_header = StateHeader::shipped_region();
    assert_eq!(region_header.environment, REGION_STATE_ENVIRONMENT);
    assert_eq!(region_header.next_uid, REGION_STATE_NEXT_UID);
    let region = encode_state_prefix(&region_header, &region_maps).expect("region prefix");
    assert_eq!(region.len(), 52 + 2_163_216);
    assert_eq!(sha256_hex(&region[..52]), REGION_STATE_HEADER_SHA256);
    assert_eq!(sha256_hex(&region[52..]), REGION_STATE_MAP_TABLE_SHA256);
    assert_eq!(
        REGION_STATE_MAP_TABLE_SHA256,
        "162090152bd708676bb881b337aa6064e3a2551c7281a869687cf415a5dd1a07"
    );
    let (decoded_header, decoded_maps, offset) =
        decode_state_prefix(&region).expect("region prefix decodes");
    assert_eq!(decoded_header, region_header);
    assert_eq!(decoded_maps, region_maps);
    assert_eq!(offset, region.len());
}

#[test]
fn city_state_maps_apply_deposit_masks_and_stock_defaults() {
    let (coal_id, ore_id, oil_id, water_id) = (
        deposit_instance("deposit.coal"),
        deposit_instance("deposit.ore"),
        deposit_instance("deposit.oil"),
        deposit_instance("deposit.water"),
    );
    assert_eq!(DEPOSIT_ORDER, [coal_id, ore_id, oil_id, water_id]);
    assert_eq!(stock_layer_default(0xCC55_39CC), 32372);
    assert_eq!(stock_layer_default(0xCC55_39CD), 32372);
    assert_eq!(stock_layer_default(0xCC7A_0AE4), 32500);
    assert_eq!(stock_layer_default(0xCC7A_0AE5), 32500);
    assert_eq!(stock_layer_default(0x138E_B1EF), 65534);
    assert_eq!(stock_layer_default(0xF99E_6CEA), 65534);
    assert_eq!(stock_layer_default(0x28F8_96A4), 65534);
    // 0x6F9F6AB3 is the terrain EcoMap layer (shipped flat 5695); it is position 19 in
    // STATE_LAYER_ORDER / CITY_STATE_LAYER_VALUES and must never default to 0.
    assert_eq!(stock_layer_default(0x6F9F_6AB3), 5695);
    // Every shipped layer derives from the single source (no hand-listed match can miss one).
    for (index, id) in STATE_LAYER_ORDER.iter().enumerate() {
        assert_eq!(
            stock_layer_default(*id),
            CITY_STATE_LAYER_VALUES[index],
            "stock_layer_default(0x{id:08X})"
        );
    }
    // city_state_maps with no masks = all 33 flat shipped values (explicit terrain layer 5695).
    let stock_maps = city_state_maps(512_u32, &DepositLayerMasks::empty()).expect("stock maps");
    assert_eq!(stock_maps.len(), STATE_LAYER_COUNT);
    for (index, map) in stock_maps.iter().enumerate() {
        assert_eq!(map.id, STATE_LAYER_ORDER[index]);
        assert!(
            map.values
                .iter()
                .all(|value| *value == CITY_STATE_LAYER_VALUES[index])
        );
    }
    let stock_terrain = stock_maps
        .iter()
        .find(|map| map.id == 0x6F9F_6AB3)
        .expect("terrain layer");
    assert!(stock_terrain.values.iter().all(|value| *value == 5695));

    let side = 512_u32;
    let cells = (side as usize) * (side as usize);
    let mut coal = vec![100_u16; cells];
    coal[7] = 300;
    let oil = vec![5_u16; cells];
    let maps = city_state_maps(
        side,
        &DepositLayerMasks {
            coal: Some(&coal),
            ore: None,
            oil: Some(&oil),
            water: None,
        },
    )
    .expect("deposit maps");
    assert_eq!(maps.len(), STATE_LAYER_COUNT);
    let find = |id: u32| maps.iter().find(|map| map.id == id).expect("layer");
    // Authored masks become the deposit state maps at their native ids.
    assert_eq!(find(coal_id).values[0], 100);
    assert_eq!(find(coal_id).values[7], 300);
    assert_eq!(find(oil_id).values[cells - 1], 5);
    // Non-overridden deposit layers default to FULL; stock baselines keep their defaults.
    assert!(find(ore_id).values.iter().all(|value| *value == 65534));
    assert!(find(water_id).values.iter().all(|value| *value == 65534));
    assert!(find(0xCC7A_0AE4).values.iter().all(|value| *value == 32500));
    assert!(find(0xCC55_39CC).values.iter().all(|value| *value == 32372));
    assert!(find(0x6F9F_6AB3).values.iter().all(|value| *value == 5695));

    // Deterministic writer round-trip through the parser.
    let header = StateHeader::shipped_city();
    let encoded = encode_state_prefix(&header, &maps).expect("encode");
    let (decoded_header, decoded_maps, offset) = decode_state_prefix(&encoded).expect("decode");
    assert_eq!(decoded_header, header);
    assert_eq!(decoded_maps, maps);
    assert_eq!(offset, encoded.len());
    assert_eq!(
        encode_state_prefix(&header, &maps).expect("repeat"),
        encoded
    );

    // A mask whose word count does not fill the side is rejected.
    let short = [0_u16; 100];
    assert_eq!(
        city_state_maps(
            side,
            &DepositLayerMasks {
                coal: Some(&short),
                ..DepositLayerMasks::empty()
            }
        ),
        Err(StateError::MaskLength {
            id: coal_id,
            side,
            expected: cells,
            words: 100,
        })
    );
}

#[test]
fn invalid_state_prefixes_fail_closed() {
    let coal_id = deposit_instance("deposit.coal");
    let map = |id: u32, values: Vec<i32>| StateMap {
        id,
        side: (values.len() as f64).sqrt() as u32,
        values,
    };
    let header = StateHeader::shipped_city();

    let mut bad_header = header.clone();
    bad_header.version = 16;
    assert_eq!(
        encode_state_prefix(&bad_header, &[]),
        Err(StateError::UnsupportedVersion(16))
    );
    bad_header = header.clone();
    bad_header.map_version = 5;
    assert_eq!(
        encode_state_prefix(&bad_header, &[]),
        Err(StateError::UnsupportedMapVersion(5))
    );
    // Non-square word count.
    assert_eq!(
        encode_state_prefix(&header, &[map(coal_id, vec![0; 10])]),
        Err(StateError::NonSquareMap {
            id: coal_id,
            words: 10,
        })
    );
    // Value outside the authored range.
    assert_eq!(
        encode_state_prefix(&header, &[map(coal_id, vec![65_535; 16])]),
        Err(StateError::ValueOutOfRange {
            id: coal_id,
            index: 0,
            value: 65_535,
        })
    );

    // Truncation and sum tampering are rejected on decode.
    assert_eq!(
        decode_state_prefix(&[]),
        Err(StateError::Truncated { offset: 0 })
    );
    let valid = encode_state_prefix(&header, &[map(coal_id, vec![7; 4])]).expect("valid");
    let (_, maps, _) = decode_state_prefix(&valid).expect("valid decodes");
    assert_eq!(maps[0].side, 2);
    let mut tampered = valid.clone();
    let last = tampered.len() - 1;
    tampered[last] ^= 1;
    assert_eq!(
        decode_state_prefix(&tampered),
        Err(StateError::SumMismatch {
            id: coal_id,
            stored: 28 ^ 1,
            computed: 28,
        })
    );
}

/// Authored height words replace the terrain EcoMap layer (`0x6F9F6AB3`) at `side` resolution;
/// the stock default remains 5695 when no terrain field is supplied. The input is the F0
/// south-first height field and the native EcoMap terrain and water-depth layers keep that row
/// order. Deposit masks and static water/oil bases are copied unchanged.
#[test]
fn city_state_maps_apply_authored_terrain_layer() {
    let side = 4_u32;
    let coal_id = deposit_instance("deposit.coal");
    // F0/south-first fixture: row 0 = 1000,1037,1074,1111; last row = 1444,1481,1518,1555.
    let terrain: Vec<u16> = (0..16).map(|i| 1000 + i * 37).collect();
    let maps = city_state_maps_with_terrain(side, &DepositLayerMasks::empty(), Some(&terrain))
        .expect("terrain maps");
    let layer = maps
        .iter()
        .find(|map| map.id == 0x6F9F_6AB3)
        .expect("terrain layer");
    assert_eq!(layer.side, side);
    assert_eq!(
        layer.values,
        terrain
            .iter()
            .map(|&word| i32::from(word))
            .collect::<Vec<_>>()
    );
    // Row 0 of the terrain EcoMap is the south edge, matching the F0 field.
    assert_eq!(&layer.values[..4], &[1000, 1037, 1074, 1111]);
    assert_eq!(&layer.values[12..], &[1444, 1481, 1518, 1555]);
    // Other layers keep their stock defaults and deposit layers stay FULL.
    assert_eq!(
        maps.iter()
            .find(|map| map.id == coal_id)
            .expect("coal")
            .values[0],
        65534
    );
    assert_eq!(
        maps.iter()
            .find(|map| map.id == 0xCC7A_0AE4)
            .expect("stock")
            .values[0],
        32500
    );
    // Water depth is derived from terrain (`max(0, 4880 - height)`), and the static water/oil
    // base layers mirror their mask layers when supplied.
    // Asymmetric masks prove the static base copies keep their row order.
    let water: Vec<u16> = (0..16).map(|i| 200 + i as u16).collect();
    let oil: Vec<u16> = (0..16).map(|i| 300 + i as u16).collect();
    let derived = city_state_maps_with_terrain(
        side,
        &DepositLayerMasks {
            coal: None,
            ore: None,
            oil: Some(&oil),
            water: Some(&water),
        },
        Some(&terrain),
    )
    .expect("derived maps");
    let find = |id: u32| derived.iter().find(|map| map.id == id).expect("layer");
    assert_eq!(
        find(0xF99E_6CEA).values,
        water
            .iter()
            .map(|&word| i32::from(word))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        find(0x138E_B1EF).values,
        oil.iter().map(|&word| i32::from(word)).collect::<Vec<_>>()
    );
    let expected_depth: Vec<i32> = terrain
        .iter()
        .map(|&word| (4880 - i32::from(word)).max(0))
        .collect();
    assert_eq!(find(0xAB4A_0EA0).values, expected_depth);
    // Water depth is derived from the south-first terrain: row 0 depth from the F0 row 0.
    assert_eq!(find(0xAB4A_0EA0).values[0], 4880 - 1000);
    assert_eq!(find(0xAB4A_0EA0).values[12], 4880 - 1444);
    assert!(expected_depth.iter().any(|&value| value > 0));
    // A terrain field of the wrong length fails closed.
    let short = vec![1_u16; 15];
    assert!(matches!(
        city_state_maps_with_terrain(side, &DepositLayerMasks::empty(), Some(&short)),
        Err(StateError::MaskLength { .. })
    ));
}
