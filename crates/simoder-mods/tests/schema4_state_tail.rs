//! Full EGB state tail tests: units/EcoPathSet/zones writer,
//! full-state byte-exact parity against the shipped city/region records, gzip determinism, and a
//! synthetic authored deposit-mask state.

mod common;

use common::game_data::{ensure_game_data, using_real_game_data};
use simoder_mods::schema4::{
    CITY_PATH_SET_BYTES, CITY_PATH_SET_SHA256, CITY_STATE_LAYER_VALUES, CITY_STATE_PACKED_BYTES,
    CITY_STATE_PACKED_SHA256, CITY_STATE_RAW_BYTES, CITY_STATE_RAW_SHA256, CITY_STATE_TAIL_BYTES,
    CITY_UNITS_RAW_BYTES, CITY_UNITS_RAW_SHA256, CITY_ZONES_BYTES, CITY_ZONES_SHA256,
    CITY_ZONES_STOCK_RAW_BYTES, CITY_ZONES_STOCK_RAW_SHA256, HIGHWAY_ENTRY_ID, HIGHWAY_FIRST_Y,
    HIGHWAY_X, HIGHWAY_Z, MAX_RASTER_WORD, REGION_PATH_SET_BYTES, REGION_PATH_SET_SHA256,
    REGION_STATE_LAYER_VALUES, REGION_STATE_PACKED_BYTES, REGION_STATE_PACKED_SHA256,
    REGION_STATE_RAW_BYTES, REGION_STATE_RAW_SHA256, REGION_STATE_TAIL_BYTES, REGION_ZONES_BYTES,
    REGION_ZONES_SHA256, REGION_ZONES_STOCK_RAW_BYTES, REGION_ZONES_STOCK_RAW_SHA256,
    SHIPPED_SIDE_METERS, STATE_LAYER_ORDER, SYNTHESIZED_CITY_STATE_SIDE_METERS, StateError,
    StateHeader, StateMap, city_state_maps, decode_state_prefix, donor_city_units_raw,
    donor_city_zones_stock, donor_region_zones_stock, encode_donor_city_state,
    encode_donor_city_state_with_environment, encode_donor_region_state, encode_highway_path_set,
    encode_region_state, encode_state_prefix, encode_synthesized_city_state,
    encode_synthesized_city_state_for_side, gunzip_state, gzip_state, masks_downsample,
    region_state_maps, sha256_hex,
};
use simoder_mods::schema4::{
    DepositBinTiers, DepositLayerMasks, UnitTable, decode_pathset_prefix,
    donor_city_units_for_side, encode_zones, read_city_zones_stock_deposit_bins,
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
fn full_donor_states_reproduce_the_shipped_records_byte_for_byte() {
    ensure_game_data();
    if !using_real_game_data() {
        eprintln!("skipping shipped donor state SHA-256 pins: real SimCity game data unavailable");
        return;
    }
    // Shipped city state (`08068AED:77FA899E:031BDB87`): 34,648,108 raw / 62,231 gzip.
    let city_maps = flat_maps(512, &CITY_STATE_LAYER_VALUES);
    let city_raw = encode_donor_city_state(&city_maps).expect("city state");
    assert_eq!(city_raw.len(), CITY_STATE_RAW_BYTES);
    assert_eq!(sha256_hex(&city_raw), CITY_STATE_RAW_SHA256);
    let tail_at = 52 + 34_603_536;
    let city_tail = &city_raw[tail_at..];
    assert_eq!(city_tail.len(), CITY_STATE_TAIL_BYTES);
    let paths_at = 16_220;
    let city_paths = &city_tail[paths_at..paths_at + CITY_PATH_SET_BYTES];
    assert_eq!(sha256_hex(city_paths), CITY_PATH_SET_SHA256);
    assert_eq!(
        city_paths,
        encode_highway_path_set(
            SHIPPED_SIDE_METERS,
            HIGHWAY_ENTRY_ID,
            HIGHWAY_X,
            HIGHWAY_FIRST_Y,
            HIGHWAY_Z,
            true
        )
        .expect("city path set")
        .as_slice()
    );
    let city_zones = &city_tail[paths_at + CITY_PATH_SET_BYTES..];
    assert_eq!(city_zones.len(), CITY_ZONES_BYTES);
    assert_eq!(sha256_hex(city_zones), CITY_ZONES_SHA256);

    // Gzip packaging: flate2 defaults reproduce the shipped compressed record exactly.
    let city_packed = gzip_state(&city_raw);
    assert_eq!(city_packed.len(), CITY_STATE_PACKED_BYTES);
    assert_eq!(sha256_hex(&city_packed), CITY_STATE_PACKED_SHA256);
    assert_eq!(
        &city_packed[..10],
        &[0x1f, 0x8b, 0x08, 0x00, 0, 0, 0, 0, 0, 0xff]
    );
    assert_eq!(gzip_state(&city_raw), city_packed, "gzip is deterministic");
    assert_eq!(gunzip_state(&city_packed).expect("gunzip"), city_raw);
    let (header, maps, offset) = decode_state_prefix(&city_raw).expect("city prefix");
    assert_eq!(header, StateHeader::shipped_city());
    assert_eq!(maps, city_maps);
    assert_eq!(offset, tail_at);

    // Shipped region state (`08068AED:77FA899E:7439CB9C`): 2,187,344 raw / 17,349 gzip.
    let region_maps = flat_maps(128, &REGION_STATE_LAYER_VALUES);
    assert_eq!(region_state_maps(), region_maps, "donor-shape region maps");
    let region_raw = encode_donor_region_state(&region_maps).expect("region state");
    assert_eq!(
        encode_region_state(8192, &region_state_maps()).expect("generic region state"),
        region_raw,
        "generic region encoder matches the shipped 8 km anchor"
    );
    assert_eq!(region_raw.len(), REGION_STATE_RAW_BYTES);
    assert_eq!(sha256_hex(&region_raw), REGION_STATE_RAW_SHA256);
    let tail_at = 52 + 2_163_216;
    let region_tail = &region_raw[tail_at..];
    assert_eq!(region_tail.len(), REGION_STATE_TAIL_BYTES);
    assert_eq!(&region_tail[..12], &[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 13]);
    let region_paths = &region_tail[12..12 + REGION_PATH_SET_BYTES];
    assert_eq!(sha256_hex(region_paths), REGION_PATH_SET_SHA256);
    assert_eq!(
        region_paths,
        encode_highway_path_set(
            SHIPPED_SIDE_METERS,
            HIGHWAY_ENTRY_ID,
            HIGHWAY_X,
            HIGHWAY_FIRST_Y,
            HIGHWAY_Z,
            false
        )
        .expect("region path set")
        .as_slice()
    );
    let region_zones = &region_tail[12 + REGION_PATH_SET_BYTES..];
    assert_eq!(region_zones.len(), REGION_ZONES_BYTES);
    assert_eq!(sha256_hex(region_zones), REGION_ZONES_SHA256);
    assert_eq!(encode_zones(128, &region_zones[1_560..]), region_zones);

    let region_packed = gzip_state(&region_raw);
    assert_eq!(region_packed.len(), REGION_STATE_PACKED_BYTES);
    assert_eq!(sha256_hex(&region_packed), REGION_STATE_PACKED_SHA256);
    assert_eq!(gunzip_state(&region_packed).expect("gunzip"), region_raw);
    assert_eq!(
        decode_state_prefix(&region_raw).expect("region prefix").0,
        StateHeader::shipped_region()
    );
}

#[test]
fn an_authored_deposit_mask_state_is_deterministic_and_round_trips() {
    ensure_game_data();
    let cells = 512 * 512;
    let mut coal = vec![65534_u16; cells];
    coal[0] = 16;
    coal[cells - 1] = 900;
    let oil = vec![42_u16; cells];
    let masks = DepositLayerMasks {
        coal: Some(&coal),
        ore: None,
        oil: Some(&oil),
        water: None,
    };
    let maps = city_state_maps(512, &masks).expect("maps");
    let raw = encode_donor_city_state(&maps).expect("authored state");
    assert_eq!(raw.len(), CITY_STATE_RAW_BYTES);
    assert_ne!(
        sha256_hex(&raw),
        CITY_STATE_RAW_SHA256,
        "authored maps differ from donor"
    );
    // Prefix round-trips through the decoder; the tail stays the pinned donor tail.
    let (header, decoded, offset) = decode_state_prefix(&raw).expect("prefix");
    assert_eq!(header, StateHeader::shipped_city());
    assert_eq!(decoded, maps);
    assert_eq!(offset, 52 + 34_603_536);
    let donor = encode_donor_city_state(&flat_maps(512, &CITY_STATE_LAYER_VALUES)).unwrap();
    assert_eq!(&raw[offset..], &donor[offset..], "donor tail unchanged");
    // gzip round-trips and is deterministic.
    let packed = gzip_state(&raw);
    assert_eq!(gunzip_state(&packed).expect("gunzip"), raw);
    assert_eq!(gzip_state(&raw), packed);
    assert_ne!(sha256_hex(&packed), CITY_STATE_PACKED_SHA256);

    // Layer/side validation fails closed.
    let wrong = city_state_maps(512, &DepositLayerMasks::empty()).unwrap()[..32].to_vec();
    assert_eq!(
        encode_donor_city_state(&wrong),
        Err(StateError::UnexpectedLayerLayout {
            expected_side: 512,
            layers: 32,
        })
    );
    assert_eq!(
        encode_donor_region_state(&maps),
        Err(StateError::UnexpectedLayerLayout {
            expected_side: 128,
            layers: 33,
        })
    );
    assert_eq!(
        encode_highway_path_set(
            1000,
            HIGHWAY_ENTRY_ID,
            HIGHWAY_X,
            HIGHWAY_FIRST_Y,
            HIGHWAY_Z,
            true
        ),
        Err(StateError::HighwaySide(1000))
    );
}

#[test]
fn non_eight_km_state_prefixes_round_trip_and_gzip_deterministically() {
    ensure_game_data();
    // The city EcoMap prefix is side-generic: 4 km -> eco 256, 2 km -> eco 128. The 8 km-only gate
    // is the donor tail (units/zone stock), not the prefix.
    for (class_px, eco_side) in [(1024_u32, 256_u32), (1024, 128)] {
        let cells = (class_px as usize) * (class_px as usize);
        let mut coal = vec![100_u16; cells];
        coal[0] = 300;
        let coal = masks_downsample(&coal, class_px, eco_side).expect("mask resample");
        let cells_eco = (eco_side as usize) * (eco_side as usize);
        assert_eq!(coal.len(), cells_eco);
        // (300 + 100 + 100 + 100) / 4 = 150 for 4 km; for 2 km two more sum/4 passes.
        let masks = DepositLayerMasks {
            coal: Some(&coal),
            ore: None,
            oil: None,
            water: None,
        };
        let maps = city_state_maps(eco_side, &masks).expect("maps");
        assert_eq!(maps.len(), 33);
        assert!(maps.iter().all(|map| map.side == eco_side));
        let header = StateHeader::shipped_city();
        let prefix = encode_state_prefix(&header, &maps).expect("prefix");
        assert_eq!(prefix.len(), 52 + 33 * (cells_eco * 4 + 16));
        let (decoded_header, decoded_maps, offset) = decode_state_prefix(&prefix).expect("decode");
        assert_eq!(decoded_header, header);
        assert_eq!(decoded_maps, maps);
        assert_eq!(offset, prefix.len());
        let packed = gzip_state(&prefix);
        assert_eq!(gzip_state(&prefix), packed, "gzip is deterministic");
        assert_eq!(gunzip_state(&packed).expect("gunzip"), prefix);
        // The synthesized 8 km donor tail cannot be appended to a non-8 km map set.
        assert_eq!(
            encode_donor_city_state(&maps),
            Err(StateError::UnexpectedLayerLayout {
                expected_side: 512,
                layers: 33,
            })
        );
    }
    // The donor tail itself stays the pinned 8 km asset (unchanged anchors).
    assert_eq!(SYNTHESIZED_CITY_STATE_SIDE_METERS, 8192);
    let city_units = donor_city_units_raw().expect("city unit table");
    let city_stock = donor_city_zones_stock().expect("city zones stock");
    let region_stock = donor_region_zones_stock().expect("region zones stock");
    assert_eq!(city_units.len(), CITY_UNITS_RAW_BYTES);
    assert_eq!(city_stock.len(), CITY_ZONES_STOCK_RAW_BYTES);
    assert_eq!(region_stock.len(), REGION_ZONES_STOCK_RAW_BYTES);
    if using_real_game_data() {
        assert_eq!(sha256_hex(&city_units), CITY_UNITS_RAW_SHA256);
        assert_eq!(sha256_hex(&city_stock), CITY_ZONES_STOCK_RAW_SHA256);
        assert_eq!(sha256_hex(&region_stock), REGION_ZONES_STOCK_RAW_SHA256);
    }
}

#[test]
fn a_four_km_region_state_scales_its_highway_segments_and_round_trips() {
    ensure_game_data();
    // Region EcoMaps stay 128²; the highway path set follows side / 256 (4 km -> 16 segments,
    // 17 points) with x = side/4 = 1024, first_y = -side/2 = -2048 (8 km anchor is shipped; other
    // sides scale linearly). The zones rows stay on the 128² map side with the donor region tail.
    let maps = region_state_maps();
    let raw = encode_region_state(4096, &maps).expect("4 km region state");
    let prefix_len = 52 + 2_163_216;
    assert_eq!(&raw[..prefix_len].len(), &prefix_len);
    let (header, decoded_maps, offset) = decode_state_prefix(&raw).expect("prefix decodes");
    assert_eq!(header, StateHeader::shipped_region());
    assert_eq!(decoded_maps, maps);
    assert_eq!(offset, prefix_len);
    assert_eq!(
        &raw[offset..offset + 12],
        &[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 13]
    );
    let path_set =
        encode_highway_path_set(4096, HIGHWAY_ENTRY_ID, 1024.0, -2048.0, HIGHWAY_Z, false)
            .expect("4 km highway");
    // 3 header words + 17×3 point words + (2 + 32×3) tangent words + (2 + 16×7) segment words
    // + 1 point-data count + (16 + 1 + 17×3) point metadata words + 10 path words = 345 words =
    // 1,380 bytes (8 km: 665 words = 2,660 bytes).
    assert_eq!(path_set.len(), 1_380);
    assert_eq!(
        &raw[offset + 12..offset + 12 + path_set.len()],
        path_set.as_slice()
    );
    let zones_at = offset + 12 + path_set.len();
    let region_stock = donor_region_zones_stock().expect("region zones stock");
    let zones = encode_zones(128, &region_stock);
    assert_eq!(&raw[zones_at..], zones.as_slice());
    assert!(
        raw.len() < REGION_STATE_RAW_BYTES,
        "4 km region state is shorter than 8 km"
    );
    let packed = gzip_state(&raw);
    assert_eq!(gzip_state(&raw), packed, "gzip deterministic");
    assert_eq!(gunzip_state(&packed).expect("gunzip"), raw);
}

#[test]
fn production_city_state_rebuild_matches_the_shipped_donor_layers() {
    ensure_game_data();
    // Production rebuild: allocated env 0x534D0000, no masks → all 33 city EcoMap layers equal the
    // shipped flat table (terrain layer 0x6F9F6AB3 = 5695, not 0); the only raw diff vs the shipped
    // donor state is the header environment word at offset 0x10.
    let production = city_state_maps(512, &DepositLayerMasks::empty()).expect("production maps");
    let shipped = flat_maps(512, &CITY_STATE_LAYER_VALUES);
    assert_eq!(
        production, shipped,
        "all 33 layers byte-equal to the shipped table"
    );
    let terrain = production
        .iter()
        .find(|map| map.id == 0x6F9F_6AB3)
        .expect("terrain layer");
    assert_eq!(terrain.values[0], 5695);
    assert!(terrain.values.iter().all(|value| *value == 5695));
    let shipped_raw = encode_donor_city_state(&shipped).expect("shipped donor state");
    let production_raw = encode_donor_city_state_with_environment(&production, 0x534D_0000)
        .expect("production state");
    assert_eq!(production_raw.len(), shipped_raw.len());
    assert_eq!(
        &production_raw[..0x10],
        &shipped_raw[..0x10],
        "header prefix identical"
    );
    assert_eq!(&production_raw[0x10..0x14], &0x534D_0000_u32.to_be_bytes());
    assert_eq!(&shipped_raw[0x10..0x14], &0xE11F_2425_u32.to_be_bytes());
    assert_eq!(
        &production_raw[0x14..],
        &shipped_raw[0x14..],
        "env at 0x10 is the only raw difference (maps + tail identical)"
    );
    let (prod_header, prod_maps, _) = decode_state_prefix(&production_raw).expect("prod prefix");
    let (ship_header, ship_maps, _) = decode_state_prefix(&shipped_raw).expect("shipped prefix");
    assert_eq!(prod_header.environment, 0x534D_0000);
    assert_eq!(ship_header.environment, 0xE11F_2425);
    assert_eq!(prod_maps, ship_maps, "all 33 maps equal after decode");
}

#[test]
fn synthesized_city_states_round_walk_2_4_8_and_32_km() {
    ensure_game_data();
    // 8 km keeps the exact pinned donor unit block and the synthesized wrapper reproduces the
    // previous 8 km output byte-for-byte.
    let donor_units = donor_city_units_raw().expect("donor city units");
    assert_eq!(
        donor_city_units_for_side(8192).expect("8 km donor units"),
        donor_units,
        "8 km scaled fallback is the identity donor block"
    );
    let flat_8km = city_state_maps(512, &DepositLayerMasks::empty()).expect("8 km maps");
    assert_eq!(
        encode_synthesized_city_state_for_side(&flat_8km, 8192, 0x534D_0000).expect("8 km state"),
        encode_synthesized_city_state(&flat_8km, 0x534D_0000).expect("8 km wrapper"),
        "8 km side-generic encoder matches the pinned wrapper"
    );
    for (side_meters, eco_side, segments) in [
        (2048_u32, 128_u32, 8_u32),
        (4096, 256, 16),
        (8192, 512, 32),
        (32768, 2048, 128),
    ] {
        // All-FULL coal map -> claim rating 3, so the deposit tiers are distinguishable from the
        // unpatched donor stock (zero) and from the flat default (3 too); make coal half-FULL so the
        // tier is 2 (round(3 * 0.5) = 2).
        let cells = (eco_side as usize) * (eco_side as usize);
        let mut coal = vec![MAX_RASTER_WORD; cells];
        for value in coal.iter_mut().take(cells / 2) {
            *value = 0;
        }
        let masks = DepositLayerMasks {
            coal: Some(&coal),
            ore: None,
            oil: None,
            water: None,
        };
        let maps = city_state_maps(eco_side, &masks).expect("side maps");
        let raw = encode_synthesized_city_state_for_side(&maps, side_meters, 0x534D_0000)
            .unwrap_or_else(|error| panic!("{side_meters} m synthesized state: {error}"));
        let (header, decoded_maps, offset) = decode_state_prefix(&raw).expect("prefix walk");
        assert_eq!(header.environment, 0x534D_0000);
        assert_eq!(header.next_uid, 1063, "donor 14-record next uid");
        assert_eq!(decoded_maps.len(), 33);
        assert_eq!(decoded_maps, maps, "33 layers round-trip at the eco side");

        let (table, table_len) = UnitTable::parse_prefix(&raw[offset..]).expect("unit table");
        assert_eq!(table.units.len(), 14, "{side_meters} m donor tail units");
        let half = side_meters as f32 / 2.0;
        let edge_markers: Vec<_> = table
            .units
            .iter()
            .filter(|unit| unit.id == 0x22DD_0345)
            .collect();
        assert_eq!(edge_markers.len(), 2);
        assert_eq!(edge_markers[0].position, [half / 2.0, -half, -846.0]);
        assert_eq!(edge_markers[1].position, [half / 2.0, half, -846.0]);
        assert_eq!(edge_markers[0].map_x, 0.75, "normalized UV stays fixed");
        assert_eq!(edge_markers[0].map_y, 0.0);
        assert!(
            table
                .units
                .iter()
                .all(|unit| unit.position[0].abs() <= half && unit.position[1].abs() <= half),
            "{side_meters} m: every unit position stays inside ±half"
        );
        // Elevation Z is absolute, never scaled: telemetry is at 0, road-level units at -846.
        let telemetry = table
            .units
            .iter()
            .find(|unit| unit.id == 0x484E_6E46)
            .expect("telemetry");
        assert_eq!(telemetry.position, [0.0, 0.0, 0.0]);
        let map_handler = table
            .units
            .iter()
            .find(|unit| unit.id == 0xFDC1_2539)
            .expect("map handler");
        assert_eq!(map_handler.position[2], -200.0, "elevation Z is not scaled");

        let (path_set, path_len) =
            decode_pathset_prefix(&raw[offset + table_len..]).expect("highway path set");
        assert_eq!(path_set.points.len() as u32, segments + 1);
        assert_eq!(path_set.points[0], [half / 2.0, -half, -846.0]);
        assert_eq!(
            path_set.points[segments as usize],
            [half / 2.0, half, -846.0]
        );
        assert_eq!(path_set.paths.len(), 1);

        let zones_at = offset + table_len + path_len;
        let zones = &raw[zones_at..];
        assert_eq!(
            &zones[..24],
            &encode_zones(eco_side, &[])[..24],
            "zone header"
        );
        let zone_side = u32::from_be_bytes(zones[20..24].try_into().expect("zone side"));
        assert_eq!(zone_side, eco_side, "zone rows follow the eco side");
        let stock_at = 24 + eco_side as usize * 12;
        assert_eq!(
            &zones[stock_at..],
            // The stock tail is side-independent; only the three deposit bins are patched.
            {
                let mut expected = donor_city_zones_stock().expect("city zones stock");
                simoder_mods::schema4::patch_city_zones_stock_deposit_bins(
                    &mut expected,
                    DepositBinTiers {
                        coal: 2,
                        ore: 3,
                        oil: 3,
                    },
                )
                .expect("patch expected bins");
                expected
            },
            "{side_meters} m: side-independent stock tail with map-derived deposit tiers"
        );
        assert_eq!(
            read_city_zones_stock_deposit_bins(&zones[stock_at..]).expect("bins"),
            DepositBinTiers {
                coal: 2,
                ore: 3,
                oil: 3
            },
        );
        assert_eq!(
            zones.len(),
            24 + eco_side as usize * 12 + CITY_ZONES_STOCK_RAW_BYTES
        );
    }
}
