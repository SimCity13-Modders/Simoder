#![forbid(unsafe_code)]

//! Shared-plot region unit-table synthesis (EGB removal).
//!
//! Retail Confluence site-0 uses a **shared-plot** region-unit layout (157 records in 158 slots)
//! that is a full model next to the road-authored path in [`super::unit_tables`]. Both builders
//! share the anchor bin table ([`anchor_bins`]), the `0x8C9C3F0F` anchor family and the two plot
//! auxiliaries (`0x752D7FDD`/`0x133D5E11`): the road-authored path emits the minimal plot-anchor
//! landing (anchors + plot aux + GW site/aux + optional pair markers) while this module emits the
//! full retail layout:
//!
//! - `0x8C9C3F0F` anchors at slots 2..=N+1 (uid = city uid, 22 bins: 18 fixed values, four claimed
//!   deposit ratings and `0xEAFB3FE5`);
//! - `0x7C69400A` route controller at `(x/16, y/16, route_controller_z)` and zero-bin local units
//!   (`0x363A4DA9`, `0x752D7FDD`, `0x133D5E11`, `0x0F20FF22`, `0x30360939`);
//! - per unordered city pair a 10-slot block: two `0x98222E38..3F` pair markers, the `0x788D6BB9`,
//!   `0x8C7E80A3`, `0xCAC06CD9` approach markers and `0xEBC3754D` partner shadows, one set per
//!   direction;
//! - one `0x0EAA3965` Great-Works site and one `0xDA9FC2BA` per road-component city;
//! - two `0x53EC1697` road-aux markers and seven singleton telemetry families.
//!
//! The builder is a deterministic function of [`SharedPlotDescriptor`] (cities with absolute
//! positions, anchor z, deposit ratings and `0xEAFB3FE5`; Great Works; explicit route markers;
//! ordered trade pairs with per-pair approach placements; tail markers). No EA unit bytes live in
//! the repository: structural bin bases for the complex records (`7C69400A`, pair markers,
//! `DA9FC2BA`, Great-Works site) are read at runtime from the installed EP1 `EE6D27AF:7439CB9C`
//! state through [`super::game_data::region_shape_templates`]. Every other field (id, uid, map
//! coordinates, flags, rotation, position, control words, connections) is rewritten from the
//! descriptor.
//!
//! # Derived-cache seam (known parity gap)
//!
//! EP1 ships only 107 of the 155 `0x7C69400A` keys, 590 of the 641 pair-marker keys and 120 of the
//! 121 `0xDA9FC2BA` keys. [`SharedPlotCapture`] is the explicit seam for conversion-time capture
//! of those full tables from the user's retail save; when a table is absent the EP1 base is used
//! unchanged. `ctrl16` word 1 values and pair active-destination dynamics are descriptor inputs.
//!
//! # Slot and uid contract (Confluence N=5, one Great Work, 7 singletons)
//!
//! `0=E9708DA6, 1=484E6E46, 2..6=anchors, 7=53EC1697, 8=Great-Works site, city blocks,
//! 10-slot pair blocks for `i<j` lexicographic, `DA9FC2BA` (component city order), 149=53EC1697,
//! singletons at 150,151,152,154,155,156,157` (slot 153/uid 1178 absent): 157 records in 158
//! slots, `next_uid = 1183`. Anchors keep the city uid and the Great-Works site keeps the site uid
//! (for a retail-pinned low-uid region the allocator binds the retail region-unit slot uid
//! `1024 + slot`, Confluence `1032`); regular slots use `1024 + slot`; the two `53EC1697`
//! markers take `1024 + last_regular_slot + 1` and `+2`; singleton uids continue from there by
//! slot offset.

use std::collections::{BTreeSet, HashMap};

use thiserror::Error;

use crate::schema4::REGION_UNIT_SLOT_UID_BASE;
use crate::schema4::deposits::ClaimRatings;

use super::game_data::{RegionShapeTemplateStates, region_shape_templates};
use super::global_bins::{HAS_COAL_BIN_ID, HAS_OIL_BIN_ID, HAS_ORE_BIN_ID, HAS_WATER_BIN_ID};
use super::units::{
    IDENTITY_ROTATION, REGION_UNIT_MAP_HALF, SparseUnitTable, UnitError, UnitRecord, UnitTable,
};

/// Shared-plot anchor unit id (`0x8C9C3F0F`).
pub const SHARED_PLOT_ANCHOR_ID: u32 = 0x8C9C_3F0F;
/// Shared-plot route/region-centre controller unit id (`0x7C69400A`).
pub const ROUTE_CONTROLLER_ID: u32 = 0x7C69_400A;
/// South plot-aux unit id (`0x752D7FDD`), at `anchor + (0, -4000, +800)`.
pub const SOUTH_PLOT_AUX_ID: u32 = 0x752D_7FDD;
/// North plot-aux unit id (`0x133D5E11`), at `anchor + (0, +4000, +800)`.
pub const NORTH_PLOT_AUX_ID: u32 = 0x133D_5E11;
/// Approach marker unit id (`0x0F20FF22`).
pub const APPROACH_MARKER_ID: u32 = 0x0F20_FF22;
/// Road junction marker unit id (`0x363A4DA9`).
pub const JUNCTION_MARKER_ID: u32 = 0x363A_4DA9;
/// Interchange marker unit id (`0x30360939`).
pub const INTERCHANGE_MARKER_ID: u32 = 0x3036_0939;
/// First ordered-pair trade family (`0x98222E38`); the family index is `trade_family ^ 1`.
pub const PAIR_MARKER_FAMILY_BASE: u32 = 0x9822_2E38;
/// Pair approach marker 1 unit id (`0x788D6BB9`).
pub const PAIR_APPROACH_1_ID: u32 = 0x788D_6BB9;
/// Pair approach marker 2 unit id (`0x8C7E80A3`).
pub const PAIR_APPROACH_2_ID: u32 = 0x8C7E_80A3;
/// Pair approach marker 3 unit id (`0xCAC06CD9`).
pub const PAIR_APPROACH_3_ID: u32 = 0xCAC0_6CD9;
/// Pair partner-shadow unit id (`0xEBC3754D`).
pub const PAIR_PARTNER_SHADOW_ID: u32 = 0xEBC3_754D;
/// Road-aux tail marker unit id (`0x53EC1697`).
pub const ROAD_AUX_TAIL_ID: u32 = 0x53EC_1697;
/// Confluence-only singleton telemetry families (all zero-bin, origin, flags 12).
pub const CONFLUENCE_SINGLETONS: [u32; 7] = [
    0x1594_EC44,
    0x7443_CC64,
    0xF916_8177,
    0x1FC0_99C0,
    0x01EB_D5E6,
    0x42B1_4CA5,
    0x1BBC_2841,
];
/// Singleton family whose control word 3 is `6`; the other singletons use `0xF`.
pub const SINGLETON_CONTROL_W3_6_ID: u32 = 0x1594_EC44;
/// Anchor bin carrying the open `EAFB3FE5` city state value.
pub const ANCHOR_EAFB3FE5_BIN_ID: u32 = 0xEAFB_3FE5;
/// Pair-marker dynamic bin: `1_000_000` when the destination city is active.
pub const PAIR_ACTIVE_MARKER_BIN_ID: u32 = 0x0AF6_4287;
/// Pair-marker dynamic bin: `1` when the destination city is active.
pub const PAIR_ACTIVE_FLAG_BIN_ID: u32 = 0x2222_D091;
/// Pair-marker dynamic bin value for [`PAIR_ACTIVE_MARKER_BIN_ID`].
pub const PAIR_ACTIVE_MARKER_VALUE: i32 = 1_000_000;
/// Pair-marker dynamic bin value for [`PAIR_ACTIVE_FLAG_BIN_ID`].
pub const PAIR_ACTIVE_FLAG_VALUE: i32 = 1;
/// Default pair-marker height in region metres (`230` m, the common retail Confluence value);
/// each ordered pair may override it via [`SharedPlotPair::pair_z`] (retail 69 uses `231.5`/`243.5`
/// for pairs touching the `-855` m anchor).
pub const PAIR_MARKER_Z: f32 = 230.0;
/// Partner-shadow height above the destination anchor (`+700` m).
pub const PARTNER_SHADOW_Z_OFFSET: f32 = 700.0;
/// Plot-aux height above the anchor (`+800` m).
pub const PLOT_AUX_Z_OFFSET: f32 = 800.0;
/// South plot-aux Y offset from the anchor (`-4000` m).
pub const SOUTH_PLOT_AUX_Y_OFFSET: f32 = -4000.0;
/// North plot-aux Y offset from the anchor (`+4000` m).
pub const NORTH_PLOT_AUX_Y_OFFSET: f32 = 4000.0;
/// EP1 Confluence-shape route controller template `(family, slot)` in `EE6D27AF:7439CB9C`.
pub const CONFLUENCE_ROUTE_CONTROLLER_TEMPLATE: (u32, usize) = (ROUTE_CONTROLLER_ID, 9);
/// EP1 Confluence-shape Great-Works site template `(family, slot)` in `EE6D27AF:7439CB9C`.
pub const CONFLUENCE_GREAT_WORK_SITE_TEMPLATE: (u32, usize) = (0x0EAA_3965, 8);
/// EP1 Confluence-shape Great-Works aux template `(family, slot)` in `EE6D27AF:7439CB9C`.
pub const CONFLUENCE_GREAT_WORK_AUX_TEMPLATE: (u32, usize) = (0xDA9F_C2BA, 144);
/// EP1 Confluence-shape pair-marker templates `(family, slot)` in `EE6D27AF:7439CB9C`.
pub const CONFLUENCE_PAIR_TEMPLATE_SLOTS: [(u32, usize); 7] = [
    (0x9822_2E38, 104),
    (0x9822_2E39, 74),
    (0x9822_2E3A, 134),
    (0x9822_2E3B, 124),
    (0x9822_2E3C, 44),
    (0x9822_2E3E, 64),
    (0x9822_2E3F, 54),
];
/// Every `EE6D27AF:7439CB9C` slot the shared-plot builder reads: `(family, slot)`.
pub const CONFLUENCE_SHAPE_TEMPLATE_SLOTS: [(u32, usize); 10] = [
    CONFLUENCE_ROUTE_CONTROLLER_TEMPLATE,
    CONFLUENCE_GREAT_WORK_SITE_TEMPLATE,
    CONFLUENCE_GREAT_WORK_AUX_TEMPLATE,
    CONFLUENCE_PAIR_TEMPLATE_SLOTS[0],
    CONFLUENCE_PAIR_TEMPLATE_SLOTS[1],
    CONFLUENCE_PAIR_TEMPLATE_SLOTS[2],
    CONFLUENCE_PAIR_TEMPLATE_SLOTS[3],
    CONFLUENCE_PAIR_TEMPLATE_SLOTS[4],
    CONFLUENCE_PAIR_TEMPLATE_SLOTS[5],
    CONFLUENCE_PAIR_TEMPLATE_SLOTS[6],
];

/// One explicit road-marker placement (absolute region metres and row-major rotation).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SharedPlotRoadMarker {
    /// Absolute region position `[x, y, z]` in metres.
    pub position: [f32; 3],
    /// Row-major 3x3 rotation.
    pub rotation: [f32; 9],
}

/// One shared-plot city: anchor placement, deposit bins and its local road markers.
#[derive(Debug, Clone, PartialEq)]
pub struct SharedPlotCity {
    /// City site uid; the anchor unit uid and `0x29BFE583`-less anchor record use it verbatim.
    pub uid: u32,
    /// City centre X in region metres (anchor position).
    pub x_meters: f32,
    /// City centre Y in region metres (anchor position).
    pub y_meters: f32,
    /// Terrain height at the city origin (anchor position Z).
    pub anchor_z: f32,
    /// Claimed deposit ratings written to the four anchor deposit bins.
    pub deposit_ratings: ClaimRatings,
    /// Open `0xEAFB3FE5` anchor bin value from the declaration/capture.
    pub eafb3fe5: i32,
    /// Z of the `0x7C69400A` route controller at `(x/16, y/16, route_controller_z)`.
    pub route_controller_z: f32,
    /// `0x0F20FF22` approach markers belonging to this city (retail: two).
    pub approaches: Vec<SharedPlotRoadMarker>,
    /// `0x363A4DA9` junction markers belonging to this city (retail: one or two).
    pub junctions: Vec<SharedPlotRoadMarker>,
    /// Optional `0x30360939` interchange marker (retail: city 1027 only).
    pub interchange: Option<SharedPlotRoadMarker>,
}

/// One pair approach marker placement with its `ctrl16` word 1 value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SharedPlotPairAux {
    /// Absolute region position `[x, y, z]` in metres.
    pub position: [f32; 3],
    /// Row-major 3x3 rotation.
    pub rotation: [f32; 9],
    /// `ctrl16` word 1 value (`0x00..=0x70` in retail 69; EP1 stores 0).
    pub control_word1: u32,
}

/// One ordered pair `from_city -> to_city` with its trade family and pair markers.
#[derive(Debug, Clone, PartialEq)]
pub struct SharedPlotPair {
    /// Source city binding index (anchor that owns the pair markers).
    pub from_city: usize,
    /// Destination city binding index (approach-marker/shadow location).
    pub to_city: usize,
    /// Trade-link family index `0..=7` (`0x4109A3C8 + trade_family`); the pair-marker family is
    /// `0x98222E38 + (trade_family ^ 1)`.
    pub trade_family: u8,
    /// Z of the `0x98222E38..3F` pair marker in region metres (declared per pair; retail 69:
    /// `230.0`, `231.5` or `243.5`).
    pub pair_z: f32,
    /// Whether the pair marker carries the active-destination dynamic bins
    /// (`0x0AF64287 = 1000000`, `0x2222D091 = 1`).
    pub active_destination: bool,
    /// `0x788D6BB9` approach marker 1.
    pub marker_1: SharedPlotPairAux,
    /// `0x8C7E80A3` approach marker 2.
    pub marker_2: SharedPlotPairAux,
    /// `0xCAC06CD9` approach marker 3.
    pub marker_3: SharedPlotPairAux,
    /// `0xEBC3754D` partner-shadow `ctrl16` word 1 value.
    pub shadow_control_word1: u32,
}

/// One shared-plot Great Work: site placement, access vertex and component cities.
#[derive(Debug, Clone, PartialEq)]
pub struct SharedPlotGreatWork {
    /// Allocated Great-Works site uid (site unit uid).
    pub site_uid: u32,
    /// Great-Works centre X in region metres.
    pub x_meters: f32,
    /// Great-Works centre Y in region metres.
    pub y_meters: f32,
    /// Great-Works centre Z in region metres (road surface).
    pub z_meters: f32,
    /// Row-major 3x3 site rotation (road tangent).
    pub rotation: [f32; 9],
    /// Shared GW-access road vertex position for every `0xDA9FC2BA` support.
    pub access_position: [f32; 3],
    /// Row-major 3x3 rotation for every `0xDA9FC2BA` support (road tangent).
    pub access_rotation: [f32; 9],
    /// City indices in the Great Work's road component, strictly increasing; one DA9 each.
    pub component_cities: Vec<usize>,
}

/// Conversion-time capture seam for retail-only bin tables that EP1 does not ship.
///
/// Each field replaces the corresponding EP1 bin base when `Some`; `None` keeps the EP1 base
/// (107/590/120 keys) and records the known parity gap. The tables are global keysets captured
/// from the user's own retail save into the derived cache, never committed to the repository.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SharedPlotCapture {
    /// Full 155-key `0x7C69400A` route-controller bin table.
    pub route_controller_bins: Option<Vec<(u32, i32)>>,
    /// Full 641-key pair-marker bin table shared by `0x98222E38..3F`.
    pub pair_marker_bins: Option<Vec<(u32, i32)>>,
    /// Full 121-key `0xDA9FC2BA` bin table.
    pub great_work_aux_bins: Option<Vec<(u32, i32)>>,
}

/// Complete plain-data input for [`shared_plot_region_unit_table`].
#[derive(Debug, Clone, PartialEq)]
pub struct SharedPlotDescriptor {
    /// Cities in binding order; `2..2+N` are the anchor slots.
    pub cities: Vec<SharedPlotCity>,
    /// Exactly one shared-plot Great Work for the current Confluence-shape increment.
    pub great_works: Vec<SharedPlotGreatWork>,
    /// Every ordered pair `(from, to)` with `from != to`, exactly once.
    pub pairs: Vec<SharedPlotPair>,
    /// Positions of the two `0x53EC1697` markers: slot `N+2` first, then the post-DA9 slot.
    pub road_aux_tail: [[f32; 3]; 2],
    /// Singleton telemetry families in slot order (Confluence: [`CONFLUENCE_SINGLETONS`]).
    pub singletons: Vec<u32>,
    /// Derived-cache overrides for EP1-absent bin tables.
    pub capture: SharedPlotCapture,
}

/// Shared-plot unit-table synthesis failure.
#[derive(Debug, Error)]
pub enum SharedPlotError {
    /// Lower-level unit record/table/template error.
    #[error(transparent)]
    Unit(#[from] UnitError),
    /// No cities were supplied.
    #[error("a shared-plot region needs at least one city")]
    NoCities,
    /// The shared-plot increment supports exactly one Great Work.
    #[error("shared-plot synthesis supports exactly one Great Work, got {count}")]
    UnsupportedGreatWorkCount {
        /// Supplied Great-Work count.
        count: usize,
    },
    /// A city/Great-Work coordinate, rotation or deposit rating is invalid.
    #[error("shared-plot {kind} {index} has invalid {field}")]
    InvalidPlacement {
        /// `"city"` or `"great work"` or `"pair"`.
        kind: &'static str,
        /// Placement index.
        index: usize,
        /// Invalid field name.
        field: &'static str,
    },
    /// A city or Great-Work site uid is zero, out of range or duplicated.
    #[error("invalid or duplicate site uid 0x{uid:08X} for {kind} {index}")]
    BadSiteUid {
        /// `"city"` or `"great work"`.
        kind: &'static str,
        /// Placement index.
        index: usize,
        /// Rejected uid.
        uid: u32,
    },
    /// A pair references a city index outside the city list.
    #[error("pair {index} references city {city_index} out of range for {cities} cities")]
    PairCityOutOfRange {
        /// Pair index.
        index: usize,
        /// Out-of-range city index.
        city_index: usize,
        /// City count.
        cities: usize,
    },
    /// A pair connects a city to itself.
    #[error("pair {index} connects city {city} to itself")]
    SelfPair {
        /// Pair index.
        index: usize,
        /// City index.
        city: usize,
    },
    /// Two pairs share the same ordered `(from, to)`.
    #[error("duplicate ordered pair {from} -> {to}")]
    DuplicatePair {
        /// Source city.
        from: usize,
        /// Destination city.
        to: usize,
    },
    /// An ordered pair is missing from the descriptor.
    #[error("missing ordered pair {from} -> {to}")]
    MissingPair {
        /// Source city.
        from: usize,
        /// Destination city.
        to: usize,
    },
    /// A trade family index is outside `0..=7` or has no pair-marker family.
    #[error(
        "trade family {trade_family} for pair {from} -> {to} has no pair-marker template (family 0x{family:08X})"
    )]
    UnsupportedPairFamily {
        /// Source city.
        from: usize,
        /// Destination city.
        to: usize,
        /// Supplied trade family index.
        trade_family: u8,
        /// Mapped pair-marker family.
        family: u32,
    },
    /// Two cities share the same anchor position, so the pair direction is undefined.
    #[error("cities {from} and {to} coincide; pair direction is undefined")]
    CoincidentPair {
        /// Source city.
        from: usize,
        /// Destination city.
        to: usize,
    },
    /// The Great-Work component city list is not strictly increasing or out of range.
    #[error("Great-Work component city list is invalid at index {index}")]
    BadComponentCities {
        /// Position in `component_cities`.
        index: usize,
    },
    /// A singleton family is listed twice.
    #[error("duplicate singleton family 0x{family:08X}")]
    DuplicateSingleton {
        /// Duplicated family id.
        family: u32,
    },
    /// A required EP1 shape template slot is absent or carries another family.
    #[error("shape template 0x{family:08X} at slot {slot} is unavailable: {detail}")]
    Template {
        /// Expected family id.
        family: u32,
        /// Expected source slot.
        slot: usize,
        /// What was found instead.
        detail: String,
    },
    /// A record connection does not point at an occupied slot or points at itself.
    #[error("unit at slot {slot} has invalid connection {connection}")]
    InvalidConnection {
        /// Owning slot.
        slot: u32,
        /// Rejected connection slot.
        connection: u32,
    },
}

/// Pair-marker family for trade-link family index `trade_family`: `0x98222E38 + (trade_family ^ 1)`.
///
/// Returns `None` when `trade_family >= 8`.
pub fn pair_marker_family(trade_family: u8) -> Option<u32> {
    (trade_family < 8).then(|| PAIR_MARKER_FAMILY_BASE + u32::from(trade_family ^ 1))
}

/// Whether `value` is a finite 3-component vector.
fn finite3(value: [f32; 3]) -> bool {
    value.iter().all(|component| component.is_finite())
}

/// Whether `value` is a finite 9-component matrix.
fn finite9(value: [f32; 9]) -> bool {
    value.iter().all(|component| component.is_finite())
}

/// Build one record at an absolute region position with explicit transform/control/bins.
#[allow(clippy::too_many_arguments)]
pub(super) fn placed_record(
    id: u32,
    uid: u32,
    position: [f32; 3],
    rotation: [f32; 9],
    flags: u16,
    control16: [u32; 4],
    bins: Vec<(u32, i32)>,
) -> UnitRecord {
    let map_half = REGION_UNIT_MAP_HALF;
    UnitRecord {
        id,
        uid,
        graphics_group: 0,
        graphics_state: 0,
        map_x: (position[0] + map_half) / (2.0 * map_half),
        map_y: (position[1] + map_half) / (2.0 * map_half),
        flags,
        scale: 1.0,
        rotation,
        position,
        control16,
        bins,
        connections: Vec::new(),
    }
}

/// Control block `[0, word1, 0xFFFFFFFF, word3]`.
pub(super) fn control16(word1: u32, word3: u32) -> [u32; 4] {
    [0, word1, 0xFFFF_FFFF, word3]
}

/// Build the 22 shared-plot anchor bins (`0x8C9C3F0F`, retail Confluence §4).
///
/// The ten leading fixed ones and the seven trailing fixed values are the retail anchor constants;
/// `ratings` supplies the four deposit claim bins (`0x5A068F86` coal, `0x6AAD3F41` oil, `0x4FAD14C9`
/// ore, `0x6AA4AD48` water) and `eafb3fe5` the open `0xEAFB3FE5` state value. The bin order is the
/// retail template order shared by the road-authored and shared-plot builders.
pub(super) fn anchor_bins(ratings: ClaimRatings, eafb3fe5: i32) -> Vec<(u32, i32)> {
    let mut bins: Vec<(u32, i32)> = vec![
        (0xD713_0C6F, 1),
        (0xF2F7_F84E, 1),
        (0xD461_8005, 1),
        (0xF37E_8D4C, 1),
        (0xC12A_07C1, 1),
        (0x8A7B_46D8, 1),
        (0xCD99_DB3E, 1),
        (0x533B_3F58, 1),
        (0xF745_B534, 1),
        (0x516F_4218, 1),
        (HAS_COAL_BIN_ID, i32::from(ratings.coal)),
        (HAS_OIL_BIN_ID, i32::from(ratings.oil)),
        (HAS_ORE_BIN_ID, i32::from(ratings.ore)),
        (HAS_WATER_BIN_ID, i32::from(ratings.water)),
        (ANCHOR_EAFB3FE5_BIN_ID, eafb3fe5),
        (0x0D2B_068B, 1),
        (0xF53B_BF33, 1),
        (0x8D4E_4210, 1),
        (0x6C70_C8C2, 4),
        (0x02EC_1CAC, 4),
        (0x7EBF_2822, 4),
        (0x065B_BC0E, 4),
    ];
    debug_assert_eq!(bins.len(), 22);
    bins.shrink_to_fit();
    bins
}

/// Validate the descriptor and return the ordered-pair lookup.
fn validate_descriptor(
    descriptor: &SharedPlotDescriptor,
) -> Result<HashMap<(usize, usize), &SharedPlotPair>, SharedPlotError> {
    if descriptor.cities.is_empty() {
        return Err(SharedPlotError::NoCities);
    }
    if descriptor.great_works.len() != 1 {
        return Err(SharedPlotError::UnsupportedGreatWorkCount {
            count: descriptor.great_works.len(),
        });
    }
    let city_count = descriptor.cities.len();
    let mut site_uids = BTreeSet::new();
    for (index, city) in descriptor.cities.iter().enumerate() {
        if city.uid == 0 || city.uid > i32::MAX as u32 || !site_uids.insert(city.uid) {
            return Err(SharedPlotError::BadSiteUid {
                kind: "city",
                index,
                uid: city.uid,
            });
        }
        for (field, value) in [
            ("x_meters", city.x_meters),
            ("y_meters", city.y_meters),
            ("anchor_z", city.anchor_z),
            ("route_controller_z", city.route_controller_z),
        ] {
            if !value.is_finite() {
                return Err(SharedPlotError::InvalidPlacement {
                    kind: "city",
                    index,
                    field,
                });
            }
        }
        let ratings = city.deposit_ratings;
        if [ratings.coal, ratings.ore, ratings.oil, ratings.water]
            .iter()
            .any(|&rating| rating > 3)
        {
            return Err(SharedPlotError::InvalidPlacement {
                kind: "city",
                index,
                field: "deposit_ratings",
            });
        }
        let markers = city
            .approaches
            .iter()
            .chain(city.junctions.iter())
            .chain(city.interchange.iter());
        for marker in markers {
            if !finite3(marker.position) || !finite9(marker.rotation) {
                return Err(SharedPlotError::InvalidPlacement {
                    kind: "city",
                    index,
                    field: "road_marker",
                });
            }
        }
    }
    let work = &descriptor.great_works[0];
    if work.site_uid == 0 || work.site_uid > i32::MAX as u32 || !site_uids.insert(work.site_uid) {
        return Err(SharedPlotError::BadSiteUid {
            kind: "great work",
            index: 0,
            uid: work.site_uid,
        });
    }
    if ![work.x_meters, work.y_meters, work.z_meters]
        .iter()
        .all(|value| value.is_finite())
        || !finite9(work.rotation)
        || !finite3(work.access_position)
        || !finite9(work.access_rotation)
    {
        return Err(SharedPlotError::InvalidPlacement {
            kind: "great work",
            index: 0,
            field: "placement",
        });
    }
    for (index, &city) in work.component_cities.iter().enumerate() {
        let previous = index.checked_sub(1).map(|p| work.component_cities[p]);
        if city >= city_count || previous.is_some_and(|previous| previous >= city) {
            return Err(SharedPlotError::BadComponentCities { index });
        }
    }
    if descriptor.road_aux_tail.iter().any(|&p| !finite3(p)) {
        return Err(SharedPlotError::InvalidPlacement {
            kind: "road aux tail",
            index: 0,
            field: "position",
        });
    }
    let mut singleton_seen = BTreeSet::new();
    for &family in &descriptor.singletons {
        if !singleton_seen.insert(family) {
            return Err(SharedPlotError::DuplicateSingleton { family });
        }
    }
    let mut pairs = HashMap::with_capacity(descriptor.pairs.len());
    for (index, pair) in descriptor.pairs.iter().enumerate() {
        for city in [pair.from_city, pair.to_city] {
            if city >= city_count {
                return Err(SharedPlotError::PairCityOutOfRange {
                    index,
                    city_index: city,
                    cities: city_count,
                });
            }
        }
        if pair.from_city == pair.to_city {
            return Err(SharedPlotError::SelfPair {
                index,
                city: pair.from_city,
            });
        }
        if pair.trade_family >= 8 {
            return Err(SharedPlotError::UnsupportedPairFamily {
                from: pair.from_city,
                to: pair.to_city,
                trade_family: pair.trade_family,
                family: PAIR_MARKER_FAMILY_BASE,
            });
        }
        let marker_ok = [pair.marker_1, pair.marker_2, pair.marker_3]
            .iter()
            .all(|marker| finite3(marker.position) && finite9(marker.rotation));
        if !marker_ok || !pair.pair_z.is_finite() {
            return Err(SharedPlotError::InvalidPlacement {
                kind: "pair",
                index,
                field: "marker",
            });
        }
        if pairs.insert((pair.from_city, pair.to_city), pair).is_some() {
            return Err(SharedPlotError::DuplicatePair {
                from: pair.from_city,
                to: pair.to_city,
            });
        }
    }
    for from in 0..city_count {
        for to in 0..city_count {
            if from != to && !pairs.contains_key(&(from, to)) {
                return Err(SharedPlotError::MissingPair { from, to });
            }
        }
    }
    Ok(pairs)
}

/// Slot positions of one city's local block.
struct CityBlockSlots {
    interchange: Option<u32>,
    route: u32,
    junctions: Vec<u32>,
    south: u32,
    north: u32,
    approaches: Vec<u32>,
}

/// Complete slot layout for a shared-plot table.
struct Layout {
    anchors: Vec<u32>,
    tail_a: u32,
    gw: u32,
    city_blocks: Vec<CityBlockSlots>,
    pair_blocks: Vec<(usize, usize, u32)>,
    da9_slots: Vec<(usize, u32)>,
    da9_by_city: Vec<Option<u32>>,
    tail_b: u32,
    singleton_slots: Vec<u32>,
    max_slots: u32,
}

impl Layout {
    /// Compute the deterministic slot layout for `cities`, the Great-Work component and
    /// `singleton_count`.
    fn new(cities: &[SharedPlotCity], component_cities: &[usize], singleton_count: usize) -> Self {
        let n = cities.len();
        let anchors: Vec<u32> = (0..n).map(|index| 2 + index as u32).collect();
        let tail_a = n as u32 + 2;
        let gw = n as u32 + 3;
        let mut next = n as u32 + 4;
        let mut city_blocks = Vec::with_capacity(n);
        for city in cities {
            let interchange = city.interchange.map(|_| {
                let slot = next;
                next += 1;
                slot
            });
            let route = next;
            next += 1;
            let mut junctions = Vec::with_capacity(city.junctions.len());
            for _ in &city.junctions {
                junctions.push(next);
                next += 1;
            }
            let south = next;
            next += 1;
            let north = next;
            next += 1;
            let mut approaches = Vec::with_capacity(city.approaches.len());
            for _ in &city.approaches {
                approaches.push(next);
                next += 1;
            }
            city_blocks.push(CityBlockSlots {
                interchange,
                route,
                junctions,
                south,
                north,
                approaches,
            });
        }
        let mut pair_blocks = Vec::new();
        for from in 0..n {
            for to in from + 1..n {
                pair_blocks.push((from, to, next));
                next += 10;
            }
        }
        let mut da9_slots = Vec::with_capacity(component_cities.len());
        let mut da9_by_city = vec![None; n];
        for &city in component_cities {
            da9_slots.push((city, next));
            da9_by_city[city] = Some(next);
            next += 1;
        }
        let tail_b = next;
        next += 1;
        let first_singleton = next;
        let mut singleton_slots = Vec::with_capacity(singleton_count);
        let mut singleton_slot = first_singleton;
        for _ in 0..singleton_count {
            // Retail Confluence leaves slot 153 (uid 1178) free; skip that absolute slot only,
            // so a small non-Confluence shared-plot shape stays contiguous and encodable.
            if singleton_slot == 153 {
                singleton_slot += 1;
            }
            singleton_slots.push(singleton_slot);
            singleton_slot += 1;
        }
        let max_slots = singleton_slots.last().map_or(next, |&slot| slot + 1);
        Self {
            anchors,
            tail_a,
            gw,
            city_blocks,
            pair_blocks,
            da9_slots,
            da9_by_city,
            tail_b,
            singleton_slots,
            max_slots,
        }
    }

    /// Last regular (non-tail) slot: the DA9 block end, else the last pair block, else the GW.
    fn last_regular_slot(&self) -> u32 {
        self.da9_slots
            .last()
            .map(|&(_, slot)| slot)
            .or_else(|| self.pair_blocks.last().map(|&(_, _, base)| base + 9))
            .unwrap_or(self.gw)
    }

    /// Uid for `slot`: anchors keep city uids, the GW keeps its site uid, regular slots use
    /// `1024 + slot`, and the `53EC1697`/singleton tail continues from the last regular uid.
    fn uid_for_slot(
        &self,
        slot: u32,
        cities: &[SharedPlotCity],
        work: &SharedPlotGreatWork,
        tail_a_uid: u32,
        tail_b_uid: u32,
    ) -> u32 {
        if let Some(index) = self.anchors.iter().position(|&anchor| anchor == slot) {
            return cities[index].uid;
        }
        if slot == self.gw {
            return work.site_uid;
        }
        if slot == self.tail_a {
            return tail_a_uid;
        }
        if slot == self.tail_b {
            return tail_b_uid;
        }
        if let Some(&first) = self.singleton_slots.first()
            && slot >= first
        {
            return tail_b_uid + 1 + (slot - first);
        }
        REGION_UNIT_SLOT_UID_BASE + slot
    }
}

/// Clone the EP1 structural bin base for `family` at `slot`, or use `override_bins` when set.
fn template_bins(
    state: &super::units::SparseUnitTable,
    family: u32,
    slot: usize,
    override_bins: Option<&[(u32, i32)]>,
    label: &'static str,
) -> Result<Vec<(u32, i32)>, SharedPlotError> {
    let index = state
        .slot_index(slot as u32)
        .ok_or_else(|| SharedPlotError::Template {
            family,
            slot,
            detail: format!("{label} template slot is absent from the EP1 shape state"),
        })?;
    let record = &state.table.units[index];
    if record.id != family {
        return Err(SharedPlotError::Template {
            family,
            slot,
            detail: format!("{label} template slot holds unit 0x{:08X}", record.id),
        });
    }
    Ok(match override_bins {
        Some(bins) => bins.to_vec(),
        None => record.bins.clone(),
    })
}

/// Set the pair-marker active-destination dynamic bins (inserting them when active and absent).
fn set_pair_dynamic_bins(bins: &mut Vec<(u32, i32)>, active: bool) {
    for (key, value) in [
        (PAIR_ACTIVE_MARKER_BIN_ID, PAIR_ACTIVE_MARKER_VALUE),
        (PAIR_ACTIVE_FLAG_BIN_ID, PAIR_ACTIVE_FLAG_VALUE),
    ] {
        let desired = if active { value } else { 0 };
        match bins.iter_mut().find(|(candidate, _)| *candidate == key) {
            Some((_, slot)) => *slot = desired,
            None if active => bins.push((key, desired)),
            None => {}
        }
    }
}

/// Position and rotation of pair marker `from -> to`: 10% from the source anchor toward the
/// destination anchor at the declared `pair_z`, with determinant `+1`.
fn pair_transform(
    cities: &[SharedPlotCity],
    from: usize,
    to: usize,
    pair_z: f32,
) -> Result<([f32; 3], [f32; 9]), SharedPlotError> {
    let source = &cities[from];
    let destination = &cities[to];
    let dx = destination.x_meters - source.x_meters;
    let dy = destination.y_meters - source.y_meters;
    let length = (dx * dx + dy * dy).sqrt();
    if !(length.is_finite() && length > 0.0) {
        return Err(SharedPlotError::CoincidentPair { from, to });
    }
    let ux = dx / length;
    let uy = dy / length;
    Ok((
        [
            source.x_meters + 0.1 * dx,
            source.y_meters + 0.1 * dy,
            pair_z,
        ],
        [-uy, ux, 0.0, 0.0, 0.0, 1.0, ux, uy, 0.0],
    ))
}

/// Build the full shared-plot region site-0 unit table from `descriptor`.
///
/// The table is a sparse [`SparseUnitTable`] (Confluence: 157 records in 158 slots, slot 153
/// absent); structural bin bases come from the EP1 shape templates (or [`SharedPlotCapture`]),
/// and every other field is generated from the descriptor. Connections are bound in a second pass
/// by symbolic role and validated against occupied slots.
///
/// # Errors
///
/// Returns [`SharedPlotError`] when the descriptor is incomplete/inconsistent (missing or duplicate
/// pair, bad site uid, coincident pair, unsupported Great-Work count, invalid placement), when a
/// required EP1 shape template is absent or has the wrong family, or when a unit record/table is
/// invalid.
pub fn shared_plot_region_unit_table(
    descriptor: &SharedPlotDescriptor,
) -> Result<SparseUnitTable, SharedPlotError> {
    let pairs = validate_descriptor(descriptor)?;
    let cities = &descriptor.cities;
    let work = &descriptor.great_works[0];
    let n = cities.len();
    let states = region_shape_templates()?;
    let layout = Layout::new(cities, &work.component_cities, descriptor.singletons.len());
    let tail_a_uid = REGION_UNIT_SLOT_UID_BASE + layout.last_regular_slot() + 1;
    let tail_b_uid = tail_a_uid + 1;
    let uid = |slot: u32| layout.uid_for_slot(slot, cities, work, tail_a_uid, tail_b_uid);
    let mut units: Vec<UnitRecord> = Vec::new();
    let mut slots: Vec<u32> = Vec::new();
    let push =
        |slot: u32, record: UnitRecord, units: &mut Vec<UnitRecord>, slots: &mut Vec<u32>| {
            units.push(record);
            slots.push(slot);
        };
    // 0. Global controller and telemetry.
    push(
        0,
        placed_record(
            super::unit_tables::CONTROLLER_ID,
            uid(0),
            [0.0, 0.0, 0.0],
            IDENTITY_ROTATION,
            12,
            control16(0, 0),
            Vec::new(),
        ),
        &mut units,
        &mut slots,
    );
    push(
        1,
        placed_record(
            super::unit_tables::TELEMETRY_ID,
            uid(1),
            [0.0, 0.0, 0.0],
            IDENTITY_ROTATION,
            12,
            control16(0, 0),
            vec![(0x65C3_43AB, 1)],
        ),
        &mut units,
        &mut slots,
    );
    // 1. Anchors: 22 bins = 10 fixed, 4 deposit ratings (coal/oil/ore/water), EAFB3FE5, 7 fixed.
    for (index, city) in cities.iter().enumerate() {
        let slot = layout.anchors[index];
        push(
            slot,
            placed_record(
                SHARED_PLOT_ANCHOR_ID,
                uid(slot),
                [city.x_meters, city.y_meters, city.anchor_z],
                IDENTITY_ROTATION,
                14,
                control16(0, 0),
                anchor_bins(city.deposit_ratings, city.eafb3fe5),
            ),
            &mut units,
            &mut slots,
        );
    }
    // 2. First 0x53EC1697 road-aux marker (slot N+2).
    push(
        layout.tail_a,
        placed_record(
            ROAD_AUX_TAIL_ID,
            uid(layout.tail_a),
            descriptor.road_aux_tail[0],
            IDENTITY_ROTATION,
            12,
            control16(0, 4),
            vec![(0xBE83_17B6, 1), (0xA9EC_EDE4, 0)],
        ),
        &mut units,
        &mut slots,
    );
    // 3. Great-Works site (slot N+3).
    let gw_bins = template_bins(
        &states.confluence,
        CONFLUENCE_GREAT_WORK_SITE_TEMPLATE.0,
        CONFLUENCE_GREAT_WORK_SITE_TEMPLATE.1,
        None,
        "Great-Works site",
    )?;
    push(
        layout.gw,
        placed_record(
            0x0EAA_3965,
            uid(layout.gw),
            [work.x_meters, work.y_meters, work.z_meters],
            work.rotation,
            14,
            control16(0, 1),
            gw_bins,
        ),
        &mut units,
        &mut slots,
    );
    // 4. Per-city local blocks: [interchange?], 7C69400A, junctions, south aux, north aux,
    //    approaches.
    for (index, city) in cities.iter().enumerate() {
        let block = &layout.city_blocks[index];
        if let Some(marker) = city.interchange {
            let slot = block.interchange.expect("interchange slot planned");
            push(
                slot,
                placed_record(
                    INTERCHANGE_MARKER_ID,
                    uid(slot),
                    marker.position,
                    marker.rotation,
                    14,
                    control16(0, 3),
                    Vec::new(),
                ),
                &mut units,
                &mut slots,
            );
        }
        let route_bins = template_bins(
            &states.confluence,
            CONFLUENCE_ROUTE_CONTROLLER_TEMPLATE.0,
            CONFLUENCE_ROUTE_CONTROLLER_TEMPLATE.1,
            descriptor.capture.route_controller_bins.as_deref(),
            "route controller",
        )?;
        push(
            block.route,
            placed_record(
                ROUTE_CONTROLLER_ID,
                uid(block.route),
                [
                    city.x_meters / 16.0,
                    city.y_meters / 16.0,
                    city.route_controller_z,
                ],
                IDENTITY_ROTATION,
                14,
                control16(0, 3),
                route_bins,
            ),
            &mut units,
            &mut slots,
        );
        for (junction, slot) in city.junctions.iter().zip(&block.junctions) {
            push(
                *slot,
                placed_record(
                    JUNCTION_MARKER_ID,
                    uid(*slot),
                    junction.position,
                    junction.rotation,
                    14,
                    control16(0, 3),
                    Vec::new(),
                ),
                &mut units,
                &mut slots,
            );
        }
        push(
            block.south,
            placed_record(
                SOUTH_PLOT_AUX_ID,
                uid(block.south),
                [
                    city.x_meters,
                    city.y_meters + SOUTH_PLOT_AUX_Y_OFFSET,
                    city.anchor_z + PLOT_AUX_Z_OFFSET,
                ],
                IDENTITY_ROTATION,
                14,
                control16(0, 3),
                Vec::new(),
            ),
            &mut units,
            &mut slots,
        );
        push(
            block.north,
            placed_record(
                NORTH_PLOT_AUX_ID,
                uid(block.north),
                [
                    city.x_meters,
                    city.y_meters + NORTH_PLOT_AUX_Y_OFFSET,
                    city.anchor_z + PLOT_AUX_Z_OFFSET,
                ],
                IDENTITY_ROTATION,
                14,
                control16(0, 3),
                Vec::new(),
            ),
            &mut units,
            &mut slots,
        );
        for (approach, slot) in city.approaches.iter().zip(&block.approaches) {
            push(
                *slot,
                placed_record(
                    APPROACH_MARKER_ID,
                    uid(*slot),
                    approach.position,
                    approach.rotation,
                    14,
                    control16(0, 3),
                    Vec::new(),
                ),
                &mut units,
                &mut slots,
            );
        }
    }
    // 5. Ten-slot ordered-pair blocks: pair(i->j), pair(j->i), then 788D/8C7E/CAC/EBC for
    //    i->j and j->i interleaved.
    let mut pair_slots: Vec<Vec<Option<PairSlots>>> = vec![vec![None; n]; n];
    for &(from, to, base) in &layout.pair_blocks {
        let forward = pairs[&(from, to)];
        let backward = pairs[&(to, from)];
        let (forward_position, forward_rotation) =
            pair_transform(cities, from, to, forward.pair_z)?;
        let (backward_position, backward_rotation) =
            pair_transform(cities, to, from, backward.pair_z)?;
        let build_pair = |pair: &SharedPlotPair,
                          position: [f32; 3],
                          rotation: [f32; 9],
                          slot: u32|
         -> Result<UnitRecord, SharedPlotError> {
            let family = pair_marker_family(pair.trade_family).ok_or(
                SharedPlotError::UnsupportedPairFamily {
                    from: pair.from_city,
                    to: pair.to_city,
                    trade_family: pair.trade_family,
                    family: PAIR_MARKER_FAMILY_BASE + u32::from(pair.trade_family ^ 1),
                },
            )?;
            let template_slot = CONFLUENCE_PAIR_TEMPLATE_SLOTS
                .iter()
                .find(|&&(candidate, _)| candidate == family)
                .map(|&(_, slot)| slot)
                .ok_or(SharedPlotError::UnsupportedPairFamily {
                    from: pair.from_city,
                    to: pair.to_city,
                    trade_family: pair.trade_family,
                    family,
                })?;
            let mut bins = template_bins(
                &states.confluence,
                family,
                template_slot,
                descriptor.capture.pair_marker_bins.as_deref(),
                "pair marker",
            )?;
            set_pair_dynamic_bins(&mut bins, pair.active_destination);
            Ok(placed_record(
                family,
                uid(slot),
                position,
                rotation,
                14,
                control16(0, 3),
                bins,
            ))
        };
        push(
            base,
            build_pair(forward, forward_position, forward_rotation, base)?,
            &mut units,
            &mut slots,
        );
        push(
            base + 1,
            build_pair(backward, backward_position, backward_rotation, base + 1)?,
            &mut units,
            &mut slots,
        );
        let mut forward_aux = [0_u32; 4];
        let mut backward_aux = [0_u32; 4];
        for (marker_index, (family, forward_marker, backward_marker)) in [
            (PAIR_APPROACH_1_ID, forward.marker_1, backward.marker_1),
            (PAIR_APPROACH_2_ID, forward.marker_2, backward.marker_2),
            (PAIR_APPROACH_3_ID, forward.marker_3, backward.marker_3),
        ]
        .into_iter()
        .enumerate()
        {
            let forward_slot = base + 2 + 2 * marker_index as u32;
            let backward_slot = forward_slot + 1;
            forward_aux[marker_index] = forward_slot;
            backward_aux[marker_index] = backward_slot;
            push(
                forward_slot,
                placed_record(
                    family,
                    uid(forward_slot),
                    forward_marker.position,
                    forward_marker.rotation,
                    14,
                    control16(forward_marker.control_word1, 3),
                    Vec::new(),
                ),
                &mut units,
                &mut slots,
            );
            push(
                backward_slot,
                placed_record(
                    family,
                    uid(backward_slot),
                    backward_marker.position,
                    backward_marker.rotation,
                    14,
                    control16(backward_marker.control_word1, 3),
                    Vec::new(),
                ),
                &mut units,
                &mut slots,
            );
        }
        let forward_shadow_slot = base + 8;
        let backward_shadow_slot = base + 9;
        forward_aux[3] = forward_shadow_slot;
        backward_aux[3] = backward_shadow_slot;
        let shadow = |to: usize, slot: u32, word1: u32| {
            let city = &cities[to];
            placed_record(
                PAIR_PARTNER_SHADOW_ID,
                uid(slot),
                [
                    city.x_meters,
                    city.y_meters,
                    city.anchor_z + PARTNER_SHADOW_Z_OFFSET,
                ],
                IDENTITY_ROTATION,
                12,
                control16(word1, 3),
                Vec::new(),
            )
        };
        push(
            forward_shadow_slot,
            shadow(to, forward_shadow_slot, forward.shadow_control_word1),
            &mut units,
            &mut slots,
        );
        push(
            backward_shadow_slot,
            shadow(from, backward_shadow_slot, backward.shadow_control_word1),
            &mut units,
            &mut slots,
        );
        pair_slots[from][to] = Some(PairSlots {
            pair: base,
            aux: forward_aux,
        });
        pair_slots[to][from] = Some(PairSlots {
            pair: base + 1,
            aux: backward_aux,
        });
    }
    // 6. Great-Works aux supports: one 0xDA9FC2BA per road-component city.
    let da9_bins = template_bins(
        &states.confluence,
        CONFLUENCE_GREAT_WORK_AUX_TEMPLATE.0,
        CONFLUENCE_GREAT_WORK_AUX_TEMPLATE.1,
        descriptor.capture.great_work_aux_bins.as_deref(),
        "Great-Works aux",
    )?;
    for &(_, slot) in &layout.da9_slots {
        push(
            slot,
            placed_record(
                0xDA9F_C2BA,
                uid(slot),
                work.access_position,
                work.access_rotation,
                14,
                control16(0, 3),
                da9_bins.clone(),
            ),
            &mut units,
            &mut slots,
        );
    }
    // 7. Second 0x53EC1697 road-aux marker and the singleton telemetry tail.
    push(
        layout.tail_b,
        placed_record(
            ROAD_AUX_TAIL_ID,
            uid(layout.tail_b),
            descriptor.road_aux_tail[1],
            IDENTITY_ROTATION,
            12,
            control16(0, 4),
            vec![(0xBE83_17B6, 1), (0xA9EC_EDE4, 0)],
        ),
        &mut units,
        &mut slots,
    );
    for (&family, &slot) in descriptor.singletons.iter().zip(&layout.singleton_slots) {
        let word3 = if family == SINGLETON_CONTROL_W3_6_ID {
            6
        } else {
            0xF
        };
        push(
            slot,
            placed_record(
                family,
                uid(slot),
                [0.0, 0.0, 0.0],
                IDENTITY_ROTATION,
                12,
                control16(0, word3),
                Vec::new(),
            ),
            &mut units,
            &mut slots,
        );
    }
    // 8. Connections, second pass by symbolic role.
    let index_of = |slot: u32| -> usize {
        slots
            .binary_search(&slot)
            .expect("every connection target slot exists")
    };
    for (city_index, anchor_slot) in layout.anchors.iter().copied().enumerate() {
        let block = &layout.city_blocks[city_index];
        let mut connections: Vec<u32> = Vec::new();
        if let Some(slot) = block.interchange {
            connections.push(slot);
        }
        connections.push(block.route);
        connections.extend(block.junctions.iter().copied());
        connections.push(block.south);
        connections.push(block.north);
        connections.extend(block.approaches.iter().copied());
        for (to, pair) in pair_slots[city_index].iter().enumerate() {
            if to == city_index {
                continue;
            }
            let pair = pair.expect("ordered pair planned");
            connections.push(pair.pair);
            connections.extend(pair.aux);
        }
        if let Some(da9) = layout.da9_by_city[city_index] {
            connections.push(da9);
        }
        connections.push(layout.gw);
        units[index_of(anchor_slot)].set_connections(connections);
        // Local units connect back to their anchor: interchange, route controller, junctions,
        // plot auxiliaries and approaches.
        let mut local_slots = Vec::new();
        if let Some(slot) = block.interchange {
            local_slots.push(slot);
        }
        local_slots.push(block.route);
        local_slots.extend(block.junctions.iter().copied());
        local_slots.push(block.south);
        local_slots.push(block.north);
        local_slots.extend(block.approaches.iter().copied());
        for slot in local_slots {
            units[index_of(slot)].set_connections([anchor_slot]);
        }
    }
    for (from, row) in pair_slots.iter().enumerate() {
        let anchor_slot = layout.anchors[from];
        for (to, own) in row.iter().enumerate() {
            if from == to {
                continue;
            }
            let own = own.expect("ordered pair planned");
            let partner = pair_slots[to][from].expect("reverse pair planned");
            units[index_of(own.pair)].set_connections([
                anchor_slot,
                partner.pair,
                own.aux[0],
                own.aux[1],
                own.aux[2],
                own.aux[3],
            ]);
            for &aux in &own.aux {
                units[index_of(aux)].set_connections([anchor_slot, own.pair]);
            }
        }
    }
    for &(city_index, slot) in &layout.da9_slots {
        units[index_of(slot)].set_connections([layout.anchors[city_index], layout.gw]);
    }
    let mut gw_connections = Vec::with_capacity(layout.da9_slots.len() * 2);
    for &(city_index, slot) in &layout.da9_slots {
        gw_connections.push(slot);
        gw_connections.push(layout.anchors[city_index]);
    }
    units[index_of(layout.gw)].set_connections(gw_connections);
    // 9. Validate slots and connections, then wrap as a sparse table.
    if slots.windows(2).any(|window| window[0] >= window[1])
        || slots.iter().any(|&slot| slot >= layout.max_slots)
    {
        return Err(SharedPlotError::Unit(UnitError::SparseSlotOrder {
            index: 0,
            slot: slots.first().copied().unwrap_or(0),
        }));
    }
    for (unit, &slot) in units.iter().zip(&slots) {
        for &connection in &unit.connections {
            if connection == slot || slots.binary_search(&connection).is_err() {
                return Err(SharedPlotError::InvalidConnection { slot, connection });
            }
        }
    }
    let table = UnitTable::from_units(units)?;
    Ok(SparseUnitTable {
        table,
        slots,
        max_slots: layout.max_slots,
    })
}

/// Pair/aux slot indices of one ordered pair (`from -> to`).
#[derive(Clone, Copy)]
struct PairSlots {
    /// Pair-marker slot.
    pair: u32,
    /// `[788D, 8C7E, CAC, EBC]` slots owned by this direction.
    aux: [u32; 4],
}

/// Type-check the unused import warning: `RegionShapeTemplateStates` appears in helper signatures.
#[allow(dead_code)]
fn _shape_states_type_marker(_: &RegionShapeTemplateStates) {}
