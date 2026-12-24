#![forbid(unsafe_code)]

//! Regional transport network: roads, rail, waterways, city portals, edge markers and road-graph
//! connectivity.
//!
//! `regions/<region>/routes.toml` may author a **region-page transport network** in canonical
//! region-space metres (origin at the region centre, `+x` east, `+y` north — the same convention
//! as `region.toml` `[map]`):
//!
//! ```toml
//! [[roads]]                   # road graph: connectivity, portals, edge markers, Great Works, trade
//! id = "a-spine"              # optional, unique across roads/rail/waterways
//! class = "highway"           # "highway" (default) | "connector" | "bridge" | "ramp" | "access" | "stub" | "city-spur" | "great-works-access"
//! order = 0                   # optional 0..=4095, unique across every transport path
//! zMeters = -846.0            # optional per-path elevation (-4096..=4096)
//! points = [[-10240.0, -16384.0], [-10240.0, 16384.0]]
//!
//! [[rail]]                    # additive EcoPathSet-only rail path; requires >= 1 [[roads]]
//! id = "rail-north"
//! class = "rail-a"            # required: "rail-a" | "rail-b" | "rail-c" | "rail-d"
//! order = 15
//! points = [[-2048.0, 0.0], [2048.0, 0.0]]
//!
//! [[waterways]]               # additive EcoPathSet-only waterway path; requires >= 1 [[roads]]
//! id = "channel"
//! class = "water-a"           # required: "water-a" | "water-b" | "water-c"
//! order = 16
//! points = [[-2048.0, 512.0], [2048.0, 512.0]]
//!
//! [[portals]]                 # optional per-city RoadPortal (region coords)
//! city = "a1"
//! xMeters = -10240.0
//! yMeters = 12288.0
//!
//! [[edgeMarkers]]             # optional explicit markers (road endpoints in the border band auto-derive)
//! xMeters = -10240.0
//! yMeters = -16384.0
//! ```
//!
//! The symbolic-to-native entry table, authoring classes, `order`/`zMeters` rules and shared path
//! validation live in [`super::transport`]. `[[rail]]` and `[[waterways]]` are additive EcoPathSet
//! paths only: they never enter the road graph, portal/edge-marker attachment, Great Work
//! attachment or trade rows. They require at least one `[[roads]]` entry and `[map]`.
//!
//! # Geometry model
//!
//! A road is a polyline; consecutive points form segments. The validator builds a **planar graph**
//! from every road segment: proper crossings and endpoints/T-junctions lying on another segment
//! split the segments into graph edges at the intersection point (geometric tolerance
//! `1e-6` m, node identity quantised to `1 mm`). Connected components are computed with a
//! deterministic union-find; a road's component is the component of its first segment.
//!
//! Attachments use the nearest point on that graph (perpendicular foot, clamped to the segment):
//!
//! * **city portal** — every city of a region with an authored road network has exactly one
//!   `RoadPortal` position. A portal attaches only to a **portal-attachable** road segment:
//!   `highway`/`connector`, `bridge`, `ramp` and `stub` ([`RoadClass::is_portal_attachable`],
//!   backed by [`super::transport::is_portal_attachable_entry`]); `access`, `city-spur` and
//!   `great-works-access` participate in the road graph and edge-marker trail but cannot host a
//!   portal. Authored `[[portals]]` must lie within [`PORTAL_ROAD_TOLERANCE_METERS`] (1 m) of a
//!   portal-attachable segment or vertex; an authored portal on a non-attachable road class is
//!   rejected with `invalid-road-network` rather than deferred to synthesis. When a city has no
//!   authored portal the default is the perpendicular foot of the city's map-box centre on the
//!   nearest portal-attachable road, provided that road is within
//!   [`PORTAL_DERIVATION_MAX_DISTANCE_METERS`] (4096 m); it attaches to that road's component.
//!   A city with no portal-attachable road within that distance fails validation. Synthesis
//!   derives portal rotation only from the same attachable set, so every valid portal is
//!   attachable at plan time.
//! * **Great Work slot** — a slot attaches to the road component when its centre is within
//!   [`GREAT_WORK_ROAD_TOLERANCE_METERS`] (512 m) of the graph; otherwise it is reported as
//!   unattached (`None`) and has no city/GW trade rows (the Vanilla Caspiar slots sit 101–119 m
//!   from a road node, so a road through or beside the site attaches it).
//! * **edge marker** — a border-band marker makes its component **external**. Authored
//!   `[[edgeMarkers]]` must lie in the outer border band (`|x| >= 0.96 * width/2` or
//!   `|y| >= 0.96 * height/2`, [`EDGE_MARKER_BORDER_FRACTION`]) and within
//!   [`EDGE_MARKER_ROAD_TOLERANCE_METERS`] (512 m) of the graph. Road polyline **endpoints** in
//!   that band derive a marker automatically (the Vanilla 0x22DD0345 endpoint convention); a road
//!   crossing the border without ending there needs an explicit `[[edgeMarkers]]` entry.
//!
//! # EGB consumption
//!
//! This module is the format-side contract for `region-egb`: [`RegionRoads`] exposes the authored
//! road polylines (`roads`), additive rail/water paths (`rail`, `waterways`), portal positions and
//! edge-marker positions in region coordinates plus the derived [`RegionConnectivity`]; Great
//! Work positions live on `RegionMap::great_works` (see [`super::RegionMapGreatWork`]). See
//! `docs/formats/region-mods.md` "Regional road network, portals, Great Works and routes
//! (`routes.toml`)".
//!
//! # Validation
//!
//! Every failure is [`RuleId::InvalidRoadNetwork`] with a field-specific location: malformed or
//! out-of-region path points, unknown/duplicate portal cities, an authored portal on a
//! non-portal-attachable road class (`access`, `city-spur`, `great-works-access`) or beyond
//! tolerance of a portal-attachable road, an edge marker off the road graph beyond tolerance,
//! an edge marker outside the border band, a missing `[map]` when a transport path is authored,
//! rail/waterways without any road, or portals/edge markers without any road. Rail/waterway
//! paths share the road path validation (ids, classes, points, `order`, `zMeters`); see
//! [`super::transport`].

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;

use super::transport::{
    GEOMETRY_EPSILON, RawTransportPath, RegionRail, RegionRoad, RegionWaterway, RoadClass,
    validate_transport_paths, within_region,
};
use super::*;

/// Maximum distance (region-page metres) an authored `[[portals]]` entry may be from a
/// **portal-attachable** road segment or vertex (`highway`/`connector`, `bridge`, `ramp`, `stub`).
///
/// This matches EGB synthesis, which attaches a `RoadPortal` when the portal lies within
/// `PORTAL_ON_ROAD_TOLERANCE_METERS` (1.001 m: the 1 m rule plus a 1 mm f32-rounding margin) of a
/// portal-attachable segment; validation (1 m + 1e-6 in f64) and synthesis therefore accept the
/// same band and the same class set. Derived default portals lie exactly on a portal-attachable
/// road.
pub const PORTAL_ROAD_TOLERANCE_METERS: f64 = 1.0;

/// Maximum distance (region-page metres) from a city's map-box centre to the nearest
/// portal-attachable road for the derived default portal (`city centre on its spine`): 4096 m
/// (half of an 8 km city).
pub const PORTAL_DERIVATION_MAX_DISTANCE_METERS: f64 = 4096.0;

/// Maximum distance (region-page metres) from a Great Work slot centre to the nearest road for the
/// slot to attach to that road component (Vanilla Caspiar slots sit 101–119 m from a road node).
pub const GREAT_WORK_ROAD_TOLERANCE_METERS: f64 = 512.0;

/// Maximum distance (region-page metres) an authored edge marker may be from the road graph.
pub const EDGE_MARKER_ROAD_TOLERANCE_METERS: f64 = 512.0;

/// Edge markers must lie in the outer border band: |x| ≥ fraction × region width / 2 or
/// |y| ≥ fraction × region height / 2. `0.96` → 15728.64 m from the centre of a 32 768 m region
/// (the play-area border band; DESIGN §3.2 uses the ±16384 m border endpoints).
pub const EDGE_MARKER_BORDER_FRACTION: f64 = 0.96;

/// Parameter tolerance for split-point deduplication along one segment.
const PARAM_EPSILON: f64 = 1e-9;

/// Node coordinate quantisation: 1 mm (0.001 m) grid for graph node identity.
const NODE_QUANTISATION: f64 = 1000.0;

/// How a city's RoadPortal position was determined.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortalSource {
    /// Authored `[[portals]]` entry (validated within [`PORTAL_ROAD_TOLERANCE_METERS`] of a
    /// portal-attachable road segment or vertex).
    Authored,
    /// Default: perpendicular foot of the city's map-box centre on the nearest portal-attachable
    /// road.
    Derived,
}

/// One city's RoadPortal position in region-page metres (origin at the region centre).
///
/// The city-local portal position for a city state is `(x_meters - city_x, y_meters - city_y)`
/// using that city's `[[map.cities]]` centre.
#[derive(Debug, Clone, PartialEq)]
pub struct CityPortal {
    /// City name (matches a `[[map.cities]]` entry and a city folder).
    pub city: String,
    /// Portal X in region-page metres.
    pub x_meters: f64,
    /// Portal Y in region-page metres.
    pub y_meters: f64,
    /// Whether the author supplied the position or it was derived.
    pub source: PortalSource,
}

/// Where an edge marker came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EdgeMarkerSource {
    /// Authored `[[edgeMarkers]]` entry.
    Authored,
    /// Derived from a road polyline endpoint in the border band.
    RoadEndpoint {
        /// Index into [`RegionRoads::roads`].
        road_index: usize,
        /// Index of the endpoint point in [`RegionRoad::points`] (`0` or `len - 1`).
        end_index: usize,
    },
}

/// One external-access edge marker in region-page metres (origin at the region centre).
#[derive(Debug, Clone, PartialEq)]
pub struct EdgeMarker {
    /// Marker X in region-page metres (in the border band).
    pub x_meters: f64,
    /// Marker Y in region-page metres (in the border band).
    pub y_meters: f64,
    /// Whether the author supplied the marker or it was derived from a road endpoint.
    pub source: EdgeMarkerSource,
}

/// One connected component of the region road graph and the sites attached to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectivityComponent {
    /// Indices into [`RegionRoads::roads`] whose first segment belongs to this component.
    pub roads: Vec<usize>,
    /// Cities in region city order whose portal attaches to this component.
    pub cities: Vec<String>,
    /// Great Work slot indices (declaration order) attached to this component.
    pub great_works: Vec<usize>,
    /// `true` when at least one edge marker attaches to this component (external access).
    pub has_external: bool,
}

/// Derived road-graph connectivity: components, city attachments, Great Work attachments and
/// external access. Cities↔cities, cities↔Great Works and cities↔external reachability are all
/// "same component" queries (plus an edge marker for external).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegionConnectivity {
    components: Vec<ConnectivityComponent>,
    city_order: Vec<String>,
    city_components: BTreeMap<String, usize>,
    great_work_components: Vec<Option<usize>>,
}

impl RegionConnectivity {
    /// Connected components in deterministic (minimum graph-node id) order.
    pub fn components(&self) -> &[ConnectivityComponent] {
        &self.components
    }

    /// Number of connected components in the road graph.
    pub fn component_count(&self) -> usize {
        self.components.len()
    }

    /// Cities in region city order (`[[map.cities]]` order).
    pub fn city_order(&self) -> &[String] {
        &self.city_order
    }

    /// Component index a city's portal attaches to, or `None` when the city is not attached.
    pub fn city_component(&self, city: &str) -> Option<usize> {
        self.city_components.get(city).copied()
    }

    /// Component index Great Work slot `index` attaches to, or `None` when no road is within
    /// [`GREAT_WORK_ROAD_TOLERANCE_METERS`].
    pub fn great_work_component(&self, index: usize) -> Option<usize> {
        self.great_work_components.get(index).copied().flatten()
    }

    /// Whether two cities are road-connected (same component). A city reaches itself when attached.
    pub fn city_reaches_city(&self, from: &str, to: &str) -> bool {
        match (self.city_component(from), self.city_component(to)) {
            (Some(a), Some(b)) => a == b,
            _ => false,
        }
    }

    /// Whether a city's portal and a Great Work slot attach to the same road component.
    pub fn city_reaches_great_work(&self, city: &str, great_work: usize) -> bool {
        match (
            self.city_component(city),
            self.great_work_component(great_work),
        ) {
            (Some(a), Some(b)) => a == b,
            _ => false,
        }
    }

    /// Whether a Great Work slot and a city attach to the same road component.
    pub fn great_work_reaches_city(&self, great_work: usize, city: &str) -> bool {
        self.city_reaches_great_work(city, great_work)
    }

    /// Whether two Great Work slots attach to the same road component.
    pub fn great_work_reaches_great_work(&self, from: usize, to: usize) -> bool {
        match (
            self.great_work_component(from),
            self.great_work_component(to),
        ) {
            (Some(a), Some(b)) => a == b,
            _ => false,
        }
    }

    /// Whether a city reaches the region border (its component has at least one edge marker).
    pub fn city_reaches_external(&self, city: &str) -> bool {
        self.city_component(city)
            .is_some_and(|component| self.components[component].has_external)
    }

    /// Whether a Great Work slot reaches the region border (same component as an edge marker).
    pub fn great_work_reaches_external(&self, great_work: usize) -> bool {
        self.great_work_component(great_work)
            .is_some_and(|component| self.components[component].has_external)
    }

    /// Cities in region city order road-connected to Great Work slot `index`.
    pub fn connected_cities_of_great_work(&self, great_work: usize) -> Vec<String> {
        self.city_order
            .iter()
            .filter(|city| self.city_reaches_great_work(city, great_work))
            .cloned()
            .collect()
    }

    /// Great Work slot indices (declaration order) road-connected to `city`.
    pub fn great_works_reachable_from(&self, city: &str) -> Vec<usize> {
        (0..self.great_work_components.len())
            .filter(|index| self.city_reaches_great_work(city, *index))
            .collect()
    }

    /// Other cities (region city order, excluding `city`) road-connected to `city`.
    pub fn cities_reachable_from(&self, city: &str) -> Vec<String> {
        self.city_order
            .iter()
            .filter(|other| other.as_str() != city && self.city_reaches_city(city, other))
            .cloned()
            .collect()
    }

    /// Unordered road-connected city pairs in region city order (`i < j`): the static reachability
    /// matrix used by fixtures and the offline verifier.
    pub fn reachable_city_pairs(&self) -> Vec<(String, String)> {
        let mut pairs = Vec::new();
        for (i, first) in self.city_order.iter().enumerate() {
            for second in &self.city_order[i + 1..] {
                if self.city_reaches_city(first, second) {
                    pairs.push((first.clone(), second.clone()));
                }
            }
        }
        pairs
    }
}

/// Validated regional road network, portal/edge-marker placement and derived connectivity
/// (`routes.toml` `[[roads]]`, `[[rail]]`, `[[waterways]]`, `[[portals]]`, `[[edgeMarkers]]`).
#[derive(Debug, Clone, PartialEq)]
pub struct RegionRoads {
    /// Authored roads in declaration order.
    pub roads: Vec<RegionRoad>,
    /// Authored rail paths in declaration order (additive EcoPathSet paths; not in the road graph).
    pub rail: Vec<RegionRail>,
    /// Authored waterway paths in declaration order (additive EcoPathSet paths; not in the road graph).
    pub waterways: Vec<RegionWaterway>,
    /// One portal per city in `[[map.cities]]` order (authored or derived).
    pub portals: Vec<CityPortal>,
    /// Edge markers: authored markers in declaration order, then derived road-endpoint markers.
    pub edge_markers: Vec<EdgeMarker>,
    /// Derived connectivity (components, attachments, external access).
    pub connectivity: RegionConnectivity,
}

impl RegionRoads {
    /// Portal of `city`, when the city has one (always true for an authored road network).
    pub fn portal_for(&self, city: &str) -> Option<&CityPortal> {
        self.portals.iter().find(|portal| portal.city == city)
    }

    /// Roads of one class in declaration order (EGB emission helper).
    pub fn roads_of_class(&self, class: RoadClass) -> impl Iterator<Item = &RegionRoad> {
        self.roads.iter().filter(move |road| road.class == class)
    }

    /// Rail paths of one class in declaration order.
    pub fn rail_of_class(
        &self,
        class: super::transport::RailClass,
    ) -> impl Iterator<Item = &RegionRail> {
        self.rail.iter().filter(move |path| path.class == class)
    }

    /// Waterway paths of one class in declaration order.
    pub fn waterways_of_class(
        &self,
        class: super::transport::WaterClass,
    ) -> impl Iterator<Item = &RegionWaterway> {
        self.waterways
            .iter()
            .filter(move |path| path.class == class)
    }
}

/// Strict `[[portals]]` authoring entry (`routes.toml`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct RawPortal {
    /// City name (must name a city of the region; one portal per city).
    pub(super) city: String,
    /// Portal X in region-page metres.
    pub(super) x_meters: f64,
    /// Portal Y in region-page metres.
    pub(super) y_meters: f64,
}

/// Strict `[[edgeMarkers]]` authoring entry (`routes.toml`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct RawEdgeMarker {
    /// Marker X in region-page metres (must lie in the 0.96 border band).
    pub(super) x_meters: f64,
    /// Marker Y in region-page metres (must lie in the 0.96 border band).
    pub(super) y_meters: f64,
}

/// Region frame and city/Great Works context for road-network validation.
pub(super) struct RoadNetworkFrame<'a> {
    /// Region width in metres (region-page frame).
    pub(super) region_width: u32,
    /// Region height in metres (region-page frame).
    pub(super) region_height: u32,
    /// `[[map.cities]]` order `(name, xMeters, yMeters)`.
    pub(super) city_centres: &'a [(String, f64, f64)],
    /// Validated Great Works slots in declaration order.
    pub(super) great_works: &'a [RegionMapGreatWork],
}

/// Validate the authored road network, portals, edge markers and derive connectivity.
///
/// `location` is the `routes.toml` label (`regions/<name>/routes.toml`); `city_centres` is the
/// `[[map.cities]]` order `(name, xMeters, yMeters)`; `great_works` are the validated Great Work
/// slots in declaration order (bundled in `frame`). `raw_roads`/`raw_rail`/`raw_waterways` are the
/// authored transport sections; rails/waterways are additive and require at least one road.
/// Returns `None` when no road is authored (portals/edge markers/rail/waterways without a road are
/// rejected). Every failure is [`RuleId::InvalidRoadNetwork`].
///
/// # Errors
///
/// Returns [`Schema4Error`] for a malformed/out-of-region transport path (road, rail or waterway),
/// an unsafe/duplicate transport id, unknown/missing class, invalid/duplicate/partial `order`, or
/// invalid `zMeters`; an unknown/duplicate portal city, a portal or edge marker too far from the
/// road graph, an edge marker outside the border band, a city with no road within
/// [`PORTAL_DERIVATION_MAX_DISTANCE_METERS`], rail/waterways without a road, or portals/edge
/// markers without any road.
pub(super) fn validate_road_network(
    location: &str,
    raw_roads: &[RawTransportPath],
    raw_rail: &[RawTransportPath],
    raw_waterways: &[RawTransportPath],
    raw_portals: &[RawPortal],
    raw_edge_markers: &[RawEdgeMarker],
    frame: RoadNetworkFrame<'_>,
) -> Result<Option<RegionRoads>, Schema4Error> {
    let RoadNetworkFrame {
        region_width,
        region_height,
        city_centres,
        great_works,
    } = frame;
    if raw_roads.is_empty() {
        if !raw_portals.is_empty() {
            return Err(Schema4Error::new(
                RuleId::InvalidRoadNetwork,
                format!("{location}:portals"),
                "[[portals]] require at least one [[roads]] entry: a portal must sit on/near the regional road graph",
            ));
        }
        if !raw_edge_markers.is_empty() {
            return Err(Schema4Error::new(
                RuleId::InvalidRoadNetwork,
                format!("{location}:edgeMarkers"),
                "[[edgeMarkers]] require at least one [[roads]] entry: an edge marker must mark a road reaching the region border band",
            ));
        }
        if !raw_rail.is_empty() {
            return Err(Schema4Error::new(
                RuleId::InvalidRoadNetwork,
                format!("{location}:rail"),
                "[[rail]] require at least one [[roads]] entry: rail paths are additive to the regional road network (rail never creates road connectivity)",
            ));
        }
        if !raw_waterways.is_empty() {
            return Err(Schema4Error::new(
                RuleId::InvalidRoadNetwork,
                format!("{location}:waterways"),
                "[[waterways]] require at least one [[roads]] entry: waterway paths are additive to the regional road network (waterways never create road connectivity)",
            ));
        }
        return Ok(None);
    }

    let half_w = f64::from(region_width) / 2.0;
    let half_h = f64::from(region_height) / 2.0;
    let validated = validate_transport_paths(
        location,
        raw_roads,
        raw_rail,
        raw_waterways,
        region_width,
        region_height,
    )?;
    let roads = validated.roads;
    let rail = validated.rail;
    let waterways = validated.waterways;

    let Some(graph) = RoadGraph::build(&roads) else {
        return Err(Schema4Error::new(
            RuleId::InvalidRoadNetwork,
            format!("{location}:roads"),
            "the road network has no segment; each road needs at least two points",
        ));
    };
    let cell_location = |index: usize| format!("{location}:portals[{index}]");

    // Authored portals: known city, finite, in-region, within tolerance of the road graph.
    let city_names: BTreeSet<&str> = city_centres
        .iter()
        .map(|(name, ..)| name.as_str())
        .collect();
    let mut authored_portals: BTreeMap<String, (f64, f64)> = BTreeMap::new();
    for (index, raw) in raw_portals.iter().enumerate() {
        let portal_location = cell_location(index);
        let city = raw.city.trim();
        if city.is_empty() || !city_names.contains(city) {
            return Err(Schema4Error::new(
                RuleId::InvalidRoadNetwork,
                format!("{portal_location}.city"),
                format!(
                    "portal names '{}' which is not a city of this region (cities: {})",
                    raw.city,
                    city_centres
                        .iter()
                        .map(|(name, ..)| name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            ));
        }
        if authored_portals.contains_key(city) {
            return Err(Schema4Error::new(
                RuleId::InvalidRoadNetwork,
                format!("{portal_location}.city"),
                format!("city '{city}' has more than one [[portals]] entry"),
            ));
        }
        if !raw.x_meters.is_finite() || !raw.y_meters.is_finite() {
            return Err(Schema4Error::new(
                RuleId::InvalidRoadNetwork,
                format!("{portal_location}.xMeters"),
                format!(
                    "portal position for city '{city}' must be finite region-page metres (got xMeters={}, yMeters={})",
                    raw.x_meters, raw.y_meters
                ),
            ));
        }
        if !within_region(raw.x_meters, raw.y_meters, half_w, half_h) {
            return Err(Schema4Error::new(
                RuleId::InvalidRoadNetwork,
                format!("{portal_location}.xMeters"),
                format!(
                    "portal for city '{city}' at ({}, {}) lies outside the region ({} x {} m, origin at region center)",
                    raw.x_meters,
                    raw.y_meters,
                    f64::from(region_width),
                    f64::from(region_height)
                ),
            ));
        }
        let nearest_attachable = graph.nearest_attachable(raw.x_meters, raw.y_meters);
        let attachable_distance =
            nearest_attachable.map_or(f64::INFINITY, |nearest| nearest.distance);
        if attachable_distance > PORTAL_ROAD_TOLERANCE_METERS + GEOMETRY_EPSILON {
            let nearest = graph.nearest(raw.x_meters, raw.y_meters);
            let message = if let Some(nearest) = nearest.filter(|nearest| {
                nearest.distance <= PORTAL_ROAD_TOLERANCE_METERS + GEOMETRY_EPSILON
            }) {
                let class = roads[nearest.road].class;
                format!(
                    "portal for city '{city}' at ({}, {}) lies on road class '{}', which cannot host a portal; an authored portal must lie within {PORTAL_ROAD_TOLERANCE_METERS} m of a portal-attachable road segment or vertex (portals attach only to highway, connector, bridge, ramp and stub; access, city-spur and great-works-access participate in road connectivity and edge markers but cannot host a portal; omit [[portals]] to derive the default point on the nearest portal-attachable road)",
                    raw.x_meters,
                    raw.y_meters,
                    class.as_str()
                )
            } else if nearest_attachable.is_some() {
                format!(
                    "portal for city '{city}' at ({}, {}) is {attachable_distance:.2} m from the nearest road; an authored portal must lie on a road graph within {PORTAL_ROAD_TOLERANCE_METERS} m of a portal-attachable road segment or vertex (portals attach only to highway, connector, bridge, ramp and stub; access, city-spur and great-works-access cannot host a portal; omit [[portals]] to derive the default point on the nearest portal-attachable road)",
                    raw.x_meters, raw.y_meters
                )
            } else {
                format!(
                    "portal for city '{city}' at ({}, {}) cannot attach: no portal-attachable road is authored (portals attach only to highway, connector, bridge, ramp and stub; access, city-spur and great-works-access cannot host a portal)",
                    raw.x_meters, raw.y_meters
                )
            };
            return Err(Schema4Error::new(
                RuleId::InvalidRoadNetwork,
                format!("{portal_location}.xMeters"),
                message,
            ));
        }
        authored_portals.insert(city.to_string(), (raw.x_meters, raw.y_meters));
    }

    let mut portals = Vec::with_capacity(city_centres.len());
    for (city, city_x, city_y) in city_centres {
        if let Some((x, y)) = authored_portals.get(city) {
            portals.push(CityPortal {
                city: city.clone(),
                x_meters: *x,
                y_meters: *y,
                source: PortalSource::Authored,
            });
            continue;
        }
        let nearest = match graph.nearest_attachable(*city_x, *city_y) {
            Some(nearest)
                if nearest.distance <= PORTAL_DERIVATION_MAX_DISTANCE_METERS + GEOMETRY_EPSILON =>
            {
                nearest
            }
            nearest_attachable => {
                let nearest_any = graph.nearest(*city_x, *city_y);
                let detail = match nearest_attachable {
                    Some(nearest) => format!(
                        "nearest portal-attachable road is {:.1} m away",
                        nearest.distance
                    ),
                    None => "no portal-attachable road is authored".to_string(),
                };
                let nearest_any_distance =
                    nearest_any.map_or(f64::INFINITY, |nearest| nearest.distance);
                return Err(Schema4Error::new(
                    RuleId::InvalidRoadNetwork,
                    format!("{location}:portals"),
                    format!(
                        "city '{city}' has no road within {PORTAL_DERIVATION_MAX_DISTANCE_METERS} m of its map-box centre ({city_x}, {city_y}) that can host a portal ({detail}; nearest road is {nearest_any_distance:.1} m away; portals attach only to highway, connector, bridge, ramp and stub; access, city-spur and great-works-access cannot host a portal); add a portal-attachable road or author an explicit [[portals]] entry on one"
                    ),
                ));
            }
        };
        portals.push(CityPortal {
            city: city.clone(),
            x_meters: nearest.point[0],
            y_meters: nearest.point[1],
            source: PortalSource::Derived,
        });
    }

    // Edge markers: authored (band + on/near road) and derived (road endpoints in band).
    let mut edge_markers: Vec<EdgeMarker> = Vec::new();
    let mut marker_components: Vec<usize> = Vec::new();
    let mut marker_points: BTreeSet<(i64, i64)> = BTreeSet::new();
    for (index, raw) in raw_edge_markers.iter().enumerate() {
        let marker_location = format!("{location}:edgeMarkers[{index}]");
        if !raw.x_meters.is_finite() || !raw.y_meters.is_finite() {
            return Err(Schema4Error::new(
                RuleId::InvalidRoadNetwork,
                format!("{marker_location}.xMeters"),
                format!(
                    "edge marker must be finite region-page metres (got xMeters={}, yMeters={})",
                    raw.x_meters, raw.y_meters
                ),
            ));
        }
        if !within_region(raw.x_meters, raw.y_meters, half_w, half_h) {
            return Err(Schema4Error::new(
                RuleId::InvalidRoadNetwork,
                format!("{marker_location}.xMeters"),
                format!(
                    "edge marker at ({}, {}) lies outside the region ({} x {} m, origin at region center)",
                    raw.x_meters,
                    raw.y_meters,
                    f64::from(region_width),
                    f64::from(region_height)
                ),
            ));
        }
        if !in_border_band(raw.x_meters, raw.y_meters, half_w, half_h) {
            return Err(Schema4Error::new(
                RuleId::InvalidRoadNetwork,
                format!("{marker_location}.xMeters"),
                format!(
                    "edge marker at ({}, {}) is outside the {EDGE_MARKER_BORDER_FRACTION} border band (must satisfy |x| >= {:.2} or |y| >= {:.2} for a {} x {} m region; origin at region center)",
                    raw.x_meters,
                    raw.y_meters,
                    EDGE_MARKER_BORDER_FRACTION * half_w,
                    EDGE_MARKER_BORDER_FRACTION * half_h,
                    region_width,
                    region_height
                ),
            ));
        }
        let Some(nearest) = graph.nearest(raw.x_meters, raw.y_meters) else {
            return Err(Schema4Error::new(
                RuleId::InvalidRoadNetwork,
                format!("{marker_location}.xMeters"),
                "edge marker cannot attach: the road network has no segment",
            ));
        };
        if nearest.distance > EDGE_MARKER_ROAD_TOLERANCE_METERS + GEOMETRY_EPSILON {
            return Err(Schema4Error::new(
                RuleId::InvalidRoadNetwork,
                format!("{marker_location}.xMeters"),
                format!(
                    "edge marker at ({}, {}) is {:.1} m from the nearest road; a marker must lie within {EDGE_MARKER_ROAD_TOLERANCE_METERS} m of the road graph",
                    raw.x_meters, raw.y_meters, nearest.distance
                ),
            ));
        }
        let key = quantize(raw.x_meters, raw.y_meters);
        if !marker_points.insert(key) {
            return Err(Schema4Error::new(
                RuleId::InvalidRoadNetwork,
                format!("{marker_location}.xMeters"),
                format!(
                    "duplicate edge marker at ({}, {}); each marker position may be listed once",
                    raw.x_meters, raw.y_meters
                ),
            ));
        }
        edge_markers.push(EdgeMarker {
            x_meters: raw.x_meters,
            y_meters: raw.y_meters,
            source: EdgeMarkerSource::Authored,
        });
        marker_components.push(nearest.component);
    }
    for (road_index, road) in roads.iter().enumerate() {
        for end_index in [0, road.points.len() - 1] {
            let point = road.points[end_index];
            if !in_border_band(point[0], point[1], half_w, half_h) {
                continue;
            }
            let key = quantize(point[0], point[1]);
            if !marker_points.insert(key) {
                continue;
            }
            let Some(component) = graph.component_at(point[0], point[1]) else {
                continue;
            };
            edge_markers.push(EdgeMarker {
                x_meters: point[0],
                y_meters: point[1],
                source: EdgeMarkerSource::RoadEndpoint {
                    road_index,
                    end_index,
                },
            });
            marker_components.push(component);
        }
    }

    // Great Work attachment: centre within tolerance of the road graph.
    let mut great_work_components: Vec<Option<usize>> = Vec::with_capacity(great_works.len());
    for great_work in great_works {
        let Some(nearest) = graph.nearest(great_work.x_meters, great_work.y_meters) else {
            great_work_components.push(None);
            continue;
        };
        if nearest.distance <= GREAT_WORK_ROAD_TOLERANCE_METERS + GEOMETRY_EPSILON {
            great_work_components.push(Some(nearest.component));
        } else {
            great_work_components.push(None);
        }
    }

    // Per-site attachment components.
    let mut city_components: BTreeMap<String, usize> = BTreeMap::new();
    for portal in &portals {
        let Some(nearest) = graph.nearest_attachable(portal.x_meters, portal.y_meters) else {
            return Err(Schema4Error::new(
                RuleId::InvalidRoadNetwork,
                format!("{location}:portals"),
                format!(
                    "portal for city '{}' at ({}, {}) does not lie on a portal-attachable road",
                    portal.city, portal.x_meters, portal.y_meters
                ),
            ));
        };
        city_components.insert(portal.city.clone(), nearest.component);
    }
    let external_components: BTreeSet<usize> = marker_components.iter().copied().collect();
    let mut components: Vec<ConnectivityComponent> = (0..graph.component_count())
        .map(|index| ConnectivityComponent {
            roads: roads
                .iter()
                .enumerate()
                .filter(|(road_index, _)| graph.road_component(*road_index) == index)
                .map(|(road_index, _)| road_index)
                .collect(),
            cities: Vec::new(),
            great_works: Vec::new(),
            has_external: external_components.contains(&index),
        })
        .collect();
    for (city, component) in &city_components {
        components[*component].cities.push(city.clone());
    }
    // Keep cities in region city order inside each component.
    let city_rank: BTreeMap<&str, usize> = city_centres
        .iter()
        .enumerate()
        .map(|(index, (name, ..))| (name.as_str(), index))
        .collect();
    for component in &mut components {
        component
            .cities
            .sort_by_key(|city| city_rank.get(city.as_str()).copied().unwrap_or(usize::MAX));
    }
    for (index, component) in great_work_components.iter().enumerate() {
        if let Some(component) = component {
            components[*component].great_works.push(index);
        }
    }
    let connectivity = RegionConnectivity {
        components,
        city_order: city_centres.iter().map(|(name, ..)| name.clone()).collect(),
        city_components,
        great_work_components,
    };

    Ok(Some(RegionRoads {
        roads,
        rail,
        waterways,
        portals,
        edge_markers,
        connectivity,
    }))
}

/// Whether `(x, y)` lies in the outer border band on either axis.
fn in_border_band(x: f64, y: f64, half_w: f64, half_h: f64) -> bool {
    let band_x = EDGE_MARKER_BORDER_FRACTION * half_w;
    let band_y = EDGE_MARKER_BORDER_FRACTION * half_h;
    x.abs() >= band_x - GEOMETRY_EPSILON || y.abs() >= band_y - GEOMETRY_EPSILON
}

/// Quantise a region-page coordinate to the 1 mm node grid.
fn quantize(x: f64, y: f64) -> (i64, i64) {
    (
        (x * NODE_QUANTISATION).round() as i64,
        (y * NODE_QUANTISATION).round() as i64,
    )
}

/// One road segment (two consecutive polyline points).
#[derive(Debug, Clone, Copy)]
struct Segment {
    road: usize,
    class: RoadClass,
    a: [f64; 2],
    b: [f64; 2],
}

/// Nearest point on one segment: distance, foot coordinate, and parameter `t`.
fn nearest_on_segment(point: [f64; 2], segment: &Segment) -> (f64, [f64; 2], f64) {
    let dx = segment.b[0] - segment.a[0];
    let dy = segment.b[1] - segment.a[1];
    let length_squared = dx * dx + dy * dy;
    let t = if length_squared <= f64::EPSILON {
        0.0
    } else {
        (((point[0] - segment.a[0]) * dx + (point[1] - segment.a[1]) * dy) / length_squared)
            .clamp(0.0, 1.0)
    };
    let foot = [segment.a[0] + dx * t, segment.a[1] + dy * t];
    let distance = ((point[0] - foot[0]).powi(2) + (point[1] - foot[1]).powi(2)).sqrt();
    (distance, foot, t)
}

/// Nearest road point to `(x, y)` plus the component of the segment it lies on.
#[derive(Debug, Clone, Copy)]
struct NearestRoad {
    distance: f64,
    point: [f64; 2],
    component: usize,
    /// Road index (declaration order) of the segment carrying the nearest point.
    road: usize,
}

/// Planarised road graph: segments, nodes, edges and connected components.
struct RoadGraph {
    segments: Vec<Segment>,
    segment_components: Vec<usize>,
    component_count: usize,
    road_components: Vec<usize>,
    node_components: BTreeMap<(i64, i64), usize>,
}

impl RoadGraph {
    /// Build the planar graph from validated roads.
    ///
    /// Every road segment is split at (a) proper intersections with other segments and (b) every
    /// road vertex that lies on it (T-junctions and collinear endpoints), then the resulting
    /// edges are unioned into connected components.
    fn build(roads: &[RegionRoad]) -> Option<Self> {
        let mut segments: Vec<Segment> = Vec::new();
        for (road_index, road) in roads.iter().enumerate() {
            for pair in road.points.windows(2) {
                segments.push(Segment {
                    road: road_index,
                    class: road.class,
                    a: pair[0],
                    b: pair[1],
                });
            }
        }
        if segments.is_empty() {
            return None;
        }
        let mut splits: Vec<Vec<(f64, [f64; 2], bool)>> = segments
            .iter()
            .map(|segment| vec![(0.0, segment.a, true), (1.0, segment.b, true)])
            .collect();
        let all_vertices: Vec<[f64; 2]> = roads
            .iter()
            .flat_map(|road| road.points.iter().copied())
            .collect();

        // Proper intersections between non-adjacent segment pairs.
        for first in 0..segments.len() {
            for second in first + 1..segments.len() {
                if segments[first].road == segments[second].road && second == first + 1 {
                    continue;
                }
                if let Some((t, u, point)) =
                    segment_intersection(&segments[first], &segments[second])
                {
                    add_split(&mut splits[first], t, point, false);
                    add_split(&mut splits[second], u, point, false);
                }
            }
        }
        // Vertices lying on a segment (T-junctions, shared endpoints, collinear overlaps).
        for (segment_index, segment) in segments.iter().enumerate() {
            for vertex in &all_vertices {
                if let Some(t) = point_on_segment(*vertex, segment)
                    && t > PARAM_EPSILON
                    && t < 1.0 - PARAM_EPSILON
                {
                    add_split(&mut splits[segment_index], t, *vertex, true);
                }
            }
        }

        // Nodes and edges.
        let mut node_map: BTreeMap<(i64, i64), usize> = BTreeMap::new();
        let mut node_count = 0_usize;
        let mut parent: Vec<usize> = Vec::new();
        let mut edges: BTreeSet<(usize, usize)> = BTreeSet::new();
        let mut segment_first_node: Vec<usize> = Vec::with_capacity(segments.len());
        for segment_splits in splits.iter_mut() {
            segment_splits.sort_by(|left, right| {
                left.0
                    .partial_cmp(&right.0)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            let mut merged: Vec<(f64, [f64; 2], bool)> = Vec::with_capacity(segment_splits.len());
            for (t, point, is_vertex) in segment_splits.drain(..) {
                if let Some(last) = merged.last_mut()
                    && (last.0 - t).abs() <= PARAM_EPSILON
                {
                    if is_vertex && !last.2 {
                        last.1 = point;
                        last.2 = true;
                    }
                    continue;
                }
                merged.push((t, point, is_vertex));
            }
            let mut node_ids: Vec<usize> = Vec::with_capacity(merged.len());
            for (_, point, _) in &merged {
                let key = quantize(point[0], point[1]);
                let id = *node_map.entry(key).or_insert_with(|| {
                    let id = node_count;
                    node_count += 1;
                    parent.push(id);
                    id
                });
                node_ids.push(id);
            }
            segment_first_node.push(node_ids[0]);
            for pair in node_ids.windows(2) {
                let (left, right) = (pair[0], pair[1]);
                if left == right {
                    continue;
                }
                edges.insert((left.min(right), left.max(right)));
            }
        }
        for (left, right) in &edges {
            union(&mut parent, *left, *right);
        }
        // Root id = minimum node id in the component; roots sorted ascending → component index.
        let mut roots: Vec<usize> = (0..node_count)
            .map(|node| find(&mut parent, node))
            .collect();
        for root in &mut roots {
            *root = find(&mut parent, *root);
        }
        let unique_roots: BTreeSet<usize> = roots.iter().copied().collect();
        let root_to_component: BTreeMap<usize, usize> = unique_roots
            .iter()
            .enumerate()
            .map(|(component, root)| (*root, component))
            .collect();
        let node_components: BTreeMap<(i64, i64), usize> = node_map
            .iter()
            .map(|(key, id)| (*key, root_to_component[&find(&mut parent, *id)]))
            .collect();
        let segment_components: Vec<usize> = segment_first_node
            .iter()
            .map(|node| root_to_component[&find(&mut parent, *node)])
            .collect();
        let mut road_components = vec![0_usize; roads.len()];
        let mut seen_road = vec![false; roads.len()];
        for (segment_index, segment) in segments.iter().enumerate() {
            if !seen_road[segment.road] {
                seen_road[segment.road] = true;
                road_components[segment.road] = segment_components[segment_index];
            }
        }
        Some(Self {
            segments,
            segment_components,
            component_count: unique_roots.len(),
            road_components,
            node_components,
        })
    }

    /// Number of connected components.
    fn component_count(&self) -> usize {
        self.component_count
    }

    /// Component of a road (by declaration index).
    fn road_component(&self, road_index: usize) -> usize {
        self.road_components[road_index]
    }

    /// Component of the graph node at `(x, y)` (used for derived road-endpoint markers).
    fn component_at(&self, x: f64, y: f64) -> Option<usize> {
        self.node_components.get(&quantize(x, y)).copied()
    }

    /// Nearest point on any road segment to `(x, y)`, with its component. Ties resolve to the
    /// first segment in road/point order (deterministic); `None` when the graph has no segment.
    fn nearest(&self, x: f64, y: f64) -> Option<NearestRoad> {
        self.nearest_matching(x, y, |_| true)
    }

    /// Nearest point on a portal-attachable road segment to `(x, y)`, or `None` when no
    /// portal-attachable road segment exists. Uses [`RoadClass::is_portal_attachable`], the same
    /// single-owner predicate synthesis uses, so validation and synthesis agree on which roads
    /// may host a portal.
    fn nearest_attachable(&self, x: f64, y: f64) -> Option<NearestRoad> {
        self.nearest_matching(x, y, |segment| segment.class.is_portal_attachable())
    }

    /// Nearest point among segments accepted by `accept`, with its component. Ties resolve to the
    /// first segment in road/point order (deterministic).
    fn nearest_matching(
        &self,
        x: f64,
        y: f64,
        accept: impl Fn(&Segment) -> bool,
    ) -> Option<NearestRoad> {
        let mut best: Option<(f64, [f64; 2], usize)> = None;
        for (index, segment) in self.segments.iter().enumerate() {
            if !accept(segment) {
                continue;
            }
            let (distance, foot, _) = nearest_on_segment([x, y], segment);
            if best.is_none_or(|(best_distance, ..)| distance < best_distance - 1e-12) {
                best = Some((distance, foot, index));
            }
        }
        best.map(|(distance, point, index)| NearestRoad {
            distance,
            point,
            component: self.segment_components[index],
            road: self.segments[index].road,
        })
    }
}

/// Stable union-find: the root is always the smallest node id in the set.
fn find(parent: &mut [usize], node: usize) -> usize {
    let mut root = node;
    while parent[root] != root {
        root = parent[root];
    }
    let mut current = node;
    while parent[current] != root {
        let next = parent[current];
        parent[current] = root;
        current = next;
    }
    root
}

fn union(parent: &mut [usize], left: usize, right: usize) {
    let left_root = find(parent, left);
    let right_root = find(parent, right);
    if left_root == right_root {
        return;
    }
    let (smaller, larger) = if left_root < right_root {
        (left_root, right_root)
    } else {
        (right_root, left_root)
    };
    parent[larger] = smaller;
}

/// Add a split parameter (deduplicated; a vertex point wins over an intersection point).
fn add_split(splits: &mut Vec<(f64, [f64; 2], bool)>, t: f64, point: [f64; 2], is_vertex: bool) {
    let t = t.clamp(0.0, 1.0);
    for existing in splits.iter_mut() {
        if (existing.0 - t).abs() <= PARAM_EPSILON {
            if is_vertex && !existing.2 {
                existing.1 = point;
                existing.2 = true;
            }
            return;
        }
    }
    splits.push((t, point, is_vertex));
}

/// Proper intersection of two non-parallel segments as `(t_on_first, u_on_second, point)`.
fn segment_intersection(first: &Segment, second: &Segment) -> Option<(f64, f64, [f64; 2])> {
    let rx = first.b[0] - first.a[0];
    let ry = first.b[1] - first.a[1];
    let sx = second.b[0] - second.a[0];
    let sy = second.b[1] - second.a[1];
    let denominator = rx * sy - ry * sx;
    if denominator.abs() <= 1e-12 {
        return None;
    }
    let qpx = second.a[0] - first.a[0];
    let qpy = second.a[1] - first.a[1];
    let t = (qpx * sy - qpy * sx) / denominator;
    let u = (qpx * ry - qpy * rx) / denominator;
    if t < -GEOMETRY_EPSILON || t > 1.0 + GEOMETRY_EPSILON {
        return None;
    }
    if u < -GEOMETRY_EPSILON || u > 1.0 + GEOMETRY_EPSILON {
        return None;
    }
    let t = t.clamp(0.0, 1.0);
    let u = u.clamp(0.0, 1.0);
    let point = [first.a[0] + rx * t, first.a[1] + ry * t];
    Some((t, u, point))
}

/// Parameter `t` when `point` lies on `segment` within [`GEOMETRY_EPSILON`], else `None`.
fn point_on_segment(point: [f64; 2], segment: &Segment) -> Option<f64> {
    let dx = segment.b[0] - segment.a[0];
    let dy = segment.b[1] - segment.a[1];
    let length_squared = dx * dx + dy * dy;
    if length_squared <= f64::EPSILON {
        return None;
    }
    let t = ((point[0] - segment.a[0]) * dx + (point[1] - segment.a[1]) * dy) / length_squared;
    if t < -GEOMETRY_EPSILON || t > 1.0 + GEOMETRY_EPSILON {
        return None;
    }
    let t = t.clamp(0.0, 1.0);
    let foot = [segment.a[0] + dx * t, segment.a[1] + dy * t];
    let distance = ((point[0] - foot[0]).powi(2) + (point[1] - foot[1]).powi(2)).sqrt();
    if distance <= GEOMETRY_EPSILON {
        Some(t)
    } else {
        None
    }
}
