#![forbid(unsafe_code)]

//! Region-group property payloads + Schema 4 identity patch builder.
//!
//! The shipped region package carries sixteen `00B1B104` region-group properties plus one city
//! environment property. Fifteen of the region properties are neutral authoring props (terrain,
//! EcoMap brush/heightmap descriptors, water-table/tessendorf/grass layers, the region descriptor
//! `51E7A18D` and the two 341-entry Vector2 maps); the sixteenth is the region environment prop
//! (`494F8678`). The two 341-entry maps are the only large ones: `6E741C4C` is the F0 water-bounds
//! table (`0xC7394CF1` per-tile `[min, max]` normalized by `u16::MAX`) and `59504252` is the
//! forest map min/max table (`0xEFE654C7`; all zeros on the CapeTrinity source).
//!
//! The repository ships **no** EA property payloads. The fourteen data-backed neutral props are
//! extracted at runtime from the installed `SimCity_RegionTerrain0.package` through the shared
//! [`GameDataProvider`] (`00B1B104:0xC2A9C48F:<instance>`): each resource is parsed with the shared
//! property decoder, the four instance-scoped array fields (`0x02A907B5`, `0x02A907B6`,
//! `0x03A23F97`, `0x03DD8E5A`) are emptied, and the result is re-encoded with the shared canonical
//! property encoder. The water-bounds map (`6E741C4C`) needs no game data: it is rebuilt from the
//! authored `4096²` field when one is supplied, otherwise the flat-5696 table
//! (`341 × [5696/65535, 5696/65535]`) is generated. Extraction is cached process-wide per effective
//! `SimCityData` directory and fails closed (naming the missing TGIs/package) when the data is
//! absent; there is no embedded fallback.
//!
//! [`try_patched_region_props`] rebuilds the fifteen payloads for a Schema 4 identity:
//!
//! - the **region descriptor** `51E7A18D` gets `0x4EE97F5B = region_numeric_id` (String8) and
//!   `0x5E3D16DF = side meters` (Int32); every other field is identity-independent neutral data;
//! - the **water-bounds** map `6E741C4C` is recomputed from the authored `4096²` field when one is
//!   supplied (`f0_pyramid` tiles, mip0 first, `min/65535`..`max/65535` per tile); without an
//!   authored field the generated flat-5696 table is emitted;
//! - every other neutral payload is re-encoded unchanged (all its keys are instance-only
//!   `type=0, group=0` references; no un-neutralized region identity leaks);
//! - key groups, if any, remap to the derived identity groups (`0x6BEC5DFF → region_group`,
//!   `0xE11F2425 → city_environment_group`, `0xA53A3CF6 → city_list_group`,
//!   `0x77FA899E → catalog_group`).
//!
//! [`region_environment_payload`] and [`city_environment_payload`] build the two `494F8678`
//! environment props: `environment`/`false`/descriptor-key for the region, and
//! city-index/descriptor-key for each city. The city-index field `0x1B53D525` is the 0-based
//! position of the city in canonical city-list order (retail Confluence carries `0..4`); native
//! `cTerrainGfx` setup (RVA `0x007F0B40`) reads it as the city's terrain map index, so a constant
//! `0` made every city render city 0's F0 terrain. Both reference the region descriptor
//! `{instance: 51E7A18D, type: 00B1B104, group: region_group}`.
//!
//! For the shipped identity (`OpenSCPHalfCoast` / `openscp_halfcoast` / `1840525230`, side 8192,
//! city env `0xE11F2425`) the builders reproduce all seventeen shipped payloads byte-for-byte from
//! real installed game data (`tests/schema4_structural.rs`, gated on `using_real_game_data()`).
//! The remaining two shipped entries are the framework-owned UI registry JS overrides
//! (`67771F5C:40464200:*`), which are not region entries.
//!
//! # Canonical symbols
//!
//! Canonical symbol dictionary v2 owns every verified identity this module emits: the fourteen
//! extracted source resources (`prop.resource.cape_trinity.*`, group `CAPE_TRINITY_REGION_GROUP` =
//! retail CapeTrinity), the environment/descriptor/water-bounds resource instances, the four
//! cleared brush arrays and their companion `prop.region_brush.*` selectors,
//! `prop.region.water_bounds`/`prop.region.forest_map_min_max`, `prop.city_environment.value`, the
//! environment key fields, and the descriptor
//! `prop.region.numeric_id`/`prop.region.visible_size`/`prop.region.height_half_range`/
//! `prop.region.sea_level`/`prop.region.full_extent` hashes. The constants below project the
//! dictionary tables rather than restating raw hex; unverified inner hashes (for example
//! `D2F669EC` and the unnamed tuning fields of `2FFD7EED`/`FD3D2ED9`) stay unmapped rather than
//! being guessed.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use parking_lot::Mutex;
use simoder_core::Tgi;
use simoder_formats::sc_properties::PropertyEncoding;
use simoder_formats::{
    GameDataError, GameDataProvider, Key, Kind, PROPERTY_RESOURCE_TYPE, PropType, Property,
    PropertyFile, Value,
};
use thiserror::Error;

use super::retail::RetailTemplate;
use super::tiles::{F0_TILE_BYTES, PYRAMID_LEVELS, SHARED_TILE_GRID, TILES_PER_REGION, f0_pyramid};

/// Installed neutral region-property group (`0xC2A9C48F`).
///
/// `SimCity_RegionTerrain0.package` carries the fifteen region-group `00B1B104` properties under
/// each region group; `0xC2A9C48F` is the neutral group whose payloads, after the four
/// instance-scoped array fields are emptied, reproduce the shipped neutral payloads byte-for-byte.
pub const REGION_PROP_GROUP: u32 = simoder_formats::symbol_dictionary::CAPE_TRINITY_REGION_GROUP;
/// Region-property instances whose neutral payloads are read from installed game data (the
/// fifteen region-group props except the generated water-bounds map [`WATER_BOUNDS_INSTANCE`]).
///
/// Sorted by instance; [`region_prop_instances`] adds the water-bounds instance to this set.
pub const REGION_PROP_GAME_DATA_INSTANCES: [u32; 14] =
    simoder_formats::symbol_dictionary::CAPE_TRINITY_PROP_INSTANCES;

/// Shipped region env prop instance (`494F8678`).
pub const ENV_PROP_INSTANCE: u32 = simoder_formats::symbol_dictionary::ENVIRONMENT_PROP_INSTANCE;
/// Shipped city env prop instance (`494F8678`; same property shape as the region env prop).
pub const CITY_ENVIRONMENT_PROP_INSTANCE: u32 =
    simoder_formats::symbol_dictionary::ENVIRONMENT_PROP_INSTANCE;
/// City environment record field: 0-based city index used as the city terrain map index
/// (`0x1B53D525`, Int32).
///
/// Native `cTerrainGfx` setup (RVA `0x007F0B40`) reads this property from the active city
/// environment record into `+0x27988` and uses it to select the city's terrain map. Retail
/// Confluence's five city environment records carry `0..4` in city-list order
/// (`D41AC555` `0`, `FCF2DBF8` `1`, `C300CFF7` `2`, `E3C8409A` `3`, `86942BD0` `4`); a constant
/// `0` made every custom city show city 0's F0 tile.
pub const CITY_ENVIRONMENT_INDEX_HASH: u32 =
    simoder_formats::symbol_dictionary::CITY_ENVIRONMENT_INDEX_PROPERTY_ID;
/// Region descriptor instance (`51E7A18D`, 528 B shipped).
pub const REGION_DESCRIPTOR_INSTANCE: u32 =
    simoder_formats::symbol_dictionary::REGION_DESCRIPTOR_PROP_INSTANCE;
/// Water-bounds map instance (`6E741C4C`, 2,748 B shipped).
pub const WATER_BOUNDS_INSTANCE: u32 =
    simoder_formats::symbol_dictionary::WATER_BOUNDS_PROP_INSTANCE;
/// Water-bounds property hash (`0xC7394CF1`, 341 × Vector2).
pub const WATER_BOUNDS_HASH: u32 =
    simoder_formats::symbol_dictionary::REGION_WATER_BOUNDS_PROPERTY_ID;
/// Region descriptor field: region numeric id (String8).
pub const DESCRIPTOR_REGION_ID_HASH: u32 =
    simoder_formats::symbol_dictionary::REGION_NUMERIC_ID_PROPERTY_ID;
/// Region descriptor field: visible size in meters (Int32).
pub const DESCRIPTOR_VISIBLE_SIZE_HASH: u32 =
    simoder_formats::symbol_dictionary::REGION_VISIBLE_SIZE_PROPERTY_ID;

/// Instance-scoped array fields in the installed region props that are emptied to neutralize
/// them: `prop.region_brush.effect_keys` (Key array), `prop.region_brush.effect_transforms`
/// (Transform array), `prop.region_brush.effect_time` and `prop.region_brush.effect_intensity`
/// (Float arrays). The installed package stores per-region values here; the shipped neutral
/// payloads carry empty arrays.
const NEUTRAL_CLEARED_ARRAY_HASHES: [u32; 4] =
    simoder_formats::symbol_dictionary::REGION_BRUSH_CLEARED_ARRAY_PROPERTY_IDS;

/// Flat F0 water-bounds word used when the region supplies no authored terrain field (5696 of
/// 65535 on every tile, matching the shipped flat-5696 region field).
const FLAT_WATER_BOUNDS_WORD: u16 = 5696;

/// Shipped identity groups used to remap neutral key groups to the derived Schema 4 groups.
const SHIPPED_REGION_GROUP: u32 = 0x6BEC_5DFF;
const SHIPPED_CITY_GROUP: u32 = 0xE11F_2425;
const SHIPPED_CITY_LIST_GROUP: u32 = 0xA53A_3CF6;
const SHIPPED_CATALOG_GROUP: u32 = 0x77FA_899E;

/// Why neutral region props could not be built from installed game data.
#[derive(Debug, Error)]
pub enum RegionPropError {
    /// No usable `SimCityData` directory or a required region-property TGI is absent.
    #[error("region property data unavailable: {0}")]
    Unavailable(String),
    /// An indexed package resource could not be read or decompressed.
    #[error("region property game-data read failed: {0}")]
    GameData(String),
    /// A resource payload does not match the neutral region-property contract.
    #[error("region property {instance:08X} in game data is invalid: {message}")]
    Malformed {
        /// Property instance whose payload was rejected.
        instance: u32,
        /// Why the payload was rejected.
        message: String,
    },
}

fn scalar(hash: u32, prop_type: PropType, value: Value) -> Property {
    Property {
        hash,
        prop_type,
        kind: Kind::Scalar(value),
        encoding: PropertyEncoding::default(),
    }
}

/// String8 scalar with the shipped `0x800D` flags (0x8000 valid bit + low marker bits; the string
/// itself is length-prefixed like any String8 scalar). Reproduces the shipped environment props.
fn string8_scalar(hash: u32, value: &str) -> Property {
    Property {
        hash,
        prop_type: PropType::String8,
        kind: Kind::Scalar(Value::String8(value.to_string())),
        encoding: PropertyEncoding {
            flags: 0x800D,
            array_item_size: None,
        },
    }
}

fn encode(values: Vec<Property>) -> Vec<u8> {
    let count = values.len() as u32;
    PropertyFile {
        values,
        claimed_count: count,
    }
    .encode_canonical()
    .expect("region property values are canonical")
}

fn set_scalar(
    properties: &mut [Property],
    instance: u32,
    hash: u32,
    value: Value,
) -> Result<(), RegionPropError> {
    let property = properties
        .iter_mut()
        .find(|property| property.hash == hash)
        .ok_or_else(|| RegionPropError::Malformed {
            instance,
            message: format!("descriptor is missing field {hash:08X}"),
        })?;
    property.kind = Kind::Scalar(value);
    Ok(())
}

fn remap_key_groups(properties: &mut [Property], retail: &RetailTemplate<'_>) {
    let groups = [
        (SHIPPED_REGION_GROUP, retail.region_group()),
        (SHIPPED_CITY_GROUP, retail.city_environment_group()),
        (SHIPPED_CITY_LIST_GROUP, retail.city_list_group()),
        (SHIPPED_CATALOG_GROUP, retail.catalog_group()),
    ];
    for property in properties {
        let values: &mut [Value] = match &mut property.kind {
            Kind::Scalar(value) => std::slice::from_mut(value),
            Kind::Array(values) => values,
            Kind::Empty => continue,
        };
        for value in values {
            if let Value::Key(key) = value
                && let Some((_, target)) = groups.iter().find(|(source, _)| *source == key.group)
            {
                key.group = *target;
            }
        }
    }
}

/// Region-group property instances emitted by [`try_patched_region_props`] (sorted): the fourteen
/// game-data-backed neutral props plus the generated water-bounds map.
pub fn region_prop_instances() -> Vec<u32> {
    let mut instances = REGION_PROP_GAME_DATA_INSTANCES.to_vec();
    instances.push(WATER_BOUNDS_INSTANCE);
    instances.sort_unstable();
    instances
}

/// Recompute the F0 water-bounds Vector2 table (`0xC7394CF1`) from an authored `4096²` field.
///
/// Order follows `cTerrainSVT::MipXYToIndex` (OpenSCP `water_bounds::from_f0`): finest mip first
/// (mip 0 = 16×16 mip0 tiles, down to 1 root tile), row-major inside each mip; each entry is
/// `[min / u16::MAX, max / u16::MAX]` over the encoded tile's words.
pub fn water_bounds_payload(field: &[u16]) -> Vec<u8> {
    let pyramid = f0_pyramid(field).expect("authored region field encodes into F0 tiles");
    let tiles: std::collections::BTreeMap<u32, &super::tiles::F0Tile> = pyramid
        .tiles
        .iter()
        .map(|tile| (tile.instance, tile))
        .collect();
    let mut bounds = Vec::with_capacity(TILES_PER_REGION);
    for mip in 0..PYRAMID_LEVELS {
        let side = SHARED_TILE_GRID.len() >> mip;
        for row in &SHARED_TILE_GRID[..side] {
            for &tile_id in &row[..side] {
                let instance = tile_id ^ mip as u32;
                let tile = tiles.get(&instance).expect("pyramid tile present");
                debug_assert_eq!(tile.bytes.len(), F0_TILE_BYTES);
                let (mut min, mut max) = (u16::MAX, u16::MIN);
                for word in tile.payload_words() {
                    min = min.min(word);
                    max = max.max(word);
                }
                bounds.push(Value::Vector2([
                    f32::from(min) / f32::from(u16::MAX),
                    f32::from(max) / f32::from(u16::MAX),
                ]));
            }
        }
    }
    encode(vec![Property {
        hash: WATER_BOUNDS_HASH,
        prop_type: PropType::Vector2,
        kind: Kind::Array(bounds),
        encoding: PropertyEncoding {
            flags: 0,
            array_item_size: Some(8),
        },
    }])
}

/// Generate the flat-5696 water-bounds Vector2 table emitted when the region supplies no authored
/// terrain field: `341 × [5696/65535, 5696/65535]`, byte-identical to the shipped flat-5696 map.
fn flat_water_bounds_payload() -> Vec<u8> {
    let value = f32::from(FLAT_WATER_BOUNDS_WORD) / f32::from(u16::MAX);
    let bounds = vec![Value::Vector2([value, value]); TILES_PER_REGION];
    encode(vec![Property {
        hash: WATER_BOUNDS_HASH,
        prop_type: PropType::Vector2,
        kind: Kind::Array(bounds),
        encoding: PropertyEncoding {
            flags: 0,
            array_item_size: Some(8),
        },
    }])
}

/// Map a shared-provider open error into the region-property error taxonomy.
fn open_error(error: GameDataError) -> RegionPropError {
    match error {
        GameDataError::MissingDirectory { .. }
        | GameDataError::NoPackages { .. }
        | GameDataError::NoReadablePackages { .. } => {
            RegionPropError::Unavailable(error.to_string())
        }
        GameDataError::ReadFailed { .. } => RegionPropError::GameData(error.to_string()),
    }
}

/// Empty the instance-scoped array fields of one installed region property and re-encode it as
/// the neutral payload.
fn neutralize_region_prop(instance: u32, payload: &[u8]) -> Result<Vec<u8>, RegionPropError> {
    let malformed = |message: String| RegionPropError::Malformed { instance, message };
    let mut properties = PropertyFile::parse(payload)
        .map_err(|error| malformed(format!("property parse failed: {error}")))?;
    if properties.values.len() as u32 != properties.claimed_count {
        return Err(malformed(format!(
            "header claims {} entries but {} were parsed",
            properties.claimed_count,
            properties.values.len()
        )));
    }
    for property in &mut properties.values {
        if !NEUTRAL_CLEARED_ARRAY_HASHES.contains(&property.hash) {
            continue;
        }
        match &mut property.kind {
            Kind::Array(values) => values.clear(),
            _ => {
                return Err(malformed(format!(
                    "field {:08X} is not an array; cannot neutralize",
                    property.hash
                )));
            }
        }
    }
    properties.claimed_count = properties.values.len() as u32;
    properties
        .encode_canonical()
        .map_err(|error| malformed(format!("canonical encode failed: {error}")))
}

/// Extract and neutralize the fourteen game-data-backed region props from `data_dir` (or the
/// configured `SimCityData` directory when `data_dir` is `None`).
///
/// Returns `(instance, canonical payload)` sorted by instance.
///
/// # Errors
///
/// - [`RegionPropError::Unavailable`] when no directory is configured, the directory cannot be
///   opened/indexed, or a required `00B1B104:0xC2A9C48F:<instance>` resource is absent (the
///   message names every missing TGI and the package directory);
/// - [`RegionPropError::GameData`] when an indexed resource cannot be read;
/// - [`RegionPropError::Malformed`] when a payload cannot be parsed, has a mismatched entry count,
///   stores one of the neutralized fields as a non-array, or cannot be canonically encoded.
fn extract_neutral_region_props(
    data_dir: Option<&Path>,
) -> Result<Vec<(u32, Vec<u8>)>, RegionPropError> {
    let Some(data_dir) = data_dir else {
        return Err(RegionPropError::Unavailable(format!(
            "no SimCityData directory is configured; configure SimCityData with configure_game_data_dir or {}",
            super::game_data::SIMCITY_DATA_DIR_ENV
        )));
    };
    let provider = GameDataProvider::open_data_dir(data_dir).map_err(open_error)?;
    let mut records = Vec::with_capacity(REGION_PROP_GAME_DATA_INSTANCES.len());
    let mut missing = Vec::new();
    for instance in REGION_PROP_GAME_DATA_INSTANCES {
        let tgi = Tgi {
            type_id: PROPERTY_RESOURCE_TYPE,
            group: REGION_PROP_GROUP,
            instance,
        };
        match provider.try_read_resource(tgi) {
            Ok(Some(payload)) => {
                records.push((instance, neutralize_region_prop(instance, &payload)?));
            }
            Ok(None) => missing.push(tgi.to_string()),
            Err(error) => return Err(RegionPropError::GameData(error.to_string())),
        }
    }
    if !missing.is_empty() {
        return Err(RegionPropError::Unavailable(format!(
            "missing region property resource(s) {} in '{}' ({} package(s) indexed, {} unreadable)",
            missing.join(", "),
            data_dir.display(),
            provider.package_count(),
            provider.failed_packages().len()
        )));
    }
    records.sort_by_key(|(instance, _)| *instance);
    Ok(records)
}

/// Cache entry for the neutral region props keyed by effective `SimCityData` directory.
type RegionPropRecords = Vec<(u32, Vec<u8>)>;
type RegionPropCache = (Option<PathBuf>, Arc<RegionPropRecords>);

/// Lazily extracted neutral region props, cached per effective `SimCityData` directory.
///
/// Returns `(instance, canonical payload)` for the fourteen game-data-backed instances in
/// [`REGION_PROP_GAME_DATA_INSTANCES`] order (sorted by instance). The cache key includes the
/// configured directory path so tests/tools that switch directories re-extract; failed
/// extraction is never cached.
///
/// # Cache staleness
///
/// The cache key is the configured `SimCityData` directory path only, not the package contents:
/// replacing package files in place under the same path serves the previously extracted payloads
/// until the process restarts or [`super::game_data::configure_game_data_dir`] changes the
/// directory. Changing the configured directory (or clearing it) re-extracts on the next call.
///
/// # Errors
///
/// Returns the errors documented on `extract_neutral_region_props`.
pub fn neutral_region_props() -> Result<Arc<RegionPropRecords>, RegionPropError> {
    static NEUTRAL_REGION_PROPS: OnceLock<Mutex<Option<RegionPropCache>>> = OnceLock::new();
    let data_dir = super::game_data::configured_game_data_dir();
    let mut guard = NEUTRAL_REGION_PROPS.get_or_init(|| Mutex::new(None)).lock();
    if let Some((cached_dir, cached)) = guard.as_ref()
        && *cached_dir == data_dir
    {
        return Ok(Arc::clone(cached));
    }
    let props = Arc::new(extract_neutral_region_props(data_dir.as_deref())?);
    *guard = Some((data_dir, Arc::clone(&props)));
    Ok(props)
}

/// Build the fifteen region property payloads for a Schema 4 identity, failing closed when the
/// installed neutral region properties are unavailable.
///
/// Returns `(instance, payload)` sorted by instance. `side_meters` patches the descriptor's
/// visible size; `field` (when an authored `terrain.raster` exists) rebuilds the water-bounds map,
/// otherwise the generated flat-5696 table is emitted.
///
/// # Errors
///
/// Returns [`RegionPropError`] when the installed game data lacks the required region-property
/// resources or exposes a malformed payload.
pub fn try_patched_region_props(
    retail: &RetailTemplate<'_>,
    side_meters: u32,
    field: Option<&[u16]>,
) -> Result<Vec<(u32, Vec<u8>)>, RegionPropError> {
    let neutral = neutral_region_props()?;
    let mut out = Vec::with_capacity(neutral.len() + 1);
    for &(instance, ref payload) in neutral.iter() {
        let mut properties =
            PropertyFile::parse(payload).map_err(|error| RegionPropError::Malformed {
                instance,
                message: format!("neutral property parse failed: {error}"),
            })?;
        remap_key_groups(&mut properties.values, retail);
        if instance == REGION_DESCRIPTOR_INSTANCE {
            set_scalar(
                &mut properties.values,
                instance,
                DESCRIPTOR_REGION_ID_HASH,
                Value::String8(retail.region_numeric_id().to_string()),
            )?;
            set_scalar(
                &mut properties.values,
                instance,
                DESCRIPTOR_VISIBLE_SIZE_HASH,
                Value::Int32(side_meters as i32),
            )?;
        }
        properties.claimed_count = properties.values.len() as u32;
        let encoded =
            properties
                .encode_canonical()
                .map_err(|error| RegionPropError::Malformed {
                    instance,
                    message: format!("patched property canonical encode failed: {error}"),
                })?;
        out.push((instance, encoded));
    }
    out.push((
        WATER_BOUNDS_INSTANCE,
        match field {
            Some(field) => water_bounds_payload(field),
            None => flat_water_bounds_payload(),
        },
    ));
    out.sort_by_key(|(instance, _)| *instance);
    Ok(out)
}

/// Build the region environment prop (`00B1B104:<region_group>:494F8678`, 56 B shipped).
///
/// Fields: `00B2CCCA` `"environment"`, `0E276F5D` `false`, `C1949C4D` → region descriptor key.
pub fn region_environment_payload(retail: &RetailTemplate<'_>) -> Vec<u8> {
    encode(vec![
        string8_scalar(
            simoder_formats::symbol_dictionary::REGION_ENVIRONMENT_NAME_PROPERTY_ID,
            "environment",
        ),
        scalar(
            simoder_formats::symbol_dictionary::REGION_ENVIRONMENT_REGION_FLAG_PROPERTY_ID,
            PropType::Bool,
            Value::Bool(false),
        ),
        scalar(
            simoder_formats::symbol_dictionary::ENVIRONMENT_DESCRIPTOR_KEY_PROPERTY_ID,
            PropType::Key,
            Value::Key(Key {
                instance: REGION_DESCRIPTOR_INSTANCE,
                // Shipped region-env key: type 0 (instance + group only).
                type_id: 0,
                group: retail.region_group(),
            }),
        ),
    ])
}

/// Build one city environment prop (`00B1B104:<city_group>:494F8678`, 36 B shipped).
///
/// `city_index` is the city's 0-based position in canonical city-list order (retail Confluence
/// carries `0..4`). Fields: `1B53D525` `city_index`, `C1949C4D` → region descriptor key.
///
/// # Panics
///
/// Panics if `city_index` exceeds `i32::MAX`; the retail city-state pool supports at most 16
/// cities, so a valid region never reaches this bound.
pub fn city_environment_payload(retail: &RetailTemplate<'_>, city_index: usize) -> Vec<u8> {
    let city_index = i32::try_from(city_index).expect("city index fits in Int32");
    encode(vec![
        scalar(
            CITY_ENVIRONMENT_INDEX_HASH,
            PropType::Int32,
            Value::Int32(city_index),
        ),
        scalar(
            simoder_formats::symbol_dictionary::ENVIRONMENT_DESCRIPTOR_KEY_PROPERTY_ID,
            PropType::Key,
            Value::Key(Key {
                instance: REGION_DESCRIPTOR_INSTANCE,
                type_id: simoder_formats::symbol_dictionary::PROP_TYPE_ID,
                group: retail.region_group(),
            }),
        ),
    ])
}
