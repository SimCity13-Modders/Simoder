#![forbid(unsafe_code)]
#![warn(missing_docs)]

//! Unified SimCity asset and configuration format layer built atop `Simoder-OpenSCP` and `crates.io` codecs.

pub mod config;
pub mod game_data;
pub mod mod_settings;
pub mod persist;
pub mod prop_value;
pub mod region_city_state;
pub mod region_environment;
pub mod region_profile;
pub mod region_state;
pub mod renderer_config;
pub mod symbol_dictionary;
pub mod toon;

use simoder_core::{Tgi, fnv1_name_hash};

pub use config::{
    AutomationConfig, CONFIG_TOON_FILE_NAME, DEFAULT_LOCALE_TAG, DEFAULT_MODS_DIR,
    DEFAULT_PROMPT_TIMEOUT_SECONDS, DeveloperConsoleConfig, LoaderConfig,
    MAX_CONSOLE_MUTE_FIELD_BYTES, MAX_CONSOLE_MUTE_RULES, MAX_PROMPT_TIMEOUT_SECONDS,
    MIN_PROMPT_TIMEOUT_SECONDS, default_config_text, load_or_create_config,
};
pub use dbpf;
pub use dbpf::{
    CachedPackage, ERZ_BINARY_RULE_TYPE, ERZ_TEXT_RULE_TYPE, ErzError, ErzSummary, IndexEntry,
    MemoryPackage, MemoryParseError, MemoryParseLimits, MemoryReadError, OverlayEntry, Package,
    ResourceId, erz_parse_summary, refpack_decompress, refpack_stream_header,
    write_uncompressed_overlay,
};
pub use game_data::{
    GameDataError, GameDataProvider, IGNORED_PACKAGE_DIRS, MAX_PACKAGE_INDEX_ENTRIES,
    MAX_RESOURCE_DECOMPRESSED_BYTES, MAX_RESOURCE_STORED_BYTES, PACKAGE_SCAN_MAX_DEPTH,
    PACKAGE_SUFFIX, package_rank, package_sort_key,
};
pub use mod_settings::{
    MOD_SETTINGS_DIR_NAME, MOD_SETTINGS_FILE_NAME, MOD_SETTINGS_MAX_BYTES, MOD_SETTINGS_MAX_DEPTH,
    MOD_SETTINGS_MAX_KEYS, MOD_SETTINGS_MAX_KEYS_CEILING, MOD_SETTINGS_MAX_KEYS_ENV,
    MOD_SETTINGS_MAX_MOD_ID_BYTES, ModSettingsError, ModSettingsFieldKind, ModSettingsFieldSpec,
    ModSettingsLimits, ModSettingsLoadResult, ModSettingsObject, ModSettingsSchema,
    load_mod_settings, mod_settings_file_path, mod_settings_limits, patch_mod_settings,
    reset_mod_settings, save_mod_settings, validate_mod_settings_id, validate_settings_object,
    validate_settings_object_with_limits,
};
pub use persist::{
    load_strict_text, load_strict_toon, reject_reparse_or_symlink, write_atomic,
    write_atomic_in_dir, write_atomic_noclobber,
};
pub use prop_value::{
    BuildingInstanceSnapshot, BuildingRef, MAX_PROP_ARRAY_ITEMS, MAX_PROP_SCOPE_BUILDING_REF_BYTES,
    MAX_PROP_STRING_BYTES, PROP_ARRAY_ITEMS_ENV, PROP_STRING_BYTES_ENV, PropApplyStatus,
    PropEntryInspection, PropErrorCode, PropObservation, PropResourceInspection, PropScope,
    PropValue, PropValueDto, PropValueLimits, parse_building_ref, parse_prop_kind,
    prop_type_kind_name, prop_value_limits,
};
pub use region_profile::{
    AUTHORED_RASTER_METERS_PER_PIXEL, BALANCED_LAYER_RT_SIDE, CityDimensionProfile,
    DECAL_LAYER_DENSITY_DIVISOR, DECAL_RT_CAP_ENV, GRASS_LAYER_DENSITY_DIVISOR, LayerResolutions,
    LayerVariant, LayerVariantSource, MAX_CUSTOM_CITY_SIDE_METERS, MAX_DECAL_RT_SIDE,
    MAX_LAYER_RT_SIDE, MIN_DECAL_RT_SIDE, MINIMAL_LAYER_RT_SIDE, RASTER_POLICY_VERSION,
    RETAIL_F0_RASTER_SIDE, RETAIL_GRASS_RT_SIDE, RETAIL_ROAD_RT_SIDE,
    RETAIL_TERRAIN_HEIGHT_RT_SIDE, ROAD_LAYER_DENSITY_DIVISOR, RasterFamily, RasterResolution,
    RasterResolutionError, RasterResolutions, RegionProfileError,
    TERRAIN_HEIGHT_RT_METERS_PER_PIXEL, VANILLA_CITY_SIDE_METERS, ZONING_CHUNK_WIDTH_METERS,
    configured_decal_rt_cap, decal_rt_cap_from, default_layer_variant_for_side,
};
pub use renderer_config::{
    DEFAULT_AUTO_FOG_END_PERCENT, DEFAULT_AUTO_FOG_START_PERCENT,
    DEFAULT_CONTROL_MAP_METERS_PER_PIXEL, FogMode, MAX_CHUNKS_PER_FRAME_BUDGET,
    MAX_CONTROL_MAP_METERS_PER_PIXEL, MAX_CONTROL_MAP_SIDE, MAX_FOG_END_PERCENT,
    MAX_FOG_START_PERCENT, MAX_NEAR_RING_CHUNKS, MAX_RENDER_DISTANCE_CHUNKS, MAX_VRAM_BUDGET_MIB,
    MIN_CHUNKS_PER_FRAME_BUDGET, MIN_CONTROL_MAP_METERS_PER_PIXEL, MIN_FOG_END_PERCENT,
    MIN_FOG_START_PERCENT, MIN_NEAR_RING_CHUNKS, MIN_RENDER_DISTANCE_CHUNKS, MIN_VRAM_BUDGET_MIB,
    RENDERER_CHUNK_SIZE_METERS, RendererConfig, RendererPreset, ResolvedRendererConfig,
};
pub use rw4;
pub use rw4::{FileType as Rw4FileType, Rw4File};
pub use sc_format;
pub use sc_format::{Format, probe};
pub use sc_properties;
pub use sc_properties::{
    Key, Kind, PROPERTY_RESOURCE_TYPE, PropType, Property, PropertyFile, Text, Value,
    debug_tools::{DebugToolPatch, build_debug_tools_overlay},
    inherit::flatten_parent_inheritance,
    locale::{
        LOCALE_RESOURCE_TYPE, Locale, LocaleItem, parse_locale_items, parse_string_table,
        serialize_locale_items,
    },
};
pub use toon::{
    DecodeOptions, TOON_MAX_FILE_BYTES, ToonError, ToonNumber, ToonValue, UTF8_BOM, load_toon_file,
    load_toon_file_typed, parse_toon, parse_toon_typed, toon_from_str, toon_from_str_with_options,
    toon_to_string,
};

/// Errors returned by Simoder asset and configuration codecs.
#[derive(Debug, thiserror::Error)]
pub enum FormatError {
    /// Failure reading a DBPF container or decoding RefPack streams.
    #[error("dbpf read error: {0}")]
    Dbpf(#[from] dbpf::Error),
    /// Failure admitting a caller-owned in-memory DBPF container (input size or index budget).
    #[error("dbpf memory parse error: {0}")]
    DbpfMemory(#[from] dbpf::MemoryParseError),
    /// Failure writing a DBPF overlay package.
    #[error("dbpf write error: {0}")]
    DbpfWriter(#[from] dbpf::WriterError),
    /// Failure decoding a compiled ERZ/ER2 rule library.
    #[error("erz decode error: {0}")]
    Erz(#[from] ErzError),
    /// Failure decoding or encoding a `0x00B1B104` property list.
    #[error("property decode error: {0}")]
    Property(#[from] sc_properties::Error),
    /// Failure parsing TOML loader configuration.
    #[error("loader config parse error: {0}")]
    ConfigParse(#[from] toml::de::Error),
    /// Failure decoding or validating TOON configuration/manifest input via [`serde_toon`].
    #[error("toon parse error: {0}")]
    Toon(#[from] ToonError),
    /// Semantic validation failure for loader configuration fields or file limits.
    #[error("loader config validation error: {0}")]
    ConfigValidation(String),
    /// Filesystem I/O failure while loading or atomically saving configuration files.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

/// Derive a collision-free custom locale table instance ID for a mod outside the vanilla `Locale/` directory.
///
/// Computes `fnv1_name_hash("<mod_id>/strings")` so mod localization packages mounted in `SimCityData/`
/// do not collide with base-game `0x0A98EAF0` tables (`0x6C969DEE`, `0x50AA0BEA`, `0x4B54417A`).
pub fn mod_locale_table_id(mod_id: &str) -> u32 {
    fnv1_name_hash(&format!("{mod_id}/strings"))
}

/// Build a deterministic DBPF v3 overlay package without package-info metadata.
///
/// Omits `0x00B1B104` package-info records in group `0x40404000` so retail `SP::AddPackageIfValid`
/// bypasses RSA signature enforcement cleanly.
pub fn build_resource_overlay(entries: &[(Tgi, Vec<u8>)]) -> Result<Vec<u8>, FormatError> {
    let overlay_entries: Vec<OverlayEntry> = entries
        .iter()
        .map(|(tgi, data)| OverlayEntry::new(*tgi, data.clone()))
        .collect();
    Ok(write_uncompressed_overlay(&overlay_entries)?)
}
