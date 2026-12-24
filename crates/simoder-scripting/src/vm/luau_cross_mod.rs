//! Luau (`mlua`) bindings for `simoder.events`, `simoder.interfaces`, and `simoder.proxy`
//! plus `HookValue` <-> `mlua::Value` conversion.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use mlua::{
    Function, Lua, LuaSerdeExt as _, MetaMethod, MultiValue, Table, UserData, UserDataMethods,
    Value,
};
use serde_json::Value as JsonValue;

use crate::events::{EventKey, EventSchema};
use crate::hooks::{HookValue, ProxyHandle};
use crate::types::ScriptError;
use crate::vm::HostBridge;
use crate::vm::luau::LuauResultExt as _;

pub(super) const REG_EVENT_HANDLERS: &str = "__simoder_luau_event_handlers";
pub(super) const REG_INTERFACE_HANDLERS: &str = "__simoder_luau_interface_handlers";

static NEXT_LUAU_CB_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone)]
struct LuauCrossProxy {
    handle: ProxyHandle,
    bridge: Arc<HostBridge>,
}

impl UserData for LuauCrossProxy {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::Index, |lua, this, key: mlua::LuaString| {
            let host = this
                .bridge
                .cross_mod_host()
                .map_err(mlua::Error::external)?;
            let val = host
                .proxy_get(&this.handle, &key.to_str()?)
                .map_err(mlua::Error::external)?;
            hook_to_lua_value(lua, val, &this.bridge)
        });
        methods.add_meta_method(
            MetaMethod::NewIndex,
            |lua, this, (key, value): (mlua::LuaString, Value)| {
                let host = this
                    .bridge
                    .cross_mod_host()
                    .map_err(mlua::Error::external)?;
                let hook_val = lua_to_hook_value(lua, value)?;
                host.proxy_set(&this.handle, &key.to_str()?, hook_val)
                    .map_err(mlua::Error::external)
            },
        );
    }
}

pub(super) fn install_cross_mod_apis(
    lua: &Lua,
    simoder: &Table,
    bridge: &Arc<HostBridge>,
) -> Result<(), ScriptError> {
    let ev_tbl = lua.create_table().map_luau(None)?;
    lua.set_named_registry_value(REG_EVENT_HANDLERS, ev_tbl)
        .map_luau(None)?;
    let if_tbl = lua.create_table().map_luau(None)?;
    lua.set_named_registry_value(REG_INTERFACE_HANDLERS, if_tbl)
        .map_luau(None)?;

    let events = lua.create_table().map_luau(None)?;
    install_events(lua, &events, bridge)?;
    events.set_readonly(true);
    simoder.set("events", events).map_luau(None)?;

    let interfaces = lua.create_table().map_luau(None)?;
    install_interfaces(lua, &interfaces, bridge)?;
    interfaces.set_readonly(true);
    simoder.set("interfaces", interfaces).map_luau(None)?;

    let pb = Arc::clone(bridge);
    let proxy_fn = lua
        .create_function(move |lua, tbl: Table| {
            let host = pb.cross_mod_host().map_err(mlua::Error::external)?;
            let mut fields = BTreeMap::new();
            for pair in tbl.pairs::<String, Value>() {
                let (k, v) = pair?;
                fields.insert(k, lua_to_hook_value(lua, v)?);
            }
            let handle = host
                .alloc_proxy(&pb.identity, fields, false)
                .map_err(mlua::Error::external)?;
            lua.create_userdata(LuauCrossProxy {
                handle,
                bridge: Arc::clone(&pb),
            })
        })
        .map_luau(None)?;
    simoder.set("proxy", proxy_fn).map_luau(None)
}

fn install_events(lua: &Lua, events: &Table, bridge: &Arc<HostBridge>) -> Result<(), ScriptError> {
    let rb = Arc::clone(bridge);
    events
        .set(
            "register",
            lua.create_function(move |_, (name, opts): (String, Option<Table>)| {
                let host = rb.cross_mod_host().map_err(mlua::Error::external)?;
                let version = opts
                    .as_ref()
                    .and_then(|t| t.get::<Option<u32>>("version").ok().flatten())
                    .unwrap_or(1);
                let description = opts
                    .as_ref()
                    .and_then(|t| t.get::<Option<String>>("description").ok().flatten())
                    .unwrap_or_default();
                let expects_return = opts
                    .as_ref()
                    .and_then(|t| t.get::<Option<bool>>("expectsReturn").ok().flatten())
                    .unwrap_or(false);
                let schema = EventSchema::new(version, description, expects_return)
                    .map_err(mlua::Error::external)?;
                let key = host
                    .register_event(&rb.identity, &name, schema)
                    .map_err(mlua::Error::external)?;
                Ok(key.canonical_name())
            })
            .map_luau(None)?,
        )
        .map_luau(None)?;

    let sb = Arc::clone(bridge);
    events
        .set(
            "subscribe",
            lua.create_function(
                move |lua, (owner_mod_id, name, cb): (String, String, Function)| {
                    let host = sb.cross_mod_host().map_err(mlua::Error::external)?;
                    let key = EventKey::new(owner_mod_id, name).map_err(mlua::Error::external)?;
                    let cb_id = format!(
                        "luau_ev_{}",
                        NEXT_LUAU_CB_ID.fetch_add(1, Ordering::Relaxed)
                    );
                    let token = host
                        .subscribe_event(&sb.identity, &key, cb_id.clone())
                        .map_err(mlua::Error::external)?;
                    let handlers: Table = lua.named_registry_value(REG_EVENT_HANDLERS)?;
                    handlers.set(cb_id, cb)?;
                    Ok(token)
                },
            )
            .map_luau(None)?,
        )
        .map_luau(None)?;

    let ub = Arc::clone(bridge);
    events
        .set(
            "unsubscribe",
            lua.create_function(move |_, token: u64| {
                let host = ub.cross_mod_host().map_err(mlua::Error::external)?;
                host.unsubscribe_event(&ub.identity, token)
                    .map_err(mlua::Error::external)
            })
            .map_luau(None)?,
        )
        .map_luau(None)?;

    let eb = Arc::clone(bridge);
    events
        .set(
            "emit",
            lua.create_function(move |lua, (name, payload): (String, Option<Value>)| {
                let host = eb.cross_mod_host().map_err(mlua::Error::external)?;
                let key = EventKey::new(eb.identity.mod_id.clone(), name)
                    .map_err(mlua::Error::external)?;
                let hook_payload = match payload {
                    Some(v) => lua_to_hook_value(lua, v)?,
                    None => HookValue::nil(),
                };
                let outcome = host
                    .emit_event(&eb.identity, &key, hook_payload)
                    .map_err(mlua::Error::external)?;
                let tbl = lua.create_table()?;
                tbl.set("delivered", outcome.delivered)?;
                let responses = lua.create_table()?;
                for (idx, (who, val)) in outcome.responses.into_iter().enumerate() {
                    let entry = lua.create_table()?;
                    entry.set("modId", who.mod_id)?;
                    entry.set("value", hook_to_lua_value(lua, val, &eb)?)?;
                    responses.set(idx + 1, entry)?;
                }
                tbl.set("responses", responses)?;
                Ok(tbl)
            })
            .map_luau(None)?,
        )
        .map_luau(None)
}

fn install_interfaces(
    lua: &Lua,
    interfaces: &Table,
    bridge: &Arc<HostBridge>,
) -> Result<(), ScriptError> {
    let rb = Arc::clone(bridge);
    interfaces
        .set(
            "register",
            lua.create_function(
                move |lua, (name, version, handlers): (String, u32, Table)| {
                    let host = rb.cross_mod_host().map_err(mlua::Error::external)?;
                    let mut methods = Vec::new();
                    let stored = lua.create_table()?;
                    for pair in handlers.pairs::<String, Value>() {
                        let (k, v) = pair?;
                        if matches!(v, Value::Function(_)) {
                            stored.set(k.as_str(), v)?;
                            methods.push(k);
                        }
                    }
                    host.register_interface(&rb.identity, &name, version, methods)
                        .map_err(mlua::Error::external)?;
                    let reg: Table = lua.named_registry_value(REG_INTERFACE_HANDLERS)?;
                    reg.set(name, stored)?;
                    Ok(())
                },
            )
            .map_luau(None)?,
        )
        .map_luau(None)?;

    let hb = Arc::clone(bridge);
    interfaces
        .set(
            "has",
            lua.create_function(
                move |_, (target_mod_id, name, min_version): (String, String, Option<u32>)| {
                    let host = hb.cross_mod_host().map_err(mlua::Error::external)?;
                    Ok(host
                        .resolve_interface(&target_mod_id, &name, min_version)
                        .is_ok())
                },
            )
            .map_luau(None)?,
        )
        .map_luau(None)?;

    let gb = Arc::clone(bridge);
    interfaces
        .set(
            "get",
            lua.create_function(
                move |lua, (target_mod_id, name, min_version): (String, String, Option<u32>)| {
                    let host = gb.cross_mod_host().map_err(mlua::Error::external)?;
                    let desc = host
                        .resolve_interface(&target_mod_id, &name, min_version)
                        .map_err(mlua::Error::external)?;
                    let iface = lua.create_table()?;
                    iface.set("__version", desc.version)?;
                    iface.set("__owner", desc.owner.mod_id.clone())?;
                    for method in desc.methods {
                        let cb_host = Arc::clone(&host);
                        let cb_caller = gb.identity.clone();
                        let cb_target = target_mod_id.clone();
                        let cb_name = name.clone();
                        let cb_gen = desc.owner.generation.get();
                        let cb_method = method.clone();
                        let cb_bridge = Arc::clone(&gb);
                        let func = lua.create_function(move |lua, args: MultiValue| {
                            let mut hook_args = Vec::with_capacity(args.len());
                            for arg in args {
                                hook_args.push(lua_to_hook_value(lua, arg)?);
                            }
                            let ret = cb_host
                                .call_interface(
                                    &cb_caller, &cb_target, &cb_name, cb_gen, &cb_method, hook_args,
                                )
                                .map_err(mlua::Error::external)?;
                            hook_to_lua_value(lua, ret, &cb_bridge)
                        })?;
                        iface.set(method, func)?;
                    }
                    iface.set_readonly(true);
                    Ok(iface)
                },
            )
            .map_luau(None)?,
        )
        .map_luau(None)
}

pub(super) fn lua_to_hook_value(lua: &Lua, val: Value) -> mlua::Result<HookValue> {
    if let Value::UserData(ud) = &val
        && let Ok(proxy) = ud.borrow::<LuauCrossProxy>()
    {
        return Ok(HookValue::Proxy(proxy.handle.clone()));
    }
    let json: JsonValue = lua.from_value(val)?;
    Ok(HookValue::Data(json))
}

pub(super) fn hook_to_lua_value(
    lua: &Lua,
    val: HookValue,
    bridge: &Arc<HostBridge>,
) -> mlua::Result<Value> {
    match val {
        HookValue::Data(json) => lua.to_value(&json),
        HookValue::Proxy(handle) => lua
            .create_userdata(LuauCrossProxy {
                handle,
                bridge: Arc::clone(bridge),
            })
            .map(Value::UserData),
    }
}
