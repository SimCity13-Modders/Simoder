#![allow(unsafe_code)]

//! Native Windows D3D9 COM vtable hook installer and lock-free runtime dispatch.
//!
//! This module is the **single owner** of every exchanged `IDirect3D9` / `IDirect3DDevice9` vtable
//! slot in `simoder-d3d9`. Slot installation validates pointer alignment, region protection and
//! system-`d3d9.dll` ownership under [`INSTALL_LOCK`], then publishes the verified original target
//! into [`SLOTS`] (`SlotDispatchTable`) so hot-path forwarding performs a single atomic `Acquire`
//! load with zero locks and zero heap allocations.

use std::ffi::c_void;
use std::mem::{align_of, size_of};
use std::ptr::null;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Once, OnceLock};

use parking_lot::Mutex;
use windows_sys::Win32::Foundation::{GetLastError, SetLastError};
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_IMAGE, MEM_PRIVATE, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE, PAGE_EXECUTE_READ,
    PAGE_EXECUTE_READWRITE, PAGE_EXECUTE_WRITECOPY, PAGE_READONLY, PAGE_READWRITE, PAGE_WRITECOPY,
    VirtualQuery,
};

use super::{D3d9HookSlot, HookSlotMask, SlotDispatchTable};
use crate::renderer_bridge::program::Stage;
use crate::renderer_bridge::swap::RawShaderAlias;

type SlotAccessFn = extern "C" fn(usize, usize, i32) -> usize;
type DeviceEventFn = extern "C" fn(usize);
type ResetAfterFn = extern "C" fn(usize, i32);
/// State-block replay notification (no arguments; observers only re-arm CPU flags).
type VoidEventFn = extern "C" fn();
/// A failed D3D9 COM call: `(device, hresult, stage, width, height, format, pool)`.
type DxFailureFn = extern "C" fn(usize, i32, u32, u32, u32, u32, u32);
type CreateTextureEventFn = extern "C" fn(usize, usize, u32, u32, u32, u32, u32, u32);
type SetRenderTargetEventFn = extern "C" fn(usize, u32, usize);
type ClearEventFn = extern "C" fn(usize, u32, u32);
type SetViewportEventFn = extern "C" fn(usize, u32, u32, u32, u32);
type SetTextureEventFn = extern "C" fn(usize, u32, usize);
type DrawEventFn = extern "C" fn(usize, u32, u32, u32, u32, u32, u32, u32) -> i32;
/// One shader creation decision returned to `d3d9_frame.c`.
///
/// `baseline` is the built-in transformed stream (`None` when unchanged), `override_bytes` is the
/// renderer-bridge replacement (`None` when no pack target matched). C tries `override` first, then
/// `baseline`, then the original game `function`, so a rejected override falls back to the built-in
/// transform instead of silently dropping it. Both pointers stay valid until `Create*Shader`
/// returns (the C proxy holds `simoder_in_proxy_call` across the call).
#[repr(C)]
struct ShaderSelection {
    baseline: *const u32,
    override_bytes: *const u32,
    baseline_len: u32,
    override_len: u32,
    is_shadow: i32,
    reserved: i32,
}

const _: () = assert!(
    size_of::<ShaderSelection>() == size_of::<usize>() * 2 + 16,
    "ShaderSelection layout must match simoder_shader_selection in d3d9_frame.c"
);

type ShaderCreateEventFn = extern "C" fn(usize, *const u32, *mut ShaderSelection) -> i32;
/// A created shader handle: `(device, stage, handle, origin, override_hr, is_shadow)`.
type ShaderCreatedEventFn = extern "C" fn(usize, u32, usize, u32, i32, i32);
type ConstantClampFn = extern "C" fn(usize, u32, u32) -> i32;
type ShadowConstCaptureFn = extern "C" fn(usize, u32, u32, u32, *const f32);
type ShadowOverrideFn = extern "C" fn(usize);

/// Production D3D9 proxy callback table passed once to `src/d3d9_frame.c`.
#[repr(C)]
struct ProxyCallbacks {
    on_device_created: Option<DeviceEventFn>,
    on_reset_before: Option<DeviceEventFn>,
    on_reset_after: Option<ResetAfterFn>,
    on_present_before: Option<DeviceEventFn>,
    on_create_texture: Option<CreateTextureEventFn>,
    on_set_render_target: Option<SetRenderTargetEventFn>,
    on_clear: Option<ClearEventFn>,
    on_set_viewport: Option<SetViewportEventFn>,
    on_set_texture: Option<SetTextureEventFn>,
    on_draw_primitive: Option<DrawEventFn>,
    on_draw_indexed_primitive: Option<DrawEventFn>,
    on_create_vertex_shader: Option<ShaderCreateEventFn>,
    on_create_pixel_shader: Option<ShaderCreateEventFn>,
    on_set_vs_const_f: Option<ConstantClampFn>,
    on_set_ps_const_f: Option<ConstantClampFn>,
    on_shadow_const: Option<ShadowConstCaptureFn>,
    on_shadow_override: Option<ShadowOverrideFn>,
    on_dx_failure: Option<DxFailureFn>,
    on_shader_created: Option<ShaderCreatedEventFn>,
    on_state_block_applied: Option<VoidEventFn>,
}

const _: () = assert!(
    size_of::<ProxyCallbacks>() == super::PROXY_CALLBACK_COUNT * size_of::<usize>(),
    "ProxyCallbacks layout must match simoder_d3d9_proxy_callbacks in d3d9_frame.c"
);

// SAFETY: Compiled from `src/d3d9_frame.c` in this crate using the Windows SDK `d3d9.h` ABI.
unsafe extern "C" {
    fn simoder_d3d9_proxy_init(
        slot: SlotAccessFn,
        enabled_mask: u32,
        callbacks: *const ProxyCallbacks,
        callbacks_size: u32,
    ) -> i32;
    fn simoder_d3d9_capture_factory(factory: *mut c_void);
    fn simoder_d3d9_shadow_capture_set_active(active: i32);
    fn simoder_d3d9_proxy_set_vs_const_f(
        device: usize,
        start_register: u32,
        data: *const f32,
        vector4f_count: u32,
    ) -> i32;
    fn simoder_d3d9_proxy_set_ps_const_f(
        device: usize,
        start_register: u32,
        data: *const f32,
        vector4f_count: u32,
    ) -> i32;
    fn simoder_d3d9_proxy_set_texture(device: usize, sampler: u32, texture: usize) -> i32;
    fn simoder_d3d9_proxy_create_texture(
        device: usize,
        width: u32,
        height: u32,
        levels: u32,
        usage: u32,
        format: u32,
        pool: u32,
        out_texture: *mut usize,
    ) -> i32;
    fn simoder_d3d9_proxy_upload_rgba8(
        device: usize,
        texture: usize,
        width: u32,
        height: u32,
        pixels: *const u8,
    ) -> i32;
    fn simoder_d3d9_proxy_release_texture(texture: usize);
    fn simoder_d3d9_proxy_create_shader(
        device: usize,
        stage: u32,
        bytecode: *const u32,
        byte_len: u32,
        is_shadow: i32,
        out_handle: *mut usize,
    ) -> i32;
    fn simoder_d3d9_proxy_replace_shader_aliases(entries: *const RawShaderAlias, count: u32)
    -> i32;
    fn simoder_d3d9_proxy_release_shader(stage: u32, handle: usize) -> i32;
}

static INITIALIZE: Once = Once::new();
static INSTALL_LOCK: Mutex<()> = Mutex::new(());
static SLOTS: SlotDispatchTable = SlotDispatchTable::new();
static ACTIVE_DEVICE: AtomicUsize = AtomicUsize::new(0);
static OBSERVER: OnceLock<&'static dyn DeviceProxyObserver> = OnceLock::new();

/// Runtime callbacks installed by higher-level subsystems (chunk renderer, shader transformer).
///
/// Stored once behind a lock-free or read-mostly holder so the proxy layer itself stays decoupled
/// from game-specific rendering policy while remaining the sole D3D9 vtable owner.
pub(crate) trait DeviceProxyObserver: Send + Sync {
    /// Called once a new `IDirect3DDevice9` is created and hooked.
    fn on_device_created(&self, _device: usize) {}
    /// Called immediately before `IDirect3DDevice9::Reset` (release `D3DPOOL_DEFAULT` resources).
    fn on_reset_before(&self, _device: usize) {}
    /// Called after `IDirect3DDevice9::Reset` returns `hr`.
    fn on_reset_after(&self, _device: usize, _hr: i32) {}
    /// Called immediately before `IDirect3DDevice9::Present`.
    fn on_present_before(&self, _device: usize) {}
    /// Called after a successful `IDirect3DStateBlock9::Apply` replays recorded device state.
    ///
    /// A state-block replay restores recorded shader constants in the driver without calling the
    /// `Set*ShaderConstantF` slots, so observers that own reserved constant banks must re-arm their
    /// upload before the next draw. The callback runs on the D3D9
    /// render thread and must not call COM methods.
    fn on_state_block_applied(&self) {}
    /// Called after a failed D3D9 COM call (`hresult < 0`) with the call stage and bounded resource
    /// arguments (`width`/`height`/`format` for create stages, `pool`; `0` where not applicable).
    ///
    /// Observation only: the proxy has already forwarded the original return value, the observer
    /// must not call COM methods or allocate, and only failure HRESULTs are reported.
    #[allow(clippy::too_many_arguments)]
    fn on_dx_failure(
        &self,
        _device: usize,
        _hresult: i32,
        _stage: u32,
        _width: u32,
        _height: u32,
        _format: u32,
        _pool: u32,
    ) {
    }
    /// Called after a successful `IDirect3DDevice9::CreateTexture`.
    #[allow(clippy::too_many_arguments)]
    fn on_create_texture(
        &self,
        _device: usize,
        _texture: usize,
        _width: u32,
        _height: u32,
        _levels: u32,
        _usage: u32,
        _format: u32,
        _pool: u32,
    ) {
    }
    /// Called after a successful `IDirect3DDevice9::SetRenderTarget`.
    fn on_set_render_target(&self, _device: usize, _index: u32, _target: usize) {}
    /// Called before/after `IDirect3DDevice9::Clear`.
    fn on_clear(&self, _device: usize, _count: u32, _flags: u32) {}
    /// Called after `IDirect3DDevice9::SetViewport`.
    fn on_set_viewport(&self, _device: usize, _x: u32, _y: u32, _width: u32, _height: u32) {}
    /// Called after `IDirect3DDevice9::SetTexture`.
    fn on_set_texture(&self, _device: usize, _sampler: u32, _texture: usize) {}
    /// Optionally transform `vs_3_0` bytecode before `CreateVertexShader`.
    fn transform_vertex_shader(&self, _device: usize, _bytecode: &[u32]) -> Option<Vec<u32>> {
        None
    }
    /// Optionally transform `ps_3_0` bytecode before `CreatePixelShader`.
    fn transform_pixel_shader(&self, _device: usize, _bytecode: &[u32]) -> Option<Vec<u32>> {
        None
    }
    /// Clamp `SetVertexShaderConstantF` count to protect reserved VS registers; negative skips.
    fn clamp_vs_constants(&self, _device: usize, _start_reg: u32, count: u32) -> i32 {
        count as i32
    }
    /// Clamp `SetPixelShaderConstantF` count to protect reserved PS registers; negative skips.
    fn clamp_ps_constants(&self, _device: usize, _start_reg: u32, count: u32) -> i32 {
        count as i32
    }
    /// Observe/redirect `DrawPrimitive`; return non-zero if observer handled the draw.
    fn on_draw_primitive(
        &self,
        _device: usize,
        _prim_type: u32,
        _start_vertex: u32,
        _prim_count: u32,
    ) -> bool {
        false
    }
    /// Observe/redirect `DrawIndexedPrimitive`; return non-zero if observer handled the draw.
    #[allow(clippy::too_many_arguments)]
    fn on_draw_indexed_primitive(
        &self,
        _device: usize,
        _prim_type: u32,
        _base_vertex: i32,
        _min_vertex: u32,
        _num_vertices: u32,
        _start_index: u32,
        _prim_count: u32,
    ) -> bool {
        false
    }
}

// Scratch storage keeping baseline and override bytecodes alive for the duration of a single
// `CreateVertexShader` / `CreatePixelShader` call on the render thread. The C proxy keeps
// `simoder_in_proxy_call` set across every original Create*Shader attempt (including the final
// function fallback), and nested re-entrant creates are forwarded without notifying Rust, so no
// nested create can overwrite these buffers or consume the program identity below.
thread_local! {
    static SHADER_BASELINE: std::cell::RefCell<Vec<u32>> = const { std::cell::RefCell::new(Vec::new()) };
    static SHADER_OVERRIDE: std::cell::RefCell<Vec<u32>> = const { std::cell::RefCell::new(Vec::new()) };
    /// Program identity of the most recent creation decision on this thread, consumed by
    /// `cb_shader_created` to bind the created COM handle to its catalogue entry. Single-slot is
    /// safe because the C top-level proxy guards the whole create and nested creates never notify.
    static LAST_SHADER_PROGRAM: std::cell::RefCell<Option<crate::renderer_bridge::runtime::ProgramRef>> =
        const { std::cell::RefCell::new(None) };
}

/// Register the process-wide production renderer observer once (lock-free on every hot path).
pub(crate) fn set_observer(observer: &'static dyn DeviceProxyObserver) {
    let _ = OBSERVER.set(observer);
}

/// Return the live `IDirect3DDevice9*` captured by `CreateDevice`, or `0` before creation.
#[cfg_attr(not(target_arch = "x86"), allow(dead_code))]
pub(crate) fn active_device() -> usize {
    ACTIVE_DEVICE.load(Ordering::Acquire)
}

/// Attach the production D3D9 proxy (plus the automation frame-capture callbacks) to a live
/// `IDirect3D9` factory returned by the genuine system `d3d9.dll`.
///
/// # Safety
///
/// `factory` must be a live `IDirect3D9*` returned by the genuine system `Direct3DCreate9`.
// SAFETY: Caller passes a live `IDirect3D9*` returned by the genuine `Direct3DCreate9`/`Direct3DCreate9Ex`; the proxy attaches hooks to its vtable without taking ownership of the COM reference.
pub(crate) unsafe fn attach_factory(factory: usize) {
    if factory == 0 {
        return;
    }
    if !crate::win32_loader::pin_proxy_code(attach_factory as *const ()) {
        return;
    }
    INITIALIZE.call_once(|| {
        crate::renderer_bridge::runtime::ensure_initialized();
        crate::chunk_renderer::runtime::ensure_observer_registered();
        crate::win32_frame_capture::init_callbacks();

        let callbacks = ProxyCallbacks {
            on_device_created: Some(cb_device_created),
            on_reset_before: Some(cb_reset_before),
            on_reset_after: Some(cb_reset_after),
            on_present_before: Some(cb_present_before),
            on_create_texture: Some(cb_create_texture),
            on_set_render_target: Some(cb_set_render_target),
            on_clear: Some(cb_clear),
            on_set_viewport: Some(cb_set_viewport),
            on_set_texture: Some(cb_set_texture),
            on_draw_primitive: Some(cb_draw_primitive),
            on_draw_indexed_primitive: Some(cb_draw_indexed_primitive),
            on_create_vertex_shader: Some(cb_create_vertex_shader),
            on_create_pixel_shader: Some(cb_create_pixel_shader),
            on_set_vs_const_f: Some(cb_set_vs_const_f),
            on_set_ps_const_f: Some(cb_set_ps_const_f),
            on_shadow_const: Some(cb_shadow_const),
            on_shadow_override: Some(cb_shadow_override),
            on_dx_failure: Some(cb_dx_failure),
            on_shader_created: Some(cb_shader_created),
            on_state_block_applied: Some(cb_state_block_applied),
        };
        let mask = HookSlotMask::PRODUCTION_CHUNK_RENDERER.bits();
        // SAFETY: `access_slot` and every callback are process-lifetime functions in this pinned DLL.
        unsafe {
            let _ = simoder_d3d9_proxy_init(
                access_slot,
                mask,
                &callbacks,
                size_of::<ProxyCallbacks>() as u32,
            );
        }
    });
    // SAFETY: Caller holds a live `IDirect3D9*` reference for the duration of this call.
    unsafe { simoder_d3d9_capture_factory(factory as *mut c_void) };
}

/// Arm or disarm the C-side shadow constant-bank capture gate.
///
/// A custom city scope arms it (`d3d9_frame.c` then copies matched shadow banks to Rust); the
/// vanilla/menu/region-view path leaves it disarmed so the hot `Set*ShaderConstantF` path performs
/// one extra integer check and zero copies or allocations.
pub(crate) fn set_shadow_capture_active(active: bool) {
    // SAFETY: `simoder_d3d9_shadow_capture_set_active` only stores a process-lifetime `int32_t`
    // flag in `d3d9_frame.c`; it touches no COM object and is safe to call before `proxy_init`.
    unsafe { simoder_d3d9_shadow_capture_set_active(i32::from(active)) };
}

/// Upload vertex-shader float4 constants through the saved original COM slot, returning the
/// original call's `HRESULT` (`D3DERR_INVALIDCALL` for a malformed internal request).
///
/// The HRESULT-returning twin of [`upload_vs_constants`] lets the spare-uniform uploader report a
/// failed D3D call as `region-load stage=dx … stage=upload`.
pub(crate) fn upload_vs_constants_hr(device: usize, start_register: u32, data: &[f32]) -> i32 {
    if device == 0 || data.is_empty() || !data.len().is_multiple_of(4) {
        return 0x8876_086C_u32 as i32;
    }
    let count = (data.len() / 4) as u32;
    // SAFETY: `device` is the active `IDirect3DDevice9*` and `data` has `4 * count` floats.
    unsafe { simoder_d3d9_proxy_set_vs_const_f(device, start_register, data.as_ptr(), count) }
}

/// Upload `vector4f_count` vertex-shader float4 constants through the saved original COM slot.
pub(crate) fn upload_vs_constants(device: usize, start_register: u32, data: &[f32]) -> bool {
    upload_vs_constants_hr(device, start_register, data) >= 0
}

/// Upload `vector4f_count` pixel-shader float4 constants through the saved original COM slot.
pub(crate) fn upload_ps_constants(device: usize, start_register: u32, data: &[f32]) -> bool {
    if device == 0 || data.is_empty() || !data.len().is_multiple_of(4) {
        return false;
    }
    let count = (data.len() / 4) as u32;
    // SAFETY: `device` is the active `IDirect3DDevice9*` and `data` has `4 * count` floats.
    unsafe { simoder_d3d9_proxy_set_ps_const_f(device, start_register, data.as_ptr(), count) >= 0 }
}

/// Bind a D3D9 texture to `sampler` directly through the saved original `SetTexture` slot.
pub(crate) fn bind_sampler_texture(device: usize, sampler: u32, texture: usize) -> bool {
    if device == 0 || sampler >= 16 {
        return false;
    }
    // SAFETY: `device` is the live `IDirect3DDevice9*`; `texture` is a valid `IDirect3DBaseTexture9*` or null.
    unsafe { simoder_d3d9_proxy_set_texture(device, sampler, texture) >= 0 }
}

/// Create a 2D D3D9 texture directly through the saved original `CreateTexture` slot.
#[allow(clippy::too_many_arguments)]
pub(crate) fn create_texture_2d(
    device: usize,
    width: u32,
    height: u32,
    levels: u32,
    usage: u32,
    format: u32,
    pool: u32,
) -> Option<usize> {
    if device == 0 || width == 0 || height == 0 {
        return None;
    }
    let mut texture = 0usize;
    // SAFETY: `device` is live; `texture` receives an owned COM `IDirect3DTexture9*`.
    let hr = unsafe {
        simoder_d3d9_proxy_create_texture(
            device,
            width,
            height,
            levels,
            usage,
            format,
            pool,
            &mut texture,
        )
    };
    (hr >= 0 && texture != 0).then_some(texture)
}

/// Upload tightly packed `width × height × 4` RGBA8/BGRA8 bytes into level 0 of a D3D9 texture.
pub(crate) fn upload_rgba8_texture(
    device: usize,
    texture: usize,
    width: u32,
    height: u32,
    pixels: &[u8],
) -> bool {
    let expected = (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(4);
    if device == 0 || texture == 0 || width == 0 || height == 0 || pixels.len() < expected {
        return false;
    }
    // SAFETY: `pixels` holds at least `width * height * 4` readable bytes.
    unsafe { simoder_d3d9_proxy_upload_rgba8(device, texture, width, height, pixels.as_ptr()) >= 0 }
}

/// Release a Simoder-owned `IDirect3DTexture9*` safely.
pub(crate) fn release_texture(texture: usize) {
    if texture != 0 {
        // SAFETY: Caller owns the COM reference returned by [`create_texture_2d`].
        unsafe { simoder_d3d9_proxy_release_texture(texture) };
    }
}

/// Create a bridge-owned shader handle through the saved original `Create*Shader` slot (Phase C).
/// Used only by the render-thread swap; returns the created handle or a concrete error.
pub(crate) fn bridge_create_shader(
    device: usize,
    stage: Stage,
    bytes: &[u8],
    is_shadow: bool,
) -> Result<usize, String> {
    if device == 0 {
        return Err("no active device".into());
    }
    let Some(dwords) = crate::shader_bytecode::bytes_to_dwords(bytes) else {
        return Err("program bytecode is not DWORD-aligned".into());
    };
    let mut handle = 0usize;
    // SAFETY: `device` is the live device; `dwords` is a live aligned DWORD buffer for the call;
    // `handle` is a writable out slot. The C helper calls the saved original and records shadow.
    let hr = unsafe {
        simoder_d3d9_proxy_create_shader(
            device,
            stage.c_code(),
            dwords.as_ptr(),
            bytes.len() as u32,
            i32::from(is_shadow),
            &mut handle,
        )
    };
    if hr >= 0 && handle != 0 {
        Ok(handle)
    } else {
        Err(format!(
            "Create*Shader failed hr=0x{:08X} handle=0x{handle:X}",
            hr as u32
        ))
    }
}

/// Atomically replace the live alias table through the C helper; `false` means the table was not
/// changed (validation/capacity failure).
pub(crate) fn bridge_replace_shader_aliases(aliases: &[RawShaderAlias]) -> bool {
    let entries = if aliases.is_empty() {
        null()
    } else {
        aliases.as_ptr()
    };
    // SAFETY: `entries` points to `aliases.len()` initialized `simoder_shader_alias` records with
    // the same `#[repr(C)]` layout; the C helper copies/validates before mutating its table.
    unsafe { simoder_d3d9_proxy_replace_shader_aliases(entries, aliases.len() as u32) == 1 }
}

/// Release one bridge-owned shader handle and drop its shadow/alias entries (Phase C).
pub(crate) fn bridge_release_shader(stage: Stage, handle: usize) -> bool {
    if handle == 0 {
        return false;
    }
    // SAFETY: `handle` is a live COM shader created by the bridge helper and released exactly once
    // by the ledger/rollback path.
    unsafe { simoder_d3d9_proxy_release_shader(stage.c_code(), handle) == 1 }
}

/// Hot-path lock-free slot lookup (`slot == 0`) or validated one-time COM vtable exchange.
extern "C" fn access_slot(slot_addr: usize, replacement: usize, kind: i32) -> usize {
    let Some(hook_slot) = D3d9HookSlot::from_repr(kind) else {
        return 0;
    };
    if slot_addr == 0 {
        SLOTS.record_call(hook_slot);
        return SLOTS.original(hook_slot);
    }
    // SAFETY: Preserve the calling thread's Win32 last-error value across VirtualQuery/VirtualProtect.
    let last_error = unsafe { GetLastError() };
    let original = install_slot(slot_addr, replacement, hook_slot);
    // SAFETY: Restore the calling thread's original last-error value.
    unsafe { SetLastError(last_error) };
    original
}

fn install_slot(slot_addr: usize, replacement: usize, hook_slot: D3d9HookSlot) -> usize {
    let _guard = INSTALL_LOCK.lock();
    let existing = SLOTS.original(hook_slot);
    if replacement == 0 || !slot_addr.is_multiple_of(align_of::<AtomicUsize>()) {
        return 0;
    }
    let Some(table_region) = query_region(slot_addr) else {
        return 0;
    };
    let in_supported_storage = in_system_d3d9(&table_region)
        || (hook_slot.is_device_slot()
            && table_region.Type == MEM_PRIVATE
            && table_region.Protect == PAGE_READWRITE);
    let offset = slot_addr - table_region.BaseAddress as usize;
    if !in_supported_storage
        || !matches!(
            table_region.Protect,
            PAGE_READONLY
                | PAGE_READWRITE
                | PAGE_WRITECOPY
                | PAGE_EXECUTE_READ
                | PAGE_EXECUTE_READWRITE
                | PAGE_EXECUTE_WRITECOPY
        )
        || offset.saturating_add(size_of::<usize>()) > table_region.RegionSize
    {
        return 0;
    }
    // SAFETY: `slot_addr` is aligned, committed, and belongs to a live COM interface vtable.
    let original =
        unsafe { AtomicUsize::from_ptr(slot_addr as *mut usize).load(Ordering::Acquire) };
    if original == replacement {
        return existing;
    }
    if (existing != 0 && existing != original)
        || !query_region(original).is_some_and(|region| {
            in_system_d3d9(&region)
                && matches!(
                    region.Protect,
                    PAGE_EXECUTE
                        | PAGE_EXECUTE_READ
                        | PAGE_EXECUTE_READWRITE
                        | PAGE_EXECUTE_WRITECOPY
                )
        })
    {
        return 0;
    }
    // Publish the verified original BEFORE exchanging the COM vtable pointer so no concurrent
    // thread entering the hook immediately after CAS can ever observe `0` (`AUD-D3D9-M1`).
    if existing == 0 {
        SLOTS.publish_original(hook_slot, original);
    }
    // SAFETY: `slot_addr` is live and aligned; this DLL is pinned for process lifetime.
    let exchange = unsafe {
        crate::win32_pointer_slot::compare_exchange_pointer_slot(slot_addr, original, replacement)
    };
    if let Ok(exchange) = exchange
        && exchange.previous == original
    {
        if !exchange.protection_restored {
            crate::win32_loader::emit_log(
                simoder_core::LogLevel::Warning,
                simoder_core::LogSourceType::Loader,
                "simoder.d3d9-proxy",
                &format!(
                    "Could not restore D3D9 vtable page protection after installing {}",
                    hook_slot.name()
                ),
            );
        }
        return original;
    }
    if existing == 0 {
        SLOTS.publish_original(hook_slot, 0);
    }
    0
}

fn query_region(address: usize) -> Option<MEMORY_BASIC_INFORMATION> {
    if address == 0 {
        return None;
    }
    let mut region = MEMORY_BASIC_INFORMATION::default();
    // SAFETY: `VirtualQuery` writes into `region` without dereferencing `address`.
    let size = unsafe {
        VirtualQuery(
            address as *const c_void,
            &mut region,
            size_of::<MEMORY_BASIC_INFORMATION>(),
        )
    };
    (size == size_of::<MEMORY_BASIC_INFORMATION>() && region.State == MEM_COMMIT).then_some(region)
}

fn in_system_d3d9(region: &MEMORY_BASIC_INFORMATION) -> bool {
    let sys = crate::win32_loader::system_d3d9_module();
    sys != 0 && region.Type == MEM_IMAGE && region.AllocationBase as usize == sys
}

/// Compute the dword length of a D3D9 **SM 3.0** shader bytecode stream (`vs_3_0` / `ps_3_0`)
/// safely by scanning tokens until the `0x0000_FFFF` END token (capped at 16 384 dwords = 64 KiB).
///
/// Strictly gates on `0xFFFE_0300` (`vs_3_0`) and `0xFFFF_0300` (`ps_3_0`) because SM 1.x shaders
/// do not encode operand word counts in instruction token bits `24..=27` (`AUD-D3D9-M2`).
///
/// # Safety
///
/// `ptr` must point to a valid D3D9 shader token stream terminated by `0x0000_FFFF`.
// SAFETY: `ptr` points to a valid D3D9 shader token stream terminated by `0x0000_FFFF`, and reads are bounded to `MAX_SHADER_DWORDS`.
unsafe fn measure_shader_dwords(ptr: *const u32) -> Option<usize> {
    const MAX_SHADER_DWORDS: usize = 16_384;
    const VS_3_0: u32 = 0xFFFE_0300;
    const PS_3_0: u32 = 0xFFFF_0300;
    if ptr.is_null() || !(ptr as usize).is_multiple_of(align_of::<u32>()) {
        return None;
    }
    // SAFETY: Version token is the first dword of every valid D3D9 bytecode stream.
    let version = unsafe { ptr.read() };
    if version != VS_3_0 && version != PS_3_0 {
        return None;
    }
    let mut idx = 1usize;
    while idx < MAX_SHADER_DWORDS {
        // SAFETY: Advancing through a valid SM 3.0 token stream until `END` (`0x0000_FFFF`).
        let token = unsafe { ptr.add(idx).read() };
        idx += 1;
        let opcode = token & 0xFFFF;
        if opcode == 0xFFFF {
            return Some(idx);
        }
        if opcode == 0xFFFE {
            let comment_dwords = ((token >> 16) & 0x7FFF) as usize;
            idx = idx.checked_add(comment_dwords)?;
            if idx > MAX_SHADER_DWORDS {
                return None;
            }
            continue;
        }
        let param_dwords = ((token >> 24) & 0x0F) as usize;
        idx = idx.checked_add(param_dwords)?;
        if idx > MAX_SHADER_DWORDS {
            return None;
        }
    }
    None
}

#[inline]
fn with_observer<R>(default: R, f: impl FnOnce(&'static dyn DeviceProxyObserver) -> R) -> R {
    match OBSERVER.get() {
        Some(&obs) => f(obs),
        None => default,
    }
}

extern "C" fn cb_device_created(device: usize) {
    // The engine's render-target-manager loop creates the shared control-map RT family as soon
    // as the device exists. Hold the device's return to the game until the declaration pre-scan
    // published the declared control-map side (bounded; fails closed to the current side).
    crate::region_engine::await_control_map_rt_side_before_device();
    ACTIVE_DEVICE.store(device, Ordering::Release);
    crate::win32_loader::emit_log(
        simoder_core::LogLevel::Info,
        simoder_core::LogSourceType::Loader,
        "simoder.d3d9-proxy",
        &format!(
            "Attached production D3D9 proxy to device=0x{device:08X} ({})",
            SLOTS.summary_line()
        ),
    );
    with_observer((), |obs| obs.on_device_created(device));
    crate::renderer_bridge::runtime::on_device_created(device);
}

extern "C" fn cb_reset_before(device: usize) {
    with_observer((), |obs| obs.on_reset_before(device));
    crate::renderer_bridge::runtime::on_reset_before(device);
}

extern "C" fn cb_reset_after(device: usize, hr: i32) {
    if hr >= 0 {
        ACTIVE_DEVICE.store(device, Ordering::Release);
    }
    with_observer((), |obs| obs.on_reset_after(device, hr));
}

extern "C" fn cb_present_before(device: usize) {
    with_observer((), |obs| obs.on_present_before(device));
    crate::renderer_bridge::runtime::on_present_before(device);
    crate::region_engine::height_probe::on_present_before();
}

extern "C" fn cb_state_block_applied() {
    with_observer((), |obs| obs.on_state_block_applied());
}

extern "C" fn cb_dx_failure(
    device: usize,
    hresult: i32,
    stage: u32,
    width: u32,
    height: u32,
    format: u32,
    pool: u32,
) {
    with_observer((), |obs| {
        obs.on_dx_failure(device, hresult, stage, width, height, format, pool);
    });
}

extern "C" fn cb_create_texture(
    device: usize,
    texture: usize,
    width: u32,
    height: u32,
    levels: u32,
    usage: u32,
    format: u32,
    pool: u32,
) {
    with_observer((), |obs| {
        obs.on_create_texture(device, texture, width, height, levels, usage, format, pool);
    });
}

extern "C" fn cb_set_render_target(device: usize, index: u32, target: usize) {
    with_observer((), |obs| obs.on_set_render_target(device, index, target));
}

extern "C" fn cb_clear(device: usize, count: u32, flags: u32) {
    with_observer((), |obs| obs.on_clear(device, count, flags));
}

extern "C" fn cb_set_viewport(device: usize, x: u32, y: u32, width: u32, height: u32) {
    with_observer((), |obs| obs.on_set_viewport(device, x, y, width, height));
}

extern "C" fn cb_set_texture(device: usize, sampler: u32, texture: usize) {
    with_observer((), |obs| obs.on_set_texture(device, sampler, texture));
}

extern "C" fn cb_draw_primitive(
    device: usize,
    prim_type: u32,
    start_vertex: u32,
    prim_count: u32,
    _a: u32,
    _b: u32,
    _c: u32,
    _d: u32,
) -> i32 {
    i32::from(with_observer(false, |obs| {
        obs.on_draw_primitive(device, prim_type, start_vertex, prim_count)
    }))
}

extern "C" fn cb_draw_indexed_primitive(
    device: usize,
    prim_type: u32,
    base_vertex: u32,
    min_vertex: u32,
    num_vertices: u32,
    start_index: u32,
    prim_count: u32,
    _unused: u32,
) -> i32 {
    i32::from(with_observer(false, |obs| {
        obs.on_draw_indexed_primitive(
            device,
            prim_type,
            base_vertex as i32,
            min_vertex,
            num_vertices,
            start_index,
            prim_count,
        )
    }))
}

extern "C" fn cb_create_vertex_shader(
    device: usize,
    bytecode_ptr: *const u32,
    out: *mut ShaderSelection,
) -> i32 {
    LAST_SHADER_PROGRAM.with(|cell| *cell.borrow_mut() = None);
    if out.is_null() {
        return 0;
    }
    // SAFETY: the C proxy passes a writable selection slot for this callback.
    unsafe {
        out.write(ShaderSelection {
            baseline: null(),
            override_bytes: null(),
            baseline_len: 0,
            override_len: 0,
            is_shadow: 0,
            reserved: 0,
        });
    }
    // SAFETY: `bytecode_ptr` is the live D3D9 `CreateVertexShader` token stream.
    let Some(dwords) = (unsafe { measure_shader_dwords(bytecode_ptr) }) else {
        return 0;
    };
    // SAFETY: `measure_shader_dwords` bounded the valid slice length up to `END`.
    let slice = unsafe { std::slice::from_raw_parts(bytecode_ptr, dwords) };
    let is_shadow = crate::region_engine::shadow_capture::is_shadow_frustum_vs(slice);
    // SAFETY: `out` is non-null and writable for this callback's duration.
    unsafe { (*out).is_shadow = i32::from(is_shadow) };
    if is_shadow {
        crate::region_engine::shadow_capture::note_shadow_vs_match();
    }
    let transformed = with_observer(None, |obs| obs.transform_vertex_shader(device, slice));
    let baseline_slice = transformed.as_deref().unwrap_or(slice);
    let baseline_changed = transformed
        .as_deref()
        .is_some_and(|baseline| baseline != slice);
    let outcome = crate::renderer_bridge::runtime::select_override(
        Stage::Vs,
        slice,
        baseline_slice,
        is_shadow,
    );
    let has_override = outcome.override_dwords.is_some();
    LAST_SHADER_PROGRAM.with(|cell| *cell.borrow_mut() = outcome.program);
    if baseline_changed {
        SHADER_BASELINE.with(|cell| {
            let mut buf = cell.borrow_mut();
            *buf = baseline_slice.to_vec();
            // SAFETY: `buf` remains unmodified until the C proxy's original CreateVertexShader
            // returns on this thread (`simoder_in_proxy_call` blocks nested creates).
            unsafe {
                (*out).baseline = buf.as_ptr();
                (*out).baseline_len = buf.len() as u32;
            }
        });
    }
    if let Some(override_dwords) = outcome.override_dwords {
        SHADER_OVERRIDE.with(|cell| {
            let mut buf = cell.borrow_mut();
            *buf = override_dwords;
            // SAFETY: `buf` remains unmodified until the C proxy's original CreateVertexShader
            // returns on this thread (`simoder_in_proxy_call` blocks nested creates).
            unsafe {
                (*out).override_bytes = buf.as_ptr();
                (*out).override_len = buf.len() as u32;
            }
        });
    }
    i32::from(baseline_changed || has_override)
}

extern "C" fn cb_create_pixel_shader(
    device: usize,
    bytecode_ptr: *const u32,
    out: *mut ShaderSelection,
) -> i32 {
    LAST_SHADER_PROGRAM.with(|cell| *cell.borrow_mut() = None);
    if out.is_null() {
        return 0;
    }
    // SAFETY: the C proxy passes a writable selection slot for this callback.
    unsafe {
        out.write(ShaderSelection {
            baseline: null(),
            override_bytes: null(),
            baseline_len: 0,
            override_len: 0,
            is_shadow: 0,
            reserved: 0,
        });
    }
    // SAFETY: `bytecode_ptr` is the live D3D9 `CreatePixelShader` token stream.
    let Some(dwords) = (unsafe { measure_shader_dwords(bytecode_ptr) }) else {
        return 0;
    };
    // SAFETY: `measure_shader_dwords` bounded the valid slice length up to `END`.
    let slice = unsafe { std::slice::from_raw_parts(bytecode_ptr, dwords) };
    let transformed = with_observer(None, |obs| obs.transform_pixel_shader(device, slice));
    let baseline_slice = transformed.as_deref().unwrap_or(slice);
    let baseline_changed = transformed
        .as_deref()
        .is_some_and(|baseline| baseline != slice);
    let outcome =
        crate::renderer_bridge::runtime::select_override(Stage::Ps, slice, baseline_slice, false);
    let has_override = outcome.override_dwords.is_some();
    LAST_SHADER_PROGRAM.with(|cell| *cell.borrow_mut() = outcome.program);
    if baseline_changed {
        SHADER_BASELINE.with(|cell| {
            let mut buf = cell.borrow_mut();
            *buf = baseline_slice.to_vec();
            // SAFETY: `buf` remains unmodified until the C proxy's original CreatePixelShader
            // returns on this thread (`simoder_in_proxy_call` blocks nested creates).
            unsafe {
                (*out).baseline = buf.as_ptr();
                (*out).baseline_len = buf.len() as u32;
            }
        });
    }
    if let Some(override_dwords) = outcome.override_dwords {
        SHADER_OVERRIDE.with(|cell| {
            let mut buf = cell.borrow_mut();
            *buf = override_dwords;
            // SAFETY: `buf` remains unmodified until the C proxy's original CreatePixelShader
            // returns on this thread (`simoder_in_proxy_call` blocks nested creates).
            unsafe {
                (*out).override_bytes = buf.as_ptr();
                (*out).override_len = buf.len() as u32;
            }
        });
    }
    i32::from(baseline_changed || has_override)
}

extern "C" fn cb_shader_created(
    _device: usize,
    stage: u32,
    handle: usize,
    origin: u32,
    override_hr: i32,
    is_shadow: i32,
) {
    // Only the C top-level create calls this (nested creates are forwarded without notification);
    // the matching creation decision is still in LAST_SHADER_PROGRAM on this thread.
    let program = LAST_SHADER_PROGRAM.with(|cell| cell.borrow_mut().take());
    if let Some(program) = program {
        crate::renderer_bridge::runtime::on_shader_created(
            handle,
            stage,
            origin,
            override_hr,
            is_shadow != 0,
            Some(program),
        );
    }
}

extern "C" fn cb_set_vs_const_f(device: usize, start_reg: u32, count: u32) -> i32 {
    with_observer(count as i32, |obs| {
        obs.clamp_vs_constants(device, start_reg, count)
    })
}

extern "C" fn cb_set_ps_const_f(device: usize, start_reg: u32, count: u32) -> i32 {
    with_observer(count as i32, |obs| {
        obs.clamp_ps_constants(device, start_reg, count)
    })
}

extern "C" fn cb_shadow_const(
    _device: usize,
    kind: u32,
    start_reg: u32,
    count: u32,
    data: *const f32,
) {
    let float_count = usize::try_from(count)
        .unwrap_or(0)
        .saturating_mul(4)
        .min(16);
    let values: &[f32] = if data.is_null() || float_count == 0 {
        &[]
    } else {
        // SAFETY: `d3d9_frame.c` copied exactly `count * 4` floats (bounded to 16) into a stack
        // buffer that is valid only for the duration of this callback; this reads it synchronously
        // and never retains the pointer.
        unsafe { std::slice::from_raw_parts(data, float_count) }
    };
    crate::region_engine::shadow_capture::record(kind, start_reg, count, values);
}

extern "C" fn cb_shadow_override(_device: usize) {
    crate::region_engine::shadow_capture::record_override();
}
