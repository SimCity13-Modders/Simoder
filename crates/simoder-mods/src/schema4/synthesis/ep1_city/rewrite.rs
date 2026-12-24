#![forbid(unsafe_code)]

//! Map merging and allocated-identity rewrite of one EP1 Confluence bootstrap city state.

use super::super::state::{
    DEPOSIT_ORDER, STATE_LAYER_ORDER, StateError, StateMap, TERRAIN_STATE_LAYER_ID,
    WATER_DEPTH_STATE_LAYER_ID, encode_state_prefix,
};
use super::super::unit_tables::{CITY_BOX_ID, DATA_VIEW_ID};
use super::super::units::{SITE_UID_BIN_KEY, SparseUnitTable, UnitTable};
use super::{Ep1CityError, Ep1CityIdentity, Ep1CityState};
use crate::schema4::MAX_RASTER_WORD;

/// Whether a merged layer takes the declared value rather than the bootstrap EcoMap.
fn declared_override(id: u32, masks: &super::super::state::DepositLayerMasks<'_>) -> bool {
    match id {
        TERRAIN_STATE_LAYER_ID | WATER_DEPTH_STATE_LAYER_ID => true,
        coal if coal == DEPOSIT_ORDER[0] => masks.coal.is_some(),
        ore if ore == DEPOSIT_ORDER[1] => masks.ore.is_some(),
        oil if oil == DEPOSIT_ORDER[2] => masks.oil.is_some(),
        water if water == DEPOSIT_ORDER[3] => masks.water.is_some(),
        static_water if static_water == super::super::state::STATIC_WATER_STATE_LAYER_ID => {
            masks.water.is_some()
        }
        static_oil if static_oil == super::super::state::STATIC_OIL_STATE_LAYER_ID => {
            masks.oil.is_some()
        }
        _ => false,
    }
}

/// Merge the bootstrap EcoMaps with declared terrain/deposit/static-base layers.
fn merged_maps(
    instance: u32,
    state_maps: &[StateMap],
    declared_maps: &[StateMap],
    masks: &super::super::state::DepositLayerMasks<'_>,
) -> Result<Vec<StateMap>, Ep1CityError> {
    let mut merged = Vec::with_capacity(STATE_LAYER_ORDER.len());
    for &id in &STATE_LAYER_ORDER {
        let base =
            state_maps
                .iter()
                .find(|map| map.id == id)
                .ok_or_else(|| Ep1CityError::Invalid {
                    instance,
                    detail: format!("bootstrap map 0x{id:08X} is missing"),
                })?;
        let declared = declared_maps.iter().find(|map| map.id == id);
        let values = if declared_override(id, masks) {
            let declared = declared.ok_or_else(|| Ep1CityError::Invalid {
                instance,
                detail: format!("declared map 0x{id:08X} is missing"),
            })?;
            if declared.side != base.side {
                return Err(Ep1CityError::Invalid {
                    instance,
                    detail: format!(
                        "declared map 0x{id:08X} side {} does not match the bootstrap side {}",
                        declared.side, base.side
                    ),
                });
            }
            declared.values.clone()
        } else {
            base.values.clone()
        };
        if let Some((index, &value)) = values
            .iter()
            .enumerate()
            .find(|(_, value)| **value < 0 || **value > i32::from(MAX_RASTER_WORD))
        {
            return Err(Ep1CityError::State {
                instance,
                source: StateError::ValueOutOfRange { id, index, value },
            });
        }
        merged.push(StateMap {
            id,
            side: base.side,
            values,
        });
    }
    Ok(merged)
}

/// Rewrite one bootstrap city state to the allocated Schema 4 identity and declared layers.
///
/// The returned raw (uncompressed) EcoGame v17 state keeps the bootstrap maps that the
/// declarations do not override (including forest `0x1D52BE3E`, soil `0x28F896A4` and wind
/// `0x5B9DB0F3`), the bootstrap EcoPathSet and zones, with header environment, CityBox/Great-Work/
/// trade site uids and internal unit uids rebound to the allocated identity.
///
/// # Errors
///
/// Returns [`Ep1CityError`] when the declared maps disagree with the bootstrap layer layout, a
/// unit site bin names an unmapped retail uid, the internal uid block overflows, the rewritten
/// unit table is invalid, or the state cannot be encoded.
pub fn rewrite_ep1_city_state(
    state: &Ep1CityState,
    identity: &Ep1CityIdentity<'_>,
    declared_maps: &[StateMap],
    masks: &super::super::state::DepositLayerMasks<'_>,
) -> Result<Vec<u8>, Ep1CityError> {
    let instance = state.instance;
    let maps = merged_maps(instance, &state.maps, declared_maps, masks)?;
    let mut table = state.table.clone();
    let internal_count = table
        .table
        .units
        .iter()
        .filter(|unit| unit.id != CITY_BOX_ID)
        .count();
    if identity.internal_uid_base > i32::MAX as u32
        || identity
            .internal_uid_base
            .checked_add(internal_count as u32)
            .is_none_or(|end| end > i32::MAX as u32)
    {
        return Err(Ep1CityError::InternalUidSpace {
            instance,
            base: identity.internal_uid_base,
            count: internal_count,
        });
    }
    let mut next_internal = identity.internal_uid_base;
    for unit in &mut table.table.units {
        for (key, value) in &mut unit.bins {
            if *key != SITE_UID_BIN_KEY || *value == 0 {
                continue;
            }
            let retail = *value as u32;
            let allocated =
                identity
                    .site_uids
                    .get(&retail)
                    .copied()
                    .ok_or(Ep1CityError::UnknownSiteUid {
                        instance,
                        uid: retail,
                    })?;
            *value = i32::try_from(allocated).map_err(|_| Ep1CityError::UnknownSiteUid {
                instance,
                uid: allocated,
            })?;
        }
        if unit.id == CITY_BOX_ID {
            // CityBox records carry the allocated city uid in both the record uid and the
            // `0x29BFE583` site bin (the retail convention observed in every bootstrap state).
            unit.uid = unit.site_uid().ok_or_else(|| Ep1CityError::Invalid {
                instance,
                detail: "CityBox lost its site-uid bin during rebinding".to_string(),
            })?;
        } else {
            if unit.id == DATA_VIEW_ID {
                // The data view is region-spaced: its position is the own city's region centre
                // (not the city-local frame the other units use).
                let z = unit.position[2];
                let position = [
                    identity.city_center_meters[0],
                    identity.city_center_meters[1],
                    z,
                ];
                let rotation = unit.rotation;
                unit.place(position, rotation, identity.city_half_meters);
            }
            unit.uid = next_internal;
            next_internal += 1;
        }
    }
    let table = SparseUnitTable {
        table: UnitTable::from_units(table.table.units)
            .map_err(|source| Ep1CityError::Unit { instance, source })?,
        slots: table.slots,
        max_slots: table.max_slots,
    };
    let mut header = state.header.clone();
    header.environment = identity.environment;
    header.ticks = 0;
    header.next_uid = table.table.next_uid();
    let mut out = encode_state_prefix(&header, &maps)
        .map_err(|source| Ep1CityError::State { instance, source })?;
    out.extend_from_slice(&table.encode());
    out.extend_from_slice(&state.path_set);
    out.extend_from_slice(&state.zones);
    Ok(out)
}
