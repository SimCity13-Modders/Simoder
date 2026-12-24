#![allow(unsafe_code)]
#![cfg_attr(not(all(target_arch = "x86", not(test))), allow(dead_code))]

//! Optional native seam hooks export (`SimoderModule_SetHostHooksV1` / `Native/hooks.h`).
//!
//! The host delivers a bounded, owner-scoped `SdHostHooksV1` table to an admitted native module
//! after `SetHostExtV2`. Registration, deterministic ordering, fixed-base refusal, fault
//! isolation and invocation frames stay in the process-wide hook registry; this module owns the
//! stable C ABI, the per-invocation frame accessors, and the JSON metadata buffers.
//!
//! Unlike `SdHostExtV2`, this is a separate optional export and never grows the frozen ABI 2.0
//! baseline or `SdHostExtV2` itself. It covers `Pre`/`Post`/`Override` registration plus frame
//! access (`get_arg`, `set_arg`, `get_return`, `set_return`, `block`, `next`, `get_field`,
//! `set_field`). Receiver addresses and pointer-typed values are never exposed: the frame only
//! reports whether a receiver/layout exists, and pointer slots fail closed as `SD_DENIED`.
//! `GetFunction`, data-slot leases and custom events are not part of V1.

use std::ffi::c_void;
use std::mem::{align_of, offset_of, size_of};
use std::sync::Arc;

use parking_lot::Mutex;
use simoder_mods::{SdHandle, SdHeader, SdResult};

use simoder_scripting::native_hooks::{
    SeamArgInfo, SeamFieldInfo, SeamHookRecord, SeamTargetInfo, SeamTargetInspection,
};

use crate::hooks::{
    HookCallback, HookDescriptor, HookId, HookKind, HookOwner, NativeValue, OwnerOrigin,
    TargetDescriptor, ValueType, resolve_target_or_seam,
};
use crate::hooks_abi;
use crate::hooks_native_frame::NativeHookCallback;
use crate::native_host_ext::{
    active_owner_mod_id, has_other_active_owner, owner_identity, owner_is_active,
};

/// Schema version of `SdHostHooksV1` and `SdHookFrame`.
pub(crate) const SD_HOST_HOOKS_V1_VERSION: u32 = 1;
/// Hook kind codes for `SdHostHooksV1::register_hook` and `SdHookFrame::kind`.
pub(crate) const SD_HOOK_KIND_PRE: u32 = 0;
pub(crate) const SD_HOOK_KIND_POST: u32 = 1;
pub(crate) const SD_HOOK_KIND_OVERRIDE: u32 = 2;
/// Value type tags for `SdHookValue::type`. Pointer values are never representable in this ABI.
pub(crate) const SD_HOOK_VALUE_I32: u32 = 1;
pub(crate) const SD_HOOK_VALUE_U32: u32 = 2;
pub(crate) const SD_HOOK_VALUE_F32: u32 = 3;
pub(crate) const SD_HOOK_VALUE_F64: u32 = 4;
pub(crate) const SD_HOOK_VALUE_U64: u32 = 5;
/// Maximum UTF-8 byte length accepted for a target or key in one call.
const MAX_TARGET_BYTES: usize = 128;
const MAX_KEY_BYTES: usize = 128;
/// Maximum UTF-8 byte length accepted for a field name.
pub(crate) const MAX_FIELD_BYTES: usize = 64;
/// Maximum serialized metadata buffer (targets/describe/list/inspect).
const MAX_JSON_BYTES: usize = 256 * 1024;

/// One typed value crossing the native hook frame boundary.
#[repr(C, packed(4))]
#[derive(Clone, Copy, Default)]
pub(crate) struct SdHookValueRaw {
    /// One of `SD_HOOK_VALUE_*`.
    pub(crate) ty: u32,
    /// Reserved; must be `0`.
    pub(crate) reserved: u32,
    /// Raw payload bits: low 32 bits for `I32`/`U32`/`F32`, full 64 bits for `F64`/`U64`.
    pub(crate) bits: u64,
}

/// Native hook callback invoked with the host-owned frame (valid only during the call).
pub(crate) type SdHookCallbackRaw =
    unsafe extern "C" fn(user: *mut c_void, frame: *const SdHookFrameRaw) -> u32;

/// Per-invocation frame handed to a native hook callback.
#[repr(C, packed(4))]
pub(crate) struct SdHookFrameRaw {
    /// Negotiation header (`size`, `version = 1`).
    pub(crate) header: SdHeader,
    /// Owner handle of the module generation being invoked.
    pub(crate) owner: SdHandle,
    /// `SD_HOOK_KIND_*` of the current callback stage.
    pub(crate) kind: u32,
    /// Byte length of `target_ptr`.
    pub(crate) target_len: u32,
    /// UTF-8 target id bytes (not NUL-terminated; valid only during the callback).
    pub(crate) target_ptr: *const u8,
    /// `1` when the invocation has a receiver or verified field layout, else `0`.
    ///
    /// The receiver address itself is never exposed to native modules; field access goes through
    /// [`get_field`](Self::get_field)/[`set_field`](Self::set_field) on the live frame.
    pub(crate) self_present: u32,
    /// Number of declared positional arguments.
    pub(crate) arg_count: u32,
    /// Read one positional argument by zero-based index.
    pub(crate) get_arg:
        Option<unsafe extern "C" fn(*const SdHookFrameRaw, u32, *mut SdHookValueRaw) -> u32>,
    /// Replace one writable positional argument by zero-based index.
    pub(crate) set_arg:
        Option<unsafe extern "C" fn(*const SdHookFrameRaw, u32, *const SdHookValueRaw) -> u32>,
    /// Read the current return/fallback value; `*present` reports whether one exists.
    pub(crate) get_return:
        Option<unsafe extern "C" fn(*const SdHookFrameRaw, *mut SdHookValueRaw, *mut u32) -> u32>,
    /// Replace the current return/fallback value.
    pub(crate) set_return:
        Option<unsafe extern "C" fn(*const SdHookFrameRaw, *const SdHookValueRaw) -> u32>,
    /// Block the body from a pre hook; optional fallback value may be `NULL`.
    pub(crate) block:
        Option<unsafe extern "C" fn(*const SdHookFrameRaw, *const SdHookValueRaw) -> u32>,
    /// Invoke the next lower override or base body (override callbacks only).
    pub(crate) next:
        Option<unsafe extern "C" fn(*const SdHookFrameRaw, *mut SdHookValueRaw, *mut u32) -> u32>,
    /// Read one named self field from the live receiver.
    pub(crate) get_field: Option<
        unsafe extern "C" fn(*const SdHookFrameRaw, *const u8, u32, *mut SdHookValueRaw) -> u32,
    >,
    /// Write one named self field on the live receiver.
    pub(crate) set_field: Option<
        unsafe extern "C" fn(*const SdHookFrameRaw, *const u8, u32, *const SdHookValueRaw) -> u32,
    >,
}

/// Owner-scoped native seam-hook table delivered via `SimoderModule_SetHostHooksV1`.
#[repr(C, packed(4))]
pub(crate) struct SdHostHooksV1Raw {
    /// Negotiation header (`size`, `version = 1`).
    pub(crate) header: SdHeader,
    /// Host-issued owner identity of this module generation.
    pub(crate) owner: SdHandle,
    /// Register a `pre`/`post`/`override` callback on a catalogued target.
    #[allow(clippy::type_complexity)]
    pub(crate) register_hook: Option<
        unsafe extern "C" fn(
            SdHandle,
            u32,
            *const u8,
            u32,
            *const u8,
            u32,
            i32,
            Option<SdHookCallbackRaw>,
            *mut c_void,
            *mut u64,
        ) -> u32,
    >,
    /// Remove one hook owned by the calling module.
    pub(crate) unregister_hook: Option<unsafe extern "C" fn(SdHandle, u64) -> u32>,
    /// Write a UTF-8 JSON array of hookable target ids.
    pub(crate) list_targets: Option<unsafe extern "C" fn(SdHandle, *mut u8, u32, *mut u32) -> u32>,
    /// Write the UTF-8 JSON descriptor for one target/alias/seam.
    pub(crate) describe_target:
        Option<unsafe extern "C" fn(SdHandle, *const u8, u32, *mut u8, u32, *mut u32) -> u32>,
    /// Write a UTF-8 JSON array of hook records (all or one target when `target_len > 0`).
    pub(crate) list_hooks:
        Option<unsafe extern "C" fn(SdHandle, *const u8, u32, *mut u8, u32, *mut u32) -> u32>,
    /// Write the UTF-8 JSON inspection of one target's ordered chain.
    pub(crate) inspect_target:
        Option<unsafe extern "C" fn(SdHandle, *const u8, u32, *mut u8, u32, *mut u32) -> u32>,
}

const _: () = {
    assert!(align_of::<SdHookValueRaw>() <= 4);
    assert!(size_of::<SdHookValueRaw>() == 16);
    assert!(offset_of!(SdHookValueRaw, bits) == 8);
    assert!(align_of::<SdHookFrameRaw>() <= 4);
    assert!(align_of::<SdHostHooksV1Raw>() <= 4);
    assert!(offset_of!(SdHostHooksV1Raw, owner) == 8);
    assert!(offset_of!(SdHostHooksV1Raw, register_hook) == 16);
};

#[cfg(target_pointer_width = "32")]
const _: () = {
    assert!(size_of::<SdHookFrameRaw>() == 68);
    assert!(offset_of!(SdHookFrameRaw, target_ptr) == 24);
    assert!(offset_of!(SdHookFrameRaw, get_arg) == 36);
    assert!(offset_of!(SdHookFrameRaw, get_field) == 60);
    assert!(offset_of!(SdHookFrameRaw, set_field) == 64);
    assert!(size_of::<SdHostHooksV1Raw>() == 40);
    assert!(offset_of!(SdHostHooksV1Raw, inspect_target) == 36);
};

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(size_of::<SdHookFrameRaw>() == 104);
    assert!(offset_of!(SdHookFrameRaw, target_ptr) == 24);
    assert!(offset_of!(SdHookFrameRaw, get_arg) == 40);
    assert!(offset_of!(SdHookFrameRaw, get_field) == 88);
    assert!(offset_of!(SdHookFrameRaw, set_field) == 96);
    assert!(size_of::<SdHostHooksV1Raw>() == 64);
    assert!(offset_of!(SdHostHooksV1Raw, inspect_target) == 56);
};

/// Host-owned per-owner table allocations (retained to process exit so published pointers stay valid).
static HOST_TABLES: Mutex<Vec<(SdHandle, Box<SdHostHooksV1Raw>)>> = Mutex::new(Vec::new());

/// Serialize tests that mutate the process-wide hook registry and native-owner test table.
#[cfg(all(test, windows))]
pub(crate) static NATIVE_HOOKS_TEST_LOCK: Mutex<()> = Mutex::new(());

/// Return the stable address of `owner`'s `SdHostHooksV1` table, creating it on first delivery.
pub(crate) fn host_hooks_v1_ptr(owner: SdHandle) -> Option<*const SdHostHooksV1Raw> {
    owner_identity(owner)?;
    let mut tables = HOST_TABLES.lock();
    if let Some((_, table)) = tables.iter().find(|(handle, _)| *handle == owner) {
        return Some(table.as_ref() as *const SdHostHooksV1Raw);
    }
    let table = Box::new(SdHostHooksV1Raw {
        header: SdHeader {
            size: size_of::<SdHostHooksV1Raw>() as u32,
            version: SD_HOST_HOOKS_V1_VERSION,
        },
        owner,
        register_hook: Some(host_register_hook),
        unregister_hook: Some(host_unregister_hook),
        list_targets: Some(host_list_targets),
        describe_target: Some(host_describe_target),
        list_hooks: Some(host_list_hooks),
        inspect_target: Some(host_inspect_target),
    });
    let pointer = table.as_ref() as *const SdHostHooksV1Raw;
    tables.push((owner, table));
    Some(pointer)
}

/// Remove every seam hook and function handle owned by `owner`'s generation.
pub(crate) fn cleanup_owner(owner: SdHandle) {
    if let Some((mod_id, generation)) = owner_identity(owner) {
        let registry = crate::hooks::global_hook_registry();
        if !has_other_active_owner(&mod_id, owner) {
            // Last live generation: drop every record for the module, including hooks adopted
            // from already-retired generations, instead of resurrecting their callbacks.
            let _ = registry.uninstall_owner(&mod_id);
            return;
        }
        if let Some(newest_active) = crate::native_host_ext::max_active_owner_generation(&mod_id)
            && newest_active > generation
        {
            // A newer generation is already live: retire every record below it (including
            // adopted chains that a single uninstall_generation would hand back to an older,
            // already-retired generation).
            retire_older_generation_hooks(registry, &mod_id, newest_active);
        } else {
            // This owner is the newest live generation (for example a failed reload candidate):
            // hand its adopted records back to the still-running older generation.
            let _ = registry.uninstall_generation(&mod_id, generation);
        }
    }
}

/// Retire every record of `mod_id` below `keep_generation` in descending order.
///
/// Adopted records owned by a kept generation remain; records handed back to an older generation
/// are removed on the next iteration. A failed native uninstall stops the loop after no progress.
fn retire_older_generation_hooks(
    registry: &crate::hooks::HookRegistry,
    mod_id: &str,
    keep_generation: u64,
) {
    let mut previous = None;
    for _ in 0..64 {
        let Some(newest_retired) = registry
            .list()
            .into_iter()
            .filter(|record| {
                record.owner.mod_id == mod_id && record.owner.generation < keep_generation
            })
            .map(|record| record.owner.generation)
            .max()
        else {
            return;
        };
        if previous == Some(newest_retired) {
            return;
        }
        previous = Some(newest_retired);
        let _ = registry.uninstall_generation(mod_id, newest_retired);
    }
}

/// Map a hook-registry refusal to a stable `SdResult` code.
fn map_hook_error(error: &crate::hooks::HookError) -> u32 {
    use crate::hooks::HookError;
    let result = match error {
        HookError::BaseSeamFixed { .. }
        | HookError::UnsupportedKind { .. }
        | HookError::NotInstallable { .. }
        | HookError::TargetUnavailable { .. }
        | HookError::BootstrapHook { .. } => SdResult::Denied,
        HookError::InvalidOwner(_)
        | HookError::InvalidKey { .. }
        | HookError::ReservedOwner { .. } => SdResult::Invalid,
        HookError::StaleGeneration { .. }
        | HookError::StaleOwner { .. }
        | HookError::StaleHandle => SdResult::Stale,
        HookError::UnknownHook { .. } | HookError::ForeignHook { .. } => SdResult::Invalid,
        HookError::InstallerFailed { .. } => SdResult::OperationFailed,
        HookError::ReentrantMutation => SdResult::Busy,
    };
    result as u32
}

pub(crate) fn kind_to_code(kind: HookKind) -> Option<u32> {
    match kind {
        HookKind::Pre => Some(SD_HOOK_KIND_PRE),
        HookKind::Post => Some(SD_HOOK_KIND_POST),
        HookKind::Override => Some(SD_HOOK_KIND_OVERRIDE),
        _ => None,
    }
}

fn code_to_kind(code: u32) -> Option<HookKind> {
    match code {
        SD_HOOK_KIND_PRE => Some(HookKind::Pre),
        SD_HOOK_KIND_POST => Some(HookKind::Post),
        SD_HOOK_KIND_OVERRIDE => Some(HookKind::Override),
        _ => None,
    }
}

pub(crate) fn native_to_raw(value: NativeValue) -> Option<SdHookValueRaw> {
    let (ty, bits) = match value {
        NativeValue::I32(v) => (SD_HOOK_VALUE_I32, v as u32 as u64),
        NativeValue::U32(v) => (SD_HOOK_VALUE_U32, u64::from(v)),
        NativeValue::F32(v) => (SD_HOOK_VALUE_F32, u64::from(v.to_bits())),
        NativeValue::F64(v) => (SD_HOOK_VALUE_F64, v.to_bits()),
        NativeValue::U64(v) => (SD_HOOK_VALUE_U64, v),
        NativeValue::Ptr(_) => return None,
    };
    Some(SdHookValueRaw {
        ty,
        reserved: 0,
        bits,
    })
}

pub(crate) fn raw_to_native(raw: &SdHookValueRaw, expected: ValueType) -> Result<NativeValue, ()> {
    let ty = raw.ty;
    let bits = raw.bits;
    if raw.reserved != 0 {
        return Err(());
    }
    if expected == ValueType::Ptr {
        // Pointer slots are opaque to native modules; no tag can produce a pointer value.
        return Err(());
    }
    if ty == SD_HOOK_VALUE_U64 && expected == ValueType::U64 {
        return Ok(NativeValue::U64(bits));
    }
    let number = match ty {
        SD_HOOK_VALUE_I32 => f64::from(bits as u32 as i32),
        SD_HOOK_VALUE_U32 => f64::from(bits as u32),
        SD_HOOK_VALUE_F32 => f64::from(f32::from_bits(bits as u32)),
        SD_HOOK_VALUE_F64 => f64::from_bits(bits),
        SD_HOOK_VALUE_U64 => bits as f64,
        _ => return Err(()),
    };
    NativeValue::from_script_f64(expected, number).map_err(|_| ())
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

// SAFETY: Native-module hook ABI entry; `owner` is validated as an active module generation, pointer inputs are length-bounded or null-checked, and JSON output is bounded through `write_json_buffer`.
unsafe extern "C" fn host_register_hook(
    owner: SdHandle,
    kind: u32,
    target_ptr: *const u8,
    target_len: u32,
    key_ptr: *const u8,
    key_len: u32,
    priority: i32,
    callback: Option<SdHookCallbackRaw>,
    user: *mut c_void,
    out_hook_id: *mut u64,
) -> u32 {
    if out_hook_id.is_null() {
        return SdResult::Invalid as u32;
    }
    if !owner_is_active(owner) {
        return SdResult::Stale as u32;
    }
    let Some(kind) = code_to_kind(kind) else {
        return SdResult::Invalid as u32;
    };
    // SAFETY: `target_ptr` is a module-supplied buffer of `target_len` bytes valid for the call and bounded by `MAX_TARGET_BYTES`.
    let Some(target) = (unsafe { read_utf8(target_ptr, target_len, MAX_TARGET_BYTES) }) else {
        return SdResult::Invalid as u32;
    };
    // SAFETY: `key_ptr` is a module-supplied buffer of `key_len` bytes valid for the call and bounded by `MAX_KEY_BYTES`.
    let key = match unsafe { read_utf8(key_ptr, key_len, MAX_KEY_BYTES) } {
        Some("") | None => kind.default_key().to_owned(),
        Some(text) => text.to_owned(),
    };
    let Some(callback) = callback else {
        return SdResult::Invalid as u32;
    };
    let Some(mod_id) = active_owner_mod_id(owner) else {
        return SdResult::Stale as u32;
    };
    let descriptor = match resolve_target_or_seam(target) {
        Ok(descriptor) => descriptor,
        Err(_) => return SdResult::Invalid as u32,
    };
    let hook_owner =
        match HookOwner::with_origin(mod_id, u64::from(owner.generation), OwnerOrigin::Native) {
            Ok(owner) => owner,
            Err(_) => return SdResult::Invalid as u32,
        };
    let adapter: Arc<dyn HookCallback> = Arc::new(NativeHookCallback {
        callback,
        user: user as usize,
        owner,
    });
    let descriptor = HookDescriptor {
        seam: descriptor.seam,
        kind,
        owner: hook_owner,
        key: Some(key),
        priority,
        callback: Some(adapter),
    };
    match crate::hooks::global_hook_registry().install(descriptor) {
        Ok(record) => {
            // SAFETY: `out_hook_id` is non-null and caller-owned for this call.
            unsafe { *out_hook_id = record.id.as_u64() };
            SdResult::Ok as u32
        }
        Err(error) => map_hook_error(&error),
    }
}

// SAFETY: Native-module hook ABI entry; `owner` is validated as an active module generation, pointer inputs are length-bounded or null-checked, and JSON output is bounded through `write_json_buffer`.
unsafe extern "C" fn host_unregister_hook(owner: SdHandle, id: u64) -> u32 {
    let Some((mod_id, generation)) = owner_identity(owner) else {
        return SdResult::Stale as u32;
    };
    let hook_owner = match HookOwner::with_origin(mod_id, generation, OwnerOrigin::Native) {
        Ok(owner) => owner,
        Err(_) => return SdResult::Invalid as u32,
    };
    match crate::hooks::global_hook_registry().uninstall(HookId::from_raw(id), &hook_owner) {
        Ok(()) => SdResult::Ok as u32,
        Err(error) => map_hook_error(&error),
    }
}

/// Validate that `owner` is a known registered generation before answering metadata calls.
fn ensure_registered(owner: SdHandle) -> Result<(), u32> {
    if owner_identity(owner).is_some() {
        Ok(())
    } else {
        Err(SdResult::Stale as u32)
    }
}

// SAFETY: Caller supplies `out_len` as a writable u32 and either a null `out_buf` or one writable for `out_cap` bytes; the body rewrites the JSON into that buffer only after length checks.
unsafe fn write_json_buffer(
    value: &serde_json::Value,
    out_buf: *mut u8,
    out_cap: u32,
    out_len: *mut u32,
) -> u32 {
    if out_len.is_null() {
        return SdResult::Invalid as u32;
    }
    let bytes = match serde_json::to_vec(value) {
        Ok(bytes) => bytes,
        Err(_) => return SdResult::OperationFailed as u32,
    };
    if bytes.len() > MAX_JSON_BYTES {
        return SdResult::ResourceLimit as u32;
    }
    // SAFETY: `out_len` is non-null and caller-owned.
    unsafe { *out_len = bytes.len() as u32 };
    if bytes.len() > out_cap as usize || (out_buf.is_null() && !bytes.is_empty()) {
        return SdResult::BufferSmall as u32;
    }
    if !bytes.is_empty() {
        // SAFETY: `out_buf` is non-null and has at least `bytes.len()` writable bytes.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), out_buf, bytes.len()) };
    }
    SdResult::Ok as u32
}

// SAFETY: `target_ptr` must address `target_len` readable bytes for the call, with `target_len` bounded by `MAX_TARGET_BYTES`.
unsafe fn resolve_target_arg(
    target_ptr: *const u8,
    target_len: u32,
) -> Result<&'static TargetDescriptor, u32> {
    // SAFETY: `target_ptr` is a module-supplied buffer of `target_len` bytes valid for the call and length-bounded.
    let Some(name) = (unsafe { read_utf8(target_ptr, target_len, MAX_TARGET_BYTES) }) else {
        return Err(SdResult::Invalid as u32);
    };
    resolve_target_or_seam(name).map_err(|_| SdResult::Invalid as u32)
}

// SAFETY: Native-module hook ABI entry; `owner` is validated as an active module generation, pointer inputs are length-bounded or null-checked, and JSON output is bounded through `write_json_buffer`.
unsafe extern "C" fn host_list_targets(
    owner: SdHandle,
    out_buf: *mut u8,
    out_cap: u32,
    out_len: *mut u32,
) -> u32 {
    if let Err(code) = ensure_registered(owner) {
        return code;
    }
    let targets: Vec<String> = crate::hooks::hookable_target_ids()
        .into_iter()
        .map(|target| target.as_str().to_owned())
        .collect();
    // SAFETY: `out_buf`/`out_len` come from the native-module ABI and are validated for null and capacity inside `write_json_buffer`.
    unsafe { write_json_buffer(&serde_json::json!(targets), out_buf, out_cap, out_len) }
}

fn target_json(info: &SeamTargetInfo) -> serde_json::Value {
    let arg_json = |arg: &SeamArgInfo| {
        serde_json::json!({
            "name": arg.name,
            "type": arg.ty,
            "access": arg.access,
            "rePending": arg.re_pending,
        })
    };
    let field_json = |field: &SeamFieldInfo| {
        serde_json::json!({
            "name": field.name,
            "offset": field.offset,
            "type": field.ty,
            "access": field.access,
        })
    };
    serde_json::json!({
        "id": info.id,
        "aliases": info.aliases,
        "domain": info.domain,
        "class": info.class,
        "method": info.method,
        "seam": info.seam,
        "installKind": info.install_kind,
        "availability": info.availability,
        "basePolicy": info.base_policy,
        "convention": info.convention,
        "allowBlock": info.allow_block,
        "hasImplicitThis": info.has_implicit_this,
        "returnType": info.return_type,
        "stackPop": info.stack_pop,
        "note": info.note,
        "args": info.args.iter().map(arg_json).collect::<Vec<_>>(),
        "layoutClass": info.layout_class,
        "fields": info.fields.as_ref().map(|fields| fields.iter().map(field_json).collect::<Vec<_>>()),
    })
}

fn record_json(record: &SeamHookRecord) -> serde_json::Value {
    serde_json::json!({
        "id": record.id,
        "target": record.target,
        "seam": record.seam,
        "kind": record.kind,
        "key": record.key,
        "priority": record.priority,
        "order": record.order,
        "owner": record.owner,
        "generation": record.generation,
        "origin": record.origin,
        "state": record.state,
        "active": record.active,
    })
}

fn inspection_json(view: &SeamTargetInspection) -> serde_json::Value {
    serde_json::json!({
        "target": view.target,
        "winner": view.winner,
        "pre": view.pre.iter().map(record_json).collect::<Vec<_>>(),
        "post": view.post.iter().map(record_json).collect::<Vec<_>>(),
        "overrides": view.overrides.iter().map(record_json).collect::<Vec<_>>(),
        "data": view.data.iter().map(record_json).collect::<Vec<_>>(),
        "base": view.base.as_ref().map(record_json),
    })
}

// SAFETY: Native-module hook ABI entry; `owner` is validated as an active module generation, pointer inputs are length-bounded or null-checked, and JSON output is bounded through `write_json_buffer`.
unsafe extern "C" fn host_describe_target(
    owner: SdHandle,
    target_ptr: *const u8,
    target_len: u32,
    out_buf: *mut u8,
    out_cap: u32,
    out_len: *mut u32,
) -> u32 {
    if let Err(code) = ensure_registered(owner) {
        return code;
    }
    // SAFETY: `target_ptr`/`target_len` originate from the native-module ABI call and are length-bounded and read-only.
    let target = match unsafe { resolve_target_arg(target_ptr, target_len) } {
        Ok(target) => target,
        Err(code) => return code,
    };
    let info = hooks_abi::target_info(target);
    // SAFETY: `out_buf`/`out_len` come from the native-module ABI and are validated for null and capacity inside `write_json_buffer`.
    unsafe { write_json_buffer(&target_json(&info), out_buf, out_cap, out_len) }
}

// SAFETY: Native-module hook ABI entry; `owner` is validated as an active module generation, pointer inputs are length-bounded or null-checked, and JSON output is bounded through `write_json_buffer`.
unsafe extern "C" fn host_list_hooks(
    owner: SdHandle,
    target_ptr: *const u8,
    target_len: u32,
    out_buf: *mut u8,
    out_cap: u32,
    out_len: *mut u32,
) -> u32 {
    if let Err(code) = ensure_registered(owner) {
        return code;
    }
    let registry = crate::hooks::global_hook_registry();
    let records = if target_len == 0 {
        registry.list()
    } else {
        // SAFETY: `target_ptr`/`target_len` originate from the native-module ABI call and are length-bounded and read-only.
        let target = match unsafe { resolve_target_arg(target_ptr, target_len) } {
            Ok(target) => target,
            Err(code) => return code,
        };
        registry.hooks_for_target(target.id)
    };
    let values: Vec<serde_json::Value> = records
        .iter()
        .map(hooks_abi::hook_record)
        .map(|record| record_json(&record))
        .collect();
    // SAFETY: `out_buf`/`out_len` come from the native-module ABI and are validated for null and capacity inside `write_json_buffer`.
    unsafe { write_json_buffer(&serde_json::Value::Array(values), out_buf, out_cap, out_len) }
}

// SAFETY: Native-module hook ABI entry; `owner` is validated as an active module generation, pointer inputs are length-bounded or null-checked, and JSON output is bounded through `write_json_buffer`.
unsafe extern "C" fn host_inspect_target(
    owner: SdHandle,
    target_ptr: *const u8,
    target_len: u32,
    out_buf: *mut u8,
    out_cap: u32,
    out_len: *mut u32,
) -> u32 {
    if let Err(code) = ensure_registered(owner) {
        return code;
    }
    // SAFETY: `target_ptr`/`target_len` originate from the native-module ABI call and are length-bounded and read-only.
    let target = match unsafe { resolve_target_arg(target_ptr, target_len) } {
        Ok(target) => target,
        Err(code) => return code,
    };
    let inspection = crate::hooks::global_hook_registry().inspect_target(target.id);
    let view = hooks_abi::target_inspection(target, &inspection);
    // SAFETY: `out_buf`/`out_len` come from the native-module ABI and are validated for null and capacity inside `write_json_buffer`.
    unsafe { write_json_buffer(&inspection_json(&view), out_buf, out_cap, out_len) }
}

#[cfg(all(test, windows))]
#[path = "hooks_native_tests.rs"]
mod tests;
