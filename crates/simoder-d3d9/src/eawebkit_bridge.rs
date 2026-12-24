#![allow(unsafe_code)]

//! Verified in-process `EAWebKit` JS execution bridge (`SimCity.exe 10.3.6.0`, `i686-pc-windows-msvc`).
//!
//! Matches exact executable SHA-256 + 5 immutable entry signatures, validates page readability via
//! `VirtualQuery`, verifies owning-thread affinity against `0x00E596F8`, allocates RAII 12-byte
//! `ValueScope` wrappers, and compiles/invokes ES5 scripts safely.

#[cfg(target_pointer_width = "32")]
use std::ffi::{CStr, CString, c_void};
use std::hash::{DefaultHasher, Hash, Hasher};
#[cfg(target_pointer_width = "32")]
use std::mem::{size_of, transmute, zeroed};
#[cfg(target_pointer_width = "32")]
use std::ptr::null_mut;

#[cfg(target_pointer_width = "32")]
use parking_lot::Mutex;
#[cfg(target_pointer_width = "32")]
use simoder_core::{ResolutionStrategy, resolve_symbol};

#[cfg(target_arch = "x86")]
use crate::win32_hook_util::read_struct;
#[cfg(target_pointer_width = "32")]
use crate::win32_hook_util::{read_bytes_exact, snapshot_loaded_module};
#[cfg(target_pointer_width = "32")]
use windows_sys::Win32::System::Memory::{MEMORY_BASIC_INFORMATION, VirtualQuery};
#[cfg(target_pointer_width = "32")]
use windows_sys::Win32::System::Threading::{GetCurrentThreadId, GetThreadId};
#[cfg(target_pointer_width = "32")]
use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

#[cfg(target_pointer_width = "32")]
#[derive(Clone, Copy)]
struct ResolvedEaWebKitBridge {
    native_thread_slot: usize,
    view_root_slot: usize,
    value_scope_ctor: usize,
    value_scope_dtor: usize,
    text_assign: usize,
    view_count: usize,
    context_at: usize,
    compile: usize,
    invoke: usize,
}

#[cfg(target_pointer_width = "32")]
static RESOLVED_BRIDGE: Mutex<Option<ResolvedEaWebKitBridge>> = Mutex::new(None);

#[cfg(target_pointer_width = "32")]
const MEM_COMMIT: u32 = 0x1000;
#[cfg(target_pointer_width = "32")]
const PAGE_NOACCESS: u32 = 0x01;
#[cfg(target_pointer_width = "32")]
const PAGE_GUARD: u32 = 0x100;

// The binding family's `MEMORY_BASIC_INFORMATION` is the single layout source; the assert pins
// the x86 28-byte ABI handed to `VirtualQuery`.
#[cfg(target_pointer_width = "32")]
const _: () = assert!(size_of::<MEMORY_BASIC_INFORMATION>() == 28);

#[cfg(target_pointer_width = "32")]
#[repr(C)]
struct ValueScopeStorage {
    value: *mut c_void,
    pool: *mut c_void,
    owned: u8,
    padding: [u8; 3],
}

#[cfg(target_pointer_width = "32")]
const _: () = assert!(size_of::<ValueScopeStorage>() == 12);

/// Resolve retail `SimCity.exe` `EAWebKit` bridge entrypoints via [`simoder_core::binary_resolver`].
pub fn initialize_eawebkit_bridge(verified_retail_file: bool) -> Result<(), String> {
    if !verified_retail_file {
        return Err("EAWebKit bridge requires verified SimCity.exe 10.3.6.0 SHA-256".into());
    }
    #[cfg(not(target_pointer_width = "32"))]
    {
        Err("EAWebKit native bridge requires 32-bit x86 host process".into())
    }
    #[cfg(target_pointer_width = "32")]
    {
        *RESOLVED_BRIDGE.lock() = None;
        let snap = snapshot_loaded_module(None)?;
        let view = snap.as_view();

        let value_scope_ctor = resolve_symbol(
            &view,
            &ResolutionStrategy::HintThenFallback {
                hint_rva: 0x0063_85C0,
                hint_prefix: &[0x8B, 0x44, 0x24, 0x04, 0x55, 0x56, 0x8B, 0xF1],
                fallback: &ResolutionStrategy::UniqueSignature {
                    pattern: "8B 44 24 04 55 56 8B F1 C7 46 04 00 00 00 00 C7 06 00 00 00 00 C6 46 08",
                    result_offset: 0,
                },
            },
        )
        .ok_or_else(|| "ValueScope::ctor signature not found or ambiguous".to_string())?
        .va as usize;

        let value_scope_dtor = resolve_symbol(
            &view,
            &ResolutionStrategy::HintThenFallback {
                hint_rva: 0x0063_8500,
                hint_prefix: &[0x80, 0x79, 0x08, 0x00, 0x74, 0x0F, 0x8B, 0x01],
                fallback: &ResolutionStrategy::UniqueSignature {
                    pattern: "80 79 08 00 74 0F 8B 01 85 C0 74 09 8B 49 04 50 E8 ?? ?? ?? ?? C3",
                    result_offset: 0,
                },
            },
        )
        .ok_or_else(|| "ValueScope::dtor signature not found or ambiguous".to_string())?
        .va as usize;

        let context_at = resolve_symbol(
            &view,
            &ResolutionStrategy::HintThenFallback {
                hint_rva: 0x0063_BB80,
                hint_prefix: &[0x8B, 0x51, 0x34, 0x2B, 0x51, 0x30],
                fallback: &ResolutionStrategy::UniqueSignature {
                    pattern: "8B 51 34 2B 51 30 8B 44 24 04 C1 FA 02 3B C2 7C 05 33 C0 C2 04 00 8B 49",
                    result_offset: 0,
                },
            },
        )
        .ok_or_else(|| "EAWebKit::ContextAt signature not found or ambiguous".to_string())?
        .va as usize;

        let compile = resolve_symbol(
            &view,
            &ResolutionStrategy::HintThenFallback {
                hint_rva: 0x0063_6220,
                hint_prefix: &[0x56, 0x8B, 0xF1, 0x83, 0xBE, 0xB0, 0x00, 0x00],
                fallback: &ResolutionStrategy::UniqueSignature {
                    pattern: "56 8B F1 83 BE B0 00 00 00 00 74 23 8B 4C 24 0C 85 C9 74 07 E8 ?? ?? ?? ?? EB 02 33 C0 8B 8E B0 00 00 00 8B 11 5E 89 44 24 08 8B 52 40 FF E2",
                    result_offset: 0,
                },
            },
        )
        .ok_or_else(|| "EAWebKit::Compile signature not found or ambiguous".to_string())?
        .va as usize;

        let invoke = resolve_symbol(
            &view,
            &ResolutionStrategy::HintThenFallback {
                hint_rva: 0x0063_50A0,
                hint_prefix: &[0x53, 0x8B, 0xD9, 0x8B, 0x4C, 0x24, 0x08, 0x85],
                fallback: &ResolutionStrategy::UniqueSignature {
                    pattern: "53 8B D9 8B 4C 24 08 85 C9 75 06 32 C0 5B C2 0C 00 56 57 E8 ?? ?? ?? ??",
                    result_offset: 0,
                },
            },
        )
        .ok_or_else(|| "EAWebKit::Invoke signature not found or ambiguous".to_string())?
        .va as usize;

        let native_thread_slot = resolve_symbol(
            &view,
            &ResolutionStrategy::GlobalPtrFromSignature {
                pattern: "8B 42 54 FF D0 84 C0 74 1D E8 ?? ?? ?? ?? 39 05 ?? ?? ?? ?? 75 10 E8 ?? ?? ?? ?? 8B 10 8B C8 8B 42 48 6A 00",
                imm32_offset: 16,
            },
        )
        .ok_or_else(|| "EAWebKit native thread slot signature not found".to_string())?
        .va as usize;

        let text_assign = resolve_symbol(
            &view,
            &ResolutionStrategy::VerifiedHint {
                rva: 0x0026_6430,
                expected_prefix: &[0x6A, 0xFF, 0x68],
            },
        )
        .ok_or_else(|| "EAWebKit TextAssign signature mismatch".to_string())?
        .va as usize;

        let view_count = resolve_symbol(
            &view,
            &ResolutionStrategy::VerifiedHint {
                rva: 0x0053_5F10,
                expected_prefix: &[0x8B, 0x41, 0x34, 0x2B, 0x41, 0x30],
            },
        )
        .ok_or_else(|| "EAWebKit ViewCount signature mismatch".to_string())?
        .va as usize;

        let view_root_getter = resolve_symbol(
            &view,
            &ResolutionStrategy::VerifiedHint {
                rva: 0x0023_8250,
                expected_prefix: &[0xA1],
            },
        )
        .ok_or_else(|| "EAWebKit ViewRoot getter signature mismatch".to_string())?;
        let mut root_stub = [0u8; 6];
        if !read_bytes_exact(view_root_getter.va as usize, &mut root_stub) || root_stub[5] != 0xC3 {
            return Err("EAWebKit ViewRoot getter stub validation failed".into());
        }
        let view_root_slot =
            u32::from_le_bytes([root_stub[1], root_stub[2], root_stub[3], root_stub[4]]) as usize;

        *RESOLVED_BRIDGE.lock() = Some(ResolvedEaWebKitBridge {
            native_thread_slot,
            view_root_slot,
            value_scope_ctor,
            value_scope_dtor,
            text_assign,
            view_count,
            context_at,
            compile,
            invoke,
        });
        Ok(())
    }
}

/// Return true after [`initialize_eawebkit_bridge`] succeeded on the verified game build.
pub fn is_eawebkit_bridge_ready() -> bool {
    #[cfg(target_pointer_width = "32")]
    {
        RESOLVED_BRIDGE.lock().is_some()
    }
    #[cfg(not(target_pointer_width = "32"))]
    {
        false
    }
}

/// Return the Win32 thread ID that owns the resolved `EAWebKit` native thread slot, if available.
pub fn eawebkit_owning_thread_id() -> Option<u32> {
    #[cfg(target_pointer_width = "32")]
    {
        let bridge = (*RESOLVED_BRIDGE.lock())?;
        if !is_readable(bridge.native_thread_slot, size_of::<*mut c_void>()) {
            return None;
        }
        // SAFETY: `native_thread_slot` was verified readable via `VirtualQuery`.
        let handle = unsafe { (bridge.native_thread_slot as *const *mut c_void).read_unaligned() };
        if handle.is_null() {
            return None;
        }
        // SAFETY: `handle` is a live Win32 thread handle stored in `native_thread_slot`.
        let tid = unsafe { GetThreadId(handle) };
        (tid != 0).then_some(tid)
    }
    #[cfg(not(target_pointer_width = "32"))]
    {
        None
    }
}

/// Execute `script_source` (pure ES5 JS function `(packetText) -> string`) with `packet_json`
/// inside the highest-ranked active `EAWebKit` view context on the verified owning UI thread.
///
/// The script itself must support `UI_OBSERVE_PACKET_JSON` (`{"op":"observe"}`) for view selection.
pub fn execute_eawebkit_packet(
    hwnd_val: usize,
    script_source: &str,
    packet_json: &str,
) -> Result<String, String> {
    if packet_json.is_empty() {
        return Err("UI packet size out of bounds".into());
    }
    eval_active_view_inner(hwnd_val, None, script_source, packet_json)
}

/// Evaluate an arbitrary strict-ES5 JS function `(argText) -> string` inside the highest-ranked
/// active `EAWebKit` view (`window.Client && window.simcity`) on the verified owning UI thread.
pub fn eval_active_view_script(
    hwnd_val: usize,
    script_fn: &str,
    arg_json: &str,
) -> Result<String, String> {
    eval_active_view_inner(hwnd_val, Some(VIEW_PROBE_ES5), script_fn, arg_json)
}

/// Evaluate an approved `dev_ui` overlay while caching its compiled function per view.
///
/// The overlay function is installed once per page and script revision, then invoked
/// through a small dispatcher. This keeps packet-heavy overlays (for example a DOM
/// inspector polled from a DevTools window) from re-parsing their full source on
/// every call, while page reloads transparently reinstall the function.
///
/// @param hwnd_val Verified game window handle.
/// @param script_fn Overlay function expression `(function (packetText) { ... })`.
/// @param arg_json Packet JSON passed to the overlay.
/// @return The overlay's JSON reply.
pub fn eval_active_view_script_cached(
    hwnd_val: usize,
    script_fn: &str,
    arg_json: &str,
) -> Result<String, String> {
    let mut hasher = DefaultHasher::new();
    script_fn.hash(&mut hasher);
    let cache_id = hasher.finish();
    let run = format!(
        "(function(p){{var c=window.__simoderDevUiCache;var f=c&&c[\"{cache_id}\"];return (typeof f===\"function\")?f(p):\"simoder:dev-ui-missing\";}})"
    );
    let reply = eval_active_view_script(hwnd_val, &run, arg_json)?;
    if reply != "simoder:dev-ui-missing" {
        return Ok(reply);
    }
    let install = format!(
        "(function(p){{var fn={script_fn}\n;var c=window.__simoderDevUiCache||{{}};c[\"{cache_id}\"]=fn;window.__simoderDevUiCache=c;return fn(p);}})"
    );
    eval_active_view_script(hwnd_val, &install, arg_json)
}

#[cfg(target_pointer_width = "32")]
const VIEW_PROBE_ES5: &str = "(function(){try{var g=window.simcity,c=window.Client;var ok=!!(g&&c);var r=0;if(ok){if(g.gGlobalUIHandler)r=4;else if(g.cLauncher3D)r=3;else if(g.gUpdater)r=2;else r=1;}return JSON.stringify({ok:ok,rank:r});}catch(e){return '{\"ok\":false,\"rank\":0}';}})";
#[cfg(not(target_pointer_width = "32"))]
const VIEW_PROBE_ES5: &str = "";

fn eval_active_view_inner(
    hwnd_val: usize,
    probe_script: Option<&str>,
    script_source: &str,
    arg_text: &str,
) -> Result<String, String> {
    #[cfg(not(target_pointer_width = "32"))]
    {
        let _ = (hwnd_val, probe_script, script_source, arg_text);
        Err("EAWebKit bridge requires 32-bit x86 host process".into())
    }
    #[cfg(target_pointer_width = "32")]
    {
        let Some(bridge) = *RESOLVED_BRIDGE.lock() else {
            return Err("EAWebKit bridge is not initialized".into());
        };
        execute_packet_x86(&bridge, hwnd_val, probe_script, script_source, arg_text)
    }
}

#[cfg(target_pointer_width = "32")]
fn is_readable(address: usize, len: usize) -> bool {
    if address == 0 {
        return false;
    }
    let Some(end) = address.checked_add(len) else {
        return false;
    };
    let mut cursor = address;
    while cursor < end {
        // SAFETY: Valid `VirtualQuery` inspection without dereferencing caller memory.
        let mut mbi: MEMORY_BASIC_INFORMATION = unsafe { zeroed() };
        // SAFETY: Valid output buffer.
        let n = unsafe {
            VirtualQuery(
                cursor as *const c_void,
                &mut mbi,
                size_of::<MEMORY_BASIC_INFORMATION>(),
            )
        };
        if n == 0 || mbi.State != MEM_COMMIT || (mbi.Protect & (PAGE_NOACCESS | PAGE_GUARD)) != 0 {
            return false;
        }
        let next = (mbi.BaseAddress as usize).saturating_add(mbi.RegionSize);
        if next <= cursor {
            return false;
        }
        cursor = next;
    }
    true
}

#[cfg(target_pointer_width = "32")]
fn vtable_method(obj: *mut c_void, offset: usize, expected_va: usize) -> Result<usize, String> {
    let obj_addr = obj as usize;
    if !is_readable(obj_addr, size_of::<usize>()) {
        return Err("Native UI object unreadable".into());
    }
    // SAFETY: Verified readable object pointer.
    let vtable = unsafe { (obj_addr as *const usize).read_unaligned() };
    let slot = vtable.saturating_add(offset);
    if !is_readable(slot, size_of::<usize>()) {
        return Err("Native UI vtable unreadable".into());
    }
    // SAFETY: Verified readable vtable entry.
    let target = unsafe { (slot as *const usize).read_unaligned() };
    if expected_va != 0 && target != expected_va {
        return Err(format!("Native vtable mismatch at offset 0x{offset:X}"));
    }
    Ok(target)
}

#[cfg(target_pointer_width = "32")]
struct ValueScope {
    storage: ValueScopeStorage,
    dtor_addr: usize,
}

#[cfg(target_pointer_width = "32")]
impl ValueScope {
    fn new(bridge: &ResolvedEaWebKitBridge, context: *mut c_void) -> Self {
        type FnCtor = unsafe extern "thiscall" fn(*mut ValueScopeStorage, *mut c_void);
        let mut storage = ValueScopeStorage {
            value: null_mut(),
            pool: null_mut(),
            owned: 0,
            padding: [0; 3],
        };
        // SAFETY: Verified `ValueScope` constructor address resolved via `binary_resolver`.
        unsafe {
            let ctor: FnCtor = transmute(bridge.value_scope_ctor);
            ctor(&mut storage, context);
        }
        Self {
            storage,
            dtor_addr: bridge.value_scope_dtor,
        }
    }
}

#[cfg(target_pointer_width = "32")]
impl Drop for ValueScope {
    fn drop(&mut self) {
        type FnDtor = unsafe extern "thiscall" fn(*mut ValueScopeStorage);
        // SAFETY: Verified `ValueScope` destructor address resolved via `binary_resolver`.
        unsafe {
            let dtor: FnDtor = transmute(self.dtor_addr);
            dtor(&mut self.storage);
        }
    }
}

#[cfg(target_pointer_width = "32")]
fn copy_value_utf8(value: *mut c_void) -> Result<String, String> {
    if value.is_null() {
        return Err("EAWebKit returned null JSValue".into());
    }
    type FnType = unsafe extern "thiscall" fn(*mut c_void) -> i32;
    type FnString = unsafe extern "thiscall" fn(*mut c_void, *mut u32) -> *const u16;
    let type_addr = vtable_method(value, 4, 0)?;
    // SAFETY: Verified `JSValue::Type()` slot.
    let val_type = unsafe {
        let f: FnType = transmute(type_addr);
        f(value)
    };
    if val_type != 4 {
        return Err(format!(
            "EAWebKit UI script returned non-string type {val_type}"
        ));
    }
    let str_addr = vtable_method(value, 0x38, 0)?;
    let mut len: u32 = 0;
    // SAFETY: Verified `JSValue::GetString()` slot.
    let ptr = unsafe {
        let f: FnString = transmute(str_addr);
        f(value, &mut len)
    };
    if len == 0 {
        return Ok(String::new());
    }
    if len > 1_048_576 || !is_readable(ptr as usize, (len as usize) * 2) {
        return Err("Native UI JSON result empty or exceeds 1 MiB bound".into());
    }
    // SAFETY: Verified readable UTF-16 byte slice within bounds; decode via unaligned LE pairs.
    let bytes = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), (len as usize) * 2) };
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    String::from_utf16(&units).map_err(|_| "Invalid UTF-16 returned by EAWebKit UI script".into())
}

/// Compile and invoke a script in one verified view, releasing all native values before returning.
#[cfg(target_pointer_width = "32")]
fn invoke_view(
    bridge: &ResolvedEaWebKitBridge,
    ctx: *mut c_void,
    source: &CStr,
    argument: &CStr,
) -> Result<String, String> {
    type FnCompile =
        unsafe extern "thiscall" fn(*mut c_void, *const i8, *mut ValueScopeStorage) -> bool;
    type FnInvoke = unsafe extern "thiscall" fn(
        *mut c_void,
        *mut ValueScopeStorage,
        *mut ValueScopeStorage,
        *mut ValueScopeStorage,
    ) -> bool;
    type FnText = unsafe extern "C" fn(*const i8, *mut ValueScopeStorage);
    let compile_addr = vtable_method(ctx, 0x58, bridge.compile)?;
    let invoke_addr = vtable_method(ctx, 0x50, bridge.invoke)?;
    let mut function = ValueScope::new(bridge, ctx);
    let mut input = ValueScope::new(bridge, ctx);
    let mut output = ValueScope::new(bridge, ctx);
    // SAFETY: The caller selected a readable view on the verified owning thread. The vtable
    // targets match the bridge signatures and each value scope lives through the invocation.
    unsafe {
        let compile: FnCompile = transmute(compile_addr);
        let invoke: FnInvoke = transmute(invoke_addr);
        let text: FnText = transmute(bridge.text_assign);
        if !compile(ctx, source.as_ptr(), &mut function.storage) {
            return Err("EAWebKit UI script compilation failed".into());
        }
        text(argument.as_ptr(), &mut input.storage);
        if !invoke(
            ctx,
            &mut function.storage,
            &mut output.storage,
            &mut input.storage,
        ) {
            return Err("EAWebKit UI script invocation failed".into());
        }
    }
    copy_value_utf8(output.storage.value)
}

#[cfg(target_pointer_width = "32")]
fn execute_packet_x86(
    bridge: &ResolvedEaWebKitBridge,
    hwnd_val: usize,
    probe_script: Option<&str>,
    script_source: &str,
    packet_json: &str,
) -> Result<String, String> {
    // Raw game CSS/layout bootstrap packets can exceed the historical 128 KiB cap; keep a
    // bounded safety ceiling large enough for the raw-asset handshake while still rejecting
    // unbounded payloads.
    if packet_json.len() > crate::ui_patch_host::MAX_UI_BOOTSTRAP_PACKET_BYTES {
        return Err("UI packet size out of bounds".into());
    }
    let packet_c = CString::new(packet_json).map_err(|_| "packet contains NUL".to_string())?;
    let uncached = probe_script
        .map(|probe| {
            Ok::<_, std::ffi::NulError>((CString::new(probe)?, CString::new(script_source)?))
        })
        .transpose()
        .map_err(|_| "uncached script contains NUL".to_owned())?;
    let observe_c = CString::new(crate::ui_patch_host::UI_OBSERVE_PACKET_JSON)
        .map_err(|_| "observe packet NUL".to_string())?;
    // Keep the compiled Base renderer in its own document. The owning thread can keep using
    // the same renderer while game views transition, without retaining native JS values.
    let mut hasher = DefaultHasher::new();
    if probe_script.is_none() {
        script_source.hash(&mut hasher);
    }
    let cache_id = hasher.finish();
    let run_cached = CString::new(format!(
        r#"(function(p){{var c=window.__simoderApplicatorV1;return c&&c.id==="{cache_id}"&&typeof c.run==="function"?c.run(p):"simoder:applicator-missing";}})"#
    )).map_err(|_| "cached applicator probe contains NUL".to_owned())?;
    let run_applicator = |ctx, arg: &CStr| {
        let response = invoke_view(bridge, ctx, &run_cached, arg)?;
        if response != "simoder:applicator-missing" {
            return Ok(response);
        }
        let install = CString::new(format!(
            "(function(p){{var renderer={script_source}\n;window.__simoderApplicatorV1={{id:\"{cache_id}\",run:renderer}};return renderer(p);}})"
        )).map_err(|_| "applicator installer contains NUL".to_owned())?;
        invoke_view(bridge, ctx, &install, arg)
    };

    let selected_ctx = select_game_context(bridge, hwnd_val, true, |ctx| {
        let probe = if let Some((probe, _)) = &uncached {
            invoke_view(bridge, ctx, probe, &observe_c)
        } else {
            run_applicator(ctx, &observe_c)
        };
        let obs_json = probe.ok()?;
        if !obs_json.contains("\"ok\":true") {
            return None;
        }
        Some(if probe_script.is_some() {
            probe_rank(&obs_json)
        } else if obs_json.contains("\"ingame.options\"") {
            4
        } else if obs_json.contains("\"main.menu\"") {
            3
        } else if obs_json.contains("\"launcher.menu\"") {
            2
        } else {
            1
        })
    })?;
    if let Some((_, script)) = &uncached {
        invoke_view(bridge, selected_ctx, script, &packet_c)
    } else {
        run_applicator(selected_ctx, &packet_c)
    }
}

/// Read the rank emitted by the active-view probe.
#[cfg(target_pointer_width = "32")]
fn probe_rank(observation: &str) -> i32 {
    serde_json::from_str::<serde_json::Value>(observation)
        .ok()
        .and_then(|value| value.get("rank").and_then(serde_json::Value::as_i64))
        .unwrap_or(1) as i32
}

/// Borrow the active SDK view immediately from the verified game UI context.
#[cfg(target_arch = "x86")]
pub(crate) fn active_inspector_view(hwnd_val: usize) -> Result<usize, String> {
    let bridge = (*RESOLVED_BRIDGE.lock()).ok_or("EAWebKit bridge is not initialized")?;
    let probe = CString::new(VIEW_PROBE_ES5).map_err(|error| error.to_string())?;
    let context = select_game_context(&bridge, hwnd_val, true, |ctx| {
        let observation = invoke_view(&bridge, ctx, &probe, c"").ok()?;
        observation
            .contains("\"ok\":true")
            .then(|| probe_rank(&observation))
    })?;
    // The verified retail game context stores its View at this member offset.
    // The consumer checks the full EAWebKit vtable profile before calling a method.
    read_struct::<usize>(context as usize + 0xB0)
        .filter(|&view| view != 0)
        .ok_or_else(|| "The selected game context has no EAWebKit View".into())
}

/// Check whether the exact Inspector target is still indexed by the live game UI.
#[cfg(target_arch = "x86")]
pub(crate) fn contains_inspector_view(hwnd_val: usize, view: usize) -> bool {
    let Some(bridge) = *RESOLVED_BRIDGE.lock() else {
        return false;
    };
    select_game_context(&bridge, hwnd_val, false, |ctx| {
        (read_struct::<usize>(ctx as usize + 0xB0) == Some(view)).then_some(0)
    })
    .is_ok()
}

/// Select the highest-ranked eligible game context on EAWebKit's owning UI thread.
#[cfg(target_pointer_width = "32")]
fn select_game_context(
    bridge: &ResolvedEaWebKitBridge,
    hwnd_val: usize,
    active_only: bool,
    mut rank: impl FnMut(*mut c_void) -> Option<i32>,
) -> Result<*mut c_void, String> {
    // SAFETY: Verify owning thread affinity against resolved `native_thread_slot` and `hwnd_val`.
    let (current_tid, native_tid, window_tid) = unsafe {
        let cur = GetCurrentThreadId();
        let nat = if is_readable(bridge.native_thread_slot, size_of::<*mut c_void>()) {
            let nat_handle = (bridge.native_thread_slot as *const *mut c_void).read_unaligned();
            if !nat_handle.is_null() {
                GetThreadId(nat_handle)
            } else {
                0
            }
        } else {
            0
        };
        let win = GetWindowThreadProcessId(hwnd_val as *mut c_void, null_mut());
        (cur, nat, win)
    };
    if native_tid == 0 || native_tid != current_tid || window_tid != current_tid {
        return Err(format!(
            "Thread affinity mismatch: cur={current_tid}, win={window_tid}, native={native_tid}"
        ));
    }

    let root_slot = bridge.view_root_slot;
    if !is_readable(root_slot, 4) {
        return Err("UI root slot unreadable".into());
    }
    // SAFETY: Verified readable pointer slot.
    let root = unsafe { (root_slot as *const *mut c_void).read_unaligned() };
    if root.is_null() {
        return Err("Native UI root not ready".into());
    }

    type FnCount = unsafe extern "thiscall" fn(*mut c_void) -> i32;
    type FnContext = unsafe extern "thiscall" fn(*mut c_void, i32) -> *mut c_void;

    let count_addr = vtable_method(root, 0x54, bridge.view_count)?;
    // SAFETY: Verified `GetViewCount`.
    let count = unsafe {
        let f: FnCount = transmute(count_addr);
        f(root)
    };
    if count <= 0 || count > 16 {
        return Err(format!("Native UI view count {count} out of range"));
    }
    // SAFETY: `vtable_method(root, 0x4C, ...)` returned the verified `context_at` function address from the resolved EAWebKit vtable, and the `thiscall` signature matches `FnContext`.
    let ctx_fn: FnContext = unsafe { transmute(vtable_method(root, 0x4C, bridge.context_at)?) };

    let mut selected_ctx: *mut c_void = null_mut();
    let mut selected_rank: i32 = -1;

    for idx in 0..count {
        // SAFETY: Verified `GetViewContext`.
        let ctx = unsafe { ctx_fn(root, idx) };
        if !is_readable(ctx as usize, 0x15c) {
            continue;
        }
        if active_only {
            let frames_slot = (root as usize) + 0x40;
            if !is_readable(frames_slot, 4) {
                continue;
            }
            // SAFETY: Reads active frame flag at `frames[idx] + 8` matching verified C++ bridge.
            let skip = unsafe {
                let frames = (frames_slot as *const *const *const u8).read_unaligned();
                let frame_entry_addr =
                    (frames as usize).saturating_add((idx as usize) * size_of::<usize>());
                if !is_readable(frame_entry_addr, size_of::<usize>()) {
                    true
                } else {
                    let frame = (frame_entry_addr as *const *const u8).read_unaligned();
                    !is_readable((frame as usize).saturating_add(8), 1) || *frame.add(8) != 0
                }
            };
            if skip {
                continue;
            }
        }

        let Some(rank) = rank(ctx) else {
            continue;
        };
        if rank > selected_rank {
            selected_rank = rank;
            selected_ctx = ctx;
        }
    }

    if selected_ctx.is_null() {
        return Err("No active EAWebKit view accepted UI patch script".into());
    }

    Ok(selected_ctx)
}
