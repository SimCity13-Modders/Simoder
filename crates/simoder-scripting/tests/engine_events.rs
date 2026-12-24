//! Integration tests for the host-owned engine-event subscription API and verified catalog:
//! deterministic multi-subscriber fanout, mod-reload cleanup, and fail-closed unsupported-build /
//! indeterminate-vs-determinate progress behavior.

mod common;

use std::sync::{Arc, Mutex};

use simoder_scripting::engine_catalog::{
    CatalogLookupError, EngineEventCatalog, NativeHookTarget, ProgressCapability,
    RETAIL_SIMCITY_EXE_SHA256,
};
use simoder_scripting::engine_events::{
    DeferredEngineEvents, EngineEventId, EngineEventPayload, LoadingProgress, LoadingStage,
    ResourceOverlayOperation,
};
use simoder_scripting::{HookChain, PropHostAccess, ScriptError, ScriptScheduler, VmGeneration};

use common::{RecordingTickSink, js_def, luau_def, mod_id};

#[test]
fn quickjs_uses_shared_deferred_events_and_retires_old_generations() {
    use simoder_scripting::SimulationClockSample;
    use std::time::Instant;

    let scheduler = ScriptScheduler::new(simoder_scripting::FaultPolicy::Regular);
    scheduler.set_engine_event_support(|id| id == EngineEventId::LoadingProgress);
    let source = r#"
        let token;
        const expect = (condition) => { if (!condition) throw Error("engine API contract"); };
        function onEnable() {
            expect(simoder.engine.version === 1 && Object.isFrozen(simoder.engine));
            expect(simoder.engine.events().join() === "engine.loading.progress");
            let unavailable = false;
            try { simoder.engine.subscribe("engine.game.loaded", () => {}); }
            catch (_) { unavailable = true; }
            expect(unavailable);
            simoder.engine.subscribe("engine.loading.progress", () => { throw Error("listener failed"); });
            token = simoder.engine.subscribe("engine.loading.progress", (event) => {
                simoder.log(event.event + ":" + event.progress.completed + "/" + event.progress.total);
                expect(simoder.engine.unsubscribe(token));
                expect(!simoder.engine.unsubscribe(token));
                return () => {}; // Observer return values are ignored.
            });
        }
        module.exports = { onEnable };
    "#;
    let definition = js_def("test.engine", source, vec![]);
    let first = scheduler
        .stage_script(&definition, PropHostAccess::Detached)
        .unwrap();
    scheduler.commit_staged(&first).unwrap();
    let progress = EngineEventPayload::loading_progress(LoadingProgress::Determinate {
        completed: 2,
        total: 3,
    });
    scheduler.publish_engine_event(&progress);

    let replacement = scheduler
        .stage_script(&definition, PropHostAccess::Detached)
        .unwrap();
    scheduler.commit_staged(&replacement).unwrap();
    let mut sink = RecordingTickSink::new();
    scheduler.tick_cycle(Instant::now(), SimulationClockSample::NoCity, &mut sink);
    assert!(
        sink.logs.is_empty(),
        "retired VM's queued event cannot enter a fresh generation"
    );

    scheduler.publish_engine_event(&progress);
    for _ in 0..3 {
        let report = scheduler.tick_cycle(Instant::now(), SimulationClockSample::NoCity, &mut sink);
        assert!(report.faulted_mods.is_empty());
    }
    assert_eq!(sink.logs.len(), 2);
    assert!(sink.logs[0].1.contains("listener failed"));
    assert_eq!(sink.logs[1].1, "loading-progress:2/3");

    scheduler.publish_engine_event(&progress);
    for _ in 0..3 {
        scheduler.tick_cycle(Instant::now(), SimulationClockSample::NoCity, &mut sink);
    }
    assert_eq!(sink.logs.len(), 3);
    assert!(sink.logs[2].1.contains("listener failed"));
}

#[test]
fn deferred_delivery_keeps_registration_order_and_drops_retired_subscribers() {
    let mut queue = DeferredEngineEvents::default();
    let retired = queue
        .subscribe_script("first", EngineEventId::GameLoaded, "old")
        .unwrap();
    let kept = queue
        .subscribe_script("second", EngineEventId::GameLoaded, "kept")
        .unwrap();

    assert!(queue.enqueue(EngineEventPayload::GameLoaded));
    assert!(!queue.unsubscribe_script(&"second", retired));
    assert!(!queue.unsubscribe_script(&"second", kept ^ (1 << 32)));
    queue.retain(|owner| *owner != "first");
    let fresh = queue
        .subscribe_script("first", EngineEventId::GameLoaded, "new")
        .unwrap();
    assert_ne!(retired, fresh);

    let delivery = queue.next_delivery().unwrap();
    assert_eq!(delivery.callback, "kept");
    assert!(queue.next_delivery().is_none());
    assert!(queue.enqueue(EngineEventPayload::GameLoaded));
    assert_eq!(queue.next_delivery().unwrap().callback, "kept");
    assert_eq!(queue.next_delivery().unwrap().callback, "new");
    assert!(queue.next_delivery().is_none());
}

#[test]
fn city_decoder_candidate_requires_the_build_code_and_virtual_slot() {
    let target = NativeHookTarget::DecodeCityStream;
    let name = "\"engine.city.decode-stream\"";
    assert_eq!(serde_json::to_string(&target).unwrap(), name);
    assert_eq!(
        serde_json::from_str::<NativeHookTarget>(name).unwrap(),
        target
    );
    let text = [
        0x83, 0xEC, 0x4C, 0x53, 0x56, 0x8B, 0x74, 0x24, 0x58, 0x8B, 0x06, 0x8B, 0x50, 0x24,
    ];
    let rdata = 0x005F_2030u32.to_le_bytes();
    let view = simoder_core::LoadedModuleView {
        image_base: 0x0040_0000,
        text_rva: 0x001F_2030,
        text: &text,
        rdata_rva: 0x0092_0AD8,
        rdata: &rdata,
    };
    let resolved = target
        .resolve_candidate(RETAIL_SIMCITY_EXE_SHA256, &view)
        .unwrap();
    assert_eq!(resolved.slot_va, 0x00D2_0AD8);
    assert_eq!(resolved.original_va, 0x005F_2030);
    assert!(target.resolve_candidate("unknown", &view).is_none());
    for changed in [
        simoder_core::LoadedModuleView {
            rdata: &[0; 4],
            ..view
        },
        simoder_core::LoadedModuleView {
            rdata: &rdata[..3],
            ..view
        },
        simoder_core::LoadedModuleView {
            text: &[0; 14],
            ..view
        },
    ] {
        assert!(
            target
                .resolve_candidate(RETAIL_SIMCITY_EXE_SHA256, &changed)
                .is_none()
        );
    }
}

#[test]
fn city_save_dispatcher_resolves_its_own_slot() {
    let text = [
        0x56, 0x57, 0x8B, 0x7C, 0x24, 0x0C, 0x6A, 0x00, 0x8D, 0x44, 0x24, 0x10, 0x50, 0x57, 0x8B,
    ];
    let rdata = 0x005C_F490u32.to_le_bytes();
    let view = simoder_core::LoadedModuleView {
        image_base: 0x0040_0000,
        text_rva: 0x001C_F490,
        text: &text,
        rdata_rva: 0x0092_08A8,
        rdata: &rdata,
    };
    let target: NativeHookTarget = "engine.city.read-save".parse().unwrap();
    let resolved = target
        .resolve_candidate(RETAIL_SIMCITY_EXE_SHA256, &view)
        .unwrap();
    assert_eq!(resolved.slot_va, 0x00D2_08A8);
    assert_eq!(resolved.original_va, 0x005C_F490);
    assert!(
        NativeHookTarget::DecodeCityStream
            .resolve_candidate(RETAIL_SIMCITY_EXE_SHA256, &view)
            .is_none()
    );
}

#[test]
fn native_override_skips_the_original_and_post_hooks_transform_its_result() {
    let mut chain = HookChain::new(Box::new(|_: &mut u32| -> Result<u32, ScriptError> {
        panic!("a valid override owns the body")
    }));
    chain.add_override(
        "earlier",
        Box::new(|_| panic!("only the last override runs")),
    );
    chain.add_override("current", Box::new(|args| Ok(*args + 2)));
    chain.add_post_hook("first", Box::new(|_, result| Ok(result * 2)));
    chain.add_post_hook("second", Box::new(|_, result| Ok(result + 1)));
    let outcome = chain.invoke_native(4, |_| Ok(()), |_| Ok(())).unwrap();
    assert_eq!(outcome.value, 13);
    assert!(outcome.diagnostics.is_empty());
}

#[test]
fn native_faults_fall_back_once_and_keep_the_last_valid_result() {
    use std::cell::Cell;
    use std::rc::Rc;

    let calls = Rc::new(Cell::new(0));
    let original_calls = Rc::clone(&calls);
    let mut chain = HookChain::new(Box::new(move |args: &mut u32| {
        original_calls.set(original_calls.get() + 1);
        assert_eq!(*args, 4);
        Ok(11)
    }));
    chain.add_pre_hook(
        "bad-argument",
        Box::new(|args| {
            *args = 0;
            Ok(())
        }),
    );
    chain.add_override(
        "earlier",
        Box::new(|_| panic!("a fault does not promote another override")),
    );
    chain.add_override(
        "bad-override",
        Box::new(|args| {
            *args = 99;
            Ok(0)
        }),
    );
    chain.add_post_hook("valid-post", Box::new(|_, result| Ok(result + 2)));
    chain.add_post_hook("bad-post", Box::new(|_, _| Ok(0)));
    chain.add_post_hook("last-post", Box::new(|_, result| Ok(result + 1)));
    let nonzero = |value: &u32| {
        if *value == 0 {
            Err(ScriptError::UnsupportedValue("zero".into()))
        } else {
            Ok(())
        }
    };
    let outcome = chain.invoke_native(4, nonzero, nonzero).unwrap();
    assert_eq!(calls.get(), 1);
    assert_eq!(outcome.value, 14);
    assert_eq!(outcome.diagnostics.len(), 3);
    for (diagnostic, owner) in
        outcome
            .diagnostics
            .iter()
            .zip(["bad-argument", "bad-override", "bad-post"])
    {
        assert!(diagnostic.starts_with(owner));
    }
}

#[test]
fn native_boundary_checks_incoming_arguments_and_original_return() {
    let reject = |_: &u32| Err(ScriptError::UnsupportedValue("out of range".into()));
    let mut invalid_args = HookChain::new(Box::new(|_: &mut u32| -> Result<u32, ScriptError> {
        panic!("invalid incoming arguments cannot reach a body")
    }));
    invalid_args.add_pre_hook(
        "observer",
        Box::new(|_| panic!("validate before callbacks")),
    );
    assert!(matches!(
        invalid_args.invoke_native(0, reject, |_| Ok(())),
        Err(ScriptError::UnsupportedValue(_))
    ));

    let mut invalid_original = HookChain::new(Box::new(|_: &mut u32| Ok(0)));
    invalid_original.add_post_hook(
        "observer",
        Box::new(|_, _| panic!("reject the invalid result first")),
    );
    assert!(matches!(
        invalid_original.invoke_native(1, |_| Ok(()), reject),
        Err(ScriptError::UnsupportedValue(_))
    ));
}

#[test]
fn multiple_subscribers_receive_typed_payloads_in_deterministic_load_order() {
    let scheduler = ScriptScheduler::new(simoder_scripting::FaultPolicy::Regular);

    // Stage + commit two mods so both generations are active subscribers.
    let a = scheduler
        .stage_script(
            &luau_def("author.a", "return {}", vec![]),
            PropHostAccess::Detached,
        )
        .unwrap();
    scheduler.commit_staged(&a).unwrap();
    let b = scheduler
        .stage_script(
            &luau_def("author.b", "return {}", vec![]),
            PropHostAccess::Detached,
        )
        .unwrap();
    scheduler.commit_staged(&b).unwrap();

    // Load order ranks `author.b` before `author.a`.
    scheduler.set_mod_load_order(vec!["author.b".into(), "author.a".into()]);

    let received: Arc<Mutex<Vec<(String, EngineEventPayload)>>> = Arc::new(Mutex::new(Vec::new()));
    let ra = Arc::clone(&received);
    scheduler
        .subscribe_engine_event(
            &a,
            EngineEventId::LoadingProgress,
            Arc::new(move |p| {
                ra.lock().unwrap().push(("a".into(), *p));
                Ok(())
            }),
        )
        .unwrap();
    let rb = Arc::clone(&received);
    scheduler
        .subscribe_engine_event(
            &b,
            EngineEventId::LoadingProgress,
            Arc::new(move |p| {
                rb.lock().unwrap().push(("b".into(), *p));
                Ok(())
            }),
        )
        .unwrap();

    let payload = EngineEventPayload::loading_progress(LoadingProgress::Indeterminate);
    let outcome = scheduler.publish_engine_event(&payload);
    assert_eq!(outcome.delivered, 2);
    assert!(outcome.diagnostics.is_empty());

    let observed = received.lock().unwrap().clone();
    assert_eq!(observed.len(), 2);
    assert_eq!(observed[0].0, "b");
    assert_eq!(observed[1].0, "a");
    assert!(matches!(
        observed[0].1,
        EngineEventPayload::LoadingProgress {
            progress: LoadingProgress::Indeterminate,
            ..
        }
    ));

    scheduler.shutdown();
}

#[test]
fn engine_subscription_requires_active_generation() {
    let scheduler = ScriptScheduler::new(simoder_scripting::FaultPolicy::Regular);
    let ghost = mod_id("author.ghost", 99);
    let err = scheduler
        .subscribe_engine_event(&ghost, EngineEventId::LoadingStage, Arc::new(|_| Ok(())))
        .unwrap_err();
    assert!(matches!(
        err,
        simoder_scripting::ScriptError::StaleHandle(_)
    ));
}

#[test]
fn mod_reload_retires_old_generation_engine_subscriptions() {
    let scheduler = ScriptScheduler::new(simoder_scripting::FaultPolicy::Regular);

    // Generation 1 subscribes to loading progress.
    let mut def = luau_def("author.reloader", "return {}", vec![]);
    def.limits.budget_ms = 10;
    let gen1 = scheduler
        .stage_script(&def, PropHostAccess::Detached)
        .unwrap();
    scheduler.commit_staged(&gen1).unwrap();

    let received: Arc<Mutex<Vec<VmGeneration>>> = Arc::new(Mutex::new(Vec::new()));
    let rec = Arc::clone(&received);
    let gen1_generation = gen1.generation;
    scheduler
        .subscribe_engine_event(
            &gen1,
            EngineEventId::LoadingProgress,
            Arc::new(move |_| {
                rec.lock().unwrap().push(gen1_generation);
                Ok(())
            }),
        )
        .unwrap();

    // Reload: stage + commit generation 2, which must retire generation 1's subscription.
    let gen2 = scheduler
        .stage_script(&def, PropHostAccess::Detached)
        .unwrap();
    let commit = scheduler.commit_staged(&gen2).unwrap();
    assert_eq!(
        commit.retired_generation.as_ref().unwrap().generation,
        gen1.generation
    );

    // Publish: only the retired generation's stale subscription existed, so nothing is delivered.
    let outcome = scheduler.publish_engine_event(&EngineEventPayload::loading_progress(
        LoadingProgress::Indeterminate,
    ));
    assert_eq!(outcome.delivered, 0);
    assert!(received.lock().unwrap().is_empty());

    scheduler.shutdown();
}

#[test]
fn catalog_fails_closed_on_unknown_build_and_unverified_stage() {
    let catalog = EngineEventCatalog::shipped();
    assert!(catalog.is_build_supported(RETAIL_SIMCITY_EXE_SHA256));

    let unknown = "0".repeat(64);
    assert!(matches!(
        catalog.resolve(EngineEventId::LoadingProgress, &unknown),
        Err(CatalogLookupError::UnknownBuild(_))
    ));

    // The loading-stage lifecycle addresses are unverified on the retail build: fail closed.
    assert!(matches!(
        catalog.resolve(EngineEventId::LoadingStage, RETAIL_SIMCITY_EXE_SHA256),
        Err(CatalogLookupError::UnsupportedEvent {
            event: EngineEventId::LoadingStage,
            ..
        })
    ));
}

#[test]
fn loading_progress_is_indeterminate_on_retail_build() {
    let catalog = EngineEventCatalog::shipped();
    let capability = catalog.loading_progress_capability(RETAIL_SIMCITY_EXE_SHA256);
    assert_eq!(capability, Some(ProgressCapability::Indeterminate));

    // Determinate payloads remain representable for a future verified build.
    let determinate = LoadingProgress::Determinate {
        completed: 3,
        total: 10,
    };
    let value = serde_json::to_value(determinate).unwrap();
    assert_eq!(
        value,
        serde_json::json!({ "kind": "determinate", "completed": 3, "total": 10 })
    );

    let indeterminate = LoadingProgress::Indeterminate;
    let value = serde_json::to_value(indeterminate).unwrap();
    assert_eq!(value, serde_json::json!({ "kind": "indeterminate" }));
}

#[test]
fn stage_payloads_cover_init_waiting_finalizing_complete_error() {
    let all = [
        LoadingStage::Init,
        LoadingStage::Waiting,
        LoadingStage::Finalizing,
        LoadingStage::Complete,
        LoadingStage::Error,
    ];
    for stage in all {
        let payload = EngineEventPayload::loading_stage(stage);
        assert_eq!(payload.event_id(), EngineEventId::LoadingStage);
        let value = serde_json::to_value(stage).unwrap();
        assert!(value.is_string());
    }
}

#[test]
fn overlay_payloads_have_distinct_ids_and_serialized_events() {
    let pairs = [
        (
            EngineEventPayload::ResourceOverlayMounted,
            "engine.resources.overlay-mounted",
            serde_json::json!({"event": "resource-overlay-mounted"}),
        ),
        (
            EngineEventPayload::ResourceOverlayUnmounted,
            "engine.resources.overlay-unmounted",
            serde_json::json!({"event": "resource-overlay-unmounted"}),
        ),
        (
            EngineEventPayload::ResourceOverlayUncertain {
                operation: ResourceOverlayOperation::Unregister,
            },
            "engine.resources.overlay-uncertain",
            serde_json::json!({"event": "resource-overlay-uncertain", "operation": "unregister"}),
        ),
    ];
    for (payload, id, expected) in pairs {
        assert_eq!(id.parse::<EngineEventId>().unwrap(), payload.event_id());
        assert_eq!(serde_json::to_value(payload).unwrap(), expected);
    }
}
