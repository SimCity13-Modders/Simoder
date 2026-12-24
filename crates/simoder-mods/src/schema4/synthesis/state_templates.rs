#![forbid(unsafe_code)]

//! Runtime-built shipped-shape EGB state blocks (city unit table and zones stock tails).
//!
//! The Schema 4 state-tail writers consume three blocks that match the shipped EP1 city/region
//! states byte-for-byte:
//!
//! | block | bytes | provenance |
//! | --- | --- | --- |
//! | city unit table (`units=14`, `max_slots=14`, version `13`) | 16,220 | 12 base records extracted from installed `08068AED:EE6D27AF:031BDB89`, normalized to the shipped city layout; two `0x22DD0345` edge markers generated from geometry |
//! | city zones stock tail | 19,844 | last 19,844 bytes of installed `08068AED:DACB5A49:031BDB87` |
//! | region zones stock tail | 19,844 | last 19,844 bytes of installed `08068AED:DACB5A49:7439CB9C` |
//!
//! No EA unit or state-tail bytes are embedded in the repository: only source TGIs, base slots,
//! family ids, layout geometry/transform constants and SHA-256 anchors live in source. Extraction
//! uses the shared [`GameDataProvider`](simoder_formats::GameDataProvider) through
//! [`super::game_data::extract_state_template_sources`] and is cached process-wide per configured
//! `SimCityData` directory; missing packages/resources fail closed with
//! [`UnitError::GameDataUnavailable`], malformed sources with [`UnitError::GameData`].
//!
//! The source TGIs/families are low-level retail IDs documented with EP1 provenance in
//! [`super::game_data`]; this module is not a mod-facing symbol surface. Canonical symbol
//! dictionary v2 maps the EGB type as `type.egb_state` (`0x08068AED`) and names the region-prop
//! resources, but it has no state-template resource category (`RESOURCE_SYMBOLS` is PROP-only),
//! so the three EP1 state-template TGIs remain documented raw-hex extraction inputs.
//!
//! # Normalization
//!
//! The shipped city table is an 8 km city table: the base records from `EE6D27AF:031BDB89` supply
//! graphics words, control words and bin tables, while slot order, uids, transform presence flags,
//! positions/rotations, normalized map UV, the site-uid bins of the CityBox/trading records and the
//! connection lists are fixed donor-layout constants below. The two edge markers are generated
//! from the same layout constants (no base record is needed).

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use parking_lot::Mutex;

use super::game_data::{
    CITY_UNIT_BASE_RECORDS, ZONES_STOCK_TAIL_BYTES, configured_game_data_dir,
    extract_state_template_sources,
};
use super::units::{
    CITY_UNIT_MAP_HALF, IDENTITY_ROTATION, UNIT_FLAG_POSITION, UNIT_FLAG_RESERVED8,
    UNIT_FLAG_ROTATION, UnitError, UnitRecord, UnitTable, map_xy,
};

/// Raw byte length of the shipped city unit-table block.
pub const CITY_UNITS_RAW_BYTES: usize = 16_220;
/// Raw byte length of the city zones stock tail.
pub const CITY_ZONES_STOCK_RAW_BYTES: usize = ZONES_STOCK_TAIL_BYTES;
/// Raw byte length of the region zones stock tail.
pub const REGION_ZONES_STOCK_RAW_BYTES: usize = ZONES_STOCK_TAIL_BYTES;
/// SHA-256 of the shipped city unit-table block.
pub const CITY_UNITS_RAW_SHA256: &str =
    "a73b942ea2c180b525420cca60212b35a8fda8731b67e6962ea8f030dcf6baea";
/// SHA-256 of the city zones stock tail.
pub const CITY_ZONES_STOCK_RAW_SHA256: &str =
    "caab199d576e1a51783c9f06ac443fa9a5074cf13afb6ed86562d343af50996c";
/// SHA-256 of the region zones stock tail.
pub const REGION_ZONES_STOCK_RAW_SHA256: &str =
    "8faac666f67f4ae0cb2e16c2b5872c93d75b5a911bcf734c76a653b2c5ab33f4";

/// Shipped city telemetry unit position (city-local metres at the 8 km extent).
pub const TELEMETRY_POSITION: [f32; 3] = [0.0, 0.0, 0.0];
/// Shipped city CityBox unit position (city-local metres at the 8 km extent).
pub const CITY_BOX_POSITION: [f32; 3] = [0.0, 0.0, -846.0];
/// Shipped city map-handler unit position (city-local metres at the 8 km extent).
pub const MAP_HANDLER_POSITION: [f32; 3] = [0.0, 0.0, -200.0];
/// Shipped city data-view unit position (city-local metres at the 8 km extent).
pub const DATA_VIEW_POSITION: [f32; 3] = [1600.0, -1856.0, -846.0];
/// Shipped city south auxiliary-node position (city-local metres at the 8 km extent).
pub const AUX_SOUTH_POSITION: [f32; 3] = [0.0, -4000.0, -55.3];
/// Shipped city north auxiliary-node position (city-local metres at the 8 km extent).
pub const AUX_NORTH_POSITION: [f32; 3] = [0.0, 4000.0, -55.3];
/// Shipped city trading-hub position (city-local metres at the 8 km extent).
pub const TRADING_POSITION: [f32; 3] = [2048.0, 0.0, 244.7];
/// Shipped city road-portal position (city-local metres at the 8 km extent).
pub const ROAD_PORTAL_POSITION: [f32; 3] = [2048.0, -4032.0, -846.0];
/// Shipped city rail-portal position (city-local metres at the 8 km extent).
pub const RAIL_PORTAL_POSITION: [f32; 3] = [2112.0, -4032.0, -846.0];
/// Shipped city boat-portal position (city-local metres at the 8 km extent).
pub const BOAT_PORTAL_POSITION: [f32; 3] = [-1024.0, 0.0, -863.0];
/// Shipped city air-portal position (city-local metres at the 8 km extent).
pub const AIR_PORTAL_POSITION: [f32; 3] = [2048.0, 3800.0, -155.3];
/// Shipped city south edge-marker position (city-local metres at the 8 km extent).
pub const EDGE_SOUTH_POSITION: [f32; 3] = [2048.0, -4096.0, -846.0];
/// Shipped city north edge-marker position (city-local metres at the 8 km extent).
pub const EDGE_NORTH_POSITION: [f32; 3] = [2048.0, 4096.0, -846.0];

/// Shipped trading-hub rotation (city-local, row-major 3x3).
pub const TRADING_ROTATION: [f32; 9] = [
    -0.9945811, 0.10396318, 0.0, 0.0, 0.0, 1.0, 0.1039632, 0.9945812, -0.0,
];
/// Shipped road-portal rotation (city-local, row-major 3x3).
pub const ROAD_PORTAL_ROTATION: [f32; 9] = [
    -0.9999804,
    0.0062663103,
    0.0,
    -0.0062663103,
    -0.9999804,
    -0.0,
    0.0,
    0.0,
    1.0,
];
/// Shipped rail-portal rotation (city-local, row-major 3x3).
pub const RAIL_PORTAL_ROTATION: [f32; 9] = [
    -0.0004773299,
    -0.9999999,
    0.0,
    0.9999999,
    -0.0004773299,
    -0.0,
    0.0,
    0.0,
    1.0,
];
/// Shipped boat-portal rotation (city-local, row-major 3x3).
pub const BOAT_PORTAL_ROTATION: [f32; 9] = [
    -0.37906528,
    0.92536986,
    0.0,
    -0.92536986,
    -0.37906528,
    -0.0,
    0.0,
    0.0,
    1.0,
];
/// Shipped south edge-marker rotation (`-I` in XY; outward-facing south border).
const EDGE_SOUTH_ROTATION: [f32; 9] = [-1.0, -0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 1.0];
/// Shipped north edge-marker rotation (identity; outward-facing north border).
const EDGE_NORTH_ROTATION: [f32; 9] = [1.0, -0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];

/// Shipped city edge-marker unit family (`0x22DD0345`).
pub const EDGE_MARKER_UNIT_ID: u32 = 0x22DD_0345;

/// Per-slot shipped-table layout for the twelve base-extracted records.
struct BaseRecordSpec {
    /// Bin count the shipped table's record carries (the base record must match so the generated
    /// block stays the pinned 16,220-byte layout).
    expected_bins: usize,
    /// Transform presence flags written for the slot.
    flags: u16,
    /// City-local position in metres at the 8 km extent.
    position: [f32; 3],
    /// City-local row-major 3x3 rotation.
    rotation: [f32; 9],
    /// Connection slots in the 14-record table.
    connections: &'static [u32],
    /// Site-uid bin value written over the base bin when the shipped slot carries one.
    site_uid_bin: Option<u32>,
}

/// Shipped-table layout in [`CITY_UNIT_BASE_RECORDS`] order (telemetry, controller, CityBox,
/// map handler, data view, aux south/north, trading hub, road/rail/boat/air portals).
const BASE_RECORD_SPECS: [BaseRecordSpec; 12] = [
    BaseRecordSpec {
        expected_bins: 0,
        flags: UNIT_FLAG_RESERVED8 | UNIT_FLAG_POSITION,
        position: TELEMETRY_POSITION,
        rotation: IDENTITY_ROTATION,
        connections: &[],
        site_uid_bin: None,
    },
    BaseRecordSpec {
        expected_bins: 0,
        flags: UNIT_FLAG_RESERVED8,
        position: [0.0, 0.0, 0.0],
        rotation: IDENTITY_ROTATION,
        connections: &[],
        site_uid_bin: None,
    },
    BaseRecordSpec {
        expected_bins: 2,
        flags: UNIT_FLAG_RESERVED8 | UNIT_FLAG_ROTATION | UNIT_FLAG_POSITION,
        position: CITY_BOX_POSITION,
        rotation: IDENTITY_ROTATION,
        connections: &[],
        site_uid_bin: Some(1026),
    },
    BaseRecordSpec {
        expected_bins: 118,
        flags: UNIT_FLAG_RESERVED8 | UNIT_FLAG_ROTATION | UNIT_FLAG_POSITION,
        position: MAP_HANDLER_POSITION,
        rotation: IDENTITY_ROTATION,
        connections: &[],
        site_uid_bin: None,
    },
    BaseRecordSpec {
        expected_bins: 0,
        flags: UNIT_FLAG_RESERVED8 | UNIT_FLAG_ROTATION | UNIT_FLAG_POSITION,
        position: DATA_VIEW_POSITION,
        rotation: IDENTITY_ROTATION,
        connections: &[],
        site_uid_bin: None,
    },
    BaseRecordSpec {
        expected_bins: 0,
        flags: UNIT_FLAG_RESERVED8 | UNIT_FLAG_ROTATION | UNIT_FLAG_POSITION,
        position: AUX_SOUTH_POSITION,
        rotation: IDENTITY_ROTATION,
        connections: &[],
        site_uid_bin: None,
    },
    BaseRecordSpec {
        expected_bins: 3,
        flags: UNIT_FLAG_RESERVED8 | UNIT_FLAG_ROTATION | UNIT_FLAG_POSITION,
        position: AUX_NORTH_POSITION,
        rotation: IDENTITY_ROTATION,
        connections: &[],
        site_uid_bin: None,
    },
    BaseRecordSpec {
        expected_bins: 937,
        flags: UNIT_FLAG_RESERVED8 | UNIT_FLAG_ROTATION | UNIT_FLAG_POSITION,
        position: TRADING_POSITION,
        rotation: TRADING_ROTATION,
        connections: &[8, 9, 10, 11],
        site_uid_bin: Some(1027),
    },
    BaseRecordSpec {
        expected_bins: 452,
        flags: UNIT_FLAG_RESERVED8 | UNIT_FLAG_ROTATION | UNIT_FLAG_POSITION,
        position: ROAD_PORTAL_POSITION,
        rotation: ROAD_PORTAL_ROTATION,
        connections: &[7],
        site_uid_bin: None,
    },
    BaseRecordSpec {
        expected_bins: 151,
        flags: UNIT_FLAG_RESERVED8 | UNIT_FLAG_ROTATION | UNIT_FLAG_POSITION,
        position: RAIL_PORTAL_POSITION,
        rotation: RAIL_PORTAL_ROTATION,
        connections: &[7],
        site_uid_bin: None,
    },
    BaseRecordSpec {
        expected_bins: 189,
        flags: UNIT_FLAG_RESERVED8 | UNIT_FLAG_ROTATION | UNIT_FLAG_POSITION,
        position: BOAT_PORTAL_POSITION,
        rotation: BOAT_PORTAL_ROTATION,
        connections: &[7],
        site_uid_bin: None,
    },
    BaseRecordSpec {
        expected_bins: 2,
        flags: UNIT_FLAG_RESERVED8 | UNIT_FLAG_ROTATION | UNIT_FLAG_POSITION,
        position: AIR_PORTAL_POSITION,
        rotation: IDENTITY_ROTATION,
        connections: &[7],
        site_uid_bin: None,
    },
];

/// Runtime-extracted shipped-shape state tail blocks.
#[derive(Debug, Clone, PartialEq)]
pub struct StateTemplateBlocks {
    /// 16,220-byte city unit table (`units=14`, `max_slots=14`, version `13`).
    pub city_units_raw: Vec<u8>,
    /// 19,844-byte city zones stock tail.
    pub city_zones_stock: Vec<u8>,
    /// 19,844-byte region zones stock tail.
    pub region_zones_stock: Vec<u8>,
}

/// Shipped city unit uid for table `slot`: telemetry at slot 0 is `1025`; slots `1..=13` are
/// consecutive from `1050`.
fn donor_unit_uid(slot: usize) -> u32 {
    if slot == 0 { 1025 } else { 1049 + slot as u32 }
}

/// Build one generated edge-marker record at `position` with `rotation`.
fn edge_marker(uid: u32, position: [f32; 3], rotation: [f32; 9]) -> UnitRecord {
    let [map_x, map_y] = map_xy(position, CITY_UNIT_MAP_HALF);
    UnitRecord {
        id: EDGE_MARKER_UNIT_ID,
        uid,
        graphics_group: 0,
        graphics_state: 0,
        map_x,
        map_y,
        flags: UNIT_FLAG_RESERVED8 | UNIT_FLAG_ROTATION | UNIT_FLAG_POSITION,
        scale: 1.0,
        rotation,
        position,
        control16: [0, 0, 0xFFFF_FFFF, 0],
        bins: Vec::new(),
        connections: Vec::new(),
    }
}

/// Normalize the extracted base records into the shipped 14-record city unit table bytes.
fn build_city_units_raw(base_records: &[UnitRecord]) -> Result<Vec<u8>, UnitError> {
    if base_records.len() != CITY_UNIT_BASE_RECORDS.len() {
        return Err(UnitError::GameData(format!(
            "expected {} state-template base records, got {}",
            CITY_UNIT_BASE_RECORDS.len(),
            base_records.len()
        )));
    }
    let mut units = Vec::with_capacity(14);
    for (slot, ((&(family, source_slot), base), spec)) in CITY_UNIT_BASE_RECORDS
        .iter()
        .zip(base_records)
        .zip(&BASE_RECORD_SPECS)
        .enumerate()
    {
        if base.id != family {
            return Err(UnitError::GameData(format!(
                "state-template base slot {source_slot} holds unit 0x{:08X}, expected 0x{family:08X}",
                base.id
            )));
        }
        if base.bins.len() != spec.expected_bins {
            return Err(UnitError::GameData(format!(
                "state-template base unit 0x{family:08X} (source slot {source_slot}) has {} bins; the shipped city unit table layout requires {}",
                base.bins.len(),
                spec.expected_bins
            )));
        }
        let [map_x, map_y] = map_xy(spec.position, CITY_UNIT_MAP_HALF);
        let mut record = UnitRecord {
            id: family,
            uid: donor_unit_uid(slot),
            graphics_group: base.graphics_group,
            graphics_state: base.graphics_state,
            map_x,
            map_y,
            flags: spec.flags,
            scale: 1.0,
            rotation: spec.rotation,
            position: spec.position,
            control16: base.control16,
            bins: base.bins.clone(),
            connections: spec.connections.to_vec(),
        };
        if let Some(site_uid) = spec.site_uid_bin {
            record.set_site_uid(site_uid).map_err(|error| {
                UnitError::GameData(format!(
                    "state-template base unit 0x{family:08X} site-uid bin: {error}"
                ))
            })?;
        }
        units.push(record);
    }
    units.push(edge_marker(1061, EDGE_SOUTH_POSITION, EDGE_SOUTH_ROTATION));
    units.push(edge_marker(1062, EDGE_NORTH_POSITION, EDGE_NORTH_ROTATION));
    let table = UnitTable::from_units(units).map_err(|error| {
        UnitError::GameData(format!("generated city unit table is invalid: {error}"))
    })?;
    let raw = table.encode();
    if raw.len() != CITY_UNITS_RAW_BYTES {
        return Err(UnitError::GameData(format!(
            "generated city unit table is {} bytes; the shipped layout is {CITY_UNITS_RAW_BYTES} bytes",
            raw.len()
        )));
    }
    Ok(raw)
}

/// Extract and normalize the shipped-shape state tail blocks from `data_dir` (or the configured
/// directory when `data_dir` is `None`).
///
/// The three source states are read through the shared `super::game_data` extraction; the base
/// records are normalized into the shipped city unit table (see the module documentation).
///
/// # Errors
///
/// Returns the errors of [`super::game_data::extract_state_template_sources`], plus
/// [`UnitError::GameData`] when a base record's family/bin layout disagrees with the shipped
/// table layout or the generated unit table is invalid.
pub fn extract_state_template_blocks(
    data_dir: Option<&Path>,
) -> Result<StateTemplateBlocks, UnitError> {
    let sources = extract_state_template_sources(data_dir)?;
    let city_units_raw = build_city_units_raw(&sources.base_records)?;
    Ok(StateTemplateBlocks {
        city_units_raw,
        city_zones_stock: sources.city_zones_stock,
        region_zones_stock: sources.region_zones_stock,
    })
}

/// Process-wide cache of the runtime state tail blocks, keyed by effective `SimCityData` directory.
type StateTemplateCache = (Option<PathBuf>, Arc<StateTemplateBlocks>);

/// Lazily extracted state tail blocks, cached per effective `SimCityData` directory.
///
/// The cache key includes the configured directory path so tests/tools that switch directories
/// re-extract; failed extraction is never cached.
fn state_template_blocks() -> Result<Arc<StateTemplateBlocks>, UnitError> {
    static BLOCKS: OnceLock<Mutex<Option<StateTemplateCache>>> = OnceLock::new();
    let data_dir = configured_game_data_dir();
    let mut guard = BLOCKS.get_or_init(|| Mutex::new(None)).lock();
    if let Some((cached_dir, cached)) = guard.as_ref()
        && *cached_dir == data_dir
    {
        return Ok(Arc::clone(cached));
    }
    let blocks = Arc::new(extract_state_template_blocks(data_dir.as_deref())?);
    *guard = Some((data_dir, Arc::clone(&blocks)));
    Ok(blocks)
}

/// Shipped-shape 14-record city unit table bytes (`16,220` bytes).
///
/// The records are generated from the installed `EE6D27AF:031BDB89` base records using the fixed
/// shipped city geometry/layout; the same bytes as the former embedded donor block. Extraction is
/// lazy and cached process-wide per configured `SimCityData` directory.
///
/// # Errors
///
/// Returns [`UnitError::GameDataUnavailable`] when no usable `SimCityData` directory/required TGI
/// is available, or [`UnitError::GameData`] when the source state or generated table is invalid.
pub fn donor_city_units_raw() -> Result<Vec<u8>, UnitError> {
    Ok(state_template_blocks()?.city_units_raw.clone())
}

/// City zones stock tail (`19,844` bytes) extracted from installed `DACB5A49:031BDB87`.
///
/// # Errors
///
/// Returns the same game-data errors as [`donor_city_units_raw`].
pub fn donor_city_zones_stock() -> Result<Vec<u8>, UnitError> {
    Ok(state_template_blocks()?.city_zones_stock.clone())
}

/// Region zones stock tail (`19,844` bytes) extracted from installed `DACB5A49:7439CB9C`.
///
/// # Errors
///
/// Returns the same game-data errors as [`donor_city_units_raw`].
pub fn donor_region_zones_stock() -> Result<Vec<u8>, UnitError> {
    Ok(state_template_blocks()?.region_zones_stock.clone())
}
