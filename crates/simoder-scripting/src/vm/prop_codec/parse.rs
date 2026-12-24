//! PROP call option, value, alias/target resolution, and command preparation helpers.

use std::collections::BTreeMap;

use serde_json::{Value as JsonValue, json};
use simoder_core::{Tgi, parse_tgi};
use simoder_formats::{
    BuildingInstanceSnapshot, BuildingRef, PropErrorCode, PropScope, PropValue, PropValueDto,
    parse_prop_kind, prop_type_kind_name,
    symbol_dictionary::{
        SYMBOL_DICTIONARY_VERSION, find_resource_by_tgi, lookup_property_symbol,
        lookup_resource_symbol,
    },
};

use crate::config::{MAX_PROP_COMMANDS_PER_CALLBACK, MAX_PROP_REF_BYTES, PROP_RESOURCE_TYPE_ID};
use crate::types::{PropCommandAction, PropertyAlias, ScriptError, ScriptPatchCommand};
use crate::vm::host_bridge::{PropBatchCommand, PropertyKey};

use super::prop_error;

/// Parsed `opts` object shared by `get`/`set`/`clear` and typed helpers.
pub struct PropCallOptions {
    /// Validated target scope.
    pub scope: PropScope,
    /// Whether a `get` requests a live host read.
    pub live: bool,
}

/// Parse optional `{ scope, instance?, live? }` options into a validated scope and live flag.
pub fn parse_opts(opts: Option<&JsonValue>) -> Result<PropCallOptions, ScriptError> {
    let mut parsed = PropCallOptions {
        scope: PropScope::Definition,
        live: false,
    };
    let Some(opts) = opts else {
        return Ok(parsed);
    };
    if opts.is_null() {
        return Ok(parsed);
    }
    let Some(map) = opts.as_object() else {
        return Err(prop_error(
            PropErrorCode::PropRange,
            "PROP options must be an object",
        ));
    };
    for key in map.keys() {
        if !matches!(key.as_str(), "scope" | "instance" | "buildingRef" | "live") {
            return Err(prop_error(
                PropErrorCode::PropRange,
                format!("unknown PROP option '{key}'"),
            ));
        }
    }
    let instance = map
        .get("instance")
        .or_else(|| map.get("buildingRef"))
        .filter(|value| !value.is_null());
    match map.get("scope") {
        Some(JsonValue::String(scope)) if scope.eq_ignore_ascii_case("definition") => {
            if instance.is_some() {
                return Err(prop_error(
                    PropErrorCode::PropRange,
                    "opts.instance is only valid with scope 'instance'",
                ));
            }
        }
        Some(JsonValue::String(scope)) if scope.eq_ignore_ascii_case("instance") => {
            let Some(building_ref) = instance.and_then(JsonValue::as_str) else {
                return Err(prop_error(
                    PropErrorCode::PropRange,
                    "scope 'instance' requires a non-empty string 'instance'",
                ));
            };
            parsed.scope = PropScope::instance(building_ref).map_err(|err| {
                prop_error(
                    PropErrorCode::UnsupportedScope,
                    format!("invalid PROP scope: {err}"),
                )
            })?;
        }
        Some(JsonValue::Object(nested)) => {
            let building_ref = nested
                .get("instance")
                .or_else(|| nested.get("buildingRef"))
                .and_then(JsonValue::as_str)
                .ok_or_else(|| {
                    prop_error(
                        PropErrorCode::PropRange,
                        "scope object requires a string 'instance'",
                    )
                })?;
            parsed.scope = PropScope::instance(building_ref).map_err(|err| {
                prop_error(
                    PropErrorCode::UnsupportedScope,
                    format!("invalid PROP scope: {err}"),
                )
            })?;
        }
        Some(JsonValue::String(other)) => {
            return Err(prop_error(
                PropErrorCode::UnsupportedScope,
                format!("unknown PROP scope '{other}'"),
            ));
        }
        Some(JsonValue::Null) | None => {
            if let Some(instance) = instance {
                let Some(building_ref) = instance.as_str() else {
                    return Err(prop_error(
                        PropErrorCode::PropRange,
                        "PROP option 'instance' must be a string",
                    ));
                };
                parsed.scope = PropScope::instance(building_ref).map_err(|err| {
                    prop_error(
                        PropErrorCode::UnsupportedScope,
                        format!("invalid PROP scope: {err}"),
                    )
                })?;
            }
        }
        Some(_) => {
            return Err(prop_error(
                PropErrorCode::PropRange,
                "PROP option 'scope' must be a string",
            ));
        }
    }
    if let Some(live) = map.get("live")
        && !live.is_null()
    {
        parsed.live = live.as_bool().ok_or_else(|| {
            prop_error(
                PropErrorCode::PropRange,
                "PROP option 'live' must be a boolean",
            )
        })?;
    }
    Ok(parsed)
}

/// Parse one tagged `{ kind, value, array? }` JSON value into a validated [`PropValue`].
pub fn parse_tagged_value(value: &JsonValue) -> Result<PropValue, ScriptError> {
    let dto: PropValueDto = serde_json::from_value(value.clone()).map_err(|err| {
        prop_error(
            PropErrorCode::PropTypeMismatch,
            format!("invalid tagged PROP value: {err}"),
        )
    })?;
    PropValue::from_dto(&dto).map_err(|err| {
        prop_error(
            PropErrorCode::PropTypeMismatch,
            format!("invalid tagged PROP value: {err}"),
        )
    })
}

/// Build a scalar typed value from one raw inner JSON argument for a typed setter helper.
pub fn parse_typed_value(
    value: &JsonValue,
    kind: simoder_formats::sc_properties::PropType,
) -> Result<PropValue, ScriptError> {
    let dto = PropValueDto {
        kind: prop_type_kind_name(kind).to_string(),
        value: value.clone(),
        array: false,
    };
    PropValue::from_dto(&dto).map_err(|err| {
        prop_error(
            PropErrorCode::PropTypeMismatch,
            format!("invalid '{}' PROP value: {err}", prop_type_kind_name(kind)),
        )
    })
}

/// Parse a JSON numeric or string property reference into a [`PropertyKey`].
pub fn property_key_from_json(value: &JsonValue) -> Result<PropertyKey, ScriptError> {
    if let Some(number) = value.as_u64() {
        return u32::try_from(number)
            .map(PropertyKey::Numeric)
            .map_err(|_| prop_error(PropErrorCode::PropRange, "Property ID must be exact uint32"));
    }
    if let Some(number) = value.as_f64()
        && number.is_finite()
        && number.fract() == 0.0
        && (0.0..=f64::from(u32::MAX)).contains(&number)
    {
        return Ok(PropertyKey::Numeric(number as u32));
    }
    if let Some(text) = value.as_str() {
        return Ok(PropertyKey::Text(text.to_string()));
    }
    Err(prop_error(
        PropErrorCode::PropRange,
        "Property argument must be numeric uint32 or string alias/hex",
    ))
}

/// Validate a scope and canonicalize its instance building reference syntax.
///
/// Both [`PropScope::Definition`] and [`PropScope::Instance`] are supported. An instance scope's
/// `building_ref` must parse as a canonical [`BuildingRef`]; malformed references fail with
/// [`PropErrorCode::InstanceNotFound`].
pub fn validate_supported_scope(scope: &PropScope) -> Result<(), ScriptError> {
    scope.validate().map_err(|err| {
        prop_error(
            PropErrorCode::UnsupportedScope,
            format!("invalid PROP scope: {err}"),
        )
    })?;
    match scope {
        PropScope::Definition => Ok(()),
        PropScope::Instance { building_ref } => {
            BuildingRef::parse(building_ref).map(|_| ()).map_err(|err| {
                prop_error(
                    PropErrorCode::InstanceNotFound,
                    format!("invalid building reference: {err}"),
                )
            })
        }
    }
}

/// Serialize live building snapshots into the language-neutral `instances()` array contract.
///
/// Each entry is `{ buildingRef, unitId, uid, entryIndex, target, position: { x, y, z },
/// mapUv: { x, y } }` with zero raw game pointers.
pub fn instances_to_json(instances: &[BuildingInstanceSnapshot]) -> JsonValue {
    let coordinate = |value: f32| {
        serde_json::Number::from_f64(f64::from(value)).map_or(JsonValue::Null, JsonValue::Number)
    };
    let entries: Vec<JsonValue> = instances
        .iter()
        .map(|snapshot| {
            let target_symbol = snapshot.target_symbol.clone().or_else(|| {
                find_resource_by_tgi(snapshot.target).map(|entry| entry.symbol.to_string())
            });
            let mut entry = json!({
                "buildingRef": snapshot.building_ref,
                "unitId": snapshot.unit_id,
                "uid": snapshot.uid,
                "entryIndex": snapshot.entry_index,
                "target": snapshot.target.to_string(),
                "position": {
                    "x": coordinate(snapshot.position[0]),
                    "y": coordinate(snapshot.position[1]),
                    "z": coordinate(snapshot.position[2]),
                },
                "mapUv": {
                    "x": coordinate(snapshot.map_uv[0]),
                    "y": coordinate(snapshot.map_uv[1]),
                },
            });
            if let (Some(map), Some(symbol)) = (entry.as_object_mut(), target_symbol) {
                map.insert("targetSymbol".into(), JsonValue::String(symbol));
            }
            entry
        })
        .collect();
    JsonValue::Array(entries)
}

/// Resolve a script PROP resource reference (declared alias or canonical TGI) to a PROP [`Tgi`].
pub fn resolve_prop_resource(
    resource_aliases: &BTreeMap<String, Tgi>,
    resource: &str,
) -> Result<Tgi, ScriptError> {
    if resource.len() > MAX_PROP_REF_BYTES {
        return Err(ScriptError::PropApiError(format!(
            "PROP resource reference exceeds {MAX_PROP_REF_BYTES} bytes"
        )));
    }
    let target = match resource_aliases.get(resource) {
        Some(aliased) => *aliased,
        None => match lookup_resource_symbol(resource) {
            Ok(entry) => entry.tgi,
            Err(_) => match parse_prop_tgi(resource) {
                Ok(target) => target,
                Err(error) => {
                    let message = match error {
                        ScriptError::PropApiError(message) => message,
                        other => other.to_string(),
                    };
                    return Err(ScriptError::PropApiError(format!(
                        "{message}; not a per-mod resource alias or canonical symbol in symbol dictionary v{SYMBOL_DICTIONARY_VERSION}"
                    )));
                }
            },
        },
    };
    if target.type_id != PROP_RESOURCE_TYPE_ID {
        return Err(ScriptError::PropApiError(format!(
            "Expected PROP resource type {PROP_RESOURCE_TYPE_ID:#010X}; got {target}"
        )));
    }
    Ok(target)
}

/// Parse standard 8-hex TGI or 16-hex authoring PROP instance spelling.
pub fn parse_prop_tgi(raw: &str) -> Result<Tgi, ScriptError> {
    if let Ok(tgi) = parse_tgi(raw) {
        return Ok(tgi);
    }
    let Some(last_colon) = raw.rfind(':') else {
        return Err(ScriptError::PropApiError(format!(
            "Expected PROP TYPE:GROUP:INSTANCE, got '{raw}'"
        )));
    };
    let inst_raw = raw[last_colon + 1..].trim();
    let hex_digits = inst_raw
        .strip_prefix("0x")
        .or_else(|| inst_raw.strip_prefix("0X"))
        .unwrap_or(inst_raw);
    if hex_digits.is_empty()
        || hex_digits.len() > 16
        || !hex_digits.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(ScriptError::PropApiError(format!(
            "Expected PROP TYPE:GROUP:INSTANCE, got '{raw}'"
        )));
    }
    let full = u64::from_str_radix(hex_digits, 16).map_err(|_| {
        ScriptError::PropApiError(format!("Expected hexadecimal PROP instance in '{raw}'"))
    })?;
    let instance_u32 = u32::try_from(full).map_err(|_| {
        ScriptError::PropApiError(format!(
            "Nonzero high instance bits are unsupported in PROP target '{raw}'"
        ))
    })?;
    let mut prefix = parse_tgi(&format!("{}0", &raw[..=last_colon]))?;
    prefix.instance = instance_u32;
    Ok(prefix)
}

/// Resolve a resource reference, property reference, and declared alias metadata.
pub fn resolve_prop_target(
    resource_aliases: &BTreeMap<String, Tgi>,
    property_aliases: &BTreeMap<String, PropertyAlias>,
    resource: &str,
    property: PropertyKey,
) -> Result<(Tgi, u32, Option<PropertyAlias>), ScriptError> {
    let target = resolve_prop_resource(resource_aliases, resource)?;
    match property {
        PropertyKey::Numeric(id) => Ok((target, id, None)),
        PropertyKey::Text(name) => {
            let (property_id, alias) = resolve_prop_property(property_aliases, &name)?;
            Ok((target, property_id, alias))
        }
    }
}

/// Resolve a property reference from per-mod aliases, the canonical dictionary, or raw hex.
///
/// Per-mod `[symbols.properties]` aliases are checked first, then the canonical symbol dictionary
/// (carrying its declared [`simoder_formats::sc_properties::PropType`] as the alias declared type
/// so read/write type validation applies automatically), and finally a raw `0x`-prefixed
/// hexadecimal property ID. An unknown symbolic name fails naming
/// [`SYMBOL_DICTIONARY_VERSION`].
///
/// # Errors
///
/// Returns [`ScriptError::PropApiError`] when the name is neither a declared alias, a canonical
/// symbol, nor a valid hexadecimal property ID.
pub fn resolve_prop_property(
    property_aliases: &BTreeMap<String, PropertyAlias>,
    name: &str,
) -> Result<(u32, Option<PropertyAlias>), ScriptError> {
    if let Some(alias) = property_aliases.get(name) {
        return Ok((alias.property_id, Some(alias.clone())));
    }
    if let Ok(symbol) = lookup_property_symbol(name) {
        let alias = PropertyAlias {
            name: symbol.symbol.to_string(),
            property_id: symbol.property_id,
            source: symbol.provenance.source().to_string(),
            declared_type: Some(prop_type_kind_name(symbol.prop_type).to_string()),
        };
        return Ok((symbol.property_id, Some(alias)));
    }
    let trimmed = name
        .strip_prefix("0x")
        .or_else(|| name.strip_prefix("0X"))
        .unwrap_or(name);
    if trimmed.is_empty() || trimmed.len() > 8 {
        return Err(ScriptError::PropApiError(format!(
            "Unknown property alias or invalid hex property ID '{name}' \
             (canonical symbol dictionary v{SYMBOL_DICTIONARY_VERSION})"
        )));
    }
    let id = u32::from_str_radix(trimmed, 16).map_err(|_| {
        ScriptError::PropApiError(format!(
            "Unknown property alias or invalid hex property ID '{name}' \
             (canonical symbol dictionary v{SYMBOL_DICTIONARY_VERSION})"
        ))
    })?;
    Ok((id, None))
}

/// Enforce a property symbol's declared type against a read PROP value.
pub fn validate_symbol_read_type(
    alias: Option<&PropertyAlias>,
    value: &PropValue,
) -> Result<(), ScriptError> {
    validate_symbol_type(alias, value, "observed")
}

/// Enforce a property symbol's declared type against a written PROP value.
pub fn validate_symbol_write_type(
    alias: Option<&PropertyAlias>,
    value: &PropValue,
) -> Result<(), ScriptError> {
    validate_symbol_type(alias, value, "written")
}

/// Shared declared-type check for read and write PROP symbol references.
fn validate_symbol_type(
    alias: Option<&PropertyAlias>,
    value: &PropValue,
    direction: &str,
) -> Result<(), ScriptError> {
    let Some(declared) = alias.and_then(|alias| alias.declared_type.as_deref()) else {
        return Ok(());
    };
    let Some(alias) = alias else {
        return Ok(());
    };
    let expected = parse_prop_kind(declared).map_err(|err| {
        ScriptError::PropApiError(format!(
            "{:?}: symbol '{}': {err}",
            PropErrorCode::PropUnsupportedType,
            alias.name
        ))
    })?;
    if value.prop_type() != expected {
        return Err(prop_error(
            PropErrorCode::PropTypeMismatch,
            format!(
                "symbol '{}' declares type '{declared}' but {direction} value has type '{}'",
                alias.name,
                value.kind_name()
            ),
        ));
    }
    Ok(())
}

/// Validate and resolve one [`PropBatchCommand`] into an emitted [`ScriptPatchCommand`].
pub fn prepare_prop_command(
    command: &PropBatchCommand,
    resource_aliases: &BTreeMap<String, Tgi>,
    property_aliases: &BTreeMap<String, PropertyAlias>,
    default_source: &'static str,
) -> Result<ScriptPatchCommand, ScriptError> {
    match &command.action {
        PropCommandAction::Set { value, scope } => {
            validate_supported_scope(scope)?;
            value.validate().map_err(|err| {
                prop_error(
                    PropErrorCode::PropRange,
                    format!("invalid PROP value: {err}"),
                )
            })?;
        }
        PropCommandAction::Clear { scope } => validate_supported_scope(scope)?,
    }
    let (target, property_id, symbol_origin) = resolve_prop_target(
        resource_aliases,
        property_aliases,
        &command.resource,
        command.property.clone(),
    )?;
    if let PropCommandAction::Set { value, .. } = &command.action {
        validate_symbol_write_type(symbol_origin.as_ref(), value)?;
    }
    Ok(ScriptPatchCommand {
        target,
        property_id,
        action: command.action.clone(),
        symbol_origin,
        default_source,
    })
}

/// Parse an atomic `apply` batch JSON array into ordered [`PropBatchCommand`] entries.
pub fn parse_apply_batch(batch: &JsonValue) -> Result<Vec<PropBatchCommand>, ScriptError> {
    let Some(items) = batch.as_array() else {
        return Err(prop_error(
            PropErrorCode::PropRange,
            "simoder.props.apply expects an array/table batch",
        ));
    };
    if items.len() > MAX_PROP_COMMANDS_PER_CALLBACK {
        return Err(prop_error(
            PropErrorCode::BatchLimitExceeded,
            format!("At most {MAX_PROP_COMMANDS_PER_CALLBACK} PROP commands per callback"),
        ));
    }
    let mut commands = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let map = item.as_object().ok_or_else(|| {
            prop_error(
                PropErrorCode::PropRange,
                format!("apply batch item {index} must be an object"),
            )
        })?;
        for key in map.keys() {
            if !matches!(
                key.as_str(),
                "op" | "target" | "property" | "value" | "opts"
            ) {
                return Err(prop_error(
                    PropErrorCode::PropRange,
                    format!("apply batch item {index} has unknown key '{key}'"),
                ));
            }
        }
        let op = map.get("op").and_then(JsonValue::as_str).ok_or_else(|| {
            prop_error(
                PropErrorCode::PropRange,
                format!("apply batch item {index} requires string 'op'"),
            )
        })?;
        let target = map
            .get("target")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| {
                prop_error(
                    PropErrorCode::PropRange,
                    format!("apply batch item {index} requires string 'target'"),
                )
            })?;
        let property = property_key_from_json(map.get("property").ok_or_else(|| {
            prop_error(
                PropErrorCode::PropRange,
                format!("apply batch item {index} requires 'property'"),
            )
        })?)?;
        let opts = parse_opts(map.get("opts"))?;
        let action = match op.to_ascii_lowercase().as_str() {
            "set" => {
                let value_json = map.get("value").ok_or_else(|| {
                    prop_error(
                        PropErrorCode::PropRange,
                        format!("apply batch item {index} 'set' requires 'value'"),
                    )
                })?;
                let value = parse_tagged_value(value_json)?;
                PropCommandAction::Set {
                    value,
                    scope: opts.scope,
                }
            }
            "clear" => {
                if let Some(value) = map.get("value")
                    && !value.is_null()
                {
                    return Err(prop_error(
                        PropErrorCode::PropRange,
                        format!("apply batch item {index} 'clear' must not carry 'value'"),
                    ));
                }
                PropCommandAction::Clear { scope: opts.scope }
            }
            other => {
                return Err(prop_error(
                    PropErrorCode::PropRange,
                    format!("apply batch item {index} has unknown op '{other}'"),
                ));
            }
        };
        commands.push(PropBatchCommand {
            resource: target.to_string(),
            property,
            action,
        });
    }
    Ok(commands)
}
