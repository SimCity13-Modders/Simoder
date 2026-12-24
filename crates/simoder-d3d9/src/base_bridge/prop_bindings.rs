#![forbid(unsafe_code)]

//! Frozen `api.props` capability v1 exposed to every sandboxed `Simoder-Base` Luau mod.
//!
//! Every method delegates validation and serialization to `simoder_scripting::vm::prop_codec`
//! and every mutation/read goes through the single shared [`GlobalPropHost`]. The per-call
//! helpers, capability policy, and draft staging live in the `support` submodule.

mod support;

use std::sync::Arc;

use mlua::{Lua, LuaString, Table, Value};
use serde_json::{Value as JsonValue, json};
use simoder_formats::PropType;
use simoder_scripting::PropCommandAction;
use simoder_scripting::vm::prop_codec;

use super::bindings::{EngineEventLuauRegistry, EngineOwner};
use super::{ReloadDraftSlot, UiStateHost};
use crate::prop_host::GlobalPropHost;
use crate::prop_host::aliases::ScriptSymbolAliases;

pub(super) use support::begin_mod_disable;
#[cfg(test)]
pub(crate) use support::set_test_capability;
use support::*;

/// Build the frozen `api.props` table for one mod generation.
pub(super) fn build_props_api(
    lua: &Lua,
    owner: &EngineOwner,
    admission: Arc<EngineEventLuauRegistry>,
    host: Arc<GlobalPropHost>,
    runtime: Arc<dyn UiStateHost>,
    aliases: &ScriptSymbolAliases,
    draft: ReloadDraftSlot,
) -> mlua::Result<Table> {
    let EngineOwner::Mod(mod_id, generation) = owner else {
        return Err(mlua::Error::runtime(
            "props capability requires a mod identity",
        ));
    };
    let scope = PropsScope {
        mod_id: mod_id.clone(),
        generation: *generation,
        admission,
        host,
        runtime,
        resource_aliases: Arc::new(aliases.resources.clone()),
        property_aliases: Arc::new(aliases.properties.clone()),
        draft,
    };
    let table = lua.create_table()?;
    table.set("version", PROPS_API_VERSION)?;

    let cap_scope = scope.clone();
    table.set(
        "capabilities",
        lua.create_function(move |lua, ()| {
            if let Err(reason) = cap_scope.check_admitted() {
                return fail(lua, reason);
            }
            let policy = current_policy(&cap_scope);
            let value = json!({
                "read": policy.can_read,
                "write": policy.can_write,
                "scope": { "definition": true, "instance": true },
            });
            let lua_value =
                prop_codec::json_to_lua_value(lua, &value).map_err(mlua::Error::external)?;
            Ok((lua_value, Value::Nil))
        })?,
    )?;

    let get_scope = scope.clone();
    table.set(
        "get",
        lua.create_function(
            move |lua, (target, property, opts): (LuaString, Value, Value)| {
                let result = (|| {
                    let opts = opt_to_json(&opts)?;
                    let key = lua_property_key(property)?;
                    execute_read(&get_scope, &lua_str(&target)?, key, opts.as_ref(), None)
                })();
                ok_optional(lua, result)
            },
        )?,
    )?;

    let inspect_scope = scope.clone();
    table.set(
        "inspect",
        lua.create_function(move |lua, target: LuaString| {
            let result =
                lua_str(&target).and_then(|target| execute_inspect(&inspect_scope, &target));
            ok_optional(lua, result)
        })?,
    )?;

    let instances_scope = scope.clone();
    table.set(
        "instances",
        lua.create_function(move |lua, ()| match execute_instances(&instances_scope) {
            Ok(json) => {
                let value =
                    prop_codec::json_to_lua_value(lua, &json).map_err(mlua::Error::external)?;
                Ok((value, Value::Nil))
            }
            Err(reason) => fail(lua, reason),
        })?,
    )?;

    let set_scope = scope.clone();
    table.set(
        "set",
        lua.create_function(
            move |lua, (target, property, value, opts): (LuaString, Value, Value, Value)| {
                let result = (|| {
                    set_scope.check_write()?;
                    let value_json =
                        prop_codec::lua_value_to_json(&value).map_err(reason_from_script_error)?;
                    let value = prop_codec::parse_tagged_value(&value_json)
                        .map_err(reason_from_script_error)?;
                    let opts = prop_codec::parse_opts(opt_to_json(&opts)?.as_ref())
                        .map_err(reason_from_script_error)?;
                    let command = command_for(
                        &set_scope,
                        &lua_str(&target)?,
                        lua_property_key(property)?,
                        PropCommandAction::Set {
                            value,
                            scope: opts.scope,
                        },
                    )?;
                    submit_commands(&set_scope, vec![command])
                })();
                ok_unit(lua, result)
            },
        )?,
    )?;

    let clear_scope = scope.clone();
    table.set(
        "clear",
        lua.create_function(
            move |lua, (target, property, opts): (LuaString, Value, Value)| {
                let result = (|| {
                    clear_scope.check_write()?;
                    let opts = prop_codec::parse_opts(opt_to_json(&opts)?.as_ref())
                        .map_err(reason_from_script_error)?;
                    let command = command_for(
                        &clear_scope,
                        &lua_str(&target)?,
                        lua_property_key(property)?,
                        PropCommandAction::Clear { scope: opts.scope },
                    )?;
                    submit_commands(&clear_scope, vec![command])
                })();
                ok_unit(lua, result)
            },
        )?,
    )?;

    let apply_scope = scope.clone();
    table.set(
        "apply",
        lua.create_function(move |lua, batch: Value| {
            let result = (|| {
                apply_scope.check_write()?;
                let batch_json = match &batch {
                    Value::Table(table) if table.is_empty() => JsonValue::Array(Vec::new()),
                    _ => prop_codec::lua_value_to_json(&batch).map_err(reason_from_script_error)?,
                };
                let batch_commands =
                    prop_codec::parse_apply_batch(&batch_json).map_err(reason_from_script_error)?;
                let mut prepared = Vec::with_capacity(batch_commands.len());
                for command in &batch_commands {
                    prepared.push(
                        prop_codec::prepare_prop_command(
                            command,
                            &apply_scope.resource_aliases,
                            &apply_scope.property_aliases,
                            simoder_scripting::config::LUAU_DEFAULT_SOURCE_ORIGIN,
                        )
                        .map_err(reason_from_script_error)?,
                    );
                }
                submit_commands(&apply_scope, prepared)
            })();
            ok_unit(lua, result)
        })?,
    )?;

    for (name, kind) in [
        ("getFloat", PropType::Float),
        ("getInt32", PropType::Int32),
        ("getUInt32", PropType::UInt32),
        ("getBool", PropType::Bool),
        ("getString", PropType::String8),
        ("getKey", PropType::Key),
        ("getVector2", PropType::Vector2),
        ("getVector3", PropType::Vector3),
        ("getVector4", PropType::Vector4),
        ("getColorRgb", PropType::ColorRgb),
        ("getColorRgba", PropType::ColorRgba),
    ] {
        let get_scope = scope.clone();
        table.set(
            name,
            lua.create_function(
                move |lua, (target, property, opts): (LuaString, Value, Value)| {
                    let result = (|| {
                        let opts = opt_to_json(&opts)?;
                        let key = lua_property_key(property)?;
                        execute_read(
                            &get_scope,
                            &lua_str(&target)?,
                            key,
                            opts.as_ref(),
                            Some(kind),
                        )
                    })();
                    ok_optional(lua, result)
                },
            )?,
        )?;
    }

    for (name, kind) in [
        ("setFloat", PropType::Float),
        ("setInt32", PropType::Int32),
        ("setUInt32", PropType::UInt32),
        ("setBool", PropType::Bool),
        ("setString", PropType::String8),
        ("setKey", PropType::Key),
        ("setVector2", PropType::Vector2),
        ("setVector3", PropType::Vector3),
        ("setVector4", PropType::Vector4),
        ("setColorRgb", PropType::ColorRgb),
        ("setColorRgba", PropType::ColorRgba),
    ] {
        let set_scope = scope.clone();
        table.set(
            name,
            lua.create_function(
                move |lua, (target, property, value, opts): (LuaString, Value, Value, Value)| {
                    let result = (|| {
                        set_scope.check_write()?;
                        let value_json = prop_codec::lua_value_to_json(&value)
                            .map_err(reason_from_script_error)?;
                        let value = prop_codec::parse_typed_value(&value_json, kind)
                            .map_err(reason_from_script_error)?;
                        let opts = prop_codec::parse_opts(opt_to_json(&opts)?.as_ref())
                            .map_err(reason_from_script_error)?;
                        let command = command_for(
                            &set_scope,
                            &lua_str(&target)?,
                            lua_property_key(property)?,
                            PropCommandAction::Set {
                                value,
                                scope: opts.scope,
                            },
                        )?;
                        submit_commands(&set_scope, vec![command])
                    })();
                    ok_unit(lua, result)
                },
            )?,
        )?;
    }

    let clear_float_scope = scope.clone();
    table.set(
        "clearFloat",
        lua.create_function(
            move |lua, (target, property, opts): (LuaString, Value, Value)| {
                let result = (|| {
                    clear_float_scope.check_write()?;
                    let opts = prop_codec::parse_opts(opt_to_json(&opts)?.as_ref())
                        .map_err(reason_from_script_error)?;
                    let command = command_for(
                        &clear_float_scope,
                        &lua_str(&target)?,
                        lua_property_key(property)?,
                        PropCommandAction::Clear { scope: opts.scope },
                    )?;
                    submit_commands(&clear_float_scope, vec![command])
                })();
                ok_unit(lua, result)
            },
        )?,
    )?;

    table.set_readonly(true);
    Ok(table)
}
