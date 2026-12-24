#![forbid(unsafe_code)]

//! Swarm wind-arrow bounds expansion (`EA5118B0:40804300..40804302:622B9CD7`).
//!
//! The retail Swarm wind-arrow collections carry fixed `[-1024, +1024]` metre bounds for their
//! distribution and map resources, matching the retail `2048 m` city. A custom city wider than
//! `2048 m` needs the same collections expanded to `±side_meters / 2` or wind arrows only cover the
//! central retail-sized square. [`expand_swarm_wind_bounds`] performs the length-preserving
//! rewrite of one decompressed `0xEA5118B0` collection and re-validates the result with
//! [`sc_properties::swarm::SwarmCollection::parse`]; [`build_swarm_wind_raw_resources`] reads the
//! three stock retail TGIs once per game root from `SimCityData/SimCity_App.package` (decompressing
//! with [`dbpf::refpack_decompress`] when needed), caches the last `(game_root, side_meters)`
//! expansion, and returns the expanded runtime raw resources.
//!
//! This is a resource lane only: it injects no hooks and patches no executable code. The
//! REA-verified candidates `0x008173F2`/`0x00817525` (`cGraphicsCityBoxBoundary` vertical
//! Z-min `-1024`), `0x00833D89`/`0x00833D9E` (`cRadialVisualization` vertical Z-bounds `±1024`) and
//! `0x0081A11A` (`cSimpleAnims` `s4.11` fixed-point vertex packing `2048.0f`) are deliberately not
//! patched: the first two are vertical (Z) limits the horizontal city expansion does not change,
//! and the third is a fixed-point packing scale unrelated to city extents.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use parking_lot::Mutex;
use sc_properties::swarm::SwarmCollection;
use simoder_core::{Digest, Sha256};
use simoder_mods::{ActiveRawResource, RawResourceOperation};

/// DBPF type ID of an EA Swarm effect collection (`0xEA5118B0`).
pub const SWARM_EFFECT_COLLECTION_TYPE_ID: u32 = 0xEA51_18B0;

/// Retail group IDs of the three Swarm wind-arrow quality tiers.
pub const SWARM_WIND_GROUPS: [u32; 3] = [0x4080_4300, 0x4080_4301, 0x4080_4302];

/// Retail instance ID shared by the three Swarm wind-arrow collections (`0x622B9CD7`).
pub const SWARM_WIND_INSTANCE_ID: u32 = 0x622B_9CD7;

/// Vanilla and `2 km` half extent (`1024.0 m`); smaller or equal extents stay retail untouched.
const VANILLA_SWARM_HALF_EXTENT: f32 = 1024.0;

/// Distribute component type code (`DistributeComponent`).
const DISTRIBUTE_COMPONENT_TYPE: u16 = 13;
/// Supported `DistributeComponent` section version.
const DISTRIBUTE_COMPONENT_VERSION: u16 = 5;
/// Number of `DistributeComponent` records carrying the retail `1024.0` source size.
const EXPECTED_DISTRIBUTE_MATCHES: u32 = 3;
/// Byte offset of the big-endian `source_size` float inside one distribute record.
const DISTRIBUTE_SOURCE_SIZE_OFFSET: usize = 18;

/// Map resource component type code (`Swarm::cMapResource`).
const MAP_RESOURCE_TYPE: u16 = 0;
/// Supported map resource section version.
const MAP_RESOURCE_VERSION: u16 = 0;
/// Number of `Swarm::cMapResource` records carrying the retail bounds quad.
const EXPECTED_MAP_MATCHES: usize = 6;
/// Byte width of one map resource record.
const MAP_RECORD_BYTES: u32 = 135;
/// Byte offset of the four big-endian bounds floats inside one map resource record.
const MAP_BOUNDS_OFFSET: usize = 21;

/// Owner label attached to the injected Swarm wind raw resources.
const SWARM_WIND_OWNER: &str = "simoder.host.swarm-wind";

/// Decompressed retail Swarm wind collections, in [`SWARM_WIND_GROUPS`] order.
type StockSwarmWind = [Vec<u8>; SWARM_WIND_GROUPS.len()];

/// Stock retail Swarm wind collections cached with the game root they were read from.
///
/// Stored behind a `OnceLock`-initialized mutex so a successful read is cached once per process
/// while an unreadable/missing package does not poison a later retry with a corrected root. The
/// `PathBuf` key keeps packages from different roots (for example per-test synthetic packages in
/// one test binary) from colliding.
type StockSwarmWindCache = Option<(PathBuf, StockSwarmWind)>;

/// Process-wide cache of the three stock retail Swarm wind collections keyed by game root.
static STOCK_SWARM_WIND: OnceLock<Mutex<StockSwarmWindCache>> = OnceLock::new();

/// Last expanded Swarm wind resource set cached with its `(game_root, side_meters)` key.
///
/// `sync_raw_resources_on_game_thread` runs on every UI tick, so repeated calls for the same
/// `(game_root, side_meters)` return a clone of these already-parsed, already-hashed resources
/// instead of re-reading the package, re-expanding and re-hashing every collection.
type ExpandedSwarmWindCache = Option<(PathBuf, u32, Vec<ActiveRawResource>)>;

/// Process-wide last expanded Swarm wind resource set keyed by `(game_root, side_meters)`.
static EXPANDED_SWARM_WIND: OnceLock<Mutex<ExpandedSwarmWindCache>> = OnceLock::new();

/// Bounded big-endian cursor over one Swarm component payload.
struct Cursor<'a> {
    /// Underlying collection bytes.
    bytes: &'a [u8],
    /// Current byte offset.
    pos: usize,
}

impl<'a> Cursor<'a> {
    /// Start a cursor at `pos` in `bytes`.
    fn new(bytes: &'a [u8], pos: usize) -> Self {
        Self { bytes, pos }
    }

    /// Borrow the next `count` bytes, failing closed on truncation.
    fn take(&mut self, count: usize) -> Result<&'a [u8], String> {
        let end = self
            .pos
            .checked_add(count)
            .ok_or("truncated Swarm component")?;
        let slice = self
            .bytes
            .get(self.pos..end)
            .ok_or("truncated Swarm component")?;
        self.pos = end;
        Ok(slice)
    }

    /// Advance the cursor by `count` bytes.
    fn skip(&mut self, count: usize) -> Result<(), String> {
        self.take(count).map(|_| ())
    }

    /// Read one big-endian `u32`.
    fn word(&mut self) -> Result<u32, String> {
        let slice = self.take(4)?;
        let bytes: [u8; 4] = slice
            .try_into()
            .map_err(|_| "truncated Swarm component u32")?;
        Ok(u32::from_be_bytes(bytes))
    }

    /// Read a big-endian count and skip `count * stride + tail` bytes.
    fn array(&mut self, stride: usize, tail: usize) -> Result<(), String> {
        let count = self.word()? as usize;
        let skip = count
            .checked_mul(stride)
            .and_then(|value| value.checked_add(tail))
            .ok_or("Swarm array overflow")?;
        self.skip(skip)
    }
}

/// Expand one decompressed retail Swarm wind collection to `±half_extent` metres.
///
/// Walks every `DistributeComponent` record and rewrites only the three records whose
/// `source_size` (`1024.0f` big-endian at `+18` bytes) matches the retail `1024.0 m` value, then
/// walks every `Swarm::cMapResource` record and rewrites only the six records whose bound quad
/// (`[-1024, -1024, +1024, +1024]` big-endian at `+21` bytes) matches the retail bounds. Retail
/// collections carry extra non-matching records, so non-matching records remain byte-identical
/// while the matching records expand to `±half_extent`. The output is re-parsed with
/// [`SwarmCollection::parse`] before being returned.
///
/// # Errors
///
/// Fails closed when `half_extent` is non-finite or `<= 1024.0` (the retail bounds), when the
/// collection does not parse as a version-4 Swarm collection, when the distribute component is
/// missing or its version is not `5`, when fewer or more than `3` distribute records carry
/// `source_size = 1024.0` or the payload walk does not end exactly at the section boundary, when
/// the map resource component is missing or not version `0`, when its payload size is not
/// `count × 135` bytes, when fewer or more than `6` map records carry the retail bounds, or when
/// the rewritten bytes fail to re-parse.
pub fn expand_swarm_wind_bounds(raw: &[u8], half_extent: f32) -> Result<Vec<u8>, String> {
    if !half_extent.is_finite() || half_extent <= VANILLA_SWARM_HALF_EXTENT {
        return Err(format!(
            "Swarm wind bounds require a finite half extent above {VANILLA_SWARM_HALF_EXTENT} m; \
             got {half_extent}"
        ));
    }
    let collection = SwarmCollection::parse(raw)
        .map_err(|error| format!("invalid Swarm collection: {error}"))?;
    let distribute = collection
        .components
        .iter()
        .find(|section| section.type_code == DISTRIBUTE_COMPONENT_TYPE)
        .ok_or("missing Swarm distribute section")?;
    if distribute.version != DISTRIBUTE_COMPONENT_VERSION {
        return Err(format!(
            "unsupported Swarm distribute version {} (expected {DISTRIBUTE_COMPONENT_VERSION})",
            distribute.version
        ));
    }
    let mut out = raw.to_vec();
    let mut matched_distributes = 0u32;
    let mut cursor = Cursor::new(raw, distribute.payload_offset);
    for index in 0..distribute.count {
        cursor
            .skip(DISTRIBUTE_SOURCE_SIZE_OFFSET)
            .map_err(|error| format!("distribute record {index}: {error}"))?;
        let at = cursor.pos;
        let value = f32::from_bits(cursor.word()?);
        if (value - VANILLA_SWARM_HALF_EXTENT).abs() < 1e-3 {
            out.get_mut(at..at + 4)
                .ok_or("truncated distribute record source_size")?
                .copy_from_slice(&half_extent.to_be_bytes());
            matched_distributes += 1;
        }
        cursor.skip(54)?;
        cursor.array(4, 4)?;
        for _ in 0..3 {
            cursor.array(4, 0)?;
        }
        cursor.skip(24)?;
        cursor.array(12, 12)?;
        cursor.array(4, 4)?;
        let surface_count = cursor.word()?;
        for _ in 0..surface_count {
            cursor.skip(40)?;
            cursor.array(12, 0)?;
        }
        cursor.skip(83)?;
    }
    let distribute_end = distribute
        .payload_offset
        .checked_add(distribute.payload_size)
        .ok_or("Swarm distribute section range overflow")?;
    if cursor.pos != distribute_end {
        return Err(format!(
            "distribute bounds contract mismatch: walked {} of {} payload bytes",
            cursor.pos.saturating_sub(distribute.payload_offset),
            distribute.payload_size
        ));
    }
    if matched_distributes != EXPECTED_DISTRIBUTE_MATCHES {
        return Err(format!(
            "Swarm distribute bounds contract mismatch: matched {matched_distributes} records \
             with source_size {VANILLA_SWARM_HALF_EXTENT}; expected \
             {EXPECTED_DISTRIBUTE_MATCHES}"
        ));
    }

    let maps = collection
        .resources
        .iter()
        .find(|section| section.type_code == MAP_RESOURCE_TYPE)
        .ok_or("missing Swarm map resource section")?;
    if maps.version != MAP_RESOURCE_VERSION {
        return Err(format!(
            "unsupported Swarm map resource version {} (expected {MAP_RESOURCE_VERSION})",
            maps.version
        ));
    }
    let expected_map_payload = maps
        .count
        .checked_mul(MAP_RECORD_BYTES)
        .ok_or("Swarm map resource size overflow")? as usize;
    if maps.payload_size != expected_map_payload {
        return Err(format!(
            "Swarm map resource payload size must be {expected_map_payload}; found {}",
            maps.payload_size
        ));
    }
    let expected_bounds = [
        -VANILLA_SWARM_HALF_EXTENT,
        -VANILLA_SWARM_HALF_EXTENT,
        VANILLA_SWARM_HALF_EXTENT,
        VANILLA_SWARM_HALF_EXTENT,
    ];
    let mut matched_maps = 0usize;
    for index in 0..maps.count as usize {
        let at = maps
            .payload_offset
            .checked_add(index * MAP_RECORD_BYTES as usize + MAP_BOUNDS_OFFSET)
            .ok_or("Swarm map record range overflow")?;
        let bounds = raw
            .get(at..at + 16)
            .ok_or("truncated Swarm map resource bounds")?;
        let mut matches_retail = true;
        for (bytes, expected) in bounds.as_chunks::<4>().0.iter().zip(expected_bounds) {
            let value = f32::from_be_bytes(*bytes);
            let delta = (value - expected).abs();
            if !delta.is_finite() || delta >= 1e-3 {
                matches_retail = false;
                break;
            }
        }
        if !matches_retail {
            continue;
        }
        for (component, value) in [-half_extent, -half_extent, half_extent, half_extent]
            .into_iter()
            .enumerate()
        {
            out.get_mut(at + component * 4..at + component * 4 + 4)
                .ok_or("truncated Swarm map resource bounds")?
                .copy_from_slice(&value.to_be_bytes());
        }
        matched_maps += 1;
    }
    if matched_maps != EXPECTED_MAP_MATCHES {
        return Err(format!(
            "Swarm map resource bounds contract mismatch: matched {matched_maps} records with \
             retail bounds; expected {EXPECTED_MAP_MATCHES}"
        ));
    }
    SwarmCollection::parse(&out)
        .map_err(|error| format!("expanded Swarm collection is invalid: {error}"))?;
    Ok(out)
}

/// Build the expanded Swarm wind raw resources for `side_meters`.
///
/// Returns an empty vector for Vanilla/2 km cities (`side_meters <= 2048`), so the retail resource
/// set stays 100% untouched outside a custom city scope. Otherwise reads the three stock TGIs from
/// `game_root/SimCityData/SimCity_App.package` once per game root (cached in a `OnceLock`),
/// decompressing with [`dbpf::refpack_decompress`] when the retail entry is compressed, and
/// expands each to `half_extent = side_meters as f32 * 0.5` with [`expand_swarm_wind_bounds`].
/// The returned resources use canonical uppercase `TYPE:GROUP:16-HEX-INSTANCE` IDs and their
/// expanded bytes' SHA-256 digests. The last expanded resource set is cached by
/// `(game_root, side_meters)` so repeated UI-tick synchronization returns a clone instead of
/// re-parsing and re-hashing every collection.
///
/// # Errors
///
/// Fails closed when the stock package cannot be opened, when any of the three retail TGIs is
/// missing or unreadable, when RefPack decompression fails, or when `expand_swarm_wind_bounds`
/// rejects the stock or rewritten collection.
pub fn build_swarm_wind_raw_resources(
    game_root: &Path,
    side_meters: u32,
) -> Result<Vec<ActiveRawResource>, String> {
    if side_meters <= crate::region_engine::VANILLA_CITY_SIDE_METERS {
        return Ok(Vec::new());
    }
    let half_extent = side_meters as f32 * 0.5;
    if !half_extent.is_finite() || half_extent <= VANILLA_SWARM_HALF_EXTENT {
        return Err(format!(
            "Swarm wind bounds require a city side above {} m; got {side_meters} m",
            crate::region_engine::VANILLA_CITY_SIDE_METERS
        ));
    }
    let expanded_cache = EXPANDED_SWARM_WIND.get_or_init(|| Mutex::new(None));
    {
        let guard = expanded_cache.lock();
        if let Some((cached_root, cached_side, resources)) = guard.as_ref()
            && cached_root == game_root
            && *cached_side == side_meters
        {
            return Ok(resources.clone());
        }
    }
    let stock = stock_swarm_wind(game_root)?;
    let mut resources = Vec::with_capacity(SWARM_WIND_GROUPS.len());
    for (group, raw) in SWARM_WIND_GROUPS.into_iter().zip(stock.iter()) {
        let expanded = expand_swarm_wind_bounds(raw, half_extent)?;
        let sha256 = simoder_core::hex::encode(Sha256::digest(&expanded));
        resources.push(ActiveRawResource {
            owner: SWARM_WIND_OWNER.to_string(),
            id: swarm_wind_resource_id(group),
            operation: RawResourceOperation::Replace,
            sha256,
            bytes: expanded,
        });
    }
    *expanded_cache.lock() = Some((game_root.to_path_buf(), side_meters, resources.clone()));
    Ok(resources)
}

/// Canonical uppercase runtime resource ID for one Swarm wind-arrow group.
fn swarm_wind_resource_id(group: u32) -> String {
    format!("{SWARM_EFFECT_COLLECTION_TYPE_ID:08X}:{group:08X}:{SWARM_WIND_INSTANCE_ID:016X}")
}

/// Read the three stock retail Swarm wind collections once per game root.
fn stock_swarm_wind(game_root: &Path) -> Result<StockSwarmWind, String> {
    let cache = STOCK_SWARM_WIND.get_or_init(|| Mutex::new(None));
    let mut guard = cache.lock();
    if let Some((cached_root, stock)) = guard.as_ref()
        && cached_root == game_root
    {
        return Ok(stock.clone());
    }
    let stock = read_stock_swarm_wind(game_root)?;
    *guard = Some((game_root.to_path_buf(), stock.clone()));
    Ok(stock)
}

/// Open `SimCityData/SimCity_App.package` read-only and decode the three stock Swarm wind TGIs.
fn read_stock_swarm_wind(game_root: &Path) -> Result<StockSwarmWind, String> {
    let package_path = game_root.join("SimCityData").join("SimCity_App.package");
    let package = dbpf::Package::open(&package_path).map_err(|error| {
        format!(
            "cannot open retail package '{}' for Swarm wind bounds: {error}",
            package_path.display()
        )
    })?;
    let mut stock: StockSwarmWind = std::array::from_fn(|_| Vec::new());
    for (slot, group) in SWARM_WIND_GROUPS.into_iter().enumerate() {
        let id = dbpf::ResourceId {
            type_id: SWARM_EFFECT_COLLECTION_TYPE_ID,
            group,
            instance: SWARM_WIND_INSTANCE_ID,
        };
        let entry = package.entry(id).ok_or_else(|| {
            format!(
                "retail Swarm wind resource {SWARM_EFFECT_COLLECTION_TYPE_ID:08X}:{group:08X}:\
                 {SWARM_WIND_INSTANCE_ID:08X} is missing from '{}'",
                package_path.display()
            )
        })?;
        let raw = package.read_raw(entry).map_err(|error| {
            format!(
                "cannot read retail Swarm wind resource {SWARM_EFFECT_COLLECTION_TYPE_ID:08X}:\
                 {group:08X}:{SWARM_WIND_INSTANCE_ID:08X}: {error}"
            )
        })?;
        let bytes = if entry.compressed {
            dbpf::refpack_decompress(raw, entry.decompressed_size as usize).map_err(|error| {
                format!(
                    "cannot decompress retail Swarm wind resource \
                     {SWARM_EFFECT_COLLECTION_TYPE_ID:08X}:{group:08X}:{SWARM_WIND_INSTANCE_ID:08X}:\
                     {error}"
                )
            })?
        } else {
            raw.to_vec()
        };
        stock[slot] = bytes;
    }
    Ok(stock)
}
