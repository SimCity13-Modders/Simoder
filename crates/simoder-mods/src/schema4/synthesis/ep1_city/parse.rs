#![forbid(unsafe_code)]

//! Parsing and pinned-structure validation of one EP1 Confluence bootstrap city state.

use super::super::global_bins::{
    DepositBinTiers, city_zones_stock_slice, read_city_zones_stock_deposit_bins,
};
use super::super::pathset::decode_pathset_prefix;
use super::super::state::{STATE_LAYER_ORDER, decode_authored_state_prefix};
use super::super::unit_tables::CITY_BOX_ID;
use super::super::units::SparseUnitTable;
use super::{
    CONFLUENCE_CITY_MAP_SIDE, CONFLUENCE_CITY_STATE_COUNT, CONFLUENCE_CITY_UNIT_COUNTS,
    CONFLUENCE_CITY_ZONES_BYTES, Ep1CityBox, Ep1CityError, Ep1CityState, POSITION_TOLERANCE_METERS,
};

/// Parse one gzip-inflated EP1 bootstrap city state.
///
/// Validates the pinned Confluence v17 bootstrap contract: header version 17, `map_version` 3,
/// `ticks` 0, 33 EcoMaps in `STATE_LAYER_ORDER` order at side 128, 37 or 38 unit records, five
/// CityBoxes (one own box at the city-local origin), a well-formed EcoPathSet and the 21,404-byte
/// zones section whose Global Resource Bin Table carries the three deposit tiers.
///
/// # Errors
///
/// Returns [`Ep1CityError`] when the header/map prefix, unit table, EcoPathSet or zones section
/// is malformed or disagrees with the pinned Confluence bootstrap contract.
pub fn parse_ep1_city_state(instance: u32, raw: &[u8]) -> Result<Ep1CityState, Ep1CityError> {
    let state_error = |source| Ep1CityError::State { instance, source };
    let unit_error = |source| Ep1CityError::Unit { instance, source };
    let (header, maps, tail_offset) = decode_authored_state_prefix(raw).map_err(state_error)?;
    if header.version != 17 || header.map_version != 3 || header.ticks != 0 {
        return Err(Ep1CityError::Invalid {
            instance,
            detail: format!(
                "expected header version 17, map_version 3 and ticks 0, got version {}, map_version {} and ticks {}",
                header.version, header.map_version, header.ticks
            ),
        });
    }
    if maps.len() != STATE_LAYER_ORDER.len()
        || maps
            .iter()
            .zip(STATE_LAYER_ORDER)
            .any(|(map, id)| map.id != id || map.side != CONFLUENCE_CITY_MAP_SIDE)
    {
        return Err(Ep1CityError::Invalid {
            instance,
            detail: format!(
                "expected the {side}² 33-layer layout in STATE_LAYER_ORDER order, got {} layer(s)",
                maps.len(),
                side = CONFLUENCE_CITY_MAP_SIDE
            ),
        });
    }
    let tail = raw
        .get(tail_offset..)
        .ok_or_else(|| Ep1CityError::Invalid {
            instance,
            detail: "state ends after the map table".to_string(),
        })?;
    let (table, table_len) = SparseUnitTable::parse_prefix(tail).map_err(unit_error)?;
    if !CONFLUENCE_CITY_UNIT_COUNTS.contains(&table.table.units.len()) {
        return Err(Ep1CityError::Invalid {
            instance,
            detail: format!(
                "expected 37 or 38 unit records, got {}",
                table.table.units.len()
            ),
        });
    }
    let path_start = tail_offset + table_len;
    let path_slice = raw.get(path_start..).ok_or_else(|| Ep1CityError::Invalid {
        instance,
        detail: "state ends before the EcoPathSet".to_string(),
    })?;
    let (_path_set, path_len) = decode_pathset_prefix(path_slice)
        .map_err(|source| Ep1CityError::PathSet { instance, source })?;
    let zones_start = path_start + path_len;
    let zones = raw
        .get(zones_start..)
        .ok_or_else(|| Ep1CityError::Invalid {
            instance,
            detail: "state ends before the zones section".to_string(),
        })?;
    if zones.len() != CONFLUENCE_CITY_ZONES_BYTES {
        return Err(Ep1CityError::Invalid {
            instance,
            detail: format!(
                "expected a {CONFLUENCE_CITY_ZONES_BYTES}-byte zones section, got {} bytes",
                zones.len()
            ),
        });
    }
    let deposit_tiers = validate_zones(instance, zones)?;
    let mut city_boxes = Vec::new();
    for (unit_index, unit) in table.table.units.iter().enumerate() {
        if unit.id != CITY_BOX_ID {
            continue;
        }
        let Some(retail_uid) = unit.site_uid() else {
            return Err(Ep1CityError::Invalid {
                instance,
                detail: format!(
                    "CityBox at slot {} has no site-uid bin",
                    table
                        .slots
                        .get(unit_index)
                        .copied()
                        .unwrap_or(unit_index as u32)
                ),
            });
        };
        city_boxes.push(Ep1CityBox {
            retail_uid,
            x_meters: unit.position[0],
            y_meters: unit.position[1],
        });
    }
    if city_boxes.len() != CONFLUENCE_CITY_STATE_COUNT {
        return Err(Ep1CityError::Invalid {
            instance,
            detail: format!(
                "expected {CONFLUENCE_CITY_STATE_COUNT} CityBox (0x{CITY_BOX_ID:08X}) units, got {}",
                city_boxes.len()
            ),
        });
    }
    let own_boxes = city_boxes
        .iter()
        .filter(|city_box| {
            city_box.x_meters.abs() <= POSITION_TOLERANCE_METERS
                && city_box.y_meters.abs() <= POSITION_TOLERANCE_METERS
        })
        .count();
    if own_boxes != 1 {
        return Err(Ep1CityError::Invalid {
            instance,
            detail: format!(
                "expected exactly one CityBox at the city-local origin (0, 0), got {own_boxes}"
            ),
        });
    }
    Ok(Ep1CityState {
        instance,
        header,
        maps,
        table,
        path_set: path_slice[..path_len].to_vec(),
        zones: zones.to_vec(),
        deposit_tiers,
        city_boxes,
    })
}

/// Validate the zones framing through the shared global-bins owner and read the deposit tiers.
fn validate_zones(instance: u32, zones: &[u8]) -> Result<DepositBinTiers, Ep1CityError> {
    let (stock, side) = city_zones_stock_slice(zones).map_err(|error| Ep1CityError::Zones {
        instance,
        detail: error.to_string(),
    })?;
    if side != CONFLUENCE_CITY_MAP_SIDE {
        return Err(Ep1CityError::Zones {
            instance,
            detail: format!(
                "zone side {side} does not match the bootstrap map side {CONFLUENCE_CITY_MAP_SIDE}"
            ),
        });
    }
    read_city_zones_stock_deposit_bins(stock).map_err(|error| Ep1CityError::Zones {
        instance,
        detail: error.to_string(),
    })
}
