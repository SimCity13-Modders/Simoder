#![deny(unsafe_code)]

//! Production D3D9 COM device-hook registry and lock-free slot model.
//!
//! One owner manages every exchanged `IDirect3D9` / `IDirect3DDevice9` vtable slot across the
//! whole `simoder-d3d9` crate:
//!
//! - production chunk-based rendering (shader creation transforms, constant-bank protection and
//!   upload, render-target/draw producer pass redirection, `Reset`/`Present` lifecycle),
//! - frame presentation capture for the automation host surface, and
//! - the generic runtime-armed capture seam (`diagnostic_seams`) that forwards D3D9 events to an
//!   admitted diagnostic mod's sink without any host-side dump policy.
//!
//! Every slot is modeled by [`D3d9HookSlot`], validated before installation (aligned, mapped,
//! pointing into the genuine system `d3d9.dll` image), and published into a lock-free table so
//! hot-path forwarding never locks a mutex or allocates heap memory.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use strum::{EnumString, FromRepr, IntoStaticStr, VariantArray};

#[cfg(all(windows, not(test)))]
pub(crate) mod native;

/// Every COM vtable method slot managed by the production D3D9 device proxy.
///
/// The discriminant matches the `SLOT_*` enum in `src/d3d9_frame.c`; [`D3D9_HOOK_SLOT_COUNT`]
/// pins the table length at compile time.
#[repr(i32)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, EnumString, FromRepr, IntoStaticStr, VariantArray,
)]
pub enum D3d9HookSlot {
    /// `IDirect3D9::CreateDevice` (factory vtable slot 16).
    CreateDevice = 0,
    /// `IDirect3DDevice9::Present` (device vtable slot 17).
    Present = 1,
    /// `IDirect3DDevice9::SetRenderTarget` (device vtable slot 37).
    SetRenderTarget = 2,
    /// `IDirect3DDevice9::CreateTexture` (device vtable slot 23).
    CreateTexture = 3,
    /// `IDirect3DDevice9::SetTexture` (device vtable slot 65).
    SetTexture = 4,
    /// `IDirect3DDevice9::DrawPrimitive` (device vtable slot 81).
    DrawPrimitive = 5,
    /// `IDirect3DDevice9::DrawIndexedPrimitive` (device vtable slot 82).
    DrawIndexedPrimitive = 6,
    /// `IDirect3DDevice9::Reset` (device vtable slot 16).
    Reset = 7,
    /// `IDirect3DDevice9::Clear` (device vtable slot 43).
    Clear = 8,
    /// `IDirect3DDevice9::SetViewport` (device vtable slot 47).
    SetViewport = 9,
    /// `IDirect3DDevice9::CreateVertexShader` (device vtable slot 91).
    CreateVertexShader = 10,
    /// `IDirect3DDevice9::SetVertexShaderConstantF` (device vtable slot 94).
    SetVertexShaderConstantF = 11,
    /// `IDirect3DDevice9::SetPixelShaderConstantF` (device vtable slot 109).
    SetPixelShaderConstantF = 12,
    /// `IDirect3DDevice9::CreatePixelShader` (device vtable slot 106).
    CreatePixelShader = 13,
    /// `IDirect3DDevice9::SetVertexShader` (device vtable slot 92).
    ///
    /// Tracked so the shadow-frustum value override can gate on the
    /// currently-bound vertex shader instead of the ambiguous `(start=0, count=1)` constant upload,
    /// which 1086 non-shadow `vs_3_0` programs also use.
    SetVertexShader = 14,
    /// `IDirect3DStateBlock9::Apply` (state-block vtable slot 5).
    ///
    /// The engine restores bound shaders by replaying a recorded D3D9 state block, which never calls
    /// the `SetVertexShader` device vtable slot; hooking `Apply` lets the shadow-frustum identity
    /// re-assert fire after the replay.
    ApplyStateBlock = 15,
    /// `IDirect3DDevice9::CreateStateBlock` (device vtable slot 59).
    ///
    /// Intercepted so the returned state block's `Apply` slot can be hooked lazily (the state block
    /// object does not exist at device creation).
    CreateStateBlock = 16,
    /// `IDirect3DDevice9::EndStateBlock` (device vtable slot 61).
    ///
    /// The recording-mode twin of `CreateStateBlock`; both return an `IDirect3DStateBlock9` whose
    /// `Apply` slot is hooked.
    EndStateBlock = 17,
    /// `IDirect3DDevice9::CreateRenderTarget` (device vtable slot 28).
    ///
    /// Hooked for load-failure attribution: an `8 km` terrain/control
    /// render-target allocation can fail with `D3DERR_OUTOFVIDEOMEMORY`, and the proxy observes
    /// that HRESULT while forwarding the call unchanged.
    CreateRenderTarget = 18,
    /// `IDirect3DDevice9::SetPixelShader` (device vtable slot 107).
    ///
    /// Added for the renderer bridge's live hot-swap (Phase C): game-supplied pixel-shader
    /// handles are translated through the bounded alias table so a swapped program takes effect
    /// without restarting the process.
    SetPixelShader = 19,
}

/// Total number of managed D3D9 COM hook slots.
pub const D3D9_HOOK_SLOT_COUNT: usize = D3d9HookSlot::VARIANTS.len();

/// Number of function-pointer fields in the C/Rust production callback table.
///
/// `d3d9_frame.c` asserts `sizeof(simoder_d3d9_proxy_callbacks) == 20 * sizeof(void *)` and
/// [`crate::device_proxy::native::ProxyCallbacks`] asserts
/// `size_of::<ProxyCallbacks>() == PROXY_CALLBACK_COUNT * size_of::<usize>()`; this constant is the
/// shared pin both sides compile against.
pub(crate) const PROXY_CALLBACK_COUNT: usize = 20;

impl D3d9HookSlot {
    /// Zero-based table index (`0..D3D9_HOOK_SLOT_COUNT`).
    pub const fn index(self) -> usize {
        self as usize
    }

    /// Bitmask bit corresponding to this slot inside [`HookSlotMask`].
    pub const fn bit(self) -> u32 {
        1u32 << (self as u32)
    }

    /// Whether this slot lives on `IDirect3DDevice9` (as opposed to `IDirect3D9`).
    pub const fn is_device_slot(self) -> bool {
        !matches!(self, Self::CreateDevice)
    }

    /// Expected x86/x64 COM vtable slot index documented by `d3d9.h`.
    pub const fn com_vtable_index(self) -> usize {
        match self {
            Self::CreateDevice => 16,
            Self::Reset => 16,
            Self::Present => 17,
            Self::CreateTexture => 23,
            Self::SetRenderTarget => 37,
            Self::Clear => 43,
            Self::SetViewport => 47,
            Self::SetTexture => 65,
            Self::DrawPrimitive => 81,
            Self::DrawIndexedPrimitive => 82,
            Self::CreateVertexShader => 91,
            Self::SetVertexShader => 92,
            Self::SetVertexShaderConstantF => 94,
            Self::SetPixelShaderConstantF => 109,
            Self::CreatePixelShader => 106,
            Self::SetPixelShader => 107,
            Self::ApplyStateBlock => 5,
            Self::CreateStateBlock => 59,
            Self::EndStateBlock => 61,
            Self::CreateRenderTarget => 28,
        }
    }

    /// Stable slot name for diagnostics and telemetry logs.
    pub fn name(self) -> &'static str {
        self.into()
    }
}

/// Bitmask controlling which D3D9 COM slots are opted-in at device creation.
///
/// Unused slots are never patched, keeping hot-path overhead strictly zero when disabled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HookSlotMask(u32);

impl HookSlotMask {
    /// Empty mask: no hooks installed.
    pub const EMPTY: Self = Self(0);

    /// Core production mask required by the unified 256 m chunk-based renderer.
    pub const PRODUCTION_CHUNK_RENDERER: Self = Self(
        D3d9HookSlot::CreateDevice.bit()
            | D3d9HookSlot::Reset.bit()
            | D3d9HookSlot::Present.bit()
            | D3d9HookSlot::CreateTexture.bit()
            | D3d9HookSlot::SetRenderTarget.bit()
            | D3d9HookSlot::Clear.bit()
            | D3d9HookSlot::SetViewport.bit()
            | D3d9HookSlot::SetTexture.bit()
            | D3d9HookSlot::DrawPrimitive.bit()
            | D3d9HookSlot::DrawIndexedPrimitive.bit()
            | D3d9HookSlot::CreateVertexShader.bit()
            | D3d9HookSlot::SetVertexShader.bit()
            | D3d9HookSlot::SetVertexShaderConstantF.bit()
            | D3d9HookSlot::SetPixelShaderConstantF.bit()
            | D3d9HookSlot::CreatePixelShader.bit()
            | D3d9HookSlot::SetPixelShader.bit()
            | D3d9HookSlot::ApplyStateBlock.bit()
            | D3d9HookSlot::CreateStateBlock.bit()
            | D3d9HookSlot::EndStateBlock.bit()
            | D3d9HookSlot::CreateRenderTarget.bit(),
    );

    /// Minimal lifecycle-only mask (`CreateDevice`, `Reset`, `Present`, shader/constant hooks)
    /// used when chunked rendering is explicitly disabled in `config.toon`.
    pub const LIFECYCLE_ONLY: Self = Self(
        D3d9HookSlot::CreateDevice.bit()
            | D3d9HookSlot::Reset.bit()
            | D3d9HookSlot::Present.bit()
            | D3d9HookSlot::SetVertexShaderConstantF.bit()
            | D3d9HookSlot::SetPixelShaderConstantF.bit(),
    );

    /// Construct a mask from a raw bit pattern, discarding bits outside `0..D3D9_HOOK_SLOT_COUNT`.
    pub const fn from_bits(bits: u32) -> Self {
        let valid = (1u32 << (D3D9_HOOK_SLOT_COUNT as u32)) - 1;
        Self(bits & valid)
    }

    /// Raw bit pattern for FFI communication with the C adapter.
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// Whether `slot` is enabled in this mask.
    pub const fn contains(self, slot: D3d9HookSlot) -> bool {
        (self.0 & slot.bit()) != 0
    }

    /// Return a new mask with `slot` enabled.
    pub const fn with(self, slot: D3d9HookSlot) -> Self {
        Self(self.0 | slot.bit())
    }

    /// Return a new mask with `slot` disabled.
    pub const fn without(self, slot: D3d9HookSlot) -> Self {
        Self(self.0 & !slot.bit())
    }

    /// Return the union of two masks.
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Number of enabled slots.
    pub const fn count(self) -> u32 {
        self.0.count_ones()
    }
}

/// Lock-free original-pointer and invocation-counter table shared by all D3D9 COM hooks.
///
/// Installation updates entries through [`Self::publish_original`] under the installer mutex;
/// hot-path callers read [`Self::original`] with a single `Acquire` load and zero locking.
pub struct SlotDispatchTable {
    originals: [AtomicUsize; D3D9_HOOK_SLOT_COUNT],
    calls: [AtomicU64; D3D9_HOOK_SLOT_COUNT],
}

impl Default for SlotDispatchTable {
    fn default() -> Self {
        Self::new()
    }
}

impl SlotDispatchTable {
    /// Construct an empty table with all originals unbound and zero call counts.
    pub const fn new() -> Self {
        Self {
            originals: [const { AtomicUsize::new(0) }; D3D9_HOOK_SLOT_COUNT],
            calls: [const { AtomicU64::new(0) }; D3D9_HOOK_SLOT_COUNT],
        }
    }

    /// Read the saved original COM method pointer without acquiring a lock (`0` if unbound).
    #[inline]
    pub fn original(&self, slot: D3d9HookSlot) -> usize {
        self.originals[slot.index()].load(Ordering::Acquire)
    }

    /// Record the verified original COM method pointer once installed.
    pub fn publish_original(&self, slot: D3d9HookSlot, target: usize) {
        self.originals[slot.index()].store(target, Ordering::Release);
    }

    /// Increment the lock-free call counter for `slot`.
    #[inline]
    pub fn record_call(&self, slot: D3d9HookSlot) {
        self.calls[slot.index()].fetch_add(1, Ordering::Relaxed);
    }

    /// Read the invocation count observed for `slot`.
    pub fn call_count(&self, slot: D3d9HookSlot) -> u64 {
        self.calls[slot.index()].load(Ordering::Relaxed)
    }

    /// Snapshot the bitmask of slots that currently hold a published original pointer.
    pub fn installed_mask(&self) -> HookSlotMask {
        let mut bits = 0u32;
        for &slot in D3d9HookSlot::VARIANTS {
            if self.original(slot) != 0 {
                bits |= slot.bit();
            }
        }
        HookSlotMask::from_bits(bits)
    }

    /// Format a compact, bounded diagnostic summary of installed slots and total call counts.
    pub fn summary_line(&self) -> String {
        let installed = self.installed_mask();
        let names: Vec<&'static str> = D3d9HookSlot::VARIANTS
            .iter()
            .copied()
            .filter(|&slot| installed.contains(slot))
            .map(D3d9HookSlot::name)
            .collect();
        format!(
            "d3d9-proxy slots={}/{} [{}]",
            installed.count(),
            D3D9_HOOK_SLOT_COUNT,
            names.join(",")
        )
    }
}

/// Pure test-verified range guard for reserved shader constant banks.
///
/// Returns `true` when `[start_register, start_register + vector4f_count)` overlaps the reserved
/// bank `[reserved_first, reserved_last]` (inclusive).
#[inline]
pub const fn constant_range_overlaps(
    start_register: u32,
    vector4f_count: u32,
    reserved_first: u32,
    reserved_last: u32,
) -> bool {
    if vector4f_count == 0 {
        return false;
    }
    let end_exclusive = start_register.saturating_add(vector4f_count);
    start_register <= reserved_last && end_exclusive > reserved_first
}

/// Clamp a game's `Set*ShaderConstantF` upload count so it never overwrites the reserved tail bank
/// `[reserved_first, reserved_last]`.
///
/// Returns `Some(clamped_count)` if a truncated prefix should be forwarded, or `None` if the write
/// starts inside or past `reserved_first` (meaning the write must be skipped entirely to protect
/// Simoder's reserved uniform bank).
#[inline]
pub const fn clamp_constant_upload_count(
    start_register: u32,
    vector4f_count: u32,
    reserved_first: u32,
    reserved_last: u32,
) -> Option<u32> {
    if !constant_range_overlaps(
        start_register,
        vector4f_count,
        reserved_first,
        reserved_last,
    ) {
        return Some(vector4f_count);
    }
    if start_register >= reserved_first {
        return None;
    }
    Some(reserved_first - start_register)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hook_slots_are_contiguous_and_bijective() {
        assert_eq!(D3D9_HOOK_SLOT_COUNT, 20);
        for (idx, &slot) in D3d9HookSlot::VARIANTS.iter().enumerate() {
            assert_eq!(slot.index(), idx);
            assert_eq!(D3d9HookSlot::from_repr(idx as i32), Some(slot));
            assert_eq!(slot.is_device_slot(), slot != D3d9HookSlot::CreateDevice);
        }
    }

    #[test]
    fn state_block_slots_pin_the_documented_vtable_indices() {
        assert_eq!(D3d9HookSlot::ApplyStateBlock.com_vtable_index(), 5);
        assert_eq!(D3d9HookSlot::CreateStateBlock.com_vtable_index(), 59);
        assert_eq!(D3d9HookSlot::EndStateBlock.com_vtable_index(), 61);
        assert_eq!(D3d9HookSlot::CreateRenderTarget.com_vtable_index(), 28);
        assert_eq!(D3d9HookSlot::SetPixelShader.com_vtable_index(), 107);
        assert!(D3d9HookSlot::SetPixelShader.is_device_slot());
        assert!(HookSlotMask::PRODUCTION_CHUNK_RENDERER.contains(D3d9HookSlot::SetPixelShader));
        assert!(D3d9HookSlot::CreateRenderTarget.is_device_slot());
        assert!(
            HookSlotMask::PRODUCTION_CHUNK_RENDERER.contains(D3d9HookSlot::CreateRenderTarget),
            "the load-failure observer must see CreateRenderTarget HRESULTs"
        );
        assert!(
            HookSlotMask::PRODUCTION_CHUNK_RENDERER.contains(D3d9HookSlot::ApplyStateBlock)
                && HookSlotMask::PRODUCTION_CHUNK_RENDERER.contains(D3d9HookSlot::CreateStateBlock)
                && HookSlotMask::PRODUCTION_CHUNK_RENDERER.contains(D3d9HookSlot::EndStateBlock),
            "state-block replay must always be observed so the reserved constant banks re-arm \
             even when shadow capture is inactive"
        );
    }

    #[test]
    fn slot_dispatch_table_publishes_and_reports_mask() {
        let table = SlotDispatchTable::new();
        assert_eq!(table.installed_mask(), HookSlotMask::EMPTY);
        table.publish_original(D3d9HookSlot::Present, 0x1000_0040);
        table.publish_original(D3d9HookSlot::CreatePixelShader, 0x1000_0200);
        table.record_call(D3d9HookSlot::Present);
        assert_eq!(table.original(D3d9HookSlot::Present), 0x1000_0040);
        assert_eq!(table.call_count(D3d9HookSlot::Present), 1);
        let mask = table.installed_mask();
        assert!(mask.contains(D3d9HookSlot::Present));
        assert!(mask.contains(D3d9HookSlot::CreatePixelShader));
        assert!(!mask.contains(D3d9HookSlot::Reset));
        assert_eq!(mask.count(), 2);
        assert!(table.summary_line().contains("Present,CreatePixelShader"));
    }

    #[test]
    fn constant_range_guard_clamps_tail_overlap_and_drops_direct_writes() {
        // VS reserved bank: c250..=c255
        assert_eq!(clamp_constant_upload_count(0, 16, 250, 255), Some(16));
        assert_eq!(clamp_constant_upload_count(248, 8, 250, 255), Some(2));
        assert_eq!(clamp_constant_upload_count(250, 6, 250, 255), None);
        assert_eq!(clamp_constant_upload_count(254, 2, 250, 255), None);
        // PS reserved bank: c218..=c222 (leaving c223 free for r7 contour)
        assert_eq!(clamp_constant_upload_count(223, 1, 218, 222), Some(1));
        assert_eq!(clamp_constant_upload_count(216, 4, 218, 222), Some(2));
        assert_eq!(clamp_constant_upload_count(218, 5, 218, 222), None);
    }

    #[test]
    fn proxy_callback_table_size_matches_the_c_record() {
        // `d3d9_frame.c` pins `simoder_d3d9_proxy_callbacks` to `20 * sizeof(void *)`; the Rust
        // `ProxyCallbacks` struct is asserted against the same count at compile time on the Windows
        // target, so this shared constant must never drift from 20.
        assert_eq!(PROXY_CALLBACK_COUNT, 20);
        assert_eq!(D3D9_HOOK_SLOT_COUNT, 20);
    }
}
