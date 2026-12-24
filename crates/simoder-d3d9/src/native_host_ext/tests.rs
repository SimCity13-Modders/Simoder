//! Regression tests for host-extension tables, owner paths and published table stability.
//! Serialized with [`super::lifecycle_tests`] through [`super::test_support::test_guard`].

use std::cell::UnsafeCell;
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use parking_lot::Mutex;
use simoder_mods::{SD_READY_CITY, SdHandle, SdHeader, SdLifecycleState, SdResult};

use super::lifecycle::{
    SdStateRaw, lifecycle_snapshot, lifecycle_subscribe_current, subscription_count,
};
use super::test_support::{notify_starting, test_guard, test_owner, unsubscribe};
use super::{
    SD_HOST_EXT_V2_VERSION, SD_PATH_MOD_DIR, SdHostApiV2Raw, deactivate_native_owner,
    ext_query_mod_path, host_api_ptr, host_ext_v2_ptr, lifecycle_api_ptr,
    mark_native_owner_admitted, mark_native_owner_quiescing, observation_api_v2_ptr,
    owner_is_active, owner_is_admitted_and_accepting, publish_host_api_table,
    register_native_owner, set_city_ready, sync_lifecycle_state, tool_api_v2_ptr,
};

#[test]
fn owner_paths_and_lifecycle_snapshot_work_without_runtime_lock() {
    let _guard = test_guard();
    let owner = SdHandle {
        slot: 99,
        generation: 1,
    };
    register_native_owner(
        owner,
        "test.native",
        PathBuf::from(r"C:\Games\SimCity\mods\test.native"),
        std::path::Path::new(r"C:\Games\SimCity\simoder"),
        PathBuf::from(r"C:\Games\SimCity"),
    );
    sync_lifecycle_state(SdLifecycleState::Ready, simoder_mods::SD_READY_RUNTIME);
    set_city_ready(true);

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
    // SAFETY: `state` is a valid local struct.
    let rc = unsafe { lifecycle_snapshot(owner, &mut state) };
    assert_eq!(rc, SdResult::Ok as u32);
    let flags = state.readiness_flags;
    assert_ne!(flags & SD_READY_CITY, 0);

    let mut buf = [0u8; 256];
    let mut len = 0usize;
    // SAFETY: Valid local buffers.
    let path_rc = unsafe {
        ext_query_mod_path(
            owner,
            SD_PATH_MOD_DIR,
            buf.as_mut_ptr(),
            buf.len(),
            &mut len,
        )
    };
    assert_eq!(path_rc, SdResult::Ok as u32);
    assert_eq!(
        std::str::from_utf8(&buf[..len]).unwrap(),
        r"C:\Games\SimCity\mods\test.native"
    );

    deactivate_native_owner(owner);
    // SAFETY: `state` is a valid local struct; deactivated owner must return Stale.
    let stale_rc = unsafe { lifecycle_snapshot(owner, &mut state) };
    assert_eq!(stale_rc, SdResult::Stale as u32);
}

#[test]
fn host_ext_table_pointer_is_stable_for_the_module_lifetime() {
    let _guard = test_guard();
    let owner = SdHandle {
        slot: 4_242,
        generation: 3,
    };
    register_native_owner(
        owner,
        "test.stable-ext",
        PathBuf::from(r"C:\Games\SimCity\mods\test.stable-ext"),
        std::path::Path::new(r"C:\Games\SimCity\simoder"),
        PathBuf::from(r"C:\Games\SimCity"),
    );
    let first = host_ext_v2_ptr(owner).expect("a registered owner publishes its ext table");
    assert_eq!(
        host_ext_v2_ptr(owner),
        Some(first),
        "repeated reads must publish one address"
    );
    // SAFETY: `first` is the stable owner-scoped allocation created above.
    let table = unsafe { *first };
    let header = table.header;
    assert_eq!(
        header.size as usize,
        std::mem::size_of::<super::SdHostExtV2Raw>(),
        "published table carries the ABI header"
    );
    assert_eq!(header.version, SD_HOST_EXT_V2_VERSION);
    let published_owner = table.owner;
    assert_eq!(published_owner, owner);
    let log_message = table.log_message;
    let query_mod_path = table.query_mod_path;
    assert!(log_message.is_some());
    assert!(query_mod_path.is_some());
    let vehicle = table.vehicle_dt_update;
    assert!(!vehicle.is_null(), "vehicle_dt_update must be published");
    // SAFETY: The host publishes its own `SdVehicleDtUpdateApiRaw` static.
    let vehicle_api = unsafe { *vehicle };
    let vehicle_header = vehicle_api.header;
    assert_eq!(
        vehicle_header.size as usize,
        std::mem::size_of::<crate::native_vehicle_hook::SdVehicleDtUpdateApiRaw>()
    );
    assert_eq!(vehicle_header.version, 1);
    let vehicle_subscribe = vehicle_api.subscribe;
    assert!(vehicle_subscribe.is_some());

    // Growing the owner table and refreshing an owner must not move the table.
    let other = SdHandle {
        slot: 4_243,
        generation: 1,
    };
    register_native_owner(
        other,
        "test.other-ext",
        PathBuf::from(r"C:\Games\SimCity\mods\test.other-ext"),
        std::path::Path::new(r"C:\Games\SimCity\simoder"),
        PathBuf::from(r"C:\Games\SimCity"),
    );
    register_native_owner(
        owner,
        "test.stable-ext-renamed",
        PathBuf::from(r"C:\Games\SimCity\mods\test.stable-ext"),
        std::path::Path::new(r"C:\Games\SimCity\simoder"),
        PathBuf::from(r"C:\Games\SimCity"),
    );
    assert_eq!(host_ext_v2_ptr(owner), Some(first));

    // The table outlives deactivation so Quiesce/Drain callbacks stay valid.
    deactivate_native_owner(owner);
    assert_eq!(host_ext_v2_ptr(owner), Some(first));
    // SAFETY: The allocation is retained by design; contents are unchanged.
    let vehicle_after_deactivate = unsafe { (*first).vehicle_dt_update };
    assert_eq!(vehicle_after_deactivate, vehicle);
    deactivate_native_owner(other);
}

#[test]
fn host_api_table_pointer_is_stable_until_process_exit() {
    let _guard = test_guard();
    let owner = SdHandle {
        slot: 4_244,
        generation: 2,
    };
    register_native_owner(
        owner,
        "test.stable-host-api",
        PathBuf::from(r"C:\Games\SimCity\mods\test.stable-host-api"),
        std::path::Path::new(r"C:\Games\SimCity\simoder"),
        PathBuf::from(r"C:\Games\SimCity"),
    );
    let table = SdHostApiV2Raw {
        header: SdHeader {
            size: std::mem::size_of::<SdHostApiV2Raw>() as u32,
            version: 4,
        },
        owner,
        lifecycle_api_ptr: lifecycle_api_ptr(),
        dispatch_api_ptr: 0,
        credential_api_ptr: 0,
        semantic_api_ptr: 0,
    };
    let first =
        publish_host_api_table(owner, table).expect("a registered owner publishes the host API");
    assert_eq!(host_api_ptr(owner), Some(first));
    // SAFETY: `first` is the stable owner-scoped allocation published above.
    let published = unsafe { *first };
    assert_eq!(published.owner, owner);
    assert_eq!(published.lifecycle_api_ptr, lifecycle_api_ptr());
    sync_lifecycle_state(SdLifecycleState::Ready, simoder_mods::SD_READY_RUNTIME);
    assert_eq!(host_api_ptr(owner), Some(first));
    deactivate_native_owner(owner);
    assert_eq!(
        host_api_ptr(owner),
        Some(first),
        "host tables stay retained to process exit"
    );
}

#[test]
fn tool_and_observation_tables_publish_stably_and_admission_gates_registration() {
    let _guard = test_guard();
    let owner = SdHandle {
        slot: 4_245,
        generation: 2,
    };
    register_native_owner(
        owner,
        "test.stable-tools",
        PathBuf::from(r"C:\Games\SimCity\mods\test.stable-tools"),
        std::path::Path::new(r"C:\Games\SimCity\simoder"),
        PathBuf::from(r"C:\Games\SimCity"),
    );
    let tool_first = tool_api_v2_ptr(owner).expect("tool table");
    let obs_first = observation_api_v2_ptr(owner).expect("observation table");
    assert_eq!(tool_api_v2_ptr(owner), Some(tool_first));
    assert_eq!(observation_api_v2_ptr(owner), Some(obs_first));
    // SAFETY: Stable owner-scoped allocations; fields are Copy.
    let (tool_header, tool_owner) = unsafe {
        let table = *tool_first;
        (table.header, table.owner)
    };
    // SAFETY: `tool_first` points at the retained tool table.
    let tool_register = unsafe { (*tool_first).register_tool };
    assert_eq!(
        tool_header.size as usize,
        std::mem::size_of::<crate::native_mod_tools::SdToolApiV2Raw>()
    );
    assert_eq!(
        tool_header.version,
        crate::native_mod_tools::SD_TOOL_API_V2_VERSION
    );
    assert_eq!(tool_owner, owner);
    assert!(tool_register.is_some());
    // SAFETY: Stable owner-scoped allocations; fields are Copy.
    let (obs_header, obs_owner) = unsafe {
        let table = *obs_first;
        (table.header, table.owner)
    };
    // SAFETY: `obs_first` points at the retained observation table.
    let obs_observe = unsafe { (*obs_first).observe };
    assert_eq!(
        obs_header.size as usize,
        std::mem::size_of::<crate::native_observation::SdObservationApiV2Raw>()
    );
    assert_eq!(
        obs_header.version,
        crate::native_observation::SD_OBSERVATION_API_V2_VERSION
    );
    assert_eq!(obs_owner, owner);
    assert!(obs_observe.is_some());

    assert!(!owner_is_admitted_and_accepting(owner));
    mark_native_owner_admitted(owner);
    assert!(owner_is_admitted_and_accepting(owner));
    mark_native_owner_quiescing(owner);
    assert!(!owner_is_admitted_and_accepting(owner));
    assert!(owner_is_active(owner));
    deactivate_native_owner(owner);
    assert!(!owner_is_active(owner));
    assert_eq!(tool_api_v2_ptr(owner), Some(tool_first));
    assert_eq!(observation_api_v2_ptr(owner), Some(obs_first));
}

/// Context for a callback that blocks during `subscribe_current`'s initial snapshot delivery.
struct InitialBlockingCtx {
    handle: UnsafeCell<SdHandle>,
    entered_tx: mpsc::Sender<()>,
    release_rx: Mutex<mpsc::Receiver<()>>,
    finished: AtomicBool,
}

unsafe extern "C" fn initial_blocking_callback(
    user: *mut c_void,
    _state: *const super::lifecycle::SdStateRaw,
) {
    // SAFETY: The test keeps `InitialBlockingCtx` alive until the callback returns.
    let ctx = unsafe { &*(user as *const InitialBlockingCtx) };
    let _ = ctx.entered_tx.send(());
    let _ = ctx.release_rx.lock().recv_timeout(Duration::from_secs(5));
    ctx.finished.store(true, Ordering::SeqCst);
}

#[test]
fn other_thread_unsubscribe_drains_initial_subscribe_current_callback() {
    let _guard = test_guard();
    let owner = test_owner(8_111);
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let mut ctx = InitialBlockingCtx {
        handle: UnsafeCell::new(SdHandle::default()),
        entered_tx,
        release_rx: Mutex::new(release_rx),
        finished: AtomicBool::new(false),
    };
    // Raw pointers are not `Send`; carry the addresses into the worker as integers.
    let ctx_addr = (&mut ctx as *mut InitialBlockingCtx).cast::<c_void>() as usize;
    let out_addr = ctx.handle.get() as usize;
    // The subscriber thread blocks inside the synchronous initial snapshot callback.
    let subscriber = thread::spawn(move || {
        let ctx_ptr = ctx_addr as *mut c_void;
        let out_ptr = out_addr as *mut SdHandle;
        // SAFETY: `ctx` outlives the call; the initial callback receives the same context.
        let rc = unsafe {
            lifecycle_subscribe_current(owner, Some(initial_blocking_callback), ctx_ptr, out_ptr)
        };
        // SAFETY: `lifecycle_subscribe_current` published the handle before the callback started.
        (rc, unsafe { *out_ptr })
    });
    entered_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("initial callback enters");
    // SAFETY: The handle was written before the callback signalled `entered_tx`; no one writes it now.
    let handle = unsafe { *ctx.handle.get() };
    assert_ne!(handle, SdHandle::default());
    assert_eq!(subscription_count(owner), 1);

    let (started_tx, started_rx) = mpsc::channel();
    let (result_tx, result_rx) = mpsc::channel();
    let unsubscriber = thread::spawn(move || {
        let _ = started_tx.send(());
        // SAFETY: `handle` is live and this thread is not in a lifecycle callback.
        let rc = unsafe { unsubscribe(handle) };
        let _ = result_tx.send(rc);
    });
    started_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("unsubscribe thread started");
    assert!(
        result_rx.recv_timeout(Duration::from_millis(150)).is_err(),
        "unsubscribe must wait for the in-flight initial callback"
    );
    assert!(!ctx.finished.load(Ordering::SeqCst));
    assert_eq!(subscription_count(owner), 1);

    release_tx.send(()).expect("release initial callback");
    let (subscribe_rc, subscribed_handle) = subscriber.join().expect("subscriber thread");
    assert_eq!(subscribe_rc, SdResult::Ok as u32);
    assert_eq!(subscribed_handle, handle);
    assert_eq!(
        result_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("unsubscribe returns"),
        SdResult::Ok as u32
    );
    unsubscriber.join().expect("unsubscribe thread");
    assert!(ctx.finished.load(Ordering::SeqCst));
    assert_eq!(subscription_count(owner), 0);
    notify_starting();
    assert!(
        entered_rx.try_recv().is_err(),
        "no callback after unsubscribe returned"
    );
    // SAFETY: The subscription was removed by the successful unsubscribe.
    assert_eq!(unsafe { unsubscribe(handle) }, SdResult::Stale as u32);
    deactivate_native_owner(owner);
}
