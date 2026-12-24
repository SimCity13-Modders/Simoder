#![allow(unsafe_code)]

//! Verified retail x86 (`SimCity.exe 10.3.6.0`) read-only building feed collector.
//!
//! Reads `SC::RegionGame` (`RVA 0x0023_82A0`, `A1 F0 13 FE 00 C3`) → `sRegionGame` global
//! `0x00FE13F0` to detect an active city and obtain the region-level `cEcoGame*` fallback. The
//! active city `cEcoGame*` captured by the verified `cEcoUnit::ApplyRule` detour is preferred when
//! it yields units. Each candidate game enumerates `mUnits` (`+0x554/+0x558`, stride `0x380`),
//! `mUnitStamps` (`+0x584/+0x588`), and resolves each alive unit's `cEcoUnitEntry` through
//! `mScripts->vtable[+0x74](mEntryIndex)` → `mProps +0x00` → `mKey +0x08`. Per-slot resolution
//! failures skip that slot instead of aborting the whole city scan. Runs only on the game thread
//! after [`initialize`] verifies the retail build pin; every intermediate pointer/range is
//! bounds-checked and structural failures return `Err` fail-closed. Uninitialized hosts return an
//! inactive observation without reading game memory.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};

use parking_lot::Mutex;
use simoder_core::{ResolutionStrategy, Tgi, resolve_symbol};

use crate::prop_host::building_feed::{
    LiveBuildingObservation, MAX_BUILDING_INSTANCES, RawBuildingInstance,
};
use crate::prop_instance_hook::{clear_last_apply_rule_game_ptr, last_apply_rule_game_ptr};
use crate::prop_native_refresh::NativeResourceKey;
use crate::win32_hook_util::{read_bytes_exact, read_struct, snapshot_loaded_module};

const _: () = assert!(std::mem::size_of::<NativeResourceKey>() == 12);

/// Retail `SC::RegionGame()` getter RVA (`mov eax, [sRegionGame]; ret`).
const REGION_GAME_GETTER_RVA: u32 = 0x0023_82A0;
/// Verified 6-byte prologue of `SC::RegionGame()`.
const REGION_GAME_GETTER_PREFIX: [u8; 6] = [0xA1, 0xF0, 0x13, 0xFE, 0x00, 0xC3];
/// `0x00B1B104` PROP resource type ID expected on `cEcoUnitEntry.mProps.mKey`.
const PROP_RESOURCE_TYPE_ID: u32 = 0x00B1_B104;
/// `cEcoUnit` struct size / `mUnits` stride (896 bytes).
const UNIT_STRIDE: usize = 0x380;
/// `cEcoGame` offsets verified against retail bytes.
const GAME_SCRIPTS_OFFSET: usize = 0x10;
const GAME_UNITS_BEGIN_OFFSET: usize = 0x554;
const GAME_UNITS_END_OFFSET: usize = 0x558;
const GAME_STAMPS_BEGIN_OFFSET: usize = 0x584;
const GAME_STAMPS_END_OFFSET: usize = 0x588;
/// `cEcoUnit` offsets verified against retail bytes.
const UNIT_ENTRY_INDEX_OFFSET: usize = 0x00;
const UNIT_ID_OFFSET: usize = 0x0C;
const UNIT_UID_OFFSET: usize = 0x10;
const UNIT_MAP_U_OFFSET: usize = 0x1C;
const UNIT_MAP_V_OFFSET: usize = 0x20;
const UNIT_WORLD_X_OFFSET: usize = 0x28;
const UNIT_WORLD_Y_OFFSET: usize = 0x2C;
const UNIT_WORLD_Z_OFFSET: usize = 0x30;
const UNIT_DESTRUCTING_OFFSET: usize = 0x65;
/// `cEcoUnitEntry.mProps` offset and `cPropertyList.mKey` offset.
const ENTRY_PROPS_OFFSET: usize = 0x00;
const PROP_LIST_KEY_OFFSET: usize = 0x08;
/// `cEcoGameScripts` vtable slot returning `cEcoUnitEntry*` for an entry index.
const SCRIPTS_VTABLE_ENTRY_GETTER_SLOT: usize = 0x74;

/// Resolved addresses and loaded `.text` range for the retail feed collector.
#[derive(Debug, Clone, Copy)]
struct ResolvedFeedAbi {
    region_game_global: usize,
    text_start: usize,
    text_end: usize,
}

static RESOLVED_FEED_ABI: Mutex<Option<ResolvedFeedAbi>> = Mutex::new(None);
static FEED_INITIALIZED: AtomicBool = AtomicBool::new(false);

/// Verify the retail build pin and resolve the `SC::RegionGame` getter once.
///
/// Fails closed unless `verified_retail_file` is `true` and the compile-time retail executable
/// SHA-256 pin matches [`crate::config::SUPPORTED_GAME_FILE_SHA256`]. A successful call caches
/// the verified getter address/global so [`collect_live_building_observation`] may read memory.
pub(crate) fn initialize(verified_retail_file: bool) -> Result<(), String> {
    if !verified_retail_file {
        return Err("retail building feed requires verified SimCity.exe 10.3.6.0 SHA-256".into());
    }
    if !simoder_scripting::RETAIL_SIMCITY_EXE_SHA256
        .eq_ignore_ascii_case(crate::config::SUPPORTED_GAME_FILE_SHA256)
    {
        return Err("retail SimCity.exe SHA-256 pin mismatch".into());
    }
    resolve_feed_abi()?;
    FEED_INITIALIZED.store(true, Ordering::Release);
    Ok(())
}

/// Resolve and verify the `SC::RegionGame` getter once, caching the global and `.text` range.
fn resolve_feed_abi() -> Result<ResolvedFeedAbi, String> {
    if let Some(abi) = *RESOLVED_FEED_ABI.lock() {
        return Ok(abi);
    }
    let snapshot = snapshot_loaded_module(None)?;
    let view = snapshot.as_view();
    let getter = resolve_symbol(
        &view,
        &ResolutionStrategy::VerifiedHint {
            rva: REGION_GAME_GETTER_RVA,
            expected_prefix: &REGION_GAME_GETTER_PREFIX,
        },
    )
    .ok_or_else(|| "SC::RegionGame signature mismatch".to_string())?;
    let mut stub = [0u8; 6];
    if !read_bytes_exact(getter.va as usize, &mut stub) || stub != REGION_GAME_GETTER_PREFIX {
        return Err("SC::RegionGame prologue validation failed".into());
    }
    let region_game_global = u32::from_le_bytes([stub[1], stub[2], stub[3], stub[4]]) as usize;
    let text_start = usize::try_from(view.image_base)
        .ok()
        .and_then(|base| base.checked_add(view.text_rva as usize))
        .ok_or_else(|| "SimCity.exe .text address overflow".to_string())?;
    let text_end = text_start
        .checked_add(view.text.len())
        .ok_or_else(|| "SimCity.exe .text end overflow".to_string())?;
    let abi = ResolvedFeedAbi {
        region_game_global,
        text_start,
        text_end,
    };
    *RESOLVED_FEED_ABI.lock() = Some(abi);
    Ok(abi)
}

/// Read `SC::RegionGame()` global and collect alive placed building snapshots.
pub(crate) fn collect_live_building_observation() -> Result<LiveBuildingObservation, String> {
    if !FEED_INITIALIZED.load(Ordering::Acquire) {
        return Ok(LiveBuildingObservation::inactive());
    }
    let abi = resolve_feed_abi()?;
    let region_game = read_struct::<u32>(abi.region_game_global)
        .ok_or_else(|| "cannot read SC::sRegionGame".to_string())? as usize;
    if region_game == 0 {
        clear_last_apply_rule_game_ptr();
        return Ok(LiveBuildingObservation::inactive());
    }
    let apply_rule_game = last_apply_rule_game_ptr();
    let mut primary_observation = None;
    if apply_rule_game != 0 {
        match collect_game_units(apply_rule_game, &abi) {
            Ok(observation) if !observation.instances.is_empty() => return Ok(observation),
            Ok(observation) => primary_observation = Some(observation),
            Err(_) => {}
        }
    }
    match collect_game_units(region_game, &abi) {
        Ok(observation) => Ok(observation),
        Err(error) => primary_observation.ok_or(error),
    }
}

/// Collect alive placed building snapshots from one `cEcoGame*` instance.
fn collect_game_units(
    game: usize,
    abi: &ResolvedFeedAbi,
) -> Result<LiveBuildingObservation, String> {
    let scripts = read_struct::<u32>(
        game.checked_add(GAME_SCRIPTS_OFFSET)
            .ok_or("game offset overflow")?,
    )
    .ok_or_else(|| "cannot read cEcoGame::mScripts".to_string())? as usize;
    let units_begin = read_struct::<u32>(
        game.checked_add(GAME_UNITS_BEGIN_OFFSET)
            .ok_or("game offset overflow")?,
    )
    .ok_or_else(|| "cannot read cEcoGame::mUnits begin".to_string())?
        as usize;
    let units_end = read_struct::<u32>(
        game.checked_add(GAME_UNITS_END_OFFSET)
            .ok_or("game offset overflow")?,
    )
    .ok_or_else(|| "cannot read cEcoGame::mUnits end".to_string())? as usize;
    if units_begin == 0 {
        if units_end == 0 {
            return Ok(LiveBuildingObservation {
                game_ptr: game,
                instances: Vec::new(),
            });
        }
        return Err("cEcoGame::mUnits has a null begin with non-null end".into());
    }
    if units_end < units_begin {
        return Err("cEcoGame::mUnits end precedes begin".into());
    }
    let unit_bytes = units_end - units_begin;
    if !unit_bytes.is_multiple_of(UNIT_STRIDE) {
        return Err("cEcoGame::mUnits byte span is not a multiple of 0x380".into());
    }
    let count = unit_bytes / UNIT_STRIDE;
    if count > MAX_BUILDING_INSTANCES {
        return Err(format!(
            "cEcoGame::mUnits count {count} exceeds {MAX_BUILDING_INSTANCES}"
        ));
    }
    if count > 0 && scripts == 0 {
        return Err("cEcoGame::mScripts is null with live units".into());
    }
    let stamps_begin = read_struct::<u32>(
        game.checked_add(GAME_STAMPS_BEGIN_OFFSET)
            .ok_or("game offset overflow")?,
    )
    .ok_or_else(|| "cannot read cEcoGame::mUnitStamps begin".to_string())?
        as usize;
    let stamps_end = read_struct::<u32>(
        game.checked_add(GAME_STAMPS_END_OFFSET)
            .ok_or("game offset overflow")?,
    )
    .ok_or_else(|| "cannot read cEcoGame::mUnitStamps end".to_string())?
        as usize;
    let stamp_bytes = count
        .checked_mul(4)
        .ok_or_else(|| "mUnitStamps byte span overflow".to_string())?;
    if stamps_begin == 0 || stamps_end < stamps_begin || stamps_end - stamps_begin < stamp_bytes {
        return Err("cEcoGame::mUnitStamps vector does not cover mUnits slots".into());
    }

    let mut instances = Vec::with_capacity(count);
    for slot in 0..count {
        let unit = units_begin
            .checked_add(slot * UNIT_STRIDE)
            .ok_or_else(|| "cEcoUnit address overflow".to_string())?;
        let unit_id = read_struct::<u32>(unit + UNIT_ID_OFFSET)
            .ok_or_else(|| "cannot read cEcoUnit::mID".to_string())?;
        if unit_id == 0 {
            continue;
        }
        let destructing = read_struct::<u8>(unit + UNIT_DESTRUCTING_OFFSET)
            .ok_or_else(|| "cannot read cEcoUnit::mIsDestructing".to_string())?;
        if destructing != 0 {
            continue;
        }
        let uid = read_struct::<u32>(unit + UNIT_UID_OFFSET)
            .ok_or_else(|| "cannot read cEcoUnit::mUID".to_string())?;
        let entry_index = read_struct::<u32>(unit + UNIT_ENTRY_INDEX_OFFSET)
            .ok_or_else(|| "cannot read cEcoUnit::mEntryIndex".to_string())?;
        let stamp = read_struct::<u32>(stamps_begin + slot * 4)
            .ok_or_else(|| "cannot read mUnitStamps slot".to_string())?;
        let map_u = read_struct::<f32>(unit + UNIT_MAP_U_OFFSET)
            .ok_or_else(|| "cannot read cEcoUnit::mMapLocation.x".to_string())?;
        let map_v = read_struct::<f32>(unit + UNIT_MAP_V_OFFSET)
            .ok_or_else(|| "cannot read cEcoUnit::mMapLocation.y".to_string())?;
        let world_x = read_struct::<f32>(unit + UNIT_WORLD_X_OFFSET)
            .ok_or_else(|| "cannot read cEcoUnit world x".to_string())?;
        let world_y = read_struct::<f32>(unit + UNIT_WORLD_Y_OFFSET)
            .ok_or_else(|| "cannot read cEcoUnit world y".to_string())?;
        let world_z = read_struct::<f32>(unit + UNIT_WORLD_Z_OFFSET)
            .ok_or_else(|| "cannot read cEcoUnit world z".to_string())?;

        let Ok(entry) = resolve_unit_entry(scripts, entry_index, abi) else {
            continue;
        };
        let Some(prop_list_address) = entry.checked_add(ENTRY_PROPS_OFFSET) else {
            continue;
        };
        let Some(prop_list) = read_struct::<u32>(prop_list_address) else {
            continue;
        };
        let prop_list = prop_list as usize;
        if prop_list == 0 {
            continue;
        }
        let Some(key_address) = prop_list.checked_add(PROP_LIST_KEY_OFFSET) else {
            continue;
        };
        let Some(key) = read_struct::<NativeResourceKey>(key_address) else {
            continue;
        };
        if key.type_id != PROP_RESOURCE_TYPE_ID {
            continue;
        }
        instances.push(RawBuildingInstance {
            slot: u32::try_from(slot).map_err(|_| "unit slot exceeds u32".to_string())?,
            stamp,
            uid,
            unit_id,
            entry_index,
            target: Tgi {
                type_id: key.type_id,
                group: key.group,
                instance: key.instance,
            },
            position: [world_x, world_y, world_z],
            map_uv: [map_u, map_v],
        });
    }
    Ok(LiveBuildingObservation {
        game_ptr: game,
        instances,
    })
}

/// Call the verified `cEcoGameScripts` vtable entry getter (`+0x74`, `thiscall`, `ret 4`).
fn resolve_unit_entry(
    scripts: usize,
    entry_index: u32,
    abi: &ResolvedFeedAbi,
) -> Result<usize, String> {
    let vtable = read_struct::<u32>(scripts)
        .ok_or_else(|| "cannot read cEcoGameScripts vtable".to_string())? as usize;
    let getter = read_struct::<u32>(
        vtable
            .checked_add(SCRIPTS_VTABLE_ENTRY_GETTER_SLOT)
            .ok_or("vtable slot overflow")?,
    )
    .ok_or_else(|| "cannot read cEcoGameScripts vtable slot +0x74".to_string())?
        as usize;
    if getter == 0 || getter < abi.text_start || getter >= abi.text_end {
        return Err("cEcoGameScripts entry getter lies outside SimCity.exe .text".into());
    }
    // SAFETY: `getter` was bounds-checked to retail `.text`; the call is a read-only virtual
    // `thiscall` (`ECX = cEcoGameScripts*`, one `u32` stack arg, `ret 4`) executed on the game
    // thread, returning the `cEcoUnitEntry*` for `entry_index`.
    let entry = unsafe {
        let get: unsafe extern "thiscall" fn(*mut c_void, u32) -> *mut c_void =
            std::mem::transmute(getter);
        get(scripts as *mut c_void, entry_index)
    } as usize;
    if entry == 0 {
        return Err("cEcoGameScripts entry getter returned null".into());
    }
    Ok(entry)
}
