//! Shared test support for [`super::tests`] and [`super::lifecycle_tests`].
//!
//! Lifecycle state and subscription registries are process-global, so every test in both modules
//! serializes on [`TEST_LOCK`] and cleans up its owners/subscriptions before releasing it.

use std::cell::UnsafeCell;
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use parking_lot::Mutex;
use simoder_mods::{SD_READY_RUNTIME, SdHandle, SdHeader, SdLifecycleState};

use super::lifecycle::{
    SdStateCallback, SdStateRaw, lifecycle_snapshot, lifecycle_subscribe_current,
    lifecycle_unsubscribe,
};
use super::{register_native_owner, set_city_ready, sync_lifecycle_state};

/// Serializes tests that share the process-global lifecycle state and subscription registry.
static TEST_LOCK: Mutex<()> = Mutex::new(());

/// Acquire the test lock and reset lifecycle state to a known `Starting` baseline.
pub(super) fn test_guard() -> parking_lot::MutexGuard<'static, ()> {
    let guard = TEST_LOCK.lock();
    sync_lifecycle_state(SdLifecycleState::Starting, 0);
    set_city_ready(false);
    guard
}

/// Register a synthetic active owner for tests (slot must be unique among concurrently live owners).
pub(super) fn test_owner(slot: u32) -> SdHandle {
    let owner = SdHandle {
        slot,
        generation: 1,
    };
    register_native_owner(
        owner,
        &format!("test.c08.{slot}"),
        PathBuf::from(format!(r"C:\Games\SimCity\mods\test.c08.{slot}")),
        std::path::Path::new(r"C:\Games\SimCity\simoder"),
        PathBuf::from(r"C:\Games\SimCity"),
    );
    owner
}

/// Transition to `Ready`; guaranteed to differ from [`test_guard`]'s `Starting` baseline.
pub(super) fn notify_ready() {
    sync_lifecycle_state(SdLifecycleState::Ready, SD_READY_RUNTIME);
}

/// Transition back to `Starting`; guaranteed to differ from [`notify_ready`].
pub(super) fn notify_starting() {
    sync_lifecycle_state(SdLifecycleState::Starting, 0);
}

/// Raw pointer to a test context for use as callback `user` data.
pub(super) fn user_ptr<T>(context: &mut T) -> *mut c_void {
    (context as *mut T).cast::<c_void>()
}

/// Subscribe `callback` for `owner`, returning `(SdResult, handle)`.
// SAFETY: Test helper; `owner` is a live test owner and `callback` has the `SdStateCallback` ABI required by the lifecycle API.
pub(super) unsafe fn subscribe(
    owner: SdHandle,
    callback: SdStateCallback,
    user: *mut c_void,
) -> (u32, SdHandle) {
    let mut handle = SdHandle::default();
    // SAFETY: `handle` is a valid local out slot and `callback`/`user` are test-owned for the test lifetime.
    let rc = unsafe { lifecycle_subscribe_current(owner, Some(callback), user, &mut handle) };
    (rc, handle)
}

/// Unsubscribe `handle` (outside any lifecycle callback).
// SAFETY: Test helper; `handle` was returned by `subscribe` for this test owner and is unsubscribed outside a callback.
pub(super) unsafe fn unsubscribe(handle: SdHandle) -> u32 {
    // SAFETY: `handle` was returned by `subscribe`; the call has no pointer arguments.
    unsafe { lifecycle_unsubscribe(handle) }
}

/// Take one lifecycle snapshot for `owner` and return its `SdResult`.
// SAFETY: Test helper; `owner` is a live test owner and the stack `out_state` matches `SdStateRaw`.
pub(super) unsafe fn snapshot_result(owner: SdHandle) -> u32 {
    let mut state = SdStateRaw {
        header: SdHeader {
            size: 0,
            version: 0,
        },
        epoch: 0,
        sequence: 0,
        revision: 0,
        lifecycle: 0,
        readiness_flags: 0,
    };
    // SAFETY: `state` is a valid local out buffer.
    unsafe { lifecycle_snapshot(owner, &mut state) }
}

/// Counter-only callback context.
pub(super) struct CountCtx {
    calls: AtomicUsize,
}

impl CountCtx {
    pub(super) fn new() -> Self {
        Self {
            calls: AtomicUsize::new(0),
        }
    }

    pub(super) fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

// SAFETY: Test lifecycle callback; `user` is the test-owned `CountCtx` pointer kept alive for the subscription lifetime.
pub(super) unsafe extern "C" fn count_callback(user: *mut c_void, _state: *const SdStateRaw) {
    // SAFETY: Tests pass a live `CountCtx` pointer as `user` for the callback's lifetime.
    let ctx = unsafe { &*(user as *const CountCtx) };
    ctx.calls.fetch_add(1, Ordering::SeqCst);
}

/// Callback that self-unsubscribes through its published handle and records the result.
pub(super) struct SelfUnsubCtx {
    handle: UnsafeCell<SdHandle>,
    calls: AtomicUsize,
    last_rc: AtomicU32,
}

impl SelfUnsubCtx {
    pub(super) fn new() -> Self {
        Self {
            handle: UnsafeCell::new(SdHandle::default()),
            calls: AtomicUsize::new(0),
            last_rc: AtomicU32::new(0),
        }
    }

    /// Out slot for `lifecycle_subscribe_current`; also readable from the initial callback.
    pub(super) fn handle_out_ptr(&self) -> *mut SdHandle {
        self.handle.get()
    }

    pub(super) fn handle(&self) -> SdHandle {
        // SAFETY: The handle is written by `lifecycle_subscribe_current` before the initial
        // callback and only read afterwards on the same test thread.
        unsafe { *self.handle.get() }
    }

    pub(super) fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    pub(super) fn last_rc(&self) -> u32 {
        self.last_rc.load(Ordering::SeqCst)
    }
}

// SAFETY: Test lifecycle callback; `user` is the test-owned context pointer kept alive for the callback, which unsubscribes its own handle.
pub(super) unsafe extern "C" fn self_unsubscribe_callback(
    user: *mut c_void,
    _state: *const SdStateRaw,
) {
    // SAFETY: Tests pass a live `SelfUnsubCtx` pointer as `user` for the callback's lifetime.
    let ctx = unsafe { &*(user as *const SelfUnsubCtx) };
    let handle = ctx.handle();
    // SAFETY: `handle` was published before this callback started.
    let rc = unsafe { lifecycle_unsubscribe(handle) };
    ctx.last_rc.store(rc, Ordering::SeqCst);
    ctx.calls.fetch_add(1, Ordering::SeqCst);
}

/// Callback that blocks only when `block` is set, for cross-thread drain tests.
pub(super) struct BlockingCtx {
    calls: AtomicUsize,
    pub(super) block: AtomicBool,
    pub(super) finished: AtomicBool,
    entered_tx: mpsc::Sender<()>,
    release_rx: Mutex<mpsc::Receiver<()>>,
}

impl BlockingCtx {
    /// Create the context plus the `entered` receiver and `release` sender held by the test.
    pub(super) fn new() -> (Self, mpsc::Receiver<()>, mpsc::Sender<()>) {
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        (
            Self {
                calls: AtomicUsize::new(0),
                block: AtomicBool::new(false),
                finished: AtomicBool::new(false),
                entered_tx,
                release_rx: Mutex::new(release_rx),
            },
            entered_rx,
            release_tx,
        )
    }

    pub(super) fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

// SAFETY: Test lifecycle callback; `user` is the test-owned `BlockingCtx` pointer kept alive until the callback returns.
pub(super) unsafe extern "C" fn blocking_callback(user: *mut c_void, _state: *const SdStateRaw) {
    // SAFETY: Tests pass a live `BlockingCtx` pointer as `user` until the callback returns.
    let ctx = unsafe { &*(user as *const BlockingCtx) };
    ctx.calls.fetch_add(1, Ordering::SeqCst);
    if ctx.block.load(Ordering::SeqCst) {
        let _ = ctx.entered_tx.send(());
        let _ = ctx.release_rx.lock().recv_timeout(Duration::from_secs(5));
        ctx.finished.store(true, Ordering::SeqCst);
    }
}

/// Callback that re-enters `sync_lifecycle_state` once to exercise nested notifications.
pub(super) struct NestedCtx {
    pub(super) calls: AtomicUsize,
    pub(super) reenter: AtomicBool,
}

impl NestedCtx {
    pub(super) fn new() -> Self {
        Self {
            calls: AtomicUsize::new(0),
            reenter: AtomicBool::new(false),
        }
    }
}

// SAFETY: Test lifecycle callback; `user` is the test-owned `NestedCtx` pointer kept alive until the callback returns.
pub(super) unsafe extern "C" fn nested_callback(user: *mut c_void, _state: *const SdStateRaw) {
    // SAFETY: Tests pass a live `NestedCtx` pointer as `user` until the callback returns.
    let ctx = unsafe { &*(user as *const NestedCtx) };
    ctx.calls.fetch_add(1, Ordering::SeqCst);
    if ctx.reenter.swap(false, Ordering::SeqCst) {
        sync_lifecycle_state(SdLifecycleState::Starting, 0);
    }
}

/// Callback that attempts to unsubscribe a different subscription while running.
pub(super) struct CrossUnsubCtx {
    target: UnsafeCell<SdHandle>,
    armed: AtomicBool,
    calls: AtomicUsize,
    last_rc: AtomicU32,
}

impl CrossUnsubCtx {
    pub(super) fn new() -> Self {
        Self {
            target: UnsafeCell::new(SdHandle::default()),
            armed: AtomicBool::new(false),
            calls: AtomicUsize::new(0),
            last_rc: AtomicU32::new(0),
        }
    }

    pub(super) fn set_target(&self, handle: SdHandle) {
        // SAFETY: Test writes before setting `armed`; the callback reads on the same test thread.
        unsafe { *self.target.get() = handle };
    }

    pub(super) fn arm(&self) {
        self.armed.store(true, Ordering::SeqCst);
    }

    pub(super) fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    pub(super) fn last_rc(&self) -> u32 {
        self.last_rc.load(Ordering::SeqCst)
    }
}

// SAFETY: Test lifecycle callback; `user` is the test-owned context pointer kept alive for the callback, which unsubscribes a crossed handle.
pub(super) unsafe extern "C" fn cross_unsubscribe_callback(
    user: *mut c_void,
    _state: *const SdStateRaw,
) {
    // SAFETY: Tests pass a live `CrossUnsubCtx` pointer as `user` until the callback returns.
    let ctx = unsafe { &*(user as *const CrossUnsubCtx) };
    ctx.calls.fetch_add(1, Ordering::SeqCst);
    if ctx.armed.load(Ordering::SeqCst) {
        // SAFETY: `target` is written by the test before `armed` is set and read on the same test thread.
        let target = unsafe { *ctx.target.get() };
        // SAFETY: `target` is a subscription handle registered by the test.
        let rc = unsafe { lifecycle_unsubscribe(target) };
        ctx.last_rc.store(rc, Ordering::SeqCst);
    }
}
