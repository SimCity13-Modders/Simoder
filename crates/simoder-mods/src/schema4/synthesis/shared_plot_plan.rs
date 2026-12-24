#![forbid(unsafe_code)]

//! Declaration-to-descriptor hook for shared-plot region units (EGB removal).
//!
//! [`shared_plot_descriptor`] maps one validated [`SharedPlotDeclaration`] plus the region's
//! binding context (allocated city/site uids, `[map]` positions, effective deposit ratings) onto a
//! [`SharedPlotDescriptor`]. [`super::plan`] calls it when the region authors
//! `regions/<name>/shared-plot.toml` and replaces the region unit table with
//! [`shared_plot_region_unit_table`](super::region_units::shared_plot_region_unit_table), so a
//! custom region's shared plot is generated without any authored `region.egb`.
//!
//! The hook is deliberately narrow: it does not re-validate region declarations (that is
//! [`super::super::shared_plot::load_shared_plot`]); it fails closed on inconsistent input or
//! when the descriptor builder rejects the result.

use std::collections::BTreeMap;

use thiserror::Error;

use super::super::deposits::ClaimRatings;
use super::super::shared_plot::{
    SharedPlotDeclaration, SharedPlotMarker, SharedPlotPairMarkerDeclaration,
};
use super::region_units::{
    CONFLUENCE_SINGLETONS, SharedPlotCity, SharedPlotDescriptor, SharedPlotError,
    SharedPlotGreatWork, SharedPlotPair, SharedPlotPairAux, SharedPlotRoadMarker,
};

/// One region city's binding context for the shared-plot descriptor.
#[derive(Debug, Clone, PartialEq)]
pub struct SharedPlotCityContext {
    /// City folder name (matches the declaration's `[[cities]].city`).
    pub city: String,
    /// Allocated city site uid (the anchor record uid).
    pub uid: u32,
    /// City centre X in region metres (`[map.cities]`).
    pub x_meters: f32,
    /// City centre Y in region metres (`[map.cities]`).
    pub y_meters: f32,
    /// Effective deposit ratings from the city's masks (or the FULL default map).
    pub deposit_ratings: ClaimRatings,
}

/// The shared-plot Great Work's binding context.
#[derive(Debug, Clone, PartialEq)]
pub struct SharedPlotGreatWorkContext {
    /// Authoring id (must match the declaration's `[[greatWorks]].id`).
    pub id: String,
    /// Allocated Great-Work site uid.
    pub site_uid: u32,
    /// Great-Work centre X in region metres (`[map.greatWorks]`).
    pub x_meters: f32,
    /// Great-Work centre Y in region metres (`[map.greatWorks]`).
    pub y_meters: f32,
}

/// Failure while mapping a shared-plot declaration onto a descriptor or building its table.
#[derive(Debug, Error)]
pub enum SharedPlotPlanError {
    /// The region/binding context does not cover the declaration's cities or Great Work.
    #[error("shared-plot binding error: {0}")]
    Binding(String),
    /// The declaration names a city that is not in the region binding context.
    #[error("shared-plot declaration names unknown city '{0}'")]
    UnknownCity(String),
    /// The declaration's Great Work id does not match the mapped Great Work.
    #[error("shared-plot declaration Great Work '{declared}' does not match '{context}'")]
    GreatWorkMismatch {
        /// Declaration id.
        declared: String,
        /// Context id.
        context: String,
    },
    /// The declaration is structurally incomplete (for example a road-aux tail of the wrong length).
    #[error("shared-plot declaration is incomplete: {0}")]
    InvalidDeclaration(String),
    /// The shared-plot builder rejected the descriptor.
    #[error(transparent)]
    Builder(#[from] SharedPlotError),
}

fn road_marker(marker: SharedPlotMarker) -> SharedPlotRoadMarker {
    SharedPlotRoadMarker {
        position: marker.position,
        rotation: marker.rotation,
    }
}

fn pair_aux(marker: SharedPlotPairMarkerDeclaration) -> SharedPlotPairAux {
    SharedPlotPairAux {
        position: marker.position,
        rotation: marker.rotation,
        control_word1: marker.control_word1,
    }
}

/// Map one validated shared-plot declaration onto a [`SharedPlotDescriptor`].
///
/// `cities` is in region binding order (the order of `RegionSource::cities`); the descriptor's
/// city list follows that order, so anchors land at slots `2..=N+1` in binding order. Each
/// declaration city's `active` flag drives both its anchor `EAFB3FE5` bin and the pair markers
/// that target it. The Great Work's component cities are resolved to binding indices and sorted
/// ascending (the builder requires strictly increasing component indices).
///
/// # Errors
///
/// Returns [`SharedPlotPlanError::Binding`] when the binding context is empty or the declaration
/// Great-Work count is not one, [`SharedPlotPlanError::UnknownCity`] for a declaration city or
/// component city absent from `cities`, [`SharedPlotPlanError::GreatWorkMismatch`] for an id
/// mismatch, and [`SharedPlotPlanError::InvalidDeclaration`] for a malformed road-aux tail.
pub fn shared_plot_descriptor(
    declaration: &SharedPlotDeclaration,
    cities: &[SharedPlotCityContext],
    great_work: &SharedPlotGreatWorkContext,
) -> Result<SharedPlotDescriptor, SharedPlotPlanError> {
    if cities.is_empty() {
        return Err(SharedPlotPlanError::Binding(
            "a shared-plot region needs at least one city".to_string(),
        ));
    }
    if declaration.great_works.len() != 1 {
        return Err(SharedPlotPlanError::Binding(format!(
            "shared-plot declaration must carry exactly one Great Work (got {})",
            declaration.great_works.len()
        )));
    }
    let declared_work = &declaration.great_works[0];
    if declared_work.id != great_work.id {
        return Err(SharedPlotPlanError::GreatWorkMismatch {
            declared: declared_work.id.clone(),
            context: great_work.id.clone(),
        });
    }
    if declaration.cities.len() != cities.len() {
        return Err(SharedPlotPlanError::Binding(format!(
            "declaration lists {} cities but the region binding has {}",
            declaration.cities.len(),
            cities.len()
        )));
    }
    let mut declaration_by_city: BTreeMap<
        &str,
        &super::super::shared_plot::SharedPlotCityDeclaration,
    > = BTreeMap::new();
    for city in &declaration.cities {
        declaration_by_city.insert(city.city.as_str(), city);
    }
    let mut city_index: BTreeMap<&str, usize> = BTreeMap::new();
    let mut descriptor_cities = Vec::with_capacity(cities.len());
    for (index, context) in cities.iter().enumerate() {
        let Some(declared) = declaration_by_city.get(context.city.as_str()) else {
            return Err(SharedPlotPlanError::UnknownCity(context.city.clone()));
        };
        if city_index.insert(context.city.as_str(), index).is_some() {
            return Err(SharedPlotPlanError::Binding(format!(
                "city '{}' appears twice in the region binding",
                context.city
            )));
        }
        descriptor_cities.push(SharedPlotCity {
            uid: context.uid,
            x_meters: context.x_meters,
            y_meters: context.y_meters,
            anchor_z: declared.anchor_z,
            deposit_ratings: context.deposit_ratings,
            eafb3fe5: i32::from(declared.active),
            route_controller_z: declared.route_controller_z,
            approaches: declared
                .approaches
                .iter()
                .copied()
                .map(road_marker)
                .collect(),
            junctions: declared
                .junctions
                .iter()
                .copied()
                .map(road_marker)
                .collect(),
            interchange: declared.interchange.map(road_marker),
        });
    }
    let mut component_cities = Vec::with_capacity(declared_work.component_cities.len());
    for name in &declared_work.component_cities {
        let Some(&index) = city_index.get(name.as_str()) else {
            return Err(SharedPlotPlanError::UnknownCity(name.clone()));
        };
        component_cities.push(index);
    }
    component_cities.sort_unstable();
    let mut pairs = Vec::with_capacity(declaration.pairs.len());
    for pair in &declaration.pairs {
        let (Some(&from_city), Some(&to_city)) = (
            city_index.get(pair.from.as_str()),
            city_index.get(pair.to.as_str()),
        ) else {
            let missing = if city_index.contains_key(pair.from.as_str()) {
                &pair.to
            } else {
                &pair.from
            };
            return Err(SharedPlotPlanError::UnknownCity(missing.clone()));
        };
        let active_destination = declaration_by_city
            .get(pair.to.as_str())
            .is_some_and(|city| city.active);
        pairs.push(SharedPlotPair {
            from_city,
            to_city,
            trade_family: pair.trade_family,
            pair_z: pair.pair_z,
            active_destination,
            marker_1: pair_aux(pair.marker_1),
            marker_2: pair_aux(pair.marker_2),
            marker_3: pair_aux(pair.marker_3),
            shadow_control_word1: pair.shadow_control_word1,
        });
    }
    let road_aux_tail: [[f32; 3]; 2] = match declaration.road_aux_tail.as_slice() {
        [first, second] => [*first, *second],
        other => {
            return Err(SharedPlotPlanError::InvalidDeclaration(format!(
                "roadAuxTail must hold exactly two positions (got {})",
                other.len()
            )));
        }
    };
    Ok(SharedPlotDescriptor {
        cities: descriptor_cities,
        great_works: vec![SharedPlotGreatWork {
            site_uid: great_work.site_uid,
            x_meters: great_work.x_meters,
            y_meters: great_work.y_meters,
            z_meters: declared_work.z_meters,
            rotation: declared_work.rotation,
            access_position: declared_work.access_position,
            access_rotation: declared_work.access_rotation,
            component_cities,
        }],
        pairs,
        road_aux_tail,
        singletons: CONFLUENCE_SINGLETONS.to_vec(),
        capture: Default::default(),
    })
}
