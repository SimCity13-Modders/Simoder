#![forbid(unsafe_code)]

//! EP1 approach/junction/interchange marker geometry validation.

use crate::schema4::shared_plot::SharedPlotMarker;

use super::super::super::units::UnitRecord;
use super::super::{
    ConfluenceLayoutError, EP1_APPROACH_MARKER_ID, EP1_INTERCHANGE_FOREIGN_ID,
    EP1_INTERCHANGE_MARKER_ID, EP1_JUNCTION_MARKER_ID, GEOMETRY_TOLERANCE_METERS,
    ROTATION_TOLERANCE,
};
use super::{
    GeometryContext, absolute_from_local, declared_city, layout, match_markers, position_close,
    rotation_close,
};

/// Validate approaches, junctions and the single interchange marker against the EP1 states.
pub(super) fn validate_city_markers(
    ctx: &GeometryContext<'_>,
) -> Result<(), ConfluenceLayoutError> {
    let GeometryContext {
        region,
        declaration,
        bootstrap,
        states,
        anchor_positions,
        ..
    } = ctx;
    let city_count = region.cities.len();
    // Approaches, junctions and the single interchange marker must equal the EP1 city-state markers.
    for (index, city) in region.cities.iter().enumerate() {
        let state = &states[bootstrap.cities[index].state_index];
        let anchor = anchor_positions[&index];
        let declared = declared_city(&declaration.cities, &city.name)?;
        let marker_set = |id: u32| -> Vec<([f32; 3], [f32; 9])> {
            state
                .table
                .table
                .units
                .iter()
                .filter(|unit| unit.id == id)
                .map(|unit| (absolute_from_local(anchor, unit.position), unit.rotation))
                .collect()
        };
        match_markers(
            &format!("city '{}' approaches", city.name),
            &declared.approaches,
            &marker_set(EP1_APPROACH_MARKER_ID),
        )?;
        match_markers(
            &format!("city '{}' junctions", city.name),
            &declared.junctions,
            &marker_set(EP1_JUNCTION_MARKER_ID),
        )?;
    }
    let mut interchange_owner: Option<(usize, [f32; 3], [f32; 9])> = None;
    let mut interchange_foreign: Vec<(usize, [f32; 3], [f32; 9])> = Vec::new();
    for (index, city) in region.cities.iter().enumerate() {
        let state = &states[bootstrap.cities[index].state_index];
        let anchor = anchor_positions[&index];
        let own: Vec<&UnitRecord> = state
            .table
            .table
            .units
            .iter()
            .filter(|unit| unit.id == EP1_INTERCHANGE_MARKER_ID)
            .collect();
        let foreign: Vec<&UnitRecord> = state
            .table
            .table
            .units
            .iter()
            .filter(|unit| unit.id == EP1_INTERCHANGE_FOREIGN_ID)
            .collect();
        match (own.as_slice(), foreign.as_slice()) {
            ([unit], []) => {
                let absolute = absolute_from_local(anchor, unit.position);
                if interchange_owner.is_none() {
                    interchange_owner = Some((index, absolute, unit.rotation));
                } else {
                    return Err(layout(format!(
                        "EP1 bootstrap states carry more than one own interchange marker (city '{}')",
                        city.name
                    )));
                }
            }
            ([], [unit]) => {
                let absolute = absolute_from_local(anchor, unit.position);
                interchange_foreign.push((index, absolute, unit.rotation));
            }
            _ => {
                return Err(layout(format!(
                    "city '{}' EP1 state carries {} own and {} foreign interchange marker(s), expected exactly one of the two",
                    city.name,
                    own.len(),
                    foreign.len()
                )));
            }
        }
    }
    let Some((owner, position, rotation)) = interchange_owner else {
        return Err(layout(
            "EP1 Confluence bootstrap states carry no interchange marker (0x30360939)",
        ));
    };
    if interchange_foreign.len() != city_count - 1 {
        return Err(layout(format!(
            "EP1 Confluence bootstrap states carry {} foreign interchange marker(s), expected {}",
            interchange_foreign.len(),
            city_count - 1
        )));
    }
    for (index, foreign_position, foreign_rotation) in &interchange_foreign {
        if *index == owner {
            return Err(layout(format!(
                "interchange city '{}' carries a foreign interchange marker",
                region.cities[*index].name
            )));
        }
        if !position_close(position, *foreign_position, GEOMETRY_TOLERANCE_METERS)
            || !rotation_close(&rotation, foreign_rotation, ROTATION_TOLERANCE)
        {
            return Err(layout(format!(
                "city '{}' EP1 interchange marker disagrees with the interchange marker of city '{}'",
                region.cities[*index].name, region.cities[owner].name
            )));
        }
    }
    let declared_interchange: Vec<(usize, &SharedPlotMarker)> = region
        .cities
        .iter()
        .enumerate()
        .filter_map(|(index, city)| {
            declared_city(&declaration.cities, &city.name)
                .ok()
                .and_then(|entry| entry.interchange.as_ref().map(|marker| (index, marker)))
        })
        .collect();
    if declared_interchange.len() != 1 {
        return Err(layout(format!(
            "shared-plot declares {} interchange marker(s), expected exactly one (city '{}')",
            declared_interchange.len(),
            region.cities[owner].name
        )));
    }
    let (declared_owner, marker) = declared_interchange[0];
    if declared_owner != owner {
        return Err(layout(format!(
            "shared-plot interchange is declared for city '{}' but the EP1 interchange marker belongs to city '{}'",
            region.cities[declared_owner].name, region.cities[owner].name
        )));
    }
    if !position_close(marker.position, position, GEOMETRY_TOLERANCE_METERS)
        || !rotation_close(&marker.rotation, &rotation, ROTATION_TOLERANCE)
    {
        return Err(layout(format!(
            "city '{}' interchange marker at ({:.2}, {:.2}, {:.2}) does not match the EP1 interchange marker at ({:.2}, {:.2}, {:.2})",
            region.cities[declared_owner].name,
            marker.position[0],
            marker.position[1],
            marker.position[2],
            position[0],
            position[1],
            position[2]
        )));
    }
    Ok(())
}
