//! C08-conformant `SdLifecycleApi` implementation for admitted native modules.
//!
//! The SDK contract (`Simoder-SDK/Native/abi_v1.h` and `conformance.md` C08) requires that a
//! state callback borrows data only until it returns, never performs blocking or mutating
//! reentry, and that `unsubscribe` closes admission before draining in-flight callbacks. The
//! host therefore keeps a per-subscription admission flag and in-flight counter, runs callbacks
//! without holding any host lock, returns [`SdResult::Busy`] for an `unsubscribe` issued from
//! inside a lifecycle callback (including self-unsubscribe), and blocks an outside-thread
//! `unsubscribe` on a condvar until every callback that passed admission has returned.
//!
//! Locking: [`SUBSCRIPTIONS`] is held only for short bookkeeping; it is never held while a module
//! callback executes. `SdStateRaw` snapshots are built from atomics before delivery, so the
//! callback's borrowed `&SdState` points at a stack value that is valid until the callback returns.
//! Owner deactivation closes admission and drains callbacks through [`close_owner_subscriptions`].

use std::cell::RefCell;
use std::ffi::c_void;
use std::mem::{align_of, offset_of, size_of};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use parking_lot::{Condvar, Mutex};
use simoder_mods::{
    MAX_NATIVE_SUBSCRIPTIONS_PER_GEN, SD_READY_CITY, SdHandle, SdHeader, SdLifecycleState, SdResult,
};

/// Required ABI major version for `SdStateRaw` / `SdLifecycleApiRaw`.
const SD_ABI_MAJOR: u32 = 2;
/// Exact byte size of `SdStateRaw` (`40`).
const SD_STATE_SIZE: u32 = 40;

/// One lifecycle snapshot delivered to a module state callback.
#[repr(C, packed(4))]
#[derive(Clone, Copy)]
pub(super) struct SdStateRaw {
    pub(super) header: SdHeader,
    pub(super) epoch: u64,
    pub(super) sequence: u64,
    pub(super) revision: u64,
    pub(super) lifecycle: u32,
    pub(super) readiness_flags: u32,
}

/// Module callback receiving a borrowed lifecycle snapshot.
///
/// The callback must return before using the host again for mutations; the snapshot is valid
/// only for the duration of the call. Self-unsubscribe returns [`SdResult::Busy`].
pub(super) type SdStateCallback = unsafe extern "C" fn(user: *mut c_void, state: *const SdStateRaw);

/// Published `SdLifecycleApi` table (`snapshot`, `subscribe_current`, `unsubscribe`).
#[repr(C, packed(4))]
#[derive(Clone, Copy)]
struct SdLifecycleApiRaw {
    header: SdHeader,
    snapshot: Option<unsafe extern "C" fn(owner: SdHandle, out_state: *mut SdStateRaw) -> u32>,
    subscribe_current: Option<
        unsafe extern "C" fn(
            owner: SdHandle,
            callback: Option<SdStateCallback>,
            user: *mut c_void,
            out_subscription: *mut SdHandle,
        ) -> u32,
    >,
    unsubscribe: Option<unsafe extern "C" fn(subscription: SdHandle) -> u32>,
}

const _: () = {
    assert!(size_of::<SdStateRaw>() == SD_STATE_SIZE as usize);
    assert!(align_of::<SdStateRaw>() <= 4);
    assert!(offset_of!(SdStateRaw, readiness_flags) == 36);
};

#[cfg(target_pointer_width = "32")]
const _: () = {
    assert!(size_of::<SdLifecycleApiRaw>() == 20);
};

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(size_of::<SdLifecycleApiRaw>() == 32);
};

static NEXT_SUB_SLOT: AtomicU32 = AtomicU32::new(1);

static LIFECYCLE_EPOCH: AtomicU64 = AtomicU64::new(1);
static LIFECYCLE_SEQUENCE: AtomicU64 = AtomicU64::new(1);
static LIFECYCLE_REVISION: AtomicU64 = AtomicU64::new(1);
static LIFECYCLE_STATE: AtomicU32 = AtomicU32::new(SdLifecycleState::Cold as u32);
static READINESS_FLAGS: AtomicU32 = AtomicU32::new(0);

/// Admission state of one subscription.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SubscriptionState {
    /// Open for delivery; `in_flight` counts callbacks that have passed admission.
    Open,
    /// Admission closed; no new callback may start, existing `in_flight` callbacks still drain.
    Closed,
}

#[derive(Clone, Copy)]
struct LifecycleSubscription {
    owner: SdHandle,
    handle: SdHandle,
    callback: SdStateCallback,
    user: usize,
    state: SubscriptionState,
    in_flight: usize,
}

static SUBSCRIPTIONS: Mutex<Vec<LifecycleSubscription>> = Mutex::new(Vec::new());
static SUBSCRIPTION_DRAINED: Condvar = Condvar::new();

thread_local! {
    /// Subscription handles whose callback is executing on this thread (innermost last).
    static ACTIVE_CALLBACKS: RefCell<Vec<SdHandle>> = const { RefCell::new(Vec::new()) };
}

/// Number of in-flight callbacks for `handle` that are active on the current thread.
fn active_callback_count(handle: SdHandle) -> usize {
    ACTIVE_CALLBACKS.with(|active| active.borrow().iter().filter(|&&h| h == handle).count())
}

/// Whether the current thread is executing any lifecycle state callback.
fn in_lifecycle_callback() -> bool {
    ACTIVE_CALLBACKS.with(|active| !active.borrow().is_empty())
}

fn push_active_callback(handle: SdHandle) {
    ACTIVE_CALLBACKS.with(|active| active.borrow_mut().push(handle));
}

/// Remove one occurrence of `handle` from the current thread's active callback stack.
fn pop_active_callback(handle: SdHandle) {
    ACTIVE_CALLBACKS.with(|active| {
        let mut active = active.borrow_mut();
        if let Some(position) = active.iter().rposition(|h| *h == handle) {
            active.remove(position);
        }
    });
}

/// RAII bookkeeping for one callback invocation.
///
/// Decrements the in-flight count and wakes drainers when the invocation ends. The bookkeeping is
/// RAII so it also runs if this stack frame unwinds (for example a test panic); in production a
/// panic crossing the `extern "C"` module callback boundary aborts the process, so this is
/// defensive cleanup rather than a recovery mechanism.
struct CallbackGuard {
    handle: SdHandle,
}

impl Drop for CallbackGuard {
    fn drop(&mut self) {
        pop_active_callback(self.handle);
        {
            let mut subs = SUBSCRIPTIONS.lock();
            if let Some(entry) = subs.iter_mut().find(|s| s.handle == self.handle) {
                entry.in_flight = entry.in_flight.saturating_sub(1);
            }
        }
        // Wake any unsubscribe/deactivation waiter. Notifying unconditionally avoids missed
        // wakeups when an entry was already removed by an owner deactivation.
        SUBSCRIPTION_DRAINED.notify_all();
    }
}

/// Snapshot the current lifecycle and readiness atomics into an [`SdStateRaw`].
fn current_state_raw() -> SdStateRaw {
    SdStateRaw {
        header: SdHeader {
            size: SD_STATE_SIZE,
            version: SD_ABI_MAJOR,
        },
        epoch: LIFECYCLE_EPOCH.load(Ordering::Acquire),
        sequence: LIFECYCLE_SEQUENCE.load(Ordering::Acquire),
        revision: LIFECYCLE_REVISION.load(Ordering::Acquire),
        lifecycle: LIFECYCLE_STATE.load(Ordering::Acquire),
        readiness_flags: READINESS_FLAGS.load(Ordering::Acquire),
    }
}

/// Invoke `handle`'s callback with `snapshot` if its admission is still open.
///
/// The subscription is looked up and `in_flight` is incremented under [`SUBSCRIPTIONS`], then
/// the lock is released before the callback runs. Returns `false` when the subscription is
/// unknown or closed (for example, unsubscribed from another thread while a notification was
/// iterating its snapshot), in which case no callback runs.
fn invoke_subscription(handle: SdHandle, snapshot: &SdStateRaw) -> bool {
    let (callback, user) = {
        let mut subs = SUBSCRIPTIONS.lock();
        let Some(entry) = subs.iter_mut().find(|s| s.handle == handle) else {
            return false;
        };
        if entry.state != SubscriptionState::Open {
            return false;
        }
        entry.in_flight = entry.in_flight.saturating_add(1);
        (entry.callback, entry.user)
    };
    push_active_callback(handle);
    let _guard = CallbackGuard { handle };
    // SAFETY: `callback` and `user` were registered by the module for this open subscription.
    // The entry is never removed while `in_flight > 0` on another thread (unsubscribe and owner
    // deactivation drain before removal), the callback/user pair is copied before unlocking, and
    // the snapshot borrows only for this call; the contract requires the module to keep `user`
    // valid until the callback returns.
    // SAFETY: `callback` was validated when subscribed and `user` is kept valid by the module until this synchronous call returns; the snapshot only lives for the call.
    unsafe { callback(user as *mut c_void, snapshot) };
    true
}

/// Deliver `snapshot` to every subscription whose admission was open when selected.
///
/// Subscription handles are collected under the lock; each delivery re-checks admission under
/// the lock before invoking the callback. No lock is held while a module callback runs, so
/// nested notifications and host callbacks are safe.
fn notify_all_subscribers(snapshot: SdStateRaw) {
    let handles: Vec<SdHandle> = SUBSCRIPTIONS
        .lock()
        .iter()
        .filter(|s| s.state == SubscriptionState::Open)
        .map(|s| s.handle)
        .collect();
    for handle in handles {
        let _ = invoke_subscription(handle, &snapshot);
    }
}

/// Synchronize the native lifecycle state and readiness flags and notify active subscribers.
pub(crate) fn sync_lifecycle_state(lifecycle: SdLifecycleState, readiness_flags: u32) {
    let prev_lc = LIFECYCLE_STATE.swap(lifecycle as u32, Ordering::AcqRel);
    let prev_flags = READINESS_FLAGS.swap(readiness_flags, Ordering::AcqRel);
    if prev_lc != lifecycle as u32 || prev_flags != readiness_flags {
        LIFECYCLE_SEQUENCE.fetch_add(1, Ordering::AcqRel);
        LIFECYCLE_REVISION.fetch_add(1, Ordering::AcqRel);
        notify_all_subscribers(current_state_raw());
    }
}

/// Toggle `SD_READY_CITY` in the native lifecycle readiness flags and notify active subscribers.
pub(crate) fn set_city_ready(ready: bool) {
    let mut cur = READINESS_FLAGS.load(Ordering::Acquire);
    loop {
        let next = if ready {
            cur | SD_READY_CITY
        } else {
            cur & !SD_READY_CITY
        };
        if next == cur {
            return;
        }
        match READINESS_FLAGS.compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Acquire)
        {
            Ok(_) => {
                LIFECYCLE_SEQUENCE.fetch_add(1, Ordering::AcqRel);
                LIFECYCLE_REVISION.fetch_add(1, Ordering::AcqRel);
                notify_all_subscribers(current_state_raw());
                return;
            }
            Err(observed) => cur = observed,
        }
    }
}

/// Close admission for every subscription of `owner`, drain in-flight callbacks, and remove them.
///
/// Called by [`super::deactivate_native_owner`] after the owner is marked inactive. The owner
/// registry lock is not held here, so an in-flight callback that calls `snapshot` or a host-ext
/// query cannot deadlock against deactivation. Callbacks already executing on the calling thread
/// (only possible if deactivation is invoked from inside a lifecycle callback) are not waited
/// for; every other in-flight callback is drained before this function returns and no new
/// callback can start once admission is closed.
pub(super) fn close_owner_subscriptions(owner: SdHandle) {
    let mut subs = SUBSCRIPTIONS.lock();
    if !subs.iter().any(|s| s.owner == owner) {
        return;
    }
    for entry in subs.iter_mut().filter(|s| s.owner == owner) {
        entry.state = SubscriptionState::Closed;
    }
    loop {
        let undrained = subs
            .iter()
            .any(|s| s.owner == owner && s.in_flight > active_callback_count(s.handle));
        if !undrained {
            break;
        }
        SUBSCRIPTION_DRAINED.wait(&mut subs);
    }
    subs.retain(|s| s.owner != owner);
    SUBSCRIPTION_DRAINED.notify_all();
}

/// Test-only count of subscriptions currently registered for `owner`.
#[cfg(test)]
pub(super) fn subscription_count(owner: SdHandle) -> usize {
    SUBSCRIPTIONS
        .lock()
        .iter()
        .filter(|s| s.owner == owner)
        .count()
}

/// Host callback implementing [`SdLifecycleApi::snapshot`] for admitted native modules.
// SAFETY: Native-module lifecycle callback entry; `out_state` is null-checked and written as a plain `SdStateRaw` copy, and `owner` is validated.
pub(super) unsafe extern "C" fn lifecycle_snapshot(
    owner: SdHandle,
    out_state: *mut SdStateRaw,
) -> u32 {
    if out_state.is_null() {
        return SdResult::Invalid as u32;
    }
    if !super::owner_is_active(owner) {
        return SdResult::Stale as u32;
    }
    // SAFETY: Caller passed a non-null `out_state` buffer for this call.
    let hdr = unsafe { std::ptr::read_unaligned(out_state) }.header;
    let size = hdr.size;
    let version = hdr.version;
    if (size != 0 && size != SD_STATE_SIZE) || (version != 0 && version != SD_ABI_MAJOR) {
        return SdResult::Version as u32;
    }
    // SAFETY: `out_state` is valid and writable for `SdStateRaw`.
    unsafe {
        std::ptr::write_unaligned(out_state, current_state_raw());
    }
    SdResult::Ok as u32
}

/// Host callback implementing [`SdLifecycleApi::subscribe_current`].
///
/// Registers the subscription under the owner-registry lock (so a concurrent owner deactivation
/// either sees it and closes it or makes the subscribe fail with `Stale`), publishes the handle
/// before delivering the initial snapshot, and returns `Stale` without invoking the callback if
/// another thread closed the subscription during registration. The initial snapshot is delivered
/// through the same admission/in-flight gate as notifications, so a concurrent `unsubscribe`
/// either drains it or prevents it; no callback runs after `unsubscribe` returns `Ok`.
// SAFETY: Native-module lifecycle callback entry; `callback` is an opaque C function pointer invoked only while the subscription is active and `owner` is validated.
pub(super) unsafe extern "C" fn lifecycle_subscribe_current(
    owner: SdHandle,
    callback: Option<SdStateCallback>,
    user: *mut c_void,
    out_subscription: *mut SdHandle,
) -> u32 {
    let Some(cb) = callback else {
        return SdResult::Invalid as u32;
    };
    if out_subscription.is_null() {
        return SdResult::Invalid as u32;
    }
    let handle = {
        let owners = super::OWNERS.lock();
        if !owners.iter().any(|o| o.owner == owner && o.active) {
            return SdResult::Stale as u32;
        }
        let mut subs = SUBSCRIPTIONS.lock();
        let count = subs.iter().filter(|s| s.owner == owner).count();
        if count >= MAX_NATIVE_SUBSCRIPTIONS_PER_GEN {
            return SdResult::ResourceLimit as u32;
        }
        let slot = NEXT_SUB_SLOT.fetch_add(1, Ordering::Relaxed);
        let handle = SdHandle {
            slot,
            generation: owner.generation,
        };
        subs.push(LifecycleSubscription {
            owner,
            handle,
            callback: cb,
            user: user as usize,
            state: SubscriptionState::Open,
            in_flight: 0,
        });
        handle
    };
    // SAFETY: `out_subscription` was checked non-null above and is writable for this call.
    unsafe {
        std::ptr::write_unaligned(out_subscription, handle);
    }
    let snapshot = current_state_raw();
    if !invoke_subscription(handle, &snapshot) {
        // A concurrent unsubscribe or owner deactivation closed admission before the initial
        // snapshot could be delivered; no callback ran after that admission closed. Do not leave
        // a stale handle in the caller's out slot.
        // SAFETY: `out_subscription` was checked non-null above and is writable for this call.
        unsafe {
            std::ptr::write_unaligned(out_subscription, SdHandle::default());
        }
        return SdResult::Stale as u32;
    }
    SdResult::Ok as u32
}

/// Host callback implementing [`SdLifecycleApi::unsubscribe`].
///
/// Any unsubscribe issued from inside a lifecycle callback (including self-unsubscribe and
/// cross-subscription calls) returns [`SdResult::Busy`] immediately; callbacks must not perform
/// blocking or mutating reentry. On a non-callback thread the subscription's admission is closed
/// first, then this call waits until every in-flight callback for that subscription has returned
/// before removing it and returning `Ok`. An unknown or already-removed handle returns `Stale`.
// SAFETY: Native-module lifecycle callback entry taking only a subscription handle; no pointers are dereferenced.
pub(super) unsafe extern "C" fn lifecycle_unsubscribe(subscription: SdHandle) -> u32 {
    if in_lifecycle_callback() {
        return SdResult::Busy as u32;
    }
    let mut subs = SUBSCRIPTIONS.lock();
    if !subs.iter().any(|s| s.handle == subscription) {
        return SdResult::Stale as u32;
    }
    for entry in subs.iter_mut().filter(|s| s.handle == subscription) {
        entry.state = SubscriptionState::Closed;
    }
    loop {
        let Some(index) = subs.iter().position(|s| s.handle == subscription) else {
            // Another thread completed the close/drain and removed the subscription while this
            // call waited; the handle is no longer valid.
            return SdResult::Stale as u32;
        };
        if subs[index].in_flight == 0 {
            subs.swap_remove(index);
            SUBSCRIPTION_DRAINED.notify_all();
            return SdResult::Ok as u32;
        }
        SUBSCRIPTION_DRAINED.wait(&mut subs);
    }
}

/// Published `SdLifecycleApi` table for [`SdHostApiV2Raw::lifecycle_api_ptr`].
static LIFECYCLE_HOST_API_V2: SdLifecycleApiRaw = SdLifecycleApiRaw {
    header: SdHeader {
        size: size_of::<SdLifecycleApiRaw>() as u32,
        version: SD_ABI_MAJOR,
    },
    snapshot: Some(lifecycle_snapshot),
    subscribe_current: Some(lifecycle_subscribe_current),
    unsubscribe: Some(lifecycle_unsubscribe),
};

/// Return the pointer to the host's `SdLifecycleApiRaw` table for `SdHostApiV2Raw::lifecycle_api_ptr`.
#[cfg_attr(not(all(target_arch = "x86", not(test))), allow(dead_code))]
pub(crate) fn lifecycle_api_ptr() -> usize {
    (&raw const LIFECYCLE_HOST_API_V2) as usize
}
