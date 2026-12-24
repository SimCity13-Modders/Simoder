#![forbid(unsafe_code)]

//! Schema 4 pinned EcoGame state prefix: v17/v18/v20 header + 33-layer EcoMap table.
//!
//! The retail city state (`08068AED:77FA899E:031BDB87`, 34,648,108 B raw) and region state
//! (`08068AED:77FA899E:7439CB9C`, 2,187,344 B raw) are gzip-packed EcoGame v17 states. This
//! module implements the **pinned first half** of that format — the state header and the 33-layer
//! map table, including the per-map sum and the deposit inner maps — and deliberately leaves the
//! donor-derived tail (units, EcoPathSet, zones) to a later slice.
//!
//! # Shipped layout (all words big-endian `u32`, proven by OpenSCP `region_state.rs:496-580`
//! and the shipped states)
//!
//! Header (52 B for the shipped v17 states):
//! `version=17` · `game_id=0x622B9CD7` · `scripts_version=257365692` · `addons=0` (+ 8 B each) ·
//! `environment` (`0xE11F2425` city / `0x6BEC5DFF` region) · `skills=1` (+ 8 B each: skill hash
//! `4253880354`, scripts version) · `ticks=0` · `next_uid` (`1063` city / `0` region) ·
//! `extra_skill_state=0` (v17/v18 only) · `map_count=33` · `map_version=4`.
//!
//! Map table (33 entries in this exact order, identical for city and region):
//! `0xD779C976, 0xD74AF22B, 0x9FC1CE21, 0x7C4EB5D6, 0xF69DF1C6, 0x2670748D, 0xE5D66DF5,
//! 0x0F92DC56, 0x76D10FF2, 0xBC195000, 0x5B9DB0F3, 0xCC7A0AE4, 0xCC7A0AE5, 0x138EB1EF,
//! 0xAFC08B7C, 0xAFC08B7D, 0x7504CE0F, 0x7504CE14, 0x7504CE1E, 0x6F9F6AB3, 0x22FA2898,
//! 0x22FA2899, 0x1D52BE3E, 0x3392A08F, 0x28F896A4, 0x1159ECD7, 0x5F384BD7, 0xAB4A0EA0,
//! 0xF99E6CEA, 0xCE7BFF0F, 0x1D716F2E, 0xCC5539CC, 0xCC5539CD`.
//! Each map is `id u32`, `count u32`, `count × u32` values, then the sum: `u64` BE (`hi`, `lo`)
//! when `map_version == 4`, or one `u32` BE when `map_version == 3`.
//!
//! Shipped anchors:
//! - city 33 maps × `512²` words, all flat; map-table SHA-256 `b09bce…`, header SHA-256 `f0eaed…`;
//! - region 33 maps × `128²` words, all flat; map-table SHA-256 `162090…`, header SHA-256 `251e73…`;
//! - deposit ids `0xD779C976` coal, `0xD74AF22B` ore, `0x76D10FF2` oil, `0x0F92DC56` water (also in
//!   OpenSCP `retail.rs:17`); city defaults are `65534` (FULL), region defaults `0` except water
//!   `32768`.
//!
//! # Not encoded here
//!
//! After the map table the shipped states carry the unit table (city: `units=14`, `max_slots=14`,
//! version `13`, telemetry unit `0x484E6E46` + `GOLDEN_STARTERS`), the EcoPathSet v6 path set
//! (`0x017A430A` highway segments, portals/edge `0x22DD0345`), and the zone/bin tail (city
//! `44,520 B`, region `24,076 B` after the map table). Those stay donor-derived; `city.egb` and
//! `city.deposits.*` in the synthesis plan remain placeholders until the tail writer lands.
//!
//! The `stock_layer_default` table is derived from the single shipped 33-layer source
//! ([`STATE_LAYER_ORDER`] + [`CITY_STATE_LAYER_VALUES`], position-aligned — no hand-listed match,
//! so no layer can be missed: `0x6F9F6AB3` = `5695` terrain layer, `0xCC5539CC/0xCC5539CD` = 32372,
//! `0xCC7A0AE4/0xCC7A0AE5` = 32500, `0x138EB1EF/0xF99E6CEA/0x28F896A4` = 65534). Deposit layers
//! default to FULL (`65534`) when a city does not override them, and `city_state_maps` overrides
//! them with authored mask words; the region state uses its own [`REGION_STATE_LAYER_VALUES`].
//! Synthesized city states also replace the stock forest (`0`) / soil (`65534`) defaults with
//! south-first layers derived from the authored region `eco.png` crop when it is present
//! ([`CityEcoLayers`], [`city_state_maps_with_terrain_and_eco`]); without `eco.png` the stock
//! values stay. EP1 Confluence-matched bootstrap states keep their retail forest/soil maps.

use crate::schema4::MAX_RASTER_WORD;

/// Shipped EcoGame state header version.
pub const STATE_VERSION: u32 = 17;
/// Largest word accepted in an **authored** EGB state map layer (`65535`).
///
/// Retail city states use `65535` as a sentinel in the water layer (`0x0F92DC56`). Synthesized
/// state encoding remains limited to [`MAX_RASTER_WORD`] (`65534`).
pub const MAX_AUTHORED_STATE_MAP_WORD: u32 = 65_535;
/// Shipped state game id (`0x622B9CD7`).
pub const STATE_GAME_ID: u32 = 0x622B_9CD7;
/// Shipped state scripts version (`257365692`).
pub const STATE_SCRIPTS_VERSION: u32 = 257_365_692;
/// Shipped state skill hash word (`4253880354`).
pub const STATE_SKILL_HASH: u32 = 4_253_880_354;
/// Shipped map table version (v4: `u64` BE sum).
pub const STATE_MAP_VERSION: u32 = 4;
/// Number of EcoMap layers in the shipped states.
pub const STATE_LAYER_COUNT: usize = 33;
/// Shipped city map side (`512` px; 8 km city eco side).
pub const CITY_STATE_MAP_SIDE: u32 = 512;
/// Shipped region map side (`128` px).
pub const REGION_STATE_MAP_SIDE: u32 = 128;
/// Shipped city environment (city environment group).
pub const CITY_STATE_ENVIRONMENT: u32 = 0xE11F_2425;
/// Shipped region environment (region group).
pub const REGION_STATE_ENVIRONMENT: u32 = 0x6BEC_5DFF;
/// Shipped city next-UID counter (`1063`).
pub const CITY_STATE_NEXT_UID: u32 = 1063;
/// Shipped city extent (`8192 m`, 8 km): the byte-parity anchor for donor-shaped city synthesis.
///
/// The donor city unit table (telemetry, controller/starters, edge markers `0x22DD0345`) and the
/// 19,844-byte city zone stock tail are 8 km evidence (`half = 4096`; OpenSCP
/// `region_state/authoring.rs` has no non-8 km caller). Synthesized city states are side-generic
/// for [`SYNTHESIZED_CITY_STATE_SIDES_METERS`]: `state_tail::donor_city_units_for_side` scales the
/// donor X/Y positions by `side / 8192` (elevation Z and normalized map UV stay fixed), the
/// highway fallback uses `x = side/4`, `y = ±side/2`, and the EcoMap/zone side is `side / 16`.
/// At 8 km the scaled fallback is the exact donor tail (`scale = 1`).
pub const SYNTHESIZED_CITY_STATE_SIDE_METERS: u32 = 8192;
/// Extents (metres) whose city states can be synthesized: 2/4/8/32 km.
///
/// These are the Schema 4 supported square extent classes
/// ([`crate::schema4::SUPPORTED_EXTENT_CLASSES_METERS`]); each extent maps to the EcoMap/zone side
/// `side / 16` (`128`/`256`/`512`/`2048`).
pub const SYNTHESIZED_CITY_STATE_SIDES_METERS: [u32; 4] = [2048, 4096, 8192, 32_768];
/// Shipped region next-UID counter (`0`).
pub const REGION_STATE_NEXT_UID: u32 = 0;
/// Shipped city header SHA-256 (52 bytes).
pub const CITY_STATE_HEADER_SHA256: &str =
    "f0eaeddc8173dbffe578cb070529823fc3253cf1a3e04257d11c617b6b5215e1";
/// Shipped region header SHA-256 (52 bytes).
pub const REGION_STATE_HEADER_SHA256: &str =
    "251e73ae7128c7bcb02e42e3e8c078e6660dc81426216013e4aa1979fd6af25c";
/// Shipped city map-table SHA-256 (34,603,536 bytes).
pub const CITY_STATE_MAP_TABLE_SHA256: &str =
    "b09bcefd554273064ff47b573f9851a120e67ce25b6ec333c0b52188f6d2596e";
/// Shipped region map-table SHA-256 (2,163,216 bytes).
pub const REGION_STATE_MAP_TABLE_SHA256: &str =
    "162090152bd708676bb881b337aa6064e3a2551c7281a869687cf415a5dd1a07";

/// Deposit layer ids derived from the canonical dictionary deposit symbols
/// (`deposit.coal`, `deposit.ore`, `deposit.oil`, `deposit.water`).
pub const DEPOSIT_LAYER_IDS: [u32; 4] = [
    simoder_formats::symbol_dictionary::DEPOSIT_COAL_INSTANCE,
    simoder_formats::symbol_dictionary::DEPOSIT_ORE_INSTANCE,
    simoder_formats::symbol_dictionary::DEPOSIT_OIL_INSTANCE,
    simoder_formats::symbol_dictionary::DEPOSIT_WATER_INSTANCE,
];
/// Deposit order used by [`DepositLayerMasks`]: coal, ore, oil, water.
pub const DEPOSIT_ORDER: [u32; 4] = DEPOSIT_LAYER_IDS;

/// Shipped 33-layer order (identical for city and region; package + OpenSCP layer list).
///
/// The four deposit layers project the canonical dictionary deposit symbols; the remaining layer
/// ids are unmapped EcoMap slot hashes, so they stay raw format identities rather than guesses.
pub const STATE_LAYER_ORDER: [u32; 33] = [
    simoder_formats::symbol_dictionary::DEPOSIT_COAL_INSTANCE,
    simoder_formats::symbol_dictionary::DEPOSIT_ORE_INSTANCE,
    0x9FC1_CE21,
    0x7C4E_B5D6,
    0xF69D_F1C6,
    0x2670_748D,
    0xE5D6_6DF5,
    simoder_formats::symbol_dictionary::DEPOSIT_WATER_INSTANCE,
    simoder_formats::symbol_dictionary::DEPOSIT_OIL_INSTANCE,
    0xBC19_5000,
    0x5B9D_B0F3,
    0xCC7A_0AE4,
    0xCC7A_0AE5,
    0x138E_B1EF,
    0xAFC0_8B7C,
    0xAFC0_8B7D,
    0x7504_CE0F,
    0x7504_CE14,
    0x7504_CE1E,
    0x6F9F_6AB3,
    0x22FA_2898,
    0x22FA_2899,
    0x1D52_BE3E,
    0x3392_A08F,
    0x28F8_96A4,
    0x1159_ECD7,
    0x5F38_4BD7,
    0xAB4A_0EA0,
    0xF99E_6CEA,
    0xCE7B_FF0F,
    0x1D71_6F2E,
    0xCC55_39CC,
    0xCC55_39CD,
];

/// Terrain EcoMap layer (`0x6F9F6AB3`, position 19): the height field the renderer samples for
/// city terrain (shipped flat default `5695`). The city F0 field derived from the region
/// `terrain.png` at the city's map position feeds this layer so the loaded city is not flat while
/// only F0 carries the real heights.
pub const TERRAIN_STATE_LAYER_ID: u32 = 0x6F9F_6AB3;
/// Water-depth EcoMap layer (`0xAB4A0EA0`, position 27): retail `max(0, 4880 - terrain)` per cell.
pub const WATER_DEPTH_STATE_LAYER_ID: u32 = 0xAB4A_0EA0;
/// Static initial water EcoMap layer (`0xF99E6CEA`, position 28): mirrors the initial
/// `0x0F92DC56` water map before play modifies it.
pub const STATIC_WATER_STATE_LAYER_ID: u32 = 0xF99E_6CEA;
/// Static initial oil EcoMap layer (`0x138EB1EF`, position 13): mirrors the initial `0x76D10FF2`
/// oil map before play modifies it.
pub const STATIC_OIL_STATE_LAYER_ID: u32 = 0x138E_B1EF;
/// Forest EcoMap layer (`0x1D52BE3E`, position 22): forest/tree density. A synthesized city state
/// derives it from the authored region `eco.png` green lane when present
/// ([`city_state_maps_with_terrain_and_eco`]) and otherwise keeps the stock city default (`0`).
/// EP1 Confluence-matched bootstrap states keep their retail forest map (`rewrite_ep1_city_state`
/// does not override it); this constant is the format id asserted by the bootstrap preservation
/// tests.
pub const FOREST_STATE_LAYER_ID: u32 = 0x1D52_BE3E;
/// Soil EcoMap layer (`0x28F896A4`, position 24): static soil quality. A synthesized city state
/// derives it from the authored region `eco.png` red lane when present
/// ([`city_state_maps_with_terrain_and_eco`]) and otherwise keeps the stock city default
/// (`65534`). EP1 Confluence-matched bootstrap states keep their retail soil map
/// (`rewrite_ep1_city_state` does not override it); this constant is the format id asserted by
/// the bootstrap preservation tests.
pub const SOIL_STATE_LAYER_ID: u32 = 0x28F8_96A4;
/// Wind EcoMap layer (`0x5B9DB0F3`, position 10): static wind resource not derivable from authored
/// rasters; the Confluence bootstrap city state supplies it at runtime. The EP1 rewrite preserves
/// every non-overridden layer generically; this constant is the format id asserted by the
/// bootstrap preservation tests.
pub const WIND_STATE_LAYER_ID: u32 = 0x5B9D_B0F3;

/// Shipped flat values for the 33 city layers (`512²`), in [`STATE_LAYER_ORDER`] (evidence anchor).
pub const CITY_STATE_LAYER_VALUES: [i32; 33] = [
    65534, 65534, 0, 0, 0, 0, 0, 65534, 65534, 0, 0, 32500, 32500, 65534, 0, 0, 0, 0, 0, 5695, 0,
    0, 0, 0, 65534, 0, 0, 0, 65534, 0, 0, 32372, 32372,
];

/// Shipped flat values for the 33 region layers (`128²`), in [`STATE_LAYER_ORDER`] (evidence anchor).
pub const REGION_STATE_LAYER_VALUES: [i32; 33] = [
    0, 0, 0, 0, 0, 1, 0, 32768, 0, 0, 8, 32500, 32500, 15535, 0, 0, 0, 0, 0, 32768, 0, 0, 0, 0, 0,
    0, 0, 0, 32768, 0, 0, 32500, 32500,
];

/// Why an EcoGame state prefix could not be encoded or decoded.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StateError {
    /// The EcoGame version is not one of `17`, `18`, `20`.
    #[error("unsupported EcoGame state version {0}")]
    UnsupportedVersion(u32),
    /// The map table version is not `3` or `4`.
    #[error("unsupported EcoMap version {0}")]
    UnsupportedMapVersion(u32),
    /// The header's map count disagrees with the supplied map list.
    #[error("state map count {actual} does not match header/list count {expected}")]
    MapCountMismatch {
        /// Count expected by the header/list.
        expected: usize,
        /// Count actually supplied.
        actual: usize,
    },
    /// A map has a non-square word count or an unsupported side.
    #[error("state map 0x{id:08X} has {words} words, which is not a square side in 1..=2048")]
    NonSquareMap {
        /// Map id.
        id: u32,
        /// Word count.
        words: usize,
    },
    /// A map value is outside the supported state map range (`0..=65534` synthesized, `0..=65535` authored).
    #[error(
        "state map 0x{id:08X} value[{index}] = {value} is outside the supported state map range"
    )]
    ValueOutOfRange {
        /// Map id.
        id: u32,
        /// Word index.
        index: usize,
        /// Offending value.
        value: i32,
    },
    /// The stored map sum disagrees with the values.
    #[error("state map 0x{id:08X} sum mismatch: stored {stored}, computed {computed}")]
    SumMismatch {
        /// Map id.
        id: u32,
        /// Stored sum.
        stored: i64,
        /// Computed sum.
        computed: i64,
    },
    /// The byte buffer ended before the declared structure.
    #[error("truncated EcoGame state at byte {offset}")]
    Truncated {
        /// First byte past the buffer.
        offset: usize,
    },
    /// A header count is beyond its bound.
    #[error("state header count {field} = {value} exceeds the bound {bound}")]
    CountOutOfBounds {
        /// Field name.
        field: &'static str,
        /// Observed count.
        value: usize,
        /// Bound.
        bound: usize,
    },
    /// A supplied state-layer word list (deposit mask, terrain field or eco-derived forest/soil
    /// map) does not match the state map side.
    #[error("state layer 0x{id:08X} has {words} words; the state map side {side} needs {expected}")]
    MaskLength {
        /// State layer id.
        id: u32,
        /// Map side.
        side: u32,
        /// Expected word count (`side²`).
        expected: usize,
        /// Supplied word count.
        words: usize,
    },
    /// The supplied maps are not the shipped 33-layer layout at the expected side.
    #[error("expected the shipped {expected_side}² 33-layer layout, got {layers} layers")]
    UnexpectedLayerLayout {
        /// Expected map side in words.
        expected_side: u32,
        /// Supplied layer count.
        layers: usize,
    },
    /// The highway side is outside the authored set or not a multiple of 256 m.
    #[error("unsupported highway side {0} m (expected 2048..=32768 m in 256 m steps)")]
    HighwaySide(u32),
    /// A gzip state record could not be decoded.
    #[error("gzip state decode failed: {0}")]
    Gzip(String),
    /// The city extent is outside the synthesized set (`2048`/`4096`/`8192`/`32768` m).
    #[error("synthesized city EGB state supports 2048, 4096, 8192 and 32768 m extents; got {0} m")]
    UnsupportedCityStateSide(u32),
    /// A synthesized unit table passed to the state-tail assembler is invalid.
    #[error("invalid synthesized unit table: {0}")]
    InvalidUnitTable(String),
    /// A synthesized EcoPathSet passed to the state-tail assembler is not a valid v6 container.
    #[error("invalid synthesized path set: {0}")]
    InvalidPathSet(String),
    /// The city zones stock Global Resource Bin Table is missing one of the three deposit bins.
    #[error("city zones stock Global Resource Bin Table is missing deposit bin 0x{id:08X}")]
    MissingDepositBin {
        /// Missing bin id (`HasCoal`, `HasOre` or `HasOil`).
        id: u32,
    },
    /// A city zones stock deposit bin value is outside the authored `0..=3` tier range.
    #[error(
        "city zones stock deposit bin 0x{id:08X} value {value} is outside the 0..=3 tier range"
    )]
    DepositBinValueOutOfRange {
        /// Deposit bin id.
        id: u32,
        /// Observed signed bin value.
        value: i32,
    },
    /// The recognized EGB state tail does not have the expected structural layout.
    #[error("malformed EGB state tail at byte {offset}: {detail}")]
    MalformedStateTail {
        /// Byte offset of the malformed structure in the raw state.
        offset: usize,
        /// What the structural walker expected.
        detail: String,
    },
    /// SimCity game data required to build the shipped-shape state tail is unavailable.
    #[error("state tail game data is unavailable: {0}")]
    GameDataUnavailable(String),
    /// Reading or decoding the installed EGB state that supplies the state tail blocks failed.
    #[error("state tail extraction from game data failed: {0}")]
    GameData(String),
}

/// EcoGame state header (v17/v18/v20). `map_count` is implicit in the supplied map list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateHeader {
    /// EcoGame version (`17`, `18` or `20`).
    pub version: u32,
    /// Game id word (`0x622B9CD7` shipped).
    pub game_id: u32,
    /// Scripts version (`257365692` shipped).
    pub scripts_version: u32,
    /// Addon pairs `(id, version)`.
    pub addons: Vec<(u32, u32)>,
    /// Region/city environment (`0xE11F2425` city / `0x6BEC5DFF` region shipped).
    pub environment: u32,
    /// Skill pairs `(hash, scripts version)`.
    pub skills: Vec<(u32, u32)>,
    /// Tick counter.
    pub ticks: u32,
    /// Next unit UID counter.
    pub next_uid: u32,
    /// Extra empty skill-state word for v17/v18 (`Some(0)` in shipped states).
    pub extra_skill_state: Option<u32>,
    /// EcoMap version (`3` or `4`; `4` shipped).
    pub map_version: u32,
}

impl StateHeader {
    /// The shipped v17 shape for one environment/next-UID pair.
    pub fn shipped(environment: u32, next_uid: u32) -> Self {
        Self {
            version: STATE_VERSION,
            game_id: STATE_GAME_ID,
            scripts_version: STATE_SCRIPTS_VERSION,
            addons: Vec::new(),
            environment,
            skills: vec![(STATE_SKILL_HASH, STATE_SCRIPTS_VERSION)],
            ticks: 0,
            next_uid,
            extra_skill_state: Some(0),
            map_version: STATE_MAP_VERSION,
        }
    }

    /// Shipped city state header (`environment = 0xE11F2425`, `next_uid = 1063`).
    pub fn shipped_city() -> Self {
        Self::shipped(CITY_STATE_ENVIRONMENT, CITY_STATE_NEXT_UID)
    }

    /// Shipped region state header (`environment = 0x6BEC5DFF`, `next_uid = 0`).
    pub fn shipped_region() -> Self {
        Self::shipped(REGION_STATE_ENVIRONMENT, REGION_STATE_NEXT_UID)
    }

    /// Region state header with an allocated `next_uid` (for synthesized region unit tables).
    pub fn shipped_region_with_uid(next_uid: u32) -> Self {
        Self::shipped(REGION_STATE_ENVIRONMENT, next_uid)
    }

    /// Region state header for a Schema 4 region environment and `next_uid`.
    ///
    /// `environment` is the region's own environment group
    /// ([`super::retail::RetailTemplate::region_group`]), which the region's F0/ED tiles, region
    /// props and region descriptor also use. The shipped donor region uses
    /// [`REGION_STATE_ENVIRONMENT`].
    pub fn region_with_environment(environment: u32, next_uid: u32) -> Self {
        Self::shipped(environment, next_uid)
    }
}

/// One EcoMap layer: id, square side and row-major `i32` values (`0..=65534` synthesized,
/// `0..=65535` in native retail EGB states).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateMap {
    /// Native map id (`0xD779C976` coal, …).
    pub id: u32,
    /// Map side in words (`side²` values; city `512`, region `128`).
    pub side: u32,
    /// Row-major values.
    pub values: Vec<i32>,
}

impl StateMap {
    /// Word count (`side²`).
    pub fn count(&self) -> usize {
        self.values.len()
    }

    /// Sum of values (`i64`).
    pub fn sum(&self) -> i64 {
        self.values.iter().map(|&value| i64::from(value)).sum()
    }
}

/// Authored deposit masks in deposit order (`coal`, `ore`, `oil`, `water`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DepositLayerMasks<'a> {
    /// Coal mask (`0xD779C976`).
    pub coal: Option<&'a [u16]>,
    /// Ore mask (`0xD74AF22B`).
    pub ore: Option<&'a [u16]>,
    /// Oil mask (`0x76D10FF2`).
    pub oil: Option<&'a [u16]>,
    /// Water mask (`0x0F92DC56`).
    pub water: Option<&'a [u16]>,
}

impl<'a> DepositLayerMasks<'a> {
    /// No masks supplied.
    pub const fn empty() -> Self {
        Self {
            coal: None,
            ore: None,
            oil: None,
            water: None,
        }
    }

    fn mask_for(&self, id: u32) -> Option<&'a [u16]> {
        match id {
            simoder_formats::symbol_dictionary::DEPOSIT_COAL_INSTANCE => self.coal,
            simoder_formats::symbol_dictionary::DEPOSIT_ORE_INSTANCE => self.ore,
            simoder_formats::symbol_dictionary::DEPOSIT_OIL_INSTANCE => self.oil,
            simoder_formats::symbol_dictionary::DEPOSIT_WATER_INSTANCE => self.water,
            _ => None,
        }
    }
}

/// Stock city default value for a non-overridden layer, derived from the shipped 33-layer table
/// (`STATE_LAYER_ORDER` position → `CITY_STATE_LAYER_VALUES`; `0x6F9F6AB3` → `5695` terrain layer,
/// `0xCC5539CC/CD` = 32372, `0xCC7A0AE4/E5` = 32500, `0x138EB1EF`/`0xF99E6CEA`/`0x28F896A4` = 65534).
/// Unknown ids fall back to `0`. No hand-listed match: every shipped layer is covered by
/// construction (the old hand-list missed `0x6F9F6AB3`, zeroing the terrain EcoMap layer).
pub fn stock_layer_default(id: u32) -> i32 {
    STATE_LAYER_ORDER
        .iter()
        .position(|layer| *layer == id)
        .map(|index| CITY_STATE_LAYER_VALUES[index])
        .unwrap_or(0)
}

/// Authored region-EcoData-derived city state EcoMap layers for one synthesized city.
///
/// Values are native **south-first** (`side²` words, row 0 = south edge) at the city's EcoMap side
/// (`extent / 16`) and already in the `0..=65534` state scale: [`Self::forest`] is the south-first
/// map for [`FOREST_STATE_LAYER_ID`] (`0x1D52BE3E`) and [`Self::soil`] the map for
/// [`SOIL_STATE_LAYER_ID`] (`0x28F896A4`). Build it with
/// [`super::eco_state::city_eco_layers`] from the authored region `eco.png`; `None` keeps the
/// stock city defaults (`forest = 0`, `soil = 65534`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CityEcoLayers {
    /// Native south-first forest values (`side²` words, `0..=65534`).
    pub forest: Vec<u16>,
    /// Native south-first soil values (`side²` words, `0..=65534`).
    pub soil: Vec<u16>,
}

/// Validate and convert one supplied `side²` layer of `0..=65534` words to state map values.
fn state_layer_values(
    id: u32,
    side: u32,
    expected: usize,
    words: &[u16],
) -> Result<Vec<i32>, StateError> {
    if words.len() != expected {
        return Err(StateError::MaskLength {
            id,
            side,
            expected,
            words: words.len(),
        });
    }
    if let Some((index, &word)) = words
        .iter()
        .enumerate()
        .find(|(_, word)| **word > MAX_RASTER_WORD)
    {
        return Err(StateError::ValueOutOfRange {
            id,
            index,
            value: i32::from(word),
        });
    }
    Ok(words.iter().map(|&word| i32::from(word)).collect())
}

/// Build the 33 city state maps for `side`: stock defaults, deposit layers default FULL (`65534`)
/// and are replaced by the supplied authored masks when present.
///
/// # Errors
///
/// Returns [`StateError::MaskLength`] when a supplied mask does not fill `side²` words.
pub fn city_state_maps(
    side: u32,
    masks: &DepositLayerMasks<'_>,
) -> Result<Vec<StateMap>, StateError> {
    city_state_maps_with_terrain(side, masks, None)
}

/// Build the 33 city state maps for `side`, optionally replacing the terrain EcoMap layer
/// ([`TERRAIN_STATE_LAYER_ID`]) with the derived city F0 field at `side` resolution.
///
/// `terrain` is the height raster already downsampled to `side²` words in the engine's F0
/// **south-first** row order (row 0 = south edge, the order of `terrain.png` and city F0); `None` keeps the
/// shipped flat terrain default (`5695`). The layer exists so the engine renders the city's real
/// relief from the state heightfield instead of the flat stock value.
///
/// City-state EcoMap layers are native **south-first** (row 0 = south edge), the same row order as
/// the F0 height payload and the authored `terrain.png`: a row-reversed terrain EcoMap renders the
/// city mirrored against the region F0/ED fields (the river no longer meets the region's river at
/// the plot boundary while the live physics/F0 sampler stays south-first). The terrain EcoMap
/// layer and the water-depth layer ([`WATER_DEPTH_STATE_LAYER_ID`], derived as
/// `max(0, 4880 - terrain)` per cell) therefore keep the input order. Authored deposit masks and
/// the static water/oil base layers are also copied unchanged. Forest and soil keep their stock
/// defaults (`0`/`65534`); use
/// [`city_state_maps_with_terrain_and_eco`] to replace them with eco-derived layers.
///
/// # Errors
///
/// Returns [`StateError::MaskLength`] when a supplied deposit mask or terrain field does not fill
/// `side²` words, and [`StateError::ValueOutOfRange`] when a terrain word exceeds
/// [`MAX_RASTER_WORD`].
pub fn city_state_maps_with_terrain(
    side: u32,
    masks: &DepositLayerMasks<'_>,
    terrain: Option<&[u16]>,
) -> Result<Vec<StateMap>, StateError> {
    city_state_maps_with_terrain_and_eco(side, masks, terrain, None)
}

/// Build the 33 city state maps for `side`, optionally replacing the terrain, water-depth and
/// forest/soil EcoMap layers with authored or derived values.
///
/// `terrain` is handled exactly as in [`city_state_maps_with_terrain`] (south-first input written
/// unchanged into the south-first terrain and water-depth layers). `eco` supplies native
/// **south-first** forest ([`FOREST_STATE_LAYER_ID`]) and soil ([`SOIL_STATE_LAYER_ID`]) maps at `side` resolution
/// — normally [`super::eco_state::city_eco_layers`] over the city's box in the authored region
/// `eco.png`; `None` keeps the stock city defaults (`forest = 0`, `soil = 65534`). Water, deposit,
/// static base and every other stock layer are unchanged.
///
/// # Errors
///
/// Returns [`StateError::MaskLength`] when a supplied deposit mask, terrain field or eco layer
/// does not fill `side²` words, and [`StateError::ValueOutOfRange`] when a supplied terrain or eco
/// word exceeds [`MAX_RASTER_WORD`].
pub fn city_state_maps_with_terrain_and_eco(
    side: u32,
    masks: &DepositLayerMasks<'_>,
    terrain: Option<&[u16]>,
    eco: Option<&CityEcoLayers>,
) -> Result<Vec<StateMap>, StateError> {
    let expected = (side as usize)
        .checked_mul(side as usize)
        .ok_or(StateError::NonSquareMap {
            id: 0,
            words: usize::MAX,
        })?;
    // Native city EcoMap follows the F0 south-first row order: live city renders matched the
    // region only once the terrain/water-depth rows kept the input order (a reversed layer
    // mirrored the river against the region while the physics/F0 sampler stayed south-first).
    let south_first_terrain: Option<Vec<i32>> = match terrain {
        Some(words) => {
            if words.len() != expected {
                return Err(StateError::MaskLength {
                    id: TERRAIN_STATE_LAYER_ID,
                    side,
                    expected,
                    words: words.len(),
                });
            }
            if let Some((index, &word)) = words
                .iter()
                .enumerate()
                .find(|(_, word)| **word > MAX_RASTER_WORD)
            {
                return Err(StateError::ValueOutOfRange {
                    id: TERRAIN_STATE_LAYER_ID,
                    index,
                    value: i32::from(word),
                });
            }
            Some(words.iter().map(|&word| i32::from(word)).collect())
        }
        None => None,
    };
    let mut maps = Vec::with_capacity(STATE_LAYER_ORDER.len());
    for &id in &STATE_LAYER_ORDER {
        let values: Vec<i32> = if id == TERRAIN_STATE_LAYER_ID
            && let Some(south_first) = &south_first_terrain
        {
            south_first.clone()
        } else if id == WATER_DEPTH_STATE_LAYER_ID
            && let Some(south_first) = &south_first_terrain
        {
            // Water-depth layer: retail `max(0, 4880 - terrain)` per cell (empirical constant across
            // the five Confluence bootstrap cities).
            south_first
                .iter()
                .map(|&word| (4880 - word).max(0))
                .collect()
        } else if id == FOREST_STATE_LAYER_ID
            && let Some(eco) = eco
        {
            state_layer_values(id, side, expected, &eco.forest)?
        } else if id == SOIL_STATE_LAYER_ID
            && let Some(eco) = eco
        {
            state_layer_values(id, side, expected, &eco.soil)?
        } else if id == STATIC_WATER_STATE_LAYER_ID
            && let Some(mask) = masks.water
        {
            // Static initial water mirrors the mutable water deposit layer (`0x0F92DC56`) before
            // play modifies it.
            if mask.len() != expected {
                return Err(StateError::MaskLength {
                    id,
                    side,
                    expected,
                    words: mask.len(),
                });
            }
            mask.iter().map(|&word| i32::from(word)).collect()
        } else if id == STATIC_OIL_STATE_LAYER_ID
            && let Some(mask) = masks.oil
        {
            // Static initial oil mirrors the mutable oil deposit layer (`0x76D10FF2`).
            if mask.len() != expected {
                return Err(StateError::MaskLength {
                    id,
                    side,
                    expected,
                    words: mask.len(),
                });
            }
            mask.iter().map(|&word| i32::from(word)).collect()
        } else if let Some(mask) = masks.mask_for(id) {
            if mask.len() != expected {
                return Err(StateError::MaskLength {
                    id,
                    side,
                    expected,
                    words: mask.len(),
                });
            }
            mask.iter().map(|&word| i32::from(word)).collect()
        } else {
            let value = if DEPOSIT_ORDER.contains(&id) {
                i32::from(MAX_RASTER_WORD)
            } else {
                stock_layer_default(id)
            };
            vec![value; expected]
        };
        maps.push(StateMap { id, side, values });
    }
    Ok(maps)
}

/// Encode the state header words (without the map count, which follows in the map table).
fn encode_header_words(header: &StateHeader) -> Vec<u32> {
    let extra_words = if header.extra_skill_state.is_some() {
        1
    } else {
        0
    };
    let mut words =
        Vec::with_capacity(10 + header.addons.len() * 2 + header.skills.len() * 2 + extra_words);
    words.push(header.version);
    words.push(header.game_id);
    words.push(header.scripts_version);
    words.push(header.addons.len() as u32);
    for (id, version) in &header.addons {
        words.push(*id);
        words.push(*version);
    }
    words.push(header.environment);
    words.push(header.skills.len() as u32);
    for (hash, version) in &header.skills {
        words.push(*hash);
        words.push(*version);
    }
    words.push(header.ticks);
    words.push(header.next_uid);
    if let Some(extra) = header.extra_skill_state {
        words.push(extra);
    }
    words
}

/// Encode one map's words (id, count, values and sum) without the leading header.
fn encode_map_words(
    map: &StateMap,
    map_version: u32,
    max_word: i32,
) -> Result<Vec<u32>, StateError> {
    let count = map.values.len();
    let side = (count as f64).sqrt() as u32;
    if side == 0 || side > 2048 || (side as usize) * (side as usize) != count {
        return Err(StateError::NonSquareMap {
            id: map.id,
            words: count,
        });
    }
    if let Some((index, value)) = map
        .values
        .iter()
        .enumerate()
        .find(|(_, value)| **value < 0 || **value > max_word)
    {
        return Err(StateError::ValueOutOfRange {
            id: map.id,
            index,
            value: *value,
        });
    }
    let mut words = Vec::with_capacity(3 + count + 2);
    words.push(map.id);
    words.push(count as u32);
    words.extend(map.values.iter().map(|&value| value as u32));
    let sum = map.sum() as u64;
    match map_version {
        4 => {
            words.push((sum >> 32) as u32);
            words.push(sum as u32);
        }
        3 => {
            let low = u32::try_from(sum).map_err(|_| StateError::SumMismatch {
                id: map.id,
                stored: 0,
                computed: map.sum(),
            })?;
            words.push(low);
        }
        other => return Err(StateError::UnsupportedMapVersion(other)),
    }
    Ok(words)
}

/// Encode the 33-layer map table bytes (no header).
///
/// # Errors
///
/// Returns [`StateError`] for an unsupported map version, a non-square map, a value outside
/// `0..=65534`, or a v3 sum that overflows `u32`.
pub fn encode_map_table(maps: &[StateMap], map_version: u32) -> Result<Vec<u8>, StateError> {
    encode_map_table_with_limit(maps, map_version, i32::from(MAX_RASTER_WORD))
}

/// Encode the 33-layer map table bytes with an explicit inclusive word ceiling.
fn encode_map_table_with_limit(
    maps: &[StateMap],
    map_version: u32,
    max_word: i32,
) -> Result<Vec<u8>, StateError> {
    if !matches!(map_version, 3 | 4) {
        return Err(StateError::UnsupportedMapVersion(map_version));
    }
    let mut words = Vec::with_capacity(maps.len() * 16);
    for map in maps {
        words.extend(encode_map_words(map, map_version, max_word)?);
    }
    Ok(words.into_iter().flat_map(u32::to_be_bytes).collect())
}

/// Encode the v17 header + map table bytes (the pinned prefix of an EcoGame state).
///
/// # Errors
///
/// Returns [`StateError`] for an unsupported version/map version, non-square map, out-of-range
/// value, or v3 sum overflow.
pub fn encode_state_prefix(header: &StateHeader, maps: &[StateMap]) -> Result<Vec<u8>, StateError> {
    encode_state_prefix_with_limit(header, maps, i32::from(MAX_RASTER_WORD))
}

/// Encode the header + map table with an explicit inclusive word ceiling.
fn encode_state_prefix_with_limit(
    header: &StateHeader,
    maps: &[StateMap],
    max_word: i32,
) -> Result<Vec<u8>, StateError> {
    if !matches!(header.version, 17 | 18 | 20) {
        return Err(StateError::UnsupportedVersion(header.version));
    }
    if !matches!(header.map_version, 3 | 4) {
        return Err(StateError::UnsupportedMapVersion(header.map_version));
    }
    let mut words = encode_header_words(header);
    words.push(maps.len() as u32);
    words.push(header.map_version);
    let mut bytes: Vec<u8> = words.into_iter().flat_map(u32::to_be_bytes).collect();
    bytes.extend_from_slice(&encode_map_table_with_limit(
        maps,
        header.map_version,
        max_word,
    )?);
    Ok(bytes)
}

/// Decode the EcoGame header + map table, returning the header, maps and the byte offset where the
/// post-map tail (units, EcoPathSet, zones) begins.
///
/// Synthesized states are limited to `0..=65534` words; use [`decode_authored_state_prefix`] for
/// native retail EGB maps, which may carry the `65535` sentinel.
///
/// # Errors
///
/// Returns [`StateError`] for truncation, unsupported versions, out-of-bound counts, non-square
/// maps, a value outside `0..=65534`, or a stored sum mismatch.
pub fn decode_state_prefix(
    bytes: &[u8],
) -> Result<(StateHeader, Vec<StateMap>, usize), StateError> {
    decode_state_prefix_with_limit(bytes, u32::from(MAX_RASTER_WORD))
}

/// Decode a native retail EcoGame header + map table, accepting `65535` words.
///
/// Retail city water layers carry `65535`; this entry point preserves those words when parsing
/// native EP1 template and bootstrap states. Synthesized states keep the strict
/// [`decode_state_prefix`] bound.
///
/// # Errors
///
/// Same as [`decode_state_prefix`], with the word ceiling [`MAX_AUTHORED_STATE_MAP_WORD`].
pub fn decode_authored_state_prefix(
    bytes: &[u8],
) -> Result<(StateHeader, Vec<StateMap>, usize), StateError> {
    decode_state_prefix_with_limit(bytes, MAX_AUTHORED_STATE_MAP_WORD)
}

/// Decode an EcoGame header + map table with an explicit inclusive word ceiling.
fn decode_state_prefix_with_limit(
    bytes: &[u8],
    max_word: u32,
) -> Result<(StateHeader, Vec<StateMap>, usize), StateError> {
    let mut reader = StateReader { bytes, position: 0 };
    let version = reader.word()?;
    if !matches!(version, 17 | 18 | 20) {
        return Err(StateError::UnsupportedVersion(version));
    }
    let game_id = reader.word()?;
    let scripts_version = reader.word()?;
    let addon_count = reader.word()? as usize;
    if addon_count > 256 {
        return Err(StateError::CountOutOfBounds {
            field: "addons",
            value: addon_count,
            bound: 256,
        });
    }
    let addon_bytes = reader.take(addon_count * 8)?;
    let addons: Vec<(u32, u32)> = addon_bytes
        .as_chunks::<8>()
        .0
        .iter()
        .map(|chunk| {
            (
                u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]),
                u32::from_be_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]),
            )
        })
        .collect();
    let environment = reader.word()?;
    let skill_count = reader.word()? as usize;
    if skill_count > 16_384 {
        return Err(StateError::CountOutOfBounds {
            field: "skills",
            value: skill_count,
            bound: 16_384,
        });
    }
    let skill_bytes = reader.take(skill_count * 8)?;
    let skills: Vec<(u32, u32)> = skill_bytes
        .as_chunks::<8>()
        .0
        .iter()
        .map(|chunk| {
            (
                u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]),
                u32::from_be_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]),
            )
        })
        .collect();
    let ticks = reader.word()?;
    let next_uid = reader.word()?;
    let extra_skill_state = if version <= 18 {
        Some(reader.word()?)
    } else {
        None
    };
    let map_count = reader.word()? as usize;
    if map_count > 1024 {
        return Err(StateError::CountOutOfBounds {
            field: "maps",
            value: map_count,
            bound: 1024,
        });
    }
    let map_version = reader.word()?;
    if !matches!(map_version, 3 | 4) {
        return Err(StateError::UnsupportedMapVersion(map_version));
    }
    let mut maps = Vec::with_capacity(map_count);
    for _ in 0..map_count {
        let id = reader.word()?;
        let count = reader.word()? as usize;
        let side = (count as f64).sqrt() as u32;
        if count == 0 || side > 2048 || (side as usize) * (side as usize) != count {
            return Err(StateError::NonSquareMap { id, words: count });
        }
        let mut values = Vec::with_capacity(count);
        for _ in 0..count {
            let value = reader.word()?;
            if value > max_word {
                return Err(StateError::ValueOutOfRange {
                    id,
                    index: values.len(),
                    value: value as i32,
                });
            }
            values.push(value as i32);
        }
        let stored: i64 = if map_version == 4 {
            let high = u64::from(reader.word()?);
            let low = u64::from(reader.word()?);
            ((high << 32) | low) as i64
        } else {
            i64::from(reader.word()? as i32)
        };
        let computed: i64 = values.iter().map(|&value| i64::from(value)).sum();
        if stored != computed {
            return Err(StateError::SumMismatch {
                id,
                stored,
                computed,
            });
        }
        maps.push(StateMap { id, side, values });
    }
    Ok((
        StateHeader {
            version,
            game_id,
            scripts_version,
            addons,
            environment,
            skills,
            ticks,
            next_uid,
            extra_skill_state,
            map_version,
        },
        maps,
        reader.position,
    ))
}

/// Big-endian word reader for the state prefix.
struct StateReader<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> StateReader<'a> {
    fn word(&mut self) -> Result<u32, StateError> {
        let chunk = self.take(4)?;
        Ok(u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
    }

    fn take(&mut self, count: usize) -> Result<&'a [u8], StateError> {
        let end = self
            .position
            .checked_add(count)
            .ok_or(StateError::Truncated {
                offset: self.position,
            })?;
        if end > self.bytes.len() {
            return Err(StateError::Truncated {
                offset: self.bytes.len(),
            });
        }
        let slice = &self.bytes[self.position..end];
        self.position = end;
        Ok(slice)
    }
}
