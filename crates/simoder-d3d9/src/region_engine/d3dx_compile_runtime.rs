//! x86 runtime for the `D3DXCompileShader` seam (seam 28).
//!
//! The emitted stub at the runtime vertex-compile wrapper's call site (`0x0042_2DD4`) calls
//! [`select_compiled_shader`] for **every** intercepted compile after the original
//! `D3DXCompileShader` returns, with the address of the compiler's `ppShader` slot and the call's
//! `HRESULT`. This module reads the freshly compiled `ID3DXBuffer` through its
//! COM vtable (`GetBufferPointer` at `+0x0C`, `GetBufferSize` at `+0x10`), runs the pure
//! [`super::d3dx_compile`] decision, and either rewrites the buffer **in place** (a length-preserving
//! spare-component retarget) or replaces the slot with a fresh `d3dx9_43!D3DXCreateBuffer` holding
//! the grown program and releases the old buffer.
//!
//! Every failure path forwards the retail buffer: a failed compile, an unreadable slot/buffer, a
//! non-`vs_3_0` stream, a malformed stream, a rewrite that would need a buffer the loaded
//! `d3dx9_43.dll` cannot create, or an exhausted probe budget. The seam never touches
//! `CreateVertexShader`; the wrapper runs its own inline device call after this decision.
//!
//! Probe output is bounded: one `REGION_D3DXCOMPILE seen` line per distinct intercepted compile
//! (FNV-1a 64) and at most [`MAX_PROBE_LINES`] lines per process, plus one
//! `REGION_D3DXCOMPILE probe-summary` line when either bound is reached. The line reports the
//! shader kind, buffer size, program hash, declared shader model, the decision
//! (`retargeted`/`forwarded`/`no-profile`) and a concrete reason, so a live run proves whether the
//! seam sees the runtime compiles at all and whether the custom profile was armed at compile time.

use std::ffi::c_void;
use std::ptr::{copy_nonoverlapping, write_unaligned};
use std::sync::OnceLock;

use parking_lot::Mutex;
use simoder_core::{LogLevel, LogSourceType};

use super::d3dx_compile::{D3dxCompileRewrite, rewrite_compiled_billboard};
use super::d3dx_compile_probe::{
    HEAD_SAMPLE_BYTES, ProbeAdmit, ProbeBudget, ProbeDecision, ShaderKind, attempt_line,
    classify_decision, summary_line,
};
use super::global_region_registry;
use super::hooks::{MAX_COMPILED_PROGRAM_BYTES, fnv1a64, rewrite_mechanism_label};
use crate::shader_bytecode::VS_3_0_VERSION_TOKEN;
use crate::win32_hook_util::{read_bytes_exact, read_struct};

/// Process-lifetime probe budget shared by every compile attempt.
static D3DX_COMPILE_PROBE: OnceLock<Mutex<ProbeBudget>> = OnceLock::new();

/// `ID3DXBuffer::Release` (vtable slot 2, `+0x08`).
type ReleaseFn = unsafe extern "stdcall" fn(*mut c_void) -> u32;

/// `ID3DXBuffer::GetBufferPointer` (vtable slot 3, `+0x0C`).
pub(super) type GetBufferPointerFn = unsafe extern "stdcall" fn(*mut c_void) -> *mut u8;

/// `ID3DXBuffer::GetBufferSize` (vtable slot 4, `+0x10`).
pub(super) type GetBufferSizeFn = unsafe extern "stdcall" fn(*mut c_void) -> u32;

/// `D3DXCreateBuffer(UINT NumBytes, LPD3DXBUFFER *ppBuffer)`.
type D3dxCreateBufferFn = unsafe extern "stdcall" fn(u32, *mut *mut c_void) -> i32;

/// Resolved `d3dx9_43!D3DXCreateBuffer`, or `None` when the loaded module does not export it.
static D3DX_CREATE_BUFFER: OnceLock<Option<D3dxCreateBufferFn>> = OnceLock::new();

/// Emit one bounded `REGION_D3DXCOMPILE seen` line for a distinct intercepted compile.
///
/// A suppressed attempt additionally drains the one-time bound summary, so the log ends with a
/// single line naming the bound that stopped further `seen` lines.
#[allow(clippy::too_many_arguments)] // one bounded emission line; the arguments are its fields.
fn log_attempt(
    program_hash: u64,
    level: LogLevel,
    kind: ShaderKind,
    size: usize,
    version: u32,
    head: Option<[u8; HEAD_SAMPLE_BYTES]>,
    decision: ProbeDecision,
    reason: &str,
) {
    let budget = D3DX_COMPILE_PROBE.get_or_init(|| Mutex::new(ProbeBudget::new()));
    let mut budget = budget.lock();
    let head_sample = match budget.admit(program_hash) {
        ProbeAdmit::Emit { head_sample } => head_sample,
        ProbeAdmit::Suppressed => {
            let summary = budget.take_summary();
            drop(budget);
            if let Some(summary) = summary {
                crate::win32_loader::emit_log(
                    LogLevel::Info,
                    LogSourceType::Loader,
                    "simoder.region",
                    &summary_line(summary),
                );
            }
            return;
        }
    };
    drop(budget);
    let head = head_sample.then_some(head).flatten();
    crate::win32_loader::emit_log(
        level,
        LogSourceType::Loader,
        "simoder.region",
        &attempt_line(
            kind,
            size,
            program_hash,
            version,
            head.as_ref().map(|bytes| bytes.as_slice()),
            decision,
            reason,
        ),
    );
}

/// Read one COM vtable entry at `offset` from `object`.
pub(super) fn vtable_entry<T: Copy>(object: *mut c_void, offset: usize) -> Option<T> {
    let vtable: usize = read_struct(object as usize)?;
    read_struct(vtable.checked_add(offset)?)
}

/// Resolve `d3dx9_43!D3DXCreateBuffer` from the already-loaded module.
///
/// The game's import table binds `D3DXCompileShader` from that module, so it is loaded before this
/// seam can run; a missing export fails the grown-buffer publish closed instead of guessing.
fn d3dx_create_buffer() -> Option<D3dxCreateBufferFn> {
    *D3DX_CREATE_BUFFER.get_or_init(|| {
        use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};

        const MODULE: &[u8] = b"d3dx9_43.dll\0";
        const EXPORT: &[u8] = b"D3DXCreateBuffer\0";
        // SAFETY: both literals are NUL-terminated; `GetModuleHandleA` only inspects the name and
        // neither call keeps a pointer.
        let module = unsafe { GetModuleHandleA(MODULE.as_ptr()) };
        if module.is_null() {
            return None;
        }
        // SAFETY: `module` is a non-null loaded `d3dx9_43.dll` module handle and `EXPORT` is a NUL-terminated export name.
        let export = unsafe { GetProcAddress(module, EXPORT.as_ptr()) };
        // SAFETY: `D3DXCreateBuffer` is the documented `HRESULT WINAPI (UINT, LPD3DXBUFFER*)` export
        // of the loaded `d3dx9_43.dll`; the import name is exact and the signature is the SDK one.
        export.map(|export| unsafe { std::mem::transmute::<_, D3dxCreateBufferFn>(export) })
    })
}

/// Rewrite one freshly compiled runtime `vs_3_0` buffer before the wrapper creates the shader.
///
/// `hr` is the `D3DXCompileShader` result the stub just received; the stub passes it so a failed
/// compile is reported (`reason=compile-failed`) without dereferencing the wrapper's output slot.
///
/// # Safety
///
/// Only reachable through the emitted stub, which passes the wrapper's live `ppShader` stack slot
/// address after the original `D3DXCompileShader` call and that call's `HRESULT`. The slot's
/// `*ppShader` is an `ID3DXBuffer` created by that call, so its COM vtable is a real `ID3DXBuffer`
/// vtable; every read is bounded through `read_bytes_exact`/`read_struct` and every failure forwards
/// the buffer.
// SAFETY: Emitted `cdecl` callback invoked by `D3DXCompileShader` with `pp_shader` null or pointing to a live `ID3DXBuffer*`; every read is bounded and failures forward the buffer unchanged.
pub(crate) unsafe extern "cdecl" fn select_compiled_shader(pp_shader: usize, hr: i32) {
    if hr < 0 {
        log_attempt(
            0,
            LogLevel::Warning,
            ShaderKind::Unknown,
            0,
            0,
            None,
            ProbeDecision::Forwarded,
            "compile-failed",
        );
        return;
    }
    let Some(slot) = read_struct::<usize>(pp_shader) else {
        log_attempt(
            0,
            LogLevel::Warning,
            ShaderKind::Unknown,
            0,
            0,
            None,
            ProbeDecision::Forwarded,
            "unreadable-ppshader-slot",
        );
        return;
    };
    if slot == 0 {
        log_attempt(
            0,
            LogLevel::Warning,
            ShaderKind::Unknown,
            0,
            0,
            None,
            ProbeDecision::Forwarded,
            "empty-ppshader-slot",
        );
        return;
    }
    let buffer = slot as *mut c_void;
    let Some(get_size) = vtable_entry::<GetBufferSizeFn>(buffer, 0x10) else {
        log_attempt(
            0,
            LogLevel::Warning,
            ShaderKind::Unknown,
            0,
            0,
            None,
            ProbeDecision::Forwarded,
            "unreadable-buffer-vtable",
        );
        return;
    };
    let Some(get_pointer) = vtable_entry::<GetBufferPointerFn>(buffer, 0x0C) else {
        log_attempt(
            0,
            LogLevel::Warning,
            ShaderKind::Unknown,
            0,
            0,
            None,
            ProbeDecision::Forwarded,
            "unreadable-buffer-vtable",
        );
        return;
    };
    // SAFETY: `buffer` is the `ID3DXBuffer` the successful compile returned; its vtable methods are
    // the SDK ones and take only the interface pointer.
    let size = unsafe { get_size(buffer) };
    let pointer = unsafe { get_pointer(buffer) };
    let Ok(len) = usize::try_from(size) else {
        log_attempt(
            0,
            LogLevel::Warning,
            ShaderKind::Unknown,
            0,
            0,
            None,
            ProbeDecision::Forwarded,
            "implausible-buffer",
        );
        return;
    };
    if pointer.is_null() || !(8..=MAX_COMPILED_PROGRAM_BYTES).contains(&len) {
        log_attempt(
            0,
            LogLevel::Warning,
            ShaderKind::Unknown,
            size as usize,
            0,
            None,
            ProbeDecision::Forwarded,
            "implausible-buffer",
        );
        return;
    }
    let mut program = vec![0u8; len];
    if !read_bytes_exact(pointer as usize, &mut program) {
        log_attempt(
            0,
            LogLevel::Warning,
            ShaderKind::Unknown,
            len,
            0,
            None,
            ProbeDecision::Forwarded,
            "unreadable-buffer",
        );
        return;
    }
    let program_hash = fnv1a64(&program);
    let version = u32::from_le_bytes([program[0], program[1], program[2], program[3]]);
    let kind = ShaderKind::from_version(version);
    let mut head = [0u8; HEAD_SAMPLE_BYTES];
    head.copy_from_slice(&program[..HEAD_SAMPLE_BYTES]);
    let head = Some(head);
    if version != VS_3_0_VERSION_TOKEN {
        let reason = if kind == ShaderKind::Pixel {
            "ps-not-matched"
        } else {
            "not-a-shader-model"
        };
        log_attempt(
            program_hash,
            LogLevel::Info,
            kind,
            len,
            version,
            head,
            ProbeDecision::Forwarded,
            reason,
        );
        return;
    }
    let Some(profile) = global_region_registry().active_city_scope_profile() else {
        log_attempt(
            program_hash,
            LogLevel::Info,
            kind,
            len,
            version,
            head,
            classify_decision(false, false),
            "profile-inactive",
        );
        return;
    };
    let city_meters = profile.side_meters();
    match rewrite_compiled_billboard(&program, city_meters) {
        D3dxCompileRewrite::Retargeted {
            program: rewritten,
            mechanism,
        } => {
            let method = rewrite_mechanism_label(mechanism);
            let published = if rewritten.len() == program.len() {
                // SAFETY: `pointer` is the `ID3DXBuffer`'s own writable payload and the rewrite is
                // length-preserving, so the compiler's buffer is overwritten in place.
                unsafe {
                    copy_nonoverlapping(rewritten.as_ptr(), pointer, rewritten.len());
                }
                true
            } else {
                publish_grown_buffer(pp_shader, buffer, &rewritten)
            };
            if published {
                log_attempt(
                    program_hash,
                    LogLevel::Info,
                    kind,
                    len,
                    version,
                    head,
                    classify_decision(true, true),
                    &format!("retargeted-{method}"),
                );
            } else {
                log_attempt(
                    program_hash,
                    LogLevel::Warning,
                    kind,
                    len,
                    version,
                    head,
                    classify_decision(true, false),
                    "created-buffer-unavailable",
                );
            }
        }
        D3dxCompileRewrite::AlreadyRetargeted => {
            log_attempt(
                program_hash,
                LogLevel::Info,
                kind,
                len,
                version,
                head,
                classify_decision(true, false),
                "already-retargeted",
            );
        }
        D3dxCompileRewrite::NotApplicable { reason } => {
            log_attempt(
                program_hash,
                LogLevel::Info,
                kind,
                len,
                version,
                head,
                classify_decision(true, false),
                reason,
            );
        }
    }
}

/// Publish a grown rewritten program into the compiler's `ppShader` slot.
///
/// The retail buffer is only read inside the wrapper, so it is released after the replacement buffer
/// is created and filled. Returns `false` (leaving the retail slot untouched) when the loaded
/// `d3dx9_43.dll` cannot create the buffer or its payload cannot be written.
fn publish_grown_buffer(pp_shader: usize, retail_buffer: *mut c_void, program: &[u8]) -> bool {
    let Some(create_buffer) = d3dx_create_buffer() else {
        return false;
    };
    let mut created: *mut c_void = std::ptr::null_mut();
    // SAFETY: `D3DXCreateBuffer` fills `created` with a new `ID3DXBuffer` on success.
    let hr = unsafe { create_buffer(program.len() as u32, &mut created) };
    if hr < 0 || created.is_null() {
        return false;
    }
    let Some(get_pointer) = vtable_entry::<GetBufferPointerFn>(created, 0x0C) else {
        release_buffer(created);
        return false;
    };
    // SAFETY: `created` is the `ID3DXBuffer` `D3DXCreateBuffer` just returned.
    let destination = unsafe { get_pointer(created) };
    if destination.is_null() {
        release_buffer(created);
        return false;
    }
    // SAFETY: `destination` is `created`'s payload of at least `program.len()` bytes and the slot is
    // the wrapper's live stack word; the replacement happens before the wrapper reads it.
    unsafe {
        copy_nonoverlapping(program.as_ptr(), destination, program.len());
        write_unaligned(pp_shader as *mut usize, created as usize);
    }
    release_buffer(retail_buffer);
    true
}

/// Release one `ID3DXBuffer` through its COM vtable.
fn release_buffer(buffer: *mut c_void) {
    let Some(release) = vtable_entry::<ReleaseFn>(buffer, 0x08) else {
        return;
    };
    // SAFETY: `buffer` is a live `ID3DXBuffer` this module owned or replaced.
    unsafe {
        release(buffer);
    }
}
