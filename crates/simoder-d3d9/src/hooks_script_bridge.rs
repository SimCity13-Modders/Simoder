#![forbid(unsafe_code)]

//! Host adapter exposing the loader's native seam-hook registry to script VMs (TS/JS).
//!
//! One [`GlobalSeamHooksHost`] is attached to the script scheduler. It owns no state besides
//! checked `GetFunction` handles; every registration, ordering decision, fixed-base refusal and
//! invocation frame stays in [`crate::hooks::global_hook_registry`]. Callbacks re-enter their
//! isolated JS VM through the scheduler and fail closed while that VM is busy or retired.

use std::collections::BTreeMap;
use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use parking_lot::Mutex;
use simoder_scripting::ModIdentity;
use simoder_scripting::native_hooks::{
    SeamHookCallback, SeamHookFrame, SeamHookKind, SeamHookRecord, SeamHookValue, SeamHooksHost,
    SeamTargetInfo, SeamTargetInspection,
};

use crate::hooks::{
    ArgAccess, CallbackOutcome, EngineSeam, FunctionHandle, HookCallback, HookContext,
    HookDescriptor, HookFault, HookFrame, HookId, HookKind, HookOwner, OwnerOrigin,
    TargetDescriptor, resolve_target_name, resolve_target_or_seam, target_descriptor,
};
use crate::hooks_abi;

/// Process-wide seam-hook host handed to the script scheduler.
pub(crate) struct GlobalSeamHooksHost {
    functions: Mutex<BTreeMap<(String, u64, u64), FunctionHandle>>,
    next_function: AtomicU64,
}

impl GlobalSeamHooksHost {
    /// Create an empty host; registered hooks live in the process-wide registry.
    pub(crate) fn new() -> Self {
        Self {
            functions: Mutex::new(BTreeMap::new()),
            next_function: AtomicU64::new(1),
        }
    }

    fn registry() -> &'static crate::hooks::HookRegistry {
        crate::hooks::global_hook_registry()
    }

    fn hook_owner(owner: &ModIdentity) -> Result<HookOwner, String> {
        HookOwner::with_origin(
            owner.mod_id.clone(),
            owner.generation.get(),
            OwnerOrigin::Script,
        )
        .map_err(|error| error.to_string())
    }

    fn register(
        &self,
        owner: &ModIdentity,
        target: &str,
        key: &str,
        priority: i32,
        callback: Arc<dyn SeamHookCallback>,
        kind: HookKind,
    ) -> Result<SeamHookRecord, String> {
        let hook_owner = Self::hook_owner(owner)?;
        let descriptor = resolve_target_or_seam(target)?;
        let callback: Arc<dyn HookCallback> = Arc::new(SeamScriptCallback { callback });
        let descriptor = HookDescriptor {
            seam: descriptor.seam,
            kind,
            owner: hook_owner,
            key: Some(key.to_owned()),
            priority,
            callback: Some(callback),
        };
        let record = Self::registry()
            .install(descriptor)
            .map_err(|error| error.to_string())?;
        Ok(hooks_abi::hook_record(&record))
    }
}

impl SeamHooksHost for GlobalSeamHooksHost {
    fn targets(&self) -> Vec<String> {
        crate::hooks::hookable_target_ids()
            .into_iter()
            .map(|target| target.as_str().to_owned())
            .collect()
    }

    fn describe(&self, target: &str) -> Result<SeamTargetInfo, String> {
        resolve_target_or_seam(target).map(hooks_abi::target_info)
    }

    fn is_ready(&self, target_or_seam: &str) -> Result<bool, String> {
        if let Some(target) = resolve_target_name(target_or_seam) {
            return Ok(crate::hooks::slot_hooks::is_seam_ready(target.seam));
        }
        let seam = EngineSeam::from_str(target_or_seam.trim())
            .map_err(|_| format!("unknown seam or target '{target_or_seam}'"))?;
        Ok(crate::hooks::slot_hooks::is_seam_ready(seam))
    }

    fn pre(
        &self,
        owner: &ModIdentity,
        target: &str,
        key: &str,
        priority: i32,
        callback: Arc<dyn SeamHookCallback>,
    ) -> Result<SeamHookRecord, String> {
        self.register(owner, target, key, priority, callback, HookKind::Pre)
    }

    fn post(
        &self,
        owner: &ModIdentity,
        target: &str,
        key: &str,
        priority: i32,
        callback: Arc<dyn SeamHookCallback>,
    ) -> Result<SeamHookRecord, String> {
        self.register(owner, target, key, priority, callback, HookKind::Post)
    }

    fn override_hook(
        &self,
        owner: &ModIdentity,
        target: &str,
        key: &str,
        priority: i32,
        callback: Arc<dyn SeamHookCallback>,
    ) -> Result<SeamHookRecord, String> {
        self.register(owner, target, key, priority, callback, HookKind::Override)
    }

    fn remove(&self, owner: &ModIdentity, id: u64) -> Result<(), String> {
        let hook_owner = Self::hook_owner(owner)?;
        Self::registry()
            .uninstall(HookId::from_raw(id), &hook_owner)
            .map_err(|error| error.to_string())
    }

    fn list(&self, target: Option<&str>) -> Result<Vec<SeamHookRecord>, String> {
        let records = match target {
            Some(name) => {
                let target = resolve_target_or_seam(name)?;
                Self::registry().hooks_for_target(target.id)
            }
            None => Self::registry().list(),
        };
        Ok(records.iter().map(hooks_abi::hook_record).collect())
    }

    fn inspect(&self, target: &str) -> Result<SeamTargetInspection, String> {
        let descriptor = resolve_target_or_seam(target)?;
        let inspection = Self::registry().inspect_target(descriptor.id);
        Ok(hooks_abi::target_inspection(descriptor, &inspection))
    }

    fn get_function(&self, owner: &ModIdentity, target: &str) -> Result<u64, String> {
        let hook_owner = Self::hook_owner(owner)?;
        let descriptor = resolve_target_or_seam(target)?;
        if !descriptor.is_callable() {
            return Err(format!("target '{}' has no callable body", descriptor.id));
        }
        // A receiver pointer is only available as an opaque handle bound to an active invocation
        // frame; `GetFunction` has no such token, so targets with an implicit `this` are refused
        // instead of accepting a caller-fabricated address.
        if descriptor.signature.has_implicit_this {
            return Err(format!(
                "target '{}' has an implicit receiver; GetFunction is unavailable for it (use next() inside a hook callback)",
                descriptor.id
            ));
        }
        let handle = Self::registry()
            .get_function(descriptor.id, &hook_owner)
            .map_err(|error| error.to_string())?;
        let id = self.next_function.fetch_add(1, Ordering::Relaxed);
        self.functions
            .lock()
            .insert((owner.mod_id.clone(), owner.generation.get(), id), handle);
        Ok(id)
    }

    fn invoke_function(
        &self,
        owner: &ModIdentity,
        handle: u64,
        args: &[SeamHookValue],
    ) -> Result<Option<SeamHookValue>, String> {
        let key = (owner.mod_id.clone(), owner.generation.get(), handle);
        let function = self
            .functions
            .lock()
            .get(&key)
            .cloned()
            .ok_or_else(|| format!("GetFunction handle {handle} is unknown or retired"))?;
        let target = target_descriptor(function.target)
            .ok_or_else(|| format!("target '{}' is no longer catalogued", function.target))?;
        let hook_owner = Self::hook_owner(owner)?;
        if function.caller != hook_owner {
            return Err("GetFunction handle is owned by another generation".into());
        }
        if target.signature.has_implicit_this {
            return Err(format!(
                "target '{}' has an implicit receiver; GetFunction is unavailable for it",
                target.id
            ));
        }
        if args
            .iter()
            .any(|value| matches!(value, SeamHookValue::Ptr(_)))
        {
            return Err("GetFunction arguments cannot carry pointer values".into());
        }
        let expected = target.signature.args.len();
        if args.len() != expected {
            return Err(format!(
                "target '{}' expects {expected} argument(s), got {}",
                target.id,
                args.len()
            ));
        }
        let mut native_args = Vec::with_capacity(expected);
        for (offset, spec) in target.signature.args.iter().enumerate() {
            native_args.push(hooks_abi::seam_to_native(args[offset], spec.ty)?);
        }
        let frame = HookFrame::new(target, 0, native_args).map_err(|error| error.to_string())?;
        let outcome = Self::registry().invoke_function(&function, frame);
        if let Some(fault) = outcome.fatal {
            return Err(format!("GetFunction invocation failed: {fault}"));
        }
        Ok(outcome.frame.get_return().map(hooks_abi::native_to_seam))
    }

    fn uninstall_owner(&self, mod_id: &str) {
        let _ = Self::registry().uninstall_owner(mod_id);
        self.functions
            .lock()
            .retain(|(owner, _, _), _| owner != mod_id);
    }

    fn uninstall_generation(&self, mod_id: &str, generation: u64) {
        let _ = Self::registry().uninstall_generation(mod_id, generation);
        self.functions
            .lock()
            .retain(|(owner, registered, _), _| owner != mod_id || *registered != generation);
    }
}

/// Bridges one registered script callback into the loader's [`HookCallback`] contract.
struct SeamScriptCallback {
    callback: Arc<dyn SeamHookCallback>,
}

impl HookCallback for SeamScriptCallback {
    fn invoke(&self, _kind: HookKind, ctx: &mut HookContext) -> Result<CallbackOutcome, HookFault> {
        let frame = Arc::new(ScriptFrameAdapter {
            handle: ctx.handle(),
        });
        let callback = Arc::clone(&self.callback);
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| callback.invoke(frame)))
            .map_err(|_| HookFault::Callback("script hook callback panicked".into()))?
            .map_err(HookFault::Callback)?;
        Ok(CallbackOutcome::Continue)
    }
}

/// [`SeamHookFrame`] implementation backed by the loader's per-thread invocation frame handle.
struct ScriptFrameAdapter {
    handle: crate::hooks::FrameHandle,
}

impl ScriptFrameAdapter {
    fn target(&self) -> &'static TargetDescriptor {
        self.handle.target()
    }
}

impl SeamHookFrame for ScriptFrameAdapter {
    fn kind(&self) -> SeamHookKind {
        match self.handle.kind() {
            HookKind::Pre => SeamHookKind::Pre,
            HookKind::Override => SeamHookKind::Override,
            _ => SeamHookKind::Post,
        }
    }

    fn target_id(&self) -> String {
        self.target().id.as_str().to_owned()
    }

    fn has_self(&self) -> bool {
        self.target().layout.is_some() || self.handle.this() != 0
    }

    fn has_field(&self, name: &str) -> bool {
        self.target()
            .layout
            .is_some_and(|layout| layout.field(name).is_some())
    }

    fn returns_value(&self) -> bool {
        self.target().return_type().is_some()
    }

    fn arg_count(&self) -> usize {
        self.handle.arg_count()
    }

    fn arg_name(&self, index: usize) -> Option<&'static str> {
        self.handle.arg_name(index)
    }

    fn arg_index(&self, name: &str) -> Option<usize> {
        self.handle.arg_index(name)
    }

    fn arg_access(&self, index: usize) -> Option<&'static str> {
        self.target()
            .signature
            .args
            .get(index)
            .map(|arg| arg.access.name())
    }

    fn get_arg(&self, index: usize) -> Result<SeamHookValue, String> {
        self.handle
            .get_arg(index)
            .map(hooks_abi::native_to_seam)
            .map_err(|error| error.to_string())
    }

    fn set_arg(&self, index: usize, value: SeamHookValue) -> Result<(), String> {
        let Some(arg) = self.target().signature.args.get(index) else {
            return Err("hook argument index is out of range".into());
        };
        if arg.access != ArgAccess::ReadWrite {
            return Err(format!("hook argument '{}' is read-only", arg.name));
        }
        let native = hooks_abi::seam_to_native(value, arg.ty)?;
        self.handle
            .set_arg(index, native)
            .map_err(|error| error.to_string())
    }

    fn get_return(&self) -> Result<Option<SeamHookValue>, String> {
        Ok(self.handle.get_return().map(hooks_abi::native_to_seam))
    }

    fn set_return(&self, value: SeamHookValue) -> Result<(), String> {
        let expected = self
            .target()
            .return_type()
            .ok_or_else(|| "target has no return value".to_owned())?;
        let native = hooks_abi::seam_to_native(value, expected)?;
        self.handle
            .set_return(native)
            .map_err(|error| error.to_string())
    }

    fn block(&self) -> Result<(), String> {
        self.handle.block().map_err(|error| error.to_string())
    }

    fn next(&self) -> Result<Option<SeamHookValue>, String> {
        self.handle
            .next()
            .map(|value| value.map(hooks_abi::native_to_seam))
            .map_err(|error| error.to_string())
    }

    fn get_field(&self, name: &str) -> Result<SeamHookValue, String> {
        self.handle
            .get_field(name)
            .map(hooks_abi::native_to_seam)
            .map_err(|error| error.to_string())
    }

    fn set_field(&self, name: &str, value: SeamHookValue) -> Result<(), String> {
        let field = self
            .target()
            .layout
            .and_then(|layout| layout.field(name))
            .ok_or_else(|| format!("unknown self field '{name}'"))?;
        let native = hooks_abi::seam_to_native(value, field.ty)?;
        self.handle
            .set_field(name, native)
            .map_err(|error| error.to_string())
    }
}

/// Resolve a canonical target or alias, keeping the unused import visible for tests.
#[cfg(test)]
fn test_target(name: &str) -> &'static TargetDescriptor {
    resolve_target_name(name).expect("catalogue target")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_info_lookup_and_registry_are_reachable() {
        assert_eq!(
            test_target("cZoningGrid.Init").id.as_str(),
            "cZoningGrid.Init"
        );
        assert!(resolve_target_or_seam("trafficEntryLaneChoice").is_ok());
        let _ = GlobalSeamHooksHost::new().targets();
    }
}

#[cfg(all(test, windows))]
#[path = "hooks_script_bridge_tests.rs"]
mod js_tests;
