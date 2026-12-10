#![allow(unsafe_code)]

//! Process-lifetime W^X trampoline page shared by every detour writer.
//!
//! One owner for the executable page a detour needs: a batch is emitted as `PAGE_READWRITE`,
//! sealed to `PAGE_EXECUTE_READ` before any `.text` jump is written, and never freed while a patched
//! site can still reach it. Memory and protection come from the single [`crate::win32_memory`]
//! owner; callers serialize the seal through [`crate::win32_pointer_slot::with_slot_protection`].
//! Extracted from `region_engine::hooks` so the region engine and the generic detour installer share
//! one page owner (`MiamiCenter/Simoder#48`).

use std::ffi::c_void;

use crate::win32_memory::{
    FlushInstructionCache, GetCurrentProcess, MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READ,
    PAGE_READWRITE, VirtualAlloc, VirtualProtect,
};

/// Process-lifetime W^X trampoline batch builder (`PAGE_READWRITE` -> `PAGE_EXECUTE_READ`).
pub(crate) struct TrampolinePage {
    base: *mut u8,
    capacity: usize,
    offset: usize,
}

impl TrampolinePage {
    /// Allocate a committed `PAGE_READWRITE` page of at least `capacity` bytes (rounded to 4096).
    pub(crate) fn allocate(capacity: usize) -> Result<Self, String> {
        let page_size = capacity.max(4096);
        // SAFETY: Allocates a committed RW page (never freed) before sealing to RX.
        let ptr = unsafe {
            VirtualAlloc(
                std::ptr::null_mut(),
                page_size,
                MEM_COMMIT | MEM_RESERVE,
                PAGE_READWRITE,
            )
        };
        if ptr.is_null() {
            return Err("VirtualAlloc failed for trampoline page".into());
        }
        Ok(Self {
            base: ptr.cast::<u8>(),
            capacity: page_size,
            offset: 0,
        })
    }

    /// Reserve `size` bytes from the page and return their address.
    pub(crate) fn alloc_slice(&mut self, size: usize) -> Result<*mut u8, String> {
        let next = self
            .offset
            .checked_add(size)
            .ok_or_else(|| "trampoline page offset overflow".to_string())?;
        if next > self.capacity {
            return Err("trampoline page capacity exceeded".into());
        }
        // SAFETY: `offset + size <= capacity` verified above.
        let out = unsafe { self.base.add(self.offset) };
        self.offset = next;
        Ok(out)
    }

    /// Address of the next free byte in the page — where the next [`Self::alloc_slice`] will land.
    pub(crate) fn cursor_va(&self) -> usize {
        self.base as usize + self.offset
    }

    /// Seal the page to `PAGE_EXECUTE_READ` (W^X) and flush the instruction cache.
    pub(crate) fn seal_executable(self) -> Result<(), String> {
        let mut old: u32 = 0;
        // SAFETY: `base..base+capacity` was allocated via `VirtualAlloc` and all writes completed.
        unsafe {
            if VirtualProtect(
                self.base.cast::<c_void>(),
                self.capacity,
                PAGE_EXECUTE_READ,
                &mut old,
            ) == 0
            {
                return Err("failed to seal trampoline page PAGE_EXECUTE_READ".into());
            }
            let _ = FlushInstructionCache(
                GetCurrentProcess(),
                self.base.cast::<c_void>(),
                self.capacity,
            );
        }
        Ok(())
    }
}
