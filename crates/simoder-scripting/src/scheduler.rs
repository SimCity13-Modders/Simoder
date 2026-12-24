//! Round-robin script scheduler coordinating Luau and QuickJS-NG VMs, staged atomic replacement,
//! aggregate memory accounting, `DelayedCalls`, custom events, and isolated per-mod fault policies.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;

use crate::config::{MAX_VM_SLOTS, SCHEDULER_SOFT_CYCLE_BUDGET_MS};
use crate::delayed_calls::{
    DelayedCallQueue, DelayedCallScheduleRequest, DueDelayedCall, SimulationClockSample,
};
use crate::engine_events::{
    EngineEventBus, EngineEventHandler, EngineEventId, EngineEventPayload,
    EngineEventPublishOutcome, EngineEventSubscriptionId,
};
use crate::events::{
    EventBus, EventEmitOutcome, EventHandler, EventKey, EventSchema, EventSubscriptionId,
};
use crate::hooks::{HookPolicyRegistry, HookValue, InvocationFrameStack};
use crate::interfaces::InterfaceRegistry;
use crate::native_hooks::SeamHooksHost;
use crate::types::{
    FaultPolicy, ModIdentity, PropHostAccess, ScriptDefinition, ScriptError, ScriptPatchCommand,
    ScriptStatusSnapshot, VmGeneration,
};
use crate::vm::cross_vm::ProxyArena;
use crate::vm::{AggregateMemoryPool, DelayedCallCommand, ExternalCrossModBridge, ScriptVm};

/// Host sink receiving logs, PROP mutation batches, and mature delayed callbacks from [`ScriptScheduler::tick_cycle`].
pub trait SchedulerTickSink {
    /// Deliver one log line attributed to `identity`.
    fn on_log(&mut self, identity: &ModIdentity, message: &str);
    /// Submit one validated callback PROP batch outside the VM lock; return `Err` to reject & fault owner.
    fn on_patch_commands(
        &mut self,
        identity: &ModIdentity,
        commands: Vec<ScriptPatchCommand>,
    ) -> Result<(), String>;
    /// Deliver one matured [`DueDelayedCall`] scheduled by an active mod generation.
    fn on_delayed_call(&mut self, due: DueDelayedCall) -> Result<(), String>;
}

/// Summary returned when atomically committing a staged script generation.
#[derive(Debug, Clone)]
pub struct CommitOutcome {
    /// Newly activated mod identity and generation.
    pub identity: ModIdentity,
    /// Startup/enable log messages buffered while staged.
    pub startup_logs: Vec<String>,
    /// PROP commands queued during entry and `onEnable()`.
    pub patch_commands: Vec<ScriptPatchCommand>,
    /// Prior active generation retired cleanly during replacement, if any.
    pub retired_generation: Option<ModIdentity>,
}

/// Summary produced when cleanly stopping and removing an active mod generation.
#[derive(Debug, Clone)]
pub struct StopOutcome {
    /// Retired mod identity and generation.
    pub identity: ModIdentity,
    /// Final buffered log lines drained after `onDisable()`.
    pub final_logs: Vec<String>,
    /// Optional diagnostic if `onDisable()` threw an error during retirement.
    pub disable_error: Option<String>,
}

/// Telemetry returned by one round-robin [`ScriptScheduler::tick_cycle`] sweep.
#[derive(Debug, Clone, Default)]
pub struct TickCycleReport {
    /// Mod VMs invoked this turn.
    pub ticked_mods: Vec<ModIdentity>,
    /// Mod generations halted due to callback or sink failures during this turn.
    pub faulted_mods: Vec<(ModIdentity, String)>,
    /// Count of matured `DelayedCalls` dispatched this turn.
    pub dispatched_delayed_calls: usize,
}

pub(crate) struct SchedulerState {
    pub(crate) active_vms: BTreeMap<String, ScriptVm>,
    pub(crate) staged_vms: BTreeMap<String, ScriptVm>,
    pub(crate) active_generations: BTreeMap<String, VmGeneration>,
    pub(crate) staged_generations: BTreeMap<String, VmGeneration>,
    pub(crate) turn_order: VecDeque<String>,
    pub(crate) delayed_calls: DelayedCallQueue,
    pub(crate) events: EventBus,
    pub(crate) engine_events: EngineEventBus,
    engine_support: fn(EngineEventId) -> bool,
    /// Single authoritative cross-mod interface registry shared with external runtimes
    /// (the Base Luau host) through [`ScriptScheduler::interface_registry`].
    pub(crate) interfaces: Arc<Mutex<InterfaceRegistry>>,
    pub(crate) arena: ProxyArena,
    pub(crate) frames: InvocationFrameStack,
    pub(crate) hooks: HookPolicyRegistry,
    pub(crate) fault_policy: FaultPolicy,
    pub(crate) load_order: Vec<String>,
    pub(crate) external_cross_mod: Option<Arc<dyn ExternalCrossModBridge>>,
    pub(crate) seam_hooks: Option<Arc<dyn SeamHooksHost>>,
    pub(crate) mod_settings: Option<Arc<dyn crate::vm::ModSettingsHost>>,
    pub(crate) renderer_host: Option<Arc<dyn crate::vm::RendererHost>>,
    pub(crate) ui_actions_host: Option<Arc<dyn crate::vm::UiActionsHost>>,
    pub(crate) shutting_down: bool,
}

/// Multi-runtime scheduler managing up to [`MAX_VM_SLOTS`] Luau and JavaScript mod VMs under
/// one shared [`AggregateMemoryPool`].
pub struct ScriptScheduler {
    pool: Arc<AggregateMemoryPool>,
    next_generation: AtomicU64,
    state: Arc<Mutex<SchedulerState>>,
}

impl ScriptScheduler {
    /// Create a fresh [`ScriptScheduler`] with empty slots and explicit `fault_policy`.
    pub fn new(fault_policy: FaultPolicy) -> Self {
        Self {
            pool: AggregateMemoryPool::new(),
            next_generation: AtomicU64::new(1),
            state: Arc::new(Mutex::new(SchedulerState {
                active_vms: BTreeMap::new(),
                staged_vms: BTreeMap::new(),
                active_generations: BTreeMap::new(),
                staged_generations: BTreeMap::new(),
                turn_order: VecDeque::new(),
                delayed_calls: DelayedCallQueue::new(),
                events: EventBus::new(),
                engine_events: EngineEventBus::new(),
                engine_support: |_| false,
                interfaces: Arc::new(Mutex::new(InterfaceRegistry::new())),
                arena: ProxyArena::default(),
                frames: InvocationFrameStack::default(),
                hooks: HookPolicyRegistry::default(),
                fault_policy,
                load_order: Vec::new(),
                external_cross_mod: None,
                seam_hooks: None,
                mod_settings: None,
                renderer_host: None,
                ui_actions_host: None,
                shutting_down: false,
            })),
        }
    }

    /// Attach an optional external cross-mod bridge (such as `Simoder-Base` Luau host).
    pub fn set_external_cross_mod_bridge(&self, bridge: Option<Arc<dyn ExternalCrossModBridge>>) {
        self.state.lock().external_cross_mod = bridge;
    }

    /// Borrow the single authoritative cross-mod interface registry shared with every runtime.
    pub fn interface_registry(&self) -> Arc<Mutex<InterfaceRegistry>> {
        Arc::clone(&self.state.lock().interfaces)
    }

    /// Attach the host-owned renderer API backend for standalone script VMs.
    pub fn set_renderer_host(&self, host: Option<Arc<dyn crate::vm::RendererHost>>) {
        self.state.lock().renderer_host = host;
    }

    /// Attach the host-owned UI actions backend for standalone script VMs.
    pub fn set_ui_actions_host(&self, host: Option<Arc<dyn crate::vm::UiActionsHost>>) {
        self.state.lock().ui_actions_host = host;
    }

    /// Attach the loader-owned native seam-hook registry for TS/JS authoring mods.
    ///
    /// Must be called before any script VM is staged so every JavaScript VM receives the same
    /// host table; `None` makes `simoder.hooks` operations fail closed with an explicit error.
    pub fn set_seam_hooks_host(&self, host: Option<Arc<dyn SeamHooksHost>>) {
        self.state.lock().seam_hooks = host;
    }

    /// Attach the per-mod settings host shared by every staged script VM.
    pub fn set_mod_settings_host(&self, host: Option<Arc<dyn crate::vm::ModSettingsHost>>) {
        self.state.lock().mod_settings = host;
    }

    /// Configure which engine notifications the host exposes to staged script VMs.
    pub fn set_engine_event_support(&self, supports: fn(EngineEventId) -> bool) {
        self.state.lock().engine_support = supports;
    }

    fn allocate_generation(&self) -> Result<VmGeneration, ScriptError> {
        let mut current = self.next_generation.load(Ordering::Acquire);
        loop {
            let next = current.checked_add(1).ok_or_else(|| {
                ScriptError::SchedulerError("script generation counter overflow".into())
            })?;
            match self.next_generation.compare_exchange_weak(
                current,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(raw) => return VmGeneration::new(raw),
                Err(actual) => current = actual,
            }
        }
    }

    /// Borrow the workspace-wide 128 MiB aggregate memory reservation pool.
    pub const fn memory_pool(&self) -> &Arc<AggregateMemoryPool> {
        &self.pool
    }

    /// Configure deterministic mod load order across active mods for event/hook precedence.
    pub fn set_mod_load_order(&self, order: Vec<String>) {
        let mut state = self.state.lock();
        state.hooks.set_mod_load_order(order.clone());
        state.load_order = order;
    }

    /// Reserve a VM slot + aggregate memory budget and stage a candidate VM without disrupting active ones.
    pub fn stage_script(
        &self,
        definition: &ScriptDefinition,
        host_access: PropHostAccess,
    ) -> Result<ModIdentity, ScriptError> {
        {
            let state = self.state.lock();
            if state.shutting_down {
                return Err(ScriptError::RuntimeClosed(
                    "scheduler is shutting down".into(),
                ));
            }
            if state.active_vms.len() + state.staged_vms.len() >= MAX_VM_SLOTS {
                return Err(ScriptError::SchedulerError(format!(
                    "script VM slot capacity exhausted ({MAX_VM_SLOTS})"
                )));
            }
            if state.staged_vms.contains_key(&definition.mod_id) {
                return Err(ScriptError::SchedulerError(format!(
                    "mod '{}' already has a staged candidate VM",
                    definition.mod_id
                )));
            }
        }

        let identity = ModIdentity::new(&definition.mod_id, self.allocate_generation()?)?;
        self.state
            .lock()
            .staged_generations
            .insert(identity.mod_id.clone(), identity.generation);
        let cross_mod = crate::scheduler_cross_mod::new_cross_mod_host(Arc::clone(&self.state));
        let (engine_support, seam_hooks, mod_settings, renderer_host, ui_actions_host) = {
            let state = self.state.lock();
            (
                state.engine_support,
                state.seam_hooks.clone(),
                state.mod_settings.clone(),
                state.renderer_host.clone(),
                state.ui_actions_host.clone(),
            )
        };
        let vm = match ScriptVm::spawn_with_host_capabilities(
            identity.clone(),
            definition,
            host_access,
            &self.pool,
            Some(cross_mod),
            engine_support,
            seam_hooks.clone(),
            mod_settings,
            renderer_host,
            ui_actions_host.clone(),
        ) {
            Ok(vm) => vm,
            Err(err) => {
                {
                    let mut state = self.state.lock();
                    state.staged_generations.remove(&identity.mod_id);
                    retire_generation_metadata(&mut state, &identity);
                }
                if let Some(host) = &seam_hooks {
                    host.uninstall_generation(&identity.mod_id, identity.generation.get());
                }
                if let Some(host) = &ui_actions_host {
                    host.revoke_ui_actions(&identity);
                }
                return Err(err);
            }
        };

        let mut state = self.state.lock();
        if state.shutting_down {
            state.staged_generations.remove(&identity.mod_id);
            retire_generation_metadata(&mut state, &identity);
            drop(state);
            if let Some(host) = &seam_hooks {
                host.uninstall_generation(&identity.mod_id, identity.generation.get());
            }
            if let Some(host) = &ui_actions_host {
                host.revoke_ui_actions(&identity);
            }
            return Err(ScriptError::RuntimeClosed(
                "scheduler shut down while staging".into(),
            ));
        }
        if state.active_vms.len() + state.staged_vms.len() >= MAX_VM_SLOTS
            || state.staged_vms.contains_key(&definition.mod_id)
        {
            state.staged_generations.remove(&identity.mod_id);
            retire_generation_metadata(&mut state, &identity);
            drop(state);
            if let Some(host) = &seam_hooks {
                host.uninstall_generation(&identity.mod_id, identity.generation.get());
            }
            if let Some(host) = &ui_actions_host {
                host.revoke_ui_actions(&identity);
            }
            return Err(ScriptError::SchedulerError(format!(
                "slot conflict staging candidate for '{}'",
                definition.mod_id
            )));
        }
        state.staged_vms.insert(definition.mod_id.clone(), vm);
        Ok(identity)
    }

    /// Discard a staged candidate VM without invoking `onDisable()`, releasing its memory reservation.
    pub fn discard_staged(&self, identity: &ModIdentity) -> Result<(), ScriptError> {
        let removed = {
            let mut state = self.state.lock();
            let existing = state.staged_vms.get(&identity.mod_id).ok_or_else(|| {
                ScriptError::StaleHandle(format!("no staged candidate for '{}'", identity.mod_id))
            })?;
            if existing.identity() != identity {
                return Err(ScriptError::StaleHandle(format!(
                    "staged candidate '{}' generation mismatch {}",
                    identity.mod_id, identity.generation
                )));
            }
            state.staged_generations.remove(&identity.mod_id);
            retire_generation_metadata(&mut state, identity);
            state.staged_vms.remove(&identity.mod_id)
        };
        drop(removed);
        if let Some(host) = self.state.lock().seam_hooks.clone() {
            host.uninstall_generation(&identity.mod_id, identity.generation.get());
        }
        if let Some(host) = self.state.lock().ui_actions_host.clone() {
            host.revoke_ui_actions(identity);
        }
        Ok(())
    }

    /// Atomically publish a staged candidate VM, cleanly retiring any older generation of the same mod.
    pub fn commit_staged(&self, identity: &ModIdentity) -> Result<CommitOutcome, ScriptError> {
        self.commit_staged_checked(identity, |_| Ok(()))
    }

    /// Publish a staged VM after validating its buffered startup commands.
    ///
    /// The validator must be read-only and must not call back into the scheduler. On
    /// rejection, the candidate is discarded and the active VM remains registered. An
    /// in-flight tick defers publication and leaves the staged candidate available to retry.
    pub fn commit_staged_checked(
        &self,
        identity: &ModIdentity,
        validate: impl FnOnce(&[ScriptPatchCommand]) -> Result<(), ScriptError>,
    ) -> Result<CommitOutcome, ScriptError> {
        let (old_vm, startup_logs, patch_commands) = {
            let mut state = self.state.lock();
            if state.shutting_down {
                return Err(ScriptError::RuntimeClosed(
                    "scheduler is shutting down".into(),
                ));
            }
            let staged_ref = state.staged_vms.get(&identity.mod_id).ok_or_else(|| {
                ScriptError::StaleHandle(format!("no staged VM found for '{}'", identity.mod_id))
            })?;
            if staged_ref.identity() != identity {
                return Err(ScriptError::StaleHandle(format!(
                    "staged VM mismatch for '{}' generation {}",
                    identity.mod_id, identity.generation
                )));
            }
            if state.active_generations.contains_key(&identity.mod_id)
                && !state.active_vms.contains_key(&identity.mod_id)
            {
                return Err(ScriptError::SchedulerError(format!(
                    "mod '{}' has a tick in flight; retry publication after the tick",
                    identity.mod_id
                )));
            }
            let staged_vm = state
                .staged_vms
                .remove(&identity.mod_id)
                .expect("staged candidate under the same lock");
            state.staged_generations.remove(&identity.mod_id);
            let patch_commands = staged_vm.take_patch_commands();
            if let Err(err) = validate(&patch_commands) {
                let seam_hooks = state.seam_hooks.clone();
                drop(state);
                drop(staged_vm);
                if let Some(host) = &seam_hooks {
                    host.uninstall_generation(&identity.mod_id, identity.generation.get());
                }
                if let Some(host) = self.state.lock().ui_actions_host.clone() {
                    host.revoke_ui_actions(identity);
                }
                return Err(err);
            }
            // Commit before retiring the live VM while publication remains serialized.
            let ui_actions_host = state.ui_actions_host.clone();
            if let Err(err) = staged_vm.commit() {
                drop(staged_vm);
                drop(state);
                if let Some(host) = ui_actions_host {
                    host.revoke_ui_actions(identity);
                }
                return Err(err);
            }
            let startup_logs = staged_vm.drain_logs();
            let startup_delayed = staged_vm.take_delayed_call_commands();
            let prior = state.active_vms.insert(identity.mod_id.clone(), staged_vm);
            if let Some(ref old) = prior {
                retire_generation_metadata(&mut state, old.identity());
            }
            state
                .active_generations
                .insert(identity.mod_id.clone(), identity.generation);
            if !startup_delayed.is_empty() {
                let now_real = Instant::now();
                if let Err(err) = apply_delayed_call_commands(
                    &mut state.delayed_calls,
                    identity,
                    now_real,
                    SimulationClockSample::NoCity,
                    startup_delayed,
                ) && let Some(vm) = state.active_vms.get(&identity.mod_id)
                {
                    vm.fail(&format!("DelayedCall failed: {err}"));
                }
            }
            state
                .active_generations
                .insert(identity.mod_id.clone(), identity.generation);
            state.hooks.activate_generation(identity);
            if !state.turn_order.iter().any(|id| id == &identity.mod_id) {
                state.turn_order.push_back(identity.mod_id.clone());
            }
            (prior, startup_logs, patch_commands)
        };

        let old_identity = old_vm.as_ref().map(|vm| vm.identity().clone());
        let retired_generation = old_vm.map(|vm| retire_active_vm(vm).identity);
        if let (Some(host), Some(old_identity)) =
            (self.state.lock().ui_actions_host.clone(), old_identity)
        {
            host.revoke_ui_actions(&old_identity);
        }
        if let Some(host) = self.state.lock().seam_hooks.clone() {
            retire_older_generation_hooks(&host, &identity.mod_id, identity.generation.get());
        }

        Ok(CommitOutcome {
            identity: identity.clone(),
            startup_logs,
            patch_commands,
            retired_generation,
        })
    }

    /// Cleanly stop (`onDisable`) and retire an active mod generation.
    pub fn remove_mod(&self, mod_id: &str) -> Option<StopOutcome> {
        let vm = {
            let mut state = self.state.lock();
            state.turn_order.retain(|entry| entry != mod_id);
            if let Some(&generation) = state.active_generations.get(mod_id)
                && let Ok(identity) = ModIdentity::new(mod_id, generation)
            {
                retire_generation_metadata(&mut state, &identity);
            }
            state.active_vms.remove(mod_id)?
        };
        let identity = vm.identity().clone();
        let outcome = retire_active_vm(vm);
        if let Some(host) = self.state.lock().ui_actions_host.clone() {
            host.revoke_ui_actions(&identity);
        }
        if let Some(host) = self.state.lock().seam_hooks.clone() {
            host.uninstall_owner(mod_id);
        }
        Some(outcome)
    }

    /// Enqueue or replace a `DelayedCall` bound strictly to an active mod generation.
    pub fn schedule_delayed_call(
        &self,
        now_real: Instant,
        sim_sample: SimulationClockSample,
        req: DelayedCallScheduleRequest,
    ) -> Result<(), ScriptError> {
        let mut state = self.state.lock();
        ensure_active_gen(&state.active_generations, &req.owner)?;
        state.delayed_calls.schedule(now_real, sim_sample, req)
    }

    /// Cancel an owner-scoped delayed call.
    pub fn cancel_delayed_call(&self, owner: &ModIdentity, call_id: &str) -> bool {
        self.state.lock().delayed_calls.cancel(owner, call_id)
    }

    /// Register a namespaced public custom event on the scheduler's [`EventBus`].
    pub fn register_event(
        &self,
        owner: &ModIdentity,
        event_name: &str,
        schema: EventSchema,
    ) -> Result<EventKey, ScriptError> {
        let mut state = self.state.lock();
        ensure_active_gen(&state.active_generations, owner)?;
        state
            .events
            .register_event(owner.clone(), event_name, schema)
    }

    /// Subscribe an active mod generation to an existing registered event.
    pub fn subscribe_event(
        &self,
        subscriber: &ModIdentity,
        key: &EventKey,
        handler: EventHandler,
    ) -> Result<EventSubscriptionId, ScriptError> {
        let mut state = self.state.lock();
        ensure_active_gen(&state.active_generations, subscriber)?;
        state.events.subscribe(subscriber.clone(), key, handler)
    }

    /// Emit a namespaced custom event cleanly under the scheduler's fault policy and load order.
    pub fn emit_event(
        &self,
        emitter: &ModIdentity,
        key: &EventKey,
        payload: &HookValue,
    ) -> Result<EventEmitOutcome, ScriptError> {
        let state = self.state.lock();
        ensure_active_gen(&state.active_generations, emitter)?;
        state
            .events
            .emit(emitter, key, payload, &state.load_order, state.fault_policy)
    }

    /// Subscribe an active mod generation to a host-owned engine event.
    pub fn subscribe_engine_event(
        &self,
        subscriber: &ModIdentity,
        event: EngineEventId,
        handler: EngineEventHandler,
    ) -> Result<EngineEventSubscriptionId, ScriptError> {
        let mut state = self.state.lock();
        ensure_active_gen(&state.active_generations, subscriber)?;
        state
            .engine_events
            .subscribe(subscriber.clone(), event, handler)
    }

    /// Unsubscribe an active mod generation from a host-owned engine event.
    pub fn unsubscribe_engine_event(
        &self,
        subscriber: &ModIdentity,
        subscription_id: EngineEventSubscriptionId,
    ) -> Result<(), ScriptError> {
        let mut state = self.state.lock();
        ensure_active_gen(&state.active_generations, subscriber)?;
        state.engine_events.unsubscribe(subscriber, subscription_id)
    }

    /// Publish a host-owned engine event to every subscribing mod in deterministic load order.
    ///
    /// Subscriber faults are isolated and recorded (never propagated onto the publishing thread).
    pub fn publish_engine_event(&self, payload: &EngineEventPayload) -> EngineEventPublishOutcome {
        let state = self.state.lock();
        let mut outcome = state.engine_events.publish(payload, &state.load_order);
        for vm in state.active_vms.values() {
            if !vm.queue_engine_event(*payload) {
                outcome.diagnostics.push(format!(
                    "{}: script engine notification queue is full",
                    vm.identity().mod_id,
                ));
            }
        }
        outcome
    }

    /// Execute one fair round-robin scheduler turn bounded by [`SCHEDULER_SOFT_CYCLE_BUDGET_MS`].
    pub fn tick_cycle(
        &self,
        now_real: Instant,
        sim_sample: SimulationClockSample,
        sink: &mut dyn SchedulerTickSink,
    ) -> TickCycleReport {
        let mut report = TickCycleReport::default();
        let cycle_deadline = Instant::now() + Duration::from_millis(SCHEDULER_SOFT_CYCLE_BUDGET_MS);

        let due_calls = {
            let mut state = self.state.lock();
            if state.shutting_down {
                return report;
            }
            let gens = state.active_generations.clone();
            state.delayed_calls.poll_due(now_real, sim_sample, &gens)
        };

        for due in due_calls {
            let owner_id = due.owner.clone();
            report.dispatched_delayed_calls += 1;
            let maybe_vm = {
                let mut state = self.state.lock();
                if state.shutting_down {
                    None
                } else {
                    match state.active_vms.get(&owner_id.mod_id) {
                        Some(vm) if vm.identity() == &owner_id && vm.is_running() => {
                            state.active_vms.remove(&owner_id.mod_id)
                        }
                        _ => None,
                    }
                }
            };
            if let Some(mut vm) = maybe_vm {
                let call_res = vm.call_delayed(&due.call_id);
                let mut delayed_err: Option<String> = call_res.err().map(|e| e.to_string());
                if delayed_err.is_none() {
                    let cmds = vm.take_patch_commands();
                    if !cmds.is_empty()
                        && let Err(err_msg) = sink.on_patch_commands(&owner_id, cmds)
                    {
                        let diag = format!("PROP transaction rejected: {err_msg}");
                        vm.fail(&diag);
                        delayed_err = Some(diag);
                    }
                }
                let delayed_cmds = if delayed_err.is_none() {
                    vm.take_delayed_call_commands()
                } else {
                    Vec::new()
                };
                for line in vm.drain_logs() {
                    sink.on_log(&owner_id, &line);
                }
                {
                    let mut state = self.state.lock();
                    if state.shutting_down
                        || state.active_generations.get(&owner_id.mod_id)
                            != Some(&owner_id.generation)
                    {
                        drop(state);
                        let _ = retire_active_vm(vm);
                    } else {
                        if !delayed_cmds.is_empty()
                            && let Err(err) = apply_delayed_call_commands(
                                &mut state.delayed_calls,
                                &owner_id,
                                now_real,
                                sim_sample,
                                delayed_cmds,
                            )
                        {
                            let diag = format!("DelayedCall failed: {err}");
                            vm.fail(&diag);
                            delayed_err = Some(diag);
                        }
                        state.active_vms.insert(owner_id.mod_id.clone(), vm);
                    }
                }
                if let Some(err) = delayed_err {
                    report.faulted_mods.push((owner_id, err));
                    continue;
                }
            }
            if let Err(msg) = sink.on_delayed_call(due) {
                let state = self.state.lock();
                if let Some(vm) = state.active_vms.get(&owner_id.mod_id)
                    && vm.identity() == &owner_id
                {
                    vm.fail(&format!("DelayedCall failed: {msg}"));
                }
                report.faulted_mods.push((owner_id, msg));
            }
        }

        let visit_count = self.state.lock().turn_order.len();
        for visited in 0..visit_count {
            if visited > 0 && Instant::now() >= cycle_deadline {
                break;
            }
            let maybe_vm = {
                let mut state = self.state.lock();
                if state.shutting_down {
                    break;
                }
                let Some(next_mod) = state.turn_order.pop_front() else {
                    break;
                };
                state.active_vms.remove(&next_mod).inspect(|_| {
                    state.turn_order.push_back(next_mod);
                })
            };

            let Some(mut vm) = maybe_vm else { continue };
            let identity = vm.identity().clone();
            let mut delayed_cmds = Vec::new();
            if vm.is_running() {
                if Instant::now() < cycle_deadline
                    && let Err(error) = vm.deliver_engine_event()
                {
                    sink.on_log(&identity, &format!("Engine notification failed: {error}"));
                }
                report.ticked_mods.push(identity.clone());
                if let Err(err) = vm.tick(-1.0) {
                    report
                        .faulted_mods
                        .push((identity.clone(), err.to_string()));
                } else {
                    let cmds = vm.take_patch_commands();
                    if !cmds.is_empty()
                        && let Err(err_msg) = sink.on_patch_commands(&identity, cmds)
                    {
                        let diag = format!("PROP transaction rejected: {err_msg}");
                        vm.fail(&diag);
                        report.faulted_mods.push((identity.clone(), diag));
                    } else {
                        delayed_cmds = vm.take_delayed_call_commands();
                    }
                }
            }
            for line in vm.drain_logs() {
                sink.on_log(&identity, &line);
            }

            let mut state = self.state.lock();
            if state.shutting_down
                || state.active_generations.get(&identity.mod_id) != Some(&identity.generation)
            {
                drop(state);
                let _ = retire_active_vm(vm);
            } else {
                if !delayed_cmds.is_empty()
                    && let Err(err) = apply_delayed_call_commands(
                        &mut state.delayed_calls,
                        &identity,
                        now_real,
                        sim_sample,
                        delayed_cmds,
                    )
                {
                    let diag = format!("DelayedCall failed: {err}");
                    vm.fail(&diag);
                    report.faulted_mods.push((identity.clone(), diag));
                }
                state.active_vms.insert(identity.mod_id.clone(), vm);
            }
        }

        report
    }

    /// Snapshot current runtime metrics and lifecycle state for `mod_id` if present.
    pub fn status_snapshot(&self, mod_id: &str) -> Option<ScriptStatusSnapshot> {
        let state = self.state.lock();
        state
            .active_vms
            .get(mod_id)
            .or_else(|| state.staged_vms.get(mod_id))
            .map(ScriptVm::status)
    }

    /// Snapshot status for every active and staged VM in deterministic `mod_id` order.
    pub fn all_statuses(&self) -> Vec<ScriptStatusSnapshot> {
        let state = self.state.lock();
        let mut out: Vec<ScriptStatusSnapshot> = state
            .active_vms
            .values()
            .chain(state.staged_vms.values())
            .map(ScriptVm::status)
            .collect();
        out.sort_by(|a, b| a.identity.mod_id.cmp(&b.identity.mod_id));
        out
    }

    /// Stop all active VMs cleanly (`onDisable`), discard any staged candidates, and free memory reservations.
    pub fn shutdown(&self) -> Vec<StopOutcome> {
        let (active, staged, seam_hooks, ui_actions_host) = {
            let mut state = self.state.lock();
            state.shutting_down = true;
            state.turn_order.clear();
            let active = std::mem::take(&mut state.active_vms);
            let staged = std::mem::take(&mut state.staged_vms);
            let seam_hooks = state.seam_hooks.clone();
            let ui_actions_host = state.ui_actions_host.clone();
            for vm in active.values() {
                retire_generation_metadata(&mut state, vm.identity());
            }
            (active, staged, seam_hooks, ui_actions_host)
        };
        if let Some(host) = ui_actions_host {
            for vm in active.values().chain(staged.values()) {
                host.revoke_ui_actions(vm.identity());
            }
        }
        let mut mods = BTreeSet::new();
        mods.extend(active.keys().cloned());
        mods.extend(staged.keys().cloned());
        drop(staged);
        let outcomes: Vec<StopOutcome> = active.into_values().map(retire_active_vm).collect();
        if let Some(host) = seam_hooks {
            for mod_id in mods {
                host.uninstall_owner(&mod_id);
            }
        }
        outcomes
    }
}

/// Retire every seam-hook generation older than `keep_generation` after a commit.
///
/// Calling `uninstall_generation(old)` once can hand an adopted record back to an even older
/// generation; looping descending removes those restored records too, while records owned by the
/// new generation remain. A failed native uninstall keeps its record and stops the loop instead of
/// spinning.
fn retire_older_generation_hooks(
    host: &Arc<dyn SeamHooksHost>,
    mod_id: &str,
    keep_generation: u64,
) {
    let mut previous = None;
    for _ in 0..64 {
        let Some(newest_retired) = host.list(None).ok().and_then(|records| {
            records
                .into_iter()
                .filter(|record| {
                    record.owner == mod_id
                        && record.generation < keep_generation
                        && record.origin != "loader"
                })
                .map(|record| record.generation)
                .max()
        }) else {
            return;
        };
        if previous == Some(newest_retired) {
            return;
        }
        previous = Some(newest_retired);
        host.uninstall_generation(mod_id, newest_retired);
    }
}

fn apply_delayed_call_commands(
    queue: &mut DelayedCallQueue,
    owner: &ModIdentity,
    now_real: Instant,
    sim_sample: SimulationClockSample,
    commands: Vec<DelayedCallCommand>,
) -> Result<(), ScriptError> {
    for cmd in commands {
        match cmd {
            DelayedCallCommand::Schedule {
                call_id,
                delay_seconds,
                clock,
                on_no_city,
                payload,
            } => {
                queue.schedule(
                    now_real,
                    sim_sample,
                    DelayedCallScheduleRequest {
                        owner: owner.clone(),
                        call_id,
                        delay_seconds,
                        clock,
                        on_no_city,
                        payload,
                    },
                )?;
            }
            DelayedCallCommand::Cancel { call_id } => {
                queue.cancel(owner, &call_id);
            }
        }
    }
    Ok(())
}

fn ensure_active_gen(
    active: &BTreeMap<String, VmGeneration>,
    identity: &ModIdentity,
) -> Result<(), ScriptError> {
    if active.get(&identity.mod_id) == Some(&identity.generation) {
        Ok(())
    } else {
        Err(ScriptError::StaleHandle(format!(
            "mod '{}' generation {} is not active",
            identity.mod_id, identity.generation
        )))
    }
}

pub(crate) fn retire_active_vm(mut vm: ScriptVm) -> StopOutcome {
    let disable_error = vm.stop();
    let identity = vm.identity().clone();
    let final_logs = vm.drain_logs();
    drop(vm);
    StopOutcome {
        identity,
        final_logs,
        disable_error,
    }
}

pub(crate) fn retire_generation_metadata(state: &mut SchedulerState, identity: &ModIdentity) {
    if state.active_generations.get(&identity.mod_id) == Some(&identity.generation) {
        state.active_generations.remove(&identity.mod_id);
    }
    state.hooks.retire_generation(identity);
    state.events.retire_generation(identity);
    state.engine_events.retire_generation(identity);
    state.interfaces.lock().retire_generation(identity);
    state.arena.retire_generation(identity);
    state.delayed_calls.retire_generation(identity);
}
