//! Luau binding for the shared canonical symbol API.
//!
//! Every table created here is read-only (`set_readonly(true)`), including the root
//! `simoder.symbols` / `api.symbols` table, nested constant namespaces, descriptor results, and
//! `list()` arrays. Validation and descriptor construction are delegated to [`super`].

use mlua::{Lua, Table, Value};
use serde_json::Value as JsonValue;
use simoder_formats::symbol_dictionary::{
    SYMBOL_DICTIONARY_VERSION, SymbolNamespaceEntry, SymbolNamespaceMap, symbol_namespaces,
};

use super::{
    SymbolPropertyArgument, describe_property_json, describe_tgi_json, list_symbols,
    resolve_symbol_json,
};
use crate::types::ScriptError;
use crate::vm::prop_codec;

/// Build the frozen read-only `symbols` table for one Luau VM or mod API.
pub fn build_luau_symbols_table(lua: &Lua) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    table.set("version", SYMBOL_DICTIONARY_VERSION)?;

    table.set(
        "resolve",
        lua.create_function(|lua, name: mlua::LuaString| {
            let name = name.to_str()?.to_string();
            match resolve_symbol_json(&name) {
                Some(json) => {
                    prop_codec::json_to_lua_value(lua, &json).map_err(mlua::Error::external)
                }
                None => Ok(Value::Nil),
            }
        })?,
    )?;

    table.set(
        "describeTgi",
        lua.create_function(|lua, raw: mlua::LuaString| {
            let raw = raw.to_str()?.to_string();
            let result = describe_tgi_json(&raw).map_err(mlua::Error::external)?;
            match result {
                Some(json) => {
                    prop_codec::json_to_lua_value(lua, &json).map_err(mlua::Error::external)
                }
                None => Ok(Value::Nil),
            }
        })?,
    )?;

    table.set(
        "describeProperty",
        lua.create_function(|lua, value: Value| {
            let argument = match value {
                Value::Integer(number) => {
                    SymbolPropertyArgument::Integer(lua_integer_to_i64(number))
                }
                Value::Number(number) => SymbolPropertyArgument::Float(number),
                Value::String(text) => SymbolPropertyArgument::Text(text.to_str()?.to_string()),
                _ => {
                    return Err(mlua::Error::external(ScriptError::SymbolApiError(
                        "describeProperty expects a hex string or integer property ID".into(),
                    )));
                }
            };
            let result = describe_property_json(argument).map_err(mlua::Error::external)?;
            match result {
                Some(json) => {
                    prop_codec::json_to_lua_value(lua, &json).map_err(mlua::Error::external)
                }
                None => Ok(Value::Nil),
            }
        })?,
    )?;

    table.set(
        "list",
        lua.create_function(|lua, category: Option<mlua::LuaString>| {
            let category = match category {
                Some(category) => Some(category.to_str()?.to_string()),
                None => None,
            };
            let names = list_symbols(category.as_deref()).map_err(mlua::Error::external)?;
            let json = JsonValue::Array(
                names
                    .into_iter()
                    .map(|name| JsonValue::String(name.to_owned()))
                    .collect(),
            );
            prop_codec::json_to_lua_value(lua, &json).map_err(mlua::Error::external)
        })?,
    )?;

    let namespaces = symbol_namespaces();
    for (name, map) in [
        ("buildings", &namespaces.buildings),
        ("resources", &namespaces.resources),
        ("props", &namespaces.props),
        ("deposits", &namespaces.deposits),
        ("types", &namespaces.types),
        ("schema4", &namespaces.schema4),
    ] {
        table.set(name, namespace_to_lua(lua, map)?)?;
    }
    table.set_readonly(true);
    Ok(table)
}

/// Convert a Luau integer width (`i64` on 64-bit hosts, `i32` on 32-bit hosts) to `i64`.
fn lua_integer_to_i64(number: mlua::Integer) -> i64 {
    #[allow(clippy::useless_conversion)]
    i64::from(number)
}

/// Convert one namespace tree level into a frozen nested Luau table.
fn namespace_to_lua(lua: &Lua, map: &SymbolNamespaceMap) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    for (key, entry) in map {
        match entry {
            SymbolNamespaceEntry::Symbol(symbol) => {
                table.set(key.as_str(), *symbol)?;
            }
            SymbolNamespaceEntry::Namespace(child) => {
                table.set(key.as_str(), namespace_to_lua(lua, child)?)?;
            }
        }
    }
    table.set_readonly(true);
    Ok(table)
}
