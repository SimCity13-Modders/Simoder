#![forbid(unsafe_code)]

//! Persistent slot allocation for declared regions (`MiamiCenter/Simoder#50` item 3,
//! `MiamiCenter/Simoder#75`).
//!
//! A slot names a position in the game's region list, and the installed game already owns the
//! positions its own regions occupy. Two disjoint retail ranges are held out of reach:
//!
//! - the region-list positions of the retail region catalogue
//!   ([`VANILLA_REGION_SLOT_COUNT`], [`is_vanilla_region_slot`]): `region_bootstrap::catalog`
//!   enumerates 15 installed retail region templates in `10.3.6.0`, and the recorded live catalogue
//!   lists 14 ACTIVE templates with `priorityOrder` `1..=14` plus the tutorial entry, so the first
//!   15 positions (`0..=14`) belong to the retail catalogue;
//! - the retail **city box** slots ([`is_vanilla_slot`]): every retail template numbers its boxes
//!   `1026..=1041`, so a custom region can never claim one of those either.
//!
//! [`is_reserved_slot`] is the single predicate over both ranges. A `preferredSlot` is a suggestion
//! that is honoured only when it is free and outside both ranges; otherwise the loader remaps it and
//! reports the typed reason. A stored slot that turned out to be a retail position (a sidecar written
//! before this rule, e.g. `superflat,9`) is migrated to the lowest free position on the next run and
//! reported as [`Reassignment::VanillaStoredSlot`], so a declaration can never keep displacing a
//! retail region.
//!
//! A declaration never carries a decided slot. The loader allocates one slot per declared region and
//! [`RegionSlotMap`] is the persistent sidecar for it: [`RegionSlotMap::to_text`] writes
//! `region,slot` lines ordered by region id and [`RegionSlotMap::parse_text`] restores them,
//! rejecting a file it cannot trust whole. Allocation is pure — no clock, randomness, or I/O — so
//! the same map always produces the same bytes and the same requests always produce the same slots.
//!
//! The multi-region rules (sorting, duplicate detection, all-or-nothing batches and per-region
//! outcomes) live in [`super::region_slot_assignment`]; this module owns the single-region decision,
//! the reserved ranges and the text form.

use std::collections::{BTreeMap, BTreeSet};

use thiserror::Error;

/// First slot a retail region template uses for one of its boxes in `10.3.6.0`.
pub const VANILLA_SLOT_FIRST: u32 = 1026;

/// Last slot a retail region template uses for one of its boxes in `10.3.6.0`.
///
/// Gallia declares the widest observed template: 16 boxes at `1026..=1041`.
pub const VANILLA_SLOT_LAST: u32 = 1041;

/// Number of retail city slots observed across the `10.3.6.0` templates.
pub const VANILLA_SLOT_COUNT: u32 = VANILLA_SLOT_LAST - VANILLA_SLOT_FIRST + 1;

/// Whether `slot` is a retail city slot that a custom region must never be handed.
///
/// This is the single source of truth for the reserved set: the map filters allocation through it,
/// the parser refuses a sidecar that claims such a slot, and a preference that names one is remapped
/// rather than honoured. The range is the observed `10.3.6.0` set rather than a guess: every retail
/// template starts at `1026`, and Gallia's 16 boxes end at `1041`.
pub const fn is_vanilla_slot(slot: u32) -> bool {
    slot >= VANILLA_SLOT_FIRST && slot <= VANILLA_SLOT_LAST
}

/// Number of region-list positions the retail `10.3.6.0` catalogue occupies.
///
/// `region_bootstrap::catalog` enumerates 15 installed retail region templates, and the recorded
/// live catalogue lists 14 ACTIVE templates with `priorityOrder` `1..=14` plus the tutorial entry.
/// The retail catalogue therefore owns positions `0..`[`VANILLA_REGION_SLOT_COUNT`], and a custom
/// region is only guaranteed a free position at `15` or above.
pub const VANILLA_REGION_SLOT_COUNT: u32 = 15;

/// Whether `slot` is a region-list position owned by the retail region catalogue.
///
/// This is the range a `preferredSlot` most often hits by mistake: `preferredSlot: 9` names a
/// retail region's list position, not a free one. Honouring it would put the mod's region where an
/// installed retail region already is, which is exactly what `MiamiCenter/Simoder#75` reported.
pub const fn is_vanilla_region_slot(slot: u32) -> bool {
    slot < VANILLA_REGION_SLOT_COUNT
}

/// Whether `slot` is unavailable to a declared region: a retail region-list position or a retail
/// city box slot.
///
/// This is the single reserved-slot predicate allocation, preference validation and stored-slot
/// migration all consult, so the two retail ranges cannot drift apart.
pub const fn is_reserved_slot(slot: u32) -> bool {
    is_vanilla_region_slot(slot) || is_vanilla_slot(slot)
}

/// How the loader decided one region's slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotOutcome {
    /// The requested slot was free and outside the retail range, so it was granted as-is.
    Preferred,
    /// The loader assigned a slot the request did not ask for; [`Reassignment`] says why.
    Reassigned(Reassignment),
    /// The region already held a slot: a stored assignment is never rewritten by a new preference.
    Existing,
}

/// Why a request did not receive the slot it suggested.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reassignment {
    /// The request suggested no slot, so the loader allocated the lowest free one.
    NoPreference,
    /// The suggestion was a retail city slot, which a custom region may never take.
    ReservedVanillaSlot {
        /// The rejected suggestion.
        preferred: u32,
    },
    /// Another region already holds the suggested slot.
    SlotTaken {
        /// The rejected suggestion.
        preferred: u32,
    },
    /// The suggestion named a region-list position owned by the retail region catalogue.
    ReservedVanillaRegionSlot {
        /// The rejected suggestion.
        preferred: u32,
    },
    /// The region's stored slot is a retail position, so it is migrated to a free one.
    ///
    /// A sidecar written before [`is_reserved_slot`] existed can hold such a slot (for example
    /// `superflat,9`). Keeping it would let the declaration keep displacing a retail region, so the
    /// loader migrates the assignment once and persists the new value.
    VanillaStoredSlot {
        /// The stored slot that was replaced.
        stored: u32,
    },
}

impl std::fmt::Display for Reassignment {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoPreference => write!(formatter, "no slot was preferred"),
            Self::ReservedVanillaSlot { preferred } => {
                write!(formatter, "slot {preferred} is a retail city slot")
            }
            Self::SlotTaken { preferred } => {
                write!(formatter, "slot {preferred} is already held by another region")
            }
            Self::ReservedVanillaRegionSlot { preferred } => {
                write!(
                    formatter,
                    "slot {preferred} is a region-list position owned by a retail region"
                )
            }
            Self::VanillaStoredSlot { stored } => {
                write!(
                    formatter,
                    "stored slot {stored} is a region-list position owned by a retail region"
                )
            }
        }
    }
}

/// Failure to assign a slot to a region.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RegionSlotError {
    /// The region id cannot be written to the `region,slot` sidecar without ambiguity.
    #[error(
        "region id '{region_id}' must be non-empty, have no comma or control character, and no \
         surrounding whitespace"
    )]
    InvalidRegionId {
        /// The rejected id.
        region_id: String,
    },
    /// One batch names the same region more than once.
    #[error("region '{region_id}' is requested twice in one assignment batch")]
    DuplicateRegion {
        /// The repeated id.
        region_id: String,
    },
    /// Every assignable slot below the representable maximum is taken.
    #[error("no free region slot remains below {limit}")]
    Exhausted {
        /// Upper bound that was reached while searching.
        limit: u32,
    },
}

/// Why a persisted slot map could not be read back.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RegionSlotParseError {
    /// A line is not `region,slot`.
    #[error("line {line}: expected 'region,slot'")]
    Malformed {
        /// One-based line number.
        line: usize,
    },
    /// A line's region id cannot be represented in the `region,slot` grammar.
    #[error("line {line}: region id '{region}' is not a persistable region id")]
    InvalidRegionId {
        /// One-based line number.
        line: usize,
        /// The rejected id.
        region: String,
    },
    /// The same region appears on two lines.
    #[error("line {line}: region '{region}' is assigned twice")]
    DuplicateRegion {
        /// One-based line number.
        line: usize,
        /// The repeated region id.
        region: String,
    },
    /// The same slot is handed to two regions.
    #[error("line {line}: slot {slot} is assigned twice")]
    DuplicateSlot {
        /// One-based line number.
        line: usize,
        /// The repeated slot.
        slot: u32,
    },
    /// A line claims a slot a retail city owns.
    #[error("line {line}: slot {slot} belongs to a retail city")]
    VanillaSlot {
        /// One-based line number.
        line: usize,
        /// The rejected slot.
        slot: u32,
    },
}

/// Slot assignments for declared regions, with the retail city slots held out of reach.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RegionSlotMap {
    assignments: BTreeMap<String, u32>,
    taken: BTreeSet<u32>,
}

impl RegionSlotMap {
    /// Create an empty map; [`is_vanilla_slot`] reserves the retail city slots.
    pub fn new() -> Self {
        Self::default()
    }

    /// Slot already assigned to `region_id`, if any.
    pub fn assigned(&self, region_id: &str) -> Option<u32> {
        self.assignments.get(region_id).copied()
    }

    /// Every `(region_id, slot)` pair, ordered by region id, for the caller to persist.
    pub fn assignments(&self) -> impl Iterator<Item = (&str, u32)> + '_ {
        self.assignments
            .iter()
            .map(|(region_id, &slot)| (region_id.as_str(), slot))
    }

    /// Assign one slot to `region_id`, honouring `preferred` only when it is usable.
    ///
    /// A region that already holds a **free** slot keeps it and reports [`SlotOutcome::Existing`],
    /// so a reload is stable no matter what the declaration now prefers. A stored slot that lies in
    /// a retail range is migrated once and reported as
    /// [`Reassignment::VanillaStoredSlot`]. Otherwise:
    ///
    /// 1. a preference that is free and outside [`is_reserved_slot`] is granted
    ///    ([`SlotOutcome::Preferred`]);
    /// 2. a preference naming a retail city box slot is remapped to the lowest free slot and
    ///    reported as [`Reassignment::ReservedVanillaSlot`] — a typo must not make a region
    ///    unusable;
    /// 3. a preference naming a retail region-list position is remapped and reported as
    ///    [`Reassignment::ReservedVanillaRegionSlot`];
    /// 4. a preference held by another region is remapped and reported as
    ///    [`Reassignment::SlotTaken`];
    /// 5. no preference allocates the lowest free slot ([`Reassignment::NoPreference`]).
    ///
    /// # Errors
    ///
    /// Returns [`RegionSlotError::InvalidRegionId`] for an id the sidecar cannot represent and
    /// [`RegionSlotError::Exhausted`] when no assignable slot remains.
    pub fn assign(
        &mut self,
        region_id: &str,
        preferred: Option<u32>,
    ) -> Result<(u32, SlotOutcome), RegionSlotError> {
        check_region_id(region_id)?;
        if let Some(stored) = self.assigned(region_id) {
            if !is_reserved_slot(stored) {
                return Ok((stored, SlotOutcome::Existing));
            }
            self.release(region_id);
            let slot = self.lowest_free()?;
            self.commit(region_id, slot);
            return Ok((
                slot,
                SlotOutcome::Reassigned(Reassignment::VanillaStoredSlot { stored }),
            ));
        }
        let outcome = match preferred {
            Some(preferred) if is_vanilla_slot(preferred) => {
                Reassignment::ReservedVanillaSlot { preferred }
            }
            Some(preferred) if is_vanilla_region_slot(preferred) => {
                Reassignment::ReservedVanillaRegionSlot { preferred }
            }
            Some(preferred) if self.taken.contains(&preferred) => {
                Reassignment::SlotTaken { preferred }
            }
            Some(preferred) => {
                self.commit(region_id, preferred);
                return Ok((preferred, SlotOutcome::Preferred));
            }
            None => Reassignment::NoPreference,
        };
        let slot = self.lowest_free()?;
        self.commit(region_id, slot);
        Ok((slot, SlotOutcome::Reassigned(outcome)))
    }

    /// Drop `region_id` and free its slot, returning whether it was assigned.
    pub fn release(&mut self, region_id: &str) -> bool {
        let Some(slot) = self.assignments.remove(region_id) else {
            return false;
        };
        self.taken.remove(&slot);
        true
    }

    /// Render the assignment list as `region,slot` lines for the caller to persist.
    ///
    /// Lines are ordered by region id so the same map always produces the same bytes, which is what
    /// makes the stored sidecar diff-friendly and the reload deterministic.
    pub fn to_text(&self) -> String {
        let mut text = String::new();
        for (region_id, slot) in self.assignments() {
            text.push_str(region_id);
            text.push(',');
            text.push_str(&slot.to_string());
            text.push('\n');
        }
        text
    }

    /// Read back a file written by [`Self::to_text`], rejecting a retail city box slot.
    ///
    /// Blank lines are ignored. A malformed line, an unrepresentable region id, a repeated region, a
    /// repeated slot or a slot owned by a retail city rejects the whole file: a partially trusted
    /// slot map would let two regions share a slot on the next run. A retail **region-list** slot is
    /// accepted instead of rejected, because a sidecar written before [`is_reserved_slot`] existed
    /// can contain one; the next [`Self::assign`] for that region migrates it
    /// ([`Reassignment::VanillaStoredSlot`]) and the loader persists the migrated map.
    ///
    /// # Errors
    ///
    /// Returns [`RegionSlotParseError`] naming the offending line.
    pub fn parse_text(text: &str) -> Result<Self, RegionSlotParseError> {
        let mut map = Self::new();
        for (index, raw) in text.lines().enumerate() {
            let line = index + 1;
            let entry = raw.trim();
            if entry.is_empty() {
                continue;
            }
            let Some((region_id, slot_text)) = entry.split_once(',') else {
                return Err(RegionSlotParseError::Malformed { line });
            };
            let slot = slot_text
                .trim()
                .parse::<u32>()
                .map_err(|_| RegionSlotParseError::Malformed { line })?;
            if check_region_id(region_id).is_err() {
                return Err(RegionSlotParseError::InvalidRegionId {
                    line,
                    region: region_id.to_string(),
                });
            }
            if map.assignments.contains_key(region_id) {
                return Err(RegionSlotParseError::DuplicateRegion {
                    line,
                    region: region_id.to_string(),
                });
            }
            if map.taken.contains(&slot) {
                return Err(RegionSlotParseError::DuplicateSlot { line, slot });
            }
            if is_vanilla_slot(slot) {
                return Err(RegionSlotParseError::VanillaSlot { line, slot });
            }
            map.commit(region_id, slot);
        }
        Ok(map)
    }

    fn commit(&mut self, region_id: &str, slot: u32) {
        self.assignments.insert(region_id.to_string(), slot);
        self.taken.insert(slot);
    }

    fn lowest_free(&self) -> Result<u32, RegionSlotError> {
        let mut candidate = 0_u32;
        loop {
            if !self.taken.contains(&candidate) && !is_reserved_slot(candidate) {
                return Ok(candidate);
            }
            let Some(next) = candidate.checked_add(1) else {
                return Err(RegionSlotError::Exhausted { limit: candidate });
            };
            candidate = next;
        }
    }
}

/// Whether `region_id` can be stored in a `region,slot` line without ambiguity.
///
/// The grammar is one trimmed line per assignment with a single `,` separator, so an id may not be
/// empty, may not contain a comma or a control character, and may not need trimming: a value that
/// does not survive [`str::trim`] unchanged would come back as a different region on the next run.
fn is_persistable_region_id(region_id: &str) -> bool {
    !region_id.is_empty()
        && region_id == region_id.trim()
        && !region_id.contains(',')
        && !region_id.chars().any(char::is_control)
}

fn check_region_id(region_id: &str) -> Result<(), RegionSlotError> {
    if is_persistable_region_id(region_id) {
        Ok(())
    } else {
        Err(RegionSlotError::InvalidRegionId {
            region_id: region_id.to_string(),
        })
    }
}

#[cfg(test)]
mod tests;
