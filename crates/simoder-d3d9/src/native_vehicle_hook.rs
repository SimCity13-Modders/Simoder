#![allow(unsafe_code)]
#![cfg_attr(not(all(target_arch = "x86", not(test))), allow(dead_code))]

//! Host-owned shared `cTransportVehicle::DtUpdate` hook chain (`SdVehicleDtUpdateApi`).
//!
//! Allows multiple admitted native modules (such as `sc13.traffic-fix` and `sc13.traffic-research`)
//! to observe or wrap `cTransportVehicle::DtUpdate(this, dt)` cooperatively without contending on
//! vtable slot 8 (`0x00D2_6BA4` -> `0x0083_E5A0`).

use std::ffi::c_void;
use std::mem::{align_of, offset_of, size_of};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Instant;

use parking_lot::{Mutex, RwLock};
use simoder_mods::{SdHandle, SdHeader, SdResult};

use crate::native_host_ext::owner_is_active;

/// Schema version of `SdVehicleDtUpdateApiRaw` (`1`).
const SD_VEHICLE_DT_UPDATE_API_VERSION: u32 = 1;

/// Retail 10.3.6.0 `cTransportVehicle` vtable slot 8 (`0x00D2_6B84 + 8 * 4`).
#[cfg(all(target_arch = "x86", target_os = "windows", not(test)))]
const DT_UPDATE_SLOT_VA: usize = 0x00D2_6BA4;
/// Retail 10.3.6.0 `cTransportVehicle::DtUpdate` address.
#[cfg(all(target_arch = "x86", target_os = "windows", not(test)))]
const DT_UPDATE_ORIG_VA: usize = 0x0083_E5A0;
/// Retail 10.3.6.0 `cTransportVehicle::DtUpdate` prologue (`56 8B F1 8B 8E DC 00 00 00 ... 74 05`).
#[cfg(all(target_arch = "x86", target_os = "windows", not(test)))]
const DT_UPDATE_PROLOGUE: [u8; 18] = [
    0x56, 0x8B, 0xF1, 0x8B, 0x8E, 0xDC, 0x00, 0x00, 0x00, 0x80, 0xB9, 0x5C, 0x01, 0x00, 0x00, 0x00,
    0x74, 0x05,
];

/// Pre-tick callback invoked before `cTransportVehicle::DtUpdate(this, dt)`.
pub(crate) type SdVehicleDtPreCallback =
    unsafe extern "C" fn(user: *mut c_void, vehicle_this: u32, dt: f32);

/// Post-tick callback invoked after `cTransportVehicle::DtUpdate(this, dt)` with elapsed nanoseconds.
pub(crate) type SdVehicleDtPostCallback =
    unsafe extern "C" fn(user: *mut c_void, vehicle_this: u32, dt: f32, engine_dt_ns: u64);

#[repr(C, packed(4))]
#[derive(Clone, Copy)]
pub(crate) struct SdVehicleDtUpdateApiRaw {
    pub(crate) header: SdHeader,
    pub(crate) subscribe: Option<
        unsafe extern "C" fn(
            owner: SdHandle,
            pre: Option<SdVehicleDtPreCallback>,
            post: Option<SdVehicleDtPostCallback>,
            user: *mut c_void,
            out_subscription: *mut SdHandle,
        ) -> u32,
    >,
    pub(crate) unsubscribe:
        Option<unsafe extern "C" fn(owner: SdHandle, subscription: SdHandle) -> u32>,
}

const _: () = {
    assert!(align_of::<SdVehicleDtUpdateApiRaw>() <= 4);
    assert!(offset_of!(SdVehicleDtUpdateApiRaw, subscribe) == 8);
};

#[cfg(target_pointer_width = "32")]
const _: () = {
    assert!(size_of::<SdVehicleDtUpdateApiRaw>() == 16);
    assert!(offset_of!(SdVehicleDtUpdateApiRaw, unsubscribe) == 12);
};

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(size_of::<SdVehicleDtUpdateApiRaw>() == 24);
    assert!(offset_of!(SdVehicleDtUpdateApiRaw, unsubscribe) == 16);
};

#[derive(Clone, Copy, Default)]
struct SubscriberEntry {
    active: bool,
    owner: SdHandle,
    handle: SdHandle,
    pre: Option<SdVehicleDtPreCallback>,
    post: Option<SdVehicleDtPostCallback>,
    user: usize,
}

#[derive(Clone)]
struct DispatcherState {
    /// Active and retired subscriber slots. Storage grows dynamically so no fixed subscriber
    /// count rejects a legitimate mod combination; only allocation failure reports
    /// [`SdResult::ResourceLimit`].
    entries: Vec<SubscriberEntry>,
    installed: bool,
    /// True while the hooks-v2 chain owns a reference to the shared DtUpdate dispatcher.
    chain_installed: bool,
}

impl DispatcherState {
    /// Construct an empty [`DispatcherState`] with no active subscribers.
    const fn new() -> Self {
        Self {
            entries: Vec::new(),
            installed: false,
            chain_installed: false,
        }
    }

    /// Count currently active subscriber entries.
    fn active_count(&self) -> usize {
        self.entries.iter().filter(|e| e.active).count()
    }
}

static STATE: Mutex<DispatcherState> = Mutex::new(DispatcherState::new());
/// Immutable active-subscriber snapshot read by every `DtUpdate` dispatch.
///
/// The dispatcher only takes a short read lock to clone the `Arc`, then iterates and invokes
/// callbacks without holding any dispatcher lock. Writers publish a fresh snapshot after every
/// subscription change.
static SUBSCRIBERS: LazyLock<RwLock<Arc<[SubscriberEntry]>>> =
    LazyLock::new(|| RwLock::new(Arc::from(Vec::<SubscriberEntry>::new())));
static NEXT_SUB_SLOT: AtomicU32 = AtomicU32::new(1);
static IN_FLIGHT: AtomicU32 = AtomicU32::new(0);
static SLOT_INSTALLED: AtomicBool = AtomicBool::new(false);

struct InFlightGuard;

impl Drop for InFlightGuard {
    /// Decrement [`IN_FLIGHT`] on every exit path from [`dispatch_with_original`].
    fn drop(&mut self) {
        IN_FLIGHT.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Whether `addr..addr+len` is committed readable memory without guard pages.
#[cfg(all(target_arch = "x86", target_os = "windows", not(test)))]
fn readable_memory(addr: usize, len: usize) -> bool {
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE,
        PAGE_EXECUTE_WRITECOPY, PAGE_GUARD, PAGE_READONLY, PAGE_READWRITE, VirtualQuery,
    };
    let mut cur = addr;
    let end = addr.saturating_add(len);
    while cur < end {
        let mut mbi = MEMORY_BASIC_INFORMATION::default();
        // SAFETY: Querying process virtual memory metadata for `cur`.
        if unsafe {
            VirtualQuery(
                cur as *const c_void,
                &mut mbi,
                size_of::<MEMORY_BASIC_INFORMATION>(),
            )
        } != size_of::<MEMORY_BASIC_INFORMATION>()
        {
            return false;
        }
        let prot = mbi.Protect & 0xFF;
        let ok_prot = matches!(
            prot,
            PAGE_READONLY
                | PAGE_READWRITE
                | PAGE_EXECUTE_READ
                | PAGE_EXECUTE_READWRITE
                | PAGE_EXECUTE_WRITECOPY
        );
        if mbi.State != MEM_COMMIT || !ok_prot || (mbi.Protect & PAGE_GUARD) != 0 {
            return false;
        }
        cur = (mbi.BaseAddress as usize).saturating_add(mbi.RegionSize);
    }
    true
}

/// Verify `cTransportVehicle::DtUpdate` slot 8 and prologue on x86, then install the shared dispatcher.
#[cfg(all(target_arch = "x86", target_os = "windows", not(test)))]
fn verify_and_install_slot() -> Result<(), SdResult> {
    if !readable_memory(DT_UPDATE_SLOT_VA, size_of::<usize>())
        || !readable_memory(DT_UPDATE_ORIG_VA, DT_UPDATE_PROLOGUE.len())
    {
        return Err(SdResult::CapabilityUnavailable);
    }

    // SAFETY: Verified readable addresses on 32-bit retail `SimCity.exe`.
    let current_slot = unsafe { std::ptr::read_volatile(DT_UPDATE_SLOT_VA as *const usize) };
    if current_slot != DT_UPDATE_ORIG_VA {
        return Err(SdResult::Conflict);
    }
    // SAFETY: Verified readable prologue bytes at `DT_UPDATE_ORIG_VA`.
    let prologue = unsafe {
        std::slice::from_raw_parts(DT_UPDATE_ORIG_VA as *const u8, DT_UPDATE_PROLOGUE.len())
    };
    if prologue != DT_UPDATE_PROLOGUE {
        return Err(SdResult::CapabilityUnavailable);
    }

    let replacement = vehicle_dt_update_dispatcher as *const () as usize;
    // SAFETY: Verified retail slot 8; both functions share `void __thiscall(this, f32)` and stay mapped.
    let exchange = unsafe {
        crate::win32_pointer_slot::compare_exchange_pointer_slot(
            DT_UPDATE_SLOT_VA,
            DT_UPDATE_ORIG_VA,
            replacement,
        )
    };
    match exchange {
        Ok(res) if res.previous == DT_UPDATE_ORIG_VA => {
            SLOT_INSTALLED.store(true, Ordering::Release);
            Ok(())
        }
        Ok(_) => Err(SdResult::Conflict),
        Err(_) => Err(SdResult::OperationFailed),
    }
}

/// Mark the shared dispatcher installed in host-test builds without touching process memory.
#[cfg(not(all(target_arch = "x86", target_os = "windows", not(test))))]
fn verify_and_install_slot() -> Result<(), SdResult> {
    SLOT_INSTALLED.store(true, Ordering::Release);
    Ok(())
}

/// Restore `cTransportVehicle::DtUpdate` slot 8 back to retail if our dispatcher still owns it.
///
/// Returns whether the slot is now retail-owned (restored, already retail, or not ours).
#[cfg(all(target_arch = "x86", target_os = "windows", not(test)))]
fn restore_slot_if_installed() -> bool {
    if !SLOT_INSTALLED.load(Ordering::Acquire) {
        return true;
    }
    let current = vehicle_dt_update_dispatcher as *const () as usize;
    // SAFETY: Read the live slot pointer before deciding whether to restore it.
    let live = unsafe { std::ptr::read_volatile(DT_UPDATE_SLOT_VA as *const usize) };
    if live == DT_UPDATE_ORIG_VA {
        SLOT_INSTALLED.store(false, Ordering::Release);
        return true;
    }
    if live != current {
        // A foreign target replaced our dispatcher; the slot is no longer ours to restore and our
        // dispatcher is no longer reachable from it.
        SLOT_INSTALLED.store(false, Ordering::Release);
        return true;
    }
    // SAFETY: Restoring retail slot 8 back to `DT_UPDATE_ORIG_VA` when no subscribers remain.
    if let Ok(res) = unsafe {
        crate::win32_pointer_slot::compare_exchange_pointer_slot(
            DT_UPDATE_SLOT_VA,
            current,
            DT_UPDATE_ORIG_VA,
        )
    } && res.previous == current
    {
        SLOT_INSTALLED.store(false, Ordering::Release);
        return true;
    }
    false
}

/// Clear the installed flag in host-test builds.
#[cfg(not(all(target_arch = "x86", target_os = "windows", not(test))))]
fn restore_slot_if_installed() -> bool {
    SLOT_INSTALLED.store(false, Ordering::Release);
    true
}

/// Wait briefly for any in-flight `DtUpdate` dispatcher call to return after unsubscribing.
fn wait_for_in_flight_drain() {
    for _ in 0..250 {
        if IN_FLIGHT.load(Ordering::Acquire) == 0 {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// Publish the active subscribers as a fresh immutable snapshot for dispatch.
fn publish_subscribers(entries: &[SubscriberEntry]) {
    let active: Vec<SubscriberEntry> = entries
        .iter()
        .filter(|entry| entry.active)
        .copied()
        .collect();
    *SUBSCRIBERS.write() = Arc::from(active);
}

/// Take the immutable active-subscriber snapshot without holding the dispatcher lock.
fn snapshot_subscribers() -> Arc<[SubscriberEntry]> {
    SUBSCRIBERS.read().clone()
}

/// Run all active pre-callbacks, invoke `call_original`, and run all post-callbacks with timing.
fn dispatch_with_original(vehicle_this: u32, dt: f32, call_original: impl FnOnce(u32, f32)) {
    IN_FLIGHT.fetch_add(1, Ordering::AcqRel);
    let _guard = InFlightGuard;

    let entries = snapshot_subscribers();
    for entry in entries.iter() {
        if let Some(pre) = entry.pre {
            // SAFETY: `pre` was registered by an admitted native module or internal subscriber
            // with the matching `SdVehicleDtPreCallback` ABI; `entry.user` is its opaque context.
            let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
                pre(entry.user as *mut c_void, vehicle_this, dt);
            }));
        }
    }

    let t0 = Instant::now();
    call_original(vehicle_this, dt);
    let elapsed_ns = u64::try_from(t0.elapsed().as_nanos()).unwrap_or(u64::MAX);

    for entry in entries.iter() {
        if let Some(post) = entry.post {
            // SAFETY: `post` was registered by an admitted native module or internal subscriber
            // with the matching `SdVehicleDtPostCallback` ABI; `entry.user` is its opaque context.
            let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
                post(entry.user as *mut c_void, vehicle_this, dt, elapsed_ns);
            }));
        }
    }
}

/// Run the `cTransportVehicle::DtUpdate` base body: native subscribers plus the verified stock body.
#[cfg(all(target_arch = "x86", target_os = "windows", not(test)))]
pub(crate) fn call_dt_update_base(vehicle_this: u32, dt: f32) {
    type OrigDtUpdateFn = unsafe extern "thiscall" fn(*mut c_void, f32);
    dispatch_with_original(vehicle_this, dt, |vthis, vdt| {
        // SAFETY: `DT_UPDATE_ORIG_VA` was verified as retail `cTransportVehicle::DtUpdate` before hooking.
        unsafe {
            let orig: OrigDtUpdateFn =
                std::mem::transmute::<usize, OrigDtUpdateFn>(DT_UPDATE_ORIG_VA);
            orig(vthis as usize as *mut c_void, vdt);
        }
    });
}

/// Ensure the shared `DtUpdate` dispatcher is installed for the hooks-v2 chain.
///
/// Reuses the same slot-8 writer/prologue verification as native subscribers; the slot is restored
/// only when both the chain and all native subscribers release it.
#[cfg(all(target_arch = "x86", target_os = "windows", not(test)))]
pub(crate) fn ensure_chain_slot() -> Result<(), String> {
    let mut state = STATE.lock();
    if state.installed {
        // The slot may have been reverted externally; re-verify both the slot target and the
        // retail prologue before claiming the chain dispatcher is live.
        if !dt_update_slot_ready() {
            return Err("cTransportVehicle::DtUpdate slot 8 no longer verifies (foreign target or changed prologue)".into());
        }
        // SAFETY: readiness checked that the slot address is readable.
        let current = unsafe { std::ptr::read_volatile(DT_UPDATE_SLOT_VA as *const usize) };
        if current == DT_UPDATE_ORIG_VA {
            verify_and_install_slot().map_err(|err| {
                format!(
                    "cannot re-install cTransportVehicle::DtUpdate slot 8 for hooks v2: {err:?}"
                )
            })?;
        }
    } else {
        verify_and_install_slot().map_err(|err| {
            format!("cannot install cTransportVehicle::DtUpdate slot 8 for hooks v2: {err:?}")
        })?;
        state.installed = true;
    }
    state.chain_installed = true;
    Ok(())
}

/// Release the hooks-v2 reference to the shared `DtUpdate` dispatcher.
#[cfg(all(target_arch = "x86", target_os = "windows", not(test)))]
pub(crate) fn release_chain_slot() -> Result<(), String> {
    let should_restore = {
        let mut state = STATE.lock();
        state.chain_installed = false;
        state.active_count() == 0 && state.installed
    };
    if !should_restore {
        return Ok(());
    }
    wait_for_in_flight_drain();
    let mut state = STATE.lock();
    if state.active_count() != 0 || !state.installed || state.chain_installed {
        return Ok(());
    }
    if restore_slot_if_installed() {
        state.installed = false;
        Ok(())
    } else {
        // Keep the chain reference so the registry retains the record and can retry the restore;
        // the dispatcher still owns the slot and fast-paths the base while no mods remain.
        state.chain_installed = true;
        Err("failed to restore cTransportVehicle::DtUpdate vtable slot 8 to retail; keeping the hook record".into())
    }
}

/// Whether vtable slot 8 and the retail prologue verify for `cTransportVehicle::DtUpdate`.
#[cfg(all(target_arch = "x86", target_os = "windows", not(test)))]
pub(crate) fn dt_update_slot_ready() -> bool {
    if !readable_memory(DT_UPDATE_SLOT_VA, size_of::<usize>())
        || !readable_memory(DT_UPDATE_ORIG_VA, DT_UPDATE_PROLOGUE.len())
    {
        return false;
    }
    // SAFETY: Both addresses were checked as committed readable memory above.
    let current = unsafe { std::ptr::read_volatile(DT_UPDATE_SLOT_VA as *const usize) };
    let dispatcher = vehicle_dt_update_dispatcher as *const () as usize;
    if current != DT_UPDATE_ORIG_VA && current != dispatcher {
        return false;
    }
    // SAFETY: `DT_UPDATE_ORIG_VA..+len` was checked readable above.
    let prologue = unsafe {
        std::slice::from_raw_parts(DT_UPDATE_ORIG_VA as *const u8, DT_UPDATE_PROLOGUE.len())
    };
    prologue == DT_UPDATE_PROLOGUE
}

/// Replacement `__thiscall` entry point installed in `cTransportVehicle` vtable slot 8.
// SAFETY: Replacement `__thiscall` vtable entry installed in `cTransportVehicle` slot 8; `this` is the live vehicle object and `dt` is the engine-supplied delta.
#[cfg(all(target_arch = "x86", target_os = "windows", not(test)))]
unsafe extern "thiscall" fn vehicle_dt_update_dispatcher(this: *mut c_void, dt: f32) {
    let vehicle_this = this as usize as u32;
    if crate::hooks::x86::traffic_dt_update_has_mods() {
        crate::hooks::x86::dispatch_traffic_dt_update(vehicle_this, dt);
    } else {
        call_dt_update_base(vehicle_this, dt);
    }
}

/// Native ABI callback implementing [`SdVehicleDtUpdateApiRaw::subscribe`].
// SAFETY: Native ABI callback; `pre`/`post` are stored as raw callbacks and invoked only with the live `this`/`dt` from the vtable dispatcher and the subscription's own `user` pointer.
unsafe extern "C" fn vehicle_subscribe(
    owner: SdHandle,
    pre: Option<SdVehicleDtPreCallback>,
    post: Option<SdVehicleDtPostCallback>,
    user: *mut c_void,
    out_subscription: *mut SdHandle,
) -> u32 {
    if out_subscription.is_null() || (pre.is_none() && post.is_none()) {
        return SdResult::Invalid as u32;
    }
    if !owner_is_active(owner) {
        return SdResult::Stale as u32;
    }
    let mut state = STATE.lock();
    if state.entries.try_reserve(1).is_err() {
        return SdResult::ResourceLimit as u32;
    }
    if !state.installed {
        if let Err(err) = verify_and_install_slot() {
            return err as u32;
        }
        state.installed = true;
    }
    let sub_slot = NEXT_SUB_SLOT.fetch_add(1, Ordering::Relaxed);
    let handle = SdHandle {
        slot: sub_slot,
        generation: owner.generation,
    };
    state.entries.push(SubscriberEntry {
        active: true,
        owner,
        handle,
        pre,
        post,
        user: user as usize,
    });
    publish_subscribers(&state.entries);
    drop(state);
    // SAFETY: `out_subscription` checked non-null above.
    unsafe {
        std::ptr::write_unaligned(out_subscription, handle);
    }
    SdResult::Ok as u32
}

/// Native ABI callback implementing [`SdVehicleDtUpdateApiRaw::unsubscribe`].
// SAFETY: Native ABI callback taking only owner/subscription handles; no pointers are dereferenced.
unsafe extern "C" fn vehicle_unsubscribe(owner: SdHandle, subscription: SdHandle) -> u32 {
    let should_restore = {
        let mut state = STATE.lock();
        let Some(entry) = state
            .entries
            .iter_mut()
            .find(|e| e.active && e.owner == owner && e.handle == subscription)
        else {
            return SdResult::Stale as u32;
        };
        entry.active = false;
        publish_subscribers(&state.entries);
        state.active_count() == 0 && state.installed && !state.chain_installed
    };
    wait_for_in_flight_drain();
    if should_restore {
        let mut state = STATE.lock();
        if state.active_count() == 0
            && state.installed
            && !state.chain_installed
            && restore_slot_if_installed()
        {
            state.installed = false;
        }
    }
    SdResult::Ok as u32
}

/// Reserved internal owner handle for Simoder's own `traffic_engine`.
/// Remove all `cTransportVehicle::DtUpdate` subscriptions owned by `owner` and restore slot 8 if empty.
pub(crate) fn cleanup_owner(owner: SdHandle) {
    let (removed, should_restore) = {
        let mut state = STATE.lock();
        let mut removed = false;
        for entry in &mut state.entries {
            if entry.active && entry.owner == owner {
                entry.active = false;
                removed = true;
            }
        }
        if removed {
            publish_subscribers(&state.entries);
        }
        (
            removed,
            state.active_count() == 0 && state.installed && !state.chain_installed,
        )
    };
    if removed {
        wait_for_in_flight_drain();
    }
    if should_restore {
        let mut state = STATE.lock();
        if state.active_count() == 0
            && state.installed
            && !state.chain_installed
            && restore_slot_if_installed()
        {
            state.installed = false;
        }
    }
}

static VEHICLE_DT_UPDATE_API: SdVehicleDtUpdateApiRaw = SdVehicleDtUpdateApiRaw {
    header: SdHeader {
        size: size_of::<SdVehicleDtUpdateApiRaw>() as u32,
        version: SD_VEHICLE_DT_UPDATE_API_VERSION,
    },
    subscribe: Some(vehicle_subscribe),
    unsubscribe: Some(vehicle_unsubscribe),
};

/// Return the pointer to the host's `SdVehicleDtUpdateApiRaw` table (or null if unavailable).
pub(crate) fn vehicle_dt_update_api_ptr() -> *const SdVehicleDtUpdateApiRaw {
    &raw const VEHICLE_DT_UPDATE_API
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::AtomicUsize;

    static TEST_LOCK: Mutex<()> = Mutex::new(());
    static PRE_HITS: AtomicUsize = AtomicUsize::new(0);
    static POST_HITS: AtomicUsize = AtomicUsize::new(0);
    static ORIG_HITS: AtomicUsize = AtomicUsize::new(0);

    // SAFETY: Test vehicle callback invoked by the dispatcher with ignored arguments; it only increments a test atomic.
    unsafe extern "C" fn pre_ok(_user: *mut c_void, _this: u32, _dt: f32) {
        PRE_HITS.fetch_add(1, Ordering::SeqCst);
    }

    // SAFETY: Test vehicle callback invoked by the dispatcher with ignored arguments; it only increments a test atomic.
    unsafe extern "C" fn post_ok(_user: *mut c_void, _this: u32, _dt: f32, _ns: u64) {
        POST_HITS.fetch_add(1, Ordering::SeqCst);
    }

    #[test]
    fn multiple_subscribers_and_cleanup_work() {
        let _guard = TEST_LOCK.lock();
        PRE_HITS.store(0, Ordering::SeqCst);
        POST_HITS.store(0, Ordering::SeqCst);
        ORIG_HITS.store(0, Ordering::SeqCst);

        let owner_a = SdHandle {
            slot: 101,
            generation: 1,
        };
        let owner_b = SdHandle {
            slot: 102,
            generation: 1,
        };
        crate::native_host_ext::register_native_owner(
            owner_a,
            "test.fix",
            PathBuf::from("."),
            std::path::Path::new("."),
            PathBuf::from("."),
        );
        crate::native_host_ext::register_native_owner(
            owner_b,
            "test.research",
            PathBuf::from("."),
            std::path::Path::new("."),
            PathBuf::from("."),
        );

        let mut sub_a = SdHandle::default();
        let mut sub_b = SdHandle::default();
        // SAFETY: Valid local handles and callbacks.
        assert_eq!(
            unsafe {
                vehicle_subscribe(
                    owner_a,
                    Some(pre_ok),
                    Some(post_ok),
                    std::ptr::null_mut(),
                    &mut sub_a,
                )
            },
            SdResult::Ok as u32
        );
        // SAFETY: Valid local handles and callbacks.
        assert_eq!(
            unsafe {
                vehicle_subscribe(
                    owner_b,
                    Some(pre_ok),
                    Some(post_ok),
                    std::ptr::null_mut(),
                    &mut sub_b,
                )
            },
            SdResult::Ok as u32
        );

        dispatch_with_original(0x1234_5678, 0.05, |_, _| {
            ORIG_HITS.fetch_add(1, Ordering::SeqCst);
        });

        assert_eq!(ORIG_HITS.load(Ordering::SeqCst), 1);
        assert_eq!(PRE_HITS.load(Ordering::SeqCst), 2);
        assert_eq!(POST_HITS.load(Ordering::SeqCst), 2);

        assert_eq!(
            // SAFETY: Test invokes the native ABI unsubscribe callback with handles obtained from `vehicle_subscribe` in the same test.
            unsafe { vehicle_unsubscribe(owner_a, sub_a) },
            SdResult::Ok as u32
        );
        dispatch_with_original(0x1234_5678, 0.05, |_, _| {
            ORIG_HITS.fetch_add(1, Ordering::SeqCst);
        });
        assert_eq!(ORIG_HITS.load(Ordering::SeqCst), 2);
        assert_eq!(PRE_HITS.load(Ordering::SeqCst), 3);
        assert_eq!(POST_HITS.load(Ordering::SeqCst), 3);

        cleanup_owner(owner_a);
        cleanup_owner(owner_b);
        crate::native_host_ext::deactivate_native_owner(owner_a);
        crate::native_host_ext::deactivate_native_owner(owner_b);
        assert!(!SLOT_INSTALLED.load(Ordering::Acquire));
    }

    #[test]
    fn more_than_eight_subscribers_dispatch_and_clean_up() {
        let _guard = TEST_LOCK.lock();
        PRE_HITS.store(0, Ordering::SeqCst);
        POST_HITS.store(0, Ordering::SeqCst);
        ORIG_HITS.store(0, Ordering::SeqCst);

        let owner = SdHandle {
            slot: 103,
            generation: 1,
        };
        crate::native_host_ext::register_native_owner(
            owner,
            "test.many",
            PathBuf::from("."),
            std::path::Path::new("."),
            PathBuf::from("."),
        );

        let mut subscriptions = Vec::new();
        for _ in 0..40 {
            let mut sub = SdHandle::default();
            // SAFETY: Valid local handles and callbacks.
            assert_eq!(
                unsafe {
                    vehicle_subscribe(
                        owner,
                        Some(pre_ok),
                        Some(post_ok),
                        std::ptr::null_mut(),
                        &mut sub,
                    )
                },
                SdResult::Ok as u32,
                "subscriber table must grow beyond the old 8-slot limit"
            );
            subscriptions.push(sub);
        }
        assert_eq!(
            subscriptions
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len(),
            40,
            "every subscription must receive a distinct handle"
        );

        dispatch_with_original(0x1234_5678, 0.05, |_, _| {
            ORIG_HITS.fetch_add(1, Ordering::SeqCst);
        });
        assert_eq!(ORIG_HITS.load(Ordering::SeqCst), 1);
        assert_eq!(PRE_HITS.load(Ordering::SeqCst), 40);
        assert_eq!(POST_HITS.load(Ordering::SeqCst), 40);

        for sub in subscriptions {
            assert_eq!(
                // SAFETY: Test invokes the native ABI unsubscribe callback with handles obtained from `vehicle_subscribe` in the same test.
                unsafe { vehicle_unsubscribe(owner, sub) },
                SdResult::Ok as u32
            );
        }
        dispatch_with_original(0x1234_5678, 0.05, |_, _| {
            ORIG_HITS.fetch_add(1, Ordering::SeqCst);
        });
        assert_eq!(ORIG_HITS.load(Ordering::SeqCst), 2);
        assert_eq!(PRE_HITS.load(Ordering::SeqCst), 40);
        assert_eq!(POST_HITS.load(Ordering::SeqCst), 40);

        cleanup_owner(owner);
        crate::native_host_ext::deactivate_native_owner(owner);
        assert!(!SLOT_INSTALLED.load(Ordering::Acquire));
    }
}
