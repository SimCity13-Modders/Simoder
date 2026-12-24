#![forbid(unsafe_code)]

//! Typed conflict model for Simoder-owned region allocations: claimants, conflict kinds, winners,
//! losers and both resolutions.

use super::AllocationSpace;
/// One side of a conflict: the mod, region and optional city that claimed an allocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claimant {
    /// Mod manifest id (or directory id) that declared the region.
    pub mod_id: String,
    /// Region name.
    pub region: String,
    /// City name when the conflict concerns one city of the region.
    pub city: Option<String>,
}

impl Claimant {
    /// Render as `mod:region` or `mod:region/city` for logs and reports.
    pub fn describe(&self) -> String {
        match &self.city {
            Some(city) => format!("{}:{}/{}", self.mod_id, self.region, city),
            None => format!("{}:{}", self.mod_id, self.region),
        }
    }
}

/// Typed conflict kind carrying the contested names and ids.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConflictKind {
    /// Two mods claim the same region name; the earlier claim wins.
    RegionName {
        /// Contested region name.
        region: String,
        /// Mod id that won the name.
        winner_mod: String,
        /// Mod id that lost the name.
        loser_mod: String,
    },
    /// A region or city name collides with a retail region name.
    RetailName {
        /// The colliding authored name.
        name: String,
        /// Canonical retail region name it collides with.
        retail: &'static str,
        /// City name when the collision is a city name.
        city: Option<String>,
    },
    /// A persisted id lies in a retail-owned position.
    RetailSlot {
        /// Identity space of the reserved id.
        space: AllocationSpace,
        /// The reserved value.
        value: u32,
        /// Claimant holding the reserved value.
        holder: String,
    },
    /// Two regions hold the same region-list slot.
    RegionSlot {
        /// Contested region-list slot.
        slot: u32,
        /// Earlier claimant that keeps the slot.
        first: String,
        /// Losing claimant.
        second: String,
    },
    /// A region-list slot lies above the maximum custom region slot
    /// (`MAX_CUSTOM_REGION_SLOT`, `0x000F_FFFF`), whose reserved internal EGB unit-uid block no
    /// longer fits below `i32::MAX`; the region is refused rather than truncating that block.
    RegionSlotRange {
        /// Offending region-list slot.
        slot: u32,
    },
    /// Two cities hold the same box slot in one region.
    BoxSlot {
        /// Contested box slot.
        slot: u32,
        /// Earlier claimant that keeps the slot.
        first: String,
        /// Losing claimant.
        second: String,
    },
    /// Two cities hold the same environment group.
    Environment {
        /// Contested environment id.
        environment: u32,
        /// Earlier claimant that keeps the environment.
        first: String,
        /// Losing claimant.
        second: String,
    },
    /// Two cities hold the same city uid.
    CityUid {
        /// Contested city uid.
        uid: u32,
        /// Earlier claimant that keeps the uid.
        first: String,
        /// Losing claimant.
        second: String,
    },
    /// A pinned city uid (or an exhausted site-uid allocation) lies outside the allocatable EGB
    /// site-uid range `1..=MAX_ALLOCATABLE_SITE_UID` (`0x5FFF_FFFF`), including the reserved
    /// internal-unit namespace `0x6000_0000..=MAX_SITE_UID`; EGB writes site uids into a
    /// non-negative `i32` bin and never saturates or wraps.
    UidRange {
        /// Identity space of the offending value (`CityUid` for city and Great Work site uids).
        space: AllocationSpace,
        /// Offending value; `MAX_ALLOCATABLE_SITE_UID` for an exhausted high-range allocation and
        /// `REGION_VIEW_BOX_UID_LIMIT` for an exhausted low region-view box-uid allocation.
        value: u32,
        /// Claimant holding the offending value (the region claimant on exhaustion).
        holder: String,
    },
    /// A shared-plot region's generated region-unit table would contain duplicate site uids: an
    /// anchor city uid lies outside the retail anchor low range `1026..=1024+N+2`, the Great
    /// Work count is not exactly one, or the required retail Great Work slot uid (`1024+N+3`)
    /// is already occupied. The allocator refuses the region instead of substituting another low
    /// uid, because the next uid (`1024+N+4`) is the table's first regular slot uid.
    SharedPlotUid {
        /// Offending site uid (the required Great Work slot uid when it is occupied or the
        /// Great Work count is unsupported).
        uid: u32,
        /// Claimant whose shared-plot site-uid set cannot be allocated.
        holder: String,
    },
}

impl ConflictKind {
    /// Stable machine-readable conflict id (`region-name`, `retail-name`, `retail-slot`, …).
    pub const fn id(&self) -> &'static str {
        match self {
            Self::RegionName { .. } => "region-name",
            Self::RetailName { .. } => "retail-name",
            Self::RetailSlot { .. } => "retail-slot",
            Self::RegionSlot { .. } => "region-slot",
            Self::RegionSlotRange { .. } => "region-slot-range",
            Self::BoxSlot { .. } => "box-slot",
            Self::Environment { .. } => "environment",
            Self::CityUid { .. } => "city-uid",
            Self::UidRange { .. } => "uid-range",
            Self::SharedPlotUid { .. } => "shared-plot-uid",
        }
    }
}

/// One recorded conflict: first-wins winner (when there is one), losing claimant and both resolutions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AllocationConflict {
    /// Typed conflict with the contested names and ids.
    pub kind: ConflictKind,
    /// Winner that keeps the allocation; `None` for retail-name/retail-slot refusals.
    pub winner: Option<Claimant>,
    /// Losing claimant whose region is `Failed` and refused.
    pub loser: Claimant,
    /// Both resolutions: disable the winner or rename the losing region/city.
    pub resolution: String,
}

impl AllocationConflict {
    /// Stable conflict id (`region-name`, `retail-name`, `retail-slot`, …).
    pub const fn id(&self) -> &'static str {
        self.kind.id()
    }
}
