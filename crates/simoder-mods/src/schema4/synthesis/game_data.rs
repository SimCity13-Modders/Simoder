#![forbid(unsafe_code)]

//! Runtime extraction of the Caspiar unit templates from installed SimCity game data.
//!
//! The region synthesizer needs twelve unit records from the shipped EP1 Caspiar states as
//! structural templates for Great-Works sites, cluster/pair markers and regional link units. The
//! repository deliberately does **not** ship those EA unit bytes: only the template requirements
//! (family id, variant, source state instance and unit slot) live in source.
//!
//! Package indexing and resource reading are delegated to the shared
//! `simoder_formats::GameDataProvider` (EP1 > DLC > graphics > game > other ranking, bounded
//! file-backed reads, RefPack decompression, no disk writes). This module owns only the
//! region-specific step: looking up the three Caspiar EGB state TGIs in the shared index, inflating
//! the gzip payload, decoding the header + map-table prefix with [`decode_state_prefix`], parsing
//! the leading unit table with [`UnitTable::parse_prefix`], verifying each slot's unit id and
//! copying the required record. No game bytes are written to disk; extracted records stay in
//! process memory.
//!
//! # Source resources
//!
//! All three states live in `SimCityDataEP1.package` under type `08068AED` and Caspiar catalog
//! group `C240A090`:
//!
//! - region state `08068AED:C240A090:7439CB9C` (slots 8, 154, 2, 3, 4, 5, 6, 7, 52);
//! - city states `08068AED:C240A090:031BDB87` (slots 8, 31) and `:031BDB89` (slot 36).
//!
//! [`extract_confluence_city_states`] separately reads the five EP1 bootstrap city states
//! `08068AED:EE6D27AF:<RETAIL_CITY_STATE_INSTANCES[0..5]>` (retail city order 1026..=1030) with
//! their full 33-layer maps, unit table, EcoPathSet and zones; see [`super::ep1_city`]. The shape
//! extraction does not depend on those city states, and Confluence-shaped regions load them
//! through the separate cached [`confluence_city_states`] entry point.
//!
//! Other EP1 region groups reuse the same state instance ids with different world data, so the
//! lookup pins the group; exact-TGI lookup through the shared provider then picks the highest-ranked
//! package containing that TGI.
//!
//! # Shipped-shape state tail sources
//!
//! The city unit table and the city/region zones stock tails consumed by the state-tail writers are
//! built at runtime from three more EP1 `08068AED` states:
//!
//! - `08068AED:EE6D27AF:031BDB89` supplies twelve base unit records (families and slots pinned by
//!   [`CITY_UNIT_BASE_RECORDS`]) that [`super::state_templates`] normalizes into the shipped
//!   14-record city unit table;
//! - `08068AED:DACB5A49:031BDB87` supplies the trailing 19,844-byte city zones stock tail;
//! - `08068AED:DACB5A49:7439CB9C` supplies the trailing 19,844-byte region zones stock tail.
//!
//! [`extract_state_template_sources`] reads all three in one provider open; the stock tails are
//! the last [`ZONES_STOCK_TAIL_BYTES`] bytes of each inflated state. No EA bytes are committed.
//! These source TGIs are low-level EP1 state instances documented here; canonical symbol
//! dictionary v2 maps their type as `type.egb_state` but has no state-template resource category
//! (`RESOURCE_SYMBOLS` is PROP-only), so the group/instance identities stay raw-hex extraction
//! inputs and are read only through the shared provider.
//!
//! # Configuration and failure behaviour
//!
//! The runtime process calls [`configure_game_data_dir`] with `<game_root>/SimCityData` at startup
//! (mirroring the UI game-asset provider). Offline tools and tests can set
//! [`SIMCITY_DATA_DIR_ENV`]. If no directory is configured, the directory has no usable packages,
//! or the three Caspiar state resources are absent, template loading fails closed with
//! [`UnitError::GameDataUnavailable`] / [`UnitError::GameData`] naming the missing resource(s).
//! Regions without authored roads never request templates, so they still synthesize without game
//! data.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use flate2::read::GzDecoder;
use parking_lot::Mutex;
use simoder_core::Tgi;
use simoder_formats::{GameDataError, GameDataProvider};

use super::ep1_city::{CONFLUENCE_CITY_STATE_INSTANCES, Ep1CityState, parse_ep1_city_state};
use super::retail::{RETAIL_CITY_STATE_INSTANCES, RETAIL_REGION_STATE_INSTANCE};
use super::state::{decode_authored_state_prefix, decode_state_prefix};
use super::units::{SparseUnitTable, UnitError, UnitRecord, UnitTable};

/// Environment override for the `SimCityData` directory when no explicit configuration is set.
pub const SIMCITY_DATA_DIR_ENV: &str = "SIMODER_SIMCITY_DATA_DIR";
/// Retail expansion package that normally carries the Caspiar EGB states.
pub const SIMCITY_DATA_PACKAGE_FILE_NAME: &str = "SimCityDataEP1.package";
/// EGB state resource type (`type.egb_state` in the canonical dictionary).
pub const EGB_STATE_RESOURCE_TYPE: u32 = simoder_formats::symbol_dictionary::EGB_STATE_TYPE_ID;
/// Caspiar template-resource catalog group (`0xC240A090`).
///
/// Evidence: the shipped EP1 package stores the Caspiar region state `08068AED:C240A090:7439CB9C`
/// and the Caspiar city states `08068AED:C240A090:031BDB87` / `:031BDB89`; other region groups
/// (e.g. `86E467D5`, `ACA226C2`) reuse the same instance ids with different world data.
pub const CASPIAR_TEMPLATE_CATALOG_GROUP: u32 = 0xC240_A090;
/// Confluence-shape region template catalog group (`EE6D27AF`, 150 records).
///
/// Shipped `08068AED:EE6D27AF:7439CB9C` is the 5-city shared-plot region state: its structural
/// records for the anchor/route/pair/Great-Works families match retail Confluence saves. Its bin
/// bases carry the EP1 keysets (7C69400A 107 keys, pair marker 590 keys, DA9 120 keys); the
/// retail-only 155/641/121-key tables are not present in EP1 and are supplied through the
/// shared-plot derived-cache seam.
pub const CONFLUENCE_SHAPE_TEMPLATE_GROUP: u32 = 0xEE6D_27AF;
/// Gallia-shape region template catalog group (`E7E844BF`, 421 records in 435 slots).
pub const GALLIA_SHAPE_TEMPLATE_GROUP: u32 = 0xE7E8_44BF;
/// Catalog group of the city state that carries the singleton telemetry templates.
pub const SINGLETON_TEMPLATE_CATALOG_GROUP: u32 = 0x984B_977B;
/// Instance of the `984B977B` city state carrying five of the seven singleton families.
pub const SINGLETON_TEMPLATE_INSTANCE: u32 = 0x031B_DB86;
/// The three additional region-shape states loaded by [`extract_region_shape_templates`]:
/// `(catalog group, instance)`.
pub const SHAPE_TEMPLATE_STATES: [(u32, u32); 3] = [
    (
        CONFLUENCE_SHAPE_TEMPLATE_GROUP,
        RETAIL_REGION_STATE_INSTANCE,
    ),
    (GALLIA_SHAPE_TEMPLATE_GROUP, RETAIL_REGION_STATE_INSTANCE),
    (
        SINGLETON_TEMPLATE_CATALOG_GROUP,
        SINGLETON_TEMPLATE_INSTANCE,
    ),
];

/// Catalog group of the shipped EP1 city state that supplies the base records for the city unit
/// table (`08068AED:EE6D27AF:031BDB89`; the Confluence shape catalog group).
pub const CITY_UNIT_TEMPLATE_CATALOG_GROUP: u32 = CONFLUENCE_SHAPE_TEMPLATE_GROUP;
/// Instance of the shipped EP1 city state used as the city unit-table base
/// (`08068AED:EE6D27AF:031BDB89`; also the retail city-state pool entry for the third EP1 city).
pub const CITY_UNIT_TEMPLATE_INSTANCE: u32 = RETAIL_CITY_STATE_INSTANCES[2];
/// Base city unit-table records: `(unit family id, source slot in EE6D27AF:031BDB89)` in shipped
/// table slot order (telemetry, controller, CityBox, map handler, data view, aux south/north,
/// trading hub, road/rail/boat/air portals).
pub const CITY_UNIT_BASE_RECORDS: [(u32, usize); 12] = [
    (0x484E_6E46, 1),
    (0xE970_8DA6, 0),
    (0xEAD3_8A03, 2),
    (0xFDC1_2539, 9),
    (0x9085_E5AC, 37),
    (0xF9CB_4467, 12),
    (0xC557_A5D1, 13),
    (0x4109_A3CD, 26),
    (0xA70F_D2CA, 27),
    (0xA30B_4F58, 28),
    (0xB942_6ECA, 29),
    (0xC069_767C, 30),
];
/// Catalog group of the EP1 states that carry the city/region zones stock tails
/// (`08068AED:DACB5A49:...`).
pub const ZONES_STOCK_CATALOG_GROUP: u32 = 0xDACB_5A49;
/// City state instance carrying the 19,844-byte city zones stock tail
/// (`08068AED:DACB5A49:031BDB87`).
pub const CITY_ZONES_STOCK_INSTANCE: u32 = 0x031B_DB87;
/// Region state instance carrying the 19,844-byte region zones stock tail
/// (`08068AED:DACB5A49:7439CB9C`).
pub const REGION_ZONES_STOCK_INSTANCE: u32 = RETAIL_REGION_STATE_INSTANCE;
/// Byte length of the trailing city/region zones stock tail extracted from a shipped state.
pub const ZONES_STOCK_TAIL_BYTES: usize = 19_844;

/// Required template records: `(unit family id, variant, source EGB state instance, unit slot)`.
///
/// The family ids and variants are the synthesizer's structural contract; the slots and source
/// instances pin which shipped Caspiar unit record supplies each template. The records themselves
/// are read from game data at runtime.
pub const TEMPLATE_RECORDS: [(u32, u32, u32, usize); 12] = [
    (0x0EAA_3965, 0, RETAIL_REGION_STATE_INSTANCE, 8),
    (0xDA9F_C2BA, 0, RETAIL_REGION_STATE_INSTANCE, 154),
    (0xCF25_1A6B, 0, RETAIL_REGION_STATE_INSTANCE, 2),
    (0xCF25_1A6B, 1, RETAIL_REGION_STATE_INSTANCE, 3),
    (0xD804_F93F, 0, RETAIL_REGION_STATE_INSTANCE, 4),
    (0xD804_F93F, 1, RETAIL_REGION_STATE_INSTANCE, 5),
    (0xDD4F_A6FA, 0, RETAIL_REGION_STATE_INSTANCE, 6),
    (0xDD4F_A6FA, 1, RETAIL_REGION_STATE_INSTANCE, 7),
    (0x9822_2E3C, 0, RETAIL_REGION_STATE_INSTANCE, 52),
    (0x3232_4E80, 0, RETAIL_CITY_STATE_INSTANCES[0], 8),
    (0x8C21_4A11, 0, RETAIL_CITY_STATE_INSTANCES[2], 36),
    (0x4109_A3C8, 0, RETAIL_CITY_STATE_INSTANCES[0], 31),
];

/// Maximum raw EGB state size accepted while extracting templates (32 MiB; donor states ~2.4 MiB).
const MAX_TEMPLATE_STATE_BYTES: u64 = 32 * 1024 * 1024;

static GAME_DATA_DIR: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();

/// Process-wide explicit configuration slot, mirroring the UI game-asset provider.
fn game_data_dir_slot() -> &'static Mutex<Option<PathBuf>> {
    GAME_DATA_DIR.get_or_init(|| Mutex::new(None))
}

/// Record the SimCity `SimCityData` directory used for runtime template extraction.
///
/// Mirrors `simoder-d3d9`'s UI game-asset configuration: the runtime calls this once with
/// `<game_root>/SimCityData` before mods are prepared. It only records the path; extraction is
/// lazy on the first road/GW synthesis and cached per effective directory.
pub fn configure_game_data_dir(simcity_data_dir: &Path) {
    *game_data_dir_slot().lock() = Some(simcity_data_dir.to_path_buf());
}

/// Clear the explicit `SimCityData` configuration (offline tools/tests); falls back to
/// [`SIMCITY_DATA_DIR_ENV`] when set.
pub fn clear_game_data_dir() {
    *game_data_dir_slot().lock() = None;
}

/// Effective `SimCityData` directory: explicit configuration, else [`SIMCITY_DATA_DIR_ENV`].
pub fn configured_game_data_dir() -> Option<PathBuf> {
    if let Some(dir) = game_data_dir_slot().lock().clone() {
        return Some(dir);
    }
    std::env::var_os(SIMCITY_DATA_DIR_ENV)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// Build the unavailable-game-data error with configuration guidance.
fn unavailable(detail: impl Into<String>) -> UnitError {
    UnitError::GameDataUnavailable(format!(
        "{}; configure SimCityData with configure_game_data_dir or {SIMCITY_DATA_DIR_ENV}",
        detail.into()
    ))
}

/// Build the malformed/invalid game-data error.
fn invalid(detail: impl Into<String>) -> UnitError {
    UnitError::GameData(detail.into())
}

/// Map a shared-provider open error to the unit-template error taxonomy.
fn open_error(error: GameDataError) -> UnitError {
    match error {
        GameDataError::MissingDirectory { .. }
        | GameDataError::NoPackages { .. }
        | GameDataError::NoReadablePackages { .. } => unavailable(error.to_string()),
        GameDataError::ReadFailed { .. } => invalid(error.to_string()),
    }
}

/// The three distinct EGB state instances required by [`TEMPLATE_RECORDS`].
fn required_instances() -> Vec<u32> {
    let mut instances: Vec<u32> = TEMPLATE_RECORDS
        .iter()
        .map(|&(_, _, instance, _)| instance)
        .collect();
    instances.sort_unstable();
    instances.dedup();
    instances
}

/// Extract the required Caspiar unit-template records from `data_dir` (or the configured
/// directory when `data_dir` is `None`).
///
/// Returns records in [`TEMPLATE_RECORDS`] order.
///
/// # Errors
///
/// - [`UnitError::GameDataUnavailable`] when no directory is configured, it cannot be opened or
///   indexed, it contains no packages, or a required TGI resource is absent;
/// - [`UnitError::GameData`] when a package resource cannot be read/inflated, the EGB prefix or
///   unit table is invalid, a required slot is out of range, or the unit id at that slot differs
///   from the expected family id.
pub fn extract_unit_templates(
    data_dir: Option<&Path>,
) -> Result<Vec<(u32, u32, UnitRecord)>, UnitError> {
    let resolved = match data_dir {
        Some(dir) => Some(dir.to_path_buf()),
        None => configured_game_data_dir(),
    };
    let Some(data_dir) = resolved else {
        return Err(unavailable("no SimCityData directory is configured"));
    };
    let data_dir = data_dir.as_path();
    let provider = GameDataProvider::open_data_dir(data_dir).map_err(open_error)?;
    let required = required_instances();
    let mut payloads: BTreeMap<u32, Vec<u8>> = BTreeMap::new();
    let mut missing = Vec::new();
    for instance in &required {
        let tgi = Tgi {
            type_id: EGB_STATE_RESOURCE_TYPE,
            group: CASPIAR_TEMPLATE_CATALOG_GROUP,
            instance: *instance,
        };
        match provider.try_read_resource(tgi) {
            Ok(Some(payload)) => {
                payloads.insert(*instance, payload);
            }
            Ok(None) => missing.push(tgi.to_string()),
            Err(error) => return Err(invalid(error.to_string())),
        }
    }
    if !missing.is_empty() {
        return Err(unavailable(format!(
            "missing Caspiar EGB state resource(s) {} in '{}' ({} package(s) indexed, {} unreadable)",
            missing.join(", "),
            data_dir.display(),
            provider.package_count(),
            provider.failed_packages().len()
        )));
    }

    let mut tables: BTreeMap<u32, UnitTable> = BTreeMap::new();
    for (&instance, payload) in &payloads {
        let label = format!("EGB state {instance:08X}");
        let raw = gunzip_state(payload, &label)?;
        let (_header, _maps, prefix_len) = decode_state_prefix(&raw)
            .map_err(|error| invalid(format!("{label} header/map prefix is invalid: {error}")))?;
        let (table, _consumed) = UnitTable::parse_prefix(&raw[prefix_len..])
            .map_err(|error| invalid(format!("{label} unit table is invalid: {error}")))?;
        tables.insert(instance, table);
    }
    let mut records = Vec::with_capacity(TEMPLATE_RECORDS.len());
    for &(family, variant, instance, slot) in &TEMPLATE_RECORDS {
        let table = tables.get(&instance).ok_or_else(|| {
            invalid(format!(
                "internal: required EGB state {instance:08X} was not loaded"
            ))
        })?;
        let record = table.units.get(slot).ok_or_else(|| {
            invalid(format!(
                "EGB state {instance:08X} has {} unit(s); required slot {slot} for template 0x{family:08X}/{variant} is missing",
                table.units.len()
            ))
        })?;
        if record.id != family {
            return Err(invalid(format!(
                "EGB state {instance:08X} slot {slot} holds unit 0x{:08X}, expected template family 0x{family:08X} (variant {variant})",
                record.id
            )));
        }
        records.push((family, variant, record.clone()));
    }
    Ok(records)
}

/// Base city-unit records and zones stock tails extracted from installed EP1 states.
#[derive(Debug, Clone, PartialEq)]
pub struct StateTemplateSources {
    /// Base records in [`CITY_UNIT_BASE_RECORDS`] order (families and slots verified).
    pub base_records: Vec<UnitRecord>,
    /// Trailing 19,844-byte city zones stock tail from `DACB5A49:031BDB87`.
    pub city_zones_stock: Vec<u8>,
    /// Trailing 19,844-byte region zones stock tail from `DACB5A49:7439CB9C`.
    pub region_zones_stock: Vec<u8>,
}

/// Inflate one EP1 zones-stock state and return its trailing [`ZONES_STOCK_TAIL_BYTES`] bytes.
fn extract_zones_stock_tail(
    payload: &[u8],
    group: u32,
    instance: u32,
) -> Result<Vec<u8>, UnitError> {
    let label = format!("EGB state {group:08X}:{instance:08X}");
    let raw = gunzip_state(payload, &label)?;
    let (_header, _maps, _prefix_len) = decode_authored_state_prefix(&raw)
        .map_err(|error| invalid(format!("{label} header/map prefix is invalid: {error}")))?;
    if raw.len() < ZONES_STOCK_TAIL_BYTES {
        return Err(invalid(format!(
            "{label} is {} byte(s); expected at least {ZONES_STOCK_TAIL_BYTES} bytes for the zones stock tail",
            raw.len()
        )));
    }
    Ok(raw[raw.len() - ZONES_STOCK_TAIL_BYTES..].to_vec())
}

/// Extract the base city-unit records and the city/region zones stock tails from `data_dir` (or the
/// configured directory when `data_dir` is `None`).
///
/// Reads three EP1 `08068AED` states through the shared [`GameDataProvider`]:
/// `EE6D27AF:031BDB89` (base city unit records), `DACB5A49:031BDB87` (city zones stock tail) and
/// `DACB5A49:7439CB9C` (region zones stock tail). Required slots and families are pinned by
/// [`CITY_UNIT_BASE_RECORDS`]; each stock tail is the last [`ZONES_STOCK_TAIL_BYTES`] bytes of the
/// inflated state.
///
/// # Errors
///
/// - [`UnitError::GameDataUnavailable`] when no directory is configured, it cannot be opened or
///   indexed, it contains no readable packages, or a required TGI resource is absent;
/// - [`UnitError::GameData`] when a resource cannot be read/inflated, the EGB prefix or unit table
///   is invalid, a required base slot is missing/holds another family, or a stock state is shorter
///   than [`ZONES_STOCK_TAIL_BYTES`].
pub fn extract_state_template_sources(
    data_dir: Option<&Path>,
) -> Result<StateTemplateSources, UnitError> {
    let (dir, provider) = open_provider(data_dir)?;
    let base_tgi = Tgi {
        type_id: EGB_STATE_RESOURCE_TYPE,
        group: CITY_UNIT_TEMPLATE_CATALOG_GROUP,
        instance: CITY_UNIT_TEMPLATE_INSTANCE,
    };
    let city_tgi = Tgi {
        type_id: EGB_STATE_RESOURCE_TYPE,
        group: ZONES_STOCK_CATALOG_GROUP,
        instance: CITY_ZONES_STOCK_INSTANCE,
    };
    let region_tgi = Tgi {
        type_id: EGB_STATE_RESOURCE_TYPE,
        group: ZONES_STOCK_CATALOG_GROUP,
        instance: REGION_ZONES_STOCK_INSTANCE,
    };
    let mut missing = Vec::new();
    let mut read = |tgi: Tgi| -> Result<Option<Vec<u8>>, UnitError> {
        match provider.try_read_resource(tgi) {
            Ok(Some(payload)) => Ok(Some(payload)),
            Ok(None) => {
                missing.push(tgi.to_string());
                Ok(None)
            }
            Err(error) => Err(invalid(error.to_string())),
        }
    };
    let base_payload = read(base_tgi)?;
    let city_payload = read(city_tgi)?;
    let region_payload = read(region_tgi)?;
    if !missing.is_empty() {
        return Err(unavailable(format!(
            "missing state-template EGB state resource(s) {} in '{}' ({} package(s) indexed, {} unreadable)",
            missing.join(", "),
            dir.display(),
            provider.package_count(),
            provider.failed_packages().len()
        )));
    }
    let internal_missing =
        || invalid("internal: state-template payload missing after presence check");
    let base_payload = base_payload.ok_or_else(internal_missing)?;
    let city_payload = city_payload.ok_or_else(internal_missing)?;
    let region_payload = region_payload.ok_or_else(internal_missing)?;
    let base_label = format!(
        "EGB state {CITY_UNIT_TEMPLATE_CATALOG_GROUP:08X}:{CITY_UNIT_TEMPLATE_INSTANCE:08X}"
    );
    let base_raw = gunzip_state(&base_payload, &base_label)?;
    let (_header, _maps, prefix_len) =
        decode_authored_state_prefix(&base_raw).map_err(|error| {
            invalid(format!(
                "{base_label} header/map prefix is invalid: {error}"
            ))
        })?;
    let (table, _consumed) = SparseUnitTable::parse_prefix(&base_raw[prefix_len..])
        .map_err(|error| invalid(format!("{base_label} unit table is invalid: {error}")))?;
    let mut base_records = Vec::with_capacity(CITY_UNIT_BASE_RECORDS.len());
    for &(family, slot) in &CITY_UNIT_BASE_RECORDS {
        let index = table.slot_index(slot as u32).ok_or_else(|| {
            invalid(format!(
                "{base_label} has {} unit(s) in {} declared slot(s); required slot {slot} for base family 0x{family:08X} is missing",
                table.table.units.len(),
                table.slots.len()
            ))
        })?;
        let record = &table.table.units[index];
        if record.id != family {
            return Err(invalid(format!(
                "{base_label} slot {slot} holds unit 0x{:08X}, expected base family 0x{family:08X}",
                record.id
            )));
        }
        base_records.push(record.clone());
    }
    let city_zones_stock = extract_zones_stock_tail(
        &city_payload,
        ZONES_STOCK_CATALOG_GROUP,
        CITY_ZONES_STOCK_INSTANCE,
    )?;
    let region_zones_stock = extract_zones_stock_tail(
        &region_payload,
        ZONES_STOCK_CATALOG_GROUP,
        REGION_ZONES_STOCK_INSTANCE,
    )?;
    Ok(StateTemplateSources {
        base_records,
        city_zones_stock,
        region_zones_stock,
    })
}

/// Parsed unit tables of the three region-shape template states.
#[derive(Debug, Clone, PartialEq)]
pub struct RegionShapeTemplateStates {
    /// Confluence-shape region template (`EE6D27AF:7439CB9C`; 150 records in 150 slots).
    pub confluence: SparseUnitTable,
    /// Gallia-shape region template (`E7E844BF:7439CB9C`; 421 records in 435 slots).
    pub gallia: SparseUnitTable,
    /// Singleton telemetry city state (`984B977B:031BDB86`; 288 records in 288 slots).
    pub singletons: SparseUnitTable,
}

/// Resolve `data_dir` (or the configured directory) or fail with the unavailable error.
fn resolve_data_dir(data_dir: Option<&Path>) -> Result<PathBuf, UnitError> {
    match data_dir {
        Some(dir) => Ok(dir.to_path_buf()),
        None => configured_game_data_dir()
            .ok_or_else(|| unavailable("no SimCityData directory is configured")),
    }
}

/// Resolve and open the shared game-data provider once.
fn open_provider(data_dir: Option<&Path>) -> Result<(PathBuf, GameDataProvider), UnitError> {
    let dir = resolve_data_dir(data_dir)?;
    let provider = GameDataProvider::open_data_dir(&dir).map_err(open_error)?;
    Ok((dir, provider))
}

/// Load and parse the three region-shape template states from an open provider.
fn load_shape_states(
    provider: &GameDataProvider,
    data_dir: &Path,
) -> Result<RegionShapeTemplateStates, UnitError> {
    let mut tables = Vec::with_capacity(SHAPE_TEMPLATE_STATES.len());
    let mut missing = Vec::new();
    for &(group, instance) in &SHAPE_TEMPLATE_STATES {
        let tgi = Tgi {
            type_id: EGB_STATE_RESOURCE_TYPE,
            group,
            instance,
        };
        match provider.try_read_resource(tgi) {
            Ok(Some(payload)) => {
                let label = format!("EGB state {group:08X}:{instance:08X}");
                let raw = gunzip_state(&payload, &label)?;
                // Retail shape states (the 984B977B city state in particular) carry 65535 map
                // sentinels, so the authored ceiling is required just to locate the unit table.
                let (_header, _maps, prefix_len) =
                    decode_authored_state_prefix(&raw).map_err(|error| {
                        invalid(format!("{label} header/map prefix is invalid: {error}"))
                    })?;
                let (table, _consumed) = SparseUnitTable::parse_prefix(&raw[prefix_len..])
                    .map_err(|error| invalid(format!("{label} unit table is invalid: {error}")))?;
                tables.push(table);
            }
            Ok(None) => missing.push(tgi.to_string()),
            Err(error) => return Err(invalid(error.to_string())),
        }
    }
    if !missing.is_empty() {
        return Err(unavailable(format!(
            "missing region-shape EGB state resource(s) {} in '{}' ({} package(s) indexed, {} unreadable)",
            missing.join(", "),
            data_dir.display(),
            provider.package_count(),
            provider.failed_packages().len()
        )));
    }
    let mut states = tables.into_iter();
    let confluence = states.next().expect("three shape states loaded");
    let gallia = states.next().expect("three shape states loaded");
    let singletons = states.next().expect("three shape states loaded");
    Ok(RegionShapeTemplateStates {
        confluence,
        gallia,
        singletons,
    })
}

/// Load and parse the five EP1 Confluence bootstrap city states from an open provider.
fn load_confluence_city_states(
    provider: &GameDataProvider,
    data_dir: &Path,
) -> Result<Vec<Ep1CityState>, UnitError> {
    let mut city_states = Vec::with_capacity(CONFLUENCE_CITY_STATE_INSTANCES.len());
    let mut missing = Vec::new();
    for instance in CONFLUENCE_CITY_STATE_INSTANCES {
        let tgi = Tgi {
            type_id: EGB_STATE_RESOURCE_TYPE,
            group: CONFLUENCE_SHAPE_TEMPLATE_GROUP,
            instance,
        };
        match provider.try_read_resource(tgi) {
            Ok(Some(payload)) => {
                let label =
                    format!("EGB city state {CONFLUENCE_SHAPE_TEMPLATE_GROUP:08X}:{instance:08X}");
                let raw = gunzip_state(&payload, &label)?;
                let state = parse_ep1_city_state(instance, &raw).map_err(|error| {
                    invalid(format!(
                        "{label} is not a Confluence bootstrap city state: {error}"
                    ))
                })?;
                city_states.push(state);
            }
            Ok(None) => missing.push(tgi.to_string()),
            Err(error) => return Err(invalid(error.to_string())),
        }
    }
    if !missing.is_empty() {
        return Err(unavailable(format!(
            "missing Confluence bootstrap city EGB state resource(s) {} in '{}' ({} package(s) indexed, {} unreadable)",
            missing.join(", "),
            data_dir.display(),
            provider.package_count(),
            provider.failed_packages().len()
        )));
    }
    Ok(city_states)
}

/// Extract the three region-shape template states from `data_dir` (or the configured directory
/// when `data_dir` is `None`).
///
/// Loads `08068AED:EE6D27AF:7439CB9C` (Confluence shape), `08068AED:E7E844BF:7439CB9C` (Gallia
/// shape) and `08068AED:984B977B:031BDB86` (singleton telemetry records) through the shared
/// [`GameDataProvider`] and parses each leading unit table with
/// [`SparseUnitTable::parse_prefix`]. The five Confluence bootstrap city states are extracted
/// separately by [`extract_confluence_city_states`] (or together with the shape states by
/// [`extract_confluence_templates`]) so non-Confluence shared-plot regions do not parse them.
/// The existing twelve-record Caspiar extraction ([`extract_unit_templates`]) is independent and
/// unchanged.
///
/// # Errors
///
/// - [`UnitError::GameDataUnavailable`] when no directory is configured, cannot be indexed or a
///   required shape state TGI is absent;
/// - [`UnitError::GameData`] when a shape state cannot be read/inflated or its header/map
///   prefix/unit table is invalid.
pub fn extract_region_shape_templates(
    data_dir: Option<&Path>,
) -> Result<RegionShapeTemplateStates, UnitError> {
    let (dir, provider) = open_provider(data_dir)?;
    load_shape_states(&provider, &dir)
}

/// Lazily extracted region-shape template states, cached per effective `SimCityData` directory.
///
/// The cache key includes the configured directory path so tests/tools that switch directories
/// re-extract; failed extraction is never cached.
///
/// # Errors
///
/// Returns the errors documented on [`extract_region_shape_templates`].
/// Cache entry for the shape template states keyed by effective `SimCityData` directory.
type ShapeTemplateCache = (Option<PathBuf>, Arc<RegionShapeTemplateStates>);
/// Cache entry for the Confluence bootstrap city states keyed by effective `SimCityData` directory.
type ConfluenceCityCache = (Option<PathBuf>, Arc<Vec<Ep1CityState>>);
/// Cache entry for the combined shape + city template extraction.
type ConfluenceTemplateCache = (
    Option<PathBuf>,
    Arc<RegionShapeTemplateStates>,
    Arc<Vec<Ep1CityState>>,
);

/// Return the cached region-shape template states for the configured `SimCityData` directory.
///
/// The cache is keyed by effective data directory; failed extraction is never cached.
///
/// # Errors
///
/// Returns the errors documented on [`extract_region_shape_templates`].
pub fn region_shape_templates() -> Result<Arc<RegionShapeTemplateStates>, UnitError> {
    static SHAPE_TEMPLATES: OnceLock<Mutex<Option<ShapeTemplateCache>>> = OnceLock::new();
    let data_dir = configured_game_data_dir();
    let mut guard = SHAPE_TEMPLATES.get_or_init(|| Mutex::new(None)).lock();
    if let Some((cached_dir, cached)) = guard.as_ref()
        && *cached_dir == data_dir
    {
        return Ok(Arc::clone(cached));
    }
    let states = Arc::new(extract_region_shape_templates(data_dir.as_deref())?);
    *guard = Some((data_dir, Arc::clone(&states)));
    Ok(states)
}

/// Extract the five EP1 Confluence bootstrap city states from `data_dir` (or the configured
/// directory when `data_dir` is `None`).
///
/// Loads `08068AED:EE6D27AF:<CONFLUENCE_CITY_STATE_INSTANCES[0..5]>` (retail city order
/// 1026..=1030) through the shared [`GameDataProvider`] and parses each with
/// [`parse_ep1_city_state`]. Called only for Confluence-shaped regions so non-Confluence
/// shared-plot regions do not depend on the EP1 city states.
///
/// # Errors
///
/// - [`UnitError::GameDataUnavailable`] when no directory is configured, it cannot be opened or a
///   required city-state TGI is absent;
/// - [`UnitError::GameData`] when a city state cannot be read/inflated or disagrees with the
///   pinned Confluence bootstrap contract.
pub fn extract_confluence_city_states(
    data_dir: Option<&Path>,
) -> Result<Vec<Ep1CityState>, UnitError> {
    let (dir, provider) = open_provider(data_dir)?;
    load_confluence_city_states(&provider, &dir)
}

/// Extract the three shape states and the five Confluence bootstrap city states in one provider
/// open (used by the Confluence plan path).
///
/// # Errors
///
/// Returns the errors documented on [`extract_region_shape_templates`] and
/// [`extract_confluence_city_states`].
pub fn extract_confluence_templates(
    data_dir: Option<&Path>,
) -> Result<(RegionShapeTemplateStates, Vec<Ep1CityState>), UnitError> {
    let (dir, provider) = open_provider(data_dir)?;
    let shapes = load_shape_states(&provider, &dir)?;
    let city_states = load_confluence_city_states(&provider, &dir)?;
    Ok((shapes, city_states))
}

/// Lazily extracted Confluence bootstrap city states, cached per effective `SimCityData` directory.
///
/// The cache key includes the configured directory path so tests/tools that switch directories
/// re-extract; failed extraction is never cached.
///
/// # Errors
///
/// Returns the errors documented on [`extract_confluence_city_states`].
pub fn confluence_city_states() -> Result<Arc<Vec<Ep1CityState>>, UnitError> {
    static CITY_STATES: OnceLock<Mutex<Option<ConfluenceCityCache>>> = OnceLock::new();
    let data_dir = configured_game_data_dir();
    let mut guard = CITY_STATES.get_or_init(|| Mutex::new(None)).lock();
    if let Some((cached_dir, cached)) = guard.as_ref()
        && *cached_dir == data_dir
    {
        return Ok(Arc::clone(cached));
    }
    let states = Arc::new(extract_confluence_city_states(data_dir.as_deref())?);
    *guard = Some((data_dir, Arc::clone(&states)));
    Ok(states)
}

/// Lazily extracted shape states and Confluence bootstrap city states from one provider open,
/// cached per effective `SimCityData` directory.
///
/// This is the Confluence plan entry point: it avoids opening the package index twice for the
/// shape anchors and the city states, while non-Confluence shared-plot regions keep using
/// [`region_shape_templates`] and never parse the city states.
///
/// # Errors
///
/// Returns the errors documented on [`extract_confluence_templates`].
pub fn confluence_templates()
-> Result<(Arc<RegionShapeTemplateStates>, Arc<Vec<Ep1CityState>>), UnitError> {
    static TEMPLATES: OnceLock<Mutex<Option<ConfluenceTemplateCache>>> = OnceLock::new();
    let data_dir = configured_game_data_dir();
    let mut guard = TEMPLATES.get_or_init(|| Mutex::new(None)).lock();
    if let Some((cached_dir, shapes, cities)) = guard.as_ref()
        && *cached_dir == data_dir
    {
        return Ok((Arc::clone(shapes), Arc::clone(cities)));
    }
    let (shapes, cities) = extract_confluence_templates(data_dir.as_deref())?;
    let shapes = Arc::new(shapes);
    let cities = Arc::new(cities);
    *guard = Some((data_dir, Arc::clone(&shapes), Arc::clone(&cities)));
    Ok((shapes, cities))
}

/// Inflate one gzip-compressed EGB state resource with a hard output bound.
fn gunzip_state(payload: &[u8], label: &str) -> Result<Vec<u8>, UnitError> {
    let mut decoder = GzDecoder::new(payload);
    let mut raw = Vec::new();
    decoder
        .by_ref()
        .take(MAX_TEMPLATE_STATE_BYTES + 1)
        .read_to_end(&mut raw)
        .map_err(|error| {
            invalid(format!(
                "{label} is not a gzip-compressed EGB state: {error}"
            ))
        })?;
    if raw.len() as u64 > MAX_TEMPLATE_STATE_BYTES {
        return Err(invalid(format!(
            "{label} expands beyond {MAX_TEMPLATE_STATE_BYTES} bytes"
        )));
    }
    Ok(raw)
}
