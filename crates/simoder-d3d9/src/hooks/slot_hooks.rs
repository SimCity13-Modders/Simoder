#![allow(unsafe_code)]

//! Generic native mechanism for verified [`crate::hooks::spec::InstallKind::PointerSlot`] overrides and
//! [`crate::hooks::spec::InstallKind::DataSlot`] atomic read/write leases.
//!
//! This module contains zero mod-specific fix logic: it binds the chain runtime to a verified
//! pointer-slot ABI trampoline, performs fail-closed retail verification using
//! [`crate::hooks::domains::clock::ResolvedClockSeams`], and provides atomic `f64` data-slot
//! accessors via [`std::sync::atomic::AtomicU64`]. Multiple owners share the pointer-slot chain
//! through [`crate::hooks::HookRegistry`]; the emitted trampoline enters that chain with the stock
//! callback as the base body.

use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::hooks::chain::BaseInvoker;
use crate::hooks::frame::HookFrame;
#[cfg(all(windows, target_arch = "x86"))]
use crate::hooks::targets;
#[cfg(not(all(windows, target_arch = "x86", not(test))))]
use crate::hooks::types::EngineSeam;
use crate::hooks::value::{HookFault, NativeValue};

/// Stored original `SimCity.exe` appTimeCallback address while the pointer-slot override is armed.
static ORIGINAL_F64_FN: AtomicUsize = AtomicUsize::new(0);

/// Read the current Windows UTC system time as `(dwLowDateTime, dwHighDateTime)`.
#[cfg(windows)]
pub(crate) fn system_time_as_filetime() -> (u32, u32) {
    let mut ft = windows_sys::Win32::Foundation::FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    // SAFETY: `ft` is a valid stack-allocated `FILETIME` out-parameter.
    unsafe {
        windows_sys::Win32::System::SystemInformation::GetSystemTimeAsFileTime(&mut ft);
    }
    (ft.dwLowDateTime, ft.dwHighDateTime)
}

thread_local! {
    static IN_SLOT_CALLBACK: Cell<bool> = const { Cell::new(false) };
}

/// RAII re-entrancy guard ensuring `IN_SLOT_CALLBACK` always resets on exit.
#[cfg_attr(any(not(all(windows, target_arch = "x86")), test), allow(dead_code))]
struct ReentrancyGuard;

impl Drop for ReentrancyGuard {
    /// Clear the thread-local re-entrancy flag.
    fn drop(&mut self) {
        IN_SLOT_CALLBACK.with(|flag| flag.set(false));
    }
}

/// Invoke the verified stock `appTimeCallback` at `addr`.
#[cfg(all(windows, target_arch = "x86"))]
#[cfg_attr(test, allow(dead_code))]
fn call_stock_f64(addr: usize) -> f64 {
    // SAFETY: `addr` is the verified `SimCity.exe` appTimeCallback address
    // (`double (__cdecl *)(void)`), either cached from a successful slot install or freshly probed.
    let func: unsafe extern "C" fn() -> f64 = unsafe { std::mem::transmute(addr) };
    unsafe { func() }
}

/// Resolve the stock `appTimeCallback` on demand: cached after a verified install, otherwise probed
/// and verified against the loaded SimCity.exe and EAWebKit.dll build hashes and bytes.
///
/// Outside the shipped x86 backend no stock callback can be verified, so callers receive an
/// explicit error instead of a fabricated `0.0`.
fn verified_stock_f64() -> Result<f64, String> {
    #[cfg(all(windows, target_arch = "x86", not(test)))]
    {
        let orig = ORIGINAL_F64_FN.load(Ordering::Acquire);
        if orig != 0 {
            return Ok(call_stock_f64(orig));
        }
        let seams = live::probe_and_verify_clock_seams()?;
        Ok(call_stock_f64(seams.simcity_callback_va as usize))
    }
    #[cfg(not(all(windows, target_arch = "x86", not(test))))]
    {
        Err("clock stock callback is only available on the x86 release build".into())
    }
}

/// Return the stock value for a non-faulted clock invocation while the slot is armed.
///
/// Used for the base body and for re-entrant slot dispatch; an override fault never reaches this
/// path and returns the neutral `0.0` instead ([`clock_outcome_f64`]).
#[cfg_attr(any(not(all(windows, target_arch = "x86")), test), allow(dead_code))]
fn fallback_f64() -> f64 {
    #[cfg(all(windows, target_arch = "x86"))]
    {
        let orig = ORIGINAL_F64_FN.load(Ordering::Acquire);
        if orig != 0 {
            return call_stock_f64(orig);
        }
    }
    0.0
}

/// Build the original-body invoker registered for GetFunction and override next() on the clock slot.
///
/// The invoker resolves the verified stock callback on demand, so `GetFunction` before any hook is
/// installed and after the last hook is removed returns the real stock time (or an explicit
/// [`HookFault::TargetUnavailable`] when verification is unavailable), never a silent `0.0`.
pub(crate) fn base_invoker_for_clock() -> BaseInvoker {
    Arc::new(|frame: &mut HookFrame| -> Result<(), HookFault> {
        let value = verified_stock_f64().map_err(|reason| {
            HookFault::TargetUnavailable(format!("clock stock callback unavailable: {reason}"))
        })?;
        frame.set_body_return(NativeValue::F64(value))
    })
}

/// Translate a completed clock chain outcome to the native `f64` return.
///
/// Override/chain faults fail closed to the neutral `0.0` (never the stock callback), and a
/// non-finite result is also replaced by `0.0`. Pre/body/post success returns the chained value.
#[cfg_attr(not(all(windows, target_arch = "x86")), allow(dead_code))]
pub(crate) fn clock_outcome_f64(outcome: &crate::hooks::chain::DispatchOutcome) -> f64 {
    if outcome.fatal.is_some() {
        return 0.0;
    }
    match outcome.frame.get_return() {
        Some(NativeValue::F64(value)) if value.is_finite() => value,
        _ => 0.0,
    }
}

/// Dispatch one `cdecl f64` pointer-slot invocation through the shared clock chain.
#[cfg(all(windows, target_arch = "x86"))]
#[cfg_attr(test, allow(dead_code))]
fn dispatch_clock_f64() -> f64 {
    let Some(target) = targets::target_descriptor(targets::ids::CLOCK_TIME_CALLBACK_SLOT) else {
        return fallback_f64();
    };
    let Ok(frame) = HookFrame::no_args(target, 0) else {
        return fallback_f64();
    };
    let entered = IN_SLOT_CALLBACK.with(|flag| {
        if flag.get() {
            false
        } else {
            flag.set(true);
            true
        }
    });
    if !entered {
        return fallback_f64();
    }
    let _guard = ReentrancyGuard;
    let outcome = crate::hooks::global_hook_registry().dispatch_with(
        targets::ids::CLOCK_TIME_CALLBACK_SLOT,
        frame,
        |frame: &mut HookFrame| {
            let value = verified_stock_f64().map_err(|reason| {
                HookFault::TargetUnavailable(format!("clock stock callback unavailable: {reason}"))
            })?;
            frame.set_body_return(NativeValue::F64(value))
        },
    );
    clock_outcome_f64(&outcome)
}

/// Generic `double (__cdecl *)(void)` native trampoline forwarding calls to the shared chain.
#[cfg(all(windows, target_arch = "x86"))]
#[cfg_attr(test, allow(dead_code))]
pub(crate) extern "C" fn cdecl_f64_trampoline() -> f64 {
    dispatch_clock_f64()
}

/// Check whether `seam` is currently loaded, initialized, and passes retail verification.
#[cfg(not(all(windows, target_arch = "x86", not(test))))]
pub(crate) fn is_seam_ready(seam: EngineSeam) -> bool {
    match seam {
        EngineSeam::Region(_) => crate::hooks::bootstrap_ready(),
        EngineSeam::Traffic(_) | EngineSeam::Clock(_) => false,
    }
}

/// Ensure a live `PointerSlot` still points to Simoder's trampoline, re-applying it if needed.
#[cfg(not(all(windows, target_arch = "x86", not(test))))]
pub(crate) fn ensure_pointer_slot(_seam: EngineSeam) -> Result<bool, String> {
    Ok(false)
}

/// Read an `f64` from a verified [`crate::hooks::spec::InstallKind::DataSlot`] seam.
#[cfg(not(all(windows, target_arch = "x86", not(test))))]
pub(crate) fn read_f64_slot(seam: EngineSeam) -> Result<f64, String> {
    Err(format!(
        "native DataSlot read for seam '{seam}' is only available on the x86 release build"
    ))
}

/// Write a finite `f64` into a verified [`crate::hooks::spec::InstallKind::DataSlot`] seam.
#[cfg(not(all(windows, target_arch = "x86", not(test))))]
pub(crate) fn write_f64_slot(seam: EngineSeam, _value: f64) -> Result<(), String> {
    Err(format!(
        "native DataSlot write for seam '{seam}' is only available on the x86 release build"
    ))
}

/// Restore any live `PointerSlot` overrides during DLL unload.
#[cfg(not(all(windows, target_arch = "x86", not(test))))]
#[cfg_attr(any(not(all(windows, target_arch = "x86")), test), allow(dead_code))]
pub(crate) fn shutdown() {
    ORIGINAL_F64_FN.store(0, Ordering::Release);
}

#[cfg(all(windows, target_arch = "x86", not(test)))]
mod live {
    use std::ffi::{OsStr, OsString, c_void};
    use std::fs::File;
    use std::io::Read as _;
    use std::mem::size_of;
    use std::os::windows::ffi::OsStringExt;
    use std::path::PathBuf;
    use std::ptr::null;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU64, Ordering};

    use parking_lot::Mutex;
    use simoder_core::{Digest, Sha256, hex};
    use windows_sys::Win32::Foundation::HMODULE;
    use windows_sys::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleW};
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READWRITE, PAGE_EXECUTE_WRITECOPY,
        PAGE_GUARD, PAGE_READWRITE, PAGE_WRITECOPY, VirtualQuery,
    };

    use super::{ORIGINAL_F64_FN, cdecl_f64_trampoline};
    use crate::hooks::domains::clock::{
        ClockSeam, EAWEBKIT_CURRENT_TIME_ORIG, EAWEBKIT_CURRENT_TIME_RVA,
        EAWEBKIT_TIME_CALLBACK_SLOT_RVA, ResolvedClockSeams, SIMCITY_TIME_CALLBACK_ORIG,
        SIMCITY_TIME_CALLBACK_RVA,
    };
    use crate::hooks::registry::TargetInstaller;
    use crate::hooks::targets::{self, TargetDescriptor};
    use crate::hooks::types::EngineSeam;
    use crate::win32_cstr::to_wide_null;
    use crate::win32_hook_util::{read_bytes_exact, read_struct};
    use crate::win32_pointer_slot::compare_exchange_pointer_slot;

    #[derive(Default)]
    struct CachedModuleDigests {
        simcity: Option<(u32, String)>,
        eawebkit: Option<(u32, String)>,
    }

    #[derive(Default)]
    struct LiveClockState {
        seams: Option<ResolvedClockSeams>,
        pointer_installed: bool,
        data_installed: bool,
    }

    static DIGEST_CACHE: OnceLock<Mutex<CachedModuleDigests>> = OnceLock::new();
    static LIVE_STATE: OnceLock<Mutex<LiveClockState>> = OnceLock::new();

    /// Return the global module SHA-256 cache.
    fn digest_cache() -> &'static Mutex<CachedModuleDigests> {
        DIGEST_CACHE.get_or_init(|| Mutex::new(CachedModuleDigests::default()))
    }

    /// Return the global live clock-slot state mutex.
    fn live_state() -> &'static Mutex<LiveClockState> {
        LIVE_STATE.get_or_init(|| Mutex::new(LiveClockState::default()))
    }

    /// Query a loaded PE module handle (`None` for the host `.exe`) and its `u32` base address.
    fn query_module_handle(module_name: Option<&str>) -> Option<(HMODULE, u32)> {
        // SAFETY: Passes a NUL-terminated UTF-16 string or NULL to `GetModuleHandleW`.
        let handle = unsafe {
            match module_name {
                Some(name) => {
                    let wide = to_wide_null(OsStr::new(name)).ok()?;
                    GetModuleHandleW(wide.as_ptr())
                }
                None => GetModuleHandleW(null()),
            }
        };
        if handle.is_null() {
            return None;
        }
        let base = u32::try_from(handle as usize).ok()?;
        Some((handle, base))
    }

    /// Resolve the on-disk path of `module` via `GetModuleFileNameW` and compute its SHA-256 digest.
    fn hash_module_on_disk(module: HMODULE) -> Result<String, String> {
        let mut buf = vec![0u16; 1024];
        loop {
            // SAFETY: `buf` is a writable UTF-16 buffer of `buf.len()` code units.
            let len = unsafe { GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) };
            if len == 0 {
                return Err("GetModuleFileNameW failed for loaded module".into());
            }
            if (len as usize) < buf.len() {
                buf.truncate(len as usize);
                break;
            }
            if buf.len() >= 32 * 1024 {
                return Err("module path exceeded 32768 UTF-16 code units".into());
            }
            buf.resize(buf.len() * 2, 0);
        }
        let path = PathBuf::from(OsString::from_wide(&buf));
        let mut file = File::open(&path)
            .map_err(|e| format!("failed to open '{}' for SHA-256 check: {e}", path.display()))?;
        let mut hasher = Sha256::new();
        let mut chunk = [0u8; 64 * 1024];
        loop {
            let n = file
                .read(&mut chunk)
                .map_err(|e| format!("failed to read '{}': {e}", path.display()))?;
            if n == 0 {
                break;
            }
            hasher.update(&chunk[..n]);
        }
        Ok(hex::encode(hasher.finalize()))
    }

    /// Return the cached or freshly computed SHA-256 hex digest for `module` at `base`.
    fn cached_module_sha256(
        is_eawebkit: bool,
        module: HMODULE,
        base: u32,
    ) -> Result<String, String> {
        {
            let guard = digest_cache().lock();
            let cached = if is_eawebkit {
                &guard.eawebkit
            } else {
                &guard.simcity
            };
            if let Some((cached_base, sha)) = cached
                && *cached_base == base
            {
                return Ok(sha.clone());
            }
        }
        let sha = hash_module_on_disk(module)?;
        let mut guard = digest_cache().lock();
        if is_eawebkit {
            guard.eawebkit = Some((base, sha.clone()));
        } else {
            guard.simcity = Some((base, sha.clone()));
        }
        Ok(sha)
    }

    /// Read `OptionalHeader.SizeOfImage` from a loaded PE32 module header.
    fn read_pe32_image_size(base: u32) -> Result<u32, String> {
        let mut dos = [0u8; 64];
        if !read_bytes_exact(base as usize, &mut dos) || dos[0..2] != *b"MZ" {
            return Err("invalid DOS header while reading SizeOfImage".into());
        }
        let e_lfanew = u32::from_le_bytes([dos[0x3C], dos[0x3D], dos[0x3E], dos[0x3F]]);
        let nt_va = base
            .checked_add(e_lfanew)
            .ok_or_else(|| "PE header e_lfanew overflow".to_string())?;
        let mut nt = [0u8; 0x54];
        if !read_bytes_exact(nt_va as usize, &mut nt) || nt[0..4] != [b'P', b'E', 0, 0] {
            return Err("invalid NT PE signature while reading SizeOfImage".into());
        }
        Ok(u32::from_le_bytes([nt[0x50], nt[0x51], nt[0x52], nt[0x53]]))
    }

    /// Probe `SimCity.exe` and `EAWebKit.dll` and return verified [`ResolvedClockSeams`].
    pub(super) fn probe_and_verify_clock_seams() -> Result<ResolvedClockSeams, String> {
        let Some((wk_handle, wk_base)) = query_module_handle(Some("EAWebKit.dll")) else {
            return Err("EAWebKit.dll is not loaded yet".into());
        };
        let slot_va = wk_base
            .checked_add(EAWEBKIT_TIME_CALLBACK_SLOT_RVA)
            .ok_or_else(|| "EAWebKit callback slot VA overflow".to_string())?;
        let current_cb = read_struct::<u32>(slot_va as usize)
            .ok_or_else(|| "EAWebKit callback slot is unreadable".to_string())?;
        if current_cb == 0 {
            return Err("EAWebKit appTimeCallback slot is still null".into());
        }

        let Some((exe_handle, exe_base)) = query_module_handle(None) else {
            return Err("main executable handle unavailable".into());
        };
        let simcity_sha = cached_module_sha256(false, exe_handle, exe_base)?;
        let eawebkit_sha = cached_module_sha256(true, wk_handle, wk_base)?;
        let eawebkit_image_size = read_pe32_image_size(wk_base)?;

        let cb_va = exe_base
            .checked_add(SIMCITY_TIME_CALLBACK_RVA)
            .ok_or_else(|| "SimCity callback VA overflow".to_string())?;
        let ct_va = wk_base
            .checked_add(EAWEBKIT_CURRENT_TIME_RVA)
            .ok_or_else(|| "EAWebKit currentTime VA overflow".to_string())?;

        let mut cb_bytes = [0u8; SIMCITY_TIME_CALLBACK_ORIG.len()];
        if !read_bytes_exact(cb_va as usize, &mut cb_bytes) {
            return Err("failed to read SimCity.exe appTimeCallback bytes".into());
        }
        // When the loader's dormant clock free-entry adapter is armed, the callback entry is
        // `E9 rel32` + five NOPs + the original tail. The exact loader-owned `E9` target and
        // bootstrap state are verified through the single hooks-v2 ownership checker; wrapped or
        // foreign targets fail closed here instead of being treated as "not armed".
        if crate::hooks::domains::clock::simcity_time_callback_adapter_target(&cb_bytes, cb_va)
            .is_some()
        {
            crate::hooks::x86::verify_clock_free_entry().map_err(|error| {
                format!("SimCity callback adapter is not loader-owned: {error}")
            })?;
        }
        let mut ct_bytes = [0u8; EAWEBKIT_CURRENT_TIME_ORIG.len()];
        if !read_bytes_exact(ct_va as usize, &mut ct_bytes) {
            return Err("failed to read EAWebKit.dll WTF::currentTime bytes".into());
        }

        ResolvedClockSeams::resolve_retail(
            &simcity_sha,
            exe_base,
            &cb_bytes,
            &eawebkit_sha,
            wk_base,
            eawebkit_image_size,
            &ct_bytes,
        )
    }

    /// Verify that `addr` points to a committed, non-guard, writable 8-byte aligned cell.
    fn is_writable_qword(addr: u32) -> bool {
        if !addr.is_multiple_of(8) {
            return false;
        }
        let mut info = MEMORY_BASIC_INFORMATION::default();
        // SAFETY: Queries virtual memory metadata for `addr` in the current process.
        let queried = unsafe {
            VirtualQuery(
                addr as *const c_void,
                &mut info,
                size_of::<MEMORY_BASIC_INFORMATION>(),
            )
        };
        if queried != size_of::<MEMORY_BASIC_INFORMATION>() {
            return false;
        }
        let base_prot = info.Protect & 0xFF;
        let writable = matches!(
            base_prot,
            PAGE_READWRITE | PAGE_WRITECOPY | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY
        );
        info.State == MEM_COMMIT && (info.Protect & PAGE_GUARD) == 0 && writable
    }

    /// Native installer for `HookRegistry` handling `PointerSlot` `Override` and `DataSlot` `Data`.
    pub(crate) struct SlotHookInstaller;

    impl TargetInstaller for SlotHookInstaller {
        /// Verify and install the native slot state for one mod-facing target.
        fn install_target(&self, target: &'static TargetDescriptor) -> Result<(), String> {
            match target.id {
                targets::ids::CLOCK_TIME_CALLBACK_SLOT => {
                    let seams = probe_and_verify_clock_seams()?;
                    let replacement = cdecl_f64_trampoline as *const () as usize;
                    let expected = seams.simcity_callback_va as usize;
                    ORIGINAL_F64_FN.store(expected, Ordering::Release);
                    // SAFETY: `seams.eawebkit_callback_slot_va` is verified in `EAWebKit.dll`, and
                    // `cdecl_f64_trampoline` lives in pinned `simoder_d3d9.dll`.
                    let exchange = unsafe {
                        compare_exchange_pointer_slot(
                            seams.eawebkit_callback_slot_va as usize,
                            expected,
                            replacement,
                        )
                    }
                    .map_err(|e| {
                        ORIGINAL_F64_FN.store(0, Ordering::Release);
                        e.to_string()
                    })?;

                    if exchange.previous != expected && exchange.previous != replacement {
                        ORIGINAL_F64_FN.store(0, Ordering::Release);
                        return Err(format!(
                            "unexpected target 0x{:08X} in target '{}' (expected 0x{:08X})",
                            exchange.previous, target.id, expected
                        ));
                    }
                    let mut guard = live_state().lock();
                    guard.seams = Some(seams);
                    guard.pointer_installed = true;
                    Ok(())
                }
                targets::ids::CLOCK_LAST_TIME => {
                    let seams = probe_and_verify_clock_seams()?;
                    if !is_writable_qword(seams.eawebkit_last_time_va) {
                        return Err(format!(
                            "DataSlot '{}' is not writable qword memory",
                            target.id
                        ));
                    }
                    let mut guard = live_state().lock();
                    guard.seams = Some(seams);
                    guard.data_installed = true;
                    Ok(())
                }
                other => Err(format!(
                    "target '{other}' is not a clock slot target owned by SlotHookInstaller"
                )),
            }
        }

        /// Restore a PointerSlot override or release a DataSlot lease when no mod nodes remain.
        fn uninstall_target(&self, target: &'static TargetDescriptor) -> Result<(), String> {
            match target.id {
                targets::ids::CLOCK_TIME_CALLBACK_SLOT => {
                    let mut guard = live_state().lock();
                    if guard.pointer_installed {
                        let Some(seams) = guard.seams else {
                            return Err(format!(
                                "clock slot state is missing its verified seams for '{}'",
                                target.id
                            ));
                        };
                        let current = cdecl_f64_trampoline as *const () as usize;
                        let stock = seams.simcity_callback_va as usize;
                        // SAFETY: Restores the verified stock callback only if still holding our trampoline.
                        let exchange = unsafe {
                            compare_exchange_pointer_slot(
                                seams.eawebkit_callback_slot_va as usize,
                                current,
                                stock,
                            )
                        }
                        .map_err(|error| {
                            format!("failed to restore clock callback slot: {error}")
                        })?;
                        if exchange.previous != current && exchange.previous != stock {
                            return Err(format!(
                                "clock callback slot holds unexpected target 0x{:08X} while restoring (expected 0x{:08X} or stock 0x{:08X})",
                                exchange.previous, current, stock
                            ));
                        }
                    }
                    guard.pointer_installed = false;
                    // Keep the verified stock address cached: in-flight overrides may still call
                    // next() after the slot is restored, and GetFunction resolves it on demand.
                    Ok(())
                }
                targets::ids::CLOCK_LAST_TIME => {
                    live_state().lock().data_installed = false;
                    Ok(())
                }
                _ => Ok(()),
            }
        }

        /// Verify a live pointer slot still points to our trampoline, re-applying it if reverted.
        fn ensure_target(&self, target: &'static TargetDescriptor) -> Result<bool, String> {
            match target.id {
                targets::ids::CLOCK_TIME_CALLBACK_SLOT => {
                    ensure_pointer_slot(EngineSeam::Clock(ClockSeam::ClockEaWebKitTimeCallbackSlot))
                }
                other => Err(format!("target '{other}' is not a live PointerSlot")),
            }
        }
    }

    /// Probe and verify the retail clock seams, returning their live virtual addresses.
    pub(crate) fn probe_clock_seams() -> Result<ResolvedClockSeams, String> {
        probe_and_verify_clock_seams()
    }

    /// Check whether `seam` is currently loaded, initialized, and passes retail verification.
    ///
    /// Delegates to the hooks-v2 x86 layer, which combines the region bootstrap/loader-entry state,
    /// verified traffic sites and the clock slot probe.
    pub(crate) fn is_seam_ready(seam: EngineSeam) -> bool {
        crate::hooks::x86::is_seam_ready(seam)
    }

    /// Ensure a live `PointerSlot` still points to Simoder's trampoline, re-applying if reverted.
    pub(crate) fn ensure_pointer_slot(seam: EngineSeam) -> Result<bool, String> {
        if seam != EngineSeam::Clock(ClockSeam::ClockEaWebKitTimeCallbackSlot) {
            return Err(format!("seam '{seam}' is not a live PointerSlot"));
        }
        let guard = live_state().lock();
        let Some(seams) = guard.seams else {
            return Err(format!("seam '{seam}' is not installed"));
        };
        if !guard.pointer_installed {
            return Err(format!("seam '{seam}' is not installed"));
        }
        let current = read_struct::<u32>(seams.eawebkit_callback_slot_va as usize)
            .ok_or_else(|| "PointerSlot became unreadable".to_string())?;
        let trampoline = cdecl_f64_trampoline as *const () as usize;
        if current as usize == trampoline {
            return Ok(false);
        }
        let expected = seams.simcity_callback_va as usize;
        if current as usize == expected {
            // SAFETY: Re-applies the pinned trampoline if the game re-wrote stock callback.
            let ex = unsafe {
                compare_exchange_pointer_slot(
                    seams.eawebkit_callback_slot_va as usize,
                    expected,
                    trampoline,
                )
            }
            .map_err(|e| e.to_string())?;
            return Ok(ex.previous == expected);
        }
        Ok(false)
    }

    /// Atomically read an `f64` from a verified `DataSlot`.
    pub(crate) fn read_f64_slot(seam: EngineSeam) -> Result<f64, String> {
        if seam != EngineSeam::Clock(ClockSeam::ClockEaWebKitLastTime) {
            return Err(format!("seam '{seam}' is not a readable f64 DataSlot"));
        }
        let guard = live_state().lock();
        let Some(seams) = guard.seams else {
            return Err(format!("DataSlot '{seam}' is not installed"));
        };
        if !guard.data_installed || !is_writable_qword(seams.eawebkit_last_time_va) {
            return Err(format!("DataSlot '{seam}' is unavailable"));
        }
        let ptr = seams.eawebkit_last_time_va as *mut u64;
        // SAFETY: `eawebkit_last_time_va` is 8-byte aligned and verified committed memory.
        let bits = unsafe { AtomicU64::from_ptr(ptr).load(Ordering::Acquire) };
        Ok(f64::from_bits(bits))
    }

    /// Atomically write a finite `f64` into a verified `DataSlot`.
    pub(crate) fn write_f64_slot(seam: EngineSeam, value: f64) -> Result<(), String> {
        if !value.is_finite() {
            return Err("DataSlot write value must be finite".into());
        }
        if seam != EngineSeam::Clock(ClockSeam::ClockEaWebKitLastTime) {
            return Err(format!("seam '{seam}' is not a writable f64 DataSlot"));
        }
        let guard = live_state().lock();
        let Some(seams) = guard.seams else {
            return Err(format!("DataSlot '{seam}' is not installed"));
        };
        if !guard.data_installed || !is_writable_qword(seams.eawebkit_last_time_va) {
            return Err(format!("DataSlot '{seam}' is unavailable"));
        }
        let ptr = seams.eawebkit_last_time_va as *mut u64;
        // SAFETY: `eawebkit_last_time_va` is 8-byte aligned and verified committed memory.
        unsafe { AtomicU64::from_ptr(ptr).store(value.to_bits(), Ordering::Release) };
        Ok(())
    }

    /// Restore hooks-owned entry detours, the vtable chain slot and both clock slots on shutdown.
    pub(crate) fn shutdown() {
        crate::hooks::x86::shutdown();
    }
}

#[cfg(all(windows, target_arch = "x86", not(test)))]
pub(crate) use live::{
    SlotHookInstaller, ensure_pointer_slot, is_seam_ready, probe_clock_seams, read_f64_slot,
    shutdown, write_f64_slot,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::chain::FnHookCallback;
    use crate::hooks::domains::clock::ClockSeam;
    use crate::hooks::registry::HookRegistry;
    use crate::hooks::targets::{ids, target_descriptor};
    use crate::hooks::types::{EngineSeam, HookDescriptor, HookKind, HookOwner, OwnerOrigin};
    use crate::hooks::value::CallbackOutcome;

    fn clock_owner() -> HookOwner {
        HookOwner::with_origin("clock.tests", 1, OwnerOrigin::Script).expect("owner")
    }

    fn clock_frame() -> HookFrame {
        let target = target_descriptor(ids::CLOCK_TIME_CALLBACK_SLOT).expect("clock target");
        HookFrame::no_args(target, 0).expect("clock frame")
    }

    #[test]
    fn clock_override_fault_returns_neutral_zero_and_never_stock() {
        let registry = HookRegistry::without_installer();
        let mut descriptor = HookDescriptor::new(
            EngineSeam::Clock(ClockSeam::ClockEaWebKitTimeCallbackSlot),
            HookKind::Override,
            clock_owner(),
        );
        descriptor.key = Some("broken".into());
        descriptor.callback = Some(Arc::new(FnHookCallback::new(
            |_kind: HookKind, _ctx: &mut crate::hooks::chain::HookContext| {
                Err(HookFault::Callback("broken override".into()))
            },
        )));
        registry.install(descriptor).expect("override installs");

        let stock_calls = Arc::new(AtomicUsize::new(0));
        let calls = Arc::clone(&stock_calls);
        let outcome = registry.dispatch_with(
            ids::CLOCK_TIME_CALLBACK_SLOT,
            clock_frame(),
            move |frame: &mut HookFrame| {
                calls.fetch_add(1, Ordering::SeqCst);
                frame.set_body_return(NativeValue::F64(123.0))
            },
        );
        assert!(outcome.fatal.is_some(), "override fault is fatal");
        assert_eq!(stock_calls.load(Ordering::SeqCst), 0, "stock never ran");
        assert_eq!(
            clock_outcome_f64(&outcome),
            0.0,
            "faulted clock override returns neutral zero"
        );
    }

    #[test]
    fn clock_successful_chain_returns_the_chained_value() {
        let registry = HookRegistry::without_installer();
        let mut descriptor = HookDescriptor::new(
            EngineSeam::Clock(ClockSeam::ClockEaWebKitTimeCallbackSlot),
            HookKind::Post,
            clock_owner(),
        );
        descriptor.key = Some("bump".into());
        descriptor.callback = Some(Arc::new(FnHookCallback::new(
            |_kind: HookKind, ctx: &mut crate::hooks::chain::HookContext| {
                ctx.set_return(NativeValue::F64(42.5))?;
                Ok(CallbackOutcome::Continue)
            },
        )));
        registry.install(descriptor).expect("post installs");
        let outcome = registry.dispatch_with(
            ids::CLOCK_TIME_CALLBACK_SLOT,
            clock_frame(),
            |frame: &mut HookFrame| frame.set_body_return(NativeValue::F64(1.0)),
        );
        assert!(outcome.fatal.is_none());
        assert_eq!(clock_outcome_f64(&outcome), 42.5);
    }

    #[test]
    fn clock_base_invoker_fails_closed_without_verified_stock() {
        // On hosts (and test builds) no verified SimCity/EAWebKit stock callback exists, so the
        // invoker must return an explicit error instead of a silent 0.0 and must not fabricate a
        // return value on the frame.
        let invoker = base_invoker_for_clock();
        let mut frame = clock_frame();
        let result = invoker(&mut frame);
        assert!(
            matches!(result, Err(HookFault::TargetUnavailable(_))),
            "expected explicit unavailable fault, got {result:?}"
        );
        assert_eq!(frame.get_return(), None, "no fabricated 0.0 return");
    }
}
