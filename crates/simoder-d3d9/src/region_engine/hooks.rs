//! Process-lifetime x86 detours and trampolines for per-`environment` region expansion.
//!
//! Every executable trampoline allocated here lives for the lifetime of the host process
//! (never freed with `VirtualFree` while reachable), adheres to W^X (`PAGE_READWRITE`
//! during emission, `PAGE_EXECUTE_READ` before patching `.text`), serializes `VirtualProtect`
//! via [`crate::win32_pointer_slot::with_slot_protection`], and fast-paths directly to the
//! original retail code whenever [`super::global_region_registry`] reports vanilla `2048 m`.
//!
//! # Installed surface
//!
//! The installer writes exactly these 26 bootstrap patches, and
//! [`RegionEngineHooks::installed`] is accumulated from the patches that actually
//! succeed, so the loader report cannot drift from this list:
//!
//! - nine detours that own process state: `cZoningGrid::Init` / `cZoningGrid::Shutdown`
//!   (RAII external chunk buffer), the `cTerrainGfx` `flatScale` / `maxScale` setters, and the
//!   five `cZoningGrid` inner consumers;
//! - five `imm32` operand redirects: shader slot `730`, the camera glide constraint, the
//!   `cTerrainGfx` terrain height-cell unit (pinned to the retail F0 tile extent, see below) and
//!   the two `SetupOrthoViewForControlMap` extent readers [`RegionSeam::ControlExtentX`] /
//!   [`RegionSeam::ControlExtentY`] (redirected to the process-owned `side_meters` word);
//! - twelve mid-function stubs: the `cEcoGame` grid pair and `PlayArea` mirror, the `cTerrainGfx`
//!   physics face, the `BuildMapBlockingGeometry` `f0` stride, the two terrain `MapBounds`
//!   property-pair readers, the four `cTerrainPage::StampTheMaps` write-back sites (half extent,
//!   ortho align X/Y and the source-width bound), `CreatePixelShaderCache` (the `4 km`..`32 km`
//!   `ps_3_0` substitution) and its vertex sibling `CreateVertexShaderCache` (the `vs_3_0`
//!   control-map scale; see [`super::shader_constants`]);
//! - **no data cells**: the retail environment cells `[0x00D23738] = 2048.0f`,
//!   `[0x00D037FC] = 1024.0f` and `[0x00D229EC] = -1024.0f` are never written.
//!
//! The retail cell triple is the fixed `2048 m` terrain-page lattice (page unit / half extent /
//! page-frame minimum), not a city dimension: the page frame builder, page vertex builder and
//! per-page corner tests derive every page AABB and quad from it, so scaling it made every page
//! `side_meters / 2048` times too large and the close-zoom per-page path dropped tiles. The city
//! width reaches only the control-map ortho readers above and the gated `StampTheMaps` write-back
//! stubs, which read the profile scalars; see [`super::terrain_page`].
//!
//! The height-cell unit is pinned because the `cTerrainGfx` sampler walks a fixed `256 × 256` L16
//! F0 tile with a hard-coded `1 / 2048` lattice: the city's `side_meters` would make the computed
//! word index leave the tile. The redirect reads a process-owned `2048.0f`
//! ([`crate::region_engine::TERRAIN_HEIGHT_CELL_EXTENT`]), which is the retail value in every
//! vanilla or region-map context, so the retail path keeps its exact behaviour.
//!
//! # Verified but not patched
//!
//! The other 7 of the 32 [`RegionSeam`] entries are resolved and prefix-checked only. They are
//! inventory and verification anchors, not silent no-ops: `TerrainSlot658` (a constant-buffer
//! slot id, not a dimension), `UpdatePhysicsMap`, `TerrainGfxFillFromProps`, `CollisionAddTerrain`,
//! `ZoningGameInitCall`, `CombineEcomapsForActiveLayer` and `StampTheMaps` `StampPageUnit` (the
//! destination page rect is the fixed `2048 m` lattice, so the site must always execute the retail
//! `mulss xmm2, [0xD23738]`; the ghost diagnosis in `.analysis/ghost-roadbed.md` shows the city-side
//! substitution squeezed the city surface into a page). See `docs/architecture/region-engine.md`
//! for the split.

use std::cell::UnsafeCell;
use std::ffi::c_void;
use std::ptr::{copy_nonoverlapping, write_unaligned};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use parking_lot::Mutex;

use crate::hooks::seams::{RegionSeam, ResolvedRegionSeams};
#[cfg(feature = "engine-hook-probe")]
use crate::hooks::spec::{InstallKind, TargetProfile, TargetSpec, resolve_target};
use super::shader_constants::{
    MAX_COMPILED_PROGRAM_BYTES, MAX_PROGRAM_NAME_BYTES, PS30_END_TOKEN, ProgramFamily,
    ProgramRewrite, RETAIL_CLIP_HALF_EXTENT, RETAIL_UV_SCALE, RewriteError, ShaderConstantPlan,
    decode_program_name, is_program_version_token, program_family, ps30_token_len,
    rewrite_program_constants, vertex_program_family,
};
use super::shader_ps30::{
    COPY_CONTROL_MAP_FLOAT32_PS30, COPY_CONTROL_MAP_SHADER_NAME, is_copy_control_map_shader,
};
use super::terrain_page::terrain_height_cell_extent_va;
use super::stubs::{
    GateAddresses, MAP_BOUNDS_TERRAIN_BOUNDS_PAIR_OFFSET, MAP_BOUNDS_TERRAIN_BOUNDS_STOLEN_LEN,
    MAP_BOUNDS_TERRAIN_MIP_PAIR_OFFSET, MAP_BOUNDS_TERRAIN_MIP_STOLEN_LEN, PIXEL_CREATE_WRAPPER_RVA,
    VERTEX_CREATE_WRAPPER_RVA, emit_create_shader_stub, emit_ecogame_bounds_stub,
    emit_ecogame_grid_stub, emit_f0_shift_stub, emit_map_bounds_terrain_bounds_stub,
    emit_map_bounds_terrain_mip_stub, emit_physics_face_stub, emit_stamp_align_stub,
    emit_stamp_half_stub, emit_stamp_width_stub, shader_cache_call_target,
};
#[cfg(feature = "engine-hook-probe")]
use super::stubs::{emit_caller_capture_stub, emit_read_failure_marker_stub};
use super::{ZONING_GRID_INNER_DISPATCH, global_region_registry, global_zoning_grid_manager};
#[cfg(feature = "zoning-grid-probe")]
use super::zoning_grid_probe::{self, Consumer};
use crate::win32_hook_util::{read_bytes_exact, snapshot_loaded_module};
#[cfg(feature = "zoning-grid-probe")]
use std::time::{Duration, Instant};
use crate::win32_memory::{PAGE_EXECUTE_READWRITE, PageProtectGuard};
use crate::win32_pointer_slot::with_slot_protection;

static INSTALL_MUTEX: Mutex<()> = Mutex::new(());
static HOOKS_INSTALLED: AtomicBool = AtomicBool::new(false);
/// `.text` detours, mid-function stubs and `imm32` operand patches written by the first successful
/// installation.
static INSTALLED_HOOK_COUNT: AtomicUsize = AtomicUsize::new(0);
static RESOLVED_SEAMS: OnceLock<ResolvedRegionSeams> = OnceLock::new();

/// Process-lifetime W^X trampoline batch builder (`PAGE_READWRITE` -> `PAGE_EXECUTE_READ`).
///
/// Shares the single owner in [`crate::win32_trampoline`] with the generic detour installer.
pub(crate) use crate::win32_trampoline::TrampolinePage;

/// Compute 32-bit x86 relative jump offset `dest - (site + 5)` using wrapping arithmetic.
#[inline]
fn rel32(site: u32, dest: usize) -> i32 {
    (dest as u32).wrapping_sub(site.wrapping_add(5)) as i32
}

/// Patch a 4-byte `imm32` operand at `imm_va` inside `.text`.
///
/// # Safety
///
/// `imm_va` must point to a verified 4-byte immediate/displacement operand in live `.text`.
unsafe fn patch_imm32(imm_va: u32, value: u32) -> Result<(), String> {
    with_slot_protection(|| {
        let ptr = imm_va as *mut u8;
        // SAFETY: Caller verified `imm_va` is a 4-byte operand in live `.text`.
        let _guard = unsafe { PageProtectGuard::enter(ptr.cast::<c_void>(), 4, PAGE_EXECUTE_READWRITE) }?;
        // SAFETY: Page is writable under `SLOT_PROTECTION` and restored by `PageProtectGuard::drop`.
        unsafe { write_unaligned(ptr.cast::<u32>(), value) };
        Ok(())
    })
}

/// Write a 5-byte relative `E9 rel32` jump at `site` targeting `dest`, padding `5..stolen_len`
/// with `NOP`s.
///
/// # Safety
///
/// `site` must point to at least `stolen_len` (>= 5) complete instructions in live `.text`.
///
/// The write is not atomic: a game thread executing inside `[site, site + stolen_len)` while the
/// bytes change could fetch a torn instruction. The installer runs lazily from
/// `Direct3DCreate9`/`Direct3DCreate9Ex` on an already-live game thread, so the precondition is
/// that the game has not yet reached the patched terrain/zoning code paths (no city loaded)
/// rather than that no game thread exists. That assumption needs runtime validation.
unsafe fn write_detour_jump(site: u32, stolen_len: usize, dest: usize) -> Result<(), String> {
    if stolen_len < 5 {
        return Err("detour requires at least 5 stolen bytes".into());
    }
    let disp = rel32(site, dest);
    with_slot_protection(|| {
        let site_ptr = site as *mut u8;
        // SAFETY: `site` is verified live `.text` covering `stolen_len` complete instructions.
        let _guard = unsafe {
            PageProtectGuard::enter(
                site_ptr.cast::<c_void>(),
                stolen_len,
                PAGE_EXECUTE_READWRITE,
            )
        }?;
        // SAFETY: Page is writable under `SLOT_PROTECTION` and restored by `PageProtectGuard::drop`.
        unsafe {
            *site_ptr = 0xE9;
            write_unaligned(site_ptr.add(1).cast::<i32>(), disp);
            for i in 5..stolen_len {
                *site_ptr.add(i) = 0x90;
            }
        }
        Ok(())
    })
}

/// Prepare a trampoline in `page` without yet patching `.text`, so `ORIG_*` can be stored
/// before any game thread can enter the detour.
///
/// # Safety
///
/// `site` must point to `stolen_len` (>= 5) complete position-independent bytes in `.text`.
unsafe fn prepare_trampoline(
    page: &mut TrampolinePage,
    site: u32,
    stolen_len: usize,
) -> Result<usize, String> {
    let trampoline = page.alloc_slice(stolen_len + 5)?;
    let jmp_back_from = (trampoline as usize + stolen_len) as u32;
    let jmp_back_target = (site as usize) + stolen_len;
    let rel_back = rel32(jmp_back_from, jmp_back_target);
    // SAFETY: `site` is verified live `.text`; `trampoline` has `stolen_len + 5` RW bytes.
    unsafe {
        copy_nonoverlapping(site as *const u8, trampoline, stolen_len);
        *trampoline.add(stolen_len) = 0xE9;
        write_unaligned(trampoline.add(stolen_len + 1).cast::<i32>(), rel_back);
    }
    Ok(trampoline as usize)
}

/// Prepare a mid-function stub in `page` and return its entry address.
fn prepare_mid_stub(
    page: &mut TrampolinePage,
    site: u32,
    stolen_len: usize,
    emit_body: impl FnOnce(&mut Vec<u8>),
) -> Result<usize, String> {
    let mut code = Vec::with_capacity(96);
    emit_body(&mut code);
    let total = code.len() + 5;
    let stub = page.alloc_slice(total)?;
    let jmp_from = (stub as usize + code.len()) as u32;
    let jmp_target = (site as usize) + stolen_len;
    let rel_back = rel32(jmp_from, jmp_target);
    // SAFETY: `stub` has `total` committed RW bytes in `TrampolinePage`.
    unsafe {
        copy_nonoverlapping(code.as_ptr(), stub, code.len());
        *stub.add(code.len()) = 0xE9;
        write_unaligned(stub.add(code.len() + 1).cast::<i32>(), rel_back);
    }
    Ok(stub as usize)
}

type ZoningGridInitFn = unsafe extern "thiscall" fn(usize, f32, f32, f32, f32, f32) -> usize;
type ZoningGridShutdownFn = unsafe extern "thiscall" fn(usize);
type TerrainScaleSetterFn = unsafe extern "thiscall" fn(usize, f32);
type ZoningGridRemoveParcelFn = unsafe extern "thiscall" fn(usize, usize);
type ZoningGridPointQueryFn = unsafe extern "thiscall" fn(usize, usize, usize, usize) -> usize;
type ZoningGridAddOrUpdateParcelFn = unsafe extern "thiscall" fn(usize, usize);
type ZoningGridPolyQueryFn = unsafe extern "thiscall" fn(usize, usize, usize, usize, usize) -> usize;
type ZoningGridParcelQueryFn = unsafe extern "thiscall" fn(usize, usize, usize, usize) -> usize;

static ORIG_ZONING_INIT: OnceLock<ZoningGridInitFn> = OnceLock::new();
static ORIG_ZONING_SHUTDOWN: OnceLock<ZoningGridShutdownFn> = OnceLock::new();
static ORIG_ZONING_REMOVE_PARCEL: OnceLock<ZoningGridRemoveParcelFn> = OnceLock::new();
static ORIG_ZONING_POINT_QUERY: OnceLock<ZoningGridPointQueryFn> = OnceLock::new();
static ORIG_ZONING_ADD_OR_UPDATE: OnceLock<ZoningGridAddOrUpdateParcelFn> = OnceLock::new();
static ORIG_ZONING_POLY_QUERY: OnceLock<ZoningGridPolyQueryFn> = OnceLock::new();
static ORIG_ZONING_PARCEL_QUERY: OnceLock<ZoningGridParcelQueryFn> = OnceLock::new();
static ORIG_TERRAIN_SCALE: OnceLock<TerrainScaleSetterFn> = OnceLock::new();
static ORIG_TERRAIN_MAX_SCALE: OnceLock<TerrainScaleSetterFn> = OnceLock::new();

#[cfg(feature = "engine-hook-probe")]
type EcoGameReadFn = unsafe extern "thiscall" fn(usize, usize, usize, usize, usize, usize) -> u8;
#[cfg(feature = "engine-hook-probe")]
type EcoMapCountCheckFn = unsafe extern "thiscall" fn(usize, usize, usize, usize) -> u8;
#[cfg(feature = "engine-hook-probe")]
static ORIG_ECO_GAME_READ: OnceLock<EcoGameReadFn> = OnceLock::new();
#[cfg(feature = "engine-hook-probe")]
static ORIG_ECO_MAP_COUNT_CHECK: OnceLock<EcoMapCountCheckFn> = OnceLock::new();

/// `engine-hook-probe` observer for `cEcoGame::Read` (`0x005ED820`).
///
/// Forwards the exact `thiscall` (five stack words, `AL` result) to the verified trampoline and
/// logs one `REGION_ECO_READ` line after the retail body returns. That is the moment the
/// `EcoGameBounds` write and the derived play-cell fields are already in place and the per-map
/// count checks inside `Read` have run.
///
/// # Safety
///
/// Only reachable through the emitted `E9` detour: `ECX = this` is a live `cEcoGame`, the five
/// stack words are the caller's untouched arguments, and the trampoline replays the verified
/// `sub esp,38Ch` prologue.
#[cfg(feature = "engine-hook-probe")]
unsafe extern "thiscall" fn hook_eco_game_read(
    this: usize,
    arg1: usize,
    arg2: usize,
    arg3: usize,
    arg4: usize,
    arg5: usize,
) -> u8 {
    use crate::region_engine::bounds_probe;
    use std::sync::atomic::Ordering;

    bounds_probe::READ_CALLS.fetch_add(1, Ordering::AcqRel);
    bounds_probe::FAILURE_SITE.store(0, Ordering::Release);
    let result = match ORIG_ECO_GAME_READ.get().copied() {
        // SAFETY: The trampoline and the five forwarded words reproduce the verified retail call.
        Some(original) => unsafe { original(this, arg1, arg2, arg3, arg4, arg5) },
        None => 0,
    };
    probe_eco_game_read(this, result);
    result
}

/// Read six `f32` values at `this + offset` through the bounded memory helper.
#[cfg(feature = "engine-hook-probe")]
fn read_six_floats(this: usize, offset: usize) -> Option<[f32; 6]> {
    let mut raw = [0u8; 24];
    if !read_bytes_exact(this + offset, &mut raw) {
        return None;
    }
    let mut values = [0f32; 6];
    for (index, value) in values.iter_mut().enumerate() {
        let base = index * 4;
        *value = f32::from_le_bytes([raw[base], raw[base + 1], raw[base + 2], raw[base + 3]]);
    }
    Some(values)
}

/// Log the post-`InitGame` `cEcoGame` PlayArea state and the `Read` result.
#[cfg(feature = "engine-hook-probe")]
fn probe_eco_game_read(this: usize, result: u8) {
    use crate::region_engine::bounds_probe::{self, EcoGameReadSample};
    use std::sync::atomic::Ordering;

    let mut grid_raw = [0u8; 8];
    let grid = read_bytes_exact(this + bounds_probe::MAP_BOUNDS_OFFSET, &mut grid_raw).then(|| {
        [
            i32::from_le_bytes([grid_raw[0], grid_raw[1], grid_raw[2], grid_raw[3]]),
            i32::from_le_bytes([grid_raw[4], grid_raw[5], grid_raw[6], grid_raw[7]]),
        ]
    });
    let sample = EcoGameReadSample {
        this_ptr: this,
        result,
        failure_site: bounds_probe::FAILURE_SITE.load(Ordering::Acquire),
        grid,
        play_area: read_six_floats(this, bounds_probe::PLAY_AREA_MIRROR_OFFSET),
        play_cell: read_six_floats(this, bounds_probe::PLAY_CELL_FIELDS_OFFSET),
    };
    crate::win32_loader::emit_log(
        simoder_core::LogLevel::Info,
        simoder_core::LogSourceType::Loader,
        "simoder.region.probe",
        &sample.record(),
    );
}

/// `engine-hook-probe` observer for the per-EcoMap serialized-cell-count check (`0x00618030`).
///
/// Forwards the exact `thiscall` (three stack words, `AL` result) to the verified trampoline and
/// logs the map object's expected `width x height` together with the check result.
///
/// # Safety
///
/// Only reachable through the emitted `E9` detour: `ECX = this` is the `cEcoMap` being read and the
/// trampoline replays the verified three-push prologue.
#[cfg(feature = "engine-hook-probe")]
unsafe extern "thiscall" fn hook_eco_map_count_check(
    this: usize,
    arg1: usize,
    arg2: usize,
    arg3: usize,
) -> u8 {
    let result = match ORIG_ECO_MAP_COUNT_CHECK.get().copied() {
        // SAFETY: The trampoline and the three forwarded words reproduce the verified retail call.
        Some(original) => unsafe { original(this, arg1, arg2, arg3) },
        None => 0,
    };
    probe_eco_map_count_check(this, result);
    result
}

/// Log the per-map expected dimensions and the serialized-cell-count check result.
#[cfg(feature = "engine-hook-probe")]
fn probe_eco_map_count_check(this: usize, result: u8) {
    use crate::region_engine::bounds_probe::EcoMapCheckSample;

    let read_i32 = |offset: usize| -> Option<i32> {
        let mut raw = [0u8; 4];
        read_bytes_exact(this + offset, &mut raw)
            .then(|| i32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]))
    };
    let sample = EcoMapCheckSample {
        this_ptr: this,
        width: read_i32(8),
        height: read_i32(0x0C),
        result,
    };
    crate::win32_loader::emit_log(
        simoder_core::LogLevel::Info,
        simoder_core::LogSourceType::Loader,
        "simoder.region.probe",
        &sample.record(),
    );
}

// ---------------------------------------------------------------------------------------------
// Load-result and terrain-stage observers (`engine-hook-probe` only).
//
// Each entry detour is installed through a caller-capture stub, so the observer can log the
// retail return address (`caller_rva = caller_va - image_base`) of the code that reached it.
// ---------------------------------------------------------------------------------------------

#[cfg(feature = "engine-hook-probe")]
type SendRegionLoadResultFn = unsafe extern "stdcall" fn(u32) -> u32;
#[cfg(feature = "engine-hook-probe")]
type EndRegionLoadFn = unsafe extern "thiscall" fn(usize, u32, u32) -> u32;
#[cfg(feature = "engine-hook-probe")]
type MapBoundsPropertyFn = unsafe extern "cdecl" fn(usize, u32, usize, usize) -> u8;
#[cfg(feature = "engine-hook-probe")]
type TerrainBoundsStageFn = unsafe extern "thiscall" fn(usize, usize, usize, usize) -> u32;
#[cfg(feature = "engine-hook-probe")]
type TerrainMapBuildFn = unsafe extern "thiscall" fn(usize, u32, u32, u32, u32) -> u32;
#[cfg(feature = "engine-hook-probe")]
type ReadBe32Fn = unsafe extern "cdecl" fn(usize, usize, u32) -> u8;
#[cfg(feature = "engine-hook-probe")]
type EcoGameInitFn = unsafe extern "thiscall" fn(usize, usize, usize, usize) -> u8;

#[cfg(feature = "engine-hook-probe")]
static ORIG_SEND_REGION_LOAD_RESULT: OnceLock<SendRegionLoadResultFn> = OnceLock::new();
#[cfg(feature = "engine-hook-probe")]
static ORIG_END_REGION_LOAD: OnceLock<EndRegionLoadFn> = OnceLock::new();
#[cfg(feature = "engine-hook-probe")]
static ORIG_MAP_BOUNDS_PROPERTY: OnceLock<MapBoundsPropertyFn> = OnceLock::new();
#[cfg(feature = "engine-hook-probe")]
static ORIG_TERRAIN_BOUNDS_STAGE: OnceLock<TerrainBoundsStageFn> = OnceLock::new();
#[cfg(feature = "engine-hook-probe")]
static ORIG_TERRAIN_MAP_BUILD: OnceLock<TerrainMapBuildFn> = OnceLock::new();
#[cfg(feature = "engine-hook-probe")]
static ORIG_READ_BE32: OnceLock<ReadBe32Fn> = OnceLock::new();
#[cfg(feature = "engine-hook-probe")]
static ORIG_ECO_GAME_INIT: OnceLock<EcoGameInitFn> = OnceLock::new();

/// Read a little-endian `i32` through the bounded memory helper.
#[cfg(feature = "engine-hook-probe")]
fn read_i32_at(address: usize) -> Option<i32> {
    let mut raw = [0u8; 4];
    read_bytes_exact(address, &mut raw).then(|| i32::from_le_bytes(raw))
}

/// Read a little-endian `u32` through the bounded memory helper.
#[cfg(feature = "engine-hook-probe")]
fn read_u32_at(address: usize) -> Option<u32> {
    let mut raw = [0u8; 4];
    read_bytes_exact(address, &mut raw).then(|| u32::from_le_bytes(raw))
}

/// Log one probe record line.
#[cfg(feature = "engine-hook-probe")]
fn log_probe_record(record: &str) {
    crate::win32_loader::emit_log(
        simoder_core::LogLevel::Info,
        simoder_core::LogSourceType::Loader,
        "simoder.region.probe",
        record,
    );
}

/// `SC::cGameAppMode::SendRegionLoadResult` observer: logs the result code and caller.
///
/// # Safety
///
/// Only reachable through the caller-capture stub + `E9` detour: the verified `stdcall` argument
/// and return convention (`ret 4`) are preserved, and the trampoline replays the verified entry.
#[cfg(feature = "engine-hook-probe")]
unsafe extern "stdcall" fn hook_send_region_load_result(result: u32) -> u32 {
    use crate::region_engine::bounds_probe;
    use std::sync::atomic::Ordering;

    let caller_va = bounds_probe::SEND_RESULT_CALLER.load(Ordering::Acquire);
    let output = match ORIG_SEND_REGION_LOAD_RESULT.get().copied() {
        // SAFETY: The trampoline reproduces the verified retail entry for the forwarded argument.
        Some(original) => unsafe { original(result) },
        None => 0,
    };
    log_probe_record(
        &bounds_probe::LoadResultSample {
            caller_va,
            result,
        }
        .record(),
    );
    output
}

/// `SC::cGameAppMode::EndRegionLoad` observer: logs the caller, both arguments and post-return
/// state fields of `cGameAppMode`.
///
/// # Safety
///
/// Only reachable through the caller-capture stub + `E9` detour: the verified `thiscall` receiver,
/// two stack arguments and `ret 8` convention are preserved, and the trampoline replays the entry.
#[cfg(feature = "engine-hook-probe")]
unsafe extern "thiscall" fn hook_end_region_load(this: usize, result: u32, flag: u32) -> u32 {
    use crate::region_engine::bounds_probe;
    use std::sync::atomic::Ordering;

    let caller_va = bounds_probe::END_LOAD_CALLER.load(Ordering::Acquire);
    let output = match ORIG_END_REGION_LOAD.get().copied() {
        // SAFETY: The trampoline reproduces the verified retail entry for the forwarded arguments.
        Some(original) => unsafe { original(this, result, flag) },
        None => 0,
    };
    let state = read_u32_at(this + 0x17C)
        .zip(read_u32_at(this + 0x180))
        .zip(read_u32_at(this + 0x1EC))
        .map(|((pending, code), loading)| [pending, code, loading]);
    log_probe_record(
        &bounds_probe::EndRegionLoadSample {
            caller_va,
            this_ptr: this,
            result,
            flag,
            state,
        }
        .record(),
    );
    output
}

/// `MapBounds` property-array observer: logs the script property values terrain code still reads.
///
/// # Safety
///
/// Only reachable through the caller-capture stub + `E9` detour: the verified `cdecl` layout (four
/// stack arguments, caller cleanup, `AL` result) is preserved, and the trampoline replays the
/// verified entry. The two out-parameters are only ever dereferenced through `read_*_at`.
#[cfg(feature = "engine-hook-probe")]
unsafe extern "cdecl" fn hook_map_bounds_property(
    manager: usize,
    property_id: u32,
    out_count: usize,
    out_data: usize,
) -> u8 {
    use crate::region_engine::bounds_probe;
    use std::sync::atomic::Ordering;

    let caller_va = bounds_probe::MAP_BOUNDS_CALLER.load(Ordering::Acquire);
    let result = match ORIG_MAP_BOUNDS_PROPERTY.get().copied() {
        // SAFETY: The trampoline reproduces the verified retail entry for the forwarded arguments.
        Some(original) => unsafe { original(manager, property_id, out_count, out_data) },
        None => 0,
    };
    if property_id == bounds_probe::MAP_BOUNDS_PROPERTY_ID {
        let count = read_i32_at(out_count);
        let values = read_u32_at(out_data)
            .and_then(|data| {
                read_i32_at(data as usize).zip(read_i32_at(data as usize + 4))
            })
            .map(|(x, y)| [x, y]);
        log_probe_record(
            &bounds_probe::MapBoundsReadSample {
                caller_va,
                count,
                values,
                ok: result != 0,
            }
            .record(),
        );
    }
    result
}

/// Terrain bounds stage observer: logs the caller, `this` and the three forwarded arguments.
///
/// # Safety
///
/// Only reachable through the caller-capture stub + `E9` detour: the verified `thiscall` receiver,
/// three stack arguments and `ret 12` convention are preserved.
#[cfg(feature = "engine-hook-probe")]
unsafe extern "thiscall" fn hook_terrain_bounds_stage(
    this: usize,
    arg1: usize,
    arg2: usize,
    arg3: usize,
) -> u32 {
    use crate::region_engine::bounds_probe;
    use std::sync::atomic::Ordering;

    let caller_va = bounds_probe::TERRAIN_STAGE_CALLER.load(Ordering::Acquire);
    log_probe_record(
        &bounds_probe::TerrainStageSample {
            caller_va,
            this_ptr: this,
            args: [arg1, arg2, arg3],
        }
        .record(),
    );
    match ORIG_TERRAIN_BOUNDS_STAGE.get().copied() {
        // SAFETY: The trampoline reproduces the verified retail entry for the forwarded arguments.
        Some(original) => unsafe { original(this, arg1, arg2, arg3) },
        None => 0,
    }
}

/// Terrain map builder observer: logs the mip-size stage's computed map dimensions.
///
/// # Safety
///
/// Only reachable through the caller-capture stub + `E9` detour: the verified `thiscall` receiver,
/// four stack arguments and `ret 16` convention are preserved.
#[cfg(feature = "engine-hook-probe")]
unsafe extern "thiscall" fn hook_terrain_map_build(
    this: usize,
    width: u32,
    height: u32,
    count: u32,
    mip_count: u32,
) -> u32 {
    use crate::region_engine::bounds_probe;
    use std::sync::atomic::Ordering;

    let caller_va = bounds_probe::TERRAIN_MAP_CALLER.load(Ordering::Acquire);
    let output = match ORIG_TERRAIN_MAP_BUILD.get().copied() {
        // SAFETY: The trampoline reproduces the verified retail entry for the forwarded arguments.
        Some(original) => unsafe { original(this, width, height, count, mip_count) },
        None => 0,
    };
    let dims = read_i32_at(this + 0x10)
        .zip(read_i32_at(this + 0x14))
        .zip(read_i32_at(this + 0x18))
        .zip(read_i32_at(this + 0x1C))
        .map(|(((a, b), c), d)| [a, b, c, d]);
    log_probe_record(
        &bounds_probe::TerrainMapSample {
            caller_va,
            this_ptr: this,
            args: [width, height, count, mip_count],
            dims,
        }
        .record(),
    );
    output
}

/// Big-endian stream reader observer: logs the raw serialized EcoMap cell count that the per-map
/// check at `0x00618030` compares with `width * height`.
///
/// # Safety
///
/// Only reachable through the caller-capture stub + `E9` detour: the verified `cdecl` layout
/// (three stack arguments, caller cleanup, `AL` result) is preserved, and the trampoline replays
/// the verified entry. The out-parameter is only dereferenced through `read_u32_at`.
#[cfg(feature = "engine-hook-probe")]
unsafe extern "cdecl" fn hook_read_be32(stream: usize, out: usize, skip_swap: u32) -> u8 {
    use crate::region_engine::bounds_probe;
    use std::sync::atomic::Ordering;

    let caller_va = bounds_probe::READ_BE32_CALLER.load(Ordering::Acquire);
    let result = match ORIG_READ_BE32.get().copied() {
        // SAFETY: The trampoline reproduces the verified retail entry for the forwarded arguments.
        Some(original) => unsafe { original(stream, out, skip_swap) },
        None => 0,
    };
    let caller_rva = caller_va.wrapping_sub(bounds_probe::image_base());
    let (header_start, header_end) = bounds_probe::ECO_GAME_HEADER_READ_RANGE;
    if (header_start..=header_end).contains(&caller_rva) {
        log_probe_record(
            &bounds_probe::EcoStreamHeaderSample {
                caller_va,
                value: read_u32_at(out),
                ok: result != 0,
            }
            .record(),
        );
    }
    if caller_rva == bounds_probe::MAP_COUNT_READ_CALLER_RVA {
        log_probe_record(
            &bounds_probe::MapCountReadSample {
                caller_va,
                count: read_u32_at(out),
                ok: result != 0,
            }
            .record(),
        );
    }
    result
}

/// `cEcoGame::InitGame` observer: logs the caller, instance and three factory arguments.
///
/// # Safety
///
/// Only reachable through the caller-capture stub + `E9` detour: the verified `thiscall` receiver,
/// three stack arguments and `ret 0Ch` convention are preserved, and the trampoline replays the
/// verified entry.
#[cfg(feature = "engine-hook-probe")]
unsafe extern "thiscall" fn hook_eco_game_init(
    this: usize,
    arg1: usize,
    arg2: usize,
    arg3: usize,
) -> u8 {
    use crate::region_engine::bounds_probe;
    use std::sync::atomic::Ordering;

    let caller_va = bounds_probe::INIT_CALLER.load(Ordering::Acquire);
    let result = match ORIG_ECO_GAME_INIT.get().copied() {
        // SAFETY: The trampoline reproduces the verified retail entry for the forwarded arguments.
        Some(original) => unsafe { original(this, arg1, arg2, arg3) },
        None => 0,
    };
    let fields = read_u32_at(this + 0x10)
        .zip(read_u32_at(this + 0x14))
        .zip(read_u32_at(this + 0x404))
        .zip(read_u32_at(this + 0x3D4))
        .zip(read_u32_at(this + 0x544))
        .map(|((((scripts, at14), at404), at3d4), at544)| [scripts, at14, at404, at3d4, at544]);
    log_probe_record(
        &bounds_probe::EcoGameInitSample {
            caller_va,
            this_ptr: this,
            args: [arg1, arg2, arg3],
            fields,
        }
        .record(),
    );
    result
}

/// `cZoningGrid::Init` detour: bind or drop the RAII external chunk buffer for `this`.
///
/// Retail `Init` keeps the stock inline `49 × 36` byte chunk array at `[this + 0x00]` (the array
/// base is `0x00`; `+0x14` is the element vector `begin` inside each chunk), so the external buffer
/// is **provisioned here and consumed only after [`ZONING_GRID_INNER_DISPATCH`] becomes `true`**. `RemoveParcel`, `PointQuery`, `PolyQuery`, `AddOrUpdateParcel`, and
/// `ParcelQuery` still run their retail bodies over that inline array; how out-of-range
/// coordinates are folded into its 49 slots is not traced, which is why their dispatch stays
/// deferred instead of being re-derived.
///
/// # Safety
///
/// Only reachable through the emitted `E9` detour, which preserves the verified
/// `cZoningGrid::Init` `thiscall` layout: `ECX = this`, then five `f32` stack arguments in the
/// order declared here. `this` must be a live `cZoningGrid` instance.
unsafe extern "thiscall" fn hook_zoning_grid_init(
    this: usize,
    min_x: f32,
    min_z: f32,
    max_x: f32,
    max_z: f32,
    chunk_size: f32,
) -> usize {
    if let Some(profile) = global_region_registry().active_profile() {
        let _ = global_zoning_grid_manager().allocate_for_grid(this, min_x, min_z, &profile);
        #[cfg(feature = "zoning-grid-probe")]
        if let Some((grid_side, chunk_count, byte_size)) =
            global_zoning_grid_manager().with_grid(this, |grid| {
                (grid.grid_side(), grid.chunk_count(), grid.byte_size())
            })
        {
            crate::win32_loader::emit_log(
                simoder_core::LogLevel::Info,
                simoder_core::LogSourceType::Loader,
                "simoder.region",
                &format!(
                    "ZONING_GRID_PROBE init this=0x{this:08X} gridSide={grid_side} chunks={chunk_count} bytes={byte_size}"
                ),
            );
        }
    } else {
        let _ = global_zoning_grid_manager().release_grid(this);
    }
    #[cfg(feature = "engine-hook-probe")]
    {
        // Nothing is logged here: the retail body has not filled the layout fields yet, and the first
        // probe run reported a garbage `origin` for exactly this reason.
    }
    let Some(orig) = ORIG_ZONING_INIT.get().copied() else {
        return this;
    };
    // SAFETY: Forwards exact `thiscall` arguments to the verified `cZoningGrid::Init` trampoline.
    let result = unsafe { orig(this, min_x, min_z, max_x, max_z, chunk_size) };
    #[cfg(feature = "engine-hook-probe")]
    probe_zoning_layout(this, min_x, min_z, max_x, max_z, chunk_size);
    result
}

/// Log the retail `cZoningGrid` layout fields and the arguments `Init` received.
///
/// Read-only observation for stage 2 of `MiamiCenter/Simoder#41`: the raster step, the grid origin and
/// the two float constants the retail body scales with are the three facts the analysis image cannot
/// supply (it keeps only executable sections). Every read is bounded through `read_bytes_exact`, and a
/// failed read yields `NaN` rather than a guess.
#[cfg(feature = "engine-hook-probe")]
fn probe_zoning_layout(
    this: usize,
    min_x: f32,
    min_z: f32,
    max_x: f32,
    max_z: f32,
    chunk_size: f32,
) {
    use crate::region_engine::zoning_probe::ZoningLayoutSample;

    fn f32_at(addr: usize) -> f32 {
        let mut raw = [0u8; 4];
        if read_bytes_exact(addr, &mut raw) {
            f32::from_le_bytes(raw)
        } else {
            f32::NAN
        }
    }

    let sample = ZoningLayoutSample {
        this_ptr: this,
        origin_x: f32_at(this + 0x708),
        origin_z: f32_at(this + 0x70C),
        step: f32_at(this + 0x718),
        scale_numerator: f32_at(0x00D8_4CDC),
        subcell_scale: f32_at(0x00D0_41F8),
    };
    crate::win32_loader::emit_log(
        simoder_core::LogLevel::Info,
        simoder_core::LogSourceType::Loader,
        "simoder.region",
        &sample.record(),
    );
    crate::win32_loader::emit_log(
        simoder_core::LogLevel::Info,
        simoder_core::LogSourceType::Loader,
        "simoder.region",
        &format!(
            "REGION_GRID_ARGS this=0x{this:08X} min=({min_x:.3},{min_z:.3}) max=({max_x:.3},{max_z:.3}) chunk_arg={chunk_size:.3}"
        ),
    );
    // First slot of the inline 49 × 36 byte array: its words show how the retail body links a chunk,
    // which is the ABI stage 2 has to reproduce.
    let mut slot0 = [0u8; 36];
    let slot_hex = if read_bytes_exact(this + 0x14, &mut slot0) {
        slot0.iter().map(|byte| format!("{byte:02X}")).collect::<String>()
    } else {
        "unreadable".to_string()
    };
    crate::win32_loader::emit_log(
        simoder_core::LogLevel::Info,
        simoder_core::LogSourceType::Loader,
        "simoder.region",
        &format!("REGION_GRID_SLOT0 this=0x{this:08X} bytes={slot_hex}"),
    );
}

/// `cZoningGrid::Shutdown` detour: deterministically release the external chunk buffer for `this`.
///
/// # Safety
///
/// Only reachable through the emitted `E9` detour with `ECX = this`, a live `cZoningGrid`
/// instance whose external buffer (if any) belongs to [`global_zoning_grid_manager`].
unsafe extern "thiscall" fn hook_zoning_grid_shutdown(this: usize) {
    let _ = global_zoning_grid_manager().release_grid(this);
    if let Some(orig) = ORIG_ZONING_SHUTDOWN.get().copied() {
        // SAFETY: Forwards `ECX` to the verified `cZoningGrid::Shutdown` trampoline.
        unsafe { orig(this) };
    }
}

/// Emit the accumulated [`zoning_grid_probe::Summary`] to the loader log at most once per second.
///
/// `zoning-grid-probe` only. The detours call this after they release the zoning-grid lock, so the
/// summary reads the atomics without holding the storage mutex.
#[cfg(feature = "zoning-grid-probe")]
fn emit_zoning_grid_probe_summary_if_due() {
    static LAST_EMIT: Mutex<Option<Instant>> = Mutex::new(None);
    let now = Instant::now();
    {
        let mut last_emit = LAST_EMIT.lock();
        if (*last_emit)
            .is_some_and(|previous| now.duration_since(previous) < Duration::from_millis(1000))
        {
            return;
        }
        *last_emit = Some(now);
    }
    let summary = zoning_grid_probe::snapshot();
    crate::win32_loader::emit_log(
        simoder_core::LogLevel::Info,
        simoder_core::LogSourceType::Loader,
        "simoder.region",
        &zoning_grid_probe::format_summary(&summary),
    );
}

/// Free the parcel's slot in the external chunk storage and clear its retail identity.
///
/// `mChunkId` / `mSlot` are full 32-bit `int32_t` at `cLotParcel + 0x44` / `+0x48`
/// (`RemoveParcel` @ `0x460535` / `0x46053D`), and `-1` marks an unused identity. A placed parcel
/// frees the element in its chunk store; an off-grid (oversized) parcel frees the unplaced store
/// (`RemoveParcel`'s `add ecx,6E4h` branch).
///
/// # Safety
///
/// `parcel` must be the live `cLotParcel` the retail caller passed to `RemoveParcel`.
unsafe fn remove_parcel_from_grid(grid: &mut super::ExternalZoningGrid, parcel: usize) {
    // SAFETY: The caller passes the live `cLotParcel`; both fields are `int32_t`.
    let (chunk_id, slot) = unsafe {
        (
            std::ptr::read_unaligned((parcel + 0x44) as *const i32),
            std::ptr::read_unaligned((parcel + 0x48) as *const i32),
        )
    };
    if slot >= 0 {
        if chunk_id >= 0 {
            if let Some(store) = grid.slot_store_mut(chunk_id as usize) {
                #[cfg(feature = "zoning-grid-probe")]
                {
                    if store.free(slot as u32) {
                        zoning_grid_probe::record_chunk(chunk_id as u32);
                        zoning_grid_probe::record_removal();
                    }
                }
                #[cfg(not(feature = "zoning-grid-probe"))]
                store.free(slot as u32);
            }
        } else {
            #[cfg(feature = "zoning-grid-probe")]
            {
                if grid.unplaced_slots_mut().free(slot as u32) {
                    zoning_grid_probe::record_removal();
                }
            }
            #[cfg(not(feature = "zoning-grid-probe"))]
            grid.unplaced_slots_mut().free(slot as u32);
        }
    }
    // SAFETY: The same live `cLotParcel`; writes back the two `int32_t` identity fields.
    unsafe {
        std::ptr::write_unaligned((parcel + 0x44) as *mut i32, -1);
        std::ptr::write_unaligned((parcel + 0x48) as *mut i32, -1);
    }
}

/// `cZoningGrid::RemoveParcel` detour: free the parcel in the external chunk storage.
///
/// Dispatches to the Rust store only when [`global_zoning_grid_manager`] owns an external grid for
/// `this`; otherwise the retail body runs unchanged (vanilla `2048 m` fast path).
///
/// # Safety
///
/// Only reachable through the emitted `E9` detour, which preserves the verified `RemoveParcel`
/// `thiscall` layout: `ECX = this`, then the `cLotParcel*` stack argument (`ret 4`).
unsafe extern "thiscall" fn hook_zoning_grid_remove_parcel(this: usize, parcel: usize) {
    let dispatched = global_zoning_grid_manager()
        .with_grid_mut(this, |grid| {
            // SAFETY: `parcel` is the caller's live `cLotParcel`.
            unsafe { remove_parcel_from_grid(grid, parcel) };
        })
        .is_some();
    #[cfg(feature = "zoning-grid-probe")]
    {
        zoning_grid_probe::record_call(Consumer::RemoveParcel, dispatched);
        emit_zoning_grid_probe_summary_if_due();
    }
    if dispatched {
        return;
    }
    let Some(orig) = ORIG_ZONING_REMOVE_PARCEL.get().copied() else {
        return;
    };
    // SAFETY: Forwards the exact `thiscall` arguments to the verified trampoline.
    unsafe { orig(this, parcel) };
}

/// Run the retail point query against the external chunk storage.
///
/// `point` is the caller's `Vec2` (two `f32`), `out` receives up to `max_results` `u32` parcel
/// keys, and the returned value is the collected count — the retail `PointQuery` shape
/// (`0x4605AC`..`0x4605C8` read the point; `0x4607B2` writes the keys).
///
/// # Safety
///
/// `point` must point to two live `f32`, and `out` to `max_results` writable `u32` slots.
unsafe fn point_query_grid(
    grid: &super::ExternalZoningGrid,
    point: usize,
    max_results: usize,
    out: usize,
) -> usize {
    // SAFETY: The caller passes the live `Vec2`.
    let (x, z) = unsafe {
        (
            std::ptr::read_unaligned(point as *const f32),
            std::ptr::read_unaligned((point + 4) as *const f32),
        )
    };
    let max = max_results.min(4096);
    let mut keys = Vec::with_capacity(max.min(256));
    let count = grid.point_query(x, z, &mut keys, max);
    for (index, key) in keys.iter().enumerate() {
        // SAFETY: `out` holds `max_results` writable slots and `index < count <= max`.
        unsafe {
            std::ptr::write_unaligned((out + index * 4) as *mut u32, *key);
        }
    }
    count
}

/// `cZoningGrid::PointQuery` detour: collect matching parcels from the external chunk storage.
///
/// Dispatches to the Rust storage only when [`global_zoning_grid_manager`] owns an external grid for
/// `this`; otherwise the retail body runs unchanged (vanilla `2048 m` fast path).
///
/// # Safety
///
/// Only reachable through the emitted `E9` detour with the verified `PointQuery` `thiscall` layout:
/// `ECX = this`, then `(const Vec2*, max_results, u32* out)` on the stack (`ret 12`).
unsafe extern "thiscall" fn hook_zoning_grid_point_query(
    this: usize,
    point: usize,
    max_results: usize,
    out: usize,
) -> usize {
    let dispatched = global_zoning_grid_manager().with_grid(this, |grid| {
        // SAFETY: `point` and `out` are the caller's live buffers.
        unsafe { point_query_grid(grid, point, max_results, out) }
    });
    #[cfg(feature = "zoning-grid-probe")]
    {
        zoning_grid_probe::record_call(Consumer::PointQuery, dispatched.is_some());
        emit_zoning_grid_probe_summary_if_due();
    }
    if let Some(count) = dispatched {
        return count;
    }
    let Some(orig) = ORIG_ZONING_POINT_QUERY.get().copied() else {
        return 0;
    };
    // SAFETY: Forwards the exact `thiscall` arguments to the verified trampoline.
    unsafe { orig(this, point, max_results, out) }
}

/// Resolve one of a parcel's corner indices through the retail container (`0x6DBFA0`).
///
/// The container (`[0xFE1400]`, returned by `0x6382E0`) bounds a dword index vector at `+0x98` /
/// `+0x9C` and addresses a `Vec2` table at `+0xA8` whose stride is three floats. An out-of-range or
/// non-positive entry yields `None`, matching the helper's early returns.
///
/// # Safety
///
/// `container` must be the live container from `[0xFE1400]`.
unsafe fn corner_point(container: usize, index: i32) -> Option<(f32, f32)> {
    if index < 0 || container == 0 {
        return None;
    }
    // SAFETY: The retail container holds live pointers at +0x98/+0x9C/+0xA8.
    let (begin, end, table) = unsafe {
        (
            std::ptr::read_unaligned((container + 0x98) as *const u32) as usize,
            std::ptr::read_unaligned((container + 0x9C) as *const u32) as usize,
            std::ptr::read_unaligned((container + 0xA8) as *const u32) as usize,
        )
    };
    let count = end.wrapping_sub(begin) / 4;
    if begin == 0 || table == 0 || index as usize >= count {
        return None;
    }
    // SAFETY: `index < count` and the index vector entries are `i32`.
    let entry = unsafe { std::ptr::read_unaligned((begin + index as usize * 4) as *const i32) };
    if entry <= 0 {
        return None;
    }
    let offset = index as usize * 12;
    // SAFETY: The `Vec2` table has at least `count` three-float entries.
    unsafe {
        Some((
            std::ptr::read_unaligned((table + offset) as *const f32),
            std::ptr::read_unaligned((table + offset + 4) as *const f32),
        ))
    }
}

/// Read one `f32` from the live game image.
///
/// # Safety
///
/// `addr` must be a readable four-byte location in the game process.
unsafe fn read_f32(addr: usize) -> f32 {
    // SAFETY: The caller guarantees `addr` is readable.
    unsafe { std::ptr::read_unaligned(addr as *const f32) }
}

/// Place or move `parcel` in the external chunk storage (`AddOrUpdateParcel`).
///
/// Resolves the parcel's four corner indices (`cLotParcel + 0x00..+0x0C`) through the retail
/// container, takes their AABB, drops the previous placement, and inserts the parcel key either in
/// the chunk that contains the AABB minimum or — when the span exceeds the grid cell size
/// (`[this + 0x718]`, the oversized branch at `0x462098`) — in the off-grid store. The parcel's
/// `mChunkId` / `mSlot` (`+0x44` / `+0x48`) are updated to match.
///
/// # Safety
///
/// `this` must be the live `cZoningGrid` and `parcel` the live `cLotParcel` the retail caller passed.
unsafe fn upsert_parcel_in_grid(grid: &mut super::ExternalZoningGrid, this: usize, parcel: usize) {
    // SAFETY: The retail global container getter `0x6382E0` reads `[0xFE1400]`.
    let container = unsafe { std::ptr::read_unaligned(0x00FE_1400usize as *const u32) as usize };
    let mut bounds: Option<(f32, f32, f32, f32)> = None;
    for corner in 0..4 {
        // SAFETY: The live parcel's four corner indices at +0x00..+0x0C.
        let index = unsafe { std::ptr::read_unaligned((parcel + corner * 4) as *const i32) };
        // SAFETY: The live container.
        let Some((x, z)) = (unsafe { corner_point(container, index) }) else {
            continue;
        };
        bounds = Some(match bounds {
            Some((min_x, min_z, max_x, max_z)) => {
                (min_x.min(x), min_z.min(z), max_x.max(x), max_z.max(z))
            }
            None => (x, z, x, z),
        });
    }
    let Some((min_x, min_z, max_x, max_z)) = bounds else {
        return;
    };
    // SAFETY: `this + 0x718` is the live grid cell size.
    let cell_size = unsafe { read_f32(this + 0x718) };
    // SAFETY: The live parcel; a previous placement is dropped before the new one.
    unsafe { remove_parcel_from_grid(grid, parcel) };
    // SAFETY: The live parcel key at +0x10.
    let key = unsafe { std::ptr::read_unaligned((parcel + 0x10) as *const u32) };
    let oversized =
        cell_size.is_finite() && cell_size > 0.0 && (max_x - min_x > cell_size || max_z - min_z > cell_size);
    let placement = if oversized {
        None
    } else {
        grid.insert_world(key, min_x, min_z)
    };
    // SAFETY: The live parcel's two 32-bit identity fields.
    unsafe {
        match placement {
            Some((chunk, slot)) => {
                std::ptr::write_unaligned((parcel + 0x44) as *mut i32, chunk as i32);
                std::ptr::write_unaligned((parcel + 0x48) as *mut i32, slot as i32);
                #[cfg(feature = "zoning-grid-probe")]
                {
                    zoning_grid_probe::record_chunk(chunk as u32);
                    zoning_grid_probe::record_insert();
                }
            }
            None => {
                let slot = grid.insert_unplaced(key);
                std::ptr::write_unaligned((parcel + 0x44) as *mut i32, -1);
                std::ptr::write_unaligned((parcel + 0x48) as *mut i32, slot as i32);
                #[cfg(feature = "zoning-grid-probe")]
                zoning_grid_probe::record_insert();
            }
        }
    }
}

/// `cZoningGrid::AddOrUpdateParcel` detour: place or move the parcel in the external storage.
///
/// Dispatches to the Rust storage only when [`global_zoning_grid_manager`] owns an external grid for
/// `this`; otherwise the retail body runs unchanged (vanilla `2048 m` fast path).
///
/// # Safety
///
/// Only reachable through the emitted `E9` detour with the verified `AddOrUpdateParcel` `thiscall`
/// layout: `ECX = this`, then the `cLotParcel*` stack argument (`ret 4`).
unsafe extern "thiscall" fn hook_zoning_grid_add_or_update_parcel(this: usize, parcel: usize) {
    let dispatched = global_zoning_grid_manager()
        .with_grid_mut(this, |grid| {
            // SAFETY: `parcel` is the caller's live `cLotParcel`.
            unsafe { upsert_parcel_in_grid(grid, this, parcel) };
        })
        .is_some();
    #[cfg(feature = "zoning-grid-probe")]
    {
        zoning_grid_probe::record_call(Consumer::AddOrUpdateParcel, dispatched);
        emit_zoning_grid_probe_summary_if_due();
    }
    if dispatched {
        return;
    }
    let Some(orig) = ORIG_ZONING_ADD_OR_UPDATE.get().copied() else {
        return;
    };
    // SAFETY: Forwards the exact `thiscall` arguments to the verified trampoline.
    unsafe { orig(this, parcel) };
}

/// Run the retail polygon query against the external chunk storage.
///
/// # Safety
///
/// `points` must address `count` live `Vec2` entries and `out` `max_results` writable `u32` slots.
unsafe fn poly_query_grid(
    grid: &super::ExternalZoningGrid,
    points: usize,
    count: usize,
    max_results: usize,
    out: usize,
) -> usize {
    let count = count.min(1024);
    if count == 0 || points == 0 {
        return 0;
    }
    let mut polygon = Vec::with_capacity(count);
    for index in 0..count {
        let base = points + index * 8;
        // SAFETY: The caller passes `count` live `Vec2` entries.
        polygon.push(unsafe {
            (
                std::ptr::read_unaligned(base as *const f32),
                std::ptr::read_unaligned((base + 4) as *const f32),
            )
        });
    }
    let max = max_results.min(4096);
    let mut keys = Vec::with_capacity(max.min(256));
    let collected = grid.poly_query(&polygon, &mut keys, max);
    for (index, key) in keys.iter().enumerate() {
        // SAFETY: `out` holds `max_results` writable slots and `index < collected <= max`.
        unsafe {
            std::ptr::write_unaligned((out + index * 4) as *mut u32, *key);
        }
    }
    collected
}

/// `cZoningGrid::PolyQuery` detour: collect the parcels the polygon overlaps.
///
/// Dispatches to the Rust storage only when [`global_zoning_grid_manager`] owns an external grid for
/// `this`; otherwise the retail body runs unchanged (vanilla `2048 m` fast path).
///
/// # Safety
///
/// Only reachable through the emitted `E9` detour with the verified `PolyQuery` `thiscall` layout:
/// `ECX = this`, then `(const Vec2*, count, max_results, u32* out)` on the stack (`ret 16`).
unsafe extern "thiscall" fn hook_zoning_grid_poly_query(
    this: usize,
    points: usize,
    count: usize,
    max_results: usize,
    out: usize,
) -> usize {
    let dispatched = global_zoning_grid_manager().with_grid(this, |grid| {
        // SAFETY: `points` and `out` are the caller's live buffers.
        unsafe { poly_query_grid(grid, points, count, max_results, out) }
    });
    #[cfg(feature = "zoning-grid-probe")]
    {
        zoning_grid_probe::record_call(Consumer::PolyQuery, dispatched.is_some());
        emit_zoning_grid_probe_summary_if_due();
    }
    if let Some(collected) = dispatched {
        return collected;
    }
    let Some(orig) = ORIG_ZONING_POLY_QUERY.get().copied() else {
        return 0;
    };
    // SAFETY: Forwards the exact `thiscall` arguments to the verified trampoline.
    unsafe { orig(this, points, count, max_results, out) }
}

/// Run the retail parcel query: ensure the parcel is placed, then query its own footprint.
///
/// # Safety
///
/// `this` must be the live `cZoningGrid`, `parcel` the live `cLotParcel` the caller passed, and
/// `out` `max_results` writable `u32` slots.
unsafe fn parcel_query_grid(
    grid: &mut super::ExternalZoningGrid,
    this: usize,
    parcel: usize,
    max_results: usize,
    out: usize,
) -> usize {
    // SAFETY: The live parcel's two 32-bit identity fields.
    let (chunk_id, slot) = unsafe {
        (
            std::ptr::read_unaligned((parcel + 0x44) as *const i32),
            std::ptr::read_unaligned((parcel + 0x48) as *const i32),
        )
    };
    if chunk_id < 0 && slot < 0 {
        // `ParcelQuery` places an unplaced parcel first (`call 0x461650` at `0x46211C`).
        // SAFETY: The live grid and parcel.
        unsafe { upsert_parcel_in_grid(grid, this, parcel) };
    }
    // SAFETY: The retail global container getter `0x6382E0` reads `[0xFE1400]`.
    let container = unsafe { std::ptr::read_unaligned(0x00FE_1400usize as *const u32) as usize };
    let mut polygon = Vec::with_capacity(4);
    for corner in 0..4 {
        // SAFETY: The live parcel's four corner indices at +0x00..+0x0C.
        let index = unsafe { std::ptr::read_unaligned((parcel + corner * 4) as *const i32) };
        // SAFETY: The live container.
        if let Some(point) = unsafe { corner_point(container, index) } {
            polygon.push(point);
        }
    }
    if polygon.is_empty() {
        return 0;
    }
    let max = max_results.min(4096);
    let mut keys = Vec::with_capacity(max.min(256));
    let collected = grid.poly_query(&polygon, &mut keys, max);
    for (index, key) in keys.iter().enumerate() {
        // SAFETY: `out` holds `max_results` writable slots and `index < collected <= max`.
        unsafe {
            std::ptr::write_unaligned((out + index * 4) as *mut u32, *key);
        }
    }
    collected
}

/// `cZoningGrid::ParcelQuery` detour: collect the parcels overlapping the parcel's own footprint.
///
/// Dispatches to the Rust storage only when [`global_zoning_grid_manager`] owns an external grid for
/// `this`; otherwise the retail body runs unchanged (vanilla `2048 m` fast path).
///
/// # Safety
///
/// Only reachable through the emitted `E9` detour with the verified `ParcelQuery` `thiscall` layout:
/// `ECX = this`, then `(const cLotParcel*, max_results, u32* out)` on the stack (`ret 12`).
unsafe extern "thiscall" fn hook_zoning_grid_parcel_query(
    this: usize,
    parcel: usize,
    max_results: usize,
    out: usize,
) -> usize {
    let dispatched = global_zoning_grid_manager().with_grid_mut(this, |grid| {
        // SAFETY: `parcel` and `out` are the caller's live buffers.
        unsafe { parcel_query_grid(grid, this, parcel, max_results, out) }
    });
    #[cfg(feature = "zoning-grid-probe")]
    {
        zoning_grid_probe::record_call(Consumer::ParcelQuery, dispatched.is_some());
        emit_zoning_grid_probe_summary_if_due();
    }
    if let Some(collected) = dispatched {
        return collected;
    }
    let Some(orig) = ORIG_ZONING_PARCEL_QUERY.get().copied() else {
        return 0;
    };
    // SAFETY: Forwards the exact `thiscall` arguments to the verified trampoline.
    unsafe { orig(this, parcel, max_results, out) }
}

/// `cTerrainGfx` `flatScale` setter detour: substitute the active profile half-extent.
///
/// The substitution goes through [`super::RegionEnvironmentRegistry::terrain_scale_override`], i.e. the
/// shared two-level custom-dimension predicate: a custom profile applies only while the loaded
/// city's EGB environment matches the profile, so the region map view keeps the retail `1024.0`
/// terrain scale instead of the city's custom value.
///
/// # Safety
///
/// Only reachable through the emitted `E9` detour, which preserves the verified `thiscall`
/// layout `ECX = this` plus one `f32` stack argument at `0x00BF2BE0`.
unsafe extern "thiscall" fn hook_terrain_scale_setter(this: usize, scale: f32) {
    let effective = global_region_registry().terrain_scale_override(scale);
    if let Some(orig) = ORIG_TERRAIN_SCALE.get().copied() {
        // SAFETY: Forwards `ECX` and `f32` scale to `0x00BF2BE0` trampoline.
        unsafe { orig(this, effective) };
    }
}

/// `cTerrainGfx` `maxScale` setter detour: substitute the active profile side length.
///
/// Like [`hook_terrain_scale_setter`], this consults the single two-level predicate through
/// [`super::RegionEnvironmentRegistry::terrain_max_scale_override`] so a region map view never receives
/// the city's max scale.
///
/// # Safety
///
/// Only reachable through the emitted `E9` detour, which preserves the verified `thiscall`
/// layout `ECX = this` plus one `f32` stack argument at `0x00BF2C00`.
unsafe extern "thiscall" fn hook_terrain_max_scale_setter(this: usize, max_scale: f32) {
    let effective = global_region_registry().terrain_max_scale_override(max_scale);
    if let Some(orig) = ORIG_TERRAIN_MAX_SCALE.get().copied() {
        // SAFETY: Forwards `ECX` and `f32` extent to `0x00BF2C00` trampoline.
        unsafe { orig(this, effective) };
    }
}

/// Maximum bytes read from the game-owned program-name record.
///
/// The `CreatePixelShaderCache` call site zeroes a 32-character record (64 bytes when the loader
/// stores it as UTF-16), so reading the full record is bounded and never follows a game pointer.
const PROGRAM_NAME_RECORD_BYTES: usize = MAX_PROGRAM_NAME_BYTES * 2;

/// One process-lifetime rewrite buffer per compiled-program family and shader stage.
///
/// The retail device copies the program into its own object inside the forwarded create call,
/// exactly like the existing static [`COPY_CONTROL_MAP_FLOAT32_PS30`] pointer, so one reusable
/// buffer per family adds no lifetime beyond that established contract. Shader-cache creation is a
/// mount-time operation on the game thread, which writes and then consumes the buffer before the
/// next selector call; a family buffer is never shared between callers, and the pixel and vertex
/// cache loaders get distinct buffers so neither can observe the other's rewrite.
struct ProgramScratch {
    bytes: UnsafeCell<[u8; MAX_COMPILED_PROGRAM_BYTES]>,
}

// SAFETY: `ProgramScratch` is only reached from the shader-cache detours, which the game invokes on
// its single shader-cache mount thread, and the buffer is allocated once for the whole process
// lifetime.
unsafe impl Sync for ProgramScratch {}

impl ProgramScratch {
    const fn new() -> Self {
        Self {
            bytes: UnsafeCell::new([0u8; MAX_COMPILED_PROGRAM_BYTES]),
        }
    }

    /// Base pointer of the family's rewrite buffer.
    fn as_ptr(&self) -> *const u8 {
        self.bytes.get().cast::<u8>().cast_const()
    }
}

static CONTROL_DECAL_SCRATCH: ProgramScratch = ProgramScratch::new();
static DATA_VIEW_OVERLAY_SCRATCH: ProgramScratch = ProgramScratch::new();
static TERRAIN_CONTROL_MAP_SCRATCH: ProgramScratch = ProgramScratch::new();
static VERTEX_TERRAIN_CONTROL_MAP_SCRATCH: ProgramScratch = ProgramScratch::new();

/// Which compiled-shader cache path a selector call came from.
///
/// The two installed stubs (`CreatePixelShaderCache` at `RVA 0x0014_8EBB` and
/// `CreateVertexShaderCache` at `RVA 0x0014_B8FB`) call the same decision core with this tag, so
/// the byte transform has one owner and only the name list and the probe label differ.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ShaderCacheKind {
    /// Pixel-shader cache path (device vtable `+0x1A8`).
    Pixel,
    /// Vertex-shader cache path (device vtable `+0x16C`).
    Vertex,
}

impl ShaderCacheKind {
    /// Stable short label used by the `simoder.shader` probe line.
    #[cfg_attr(not(feature = "engine-hook-probe"), allow(dead_code))]
    const fn label(self) -> &'static str {
        match self {
            Self::Pixel => "ps",
            Self::Vertex => "vs",
        }
    }
}

/// Outcome of one selector call, used only to format the optional probe line.
///
/// The retail build does not read the outcome, but keeping the decision in one value lets the
/// `engine-hook-probe` build log it without a second selector path.
#[cfg_attr(not(feature = "engine-hook-probe"), allow(dead_code))]
#[derive(Clone, Copy)]
enum ShaderSelectionOutcome {
    /// No custom profile is selected; the retail bytecode is forwarded.
    NoActiveProfile,
    /// The legacy `copyControlMapToHeightMap` whole-body substitution fired.
    CopyControlMap,
    /// The name is not one of the compiled constant families.
    NotMatched,
    /// The program's two `def` immediates were rewritten.
    Rewritten,
    /// The program already carries the active values (or the active values are retail).
    Unchanged,
    /// The name matched but the bytecode failed closed without a rewrite.
    Skipped(RewriteError),
}

/// The family scratch buffer selected by the seam kind and matched family.
fn scratch_for(kind: ShaderCacheKind, family: ProgramFamily) -> &'static ProgramScratch {
    match (kind, family) {
        (ShaderCacheKind::Pixel, ProgramFamily::ControlDecal) => &CONTROL_DECAL_SCRATCH,
        (ShaderCacheKind::Pixel, ProgramFamily::DataViewBlendOverlay) => &DATA_VIEW_OVERLAY_SCRATCH,
        (ShaderCacheKind::Pixel, ProgramFamily::TerrainControlMap) => &TERRAIN_CONTROL_MAP_SCRATCH,
        // [`vertex_program_family`] only ever selects the terrain control-map rule, so every
        // vertex match uses the vertex scratch buffer (the pixel buffers stay untouched).
        (ShaderCacheKind::Vertex, _) => &VERTEX_TERRAIN_CONTROL_MAP_SCRATCH,
    }
}

/// Read the game-owned program-name record, preferring the full 64-byte wide-record size.
///
/// The retail call site zeroes a 32-character record, so the first attempt covers a UTF-16 name
/// and the fallbacks cover narrower historical layouts without ever dereferencing the pointer.
fn read_program_name_record(address: usize, out: &mut [u8; PROGRAM_NAME_RECORD_BYTES]) -> usize {
    for length in [
        PROGRAM_NAME_RECORD_BYTES,
        MAX_PROGRAM_NAME_BYTES,
        COPY_CONTROL_MAP_SHADER_NAME.len(),
    ] {
        if read_bytes_exact(address, &mut out[..length]) {
            return length;
        }
    }
    0
}

/// Byte length of the compiled `ps_3_0` program, from its version token through its `END` token.
///
/// # Safety
///
/// `bytecode` is the game-owned program pointer forwarded by the verified stub. Every read goes
/// through `read_bytes_exact`, so an unreadable or malformed buffer fails closed instead of raising
/// an access violation inside the detour.
unsafe fn read_compiled_program_len(bytecode: *const u8) -> Result<usize, RewriteError> {
    let mut word = [0u8; 4];
    // SAFETY: see the function contract.
    if !read_bytes_exact(bytecode as usize, &mut word) {
        return Err(RewriteError::UnreadableProgram);
    }
    if !is_program_version_token(u32::from_le_bytes(word)) {
        return Err(RewriteError::MissingVersionToken);
    }
    let mut offset = 4usize;
    loop {
        if offset + 4 > MAX_COMPILED_PROGRAM_BYTES {
            return Err(RewriteError::MissingEndToken);
        }
        // SAFETY: see the function contract; each read is a bounded four-byte window.
        if !read_bytes_exact(bytecode as usize + offset, &mut word) {
            return Err(RewriteError::UnreadableProgram);
        }
        let token = u32::from_le_bytes(word);
        if token == PS30_END_TOKEN {
            return Ok(offset + 4);
        }
        let step = ps30_token_len(token).ok_or(RewriteError::MalformedToken(offset))?;
        offset = offset
            .checked_add(step)
            .ok_or(RewriteError::MalformedToken(offset))?;
    }
}

/// Copy one matching program into its family scratch buffer and rewrite the retail constants.
///
/// `kind` selects the pixel or the vertex scratch buffer so the two cache loaders never share a
/// rewrite buffer.
///
/// # Safety
///
/// `bytecode` is the game-owned program pointer forwarded by the stub and is only read through
/// `read_bytes_exact`. The returned buffer is process-lifetime and is consumed synchronously by the
/// forwarded device create call.
unsafe fn rewrite_matched_program(
    bytecode: *const u8,
    kind: ShaderCacheKind,
    family: ProgramFamily,
    plan: ShaderConstantPlan,
) -> Result<ProgramRewrite, RewriteError> {
    // SAFETY: see the function contract.
    let length = unsafe { read_compiled_program_len(bytecode) }?;
    let scratch = scratch_for(kind, family);
    // SAFETY: the game invokes the selector on its single shader-cache mount thread, and the
    // buffer is owned by this process for its whole lifetime (see [`ProgramScratch`]).
    let buffer = unsafe { &mut *scratch.bytes.get() };
    if !read_bytes_exact(bytecode as usize, &mut buffer[..length]) {
        return Err(RewriteError::UnreadableProgram);
    }
    rewrite_program_constants(
        &mut buffer[..length],
        family,
        plan.clip_half_extent,
        plan.uv_scale,
    )
}

/// Select the bytecode the `CreatePixelShaderCache` stub forwards, rewriting the city-width `ps_3_0`
/// constant-buffer entries in place when a custom profile is active.
///
/// # Safety
///
/// Only reachable through the emitted `cdecl` stub, which pushes `shader_name` (game-owned `EBX`)
/// and the caller's `bytecode` argument in that order and publishes the returned pointer back into
/// the caller's first argument slot. See [`select_shader_cache_bytecode`].
unsafe extern "cdecl" fn select_pixel_shader_bytecode(
    shader_name: *const u8,
    orig_bytecode: *const u8,
) -> *const u8 {
    // SAFETY: the stub contract is identical for both cache paths.
    unsafe {
        select_shader_cache_bytecode(shader_name, orig_bytecode, ShaderCacheKind::Pixel)
    }
}

/// Select the bytecode the `CreateVertexShaderCache` stub forwards, rewriting the `vs_3_0`
/// control-map world-to-UV scale when a custom profile is active.
///
/// # Safety
///
/// Only reachable through the emitted `cdecl` stub of the sibling pixel seam; the two stubs have
/// the same verified stack/register contract (name record in `EBX`, bytecode at `[esp]`, output
/// slot at `[esp+4]`). See [`select_shader_cache_bytecode`].
unsafe extern "cdecl" fn select_vertex_shader_bytecode(
    shader_name: *const u8,
    orig_bytecode: *const u8,
) -> *const u8 {
    // SAFETY: the stub contract is identical for both cache paths.
    unsafe {
        select_shader_cache_bytecode(shader_name, orig_bytecode, ShaderCacheKind::Vertex)
    }
}

/// Shared selector body for both compiled-shader-cache stubs.
///
/// `shader_name` is a caller-owned game pointer, so it is never dereferenced directly: the bounded
/// [`PROGRAM_NAME_RECORD_BYTES`] record is read through `win32_hook_util::read_bytes_exact`, which
/// rejects addresses below `config::MIN_VALID_USER_ADDRESS` and reports uncommitted or unreadable
/// pages instead of raising an access violation inside the detour. Any unreadable or non-matching
/// name keeps the original bytecode.
///
/// The legacy `copyControlMapToHeightMap` whole-body substitution applies to the pixel seam only
/// and is evaluated first, byte-identical to the previous selector. The compiled-constant
/// families are evaluated second: [`program_family`] for the pixel seam
/// ([`super::shader_constants::ProgramFamily::ControlDecal`],
/// [`super::shader_constants::ProgramFamily::DataViewBlendOverlay`],
/// [`super::shader_constants::ProgramFamily::TerrainControlMap`]) and
/// [`vertex_program_family`] for the vertex seam (terrain control-map only). Each match is
/// fail-closed on the retail constant count, so an unknown revision is returned unchanged.
///
/// # Safety
///
/// Only reachable through an emitted `cdecl` stub, which pushes `shader_name` (game-owned `EBX`)
/// and the caller's `bytecode` argument in that order and publishes the returned pointer back into
/// the caller's bytecode slot. Both pointers may be arbitrary game addresses, so they are only ever
/// read through `read_bytes_exact` below or returned unchanged.
unsafe fn select_shader_cache_bytecode(
    shader_name: *const u8,
    orig_bytecode: *const u8,
    kind: ShaderCacheKind,
) -> *const u8 {
    let mut raw_name = [0u8; PROGRAM_NAME_RECORD_BYTES];
    // The record is only needed while a custom profile is selected, and by the probe build which
    // must name every program the seam sees; a vanilla process skips the bounded read entirely.
    let read_name = !shader_name.is_null()
        && (cfg!(feature = "engine-hook-probe") || global_region_registry().is_custom_active());
    let name_read = if read_name {
        read_program_name_record(shader_name as usize, &mut raw_name)
    } else {
        0
    };
    let (selected, family, outcome) =
        select_shader_bytecode(&raw_name[..name_read], orig_bytecode, kind);
    #[cfg(feature = "engine-hook-probe")]
    probe_shader_program(kind, &raw_name[..name_read], family, outcome);
    #[cfg(not(feature = "engine-hook-probe"))]
    let _ = (kind, family, outcome);
    selected
}

/// The pure decision half of [`select_shader_cache_bytecode`].
fn select_shader_bytecode(
    raw_name: &[u8],
    orig_bytecode: *const u8,
    kind: ShaderCacheKind,
) -> (*const u8, Option<ProgramFamily>, ShaderSelectionOutcome) {
    let Some(profile) = global_region_registry().active_profile() else {
        return (
            orig_bytecode,
            None,
            ShaderSelectionOutcome::NoActiveProfile,
        );
    };
    // Legacy whole-body substitution: pixel seam only, unchanged from the previously shipped
    // selector. The terrain vertex programs never carried this body.
    if kind == ShaderCacheKind::Pixel
        && profile.control_rt_side() != 1024
        && raw_name.len() >= COPY_CONTROL_MAP_SHADER_NAME.len()
        && is_copy_control_map_shader(&raw_name[..COPY_CONTROL_MAP_SHADER_NAME.len()])
    {
        return (
            COPY_CONTROL_MAP_FLOAT32_PS30.as_ptr().cast::<u8>(),
            None,
            ShaderSelectionOutcome::CopyControlMap,
        );
    }
    let mut decoded = [0u8; MAX_PROGRAM_NAME_BYTES];
    let Some((_encoding, name_len)) = decode_program_name(raw_name, &mut decoded) else {
        return (orig_bytecode, None, ShaderSelectionOutcome::NotMatched);
    };
    let matched = match kind {
        ShaderCacheKind::Pixel => program_family(&decoded[..name_len]),
        ShaderCacheKind::Vertex => vertex_program_family(&decoded[..name_len]),
    };
    let Some(family) = matched else {
        return (orig_bytecode, None, ShaderSelectionOutcome::NotMatched);
    };
    let plan = global_region_registry().active_scalars().shader_constant_plan();
    let retail_plan = plan.clip_half_extent.to_bits() == RETAIL_CLIP_HALF_EXTENT.to_bits()
        && plan.uv_scale.to_bits() == RETAIL_UV_SCALE.to_bits();
    if retail_plan {
        return (orig_bytecode, Some(family), ShaderSelectionOutcome::Unchanged);
    }
    if orig_bytecode.is_null() {
        return (
            orig_bytecode,
            Some(family),
            ShaderSelectionOutcome::Skipped(RewriteError::UnreadableProgram),
        );
    }
    // SAFETY: `orig_bytecode` is the game-owned program pointer forwarded by the stub; the helper
    // only reads it through `read_bytes_exact`.
    match unsafe { rewrite_matched_program(orig_bytecode, kind, family, plan) } {
        Ok(ProgramRewrite::Rewritten { .. }) => (
            scratch_for(kind, family).as_ptr(),
            Some(family),
            ShaderSelectionOutcome::Rewritten,
        ),
        Ok(ProgramRewrite::Unchanged) => {
            (orig_bytecode, Some(family), ShaderSelectionOutcome::Unchanged)
        }
        Err(error) => (
            orig_bytecode,
            Some(family),
            ShaderSelectionOutcome::Skipped(error),
        ),
    }
}

/// Log one `engine-hook-probe` line for a shader-cache program.
///
/// The probe records every program name both seams see (not only the recognized families), so one
/// in-game run names the terrain VS/PS programs that pass through each compiled-shader-cache path
/// and shows whether each was rewritten or skipped and why. `kind=ps`/`kind=vs` distinguishes the
/// pixel cache loader (`RVA 0x0014_8EBB`) from the vertex cache loader (`RVA 0x0014_B8FB`).
#[cfg(feature = "engine-hook-probe")]
fn probe_shader_program(
    kind: ShaderCacheKind,
    raw_name: &[u8],
    family: Option<ProgramFamily>,
    outcome: ShaderSelectionOutcome,
) {
    use simoder_core::{LogLevel, LogSourceType};

    use super::shader_constants::NameEncoding;

    let mut decoded = [0u8; MAX_PROGRAM_NAME_BYTES];
    let (encoding, name, name_text) =
        match decode_program_name(raw_name, &mut decoded) {
            Some((encoding, length)) => (
                encoding,
                &decoded[..length],
                String::from_utf8_lossy(&decoded[..length]).into_owned(),
            ),
            None => (NameEncoding::Bytes, &decoded[..0], "<undecodable>".to_string()),
        };
    let _ = name;
    let hex: String = raw_name
        .iter()
        .take(32)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let outcome_text = match outcome {
        ShaderSelectionOutcome::NoActiveProfile => "retail:no-active-profile".to_string(),
        ShaderSelectionOutcome::CopyControlMap => "rewritten:copy-control-map".to_string(),
        ShaderSelectionOutcome::NotMatched => "retail:unmatched-name".to_string(),
        ShaderSelectionOutcome::Rewritten => "rewritten:compiled-constants".to_string(),
        ShaderSelectionOutcome::Unchanged => "retail:already-retail".to_string(),
        ShaderSelectionOutcome::Skipped(error) => format!("skipped:{error}"),
    };
    crate::win32_loader::emit_log(
        LogLevel::Info,
        LogSourceType::Game,
        "simoder.shader",
        &format!(
            "program name=\"{name_text}\" encoding={encoding:?} hex={hex} kind={} family={} outcome={outcome_text}",
            kind.label(),
            family.map_or("other", ProgramFamily::label)
        ),
    );
}

/// Process-lifetime region-engine hook installation report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegionEngineHooks {
    /// Number of bootstrap patches written in this process: `.text` detours, mid-function stubs
    /// and `imm32` operand redirects. No retail data cell is ever written.
    pub installed: usize,
    /// Number of fail-closed `10.3.6.0` seams resolved and prefix-verified before the first patch
    /// was written.
    pub verified_seams: usize,
    /// Whether `cZoningGrid` inner consumers dispatch to the external chunk buffer.
    ///
    /// Mirrors [`ZONING_GRID_INNER_DISPATCH`], which is `true` while the five consumer detours are
    /// installed.
    pub inner_zoning_grid_dispatch: bool,
}

/// Apply one `.text` patch and publish the running count before propagating failure.
///
/// The count is stored after every successful patch so a mid-sequence failure is observable
/// afterwards: [`install_region_engine_hooks`] then reports the partial state and refuses to
/// re-patch an already modified `.text`.
fn apply_hook(installed: &mut usize, result: Result<(), String>) -> Result<(), String> {
    result?;
    *installed += 1;
    INSTALLED_HOOK_COUNT.store(*installed, Ordering::Release);
    Ok(())
}

/// Read one compiled-shader-cache `call` site and verify its shared loader shape.
///
/// The ten-byte window is the verified `lea eax,[ebx+40h] ; push eax ; push esi` tail plus the
/// displaced five-byte `call`; [`shader_cache_call_target`] checks both and returns the device
/// wrapper address the emitted stub must forward to. The read goes through the same
/// `read_bytes_exact` used by the detours, so an unreadable page fails the batch closed rather than
/// raising inside the loader.
fn verified_shader_cache_call_target(
    site_va: u32,
    image_base: u32,
    expected_wrapper_rva: u32,
) -> Result<u32, String> {
    let mut window = [0u8; 10];
    if !read_bytes_exact(site_va.wrapping_sub(5) as usize, &mut window) {
        return Err(format!(
            "shader-cache call site at 0x{site_va:08X} is unreadable; refusing to patch"
        ));
    }
    shader_cache_call_target(site_va, image_base, &window, expected_wrapper_rva)
}

/// Resolve all `10.3.6.0` region seams fail-closed and install process-lifetime W^X x86 hooks.
///
/// The returned [`RegionEngineHooks::installed`] count is accumulated from the patches that were
/// actually written, so it cannot drift when another detour or operand patch is added.
///
/// Installation is not a transaction: if patch *k* fails, patches `1..k` remain applied and the
/// call returns `Err`. A later call in the same process then fails closed with the partial count
/// instead of rebuilding trampolines from already redirected `.text`.
pub fn install_region_engine_hooks(build_sha256: &str) -> Result<RegionEngineHooks, String> {
    let _install_guard = INSTALL_MUTEX.lock();
    if HOOKS_INSTALLED.load(Ordering::Acquire) {
        let verified = RESOLVED_SEAMS.get().map_or(0, ResolvedRegionSeams::len);
        return Ok(RegionEngineHooks {
            installed: INSTALLED_HOOK_COUNT.load(Ordering::Acquire),
            verified_seams: verified,
            inner_zoning_grid_dispatch: ZONING_GRID_INNER_DISPATCH,
        });
    }
    let partial = INSTALLED_HOOK_COUNT.load(Ordering::Acquire);
    if partial != 0 {
        return Err(format!(
            "region-engine hooks are partially installed ({partial} patches); refusing to re-patch live .text"
        ));
    }
    let snapshot = snapshot_loaded_module(None)?;
    let seams = ResolvedRegionSeams::resolve_retail(build_sha256, &snapshot.as_view())?;
    let seam_count = seams.len();
    let registry = global_region_registry();
    let scalars = registry.active_scalars();
    let mut installed = 0usize;

    // The retail environment cells are not touched: they stay at their verified `2048.0f` /
    // `1024.0f` / `-1024.0f` page-lattice values, so no data-cell ownership step runs before the
    // `.text` patches. The city width reaches the control-map ortho and the stamp write-back
    // through the process-owned `side_meters` scalar and the gated stubs only.

    let va = |s: RegionSeam| seams.va(s).ok_or_else(|| format!("missing {s} seam"));

    let mut page = TrampolinePage::allocate(4096)?;

    // SAFETY: Every VA, instruction boundary, and operand offset was verified against `10.3.6.0`.
    // All trampolines are prepared and `ORIG_*` stored BEFORE any `.text` site is patched, and
    // the trampoline page is sealed `PAGE_EXECUTE_READ` (W^X) before writing jumps into `.text`.
    unsafe {
        let init_va = va(RegionSeam::ZoningGridInit)?;
        let shutdown_va = va(RegionSeam::ZoningGridShutdown)?;
        let scale_va = va(RegionSeam::TerrainScaleSetter)?;
        let max_scale_va = va(RegionSeam::TerrainMaxScaleSetter)?;

        let init_tramp = prepare_trampoline(&mut page, init_va, 6)?;
        let _ = ORIG_ZONING_INIT.set(std::mem::transmute::<usize, ZoningGridInitFn>(init_tramp));

        let shutdown_tramp = prepare_trampoline(&mut page, shutdown_va, 5)?;
        let _ = ORIG_ZONING_SHUTDOWN.set(std::mem::transmute::<usize, ZoningGridShutdownFn>(
            shutdown_tramp,
        ));

        let scale_tramp = prepare_trampoline(&mut page, scale_va, 6)?;
        let _ = ORIG_TERRAIN_SCALE.set(std::mem::transmute::<usize, TerrainScaleSetterFn>(
            scale_tramp,
        ));

        let max_scale_tramp = prepare_trampoline(&mut page, max_scale_va, 6)?;
        let _ = ORIG_TERRAIN_MAX_SCALE.set(std::mem::transmute::<usize, TerrainScaleSetterFn>(
            max_scale_tramp,
        ));

        let remove_parcel_va = va(RegionSeam::ZoningGridRemoveParcel)?;
        let remove_parcel_tramp = prepare_trampoline(&mut page, remove_parcel_va, 5)?;
        let _ = ORIG_ZONING_REMOVE_PARCEL.set(std::mem::transmute::<
            usize,
            ZoningGridRemoveParcelFn,
        >(remove_parcel_tramp));

        let point_query_va = va(RegionSeam::ZoningGridPointQuery)?;
        let point_query_tramp = prepare_trampoline(&mut page, point_query_va, 6)?;
        let _ = ORIG_ZONING_POINT_QUERY.set(std::mem::transmute::<
            usize,
            ZoningGridPointQueryFn,
        >(point_query_tramp));

        let add_or_update_va = va(RegionSeam::ZoningGridAddOrUpdateParcel)?;
        let add_or_update_tramp = prepare_trampoline(&mut page, add_or_update_va, 6)?;
        let _ = ORIG_ZONING_ADD_OR_UPDATE.set(std::mem::transmute::<
            usize,
            ZoningGridAddOrUpdateParcelFn,
        >(add_or_update_tramp));

        let poly_query_va = va(RegionSeam::ZoningGridPolyQuery)?;
        let poly_query_tramp = prepare_trampoline(&mut page, poly_query_va, 6)?;
        let _ = ORIG_ZONING_POLY_QUERY.set(std::mem::transmute::<
            usize,
            ZoningGridPolyQueryFn,
        >(poly_query_tramp));

        let parcel_query_va = va(RegionSeam::ZoningGridParcelQuery)?;
        let parcel_query_tramp = prepare_trampoline(&mut page, parcel_query_va, 5)?;
        let _ = ORIG_ZONING_PARCEL_QUERY.set(std::mem::transmute::<
            usize,
            ZoningGridParcelQueryFn,
        >(parcel_query_tramp));

        let eco_va = va(RegionSeam::EcoGameGrid)?;
        // The two-level custom-dimension gate: the profile-level flag, the active profile id, and
        // the EGB environment of the most recently initialized `cEcoGame` (published by the shared
        // instance gate below). Every gated site reads this one state through one predicate.
        let gate = GateAddresses {
            custom_active: (&raw const *registry.custom_active_flag()) as usize as u32,
            environment: (&raw const scalars.environment_id) as usize as u32,
            city_environment: (&raw const scalars.city_environment) as usize as u32,
            city_environment_known: (&raw const scalars.city_environment_known) as usize as u32,
        };
        // Instance gate: `cEcoGame::InitGame` may only take the custom dimensions when the
        // instance is the city game; `cEcoGame::Read` stores the EGB environment at
        // `[this+0x3D4]` before InitGame, so the stub compares it with the active profile id and
        // publishes it as the city context every process-wide site consults.
        let eco_stub = prepare_mid_stub(&mut page, eco_va, 12, |code| {
            emit_ecogame_grid_stub(
                code,
                scalars.eco_side_pair.as_ptr() as u32,
                gate,
            );
        })?;

        let bounds_va = va(RegionSeam::EcoGameBounds)?;
        let bounds_stub = prepare_mid_stub(&mut page, bounds_va, 11, |code| {
            emit_ecogame_bounds_stub(
                code,
                scalars.play_area_bounds.as_ptr() as u32,
                gate,
            );
        })?;

        let phys_va = va(RegionSeam::TerrainPhysicsFace)?;
        let phys_stub = prepare_mid_stub(&mut page, phys_va, 7, |code| {
            emit_physics_face_stub(code, (&raw const scalars.physics_face) as u32);
        })?;

        let f0_va = va(RegionSeam::BuildMapBlockingF0Reader)?;
        let f0_stub = prepare_mid_stub(&mut page, f0_va, 7, |code| {
            emit_f0_shift_stub(code, (&raw const scalars.f0_shift) as u32);
        })?;

        let eco_pair_ptr = scalars.eco_side_pair.as_ptr() as u32;
        let bounds_pair_va = va(RegionSeam::MapBoundsTerrainBoundsStage)?;
        let bounds_pair_site = bounds_pair_va.wrapping_add(MAP_BOUNDS_TERRAIN_BOUNDS_PAIR_OFFSET);
        let bounds_pair_stub = prepare_mid_stub(
            &mut page,
            bounds_pair_site,
            MAP_BOUNDS_TERRAIN_BOUNDS_STOLEN_LEN,
            |code| {
                emit_map_bounds_terrain_bounds_stub(code, eco_pair_ptr, gate);
            },
        )?;

        let mip_pair_va = va(RegionSeam::MapBoundsTerrainMipStage)?;
        let mip_pair_site = mip_pair_va.wrapping_add(MAP_BOUNDS_TERRAIN_MIP_PAIR_OFFSET);
        let mip_pair_stub = prepare_mid_stub(
            &mut page,
            mip_pair_site,
            MAP_BOUNDS_TERRAIN_MIP_STOLEN_LEN,
            |code| {
                emit_map_bounds_terrain_mip_stub(code, eco_pair_ptr, gate);
            },
        )?;

        // `cTerrainPage::StampTheMaps` write-back geometry. The destination page rect is the fixed
        // `2048 m` lattice (`mulss xmm2, [0xD23738]` at `0x0080A64E`) and stays retail: substituting
        // the city side there squeezed the city surface into a `2048` page (the "double road"
        // ghost). Only the *source* extents scale. The three fixed-former constants are cell reads
        // in retail (`1024.0f` half extent / `2048.0f` align width), so each site becomes a
        // city-gated stub: custom profile → profile extent from the scalars, every other context →
        // the exact relocated retail cell read. The source-width site (`divss xmm0, [esp+50]`) is
        // gated the same way: the retail `1 / (1 << mip)` bound is only the full map width when the
        // source is one page wide.
        let side_meters_ptr = (&raw const scalars.side_meters_f32_bits) as u32;
        let half_extent_ptr = (&raw const scalars.half_extent_bits) as u32;
        let stamp_half_va = va(RegionSeam::StampHalf)?;
        let stamp_half_disp =
            std::ptr::read_unaligned((stamp_half_va.wrapping_add(4)) as *const u32);
        let stamp_half_stub = prepare_mid_stub(&mut page, stamp_half_va, 8, |code| {
            emit_stamp_half_stub(code, half_extent_ptr, stamp_half_disp, gate);
        })?;
        let stamp_width_va = va(RegionSeam::StampWidth)?;
        let stamp_width_stub = prepare_mid_stub(&mut page, stamp_width_va, 6, |code| {
            emit_stamp_width_stub(
                code,
                (&raw const scalars.stamp_cull_width_bits) as u32,
                gate,
            );
        })?;
        let stamp_align_x_va = va(RegionSeam::StampAlignX)?;
        let stamp_align_x_disp =
            std::ptr::read_unaligned((stamp_align_x_va.wrapping_add(2)) as *const u32);
        let stamp_align_x_stub = prepare_mid_stub(&mut page, stamp_align_x_va, 6, |code| {
            emit_stamp_align_stub(code, side_meters_ptr, stamp_align_x_disp, gate);
        })?;
        let stamp_align_y_va = va(RegionSeam::StampAlignY)?;
        let stamp_align_y_disp =
            std::ptr::read_unaligned((stamp_align_y_va.wrapping_add(2)) as *const u32);
        let stamp_align_y_stub = prepare_mid_stub(&mut page, stamp_align_y_va, 6, |code| {
            emit_stamp_align_stub(code, side_meters_ptr, stamp_align_y_disp, gate);
        })?;

        // The two compiled-shader-cache call sites. Both are five-byte `E8 rel32` calls to the
        // device create wrapper, and both loaders leave the same shape at the call: the 32-character
        // program-name record in `EBX`, the program pointer pushed last and the output slot at
        // `[esp+4]`. The shape is re-verified against the live `.text` before any byte is written,
        // so a build/loader drift fails the whole batch closed instead of emitting a stub that
        // reads the wrong stack slot or register.
        let image_base = snapshot.as_view().image_base;
        let ps_cache_va = va(RegionSeam::CreatePixelShaderCache)?;
        let vs_cache_va = va(RegionSeam::CreateVertexShaderCache)?;
        let orig_create_ps_va =
            verified_shader_cache_call_target(ps_cache_va, image_base, PIXEL_CREATE_WRAPPER_RVA)?;
        let orig_create_vs_va =
            verified_shader_cache_call_target(vs_cache_va, image_base, VERTEX_CREATE_WRAPPER_RVA)?;
        let ps_stub_va = page.cursor_va();
        let ps_stub = prepare_mid_stub(&mut page, ps_cache_va, 5, |code| {
            emit_create_shader_stub(
                code,
                ps_stub_va as u32,
                orig_create_ps_va,
                select_pixel_shader_bytecode as *const () as usize as u32,
                gate,
            );
        })?;
        let vs_stub_va = page.cursor_va();
        let vs_stub = prepare_mid_stub(&mut page, vs_cache_va, 5, |code| {
            emit_create_shader_stub(
                code,
                vs_stub_va as u32,
                orig_create_vs_va,
                select_vertex_shader_bytecode as *const () as usize as u32,
                gate,
            );
        })?;

        // `engine-hook-probe` only: entry observers for `cEcoGame::Read` and the per-map
        // serialized-cell-count check, plus one marker stub per conditional `Read` failure branch.
        // Their trampolines/stubs live in the same sealed W^X page and are never part of the
        // counted bootstrap batch, so the release surface and its 26-patch guard are unchanged.
        #[cfg(feature = "engine-hook-probe")]
        let probe_patches = {
            use crate::region_engine::bounds_probe;

            let resolve_probe =
                |rva: u32, prefix: &'static [u8]| -> Result<u32, String> {
                    let spec = TargetSpec::new(
                        InstallKind::EntryDetour,
                        vec![TargetProfile::pinned_hint(rva, prefix)],
                    );
                    resolve_target(&snapshot.as_view(), build_sha256, &spec)
                        .map_err(|_| {
                            format!(
                                "engine-hook-probe target at RVA 0x{rva:08X} failed prefix verification"
                            )
                        })?
                        .location
                        .as_address()
                        .ok_or_else(|| {
                            format!(
                                "engine-hook-probe target at RVA 0x{rva:08X} resolved to a slot"
                            )
                        })
                };

            let read_va = resolve_probe(
                bounds_probe::ECO_GAME_READ_RVA,
                bounds_probe::ECO_GAME_READ_PREFIX,
            )?;
            let read_trampoline = prepare_trampoline(&mut page, read_va, 6)?;
            let _ = ORIG_ECO_GAME_READ
                .set(std::mem::transmute::<usize, EcoGameReadFn>(read_trampoline));

            let check_va = resolve_probe(
                bounds_probe::ECO_MAP_COUNT_CHECK_RVA,
                bounds_probe::ECO_MAP_COUNT_CHECK_PREFIX,
            )?;
            let check_trampoline = prepare_trampoline(&mut page, check_va, 7)?;
            let _ = ORIG_ECO_MAP_COUNT_CHECK
                .set(std::mem::transmute::<usize, EcoMapCountCheckFn>(check_trampoline));

            let record_addr = (&raw const bounds_probe::FAILURE_SITE) as usize as u32;
            let image_base = snapshot.as_view().image_base;
            bounds_probe::set_image_base(image_base);
            let mut marker_patches = Vec::with_capacity(bounds_probe::READ_FAILURE_BRANCH_COUNT);
            for branch in bounds_probe::READ_FAILURE_BRANCHES {
                let site = resolve_probe(branch.rva, branch.prefix)?;
                let stub = page.alloc_slice(26)?;
                let mut code = Vec::with_capacity(26);
                emit_read_failure_marker_stub(
                    &mut code,
                    stub as usize as u32,
                    record_addr,
                    branch.id,
                    site.wrapping_add(6),
                    image_base.wrapping_add(branch.target_rva),
                    branch.condition,
                );
                if code.len() != 26 {
                    return Err(format!(
                        "engine-hook-probe marker stub for branch {} is {} bytes, expected 26",
                        branch.id,
                        code.len()
                    ));
                }
                copy_nonoverlapping(code.as_ptr(), stub, code.len());
                marker_patches.push((site, stub as usize));
            }

            // Load-result and terrain-stage observers: one caller-capture stub each, installed at
            // the verified entry after the page is sealed. The Rust observers do the logging.
            fn caller_addr(static_addr: &'static std::sync::atomic::AtomicU32) -> u32 {
                static_addr as *const std::sync::atomic::AtomicU32 as usize as u32
            }
            let mut capture_patches = Vec::new();
            let mut prepare_capture =
                |page: &mut TrampolinePage,
                 rva: u32,
                 prefix: &'static [u8],
                 stolen_len: usize,
                 caller_record_addr: u32,
                 observer_va: u32|
                 -> Result<usize, String> {
                    let site = resolve_probe(rva, prefix)?;
                    let trampoline = prepare_trampoline(page, site, stolen_len)?;
                    let stub = page.alloc_slice(18)?;
                    let mut code = Vec::with_capacity(18);
                    emit_caller_capture_stub(
                        &mut code,
                        stub as usize as u32,
                        observer_va,
                        caller_record_addr,
                    );
                    if code.len() != 18 {
                        return Err(format!(
                            "engine-hook-probe caller-capture stub at RVA 0x{rva:08X} is {} bytes, expected 18",
                            code.len()
                        ));
                    }
                    copy_nonoverlapping(code.as_ptr(), stub, code.len());
                    capture_patches.push((site, stolen_len, stub as usize));
                    Ok(trampoline)
                };
            let trampoline = prepare_capture(
                &mut page,
                bounds_probe::SEND_REGION_LOAD_RESULT_RVA,
                bounds_probe::SEND_REGION_LOAD_RESULT_PREFIX,
                6,
                caller_addr(&bounds_probe::SEND_RESULT_CALLER),
                hook_send_region_load_result as *const () as usize as u32,
            )?;
            let _ = ORIG_SEND_REGION_LOAD_RESULT
                .set(std::mem::transmute::<usize, SendRegionLoadResultFn>(trampoline));
            let trampoline = prepare_capture(
                &mut page,
                bounds_probe::END_REGION_LOAD_RVA,
                bounds_probe::END_REGION_LOAD_PREFIX,
                7,
                caller_addr(&bounds_probe::END_LOAD_CALLER),
                hook_end_region_load as *const () as usize as u32,
            )?;
            let _ = ORIG_END_REGION_LOAD
                .set(std::mem::transmute::<usize, EndRegionLoadFn>(trampoline));
            let trampoline = prepare_capture(
                &mut page,
                bounds_probe::MAP_BOUNDS_PROPERTY_RVA,
                bounds_probe::MAP_BOUNDS_PROPERTY_PREFIX,
                6,
                caller_addr(&bounds_probe::MAP_BOUNDS_CALLER),
                hook_map_bounds_property as *const () as usize as u32,
            )?;
            let _ = ORIG_MAP_BOUNDS_PROPERTY
                .set(std::mem::transmute::<usize, MapBoundsPropertyFn>(trampoline));
            let trampoline = prepare_capture(
                &mut page,
                bounds_probe::TERRAIN_BOUNDS_STAGE_RVA,
                bounds_probe::TERRAIN_BOUNDS_STAGE_PREFIX,
                8,
                caller_addr(&bounds_probe::TERRAIN_STAGE_CALLER),
                hook_terrain_bounds_stage as *const () as usize as u32,
            )?;
            let _ = ORIG_TERRAIN_BOUNDS_STAGE
                .set(std::mem::transmute::<usize, TerrainBoundsStageFn>(trampoline));
            let trampoline = prepare_capture(
                &mut page,
                bounds_probe::TERRAIN_MAP_BUILD_RVA,
                bounds_probe::TERRAIN_MAP_BUILD_PREFIX,
                7,
                caller_addr(&bounds_probe::TERRAIN_MAP_CALLER),
                hook_terrain_map_build as *const () as usize as u32,
            )?;
            let _ = ORIG_TERRAIN_MAP_BUILD
                .set(std::mem::transmute::<usize, TerrainMapBuildFn>(trampoline));
            let trampoline = prepare_capture(
                &mut page,
                bounds_probe::READ_BE32_RVA,
                bounds_probe::READ_BE32_PREFIX,
                6,
                caller_addr(&bounds_probe::READ_BE32_CALLER),
                hook_read_be32 as *const () as usize as u32,
            )?;
            let _ = ORIG_READ_BE32
                .set(std::mem::transmute::<usize, ReadBe32Fn>(trampoline));
            let trampoline = prepare_capture(
                &mut page,
                bounds_probe::ECO_GAME_INIT_RVA,
                bounds_probe::ECO_GAME_INIT_PREFIX,
                8,
                caller_addr(&bounds_probe::INIT_CALLER),
                hook_eco_game_init as *const () as usize as u32,
            )?;
            let _ = ORIG_ECO_GAME_INIT
                .set(std::mem::transmute::<usize, EcoGameInitFn>(trampoline));            (read_va, check_va, marker_patches, capture_patches)
        };

        // Seal trampoline page to PAGE_EXECUTE_READ before redirecting any `.text` code.
        page.seal_executable()?;

        apply_hook(
            &mut installed,
            write_detour_jump(init_va, 6, hook_zoning_grid_init as *const () as usize),
        )?;
        apply_hook(
            &mut installed,
            write_detour_jump(shutdown_va, 5, hook_zoning_grid_shutdown as *const () as usize),
        )?;
        apply_hook(
            &mut installed,
            write_detour_jump(scale_va, 6, hook_terrain_scale_setter as *const () as usize),
        )?;
        apply_hook(
            &mut installed,
            write_detour_jump(
                max_scale_va,
                6,
                hook_terrain_max_scale_setter as *const () as usize,
            ),
        )?;
        apply_hook(
            &mut installed,
            write_detour_jump(
                remove_parcel_va,
                5,
                hook_zoning_grid_remove_parcel as *const () as usize,
            ),
        )?;
        apply_hook(
            &mut installed,
            write_detour_jump(
                point_query_va,
                6,
                hook_zoning_grid_point_query as *const () as usize,
            ),
        )?;
        apply_hook(
            &mut installed,
            write_detour_jump(
                add_or_update_va,
                6,
                hook_zoning_grid_add_or_update_parcel as *const () as usize,
            ),
        )?;
        apply_hook(
            &mut installed,
            write_detour_jump(
                poly_query_va,
                6,
                hook_zoning_grid_poly_query as *const () as usize,
            ),
        )?;
        apply_hook(
            &mut installed,
            write_detour_jump(
                parcel_query_va,
                5,
                hook_zoning_grid_parcel_query as *const () as usize,
            ),
        )?;

        apply_hook(
            &mut installed,
            patch_imm32(
                va(RegionSeam::FlatteningSlot730)? + 1,
                scalars.flattening_slot_730_bits.as_ptr() as u32,
            ),
        )?;
        apply_hook(
            &mut installed,
            patch_imm32(
                va(RegionSeam::CameraConstrainTarget)? + 4,
                (&raw const scalars.camera_constrain_scale_bits) as u32,
            ),
        )?;
        // `cTerrainGfx` height-cell unit. The sampler (`0x007E_F410`) indexes a fixed `256 × 256`
        // L16 F0 tile with the hard-coded `1 / 2048` lattice of its lookup (`0x007F_2220`), so the
        // cell extent it multiplies by is the retail `2048.0f`, never the city's `side_meters`,
        // which would push the word index out of the tile (the `0x00BE_F48C` city-open access
        // violation). The operand is redirected to the process-owned retail word.
        apply_hook(
            &mut installed,
            patch_imm32(
                va(RegionSeam::TerrainHeightCellUnit)? + 4,
                terrain_height_cell_extent_va(),
            ),
        )?;
        // The only city-width readers of the retail `[0x00D23738]` cell outside the stamp stubs:
        // the two `SetupOrthoViewForControlMap` extent arguments. Each is a six-byte
        // `fld dword ptr [disp32]`; redirect the `disp32` (instruction offset 2) to the
        // process-owned `side_meters` word the active profile publishes. The retail cell keeps its
        // `2048.0f` page-lattice value, so the terrain-page AABB/quad path is untouched.
        apply_hook(
            &mut installed,
            patch_imm32(va(RegionSeam::ControlExtentX)? + 2, side_meters_ptr),
        )?;
        apply_hook(
            &mut installed,
            patch_imm32(va(RegionSeam::ControlExtentY)? + 2, side_meters_ptr),
        )?;

        apply_hook(&mut installed, write_detour_jump(eco_va, 12, eco_stub))?;
        apply_hook(&mut installed, write_detour_jump(bounds_va, 11, bounds_stub))?;
        apply_hook(&mut installed, write_detour_jump(phys_va, 7, phys_stub))?;
        apply_hook(&mut installed, write_detour_jump(f0_va, 7, f0_stub))?;
        apply_hook(
            &mut installed,
            write_detour_jump(
                bounds_pair_site,
                MAP_BOUNDS_TERRAIN_BOUNDS_STOLEN_LEN,
                bounds_pair_stub,
            ),
        )?;
        apply_hook(
            &mut installed,
            write_detour_jump(
                mip_pair_site,
                MAP_BOUNDS_TERRAIN_MIP_STOLEN_LEN,
                mip_pair_stub,
            ),
        )?;
        apply_hook(
            &mut installed,
            write_detour_jump(stamp_half_va, 8, stamp_half_stub),
        )?;
        apply_hook(
            &mut installed,
            write_detour_jump(stamp_width_va, 6, stamp_width_stub),
        )?;
        apply_hook(
            &mut installed,
            write_detour_jump(stamp_align_x_va, 6, stamp_align_x_stub),
        )?;
        apply_hook(
            &mut installed,
            write_detour_jump(stamp_align_y_va, 6, stamp_align_y_stub),
        )?;
        apply_hook(&mut installed, write_detour_jump(ps_cache_va, 5, ps_stub))?;
        apply_hook(&mut installed, write_detour_jump(vs_cache_va, 5, vs_stub))?;

        #[cfg(feature = "engine-hook-probe")]
        {
            let (read_va, check_va, marker_patches, capture_patches) = probe_patches;
            write_detour_jump(read_va, 6, hook_eco_game_read as *const () as usize)
                .map_err(|error| format!("engine-hook-probe Read observer failed: {error}"))?;
            write_detour_jump(check_va, 7, hook_eco_map_count_check as *const () as usize)
                .map_err(|error| {
                    format!("engine-hook-probe EcoMap count-check observer failed: {error}")
                })?;
            for (site, stub) in marker_patches {
                write_detour_jump(site, 6, stub).map_err(|error| {
                    format!(
                        "engine-hook-probe failure marker at RVA 0x{site:08X} failed: {error}"
                    )
                })?;
            }
            for (site, stolen_len, stub) in capture_patches {
                write_detour_jump(site, stolen_len, stub).map_err(|error| {
                    format!(
                        "engine-hook-probe caller-capture stub at RVA 0x{site:08X} failed: {error}"
                    )
                })?;
            }
            crate::win32_loader::emit_log(
                simoder_core::LogLevel::Info,
                simoder_core::LogSourceType::Loader,
                "simoder.region.probe",
                "engine-hook-probe installed cEcoGame::Read / EcoMap count-check / load-result / terrain observers plus 16 Read failure-branch markers",
            );
        }
    }

    // The guard is count-based: it catches an added or removed patch, and
    // `hooks::tests::the_bootstrap_catalogue_matches_the_installed_batch` pins the list itself, so
    // a substitution that keeps the count would need both to drift at once.
    if installed != crate::hooks::PATCHED_SEAMS.len() {
        return Err(format!(
            "bootstrap seam catalogue out of sync: {} patches installed, {} listed",
            installed,
            crate::hooks::PATCHED_SEAMS.len()
        ));
    }
    // One source of truth: the loader's own batch is recorded in the same registry mods use, so
    // `api.hooks.list()` and the ownership rules see it. Bootstrap records are never detachable.
    let _ = crate::hooks::global_hook_registry().register_bootstrap(crate::hooks::PATCHED_SEAMS);
    // The registry is authoritative only once the batch is recorded; the mod-facing capability
    // refuses hook operations until then.
    crate::hooks::mark_bootstrap_ready();
    let _ = RESOLVED_SEAMS.set(seams);
    HOOKS_INSTALLED.store(true, Ordering::Release);
    Ok(RegionEngineHooks {
        installed,
        verified_seams: seam_count,
        inner_zoning_grid_dispatch: ZONING_GRID_INNER_DISPATCH,
    })
}
