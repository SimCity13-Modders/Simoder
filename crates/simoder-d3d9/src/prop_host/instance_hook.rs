//! Per-instance `cEcoUnit::ApplyRule` detour and fixed-size active scale table.
//!
//! Mounted at the crate root (`#[path = "prop_host/instance_hook.rs"]`) so the x86 retail FFI
//! module can keep `#[allow(unsafe_code)]` strictly inside
//! `#[cfg(all(windows, target_pointer_width = "32", not(test)))]`. The safe shared table and
//! applied-observation ring are zero-allocation / lock-bounded and also drive offline tests.

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use parking_lot::Mutex;
use simoder_formats::BuildingRef;

use crate::prop_host::ActiveInstanceBinScale;

/// Verified `cEcoResourceBin` ABI layout (12 bytes) at `mpBegin[index]`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub struct EcoResourceBinRaw {
    /// 16-bit resource index.
    pub resource_index: u16,
    /// 16-bit collision-chain next index.
    pub next_index: u16,
    /// Signed current bin amount.
    pub amount: i32,
    /// Signed bin capacity.
    pub capacity: i32,
}

const _: () = assert!(std::mem::size_of::<EcoResourceBinRaw>() == 12);

/// Verified `cEcoResourceBins` header layout (12 bytes: begin/end/capacity pointers).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub struct EcoResourceBinsHeader {
    /// `mpBegin` pointer to the first 12-byte bin record.
    pub mp_begin: u32,
    /// `mpEnd` pointer one past the last bin record.
    pub mp_end: u32,
    /// `mpCapacity` vector capacity pointer.
    pub mp_capacity: u32,
}

const _: () = assert!(std::mem::size_of::<EcoResourceBinsHeader>() == 12);

/// Maximum recorded hook apply observations kept between game-thread polls.
const MAX_APPLIED_OBSERVATIONS: usize = 128;

/// Dynamic active scale table read by the detour with `try_lock` only. Allocation happens
/// only when the host republishes the derived override list, never inside the detour.
type ActiveScaleTable = Vec<ActiveInstanceBinScale>;

static ACTIVE_SCALES: Mutex<ActiveScaleTable> = Mutex::new(Vec::new());
static ACTIVE_SCALE_COUNT: AtomicU32 = AtomicU32::new(0);
/// Last non-null active-city `cEcoGame*` passed to the `cEcoUnit::ApplyRule` detour (`0` if unknown).
#[allow(dead_code)]
static LAST_APPLY_RULE_GAME_PTR: AtomicUsize = AtomicUsize::new(0);

/// Fixed observation ring recording `(BuildingRef, property_id)` scales applied by the detour.
struct AppliedObservationRing {
    entries: [Option<(BuildingRef, u32)>; MAX_APPLIED_OBSERVATIONS],
    next: usize,
    len: usize,
}

impl AppliedObservationRing {
    /// Construct an empty ring without heap allocation.
    const fn new() -> Self {
        Self {
            entries: [None; MAX_APPLIED_OBSERVATIONS],
            next: 0,
            len: 0,
        }
    }
}

static APPLIED_OBSERVATIONS: Mutex<AppliedObservationRing> =
    Mutex::new(AppliedObservationRing::new());

/// Replace the hook scale table with `scales` (unbounded by count).
///
/// Called by `GlobalPropHost` whenever instance overrides, the building feed, or definition
/// values change. The detour observes the new list through [`ACTIVE_SCALE_COUNT`].
pub(crate) fn sync_active_instance_scales(scales: &[ActiveInstanceBinScale]) {
    let mut table = ACTIVE_SCALES.lock();
    *table = scales.to_vec();
    ACTIVE_SCALE_COUNT.store(table.len() as u32, Ordering::Release);
}

/// Number of active scales currently visible to the detour fast path.
#[allow(dead_code)]
pub(crate) fn active_instance_scale_count() -> u32 {
    ACTIVE_SCALE_COUNT.load(Ordering::Relaxed)
}

/// Return the last non-null active-city `cEcoGame*` observed by the `ApplyRule` detour.
#[allow(dead_code)]
pub(crate) fn last_apply_rule_game_ptr() -> usize {
    LAST_APPLY_RULE_GAME_PTR.load(Ordering::Relaxed)
}

/// Reset the cached active-city `cEcoGame*` pointer when no city is active.
#[allow(dead_code)]
pub(crate) fn clear_last_apply_rule_game_ptr() {
    LAST_APPLY_RULE_GAME_PTR.store(0, Ordering::Relaxed);
}

/// Record one `(building_ref, property_id)` scale application without heap allocation.
///
/// Uses `try_lock` so a busy reader can never stall the game thread; a missed record is harmlessly
/// retried on the next `ApplyRule` call.
#[cfg(any(test, all(windows, target_pointer_width = "32", not(test))))]
pub(crate) fn record_instance_apply_observation(building_ref: BuildingRef, property_id: u32) {
    let Some(mut ring) = APPLIED_OBSERVATIONS.try_lock() else {
        return;
    };
    let index = ring.next;
    ring.entries[index] = Some((building_ref, property_id));
    ring.next = (index + 1) % MAX_APPLIED_OBSERVATIONS;
    if ring.len < MAX_APPLIED_OBSERVATIONS {
        ring.len += 1;
    }
}

/// Drain and return every recorded `(building_ref, property_id)` apply observation.
pub(crate) fn drain_instance_apply_observations() -> Vec<(BuildingRef, u32)> {
    let mut ring = APPLIED_OBSERVATIONS.lock();
    let out: Vec<(BuildingRef, u32)> = ring.entries.iter().filter_map(|entry| *entry).collect();
    ring.entries.fill(None);
    ring.next = 0;
    ring.len = 0;
    drop(ring);
    out
}

/// Test-only helper used to simulate one verified native detour scale application.
#[cfg(test)]
pub(crate) fn record_synthetic_apply_observation(building_ref: BuildingRef, property_id: u32) {
    record_instance_apply_observation(building_ref, property_id);
}

/// Safe no-op stub on x64/non-Windows/test builds.
#[cfg(not(all(windows, target_pointer_width = "32", not(test))))]
pub fn initialize_instance_hook(_verified_retail_file: bool) -> Result<(), String> {
    Ok(())
}

/// Initialize and install the verified retail x86 `cEcoUnit::ApplyRule` detour.
#[cfg(all(windows, target_pointer_width = "32", not(test)))]
pub fn initialize_instance_hook(verified_retail_file: bool) -> Result<(), String> {
    native::initialize(verified_retail_file)
}

#[cfg(all(windows, target_pointer_width = "32", not(test)))]
mod native {
    #![allow(unsafe_code)]

    use std::ffi::c_void;
    use std::mem::transmute;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    use parking_lot::Mutex;
    use simoder_core::{ResolutionStrategy, resolve_symbol};

    use super::{ACTIVE_SCALES, EcoResourceBinRaw, EcoResourceBinsHeader};
    use crate::prop_host::{ActiveInstanceBinScale, compute_bin_scale_delta};
    use crate::win32_hook_util::{read_bytes_exact, snapshot_loaded_module};

    /// Verified retail `cEcoUnit::ApplyRule` RVA (`VA 0x00620950`).
    const APPLY_RULE_RVA: u32 = 0x0022_0950;
    /// Verified 16-byte `cEcoUnit::ApplyRule` prologue.
    const APPLY_RULE_PROLOGUE: [u8; 16] = [
        0x83, 0xEC, 0x20, 0x53, 0x8B, 0x5C, 0x24, 0x28, 0x55, 0x56, 0x57, 0x8B, 0x7C, 0x24, 0x3C,
        0x8B,
    ];
    /// Verified retail `cEcoResourceBins::FindBin` RVA (`VA 0x0058EC70`).
    const FIND_BIN_RVA: u32 = 0x0018_EC70;
    /// Verified 16-byte `cEcoResourceBins::FindBin` prologue.
    const FIND_BIN_PROLOGUE: [u8; 16] = [
        0x56, 0x8B, 0x74, 0x24, 0x08, 0x57, 0x8B, 0xB9, 0x84, 0x00, 0x00, 0x00, 0x2B, 0xB9, 0x80,
        0x00,
    ];
    /// `cEcoUnit` retail offsets consumed by the detour.
    const UNIT_ID_OFFSET: usize = 0x0C;
    const UNIT_UID_OFFSET: usize = 0x10;
    const UNIT_RESOURCE_BINS_OFFSET: usize = 0x210;

    static ORIGINAL_APPLY_RULE: AtomicU32 = AtomicU32::new(0);
    static FIND_BIN_ADDRESS: AtomicU32 = AtomicU32::new(0);
    static INSTANCE_HOOK_INITIALIZED: AtomicBool = AtomicBool::new(false);
    static INSTALLED_HOOK: Mutex<Option<crate::win32_detour_install::InstalledDetour>> =
        Mutex::new(None);

    /// One matched stack copy of an active scale entry.
    #[derive(Clone, Copy)]
    struct MatchedScale {
        scale: ActiveInstanceBinScale,
        pre_amount: i32,
        pre_valid: bool,
    }

    /// Validate build identity and exact retail prologues, then install the `ApplyRule` detour.
    pub(super) fn initialize(verified_retail_file: bool) -> Result<(), String> {
        if INSTANCE_HOOK_INITIALIZED.load(Ordering::Acquire) {
            return Ok(());
        }
        if !verified_retail_file {
            return Err(
                "per-instance PROP hook requires verified SimCity.exe 10.3.6.0 SHA-256".into(),
            );
        }
        if !simoder_scripting::RETAIL_SIMCITY_EXE_SHA256
            .eq_ignore_ascii_case(crate::config::SUPPORTED_GAME_FILE_SHA256)
        {
            return Err("retail SimCity.exe SHA-256 pin mismatch".into());
        }
        let snapshot = snapshot_loaded_module(None)?;
        let view = snapshot.as_view();
        let image_base = view.image_base;
        let text_start = image_base
            .checked_add(view.text_rva)
            .ok_or_else(|| "SimCity.exe .text start overflow".to_string())?;
        let text_end = text_start
            .checked_add(u32::try_from(view.text.len()).map_err(|_| "text length".to_string())?)
            .ok_or_else(|| "SimCity.exe .text end overflow".to_string())?;

        let apply_rule_va = resolve_symbol(
            &view,
            &ResolutionStrategy::VerifiedHint {
                rva: APPLY_RULE_RVA,
                expected_prefix: &APPLY_RULE_PROLOGUE,
            },
        )
        .ok_or_else(|| "cEcoUnit::ApplyRule signature mismatch".to_string())?
        .va;
        let find_bin_va = resolve_symbol(
            &view,
            &ResolutionStrategy::VerifiedHint {
                rva: FIND_BIN_RVA,
                expected_prefix: &FIND_BIN_PROLOGUE,
            },
        )
        .ok_or_else(|| "cEcoResourceBins::FindBin signature mismatch".to_string())?
        .va;
        if apply_rule_va < text_start
            || apply_rule_va >= text_end
            || find_bin_va < text_start
            || find_bin_va >= text_end
        {
            return Err("verified ApplyRule/FindBin RVA lies outside SimCity.exe .text".into());
        }
        let mut apply_bytes = [0u8; 16];
        if !read_bytes_exact(apply_rule_va as usize, &mut apply_bytes)
            || apply_bytes != APPLY_RULE_PROLOGUE
        {
            return Err("cEcoUnit::ApplyRule prologue validation failed".into());
        }
        let mut find_bytes = [0u8; 16];
        if !read_bytes_exact(find_bin_va as usize, &mut find_bytes)
            || find_bytes != FIND_BIN_PROLOGUE
        {
            return Err("cEcoResourceBins::FindBin prologue validation failed".into());
        }
        FIND_BIN_ADDRESS.store(find_bin_va, Ordering::Release);
        let hook_va = detour_apply_rule as *const () as u32;
        let installed = crate::win32_detour_install::install_entry_detour_notifying(
            apply_rule_va,
            hook_va,
            &APPLY_RULE_PROLOGUE,
            5,
            |trampoline| {
                ORIGINAL_APPLY_RULE.store(trampoline, Ordering::Release);
            },
        )?;
        *INSTALLED_HOOK.lock() = Some(installed);
        INSTANCE_HOOK_INITIALIZED.store(true, Ordering::Release);
        Ok(())
    }

    /// x86 `thiscall` detour for `cEcoUnit::ApplyRule` (`ret 0xC`).
    // SAFETY: x86 `thiscall` vtable detour invoked by the engine with the verified `(this, rule_slot, param2, game)` layout and `ret 0xC`; `unit` is a live `cEcoUnit`.
    unsafe extern "thiscall" fn detour_apply_rule(
        unit: *mut c_void,
        rule_slot: i32,
        param2: i32,
        game: *mut c_void,
    ) {
        if !game.is_null() {
            super::LAST_APPLY_RULE_GAME_PTR.store(game as usize, Ordering::Relaxed);
        }
        let original = ORIGINAL_APPLY_RULE.load(Ordering::Acquire);
        if original == 0 {
            return;
        }
        let original_fn: unsafe extern "thiscall" fn(*mut c_void, i32, i32, *mut c_void) =
            // SAFETY: `original` is the trampoline address captured when the `cEcoUnit::ApplyRule` detour was installed, with the matching `thiscall` signature.
            unsafe { transmute(original as usize) };
        if unit.is_null() || super::ACTIVE_SCALE_COUNT.load(Ordering::Relaxed) == 0 {
            // SAFETY: `original_fn` is the verified original/trampoline entry; `unit` and `game` are the live receiver and context passed by the engine.
            unsafe { original_fn(unit, rule_slot, param2, game) };
            return;
        }
        let unit_addr = unit as usize;
        // SAFETY: `unit` is a live `cEcoUnit` (null-checked above) and `UNIT_UID_OFFSET` is a verified field offset for this build.
        let uid = unsafe { *(unit.cast::<u8>().add(UNIT_UID_OFFSET).cast::<u32>()) };
        // SAFETY: `unit` is a live `cEcoUnit` (null-checked above) and `UNIT_ID_OFFSET` is a verified field offset for this build.
        let unit_id = unsafe { *(unit.cast::<u8>().add(UNIT_ID_OFFSET).cast::<u32>()) };

        let mut matched: [Option<MatchedScale>; 8] = [None; 8];
        let mut matched_count = 0usize;
        if let Some(table) = ACTIVE_SCALES.try_lock() {
            for scale in table.iter() {
                if scale.uid != uid || scale.unit_id != unit_id {
                    continue;
                }
                if matched_count >= matched.len() {
                    break;
                }
                matched[matched_count] = Some(MatchedScale {
                    scale: *scale,
                    pre_amount: 0,
                    pre_valid: false,
                });
                matched_count += 1;
            }
        }
        if matched_count == 0 {
            // SAFETY: `original_fn` is the verified original/trampoline entry; `unit` and `game` are the live receiver and context passed by the engine.
            unsafe { original_fn(unit, rule_slot, param2, game) };
            return;
        }
        let find_bin = FIND_BIN_ADDRESS.load(Ordering::Acquire);
        if find_bin != 0 {
            for item in matched.iter_mut().take(matched_count).flatten() {
                if let Some(index) = find_bin_index(find_bin, unit_addr, item.scale.bin_id)
                    && let Some(bin) = read_bin(unit_addr, index)
                {
                    item.pre_amount = bin.amount;
                    item.pre_valid = true;
                }
            }
        }
        // SAFETY: `original_fn` is the verified original/trampoline entry; `unit` and `game` are the live receiver and context passed by the engine.
        unsafe { original_fn(unit, rule_slot, param2, game) };
        if find_bin == 0 {
            return;
        }
        for item in matched.iter().take(matched_count).flatten() {
            if !item.pre_valid {
                continue;
            }
            let Some(index) = find_bin_index(find_bin, unit_addr, item.scale.bin_id) else {
                continue;
            };
            let Some(bin) = read_bin(unit_addr, index) else {
                continue;
            };
            let Some(adjustment) = compute_bin_scale_delta(
                item.pre_amount,
                bin.amount,
                bin.capacity,
                item.scale.ratio,
            ) else {
                continue;
            };
            if write_bin_adjustment(unit_addr, index, bin.amount, adjustment) {
                super::record_instance_apply_observation(
                    item.scale.building_ref,
                    item.scale.property_id,
                );
            }
        }
    }

    /// Call verified `FindBin(unit + 0x210, bin_id)` (`thiscall`, `ret 4`), returning a non-negative index.
    fn find_bin_index(find_bin: u32, unit_addr: usize, bin_id: u32) -> Option<usize> {
        let bins_ptr = unit_addr
            .checked_add(UNIT_RESOURCE_BINS_OFFSET)
            .map(|addr| addr as *mut c_void)?;
        let find_fn: unsafe extern "thiscall" fn(*mut c_void, u32) -> i32 =
            // SAFETY: `find_bin` is the verified `cEcoResourceBin` lookup function address for this build and matches the `thiscall` signature below.
            unsafe { transmute(find_bin as usize) };
        // SAFETY: `find_fn` is the verified lookup entry and `bins_ptr` points to the live resource-bin container inside the unit.
        let index = unsafe { find_fn(bins_ptr, bin_id) };
        usize::try_from(index).ok()
    }

    /// Bounds-checked read of `mpBegin[index]` from `unit + 0x210`.
    fn read_bin(unit_addr: usize, index: usize) -> Option<EcoResourceBinRaw> {
        let bins_addr = unit_addr.checked_add(UNIT_RESOURCE_BINS_OFFSET)?;
        // SAFETY: `bins_addr` is `unit + UNIT_RESOURCE_BINS_OFFSET` for the live `cEcoUnit`; the header is copied as a plain `repr(C)` value.
        let header = unsafe { *(bins_addr as *const EcoResourceBinsHeader) };
        let begin = header.mp_begin as usize;
        let end = header.mp_end as usize;
        if begin == 0 || end < begin {
            return None;
        }
        let offset = index.checked_mul(std::mem::size_of::<EcoResourceBinRaw>())?;
        let bin_addr = begin.checked_add(offset)?;
        let bin_end = bin_addr.checked_add(std::mem::size_of::<EcoResourceBinRaw>())?;
        if bin_end > end {
            return None;
        }
        // SAFETY: `bin_addr` was bounds-checked against the live header's `[mp_begin, mp_end)` range and is a readable `EcoResourceBinRaw`.
        Some(unsafe { *(bin_addr as *const EcoResourceBinRaw) })
    }

    /// Bounds-checked in-place addition of `adjustment` to `mpBegin[index].mAmount`.
    fn write_bin_adjustment(
        unit_addr: usize,
        index: usize,
        expected_amount: i32,
        adjustment: i32,
    ) -> bool {
        let Some(bins_addr) = unit_addr.checked_add(UNIT_RESOURCE_BINS_OFFSET) else {
            return false;
        };
        // SAFETY: `bins_addr` is `unit + UNIT_RESOURCE_BINS_OFFSET` for the live `cEcoUnit`; the header is copied as a plain `repr(C)` value.
        let header = unsafe { *(bins_addr as *const EcoResourceBinsHeader) };
        let begin = header.mp_begin as usize;
        let end = header.mp_end as usize;
        if begin == 0 || end < begin {
            return false;
        }
        let Some(offset) = index.checked_mul(std::mem::size_of::<EcoResourceBinRaw>()) else {
            return false;
        };
        let Some(bin_addr) = begin.checked_add(offset) else {
            return false;
        };
        let Some(bin_end) = bin_addr.checked_add(std::mem::size_of::<EcoResourceBinRaw>()) else {
            return false;
        };
        if bin_end > end {
            return false;
        }
        let bin = bin_addr as *mut EcoResourceBinRaw;
        // SAFETY: `bin_addr` was bounds-checked against the live header range, so `bin` is a valid aligned `EcoResourceBinRaw` pointer.
        let current = unsafe { (*bin).amount };
        if current != expected_amount {
            return false;
        }
        let Some(new_amount) = current.checked_add(adjustment) else {
            return false;
        };
        // SAFETY: `bin_addr` was bounds-checked against the live header range and `bin` is a valid writable `EcoResourceBinRaw` pointer.
        unsafe { (*bin).amount = new_amount };
        true
    }
}

#[cfg(test)]
mod scale_table_tests {
    use super::{active_instance_scale_count, sync_active_instance_scales};
    use crate::prop_host::ActiveInstanceBinScale;
    use simoder_formats::BuildingRef;

    /// The hook table is dynamic: publishing more than the old 256-entry table size keeps every
    /// entry instead of silently truncating the override list.
    #[test]
    fn active_scale_table_publishes_more_than_256_entries() {
        let scales: Vec<ActiveInstanceBinScale> = (0..300u32)
            .map(|index| ActiveInstanceBinScale {
                uid: 10_000 + index,
                unit_id: 20_000 + index,
                slot: index,
                bin_id: 1,
                ratio: 1.5,
                property_id: 2,
                building_ref: BuildingRef::new(1, index, 1, 10_000 + index)
                    .expect("nonzero city generation"),
            })
            .collect();
        sync_active_instance_scales(&scales);
        assert_eq!(active_instance_scale_count(), 300);
        sync_active_instance_scales(&[]);
        assert_eq!(active_instance_scale_count(), 0);
    }
}
