//! Resize an EcoGame state's serialized EcoMap records to a square side.
//!
//! A custom region's mounted package authors its regional site-`0` state at the retail `128 x 128`
//! region layout while the city state already carries the active profile's `eco_side` maps. The
//! engine reads the region state with the profile's dimensions once the state environment is
//! accepted as the profile's provisioned region alias, and `cEcoMap::Read` refuses a map whose
//! serialized cell count is not `eco_side * eco_side`. [`resize_state_maps`] therefore rewrites
//! **only** the map records — every other byte of the state (header, addons, environment, units and
//! path-set tail) is preserved verbatim — so the engine sees a state whose maps match the profile
//! while the authored identity and regional content stay byte-identical.
//!
//! Walking that preserved tail is a proof, not a rewrite. A unit record's transform payload is
//! selected by its `flags` halfword: bit `0` adds one scale float, bit `1` nine rotation floats,
//! bit `2` three position floats, and bit `3` (`0x0008`, set in every observed donor/region
//! record) adds none. Saved states were observed with `0x0008` (controllers, 0 floats), `0x000c`
//! (city telemetry, 3 floats) and `0x000e` (city and region units, 12 floats); no transform field
//! is unconditional. A walker that assumes a fixed prefix shifts the bin/connection counts and
//! rejects real region states that carry units.
//!
//! # Transform
//!
//! Each map is resampled with nearest-neighbour over the integer ratio between its serialized side
//! and the requested target side (`x_src = x_dst * src / dst`, exact because both sides are
//! powers of two), the serialized cell count becomes `target * target`, and the map's checksum word
//! is recomputed (64-bit on map version `4`, `i32` on version `3`). Every map of one state shares
//! the side, so the target applies to all of them.
//!
//! The result is **proven structurally valid** before it is returned: the resize re-walks its own
//! output, re-checks every map's side and checksum, and compares the preserved tail byte-for-byte.
//! Anything it cannot prove (unsupported target side, a map checksum that disagrees with its
//! values, a truncated unit/path-set tail, a resized state above [`MAX_RESIZED_STATE_BYTES`]) is a
//! typed [`CityStateError`] instead of guessed bytes, so the caller fails closed.

use crate::region_state::read_be_u32;

use super::{CityStateError, MAX_FIRST_MAP_CELLS, MIN_FIRST_MAP_SIDE, anchored_environment};

/// Largest resized state this module produces (128 MiB, the same bound the reverse-engineered
/// `cEcoGame::Read` callers use for one decompressed state).
pub const MAX_RESIZED_STATE_BYTES: usize = 128 * 1024 * 1024;

/// Largest map count accepted while walking a state's EcoMap table.
///
/// Every observed state carries at most 36 maps; the bound keeps a crafted count from scanning a
/// buffer for arbitrary records.
pub const MAX_STATE_MAP_COUNT: u32 = 1024;

/// Largest extension record count accepted in a `v17`/`v18` header.
const MAX_STATE_EXTENSION_RECORDS: u32 = 4096;

/// Largest unit count accepted while walking a state's unit table.
const MAX_STATE_UNITS: u32 = 1_000_000;

/// Largest unit slot count accepted while walking a state's unit table.
const MAX_STATE_UNIT_SLOTS: u32 = 1_000_000;

/// Largest per-unit connected/slot bin count accepted while walking a unit record.
const MAX_UNIT_BINS: u32 = 16_383;

/// Serialized unit-table version the walker understands.
const UNIT_TABLE_VERSION: u32 = 13;

/// Serialized path-set version the walker understands.
const PATH_SET_VERSION: u32 = 6;

/// One serialized EcoMap record located by [`walk_state_maps`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct StateMapRecord {
    /// Map property id.
    id: u32,
    /// Serialized square side.
    side: u32,
    /// Byte offset of the first big-endian cell value.
    cells: usize,
    /// Serialized checksum.
    sum: i64,
}

/// A fully validated EcoGame state framing: where its map records live and what they contain.
#[derive(Debug, Clone, PartialEq, Eq)]
struct StateWalk {
    /// Serialized map-table version (`3` or `4`), which decides the checksum width.
    map_version: u32,
    /// Byte offset of the first map record (after the map count and version words).
    maps_start: usize,
    /// Byte offset just past the last map record (the first tail byte).
    maps_end: usize,
    /// Every map record, in serialized order.
    maps: Vec<StateMapRecord>,
}

/// Resize every serialized EcoMap of a decompressed EcoGame state to `target_side`.
///
/// Only the map-table bytes change: the header (version, game id, scripts version, addons,
/// environment, skills, ticks, extension) before the table and the unit/path-set tail after it are
/// copied verbatim. A state whose maps already have `target_side` (or that carries no maps) is
/// returned byte-identical, which makes the transform idempotent.
///
/// # Errors
///
/// Returns [`CityStateError`] when `target_side` is not a supported square map side, when the state
/// framing, map table, checksum or unit/path-set tail cannot be walked and validated, or when the
/// resized state would exceed [`MAX_RESIZED_STATE_BYTES`]. It never returns bytes it could not
/// re-validate.
pub fn resize_state_maps(state: &[u8], target_side: u32) -> Result<Vec<u8>, CityStateError> {
    validate_target_side(target_side)?;
    if state.len() > MAX_RESIZED_STATE_BYTES {
        return Err(CityStateError::StateTooLarge {
            bytes: state.len(),
            limit: MAX_RESIZED_STATE_BYTES,
        });
    }
    let walk = walk_state_maps(state)?;
    if walk.maps.iter().all(|map| map.side == target_side) {
        // No maps at all also satisfies the predicate: nothing to resize, byte-identical.
        return Ok(state.to_vec());
    }

    let mut records = Vec::with_capacity(walk.maps.len());
    for map in &walk.maps {
        let source_cells = usize::try_from(u64::from(map.side) * u64::from(map.side))
            .map_err(|_| CityStateError::InvalidMapCellCount { count: map.side })?;
        records.push((*map, source_cells));
    }
    let target_cells = usize::try_from(u64::from(target_side) * u64::from(target_side))
        .map_err(|_| CityStateError::InvalidMapCellCount { count: target_side })?;
    let map_bytes = walk.maps.iter().try_fold(0usize, |total, _| {
        let values = target_cells.checked_mul(4).ok_or_else(too_large)?;
        total
            .checked_add(12)
            .and_then(|total| total.checked_add(values))
            .and_then(|total| total.checked_add(sum_width(walk.map_version)))
            .ok_or_else(too_large)
    })?;
    let out_len = walk
        .maps_start
        .checked_add(map_bytes)
        .and_then(|total| total.checked_add(state.len() - walk.maps_end))
        .ok_or_else(too_large)?;
    if out_len > MAX_RESIZED_STATE_BYTES {
        return Err(CityStateError::StateTooLarge {
            bytes: out_len,
            limit: MAX_RESIZED_STATE_BYTES,
        });
    }

    let mut out = Vec::with_capacity(out_len);
    out.extend_from_slice(&state[..walk.maps_start]);
    for (map, source_cells) in records {
        out.extend_from_slice(&map.id.to_be_bytes());
        out.extend_from_slice(
            &u32::try_from(target_cells)
                .map_err(|_| CityStateError::InvalidMapCellCount { count: target_side })?
                .to_be_bytes(),
        );
        let source_start = map.cells;
        let source = &state[source_start..source_start + source_cells * 4];
        let mut sum = 0i64;
        let ratio = u32::max(map.side, target_side) / u32::min(map.side, target_side);
        for row in 0..target_side {
            let source_row = if target_side >= map.side {
                row / ratio
            } else {
                row * ratio
            };
            let row_start = usize::try_from(u64::from(source_row) * u64::from(map.side))
                .map_err(|_| CityStateError::InvalidMapCellCount { count: map.side })?;
            for column in 0..target_side {
                let source_column = if target_side >= map.side {
                    column / ratio
                } else {
                    column * ratio
                };
                let index = row_start + source_column as usize;
                let value = i32::from_be_bytes(
                    source[index * 4..index * 4 + 4]
                        .try_into()
                        .map_err(|_| CityStateError::InvalidMapCellCount { count: map.side })?,
                );
                sum += i64::from(value);
                out.extend_from_slice(&value.to_be_bytes());
            }
        }
        write_sum(&mut out, walk.map_version, map.id, sum)?;
    }
    out.extend_from_slice(&state[walk.maps_end..]);

    // Prove the output: re-walk it, then compare the untouched tail byte-for-byte.
    let check = walk_state_maps(&out)?;
    if check.maps.len() != walk.maps.len() || check.maps.iter().any(|map| map.side != target_side) {
        return Err(CityStateError::ResizeVerification);
    }
    if out[check.maps_end..] != state[walk.maps_end..] {
        return Err(CityStateError::ResizeVerification);
    }
    Ok(out)
}

/// Read every serialized EcoMap side of a decompressed EcoGame state, in serialized order.
///
/// The walk validates the whole state frame (header, map checksums, unit/path-set tail), so this
/// is the cheap "is this a state I understand, and what sides does it carry" question a caller asks
/// before deciding to resize it.
///
/// # Errors
///
/// Returns [`CityStateError`] when the state frame, map table, checksum or tail cannot be walked
/// and validated.
pub fn state_map_sides(state: &[u8]) -> Result<Vec<u32>, CityStateError> {
    Ok(walk_state_maps(state)?
        .maps
        .iter()
        .map(|map| map.side)
        .collect())
}

/// Number of serialized checksum bytes for a map-table version.
const fn sum_width(map_version: u32) -> usize {
    if map_version == 4 { 8 } else { 4 }
}

/// The resized size arithmetic overflowed the module's byte bound.
const fn too_large() -> CityStateError {
    CityStateError::StateTooLarge {
        bytes: usize::MAX,
        limit: MAX_RESIZED_STATE_BYTES,
    }
}

/// Serialize one map checksum, refusing a value the record width cannot represent.
fn write_sum(
    out: &mut Vec<u8>,
    map_version: u32,
    map: u32,
    sum: i64,
) -> Result<(), CityStateError> {
    if map_version == 4 {
        out.extend_from_slice(&sum.to_be_bytes());
        return Ok(());
    }
    let narrowed = i32::try_from(sum).map_err(|_| CityStateError::MapSumOverflow { map, sum })?;
    out.extend_from_slice(&narrowed.to_be_bytes());
    Ok(())
}

/// Validate a requested target side as a square EcoMap side.
fn validate_target_side(target_side: u32) -> Result<(), CityStateError> {
    if !(MIN_FIRST_MAP_SIDE..=MAX_SQUARE_SIDE).contains(&target_side)
        || !target_side.is_power_of_two()
    {
        return Err(CityStateError::UnsupportedTargetMapSide { side: target_side });
    }
    Ok(())
}

/// Largest square side [`resize_state_maps`] accepts (`2048`, matching the engine's map bound).
const MAX_SQUARE_SIDE: u32 = 2048;

/// Walk and validate a decompressed EcoGame state's header, map table and unit/path-set tail.
///
/// Only offsets and checksums are retained; no cell, unit or path payload is copied. The walk
/// checks the frame's bounds, counts, versions and record shapes, but it is a structural walk: it
/// does not replicate every semantic validation of the full `sc-properties` reader (for example
/// point-data length, dead point/path references or finite scale values). A state that passes here
/// but fails those checks is still refused later by the reference reader or engine; this walker
/// never guesses bytes and copies the tail verbatim.
fn walk_state_maps(state: &[u8]) -> Result<StateWalk, CityStateError> {
    let (_, environment_offset) = anchored_environment(state)?;
    let version = read_be_u32(state, 0).ok_or(CityStateError::TruncatedState { offset: 0 })?;
    // Ticks and next-UID follow the environment anchor's skill table.
    let mut cursor = environment_offset
        .checked_add(16)
        .and_then(|cursor| cursor.checked_add(8))
        .ok_or(CityStateError::TruncatedState {
            offset: environment_offset,
        })?;
    if version <= 18 {
        let extension_records =
            read_word(state, cursor).ok_or(CityStateError::TruncatedState { offset: cursor })?;
        if extension_records > MAX_STATE_EXTENSION_RECORDS {
            return Err(CityStateError::InvalidStateTable { offset: cursor });
        }
        cursor = cursor
            .checked_add(4)
            .and_then(|cursor| cursor.checked_add(usize::try_from(extension_records).ok()? * 8))
            .ok_or(CityStateError::TruncatedState { offset: cursor })?;
    }
    let map_count =
        read_word(state, cursor).ok_or(CityStateError::TruncatedState { offset: cursor })?;
    let map_version =
        read_word(state, cursor + 4).ok_or(CityStateError::TruncatedState { offset: cursor })?;
    if map_count > MAX_STATE_MAP_COUNT {
        return Err(CityStateError::InvalidStateTable { offset: cursor });
    }
    if !matches!(map_version, 3 | 4) {
        return Err(CityStateError::UnsupportedMapVersion {
            version: map_version,
        });
    }
    let maps_start = cursor
        .checked_add(8)
        .ok_or(CityStateError::TruncatedState { offset: cursor })?;
    let mut cursor = maps_start;
    let mut maps = Vec::with_capacity(usize::try_from(map_count).unwrap_or(0));
    for _ in 0..map_count {
        let id =
            read_word(state, cursor).ok_or(CityStateError::TruncatedState { offset: cursor })?;
        let count = read_word(state, cursor + 4)
            .ok_or(CityStateError::TruncatedState { offset: cursor })?;
        let side = map_side(count)?;
        let cells = cursor + 8;
        let cells_end = cells
            .checked_add(usize::try_from(u64::from(count) * 4).unwrap_or(usize::MAX))
            .ok_or(CityStateError::TruncatedState { offset: cells })?;
        let sum_end = cells_end
            .checked_add(sum_width(map_version))
            .ok_or(CityStateError::TruncatedState { offset: cells_end })?;
        if sum_end > state.len() {
            return Err(CityStateError::TruncatedState { offset: cells });
        }
        let sum = read_sum(&state[cells_end..sum_end], map_version);
        let values_sum = state[cells..cells_end]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|word| i64::from(i32::from_be_bytes(*word)))
            .sum::<i64>();
        if values_sum != sum {
            return Err(CityStateError::MapSumMismatch { map: id });
        }
        maps.push(StateMapRecord {
            id,
            side,
            cells,
            sum,
        });
        cursor = sum_end;
    }
    let maps_end = cursor;
    walk_state_tail(state, cursor)?;
    Ok(StateWalk {
        map_version,
        maps_start,
        maps_end,
        maps,
    })
}

/// Reject a serialized cell count that is not a supported square map side.
fn map_side(count: u32) -> Result<u32, CityStateError> {
    if count == 0 || count > MAX_FIRST_MAP_CELLS {
        return Err(CityStateError::InvalidMapCellCount { count });
    }
    let side = (count as f64).sqrt().round() as u32;
    if side < MIN_FIRST_MAP_SIDE || !side.is_power_of_two() || side * side != count {
        return Err(CityStateError::InvalidMapCellCount { count });
    }
    Ok(side)
}

/// Read one big-endian word at `offset`, or `None` when the buffer ends first.
fn read_word(state: &[u8], offset: usize) -> Option<u32> {
    let end = offset.checked_add(4)?;
    let word = state.get(offset..end)?;
    Some(u32::from_be_bytes([word[0], word[1], word[2], word[3]]))
}

/// Read one big-endian halfword at `offset`, or `None` when the buffer ends first.
fn read_halfword(state: &[u8], offset: usize) -> Option<u16> {
    let end = offset.checked_add(2)?;
    let word = state.get(offset..end)?;
    Some(u16::from_be_bytes([word[0], word[1]]))
}

/// Read a map checksum of the width its map-table version serializes.
fn read_sum(bytes: &[u8], map_version: u32) -> i64 {
    if map_version == 4 {
        let mut word = [0u8; 8];
        word.copy_from_slice(bytes);
        u64::from_be_bytes(word) as i64
    } else {
        let mut word = [0u8; 4];
        word.copy_from_slice(bytes);
        i64::from(i32::from_be_bytes(word))
    }
}

/// Walk the unit table and path set that follow the map records, so a truncated or foreign tail is
/// refused instead of being copied behind a resized map table.
///
/// The unit transform payload follows the flags halfword: bit `0` carries one scale float, bit `1`
/// nine rotation floats, bit `2` three position floats, and bit `3` (`0x0008`, present in every
/// observed donor/region record) carries no payload. The observed saved states use `0x0008` (0
/// floats), `0x000c` (3 floats) and `0x000e` (12 floats); the payload has no unconditional prefix.
fn walk_state_tail(state: &[u8], mut cursor: usize) -> Result<(), CityStateError> {
    let units =
        read_word(state, cursor).ok_or(CityStateError::TruncatedState { offset: cursor })?;
    let max_slots =
        read_word(state, cursor + 4).ok_or(CityStateError::TruncatedState { offset: cursor })?;
    let unit_version =
        read_word(state, cursor + 8).ok_or(CityStateError::TruncatedState { offset: cursor })?;
    if units > MAX_STATE_UNITS || max_slots > MAX_STATE_UNIT_SLOTS || units > max_slots {
        return Err(CityStateError::InvalidStateTable { offset: cursor });
    }
    if unit_version != UNIT_TABLE_VERSION {
        return Err(CityStateError::UnsupportedUnitTable {
            version: unit_version,
        });
    }
    cursor += 12;
    let mut used = std::collections::HashSet::with_capacity(usize::try_from(units).unwrap_or(0));
    for _ in 0..units {
        let record = cursor;
        let slot =
            read_word(state, record).ok_or(CityStateError::TruncatedState { offset: record })?;
        if slot >= max_slots || !used.insert(slot) {
            return Err(CityStateError::InvalidStateTable { offset: record });
        }
        // Slot, id, UID, graphics group, graphics state, map XY, then the transform flags: a
        // halfword, so the optional transform payload is not word-aligned. Bit 0 adds one scale
        // float, bit 1 nine rotation floats, bit 2 three position floats, and bit 3 (`0x0008`, set
        // in every observed donor/region record) adds none; there is no fixed transform prefix.
        let flags_offset = record
            .checked_add(28)
            .ok_or(CityStateError::TruncatedState { offset: record })?;
        let flags = read_halfword(state, flags_offset).ok_or(CityStateError::TruncatedState {
            offset: flags_offset,
        })?;
        if flags & !15 != 0 {
            return Err(CityStateError::InvalidStateTable {
                offset: flags_offset,
            });
        }
        let floats = signed_words(flags & 1 != 0)
            + signed_words(flags & 2 != 0) * 9
            + signed_words(flags & 4 != 0) * 3;
        cursor = flags_offset
            .checked_add(2)
            .and_then(|cursor| cursor.checked_add(floats * 4))
            .and_then(|cursor| cursor.checked_add(16))
            .ok_or(CityStateError::TruncatedState {
                offset: flags_offset,
            })?;
        let bins =
            read_word(state, cursor).ok_or(CityStateError::TruncatedState { offset: cursor })?;
        if bins > MAX_UNIT_BINS {
            return Err(CityStateError::InvalidStateTable { offset: cursor });
        }
        cursor = cursor
            .checked_add(4)
            .and_then(|cursor| cursor.checked_add(usize::try_from(bins).ok()? * 8))
            .ok_or(CityStateError::TruncatedState { offset: cursor })?;
        let connected =
            read_word(state, cursor).ok_or(CityStateError::TruncatedState { offset: cursor })?;
        if connected > max_slots {
            return Err(CityStateError::InvalidStateTable { offset: cursor });
        }
        cursor = cursor
            .checked_add(4)
            .and_then(|cursor| cursor.checked_add(usize::try_from(connected).ok()? * 4))
            .ok_or(CityStateError::TruncatedState { offset: cursor })?;
    }
    let path_version =
        read_word(state, cursor).ok_or(CityStateError::TruncatedState { offset: cursor })?;
    if path_version != PATH_SET_VERSION {
        return Err(CityStateError::UnsupportedPathSet {
            version: path_version,
        });
    }
    cursor += 4;
    // Points and tangents are dense `f32 x 3` vectors: every declared slot carries one.
    for _ in 0..2 {
        let (total, _, next) = walk_slots(state, cursor)?;
        cursor = next
            .checked_add(total * 12)
            .ok_or(CityStateError::TruncatedState { offset: next })?;
    }
    let (live_segments, _, next) = walk_slots(state, cursor)?;
    cursor = next
        .checked_add(live_segments * 28)
        .ok_or(CityStateError::TruncatedState { offset: next })?;
    let point_data =
        read_word(state, cursor).ok_or(CityStateError::TruncatedState { offset: cursor })?;
    if point_data > MAX_STATE_UNIT_SLOTS {
        return Err(CityStateError::InvalidStateTable { offset: cursor });
    }
    cursor = cursor
        .checked_add(4)
        .and_then(|cursor| cursor.checked_add(usize::try_from(point_data).ok()? * 16))
        .ok_or(CityStateError::TruncatedState { offset: cursor })?;
    let (live_paths, _, next) = walk_slots(state, cursor)?;
    cursor = next
        .checked_add(live_paths * 24)
        .ok_or(CityStateError::TruncatedState { offset: next })?;
    let (live_groups, _, next) = walk_slots(state, cursor)?;
    let end = next
        .checked_add(live_groups * 24)
        .ok_or(CityStateError::TruncatedState { offset: next })?;
    if end > state.len() {
        return Err(CityStateError::TruncatedState { offset: cursor });
    }
    Ok(())
}

/// A serialized `int` flag contributes one word when set.
const fn signed_words(flag: bool) -> usize {
    if flag { 1 } else { 0 }
}

/// Walk one serialized slot table: the declared slot count, its free list, and the live slot count.
///
/// Returns the declared slot count, the live (non-free) slot count and the offset just past the
/// free list.
fn walk_slots(state: &[u8], cursor: usize) -> Result<(usize, usize, usize), CityStateError> {
    let count =
        read_word(state, cursor).ok_or(CityStateError::TruncatedState { offset: cursor })?;
    let free =
        read_word(state, cursor + 4).ok_or(CityStateError::TruncatedState { offset: cursor })?;
    if count > MAX_STATE_UNIT_SLOTS || free > count {
        return Err(CityStateError::InvalidStateTable { offset: cursor });
    }
    let mut seen = std::collections::HashSet::with_capacity(usize::try_from(free).unwrap_or(0));
    let mut slot_cursor = cursor
        .checked_add(8)
        .ok_or(CityStateError::TruncatedState { offset: cursor })?;
    for _ in 0..free {
        let slot = read_word(state, slot_cursor).ok_or(CityStateError::TruncatedState {
            offset: slot_cursor,
        })?;
        if slot >= count || !seen.insert(slot) {
            return Err(CityStateError::InvalidStateTable {
                offset: slot_cursor,
            });
        }
        slot_cursor += 4;
    }
    let total =
        usize::try_from(count).map_err(|_| CityStateError::InvalidStateTable { offset: cursor })?;
    let live = total
        .checked_sub(
            usize::try_from(free)
                .ok()
                .ok_or(CityStateError::InvalidStateTable { offset: cursor })?,
        )
        .ok_or(CityStateError::InvalidStateTable { offset: cursor })?;
    Ok((total, live, slot_cursor))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::region_city_state::city_state_layout;

    const GAME_ID: u32 = 0x622B_9CD7;
    const SCRIPTS_V17: u32 = 0x0F57_16BC;
    const SCRIPTS_V20: u32 = 0x1123_389E;
    const ENVIRONMENT_ANCHOR: [u32; 3] = [1, 0xFD8D_1022, 0x0F57_16BC];

    fn push_word(bytes: &mut Vec<u8>, word: u32) {
        bytes.extend_from_slice(&word.to_be_bytes());
    }

    /// One decompressed EcoGame state header and map table. Every map value is
    /// `(x * 7 + y * 3 + map_index) as i32`.
    fn state_maps(
        version: u32,
        addons: u32,
        environment: u32,
        map_version: u32,
        sides: &[u32],
    ) -> Vec<u8> {
        let mut bytes = Vec::new();
        push_word(&mut bytes, version);
        push_word(&mut bytes, GAME_ID);
        push_word(
            &mut bytes,
            if version >= 20 {
                SCRIPTS_V20
            } else {
                SCRIPTS_V17
            },
        );
        push_word(&mut bytes, addons);
        for addon in 0..addons {
            push_word(&mut bytes, 0x0100_0000 + addon);
            push_word(&mut bytes, 0x1082_77F6);
        }
        push_word(&mut bytes, environment);
        for word in ENVIRONMENT_ANCHOR {
            push_word(&mut bytes, word);
        }
        push_word(&mut bytes, 0); // ticks
        push_word(&mut bytes, 0); // next UID
        if version <= 18 {
            push_word(&mut bytes, 0); // empty skill-state extension
        }
        push_word(&mut bytes, sides.len() as u32);
        push_word(&mut bytes, map_version);
        for (index, &side) in sides.iter().enumerate() {
            let count = side * side;
            push_word(&mut bytes, 0xD779_C000 + index as u32);
            push_word(&mut bytes, count);
            let mut sum = 0i64;
            for y in 0..side {
                for x in 0..side {
                    let value = (x * 7 + y * 3 + index as u32) as i32;
                    sum += i64::from(value);
                    push_word(&mut bytes, value as u32);
                }
            }
            if map_version == 4 {
                bytes.extend_from_slice(&sum.to_be_bytes());
            } else {
                push_word(
                    &mut bytes,
                    i32::try_from(sum).expect("test sum fits") as u32,
                );
            }
        }
        bytes
    }

    /// Append the empty path set that ends every state.
    fn empty_path_set(bytes: &mut Vec<u8>) {
        push_word(bytes, PATH_SET_VERSION);
        for _ in 0..3 {
            push_word(bytes, 0);
            push_word(bytes, 0);
        }
        push_word(bytes, 0);
        for _ in 0..2 {
            push_word(bytes, 0);
            push_word(bytes, 0);
        }
    }

    /// One decompressed EcoGame state with an empty unit table.
    fn state(
        version: u32,
        addons: u32,
        environment: u32,
        map_version: u32,
        sides: &[u32],
    ) -> Vec<u8> {
        let mut bytes = state_maps(version, addons, environment, map_version, sides);
        push_word(&mut bytes, 0);
        push_word(&mut bytes, 0);
        push_word(&mut bytes, UNIT_TABLE_VERSION);
        empty_path_set(&mut bytes);
        bytes
    }

    /// One synthetic unit record with real-like transform flags and non-zero bins/connections.
    struct TestUnit {
        /// Transform presence bits: bit 0 scale, bit 1 rotation, bit 2 position, bit 3 reserved.
        flags: u16,
        /// Scale written when bit 0 is set.
        scale: f32,
        /// Rotation matrix written when bit 1 is set.
        rotation: [f32; 9],
        /// Position written when bit 2 is set.
        position: [f32; 3],
        /// `(key, value)` bins written after the transform.
        bins: Vec<(u32, i32)>,
        /// Connected unit slots written after the bins.
        connections: Vec<u32>,
    }

    /// Build a `v17` state with real-like unit flags, distinct non-zero bins and connections.
    ///
    /// The transform payload is written from the flags with no fixed prefix: `0x000e` has 12
    /// floats (rotation + position), `0x000c` has 3 (position), and `0x0008` has none. Non-zero
    /// bin/connection data makes a misaligned walk fail instead of landing on zero padding.
    fn state_with_transform_units(units: &[TestUnit]) -> Vec<u8> {
        let mut bytes = state_maps(17, 0, 0x6BEC_5DFF, 4, &[128]);
        push_word(&mut bytes, units.len() as u32);
        push_word(&mut bytes, units.len() as u32);
        push_word(&mut bytes, UNIT_TABLE_VERSION);
        for (slot, unit) in units.iter().enumerate() {
            push_word(&mut bytes, slot as u32);
            push_word(&mut bytes, 0xCF25_1A6B + slot as u32);
            push_word(&mut bytes, 0x534D_0011 + slot as u32);
            push_word(&mut bytes, 0); // graphics group
            push_word(&mut bytes, 0); // graphics state
            push_word(&mut bytes, 0); // map X
            push_word(&mut bytes, 0); // map Y
            bytes.extend_from_slice(&unit.flags.to_be_bytes());
            let push_float = |bytes: &mut Vec<u8>, value: f32| {
                bytes.extend_from_slice(&value.to_bits().to_be_bytes());
            };
            if unit.flags & 1 != 0 {
                push_float(&mut bytes, unit.scale);
            }
            if unit.flags & 2 != 0 {
                for value in unit.rotation {
                    push_float(&mut bytes, value);
                }
            }
            if unit.flags & 4 != 0 {
                for value in unit.position {
                    push_float(&mut bytes, value);
                }
            }
            // Observed control block: two zero words, then -1 and zero.
            for word in [0u32, 0, u32::MAX, 0] {
                push_word(&mut bytes, word);
            }
            push_word(&mut bytes, unit.bins.len() as u32);
            for (key, value) in &unit.bins {
                push_word(&mut bytes, *key);
                push_word(&mut bytes, *value as u32);
            }
            push_word(&mut bytes, unit.connections.len() as u32);
            for connection in &unit.connections {
                push_word(&mut bytes, *connection);
            }
        }
        empty_path_set(&mut bytes);
        bytes
    }

    /// Two decompressed EcoGame units carrying `flags` transform payload, 22 distinct bins each and a
    /// non-zero connection. The non-zero bin/connection payload keeps a fixed-prefix walker from
    /// landing on zero padding, so the round-trip test also fails with the old `2 +` formula.
    fn state_with_unit(flags: u16) -> Vec<u8> {
        let unit = |slot: u32, position: [f32; 3]| TestUnit {
            flags,
            scale: 2.0,
            rotation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
            position,
            bins: (0..22)
                .map(|bin| (0x2000_0000 + slot * 32 + bin, bin as i32 - 11))
                .collect(),
            connections: vec![1 - slot],
        };
        state_with_transform_units(&[unit(0, [10.0, 20.0, 30.0]), unit(1, [40.0, 50.0, 60.0])])
    }

    /// Expected nearest-neighbour value of one destination cell.
    fn expected_value(source_side: u32, target_side: u32, map_index: u32, x: u32, y: u32) -> i32 {
        let ratio = u32::max(source_side, target_side) / u32::min(source_side, target_side);
        let (sx, sy) = if target_side >= source_side {
            (x / ratio, y / ratio)
        } else {
            (x * ratio, y * ratio)
        };
        (sx * 7 + sy * 3 + map_index) as i32
    }

    #[test]
    fn unit_and_path_tail_records_survive_the_resize() {
        for flags in [0u16, 7, 0x000c, 0x000e] {
            let original = state_with_unit(flags);
            let original_walk = walk_state_maps(&original).expect("unit fixture validates");
            let resized = resize_state_maps(&original, 512).expect("resize with a unit tail");
            let walk = walk_state_maps(&resized).expect("resized unit tail validates");
            assert_eq!(walk.maps[0].side, 512);
            assert_eq!(
                &resized[walk.maps_end..],
                &original[original_walk.maps_end..],
                "the unit/path-set tail is copied verbatim"
            );
            let independent = crate::sc_properties::region_state::read_state(&resized)
                .expect("independent reader accepts the unit tail");
            assert_eq!(independent.units.len(), 2, "flags {flags}");
            if flags & 1 != 0 {
                assert!(
                    independent.units.iter().all(|unit| unit.scale == 2.0),
                    "flags {flags}"
                );
            }
            if flags & 4 != 0 {
                assert_eq!(independent.units[0].position, [10.0, 20.0, 30.0]);
                assert_eq!(independent.units[1].position, [40.0, 50.0, 60.0]);
            }
        }
    }

    #[test]
    fn real_unit_transform_flags_walk_and_resize_with_the_reference_reader() {
        let identity = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
        let units = [
            TestUnit {
                // Region/city units: rotation (9) + position (3), bit 3 reserved → 12 floats.
                flags: 0x000e,
                scale: 1.0,
                rotation: identity,
                position: [-3.0, 3.0, -211.0],
                bins: (0..22)
                    .map(|bin| (0x1000_0000u32 + bin * 7, bin as i32 - 11))
                    .collect(),
                connections: vec![1],
            },
            TestUnit {
                // City telemetry: position (3), bit 3 reserved → 3 floats.
                flags: 0x000c,
                scale: 1.0,
                rotation: identity,
                position: [0.5, 0.5, 0.0],
                bins: vec![(0xCAFE_0001, 42), (0xCAFE_0002, -7)],
                connections: vec![0],
            },
            TestUnit {
                // Controller: reserved bit 3 only → no transform floats.
                flags: 0x0008,
                scale: 1.0,
                rotation: identity,
                position: [0.0; 3],
                bins: Vec::new(),
                connections: Vec::new(),
            },
        ];
        let original = state_with_transform_units(&units);
        let reference = crate::sc_properties::region_state::read_state(&original)
            .expect("reference reader accepts real-like unit flags");
        assert_eq!(reference.units.len(), 3);
        assert_eq!(reference.units[0].rotation, identity);
        assert_eq!(reference.units[0].position, [-3.0, 3.0, -211.0]);
        assert_eq!(reference.units[1].position, [0.5, 0.5, 0.0]);
        assert_eq!(reference.units[2].position, [0.0; 3]);

        let original_walk = walk_state_maps(&original).expect(
            "real-like flags must not shift the bin/connection walk: 0x000e=12, 0x000c=3, 0x0008=0 floats",
        );
        assert_eq!(state_map_sides(&original), Ok(vec![128]));

        let resized = resize_state_maps(&original, 512).expect("real-like unit tail resizes");
        let resized_walk = walk_state_maps(&resized).expect("resized unit tail validates");
        assert_eq!(
            &resized[resized_walk.maps_end..],
            &original[original_walk.maps_end..],
            "the real-like unit/path-set tail is copied verbatim"
        );
        let after = crate::sc_properties::region_state::read_state(&resized)
            .expect("reference reader accepts the resized state");
        assert_eq!(after.units.len(), 3);
        assert_eq!(after.units[0].position, [-3.0, 3.0, -211.0]);
        assert_eq!(after.units[1].position, [0.5, 0.5, 0.0]);
    }

    #[test]
    fn upscales_every_map_by_the_integer_ratio_and_preserves_the_rest() {
        for (version, addons) in [(17, 0), (18, 2), (20, 18)] {
            for map_version in [3, 4] {
                let original = state(version, addons, 0x6BEC_5DFF, map_version, &[128, 128]);
                assert_eq!(
                    city_state_layout(&original).map(|layout| layout.first_map_side),
                    Ok(Some(128)),
                    "the fixture is a valid 128 state"
                );
                let resized = resize_state_maps(&original, 512).expect("128 -> 512 resizes");
                let walk = walk_state_maps(&resized).expect("resized state validates");
                assert_eq!(walk.maps.len(), 2);
                assert!(walk.maps.iter().all(|map| map.side == 512));
                assert_eq!(
                    city_state_layout(&resized).map(|layout| layout.first_map_side),
                    Ok(Some(512))
                );
                // The header and the tail are untouched.
                let original_walk = walk_state_maps(&original).expect("fixture validates");
                assert_eq!(
                    &resized[..original_walk.maps_start],
                    &original[..original_walk.maps_start]
                );
                assert_eq!(
                    &resized[walk.maps_end..],
                    &original[original_walk.maps_end..]
                );
                // Every cell is the nearest-neighbour sample of the source grid.
                for (index, map) in walk.maps.iter().enumerate() {
                    for y in 0..512 {
                        for x in 0..512 {
                            let offset = map.cells + ((y * 512 + x) as usize) * 4;
                            let value = i32::from_be_bytes(
                                resized[offset..offset + 4].try_into().expect("cell"),
                            );
                            assert_eq!(
                                value,
                                expected_value(128, 512, index as u32, x, y),
                                "map {index} cell ({x}, {y})"
                            );
                        }
                    }
                }
                // An independent reader accepts the resized state and its checksums.
                let independent =
                    crate::sc_properties::region_state::read_state(&resized).expect("independent");
                assert_eq!(independent.maps.len(), 2);
                assert!(independent.maps.iter().all(|map| map.size == 512));
                for (x, y) in [(0_usize, 0_usize), (1, 1), (100, 300), (511, 511)] {
                    assert_eq!(
                        independent.maps[0].values[y * 512 + x],
                        expected_value(128, 512, 0, x as u32, y as u32)
                    );
                }
            }
        }
    }

    #[test]
    fn downscales_by_the_integer_ratio() {
        let original = state(20, 0, 0xE11F_2425, 4, &[256]);
        let resized = resize_state_maps(&original, 128).expect("256 -> 128 resizes");
        let walk = walk_state_maps(&resized).expect("resized state validates");
        assert_eq!(walk.maps[0].side, 128);
        assert_eq!(
            city_state_layout(&resized).map(|layout| layout.first_map_side),
            Ok(Some(128))
        );
        let independent =
            crate::sc_properties::region_state::read_state(&resized).expect("independent");
        for y in 0..128 {
            for x in 0..128 {
                assert_eq!(
                    independent.maps[0].values[(y * 128 + x) as usize],
                    x * 2 * 7 + y * 2 * 3
                );
            }
        }
    }

    #[test]
    fn a_state_already_at_the_target_side_is_byte_identical() {
        for sides in [vec![], vec![512], vec![512, 512]] {
            let original = state(20, 18, 0x6BEC_5DFF, 4, &sides);
            assert_eq!(
                resize_state_maps(&original, 512),
                Ok(original.clone()),
                "no map changes, so the bytes must not change"
            );
        }
    }

    #[test]
    fn the_transform_is_idempotent() {
        let original = state(17, 0, 0x6BEC_5DFF, 4, &[128, 128]);
        let once = resize_state_maps(&original, 512).expect("resize");
        let twice = resize_state_maps(&once, 512).expect("resize again");
        assert_eq!(twice, once);
    }

    #[test]
    fn an_unsupported_target_side_is_refused() {
        let original = state(20, 0, 0xE11F_2425, 4, &[128]);
        for side in [0, 32, 48, 4096] {
            assert_eq!(
                resize_state_maps(&original, side),
                Err(CityStateError::UnsupportedTargetMapSide { side }),
                "target side {side}"
            );
        }
    }

    #[test]
    fn a_corrupt_checksum_is_refused_instead_of_resampled() {
        let mut original = state(20, 0, 0xE11F_2425, 4, &[128]);
        let walk = walk_state_maps(&original).expect("fixture validates");
        // The checksum follows the map values; corrupt its low byte.
        let checksum = walk.maps[0].cells + 128 * 128 * 4;
        original[checksum + 7] ^= 0xFF;
        assert!(matches!(
            resize_state_maps(&original, 512),
            Err(CityStateError::MapSumMismatch { .. })
        ));
    }

    #[test]
    fn a_truncated_or_foreign_tail_is_refused() {
        let full = state(17, 0, 0x6BEC_5DFF, 4, &[128]);
        for cut in [8, 20, 40, 64] {
            assert!(
                resize_state_maps(&full[..full.len() - cut], 512).is_err(),
                "a state cut by {cut} bytes must not be resized"
            );
        }
        let mut foreign = full;
        // The tail is 15 words; the path-set version is its fourth word.
        let path_version = foreign.len() - 15 * 4 + 3 * 4;
        foreign[path_version..path_version + 4].copy_from_slice(&7_u32.to_be_bytes());
        assert_eq!(
            resize_state_maps(&foreign, 512),
            Err(CityStateError::UnsupportedPathSet { version: 7 })
        );
    }

    #[test]
    fn a_state_above_the_resized_bound_is_refused_before_allocating() {
        let original = state(17, 0, 0x6BEC_5DFF, 4, &[128; 40]);
        assert!(matches!(
            resize_state_maps(&original, 2048),
            Err(CityStateError::StateTooLarge { .. })
        ));
    }
}
