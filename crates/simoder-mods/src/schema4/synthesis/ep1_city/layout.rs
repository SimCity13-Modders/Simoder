#![forbid(unsafe_code)]

//! Fail-closed CityBox layout matching and anchor-rating extraction for the EP1 bootstrap states.

use std::collections::{BTreeMap, BTreeSet};

use crate::schema4::deposits::ClaimRatings;
use crate::schema4::synthesis::{CityBinding, RegionCityPlacement};
use crate::schema4::{
    HAS_COAL_BIN_ID, HAS_OIL_BIN_ID, HAS_ORE_BIN_ID, HAS_WATER_BIN_ID, RETAIL_MAX_CLAIM_RATING,
    SHARED_PLOT_ANCHOR_ID,
};

use super::super::units::{SparseUnitTable, UnitRecord};
use super::{
    CONFLUENCE_CITY_EXTENT_METERS, CONFLUENCE_CITY_STATE_COUNT, ConfluenceCityBase,
    ConfluenceCityBootstrap, ConfluenceLayoutError, Ep1CityBox, Ep1CityState,
    GEOMETRY_TOLERANCE_METERS, POSITION_TOLERANCE_METERS,
};

/// Sorted CityBox offset list `(x, y)` in metres.
fn sorted_offsets(boxes: &[Ep1CityBox]) -> Vec<(f32, f32)> {
    let mut offsets: Vec<(f32, f32)> = boxes.iter().map(|b| (b.x_meters, b.y_meters)).collect();
    offsets.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));
    offsets
}

/// Whether two offset lists describe the same relative layout within tolerance.
fn offsets_match(left: &[(f32, f32)], right: &[(f32, f32)]) -> bool {
    left.len() == right.len()
        && left.iter().zip(right).all(|(a, b)| {
            (a.0 - b.0).abs() <= GEOMETRY_TOLERANCE_METERS
                && (a.1 - b.1).abs() <= GEOMETRY_TOLERANCE_METERS
        })
}

/// Relative city offsets `(other - own)` including `(0, 0)` for the own city.
fn declared_offsets(placements: &[RegionCityPlacement], own: usize) -> Vec<(f32, f32)> {
    let mut offsets: Vec<(f32, f32)> = placements
        .iter()
        .enumerate()
        .map(|(other, placement)| {
            if other == own {
                (0.0, 0.0)
            } else {
                (
                    placement.x_meters - placements[own].x_meters,
                    placement.y_meters - placements[own].y_meters,
                )
            }
        })
        .collect();
    offsets.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));
    offsets
}

/// Read a `0..=3` deposit rating bin from one unit.
fn read_rating(unit: &UnitRecord, key: u32) -> Option<u8> {
    let value = unit
        .bins
        .iter()
        .find(|(bin_key, _)| *bin_key == key)
        .map(|(_, value)| *value)?;
    u8::try_from(value)
        .ok()
        .filter(|tier| *tier <= RETAIL_MAX_CLAIM_RATING)
}

/// Read the four anchor deposit ratings, naming the city and bin on failure.
fn anchor_ratings(
    anchors: &[&UnitRecord],
    city_name: &str,
    retail_uid: u32,
) -> Result<ClaimRatings, ConfluenceLayoutError> {
    let anchor = anchors.iter().find(|unit| unit.uid == retail_uid).ok_or_else(|| {
        ConfluenceLayoutError::new(format!(
            "city '{city_name}' (retail uid {retail_uid}) has no EP1 shared-plot anchor (0x{SHARED_PLOT_ANCHOR_ID:08X})"
        ))
    })?;
    let read = |id: u32, key: u32, what: &str| {
        read_rating(anchor, key).ok_or_else(|| {
            ConfluenceLayoutError::new(format!(
                "city '{city_name}' EP1 anchor 0x{id:08X} has no valid {what} deposit rating"
            ))
        })
    };
    Ok(ClaimRatings {
        coal: read(retail_uid, HAS_COAL_BIN_ID, "coal")?,
        ore: read(retail_uid, HAS_ORE_BIN_ID, "ore")?,
        oil: read(retail_uid, HAS_OIL_BIN_ID, "oil")?,
        water: read(retail_uid, HAS_WATER_BIN_ID, "water")?,
    })
}

/// Match the extracted Confluence bootstrap states and region anchors to a declared layout.
///
/// The declared region must carry five 2 km-city boxes whose relative CityBox offsets cover the
/// five EP1 bootstrap states one-to-one and whose absolute positions equal the EP1 region anchors;
/// the five EP1 region anchors must exist, carry coal/ore/oil/water ratings and agree with each
/// state's zone Global Resource Bin deposit tiers. Missing/ambiguous city, anchor, rating or
/// Great-Work data fails closed with a [`ConfluenceLayoutError`] naming the layout/city.
///
/// State identity is derived from the CityBox bins (state slots and declared city order are
/// matched by geometry), and the returned city list is in declared placement order.
///
/// # Errors
///
/// Returns [`ConfluenceLayoutError`] when the region is not the 5-city 2 km Confluence shape, a
/// CityBox layout is unmatched or ambiguous, cities/anchors disagree, anchor ratings are missing or
/// inconsistent with the zone bins, or the Great-Work retail/allocated site uid is missing or
/// collides with an allocated city uid.
pub fn match_confluence_city_states(
    states: &[Ep1CityState],
    anchors: &SparseUnitTable,
    placements: &[RegionCityPlacement],
    bound: &[&CityBinding],
    great_work_uids: &[u32],
) -> Result<ConfluenceCityBootstrap, ConfluenceLayoutError> {
    let city_count = states.len();
    if city_count != CONFLUENCE_CITY_STATE_COUNT {
        return Err(ConfluenceLayoutError::new(format!(
            "expected {CONFLUENCE_CITY_STATE_COUNT} EP1 bootstrap city states, got {city_count}"
        )));
    }
    if placements.len() != city_count || bound.len() != city_count {
        return Err(ConfluenceLayoutError::new(format!(
            "declared layout has {} city placement(s) and {} binding(s) for {city_count} Confluence bootstrap city states",
            placements.len(),
            bound.len()
        )));
    }
    if great_work_uids.len() != 1 {
        return Err(ConfluenceLayoutError::new(format!(
            "expected exactly one Great Work site uid, got {}",
            great_work_uids.len()
        )));
    }
    let expected_half = (CONFLUENCE_CITY_EXTENT_METERS / 2) as f32;
    for (index, placement) in placements.iter().enumerate() {
        if (placement.box_half_meters[0] - expected_half).abs() > 1e-3
            || (placement.box_half_meters[1] - expected_half).abs() > 1e-3
        {
            return Err(ConfluenceLayoutError::new(format!(
                "city '{}' box half extent {:?} is not the 2 km Confluence shape ({expected_half} m)",
                bound[index].city, placement.box_half_meters
            )));
        }
    }
    let state_offsets: Vec<Vec<(f32, f32)>> = states
        .iter()
        .map(|state| sorted_offsets(&state.city_boxes))
        .collect();
    for (state_index, state) in states.iter().enumerate() {
        if state.city_boxes.len() != city_count {
            return Err(ConfluenceLayoutError::new(format!(
                "EP1 bootstrap state {} (0x{:08X}) has {} CityBox(es), expected {city_count}",
                state_index,
                state.instance,
                state.city_boxes.len()
            )));
        }
    }
    let target_offsets: Vec<Vec<(f32, f32)>> = (0..city_count)
        .map(|own| declared_offsets(placements, own))
        .collect();
    let candidates: Vec<Vec<usize>> = (0..city_count)
        .map(|own| {
            (0..city_count)
                .filter(|&state| offsets_match(&target_offsets[own], &state_offsets[state]))
                .collect()
        })
        .collect();
    for (own, matches) in candidates.iter().enumerate() {
        if matches.is_empty() {
            return Err(ConfluenceLayoutError::new(format!(
                "city '{}' CityBox offsets do not match any EP1 Confluence bootstrap state's relative layout; the declared 5-city layout must equal the retail/EP1 Confluence positions",
                bound[own].city
            )));
        }
    }
    // Require a unique state permutation covering every city exactly once.
    let mut assignments: Vec<Vec<usize>> = Vec::new();
    let mut current = vec![0_usize; city_count];
    let mut used = vec![false; city_count];
    fn search(
        index: usize,
        candidates: &[Vec<usize>],
        used: &mut [bool],
        current: &mut [usize],
        assignments: &mut Vec<Vec<usize>>,
    ) {
        if index == candidates.len() {
            assignments.push(current.to_vec());
            return;
        }
        for &state in &candidates[index] {
            if used[state] {
                continue;
            }
            used[state] = true;
            current[index] = state;
            search(index + 1, candidates, used, current, assignments);
            used[state] = false;
        }
    }
    search(0, &candidates, &mut used, &mut current, &mut assignments);
    if assignments.is_empty() {
        return Err(ConfluenceLayoutError::new(
            "no bijective assignment of declared cities to the five EP1 bootstrap CityBox layouts"
                .to_string(),
        ));
    }
    if assignments.len() > 1 {
        return Err(ConfluenceLayoutError::new(format!(
            "ambiguous declared layout: {} bijective assignments to the EP1 bootstrap CityBox layouts",
            assignments.len()
        )));
    }
    let assignment = &assignments[0];
    let mut uid_map: BTreeMap<u32, u32> = BTreeMap::new();
    let mut own_retail_uids = vec![0_u32; city_count];
    for (own, &state_index) in assignment.iter().enumerate() {
        let state = &states[state_index];
        let own_boxes: Vec<&Ep1CityBox> = state
            .city_boxes
            .iter()
            .filter(|b| {
                b.x_meters.abs() <= POSITION_TOLERANCE_METERS
                    && b.y_meters.abs() <= POSITION_TOLERANCE_METERS
            })
            .collect();
        if own_boxes.len() != 1 {
            return Err(ConfluenceLayoutError::new(format!(
                "EP1 bootstrap state {} (0x{:08X}) has {} CityBox(es) at its origin, expected 1",
                state_index,
                state.instance,
                own_boxes.len()
            )));
        }
        for city_box in &state.city_boxes {
            let mut matched = None;
            for (other, placement) in placements.iter().enumerate() {
                let dx = if other == own {
                    0.0
                } else {
                    placement.x_meters - placements[own].x_meters
                };
                let dy = if other == own {
                    0.0
                } else {
                    placement.y_meters - placements[own].y_meters
                };
                if (city_box.x_meters - dx).abs() <= POSITION_TOLERANCE_METERS
                    && (city_box.y_meters - dy).abs() <= POSITION_TOLERANCE_METERS
                {
                    if matched.is_some() {
                        return Err(ConfluenceLayoutError::new(format!(
                            "city '{}' CityBox at ({:.2}, {:.2}) matches more than one declared city",
                            bound[own].city, city_box.x_meters, city_box.y_meters
                        )));
                    }
                    matched = Some(other);
                }
            }
            let other = matched.ok_or_else(|| {
                ConfluenceLayoutError::new(format!(
                    "EP1 bootstrap state {} (0x{:08X}) CityBox at ({:.2}, {:.2}) has no declared city for city '{}'",
                    state_index, state.instance, city_box.x_meters, city_box.y_meters, bound[own].city
                ))
            })?;
            let allocated = bound[other].city_uid;
            if let Some(existing) = uid_map.insert(city_box.retail_uid, allocated)
                && existing != allocated
            {
                return Err(ConfluenceLayoutError::new(format!(
                    "EP1 retail site uid {} maps to both allocated city uids 0x{existing:08X} and 0x{allocated:08X}",
                    city_box.retail_uid
                )));
            }
            if other == own {
                own_retail_uids[own] = city_box.retail_uid;
            }
        }
    }
    let bound_uids: BTreeSet<u32> = bound.iter().map(|binding| binding.city_uid).collect();
    let mapped_uids: BTreeSet<u32> = uid_map.values().copied().collect();
    if uid_map.len() != city_count || mapped_uids != bound_uids {
        return Err(ConfluenceLayoutError::new(format!(
            "EP1 CityBox site-uids map to {} allocated uid(s), expected the {} bound city uid(s)",
            mapped_uids.len(),
            bound_uids.len()
        )));
    }
    // The Great-Work retail site uid is the only remaining non-zero site bin in the bootstrap states.
    let mut great_work_retail: BTreeSet<u32> = BTreeSet::new();
    for state in states {
        for unit in &state.table.table.units {
            if let Some(site_uid) = unit.site_uid()
                && site_uid != 0
                && !uid_map.contains_key(&site_uid)
            {
                great_work_retail.insert(site_uid);
            }
        }
    }
    if great_work_retail.len() != 1 {
        return Err(ConfluenceLayoutError::new(format!(
            "EP1 bootstrap states carry {} non-city Great-Work site uid(s) ({:?}), expected exactly one",
            great_work_retail.len(),
            great_work_retail
        )));
    }
    let retail_gw_uid = *great_work_retail.iter().next().ok_or_else(|| {
        ConfluenceLayoutError::new("EP1 bootstrap states carry no Great-Work site uid")
    })?;
    let allocated_gw_uid = great_work_uids[0];
    if bound_uids.contains(&allocated_gw_uid) || mapped_uids.contains(&allocated_gw_uid) {
        return Err(ConfluenceLayoutError::new(format!(
            "allocated Great Work site uid 0x{allocated_gw_uid:08X} collides with an allocated city uid"
        )));
    }
    uid_map.insert(retail_gw_uid, allocated_gw_uid);
    let anchor_units: Vec<&UnitRecord> = anchors
        .table
        .units
        .iter()
        .filter(|unit| unit.id == SHARED_PLOT_ANCHOR_ID)
        .collect();
    if anchor_units.len() != city_count {
        return Err(ConfluenceLayoutError::new(format!(
            "EP1 region state has {} shared-plot anchor(s), expected {city_count}",
            anchor_units.len()
        )));
    }
    let mut cities = Vec::with_capacity(city_count);
    for (index, &state_index) in assignment.iter().enumerate() {
        let placement = &placements[index];
        let retail_uid = own_retail_uids[index];
        let anchor = anchor_units
            .iter()
            .find(|unit| unit.uid == retail_uid)
            .ok_or_else(|| {
                ConfluenceLayoutError::new(format!(
                    "city '{}' (retail uid {retail_uid}) has no EP1 region anchor",
                    bound[index].city
                ))
            })?;
        if (anchor.position[0] - placement.x_meters).abs() > GEOMETRY_TOLERANCE_METERS
            || (anchor.position[1] - placement.y_meters).abs() > GEOMETRY_TOLERANCE_METERS
        {
            return Err(ConfluenceLayoutError::new(format!(
                "city '{}' declared centre ({:.2}, {:.2}) does not match the EP1 Confluence anchor ({:.2}, {:.2}); translated layouts are not supported",
                bound[index].city,
                placement.x_meters,
                placement.y_meters,
                anchor.position[0],
                anchor.position[1]
            )));
        }
        let ratings = anchor_ratings(&anchor_units, &bound[index].city, retail_uid)?;
        let state = &states[state_index];
        let tiers = state.deposit_tiers;
        if (tiers.coal, tiers.ore, tiers.oil) != (ratings.coal, ratings.ore, ratings.oil) {
            return Err(ConfluenceLayoutError::new(format!(
                "city '{}' EP1 zone deposit tiers (coal {}, ore {}, oil {}) disagree with the EP1 anchor ratings (coal {}, ore {}, oil {})",
                bound[index].city,
                tiers.coal,
                tiers.ore,
                tiers.oil,
                ratings.coal,
                ratings.ore,
                ratings.oil
            )));
        }
        cities.push(ConfluenceCityBase {
            state_index,
            retail_uid,
            deposit_ratings: ratings,
        });
    }
    Ok(ConfluenceCityBootstrap { cities, uid_map })
}
