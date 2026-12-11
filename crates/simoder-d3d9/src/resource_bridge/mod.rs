#![allow(unsafe_code)]

//! In-memory `EA::IO::IStream` + `DatabasePackedFile` registration into `IResourceManager`
//! (`SimCity.exe 10.3.6.0`, `i686-pc-windows-msvc`).
//!
//! Serves validated Schema 3 `simoder.raw-resources` entries directly from RAM with zero `.package`
//! files written to disk. Payload assembly (including the custom-dimension transforms) lives in
//! the crate-private `assembly` module; the compiled `0x0469A3F7` surface lane is
//! [`surface_targets`].

mod assembly;
mod surface_shader_cache;
mod surface_terrain_lod;
pub mod surface_targets;

pub use {
    assembly::{build_in_memory_dbpf_bytes, build_in_memory_dbpf_bytes_for_profile},
    surface_shader_cache::{RETAIL_COPY_CONTROL_INSTRUCTIONS, patch_surface_shader_library},
    surface_terrain_lod::{
        CONTOUR_PROGRAMS_PER_QUALITY, R7_CONTOUR_CLIP, R7_CONTOUR_DEF, R7_CONTOUR_UV,
        R7_STAMP_BODY, R7_STAMP_FNV1A64, RETAIL_CONTOUR_FNV1A64, RETAIL_STAMP_FNV1A64,
        TerrainLodProgramRevision, fnv1a64, patch_terrain_lod_programs,
        terrain_lod_program_revision,
    },
    surface_targets::{
        AUTHORED_RENDERSCRIPT_GROUP_ID, RUNTIME_RENDERSCRIPT_GROUP_ID, SHADER_LIBRARY_GROUP_ID,
        SURFACE_QUALITY_INSTANCES, SURFACE_RENDERSCRIPT_TYPE_ID, SURFACE_RESOURCE_ENTRIES,
        SurfaceResourceEntry, SurfaceResourceKind, patch_surface_renderscript,
        substitute_surface_resource, surface_resource_entry, validate_render_target_strides,
        verify_surface_source_digest,
    },
};

#[cfg(any(test, all(windows, target_pointer_width = "32")))]
enum MountedDbState {
    Active { db_ptr: usize, fingerprint: [u8; 32] },
    Uncertain { db_ptr: usize },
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
                Err(format!("Resource database removal is indeterminate; restart required: {err}"))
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
        let mut state = Some(MountedDbState::Active { db_ptr: 123, fingerprint: [1; 32] });
        assert!(matches!(state.as_ref(), Some(MountedDbState::Active { fingerprint, .. }) if *fingerprint == [1; 32]));
        assert!(retire_mount(&mut state, |_| Err("unregister returned zero".into())).is_err());
        assert!(matches!(state, Some(MountedDbState::Uncertain { db_ptr: 123 })));
        assert!(retire_mount(&mut state, |_| panic!("must not retry an indeterminate removal")).is_err());
        assert!(matches!(state, Some(MountedDbState::Uncertain { db_ptr: 123 })));
    }

    /// Successful retirement clears the old mount and empty states need no native call.
    #[test]
    fn retirement_clears_only_confirmed_or_empty_mounts() {
        let mut state = Some(MountedDbState::Active { db_ptr: 123, fingerprint: [1; 32] });
        assert!(retire_mount(&mut state, |ptr| { assert_eq!(ptr, 123); Ok(()) }).is_ok());
        assert!(state.is_none());
        state = Some(MountedDbState::Active { db_ptr: 0, fingerprint: [0; 32] });
        assert!(retire_mount(&mut state, |_| panic!("empty mount has no database")).is_ok());
        assert!(state.is_none());
    }
}

#[cfg(all(windows, target_pointer_width = "32", not(test)))]
mod istream;

#[cfg(all(windows, target_pointer_width = "32", not(test)))]
mod native {
    use std::ffi::c_void;
    use std::mem::{size_of, transmute, zeroed};
    use std::ptr::{null, null_mut};

    use parking_lot::Mutex;
    use simoder_core::{ResolutionStrategy, resolve_symbol};
    use simoder_mods::ActiveRawResource;

    use super::assembly::{
        build_in_memory_dbpf_bytes_for_profile, compute_resources_fingerprint,
    };
    use super::istream::{InMemoryIStream, istream_release};
    use super::{MountedDbState, retire_mount};
    use crate::win32_hook_util::{read_bytes_exact, snapshot_loaded_module};

    const DBPF_OBJECT_SIZE: u32 = 0x378;
    const SIMODER_DATABASE_PRIORITY: i32 = 1000;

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

    static RESOLVED_BRIDGE: Mutex<Option<ResolvedResourceBridge>> = Mutex::new(None);
    static MOUNTED_STATE: Mutex<Option<MountedDbState>> = Mutex::new(None);

    #[repr(C)]
    struct MemoryBasicInformation {
        base_address: usize,
        allocation_base: usize,
        allocation_protect: u32,
        region_size: usize,
        state: u32,
        protect: u32,
        type_: u32,
    }

    const _: () = assert!(size_of::<MemoryBasicInformation>() == 28);

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn VirtualQuery(
            lp_address: *const c_void,
            lp_buffer: *mut MemoryBasicInformation,
            dw_length: usize,
        ) -> usize;
    }

    fn is_readable(addr: usize, len: usize) -> bool {
        if addr == 0 || len == 0 {
            return false;
        }
        let mut remaining = len;
        let mut cur = addr;
        while remaining > 0 {
            // SAFETY: `VirtualQuery` inspects committed virtual memory protections safely.
            let mut mbi: MemoryBasicInformation = unsafe { zeroed() };
            let queried = unsafe {
                VirtualQuery(
                    cur as *const c_void,
                    &mut mbi,
                    size_of::<MemoryBasicInformation>(),
                )
            };
            if queried == 0 || mbi.state != MEM_COMMIT {
                return false;
            }
            if (mbi.protect & (PAGE_NOACCESS | PAGE_GUARD)) != 0 {
                return false;
            }
            let offset_in_region = cur.saturating_sub(mbi.base_address);
            let avail = mbi.region_size.saturating_sub(offset_in_region);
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

    pub fn is_resource_bridge_ready() -> bool {
        RESOLVED_BRIDGE.lock().is_some()
    }

    /// Emit the compiled-surface lane decision for one raw-resource mount attempt.
    ///
    /// `surface-lane-probe` builds only: records the active profile, every declared compiled
    /// `0x0469A3F7` identity and its outcome (substituted / already r7 / digest not pinned / no
    /// custom profile), or the fact that no such resource was declared so the r7 lane cannot run.
    #[cfg(feature = "surface-lane-probe")]
    fn probe_surface_lane(
        resources: &[ActiveRawResource],
        profile: Option<&crate::region_engine::CityDimensionProfile>,
    ) {
        use super::surface_targets::{
            SurfaceResourceKind, surface_resource_entry, verify_surface_source_digest,
        };
        use super::surface_terrain_lod::{TerrainLodProgramRevision, terrain_lod_program_revision};

        let mut matched = 0usize;
        let mut details = Vec::new();
        for resource in resources {
            let id = resource.id.to_ascii_uppercase();
            if id.len() != 34 || id.as_bytes()[8] != b':' || id.as_bytes()[17] != b':' {
                continue;
            }
            let (Ok(type_id), Ok(group), Ok(instance64)) = (
                u32::from_str_radix(&id[0..8], 16),
                u32::from_str_radix(&id[9..17], 16),
                u64::from_str_radix(&id[18..34], 16),
            ) else {
                continue;
            };
            let Ok(instance) = u32::try_from(instance64) else {
                continue;
            };
            let Some(entry) = surface_resource_entry(type_id, group, instance) else {
                continue;
            };
            matched += 1;
            let verdict = if profile.is_none() {
                "skipped: no custom profile"
            } else if entry.kind == SurfaceResourceKind::ShaderLibrary
                && matches!(
                    terrain_lod_program_revision(&resource.bytes),
                    Ok(TerrainLodProgramRevision::R7)
                )
            {
                "skipped: already r7"
            } else if verify_surface_source_digest(entry, &resource.bytes).is_ok() {
                "substituted"
            } else {
                "rejected: digest not pinned"
            };
            details.push(format!("{group:08X}:{instance:08X}={verdict}"));
        }
        let profile_text = profile.map_or_else(
            || "vanilla".to_string(),
            |profile| {
                format!(
                    "custom side={} control={} eco={}",
                    profile.side_meters(),
                    profile.control_rt_side(),
                    profile.eco_side()
                )
            },
        );
        let lane_text = if matched == 0 {
            "no 0x0469A3F7 compiled resource declared -> r7 lane inactive"
        } else {
            "per-resource verdicts follow"
        };
        crate::win32_loader::emit_log(
            simoder_core::LogLevel::Info,
            simoder_core::LogSourceType::Loader,
            "simoder.surfaces",
            &format!(
                "surface-lane attempt: profile={profile_text}; declared={} compiled={matched} [{lane_text}] {}",
                resources.len(),
                details.join(", ")
            ),
        );
    }

    unsafe fn read_resource_manager(bridge: &ResolvedResourceBridge) -> Result<*mut c_void, String> {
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

    /// Preserve the owned database reference if native removal is not confirmed.
    ///
    /// SAFETY: `p_rm` is the verified live manager and `db_ptr` is an owned active mount.
    unsafe fn unregister_and_release_db(
        bridge: &ResolvedResourceBridge,
        p_rm: *mut c_void,
        db_ptr: usize,
    ) -> Result<(), String> {
        if db_ptr == 0 || !is_readable(db_ptr, 8) {
            return Err("Resource database pointer unreadable".into());
        }
        type FnRegisterDatabase = unsafe extern "thiscall" fn(*mut c_void, u8, *mut c_void, i32) -> u8;
        type FnDbClose = unsafe extern "thiscall" fn(*mut c_void);
        type FnIObjectRelease = unsafe extern "thiscall" fn(*mut c_void) -> i32;

        // SAFETY: Verified `register_database` signature and vtable slots of `DatabasePackedFile`.
        unsafe {
            let reg_db: FnRegisterDatabase = transmute(bridge.register_database);
            // A zero result is ambiguous: the game may have removed the entry
            // before the database callback returned failure. Retain our reference in that case.
            if reg_db(p_rm, 0, db_ptr as *mut c_void, 0) == 0 {
                return Err("RegisterDatabase(false) returned zero".into());
            }

            let vtbl = *(db_ptr as *const usize);
            let close_ptr = *(vtbl.wrapping_add(0x1C) as *const usize);
            if is_readable(close_ptr, 4) {
                let close_fn: FnDbClose = transmute(close_ptr);
                close_fn(db_ptr as *mut c_void);
            }

            let obj_ptr = (db_ptr + 4) as *mut c_void;
            let obj_vtbl = *((db_ptr + 4) as *const usize);
            let release_ptr = *(obj_vtbl.wrapping_add(0x04) as *const usize);
            if is_readable(release_ptr, 4) {
                let release_fn: FnIObjectRelease = transmute(release_ptr);
                let _ = release_fn(obj_ptr);
            }
        }
        Ok(())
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
        let profile = crate::region_engine::global_region_registry().active_profile();
        #[cfg(feature = "surface-lane-probe")]
        probe_surface_lane(resources, profile.as_ref());
        let fp = compute_resources_fingerprint(resources, profile.as_ref());
        let mut guard = MOUNTED_STATE.lock();
        match guard.as_ref() {
            Some(MountedDbState::Uncertain { .. }) => {
                return Err("Previous resource database removal is indeterminate; restart required".into());
            }
            Some(MountedDbState::Active { fingerprint, .. }) if *fingerprint == fp => return Ok(None),
            _ => {}
        }

        // Validate and build the replacement before disturbing the mounted database.
        let dbpf_bytes = if resources.is_empty() {
            None
        } else {
            Some(build_in_memory_dbpf_bytes_for_profile(resources, profile.as_ref())?)
        };

        // SAFETY: Validated `IResourceManager` global pointer and `RegisterDatabase` vtable slot.
        let p_rm = unsafe { read_resource_manager(&bridge)? };

        let had_overlay = matches!(guard.as_ref(), Some(MountedDbState::Active { db_ptr, .. }) if *db_ptr != 0);
        let removal = retire_mount(&mut guard, |db_ptr| {
            // SAFETY: The database pointer belongs to the current mount and the manager was verified.
            unsafe { unregister_and_release_db(&bridge, p_rm, db_ptr) }
        });
        if let Err(error) = removal {
            crate::engine_observations::push(EngineEventPayload::ResourceOverlayUncertain {
                operation: ResourceOverlayOperation::Unregister,
            });
            return Err(error);
        }
        if had_overlay {
            crate::engine_observations::push(
                EngineEventPayload::ResourceOverlayUnmounted,
            );
        }

        let Some(dbpf_bytes) = dbpf_bytes else {
            *guard = Some(MountedDbState::Active {
                db_ptr: 0,
                fingerprint: fp,
            });
            return Ok(Some(0));
        };

        let stream_ptr = InMemoryIStream::new_raw(dbpf_bytes);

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

        // SAFETY: All entry addresses and signatures verified in `initialize_resource_bridge`.
        unsafe {
            let game_alloc: FnGameAlloc = transmute(bridge.game_alloc);
            let db_mem = game_alloc(DBPF_OBJECT_SIZE, 0, 0, 0, 0, 0);
            if db_mem.is_null() {
                let _ = istream_release(stream_ptr);
                return Err("GameAlloc(0x378) returned null".into());
            }

            let db_ctor: FnDbpfCtor = transmute(bridge.dbpf_ctor);
            let p_db = db_ctor(db_mem, null(), null_mut());
            let db_addr = p_db as usize;

            let obj_ptr = (db_addr + 4) as *mut c_void;
            let obj_vtbl = *((db_addr + 4) as *const usize);
            let add_ref: FnIObjectAddRef = transmute(*(obj_vtbl as *const usize));
            let release: FnIObjectRelease = transmute(*(obj_vtbl.wrapping_add(0x04) as *const usize));
            let _ = add_ref(obj_ptr);

            let vtbl = *(db_addr as *const usize);
            let db_init: FnDbInit = transmute(*(vtbl.wrapping_add(0x04) as *const usize));
            let _ = db_init(p_db);

            let wide_uri: Vec<u16> = "simoder://raw-resources"
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let set_loc: FnDbSetLocation = transmute(*(vtbl.wrapping_add(0x2C) as *const usize));
            let _ = set_loc(p_db, wide_uri.as_ptr());

            let set_stream: FnDbSetStream = transmute(bridge.dbpf_set_stream);
            let _ = set_stream(p_db, stream_ptr);

            let db_open: FnDbOpen = transmute(bridge.dbpf_open);
            if db_open(p_db, 1, 3, 0) == 0 {
                let _ = istream_release(stream_ptr);
                let _ = release(obj_ptr);
                return Err("DatabasePackedFile::Open(1, 3, false) failed on in-memory DBPF".into());
            }

            let reg_db: FnRegisterDatabase = transmute(bridge.register_database);
            if reg_db(p_rm, 1, p_db, SIMODER_DATABASE_PRIORITY) == 0 {
                /* @summary Retain the database when failed registration leaves its ownership uncertain. */
                let _ = istream_release(stream_ptr);
                *guard = Some(MountedDbState::Uncertain { db_ptr: db_addr });
                crate::engine_observations::push(EngineEventPayload::ResourceOverlayUncertain {
                    operation: ResourceOverlayOperation::Register,
                });
                return Err("IResourceManager::RegisterDatabase returned false; resource state is indeterminate and requires restart".into());
            }

            // `DatabasePackedFile` owns its own ref to `stream_ptr` via `SetStream`; drop ours.
            let _ = istream_release(stream_ptr);

            let resource_count = resources.len();
            *guard = Some(MountedDbState::Active {
                db_ptr: db_addr,
                fingerprint: fp,
            });
            crate::engine_observations::push(
                EngineEventPayload::ResourceOverlayMounted,
            );
            Ok(Some(resource_count))
        }
    }

    /// Unregister and release any active in-memory `DatabasePackedFile` on clean DLL shutdown.
    pub fn shutdown_in_memory_raw_resources() {
        let Some(bridge) = *RESOLVED_BRIDGE.lock() else {
            return;
        };
        // SAFETY: The pointer is used only after the manager's current vtable has been checked.
        let Ok(p_rm) = (unsafe { read_resource_manager(&bridge) }) else { return; };
        let mut state = MOUNTED_STATE.lock();
        let _ = retire_mount(&mut state, |db_ptr| {
            // SAFETY: Only the tracked active mount is passed to the verified manager.
            unsafe { unregister_and_release_db(&bridge, p_rm, db_ptr) }
        });
    }
}

#[cfg(not(all(windows, target_pointer_width = "32", not(test))))]
mod native {
    use simoder_mods::ActiveRawResource;

    pub fn initialize_resource_bridge(_verified_retail_file: bool) -> Result<(), String> {
        Err("Resource bridge requires 32-bit Windows retail SimCity.exe".into())
    }

    pub fn is_resource_bridge_ready() -> bool {
        false
    }

    pub fn sync_in_memory_raw_resources(
        _resources: &[ActiveRawResource],
    ) -> Result<Option<usize>, String> {
        Err("Resource bridge requires 32-bit Windows retail SimCity.exe".into())
    }

    pub fn shutdown_in_memory_raw_resources() {}
}

pub use native::{
    initialize_resource_bridge, is_resource_bridge_ready, shutdown_in_memory_raw_resources,
    sync_in_memory_raw_resources,
};
