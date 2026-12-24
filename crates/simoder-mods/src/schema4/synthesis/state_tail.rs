#![forbid(unsafe_code)]

//! Schema 4 EGB state tail writer: units, EcoPathSet v6 highway, zones, gzip, and full
//! donor-state parity.
//!
//! The state tail begins immediately after the 33-layer EcoMap table encoded by
//! [`super::state::encode_state_prefix`] and consists of:
//!
//! 1. **unit table** — count, max slot count, version `13`, then unit records (`region_state.rs:
//!    581-632`); the shipped city has `units=14`, `max_slots=14` (telemetry `0x484E6E46` at slot 0,
//!    controller, CityBox, map handler, data view, two aux nodes, trading hub, four portals and two
//!    edge markers `0x22DD0345`); the shipped region has `0, 0, 13`.
//!    The city unit bytes are built at runtime from the installed state templates
//!    ([`super::state_templates::donor_city_units_raw`]) for an 8 km city; other supported extents
//!    scale its X/Y positions ([`donor_city_units_for_side`]);
//! 2. **EcoPathSet v6** — [`super::pathset::encode_pathset`] validates/splits routes at junctions
//!    and delegates the v6 wire encoding to the upstream `sc-map` crate (`encode_paths_smooth` /
//!    `encode_paths`); [`encode_highway_path_set`] derives the shipped straight highway corridor
//!    (`x=side/4`, `y=-side/2..side/2`, `z=-846`, one point per 256 m) as one route and
//!    delegates the encoding to it (OpenSCP `region_authoring/bootstrap.rs:58-115`). The shipped
//!    region uses two chord tangents per segment (`2 × segments`), the shipped city one smooth
//!    tangent per point (`segments + 1`) after new-city starter assembly
//!    (`region_state/authoring.rs`); both are reproduced exactly;
//! 3. **zones** — `[4, 4, 3, 0, 0x79D35EC4, side]` + `side × [row, 0, side]` + the pinned donor
//!    stock tail extracted at runtime from the installed states
//!    ([`super::state_templates::donor_city_zones_stock`] / `donor_region_zones_stock`),
//!    matching OpenSCP `bootstrap.rs:155-178`. For a city, `side` is the EcoMap side
//!    (`extent / 16`: `128`/`256`/`512` for 2/4/8 km); the `19,844`-byte city stock tail is
//!    side-independent (the 2 km authored-state U9 check found identical zone structure and only
//!    map-derived Global Resource Bin Table values, which `encode_synthesized_city_state*`
//!    patches from the state maps).
//!
//! # Full-state anchors (shipped `08068AED:77FA899E:031BDB87` city, `:7439CB9C` region)
//!
//! | anchor | city | region |
//! | --- | --- | --- |
//! | raw bytes | 34,648,108 | 2,187,344 |
//! | raw SHA-256 | `3cc05999…` | `9046484f…` |
//! | gzip bytes | 62,231 | 17,349 |
//! | gzip SHA-256 | `05c1da5e…` | `4681b39f…` |
//! | tail bytes | 44,520 | 24,076 |
//! | path-set SHA-256 | `e28aa116…` | `00f98304…` |
//! | zones SHA-256 | `b1a1fe23…` | `c88386b2…` |
//!
//! `gzip_state` uses flate2 `GzEncoder` defaults (`Compression::default()` = level 6, mtime 0, OS
//! 255), the same writer OpenSCP `bootstrap.rs:247-249` uses; the shipped record header is
//! `1f 8b 08 00 00000000 00 ff`. The anchors prove byte-for-byte reproduction of both records.

use std::io::{Read, Write};

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;

use crate::schema4::synthesis::state::{
    REGION_STATE_LAYER_VALUES, STATE_LAYER_ORDER, StateError, StateHeader, StateMap,
    encode_state_prefix,
};

use super::global_bins::{DepositBinTiers, patch_city_zones_stock_deposit_bins};
use super::pathset::{PathSetRoute, PathSetTangentMode, decode_pathset, encode_pathset};
use super::state_templates::{
    donor_city_units_raw, donor_city_zones_stock, donor_region_zones_stock,
};
use super::units::{SparseUnitTable, UnitError, UnitTable, donor_city_units};

/// Shipped city state raw length.
pub const CITY_STATE_RAW_BYTES: usize = 34_648_108;
/// Shipped region state raw length.
pub const REGION_STATE_RAW_BYTES: usize = 2_187_344;
/// Shipped city state gzip length.
pub const CITY_STATE_PACKED_BYTES: usize = 62_231;
/// Shipped region state gzip length.
pub const REGION_STATE_PACKED_BYTES: usize = 17_349;
/// Shipped city state raw SHA-256.
pub const CITY_STATE_RAW_SHA256: &str =
    "3cc05999887d903292c94930d5cba2ade085b2677d7306ff1d1aad97cc03b6c2";
/// Shipped region state raw SHA-256.
pub const REGION_STATE_RAW_SHA256: &str =
    "9046484f2988e9ee2387d298e182405a76b08f1cd634c2f4f311281393390865";
/// Shipped city state gzip SHA-256.
pub const CITY_STATE_PACKED_SHA256: &str =
    "05c1da5ea246538d959507950740b3068863076bdbb7f80f1c65b901f871d0b7";
/// Shipped region state gzip SHA-256.
pub const REGION_STATE_PACKED_SHA256: &str =
    "4681b39f2c4d6e0814e7ea0c80bffa391c35c1cfa458d632f8a1a896b1436e16";
/// Shipped city tail length.
pub const CITY_STATE_TAIL_BYTES: usize = 44_520;
/// Shipped region tail length.
pub const REGION_STATE_TAIL_BYTES: usize = 24_076;
/// Shipped city EcoPathSet v6 length.
pub const CITY_PATH_SET_BYTES: usize = 2_288;
/// Shipped region EcoPathSet v6 length.
pub const REGION_PATH_SET_BYTES: usize = 2_660;
/// Shipped city EcoPathSet SHA-256.
pub const CITY_PATH_SET_SHA256: &str =
    "e28aa1166558b683f9b6d559e4af9c457c852f3e6b51b047c891481f634dcc49";
/// Shipped region EcoPathSet SHA-256.
pub const REGION_PATH_SET_SHA256: &str =
    "00f98304ace0242c9d1924c69d7b3b2eb1005b03c9a54f83e7372feb67996812";
/// Shipped city zones length.
pub const CITY_ZONES_BYTES: usize = 26_012;
/// Shipped region zones length.
pub const REGION_ZONES_BYTES: usize = 21_404;
/// Shipped city zones SHA-256.
pub const CITY_ZONES_SHA256: &str =
    "b1a1fe230c295d78f49edf8df8ca993c8f354a9044deffd762f100423b91c40e";
/// Shipped region zones SHA-256.
pub const REGION_ZONES_SHA256: &str =
    "c88386b213c55f637e17cef5ea4fd6a6a7e29910cb34908b0a15eb5bdcaa4070";
/// Highway EcoPathSet path entry (`0x017A430A` in the shipped states).
pub const HIGHWAY_ENTRY_ID: u32 = 0x017A_430A;
/// Road segment length in metres (`256`; OpenSCP `ROAD_SEGMENT_METERS`).
pub const ROAD_SEGMENT_METERS: u32 = 256;
/// Shipped highway X coordinate for an 8 km side (`2048` = side / 4).
pub const HIGHWAY_X: f32 = 2048.0;
/// Shipped highway start Y for an 8 km side (`-4096` = -side / 2).
pub const HIGHWAY_FIRST_Y: f32 = -4096.0;
/// Shipped highway Z (`-846`; `GOLDEN_STARTERS` road level).
pub const HIGHWAY_Z: f32 = -846.0;
/// Zone section header type word (`0x79D35EC4`; OpenSCP `bootstrap.rs:158`).
pub const ZONE_TYPE: u32 = 0x79D3_5EC4;
/// Shipped city side in metres (`8192`, 8 km): the byte-parity anchor (32 highway segments, 512²
/// maps, unscaled donor units). Supported synthesized extents are
/// [`super::state::SYNTHESIZED_CITY_STATE_SIDES_METERS`].
pub const SHIPPED_SIDE_METERS: u32 = 8192;
/// Encoded empty unit table: `count=0`, `max_slots=0`, `version=13` (12 bytes, big-endian).
const EMPTY_UNIT_TABLE: [u8; 12] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 13];

/// Append `words` big-endian to `out`.
fn put_words(out: &mut Vec<u8>, words: &[u32]) {
    for word in words {
        out.extend_from_slice(&word.to_be_bytes());
    }
}

/// Map a runtime state-template extraction error onto the state-tail error taxonomy.
fn state_template_error(error: UnitError) -> StateError {
    match error {
        UnitError::GameDataUnavailable(detail) => StateError::GameDataUnavailable(detail),
        UnitError::GameData(detail) => StateError::GameData(detail),
        other => StateError::InvalidUnitTable(other.to_string()),
    }
}

/// Encode the EcoPathSet v6 highway path set for `side_meters` (`segments = side / 256`).
///
/// This is the shipped straight-corridor special case of the v6 container: it builds the
/// `segments + 1` highway vertices (`x`, `first_y + i * 256`, `z`) as one route with `entry_id`
/// and delegates to [`super::pathset::encode_pathset`], which validates/splits the route and
/// delegates the wire layout (point/tangent/segment slot arrays, rings, point metadata, path
/// records and path groups) to the upstream `sc-map` encoder.
/// `per_point_tangents = false` selects [`PathSetTangentMode::Chord`] (`2 × segments` tangents,
/// `(2i, 2i+1)` tangent ids, the shipped region); `true` selects
/// [`PathSetTangentMode::Smooth`] (`segments + 1` tangents, `(i, i+1)` ids, the shipped city
/// new-city assembly). The output is byte-identical to the OpenSCP `bootstrap.rs:58-115`
/// corridor for both modes (pinned by `tests/schema4_state_tail.rs` and
/// `tests/schema4_egb_pathset.rs`).
///
/// # Errors
///
/// Returns [`StateError::HighwaySide`] when `side_meters` is below 2,048, above 32,768 or not a
/// multiple of 256, and [`StateError::InvalidPathSet`] when the derived route cannot be encoded
/// (for example `entry_id = 0`, a non-finite coordinate or a zero-length segment).
pub fn encode_highway_path_set(
    side_meters: u32,
    entry_id: u32,
    x: f32,
    first_y: f32,
    z: f32,
    per_point_tangents: bool,
) -> Result<Vec<u8>, StateError> {
    if !(2048..=32_768).contains(&side_meters) || !side_meters.is_multiple_of(ROAD_SEGMENT_METERS) {
        return Err(StateError::HighwaySide(side_meters));
    }
    let segments = side_meters / ROAD_SEGMENT_METERS;
    let mut vertices = Vec::with_capacity(segments as usize + 1);
    for point in 0..=segments {
        vertices.push([x, first_y + (point * ROAD_SEGMENT_METERS) as f32, z]);
    }
    let route = PathSetRoute { entry_id, vertices };
    let mode = if per_point_tangents {
        PathSetTangentMode::Smooth
    } else {
        PathSetTangentMode::Chord
    };
    encode_pathset(&[route], mode).map_err(|error| StateError::InvalidPathSet(error.to_string()))
}

/// Encode the zone section: `[4, 4, 3, 0, 0x79D35EC4, side]`, `side × [row, 0, side]`, then the
/// pinned donor stock tail.
pub fn encode_zones(side: u32, stock_tail: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(24 + side as usize * 12 + stock_tail.len());
    put_words(&mut out, &[4, 4, 3, 0, ZONE_TYPE, side]);
    for row in 0..side {
        put_words(&mut out, &[row, 0, side]);
    }
    out.extend_from_slice(stock_tail);
    out
}

/// Gzip one raw state exactly like the shipped records (flate2 defaults: level 6, mtime 0, OS
/// 255; header `1f 8b 08 00 00000000 00 ff`).
pub fn gzip_state(raw: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(raw)
        .expect("writing into a Vec cannot fail");
    encoder.finish().expect("finishing a Vec gzip cannot fail")
}

/// Gunzip one packed state record.
///
/// # Errors
///
/// Returns [`StateError::Gzip`] when the gzip stream is malformed.
pub fn gunzip_state(packed: &[u8]) -> Result<Vec<u8>, StateError> {
    let mut raw = Vec::new();
    GzDecoder::new(packed)
        .read_to_end(&mut raw)
        .map_err(|error| StateError::Gzip(error.to_string()))?;
    Ok(raw)
}

/// Validate that `maps` is the 33-layer layout at `expected_side` (the city/region EcoMap side).
fn validate_layers(maps: &[StateMap], expected_side: u32) -> Result<(), StateError> {
    let layout_ok = maps.len() == STATE_LAYER_ORDER.len()
        && maps
            .iter()
            .zip(STATE_LAYER_ORDER)
            .all(|(map, id)| map.id == id && map.side == expected_side);
    if !layout_ok {
        return Err(StateError::UnexpectedLayerLayout {
            expected_side,
            layers: maps.len(),
        });
    }
    Ok(())
}

/// Return the city's EcoMap/zone side for a synthesized `side_meters` extent, or fail closed for an
/// extent outside [`super::state::SYNTHESIZED_CITY_STATE_SIDES_METERS`].
fn city_map_side(side_meters: u32) -> Result<u32, StateError> {
    if super::state::SYNTHESIZED_CITY_STATE_SIDES_METERS.contains(&side_meters) {
        Ok(side_meters / 16)
    } else {
        Err(StateError::UnsupportedCityStateSide(side_meters))
    }
}

/// Encode the shipped 14-record city unit table for a synthesized `side_meters` extent.
///
/// The donor block is the byte-exact `8192 m` baseline (`scale = 1`). For the other supported
/// extents (`2048`, `4096`, `32768` m) the donor records keep their ids, slots, uids, flags,
/// transforms, bins, connections and normalized map UV (`map_x`/`map_y`), while each record's
/// local X/Y **position** is scaled by `side_meters / 8192`: the donor edge markers land at
/// `x = side/4`, `y = ±side/2`, the highway portals/aux nodes/edge markers line up with the
/// side-scaled corridor, and every normalized UV stays consistent with
/// `map_xy(position × scale, (side/2)) == map_xy(position, 4096)`. Elevation Z is absolute and
/// never scaled (`-846` road level, trading/aux heights).
///
/// # Errors
///
/// Returns [`StateError::UnsupportedCityStateSide`] for an extent outside the supported set and
/// [`StateError::InvalidUnitTable`] if the pinned donor block cannot be parsed.
pub fn donor_city_units_for_side(side_meters: u32) -> Result<Vec<u8>, StateError> {
    city_map_side(side_meters)?;
    if side_meters == SHIPPED_SIDE_METERS {
        return donor_city_units_raw().map_err(state_template_error);
    }
    let scale = side_meters as f32 / SHIPPED_SIDE_METERS as f32;
    let mut table = donor_city_units().map_err(state_template_error)?;
    for unit in &mut table.units {
        unit.position[0] *= scale;
        unit.position[1] *= scale;
    }
    Ok(table.encode())
}

/// Encode the full shipped donor-shape city state (raw, uncompressed) for `maps`.
///
/// `maps` must be the 33-layer layout at side `512` ([`super::state::city_state_maps`]). The bytes
/// are header (`StateHeader::shipped_city`) + map table, donor unit table, city highway path set
/// and city zones. For the shipped flat maps the result matches the shipped `031BDB87` raw state
/// byte-for-byte.
///
/// # Errors
///
/// Returns [`StateError::UnexpectedLayerLayout`] for a non-shipped layer set and propagates map
/// encoding errors.
pub fn encode_donor_city_state(maps: &[StateMap]) -> Result<Vec<u8>, StateError> {
    encode_donor_city_state_with_environment(maps, crate::schema4::CITY_STATE_ENVIRONMENT)
}

/// Encode the full donor-shape city state for an **allocated** city environment group.
///
/// Same donor tail/maps as [`encode_donor_city_state`] (`8 km`, `512²` maps), but the v17 state
/// header declares `environment` (the allocated per-city environment, e.g. `0x534D0000`) instead
/// of the shipped donor constant `0xE11F2425`. The game saves the fresh city's state under the
/// header environment, which must match the registered city profile; the shipped-identity parity
/// path keeps calling [`encode_donor_city_state`] (shipped header env, byte-exact `031BDB87`).
pub fn encode_donor_city_state_with_environment(
    maps: &[StateMap],
    environment: u32,
) -> Result<Vec<u8>, StateError> {
    let units = donor_city_units_raw().map_err(state_template_error)?;
    let path_set = encode_highway_path_set(
        SHIPPED_SIDE_METERS,
        HIGHWAY_ENTRY_ID,
        HIGHWAY_X,
        HIGHWAY_FIRST_Y,
        HIGHWAY_Z,
        true,
    )?;
    encode_city_state_with_tail(maps, environment, &units, &path_set)
}

/// Encode an 8 km (`512²` maps, side `512` zones) city state with a caller-supplied unit table and
/// EcoPathSet v6 tail.
///
/// Byte-parity wrapper over [`encode_city_state_with_tail_for_side`] with
/// [`SHIPPED_SIDE_METERS`]; see that function for validation and the donor zone stock rules.
///
/// # Errors
///
/// Returns [`StateError::UnexpectedLayerLayout`] for a non-`512²` layer set,
/// [`StateError::InvalidUnitTable`] for an invalid unit table, [`StateError::InvalidPathSet`] for
/// an invalid path set and propagates map encoding errors.
pub fn encode_city_state_with_tail(
    maps: &[StateMap],
    environment: u32,
    unit_table: &[u8],
    path_set: &[u8],
) -> Result<Vec<u8>, StateError> {
    encode_city_state_with_tail_for_side(
        maps,
        SHIPPED_SIDE_METERS,
        environment,
        unit_table,
        path_set,
    )
}

/// Encode a city state for any supported extent (`2048`/`4096`/`8192`/`32768` m) with a
/// caller-supplied unit table and EcoPathSet v6 tail.
///
/// `maps` must be the 33-layer layout at the extent's EcoMap side (`side_meters / 16`: `128` for
/// 2 km, `256` for 4 km, `512` for 8 km, `2048` for 32 km); the zone section uses the same side
/// and the pinned donor city stock tail. The header `next_uid` is derived from the unit table
/// (`max(uid) + 1`), and both tail pieces are validated before assembly: the unit table must parse
/// as `[count, count, 13] + records` ([`UnitTable::parse`]) and the path set must decode as a v6
/// container ([`decode_pathset`]). The 8 km wrapper [`encode_city_state_with_tail`] delegates here
/// with [`SHIPPED_SIDE_METERS`], so its bytes stay identical. This low-level parity assembler
/// keeps the donor stock tail unchanged; Schema 4 synthesized states use
/// [`encode_synthesized_city_state_with_tail_for_side`] to patch the deposit bins from `maps`.
///
/// # Errors
///
/// Returns [`StateError::UnsupportedCityStateSide`] for an unsupported extent,
/// [`StateError::UnexpectedLayerLayout`] for a layer set whose side is not `side_meters / 16`,
/// [`StateError::InvalidUnitTable`] for an invalid unit table, [`StateError::InvalidPathSet`] for
/// an invalid path set and propagates map encoding errors.
pub fn encode_city_state_with_tail_for_side(
    maps: &[StateMap],
    side_meters: u32,
    environment: u32,
    unit_table: &[u8],
    path_set: &[u8],
) -> Result<Vec<u8>, StateError> {
    let map_side = city_map_side(side_meters)?;
    encode_city_state_assembly(maps, map_side, environment, unit_table, path_set, None)
}

/// Encode an 8 km Schema 4 synthesized city state with a caller-supplied unit table and EcoPathSet
/// v6 tail, patching the city zones stock Global Resource Bin Table from `maps`.
///
/// Identical to [`encode_city_state_with_tail`] except that
/// [`DepositBinTiers::from_state_maps`] computes the `HasCoal`/`HasOre`/`HasOil` tiers from the
/// state's deposit EcoMaps and [`patch_city_zones_stock_deposit_bins`] writes them into the donor
/// zones stock tail (so the retail game reports deposits and unlocks the deposit-city buildings in
/// Normal mode). Byte-parity wrapper over
/// [`encode_synthesized_city_state_with_tail_for_side`] with [`SHIPPED_SIDE_METERS`].
///
/// # Errors
///
/// Returns the same validation/encoding errors as [`encode_city_state_with_tail`], plus any
/// [`StateError`] from staging the deposit bins into the zones stock tail.
pub fn encode_synthesized_city_state_with_tail(
    maps: &[StateMap],
    environment: u32,
    unit_table: &[u8],
    path_set: &[u8],
) -> Result<Vec<u8>, StateError> {
    encode_synthesized_city_state_with_tail_for_side(
        maps,
        SHIPPED_SIDE_METERS,
        environment,
        unit_table,
        path_set,
    )
}

/// Encode a Schema 4 synthesized city state for any supported extent with a caller-supplied unit
/// table and EcoPathSet v6 tail, patching the city zones stock Global Resource Bin Table from
/// `maps`.
///
/// `maps` must be the 33-layer layout at `side_meters / 16`; `side_meters` selects the EcoMap/zone
/// side and stamps the deposit tiers computed by [`DepositBinTiers::from_state_maps`] into the
/// side-independent donor zones stock tail. `plan.rs` uses this path for every road-authored
/// synthesized city state; for the 8 km anchor it reproduces
/// [`encode_synthesized_city_state_with_tail`] byte-for-byte.
///
/// # Errors
///
/// Returns the same validation/encoding errors as
/// [`encode_city_state_with_tail_for_side`], plus any [`StateError`] from staging the deposit
/// bins into the zones stock tail.
pub fn encode_synthesized_city_state_with_tail_for_side(
    maps: &[StateMap],
    side_meters: u32,
    environment: u32,
    unit_table: &[u8],
    path_set: &[u8],
) -> Result<Vec<u8>, StateError> {
    let map_side = city_map_side(side_meters)?;
    let tiers = DepositBinTiers::from_state_maps(maps);
    encode_city_state_assembly(
        maps,
        map_side,
        environment,
        unit_table,
        path_set,
        Some(tiers),
    )
}

/// Assemble one city state at `map_side` (the city's EcoMap/zone side) with the donor city tail,
/// optionally staging deposit bin tiers.
fn encode_city_state_assembly(
    maps: &[StateMap],
    map_side: u32,
    environment: u32,
    unit_table: &[u8],
    path_set: &[u8],
    deposit_tiers: Option<DepositBinTiers>,
) -> Result<Vec<u8>, StateError> {
    validate_layers(maps, map_side)?;
    let table = UnitTable::parse(unit_table)
        .map_err(|error| StateError::InvalidUnitTable(error.to_string()))?;
    decode_pathset(path_set).map_err(|error| StateError::InvalidPathSet(error.to_string()))?;
    let mut state =
        encode_state_prefix(&StateHeader::shipped(environment, table.next_uid()), maps)?;
    state.extend_from_slice(unit_table);
    state.extend_from_slice(path_set);
    let mut zones_stock = donor_city_zones_stock().map_err(state_template_error)?;
    if let Some(tiers) = deposit_tiers {
        patch_city_zones_stock_deposit_bins(&mut zones_stock, tiers)?;
    }
    state.extend_from_slice(&encode_zones(map_side, &zones_stock));
    Ok(state)
}

/// Encode the full donor-shape city state for a Schema 4 synthesized 8 km city, patching the
/// deposit bins from `maps`.
///
/// Byte-parity wrapper over [`encode_synthesized_city_state_for_side`] with
/// [`SHIPPED_SIDE_METERS`]: the 8 km donor city unit table and highway EcoPathSet, with the
/// `HasCoal`/`HasOre`/`HasOil` global resource bins staged from `maps`. `plan.rs` uses the
/// side-generic function for every no-road city; this wrapper keeps the 8 km anchor callable.
///
/// # Errors
///
/// Returns the same errors as [`encode_synthesized_city_state_with_tail`].
pub fn encode_synthesized_city_state(
    maps: &[StateMap],
    environment: u32,
) -> Result<Vec<u8>, StateError> {
    encode_synthesized_city_state_for_side(maps, SHIPPED_SIDE_METERS, environment)
}

/// Encode the full donor-shape city state for a Schema 4 synthesized city at `side_meters`,
/// patching the deposit bins from `maps`.
///
/// Builds the 14-record donor city unit table for the extent ([`donor_city_units_for_side`]: donor
/// records with X/Y positions scaled by `side_meters / 8192`, elevation and normalized UV fixed) and
/// the straight highway EcoPathSet (`x = side/4`, `y = -side/2..side/2`, `z = -846`, `side/256`
/// segments, smooth city tangents), then delegates to
/// [`encode_synthesized_city_state_with_tail_for_side`]. At 8 km (`8192`) the output is
/// byte-identical to the pinned `031BDB87` donor state for the donor maps; 2/4/32 km scale the
/// fallback tail (2 km: 8 segments, edges at `(512, ±1024)`, 128² maps/zones).
///
/// # Errors
///
/// Returns [`StateError::UnsupportedCityStateSide`] for an extent outside the supported set, plus
/// the same errors as [`encode_synthesized_city_state_with_tail_for_side`].
pub fn encode_synthesized_city_state_for_side(
    maps: &[StateMap],
    side_meters: u32,
    environment: u32,
) -> Result<Vec<u8>, StateError> {
    let side = side_meters as f32;
    let units = donor_city_units_for_side(side_meters)?;
    let path_set = encode_highway_path_set(
        side_meters,
        HIGHWAY_ENTRY_ID,
        side / 4.0,
        -(side / 2.0),
        HIGHWAY_Z,
        true,
    )?;
    encode_synthesized_city_state_with_tail_for_side(
        maps,
        side_meters,
        environment,
        &units,
        &path_set,
    )
}

/// The donor-shape 33 region state maps (`128²` each, shipped flat values).
///
/// Region terrain/height layers are not pinned to the fixed `4096²` field yet (the F0 tiles carry
/// the terrain; the region EcoMaps are donor flat defaults), so the shipped donor values are used
/// as the template.
pub fn region_state_maps() -> Vec<StateMap> {
    STATE_LAYER_ORDER
        .iter()
        .zip(REGION_STATE_LAYER_VALUES)
        .map(|(&id, value)| StateMap {
            id,
            side: 128,
            values: vec![value; 128 * 128],
        })
        .collect()
}

/// Encode the full donor-shape region state (raw, uncompressed) for `maps` at `side_meters`.
///
/// The 8 km (`side_meters = 8192`) result matches the shipped `7439CB9C` raw state byte-for-byte
/// when `maps` is [`region_state_maps`]. The highway path set uses the OpenSCP segment rule
/// (`side / 256` segments) with the shipped 8 km anchor (`x = 2048 = side/4`, `y = -4096..4096 =
/// ±side/2`, `z = -846`); other sides scale `x = side/4`, `first_y = -side/2` (extrapolation; the
/// 8 km anchor is the only shipped evidence). Region zone rows use the 128² map side.
///
/// # Errors
///
/// Returns [`StateError::UnexpectedLayerLayout`] for a non-shipped layer set and propagates map
/// encoding errors.
pub fn encode_region_state(side_meters: u32, maps: &[StateMap]) -> Result<Vec<u8>, StateError> {
    encode_region_state_with_environment(
        side_meters,
        maps,
        crate::schema4::REGION_STATE_ENVIRONMENT,
    )
}

/// Encode the donor-shape region state for `environment` instead of the shipped region group.
///
/// Schema 4 regions write their own derived region environment ([`super::retail::RetailTemplate::region_group`])
/// into the header so the engine resolves the region's F0/ED/props and state together; the
/// shipped donor call [`encode_region_state`] fixes `REGION_STATE_ENVIRONMENT`.
///
/// # Errors
///
/// Returns the same errors as [`encode_region_state`].
pub fn encode_region_state_with_environment(
    side_meters: u32,
    maps: &[StateMap],
    environment: u32,
) -> Result<Vec<u8>, StateError> {
    let side = side_meters as f32;
    let path_set = encode_highway_path_set(
        side_meters,
        HIGHWAY_ENTRY_ID,
        side / 4.0,
        -(side / 2.0),
        HIGHWAY_Z,
        false,
    )?;
    encode_region_state_with_tail_and_environment(
        side_meters,
        maps,
        &EMPTY_UNIT_TABLE,
        &path_set,
        environment,
    )
}

/// Encode a region state with caller-supplied unit-table and EcoPathSet v6 tail bytes.
///
/// `maps` must be the 33-layer layout at side `128`; the zone tail is the pinned donor region
/// stock tail. `side_meters` is validated against the same authored set as
/// [`encode_highway_path_set`] (`2048..=32768` m in 256 m steps). The header `next_uid` is derived
/// from the unit table (`max(uid) + 1`); the table and path set are validated before assembly. The
/// shipped donor call [`encode_region_state`] delegates here, so its bytes stay identical.
///
/// # Errors
///
/// Returns [`StateError::UnexpectedLayerLayout`] for a non-`128²` layer set,
/// [`StateError::HighwaySide`] for an unsupported side, [`StateError::InvalidUnitTable`] for an
/// invalid unit table, [`StateError::InvalidPathSet`] for an invalid path set and propagates map
/// encoding errors.
pub fn encode_region_state_with_tail(
    side_meters: u32,
    maps: &[StateMap],
    unit_table: &[u8],
    path_set: &[u8],
) -> Result<Vec<u8>, StateError> {
    encode_region_state_with_tail_and_environment(
        side_meters,
        maps,
        unit_table,
        path_set,
        crate::schema4::REGION_STATE_ENVIRONMENT,
    )
}

/// Encode a region state with caller-supplied tail bytes and an explicit region `environment`.
///
/// Same as [`encode_region_state_with_tail`] except the state header carries `environment`
/// instead of [`crate::schema4::REGION_STATE_ENVIRONMENT`]; Schema 4 passes the region's derived
/// environment ([`super::retail::RetailTemplate::region_group`]).
///
/// # Errors
///
/// Returns the same errors as [`encode_region_state_with_tail`].
pub fn encode_region_state_with_tail_and_environment(
    side_meters: u32,
    maps: &[StateMap],
    unit_table: &[u8],
    path_set: &[u8],
    environment: u32,
) -> Result<Vec<u8>, StateError> {
    let region_stock = donor_region_zones_stock().map_err(state_template_error)?;
    encode_region_state_with_tail_and_environment_and_stock(
        side_meters,
        maps,
        unit_table,
        path_set,
        environment,
        &region_stock,
    )
}

/// Encode the region state with an explicit zones stock tail (separated so unit tests can
/// exercise the sparse-table path without configured game data).
fn encode_region_state_with_tail_and_environment_and_stock(
    side_meters: u32,
    maps: &[StateMap],
    unit_table: &[u8],
    path_set: &[u8],
    environment: u32,
    region_stock: &[u8],
) -> Result<Vec<u8>, StateError> {
    validate_layers(maps, 128)?;
    if !(2048..=32_768).contains(&side_meters) || !side_meters.is_multiple_of(256) {
        return Err(StateError::HighwaySide(side_meters));
    }
    // Shared-plot region tables may be sparse (Confluence: 157 records in 158 slots, slot 153
    // free), exactly like retail region tables. Parse with the sparse-slot reader so both dense
    // and sparse region tables encode; a dense table is the `slots == 0..count` special case.
    let (table, consumed) = SparseUnitTable::parse_prefix(unit_table)
        .map_err(|error| StateError::InvalidUnitTable(error.to_string()))?;
    if consumed != unit_table.len() {
        return Err(StateError::InvalidUnitTable(
            UnitError::TrailingBytes(unit_table.len() - consumed).to_string(),
        ));
    }
    decode_pathset(path_set).map_err(|error| StateError::InvalidPathSet(error.to_string()))?;
    let mut state = encode_state_prefix(
        &StateHeader::region_with_environment(environment, table.table.next_uid()),
        maps,
    )?;
    state.extend_from_slice(unit_table);
    state.extend_from_slice(path_set);
    state.extend_from_slice(&encode_zones(128, region_stock));
    Ok(state)
}

/// Encode the full shipped donor-shape region state (raw, uncompressed) for `maps`.
///
/// `maps` must be the 33-layer layout at side `128`. The bytes are header
/// (`StateHeader::shipped_region`), map table, `[0, 0, 13]` (no units), region highway path
/// set and region zones. For the shipped flat maps the result matches the shipped `7439CB9C` raw
/// state byte-for-byte.
///
/// # Errors
///
/// Returns [`StateError::UnexpectedLayerLayout`] for a non-shipped layer set and propagates map
/// encoding errors.
pub fn encode_donor_region_state(maps: &[StateMap]) -> Result<Vec<u8>, StateError> {
    encode_region_state(SHIPPED_SIDE_METERS, maps)
}

#[cfg(test)]
mod tests {
    use super::super::pathset::{PathSetRoute, PathSetTangentMode};
    use super::super::units::{IDENTITY_ROTATION, UnitRecord};
    use super::*;

    fn bare_record(uid: u32) -> UnitRecord {
        UnitRecord {
            id: 0x8C9C_3F0F,
            uid,
            graphics_group: 0,
            graphics_state: 0,
            map_x: 0.5,
            map_y: 0.5,
            flags: 0x0008,
            scale: 1.0,
            rotation: IDENTITY_ROTATION,
            position: [0.0; 3],
            control16: [0; 4],
            bins: Vec::new(),
            connections: Vec::new(),
        }
    }

    /// Regression: a sparse shared-plot region table (records in slots 0 and 2, max_slots 3)
    /// must encode through the region-state tail path instead of failing dense slot-order parse.
    #[test]
    fn region_state_tail_accepts_sparse_shared_plot_table() {
        let table = SparseUnitTable {
            table: UnitTable {
                units: vec![bare_record(0x6000_0000), bare_record(0x6000_0001)],
            },
            slots: vec![0, 2],
            max_slots: 3,
        };
        let table_bytes = table.encode();
        let path_set = encode_pathset(
            &[PathSetRoute {
                entry_id: HIGHWAY_ENTRY_ID,
                vertices: vec![[-2048.0, 0.0, -858.0], [2048.0, 0.0, -858.0]],
            }],
            PathSetTangentMode::Chord,
        )
        .expect("path set encodes");
        let stock = vec![0_u8; super::super::state_templates::REGION_ZONES_STOCK_RAW_BYTES];
        let raw = encode_region_state_with_tail_and_environment_and_stock(
            8192,
            &region_state_maps(),
            &table_bytes,
            &path_set,
            0x534D_0001,
            &stock,
        )
        .expect("sparse region table encodes");
        assert!(
            raw.windows(table_bytes.len())
                .any(|window| window == table_bytes),
            "region state tail must keep the sparse table bytes verbatim"
        );
    }
}
