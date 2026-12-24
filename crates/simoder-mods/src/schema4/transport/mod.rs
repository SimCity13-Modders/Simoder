#![forbid(unsafe_code)]

//! Regional transport entry table and `routes.toml` transport path validation.
//!
//! `regions/<region>/routes.toml` authors the complete regional transport network in
//! region-page metres: `[[roads]]` (road graph, portals, edge markers and trade), `[[rail]]` and
//! `[[waterways]]` (additive EcoPathSet-only paths). This module owns the single symbolic-to-native
//! entry table, the authoring class enums, the per-path DTO and the shared path validation;
//! [`super::network`] owns the road graph, portals, edge markers and connectivity, and
//! [`super::synthesis::RoadNetwork`](crate::schema4::synthesis::RoadNetwork) turns the validated
//! paths into EcoPathSet routes.
//!
//! # Native entry table
//!
//! [`TRANSPORT_ENTRIES`] is the one place mapping a symbolic authoring class to a native
//! EcoPathSet entry id. The ids are pinned from the retail Confluence 69 region EcoPathSet
//! (149 points / 138 segments / 81 paths: 28 road, 36 rail, 17 water); `retail_role` and
//! `confluence69_paths` record the retail extract role and how many paths that entry has in that
//! set. `open_scp_name` records the upstream `sc-map` constant name where one exists — those
//! names are community-derived labels, not EA-official semantics. The rail/water symbols
//! (`rail-a`..`rail-d`, `water-a`..`water-c`) are Simoder authoring roles assigned to the
//! Confluence 69 entries, not EA-official mode names. Mod files never contain raw hex ids.
//!
//! **Ownership:** EcoPathSet path-entry ids are a separate native-identity namespace.
//! `simoder-formats::symbol_dictionary` / ADR-0010 define no path-entry category, so this table
//! is the single owner of those ids (raw hex stays confined to this provenance table, tests and
//! the maintained format documentation; `routes.toml` remains symbolic and fails closed on
//! unknown classes). If the dictionary later gains a path-entry category, it can replace the
//! table without changing the authoring surface.
//!
//! Road entries:
//!
//! | symbol | entry | Confluence 69 role / paths |
//! | --- | --- | --- |
//! | `highway` (default) | `017A430A` | `highway_ground` / 9 |
//! | `connector` (legacy alias) | `017A430A` | no distinct entry; encodes as `highway` |
//! | `bridge` | `4CB8F48E` | `highway_bridge` / 2 |
//! | `ramp` | `5203387D` | `connector_ramp` / 4 |
//! | `access` | `173E62C1` | `access_piece` / 8 |
//! | `stub` | `7BCA0112` | `connection_stub_128m` / 3 |
//! | `city-spur` | `6F3F4505` | `city_entry_spur_region` / 1 |
//! | `great-works-access` | `BFE01791` | `greatworks_access_spur` / 1 |
//!
//! Rail entries: `rail-a` `7B7A0394` (`rail_a` / 11), `rail-b` `6F140E38` (`rail_b` / 12),
//! `rail-c` `C24E2FF4` (`rail_c` / 6), `rail-d` `5509DDA9` (`rail_extra_5509` / 7).
//! Water entries: `water-a` `04F90CCD` (`water_a` / 10), `water-b` `F2C46AA3` (`water_b` / 4),
//! `water-c` `B6D30176` (`water_extra_B6D3` / 3).
//!
//! # Authoring paths
//!
//! Every `[[roads]]`, `[[rail]]` and `[[waterways]]` entry accepts `id`, `class`, `points`,
//! `order` and `zMeters`:
//!
//! * `points` are `[xMeters, yMeters]` region-page coordinates (origin at the region centre,
//!   `+x` east, `+y` north), at least two, finite, inside the region, with distinct consecutive
//!   points. Road points feed the 2D road graph; rail/water points never enter that graph.
//! * `order` is an optional nonnegative integer in `0..=4095`, unique across **all** transport
//!   paths (roads, rail and waterways). It is all-or-none: if any path declares `order`, every
//!   transport path must declare it. Without `order`, paths emit in declaration order: roads, then
//!   rail, then waterways. With `order`, synthesis emits paths sorted by `order` so a converted
//!   retail path set can keep its retail path order (`path_slot == order` when every path is a
//!   junction-free chain; a path that splits at an interior junction emits its consecutive arms at
//!   that position).
//! * `zMeters` is an optional per-path constant elevation in metres, finite and inside
//!   `-4096..=4096` m. It applies to every EcoPathSet vertex of that path; the RoadPortal `z` and
//!   city edge-marker `z` resolve from their attached road / exit-trail path, while other ground
//!   units keep `road_elevation`. Omitted means the road
//!   graph elevation (`road_elevation`, the shipped `HIGHWAY_Z = -846` m) for roads,
//!   [`DEFAULT_RAIL_Z_METERS`] (`-858` m) for rail and [`DEFAULT_WATERWAYS_Z_METERS`] (`-863` m)
//!   for waterways. Shared 2D vertices are welded within one mode and take the first emitted
//!   path's z, so differing per-path elevations never disconnect a junction; per-point z is not
//!   authorable (one elevation per path, documented limitation).
//!
//! Default z basis: waterways use the retail Confluence 69 water mean (`-863.12` m, rounded to
//! `-863`); `-858` for rail is a Simoder convention based on the low Confluence rail paths
//! (the retail rail mean is about `-824` m because bridge/trestle paths sit higher), not a
//! retail-wide average. Both defaults are per-path constants, not engine constants.
//!
//! Rail and water paths are additive: they require at least one `[[roads]]` entry and `[map]`, and
//! they never affect road connectivity, portals, edge markers, Great Work attachment or trade.
//!
//! **Portals attach only to portal-attachable road classes** — `highway`/`connector`, `bridge`,
//! `ramp` and `stub` ([`is_portal_attachable_entry`]). `access`, `city-spur` and
//! `great-works-access` participate in road connectivity and the edge-marker trail but cannot
//! host a `[[portals]]` entry, and a derived portal is taken from the nearest portal-attachable
//! road. Format validation and synthesis share this single predicate, so a valid declaration
//! never fails portal attachment at synthesis time.
//!
//! # Validation
//!
//! Every failure is [`RuleId::InvalidRoadNetwork`] with a section/index field location
//! (`routes.toml:rail[0].points[1]`, …): unsafe or duplicate id (unique across all three
//! sections), unknown or missing class, fewer than two points, non-finite/out-of-region point,
//! duplicate consecutive point, `order` outside `0..=4095`, duplicate `order`, partial `order`,
//! or non-finite/out-of-range `zMeters`.
//!
//! # Module layout
//!
//! [`entries`] owns the symbolic-to-native entry table and the authoring class enums;
//! [`paths`] owns the public path node types, the strict authoring DTO and the shared validation.

mod entries;
mod paths;

pub use entries::{
    PORTAL_ATTACHABLE_ENTRIES, RailClass, RoadClass, TRANSPORT_ENTRIES, TransportEntry, WaterClass,
    is_portal_attachable_entry, transport_entry, transport_entry_by_id,
    transport_mode_for_entry_id,
};
pub(in crate::schema4) use paths::{
    RawTransportPath, TransportOrderError, resolve_transport_order, validate_transport_paths,
    within_region,
};
pub use paths::{RegionRail, RegionRoad, RegionWaterway};

/// Maximum accepted `order` value (`0..=4095`).
pub const MAX_TRANSPORT_ORDER: u32 = 4095;
/// Default rail path elevation in metres when `zMeters` is omitted.
pub const DEFAULT_RAIL_Z_METERS: f64 = -858.0;
/// Default waterway path elevation in metres when `zMeters` is omitted.
pub const DEFAULT_WATERWAYS_Z_METERS: f64 = -863.0;
/// Minimum accepted per-path `zMeters` elevation in metres.
pub const TRANSPORT_Z_MIN_METERS: f64 = -4096.0;
/// Maximum accepted per-path `zMeters` elevation in metres.
pub const TRANSPORT_Z_MAX_METERS: f64 = 4096.0;

/// Geometric tolerance (region-page metres) for bounds, distinct-point and graph-tolerance checks.
pub(super) const GEOMETRY_EPSILON: f64 = 1e-6;

/// Transport mode of one EcoPathSet path (and of its symbolic class table).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TransportMode {
    /// Road (`[[roads]]`): participates in the road graph, portals, edge markers and trade.
    Road,
    /// Rail (`[[rail]]`): additive EcoPathSet-only paths.
    Rail,
    /// Waterway (`[[waterways]]`): additive EcoPathSet-only paths.
    Water,
}

impl TransportMode {
    /// Stable lowercase mode name used in diagnostics (`road`, `rail`, `water`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Road => "road",
            Self::Rail => "rail",
            Self::Water => "water",
        }
    }
}
