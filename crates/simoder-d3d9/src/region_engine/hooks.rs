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
//! The installer writes exactly these 44 bootstrap patches, and
//! [`RegionEngineHooks::installed`] is accumulated from the patches that actually
//! succeed, so the loader report cannot drift from this list:
//!
//! - ten detours: eight that own process state — `cZoningGrid::Init` / `cZoningGrid::Shutdown`
//!   (RAII external chunk buffer), the `cTerrainGfx` `flatScale` setter (the horizontal UV half
//!   extent) and the five `cZoningGrid` inner consumers — plus the two passive load-result
//!   observers `SendRegionLoadResult` / `EndRegionLoad` that emit the shipped
//!   `region-load stage=load-result` diagnostics;
//! - eleven `imm32` operand redirects: the six `cRegionDecals` extent/transform readers, shader
//!   slot `730`, the camera glide constraint, the
//!   `cTerrainGfx` terrain height-cell unit (pinned to the retail F0 tile extent, see below) and
//!   the two `SetupOrthoViewForControlMap` extent readers [`RegionSeam::ControlExtentX`] /
//!   [`RegionSeam::ControlExtentY`] (redirected to the process-owned `side_meters` word);
//! - twenty-two mid-function/entry stubs: the `cEcoGame` grid pair and `PlayArea` mirror, the
//!   `cTerrainGfx` physics face (which sizes the raster `UpdatePhysicsMap` reads, below) and the
//!   `cPhysicsWorld::AddTerrain` collision bounds, the paired `cTerrainHeightMap::Init` height and
//!   normal RTT side pushes (`TerrainHeightRtSide` / `TerrainNormalRtSide`, H6/H7), the region-grid
//!   cell-scale clamp (`TerrainRegionGridScale`, the visible `cTerrainRegion` LOD grid), the
//!   `PointSampleOriginalHeight` coordinate converter and its F0 row stride (the `f0_side`-column
//!   mapping, below), the two terrain `MapBounds` property-pair readers, the four
//!   `cTerrainPage::StampTheMaps` write-back sites (half extent, ortho align X/Y and the
//!   source-width bound), `CreatePixelShaderCache` (the `4 km`..`32 km` `ps_3_0` substitution),
//!   `CreateVertexShaderCache` (the terrain `vs_3_0` control-map UV retarget, including the
//!   inserted `def` that completes the revisions the length-preserving in-memory lane leaves
//!   retail), `D3DXCompileShader` (the runtime `vs_3_0` compiler the grass billboard bypasses the
//!   shader cache with — the seam that retargets the runtime-authored billboard before the
//!   wrapper's inline `CreateVertexShader`), `TerrainRenderScriptInit` (`pathsTopDown` veto), and
//!   `ControlMapRtSide` (the render-target-manager `controlMapRT` record's w/h resolution, which
//!   keeps the shared terrain control map at the configured texel density instead of the retail
//!   `512 px` size that is `16 m/px` on an `8 km` city), plus the two loader-owned entry detours
//!   `TerrainForestTopDownTextures` (`cTerrainForest2::RenderTopDownTreeTextures`,
//!   `RVA 0x007F_FEF0`) and `TerrainPageUpdate` (`cTerrainPage::Update`, `RVA 0x0080_C0C0`), which
//!   invalidate the per-page forest render target after a terrain-context change and one clearing
//!   `EcoMapUpdate` after every `Create` (see
//!   [`super::forest_rt`]);
//! - one IAT pointer slot: `D3DXCompileShaderIat` exchanges the single
//!   `d3dx9_43!D3DXCompileShader` import slot both compile wrappers call, so the pixel wrapper
//!   (`0x0042_2E20`) the seam-28 call site does not cover is reached as well. The IAT seam is
//!   observational: it verifies the live slot against the loaded exporter's `GetProcAddress` result
//!   and forwards every compile untouched;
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
//! The two `PointSampleOriginalHeight` seams are what lets the RCI/zone placement validation read
//! the authored height field: while the two-level city gate holds, the converter call is replaced
//! by [`super::original_height_sample_index`] over `f0_side` samples across `±side_meters / 2`, and
//! the row stride shifts by `log2(f0_side)`; every other context calls the retail converter and
//! executes the retail `shl ecx, 8`, i.e. the retail `256 × 256` `0x03E421F0` contract.
//!
//! # The physics/blocking map
//!
//! Two sites carry the city dimension into the physics chain, and both read profile scalars:
//!
//! - `TerrainPhysicsFace` (`0x007F_7BC9`) sizes the `u16` physics height raster: `0x00BEC970`
//!   stores the side at `[raster+0xC]` and allocates `side² * 2` bytes at `[raster+0x14]`.
//!   `UpdatePhysicsMap` (`0x00BE_C1B0`) reads that stored side and derives its two integer strides
//!   from it — `physicsFace / ecoSide` (cells per Eco cell) and `controlMap4Cpu.width /
//!   physicsFace` (control-map samples per cell) — so the map's cell count and stride follow the
//!   profile without any further `.text` constant.
//! - `CollisionAddTerrain` (`0x0028_ABF1`) sets the `cPhysicsWorld::AddTerrain` extents box from
//!   the terrain-config properties; the stub widens its horizontal half extent to
//!   `side_meters / 2`, so the Bullet height field the placement raycasts hit covers the whole
//!   custom city instead of the retail `±1024 m` square. This is the one seam gated on the
//!   profile level alone: it runs in `cGraphicsGame::StartGame` before `cEcoGame::InitGame`
//!   publishes the city environment, so the two-level gate would always be closed here (see the
//!   emitted stub's docs and `docs/architecture/region-engine.md` for the trade-off). The
//!   `CreateVertexShaderCache` seam uses the profile level plus the published-city check *when the
//!   city environment is already known*, because the cold shader-item load also precedes
//!   `InitGame`; its gate is emitted by [`stubs::emit_create_vertex_shader_stub`].
//!
//! The **vertical** span is not a city dimension and no site scales it: `cPhysicsWorld::AddTerrain`
//! keeps the retail `2048` z extent and `UpdatePhysicsMap` keeps dividing by the retail
//! `[0x0103E884] = 2048.0f` height span, which is also the authored height contract
//! (`z = word / 65535 * 2048 - 1024`). The `maxScale` setter that writes that cell is deliberately
//! left unpatched so all three height decoders keep the same retail span; only the raster's
//! *cell count* and the collision box's *x/y extents* are profile-derived. The raster decode
//! constants `[0x00DA46D8] = 2048/255`, `[0x00DA46D4] = 2048/255²` and `[0x00CFA0E8] = 65535.0f`
//! therefore stay retail as well, and the height scale cancels against the BVH z extent only
//! because both are `2048`.
//!
//! # Verified but not patched
//!
//! The other 7 of the 51 [`RegionSeam`] entries are resolved and prefix-checked only. They are
//! inventory and verification anchors, not silent no-ops: `TerrainSlot658` (a constant-buffer
//! slot id, not a dimension), `UpdatePhysicsMap` (both divisors are derived from patched runtime
//! fields, so it needs no site), `TerrainGfxFillFromProps`, `ZoningGameInitCall`,
//! `CombineEcomapsForActiveLayer`, `TerrainMaxScaleSetter` (the written cell is the **vertical**
//! height span; it must stay the retail `2048.0f` because the authored height contract, the F0
//! sampler decode and the Bullet `AddTerrain` z extent all assume it — substituting the horizontal
//! city side made the three decoders disagree) and `StampTheMaps` `StampPageUnit` (the destination
//! page rect is the fixed `2048 m` lattice, so the site must always execute the retail
//! `mulss xmm2, [0xD23738]`; the city-side substitution squeezed the city surface into a page).
//! See `docs/architecture/region-engine.md` for the split.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::c_void;
use std::ptr::{copy_nonoverlapping, write_unaligned};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

use parking_lot::Mutex;

use super::save_environments::{
    AliasStateLayout, alias_state_layout, alias_state_layout_for_alias_sharing,
    saved_city_states_for_environment,
};
use super::save_root::simcity_save_root;
use super::shader_ps30::{
    COPY_CONTROL_MAP_PROGRAM_SLOT_LEN, COPY_CONTROL_MAP_RECORD_SAMPLE_LEN,
    copy_control_map_control_side_for_runtime, copy_control_map_name_offset,
    copy_control_map_program_kind, shader_patch_enabled, validated_copy_control_map_ptr,
};
use super::{
    StateEnvironmentLayout, global_region_registry, global_zoning_grid_manager,
    original_height_sample_index,
};
use crate::hooks::seams::{RegionSeam, ResolvedRegionSeams};
use crate::shader_bytecode::{
    BillboardRewrite, HEIGHT_MAP_UV_MARKER, INV_2048_BITS, RewriteMechanism,
    TerrainControlMapRewrite, VS_3_0_VERSION_TOKEN, rewrite_grass_billboard_uv,
    rewrite_terrain_control_map_uv, vs30_legality_error,
};
use crate::win32_hook_util::read_bytes_exact;
use crate::win32_memory::{PAGE_EXECUTE_READWRITE, PageProtectGuard};
use crate::win32_pointer_slot::with_slot_protection;

static INSTALL_MUTEX: Mutex<()> = Mutex::new(());
static HOOKS_INSTALLED: AtomicBool = AtomicBool::new(false);
/// `.text` detours, mid-function stubs and `imm32` operand patches written by the first successful
/// installation.
static INSTALLED_HOOK_COUNT: AtomicUsize = AtomicUsize::new(0);
/// Dormant free-entry adapters installed immediately after the fixed-base batch in the same
/// loader bootstrap. Bounded by the three free-entry targets and installed once per process.
static FREE_ENTRY_ADAPTER_COUNT: OnceLock<usize> = OnceLock::new();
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
// SAFETY: Caller guarantees `imm_va` points to a writable 4-byte immediate/displacement operand in a validated `.text` window, protected through the slot writer lock.
unsafe fn patch_imm32(imm_va: u32, value: u32) -> Result<(), String> {
    with_slot_protection(|| {
        let ptr = imm_va as *mut u8;
        // SAFETY: Caller verified `imm_va` is a 4-byte operand in live `.text`.
        let _guard =
            unsafe { PageProtectGuard::enter(ptr.cast::<c_void>(), 4, PAGE_EXECUTE_READWRITE) }?;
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
// SAFETY: `site` must point to `stolen_len` verified position-independent bytes in `.text`; the caller holds the slot writer lock and validates the target before patching.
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
// SAFETY: `site` must point to `stolen_len` (>= 5) verified position-independent bytes in `.text`, and `page` must own a sealed executable trampoline page.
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
type ZoningGridPolyQueryFn =
    unsafe extern "thiscall" fn(usize, usize, usize, usize, usize) -> usize;
type ZoningGridParcelQueryFn = unsafe extern "thiscall" fn(usize, usize, usize, usize) -> usize;

static ORIG_ZONING_INIT: OnceLock<ZoningGridInitFn> = OnceLock::new();
static ORIG_ZONING_SHUTDOWN: OnceLock<ZoningGridShutdownFn> = OnceLock::new();
static ORIG_ZONING_REMOVE_PARCEL: OnceLock<ZoningGridRemoveParcelFn> = OnceLock::new();
static ORIG_ZONING_POINT_QUERY: OnceLock<ZoningGridPointQueryFn> = OnceLock::new();
static ORIG_ZONING_ADD_OR_UPDATE: OnceLock<ZoningGridAddOrUpdateParcelFn> = OnceLock::new();
static ORIG_ZONING_POLY_QUERY: OnceLock<ZoningGridPolyQueryFn> = OnceLock::new();
static ORIG_ZONING_PARCEL_QUERY: OnceLock<ZoningGridParcelQueryFn> = OnceLock::new();
static ORIG_TERRAIN_SCALE: OnceLock<TerrainScaleSetterFn> = OnceLock::new();

/// Read a little-endian `u32` through the bounded memory helper.
fn read_u32_at(address: usize) -> Option<u32> {
    let mut raw = [0u8; 4];
    read_bytes_exact(address, &mut raw).then(|| u32::from_le_bytes(raw))
}

/// Read one byte through the bounded memory helper.
fn read_u8_at(address: usize) -> Option<u8> {
    let mut raw = [0u8; 1];
    read_bytes_exact(address, &mut raw).then_some(raw[0])
}

type SendRegionLoadResultFn = unsafe extern "stdcall" fn(u32) -> u32;
type EndRegionLoadFn = unsafe extern "thiscall" fn(usize, u32, u32) -> u32;
type ForestTopDownTexturesFn = unsafe extern "thiscall" fn(usize, u32, u32);
type TerrainPageUpdateFn = unsafe extern "thiscall" fn(usize, u32, u32);

static ORIG_SEND_REGION_LOAD_RESULT: OnceLock<SendRegionLoadResultFn> = OnceLock::new();
static ORIG_END_REGION_LOAD: OnceLock<EndRegionLoadFn> = OnceLock::new();
static ORIG_FOREST_TOP_DOWN_TEXTURES: OnceLock<ForestTopDownTexturesFn> = OnceLock::new();
static ORIG_TERRAIN_PAGE_UPDATE: OnceLock<TerrainPageUpdateFn> = OnceLock::new();

/// Native instance-gate adopter: activate the profile provisioned for the state being initialized.
///
/// The emitted `cEcoGame::InitGame` gate publishes `[cEcoGame+0x3D4]` into
/// [`super::ActiveRegionScalars::city_environment`] and then calls this slot, so the adopter reads
/// the just-published word instead of receiving an argument (the emitted call stays a bare
/// `call dword ptr [slot]`). A UI-click load never runs the native host's
/// `publish_load_dispatch_city_scope`, so this is the earliest point the engine names the loaded
/// city's environment; activating its provisioned profile here lets the gate apply the custom
/// dimensions instead of replaying retail and failing the state read.
///
/// It only ever *activates* a provisioned custom environment; an unprovisioned id leaves the
/// registry untouched and the gate below fails closed, so a vanilla city still replays retail and
/// never inherits the previous city's dimensions.
///
/// # Safety
///
/// Only reachable from the emitted gate on the game thread. All general-purpose registers and
/// `EFLAGS` are saved around the call, the function reads only Simoder's atomics and registry, and
/// it never calls back into retail game code.
// SAFETY: Emitted `cdecl` detour target with no arguments; reached only through the verified `E9` detour and touches only Simoder atomics and registry.
unsafe extern "cdecl" fn adopt_state_environment_from_state_header() {
    let registry = global_region_registry();
    // Every `cEcoGame::InitGame` is a city ↔ region terrain-context transition. Request one
    // forest top-down invalidation generation so the next render pass forces every active page's
    // EcoMap to be re-stamped and its forest render target re-baked (with a clear) from the new
    // context.
    super::forest_rt::request_forest_rebake();
    // Registered list captured once for the refusal and the deferred failure attribution below; a
    // registry edit cannot change the list mid-`InitGame` (both run on the game thread).
    let registered = registry.registered_environment_ids();
    // Every `cEcoGame::InitGame` starts a new load epoch, so the production gate diagnostics can
    // rate-limit themselves to one line per gate identity (and one acceptance line) per load even
    // though the process-wide gate sites run dozens of times after this point.
    let _ = super::gate_log::begin_load();
    // Pending refusal/cause belong to the load epoch that set them; a new `InitGame` starts fresh.
    super::load_diagnostics::clear_pending_load_causes();
    let environment = registry
        .active_scalars()
        .city_environment
        .load(Ordering::Acquire);
    // A declared-region alias provisioned on more than one profile (the Schema-4 donor site-0
    // group `0x6BEC5DFF` used by every installed region) cannot identify one region's profile.
    // Its site-0 state must keep the retail layout and leave the active city's profile, scope,
    // side, UV upload and chunk space untouched.
    let shared_alias = registry.state_environment_is_shared_alias(environment);
    // Capture both sides of the scope publication for the diagnostics line: a failed load must
    // name the previous city's scope and the one this instance gate published. The mapping
    // is resolved before the adoption because an accepted region alias publishes its **owning
    // profile's** city environment, so the line must name both ids.
    let scope_previous = registry.city_scope();
    let owner = registry.state_environment_owner(environment);
    // A declared `2 km` custom city is dimensionally vanilla yet still a custom environment: the
    // adopter must accept it (and decide its alias layout) so the emitted gate opens and the
    // authored state is not read under the retail replay path. A plain registered vanilla profile
    // stays non-custom (`state_environment_is_custom` is false).
    let owner_is_custom = registry.state_environment_is_custom(environment);
    // Crash guard: an unregistered state environment is only
    // safe to fall back to retail when the saved state is retail-sized (`128 x 128` maps). The
    // state header cannot expose the map side at `InitGame`; read the matching saved city states
    // from disk (same bounded walk as `alias_state_layout`). Any custom-size match means loading
    // the state under vanilla dims would crash the engine, so the load is refused instead.
    // Side effects (record + ring + pending refusal + pending cause) happen inside
    // `refuse_unknown_custom_state`; the `Some` value only gates the deferred attribution below so
    // the refusal identity is not overwritten by the generic state-header cause.
    let refused_custom_state = if owner.is_none() && environment != 0 && !shared_alias {
        simcity_save_root().and_then(|save_root| {
            let mut custom = saved_city_states_for_environment(save_root, environment)
                .into_iter()
                .filter_map(|saved| {
                    let side = super::load_diagnostics::unknown_custom_state_side(
                        environment,
                        false,
                        saved.first_map_side,
                    )?;
                    Some((saved, side))
                })
                .collect::<Vec<_>>();
            custom.sort_by_key(|(saved, side)| (saved.region, saved.city, *side));
            custom.pop().map(|(saved, side)| {
                super::load_diagnostics::refuse_unknown_custom_state(
                    environment,
                    side,
                    Some(saved.region),
                    Some(saved.city),
                    &registered,
                )
            })
        })
    } else {
        None
    };
    if shared_alias {
        let runtime = crate::proxy_ffi::global_simoder_runtime();
        let active_region = crate::win32_ui_sync::last_load_dispatch_region().or_else(|| {
            runtime
                .active_region()
                .and_then(|id| id.trim().parse::<u32>().ok())
                .filter(|id| *id != 0)
        });
        let decision = alias_state_layout_for_alias_sharing(
            simcity_save_root(),
            environment,
            active_region,
            true,
            std::time::SystemTime::now(),
        );
        // An existing saved profile-side site-0 state (for example the 8 km SuperFlat region 67
        // whose site-0 state carries 512-side maps) must still be read at its serialized side. A
        // fresh/short state stays on the retail layout; a non-authoritative
        // `NewestRegionState` never selects the shared alias so a fresh 4 km region can never pick
        // up another region's 8 km state. The preparation never
        // publishes a scope, defers a UV upload or switches the chunk renderer world space.
        let site_layout = registry.prepare_shared_alias_site_state(
            environment,
            decision.observed_side,
            decision.source,
        );
        let side_text = decision
            .observed_side
            .map_or_else(|| "unknown".to_string(), |side| side.to_string());
        let active_text = decision
            .active_region
            .map_or_else(|| "none".to_string(), |region| region.to_string());
        let (expected_side, site_suffix) = match site_layout {
            super::profile::SharedAliasSiteLayout::Retail => ("retail".to_string(), String::new()),
            super::profile::SharedAliasSiteLayout::ActiveProfile
            | super::profile::SharedAliasSiteLayout::ProvisionedProfile => (
                side_text.clone(),
                format!(" site0={}", site_layout.as_str()),
            ),
        };
        crate::win32_loader::emit_log(
            simoder_core::LogLevel::Info,
            simoder_core::LogSourceType::Loader,
            "simoder.region",
            &format!(
                "region-alias layout={} state_side={side_text} expected_side={expected_side} \
                 source={} env=0x{environment:08X} profile=shared alias=0x{environment:08X} \
                 active_region={active_text}{site_suffix}",
                decision.layout.as_str(),
                decision.source.as_str(),
            ),
        );
        return;
    }
    // A custom region's site-0 state is either the fresh `128 x 128` package bootstrap or a saved
    // state with the profile's `eco_side` maps. Resolve which one is on disk before adopting the
    // state environment so a freshly created region keeps its region instance retail and the
    // following city instance opens the profile.
    let alias_decision = owner.as_ref().and_then(|(profile_env, profile)| {
        (u64::from(environment) != *profile_env && owner_is_custom).then(|| {
            let runtime = crate::proxy_ffi::global_simoder_runtime();
            let active_region = crate::win32_ui_sync::last_load_dispatch_region().or_else(|| {
                runtime
                    .active_region()
                    .and_then(|id| id.trim().parse::<u32>().ok())
                    .filter(|id| *id != 0)
            });
            let decision = alias_state_layout(
                simcity_save_root(),
                environment,
                active_region,
                std::time::SystemTime::now(),
            );
            (decision, *profile_env, profile.eco_side())
        })
    });
    let layout = match alias_decision {
        Some((decision, _, _)) => match decision.layout {
            AliasStateLayout::Bootstrap => StateEnvironmentLayout::AliasBootstrap,
            AliasStateLayout::Profile => StateEnvironmentLayout::Profile,
            // A shared alias is handled by the early return above; keep the fallback retail.
            AliasStateLayout::SharedRetail => StateEnvironmentLayout::AliasBootstrap,
        },
        None => StateEnvironmentLayout::Profile,
    };
    // Whether this state header's environment was accepted for the profile layout; an accepted
    // custom environment publishes the owning profile's scope below, anything else clears it.
    let accepted = layout == StateEnvironmentLayout::Profile && owner_is_custom;
    // Deferred load-failure attribution: the adopter runs in the shipped build before any
    // per-map read, so it is the first place that knows whether the state-header environment was
    // accepted. A custom-size refusal already stored its own cause + `outcome=refuse` record above;
    // otherwise an absent environment (`no-environment-source`) or an unregistered environment
    // (`unknown-state-environment`) is stored as a pending cause with the registered list. It is
    // **not** logged here: a retail-size or map-less state with an unregistered environment falls
    // back quietly (false-positive WARN fix — `city-scope custom=false …
    // reason=environment-unregistered` already explains it), and only a failed `load-result` record
    // consumes the cause and names it. A registered environment (accepted or a deliberate vanilla
    // replay) stores nothing.
    if refused_custom_state.is_none()
        && let Some(cause) =
            super::load_diagnostics::state_header_failure_cause(environment, accepted, &registered)
    {
        super::load_diagnostics::set_pending_load_cause(cause);
    }
    let mapping = match &owner {
        Some((profile_env, profile)) => {
            let alias = if u64::from(environment) == *profile_env {
                "none".to_string()
            } else {
                format!("0x{environment:08X}")
            };
            format!(
                "alias={alias} profile_env=0x{profile_env:08X} side={} variant={}",
                profile.side_meters(),
                profile.layer_variant(),
            )
        }
        None => "alias=none profile_env=none".to_string(),
    };
    if let Some((decision, profile_env, expected_side)) = alias_decision {
        let side_text = decision
            .observed_side
            .map_or_else(|| "unknown".to_string(), |side| side.to_string());
        let active_text = decision
            .active_region
            .map_or_else(|| "none".to_string(), |region| region.to_string());
        crate::win32_loader::emit_log(
            simoder_core::LogLevel::Info,
            simoder_core::LogSourceType::Loader,
            "simoder.region",
            &format!(
                "region-alias layout={} state_side={side_text} expected_side={expected_side} \
                 source={} env=0x{environment:08X} profile=0x{profile_env:08X} \
                 alias=0x{environment:08X} active_region={active_text}",
                decision.layout.as_str(),
                decision.source.as_str(),
            ),
        );
    }
    let profile = registry.adopt_state_environment_with_layout(environment, layout);
    // The adopter runs before the emitted gate compares and has just published/adopted the state
    // environment, so the registry words are exactly the ones the gate tests: re-running the
    // decision here names the branch a successful load takes, once per load.
    super::gate_log::log_instance_gate_accept();
    let scope_current = registry.city_scope();
    let scope_text = |scope: Option<u32>| {
        scope.map_or_else(|| "none".to_string(), |value| format!("0x{value:08X}"))
    };
    // An accepted state environment publishes the owning profile's scope (activation, or an
    // idempotent confirmation of a scope that was cleared since); anything else clears it.
    let (reason, side, adopted_profile) = if accepted {
        let reason = if profile.is_some() {
            "instance-gate-adoption"
        } else {
            "instance-gate-confirmed"
        };
        (
            reason,
            owner
                .as_ref()
                .map_or(super::profile::VANILLA_CITY_SIDE_METERS, |(_, profile)| {
                    profile.side_meters()
                }),
            owner.as_ref().map(|(_, profile)| *profile),
        )
    } else {
        (
            "instance-gate-cleared",
            super::profile::VANILLA_CITY_SIDE_METERS,
            None,
        )
    };
    let world_environment = super::activation::city_world_environment(
        environment,
        owner.as_ref().map(|(profile_env, _)| *profile_env),
    );
    if scope_previous == scope_current {
        // Re-initializing the already-active custom region (for example Play from Region View after
        // the region map adopted the profile scope) publishes the same scope, so no `city-scope`
        // line is due; the chunk renderer and reserved uniform scope must still return to City
        // space. The state header's environment may be the profile's
        // declared alias rather than the profile environment itself; accepting the instance gate
        // is what permits the city load, so the switch must not depend on `environment` equalling
        // the profile environment.
        if accepted {
            let is_custom = registry.is_city_scope_custom();
            crate::region_engine::region_uv::defer_city_scope(is_custom, side);
            crate::chunk_renderer::runtime::switch_world_space(
                crate::chunk_renderer::ChunkWorldSpace::City {
                    environment: world_environment,
                    side_meters: side,
                },
                adopted_profile.as_ref(),
                "instance-gate",
            );
        }
        return;
    }
    let is_custom = registry.is_city_scope_custom();
    // Defer constant-bank upload to the D3D9 render thread (`AUD-D3D9-M4`): never invoke
    // `IDirect3DDevice9::SetVertexShaderConstantF` synchronously from `cEcoGame::InitGame`.
    crate::region_engine::region_uv::defer_city_scope(is_custom, side);
    crate::chunk_renderer::runtime::switch_world_space(
        crate::chunk_renderer::ChunkWorldSpace::City {
            environment: world_environment,
            side_meters: side,
        },
        adopted_profile.as_ref(),
        "instance-gate",
    );
    crate::win32_loader::emit_log(
        simoder_core::LogLevel::Info,
        simoder_core::LogSourceType::Loader,
        "simoder.region",
        &format!(
            "city-scope custom={} env=0x{environment:08X} side={side} source=state-header \
             reason={reason} {mapping} scope_prev={} scope_new={} scope_source=instance-gate",
            is_custom,
            scope_text(scope_previous),
            scope_text(scope_current),
        ),
    );
}

/// Mark every active `cTerrainPage` forest target dirty for a requested terrain-context change.
///
/// Walks the live page list through the verified offsets from
/// [`super::forest_rt`] (`[forest+0xf4]` region pointer, `region+0x23440` list sentinel, node next
/// at `+0x0`, page at `+0x8`) and sets each active page's dirty byte (`page+0x54`, proven by
/// `cTerrainPage::Update` `0x0080_C0C0`) when it is currently zero. Every read is bounded through
/// [`read_bytes_exact`]; the page-list walk is capped at
/// [`super::forest_rt::PAGE_LIST_WALK_GUARD`] nodes and stops at the first unreadable node
/// (earlier writes remain applied). This runs only once per requested context generation, never on
/// the steady-state per-frame path. Only `global_region_registry().is_custom_active()` callers
/// invoke it, so a vanilla session keeps the retail stage machine unchanged.
///
/// # Safety
///
/// Runs on the game's render thread from the entry detours on `cTerrainForest2::RenderTopDownTreeTextures`
/// or `cTerrainPage::Update`; the page and list pointers belong to the live engine pool and are
/// only written after a bounded read proved the dirty byte address is mapped.
// SAFETY: `forest` must be a live `cForest` object; page and list pointers are read only after bounded mapped-memory checks before any write.
unsafe fn mark_forest_pages_dirty(forest: usize) -> usize {
    use super::forest_rt::{
        PAGE_DIRTY_OFFSET, PAGE_LIST_NEXT_OFFSET, PAGE_LIST_OFFSET, PAGE_LIST_PAGE_OFFSET,
        PAGE_LIST_WALK_GUARD, PAGE_LOAD_STAGE_OFFSET, TERRAIN_REGION_POINTER_OFFSET,
        forest_page_needs_dirty,
    };

    let Some(region) =
        read_u32_at(forest.wrapping_add(TERRAIN_REGION_POINTER_OFFSET)).map(|value| value as usize)
    else {
        return 0;
    };
    if region == 0 {
        return 0;
    }
    let sentinel = region.wrapping_add(PAGE_LIST_OFFSET);
    let Some(mut node) = read_u32_at(sentinel).map(|value| value as usize) else {
        return 0;
    };
    let mut walked = 0usize;
    let mut marked = 0usize;
    while node != 0 && node != sentinel && walked < PAGE_LIST_WALK_GUARD {
        walked += 1;
        let Some(next) =
            read_u32_at(node.wrapping_add(PAGE_LIST_NEXT_OFFSET)).map(|value| value as usize)
        else {
            break;
        };
        let Some(page) =
            read_u32_at(node.wrapping_add(PAGE_LIST_PAGE_OFFSET)).map(|value| value as usize)
        else {
            break;
        };
        if page != 0 {
            let Some(stage) = read_u32_at(page.wrapping_add(PAGE_LOAD_STAGE_OFFSET)) else {
                break;
            };
            if forest_page_needs_dirty(stage, true) {
                let dirty = page.wrapping_add(PAGE_DIRTY_OFFSET);
                match read_u8_at(dirty) {
                    Some(0) => {
                        // SAFETY: The bounded read above proved `dirty` is a mapped byte in the
                        // active game page; this runs on the render thread that owns the page list.
                        unsafe { write_unaligned(dirty as *mut u8, 1) };
                        marked += 1;
                    }
                    Some(_) => {}
                    None => break,
                }
            }
        }
        node = next;
    }
    marked
}

/// Entry detour for `cTerrainForest2::RenderTopDownTreeTextures` (`RVA 0x007F_FEF0`).
///
/// Applies a requested terrain-context generation once and marks every active page dirty. The
/// steady-state pass does no memory reads: when no generation is pending it only forwards the
/// verified `__thiscall` call to the retail trampoline. Stage-7 `Create` marking is owned by
/// [`observe_terrain_page_update`], so a `Create` is still followed by one clearing `EcoMapUpdate`.
///
/// # Safety
///
/// Only reachable through the loader's verified `E9` detour on the live `10.3.6.0` image, on the
/// game's render thread. The receiver and both stack arguments are forwarded unchanged to the
/// trampoline, which replays the verified six-byte prologue and returns through the retail
/// epilogue.
// SAFETY: Detour target invoked with the verified `thiscall` receiver and two stack arguments; `this` is a live terrain object and the trampoline replays the verified six-byte prologue.
unsafe extern "thiscall" fn observe_forest_top_down_textures(this: usize, arg1: u32, arg2: u32) {
    if global_region_registry().is_custom_active()
        && let Some(generation) = super::forest_rt::take_forest_rebake_generation()
    {
        // SAFETY: `this` is the live `cTerrainForest2` receiver of the verified `10.3.6.0`
        // entry and runs on the render thread that owns the active page list; the helper
        // validates every pointer through bounded reads before writing a page dirty byte.
        let marked = unsafe { mark_forest_pages_dirty(this) };
        crate::win32_loader::emit_log(
            simoder_core::LogLevel::Info,
            simoder_core::LogSourceType::Loader,
            "simoder.region",
            &format!("REGION_FOREST rebake generation={generation} pages_marked={marked}"),
        );
    }
    if let Some(original) = ORIG_FOREST_TOP_DOWN_TEXTURES.get().copied() {
        // SAFETY: The trampoline replays the verified retail prologue and is entered with the
        // receiver and both original stack arguments unchanged.
        unsafe { original(this, arg1, arg2) };
    }
}

/// Entry detour for `cTerrainPage::Update` (`RVA 0x0080_C0C0`).
///
/// Marks a page that is about to advance out of load stage `7` (`Create`) with the dirty byte
/// `page+0x54`, so after `Create` the existing `cTerrainPage::Update` stage `9` branch triggers
/// `StampTheMaps` and the clearing `RenderTopDownTextureForEcoMapUpdate`. The retail stage machine
/// then runs unchanged through the trampoline.
///
/// # Safety
///
/// Only reachable through the loader's verified `E9` detour on the live `10.3.6.0` image, on the
/// game's render thread. The receiver and both stack arguments are forwarded unchanged to the
/// trampoline, which replays the verified six-byte prologue and returns through `ret 8`.
// SAFETY: Detour target invoked with the verified `thiscall` receiver and two stack arguments; `this` is a live terrain page and the trampoline replays the verified prologue with `ret 8`.
unsafe extern "thiscall" fn observe_terrain_page_update(this: usize, arg1: u32, arg2: u32) {
    use super::forest_rt::{PAGE_DIRTY_OFFSET, PAGE_LOAD_STAGE_OFFSET, forest_page_needs_dirty};

    if global_region_registry().is_custom_active() {
        // SAFETY: `this` is the live `cTerrainPage` receiver passed in ECX to the verified
        // `10.3.6.0` `cTerrainPage::Update` entry; `+0x44` is its verified u32 load-stage field and
        // `+0x54` its verified dirty byte. Both are direct in-process accesses on the same render
        // thread (no syscall on the per-frame path).
        let stage = unsafe {
            std::ptr::read_unaligned(this.wrapping_add(PAGE_LOAD_STAGE_OFFSET) as *const u32)
        };
        if forest_page_needs_dirty(stage, false) {
            // SAFETY: Same live receiver and verified dirty-byte offset; the page is owned by
            // the render thread until the retail Update body runs below.
            unsafe {
                write_unaligned(this.wrapping_add(PAGE_DIRTY_OFFSET) as *mut u8, 1);
            }
        }
    }
    if let Some(original) = ORIG_TERRAIN_PAGE_UPDATE.get().copied() {
        // SAFETY: The trampoline replays the verified retail prologue and is entered with the
        // receiver and both original stack arguments unchanged.
        unsafe { original(this, arg1, arg2) };
    }
}

/// Passive `SC::cGameAppMode::SendRegionLoadResult` observer.
///
/// Installed as an entry detour that forwards the verified `stdcall` argument to the trampoline and
/// emits the mapped `region-load stage=load-result` line through
/// [`super::load_diagnostics::emit_load_result_line`] (`0` -> `10013`, `3` -> `100142`, every other
/// result -> `10014` + telemetry `102`).
///
/// # Safety
///
/// Only reachable through the emitted `E9` detour: the verified `stdcall` argument and return
/// convention (`ret 4`) are preserved, and the trampoline replays the verified entry.
// SAFETY: Emitted `E9` detour target with the verified `stdcall` `(u32) -> u32` (`ret 4`) contract; arguments and return value are passed through unchanged.
unsafe extern "stdcall" fn observe_send_region_load_result(result: u32) -> u32 {
    // A refused custom-size state must take the game's load-failure path (`result=1` -> message
    // `10014` + telemetry `102`) instead of entering the city; both load-result seams peek the
    // current load epoch's pending refusal so whichever fires first reports the same failure.
    let pending = super::load_diagnostics::pending_load_refusal();
    let result = super::load_diagnostics::load_result_for_refusal(result, pending.as_ref());
    let output = match ORIG_SEND_REGION_LOAD_RESULT.get().copied() {
        // SAFETY: The trampoline reproduces the verified retail entry for the forwarded argument.
        Some(original) => unsafe { original(result) },
        None => 0,
    };
    super::load_diagnostics::emit_load_result_line(
        result,
        pending
            .as_ref()
            .and_then(|refusal| refusal.region_id)
            .or_else(crate::win32_ui_sync::last_load_dispatch_region),
        pending.as_ref().and_then(|refusal| refusal.city_uid),
    );
    output
}

/// Passive `SC::cGameAppMode::EndRegionLoad` observer.
///
/// The outer load boundary forwards its first argument to `SendRegionLoadResult`; observing both
/// seams ensures the mapped result line is still emitted if that forwarding changes. The bounded
/// `(load epoch, region, result)` ledger in [`super::load_diagnostics`] keeps the pair to one line
/// per load.
///
/// # Safety
///
/// Only reachable through the emitted `E9` detour: the verified `thiscall` receiver, two stack
/// arguments and `ret 8` convention are preserved, and the trampoline replays the entry.
// SAFETY: Emitted `E9` detour target with the verified `thiscall` `(this, u32, u32) -> u32` (`ret 8`) contract; receiver and arguments come from the retail caller.
unsafe extern "thiscall" fn observe_end_region_load(this: usize, result: u32, flag: u32) -> u32 {
    let pending = super::load_diagnostics::pending_load_refusal();
    let result = super::load_diagnostics::load_result_for_refusal(result, pending.as_ref());
    let output = match ORIG_END_REGION_LOAD.get().copied() {
        // SAFETY: The trampoline reproduces the verified retail entry for the forwarded arguments.
        Some(original) => unsafe { original(this, result, flag) },
        None => 0,
    };
    super::load_diagnostics::emit_load_result_line(
        result,
        pending
            .as_ref()
            .and_then(|refusal| refusal.region_id)
            .or_else(crate::win32_ui_sync::last_load_dispatch_region),
        pending.as_ref().and_then(|refusal| refusal.city_uid),
    );
    output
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
// SAFETY: Emitted `E9` detour target with the verified `thiscall` `cZoningGrid::Init` layout (`ECX = this` plus five `f32` stack arguments); `this` is a live `cZoningGrid`.
unsafe extern "thiscall" fn hook_zoning_grid_init(
    this: usize,
    min_x: f32,
    min_z: f32,
    max_x: f32,
    max_z: f32,
    chunk_size: f32,
) -> usize {
    if let Some(profile) = global_region_registry().active_city_scope_profile() {
        let _ = global_zoning_grid_manager().allocate_for_grid(this, min_x, min_z, &profile);
    } else {
        let _ = global_zoning_grid_manager().release_grid(this);
    }
    let Some(orig) = ORIG_ZONING_INIT.get().copied() else {
        return this;
    };
    // SAFETY: Forwards exact `thiscall` arguments to the verified `cZoningGrid::Init` trampoline.
    unsafe { orig(this, min_x, min_z, max_x, max_z, chunk_size) }
}

/// `cZoningGrid::Shutdown` detour: deterministically release the external chunk buffer for `this`.
///
/// # Safety
///
/// Only reachable through the emitted `E9` detour with `ECX = this`, a live `cZoningGrid`
/// instance whose external buffer (if any) belongs to [`global_zoning_grid_manager`].
// SAFETY: Emitted `E9` detour target with the verified `thiscall` `cZoningGrid::Shutdown` layout; `this` is a live `cZoningGrid` whose buffer ownership is tracked by the grid manager.
unsafe extern "thiscall" fn hook_zoning_grid_shutdown(this: usize) {
    let _ = global_zoning_grid_manager().release_grid(this);
    if let Some(orig) = ORIG_ZONING_SHUTDOWN.get().copied() {
        // SAFETY: Forwards `ECX` to the verified `cZoningGrid::Shutdown` trampoline.
        unsafe { orig(this) };
    }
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
// SAFETY: `grid` is a live `ExternalZoningGrid` owned by the caller and `parcel` is the live `cLotParcel` passed to `RemoveParcel`; field reads are non-null checked.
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
                store.free(slot as u32);
            }
        } else {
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
// SAFETY: Emitted `E9` detour target with the verified `thiscall` `cZoningGrid::RemoveParcel` layout; `this` and `parcel` are the live retail receiver and `cLotParcel*`.
unsafe extern "thiscall" fn hook_zoning_grid_remove_parcel(this: usize, parcel: usize) {
    let dispatched = global_zoning_grid_manager()
        .with_grid_mut(this, |grid| {
            // SAFETY: `parcel` is the caller's live `cLotParcel`.
            unsafe { remove_parcel_from_grid(grid, parcel) };
        })
        .is_some();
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
/// `point` is the caller's `Vec2` (two `f32`), `out` receives up to `max_results` **retail lot-parcel
/// element ids** — the `[cLotParcel + 0x10]` values captured at insert, exactly what retail writes
/// (`0x0086_07AF`..`0x0086_07B5`) — and the returned value is the collected count, the retail
/// `PointQuery` shape (`0x4605AC`..`0x4605C8` read the point; `0x4607B2` writes the ids).
///
/// # Safety
///
/// `point` must point to two live `f32`, and `out` to `max_results` writable `u32` slots.
// SAFETY: `point` addresses two live `f32` values and `out` addresses `max_results` writable `u32` slots, as guaranteed by the caller.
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
// SAFETY: Emitted `E9` detour target with the verified `thiscall` `PointQuery` layout; `this`, `point`, `max_results`, and `out` are the live retail arguments.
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
// SAFETY: `container` must be the live `[0xFE1400]` container; `index` is bounds-checked before reading through the container layout.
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
// SAFETY: Caller guarantees `addr` is a readable four-byte location in the game process.
unsafe fn read_f32(addr: usize) -> f32 {
    // SAFETY: The caller guarantees `addr` is readable.
    unsafe { std::ptr::read_unaligned(addr as *const f32) }
}

/// Place or move `parcel` in the external chunk storage (`AddOrUpdateParcel`).
///
/// The **retail lot-parcel element id** is `[cLotParcel + 0x10]`: retail copies it verbatim into the
/// chunk element's id word (`0x0086_1843`..`0x0086_1854`) and `PointQuery` emits it verbatim into the
/// caller's output (`0x0086_07AF`..`0x0086_07B5`). The hover resolver then indexes
/// `[cZoningGame + 0x54]` by `id * 0x4C` (`0x006E_3AA0`), so the store must keep this value and never
/// substitute a cell/chunk number. The create path assigns the id as the parcel-table element index
/// (`0x006F_0920`: `[table + slot * 0x4C + 0x10] = slot`), and every re-registration — including the
/// save-reload parcel restore — calls this consumer again with the live value.
///
/// Resolves the parcel's four corner indices (`cLotParcel + 0x00..+0x0C`) through the retail
/// container, takes their AABB, drops the previous placement, and inserts the parcel id either in
/// the chunk that contains the AABB minimum or — when the span exceeds the grid cell size
/// (`[this + 0x718]`, the oversized branch at `0x0086_2098`) — in the off-grid store. The AABB is
/// captured alongside the id so the point query can reject parcels that do not contain the point.
/// The parcel's `mChunkId` / `mSlot` (`+0x44` / `+0x48`) are updated to match.
///
/// # Safety
///
/// `this` must be the live `cZoningGrid` and `parcel` the live `cLotParcel` the retail caller passed.
// SAFETY: `grid` is live, `this` is the live `cZoningGrid`, `parcel` is the live `cLotParcel`, and the global container pointer is read from the verified `0x00FE1400` slot.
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
    // SAFETY: The live parcel's retail element id at +0x10.
    let element_id = unsafe { std::ptr::read_unaligned((parcel + 0x10) as *const u32) };
    let footprint = [min_x, min_z, max_x, max_z];
    let oversized = cell_size.is_finite()
        && cell_size > 0.0
        && (max_x - min_x > cell_size || max_z - min_z > cell_size);
    let placement = if oversized {
        None
    } else {
        grid.insert_world_footprint(element_id, min_x, min_z, Some(footprint))
    };
    // SAFETY: The live parcel's two 32-bit identity fields.
    unsafe {
        match placement {
            Some((chunk, slot)) => {
                std::ptr::write_unaligned((parcel + 0x44) as *mut i32, chunk as i32);
                std::ptr::write_unaligned((parcel + 0x48) as *mut i32, slot as i32);
            }
            None => {
                let slot = grid.insert_unplaced(element_id);
                std::ptr::write_unaligned((parcel + 0x44) as *mut i32, -1);
                std::ptr::write_unaligned((parcel + 0x48) as *mut i32, slot as i32);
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
// SAFETY: Emitted `E9` detour target with the verified `thiscall` `AddOrUpdateParcel` layout; `this` and `parcel` are the live retail receiver and `cLotParcel*`.
unsafe extern "thiscall" fn hook_zoning_grid_add_or_update_parcel(this: usize, parcel: usize) {
    let dispatched = global_zoning_grid_manager()
        .with_grid_mut(this, |grid| {
            // SAFETY: `parcel` is the caller's live `cLotParcel`.
            unsafe { upsert_parcel_in_grid(grid, this, parcel) };
        })
        .is_some();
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
// SAFETY: `points` addresses `count` live `Vec2` entries and `out` addresses `max_results` writable `u32` slots, as guaranteed by the caller.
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
// SAFETY: Emitted `E9` detour target with the verified `thiscall` `PolyQuery` layout; `this`, `points`, `count`, `max_results`, and `out` are the live retail arguments.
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
/// The restore branch (`call 0x461650` at `0x46211C`) re-registers an unplaced parcel through
/// [`upsert_parcel_in_grid`], which captures its current retail element id (`cLotParcel + 0x10`), so a
/// save-reload restore puts the same id back into the external storage that retail would emit.
///
/// # Safety
///
/// `this` must be the live `cZoningGrid`, `parcel` the live `cLotParcel` the caller passed, and
/// `out` `max_results` writable `u32` slots.
// SAFETY: `grid` is live, `this` is the live `cZoningGrid`, `parcel` the live `cLotParcel`, and `out` `max_results` writable `u32` slots.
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
// SAFETY: Emitted `E9` detour target with the verified `thiscall` `ParcelQuery` layout; `this`, `parcel`, `max_results`, and `out` are the live retail arguments.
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
// SAFETY: Emitted `E9` detour target with the verified `thiscall` `(this, f32)` layout; `this` is the live terrain object and the argument is forwarded unchanged.
unsafe extern "thiscall" fn hook_terrain_scale_setter(this: usize, scale: f32) {
    let effective = global_region_registry().terrain_scale_override(scale);
    if let Some(orig) = ORIG_TERRAIN_SCALE.get().copied() {
        // SAFETY: Forwards `ECX` and `f32` scale to `0x00BF2BE0` trampoline.
        unsafe { orig(this, effective) };
    }
}

/// Convert a world position to the authored original-height (`0x03E421F0`) F0 sample pair of the
/// active custom city.
///
/// Called only from the custom branch of the emitted
/// [`emit_original_height_sampler_stub`] call-site stub, i.e. only while the two-level city gate
/// holds, with the exact `cdecl` argument list of the retail converter `0x00BF2D60`: a
/// caller-owned world `Vec3` pointer (the sampler and converter read only its first two floats)
/// plus the column and row `int` output slots. The mapping is
/// [`original_height_sample_index`] driven by the process-owned profile words the active
/// `CityDimensionProfile` publishes — the city half extent
/// ([`crate::region_engine::ActiveRegionScalars::half_extent_bits`]) and the `f0_side` column count
/// ([`crate::region_engine::ActiveRegionScalars::f0_shift`]) — so a profile change re-targets the
/// same stub bytes.
///
/// # Safety
///
/// Only reachable through the emitted `cdecl` stub, which passes the verified sampler's own
/// argument pointer and two stack output slots. All three are valid for the duration of the call;
/// the pointer is only read (`*point` and `*point.add(1)`) and each output is only written once.
// SAFETY: Emitted `cdecl` detour target; `point` and both output slots are live for the call and are only read/written once as documented above.
unsafe extern "cdecl" fn original_height_coordinates(
    point: *const f32,
    out_column: *mut i32,
    out_row: *mut i32,
) {
    let scalars = global_region_registry().active_scalars();
    let half_extent = f32::from_bits(scalars.half_extent_bits.load(Ordering::Acquire));
    // `f0_shift` is only ever published from a validated `CityDimensionProfile` (`8..=12`); the
    // mask keeps a corrupted byte from panicking in the shift.
    let f0_side = 1u32 << (scalars.f0_shift.load(Ordering::Acquire) & 0x1F);
    // SAFETY: the stub passes the sampler's verified world-point argument, a caller-owned pointer
    // to a `Vec3` whose first two floats are readable.
    let (x, y) = unsafe { (*point, *point.add(1)) };
    // SAFETY: the stub passes the sampler's two stack `int` output slots.
    unsafe {
        *out_column = original_height_sample_index(x, half_extent, f0_side);
        *out_row = original_height_sample_index(y, half_extent, f0_side);
    }
}

/// Select the single neutral 4-tap RG-decode copy-control body when `copyControlMapToHeightMap`
/// is loaded under a custom `float32` (`control_rt_side != 1024`) environment, parameterised for
/// that environment's active control side (`4096` at 8 km, `8192` at 16 km).
///
/// Cold shader compilation runs before `activateRegionEnvironment` and the city scope are
/// published; [`RegionEnvironmentRegistry::copy_control_runtime_control_side`] therefore
/// resolves the **session's published control-map RT side** from the declaration pre-scan while
/// the active environment and registered profiles are still absent, and from any custom
/// scope/armed/declared profile after mount: several declared profiles no longer fail
/// as `ambiguous`; the body side matches the RT family the city actually samples). A published
/// non-custom city keeps the original bytecode, and an unresolved or vanilla-only session fails
/// closed to the original with a bounded `REGION_SHADER copyControlMap skip reason=…` line.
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
// SAFETY: Emitted `cdecl` detour target; pointer arguments may be arbitrary game addresses and are only read through bounded `read_bytes_exact`, never dereferenced directly.
unsafe extern "cdecl" fn select_pixel_shader_bytecode(
    shader_name: *const u8,
    orig_bytecode: *const u8,
) -> *const u8 {
    if !shader_patch_enabled() {
        return orig_bytecode;
    }
    let registry = global_region_registry();
    let selected_side = match registry.copy_control_runtime_control_side() {
        Ok(side) => side,
        Err(reason) => {
            log_copy_control_runtime_skip_once(reason);
            return orig_bytecode;
        }
    };
    let Some(control_rt_side) = copy_control_map_control_side_for_runtime(selected_side, true)
    else {
        log_copy_control_runtime_skip_once("vanilla");
        return orig_bytecode;
    };
    // Primary identification is the compiled bytecode body: the record list is
    // `SP_Graphics/...`-named and the copy record is not among the first entries, while the
    // selector always receives the compiled program pointer. Match the retail stock 120-byte
    // body or the first 120 bytes of the canonical neutral 4-tap body; fall back to the ASCII
    // record name at `+0x14` if the program is unreadable.
    let mut program = [0u8; COPY_CONTROL_MAP_PROGRAM_SLOT_LEN];
    // SAFETY: `read_bytes_exact` copies into an owned stack buffer and returns `false` for an
    // unreadable range without dereferencing `orig_bytecode`.
    let bytecode_read_ok =
        !orig_bytecode.is_null() && read_bytes_exact(orig_bytecode as usize, &mut program);
    let program_kind = bytecode_read_ok
        .then(|| copy_control_map_program_kind(&program, control_rt_side))
        .flatten();
    // The live `EBX` is the 0x150-byte shader-cache record base: a 20-byte header followed by the
    // ASCII name at `+0x14`. Read a bounded record sample for diagnostics / name fallback.
    let mut record = [0u8; COPY_CONTROL_MAP_RECORD_SAMPLE_LEN];
    // SAFETY: `read_bytes_exact` copies into an owned stack buffer and returns `false` for an
    // unreadable range without dereferencing `shader_name`.
    let read_ok = !shader_name.is_null() && read_bytes_exact(shader_name as usize, &mut record);
    let name_offset = read_ok
        .then(|| copy_control_map_name_offset(&record))
        .flatten();
    let call_index = COPY_CONTROL_MAP_RECORD_CALLS.fetch_add(1, Ordering::Relaxed);
    let bytecode_match = program_kind.is_some();
    if call_index < COPY_CONTROL_MAP_RECORD_FIRST_LOGS
        || record_contains_copy(&record)
        || bytecode_match
        || name_offset.is_some()
    {
        log_copy_control_runtime_record_once(
            call_index,
            shader_name,
            &record,
            read_ok,
            name_offset,
            program_kind,
            bytecode_read_ok,
        );
    }
    if name_offset.is_none() && !bytecode_match {
        log_copy_control_runtime_skip_once("name");
        return orig_bytecode;
    }
    log_copy_control_runtime_decision_once(control_rt_side);
    validated_copy_control_map_ptr(control_rt_side).unwrap_or(orig_bytecode)
}

/// Emit one bounded `REGION_SHADER copyControlMap path=runtime` line per control side when the
/// runtime-compiled seam actually substitutes the neutral 4-tap body. Together with the surface
/// lane's `REGION_UV mounted` line this names which of the two copy-control paths is live.
fn log_copy_control_runtime_decision_once(control_rt_side: u32) {
    static LOGGED: OnceLock<Mutex<BTreeSet<u32>>> = OnceLock::new();
    let logged = LOGGED.get_or_init(|| Mutex::new(BTreeSet::new()));
    {
        let mut logged = logged.lock();
        if !logged.insert(control_rt_side) {
            return;
        }
    }
    #[cfg(all(windows, not(test)))]
    crate::win32_loader::emit_log(
        simoder_core::LogLevel::Info,
        simoder_core::LogSourceType::Loader,
        "simoder.region",
        &format!(
            "REGION_SHADER copyControlMap path=runtime body=neutral-4tap \
             control_rt_side={control_rt_side}"
        ),
    );
    #[cfg(not(all(windows, not(test))))]
    let _ = control_rt_side;
}

/// Emit one bounded `REGION_SHADER copyControlMap skip reason=<…>` line per skip reason
/// (`no-profile`, `name`, `vanilla`, `ambiguous`) when the runtime substitution keeps the game's
/// original bytecode. This makes the cold-compile path diagnosable in the live log.
fn log_copy_control_runtime_skip_once(reason: &'static str) {
    static LOGGED: OnceLock<Mutex<BTreeSet<&'static str>>> = OnceLock::new();
    let logged = LOGGED.get_or_init(|| Mutex::new(BTreeSet::new()));
    {
        let mut logged = logged.lock();
        if !logged.insert(reason) {
            return;
        }
    }
    #[cfg(all(windows, not(test)))]
    crate::win32_loader::emit_log(
        simoder_core::LogLevel::Info,
        simoder_core::LogSourceType::Loader,
        "simoder.region",
        &format!("REGION_SHADER copyControlMap skip reason={reason}"),
    );
    #[cfg(not(all(windows, not(test))))]
    let _ = reason;
}

/// Call counter for the bounded native-record observations.
static COPY_CONTROL_MAP_RECORD_CALLS: AtomicU32 = AtomicU32::new(0);
/// Records always logged: the first 64 cache entries, so the `SP_Graphics/...` record list is
/// visible and the copy record's real name can be read from the log.
const COPY_CONTROL_MAP_RECORD_FIRST_LOGS: u32 = 64;
/// Maximum total native-record observation lines per process.
const COPY_CONTROL_MAP_RECORD_MAX_LOGS: u32 = 96;
/// Total native-record observation lines already emitted.
static COPY_CONTROL_MAP_RECORD_LOGS: AtomicU32 = AtomicU32::new(0);

/// Whether a record sample contains a `copy`/`Copy` hint in its printable prefix.
fn record_contains_copy(record: &[u8]) -> bool {
    record
        .windows(4)
        .any(|window| window.eq_ignore_ascii_case(b"COPY"))
}

/// Best-effort printable name snippet from a native shader-cache record: the record's
/// observed ASCII name starts at `+0x14`; if that is not printable, the first printable run is
/// used. Bounded to 64 characters for the log line.
fn record_name_snippet(record: &[u8]) -> String {
    let start = record
        .get(20..)
        .and_then(|tail| {
            tail.iter()
                .position(|byte| byte.is_ascii_graphic() || *byte == b' ')
        })
        .map(|offset| 20 + offset)
        .or_else(|| {
            record
                .iter()
                .position(|byte| byte.is_ascii_graphic() || *byte == b' ')
        });
    let Some(start) = start else {
        return String::new();
    };
    let end = record[start..]
        .iter()
        .position(|&byte| !(byte.is_ascii_graphic() || byte == b' '))
        .map_or(record.len(), |offset| start + offset);
    record[start..end]
        .iter()
        .take(64)
        .map(|&byte| char::from(byte))
        .collect()
}

/// Emit one bounded native-record observation when a cache entry is among the first
/// [`COPY_CONTROL_MAP_RECORD_FIRST_LOGS`] or its bytes hint at `copy`/`Copy`: call index,
/// record pointer, read status, matched offset/shape, bounded hex prefix and printable ASCII.
fn log_copy_control_runtime_record_once(
    call_index: u32,
    shader_name: *const u8,
    sample: &[u8],
    read_ok: bool,
    name_offset: Option<usize>,
    program_kind: Option<&'static str>,
    bytecode_read_ok: bool,
) {
    if COPY_CONTROL_MAP_RECORD_LOGS.fetch_add(1, Ordering::Relaxed)
        >= COPY_CONTROL_MAP_RECORD_MAX_LOGS
    {
        return;
    }
    let bytes = &sample[..sample.len().min(32)];
    let hex = bytes
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect::<Vec<_>>()
        .join(" ");
    #[cfg(all(windows, not(test)))]
    crate::win32_loader::emit_log(
        simoder_core::LogLevel::Info,
        simoder_core::LogSourceType::Loader,
        "simoder.region",
        &format!(
            "REGION_SHADER copyControlMap record idx={call_index} ptr=0x{:08X} read={} match={} \
             bytecode={} name=\"{}\" bytes=[{hex}]",
            shader_name as usize,
            if read_ok { "ok" } else { "failed" },
            name_offset.map_or_else(|| "none".to_string(), |offset| format!("0x{offset:02X}")),
            program_kind.unwrap_or(if bytecode_read_ok { "none" } else { "unread" }),
            record_name_snippet(sample),
        ),
    );
    #[cfg(not(all(windows, not(test))))]
    let _ = (
        call_index,
        shader_name,
        read_ok,
        name_offset,
        program_kind,
        bytecode_read_ok,
        hex,
    );
}

/// Maximum compiled-program bytes read from, and copied into, one vertex-shader rewrite buffer.
///
/// The verified retail terrain revisions are 2.4–2.9 kB and the largest compiled programs are a few
/// kilobytes; the cap bounds a malformed declared length in the detour without truncating a verified
/// program.
pub(crate) const MAX_COMPILED_PROGRAM_BYTES: usize = 32 * 1024;

/// Maximum distinct compiled programs whose grass-billboard decision is logged.
///
/// One decision line per distinct retail program keeps a 1700-program shader library from flooding
/// the log while still proving what the seam saw for the programs it examined.
const MAX_VS30_BILLBOARD_PROBE_LINES: usize = 64;

/// FNV-1a 64 keys already reported by the grass-billboard probe.
static VS30_BILLBOARD_PROBE_KEYS: OnceLock<Mutex<BTreeSet<u64>>> = OnceLock::new();

/// Emit one bounded `REGION_VS30 billboard` decision line per distinct retail program.
fn log_vs30_billboard_decision_once(program_hash: u64, level: simoder_core::LogLevel, line: &str) {
    let keys = VS30_BILLBOARD_PROBE_KEYS.get_or_init(|| Mutex::new(BTreeSet::new()));
    let mut keys = keys.lock();
    if keys.len() >= MAX_VS30_BILLBOARD_PROBE_LINES || !keys.insert(program_hash) {
        return;
    }
    drop(keys);
    crate::win32_loader::emit_log(
        level,
        simoder_core::LogSourceType::Loader,
        "simoder.region",
        line,
    );
}

/// Process-lifetime cap on cached rewritten vertex programs (one entry per distinct program).
const MAX_CACHED_VERTEX_PROGRAMS: usize = 256;

/// Process-lifetime rewritten vertex programs, keyed by `(FNV-1a 64 of the retail bytes, city side)`.
///
/// A rewritten program is leaked as a DWORD-aligned token stream because D3D9 copies it inside
/// `CreateVertexShader`, the loader never reads the passed pointer again, and the seam may see the
/// same program again on a later city load. The map bounds the leak to
/// [`MAX_CACHED_VERTEX_PROGRAMS`]; a full cache forwards the retail bytecode instead of growing
/// without limit.
type VertexProgramCache = Mutex<BTreeMap<(u64, u32), &'static [u32]>>;

static REWRITTEN_VERTEX_PROGRAMS: OnceLock<VertexProgramCache> = OnceLock::new();

/// FNV-1a 64 hash of the retail program bytes, used only as the rewrite cache key.
pub(crate) fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = 0xCBF2_9CE4_8422_2325_u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01B3);
    }
    hash
}

/// Cache and leak `program` as a DWORD-aligned `'static` token stream.
///
/// Returns `None` when the buffer is not DWORD-aligned or the bounded cache is full, in which case
/// the caller forwards the retail bytecode. The returned pointer is valid for the process lifetime.
fn cached_rewritten_vertex_program(key: (u64, u32), program: Vec<u8>) -> Option<*const u8> {
    if !program.len().is_multiple_of(4) {
        return None;
    }
    let cache = REWRITTEN_VERTEX_PROGRAMS.get_or_init(|| Mutex::new(BTreeMap::new()));
    let mut cache = cache.lock();
    if let Some(existing) = cache.get(&key) {
        return Some(existing.as_ptr().cast());
    }
    if cache.len() >= MAX_CACHED_VERTEX_PROGRAMS {
        return None;
    }
    let mut words = Vec::with_capacity(program.len() / 4);
    for chunk in program.as_chunks::<4>().0 {
        words.push(u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
    }
    let leaked: &'static [u32] = Box::leak(words.into_boxed_slice());
    cache.insert(key, leaked);
    Some(leaked.as_ptr().cast())
}

/// Human-readable mechanism label for the rewrite log line.
pub(crate) fn rewrite_mechanism_label(mechanism: RewriteMechanism) -> String {
    const COMPONENTS: [&str; 4] = ["x", "y", "z", "w"];
    match mechanism {
        RewriteMechanism::SpareComponent {
            register,
            component,
        } => match COMPONENTS.get(component as usize) {
            Some(component) => format!("spare-c{register}.{component}"),
            None => "spare-component".to_string(),
        },
        RewriteMechanism::InsertedDef { register } => format!("inserted-def-c{register}"),
        RewriteMechanism::SpareUniform {
            register,
            multiplier_component,
            half_component,
        } => {
            let component = |index: u8| {
                COMPONENTS
                    .get(index as usize)
                    .copied()
                    .unwrap_or("?")
                    .to_string()
            };
            format!(
                "spare-uniform-c{register}.{}/c{register}.{}",
                component(multiplier_component),
                component(half_component)
            )
        }
    }
}

/// Select the `vs_3_0` bytecode the `CreateVertexShaderCache` seam forwards.
///
/// The seam receives the loader's own declared program length as `declared_len`; it forwards the
/// retail pointer unless all of the following hold:
///
/// - a non-vanilla city profile is active (`active_profile`, the same profile-level gate the other
///   process-wide shader sites use);
/// - the declared length is a sane DWORD-aligned program (`8..=`[`MAX_COMPILED_PROGRAM_BYTES`]) and
///   the first token is the `vs_3_0` version token;
/// - [`rewrite_terrain_control_map_uv`] finds the terrain `heightMapUV` marker and exactly one
///   anchored world-position control-map `mad` still reading the shared `1 / 2048` constant;
/// - otherwise the comment-less fallback calls [`rewrite_grass_billboard_uv`], which frames the
///   stream straight from the version token (no `DBUG` chain), requires the program's lone
///   `1 / 2048` `DEF` and exactly one `mad oT#.xy, <world>.xy, cInv, cHalf` anchor, and retargets
///   that multiplier with the same one-constant-register rule;
/// - the rewritten stream re-validates as a legal `vs_3_0` program ([`vs30_legality_error`]:
///   framing, `END` last, declaration ordering and the one-constant-register-per-instruction rule),
///   so a rewrite defect can never publish a program D3D's `CreateVertexShader` would reject.
///
/// A program the in-memory surface lane already retargeted, a page-local-only terrain revision, an
/// unknown constant layout, an unreadable buffer, any malformed stream and any illegal rewrite all
/// forward the retail pointer (the illegality is logged as `REGION_VS30 forwarded-retail reason=…`;
/// the grass-billboard decisions are logged once per distinct program as
/// `REGION_VS30 billboard …`).
/// The game's bytecode buffer is only ever read, never mutated; a rewrite is an owned, leaked copy
/// published back into the caller's bytecode stack slot.
///
/// # Safety
///
/// Only reachable through the emitted `cdecl` stub, which pushes `(bytecode, declared_len)` and
/// publishes the returned pointer back into the caller's bytecode slot. `bytecode` may be an
/// arbitrary game address, so it is only read through `read_bytes_exact` (address floor plus
/// `ReadProcessMemory`) and is otherwise returned unchanged.
// SAFETY: Emitted `cdecl` detour target; the bytecode pointer may be an arbitrary game address and is only read through bounded `read_bytes_exact`, otherwise returned unchanged.
unsafe extern "cdecl" fn select_vertex_shader_bytecode(
    bytecode: *const u8,
    declared_len: u32,
) -> *const u8 {
    let Some(profile) = global_region_registry().active_city_scope_profile() else {
        return bytecode;
    };
    let city_meters = profile.side_meters();
    if city_meters <= 2048 || bytecode.is_null() {
        return bytecode;
    }
    let Ok(len) = usize::try_from(declared_len) else {
        return bytecode;
    };
    if !(8..=MAX_COMPILED_PROGRAM_BYTES).contains(&len) {
        return bytecode;
    }
    // The two compiled-cache loaders are shared by every program stage; read the version token
    // first so a non-vertex program is forwarded without copying its body.
    let mut header = [0u8; 8];
    if !read_bytes_exact(bytecode as usize, &mut header) {
        return bytecode;
    }
    if u32::from_le_bytes([header[0], header[1], header[2], header[3]]) != VS_3_0_VERSION_TOKEN {
        return bytecode;
    }
    let mut program = vec![0u8; len];
    if !read_bytes_exact(bytecode as usize, &mut program) {
        return bytecode;
    }
    let program_hash = fnv1a64(&program);
    // The terrain revisions carry the `heightMapUV` DBUG marker; the compiled grass billboard is
    // comment-less and is identified from its token stream instead (the lone `1 / 2048` `DEF` and
    // its texcoord `.xy` anchor). A program with neither shape forwards unread.
    if program
        .windows(HEIGHT_MAP_UV_MARKER.len())
        .any(|window| window == HEIGHT_MAP_UV_MARKER)
    {
        return match rewrite_terrain_control_map_uv(&program, city_meters) {
            Ok(TerrainControlMapRewrite::Rewritten {
                program: rewritten,
                mechanism,
            }) => {
                let written_len = rewritten.len();
                // Fail-soft: never publish a program D3D9 would reject. The rewrite's own
                // post-condition already runs this check; repeating it here is the seam's guarantee
                // that a future rewrite defect forwards the retail program instead of silently
                // breaking the terrain pass that uses this shader.
                if let Some(reason) = vs30_legality_error(&rewritten) {
                    crate::win32_loader::emit_log(
                        simoder_core::LogLevel::Warning,
                        simoder_core::LogSourceType::Loader,
                        "simoder.region",
                        &format!(
                            "REGION_VS30 forwarded-retail side={city_meters} bytes={len} reason={reason}"
                        ),
                    );
                    return bytecode;
                }
                let key = (program_hash, city_meters);
                let Some(selected) = cached_rewritten_vertex_program(key, rewritten) else {
                    crate::win32_loader::emit_log(
                        simoder_core::LogLevel::Warning,
                        simoder_core::LogSourceType::Loader,
                        "simoder.region",
                        &format!(
                            "REGION_VS30 forwarded-retail side={city_meters} bytes={len} reason=rewrite-cache-full-or-misaligned"
                        ),
                    );
                    return bytecode;
                };
                crate::win32_loader::emit_log(
                    simoder_core::LogLevel::Info,
                    simoder_core::LogSourceType::Loader,
                    "simoder.region",
                    &format!(
                        "REGION_VS30 retargeted side={city_meters} retail_bytes={} written_bytes={written_len} mechanism={}",
                        program.len(),
                        rewrite_mechanism_label(mechanism),
                    ),
                );
                selected
            }
            Ok(
                TerrainControlMapRewrite::AlreadyRetargeted
                | TerrainControlMapRewrite::NotApplicable,
            ) => bytecode,
            Err(error) => {
                crate::win32_loader::emit_log(
                    simoder_core::LogLevel::Warning,
                    simoder_core::LogSourceType::Loader,
                    "simoder.region",
                    &format!(
                        "REGION_VS30 forwarded-retail side={city_meters} bytes={len} reason={error}"
                    ),
                );
                bytecode
            }
        };
    }
    // Comment-less fallback: the grass-billboard revision carries no DBUG chain at all, so the only
    // cheap pre-filter is the `1 / 2048` DEF immediate the anchor reads.
    let inv_2048_bytes = INV_2048_BITS.to_le_bytes();
    if !program
        .windows(inv_2048_bytes.len())
        .any(|window| window == inv_2048_bytes.as_slice())
    {
        return bytecode;
    }
    // The rewrite points the anchor at the host-uploaded reserved register; without a recorded
    // upload for this city the program would read a stale/zero constant, so forward the retail
    // buffer instead (fail closed, same rule as the terrain mount lane).
    #[cfg(all(windows, target_arch = "x86", not(test)))]
    if !crate::region_engine::region_uv::spare_uniform_ready(city_meters) {
        log_vs30_billboard_decision_once(
            program_hash,
            simoder_core::LogLevel::Warning,
            &format!(
                "REGION_VS30 billboard forwarded-retail side={city_meters} program_bytes={len} reason=spare-uniform-upload-unavailable"
            ),
        );
        return bytecode;
    }
    match rewrite_grass_billboard_uv(&program, city_meters) {
        Ok(BillboardRewrite::Rewritten {
            program: rewritten,
            mechanism,
            anchor_offset,
        }) => {
            let written_len = rewritten.len();
            if let Some(reason) = vs30_legality_error(&rewritten) {
                log_vs30_billboard_decision_once(
                    program_hash,
                    simoder_core::LogLevel::Warning,
                    &format!(
                        "REGION_VS30 billboard forwarded-retail side={city_meters} program_bytes={len} reason={reason}"
                    ),
                );
                return bytecode;
            }
            let key = (program_hash, city_meters);
            let Some(selected) = cached_rewritten_vertex_program(key, rewritten) else {
                log_vs30_billboard_decision_once(
                    program_hash,
                    simoder_core::LogLevel::Warning,
                    &format!(
                        "REGION_VS30 billboard forwarded-retail side={city_meters} program_bytes={len} reason=rewrite-cache-full-or-misaligned"
                    ),
                );
                return bytecode;
            };
            log_vs30_billboard_decision_once(
                program_hash,
                simoder_core::LogLevel::Info,
                &format!(
                    "REGION_VS30 billboard retargeted side={city_meters} program_bytes={} written_bytes={written_len} anchor_off=0x{anchor_offset:08X} mechanism={}",
                    program.len(),
                    rewrite_mechanism_label(mechanism),
                ),
            );
            selected
        }
        Ok(BillboardRewrite::AlreadyRetargeted) => {
            log_vs30_billboard_decision_once(
                program_hash,
                simoder_core::LogLevel::Info,
                &format!(
                    "REGION_VS30 billboard forwarded-retail side={city_meters} program_bytes={len} reason=already-retargeted"
                ),
            );
            bytecode
        }
        Ok(BillboardRewrite::NotApplicable { reason }) => {
            log_vs30_billboard_decision_once(
                program_hash,
                simoder_core::LogLevel::Info,
                &format!(
                    "REGION_VS30 billboard forwarded-retail side={city_meters} program_bytes={len} reason={reason}"
                ),
            );
            bytecode
        }
        Err(error) => {
            log_vs30_billboard_decision_once(
                program_hash,
                simoder_core::LogLevel::Warning,
                &format!(
                    "REGION_VS30 billboard forwarded-retail side={city_meters} program_bytes={len} reason={error}"
                ),
            );
            bytecode
        }
    }
}

/// Process-lifetime region-engine hook installation report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegionEngineHooks {
    /// Number of fixed-base bootstrap patches written in this process: `.text` detours,
    /// mid-function stubs, `imm32` operand redirects and IAT pointer slots. No retail data cell is
    /// ever written.
    pub installed: usize,
    /// Number of fail-closed `10.3.6.0` seams resolved and prefix-verified before the first patch
    /// was written.
    pub verified_seams: usize,
    /// Whether `cZoningGrid` inner consumers dispatch to the external chunk buffer.
    ///
    /// Mirrors [`ZONING_GRID_INNER_DISPATCH`], which is `true` while the five consumer detours are
    /// installed.
    pub inner_zoning_grid_dispatch: bool,
    /// Number of dormant free-entry adapters installed and verified immediately after the
    /// fixed-base batch in this bootstrap (`0..=3`). Each replaces its free entry's `E9` once at
    /// bootstrap; runtime mod install/remove only verifies or disarms the adapter without writing
    /// code bytes. A failed target is logged and remains unavailable (fail-closed).
    pub free_entry_adapters: usize,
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

/// Install one loader-owned entry detour.
///
/// The ten fixed-base entry seams route through the hooks-v2 typed adapter so mod pre/post hooks
/// compose around the loader body while the loader keeps sole ownership of the retail `E9` site
/// and its trampoline.
///
/// # Safety
///
/// `site_va` and `stolen_len` must identify the verified `10.3.6.0` entry window, and the
/// trampoline page must already be sealed executable.
// SAFETY: `site_va`/`stolen_len` identify the verified `10.3.6.0` entry window and the trampoline page is already sealed executable; the caller holds installation serialization.
unsafe fn apply_entry_detour(
    installed: &mut usize,
    seam: RegionSeam,
    site_va: u32,
    stolen_len: usize,
    loader_hook: usize,
) -> Result<(), String> {
    let destination =
        crate::hooks::x86::loader_entry_destination(seam, site_va, stolen_len, loader_hook)
            .map_err(|error| format!("cannot arm hooks-v2 dispatcher for '{seam}': {error}"))?;
    let destination = destination as usize;
    // SAFETY: `site_va`/`stolen_len` were verified for this seam and `destination` is the prepared trampoline entry; the call only emits the `E9` detour under the slot writer lock.
    apply_hook(installed, unsafe {
        write_detour_jump(site_va, stolen_len, destination)
    })?;
    crate::hooks::x86::loader_entry_installed(seam)?;
    Ok(())
}

mod install;

pub use install::install_region_engine_hooks;
