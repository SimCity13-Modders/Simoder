#![forbid(unsafe_code)]

//! City EGB Global Resource Bin Table deposit-tier tests.
//!
//! Covers synthesized 8 km city states (full masks, zero coal mask, maskless FULL defaults),
//! region plot-anchor bin ratings, and fail-closed zones stock parsing.

mod common;

use common::game_data::ensure_game_data;
use simoder_mods::schema4::{
    CITY_STATE_ENVIRONMENT, ClaimRatings, DepositBinTiers, DepositLayerMasks, HAS_COAL_BIN_ID,
    HAS_OIL_BIN_ID, HAS_ORE_BIN_ID, HAS_WATER_BIN_ID, HIGHWAY_Z, MAX_GLOBAL_BINS,
    NORTH_PLOT_AUX_ID, RegionCityPlacement, RegionUnitInputs, SHARED_PLOT_ANCHOR_ID,
    SOUTH_PLOT_AUX_ID, StateError, UnitGraphInput, UnitOptions, UnitTable, city_state_maps,
    decode_pathset_prefix, decode_state_prefix, donor_city_zones_stock,
    encode_synthesized_city_state, patch_city_zones_stock_deposit_bins,
    read_city_zones_stock_deposit_bins, region_unit_table,
};

const CELLS_8KM: usize = 512 * 512;
const TEST_ENV: u32 = 0x534D_0000;

/// Byte offset where the zones stock starts in a raw 8 km city state.
fn city_zones_stock_start(raw: &[u8]) -> usize {
    let (_, _, prefix_offset) = decode_state_prefix(raw).expect("state prefix");
    let (_, table_len) = UnitTable::parse_prefix(&raw[prefix_offset..]).expect("unit table");
    let path_start = prefix_offset + table_len;
    let (_, path_len) = decode_pathset_prefix(&raw[path_start..]).expect("path set");
    let zone_start = path_start + path_len;
    let side = u32::from_be_bytes(
        raw[zone_start + 20..zone_start + 24]
            .try_into()
            .expect("zone side word"),
    ) as usize;
    zone_start + 24 + side * 12
}

/// Zones stock slice of a raw 8 km city state.
fn city_zones_stock(raw: &[u8]) -> &[u8] {
    &raw[city_zones_stock_start(raw)..]
}

/// Structural offset of the Global Resource Bin Table count word in a zones stock slice.
fn global_table_offset(stock: &[u8]) -> usize {
    let read = |position: &mut usize| -> usize {
        let value = u32::from_be_bytes(
            stock[*position..*position + 4]
                .try_into()
                .expect("u32 word"),
        ) as usize;
        *position += 4;
        value
    };
    let mut position = 0;
    let zone0_bins = read(&mut position);
    position += zone0_bins * 8 + 24;
    for _ in 0..3 {
        position += 8;
        let rows = read(&mut position);
        position += rows * 12;
        let bins = read(&mut position);
        position += bins * 8 + 24;
    }
    position
}

/// Offset of one bin entry's `id` word in the Global Resource Bin Table, found by id scan.
fn global_bin_entry_offset(stock: &[u8], id: u32) -> usize {
    let table = global_table_offset(stock);
    let count = u32::from_be_bytes(
        stock[table..table + 4]
            .try_into()
            .expect("global bin count"),
    ) as usize;
    for index in 0..count {
        let entry = table + 4 + index * 8;
        let entry_id = u32::from_be_bytes(stock[entry..entry + 4].try_into().expect("bin id"));
        if entry_id == id {
            return entry;
        }
    }
    panic!("bin 0x{id:08X} not found");
}

#[test]
fn synthesized_8km_city_with_full_masks_stages_all_deposit_tiers() {
    ensure_game_data();
    let coal = vec![65534_u16; CELLS_8KM];
    let ore = vec![65534_u16; CELLS_8KM];
    let oil = vec![65534_u16; CELLS_8KM];
    let masks = DepositLayerMasks {
        coal: Some(&coal),
        ore: Some(&ore),
        oil: Some(&oil),
        water: None,
    };
    let maps = city_state_maps(512, &masks).expect("8 km maps");
    assert_eq!(
        DepositBinTiers::from_state_maps(&maps),
        DepositBinTiers {
            coal: 3,
            ore: 3,
            oil: 3,
        }
    );
    let raw = encode_synthesized_city_state(&maps, TEST_ENV).expect("synthesized city state");
    let tiers = read_city_zones_stock_deposit_bins(city_zones_stock(&raw)).expect("bins");
    assert_eq!(
        tiers,
        DepositBinTiers {
            coal: 3,
            ore: 3,
            oil: 3,
        }
    );
    assert_eq!(
        u32::from_be_bytes(raw[0x10..0x14].try_into().unwrap()),
        TEST_ENV
    );
}

#[test]
fn synthesized_8km_city_with_zero_coal_and_nonzero_ore_oil_stages_matching_tiers() {
    ensure_game_data();
    let coal = vec![0_u16; CELLS_8KM];
    let ore = vec![65534_u16; CELLS_8KM];
    let oil = vec![32767_u16; CELLS_8KM];
    let masks = DepositLayerMasks {
        coal: Some(&coal),
        ore: Some(&ore),
        oil: Some(&oil),
        water: None,
    };
    let maps = city_state_maps(512, &masks).expect("8 km maps");
    let raw = encode_synthesized_city_state(&maps, TEST_ENV).expect("synthesized city state");
    let tiers = read_city_zones_stock_deposit_bins(city_zones_stock(&raw)).expect("bins");
    assert_eq!(tiers.coal, 0, "all-zero coal map stays 0");
    assert!(tiers.ore > 0, "full ore map must report a tier");
    assert!(tiers.oil > 0, "half oil map must report a tier");
    assert_eq!(tiers.ore, 3);
    assert_eq!(tiers.oil, 2);
}

#[test]
fn maskless_synthesized_8km_city_defaults_to_full_deposit_tiers() {
    ensure_game_data();
    let maps = city_state_maps(512, &DepositLayerMasks::empty()).expect("default maps");
    let raw = encode_synthesized_city_state(&maps, TEST_ENV).expect("synthesized city state");
    let tiers = read_city_zones_stock_deposit_bins(city_zones_stock(&raw)).expect("bins");
    assert_eq!(
        tiers,
        DepositBinTiers {
            coal: 3,
            ore: 3,
            oil: 3,
        }
    );
}

#[test]
fn region_anchor_bins_are_populated_from_per_city_claim_ratings() {
    ensure_game_data();
    let cities = [
        RegionCityPlacement {
            uid: 0x534D_0000,
            x_meters: -2048.0,
            y_meters: 0.0,
            anchor_z: HIGHWAY_Z,
            box_half_meters: [4096.0, 4096.0],
            deposit_ratings: Some(ClaimRatings {
                coal: 3,
                ore: 2,
                oil: 1,
                water: 0,
            }),
        },
        RegionCityPlacement {
            uid: 0x534D_0001,
            x_meters: 2048.0,
            y_meters: 0.0,
            anchor_z: HIGHWAY_Z,
            box_half_meters: [4096.0, 4096.0],
            deposit_ratings: Some(ClaimRatings {
                coal: 0,
                ore: 3,
                oil: 2,
                water: 1,
            }),
        },
    ];
    let table = region_unit_table(&RegionUnitInputs {
        cities: &cities,
        great_works: &[],
        graph: UnitGraphInput {
            city_components: &[0, 0],
            great_work_components: &[],
        },
        road_elevation: HIGHWAY_Z,
        options: UnitOptions::minimal(),
    })
    .expect("region unit table");
    let bin = |unit_index: usize, id: u32| -> i32 {
        table.units[unit_index]
            .bins
            .iter()
            .find(|(key, _)| *key == id)
            .map(|(_, value)| *value)
            .unwrap_or_else(|| panic!("marker {unit_index} lacks bin 0x{id:08X}"))
    };
    // Two anchors + four plot auxiliaries; anchors carry the 22 retail bins with the ratings.
    assert_eq!(table.units.len(), 6);
    assert_eq!(table.units[0].id, SHARED_PLOT_ANCHOR_ID);
    assert_eq!(table.units[1].id, SHARED_PLOT_ANCHOR_ID);
    assert_eq!(table.units[0].uid, 0x534D_0000);
    assert_eq!(table.units[1].uid, 0x534D_0001);
    assert_eq!(table.units[0].bins.len(), 22);
    assert_eq!(table.units[1].bins.len(), 22);
    assert_eq!(bin(0, HAS_COAL_BIN_ID), 3);
    assert_eq!(bin(0, HAS_ORE_BIN_ID), 2);
    assert_eq!(bin(0, HAS_OIL_BIN_ID), 1);
    assert_eq!(bin(0, HAS_WATER_BIN_ID), 0);
    assert_eq!(bin(1, HAS_COAL_BIN_ID), 0);
    assert_eq!(bin(1, HAS_ORE_BIN_ID), 3);
    assert_eq!(bin(1, HAS_OIL_BIN_ID), 2);
    assert_eq!(bin(1, HAS_WATER_BIN_ID), 1);
    assert_eq!(
        table
            .units
            .iter()
            .filter(|unit| unit.id == SOUTH_PLOT_AUX_ID)
            .count(),
        2,
        "one south plot aux per city"
    );
    assert_eq!(
        table
            .units
            .iter()
            .filter(|unit| unit.id == NORTH_PLOT_AUX_ID)
            .count(),
        2,
        "one north plot aux per city"
    );
}

#[test]
fn zones_stock_parsers_fail_closed_on_truncation_oversized_counts_and_missing_ids() {
    ensure_game_data();
    let valid = donor_city_zones_stock().expect("donor city zones stock");
    assert_eq!(
        read_city_zones_stock_deposit_bins(&valid).expect("donor bins"),
        DepositBinTiers::ZERO
    );

    // Truncated mid-zone / mid-table slices fail closed.
    for length in [0, 4, 10, 100, 148, 160] {
        let truncated = &valid[..length.min(valid.len())];
        assert!(
            matches!(
                read_city_zones_stock_deposit_bins(truncated),
                Err(StateError::Truncated { .. })
            ),
            "truncated zones stock of {length} bytes must fail closed"
        );
        let mut mutable = truncated.to_vec();
        assert!(matches!(
            patch_city_zones_stock_deposit_bins(
                &mut mutable,
                DepositBinTiers {
                    coal: 3,
                    ore: 3,
                    oil: 3,
                }
            ),
            Err(StateError::Truncated { .. })
        ));
    }

    // Global bin_count above the 0x3FFF GB::ReadBins bound fails closed.
    let mut oversized = valid.clone();
    let global_table = global_table_offset(&oversized);
    oversized[global_table..global_table + 4]
        .copy_from_slice(&((MAX_GLOBAL_BINS + 1) as u32).to_be_bytes());
    assert!(matches!(
        read_city_zones_stock_deposit_bins(&oversized),
        Err(StateError::CountOutOfBounds {
            field: "global_bins",
            value,
            bound,
        }) if value == MAX_GLOBAL_BINS + 1 && bound == MAX_GLOBAL_BINS
    ));

    // Missing deposit bin id fails closed (rename the coal bin entry id).
    let mut missing = valid.clone();
    let coal_entry = global_bin_entry_offset(&missing, HAS_COAL_BIN_ID);
    missing[coal_entry..coal_entry + 4].copy_from_slice(&0xDEAD_BEEFu32.to_be_bytes());
    assert!(matches!(
        read_city_zones_stock_deposit_bins(&missing),
        Err(StateError::MissingDepositBin { id }) if id == HAS_COAL_BIN_ID
    ));
    assert!(matches!(
        patch_city_zones_stock_deposit_bins(
            &mut missing,
            DepositBinTiers {
                coal: 1,
                ore: 1,
                oil: 1,
            }
        ),
        Err(StateError::MissingDepositBin { id }) if id == HAS_COAL_BIN_ID
    ));
}

#[test]
fn donor_anchor_encoders_keep_the_unpatched_donor_stock_tail() {
    ensure_game_data();
    let maps = city_state_maps(512, &DepositLayerMasks::empty()).expect("maps");
    let donor = simoder_mods::schema4::encode_donor_city_state_with_environment(
        &maps,
        CITY_STATE_ENVIRONMENT,
    )
    .expect("donor parity state");
    let synthesized =
        encode_synthesized_city_state(&maps, CITY_STATE_ENVIRONMENT).expect("synthesized state");
    assert_eq!(
        read_city_zones_stock_deposit_bins(city_zones_stock(&donor)).expect("donor bins"),
        DepositBinTiers::ZERO,
        "donor parity path keeps the shipped untouched stock tail"
    );
    assert_eq!(
        read_city_zones_stock_deposit_bins(city_zones_stock(&synthesized)).expect("synth bins"),
        DepositBinTiers {
            coal: 3,
            ore: 3,
            oil: 3,
        }
    );
}
