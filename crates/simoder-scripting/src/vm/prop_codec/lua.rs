//! Luau value <-> canonical JSON conversion for the shared `simoder.props` contract.

use std::collections::BTreeMap;

use serde_json::{Map, Value as JsonValue};
use simoder_formats::PropErrorCode;

use crate::types::ScriptError;

use super::prop_error;

/// Convert one Luau value into JSON for the shared PROP contract.
pub fn lua_value_to_json(value: &mlua::Value) -> Result<JsonValue, ScriptError> {
    match value {
        mlua::Value::Nil => Ok(JsonValue::Null),
        mlua::Value::Boolean(flag) => Ok(JsonValue::Bool(*flag)),
        mlua::Value::Integer(number) => Ok(JsonValue::from(*number)),
        mlua::Value::Number(number) => {
            if !number.is_finite() {
                return Err(prop_error(
                    PropErrorCode::PropRange,
                    "PROP numeric argument must be finite",
                ));
            }
            serde_json::Number::from_f64(*number)
                .map(JsonValue::Number)
                .ok_or_else(|| {
                    prop_error(
                        PropErrorCode::PropRange,
                        "PROP numeric argument must be finite",
                    )
                })
        }
        mlua::Value::String(text) => Ok(JsonValue::String(
            text.to_str()
                .map_err(|err| ScriptError::PropApiError(err.to_string()))?
                .to_string(),
        )),
        mlua::Value::Table(table) => lua_table_to_json(table),
        _ => Err(prop_error(
            PropErrorCode::PropRange,
            "unsupported Lua value for PROP contract",
        )),
    }
}

/// Convert one Luau table (dense sequence or string-keyed object) into JSON.
fn lua_table_to_json(table: &mlua::Table) -> Result<JsonValue, ScriptError> {
    let mut indices: BTreeMap<i64, JsonValue> = BTreeMap::new();
    let mut map = Map::new();
    for entry in table.pairs::<mlua::Value, mlua::Value>() {
        let (key, value) = entry.map_err(|err| ScriptError::PropApiError(err.to_string()))?;
        let json_value = lua_value_to_json(&value)?;
        match key {
            mlua::Value::Integer(index) => {
                #[allow(clippy::useless_conversion)]
                let index = i64::from(index);
                if index < 1 || indices.insert(index, json_value).is_some() {
                    return Err(prop_error(
                        PropErrorCode::PropRange,
                        "PROP table sequence must use unique positive integer keys",
                    ));
                }
            }
            mlua::Value::Number(number) => {
                if !number.is_finite()
                    || number.fract() != 0.0
                    || number < 1.0
                    || number > i64::MAX as f64
                {
                    return Err(prop_error(
                        PropErrorCode::PropRange,
                        "PROP table cannot mix array and object keys",
                    ));
                }
                let index = number as i64;
                if indices.insert(index, json_value).is_some() {
                    return Err(prop_error(
                        PropErrorCode::PropRange,
                        "PROP table sequence must use unique integer keys",
                    ));
                }
            }
            mlua::Value::String(key) => {
                let key = key
                    .to_str()
                    .map_err(|err| ScriptError::PropApiError(err.to_string()))?
                    .to_string();
                map.insert(key, json_value);
            }
            _ => {
                return Err(prop_error(
                    PropErrorCode::PropRange,
                    "PROP table keys must be integers or strings",
                ));
            }
        }
    }
    if !indices.is_empty() && !map.is_empty() {
        return Err(prop_error(
            PropErrorCode::PropRange,
            "PROP table cannot mix array and object keys",
        ));
    }
    if !indices.is_empty() {
        let len = indices.len() as i64;
        if !indices.keys().copied().eq(1..=len) {
            return Err(prop_error(
                PropErrorCode::PropRange,
                "PROP table sequence must have contiguous 1..n indices",
            ));
        }
        return Ok(JsonValue::Array(indices.into_values().collect()));
    }
    Ok(JsonValue::Object(map))
}

/// Convert JSON into a Luau value for the shared PROP contract.
pub fn json_to_lua_value(lua: &mlua::Lua, value: &JsonValue) -> Result<mlua::Value, ScriptError> {
    match value {
        JsonValue::Null => Ok(mlua::Value::Nil),
        JsonValue::Bool(flag) => Ok(mlua::Value::Boolean(*flag)),
        JsonValue::Number(number) => Ok(mlua::Value::Number(number.as_f64().ok_or_else(|| {
            ScriptError::PropApiError("JSON number cannot be represented in Luau".into())
        })?)),
        JsonValue::String(text) => Ok(mlua::Value::String(
            lua.create_string(text)
                .map_err(|err| ScriptError::PropApiError(err.to_string()))?,
        )),
        JsonValue::Array(items) => {
            let table = lua
                .create_table()
                .map_err(|err| ScriptError::PropApiError(err.to_string()))?;
            for (index, item) in items.iter().enumerate() {
                let converted = json_to_lua_value(lua, item)?;
                table
                    .set(index + 1, converted)
                    .map_err(|err| ScriptError::PropApiError(err.to_string()))?;
            }
            table.set_readonly(true);
            Ok(mlua::Value::Table(table))
        }
        JsonValue::Object(map) => {
            let table = lua
                .create_table()
                .map_err(|err| ScriptError::PropApiError(err.to_string()))?;
            for (key, item) in map {
                if item.is_null() {
                    continue;
                }
                let converted = json_to_lua_value(lua, item)?;
                table
                    .set(key.as_str(), converted)
                    .map_err(|err| ScriptError::PropApiError(err.to_string()))?;
            }
            table.set_readonly(true);
            Ok(mlua::Value::Table(table))
        }
    }
}
