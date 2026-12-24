//! QuickJS binding for the shared canonical symbol API.
//!
//! Every container produced here is deep-frozen with `Object.freeze`, including the root
//! `simoder.symbols` object, nested constant namespaces, descriptor results, and `list()` arrays.
//! Validation and descriptor construction are delegated to [`super`].

use rquickjs::function::Opt;
use rquickjs::{Ctx, Function, Object, Value};
use serde_json::Value as JsonValue;
use simoder_formats::symbol_dictionary::{
    SYMBOL_DICTIONARY_VERSION, SymbolNamespaceEntry, SymbolNamespaceMap, symbol_namespaces,
};

use super::{
    SymbolPropertyArgument, describe_property_json, describe_tgi_json, list_symbols,
    resolve_symbol_json,
};
use crate::types::ScriptError;
use crate::vm::js::{LastHostError, freeze_js_object, freeze_js_value_deep, throw_host_error};
use crate::vm::prop_codec;

/// Build the frozen read-only `symbols` object for one QuickJS VM.
pub fn build_js_symbols_object<'js>(
    ctx: &Ctx<'js>,
    last_err: &LastHostError,
) -> Result<Object<'js>, ScriptError> {
    let symbols = Object::new(ctx.clone()).map_err(|error| {
        ScriptError::SymbolApiError(format!("failed creating symbols object: {error}"))
    })?;
    symbols
        .prop(
            "version",
            i32::try_from(SYMBOL_DICTIONARY_VERSION).unwrap_or(i32::MAX),
        )
        .map_err(|error| ScriptError::SymbolApiError(error.to_string()))?;

    let resolve_err = std::sync::Arc::clone(last_err);
    symbols
        .prop(
            "resolve",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, name: String| -> rquickjs::Result<Value<'js>> {
                    frozen_json_value(&ctx, resolve_symbol_json(&name), &resolve_err)
                },
            )
            .map_err(|error| ScriptError::SymbolApiError(error.to_string()))?,
        )
        .map_err(|error| ScriptError::SymbolApiError(error.to_string()))?;

    let tgi_err = std::sync::Arc::clone(last_err);
    symbols
        .prop(
            "describeTgi",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, raw: String| -> rquickjs::Result<Value<'js>> {
                    let result = describe_tgi_json(&raw)
                        .map_err(|error| throw_host_error(&ctx, error, &tgi_err))?;
                    frozen_json_value(&ctx, result, &tgi_err)
                },
            )
            .map_err(|error| ScriptError::SymbolApiError(error.to_string()))?,
        )
        .map_err(|error| ScriptError::SymbolApiError(error.to_string()))?;

    let property_err = std::sync::Arc::clone(last_err);
    symbols
        .prop(
            "describeProperty",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, value: Value<'js>| -> rquickjs::Result<Value<'js>> {
                    let argument = if let Some(number) = value.as_number() {
                        SymbolPropertyArgument::Float(number)
                    } else if let Some(text) = value.as_string() {
                        let text = text.to_string().map_err(|error| {
                            throw_host_error(
                                &ctx,
                                ScriptError::SymbolApiError(error.to_string()),
                                &property_err,
                            )
                        })?;
                        SymbolPropertyArgument::Text(text)
                    } else {
                        return Err(throw_host_error(
                            &ctx,
                            ScriptError::SymbolApiError(
                                "describeProperty expects a hex string or integer property ID"
                                    .into(),
                            ),
                            &property_err,
                        ));
                    };
                    let result = describe_property_json(argument)
                        .map_err(|error| throw_host_error(&ctx, error, &property_err))?;
                    frozen_json_value(&ctx, result, &property_err)
                },
            )
            .map_err(|error| ScriptError::SymbolApiError(error.to_string()))?,
        )
        .map_err(|error| ScriptError::SymbolApiError(error.to_string()))?;

    let list_err = std::sync::Arc::clone(last_err);
    symbols
        .prop(
            "list",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, category: Opt<Value<'js>>| -> rquickjs::Result<Value<'js>> {
                    let category = match category.0 {
                        None => None,
                        Some(value) if value.is_undefined() || value.is_null() => None,
                        Some(value) => {
                            let text = value
                                .as_string()
                                .ok_or_else(|| {
                                    throw_host_error(
                                        &ctx,
                                        ScriptError::SymbolApiError(
                                            "list category must be a string when provided".into(),
                                        ),
                                        &list_err,
                                    )
                                })?
                                .to_string()
                                .map_err(|error| {
                                    throw_host_error(
                                        &ctx,
                                        ScriptError::SymbolApiError(error.to_string()),
                                        &list_err,
                                    )
                                })?;
                            Some(text)
                        }
                    };
                    let names = list_symbols(category.as_deref())
                        .map_err(|error| throw_host_error(&ctx, error, &list_err))?;
                    let json = JsonValue::Array(
                        names
                            .into_iter()
                            .map(|name| JsonValue::String(name.to_owned()))
                            .collect(),
                    );
                    frozen_json_value(&ctx, Some(json), &list_err)
                },
            )
            .map_err(|error| ScriptError::SymbolApiError(error.to_string()))?,
        )
        .map_err(|error| ScriptError::SymbolApiError(error.to_string()))?;

    let namespaces = symbol_namespaces();
    for (name, map) in [
        ("buildings", &namespaces.buildings),
        ("resources", &namespaces.resources),
        ("props", &namespaces.props),
        ("deposits", &namespaces.deposits),
        ("types", &namespaces.types),
        ("schema4", &namespaces.schema4),
    ] {
        symbols
            .prop(name, namespace_to_js(ctx, map, last_err)?)
            .map_err(|error| ScriptError::SymbolApiError(error.to_string()))?;
    }
    freeze_js_object(ctx, &symbols, last_err)?;
    Ok(symbols)
}

/// Convert one namespace tree level into a deep-frozen nested QuickJS object.
fn namespace_to_js<'js>(
    ctx: &Ctx<'js>,
    map: &SymbolNamespaceMap,
    last_err: &LastHostError,
) -> Result<Object<'js>, ScriptError> {
    let object =
        Object::new(ctx.clone()).map_err(|error| ScriptError::SymbolApiError(error.to_string()))?;
    for (key, entry) in map {
        match entry {
            SymbolNamespaceEntry::Symbol(symbol) => {
                object
                    .prop(key.as_str(), *symbol)
                    .map_err(|error| ScriptError::SymbolApiError(error.to_string()))?;
            }
            SymbolNamespaceEntry::Namespace(child) => {
                object
                    .prop(key.as_str(), namespace_to_js(ctx, child, last_err)?)
                    .map_err(|error| ScriptError::SymbolApiError(error.to_string()))?;
            }
        }
    }
    freeze_js_object(ctx, &object, last_err)?;
    Ok(object)
}

/// Convert an optional shared JSON descriptor into a deep-frozen QuickJS value (`null` for `None`).
fn frozen_json_value<'js>(
    ctx: &Ctx<'js>,
    value: Option<JsonValue>,
    last_err: &LastHostError,
) -> rquickjs::Result<Value<'js>> {
    let Some(value) = value else {
        return Ok(Value::new_null(ctx.clone()));
    };
    let js = prop_codec::json_to_js_value(ctx, &value)
        .map_err(|error| throw_host_error(ctx, error, last_err))?;
    freeze_js_value_deep(ctx, &js, last_err)
        .map_err(|error| throw_host_error(ctx, error, last_err))?;
    Ok(js)
}
