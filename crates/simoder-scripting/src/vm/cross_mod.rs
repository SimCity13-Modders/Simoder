//! Synchronous cross-mod collaboration contracts (`CrossModHost` and `ExternalCrossModBridge`)
//! connecting isolated Luau and QuickJS VMs through proxy arenas, event buses, and
//! interface registries.

use std::collections::BTreeMap;

use crate::events::{EventEmitOutcome, EventKey, EventSchema};
use crate::hooks::{HookValue, ProxyHandle};
use crate::interfaces::InterfaceDescriptor;
use crate::types::{ModIdentity, ScriptError};

/// Host-owned cross-mod coordinator injected into [`crate::vm::HostBridge`] by [`crate::ScriptScheduler`].
pub trait CrossModHost: Send + Sync {
    /// Register a namespaced custom event owned by `owner`.
    fn register_event(
        &self,
        owner: &ModIdentity,
        event_name: &str,
        schema: EventSchema,
    ) -> Result<EventKey, ScriptError>;

    /// Subscribe `subscriber` to `key` with a VM-local `callback_id` and return an opaque token.
    fn subscribe_event(
        &self,
        subscriber: &ModIdentity,
        key: &EventKey,
        callback_id: String,
    ) -> Result<u64, ScriptError>;

    /// Unsubscribe `sub_token` owned by `subscriber`.
    fn unsubscribe_event(
        &self,
        subscriber: &ModIdentity,
        sub_token: u64,
    ) -> Result<(), ScriptError>;

    /// Emit `payload` for `key`, synchronously invoking subscribers in deterministic load order.
    fn emit_event(
        &self,
        emitter: &ModIdentity,
        key: &EventKey,
        payload: HookValue,
    ) -> Result<EventEmitOutcome, ScriptError>;

    /// Register a versioned callable interface owned by `owner`.
    fn register_interface(
        &self,
        owner: &ModIdentity,
        name: &str,
        version: u32,
        methods: Vec<String>,
    ) -> Result<(), ScriptError>;

    /// Resolve an active interface by `(target_mod_id, name)` with optional minimum version.
    fn resolve_interface(
        &self,
        target_mod_id: &str,
        name: &str,
        min_version: Option<u32>,
    ) -> Result<InterfaceDescriptor, ScriptError>;

    /// Synchronously invoke `method` on `target_mod_id:name` (pinned to `expected_gen`).
    fn call_interface(
        &self,
        caller: &ModIdentity,
        target_mod_id: &str,
        name: &str,
        expected_gen: u64,
        method: &str,
        args: Vec<HookValue>,
    ) -> Result<HookValue, ScriptError>;

    /// Allocate a mutable proxy node in the host [`crate::vm::cross_vm::ProxyArena`] for the active frame.
    fn alloc_proxy(
        &self,
        owner: &ModIdentity,
        fields: BTreeMap<String, HookValue>,
        frozen: bool,
    ) -> Result<ProxyHandle, ScriptError>;

    /// Read `field` from a live [`ProxyHandle`].
    fn proxy_get(&self, handle: &ProxyHandle, field: &str) -> Result<HookValue, ScriptError>;

    /// Mutate `field` on a live [`ProxyHandle`].
    fn proxy_set(
        &self,
        handle: &ProxyHandle,
        field: &str,
        value: HookValue,
    ) -> Result<(), ScriptError>;

    /// Check whether `field` exists on a live [`ProxyHandle`].
    fn proxy_has(&self, handle: &ProxyHandle, field: &str) -> Result<bool, ScriptError>;

    /// List all keys on a live [`ProxyHandle`].
    fn proxy_keys(&self, handle: &ProxyHandle) -> Result<Vec<String>, ScriptError>;

    /// Snapshot all fields of a live [`ProxyHandle`] (used to sync back caller objects).
    fn proxy_snapshot(
        &self,
        handle: &ProxyHandle,
    ) -> Result<BTreeMap<String, HookValue>, ScriptError>;

    /// Retire a proxy node allocated by `alloc_proxy` once the caller's sync completes.
    fn retire_proxy(&self, handle: &ProxyHandle);

    /// Re-enter `owner`'s isolated VM for one native seam hook callback.
    ///
    /// Implementations must fail closed when the VM is retired or already busy on this
    /// thread; a hook callback is never queued or run on another VM.
    fn invoke_native_hook(
        &self,
        owner: &ModIdentity,
        callback_id: &str,
    ) -> Result<(), ScriptError> {
        let _ = (owner, callback_id);
        Err(ScriptError::SchedulerError(
            "native seam hook callback re-entry is unavailable in this host".into(),
        ))
    }
}

/// Optional external dispatcher allowing [`crate::ScriptScheduler`] to interoperate with
/// host-managed VMs outside the scheduler (such as `Simoder-Base` Luau mods).
pub trait ExternalCrossModBridge: Send + Sync {
    /// Resolve an interface owned by an external runtime.
    fn resolve_interface(
        &self,
        target_mod_id: &str,
        name: &str,
        min_version: Option<u32>,
    ) -> Option<InterfaceDescriptor>;

    /// Invoke a method on an external interface.
    fn call_interface(
        &self,
        caller: &ModIdentity,
        target_mod_id: &str,
        name: &str,
        method: &str,
        args: Vec<HookValue>,
    ) -> Result<HookValue, ScriptError>;

    /// Deliver an event callback to an external subscriber.
    fn deliver_event(
        &self,
        subscriber: &ModIdentity,
        callback_id: &str,
        payload: &HookValue,
    ) -> Result<Option<HookValue>, ScriptError>;
}
