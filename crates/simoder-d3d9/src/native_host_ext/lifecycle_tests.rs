//! C08 lifecycle conformance tests (`Native/abi_v1.h`, `Native/conformance.md` C08).
//!
//! Covers self-unsubscribe from the synchronous initial callback and notifications, an outside
//! thread draining an in-flight callback before `unsubscribe` returns, pending-snapshot
//! cancellation, nested notifications, multi-owner isolation, owner deactivation, stale handles,
//! and the per-owner subscription limit. All tests serialize on [`test_guard`].

use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use simoder_mods::{SdHandle, SdResult};

use super::deactivate_native_owner;
use super::lifecycle::{lifecycle_subscribe_current, subscription_count};
use super::test_support::{
    BlockingCtx, CountCtx, CrossUnsubCtx, NestedCtx, SelfUnsubCtx, blocking_callback,
    count_callback, cross_unsubscribe_callback, nested_callback, notify_ready, notify_starting,
    self_unsubscribe_callback, snapshot_result, subscribe, test_guard, test_owner, unsubscribe,
    user_ptr,
};

#[test]
fn self_unsubscribe_from_subscribe_current_returns_busy() {
    let _guard = test_guard();
    let owner = test_owner(8_101);
    let mut ctx = SelfUnsubCtx::new();
    let ctx_ptr = (&mut ctx as *mut SelfUnsubCtx).cast::<std::ffi::c_void>();
    // SAFETY: `ctx` outlives the call; the initial callback receives the same context pointer.
    let rc = unsafe {
        lifecycle_subscribe_current(
            owner,
            Some(self_unsubscribe_callback),
            ctx_ptr,
            ctx.handle_out_ptr(),
        )
    };
    assert_eq!(rc, SdResult::Ok as u32, "subscribe_current still succeeds");
    assert_eq!(ctx.calls(), 1, "initial snapshot delivered synchronously");
    assert_eq!(
        ctx.last_rc(),
        SdResult::Busy as u32,
        "self-unsubscribe from the synchronous initial callback returns BUSY"
    );
    let handle = ctx.handle();
    assert_ne!(handle, SdHandle::default());
    assert_eq!(
        subscription_count(owner),
        1,
        "self-unsubscribe must not close admission"
    );

    notify_ready();
    assert_eq!(
        ctx.calls(),
        2,
        "subscription remains live after BUSY self-unsubscribe"
    );
    assert_eq!(ctx.last_rc(), SdResult::Busy as u32);

    notify_starting();
    assert_eq!(ctx.calls(), 3);
    // SAFETY: `handle` is the live subscription handle returned by `subscribe_current`.
    assert_eq!(unsafe { unsubscribe(handle) }, SdResult::Ok as u32);
    assert_eq!(subscription_count(owner), 0);
    notify_ready();
    assert_eq!(ctx.calls(), 3, "no callback after unsubscribe");
    deactivate_native_owner(owner);
}

#[test]
fn self_unsubscribe_from_notification_returns_busy() {
    let _guard = test_guard();
    let owner = test_owner(8_102);
    let mut ctx = SelfUnsubCtx::new();
    let ctx_ptr = (&mut ctx as *mut SelfUnsubCtx).cast::<std::ffi::c_void>();
    // SAFETY: `ctx` outlives the subscription; handle out slot is `ctx.handle`.
    let rc = unsafe {
        lifecycle_subscribe_current(
            owner,
            Some(self_unsubscribe_callback),
            ctx_ptr,
            ctx.handle_out_ptr(),
        )
    };
    assert_eq!(rc, SdResult::Ok as u32);
    assert_eq!(ctx.calls(), 1);
    let handle = ctx.handle();

    notify_ready();
    assert_eq!(ctx.calls(), 2, "notification delivered");
    assert_eq!(
        ctx.last_rc(),
        SdResult::Busy as u32,
        "self-unsubscribe from a notification callback returns BUSY"
    );
    assert_eq!(subscription_count(owner), 1);

    notify_starting();
    assert_eq!(ctx.calls(), 3, "still subscribed after BUSY");
    // SAFETY: `handle` is the live handle returned by `subscribe_current`.
    assert_eq!(unsafe { unsubscribe(handle) }, SdResult::Ok as u32);
    notify_ready();
    assert_eq!(ctx.calls(), 3);
    deactivate_native_owner(owner);
}

#[test]
fn other_thread_unsubscribe_waits_for_inflight_callback_and_stops_delivery() {
    let _guard = test_guard();
    let owner = test_owner(8_103);
    let (mut ctx, entered_rx, release_tx) = BlockingCtx::new();
    let ctx_ptr = (&mut ctx as *mut BlockingCtx).cast::<std::ffi::c_void>();
    // SAFETY: `ctx` outlives the subscription; initial callback does not block.
    let (rc, handle) = unsafe { subscribe(owner, blocking_callback, ctx_ptr) };
    assert_eq!(rc, SdResult::Ok as u32);
    assert_eq!(ctx.calls(), 1);
    ctx.block.store(true, Ordering::SeqCst);

    // Trigger a notification on a worker thread; it enters the callback and blocks.
    let notifier = thread::spawn(notify_ready);
    entered_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("callback must enter for notification");
    assert_eq!(ctx.calls(), 2);

    // A second thread unsubscribes while the callback is in flight: it must block.
    let (started_tx, started_rx) = mpsc::channel();
    let (result_tx, result_rx) = mpsc::channel();
    let unsubscriber = thread::spawn(move || {
        let _ = started_tx.send(());
        // SAFETY: `handle` is the live subscription handle; this thread is not in a callback.
        let rc = unsafe { unsubscribe(handle) };
        let _ = result_tx.send(rc);
    });
    started_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("unsubscribe thread started");
    assert!(
        result_rx.recv_timeout(Duration::from_millis(150)).is_err(),
        "unsubscribe must wait for the in-flight callback"
    );
    assert!(!ctx.finished.load(Ordering::SeqCst));
    assert_eq!(subscription_count(owner), 1);

    release_tx.send(()).expect("release blocked callback");
    notifier.join().expect("notifier thread");
    assert_eq!(
        result_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("unsubscribe returns"),
        SdResult::Ok as u32
    );
    unsubscriber.join().expect("unsubscribe thread");
    assert!(
        ctx.finished.load(Ordering::SeqCst),
        "callback finished before unsubscribe returned"
    );
    assert_eq!(subscription_count(owner), 0);
    assert_eq!(ctx.calls(), 2);

    notify_starting();
    assert_eq!(ctx.calls(), 2, "no callback after unsubscribe returned");
    // SAFETY: `handle` was already removed by the successful unsubscribe.
    assert_eq!(unsafe { unsubscribe(handle) }, SdResult::Stale as u32);
    deactivate_native_owner(owner);
}

#[test]
fn unsubscribe_prevents_pending_snapshot_delivery_and_keeps_other_subscriptions() {
    let _guard = test_guard();
    let owner = test_owner(8_104);
    let (mut blocking, entered_rx, release_tx) = BlockingCtx::new();
    let blocking_ptr = (&mut blocking as *mut BlockingCtx).cast::<std::ffi::c_void>();
    let mut skipped = CountCtx::new();
    let skipped_ptr = user_ptr(&mut skipped);
    let mut kept = CountCtx::new();
    let kept_ptr = user_ptr(&mut kept);

    // SAFETY: All contexts outlive the subscriptions; initial callbacks do not block.
    let (rc_a, handle_a) = unsafe { subscribe(owner, blocking_callback, blocking_ptr) };
    // SAFETY: `skipped` is a live context; initial callback counts one delivery.
    let (rc_b, handle_b) = unsafe { subscribe(owner, count_callback, skipped_ptr) };
    // SAFETY: `kept` is a live context; initial callback counts one delivery.
    let (rc_c, handle_c) = unsafe { subscribe(owner, count_callback, kept_ptr) };
    assert_eq!(
        (rc_a, rc_b, rc_c),
        (
            SdResult::Ok as u32,
            SdResult::Ok as u32,
            SdResult::Ok as u32
        )
    );
    assert_eq!((blocking.calls(), skipped.calls(), kept.calls()), (1, 1, 1));
    blocking.block.store(true, Ordering::SeqCst);

    let notifier = thread::spawn(notify_ready);
    entered_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("first subscriber blocks");

    // The second subscription has not been delivered yet; unsubscribing it removes it from
    // the pending snapshot before the notifier reaches it.
    // SAFETY: `handle_b` is live and this thread is not in a lifecycle callback.
    assert_eq!(unsafe { unsubscribe(handle_b) }, SdResult::Ok as u32);
    assert_eq!(skipped.calls(), 1);
    assert_eq!(subscription_count(owner), 2);

    release_tx.send(()).expect("release blocked callback");
    notifier.join().expect("notifier thread");
    assert_eq!(blocking.calls(), 2);
    assert_eq!(
        skipped.calls(),
        1,
        "pending snapshot entry was not delivered after unsubscribe"
    );
    assert_eq!(
        kept.calls(),
        2,
        "remaining subscription still receives the notification"
    );
    // Do not leave the callback blocking on later waves (avoids a spurious 5 s wait).
    blocking.block.store(false, Ordering::SeqCst);

    notify_starting();
    assert_eq!((blocking.calls(), skipped.calls(), kept.calls()), (3, 1, 3));
    // SAFETY: `handle_a` is a live subscription.
    assert_eq!(unsafe { unsubscribe(handle_a) }, SdResult::Ok as u32);
    // SAFETY: `handle_c` is a live subscription.
    assert_eq!(unsafe { unsubscribe(handle_c) }, SdResult::Ok as u32);
    notify_ready();
    assert_eq!((blocking.calls(), skipped.calls(), kept.calls()), (3, 1, 3));
    deactivate_native_owner(owner);
}

#[test]
fn nested_notification_delivers_without_deadlock() {
    let _guard = test_guard();
    let owner = test_owner(8_105);
    let mut ctx = NestedCtx::new();
    let ctx_ptr = (&mut ctx as *mut NestedCtx).cast::<std::ffi::c_void>();
    // SAFETY: `ctx` outlives the subscription; initial callback does not reenter.
    let (rc, handle) = unsafe { subscribe(owner, nested_callback, ctx_ptr) };
    assert_eq!(rc, SdResult::Ok as u32);
    assert_eq!(ctx.calls.load(Ordering::SeqCst), 1);

    ctx.reenter.store(true, Ordering::SeqCst);
    notify_ready();
    assert_eq!(
        ctx.calls.load(Ordering::SeqCst),
        3,
        "outer notification + one reentrant notification are delivered"
    );
    // SAFETY: `handle` is the live subscription handle.
    assert_eq!(unsafe { unsubscribe(handle) }, SdResult::Ok as u32);
    notify_starting();
    assert_eq!(ctx.calls.load(Ordering::SeqCst), 3);
    deactivate_native_owner(owner);
}

#[test]
fn unsubscribe_from_inside_any_callback_returns_busy() {
    let _guard = test_guard();
    let owner = test_owner(8_106);
    let mut cross = CrossUnsubCtx::new();
    let cross_ptr = (&mut cross as *mut CrossUnsubCtx).cast::<std::ffi::c_void>();
    let mut target = CountCtx::new();
    let target_ptr = user_ptr(&mut target);
    // SAFETY: Contexts outlive subscriptions; initial callbacks run unarmed.
    let (rc_a, handle_a) = unsafe { subscribe(owner, cross_unsubscribe_callback, cross_ptr) };
    // SAFETY: `target` is a live context; initial callback counts one delivery.
    let (rc_b, handle_b) = unsafe { subscribe(owner, count_callback, target_ptr) };
    assert_eq!((rc_a, rc_b), (SdResult::Ok as u32, SdResult::Ok as u32));
    cross.set_target(handle_b);
    cross.arm();

    notify_ready();
    assert_eq!(
        cross.last_rc(),
        SdResult::Busy as u32,
        "unsubscribe of another subscription from inside a callback returns BUSY"
    );
    assert_eq!(
        cross.calls(),
        2,
        "cross-unsubscribe callback ran for initial + notification"
    );
    assert_eq!(
        target.calls(),
        2,
        "target remains subscribed and is still notified"
    );
    assert_eq!(subscription_count(owner), 2);

    // SAFETY: Both handles are live; this thread is outside callbacks.
    assert_eq!(unsafe { unsubscribe(handle_a) }, SdResult::Ok as u32);
    // SAFETY: `handle_b` is a live subscription.
    assert_eq!(unsafe { unsubscribe(handle_b) }, SdResult::Ok as u32);
    notify_starting();
    assert_eq!(target.calls(), 2);
    deactivate_native_owner(owner);
}

#[test]
fn stale_and_removed_handles_return_stale() {
    let _guard = test_guard();
    let inactive = SdHandle {
        slot: 8_120,
        generation: 1,
    };
    let mut ctx = CountCtx::new();
    let ctx_ptr = user_ptr(&mut ctx);
    // SAFETY: Unregistered owner; callback/user are never invoked.
    let mut out = SdHandle::default();
    let rc =
        unsafe { lifecycle_subscribe_current(inactive, Some(count_callback), ctx_ptr, &mut out) };
    assert_eq!(rc, SdResult::Stale as u32);

    let owner = test_owner(8_121);
    let mut ctx = CountCtx::new();
    let ctx_ptr = user_ptr(&mut ctx);
    // SAFETY: `ctx` outlives the subscription.
    let (rc, handle) = unsafe { subscribe(owner, count_callback, ctx_ptr) };
    assert_eq!(rc, SdResult::Ok as u32);
    assert_ne!(handle, SdHandle::default());
    // SAFETY: `handle` is the live handle.
    assert_eq!(unsafe { unsubscribe(handle) }, SdResult::Ok as u32);
    // SAFETY: `handle` was just removed; second unsubscribe is stale.
    assert_eq!(unsafe { unsubscribe(handle) }, SdResult::Stale as u32);
    // SAFETY: Unknown handle returns stale.
    assert_eq!(
        unsafe {
            unsubscribe(SdHandle {
                slot: 0x7FFF_FFFF,
                generation: 1,
            })
        },
        SdResult::Stale as u32
    );

    let mut second = CountCtx::new();
    let second_ptr = user_ptr(&mut second);
    // SAFETY: `second` outlives the new subscription.
    let (rc2, handle2) = unsafe { subscribe(owner, count_callback, second_ptr) };
    assert_eq!(rc2, SdResult::Ok as u32);
    assert_ne!(
        handle2, handle,
        "a new subscription never aliases an old handle"
    );
    // SAFETY: Old handle must not resolve to the new subscription.
    assert_eq!(unsafe { unsubscribe(handle) }, SdResult::Stale as u32);
    assert_eq!(subscription_count(owner), 1);

    deactivate_native_owner(owner);
    // SAFETY: Deactivation removed the subscription; handle is stale.
    assert_eq!(unsafe { unsubscribe(handle2) }, SdResult::Stale as u32);
    assert_eq!(unsafe { snapshot_result(owner) }, SdResult::Stale as u32);
    // SAFETY: Deactivated owner; callback/user never invoked.
    let mut out2 = SdHandle::default();
    assert_eq!(
        unsafe { lifecycle_subscribe_current(owner, Some(count_callback), second_ptr, &mut out2) },
        SdResult::Stale as u32
    );
    let calls_before = second.calls();
    notify_ready();
    notify_starting();
    assert_eq!(
        second.calls(),
        calls_before,
        "deactivated owner receives no callbacks"
    );
}

#[test]
fn owner_deactivation_drains_inflight_callbacks_and_removes_subscriptions() {
    let _guard = test_guard();
    let owner = test_owner(8_107);
    let (mut ctx, entered_rx, release_tx) = BlockingCtx::new();
    let ctx_ptr = (&mut ctx as *mut BlockingCtx).cast::<std::ffi::c_void>();
    // SAFETY: `ctx` outlives the subscription; initial callback does not block.
    let (rc, handle) = unsafe { subscribe(owner, blocking_callback, ctx_ptr) };
    assert_eq!(rc, SdResult::Ok as u32);
    ctx.block.store(true, Ordering::SeqCst);

    let notifier = thread::spawn(notify_ready);
    entered_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("callback enters for notification");

    let (started_tx, started_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let owner_for_deactivate = owner;
    let deactivator = thread::spawn(move || {
        let _ = started_tx.send(());
        deactivate_native_owner(owner_for_deactivate);
        let _ = done_tx.send(());
    });
    started_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("deactivator started");
    assert!(
        done_rx.recv_timeout(Duration::from_millis(150)).is_err(),
        "owner deactivation must wait for the in-flight callback"
    );
    assert_eq!(subscription_count(owner), 1);

    release_tx.send(()).expect("release blocked callback");
    notifier.join().expect("notifier thread");
    done_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("deactivation completes");
    deactivator.join().expect("deactivator thread");
    assert!(ctx.finished.load(Ordering::SeqCst));
    assert_eq!(subscription_count(owner), 0);
    // SAFETY: Deactivation removed the subscription.
    assert_eq!(unsafe { unsubscribe(handle) }, SdResult::Stale as u32);
    assert_eq!(unsafe { snapshot_result(owner) }, SdResult::Stale as u32);
    notify_starting();
    assert_eq!(ctx.calls(), 2, "no callback after owner deactivation");
}

#[test]
fn deactivating_owner_closes_only_its_subscriptions() {
    let _guard = test_guard();
    let owner_a = test_owner(8_108);
    let owner_b = test_owner(8_109);
    let (mut blocking, entered_rx, release_tx) = BlockingCtx::new();
    let blocking_ptr = (&mut blocking as *mut BlockingCtx).cast::<std::ffi::c_void>();
    let mut other = CountCtx::new();
    let other_ptr = user_ptr(&mut other);
    // SAFETY: Contexts outlive subscriptions; initial callbacks do not block.
    let (rc_a, _handle_a) = unsafe { subscribe(owner_a, blocking_callback, blocking_ptr) };
    // SAFETY: `other` is a live context; initial callback counts one delivery.
    let (rc_b, handle_b) = unsafe { subscribe(owner_b, count_callback, other_ptr) };
    assert_eq!((rc_a, rc_b), (SdResult::Ok as u32, SdResult::Ok as u32));
    blocking.block.store(true, Ordering::SeqCst);

    let notifier = thread::spawn(notify_ready);
    entered_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("owner A callback blocks before owner B is delivered");
    // Owner B has nothing in flight; deactivation closes/removes its subscription immediately.
    deactivate_native_owner(owner_b);
    assert_eq!(subscription_count(owner_b), 0);
    // SAFETY: Deactivation removed owner B's subscription.
    assert_eq!(unsafe { unsubscribe(handle_b) }, SdResult::Stale as u32);

    release_tx.send(()).expect("release blocked callback");
    notifier.join().expect("notifier thread");
    assert_eq!(
        blocking.calls(),
        2,
        "owner A subscription unaffected by owner B deactivation"
    );
    assert_eq!(
        other.calls(),
        1,
        "deactivated owner B receives no pending notification"
    );
    blocking.block.store(false, Ordering::SeqCst);
    notify_starting();
    assert_eq!(blocking.calls(), 3);
    assert_eq!(other.calls(), 1);
    deactivate_native_owner(owner_a);
    assert_eq!(subscription_count(owner_a), 0);
}

#[test]
fn subscription_overflow_returns_resource_limit_and_recovers_after_unsubscribe() {
    let _guard = test_guard();
    let owner = test_owner(8_110);
    let mut ctx = CountCtx::new();
    let ctx_ptr = user_ptr(&mut ctx);
    let mut handles = Vec::new();
    for _ in 0..simoder_mods::MAX_NATIVE_SUBSCRIPTIONS_PER_GEN {
        // SAFETY: `ctx` outlives the subscription; each initial callback counts one delivery.
        let (rc, handle) = unsafe { subscribe(owner, count_callback, ctx_ptr) };
        assert_eq!(rc, SdResult::Ok as u32);
        handles.push(handle);
    }
    assert_eq!(
        subscription_count(owner),
        simoder_mods::MAX_NATIVE_SUBSCRIPTIONS_PER_GEN
    );
    assert_eq!(ctx.calls(), simoder_mods::MAX_NATIVE_SUBSCRIPTIONS_PER_GEN);

    // SAFETY: 65th subscription exceeds the per-owner limit; callback/user are never invoked.
    let mut extra = SdHandle::default();
    let overflow_rc =
        unsafe { lifecycle_subscribe_current(owner, Some(count_callback), ctx_ptr, &mut extra) };
    assert_eq!(overflow_rc, SdResult::ResourceLimit as u32);
    assert_eq!(
        extra,
        SdHandle::default(),
        "failed subscribe must not publish a handle"
    );
    assert_eq!(
        subscription_count(owner),
        simoder_mods::MAX_NATIVE_SUBSCRIPTIONS_PER_GEN
    );

    // Removing one subscription frees a slot for a new one.
    // SAFETY: `handles[0]` is a live subscription handle.
    assert_eq!(unsafe { unsubscribe(handles[0]) }, SdResult::Ok as u32);
    // SAFETY: `ctx` is live; the new initial callback counts one more delivery.
    let (rc, replacement) = unsafe { subscribe(owner, count_callback, ctx_ptr) };
    assert_eq!(rc, SdResult::Ok as u32);
    assert_ne!(replacement, handles[0]);
    assert_eq!(
        subscription_count(owner),
        simoder_mods::MAX_NATIVE_SUBSCRIPTIONS_PER_GEN
    );
    assert_eq!(
        ctx.calls(),
        simoder_mods::MAX_NATIVE_SUBSCRIPTIONS_PER_GEN + 1
    );

    deactivate_native_owner(owner);
    assert_eq!(subscription_count(owner), 0);
    let calls_after = ctx.calls();
    notify_ready();
    notify_starting();
    assert_eq!(
        ctx.calls(),
        calls_after,
        "deactivation removed every overflow-test subscription"
    );
}

#[test]
fn concurrent_unsubscribes_close_admission_once_and_report_one_ok_one_stale() {
    let _guard = test_guard();
    let owner = test_owner(8_112);
    let (mut ctx, entered_rx, release_tx) = BlockingCtx::new();
    let ctx_ptr = (&mut ctx as *mut BlockingCtx).cast::<std::ffi::c_void>();
    // SAFETY: `ctx` outlives the subscription; initial callback does not block.
    let (rc, handle) = unsafe { subscribe(owner, blocking_callback, ctx_ptr) };
    assert_eq!(rc, SdResult::Ok as u32);
    ctx.block.store(true, Ordering::SeqCst);

    let notifier = thread::spawn(notify_ready);
    entered_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("callback enters for notification");

    let (started_tx, started_rx) = mpsc::channel();
    let (result_tx, result_rx) = mpsc::channel();
    let mut unsubscribers = Vec::new();
    for _ in 0..2 {
        let started_tx = started_tx.clone();
        let result_tx = result_tx.clone();
        unsubscribers.push(thread::spawn(move || {
            let _ = started_tx.send(());
            // SAFETY: `handle` is live and these threads are not in a lifecycle callback.
            let rc = unsafe { unsubscribe(handle) };
            let _ = result_tx.send(rc);
        }));
    }
    drop(started_tx);
    drop(result_tx);
    for _ in 0..2 {
        started_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("unsubscribe thread started");
    }
    // Both callers wait for the callback; neither may return while it is in flight.
    assert!(result_rx.recv_timeout(Duration::from_millis(150)).is_err());
    assert_eq!(subscription_count(owner), 1);

    release_tx.send(()).expect("release blocked callback");
    notifier.join().expect("notifier thread");
    let mut results = Vec::new();
    for _ in 0..2 {
        results.push(
            result_rx
                .recv_timeout(Duration::from_secs(2))
                .expect("unsubscribe returns"),
        );
    }
    for thread in unsubscribers {
        thread.join().expect("unsubscribe thread");
    }
    results.sort_unstable();
    assert_eq!(
        results,
        vec![SdResult::Ok as u32, SdResult::Stale as u32],
        "one unsubscribe drains/removes the entry; the other observes it removed"
    );
    assert_eq!(subscription_count(owner), 0);
    assert_eq!(ctx.calls(), 2);
    notify_starting();
    assert_eq!(ctx.calls(), 2, "no callback after concurrent unsubscribes");
    deactivate_native_owner(owner);
}
