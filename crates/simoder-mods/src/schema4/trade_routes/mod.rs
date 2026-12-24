#![forbid(unsafe_code)]

//! Trade routing table authoring and `08068AEE` payloads.
//!
//! The retail state table `08068AEE:<catalog>:F9B19BD3` (bound by template property
//! `0x19F5C77C`) is a trade-package routing table. Its wire layout is big-endian:
//!
//! ```text
//! u32be version = 0
//! u32be n;  n × (lookupUID, outUID, tradeID, targetSite)
//! u32be m;  m × (sourceSite, inTradeID, outUID, outTradeID, sourceSite)
//! ```
//!
//! (DESIGN §1.3, verified 15/15 against `SimCityDataEP1.package`.) An empty table is 12 zero
//! bytes (version 0, n = 0, m = 0) — the previous `routes_payload()` behaviour is kept when no
//! routes are authored, so existing mods stay byte-identical.
//!
//! # Trade ids
//!
//! | id | constant | role |
//! | --- | --- | --- |
//! | `0xCCCCCCC2` | [`TRADE_SELF_ID`] | self/region connection: each listed city `->` itself |
//! | `0xAAAAAAA2` | [`TRADE_REGION_LINK_ID`] | per-city region trade link |
//! | `0xB1111112`…`0xB8888882` | [`TRADE_PAIR_IDS`] | pairwise trade rows (round-robin groups) |
//! | `0xDDDDDDD2` | [`TRADE_GREAT_WORK_ID`] | Great Works trade: slot `<->` road-connected cities |
//! | `0xEEEEEEE2` | [`TRADE_REGION_GROUP_ID`] | region-group rows over a city set |
//!
//! # Authoring (`routes.toml` `[trade]`)
//!
//! Sites are **symbolic**: city names from `[[map.cities]]` and Great Work ids from
//! `[[map.greatWorks]]`; the synthesizer resolves them to the allocated binding uids. Row uids
//! (the first `lookupUID == outUID` of each first row) are allocated by the builder sequentially
//! from the first free uid after the region's site uids (`max(city uids ∪ Great Work site uids) +
//! 1`, skipping every site uid); self rows use the city uid and Great Works rows use the
//! allocation-owned Great Work site uid (`SynthesisBinding::great_work_uids`).
//!
//! ```toml
//! [trade]
//! mode = "auto"                 # "auto" (default) | "explicit" | "none"
//! pairScope = "connected"       # "connected" (road-reachable pairs) | "all" (all city pairs)
//! regionGroup = "greatWorkConnected"  # "greatWorkConnected" | "all" | "none"
//!
//! # explicit mode
//! # selfSites = ["a1", "a2"]    # default all cities (CCCC rows)
//! # regionSites = ["a1", "a2"]  # default all cities (AAAA rows)
//! # [[trade.pairGroups]]       # B rows; tradeId must be one of B1..B8
//! # tradeId = 0xB1111112
//! # pairs = [["a1","a2"], ["b1","b2"]]
//! # [[trade.greatWorkLinks]]   # D rows; require a road network + road-connected city
//! # work = "gw1"
//! # cities = ["b1","b2"]
//! # [[trade.regionGroups]]     # E rows
//! # cities = ["b1","b2","c1","c2"]
//! ```
//!
//! **Auto derivation** (when `[trade]` is absent but roads are authored, or `mode = "auto"`):
//! self `CCCC` + per-city `AAAA` for all cities; `B` rows over the pair set
//! (`pairScope`), grouped by **round** `r = i XOR j` (0-based city indices; `r > 8` folds into
//! `B8`) — for six cities this reproduces Caspiar's grouping exactly (`B1` = adjacent pairs,
//! `B2`..`B7` = the cross pairs); `D` rows for each Great Work over its road-connected cities
//! only; `E` rows over the `regionGroup` city set (default: cities connected to at least one
//! Great Work). Pair rows are **not** connectivity-filtered when `pairScope = "all"` (Fixture A1
//! mirrors Vanilla's all-pairs table); `"connected"` keeps only road-reachable pairs (Fixture
//! A2). Great Works rows always require connectivity: an explicit `greatWorkLinks` city that is
//! not road-connected to the slot is refused.
//!
//! `pairScope = "connected"` needs a road network to derive connectivity from: with no authored
//! `[[roads]]`, `mode = "auto"` and `pairScope = "connected"` (the default) is rejected with
//! `invalid-trade-routes` rather than silently emitting only self/region-link rows;
//! `pairScope = "all"` is accepted without roads (all unordered city pairs; no `D`/`E` rows
//! because there is no connectivity). Omit `[trade]` entirely for the empty 12-byte table.
//!
//! # Row emission order (deterministic)
//!
//! First rows: self (city order) → `D` (Great Work order; connected cities in city order) → `A`
//! (city order) → `B` (pair-group order; pair order; first city row then second city row) → `E`
//! (group order; city order). Second rows are grouped by city in city order and sorted by trade
//! id ascending: `0x2` self-special, `AAAA`, `B1..B8`, `CCCC`, `DDDD`, `EEEE`. Each self city
//! carries both retail self rows `(city, 2, city, CCCC, city)` and `(city, CCCC, city, CCCC,
//! city)`.
//!
//! **Explicit mode is normalized to the same canonical order**, independent of author listing
//! order: `selfSites`/`regionSites` and every `cities` list are emitted in city order; `B`
//! groups are emitted in ascending `B1..B8` order, each pair normalized so the first city is the
//! lower-ranked city, pairs sorted by `(first rank, second rank)`; `D` links are emitted in
//! Great Work declaration order with their cities in city order (multiple entries for one slot
//! merge); `E` groups have their cities sorted in city order and the groups themselves sorted
//! lexicographically by their city-rank vectors. The same rows therefore result regardless of
//! how the author orders the explicit tables.
//!
//! # Row validation
//!
//! [`validate_trade_rows`] checks the decoded/built rows (public, reusable by the offline
//! verifier): first-row `lookupUID == outUID` and unique row uid; trade ids in the closed set;
//! every first row's `targetSite` is a city (and for `DDDD` the `outUID` is a Great Work slot
//! road-connected to that city); every second row has `sourceSite == last field`; `(sourceSite,
//! inTradeID)` resolves to a first-segment target (the special `inTradeID = 2` self row resolves
//! through its `outUID`/`outTradeID` first row instead); `(outUID, outTradeID)` resolves to the
//! destination first row; every first row is referenced by a second row. See
//! `docs/formats/region-mods.md` "Regional road network, portals, Great Works and routes
//! (`routes.toml`)".

use thiserror::Error;

mod authoring;
mod build;
mod codec;
mod rows;

pub(super) use authoring::{RawTrade, validate_trade_spec};
pub use build::build_trade_table;
pub use codec::{decode_trade_routes, encode_trade_routes};
pub use rows::validate_trade_rows;

/// Self/region connection trade id (`CCCCCCC2` in the retail table).
pub const TRADE_SELF_ID: u32 = 0xCCCC_CCC2;
/// Per-city region trade-link id (`AAAAAAA2`).
pub const TRADE_REGION_LINK_ID: u32 = 0xAAAA_AAA2;
/// Great Works trade id (`DDDDDDD2`).
pub const TRADE_GREAT_WORK_ID: u32 = 0xDDDD_DDD2;
/// Region-group trade id (`EEEEEEE2`).
pub const TRADE_REGION_GROUP_ID: u32 = 0xEEEE_EEE2;
/// Pairwise trade ids `B1..B8` (`B1111112` … `B8888882`).
pub const TRADE_PAIR_IDS: [u32; 8] = [
    0xB111_1112,
    0xB222_2222,
    0xB333_3332,
    0xB444_4442,
    0xB555_5552,
    0xB666_6662,
    0xB777_7772,
    0xB888_8882,
];
/// Special `inTradeID` of the retail self row `(city, 2, city, CCCC, city)`.
pub const TRADE_SELF_IN_ID: u32 = 2;
/// Wire-format version of the `08068AEE` table.
pub const TRADE_TABLE_VERSION: u32 = 0;
/// Empty `08068AEE` table size: version, n = 0, m = 0 (12 zero bytes).
pub const EMPTY_TRADE_TABLE_BYTES: usize = 12;
/// Upper bound on decoded table rows (guards against hostile lengths; retail maximum is 158).
const MAX_TRADE_ROWS: usize = 4096;

/// Pairwise trade id for round `1..=8` (`B1 = 0xB1111112` … `B8 = 0xB8888882`).
pub fn trade_pair_id(round: u32) -> Option<u32> {
    if (1..=8).contains(&round) {
        Some(TRADE_PAIR_IDS[(round - 1) as usize])
    } else {
        None
    }
}

/// Whether `trade_id` is one of the closed set of trade ids used by the retail `08068AEE`
/// table (self, region link, pair B1..B8, Great Works, region group).
pub fn is_known_trade_id(trade_id: u32) -> bool {
    matches!(
        trade_id,
        TRADE_SELF_ID | TRADE_REGION_LINK_ID | TRADE_GREAT_WORK_ID | TRADE_REGION_GROUP_ID
    ) || TRADE_PAIR_IDS.contains(&trade_id)
}

/// Pairwise trade round (`1..=8`) for two 0-based city indices: `i XOR j`, folded to `8` when
/// larger. For six cities this yields B1..B7 with exactly Caspiar's grouping (`B1` = adjacent
/// pairs, `B2`..`B7` = cross pairs).
pub fn trade_pair_round(first: usize, second: usize) -> u32 {
    let xor = (first ^ second) as u32;
    if xor == 0 { 1 } else { xor.min(8) }
}

/// Trade-table generation mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TradeMode {
    /// Derive from authored connectivity and Great Works (default).
    Auto,
    /// Use the explicit groups below.
    Explicit,
    /// Emit the empty 12-byte table (same as no `routes.toml` trade authoring).
    None,
}

/// Pair selection for auto-derived `B` rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairScope {
    /// Only city pairs road-connected to each other (default; Fixture A2).
    Connected,
    /// Every unordered city pair regardless of road connectivity (Vanilla Caspiar; Fixture A1).
    All,
}

/// City set for auto-derived `EEEE` rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegionGroupScope {
    /// Cities road-connected to at least one Great Work slot (default; Fixture A/B).
    GreatWorkConnected,
    /// Every city.
    All,
    /// No `EEEE` rows.
    None,
}

/// One explicit pair group (all pairs share `trade_id`, one of `TRADE_PAIR_IDS`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TradePairGroup {
    /// Pairwise trade id (`B1..B8`).
    pub trade_id: u32,
    /// Unordered city pairs `(first, second)` in emission order.
    pub pairs: Vec<(String, String)>,
}

/// One explicit Great Works trade link: slot id `<->` listed cities.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TradeGreatWorkLink {
    /// Great Work authoring id (matches `RegionMapGreatWork::id`).
    pub work: String,
    /// Cities in emission order; each must be road-connected to `work`.
    pub cities: Vec<String>,
}

/// Validated trade-table authoring (`routes.toml` `[trade]`), allocation-independent: sites are
/// symbolic names/ids resolved against the binding and Great Work slots at synthesis.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegionTradeRoutes {
    /// Derivation mode.
    pub mode: TradeMode,
    /// Auto `B` row pair scope.
    pub pair_scope: PairScope,
    /// Auto `E` row city scope.
    pub region_group: RegionGroupScope,
    /// Explicit `CCCC` self sites; empty in auto mode (all cities are implied).
    pub self_sites: Vec<String>,
    /// Explicit `AAAA` region-link sites; empty in auto mode.
    pub region_sites: Vec<String>,
    /// Explicit `B` pair groups.
    pub pair_groups: Vec<TradePairGroup>,
    /// Explicit `D` Great Works links.
    pub great_work_links: Vec<TradeGreatWorkLink>,
    /// Explicit `E` region groups.
    pub region_groups: Vec<Vec<String>>,
}

impl RegionTradeRoutes {
    /// Whether this spec emits the empty table (mode `none`).
    pub const fn is_empty(&self) -> bool {
        matches!(self.mode, TradeMode::None)
    }
}

/// Decoded or built `08068AEE` table rows (without the version word).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TradeTable {
    /// First-segment rows `(lookupUID, outUID, tradeID, targetSite)`.
    pub first: Vec<[u32; 4]>,
    /// Second-segment rows `(sourceSite, inTradeID, outUID, outTradeID, sourceSite)`.
    pub second: Vec<[u32; 5]>,
}

impl TradeTable {
    /// Encode the table in the big-endian `08068AEE` wire format (version 0, n, rows, m, rows).
    pub fn encode(&self) -> Vec<u8> {
        encode_trade_routes(self)
    }

    /// Decode a `08068AEE` payload (strict: version 0, exact length, bounded row counts).
    ///
    /// # Errors
    ///
    /// Returns [`TradeRoutesError::Format`] for a truncated/oversized payload, a non-zero version
    /// or trailing bytes.
    pub fn decode(bytes: &[u8]) -> Result<Self, TradeRoutesError> {
        decode_trade_routes(bytes)
    }
}

/// Why a trade route spec/table could not be built, encoded or validated.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TradeRoutesError {
    /// Wire-format decode/encode failure.
    #[error("malformed 08068AEE route table: {0}")]
    Format(String),
    /// Semantic trade route / row consistency failure.
    #[error("invalid trade route: {0}")]
    Invalid(String),
}
