//! Native seam-hook ABI tests: C ABI table delivery, frame accessors, fixed-base refusal, owner
//! generation adoption/cleanup, bounded JSON metadata and fail-closed pointer handling.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

use parking_lot::Mutex;
use simoder_mods::{SdHandle, SdResult};

use super::*;
use crate::hooks::{
    DispatchOutcome, HookFault, HookFrame, NativeValue, global_hook_registry,
    resolve_target_or_seam,
};

struct OwnerGuard(SdHandle);

impl Drop for OwnerGuard {
    fn drop(&mut self) {
        crate::native_host_ext::deactivate_native_owner(self.0);
    }
}

fn owner(slot: u32, generation: u32, mod_id: &str) -> OwnerGuard {
    let owner = SdHandle { slot, generation };
    crate::native_host_ext::register_native_owner(
        owner,
        mod_id,
        PathBuf::from(r"C:\test\mods\native"),
        Path::new(r"C:\test\simoder"),
        PathBuf::from(r"C:\test"),
    );
    OwnerGuard(owner)
}

fn dispatch(
    target: &'static TargetDescriptor,
    this: usize,
    args: Vec<NativeValue>,
    base: impl Fn(&mut HookFrame) -> Result<(), HookFault> + Send + Sync + 'static,
) -> DispatchOutcome {
    let frame = HookFrame::new(target, this, args).expect("valid frame");
    global_hook_registry().dispatch_with(target.id, frame, base)
}

fn value(ty: u32, bits: u64) -> SdHookValueRaw {
    SdHookValueRaw {
        ty,
        reserved: 0,
        bits,
    }
}

fn table(owner: SdHandle) -> &'static SdHostHooksV1Raw {
    // SAFETY: the test registered `owner` and the host table is retained for process lifetime.
    unsafe { &*host_hooks_v1_ptr(owner).expect("published host hooks table") }
}

unsafe fn read_u32(value: *const SdHookValueRaw) -> (u32, u32, u32) {
    // SAFETY: caller passes a valid SdHookValueRaw pointer.
    let raw = unsafe { &*value };
    (raw.ty, raw.reserved, raw.bits as u32)
}

#[allow(clippy::too_many_arguments)]
fn register(
    table: &SdHostHooksV1Raw,
    owner: SdHandle,
    kind: u32,
    target: &str,
    key: &str,
    priority: i32,
    callback: SdHookCallbackRaw,
    user: *mut c_void,
) -> Result<u64, u32> {
    let register_hook = table.register_hook.expect("register_hook");
    let mut id = 0u64;
    // SAFETY: all pointers reference valid buffers for the duration of the call.
    let rc = unsafe {
        register_hook(
            owner,
            kind,
            target.as_ptr(),
            target.len() as u32,
            key.as_ptr(),
            key.len() as u32,
            priority,
            Some(callback),
            user,
            &mut id,
        )
    };
    if rc == SdResult::Ok as u32 {
        Ok(id)
    } else {
        Err(rc)
    }
}

fn unregister(table: &SdHostHooksV1Raw, owner: SdHandle, id: u64) -> u32 {
    // SAFETY: host-issued table and hook id.
    unsafe { (table.unregister_hook.expect("unregister_hook"))(owner, id) }
}

fn read_json(table: &SdHostHooksV1Raw, target: Option<&str>, call: &str) -> serde_json::Value {
    let describe = table.describe_target.expect("describe_target");
    let list = table.list_hooks.expect("list_hooks");
    let inspect = table.inspect_target.expect("inspect_target");
    let mut required = 0u32;
    let target = target.unwrap_or("");
    // SAFETY: all pointers are valid; a zero-capacity query must return BUFFER_SMALL with length.
    let rc = unsafe {
        match call {
            "describe" => describe(
                owner_of(table),
                target.as_ptr(),
                target.len() as u32,
                std::ptr::null_mut(),
                0,
                &mut required,
            ),
            "list" => list(
                owner_of(table),
                target.as_ptr(),
                target.len() as u32,
                std::ptr::null_mut(),
                0,
                &mut required,
            ),
            _ => inspect(
                owner_of(table),
                target.as_ptr(),
                target.len() as u32,
                std::ptr::null_mut(),
                0,
                &mut required,
            ),
        }
    };
    assert_eq!(
        rc,
        SdResult::BufferSmall as u32,
        "zero-capacity query must report required size"
    );
    assert!(required > 0);
    let mut buffer = vec![0u8; required as usize];
    // SAFETY: buffer capacity equals the required size reported above.
    let rc = unsafe {
        match call {
            "describe" => describe(
                owner_of(table),
                target.as_ptr(),
                target.len() as u32,
                buffer.as_mut_ptr(),
                required,
                &mut required,
            ),
            "list" => list(
                owner_of(table),
                target.as_ptr(),
                target.len() as u32,
                buffer.as_mut_ptr(),
                required,
                &mut required,
            ),
            _ => inspect(
                owner_of(table),
                target.as_ptr(),
                target.len() as u32,
                buffer.as_mut_ptr(),
                required,
                &mut required,
            ),
        }
    };
    assert_eq!(rc, SdResult::Ok as u32);
    serde_json::from_slice(&buffer[..required as usize]).expect("valid JSON response")
}

fn owner_of(table: &SdHostHooksV1Raw) -> SdHandle {
    table.owner
}

struct ChainState {
    order: Mutex<Vec<&'static str>>,
    pre_a_calls: AtomicU32,
    pre_b_calls: AtomicU32,
    override_calls: AtomicU32,
    post_calls: AtomicU32,
    saw_target: AtomicBool,
    saw_self: AtomicBool,
}

impl Default for ChainState {
    fn default() -> Self {
        Self {
            order: Mutex::new(Vec::new()),
            pre_a_calls: AtomicU32::new(0),
            pre_b_calls: AtomicU32::new(0),
            override_calls: AtomicU32::new(0),
            post_calls: AtomicU32::new(0),
            saw_target: AtomicBool::new(false),
            saw_self: AtomicBool::new(false),
        }
    }
}

unsafe extern "C" fn chain_pre_a(user: *mut c_void, frame: *const SdHookFrameRaw) -> u32 {
    // SAFETY: user is the live ChainState passed to register_hook; frame is host-owned.
    let state = unsafe { &*(user as *const ChainState) };
    let raw = unsafe { &*frame };
    state.order.lock().push("pre_a");
    state.pre_a_calls.fetch_add(1, Ordering::SeqCst);
    let target_ptr = raw.target_ptr;
    let target_len = raw.target_len;
    // SAFETY: target bytes are valid for this callback invocation.
    let target = unsafe { std::slice::from_raw_parts(target_ptr, target_len as usize) };
    let expected = resolve_target_or_seam("trafficEntryLaneChoice").unwrap();
    state
        .saw_target
        .store(target == expected.id.as_str().as_bytes(), Ordering::SeqCst);
    state.saw_self.store(
        raw.self_present == 1 && raw.arg_count == 3,
        Ordering::SeqCst,
    );
    let mut arg = SdHookValueRaw::default();
    let get_arg = raw.get_arg.expect("get_arg");
    // SAFETY: valid frame and output pointer.
    let rc = unsafe { get_arg(frame, 0, &mut arg) };
    if rc != SdResult::Ok as u32 {
        return rc;
    }
    let (ty, reserved, bits) = unsafe { read_u32(&arg) };
    if ty != SD_HOOK_VALUE_U32 || reserved != 0 || bits != 5 {
        return SdResult::Invalid as u32;
    }
    let set_arg = raw.set_arg.expect("set_arg");
    let updated = value(SD_HOOK_VALUE_U32, 6);
    // SAFETY: valid frame and input pointer.
    unsafe { set_arg(frame, 0, &updated) }
}

unsafe extern "C" fn chain_pre_b(user: *mut c_void, frame: *const SdHookFrameRaw) -> u32 {
    // SAFETY: user is the live ChainState; frame is host-owned.
    let state = unsafe { &*(user as *const ChainState) };
    let raw = unsafe { &*frame };
    state.order.lock().push("pre_b");
    state.pre_b_calls.fetch_add(1, Ordering::SeqCst);
    let mut arg = SdHookValueRaw::default();
    let get_arg = raw.get_arg.expect("get_arg");
    // SAFETY: valid frame and output pointer.
    let rc = unsafe { get_arg(frame, 0, &mut arg) };
    if rc != SdResult::Ok as u32 {
        return rc;
    }
    let (ty, _, bits) = unsafe { read_u32(&arg) };
    if ty != SD_HOOK_VALUE_U32 || bits != 6 {
        return SdResult::Invalid as u32;
    }
    SdResult::Ok as u32
}

unsafe extern "C" fn chain_override(user: *mut c_void, frame: *const SdHookFrameRaw) -> u32 {
    // SAFETY: user is the live ChainState; frame is host-owned.
    let state = unsafe { &*(user as *const ChainState) };
    let raw = unsafe { &*frame };
    state.order.lock().push("override");
    state.override_calls.fetch_add(1, Ordering::SeqCst);
    let next = raw.next.expect("next");
    let mut inner = SdHookValueRaw::default();
    let mut present = 0u32;
    // SAFETY: valid frame and output pointers.
    let rc = unsafe { next(frame, &mut inner, &mut present) };
    if rc != SdResult::Ok as u32 || present != 1 {
        return SdResult::Invalid as u32;
    }
    let (ty, _, bits) = unsafe { read_u32(&inner) };
    if ty != SD_HOOK_VALUE_U32 {
        return SdResult::Invalid as u32;
    }
    let set_return = raw.set_return.expect("set_return");
    let result = value(SD_HOOK_VALUE_U32, u64::from(bits + 100));
    // SAFETY: valid frame and input pointer.
    unsafe { set_return(frame, &result) }
}

unsafe extern "C" fn chain_post(user: *mut c_void, frame: *const SdHookFrameRaw) -> u32 {
    // SAFETY: user is the live ChainState; frame is host-owned.
    let state = unsafe { &*(user as *const ChainState) };
    let raw = unsafe { &*frame };
    state.order.lock().push("post");
    state.post_calls.fetch_add(1, Ordering::SeqCst);
    let get_return = raw.get_return.expect("get_return");
    let mut current = SdHookValueRaw::default();
    let mut present = 0u32;
    // SAFETY: valid frame and output pointers.
    let rc = unsafe { get_return(frame, &mut current, &mut present) };
    if rc != SdResult::Ok as u32 || present != 1 {
        return SdResult::Invalid as u32;
    }
    let (ty, _, bits) = unsafe { read_u32(&current) };
    if ty != SD_HOOK_VALUE_U32 || bits != 107 {
        return SdResult::Invalid as u32;
    }
    let set_return = raw.set_return.expect("set_return");
    let result = value(SD_HOOK_VALUE_U32, 108);
    // SAFETY: valid frame and input pointer.
    unsafe { set_return(frame, &result) }
}

#[test]
fn native_pre_post_override_chain_and_json_metadata() {
    let _guard = NATIVE_HOOKS_TEST_LOCK.lock();
    let owner = owner(7_101, 1, "test.native.chain");
    let table = table(owner.0);
    assert_eq!(table.header.version, 1);
    let target = resolve_target_or_seam("trafficEntryLaneChoice").unwrap();
    let state = Box::new(ChainState::default());
    let user = state.as_ref() as *const ChainState as *mut c_void;

    let pre_a = register(
        table,
        owner.0,
        SD_HOOK_KIND_PRE,
        "trafficEntryLaneChoice",
        "a",
        1,
        chain_pre_a,
        user,
    )
    .expect("pre a");
    let pre_b = register(
        table,
        owner.0,
        SD_HOOK_KIND_PRE,
        "trafficEntryLaneChoice",
        "b",
        5,
        chain_pre_b,
        user,
    )
    .expect("pre b");
    let over = register(
        table,
        owner.0,
        SD_HOOK_KIND_OVERRIDE,
        "trafficEntryLaneChoice",
        "ov",
        0,
        chain_override,
        user,
    )
    .expect("override");
    let post = register(
        table,
        owner.0,
        SD_HOOK_KIND_POST,
        "trafficEntryLaneChoice",
        "p",
        0,
        chain_post,
        user,
    )
    .expect("post");

    let outcome = dispatch(
        target,
        0x1234,
        vec![
            NativeValue::U32(5),
            NativeValue::U32(0),
            NativeValue::U32(0),
        ],
        |frame| {
            let arg0 = match frame.arg(0) {
                Ok(NativeValue::U32(value)) => value,
                other => panic!("unexpected arg: {other:?}"),
            };
            frame.set_body_return(NativeValue::U32(arg0 + 1))
        },
    );
    assert!(outcome.fatal.is_none(), "fatal={:?}", outcome.fatal);
    assert_eq!(outcome.frame.get_return(), Some(NativeValue::U32(108)));
    assert_eq!(
        *state.order.lock(),
        vec!["pre_a", "pre_b", "override", "post"]
    );
    assert_eq!(state.pre_a_calls.load(Ordering::SeqCst), 1);
    assert_eq!(state.pre_b_calls.load(Ordering::SeqCst), 1);
    assert_eq!(state.override_calls.load(Ordering::SeqCst), 1);
    assert_eq!(state.post_calls.load(Ordering::SeqCst), 1);
    assert!(state.saw_target.load(Ordering::SeqCst));
    assert!(state.saw_self.load(Ordering::SeqCst));

    // Metadata buffers are bounded JSON with required-length reporting.
    let mut required = 0u32;
    let list_targets = table.list_targets.expect("list_targets");
    // SAFETY: valid buffers; a tiny buffer must fail with BUFFER_SMALL and set out_len.
    let rc = unsafe { list_targets(owner.0, std::ptr::null_mut(), 0, &mut required) };
    assert_eq!(rc, SdResult::BufferSmall as u32);
    assert!(required > 8);
    let mut targets_buf = vec![0u8; required as usize];
    // SAFETY: buffer capacity equals required length.
    assert_eq!(
        unsafe { list_targets(owner.0, targets_buf.as_mut_ptr(), required, &mut required) },
        SdResult::Ok as u32
    );
    let targets: Vec<String> =
        serde_json::from_slice(&targets_buf[..required as usize]).expect("targets JSON");
    assert!(targets.iter().any(|id| id == target.id.as_str()));

    let described = read_json(table, Some("trafficEntryLaneChoice"), "describe");
    assert_eq!(described["id"], target.id.as_str());
    assert_eq!(described["basePolicy"], "overridable");
    assert_eq!(described["hasImplicitThis"], true);
    assert_eq!(described["args"].as_array().expect("args").len(), 3);
    assert_eq!(described["allowBlock"], true);

    let hooks = read_json(table, Some("trafficEntryLaneChoice"), "list");
    let hooks = hooks.as_array().expect("hook array");
    assert_eq!(hooks.len(), 4);
    assert!(hooks.iter().all(|record| record["origin"] == "native"));
    assert!(
        hooks
            .iter()
            .any(|record| record["id"].as_u64() == Some(over))
    );

    let inspected = read_json(table, Some("trafficEntryLaneChoice"), "inspect");
    assert_eq!(inspected["winner"].as_u64(), Some(over));
    assert_eq!(inspected["pre"].as_array().expect("pre").len(), 2);
    assert_eq!(inspected["post"].as_array().expect("post").len(), 1);
    assert_eq!(
        inspected["overrides"].as_array().expect("overrides").len(),
        1
    );
    let pre_ids: Vec<u64> = inspected["pre"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["id"].as_u64())
        .collect();
    assert_eq!(pre_ids, vec![pre_a, pre_b]);

    for id in [pre_a, pre_b, over, post] {
        assert_eq!(unregister(table, owner.0, id), SdResult::Ok as u32);
    }
    let plain = dispatch(
        target,
        0x1234,
        vec![
            NativeValue::U32(5),
            NativeValue::U32(0),
            NativeValue::U32(0),
        ],
        |frame| {
            let arg0 = match frame.arg(0) {
                Ok(NativeValue::U32(value)) => value,
                other => panic!("unexpected arg: {other:?}"),
            };
            frame.set_body_return(NativeValue::U32(arg0 + 1))
        },
    );
    assert!(plain.fatal.is_none());
    assert_eq!(plain.frame.get_return(), Some(NativeValue::U32(6)));
    drop(state);
    drop(owner);
}

struct FieldState {
    field_roundtrip: AtomicBool,
    pointer_denied: AtomicBool,
    block_rc: AtomicU32,
    next_rc: AtomicU32,
    unknown_rc: AtomicU32,
    wrong_rc: AtomicU32,
}

impl Default for FieldState {
    fn default() -> Self {
        Self {
            field_roundtrip: AtomicBool::new(false),
            pointer_denied: AtomicBool::new(false),
            block_rc: AtomicU32::new(0),
            next_rc: AtomicU32::new(0),
            unknown_rc: AtomicU32::new(0),
            wrong_rc: AtomicU32::new(0),
        }
    }
}

unsafe extern "C" fn fields_pre(user: *mut c_void, frame: *const SdHookFrameRaw) -> u32 {
    // SAFETY: user is the live FieldState; frame is host-owned.
    let state = unsafe { &*(user as *const FieldState) };
    let raw = unsafe { &*frame };
    let set_field = raw.set_field.expect("set_field");
    let get_field = raw.get_field.expect("get_field");
    let name = b"originX";
    let value_in = value(SD_HOOK_VALUE_F32, u64::from(12.5f32.to_bits()));
    // SAFETY: valid frame/name/value pointers.
    if unsafe { set_field(frame, name.as_ptr(), name.len() as u32, &value_in) }
        != SdResult::Ok as u32
    {
        return SdResult::OperationFailed as u32;
    }
    let mut out = SdHookValueRaw::default();
    // SAFETY: valid frame/name/output pointers.
    if unsafe { get_field(frame, name.as_ptr(), name.len() as u32, &mut out) }
        != SdResult::Ok as u32
    {
        return SdResult::OperationFailed as u32;
    }
    if out.ty != SD_HOOK_VALUE_F32 || f32::from_bits(out.bits as u32) != 12.5 {
        return SdResult::OperationFailed as u32;
    }
    state.field_roundtrip.store(true, Ordering::SeqCst);
    // Unknown field names fail closed.
    let unknown = b"missing";
    // SAFETY: valid pointers; unknown name must be rejected.
    let unknown_rc = unsafe { get_field(frame, unknown.as_ptr(), unknown.len() as u32, &mut out) };
    state.unknown_rc.store(unknown_rc, Ordering::SeqCst);
    // Unknown value tag for a declared field fails closed.
    let wrong = value(99, 7);
    // SAFETY: valid pointers; unknown tag must be rejected.
    let wrong_rc = unsafe { set_field(frame, name.as_ptr(), name.len() as u32, &wrong) };
    state.wrong_rc.store(wrong_rc, Ordering::SeqCst);
    let block = raw.block.expect("block");
    // SAFETY: fixed-base target refuses block; null fallback.
    let rc = unsafe { block(frame, std::ptr::null()) };
    state.block_rc.store(rc, Ordering::SeqCst);
    let next = raw.next.expect("next");
    let mut out_next = SdHookValueRaw::default();
    let mut present = 0u32;
    // SAFETY: pre callbacks cannot call next; must be refused.
    let rc = unsafe { next(frame, &mut out_next, &mut present) };
    state.next_rc.store(rc, Ordering::SeqCst);
    SdResult::Ok as u32
}

unsafe extern "C" fn pointer_pre(user: *mut c_void, frame: *const SdHookFrameRaw) -> u32 {
    // SAFETY: user is the live FieldState; frame is host-owned.
    let state = unsafe { &*(user as *const FieldState) };
    let raw = unsafe { &*frame };
    let mut out = SdHookValueRaw::default();
    // SAFETY: pointer-typed argument must be denied, not exposed as bits.
    let rc = unsafe { (raw.get_arg.expect("get_arg"))(frame, 0, &mut out) };
    state
        .pointer_denied
        .store(rc == SdResult::Denied as u32, Ordering::SeqCst);
    SdResult::Ok as u32
}

unsafe extern "C" fn blocking_pre(user: *mut c_void, frame: *const SdHookFrameRaw) -> u32 {
    // SAFETY: user is unused; frame is host-owned.
    let _ = user;
    let raw = unsafe { &*frame };
    let fallback = value(SD_HOOK_VALUE_U32, 77);
    // SAFETY: valid frame and fallback pointer.
    unsafe { (raw.block.expect("block"))(frame, &fallback) }
}

#[test]
fn native_fields_fixed_base_and_pointer_slots_fail_closed() {
    let _guard = NATIVE_HOOKS_TEST_LOCK.lock();
    let owner = owner(7_102, 1, "test.native.fields");
    let table = table(owner.0);
    let state = Box::new(FieldState::default());
    let user = state.as_ref() as *const FieldState as *mut c_void;

    // cZoningGrid.Init is a fixed-base target with a verified field layout.
    let init = resolve_target_or_seam("cZoningGrid.Init").unwrap();
    let mut memory = vec![0u8; 0x800];
    let this = memory.as_mut_ptr() as usize;
    let init_args = vec![NativeValue::F32(1.0); init.signature.args.len()];
    let pre = register(
        table,
        owner.0,
        SD_HOOK_KIND_PRE,
        "cZoningGrid.Init",
        "fields",
        0,
        fields_pre,
        user,
    )
    .expect("pre");
    // Fixed-base targets refuse override registration at the native boundary.
    let refused = register(
        table,
        owner.0,
        SD_HOOK_KIND_OVERRIDE,
        "cZoningGrid.Init",
        "ov",
        0,
        fields_pre,
        user,
    );
    assert_eq!(refused, Err(SdResult::Denied as u32));
    let base_calls = std::sync::Arc::new(AtomicU32::new(0));
    let calls = std::sync::Arc::clone(&base_calls);
    let outcome = dispatch(init, this, init_args, move |frame| {
        calls.fetch_add(1, Ordering::SeqCst);
        frame.set_body_return(NativeValue::U32(0))
    });
    assert!(outcome.fatal.is_none(), "fatal={:?}", outcome.fatal);
    assert_eq!(
        base_calls.load(Ordering::SeqCst),
        1,
        "a refused block must still run the base body"
    );
    assert!(state.field_roundtrip.load(Ordering::SeqCst));
    assert_eq!(
        state.block_rc.load(Ordering::SeqCst),
        SdResult::Denied as u32
    );
    assert_eq!(
        state.next_rc.load(Ordering::SeqCst),
        SdResult::Denied as u32
    );
    assert_eq!(
        state.unknown_rc.load(Ordering::SeqCst),
        SdResult::Invalid as u32
    );
    assert_eq!(
        state.wrong_rc.load(Ordering::SeqCst),
        SdResult::Invalid as u32
    );
    let written = f32::from_le_bytes(memory[0x708..0x70C].try_into().unwrap());
    assert_eq!(
        written, 12.5,
        "declared field write must reach the live receiver"
    );
    assert_eq!(unregister(table, owner.0, pre), SdResult::Ok as u32);

    // Pointer-typed arguments are opaque: reading them fails closed.
    let remove = resolve_target_or_seam("cZoningGrid.RemoveParcel").unwrap();
    let pre = register(
        table,
        owner.0,
        SD_HOOK_KIND_PRE,
        "cZoningGrid.RemoveParcel",
        "ptr",
        0,
        pointer_pre,
        user,
    )
    .expect("pre ptr");
    let outcome = dispatch(
        remove,
        this,
        vec![NativeValue::Ptr(0x2000)],
        |_frame| Ok(()),
    );
    assert!(outcome.fatal.is_none(), "fatal={:?}", outcome.fatal);
    assert!(state.pointer_denied.load(Ordering::SeqCst));
    assert_eq!(unregister(table, owner.0, pre), SdResult::Ok as u32);

    // A pre hook may block an overridable target with an optional fallback.
    let lane = resolve_target_or_seam("trafficEntryLaneChoice").unwrap();
    let pre = register(
        table,
        owner.0,
        SD_HOOK_KIND_PRE,
        "trafficEntryLaneChoice",
        "block",
        0,
        blocking_pre,
        user,
    )
    .expect("pre block");
    let base_calls = std::sync::Arc::new(AtomicU32::new(0));
    let calls = std::sync::Arc::clone(&base_calls);
    let outcome = dispatch(
        lane,
        0x1234,
        vec![
            NativeValue::U32(1),
            NativeValue::U32(2),
            NativeValue::U32(3),
        ],
        move |frame| {
            calls.fetch_add(1, Ordering::SeqCst);
            frame.set_body_return(NativeValue::U32(999))
        },
    );
    assert!(outcome.fatal.is_none(), "fatal={:?}", outcome.fatal);
    assert_eq!(base_calls.load(Ordering::SeqCst), 0);
    assert_eq!(outcome.frame.get_return(), Some(NativeValue::U32(77)));
    assert_eq!(unregister(table, owner.0, pre), SdResult::Ok as u32);
    drop(state);
    drop(owner);
}

unsafe extern "C" fn reload_post_a(user: *mut c_void, frame: *const SdHookFrameRaw) -> u32 {
    let _ = user;
    let raw = unsafe { &*frame };
    let result = value(SD_HOOK_VALUE_U32, 5);
    // SAFETY: valid frame and value pointer.
    unsafe { (raw.set_return.expect("set_return"))(frame, &result) }
}

unsafe extern "C" fn reload_post_b(user: *mut c_void, frame: *const SdHookFrameRaw) -> u32 {
    let _ = user;
    let raw = unsafe { &*frame };
    let result = value(SD_HOOK_VALUE_U32, 7);
    // SAFETY: valid frame and value pointer.
    unsafe { (raw.set_return.expect("set_return"))(frame, &result) }
}

#[test]
fn native_generation_adoption_cleanup_and_input_validation() {
    let _guard = NATIVE_HOOKS_TEST_LOCK.lock();
    let lane = resolve_target_or_seam("trafficEntryLaneChoice").unwrap();
    let old_owner = owner(7_103, 1, "test.native.reload");
    let new_owner = owner(7_104, 2, "test.native.reload");
    let old_table = table(old_owner.0);
    let new_table = table(new_owner.0);
    let args = || {
        vec![
            NativeValue::U32(1),
            NativeValue::U32(2),
            NativeValue::U32(3),
        ]
    };

    let first = register(
        old_table,
        old_owner.0,
        SD_HOOK_KIND_POST,
        "trafficEntryLaneChoice",
        "p",
        0,
        reload_post_a,
        std::ptr::null_mut(),
    )
    .expect("old post");
    let outcome = dispatch(lane, 0, args(), |frame| {
        frame.set_body_return(NativeValue::U32(1))
    });
    assert_eq!(outcome.frame.get_return(), Some(NativeValue::U32(5)));

    // New generation with the same (target, kind, key) adopts the existing record.
    let second = register(
        new_table,
        new_owner.0,
        SD_HOOK_KIND_POST,
        "trafficEntryLaneChoice",
        "p",
        0,
        reload_post_b,
        std::ptr::null_mut(),
    )
    .expect("new post");
    assert_eq!(first, second, "adoption keeps the hook id");
    let outcome = dispatch(lane, 0, args(), |frame| {
        frame.set_body_return(NativeValue::U32(1))
    });
    assert_eq!(outcome.frame.get_return(), Some(NativeValue::U32(7)));

    // Retiring the old generation must keep the adopted record owned by the new generation.
    crate::native_host_ext::deactivate_native_owner(old_owner.0);
    let outcome = dispatch(lane, 0, args(), |frame| {
        frame.set_body_return(NativeValue::U32(1))
    });
    assert_eq!(outcome.frame.get_return(), Some(NativeValue::U32(7)));
    // Old generation can no longer remove the adopted record.
    assert_eq!(
        unregister(old_table, old_owner.0, first),
        SdResult::Invalid as u32
    );

    // Deactivating the current owner removes its hooks.
    crate::native_host_ext::deactivate_native_owner(new_owner.0);
    let outcome = dispatch(lane, 0, args(), |frame| {
        frame.set_body_return(NativeValue::U32(1))
    });
    assert_eq!(outcome.frame.get_return(), Some(NativeValue::U32(1)));

    // Input validation: unknown owner, bad kind, bad/large target, null callback/output.
    let validate_owner = owner(7_105, 1, "test.native.validate");
    let validate_table = table(validate_owner.0);
    let unknown = SdHandle {
        slot: 7_999,
        generation: 1,
    };
    assert_eq!(
        register(
            validate_table,
            unknown,
            SD_HOOK_KIND_PRE,
            "trafficEntryLaneChoice",
            "k",
            0,
            reload_post_a,
            std::ptr::null_mut()
        ),
        Err(SdResult::Stale as u32)
    );
    assert_eq!(
        register(
            validate_table,
            validate_owner.0,
            9,
            "trafficEntryLaneChoice",
            "k",
            0,
            reload_post_a,
            std::ptr::null_mut()
        ),
        Err(SdResult::Invalid as u32)
    );
    assert_eq!(
        register(
            validate_table,
            validate_owner.0,
            SD_HOOK_KIND_PRE,
            "",
            "k",
            0,
            reload_post_a,
            std::ptr::null_mut()
        ),
        Err(SdResult::Invalid as u32)
    );
    let long_target = "x".repeat(200);
    assert_eq!(
        register(
            validate_table,
            validate_owner.0,
            SD_HOOK_KIND_PRE,
            &long_target,
            "k",
            0,
            reload_post_a,
            std::ptr::null_mut()
        ),
        Err(SdResult::Invalid as u32)
    );
    let register_hook = validate_table.register_hook.unwrap();
    let target = "trafficEntryLaneChoice";
    let mut id = 0u64;
    // SAFETY: valid table; testing null callback and null output guards.
    let rc = unsafe {
        register_hook(
            validate_owner.0,
            SD_HOOK_KIND_PRE,
            target.as_ptr(),
            target.len() as u32,
            std::ptr::null(),
            0,
            0,
            None,
            std::ptr::null_mut(),
            &mut id,
        )
    };
    assert_eq!(rc, SdResult::Invalid as u32);
    // SAFETY: valid table; null output pointer must be rejected.
    let rc = unsafe {
        register_hook(
            validate_owner.0,
            SD_HOOK_KIND_PRE,
            target.as_ptr(),
            target.len() as u32,
            std::ptr::null(),
            0,
            0,
            Some(reload_post_a),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    assert_eq!(rc, SdResult::Invalid as u32);
    // SAFETY: unknown owner must not write metadata.
    let mut len = 0u32;
    let list = validate_table.list_targets.unwrap();
    assert_eq!(
        unsafe { list(unknown, std::ptr::null_mut(), 0, &mut len) },
        SdResult::Stale as u32
    );
    // SAFETY: null out_len must be rejected.
    assert_eq!(
        unsafe {
            list(
                validate_owner.0,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
            )
        },
        SdResult::Invalid as u32
    );
    // SAFETY: removing an unknown hook id is invalid.
    assert_eq!(
        unregister(validate_table, validate_owner.0, 9_999_999),
        SdResult::Invalid as u32
    );
    // SAFETY: valid owner and buffers; unknown target is invalid.
    let describe = validate_table.describe_target.unwrap();
    let bogus = b"not.a.target";
    let mut buffer = [0u8; 64];
    assert_eq!(
        unsafe {
            describe(
                validate_owner.0,
                bogus.as_ptr(),
                bogus.len() as u32,
                buffer.as_mut_ptr(),
                64,
                &mut len,
            )
        },
        SdResult::Invalid as u32
    );

    // Value validation through a live pre callback: bad tag, reserved bits and NaN fail closed.
    struct ValidateState {
        rejected: AtomicU32,
    }
    let validate = Box::new(ValidateState {
        rejected: AtomicU32::new(0),
    });
    unsafe extern "C" fn validate_pre(user: *mut c_void, frame: *const SdHookFrameRaw) -> u32 {
        let state = unsafe { &*(user as *const ValidateState) };
        let raw = unsafe { &*frame };
        let set_arg = raw.set_arg.expect("set_arg");
        let bad_tag = value(99, 1);
        let reserved = SdHookValueRaw {
            ty: SD_HOOK_VALUE_U32,
            reserved: 1,
            bits: 1,
        };
        let nan = value(SD_HOOK_VALUE_F64, f64::NAN.to_bits());
        let mut failures = 0u32;
        for bad in [bad_tag, reserved, nan] {
            // SAFETY: valid frame and value pointer.
            if unsafe { set_arg(frame, 0, &bad) } != SdResult::Invalid as u32 {
                failures += 1;
            }
        }
        state.rejected.store(failures, Ordering::SeqCst);
        SdResult::Ok as u32
    }
    let user = validate.as_ref() as *const ValidateState as *mut c_void;
    let pre = register(
        validate_table,
        validate_owner.0,
        SD_HOOK_KIND_PRE,
        "trafficEntryLaneChoice",
        "v",
        0,
        validate_pre,
        user,
    )
    .expect("validate pre");
    let outcome = dispatch(
        lane,
        0,
        vec![
            NativeValue::U32(1),
            NativeValue::U32(2),
            NativeValue::U32(3),
        ],
        |frame| frame.set_body_return(NativeValue::U32(1)),
    );
    assert!(outcome.fatal.is_none(), "fatal={:?}", outcome.fatal);
    assert_eq!(
        validate.rejected.load(Ordering::SeqCst),
        0,
        "bad tags/reserved/NaN must be rejected"
    );
    assert_eq!(
        unregister(validate_table, validate_owner.0, pre),
        SdResult::Ok as u32
    );
    drop(validate);
    drop(old_owner);
    drop(new_owner);
    drop(validate_owner);
}
#[test]
fn retiring_older_generation_does_not_resurrect_adopted_older_hooks() {
    let _guard = NATIVE_HOOKS_TEST_LOCK.lock();
    let lane = resolve_target_or_seam("trafficEntryLaneChoice").unwrap();
    let old_owner = owner(7_201, 1, "test.native.chain");
    let mid_owner = owner(7_202, 2, "test.native.chain");
    let newest_owner = owner(7_203, 3, "test.native.chain");
    let old_table = table(old_owner.0);
    let mid_table = table(mid_owner.0);
    let _newest_table = table(newest_owner.0);
    let args = || {
        vec![
            NativeValue::U32(1),
            NativeValue::U32(2),
            NativeValue::U32(3),
        ]
    };

    // Generation 1 registers "a"; generation 2 adopts it and adds "b".
    let first = register(
        old_table,
        old_owner.0,
        SD_HOOK_KIND_POST,
        "trafficEntryLaneChoice",
        "a",
        0,
        reload_post_a,
        std::ptr::null_mut(),
    )
    .expect("gen1 post a");
    let adopted = register(
        mid_table,
        mid_owner.0,
        SD_HOOK_KIND_POST,
        "trafficEntryLaneChoice",
        "a",
        0,
        reload_post_b,
        std::ptr::null_mut(),
    )
    .expect("gen2 adopts a");
    assert_eq!(adopted, first, "adoption keeps the record id");
    register(
        mid_table,
        mid_owner.0,
        SD_HOOK_KIND_POST,
        "trafficEntryLaneChoice",
        "b",
        0,
        reload_post_b,
        std::ptr::null_mut(),
    )
    .expect("gen2 post b");

    // Retire generation 1 while generation 2 is live: the adopted record stays owned by gen 2.
    crate::native_host_ext::deactivate_native_owner(old_owner.0);
    // Now generation 3 is already live; retiring generation 2 must remove "a" and "b" instead of
    // handing "a" back to the already-retired generation 1.
    crate::native_host_ext::deactivate_native_owner(mid_owner.0);
    let outcome = dispatch(lane, 0, args(), |frame| {
        frame.set_body_return(NativeValue::U32(1))
    });
    assert_eq!(
        outcome.frame.get_return(),
        Some(NativeValue::U32(1)),
        "no retired-generation callback may be resurrected"
    );
}
#[test]
fn native_clock_override_fault_is_neutral_and_never_runs_stock() {
    unsafe extern "C" fn clock_fail(_user: *mut c_void, _frame: *const SdHookFrameRaw) -> u32 {
        SdResult::OperationFailed as u32
    }

    let _guard = NATIVE_HOOKS_TEST_LOCK.lock();
    let clock_owner = owner(7_301, 1, "test.native.clock");
    let clock_table = table(clock_owner.0);
    register(
        clock_table,
        clock_owner.0,
        SD_HOOK_KIND_OVERRIDE,
        "clock.EAWebKit.appTimeCallbackSlot",
        "broken",
        0,
        clock_fail,
        std::ptr::null_mut(),
    )
    .expect("clock override");
    let target = resolve_target_or_seam("clock.EAWebKit.appTimeCallbackSlot").unwrap();
    let frame = HookFrame::new(target, 0, Vec::new()).unwrap();
    let stock_calls = Arc::new(AtomicUsize::new(0));
    let calls = Arc::clone(&stock_calls);
    let outcome = global_hook_registry().dispatch_with(target.id, frame, move |frame| {
        calls.fetch_add(1, Ordering::SeqCst);
        frame.set_body_return(NativeValue::F64(123.0))
    });
    assert!(outcome.fatal.is_some(), "native override fault is fatal");
    assert_eq!(
        stock_calls.load(Ordering::SeqCst),
        0,
        "stock body must not run on a faulted override"
    );
    assert_eq!(
        crate::hooks::slot_hooks::clock_outcome_f64(&outcome),
        0.0,
        "faulted native clock override returns neutral zero, never stock"
    );
}
struct ForgedFrameState {
    saved: AtomicUsize,
    get_arg: AtomicUsize,
}

unsafe extern "C" fn forged_frame_callback(user: *mut c_void, frame: *const SdHookFrameRaw) -> u32 {
    let state = unsafe { &*(user as *const ForgedFrameState) };
    state.saved.store(frame as usize, Ordering::SeqCst);
    let get_arg = match unsafe { (*frame).get_arg } {
        Some(get_arg) => get_arg,
        None => return SdResult::OperationFailed as u32,
    };
    state.get_arg.store(get_arg as usize, Ordering::SeqCst);
    let mut out = SdHookValueRaw::default();
    if unsafe { get_arg(frame, 0, &mut out) } != SdResult::Ok as u32 {
        return SdResult::OperationFailed as u32;
    }
    // A byte-copy of the frame carries a valid header, but it is not the host-owned active frame.
    let copy: SdHookFrameRaw = unsafe { std::ptr::read(frame) };
    let mut forged = SdHookValueRaw::default();
    if unsafe { get_arg(&copy, 0, &mut forged) } != SdResult::Invalid as u32 {
        return SdResult::Invalid as u32;
    }
    SdResult::Ok as u32
}

#[test]
fn native_frame_accessors_accept_only_the_live_host_frame() {
    let _guard = NATIVE_HOOKS_TEST_LOCK.lock();
    let lane = resolve_target_or_seam("trafficEntryLaneChoice").unwrap();
    let owner = owner(7_302, 1, "test.native.frame");
    let table = table(owner.0);
    let state = ForgedFrameState {
        saved: AtomicUsize::new(0),
        get_arg: AtomicUsize::new(0),
    };
    register(
        table,
        owner.0,
        SD_HOOK_KIND_PRE,
        "trafficEntryLaneChoice",
        "frame",
        0,
        forged_frame_callback,
        &state as *const ForgedFrameState as *mut c_void,
    )
    .expect("pre hook");
    let outcome = dispatch(
        lane,
        0,
        vec![
            NativeValue::U32(1),
            NativeValue::U32(2),
            NativeValue::U32(3),
        ],
        |frame| frame.set_body_return(NativeValue::U32(4)),
    );
    assert!(outcome.fatal.is_none(), "fatal={:?}", outcome.fatal);
    let get_arg: unsafe extern "C" fn(*const SdHookFrameRaw, u32, *mut SdHookValueRaw) -> u32 =
        unsafe { std::mem::transmute(state.get_arg.load(Ordering::SeqCst)) };
    let saved = state.saved.load(Ordering::SeqCst) as *const SdHookFrameRaw;
    let mut out = SdHookValueRaw::default();
    assert_eq!(
        unsafe { get_arg(saved, 0, &mut out) },
        SdResult::Invalid as u32,
        "a retained frame pointer is rejected after the callback returns"
    );
}
