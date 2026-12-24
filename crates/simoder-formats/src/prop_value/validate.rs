//! Validation, bitwise equality, and canonical encoding selection for [`super::PropValue`].

use super::{PropValue, PropValueLimits};

/// Return the canonical [`sc_properties::PropType`] for one scalar `sc_properties::Value`.
pub(super) fn value_prop_type(value: &sc_properties::Value) -> sc_properties::PropType {
    use sc_properties::{PropType, Value};
    match value {
        Value::Bool(_) => PropType::Bool,
        Value::Int32(_) => PropType::Int32,
        Value::UInt32(_) => PropType::UInt32,
        Value::Float(_) => PropType::Float,
        Value::Key(_) => PropType::Key,
        Value::Text(_) => PropType::Text,
        Value::String8(_) => PropType::String8,
        Value::String16(_) => PropType::String16,
        Value::ColorRgb { .. } => PropType::ColorRgb,
        Value::ColorRgba { .. } => PropType::ColorRgba,
        Value::Vector2(_) => PropType::Vector2,
        Value::Vector3(_) => PropType::Vector3,
        Value::Vector4(_) => PropType::Vector4,
        Value::BoundingBox { .. } => PropType::BoundingBox,
        Value::Transform(_) => PropType::Transform,
    }
}

/// Return `true` when one `value` variant matches the declared `prop_type`.
pub(super) fn value_matches_prop_type(
    prop_type: sc_properties::PropType,
    value: &sc_properties::Value,
) -> bool {
    use sc_properties::{PropType, Value};
    matches!(
        (prop_type, value),
        (PropType::Bool, Value::Bool(_))
            | (PropType::Int32, Value::Int32(_))
            | (PropType::UInt32, Value::UInt32(_))
            | (PropType::Float, Value::Float(_))
            | (PropType::Key, Value::Key(_))
            | (PropType::Text, Value::Text(_))
            | (PropType::String8, Value::String8(_))
            | (PropType::String16, Value::String16(_))
            | (PropType::Vector2, Value::Vector2(_))
            | (PropType::Vector3, Value::Vector3(_))
            | (PropType::ColorRgb, Value::ColorRgb { .. })
            | (PropType::Vector4, Value::Vector4(_))
            | (PropType::ColorRgba, Value::ColorRgba { .. })
            | (PropType::Transform, Value::Transform(_))
            | (PropType::BoundingBox, Value::BoundingBox { .. })
    )
}

/// Validate one scalar value's finite floats, string bytes, and transform encoding shape.
pub(super) fn validate_value(
    value: &sc_properties::Value,
    limits: PropValueLimits,
) -> Result<(), String> {
    use sc_properties::Value;
    match value {
        Value::Float(component) => validate_finite(*component, "float"),
        Value::Vector2(values) => values
            .iter()
            .enumerate()
            .try_for_each(|(index, component)| {
                validate_finite(*component, &format!("vector2[{index}]"))
            }),
        Value::Vector3(values) => values
            .iter()
            .enumerate()
            .try_for_each(|(index, component)| {
                validate_finite(*component, &format!("vector3[{index}]"))
            }),
        Value::Vector4(values) => values
            .iter()
            .enumerate()
            .try_for_each(|(index, component)| {
                validate_finite(*component, &format!("vector4[{index}]"))
            }),
        Value::ColorRgb { r, g, b } => {
            validate_finite(*r, "colorRgb.r")?;
            validate_finite(*g, "colorRgb.g")?;
            validate_finite(*b, "colorRgb.b")
        }
        Value::ColorRgba { r, g, b, a } => {
            validate_finite(*r, "colorRgba.r")?;
            validate_finite(*g, "colorRgba.g")?;
            validate_finite(*b, "colorRgba.b")?;
            validate_finite(*a, "colorRgba.a")
        }
        Value::BoundingBox { min, max } => {
            min.iter()
                .chain(max.iter())
                .enumerate()
                .try_for_each(|(index, component)| {
                    validate_finite(*component, &format!("bbox[{index}]"))
                })
        }
        Value::Transform(transform) => {
            if let Some(unknown) = transform.unknown {
                validate_finite(unknown, "transform.unknown")?;
            }
            for (index, component) in transform.matrix.iter().enumerate() {
                validate_finite(*component, &format!("transform.matrix[{index}]"))?;
            }
            let expected_len = match transform.flags {
                0x0C => 3,
                0x0D => 4,
                _ => 12,
            };
            if transform.matrix.len() != expected_len {
                return Err(format!(
                    "transform flags {:#06x} requires {} matrix floats, got {}",
                    transform.flags,
                    expected_len,
                    transform.matrix.len()
                ));
            }
            if (transform.flags == 15) != transform.unknown.is_some() {
                return Err(format!(
                    "transform flags {:#06x} requires unknown={}",
                    transform.flags,
                    transform.flags == 15
                ));
            }
            Ok(())
        }
        Value::String8(text) => validate_string_bytes(text.len(), "string8", limits),
        Value::String16(text) => {
            let bytes = text.encode_utf16().count().saturating_mul(2);
            validate_string_bytes(bytes, "string16", limits)
        }
        Value::Bool(_) | Value::Int32(_) | Value::UInt32(_) | Value::Key(_) | Value::Text(_) => {
            Ok(())
        }
    }
}

/// Reject non-finite `f32` components with a field-oriented diagnostic.
pub(super) fn validate_finite(value: f32, field: &str) -> Result<(), String> {
    if value.is_finite() {
        Ok(())
    } else {
        Err(format!("PROP {field} must be finite (got {value})"))
    }
}

/// Enforce the configured maximum string bytes for a string payload.
fn validate_string_bytes(bytes: usize, kind: &str, limits: PropValueLimits) -> Result<(), String> {
    if bytes > limits.max_string_bytes {
        Err(format!(
            "PROP {kind} payload length {bytes} exceeds {} (set {} to raise)",
            limits.max_string_bytes,
            super::PROP_STRING_BYTES_ENV
        ))
    } else {
        Ok(())
    }
}

/// Compare two `f32` values by bit pattern only.
fn same_bits_f32(left: f32, right: f32) -> bool {
    left.to_bits() == right.to_bits()
}

/// Compare two `f32` slices by bit pattern only.
fn same_bits_f32_slice(left: &[f32], right: &[f32]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|(left, right)| same_bits_f32(*left, *right))
}

/// Compare two scalar `sc_properties::Value` values using exact float bit comparisons.
pub(super) fn same_bits_value(left: &sc_properties::Value, right: &sc_properties::Value) -> bool {
    use sc_properties::Value;
    match (left, right) {
        (Value::Bool(left), Value::Bool(right)) => left == right,
        (Value::Int32(left), Value::Int32(right)) => left == right,
        (Value::UInt32(left), Value::UInt32(right)) => left == right,
        (Value::Float(left), Value::Float(right)) => same_bits_f32(*left, *right),
        (Value::Key(left), Value::Key(right)) => left == right,
        (Value::Text(left), Value::Text(right)) => left == right,
        (Value::String8(left), Value::String8(right)) => left == right,
        (Value::String16(left), Value::String16(right)) => left == right,
        (Value::Vector2(left), Value::Vector2(right)) => same_bits_f32_slice(left, right),
        (Value::Vector3(left), Value::Vector3(right)) => same_bits_f32_slice(left, right),
        (Value::Vector4(left), Value::Vector4(right)) => same_bits_f32_slice(left, right),
        (
            Value::ColorRgb {
                r: lr,
                g: lg,
                b: lb,
            },
            Value::ColorRgb {
                r: rr,
                g: rg,
                b: rb,
            },
        ) => same_bits_f32(*lr, *rr) && same_bits_f32(*lg, *rg) && same_bits_f32(*lb, *rb),
        (
            Value::ColorRgba {
                r: lr,
                g: lg,
                b: lb,
                a: la,
            },
            Value::ColorRgba {
                r: rr,
                g: rg,
                b: rb,
                a: ra,
            },
        ) => {
            same_bits_f32(*lr, *rr)
                && same_bits_f32(*lg, *rg)
                && same_bits_f32(*lb, *rb)
                && same_bits_f32(*la, *ra)
        }
        (
            Value::BoundingBox {
                min: lmin,
                max: lmax,
            },
            Value::BoundingBox {
                min: rmin,
                max: rmax,
            },
        ) => same_bits_f32_slice(lmin, rmin) && same_bits_f32_slice(lmax, rmax),
        (Value::Transform(left), Value::Transform(right)) => {
            left.flags == right.flags
                && match (left.unknown, right.unknown) {
                    (None, None) => true,
                    (Some(left), Some(right)) => same_bits_f32(left, right),
                    _ => false,
                }
                && same_bits_f32_slice(&left.matrix, &right.matrix)
        }
        _ => false,
    }
}

/// Return `true` when `flags` encode an array shape (`flags & 0x30 != 0`, `flags & 0x40 == 0`).
fn is_array_encoding(flags: u16) -> bool {
    flags & 0x30 != 0 && flags & 0x40 == 0
}

/// Return `true` when `flags` encode a scalar shape (`flags & 0x30 == 0`).
fn is_scalar_encoding(flags: u16) -> bool {
    flags & 0x30 == 0
}

/// Select canonical or shape-compatible encoding for a validated [`PropValue`].
pub(super) fn select_encoding(
    value: &PropValue,
    existing: Option<sc_properties::PropertyEncoding>,
) -> sc_properties::PropertyEncoding {
    match value {
        PropValue::Scalar(sc_properties::Value::String8(text)) => match existing {
            Some(encoding) if is_scalar_encoding(encoding.flags) => {
                let flags = if encoding.flags & 0x100 != 0 && text.len() > u8::MAX as usize {
                    encoding.flags & !0x100
                } else {
                    encoding.flags
                };
                sc_properties::PropertyEncoding {
                    flags,
                    array_item_size: None,
                }
            }
            _ => sc_properties::PropertyEncoding {
                flags: 0,
                array_item_size: None,
            },
        },
        PropValue::Scalar(_) => match existing {
            Some(encoding) if is_scalar_encoding(encoding.flags) => {
                sc_properties::PropertyEncoding {
                    flags: encoding.flags,
                    array_item_size: None,
                }
            }
            _ => sc_properties::PropertyEncoding {
                flags: 0,
                array_item_size: None,
            },
        },
        PropValue::Array { prop_type, .. } => {
            let canonical_stride = sc_properties::legal_declared_stride(*prop_type);
            match existing {
                Some(encoding)
                    if is_array_encoding(encoding.flags)
                        && match canonical_stride {
                            Some(legal) => encoding.array_item_size == Some(legal),
                            None => encoding.array_item_size.is_none_or(|size| size >= 0),
                        } =>
                {
                    sc_properties::PropertyEncoding {
                        flags: encoding.flags,
                        array_item_size: Some(encoding.array_item_size.unwrap_or(0)),
                    }
                }
                _ => sc_properties::PropertyEncoding {
                    flags: 0,
                    array_item_size: Some(canonical_stride.unwrap_or(0)),
                },
            }
        }
    }
}
