#![forbid(unsafe_code)]

//! City EGB Global Resource Bin Table deposit tiers.
//!
//! Neither `SimCity.exe` nor the ERZ scripts compute `HasCoal` (`0x5A068F86`), `HasOre`
//! (`0x4FAD14C9`) or `HasOil` (`0x6AAD3F41`) from EcoMaps at runtime: retail cities pre-bake the
//! `0..=3` deposit tier ratings into the **City EGB Global Resource Bin Table** inside the zones
//! stock tail and mirror them onto region cluster marker units. Synthesized city states therefore
//! need their global deposit bins populated from the state's deposit EcoMaps, or the game reports
//! missing deposits and leaves the "Coal under your city" unlock locked.
//!
//! # Zones stock framing (big-endian)
//!
//! The zones stock slice starts immediately after Zone 0's `side × [row, 0, side]` rows:
//!
//! - **Zone 0 remainder**: `u32 bin_count`, `bin_count × 8 B`, then `24` trailing bytes
//!   (`28 B` when `bin_count == 0`).
//! - **Zones 1..=3** (three zones): each is `slot: u32`, `id: u32`, `row_count: u32`,
//!   `row_count × 12 B`, `bin_count: u32`, `bin_count × 8 B`, then `24` trailing bytes (`40 B`
//!   each when `row_count == 0` and `bin_count == 0`, landing at `+148`).
//! - **Global Resource Bin Table**: `u32 bin_count` (must be `<=` [`MAX_GLOBAL_BINS`] = `0x3FFF`,
//!   matching `GB::ReadBins` `FUN_00607330`; retail v17 has `2426` bins), followed by
//!   `bin_count × { id: u32, amount: i32 }`. The table contains [`HAS_OIL_BIN_ID`],
//!   [`HAS_COAL_BIN_ID`] and [`HAS_ORE_BIN_ID`]; the retail donor also carries trailing bytes
//!   after the table, so the walker never assumes the table ends the slice.
//!
//! The walker parses all four zones structurally and matches bin entries by id across
//! `0..bin_count`; no fixed byte index is ever assumed.
//!
//! # Claim rating
//!
//! [`DepositBinTiers::from_state_maps`] projects each deposit EcoMap (`0xD779C976` coal,
//! `0xD74AF22B` ore, `0x76D10FF2` oil) through the single-source
//! [`claim_rating_from_words`] helper shared with `schema4::deposits` (`0` for an all-zero or
//! absent map, otherwise `round(3 × mean / 65534)` clamped to `1..=3`).

use crate::schema4::RETAIL_MAX_CLAIM_RATING;
use crate::schema4::deposits::claim_rating_from_words;

use super::state::{DEPOSIT_ORDER, StateError, StateMap};
use super::state_tail::ZONE_TYPE;

/// `HasCoal` global resource bin id (coal deposit tier).
pub const HAS_COAL_BIN_ID: u32 = 0x5A06_8F86;
/// `HasOre` global resource bin id (ore deposit tier).
pub const HAS_ORE_BIN_ID: u32 = 0x4FAD_14C9;
/// `HasOil` global resource bin id (oil deposit tier).
pub const HAS_OIL_BIN_ID: u32 = 0x6AAD_3F41;
/// `HasWater` global resource bin id (water deposit tier; mirrored onto region markers).
pub const HAS_WATER_BIN_ID: u32 = 0x6AA4_AD48;
/// Maximum bin count accepted by the game's bin-table reader (`GB::ReadBins`, `0x3FFF`).
pub const MAX_GLOBAL_BINS: usize = 0x3FFF;

/// Trailing bytes after every zone's bin table (zone 0 remainder and zones 1..=3).
const ZONE_TRAILER_BYTES: usize = 24;
/// Byte width of one `(id: u32, amount: i32)` bin entry.
const BIN_ENTRY_BYTES: usize = 8;
/// Byte width of one `[row, 0, side]` zone row record.
const ZONE_ROW_BYTES: usize = 12;
/// Zone section header words before the row count: `[4, 4, 3, 0, ZONE_TYPE]`.
const ZONE_HEADER_WORDS: [u32; 5] = [4, 4, 3, 0, ZONE_TYPE];
/// Zone section header size in bytes (five fixed words plus the row-count word).
const ZONE_HEADER_BYTES: usize = 24;

/// Per-city deposit tiers carried by the three deposit bins of the Global Resource Bin Table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DepositBinTiers {
    /// Coal deposit tier (`HasCoal`, `0..=3`).
    pub coal: u8,
    /// Ore deposit tier (`HasOre`, `0..=3`).
    pub ore: u8,
    /// Oil deposit tier (`HasOil`, `0..=3`).
    pub oil: u8,
}

impl DepositBinTiers {
    /// Tiers with every deposit at `0` (no deposit maps or all-zero maps).
    pub const ZERO: Self = Self {
        coal: 0,
        ore: 0,
        oil: 0,
    };

    /// Project the three deposit-bin tiers from a state's EcoMaps.
    ///
    /// Reads coal (`0xD779C976`), ore (`0xD74AF22B`) and oil (`0x76D10FF2`) from the 33-layer
    /// state maps through [`claim_rating_from_words`]. A missing deposit map has no words and
    /// projects to `0`.
    pub fn from_state_maps(maps: &[StateMap]) -> Self {
        let rating = |id: u32| {
            maps.iter()
                .find(|map| map.id == id)
                .map(|map| claim_rating_from_words(&map.values))
                .unwrap_or(0)
        };
        Self {
            coal: rating(DEPOSIT_ORDER[0]),
            ore: rating(DEPOSIT_ORDER[1]),
            oil: rating(DEPOSIT_ORDER[2]),
        }
    }

    /// Whether every deposit-bin tier is `0`.
    pub const fn is_zero(self) -> bool {
        self.coal == 0 && self.ore == 0 && self.oil == 0
    }
}

/// Byte offsets of the `amount` fields of the three deposit bins inside a zones stock slice.
#[derive(Debug, Clone, Copy)]
struct DepositBinOffsets {
    coal: usize,
    ore: usize,
    oil: usize,
}

/// Bounded big-endian cursor over a zones stock slice.
struct StockCursor<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> StockCursor<'a> {
    /// Start a cursor at byte 0 of `bytes`.
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, position: 0 }
    }

    /// Borrow the next `count` bytes or fail closed with [`StateError::Truncated`].
    fn take(&mut self, count: usize) -> Result<&'a [u8], StateError> {
        let end = self
            .position
            .checked_add(count)
            .ok_or(StateError::Truncated {
                offset: self.bytes.len(),
            })?;
        let slice = self
            .bytes
            .get(self.position..end)
            .ok_or(StateError::Truncated {
                offset: self.bytes.len(),
            })?;
        self.position = end;
        Ok(slice)
    }

    /// Skip `count` bytes or fail closed with [`StateError::Truncated`].
    fn skip(&mut self, count: usize) -> Result<(), StateError> {
        self.take(count).map(|_| ())
    }

    /// Read one big-endian `u32`.
    fn word(&mut self) -> Result<u32, StateError> {
        let chunk = self.take(4)?;
        let bytes: [u8; 4] = chunk.try_into().map_err(|_| StateError::Truncated {
            offset: self.bytes.len(),
        })?;
        Ok(u32::from_be_bytes(bytes))
    }

    /// Consume one bin table (`bin_count` bounded by [`MAX_GLOBAL_BINS`], then `bin_count × 8 B`).
    fn skip_bins(&mut self, field: &'static str) -> Result<(), StateError> {
        let count = self.word()? as usize;
        if count > MAX_GLOBAL_BINS {
            return Err(StateError::CountOutOfBounds {
                field,
                value: count,
                bound: MAX_GLOBAL_BINS,
            });
        }
        let bytes = count
            .checked_mul(BIN_ENTRY_BYTES)
            .ok_or(StateError::Truncated {
                offset: self.bytes.len(),
            })?;
        self.skip(bytes)
    }
}

/// Walk the four zone remainders structurally and locate the three deposit bin amount fields in
/// the Global Resource Bin Table.
///
/// # Errors
///
/// Returns [`StateError::Truncated`] when any zone, bin table or entry ends early,
/// [`StateError::CountOutOfBounds`] when a bin table count exceeds [`MAX_GLOBAL_BINS`],
/// [`StateError::MalformedStateTail`] on a duplicate deposit bin id, and
/// [`StateError::MissingDepositBin`] when any of the three deposit ids is absent.
fn locate_deposit_bins(zones_stock: &[u8]) -> Result<DepositBinOffsets, StateError> {
    let mut cursor = StockCursor::new(zones_stock);
    // Zone 0 remainder: bin table then 24 trailing bytes.
    cursor.skip_bins("zone0_bins")?;
    cursor.skip(ZONE_TRAILER_BYTES)?;
    // Zones 1..=3: slot/id/row_count, rows, bin table, 24 trailing bytes.
    for zone in 1..=3 {
        let _slot = cursor.word()?;
        let _id = cursor.word()?;
        let row_count = cursor.word()? as usize;
        let row_bytes = row_count
            .checked_mul(ZONE_ROW_BYTES)
            .ok_or(StateError::Truncated {
                offset: zones_stock.len(),
            })?;
        cursor.skip(row_bytes)?;
        let field = match zone {
            1 => "zone1_bins",
            2 => "zone2_bins",
            _ => "zone3_bins",
        };
        cursor.skip_bins(field)?;
        cursor.skip(ZONE_TRAILER_BYTES)?;
    }
    let bin_count = cursor.word()? as usize;
    if bin_count > MAX_GLOBAL_BINS {
        return Err(StateError::CountOutOfBounds {
            field: "global_bins",
            value: bin_count,
            bound: MAX_GLOBAL_BINS,
        });
    }
    let mut offsets = DepositBinOffsets {
        coal: usize::MAX,
        ore: usize::MAX,
        oil: usize::MAX,
    };
    for _ in 0..bin_count {
        let id_offset = cursor.position;
        let id = cursor.word()?;
        let amount_offset = cursor.position;
        cursor.word()?;
        let slot = match id {
            HAS_COAL_BIN_ID => Some(&mut offsets.coal),
            HAS_ORE_BIN_ID => Some(&mut offsets.ore),
            HAS_OIL_BIN_ID => Some(&mut offsets.oil),
            _ => None,
        };
        if let Some(slot) = slot {
            if *slot != usize::MAX {
                return Err(StateError::MalformedStateTail {
                    offset: id_offset,
                    detail: format!("duplicate deposit bin 0x{id:08X}"),
                });
            }
            *slot = amount_offset;
        }
    }
    let require = |offset: usize, id: u32| {
        if offset == usize::MAX {
            Err(StateError::MissingDepositBin { id })
        } else {
            Ok(offset)
        }
    };
    Ok(DepositBinOffsets {
        coal: require(offsets.coal, HAS_COAL_BIN_ID)?,
        ore: require(offsets.ore, HAS_ORE_BIN_ID)?,
        oil: require(offsets.oil, HAS_OIL_BIN_ID)?,
    })
}

/// Read the three deposit bin tiers from a zones stock slice whose offsets are already located.
fn read_tiers(
    zones_stock: &[u8],
    offsets: &DepositBinOffsets,
) -> Result<DepositBinTiers, StateError> {
    let read = |id: u32, offset: usize| -> Result<u8, StateError> {
        let chunk = zones_stock
            .get(
                offset..offset.checked_add(4).ok_or(StateError::Truncated {
                    offset: zones_stock.len(),
                })?,
            )
            .ok_or(StateError::Truncated {
                offset: zones_stock.len(),
            })?;
        let bytes: [u8; 4] = chunk.try_into().map_err(|_| StateError::Truncated {
            offset: zones_stock.len(),
        })?;
        let value = i32::from_be_bytes(bytes);
        match u8::try_from(value) {
            Ok(tier) if tier <= RETAIL_MAX_CLAIM_RATING => Ok(tier),
            _ => Err(StateError::DepositBinValueOutOfRange { id, value }),
        }
    };
    Ok(DepositBinTiers {
        coal: read(HAS_COAL_BIN_ID, offsets.coal)?,
        ore: read(HAS_ORE_BIN_ID, offsets.ore)?,
        oil: read(HAS_OIL_BIN_ID, offsets.oil)?,
    })
}

/// Validate one outgoing tier value (`0..=3`).
fn validate_tier(tier: u8) -> Result<(), StateError> {
    if usize::from(tier) > usize::from(RETAIL_MAX_CLAIM_RATING) {
        return Err(StateError::CountOutOfBounds {
            field: "deposit_tier",
            value: usize::from(tier),
            bound: usize::from(RETAIL_MAX_CLAIM_RATING),
        });
    }
    Ok(())
}

/// Write one deposit tier into the located amount slot of `zones_stock`.
fn write_tier(zones_stock: &mut [u8], offset: usize, tier: u8) -> Result<(), StateError> {
    validate_tier(tier)?;
    let len = zones_stock.len();
    let end = offset
        .checked_add(4)
        .ok_or(StateError::Truncated { offset: len })?;
    let slot = zones_stock
        .get_mut(offset..end)
        .ok_or(StateError::Truncated { offset: len })?;
    slot.copy_from_slice(&i32::from(tier).to_be_bytes());
    Ok(())
}

/// Read the `HasCoal`/`HasOre`/`HasOil` deposit tiers from a city zones stock slice.
///
/// Walks the four zones structurally (see the module framing) and matches global bin entries by
/// id; never assumes fixed byte indices.
///
/// # Errors
///
/// Returns [`StateError::Truncated`] for a short slice,
/// [`StateError::CountOutOfBounds`] when a bin table count exceeds [`MAX_GLOBAL_BINS`],
/// [`StateError::MissingDepositBin`] when any of the three deposit bin ids is absent,
/// [`StateError::MalformedStateTail`] on duplicate deposit bins, and
/// [`StateError::DepositBinValueOutOfRange`] when an observed value is outside `0..=3`.
pub fn read_city_zones_stock_deposit_bins(
    zones_stock: &[u8],
) -> Result<DepositBinTiers, StateError> {
    let offsets = locate_deposit_bins(zones_stock)?;
    read_tiers(zones_stock, &offsets)
}

/// Split a city zones section into its stock slice and declared zone side.
///
/// Validates the six-word zone header (`[4, 4, 3, 0, ZONE_TYPE, side]`) and the
/// `side × 12`-byte row block, returning the stock slice starting at Zone 0's bin table and
/// the declared side. This is the single owner of city zones framing: callers that need the
/// stock slice (deposit-tier read/patch, bootstrap state validation) must use it rather than
/// repeating the header or row-size literals.
///
/// # Errors
///
/// Returns [`StateError::Truncated`] when the header, rows or stock slice end early, and
/// [`StateError::MalformedStateTail`] when the fixed header words do not match.
pub fn city_zones_stock_slice(zones: &[u8]) -> Result<(&[u8], u32), StateError> {
    let len = zones.len();
    let header = zones
        .get(..ZONE_HEADER_BYTES)
        .ok_or(StateError::Truncated { offset: len })?;
    let (chunks, _) = header.as_chunks::<4>();
    let mut words = [0_u32; 6];
    for (word, chunk) in words.iter_mut().zip(chunks) {
        *word = u32::from_be_bytes(*chunk);
    }
    if words[..5] != ZONE_HEADER_WORDS {
        return Err(StateError::MalformedStateTail {
            offset: 0,
            detail: format!(
                "zone header words {:?}, expected {:?}",
                &words[..5],
                ZONE_HEADER_WORDS
            ),
        });
    }
    let side = words[5];
    let rows_bytes = (side as usize)
        .checked_mul(ZONE_ROW_BYTES)
        .ok_or(StateError::Truncated { offset: len })?;
    let stock_offset = ZONE_HEADER_BYTES
        .checked_add(rows_bytes)
        .ok_or(StateError::Truncated { offset: len })?;
    if stock_offset >= len {
        return Err(StateError::Truncated { offset: len });
    }
    Ok((&zones[stock_offset..], side))
}

/// Write the `HasCoal`/`HasOre`/`HasOil` deposit tiers into a city zones stock slice.
///
/// Walks the four zones structurally and writes the three deposit bin amounts in place, leaving
/// every other byte untouched.
///
/// # Errors
///
/// Returns the same structural errors as [`read_city_zones_stock_deposit_bins`], plus
/// [`StateError::CountOutOfBounds`] when a supplied tier exceeds the retail `0..=3` range.
pub fn patch_city_zones_stock_deposit_bins(
    zones_stock: &mut [u8],
    tiers: DepositBinTiers,
) -> Result<(), StateError> {
    validate_tier(tiers.coal)?;
    validate_tier(tiers.ore)?;
    validate_tier(tiers.oil)?;
    let offsets = locate_deposit_bins(zones_stock)?;
    write_tier(zones_stock, offsets.coal, tiers.coal)?;
    write_tier(zones_stock, offsets.ore, tiers.ore)?;
    write_tier(zones_stock, offsets.oil, tiers.oil)?;
    Ok(())
}
