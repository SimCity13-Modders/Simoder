//! Property-file and runtime Tier A patch application for [`super::RegisteredPatch`].

use simoder_core::{
    RuntimePropertyRecord, RuntimeTableStatus, RuntimeTierAValue, Tgi, patch_runtime_tier_a,
    read_runtime_tier_a, runtime_metadata_for_scalar, validate_runtime_property_table,
};
use simoder_formats::{Kind, PropType, PropValue, Property, PropertyFile, Value as ScValue};

use crate::types::{ModError, PatchOperation, PropertyPatch};

use super::RegisteredPatch;

/// Evaluate one arithmetic [`PatchOperation`] over a finite IEEE-754 `f32` value.
pub fn apply_float_operation(
    current: f32,
    operation: PatchOperation,
    operand: f32,
) -> Result<f32, ModError> {
    if !current.is_finite() || !operand.is_finite() {
        return Err(ModError::PatchValidation(
            "float patch operands must be finite".into(),
        ));
    }
    let result = match operation {
        PatchOperation::Set => operand,
        PatchOperation::Add => current + operand,
        PatchOperation::Subtract => current - operand,
        PatchOperation::Multiply => current * operand,
        PatchOperation::Divide => {
            if operand == 0.0 {
                return Err(ModError::PatchValidation(
                    "divide patch cannot use zero".into(),
                ));
            }
            current / operand
        }
    };
    if !result.is_finite() {
        return Err(ModError::PatchValidation(
            "float patch produced non-finite result".into(),
        ));
    }
    Ok(result)
}

/// Evaluate one checked arithmetic operation over an `i32` property value.
fn apply_int32_operation(
    current: i32,
    operation: PatchOperation,
    operand: i32,
) -> Result<i32, ModError> {
    let result = match operation {
        PatchOperation::Set => Some(operand),
        PatchOperation::Add => current.checked_add(operand),
        PatchOperation::Subtract => current.checked_sub(operand),
        PatchOperation::Multiply => current.checked_mul(operand),
        PatchOperation::Divide => {
            if operand == 0 {
                return Err(ModError::PatchValidation(
                    "divide patch cannot use zero".into(),
                ));
            }
            current.checked_div(operand)
        }
    };
    result.ok_or_else(|| ModError::PatchValidation("int32 patch arithmetic overflowed".into()))
}

/// Evaluate one checked arithmetic operation over a `u32` property value.
fn apply_uint32_operation(
    current: u32,
    operation: PatchOperation,
    operand: u32,
) -> Result<u32, ModError> {
    let result = match operation {
        PatchOperation::Set => Some(operand),
        PatchOperation::Add => current.checked_add(operand),
        PatchOperation::Subtract => current.checked_sub(operand),
        PatchOperation::Multiply => current.checked_mul(operand),
        PatchOperation::Divide => {
            if operand == 0 {
                return Err(ModError::PatchValidation(
                    "divide patch cannot use zero".into(),
                ));
            }
            current.checked_div(operand)
        }
    };
    result.ok_or_else(|| ModError::PatchValidation("uint32 patch arithmetic overflowed".into()))
}

/// Convert one validated scalar [`PropValue`] into a runtime Tier A value.
fn runtime_tier_a_from_value(value: &PropValue) -> Result<RuntimeTierAValue, ModError> {
    match value {
        PropValue::Scalar(ScValue::Bool(value)) => Ok(RuntimeTierAValue::Bool(*value)),
        PropValue::Scalar(ScValue::Int32(value)) => Ok(RuntimeTierAValue::Int32(*value)),
        PropValue::Scalar(ScValue::UInt32(value)) => Ok(RuntimeTierAValue::UInt32(*value)),
        PropValue::Scalar(ScValue::Float(value)) => Ok(RuntimeTierAValue::Float(*value)),
        PropValue::Scalar(ScValue::Key(key)) => Ok(RuntimeTierAValue::Key {
            instance: key.instance,
            type_id: key.type_id,
            group: key.group,
        }),
        PropValue::Scalar(ScValue::Vector2(values)) => Ok(RuntimeTierAValue::Vector2(*values)),
        PropValue::Scalar(ScValue::Vector3(values)) => Ok(RuntimeTierAValue::Vector3(*values)),
        PropValue::Scalar(ScValue::ColorRgb { r, g, b }) => Ok(RuntimeTierAValue::ColorRgb {
            r: *r,
            g: *g,
            b: *b,
        }),
        PropValue::Scalar(ScValue::Vector4(values)) => Ok(RuntimeTierAValue::Vector4(*values)),
        PropValue::Scalar(ScValue::ColorRgba { r, g, b, a }) => Ok(RuntimeTierAValue::ColorRgba {
            r: *r,
            g: *g,
            b: *b,
            a: *a,
        }),
        PropValue::Scalar(
            ScValue::String8(_)
            | ScValue::String16(_)
            | ScValue::Text(_)
            | ScValue::BoundingBox { .. }
            | ScValue::Transform(_),
        )
        | PropValue::Array { .. } => Err(ModError::PatchValidation(
            "runtime PROP table patch requires a Tier A inline scalar value".into(),
        )),
    }
}

/// Apply one validated property patch to an existing scalar or array value in a [`PropertyFile`].
fn apply_patch_value(
    existing: &Property,
    patch: &PropertyPatch,
    owner: &str,
) -> Result<PropValue, ModError> {
    if patch.operation == PatchOperation::Set {
        return Ok(patch.value.clone());
    }
    let Kind::Scalar(current) = &existing.kind else {
        return Err(ModError::PatchValidation(format!(
            "mod '{owner}' attempts arithmetic on non-scalar property 0x{:08X}",
            patch.property_id
        )));
    };
    let PropValue::Scalar(operand) = &patch.value else {
        return Err(ModError::PatchValidation(format!(
            "mod '{owner}' attempts arithmetic with a non-scalar value on 0x{:08X}",
            patch.property_id
        )));
    };
    let result = match (current, operand) {
        (ScValue::Float(current), ScValue::Float(operand)) => ScValue::Float(
            apply_float_operation(*current, patch.operation, *operand)
                .map_err(|err| ModError::PatchValidation(format!("mod '{owner}': {err}")))?,
        ),
        (ScValue::Int32(current), ScValue::Int32(operand)) => ScValue::Int32(
            apply_int32_operation(*current, patch.operation, *operand)
                .map_err(|err| ModError::PatchValidation(format!("mod '{owner}': {err}")))?,
        ),
        (ScValue::UInt32(current), ScValue::UInt32(operand)) => ScValue::UInt32(
            apply_uint32_operation(*current, patch.operation, *operand)
                .map_err(|err| ModError::PatchValidation(format!("mod '{owner}': {err}")))?,
        ),
        _ => {
            return Err(ModError::PatchValidation(format!(
                "mod '{owner}' targets property 0x{:08X} with incompatible value type for operation '{}'",
                patch.property_id,
                patch.operation.as_str()
            )));
        }
    };
    Ok(PropValue::Scalar(result))
}

/// Apply an ordered slice of [`RegisteredPatch`] entries to a cloned [`PropertyFile`].
///
/// Existing properties must match the declared type; [`PatchOperation::Set`] may insert a new
/// property when its hash is absent. Encoding flags are preserved when shape-compatible and
/// otherwise synthesized canonically before [`PropertyFile::validate_declared_strides`] is checked.
pub fn apply_patches_to_property_file(
    base: &PropertyFile,
    patches: &[RegisteredPatch],
) -> Result<PropertyFile, ModError> {
    let mut output = base.clone();
    for registered in patches {
        if registered.owner.is_empty() {
            return Err(ModError::PatchValidation(
                "registered patch ownership does not match".into(),
            ));
        }
        for patch in &registered.patch.properties {
            patch.validate()?;
            let expected_type = patch.value_type.to_prop_type();
            if let Some(index) = output
                .values
                .iter()
                .position(|property| property.hash == patch.property_id)
            {
                let existing = &output.values[index];
                if existing.prop_type != expected_type {
                    return Err(ModError::PatchValidation(format!(
                        "mod '{}' targets property 0x{:08X} with type '{}' incompatible with base type '{}'",
                        registered.owner,
                        patch.property_id,
                        patch.value_type.as_str(),
                        existing.prop_type.name()
                    )));
                }
                let existing_encoding = existing.encoding;
                let new_value = apply_patch_value(existing, patch, &registered.owner)?;
                let replacement = new_value
                    .to_sc_property(patch.property_id, Some(existing_encoding))
                    .map_err(|err| {
                        ModError::PatchValidation(format!(
                            "mod '{}' property 0x{:08X}: {err}",
                            registered.owner, patch.property_id
                        ))
                    })?;
                let target = &mut output.values[index];
                target.kind = replacement.kind;
                target.encoding = replacement.encoding;
            } else {
                if patch.operation != PatchOperation::Set {
                    return Err(ModError::PatchValidation(format!(
                        "mod '{}' targets missing property 0x{:08X} with operation '{}'",
                        registered.owner,
                        patch.property_id,
                        patch.operation.as_str()
                    )));
                }
                let inserted = patch
                    .value
                    .to_sc_property(patch.property_id, None)
                    .map_err(|err| {
                        ModError::PatchValidation(format!(
                            "mod '{}' property 0x{:08X}: {err}",
                            registered.owner, patch.property_id
                        ))
                    })?;
                output.values.push(inserted);
            }
        }
    }
    output.claimed_count = u32::try_from(output.values.len()).map_err(|_| {
        ModError::PatchValidation("patched property file entry count exceeds u32".into())
    })?;
    output.validate_declared_strides().map_err(|err| {
        ModError::PatchValidation(format!(
            "patched property file failed declared stride validation: {err}"
        ))
    })?;
    Ok(output)
}

/// Apply an ordered slice of [`RegisteredPatch`] entries against a validated runtime PROP record vector.
///
/// Supports all ten Tier A inline scalar types; Tier B types and array patches fail with
/// [`ModError::PatchValidation`] because they require the `0x00B1B104` DBPF overlay path.
pub fn apply_patch_sequence(
    target: Tgi,
    vanilla: &[RuntimePropertyRecord],
    patches: &[RegisteredPatch],
) -> Result<Vec<RuntimePropertyRecord>, ModError> {
    if validate_runtime_property_table(vanilla, vanilla.len()) != RuntimeTableStatus::Valid {
        return Err(ModError::PatchValidation(
            "vanilla runtime property table failed count or strict-sort validation".into(),
        ));
    }
    let mut candidate = vanilla.to_vec();
    for registered in patches {
        if registered.owner.is_empty() || registered.patch.target != target {
            return Err(ModError::PatchValidation(
                "registered patch ownership or target does not match".into(),
            ));
        }
        for patch in &registered.patch.properties {
            patch.validate()?;
            if patch.value.is_array() {
                return Err(ModError::PatchValidation(format!(
                    "mod '{}' targets property 0x{:08X} with an array value unsupported by the runtime table path",
                    registered.owner, patch.property_id
                )));
            }
            let prop_type = patch.value_type.to_prop_type();
            if !matches!(
                prop_type,
                PropType::Bool
                    | PropType::Int32
                    | PropType::UInt32
                    | PropType::Float
                    | PropType::Key
                    | PropType::Vector2
                    | PropType::Vector3
                    | PropType::ColorRgb
                    | PropType::Vector4
                    | PropType::ColorRgba
            ) {
                return Err(ModError::PatchValidation(format!(
                    "mod '{}' targets property 0x{:08X} with Tier B type '{}' unsupported by the runtime table path",
                    registered.owner,
                    patch.property_id,
                    patch.value_type.as_str()
                )));
            }
            let index = candidate
                .binary_search_by_key(&patch.property_id, |entry| entry.id)
                .map_err(|_| {
                    ModError::PatchValidation(format!(
                        "mod '{}' targets missing property 0x{:08X} on {target}",
                        registered.owner, patch.property_id
                    ))
                })?;
            let expected_metadata = runtime_metadata_for_scalar(prop_type.file_type());
            if candidate[index].metadata != expected_metadata {
                return Err(ModError::PatchValidation(format!(
                    "mod '{}' targets property 0x{:08X} with incompatible runtime metadata 0x{:08X} (expected 0x{expected_metadata:08X})",
                    registered.owner, patch.property_id, candidate[index].metadata
                )));
            }
            let current = read_runtime_tier_a(&candidate, patch.property_id).map_err(|status| {
                ModError::PatchValidation(format!(
                    "mod '{}' couldn't read property 0x{:08X}: {status}",
                    registered.owner, patch.property_id
                ))
            })?;
            let operand = runtime_tier_a_from_value(&patch.value).map_err(|err| {
                ModError::PatchValidation(format!("mod '{}': {err}", registered.owner))
            })?;
            let updated = match (patch.operation, current, operand) {
                (PatchOperation::Set, _, operand) => operand,
                (
                    operation,
                    RuntimeTierAValue::Float(current),
                    RuntimeTierAValue::Float(operand),
                ) => RuntimeTierAValue::Float(
                    apply_float_operation(current, operation, operand).map_err(|err| {
                        ModError::PatchValidation(format!("mod '{}': {err}", registered.owner))
                    })?,
                ),
                (
                    operation,
                    RuntimeTierAValue::Int32(current),
                    RuntimeTierAValue::Int32(operand),
                ) => RuntimeTierAValue::Int32(
                    apply_int32_operation(current, operation, operand).map_err(|err| {
                        ModError::PatchValidation(format!("mod '{}': {err}", registered.owner))
                    })?,
                ),
                (
                    operation,
                    RuntimeTierAValue::UInt32(current),
                    RuntimeTierAValue::UInt32(operand),
                ) => RuntimeTierAValue::UInt32(
                    apply_uint32_operation(current, operation, operand).map_err(|err| {
                        ModError::PatchValidation(format!("mod '{}': {err}", registered.owner))
                    })?,
                ),
                _ => {
                    return Err(ModError::PatchValidation(format!(
                        "mod '{}' cannot apply operation '{}' to property 0x{:08X} type '{}'",
                        registered.owner,
                        patch.operation.as_str(),
                        patch.property_id,
                        patch.value_type.as_str()
                    )));
                }
            };
            patch_runtime_tier_a(&mut candidate, patch.property_id, updated).map_err(|status| {
                ModError::PatchValidation(format!(
                    "mod '{}' couldn't patch property 0x{:08X}: {status}",
                    registered.owner, patch.property_id
                ))
            })?;
        }
    }
    Ok(candidate)
}
