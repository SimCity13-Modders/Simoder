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
//! The installer writes exactly these 14 `.text` patches, and
//! [`RegionEngineHooks::installed`] is accumulated from the patches that actually
//! succeed, so the loader report cannot drift from this list:
//!
//! - four detours that own process state: `cZoningGrid::Init` / `cZoningGrid::Shutdown`
//!   (RAII external chunk buffer) and the `cTerrainGfx` `flatScale` / `maxScale` setters;
//! - five `imm32` operand patches: `StampTheMaps` `stampHalf`, `controlExtentX`,
//!   `controlExtentY`, shader slot `730`, and the camera glide constraint;
//! - five mid-function stubs: the `cEcoGame` grid pair, the `cTerrainGfx` physics face,
//!   the `BuildMapBlockingGeometry` `f0` stride, `StampTheMaps` `stampWidth`, and
//!   `CreatePixelShaderCache` (the `4 km`..`32 km` `ps_3_0` substitution).
//!
//! # Verified but not patched
//!
//! The other 12 of the 26 [`RegionSeam`] entries are resolved and prefix-checked only. They are
//! inventory and verification anchors, not silent no-ops: `EcoGameBounds` (a computed
//! `fld`/`fstp` `PlayArea` store with no immediate operand) and `TerrainSlot658` (a
//! constant-buffer slot id, not a dimension), `UpdatePhysicsMap`, `TerrainGfxFillFromProps`,
//! `CollisionAddTerrain`, `ZoningGameInitCall`, the five `cZoningGrid` inner consumers covered by
//! [`super::ZONING_GRID_INNER_DISPATCH`], and `CombineEcomapsForActiveLayer`. See
//! `docs/architecture/region-engine.md` for the split.

use std::ffi::c_void;
use std::ptr::{copy_nonoverlapping, write_unaligned};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use parking_lot::Mutex;

use crate::hooks::seams::{RegionSeam, ResolvedRegionSeams};
use super::shader_ps30::{
    COPY_CONTROL_MAP_FLOAT32_PS30, COPY_CONTROL_MAP_SHADER_NAME, is_copy_control_map_shader,
};
use super::stubs::{
    emit_create_pixel_shader_stub, emit_ecogame_grid_stub, emit_f0_shift_stub,
    emit_physics_face_stub, emit_stamp_width_stub,
};
use super::{ZONING_GRID_INNER_DISPATCH, global_region_registry, global_zoning_grid_manager};
use crate::win32_hook_util::{read_bytes_exact, snapshot_loaded_module};
use crate::win32_pointer_slot::with_slot_protection;

const MEM_COMMIT: u32 = 0x1000;
const MEM_RESERVE: u32 = 0x2000;
const PAGE_READWRITE: u32 = 0x04;
const PAGE_EXECUTE_READ: u32 = 0x20;
const PAGE_EXECUTE_READWRITE: u32 = 0x40;

// Kernel32 memory and instruction-cache primitives used to emit and seal trampolines.
//
// SAFETY: every function is a raw Win32 import with no Rust-side validation. Callers pass
// committed addresses they own (as `TrampolinePage` and `PageProtectGuard` do) and treat a zero
// return as failure, never as success.
#[link(name = "kernel32")]
unsafe extern "system" {
    fn VirtualAlloc(
        lp_address: *mut c_void,
        dw_size: usize,
        fl_allocation_type: u32,
        fl_protect: u32,
    ) -> *mut c_void;
    fn VirtualProtect(
        lp_address: *mut c_void,
        dw_size: usize,
        fl_new_protect: u32,
        lpfl_old_protect: *mut u32,
    ) -> i32;
    fn FlushInstructionCache(
        h_process: *mut c_void,
        lp_base_address: *const c_void,
        dw_size: usize,
    ) -> i32;
    fn GetCurrentProcess() -> *mut c_void;
}

/// RAII guard ensuring `VirtualProtect` restores `old_protect` on every exit path.
struct PageProtectGuard {
    addr: *mut c_void,
    len: usize,
    old_protect: u32,
}

impl PageProtectGuard {
    /// Temporarily mark `[addr, addr + len)` as `new_protect`, restoring `old_protect` on drop.
    ///
    /// # Safety
    ///
    /// Caller must hold [`with_slot_protection`] and ensure `[addr, addr + len)` is committed.
    unsafe fn enter(addr: *mut c_void, len: usize, new_protect: u32) -> Result<Self, String> {
        let mut old_protect: u32 = 0;
        // SAFETY: Caller guarantees `[addr, addr + len)` is valid committed memory.
        if unsafe { VirtualProtect(addr, len, new_protect, &mut old_protect) } == 0 {
            return Err(format!("VirtualProtect failed at 0x{:08X}", addr as usize));
        }
        Ok(Self {
            addr,
            len,
            old_protect,
        })
    }
}

impl Drop for PageProtectGuard {
    fn drop(&mut self) {
        let mut unused: u32 = 0;
        // SAFETY: Restores the original protection saved during `enter`.
        unsafe {
            let _ = VirtualProtect(self.addr, self.len, self.old_protect, &mut unused);
            let _ = FlushInstructionCache(GetCurrentProcess(), self.addr, self.len);
        }
    }
}

static INSTALL_MUTEX: Mutex<()> = Mutex::new(());
static HOOKS_INSTALLED: AtomicBool = AtomicBool::new(false);
/// `.text` detours and `imm32` operand patches written by the first successful installation.
static INSTALLED_HOOK_COUNT: AtomicUsize = AtomicUsize::new(0);
static RESOLVED_SEAMS: OnceLock<ResolvedRegionSeams> = OnceLock::new();

/// Process-lifetime W^X trampoline batch builder (`PAGE_READWRITE` -> `PAGE_EXECUTE_READ`).
struct TrampolinePage {
    base: *mut u8,
    capacity: usize,
    offset: usize,
}

impl TrampolinePage {
    fn allocate(capacity: usize) -> Result<Self, String> {
        let page_size = capacity.max(4096);
        // SAFETY: Allocates committed RW page (never freed) before sealing to RX.
        let ptr = unsafe {
            VirtualAlloc(
                std::ptr::null_mut(),
                page_size,
                MEM_COMMIT | MEM_RESERVE,
                PAGE_READWRITE,
            )
        };
        if ptr.is_null() {
            return Err("VirtualAlloc failed for region-engine trampoline page".into());
        }
        Ok(Self {
            base: ptr.cast::<u8>(),
            capacity: page_size,
            offset: 0,
        })
    }

    fn alloc_slice(&mut self, size: usize) -> Result<*mut u8, String> {
        let next = self
            .offset
            .checked_add(size)
            .ok_or_else(|| "trampoline page offset overflow".to_string())?;
        if next > self.capacity {
            return Err("trampoline page capacity exceeded".into());
        }
        // SAFETY: `offset + size <= capacity` verified above.
        let out = unsafe { self.base.add(self.offset) };
        self.offset = next;
        Ok(out)
    }

    /// Seal the page to `PAGE_EXECUTE_READ` (W^X) and flush the instruction cache.
    fn seal_executable(self) -> Result<(), String> {
        let mut old: u32 = 0;
        // SAFETY: `base..base+capacity` was allocated via `VirtualAlloc` and all writes completed.
        unsafe {
            if VirtualProtect(
                self.base.cast::<c_void>(),
                self.capacity,
                PAGE_EXECUTE_READ,
                &mut old,
            ) == 0
            {
                return Err("failed to seal trampoline page PAGE_EXECUTE_READ".into());
            }
            let _ = FlushInstructionCache(
                GetCurrentProcess(),
                self.base.cast::<c_void>(),
                self.capacity,
            );
        }
        Ok(())
    }
}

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

static ORIG_ZONING_INIT: OnceLock<ZoningGridInitFn> = OnceLock::new();
static ORIG_ZONING_SHUTDOWN: OnceLock<ZoningGridShutdownFn> = OnceLock::new();
static ORIG_TERRAIN_SCALE: OnceLock<TerrainScaleSetterFn> = OnceLock::new();
static ORIG_TERRAIN_MAX_SCALE: OnceLock<TerrainScaleSetterFn> = OnceLock::new();

/// `cZoningGrid::Init` detour: bind or drop the RAII external chunk buffer for `this`.
///
/// Retail `Init` keeps the stock inline `49 × 36` byte chunk array at `[this + 0x14]`, so the
/// external buffer is **provisioned here and consumed only after [`ZONING_GRID_INNER_DISPATCH`]
/// becomes `true`**. `RemoveParcel`, `PointQuery`, `PolyQuery`, `AddOrUpdateParcel`, and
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

/// `cTerrainGfx` `flatScale` setter detour: substitute the active profile half-extent.
///
/// # Safety
///
/// Only reachable through the emitted `E9` detour, which preserves the verified `thiscall`
/// layout `ECX = this` plus one `f32` stack argument at `0x00BF2BE0`.
unsafe extern "thiscall" fn hook_terrain_scale_setter(this: usize, scale: f32) {
    let effective = global_region_registry()
        .active_profile()
        .map_or(scale, |p| p.half_extent_meters());
    if let Some(orig) = ORIG_TERRAIN_SCALE.get().copied() {
        // SAFETY: Forwards `ECX` and `f32` scale to `0x00BF2BE0` trampoline.
        unsafe { orig(this, effective) };
    }
}

/// `cTerrainGfx` `maxScale` setter detour: substitute the active profile side length.
///
/// # Safety
///
/// Only reachable through the emitted `E9` detour, which preserves the verified `thiscall`
/// layout `ECX = this` plus one `f32` stack argument at `0x00BF2C00`.
unsafe extern "thiscall" fn hook_terrain_max_scale_setter(this: usize, max_scale: f32) {
    let effective = global_region_registry()
        .active_profile()
        .map_or(max_scale, |p| p.side_meters() as f32);
    if let Some(orig) = ORIG_TERRAIN_MAX_SCALE.get().copied() {
        // SAFETY: Forwards `ECX` and `f32` extent to `0x00BF2C00` trampoline.
        unsafe { orig(this, effective) };
    }
}

/// Select `COPY_CONTROL_MAP_FLOAT32_PS30` when `copyControlMapToHeightMap` is loaded under a
/// custom `float32` (`control_rt_side != 1024`) environment.
///
/// `shader_name` is a caller-owned game pointer, so it is never dereferenced directly: the exact
/// [`COPY_CONTROL_MAP_SHADER_NAME`] byte count is read through `win32_hook_util::read_bytes_exact`,
/// which rejects addresses below `config::MIN_VALID_USER_ADDRESS` and reports uncommitted or
/// unreadable pages instead of raising an access violation inside the detour. Any unreadable or
/// non-matching name keeps the original bytecode.
///
/// # Safety
///
/// Only reachable through the emitted `cdecl` stub, which pushes `shader_name` (game-owned
/// `EBX`) and the caller's `bytecode` argument in that order and publishes the returned pointer
/// back into the caller's first argument slot. Both pointers may be arbitrary game addresses, so
/// they are only ever read through `read_bytes_exact` below or returned unchanged.
unsafe extern "cdecl" fn select_pixel_shader_bytecode(
    shader_name: *const u8,
    orig_bytecode: *const u8,
) -> *const u8 {
    let Some(profile) = global_region_registry().active_profile() else {
        return orig_bytecode;
    };
    if profile.control_rt_side() == 1024 || shader_name.is_null() {
        return orig_bytecode;
    }
    let mut name = [0u8; COPY_CONTROL_MAP_SHADER_NAME.len()];
    // SAFETY: `read_bytes_exact` copies into an owned stack buffer and returns `false` for any
    // unreadable or partially readable range without dereferencing `shader_name` here.
    if !read_bytes_exact(shader_name as usize, &mut name) || !is_copy_control_map_shader(&name) {
        return orig_bytecode;
    }
    COPY_CONTROL_MAP_FLOAT32_PS30.as_ptr().cast::<u8>()
}

/// Process-lifetime region-engine hook installation report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegionEngineHooks {
    /// Number of `.text` detours and `imm32` operand patches written in this process.
    pub installed: usize,
    /// Number of fail-closed `10.3.6.0` seams verified before the first patch was written.
    pub verified_seams: usize,
    /// Whether `cZoningGrid` inner consumers dispatch to the external chunk buffer.
    ///
    /// Mirrors [`ZONING_GRID_INNER_DISPATCH`]; `false` in this stage.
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

        let eco_va = va(RegionSeam::EcoGameGrid)?;
        let eco_flag_ptr = (&raw const *registry.custom_active_flag()) as usize as u32;
        let eco_stub = prepare_mid_stub(&mut page, eco_va, 12, |code| {
            emit_ecogame_grid_stub(code, scalars.eco_side_pair.as_ptr() as u32, eco_flag_ptr);
        })?;

        let phys_va = va(RegionSeam::TerrainPhysicsFace)?;
        let phys_stub = prepare_mid_stub(&mut page, phys_va, 7, |code| {
            emit_physics_face_stub(code, (&raw const scalars.physics_face) as u32);
        })?;

        let f0_va = va(RegionSeam::BuildMapBlockingF0Reader)?;
        let f0_stub = prepare_mid_stub(&mut page, f0_va, 7, |code| {
            emit_f0_shift_stub(code, (&raw const scalars.f0_shift) as u32);
        })?;

        let stamp_width_va = va(RegionSeam::StampWidth)?;
        let stamp_width_stub = prepare_mid_stub(&mut page, stamp_width_va, 6, |code| {
            emit_stamp_width_stub(
                code,
                (&raw const scalars.side_meters_f32_bits) as u32,
                eco_flag_ptr,
            );
        })?;

        let ps_cache_va = va(RegionSeam::CreatePixelShaderCache)?;
        // `0x00548EBB` is `E8 rel32` calling `0x004224E0` (`(ps_cache_va + 5) + rel32`).
        let orig_rel = std::ptr::read_unaligned((ps_cache_va + 1) as *const i32);
        let orig_create_ps_va = ps_cache_va.wrapping_add(5).wrapping_add(orig_rel as u32);
        let ps_stub_va = page.base as usize + page.offset;
        let ps_stub = prepare_mid_stub(&mut page, ps_cache_va, 5, |code| {
            emit_create_pixel_shader_stub(
                code,
                ps_stub_va as u32,
                orig_create_ps_va,
                select_pixel_shader_bytecode as *const () as usize as u32,
                eco_flag_ptr,
            );
        })?;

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
            patch_imm32(
                va(RegionSeam::StampHalf)? + 4,
                (&raw const scalars.half_extent_bits) as u32,
            ),
        )?;
        apply_hook(
            &mut installed,
            patch_imm32(
                va(RegionSeam::ControlExtentX)? + 2,
                (&raw const scalars.side_meters_f32_bits) as u32,
            ),
        )?;
        apply_hook(
            &mut installed,
            patch_imm32(
                va(RegionSeam::ControlExtentY)? + 2,
                (&raw const scalars.side_meters_f32_bits) as u32,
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

        apply_hook(&mut installed, write_detour_jump(eco_va, 12, eco_stub))?;
        apply_hook(&mut installed, write_detour_jump(phys_va, 7, phys_stub))?;
        apply_hook(&mut installed, write_detour_jump(f0_va, 7, f0_stub))?;
        apply_hook(
            &mut installed,
            write_detour_jump(stamp_width_va, 6, stamp_width_stub),
        )?;
        apply_hook(&mut installed, write_detour_jump(ps_cache_va, 5, ps_stub))?;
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
