//! Scheduler-backed [`CrossModHost`] implementation for synchronous cross-mod interfaces,
//! custom events, and generational [`ProxyArena`] objects.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use slotmap::Key as _;

use crate::events::{EventEmitOutcome, EventKey, EventSchema, EventSubscriptionId};
use crate::hooks::{HookTargetId, HookValue, ProxyHandle};
use crate::interfaces::InterfaceDescriptor;
use crate::scheduler::{SchedulerState, retire_active_vm};
use crate::types::{FaultPolicy, ModIdentity, ScriptError};
use crate::vm::CrossModHost;

const CROSS_MOD_CHAIN_BUDGET_MS: u64 = 50;

pub(crate) fn new_cross_mod_host(state: Arc<Mutex<SchedulerState>>) -> Arc<dyn CrossModHost> {
    Arc::new(SchedulerCrossModHost { state })
}

struct SchedulerCrossModHost {
    state: Arc<Mutex<SchedulerState>>,
}

struct FramePopGuard<'a> {
    state: &'a Arc<Mutex<SchedulerState>>,
}

impl Drop for FramePopGuard<'_> {
    fn drop(&mut self) {
        self.state.lock().frames.pop_frame();
    }
}

fn ensure_owner_live(state: &SchedulerState, owner: &ModIdentity) -> Result<(), ScriptError> {
    let active_ok = state.active_generations.get(&owner.mod_id) == Some(&owner.generation);
    let staged_ok = state.staged_generations.get(&owner.mod_id) == Some(&owner.generation);
    if active_ok || staged_ok {
        Ok(())
    } else {
        Err(ScriptError::StaleHandle(format!(
            "mod '{}' generation {} is no longer active",
            owner.mod_id, owner.generation
        )))
    }
}

impl CrossModHost for SchedulerCrossModHost {
    fn register_event(
        &self,
        owner: &ModIdentity,
        event_name: &str,
        schema: EventSchema,
    ) -> Result<EventKey, ScriptError> {
        let mut state = self.state.lock();
        ensure_owner_live(&state, owner)?;
        state.events.register_event(owner.clone(), event_name, schema)
    }

    fn subscribe_event(
        &self,
        subscriber: &ModIdentity,
        key: &EventKey,
        callback_id: String,
    ) -> Result<u64, ScriptError> {
        let mut state = self.state.lock();
        ensure_owner_live(&state, subscriber)?;
        let id = state
            .events
            .subscribe_vm_callback(subscriber.clone(), key, callback_id)?;
        Ok(id.data().as_ffi())
    }

    fn unsubscribe_event(
        &self,
        subscriber: &ModIdentity,
        sub_token: u64,
    ) -> Result<(), ScriptError> {
        let mut state = self.state.lock();
        let sub_id = EventSubscriptionId::from(slotmap::KeyData::from_ffi(sub_token));
        state.events.unsubscribe(subscriber, sub_id)
    }

    fn emit_event(
        &self,
        emitter: &ModIdentity,
        key: &EventKey,
        payload: HookValue,
    ) -> Result<EventEmitOutcome, ScriptError> {
        let (expects_return, targets, fault_policy, external) = {
            let mut state = self.state.lock();
            ensure_owner_live(&state, emitter)?;
            let (expects_return, targets) =
                state
                    .events
                    .prepare_vm_emit(emitter, key, &payload, &state.load_order)?;
            let target = HookTargetId {
                target_mod_id: emitter.mod_id.clone(),
                symbol_path: key.canonical_name(),
            };
            state.frames.push_frame(
                target,
                emitter.clone(),
                Some(Instant::now() + Duration::from_millis(CROSS_MOD_CHAIN_BUDGET_MS)),
            )?;
            (
                expects_return,
                targets,
                state.fault_policy,
                state.external_cross_mod.clone(),
            )
        };
        let _frame_guard = FramePopGuard { state: &self.state };

        let mut outcome = EventEmitOutcome::default();
        for (sub_id, cb_id) in targets {
            let remaining_ms = self.state.lock().frames.remaining_ms().map(|ms| ms.max(1) as u32);
            let maybe_vm = {
                let mut state = self.state.lock();
                if state.shutting_down
                    || state.active_generations.get(&sub_id.mod_id) != Some(&sub_id.generation)
                {
                    None
                } else {
                    state.active_vms.remove(&sub_id.mod_id)
                }
            };

            let delivery = if let Some(mut vm) = maybe_vm {
                outcome.delivered += 1;
                let res = vm.call_event_handler(&cb_id, payload.clone(), remaining_ms);
                let mut state = self.state.lock();
                if state.shutting_down
                    || state.active_generations.get(&sub_id.mod_id) != Some(&sub_id.generation)
                {
                    drop(state);
                    let _ = retire_active_vm(vm);
                } else {
                    state.active_vms.insert(sub_id.mod_id.clone(), vm);
                }
                res
            } else if let Some(ext) = &external {
                outcome.delivered += 1;
                ext.deliver_event(&sub_id, &cb_id, &payload)
            } else {
                continue;
            };

            match delivery {
                Ok(Some(_)) if !expects_return => {
                    let err = ScriptError::EventError(format!(
                        "subscriber '{}' returned a value for void event '{}'",
                        sub_id.mod_id,
                        key.canonical_name()
                    ));
                    if fault_policy == FaultPolicy::Dev {
                        return Err(err);
                    }
                    outcome.diagnostics.push(err.to_string());
                }
                Ok(Some(val)) => outcome.responses.push((sub_id, val)),
                Ok(None) => {}
                Err(err) => {
                    if fault_policy == FaultPolicy::Dev {
                        return Err(err);
                    }
                    outcome.diagnostics.push(format!("{}: {err}", sub_id.mod_id));
                }
            }
        }
        Ok(outcome)
    }

    fn register_interface(
        &self,
        owner: &ModIdentity,
        name: &str,
        version: u32,
        methods: Vec<String>,
    ) -> Result<(), ScriptError> {
        let mut state = self.state.lock();
        ensure_owner_live(&state, owner)?;
        state
            .interfaces
            .register(owner.clone(), name, version, methods)?;
        Ok(())
    }

    fn resolve_interface(
        &self,
        target_mod_id: &str,
        name: &str,
        min_version: Option<u32>,
    ) -> Result<InterfaceDescriptor, ScriptError> {
        let external = {
            let state = self.state.lock();
            if let Ok(desc) = state.interfaces.resolve(target_mod_id, name, min_version) {
                return Ok(desc);
            }
            state.external_cross_mod.clone()
        };
        if let Some(ext) = external
            && let Some(desc) = ext.resolve_interface(target_mod_id, name, min_version)
        {
            return Ok(desc);
        }
        Err(ScriptError::StaleHandle(format!(
            "interface '{target_mod_id}:{name}' is not registered"
        )))
    }

    fn call_interface(
        &self,
        caller: &ModIdentity,
        target_mod_id: &str,
        name: &str,
        expected_gen: u64,
        method: &str,
        args: Vec<HookValue>,
    ) -> Result<HookValue, ScriptError> {
        let (maybe_vm, external, remaining_ms) = {
            let mut state = self.state.lock();
            ensure_owner_live(&state, caller)?;
            let desc = state.interfaces.resolve(target_mod_id, name, None).ok();
            if let Some(desc) = desc {
                if desc.owner.generation.get() != expected_gen {
                    return Err(ScriptError::StaleHandle(format!(
                        "interface '{target_mod_id}:{name}' generation {expected_gen} was replaced by {}",
                        desc.owner.generation
                    )));
                }
                if !desc.methods.contains(method) {
                    return Err(ScriptError::InvocationFailed(format!(
                        "interface '{target_mod_id}:{name}' has no method '{method}'"
                    )));
                }
                let target = HookTargetId {
                    target_mod_id: target_mod_id.to_owned(),
                    symbol_path: format!("{name}.{method}"),
                };
                state.frames.push_frame(
                    target,
                    caller.clone(),
                    Some(Instant::now() + Duration::from_millis(CROSS_MOD_CHAIN_BUDGET_MS)),
                )?;
                let remaining_ms = state.frames.remaining_ms().map(|ms| ms.max(1) as u32);
                let vm = state.active_vms.remove(target_mod_id).ok_or_else(|| {
                    ScriptError::ReentryLimitExceeded {
                        max_depth: crate::config::MAX_CROSS_VM_REENTRY_DEPTH,
                    }
                })?;
                (Some((vm, desc.owner)), None, remaining_ms)
            } else if let Some(ext) = state.external_cross_mod.clone() {
                let target = HookTargetId {
                    target_mod_id: target_mod_id.to_owned(),
                    symbol_path: format!("{name}.{method}"),
                };
                state.frames.push_frame(
                    target,
                    caller.clone(),
                    Some(Instant::now() + Duration::from_millis(CROSS_MOD_CHAIN_BUDGET_MS)),
                )?;
                (None, Some(ext), None)
            } else {
                return Err(ScriptError::StaleHandle(format!(
                    "interface '{target_mod_id}:{name}' is no longer active"
                )));
            }
        };
        let _frame_guard = FramePopGuard { state: &self.state };

        if let Some((mut vm, owner)) = maybe_vm {
            let res = vm.call_interface_method(name, method, args, remaining_ms);
            let mut state = self.state.lock();
            if state.shutting_down
                || state.active_generations.get(&owner.mod_id) != Some(&owner.generation)
            {
                drop(state);
                let _ = retire_active_vm(vm);
            } else {
                state.active_vms.insert(owner.mod_id.clone(), vm);
            }
            return res;
        }

        if let Some(ext) = external {
            return ext.call_interface(caller, target_mod_id, name, method, args);
        }

        Err(ScriptError::StaleHandle(format!(
            "interface '{target_mod_id}:{name}' is unavailable"
        )))
    }

    fn alloc_proxy(
        &self,
        owner: &ModIdentity,
        fields: BTreeMap<String, HookValue>,
        frozen: bool,
    ) -> Result<ProxyHandle, ScriptError> {
        let mut state = self.state.lock();
        ensure_owner_live(&state, owner)?;
        let frame_id = state.frames.current().map_or(0, |f| f.frame_id);
        let key = state.arena.alloc_node(owner.clone(), frame_id, frozen)?;
        if let Some(node) = state.arena.get_mut(key) {
            node.fields = fields;
        }
        Ok(ProxyHandle {
            object_key: key,
            owner: owner.clone(),
        })
    }

    fn proxy_get(&self, handle: &ProxyHandle, field: &str) -> Result<HookValue, ScriptError> {
        let state = self.state.lock();
        ensure_owner_live(&state, &handle.owner)?;
        let node = state.arena.get(handle.object_key).ok_or_else(|| {
            ScriptError::StaleHandle("proxy object was retired or freed".into())
        })?;
        if &node.owner != &handle.owner {
            return Err(ScriptError::StaleHandle("proxy owner mismatch".into()));
        }
        Ok(node.fields.get(field).cloned().unwrap_or_else(HookValue::nil))
    }

    fn proxy_set(
        &self,
        handle: &ProxyHandle,
        field: &str,
        value: HookValue,
    ) -> Result<(), ScriptError> {
        let mut state = self.state.lock();
        ensure_owner_live(&state, &handle.owner)?;
        let node = state.arena.get_mut(handle.object_key).ok_or_else(|| {
            ScriptError::StaleHandle("proxy object was retired or freed".into())
        })?;
        if &node.owner != &handle.owner {
            return Err(ScriptError::StaleHandle("proxy owner mismatch".into()));
        }
        if node.frozen {
            return Err(ScriptError::PermissionDenied(
                "cannot mutate frozen cross-VM proxy".into(),
            ));
        }
        node.fields.insert(field.to_owned(), value);
        Ok(())
    }

    fn proxy_has(&self, handle: &ProxyHandle, field: &str) -> Result<bool, ScriptError> {
        let state = self.state.lock();
        ensure_owner_live(&state, &handle.owner)?;
        let node = state.arena.get(handle.object_key).ok_or_else(|| {
            ScriptError::StaleHandle("proxy object was retired or freed".into())
        })?;
        Ok(node.fields.contains_key(field))
    }

    fn proxy_keys(&self, handle: &ProxyHandle) -> Result<Vec<String>, ScriptError> {
        let state = self.state.lock();
        ensure_owner_live(&state, &handle.owner)?;
        let node = state.arena.get(handle.object_key).ok_or_else(|| {
            ScriptError::StaleHandle("proxy object was retired or freed".into())
        })?;
        Ok(node.fields.keys().cloned().collect())
    }

    fn proxy_snapshot(
        &self,
        handle: &ProxyHandle,
    ) -> Result<BTreeMap<String, HookValue>, ScriptError> {
        let state = self.state.lock();
        ensure_owner_live(&state, &handle.owner)?;
        let node = state.arena.get(handle.object_key).ok_or_else(|| {
            ScriptError::StaleHandle("proxy object was retired or freed".into())
        })?;
        Ok(node.fields.clone())
    }

    fn retire_proxy(&self, handle: &ProxyHandle) {
        let mut state = self.state.lock();
        if let Some(node) = state.arena.get(handle.object_key)
            && &node.owner == &handle.owner
        {
            let fid = node.dispatch_frame_id;
            if fid != 0 {
                state.arena.retire_frame(fid);
            }
        }
    }
}
