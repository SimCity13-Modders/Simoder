#![forbid(unsafe_code)]

//! EcoGame unit records, unit-table encoding and unit template loading.
//!
//! # Unit table layout (big-endian; verified byte-exact on 11 donor/Caspiar states)
//!
//! `u32 count`, `u32 max_slots`, `u32 version (= 13)`, then `count` records in slot order:
//!
//! ```text
//! u32 slot, u32 id, u32 uid, u32 graphics_group, u32 graphics_state
//! f32 map_x, f32 map_y                    // (position + half) / (2 * half)
//! u16 flags                               // bit0 scale, bit1 rotation, bit2 position, bit3 set (8/12/14)
//! [f32 scale] if flags & 1
//! [f32 x 9 rotation] if flags & 2
//! [f32 x 3 position] if flags & 4
//! 4 x u32 control16
//! u32 bin_count, bin_count x (u32 key, i32 value)
//! u32 connection_count, connection_count x u32 slot
//! ```
//!
//! The shipped 8 km city table is generated at runtime from installed state templates
//! ([`super::state_templates::donor_city_units_raw`]): parsing it and re-encoding through
//! [`UnitTable::encode`] reproduces the 16,220-byte block byte-for-byte (pinned by
//! `tests/schema4_egb_pathset.rs`). Region unit tables from the Caspiar multi-city reference are
//! built from templates extracted from installed game data (see `super::game_data`) plus the
//! normalized city base records.
//!
//! `map_x`/`map_y` use `half = 4096` for an 8 km city state and `half = 1024` for the region
//! state (both measured on the shipped donor/Caspiar states); synthesized city units normalize by
//! the city's own box half (`width / 2`, see `RegionCityPlacement::box_half_meters`). Site-bound
//! units carry the site uid in the `0x29BFE583` bin; all other bins are cloned from the template
//! unchanged.
//!
//! # Template provenance and licence
//!
//! No EA unit bytes are stored in the repository. The twelve Caspiar template records (Great-Works
//! site, cluster/pair markers, region auxiliaries and the regional link template) are extracted at
//! runtime from the installed `SimCityData/SimCityDataEP1.package` by
//! [`super::game_data::extract_unit_templates`]; only the required family ids, variants, source
//! state instances and unit slots are committed. If game data is unavailable, template loading
//! fails closed with [`UnitError::GameDataUnavailable`]; mods without authored roads never need
//! templates. See `tools/region_units/README.md` for the extraction/verification procedure and
//! `THIRD_PARTY_NOTICES.md` for the licence position.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use parking_lot::Mutex;
use thiserror::Error;

use super::state_templates::donor_city_units_raw;

/// Unit-table version word (`13`).
pub const UNIT_TABLE_VERSION: u32 = 13;
/// Site uid bin key (`0x29BFE583`): value is the city or Great Works site uid.
pub const SITE_UID_BIN_KEY: u32 = 0x29BF_E583;
/// Map-coordinate half extent used by region-state unit records (`1024` m; Caspiar region).
pub const REGION_UNIT_MAP_HALF: f32 = 1024.0;
/// Map-coordinate half extent used by 8 km city-state unit records (`4096` m; shipped donor).
pub const CITY_UNIT_MAP_HALF: f32 = 4096.0;
/// Unit flag: scale field present.
pub const UNIT_FLAG_SCALE: u16 = 0x0001;
/// Unit flag: rotation matrix present.
pub const UNIT_FLAG_ROTATION: u16 = 0x0002;
/// Unit flag: position present.
pub const UNIT_FLAG_POSITION: u16 = 0x0004;
/// Unit flag set in all donor/Caspiar records (`flags = 8` controller, `12` telemetry, `14` others).
pub const UNIT_FLAG_RESERVED8: u16 = 0x0008;
/// Identity 3x3 rotation used for untransformed or axis-aligned units.
pub const IDENTITY_ROTATION: [f32; 9] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];

/// One decoded unit record (fields of the on-disk record except the slot index).
#[derive(Debug, Clone, PartialEq)]
pub struct UnitRecord {
    /// Unit property id, e.g. `0x4109A3CD`.
    pub id: u32,
    /// Unique unit id within the state (save references).
    pub uid: u32,
    /// Graphics group.
    pub graphics_group: u32,
    /// Graphics state.
    pub graphics_state: u32,
    /// Normalized map X coordinate.
    pub map_x: f32,
    /// Normalized map Y coordinate.
    pub map_y: f32,
    /// Transform presence flags (`UNIT_FLAG_*`).
    pub flags: u16,
    /// Uniform scale (`1.0` when absent).
    pub scale: f32,
    /// Row-major 3x3 rotation (`IDENTITY_ROTATION` when absent).
    pub rotation: [f32; 9],
    /// Position in state-local metres (`[0,0,0]` when absent).
    pub position: [f32; 3],
    /// Opaque 16-byte control block stored after the transform.
    pub control16: [u32; 4],
    /// `(key, value)` bins in record order.
    pub bins: Vec<(u32, i32)>,
    /// Connected unit slots (indices into the same unit table).
    pub connections: Vec<u32>,
}

/// A parsed unit table: records in slot order.
#[derive(Debug, Clone, PartialEq)]
pub struct UnitTable {
    /// Unit records; record index is the slot index.
    pub units: Vec<UnitRecord>,
}

/// A parsed unit table that preserves sparse retail slot numbers.
///
/// Retail states can free units, leaving holes in the slot space (`max_slots > count`).
/// [`SparseUnitTable::parse_prefix`] accepts those tables in strictly increasing slot order;
/// `table.units` is dense in record order and `slots[i]` is the declared slot of
/// `table.units[i]`. Native retail states keep their sparse slots; callers that rewrite a table
/// map each declared slot through [`SparseUnitTable::slot_index`] before compacting or
/// re-encoding it.
#[derive(Debug, Clone, PartialEq)]
pub struct SparseUnitTable {
    /// Dense records in record order; not necessarily `record index == slot`.
    pub table: UnitTable,
    /// Authored slot declared by each record in `table.units` (strictly increasing).
    pub slots: Vec<u32>,
    /// Authored `max_slots` word (`count <= max_slots`).
    pub max_slots: u32,
}

impl SparseUnitTable {
    /// Parse one unit table that may declare sparse slot numbers.
    ///
    /// Records must be in strictly increasing slot order, every declared slot must be below
    /// `max_slots`, and uids must be unique. Returns the table and the bytes consumed; trailing
    /// bytes (EcoPathSet and zones of an EGB state tail) are left for the caller.
    ///
    /// # Errors
    ///
    /// Returns the record errors plus [`UnitError::Version`], [`UnitError::MaxSlotsTooSmall`],
    /// [`UnitError::SparseSlotOrder`], [`UnitError::SlotOutOfRange`] and
    /// [`UnitError::DuplicateUid`].
    pub fn parse_prefix(raw: &[u8]) -> Result<(Self, usize), UnitError> {
        let mut cursor = UnitCursor::new(raw);
        let count = cursor.read_u32()?;
        let max_slots = cursor.read_u32()?;
        let version = cursor.read_u32()?;
        if version != UNIT_TABLE_VERSION {
            return Err(UnitError::Version { actual: version });
        }
        if max_slots < count {
            return Err(UnitError::MaxSlotsTooSmall { count, max_slots });
        }
        let mut units = Vec::with_capacity(count as usize);
        let mut slots = Vec::with_capacity(count as usize);
        let mut seen = std::collections::HashSet::with_capacity(count as usize);
        let mut previous: Option<u32> = None;
        for index in 0..count {
            let (slot, record) = cursor.read_record()?;
            if slot >= max_slots {
                return Err(UnitError::SlotOutOfRange {
                    index,
                    slot,
                    max_slots,
                });
            }
            if previous.is_some_and(|previous| slot <= previous) {
                return Err(UnitError::SparseSlotOrder { index, slot });
            }
            previous = Some(slot);
            record.validate()?;
            if !seen.insert(record.uid) {
                return Err(UnitError::DuplicateUid { uid: record.uid });
            }
            units.push(record);
            slots.push(slot);
        }
        Ok((
            Self {
                table: UnitTable { units },
                slots,
                max_slots,
            },
            raw.len() - cursor.remaining(),
        ))
    }

    /// Dense record index of authored `slot`, if the slot is occupied.
    pub fn slot_index(&self, slot: u32) -> Option<usize> {
        self.slots.binary_search(&slot).ok()
    }

    /// Encode this sparse table: `[count, max_slots, 13]` then each record at its authored slot.
    ///
    /// Unlike [`UnitTable::encode`], the header carries the authored `max_slots` and each record
    /// writes its authored slot word, so sparse retail layouts (for example 157 records in 158
    /// slots with one free slot) round-trip byte-for-byte through [`Self::parse_prefix`].
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        push_u32(&mut out, self.table.units.len() as u32);
        push_u32(&mut out, self.max_slots);
        push_u32(&mut out, UNIT_TABLE_VERSION);
        for (&slot, unit) in self.slots.iter().zip(&self.table.units) {
            out.extend_from_slice(&unit.encode(slot));
        }
        out
    }
}

/// Unit record/table/template error.
#[derive(Debug, Error)]
pub enum UnitError {
    /// The unit table or record ended early.
    #[error("unit table truncated at byte {offset}")]
    Truncated {
        /// First byte past the available buffer.
        offset: usize,
    },
    /// The unit table version word is not 13.
    #[error("unit table version {actual} is unsupported (expected {UNIT_TABLE_VERSION})")]
    Version {
        /// Observed version word.
        actual: u32,
    },
    /// The table header `max_slots` is smaller than the record count.
    #[error("unit table max_slots {max_slots} is smaller than unit count {count}")]
    MaxSlotsTooSmall {
        /// Record count word.
        count: u32,
        /// Maximum slot count word.
        max_slots: u32,
    },
    /// A record's slot word is not its table index.
    #[error("unit record {index} declares slot {slot}; records must be in contiguous slot order")]
    SlotOrder {
        /// Record index.
        index: u32,
        /// Declared slot word.
        slot: u32,
    },
    /// A record's slot word is not in strictly increasing order in a sparse table.
    #[error(
        "unit record {index} declares slot {slot}; sparse records must be in strictly increasing slot order"
    )]
    SparseSlotOrder {
        /// Record index.
        index: u32,
        /// Declared slot word.
        slot: u32,
    },
    /// A record's slot word is outside the table's `max_slots`.
    #[error("unit record {index} declares slot {slot}; max_slots is {max_slots}")]
    SlotOutOfRange {
        /// Record index.
        index: u32,
        /// Declared slot word.
        slot: u32,
        /// Declared maximum slot count.
        max_slots: u32,
    },
    /// Two records share a uid.
    #[error("unit table has duplicate uid {uid}")]
    DuplicateUid {
        /// Duplicated uid.
        uid: u32,
    },
    /// A record uses flag bits above `0x000F`.
    #[error("unit {uid} flags 0x{flags:04X} use unsupported bits above 0x000F")]
    UnsupportedFlags {
        /// Unit uid.
        uid: u32,
        /// Observed flags.
        flags: u16,
    },
    /// A record transform contains a non-finite value.
    #[error("unit {uid} has non-finite transform data")]
    NonFiniteTransform {
        /// Unit uid.
        uid: u32,
    },
    /// A bin/connection count exceeds the remaining buffer.
    #[error("unit {uid} {field} count {count} exceeds the remaining bytes")]
    CountExceedsBuffer {
        /// Unit uid.
        uid: u32,
        /// Field name.
        field: &'static str,
        /// Declared count.
        count: u32,
    },
    /// Bytes remain after the declared records.
    #[error("unit table has {0} trailing bytes after the last record")]
    TrailingBytes(usize),
    /// No usable SimCity `SimCityData` directory / required game resources are available to
    /// extract the unit templates at runtime.
    #[error("SimCity game data is unavailable for runtime unit templates: {0}")]
    GameDataUnavailable(String),
    /// Reading or decoding a required game-data resource failed during template extraction.
    #[error("unit template/state extraction from game data failed: {0}")]
    GameData(String),
    /// A required template is missing from the asset.
    #[error(
        "unit template 0x{family:08X}/{variant} is missing from the loaded region unit templates"
    )]
    MissingTemplate {
        /// Unit id / family.
        family: u32,
        /// Template variant (bin variant for cluster markers; 0 otherwise).
        variant: u32,
    },
    /// A count exceeds the u32 slot range.
    #[error("unit count {0} exceeds the u32 slot range")]
    CountOverflow(usize),
    /// A site uid cannot be stored as a positive `i32` in the `0x29BFE583` bin.
    #[error(
        "site uid {site_uid} cannot be represented as a positive i32 site bin (max 2147483647)"
    )]
    SiteUidOutOfRange {
        /// Rejected site uid.
        site_uid: u32,
    },
    /// The requested internal-unit uid block cannot hold the table's internal units below
    /// `i32::MAX`.
    #[error("internal unit uid block at 0x{base:08X} cannot hold the table's internal units")]
    InternalUidSpace {
        /// First uid of the reserved block.
        base: u32,
    },
    /// An internal unit uid would collide with a site uid or another internal uid.
    #[error("internal unit uid 0x{uid:08X} collides with a site uid or another internal uid")]
    InternalUidCollision {
        /// Colliding uid.
        uid: u32,
    },
}

/// Normalized map coordinates `((x + half) / (2 * half), (y + half) / (2 * half))`.
pub fn map_xy(position: [f32; 3], half: f32) -> [f32; 2] {
    [
        (position[0] + half) / (2.0 * half),
        (position[1] + half) / (2.0 * half),
    ]
}

impl UnitRecord {
    /// Parse one record that must consume `raw` exactly (used for template blocks).
    ///
    /// The embedded slot word is accepted as-is; callers placing the record in a table assign
    /// the slot by record index on encode.
    ///
    /// # Errors
    ///
    /// Returns [`UnitError::Truncated`], [`UnitError::UnsupportedFlags`],
    /// [`UnitError::NonFiniteTransform`], [`UnitError::CountExceedsBuffer`] or
    /// [`UnitError::TrailingBytes`].
    pub fn parse(raw: &[u8]) -> Result<Self, UnitError> {
        let mut cursor = UnitCursor::new(raw);
        let (_slot, record) = cursor.read_record()?;
        if cursor.remaining() != 0 {
            return Err(UnitError::TrailingBytes(cursor.remaining()));
        }
        Ok(record)
    }

    /// Encode this record at `slot`.
    pub fn encode(&self, slot: u32) -> Vec<u8> {
        let mut out = Vec::new();
        push_u32(&mut out, slot);
        push_u32(&mut out, self.id);
        push_u32(&mut out, self.uid);
        push_u32(&mut out, self.graphics_group);
        push_u32(&mut out, self.graphics_state);
        push_f32(&mut out, self.map_x);
        push_f32(&mut out, self.map_y);
        out.extend_from_slice(&self.flags.to_be_bytes());
        if self.flags & UNIT_FLAG_SCALE != 0 {
            push_f32(&mut out, self.scale);
        }
        if self.flags & UNIT_FLAG_ROTATION != 0 {
            for value in self.rotation {
                push_f32(&mut out, value);
            }
        }
        if self.flags & UNIT_FLAG_POSITION != 0 {
            for value in self.position {
                push_f32(&mut out, value);
            }
        }
        for word in self.control16 {
            push_u32(&mut out, word);
        }
        push_u32(&mut out, self.bins.len() as u32);
        for (key, value) in &self.bins {
            push_u32(&mut out, *key);
            push_u32(&mut out, *value as u32);
        }
        push_u32(&mut out, self.connections.len() as u32);
        for connection in &self.connections {
            push_u32(&mut out, *connection);
        }
        out
    }

    /// Move this record to `position` with `rotation`, updating `map_xy` for `map_half`. Forces
    /// the rotation and position flags so the new transform is written even if the template had
    /// neither.
    pub fn place(&mut self, position: [f32; 3], rotation: [f32; 9], map_half: f32) {
        self.position = position;
        self.rotation = rotation;
        self.flags |= UNIT_FLAG_ROTATION | UNIT_FLAG_POSITION;
        if self.flags & UNIT_FLAG_SCALE == 0 {
            self.scale = 1.0;
        }
        let [map_x, map_y] = map_xy(position, map_half);
        self.map_x = map_x;
        self.map_y = map_y;
    }

    /// Read the site uid from the `0x29BFE583` bin, if present and non-negative.
    pub fn site_uid(&self) -> Option<u32> {
        self.bins
            .iter()
            .find(|(key, _)| *key == SITE_UID_BIN_KEY)
            .and_then(|(_, value)| u32::try_from(*value).ok())
    }

    /// Set or append the `0x29BFE583` site uid bin.
    ///
    /// # Errors
    ///
    /// Returns [`UnitError::SiteUidOutOfRange`] when `site_uid` exceeds `i32::MAX`: the bin value
    /// is a signed 32-bit word and a uid is never silently saturated or wrapped.
    pub fn set_site_uid(&mut self, site_uid: u32) -> Result<(), UnitError> {
        let value =
            i32::try_from(site_uid).map_err(|_| UnitError::SiteUidOutOfRange { site_uid })?;
        match self
            .bins
            .iter_mut()
            .find(|(key, _)| *key == SITE_UID_BIN_KEY)
        {
            Some((_, slot)) => *slot = value,
            None => self.bins.push((SITE_UID_BIN_KEY, value)),
        }
        Ok(())
    }

    /// Replace the outgoing connection list.
    pub fn set_connections(&mut self, connections: impl IntoIterator<Item = u32>) {
        self.connections = connections.into_iter().collect();
    }

    /// Validate record invariants required before table encoding.
    fn validate(&self) -> Result<(), UnitError> {
        if self.flags & !0x000F != 0 {
            return Err(UnitError::UnsupportedFlags {
                uid: self.uid,
                flags: self.flags,
            });
        }
        let finite = self.map_x.is_finite()
            && self.map_y.is_finite()
            && self.scale.is_finite()
            && self.position.iter().all(|value| value.is_finite())
            && self.rotation.iter().all(|value| value.is_finite());
        if !finite {
            return Err(UnitError::NonFiniteTransform { uid: self.uid });
        }
        for (key, value) in &self.bins {
            if *key == SITE_UID_BIN_KEY && *value < 0 {
                return Err(UnitError::SiteUidOutOfRange {
                    site_uid: *value as u32,
                });
            }
        }
        Ok(())
    }
}

impl UnitTable {
    /// Validate a record list and wrap it as a table (record index = slot).
    ///
    /// # Errors
    ///
    /// Returns [`UnitError::UnsupportedFlags`], [`UnitError::NonFiniteTransform`],
    /// [`UnitError::SiteUidOutOfRange`], [`UnitError::DuplicateUid`] or
    /// [`UnitError::CountOverflow`].
    pub fn from_units(units: Vec<UnitRecord>) -> Result<Self, UnitError> {
        if units.len() > u32::MAX as usize {
            return Err(UnitError::CountOverflow(units.len()));
        }
        let mut seen = std::collections::HashSet::with_capacity(units.len());
        for unit in &units {
            unit.validate()?;
            if !seen.insert(unit.uid) {
                return Err(UnitError::DuplicateUid { uid: unit.uid });
            }
        }
        Ok(Self { units })
    }

    /// Parse a complete unit table (`count`, `max_slots`, version `13`, then records).
    ///
    /// Requires contiguous slot order (`slot == index`) and unique uids.
    ///
    /// # Errors
    ///
    /// Returns the record errors plus [`UnitError::Version`],
    /// [`UnitError::MaxSlotsTooSmall`], [`UnitError::SlotOrder`], [`UnitError::DuplicateUid`] and
    /// [`UnitError::TrailingBytes`].
    pub fn parse(raw: &[u8]) -> Result<Self, UnitError> {
        let (table, consumed) = Self::parse_prefix(raw)?;
        if consumed != raw.len() {
            return Err(UnitError::TrailingBytes(raw.len() - consumed));
        }
        Ok(table)
    }

    /// Parse one unit table from the start of `raw` and return it with the bytes consumed.
    ///
    /// Used when a unit table is followed by other state data (EcoPathSet and zones in an EGB
    /// state tail); `raw` must contain at least the complete table and may contain trailing bytes.
    ///
    /// # Errors
    ///
    /// Returns the record errors plus [`UnitError::Version`],
    /// [`UnitError::MaxSlotsTooSmall`], [`UnitError::SlotOrder`] and
    /// [`UnitError::DuplicateUid`].
    pub fn parse_prefix(raw: &[u8]) -> Result<(Self, usize), UnitError> {
        let mut cursor = UnitCursor::new(raw);
        let count = cursor.read_u32()?;
        let max_slots = cursor.read_u32()?;
        let version = cursor.read_u32()?;
        if version != UNIT_TABLE_VERSION {
            return Err(UnitError::Version { actual: version });
        }
        if max_slots < count {
            return Err(UnitError::MaxSlotsTooSmall { count, max_slots });
        }
        let mut units = Vec::with_capacity(count as usize);
        let mut seen = std::collections::HashSet::with_capacity(count as usize);
        for index in 0..count {
            let (slot, record) = cursor.read_record()?;
            if slot != index {
                return Err(UnitError::SlotOrder { index, slot });
            }
            record.validate()?;
            if !seen.insert(record.uid) {
                return Err(UnitError::DuplicateUid { uid: record.uid });
            }
            units.push(record);
        }
        Ok((Self { units }, raw.len() - cursor.remaining()))
    }

    /// Encode the table: `[count, count, 13]` then each record at its index.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        let count = self.units.len() as u32;
        push_u32(&mut out, count);
        push_u32(&mut out, count);
        push_u32(&mut out, UNIT_TABLE_VERSION);
        for (slot, unit) in self.units.iter().enumerate() {
            out.extend_from_slice(&unit.encode(slot as u32));
        }
        out
    }

    /// Header `next_uid` for this table: maximum uid plus one (`0` for an empty table).
    pub fn next_uid(&self) -> u32 {
        self.units
            .iter()
            .map(|unit| unit.uid)
            .max()
            .map_or(0, |max| max.saturating_add(1))
    }

    /// Replace every **internal** unit uid with consecutive values from the reserved block at
    /// `base`, preserving site-uids and every record's slot/connections/bins.
    ///
    /// A unit is site-bound when its current `uid` is in `site_uids` (a city or Great Work site
    /// uid, which already appears in that unit's `0x29BFE583` bin); every other unit is internal
    /// (`uid` allocated from `max(site uid) + 1` by `allocate_uids`). Internal uids are reassigned
    /// in slot order to `base`, `base + 1`, … so adjacent regions' internal namespaces never
    /// overlap each other or any allocated site uid. Connections are slot indices and bins hold
    /// site uids or fixed template values, so rewriting only `uid` keeps every reference valid.
    ///
    /// Returns the table's new `next_uid` (maximum uid plus one) on success.
    ///
    /// # Errors
    ///
    /// Returns [`UnitError::InternalUidSpace`] when the block runs past `i32::MAX` (the EGB unit
    /// uid is a non-negative `i32`-representable value) and [`UnitError::InternalUidCollision`]
    /// when an assigned value collides with a site uid or a previously assigned internal uid.
    pub fn rebase_internal_uids(
        &mut self,
        base: u32,
        site_uids: &BTreeSet<u32>,
    ) -> Result<u32, UnitError> {
        let mut seen: BTreeSet<u32> = self
            .units
            .iter()
            .filter(|unit| site_uids.contains(&unit.uid))
            .map(|unit| unit.uid)
            .collect();
        let mut next = base;
        for unit in &mut self.units {
            if site_uids.contains(&unit.uid) {
                continue;
            }
            if next > i32::MAX as u32 {
                return Err(UnitError::InternalUidSpace { base });
            }
            if !seen.insert(next) {
                return Err(UnitError::InternalUidCollision { uid: next });
            }
            unit.uid = next;
            next = next
                .checked_add(1)
                .ok_or(UnitError::InternalUidSpace { base })?;
        }
        Ok(self.next_uid())
    }
}

/// Parse the shipped 8 km donor city unit table (14 records).
///
/// # Errors
///
/// Returns [`UnitError`] when the runtime state-template extraction fails or the generated table
/// cannot be parsed.
pub fn donor_city_units() -> Result<UnitTable, UnitError> {
    UnitTable::parse(&donor_city_units_raw()?)
}

/// One Caspiar region unit record embedded for multi-city synthesis.
struct Template {
    family: u32,
    variant: u32,
    record: UnitRecord,
}

struct UnitTemplates {
    templates: Vec<Template>,
}

impl UnitTemplates {
    /// Build the lookup table from extracted `(family, variant, record)` tuples.
    fn from_records(records: Vec<(u32, u32, UnitRecord)>) -> Self {
        let templates = records
            .into_iter()
            .map(|(family, variant, record)| Template {
                family,
                variant,
                record,
            })
            .collect();
        Self { templates }
    }

    /// Look up one template by unit family id and bin variant.
    fn get(&self, family: u32, variant: u32) -> Result<&UnitRecord, UnitError> {
        self.templates
            .iter()
            .find(|template| template.family == family && template.variant == variant)
            .map(|template| &template.record)
            .ok_or(UnitError::MissingTemplate { family, variant })
    }
}

/// Process-wide cache of templates extracted for one effective `SimCityData` directory.
type CachedTemplates = (Option<PathBuf>, Arc<UnitTemplates>);

/// Return the lazily extracted template table, cached per effective `SimCityData` directory.
///
/// The cache key includes whether the directory was configured and its path, so tests/tools that
/// call [`super::game_data::configure_game_data_dir`] with another directory re-extract instead
/// of observing stale records. Failed extraction is not cached, so a missing game install reports
/// its actionable error on every attempt.
fn templates() -> Result<Arc<UnitTemplates>, UnitError> {
    static TEMPLATES: OnceLock<Mutex<Option<CachedTemplates>>> = OnceLock::new();
    let data_dir = super::game_data::configured_game_data_dir();
    let mut guard = TEMPLATES.get_or_init(|| Mutex::new(None)).lock();
    if let Some((cached_dir, cached)) = guard.as_ref()
        && *cached_dir == data_dir
    {
        return Ok(Arc::clone(cached));
    }
    let records = super::game_data::extract_unit_templates(data_dir.as_deref())?;
    let templates = Arc::new(UnitTemplates::from_records(records));
    *guard = Some((data_dir, Arc::clone(&templates)));
    Ok(templates)
}

/// Fetch a template record extracted from installed game data (`family` = unit id, `variant` = bin variant).
///
/// Extraction is lazy and cached process-wide per configured `SimCityData` directory.
///
/// # Errors
///
/// Returns [`UnitError::GameDataUnavailable`] when no usable SimCityData directory is configured,
/// [`UnitError::GameData`] when the required Caspiar resources cannot be read/parsed, or
/// [`UnitError::MissingTemplate`] when the family/variant is absent from the extracted set.
pub fn template(family: u32, variant: u32) -> Result<UnitRecord, UnitError> {
    templates()?.get(family, variant).cloned()
}

/// Append `value` big-endian to `out`.
fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_be_bytes());
}

/// Append `value` as big-endian IEEE-754 bits to `out`.
fn push_f32(out: &mut Vec<u8>, value: f32) {
    out.extend_from_slice(&value.to_bits().to_be_bytes());
}

struct UnitCursor<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> UnitCursor<'a> {
    /// Start a cursor at byte 0 of `bytes`.
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, position: 0 }
    }

    /// Number of bytes left after the current position.
    fn remaining(&self) -> usize {
        self.bytes.len() - self.position
    }

    /// Borrow the next `count` bytes and advance, or return [`UnitError::Truncated`].
    fn take(&mut self, count: usize) -> Result<&'a [u8], UnitError> {
        let end = self
            .position
            .checked_add(count)
            .ok_or(UnitError::Truncated { offset: usize::MAX })?;
        let slice = self
            .bytes
            .get(self.position..end)
            .ok_or(UnitError::Truncated { offset: end })?;
        self.position = end;
        Ok(slice)
    }

    /// Read one big-endian `u32` via [`Self::take`].
    fn read_u32(&mut self) -> Result<u32, UnitError> {
        let chunk = self.take(4)?;
        Ok(u32::from_be_bytes(chunk.try_into().expect("four bytes")))
    }

    /// Read one big-endian `f32` (bit-exact) via [`Self::take`].
    fn read_f32(&mut self) -> Result<f32, UnitError> {
        let chunk = self.take(4)?;
        Ok(f32::from_bits(u32::from_be_bytes(
            chunk.try_into().expect("four bytes"),
        )))
    }

    /// Read one full unit record (`slot`, id, uid, graphics words, map coords, flags, optional
    /// transforms, control words, bins and connections), returning its slot word and record.
    fn read_record(&mut self) -> Result<(u32, UnitRecord), UnitError> {
        let slot = self.read_u32()?;
        let id = self.read_u32()?;
        let uid = self.read_u32()?;
        let graphics_group = self.read_u32()?;
        let graphics_state = self.read_u32()?;
        let map_x = self.read_f32()?;
        let map_y = self.read_f32()?;
        let flags = u16::from_be_bytes(self.take(2)?.try_into().expect("two bytes"));
        if flags & !0x000F != 0 {
            return Err(UnitError::UnsupportedFlags { uid, flags });
        }
        let scale = if flags & UNIT_FLAG_SCALE != 0 {
            self.read_f32()?
        } else {
            1.0
        };
        let mut rotation = IDENTITY_ROTATION;
        if flags & UNIT_FLAG_ROTATION != 0 {
            for value in &mut rotation {
                *value = self.read_f32()?;
            }
        }
        let mut position = [0.0, 0.0, 0.0];
        if flags & UNIT_FLAG_POSITION != 0 {
            for value in &mut position {
                *value = self.read_f32()?;
            }
        }
        let control16 = [
            self.read_u32()?,
            self.read_u32()?,
            self.read_u32()?,
            self.read_u32()?,
        ];
        let bin_count = self.read_u32()?;
        if bin_count as usize > self.remaining() / 8 {
            return Err(UnitError::CountExceedsBuffer {
                uid,
                field: "bin",
                count: bin_count,
            });
        }
        let mut bins = Vec::with_capacity(bin_count as usize);
        for _ in 0..bin_count {
            let key = self.read_u32()?;
            let value = self.read_u32()? as i32;
            bins.push((key, value));
        }
        let connection_count = self.read_u32()?;
        if connection_count as usize > self.remaining() / 4 {
            return Err(UnitError::CountExceedsBuffer {
                uid,
                field: "connection",
                count: connection_count,
            });
        }
        let mut connections = Vec::with_capacity(connection_count as usize);
        for _ in 0..connection_count {
            connections.push(self.read_u32()?);
        }
        Ok((
            slot,
            UnitRecord {
                id,
                uid,
                graphics_group,
                graphics_state,
                map_x,
                map_y,
                flags,
                scale,
                rotation,
                position,
                control16,
                bins,
                connections,
            },
        ))
    }
}
