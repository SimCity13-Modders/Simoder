#![forbid(unsafe_code)]

//! Live Windows D3D9 runtime controller for the unified 100% chunk-based renderer.
//!
//! [`ChunkRendererRuntime`] implements [`crate::device_proxy::native::DeviceProxyObserver`] and
//! enforces strict D3D9 single-threaded COM discipline:
//!
//! - **Zero off-thread D3D9 calls (`AUD-D3D9-M4`):** `switch_world_space` and
//!   `initialize_chunk_renderer` only mutate CPU state and set lock-free `AtomicBool` flags
//!   (`constants_dirty`, `gpu_realloc_pending`). Every COM call (`Set*ShaderConstantF`,
//!   `CreateTexture`, `SetTexture`, `Release`) runs strictly on the D3D9 render thread.
//! - **Lock-free draw hot path (`AUD-D3D9-M6`):** `on_draw_primitive` /
//!   `on_draw_indexed_primitive` check one `AtomicBool` (`constants_dirty`) and skip locking
//!   `self.state` on steady-state draws; on the very first draw after a city/region switch or
//!   `Reset`, the render thread flushes VS (`c250..=c255`) + PS (`c218..=c222`) constant banks
//!   before the draw executes.
//! - **Clean `Reset` teardown:** `on_reset_before` explicitly unbinds `s7`/`s8`/`s9`
//!   (`SetTexture(NULL)`) before releasing any Simoder-owned `D3DPOOL_DEFAULT` texture.
//! - **Creation-time universal `vs_3_0` / `ps_3_0` transform:** retargets cached `0x40212004` and
//!   runtime `D3DXCompileShader` world-UV/clip shaders onto `c253..=c255` (VS) and `c218`/`c222`
//!   (PS) once at creation so switching `2 km ↔ 4 km ↔ 8 km ↔ 32 km ↔ RegionView` works without
//!   shader recompilation or restart.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use parking_lot::Mutex;
use simoder_core::{LogLevel, LogSourceType};
use simoder_formats::{CityDimensionProfile, RendererConfig, ResolvedRendererConfig};

use crate::device_proxy::clamp_constant_upload_count;
use crate::device_proxy::native::{
    DeviceProxyObserver, bind_sampler_texture, create_texture_2d, release_texture, set_observer,
    upload_ps_constants, upload_rgba8_texture, upload_vs_constants,
};
use crate::shader_bytecode::{
    bytes_to_dwords, dwords_to_bytes, retarget_ps30_for_chunk_renderer,
    retarget_vs30_for_chunk_renderer,
};

use super::atlas::ChunkLayerKind;
use super::grid::ChunkWorldSpace;
use super::present_gate::{PresentGate, PresentPlan};
use super::session::ChunkRendererSession;
use super::{
    PS_CHUNK_CONST_END, PS_CHUNK_CONST_START, PS_SAMPLER_COARSE_FALLBACK, PS_SAMPLER_NEAR_ATLAS,
    PS_SAMPLER_PAGE_TABLE, VS_CHUNK_CONST_END, VS_CHUNK_CONST_START,
};

const LOG_SOURCE: &str = "simoder.chunk-renderer";

/// D3D9 constants for Simoder-owned GPU page-table textures (`d3d9types.h`).
const D3DFMT_A8R8G8B8: u32 = 21;
const D3DUSAGE_DYNAMIC: u32 = 0x0000_0200;
const D3DPOOL_DEFAULT: u32 = 0;

/// Owned D3D9 COM texture handles released on `Reset` and recreated on the render thread.
#[derive(Debug, Default)]
struct GpuResources {
    device: usize,
    page_table_tex: usize,
    page_table_side: u16,
}

impl GpuResources {
    /// Unbind reserved sampler stages before releasing `D3DPOOL_DEFAULT` textures (`AUD-D3D9-M4`).
    fn release_all(&mut self, device: usize) {
        let dev = if device != 0 { device } else { self.device };
        if dev != 0 && self.page_table_tex != 0 {
            let _ = bind_sampler_texture(dev, PS_SAMPLER_PAGE_TABLE, 0);
            let _ = bind_sampler_texture(dev, PS_SAMPLER_COARSE_FALLBACK, 0);
            let _ = bind_sampler_texture(dev, PS_SAMPLER_NEAR_ATLAS, 0);
        }
        release_texture(self.page_table_tex);
        self.page_table_tex = 0;
        self.page_table_side = 0;
    }

    fn ensure_page_table(&mut self, device: usize, needed_side: u16) {
        if device == 0 || needed_side == 0 {
            return;
        }
        if self.device != device {
            self.release_all(self.device);
            self.device = device;
        }
        if self.page_table_tex == 0 || self.page_table_side != needed_side {
            if self.page_table_tex != 0 {
                let _ = bind_sampler_texture(device, PS_SAMPLER_PAGE_TABLE, 0);
                release_texture(self.page_table_tex);
            }
            self.page_table_tex = create_texture_2d(
                device,
                u32::from(needed_side),
                u32::from(needed_side),
                1,
                D3DUSAGE_DYNAMIC,
                D3DFMT_A8R8G8B8,
                D3DPOOL_DEFAULT,
            )
            .unwrap_or(0);
            self.page_table_side = if self.page_table_tex != 0 {
                needed_side
            } else {
                0
            };
        }
    }
}

/// Process-wide production chunk-renderer observer attached to [`crate::device_proxy`].
pub(crate) struct ChunkRendererRuntime {
    present: PresentGate,
    constants_dirty: AtomicBool,
    state: Mutex<RuntimeState>,
    vs_retargets: AtomicU64,
    ps_retargets: AtomicU64,
    ps_toroidal_fallbacks: AtomicU64,
}

struct RuntimeState {
    session: ChunkRendererSession,
    gpu: GpuResources,
}

static RUNTIME: OnceLock<ChunkRendererRuntime> = OnceLock::new();

fn runtime() -> &'static ChunkRendererRuntime {
    RUNTIME.get_or_init(|| {
        let default_cfg = RendererConfig::default()
            .resolve()
            .expect("default RendererConfig is valid");
        ChunkRendererRuntime {
            present: PresentGate::new(default_cfg.chunked_rendering),
            constants_dirty: AtomicBool::new(true),
            state: Mutex::new(RuntimeState {
                session: ChunkRendererSession::new(default_cfg),
                gpu: GpuResources::default(),
            }),
            vs_retargets: AtomicU64::new(0),
            ps_retargets: AtomicU64::new(0),
            ps_toroidal_fallbacks: AtomicU64::new(0),
        }
    })
}

/// Ensure the default chunk-renderer observer is attached synchronously when `Direct3DCreate9`
/// fires, before any game shader or render target can be created.
pub(crate) fn ensure_observer_registered() {
    set_observer(runtime());
}

/// Initialize the unified 100% chunk-based D3D9 renderer at loader bootstrap.
///
/// Schedules render-thread GPU resource reconciliation via `gpu_realloc_pending` rather than
/// calling D3D9 COM methods from the bootstrap worker thread (`AUD-D3D9-M4`).
pub(crate) fn initialize_chunk_renderer(resolved: ResolvedRendererConfig) {
    let rt = runtime();
    rt.present.set_enabled(resolved.chunked_rendering);
    crate::region_engine::profile::set_control_map_meters_per_pixel(
        resolved.control_map_meters_per_pixel,
    );
    // Terrain-mesh density preset (Phase B): publish the scale before any region/city grid
    // initialization; the `TerrainRegionGridScale` clamp stub reads it on custom cities.
    crate::region_engine::profile::set_terrain_mesh_scale(resolved.terrain_mesh_scale());
    // The renderer density feeds the engine's shared terrain control-map render target; publish it
    // before the region-view graph runs (the registry re-publishes on every custom profile load).
    crate::region_engine::global_region_registry().refresh_control_map_rt_side();
    let vram_mib = {
        let mut guard = rt.state.lock();
        let active_space = guard.session.space();
        let mut fresh = ChunkRendererSession::new(resolved);
        if active_space.is_active() {
            let _ = fresh.switch_space(active_space, None);
        }
        let mib = fresh.total_vram_bytes() as f64 / (1024.0 * 1024.0);
        guard.session = fresh;
        mib
    };
    rt.present.request_gpu_realloc();
    rt.present.arm();
    rt.constants_dirty.store(true, Ordering::Release);
    set_observer(rt);

    emit_log(
        LogLevel::Info,
        &format!(
            "Chunk renderer armed: enabled={} preset={} chunk=256m renderDistance={}ch ({}m) \
             nearRing={}ch ({}m) nearDecalHighRes={} fog={} ({}%..{}%) budget={}MiB \
             planned={:.1}MiB chunksPerFrame={} controlMap={}m/px terrainMesh={}x",
            resolved.chunked_rendering,
            resolved.preset.as_str(),
            resolved.render_distance_chunks,
            resolved.render_distance_meters(),
            resolved.near_ring_chunks,
            resolved.near_ring_meters(),
            resolved.near_decal_high_res,
            resolved.fog_mode.as_str(),
            resolved.fog_start_percent,
            resolved.fog_end_percent,
            resolved.vram_budget_mib,
            vram_mib,
            resolved.chunks_per_frame_budget,
            resolved.control_map_meters_per_pixel,
            resolved.terrain_mesh_scale(),
        ),
    );
}

/// Atomically switch the active chunk renderer world space (`Menu`, `RegionView`, or `City` of any
/// size `2 km..32 km`).
///
/// Never calls D3D9 COM methods directly from off-render threads; marks `constants_dirty` so the
/// render thread uploads VS (`c250..=c255`) and PS (`c218..=c222`) atomically before the next draw.
pub(crate) fn switch_world_space(
    space: ChunkWorldSpace,
    profile: Option<&CityDimensionProfile>,
    source: &str,
) {
    let rt = runtime();
    if !matches!(space, ChunkWorldSpace::City { .. }) {
        #[cfg(all(windows, target_arch = "x86", not(test)))]
        crate::region_engine::region_uv::on_non_city_space();
    }
    let outcome_info = {
        let mut guard = rt.state.lock();
        match guard.session.switch_space(space, profile) {
            Ok(outcome) => {
                let physics = guard.session.physics_contract();
                let grid_side = guard.session.grid().chunks_per_side();
                Some((outcome, physics, grid_side))
            }
            Err(err) => {
                emit_log(
                    LogLevel::Warning,
                    &format!("Chunk renderer refused space switch ({source}): {err}"),
                );
                None
            }
        }
    };

    let Some((outcome, physics, grid_side)) = outcome_info else {
        return;
    };

    rt.constants_dirty.store(true, Ordering::Release);

    if outcome.changed {
        if outcome.current.is_active() {
            rt.present.arm();
        } else {
            rt.present.disarm();
        }
        emit_log(
            LogLevel::Info,
            &format!(
                "CHUNK_SPACE switch gen={} kind={} side={}m grid={}x{} source={} \
                 physics=eco:{} face:{} cpu:{} stride:{} vs_retargets={} ps_retargets={}",
                outcome.generation,
                outcome.current.kind_str(),
                outcome.current.side_meters().unwrap_or(0),
                grid_side,
                grid_side,
                source,
                physics.eco_side,
                physics.physics_face,
                physics.control_cpu_side,
                physics.physics_stride,
                rt.vs_retargets.load(Ordering::Relaxed),
                rt.ps_retargets.load(Ordering::Relaxed),
            ),
        );
    }
}

/// Whether the active chunk world space is a playable [`ChunkWorldSpace::City`].
///
/// The spare-uniform uploader consults this so a deferred City scale never overwrites the retail
/// `RegionView`/`Menu` constant bank.
#[cfg_attr(not(all(windows, target_arch = "x86", not(test))), allow(dead_code))]
pub(crate) fn city_space_active() -> bool {
    let rt = runtime();
    matches!(
        rt.state.lock().session.space(),
        ChunkWorldSpace::City { .. }
    )
}

impl ChunkRendererRuntime {
    /// Render-thread flush of VS (`c250..=c255`) + PS (`c218..=c222`) constant banks whenever
    /// `constants_dirty` is armed. Steady-state draws only perform one atomic load (zero locks).
    #[inline]
    fn flush_constants_if_dirty(&self, device: usize) {
        if !self.constants_dirty.load(Ordering::Acquire) {
            return;
        }
        let banks = {
            let guard = self.state.lock();
            guard.session.uniform_banks()
        };
        let vs_ok = upload_vs_constants(device, VS_CHUNK_CONST_START, &banks.vs_c250_to_c255);
        let ps_ok = upload_ps_constants(device, PS_CHUNK_CONST_START, &banks.ps_c218_to_c222);
        #[cfg(all(windows, target_arch = "x86", not(test)))]
        crate::region_engine::region_uv::flush_deferred_on_render_thread(device);
        if vs_ok && ps_ok {
            self.constants_dirty.store(false, Ordering::Release);
            self.state.lock().session.clear_constants_dirty();
        }
    }

    /// Run the locked Present pass: create/recreate the page-table texture when the device or
    /// side changed and upload a dirty page table, recording whether another pass is needed.
    fn present_work_locked(&self, guard: &mut RuntimeState, device: usize) {
        let RuntimeState { session, gpu } = guard;
        if !session.space().is_active() {
            self.present.complete_present(false);
            return;
        }
        let pt = session.page_table(ChunkLayerKind::Control);
        let needed_side = pt.side();
        gpu.ensure_page_table(device, needed_side);
        let mut still_pending = pt.is_dirty() || gpu.page_table_tex == 0;
        if pt.is_dirty() && gpu.page_table_tex != 0 {
            let side_u32 = u32::from(needed_side);
            if upload_rgba8_texture(
                device,
                gpu.page_table_tex,
                side_u32,
                side_u32,
                pt.bgra_bytes(),
            ) {
                session
                    .page_table_mut(ChunkLayerKind::Control)
                    .clear_dirty();
                still_pending = gpu.page_table_tex == 0;
            }
        }
        self.present.complete_present(still_pending);
    }
}

impl DeviceProxyObserver for ChunkRendererRuntime {
    fn on_device_created(&self, device: usize) {
        let mut guard = self.state.lock();
        let RuntimeState { session, gpu } = &mut *guard;
        let enabled = self.present.enabled();
        if enabled {
            gpu.ensure_page_table(device, session.page_table(ChunkLayerKind::Control).side());
        }
        let banks = session.uniform_banks();
        let vs_ok = upload_vs_constants(device, VS_CHUNK_CONST_START, &banks.vs_c250_to_c255);
        let ps_ok = upload_ps_constants(device, PS_CHUNK_CONST_START, &banks.ps_c218_to_c222);
        #[cfg(all(windows, target_arch = "x86", not(test)))]
        crate::region_engine::region_uv::flush_deferred_on_render_thread(device);
        if vs_ok && ps_ok {
            session.clear_constants_dirty();
            self.constants_dirty.store(false, Ordering::Release);
        }
        let pending = enabled
            && session.space().is_active()
            && (session.page_table(ChunkLayerKind::Control).is_dirty() || gpu.page_table_tex == 0);
        self.present.complete_present(pending);
    }

    fn on_reset_before(&self, device: usize) {
        let mut guard = self.state.lock();
        guard.gpu.release_all(device);
        self.present.arm();
    }

    fn on_reset_after(&self, device: usize, hr: i32) {
        if hr < 0 {
            return;
        }
        {
            let mut guard = self.state.lock();
            guard.session.mark_device_reset();
            let banks = guard.session.uniform_banks();
            let vs_ok = upload_vs_constants(device, VS_CHUNK_CONST_START, &banks.vs_c250_to_c255);
            let ps_ok = upload_ps_constants(device, PS_CHUNK_CONST_START, &banks.ps_c218_to_c222);
            if vs_ok && ps_ok {
                guard.session.clear_constants_dirty();
                self.constants_dirty.store(false, Ordering::Release);
            } else {
                self.constants_dirty.store(true, Ordering::Release);
            }
        }
        self.present.arm();
        #[cfg(target_arch = "x86")]
        crate::region_engine::region_uv::on_device_reset();
    }

    fn on_present_before(&self, device: usize) {
        // Bounded `control-map-rt-created side=<created> expected=<expected>` boot diagnostic:
        // reports the side the render-target manager actually resolved for the control family.
        #[cfg(all(windows, target_arch = "x86", not(test)))]
        crate::region_engine::report_control_map_rt_created();
        self.flush_constants_if_dirty(device);
        match self.present.take_plan() {
            PresentPlan::NoWork => (),
            PresentPlan::ReleaseGpu => {
                let mut guard = self.state.lock();
                guard.gpu.release_all(device);
            }
            PresentPlan::Work { release_gpu } => {
                let mut guard = self.state.lock();
                if release_gpu {
                    guard.gpu.release_all(device);
                }
                self.present_work_locked(&mut guard, device);
            }
        }
    }

    fn on_state_block_applied(&self) {
        // `IDirect3DStateBlock9::Apply` replays recorded VS/PS constants directly in the driver
        // and never calls `Set*ShaderConstantF`, so it can silently overwrite the reserved
        // `c250..=c255` / `c218..=c222` banks with stale values. Re-arm the flush so the next
        // draw/present re-uploads the active world space's banks before any retargeted program
        // reads them.
        self.constants_dirty.store(true, Ordering::Release);
    }

    fn on_dx_failure(
        &self,
        _device: usize,
        hresult: i32,
        stage: u32,
        width: u32,
        height: u32,
        format: u32,
        pool: u32,
    ) {
        // The device lane is the single D3D9 COM owner; this observer only forwards the failed
        // call's bounded scalars to the release-path `region-load stage=dx` diagnostics.
        crate::region_engine::load_diagnostics::emit_dx_failure(
            hresult,
            crate::region_engine::load_diagnostics::DxStage::from_code(stage),
            width,
            height,
            format,
            pool,
        );
    }

    fn transform_vertex_shader(&self, _device: usize, bytecode: &[u32]) -> Option<Vec<u32>> {
        if !self.present.enabled() {
            return None;
        }
        let bytes = dwords_to_bytes(bytecode);
        match retarget_vs30_for_chunk_renderer(&bytes) {
            Ok(Some(transformed)) => {
                let prev = self.vs_retargets.fetch_add(1, Ordering::Relaxed);
                if prev == 0 || (prev + 1).is_multiple_of(16) {
                    emit_log(
                        LogLevel::Debug,
                        &format!(
                            "CHUNK_SHADER vs_retargeted total={} sites={}",
                            prev + 1,
                            transformed.total_retargets()
                        ),
                    );
                }
                bytes_to_dwords(&transformed.bytecode)
            }
            Ok(None) => None,
            Err(err) => {
                emit_log(
                    LogLevel::Warning,
                    &format!("CHUNK_SHADER vs_skipped reason={err}"),
                );
                None
            }
        }
    }

    fn transform_pixel_shader(&self, _device: usize, bytecode: &[u32]) -> Option<Vec<u32>> {
        if !self.present.enabled() {
            return None;
        }
        let bytes = dwords_to_bytes(bytecode);
        match retarget_ps30_for_chunk_renderer(&bytes) {
            Ok(Some(transformed)) => {
                let prev = self.ps_retargets.fetch_add(1, Ordering::Relaxed);
                if matches!(
                    transformed.addressing_mode,
                    super::grid::ShaderAddressingMode::ToroidalWindow
                ) {
                    self.ps_toroidal_fallbacks.fetch_add(1, Ordering::Relaxed);
                }
                if prev == 0 || (prev + 1).is_multiple_of(8) {
                    emit_log(
                        LogLevel::Debug,
                        &format!(
                            "CHUNK_SHADER ps_retargeted total={} uv={} clip={} decal_proj={} mode={:?}",
                            prev + 1,
                            transformed.uv_retargets,
                            transformed.clip_retargets,
                            transformed.decal_proj_retargets,
                            transformed.addressing_mode,
                        ),
                    );
                }
                bytes_to_dwords(&transformed.bytecode)
            }
            Ok(None) => None,
            Err(err) => {
                emit_log(
                    LogLevel::Warning,
                    &format!("CHUNK_SHADER ps_skipped reason={err}"),
                );
                None
            }
        }
    }

    fn clamp_vs_constants(&self, _device: usize, start_reg: u32, count: u32) -> i32 {
        match clamp_constant_upload_count(
            start_reg,
            count,
            VS_CHUNK_CONST_START,
            VS_CHUNK_CONST_END,
        ) {
            Some(clamped) => clamped as i32,
            None => -1,
        }
    }

    fn clamp_ps_constants(&self, _device: usize, start_reg: u32, count: u32) -> i32 {
        match clamp_constant_upload_count(
            start_reg,
            count,
            PS_CHUNK_CONST_START,
            PS_CHUNK_CONST_END,
        ) {
            Some(clamped) => clamped as i32,
            None => -1,
        }
    }

    fn on_draw_primitive(
        &self,
        device: usize,
        _prim_type: u32,
        _start_vertex: u32,
        _prim_count: u32,
    ) -> bool {
        self.flush_constants_if_dirty(device);
        false
    }

    fn on_draw_indexed_primitive(
        &self,
        device: usize,
        _prim_type: u32,
        _base_vertex: i32,
        _min_vertex: u32,
        _num_vertices: u32,
        _start_index: u32,
        _prim_count: u32,
    ) -> bool {
        self.flush_constants_if_dirty(device);
        false
    }
}

fn emit_log(level: LogLevel, message: &str) {
    crate::win32_loader::emit_log(level, LogSourceType::Loader, LOG_SOURCE, message);
}
