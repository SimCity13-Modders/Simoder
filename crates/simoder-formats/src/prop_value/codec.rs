//! Canonical tagged JSON DTO conversion for [`super::PropValue`].

use super::validate::validate_finite;

/// Convert one `sc_properties::Value` into its canonical JSON inner value.
pub(super) fn value_to_json(value: &sc_properties::Value) -> Result<serde_json::Value, String> {
    use sc_properties::Value;
    let json = match value {
        Value::Bool(value) => serde_json::Value::Bool(*value),
        Value::Int32(value) => serde_json::Value::from(*value),
        Value::UInt32(value) => serde_json::Value::from(*value),
        Value::Float(value) => json_f32_number(*value, "float")?,
        Value::Key(key) => {
            let mut map = serde_json::Map::new();
            map.insert("instance".into(), serde_json::Value::from(key.instance));
            map.insert("typeId".into(), serde_json::Value::from(key.type_id));
            map.insert("group".into(), serde_json::Value::from(key.group));
            serde_json::Value::Object(map)
        }
        Value::Text(text) => {
            let mut map = serde_json::Map::new();
            map.insert("tableId".into(), serde_json::Value::from(text.table_id));
            map.insert(
                "instanceId".into(),
                serde_json::Value::from(text.instance_id),
            );
            serde_json::Value::Object(map)
        }
        Value::String8(text) | Value::String16(text) => serde_json::Value::String(text.clone()),
        Value::Vector2(values) => json_f32_object(&[("x", values[0]), ("y", values[1])])?,
        Value::Vector3(values) => {
            json_f32_object(&[("x", values[0]), ("y", values[1]), ("z", values[2])])?
        }
        Value::Vector4(values) => json_f32_object(&[
            ("x", values[0]),
            ("y", values[1]),
            ("z", values[2]),
            ("w", values[3]),
        ])?,
        Value::ColorRgb { r, g, b } => json_f32_object(&[("r", *r), ("g", *g), ("b", *b)])?,
        Value::ColorRgba { r, g, b, a } => {
            json_f32_object(&[("r", *r), ("g", *g), ("b", *b), ("a", *a)])?
        }
        Value::BoundingBox { min, max } => {
            let mut map = serde_json::Map::new();
            map.insert("min".into(), json_f32_array(min, "bbox.min")?);
            map.insert("max".into(), json_f32_array(max, "bbox.max")?);
            serde_json::Value::Object(map)
        }
        Value::Transform(transform) => {
            let mut map = serde_json::Map::new();
            map.insert("flags".into(), serde_json::Value::from(transform.flags));
            map.insert(
                "matrix".into(),
                json_f32_array(&transform.matrix, "transform.matrix")?,
            );
            if let Some(unknown) = transform.unknown {
                map.insert(
                    "unknown".into(),
                    json_f32_number(unknown, "transform.unknown")?,
                );
            }
            serde_json::Value::Object(map)
        }
    };
    Ok(json)
}

/// Convert one finite `f32` into a JSON number.
fn json_f32_number(value: f32, field: &str) -> Result<serde_json::Value, String> {
    validate_finite(value, field)?;
    serde_json::Number::from_f64(f64::from(value))
        .map(serde_json::Value::Number)
        .ok_or_else(|| format!("PROP {field} must be a finite float32"))
}

/// Build a JSON array from `f32` components.
fn json_f32_array(values: &[f32], field: &str) -> Result<serde_json::Value, String> {
    let mut out = Vec::with_capacity(values.len());
    for &value in values {
        out.push(json_f32_number(value, field)?);
    }
    Ok(serde_json::Value::Array(out))
}

/// Build a JSON object from named `f32` fields.
fn json_f32_object(fields: &[(&str, f32)]) -> Result<serde_json::Value, String> {
    let mut map = serde_json::Map::new();
    for &(name, value) in fields {
        map.insert(name.into(), json_f32_number(value, name)?);
    }
    Ok(serde_json::Value::Object(map))
}

/// Parse one JSON number into a finite `f32`.
fn json_f32(value: &serde_json::Value, field: &str) -> Result<f32, String> {
    let Some(number) = value.as_f64() else {
        return Err(format!("PROP field '{field}' must be a number"));
    };
    if !number.is_finite() || number.abs() > f64::from(f32::MAX) {
        return Err(format!(
            "PROP field '{field}' must fit within finite IEEE-754 float32 range"
        ));
    }
    let narrowed = number as f32;
    validate_finite(narrowed, field)?;
    Ok(narrowed)
}

/// Parse one JSON number into a `u32`, accepting exact integral floats from script numbers.
fn json_u32(value: &serde_json::Value, field: &str) -> Result<u32, String> {
    if let Some(number) = value.as_u64() {
        return u32::try_from(number).map_err(|_| format!("PROP field '{field}' must fit uint32"));
    }
    if let Some(number) = value.as_i64() {
        return u32::try_from(number).map_err(|_| format!("PROP field '{field}' must fit uint32"));
    }
    if let Some(number) = value.as_f64()
        && number.is_finite()
        && number.fract() == 0.0
        && (0.0..=f64::from(u32::MAX)).contains(&number)
    {
        return Ok(number as u32);
    }
    Err(format!("PROP field '{field}' must be an exact uint32"))
}

/// Parse one JSON number into an `i32`, accepting exact integral floats from script numbers.
fn json_i32(value: &serde_json::Value, field: &str) -> Result<i32, String> {
    if let Some(number) = value.as_i64() {
        return i32::try_from(number).map_err(|_| format!("PROP field '{field}' must fit int32"));
    }
    if let Some(number) = value.as_u64() {
        return i32::try_from(number).map_err(|_| format!("PROP field '{field}' must fit int32"));
    }
    if let Some(number) = value.as_f64()
        && number.is_finite()
        && number.fract() == 0.0
        && (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&number)
    {
        return Ok(number as i32);
    }
    Err(format!("PROP field '{field}' must be an exact int32"))
}

/// Parse one JSON number into a `u16`.
fn json_u16(value: &serde_json::Value, field: &str) -> Result<u16, String> {
    let number = json_u32(value, field)?;
    u16::try_from(number).map_err(|_| format!("PROP field '{field}' must fit uint16"))
}

/// Borrow a JSON object map for one structured payload field.
fn expect_object<'a>(
    value: &'a serde_json::Value,
    field: &str,
) -> Result<&'a serde_json::Map<String, serde_json::Value>, String> {
    value
        .as_object()
        .ok_or_else(|| format!("PROP field '{field}' must be a structured object"))
}

/// Reject unknown keys on a structured payload object.
fn reject_unknown_fields(
    map: &serde_json::Map<String, serde_json::Value>,
    allowed: &[&str],
    field: &str,
) -> Result<(), String> {
    for key in map.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(format!("PROP field '{field}' has unknown key '{key}'"));
        }
    }
    Ok(())
}

/// Return the first present alias field on a structured payload object.
fn alias_field<'a>(
    map: &'a serde_json::Map<String, serde_json::Value>,
    names: &[&str],
) -> Option<&'a serde_json::Value> {
    names.iter().find_map(|name| map.get(*name))
}

/// Require one structured field by alias names.
fn require_field<'a>(
    map: &'a serde_json::Map<String, serde_json::Value>,
    names: &[&str],
    field: &str,
) -> Result<&'a serde_json::Value, String> {
    alias_field(map, names).ok_or_else(|| format!("PROP field '{field}' is required"))
}

/// Parse an array or object encoded float vector of exact length `len`.
fn json_vector(
    value: &serde_json::Value,
    field: &str,
    object_keys: &[&str],
    len: usize,
) -> Result<Vec<f32>, String> {
    if let Some(items) = value.as_array() {
        if items.len() != len {
            return Err(format!("PROP field '{field}' requires {len} components"));
        }
        return items
            .iter()
            .enumerate()
            .map(|(index, item)| json_f32(item, &format!("{field}[{index}]")))
            .collect();
    }
    let map = expect_object(value, field)?;
    reject_unknown_fields(map, object_keys, field)?;
    object_keys
        .iter()
        .map(|key| json_f32(require_field(map, &[*key], &format!("{field}.{key}"))?, key))
        .collect()
}

/// Parse one typed inner JSON payload into a `sc_properties::Value`.
pub(super) fn value_from_json(
    prop_type: sc_properties::PropType,
    value: &serde_json::Value,
) -> Result<sc_properties::Value, String> {
    use sc_properties::{PropType, Value};
    match prop_type {
        PropType::Bool => value
            .as_bool()
            .map(Value::Bool)
            .ok_or_else(|| "PROP field 'value' must be a boolean".into()),
        PropType::Int32 => json_i32(value, "value").map(Value::Int32),
        PropType::UInt32 => json_u32(value, "value").map(Value::UInt32),
        PropType::Float => json_f32(value, "value").map(Value::Float),
        PropType::String8 => value
            .as_str()
            .map(|text| Value::String8(text.to_string()))
            .ok_or_else(|| "PROP field 'value' must be a string".into()),
        PropType::String16 => value
            .as_str()
            .map(|text| Value::String16(text.to_string()))
            .ok_or_else(|| "PROP field 'value' must be a string".into()),
        PropType::Key => {
            let map = expect_object(value, "value")?;
            reject_unknown_fields(
                map,
                &["instance", "typeId", "type_id", "type", "group"],
                "value",
            )?;
            let instance = require_field(map, &["instance"], "value.instance")?;
            let type_id = require_field(map, &["typeId", "type_id", "type"], "value.typeId")?;
            let group = require_field(map, &["group"], "value.group")?;
            Ok(Value::Key(sc_properties::Key {
                instance: json_u32(instance, "value.instance")?,
                type_id: json_u32(type_id, "value.typeId")?,
                group: json_u32(group, "value.group")?,
            }))
        }
        PropType::Text => {
            let map = expect_object(value, "value")?;
            reject_unknown_fields(
                map,
                &["tableId", "table_id", "instanceId", "instance_id"],
                "value",
            )?;
            let table_id = require_field(map, &["tableId", "table_id"], "value.tableId")?;
            let instance_id =
                require_field(map, &["instanceId", "instance_id"], "value.instanceId")?;
            Ok(Value::Text(sc_properties::Text {
                table_id: json_u32(table_id, "value.tableId")?,
                instance_id: json_u32(instance_id, "value.instanceId")?,
            }))
        }
        PropType::Vector2 => {
            let parsed = json_vector(value, "value", &["x", "y"], 2)?;
            Ok(Value::Vector2([parsed[0], parsed[1]]))
        }
        PropType::Vector3 => {
            let parsed = json_vector(value, "value", &["x", "y", "z"], 3)?;
            Ok(Value::Vector3([parsed[0], parsed[1], parsed[2]]))
        }
        PropType::Vector4 => {
            let parsed = json_vector(value, "value", &["x", "y", "z", "w"], 4)?;
            Ok(Value::Vector4([parsed[0], parsed[1], parsed[2], parsed[3]]))
        }
        PropType::ColorRgb => {
            let parsed = json_vector(value, "value", &["r", "g", "b"], 3)?;
            Ok(Value::ColorRgb {
                r: parsed[0],
                g: parsed[1],
                b: parsed[2],
            })
        }
        PropType::ColorRgba => {
            let parsed = json_vector(value, "value", &["r", "g", "b", "a"], 4)?;
            Ok(Value::ColorRgba {
                r: parsed[0],
                g: parsed[1],
                b: parsed[2],
                a: parsed[3],
            })
        }
        PropType::Transform => {
            let map = expect_object(value, "value")?;
            reject_unknown_fields(map, &["flags", "matrix", "unknown"], "value")?;
            let flags = json_u16(
                require_field(map, &["flags"], "value.flags")?,
                "value.flags",
            )?;
            let Some(matrix_values) = require_field(map, &["matrix"], "value.matrix")?.as_array()
            else {
                return Err("PROP field 'value.matrix' must be an array".into());
            };
            let mut matrix = Vec::with_capacity(matrix_values.len());
            for (index, component) in matrix_values.iter().enumerate() {
                matrix.push(json_f32(component, &format!("value.matrix[{index}]"))?);
            }
            let unknown = match map.get("unknown") {
                None | Some(serde_json::Value::Null) => None,
                Some(component) => Some(json_f32(component, "value.unknown")?),
            };
            Ok(Value::Transform(sc_properties::Transform {
                flags,
                unknown,
                matrix,
            }))
        }
        PropType::BoundingBox => {
            let map = expect_object(value, "value")?;
            reject_unknown_fields(map, &["min", "max"], "value")?;
            let min =
                parse_f32_fixed::<3>(require_field(map, &["min"], "value.min")?, "value.min")?;
            let max =
                parse_f32_fixed::<3>(require_field(map, &["max"], "value.max")?, "value.max")?;
            Ok(Value::BoundingBox { min, max })
        }
    }
}

/// Parse a fixed-length JSON number array into `[f32; N]`.
fn parse_f32_fixed<const N: usize>(
    value: &serde_json::Value,
    field: &str,
) -> Result<[f32; N], String> {
    let Some(items) = value.as_array() else {
        return Err(format!("PROP field '{field}' must be an array"));
    };
    if items.len() != N {
        return Err(format!("PROP field '{field}' requires {N} components"));
    }
    let mut out = [0.0_f32; N];
    for (index, item) in items.iter().enumerate() {
        out[index] = json_f32(item, &format!("{field}[{index}]"))?;
    }
    Ok(out)
}
