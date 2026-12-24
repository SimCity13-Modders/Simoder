#![forbid(unsafe_code)]

//! Region site-0 and city unit-table plans for network-authored EGB states.
//!
//! Both builders are deterministic functions of plain placement data (no filesystem, clock or RNG).
//! Region layout:
//!
//! - **Tier R1 (always):** one shared-plot `0x8C9C3F0F` plot anchor per city at its absolute
//!   position `[x, y, anchor_z]` (uid = city uid, identity rotation, flags 14, ctrl
//!   `[0,0,0xFFFFFFFF,0]`, the 22 retail anchor bins with the four deposit claim ratings and
//!   `0xEAFB3FE5 = 0`), one `0x0EAA3965` Great-Works site unit at each Great-Work centre with two
//!   `0xDA9FC2BA` aux units per Great Work, and two plot auxiliaries per city (`0x752D7FDD` at
//!   `anchor + (0, -4000, +800)`, `0x133D5E11` at `anchor + (0, +4000, +800)`, flags 14, ctrl
//!   `[0,0,0xFFFFFFFF,3]`, connected to their city's anchor). The `0x7C69400A` 155-bin route
//!   controller and the approach/junction/interchange markers of the full Confluence layout are
//!   not emitted by this path; the anchor family is the load-bearing region-view plot target.
//!   Connections bind each anchor to
//!   its Great Work's site + aux units and both plot auxiliaries (and to its pair markers when
//!   enabled); the Great Work site connects its component's anchors and its aux units, and each
//!   aux connects the first/second component anchor and the site.
//! - **Tier R2 (option `pair_markers`):** two `0x98222E3C` pair markers per two-city component at
//!   the 10% offset (`city_i + 0.1 * (partner - city_i)`), each connected to its own city anchor
//!   and its partner's pair marker; the anchors also list their own and their partner's pair
//!   marker.
//!
//! City layout follows section 3.3: the shipped 8 km donor 14-unit tail is rebuilt/extended with
//! one CityBox per region city, one Great-Works proxy per Great Work, a Great-Works link unit for
//! each attached Great Work, the RoadPortal relocated to the authored portal with an outward
//! tangent rotation, the donor local rail/boat/air portals, the donor trading hub bound to the
//! road-connected trade partner (or its own uid when it has none), optional Vanilla-parity
//! other-city trade links + boat/air proxies (option `trade_links`), and explicit `0x22DD0345`
//! edge-marker units at the caller-supplied city-local placements.
//!
//! `UnitOptions::minimal()` is the tier the cargo plan and mount emit: `plan.rs::regional_egb_for`
//! hardcodes it. `UnitOptions::full()` (Tier R2 pair markers + Tier C2 other-city links) is a
//! library / offline-verifier tier only; no plan or mount setting selects it today.
//!
//! # Determinism, UIDs and slots
//!
//! Records are emitted in a fixed slot order (documented on each builder). Site-bound units reuse
//! the site uid (`EAD38A03` = city uid, `32324E80` = Great-Work uid, region plot anchor = city
//! uid, region `0EAA3965` = Great-Work uid); every other unit receives consecutive uids starting
//! at `max(site uid) + 1` in slot order. `next_uid = max(uid) + 1`. Connection words are slot
//! indices in the same table. These builders return the local allocation; `build_regional_egb`
//! rebases the internal uids into the region slot's reserved block
//! (`0x6000_0000 + slot * 512`, region/city sub-blocks) when the binding carries a region slot, so
//! adjacent regions never share an EGB unit uid (see `allocation::site_uids`).
//!
//! # Trade partner / link ids
//!
//! `0x4109A3CD`'s `0x29BFE583` bin carries the trade partner city uid: for a two-city component
//! the other city, otherwise the next city in the same component (cyclic in binding order). A city
//! alone in its road component (including a single-city region) is its own partner: it has no
//! road-connected trading partner, so the hub binds its own uid and Tier C2 emits no other-city
//! links for it; links to an isolated target city are likewise omitted (no B trade row exists for
//! an unconnected pair). For components of exactly two cities with at most three components the
//! other-city link ids mirror the Vanilla B trade-row families (in-cluster `CD`; `CE/CF` for
//! component ranks 0-1; `C8/C9` for 0-2; `CA/CB` for 1-2, first id when both cities have the same
//! position inside their component). Other shapes (for example one component holding six cities)
//! fall back to `0x4109A3CD` for the cyclic partner and `0x4109A3CE`, `0x4109A3CF`, `0x4109A3C8`,
//! `0x4109A3C9`, `0x4109A3CA`, `0x4109A3CB` in target binding order for the remaining links.

use std::collections::HashMap;

use thiserror::Error;

use crate::schema4::deposits::ClaimRatings;

use super::region_units::{
    NORTH_PLOT_AUX_ID, NORTH_PLOT_AUX_Y_OFFSET, PLOT_AUX_Z_OFFSET, SHARED_PLOT_ANCHOR_ID,
    SOUTH_PLOT_AUX_ID, SOUTH_PLOT_AUX_Y_OFFSET, anchor_bins, control16, placed_record,
};
use super::road_network::EdgeMarkerLocal;
use super::units::{
    IDENTITY_ROTATION, REGION_UNIT_MAP_HALF, UnitError, UnitRecord, UnitTable, donor_city_units,
    template,
};

/// Telemetry unit id.
pub const TELEMETRY_ID: u32 = 0x484E_6E46;
/// Global controller unit id.
pub const CONTROLLER_ID: u32 = 0xE970_8DA6;
/// City box unit id (`0x29BFE583` bin = city uid).
pub const CITY_BOX_ID: u32 = 0xEAD3_8A03;
/// Map handler unit id (118 bins in the donor).
pub const MAP_HANDLER_ID: u32 = 0xFDC1_2539;
/// Donor data-view unit id.
pub const DATA_VIEW_ID: u32 = 0x9085_E5AC;
/// Region aux node at local `(0, -4000)`.
pub const REGION_AUX_SOUTH_ID: u32 = 0xF9CB_4467;
/// Region aux node at local `(0, 4000)`.
pub const REGION_AUX_NORTH_ID: u32 = 0xC557_A5D1;
/// Trading city connection hub (`0x29BFE583` bin = road-connected trade-partner uid, or the
/// city's own uid when it is alone in its road component).
pub const TRADING_CITY_CONNECTION_ID: u32 = 0x4109_A3CD;
/// Rail portal unit id.
pub const RAIL_PORTAL_ID: u32 = 0xA30B_4F58;
/// Boat portal unit id.
pub const BOAT_PORTAL_ID: u32 = 0xB942_6ECA;
/// Air portal unit id.
pub const AIR_PORTAL_ID: u32 = 0xC069_767C;
/// Region edge-marker unit id.
pub const EDGE_MARKER_UNIT_ID: u32 = super::state_templates::EDGE_MARKER_UNIT_ID;
/// Great Works site unit id.
pub const GREAT_WORK_SITE_ID: u32 = 0x0EAA_3965;
/// Great Works aux unit id (two per Great Work).
pub const GREAT_WORK_AUX_ID: u32 = 0xDA9F_C2BA;
/// In-cluster pair marker (`0x98222E3C`).
pub const PAIR_MARKER_ID: u32 = 0x9822_2E3C;
/// City-side Great-Works proxy (`0x29BFE583` bin = Great-Work uid).
pub const GREAT_WORK_CITY_PROXY_ID: u32 = 0x3232_4E80;
/// City-side Great-Works link (`32324E80` <-> `8C214A11`).
pub const GREAT_WORK_CITY_LINK_ID: u32 = 0x8C21_4A11;
/// Trade-link template family (all `0x4109A3C8..CD` share one 945-bin set).
pub const TRADE_LINK_TEMPLATE_ID: u32 = 0x4109_A3C8;
/// Trade link to the primary/partner city (`0x4109A3CD` hub).
pub const TRADE_LINK_PARTNER_ID: u32 = TRADING_CITY_CONNECTION_ID;
/// Remaining Vanilla trade-link family ids in fallback order.
pub const TRADE_LINK_FALLBACK_IDS: [u32; 6] = [
    0x4109_A3CE,
    0x4109_A3CF,
    0x4109_A3C8,
    0x4109_A3C9,
    0x4109_A3CA,
    0x4109_A3CB,
];
/// Schematic height of trading/link/pair units above the terrain (`244.7` m; donor trading z,
/// about +1,090 m above the flat `-846` road level, matching Caspiar's schematic height).
pub const SCHEMATIC_UNIT_Z: f32 = super::state_templates::TRADING_POSITION[2];
/// Trading hub position when the portal is not near this local point (`donor` local `(2048, 0)`).
pub const TRADING_LOCAL_DONOR: [f32; 2] = [
    super::state_templates::TRADING_POSITION[0],
    super::state_templates::TRADING_POSITION[1],
];
/// Trading hub position when the authored portal is within [`TRADING_CONFLICT_RADIUS`] of
/// `(2048, 0)` (on the spine, 1024 m from a city-centre portal).
pub const TRADING_LOCAL_OFFSET: [f32; 2] = [2048.0, 1024.0];
/// Distance at which the trading hub avoids sharing the portal's XY position (metres).
pub const TRADING_CONFLICT_RADIUS: f32 = 256.0;
/// Remote boat-proxy schematic z (`-863`; donor local boat portal).
pub const REMOTE_BOAT_Z: f32 = super::state_templates::BOAT_PORTAL_POSITION[2];
/// Remote air-proxy schematic z (`-155.3`; donor local air portal).
pub const REMOTE_AIR_Z: f32 = super::state_templates::AIR_PORTAL_POSITION[2];

/// City placement in region-page metres, its bound site uid and its box half extents.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RegionCityPlacement {
    /// Bound city site uid (`binding[i].city_uid`; e.g. `0x534D0000 + i`).
    pub uid: u32,
    /// City centre X in region metres.
    pub x_meters: f32,
    /// City centre Y in region metres.
    pub y_meters: f32,
    /// Terrain height at the city origin in region metres (the region plot anchor `z`).
    ///
    /// `plan.rs` takes the centre word of the city F0 field derived from the region `terrain.png`
    /// at the city's map position and converts it with `word / 32 - 1024` (flat fallback `5696` →
    /// `-846`); synthetic/library callers use the city-origin terrain or `road_elevation` (`-846`).
    /// The anchor is placed here while Great-Work
    /// site/aux units and city CityBoxes keep [`RegionUnitInputs::road_elevation`].
    pub anchor_z: f32,
    /// City box half extents `[width / 2, height / 2]` in metres (8 km city: `[4096, 4096]`).
    /// [`super::regional_egb::build_regional_egb`] bounds the edge-marker box with it, and
    /// [`city_unit_table`] normalizes city-unit map coordinates by the X half (`width / 2`).
    /// Region unit positions use [`REGION_UNIT_MAP_HALF`] and ignore the box.
    pub box_half_meters: [f32; 2],
    /// Optional per-city deposit claim ratings written into the region plot anchor bins
    /// (`0x5A068F86` `HasCoal`, `0x6AAD3F41` `HasOil`, `0x4FAD14C9` `HasOre`, `0x6AA4AD48`
    /// `HasWater`). `None` writes [`ClaimRatings::ZERO`] (no claimed deposits) so a generic
    /// caller never inherits donor-template values; `plan.rs` always populates it from each city's
    /// effective deposit layers (maskless cities project to the FULL default, rating 3).
    pub deposit_ratings: Option<ClaimRatings>,
}

/// Great-Work placement in region-page metres and its **binding-owned** allocated site uid.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GreatWorkPlacement {
    /// Allocated Great-Work site uid from the synthesis binding (`SynthesisBinding::great_work_uids[i]`;
    /// allocation reserves it after the region's city uids).
    pub site_uid: u32,
    /// Great Works centre X in region metres.
    pub x_meters: f32,
    /// Great Works centre Y in region metres.
    pub y_meters: f32,
}

/// Road-component partition from the authored region format (`RegionConnectivity`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnitGraphInput<'a> {
    /// Component label per city (`city_component`), in city binding order.
    pub city_components: &'a [usize],
    /// Component label per Great Work (`great_work_component`), in Great-Work binding order.
    pub great_work_components: &'a [Option<usize>],
}

/// Optional unit tiers. [`UnitOptions::minimal`] is the Tier R1 / core city set emitted by
/// `plan_region`/mount; [`UnitOptions::full`] adds the Vanilla-parity Tier R2 pair markers and
/// Tier C2 other-city trade links and is a library / offline-verifier tier only (no plan or mount
/// configuration selects it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct UnitOptions {
    /// Emit region `0x98222E3C` pair markers for two-city components (Tier R2).
    pub pair_markers: bool,
    /// Emit city other-city trade links and remote boat/air proxies (Tier C2).
    pub trade_links: bool,
}

impl UnitOptions {
    /// Minimal evidence-based set: region Tier R1 + core city units without pair markers or remote
    /// links. This is the tier `plan_region`/mount always emits.
    pub const fn minimal() -> Self {
        Self {
            pair_markers: false,
            trade_links: false,
        }
    }

    /// Vanilla-parity set: Tier R1 + R2 + core city units + Tier C2 trade links. Library and
    /// offline-verifier tier only; `plan_region`/mount never select it.
    pub const fn full() -> Self {
        Self {
            pair_markers: true,
            trade_links: true,
        }
    }
}

/// Inputs for [`region_unit_table`].
#[derive(Debug, Clone, Copy)]
pub struct RegionUnitInputs<'a> {
    /// Region cities in binding order.
    pub cities: &'a [RegionCityPlacement],
    /// Great Works in binding order (allocated site uids).
    pub great_works: &'a [GreatWorkPlacement],
    /// Road-component partition.
    pub graph: UnitGraphInput<'a>,
    /// Road elevation (`z`) for Great-Work site/aux units; city plot anchors use each
    /// [`RegionCityPlacement::anchor_z`].
    pub road_elevation: f32,
    /// Unit tier options.
    pub options: UnitOptions,
}

/// Inputs for [`city_unit_table`].
#[derive(Debug, Clone, Copy)]
pub struct CityUnitInputs<'a> {
    /// City index in binding order.
    pub city_index: usize,
    /// Region cities in binding order.
    pub cities: &'a [RegionCityPlacement],
    /// Great Works in binding order.
    pub great_works: &'a [GreatWorkPlacement],
    /// Road-component partition.
    pub graph: UnitGraphInput<'a>,
    /// Road elevation (`z`) for ground units (CityBoxes, Great-Work proxies/links); the portal
    /// position and edge-marker placements carry their own resolved path `z`.
    pub road_elevation: f32,
    /// Authored portal position in city-local metres (region portal minus city origin).
    pub portal_position: [f32; 3],
    /// Outward-tangent portal rotation from `RoadNetwork::portal_rotation`.
    pub portal_rotation: [f32; 9],
    /// City-local edge-marker placements from `RoadNetwork::edge_marker`.
    pub edge_markers: &'a [EdgeMarkerLocal],
    /// Unit tier options.
    pub options: UnitOptions,
}

/// Unit-plan construction failure.
#[derive(Debug, Error)]
pub enum UnitPlanError {
    /// Lower-level unit record/table/template error.
    #[error(transparent)]
    Unit(#[from] UnitError),
    /// No cities were supplied.
    #[error("a network-authored EGB state needs at least one city")]
    NoCities,
    /// A city or Great-Work site uid is zero (reserved for the uid allocator).
    #[error("site uid for {kind} {index} is 0; site uids must be non-zero")]
    ZeroSiteUid {
        /// `"city"` or `"great work"`.
        kind: &'static str,
        /// Binding index.
        index: usize,
    },
    /// A city or Great-Work site uid exceeds `i32::MAX`, the largest positive `0x29BFE583` site
    /// bin value; it is rejected instead of saturating the bin.
    #[error(
        "site uid 0x{uid:08X} for {kind} {index} exceeds i32::MAX; the site bin cannot store it"
    )]
    SiteUidOutOfRange {
        /// `"city"` or `"great work"`.
        kind: &'static str,
        /// Binding index.
        index: usize,
        /// Rejected site uid.
        uid: u32,
    },
    /// A city box half extent is not finite and positive.
    #[error("city {index} box half extents {box_half_meters:?} must be finite and positive")]
    BadCityBox {
        /// Binding index.
        index: usize,
        /// Supplied `[width / 2, height / 2]`.
        box_half_meters: [f32; 2],
    },
    /// A city plot-anchor height is not finite.
    #[error("city {index} anchor z is not finite")]
    NonFiniteAnchorZ {
        /// Binding index.
        index: usize,
    },
    /// A graph partition slice has the wrong length.
    #[error("unit graph field {field} has {actual} entries, expected {expected}")]
    GraphLength {
        /// Field name.
        field: &'static str,
        /// Expected length.
        expected: usize,
        /// Supplied length.
        actual: usize,
    },
    /// The city index is out of range.
    #[error("city index {index} is out of range for {cities} cities")]
    CityOutOfRange {
        /// Supplied city index.
        index: usize,
        /// Number of cities.
        cities: usize,
    },
    /// The shipped donor table no longer has the expected record at a donor slot.
    #[error("donor city unit slot {slot} is 0x{actual:08X}; expected 0x{expected:08X}")]
    DonorLayout {
        /// Donor slot.
        slot: usize,
        /// Expected unit id.
        expected: u32,
        /// Actual unit id.
        actual: u32,
    },
}

/// Trade partner index for `city_index`: other city of a two-city component, otherwise the next
/// city in the same road component (cyclic in binding order). A city alone in its component
/// (including a single-city region) is its own partner: there is no road-connected trading
/// partner to bind, so callers bind its own uid instead of an unconnected city.
pub fn trade_partner_index(city_index: usize, city_components: &[usize]) -> usize {
    let count = city_components.len();
    if count <= 1 {
        return city_index;
    }
    let component = city_components[city_index];
    let members: Vec<usize> = (0..count)
        .filter(|&index| city_components[index] == component)
        .collect();
    if members.len() == 2 {
        return if members[0] == city_index {
            members[1]
        } else {
            members[0]
        };
    }
    if members.len() > 1 {
        let position = members
            .iter()
            .position(|&index| index == city_index)
            .unwrap_or(0);
        return members[(position + 1) % members.len()];
    }
    city_index
}

/// Trade-link unit id for `city_index -> target_index`.
///
/// Returns `0x4109A3CD` for the partner target. For the Vanilla-compatible shape (every component
/// has exactly two cities and there are at most three components) the other-city ids follow the B
/// trade-row families: component ranks (0,1) -> `0x4109A3CE`/`0x4109A3CF`, (0,2) ->
/// `0x4109A3C8`/`0x4109A3C9`, (1,2) -> `0x4109A3CA`/`0x4109A3CB`; the first id is used when both
/// cities hold the same local index inside their component, the second otherwise. Any other shape
/// assigns the remaining fallback ids in target binding order over the non-isolated targets. A
/// city alone in its component is its own partner, so no target maps to `0x4109A3CD`;
/// [`city_unit_table`] emits no Tier C2 links for an isolated city or to an isolated target, so
/// the fallback list follows the emitted targets (when every other city is isolated the first
/// fallback id is returned for direct calls).
pub fn trade_link_unit_id(
    city_index: usize,
    target_index: usize,
    city_components: &[usize],
) -> u32 {
    if target_index == trade_partner_index(city_index, city_components) {
        return TRADE_LINK_PARTNER_ID;
    }
    let count = city_components.len();
    let mut labels: Vec<usize> = city_components.to_vec();
    labels.sort_unstable();
    labels.dedup();
    let two_city_components = labels.iter().all(|&label| {
        city_components
            .iter()
            .filter(|&&value| value == label)
            .count()
            == 2
    });
    if two_city_components && (2..=3).contains(&labels.len()) {
        let rank = |label: usize| labels.iter().position(|&value| value == label).unwrap_or(0);
        let local_index = |city: usize| -> usize {
            let label = city_components[city];
            (0..city)
                .filter(|&index| city_components[index] == label)
                .count()
        };
        let city_rank = rank(city_components[city_index]);
        let target_rank = rank(city_components[target_index]);
        let pair = (city_rank.min(target_rank), city_rank.max(target_rank));
        let (same_rank_id, other_rank_id) = match pair {
            (0, 1) => (0x4109_A3CE, 0x4109_A3CF),
            (0, 2) => (0x4109_A3C8, 0x4109_A3C9),
            (1, 2) => (0x4109_A3CA, 0x4109_A3CB),
            _ => (TRADE_LINK_FALLBACK_IDS[0], TRADE_LINK_FALLBACK_IDS[1]),
        };
        return if local_index(city_index) == local_index(target_index) {
            same_rank_id
        } else {
            other_rank_id
        };
    }
    let partner = trade_partner_index(city_index, city_components);
    let others: Vec<usize> = (0..count)
        .filter(|&index| {
            index != city_index && index != partner && !is_isolated_city(index, city_components)
        })
        .collect();
    let position = others
        .iter()
        .position(|&index| index == target_index)
        .unwrap_or(0);
    TRADE_LINK_FALLBACK_IDS[position % TRADE_LINK_FALLBACK_IDS.len()]
}

/// Clone the donor city record at `slot`, require its id to equal `expected_id` and return the
/// copy ready to be relocated/site-bound.
fn donor_record(
    donor: &[UnitRecord],
    slot: usize,
    expected_id: u32,
) -> Result<UnitRecord, UnitPlanError> {
    let record = donor.get(slot).ok_or(UnitPlanError::DonorLayout {
        slot,
        expected: expected_id,
        actual: 0,
    })?;
    if record.id != expected_id {
        return Err(UnitPlanError::DonorLayout {
            slot,
            expected: expected_id,
            actual: record.id,
        });
    }
    Ok(record.clone())
}

/// Validate placements and graph lengths: non-empty cities, graph slice lengths, finite positive
/// city box half extents, non-zero site uids and site uids representable as positive `i32` bins
/// (the `0x29BFE583` limit).
///
/// # Errors
///
/// Returns [`UnitPlanError::NoCities`], [`UnitPlanError::GraphLength`],
/// [`UnitPlanError::BadCityBox`], [`UnitPlanError::ZeroSiteUid`] or
/// [`UnitPlanError::SiteUidOutOfRange`].
fn validate_common(
    cities: &[RegionCityPlacement],
    great_works: &[GreatWorkPlacement],
    graph: &UnitGraphInput<'_>,
) -> Result<(), UnitPlanError> {
    if cities.is_empty() {
        return Err(UnitPlanError::NoCities);
    }
    if graph.city_components.len() != cities.len() {
        return Err(UnitPlanError::GraphLength {
            field: "city_components",
            expected: cities.len(),
            actual: graph.city_components.len(),
        });
    }
    if graph.great_work_components.len() != great_works.len() {
        return Err(UnitPlanError::GraphLength {
            field: "great_work_components",
            expected: great_works.len(),
            actual: graph.great_work_components.len(),
        });
    }
    for (index, city) in cities.iter().enumerate() {
        if !(city.box_half_meters[0].is_finite()
            && city.box_half_meters[1].is_finite()
            && city.box_half_meters[0] > 0.0
            && city.box_half_meters[1] > 0.0)
        {
            return Err(UnitPlanError::BadCityBox {
                index,
                box_half_meters: city.box_half_meters,
            });
        }
        if !city.anchor_z.is_finite() {
            return Err(UnitPlanError::NonFiniteAnchorZ { index });
        }
        if city.uid == 0 {
            return Err(UnitPlanError::ZeroSiteUid {
                kind: "city",
                index,
            });
        }
        if city.uid > i32::MAX as u32 {
            return Err(UnitPlanError::SiteUidOutOfRange {
                kind: "city",
                index,
                uid: city.uid,
            });
        }
    }
    for (index, work) in great_works.iter().enumerate() {
        if work.site_uid == 0 {
            return Err(UnitPlanError::ZeroSiteUid {
                kind: "great work",
                index,
            });
        }
        if work.site_uid > i32::MAX as u32 {
            return Err(UnitPlanError::SiteUidOutOfRange {
                kind: "great work",
                index,
                uid: work.site_uid,
            });
        }
    }
    Ok(())
}

/// Whether `city_index` is alone in its road component (no road-connected partner city).
fn is_isolated_city(city_index: usize, city_components: &[usize]) -> bool {
    let Some(&component) = city_components.get(city_index) else {
        return false;
    };
    city_components
        .iter()
        .filter(|&&label| label == component)
        .count()
        <= 1
}

/// Assign consecutive uids from `max(site uid) + 1` to every unit whose uid is 0.
fn allocate_uids(units: &mut [UnitRecord]) -> Result<UnitTable, UnitPlanError> {
    let next = units
        .iter()
        .map(|unit| unit.uid)
        .filter(|&uid| uid != 0)
        .max()
        .unwrap_or(0)
        .saturating_add(1);
    let mut next = next;
    for unit in units.iter_mut() {
        if unit.uid == 0 {
            unit.uid = next;
            next = next.saturating_add(1);
        }
    }
    Ok(UnitTable::from_units(units.to_vec())?)
}

/// Build the region site-0 unit table (Tier R1, plus Tier R2 pair markers when enabled).
///
/// Slot order: one plot anchor `0x8C9C3F0F` per city in binding order (uid = city uid, position
/// `[x, y, anchor_z]`, identity rotation, flags 14, ctrl `[0, 0, 0xFFFFFFFF, 0]`, the 22 bins from
/// `anchor_bins` with `0xEAFB3FE5 = 0`), then for each Great Work in binding order
/// `[0x0EAA3965, 0xDA9FC2BA, 0xDA9FC2BA]`, then two plot auxiliaries per city in binding order
/// (`0x752D7FDD` south at `[x, y - 4000, anchor_z + 800]`, `0x133D5E11` north at
/// `[x, y + 4000, anchor_z + 800]`, flags 14, ctrl `[0, 0, 0xFFFFFFFF, 3]`), then (when
/// `pair_markers`) two `0x98222E3C` per two-city component in binding order. The deposit claim
/// ratings come from [`RegionCityPlacement::deposit_ratings`], defaulting to
/// [`ClaimRatings::ZERO`] when absent. Connections and uids are bound as documented on the module;
/// anchor connections list pair markers (when enabled), component Great-Work site/aux units, and
/// the two plot auxiliaries, in that order.
///
/// The 155-bin `0x7C69400A` route controller and approach/junction/interchange markers of the full
/// Confluence layout are not emitted here (residual; see `ANCHORS-CONTRACT.md`).
///
/// # Errors
///
/// Returns [`UnitPlanError`] for empty/length-mismatched inputs, non-finite anchor heights, zero
/// site uids, template/record errors or duplicate uids.
pub fn region_unit_table(inputs: &RegionUnitInputs<'_>) -> Result<UnitTable, UnitPlanError> {
    let RegionUnitInputs {
        cities,
        great_works,
        graph,
        road_elevation,
        options,
    } = *inputs;
    validate_common(cities, great_works, &graph)?;
    let mut units: Vec<UnitRecord> = Vec::new();
    // 1. Shared-plot anchors, one per city (uid = city uid; 22 retail bins, EAFB3FE5 = 0).
    let mut anchor_slots: Vec<usize> = Vec::with_capacity(cities.len());
    for city in cities {
        let ratings = city.deposit_ratings.unwrap_or(ClaimRatings::ZERO);
        let mut record = placed_record(
            SHARED_PLOT_ANCHOR_ID,
            city.uid,
            [city.x_meters, city.y_meters, city.anchor_z],
            IDENTITY_ROTATION,
            14,
            control16(0, 0),
            anchor_bins(ratings, 0),
        );
        record.set_connections(Vec::new());
        anchor_slots.push(units.len());
        units.push(record);
    }
    // 2. Great-Works site + two aux units per Great Work.
    let mut work_slots: Vec<(usize, usize, usize)> = Vec::with_capacity(great_works.len());
    for work in great_works {
        let mut site = template(GREAT_WORK_SITE_ID, 0)?;
        site.place(
            [work.x_meters, work.y_meters, road_elevation],
            IDENTITY_ROTATION,
            REGION_UNIT_MAP_HALF,
        );
        site.uid = work.site_uid;
        site.set_connections(Vec::new());
        let site_slot = units.len();
        units.push(site);
        let mut aux_slots = Vec::with_capacity(2);
        for _ in 0..2 {
            let mut aux = template(GREAT_WORK_AUX_ID, 0)?;
            aux.place(
                [work.x_meters, work.y_meters, road_elevation],
                IDENTITY_ROTATION,
                REGION_UNIT_MAP_HALF,
            );
            aux.uid = 0;
            aux.set_connections(Vec::new());
            aux_slots.push(units.len());
            units.push(aux);
        }
        work_slots.push((site_slot, aux_slots[0], aux_slots[1]));
    }
    // 3. Two plot auxiliaries per city, after the Great-Work block: south then north.
    let mut plot_aux_slots: Vec<(usize, usize)> = Vec::with_capacity(cities.len());
    for city in cities {
        let south_slot = units.len();
        let mut south = placed_record(
            SOUTH_PLOT_AUX_ID,
            0,
            [
                city.x_meters,
                city.y_meters + SOUTH_PLOT_AUX_Y_OFFSET,
                city.anchor_z + PLOT_AUX_Z_OFFSET,
            ],
            IDENTITY_ROTATION,
            14,
            control16(0, 3),
            Vec::new(),
        );
        south.set_connections(Vec::new());
        units.push(south);
        let north_slot = units.len();
        let mut north = placed_record(
            NORTH_PLOT_AUX_ID,
            0,
            [
                city.x_meters,
                city.y_meters + NORTH_PLOT_AUX_Y_OFFSET,
                city.anchor_z + PLOT_AUX_Z_OFFSET,
            ],
            IDENTITY_ROTATION,
            14,
            control16(0, 3),
            Vec::new(),
        );
        north.set_connections(Vec::new());
        units.push(north);
        plot_aux_slots.push((south_slot, north_slot));
    }
    // 4. Optional Tier R2 pair markers for two-city components.
    let mut pair_slots: HashMap<usize, usize> = HashMap::new();
    if options.pair_markers {
        let mut labels: Vec<usize> = graph.city_components.to_vec();
        labels.sort_unstable();
        labels.dedup();
        for label in labels {
            let members: Vec<usize> = (0..cities.len())
                .filter(|&index| graph.city_components[index] == label)
                .collect();
            if members.len() != 2 {
                continue;
            }
            let (first, second) = (members[0], members[1]);
            for (from, to) in [(first, second), (second, first)] {
                let mut record = template(PAIR_MARKER_ID, 0)?;
                let from_city = cities[from];
                let to_city = cities[to];
                record.place(
                    [
                        from_city.x_meters + 0.1 * (to_city.x_meters - from_city.x_meters),
                        from_city.y_meters + 0.1 * (to_city.y_meters - from_city.y_meters),
                        SCHEMATIC_UNIT_Z,
                    ],
                    IDENTITY_ROTATION,
                    REGION_UNIT_MAP_HALF,
                );
                record.uid = 0;
                record.set_connections(Vec::new());
                pair_slots.insert(from, units.len());
                units.push(record);
            }
        }
    }
    // 5. Bind connections now that every slot is known.
    for city_index in 0..cities.len() {
        let component = graph.city_components[city_index];
        let mut connections: Vec<u32> = Vec::new();
        if let Some(&own_pair) = pair_slots.get(&city_index) {
            let partner = trade_partner_index(city_index, graph.city_components);
            connections.push(own_pair as u32);
            if let Some(&partner_pair) = pair_slots.get(&partner) {
                connections.push(partner_pair as u32);
            }
        }
        for (work_index, &(site_slot, aux_a, aux_b)) in work_slots.iter().enumerate() {
            if graph.great_work_components[work_index] == Some(component) {
                connections.push(site_slot as u32);
                connections.push(aux_a as u32);
                connections.push(aux_b as u32);
            }
        }
        let (south_slot, north_slot) = plot_aux_slots[city_index];
        connections.push(south_slot as u32);
        connections.push(north_slot as u32);
        units[anchor_slots[city_index]].set_connections(connections);
        units[south_slot].set_connections(vec![anchor_slots[city_index] as u32]);
        units[north_slot].set_connections(vec![anchor_slots[city_index] as u32]);
    }
    for (work_index, &(site_slot, aux_a, aux_b)) in work_slots.iter().enumerate() {
        let component = graph.great_work_components[work_index];
        let markers: Vec<usize> = match component {
            Some(label) => (0..cities.len())
                .filter(|&index| graph.city_components[index] == label)
                .map(|index| anchor_slots[index])
                .collect(),
            None => Vec::new(),
        };
        let site_connections = match markers.as_slice() {
            [first, second] => vec![aux_a as u32, *first as u32, aux_b as u32, *second as u32],
            _ => {
                let mut connections = vec![aux_a as u32, aux_b as u32];
                connections.extend(markers.iter().map(|&slot| slot as u32));
                connections
            }
        };
        units[site_slot].set_connections(site_connections);
        let first_marker = markers.first().copied();
        let second_marker = markers.get(1).copied().or(first_marker);
        units[aux_a].set_connections(
            first_marker
                .map(|marker| vec![marker as u32, site_slot as u32])
                .unwrap_or_else(|| vec![site_slot as u32]),
        );
        units[aux_b].set_connections(
            second_marker
                .map(|marker| vec![marker as u32, site_slot as u32])
                .unwrap_or_else(|| vec![site_slot as u32]),
        );
    }
    for (city_index, &own_pair) in &pair_slots {
        let partner = trade_partner_index(*city_index, graph.city_components);
        let mut connections = vec![anchor_slots[*city_index] as u32];
        if let Some(&partner_pair) = pair_slots.get(&partner) {
            connections.push(partner_pair as u32);
        }
        units[own_pair].set_connections(connections);
    }
    allocate_uids(&mut units)
}

/// Build the CityBox records (`0xEAD38A03`) for one city state's tail: one per region city at
/// `(other - own)` in city-local coordinates, with the `0x29BFE583` site bin and record uid both
/// set to that city's allocated uid. The map half extent is the own city's `width / 2` (a 4 km
/// city normalizes by 2048, a 2 km city by 1024, an 8 km city by 4096).
///
/// Used by [`city_unit_table`] for synthesized city tails: region-view items are created
/// from CityBox units, one per region city.
///
/// # Errors
///
/// Returns [`UnitPlanError`] for an empty/out-of-range city list, a zero or out-of-range site uid,
/// an invalid city box, a donor-template layout mismatch or a record error.
pub fn city_box_records(
    cities: &[RegionCityPlacement],
    own_city_index: usize,
    road_elevation: f32,
) -> Result<Vec<UnitRecord>, UnitPlanError> {
    if cities.is_empty() {
        return Err(UnitPlanError::NoCities);
    }
    let own = cities
        .get(own_city_index)
        .ok_or(UnitPlanError::CityOutOfRange {
            index: own_city_index,
            cities: cities.len(),
        })?;
    for (index, city) in cities.iter().enumerate() {
        if city.uid == 0 {
            return Err(UnitPlanError::ZeroSiteUid {
                kind: "city",
                index,
            });
        }
        if city.uid > i32::MAX as u32 {
            return Err(UnitPlanError::SiteUidOutOfRange {
                kind: "city",
                index,
                uid: city.uid,
            });
        }
        if !(city.box_half_meters[0].is_finite()
            && city.box_half_meters[0] > 0.0
            && city.box_half_meters[1].is_finite()
            && city.box_half_meters[1] > 0.0)
        {
            return Err(UnitPlanError::BadCityBox {
                index,
                box_half_meters: city.box_half_meters,
            });
        }
    }
    if !(road_elevation.is_finite()
        && own.box_half_meters[0].is_finite()
        && own.box_half_meters[0] > 0.0)
    {
        return Err(UnitPlanError::BadCityBox {
            index: own_city_index,
            box_half_meters: own.box_half_meters,
        });
    }
    let donor = donor_city_units()?;
    let donor_units = &donor.units;
    let map_half = own.box_half_meters[0];
    let mut records = Vec::with_capacity(cities.len());
    for other in cities {
        let mut record = donor_record(donor_units, 2, CITY_BOX_ID)?;
        record.set_site_uid(other.uid)?;
        record.place(
            [
                other.x_meters - own.x_meters,
                other.y_meters - own.y_meters,
                road_elevation,
            ],
            IDENTITY_ROTATION,
            map_half,
        );
        record.uid = other.uid;
        record.set_connections(Vec::new());
        records.push(record);
    }
    Ok(records)
}

/// Build one city's unit table (core city set, plus Tier C2 trade links when enabled).
///
/// Slot order: telemetry, controller, `EAD38A03` per region city (binding order), `32324E80` per
/// Great Work (binding order), `8C214A11` per attached Great Work, `FDC12539`, `F9CB4467`,
/// `C557A5D1`, `9085E5AC`, `4109A3CD` hub, `A70FD2CA` road portal, `A30B4F58` rail portal,
/// `B9426ECA` boat portal, `C069767C` air portal, (`trade_link`, `B9426ECA`, `C069767C`) per
/// non-partner, non-isolated city when `trade_links`, then one `0x22DD0345` per supplied edge
/// marker. City-unit map coordinates normalize by the city's box X half (`width / 2`, see
/// [`RegionCityPlacement::box_half_meters`]); the donor 8 km city uses `4096`.
///
/// # Errors
///
/// Returns [`UnitPlanError`] for an out-of-range city, empty/length-mismatched inputs, invalid city
/// box extents, zero or out-of-range site uids, unexpected donor layout, template/record errors or
/// duplicate uids.
pub fn city_unit_table(inputs: &CityUnitInputs<'_>) -> Result<UnitTable, UnitPlanError> {
    let CityUnitInputs {
        city_index,
        cities,
        great_works,
        graph,
        road_elevation,
        portal_position,
        portal_rotation,
        edge_markers,
        options,
    } = *inputs;
    validate_common(cities, great_works, &graph)?;
    let city = cities
        .get(city_index)
        .ok_or(UnitPlanError::CityOutOfRange {
            index: city_index,
            cities: cities.len(),
        })?;
    let map_half = city.box_half_meters[0];
    let donor = donor_city_units()?;
    let donor_units = &donor.units;
    let mut units: Vec<UnitRecord> = Vec::new();
    // 1. Telemetry and controller (donor positions/flags unchanged; uid allocated).
    let mut telemetry = donor_record(donor_units, 0, TELEMETRY_ID)?;
    telemetry.uid = 0;
    telemetry.set_connections(Vec::new());
    units.push(telemetry);
    let mut controller = donor_record(donor_units, 1, CONTROLLER_ID)?;
    controller.uid = 0;
    controller.set_connections(Vec::new());
    units.push(controller);
    // 2. One CityBox per region city, at (other - own) relative position.
    units.extend(city_box_records(cities, city_index, road_elevation)?);
    // 3. Great-Works proxies, one per Great Work.
    let mut proxy_slots: Vec<usize> = Vec::with_capacity(great_works.len());
    for work in great_works {
        let mut record = template(GREAT_WORK_CITY_PROXY_ID, 0)?;
        record.set_site_uid(work.site_uid)?;
        record.place(
            [
                work.x_meters - city.x_meters,
                work.y_meters - city.y_meters,
                road_elevation,
            ],
            IDENTITY_ROTATION,
            map_half,
        );
        record.uid = work.site_uid;
        record.set_connections(Vec::new());
        proxy_slots.push(units.len());
        units.push(record);
    }
    // 4. Great-Works links for Great Works attached to this city's component.
    let city_component = graph.city_components[city_index];
    let mut link_slots: HashMap<usize, usize> = HashMap::new();
    for (work_index, work) in great_works.iter().enumerate() {
        if graph.great_work_components[work_index] != Some(city_component) {
            continue;
        }
        let mut record = template(GREAT_WORK_CITY_LINK_ID, 0)?;
        record.set_site_uid(work.site_uid)?;
        record.place(
            [
                work.x_meters - city.x_meters,
                work.y_meters - city.y_meters,
                road_elevation,
            ],
            IDENTITY_ROTATION,
            map_half,
        );
        record.uid = 0;
        record.set_connections(vec![proxy_slots[work_index] as u32]);
        link_slots.insert(work_index, units.len());
        units.push(record);
    }
    for (work_index, &proxy_slot) in proxy_slots.iter().enumerate() {
        let connections = link_slots
            .get(&work_index)
            .map(|&slot| vec![slot as u32])
            .unwrap_or_default();
        units[proxy_slot].set_connections(connections);
    }
    // 5. Remaining donor region auxiliaries/data-view units (donor positions, except the data view
    //    is re-spaced at the city centre below).
    let mut map_handler = donor_record(donor_units, 3, MAP_HANDLER_ID)?;
    map_handler.uid = 0;
    map_handler.set_connections(Vec::new());
    units.push(map_handler);
    for (slot, id) in [
        (5, REGION_AUX_SOUTH_ID),
        (6, REGION_AUX_NORTH_ID),
        (4, DATA_VIEW_ID),
    ] {
        let mut record = donor_record(donor_units, slot, id)?;
        record.uid = 0;
        record.set_connections(Vec::new());
        if id == DATA_VIEW_ID {
            // Retail convention (EP1 `rewrite.rs`): the data view is region-spaced at the own
            // city's region centre, not at the donor city-local offset. Keeping the donor local
            // offset made native region view place the plot at `anchor - DATA_VIEW`; emitting the
            // region-space centre aligns the native plot/box with the anchor (the same position
            // the retail and EP1 city states carry).
            let z = record.position[2];
            let rotation = record.rotation;
            record.place([city.x_meters, city.y_meters, z], rotation, map_half);
        }
        units.push(record);
    }
    // 6. Trading hub bound to the road-connected trade partner; a city alone in its component
    // binds its own uid because there is no connected partner (and no B trade rows).
    let partner_index = trade_partner_index(city_index, graph.city_components);
    let partner_uid = cities[partner_index].uid;
    let mut trading = donor_record(donor_units, 7, TRADING_CITY_CONNECTION_ID)?;
    trading.set_site_uid(partner_uid)?;
    let near_portal = (portal_position[0] - TRADING_LOCAL_DONOR[0])
        .hypot(portal_position[1] - TRADING_LOCAL_DONOR[1])
        <= TRADING_CONFLICT_RADIUS;
    let trading_xy = if near_portal {
        TRADING_LOCAL_OFFSET
    } else {
        TRADING_LOCAL_DONOR
    };
    let trading_rotation = trading.rotation;
    trading.place(
        [trading_xy[0], trading_xy[1], SCHEMATIC_UNIT_Z],
        trading_rotation,
        map_half,
    );
    trading.uid = 0;
    trading.set_connections(Vec::new());
    let trading_slot = units.len();
    units.push(trading);
    // 7. Road portal at the authored portal position/rotation.
    let mut road_portal = donor_record(donor_units, 8, super::road_network::ROAD_PORTAL_ID)?;
    road_portal.place(portal_position, portal_rotation, map_half);
    road_portal.uid = 0;
    road_portal.set_connections(vec![trading_slot as u32]);
    let road_portal_slot = units.len();
    units.push(road_portal);
    // 8. Local rail / boat / air portals (donor local positions).
    let mut rail = donor_record(donor_units, 9, RAIL_PORTAL_ID)?;
    rail.uid = 0;
    rail.set_connections(vec![trading_slot as u32]);
    let rail_slot = units.len();
    units.push(rail);
    let mut boat = donor_record(donor_units, 10, BOAT_PORTAL_ID)?;
    boat.uid = 0;
    boat.set_connections(vec![trading_slot as u32]);
    let boat_slot = units.len();
    units.push(boat);
    let mut air = donor_record(donor_units, 11, AIR_PORTAL_ID)?;
    air.uid = 0;
    air.set_connections(vec![trading_slot as u32]);
    let air_slot = units.len();
    units.push(air);
    units[trading_slot].set_connections(vec![
        road_portal_slot as u32,
        rail_slot as u32,
        boat_slot as u32,
        air_slot as u32,
    ]);
    // 9. Optional Tier C2 other-city trade links with remote boat/air proxies. An isolated city
    // has no B trade rows, and a pair with an isolated target is not road-connected: neither gets
    // a link (connected-pairScope evidence, Fixture B2 detached).
    if options.trade_links && !is_isolated_city(city_index, graph.city_components) {
        for (target_index, &target) in cities.iter().enumerate() {
            if target_index == city_index
                || target_index == partner_index
                || is_isolated_city(target_index, graph.city_components)
            {
                continue;
            }
            let link_id = trade_link_unit_id(city_index, target_index, graph.city_components);
            let mut link = template(TRADE_LINK_TEMPLATE_ID, 0)?;
            link.id = link_id;
            link.set_site_uid(target.uid)?;
            link.place(
                [
                    0.1 * (target.x_meters - city.x_meters),
                    0.1 * (target.y_meters - city.y_meters),
                    SCHEMATIC_UNIT_Z,
                ],
                IDENTITY_ROTATION,
                map_half,
            );
            link.uid = 0;
            link.set_connections(Vec::new());
            let link_slot = units.len();
            units.push(link);
            let relative = [
                target.x_meters - city.x_meters,
                target.y_meters - city.y_meters,
            ];
            let mut remote_boat = donor_record(donor_units, 10, BOAT_PORTAL_ID)?;
            remote_boat.place(
                [relative[0], relative[1], REMOTE_BOAT_Z],
                IDENTITY_ROTATION,
                map_half,
            );
            remote_boat.uid = 0;
            remote_boat.set_connections(vec![link_slot as u32]);
            let remote_boat_slot = units.len();
            units.push(remote_boat);
            let mut remote_air = donor_record(donor_units, 11, AIR_PORTAL_ID)?;
            remote_air.place(
                [relative[0], relative[1], REMOTE_AIR_Z],
                IDENTITY_ROTATION,
                map_half,
            );
            remote_air.uid = 0;
            remote_air.set_connections(vec![link_slot as u32]);
            let remote_air_slot = units.len();
            units.push(remote_air);
            units[link_slot].set_connections(vec![remote_boat_slot as u32, remote_air_slot as u32]);
        }
    }
    // 10. Explicit edge-marker units (0x22DD0345): no path property exists in v6; these units are
    // the marker mechanism.
    for marker in edge_markers {
        let mut record = donor_record(donor_units, 12, EDGE_MARKER_UNIT_ID)?;
        record.place(marker.position, marker.rotation, map_half);
        record.uid = 0;
        record.set_connections(Vec::new());
        units.push(record);
    }
    allocate_uids(&mut units)
}
