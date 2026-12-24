#![allow(unsafe_code)]

//! Single owner of Win32 memory and instruction-cache primitives for every Simoder hook and
//! trampoline writer, resolved through the `windows-sys` binding family.
//!
//! [`VirtualProtect`] rounds its scope to a page, so callers serialize page-protection transitions
//! through [`crate::win32_pointer_slot::with_slot_protection`] before entering
//! [`PageProtectGuard`]. The trampoline allocator in `region_engine::hooks` allocates with
//! [`VirtualAlloc`] under [`PAGE_READWRITE`], seals to [`PAGE_EXECUTE_READ`] (W^X), and flushes the
//! instruction cache with [`FlushInstructionCache`] before any `.text` jump is written.

use std::ffi::c_void;

pub(crate) use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
#[cfg(all(windows, target_arch = "x86", not(test)))]
pub(crate) use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE, VirtualAlloc,
};
pub(crate) use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
pub(crate) use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// RAII guard ensuring [`VirtualProtect`] restores `old_protect` on every exit path.
///
/// Referenced by the slot writer on every non-test target and by the region-engine detour path on
/// x86 release; the [`cfg_attr`] allows dead code only on the host-test configuration where neither
/// consumer is compiled.
#[cfg_attr(not(all(windows, target_arch = "x86", not(test))), allow(dead_code))]
pub(crate) struct PageProtectGuard {
    addr: *mut c_void,
    len: usize,
    old_protect: u32,
}

impl PageProtectGuard {
    /// Temporarily mark `[addr, addr + len)` as `new_protect`, restoring `old_protect` on drop.
    ///
    /// # Safety
    ///
    /// The caller must hold [`crate::win32_pointer_slot::with_slot_protection`] and ensure
    /// `[addr, addr + len)` is committed memory it owns.
    #[allow(dead_code)] // Consumed by the cfg-gated x86 hook/detour and test paths.
    // SAFETY: Caller holds the slot writer lock and guarantees `[addr, addr + len)` is committed memory owned by the loader; the body restores page protection on failure.
    pub(crate) unsafe fn enter(
        addr: *mut c_void,
        len: usize,
        new_protect: u32,
    ) -> Result<Self, String> {
        let mut old_protect: u32 = 0;
        // SAFETY: Caller guarantees `[addr, addr + len)` is valid committed memory.
        if unsafe { VirtualProtect(addr, len, new_protect, &mut old_protect) } == 0 {
            return Err(format!("VirtualProtect failed at 0x{:08X}", addr as usize));
        }
        Ok(Self {
            addr,
            len,
            old_protect,
        })
    }
}

impl Drop for PageProtectGuard {
    fn drop(&mut self) {
        let mut unused: u32 = 0;
        // SAFETY: Restores the original protection saved during `enter`.
        unsafe {
            let _ = VirtualProtect(self.addr, self.len, self.old_protect, &mut unused);
            let _ = FlushInstructionCache(GetCurrentProcess(), self.addr, self.len);
        }
    }
}
