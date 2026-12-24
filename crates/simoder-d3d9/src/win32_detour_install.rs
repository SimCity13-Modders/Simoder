#![allow(unsafe_code)]

//! Generic entry-detour writer and the `Pre` hook pipeline.
//!
//! The writing half of a `Pre` install: read the live seam window, re-verify it against the
//! qualified prefix, plan the trampoline (pure [`crate::hooks::relocate`]), emit the dispatch stub
//! ([`crate::hooks::stub_emit`]) into a process-lifetime W^X page ([`crate::win32_trampoline`]),
//! seal it executable, then patch the seam entry under
//! [`crate::win32_pointer_slot::with_slot_protection`]. Memory protection and the page each have one
//! owner; the stub calls back into [`pre_dispatch`], which consults the global
//! [`SeamHandlerRegistry`].

use std::ffi::c_void;
use std::ptr::copy_nonoverlapping;
use std::sync::{Arc, OnceLock};

use parking_lot::Mutex;
use simoder_scripting::RETAIL_SIMCITY_EXE_SHA256;
use strum::VariantArray;

use crate::hooks::detour::{emit_entry_jump, verify_entry_jump, verify_stolen_window};
use crate::hooks::handlers::{NativeReturn, PostVerdict, PreVerdict, SeamAbi, SeamHandlerRegistry};
use crate::hooks::relocate::relocate_prologue;
use crate::hooks::relocate_body::relocate_body;
use crate::hooks::seams::RegionSeam;
use crate::hooks::spec::resolve_target;
use crate::hooks::stub_emit::{
    DenyReturn, StubError, emit_override_route_stub, emit_post_stub, emit_pre_stub,
};
use crate::win32_hook_util::{read_bytes_exact, snapshot_loaded_module};
use crate::win32_memory::{PAGE_EXECUTE_READWRITE, PageProtectGuard};
use crate::win32_pointer_slot::with_slot_protection;
use crate::win32_trampoline::TrampolinePage;

/// Widest prologue the installer copies (covers every qualified entry plus ordinary MSVC frames).
const MAX_STOLEN: usize = 32;
/// Space reserved for one `Pre` dispatch stub.
const STUB_CAPACITY: usize = 64;

/// A detour the process installed: enough to restore the site on uninstall.
pub(crate) struct InstalledDetour {
    site_va: u32,
    stolen_len: usize,
    original: Vec<u8>,
    trampoline_va: u32,
    /// Destination written into the site's `E9`; restore verifies the site still targets it.
    hook_va: u32,
}

/// The global `Pre` handler registry the emitted stubs dispatch into.
static HANDLERS: OnceLock<Arc<SeamHandlerRegistry>> = OnceLock::new();
/// Detours installed through [`install_pre_hook`], kept for [`uninstall_hook`].
static INSTALLED: Mutex<Vec<InstalledDetour>> = Mutex::new(Vec::new());

/// What a verified prologue contributes to an install.
struct PreparedDetour {
    site_va: u32,
    stolen_len: usize,
    original: Vec<u8>,
    trampoline_va: u32,
}

/// Read, verify and relocate the seam prologue into a new RW slot of `page`.
fn prepare_trampoline(
    site_va: u32,
    expected_prefix: &[u8],
    min_len: usize,
    page: &mut TrampolinePage,
) -> Result<PreparedDetour, String> {
    let mut window = [0u8; MAX_STOLEN];
    if !read_bytes_exact(site_va as usize, &mut window) {
        return Err(format!("cannot read seam window at 0x{site_va:08X}"));
    }
    verify_stolen_window(expected_prefix, &window)
        .map_err(|err| format!("seam window at 0x{site_va:08X} no longer matches: {err}"))?;
    let trampoline = page.alloc_slice(MAX_STOLEN)?;
    let trampoline_va = trampoline as u32;
    let prologue = relocate_prologue(&window, site_va, trampoline_va, min_len)
        .map_err(|err| format!("cannot relocate prologue at 0x{site_va:08X}: {err}"))?;
    let body = prologue
        .with_return_jump()
        .map_err(|err| format!("cannot build trampoline at 0x{site_va:08X}: {err}"))?;
    if body.len() > MAX_STOLEN {
        return Err(format!(
            "trampoline for 0x{site_va:08X} needs {} bytes (max {MAX_STOLEN})",
            body.len()
        ));
    }
    // SAFETY: `trampoline` is `MAX_STOLEN` committed RW bytes in the process-lifetime page.
    unsafe {
        copy_nonoverlapping(body.as_ptr(), trampoline, body.len());
    }
    Ok(PreparedDetour {
        site_va,
        stolen_len: prologue.stolen_len(),
        original: window[..prologue.stolen_len()].to_vec(),
        trampoline_va,
    })
}

/// Write the `E9 rel32` entry jump to `hook_va` and NOP-pad the rest of the stolen window.
///
/// Live hooks-v2 free entries call this only from the loader bootstrap worker (through
/// [`install_entry_detour_notifying`]); runtime mod install/remove never patches code bytes. The
/// legacy `Pre`/`Post`/`Override` helpers below remain the only other callers.
fn patch_entry(site_va: u32, hook_va: u32, stolen_len: usize) -> Result<(), String> {
    let entry = emit_entry_jump(site_va, hook_va)
        .map_err(|err| format!("cannot encode entry jump at 0x{site_va:08X}: {err}"))?;
    with_slot_protection(|| -> Result<(), String> {
        // SAFETY: `site_va` covers `stolen_len` verified complete instructions.
        let _guard = unsafe {
            PageProtectGuard::enter(site_va as *mut c_void, stolen_len, PAGE_EXECUTE_READWRITE)
        }?;
        // SAFETY: page is writable under `SLOT_PROTECTION`; the guard restores and flushes on drop.
        unsafe {
            copy_nonoverlapping(entry.as_ptr(), site_va as *mut u8, 5);
            for offset in 5..stolen_len {
                *(site_va as *mut u8).add(offset) = 0x90;
            }
        }
        Ok(())
    })
}

/// Install an `E9 rel32` entry detour, notifying the caller of the stock trampoline address before
/// the site is patched.
///
/// `on_trampoline` runs after the trampoline is sealed executable and before the entry jump is
/// written, so a dispatcher that can start executing immediately after the jump always observes the
/// trampoline address. Used by the hooks-v2 free entry adapters for the base/next body; those
/// detours are installed during loader bootstrap and owned by the caller's [`InstalledDetour`]
/// (not the legacy `INSTALLED` uninstall table). They stay dormant for process lifetime; runtime
/// mod install/remove only verifies their `E9` ownership and never restores or re-patches them.
pub(crate) fn install_entry_detour_notifying(
    site_va: u32,
    hook_va: u32,
    expected_prefix: &[u8],
    min_len: usize,
    on_trampoline: impl FnOnce(u32),
) -> Result<InstalledDetour, String> {
    let mut page = TrampolinePage::allocate(4096)?;
    let prepared = prepare_trampoline(site_va, expected_prefix, min_len, &mut page)?;
    page.seal_executable()?;
    on_trampoline(prepared.trampoline_va);
    patch_entry(prepared.site_va, hook_va, prepared.stolen_len)?;
    Ok(InstalledDetour {
        site_va: prepared.site_va,
        stolen_len: prepared.stolen_len,
        original: prepared.original,
        trampoline_va: prepared.trampoline_va,
        hook_va,
    })
}

fn restore_site(detour: &InstalledDetour) -> Result<(), String> {
    let mut current = [0u8; 5];
    if !read_bytes_exact(detour.site_va as usize, &mut current) {
        return Err(format!(
            "cannot read detour site at 0x{:08X}; refusing to restore",
            detour.site_va
        ));
    }
    verify_entry_jump(detour.site_va, &current, detour.hook_va)
        .map_err(|error| format!("refusing to restore detour: {error}"))?;
    with_slot_protection(|| -> Result<(), String> {
        // SAFETY: `site_va` still covers the saved window written by the installer.
        let _guard = unsafe {
            PageProtectGuard::enter(
                detour.site_va as *mut c_void,
                detour.original.len(),
                PAGE_EXECUTE_READWRITE,
            )
        }?;
        // SAFETY: page is writable under `SLOT_PROTECTION`; the guard restores and flushes on drop.
        unsafe {
            copy_nonoverlapping(
                detour.original.as_ptr(),
                detour.site_va as *mut u8,
                detour.original.len(),
            );
        }
        Ok(())
    })
}

/// Shared install body for a dispatch stub: resolve, prepare the trampoline, emit the stub, seal,
/// patch the entry, and record the detour.
fn install_stub_hook(
    seam: RegionSeam,
    handlers: Arc<SeamHandlerRegistry>,
    dispatcher_va: u32,
    build_stub: impl FnOnce(u32, SeamAbi, u32, u32, u32) -> Result<Vec<u8>, StubError>,
) -> Result<(), String> {
    // The emitted stub dispatches into this registry; keep the first one registered.
    let _ = HANDLERS.set(handlers);
    let abi = seam.abi();
    let snapshot = snapshot_loaded_module(Some("SimCity.exe"))
        .map_err(|err| format!("cannot snapshot SimCity.exe: {err}"))?;
    let view = snapshot.as_view();
    let resolved = resolve_target(&view, RETAIL_SIMCITY_EXE_SHA256, &seam.target_spec())
        .map_err(|err| format!("cannot resolve seam '{seam}': {err:?}"))?;
    let site_va = resolved
        .location
        .as_address()
        .ok_or_else(|| format!("seam '{seam}' resolves to a slot"))?;
    let (_rva, prefix) = seam.retail_spec();

    let mut page = TrampolinePage::allocate(4096)?;
    let prepared = prepare_trampoline(site_va, prefix, 5, &mut page)?;
    let stub = page.alloc_slice(STUB_CAPACITY)?;
    let stub_va = stub as u32;
    let stub_bytes = build_stub(
        seam_id(seam),
        abi,
        stub_va,
        dispatcher_va,
        prepared.trampoline_va,
    )
    .map_err(|err| format!("cannot emit dispatch stub for '{seam}': {err}"))?;
    if stub_bytes.len() > STUB_CAPACITY {
        return Err(format!("dispatch stub for '{seam}' is too large"));
    }
    // SAFETY: `stub` is `STUB_CAPACITY` committed RW bytes in the process-lifetime page.
    unsafe {
        copy_nonoverlapping(stub_bytes.as_ptr(), stub, stub_bytes.len());
    }
    // W^X: seal the page executable before the entry can jump into it.
    page.seal_executable()?;
    patch_entry(prepared.site_va, stub_va, prepared.stolen_len)?;
    INSTALLED.lock().push(InstalledDetour {
        site_va: prepared.site_va,
        stolen_len: prepared.stolen_len,
        original: prepared.original,
        trampoline_va: prepared.trampoline_va,
        hook_va: stub_va,
    });
    Ok(())
}

/// Install a `Pre` hook for `seam`.
pub(crate) fn install_pre_hook(
    seam: RegionSeam,
    handlers: Arc<SeamHandlerRegistry>,
) -> Result<(), String> {
    install_stub_hook(
        seam,
        handlers,
        pre_dispatch as *const () as u32,
        |seam_id, abi, stub_va, dispatcher_va, trampoline_va| {
            let deny = deny_for(abi).ok_or(StubError::UnverifiedAbi)?;
            emit_pre_stub(seam_id, abi, deny, stub_va, dispatcher_va, trampoline_va)
        },
    )
}

/// Install a `Post` hook for `seam`.
pub(crate) fn install_post_hook(
    seam: RegionSeam,
    handlers: Arc<SeamHandlerRegistry>,
) -> Result<(), String> {
    install_stub_hook(
        seam,
        handlers,
        post_dispatch as *const () as u32,
        emit_post_stub,
    )
}

/// Install an `Override` hook for `seam`: the relocated method body runs on the private instance
/// `*grid_slot_va` when the caller's `this` is `*owner_slot_va`, otherwise the stock trampoline runs.
///
/// `method_len` is the verified byte length of the retail method (from clean-room RE); the body is
/// copied, relocated by [`relocate_body`] and reached through a private instance the caller owns.
pub(crate) fn install_override_hook(
    seam: RegionSeam,
    method_len: usize,
    owner_slot_va: u32,
    grid_slot_va: u32,
) -> Result<(), String> {
    let abi = seam.abi();
    if !abi.is_known() {
        return Err(format!(
            "seam '{seam}' has an unverified calling convention; refusing an Override"
        ));
    }
    let snapshot = snapshot_loaded_module(Some("SimCity.exe"))
        .map_err(|err| format!("cannot snapshot SimCity.exe: {err}"))?;
    let view = snapshot.as_view();
    let resolved = resolve_target(&view, RETAIL_SIMCITY_EXE_SHA256, &seam.target_spec())
        .map_err(|err| format!("cannot resolve seam '{seam}': {err:?}"))?;
    let site_va = resolved
        .location
        .as_address()
        .ok_or_else(|| format!("seam '{seam}' resolves to a slot"))?;
    let (_rva, prefix) = seam.retail_spec();

    // Read and verify the whole retail method.
    let mut method = vec![0u8; method_len];
    if !read_bytes_exact(site_va as usize, &mut method) {
        return Err(format!("cannot read method at 0x{site_va:08X}"));
    }
    verify_stolen_window(prefix, &method)
        .map_err(|err| format!("method at 0x{site_va:08X} no longer matches: {err}"))?;

    let mut page = TrampolinePage::allocate(4096 + method_len)?;
    // 1. The relocated full body (the `Override` target).
    let private = page.alloc_slice(method_len)?;
    let private_va = private as u32;
    let body = relocate_body(&method, site_va, private_va, &[])
        .map_err(|err| format!("cannot relocate method at 0x{site_va:08X}: {err}"))?;
    if body.bytes().len() > method_len {
        return Err(format!(
            "relocated method at 0x{site_va:08X} needs {} bytes (max {method_len})",
            body.bytes().len()
        ));
    }
    // SAFETY: `private` is `method_len` committed RW bytes in the process-lifetime page.
    unsafe {
        copy_nonoverlapping(body.bytes().as_ptr(), private, body.bytes().len());
    }
    // 2. The stock trampoline (relocated prologue + jump back to the un-stolen site).
    let prepared = prepare_trampoline(site_va, prefix, 5, &mut page)?;
    // 3. The routing stub.
    let stub = page.alloc_slice(STUB_CAPACITY)?;
    let stub_va = stub as u32;
    let stub_bytes = emit_override_route_stub(
        stub_va,
        owner_slot_va,
        grid_slot_va,
        private_va,
        prepared.trampoline_va,
    )
    .map_err(|err| format!("cannot emit Override route stub for '{seam}': {err}"))?;
    if stub_bytes.len() > STUB_CAPACITY {
        return Err(format!("Override route stub for '{seam}' is too large"));
    }
    // SAFETY: `stub` is `STUB_CAPACITY` committed RW bytes in the process-lifetime page.
    unsafe {
        copy_nonoverlapping(stub_bytes.as_ptr(), stub, stub_bytes.len());
    }
    // 4. Seal executable before the entry jumps in, then patch the entry.
    page.seal_executable()?;
    patch_entry(prepared.site_va, stub_va, prepared.stolen_len)?;
    INSTALLED.lock().push(InstalledDetour {
        site_va: prepared.site_va,
        stolen_len: prepared.stolen_len,
        original: prepared.original,
        trampoline_va: prepared.trampoline_va,
        hook_va: stub_va,
    });
    Ok(())
}

/// Remove the detour installed for `seam`, if one is recorded.
pub(crate) fn uninstall_hook(seam: RegionSeam) -> Result<(), String> {
    let site = seam_site(seam);
    let record = {
        let mut installed = INSTALLED.lock();
        let Some(index) = installed.iter().position(|d| d.site_va == site) else {
            return Ok(());
        };
        installed.remove(index)
    };
    restore_site(&record).inspect_err(|_| {
        // Keep the install record when the site was re-pointed or reverted so a later attempt can
        // observe the foreign writer instead of losing ownership information.
        INSTALLED.lock().push(InstalledDetour {
            site_va: record.site_va,
            stolen_len: record.stolen_len,
            original: record.original.clone(),
            trampoline_va: record.trampoline_va,
            hook_va: record.hook_va,
        });
    })
}

fn seam_site(seam: RegionSeam) -> u32 {
    let Ok(snapshot) = snapshot_loaded_module(Some("SimCity.exe")) else {
        return 0;
    };
    let view = snapshot.as_view();
    resolve_target(&view, RETAIL_SIMCITY_EXE_SHA256, &seam.target_spec())
        .ok()
        .and_then(|resolved| resolved.location.as_address())
        .unwrap_or(0)
}

fn deny_for(abi: SeamAbi) -> Option<DenyReturn> {
    match abi {
        SeamAbi::ThiscallVoid { .. } | SeamAbi::CdeclVoid { .. } => Some(DenyReturn::Void),
        SeamAbi::ThiscallEax { .. } | SeamAbi::StdcallEax { .. } => Some(DenyReturn::Eax(0)),
        SeamAbi::ThiscallSt0 { .. } => Some(DenyReturn::St0Zero),
        // A 64-bit `EDX:EAX` deny needs both registers set; keep it fail-closed until needed.
        SeamAbi::ThiscallEdxEax { .. } | SeamAbi::CdeclF64 | SeamAbi::Unknown => None,
    }
}

fn seam_id(seam: RegionSeam) -> u32 {
    RegionSeam::VARIANTS
        .iter()
        .position(|candidate| *candidate == seam)
        .map(|index| index as u32)
        .unwrap_or(u32::MAX)
}

fn seam_from_id(id: u32) -> Option<RegionSeam> {
    RegionSeam::VARIANTS.get(id as usize).copied()
}

/// The fixed-signature dispatcher the emitted `Pre` stubs call: `0` = allow, `1` = deny.
extern "C" fn pre_dispatch(seam_id: u32) -> u32 {
    let Some(seam) = seam_from_id(seam_id) else {
        return 0;
    };
    let Some(handlers) = HANDLERS.get() else {
        return 0;
    };
    let Some(handler) = handlers.get(seam) else {
        return 0;
    };
    match handler.pre(crate::hooks::EngineSeam::Region(seam)) {
        PreVerdict::Allow => 0,
        PreVerdict::Deny => 1,
    }
}

/// The fixed-signature dispatcher the emitted `Post` stubs call: returns the value to use (the
/// stock `EAX`, or a replacement chosen by the handler).
extern "C" fn post_dispatch(seam_id: u32, result: u32) -> u32 {
    let Some(seam) = seam_from_id(seam_id) else {
        return result;
    };
    let Some(handlers) = HANDLERS.get() else {
        return result;
    };
    let Some(handler) = handlers.get(seam) else {
        return result;
    };
    let native = NativeReturn::ThiscallEdxEax {
        low: result,
        high: 0,
    };
    match handler.post(crate::hooks::EngineSeam::Region(seam), native) {
        PostVerdict::Keep => result,
        PostVerdict::Replace(NativeReturn::ThiscallEdxEax { low, .. }) => low,
        _ => result,
    }
}
