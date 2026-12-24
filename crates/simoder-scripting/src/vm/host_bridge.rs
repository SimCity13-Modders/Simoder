//! Shared host API backend (`HostBridge`), RAII callback/import guards, and argument validators
//! shared between the Luau (`mlua`) and JavaScript (`rquickjs`) script runtimes.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Instant;

use parking_lot::Mutex;
use simoder_core::{Tgi, normalize_contained_posix_path};
use simoder_formats::{
    BuildingInstanceSnapshot, PropErrorCode, PropObservation, PropResourceInspection, PropScope,
};

use super::prop_codec::{self, prop_error};
use crate::vm::cross_mod::CrossModHost;

use crate::config::{
    MAX_BUFFERED_LOGS, MAX_DELAYED_CALLS_PER_OWNER, MAX_DIAGNOSTIC_BYTES, MAX_LOG_MESSAGE_BYTES,
    MAX_PROP_COMMANDS_PER_CALLBACK,
};
use crate::delayed_calls::{DelayClock, DelayedCallPolicyOnNoCity};
use crate::engine_events::{
    DeferredEngineEvents, EngineEventId, all_engine_event_ids, supported_engine_event,
};
use crate::hooks::HookValue;
use crate::types::{
    ModIdentity, PropCommandAction, PropHostAccess, PropertyAlias, ScriptCapability,
    ScriptDefinition, ScriptError, ScriptLanguage, ScriptPatchCommand, ScriptRuntimeState,
};

/// Buffered delayed-call mutation emitted by a script callback for scheduler application.
#[derive(Debug, Clone)]
pub enum DelayedCallCommand {
    /// Schedule or replace a delayed call owned by the active mod generation.
    Schedule {
        /// Caller-chosen timer identifier scoped to the owning mod.
        call_id: String,
        /// Non-negative finite delay in seconds.
        delay_seconds: f64,
        /// Real or simulation clock domain.
        clock: DelayClock,
        /// Behavior when no city is loaded.
        on_no_city: DelayedCallPolicyOnNoCity,
        /// Structured payload copied into scheduler storage.
        payload: HookValue,
    },
    /// Cancel a pending delayed call by identifier.
    Cancel {
        /// Caller-chosen timer identifier scoped to the owning mod.
        call_id: String,
    },
}

/// Typed property argument accepted by `simoder.props` (`numeric u32`, hex string, or catalog alias).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PropertyKey {
    /// Exact numeric 32-bit FNV-1 property hash.
    Numeric(u32),
    /// String alias name (or `0x`-prefixed hexadecimal ID).
    Text(String),
}

/// One atomic batch entry accepted by [`HostBridge::queue_prop_batch`].
#[derive(Debug, Clone, PartialEq)]
pub struct PropBatchCommand {
    /// Resource TGI string or declared resource alias.
    pub resource: String,
    /// Numeric hash, hex string, or declared property alias.
    pub property: PropertyKey,
    /// Typed set or clear action.
    pub action: PropCommandAction,
}

pub(crate) struct HostBridgeMutableState {
    pub(crate) runtime_state: ScriptRuntimeState,
    pub(crate) logs: Vec<String>,
    pub(crate) dropped_logs: u64,
    pub(crate) commands: Vec<ScriptPatchCommand>,
    pub(crate) delayed_calls: Vec<DelayedCallCommand>,
    pub(crate) loading_modules: BTreeSet<String>,
    pub(crate) in_disable: bool,
}

/// Shared host API backend backing both Luau (`mlua`) and JavaScript (`rquickjs`) mod VMs.
pub struct HostBridge {
    pub(crate) assets: Arc<crate::ScriptAssets>,
    pub(crate) identity: ModIdentity,
    pub(crate) language: ScriptLanguage,
    pub(crate) bootstrap_base: bool,
    pub(crate) default_source_origin: &'static str,
    pub(crate) host_access: PropHostAccess,
    pub(crate) budget_bytes: usize,
    pub(crate) modules: BTreeMap<String, String>,
    pub(crate) resource_aliases: BTreeMap<String, Tgi>,
    pub(crate) property_aliases: BTreeMap<String, PropertyAlias>,
    started_at: Instant,
    cross_mod: Mutex<Option<Arc<dyn CrossModHost>>>,
    mod_settings: Mutex<Option<Arc<dyn crate::vm::settings::ModSettingsHost>>>,
    native_hooks: Mutex<Option<Arc<dyn crate::native_hooks::SeamHooksHost>>>,
    pub(crate) renderer_host: Mutex<Option<Arc<dyn crate::vm::api_extensions::RendererHost>>>,
    pub(crate) ui_actions_host: Mutex<Option<Arc<dyn crate::vm::api_extensions::UiActionsHost>>>,
    pub(crate) pending_ui_actions: Mutex<BTreeSet<String>>,
    pub(crate) engine_events: Mutex<DeferredEngineEvents<ModIdentity, ()>>,
    pub(crate) engine_support: Mutex<fn(EngineEventId) -> bool>,
    pub(crate) mutable: Mutex<HostBridgeMutableState>,
}

impl HostBridge {
    /// Construct a new [`HostBridge`] in [`ScriptRuntimeState::Staged`] state.
    pub fn new(
        identity: ModIdentity,
        definition: &ScriptDefinition,
        host_access: PropHostAccess,
        default_source_origin: &'static str,
    ) -> Result<Arc<Self>, ScriptError> {
        definition.validate()?;
        let mut modules =
            BTreeMap::from([(definition.entry.clone(), definition.entry_code.clone())]);
        for module in &definition.modules {
            if modules
                .insert(module.path.clone(), module.code.clone())
                .is_some()
            {
                return Err(ScriptError::ModuleError(format!(
                    "duplicate module definition '{}'",
                    module.path
                )));
            }
        }
        Ok(Arc::new(Self {
            assets: definition.assets.clone(),
            identity,
            language: definition.language,
            bootstrap_base: definition.bootstrap_base,
            default_source_origin,
            host_access,
            budget_bytes: definition.limits.memory_bytes,
            modules,
            resource_aliases: definition.resource_aliases.clone(),
            property_aliases: definition.property_aliases.clone(),
            started_at: Instant::now(),
            cross_mod: Mutex::new(None),
            mod_settings: Mutex::new(None),
            native_hooks: Mutex::new(None),
            renderer_host: Mutex::new(None),
            ui_actions_host: Mutex::new(None),
            pending_ui_actions: Mutex::new(BTreeSet::new()),
            engine_events: Mutex::default(),
            engine_support: Mutex::new(|_| false),
            mutable: Mutex::new(HostBridgeMutableState {
                runtime_state: ScriptRuntimeState::Staged,
                logs: Vec::new(),
                dropped_logs: 0,
                commands: Vec::new(),
                delayed_calls: Vec::new(),
                loading_modules: BTreeSet::new(),
                in_disable: false,
            }),
        }))
    }

    /// Elapsed monotonic wall seconds since VM creation (`simoder.time()`).
    pub fn elapsed_seconds(&self) -> f64 {
        self.started_at.elapsed().as_secs_f64()
    }

    /// Bind the scheduler-owned [`CrossModHost`] coordinator to this bridge.
    pub fn set_cross_mod_host(&self, host: Arc<dyn CrossModHost>) {
        *self.cross_mod.lock() = Some(host);
    }

    /// Borrow the bound [`CrossModHost`] or return an explicit unavailability error.
    pub fn cross_mod_host(&self) -> Result<Arc<dyn CrossModHost>, ScriptError> {
        self.cross_mod.lock().clone().ok_or_else(|| {
            ScriptError::EventError("cross-mod host is unavailable in this VM".into())
        })
    }

    /// Bind the per-mod settings host to this VM (set before VM spawn).
    pub fn set_mod_settings_host(
        &self,
        host: Option<Arc<dyn crate::vm::settings::ModSettingsHost>>,
    ) {
        *self.mod_settings.lock() = host;
    }

    fn active_settings_host(
        &self,
    ) -> Result<Arc<dyn crate::vm::settings::ModSettingsHost>, ScriptError> {
        {
            let state = self.mutable.lock();
            if state.in_disable
                || matches!(
                    state.runtime_state,
                    ScriptRuntimeState::Stopped { .. } | ScriptRuntimeState::Faulted(_)
                )
            {
                return Err(ScriptError::RuntimeClosed(
                    "mod settings unavailable after disable or retirement".into(),
                ));
            }
        }
        self.mod_settings.lock().clone().ok_or_else(|| {
            ScriptError::EventError("mod settings host is unavailable in this VM".into())
        })
    }

    /// Read this mod's settings object.
    pub fn settings_get(&self) -> Result<simoder_formats::ModSettingsObject, ScriptError> {
        let host = self.active_settings_host()?;
        host.get(&self.identity)
    }

    /// Replace this mod's settings object.
    pub fn settings_set(
        &self,
        values: &simoder_formats::ModSettingsObject,
    ) -> Result<(), ScriptError> {
        let host = self.active_settings_host()?;
        host.set(&self.identity, values)
    }

    /// Merge a patch into this mod's settings object.
    pub fn settings_patch(
        &self,
        patch: &simoder_formats::ModSettingsObject,
    ) -> Result<simoder_formats::ModSettingsObject, ScriptError> {
        let host = self.active_settings_host()?;
        host.patch(&self.identity, patch)
    }

    /// Reset this mod's settings to defaults.
    pub fn settings_reset(&self) -> Result<bool, ScriptError> {
        let host = self.active_settings_host()?;
        host.reset(&self.identity)
    }

    /// Bind the loader-owned native seam-hook host to this VM (set before VM spawn).
    pub fn set_native_seam_hooks(&self, host: Option<Arc<dyn crate::native_hooks::SeamHooksHost>>) {
        *self.native_hooks.lock() = host;
    }

    /// Borrow the bound native seam-hook host, or `None` when this VM exposes no native seams.
    pub fn native_seam_hooks(&self) -> Option<Arc<dyn crate::native_hooks::SeamHooksHost>> {
        self.native_hooks.lock().clone()
    }

    /// List the semantic notifications available to this mod.
    pub(crate) fn engine_event_names(&self) -> Vec<&'static str> {
        let supports = *self.engine_support.lock();
        all_engine_event_ids()
            .iter()
            .copied()
            .filter(|id| supports(*id))
            .map(EngineEventId::as_str)
            .collect()
    }

    /// Reserve a callback token for the current VM generation.
    pub(crate) fn subscribe_engine_event(&self, name: &str) -> Result<u64, ScriptError> {
        let supports = *self.engine_support.lock();
        let event = supported_engine_event(name, supports)?;
        let state = self.mutable.lock();
        if state.in_disable
            || !matches!(
                state.runtime_state,
                ScriptRuntimeState::Staged | ScriptRuntimeState::Running
            )
        {
            return Err(ScriptError::StaleHandle(
                "engine subscription owner is retired".into(),
            ));
        }
        self.engine_events
            .lock()
            .subscribe_script(self.identity.clone(), event, ())
    }

    /// Remove exactly one live callback token belonging to this VM.
    pub(crate) fn unsubscribe_engine_event(&self, token: u64) -> bool {
        self.engine_events
            .lock()
            .unsubscribe_script(&self.identity, token)
    }

    /// Record a bounded `simoder.log(message)` entry (`<= 2048 B`, buffering up to `128`).
    pub fn log_message(&self, message: &str) -> Result<(), ScriptError> {
        if message.len() > MAX_LOG_MESSAGE_BYTES {
            return Err(ScriptError::SandboxViolation(format!(
                "Simoder log message exceeds {MAX_LOG_MESSAGE_BYTES} bytes"
            )));
        }
        let mut state = self.mutable.lock();
        if state.logs.len() < MAX_BUFFERED_LOGS {
            state.logs.push(message.to_string());
        } else {
            state.dropped_logs = state.dropped_logs.saturating_add(1);
        }
        Ok(())
    }

    /// Query `simoder.hasCapability(name)` against this VM's language and bound host.
    pub fn has_capability(&self, name: &str) -> bool {
        let Ok(cap) = name.parse::<ScriptCapability>() else {
            return false;
        };
        match cap {
            ScriptCapability::ScriptLuau => self.language == ScriptLanguage::Luau,
            ScriptCapability::ScriptJavaScript => self.language == ScriptLanguage::JavaScript,
            ScriptCapability::ScriptLifecycle | ScriptCapability::ScriptLog => true,
            ScriptCapability::GamePropsFloat => matches!(
                self.host_access,
                PropHostAccess::Preparation | PropHostAccess::Attached { .. }
            ),
            ScriptCapability::GamePropsRead => matches!(
                &self.host_access,
                PropHostAccess::Attached { policy, .. } if policy.can_read
            ),
            ScriptCapability::GamePropsWrite => match &self.host_access {
                PropHostAccess::Preparation => true,
                PropHostAccess::Attached { policy, .. } => policy.can_write,
                PropHostAccess::Detached => false,
            },
            ScriptCapability::GamePropsInstance => {
                matches!(self.host_access, PropHostAccess::Attached { .. })
            }
            ScriptCapability::RendererShader => self
                .renderer_host
                .lock()
                .as_ref()
                .is_some_and(|host| host.has_renderer_capability(&self.identity.mod_id)),
        }
    }

    /// Read one typed PROP observation for `resource`/`property` at `scope`.
    pub fn get_prop(
        &self,
        resource: &str,
        property: PropertyKey,
        scope: &PropScope,
        live: bool,
    ) -> Result<Option<PropObservation>, ScriptError> {
        self.reject_bootstrap_prop_api()?;
        prop_codec::validate_supported_scope(scope)?;
        let observer = self.read_observer()?;
        let (target, property_id, symbol_origin) = prop_codec::resolve_prop_target(
            &self.resource_aliases,
            &self.property_aliases,
            resource,
            property,
        )?;
        let observation = observer.read_prop(target, property_id, scope, live)?;
        if let Some(observation) = observation.as_ref() {
            prop_codec::validate_symbol_read_type(symbol_origin.as_ref(), &observation.value)?;
        }
        Ok(observation)
    }

    /// Inspect one PROP resource's typed property catalog through the attached host.
    pub fn inspect_prop_resource(
        &self,
        resource: &str,
    ) -> Result<Option<PropResourceInspection>, ScriptError> {
        self.reject_bootstrap_prop_api()?;
        let observer = self.read_observer()?;
        let target = prop_codec::resolve_prop_resource(&self.resource_aliases, resource)?;
        observer.inspect_resource(target)
    }

    /// List the latest read-only placed-building snapshots through the attached host.
    ///
    /// Requires `props.read` (`PermissionDenied` otherwise) and an attached host
    /// (`PropUnavailable` for detached or preparation hosts).
    pub fn list_prop_instances(&self) -> Result<Vec<BuildingInstanceSnapshot>, ScriptError> {
        self.reject_bootstrap_prop_api()?;
        match &self.host_access {
            PropHostAccess::Detached | PropHostAccess::Preparation => Err(prop_error(
                PropErrorCode::PropUnavailable,
                "Game PROP building instance feed is unavailable in this host",
            )),
            PropHostAccess::Attached { observer, policy } => {
                if !policy.can_read {
                    return Err(ScriptError::PermissionDenied(
                        "PermissionDenied: PROP read access is not granted by host policy".into(),
                    ));
                }
                observer.list_instances()
            }
        }
    }

    /// Enqueue one typed `set` or `clear` mutation for emission on successful callback completion.
    pub fn queue_prop_command(
        &self,
        resource: &str,
        property: PropertyKey,
        action: PropCommandAction,
    ) -> Result<(), ScriptError> {
        self.queue_prop_batch(&[PropBatchCommand {
            resource: resource.to_string(),
            property,
            action,
        }])
    }

    /// Atomically validate and enqueue an ordered batch of typed PROP mutations.
    ///
    /// If any entry fails validation, policy, quota, or state checks, no command is queued.
    pub fn queue_prop_batch(
        &self,
        commands: impl AsRef<[PropBatchCommand]>,
    ) -> Result<(), ScriptError> {
        let commands = commands.as_ref();
        self.reject_bootstrap_prop_api()?;
        self.require_write_access()?;
        if commands.len() > MAX_PROP_COMMANDS_PER_CALLBACK {
            return Err(prop_error(
                PropErrorCode::BatchLimitExceeded,
                format!("At most {MAX_PROP_COMMANDS_PER_CALLBACK} PROP commands per callback"),
            ));
        }
        self.check_write_state(commands.len())?;
        let mut prepared = Vec::with_capacity(commands.len());
        for command in commands {
            prepared.push(prop_codec::prepare_prop_command(
                command,
                &self.resource_aliases,
                &self.property_aliases,
                self.default_source_origin,
            )?);
        }
        let mut state = self.mutable.lock();
        if state.in_disable
            || matches!(
                state.runtime_state,
                ScriptRuntimeState::Faulted(_) | ScriptRuntimeState::Stopped { .. }
            )
        {
            return Err(prop_error(
                PropErrorCode::NotReady,
                "PROP writes are forbidden during onDisable or after retirement",
            ));
        }
        if state.commands.len() + prepared.len() > MAX_PROP_COMMANDS_PER_CALLBACK {
            return Err(prop_error(
                PropErrorCode::BatchLimitExceeded,
                format!("At most {MAX_PROP_COMMANDS_PER_CALLBACK} PROP commands per callback"),
            ));
        }
        state.commands.extend(prepared);
        Ok(())
    }

    /// Buffer a delayed-call schedule/replace request for the scheduler to apply after the callback.
    pub fn queue_delayed_call(
        &self,
        call_id: String,
        delay_seconds: f64,
        clock: DelayClock,
        on_no_city: DelayedCallPolicyOnNoCity,
        payload: HookValue,
    ) -> Result<(), ScriptError> {
        if call_id.trim().is_empty() {
            return Err(ScriptError::DelayedCallError(
                "delayed call ID must not be empty".into(),
            ));
        }
        if !delay_seconds.is_finite() || delay_seconds < 0.0 {
            return Err(ScriptError::DelayedCallError(format!(
                "invalid delayed call delay_seconds {delay_seconds}; expected finite >= 0.0"
            )));
        }
        let mut state = self.mutable.lock();
        if state.in_disable
            || matches!(
                state.runtime_state,
                ScriptRuntimeState::Faulted(_) | ScriptRuntimeState::Stopped { .. }
            )
        {
            return Err(ScriptError::DelayedCallError(
                "delayed calls are forbidden during onDisable or after retirement".into(),
            ));
        }
        if state.delayed_calls.len() >= MAX_DELAYED_CALLS_PER_OWNER {
            return Err(ScriptError::DelayedCallError(format!(
                "at most {MAX_DELAYED_CALLS_PER_OWNER} delayed call commands per callback"
            )));
        }
        state.delayed_calls.push(DelayedCallCommand::Schedule {
            call_id,
            delay_seconds,
            clock,
            on_no_city,
            payload,
        });
        Ok(())
    }

    /// Buffer a delayed-call cancellation for the scheduler to apply after the callback.
    pub fn queue_cancel_delayed_call(&self, call_id: String) -> Result<(), ScriptError> {
        if call_id.trim().is_empty() {
            return Err(ScriptError::DelayedCallError(
                "delayed call ID must not be empty".into(),
            ));
        }
        let mut state = self.mutable.lock();
        if state.in_disable
            || matches!(
                state.runtime_state,
                ScriptRuntimeState::Faulted(_) | ScriptRuntimeState::Stopped { .. }
            )
        {
            return Err(ScriptError::DelayedCallError(
                "delayed calls are forbidden during onDisable or after retirement".into(),
            ));
        }
        state
            .delayed_calls
            .push(DelayedCallCommand::Cancel { call_id });
        Ok(())
    }

    /// Reject PROP API use from the reserved bootstrap base runtime.
    fn reject_bootstrap_prop_api(&self) -> Result<(), ScriptError> {
        if self.bootstrap_base {
            Err(prop_error(
                PropErrorCode::PermissionDenied,
                "bootstrap runtime does not expose mod PROP APIs",
            ))
        } else {
            Ok(())
        }
    }

    /// Borrow the attached observer only when read policy permits.
    fn read_observer(&self) -> Result<Arc<dyn crate::types::PropObserver>, ScriptError> {
        match &self.host_access {
            PropHostAccess::Detached => Err(prop_error(
                PropErrorCode::PropUnavailable,
                "Game PROP API is unavailable in this host",
            )),
            PropHostAccess::Preparation => Err(prop_error(
                PropErrorCode::NotReady,
                "Live PROP reads are unavailable during preparation",
            )),
            PropHostAccess::Attached { observer, policy } => {
                if !policy.can_read {
                    return Err(ScriptError::PermissionDenied(
                        "PermissionDenied: PROP read access is not granted by host policy".into(),
                    ));
                }
                Ok(Arc::clone(observer))
            }
        }
    }

    /// Validate write access and policy without requiring a live callback state.
    fn require_write_access(&self) -> Result<(), ScriptError> {
        match &self.host_access {
            PropHostAccess::Detached => Err(prop_error(
                PropErrorCode::PropUnavailable,
                "PROP writes require an attached or preparation host",
            )),
            PropHostAccess::Preparation => Ok(()),
            PropHostAccess::Attached { policy, .. } => {
                if policy.can_write {
                    Ok(())
                } else {
                    Err(ScriptError::PermissionDenied(
                        "PermissionDenied: PROP write access is not granted by host policy".into(),
                    ))
                }
            }
        }
    }

    /// Verify callback state and remaining command quota for `additional` commands.
    fn check_write_state(&self, additional: usize) -> Result<(), ScriptError> {
        let state = self.mutable.lock();
        if state.in_disable
            || matches!(
                state.runtime_state,
                ScriptRuntimeState::Faulted(_) | ScriptRuntimeState::Stopped { .. }
            )
        {
            return Err(prop_error(
                PropErrorCode::NotReady,
                "PROP writes are forbidden during onDisable or after retirement",
            ));
        }
        if state.commands.len() + additional > MAX_PROP_COMMANDS_PER_CALLBACK {
            return Err(prop_error(
                PropErrorCode::BatchLimitExceeded,
                format!("At most {MAX_PROP_COMMANDS_PER_CALLBACK} PROP commands per callback"),
            ));
        }
        Ok(())
    }

    /// Resolve a relative `./` or `../` module reference inside in-memory `scripts/` modules.
    pub fn resolve_module_path(
        &self,
        caller_path: &str,
        requested: &str,
        extensions: &[&str],
        default_ext: &str,
    ) -> Result<String, ScriptError> {
        resolve_relative_module_path(
            &self.modules,
            caller_path,
            requested,
            extensions,
            default_ext,
        )
    }

    /// Enter cyclic import tracking for `module_path`, automatically unwinding on drop.
    pub fn begin_module_load(&self, module_path: &str) -> Result<ModuleLoadGuard<'_>, ScriptError> {
        if !self
            .mutable
            .lock()
            .loading_modules
            .insert(module_path.to_string())
        {
            return Err(ScriptError::ModuleError(format!(
                "cyclic module dependency involving '{module_path}'"
            )));
        }
        Ok(ModuleLoadGuard {
            bridge: self,
            path: module_path.to_string(),
        })
    }

    /// Checkpoint queued PROP and delayed-call commands before running a callback; rolls back automatically on error.
    pub fn begin_callback(&self) -> CallbackCommandGuard<'_> {
        let state = self.mutable.lock();
        CallbackCommandGuard {
            bridge: self,
            checkpoint: state.commands.len(),
            delayed_checkpoint: state.delayed_calls.len(),
            committed: false,
        }
    }

    /// Transition VM from [`ScriptRuntimeState::Staged`] to [`ScriptRuntimeState::Running`].
    pub fn commit(&self) -> Result<(), ScriptError> {
        {
            let state = self.mutable.lock();
            if !matches!(state.runtime_state, ScriptRuntimeState::Staged) {
                return Err(ScriptError::SchedulerError(format!(
                    "mod '{}' cannot commit from non-staged state {:?}",
                    self.identity.mod_id, state.runtime_state
                )));
            }
        }
        // Publish staged UI action requests before the VM becomes runnable so a commit failure
        // cannot leave the mod half-visible.
        self.flush_pending_ui_actions()?;
        self.mutable.lock().runtime_state = ScriptRuntimeState::Running;
        Ok(())
    }

    /// Mark VM faulted with a bounded diagnostic and clear unsubmitted PROP commands.
    pub fn mark_faulted(&self, diagnostic: &str) {
        let mut state = self.mutable.lock();
        state.commands.clear();
        state.delayed_calls.clear();
        state.runtime_state = ScriptRuntimeState::Faulted(truncate_diagnostic(diagnostic));
    }

    pub(crate) fn enter_disable(&self) -> bool {
        let mut state = self.mutable.lock();
        if matches!(state.runtime_state, ScriptRuntimeState::Stopped { .. }) {
            return false;
        }
        let was_committed = matches!(
            state.runtime_state,
            ScriptRuntimeState::Running | ScriptRuntimeState::Faulted(_)
        );
        state.in_disable = true;
        state.commands.clear();
        state.delayed_calls.clear();
        was_committed
    }

    pub(crate) fn finish_disable(&self, error: Option<String>) {
        let mut state = self.mutable.lock();
        state.in_disable = false;
        state.commands.clear();
        state.delayed_calls.clear();
        let diagnostic =
            error
                .map(|msg| truncate_diagnostic(&msg))
                .or_else(|| match &state.runtime_state {
                    ScriptRuntimeState::Faulted(existing) => Some(existing.clone()),
                    _ => None,
                });
        state.runtime_state = ScriptRuntimeState::Stopped { diagnostic };
    }

    /// Drain unread buffered log lines once committed or stopped.
    pub fn drain_logs(&self) -> Vec<String> {
        let mut state = self.mutable.lock();
        if matches!(state.runtime_state, ScriptRuntimeState::Staged) {
            return Vec::new();
        }
        std::mem::take(&mut state.logs)
    }

    /// Take pending PROP mutation commands emitted by completed callbacks.
    pub fn take_patch_commands(&self) -> Vec<ScriptPatchCommand> {
        let mut state = self.mutable.lock();
        if matches!(state.runtime_state, ScriptRuntimeState::Staged) {
            return Vec::new();
        }
        std::mem::take(&mut state.commands)
    }

    /// Take pending delayed-call commands emitted by completed callbacks.
    pub fn take_delayed_call_commands(&self) -> Vec<DelayedCallCommand> {
        let mut state = self.mutable.lock();
        if matches!(state.runtime_state, ScriptRuntimeState::Staged) {
            return Vec::new();
        }
        std::mem::take(&mut state.delayed_calls)
    }
}

/// RAII guard cleaning up an active module load path even when evaluation errors.
pub struct ModuleLoadGuard<'a> {
    bridge: &'a HostBridge,
    path: String,
}

impl Drop for ModuleLoadGuard<'_> {
    fn drop(&mut self) {
        self.bridge
            .mutable
            .lock()
            .loading_modules
            .remove(&self.path);
    }
}

/// RAII checkpoint guard truncating un-committed PROP and delayed-call commands back to entry length on error.
pub struct CallbackCommandGuard<'a> {
    bridge: &'a HostBridge,
    checkpoint: usize,
    delayed_checkpoint: usize,
    committed: bool,
}

impl CallbackCommandGuard<'_> {
    /// Retain commands written during this callback (called only on callback success).
    pub fn keep(mut self) {
        self.committed = true;
    }
}

impl Drop for CallbackCommandGuard<'_> {
    fn drop(&mut self) {
        if !self.committed {
            let mut state = self.bridge.mutable.lock();
            state.commands.truncate(self.checkpoint);
            state.delayed_calls.truncate(self.delayed_checkpoint);
        }
    }
}

/// Shared float64-to-uint32 exact integer validator used across Luau and JS PROP bindings.
pub(crate) fn validate_u32_number(num: f64) -> Result<u32, ScriptError> {
    if !num.is_finite() || num < 0.0 || num > f64::from(u32::MAX) || num.fract() != 0.0 {
        return Err(ScriptError::PropApiError(
            "Property ID must be exact uint32".into(),
        ));
    }
    Ok(num as u32)
}

/// Truncate diagnostics to [`MAX_DIAGNOSTIC_BYTES`] respecting UTF-8 char boundaries.
pub fn truncate_diagnostic(raw: &str) -> String {
    if raw.len() <= MAX_DIAGNOSTIC_BYTES {
        return raw.to_string();
    }
    let mut end = MAX_DIAGNOSTIC_BYTES;
    while end > 0 && !raw.is_char_boundary(end) {
        end -= 1;
    }
    raw[..end].to_string()
}

/// Parse standard 8-hex TGI or 16-hex authoring PROP instance spelling when high 32 bits are zero.
pub fn parse_script_tgi(raw: &str) -> Result<Tgi, ScriptError> {
    prop_codec::parse_prop_tgi(raw)
}

/// Normalize relative POSIX `require("./..." | "../...")` imports via `relative_path` without FS access.
pub fn resolve_relative_module_path(
    modules: &BTreeMap<String, String>,
    caller_path: &str,
    requested: &str,
    extensions: &[&str],
    default_ext: &str,
) -> Result<String, ScriptError> {
    if !requested.starts_with("./") && !requested.starts_with("../") {
        return Err(ScriptError::ModuleError(format!(
            "require expects a relative POSIX path starting with './' or '../' (got '{requested}')"
        )));
    }
    let caller_dir = caller_path.rsplit_once('/').map_or("", |(dir, _)| dir);
    let candidate_base = normalize_contained_posix_path(caller_dir, requested, "scripts/")
        .map_err(|err| ScriptError::ModuleError(err.to_string()))?;

    let has_known_ext = extensions
        .iter()
        .any(|ext| candidate_base.ends_with(&format!(".{ext}")));
    let candidates = if has_known_ext {
        vec![candidate_base]
    } else {
        let mut out = vec![format!("{candidate_base}{default_ext}")];
        for ext in extensions {
            let suffixed = format!("{candidate_base}.{ext}");
            if !out.contains(&suffixed) {
                out.push(suffixed);
            }
        }
        out
    };

    candidates
        .into_iter()
        .find(|path| modules.contains_key(path))
        .ok_or_else(|| {
            ScriptError::ModuleError(format!(
                "local module '{requested}' not found from '{caller_path}'"
            ))
        })
}
