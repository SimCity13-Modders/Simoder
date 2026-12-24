//! Integration-level hook registry contract tests on the host target: multi-owner targets,
//! deterministic ordering, generation handover, fixed-base refusal, target catalogue metadata and
//! owner validation, using the public hook API and a recording native backend double.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use parking_lot::Mutex;
use simoder_d3d9::hooks::{
    CallbackOutcome, ClockSeam, EngineSeam, FnHookCallback, HookCallback, HookContext,
    HookDescriptor, HookError, HookFrame, HookId, HookKind, HookObserver, HookOwner, HookRecord,
    HookRegistry, HookState, NativeValue, OwnerOrigin, PATCHED_SEAMS, RegionSeam, ReturnSpec,
    TargetAvailability, TargetDescriptor, TargetInstaller, ValueType, hookable_target_ids,
    target_descriptor, targets,
};
use strum::VariantArray;

#[derive(Default)]
struct Recorder {
    installs: Mutex<Vec<simoder_d3d9::hooks::TargetId>>,
    uninstalls: Mutex<Vec<simoder_d3d9::hooks::TargetId>>,
    fail_install: bool,
    fail_uninstall: bool,
}

impl TargetInstaller for Recorder {
    fn install_target(&self, target: &'static TargetDescriptor) -> Result<(), String> {
        if self.fail_install {
            return Err("recorder refused install".into());
        }
        self.installs.lock().push(target.id);
        Ok(())
    }

    fn uninstall_target(&self, target: &'static TargetDescriptor) -> Result<(), String> {
        if self.fail_uninstall {
            return Err("recorder refused uninstall".into());
        }
        self.uninstalls.lock().push(target.id);
        Ok(())
    }

    fn ensure_target(&self, _target: &'static TargetDescriptor) -> Result<bool, String> {
        Ok(false)
    }
}

#[derive(Default)]
struct Events {
    installed: Mutex<Vec<HookId>>,
    uninstalled: Mutex<Vec<HookId>>,
    restored: Mutex<Vec<HookId>>,
    refused: Mutex<Vec<String>>,
}

impl HookObserver for Events {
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
}

fn owner(mod_id: &str, generation: u64) -> HookOwner {
    HookOwner::new(mod_id, generation).expect("owner")
}

fn post<F>(f: F) -> Arc<dyn HookCallback>
where
    F: Fn(&mut HookContext) -> Result<CallbackOutcome, simoder_d3d9::hooks::HookFault>
        + Send
        + Sync
        + 'static,
{
    Arc::new(FnHookCallback::new(
        move |kind: HookKind, ctx: &mut HookContext| {
            assert_eq!(kind, HookKind::Post);
            f(ctx)
        },
    ))
}

fn pre<F>(f: F) -> Arc<dyn HookCallback>
where
    F: Fn(&mut HookContext) -> Result<CallbackOutcome, simoder_d3d9::hooks::HookFault>
        + Send
        + Sync
        + 'static,
{
    Arc::new(FnHookCallback::new(
        move |kind: HookKind, ctx: &mut HookContext| {
            assert_eq!(kind, HookKind::Pre);
            f(ctx)
        },
    ))
}

fn install(
    registry: &HookRegistry,
    owner: &HookOwner,
    target: &'static TargetDescriptor,
    kind: HookKind,
    key: &str,
    priority: i32,
    callback: Arc<dyn HookCallback>,
) -> Result<HookRecord, HookError> {
    registry.install(
        HookDescriptor::new(target.seam, kind, owner.clone())
            .with_key(key)
            .with_priority(priority)
            .with_callback(callback),
    )
}

fn traffic_frame() -> HookFrame {
    let target = target_descriptor(targets::ids::TRAFFIC_ENTRY_LANE_CHOICE).expect("target");
    HookFrame::new(
        target,
        0,
        vec![
            NativeValue::U32(1),
            NativeValue::U32(2),
            NativeValue::U32(3),
        ],
    )
    .expect("frame")
}

#[test]
fn multiple_owners_chain_on_the_same_seam_without_conflict() {
    let backend = Arc::new(Recorder::default());
    let events = Arc::new(Events::default());
    let registry = HookRegistry::new(
        Some(backend.clone() as Arc<dyn TargetInstaller>),
        Some(events.clone()),
    );
    let target = target_descriptor(targets::ids::TRAFFIC_ENTRY_LANE_CHOICE).expect("target");
    let hits = Arc::new(AtomicUsize::new(0));
    let mut records = Vec::new();
    for (mod_id, priority, value) in [("mods.a", 0i32, 3u32), ("mods.b", 10, 7)] {
        let hits = Arc::clone(&hits);
        records.push(
            install(
                &registry,
                &owner(mod_id, 1),
                target,
                HookKind::Post,
                "post",
                priority,
                post(move |ctx| {
                    hits.fetch_add(1, Ordering::AcqRel);
                    ctx.set_return(NativeValue::U32(value))?;
                    Ok(CallbackOutcome::Continue)
                }),
            )
            .expect("install"),
        );
    }
    assert_eq!(records.len(), 2);
    assert_eq!(*backend.installs.lock(), vec![target.id]);
    assert_eq!(registry.len(), 2);

    let outcome = registry.dispatch_with(target.id, traffic_frame(), |frame: &mut HookFrame| {
        frame.set_body_return(NativeValue::U32(1))
    });
    assert!(outcome.fatal.is_none());
    assert_eq!(outcome.frame.get_return(), Some(NativeValue::U32(7)));
    assert_eq!(hits.load(Ordering::Acquire), 2);

    let first = records.remove(0);
    registry
        .uninstall(first.id, &owner("mods.a", 1))
        .expect("remove a");
    assert!(
        backend.uninstalls.lock().is_empty(),
        "target still has mods.b"
    );
    let outcome = registry.dispatch_with(target.id, traffic_frame(), |frame: &mut HookFrame| {
        frame.set_body_return(NativeValue::U32(1))
    });
    assert_eq!(outcome.frame.get_return(), Some(NativeValue::U32(7)));
    registry
        .uninstall(records.remove(0).id, &owner("mods.b", 1))
        .expect("remove b");
    assert_eq!(*backend.uninstalls.lock(), vec![target.id]);
}

#[test]
fn more_than_eight_hooks_per_owner_are_accepted_without_a_cap() {
    let registry = HookRegistry::without_installer();
    let target = target_descriptor(targets::ids::TRAFFIC_ENTRY_LANE_CHOICE).expect("target");
    let owner = owner("mods.many", 1);
    let calls = Arc::new(AtomicUsize::new(0));
    for index in 0..64u32 {
        let calls = Arc::clone(&calls);
        install(
            &registry,
            &owner,
            target,
            HookKind::Pre,
            &format!("pre{index}"),
            index as i32,
            pre(move |_ctx| {
                calls.fetch_add(1, Ordering::AcqRel);
                Ok(CallbackOutcome::Continue)
            }),
        )
        .expect("no per-owner cap");
    }
    assert_eq!(registry.len(), 64);
    let outcome = registry.dispatch_with(target.id, traffic_frame(), |frame: &mut HookFrame| {
        frame.set_body_return(NativeValue::U32(1))
    });
    assert!(outcome.fatal.is_none());
    assert_eq!(calls.load(Ordering::Acquire), 64);
}

#[test]
fn generation_takeover_hands_back_adopted_records() {
    let registry = HookRegistry::without_installer();
    let target = target_descriptor(targets::ids::TRAFFIC_ENTRY_LANE_CHOICE).expect("target");
    let mod_id = "mods.reload";
    let first = install(
        &registry,
        &owner(mod_id, 1),
        target,
        HookKind::Post,
        "post",
        0,
        post(|ctx| {
            ctx.set_return(NativeValue::U32(10))?;
            Ok(CallbackOutcome::Continue)
        }),
    )
    .expect("gen1");
    let second = install(
        &registry,
        &owner(mod_id, 2),
        target,
        HookKind::Post,
        "post",
        0,
        post(|ctx| {
            ctx.set_return(NativeValue::U32(20))?;
            Ok(CallbackOutcome::Continue)
        }),
    )
    .expect("gen2 takeover");
    assert_eq!(second.id, first.id);
    assert_eq!(second.owner.generation, 2);
    assert!(matches!(
        install(
            &registry,
            &owner(mod_id, 1),
            target,
            HookKind::Post,
            "other",
            0,
            post(|_ctx| Ok(CallbackOutcome::Continue)),
        ),
        Err(HookError::StaleGeneration { .. })
    ));
    assert_eq!(registry.uninstall_generation(mod_id, 2), 1);
    let restored = registry.get(first.id).expect("restored");
    assert_eq!(restored.owner.generation, 1);
    assert_eq!(registry.uninstall_generation(mod_id, 1), 1);
    assert!(registry.is_empty());
}

#[test]
fn fixed_loader_base_refuses_override_but_accepts_pre_and_post() {
    let registry = HookRegistry::with_installer(Arc::new(Recorder::default()));
    let init = target_descriptor(targets::ids::ZONING_GRID_INIT).expect("target");
    let owner = owner("mods.a", 1);
    let err = install(
        &registry,
        &owner,
        init,
        HookKind::Override,
        "override",
        0,
        post(|_ctx| Ok(CallbackOutcome::Continue)),
    )
    .expect_err("fixed base refuses override");
    assert!(matches!(err, HookError::BaseSeamFixed { .. }), "{err}");
    assert!(err.to_string().contains("not supported"));
    install(
        &registry,
        &owner,
        init,
        HookKind::Pre,
        "pre",
        0,
        pre(|_ctx| Ok(CallbackOutcome::Continue)),
    )
    .expect("pre on fixed base");
    install(
        &registry,
        &owner,
        init,
        HookKind::Post,
        "post",
        0,
        post(|_ctx| Ok(CallbackOutcome::Continue)),
    )
    .expect("post on fixed base");
    // The free entry seam UpdatePhysicsMap accepts override.
    let update = target_descriptor(targets::ids::UPDATE_PHYSICS_MAP).expect("target");
    let record = install(
        &registry,
        &owner,
        update,
        HookKind::Override,
        "override",
        0,
        post(|_ctx| Ok(CallbackOutcome::Continue)),
    )
    .expect("free override");
    assert_eq!(record.state, HookState::Installed);
}

#[test]
fn target_catalogue_exposes_verified_abi_and_loader_only_anchors() {
    for descriptor in simoder_d3d9::hooks::targets::TARGETS {
        assert_eq!(
            descriptor.signature.validate(),
            Ok(()),
            "{} signature",
            descriptor.id
        );
    }
    let send = target_descriptor(targets::ids::SEND_REGION_LOAD_RESULT).expect("send target");
    assert_eq!(send.signature.convention.name(), "stdcall");
    assert_eq!(send.signature.stack_pop, 4);
    assert_eq!(send.signature.ret, ReturnSpec::Eax(ValueType::U32));
    let end = target_descriptor(targets::ids::END_REGION_LOAD).expect("end target");
    assert_eq!(end.signature.convention.name(), "thiscall");
    assert_eq!(end.signature.stack_pop, 8);
    assert_eq!(end.signature.ret, ReturnSpec::Eax(ValueType::U32));
    let dt = target_descriptor(targets::ids::TRAFFIC_DT_UPDATE).expect("dt target");
    assert_eq!(
        dt.install_kind,
        simoder_d3d9::hooks::InstallKind::VtableSlot
    );
    assert_eq!(dt.signature.args.len(), 1);
    let entry = target_descriptor(targets::ids::TRAFFIC_ENTRY_LANE_CHOICE).expect("entry target");
    assert_eq!(entry.signature.stack_pop, 12);
    assert!(entry.signature.args.iter().all(|arg| arg.re_pending));
    assert!(ClockSeam::ClockEaWebKitCurrentTime.is_procedure_entry());
    assert!(ClockSeam::ClockSimCityTimeCallback.is_procedure_entry());
    assert!(!ClockSeam::ClockEaWebKitLastTime.is_procedure_entry());
    assert!(matches!(
        RegionSeam::SendRegionLoadResult.abi(),
        simoder_d3d9::hooks::SeamAbi::StdcallEax { stack_args: 4 }
    ));
    assert!(matches!(
        RegionSeam::EndRegionLoad.abi(),
        simoder_d3d9::hooks::SeamAbi::ThiscallEax { stack_args: 8 }
    ));
    let anchor = target_descriptor(targets::ids::TERRAIN_MAX_SCALE_SETTER).expect("anchor");
    assert_eq!(anchor.availability, TargetAvailability::LoaderOnly);
    assert!(!hookable_target_ids().contains(&targets::ids::TERRAIN_MAX_SCALE_SETTER));
    assert!(hookable_target_ids().contains(&targets::ids::UPDATE_PHYSICS_MAP));
    assert_eq!(PATCHED_SEAMS.len(), 44, "installed bootstrap batch");
}

#[test]
fn every_hookable_seam_starts_a_procedure_body() {
    let mut hookable = 0;
    for seam in RegionSeam::VARIANTS.iter().copied() {
        let (rva, prefix) = seam.retail_spec();
        assert!(rva != 0, "{seam} has no RVA");
        if !seam.is_procedure_entry() {
            continue;
        }
        hookable += 1;
        assert!(prefix.len() >= 5, "{seam} prefix is too short");
        assert!(
            !matches!(prefix[0], 0xE8 | 0xE9),
            "{seam} starts a call/jump, not a body"
        );
    }
    assert!(hookable > 0);
    assert!(!RegionSeam::CreatePixelShaderCache.is_procedure_entry());
    assert!(!RegionSeam::CreateVertexShaderCache.is_procedure_entry());
    assert!(!RegionSeam::ZoningGameInitCall.is_procedure_entry());
}

#[test]
fn owner_identity_is_validated_and_origin_is_explicit() {
    assert!(matches!(
        HookOwner::new("", 1),
        Err(HookError::InvalidOwner(_))
    ));
    assert!(matches!(
        HookOwner::new("   ", 1),
        Err(HookError::InvalidOwner(_))
    ));
    assert!(matches!(
        HookOwner::new("probe.mod", 0),
        Err(HookError::InvalidOwner(_))
    ));
    let native = HookOwner::with_origin("probe.mod", 2, OwnerOrigin::Native).expect("native");
    assert_eq!(native.origin, OwnerOrigin::Native);
    assert!(!native.is_loader());
    let loader = HookOwner::with_origin("__base", 1, OwnerOrigin::Loader).expect("loader");
    assert!(loader.is_loader());
    let target = target_descriptor(targets::ids::UPDATE_PHYSICS_MAP).expect("target");
    let registry = HookRegistry::without_installer();
    let err = install(
        &registry,
        &HookOwner::with_origin("__base", 1, OwnerOrigin::Script).expect("owner"),
        target,
        HookKind::Pre,
        "pre",
        0,
        pre(|_ctx| Ok(CallbackOutcome::Continue)),
    )
    .expect_err("reserved owner");
    assert!(matches!(err, HookError::ReservedOwner { .. }));
    let _ = EngineSeam::Region(RegionSeam::UpdatePhysicsMap);
}
