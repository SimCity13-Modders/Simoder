//! Deterministic script PROP patch reducer enforcing per-mod override limits.

use std::collections::BTreeMap;

use simoder_core::{Tgi, tgi_key};
use simoder_formats::{BuildingRef, PropScope, PropValue};

use crate::config::MAX_PROP_OVERRIDES_PER_MOD;
use crate::types::{PropCommandAction, PropertyAlias, ScriptError, ScriptPatchCommand};

/// Deterministic map key `(target TGI key, property_id, scope)`.
type OverrideKey = ((u32, u32, u32), u32, PropScope);

/// Map from normalized override key to its retained typed entry.
type OverrideMap = BTreeMap<OverrideKey, ScriptOverrideEntry>;

/// Normalized persistent typed override maintained for one `(target, property_id, scope)` slot by a script.
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptOverrideEntry {
    /// Target `0x00B1B104` PROP resource TGI.
    pub target: Tgi,
    /// Target 32-bit FNV-1 property ID.
    pub property_id: u32,
    /// Validated typed scalar or array value written by this override.
    pub value: PropValue,
    /// Scope addressed by this override (`Definition` or canonical `Instance`).
    pub scope: PropScope,
    /// Provenance source label (`[symbols.properties]` source or default VM API origin).
    pub source: String,
    /// Optional resolved property alias metadata when referenced by name.
    pub symbol_origin: Option<PropertyAlias>,
}

/// Merge `previous` active script overrides with a validated `commands` batch in emission order.
///
/// Rejects non-finite values and invalid bounds, removes cleared `(target, property_id, scope)`
/// entries, avoids churn when a repeated set has exactly the same bit pattern (`same_bits`),
/// orders surviving entries deterministically, and enforces [`MAX_PROP_OVERRIDES_PER_MOD`].
pub fn reduce_script_patches(
    previous: &[ScriptOverrideEntry],
    commands: &[ScriptPatchCommand],
) -> Result<Vec<ScriptOverrideEntry>, ScriptError> {
    let mut fields: OverrideMap = BTreeMap::new();

    for entry in previous {
        entry.value.validate().map_err(|err| {
            ScriptError::PropApiError(format!(
                "prior override on {}:{:#010x} is invalid: {err}",
                entry.target, entry.property_id
            ))
        })?;
        let scope = canonical_scope(
            &entry.scope,
            "prior override",
            entry.target,
            entry.property_id,
        )?;
        fields.insert(
            (tgi_key(entry.target), entry.property_id, scope.clone()),
            ScriptOverrideEntry {
                scope,
                ..entry.clone()
            },
        );
    }

    for command in commands {
        match &command.action {
            PropCommandAction::Clear { scope } => {
                let scope = canonical_scope(scope, "clear", command.target, command.property_id)?;
                fields.remove(&(tgi_key(command.target), command.property_id, scope));
            }
            PropCommandAction::Set { value, scope } => {
                let scope = canonical_scope(scope, "set", command.target, command.property_id)?;
                value.validate().map_err(|err| {
                    ScriptError::PropApiError(format!(
                        "set on {}:{:#010x} is invalid: {err}",
                        command.target, command.property_id
                    ))
                })?;
                let source = command.symbol_origin.as_ref().map_or_else(
                    || command.default_source.to_string(),
                    |alias| alias.source.clone(),
                );
                let key = (tgi_key(command.target), command.property_id, scope.clone());
                let no_op = fields.get(&key).is_some_and(|existing| {
                    existing.value.same_bits(value)
                        && existing.source == source
                        && existing.symbol_origin == command.symbol_origin
                });
                if no_op {
                    continue;
                }
                fields.insert(
                    key,
                    ScriptOverrideEntry {
                        target: command.target,
                        property_id: command.property_id,
                        value: value.clone(),
                        scope,
                        source,
                        symbol_origin: command.symbol_origin.clone(),
                    },
                );
            }
        }
    }

    if fields.len() > MAX_PROP_OVERRIDES_PER_MOD {
        return Err(ScriptError::PatchLimitExceeded {
            limit: MAX_PROP_OVERRIDES_PER_MOD,
            actual: fields.len(),
        });
    }

    Ok(fields.into_values().collect())
}

/// Validate one command/entry scope and canonicalize any [`PropScope::Instance`] building reference.
fn canonical_scope(
    scope: &PropScope,
    operation: &str,
    target: Tgi,
    property_id: u32,
) -> Result<PropScope, ScriptError> {
    scope.validate().map_err(|err| {
        ScriptError::PropApiError(format!(
            "{operation} on {target}:{property_id:#010x} has invalid scope: {err}"
        ))
    })?;
    match scope {
        PropScope::Definition => Ok(PropScope::Definition),
        PropScope::Instance { building_ref } => {
            let parsed = BuildingRef::parse(building_ref).map_err(|err| {
                ScriptError::PropApiError(format!(
                    "InstanceNotFound: {operation} on {target}:{property_id:#010x} has invalid building reference: {err}"
                ))
            })?;
            Ok(PropScope::Instance {
                building_ref: parsed.canonical(),
            })
        }
    }
}
