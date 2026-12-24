//! Chain-runtime regression tests for receiver-field rollback, block kind policy, snapshot
//! retirement/version consistency and post-callback self-handle revocation.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use parking_lot::Mutex;

use crate::hooks::chain::{ChainSnapshot, FnHookCallback, HookNode, TargetCell};
use crate::hooks::domains::region::RegionSeam;
use crate::hooks::frame::HookFrame;
use crate::hooks::registry::HookRegistry;
use crate::hooks::targets::{ids, target_descriptor};
use crate::hooks::types::{EngineSeam, HookDescriptor, HookId, HookKind, HookOwner, OwnerOrigin};
use crate::hooks::value::{CallbackOutcome, HookFault, NativeValue};

fn owner() -> HookOwner {
    HookOwner::with_origin("chain.tests", 1, OwnerOrigin::Script).expect("owner")
}

fn callback<F>(f: F) -> Arc<dyn crate::hooks::chain::HookCallback>
where
    F: Fn(HookKind, &mut crate::hooks::chain::HookContext) -> Result<CallbackOutcome, HookFault>
        + Send
        + Sync
        + 'static,
{
    Arc::new(FnHookCallback::new(f))
}

fn zoning_pre(
    registry: &HookRegistry,
    key: &str,
    f: impl Fn(HookKind, &mut crate::hooks::chain::HookContext) -> Result<CallbackOutcome, HookFault>
    + Send
    + Sync
    + 'static,
) {
    let mut descriptor = HookDescriptor::new(
        EngineSeam::Region(RegionSeam::ZoningGridShutdown),
        HookKind::Pre,
        owner(),
    );
    descriptor.key = Some(key.to_owned());
    descriptor.callback = Some(callback(f));
    registry.install(descriptor).expect("pre installs");
}

#[test]
fn failing_pre_callback_discards_receiver_field_mutations() {
    let registry = HookRegistry::without_installer();
    let mut buffer = vec![0u8; 0x800];
    buffer[0x708..0x70C].copy_from_slice(&1.5f32.to_ne_bytes());
    let receiver = buffer.as_ptr() as usize;
    let observed = Arc::new(Mutex::new(Vec::<f32>::new()));

    zoning_pre(&registry, "mutate-then-fault", {
        let observed = Arc::clone(&observed);
        move |_, ctx| {
            assert_eq!(ctx.get_field("originX"), Ok(NativeValue::F32(1.5)));
            ctx.set_field("originX", NativeValue::F32(9.0))?;
            *observed.lock() = vec![match ctx.get_field("originX")? {
                NativeValue::F32(value) => value,
                other => panic!("unexpected field value {other:?}"),
            }];
            Err(HookFault::Callback("pre failed after writing".into()))
        }
    });

    let target = target_descriptor(ids::ZONING_GRID_SHUTDOWN).expect("target");
    let base_observed = Arc::new(Mutex::new(None::<f32>));
    let base_seen = Arc::clone(&base_observed);
    let outcome = registry.dispatch_with(
        ids::ZONING_GRID_SHUTDOWN,
        HookFrame::new(target, receiver, Vec::new()).expect("frame"),
        move |frame: &mut HookFrame| {
            let NativeValue::F32(value) = frame.get_field("originX")? else {
                unreachable!()
            };
            *base_seen.lock() = Some(value);
            Ok(())
        },
    );
    assert!(outcome.fatal.is_none(), "a failing pre is isolated");
    assert_eq!(*observed.lock(), vec![9.0], "callback saw its own write");
    assert_eq!(
        *base_observed.lock(),
        Some(1.5),
        "body saw the original receiver field after rollback"
    );
    let restored = f32::from_ne_bytes(buffer[0x708..0x70C].try_into().unwrap());
    assert_eq!(restored, 1.5, "native receiver bytes were restored");
    assert!(
        outcome
            .faults
            .iter()
            .any(|fault| fault.fault == HookFault::Callback("pre failed after writing".into())),
        "{:?}",
        outcome.faults
    );
}

#[test]
fn fixed_base_refused_block_discards_pre_field_mutations() {
    let registry = HookRegistry::without_installer();
    let mut buffer = vec![0u8; 0x800];
    buffer[0x708..0x70C].copy_from_slice(&1.5f32.to_ne_bytes());
    let receiver = buffer.as_ptr() as usize;
    zoning_pre(&registry, "write-then-block", |_, ctx| {
        ctx.set_field("originX", NativeValue::F32(4.0))?;
        Ok(CallbackOutcome::Block)
    });
    let target = target_descriptor(ids::ZONING_GRID_SHUTDOWN).expect("target");
    let base_observed = Arc::new(Mutex::new(None::<f32>));
    let base_seen = Arc::clone(&base_observed);
    let outcome = registry.dispatch_with(
        ids::ZONING_GRID_SHUTDOWN,
        HookFrame::new(target, receiver, Vec::new()).expect("frame"),
        move |frame: &mut HookFrame| {
            let NativeValue::F32(value) = frame.get_field("originX")? else {
                unreachable!()
            };
            *base_seen.lock() = Some(value);
            Ok(())
        },
    );
    assert!(outcome.fatal.is_none());
    assert_eq!(
        *base_observed.lock(),
        Some(1.5),
        "refused block rolled fields back"
    );
    assert!(
        outcome
            .faults
            .iter()
            .any(|fault| fault.fault == HookFault::BlockNotAllowed)
    );
}

#[test]
fn block_helper_is_refused_outside_pre() {
    let registry = HookRegistry::without_installer();
    let target = target_descriptor(ids::TRAFFIC_ENTRY_LANE_CHOICE).expect("target");
    let owner = owner();
    let post_result = Arc::new(Mutex::new(None::<HookFault>));
    let recorded = Arc::clone(&post_result);
    let mut post = HookDescriptor::new(
        EngineSeam::Traffic(crate::hooks::domains::traffic::TrafficSeam::TrafficEntryLaneChoice),
        HookKind::Post,
        owner.clone(),
    );
    post.key = Some("post-block".into());
    post.callback = Some(callback(move |_, ctx| {
        *recorded.lock() = Some(ctx.block().expect_err("post block must be refused"));
        Ok(CallbackOutcome::Continue)
    }));
    registry.install(post).expect("post installs");
    let override_result = Arc::new(Mutex::new(None::<HookFault>));
    let recorded = Arc::clone(&override_result);
    let mut override_descriptor = HookDescriptor::new(
        EngineSeam::Traffic(crate::hooks::domains::traffic::TrafficSeam::TrafficEntryLaneChoice),
        HookKind::Override,
        owner,
    );
    override_descriptor.key = Some("override-block".into());
    override_descriptor.callback = Some(callback(move |_, ctx| {
        *recorded.lock() = Some(ctx.block().expect_err("override block must be refused"));
        ctx.next()?;
        Ok(CallbackOutcome::Continue)
    }));
    registry
        .install(override_descriptor)
        .expect("override installs");

    let outcome = registry.dispatch_with(
        ids::TRAFFIC_ENTRY_LANE_CHOICE,
        HookFrame::new(
            target,
            0,
            vec![
                NativeValue::U32(1),
                NativeValue::U32(2),
                NativeValue::U32(3),
            ],
        )
        .expect("frame"),
        |frame: &mut HookFrame| frame.set_body_return(NativeValue::U32(6)),
    );
    assert!(outcome.fatal.is_none(), "{:?}", outcome.fatal);
    assert!(matches!(
        *post_result.lock(),
        Some(HookFault::NotAllowed(_))
    ));
    assert!(matches!(
        *override_result.lock(),
        Some(HookFault::NotAllowed(_))
    ));
    assert_eq!(outcome.frame.get_return(), Some(NativeValue::U32(6)));
}

#[test]
fn retired_snapshot_callback_never_runs_after_removal() {
    let registry = HookRegistry::without_installer();
    let target = target_descriptor(ids::TRAFFIC_ENTRY_LANE_CHOICE).expect("target");
    let hits = Arc::new(AtomicUsize::new(0));
    let mut descriptor = HookDescriptor::new(
        EngineSeam::Traffic(crate::hooks::domains::traffic::TrafficSeam::TrafficEntryLaneChoice),
        HookKind::Post,
        owner(),
    );
    descriptor.key = Some("retired".into());
    let counter = Arc::clone(&hits);
    descriptor.callback = Some(callback(move |_, _| {
        counter.fetch_add(1, Ordering::SeqCst);
        Ok(CallbackOutcome::Continue)
    }));
    let record = registry.install(descriptor).expect("post installs");
    let dispatch = || {
        registry.dispatch_with(
            ids::TRAFFIC_ENTRY_LANE_CHOICE,
            HookFrame::new(
                target,
                0,
                vec![
                    NativeValue::U32(1),
                    NativeValue::U32(2),
                    NativeValue::U32(3),
                ],
            )
            .expect("frame"),
            |frame: &mut HookFrame| frame.set_body_return(NativeValue::U32(6)),
        )
    };
    dispatch();
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    registry.uninstall(record.id, &owner()).expect("remove");
    for _ in 0..32 {
        let outcome = dispatch();
        assert_eq!(outcome.frame.get_return(), Some(NativeValue::U32(6)));
    }
    assert_eq!(
        hits.load(Ordering::SeqCst),
        1,
        "retired callback never ran again"
    );
}

#[test]
fn snapshot_and_version_is_consistent_under_concurrent_publication() {
    let target = target_descriptor(ids::TRAFFIC_ENTRY_LANE_CHOICE).expect("target");
    let node = HookNode {
        id: HookId::from_raw(1),
        owner: owner(),
        kind: HookKind::Post,
        key: "node".into(),
        priority: 0,
        order: 1,
        callback: None,
        active: Arc::new(AtomicBool::new(true)),
    };
    let snapshot = || {
        Arc::new(ChainSnapshot {
            pre: Vec::new().into_boxed_slice(),
            overrides: Vec::new().into_boxed_slice(),
            post: vec![node.clone()].into_boxed_slice(),
        })
    };
    let cell = Arc::new(TargetCell::new(target));
    let stop = Arc::new(AtomicBool::new(false));
    let mismatch = Arc::new(AtomicBool::new(false));
    let mut readers = Vec::new();
    for _ in 0..4 {
        let cell = Arc::clone(&cell);
        let stop = Arc::clone(&stop);
        let mismatch = Arc::clone(&mismatch);
        readers.push(std::thread::spawn(move || {
            while !stop.load(Ordering::Acquire) {
                let (version, active) = cell.snapshot_and_version();
                if (version % 2 == 1) != active.is_some() {
                    mismatch.store(true, Ordering::Release);
                }
                // Hold the cloned Arc across later publications to exercise safe reclamation.
                std::thread::yield_now();
                drop(active);
            }
        }));
    }
    let mut published = 0u64;
    for round in 0..2000u64 {
        let active = if round % 2 == 0 {
            Some(snapshot())
        } else {
            None
        };
        published = cell.publish(active);
    }
    stop.store(true, Ordering::Release);
    for reader in readers {
        reader.join().expect("reader");
    }
    assert!(
        !mismatch.load(Ordering::Acquire),
        "version/snapshot pair torn"
    );
    assert_eq!(published, 2000);
    let (version, active) = cell.snapshot_and_version();
    assert_eq!(version, 2000);
    assert!(active.is_none());
}
#[test]
fn override_fault_is_recorded_once_with_owner_attribution() {
    let registry = HookRegistry::without_installer();
    let target = target_descriptor(ids::TRAFFIC_ENTRY_LANE_CHOICE).expect("target");
    let owner = owner();
    let mut descriptor = HookDescriptor::new(
        EngineSeam::Traffic(crate::hooks::domains::traffic::TrafficSeam::TrafficEntryLaneChoice),
        HookKind::Override,
        owner.clone(),
    );
    descriptor.key = Some("broken".into());
    descriptor.callback = Some(callback(|_, _| {
        Err(HookFault::Callback("override exploded".into()))
    }));
    let installed = registry.install(descriptor).expect("override installs");
    let outcome = registry.dispatch_with(
        ids::TRAFFIC_ENTRY_LANE_CHOICE,
        HookFrame::new(
            target,
            0,
            vec![
                NativeValue::U32(1),
                NativeValue::U32(2),
                NativeValue::U32(3),
            ],
        )
        .expect("frame"),
        |frame: &mut HookFrame| frame.set_body_return(NativeValue::U32(6)),
    );
    assert!(matches!(outcome.fatal, Some(HookFault::Callback(_))));
    assert_eq!(
        outcome.faults.len(),
        1,
        "fault recorded once: {:?}",
        outcome.faults
    );
    let record = &outcome.faults[0];
    assert_eq!(record.hook_id, Some(installed.id));
    assert_eq!(record.owner.as_ref(), Some(&owner));
    assert_eq!(record.kind, Some(HookKind::Override));
    assert_eq!(
        outcome.frame.get_return(),
        Some(NativeValue::U32(0)),
        "neutral override return"
    );
}

#[test]
fn generation_watermark_stays_monotonic_after_removal_until_owner_uninstall() {
    let registry = HookRegistry::without_installer();
    let gen1 = HookOwner::with_origin("mod.watermark", 1, OwnerOrigin::Script).expect("gen1");
    let gen2 = HookOwner::with_origin("mod.watermark", 2, OwnerOrigin::Script).expect("gen2");
    let install = |owner: &HookOwner, key: &str| {
        let mut descriptor = HookDescriptor::new(
            EngineSeam::Traffic(
                crate::hooks::domains::traffic::TrafficSeam::TrafficEntryLaneChoice,
            ),
            HookKind::Post,
            owner.clone(),
        );
        descriptor.key = Some(key.to_owned());
        descriptor.callback = Some(callback(|_, _| Ok(CallbackOutcome::Continue)));
        registry.install(descriptor)
    };
    install(&gen1, "a").expect("gen1 hook");
    let gen2_record = install(&gen2, "b").expect("gen2 hook");
    registry
        .uninstall(gen2_record.id, &gen2)
        .expect("remove gen2 hook");

    // Removing the newest generation's only record must not let the superseded generation act.
    assert!(matches!(
        install(&gen1, "c"),
        Err(crate::hooks::HookError::StaleGeneration { .. })
    ));
    let gen2_again = install(&gen2, "b").expect("current generation may install again");
    assert_eq!(gen2_again.owner.generation, 2);

    // Disabling/unloading the owner resets the watermark.
    assert_eq!(registry.uninstall_owner("mod.watermark"), 2);
    install(&gen1, "c").expect("gen1 allowed after owner uninstall");
}
#[test]
fn nested_dispatch_depth_is_bounded_across_native_callbacks() {
    use crate::hooks::chain::MAX_HOOK_DEPTH;
    use std::sync::Weak;

    let registry = Arc::new(HookRegistry::without_installer());
    let target = target_descriptor(ids::TRAFFIC_ENTRY_LANE_CHOICE).expect("target");
    let calls = Arc::new(AtomicUsize::new(0));
    let limit_seen = Arc::new(AtomicBool::new(false));
    let weak: Weak<HookRegistry> = Arc::downgrade(&registry);
    let mut descriptor = HookDescriptor::new(
        EngineSeam::Traffic(crate::hooks::domains::traffic::TrafficSeam::TrafficEntryLaneChoice),
        HookKind::Pre,
        owner(),
    );
    descriptor.key = Some("recurse".into());
    let calls_for_cb = Arc::clone(&calls);
    let limit_for_cb = Arc::clone(&limit_seen);
    descriptor.callback = Some(callback(move |_, _ctx| {
        calls_for_cb.fetch_add(1, Ordering::SeqCst);
        if let Some(registry) = weak.upgrade() {
            let outcome = registry.dispatch_with(
                ids::TRAFFIC_ENTRY_LANE_CHOICE,
                HookFrame::new(
                    target,
                    0,
                    vec![
                        NativeValue::U32(1),
                        NativeValue::U32(2),
                        NativeValue::U32(3),
                    ],
                )
                .expect("nested frame"),
                |frame: &mut HookFrame| frame.set_body_return(NativeValue::U32(0)),
            );
            if outcome.fatal == Some(HookFault::DepthExceeded) {
                limit_for_cb.store(true, Ordering::Release);
            }
        }
        Ok(CallbackOutcome::Continue)
    }));
    registry.install(descriptor).expect("pre installs");

    let outcome = registry.dispatch_with(
        ids::TRAFFIC_ENTRY_LANE_CHOICE,
        HookFrame::new(
            target,
            0,
            vec![
                NativeValue::U32(1),
                NativeValue::U32(2),
                NativeValue::U32(3),
            ],
        )
        .expect("frame"),
        |frame: &mut HookFrame| frame.set_body_return(NativeValue::U32(6)),
    );
    assert!(outcome.fatal.is_none(), "{:?}", outcome.fatal);
    assert_eq!(outcome.frame.get_return(), Some(NativeValue::U32(6)));
    assert!(
        limit_seen.load(Ordering::Acquire),
        "nested dispatch eventually hit MAX_HOOK_DEPTH"
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        MAX_HOOK_DEPTH as usize,
        "recursion stopped at the depth bound"
    );
}
