#![forbid(unsafe_code)]

//! Deterministic `slot` assignment for declared region cities (`MiamiCenter/Simoder#50` item 3).
//!
//! A region declaration never carries a slot. The loader owns allocation so that:
//!
//! - two mods cannot end up on the same slot,
//! - a vanilla city can never be displaced,
//! - re-declaring the same `environment` yields the same slot across runs, and
//! - a declaration may *suggest* a preference, but the loader is free to ignore it.
//!
//! [`RegionSlotMap`] holds that mapping in memory; the caller persists [`RegionSlotMap::assignments`]
//! lines beside its other region state. Allocation is pure: no clock, no randomness, no I/O, so the
//! same inputs always produce the same slots.

use std::collections::{BTreeMap, BTreeSet};

use thiserror::Error;

/// Failure to honour a slot request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum RegionSlotError {
    /// The declaration asked for a slot that a vanilla city already occupies.
    #[error("preferred slot {0} belongs to a vanilla city and cannot be claimed")]
    PreferredReserved(u32),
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
    /// A line is not `environment,slot`.
    #[error("line {line}: expected 'environment,slot'")]
    Malformed {
        /// One-based line number.
        line: usize,
    },
    /// The same environment appears on two lines.
    #[error("line {line}: environment {environment} is declared twice")]
    DuplicateEnvironment {
        /// One-based line number.
        line: usize,
        /// The repeated environment id.
        environment: u64,
    },
    /// The same slot is handed to two environments.
    #[error("line {line}: slot {slot} is assigned twice")]
    DuplicateSlot {
        /// One-based line number.
        line: usize,
        /// The repeated slot.
        slot: u32,
    },
    /// A line claims a slot a vanilla city owns.
    #[error("line {line}: slot {slot} belongs to a vanilla city")]
    VanillaSlot {
        /// One-based line number.
        line: usize,
        /// The rejected slot.
        slot: u32,
    },
}

/// Slot assignments for declared region cities, with vanilla slots held out of reach.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RegionSlotMap {
    assignments: BTreeMap<u64, u32>,
    taken: BTreeSet<u32>,
    vanilla: BTreeSet<u32>,
}

impl RegionSlotMap {
    /// Create a map that refuses to hand out any of `vanilla_slots`.
    pub fn new(vanilla_slots: impl IntoIterator<Item = u32>) -> Self {
        let vanilla: BTreeSet<u32> = vanilla_slots.into_iter().collect();
        Self {
            assignments: BTreeMap::new(),
            taken: BTreeSet::new(),
            vanilla,
        }
    }

    /// Slot already assigned to `environment_id`, if any.
    pub fn assigned(&self, environment_id: u64) -> Option<u32> {
        self.assignments.get(&environment_id).copied()
    }

    /// Every `(environment_id, slot)` pair, ordered by `environment_id`, for the caller to persist.
    pub fn assignments(&self) -> impl Iterator<Item = (u64, u32)> + '_ {
        self.assignments.iter().map(|(&environment_id, &slot)| (environment_id, slot))
    }

    /// Assign a slot to `environment_id`, honouring `preferred` when it is free.
    ///
    /// Re-assigning an environment returns its existing slot, so a reload is stable regardless of
    /// what the declaration now prefers. A `preferred` slot that a vanilla city owns is an error
    /// rather than a silent fallback: the declaration asked for something that can never happen.
    /// A `preferred` slot held by another environment is only a suggestion and falls through to
    /// allocation.
    ///
    /// # Errors
    ///
    /// Returns [`RegionSlotError::PreferredReserved`] for a vanilla-owned preference and
    /// [`RegionSlotError::Exhausted`] when no slot remains.
    pub fn assign(
        &mut self,
        environment_id: u64,
        preferred: Option<u32>,
    ) -> Result<u32, RegionSlotError> {
        if let Some(slot) = self.assigned(environment_id) {
            return Ok(slot);
        }
        if let Some(slot) = preferred {
            if self.vanilla.contains(&slot) {
                return Err(RegionSlotError::PreferredReserved(slot));
            }
            if !self.taken.contains(&slot) {
                self.commit(environment_id, slot);
                return Ok(slot);
            }
        }
        let slot = self.lowest_free()?;
        self.commit(environment_id, slot);
        Ok(slot)
    }

    /// Drop `environment_id` and free its slot, returning whether it was assigned.
    pub fn release(&mut self, environment_id: u64) -> bool {
        let Some(slot) = self.assignments.remove(&environment_id) else {
            return false;
        };
        self.taken.remove(&slot);
        true
    }

    /// Render the assignment list as `environment,slot` lines for the caller to persist.
    ///
    /// Lines are ordered by `environment` so the same map always produces the same bytes, which is
    /// what makes the stored file diff-friendly and the reload deterministic.
    pub fn to_text(&self) -> String {
        let mut text = String::new();
        for (environment, slot) in self.assignments() {
            text.push_str(&format!("{environment},{slot}\n"));
        }
        text
    }

    /// Read back a file written by [`Self::to_text`], holding `vanilla_slots` out of reach.
    ///
    /// Blank lines are ignored. A malformed line, a repeated environment, a repeated slot or a slot
    /// owned by a vanilla city rejects the whole file: a partially trusted slot map would let two
    /// mods share a slot on the next run.
    ///
    /// # Errors
    ///
    /// Returns [`RegionSlotParseError`] naming the offending line.
    pub fn parse_text(
        text: &str,
        vanilla_slots: impl IntoIterator<Item = u32>,
    ) -> Result<Self, RegionSlotParseError> {
        let mut map = Self::new(vanilla_slots);
        for (index, raw) in text.lines().enumerate() {
            let line = index + 1;
            let entry = raw.trim();
            if entry.is_empty() {
                continue;
            }
            let Some((environment_text, slot_text)) = entry.split_once(',') else {
                return Err(RegionSlotParseError::Malformed { line });
            };
            let environment = environment_text
                .trim()
                .parse::<u64>()
                .map_err(|_| RegionSlotParseError::Malformed { line })?;
            let slot = slot_text
                .trim()
                .parse::<u32>()
                .map_err(|_| RegionSlotParseError::Malformed { line })?;
            if map.assignments.contains_key(&environment) {
                return Err(RegionSlotParseError::DuplicateEnvironment { line, environment });
            }
            if map.taken.contains(&slot) {
                return Err(RegionSlotParseError::DuplicateSlot { line, slot });
            }
            if map.vanilla.contains(&slot) {
                return Err(RegionSlotParseError::VanillaSlot { line, slot });
            }
            map.commit(environment, slot);
        }
        Ok(map)
    }

    fn commit(&mut self, environment_id: u64, slot: u32) {
        self.assignments.insert(environment_id, slot);
        self.taken.insert(slot);
    }

    fn lowest_free(&self) -> Result<u32, RegionSlotError> {
        let mut candidate = 0_u32;
        loop {
            if !self.taken.contains(&candidate) && !self.vanilla.contains(&candidate) {
                return Ok(candidate);
            }
            let Some(next) = candidate.checked_add(1) else {
                return Err(RegionSlotError::Exhausted { limit: candidate });
            };
            candidate = next;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn re_assigning_an_environment_is_stable() {
        let mut map = RegionSlotMap::new([]);
        assert_eq!(map.assign(7, None), Ok(0));
        assert_eq!(map.assign(7, None), Ok(0));
        assert_eq!(map.assign(7, Some(42)), Ok(0), "an existing slot wins over a new preference");
    }

    #[test]
    fn two_mods_with_the_same_preference_get_different_slots() {
        let mut map = RegionSlotMap::new([]);
        assert_eq!(map.assign(1, Some(3)), Ok(3), "the first claim takes its preference");
        assert_eq!(map.assign(2, Some(3)), Ok(0), "the second falls through to allocation");
        assert_ne!(map.assign(1, None), map.assign(2, None));
    }

    #[test]
    fn vanilla_slots_are_never_handed_out() {
        let mut map = RegionSlotMap::new([0, 1]);
        assert_eq!(map.assign(9, None), Ok(2), "allocation skips both vanilla slots");
        assert_eq!(
            map.assign(10, Some(1)),
            Err(RegionSlotError::PreferredReserved(1)),
            "a vanilla-owned preference is an error, not a silent fallback"
        );
        assert_eq!(map.assign(10, None), Ok(3), "a rejected request assigns nothing");
    }

    #[test]
    fn releasing_a_slot_makes_it_available_again() {
        let mut map = RegionSlotMap::new([]);
        assert_eq!(map.assign(4, Some(5)), Ok(5));
        assert!(map.release(4));
        assert!(!map.release(4));
        assert_eq!(map.assign(6, None), Ok(0));
        assert_eq!(map.assign(8, Some(5)), Ok(5), "a released preference is honoured again");
    }

    #[test]
    fn assignments_are_ordered_for_persistence() {
        let mut map = RegionSlotMap::new([0]);
        map.assign(30, None).unwrap();
        map.assign(10, None).unwrap();
        let pairs: Vec<(u64, u32)> = map.assignments().collect();
        assert_eq!(pairs, vec![(10, 2), (30, 1)], "ordered by environment, not by slot");
    }
}

#[cfg(test)]
mod parse_tests {
    use super::*;

    #[test]
    fn a_map_round_trips_through_its_text_form() {
        let mut map = RegionSlotMap::new([0]);
        map.assign(4096, None).unwrap();
        map.assign(8192, Some(4)).unwrap();
        let text = map.to_text();
        assert_eq!(text, "4096,1\n8192,4\n", "ordered by environment");

        let restored = RegionSlotMap::parse_text(&text, [0]).unwrap();
        assert_eq!(restored, map, "the same bytes restore the same slots");
    }

    #[test]
    fn blank_lines_are_ignored() {
        let map = RegionSlotMap::parse_text("\n\n  4096,1\n\n", []).unwrap();
        assert_eq!(map.assigned(4096), Some(1));
    }

    #[test]
    fn a_corrupt_file_is_rejected_whole() {
        for (text, needle) in [
            ("not-a-line", "expected 'environment,slot'"),
            ("4096,x", "expected 'environment,slot'"),
            ("4096,1\n4096,2", "declared twice"),
            ("4096,1\n8192,1", "assigned twice"),
        ] {
            let error = RegionSlotMap::parse_text(text, []).unwrap_err();
            assert!(error.to_string().contains(needle), "{text}: {error}");
        }
        let error = RegionSlotMap::parse_text("4096,0", [0]).unwrap_err();
        assert!(error.to_string().contains("vanilla"), "{error}");
    }
}
