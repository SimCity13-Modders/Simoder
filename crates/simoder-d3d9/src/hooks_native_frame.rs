#![allow(unsafe_code)]
#![cfg_attr(not(all(target_arch = "x86", not(test))), allow(dead_code))]

//! Per-invocation frame accessors for the native seam-hooks export (`SdHookFrame`).
//!
//! The host places one [`FrameContext`] on the stack for each native callback invocation and
//! publishes a `SdHookFrameRaw` pointer to it. Accessors validate the negotiated header, resolve
//! declared argument/field types through the target descriptor, and translate values with the same
//! fail-closed rules as the script bindings.

use std::cell::RefCell;
use std::ffi::c_void;
use std::mem::size_of;
use std::panic::{AssertUnwindSafe, catch_unwind};

use simoder_mods::{SdHeader, SdResult};

use super::hooks_native::{
    MAX_FIELD_BYTES, SD_HOST_HOOKS_V1_VERSION, SdHookCallbackRaw, SdHookFrameRaw, SdHookValueRaw,
    kind_to_code, native_to_raw, raw_to_native,
};
use crate::hooks::{
    ArgAccess, CallbackOutcome, FrameHandle, HookCallback, HookContext, HookFault, HookKind,
    ValueType,
};

/// Maximum nested native callback frames active at once on one thread (fail-closed above this).
const MAX_ACTIVE_NATIVE_FRAMES: usize = 32;

/// Fixed-capacity stack of host-owned frame addresses active on the current thread.
///
/// Native callbacks are shallow (bounded by the hook depth guard); a fixed stack keeps the
/// per-invocation enter/exit path allocation-free while preserving exact-address validation.
struct ActiveNativeFrameStack {
    len: usize,
    addresses: [usize; MAX_ACTIVE_NATIVE_FRAMES],
}

impl ActiveNativeFrameStack {
    /// Build an empty address stack.
    const fn new() -> Self {
        Self {
            len: 0,
            addresses: [0; MAX_ACTIVE_NATIVE_FRAMES],
        }
    }

    /// Push one live frame address; returns false when the fixed stack is full.
    fn push(&mut self, address: usize) -> bool {
        if self.len >= MAX_ACTIVE_NATIVE_FRAMES {
            return false;
        }
        self.addresses[self.len] = address;
        self.len += 1;
        true
    }

    /// Remove the most recent occurrence of `address` ("remove" semantics of the old Vec).
    fn remove(&mut self, address: usize) {
        let Some(index) = self.addresses[..self.len]
            .iter()
            .rposition(|candidate| *candidate == address)
        else {
            return;
        };
        self.addresses.copy_within(index + 1..self.len, index);
        self.len -= 1;
    }

    /// Whether `address` is currently a live host-owned frame on this thread.
    fn contains(&self, address: usize) -> bool {
        self.addresses[..self.len].contains(&address)
    }
}

/// Host-side context placed on the stack for one native callback invocation.
///
/// `frame` must stay the first field so the public `*const SdHookFrameRaw` pointer can be cast
/// back to this context by the frame accessors.
#[repr(C)]
pub(super) struct FrameContext {
    pub(super) frame: SdHookFrameRaw,
    pub(super) handle: FrameHandle,
}

thread_local! {
    /// Addresses of host-owned frames currently executing a callback on this thread.
    ///
    /// `frame_context` accepts only these exact addresses, so a copied/forged frame struct, a
    /// retained pointer used after the callback, or a pointer passed from another thread is
    /// rejected before any `FrameContext` field is read. Nested `next()` callbacks keep both the
    /// outer and inner frames active. The V1 ABI has no caller token, so a later invocation reusing
    /// the same stack address still presents a new live frame.
    static ACTIVE_NATIVE_FRAMES: RefCell<ActiveNativeFrameStack> =
        const { RefCell::new(ActiveNativeFrameStack::new()) };
}

/// RAII registration of one host frame address for the duration of its callback.
struct ActiveNativeFrame(usize);

impl ActiveNativeFrame {
    /// Mark `address` as a live host-owned frame on the current thread.
    fn enter(address: usize) -> Option<Self> {
        ACTIVE_NATIVE_FRAMES
            .with(|frames| frames.borrow_mut().push(address))
            .then_some(Self(address))
    }
}

impl Drop for ActiveNativeFrame {
    /// Remove the frame address when its callback returns or unwinds.
    fn drop(&mut self) {
        ACTIVE_NATIVE_FRAMES.with(|frames| {
            frames.borrow_mut().remove(self.0);
        });
    }
}

/// Callback adapter bridging a native module callback into the registry's `HookCallback`.
pub(super) struct NativeHookCallback {
    pub(super) callback: SdHookCallbackRaw,
    pub(super) user: usize,
    pub(super) owner: simoder_mods::SdHandle,
}

impl HookCallback for NativeHookCallback {
    /// Build the frame for this callback stage and invoke the module callback.
    fn invoke(&self, _kind: HookKind, ctx: &mut HookContext) -> Result<CallbackOutcome, HookFault> {
        let handle = ctx.handle();
        let target = handle.target();
        let target_text = target.id.as_str();
        let self_present = u32::from(target.layout.is_some() || handle.this() != 0);
        let frame = SdHookFrameRaw {
            header: SdHeader {
                size: size_of::<SdHookFrameRaw>() as u32,
                version: SD_HOST_HOOKS_V1_VERSION,
            },
            owner: self.owner,
            kind: kind_to_code(handle.kind()).unwrap_or(1),
            target_len: target_text.len() as u32,
            target_ptr: target_text.as_ptr(),
            self_present,
            arg_count: handle.arg_count() as u32,
            get_arg: Some(host_frame_get_arg),
            set_arg: Some(host_frame_set_arg),
            get_return: Some(host_frame_get_return),
            set_return: Some(host_frame_set_return),
            block: Some(host_frame_block),
            next: Some(host_frame_next),
            get_field: Some(host_frame_get_field),
            set_field: Some(host_frame_set_field),
        };
        let mut context = FrameContext { frame, handle };
        let pointer = &raw const context.frame;
        let Some(_active) = ActiveNativeFrame::enter(pointer as usize) else {
            context.frame.header.version = 0;
            return Err(HookFault::DepthExceeded);
        };
        let user = self.user as *mut c_void;
        let callback = self.callback;
        let result = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: `callback` is a module-supplied C ABI function and `pointer` references the
            // live frame for the duration of this call only.
            unsafe { callback(user, pointer) }
        }))
        .unwrap_or(SdResult::OperationFailed as u32);
        // Poison the negotiated header after the callback returns: a module that retained the
        // stack-owned frame pointer gets an explicit INVALID/expired-frame failure instead of
        // reading a later invocation's frame.
        context.frame.header.version = 0;
        if result == SdResult::Ok as u32 {
            Ok(CallbackOutcome::Continue)
        } else {
            Err(HookFault::Callback(format!(
                "native hook callback failed with SdResult({result})"
            )))
        }
    }
}

/// Borrow the frame context for a host-owned frame pointer.
// SAFETY: `frame` must be null or a host-owned `SdHookFrameRaw` registered for the current hook dispatch; the returned reference is valid only while the callback runs.
unsafe fn frame_context<'a>(frame: *const SdHookFrameRaw) -> Option<&'a FrameContext> {
    if frame.is_null() {
        return None;
    }
    // Only exact host-owned frames active on this thread are accepted. Checking the address before
    // casting prevents a copied, forged, retained or cross-thread frame pointer from being read as
    // a `FrameContext`.
    let address = frame as usize;
    let active = ACTIVE_NATIVE_FRAMES.with(|frames| frames.borrow().contains(address));
    if !active {
        return None;
    }
    // SAFETY: The pointer matches an active `FrameContext.frame` on this thread's stack.
    let context = unsafe { &*(frame as *const FrameContext) };
    let header = context.frame.header;
    (header.size as usize == size_of::<SdHookFrameRaw>()
        && header.version == SD_HOST_HOOKS_V1_VERSION)
        .then_some(context)
}

// SAFETY: `ptr` must address `len` readable bytes (or `len == 0`) for the duration of the call; `len` is constrained by `max`.
unsafe fn read_utf8<'a>(ptr: *const u8, len: u32, max: usize) -> Option<&'a str> {
    if len == 0 {
        return Some("");
    }
    if len as usize > max || ptr.is_null() {
        return None;
    }
    // SAFETY: Caller supplied a readable buffer of `len` bytes for the duration of this call.
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len as usize) };
    std::str::from_utf8(bytes).ok()
}

/// Map a frame fault to a stable `SdResult` code.
fn map_fault(fault: &HookFault) -> u32 {
    let result = match fault {
        HookFault::InvalidArgument(_)
        | HookFault::InvalidReturn(_)
        | HookFault::MissingReturn
        | HookFault::Unrepresentable(_)
        | HookFault::UnknownField(_)
        | HookFault::ReadOnlyField(_)
        | HookFault::NoSelf
        | HookFault::TargetUnavailable(_) => SdResult::Invalid,
        HookFault::BlockNotAllowed | HookFault::NextNotAllowed | HookFault::NotAllowed(_) => {
            SdResult::Denied
        }
        HookFault::StaleHandle => SdResult::Stale,
        HookFault::DepthExceeded | HookFault::BudgetExceeded => SdResult::ResourceLimit,
        HookFault::Callback(_) => SdResult::OperationFailed,
        HookFault::NoBaseInvoker(_) => SdResult::CapabilityUnavailable,
    };
    result as u32
}

// SAFETY: Native-module frame ABI entry invoked by an admitted module with the active hook frame; the body validates the frame and all pointer arguments before reading or writing.
unsafe extern "C" fn host_frame_get_arg(
    frame: *const SdHookFrameRaw,
    index: u32,
    out: *mut SdHookValueRaw,
) -> u32 {
    if out.is_null() {
        return SdResult::Invalid as u32;
    }
    // SAFETY: `frame` is the live dispatch frame passed by the active hook dispatch; `frame_context` rejects null and checks the active frame registry before borrowing.
    let Some(context) = (unsafe { frame_context(frame) }) else {
        return SdResult::Invalid as u32;
    };
    match context.handle.get_arg(index as usize) {
        Ok(value) => {
            let Some(raw) = native_to_raw(value) else {
                return SdResult::Denied as u32;
            };
            // SAFETY: `out` is non-null and caller-owned.
            unsafe { *out = raw };
            SdResult::Ok as u32
        }
        Err(fault) => map_fault(&fault),
    }
}

// SAFETY: Native-module frame ABI entry invoked by an admitted module with the active hook frame; the body validates the frame and all pointer arguments before reading or writing.
unsafe extern "C" fn host_frame_set_arg(
    frame: *const SdHookFrameRaw,
    index: u32,
    value: *const SdHookValueRaw,
) -> u32 {
    if value.is_null() {
        return SdResult::Invalid as u32;
    }
    // SAFETY: `frame` is the live dispatch frame passed by the active hook dispatch; `frame_context` rejects null and checks the active frame registry before borrowing.
    let Some(context) = (unsafe { frame_context(frame) }) else {
        return SdResult::Invalid as u32;
    };
    let target = context.handle.target();
    let Some(arg) = target.signature.args.get(index as usize) else {
        return SdResult::Invalid as u32;
    };
    if arg.access != ArgAccess::ReadWrite {
        return SdResult::Denied as u32;
    }
    if arg.ty == crate::hooks::ValueType::Ptr {
        return SdResult::Denied as u32;
    }
    // SAFETY: `value` is non-null and caller-owned for this call.
    let raw = unsafe { &*value };
    let Ok(native) = raw_to_native(raw, arg.ty) else {
        return SdResult::Invalid as u32;
    };
    match context.handle.set_arg(index as usize, native) {
        Ok(()) => SdResult::Ok as u32,
        Err(fault) => map_fault(&fault),
    }
}

// SAFETY: Native-module frame ABI entry invoked by an admitted module with the active hook frame; the body validates the frame and all pointer arguments before reading or writing.
unsafe extern "C" fn host_frame_get_return(
    frame: *const SdHookFrameRaw,
    out: *mut SdHookValueRaw,
    present: *mut u32,
) -> u32 {
    if out.is_null() || present.is_null() {
        return SdResult::Invalid as u32;
    }
    // SAFETY: `frame` is the live dispatch frame passed by the active hook dispatch; `frame_context` rejects null and checks the active frame registry before borrowing.
    let Some(context) = (unsafe { frame_context(frame) }) else {
        return SdResult::Invalid as u32;
    };
    match context.handle.get_return() {
        Some(value) => {
            let Some(raw) = native_to_raw(value) else {
                return SdResult::Denied as u32;
            };
            // SAFETY: Both pointers are non-null and caller-owned.
            unsafe {
                *out = raw;
                *present = 1;
            }
            SdResult::Ok as u32
        }
        None => {
            // SAFETY: `present` is non-null and caller-owned.
            unsafe { *present = 0 };
            SdResult::Ok as u32
        }
    }
}

// SAFETY: Native-module frame ABI entry invoked by an admitted module with the active hook frame; the body validates the frame and all pointer arguments before reading or writing.
unsafe extern "C" fn host_frame_set_return(
    frame: *const SdHookFrameRaw,
    value: *const SdHookValueRaw,
) -> u32 {
    if value.is_null() {
        return SdResult::Invalid as u32;
    }
    // SAFETY: `frame` is the live dispatch frame passed by the active hook dispatch; `frame_context` rejects null and checks the active frame registry before borrowing.
    let Some(context) = (unsafe { frame_context(frame) }) else {
        return SdResult::Invalid as u32;
    };
    let Some(expected) = context.handle.target().return_type() else {
        return SdResult::Invalid as u32;
    };
    if expected == ValueType::Ptr {
        return SdResult::Denied as u32;
    }
    // SAFETY: `value` is non-null and caller-owned for this call.
    let raw = unsafe { &*value };
    let Ok(native) = raw_to_native(raw, expected) else {
        return SdResult::Invalid as u32;
    };
    match context.handle.set_return(native) {
        Ok(()) => SdResult::Ok as u32,
        Err(fault) => map_fault(&fault),
    }
}

// SAFETY: Native-module frame ABI entry invoked by an admitted module with the active hook frame; the body validates the frame and all pointer arguments before reading or writing.
unsafe extern "C" fn host_frame_block(
    frame: *const SdHookFrameRaw,
    fallback: *const SdHookValueRaw,
) -> u32 {
    // SAFETY: `frame` is the live dispatch frame passed by the active hook dispatch; `frame_context` rejects null and checks the active frame registry before borrowing.
    let Some(context) = (unsafe { frame_context(frame) }) else {
        return SdResult::Invalid as u32;
    };
    if !fallback.is_null() {
        let Some(expected) = context.handle.target().return_type() else {
            return SdResult::Invalid as u32;
        };
        if expected == ValueType::Ptr {
            return SdResult::Denied as u32;
        }
        // SAFETY: Non-null fallback points at a caller-owned value for this call.
        let raw = unsafe { &*fallback };
        let Ok(native) = raw_to_native(raw, expected) else {
            return SdResult::Invalid as u32;
        };
        if let Err(fault) = context.handle.set_return(native) {
            return map_fault(&fault);
        }
    }
    match context.handle.block() {
        Ok(()) => SdResult::Ok as u32,
        Err(fault) => map_fault(&fault),
    }
}

// SAFETY: Native-module frame ABI entry invoked by an admitted module with the active hook frame; the body validates the frame and all pointer arguments before reading or writing.
unsafe extern "C" fn host_frame_next(
    frame: *const SdHookFrameRaw,
    out: *mut SdHookValueRaw,
    present: *mut u32,
) -> u32 {
    if out.is_null() || present.is_null() {
        return SdResult::Invalid as u32;
    }
    // SAFETY: `frame` is the live dispatch frame passed by the active hook dispatch; `frame_context` rejects null and checks the active frame registry before borrowing.
    let Some(context) = (unsafe { frame_context(frame) }) else {
        return SdResult::Invalid as u32;
    };
    match context.handle.next() {
        Ok(Some(value)) => {
            let Some(raw) = native_to_raw(value) else {
                return SdResult::Denied as u32;
            };
            // SAFETY: Both pointers are non-null and caller-owned.
            unsafe {
                *out = raw;
                *present = 1;
            }
            SdResult::Ok as u32
        }
        Ok(None) => {
            // SAFETY: `present` is non-null and caller-owned.
            unsafe { *present = 0 };
            SdResult::Ok as u32
        }
        Err(fault) => map_fault(&fault),
    }
}

// SAFETY: Native-module frame ABI entry invoked by an admitted module with the active hook frame; the body validates the frame and all pointer arguments before reading or writing.
unsafe extern "C" fn host_frame_get_field(
    frame: *const SdHookFrameRaw,
    name_ptr: *const u8,
    name_len: u32,
    out: *mut SdHookValueRaw,
) -> u32 {
    if out.is_null() {
        return SdResult::Invalid as u32;
    }
    // SAFETY: `frame` is the live dispatch frame passed by the active hook dispatch; `frame_context` rejects null and checks the active frame registry before borrowing.
    let Some(context) = (unsafe { frame_context(frame) }) else {
        return SdResult::Invalid as u32;
    };
    // SAFETY: `name_ptr` is a module-supplied buffer of `name_len` readable bytes for the call, bounded by `MAX_FIELD_BYTES`.
    let Some(name) = (unsafe { read_utf8(name_ptr, name_len, MAX_FIELD_BYTES) }) else {
        return SdResult::Invalid as u32;
    };
    match context.handle.get_field(name) {
        Ok(value) => {
            let Some(raw) = native_to_raw(value) else {
                return SdResult::Denied as u32;
            };
            // SAFETY: `out` is non-null and caller-owned.
            unsafe { *out = raw };
            SdResult::Ok as u32
        }
        Err(fault) => map_fault(&fault),
    }
}

// SAFETY: Native-module frame ABI entry invoked by an admitted module with the active hook frame; the body validates the frame and all pointer arguments before reading or writing.
unsafe extern "C" fn host_frame_set_field(
    frame: *const SdHookFrameRaw,
    name_ptr: *const u8,
    name_len: u32,
    value: *const SdHookValueRaw,
) -> u32 {
    if value.is_null() {
        return SdResult::Invalid as u32;
    }
    // SAFETY: `frame` is the live dispatch frame passed by the active hook dispatch; `frame_context` rejects null and checks the active frame registry before borrowing.
    let Some(context) = (unsafe { frame_context(frame) }) else {
        return SdResult::Invalid as u32;
    };
    // SAFETY: `name_ptr` is a module-supplied buffer of `name_len` readable bytes for the call, bounded by `MAX_FIELD_BYTES`.
    let Some(name) = (unsafe { read_utf8(name_ptr, name_len, MAX_FIELD_BYTES) }) else {
        return SdResult::Invalid as u32;
    };
    let Some(field) = context
        .handle
        .target()
        .layout
        .and_then(|layout| layout.field(name))
    else {
        return SdResult::Invalid as u32;
    };
    if field.ty == ValueType::Ptr {
        return SdResult::Denied as u32;
    }
    // SAFETY: `value` is non-null and caller-owned for this call.
    let raw = unsafe { &*value };
    let Ok(native) = raw_to_native(raw, field.ty) else {
        return SdResult::Invalid as u32;
    };
    match context.handle.set_field(name, native) {
        Ok(()) => SdResult::Ok as u32,
        Err(fault) => map_fault(&fault),
    }
}
