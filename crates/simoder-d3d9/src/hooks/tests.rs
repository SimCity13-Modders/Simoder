#![allow(unsafe_code)]

//! Registry, target-catalogue and invocation-chain tests on the host target: multi-owner
//! chains, removal of the per-owner cap, deterministic ordering, override winners/next and
//! promotion, generation takeover/adoption, fixed base refusal, fault isolation, ABI descriptor
//! validation and snapshot reclamation. Native installs are exercised through a recording fake
//! backend so no game process or patched code is required.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use parking_lot::Mutex;

use crate::hooks::chain::{
    DispatchOutcome, FnHookCallback, HookCallback, HookContext, MAX_HOOK_DEPTH,
};
use crate::hooks::frame::HookFrame;
use crate::hooks::registry::{HookObserver, HookRegistry, TargetInstaller};
use crate::hooks::targets::{self, TargetDescriptor, TargetId, target_descriptor};
use crate::hooks::types::{
    BASE_OWNER_ID, EngineSeam, HookDescriptor, HookError, HookId, HookKind, HookOwner, HookRecord,
    HookState, OwnerOrigin,
};
use crate::hooks::value::{CallbackOutcome, HookFault, NativeValue};
use crate::hooks::{ClockSeam, PATCHED_SEAMS, RegionSeam};

type TestCallback = Arc<dyn HookCallback>;

fn owner(mod_id: &str, generation: u64) -> HookOwner {
    HookOwner::new(mod_id, generation).expect("owner")
}

fn target(id: TargetId) -> &'static TargetDescriptor {
    target_descriptor(id).expect("target descriptor")
}

fn callback<F>(f: F) -> TestCallback
where
    F: Fn(HookKind, &mut HookContext) -> Result<CallbackOutcome, HookFault> + Send + Sync + 'static,
{
    Arc::new(FnHookCallback::new(f))
}

fn pre<F>(f: F) -> TestCallback
where
    F: Fn(&mut HookContext) -> Result<CallbackOutcome, HookFault> + Send + Sync + 'static,
{
    callback(move |kind, ctx| {
        assert_eq!(kind, HookKind::Pre);
        f(ctx)
    })
}

fn post<F>(f: F) -> TestCallback
where
    F: Fn(&mut HookContext) -> Result<CallbackOutcome, HookFault> + Send + Sync + 'static,
{
    callback(move |kind, ctx| {
        assert_eq!(kind, HookKind::Post);
        f(ctx)
    })
}

fn replace<F>(f: F) -> TestCallback
where
    F: Fn(&mut HookContext) -> Result<CallbackOutcome, HookFault> + Send + Sync + 'static,
{
    callback(move |kind, ctx| {
        assert_eq!(kind, HookKind::Override);
        f(ctx)
    })
}

fn install(
    registry: &HookRegistry,
    owner: &HookOwner,
    id: TargetId,
    kind: HookKind,
    key: &str,
    priority: i32,
    cb: Option<TestCallback>,
) -> Result<HookRecord, HookError> {
    let descriptor = target(id);
    let mut descriptor = HookDescriptor::new(descriptor.seam, kind, owner.clone())
        .with_key(key)
        .with_priority(priority);
    if let Some(cb) = cb {
        descriptor = descriptor.with_callback(cb);
    }
    registry.install(descriptor)
}

fn frame(id: TargetId, args: Vec<NativeValue>) -> HookFrame {
    HookFrame::new(target(id), 0, args).expect("frame")
}

fn physics_frame() -> HookFrame {
    frame(
        targets::ids::UPDATE_PHYSICS_MAP,
        vec![
            NativeValue::Ptr(0),
            NativeValue::Ptr(0),
            NativeValue::Ptr(0),
            NativeValue::Ptr(0),
            NativeValue::Ptr(0),
            NativeValue::Ptr(0),
        ],
    )
}

fn traffic_frame() -> HookFrame {
    frame(
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        vec![
            NativeValue::U32(1),
            NativeValue::U32(2),
            NativeValue::U32(3),
        ],
    )
}

fn dispatch(
    registry: &HookRegistry,
    id: TargetId,
    frame: HookFrame,
    base: impl Fn(&mut HookFrame) -> Result<(), HookFault> + Send + Sync + 'static,
) -> DispatchOutcome {
    registry.dispatch_with(id, frame, base)
}

fn base_u32(
    value: u32,
) -> impl Fn(&mut HookFrame) -> Result<(), HookFault> + Send + Sync + 'static {
    move |frame: &mut HookFrame| frame.set_body_return(NativeValue::U32(value))
}

#[derive(Default)]
struct BackendLog {
    installs: Mutex<Vec<TargetId>>,
    uninstalls: Mutex<Vec<TargetId>>,
    ensures: Mutex<Vec<TargetId>>,
    fail_install: AtomicBool,
    fail_uninstall: AtomicBool,
}

impl TargetInstaller for BackendLog {
    fn install_target(&self, target: &'static TargetDescriptor) -> Result<(), String> {
        if self.fail_install.load(Ordering::Acquire) {
            return Err("backend refused install".into());
        }
        self.installs.lock().push(target.id);
        Ok(())
    }

    fn uninstall_target(&self, target: &'static TargetDescriptor) -> Result<(), String> {
        if self.fail_uninstall.load(Ordering::Acquire) {
            return Err("backend refused uninstall".into());
        }
        self.uninstalls.lock().push(target.id);
        Ok(())
    }

    fn ensure_target(&self, target: &'static TargetDescriptor) -> Result<bool, String> {
        self.ensures.lock().push(target.id);
        Ok(false)
    }
}

#[derive(Default)]
struct EventLog {
    installed: Mutex<Vec<HookId>>,
    uninstalled: Mutex<Vec<HookId>>,
    restored: Mutex<Vec<HookId>>,
    refused: Mutex<Vec<String>>,
    faults: Mutex<Vec<String>>,
}

impl HookObserver for EventLog {
    fn installed(&self, record: &HookRecord) {
        self.installed.lock().push(record.id);
    }

    fn uninstalled(&self, record: &HookRecord) {
        self.uninstalled.lock().push(record.id);
    }

    fn refused(&self, error: &HookError) {
        self.refused.lock().push(error.to_string());
    }

    fn restored(&self, record: &HookRecord) {
        self.restored.lock().push(record.id);
    }

    fn fault(&self, message: &str) {
        self.faults.lock().push(message.to_owned());
    }
}

#[test]
fn declared_without_installer_is_dispatchable_but_never_reported_live() {
    let registry = HookRegistry::without_installer();
    let record = install(
        &registry,
        &owner("probe.mod", 1),
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        HookKind::Post,
        "post",
        0,
        Some(post(|ctx| {
            let current = ctx.get_return().unwrap_or(NativeValue::U32(0));
            let NativeValue::U32(value) = current else {
                unreachable!()
            };
            ctx.set_return(NativeValue::U32(value + 1))?;
            Ok(CallbackOutcome::Continue)
        })),
    )
    .expect("declare");
    assert_eq!(record.state, HookState::Declared);
    assert_eq!(registry.len(), 1);
    assert_eq!(
        registry
            .hook_for(target(targets::ids::TRAFFIC_ENTRY_LANE_CHOICE).seam)
            .map(|record| record.id),
        Some(record.id)
    );

    let outcome = dispatch(
        &registry,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        traffic_frame(),
        base_u32(41),
    );
    assert!(outcome.fatal.is_none());
    assert_eq!(outcome.frame.get_return(), Some(NativeValue::U32(42)));
}

#[test]
fn multi_owner_same_target_and_unbounded_hooks_are_accepted() {
    let registry = HookRegistry::without_installer();
    let owner_a = owner("mods.a", 1);
    let owner_b = owner("mods.b", 1);
    let calls = Arc::new(AtomicUsize::new(0));
    let count_calls = |calls: Arc<AtomicUsize>| {
        pre(move |_ctx| {
            calls.fetch_add(1, Ordering::AcqRel);
            Ok(CallbackOutcome::Continue)
        })
    };
    for index in 0..64 {
        install(
            &registry,
            &owner_a,
            targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
            HookKind::Pre,
            &format!("k{index}"),
            index,
            Some(count_calls(Arc::clone(&calls))),
        )
        .expect("many hooks by one owner");
    }
    install(
        &registry,
        &owner_b,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        HookKind::Pre,
        "other",
        0,
        Some(count_calls(Arc::clone(&calls))),
    )
    .expect("second owner on same target");
    assert_eq!(registry.len(), 65, "no per-owner or per-seam cap");

    let outcome = dispatch(
        &registry,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        traffic_frame(),
        base_u32(1),
    );
    assert!(outcome.fatal.is_none());
    assert_eq!(calls.load(Ordering::Acquire), 65);
    assert_eq!(outcome.frame.get_return(), Some(NativeValue::U32(1)));
}

#[test]
fn ordering_is_priority_then_load_order_then_registration_sequence() {
    let registry = HookRegistry::without_installer();
    registry.set_mod_load_order(vec!["mods.b".into(), "mods.a".into()]);
    let order = Arc::new(Mutex::new(Vec::<&'static str>::new()));
    let push = |order: Arc<Mutex<Vec<&'static str>>>, label: &'static str| {
        pre(move |_ctx| {
            order.lock().push(label);
            Ok(CallbackOutcome::Continue)
        })
    };
    // Registered in an order that differs from both priority and load order.
    install(
        &registry,
        &owner("mods.a", 1),
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        HookKind::Pre,
        "a-late",
        0,
        Some(push(Arc::clone(&order), "a")),
    )
    .expect("a");
    install(
        &registry,
        &owner("mods.b", 1),
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        HookKind::Pre,
        "b-early",
        0,
        Some(push(Arc::clone(&order), "b")),
    )
    .expect("b");
    install(
        &registry,
        &owner("mods.a", 1),
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        HookKind::Pre,
        "a-first-priority",
        -10,
        Some(push(Arc::clone(&order), "a-first")),
    )
    .expect("a first");
    install(
        &registry,
        &owner("mods.b", 1),
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        HookKind::Pre,
        "b-last-priority",
        10,
        Some(push(Arc::clone(&order), "b-last")),
    )
    .expect("b last");

    let outcome = dispatch(
        &registry,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        traffic_frame(),
        base_u32(0),
    );
    assert!(outcome.fatal.is_none());
    assert_eq!(
        *order.lock(),
        vec!["a-first", "b", "a", "b-last"],
        "priority, then configured load order, then mod id"
    );

    // No configured load order falls back to deterministic lexical mod id ordering.
    let registry = HookRegistry::without_installer();
    let order = Arc::new(Mutex::new(Vec::with_capacity(4)));
    for (mod_id, label) in [("mods.z", "z"), ("mods.a", "a")] {
        install(
            &registry,
            &owner(mod_id, 1),
            targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
            HookKind::Pre,
            "same",
            0,
            Some(pre({
                let order = Arc::clone(&order);
                move |_ctx| {
                    order.lock().push(label);
                    Ok(CallbackOutcome::Continue)
                }
            })),
        )
        .expect("install");
    }
    let _ = dispatch(
        &registry,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        traffic_frame(),
        base_u32(0),
    );
    assert_eq!(*order.lock(), vec!["a", "z"]);
}

#[test]
fn pre_mutates_args_and_body_result_wins_over_superblt_fallback() {
    let registry = HookRegistry::without_installer();
    let owner = owner("pre.mod", 1);
    install(
        &registry,
        &owner,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        HookKind::Pre,
        "mutate",
        0,
        Some(pre(|ctx| {
            ctx.set_arg(0, NativeValue::U32(10))?;
            ctx.set_return(NativeValue::U32(99))?;
            Ok(CallbackOutcome::Continue)
        })),
    )
    .expect("pre");
    install(
        &registry,
        &owner,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        HookKind::Post,
        "observe",
        0,
        Some(post(|ctx| {
            assert_eq!(ctx.get_arg(0), Ok(NativeValue::U32(10)));
            assert_eq!(ctx.get_return(), Some(NativeValue::U32(1)));
            Ok(CallbackOutcome::Continue)
        })),
    )
    .expect("post");
    let outcome = dispatch(
        &registry,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        traffic_frame(),
        |frame: &mut HookFrame| {
            assert_eq!(frame.arg(0), Ok(NativeValue::U32(10)));
            frame.set_body_return(NativeValue::U32(1))
        },
    );
    assert!(outcome.fatal.is_none());
    assert_eq!(
        outcome.frame.get_return(),
        Some(NativeValue::U32(1)),
        "body result overrides a pre fallback"
    );
}

#[test]
fn pre_block_uses_fallback_and_skips_body_but_runs_post() {
    let registry = HookRegistry::without_installer();
    let owner = owner("block.mod", 1);
    install(
        &registry,
        &owner,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        HookKind::Pre,
        "block",
        0,
        Some(pre(|ctx| {
            ctx.set_return(NativeValue::U32(77))?;
            Ok(CallbackOutcome::Block)
        })),
    )
    .expect("pre");
    install(
        &registry,
        &owner,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        HookKind::Post,
        "post",
        0,
        Some(post(|ctx| {
            assert_eq!(ctx.get_return(), Some(NativeValue::U32(77)));
            ctx.set_return(NativeValue::U32(78))?;
            Ok(CallbackOutcome::Continue)
        })),
    )
    .expect("post");
    let base_calls = Arc::new(AtomicUsize::new(0));
    let calls = Arc::clone(&base_calls);
    let outcome = dispatch(
        &registry,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        traffic_frame(),
        move |frame: &mut HookFrame| {
            calls.fetch_add(1, Ordering::AcqRel);
            frame.set_body_return(NativeValue::U32(1))
        },
    );
    assert!(outcome.fatal.is_none());
    assert_eq!(
        base_calls.load(Ordering::Acquire),
        0,
        "blocked body must not run"
    );
    assert_eq!(outcome.frame.get_return(), Some(NativeValue::U32(78)));
}

#[test]
fn pre_block_without_fallback_returns_neutral_and_records_fault() {
    let registry = HookRegistry::without_installer();
    install(
        &registry,
        &owner("block.mod", 1),
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        HookKind::Pre,
        "block",
        0,
        Some(pre(|_ctx| Ok(CallbackOutcome::Block))),
    )
    .expect("pre");
    let base_calls = Arc::new(AtomicUsize::new(0));
    let calls = Arc::clone(&base_calls);
    let outcome = dispatch(
        &registry,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        traffic_frame(),
        move |frame: &mut HookFrame| {
            calls.fetch_add(1, Ordering::AcqRel);
            frame.set_body_return(NativeValue::U32(1))
        },
    );
    assert!(outcome.fatal.is_none());
    assert_eq!(base_calls.load(Ordering::Acquire), 0);
    assert_eq!(outcome.frame.get_return(), Some(NativeValue::U32(0)));
    assert!(
        outcome
            .faults
            .iter()
            .any(|fault| fault.fault == HookFault::MissingReturn),
        "{:?}",
        outcome.faults
    );
}

#[test]
fn fixed_base_refuses_override_and_block_but_composes_pre_post() {
    let registry = HookRegistry::without_installer();
    assert_eq!(
        registry.register_bootstrap(PATCHED_SEAMS),
        PATCHED_SEAMS.len()
    );
    assert_eq!(
        registry.len(),
        44,
        "ten base nodes plus thirty-four patch records"
    );
    let base_records: Vec<HookRecord> = registry
        .list()
        .into_iter()
        .filter(|record| record.kind == HookKind::Base)
        .collect();
    assert_eq!(base_records.len(), 10, "ten fixed region entry base nodes");
    assert!(
        base_records
            .iter()
            .all(|record| record.state == HookState::Bootstrap)
    );
    assert!(base_records.iter().all(|record| record.owner.is_loader()));
    let init = registry
        .hook_for(EngineSeam::Region(RegionSeam::ZoningGridInit))
        .expect("init base record");
    assert_eq!(init.kind, HookKind::Base);
    assert_eq!(init.target, Some(targets::ids::ZONING_GRID_INIT));
    assert!(matches!(
        registry.uninstall(init.id, &owner("mods.a", 1)),
        Err(HookError::BootstrapHook { .. })
    ));

    let owner = owner("mods.a", 1);
    let override_err = install(
        &registry,
        &owner,
        targets::ids::ZONING_GRID_SHUTDOWN,
        HookKind::Override,
        "override",
        0,
        Some(replace(|ctx| {
            ctx.next()?;
            Ok(CallbackOutcome::Continue)
        })),
    )
    .expect_err("fixed base must refuse override");
    assert!(
        matches!(override_err, HookError::BaseSeamFixed { .. }),
        "{override_err}"
    );
    assert!(override_err.to_string().contains("not supported"));

    let events = Arc::new(Mutex::new(Vec::<&'static str>::new()));
    install(
        &registry,
        &owner,
        targets::ids::ZONING_GRID_SHUTDOWN,
        HookKind::Pre,
        "pre",
        0,
        Some(pre({
            let events = Arc::clone(&events);
            move |_ctx| {
                events.lock().push("pre");
                Ok(CallbackOutcome::Continue)
            }
        })),
    )
    .expect("pre on fixed base");
    install(
        &registry,
        &owner,
        targets::ids::ZONING_GRID_SHUTDOWN,
        HookKind::Post,
        "post",
        0,
        Some(post({
            let events = Arc::clone(&events);
            move |_ctx| {
                events.lock().push("post");
                Ok(CallbackOutcome::Continue)
            }
        })),
    )
    .expect("post on fixed base");
    let outcome = dispatch(
        &registry,
        targets::ids::ZONING_GRID_SHUTDOWN,
        frame(targets::ids::ZONING_GRID_SHUTDOWN, vec![]),
        {
            let events = Arc::clone(&events);
            move |_frame: &mut HookFrame| {
                events.lock().push("base");
                Ok(())
            }
        },
    );
    assert!(outcome.fatal.is_none());
    assert_eq!(*events.lock(), vec!["pre", "base", "post"]);

    // Blocking a fixed base seam is refused; the base body still runs.
    let registry = HookRegistry::without_installer();
    registry.register_bootstrap(PATCHED_SEAMS);
    install(
        &registry,
        &owner,
        targets::ids::ZONING_GRID_INIT,
        HookKind::Pre,
        "block",
        0,
        Some(pre(|_ctx| Ok(CallbackOutcome::Block))),
    )
    .expect("pre");
    let base_calls = Arc::new(AtomicUsize::new(0));
    let calls = Arc::clone(&base_calls);
    let outcome = dispatch(
        &registry,
        targets::ids::ZONING_GRID_INIT,
        frame(
            targets::ids::ZONING_GRID_INIT,
            vec![
                NativeValue::F32(0.0),
                NativeValue::F32(0.0),
                NativeValue::F32(1.0),
                NativeValue::F32(1.0),
                NativeValue::F32(1.0),
            ],
        ),
        move |frame: &mut HookFrame| {
            calls.fetch_add(1, Ordering::AcqRel);
            frame.set_body_return(NativeValue::U32(5))
        },
    );
    assert!(outcome.fatal.is_none());
    assert_eq!(base_calls.load(Ordering::Acquire), 1);
    assert_eq!(outcome.frame.get_return(), Some(NativeValue::U32(5)));
    assert!(
        outcome
            .faults
            .iter()
            .any(|fault| fault.fault == HookFault::BlockNotAllowed)
    );
    // The fixed base seam still accepts pre/post but refuses override.
    assert!(matches!(
        install(
            &registry,
            &owner,
            targets::ids::ZONING_GRID_INIT,
            HookKind::Override,
            "override",
            0,
            Some(replace(|ctx| {
                ctx.next()?;
                Ok(CallbackOutcome::Continue)
            })),
        ),
        Err(HookError::BaseSeamFixed { .. })
    ));

    // Loader-only anchor refuses every mod kind.
    assert!(
        target(targets::ids::TERRAIN_MAX_SCALE_SETTER).availability
            == crate::hooks::TargetAvailability::LoaderOnly
    );
    assert!(matches!(
        install(
            &registry,
            &owner,
            targets::ids::TERRAIN_MAX_SCALE_SETTER,
            HookKind::Pre,
            "pre",
            0,
            Some(pre(|_ctx| Ok(CallbackOutcome::Continue))),
        ),
        Err(HookError::NotInstallable { .. })
    ));

    // Free entry seam accepts override; a void override may leave no return value.
    let registry = HookRegistry::without_installer();
    let owner = HookOwner::new("mods.a", 1).expect("owner");
    install(
        &registry,
        &owner,
        targets::ids::UPDATE_PHYSICS_MAP,
        HookKind::Override,
        "override",
        0,
        Some(replace(|_ctx| Ok(CallbackOutcome::Continue))),
    )
    .expect("free override");
    let base_calls = Arc::new(AtomicUsize::new(0));
    let calls = Arc::clone(&base_calls);
    let outcome = dispatch(
        &registry,
        targets::ids::UPDATE_PHYSICS_MAP,
        physics_frame(),
        move |_frame: &mut HookFrame| {
            calls.fetch_add(1, Ordering::AcqRel);
            Ok(())
        },
    );
    assert!(
        outcome.fatal.is_none(),
        "void override may omit a return value"
    );
    assert_eq!(base_calls.load(Ordering::Acquire), 0);
}

#[test]
fn post_chain_sees_replacements_and_isolates_invalid_or_failing_callbacks() {
    let registry = HookRegistry::without_installer();
    let owner = owner("post.mod", 1);
    install(
        &registry,
        &owner,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        HookKind::Post,
        "p1",
        0,
        Some(post(|ctx| {
            assert_eq!(ctx.get_return(), Some(NativeValue::U32(4)));
            ctx.set_return(NativeValue::U32(5))?;
            Ok(CallbackOutcome::Continue)
        })),
    )
    .expect("p1");
    install(
        &registry,
        &owner,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        HookKind::Post,
        "p2-fail",
        1,
        Some(post(|ctx| {
            ctx.set_return(NativeValue::U32(99))?;
            Err(HookFault::Callback("post failed".into()))
        })),
    )
    .expect("p2");
    install(
        &registry,
        &owner,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        HookKind::Post,
        "p3-invalid",
        2,
        Some(post(|_ctx| {
            Ok(CallbackOutcome::Replace(NativeValue::F64(1.5)))
        })),
    )
    .expect("p3");
    install(
        &registry,
        &owner,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        HookKind::Post,
        "p4",
        3,
        Some(post(|ctx| {
            assert_eq!(ctx.get_return(), Some(NativeValue::U32(5)));
            Ok(CallbackOutcome::Replace(NativeValue::U32(6)))
        })),
    )
    .expect("p4");
    let outcome = dispatch(
        &registry,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        traffic_frame(),
        base_u32(4),
    );
    assert!(outcome.fatal.is_none());
    assert_eq!(outcome.frame.get_return(), Some(NativeValue::U32(6)));
    assert_eq!(outcome.faults.len(), 2, "{:?}", outcome.faults);
}

#[test]
fn override_winner_keeps_pre_post_next_and_promotes_on_removal() {
    let registry = HookRegistry::without_installer();
    let owner = owner("override.mod", 1);
    let events = Arc::new(Mutex::new(Vec::<&'static str>::new()));
    install(
        &registry,
        &owner,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        HookKind::Pre,
        "pre",
        0,
        Some(pre({
            let events = Arc::clone(&events);
            move |_ctx| {
                events.lock().push("pre");
                Ok(CallbackOutcome::Continue)
            }
        })),
    )
    .expect("pre");
    install(
        &registry,
        &owner,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        HookKind::Post,
        "post",
        0,
        Some(post({
            let events = Arc::clone(&events);
            move |ctx| {
                events.lock().push("post");
                let NativeValue::U32(value) = ctx.get_return().expect("return") else {
                    unreachable!()
                };
                ctx.set_return(NativeValue::U32(value + 1))?;
                Ok(CallbackOutcome::Continue)
            }
        })),
    )
    .expect("post");
    let first = install(
        &registry,
        &owner,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        HookKind::Override,
        "a",
        0,
        Some(replace(|_ctx| {
            Ok(CallbackOutcome::Replace(NativeValue::U32(10)))
        })),
    )
    .expect("override a");
    let second = install(
        &registry,
        &owner,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        HookKind::Override,
        "b",
        10,
        Some(replace(|ctx| {
            let NativeValue::U32(inner) = ctx.next()?.expect("inner return") else {
                unreachable!()
            };
            ctx.set_return(NativeValue::U32(inner + 1))?;
            Ok(CallbackOutcome::Continue)
        })),
    )
    .expect("override b");
    assert_ne!(first.id, second.id);
    let inspection = registry.inspect_target(targets::ids::TRAFFIC_ENTRY_LANE_CHOICE);
    assert_eq!(inspection.winner, Some(second.id));
    assert_eq!(
        inspection
            .overrides
            .iter()
            .filter(|record| record.active)
            .count(),
        1
    );

    let base_calls = Arc::new(AtomicUsize::new(0));
    let calls = Arc::clone(&base_calls);
    let outcome = dispatch(
        &registry,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        traffic_frame(),
        move |frame: &mut HookFrame| {
            calls.fetch_add(1, Ordering::AcqRel);
            frame.set_body_return(NativeValue::U32(1))
        },
    );
    assert!(outcome.fatal.is_none());
    assert_eq!(
        outcome.frame.get_return(),
        Some(NativeValue::U32(12)),
        "fatal={:?} faults={:?}",
        outcome.fatal,
        outcome.faults
    );
    assert_eq!(
        base_calls.load(Ordering::Acquire),
        0,
        "override replaces base"
    );
    assert_eq!(*events.lock(), vec!["pre", "post"]);

    // Removing the winner promotes the lower override without disturbing pre/post.
    registry
        .uninstall(second.id, &owner)
        .expect("remove winner");
    let inspection = registry.inspect_target(targets::ids::TRAFFIC_ENTRY_LANE_CHOICE);
    assert_eq!(inspection.winner, Some(first.id));
    let outcome = dispatch(
        &registry,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        traffic_frame(),
        base_u32(1),
    );
    assert_eq!(outcome.frame.get_return(), Some(NativeValue::U32(11)));

    // Removing the last override falls back to the original body.
    registry.uninstall(first.id, &owner).expect("remove first");
    let outcome = dispatch(
        &registry,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        traffic_frame(),
        base_u32(1),
    );
    assert_eq!(outcome.frame.get_return(), Some(NativeValue::U32(2)));
}

#[test]
fn override_failure_never_falls_back_to_original_or_runs_post() {
    for (label, cb) in [
        (
            "error",
            replace(|_ctx| Err(HookFault::Callback("override failed".into()))),
        ),
        (
            "missing-return",
            replace(|_ctx| Ok(CallbackOutcome::Continue)),
        ),
    ] {
        let registry = HookRegistry::without_installer();
        let owner = owner("override.mod", 1);
        install(
            &registry,
            &owner,
            targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
            HookKind::Override,
            "o",
            0,
            Some(cb),
        )
        .expect("override");
        let post_calls = Arc::new(AtomicUsize::new(0));
        let posts = Arc::clone(&post_calls);
        install(
            &registry,
            &owner,
            targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
            HookKind::Post,
            "post",
            0,
            Some(post(move |_ctx| {
                posts.fetch_add(1, Ordering::AcqRel);
                Ok(CallbackOutcome::Continue)
            })),
        )
        .expect("post");
        let base_calls = Arc::new(AtomicUsize::new(0));
        let calls = Arc::clone(&base_calls);
        let outcome = dispatch(
            &registry,
            targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
            traffic_frame(),
            move |frame: &mut HookFrame| {
                calls.fetch_add(1, Ordering::AcqRel);
                frame.set_body_return(NativeValue::U32(7))
            },
        );
        assert!(outcome.fatal.is_some(), "{label}: fatal expected");
        assert_eq!(
            base_calls.load(Ordering::Acquire),
            0,
            "{label}: no original fallback"
        );
        assert_eq!(
            post_calls.load(Ordering::Acquire),
            0,
            "{label}: no post after failure"
        );
        assert_eq!(
            outcome.frame.get_return(),
            Some(NativeValue::U32(0)),
            "{label}: neutral return"
        );
    }
}

#[test]
fn pre_fault_discards_only_that_callback_candidate() {
    let registry = HookRegistry::without_installer();
    let owner = owner("fault.mod", 1);
    install(
        &registry,
        &owner,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        HookKind::Pre,
        "failing",
        0,
        Some(pre(|ctx| {
            ctx.set_arg(0, NativeValue::U32(99))?;
            Err(HookFault::Callback("pre failed".into()))
        })),
    )
    .expect("failing pre");
    install(
        &registry,
        &owner,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        HookKind::Pre,
        "next",
        1,
        Some(pre(|ctx| {
            assert_eq!(ctx.get_arg(0), Ok(NativeValue::U32(1)));
            ctx.set_arg(0, NativeValue::U32(5))?;
            Ok(CallbackOutcome::Continue)
        })),
    )
    .expect("next pre");
    let outcome = dispatch(
        &registry,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        traffic_frame(),
        |frame: &mut HookFrame| {
            assert_eq!(frame.arg(0), Ok(NativeValue::U32(5)));
            frame.set_body_return(NativeValue::U32(1))
        },
    );
    assert!(outcome.fatal.is_none());
    assert_eq!(outcome.faults.len(), 1, "{:?}", outcome.faults);
}

#[test]
fn next_chain_depth_limit_fails_closed_before_base() {
    let registry = HookRegistry::without_installer();
    let owner = owner("deep.mod", 1);
    for index in 0..(usize::from(MAX_HOOK_DEPTH) + 1) {
        install(
            &registry,
            &owner,
            targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
            HookKind::Override,
            &format!("o{index}"),
            index as i32,
            Some(replace(|ctx| {
                let Some(NativeValue::U32(inner)) = ctx.next()? else {
                    return Ok(CallbackOutcome::Replace(NativeValue::U32(0)));
                };
                ctx.set_return(NativeValue::U32(inner + 1))?;
                Ok(CallbackOutcome::Continue)
            })),
        )
        .expect("override");
    }
    let base_calls = Arc::new(AtomicUsize::new(0));
    let calls = Arc::clone(&base_calls);
    let outcome = dispatch(
        &registry,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        traffic_frame(),
        move |frame: &mut HookFrame| {
            calls.fetch_add(1, Ordering::AcqRel);
            frame.set_body_return(NativeValue::U32(1))
        },
    );
    assert!(
        matches!(outcome.fatal, Some(HookFault::DepthExceeded)),
        "fatal={:?} faults={:?}",
        outcome.fatal,
        outcome.faults
    );
    assert_eq!(
        base_calls.load(Ordering::Acquire),
        0,
        "depth gate stops before the base body"
    );
    assert_eq!(outcome.frame.get_return(), Some(NativeValue::U32(0)));
}

#[test]
fn get_function_bypasses_pre_post_and_expires_on_revision_change() {
    let registry = HookRegistry::without_installer();
    let base_calls = Arc::new(AtomicUsize::new(0));
    let calls = Arc::clone(&base_calls);
    registry.set_base_invoker(
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        Arc::new(move |frame: &mut HookFrame| {
            calls.fetch_add(1, Ordering::AcqRel);
            frame.set_body_return(NativeValue::U32(40))
        }),
    );
    let caller = owner("caller.mod", 1);
    let base_handle = registry
        .get_function(targets::ids::TRAFFIC_ENTRY_LANE_CHOICE, &caller)
        .expect("base handle");
    assert_eq!(base_handle.body, crate::hooks::FunctionBody::Base);

    let pre_calls = Arc::new(AtomicUsize::new(0));
    let post_calls = Arc::new(AtomicUsize::new(0));
    let handle_owner = owner("hook.mod", 1);
    let pre_counter = Arc::clone(&pre_calls);
    install(
        &registry,
        &handle_owner,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        HookKind::Pre,
        "pre",
        0,
        Some(pre(move |_ctx| {
            pre_counter.fetch_add(1, Ordering::AcqRel);
            Ok(CallbackOutcome::Continue)
        })),
    )
    .expect("pre");
    let post_counter = Arc::clone(&post_calls);
    install(
        &registry,
        &handle_owner,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        HookKind::Post,
        "post",
        0,
        Some(post(move |_ctx| {
            post_counter.fetch_add(1, Ordering::AcqRel);
            Ok(CallbackOutcome::Continue)
        })),
    )
    .expect("post");

    // The old base handle is stale now that the target version changed.
    let stale = registry.invoke_function(&base_handle, traffic_frame());
    assert!(matches!(stale.fatal, Some(HookFault::StaleHandle)));

    // A fresh base handle still bypasses pre/post.
    let fresh_base = registry
        .get_function(targets::ids::TRAFFIC_ENTRY_LANE_CHOICE, &caller)
        .expect("fresh base");
    let outcome = registry.invoke_function(&fresh_base, traffic_frame());
    assert!(outcome.fatal.is_none());
    assert_eq!(outcome.frame.get_return(), Some(NativeValue::U32(40)));
    assert_eq!(pre_calls.load(Ordering::Acquire), 0);
    assert_eq!(post_calls.load(Ordering::Acquire), 0);
    assert_eq!(base_calls.load(Ordering::Acquire), 1);

    // Install an override that chains to the base body; GetFunction returns that override.
    install(
        &registry,
        &handle_owner,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        HookKind::Override,
        "override",
        0,
        Some(replace(|ctx| {
            let Some(NativeValue::U32(inner)) = ctx.next()? else {
                unreachable!()
            };
            ctx.set_return(NativeValue::U32(inner + 2))?;
            Ok(CallbackOutcome::Continue)
        })),
    )
    .expect("override");
    let override_handle = registry
        .get_function(targets::ids::TRAFFIC_ENTRY_LANE_CHOICE, &caller)
        .expect("override handle");
    assert!(matches!(
        override_handle.body,
        crate::hooks::FunctionBody::Override { .. }
    ));
    let outcome = registry.invoke_function(&override_handle, traffic_frame());
    assert!(outcome.fatal.is_none());
    assert_eq!(
        outcome.frame.get_return(),
        Some(NativeValue::U32(42)),
        "GetFunction invokes the selected override and its next() reaches base"
    );
    assert_eq!(pre_calls.load(Ordering::Acquire), 0, "pre is bypassed");
    assert_eq!(post_calls.load(Ordering::Acquire), 0, "post is bypassed");
    assert_eq!(
        base_calls.load(Ordering::Acquire),
        2,
        "override next() reached base"
    );
}

#[test]
fn generation_takeover_adopts_and_rollback_restores_previous_callbacks() {
    let registry = HookRegistry::without_installer();
    let mod_id = "reload.mod";
    let make = |value: u32| {
        post(move |ctx| {
            ctx.set_return(NativeValue::U32(value))?;
            Ok(CallbackOutcome::Continue)
        })
    };
    let gen1 = install(
        &registry,
        &owner(mod_id, 1),
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        HookKind::Post,
        "k",
        0,
        Some(make(5)),
    )
    .expect("gen1");
    let gen2 = install(
        &registry,
        &owner(mod_id, 2),
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        HookKind::Post,
        "k",
        0,
        Some(make(6)),
    )
    .expect("gen2 adopts");
    assert_eq!(gen2.id, gen1.id, "takeover keeps the live record");
    assert_eq!(gen2.owner.generation, 2);
    let outcome = dispatch(
        &registry,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        traffic_frame(),
        base_u32(0),
    );
    assert_eq!(outcome.frame.get_return(), Some(NativeValue::U32(6)));

    // Stale generations are refused while the newer generation is registered.
    assert!(matches!(
        install(
            &registry,
            &owner(mod_id, 1),
            targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
            HookKind::Post,
            "other",
            0,
            Some(make(1)),
        ),
        Err(HookError::StaleGeneration { .. })
    ));

    // A third generation adopts the second; failed gen 3 restores gen 2, then gen 2 restores gen 1.
    let gen3 = install(
        &registry,
        &owner(mod_id, 3),
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        HookKind::Post,
        "k",
        0,
        Some(make(7)),
    )
    .expect("gen3 adopts");
    assert_eq!(gen3.id, gen1.id);
    assert_eq!(
        dispatch(
            &registry,
            targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
            traffic_frame(),
            base_u32(0)
        )
        .frame
        .get_return(),
        Some(NativeValue::U32(7))
    );
    assert_eq!(registry.uninstall_generation(mod_id, 3), 1);
    assert_eq!(
        dispatch(
            &registry,
            targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
            traffic_frame(),
            base_u32(0)
        )
        .frame
        .get_return(),
        Some(NativeValue::U32(6)),
        "failed gen 3 hands the record back to gen 2"
    );
    let restored = registry.get(gen1.id).expect("record");
    assert_eq!(restored.owner.generation, 2);
    assert_eq!(registry.uninstall_generation(mod_id, 2), 1);
    assert_eq!(
        dispatch(
            &registry,
            targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
            traffic_frame(),
            base_u32(0)
        )
        .frame
        .get_return(),
        Some(NativeValue::U32(5)),
        "failed gen 2 hands the record back to gen 1"
    );
    assert_eq!(registry.uninstall_owner(mod_id), 1);
    assert!(registry.is_empty());
}

#[test]
fn same_generation_key_update_replaces_in_place_without_duplicate() {
    let registry = HookRegistry::without_installer();
    let owner = owner("update.mod", 1);
    let first = install(
        &registry,
        &owner,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        HookKind::Post,
        "k",
        0,
        Some(post(|ctx| {
            ctx.set_return(NativeValue::U32(1))?;
            Ok(CallbackOutcome::Continue)
        })),
    )
    .expect("first");
    let updated = install(
        &registry,
        &owner,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        HookKind::Post,
        "k",
        5,
        Some(post(|ctx| {
            ctx.set_return(NativeValue::U32(2))?;
            Ok(CallbackOutcome::Continue)
        })),
    )
    .expect("update");
    assert_eq!(updated.id, first.id);
    assert_eq!(updated.priority, 5);
    assert_eq!(registry.len(), 1);
    let outcome = dispatch(
        &registry,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        traffic_frame(),
        base_u32(0),
    );
    assert_eq!(outcome.frame.get_return(), Some(NativeValue::U32(2)));
}

#[test]
fn backend_lifecycle_first_install_last_uninstall_and_rollback() {
    let backend = Arc::new(BackendLog::default());
    let events = Arc::new(EventLog::default());
    let registry = HookRegistry::new(
        Some(backend.clone() as Arc<dyn TargetInstaller>),
        Some(events.clone()),
    );
    let owner_a = owner("mods.a", 1);
    let owner_b = owner("mods.b", 1);
    let target_id = targets::ids::TRAFFIC_ENTRY_LANE_CHOICE;

    backend.fail_install.store(true, Ordering::Release);
    let err = install(
        &registry,
        &owner_a,
        target_id,
        HookKind::Pre,
        "pre",
        0,
        Some(pre(|_ctx| Ok(CallbackOutcome::Continue))),
    )
    .expect_err("backend refuses");
    assert!(matches!(err, HookError::InstallerFailed { .. }));
    assert!(registry.is_empty(), "failed native install rolls back");
    assert!(
        events
            .refused
            .lock()
            .iter()
            .any(|message| message.contains("backend refused"))
    );

    backend.fail_install.store(false, Ordering::Release);
    let first = install(
        &registry,
        &owner_a,
        target_id,
        HookKind::Pre,
        "pre",
        0,
        Some(pre(|_ctx| Ok(CallbackOutcome::Continue))),
    )
    .expect("first");
    assert_eq!(first.state, HookState::Installed);
    assert_eq!(*backend.installs.lock(), vec![target_id]);
    let second = install(
        &registry,
        &owner_b,
        target_id,
        HookKind::Post,
        "post",
        0,
        Some(post(|_ctx| Ok(CallbackOutcome::Continue))),
    )
    .expect("second owner");
    assert_eq!(
        *backend.installs.lock(),
        vec![target_id],
        "a second owner must not reinstall the dispatcher"
    );
    assert_eq!(second.state, HookState::Installed);

    registry
        .uninstall(first.id, &owner_a)
        .expect("remove first");
    assert!(backend.uninstalls.lock().is_empty(), "target stays armed");
    backend.fail_uninstall.store(true, Ordering::Release);
    let err = registry
        .uninstall(second.id, &owner_b)
        .expect_err("backend refuses uninstall");
    assert!(matches!(err, HookError::InstallerFailed { .. }));
    assert!(
        registry.get(second.id).is_some(),
        "record survives failed disarm"
    );
    backend.fail_uninstall.store(false, Ordering::Release);
    registry
        .uninstall(second.id, &owner_b)
        .expect("remove last");
    assert_eq!(*backend.uninstalls.lock(), vec![target_id]);
    assert!(registry.is_empty());
    assert!(events.uninstalled.lock().len() == 2);
}

#[test]
fn data_slots_are_multi_owner_and_share_target_lifecycle() {
    let backend = Arc::new(BackendLog::default());
    let registry = HookRegistry::new(Some(backend.clone() as Arc<dyn TargetInstaller>), None);
    let owner_a = owner("mods.a", 1);
    let owner_b = owner("mods.b", 1);
    let first = install(
        &registry,
        &owner_a,
        targets::ids::CLOCK_LAST_TIME,
        HookKind::Data,
        "data",
        0,
        None,
    )
    .expect("owner a data lease");
    let second = install(
        &registry,
        &owner_b,
        targets::ids::CLOCK_LAST_TIME,
        HookKind::Data,
        "data",
        0,
        None,
    )
    .expect("owner b data lease");
    assert_eq!(
        *backend.installs.lock(),
        vec![targets::ids::CLOCK_LAST_TIME]
    );
    assert_eq!(first.kind, HookKind::Data);
    assert_eq!(second.kind, HookKind::Data);
    assert_eq!(registry.len(), 2);

    // Data kind is refused on a callable target and pre/post are refused on a data target.
    assert!(matches!(
        install(
            &registry,
            &owner_a,
            targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
            HookKind::Data,
            "data",
            0,
            None,
        ),
        Err(HookError::UnsupportedKind { .. })
    ));
    assert!(matches!(
        install(
            &registry,
            &owner_a,
            targets::ids::CLOCK_LAST_TIME,
            HookKind::Pre,
            "pre",
            0,
            None,
        ),
        Err(HookError::UnsupportedKind { .. })
    ));

    registry.uninstall(first.id, &owner_a).expect("remove a");
    assert!(backend.uninstalls.lock().is_empty());
    registry.uninstall(second.id, &owner_b).expect("remove b");
    assert_eq!(
        *backend.uninstalls.lock(),
        vec![targets::ids::CLOCK_LAST_TIME]
    );
}

#[test]
fn owner_and_generation_uninstall_paths_remove_only_owned_records() {
    let backend = Arc::new(BackendLog::default());
    let registry = HookRegistry::new(Some(backend.clone() as Arc<dyn TargetInstaller>), None);
    let owner_a = owner("mods.a", 1);
    let owner_b = owner("mods.b", 1);
    install(
        &registry,
        &owner_a,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        HookKind::Pre,
        "pre",
        0,
        Some(pre(|_ctx| Ok(CallbackOutcome::Continue))),
    )
    .expect("a traffic");
    install(
        &registry,
        &owner_a,
        targets::ids::UPDATE_PHYSICS_MAP,
        HookKind::Post,
        "post",
        0,
        Some(post(|_ctx| Ok(CallbackOutcome::Continue))),
    )
    .expect("a update");
    install(
        &registry,
        &owner_b,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        HookKind::Post,
        "post",
        0,
        Some(post(|_ctx| Ok(CallbackOutcome::Continue))),
    )
    .expect("b traffic");
    assert_eq!(registry.uninstall_owner("mods.a"), 2);
    assert_eq!(registry.len(), 1);
    assert_eq!(
        *backend.uninstalls.lock(),
        vec![targets::ids::UPDATE_PHYSICS_MAP],
        "traffic target still has mods.b"
    );
    assert_eq!(registry.uninstall_owner("mods.b"), 1);
    assert_eq!(
        *backend.uninstalls.lock(),
        vec![
            targets::ids::UPDATE_PHYSICS_MAP,
            targets::ids::TRAFFIC_ENTRY_LANE_CHOICE
        ]
    );
    assert!(registry.is_empty());
}

#[test]
fn foreign_owner_and_duplicate_owner_rules_are_enforced() {
    let registry = HookRegistry::without_installer();
    let record = install(
        &registry,
        &owner("owner.mod", 1),
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        HookKind::Post,
        "post",
        0,
        Some(post(|_ctx| Ok(CallbackOutcome::Continue))),
    )
    .expect("install");
    let foreign = registry
        .uninstall(record.id, &owner("intruder.mod", 1))
        .expect_err("foreign");
    assert!(matches!(foreign, HookError::ForeignHook { .. }));
    assert!(matches!(
        HookOwner::new(" ", 1),
        Err(HookError::InvalidOwner(_))
    ));
    assert!(matches!(
        HookOwner::new("valid.mod", 0),
        Err(HookError::InvalidOwner(_))
    ));
    assert!(matches!(
        HookOwner::with_origin(BASE_OWNER_ID, 1, OwnerOrigin::Loader),
        Ok(owner) if owner.is_loader()
    ));
    // A mod cannot claim the loader identity.
    let reserved = HookOwner::with_origin("__base", 1, OwnerOrigin::Script).expect("owner");
    assert!(matches!(
        install(
            &registry,
            &reserved,
            targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
            HookKind::Pre,
            "pre",
            0,
            Some(pre(|_ctx| Ok(CallbackOutcome::Continue))),
        ),
        Err(HookError::ReservedOwner { .. })
    ));
    // Invalid keys fail closed.
    assert!(matches!(
        install(
            &registry,
            &owner("other.mod", 1),
            targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
            HookKind::Pre,
            "   ",
            0,
            Some(pre(|_ctx| Ok(CallbackOutcome::Continue))),
        ),
        Err(HookError::InvalidKey { .. })
    ));
}

#[test]
fn reentrant_mutation_during_dispatch_is_refused() {
    let registry = Arc::new(HookRegistry::without_installer());
    let owner = owner("reentrant.mod", 1);
    let observed = Arc::new(Mutex::new(None::<HookError>));
    let registry_for_cb = Arc::clone(&registry);
    let observed_for_cb = Arc::clone(&observed);
    install(
        &registry,
        &owner,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        HookKind::Pre,
        "pre",
        0,
        Some(pre(move |_ctx| {
            let err = registry_for_cb
                .install(
                    HookDescriptor::new(
                        target(targets::ids::UPDATE_PHYSICS_MAP).seam,
                        HookKind::Post,
                        HookOwner::new("reentrant.mod", 1).expect("owner"),
                    )
                    .with_key("nested"),
                )
                .expect_err("reentrant install must fail");
            *observed_for_cb.lock() = Some(err);
            Ok(CallbackOutcome::Continue)
        })),
    )
    .expect("pre");
    let outcome = dispatch(
        &registry,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        traffic_frame(),
        base_u32(1),
    );
    assert!(outcome.fatal.is_none());
    assert!(matches!(
        *observed.lock(),
        Some(HookError::ReentrantMutation)
    ));
    assert_eq!(registry.len(), 1);
}

#[test]
fn layout_fields_are_readable_and_writable_through_the_frame() {
    let registry = HookRegistry::without_installer();
    let owner = owner("field.mod", 1);
    let mut buffer = vec![0u8; 0x800];
    // SAFETY: buffer is a local aligned-enough allocation larger than the field offsets.
    unsafe {
        (buffer.as_mut_ptr().add(0x708) as *mut f32).write_unaligned(1.5);
        (buffer.as_mut_ptr().add(0x70C) as *mut f32).write_unaligned(-2.0);
    }
    let receiver = buffer.as_mut_ptr() as usize;
    let base_layout = target(targets::ids::ZONING_GRID_SHUTDOWN);
    let frame = HookFrame::new(base_layout, receiver, vec![]).expect("frame");
    assert_eq!(frame.get_field("originX"), Ok(NativeValue::F32(1.5)));
    assert!(matches!(
        frame.get_field("missing"),
        Err(HookFault::UnknownField(_))
    ));

    let observed = Arc::new(Mutex::new(Vec::<NativeValue>::new()));
    let seen = Arc::clone(&observed);
    install(
        &registry,
        &owner,
        targets::ids::ZONING_GRID_SHUTDOWN,
        HookKind::Pre,
        "pre",
        0,
        Some(pre(move |ctx| {
            let value = ctx.get_field("originX")?;
            seen.lock().push(value);
            ctx.set_field("originX", NativeValue::F32(2.5))?;
            ctx.set_field("originZ", NativeValue::F32(-3.0))?;
            Ok(CallbackOutcome::Continue)
        })),
    )
    .expect("pre");
    let base_seen = Arc::new(Mutex::new(None));
    let record = Arc::clone(&base_seen);
    let outcome = dispatch(
        &registry,
        targets::ids::ZONING_GRID_SHUTDOWN,
        frame,
        move |frame: &mut HookFrame| {
            *record.lock() = Some(frame.get_field("originX").expect("originX"));
            Ok(())
        },
    );
    assert!(outcome.fatal.is_none());
    assert_eq!(*observed.lock(), vec![NativeValue::F32(1.5)]);
    assert_eq!(*base_seen.lock(), Some(NativeValue::F32(2.5)));
    // SAFETY: buffer is still alive and offsets are within its allocation.
    let origin_z = unsafe { (buffer.as_ptr().add(0x70C) as *const f32).read_unaligned() };
    assert_eq!(origin_z, -3.0);
}

#[test]
fn target_descriptors_match_verified_abi_and_fixed_base_policy() {
    for descriptor in targets::TARGETS {
        assert_eq!(
            descriptor.signature.validate(),
            Ok(()),
            "{} signature invalid",
            descriptor.id
        );
    }
    let send = target(targets::ids::SEND_REGION_LOAD_RESULT);
    assert_eq!(send.signature.convention.name(), "stdcall");
    assert_eq!(
        send.signature.ret,
        crate::hooks::ReturnSpec::Eax(crate::hooks::ValueType::U32)
    );
    assert_eq!(send.signature.stack_pop, 4);
    assert_eq!(
        EngineSeam::Region(RegionSeam::SendRegionLoadResult).install_kind(),
        crate::hooks::InstallKind::EntryDetour
    );
    let end = target(targets::ids::END_REGION_LOAD);
    assert_eq!(end.signature.convention.name(), "thiscall");
    assert_eq!(end.signature.stack_pop, 8);
    assert_eq!(
        end.signature.ret,
        crate::hooks::ReturnSpec::Eax(crate::hooks::ValueType::U32)
    );
    let dt = target(targets::ids::TRAFFIC_DT_UPDATE);
    assert_eq!(dt.install_kind, crate::hooks::InstallKind::VtableSlot);
    assert_eq!(dt.signature.args.len(), 1);
    assert_eq!(dt.signature.ret, crate::hooks::ReturnSpec::Void);
    let entry = target(targets::ids::TRAFFIC_ENTRY_LANE_CHOICE);
    assert_eq!(entry.signature.stack_pop, 12);
    assert_eq!(entry.signature.args.len(), 3);
    assert!(entry.signature.args.iter().all(|arg| arg.re_pending));
    assert_eq!(entry.base_policy, crate::hooks::BasePolicy::Overridable);
    assert!(ClockSeam::ClockEaWebKitCurrentTime.is_procedure_entry());
    assert!(ClockSeam::ClockSimCityTimeCallback.is_procedure_entry());
    assert!(!ClockSeam::ClockEaWebKitLastTime.is_procedure_entry());
    assert!(matches!(
        RegionSeam::SendRegionLoadResult.abi(),
        crate::hooks::SeamAbi::StdcallEax { stack_args: 4 }
    ));
    assert!(matches!(
        RegionSeam::EndRegionLoad.abi(),
        crate::hooks::SeamAbi::ThiscallEax { stack_args: 8 }
    ));
    let fixed = targets::TARGETS
        .iter()
        .filter(|descriptor| {
            descriptor.is_fixed_base()
                && descriptor.availability == crate::hooks::TargetAvailability::Hookable
        })
        .count();
    assert_eq!(fixed, 10);
    assert!(targets::hookable_target_ids().contains(&targets::ids::UPDATE_PHYSICS_MAP));
    assert!(!targets::hookable_target_ids().contains(&targets::ids::TERRAIN_MAX_SCALE_SETTER));
}

#[test]
fn concurrent_readers_and_snapshot_swaps_do_not_observe_retired_callbacks() {
    let registry = Arc::new(HookRegistry::without_installer());
    let owner = owner("concurrent.mod", 1);
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    install(
        &registry,
        &owner,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        HookKind::Pre,
        "pre",
        0,
        Some(pre(move |_ctx| {
            counter.fetch_add(1, Ordering::Relaxed);
            Ok(CallbackOutcome::Continue)
        })),
    )
    .expect("pre");
    let stop = Arc::new(AtomicBool::new(false));
    let mut readers = Vec::new();
    for _ in 0..4 {
        let registry = Arc::clone(&registry);
        let stop = Arc::clone(&stop);
        readers.push(std::thread::spawn(move || {
            let mut completed = 0usize;
            while !stop.load(Ordering::Acquire) || completed < 64 {
                let frame = HookFrame::new(
                    target(targets::ids::TRAFFIC_ENTRY_LANE_CHOICE),
                    0,
                    vec![
                        NativeValue::U32(1),
                        NativeValue::U32(2),
                        NativeValue::U32(3),
                    ],
                )
                .expect("frame");
                let outcome = registry.dispatch_with(
                    targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
                    frame,
                    |frame: &mut HookFrame| frame.set_body_return(NativeValue::U32(1)),
                );
                assert!(outcome.fatal.is_none(), "{:?}", outcome.fatal);
                let value = outcome.frame.get_return();
                assert!(
                    matches!(value, Some(NativeValue::U32(1)) | Some(NativeValue::U32(9))),
                    "unexpected concurrent result: {value:?}"
                );
                completed += 1;
            }
        }));
    }
    for iteration in 0..64u32 {
        let override_record = install(
            &registry,
            &owner,
            targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
            HookKind::Override,
            "toggle",
            iteration as i32,
            Some(replace(|_ctx| {
                Ok(CallbackOutcome::Replace(NativeValue::U32(9)))
            })),
        )
        .expect("toggle override in");
        registry
            .uninstall(override_record.id, &owner)
            .expect("toggle override out");
    }
    stop.store(true, Ordering::Release);
    for reader in readers {
        reader.join().expect("reader thread");
    }
    assert!(calls.load(Ordering::Relaxed) > 0);
    let outcome = dispatch(
        &registry,
        targets::ids::TRAFFIC_ENTRY_LANE_CHOICE,
        traffic_frame(),
        base_u32(1),
    );
    assert_eq!(outcome.frame.get_return(), Some(NativeValue::U32(1)));
}

#[test]
fn clock_pointer_slot_chains_multi_owner_f64_callbacks() {
    let registry = HookRegistry::without_installer();
    let owner_a = owner("clock.a", 1);
    let owner_b = owner("clock.b", 1);
    let target_id = targets::ids::CLOCK_TIME_CALLBACK_SLOT;
    install(
        &registry,
        &owner_a,
        target_id,
        HookKind::Pre,
        "pre",
        0,
        Some(pre(|_ctx| Ok(CallbackOutcome::Continue))),
    )
    .expect("clock pre");
    install(
        &registry,
        &owner_a,
        target_id,
        HookKind::Override,
        "override",
        0,
        Some(replace(|_ctx| {
            Ok(CallbackOutcome::Replace(NativeValue::F64(123.5)))
        })),
    )
    .expect("clock override");
    install(
        &registry,
        &owner_b,
        target_id,
        HookKind::Post,
        "post",
        0,
        Some(post(|ctx| {
            let Some(NativeValue::F64(value)) = ctx.get_return() else {
                unreachable!()
            };
            ctx.set_return(NativeValue::F64(value + 0.25))?;
            Ok(CallbackOutcome::Continue)
        })),
    )
    .expect("clock post");
    let outcome = dispatch(
        &registry,
        target_id,
        frame(target_id, vec![]),
        |frame: &mut HookFrame| frame.set_body_return(NativeValue::F64(100.25)),
    );
    assert!(outcome.fatal.is_none());
    assert_eq!(
        outcome.frame.get_return(),
        Some(NativeValue::F64(123.75)),
        "f64 values are preserved through the chain"
    );
    registry.set_base_invoker(
        target_id,
        Arc::new(|frame: &mut HookFrame| frame.set_body_return(NativeValue::F64(42.5))),
    );
    let handle = registry
        .get_function(target_id, &owner_a)
        .expect("clock handle");
    assert!(matches!(
        handle.body,
        crate::hooks::FunctionBody::Override { .. }
    ));
    let outcome = registry.invoke_function(&handle, frame(target_id, vec![]));
    assert!(outcome.fatal.is_none());
    assert_eq!(outcome.frame.get_return(), Some(NativeValue::F64(123.5)));
}
