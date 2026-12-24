//! Verified x86 PROP live-refresh dispatch through retail `OnDatabaseRecordChanged` (`0xF62ADF`).
//!
//! On verified `SimCity.exe 10.3.6.0`, readiness checks verify `GetResourceManager`
//! (`RVA 0x0005_BF0`), a non-null `IResourceManager`, its live vtable slot `+0x18` equal to
//! `image_base + 0x0051_79E0` (`Manager::ReloadResource`), the verified
//! `OnDatabaseRecordChanged` (`RVA 0x0005_E240`, `cdecl`) prologue
//! `57 E8 .. 8B F8 85 FF 0F 84`, and a non-null live mounted database pointer from
//! [`crate::resource_bridge::active_mounted_database_ptr`]. When every check passes it invokes
//! `OnDatabaseRecordChanged(db, &key, null)`, which builds the `0x40`-byte message object
//! (`vtable 0x00CF7FCC`, `messageId 0x00F62ADF`) and enqueues it on the message server.
//! Dispatch is asynchronous (`cAppSystem::HandleMessage` → `Manager::ReloadResource`), so this
//! module honestly reports [`PropApplyStatus::LivePending`] and increments a
//! `reload_dispatched` counter instead of claiming synchronous `LiveApplied`. Any failure fails
//! closed without calling and keeps the `resource_bridge` priority-1000 DBPF overlay path.

use simoder_core::Tgi;
use simoder_formats::PropApplyStatus;

/// 12-byte `EA::ResourceMan::Key` ABI payload: `mInstance +0`, `mType +4`, `mGroup +8`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeResourceKey {
    /// 32-bit DBPF resource instance.
    pub instance: u32,
    /// 32-bit DBPF resource type ID.
    pub type_id: u32,
    /// 32-bit DBPF resource group ID.
    pub group: u32,
}

const _: () = assert!(std::mem::size_of::<NativeResourceKey>() == 12);

/// Initialize the x86 PROP live-refresh dispatch.
///
/// Safe stub on x64/non-Windows/test builds: returns `Ok(())` without probing the x86 game
/// binary, so every refresh stays [`PropApplyStatus::LivePending`].
#[cfg(not(all(windows, target_pointer_width = "32", not(test))))]
pub fn initialize_prop_live_refresh(_verified_retail_file: bool) -> Result<(), String> {
    Ok(())
}

/// Readiness probe stub; always reports [`PropApplyStatus::LivePending`].
#[cfg(not(all(windows, target_pointer_width = "32", not(test))))]
pub(crate) fn try_reload_prop_resource_on_game_thread(_tgi: Tgi) -> PropApplyStatus {
    PropApplyStatus::LivePending
}

/// Count of accepted `OnDatabaseRecordChanged` (`0xF62ADF`) dispatches (stub on x64/tests).
#[cfg(not(all(windows, target_pointer_width = "32", not(test))))]
pub fn reload_dispatched_count() -> u64 {
    0
}

/// Initialize the x86 `GetResourceManager` / `ReloadResource` / `OnDatabaseRecordChanged` checks.
///
/// Fails closed unless the retail executable is verified, the `GetResourceManager` `A1 .. C3`
/// getter stub is readable, the verified `ReloadResource` and `OnDatabaseRecordChanged`
/// prologues match, and both RVAs lie inside the loaded `.text` section.
#[cfg(all(windows, target_pointer_width = "32", not(test)))]
pub fn initialize_prop_live_refresh(verified_retail_file: bool) -> Result<(), String> {
    native::initialize(verified_retail_file)
}

/// Probe readiness on the game thread and dispatch `OnDatabaseRecordChanged` when every check
/// passes, honestly returning [`PropApplyStatus::LivePending`] because `0xF62ADF` dispatch is
/// queued asynchronously.
#[cfg(all(windows, target_pointer_width = "32", not(test)))]
pub(crate) fn try_reload_prop_resource_on_game_thread(tgi: Tgi) -> PropApplyStatus {
    native::dispatch_reload(tgi)
}

/// Count of accepted `OnDatabaseRecordChanged` (`0xF62ADF`) dispatches on x86.
#[cfg(all(windows, target_pointer_width = "32", not(test)))]
pub fn reload_dispatched_count() -> u64 {
    native::dispatched_count()
}

#[cfg(all(windows, target_pointer_width = "32", not(test)))]
#[allow(unsafe_code)]
mod native {
    use std::ffi::c_void;
    use std::mem::transmute;
    use std::ptr::null_mut;
    use std::sync::atomic::{AtomicU64, Ordering};

    use parking_lot::Mutex;
    use simoder_core::ResolutionStrategy;
    use simoder_core::Tgi;
    use simoder_core::binary_resolver::resolve_symbol;
    use simoder_formats::PropApplyStatus;

    use crate::win32_hook_util::{read_bytes_exact, read_struct, snapshot_loaded_module};

    /// Retail `SP::ResourceManager` getter RVA (`A1 <slot> C3`).
    const GET_RESOURCE_MANAGER_RVA: u32 = 0x0000_5BF0;
    /// Retail `Manager::ReloadResource` RVA (`IResourceManager` vtable slot `+0x18`).
    const RELOAD_RESOURCE_RVA: u32 = 0x0051_79E0;
    /// Verified 16-byte `Manager::ReloadResource` prologue.
    const RELOAD_RESOURCE_PROLOGUE: [u8; 16] = [
        0x83, 0xEC, 0x14, 0x83, 0x7C, 0x24, 0x24, 0x00, 0x53, 0x8B, 0x5C, 0x24, 0x1C, 0x56, 0x8B,
        0xF1,
    ];
    /// `IResourceManager` vtable slot offset for `ReloadResource`.
    const RELOAD_RESOURCE_VTABLE_SLOT: usize = 0x18;
    /// Retail `OnDatabaseRecordChanged` RVA (`cdecl`, builds/enqueues `0xF62ADF`).
    const ON_DATABASE_RECORD_CHANGED_RVA: u32 = 0x0005_E240;
    /// Verified `OnDatabaseRecordChanged` prologue prefix (`57 E8 <rel32> 8B F8 85 FF 0F 84`).
    const ON_DATABASE_RECORD_CHANGED_PREFIX: [u8; 12] = [
        0x57, 0xE8, 0x00, 0x00, 0x00, 0x00, 0x8B, 0xF8, 0x85, 0xFF, 0x0F, 0x84,
    ];
    /// Mask marking wildcard rel32 bytes `2..6` in the prologue prefix.
    const ON_DATABASE_RECORD_CHANGED_MASK: [u8; 12] = [
        0xFF, 0xFF, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
    ];

    static DISPATCHED: AtomicU64 = AtomicU64::new(0);

    #[derive(Clone, Copy)]
    struct ResolvedPropRefresh {
        resource_manager_global: usize,
        reload_resource: usize,
        on_database_record_changed: usize,
    }

    static RESOLVED_REFRESH: Mutex<Option<ResolvedPropRefresh>> = Mutex::new(None);

    /// Resolve and verify the getter stub, prologues, `.text` membership, and function addresses.
    pub(super) fn initialize(verified_retail_file: bool) -> Result<(), String> {
        *RESOLVED_REFRESH.lock() = None;
        if !verified_retail_file {
            return Err("PROP live refresh requires verified SimCity.exe 10.3.6.0 SHA-256".into());
        }
        if !simoder_scripting::RETAIL_SIMCITY_EXE_SHA256
            .eq_ignore_ascii_case(crate::config::SUPPORTED_GAME_FILE_SHA256)
        {
            return Err("retail SimCity.exe SHA-256 pin mismatch".into());
        }
        let snap = snapshot_loaded_module(None)?;
        let view = snap.as_view();

        let get_rm = resolve_symbol(
            &view,
            &ResolutionStrategy::VerifiedHint {
                rva: GET_RESOURCE_MANAGER_RVA,
                expected_prefix: &[0xA1],
            },
        )
        .ok_or_else(|| "GetResourceManager signature mismatch".to_string())?;
        let mut get_rm_stub = [0u8; 6];
        if !read_bytes_exact(get_rm.va as usize, &mut get_rm_stub) || get_rm_stub[5] != 0xC3 {
            return Err("GetResourceManager stub validation failed".into());
        }
        let resource_manager_global = u32::from_le_bytes([
            get_rm_stub[1],
            get_rm_stub[2],
            get_rm_stub[3],
            get_rm_stub[4],
        ]) as usize;

        let text_start = view
            .image_base
            .checked_add(view.text_rva)
            .ok_or_else(|| "SimCity.exe .text start overflow".to_string())?;
        let text_end = text_start
            .checked_add(u32::try_from(view.text.len()).map_err(|_| "text length".to_string())?)
            .ok_or_else(|| "SimCity.exe .text end overflow".to_string())?;

        let reload_offset = usize::try_from(RELOAD_RESOURCE_RVA - view.text_rva)
            .map_err(|_| "ReloadResource RVA precedes .text".to_string())?;
        if view.text.get(reload_offset).is_none() {
            return Err("ReloadResource RVA outside loaded .text".into());
        }
        let reload_resource = view
            .image_base
            .checked_add(RELOAD_RESOURCE_RVA)
            .ok_or_else(|| "ReloadResource address overflow".to_string())?;
        let mut reload_bytes = [0u8; 16];
        if !read_bytes_exact(reload_resource as usize, &mut reload_bytes)
            || reload_bytes != RELOAD_RESOURCE_PROLOGUE
        {
            return Err("ReloadResource prologue validation failed".into());
        }

        let record_offset = usize::try_from(ON_DATABASE_RECORD_CHANGED_RVA - view.text_rva)
            .map_err(|_| "OnDatabaseRecordChanged RVA precedes .text".to_string())?;
        if view.text.get(record_offset).is_none() {
            return Err("OnDatabaseRecordChanged RVA outside loaded .text".into());
        }
        let on_database_record_changed = view
            .image_base
            .checked_add(ON_DATABASE_RECORD_CHANGED_RVA)
            .ok_or_else(|| "OnDatabaseRecordChanged address overflow".to_string())?;
        if on_database_record_changed < text_start || on_database_record_changed >= text_end {
            return Err("OnDatabaseRecordChanged address outside SimCity.exe .text".into());
        }
        let mut record_bytes = [0u8; 12];
        if !read_bytes_exact(on_database_record_changed as usize, &mut record_bytes)
            || !prologue_matches(&record_bytes)
        {
            return Err("OnDatabaseRecordChanged prologue validation failed".into());
        }

        *RESOLVED_REFRESH.lock() = Some(ResolvedPropRefresh {
            resource_manager_global,
            reload_resource: reload_resource as usize,
            on_database_record_changed: on_database_record_changed as usize,
        });
        Ok(())
    }

    /// Verify the wildcard `OnDatabaseRecordChanged` prefix (`57 E8 <rel32> 8B F8 85 FF 0F 84`).
    fn prologue_matches(bytes: &[u8; 12]) -> bool {
        bytes
            .iter()
            .zip(ON_DATABASE_RECORD_CHANGED_PREFIX.iter())
            .zip(ON_DATABASE_RECORD_CHANGED_MASK.iter())
            .all(|((actual, expected), mask)| (*actual & *mask) == (*expected & *mask))
    }

    /// Count of accepted `OnDatabaseRecordChanged` dispatches.
    pub(super) fn dispatched_count() -> u64 {
        DISPATCHED.load(Ordering::Relaxed)
    }

    /// Verify live readiness, then invoke `OnDatabaseRecordChanged(db_ptr, &key, null)`.
    ///
    /// Always returns [`PropApplyStatus::LivePending`]; `0xF62ADF` is queued asynchronously on the
    /// retail message bus and requires a later readback before `LiveApplied` can be claimed.
    pub(super) fn dispatch_reload(tgi: Tgi) -> PropApplyStatus {
        let Some(bridge) = *RESOLVED_REFRESH.lock() else {
            return PropApplyStatus::LivePending;
        };
        let Some(manager) = read_struct::<usize>(bridge.resource_manager_global) else {
            return PropApplyStatus::LivePending;
        };
        if manager == 0 {
            return PropApplyStatus::LivePending;
        }
        let Some(vtable) = read_struct::<usize>(manager) else {
            return PropApplyStatus::LivePending;
        };
        let Some(slot_address) = vtable.checked_add(RELOAD_RESOURCE_VTABLE_SLOT) else {
            return PropApplyStatus::LivePending;
        };
        let Some(slot_pointer) = read_struct::<usize>(slot_address) else {
            return PropApplyStatus::LivePending;
        };
        if slot_pointer == 0 || slot_pointer != bridge.reload_resource {
            return PropApplyStatus::LivePending;
        }
        if bridge.on_database_record_changed == 0 {
            return PropApplyStatus::LivePending;
        }
        let db_ptr = crate::resource_bridge::active_mounted_database_ptr();
        if db_ptr == 0 {
            return PropApplyStatus::LivePending;
        }
        let key = super::NativeResourceKey {
            instance: tgi.instance,
            type_id: tgi.type_id,
            group: tgi.group,
        };
        // SAFETY: `on_database_record_changed` was verified at initialize time against the exact
        // retail prologue and `.text` bounds; the call is `cdecl(pDatabase, &key, null)` executed
        // on the game thread with a live mounted `DatabasePackedFile*`.
        let on_changed: unsafe extern "C" fn(
            *mut c_void,
            *const super::NativeResourceKey,
            *mut c_void,
            // SAFETY: `bridge.on_database_record_changed` was verified at initialize time against the exact retail prologue and `.text` bounds, so it matches the `cdecl(pDatabase, &key, null)` signature below.
        ) = unsafe { transmute(bridge.on_database_record_changed) };
        // SAFETY: `on_changed` is the verified bridge callback; `db_ptr` and `&key` are live for the call and the null third argument matches the callback contract.
        unsafe {
            on_changed(db_ptr as *mut c_void, &key, null_mut());
        }
        DISPATCHED.fetch_add(1, Ordering::Relaxed);
        PropApplyStatus::LivePending
    }
}
