#![forbid(unsafe_code)]

//! Authoring path node types, strict `routes.toml` path DTOs and shared transport validation.
//!
//! See [`super`] for the native entry table, classes and authoring contract.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;

use super::super::support::is_safe_identifier;
use super::super::{RuleId, Schema4Error};
use super::entries::{RailClass, RoadClass, WaterClass};
use super::{
    GEOMETRY_EPSILON, MAX_TRANSPORT_ORDER, TRANSPORT_Z_MAX_METERS, TRANSPORT_Z_MIN_METERS,
};

/// One authored road polyline in region-page metres (origin at the region centre, `+x` east,
/// `+y` north). Consecutive points are segments of the same road.
#[derive(Debug, Clone, PartialEq)]
pub struct RegionRoad {
    /// Optional unique authoring id from `[[roads]]` (unique across roads/rail/waterways).
    pub id: Option<String>,
    /// Road class (`highway` default, `connector` legacy alias, `bridge`, `ramp`, …).
    pub class: RoadClass,
    /// Ordered polyline points (at least two; consecutive points are distinct).
    pub points: Vec<[f64; 2]>,
    /// Optional global transport path order (`0..=4095`); all-or-none across all transport paths.
    pub order: Option<u32>,
    /// Optional per-path constant elevation in metres; `None` uses the road graph elevation.
    pub z_meters: Option<f64>,
}

/// One authored rail polyline in region-page metres (`[[rail]]`, additive EcoPathSet path).
#[derive(Debug, Clone, PartialEq)]
pub struct RegionRail {
    /// Optional unique authoring id from `[[rail]]` (unique across roads/rail/waterways).
    pub id: Option<String>,
    /// Rail class (`rail-a` … `rail-d`).
    pub class: RailClass,
    /// Ordered polyline points (at least two; consecutive points are distinct).
    pub points: Vec<[f64; 2]>,
    /// Optional global transport path order (`0..=4095`); all-or-none across all transport paths.
    pub order: Option<u32>,
    /// Optional per-path constant elevation in metres; `None` uses `DEFAULT_RAIL_Z_METERS`.
    pub z_meters: Option<f64>,
}

/// One authored waterway polyline in region-page metres (`[[waterways]]`, additive EcoPathSet
/// path).
#[derive(Debug, Clone, PartialEq)]
pub struct RegionWaterway {
    /// Optional unique authoring id from `[[waterways]]` (unique across roads/rail/waterways).
    pub id: Option<String>,
    /// Waterway class (`water-a` … `water-c`).
    pub class: WaterClass,
    /// Ordered polyline points (at least two; consecutive points are distinct).
    pub points: Vec<[f64; 2]>,
    /// Optional global transport path order (`0..=4095`); all-or-none across all transport paths.
    pub order: Option<u32>,
    /// Optional per-path constant elevation in metres; `None` uses `DEFAULT_WATERWAYS_Z_METERS`.
    pub z_meters: Option<f64>,
}

/// Strict authoring entry for one transport path (`[[roads]]`, `[[rail]]`, `[[waterways]]`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(in crate::schema4) struct RawTransportPath {
    /// Optional unique path id (diagnostics and authoring reference).
    #[serde(default)]
    pub(super) id: Option<String>,
    /// Optional class string (required for rail/waterways; `highway` default for roads).
    #[serde(default)]
    pub(super) class: Option<String>,
    /// Ordered polyline points in region-page metres (origin at the region centre).
    pub(super) points: Vec<[f64; 2]>,
    /// Optional global transport path order (`0..=4095`); validated as `i64` so a negative or
    /// too-large value is a typed `invalid-road-network` finding rather than a parse error.
    #[serde(default)]
    pub(super) order: Option<i64>,
    /// Optional per-path constant elevation in metres (`-4096..=4096`).
    #[serde(default)]
    pub(super) z_meters: Option<f64>,
}

/// Validated transport paths grouped by section (declaration order preserved).
#[derive(Debug, Clone, PartialEq)]
pub(in crate::schema4) struct ValidatedTransportPaths {
    /// Validated `[[roads]]` paths in declaration order.
    pub(in crate::schema4) roads: Vec<RegionRoad>,
    /// Validated `[[rail]]` paths in declaration order.
    pub(in crate::schema4) rail: Vec<RegionRail>,
    /// Validated `[[waterways]]` paths in declaration order.
    pub(in crate::schema4) waterways: Vec<RegionWaterway>,
}

/// One section's validated path before it is wrapped in its public node type.
struct ValidatedPath<C> {
    id: Option<String>,
    class: C,
    points: Vec<[f64; 2]>,
    order: Option<i64>,
    z_meters: Option<f64>,
}

/// Shared transport `order` rule failure: all-or-none, range `0..=4095` and unique across modes.
///
/// Returned by [`resolve_transport_order`], the single owner of the order policy used by format
/// validation ([`validate_transport_paths`]) and synthesis
/// (`RoadNetwork::from_transport`). Indices refer to the declaration-order input slice (roads,
/// then rail, then waterways).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::schema4) enum TransportOrderError {
    /// `order` was declared somewhere but omitted on this path.
    Missing {
        /// Declaration-order index of the path without `order`.
        index: usize,
    },
    /// `order` is outside `0..=MAX_TRANSPORT_ORDER`.
    OutOfRange {
        /// Declaration-order index of the offending path.
        index: usize,
        /// Rejected authored value.
        order: i64,
    },
    /// Two paths declare the same `order`.
    Duplicate {
        /// Declaration-order index of the first path using the order.
        first: usize,
        /// Declaration-order index of the repeated path.
        second: usize,
        /// Duplicated order.
        order: u32,
    },
}

/// Validate all-or-none, range and uniqueness rules for transport `order` values and return the
/// emission order indices (sorted by `order`, declaration order when no path is ordered).
///
/// `orders` lists every transport path in declaration order (roads, rail, waterways). Values are
/// `Option<i64>` so negative and oversized authored values fail as
/// [`TransportOrderError::OutOfRange`] rather than truncating to `u32`. Format validation maps
/// the reported index back to a section/index location; synthesis maps it to a mode/path
/// error. This is the single owner of the order policy (SHOULD-6); both layers call it.
pub(in crate::schema4) fn resolve_transport_order(
    orders: &[Option<i64>],
) -> Result<Vec<usize>, TransportOrderError> {
    let ordered = orders.iter().any(Option::is_some);
    if !ordered {
        return Ok((0..orders.len()).collect());
    }
    let mut seen: BTreeMap<u32, usize> = BTreeMap::new();
    for (index, raw_order) in orders.iter().enumerate() {
        let Some(order) = *raw_order else {
            return Err(TransportOrderError::Missing { index });
        };
        if !(0..=i64::from(MAX_TRANSPORT_ORDER)).contains(&order) {
            return Err(TransportOrderError::OutOfRange { index, order });
        }
        let order = order as u32;
        if let Some(&first) = seen.get(&order) {
            return Err(TransportOrderError::Duplicate {
                first,
                second: index,
                order,
            });
        }
        seen.insert(order, index);
    }
    let mut emission_order: Vec<usize> = (0..orders.len()).collect();
    emission_order.sort_by_key(|&index| (orders[index].expect("ordered path validated"), index));
    Ok(emission_order)
}

/// Region frame and cross-section state for one [`validate_transport_paths`] call.
struct TransportValidation<'a> {
    location: &'a str,
    region_width: u32,
    region_height: u32,
    half_w: f64,
    half_h: f64,
    seen_ids: BTreeSet<String>,
}

/// Authoring names, class list and parser for one transport section.
#[derive(Clone, Copy)]
struct SectionSpec<'a, C> {
    section: &'a str,
    kind: &'a str,
    class_list: &'a str,
    default_class: Option<C>,
    parse_class: fn(&str) -> Option<C>,
}

const ROAD_CLASS_LIST: &str = "'highway' (default), 'connector', 'bridge', 'ramp', 'access', 'stub', 'city-spur' or 'great-works-access'";
const RAIL_CLASS_LIST: &str = "'rail-a', 'rail-b', 'rail-c' or 'rail-d'";
const WATERWAY_CLASS_LIST: &str = "'water-a', 'water-b' or 'water-c'";

/// Whether `(x, y)` lies inside the region rectangle (`±half`) within [`GEOMETRY_EPSILON`].
pub(in crate::schema4) fn within_region(x: f64, y: f64, half_w: f64, half_h: f64) -> bool {
    x.abs() <= half_w + GEOMETRY_EPSILON && y.abs() <= half_h + GEOMETRY_EPSILON
}

/// Validate `[[roads]]`, `[[rail]]` and `[[waterways]]` with the shared transport contract.
///
/// `location` is the `routes.toml` label (`regions/<name>/routes.toml`). Ids are unique across
/// all three sections; `order`/`zMeters` are validated globally as documented in the module docs.
///
/// # Errors
///
/// Returns [`Schema4Error`] with [`RuleId::InvalidRoadNetwork`] and a section/index field
/// location for an unsafe/duplicate id, unknown or missing class, malformed point list,
/// non-finite/out-of-region point, duplicate consecutive point, invalid/duplicate/partial
/// `order`, or non-finite/out-of-range `zMeters`.
pub(in crate::schema4) fn validate_transport_paths(
    location: &str,
    raw_roads: &[RawTransportPath],
    raw_rail: &[RawTransportPath],
    raw_waterways: &[RawTransportPath],
    region_width: u32,
    region_height: u32,
) -> Result<ValidatedTransportPaths, Schema4Error> {
    let half_w = f64::from(region_width) / 2.0;
    let half_h = f64::from(region_height) / 2.0;
    let mut context = TransportValidation {
        location,
        region_width,
        region_height,
        half_w,
        half_h,
        seen_ids: BTreeSet::new(),
    };
    let road_spec = SectionSpec {
        section: "roads",
        kind: "road",
        class_list: ROAD_CLASS_LIST,
        default_class: Some(RoadClass::Highway),
        parse_class: RoadClass::from_symbol,
    };
    let rail_spec = SectionSpec {
        section: "rail",
        kind: "rail",
        class_list: RAIL_CLASS_LIST,
        default_class: None,
        parse_class: RailClass::from_symbol,
    };
    let waterway_spec = SectionSpec {
        section: "waterways",
        kind: "waterway",
        class_list: WATERWAY_CLASS_LIST,
        default_class: None,
        parse_class: WaterClass::from_symbol,
    };
    let mut roads = validate_section(&mut context, &road_spec, raw_roads)?;
    let mut rail = validate_section(&mut context, &rail_spec, raw_rail)?;
    let mut waterways = validate_section(&mut context, &waterway_spec, raw_waterways)?;
    let counts = [roads.len(), rail.len(), waterways.len()];
    let mut raw_orders: Vec<Option<i64>> = Vec::with_capacity(counts.iter().sum());
    raw_orders.extend(roads.iter().map(|path| path.order));
    raw_orders.extend(rail.iter().map(|path| path.order));
    raw_orders.extend(waterways.iter().map(|path| path.order));
    // Shared order policy: all-or-none, 0..=4095 and unique across all three sections.
    resolve_transport_order(&raw_orders).map_err(|error| order_error(location, counts, error))?;
    let order_u32 = |order: Option<i64>| order.map(|value| value as u32);
    let roads = roads
        .drain(..)
        .map(|path| RegionRoad {
            id: path.id,
            class: path.class,
            points: path.points,
            order: order_u32(path.order),
            z_meters: path.z_meters,
        })
        .collect();
    let rail = rail
        .drain(..)
        .map(|path| RegionRail {
            id: path.id,
            class: path.class,
            points: path.points,
            order: order_u32(path.order),
            z_meters: path.z_meters,
        })
        .collect();
    let waterways = waterways
        .drain(..)
        .map(|path| RegionWaterway {
            id: path.id,
            class: path.class,
            points: path.points,
            order: order_u32(path.order),
            z_meters: path.z_meters,
        })
        .collect();
    Ok(ValidatedTransportPaths {
        roads,
        rail,
        waterways,
    })
}

/// `section[index]` label for a declaration-order transport path index.
fn short_section_location(counts: [usize; 3], index: usize) -> String {
    if index < counts[0] {
        format!("roads[{index}]")
    } else if index < counts[0] + counts[1] {
        format!("rail[{}]", index - counts[0])
    } else {
        format!("waterways[{}]", index - counts[0] - counts[1])
    }
}

/// Map one shared [`TransportOrderError`] to a `routes.toml` field location.
fn order_error(location: &str, counts: [usize; 3], error: TransportOrderError) -> Schema4Error {
    let field =
        |index: usize| format!("{location}:{}.order", short_section_location(counts, index));
    match error {
        TransportOrderError::Missing { index } => Schema4Error::new(
            RuleId::InvalidRoadNetwork,
            field(index),
            "all transport paths must declare `order` when any path does (or omit it on every path); order is unique across roads, rail and waterways",
        ),
        TransportOrderError::OutOfRange { index, order } => Schema4Error::new(
            RuleId::InvalidRoadNetwork,
            field(index),
            format!(
                "order {order} is outside 0..={MAX_TRANSPORT_ORDER}; order values are unique across roads, rail and waterways"
            ),
        ),
        TransportOrderError::Duplicate {
            first,
            second,
            order,
        } => Schema4Error::new(
            RuleId::InvalidRoadNetwork,
            field(second),
            format!(
                "order {order} is also used by {}; order values must be unique across roads, rail and waterways",
                short_section_location(counts, first)
            ),
        ),
    }
}

/// Validate one transport section (`roads`, `rail` or `waterways`) with the shared rules.
///
fn validate_section<C: Copy>(
    context: &mut TransportValidation<'_>,
    spec: &SectionSpec<'_, C>,
    raw_paths: &[RawTransportPath],
) -> Result<Vec<ValidatedPath<C>>, Schema4Error> {
    let (location, region_width, region_height, half_w, half_h, seen_ids) = (
        context.location,
        context.region_width,
        context.region_height,
        context.half_w,
        context.half_h,
        &mut context.seen_ids,
    );
    let SectionSpec {
        section,
        kind,
        class_list,
        default_class,
        parse_class,
    } = *spec;
    let mut paths = Vec::with_capacity(raw_paths.len());
    for (index, raw) in raw_paths.iter().enumerate() {
        let path_location = format!("{location}:{section}[{index}]");
        let id = match raw.id.as_deref() {
            Some(value) => {
                let trimmed = value.trim();
                if !is_safe_identifier(trimmed) {
                    return Err(Schema4Error::new(
                        RuleId::InvalidRoadNetwork,
                        format!("{path_location}.id"),
                        format!(
                            "{kind} id '{value}' must be a non-empty identifier of [A-Za-z0-9._-]"
                        ),
                    ));
                }
                if !seen_ids.insert(trimmed.to_string()) {
                    return Err(Schema4Error::new(
                        RuleId::InvalidRoadNetwork,
                        format!("{path_location}.id"),
                        format!(
                            "{kind} id '{trimmed}' is used more than once; ids are unique across roads, rail and waterways"
                        ),
                    ));
                }
                Some(trimmed.to_string())
            }
            None => None,
        };
        let class = match raw.class.as_deref().map(str::trim) {
            Some(symbol) => parse_class(symbol).ok_or_else(|| {
                Schema4Error::new(
                    RuleId::InvalidRoadNetwork,
                    format!("{path_location}.class"),
                    format!("unknown {kind} class '{symbol}'; expected {class_list}"),
                )
            })?,
            None => default_class.ok_or_else(|| {
                Schema4Error::new(
                    RuleId::InvalidRoadNetwork,
                    format!("{path_location}.class"),
                    format!("{kind} entry needs a class; expected {class_list}"),
                )
            })?,
        };
        let order = raw.order;
        let z_meters = match raw.z_meters {
            Some(z) => {
                if !z.is_finite() {
                    return Err(Schema4Error::new(
                        RuleId::InvalidRoadNetwork,
                        format!("{path_location}.zMeters"),
                        format!("{kind} zMeters must be finite metres (got {z})"),
                    ));
                }
                if !(TRANSPORT_Z_MIN_METERS..=TRANSPORT_Z_MAX_METERS).contains(&z) {
                    return Err(Schema4Error::new(
                        RuleId::InvalidRoadNetwork,
                        format!("{path_location}.zMeters"),
                        format!(
                            "{kind} zMeters {z} is outside the supported transport elevation range {TRANSPORT_Z_MIN_METERS}..={TRANSPORT_Z_MAX_METERS} m"
                        ),
                    ));
                }
                Some(z)
            }
            None => None,
        };
        if raw.points.len() < 2 {
            return Err(Schema4Error::new(
                RuleId::InvalidRoadNetwork,
                format!("{path_location}.points"),
                format!(
                    "{kind} '{}' needs at least two points (got {})",
                    id.as_deref().unwrap_or("<unnamed>"),
                    raw.points.len()
                ),
            ));
        }
        for (point_index, point) in raw.points.iter().enumerate() {
            if !point[0].is_finite() || !point[1].is_finite() {
                return Err(Schema4Error::new(
                    RuleId::InvalidRoadNetwork,
                    format!("{path_location}.points[{point_index}]"),
                    format!(
                        "{kind} point must be finite region-page metres (got [{}, {}])",
                        point[0], point[1]
                    ),
                ));
            }
            if !within_region(point[0], point[1], half_w, half_h) {
                return Err(Schema4Error::new(
                    RuleId::InvalidRoadNetwork,
                    format!("{path_location}.points[{point_index}]"),
                    format!(
                        "{kind} point [{}, {}] lies outside the region ({} x {} m, origin at region center)",
                        point[0],
                        point[1],
                        f64::from(region_width),
                        f64::from(region_height)
                    ),
                ));
            }
            if point_index > 0 {
                let previous = raw.points[point_index - 1];
                if (point[0] - previous[0]).abs() <= GEOMETRY_EPSILON
                    && (point[1] - previous[1]).abs() <= GEOMETRY_EPSILON
                {
                    return Err(Schema4Error::new(
                        RuleId::InvalidRoadNetwork,
                        format!("{path_location}.points[{point_index}]"),
                        format!("consecutive {kind} points must be distinct (zero-length segment)"),
                    ));
                }
            }
        }
        paths.push(ValidatedPath {
            id,
            class,
            points: raw.points.clone(),
            order,
            z_meters,
        });
    }
    Ok(paths)
}
