#![allow(unsafe_code)]

//! In-memory `EA::IO::IStream` + `DatabasePackedFile` registration into `IResourceManager`
//! (`SimCity.exe 10.3.6.0`, `i686-pc-windows-msvc`).
//!
//! Serves validated Schema 3 `simoder.raw-resources` entries directly from RAM with zero `.package`
//! files written to disk. Payload assembly (including the custom-dimension transforms) lives in
//! the crate-private `assembly` module; the compiled `0x0469A3F7` surface lane is
//! [`surface_targets`].

mod assembly;
pub mod region_bootstrap;
pub mod retirement;
pub mod surface_observation;
mod surface_shader_cache;
pub mod surface_targets;
mod surface_terrain_lod;
pub mod swarm_wind;

pub use {
    assembly::{
        build_in_memory_dbpf_bytes, build_in_memory_dbpf_bytes_for_profile,
        build_in_memory_dbpf_bytes_for_profile_with_report,
        build_in_memory_dbpf_bytes_for_profile_with_session_side,
    },
    surface_shader_cache::{
        RETAIL_COPY_CONTROL_INSTRUCTIONS, patch_surface_shader_library,
        patch_surface_shader_library_with_control_side,
    },
    surface_targets::{
        AUTHORED_RENDERSCRIPT_GROUP_ID, RUNTIME_RENDERSCRIPT_GROUP_ID, SHADER_LIBRARY_GROUP_ID,
        SURFACE_QUALITY_INSTANCES, SURFACE_RENDERSCRIPT_TYPE_ID, SURFACE_RESOURCE_ENTRIES,
        SurfaceLaneDecision, SurfaceLaneOutcome, SurfaceLaneReport, SurfaceResourceEntry,
        SurfaceResourceKind, patch_surface_renderscript, substitute_surface_resource,
        substitute_surface_resource_with_control_side, surface_resource_entry,
        validate_render_target_strides, verify_surface_source_digest,
    },
    surface_terrain_lod::{
        CONTOUR_PROGRAMS_PER_QUALITY, ContourUvMode, R7_CONTOUR_CLIP, R7_CONTOUR_DEF,
        R7_CONTOUR_UV, R7_STAMP_BODY, R7_STAMP_FNV1A64, RETAIL_CONTOUR_FNV1A64, RETAIL_CONTOUR_UV,
        RETAIL_STAMP_FNV1A64, TerrainLodProgramRevision, fnv1a64, patch_terrain_lod_programs,
        patch_terrain_lod_programs_for_f0, patch_terrain_lod_programs_for_f0_with_contour_mode,
        terrain_lod_program_revision,
    },
    swarm_wind::{build_swarm_wind_raw_resources, expand_swarm_wind_bounds},
};

#[cfg(any(test, all(windows, target_pointer_width = "32")))]
enum MountedDbState {
    Active {
        db_ptr: usize,
        fingerprint: [u8; 32],
    },
    Uncertain {
        db_ptr: usize,
    },
}

/// Retire a mount once; preserve its ownership when removal is ambiguous.
#[cfg(any(test, all(windows, target_pointer_width = "32")))]
fn retire_mount(
    state: &mut Option<MountedDbState>,
    unregister: impl FnOnce(usize) -> Result<(), String>,
) -> Result<(), String> {
    match state.take() {
        None | Some(MountedDbState::Active { db_ptr: 0, .. }) => Ok(()),
        Some(MountedDbState::Uncertain { db_ptr }) => {
            *state = Some(MountedDbState::Uncertain { db_ptr });
            Err("Previous resource database removal is indeterminate; restart required".into())
        }
        Some(MountedDbState::Active { db_ptr, .. }) => match unregister(db_ptr) {
            Ok(()) => Ok(()),
            Err(err) => {
                *state = Some(MountedDbState::Uncertain { db_ptr });
                Err(format!(
                    "Resource database removal is indeterminate; restart required: {err}"
                ))
            }
        },
    }
}

#[cfg(test)]
mod mount_state_tests {
    use super::{MountedDbState, retire_mount};

    /// Failure keeps ownership and blocks subsequent attempts, including cleanup.
    #[test]
    fn indeterminate_retirement_keeps_owned_database_and_never_retries() {
        let mut state = Some(MountedDbState::Active {
            db_ptr: 123,
            fingerprint: [1; 32],
        });
        assert!(
            matches!(state.as_ref(), Some(MountedDbState::Active { fingerprint, .. }) if *fingerprint == [1; 32])
        );
        assert!(retire_mount(&mut state, |_| Err("unregister returned zero".into())).is_err());
        assert!(matches!(
            state,
            Some(MountedDbState::Uncertain { db_ptr: 123 })
        ));
        assert!(
            retire_mount(&mut state, |_| panic!(
                "must not retry an indeterminate removal"
            ))
            .is_err()
        );
        assert!(matches!(
            state,
            Some(MountedDbState::Uncertain { db_ptr: 123 })
        ));
    }

    /// Successful retirement clears the old mount and empty states need no native call.
    #[test]
    fn retirement_clears_only_confirmed_or_empty_mounts() {
        let mut state = Some(MountedDbState::Active {
            db_ptr: 123,
            fingerprint: [1; 32],
        });
        assert!(
            retire_mount(&mut state, |ptr| {
                assert_eq!(ptr, 123);
                Ok(())
            })
            .is_ok()
        );
        assert!(state.is_none());
        state = Some(MountedDbState::Active {
            db_ptr: 0,
            fingerprint: [0; 32],
        });
        assert!(retire_mount(&mut state, |_| panic!("empty mount has no database")).is_ok());
        assert!(state.is_none());
    }
}

#[cfg(all(windows, target_pointer_width = "32", not(test)))]
mod istream;

/// Return the live mounted `DatabasePackedFile` pointer when `MOUNTED_STATE` is
/// `Some(MountedDbState::Active { db_ptr, .. })`, otherwise `0`.
#[cfg(all(windows, target_pointer_width = "32", not(test)))]
pub(crate) fn active_mounted_database_ptr() -> usize {
    native::active_mounted_database_ptr()
}

/// Non-x86/test stub: no live retail database pointer is mounted.
#[cfg(not(all(windows, target_pointer_width = "32", not(test))))]
#[allow(dead_code)]
pub(crate) fn active_mounted_database_ptr() -> usize {
    0
}

#[cfg(all(windows, target_pointer_width = "32", not(test)))]
mod native {
    use std::ffi::c_void;
    use std::mem::{size_of, transmute, zeroed};
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    use parking_lot::Mutex;
    use simoder_core::{ResolutionStrategy, resolve_symbol};
    use simoder_mods::ActiveRawResource;
    use windows_sys::Win32::System::Memory::{MEMORY_BASIC_INFORMATION, VirtualQuery};

    use super::assembly::{
        build_in_memory_dbpf_bytes_for_profile_with_session_side,
        compute_resources_fingerprint_for_session_side,
    };

    use super::istream::{InMemoryIStream, istream_release};
    use super::retirement::DeferredDatabaseQuarantine;
    use super::{MountedDbState, retire_mount};
    use crate::win32_hook_util::{read_bytes_exact, snapshot_loaded_module};

    const DBPF_OBJECT_SIZE: u32 = 0x378;
    const SIMODER_DATABASE_PRIORITY: i32 = 1000;
    const REGION_PACKAGE_PRIORITY: i32 = 900;
    /// Above the declared package so the profile-side region state wins the resource lookup,
    /// below [`SIMODER_DATABASE_PRIORITY`] so a mod's explicit raw-resource override still has the
    /// final say.
    const REGION_BOOTSTRAP_PRIORITY: i32 = 950;
    /// Host-owned region-map icon overlay (`map_icon_art`): below the declared region package so
    /// a package's same-TGI override still wins; unique icon TGIs resolve wherever custom region
    /// packages are mounted. Any mount failure is non-fatal (retail marker-art fallback via
    /// `host_icon_overlay_available()`): pre-registration failures release cleanly, while a false
    /// `RegisterDatabase` parks that optional DB pointer as indeterminate (never released or
    /// retired) so the mounted region packages are never disturbed.
    const REGION_ICON_PRIORITY: i32 = 875;

    const MEM_COMMIT: u32 = 0x1000;
    const PAGE_NOACCESS: u32 = 0x01;
    const PAGE_GUARD: u32 = 0x100;

    #[derive(Clone, Copy)]
    struct ResolvedResourceBridge {
        resource_manager_global: usize,
        register_database: usize,
        game_alloc: usize,
        dbpf_ctor: usize,
        dbpf_open: usize,
        dbpf_set_stream: usize,
    }

    struct MountedRegionPackages {
        fingerprint: [u8; 32],
        mounts: Vec<Option<MountedDbState>>,
    }

    static RESOLVED_BRIDGE: Mutex<Option<ResolvedResourceBridge>> = Mutex::new(None);
    static MOUNTED_STATE: Mutex<Option<MountedDbState>> = Mutex::new(None);
    static MOUNTED_REGION_PACKAGES: Mutex<Option<MountedRegionPackages>> = Mutex::new(None);
    static RETIRED_DATABASES: Mutex<DeferredDatabaseQuarantine> =
        Mutex::new(DeferredDatabaseQuarantine::new());
    static QUARANTINE_TICK: AtomicU64 = AtomicU64::new(0);

    /// Whether the host map-icon overlay is mounted in the current region-package set.
    static HOST_ICON_OVERLAY_AVAILABLE: AtomicBool = AtomicBool::new(false);
    /// Indeterminate DB pointer from an optional icon-overlay `RegisterDatabase` false;
    /// intentionally never released or unregistered (the manager may retain it).
    static OPTIONAL_ICON_UNCERTAIN_DB: Mutex<Option<usize>> = Mutex::new(None);

    /// Return the active mounted database pointer, or `0` when no confirmed active mount exists.
    pub(super) fn active_mounted_database_ptr() -> usize {
        match MOUNTED_STATE.lock().as_ref() {
            Some(MountedDbState::Active { db_ptr, .. }) => *db_ptr,
            None | Some(MountedDbState::Uncertain { .. }) => 0,
        }
    }

    // The binding family's `MEMORY_BASIC_INFORMATION` is the single layout source; the assert
    // pins the x86 28-byte ABI this module hands to `VirtualQuery`.
    const _: () = assert!(size_of::<MEMORY_BASIC_INFORMATION>() == 28);

    fn is_readable(addr: usize, len: usize) -> bool {
        if addr == 0 || len == 0 {
            return false;
        }
        let mut remaining = len;
        let mut cur = addr;
        while remaining > 0 {
            // SAFETY: `VirtualQuery` inspects committed virtual memory protections safely.
            let mut mbi: MEMORY_BASIC_INFORMATION = unsafe { zeroed() };
            let queried = unsafe {
                VirtualQuery(
                    cur as *const c_void,
                    &mut mbi,
                    size_of::<MEMORY_BASIC_INFORMATION>(),
                )
            };
            if queried == 0 || mbi.State != MEM_COMMIT {
                return false;
            }
            if (mbi.Protect & (PAGE_NOACCESS | PAGE_GUARD)) != 0 {
                return false;
            }
            let offset_in_region = cur.saturating_sub(mbi.BaseAddress as usize);
            let avail = mbi.RegionSize.saturating_sub(offset_in_region);
            if avail == 0 {
                return false;
            }
            remaining = remaining.saturating_sub(avail);
            cur = cur.saturating_add(avail);
        }
        true
    }

    /// Resolve `SimCity.exe` resource-layer entrypoints via [`simoder_core::binary_resolver`].
    pub fn initialize_resource_bridge(verified_retail_file: bool) -> Result<(), String> {
        *RESOLVED_BRIDGE.lock() = None;
        if !verified_retail_file {
            return Err("Resource bridge requires verified SimCity.exe 10.3.6.0 SHA-256".into());
        }
        let snap = snapshot_loaded_module(None)?;
        let view = snap.as_view();

        let get_rm = resolve_symbol(
            &view,
            &ResolutionStrategy::VerifiedHint {
                rva: 0x0000_5BF0,
                expected_prefix: &[0xA1],
            },
        )
        .ok_or_else(|| "Resource manager getter signature mismatch".to_string())?;
        let mut get_rm_stub = [0u8; 6];
        if !read_bytes_exact(get_rm.va as usize, &mut get_rm_stub) || get_rm_stub[5] != 0xC3 {
            return Err("Resource manager getter stub validation failed".into());
        }
        let resource_manager_global = u32::from_le_bytes([
            get_rm_stub[1],
            get_rm_stub[2],
            get_rm_stub[3],
            get_rm_stub[4],
        ]) as usize;

        let register_database = resolve_symbol(
            &view,
            &ResolutionStrategy::HintThenFallback {
                hint_rva: 0x0051_A2C0,
                hint_prefix: &[0x53, 0x56, 0x32, 0xDB, 0x57, 0x8B, 0xF9],
                fallback: &ResolutionStrategy::UniqueSignature {
                    pattern: "53 56 32 DB 57 8B F9 38 5C 24 10 74 3F 8B 07 8B 74 24 14 8B 50 50 56",
                    result_offset: 0,
                },
            },
        )
        .ok_or_else(|| "RegisterDatabase signature not found or ambiguous".to_string())?
        .va as usize;

        let game_alloc = resolve_symbol(
            &view,
            &ResolutionStrategy::VerifiedHint {
                rva: 0x0051_DD80,
                expected_prefix: &[0x56, 0xE8],
            },
        )
        .ok_or_else(|| "GameAlloc signature mismatch".to_string())?
        .va as usize;

        let dbpf_ctor = resolve_symbol(
            &view,
            &ResolutionStrategy::HintThenFallback {
                hint_rva: 0x004E_FFC0,
                hint_prefix: &[0x53, 0x56, 0x8B, 0xF1, 0xC7, 0x46, 0x04],
                fallback: &ResolutionStrategy::UniqueSignature {
                    pattern: "53 56 8B F1 C7 46 04 ?? ?? ?? ?? 57 C7 06 ?? ?? ?? ?? C7 46 04 ?? ?? ?? ?? 33 C0 8D 4E 08 87 01 8B 44 24 14 33 DB C7 06 ?? ?? ?? ?? C7 46 04 ?? ?? ?? ?? 88 5E 0C 3B C3 75 05 E8 ?? ?? ?? ?? 89 46 10 89 5E 14 89 5E 18",
                    result_offset: 0,
                },
            },
        )
        .ok_or_else(|| "DatabasePackedFile::ctor signature not found or ambiguous".to_string())?
        .va as usize;

        let dbpf_open = resolve_symbol(
            &view,
            &ResolutionStrategy::HintThenFallback {
                hint_rva: 0x004E_EA10,
                hint_prefix: &[0x56, 0x8B, 0xF1, 0x83, 0x7E, 0x14, 0x00],
                fallback: &ResolutionStrategy::UniqueSignature {
                    pattern: "56 8B F1 83 7E 14 00 74 06 32 C0 5E C2 0C 00 53 32 DB 83 BE 64 02 00 00",
                    result_offset: 0,
                },
            },
        )
        .ok_or_else(|| "DatabasePackedFile::Open signature not found or ambiguous".to_string())?
        .va as usize;

        let dbpf_set_stream = resolve_symbol(
            &view,
            &ResolutionStrategy::HintThenFallback {
                hint_rva: 0x004E_E780,
                hint_prefix: &[0x53, 0x8B, 0xD9, 0x83, 0x7B, 0x14, 0x00],
                fallback: &ResolutionStrategy::UniqueSignature {
                    pattern: "53 8B D9 83 7B 14 00 75 38 56 8B 74 24 0C 57 8B BB 60 02 00 00 3B F7 74",
                    result_offset: 0,
                },
            },
        )
        .ok_or_else(|| {
            "DatabasePackedFile::SetStream signature not found or ambiguous".to_string()
        })?
        .va as usize;

        *RESOLVED_BRIDGE.lock() = Some(ResolvedResourceBridge {
            resource_manager_global,
            register_database,
            game_alloc,
            dbpf_ctor,
            dbpf_open,
            dbpf_set_stream,
        });
        Ok(())
    }

    /// Whether the retail resource bridge has been resolved and initialized.
    pub fn is_resource_bridge_ready() -> bool {
        RESOLVED_BRIDGE.lock().is_some()
    }

    // SAFETY: `bridge` holds the resolved resource-manager global slot verified for the retail build; the slot and manager instance are checked readable before dereferencing.
    unsafe fn read_resource_manager(
        bridge: &ResolvedResourceBridge,
    ) -> Result<*mut c_void, String> {
        let global_ptr = bridge.resource_manager_global;
        if !is_readable(global_ptr, size_of::<usize>()) {
            return Err("IResourceManager global slot unreadable".into());
        }
        // SAFETY: Verified readable pointer slot.
        let p_rm = unsafe { *(global_ptr as *const *mut c_void) };
        if p_rm.is_null() {
            return Err("IResourceManager singleton not initialized yet".into());
        }
        let rm_addr = p_rm as usize;
        if !is_readable(rm_addr, size_of::<usize>()) {
            return Err("IResourceManager instance unreadable".into());
        }
        // SAFETY: Reads primary vtable pointer from live `IResourceManager`.
        let vtable = unsafe { *(rm_addr as *const usize) };
        let slot_19_ptr = vtable + 0x4C;
        if !is_readable(slot_19_ptr, size_of::<usize>()) {
            return Err("IResourceManager vtable slot +0x4C unreadable".into());
        }
        // SAFETY: Verified readable vtable slot +0x4C (`RegisterDatabase`).
        let reg_fn = unsafe { *(slot_19_ptr as *const usize) };
        if reg_fn != bridge.register_database {
            return Err(format!(
                "IResourceManager RegisterDatabase mismatch: expected 0x{:08X}, got 0x{reg_fn:08X}",
                bridge.register_database
            ));
        }
        Ok(p_rm)
    }

    /// Unregister an owned `DatabasePackedFile` from `IResourceManager` without releasing it.
    ///
    /// Returns `Err` when the pointer is unreadable or `RegisterDatabase(false)` returns zero
    /// (an ambiguous result), so callers retain ownership and fail closed.
    ///
    /// SAFETY: `p_rm` is the verified live manager and `db_ptr` is an owned active mount.
    unsafe fn unregister_db_only(
        bridge: &ResolvedResourceBridge,
        p_rm: *mut c_void,
        db_ptr: usize,
    ) -> Result<(), String> {
        if db_ptr == 0 || !is_readable(db_ptr, 8) {
            return Err("Resource database pointer unreadable".into());
        }
        type FnRegisterDatabase =
            unsafe extern "thiscall" fn(*mut c_void, u8, *mut c_void, i32) -> u8;

        // SAFETY: Verified `register_database` address and `IResourceManager` signature.
        unsafe {
            let reg_db: FnRegisterDatabase = transmute(bridge.register_database);
            // A zero result is ambiguous: the game may have removed the entry
            // before the database callback returned failure. Retain our reference in that case.
            if reg_db(p_rm, 0, db_ptr as *mut c_void, 0) == 0 {
                return Err("RegisterDatabase(false) returned zero".into());
            }
        }
        Ok(())
    }

    /// Close and release an unregistered `DatabasePackedFile` after its quarantine expires.
    ///
    /// The database must already be unregistered from `IResourceManager`. Each vtable read is
    /// guarded by [`is_readable`] so an already-unmapped pointer is skipped safely.
    ///
    /// SAFETY: `db_ptr` is a previously unregistered database whose quarantine expired, or an
    /// owned mount retired during clean process shutdown.
    unsafe fn close_and_release_db(db_ptr: usize) {
        if db_ptr == 0 || !is_readable(db_ptr, 8) {
            return;
        }
        type FnDbClose = unsafe extern "thiscall" fn(*mut c_void);
        type FnIObjectRelease = unsafe extern "thiscall" fn(*mut c_void) -> i32;

        // SAFETY: The pointer was checked readable and its ownership belongs to this bridge; each
        // vtable slot is validated readable before transmuting and invoking it.
        unsafe {
            let vtbl = *(db_ptr as *const usize);
            if vtbl != 0 && is_readable(vtbl.wrapping_add(0x1C), size_of::<usize>()) {
                let close_ptr = *(vtbl.wrapping_add(0x1C) as *const usize);
                if is_readable(close_ptr, 4) {
                    let close_fn: FnDbClose = transmute(close_ptr);
                    close_fn(db_ptr as *mut c_void);
                }
            }

            let obj_ptr = (db_ptr + 4) as *mut c_void;
            let obj_vtbl = *((db_ptr + 4) as *const usize);
            if obj_vtbl != 0 && is_readable(obj_vtbl.wrapping_add(0x04), size_of::<usize>()) {
                let release_ptr = *(obj_vtbl.wrapping_add(0x04) as *const usize);
                if is_readable(release_ptr, 4) {
                    let release_fn: FnIObjectRelease = transmute(release_ptr);
                    let _ = release_fn(obj_ptr);
                }
            }
        }
    }

    /// Quarantine one unregistered database pointer, releasing the evicted oldest entry on overflow.
    fn quarantine_retired_database(db_ptr: usize) {
        let now_ms = crate::win32_console::unix_time_ms();
        let now_tick = QUARANTINE_TICK.load(Ordering::Acquire);
        let evicted = RETIRED_DATABASES.lock().enqueue(db_ptr, now_ms, now_tick);
        if let Some(evicted_ptr) = evicted {
            // SAFETY: Evicted entries were already unregistered from `IResourceManager` when
            // quarantined; exceeding the bound requires releasing the oldest retained object.
            unsafe { close_and_release_db(evicted_ptr) };
        }
    }

    /// Advance the quarantine tick and release databases past both retirement thresholds.
    pub fn drain_retired_databases_on_game_thread() {
        let now_tick = QUARANTINE_TICK
            .fetch_add(1, Ordering::AcqRel)
            .saturating_add(1);
        let now_ms = crate::win32_console::unix_time_ms();
        let released = RETIRED_DATABASES.lock().drain_expired(now_ms, now_tick);
        for db_ptr in released {
            // SAFETY: Entries were unregistered from `IResourceManager` and both their wall-clock
            // and game-thread tick quarantines have elapsed.
            unsafe { close_and_release_db(db_ptr) };
        }
    }

    /// Mount one `InMemoryIStream` (memory- or file-backed) as a `DatabasePackedFile` in
    /// `IResourceManager` at `priority`.
    ///
    /// Returns `Ok(db_addr)` on success. On `RegisterDatabase` failure returns
    /// `Err((Some(db_addr), msg))` so callers can retain indeterminate ownership cleanly.
    // SAFETY: `bridge` holds the verified build function addresses, `p_rm` is the live resource-manager pointer, and `stream_ptr` is an owned `InMemoryIStream*` handed over by the caller.
    unsafe fn mount_dbpf_stream(
        bridge: &ResolvedResourceBridge,
        p_rm: *mut c_void,
        uri: &str,
        stream_ptr: *mut InMemoryIStream,
        priority: i32,
    ) -> Result<usize, (Option<usize>, String)> {
        type FnGameAlloc = unsafe extern "cdecl" fn(u32, u32, u32, u32, u32, u32) -> *mut c_void;
        type FnDbpfCtor =
            unsafe extern "thiscall" fn(*mut c_void, *const u16, *mut c_void) -> *mut c_void;
        type FnIObjectAddRef = unsafe extern "thiscall" fn(*mut c_void) -> i32;
        type FnIObjectRelease = unsafe extern "thiscall" fn(*mut c_void) -> i32;
        type FnDbInit = unsafe extern "thiscall" fn(*mut c_void) -> u8;
        type FnDbSetLocation = unsafe extern "thiscall" fn(*mut c_void, *const u16) -> u8;
        type FnDbSetStream = unsafe extern "thiscall" fn(*mut c_void, *mut InMemoryIStream) -> u8;
        type FnDbOpen = unsafe extern "thiscall" fn(*mut c_void, i32, i32, u8) -> u8;
        type FnRegisterDatabase =
            unsafe extern "thiscall" fn(*mut c_void, u8, *mut c_void, i32) -> u8;

        let wide_uri = match crate::win32_cstr::to_wide_null(uri) {
            Ok(wide_uri) => wide_uri,
            Err(err) => {
                // SAFETY: `stream_ptr` was transferred to this function and no database owns it yet.
                unsafe {
                    let _ = istream_release(stream_ptr);
                }
                return Err((None, format!("invalid DBPF location URI '{uri}': {err}")));
            }
        };

        // SAFETY: All entry addresses and signatures verified in `initialize_resource_bridge`.
        unsafe {
            let game_alloc: FnGameAlloc = transmute(bridge.game_alloc);
            let db_mem = game_alloc(DBPF_OBJECT_SIZE, 0, 0, 0, 0, 0);
            if db_mem.is_null() {
                let _ = istream_release(stream_ptr);
                return Err((None, "GameAlloc(0x378) returned null".into()));
            }

            let db_ctor: FnDbpfCtor = transmute(bridge.dbpf_ctor);
            let p_db = db_ctor(db_mem, null(), null_mut());
            let db_addr = p_db as usize;

            let obj_ptr = (db_addr + 4) as *mut c_void;
            let obj_vtbl = *((db_addr + 4) as *const usize);
            let add_ref: FnIObjectAddRef = transmute(*(obj_vtbl as *const usize));
            let release: FnIObjectRelease =
                transmute(*(obj_vtbl.wrapping_add(0x04) as *const usize));
            let _ = add_ref(obj_ptr);

            let vtbl = *(db_addr as *const usize);
            let db_init: FnDbInit = transmute(*(vtbl.wrapping_add(0x04) as *const usize));
            let _ = db_init(p_db);

            let set_loc: FnDbSetLocation = transmute(*(vtbl.wrapping_add(0x2C) as *const usize));
            let _ = set_loc(p_db, wide_uri.as_ptr());

            let set_stream: FnDbSetStream = transmute(bridge.dbpf_set_stream);
            if set_stream(p_db, stream_ptr) == 0 {
                let _ = istream_release(stream_ptr);
                let _ = release(obj_ptr);
                return Err((
                    None,
                    format!("DatabasePackedFile::SetStream failed for '{uri}'"),
                ));
            }

            let db_open: FnDbOpen = transmute(bridge.dbpf_open);
            if db_open(p_db, 1, 3, 0) == 0 {
                let _ = istream_release(stream_ptr);
                let _ = release(obj_ptr);
                return Err((
                    None,
                    format!("DatabasePackedFile::Open(1, 3, false) failed for '{uri}'"),
                ));
            }

            let reg_db: FnRegisterDatabase = transmute(bridge.register_database);
            if reg_db(p_rm, 1, p_db, priority) == 0 {
                let _ = istream_release(stream_ptr);
                return Err((
                    Some(db_addr),
                    format!("IResourceManager::RegisterDatabase returned false for '{uri}'"),
                ));
            }

            // `DatabasePackedFile` owns its own ref to `stream_ptr` via `SetStream`; drop ours.
            let _ = istream_release(stream_ptr);
            Ok(db_addr)
        }
    }

    /// Mount an **optional** overlay database (the host-owned map-icon overlay). Any failure is
    /// non-fatal for the caller, which must not add the returned pointer to the region-package
    /// retirement list: a false `RegisterDatabase` leaves ownership indeterminate (the manager may
    /// have retained the DB partly), so the pointer is parked in [`OPTIONAL_ICON_UNCERTAIN_DB`]
    /// rather than released or unregistered; destroying an object the manager might still hold
    /// would be unsafe. Once parked, later icon-mount attempts are skipped until restart, so at
    /// most one optional DB object can be retained while region packages are never blocked.
    // SAFETY: `bridge` holds the verified build function addresses, `p_rm` is the live resource-manager pointer, and `stream_ptr` is an owned `InMemoryIStream*` handed over by the caller.
    unsafe fn mount_optional_dbpf_stream(
        bridge: &ResolvedResourceBridge,
        p_rm: *mut c_void,
        uri: &str,
        stream_ptr: *mut InMemoryIStream,
        priority: i32,
    ) -> Result<usize, (Option<usize>, String)> {
        // Never retry after an indeterminate optional mount: each attempt could allocate another
        // DB/stream that the manager may partially retain. Skip until restart (at most one parked).
        if OPTIONAL_ICON_UNCERTAIN_DB.lock().is_some() {
            // SAFETY: The caller handed us an owned stream pointer; release it unused.
            let _ = unsafe { istream_release(stream_ptr) };
            return Err((
                None,
                "previous optional icon overlay mount is indeterminate; restart required".into(),
            ));
        }
        // SAFETY: Forwarded from the caller's `unsafe` block.
        let result = unsafe { mount_dbpf_stream(bridge, p_rm, uri, stream_ptr, priority) };
        match result {
            Ok(db_addr) => Ok(db_addr),
            Err((Some(db_addr), msg)) => {
                *OPTIONAL_ICON_UNCERTAIN_DB.lock() = Some(db_addr);
                Err((None, msg))
            }
            Err((None, msg)) => Err((None, msg)),
        }
    }

    fn compute_region_packages_fingerprint(
        packages: &[crate::region_engine::DeclaredRegionPackage],
    ) -> [u8; 32] {
        // Per-package fingerprints are cached at registration; a UI tick only hashes fixed-size
        // digests and the process-cached host icon overlay digest — never package bytes.
        crate::region_engine::declared_packages_fingerprint(packages)
    }

    /// Mount validated `region.toon -> resources[]` `.package` archives directly into
    /// `IResourceManager` via file-backed streaming `EA::IO::IStream` (`priority = 900`), so
    /// custom regions work with zero `000_*.package` files in `SimCityData\`.
    ///
    /// A package whose declaration prepared a profile-side regional state
    /// ([`super::region_bootstrap`]) also mounts that small overlay above the package
    /// (`priority = 950`), so the create-region flow copies a state whose maps the custom region
    /// instance accepts while the authored package and every other resource stay untouched.
    ///
    /// After the packages, the host-owned map icon overlay (`simoder://region-host/map-icons`,
    /// `priority = 875`, below the declared package so a package's same-TGI override wins) is
    /// mounted once: custom markers reference its `2F7D0004` PNG resources
    /// ([`crate::region_engine::map_icon_art`]). It is tracked with the same ownership and retired
    /// with the region packages; retail/Vanilla sessions never mount it. Any mount failure is
    /// non-fatal: a warning is logged and marker art falls back to retail
    /// ([`host_icon_overlay_available`] is false). A false `RegisterDatabase` leaves ownership
    /// indeterminate, so that optional DB pointer is parked (never released or unregistered)
    /// instead of entering the region-package retirement list; further icon-mount attempts are
    /// skipped until restart, so this bounds the failure to one optional object and keeps the
    /// region packages mounted.
    pub fn sync_declared_region_packages(
        packages: &[crate::region_engine::DeclaredRegionPackage],
    ) -> Result<Option<usize>, String> {
        let Some(bridge) = *RESOLVED_BRIDGE.lock() else {
            return Err("Resource bridge not initialized".into());
        };
        let fp = compute_region_packages_fingerprint(packages);
        let mut guard = MOUNTED_REGION_PACKAGES.lock();
        if let Some(existing) = guard.as_ref()
            && existing.fingerprint == fp
        {
            return Ok(None);
        }

        // Validate and open every declared package BEFORE retiring existing mounts so a bad
        // declaration never leaves previously mounted databases retired or partially tracked.
        // Opening with `FILE_FLAG_OPEN_REPARSE_POINT` and reading `file.metadata()` from the
        // opened handle eliminates the check-then-open TOCTOU race.
        use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;

        enum PreparedPackageSource {
            File(std::fs::File),
            /// Shared reference to the runtime's single in-memory package buffer (no copy).
            Memory(std::sync::Arc<[u8]>),
        }

        struct PreparedPackage {
            source: PreparedPackageSource,
            len: usize,
            uri: String,
            bootstrap_uri: String,
            bootstrap_overlay: Option<Vec<u8>>,
            bootstrap_description: Option<String>,
        }
        let mut prepared = Vec::with_capacity(packages.len());
        for (idx, pkg) in packages.iter().enumerate() {
            let (source, len) = match &pkg.source {
                crate::region_engine::DeclaredRegionPackageSource::File(path) => {
                    let _ = simoder_formats::reject_reparse_or_symlink(path).map_err(|err| {
                        format!(
                            "region package '{}' ({}) rejected: {err}",
                            pkg.resource, pkg.mod_id
                        )
                    })?;
                    let file = std::fs::OpenOptions::new()
                        .read(true)
                        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                        .open(path)
                        .map_err(|err| {
                            format!("cannot open region package '{}': {err}", path.display())
                        })?;
                    let meta = file.metadata().map_err(|err| {
                        format!(
                            "cannot inspect opened region package '{}': {err}",
                            path.display()
                        )
                    })?;
                    if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
                        return Err(format!(
                            "region package '{}' ({}) is a reparse point",
                            pkg.resource, pkg.mod_id
                        ));
                    }
                    let len_u64 = meta.len();
                    if !meta.is_file()
                        || len_u64 == 0
                        || len_u64 > crate::region_engine::MAX_DECLARED_PACKAGE_BYTES
                    {
                        return Err(format!(
                            "region package '{}' ({}) size {len_u64} out of bounds",
                            pkg.resource, pkg.mod_id
                        ));
                    }
                    let len = usize::try_from(len_u64).map_err(|_| {
                        format!("region package '{}' exceeds 32-bit length", pkg.resource)
                    })?;
                    (PreparedPackageSource::File(file), len)
                }
                crate::region_engine::DeclaredRegionPackageSource::Memory(bytes) => {
                    let len_u64 = bytes.len() as u64;
                    if len_u64 == 0 || len_u64 > crate::region_engine::MAX_DECLARED_PACKAGE_BYTES {
                        return Err(format!(
                            "in-memory region package '{}' ({}) size {len_u64} out of bounds",
                            pkg.resource, pkg.mod_id
                        ));
                    }
                    (
                        PreparedPackageSource::Memory(std::sync::Arc::clone(bytes)),
                        bytes.len(),
                    )
                }
            };
            prepared.push(PreparedPackage {
                source,
                len,
                uri: format!("simoder://region/{}/{}/{}", pkg.mod_id, pkg.region_id, idx),
                bootstrap_uri: format!(
                    "simoder://region-bootstrap/{}/{}/{}",
                    pkg.mod_id, pkg.region_id, idx
                ),
                bootstrap_overlay: pkg
                    .bootstrap_overlay
                    .as_ref()
                    .map(|overlay| overlay.overlay_bytes().to_vec()),
                bootstrap_description: pkg
                    .bootstrap_overlay
                    .as_ref()
                    .map(|overlay| overlay.describe()),
            });
        }

        // SAFETY: Validated `IResourceManager` global pointer and `RegisterDatabase` vtable slot.
        let p_rm = unsafe { read_resource_manager(&bridge)? };

        if let Some(mut existing) = guard.take() {
            for mount in &mut existing.mounts {
                if let Err(err) = retire_mount(mount, |db_ptr| {
                    // SAFETY: Verified manager and owned mount handle.
                    unsafe { unregister_db_only(&bridge, p_rm, db_ptr)? };
                    quarantine_retired_database(db_ptr);
                    Ok(())
                }) {
                    *guard = Some(existing);
                    return Err(err);
                }
            }
        }

        if prepared.is_empty() {
            HOST_ICON_OVERLAY_AVAILABLE.store(false, Ordering::Relaxed);
            *guard = Some(MountedRegionPackages {
                fingerprint: fp,
                mounts: Vec::new(),
            });
            return Ok(Some(0));
        }

        let mut mounts = Vec::with_capacity(prepared.len() * 2 + 1);
        let mut mounted_count = 0usize;
        HOST_ICON_OVERLAY_AVAILABLE.store(false, Ordering::Relaxed);
        for pkg in prepared {
            let stream_ptr = match pkg.source {
                PreparedPackageSource::File(file) => InMemoryIStream::from_file_raw(file, pkg.len),
                PreparedPackageSource::Memory(bytes) => InMemoryIStream::new_shared_raw(bytes),
            };
            // SAFETY: Verified bridge, `p_rm`, and newly created streaming `InMemoryIStream`.
            match unsafe {
                mount_dbpf_stream(&bridge, p_rm, &pkg.uri, stream_ptr, REGION_PACKAGE_PRIORITY)
            } {
                Ok(db_addr) => {
                    mounts.push(Some(MountedDbState::Active {
                        db_ptr: db_addr,
                        fingerprint: fp,
                    }));
                    mounted_count += 1;
                }
                Err((Some(uncertain_ptr), msg)) => {
                    mounts.push(Some(MountedDbState::Uncertain {
                        db_ptr: uncertain_ptr,
                    }));
                    *guard = Some(MountedRegionPackages {
                        fingerprint: [0u8; 32],
                        mounts,
                    });
                    return Err(msg);
                }
                Err((None, msg)) => {
                    *guard = Some(MountedRegionPackages {
                        fingerprint: [0u8; 32],
                        mounts,
                    });
                    return Err(msg);
                }
            }
            // Mount the state overlay above the package so a freshly created region copies the
            // profile-side/generated state the custom instance accepts.
            // Failure is
            // tracked exactly like a package mount: ownership is preserved and a retry is refused
            // until the process restarts.
            if let Some(overlay) = pkg.bootstrap_overlay {
                let stream_ptr = InMemoryIStream::new_raw(overlay);
                // SAFETY: Verified bridge, `p_rm`, and newly created in-memory `InMemoryIStream`.
                match unsafe {
                    mount_dbpf_stream(
                        &bridge,
                        p_rm,
                        &pkg.bootstrap_uri,
                        stream_ptr,
                        REGION_BOOTSTRAP_PRIORITY,
                    )
                } {
                    Ok(db_addr) => {
                        mounts.push(Some(MountedDbState::Active {
                            db_ptr: db_addr,
                            fingerprint: fp,
                        }));
                        if let Some(description) = pkg.bootstrap_description {
                            crate::win32_loader::emit_log(
                                simoder_core::LogLevel::Info,
                                simoder_core::LogSourceType::Loader,
                                "simoder.region",
                                &format!(
                                    "region-bootstrap: mounted state overlay (priority 950) \
                                     {description}"
                                ),
                            );
                        }
                    }
                    Err((Some(uncertain_ptr), msg)) => {
                        mounts.push(Some(MountedDbState::Uncertain {
                            db_ptr: uncertain_ptr,
                        }));
                        *guard = Some(MountedRegionPackages {
                            fingerprint: [0u8; 32],
                            mounts,
                        });
                        return Err(msg);
                    }
                    Err((None, msg)) => {
                        *guard = Some(MountedRegionPackages {
                            fingerprint: [0u8; 32],
                            mounts,
                        });
                        return Err(msg);
                    }
                }
            }
        }

        // Mount the host-owned map icon overlay after the packages, below their priority so a
        // package's same-TGI override wins. This is an optional overlay: any mount failure is
        // non-fatal and leaves the region packages mounted; a false RegisterDatabase parks the
        // optional DB pointer as indeterminate (never released/retired), and the claim overlay
        // falls back to retail marker art (`host_icon_overlay_available() == false`).
        let icon_stream =
            InMemoryIStream::new_raw(crate::region_engine::map_icon_art::overlay_bytes());
        // SAFETY: Verified bridge, `p_rm`, and newly created in-memory `InMemoryIStream`.
        match unsafe {
            mount_optional_dbpf_stream(
                &bridge,
                p_rm,
                "simoder://region-host/map-icons",
                icon_stream,
                REGION_ICON_PRIORITY,
            )
        } {
            Ok(db_addr) => {
                mounts.push(Some(MountedDbState::Active {
                    db_ptr: db_addr,
                    fingerprint: fp,
                }));
                HOST_ICON_OVERLAY_AVAILABLE.store(true, Ordering::Relaxed);
            }
            Err((_unexpected_ptr, msg)) => {
                HOST_ICON_OVERLAY_AVAILABLE.store(false, Ordering::Relaxed);
                crate::win32_loader::emit_log(
                    simoder_core::LogLevel::Warning,
                    simoder_core::LogSourceType::Loader,
                    "simoder.region",
                    &format!(
                        "region-icons: host map-icon overlay unavailable: {msg}; custom markers fall back to retail art"
                    ),
                );
            }
        }
        *guard = Some(MountedRegionPackages {
            fingerprint: fp,
            mounts,
        });
        Ok(Some(mounted_count))
    }

    /// Whether the host map-icon overlay is mounted for the current custom region packages.
    pub fn host_icon_overlay_available() -> bool {
        HOST_ICON_OVERLAY_AVAILABLE.load(Ordering::Relaxed)
    }

    /// Synchronize active Schema 3 `simoder.raw-resources` into `IResourceManager` purely in RAM.
    ///
    /// Returns `Ok(None)` when already synchronized, or `Ok(Some(count))` after mounting/unmounting.
    pub fn sync_in_memory_raw_resources(
        resources: &[ActiveRawResource],
    ) -> Result<Option<usize>, String> {
        use simoder_scripting::engine_events::{EngineEventPayload, ResourceOverlayOperation};

        let Some(bridge) = *RESOLVED_BRIDGE.lock() else {
            return Err("Resource bridge not initialized".into());
        };
        // Resolve the profile once so the fingerprint and the substituted payloads can never
        // disagree about which dimensions produced this mount.
        // The overlay is process-wide and irreversible until the next remount, so it may only be
        // substituted for the city the loader has actually scoped. A profile that is merely armed
        // at startup (no city yet) or a vanilla city both build/pass the retail bytes.
        let profile = crate::region_engine::global_region_registry().active_city_scope_profile();
        // The declared profile side (`profile.controlRtSide` in the observation event) may be
        // smaller than the session-published effective side used by the builder in a mixed-size
        // session; the latter is recorded in `renderScript.controlRtSide` when the text lane runs.
        // Keeps `profile.controlRtSide` declared-only (no new contract field).
        let published_control_rt_side =
            crate::region_engine::global_region_registry().published_control_map_rt_side();
        let fp = compute_resources_fingerprint_for_session_side(
            resources,
            profile.as_ref(),
            Some(published_control_rt_side),
        );
        let mut guard = MOUNTED_STATE.lock();
        match guard.as_ref() {
            Some(MountedDbState::Uncertain { .. }) => {
                return Err(
                    "Previous resource database removal is indeterminate; restart required".into(),
                );
            }
            Some(MountedDbState::Active { fingerprint, .. }) if *fingerprint == fp => {
                return Ok(None);
            }
            _ => {}
        }

        // Validate and build the replacement before disturbing the mounted database. The lane
        // report is kept even when the build fails so the ring/probe can record the rejection.
        let mut surface_report = super::surface_targets::SurfaceLaneReport::default();
        let built = if resources.is_empty() {
            None
        } else {
            Some(build_in_memory_dbpf_bytes_for_profile_with_session_side(
                resources,
                profile.as_ref(),
                Some(published_control_rt_side),
                &mut surface_report,
            ))
        };
        // Always-on bounded observation ring: the diagnostic mod reads this mount report through
        // the generic `surface-lane` observation (`get_surface_lane`). No host probe line is emitted.
        super::surface_observation::record_mount(
            crate::win32_console::unix_time_ms(),
            resources.len(),
            &surface_report,
            profile.as_ref(),
        );
        let dbpf_bytes = built.transpose()?;

        // SAFETY: Validated `IResourceManager` global pointer and `RegisterDatabase` vtable slot.
        let p_rm = unsafe { read_resource_manager(&bridge)? };

        let had_overlay =
            matches!(guard.as_ref(), Some(MountedDbState::Active { db_ptr, .. }) if *db_ptr != 0);
        let removal = retire_mount(&mut guard, |db_ptr| {
            // SAFETY: The database pointer belongs to the current mount and the manager was verified.
            unsafe { unregister_db_only(&bridge, p_rm, db_ptr)? };
            quarantine_retired_database(db_ptr);
            Ok(())
        });
        if let Err(error) = removal {
            crate::engine_observations::push(EngineEventPayload::ResourceOverlayUncertain {
                operation: ResourceOverlayOperation::Unregister,
            });
            return Err(error);
        }
        if had_overlay {
            crate::engine_observations::push(EngineEventPayload::ResourceOverlayUnmounted);
        }

        let Some(dbpf_bytes) = dbpf_bytes else {
            *guard = Some(MountedDbState::Active {
                db_ptr: 0,
                fingerprint: fp,
            });
            return Ok(Some(0));
        };

        let stream_ptr = InMemoryIStream::new_raw(dbpf_bytes);
        // SAFETY: All entry addresses and signatures verified in `initialize_resource_bridge`.
        match unsafe {
            mount_dbpf_stream(
                &bridge,
                p_rm,
                "simoder://raw-resources",
                stream_ptr,
                SIMODER_DATABASE_PRIORITY,
            )
        } {
            Ok(db_addr) => {
                let resource_count = resources.len();
                *guard = Some(MountedDbState::Active {
                    db_ptr: db_addr,
                    fingerprint: fp,
                });
                crate::engine_observations::push(EngineEventPayload::ResourceOverlayMounted);
                Ok(Some(resource_count))
            }
            Err((Some(db_addr), _)) => {
                *guard = Some(MountedDbState::Uncertain { db_ptr: db_addr });
                crate::engine_observations::push(EngineEventPayload::ResourceOverlayUncertain {
                    operation: ResourceOverlayOperation::Register,
                });
                Err("IResourceManager::RegisterDatabase returned false; resource state is indeterminate and requires restart".into())
            }
            Err((None, msg)) => Err(msg),
        }
    }

    /// Unregister and release any active in-memory `DatabasePackedFile` on clean DLL shutdown.
    pub fn shutdown_in_memory_raw_resources() {
        let bridge = *RESOLVED_BRIDGE.lock();
        if let Some(bridge) = bridge {
            // SAFETY: The pointer is used only after the manager's current vtable has been checked.
            if let Ok(p_rm) = unsafe { read_resource_manager(&bridge) } {
                let mut state = MOUNTED_STATE.lock();
                let _ = retire_mount(&mut state, |db_ptr| {
                    // SAFETY: Only the tracked active mount is passed to the verified manager.
                    unsafe { unregister_db_only(&bridge, p_rm, db_ptr)? };
                    quarantine_retired_database(db_ptr);
                    Ok(())
                });
                HOST_ICON_OVERLAY_AVAILABLE.store(false, Ordering::Relaxed);
                let mut region_state = MOUNTED_REGION_PACKAGES.lock();
                if let Some(mut mounted) = region_state.take() {
                    for entry in &mut mounted.mounts {
                        let _ = retire_mount(entry, |db_ptr| {
                            // SAFETY: Only the tracked active mount is passed to the verified manager.
                            unsafe { unregister_db_only(&bridge, p_rm, db_ptr)? };
                            quarantine_retired_database(db_ptr);
                            Ok(())
                        });
                    }
                }
            }
        }
        let remaining = RETIRED_DATABASES.lock().drain_all();
        for db_ptr in remaining {
            // SAFETY: Clean DLL shutdown drains every still-quarantined unregistered database.
            unsafe { close_and_release_db(db_ptr) };
        }
    }
}

#[cfg(not(all(windows, target_pointer_width = "32", not(test))))]
mod native {
    use simoder_mods::ActiveRawResource;

    /// Resolve the retail resource-layer entrypoints; non-32-bit-Windows builds fail because the
    /// native bridge is unavailable.
    pub fn initialize_resource_bridge(_verified_retail_file: bool) -> Result<(), String> {
        Err("Resource bridge requires 32-bit Windows retail SimCity.exe".into())
    }

    /// Whether the retail resource bridge has been resolved and initialized (`false` without the
    /// native bridge).
    pub fn is_resource_bridge_ready() -> bool {
        false
    }

    /// Synchronize active Schema 3 `simoder.raw-resources`; non-32-bit-Windows builds return an
    /// error because the native bridge is unavailable.
    pub fn sync_in_memory_raw_resources(
        _resources: &[ActiveRawResource],
    ) -> Result<Option<usize>, String> {
        Err("Resource bridge requires 32-bit Windows retail SimCity.exe".into())
    }

    /// Synchronize mounted declared region packages; non-32-bit-Windows builds return an error
    /// because the native bridge is unavailable.
    pub fn sync_declared_region_packages(
        _packages: &[crate::region_engine::DeclaredRegionPackage],
    ) -> Result<Option<usize>, String> {
        Err("Resource bridge requires 32-bit Windows retail SimCity.exe".into())
    }

    /// Non-32-bit-Windows stub: reports the host map-icon overlay flag as `true` (no native bridge
    /// is active, so callers keep the fallback marker-art path).
    pub fn host_icon_overlay_available() -> bool {
        true
    }

    /// Non-32-bit-Windows stub: no mounted in-memory resources exist, so shutdown is a no-op.
    pub fn shutdown_in_memory_raw_resources() {}

    /// Non-32-bit-Windows stub: no retired databases exist, so draining is a no-op.
    pub fn drain_retired_databases_on_game_thread() {}
}

pub use native::{
    drain_retired_databases_on_game_thread, host_icon_overlay_available,
    initialize_resource_bridge, is_resource_bridge_ready, shutdown_in_memory_raw_resources,
    sync_declared_region_packages, sync_in_memory_raw_resources,
};
