//! Shared typed PROP contract codec for the Luau and QuickJS `simoder.props` bindings.
//!
//! Both engines convert their VM arguments/results to and from the canonical tagged
//! `{ kind, value, array? }` JSON contract here, and delegate every validation and queueing
//! decision to [`HostBridge`] so Luau and JavaScript/TypeScript semantics cannot diverge.

use serde_json::{Map, Value as JsonValue, json};
use simoder_formats::{
    PropErrorCode, PropObservation, PropResourceInspection, PropScope, PropValue,
    prop_type_kind_name, symbol_dictionary::find_property_by_id,
};

use crate::types::{PropCommandAction, ScriptError};
use crate::vm::host_bridge::{HostBridge, PropertyKey};

mod js;
mod lua;
mod parse;

pub use js::{js_value_to_json, json_to_js_value};
pub use lua::{json_to_lua_value, lua_value_to_json};
pub use parse::{
    PropCallOptions, instances_to_json, parse_apply_batch, parse_opts, parse_prop_tgi,
    parse_tagged_value, parse_typed_value, prepare_prop_command, property_key_from_json,
    resolve_prop_property, resolve_prop_resource, resolve_prop_target, validate_supported_scope,
    validate_symbol_read_type, validate_symbol_write_type,
};

/// Construct a PROP API error string carrying the closed [`PropErrorCode`] variant label.
pub fn prop_error(code: PropErrorCode, message: impl Into<String>) -> ScriptError {
    ScriptError::PropApiError(format!("{code:?}: {}", message.into()))
}

/// Convert a scope back to its canonical script contract representation.
fn scope_to_json(scope: &PropScope) -> JsonValue {
    match scope {
        PropScope::Definition => JsonValue::String("definition".into()),
        PropScope::Instance { building_ref } => {
            json!({ "scope": "instance", "instance": building_ref })
        }
    }
}

/// Extract one scalar value's inner JSON payload, enforcing an optional expected kind.
fn value_inner_json(
    value: &PropValue,
    expected: Option<simoder_formats::sc_properties::PropType>,
) -> Result<JsonValue, ScriptError> {
    if let Some(kind) = expected
        && (value.is_array() || value.prop_type() != kind)
    {
        return Err(prop_error(
            PropErrorCode::PropTypeMismatch,
            format!(
                "expected scalar '{}' PROP value, got '{}'",
                prop_type_kind_name(kind),
                value.kind_name()
            ),
        ));
    }
    value
        .to_dto()
        .map(|dto| dto.value)
        .map_err(|err| prop_error(PropErrorCode::PropTypeMismatch, err))
}

/// Serialize one [`PropObservation`] into the language-neutral script observation object.
pub fn observation_to_json(
    observation: &PropObservation,
    typed_kind: Option<simoder_formats::sc_properties::PropType>,
) -> Result<JsonValue, ScriptError> {
    let mut map = Map::new();
    if let Some(kind) = typed_kind {
        map.insert(
            "kind".into(),
            JsonValue::String(prop_type_kind_name(kind).to_string()),
        );
    }
    let serialize_value = |value: &PropValue| -> Result<JsonValue, ScriptError> {
        match typed_kind {
            Some(_) => value_inner_json(value, typed_kind),
            None => serde_json::to_value(value)
                .map_err(|err| prop_error(PropErrorCode::PropTypeMismatch, err.to_string())),
        }
    };
    map.insert("value".into(), serialize_value(&observation.value)?);
    let vanilla = match &observation.vanilla {
        Some(value) => serialize_value(value)?,
        None => JsonValue::Null,
    };
    map.insert("vanilla".into(), vanilla);
    map.insert("live".into(), JsonValue::Bool(observation.live));
    map.insert("historical".into(), JsonValue::Bool(!observation.live));
    map.insert(
        "observedAtUnixMs".into(),
        JsonValue::from(observation.observed_at_unix_ms),
    );
    map.insert("generation".into(), JsonValue::from(observation.generation));
    map.insert("instances".into(), JsonValue::from(observation.instances));
    map.insert(
        "status".into(),
        JsonValue::String(observation.status.as_str().to_string()),
    );
    map.insert("scope".into(), scope_to_json(&observation.scope));
    Ok(JsonValue::Object(map))
}

/// Serialize one [`PropResourceInspection`] into the script inspection object.
pub fn inspection_to_json(inspection: &PropResourceInspection) -> Result<JsonValue, ScriptError> {
    let mut entries = Vec::with_capacity(inspection.entries.len());
    for entry in &inspection.entries {
        let mut map = Map::new();
        map.insert("hash".into(), JsonValue::from(entry.hash));
        let symbol = entry
            .symbol
            .clone()
            .or_else(|| find_property_by_id(entry.hash).map(|known| known.symbol.to_string()));
        if let Some(symbol) = symbol {
            map.insert("symbol".into(), JsonValue::String(symbol));
        }
        map.insert(
            "propType".into(),
            JsonValue::String(entry.prop_type.clone()),
        );
        map.insert("isArray".into(), JsonValue::Bool(entry.is_array));
        map.insert(
            "value".into(),
            serde_json::to_value(&entry.value)
                .map_err(|err| prop_error(PropErrorCode::PropTypeMismatch, err.to_string()))?,
        );
        entries.push(JsonValue::Object(map));
    }
    Ok(json!({
        "target": inspection.target.to_string(),
        "entries": entries,
    }))
}

/// Execute `simoder.props.get(target, property, opts?)`.
pub(crate) fn bridge_get(
    bridge: &HostBridge,
    resource: &str,
    property: PropertyKey,
    opts: Option<&JsonValue>,
) -> Result<Option<JsonValue>, ScriptError> {
    let opts = parse_opts(opts)?;
    let observation = bridge.get_prop(resource, property, &opts.scope, opts.live)?;
    observation
        .as_ref()
        .map(|observation| observation_to_json(observation, None))
        .transpose()
}

/// Execute a typed `get<Kind>` helper returning a scalar-typed observation object.
pub(crate) fn bridge_get_typed(
    bridge: &HostBridge,
    resource: &str,
    property: PropertyKey,
    opts: Option<&JsonValue>,
    kind: simoder_formats::sc_properties::PropType,
) -> Result<Option<JsonValue>, ScriptError> {
    let opts = parse_opts(opts)?;
    let observation = bridge.get_prop(resource, property, &opts.scope, opts.live)?;
    observation
        .as_ref()
        .map(|observation| observation_to_json(observation, Some(kind)))
        .transpose()
}

/// Execute `simoder.props.set(target, property, taggedValue, opts?)`.
pub(crate) fn bridge_set(
    bridge: &HostBridge,
    resource: &str,
    property: PropertyKey,
    value: &JsonValue,
    opts: Option<&JsonValue>,
) -> Result<(), ScriptError> {
    let opts = parse_opts(opts)?;
    let value = parse_tagged_value(value)?;
    bridge.queue_prop_command(
        resource,
        property,
        PropCommandAction::Set {
            value,
            scope: opts.scope,
        },
    )
}

/// Execute a typed `set<Kind>` helper with a raw scalar argument.
pub(crate) fn bridge_set_typed(
    bridge: &HostBridge,
    resource: &str,
    property: PropertyKey,
    input: &JsonValue,
    opts: Option<&JsonValue>,
    kind: simoder_formats::sc_properties::PropType,
) -> Result<(), ScriptError> {
    let opts = parse_opts(opts)?;
    let value = parse_typed_value(input, kind)?;
    bridge.queue_prop_command(
        resource,
        property,
        PropCommandAction::Set {
            value,
            scope: opts.scope,
        },
    )
}

/// Execute `simoder.props.clear(target, property, opts?)`.
pub(crate) fn bridge_clear(
    bridge: &HostBridge,
    resource: &str,
    property: PropertyKey,
    opts: Option<&JsonValue>,
) -> Result<(), ScriptError> {
    let opts = parse_opts(opts)?;
    bridge.queue_prop_command(
        resource,
        property,
        PropCommandAction::Clear { scope: opts.scope },
    )
}

/// Execute atomic `simoder.props.apply([{ op, target, property, value?, opts? }])`.
pub(crate) fn bridge_apply(bridge: &HostBridge, batch: &JsonValue) -> Result<(), ScriptError> {
    let commands = parse_apply_batch(batch)?;
    bridge.queue_prop_batch(&commands)
}

/// Execute `simoder.props.inspect(target)`.
pub(crate) fn bridge_inspect(
    bridge: &HostBridge,
    resource: &str,
) -> Result<Option<JsonValue>, ScriptError> {
    bridge
        .inspect_prop_resource(resource)?
        .as_ref()
        .map(inspection_to_json)
        .transpose()
}

/// Execute `simoder.props.instances()` returning the read-only building snapshot array.
pub(crate) fn bridge_instances(bridge: &HostBridge) -> Result<JsonValue, ScriptError> {
    let instances = bridge.list_prop_instances()?;
    Ok(instances_to_json(&instances))
}
