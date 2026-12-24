#![forbid(unsafe_code)]

//! Shared `api.props` capability policy, scope, read/inspect/instances, and command staging helpers.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock};

use mlua::{Lua, LuaString, Value};
use parking_lot::Mutex;
use serde_json::Value as JsonValue;
use simoder_formats::PropType;
use simoder_scripting::config::MAX_PROP_COMMANDS_PER_CALLBACK;
use simoder_scripting::vm::prop_codec;
use simoder_scripting::{
    PropAccessPolicy, PropBatchCommand, PropCommandAction, PropertyAlias, PropertyKey, ScriptError,
    ScriptPatchCommand,
};

use super::super::bindings::{EngineEventLuauRegistry, EngineOwner};
use super::super::{ReloadDraftSlot, UiStateHost};
use crate::prop_host::GlobalPropHost;

/// Frozen PROP API version exposed as `api.props.version`.
pub(super) const PROPS_API_VERSION: i64 = 1;

/// Test override for manifest PROP capabilities; keyed by unique test mod id.
#[cfg(test)]
static TEST_CAPABILITIES: OnceLock<Mutex<BTreeMap<String, PropAccessPolicy>>> = OnceLock::new();

/// Set a test-only PROP access policy for `mod_id`.
#[cfg(test)]
pub(crate) fn set_test_capability(mod_id: &str, read: bool, write: bool) {
    TEST_CAPABILITIES
        .get_or_init(|| Mutex::new(BTreeMap::new()))
        .lock()
        .insert(
            mod_id.to_string(),
            PropAccessPolicy {
                can_read: read,
                can_write: write,
            },
        );
}

/// Runtime `onDisable()` write guards keyed by `(mod_id, generation)`.
static DISABLED_OWNERS: OnceLock<Mutex<BTreeSet<(String, u64)>>> = OnceLock::new();

/// RAII guard that rejects PROP writes for one owner generation while `onDisable()` runs.
pub(crate) struct ModDisableGuard {
    mod_id: String,
    generation: u64,
}

impl Drop for ModDisableGuard {
    fn drop(&mut self) {
        if let Some(disabled) = DISABLED_OWNERS.get() {
            disabled
                .lock()
                .remove(&(self.mod_id.clone(), self.generation));
        }
    }
}

/// Begin refusing PROP writes for `mod_id` at `generation` until the returned guard drops.
pub(crate) fn begin_mod_disable(mod_id: &str, generation: u64) -> ModDisableGuard {
    DISABLED_OWNERS
        .get_or_init(|| Mutex::new(BTreeSet::new()))
        .lock()
        .insert((mod_id.to_string(), generation));
    ModDisableGuard {
        mod_id: mod_id.to_string(),
        generation,
    }
}

/// Whether `(mod_id, generation)` is currently inside `onDisable()`.
fn is_mod_disabled(mod_id: &str, generation: u64) -> bool {
    DISABLED_OWNERS
        .get()
        .is_some_and(|disabled| disabled.lock().contains(&(mod_id.to_string(), generation)))
}

/// Live capability policy for one mod from the injected host, honoring the test override map.
pub(super) fn current_policy(scope: &PropsScope) -> PropAccessPolicy {
    #[cfg(test)]
    if let Some(capabilities) = TEST_CAPABILITIES.get()
        && let Some(policy) = capabilities.lock().get(&scope.mod_id)
    {
        return *policy;
    }
    scope.runtime.prop_access_policy_for_mod(&scope.mod_id)
}

/// Capability owner bound to one Luau mod generation.
#[derive(Clone)]
pub(super) struct PropsScope {
    pub(super) mod_id: String,
    pub(super) generation: u64,
    pub(super) admission: Arc<EngineEventLuauRegistry>,
    pub(super) host: Arc<GlobalPropHost>,
    pub(super) runtime: Arc<dyn UiStateHost>,
    pub(super) resource_aliases: Arc<BTreeMap<String, simoder_core::Tgi>>,
    pub(super) property_aliases: Arc<BTreeMap<String, PropertyAlias>>,
    pub(super) draft: ReloadDraftSlot,
}

impl PropsScope {
    /// Live admission check for every API call.
    pub(super) fn check_admitted(&self) -> Result<(), String> {
        let identity = EngineOwner::Mod(self.mod_id.clone(), self.generation);
        if !self.admission.is_admitted(&identity) {
            return Err(
                "StaleContext: stale PROP capability (mod generation was replaced or disabled)"
                    .into(),
            );
        }
        Ok(())
    }

    /// Live read capability check.
    pub(super) fn check_read(&self) -> Result<(), String> {
        self.check_admitted()?;
        if !current_policy(self).can_read {
            return Err(format!(
                "PermissionDenied: mod '{}' does not declare the 'props.read' capability in its manifest",
                self.mod_id
            ));
        }
        Ok(())
    }

    /// Live write capability and `onDisable()` guard check.
    pub(super) fn check_write(&self) -> Result<(), String> {
        self.check_admitted()?;
        if is_mod_disabled(&self.mod_id, self.generation) {
            return Err("NotReady: PROP writes are forbidden during onDisable".into());
        }
        if !current_policy(self).can_write {
            return Err(format!(
                "PermissionDenied: mod '{}' does not declare the 'props.write' capability in its manifest",
                self.mod_id
            ));
        }
        Ok(())
    }
}

/// Map one shared-codec error into the `(nil, reason)` API string without double wrapping.
pub(super) fn reason_from_script_error(error: ScriptError) -> String {
    match error {
        ScriptError::PropApiError(message) => message,
        other => other.to_string(),
    }
}

/// Convert an optional Lua argument into optional JSON options.
pub(super) fn opt_to_json(value: &Value) -> Result<Option<JsonValue>, String> {
    if matches!(value, Value::Nil) {
        return Ok(None);
    }
    let json = prop_codec::lua_value_to_json(value).map_err(reason_from_script_error)?;
    if json.is_null() {
        Ok(None)
    } else {
        Ok(Some(json))
    }
}

/// Parse a Lua property argument through the shared codec contract.
pub(super) fn lua_property_key(value: Value) -> Result<PropertyKey, String> {
    let json = prop_codec::lua_value_to_json(&value).map_err(reason_from_script_error)?;
    prop_codec::property_key_from_json(&json).map_err(reason_from_script_error)
}

/// Extract a UTF-8 Lua string argument or return a readable failure.
pub(super) fn lua_str(value: &LuaString) -> Result<String, String> {
    value
        .to_str()
        .map(|text| text.to_string())
        .map_err(|error| error.to_string())
}

/// Build one validated [`ScriptPatchCommand`] using shared alias/scope/type validation.
pub(super) fn command_for(
    scope: &PropsScope,
    target: &str,
    property: PropertyKey,
    action: PropCommandAction,
) -> Result<ScriptPatchCommand, String> {
    prop_codec::prepare_prop_command(
        &PropBatchCommand {
            resource: target.to_string(),
            property,
            action,
        },
        &scope.resource_aliases,
        &scope.property_aliases,
        simoder_scripting::config::LUAU_DEFAULT_SOURCE_ORIGIN,
    )
    .map_err(reason_from_script_error)
}

/// Execute a typed read/inspect and serialize its optional JSON observation.
pub(super) fn execute_read(
    scope: &PropsScope,
    target: &str,
    property: PropertyKey,
    opts: Option<&JsonValue>,
    typed: Option<PropType>,
) -> Result<Option<JsonValue>, String> {
    scope.check_read()?;
    let opts = prop_codec::parse_opts(opts).map_err(reason_from_script_error)?;
    prop_codec::validate_supported_scope(&opts.scope).map_err(reason_from_script_error)?;
    let (tgi, property_id, alias) = prop_codec::resolve_prop_target(
        &scope.resource_aliases,
        &scope.property_aliases,
        target,
        property,
    )
    .map_err(reason_from_script_error)?;
    let observation = scope
        .host
        .read_observation(tgi, property_id, &opts.scope, opts.live)
        .map_err(reason_from_script_error)?;
    if let Some(observation) = observation.as_ref() {
        prop_codec::validate_symbol_read_type(alias.as_ref(), &observation.value)
            .map_err(reason_from_script_error)?;
    }
    observation
        .as_ref()
        .map(|observation| prop_codec::observation_to_json(observation, typed))
        .transpose()
        .map_err(reason_from_script_error)
}

/// Execute `inspect(target)` through the shared host/codec.
pub(super) fn execute_inspect(
    scope: &PropsScope,
    target: &str,
) -> Result<Option<JsonValue>, String> {
    scope.check_read()?;
    let tgi = prop_codec::resolve_prop_resource(&scope.resource_aliases, target)
        .map_err(reason_from_script_error)?;
    let inspection = scope
        .host
        .inspect_target(tgi)
        .map_err(reason_from_script_error)?;
    inspection
        .as_ref()
        .map(prop_codec::inspection_to_json)
        .transpose()
        .map_err(reason_from_script_error)
}

/// Execute `instances()` returning the read-only placed-building snapshot array.
pub(super) fn execute_instances(scope: &PropsScope) -> Result<JsonValue, String> {
    scope.check_read()?;
    let instances = scope.host.building_instances();
    Ok(prop_codec::instances_to_json(&instances))
}

/// Validate and apply one write batch (or append to the active HotReload draft).
pub(super) fn submit_commands(
    scope: &PropsScope,
    commands: Vec<ScriptPatchCommand>,
) -> Result<(), String> {
    scope.check_write()?;
    if commands.is_empty() {
        return Ok(());
    }
    let mut draft = scope.draft.lock();
    if let Some(draft) = draft.as_mut() {
        if draft.owner != scope.mod_id || draft.generation != scope.generation {
            return Err("StaleContext: stale PROP reload draft owner".into());
        }
        if draft.prop_commands.len().saturating_add(commands.len()) > MAX_PROP_COMMANDS_PER_CALLBACK
        {
            return Err(format!(
                "BatchLimitExceeded: at most {MAX_PROP_COMMANDS_PER_CALLBACK} PROP commands may be staged per callback"
            ));
        }
        draft.prop_commands.extend(commands);
        return Ok(());
    }
    drop(draft);
    scope
        .host
        .commit_script_commands(&scope.mod_id, &commands)
        .map(|_| ())
        .map_err(reason_from_script_error)
}

/// Return a denied/failed `(nil, reason)` Lua result.
pub(super) fn fail(lua: &Lua, reason: impl AsRef<str>) -> mlua::Result<(Value, Value)> {
    Ok((
        Value::Nil,
        Value::String(lua.create_string(reason.as_ref())?),
    ))
}

/// Convert optional JSON into `(value, nil)` or `(nil, nil)` for an absent observation.
pub(super) fn ok_optional(
    lua: &Lua,
    result: Result<Option<JsonValue>, String>,
) -> mlua::Result<(Value, Value)> {
    match result {
        Ok(Some(json)) => Ok((
            prop_codec::json_to_lua_value(lua, &json).map_err(mlua::Error::external)?,
            Value::Nil,
        )),
        Ok(None) => Ok((Value::Nil, Value::Nil)),
        Err(reason) => fail(lua, reason),
    }
}

/// Convert a unit result into `(true, nil)` or `(nil, reason)`.
pub(super) fn ok_unit(lua: &Lua, result: Result<(), String>) -> mlua::Result<(Value, Value)> {
    match result {
        Ok(()) => Ok((Value::Boolean(true), Value::Nil)),
        Err(reason) => fail(lua, reason),
    }
}
