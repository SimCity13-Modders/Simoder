//! QuickJS bindings for `simoder.events`, `simoder.interfaces`, and `simoder.proxy`
//! plus `HookValue` <-> `rquickjs::Value` conversion.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use rquickjs::function::{Constructor, Opt};
use rquickjs::{Array, Ctx, Function, Object, Value};
use serde_json::{Map as JsonMap, Number as JsonNumber, Value as JsonValue};

use crate::engine_events::ENGINE_EVENT_API_VERSION;
use crate::events::{EventKey, EventSchema};
use crate::hooks::{HookValue, ProxyHandle};
use crate::types::{ModIdentity, ScriptError, VmGeneration};
use crate::vm::HostBridge;
use crate::vm::js::{JsResultExt as _, LastHostError, freeze_js_object, throw_host_error};

pub(super) const BAG_EVENT_HANDLERS: &str = "__simoder_event_handlers";
pub(super) const BAG_INTERFACE_HANDLERS: &str = "__simoder_interface_handlers";
const GLOBAL_PROXY_META: &str = "__simoder_proxy_meta";

static NEXT_CB_ID: AtomicU64 = AtomicU64::new(1);

pub(super) fn install_cross_mod_apis<'js>(
    ctx: &Ctx<'js>,
    simoder: &Object<'js>,
    bridge: &Arc<HostBridge>,
    last_err: &LastHostError,
) -> Result<(), ScriptError> {
    let engine = Object::new(ctx.clone()).map_js(ctx, last_err)?;
    install_engine(ctx, &engine, bridge, last_err)?;
    freeze_js_object(ctx, &engine, last_err)?;
    simoder.prop("engine", engine).map_js(ctx, last_err)?;

    let events = Object::new(ctx.clone()).map_js(ctx, last_err)?;
    install_events(ctx, &events, bridge, last_err)?;
    freeze_js_object(ctx, &events, last_err)?;
    simoder.prop("events", events).map_js(ctx, last_err)?;

    let interfaces = Object::new(ctx.clone()).map_js(ctx, last_err)?;
    install_interfaces(ctx, &interfaces, bridge, last_err)?;
    freeze_js_object(ctx, &interfaces, last_err)?;
    simoder
        .prop("interfaces", interfaces)
        .map_js(ctx, last_err)?;

    let pb = Arc::clone(bridge);
    let pe = Arc::clone(last_err);
    simoder
        .prop(
            "proxy",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, obj: Object<'js>| -> rquickjs::Result<Value<'js>> {
                    let host = pb
                        .cross_mod_host()
                        .map_err(|e| throw_host_error(&ctx, e, &pe))?;
                    let mut fields = BTreeMap::new();
                    for key in obj.keys::<String>() {
                        let key = key?;
                        let val: Value = obj.get(&key)?;
                        fields.insert(key, js_to_hook_value(&ctx, val, &pe)?);
                    }
                    let handle = host
                        .alloc_proxy(&pb.identity, fields, false)
                        .map_err(|e| throw_host_error(&ctx, e, &pe))?;
                    make_js_proxy(&ctx, handle, &pb, &pe)
                },
            )
            .map_js(ctx, last_err)?,
        )
        .map_js(ctx, last_err)?;

    Ok(())
}

/// VM-local callback key for an engine subscription.
pub(super) fn engine_handler_key(token: u64) -> String {
    format!("engine:{token}")
}

fn install_engine<'js>(
    ctx: &Ctx<'js>,
    engine: &Object<'js>,
    bridge: &Arc<HostBridge>,
    last_err: &LastHostError,
) -> Result<(), ScriptError> {
    engine
        .set("version", ENGINE_EVENT_API_VERSION)
        .map_js(ctx, last_err)?;
    let list = Arc::clone(bridge);
    engine
        .set(
            "events",
            Function::new(ctx.clone(), move || list.engine_event_names()).map_js(ctx, last_err)?,
        )
        .map_js(ctx, last_err)?;

    let sub = Arc::clone(bridge);
    let sub_error = Arc::clone(last_err);
    engine
        .set(
            "subscribe",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>,
                      name: String,
                      callback: Function<'js>|
                      -> rquickjs::Result<f64> {
                    let handlers = js_event_handlers(&ctx, &sub_error)?;
                    let token = sub
                        .subscribe_engine_event(&name)
                        .map_err(|error| throw_host_error(&ctx, error, &sub_error))?;
                    if let Err(error) = handlers.set(engine_handler_key(token), callback) {
                        sub.unsubscribe_engine_event(token);
                        return Err(error);
                    }
                    Ok(token as f64)
                },
            )
            .map_js(ctx, last_err)?,
        )
        .map_js(ctx, last_err)?;

    let unsub = Arc::clone(bridge);
    let unsub_error = Arc::clone(last_err);
    engine
        .set(
            "unsubscribe",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, token: f64| -> rquickjs::Result<bool> {
                    if !token.is_finite() || token < 1.0 || token.fract() != 0.0 {
                        return Ok(false);
                    }
                    let handlers = js_event_handlers(&ctx, &unsub_error)?;
                    let token = token as u64;
                    if !unsub.unsubscribe_engine_event(token) {
                        return Ok(false);
                    }
                    handlers.remove(engine_handler_key(token))?;
                    Ok(true)
                },
            )
            .map_js(ctx, last_err)?,
        )
        .map_js(ctx, last_err)?;
    Ok(())
}

fn js_event_handlers<'js>(
    ctx: &Ctx<'js>,
    last_err: &LastHostError,
) -> rquickjs::Result<Object<'js>> {
    let bag = ctx.userdata::<Object>().ok_or_else(|| {
        throw_host_error(
            ctx,
            ScriptError::RuntimeClosed("JS runtime userdata already released".into()),
            last_err,
        )
    })?;
    bag.get(BAG_EVENT_HANDLERS)
}

fn install_events<'js>(
    ctx: &Ctx<'js>,
    events: &Object<'js>,
    bridge: &Arc<HostBridge>,
    last_err: &LastHostError,
) -> Result<(), ScriptError> {
    let rb = Arc::clone(bridge);
    let re = Arc::clone(last_err);
    events
        .prop(
            "register",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>,
                      name: String,
                      opts: Opt<Object<'js>>|
                      -> rquickjs::Result<String> {
                    let host = rb
                        .cross_mod_host()
                        .map_err(|e| throw_host_error(&ctx, e, &re))?;
                    let version = opts
                        .0
                        .as_ref()
                        .and_then(|o| o.get::<_, Option<u32>>("version").ok().flatten())
                        .unwrap_or(1);
                    let description = opts
                        .0
                        .as_ref()
                        .and_then(|o| o.get::<_, Option<String>>("description").ok().flatten())
                        .unwrap_or_default();
                    let expects_return = opts
                        .0
                        .as_ref()
                        .and_then(|o| o.get::<_, Option<bool>>("expectsReturn").ok().flatten())
                        .unwrap_or(false);
                    let schema = EventSchema::new(version, description, expects_return)
                        .map_err(|e| throw_host_error(&ctx, e, &re))?;
                    let key = host
                        .register_event(&rb.identity, &name, schema)
                        .map_err(|e| throw_host_error(&ctx, e, &re))?;
                    Ok(key.canonical_name())
                },
            )
            .map_js(ctx, last_err)?,
        )
        .map_js(ctx, last_err)?;

    let sb = Arc::clone(bridge);
    let se = Arc::clone(last_err);
    events
        .prop(
            "subscribe",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>,
                      owner_mod_id: String,
                      name: String,
                      cb: Value<'js>|
                      -> rquickjs::Result<f64> {
                    if !cb.is_function() {
                        return Err(throw_host_error(
                            &ctx,
                            ScriptError::EventError(
                                "events.subscribe callback must be a function".into(),
                            ),
                            &se,
                        ));
                    }
                    let host = sb
                        .cross_mod_host()
                        .map_err(|e| throw_host_error(&ctx, e, &se))?;
                    let key = EventKey::new(owner_mod_id, name)
                        .map_err(|e| throw_host_error(&ctx, e, &se))?;
                    let cb_id = format!("ev_{}", NEXT_CB_ID.fetch_add(1, Ordering::Relaxed));
                    let token = host
                        .subscribe_event(&sb.identity, &key, cb_id.clone())
                        .map_err(|e| throw_host_error(&ctx, e, &se))?;
                    let Some(bag) = ctx.userdata::<Object>() else {
                        return Err(throw_host_error(
                            &ctx,
                            ScriptError::RuntimeClosed(
                                "JS runtime userdata already released".into(),
                            ),
                            &se,
                        ));
                    };
                    let map: Object = bag.get(BAG_EVENT_HANDLERS)?;
                    map.set(cb_id, cb)?;
                    Ok(token as f64)
                },
            )
            .map_js(ctx, last_err)?,
        )
        .map_js(ctx, last_err)?;

    let ub = Arc::clone(bridge);
    let ue = Arc::clone(last_err);
    events
        .prop(
            "unsubscribe",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, token: f64| -> rquickjs::Result<()> {
                    let host = ub
                        .cross_mod_host()
                        .map_err(|e| throw_host_error(&ctx, e, &ue))?;
                    host.unsubscribe_event(&ub.identity, token as u64)
                        .map_err(|e| throw_host_error(&ctx, e, &ue))
                },
            )
            .map_js(ctx, last_err)?,
        )
        .map_js(ctx, last_err)?;

    let eb = Arc::clone(bridge);
    let ee = Arc::clone(last_err);
    events
        .prop(
            "emit",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>,
                      name: String,
                      payload: Opt<Value<'js>>|
                      -> rquickjs::Result<Value<'js>> {
                    let host = eb
                        .cross_mod_host()
                        .map_err(|e| throw_host_error(&ctx, e, &ee))?;
                    let key = EventKey::new(eb.identity.mod_id.clone(), name)
                        .map_err(|e| throw_host_error(&ctx, e, &ee))?;
                    let hook_payload = match payload.0 {
                        Some(v) => js_to_hook_value(&ctx, v, &ee)?,
                        None => HookValue::nil(),
                    };
                    let outcome = host
                        .emit_event(&eb.identity, &key, hook_payload)
                        .map_err(|e| throw_host_error(&ctx, e, &ee))?;
                    let obj = Object::new(ctx.clone())?;
                    obj.set("delivered", outcome.delivered as u32)?;
                    let responses = Array::new(ctx.clone())?;
                    for (idx, (who, val)) in outcome.responses.into_iter().enumerate() {
                        let entry = Object::new(ctx.clone())?;
                        entry.set("modId", who.mod_id)?;
                        entry.set("value", hook_to_js_value(&ctx, val, &eb, &ee)?)?;
                        responses.set(idx, entry)?;
                    }
                    obj.set("responses", responses)?;
                    Ok(obj.into_value())
                },
            )
            .map_js(ctx, last_err)?,
        )
        .map_js(ctx, last_err)
}

fn install_interfaces<'js>(
    ctx: &Ctx<'js>,
    interfaces: &Object<'js>,
    bridge: &Arc<HostBridge>,
    last_err: &LastHostError,
) -> Result<(), ScriptError> {
    let rb = Arc::clone(bridge);
    let re = Arc::clone(last_err);
    interfaces
        .prop(
            "register",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>,
                      name: String,
                      version: u32,
                      handlers: Object<'js>|
                      -> rquickjs::Result<()> {
                    let host = rb
                        .cross_mod_host()
                        .map_err(|e| throw_host_error(&ctx, e, &re))?;
                    let mut methods = Vec::new();
                    let Some(bag) = ctx.userdata::<Object>() else {
                        return Err(throw_host_error(
                            &ctx,
                            ScriptError::RuntimeClosed(
                                "JS runtime userdata already released".into(),
                            ),
                            &re,
                        ));
                    };
                    let map: Object = bag.get(BAG_INTERFACE_HANDLERS)?;
                    drop(bag);
                    let stored = Object::new(ctx.clone())?;
                    for key in handlers.keys::<String>() {
                        let key = key?;
                        let val: Value = handlers.get(&key)?;
                        if val.is_function() {
                            stored.set(key.as_str(), val)?;
                            methods.push(key);
                        }
                    }
                    host.register_interface(&rb.identity, &name, version, methods)
                        .map_err(|e| throw_host_error(&ctx, e, &re))?;
                    map.set(name, stored)?;
                    Ok(())
                },
            )
            .map_js(ctx, last_err)?,
        )
        .map_js(ctx, last_err)?;

    let hb = Arc::clone(bridge);
    let he = Arc::clone(last_err);
    interfaces
        .prop(
            "has",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>,
                      target_mod_id: String,
                      name: String,
                      min_version: Opt<u32>|
                      -> rquickjs::Result<bool> {
                    let host = hb
                        .cross_mod_host()
                        .map_err(|e| throw_host_error(&ctx, e, &he))?;
                    Ok(host
                        .resolve_interface(&target_mod_id, &name, min_version.0)
                        .is_ok())
                },
            )
            .map_js(ctx, last_err)?,
        )
        .map_js(ctx, last_err)?;

    let gb = Arc::clone(bridge);
    let ge = Arc::clone(last_err);
    interfaces
        .prop(
            "get",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>,
                      target_mod_id: String,
                      name: String,
                      min_version: Opt<u32>|
                      -> rquickjs::Result<Value<'js>> {
                    let host = gb
                        .cross_mod_host()
                        .map_err(|e| throw_host_error(&ctx, e, &ge))?;
                    let desc = host
                        .resolve_interface(&target_mod_id, &name, min_version.0)
                        .map_err(|e| throw_host_error(&ctx, e, &ge))?;
                    let iface = Object::new(ctx.clone())?;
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
                        let cb_err = Arc::clone(&ge);
                        let fn_val = Function::new(
                            ctx.clone(),
                            move |ctx: Ctx<'js>,
                                  args: rquickjs::function::Rest<Value<'js>>|
                                  -> rquickjs::Result<Value<'js>> {
                                let mut hook_args = Vec::with_capacity(args.0.len());
                                for arg in args.0 {
                                    hook_args.push(js_to_hook_value(&ctx, arg, &cb_err)?);
                                }
                                let ret = cb_host
                                    .call_interface(
                                        &cb_caller, &cb_target, &cb_name, cb_gen, &cb_method,
                                        hook_args,
                                    )
                                    .map_err(|e| throw_host_error(&ctx, e, &cb_err))?;
                                hook_to_js_value(&ctx, ret, &cb_bridge, &cb_err)
                            },
                        )?;
                        iface.set(method, fn_val)?;
                    }
                    freeze_js_object(&ctx, &iface, &ge)
                        .map_err(|e| throw_host_error(&ctx, e, &ge))?;
                    Ok(iface.into_value())
                },
            )
            .map_js(ctx, last_err)?,
        )
        .map_js(ctx, last_err)
}

pub(super) fn js_to_hook_value<'js>(
    ctx: &Ctx<'js>,
    val: Value<'js>,
    last_err: &LastHostError,
) -> rquickjs::Result<HookValue> {
    if let Some(obj) = val.as_object()
        && let Ok(meta) = obj.get::<_, Object>(GLOBAL_PROXY_META)
        && let (Ok(raw_key), Ok(owner_id), Ok(owner_gen)) = (
            meta.get::<_, String>("key"),
            meta.get::<_, String>("ownerModId"),
            meta.get::<_, f64>("ownerGen"),
        )
        && let Ok(ffi) = raw_key.parse::<u64>()
        && let Ok(gen_id) = VmGeneration::new(owner_gen as u64)
        && let Ok(owner) = ModIdentity::new(owner_id, gen_id)
    {
        return Ok(HookValue::Proxy(ProxyHandle {
            object_key: slotmap::KeyData::from_ffi(ffi).into(),
            owner,
        }));
    }
    let json = js_to_json(ctx, val, last_err, 0)?;
    Ok(HookValue::Data(json))
}

fn js_to_json<'js>(
    ctx: &Ctx<'js>,
    val: Value<'js>,
    last_err: &LastHostError,
    depth: usize,
) -> rquickjs::Result<JsonValue> {
    if depth > 32 {
        return Err(throw_host_error(
            ctx,
            ScriptError::UnsupportedValue("nested JS value exceeds cross-VM depth limit".into()),
            last_err,
        ));
    }
    if val.is_undefined() || val.is_null() {
        return Ok(JsonValue::Null);
    }
    if let Some(b) = val.as_bool() {
        return Ok(JsonValue::Bool(b));
    }
    if let Some(i) = val.as_int() {
        return Ok(JsonValue::Number(JsonNumber::from(i)));
    }
    if let Some(f) = val.as_number() {
        return JsonNumber::from_f64(f)
            .map(JsonValue::Number)
            .ok_or_else(|| {
                throw_host_error(
                    ctx,
                    ScriptError::UnsupportedValue(
                        "non-finite number cannot cross VM boundary".into(),
                    ),
                    last_err,
                )
            });
    }
    if let Some(s) = val.as_string() {
        return Ok(JsonValue::String(s.to_string()?));
    }
    if let Some(arr) = val.as_array() {
        let mut out = Vec::with_capacity(arr.len());
        for item in arr.iter::<Value>() {
            out.push(js_to_json(ctx, item?, last_err, depth + 1)?);
        }
        return Ok(JsonValue::Array(out));
    }
    if let Some(obj) = val.as_object() {
        let mut map = JsonMap::new();
        for key in obj.keys::<String>() {
            let key = key?;
            let item: Value = obj.get(&key)?;
            map.insert(key, js_to_json(ctx, item, last_err, depth + 1)?);
        }
        return Ok(JsonValue::Object(map));
    }
    Err(throw_host_error(
        ctx,
        ScriptError::UnsupportedValue("unsupported JS value type for cross-VM boundary".into()),
        last_err,
    ))
}

pub(super) fn hook_to_js_value<'js>(
    ctx: &Ctx<'js>,
    val: HookValue,
    bridge: &Arc<HostBridge>,
    last_err: &LastHostError,
) -> rquickjs::Result<Value<'js>> {
    match val {
        HookValue::Data(json) => json_to_js(ctx, &json),
        HookValue::Proxy(handle) => make_js_proxy(ctx, handle, bridge, last_err),
    }
}

fn json_to_js<'js>(ctx: &Ctx<'js>, val: &JsonValue) -> rquickjs::Result<Value<'js>> {
    match val {
        JsonValue::Null => Ok(Value::new_null(ctx.clone())),
        JsonValue::Bool(b) => Ok(Value::new_bool(ctx.clone(), *b)),
        JsonValue::Number(n) => {
            if let Some(i) = n.as_i64()
                && let Ok(i32v) = i32::try_from(i)
            {
                return Ok(Value::new_int(ctx.clone(), i32v));
            }
            Ok(Value::new_float(ctx.clone(), n.as_f64().unwrap_or(0.0)))
        }
        JsonValue::String(s) => Ok(rquickjs::String::from_str(ctx.clone(), s)?.into_value()),
        JsonValue::Array(items) => {
            let arr = Array::new(ctx.clone())?;
            for (idx, item) in items.iter().enumerate() {
                arr.set(idx, json_to_js(ctx, item)?)?;
            }
            Ok(arr.into_value())
        }
        JsonValue::Object(map) => {
            let obj = Object::new(ctx.clone())?;
            for (k, v) in map {
                obj.set(k.as_str(), json_to_js(ctx, v)?)?;
            }
            Ok(obj.into_value())
        }
    }
}

fn make_js_proxy<'js>(
    ctx: &Ctx<'js>,
    handle: ProxyHandle,
    bridge: &Arc<HostBridge>,
    last_err: &LastHostError,
) -> rquickjs::Result<Value<'js>> {
    use slotmap::Key as _;
    let target = Object::new(ctx.clone())?;
    let handler = Object::new(ctx.clone())?;

    let meta = Object::new(ctx.clone())?;
    meta.set("key", handle.object_key.data().as_ffi().to_string())?;
    meta.set("ownerModId", handle.owner.mod_id.clone())?;
    meta.set("ownerGen", handle.owner.generation.get() as f64)?;

    let gb = Arc::clone(bridge);
    let ge = Arc::clone(last_err);
    let gh = handle.clone();
    let meta_clone = meta.clone();
    handler.set(
        "get",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>,
                  _t: Value<'js>,
                  prop: Value<'js>|
                  -> rquickjs::Result<Value<'js>> {
                let Some(name) = prop.as_string().and_then(|s| s.to_string().ok()) else {
                    return Ok(Value::new_undefined(ctx));
                };
                if name == GLOBAL_PROXY_META {
                    return Ok(meta_clone.clone().into_value());
                }
                let host = gb
                    .cross_mod_host()
                    .map_err(|e| throw_host_error(&ctx, e, &ge))?;
                let val = host
                    .proxy_get(&gh, &name)
                    .map_err(|e| throw_host_error(&ctx, e, &ge))?;
                hook_to_js_value(&ctx, val, &gb, &ge)
            },
        )?,
    )?;

    let sb = Arc::clone(bridge);
    let se = Arc::clone(last_err);
    let sh = handle.clone();
    handler.set(
        "set",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>,
                  _t: Value<'js>,
                  prop: Value<'js>,
                  val: Value<'js>|
                  -> rquickjs::Result<bool> {
                let Some(name) = prop.as_string().and_then(|s| s.to_string().ok()) else {
                    return Ok(false);
                };
                let host = sb
                    .cross_mod_host()
                    .map_err(|e| throw_host_error(&ctx, e, &se))?;
                let hook_val = js_to_hook_value(&ctx, val, &se)?;
                host.proxy_set(&sh, &name, hook_val)
                    .map_err(|e| throw_host_error(&ctx, e, &se))?;
                Ok(true)
            },
        )?,
    )?;

    let hb = Arc::clone(bridge);
    let he = Arc::clone(last_err);
    let hh = handle.clone();
    handler.set(
        "has",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, _t: Value<'js>, prop: Value<'js>| -> rquickjs::Result<bool> {
                let Some(name) = prop.as_string().and_then(|s| s.to_string().ok()) else {
                    return Ok(false);
                };
                let host = hb
                    .cross_mod_host()
                    .map_err(|e| throw_host_error(&ctx, e, &he))?;
                host.proxy_has(&hh, &name)
                    .map_err(|e| throw_host_error(&ctx, e, &he))
            },
        )?,
    )?;

    let kb = Arc::clone(bridge);
    let ke = Arc::clone(last_err);
    let kh = handle;
    handler.set(
        "ownKeys",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, _t: Value<'js>| -> rquickjs::Result<Value<'js>> {
                let host = kb
                    .cross_mod_host()
                    .map_err(|e| throw_host_error(&ctx, e, &ke))?;
                let keys = host
                    .proxy_keys(&kh)
                    .map_err(|e| throw_host_error(&ctx, e, &ke))?;
                let arr = Array::new(ctx.clone())?;
                for (idx, k) in keys.into_iter().enumerate() {
                    arr.set(idx, k)?;
                }
                Ok(arr.into_value())
            },
        )?,
    )?;

    let proxy_ctor: Constructor = ctx.globals().get("Proxy")?;
    proxy_ctor.construct((target, handler))
}
