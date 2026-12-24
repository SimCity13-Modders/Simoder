//! Host tests for the entry ABI table, typed adapter ABI contract and the fake entry backend.
//!
//! The `extern "thiscall"` adapters themselves compile only on the 32-bit Windows target; these
//! tests exercise the platform-independent dispatch core (`run_entry`), the declared adapter ABI
//! rows against the target descriptors, and the registry/target-installer lifecycle through an
//! in-memory entry backend.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use parking_lot::Mutex;

use crate::hooks::chain::FnHookCallback;
use crate::hooks::frame::HookFrame;
use crate::hooks::registry::{HookRegistry, TargetInstaller};
use crate::hooks::targets::{TargetDescriptor, TargetId, ids, target_descriptor};
use crate::hooks::types::{
    EngineSeam, HookDescriptor, HookError, HookKind, HookOwner, OwnerOrigin,
};
use crate::hooks::value::{CallbackOutcome, HookFault, NativeValue, ValueType};
use crate::hooks::x86::entry::{
    ENTRY_ADAPTER_ABIS, FIXED_BASE_TARGETS, FREE_ENTRY_TARGETS, adapter_abi, decode_e9_target,
    encode_e9_target, entry_return_f64, entry_return_u32, run_entry, run_entry_fn,
};

fn script_owner(mod_id: &str, generation: u64) -> HookOwner {
    HookOwner::with_origin(mod_id, generation, OwnerOrigin::Script).expect("valid script owner")
}

fn pre_callback<F>(f: F) -> Arc<dyn crate::hooks::chain::HookCallback>
where
    F: Fn(HookKind, &mut crate::hooks::chain::HookContext) -> Result<CallbackOutcome, HookFault>
        + Send
        + Sync
        + 'static,
{
    Arc::new(FnHookCallback::new(f))
}

fn pre_descriptor<F>(owner: HookOwner, key: &str, f: F) -> HookDescriptor
where
    F: Fn(HookKind, &mut crate::hooks::chain::HookContext) -> Result<CallbackOutcome, HookFault>
        + Send
        + Sync
        + 'static,
{
    let mut descriptor = HookDescriptor::new(
        EngineSeam::Region(crate::hooks::domains::region::RegionSeam::EndRegionLoad),
        HookKind::Pre,
        owner,
    );
    descriptor.key = Some(key.to_owned());
    descriptor.callback = Some(pre_callback(f));
    descriptor
}

// --- Declared ABI table ---------------------------------------------------------------

#[test]
fn adapter_abis_match_target_descriptors_exactly() {
    for row in ENTRY_ADAPTER_ABIS {
        let descriptor = target_descriptor(row.target)
            .unwrap_or_else(|| panic!("adapter targets unknown target '{}'", row.target));
        assert_eq!(
            descriptor.signature.convention, row.convention,
            "{} convention",
            row.target
        );
        assert_eq!(
            descriptor.signature.has_implicit_this, row.has_this,
            "{} implicit this",
            row.target
        );
        let declared: Vec<ValueType> = descriptor.signature.args.iter().map(|arg| arg.ty).collect();
        assert_eq!(declared, row.args, "{} argument shapes", row.target);
        assert_eq!(descriptor.signature.ret, row.ret, "{} return", row.target);
        assert_eq!(
            descriptor.signature.stack_pop, row.stack_pop,
            "{} stack pop",
            row.target
        );
    }
    assert_eq!(FIXED_BASE_TARGETS.len(), 10);
    assert_eq!(FREE_ENTRY_TARGETS.len(), 3);
    for target in FIXED_BASE_TARGETS {
        let descriptor = target_descriptor(*target).expect("fixed target");
        assert!(descriptor.is_fixed_base(), "{}", target);
        assert!(adapter_abi(*target).is_some(), "{}", target);
    }
    for target in FREE_ENTRY_TARGETS {
        assert!(adapter_abi(*target).is_some(), "{}", target);
    }
    assert!(adapter_abi(ids::TRAFFIC_DT_UPDATE).is_some());
    assert!(adapter_abi(ids::CLOCK_CURRENT_TIME).is_none());
    assert!(adapter_abi(ids::TERRAIN_MAX_SCALE_SETTER).is_none());
    assert_eq!(ENTRY_ADAPTER_ABIS.len(), 14);
}

fn sample_value(ty: ValueType) -> NativeValue {
    match ty {
        ValueType::I32 => NativeValue::I32(-3),
        ValueType::U32 => NativeValue::U32(7),
        ValueType::F32 => NativeValue::F32(1.5),
        ValueType::F64 => NativeValue::F64(2.5),
        ValueType::Ptr => NativeValue::Ptr(0x1234),
        ValueType::U64 => NativeValue::U64(9),
    }
}

#[test]
fn every_adapter_target_accepts_its_declared_frame_and_return_shape() {
    let registry = HookRegistry::without_installer();
    for row in ENTRY_ADAPTER_ABIS {
        let args: Vec<NativeValue> = row.args.iter().map(|ty| sample_value(*ty)).collect();
        let ret = row.ret;
        let outcome = run_entry(
            &registry,
            row.target,
            0x1000,
            args,
            move |frame| match ret {
                crate::hooks::targets::ReturnSpec::Void => Ok(()),
                crate::hooks::targets::ReturnSpec::Eax(ValueType::U32) => {
                    frame.set_body_return(NativeValue::U32(42))
                }
                crate::hooks::targets::ReturnSpec::St0F64 => {
                    frame.set_body_return(NativeValue::F64(1.25))
                }
                other => panic!("unexpected test return shape {other:?}"),
            },
        )
        .unwrap_or_else(|fault| panic!("{} frame rejected: {fault}", row.target));
        match row.ret {
            crate::hooks::targets::ReturnSpec::Void => {}
            crate::hooks::targets::ReturnSpec::Eax(ValueType::U32) => {
                assert_eq!(entry_return_u32(&outcome), 42, "{}", row.target);
            }
            crate::hooks::targets::ReturnSpec::St0F64 => {
                assert_eq!(entry_return_f64(&outcome), 1.25, "{}", row.target);
            }
            other => panic!("unexpected return {other:?}"),
        }
    }

    // Wrong argument count or type is rejected before dispatch.
    assert!(
        run_entry(
            &registry,
            ids::ZONING_GRID_SHUTDOWN,
            0x1000,
            vec![NativeValue::U32(1)],
            |_| Ok(())
        )
        .is_err()
    );
    assert!(
        run_entry(
            &registry,
            ids::ZONING_GRID_INIT,
            0x1000,
            vec![NativeValue::U32(1); 5],
            |_| Ok(())
        )
        .is_err()
    );
}

// --- Fixed-base entry composition -----------------------------------------------------

#[test]
fn fixed_base_entry_pre_post_compose_around_loader_base() {
    let registry = HookRegistry::without_installer();
    let owner = script_owner("mod.fixed", 1);
    let seen_min_x = Arc::new(Mutex::new(None::<f32>));
    let seen_by_post = Arc::new(Mutex::new(None::<NativeValue>));

    let mut pre = HookDescriptor::new(
        EngineSeam::Region(crate::hooks::domains::region::RegionSeam::ZoningGridInit),
        HookKind::Pre,
        owner.clone(),
    );
    pre.key = Some("mutate".into());
    pre.callback = Some(pre_callback({
        move |_kind, ctx| {
            let NativeValue::F32(min_x) = ctx.get_arg(0)? else {
                panic!("minX is f32");
            };
            ctx.set_arg(0, NativeValue::F32(min_x + 10.0))?;
            // A pre fallback is allowed but the body result wins when the body runs.
            ctx.set_return(NativeValue::U32(1))?;
            Ok(CallbackOutcome::Continue)
        }
    }));
    registry.install(pre).expect("fixed pre installs");

    let mut post = HookDescriptor::new(
        EngineSeam::Region(crate::hooks::domains::region::RegionSeam::ZoningGridInit),
        HookKind::Post,
        owner.clone(),
    );
    post.key = Some("replace".into());
    post.callback = Some(pre_callback({
        let seen_by_post = Arc::clone(&seen_by_post);
        move |_kind, ctx| {
            *seen_by_post.lock() = ctx.get_return();
            Ok(CallbackOutcome::Replace(NativeValue::U32(200)))
        }
    }));
    registry.install(post).expect("fixed post installs");

    let seen = Arc::clone(&seen_min_x);
    let receiver_buffer = vec![0u8; 0x800];
    let receiver = receiver_buffer.as_ptr() as usize;
    let outcome = run_entry(
        &registry,
        ids::ZONING_GRID_INIT,
        receiver,
        vec![
            NativeValue::F32(1.0),
            NativeValue::F32(2.0),
            NativeValue::F32(3.0),
            NativeValue::F32(4.0),
            NativeValue::F32(5.0),
        ],
        move |frame| {
            let NativeValue::F32(min_x) = frame.arg(0)? else {
                unreachable!()
            };
            *seen.lock() = Some(min_x);
            frame.set_body_return(NativeValue::U32(100))
        },
    )
    .expect("fixed frame");
    assert_eq!(*seen_min_x.lock(), Some(11.0), "pre mutation reached base");
    assert_eq!(*seen_by_post.lock(), Some(NativeValue::U32(100)));
    assert_eq!(entry_return_u32(&outcome), 200, "post replacement returned");
    assert_eq!(
        outcome.frame.this, receiver,
        "receiver preserved for self fields"
    );
}

#[test]
fn fixed_base_refuses_override_and_isolates_block_faults() {
    let registry = HookRegistry::without_installer();
    let owner = script_owner("mod.fixed", 1);
    let mut override_descriptor = HookDescriptor::new(
        EngineSeam::Region(crate::hooks::domains::region::RegionSeam::EndRegionLoad),
        HookKind::Override,
        owner.clone(),
    );
    override_descriptor.callback = Some(pre_callback(|_, _| Ok(CallbackOutcome::Continue)));
    assert!(matches!(
        registry.install(override_descriptor),
        Err(HookError::BaseSeamFixed { .. })
    ));
    assert!(registry.hooks_for_target(ids::END_REGION_LOAD).is_empty());

    let block_pre = pre_descriptor(owner.clone(), "block", |_kind, _ctx| {
        Ok(CallbackOutcome::Block)
    });
    registry.install(block_pre).expect("pre installs");
    let base_calls = Arc::new(AtomicUsize::new(0));
    let calls = Arc::clone(&base_calls);
    let outcome = run_entry(
        &registry,
        ids::END_REGION_LOAD,
        0x2000,
        vec![NativeValue::U32(1), NativeValue::U32(2)],
        move |frame| {
            calls.fetch_add(1, Ordering::SeqCst);
            frame.set_body_return(NativeValue::U32(5))
        },
    )
    .expect("frame");
    assert_eq!(
        base_calls.load(Ordering::SeqCst),
        1,
        "fixed base still runs"
    );
    assert!(
        outcome
            .faults
            .iter()
            .any(|fault| fault.fault == HookFault::BlockNotAllowed),
        "block on fixed base recorded a fault"
    );
}

// --- Free entry override/next/GetFunction --------------------------------------------

#[test]
fn free_entry_override_next_get_function_and_fallbacks() {
    let registry = HookRegistry::without_installer();
    let target = ids::TRAFFIC_ENTRY_LANE_CHOICE;
    let owner = script_owner("mod.free", 1);
    let base = Arc::new(|frame: &mut HookFrame| -> Result<(), HookFault> {
        let NativeValue::U32(a) = frame.arg(0)? else {
            unreachable!()
        };
        let NativeValue::U32(b) = frame.arg(1)? else {
            unreachable!()
        };
        let NativeValue::U32(c) = frame.arg(2)? else {
            unreachable!()
        };
        frame.set_body_return(NativeValue::U32(a + b + c))
    });
    registry.set_base_invoker(target, base.clone());

    let mut pre = HookDescriptor::new(
        EngineSeam::Traffic(crate::hooks::domains::traffic::TrafficSeam::TrafficEntryLaneChoice),
        HookKind::Pre,
        owner.clone(),
    );
    pre.key = Some("pre".into());
    pre.callback = Some(pre_callback(|_kind, ctx| {
        let NativeValue::U32(b) = ctx.get_arg(1)? else {
            unreachable!()
        };
        ctx.set_arg(1, NativeValue::U32(b + 100))?;
        Ok(CallbackOutcome::Continue)
    }));
    registry.install(pre).expect("pre installs");

    let mut override_descriptor = HookDescriptor::new(
        EngineSeam::Traffic(crate::hooks::domains::traffic::TrafficSeam::TrafficEntryLaneChoice),
        HookKind::Override,
        owner.clone(),
    );
    override_descriptor.key = Some("override".into());
    override_descriptor.callback = Some(pre_callback(|_kind, ctx| {
        let lower = ctx.next()?;
        let NativeValue::U32(value) = lower.expect("base produced u32") else {
            unreachable!()
        };
        ctx.set_return(NativeValue::U32(value + 10))?;
        Ok(CallbackOutcome::Continue)
    }));
    let override_record = registry
        .install(override_descriptor)
        .expect("override installs");

    let run = |args: Vec<NativeValue>| {
        let base = base.clone();
        run_entry(&registry, target, 0x3000, args, move |frame| base(frame)).expect("entry frame")
    };
    let outcome = run(vec![
        NativeValue::U32(1),
        NativeValue::U32(2),
        NativeValue::U32(3),
    ]);
    assert_eq!(
        entry_return_u32(&outcome),
        116,
        "pre mutated arg, override added 10"
    );

    // GetFunction captures the winning override and bypasses pre; next() reaches the base.
    let handle = registry.get_function(target, &owner).expect("handle");
    let direct = registry.invoke_function(
        &handle,
        HookFrame::new(
            target_descriptor(target).expect("descriptor"),
            0x3000,
            vec![
                NativeValue::U32(1),
                NativeValue::U32(2),
                NativeValue::U32(3),
            ],
        )
        .expect("frame"),
    );
    assert_eq!(
        entry_return_u32(&direct),
        16,
        "GetFunction bypassed pre and ran override+next"
    );

    // Removing the override promotes the base and expires the old handle.
    registry
        .uninstall(override_record.id, &owner)
        .expect("uninstall override");
    let stale = registry.invoke_function(
        &handle,
        HookFrame::new(
            target_descriptor(target).expect("descriptor"),
            0x3000,
            vec![
                NativeValue::U32(1),
                NativeValue::U32(2),
                NativeValue::U32(3),
            ],
        )
        .expect("frame"),
    );
    assert!(stale.fatal.is_some(), "stale handle fails closed");
    let fresh = registry.get_function(target, &owner).expect("fresh handle");
    let base_only = registry.invoke_function(
        &fresh,
        HookFrame::new(
            target_descriptor(target).expect("descriptor"),
            0x3000,
            vec![
                NativeValue::U32(1),
                NativeValue::U32(2),
                NativeValue::U32(3),
            ],
        )
        .expect("frame"),
    );
    assert_eq!(entry_return_u32(&base_only), 6);
}

#[test]
fn free_entry_block_and_override_missing_return_policies() {
    let registry = HookRegistry::without_installer();
    let owner = script_owner("mod.free", 1);
    let target = ids::UPDATE_PHYSICS_MAP;
    let base_calls = Arc::new(AtomicUsize::new(0));

    let mut block = HookDescriptor::new(
        EngineSeam::Region(crate::hooks::domains::region::RegionSeam::UpdatePhysicsMap),
        HookKind::Pre,
        owner.clone(),
    );
    block.key = Some("block".into());
    block.callback = Some(pre_callback(|_kind, ctx| {
        ctx.block()?;
        Ok(CallbackOutcome::Continue)
    }));
    let record = registry.install(block).expect("pre block installs");
    let calls = Arc::clone(&base_calls);
    let outcome = run_entry(
        &registry,
        target,
        0,
        vec![NativeValue::Ptr(0); 6],
        move |_frame| {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(())
        },
    )
    .expect("frame");
    assert_eq!(outcome.fatal, None, "void block is valid on a free target");
    assert_eq!(
        base_calls.load(Ordering::SeqCst),
        0,
        "blocked body did not run"
    );
    registry
        .uninstall(record.id, &owner)
        .expect("uninstall block");

    // Override that neither calls next nor returns a value is fatal and neutral on u32.
    let lane = ids::TRAFFIC_ENTRY_LANE_CHOICE;
    let mut override_descriptor = HookDescriptor::new(
        EngineSeam::Traffic(crate::hooks::domains::traffic::TrafficSeam::TrafficEntryLaneChoice),
        HookKind::Override,
        owner.clone(),
    );
    override_descriptor.key = Some("bad".into());
    override_descriptor.callback = Some(pre_callback(|_kind, _ctx| Ok(CallbackOutcome::Continue)));
    registry
        .install(override_descriptor)
        .expect("bad override installs");
    let outcome = run_entry(
        &registry,
        lane,
        0x4000,
        vec![
            NativeValue::U32(1),
            NativeValue::U32(2),
            NativeValue::U32(3),
        ],
        |_frame| panic!("override must not fall back to base"),
    )
    .expect("frame");
    assert_eq!(outcome.fatal, Some(HookFault::MissingReturn));
    assert_eq!(entry_return_u32(&outcome), 0, "neutral EAX return");
}

// --- Fake entry backend lifecycle -----------------------------------------------------

#[derive(Default)]
struct FakeState {
    fixed_active: BTreeSet<TargetId>,
    /// Free-entry adapters installed and verified by the loader bootstrap (one `E9` each, once).
    free_bootstrapped: BTreeSet<TargetId>,
    installed: BTreeSet<TargetId>,
    deny: BTreeSet<TargetId>,
    free_bootstraps: usize,
    installs: usize,
    uninstalls: usize,
}

#[derive(Default)]
struct FakeEntryBackend {
    state: Mutex<FakeState>,
}

impl FakeEntryBackend {
    fn activate_fixed(&self, target: TargetId) {
        self.state.lock().fixed_active.insert(target);
    }

    /// Model the loader bootstrap's single free-entry `E9` write; a repeated call is a no-op and
    /// must never happen for an already-bootstrapped target.
    fn bootstrap_free(&self, target: TargetId) {
        let mut state = self.state.lock();
        if state.free_bootstrapped.insert(target) {
            state.free_bootstraps += 1;
        }
    }

    fn deny(&self, target: TargetId) {
        self.state.lock().deny.insert(target);
    }

    fn allow(&self, target: TargetId) {
        self.state.lock().deny.remove(&target);
    }

    fn installed(&self, target: TargetId) -> bool {
        self.state.lock().installed.contains(&target)
    }

    fn free_bootstrapped(&self, target: TargetId) -> bool {
        self.state.lock().free_bootstrapped.contains(&target)
    }

    fn free_bootstraps(&self) -> usize {
        self.state.lock().free_bootstraps
    }

    fn counts(&self) -> (usize, usize) {
        let state = self.state.lock();
        (state.installs, state.uninstalls)
    }
}

impl TargetInstaller for FakeEntryBackend {
    fn install_target(&self, target: &'static TargetDescriptor) -> Result<(), String> {
        let mut state = self.state.lock();
        if state.deny.contains(&target.id) {
            return Err("injected protection refusal".into());
        }
        if FIXED_BASE_TARGETS.contains(&target.id) {
            if !state.fixed_active.contains(&target.id) {
                return Err(format!("loader-owned entry '{}' is not active", target.id));
            }
        } else if FREE_ENTRY_TARGETS.contains(&target.id) {
            if !state.free_bootstrapped.contains(&target.id) {
                return Err(format!(
                    "free-entry adapter for '{}' was not installed at loader bootstrap",
                    target.id
                ));
            }
        } else if target.id != ids::TRAFFIC_DT_UPDATE {
            return Err(format!("fake backend does not own '{}'", target.id));
        }
        state.installed.insert(target.id);
        state.installs += 1;
        Ok(())
    }

    fn uninstall_target(&self, target: &'static TargetDescriptor) -> Result<(), String> {
        let mut state = self.state.lock();
        state.installed.remove(&target.id);
        state.uninstalls += 1;
        Ok(())
    }

    fn ensure_target(&self, target: &'static TargetDescriptor) -> Result<bool, String> {
        if self.state.lock().installed.contains(&target.id) {
            Ok(false)
        } else {
            Err(format!("target '{}' is not installed", target.id))
        }
    }
}

#[test]
fn entry_lifecycle_protection_dormant_and_generation_adoption() {
    let backend = Arc::new(FakeEntryBackend::default());
    let registry = HookRegistry::with_installer(backend.clone());
    let target = ids::END_REGION_LOAD;
    let owner1 = script_owner("mod.life", 1);
    let owner2 = script_owner("mod.life", 2);

    // A fixed-base install before the loader entry is active fails closed and leaves no record.
    let dormant = pre_descriptor(owner1.clone(), "dormant", |_, _| {
        Ok(CallbackOutcome::Continue)
    });
    assert!(matches!(
        registry.install(dormant),
        Err(HookError::InstallerFailed { .. })
    ));
    assert!(registry.hooks_for_target(target).is_empty());
    assert!(!backend.installed(target));

    // Activation makes the dormant dispatcher ready; hooks may be registered before region load.
    backend.activate_fixed(target);
    let a_hits = Arc::new(AtomicUsize::new(0));
    let b_hits = Arc::new(AtomicUsize::new(0));
    let a = Arc::clone(&a_hits);
    let gen1 = registry
        .install(pre_descriptor(owner1.clone(), "k", move |_, _| {
            a.fetch_add(1, Ordering::SeqCst);
            Ok(CallbackOutcome::Continue)
        }))
        .expect("gen1 installs after activation");
    assert_eq!(backend.counts(), (1, 0), "first node armed the target");

    // A newer generation adopts the same key; only its callback runs.
    let b = Arc::clone(&b_hits);
    let gen2 = registry
        .install(pre_descriptor(owner2.clone(), "k", move |_, _| {
            b.fetch_add(1, Ordering::SeqCst);
            Ok(CallbackOutcome::Continue)
        }))
        .expect("gen2 adopts");
    assert_eq!(gen2.owner, owner2);
    assert_eq!(
        gen2.adopted_from.as_ref().map(|adopted| adopted.generation),
        Some(1)
    );
    let dispatch = || {
        run_entry(
            &registry,
            target,
            0x5000,
            vec![NativeValue::U32(1), NativeValue::U32(2)],
            |frame| frame.set_body_return(NativeValue::U32(0)),
        )
        .expect("frame")
    };
    dispatch();
    assert_eq!(a_hits.load(Ordering::SeqCst), 0);
    assert_eq!(b_hits.load(Ordering::SeqCst), 1);
    assert_eq!(
        backend.counts(),
        (1, 0),
        "adoption did not re-arm the target"
    );

    // Failed-generation handback restores the previous generation's callback without touching the site.
    assert_eq!(registry.uninstall_generation(&owner2.mod_id, 2), 1);
    assert_eq!(backend.counts(), (1, 0), "gen1 still owns the target");
    dispatch();
    assert_eq!(a_hits.load(Ordering::SeqCst), 1);
    assert_eq!(b_hits.load(Ordering::SeqCst), 1);

    // Removing the last node disarms the backend; the loader-owned adapter stays in place.
    registry
        .uninstall(gen1.id, &owner1)
        .expect("uninstall gen1");
    assert_eq!(backend.counts(), (1, 1));
    dispatch();
    assert_eq!(
        a_hits.load(Ordering::SeqCst),
        1,
        "no callback after last removal"
    );

    // Protection refusal rolls the registry back and can be retried.
    backend.deny(target);
    assert!(matches!(
        registry.install(pre_descriptor(owner1.clone(), "denied", |_, _| Ok(
            CallbackOutcome::Continue
        ))),
        Err(HookError::InstallerFailed { .. })
    ));
    assert!(registry.hooks_for_target(target).is_empty());
    assert!(!backend.installed(target));
    backend.allow(target);
    let retried = registry
        .install(pre_descriptor(owner1.clone(), "retry", |_, _| {
            Ok(CallbackOutcome::Continue)
        }))
        .expect("retry installs");
    assert!(backend.installed(target));
    registry
        .uninstall(retried.id, &owner1)
        .expect("cleanup retry");
}

#[test]
fn free_entry_lifecycle_requires_bootstrap_and_keeps_adapter_dormant_on_uninstall() {
    let backend = Arc::new(FakeEntryBackend::default());
    let registry = HookRegistry::with_installer(backend.clone());
    let target = ids::UPDATE_PHYSICS_MAP;
    let owner = script_owner("mod.free.life", 1);
    let descriptor = |key: &str| {
        let mut descriptor = HookDescriptor::new(
            EngineSeam::Region(crate::hooks::domains::region::RegionSeam::UpdatePhysicsMap),
            HookKind::Override,
            owner.clone(),
        );
        descriptor.key = Some(key.to_owned());
        descriptor.callback = Some(pre_callback(|_, ctx| {
            ctx.next()?;
            Ok(CallbackOutcome::Continue)
        }));
        descriptor
    };

    assert!(matches!(
        registry.install(descriptor("override")),
        Err(HookError::InstallerFailed { .. })
    ));
    // Runtime install must not patch code: only the loader bootstrap can make the adapter ready.
    assert!(!backend.free_bootstrapped(target));
    backend.bootstrap_free(target);
    assert_eq!(backend.free_bootstraps(), 1);
    let record = registry
        .install(descriptor("override"))
        .expect("installs when ready");
    assert!(backend.installed(target));
    registry.uninstall(record.id, &owner).expect("uninstall");
    assert!(!backend.installed(target));
    assert!(
        backend.free_bootstrapped(target),
        "uninstall disarms the target but leaves the loader-bootstrap adapter dormant"
    );
    assert_eq!(
        backend.free_bootstraps(),
        1,
        "uninstall never restores code bytes"
    );
    assert_eq!(backend.counts(), (1, 1));
    let again = registry.install(descriptor("override")).expect("reinstall");
    assert!(backend.installed(target));
    assert_eq!(
        backend.free_bootstraps(),
        1,
        "reinstall reuses the bootstrap adapter"
    );
    registry.uninstall(again.id, &owner).expect("cleanup");
    assert_eq!(backend.free_bootstraps(), 1);
    assert_eq!(backend.counts(), (2, 2));
}

#[test]
fn concurrent_entry_dispatch_and_snapshot_swap_are_safe() {
    let backend = Arc::new(FakeEntryBackend::default());
    backend.activate_fixed(ids::END_REGION_LOAD);
    let registry = Arc::new(HookRegistry::with_installer(backend));
    let owner = script_owner("mod.concurrent", 1);
    let target = ids::END_REGION_LOAD;
    let base_calls = Arc::new(AtomicUsize::new(0));
    let pre_hits = Arc::new(AtomicUsize::new(0));

    let pre = pre_callback({
        let pre_hits = Arc::clone(&pre_hits);
        move |_, _| {
            pre_hits.fetch_add(1, Ordering::Relaxed);
            Ok(CallbackOutcome::Continue)
        }
    });
    let mut descriptor = HookDescriptor::new(
        EngineSeam::Region(crate::hooks::domains::region::RegionSeam::EndRegionLoad),
        HookKind::Pre,
        owner.clone(),
    );
    descriptor.key = Some("pre".into());
    descriptor.callback = Some(pre);
    registry.install(descriptor).expect("pre installs");

    let threads = 4usize;
    let iterations = 200usize;
    let barrier = Arc::new(std::sync::Barrier::new(threads + 1));
    let mut handles = Vec::new();
    for _ in 0..threads {
        let registry = Arc::clone(&registry);
        let base_calls = Arc::clone(&base_calls);
        let barrier = Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || {
            barrier.wait();
            for _ in 0..iterations {
                let calls = Arc::clone(&base_calls);
                let outcome = run_entry(
                    &registry,
                    target,
                    0x6000,
                    vec![NativeValue::U32(1), NativeValue::U32(2)],
                    move |frame| {
                        calls.fetch_add(1, Ordering::SeqCst);
                        frame.set_body_return(NativeValue::U32(0))
                    },
                )
                .expect("frame");
                assert!(outcome.fatal.is_none());
            }
        }));
    }

    barrier.wait();
    for round in 0..40 {
        let mut post = HookDescriptor::new(
            EngineSeam::Region(crate::hooks::domains::region::RegionSeam::EndRegionLoad),
            HookKind::Post,
            owner.clone(),
        );
        post.key = Some(format!("post-{round}"));
        post.callback = Some(pre_callback(|_, _| Ok(CallbackOutcome::Continue)));
        let record = registry.install(post).expect("post installs");
        // Let readers overlap the publication before removing it again.
        std::thread::yield_now();
        registry
            .uninstall(record.id, &owner)
            .expect("post uninstalls");
    }
    for handle in handles {
        handle.join().expect("reader thread");
    }
    assert_eq!(
        base_calls.load(Ordering::SeqCst),
        threads * iterations,
        "every dispatch ran the base exactly once"
    );
    assert_eq!(pre_hits.load(Ordering::SeqCst), threads * iterations);
}

#[test]
fn concurrent_free_entry_dispatch_keeps_base_across_dormant_cycles() {
    let backend = Arc::new(FakeEntryBackend::default());
    let target = ids::UPDATE_PHYSICS_MAP;
    backend.bootstrap_free(target);
    let registry = Arc::new(HookRegistry::with_installer(backend.clone()));
    let owner = script_owner("mod.free.concurrent", 1);
    let base_calls = Arc::new(AtomicUsize::new(0));
    let pre_hits = Arc::new(AtomicUsize::new(0));

    let threads = 4usize;
    let iterations = 200usize;
    let barrier = Arc::new(std::sync::Barrier::new(threads + 1));
    let start = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut handles = Vec::new();
    for _ in 0..threads {
        let registry = Arc::clone(&registry);
        let base_calls = Arc::clone(&base_calls);
        let barrier = Arc::clone(&barrier);
        let start = Arc::clone(&start);
        handles.push(std::thread::spawn(move || {
            barrier.wait();
            // Hold readers until the first pre hook is published so the overlap assertion below is
            // deterministic instead of depending on thread scheduling.
            while !start.load(Ordering::Acquire) {
                std::thread::yield_now();
            }
            for _ in 0..iterations {
                let calls = Arc::clone(&base_calls);
                let outcome = run_entry(
                    &registry,
                    target,
                    0,
                    vec![NativeValue::Ptr(0); 6],
                    move |_| {
                        calls.fetch_add(1, Ordering::SeqCst);
                        Ok(())
                    },
                )
                .expect("frame");
                assert!(outcome.fatal.is_none());
            }
        }));
    }

    barrier.wait();
    for round in 0..40 {
        let observed_hits = Arc::clone(&pre_hits);
        let mut pre = HookDescriptor::new(
            EngineSeam::Region(crate::hooks::domains::region::RegionSeam::UpdatePhysicsMap),
            HookKind::Pre,
            owner.clone(),
        );
        pre.key = Some(format!("pre-{round}"));
        pre.callback = Some(pre_callback(move |_, _| {
            observed_hits.fetch_add(1, Ordering::Relaxed);
            Ok(CallbackOutcome::Continue)
        }));
        let record = registry.install(pre).expect("pre installs");
        if round == 0 {
            start.store(true, Ordering::Release);
            // Wait for one reader to observe the published pre hook before cycling dormant.
            while pre_hits.load(Ordering::Acquire) == 0
                && base_calls.load(Ordering::Acquire) < threads * iterations
            {
                std::thread::yield_now();
            }
        }
        // Let readers overlap the publication before disarming it again.
        std::thread::yield_now();
        registry
            .uninstall(record.id, &owner)
            .expect("pre uninstalls");
    }
    for handle in handles {
        handle.join().expect("reader thread");
    }
    assert_eq!(
        base_calls.load(Ordering::SeqCst),
        threads * iterations,
        "every dispatch ran the base exactly once"
    );
    assert!(pre_hits.load(Ordering::SeqCst) > 0);
    assert_eq!(
        backend.free_bootstraps(),
        1,
        "install/uninstall cycles never re-patch or re-bootstrap the free entry"
    );
    assert!(backend.free_bootstrapped(target));
}

// --- E9 ownership codec ---------------------------------------------------------------

#[test]
fn e9_target_codec_rejects_foreign_and_overflowing_sites() {
    let encoded = encode_e9_target(0x0040_1000, 0x2000_0000).expect("encodes");
    assert_eq!(decode_e9_target(0x0040_1000, &encoded), Some(0x2000_0000));
    let backwards = encode_e9_target(0x2000_0000, 0x0040_1000).expect("encodes");
    assert_eq!(decode_e9_target(0x2000_0000, &backwards), Some(0x0040_1000));
    assert_eq!(decode_e9_target(0x0040_1000, &[0x90, 0, 0, 0, 0]), None);
    assert!(encode_e9_target(0, 0xFFFF_FFFF).is_none());
}

#[test]
fn free_entry_site_ownership_verification_rejects_foreign_and_reverted_e9() {
    let site = 0x007E_C1B0;
    let adapter = 0x2000_0000;
    let ours = encode_e9_target(site, adapter).expect("encodes our adapter");
    crate::hooks::detour::verify_entry_jump(site, &ours, adapter).expect("ours is accepted");

    let foreign = encode_e9_target(site, 0x2000_4000).expect("encodes foreign target");
    assert!(
        crate::hooks::detour::verify_entry_jump(site, &foreign, adapter)
            .expect_err("foreign E9 must fail closed")
            .contains("targets 0x20004000")
    );
    let reverted = [0x83, 0xEC, 0x30, 0x53, 0x55];
    assert!(
        crate::hooks::detour::verify_entry_jump(site, &reverted, adapter)
            .expect_err("reverted site must fail closed")
            .contains("no longer starts with a valid E9")
    );
}

#[test]
fn entry_return_helpers_fail_closed_on_fault_and_non_finite() {
    use crate::hooks::domains::clock::ClockSeam;

    let registry = HookRegistry::without_installer();
    let target = ids::CLOCK_SIMCITY_TIME_CALLBACK;
    let owner = script_owner("mod.return", 1);
    let mut broken = HookDescriptor::new(
        EngineSeam::Clock(ClockSeam::ClockSimCityTimeCallback),
        HookKind::Override,
        owner.clone(),
    );
    broken.key = Some("broken".into());
    broken.callback = Some(pre_callback(|_, _| {
        Err(HookFault::Callback("clock override fault".into()))
    }));
    // A callback closure typed as a regular hook callback rather than an entry callback.
    broken.callback = Some(Arc::new(FnHookCallback::new(
        |_kind: HookKind, _ctx: &mut crate::hooks::chain::HookContext| {
            Err(HookFault::Callback("clock override fault".into()))
        },
    )));
    let record = registry.install(broken).expect("override installs");
    let outcome = run_entry(&registry, target, 0, Vec::new(), |frame| {
        frame.set_body_return(NativeValue::F64(123.0))
    })
    .expect("clock frame");
    assert!(outcome.fatal.is_some(), "override fault is fatal");
    assert_eq!(
        entry_return_f64(&outcome),
        0.0,
        "faulted f64 entry is neutral zero"
    );
    assert_eq!(
        entry_return_u32(&outcome),
        0,
        "faulted u32 entry is neutral zero"
    );
    registry
        .uninstall(record.id, &owner)
        .expect("remove broken override");

    let mut nan_post = HookDescriptor::new(
        EngineSeam::Clock(ClockSeam::ClockSimCityTimeCallback),
        HookKind::Post,
        owner.clone(),
    );
    nan_post.key = Some("nan".into());
    nan_post.callback = Some(Arc::new(FnHookCallback::new(
        |_kind: HookKind, ctx: &mut crate::hooks::chain::HookContext| {
            ctx.set_return(NativeValue::F64(f64::NAN))?;
            Ok(CallbackOutcome::Continue)
        },
    )));
    let record = registry.install(nan_post).expect("post installs");
    let outcome = run_entry(&registry, target, 0, Vec::new(), |frame| {
        frame.set_body_return(NativeValue::F64(1.0))
    })
    .expect("clock frame");
    assert!(outcome.fatal.is_none(), "post NaN is not a fatal fault");
    assert_eq!(
        entry_return_f64(&outcome),
        0.0,
        "non-finite f64 entry fails closed"
    );
    registry
        .uninstall(record.id, &owner)
        .expect("remove nan post");
}

#[test]
fn run_entry_fn_runs_borrowed_arg_frame_and_function_pointer_base() {
    fn sum_base(frame: &mut HookFrame) -> Result<(), HookFault> {
        let NativeValue::U32(a) = frame.arg(0)? else {
            return Err(HookFault::InvalidArgument("arg0".into()));
        };
        let NativeValue::U32(b) = frame.arg(1)? else {
            return Err(HookFault::InvalidArgument("arg1".into()));
        };
        frame.set_body_return(NativeValue::U32(a + b))
    }

    let registry = HookRegistry::without_installer();
    let target = ids::END_REGION_LOAD;
    let args = [NativeValue::U32(20), NativeValue::U32(22)];
    let no_mods = run_entry_fn(&registry, target, 0x1000, &args, sum_base).expect("frame");
    assert!(no_mods.fatal.is_none());
    assert_eq!(entry_return_u32(&no_mods), 42);

    let owner = script_owner("mod.entry_fn", 1);
    let record = registry
        .install(pre_descriptor(owner.clone(), "pre", |_kind, _ctx| {
            Ok(CallbackOutcome::Continue)
        }))
        .expect("pre installs");
    let mut post = HookDescriptor::new(
        EngineSeam::Region(crate::hooks::domains::region::RegionSeam::EndRegionLoad),
        HookKind::Post,
        owner.clone(),
    );
    post.key = Some("post".into());
    post.callback = Some(pre_callback(|_kind, ctx| {
        let current = ctx.get_return();
        assert_eq!(current, Some(NativeValue::U32(42)));
        ctx.set_return(NativeValue::U32(43))?;
        Ok(CallbackOutcome::Continue)
    }));
    let post_record = registry.install(post).expect("post installs");
    let outcome = run_entry_fn(&registry, target, 0x1000, &args, sum_base).expect("frame");
    assert!(outcome.fatal.is_none());
    assert_eq!(entry_return_u32(&outcome), 43);
    registry.uninstall(post_record.id, &owner).expect("post");
    registry.uninstall(record.id, &owner).expect("pre");

    // Argument count mismatch still fails closed before dispatch.
    assert!(matches!(
        run_entry_fn(&registry, target, 0x1000, &[NativeValue::U32(1)], sum_base),
        Err(HookFault::InvalidArgument(_))
    ));
    // After uninstall the function-pointer base runs directly again.
    let after = run_entry_fn(&registry, target, 0x1000, &args, sum_base).expect("frame");
    assert_eq!(entry_return_u32(&after), 42);
}

/// Release-profile microbenchmark for the typed x86-adapter dispatch path (`run_entry_fn`).
///
/// The shipped 32-bit adapters call this function-pointer base path, which uses the pooled
/// invocation and does not allocate a closure base `Arc`. Allocations are counted by the
/// integration benchmark `tests/perf_hotpaths.rs`; this measures entry latency.
///
/// Run with `cargo test --release -p simoder-d3d9 --lib --offline -- --ignored --nocapture
/// typed_adapter_dispatch`.
#[test]
#[ignore = "microbenchmark; run with --ignored --nocapture"]
fn typed_adapter_dispatch_latency_microbenchmark() {
    fn sum_base(frame: &mut HookFrame) -> Result<(), HookFault> {
        let NativeValue::U32(a) = frame.arg(0)? else {
            return Err(HookFault::InvalidArgument("arg0".into()));
        };
        let NativeValue::U32(b) = frame.arg(1)? else {
            return Err(HookFault::InvalidArgument("arg1".into()));
        };
        frame.set_body_return(NativeValue::U32(a + b))
    }

    const ITERATIONS: u32 = 200_000;
    let target = ids::END_REGION_LOAD;
    let args = [NativeValue::U32(20), NativeValue::U32(22)];

    let measure = |registry: &HookRegistry, expected: u32| -> f64 {
        for _ in 0..2_000 {
            let outcome = run_entry_fn(registry, target, 0x1000, &args, sum_base).expect("warmup");
            assert!(outcome.fatal.is_none());
        }
        let start = std::time::Instant::now();
        for _ in 0..ITERATIONS {
            let outcome =
                std::hint::black_box(run_entry_fn(registry, target, 0x1000, &args, sum_base))
                    .expect("frame");
            assert!(outcome.fatal.is_none());
            assert_eq!(entry_return_u32(&outcome), expected);
        }
        start.elapsed().as_nanos() as f64 / f64::from(ITERATIONS)
    };

    let registry = HookRegistry::without_installer();
    let no_mods_ns = measure(&registry, 42);
    println!("typed_adapter no_mods: ns/call={no_mods_ns:.1}");

    let owner = script_owner("mod.typed_bench", 1);
    let post_descriptor = |owner: &HookOwner| {
        let mut post = HookDescriptor::new(
            EngineSeam::Region(crate::hooks::domains::region::RegionSeam::EndRegionLoad),
            HookKind::Post,
            owner.clone(),
        );
        post.key = Some("post".into());
        post.callback = Some(pre_callback(|_kind, ctx| {
            let current = ctx.get_return();
            assert_eq!(current, Some(NativeValue::U32(42)));
            ctx.set_return(NativeValue::U32(43))?;
            Ok(CallbackOutcome::Continue)
        }));
        post
    };

    let registry = HookRegistry::without_installer();
    registry
        .install(post_descriptor(&owner))
        .expect("post installs");
    let post_only_ns = measure(&registry, 43);
    println!("typed_adapter post_only: ns/call={post_only_ns:.1}");

    let registry = HookRegistry::without_installer();
    registry
        .install(pre_descriptor(owner.clone(), "pre", |_kind, _ctx| {
            Ok(CallbackOutcome::Continue)
        }))
        .expect("pre installs");
    registry
        .install(post_descriptor(&owner))
        .expect("post installs");
    let pre_and_post_ns = measure(&registry, 43);
    println!("typed_adapter pre_and_post: ns/call={pre_and_post_ns:.1}");
}
