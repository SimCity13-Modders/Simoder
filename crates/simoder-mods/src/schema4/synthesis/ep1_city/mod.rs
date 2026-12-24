#![forbid(unsafe_code)]

//! Runtime Confluence EP1 city bootstrap-state extraction, matching, geometry validation and
//! identity rewriting.
//!
//! `SimCityDataEP1.package` ships five EcoGame v17 **bootstrap city states** under catalog group
//! `EE6D27AF` (instances `RETAIL_CITY_STATE_INSTANCES[0..5]`, retail city order 1026..=1030). Unlike
//! the flat 14-record donor SuperFlat state, each bootstrap state carries the real Confluence city
//! content: 33 initial EcoMaps (terrain, deposits, water depth, forest, soil, wind), 37/38 retail
//! unit records (five CityBoxes, Great-Work proxy/link, four trade hubs + portals, markers), a
//! 72-74-path EcoPathSet and the 21,404-byte zones stock with the retail Global Resource Bin Table
//! deposit tiers. The repository deliberately stores no EA bytes: only the TGI requirements and
//! the structural contract live in source; records are read from installed game data at runtime
//! (see [`super::game_data`]) and stay in process memory.
//!
//! # Applicability (fail closed)
//!
//! A region is **Confluence-shaped** when it declares a shared plot, exactly five 2 km cities at
//! their boxes, one Great Work and authored routes. For a Confluence-shaped region the runtime EP1
//! bootstrap is **required**: extraction, the bijective CityBox match and the EP1 geometry checks
//! in [`validate_confluence_geometry`] must all succeed, otherwise planning fails with
//! `SynthesisError::Ep1CityBootstrap` and a layout/city diagnostic. Only genuinely non-Confluence
//! shapes (a different city count or box extent, or no shared-plot declaration) keep the generic
//! synthesized city tail; a shared-plot region with a different Great Work count is rejected by
//! shared-plot validation (`invalid-shared-plot`) before the bootstrap path.
//!
//! The bootstrap state keeps retail-local geometry: CityBox/trade-hub/portal/GW-proxy/marker
//! positions are city-local offsets from the own city's centre, marker/portal Z values are absolute
//! region metres, and the data view is region-spaced. The built-in geometry contract is therefore
//! the retail/EP1 Confluence layout: declared city anchor positions, `anchorZ`, `routeControllerZ`,
//! Great-Work position, resolved route portals, shared-plot pair markers and approach/junction/
//! interchange markers must equal the EP1 values; translated layouts, moved hubs/GW or changed
//! markers/Z fail closed. Region-level road polylines (curves, rail and water paths) are not
//! embedded in the EP1 city states and are not compared, so custom road shapes that keep every
//! portal at its EP1 destination hub stay compatible; the bootstrap EcoPathSet and zones remain
//! retail bytes.

mod geometry;
mod layout;
mod parse;
mod rewrite;

use std::collections::BTreeMap;

use thiserror::Error;

use crate::schema4::RETAIL_CITY_STATE_INSTANCES;
use crate::schema4::deposits::ClaimRatings;

use super::global_bins::DepositBinTiers;
use super::pathset::PathSetError;
use super::state::{StateError, StateHeader, StateMap};
use super::units::{SparseUnitTable, UnitError};

pub use geometry::validate_confluence_geometry;
pub use layout::match_confluence_city_states;
pub use parse::parse_ep1_city_state;
pub use rewrite::rewrite_ep1_city_state;

/// Number of Confluence bootstrap city states shipped in `SimCityDataEP1.package`.
pub const CONFLUENCE_CITY_STATE_COUNT: usize = 5;
/// Confluence bootstrap city-state instances in retail city order 1026..=1030 (`RETAIL_CITY_STATE_INSTANCES[0..5]`).
pub const CONFLUENCE_CITY_STATE_INSTANCES: [u32; CONFLUENCE_CITY_STATE_COUNT] = [
    RETAIL_CITY_STATE_INSTANCES[0],
    RETAIL_CITY_STATE_INSTANCES[1],
    RETAIL_CITY_STATE_INSTANCES[2],
    RETAIL_CITY_STATE_INSTANCES[3],
    RETAIL_CITY_STATE_INSTANCES[4],
];
/// City extent (metres) of every Confluence bootstrap city state (EcoMap side `128`).
pub const CONFLUENCE_CITY_EXTENT_METERS: u32 = 2048;
/// EcoMap/zone side of every Confluence bootstrap city state (`2048 / 16`).
pub const CONFLUENCE_CITY_MAP_SIDE: u32 = CONFLUENCE_CITY_EXTENT_METERS / 16;
/// Pinned raw zones-section length of every Confluence bootstrap city state (header, 128 rows and
/// the 19 844-byte stock tail).
pub const CONFLUENCE_CITY_ZONES_BYTES: usize = 21_404;
/// Pinned unit counts of the five bootstrap states: 37 for retail 1027, 38 for the other four.
pub const CONFLUENCE_CITY_UNIT_COUNTS: [usize; 2] = [37, 38];
/// Tolerance (metres) for CityBox relative offsets and anchor-UID matching.
pub(crate) const POSITION_TOLERANCE_METERS: f32 = 0.02;
/// Tolerance (metres) for comparing declared absolute geometry with EP1 unit positions.
pub(crate) const GEOMETRY_TOLERANCE_METERS: f32 = 0.05;
/// Tolerance for comparing declared marker/portal rotations with EP1 unit rotations.
pub(crate) const ROTATION_TOLERANCE: f32 = 0.002;
/// EP1 city-state junction marker family (`0xCDC29DB0`, 11 bins).
pub const EP1_JUNCTION_MARKER_ID: u32 = 0xCDC2_9DB0;
/// EP1 city-state approach marker family (`0xE5B99030`, zero bins).
pub const EP1_APPROACH_MARKER_ID: u32 = 0xE5B9_9030;
/// EP1 city-state interchange marker family owned by the interchange city (retail 1027).
pub const EP1_INTERCHANGE_MARKER_ID: u32 = 0x3036_0939;
/// EP1 city-state interchange marker family carried by every non-interchange city state.
pub const EP1_INTERCHANGE_FOREIGN_ID: u32 = 0x34BC_8B2A;
/// First EP1 city-state trade-hub family (`0x4109A3C8 + tradeFamily`, `0..=7`).
pub const EP1_TRADE_HUB_FAMILY_BASE: u32 = 0x4109_A3C8;
/// Last EP1 city-state trade-hub family (`0x4109A3C8 + 7`).
pub const EP1_TRADE_HUB_FAMILY_LAST: u32 = 0x4109_A3CF;

/// One CityBox placement decoded from a bootstrap city state (city-local metres).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ep1CityBox {
    /// Retail site uid carried by the box's `0x29BFE583` bin.
    pub retail_uid: u32,
    /// City-local X position in metres.
    pub x_meters: f32,
    /// City-local Y position in metres.
    pub y_meters: f32,
}

/// One parsed EP1 Confluence bootstrap city state.
#[derive(Debug, Clone, PartialEq)]
pub struct Ep1CityState {
    /// Source TGI instance in catalog group `EE6D27AF`.
    pub instance: u32,
    /// Decoded EcoGame v17 header (retail environment, ticks 0, `map_version` 3).
    pub header: StateHeader,
    /// The 33 bootstrap EcoMaps in [`super::state::STATE_LAYER_ORDER`] order (128²).
    pub maps: Vec<StateMap>,
    /// Sparse unit table preserving the retail slots (37 or 38 units).
    pub table: SparseUnitTable,
    /// Raw EcoPathSet v6 bytes (kept verbatim).
    pub path_set: Vec<u8>,
    /// Raw zones bytes: zone header, zone rows and the stock tail (kept verbatim).
    pub zones: Vec<u8>,
    /// Retail Global Resource Bin Table deposit tiers read from the zones stock; consumed by the
    /// match to cross-check the EP1 region anchor coal/ore/oil ratings.
    pub deposit_tiers: DepositBinTiers,
    /// CityBox placements decoded from the unit table (retail: five).
    pub city_boxes: Vec<Ep1CityBox>,
}

/// Failure parsing or rewriting one EP1 bootstrap city state.
#[derive(Debug, Error)]
pub enum Ep1CityError {
    /// The EcoGame header/map prefix or merged map encoding is invalid.
    #[error("EP1 city state 0x{instance:08X} state prefix: {source}")]
    State {
        /// Source state instance.
        instance: u32,
        /// Underlying state error.
        #[source]
        source: StateError,
    },
    /// The unit table cannot be parsed or re-encoded.
    #[error("EP1 city state 0x{instance:08X} unit table: {source}")]
    Unit {
        /// Source state instance.
        instance: u32,
        /// Underlying unit error.
        #[source]
        source: UnitError,
    },
    /// The EcoPathSet v6 container is invalid.
    #[error("EP1 city state 0x{instance:08X} path set: {source}")]
    PathSet {
        /// Source state instance.
        instance: u32,
        /// Underlying path-set error.
        #[source]
        source: PathSetError,
    },
    /// The zones section or Global Resource Bin Table is malformed.
    #[error("EP1 city state 0x{instance:08X} zones: {detail}")]
    Zones {
        /// Source state instance.
        instance: u32,
        /// What failed.
        detail: String,
    },
    /// The state's structure disagrees with the pinned Confluence bootstrap contract.
    #[error("EP1 city state 0x{instance:08X}: {detail}")]
    Invalid {
        /// Source state instance.
        instance: u32,
        /// What disagreed.
        detail: String,
    },
    /// A unit's non-zero site-uid bin or CityBox uid names an unmapped retail site uid.
    #[error("EP1 city state 0x{instance:08X} references unmapped retail site uid {uid}")]
    UnknownSiteUid {
        /// Source state instance.
        instance: u32,
        /// Unmapped retail site uid.
        uid: u32,
    },
    /// The requested internal-unit uid block cannot hold the state's internal units.
    #[error(
        "EP1 city state 0x{instance:08X} internal uid block starting at 0x{base:08X} is too large for {count} internal unit(s)"
    )]
    InternalUidSpace {
        /// Source state instance.
        instance: u32,
        /// First internal uid.
        base: u32,
        /// Number of internal units to assign.
        count: usize,
    },
}

/// Failure matching the declared Confluence layout or geometry against the EP1 bootstrap states.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{0}")]
pub struct ConfluenceLayoutError(String);

impl ConfluenceLayoutError {
    /// Build a layout/geometry diagnostic.
    pub(crate) fn new(detail: impl Into<String>) -> Self {
        Self(detail.into())
    }

    /// The diagnostic text.
    pub fn detail(&self) -> &str {
        &self.0
    }
}

/// One declared city's matched EP1 bootstrap state and runtime anchor deposit ratings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConfluenceCityBase {
    /// Index into the extracted bootstrap state list.
    pub state_index: usize,
    /// Retail site uid of the matched city state (the own CityBox `0x29BFE583` bin).
    pub retail_uid: u32,
    /// Retail anchor deposit ratings (coal, ore, oil, water) read from the EP1 region anchors.
    pub deposit_ratings: ClaimRatings,
}

/// Matched Confluence EP1 bootstrap for a declared region layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfluenceCityBootstrap {
    /// Per declared city in binding/placement order.
    pub cities: Vec<ConfluenceCityBase>,
    /// Retail site uid → allocated site uid for every declared city and the Great Work.
    pub uid_map: BTreeMap<u32, u32>,
}

/// Allocated identity and placement context for rewriting one bootstrap city state.
#[derive(Debug, Clone, Copy)]
pub struct Ep1CityIdentity<'a> {
    /// Allocated city environment group for the state header.
    pub environment: u32,
    /// Declared city centre in region metres (the data-view unit is region-spaced).
    pub city_center_meters: [f32; 2],
    /// Declared city box half extent in metres (2 km city: `1024`).
    pub city_half_meters: f32,
    /// Retail site uid → allocated site uid for every city and the Great Work.
    pub site_uids: &'a BTreeMap<u32, u32>,
    /// First uid assigned to non-site internal units.
    pub internal_uid_base: u32,
}
