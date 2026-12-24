#![forbid(unsafe_code)]

//! Great Work site-uid formula, validation and EGB site-uid range.
//!
//! The **allocator** (`allocate_regions`) owns real Great Work site uids: every region reserves
//! its city uids and then its Great Work slot uids in the batched `CityUid` space, so slot uids
//! are globally unique against every city uid and slot uid of the batch (default binding: a
//! region with `n` cities and `g` slots gets cities `base..base+n` and slots
//! `base+n..base+n+g`, reproducing Vanilla Caspiar: cities `1026..=1031`, slots `1032`, `1033`).
//!
//! This module keeps the default-binding formula ([`great_work_site_uid`],
//! [`great_work_site_uids`]), the representable site-uid range and the reserved **internal EGB
//! unit-uid namespace** in one place. EGB writes site uids into the non-negative `i32` bin
//! `0x29BFE583`; a site uid must therefore be in `1..=[`MAX_SITE_UID`]` (`i32::MAX`).
//!
//! # Native region-view box uids
//!
//! The native region view reads every city-state CityBox (`0xEAD38A03`) and Great Work proxy
//! (`0x32324E80`) `0x29BFE583` site bin through `kResourceRegionalBoxUniqueID`, clamps values
//! at or above [`REGION_VIEW_BOX_UID_LIMIT`] (`1_000_000`) to the `1000000` placeholder, and
//! keys `mRegionViewItems`/`mRegionData.mBoxes`/`mGreatWorksRegional` by the resulting amount.
//! Every allocated city and Great Work site uid must therefore be a region-view box id below the
//! limit, or the city/GW markers, buttons, names and claim-rating lookups vanish (live probe
//! 2026-12-23: retail Great Work uid `1032` resolved; allocated `0x534D_0009` clamped to
//! `1000000`, which broke the Confluence region-view Great Work marker, lookup and highlight
//! ring; Poznań region 89 with default `0x534D_0009..=0x534D_0010` city/Great Work uids showed
//! no city or Great Work markers at all).
//!
//! Default allocation therefore starts at [`REGION_VIEW_BOX_UID_BASE`] (`1026`) inside the low
//! box range and keeps globally unique low uids across the batch. A region whose persisted city
//! pins are high (`0x534D_0000+`, legacy regions created before this rule) keeps them and
//! allocates its remaining ids high, so existing saves stay behaviour-compatible (their region
//! view remains clamped; no silent remap).
//!
//! Low-uid regions follow the retail region-unit slot convention `1024 + slot`
//! ([`REGION_UNIT_SLOT_UID_BASE`]); shared-plot regions place the Great Work at slot `N+3`
//! ([`shared_plot_great_work_slot_uid`]) and keep their anchors in `1026..=1024 + N + 2`.
//! Because the shared-plot table generates its regular/tail/singleton uids from `1024 + slot`
//! upward, a shared-plot region requires the exact retail slot uid, and a collision is refused
//! with [`ConflictKind::SharedPlotUid`](super::ConflictKind::SharedPlotUid) rather than
//! substituting the next low uid. When a batch contains a shared-plot region, its generated low
//! uids are kept disjoint from other regions by reserving
//! `[REGION_UNIT_SLOT_UID_BASE, SHARED_PLOT_LOW_UID_BLOCK_END)` for shared-plot tables; other
//! regions start their low uids at [`SHARED_PLOT_LOW_UID_BLOCK_END`].
//!
//! # Site uids and internal unit uids
//!
//! Site uids identify a city or a Great Work (and appear in `0x29BFE583` bins and region/city
//! cluster units). Every other EGB unit carries an **internal unit uid** (telemetry, controller,
//! auxiliary region units, trade links, portals, …). The game keeps region-state unit uids in a
//! process-wide table across region switches: when a second region's region-state unit uid equals
//! one retained from the previous region, the second load fails with `SC_CITY_LOAD_FAILED_ERROR
//! 102` before any city instance opens. Internal uids therefore may not be derived from
//! `max(site uid) + 1`: that range runs into the next region's allocated city/Great-Work uids.
//!
//! The top of the representable range is reserved for internal uids:
//! `0x6000_0000..=[`MAX_SITE_UID`]`. The allocator refuses pinned site uids there, and each
//! region slot owns one 512-uid block:
//!
//! - region-state internal uids: `base + 0..256` ([`region_internal_unit_uid_base`]);
//! - city-state internal uids: `base + 256..512` ([`city_internal_unit_uid_base`]).
//!
//! Adjacent region slots therefore have disjoint internal-uid blocks, and because site uids stay
//! below `0x6000_0000` they never collide with any internal uid. A region slot must fit
//! `0..=[`MAX_CUSTOM_REGION_SLOT`]` (`0x000F_FFFF`) for that block to fit; the allocator refuses a
//! pinned or newly allocated slot above it with `region-slot-range`.

/// Largest site uid representable in the EGB `0x29BFE583` site bin (non-negative `i32`).
pub const MAX_SITE_UID: u32 = i32::MAX as u32;

/// Base of the Simoder-owned internal EGB unit-uid namespace (`0x6000_0000`).
///
/// Values in `0x6000_0000..=MAX_SITE_UID` are reserved for internal unit uids and are never
/// allocated as city or Great Work site uids. See the module docs for the per-region block layout.
pub const INTERNAL_UNIT_UID_BASE: u32 = 0x6000_0000;

/// Largest site uid the allocator may hand to a city or Great Work (`0x5FFF_FFFF`).
///
/// The next value, [`INTERNAL_UNIT_UID_BASE`], starts the reserved internal-unit namespace.
pub const MAX_ALLOCATABLE_SITE_UID: u32 = INTERNAL_UNIT_UID_BASE - 1;

/// Number of internal unit uids reserved per region slot (`512`).
pub const INTERNAL_UNIT_UID_STRIDE: u32 = 512;

/// Offset of the city-state internal-uid sub-block inside a region slot's block (`256`).
///
/// Region-state internal units use `base + 0..256`; city-state internal units use
/// `base + 256..512`.
pub const INTERNAL_UNIT_UID_CITY_OFFSET: u32 = 256;

/// Largest region-list slot whose internal-unit block fits below [`MAX_SITE_UID`] (`0x000F_FFFF`).
///
/// `INTERNAL_UNIT_UID_BASE + slot * 512 + 511 <= MAX_SITE_UID`; the allocator refuses a pinned or
/// allocated region slot above this value so the reserved internal-uid block is never truncated.
pub const MAX_CUSTOM_REGION_SLOT: u32 =
    (MAX_SITE_UID - INTERNAL_UNIT_UID_BASE + 1) / INTERNAL_UNIT_UID_STRIDE - 1;

/// Whether `site_uid` fits the EGB site bin (`1..=MAX_SITE_UID`): zero and values above
/// `i32::MAX` are not representable.
pub const fn is_representable_site_uid(site_uid: u32) -> bool {
    site_uid != 0 && site_uid <= MAX_SITE_UID
}

/// Whether `site_uid` may be allocated to a city or Great Work (`1..=MAX_ALLOCATABLE_SITE_UID`).
///
/// Unlike [`is_representable_site_uid`], this excludes the reserved internal-unit namespace
/// `0x6000_0000..=MAX_SITE_UID`.
pub const fn is_allocatable_site_uid(site_uid: u32) -> bool {
    site_uid != 0 && site_uid <= MAX_ALLOCATABLE_SITE_UID
}

/// Base of retail region-unit slot uids (`1024`): regular region-state slots use `1024 + slot`
/// and the Great Work slot keeps the same convention (retail Confluence: anchors at slots
/// `2..=6` with city uids `1026..=1030`, road-aux tail at slot `7`, Great Work at slot `8` →
/// uid `1032`).
pub const REGION_UNIT_SLOT_UID_BASE: u32 = 1024;

/// Exclusive upper bound of the native region-view box-id range (`1_000_000`).
///
/// The native region view reads a city-state unit's `0x29BFE583` site bin through
/// `kResourceRegionalBoxUniqueID` and clamps values at or above `1_000_000` to the `1000000`
/// placeholder (live probe 2026-12-23: retail Great Work uid `1032` resolved; `0x534D_0009`
/// clamped to `1000000`). Sites of a region whose city uids are retail box ids must stay below
/// this limit.
pub const REGION_VIEW_BOX_UID_LIMIT: u32 = 1_000_000;

/// First default city/Great Work site uid in the native region-view box-id range (`1026`).
///
/// Unpinned city uids and Great Work slot uids are allocated in the low region-view box range
/// starting here, so the city-state CityBox and Great Work proxy `0x29BFE583` bins (and the
/// region's box uids) stay below [`REGION_VIEW_BOX_UID_LIMIT`] and the native region view keys
/// its items. Retail Confluence box uids start at `1026`; shared-plot anchors start here and the
/// shared-plot Great Work slot is `1024 + N + 3` ([`shared_plot_great_work_slot_uid`]). When a
/// batch contains a shared-plot region, other regions start at
/// [`SHARED_PLOT_LOW_UID_BLOCK_END`] instead.
pub const REGION_VIEW_BOX_UID_BASE: u32 = 1026;

/// Exclusive end of the low region-view box-uid block reserved for shared-plot region tables
/// (`16384`).
///
/// A shared-plot table uses `1024`/`1025` for controller/telemetry, the region's city uids for
/// its anchors, `1024 + N + 3` for the Great Work and `1024 + slot` for every generated
/// regular/tail/singleton unit (Confluence `N=5`: `157` records, highest uid `1182`,
/// `next_uid = 1183`; the dominating term is ten slots per unordered city pair, so the block
/// covers shared-plot tables up to roughly fifty cities). When the batch contains a shared-plot
/// region, every other region's low city and Great Work uids start at this value, so a non-shared
/// low-uid region can never take a uid equal to a generated shared-plot table uid (the F-11
/// collision: e.g. Confluence slot 13 uid `1037`). A shared-plot table whose generated uids
/// exceed this bound is outside the reserved block (recorded residual; fail-closed bound planned
/// with the shared-plot size limits).
pub const SHARED_PLOT_LOW_UID_BLOCK_END: u32 = 16_384;

/// Whether `uid` fits the native region-view box-id range (`1..REGION_VIEW_BOX_UID_LIMIT`).
pub const fn is_region_view_box_uid(uid: u32) -> bool {
    uid != 0 && uid < REGION_VIEW_BOX_UID_LIMIT
}

/// Retail region-unit slot uid of the shared-plot Great Work slot for a region with
/// `city_count` cities.
///
/// The shared-plot layout places anchors at slots `2..=N+1`, the first road-aux tail marker at
/// `N+2`, and the Great Work at `N+3`; the slot uid is `1024 + slot` (Confluence `N=5` →
/// `1032`). Shared-plot declarations carry exactly one Great Work, so `index` must be `0`:
/// any later index would equal the table's first regular slot uid `1024 + N + 4 + (index - 1)`
/// and is rejected (`None`). Returns `None` when the uid would not be a region-view box uid.
pub fn shared_plot_great_work_slot_uid(city_count: usize, index: usize) -> Option<u32> {
    if index != 0 {
        return None;
    }
    let count = u32::try_from(city_count).ok()?;
    let uid = REGION_UNIT_SLOT_UID_BASE
        .checked_add(count)?
        .checked_add(3)?;
    is_region_view_box_uid(uid).then_some(uid)
}

/// Whether `uid` is a low region-view box uid allowed for a shared-plot anchor with
/// `city_count` cities: `1026..=1024 + N + 2`.
///
/// The shared-plot region-unit table uses `1024`/`1025` for the controller/telemetry units, the
/// retail Great Work slot uid `1024 + N + 3` for the Great Work, and generates regular/tail slot
/// uids from `1024 + N + 4` upward. A low anchor uid outside `1026..=1024 + N + 2` would
/// duplicate one of those generated uids; high Simoder-namespace anchor uids never collide with
/// the low table uids and are not checked here.
pub fn is_shared_plot_anchor_low_uid(city_count: usize, uid: u32) -> bool {
    let Some(great_work_uid) = shared_plot_great_work_slot_uid(city_count, 0) else {
        return false;
    };
    uid >= REGION_UNIT_SLOT_UID_BASE + 2 && uid < great_work_uid
}

/// Whether `uid` lies in the reserved internal EGB unit-uid namespace (`0x6000_0000..=MAX_SITE_UID`).
pub const fn is_internal_unit_uid(uid: u32) -> bool {
    uid >= INTERNAL_UNIT_UID_BASE && uid <= MAX_SITE_UID
}

/// Region-state internal-unit uid base for a custom region slot, or `None` when the slot's block
/// would exceed [`MAX_SITE_UID`] (`slot > MAX_CUSTOM_REGION_SLOT`).
pub const fn region_internal_unit_uid_base(slot: u32) -> Option<u32> {
    if slot > MAX_CUSTOM_REGION_SLOT {
        return None;
    }
    Some(INTERNAL_UNIT_UID_BASE + slot * INTERNAL_UNIT_UID_STRIDE)
}

/// City-state internal-unit uid base for a custom region slot, or `None` when the slot's block
/// would exceed [`MAX_SITE_UID`].
pub const fn city_internal_unit_uid_base(slot: u32) -> Option<u32> {
    match region_internal_unit_uid_base(slot) {
        Some(base) => Some(base + INTERNAL_UNIT_UID_CITY_OFFSET),
        None => None,
    }
}

/// Whether `base` is a valid region-state internal-unit base (a reserved, 512-aligned block start
/// whose full block fits below [`MAX_SITE_UID`]).
pub const fn is_region_internal_unit_uid_base(base: u32) -> bool {
    base >= INTERNAL_UNIT_UID_BASE
        && base <= MAX_SITE_UID - INTERNAL_UNIT_UID_STRIDE + 1
        && (base - INTERNAL_UNIT_UID_BASE).is_multiple_of(INTERNAL_UNIT_UID_STRIDE)
}

/// Default-binding site uid of Great Work slot `index` for a region whose first allocated city
/// uid is `base_city_uid` and which has `city_count` cities:
/// `base_city_uid + city_count + index` (Vanilla Caspiar: base `1026`, count `6`, slots `1032`,
/// `1033`).
///
/// This is the **default-binding formula** only. Real synthesis uses the uids allocated by the
/// allocator and threaded through [`super::AllocationState`]-driven `SynthesisBinding`; pinned
/// or multi-region allocations reserve slot uids per region and need not be contiguous with the
/// first city uid.
///
/// Returns `None` when the computed uid is not allocatable (`> MAX_ALLOCATABLE_SITE_UID`, which
/// keeps it below the reserved internal-unit namespace, or zero) or when the sum overflows `u32`.
pub fn great_work_site_uid(base_city_uid: u32, city_count: usize, index: usize) -> Option<u32> {
    let count = u32::try_from(city_count).ok()?;
    let index = u32::try_from(index).ok()?;
    let site_uid = base_city_uid.checked_add(count)?.checked_add(index)?;
    is_allocatable_site_uid(site_uid).then_some(site_uid)
}

/// All default-binding Great Work site uids of a region in declaration order (see
/// [`great_work_site_uid`]).
///
/// Returns `None` when any slot uid is not allocatable (below the reserved internal-unit
/// namespace and within the EGB site bin).
pub fn great_work_site_uids(
    base_city_uid: u32,
    city_count: usize,
    great_work_count: usize,
) -> Option<Vec<u32>> {
    (0..great_work_count)
        .map(|index| great_work_site_uid(base_city_uid, city_count, index))
        .collect()
}
