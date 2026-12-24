#![cfg_attr(test, allow(dead_code))] // host test builds do not run the x86 D3D9 upload seam.
//! Terrain control-map UV scale uploader for the B2 spare-uniform lane.
//!
//! The retail terrain `vs_3_0` family folds `1 / 2048` into a program-local `DEF`, which D3D9
//! `def` semantics make read-only. The mount lane therefore retargets the anchored world-position
//! `mad` at the reserved spare-uniform register
//! ([`crate::shader_bytecode::SPARE_UNIFORM_REGISTER`], `c255`): `mad oT#.zw, r#.xyxy, c255.x,
//! c255.y`. This module owns the write side of that pair and the lifecycle that makes it safe:
//!
//! - the device pointer comes from the game's own `IDirect3DDevice9*` global
//!   ([`GAME_DEVICE_GLOBAL_RVA`]) — no new device hook and no `CreateDevice` interception;
//! - the read is build-gated: [`install`] is called only after the loader's verified-retail
//!   build check, and [`resolve_device`] also refuses a pointer that no longer matches the global;
//! - the host uploads `[scale, 0.5, scale, 0.5]` to `c255` with
//!   `IDirect3DDevice9::SetVertexShaderConstantF` (vtable slot 94, the game's `stdcall` convention)
//!   **once per city scope change** and once after `IDirect3DDevice9::Reset`, never per frame;
//!   `x`/`y` feed the terrain control-map `mad`s and `z`/`w` the runtime-authored grass billboard,
//!   so both patched families follow the same per-city upload;
//! - the same one call advances the register to `c254` and uploads **two** contiguous registers,
//!   `c254 = [ground_scale, 0.5, 0, 0]` for the compiled ground-decal family (the lot/bridge ground
//!   vertex programs that write the ground-decal `topDownUV`) and
//!   `c255 = [scale, 0.5, scale, 0.5]` for the terrain/billboard pair, so a city scope change still
//!   makes exactly one `SetVertexShaderConstantF` call;
//! - the reserved register is used by no retail program (inventory evidence on
//!   [`crate::shader_bytecode::SPARE_UNIFORM_REGISTER`] and
//!   [`crate::shader_bytecode::SPARE_GROUND_UNIFORM_REGISTER`]), so the only effect of the value is
//!   the retargeted multipliers.
//!
//! # Fail closed
//!
//! [`spare_uniform_ready`] is the mount lane's gate: it stays `false` until a successful upload is
//! recorded for the city side being mounted. The mount lane then leaves the terrain multipliers
//! retail and logs `REGION_UV skipped`, so a device that is absent, unreadable or reset between the
//! scope publish and the mount can never make terrain read an uninitialised `c255`.
//!
//! # Value
//!
//! - custom city: `scale = 1.0 / side_meters` (the control map is authored at `1 / city_meters`);
//! - vanilla / menu / region view: the retail `1.0 / 2048.0`, so a pixel cache that stays patched
//!   in memory after a city switch renders exactly like retail.
//!
//! # Testability
//!
//! The upload schedule ([`UploadSchedule`]) and the scale policy ([`scale_for_scope`]) are pure so
//! the host test target can prove "one upload per scope change, none in a simulated frame loop,
//! re-upload after Reset, retail fallback" without D3D. Only the Windows x86 release build adds the
//! native read/call and the `Reset` observation.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use parking_lot::Mutex;

pub(crate) use super::profile::RETAIL_CONTROL_MAP_SCALE;

/// The `0.5` control-map / billboard offset uploaded to the reserved register.
pub(crate) const SPARE_UNIFORM_HALF: f32 = 0.5;

/// Families and components the one spare-uniform upload feeds (`REGION_UV` / mount log line).
///
/// `terrain` is the 18 anchored control-map `mad`s, `decal` the rewritten `controlDecalPS`
/// literal, `lot-uv` the twelve lot/overlay `1 / 2048` `def`s, and `billboard` the runtime-authored
/// grass program, which reads `c255.z`/`c255.w` at draw time instead of a compile-time `def`.
/// `ground-decal` is the nine compiled lot/bridge ground vertex programs whose `topDownUV` now reads
/// `c254.x`/`c254.y`.
pub(crate) const SPARE_UNIFORM_FAMILIES: &str =
    "terrain:18,ground-decal:9,billboard:runtime,decal:1,lot-uv:12";

/// Reserved register/components the upload fills, named in the one `REGION_UV` line.
pub(crate) const SPARE_UNIFORM_REGISTERS: &str = "c254.x/y,c255.x/y/z/w";

/// Number of contiguous reserved registers the one upload fills (`c254` and `c255`).
///
/// The two registers must stay adjacent: the single per-city `SetVertexShaderConstantF` call starts
/// at [`crate::shader_bytecode::SPARE_GROUND_UNIFORM_REGISTER`] and fills
/// [`crate::shader_bytecode::SPARE_UNIFORM_REGISTER`], and [`spare_uniform_vector`] returns exactly
/// `4 * UPLOADED_REGISTER_COUNT` floats for that call.
pub(crate) const UPLOADED_REGISTER_COUNT: u32 = (crate::shader_bytecode::SPARE_UNIFORM_REGISTER
    - crate::shader_bytecode::SPARE_GROUND_UNIFORM_REGISTER)
    as u32
    + 1;

/// `IDirect3DDevice9::SetVertexShaderConstantF` vtable slot (`+0x178` on x86).
const SET_VERTEX_SHADER_CONSTANT_F_SLOT: usize = 94;

/// RVA of the game's `IDirect3DDevice9*` global (`VA 0x00E738A8` on the verified `10.3.6.0` image).
///
/// `UPLOADER.md` §2 records the engine dereferencing this global before its COM calls
/// (`A1 A8 38 E7 00` at RVAs `0x41E9FE`, `0x41EB31/50/6B/84`, `0x4224B4`, …); the value is a live
/// `IDirect3DDevice9*` while a device exists.
pub(crate) const GAME_DEVICE_GLOBAL_RVA: u32 = 0x00A7_38A8;

/// Which lifecycle point decided the one upload (`REGION_UV source=…`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UploadSource {
    /// City-scope publication (`load-dispatch`, `city-observation`, `template-declaration`).
    CityScope,
    /// Re-upload after `IDirect3DDevice9::Reset` reset the constant table.
    DeviceReset,
}

impl UploadSource {
    /// Stable source text for the `REGION_UV` line.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::CityScope => "city-scope",
            Self::DeviceReset => "device-reset",
        }
    }
}

/// The eight floats uploaded to the two reserved registers in one contiguous call.
///
/// The first four floats are `c254` (`x`/`y` the compiled ground-decal scale and `0.5` offset, `z`/`w`
/// zero); the last four are `c255` (`x`/`y` the terrain control-map scale and `0.5` offset, `z`/`w`
/// the runtime grass-billboard scale and `0.5` offset). All follow the active city, so one
/// `SetVertexShaderConstantF(device, c254, values, 2)` keeps every patched family current; the
/// retail `2048 m` value is `[1/2048, 0.5, 0, 0, 1/2048, 0.5, 1/2048, 0.5]`.
pub(crate) fn spare_uniform_vector(scale: f32) -> [f32; 8] {
    spare_uniform_vector_with(scale, super::layer_probe::disabled)
}

/// Build the spare-uniform vector honoring an explicit disabled-family predicate.
///
/// A disabled family keeps [`RETAIL_CONTROL_MAP_SCALE`] and the same `0.5` offset, so programs that
/// already read the reserved register fall back to the retail `2048 m` density. `height-map-uv` and
/// `world-ps-uv` share no component of this vector (the compiled height-map rewrite reads
/// `c255.x/.y` and is gated at its rewrite site instead).
pub(crate) fn spare_uniform_vector_with(
    scale: f32,
    disabled: impl Fn(super::layer_probe::LayerFamily) -> bool,
) -> [f32; 8] {
    use super::layer_probe::LayerFamily;
    let component = |family: LayerFamily| {
        if disabled(family) {
            RETAIL_CONTROL_MAP_SCALE
        } else {
            scale
        }
    };
    [
        component(LayerFamily::GroundDecalUv),
        SPARE_UNIFORM_HALF,
        0.0,
        0.0,
        component(LayerFamily::TerrainControlUv),
        SPARE_UNIFORM_HALF,
        component(LayerFamily::GrassBillboardUv),
        SPARE_UNIFORM_HALF,
    ]
}

/// Control-map scale for one city scope.
///
/// A custom city uses `1 / side_meters`; everything else (vanilla `2048 m`, the menu, the region
/// view, and a custom profile whose side is the retail one) uses [`RETAIL_CONTROL_MAP_SCALE`], so a
/// stale patched program always renders with the retail scale.
pub(crate) fn scale_for_scope(custom: bool, side_meters: u32) -> f32 {
    if custom && side_meters > super::profile::VANILLA_CITY_SIDE_METERS {
        1.0 / side_meters as f32
    } else {
        RETAIL_CONTROL_MAP_SCALE
    }
}

/// What [`UploadSchedule::publish`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UploadDecision {
    /// The device call ran and succeeded; the ledger records `(device, scale)`.
    Uploaded,
    /// The ledger already holds this `(device, scale)`; no device call was made.
    AlreadyCurrent,
    /// The device call failed; the ledger is cleared so the mount lane stays closed.
    Failed,
}

/// The one-upload-per-`(device, scale)` schedule.
///
/// A city-scope publish with the same device and scale identifier is idempotent (the UI
/// observation re-adopts the load-dispatch scope), so a scope re-publication and a frame loop both
/// make zero calls. A device reset or a device recreation changes the ledger key and forces exactly
/// one new upload.
///
/// A city-scope publication that must not call D3D9 from the caller thread records its scale as
/// **pending** until the render thread flushes it. The mount lane treats a matching pending scale
/// as ready (the render thread uploads it before the next draw) so the compiled surface cache is
/// built with the reserved-uniform programs on the first pass instead of mounting retail shaders
/// and remounting a frame later.
#[derive(Debug, Default)]
pub(crate) struct UploadSchedule {
    last: Option<(usize, u32)>,
    pending: Option<u32>,
}

impl UploadSchedule {
    /// Empty schedule: the next publish uploads.
    pub(crate) const fn new() -> Self {
        Self {
            last: None,
            pending: None,
        }
    }

    /// Whether an upload is outstanding for this `(device, scale)` pair.
    pub(crate) fn needs_upload(&self, device: usize, scale: f32) -> bool {
        self.last != Some((device, scale.to_bits()))
    }

    /// The `(device, scale)` pair the ledger last uploaded successfully, if any.
    pub(crate) fn last(&self) -> Option<(usize, u32)> {
        self.last
    }

    /// Whether `scale` is either already uploaded or queued for the render-thread flush.
    pub(crate) fn ready_for(&self, scale: f32) -> bool {
        let bits = scale.to_bits();
        self.last.is_some_and(|(_, uploaded)| uploaded == bits) || self.pending == Some(bits)
    }

    /// Record a deferred scale awaiting the render-thread upload.
    pub(crate) fn defer(&mut self, scale: f32) {
        self.pending = Some(scale.to_bits());
    }

    /// The deferred scale bits awaiting the render-thread upload, if any.
    pub(crate) fn pending(&self) -> Option<u32> {
        self.pending
    }

    /// Clear the pending deferred upload (it was flushed or superseded).
    pub(crate) fn clear_pending(&mut self) {
        self.pending = None;
    }

    /// Forget the ledger entry and any pending deferred upload (device unavailable or a call
    /// failed).
    pub(crate) fn clear(&mut self) {
        self.last = None;
        self.pending = None;
    }

    /// Publish one scope value through `upload`, honouring the one-call-per-key rule.
    ///
    /// `force` re-uploads the same pair (the device-`Reset` path, where the constant table is gone
    /// while the `(device, scale)` key is unchanged).
    pub(crate) fn publish(
        &mut self,
        device: usize,
        scale: f32,
        force: bool,
        upload: impl FnOnce(usize, f32) -> bool,
    ) -> UploadDecision {
        if !force && !self.needs_upload(device, scale) {
            return UploadDecision::AlreadyCurrent;
        }
        if upload(device, scale) {
            self.last = Some((device, scale.to_bits()));
            UploadDecision::Uploaded
        } else {
            self.last = None;
            UploadDecision::Failed
        }
    }
}

/// Whether the hook-free device global read and the constant call are compiled in.
static ENABLED: AtomicBool = AtomicBool::new(false);

/// The process-wide upload ledger.
static SCHEDULE: OnceLock<Mutex<UploadSchedule>> = OnceLock::new();

/// The last requested city scope, re-applied after a device reset.
static LAST_SCOPE: OnceLock<Mutex<Option<(bool, u32)>>> = OnceLock::new();

fn schedule() -> &'static Mutex<UploadSchedule> {
    SCHEDULE.get_or_init(|| Mutex::new(UploadSchedule::new()))
}

fn last_scope() -> &'static Mutex<Option<(bool, u32)>> {
    LAST_SCOPE.get_or_init(|| Mutex::new(None))
}

/// Arm or disarm the uploader.
///
/// The loader calls this only after its verified-retail build check succeeded; the default is
/// disarmed, so an unverified build never resolves a game global or touches a device vtable.
pub(crate) fn install(enabled: bool) {
    ENABLED.store(enabled, Ordering::Release);
    if !enabled {
        schedule().lock().clear();
        *last_scope().lock() = None;
    }
}

/// Whether a successful upload is recorded for every terrain program of a `city_meters` city.
///
/// This is the mount lane's gate: [`crate::resource_bridge::surface_targets::substitute_surface_resource`]
/// retargets the terrain multipliers only when this returns `true`.
pub(crate) fn spare_uniform_ready(city_meters: u32) -> bool {
    #[cfg(all(windows, target_arch = "x86", not(test)))]
    {
        if !ENABLED.load(Ordering::Acquire) {
            return false;
        }
        let expected_scale = scale_for_scope(true, city_meters);
        let expected = expected_scale.to_bits();
        let mut ledger = schedule().lock();
        if !ledger.ready_for(expected_scale) {
            return false;
        }
        if let Some((device, _)) = ledger.last().filter(|(_, bits)| *bits == expected) {
            if native::device_slot_valid(device) {
                return true;
            }
            ledger.clear();
            return false;
        }
        // The deferred upload runs on the render thread before the next draw, so a mount built in
        // between can already use the reserved-uniform programs when the device is resolvable.
        ledger.pending() == Some(expected) && native::resolve_device().is_ok()
    }
    #[cfg(not(all(windows, target_arch = "x86", not(test))))]
    {
        let _ = city_meters;
        false
    }
}

/// Publish one city scope: compute the scale, resolve the game's device and upload once.
///
/// Called by the single city-scope publication body
/// ([`super::activation::adopt_city_environment_at`]/[`super::activation::clear_city_scope`])
/// before the city's first draw. The device-global read happens once per scope change, and the
/// ledger suppresses the upload when the UI observation re-publishes the same scope.
pub(crate) fn on_city_scope(custom: bool, side_meters: u32, source: UploadSource) {
    #[cfg(all(windows, target_arch = "x86", not(test)))]
    {
        if !ENABLED.load(Ordering::Acquire) {
            log_skipped(side_meters, "install-disabled");
            return;
        }
        let scale = scale_for_scope(custom, side_meters);
        // Publish the requested scope before touching the ledger: the reset observer reads it
        // without ordering against the upload call, so it can never interleave with this lock.
        *last_scope().lock() = Some((custom, side_meters));
        let mut ledger = schedule().lock();
        let device = match native::resolve_device() {
            Ok(device) => device,
            Err(reason) => {
                ledger.clear();
                log_skipped(side_meters, reason);
                return;
            }
        };
        let mut upload_hr = 0i32;
        let decision = ledger.publish(device, scale, false, |device, scale| {
            upload_hr = native::upload_spare_uniform(device, scale);
            upload_hr >= 0
        });
        match decision {
            UploadDecision::Uploaded => {
                ledger.clear_pending();
                log_uploaded(side_meters, scale, device, source);
            }
            UploadDecision::AlreadyCurrent => ledger.clear_pending(),
            UploadDecision::Failed => {
                ledger.clear_pending();
                log_upload_failure(side_meters, upload_hr);
            }
        }
    }
    #[cfg(not(all(windows, target_arch = "x86", not(test))))]
    {
        let _ = (custom, side_meters, source);
    }
}

/// Record a city-scope change without invoking D3D9 COM methods on the caller thread.
///
/// Safe to invoke from `cEcoGame::InitGame` (`adopt_state_environment_from_state_header`), where
/// synchronous D3D9 COM calls would violate single-threaded D3D9 discipline (`AUD-D3D9-M4`). The
/// paired [`flush_deferred_on_render_thread`] uploads `c254..=c255` on the render thread before
/// the next draw executes.
pub(crate) fn defer_city_scope(custom: bool, side_meters: u32) {
    #[cfg(all(windows, target_arch = "x86", not(test)))]
    {
        if !ENABLED.load(Ordering::Acquire) {
            return;
        }
        *last_scope().lock() = Some((custom, side_meters));
        schedule()
            .lock()
            .defer(scale_for_scope(custom, side_meters));
    }
    #[cfg(not(all(windows, target_arch = "x86", not(test))))]
    let _ = (custom, side_meters);
}

/// Flush any deferred city-scope constant upload strictly on the D3D9 render thread.
pub(crate) fn flush_deferred_on_render_thread(device: usize) {
    #[cfg(all(windows, target_arch = "x86", not(test)))]
    {
        if !ENABLED.load(Ordering::Acquire) || device == 0 {
            return;
        }
        let Some((custom, side_meters)) = *last_scope().lock() else {
            return;
        };
        if !crate::chunk_renderer::runtime::city_space_active() {
            // RegionView/Menu use the retail `1/2048` bank from the chunk renderer; a deferred
            // City scope must not overwrite it before the next City draw.
            schedule().lock().clear_pending();
            return;
        }
        let scale = scale_for_scope(custom, side_meters);
        let mut ledger = schedule().lock();
        let mut upload_hr = 0i32;
        let decision = ledger.publish(device, scale, false, |device, scale| {
            upload_hr = native::upload_spare_uniform(device, scale);
            upload_hr >= 0
        });
        ledger.clear_pending();
        match decision {
            UploadDecision::Uploaded => {
                log_uploaded(side_meters, scale, device, UploadSource::CityScope);
            }
            UploadDecision::AlreadyCurrent => {}
            UploadDecision::Failed => log_upload_failure(side_meters, upload_hr),
        }
    }
    #[cfg(not(all(windows, target_arch = "x86", not(test))))]
    let _ = device;
}

/// Drop any pending deferred City upload when the chunk renderer leaves City space.
///
/// RegionView and Menu use the retail `1/2048` bank in
/// [`crate::chunk_renderer::runtime`], so a City scope queued before the transition must not be
/// uploaded over those values. The ledger keeps the last completed upload; returning to City
/// re-publishes or flushes the active city scope.
pub(crate) fn on_non_city_space() {
    #[cfg(all(windows, target_arch = "x86", not(test)))]
    schedule().lock().clear_pending();
}

/// Re-upload the last scope value after `IDirect3DDevice9::Reset` reset the constant table.
///
/// The reset observation calls this once with the scope the city is already running, so the value
/// comes back without a per-frame check.
pub(crate) fn on_device_reset() {
    #[cfg(all(windows, target_arch = "x86", not(test)))]
    {
        if !ENABLED.load(Ordering::Acquire) {
            return;
        }
        if !crate::chunk_renderer::runtime::city_space_active() {
            schedule().lock().clear_pending();
            return;
        }
        let Some((custom, side_meters)) = *last_scope().lock() else {
            return;
        };
        let scale = scale_for_scope(custom, side_meters);
        let mut ledger = schedule().lock();
        let device = match native::resolve_device() {
            Ok(device) => device,
            Err(reason) => {
                ledger.clear();
                log_skipped(side_meters, reason);
                return;
            }
        };
        let mut upload_hr = 0i32;
        let decision = ledger.publish(device, scale, true, |device, scale| {
            upload_hr = native::upload_spare_uniform(device, scale);
            upload_hr >= 0
        });
        match decision {
            UploadDecision::Uploaded => {
                ledger.clear_pending();
                log_uploaded(side_meters, scale, device, UploadSource::DeviceReset);
            }
            UploadDecision::AlreadyCurrent => ledger.clear_pending(),
            UploadDecision::Failed => {
                ledger.clear_pending();
                log_upload_failure(side_meters, upload_hr);
            }
        }
    }
}

/// Emit the one successful `REGION_UV` line.
fn log_uploaded(side_meters: u32, scale: f32, device: usize, source: UploadSource) {
    let line = format!(
        "REGION_UV side={side_meters} scale={scale:.9} device=0x{device:08X} source={} \
         registers={SPARE_UNIFORM_REGISTERS} families={SPARE_UNIFORM_FAMILIES}",
        source.as_str(),
    );
    log_region_uv(&line);
}

/// Emit the one `REGION_UV skipped` line for a device the uploader cannot use.
fn log_skipped(side_meters: u32, reason: &str) {
    log_region_uv(&format!(
        "REGION_UV skipped side={side_meters} reason={reason}"
    ));
}

/// Report a failed spare-uniform upload: the existing `REGION_UV skipped` line plus the
/// `region-load stage=dx` Warning carrying the original `SetVertexShaderConstantF` HRESULT.
///
/// `width` carries `side_meters`, so the bounded `resource=upload:side=<n>m` token names the
/// city scope whose `c254..=c255` upload failed; the DX ledger bounds repeats per load.
#[cfg_attr(not(all(windows, target_arch = "x86", not(test))), allow(dead_code))]
fn log_upload_failure(side_meters: u32, hresult: i32) {
    log_skipped(side_meters, "upload-failed");
    super::load_diagnostics::emit_dx_failure(
        hresult,
        super::load_diagnostics::DxStage::Upload,
        side_meters,
        0,
        0,
        0,
    );
}

/// Emit one `REGION_UV` line on the shipped loader target.
fn log_region_uv(line: &str) {
    #[cfg(all(windows, target_arch = "x86", not(test)))]
    crate::win32_loader::emit_log(
        simoder_core::LogLevel::Info,
        simoder_core::LogSourceType::Loader,
        "simoder.region",
        line,
    );
    #[cfg(not(all(windows, target_arch = "x86", not(test))))]
    let _ = line;
}

/// Native device resolution and constant upload (delegating `Reset` observation to the single
/// owner [`crate::device_proxy::native`], `AUD-D3D9-M8`).
#[cfg(all(windows, target_arch = "x86", not(test)))]
#[allow(unsafe_code)]
mod native {
    use std::ffi::c_void;

    use super::{GAME_DEVICE_GLOBAL_RVA, SET_VERTEX_SHADER_CONSTANT_F_SLOT, spare_uniform_vector};
    use crate::win32_hook_util::{main_module_base, read_struct};

    /// `IDirect3DDevice9::SetVertexShaderConstantF` (`HRESULT`, `stdcall` on x86).
    type FnSetVertexShaderConstantF =
        unsafe extern "system" fn(*mut c_void, u32, *const f32, u32) -> i32;

    /// Resolve the live `IDirect3DDevice9*` from the game's own global.
    ///
    /// Fails closed at every step: a missing/relocated image, a null or misaligned device, an
    /// unreadable device object, vtable or `SetVertexShaderConstantF` slot all leave the ledger
    /// clear and the mount lane on the retail path.
    pub(super) fn resolve_device() -> Result<usize, &'static str> {
        let proxy_dev = crate::device_proxy::native::active_device();
        if proxy_dev != 0 && proxy_dev.is_multiple_of(std::mem::align_of::<usize>()) {
            return Ok(proxy_dev);
        }
        let base = main_module_base().ok_or("main-module-unavailable")?;
        let global = base.wrapping_add(GAME_DEVICE_GLOBAL_RVA).wrapping_add(0) as usize;
        let device = read_struct::<u32>(global).ok_or("device-global-unreadable")? as usize;
        if device == 0 {
            return Err("device-not-created");
        }
        if !device.is_multiple_of(std::mem::align_of::<usize>()) {
            return Err("device-misaligned");
        }
        let vtable = device_vtable(device).ok_or("device-vtable-unreadable")?;
        if constant_slot(vtable).is_none() {
            return Err("device-constant-slot-unreadable");
        }
        Ok(device)
    }

    /// Whether `device` is still the live game device and still has a readable constant slot.
    pub(super) fn device_slot_valid(device: usize) -> bool {
        let proxy_dev = crate::device_proxy::native::active_device();
        if proxy_dev != 0 && proxy_dev == device {
            return true;
        }
        let Ok(base) = main_module_base().ok_or(()) else {
            return false;
        };
        let global = base.wrapping_add(GAME_DEVICE_GLOBAL_RVA).wrapping_add(0) as usize;
        let Ok(current) = read_struct::<u32>(global).ok_or(()) else {
            return false;
        };
        current as usize == device
            && device_vtable(device).is_some_and(|vtable| constant_slot(vtable).is_some())
    }

    fn device_vtable(device: usize) -> Option<usize> {
        let vtable = read_struct::<u32>(device)? as usize;
        (vtable != 0 && vtable.is_multiple_of(std::mem::align_of::<usize>())).then_some(vtable)
    }

    fn constant_slot(vtable: usize) -> Option<usize> {
        let entry = read_struct::<u32>(
            vtable + SET_VERTEX_SHADER_CONSTANT_F_SLOT * std::mem::size_of::<usize>(),
        )? as usize;
        (entry != 0).then_some(entry)
    }

    /// Upload the two contiguous reserved vertex-shader constant registers in one call.
    ///
    /// The device pointer came from a validated [`super::resolve_device`] read; the function slot
    /// is re-read here so a device recreated between validation and the call fails closed instead of
    /// calling a stale entry. Returns the original `SetVertexShaderConstantF` HRESULT
    /// (`D3DERR_INVALIDCALL` when the vtable/slot is unreadable) so the caller can report it as
    /// `region-load stage=dx … stage=upload`.
    pub(super) fn upload_spare_uniform(device: usize, scale: f32) -> i32 {
        const D3DERR_INVALIDCALL: i32 = 0x8876_086C_u32 as i32;
        let values = spare_uniform_vector(scale);
        if device == crate::device_proxy::native::active_device() && device != 0 {
            return crate::device_proxy::native::upload_vs_constants_hr(
                device,
                u32::from(crate::shader_bytecode::SPARE_GROUND_UNIFORM_REGISTER),
                &values,
            );
        }
        let Some(vtable) = device_vtable(device) else {
            return D3DERR_INVALIDCALL;
        };
        let Some(entry) = constant_slot(vtable) else {
            return D3DERR_INVALIDCALL;
        };
        // SAFETY: `entry` is the device's live `SetVertexShaderConstantF` slot from the validated
        // COM vtable, which uses the `stdcall` convention on x86 — the same ABI the game calls.
        let set_constant: FnSetVertexShaderConstantF = unsafe { std::mem::transmute(entry) };
        // SAFETY: `device` is a live `IDirect3DDevice9*`, the destination register is the reserved
        // `c254`, `values` is an eight-float array with count 2, and the call only sets device
        // state. The two registers (`c254`/`c255`) are both reserved and unread by retail programs.
        unsafe {
            set_constant(
                device as *mut c_void,
                u32::from(crate::shader_bytecode::SPARE_GROUND_UNIFORM_REGISTER),
                values.as_ptr(),
                super::UPLOADED_REGISTER_COUNT,
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fake device that counts the constant calls the schedule makes.
    struct FakeDevice {
        calls: Vec<(usize, f32)>,
        fail: bool,
    }

    impl FakeDevice {
        fn new() -> Self {
            Self {
                calls: Vec::new(),
                fail: false,
            }
        }

        fn upload(&mut self, device: usize, scale: f32) -> bool {
            if self.fail {
                return false;
            }
            self.calls.push((device, scale));
            true
        }
    }

    #[test]
    fn one_upload_per_scope_change_and_none_in_a_simulated_frame_loop() {
        let mut schedule = UploadSchedule::new();
        let mut device = FakeDevice::new();
        assert_eq!(
            schedule.publish(0x100, scale_for_scope(true, 8192), false, |d, s| {
                device.upload(d, s)
            }),
            UploadDecision::Uploaded
        );
        // The UI observation re-adopts the same scope and a frame loop keeps calling publish.
        for _ in 0..10_000 {
            assert_eq!(
                schedule.publish(0x100, scale_for_scope(true, 8192), false, |d, s| {
                    device.upload(d, s)
                }),
                UploadDecision::AlreadyCurrent
            );
        }
        assert_eq!(device.calls.len(), 1, "no per-frame upload calls");
        assert_eq!(device.calls[0].1, 1.0 / 8192.0);
        assert_eq!(
            spare_uniform_vector(device.calls[0].1),
            [
                1.0 / 8192.0,
                0.5,
                0.0,
                0.0,
                1.0 / 8192.0,
                0.5,
                1.0 / 8192.0,
                0.5
            ],
            "the one call fills the ground-decal (c254.x/y), terrain (c255.x/y) and billboard \
             (c255.z/w) families"
        );
    }

    /// A deferred City scope is optimistically ready for the surface mount until the render thread
    /// flushes it, while a different city side stays not-ready so a mixed-size switch cannot reuse
    /// stale patched programs.
    #[test]
    fn a_deferred_scope_is_ready_until_the_render_thread_flushes_it() {
        let mut schedule = UploadSchedule::new();
        let scale = scale_for_scope(true, 4096);
        assert!(!schedule.ready_for(scale));
        schedule.defer(scale);
        assert!(schedule.ready_for(scale));
        assert!(!schedule.ready_for(scale_for_scope(true, 8192)));
        assert_eq!(schedule.pending(), Some(scale.to_bits()));

        // A failed upload clears both the ledger and pending readiness (fail closed).
        let mut device = FakeDevice::new();
        device.fail = true;
        assert_eq!(
            schedule.publish(0x100, scale, false, |d, s| device.upload(d, s)),
            UploadDecision::Failed
        );
        schedule.clear_pending();
        assert!(!schedule.ready_for(scale));

        // A successful deferred flush makes the scale ready through the ledger.
        schedule.defer(scale);
        device.fail = false;
        assert_eq!(
            schedule.publish(0x100, scale, false, |d, s| device.upload(d, s)),
            UploadDecision::Uploaded
        );
        schedule.clear_pending();
        assert!(schedule.ready_for(scale));
        assert_eq!(schedule.last(), Some((0x100, scale.to_bits())));
    }

    #[test]
    fn an_upload_failure_stays_fail_closed_until_the_next_publish() {
        let mut schedule = UploadSchedule::new();
        let mut device = FakeDevice::new();
        device.fail = true;
        assert_eq!(
            schedule.publish(0x100, 1.0 / 4096.0, false, |d, s| { device.upload(d, s) }),
            UploadDecision::Failed
        );
        assert_eq!(schedule.last(), None);
        device.fail = false;
        assert_eq!(
            schedule.publish(0x100, 1.0 / 4096.0, false, |d, s| { device.upload(d, s) }),
            UploadDecision::Uploaded
        );
    }

    #[test]
    fn device_reset_forces_exactly_one_reupload_of_the_same_scale() {
        let mut schedule = UploadSchedule::new();
        let mut device = FakeDevice::new();
        schedule.publish(0x100, 1.0 / 8192.0, false, |d, s| device.upload(d, s));
        assert_eq!(
            schedule.publish(0x100, 1.0 / 8192.0, false, |d, s| { device.upload(d, s) }),
            UploadDecision::AlreadyCurrent
        );
        assert_eq!(
            schedule.publish(0x100, 1.0 / 8192.0, true, |d, s| { device.upload(d, s) }),
            UploadDecision::Uploaded
        );
        assert_eq!(device.calls.len(), 2);
    }

    #[test]
    fn a_recreated_device_forces_one_upload() {
        let mut schedule = UploadSchedule::new();
        let mut device = FakeDevice::new();
        schedule.publish(0x100, 1.0 / 8192.0, false, |d, s| device.upload(d, s));
        assert_eq!(
            schedule.publish(0x200, 1.0 / 8192.0, false, |d, s| { device.upload(d, s) }),
            UploadDecision::Uploaded
        );
        assert_eq!(device.calls.len(), 2);
    }

    #[test]
    fn side_scale_values_and_vanilla_retail_fallback() {
        assert_eq!(scale_for_scope(false, 2048), RETAIL_CONTROL_MAP_SCALE);
        assert_eq!(scale_for_scope(false, 8192), RETAIL_CONTROL_MAP_SCALE);
        for side in [2048u32, 4096, 8192, 16_384, 32_768] {
            let custom = side > 2048;
            let expected = if custom {
                1.0 / side as f32
            } else {
                RETAIL_CONTROL_MAP_SCALE
            };
            assert_eq!(scale_for_scope(custom, side), expected);
        }
        assert_eq!(
            spare_uniform_vector(1.0 / 8192.0),
            [
                1.0 / 8192.0,
                0.5,
                0.0,
                0.0,
                1.0 / 8192.0,
                0.5,
                1.0 / 8192.0,
                0.5
            ],
            "c254 ground-decal and c255 terrain/billboard components follow the city scale"
        );
    }

    #[test]
    fn layer_probe_disabled_families_get_retail_scale_components() {
        use super::super::layer_probe::{self, LayerFamily};

        let scale = 1.0 / 8192.0;
        let all_off = layer_probe::mask_of(&[
            LayerFamily::TerrainControlUv,
            LayerFamily::GroundDecalUv,
            LayerFamily::GrassBillboardUv,
            LayerFamily::HeightMapUv,
            LayerFamily::WorldPsUv,
        ]);
        assert_eq!(
            spare_uniform_vector_with(scale, |family| layer_probe::disabled_in(all_off, family)),
            [
                1.0 / 2048.0,
                0.5,
                0.0,
                0.0,
                1.0 / 2048.0,
                0.5,
                1.0 / 2048.0,
                0.5
            ],
            "a disabled family falls back to the retail 1/2048 scale while keeping the 0.5 offset"
        );

        // Families whose rewrite is gated elsewhere (height-map-uv shares c255.x/.y with the
        // terrain control map; world-ps-uv owns c222) must not change the spare-uniform vector.
        let elsewhere = layer_probe::mask_of(&[LayerFamily::HeightMapUv, LayerFamily::WorldPsUv]);
        assert_eq!(
            spare_uniform_vector_with(scale, |family| layer_probe::disabled_in(elsewhere, family)),
            [scale, 0.5, 0.0, 0.0, scale, 0.5, scale, 0.5]
        );
        assert!(layer_probe::disabled_in(
            elsewhere,
            LayerFamily::HeightMapUv
        ));
        assert!(layer_probe::disabled_in(elsewhere, LayerFamily::WorldPsUv));
    }

    /// The one contiguous upload payload names every patched family for `4 km`/`8 km` and the
    /// vanilla retail fallback, so a mount cannot leave a retargeted program reading a stale value.
    #[test]
    fn the_upload_payload_carries_the_ground_decal_family_for_every_city_side() {
        assert_eq!(
            SPARE_UNIFORM_REGISTERS, "c254.x/y,c255.x/y/z/w",
            "one upload covers the ground-decal register and the terrain/billboard register"
        );
        for family in [
            "terrain:18",
            "ground-decal:9",
            "billboard:runtime",
            "decal:1",
            "lot-uv:12",
        ] {
            assert!(
                SPARE_UNIFORM_FAMILIES.contains(family),
                "REGION_UV families must name {family}: {SPARE_UNIFORM_FAMILIES}"
            );
        }
        for (custom, side) in [(false, 2048u32), (true, 4096), (true, 8192)] {
            let scale = scale_for_scope(custom, side);
            let expected = if custom {
                1.0 / side as f32
            } else {
                RETAIL_CONTROL_MAP_SCALE
            };
            assert_eq!(scale, expected);
            assert_eq!(
                spare_uniform_vector(scale),
                [expected, 0.5, 0.0, 0.0, expected, 0.5, expected, 0.5],
                "side={side} must upload the ground-decal and terrain/billboard pairs together"
            );
        }
    }

    #[test]
    fn the_pinned_device_global_matches_the_verified_image_va() {
        // `UPLOADER.md` §2: absolute VA 0x00E738A8 on the image linked at 0x00400000.
        assert_eq!(GAME_DEVICE_GLOBAL_RVA, 0x00E7_38A8 - 0x0040_0000);
        assert_eq!(SET_VERTEX_SHADER_CONSTANT_F_SLOT, 94);
        assert_eq!(
            crate::device_proxy::D3d9HookSlot::Reset.com_vtable_index(),
            16
        );
    }

    #[test]
    fn the_build_gate_starts_disarmed_and_keeps_the_mount_lane_closed() {
        install(false);
        assert!(!ENABLED.load(Ordering::Acquire));
        assert!(
            !spare_uniform_ready(8192),
            "disarmed uploader never patches"
        );
        // A failed device call clears the ledger, so the next mount also stays retail.
        let mut schedule = UploadSchedule::new();
        let mut device = FakeDevice::new();
        device.fail = true;
        assert_eq!(
            schedule.publish(0x100, 1.0 / 8192.0, false, |d, s| { device.upload(d, s) }),
            UploadDecision::Failed
        );
        assert_eq!(schedule.last(), None);
        assert!(!spare_uniform_ready(8192));
    }
}
