#![forbid(unsafe_code)]

//! Multi-region slot assignment rules for declared regions.
//!
//! [`RegionSlotMap`] owns one decision at a time; this module owns the batch the loader actually
//! holds: every declared region with its optional preference, assigned in one pass so that two
//! regions suggesting the same slot cannot depend on the order the declarations were read.
//!
//! # Rules
//!
//! 1. A preference is a suggestion. It is granted only when it is free and outside every retail
//!    range ([`super::region_slots::is_reserved_slot`]): the retail region-list positions and the
//!    retail city box slots.
//! 2. A reserved or already-taken preference is **remapped**, never rejected, and the outcome names
//!    the reason, so a typo cannot make a region unusable. A preference cannot displace a retail
//!    region's list position or another mod's slot.
//! 3. Assignment order is region-id order, not request order, so the same set always produces the
//!    same map. Results are returned in request order for the caller's convenience.
//! 4. A region that already holds a free slot keeps it and reports [`SlotOutcome::Existing`]; the
//!    batch never rewrites a stored free slot. A stored slot that lies in a retail range is the one
//!    exception: it is migrated to a free slot and reported as
//!    [`super::region_slots::Reassignment::VanillaStoredSlot`], because keeping it would keep the
//!    mod's region in a retail position (the `superflat,9` case).
//! 5. The batch is all-or-nothing: it validates on a copy and commits only after every request
//!    succeeded, so an invalid id, a duplicate region, or an exhausted map leaves the caller's map
//!    untouched.
//!
//! The text side of persistence stays in [`super::region_slots`]: this module adds no file format
//! and no parser.

use super::region_slots::{RegionSlotError, RegionSlotMap, SlotOutcome};

/// One declared region's request: its id and the slot it would like, if any.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegionSlotRequest<'a> {
    region_id: &'a str,
    preferred: Option<u32>,
}

impl<'a> RegionSlotRequest<'a> {
    /// Request a slot for `region_id`, suggesting `preferred` when the declaration offers one.
    pub const fn new(region_id: &'a str, preferred: Option<u32>) -> Self {
        Self {
            region_id,
            preferred,
        }
    }

    /// The region this request is for.
    pub const fn region_id(&self) -> &'a str {
        self.region_id
    }

    /// The slot the declaration suggested, if any.
    pub const fn preferred(&self) -> Option<u32> {
        self.preferred
    }
}

/// The slot one region received and how it was decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegionSlotAssignment {
    region_id: String,
    slot: u32,
    outcome: SlotOutcome,
}

impl RegionSlotAssignment {
    /// The region this assignment is for.
    pub fn region_id(&self) -> &str {
        &self.region_id
    }

    /// The slot the region now holds.
    pub const fn slot(&self) -> u32 {
        self.slot
    }

    /// Whether the slot was preferred, reassigned, or already stored.
    pub const fn outcome(&self) -> SlotOutcome {
        self.outcome
    }
}

/// Assign one persistent slot per requested region, deterministically and all-or-nothing.
///
/// Requests are ordered by region id before allocation, so the same set produces the same slots no
/// matter how the caller enumerated it; the returned assignments follow the request order. A region
/// that is already in `map` reports [`SlotOutcome::Existing`] and keeps its stored slot.
///
/// # Errors
///
/// Returns [`RegionSlotError::DuplicateRegion`] when one batch names a region twice,
/// [`RegionSlotError::InvalidRegionId`] for an id the sidecar cannot represent, and
/// [`RegionSlotError::Exhausted`] when no assignable slot remains. On any error `map` is unchanged.
pub fn assign_region_slots(
    map: &mut RegionSlotMap,
    requests: &[RegionSlotRequest<'_>],
) -> Result<Vec<RegionSlotAssignment>, RegionSlotError> {
    let mut ordered: Vec<(usize, &str, Option<u32>)> = requests
        .iter()
        .enumerate()
        .map(|(index, request)| (index, request.region_id, request.preferred))
        .collect();
    ordered.sort_unstable_by_key(|(_, region_id, _)| *region_id);
    if let Some(pair) = ordered.windows(2).find(|pair| pair[0].1 == pair[1].1) {
        return Err(RegionSlotError::DuplicateRegion {
            region_id: pair[0].1.to_string(),
        });
    }

    let mut staged = map.clone();
    let mut decided: Vec<(usize, RegionSlotAssignment)> = Vec::with_capacity(ordered.len());
    for (index, region_id, preferred) in ordered {
        let (slot, outcome) = staged.assign(region_id, preferred)?;
        decided.push((
            index,
            RegionSlotAssignment {
                region_id: region_id.to_string(),
                slot,
                outcome,
            },
        ));
    }
    *map = staged;

    decided.sort_unstable_by_key(|(index, _)| *index);
    Ok(decided
        .into_iter()
        .map(|(_, assignment)| assignment)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::super::region_slots::{Reassignment, VANILLA_REGION_SLOT_COUNT};
    use super::*;

    /// First region-list position a custom region may take (`15`).
    const FREE: u32 = VANILLA_REGION_SLOT_COUNT;

    fn request<'a>(region_id: &'a str, preferred: Option<u32>) -> RegionSlotRequest<'a> {
        RegionSlotRequest::new(region_id, preferred)
    }

    #[test]
    fn a_free_preference_is_granted() {
        let mut map = RegionSlotMap::new();
        let assigned = assign_region_slots(&mut map, &[request("superflat", Some(FREE))]).unwrap();
        assert_eq!(assigned.len(), 1);
        assert_eq!(assigned[0].slot(), FREE);
        assert_eq!(assigned[0].outcome(), SlotOutcome::Preferred);
        assert_eq!(map.assigned("superflat"), Some(FREE));
    }

    #[test]
    fn a_preference_owned_by_a_retail_region_is_remapped() {
        let mut map = RegionSlotMap::new();
        let assigned = assign_region_slots(&mut map, &[request("superflat", Some(9))]).unwrap();
        assert_eq!(
            assigned[0].slot(),
            FREE,
            "slot 9 is a retail region-list position, so the region takes the first free one"
        );
        assert_eq!(
            assigned[0].outcome(),
            SlotOutcome::Reassigned(Reassignment::ReservedVanillaRegionSlot { preferred: 9 })
        );
    }

    #[test]
    fn two_regions_with_the_same_preference_diverge_deterministically() {
        let mut map = RegionSlotMap::new();
        let assigned = assign_region_slots(
            &mut map,
            &[request("beta", Some(FREE)), request("alpha", Some(FREE))],
        )
        .unwrap();
        let by_region = |region: &str| {
            let entry = assigned
                .iter()
                .find(|assignment| assignment.region_id() == region)
                .expect("requested region is assigned");
            (entry.slot(), entry.outcome())
        };
        assert_eq!(
            by_region("alpha"),
            (FREE, SlotOutcome::Preferred),
            "the region-id-first claim wins, not the request-order-first"
        );
        assert_eq!(
            by_region("beta"),
            (
                FREE + 1,
                SlotOutcome::Reassigned(Reassignment::SlotTaken { preferred: FREE })
            )
        );
    }

    #[test]
    fn a_reserved_city_box_preference_is_remapped_with_its_reason() {
        let mut map = RegionSlotMap::new();
        let assigned = assign_region_slots(&mut map, &[request("superflat", Some(1030))]).unwrap();
        assert_eq!(assigned[0].slot(), FREE);
        assert_eq!(
            assigned[0].outcome(),
            SlotOutcome::Reassigned(Reassignment::ReservedVanillaSlot { preferred: 1030 })
        );
    }

    #[test]
    fn re_assigning_returns_the_existing_slot() {
        let mut map = RegionSlotMap::new();
        let first = assign_region_slots(&mut map, &[request("superflat", Some(FREE))]).unwrap();
        let second =
            assign_region_slots(&mut map, &[request("superflat", Some(FREE + 5))]).unwrap();
        assert_eq!(first[0].slot(), FREE);
        assert_eq!(
            second[0].slot(),
            FREE,
            "a stored free slot is never rewritten"
        );
        assert_eq!(second[0].outcome(), SlotOutcome::Existing);
    }

    #[test]
    fn a_stored_retail_slot_is_migrated_by_the_batch() {
        let mut map = RegionSlotMap::parse_text("superflat,9\n").unwrap();
        let assigned = assign_region_slots(&mut map, &[request("superflat", Some(9))]).unwrap();
        assert_eq!(assigned[0].slot(), FREE);
        assert_eq!(
            assigned[0].outcome(),
            SlotOutcome::Reassigned(Reassignment::VanillaStoredSlot { stored: 9 })
        );
        assert_eq!(map.to_text(), format!("superflat,{FREE}\n"));
    }

    #[test]
    fn assignment_survives_a_text_round_trip() {
        let mut map = RegionSlotMap::new();
        assign_region_slots(
            &mut map,
            &[request("alpha", None), request("beta", Some(FREE + 2))],
        )
        .unwrap();
        let restored = RegionSlotMap::parse_text(&map.to_text()).unwrap();
        assert_eq!(restored, map);
        assert_eq!(restored.assigned("beta"), Some(FREE + 2));

        let mut restored = restored;
        let again = assign_region_slots(&mut restored, &[request("beta", Some(FREE + 2))]).unwrap();
        assert_eq!(again[0].outcome(), SlotOutcome::Existing);
        assert_eq!(again[0].slot(), FREE + 2);
    }

    #[test]
    fn the_same_set_in_two_orders_produces_the_same_map() {
        let requests = [
            request("alpha", Some(FREE)),
            request("beta", Some(FREE)),
            request("gamma", None),
            request("delta", Some(1035)),
        ];
        let mut reversed = requests;
        reversed.reverse();

        let mut first = RegionSlotMap::new();
        let mut second = RegionSlotMap::new();
        assign_region_slots(&mut first, &requests).unwrap();
        assign_region_slots(&mut second, &reversed).unwrap();

        assert_eq!(first.to_text(), second.to_text());
        assert_eq!(first, second);
        assert_eq!(
            first.assignments().collect::<Vec<_>>(),
            vec![
                ("alpha", FREE),
                ("beta", FREE + 1),
                ("delta", FREE + 2),
                ("gamma", FREE + 3)
            ],
            "allocation follows region-id order: alpha keeps the preference, beta diverges, \
             then lowest-free"
        );
    }

    #[test]
    fn a_duplicate_region_rejects_the_batch_without_mutating_the_map() {
        let mut map = RegionSlotMap::new();
        let error = assign_region_slots(
            &mut map,
            &[request("alpha", Some(1)), request("alpha", Some(2))],
        )
        .unwrap_err();
        assert_eq!(
            error,
            RegionSlotError::DuplicateRegion {
                region_id: "alpha".to_string()
            }
        );
        assert!(
            map.assignments().next().is_none(),
            "the batch is all-or-nothing"
        );
    }

    #[test]
    fn an_invalid_id_rejects_the_batch_without_mutating_the_map() {
        let mut map = RegionSlotMap::new();
        let error =
            assign_region_slots(&mut map, &[request("good", None), request("bad,id", None)])
                .unwrap_err();
        assert!(matches!(error, RegionSlotError::InvalidRegionId { .. }));
        assert!(map.assignments().next().is_none());
    }

    #[test]
    fn a_stored_slot_is_kept_when_the_rest_of_the_batch_changes() {
        let mut map = RegionSlotMap::new();
        assign_region_slots(&mut map, &[request("alpha", Some(FREE))]).unwrap();
        let assigned = assign_region_slots(
            &mut map,
            &[
                request("alpha", Some(FREE + 1)),
                request("beta", Some(FREE)),
            ],
        )
        .unwrap();
        assert_eq!(assigned[0].outcome(), SlotOutcome::Existing);
        assert_eq!(assigned[0].slot(), FREE);
        assert_eq!(
            assigned[1].outcome(),
            SlotOutcome::Reassigned(Reassignment::SlotTaken { preferred: FREE })
        );
        assert_eq!(
            assigned[1].slot(),
            FREE + 1,
            "the remapped claim takes the lowest free slot"
        );
        assert_ne!(assigned[1].slot(), assigned[0].slot());
    }
}
