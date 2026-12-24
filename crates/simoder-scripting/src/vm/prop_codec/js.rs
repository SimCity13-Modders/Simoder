//! QuickJS value <-> canonical JSON conversion for the shared `simoder.props` contract.

use serde_json::{Map, Value as JsonValue};
use simoder_formats::PropErrorCode;

use crate::types::ScriptError;

use super::prop_error;

/// Convert one QuickJS value into JSON for the shared PROP contract.
pub fn js_value_to_json(value: &rquickjs::Value) -> Result<JsonValue, ScriptError> {
    if value.is_undefined() || value.is_null() {
        return Ok(JsonValue::Null);
    }
    if let Some(flag) = value.as_bool() {
        return Ok(JsonValue::Bool(flag));
    }
    if value.is_number() {
        let number = value
            .as_number()
            .ok_or_else(|| ScriptError::PropApiError("invalid JavaScript number".into()))?;
        if !number.is_finite() {
            return Err(prop_error(
                PropErrorCode::PropRange,
                "PROP numeric argument must be finite",
            ));
        }
        return serde_json::Number::from_f64(number)
            .map(JsonValue::Number)
            .ok_or_else(|| {
                prop_error(
                    PropErrorCode::PropRange,
                    "PROP numeric argument must be finite",
                )
            });
    }
    if value.is_string() {
        let text = value
            .as_string()
            .ok_or_else(|| ScriptError::PropApiError("invalid JavaScript string".into()))?
            .to_string()
            .map_err(|err| ScriptError::PropApiError(err.to_string()))?;
        return Ok(JsonValue::String(text));
    }
    if value.is_array() {
        let array = value
            .as_array()
            .ok_or_else(|| ScriptError::PropApiError("invalid JavaScript array".into()))?;
        let mut items = Vec::with_capacity(array.len());
        for index in 0..array.len() {
            let item: rquickjs::Value = array
                .get(index)
                .map_err(|err| ScriptError::PropApiError(err.to_string()))?;
            items.push(js_value_to_json(&item)?);
        }
        return Ok(JsonValue::Array(items));
    }
    if value.is_object() {
        let object = value
            .as_object()
            .ok_or_else(|| ScriptError::PropApiError("invalid JavaScript object".into()))?;
        let mut map = Map::new();
        for entry in object.props::<String, rquickjs::Value>() {
            let (key, item) = entry.map_err(|err| ScriptError::PropApiError(err.to_string()))?;
            map.insert(key, js_value_to_json(&item)?);
        }
        return Ok(JsonValue::Object(map));
    }
    Err(prop_error(
        PropErrorCode::PropRange,
        "unsupported JavaScript value for PROP contract",
    ))
}

/// Convert JSON into a QuickJS value for the shared PROP contract.
pub fn json_to_js_value<'js>(
    ctx: &rquickjs::Ctx<'js>,
    value: &JsonValue,
) -> Result<rquickjs::Value<'js>, ScriptError> {
    match value {
        JsonValue::Null => Ok(rquickjs::Value::new_null(ctx.clone())),
        JsonValue::Bool(flag) => Ok(rquickjs::Value::new_bool(ctx.clone(), *flag)),
        JsonValue::Number(number) => {
            if let Some(integer) = number.as_i64()
                && let Ok(integer) = i32::try_from(integer)
            {
                return Ok(rquickjs::Value::new_int(ctx.clone(), integer));
            }
            let float = number.as_f64().ok_or_else(|| {
                ScriptError::PropApiError("JSON number cannot be represented in JavaScript".into())
            })?;
            Ok(rquickjs::Value::new_float(ctx.clone(), float))
        }
        JsonValue::String(text) => {
            let string = rquickjs::String::from_str(ctx.clone(), text)
                .map_err(|err| ScriptError::PropApiError(err.to_string()))?;
            Ok(string.into_value())
        }
        JsonValue::Array(items) => {
            let array = rquickjs::Array::new(ctx.clone())
                .map_err(|err| ScriptError::PropApiError(err.to_string()))?;
            for (index, item) in items.iter().enumerate() {
                array
                    .set(index, json_to_js_value(ctx, item)?)
                    .map_err(|err| ScriptError::PropApiError(err.to_string()))?;
            }
            Ok(array.into_value())
        }
        JsonValue::Object(map) => {
            let object = rquickjs::Object::new(ctx.clone())
                .map_err(|err| ScriptError::PropApiError(err.to_string()))?;
            for (key, item) in map {
                let converted = if item.is_null() {
                    rquickjs::Value::new_null(ctx.clone())
                } else {
                    json_to_js_value(ctx, item)?
                };
                object
                    .set(key.as_str(), converted)
                    .map_err(|err| ScriptError::PropApiError(err.to_string()))?;
            }
            Ok(object.into_value())
        }
    }
}
