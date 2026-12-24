//! JS `simoder.hooks` v2 integration tests: QuickJS callbacks driven by the loader hook registry,
//! invocation-scoped `self` handles, pointer-opaque values and generation/uninstall cleanup.

use std::sync::Arc;

use simoder_scripting::{
    FaultPolicy, PropHostAccess, ScriptDefinition, ScriptLanguage, ScriptLimits, ScriptScheduler,
};

use super::*;
use crate::hooks::{HookFrame, NativeValue, global_hook_registry, resolve_target_or_seam};

fn js_definition(mod_id: &str, code: &str) -> ScriptDefinition {
    ScriptDefinition {
        assets: Default::default(),
        mod_id: mod_id.to_owned(),
        language: ScriptLanguage::JavaScript,
        entry: "scripts/init.js".to_owned(),
        entry_code: code.to_owned(),
        modules: Vec::new(),
        limits: ScriptLimits::default(),
        resource_aliases: Default::default(),
        property_aliases: Default::default(),
        bootstrap_base: false,
    }
}

fn scheduler_with_hooks() -> ScriptScheduler {
    let scheduler = ScriptScheduler::new(FaultPolicy::Regular);
    scheduler.set_seam_hooks_host(Some(Arc::new(GlobalSeamHooksHost::new())));
    scheduler
}

fn commit(scheduler: &ScriptScheduler, mod_id: &str, code: &str) {
    let definition = js_definition(mod_id, code);
    let identity = scheduler
        .stage_script(&definition, PropHostAccess::Detached)
        .unwrap_or_else(|error| panic!("stage {mod_id}: {error}"));
    scheduler
        .commit_staged(&identity)
        .unwrap_or_else(|error| panic!("commit {mod_id}: {error}"));
}

#[test]
fn js_hooks_v2_chain_and_get_function_boundaries() {
    let _guard = crate::hooks_native::NATIVE_HOOKS_TEST_LOCK.lock();
    let scheduler = scheduler_with_hooks();
    let source = r#"
const hooks = simoder.hooks;
globalThis.__getFn = '';
globalThis.__clockFn = '';
try {
  hooks.getFunction('trafficEntryLaneChoice');
  globalThis.__getFn = 'unexpected-success';
} catch (e) {
  globalThis.__getFn = String(e);
}
hooks.override('clock.EAWebKit.appTimeCallbackSlot', 'clk', function(self) {
  hooks.setReturn(1);
});
try {
  const stock = hooks.getFunction('clock.EAWebKit.appTimeCallbackSlot');
  stock(1);
  globalThis.__clockFn = 'unexpected-success';
} catch (e) {
  globalThis.__clockFn = String(e);
}
hooks.pre('trafficEntryLaneChoice', 'p', function(self, a0, a1, a2) {
  let fieldErr = null;
  try { self.getField('nope'); } catch (e) { fieldErr = String(e); }
  if (!fieldErr) throw new Error('missing field access must throw');
  if (a0 !== 5) throw new Error('unexpected arg0=' + a0);
  hooks.setArg(1, a0 + 10);
}, { priority: 1 });
hooks.override('trafficEntryLaneChoice', 'ov', function(self, a0, a1, a2) {
  const inner = hooks.next();
  hooks.setReturn(inner + 100);
});
hooks.post('trafficEntryLaneChoice', 'post', function(self, a0, a1, a2) {
  if (!String(globalThis.__getFn).includes('implicit receiver')) {
    throw new Error('GetFunction self not refused: ' + globalThis.__getFn);
  }
  if (!String(globalThis.__clockFn).includes('expects 0 argument(s)')) {
    throw new Error('GetFunction argument validation failed: ' + globalThis.__clockFn);
  }
  hooks.setReturn(hooks.getReturn() + 1);
});
"#;
    commit(&scheduler, "test.js.chain", source);
    let target = resolve_target_or_seam("trafficEntryLaneChoice").unwrap();
    let dispatch = || {
        let frame = HookFrame::new(
            target,
            0x1234,
            vec![
                NativeValue::U32(5),
                NativeValue::U32(0),
                NativeValue::U32(0),
            ],
        )
        .unwrap();
        global_hook_registry().dispatch_with(target.id, frame, |frame| {
            let arg0 = match frame.arg(0) {
                Ok(NativeValue::U32(value)) => value,
                other => {
                    return Err(crate::hooks::HookFault::Callback(format!(
                        "unexpected arg: {other:?}"
                    )));
                }
            };
            frame.set_body_return(NativeValue::U32(arg0 + 1))
        })
    };
    let outcome = dispatch();
    assert!(
        outcome.fatal.is_none(),
        "fatal={:?} faults={:?}",
        outcome.fatal,
        outcome.faults
    );
    assert_eq!(outcome.frame.get_return(), Some(NativeValue::U32(117)));

    // Removing the mod retires its callbacks; the base body runs alone afterwards.
    scheduler.remove_mod("test.js.chain");
    let outcome = dispatch();
    assert!(outcome.fatal.is_none(), "fatal={:?}", outcome.fatal);
    assert_eq!(outcome.frame.get_return(), Some(NativeValue::U32(6)));
}

#[test]
fn js_self_fields_are_invocation_scoped_and_pointer_args_fail_closed() {
    let _guard = crate::hooks_native::NATIVE_HOOKS_TEST_LOCK.lock();
    let scheduler = scheduler_with_hooks();
    let source = r#"
const hooks = simoder.hooks;
globalThis.__calls = 0;
hooks.pre('cZoningGrid.Init', 'self', function(self, minX, minZ, maxX, maxZ, chunkSize) {
  globalThis.__calls++;
  const before = self.getField('originX');
  self.setField('originX', 3.5);
  if (self.getField('originX') !== 3.5) throw new Error('field readback mismatch: before=' + before);
  if (globalThis.__calls === 1) {
    globalThis.__saved = self;
    return;
  }
  let readErr = null;
  try { globalThis.__saved.getField('originX'); } catch (e) { readErr = String(e); }
  if (!readErr || !readErr.includes('expired')) {
    throw new Error('stale self read not revoked: ' + readErr);
  }
  let setErr = null;
  try {
    globalThis.__saved.setField('originX', 9);
    setErr = 'unexpected-success';
  } catch (e) {
    setErr = String(e);
  }
  if (!setErr.includes('expired')) throw new Error('stale self write not revoked: ' + setErr);
});
"#;
    commit(&scheduler, "test.js.fields", source);
    let init = resolve_target_or_seam("cZoningGrid.Init").unwrap();
    let mut memory = vec![0u8; 0x800];
    let this = memory.as_mut_ptr() as usize;
    let dispatch_init = || {
        let frame = HookFrame::new(init, this, vec![NativeValue::F32(1.0); 5]).unwrap();
        global_hook_registry().dispatch_with(init.id, frame, |frame| {
            frame.set_body_return(NativeValue::U32(1))
        })
    };
    let first = dispatch_init();
    assert!(
        first.fatal.is_none(),
        "fatal={:?} faults={:?}",
        first.fatal,
        first.faults
    );
    let written = f32::from_le_bytes(memory[0x708..0x70C].try_into().unwrap());
    assert_eq!(
        written, 3.5,
        "JS self.setField('originX', ...) must reach the live receiver"
    );
    let second = dispatch_init();
    assert!(
        second.fatal.is_none(),
        "fatal={:?} faults={:?}",
        second.fatal,
        second.faults
    );

    // Uninstalling the mod removes its callbacks and stops further field writes.
    memory[0x708..0x70C].fill(0);
    scheduler.remove_mod("test.js.fields");
    let after_remove = dispatch_init();
    assert!(
        after_remove.fatal.is_none(),
        "fatal={:?}",
        after_remove.fatal
    );
    assert_eq!(after_remove.frame.get_return(), Some(NativeValue::U32(1)));
    assert_eq!(
        f32::from_le_bytes(memory[0x708..0x70C].try_into().unwrap()),
        0.0
    );

    // Pointer-typed arguments are opaque to JS: dispatching such a hook fails closed before
    // the callback receives any address bits.
    let pointer_source = r#"
const hooks = simoder.hooks;
hooks.pre('cZoningGrid.RemoveParcel', 'ptr', function(self, parcel) {
  throw new Error('received forbidden arg');
});
"#;
    commit(&scheduler, "test.js.ptr", pointer_source);
    let remove = resolve_target_or_seam("cZoningGrid.RemoveParcel").unwrap();
    let frame = HookFrame::new(remove, this, vec![NativeValue::Ptr(0x2000)]).unwrap();
    let outcome = global_hook_registry().dispatch_with(remove.id, frame, |_frame| Ok(()));
    let message = outcome
        .faults
        .iter()
        .map(|record| record.message())
        .collect::<Vec<_>>()
        .join(" | ")
        .to_lowercase();
    assert!(
        message.contains("opaque") || message.contains("pointer"),
        "pointer argument must fail closed before the callback; faults={message} fatal={:?}",
        outcome.fatal
    );
    scheduler.remove_mod("test.js.ptr");
}
#[test]
fn js_clock_override_fault_is_neutral_and_never_runs_stock() {
    let _guard = crate::hooks_native::NATIVE_HOOKS_TEST_LOCK.lock();
    let scheduler = scheduler_with_hooks();
    let source = r#"
const hooks = simoder.hooks;
hooks.override('clock.EAWebKit.appTimeCallbackSlot', 'broken', function() {
  throw new Error('clock override exploded');
});
"#;
    commit(&scheduler, "test.js.clockfault", source);
    let target = resolve_target_or_seam("clock.EAWebKit.appTimeCallbackSlot").unwrap();
    let frame = HookFrame::no_args(target, 0).unwrap();
    let stock_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let calls = Arc::clone(&stock_calls);
    let outcome = global_hook_registry().dispatch_with(target.id, frame, move |frame| {
        calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        frame.set_body_return(NativeValue::F64(123.0))
    });
    assert!(outcome.fatal.is_some(), "JS override fault is fatal");
    assert_eq!(
        stock_calls.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "stock body must not run on a faulted override"
    );
    assert_eq!(
        crate::hooks::slot_hooks::clock_outcome_f64(&outcome),
        0.0,
        "faulted JS clock override returns neutral zero, never stock"
    );
    scheduler.remove_mod("test.js.clockfault");

    // A non-finite script result is rejected by the JS boundary and also becomes neutral zero.
    let source = r#"
const hooks = simoder.hooks;
hooks.override('clock.EAWebKit.appTimeCallbackSlot', 'inf', function() {
  hooks.setReturn(Infinity);
});
"#;
    commit(&scheduler, "test.js.clockinf", source);
    let frame = HookFrame::no_args(target, 0).unwrap();
    let outcome = global_hook_registry().dispatch_with(target.id, frame, |frame| {
        frame.set_body_return(NativeValue::F64(123.0))
    });
    assert!(
        outcome.fatal.is_some(),
        "non-finite JS return faults closed"
    );
    assert_eq!(crate::hooks::slot_hooks::clock_outcome_f64(&outcome), 0.0);
    scheduler.remove_mod("test.js.clockinf");
}

#[test]
fn js_hot_reload_retires_older_generations_without_resurrecting_callbacks() {
    let _guard = crate::hooks_native::NATIVE_HOOKS_TEST_LOCK.lock();
    let scheduler = scheduler_with_hooks();
    let target = resolve_target_or_seam("trafficEntryLaneChoice").unwrap();
    let dispatch = || {
        let frame = HookFrame::new(
            target,
            0,
            vec![
                NativeValue::U32(5),
                NativeValue::U32(0),
                NativeValue::U32(0),
            ],
        )
        .unwrap();
        global_hook_registry().dispatch_with(target.id, frame, |frame| {
            frame.set_body_return(NativeValue::U32(6))
        })
    };
    let post_source = |ret: u32| {
        format!(
            "simoder.hooks.post('trafficEntryLaneChoice', 'p', function() {{ simoder.hooks.setReturn({ret}); }});"
        )
    };
    // Generation 1 registers "p"; generation 2 adopts and replaces it.
    commit(&scheduler, "test.js.retire", &post_source(5));
    assert_eq!(dispatch().frame.get_return(), Some(NativeValue::U32(5)));
    commit(&scheduler, "test.js.retire", &post_source(7));
    assert_eq!(dispatch().frame.get_return(), Some(NativeValue::U32(7)));
    // Generation 3 registers no hooks. Retiring generation 2 must not hand the adopted record
    // back to the already-retired generation 1.
    commit(
        &scheduler,
        "test.js.retire",
        "// no hooks in generation 3\n",
    );
    let outcome = dispatch();
    assert!(outcome.fatal.is_none(), "fatal={:?}", outcome.fatal);
    assert_eq!(
        outcome.frame.get_return(),
        Some(NativeValue::U32(6)),
        "no retired-generation callback may be resurrected"
    );
    scheduler.remove_mod("test.js.retire");
}

#[test]
fn js_failed_reload_keeps_the_old_generation_hooks() {
    use simoder_scripting::ScriptError;

    let _guard = crate::hooks_native::NATIVE_HOOKS_TEST_LOCK.lock();
    let scheduler = scheduler_with_hooks();
    let target = resolve_target_or_seam("trafficEntryLaneChoice").unwrap();
    let dispatch = || {
        let frame = HookFrame::new(
            target,
            0,
            vec![
                NativeValue::U32(5),
                NativeValue::U32(0),
                NativeValue::U32(0),
            ],
        )
        .unwrap();
        global_hook_registry().dispatch_with(target.id, frame, |frame| {
            frame.set_body_return(NativeValue::U32(6))
        })
    };
    commit(
        &scheduler,
        "test.js.failedreload",
        "simoder.hooks.post('trafficEntryLaneChoice', 'p', function() { simoder.hooks.setReturn(5); });",
    );
    assert_eq!(dispatch().frame.get_return(), Some(NativeValue::U32(5)));
    let replacement = js_definition(
        "test.js.failedreload",
        "simoder.hooks.post('trafficEntryLaneChoice', 'p', function() { simoder.hooks.setReturn(9); });",
    );
    let identity = scheduler
        .stage_script(&replacement, PropHostAccess::Detached)
        .expect("stage replacement");
    let rejected = scheduler.commit_staged_checked(&identity, |_| {
        Err(ScriptError::SchedulerError("rejected by test".into()))
    });
    assert!(rejected.is_err(), "commit must be rejected");
    assert_eq!(
        dispatch().frame.get_return(),
        Some(NativeValue::U32(5)),
        "failed reload must keep the old generation's callbacks"
    );
    scheduler.remove_mod("test.js.failedreload");
}
#[test]
fn js_registration_options_are_strict() {
    let _guard = crate::hooks_native::NATIVE_HOOKS_TEST_LOCK.lock();
    let scheduler = scheduler_with_hooks();
    let source = r#"
const hooks = simoder.hooks;
const expectThrow = (label, fn) => {
  try {
    fn();
  } catch (e) {
    return String(e);
  }
  throw new Error('expected throw: ' + label);
};
const unknown = expectThrow('unknown option', () =>
  hooks.pre('trafficEntryLaneChoice', () => {}, { unknown: 1 }));
if (!unknown.includes('unknown hook option')) throw new Error('unknown: ' + unknown);
const duplicate = expectThrow('duplicate key', () =>
  hooks.pre('trafficEntryLaneChoice', 'k', () => {}, { key: 'other' }));
if (!duplicate.includes('more than once')) throw new Error('duplicate: ' + duplicate);
const badKey = expectThrow('bad key type', () =>
  hooks.pre('trafficEntryLaneChoice', () => {}, { key: 7 }));
if (!badKey.includes('must be a string')) throw new Error('badKey: ' + badKey);
const badPriority = expectThrow('bad priority', () =>
  hooks.pre('trafficEntryLaneChoice', () => {}, { priority: 1.5 }));
if (!badPriority.includes('32-bit integer')) throw new Error('badPriority: ' + badPriority);
"#;
    commit(&scheduler, "test.js.options", source);
    scheduler.remove_mod("test.js.options");
}
#[test]
fn js_failing_pre_callback_rolls_back_self_field_mutations() {
    let _guard = crate::hooks_native::NATIVE_HOOKS_TEST_LOCK.lock();
    let scheduler = scheduler_with_hooks();
    let source = r#"
const hooks = simoder.hooks;
hooks.pre('cZoningGrid.Init', 'bad', function(self) {
  self.setField('originX', 9.5);
  throw new Error('pre exploded after writing');
});
"#;
    commit(&scheduler, "test.js.rollback", source);
    let init = resolve_target_or_seam("cZoningGrid.Init").unwrap();
    let mut memory = vec![0u8; 0x800];
    let this = memory.as_mut_ptr() as usize;
    let frame = HookFrame::new(init, this, vec![NativeValue::F32(1.0); 5]).unwrap();
    let outcome = global_hook_registry().dispatch_with(init.id, frame, |frame| {
        frame.set_body_return(NativeValue::U32(1))
    });
    assert!(outcome.fatal.is_none(), "pre fault is isolated");
    assert_eq!(
        f32::from_le_bytes(memory[0x708..0x70C].try_into().unwrap()),
        0.0,
        "failed JS pre must roll back its self-field writes"
    );
    assert!(
        outcome
            .faults
            .iter()
            .any(|record| record.message().contains("pre exploded after writing")),
        "fault is reported with the callback error"
    );
    assert_eq!(outcome.frame.get_return(), Some(NativeValue::U32(1)));
    scheduler.remove_mod("test.js.rollback");
}
