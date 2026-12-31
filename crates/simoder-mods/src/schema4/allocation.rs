#![forbid(unsafe_code)]

//! Simoder-owned global allocation and conflict reporting for Schema 4 regions
//! (ADR-0004 "Globally unique declarations belong to Simoder", ADR-0005 §2).
//!
//! A Schema 4 mod declares **names and geometry only**; it never declares a region-list slot, a
//! city `environment` group, a city uid or a box slot. This pure module allocates them
//! deterministically. The numbers of a new map follow from the names of its region and cities
//! (`name_numbers.rs`), so that they are the same on every PC. The list below shows the local
//! numbers of a map that was numbered before, that clashes with another map or that has a shared
//! plot:
//!
//! - **region-list slot** — from [`FIRST_CUSTOM_REGION_SLOT`] (`15`) upward, never from the retail
//!   catalogue's `0..=14` positions ([`is_retail_region_slot`]). The persisted sidecar
//!   (`region_slots.toon`) remains the slot owner: [`AllocationState::region_slots`] is the
//!   existing map, a pinned free slot is kept, and [`RegionFrameworkReport::allocated_region_slots`]
//!   is the updated map to persist;
//! - **per-city environment group** — unique Simoder-owned id per city from
//!   [`SIMODER_ENVIRONMENT_BASE`], so a mixed-size region gets a distinct environment per city;
//! - **per-city uid** — unique region-view box uid per city from [`REGION_VIEW_BOX_UID_BASE`]
//!   (`1026`) unless the city already has a persisted pin in [`AllocationState`]. Default city
//!   uids stay below [`REGION_VIEW_BOX_UID_LIMIT`] (`1_000_000`), so the city-state CityBox
//!   `0x29BFE583` bin and the region's box uid stay below the native
//!   `kResourceRegionalBoxUniqueID` clamp and the region view can key its city markers, buttons
//!   and labels (Poznań region 89 with high uids showed none). A region with an existing high
//!   (`0x534D_0000+`) city pin is a legacy region: its pins are kept and its remaining city and
//!   Great Work uids stay in that high Simoder namespace (behaviour-compatible; its region view
//!   remains clamped; no silent remap);
//! - **per-region Great Work site uids** — after a region's city uids are allocated, its declared
//!   Great Work slots reserve the next free `CityUid` values in the same pool (a region with `n`
//!   cities and `g` slots gets cities then slots in one contiguous block when unpinned; default
//!   binding: `REGION_VIEW_BOX_UID_BASE + n` onwards, e.g. Poznań `1026..=1030` cities and
//!   `1031..=1033` slots). Low-uid regions keep Great Work slot uids in the low box range: a
//!   shared-plot region requires the retail region-unit slot uid (`1024 + slot`, Great Work slot
//!   `n + 3`; Confluence `1032`, see [`shared_plot_great_work_slot_uid`]) and refuses an occupied
//!   slot uid, a Great Work count other than one, or a low anchor uid outside
//!   `1026..=1024 + n + 2` with [`ConflictKind::SharedPlotUid`] instead of substituting a uid the
//!   region-unit table already generates; other low-uid regions take the next free box uids after
//!   their city uids. This keeps the city-state Great Work proxy's `0x29BFE583` site bin below
//!   the native `kResourceRegionalBoxUniqueID` clamp. **Shared-plot block (F-11):** a shared-plot
//!   table generates regular/tail/singleton uids across
//!   `[REGION_UNIT_SLOT_UID_BASE, SHARED_PLOT_LOW_UID_BLOCK_END)`; when the batch contains a
//!   shared-plot region, every other region starts its low uids at
//!   [`SHARED_PLOT_LOW_UID_BLOCK_END`], so the two uid sets stay disjoint. Default low allocation
//!   needs no pre-seeded pins; a fresh allocation state gets low box uids directly (the earlier
//!   fresh-allocation gap is closed). Slot uids are
//!   pinned in [`AllocationState::city_uids`], except the one of a shared plot, so a city or map
//!   that is added later doesn't move them;
//! - **city box slot** — per region, from [`FIRST_CUSTOM_BOX_SLOT`] (`1042`) upward, never from the
//!   retail box range `1026..=1041` ([`is_retail_box_slot`]).
//!
//! Region/template identity is the region **name** (ADR-0004 "Compatibility and versioning"); no
//! separate numeric argument is allocated. Allocations are **per region**: one mod declaring
//! several regions receives independent allocations and no region shadows another. Box slots are
//! independent per region (a box slot lives inside its region); region-list slots, environments,
//! city uids and Great Work site uids are globally unique across the batch.
//!
//! Site uids (city uids and Great Work slot uids) are written into the non-negative `i32` EGB
//! site bin `0x29BFE583`, so they must lie in `1..=MAX_SITE_UID` (`i32::MAX`). The top of that
//! range, `0x6000_0000..=MAX_SITE_UID`, is reserved for internal EGB unit uids
//! ([`INTERNAL_UNIT_UID_BASE`], [`MAX_ALLOCATABLE_SITE_UID`]): a pinned city uid there is refused
//! with [`ConflictKind::UidRange`] and unpinned ids are allocated only up to
//! [`MAX_ALLOCATABLE_SITE_UID`]. Each custom region slot owns a 512-uid internal block
//! ([`region_internal_unit_uid_base`], [`city_internal_unit_uid_base`]); region slots above
//! [`MAX_CUSTOM_REGION_SLOT`] are refused with [`ConflictKind::RegionSlotRange`] instead of
//! truncating that block.
//!
//! # Determinism and first-wins
//!
//! Allocation order is **activation order, then manifest id, then region name**; cities inside a
//! region are ordered by name. The caller passes the regions in activation order, and the same
//! requests, state and order always produce the same report (no clock, randomness, environment or
//! map-iteration influence).
//!
//! A conflict is explicit and **first-wins**: the earlier claim keeps its allocation and stays
//! active; the losing region is `Failed` with an [`AllocationConflict`] naming the winner, the
//! loser, the contested id and both resolutions (disable one / rename the losing region). A
//! retail-name or retail-slot collision has no winner: the region is refused and the retail position
//! stays untouched. Nothing is silently remapped into a retail range and no retail
//! environment/uid/box is ever written.
//!
//! # Report
//!
//! [`RegionFrameworkReport::log_line`] renders the machine-readable diagnostic
//! `region-framework regions=<n> slots=<n> conflicts=<n>` (`regions` = requested regions, `slots` =
//! active regions holding a region-list slot, `conflicts` = recorded conflicts).
//! [`RegionFrameworkReport::conflicts`] is the typed list; each [`ConflictKind`] has a stable
//! [`ConflictKind::id`] (`region-name`, `retail-name`, `retail-slot`, `region-slot`,
//! `region-slot-range`, `box-slot`, `environment`, `city-uid`, `uid-range`, `shared-plot-uid`).
//!
//! The module is pure: no I/O, no sidecar read/write. Loader integration (Mods-list status,
//! warning emission, sidecar persistence) is handled by the loader bridge.
//!
//! # Canonical retail catalogue
//!
//! [`RETAIL_REGION_NAMES`], [`is_retail_region_slot`], [`is_retail_box_slot`] and
//! [`is_reserved_id`] are the canonical owners of the retail names and reserved positions shared by
//! the schema-4 parser, validator and framework allocator. The retail name seed catalogue lives
//! here; extending it is a data change, not a schema change.

mod allocate;
mod conflicts;
pub(super) mod name_numbers;
mod retail;
mod site_uids;

pub use allocate::allocate_regions;
pub use conflicts::{AllocationConflict, Claimant, ConflictKind};
pub use name_numbers::{NAME_ENVIRONMENT_BASE, NAME_REGION_SLOT_BASE, NAME_UID_BASE};
pub use retail::{
    AllocationSpace, FIRST_CUSTOM_BOX_SLOT, FIRST_CUSTOM_REGION_SLOT, RETAIL_BOX_SLOT_FIRST,
    RETAIL_BOX_SLOT_LAST, RETAIL_REGION_NAMES, RETAIL_REGION_SLOT_COUNT, SIMODER_CITY_UID_BASE,
    SIMODER_ENVIRONMENT_BASE, is_reserved_id, is_retail_box_slot, is_retail_region_slot,
    retail_name_collision,
};
pub use site_uids::{
    INTERNAL_UNIT_UID_BASE, INTERNAL_UNIT_UID_CITY_OFFSET, INTERNAL_UNIT_UID_STRIDE,
    MAX_ALLOCATABLE_SITE_UID, MAX_CUSTOM_REGION_SLOT, MAX_SITE_UID, REGION_UNIT_SLOT_UID_BASE,
    REGION_VIEW_BOX_UID_BASE, REGION_VIEW_BOX_UID_LIMIT, SHARED_PLOT_LOW_UID_BLOCK_END,
    city_internal_unit_uid_base, great_work_site_uid, great_work_site_uids,
    is_allocatable_site_uid, is_internal_unit_uid, is_region_internal_unit_uid_base,
    is_region_view_box_uid, is_representable_site_uid, is_shared_plot_anchor_low_uid,
    region_internal_unit_uid_base, shared_plot_great_work_slot_uid,
};

use std::collections::BTreeMap;

/// Persistent allocation state the allocator must respect.
///
/// `region_slots` is the `region_slots.toon` sidecar map (region name → region-list slot) and stays
/// the slot owner. The other maps are optional pins from a previous allocation keyed by
/// `"<region>/<city>"`; an existing pin is re-used unchanged so allocations are stable across loads,
/// and an unpinned city takes the next free low region-view box uid (`REGION_VIEW_BOX_UID_BASE`,
/// or `SHARED_PLOT_LOW_UID_BLOCK_END` when the batch contains a shared-plot table). A region
/// with an existing high pin keeps the high Simoder namespace for its remaining uids.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AllocationState {
    /// Persisted region-list slots (`region name → slot`), exactly the sidecar content.
    pub region_slots: BTreeMap<String, u32>,
    /// Pinned per-city environment groups keyed by `"<region>/<city>"`.
    pub environments: BTreeMap<String, u32>,
    /// Pinned per-city uids keyed by `"<region>/<city>"`. The Great Work uids
    /// of a map without a shared plot are pinned here too, as `"<region>/great-work.<index>"`.
    pub city_uids: BTreeMap<String, u32>,
    /// Pinned per-city box slots keyed by `"<region>/<city>"`.
    pub box_slots: BTreeMap<String, u32>,
}

impl AllocationState {
    /// Build the next state from this one and a report so a second pass is stable.
    ///
    /// Active regions' slots, environments, uids and box slots are written; existing stale entries
    /// are preserved (the sidecar migration policy stays with the sidecar owner).
    pub fn apply(&self, report: &RegionFrameworkReport) -> Self {
        let mut next = self.clone();
        for region in report.active_regions() {
            if let Some(slot) = region.region_slot {
                next.region_slots.insert(region.region.clone(), slot);
            }
            if !region.shared_plot {
                for (index, &uid) in region.great_work_uids.iter().enumerate() {
                    let key = name_numbers::great_work_key(&region.region, index);
                    next.city_uids.insert(key, uid);
                }
            }
            for city in &region.cities {
                let key = format!("{}/{}", region.region, city.city);
                next.environments.insert(key.clone(), city.environment);
                next.city_uids.insert(key.clone(), city.city_uid);
                next.box_slots.insert(key, city.box_slot);
            }
        }
        next
    }
}

/// One city that needs Simoder-owned identities.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CityAllocationRequest {
    /// City name (unique within its region).
    pub city: String,
    /// City width in meters (carried through for the caller's profile).
    pub width_meters: u32,
    /// City height in meters (carried through for the caller's profile).
    pub height_meters: u32,
}

/// One region declared by one mod; the request slice is in activation order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegionAllocationRequest {
    /// Mod manifest id (or directory id) that declares the region.
    pub mod_id: String,
    /// Region name (globally unique identity).
    pub region: String,
    /// Cities of the region; the allocator sorts them by name before allocating.
    pub cities: Vec<CityAllocationRequest>,
    /// Number of Great Work slots declared by the region (`[[map.greatWorks]]`); their site uids
    /// are allocated after the region's city uids, in declaration order.
    pub great_work_count: usize,
    /// Whether the region declares a shared-plot layout (`shared-plot.toml`).
    ///
    /// The shared-plot region-unit table places anchors at slots `2..=N+1` (using the region's
    /// city uids), the Great Work at `N+3` (using the allocated Great Work site uid) and every
    /// regular/tail slot at `1024 + slot` from `1024 + N + 4` upward. When every city uid is a
    /// persisted low region-view box uid (`< 1_000_000`), the Great Work site uid must be exactly
    /// the retail region-unit slot uid `1024 + N + 3` (Confluence `1032`); the region is refused
    /// with [`ConflictKind::SharedPlotUid`] when that uid is occupied, when the Great Work count
    /// is not one, or when a low city uid lies outside the retail anchor range
    /// `1026..=1024 + N + 2` (so `1032+` can never duplicate a generated table uid). This
    /// low-uid path requires existing low city pins: the allocator does not pin retail uids by
    /// itself. Shared-plot regions with unpinned cities keep the Simoder namespace allocation
    /// (fresh-allocation region-view gap, owner: lead). Other low-uid regions take the next free
    /// box uids after their city uids. Unpinned/custom regions keep the Simoder namespace
    /// allocation.
    pub shared_plot: bool,
}

/// One allocated city: its Simoder-owned identities and declared extents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AllocatedCity {
    /// City name.
    pub city: String,
    /// City width in meters.
    pub width_meters: u32,
    /// City height in meters.
    pub height_meters: u32,
    /// Simoder-owned environment group, unique per city.
    pub environment: u32,
    /// Simoder-owned city uid, unique per city.
    pub city_uid: u32,
    /// Per-region city box slot, unique within the region and outside the retail range.
    pub box_slot: u32,
}

/// Outcome of one requested region.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AllocatedRegion {
    /// Mod manifest id that declared the region.
    pub mod_id: String,
    /// Region name.
    pub region: String,
    /// `true` when the region is active and playable; `false` when it is `Failed`.
    pub active: bool,
    /// Assigned region-list slot (only for active regions).
    pub region_slot: Option<u32>,
    /// Allocated cities in name order (empty for a failed region).
    pub cities: Vec<AllocatedCity>,
    /// Allocated Great Work site uids in slot declaration order (empty when the region has no
    /// slots or failed allocation). Globally unique against all city and Great Work uids of the
    /// batch; each value is in `1..=MAX_SITE_UID`.
    pub great_work_uids: Vec<u32>,
    /// Whether the numbers follow from the names of the region and its cities, so that they are the
    /// same on every PC. `false`: they are local to this PC.
    pub numbered_by_name: bool,
    /// Whether the region has a shared-plot table. Its Great Work uid follows from its city count
    /// and isn't pinned.
    pub shared_plot: bool,
    /// Index into [`RegionFrameworkReport::conflicts`] when the region failed.
    pub conflict: Option<usize>,
}

/// Result of one allocation pass: active and failed regions plus typed conflicts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegionFrameworkReport {
    /// Per-region outcomes in deterministic order (activation order, manifest id, region name).
    pub regions: Vec<AllocatedRegion>,
    /// All recorded conflicts in deterministic order, first-wins winners included.
    pub conflicts: Vec<AllocationConflict>,
}

impl RegionFrameworkReport {
    /// Regions that are active (allocated, playable).
    pub fn active_regions(&self) -> impl Iterator<Item = &AllocatedRegion> {
        self.regions.iter().filter(|region| region.active)
    }

    /// Regions that failed (refused, with a conflict).
    pub fn failed_regions(&self) -> impl Iterator<Item = &AllocatedRegion> {
        self.regions.iter().filter(|region| !region.active)
    }

    /// Typed conflict that failed `region`, when it failed.
    pub fn conflict_for(&self, region: &AllocatedRegion) -> Option<&AllocationConflict> {
        region.conflict.map(|index| &self.conflicts[index])
    }

    /// Updated `region_slots.toon` map: active regions' region-list slots, in region-name order.
    ///
    /// Existing stale entries are not returned; the caller owns the sidecar migration policy.
    /// Failed regions are never included, so a refused region never claims a slot.
    pub fn allocated_region_slots(&self) -> BTreeMap<String, u32> {
        self.active_regions()
            .filter_map(|region| region.region_slot.map(|slot| (region.region.clone(), slot)))
            .collect()
    }

    /// One machine-readable line: `region-framework regions=… slots=… conflicts=…`.
    ///
    /// `regions` is the requested region count, `slots` the active regions holding a region-list
    /// slot, `conflicts` the number of recorded conflicts.
    pub fn log_line(&self) -> String {
        format!(
            "region-framework regions={} slots={} conflicts={}",
            self.regions.len(),
            self.active_regions()
                .filter(|region| region.region_slot.is_some())
                .count(),
            self.conflicts.len()
        )
    }
}
