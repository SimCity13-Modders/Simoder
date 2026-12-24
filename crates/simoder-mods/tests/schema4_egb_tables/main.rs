#![forbid(unsafe_code)]

//! EGB unit-table tier rules and state-tail assembler validation.
//! Covers the trade partner/link-id rules, Tier R1/R2 region unit semantics and city hub/marker
//! semantics on synthetic placements, plus the fail-closed checks in the generic state-tail
//! assemblers.

#[path = "../common/mod.rs"]
mod common;

use common::game_data::ensure_game_data;

use simoder_mods::schema4::{
    CITY_STATE_ENVIRONMENT, CITY_UNIT_MAP_HALF, CityUnitInputs, DepositLayerMasks, EdgeMarkerLocal,
    GreatWorkPlacement, HIGHWAY_ENTRY_ID, HIGHWAY_FIRST_Y, HIGHWAY_X, HIGHWAY_Z, IDENTITY_ROTATION,
    REGION_UNIT_MAP_HALF, RegionCityPlacement, RegionUnitInputs, SCHEMATIC_UNIT_Z,
    SHIPPED_SIDE_METERS, SITE_UID_BIN_KEY, StateError, UnitError, UnitGraphInput, UnitOptions,
    UnitPlanError, UnitTable, city_state_maps, city_unit_table, decode_state_prefix,
    donor_city_units, donor_city_units_raw, encode_city_state_with_tail,
    encode_donor_city_state_with_environment, encode_donor_region_state, encode_highway_path_set,
    encode_region_state, encode_region_state_with_tail, gunzip_state, gzip_state,
    region_state_maps, region_unit_table, trade_link_unit_id, trade_partner_index,
};

const CITY_BASE: u32 = 100;

const WORK_BASE: u32 = 200;

fn cities(positions: &[(f32, f32)]) -> Vec<RegionCityPlacement> {
    positions
        .iter()
        .enumerate()
        .map(|(index, &(x, y))| RegionCityPlacement {
            uid: CITY_BASE + index as u32,
            x_meters: x,
            y_meters: y,
            anchor_z: -846.0,
            box_half_meters: [4096.0, 4096.0],
            deposit_ratings: None,
        })
        .collect()
}

fn works(positions: &[(f32, f32)]) -> Vec<GreatWorkPlacement> {
    positions
        .iter()
        .enumerate()
        .map(|(index, &(x, y))| GreatWorkPlacement {
            site_uid: WORK_BASE + index as u32,
            x_meters: x,
            y_meters: y,
        })
        .collect()
}

fn unit_ids(table: &UnitTable) -> Vec<u32> {
    table.units.iter().map(|unit| unit.id).collect()
}

fn marker(x: f32, y: f32, rotation: [f32; 9]) -> EdgeMarkerLocal {
    EdgeMarkerLocal {
        position: [x, y, -846.0],
        rotation,
    }
}

mod egb_city_tables;
mod egb_region_tables;
mod egb_state_tail;
