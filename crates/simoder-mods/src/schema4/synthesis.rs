#![forbid(unsafe_code)]

//! Schema 4 in-memory DBPF synthesis — first pure slice (ADR-0004
//! "Schema 4 is an editable source tree whose runtime DBPF is synthesized at mount").
//!
//! [`synthesize_region`] turns one validated [`RegionSource`] and its mod directory into a
//! deterministic [`SynthesisPlan`], the in-memory DBPF v3 package bytes, the package digest/size,
//! the derived-cache key and the cache receipt ([`DerivedManifest`]). It never reads a `.package`
//! and never writes a file: the bytes live only in memory.
//!
//! # Entry plan
//!
//! | source | planned entry role | payload |
//! | --- | --- | --- |
//! | `region.toml` | `region.declaration` | canonical declaration JSON (metadata, extents, locale keys, image slots) |
//! | — | `region.state` | synthesized region EcoGame state gzip (donor-shape `128²` × 33 maps + region tail; 8 km matches the shipped `7439CB9C`) |
//! | — | — | any `*.egb` file anywhere in the mod is refused by the validator (`disallowed-egb`); `region.state` is always synthesized from the declarations |
//! | `city.toml` | `city.declaration` | canonical declaration JSON (extents, raster class, deposits, claim amounts) |
//! | `regions/<r>/terrain.png` (city box) | `terrain.height` | derived city F0 payload (20 B header + L16 LE): region field crop at `[map.cities]`, aligned 4/8 km bit-identical, off-grid 2 km bilinear; flat `5696` without terrain; `cities/<c>/height.png` is retired and rejected |
//! | `cities/<c>/control.png` | `terrain.control` | supplied bytes; otherwise a derived artifact (`schema4.control-map.v1`) |
//! | derived normal map | — | always a derived artifact (`schema4.normal-map.v1`; v1 layout has no authored normal filename) |
//! | `cities/<c>/masks/<kind>.raster` | — (no standalone entry) | source asset: decoded raster class, resampled 2×2 `sum/4` to the eco side, carried as the city state's deposit layer (`0xD779C976`/`0xD74AF22B`/`0x76D10FF2`/`0x0F92DC56`) |
//! | `regions/<r>/terrain.png` | `region.terrain.<INSTANCE>` × 341 | fixed `4096²` L16 south-first field → F0 tile pyramid (20 B header + `256²` LE; `SHARED_TILE_GRID` instances); otherwise a derived artifact (`schema4.region-terrain.v1`) |
//! | `regions/<r>/images/…`, `images/…` (icons, `ui.*` slots) | `ui.<slot>` / `region.icon` / `city.icon` / `city.zoom` | supplied image bytes; the per-city claim-card Zoom (`<template>_<uid>_Zoom`) is `city.icon` when authored, else a 350x245 crop of `ui.isometricMap` (or a resized `ui.thumb`/`ui.browseSellSheet` fallback) |
//! | `locale/<locale>.toml` (mod-wide, region-local, city-local) | `locale.<locale>` | merged retail locale table (BOM + CRLF JSON, `fnv1_lower(key)` keys) |
//! | — (authored `.egb` is rejected) | `city.egb` | synthesized v17 city state at the city's extent (33 maps with resampled deposits + side-scaled donor fallback tail, or the road-authored tail; Global Resource Bin Table deposit tiers staged from the maps); mods never ship authored state (`disallowed-egb`) |
//!
//! Entries are emitted in a fixed order: sorted by `(role, city)` and then serialized by the shared
//! DBPF v3 overlay writer, which sorts by `(type, group, instance)` and uses fixed header/index
//! fields (no timestamps, no RNG, no map iteration order).
//!
//! # Entry identities (retail parity)
//!
//! [`retail`] maps the roles whose retail TGI is pinned by the shipped 713-entry SuperFlat package
//! and the OpenSCP authoring pipeline: region declaration metadata, city height F0, city state
//! (EGB), the four `ui.*` artwork slots, plus the region/city/locale template TGIs exposed for
//! Roles without a pinned standalone retail TGI keep the Simoder-owned DBPF placeholder —
//! type [`config::RAW_ASSET_TYPE_ID`] (`SMRW`), group [`config::MOD_ASSET_GROUP_ID`] (`SMOD`), and
//! an instance derived from `SHA-256("simoder.schema4.entry.v1\0" + role + "\0" + city + "\0" +
//! native_instance)`. City-scoped roles are emitted per city: the F0 instance is the constant
//! `8238C400` under each allocated environment, the state TGI is the pinned per-city state pool
//! (`08068AED:<catalog>:<pool[i]>`; single-city = `031BDB87`), and the template binding/city list
//! carry every city. Deposit masks are
//! inner state maps of the city state resource (native ids carried as `native_instance`), not
//! standalone entries. Payload encodings, the region SVT tile set and the per-city instance formula
//! are pinned in the Schema 4 identity table.
//!
//! [`tiles`] is the first pinned native payload encoding: a `4096²` u16 region field encodes into
//! the 341-tile F0 pyramid (20-byte header + `256²` u16 LE, `sum/4` downsampling, `SHARED_TILE_GRID`
//! instances), verified byte-for-byte against the shipped flat-`5696` tiles. The `region.terrain`
//! family is wired (fixed `4096²` field; the raster class ladder is city-only); the ED tile family is authored
//! from `regions/<r>/eco.png` when present (fixed `2048²` RGB8 field; absent = donor flat), and
//! synthesized city states derive their forest/soil EcoMaps from the same authored field.
//!
//! # Derived cache
//!
//! [`super::cache`] owns the source-tree digest, cache key (`source digest + policy/dictionary/
//! synthesizer revisions + allocation binding`), derived path
//! `mods/cache/regions/<mod-id>/<cache-key-digest>/`, the receipt manifest and the
//! supplied-vs-derived digest comparison. This module only builds the plan and the in-memory bytes;
//! nothing is persisted.

use std::collections::BTreeSet;
use std::path::Path;

use simoder_core::Tgi;
use simoder_formats::build_resource_overlay;
use simoder_formats::region_city_state::state_map_sides;
use simoder_formats::region_state::environment_from_state_bytes;
use thiserror::Error;

use super::cache::{CacheKey, DerivedManifest, EntryOrigin, sha256_hex, source_tree_digest};
use super::support::is_safe_identifier;
use super::{CitySource, RegionSource};

mod city_image;
mod city_terrain;
mod eco_state;
mod ep1_city;
mod game_data;
mod global_bins;
mod locale;
mod pathset;
mod plan;
mod region_props;
mod region_units;
mod regional_egb;
mod resample;
mod retail;
mod road_network;
mod shared_plot_plan;
mod state;
mod state_tail;
mod state_templates;
mod structural;
mod tiles;
mod unit_tables;
mod units;

pub use city_terrain::{CityTerrain, derive_city_terrain};
pub use eco_state::{CITY_ECO_CELL_METERS, CityEcoError, city_eco_layers, eco_lane_to_state};
pub use ep1_city::{
    CONFLUENCE_CITY_EXTENT_METERS, CONFLUENCE_CITY_MAP_SIDE, CONFLUENCE_CITY_STATE_COUNT,
    CONFLUENCE_CITY_STATE_INSTANCES, CONFLUENCE_CITY_UNIT_COUNTS, CONFLUENCE_CITY_ZONES_BYTES,
    ConfluenceCityBase, ConfluenceCityBootstrap, ConfluenceLayoutError, EP1_APPROACH_MARKER_ID,
    EP1_INTERCHANGE_FOREIGN_ID, EP1_INTERCHANGE_MARKER_ID, EP1_JUNCTION_MARKER_ID,
    EP1_TRADE_HUB_FAMILY_BASE, EP1_TRADE_HUB_FAMILY_LAST, Ep1CityBox, Ep1CityError,
    Ep1CityIdentity, Ep1CityState, match_confluence_city_states, parse_ep1_city_state,
    rewrite_ep1_city_state, validate_confluence_geometry,
};
pub use game_data::{
    CASPIAR_TEMPLATE_CATALOG_GROUP, CITY_UNIT_BASE_RECORDS, CITY_UNIT_TEMPLATE_CATALOG_GROUP,
    CITY_UNIT_TEMPLATE_INSTANCE, CITY_ZONES_STOCK_INSTANCE, CONFLUENCE_SHAPE_TEMPLATE_GROUP,
    EGB_STATE_RESOURCE_TYPE, GALLIA_SHAPE_TEMPLATE_GROUP, REGION_ZONES_STOCK_INSTANCE,
    RegionShapeTemplateStates, SHAPE_TEMPLATE_STATES, SIMCITY_DATA_DIR_ENV,
    SIMCITY_DATA_PACKAGE_FILE_NAME, SINGLETON_TEMPLATE_CATALOG_GROUP, SINGLETON_TEMPLATE_INSTANCE,
    StateTemplateSources, TEMPLATE_RECORDS, ZONES_STOCK_CATALOG_GROUP, ZONES_STOCK_TAIL_BYTES,
    clear_game_data_dir, configure_game_data_dir, configured_game_data_dir, confluence_city_states,
    confluence_templates, extract_confluence_city_states, extract_confluence_templates,
    extract_region_shape_templates, extract_state_template_sources, extract_unit_templates,
    region_shape_templates,
};
pub use global_bins::{
    DepositBinTiers, HAS_COAL_BIN_ID, HAS_OIL_BIN_ID, HAS_ORE_BIN_ID, HAS_WATER_BIN_ID,
    MAX_GLOBAL_BINS, patch_city_zones_stock_deposit_bins, read_city_zones_stock_deposit_bins,
};
pub use locale::{
    LOCALE_BOM, LocaleLayer, LocaleScope, locale_tags, merge_locale_layers,
    merge_locale_layers_with_aliases, merged_locale_map, parse_locale_file, serialize_locale_table,
};
pub use pathset::{
    INVALID_SLOT, PATH_SET_VERSION, PathSet, PathSetError, PathSetPath, PathSetPointMeta,
    PathSetRoute, PathSetSegment, PathSetTangentMode, decode_pathset, decode_pathset_prefix,
    encode_pathset,
};
pub use plan::{plan_region, plan_region_with_binding};
pub use region_props::{
    CITY_ENVIRONMENT_INDEX_HASH, CITY_ENVIRONMENT_PROP_INSTANCE, DESCRIPTOR_REGION_ID_HASH,
    DESCRIPTOR_VISIBLE_SIZE_HASH, ENV_PROP_INSTANCE, REGION_DESCRIPTOR_INSTANCE,
    REGION_PROP_GAME_DATA_INSTANCES, REGION_PROP_GROUP, RegionPropError, WATER_BOUNDS_HASH,
    WATER_BOUNDS_INSTANCE, city_environment_payload, neutral_region_props,
    region_environment_payload, region_prop_instances, try_patched_region_props,
    water_bounds_payload,
};
pub use region_units::{
    ANCHOR_EAFB3FE5_BIN_ID, APPROACH_MARKER_ID, CONFLUENCE_GREAT_WORK_AUX_TEMPLATE,
    CONFLUENCE_GREAT_WORK_SITE_TEMPLATE, CONFLUENCE_PAIR_TEMPLATE_SLOTS,
    CONFLUENCE_ROUTE_CONTROLLER_TEMPLATE, CONFLUENCE_SHAPE_TEMPLATE_SLOTS, CONFLUENCE_SINGLETONS,
    INTERCHANGE_MARKER_ID, JUNCTION_MARKER_ID, NORTH_PLOT_AUX_ID, NORTH_PLOT_AUX_Y_OFFSET,
    PAIR_ACTIVE_FLAG_BIN_ID, PAIR_ACTIVE_FLAG_VALUE, PAIR_ACTIVE_MARKER_BIN_ID,
    PAIR_ACTIVE_MARKER_VALUE, PAIR_APPROACH_1_ID, PAIR_APPROACH_2_ID, PAIR_APPROACH_3_ID,
    PAIR_MARKER_FAMILY_BASE, PAIR_MARKER_Z, PAIR_PARTNER_SHADOW_ID, PARTNER_SHADOW_Z_OFFSET,
    PLOT_AUX_Z_OFFSET, ROAD_AUX_TAIL_ID, ROUTE_CONTROLLER_ID, SHARED_PLOT_ANCHOR_ID,
    SINGLETON_CONTROL_W3_6_ID, SOUTH_PLOT_AUX_ID, SOUTH_PLOT_AUX_Y_OFFSET, SharedPlotCapture,
    SharedPlotCity, SharedPlotDescriptor, SharedPlotError, SharedPlotGreatWork, SharedPlotPair,
    SharedPlotPairAux, SharedPlotRoadMarker, pair_marker_family, shared_plot_region_unit_table,
};
pub use regional_egb::{
    ConnectivitySummary, EdgeMarkerSpec, EgbError, RegionalEgbInput, RegionalEgbOutput,
    RegionalPortal, StateEgbTail, build_regional_egb, build_regional_egb_skipping_city_tails,
    build_shared_plot_region_units,
};
pub use resample::{ResampleError, masks_downsample};
pub use retail::{
    RETAIL_CITY_F0_INSTANCE, RETAIL_CITY_STATE_INSTANCE, RETAIL_CITY_STATE_INSTANCES,
    RETAIL_REGION_STATE_INSTANCE, RegionIdentity, RegionIdentityError, RetailTemplate,
    city_state_instances, fnv1a_32, region_identities, sanitize_slug,
};
pub use road_network::{
    CITY_BOX_HALF_METERS, ConnectivityExpectation, EDGE_MARKER_ATTACH_TOLERANCE_METERS,
    EDGE_MARKER_ID, EDGE_MARKER_INSET_METERS, EdgeMarkerLocal, GREAT_WORK_ATTACH_TOLERANCE_METERS,
    PORTAL_ATTACHABLE_ENTRIES, PORTAL_ON_ROAD_TOLERANCE_METERS, PORTAL_VERTEX_EPSILON_METERS,
    REGION_BORDER_BAND_FRACTION, ROAD_PORTAL_ID, RailSpec, RoadNetwork, RoadNetworkError,
    RoadSegment2, RoadSpec, WaterwaySpec, portal_rotation_for_segments,
};
pub use shared_plot_plan::{
    SharedPlotCityContext, SharedPlotGreatWorkContext, SharedPlotPlanError, shared_plot_descriptor,
};
pub use state::{
    CITY_STATE_ENVIRONMENT, CITY_STATE_HEADER_SHA256, CITY_STATE_LAYER_VALUES, CITY_STATE_MAP_SIDE,
    CITY_STATE_MAP_TABLE_SHA256, CITY_STATE_NEXT_UID, CityEcoLayers, DEPOSIT_LAYER_IDS,
    DEPOSIT_ORDER, DepositLayerMasks, FOREST_STATE_LAYER_ID, MAX_AUTHORED_STATE_MAP_WORD,
    REGION_STATE_ENVIRONMENT, REGION_STATE_HEADER_SHA256, REGION_STATE_LAYER_VALUES,
    REGION_STATE_MAP_SIDE, REGION_STATE_MAP_TABLE_SHA256, REGION_STATE_NEXT_UID,
    SOIL_STATE_LAYER_ID, STATE_GAME_ID, STATE_LAYER_COUNT, STATE_LAYER_ORDER, STATE_MAP_VERSION,
    STATE_SCRIPTS_VERSION, STATE_SKILL_HASH, STATE_VERSION, STATIC_OIL_STATE_LAYER_ID,
    STATIC_WATER_STATE_LAYER_ID, SYNTHESIZED_CITY_STATE_SIDE_METERS,
    SYNTHESIZED_CITY_STATE_SIDES_METERS, StateError, StateHeader, StateMap, TERRAIN_STATE_LAYER_ID,
    WATER_DEPTH_STATE_LAYER_ID, WIND_STATE_LAYER_ID, city_state_maps, city_state_maps_with_terrain,
    city_state_maps_with_terrain_and_eco, decode_authored_state_prefix, decode_state_prefix,
    encode_map_table, encode_state_prefix, stock_layer_default,
};
pub use state_tail::{
    CITY_PATH_SET_BYTES, CITY_PATH_SET_SHA256, CITY_STATE_PACKED_BYTES, CITY_STATE_PACKED_SHA256,
    CITY_STATE_RAW_BYTES, CITY_STATE_RAW_SHA256, CITY_STATE_TAIL_BYTES, CITY_ZONES_BYTES,
    CITY_ZONES_SHA256, HIGHWAY_ENTRY_ID, HIGHWAY_FIRST_Y, HIGHWAY_X, HIGHWAY_Z,
    REGION_PATH_SET_BYTES, REGION_PATH_SET_SHA256, REGION_STATE_PACKED_BYTES,
    REGION_STATE_PACKED_SHA256, REGION_STATE_RAW_BYTES, REGION_STATE_RAW_SHA256,
    REGION_STATE_TAIL_BYTES, REGION_ZONES_BYTES, REGION_ZONES_SHA256, ROAD_SEGMENT_METERS,
    SHIPPED_SIDE_METERS, ZONE_TYPE, donor_city_units_for_side, encode_city_state_with_tail,
    encode_city_state_with_tail_for_side, encode_donor_city_state,
    encode_donor_city_state_with_environment, encode_donor_region_state, encode_highway_path_set,
    encode_region_state, encode_region_state_with_environment, encode_region_state_with_tail,
    encode_region_state_with_tail_and_environment, encode_synthesized_city_state,
    encode_synthesized_city_state_for_side, encode_synthesized_city_state_with_tail,
    encode_synthesized_city_state_with_tail_for_side, encode_zones, gunzip_state, gzip_state,
    region_state_maps,
};
pub use state_templates::{
    AIR_PORTAL_POSITION, AUX_NORTH_POSITION, AUX_SOUTH_POSITION, BOAT_PORTAL_POSITION,
    BOAT_PORTAL_ROTATION, CITY_BOX_POSITION, CITY_UNITS_RAW_BYTES, CITY_UNITS_RAW_SHA256,
    CITY_ZONES_STOCK_RAW_BYTES, CITY_ZONES_STOCK_RAW_SHA256, DATA_VIEW_POSITION,
    EDGE_NORTH_POSITION, EDGE_SOUTH_POSITION, MAP_HANDLER_POSITION, RAIL_PORTAL_POSITION,
    RAIL_PORTAL_ROTATION, REGION_ZONES_STOCK_RAW_BYTES, REGION_ZONES_STOCK_RAW_SHA256,
    ROAD_PORTAL_POSITION, ROAD_PORTAL_ROTATION, StateTemplateBlocks, TELEMETRY_POSITION,
    TRADING_POSITION, TRADING_ROTATION, donor_city_units_raw, donor_city_zones_stock,
    donor_region_zones_stock, extract_state_template_blocks,
};
pub use structural::{
    ROUTES_PAYLOAD_BYTES, STRUCTURAL_CITY_ENVIRONMENT, STRUCTURAL_CITY_UID, binding_payload,
    binding_payload_for_cities, city_list_payload, city_list_payload_for_cities, routes_payload,
};
pub use tiles::{
    CITY_F0_ANCHOR_CLASS_PX, CITY_F0_FLAT_5696_DIGEST, ED_FIELD_SIDE, ED_FIELD_WORDS,
    ED_INSTANCE_SET_DIGEST, ED_TILE_BYTES, ED_TILE_DONOR_SHA256, ED_TILE_DONOR_WORD,
    ED_TILE_HEADER, ED_TILE_PX, EdTile, F0_FLAT_5696_TILE_DIGEST, F0_INSTANCE_SET_DIGEST,
    F0_TILE_BYTES, F0_TILE_HEADER, F0Pyramid, F0Tile, PYRAMID_LEVELS, REGION_FIELD_PX,
    SHARED_ED_GRID, SHARED_TILE_GRID, TILE_PX, TILES_PER_REGION, TileError, city_f0_header,
    city_f0_payload, eco_word, ed_instance_set_digest, ed_instances, ed_tile_bytes,
    ed_tile_bytes_from_words, ed_tiles_from_field, f0_instance_set_digest, f0_instances,
    f0_pyramid,
};
pub use unit_tables::{
    AIR_PORTAL_ID, BOAT_PORTAL_ID, CITY_BOX_ID, CONTROLLER_ID, CityUnitInputs, DATA_VIEW_ID,
    EDGE_MARKER_UNIT_ID, GREAT_WORK_AUX_ID, GREAT_WORK_CITY_LINK_ID, GREAT_WORK_CITY_PROXY_ID,
    GREAT_WORK_SITE_ID, GreatWorkPlacement, MAP_HANDLER_ID, PAIR_MARKER_ID, RAIL_PORTAL_ID,
    REGION_AUX_NORTH_ID, REGION_AUX_SOUTH_ID, REMOTE_AIR_Z, REMOTE_BOAT_Z, RegionCityPlacement,
    RegionUnitInputs, SCHEMATIC_UNIT_Z, TELEMETRY_ID, TRADE_LINK_FALLBACK_IDS,
    TRADE_LINK_PARTNER_ID, TRADE_LINK_TEMPLATE_ID, TRADING_CITY_CONNECTION_ID,
    TRADING_CONFLICT_RADIUS, TRADING_LOCAL_DONOR, TRADING_LOCAL_OFFSET, UnitGraphInput,
    UnitOptions, UnitPlanError, city_box_records, city_unit_table, region_unit_table,
    trade_link_unit_id, trade_partner_index,
};
pub use units::{
    CITY_UNIT_MAP_HALF, IDENTITY_ROTATION, REGION_UNIT_MAP_HALF, SITE_UID_BIN_KEY, SparseUnitTable,
    UNIT_FLAG_POSITION, UNIT_FLAG_RESERVED8, UNIT_FLAG_ROTATION, UNIT_FLAG_SCALE,
    UNIT_TABLE_VERSION, UnitError, UnitRecord, UnitTable, donor_city_units, map_xy, template,
};
/// Algorithm revision for a derived control map (`control.png` absent).
pub const CONTROL_MAP_ALGORITHM: &str = "schema4.control-map.v1";

/// Algorithm revision for a derived normal map (always derived in v1).
pub const NORMAL_MAP_ALGORITHM: &str = "schema4.normal-map.v1";

/// Algorithm revision for the derived region-scale terrain field (`terrain.png` absent).
pub const REGION_TERRAIN_ALGORITHM: &str = "schema4.region-terrain.v1";

/// Delivery lane of one planned entry (cache/overlay split).
///
/// Package entries are serialized into the in-memory derived package; overlay entries are EcoGame
/// state resources (`08068AED`) synthesized in memory and mounted by the host state overlay above
/// the package, never written to the derived cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    /// Serialized into the in-memory derived package.
    Package,
    /// Delivered only by the host state overlay (never in the derived package).
    Overlay,
}

impl Delivery {
    /// Stable lowercase delivery name used in the cache manifest (`package` or `overlay`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Package => "package",
            Self::Overlay => "overlay",
        }
    }

    /// `true` when the entry is delivered by the host overlay instead of the package.
    pub const fn is_overlay(self) -> bool {
        matches!(self, Self::Overlay)
    }
}

/// Typed role of one planned entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryRole {
    /// Region declaration metadata synthesized from `region.toml`.
    RegionDeclaration,
    /// Region EcoGame state (EGB: 128² × 33 donor-shape maps + region tail).
    RegionState,
    /// City declaration metadata synthesized from `city.toml`.
    CityDeclaration {
        /// City name.
        city: String,
    },
    /// City F0 height field derived from the region `terrain.png` at the city's map position.
    TerrainHeight {
        /// City name.
        city: String,
    },
    /// City control map (`control.png`), when supplied.
    TerrainControl {
        /// City name.
        city: String,
    },
    /// One tile of the region-scale F0 pyramid (`terrain.png` = fixed `4096²` field).
    RegionTerrain {
        /// Retail F0 tile instance (`SHARED_TILE_GRID` layout).
        instance: u32,
        /// Pyramid level (`0` root … `4` mip0).
        level: u32,
        /// Tile column.
        x: usize,
        /// Tile row.
        y: usize,
    },
    /// One tile of the region-scale ED ground-field pyramid (`0x03E421ED`, 128² × u32 lanes).
    ///
    /// Authored `regions/<r>/eco.png` supplies the fixed `2048²` RGB8 field (A8R8G8B8 words) encoded
    /// into the 341 tiles; absent eco keeps the shipped donor flat `0x00FF00FF` body
    /// ([`ed_tile_bytes`]).
    RegionEd {
        /// Retail ED tile instance (`SHARED_ED_GRID` layout).
        instance: u32,
        /// Pyramid level (`0` root … `4` mip0).
        level: u32,
        /// Tile column.
        x: usize,
        /// Tile row.
        y: usize,
    },
    /// One region-group property (`00B1B104:<region_group>:<instance>`).
    ///
    /// Covers the neutral terrain/EcoMap/brush properties extracted from installed game data,
    /// the identity-patched region descriptor (`51E7A18D`), the water-bounds map (`6E741C4C`) and
    /// the region environment prop (`494F8678`); see `region_props`.
    RegionProp {
        /// Region property instance (`00B1B104:<region_group>:<instance>`).
        instance: u32,
    },
    /// City environment prop (`00B1B104:<city_group>:494F8678`); one per city.
    /// Per-city environment property (`494F8678`), one per region city.
    CityEnvironment {
        /// City name.
        city: String,
    },
    /// Route map (`08068AEE:<catalog>:F9B19BD3`): the authored/derived trade routing table, or 12
    /// zero bytes when no routes are authored; always emitted.
    RegionRoutes,
    /// Template binding property table (`00B1B104:95F4AEF0:<bindingInstance>`); every city.
    TemplateBinding,
    /// City list property table (`00B1B104:<cityListGroup>:2B9C480C`); every city.
    CityList,
    /// UI artwork slot (`ui.*`) or a region/city icon (`region.icon`, `city.icon`).
    UiImage {
        /// Role key (`ui.thumb`, `region.icon`, …).
        role: String,
        /// City the artwork belongs to (`city.icon` only; `None` for region/registry slots).
        city: Option<String>,
    },
    /// Merged locale table for one locale (`locale/<locale>.toml` at mod/region/city scope).
    LocaleTable {
        /// Locale tag (file stem).
        locale: String,
    },
    /// City state bootstrap (`city.egb`): the synthesized v17 city state at the city's extent
    /// (overlay-delivered); Schema 4 mods never supply a city state file (`disallowed-egb`).
    OpaqueEgb {
        /// City name.
        city: String,
    },
}

impl EntryRole {
    /// Delivery lane of this role: EcoGame state entries are overlay-delivered, every other role
    /// stays in the derived package (cache/overlay split).
    pub const fn delivery(&self) -> Delivery {
        match self {
            Self::RegionState | Self::OpaqueEgb { .. } => Delivery::Overlay,
            _ => Delivery::Package,
        }
    }

    /// Stable role key used for ordering, hashing and the cache manifest.
    pub fn role(&self) -> String {
        match self {
            Self::RegionDeclaration => "region.declaration".to_string(),
            Self::RegionState => "region.state".to_string(),
            Self::CityDeclaration { .. } => "city.declaration".to_string(),
            Self::TerrainHeight { .. } => "terrain.height".to_string(),
            Self::TerrainControl { .. } => "terrain.control".to_string(),
            Self::RegionTerrain { instance, .. } => format!("region.terrain.{instance:08X}"),
            Self::RegionEd { instance, .. } => format!("region.ed.{instance:08X}"),
            Self::RegionProp { instance } => format!("region.prop.{instance:08X}"),
            Self::CityEnvironment { .. } => "city.environment".to_string(),
            Self::RegionRoutes => "region.routes".to_string(),
            Self::TemplateBinding => "region.template-binding".to_string(),
            Self::CityList => "region.city-list".to_string(),
            Self::UiImage { role, .. } => role.clone(),
            Self::LocaleTable { locale } => format!("locale.{locale}"),
            Self::OpaqueEgb { .. } => "city.egb".to_string(),
        }
    }

    /// City the entry belongs to, when it is per-city.
    pub fn city(&self) -> Option<&str> {
        match self {
            Self::CityDeclaration { city }
            | Self::TerrainHeight { city }
            | Self::TerrainControl { city }
            | Self::OpaqueEgb { city }
            | Self::CityEnvironment { city } => Some(city),
            Self::UiImage { city, .. } => city.as_deref(),
            Self::RegionDeclaration
            | Self::RegionState
            | Self::RegionTerrain { .. }
            | Self::RegionEd { .. }
            | Self::RegionProp { .. }
            | Self::RegionRoutes
            | Self::TemplateBinding
            | Self::CityList
            | Self::LocaleTable { .. } => None,
        }
    }
}

/// Derived-capable artifact role.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DerivedRole {
    /// City control map (`control.png` supplied or derived).
    ControlMap {
        /// City name.
        city: String,
    },
    /// City normal map (always derived in v1).
    NormalMap {
        /// City name.
        city: String,
    },
    /// Region-scale terrain field (`terrain.png` supplied or derived).
    RegionTerrain,
}

impl DerivedRole {
    /// Stable artifact role key (`terrain.control`, `terrain.normal`, `region.terrain`).
    pub fn role(&self) -> String {
        match self {
            Self::ControlMap { .. } => "terrain.control".to_string(),
            Self::NormalMap { .. } => "terrain.normal".to_string(),
            Self::RegionTerrain => "region.terrain".to_string(),
        }
    }

    /// City the artifact belongs to, when it is per-city.
    pub fn city(&self) -> Option<&str> {
        match self {
            Self::ControlMap { city } | Self::NormalMap { city } => Some(city),
            Self::RegionTerrain => None,
        }
    }
}

/// One derived-capable artifact: what the synthesizer would derive and what the author supplied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DerivedArtifact {
    /// Artifact role.
    pub role: DerivedRole,
    /// Algorithm revision that produces the derived bytes.
    pub algorithm: &'static str,
    /// SHA-256 of the author-supplied artifact, when the author supplied one.
    pub supplied_digest: Option<String>,
}

impl DerivedArtifact {
    /// Stable artifact role key.
    pub fn role(&self) -> String {
        self.role.role()
    }

    /// City the artifact belongs to, when it is per-city.
    pub fn city(&self) -> Option<&str> {
        self.role.city()
    }
}

/// One planned DBPF entry: its role, Simoder-owned TGI, origin, native identity and payload bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedEntry {
    /// Typed role of the entry.
    pub role: EntryRole,
    /// Delivery lane: `Package` entries are serialized into the in-memory derived package; `Overlay` entries
    /// (EcoGame states) are delivered by the host state overlay only.
    pub delivery: Delivery,
    /// Simoder-owned DBPF TGI (`RAW_ASSET_TYPE_ID:MOD_ASSET_GROUP_ID:<derived instance>`).
    pub resource: Tgi,
    /// Whether the payload is supplied source bytes or synthesized metadata.
    pub origin: EntryOrigin,
    /// Dictionary native instance carried by the entry (deposit maps), when pinned.
    pub native_instance: Option<u32>,
    /// Payload bytes.
    pub data: Vec<u8>,
}

impl PlannedEntry {
    /// Stable role key (`terrain.height`, `region.state`, `city.egb`, …).
    pub fn role(&self) -> String {
        self.role.role()
    }

    /// City the entry belongs to, when it is per-city.
    pub fn city(&self) -> Option<&str> {
        self.role.city()
    }
}

/// Deterministic entry plan for one region: entries with bytes plus derived-capable artifacts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SynthesisPlan {
    /// Entries in canonical `(role, city)` order.
    pub entries: Vec<PlannedEntry>,
    /// Derived-capable artifacts in canonical order.
    pub derived: Vec<DerivedArtifact>,
}

impl SynthesisPlan {
    /// Build the in-memory DBPF v3 package bytes for this plan through the shared overlay writer.
    ///
    /// Only [`Delivery::Package`] entries are serialized: EcoGame state entries
    /// ([`Delivery::Overlay`]) are never written into the derived package; the mount serves them from
    /// [`SynthesizedRegion::states`] / [`synthesize_generated_states`] through the host overlay.
    ///
    /// Reuses [`simoder_formats::build_resource_overlay`] (dbpf 0.12 `write_uncompressed_overlay`):
    /// entries are sorted by `(type, group, instance)`, header/index fields are fixed, no package
    /// info metadata is emitted and no timestamps or RNG enter the bytes.
    ///
    /// # Errors
    ///
    /// Returns [`SynthesisError::Package`] when the overlay writer rejects the entries (for example
    /// duplicate TGIs or size overflow).
    pub fn package_bytes(&self) -> Result<Vec<u8>, SynthesisError> {
        let entries: Vec<(Tgi, Vec<u8>)> = self
            .entries
            .iter()
            .filter(|entry| entry.delivery == Delivery::Package)
            .map(|entry| (entry.resource, entry.data.clone()))
            .collect();
        build_resource_overlay(&entries).map_err(|error| {
            SynthesisError::Package(format!("in-memory DBPF v3 overlay failed: {error}"))
        })
    }
}

/// One synthesized EcoGame state delivered by the host overlay instead of the derived package.
///
/// The region state is identified by `city == None`; each city state carries its city name. The
/// packed bytes are the deterministic gzip record the plan would otherwise have written into the
/// package; `side`/`maps` describe the serialized map layout when the bytes are a readable EcoGame
/// state, and are `None`/`0` for opaque non-state bytes passed through unchanged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratedState {
    /// State resource TGI (`08068AED:<catalog>:<pool instance>`).
    pub tgi: Tgi,
    /// City the state belongs to; `None` for the regional site-0 state.
    pub city: Option<String>,
    /// State header environment (`region_group` for site-0, allocated city env for city states).
    pub environment: u32,
    /// Uniform serialized map side, or `None` when the packed bytes are not a readable state.
    pub side: Option<u32>,
    /// Number of serialized maps in the state (`0` when the bytes are not a readable state).
    pub maps: usize,
    /// Packed (gzip) state bytes, byte-identical to the plan's overlay entry.
    pub packed: Vec<u8>,
}

impl GeneratedState {
    /// `true` when this is the regional site-0 state rather than a city state.
    pub fn is_region(&self) -> bool {
        self.city.is_none()
    }
}

/// Build the overlay-delivered states for a plan in deterministic order: the regional site-0
/// state first, then city states ordered by their state-pool instance (`city_state_instances`).
fn generated_states_from_plan(
    plan: &SynthesisPlan,
    region: &RegionSource,
    binding: &SynthesisBinding,
) -> Result<Vec<GeneratedState>, SynthesisError> {
    let retail = RetailTemplate::for_region(&region.name);
    let bound = binding.bind_for(region)?;
    let mut states = Vec::new();
    for entry in &plan.entries {
        if entry.delivery != Delivery::Overlay {
            continue;
        }
        let (city, planned_environment) = match &entry.role {
            EntryRole::RegionState => (None, retail.region_group()),
            EntryRole::OpaqueEgb { city } => {
                let environment = bound
                    .iter()
                    .find(|binding| binding.city.as_str() == city.as_str())
                    .map(|binding| binding.environment)
                    .ok_or_else(|| {
                        SynthesisError::Binding(format!(
                            "no allocated binding for state city '{city}' (region '{}')",
                            region.name
                        ))
                    })?;
                (Some(city.clone()), environment)
            }
            _ => continue,
        };
        let environment = environment_from_state_bytes(&entry.data).unwrap_or(planned_environment);
        let (side, maps) = match gunzip_state(&entry.data)
            .ok()
            .and_then(|raw| state_map_sides(&raw).ok())
        {
            Some(sides) if !sides.is_empty() => {
                let first = sides[0];
                let uniform = sides.iter().all(|side| *side == first).then_some(first);
                (uniform, sides.len())
            }
            _ => (None, 0),
        };
        states.push(GeneratedState {
            tgi: entry.resource,
            city,
            environment,
            side,
            maps,
            packed: entry.data.clone(),
        });
    }
    states.sort_by(|left, right| {
        left.is_region()
            .cmp(&right.is_region())
            .reverse()
            .then_with(|| left.tgi.instance.cmp(&right.tgi.instance))
            .then_with(|| left.city.cmp(&right.city))
    });
    Ok(states)
}

/// Synthesize only the overlay-delivered EcoGame states for one region (cache/overlay split).
///
/// Pure and deterministic: runs the same entry plan as [`synthesize_region_with_binding`] and
/// returns its [`Delivery::Overlay`] entries as [`GeneratedState`] values (regional site-0 state
/// `7439CB9C` first, then city states by state-pool instance). The derived package, cache key and
/// receipt are not built or written. The host (`simoder-d3d9`) mounts these states through the
/// `region-bootstrap` overlay at priority 950.
///
/// # Errors
///
/// Returns [`SynthesisError`] for the same plan failures as [`synthesize_region_with_binding`]
/// (missing assets, unsafe paths, binding mismatch, invalid state synthesis).
pub fn synthesize_generated_states(
    mod_directory: &Path,
    region: &RegionSource,
    binding: &SynthesisBinding,
) -> Result<Vec<GeneratedState>, SynthesisError> {
    let plan = plan::plan_region_with_binding(mod_directory, region, binding)?;
    generated_states_from_plan(&plan, region, binding)
}

/// Result of synthesizing one region in memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SynthesizedRegion {
    /// Deterministic entry plan.
    pub plan: SynthesisPlan,
    /// Overlay-delivered EcoGame states (never serialized into [`Self::package`]).
    pub states: Vec<GeneratedState>,
    /// In-memory DBPF v3 package bytes.
    pub package: Vec<u8>,
    /// Lowercase SHA-256 hex of [`Self::package`].
    pub package_digest: String,
    /// Size of [`Self::package`] in bytes.
    pub package_size: u64,
    /// Source-tree digest the plan was built from.
    pub source_digest: String,
    /// Derived-cache key (source digest + policy/dictionary/synthesizer revisions).
    pub cache_key: CacheKey,
    /// Derived-cache receipt for this synthesis.
    pub manifest: DerivedManifest,
}

impl SynthesizedRegion {
    /// Deterministic JSON bytes of the derived-cache receipt.
    pub fn manifest_json(&self) -> Result<Vec<u8>, SynthesisError> {
        self.manifest.to_json_bytes()
    }
}

/// Why a region could not be synthesized in memory.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SynthesisError {
    /// Filesystem read failure.
    #[error("synthesis i/o error: {0}")]
    Io(String),
    /// Unsafe path, symlink or reparse point in the source tree.
    #[error("unsafe source path '{path}': {reason}")]
    UnsafePath {
        /// Offending path.
        path: String,
        /// Why it was rejected.
        reason: String,
    },
    /// The allocated synthesis binding does not cover the region's cities (missing/duplicate/unknown).
    #[error("allocation binding error: {0}")]
    Binding(String),
    /// A required source asset is missing.
    #[error("missing required source asset for role '{role}': '{path}'")]
    MissingAsset {
        /// Role that needed the asset.
        role: String,
        /// Mod-relative path that is absent.
        path: String,
    },
    /// The mod id is not a safe identifier for a derived-cache path.
    #[error("invalid mod id '{0}'")]
    InvalidModId(String),
    /// The source-tree digest could not be computed.
    #[error("source digest failed: {0}")]
    SourceDigest(String),
    /// Two planned entries claim the same role/city.
    #[error("duplicate planned entry for role '{role}' (city '{city}')")]
    DuplicateEntry {
        /// Role key.
        role: String,
        /// City, or `<region>`.
        city: String,
    },
    /// The shared DBPF overlay writer rejected the plan.
    #[error("DBPF package build failed: {0}")]
    Package(String),
    /// The derived-cache receipt could not be encoded.
    #[error("derived manifest error: {0}")]
    Manifest(String),
    /// A raster could not be decoded for synthesis (validated earlier at parse time).
    #[error("raster decode failed: {0}")]
    Raster(String),
    /// A locale file could not be parsed or merged.
    #[error("locale file '{path}': {message}")]
    Locale {
        /// Mod-relative locale path.
        path: String,
        /// Parse/merge failure.
        message: String,
    },
    /// Several locale tags are present in one mod; v1 emits one table per template.
    #[error(
        "locale set {locales:?} is not supported: v1 emits one merged locale table per template; \
         ship one locale or split into per-locale mods"
    )]
    LocaleSet {
        /// Locale tags found.
        locales: Vec<String>,
    },
    /// A region terrain field could not be encoded into the F0 tile pyramid.
    #[error("region terrain tile encoding failed: {0}")]
    TerrainTiles(#[from] TileError),
    /// A synthesized city state could not be encoded.
    #[error("city state encoding failed: {0}")]
    State(#[from] StateError),
    /// A deposit mask could not be resampled to the eco-side state map.
    #[error("deposit mask resample failed: {0}")]
    Resample(#[from] ResampleError),
    /// The authored region `eco.png` could not be cropped into a city state's forest/soil maps.
    #[error("city state eco crop failed: {0}")]
    EcoState(String),
    /// The authored trade routing table could not be built for the allocated binding.
    #[error("trade route table error: {0}")]
    TradeRoutes(String),
    /// The authored regional road network could not be synthesized into EGB state tails.
    #[error("regional EGB synthesis failed: {0}")]
    RegionalEgb(String),
    /// The EP1 Confluence city bootstrap states could not be extracted or rewritten.
    #[error("EP1 city bootstrap failed: {0}")]
    Ep1CityBootstrap(String),
    /// The neutral region-group properties could not be extracted from installed game data.
    #[error("region props could not be built: {0}")]
    RegionProps(String),
}

/// Synthesize one validated region into a deterministic entry plan and in-memory DBPF bytes.
///
/// The mod directory supplies the source files (`regions/<region>/…`, `locale/`, images);
/// One city's allocated synthesis identity: environment group + numeric city uid.
///
/// Allocated per-city identity is threaded through the plan: each city's F0, state, environment
/// prop and declaration row use its own environment/uid, and the binding/city list carry every
/// city. Synthesized city states are side-generic for 2/4/8/32 km extents; mods never ship an
/// authored `city.egb` (the validator rejects any `*.egb` with `disallowed-egb`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CityBinding {
    /// City name (matches a `CitySource` of the region).
    pub city: String,
    /// Allocated city environment group (e.g. `0x534D0000`), used by the city state header,
    /// city-list env, city F0 TGI group and the city environment prop (`494F8678`).
    pub environment: u32,
    /// Allocated numeric city uid, a region-view box uid below `REGION_VIEW_BOX_UID_LIMIT` for
    /// default allocations (e.g. `1026`) or a legacy high pin (`0x534D0000` / `1397555200`); used
    /// by the binding uid array, city-list uid string, CityBox `0x29BFE583` bin and declaration
    /// `map.cities[].uid`.
    pub city_uid: u32,
}

/// Allocated per-city synthesis binding in city order (mount/allocation feeds the real values).
///
/// [`Default`](Self::defaults_for) uses the canonical bases: per-city environment
/// `SIMODER_ENVIRONMENT_BASE + index` and per-city uid `REGION_VIEW_BOX_UID_BASE + index`
/// (default low region-view box range, `1026..`); the mount path (`mount::prepare_loaded`) passes
/// the actually allocated env/uid per city (including legacy high pins). The cache key/receipt
/// includes the binding ([`Self::cache_string`]) so an env/uid change re-synthesizes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SynthesisBinding {
    /// Per-city allocated identities (must cover every region city exactly once).
    pub cities: Vec<CityBinding>,
    /// Allocated Great Work site uids in slot declaration order (empty for a region without
    /// `[[map.greatWorks]]`). The allocator reserves them after the region's city uids;
    /// [`Self::bind_great_work_uids`] validates count, range and uniqueness.
    pub great_work_uids: Vec<u32>,
    /// Allocated region-list slot when the mount path binds one.
    ///
    /// `Some(slot)` puts every internal EGB unit uid (region auxiliaries/pair markers and city
    /// telemetry/controller/links/portals/markers) into the slot's reserved internal-unit block
    /// (`0x6000_0000 + slot * 512`); adjacent regions then have disjoint internal uids instead of
    /// overlapping the next region's allocated city/Great-Work uids. `None` keeps the historical
    /// `max(site uid) + 1` internal allocation for default-binding/library callers and tests.
    pub region_slot: Option<u32>,
}

impl SynthesisBinding {
    /// Canonical default binding for `region`: `SIMODER_ENVIRONMENT_BASE + index` and
    /// `REGION_VIEW_BOX_UID_BASE + index` in the region's city order (single city = the bases).
    ///
    /// Great Work slot uids follow the default allocator: a shared-plot region uses the retail
    /// region-unit slot uid `1024 + city_count + 3` (`shared_plot_great_work_slot_uid`), while
    /// other regions use `REGION_VIEW_BOX_UID_BASE + city_count + index`
    /// (`great_work_site_uids`). All default city and Great Work uids stay below
    /// `REGION_VIEW_BOX_UID_LIMIT`, so region-view bins resolve; the mount path replaces them with
    /// the allocated binding (including legacy high pins).
    pub fn defaults_for(region: &RegionSource) -> Self {
        let cities: Vec<CityBinding> = region
            .cities
            .iter()
            .enumerate()
            .map(|(index, city)| CityBinding {
                city: city.name.clone(),
                environment: crate::schema4::SIMODER_ENVIRONMENT_BASE.wrapping_add(index as u32),
                city_uid: crate::schema4::REGION_VIEW_BOX_UID_BASE.wrapping_add(index as u32),
            })
            .collect();
        let great_work_count = region.map.as_ref().map_or(0, |map| map.great_works.len());
        let great_work_uids = if region.shared_plot.is_some() {
            (0..great_work_count)
                .map(|index| {
                    crate::schema4::shared_plot_great_work_slot_uid(cities.len(), index).expect(
                        "default-binding shared-plot Great Work site uid fits the box range",
                    )
                })
                .collect()
        } else {
            crate::schema4::great_work_site_uids(
                crate::schema4::REGION_VIEW_BOX_UID_BASE,
                cities.len(),
                great_work_count,
            )
            .expect("default-binding Great Work site uids fit the EGB site bin")
        };
        Self {
            cities,
            great_work_uids,
            region_slot: None,
        }
    }

    /// Shipped-identity parity binding for one city (legacy env `0xE11F2425`, uid `1026`).
    ///
    /// Used by tests that reproduce the shipped package bytes with the shipped `RetailTemplate`
    /// identity; production uses the allocated binding.
    pub fn shipped_single_city(city: &str) -> Self {
        Self {
            cities: vec![CityBinding {
                city: city.to_string(),
                environment: crate::schema4::CITY_STATE_ENVIRONMENT,
                city_uid: 1026,
            }],
            great_work_uids: Vec::new(),
            region_slot: None,
        }
    }

    /// Validate the optional bound region slot and return its reserved region-state internal-unit
    /// uid base (`None` when no slot is bound).
    ///
    /// # Errors
    ///
    /// Returns [`SynthesisError::Binding`] when `region_slot` exceeds
    /// [`crate::schema4::MAX_CUSTOM_REGION_SLOT`], whose reserved internal block no longer fits
    /// below `i32::MAX`.
    pub fn internal_unit_uid_base(&self) -> Result<Option<u32>, SynthesisError> {
        match self.region_slot {
            Some(slot) => crate::schema4::region_internal_unit_uid_base(slot)
                .map(Some)
                .ok_or_else(|| {
                    SynthesisError::Binding(format!(
                        "region slot {slot} is outside the internal EGB unit-uid space 0..={}",
                        crate::schema4::MAX_CUSTOM_REGION_SLOT
                    ))
                }),
            None => Ok(None),
        }
    }

    /// Validate that the binding covers every region city exactly once and return the bindings in
    /// the region's city order.
    pub fn bind_for<'a>(
        &'a self,
        region: &RegionSource,
    ) -> Result<Vec<&'a CityBinding>, SynthesisError> {
        let mut bound = Vec::with_capacity(region.cities.len());
        for city in &region.cities {
            let matches: Vec<&CityBinding> = self
                .cities
                .iter()
                .filter(|binding| binding.city == city.name)
                .collect();
            match matches.as_slice() {
                [binding] => bound.push(*binding),
                [] => {
                    return Err(SynthesisError::Binding(format!(
                        "no allocated binding for city '{}' (region '{}')",
                        city.name, region.name
                    )));
                }
                _ => {
                    return Err(SynthesisError::Binding(format!(
                        "duplicate allocated binding for city '{}' (region '{}')",
                        city.name, region.name
                    )));
                }
            }
        }
        for binding in &self.cities {
            if !region.cities.iter().any(|city| city.name == binding.city) {
                return Err(SynthesisError::Binding(format!(
                    "allocated binding for unknown city '{}' (region '{}')",
                    binding.city, region.name
                )));
            }
        }
        // City uids are EGB site uids too: they must be allocatable in the i32 site bin (below the
        // reserved internal-unit namespace) and unique within the binding (allocation guarantees
        // both; explicit bindings are checked).
        let mut city_uids = BTreeSet::new();
        for binding in &self.cities {
            if !crate::schema4::is_allocatable_site_uid(binding.city_uid) {
                return Err(SynthesisError::Binding(format!(
                    "city '{}' uid {} is outside the allocatable EGB site-uid range 1..={} (0x{:08X}..={:08X} is reserved for internal unit uids; region '{}')",
                    binding.city,
                    binding.city_uid,
                    crate::schema4::MAX_ALLOCATABLE_SITE_UID,
                    crate::schema4::INTERNAL_UNIT_UID_BASE,
                    crate::schema4::MAX_SITE_UID,
                    region.name
                )));
            }
            if !city_uids.insert(binding.city_uid) {
                return Err(SynthesisError::Binding(format!(
                    "city uid {} is bound to more than one city (region '{}')",
                    binding.city_uid, region.name
                )));
            }
        }
        Ok(bound)
    }

    /// Validate the binding's Great Work site uids against `region` and `bound` cities and return
    /// them in slot declaration order.
    ///
    /// The binding must carry exactly one uid per declared `[[map.greatWorks]]` slot; every uid
    /// must be allocatable (`1..=MAX_ALLOCATABLE_SITE_UID`, below the reserved internal-unit
    /// namespace), be unique among the slots and distinct from every bound city uid. The
    /// allocator reserves these uids globally across the batch; this re-check keeps explicit
    /// bindings fail-closed.
    ///
    /// # Errors
    ///
    /// Returns [`SynthesisError::Binding`] when the slot count differs, a uid is outside the EGB
    /// site-uid range, or a slot uid duplicates another slot or a city uid.
    pub fn bind_great_work_uids(
        &self,
        region: &RegionSource,
        bound: &[&CityBinding],
    ) -> Result<Vec<u32>, SynthesisError> {
        let slots = region
            .map
            .as_ref()
            .map(|map| map.great_works.as_slice())
            .unwrap_or(&[]);
        if self.great_work_uids.len() != slots.len() {
            return Err(SynthesisError::Binding(format!(
                "binding has {} Great Work site uid(s) but region '{}' declares {} slot(s)",
                self.great_work_uids.len(),
                region.name,
                slots.len()
            )));
        }
        let city_uids: BTreeSet<u32> = bound.iter().map(|binding| binding.city_uid).collect();
        let mut seen = BTreeSet::new();
        for (index, &site_uid) in self.great_work_uids.iter().enumerate() {
            let slot = &slots[index];
            if !crate::schema4::is_allocatable_site_uid(site_uid) {
                return Err(SynthesisError::Binding(format!(
                    "Great Work '{}' site uid {} is outside the allocatable EGB site-uid range 1..={} (0x{:08X}..={:08X} is reserved for internal unit uids; region '{}')",
                    slot.id,
                    site_uid,
                    crate::schema4::MAX_ALLOCATABLE_SITE_UID,
                    crate::schema4::INTERNAL_UNIT_UID_BASE,
                    crate::schema4::MAX_SITE_UID,
                    region.name
                )));
            }
            if city_uids.contains(&site_uid) {
                return Err(SynthesisError::Binding(format!(
                    "Great Work '{}' site uid {} collides with a city uid (region '{}'); allocation must reserve slot uids after the region's city uids",
                    slot.id, site_uid, region.name
                )));
            }
            if !seen.insert(site_uid) {
                return Err(SynthesisError::Binding(format!(
                    "Great Work '{}' site uid {} is bound to more than one slot (region '{}')",
                    slot.id, site_uid, region.name
                )));
            }
        }
        Ok(self.great_work_uids.clone())
    }

    /// Deterministic cache-key value for this binding: `cities=<name>:<env>:<uid>;…`, with
    /// `;great_works=<uid>,…` appended only when slots are bound (so no-Great-Works bindings keep
    /// the historical value) and `;region_slot=<slot>` appended only when a region slot is bound
    /// (a slot change moves the reserved internal-unit uid block and must re-synthesize).
    pub fn cache_string(&self) -> String {
        let mut value = String::from("cities=");
        for (index, city) in self.cities.iter().enumerate() {
            if index > 0 {
                value.push(';');
            }
            value.push_str(&format!(
                "{}:{:#010x}:{:#010x}",
                city.city, city.environment, city.city_uid
            ));
        }
        if !self.great_work_uids.is_empty() {
            value.push_str(";great_works=");
            for (index, uid) in self.great_work_uids.iter().enumerate() {
                if index > 0 {
                    value.push(',');
                }
                value.push_str(&format!("{uid:#010x}"));
            }
        }
        if let Some(slot) = self.region_slot {
            value.push_str(&format!(";region_slot={slot}"));
        }
        value
    }
}

/// `region` is the already validated [`RegionSource`] and `mod_id` is the manifest id used for the
/// derived-cache path. Nothing is written to disk and no `.package` is read: region `terrain.png`,
/// `eco.png`, masks, images and locale are read as source files; region/city declarations and
/// EcoGame states are synthesized from the validated metadata, and city F0 is derived from the
/// region terrain at each city's `[map.cities]` position.
///
/// # Errors
///
/// Returns [`SynthesisError`] for a missing required asset (a referenced image or installed game
/// data), an unsafe path/symlink, an invalid mod id, a duplicate planned entry, or an
/// overlay-writer rejection.
pub fn synthesize_region(
    mod_directory: &Path,
    mod_id: &str,
    region: &RegionSource,
) -> Result<SynthesizedRegion, SynthesisError> {
    synthesize_region_with_binding(
        mod_directory,
        mod_id,
        region,
        &SynthesisBinding::defaults_for(region),
    )
}

/// Synthesize `region` with an explicit allocated environment/uid binding (mount path).
///
/// The binding is validated against the region cities and included in the cache key/receipt
/// (`CacheKey::allocation`), so an allocation change re-synthesizes and old receipts mismatch.
pub fn synthesize_region_with_binding(
    mod_directory: &Path,
    mod_id: &str,
    region: &RegionSource,
    binding: &SynthesisBinding,
) -> Result<SynthesizedRegion, SynthesisError> {
    if !is_safe_identifier(mod_id) {
        return Err(SynthesisError::InvalidModId(mod_id.to_string()));
    }
    let plan = plan::plan_region_with_binding(mod_directory, region, binding)?;
    let states = generated_states_from_plan(&plan, region, binding)?;
    let package = plan.package_bytes()?;
    let source_digest = source_tree_digest(mod_directory)?;
    let cache_key =
        CacheKey::for_source_with_allocation(source_digest.clone(), binding.cache_string());
    let manifest = DerivedManifest::from_plan(&plan, &cache_key, &package);
    Ok(SynthesizedRegion {
        package_digest: sha256_hex(&package),
        package_size: package.len() as u64,
        plan,
        states,
        package,
        source_digest,
        cache_key,
        manifest,
    })
}
