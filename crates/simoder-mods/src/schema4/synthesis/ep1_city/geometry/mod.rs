#![forbid(unsafe_code)]

//! Applicability validation of a declared Confluence layout against the EP1 city/region geometry.
//!
//! The EP1 bootstrap city states keep retail-local positions for CityBoxes, trade hubs, portals,
//! the Great-Work proxy and the approach/junction/interchange markers, plus region-space Z values;
//! the shared-plot region unit table is built from the declaration. Mixing a moved Great Work,
//! moved hubs/portals, changed markers or changed anchor/route-controller/pair Z with the retail
//! city-state geometry would silently combine retail and declared placements, so city anchor X/Y,
//! `anchorZ`, `routeControllerZ`, Great-Work X/Y, resolved route portals, pair trade family/Z and
//! marker positions/rotations, trade hubs, approaches, junctions and the interchange are compared
//! with the EP1 data and fail closed on a mismatch. Declaration-owned fields that are not compared
//! against the EP1 proxy/link are Great-Work `zMeters`, `rotation`, `accessPosition`,
//! `accessRotation` and the shared-plot pair/aux control words; changing only those still plans while
//! the EP1 city-state Great-Work proxy/link retains retail values (deferred, see region-mods docs).
//!
//! Region-level road polylines (curves, rail and water paths) are not embedded in the EP1 city
//! states and are deliberately not compared: a custom road shape that keeps every portal at its EP1
//! destination hub is compatible. The bootstrap EcoPathSet, zones and portal rotations stay retail;
//! portal X/Y and the pair/hub marker positions are validated.

use std::collections::BTreeMap;

use crate::schema4::network::RegionRoads;
use crate::schema4::shared_plot::{
    SharedPlotCityDeclaration, SharedPlotDeclaration, SharedPlotMarker,
    SharedPlotPairMarkerDeclaration,
};
use crate::schema4::synthesis::{CityBinding, RegionCityPlacement};
use crate::schema4::{GREAT_WORK_CITY_PROXY_ID, RegionSource};

use super::super::region_units::{ROAD_AUX_TAIL_ID, ROUTE_CONTROLLER_ID, SHARED_PLOT_ANCHOR_ID};
use super::super::units::{SparseUnitTable, UnitRecord};
use super::{
    CONFLUENCE_CITY_STATE_COUNT, ConfluenceCityBootstrap, ConfluenceLayoutError, Ep1CityState,
    GEOMETRY_TOLERANCE_METERS, ROTATION_TOLERANCE,
};

mod markers;
mod ports;

pub(super) fn layout(detail: impl Into<String>) -> ConfluenceLayoutError {
    ConfluenceLayoutError::new(detail)
}

pub(super) fn close(left: f32, right: f32, tolerance: f32) -> bool {
    (left - right).abs() <= tolerance
}

pub(super) fn position_close(left: [f32; 3], right: [f32; 3], tolerance: f32) -> bool {
    close(left[0], right[0], tolerance)
        && close(left[1], right[1], tolerance)
        && close(left[2], right[2], tolerance)
}

pub(super) fn rotation_close(left: &[f32; 9], right: &[f32; 9], tolerance: f32) -> bool {
    left.iter()
        .zip(right)
        .all(|(a, b)| close(*a, *b, tolerance))
}

/// Convert a city-local unit position to region space: X/Y offset by the own anchor, Z is absolute.
pub(super) fn absolute_from_local(anchor: [f32; 3], local: [f32; 3]) -> [f32; 3] {
    [anchor[0] + local[0], anchor[1] + local[1], local[2]]
}

/// Resolve a connection slot to its unit record.
pub(super) fn unit_in_slot(state: &Ep1CityState, slot: u32) -> Option<&UnitRecord> {
    let index = state
        .table
        .slots
        .iter()
        .position(|candidate| *candidate == slot)
        .unwrap_or(slot as usize);
    state.table.table.units.get(index)
}

pub(super) fn declared_city<'a>(
    declaration: &'a [SharedPlotCityDeclaration],
    name: &str,
) -> Result<&'a SharedPlotCityDeclaration, ConfluenceLayoutError> {
    let mut matches = declaration.iter().filter(|city| city.city == name);
    let Some(city) = matches.next() else {
        return Err(layout(format!(
            "shared-plot declaration has no entry for city '{name}'"
        )));
    };
    if matches.next().is_some() {
        return Err(layout(format!(
            "shared-plot declaration lists city '{name}' more than once"
        )));
    }
    Ok(city)
}

/// Match a declared marker list one-to-one against expected EP1 marker placements.
pub(super) fn match_markers(
    label: &str,
    declared: &[SharedPlotMarker],
    expected: &[([f32; 3], [f32; 9])],
) -> Result<(), ConfluenceLayoutError> {
    if declared.len() != expected.len() {
        return Err(layout(format!(
            "{label}: declared {} marker(s) but the EP1 state carries {}",
            declared.len(),
            expected.len()
        )));
    }
    let mut consumed = vec![false; expected.len()];
    for (index, marker) in declared.iter().enumerate() {
        let matched = expected
            .iter()
            .enumerate()
            .find(|(expected_index, (position, rotation))| {
                !consumed[*expected_index]
                    && position_close(marker.position, *position, GEOMETRY_TOLERANCE_METERS)
                    && rotation_close(&marker.rotation, rotation, ROTATION_TOLERANCE)
            });
        let Some((expected_index, _)) = matched else {
            return Err(layout(format!(
                "{label}[{index}] at ({:.2}, {:.2}, {:.2}) does not match an EP1 marker position/rotation",
                marker.position[0], marker.position[1], marker.position[2]
            )));
        };
        consumed[expected_index] = true;
    }
    Ok(())
}

/// Match a declared position list one-to-one against expected EP1 positions.
fn match_positions(
    label: &str,
    declared: &[[f32; 3]],
    expected: &[[f32; 3]],
) -> Result<(), ConfluenceLayoutError> {
    if declared.len() != expected.len() {
        return Err(layout(format!(
            "{label}: declared {} position(s) but the EP1 state carries {}",
            declared.len(),
            expected.len()
        )));
    }
    let mut consumed = vec![false; expected.len()];
    for (index, position) in declared.iter().enumerate() {
        let matched = expected
            .iter()
            .enumerate()
            .find(|(expected_index, candidate)| {
                !consumed[*expected_index]
                    && position_close(*position, **candidate, GEOMETRY_TOLERANCE_METERS)
            });
        let Some((expected_index, _)) = matched else {
            return Err(layout(format!(
                "{label}[{index}] at ({:.2}, {:.2}, {:.2}) does not match an EP1 position",
                position[0], position[1], position[2]
            )));
        };
        consumed[expected_index] = true;
    }
    Ok(())
}

/// Validate one EP1 marker rotation against its declared shared-plot rotation.
pub(super) fn match_pair_marker(
    label: &str,
    declared: &SharedPlotPairMarkerDeclaration,
    expected: ([f32; 3], [f32; 9]),
) -> Result<(), ConfluenceLayoutError> {
    if !position_close(declared.position, expected.0, GEOMETRY_TOLERANCE_METERS)
        || !rotation_close(&declared.rotation, &expected.1, ROTATION_TOLERANCE)
    {
        return Err(layout(format!(
            "{label} at ({:.2}, {:.2}, {:.2}) does not match the EP1 portal at ({:.2}, {:.2}, {:.2})",
            declared.position[0],
            declared.position[1],
            declared.position[2],
            expected.0[0],
            expected.0[1],
            expected.0[2]
        )));
    }
    Ok(())
}

pub(super) struct HubGeometry {
    family: u8,
    hub_position: [f32; 3],
    road: ([f32; 3], [f32; 9]),
    rail: ([f32; 3], [f32; 9]),
    boat: ([f32; 3], [f32; 9]),
    air: ([f32; 3], [f32; 9]),
}

impl HubGeometry {
    pub(super) fn marker(&self, kind: &str) -> ([f32; 3], [f32; 9]) {
        match kind {
            "road" => self.road,
            "rail" => self.rail,
            _ => self.boat,
        }
    }
}

/// Shared validated context for the trade-hub/portal and city-marker geometry checks.
pub(super) struct GeometryContext<'a> {
    pub(super) region: &'a RegionSource,
    pub(super) declaration: &'a SharedPlotDeclaration,
    pub(super) roads: &'a RegionRoads,
    pub(super) bootstrap: &'a ConfluenceCityBootstrap,
    pub(super) states: &'a [Ep1CityState],
    pub(super) anchor_positions: &'a BTreeMap<usize, [f32; 3]>,
    pub(super) index_by_name: &'a BTreeMap<&'a str, usize>,
    pub(super) index_by_retail: &'a BTreeMap<u32, usize>,
}

/// Validate a declared Confluence region's geometry against the matched EP1 states and anchors.
///
/// Requires the declared region to be Confluence-shaped (shared plot, five 2 km cities, one Great
/// Work, authored routes) and checks: absolute city anchors and `anchorZ`, per-city
/// `routeControllerZ`, the Great-Work position derived from each state's `0x32324E80` proxy, each
/// resolved route portal against its EP1 destination hub, and the shared-plot pair markers/pair Z,
/// approaches, junctions, interchange marker and road-aux tail against the EP1 unit geometry.
/// Moved anchors, translated layouts, changed hubs/portals, changed markers or Z fail closed.
///
/// # Errors
///
/// Returns [`ConfluenceLayoutError`] naming the city/pair/marker that differs from the EP1 data.
pub fn validate_confluence_geometry(
    region: &RegionSource,
    placements: &[RegionCityPlacement],
    bound: &[&CityBinding],
    bootstrap: &ConfluenceCityBootstrap,
    states: &[Ep1CityState],
    anchors: &SparseUnitTable,
) -> Result<(), ConfluenceLayoutError> {
    let Some(declaration) = &region.shared_plot else {
        return Err(layout(
            "Confluence geometry validation requires a shared-plot.toml declaration",
        ));
    };
    let Some(map) = &region.map else {
        return Err(layout(
            "Confluence geometry validation requires a [map] with city and Great Work positions",
        ));
    };
    let Some(roads) = &region.roads else {
        return Err(layout(
            "Confluence geometry validation requires authored routes.toml portals",
        ));
    };
    let city_count = region.cities.len();
    if city_count != CONFLUENCE_CITY_STATE_COUNT
        || placements.len() != city_count
        || bound.len() != city_count
        || bootstrap.cities.len() != city_count
    {
        return Err(layout(format!(
            "Confluence geometry expects {CONFLUENCE_CITY_STATE_COUNT} cities/placements/bindings/bootstrap entries; got {city_count}/{} /{} /{}",
            placements.len(),
            bound.len(),
            bootstrap.cities.len()
        )));
    }
    if map.cities.len() != city_count {
        return Err(layout(format!(
            "[map] has {} city row(s) for {city_count} declared cities",
            map.cities.len()
        )));
    }
    if map.great_works.len() != 1 || declaration.great_works.len() != 1 {
        return Err(layout(format!(
            "Confluence geometry expects one Great Work; [map] has {} and shared-plot declares {}",
            map.great_works.len(),
            declaration.great_works.len()
        )));
    }
    let index_by_name: BTreeMap<&str, usize> = region
        .cities
        .iter()
        .enumerate()
        .map(|(index, city)| (city.name.as_str(), index))
        .collect();
    let index_by_retail: BTreeMap<u32, usize> = bootstrap
        .cities
        .iter()
        .enumerate()
        .map(|(index, city)| (city.retail_uid, index))
        .collect();
    if index_by_retail.len() != city_count {
        return Err(layout(
            "EP1 bootstrap city states do not carry five distinct retail site uids",
        ));
    }
    let anchor_units: BTreeMap<u32, &UnitRecord> = {
        let mut map = BTreeMap::new();
        for unit in &anchors.table.units {
            if unit.id != SHARED_PLOT_ANCHOR_ID {
                continue;
            }
            if map.insert(unit.uid, unit).is_some() {
                return Err(layout(format!(
                    "EP1 region state has duplicate shared-plot anchor uid {}",
                    unit.uid
                )));
            }
        }
        map
    };
    if anchor_units.len() != city_count {
        return Err(layout(format!(
            "EP1 region state has {} shared-plot anchor(s), expected {city_count}",
            anchor_units.len()
        )));
    }
    let route_controllers: Vec<&UnitRecord> = anchors
        .table
        .units
        .iter()
        .filter(|unit| unit.id == ROUTE_CONTROLLER_ID)
        .collect();
    if route_controllers.len() != city_count {
        return Err(layout(format!(
            "EP1 region state has {} route controller (0x{ROUTE_CONTROLLER_ID:08X}) unit(s), expected {city_count}",
            route_controllers.len()
        )));
    }
    let anchor_positions: BTreeMap<usize, [f32; 3]> = {
        let mut positions = BTreeMap::new();
        for (index, city) in region.cities.iter().enumerate() {
            let base = &bootstrap.cities[index];
            let placement = &placements[index];
            let anchor = anchor_units.get(&base.retail_uid).ok_or_else(|| {
                layout(format!(
                    "city '{}' (retail uid {}) has no EP1 region anchor",
                    city.name, base.retail_uid
                ))
            })?;
            if !close(
                anchor.position[0],
                placement.x_meters,
                GEOMETRY_TOLERANCE_METERS,
            ) || !close(
                anchor.position[1],
                placement.y_meters,
                GEOMETRY_TOLERANCE_METERS,
            ) {
                return Err(layout(format!(
                    "city '{}' declared centre ({:.2}, {:.2}) does not match the EP1 Confluence anchor ({:.2}, {:.2}); translated layouts are not supported",
                    city.name,
                    placement.x_meters,
                    placement.y_meters,
                    anchor.position[0],
                    anchor.position[1]
                )));
            }
            let declared = declared_city(&declaration.cities, &city.name)?;
            if !close(
                declared.anchor_z,
                anchor.position[2],
                GEOMETRY_TOLERANCE_METERS,
            ) {
                return Err(layout(format!(
                    "city '{}' anchorZ {} does not match the EP1 anchor Z {}",
                    city.name, declared.anchor_z, anchor.position[2]
                )));
            }
            let controllers: Vec<&&UnitRecord> = route_controllers
                .iter()
                .filter(|unit| {
                    close(
                        unit.position[0] * 16.0,
                        anchor.position[0],
                        GEOMETRY_TOLERANCE_METERS,
                    ) && close(
                        unit.position[1] * 16.0,
                        anchor.position[1],
                        GEOMETRY_TOLERANCE_METERS,
                    )
                })
                .collect();
            if controllers.len() != 1 {
                return Err(layout(format!(
                    "city '{}' has {} EP1 route controller(s) at its anchor, expected 1",
                    city.name,
                    controllers.len()
                )));
            }
            if !close(
                declared.route_controller_z,
                controllers[0].position[2],
                GEOMETRY_TOLERANCE_METERS,
            ) {
                return Err(layout(format!(
                    "city '{}' routeControllerZ {} does not match the EP1 route controller Z {}",
                    city.name, declared.route_controller_z, controllers[0].position[2]
                )));
            }
            positions.insert(index, anchor.position);
        }
        positions
    };
    // Road-aux tail markers (0x53EC1697) are region-level retail markers.
    let road_aux: Vec<[f32; 3]> = anchors
        .table
        .units
        .iter()
        .filter(|unit| unit.id == ROAD_AUX_TAIL_ID)
        .map(|unit| unit.position)
        .collect();
    match_positions("roadAuxTail", &declaration.road_aux_tail, &road_aux)?;
    // Great Work: each state's 0x32324E80 proxy offset + its anchor gives the retail GW position.
    let mut great_work_position: Option<[f32; 3]> = None;
    for (index, city) in region.cities.iter().enumerate() {
        let state = &states[bootstrap.cities[index].state_index];
        let anchor = anchor_positions[&index];
        let proxies: Vec<&UnitRecord> = state
            .table
            .table
            .units
            .iter()
            .filter(|unit| unit.id == GREAT_WORK_CITY_PROXY_ID)
            .collect();
        if proxies.len() != 1 {
            return Err(layout(format!(
                "city '{}' EP1 bootstrap state has {} Great-Work proxy (0x{GREAT_WORK_CITY_PROXY_ID:08X}) unit(s), expected 1",
                city.name,
                proxies.len()
            )));
        }
        let absolute = absolute_from_local(anchor, proxies[0].position);
        if let Some(previous) = great_work_position {
            if !position_close(previous, absolute, GEOMETRY_TOLERANCE_METERS) {
                return Err(layout(format!(
                    "city '{}' EP1 Great-Work proxy places the Great Work at ({:.2}, {:.2}), other states disagree at ({:.2}, {:.2})",
                    city.name, absolute[0], absolute[1], previous[0], previous[1]
                )));
            }
        } else {
            great_work_position = Some(absolute);
        }
    }
    let expected_gw =
        great_work_position.ok_or_else(|| layout("no EP1 Great-Work proxy position"))?;
    let great_work = &map.great_works[0];
    if !close(
        great_work.x_meters as f32,
        expected_gw[0],
        GEOMETRY_TOLERANCE_METERS,
    ) || !close(
        great_work.y_meters as f32,
        expected_gw[1],
        GEOMETRY_TOLERANCE_METERS,
    ) {
        return Err(layout(format!(
            "Great Work '{}' at ({:.2}, {:.2}) does not match the EP1 Great Work position ({:.2}, {:.2})",
            great_work.id, great_work.x_meters, great_work.y_meters, expected_gw[0], expected_gw[1]
        )));
    }
    let context = GeometryContext {
        region,
        declaration,
        roads,
        bootstrap,
        states,
        anchor_positions: &anchor_positions,
        index_by_name: &index_by_name,
        index_by_retail: &index_by_retail,
    };
    ports::validate_trade_hubs_and_pairs(&context)?;
    markers::validate_city_markers(&context)?;
    Ok(())
}
