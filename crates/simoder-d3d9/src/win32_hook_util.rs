#![allow(unsafe_code)]

//! Shared audited Win32 memory snapshot and pointer-slot patching helpers for `simoder-d3d9`.
//!
//! Centralizes bounded `ReadProcessMemory` reads, loaded PE32 `.text`/`.rdata` snapshotting
//! into [`simoder_core::LoadedModuleView`] for the native bridges and hooks.

use std::ffi::c_void;
use std::mem::{MaybeUninit, size_of};
#[cfg(target_arch = "x86")]
use std::ptr::null;

#[cfg(target_arch = "x86")]
use simoder_core::LoadedModuleView;
use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
#[cfg(target_arch = "x86")]
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentProcess;

use crate::config::MIN_VALID_USER_ADDRESS;
#[cfg(target_arch = "x86")]
use crate::pe::parse_loaded_pe_text_and_rdata_ranges;
#[cfg(target_arch = "x86")]
use crate::win32_cstr::to_wide_null;

pub(crate) use crate::win32_pointer_slot::patch_pointer_slot;

/// Resolve one exported procedure to a raw code pointer through the binding family
/// (`None`/null when the export is absent). Shared by the loader, native-mod and ODS lanes so
/// `GetProcAddress`'s `FARPROC` option type has exactly one conversion owner.
pub(crate) fn proc_address(module: *mut c_void, name: *const i8) -> *const c_void {
    // SAFETY: `module` is a loaded module handle supplied by the caller and `name` is a
    // NUL-terminated export name or ordinal pointer; `GetProcAddress` performs no I/O.
    unsafe {
        windows_sys::Win32::System::LibraryLoader::GetProcAddress(module, name as *const u8)
            .map_or(std::ptr::null(), |proc_address| {
                proc_address as usize as *const c_void
            })
    }
}

#[cfg(target_arch = "x86")]
const PE_HEADER_PROBE_BYTES: usize = 4096;
#[cfg(target_arch = "x86")]
const MAX_SECTION_READ_BYTES: usize = 32 * 1024 * 1024;

/// Owned in-memory snapshot of a loaded PE32 module's `.text` and `.rdata` sections.
#[cfg(target_arch = "x86")]
pub(crate) struct OwnedModuleSnapshot {
    pub(crate) image_base: u32,
    pub(crate) text_rva: u32,
    pub(crate) text: Vec<u8>,
    pub(crate) rdata_rva: u32,
    pub(crate) rdata: Vec<u8>,
}

#[cfg(target_arch = "x86")]
impl OwnedModuleSnapshot {
    /// Borrow this snapshot as a [`simoder_core::LoadedModuleView`] for symbol resolution.
    pub(crate) fn as_view(&self) -> LoadedModuleView<'_> {
        LoadedModuleView {
            image_base: self.image_base,
            text_rva: self.text_rva,
            text: &self.text,
            rdata_rva: self.rdata_rva,
            rdata: &self.rdata,
        }
    }
}

/// Snapshot the `.text` and `.rdata` sections of a loaded 32-bit PE module (`None` = host `.exe`).
#[cfg(target_arch = "x86")]
pub(crate) fn snapshot_loaded_module(
    module_name: Option<&str>,
) -> Result<OwnedModuleSnapshot, String> {
    let label = module_name.unwrap_or("main executable");
    // SAFETY: Queries loaded module handle via `GetModuleHandleW` (null for host `.exe`).
    let module = unsafe {
        match module_name {
            Some(name) => {
                let wide = to_wide_null(name)?;
                GetModuleHandleW(wide.as_ptr())
            }
            None => GetModuleHandleW(null()),
        }
    };
    if module.is_null() {
        return Err(format!("{label} not loaded yet"));
    }
    let image_base = u32::try_from(module as usize)
        .map_err(|_| format!("{label} base address exceeds 32-bit range"))?;

    let mut header_buf = [0u8; PE_HEADER_PROBE_BYTES];
    if !read_bytes_exact(image_base as usize, &mut header_buf) {
        return Err(format!("failed to read {label} PE header"));
    }
    let ((text_rva, text_size), (rdata_rva, rdata_size)) =
        parse_loaded_pe_text_and_rdata_ranges(&header_buf)
            .ok_or_else(|| format!("failed to parse {label} .text/.rdata sections"))?;

    let text_len = usize::try_from(text_size)
        .ok()
        .filter(|&n| n > 0 && n <= MAX_SECTION_READ_BYTES)
        .ok_or_else(|| format!("{label} .text section size out of bounds"))?;
    let rdata_len = usize::try_from(rdata_size)
        .ok()
        .filter(|&n| n > 0 && n <= MAX_SECTION_READ_BYTES)
        .ok_or_else(|| format!("{label} .rdata section size out of bounds"))?;

    let text_va = image_base
        .checked_add(text_rva)
        .ok_or_else(|| format!("{label} .text VA overflow"))?;
    let rdata_va = image_base
        .checked_add(rdata_rva)
        .ok_or_else(|| format!("{label} .rdata VA overflow"))?;

    let mut text = vec![0u8; text_len];
    let mut rdata = vec![0u8; rdata_len];
    if !read_bytes_exact(text_va as usize, &mut text)
        || !read_bytes_exact(rdata_va as usize, &mut rdata)
    {
        return Err(format!("failed to read {label} .text/.rdata memory"));
    }

    Ok(OwnedModuleSnapshot {
        image_base,
        text_rva,
        text,
        rdata_rva,
        rdata,
    })
}

/// Safely read `out.len()` bytes from `addr` in the current process via `ReadProcessMemory`.
#[cfg(target_arch = "x86")]
pub(crate) fn read_bytes_exact(addr: usize, out: &mut [u8]) -> bool {
    if addr < MIN_VALID_USER_ADDRESS as usize || out.is_empty() {
        return false;
    }
    let mut read_len = 0usize;
    // SAFETY: `GetCurrentProcess()` pseudo-handle with bounds-checked destination slice.
    let ok = unsafe {
        ReadProcessMemory(
            GetCurrentProcess(),
            addr as *const c_void,
            out.as_mut_ptr() as *mut c_void,
            out.len(),
            &mut read_len,
        )
    };
    ok != 0 && read_len == out.len()
}

/// Runtime base address of the process's main executable.
///
/// The verified `10.3.6.0` image is linked at `0x0040_0000`; the loader reports the live base so
/// authored RVAs (`image_base + rva`) resolve even if the loader could relocate the image.
#[cfg(all(target_arch = "x86", not(test)))]
pub(crate) fn main_module_base() -> Option<u32> {
    // SAFETY: `GetModuleHandleW(NULL)` returns the main module handle; the proxy never owns or
    // releases it, and a null handle means the query failed.
    let module = unsafe { GetModuleHandleW(null()) };
    (!module.is_null()).then_some(module as usize as u32)
}

/// Safely read a `Copy` value of type `T` from `addr` via `ReadProcessMemory`.
pub(crate) fn read_struct<T: Copy>(addr: usize) -> Option<T> {
    if addr < MIN_VALID_USER_ADDRESS as usize {
        return None;
    }
    let mut value = MaybeUninit::<T>::uninit();
    let mut read_len = 0usize;
    // SAFETY: `ReadProcessMemory` writes at most `size_of::<T>()` bytes into `value`.
    let ok = unsafe {
        ReadProcessMemory(
            GetCurrentProcess(),
            addr as *const c_void,
            value.as_mut_ptr() as *mut c_void,
            size_of::<T>(),
            &mut read_len,
        )
    };
    if ok != 0 && read_len == size_of::<T>() {
        // SAFETY: Exact byte count was initialized by `ReadProcessMemory`.
        Some(unsafe { value.assume_init() })
    } else {
        None
    }
}

/// Safely read a bounded NUL-terminated ANSI/UTF-8 C string from `addr` via `ReadProcessMemory`.
///
/// Reads the whole window in one call and truncates at the first NUL, instead of issuing one
/// `ReadProcessMemory` per byte the way the previous implementation did.
pub(crate) fn read_remote_cstr(addr: usize, max_bytes: usize) -> Option<String> {
    if addr < MIN_VALID_USER_ADDRESS as usize || max_bytes == 0 {
        return None;
    }
    let mut buf = vec![0u8; max_bytes];
    let mut read_len = 0usize;
    // SAFETY: `buf` has `max_bytes` writable bytes and `ReadProcessMemory` writes at most that many;
    // `GetCurrentProcess()` is a pseudo-handle and needs no cleanup.
    let ok = unsafe {
        ReadProcessMemory(
            GetCurrentProcess(),
            addr as *const c_void,
            buf.as_mut_ptr() as *mut c_void,
            max_bytes,
            &mut read_len,
        )
    };
    if read_len == 0 {
        return None;
    }
    if !crate::win32_cstr::terminate_cstr(&mut buf, read_len, ok != 0) {
        return None;
    }
    Some(String::from_utf8_lossy(&buf).into_owned())
}
