#![forbid(unsafe_code)]

//! Numbers that follow from the names of a region and its cities, so that every PC gives the
//! cities of a map the same ones, whatever other maps it has.
//!
//! A value is the first eight bytes (big-endian) of the SHA-256 of
//! `simoder-region-numbers-v1/<region>/<item>`, modulo the size of its range, plus the start of the
//! range. `<item>` is `region`, `city/<name>` or `great-work/<index>`. When two items of one map get
//! the same uid, the later one takes the next; cities by name come first, then the Great Works.
//! Changing any of this renumbers every map.

use simoder_core::{Digest, Sha256};

use super::*;

/// Lowest region slot that follows from a name. Local slots count up from 15.
pub const NAME_REGION_SLOT_BASE: u32 = 16_384;

/// Lowest city or Great Work uid that follows from a name. Local uids count up from 1026.
pub const NAME_UID_BASE: u32 = 100_000;

/// A city's environment is this value plus its uid, which stays below `0x0010_0000`.
pub const NAME_ENVIRONMENT_BASE: u32 = 0x5350_0000;

/// End (exclusive) of the region slots that follow from a name. It leaves the last 65,536 slots free,
/// so that the unit uids that the game gives out after a region's own ones stay below `i32::MAX`.
const NAME_REGION_SLOT_END: u32 = 0x000F_0000;

/// Start of the city part of a Great Work's uid pin (`"<region>/great-work.<index>"`). A city name
/// can't start with it.
pub(in crate::schema4) const GREAT_WORK_PIN_PREFIX: &str = "great-work.";

/// Uid-pin key of the Great Work at `index`.
pub(super) fn great_work_key(region: &str, index: usize) -> String {
    format!("{region}/{GREAT_WORK_PIN_PREFIX}{index}")
}

/// Numbers that follow from the names of one map.
pub(super) struct NameNumbers {
    pub(super) region_slot: u32,
    /// City uids by uid-pin key. A city's box slot is the same number.
    pub(super) city_uids: BTreeMap<String, u32>,
    pub(super) great_work_uids: Vec<u32>,
}

impl NameNumbers {
    /// Numbers of `request`, or `None` when the map has to be numbered locally:
    ///
    /// - this PC numbered it before in another way; it keeps its numbers, because saved cities
    ///   hold them,
    /// - a number that it still needs is in use on this PC (`used_*`),
    /// - it has a shared-plot table, which fixes its uids.
    pub(super) fn of(
        request: &RegionAllocationRequest,
        state: &AllocationState,
        used_region_slots: &[u32],
        used_environments: &[u32],
        used_uids: &[u32],
    ) -> Option<Self> {
        let mut names: Vec<&str> = request.cities.iter().map(|city| &*city.city).collect();
        names.sort_unstable();
        if request.shared_plot {
            return None;
        }
        let region = &request.region;
        let hash = |item: &str, base: u32, end: u32| {
            let text = format!("simoder-region-numbers-v1/{region}/{item}");
            let digest = Sha256::digest(text.as_bytes());
            let head = digest.iter().take(8);
            let value = head.fold(0u64, |value, &byte| value << 8 | u64::from(byte));
            base + (value % u64::from(end - base)) as u32
        };
        let mut taken = Vec::new();
        let mut uid = |item: String| {
            let mut uid = hash(&item, NAME_UID_BASE, REGION_VIEW_BOX_UID_LIMIT);
            while taken.contains(&uid) {
                uid += 1;
                if uid == REGION_VIEW_BOX_UID_LIMIT {
                    uid = NAME_UID_BASE;
                }
            }
            taken.push(uid);
            uid
        };
        let city_uids: BTreeMap<String, u32> = names
            .into_iter()
            .map(|name| (format!("{region}/{name}"), uid(format!("city/{name}"))))
            .collect();
        let great_work_uids: Vec<u32> = (0..request.great_work_count)
            .map(|index| uid(format!("great-work/{index}")))
            .collect();
        let region_slot = hash("region", NAME_REGION_SLOT_BASE, NAME_REGION_SLOT_END);

        // A stored number has to be this one; one that isn't stored has to be free.
        let fits = |pinned: Option<&u32>, value: u32, used: &[u32]| match pinned {
            Some(&pin) => pin == value,
            None => !used.contains(&value),
        };
        let all_fit = fits(
            state.region_slots.get(region),
            region_slot,
            used_region_slots,
        ) && city_uids.iter().all(|(key, &uid)| {
            let environment = NAME_ENVIRONMENT_BASE + uid;
            fits(state.city_uids.get(key), uid, used_uids)
                && fits(state.environments.get(key), environment, used_environments)
        }) && great_work_uids.iter().enumerate().all(|(index, &uid)| {
            let key = great_work_key(region, index);
            fits(state.city_uids.get(&key), uid, used_uids)
        });
        all_fit.then_some(Self {
            region_slot,
            city_uids,
            great_work_uids,
        })
    }
}
