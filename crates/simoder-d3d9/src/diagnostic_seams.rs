#![allow(unsafe_code)]
#![cfg_attr(not(all(target_arch = "x86", not(test))), allow(dead_code))]

//! Generic runtime-armed diagnostic seams (`SimoderModule_SetDiagnosticSeamsV1`).
//!
//! Simoder exposes inert hooks and seams; a separately installed diagnostic mod arms them at runtime
//! to profile or capture without a special host build. This module owns the additive native table
//! (`SdDiagnosticSeamsV1`), the owner-scoped arming state, and the minimal generic capture/hook
//! primitives the diagnostic mod drives:
//!
//! - **Renderer layer-scaling overrides.** [`layer_probe`] owns the generic [`LayerFamily`] set and
//!   the process-wide override mask; this module exposes `set_layer_overrides`,
//!   `clear_layer_overrides` and `layer_overrides` gated to the installing owner. Token parsing,
//!   policy and reporting live in the diagnostic mod; the host never reads a probe file.
//! - **Render-target/texture/draw capture seam.** The host keeps only the raw D3D9 readback and
//!   event callbacks (`d3d9_frame.c`) and installs the sink callbacks an admitted mod provides;
//!   selection, scheduling, encoding and file output live in the diagnostic mod. The seam is
//!   disarmed (`simoder_capture_armed == 0`, null callbacks) until a mod installs a sink, and
//!   `uninstall`/owner teardown clears it.
//! - **Native hook profiling.** The existing `SdHostHooksV1` table already exposes inert hooks on
//!   the catalogued seam targets; the diagnostic mod uses it directly for call profiling, so this
//!   table adds no second hook mechanism.
//!
//! Every seam defaults off: no diagnostic behavior exists until an admitted native owner arms one,
//! and `deactivate_native_owner` clears that owner's arming. The table layout is `#[repr(C, packed(4))]`
//! with compile-time size/offset assertions for the shipped x86 and host-test x64 ABIs.

use std::mem::{align_of, offset_of, size_of};
use std::sync::OnceLock;

use parking_lot::Mutex;
use simoder_mods::{SdHandle, SdHeader, SdResult};

use crate::native_host_ext::owner_is_active;
use crate::region_engine::layer_probe;

/// Schema version of [`SdDiagnosticSeamsV1Raw`], [`SdRenderCaptureSinkV1Raw`] and
/// [`SdRenderCaptureControlV1Raw`] (`1`).
pub(crate) const SD_DIAGNOSTIC_SEAMS_V1_VERSION: u32 = 1;

/// Capture interest callback: return non-zero to inspect the bound render targets this presentation.
pub(crate) type CaptureInterest = extern "C" fn(device: usize) -> i32;
/// Capture selection callback: return the accepted sequence number, or `0` to decline the target.
pub(crate) type CaptureAccept =
    extern "C" fn(rt: usize, width: u32, height: u32, format: u32) -> u64;
/// Capture pixel callback: raw locked bytes valid only for the duration of the call.
pub(crate) type CapturePixels = extern "C" fn(
    seq: u64,
    rt: usize,
    width: u32,
    height: u32,
    format: u32,
    pitch: i32,
    pixels: *const u8,
);
/// Capture failure callback: native readback failed at `stage` for `seq`.
pub(crate) type CaptureFailed = extern "C" fn(seq: u64, stage: i32);
/// Capture bind callback: a surface became a render target; return non-zero to retain it.
pub(crate) type CaptureBind = extern "C" fn(
    device: usize,
    rt: usize,
    index: u32,
    width: u32,
    height: u32,
    format: u32,
) -> i32;
/// Capture texture callback: a texture was created; return non-zero to retain it.
pub(crate) type CaptureTexture = extern "C" fn(
    device: usize,
    texture: usize,
    width: u32,
    height: u32,
    format: u32,
    usage: u32,
    pool: u32,
    levels: u32,
) -> i32;
/// Capture set-texture callback: a texture was bound for sampling; return its accepted sequence.
pub(crate) type CaptureSetTexture = extern "C" fn(
    device: usize,
    texture: usize,
    sampler: u32,
    width: u32,
    height: u32,
    format: u32,
    usage: u32,
    pool: u32,
    levels: u32,
) -> u64;
/// Draw-capture presentation-boundary callback: non-zero keeps recording.
pub(crate) type DrawFrame = extern "C" fn(device: usize) -> i32;
/// Draw-capture per-draw callback: a negative result ends the native gather for this run.
pub(crate) type DrawSink = extern "C" fn(record: *const u8) -> i32;

/// Owner-scoped generic render-capture sink supplied by a diagnostic mod.
///
/// The host validates the header, owner and required surface callbacks, then passes the copied
/// process-lifetime callback addresses to the D3D9 capture shims. Draw capture is optional: either
/// both draw callbacks and a valid layout are supplied, or draw capture stays off. The mod is
/// responsible for its own scheduling, bounds, encoding and output; callbacks may call the control
/// table's readback functions synchronously on the render thread.
#[repr(C, packed(4))]
#[derive(Clone, Copy)]
pub(crate) struct SdRenderCaptureSinkV1Raw {
    /// Negotiation header (`size == size_of::<Self>()`, `version = 1`).
    pub(crate) header: SdHeader,
    /// Installing owner handle; must equal the caller's handle.
    pub(crate) owner: SdHandle,
    /// Presentation interest callback (required).
    pub(crate) want_present: Option<CaptureInterest>,
    /// Render-target selection callback (required).
    pub(crate) accept_target: Option<CaptureAccept>,
    /// Readback pixel delivery callback (required).
    pub(crate) pixels: Option<CapturePixels>,
    /// Readback failure callback (required).
    pub(crate) failed: Option<CaptureFailed>,
    /// Render-target bind callback (required).
    pub(crate) bind: Option<CaptureBind>,
    /// Texture creation callback (required).
    pub(crate) texture: Option<CaptureTexture>,
    /// Sampling bind callback (required).
    pub(crate) set_texture: Option<CaptureSetTexture>,
    /// Optional draw-capture presentation callback (paired with `draw_sink`).
    pub(crate) draw_frame: Option<DrawFrame>,
    /// Optional draw-capture record callback (paired with `draw_frame`).
    pub(crate) draw_sink: Option<DrawSink>,
    /// Size of the native draw record the mod's `draw_sink` reads.
    pub(crate) draw_record_size: u32,
    /// Leading shader-byte prefix capacity the mod expects per shader.
    pub(crate) draw_prefix_bytes: u32,
    /// Maximum shader bytes the native draw gather may copy.
    pub(crate) draw_max_shader_copy_bytes: u32,
}

/// Host capture primitives called by a diagnostic mod's sink callbacks.
///
/// Every entry is owner-gated: a call from a handle other than the installed capture owner is a
/// no-op. `read_surface`/`read_texture` trigger one synchronous native readback whose pixels arrive
/// through the sink's `pixels` callback; `release_surface`/`release_texture` drop a retained COM
/// reference the sink accepted earlier.
#[repr(C, packed(4))]
#[derive(Clone, Copy)]
pub(crate) struct SdRenderCaptureControlV1Raw {
    /// Negotiation header (`size == size_of::<Self>()`, `version = 1`).
    pub(crate) header: SdHeader,
    /// Read one retained render target/surface back for `seq`.
    pub(crate) read_surface:
        Option<unsafe extern "C" fn(owner: SdHandle, device: usize, surface: usize, seq: u64)>,
    /// Read one retained texture's level 0 back for `seq`.
    pub(crate) read_texture:
        Option<unsafe extern "C" fn(owner: SdHandle, texture: usize, seq: u64)>,
    /// Release one retained surface.
    pub(crate) release_surface: Option<unsafe extern "C" fn(owner: SdHandle, surface: usize)>,
    /// Release one retained texture.
    pub(crate) release_texture: Option<unsafe extern "C" fn(owner: SdHandle, texture: usize)>,
}

/// Additive host table delivered to a native mod via `SimoderModule_SetDiagnosticSeamsV1`.
#[repr(C, packed(4))]
pub(crate) struct SdDiagnosticSeamsV1Raw {
    /// Negotiation header (`size == size_of::<Self>()`, `version = 1`).
    pub(crate) header: SdHeader,
    /// Host-issued owner identity of this module generation.
    pub(crate) owner: SdHandle,
    /// Replace the disabled layer-scaling family mask (bits of [`layer_probe::LayerFamily`]).
    pub(crate) set_layer_overrides: Option<unsafe extern "C" fn(SdHandle, u32) -> u32>,
    /// Clear this owner's layer-scaling overrides (every family enabled).
    pub(crate) clear_layer_overrides: Option<unsafe extern "C" fn(SdHandle) -> u32>,
    /// Write the current layer-scaling mask (zero when unarmed).
    pub(crate) layer_overrides: Option<unsafe extern "C" fn(SdHandle, *mut u32) -> u32>,
    /// Install this owner's render-capture sink; replaces an existing sink of the same owner.
    pub(crate) install_render_capture:
        Option<unsafe extern "C" fn(SdHandle, *const SdRenderCaptureSinkV1Raw) -> u32>,
    /// Remove this owner's render-capture sink and disarm every capture callback.
    pub(crate) uninstall_render_capture: Option<unsafe extern "C" fn(SdHandle) -> u32>,
    /// Stable host capture-primitive table used by the sink callbacks.
    pub(crate) render_capture: *const SdRenderCaptureControlV1Raw,
}

// SAFETY: the ABI tables hold owner handles and process-lifetime function/data pointers only;
// their fields are immutable after publishing and no interior mutability is reachable through them.
unsafe impl Send for SdRenderCaptureSinkV1Raw {}
unsafe impl Sync for SdRenderCaptureSinkV1Raw {}
unsafe impl Send for SdRenderCaptureControlV1Raw {}
// SAFETY: the ABI tables hold owner handles and process-lifetime function/data pointers only; fields are immutable after publishing and no interior mutability is reachable through them.
unsafe impl Sync for SdRenderCaptureControlV1Raw {}
unsafe impl Send for SdDiagnosticSeamsV1Raw {}
unsafe impl Sync for SdDiagnosticSeamsV1Raw {}

const _: () = {
    assert!(align_of::<SdRenderCaptureSinkV1Raw>() <= 4);
    assert!(align_of::<SdRenderCaptureControlV1Raw>() <= 4);
    assert!(align_of::<SdDiagnosticSeamsV1Raw>() <= 4);
    assert!(offset_of!(SdRenderCaptureSinkV1Raw, owner) == 8);
    assert!(offset_of!(SdRenderCaptureSinkV1Raw, want_present) == 16);
    assert!(offset_of!(SdDiagnosticSeamsV1Raw, owner) == 8);
    assert!(offset_of!(SdDiagnosticSeamsV1Raw, set_layer_overrides) == 16);
};

#[cfg(target_pointer_width = "32")]
const _: () = {
    assert!(size_of::<SdRenderCaptureSinkV1Raw>() == 64);
    assert!(offset_of!(SdRenderCaptureSinkV1Raw, pixels) == 24);
    assert!(offset_of!(SdRenderCaptureSinkV1Raw, draw_frame) == 44);
    assert!(offset_of!(SdRenderCaptureSinkV1Raw, draw_sink) == 48);
    assert!(offset_of!(SdRenderCaptureSinkV1Raw, draw_record_size) == 52);
    assert!(size_of::<SdRenderCaptureControlV1Raw>() == 24);
    assert!(size_of::<SdDiagnosticSeamsV1Raw>() == 40);
    assert!(offset_of!(SdDiagnosticSeamsV1Raw, clear_layer_overrides) == 20);
    assert!(offset_of!(SdDiagnosticSeamsV1Raw, layer_overrides) == 24);
    assert!(offset_of!(SdDiagnosticSeamsV1Raw, install_render_capture) == 28);
    assert!(offset_of!(SdDiagnosticSeamsV1Raw, uninstall_render_capture) == 32);
    assert!(offset_of!(SdDiagnosticSeamsV1Raw, render_capture) == 36);
};

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(size_of::<SdRenderCaptureSinkV1Raw>() == 100);
    assert!(offset_of!(SdRenderCaptureSinkV1Raw, pixels) == 32);
    assert!(offset_of!(SdRenderCaptureSinkV1Raw, draw_frame) == 72);
    assert!(offset_of!(SdRenderCaptureSinkV1Raw, draw_sink) == 80);
    assert!(offset_of!(SdRenderCaptureSinkV1Raw, draw_record_size) == 88);
    assert!(size_of::<SdRenderCaptureControlV1Raw>() == 40);
    assert!(size_of::<SdDiagnosticSeamsV1Raw>() == 64);
    assert!(offset_of!(SdDiagnosticSeamsV1Raw, layer_overrides) == 32);
    assert!(offset_of!(SdDiagnosticSeamsV1Raw, uninstall_render_capture) == 48);
    assert!(offset_of!(SdDiagnosticSeamsV1Raw, render_capture) == 56);
};

/// One owner's armed seam state; the process-wide instance is [`SEAMS`].
#[derive(Debug, Default, PartialEq, Eq)]
struct SeamState {
    /// Owner that armed layer scaling, if any.
    layer_owner: Option<SdHandle>,
    /// Current disabled-family mask, clamped to the known family bits.
    layer_mask: u32,
    /// Owner that installed the render-capture sink, if any.
    capture_owner: Option<SdHandle>,
}

impl SeamState {
    /// Apply `mask` for `owner`; another owner's active arming is a conflict.
    fn set_layer(&mut self, owner: SdHandle, mask: u32) -> Result<u32, SdResult> {
        match self.layer_owner {
            Some(current) if current != owner => return Err(SdResult::Conflict),
            _ => {}
        }
        let clamped = mask & layer_probe::ALL_LAYER_FAMILIES_MASK;
        self.layer_owner = Some(owner);
        self.layer_mask = clamped;
        Ok(clamped)
    }

    /// Clear layer overrides if `owner` holds them; clearing when unarmed is a no-op.
    fn clear_layer(&mut self, owner: SdHandle) -> Result<(), SdResult> {
        match self.layer_owner {
            Some(current) if current != owner => Err(SdResult::Conflict),
            _ => {
                self.layer_owner = None;
                self.layer_mask = 0;
                Ok(())
            }
        }
    }

    /// Install the capture sink for `owner`; another owner's active sink is a conflict.
    fn install_capture(&mut self, owner: SdHandle) -> Result<(), SdResult> {
        match self.capture_owner {
            Some(current) if current != owner => Err(SdResult::Conflict),
            _ => {
                self.capture_owner = Some(owner);
                Ok(())
            }
        }
    }

    /// Remove the capture sink if `owner` owns it; uninstalling when disarmed is a no-op.
    fn uninstall_capture(&mut self, owner: SdHandle) -> Result<(), SdResult> {
        match self.capture_owner {
            Some(current) if current != owner => Err(SdResult::Conflict),
            _ => {
                self.capture_owner = None;
                Ok(())
            }
        }
    }

    /// Drop every arming held by `owner`; returns `(layer_cleared, capture_cleared)`.
    fn cleanup_owner(&mut self, owner: SdHandle) -> (bool, bool) {
        let layer = self.layer_owner == Some(owner);
        let capture = self.capture_owner == Some(owner);
        if layer {
            self.layer_owner = None;
            self.layer_mask = 0;
        }
        if capture {
            self.capture_owner = None;
        }
        (layer, capture)
    }

    /// Whether `owner` may call the capture control primitives.
    fn controls_capture(&self, owner: SdHandle) -> bool {
        self.capture_owner == Some(owner)
    }
}

/// Process-wide seam arming state.
static SEAMS: Mutex<SeamState> = Mutex::new(SeamState {
    layer_owner: None,
    layer_mask: 0,
    capture_owner: None,
});

/// Process-lifetime owner tables so published pointers stay valid for the process lifetime.
static HOST_TABLES: Mutex<Vec<(SdHandle, Box<SdDiagnosticSeamsV1Raw>)>> = Mutex::new(Vec::new());

// SAFETY: The private C adapter is compiled from this crate (`d3d9_frame.c`); callbacks are
// process-lifetime functions and the readback/release shims run on the reporting render thread.
#[cfg(windows)]
unsafe extern "C" {
    fn simoder_d3d9_rt_dump_init(
        interest: Option<CaptureInterest>,
        accept: Option<CaptureAccept>,
        pixels: Option<CapturePixels>,
        failed: Option<CaptureFailed>,
        bind: Option<CaptureBind>,
        texture: Option<CaptureTexture>,
        set_texture: Option<CaptureSetTexture>,
    );
    fn simoder_d3d9_draw_capture_init(
        frame: Option<DrawFrame>,
        sink: Option<DrawSink>,
        record_size: u32,
        prefix_bytes: u32,
        max_shader_copy_bytes: u32,
    ) -> i32;
    fn simoder_d3d9_capture_disable();
    fn simoder_d3d9_rt_read_surface(device: usize, target: usize, seq: u64);
    fn simoder_d3d9_rt_read_texture(texture: usize, seq: u64);
    fn simoder_d3d9_rt_release(target: usize);
    fn simoder_d3d9_rt_release_texture(texture: usize);
}

/// Current seam status for `host-status`: `(layer scaling armed, disabled mask, capture armed)`.
pub(crate) fn status() -> (bool, u32, bool) {
    let state = SEAMS.lock();
    (
        state.layer_owner.is_some(),
        state.layer_mask,
        state.capture_owner.is_some(),
    )
}

/// Disarm every capture callback and clear the draw-capture layout gate.
fn disable_capture() {
    #[cfg(windows)]
    // SAFETY: Clears process-lifetime callback pointers and the runtime gate; no memory is freed.
    unsafe {
        simoder_d3d9_capture_disable();
    }
}

/// Return the stable address of `owner`'s diagnostic-seam table, creating it on first delivery.
pub(crate) fn table_ptr(owner: SdHandle) -> Option<*const SdDiagnosticSeamsV1Raw> {
    crate::native_host_ext::owner_identity(owner)?;
    let mut tables = HOST_TABLES.lock();
    if let Some((_, table)) = tables.iter().find(|(handle, _)| *handle == owner) {
        return Some(table.as_ref() as *const SdDiagnosticSeamsV1Raw);
    }
    let table = Box::new(SdDiagnosticSeamsV1Raw {
        header: SdHeader {
            size: size_of::<SdDiagnosticSeamsV1Raw>() as u32,
            version: SD_DIAGNOSTIC_SEAMS_V1_VERSION,
        },
        owner,
        set_layer_overrides: Some(host_set_layer_overrides),
        clear_layer_overrides: Some(host_clear_layer_overrides),
        layer_overrides: Some(host_layer_overrides),
        install_render_capture: Some(host_install_render_capture),
        uninstall_render_capture: Some(host_uninstall_render_capture),
        render_capture: capture_control_ptr(),
    });
    let pointer = table.as_ref() as *const SdDiagnosticSeamsV1Raw;
    tables.push((owner, table));
    Some(pointer)
}

/// Clear every seam armed by `owner` (called from `deactivate_native_owner`).
pub(crate) fn cleanup_owner(owner: SdHandle) {
    let (layer_cleared, capture_cleared) = SEAMS.lock().cleanup_owner(owner);
    if layer_cleared {
        let _ = layer_probe::clear_disabled_mask();
    }
    if capture_cleared {
        disable_capture();
    }
}

/// Metadata-only host table used by the control callbacks.
fn capture_control_ptr() -> *const SdRenderCaptureControlV1Raw {
    static CONTROL: OnceLock<SdRenderCaptureControlV1Raw> = OnceLock::new();
    CONTROL.get_or_init(|| SdRenderCaptureControlV1Raw {
        header: SdHeader {
            size: size_of::<SdRenderCaptureControlV1Raw>() as u32,
            version: SD_DIAGNOSTIC_SEAMS_V1_VERSION,
        },
        read_surface: Some(control_read_surface),
        read_texture: Some(control_read_texture),
        release_surface: Some(control_release_surface),
        release_texture: Some(control_release_texture),
    }) as *const SdRenderCaptureControlV1Raw
}

/// Validated capture sink passed through to the native shims.
#[derive(Clone, Copy)]
struct ValidatedCapture {
    sink: SdRenderCaptureSinkV1Raw,
    draw: Option<(DrawFrame, DrawSink, u32, u32, u32)>,
}

/// Validate one delivered sink table: header, owner, required surface callbacks and optional draw
/// pair. Pure so the ABI checks are unit-testable without touching the native shims.
fn validate_capture_sink(
    sink: &SdRenderCaptureSinkV1Raw,
    owner: SdHandle,
) -> Result<ValidatedCapture, SdResult> {
    // Copy the packed value to an aligned local before accessing pointer fields.
    let sink = *sink;
    if sink.header.size != size_of::<SdRenderCaptureSinkV1Raw>() as u32 {
        return Err(SdResult::Version);
    }
    if sink.header.version != SD_DIAGNOSTIC_SEAMS_V1_VERSION {
        return Err(SdResult::Version);
    }
    if sink.owner != owner {
        return Err(SdResult::Invalid);
    }
    let want_present = sink.want_present;
    let accept_target = sink.accept_target;
    let pixels = sink.pixels;
    let failed = sink.failed;
    let bind = sink.bind;
    let texture = sink.texture;
    let set_texture = sink.set_texture;
    let required = want_present.is_some()
        && accept_target.is_some()
        && pixels.is_some()
        && failed.is_some()
        && bind.is_some()
        && texture.is_some()
        && set_texture.is_some();
    if !required {
        return Err(SdResult::Invalid);
    }
    let draw = match (sink.draw_frame, sink.draw_sink) {
        (None, None) => None,
        (Some(frame), Some(draw_sink)) => Some((
            frame,
            draw_sink,
            sink.draw_record_size,
            sink.draw_prefix_bytes,
            sink.draw_max_shader_copy_bytes,
        )),
        _ => return Err(SdResult::Invalid),
    };
    Ok(ValidatedCapture { sink, draw })
}

/// Install the validated sink in the native capture shims; returns the C layout verdict.
fn install_native_capture(validated: &ValidatedCapture) -> bool {
    #[cfg(windows)]
    {
        let sink = validated.sink;
        // SAFETY: Every callback was checked non-null by `validate_capture_sink`; the pointers are
        // process-lifetime functions in the admitted mod and the host proxy.
        unsafe {
            simoder_d3d9_rt_dump_init(
                sink.want_present,
                sink.accept_target,
                sink.pixels,
                sink.failed,
                sink.bind,
                sink.texture,
                sink.set_texture,
            );
        }
        if let Some((frame, draw_sink, record_size, prefix_bytes, max_shader_copy_bytes)) =
            validated.draw
        {
            // SAFETY: Callbacks are non-null process-lifetime functions; the C shim validates the
            // draw-record layout match and returns 0 on a mismatch.
            let ok = unsafe {
                simoder_d3d9_draw_capture_init(
                    Some(frame),
                    Some(draw_sink),
                    record_size,
                    prefix_bytes,
                    max_shader_copy_bytes,
                )
            };
            if ok == 0 {
                disable_capture();
                return false;
            }
        }
        true
    }
    #[cfg(not(windows))]
    {
        let _ = validated;
        false
    }
}

// SAFETY: Native-module host ABI entry; `owner` is validated as an active owner and the call accepts only a mask value, storing it in the owner-scoped seam state.
unsafe extern "C" fn host_set_layer_overrides(owner: SdHandle, mask: u32) -> u32 {
    if !owner_is_active(owner) {
        return SdResult::Stale as u32;
    }
    let stored = match SEAMS.lock().set_layer(owner, mask) {
        Ok(stored) => stored,
        Err(code) => return code as u32,
    };
    let _ = layer_probe::set_disabled_mask(stored);
    SdResult::Ok as u32
}

// SAFETY: Native-module host ABI entry; `owner` is validated as an active owner and the call takes no pointers.
unsafe extern "C" fn host_clear_layer_overrides(owner: SdHandle) -> u32 {
    if !owner_is_active(owner) {
        return SdResult::Stale as u32;
    }
    match SEAMS.lock().clear_layer(owner) {
        Ok(()) => {
            let _ = layer_probe::clear_disabled_mask();
            SdResult::Ok as u32
        }
        Err(code) => code as u32,
    }
}

// SAFETY: Native-module host ABI entry; `out_mask` is null-checked before the single `u32` write and `owner` is validated.
unsafe extern "C" fn host_layer_overrides(owner: SdHandle, out_mask: *mut u32) -> u32 {
    if out_mask.is_null() {
        return SdResult::Invalid as u32;
    }
    if !owner_is_active(owner) {
        return SdResult::Stale as u32;
    }
    let mask = SEAMS.lock().layer_mask;
    // SAFETY: `out_mask` is a non-null caller-owned `u32` for the duration of this call.
    unsafe { *out_mask = mask };
    SdResult::Ok as u32
}

// SAFETY: Native-module host ABI entry; `sink_ptr` is null-checked and copied as a packed ABI table before validation, and `owner` is validated.
unsafe extern "C" fn host_install_render_capture(
    owner: SdHandle,
    sink_ptr: *const SdRenderCaptureSinkV1Raw,
) -> u32 {
    if sink_ptr.is_null() {
        return SdResult::Invalid as u32;
    }
    if !owner_is_active(owner) {
        return SdResult::Stale as u32;
    }
    // SAFETY: `sink_ptr` is a non-null caller-owned table; reading the packed value copies it.
    let sink = unsafe { std::ptr::read_unaligned(sink_ptr) };
    let validated = match validate_capture_sink(&sink, owner) {
        Ok(validated) => validated,
        Err(code) => return code as u32,
    };
    {
        let mut state = SEAMS.lock();
        if let Err(code) = state.install_capture(owner) {
            return code as u32;
        }
    }
    if !install_native_capture(&validated) {
        let _ = SEAMS.lock().uninstall_capture(owner);
        return SdResult::Invalid as u32;
    }
    SdResult::Ok as u32
}

// SAFETY: Native-module host ABI entry; `owner` is validated as an active owner and the call takes no pointers.
unsafe extern "C" fn host_uninstall_render_capture(owner: SdHandle) -> u32 {
    if !owner_is_active(owner) {
        return SdResult::Stale as u32;
    }
    match SEAMS.lock().uninstall_capture(owner) {
        Ok(()) => {
            disable_capture();
            SdResult::Ok as u32
        }
        Err(code) => code as u32,
    }
}

/// Run `action` only when `owner` controls the installed capture sink.
fn with_capture_owner(owner: SdHandle, action: impl FnOnce()) {
    if SEAMS.lock().controls_capture(owner) {
        action();
    }
}

// SAFETY: Render-capture control callback stored in the v1 table; invoked only after owner gating with the device/surface handles retained by the sink for `seq`.
unsafe extern "C" fn control_read_surface(
    owner: SdHandle,
    device: usize,
    surface: usize,
    seq: u64,
) {
    with_capture_owner(owner, || {
        #[cfg(windows)]
        // SAFETY: Owner-gated readback of a surface the sink retained for `seq`.
        unsafe {
            simoder_d3d9_rt_read_surface(device, surface, seq);
        }
        #[cfg(not(windows))]
        let _ = (device, surface, seq);
    });
}

// SAFETY: Render-capture control callback stored in the v1 table; invoked only after owner gating with the texture handle retained by the sink for `seq`.
unsafe extern "C" fn control_read_texture(owner: SdHandle, texture: usize, seq: u64) {
    with_capture_owner(owner, || {
        #[cfg(windows)]
        // SAFETY: Owner-gated readback of a texture the sink retained for `seq`.
        unsafe {
            simoder_d3d9_rt_read_texture(texture, seq);
        }
        #[cfg(not(windows))]
        let _ = (texture, seq);
    });
}

// SAFETY: Render-capture control callback stored in the v1 table; invoked only after owner gating for a COM surface reference the sink retained.
unsafe extern "C" fn control_release_surface(owner: SdHandle, surface: usize) {
    with_capture_owner(owner, || {
        #[cfg(windows)]
        // SAFETY: Owner-gated release of a COM surface reference the sink retained.
        unsafe {
            simoder_d3d9_rt_release(surface);
        }
        #[cfg(not(windows))]
        let _ = surface;
    });
}

// SAFETY: Render-capture control callback stored in the v1 table; invoked only after owner gating for a COM texture reference the sink retained.
unsafe extern "C" fn control_release_texture(owner: SdHandle, texture: usize) {
    with_capture_owner(owner, || {
        #[cfg(windows)]
        // SAFETY: Owner-gated release of a COM texture reference the sink retained.
        unsafe {
            simoder_d3d9_rt_release_texture(texture);
        }
        #[cfg(not(windows))]
        let _ = texture;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWNER: SdHandle = SdHandle {
        slot: 7,
        generation: 3,
    };
    const OTHER: SdHandle = SdHandle {
        slot: 8,
        generation: 3,
    };

    fn header() -> SdHeader {
        SdHeader {
            size: size_of::<SdRenderCaptureSinkV1Raw>() as u32,
            version: SD_DIAGNOSTIC_SEAMS_V1_VERSION,
        }
    }

    extern "C" fn cb_interest(_device: usize) -> i32 {
        0
    }
    extern "C" fn cb_accept(_rt: usize, _w: u32, _h: u32, _f: u32) -> u64 {
        0
    }
    extern "C" fn cb_pixels(
        _seq: u64,
        _rt: usize,
        _w: u32,
        _h: u32,
        _f: u32,
        _p: i32,
        _b: *const u8,
    ) {
    }
    extern "C" fn cb_failed(_seq: u64, _stage: i32) {}
    extern "C" fn cb_bind(_d: usize, _rt: usize, _i: u32, _w: u32, _h: u32, _f: u32) -> i32 {
        0
    }
    extern "C" fn cb_texture(
        _d: usize,
        _t: usize,
        _w: u32,
        _h: u32,
        _f: u32,
        _u: u32,
        _p: u32,
        _l: u32,
    ) -> i32 {
        0
    }
    extern "C" fn cb_set_texture(
        _d: usize,
        _t: usize,
        _s: u32,
        _w: u32,
        _h: u32,
        _f: u32,
        _u: u32,
        _p: u32,
        _l: u32,
    ) -> u64 {
        0
    }
    extern "C" fn cb_draw_frame(_d: usize) -> i32 {
        0
    }
    extern "C" fn cb_draw_sink(_record: *const u8) -> i32 {
        0
    }

    fn sink(owner: SdHandle) -> SdRenderCaptureSinkV1Raw {
        SdRenderCaptureSinkV1Raw {
            header: header(),
            owner,
            want_present: Some(cb_interest),
            accept_target: Some(cb_accept),
            pixels: Some(cb_pixels),
            failed: Some(cb_failed),
            bind: Some(cb_bind),
            texture: Some(cb_texture),
            set_texture: Some(cb_set_texture),
            draw_frame: None,
            draw_sink: None,
            draw_record_size: 0,
            draw_prefix_bytes: 0,
            draw_max_shader_copy_bytes: 0,
        }
    }

    #[test]
    fn control_table_exposes_every_primitive_and_matches_the_abi_size() {
        // SAFETY: The returned pointer targets a process-lifetime static table; copy the packed
        // value before reading its pointer fields.
        let control = unsafe { *capture_control_ptr() };
        assert_eq!(
            control.header.size as usize,
            size_of::<SdRenderCaptureControlV1Raw>()
        );
        assert_eq!(control.header.version, SD_DIAGNOSTIC_SEAMS_V1_VERSION);
        let read_surface = control.read_surface;
        let read_texture = control.read_texture;
        let release_surface = control.release_surface;
        let release_texture = control.release_texture;
        assert!(read_surface.is_some());
        assert!(read_texture.is_some());
        assert!(release_surface.is_some());
        assert!(release_texture.is_some());
    }

    #[test]
    fn capture_sink_validation_rejects_bad_headers_owners_and_partial_callbacks() {
        let valid = sink(OWNER);
        let accepted = validate_capture_sink(&valid, OWNER).expect("valid sink");
        assert!(accepted.draw.is_none());

        let mut bad_size = valid;
        bad_size.header.size -= 4;
        assert_eq!(
            validate_capture_sink(&bad_size, OWNER).err(),
            Some(SdResult::Version)
        );

        let mut bad_version = valid;
        bad_version.header.version = 99;
        assert_eq!(
            validate_capture_sink(&bad_version, OWNER).err(),
            Some(SdResult::Version)
        );

        assert_eq!(
            validate_capture_sink(&valid, OTHER).err(),
            Some(SdResult::Invalid)
        );

        let mut missing = valid;
        missing.pixels = None;
        assert_eq!(
            validate_capture_sink(&missing, OWNER).err(),
            Some(SdResult::Invalid)
        );

        let mut partial_draw = valid;
        partial_draw.draw_frame = Some(cb_draw_frame);
        assert_eq!(
            validate_capture_sink(&partial_draw, OWNER).err(),
            Some(SdResult::Invalid)
        );

        let mut full_draw = valid;
        full_draw.draw_frame = Some(cb_draw_frame);
        full_draw.draw_sink = Some(cb_draw_sink);
        full_draw.draw_record_size = 332;
        full_draw.draw_prefix_bytes = 256;
        full_draw.draw_max_shader_copy_bytes = 65536;
        let accepted = validate_capture_sink(&full_draw, OWNER).expect("draw sink");
        assert!(accepted.draw.is_some());
    }

    #[test]
    fn layer_arming_is_owner_scoped_and_conflicts_are_rejected() {
        let mut state = SeamState::default();
        assert_eq!(
            state.set_layer(OWNER, 0xFFFF_FFFF),
            Ok(layer_probe::ALL_LAYER_FAMILIES_MASK)
        );
        assert_eq!(state.layer_mask, layer_probe::ALL_LAYER_FAMILIES_MASK);
        assert_eq!(state.set_layer(OTHER, 1), Err(SdResult::Conflict));
        assert_eq!(state.set_layer(OWNER, 0), Ok(0));
        assert_eq!(state.clear_layer(OTHER), Err(SdResult::Conflict));
        assert_eq!(state.clear_layer(OWNER), Ok(()));
        assert_eq!(state.layer_owner, None);
        assert_eq!(state.clear_layer(OTHER), Ok(()));
    }

    #[test]
    fn capture_arming_is_owner_scoped_and_cleanup_releases_only_own_seams() {
        let mut state = SeamState::default();
        assert_eq!(state.install_capture(OWNER), Ok(()));
        assert!(state.controls_capture(OWNER));
        assert!(!state.controls_capture(OTHER));
        assert_eq!(state.install_capture(OTHER), Err(SdResult::Conflict));
        assert_eq!(state.uninstall_capture(OTHER), Err(SdResult::Conflict));
        // An unrelated owner's cleanup leaves the arming intact.
        assert_eq!(state.cleanup_owner(OTHER), (false, false));
        assert!(state.controls_capture(OWNER));
        assert_eq!(state.cleanup_owner(OWNER), (false, true));
        assert!(!state.controls_capture(OWNER));
        assert_eq!(state.uninstall_capture(OWNER), Ok(()));
    }

    #[test]
    fn cleanup_clears_layer_overrides_only_for_the_owning_owner() {
        let mut state = SeamState::default();
        state.set_layer(OWNER, 0b101).unwrap();
        assert_eq!(state.cleanup_owner(OTHER), (false, false));
        assert_eq!(state.layer_mask, 0b101);
        assert_eq!(state.cleanup_owner(OWNER), (true, false));
        assert_eq!(state.layer_mask, 0);
        assert_eq!(state.layer_owner, None);
    }
}
