#![allow(unsafe_code)]

//! Win32 pointer-slot writes for verified native dispatch tables.

#[cfg(not(test))]
use std::ffi::c_void;
use std::mem::size_of;
#[cfg(not(test))]
use std::ptr::write_volatile;

use parking_lot::Mutex;
#[cfg(any(
    feature = "game-automation",
    all(target_arch = "x86", any(test, feature = "engine-hook-probe"))
))]
use std::sync::atomic::{AtomicUsize, Ordering};
#[cfg(any(
    feature = "game-automation",
    all(target_arch = "x86", any(test, feature = "engine-hook-probe"))
))]
use windows_sys::Win32::System::Memory::{
    MEMORY_BASIC_INFORMATION, PAGE_EXECUTE, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE,
    PAGE_EXECUTE_WRITECOPY, VirtualProtect, VirtualQuery,
};

use crate::config::MIN_VALID_USER_ADDRESS;
use crate::win32_memory::PAGE_READWRITE;
#[cfg(not(test))]
use crate::win32_memory::PageProtectGuard;

// VirtualProtect rounds its scope to a page. Map changes by all Simoder slot writers
// are serialized, including changes to different addresses sharing the same page.
static SLOT_PROTECTION: Mutex<()> = Mutex::new(());

/// Serialize `VirtualProtect` page-protection transitions across all Simoder slot/hook writers.
#[cfg(all(target_arch = "x86", not(test)))]
pub(crate) fn with_slot_protection<R>(f: impl FnOnce() -> R) -> R {
    let _guard = SLOT_PROTECTION.lock();
    f()
}

/// Update a pointer-sized slot (`vtable` or `IAT`) under a [`PageProtectGuard`], which restores
/// the original page protection on every exit path.
#[cfg(not(test))]
pub(crate) fn patch_pointer_slot(slot_addr: usize, value: usize) -> bool {
    if slot_addr < MIN_VALID_USER_ADDRESS as usize {
        return false;
    }
    let _protection = SLOT_PROTECTION.lock();
    let slot = slot_addr as *mut usize;
    // SAFETY: Temporarily marks the pointer slot writable, updates it, and lets the guard restore
    // the original protection when the block exits.
    unsafe {
        let Ok(_guard) =
            PageProtectGuard::enter(slot.cast::<c_void>(), size_of::<usize>(), PAGE_READWRITE)
        else {
            return false;
        };
        // SAFETY: The slot is writable under the guard and restored on drop.
        if slot_addr.is_multiple_of(std::mem::align_of::<usize>()) {
            write_volatile(slot, value);
        } else {
            slot.write_unaligned(value);
        }
        true
    }
}

/// Outcome of an aligned native dispatch-slot exchange.
#[cfg(any(
    feature = "game-automation",
    all(target_arch = "x86", any(test, feature = "engine-hook-probe"))
))]
pub(crate) struct PointerSlotExchange {
    /// Previous pointer, including the actual value if the compare rejected the update.
    pub(crate) previous: usize,
    /// Whether Win32 restored the page protection after the comparison.
    pub(crate) protection_restored: bool,
}

/// Exchange an aligned pointer only if the live slot still contains the original value.
///
/// # Safety
///
/// The caller must pass a slot in live, committed memory owned by the process and keep all
/// reachable originals and callbacks alive independently of page-protection restoration.
/// Other modules must respect the game's normal page protection while this writer runs.
#[cfg(any(
    feature = "game-automation",
    all(target_arch = "x86", any(test, feature = "engine-hook-probe"))
))]
pub(crate) unsafe fn compare_exchange_pointer_slot(
    slot_addr: usize,
    expected: usize,
    replacement: usize,
) -> Result<PointerSlotExchange, &'static str> {
    if slot_addr < MIN_VALID_USER_ADDRESS as usize
        || !slot_addr.is_multiple_of(std::mem::align_of::<AtomicUsize>())
    {
        return Err("native dispatch slot is null or misaligned");
    }

    let _protection = SLOT_PROTECTION.lock();
    let address = slot_addr as *mut usize;
    let mut previous_protection = 0;
    let mut region = MEMORY_BASIC_INFORMATION::default();
    // SAFETY: The caller identified a live slot. The OS validates page access and
    // the alignment check permits an atomic pointer-sized comparison on Windows x86 and x64.
    unsafe {
        if VirtualQuery(
            address.cast(),
            &mut region,
            size_of::<MEMORY_BASIC_INFORMATION>(),
        ) != size_of::<MEMORY_BASIC_INFORMATION>()
        {
            return Err("could not query the dispatch slot's page protection");
        }
        // Some system vtables share image pages with code. Keep those pages executable
        // throughout the exchange so another thread can continue running nearby methods.
        let writable = match region.Protect & 0xFF {
            PAGE_EXECUTE | PAGE_EXECUTE_READ | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY => {
                PAGE_EXECUTE_READWRITE
            }
            _ => PAGE_READWRITE,
        };
        if VirtualProtect(
            address.cast(),
            size_of::<usize>(),
            writable,
            &mut previous_protection,
        ) == 0
        {
            return Err("could not make the dispatch slot writable");
        }
        // The atomic exchange preserves other dispatch writers' updates and publishes a complete pointer.
        let previous = match AtomicUsize::from_ptr(address).compare_exchange(
            expected,
            replacement,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(value) | Err(value) => value,
        };
        let mut unused = 0;
        let protection_restored = VirtualProtect(
            address.cast(),
            size_of::<usize>(),
            previous_protection,
            &mut unused,
        ) != 0;
        Ok(PointerSlotExchange {
            previous,
            protection_restored,
        })
    }
}

#[cfg(all(test, target_arch = "x86"))]
mod tests {
    use super::*;
    use simoder_scripting::HookChain;
    use std::cell::Cell;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn slot_exchange_refuses_to_replace_a_different_owner() {
        let slot = Cell::new(1usize);
        let addr = slot.as_ptr() as usize;
        // SAFETY: The naturally aligned slot is live and exclusively owned by the test.
        let try_exchange = |expected, replacement| unsafe {
            compare_exchange_pointer_slot(addr, expected, replacement).unwrap()
        };
        let install = try_exchange(1, 2);
        assert_eq!(install.previous, 1);
        assert!(install.protection_restored);
        let stale_restore = try_exchange(1, 3);
        assert_eq!(stale_restore.previous, 2);
        assert!(stale_restore.protection_restored);
        assert_eq!(slot.get(), 2);
        let restore = try_exchange(2, 1);
        assert_eq!(restore.previous, 2);
        assert!(restore.protection_restored);
        assert_eq!(slot.get(), 1);
    }

    type DecoderFn = extern "thiscall-unwind" fn(u32, u32, u32, u32, u32, u32, u32) -> u8;
    static ORIGINAL_CALLS: AtomicUsize = AtomicUsize::new(0);

    /// Fixture with the observed receiver, six stack arguments and byte return shape.
    extern "thiscall-unwind" fn decode(
        this: u32,
        a: u32,
        b: u32,
        c: u32,
        d: u32,
        e: u32,
        f: u32,
    ) -> u8 {
        ORIGINAL_CALLS.fetch_add(1, Ordering::Relaxed);
        [this, a, b, c, d, e, f]
            .into_iter()
            .map(|value| value as u8)
            .fold(0, u8::wrapping_add)
    }

    /// Adapter around the shared chain, with an opt-in fixture override and a post-hook.
    extern "thiscall-unwind" fn intercepted(
        this: u32,
        a: u32,
        b: u32,
        c: u32,
        d: u32,
        e: u32,
        f: u32,
    ) -> u8 {
        let mut chain = HookChain::new(Box::new(|args: &mut [u32; 7]| {
            let [this, a, b, c, d, e, f] = *args;
            Ok(decode(this, a, b, c, d, e, f))
        }));
        if f == 99 {
            chain.add_override("fixture", Box::new(|_| Ok(40)));
        }
        chain.add_post_hook(
            "fixture",
            Box::new(|_, result: u8| Ok(result.wrapping_add(2))),
        );
        chain
            .invoke_native([this, a, b, c, d, e, f], |_| Ok(()), |_| Ok(()))
            .map_or(0, |result| result.value)
    }

    #[test]
    fn thiscall_dispatch_uses_the_same_native_post_and_override_chain() {
        let slot = Cell::new(decode as DecoderFn as usize);
        let addr = slot.as_ptr() as usize;
        // SAFETY: The slot is exclusively owned by this test. Both alternatives share
        // the fixture's ABI and execute code from this image for the whole test.
        let result = unsafe {
            compare_exchange_pointer_slot(
                addr,
                decode as DecoderFn as usize,
                intercepted as DecoderFn as usize,
            )
        }
        .unwrap();
        assert!(result.protection_restored);
        assert_eq!(result.previous, decode as DecoderFn as usize);
        // SAFETY: The assertion above proves the known transition on this test-owned slot.
        let invoke: DecoderFn = unsafe { std::mem::transmute(slot.get()) };
        assert_eq!(invoke(1, 2, 3, 4, 5, 6, 7), 30);
        assert_eq!(invoke(1, 2, 3, 4, 5, 6, 99), 42);
        assert_eq!(ORIGINAL_CALLS.load(Ordering::Relaxed), 1);
    }
}
