#![forbid(unsafe_code)]

//! EP1 trade-hub, pair-marker and resolved route-portal geometry validation.

use std::collections::{BTreeMap, BTreeSet};

use crate::schema4::{AIR_PORTAL_ID, BOAT_PORTAL_ID, RAIL_PORTAL_ID};

use super::super::super::region_units::PARTNER_SHADOW_Z_OFFSET;
use super::super::super::road_network::ROAD_PORTAL_ID;
use super::super::super::units::{IDENTITY_ROTATION, UnitRecord};
use super::super::{
    ConfluenceLayoutError, EP1_TRADE_HUB_FAMILY_BASE, EP1_TRADE_HUB_FAMILY_LAST,
    GEOMETRY_TOLERANCE_METERS, ROTATION_TOLERANCE,
};
use super::{
    GeometryContext, HubGeometry, absolute_from_local, close, layout, match_pair_marker,
    position_close, rotation_close, unit_in_slot,
};

/// Validate EP1 trade hubs, the declared pair markers/family/Z and the resolved route portals.
pub(super) fn validate_trade_hubs_and_pairs(
    ctx: &GeometryContext<'_>,
) -> Result<(), ConfluenceLayoutError> {
    let GeometryContext {
        region,
        declaration,
        roads,
        bootstrap,
        states,
        anchor_positions,
        index_by_name,
        index_by_retail,
        ..
    } = ctx;
    let city_count = region.cities.len();
    // Trade hubs and their four portal units (road, rail, boat, air) per destination retail city.
    let mut hubs: BTreeMap<(usize, usize), HubGeometry> = BTreeMap::new();
    let mut hub_by_destination: BTreeMap<usize, [f32; 3]> = BTreeMap::new();
    for (index, city) in region.cities.iter().enumerate() {
        let state = &states[bootstrap.cities[index].state_index];
        let anchor = anchor_positions[&index];
        let hub_units: Vec<&UnitRecord> = state
            .table
            .table
            .units
            .iter()
            .filter(|unit| {
                (EP1_TRADE_HUB_FAMILY_BASE..=EP1_TRADE_HUB_FAMILY_LAST).contains(&unit.id)
            })
            .collect();
        if hub_units.len() != city_count - 1 {
            return Err(layout(format!(
                "city '{}' EP1 bootstrap state has {} trade hub(s), expected {}",
                city.name,
                hub_units.len(),
                city_count - 1
            )));
        }
        for hub in hub_units {
            let family = u8::try_from(hub.id - EP1_TRADE_HUB_FAMILY_BASE).map_err(|_| {
                layout(format!(
                    "city '{}' trade hub 0x{:08X} is outside the family range",
                    city.name, hub.id
                ))
            })?;
            let destination_retail = hub.site_uid().ok_or_else(|| {
                layout(format!(
                    "city '{}' trade hub 0x{:08X} has no destination site-uid bin",
                    city.name, hub.id
                ))
            })?;
            let Some(&destination) = index_by_retail.get(&destination_retail) else {
                return Err(layout(format!(
                    "city '{}' trade hub 0x{:08X} targets unknown retail site uid {destination_retail}",
                    city.name, hub.id
                )));
            };
            if destination == index {
                return Err(layout(format!(
                    "city '{}' EP1 trade hub targets its own city state",
                    city.name
                )));
            }
            let destination_anchor = anchor_positions[&destination];
            let hub_position = absolute_from_local(anchor, hub.position);
            let expected_x = anchor[0] + 0.1 * (destination_anchor[0] - anchor[0]);
            let expected_y = anchor[1] + 0.1 * (destination_anchor[1] - anchor[1]);
            if !close(hub_position[0], expected_x, GEOMETRY_TOLERANCE_METERS)
                || !close(hub_position[1], expected_y, GEOMETRY_TOLERANCE_METERS)
            {
                return Err(layout(format!(
                    "city '{}' trade hub to city '{}' is at ({:.2}, {:.2}), expected the pair 10% point ({expected_x:.2}, {expected_y:.2})",
                    city.name, region.cities[destination].name, hub_position[0], hub_position[1]
                )));
            }
            let mut road = None;
            let mut rail = None;
            let mut boat = None;
            let mut air = None;
            for &slot in &hub.connections {
                let unit = unit_in_slot(state, slot).ok_or_else(|| {
                    layout(format!(
                        "city '{}' trade hub 0x{:08X} connects to missing slot {slot}",
                        city.name, hub.id
                    ))
                })?;
                match unit.id {
                    ROAD_PORTAL_ID => road = Some(unit),
                    RAIL_PORTAL_ID => rail = Some(unit),
                    BOAT_PORTAL_ID => boat = Some(unit),
                    AIR_PORTAL_ID => air = Some(unit),
                    other => {
                        return Err(layout(format!(
                            "city '{}' trade hub 0x{:08X} connects to unexpected unit 0x{other:08X} at slot {slot}",
                            city.name, hub.id
                        )));
                    }
                }
            }
            let (Some(road), Some(rail), Some(boat), Some(air)) = (road, rail, boat, air) else {
                return Err(layout(format!(
                    "city '{}' trade hub 0x{:08X} lacks one of the road/rail/boat/air portal units",
                    city.name, hub.id
                )));
            };
            let marker =
                |unit: &UnitRecord| (absolute_from_local(anchor, unit.position), unit.rotation);
            let geometry = HubGeometry {
                family,
                hub_position,
                road: marker(road),
                rail: marker(rail),
                boat: marker(boat),
                air: marker(air),
            };
            let destination_anchor = anchor_positions[&destination];
            let expected_air = [
                destination_anchor[0],
                destination_anchor[1],
                destination_anchor[2] + PARTNER_SHADOW_Z_OFFSET,
            ];
            if !position_close(geometry.air.0, expected_air, GEOMETRY_TOLERANCE_METERS)
                || !rotation_close(&geometry.air.1, &IDENTITY_ROTATION, ROTATION_TOLERANCE)
            {
                return Err(layout(format!(
                    "city '{}' air portal to city '{}' at ({:.2}, {:.2}, {:.2}) is not the destination anchor + {PARTNER_SHADOW_Z_OFFSET} m",
                    city.name,
                    region.cities[destination].name,
                    geometry.air.0[0],
                    geometry.air.0[1],
                    geometry.air.0[2]
                )));
            }
            if let Some(previous) = hub_by_destination.insert(destination, geometry.road.0)
                && !position_close(previous, geometry.road.0, GEOMETRY_TOLERANCE_METERS)
            {
                return Err(layout(format!(
                    "EP1 destination hub for city '{}' disagrees between bootstrap states",
                    region.cities[destination].name
                )));
            }
            if hubs.insert((index, destination), geometry).is_some() {
                return Err(layout(format!(
                    "duplicate EP1 trade hub for city '{}' -> city '{}'",
                    city.name, region.cities[destination].name
                )));
            }
        }
    }
    if hubs.len() != city_count * (city_count - 1) {
        return Err(layout(format!(
            "EP1 bootstrap states carry {} trade hub(s), expected {}",
            hubs.len(),
            city_count * (city_count - 1)
        )));
    }
    // Pair declarations: family, pair Z and the road/rail/boat markers must equal the hub portals.
    let mut matched_pairs: BTreeSet<(usize, usize)> = BTreeSet::new();
    for (pair_index, pair) in declaration.pairs.iter().enumerate() {
        let from = *index_by_name.get(pair.from.as_str()).ok_or_else(|| {
            layout(format!(
                "pairs[{pair_index}].from names unknown city '{}'",
                pair.from
            ))
        })?;
        let to = *index_by_name.get(pair.to.as_str()).ok_or_else(|| {
            layout(format!(
                "pairs[{pair_index}].to names unknown city '{}'",
                pair.to
            ))
        })?;
        let hub = hubs.get(&(from, to)).ok_or_else(|| {
            layout(format!(
                "pair {} -> {} has no matching EP1 trade hub",
                pair.from, pair.to
            ))
        })?;
        let label = format!("pair {} -> {}", pair.from, pair.to);
        if pair.trade_family != hub.family {
            return Err(layout(format!(
                "{label} tradeFamily {} does not match the EP1 trade hub family {}",
                pair.trade_family, hub.family
            )));
        }
        if !close(pair.pair_z, hub.hub_position[2], GEOMETRY_TOLERANCE_METERS) {
            return Err(layout(format!(
                "{label} pairZ {} does not match the EP1 trade hub Z {}",
                pair.pair_z, hub.hub_position[2]
            )));
        }
        match_pair_marker(
            &format!("{label} marker1"),
            &pair.marker_1,
            hub.marker("road"),
        )?;
        match_pair_marker(
            &format!("{label} marker2"),
            &pair.marker_2,
            hub.marker("rail"),
        )?;
        match_pair_marker(
            &format!("{label} marker3"),
            &pair.marker_3,
            hub.marker("boat"),
        )?;
        if !matched_pairs.insert((from, to)) {
            return Err(layout(format!("{label} is declared more than once",)));
        }
    }
    if matched_pairs.len() != hubs.len() {
        return Err(layout(format!(
            "shared-plot pairs cover {} of {} EP1 trade hubs",
            matched_pairs.len(),
            hubs.len()
        )));
    }
    // Resolved route portals (authored or derived) must sit at each city's EP1 destination hub.
    if roads.portals.len() != city_count {
        return Err(layout(format!(
            "routes resolve {} portal(s) for {city_count} cities, expected one per city",
            roads.portals.len()
        )));
    }
    for (index, city) in region.cities.iter().enumerate() {
        let expected = hub_by_destination
            .get(&index)
            .ok_or_else(|| layout(format!("no EP1 destination hub for city '{}'", city.name)))?;
        let portals: Vec<_> = roads
            .portals
            .iter()
            .filter(|portal| portal.city == city.name)
            .collect();
        if portals.len() != 1 {
            return Err(layout(format!(
                "city '{}' resolves {} route portal(s), expected 1",
                city.name,
                portals.len()
            )));
        }
        let portal = portals[0];
        if !close(
            portal.x_meters as f32,
            expected[0],
            GEOMETRY_TOLERANCE_METERS,
        ) || !close(
            portal.y_meters as f32,
            expected[1],
            GEOMETRY_TOLERANCE_METERS,
        ) {
            return Err(layout(format!(
                "city '{}' route portal ({:.2}, {:.2}) does not match its EP1 destination hub ({:.2}, {:.2}); custom portal placement is not supported",
                city.name, portal.x_meters, portal.y_meters, expected[0], expected[1]
            )));
        }
    }
    Ok(())
}
