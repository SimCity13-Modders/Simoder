//! QuickJS bindings for `simoder.hooks` v2 native seam hooks (TS/JS authoring mods).
//!
//! The table is installed alongside the existing `simoder.events` / `simoder.interfaces` /
//! `simoder.proxy` cross-mod APIs. It exposes the same target catalogue and per-invocation
//! helpers as Luau `api.hooks` and the SuperBLT-style aliases, while the host registry remains
//! the single owner of targets, ordering, fixes and fault isolation.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use rquickjs::function::{Opt, Rest};
use rquickjs::{Array, Ctx, Function, Object, Value};

use super::cross_mod::CrossModHost;
use super::host_bridge::HostBridge;
use super::js::{JsResultExt, LastHostError, freeze_js_object, throw_host_error};
use crate::native_hooks::{
    SeamHookCallback, SeamHookFrame, SeamHookKind, SeamHookRecord, SeamHookValue, SeamTargetInfo,
    SeamTargetInspection, current_seam_frame_with_token, require_seam_frame,
};
use crate::types::{ModIdentity, ScriptError};

/// Per-VM bag key holding the map of native hook callback functions keyed by callback id.
pub(super) const BAG_NATIVE_HOOK_HANDLERS: &str = "__simoder_native_hook_handlers";

static NEXT_CALLBACK_ID: AtomicU64 = AtomicU64::new(1);

/// Script-side [`SeamHookCallback`] that re-enters the owning QuickJS VM through the scheduler.
struct JsSeamHookCallback {
    owner: ModIdentity,
    callback_id: String,
    host: Arc<dyn CrossModHost>,
}

impl SeamHookCallback for JsSeamHookCallback {
    fn invoke(&self, frame: Arc<dyn SeamHookFrame>) -> Result<(), String> {
        let _guard = crate::native_hooks::push_seam_frame(frame);
        self.host
            .invoke_native_hook(&self.owner, &self.callback_id)
            .map_err(|error| error.to_string())
    }
}

/// Throw a host error from a binding closure.
fn fail<T>(
    ctx: &Ctx<'_>,
    last_err: &LastHostError,
    message: impl Into<String>,
) -> rquickjs::Result<T> {
    Err(throw_host_error(
        ctx,
        ScriptError::InvocationFailed(message.into()),
        last_err,
    ))
}

/// Convert one host value into its JS representation (`U64` uses `{ low, high }` beyond safe
/// integers). Pointer values are opaque host tokens and are never converted to a JS number; a
/// pointer-typed slot faults closed instead of leaking an address into script space.
fn seam_value_to_js<'js>(ctx: &Ctx<'js>, value: SeamHookValue) -> rquickjs::Result<Value<'js>> {
    Ok(match value {
        SeamHookValue::I32(v) => Value::new_int(ctx.clone(), v),
        SeamHookValue::U32(v) if v <= i32::MAX as u32 => Value::new_int(ctx.clone(), v as i32),
        SeamHookValue::U32(v) => Value::new_float(ctx.clone(), f64::from(v)),
        SeamHookValue::F32(v) => Value::new_float(ctx.clone(), f64::from(v)),
        SeamHookValue::F64(v) => Value::new_float(ctx.clone(), v),
        SeamHookValue::Ptr(_) => {
            return Err(rquickjs::Exception::throw_message(
                ctx,
                "pointer hook values are opaque and cannot be exposed to scripts",
            ));
        }
        SeamHookValue::U64(v) if v <= 9_007_199_254_740_991 => {
            Value::new_float(ctx.clone(), v as f64)
        }
        SeamHookValue::U64(v) => {
            let object = Object::new(ctx.clone())?;
            object.set("low", (v & 0xFFFF_FFFF) as f64)?;
            object.set("high", (v >> 32) as f64)?;
            object.into_value()
        }
    })
}

/// Resolve the active frame only when its invocation token matches the handle's captured token.
/// A `self` handle retained after its callback returns is rejected even during a later callback.
fn frame_for_token(token: u64) -> Result<Arc<dyn SeamHookFrame>, String> {
    match current_seam_frame_with_token() {
        Some((active, frame)) if active == token => Ok(frame),
        _ => {
            Err("self handle expired: it is only valid during the callback that received it".into())
        }
    }
}

/// Convert one JS argument/return value into a host value, refusing non-finite numbers.
fn js_to_seam_value(value: &Value<'_>) -> Result<SeamHookValue, String> {
    if let Some(number) = value.as_number() {
        if !number.is_finite() {
            return Err("non-finite floating-point value is not allowed".into());
        }
        return Ok(SeamHookValue::F64(number));
    }
    if let Some(object) = value.as_object() {
        let low: f64 = object
            .get("low")
            .map_err(|_| "u64 value must be a number or { low, high } object".to_owned())?;
        let high: f64 = object
            .get("high")
            .map_err(|_| "u64 value must be a number or { low, high } object".to_owned())?;
        if !low.is_finite() || !high.is_finite() || low.fract() != 0.0 || high.fract() != 0.0 {
            return Err("u64 { low, high } fields must be finite integers".into());
        }
        if !(0.0..=4_294_967_295.0).contains(&low) || !(0.0..=4_294_967_295.0).contains(&high) {
            return Err("u64 { low, high } fields are outside the u32 range".into());
        }
        return Ok(SeamHookValue::U64((high as u64) << 32 | (low as u64)));
    }
    Err(format!(
        "expected a numeric hook value, got {}",
        value.type_name()
    ))
}

/// Read a non-negative integral hook id from a JS number.
fn js_hook_id(value: &Value<'_>) -> Result<u64, String> {
    let Some(number) = value.as_number() else {
        return Err("hook id must be a number".into());
    };
    if !number.is_finite()
        || number.fract() != 0.0
        || number < 0.0
        || number > 9_007_199_254_740_991.0
    {
        return Err("hook id must be an exact non-negative integer".into());
    }
    Ok(number as u64)
}

/// Build a plain JS object from a target descriptor.
fn target_info_to_js<'js>(ctx: &Ctx<'js>, info: &SeamTargetInfo) -> rquickjs::Result<Value<'js>> {
    let object = Object::new(ctx.clone())?;
    object.set("id", info.id.as_str())?;
    let aliases = Array::new(ctx.clone())?;
    for (index, alias) in info.aliases.iter().enumerate() {
        aliases.set(index, alias.as_str())?;
    }
    object.set("aliases", aliases)?;
    object.set("domain", info.domain.as_str())?;
    match &info.class {
        Some(class) => object.set("class", class.as_str())?,
        None => object.set("class", Value::new_null(ctx.clone()))?,
    }
    object.set("method", info.method.as_str())?;
    object.set("seam", info.seam.as_str())?;
    object.set("installKind", info.install_kind.as_str())?;
    object.set("availability", info.availability.as_str())?;
    object.set("basePolicy", info.base_policy.as_str())?;
    object.set("convention", info.convention.as_str())?;
    object.set("allowBlock", info.allow_block)?;
    object.set("hasImplicitThis", info.has_implicit_this)?;
    object.set("return", info.return_type.as_str())?;
    object.set("returnsValue", info.return_type != "void")?;
    object.set("stackPop", f64::from(info.stack_pop))?;
    object.set("note", info.note.as_str())?;
    let args = Array::new(ctx.clone())?;
    for (index, arg) in info.args.iter().enumerate() {
        let entry = Object::new(ctx.clone())?;
        entry.set("name", arg.name.as_str())?;
        entry.set("type", arg.ty.as_str())?;
        entry.set("access", arg.access.as_str())?;
        entry.set("rePending", arg.re_pending)?;
        args.set(index, entry)?;
    }
    object.set("args", args)?;
    match &info.fields {
        Some(fields) => {
            let array = Array::new(ctx.clone())?;
            for (index, field) in fields.iter().enumerate() {
                let entry = Object::new(ctx.clone())?;
                entry.set("name", field.name.as_str())?;
                entry.set("offset", f64::from(field.offset))?;
                entry.set("type", field.ty.as_str())?;
                entry.set("access", field.access.as_str())?;
                array.set(index, entry)?;
            }
            object.set("fields", array)?;
        }
        None => object.set("fields", Value::new_null(ctx.clone()))?,
    }
    match &info.layout_class {
        Some(class) => object.set("layoutClass", class.as_str())?,
        None => object.set("layoutClass", Value::new_null(ctx.clone()))?,
    }
    Ok(object.into_value())
}

/// Build a plain JS object from one frozen hook record.
fn record_to_js<'js>(ctx: &Ctx<'js>, record: &SeamHookRecord) -> rquickjs::Result<Value<'js>> {
    let object = Object::new(ctx.clone())?;
    object.set("id", record.id as f64)?;
    match &record.target {
        Some(target) => object.set("target", target.as_str())?,
        None => object.set("target", Value::new_null(ctx.clone()))?,
    }
    object.set("seam", record.seam.as_str())?;
    object.set("kind", record.kind.as_str())?;
    object.set("key", record.key.as_str())?;
    object.set("priority", f64::from(record.priority))?;
    object.set("order", record.order as f64)?;
    object.set("owner", record.owner.as_str())?;
    object.set("generation", record.generation as f64)?;
    object.set("origin", record.origin.as_str())?;
    object.set("state", record.state.as_str())?;
    object.set("active", record.active)?;
    Ok(object.into_value())
}

fn record_array_to_js<'js>(
    ctx: &Ctx<'js>,
    records: &[SeamHookRecord],
) -> rquickjs::Result<Value<'js>> {
    let array = Array::new(ctx.clone())?;
    for (index, record) in records.iter().enumerate() {
        array.set(index, record_to_js(ctx, record)?)?;
    }
    Ok(array.into_value())
}

fn inspect_to_js<'js>(ctx: &Ctx<'js>, view: &SeamTargetInspection) -> rquickjs::Result<Value<'js>> {
    let object = Object::new(ctx.clone())?;
    object.set("target", view.target.as_str())?;
    match view.winner {
        Some(winner) => object.set("winner", winner as f64)?,
        None => object.set("winner", Value::new_null(ctx.clone()))?,
    }
    object.set("pre", record_array_to_js(ctx, &view.pre)?)?;
    object.set("post", record_array_to_js(ctx, &view.post)?)?;
    object.set("overrides", record_array_to_js(ctx, &view.overrides)?)?;
    object.set("data", record_array_to_js(ctx, &view.data)?)?;
    match &view.base {
        Some(base) => object.set("base", record_to_js(ctx, base)?)?,
        None => object.set("base", Value::new_null(ctx.clone()))?,
    }
    Ok(object.into_value())
}

/// Build the `self` field handle exposed to a hook callback.
///
/// The handle is a plain object with `getField(name)` and `setField(name, value)` methods bound to
/// this invocation's opaque token; it is revoked when the callback returns (including inside a
/// later callback on the same thread). No receiver address or direct field property is exposed.
fn build_self_value<'js>(ctx: &Ctx<'js>, last_err: &LastHostError) -> rquickjs::Result<Value<'js>> {
    let Some((frame_token, _frame)) = current_seam_frame_with_token() else {
        return Err(throw_host_error(
            ctx,
            ScriptError::InvocationFailed(
                "self handle requested outside an active callback".into(),
            ),
            last_err,
        ));
    };
    let target = Object::new(ctx.clone())?;
    let err_get = Arc::clone(last_err);
    let get_ctx = ctx.clone();
    target.set(
        "getField",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, name: String| -> rquickjs::Result<Value<'js>> {
                if name.is_empty() {
                    return fail(&ctx, &err_get, "self field name must not be empty");
                }
                let frame = frame_for_token(frame_token).map_err(|message| {
                    throw_host_error(&ctx, ScriptError::InvocationFailed(message), &err_get)
                })?;
                let value = frame.get_field(&name).map_err(|message| {
                    throw_host_error(&ctx, ScriptError::InvocationFailed(message), &err_get)
                })?;
                seam_value_to_js(&ctx, value)
            },
        )?,
    )?;
    let err_set = Arc::clone(last_err);
    let set_ctx = ctx.clone();
    target.set(
        "setField",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, name: String, value: Value<'js>| -> rquickjs::Result<()> {
                if name.is_empty() {
                    return fail(&ctx, &err_set, "self field name must not be empty");
                }
                let frame = frame_for_token(frame_token).map_err(|message| {
                    throw_host_error(&ctx, ScriptError::InvocationFailed(message), &err_set)
                })?;
                let converted = js_to_seam_value(&value).map_err(|message| {
                    throw_host_error(&ctx, ScriptError::InvocationFailed(message), &err_set)
                })?;
                frame.set_field(&name, converted).map_err(|message| {
                    throw_host_error(&ctx, ScriptError::InvocationFailed(message), &err_set)
                })
            },
        )?,
    )?;
    let _ = (get_ctx, set_ctx);
    Ok(target.into_value())
}

/// Build the `(self, ...args)` call vector for the active invocation frame.
pub(super) fn build_hook_call_args<'js>(
    ctx: &Ctx<'js>,
    _bridge: &Arc<HostBridge>,
    last_err: &LastHostError,
) -> Result<Vec<Value<'js>>, ScriptError> {
    let frame = require_seam_frame().map_err(ScriptError::InvocationFailed)?;
    let mut values = Vec::with_capacity(frame.arg_count() + 1);
    if frame.has_self() {
        values.push(build_self_value(ctx, last_err).map_js(ctx, last_err)?);
    } else {
        values.push(Value::new_undefined(ctx.clone()));
    }
    for index in 0..frame.arg_count() {
        let value = frame
            .get_arg(index)
            .map_err(ScriptError::InvocationFailed)?;
        values.push(seam_value_to_js(ctx, value).map_js(ctx, last_err)?);
    }
    Ok(values)
}

/// Resolve the callback function stored for `callback_id`.
pub(super) fn hook_handler_function<'js>(
    ctx: &Ctx<'js>,
    callback_id: &str,
    last_err: &LastHostError,
) -> Result<Option<Function<'js>>, ScriptError> {
    let Some(bag) = ctx.userdata::<Object>() else {
        return Err(ScriptError::RuntimeClosed(
            "JS runtime userdata already released".into(),
        ));
    };
    let handlers: Object = bag.get(BAG_NATIVE_HOOK_HANDLERS).map_js(ctx, last_err)?;
    drop(bag);
    if !handlers.contains_key(callback_id).map_js(ctx, last_err)? {
        return Ok(None);
    }
    let value: Value = handlers.get(callback_id).map_js(ctx, last_err)?;
    Ok(value.into_function())
}

/// Apply the JS callback's returned value to the active invocation frame.
pub(super) fn apply_hook_return<'js>(
    ctx: &Ctx<'js>,
    value: Value<'js>,
    last_err: &LastHostError,
) -> Result<(), ScriptError> {
    if value.is_undefined() || value.is_null() {
        return Ok(());
    }
    let frame = require_seam_frame().map_err(ScriptError::InvocationFailed)?;
    if !frame.returns_value() {
        return Ok(());
    }
    let converted = js_to_seam_value(&value).map_err(ScriptError::InvocationFailed)?;
    frame
        .set_return(converted)
        .map_err(ScriptError::InvocationFailed)
        .inspect_err(|err| {
            *last_err.lock() = Some((err.to_string(), err.clone()));
        })?;
    let _ = ctx;
    Ok(())
}

/// Resolve a 1-based index or declared argument name into a zero-based index.
fn resolve_arg_index(frame: &Arc<dyn SeamHookFrame>, key: &Value<'_>) -> Result<usize, String> {
    if let Some(name) = key.as_string().and_then(|value| value.to_string().ok()) {
        return frame
            .arg_index(&name)
            .ok_or_else(|| format!("unknown hook argument '{name}'"));
    }
    if let Some(number) = key.as_number() {
        let index = number as i64;
        if !number.is_finite()
            || number.fract() != 0.0
            || index < 1
            || (index as usize) > frame.arg_count()
        {
            return Err(format!(
                "hook argument index {number} is out of range (1..={})",
                frame.arg_count()
            ));
        }
        return Ok(index as usize - 1);
    }
    Err("hook argument selector must be a name or 1-based index".into())
}

/// Register a pre/post/override callback with the host registry.
fn register_hook<'js>(
    ctx: &Ctx<'js>,
    bridge: &Arc<HostBridge>,
    last_err: &LastHostError,
    kind: SeamHookKind,
    rest: Rest<Value<'js>>,
) -> rquickjs::Result<Value<'js>> {
    let Some(host) = bridge.native_seam_hooks() else {
        return fail(
            ctx,
            last_err,
            "native seam hooks host is unavailable in this VM",
        );
    };
    let values = rest.0;
    let Some(target) = values
        .first()
        .and_then(|value| value.as_string())
        .and_then(|value| value.to_string().ok())
    else {
        return fail(
            ctx,
            last_err,
            "first argument must be the target or legacy seam name",
        );
    };
    let mut key: Option<String> = None;
    let mut function: Option<Function<'js>> = None;
    let mut options: Option<Object<'js>> = None;
    for value in values.into_iter().skip(1) {
        if value.is_string() && key.is_none() && function.is_none() {
            key = value.as_string().and_then(|text| text.to_string().ok());
        } else if value.is_function() && function.is_none() {
            function = value.into_function();
        } else if let Some(object) = value.as_object() {
            if options.is_none() {
                options = Some(object.clone());
            } else {
                return fail(ctx, last_err, "unexpected hook registration argument");
            }
        } else {
            return fail(ctx, last_err, "unexpected hook registration argument");
        }
    }
    let Some(function) = function else {
        return fail(
            ctx,
            last_err,
            format!("{} hook requires a callback function", kind.as_str()),
        );
    };
    let mut priority = 0i32;
    if let Some(object) = &options {
        for name in object.keys::<String>() {
            let name = name.map_err(|error| {
                throw_host_error(
                    ctx,
                    ScriptError::InvocationFailed(error.to_string()),
                    last_err,
                )
            })?;
            if name != "priority" && name != "key" {
                return fail(ctx, last_err, format!("unknown hook option '{name}'"));
            }
        }
        if let Some(value) = object.get::<_, Option<f64>>("priority").map_err(|error| {
            throw_host_error(
                ctx,
                ScriptError::InvocationFailed(error.to_string()),
                last_err,
            )
        })? {
            if value.fract() != 0.0 || value < f64::from(i32::MIN) || value > f64::from(i32::MAX) {
                return fail(ctx, last_err, "hook priority must be a 32-bit integer");
            }
            priority = value as i32;
        }
        if let Some(value) = object.get::<_, Option<Value>>("key").map_err(|error| {
            throw_host_error(
                ctx,
                ScriptError::InvocationFailed(error.to_string()),
                last_err,
            )
        })? {
            if key.is_some() {
                return fail(ctx, last_err, "hook key was supplied more than once");
            }
            let Some(value) = value.as_string().and_then(|text| text.to_string().ok()) else {
                return fail(ctx, last_err, "hook option 'key' must be a string");
            };
            key = Some(value);
        }
    }
    let key = key.unwrap_or_else(|| kind.as_str().to_owned());
    let cross = bridge
        .cross_mod_host()
        .map_err(|error| throw_host_error(ctx, error, last_err))?;
    let owner = bridge.identity.clone();
    let callback_id = format!("nh_{}", NEXT_CALLBACK_ID.fetch_add(1, Ordering::Relaxed));
    let Some(bag) = ctx.userdata::<Object>() else {
        return fail(ctx, last_err, "JS runtime userdata already released");
    };
    let handlers: Object = bag.get(BAG_NATIVE_HOOK_HANDLERS)?;
    handlers.set(callback_id.as_str(), function)?;
    let callback: Arc<dyn SeamHookCallback> = Arc::new(JsSeamHookCallback {
        owner: owner.clone(),
        callback_id: callback_id.clone(),
        host: cross,
    });
    let result = match kind {
        SeamHookKind::Pre => host.pre(&owner, &target, &key, priority, callback),
        SeamHookKind::Post => host.post(&owner, &target, &key, priority, callback),
        SeamHookKind::Override => host.override_hook(&owner, &target, &key, priority, callback),
    };
    if result.is_err() {
        let _ = handlers.remove(callback_id.as_str());
    }
    match result {
        Ok(record) => record_to_js(ctx, &record),
        Err(message) => fail(ctx, last_err, message),
    }
}

/// Install the `simoder.hooks` v2 table on a JS VM.
pub(super) fn install_native_hooks_api<'js>(
    ctx: &Ctx<'js>,
    simoder: &Object<'js>,
    bridge: &Arc<HostBridge>,
    last_err: &LastHostError,
) -> Result<(), ScriptError> {
    let hooks = Object::new(ctx.clone()).map_js(ctx, last_err)?;
    hooks.set("version", 2).map_js(ctx, last_err)?;

    let target_bridge = Arc::clone(bridge);
    let target_err = Arc::clone(last_err);
    hooks
        .set(
            "targets",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>| -> rquickjs::Result<Value<'js>> {
                    let Some(host) = target_bridge.native_seam_hooks() else {
                        return fail(
                            &ctx,
                            &target_err,
                            "native seam hooks host is unavailable in this VM",
                        );
                    };
                    let array = Array::new(ctx.clone())?;
                    for (index, target) in host.targets().into_iter().enumerate() {
                        array.set(index, target)?;
                    }
                    Ok(array.into_value())
                },
            )
            .map_js(ctx, last_err)?,
        )
        .map_js(ctx, last_err)?;

    let describe_bridge = Arc::clone(bridge);
    let describe_err = Arc::clone(last_err);
    hooks
        .set(
            "describe",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, name: String| -> rquickjs::Result<Value<'js>> {
                    let Some(host) = describe_bridge.native_seam_hooks() else {
                        return fail(
                            &ctx,
                            &describe_err,
                            "native seam hooks host is unavailable in this VM",
                        );
                    };
                    match host.describe(&name) {
                        Ok(info) => target_info_to_js(&ctx, &info),
                        Err(message) => fail(&ctx, &describe_err, message),
                    }
                },
            )
            .map_js(ctx, last_err)?,
        )
        .map_js(ctx, last_err)?;

    let ready_bridge = Arc::clone(bridge);
    let ready_err = Arc::clone(last_err);
    hooks
        .set(
            "isReady",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, name: String| -> rquickjs::Result<bool> {
                    let Some(host) = ready_bridge.native_seam_hooks() else {
                        return fail(
                            &ctx,
                            &ready_err,
                            "native seam hooks host is unavailable in this VM",
                        );
                    };
                    host.is_ready(&name).map_err(|message| {
                        throw_host_error(&ctx, ScriptError::InvocationFailed(message), &ready_err)
                    })
                },
            )
            .map_js(ctx, last_err)?,
        )
        .map_js(ctx, last_err)?;

    for (name, kind, alias) in [
        ("pre", SeamHookKind::Pre, "PreHook"),
        ("post", SeamHookKind::Post, "PostHook"),
        ("override", SeamHookKind::Override, "OverrideFunction"),
    ] {
        let register_bridge = Arc::clone(bridge);
        let register_err = Arc::clone(last_err);
        let function = Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, rest: Rest<Value<'js>>| -> rquickjs::Result<Value<'js>> {
                register_hook(&ctx, &register_bridge, &register_err, kind, rest)
            },
        )
        .map_js(ctx, last_err)?;
        hooks.set(name, function.clone()).map_js(ctx, last_err)?;
        hooks.set(alias, function).map_js(ctx, last_err)?;
    }

    let remove_bridge = Arc::clone(bridge);
    let remove_err = Arc::clone(last_err);
    hooks
        .set(
            "remove",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, id: Value<'js>| -> rquickjs::Result<()> {
                    let Some(host) = remove_bridge.native_seam_hooks() else {
                        return fail(
                            &ctx,
                            &remove_err,
                            "native seam hooks host is unavailable in this VM",
                        );
                    };
                    let id = js_hook_id(&id).map_err(|message| {
                        throw_host_error(&ctx, ScriptError::InvocationFailed(message), &remove_err)
                    })?;
                    host.remove(&remove_bridge.identity, id).map_err(|message| {
                        throw_host_error(&ctx, ScriptError::InvocationFailed(message), &remove_err)
                    })
                },
            )
            .map_js(ctx, last_err)?,
        )
        .map_js(ctx, last_err)?;

    let list_bridge = Arc::clone(bridge);
    let list_err = Arc::clone(last_err);
    hooks
        .set(
            "list",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, target: Opt<String>| -> rquickjs::Result<Value<'js>> {
                    let Some(host) = list_bridge.native_seam_hooks() else {
                        return fail(
                            &ctx,
                            &list_err,
                            "native seam hooks host is unavailable in this VM",
                        );
                    };
                    match host.list(target.0.as_deref()) {
                        Ok(records) => record_array_to_js(&ctx, &records),
                        Err(message) => fail(&ctx, &list_err, message),
                    }
                },
            )
            .map_js(ctx, last_err)?,
        )
        .map_js(ctx, last_err)?;

    let inspect_bridge = Arc::clone(bridge);
    let inspect_err = Arc::clone(last_err);
    hooks
        .set(
            "inspect",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, name: String| -> rquickjs::Result<Value<'js>> {
                    let Some(host) = inspect_bridge.native_seam_hooks() else {
                        return fail(
                            &ctx,
                            &inspect_err,
                            "native seam hooks host is unavailable in this VM",
                        );
                    };
                    match host.inspect(&name) {
                        Ok(view) => inspect_to_js(&ctx, &view),
                        Err(message) => fail(&ctx, &inspect_err, message),
                    }
                },
            )
            .map_js(ctx, last_err)?,
        )
        .map_js(ctx, last_err)?;

    let get_return_err = Arc::clone(last_err);
    hooks
        .set(
            "getReturn",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>| -> rquickjs::Result<Value<'js>> {
                    let frame = require_seam_frame().map_err(|message| {
                        throw_host_error(
                            &ctx,
                            ScriptError::InvocationFailed(message),
                            &get_return_err,
                        )
                    })?;
                    match frame.get_return().map_err(|message| {
                        throw_host_error(
                            &ctx,
                            ScriptError::InvocationFailed(message),
                            &get_return_err,
                        )
                    })? {
                        Some(value) => seam_value_to_js(&ctx, value),
                        None => Ok(Value::new_undefined(ctx.clone())),
                    }
                },
            )
            .map_js(ctx, last_err)?,
        )
        .map_js(ctx, last_err)?;

    let set_return_err = Arc::clone(last_err);
    hooks
        .set(
            "setReturn",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, value: Value<'js>| -> rquickjs::Result<()> {
                    let frame = require_seam_frame().map_err(|message| {
                        throw_host_error(
                            &ctx,
                            ScriptError::InvocationFailed(message),
                            &set_return_err,
                        )
                    })?;
                    if !frame.returns_value() {
                        return fail(&ctx, &set_return_err, "target has no return value");
                    }
                    let converted = js_to_seam_value(&value).map_err(|message| {
                        throw_host_error(
                            &ctx,
                            ScriptError::InvocationFailed(message),
                            &set_return_err,
                        )
                    })?;
                    frame.set_return(converted).map_err(|message| {
                        throw_host_error(
                            &ctx,
                            ScriptError::InvocationFailed(message),
                            &set_return_err,
                        )
                    })
                },
            )
            .map_js(ctx, last_err)?,
        )
        .map_js(ctx, last_err)?;

    let get_arg_err = Arc::clone(last_err);
    hooks
        .set(
            "getArg",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, key: Value<'js>| -> rquickjs::Result<Value<'js>> {
                    let frame = require_seam_frame().map_err(|message| {
                        throw_host_error(&ctx, ScriptError::InvocationFailed(message), &get_arg_err)
                    })?;
                    let index = resolve_arg_index(&frame, &key).map_err(|message| {
                        throw_host_error(&ctx, ScriptError::InvocationFailed(message), &get_arg_err)
                    })?;
                    let value = frame.get_arg(index).map_err(|message| {
                        throw_host_error(&ctx, ScriptError::InvocationFailed(message), &get_arg_err)
                    })?;
                    seam_value_to_js(&ctx, value)
                },
            )
            .map_js(ctx, last_err)?,
        )
        .map_js(ctx, last_err)?;

    let set_arg_err = Arc::clone(last_err);
    hooks
        .set(
            "setArg",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, key: Value<'js>, value: Value<'js>| -> rquickjs::Result<()> {
                    let frame = require_seam_frame().map_err(|message| {
                        throw_host_error(&ctx, ScriptError::InvocationFailed(message), &set_arg_err)
                    })?;
                    let index = resolve_arg_index(&frame, &key).map_err(|message| {
                        throw_host_error(&ctx, ScriptError::InvocationFailed(message), &set_arg_err)
                    })?;
                    if frame.arg_access(index) != Some("rw") {
                        let name = frame.arg_name(index).unwrap_or("argument");
                        return fail(
                            &ctx,
                            &set_arg_err,
                            format!("hook argument '{name}' is read-only"),
                        );
                    }
                    let converted = js_to_seam_value(&value).map_err(|message| {
                        throw_host_error(&ctx, ScriptError::InvocationFailed(message), &set_arg_err)
                    })?;
                    frame.set_arg(index, converted).map_err(|message| {
                        throw_host_error(&ctx, ScriptError::InvocationFailed(message), &set_arg_err)
                    })
                },
            )
            .map_js(ctx, last_err)?,
        )
        .map_js(ctx, last_err)?;

    let block_err = Arc::clone(last_err);
    hooks
        .set(
            "block",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, fallback: Opt<Value<'js>>| -> rquickjs::Result<()> {
                    let frame = require_seam_frame().map_err(|message| {
                        throw_host_error(&ctx, ScriptError::InvocationFailed(message), &block_err)
                    })?;
                    if let Some(value) = fallback.0
                        && !value.is_undefined()
                        && !value.is_null()
                    {
                        if !frame.returns_value() {
                            return fail(&ctx, &block_err, "target has no return value");
                        }
                        let converted = js_to_seam_value(&value).map_err(|message| {
                            throw_host_error(
                                &ctx,
                                ScriptError::InvocationFailed(message),
                                &block_err,
                            )
                        })?;
                        frame.set_return(converted).map_err(|message| {
                            throw_host_error(
                                &ctx,
                                ScriptError::InvocationFailed(message),
                                &block_err,
                            )
                        })?;
                    }
                    frame.block().map_err(|message| {
                        throw_host_error(&ctx, ScriptError::InvocationFailed(message), &block_err)
                    })
                },
            )
            .map_js(ctx, last_err)?,
        )
        .map_js(ctx, last_err)?;

    let next_err = Arc::clone(last_err);
    hooks
        .set(
            "next",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>| -> rquickjs::Result<Value<'js>> {
                    let frame = require_seam_frame().map_err(|message| {
                        throw_host_error(&ctx, ScriptError::InvocationFailed(message), &next_err)
                    })?;
                    match frame.next().map_err(|message| {
                        throw_host_error(&ctx, ScriptError::InvocationFailed(message), &next_err)
                    })? {
                        Some(value) => seam_value_to_js(&ctx, value),
                        None => Ok(Value::new_undefined(ctx.clone())),
                    }
                },
            )
            .map_js(ctx, last_err)?,
        )
        .map_js(ctx, last_err)?;

    let function_bridge = Arc::clone(bridge);
    let function_err = Arc::clone(last_err);
    let get_function = Function::new(
        ctx.clone(),
        move |ctx: Ctx<'js>, target: String| -> rquickjs::Result<Value<'js>> {
            let Some(host) = function_bridge.native_seam_hooks() else {
                return fail(
                    &ctx,
                    &function_err,
                    "native seam hooks host is unavailable in this VM",
                );
            };
            let handle = host
                .get_function(&function_bridge.identity, &target)
                .map_err(|message| {
                    throw_host_error(&ctx, ScriptError::InvocationFailed(message), &function_err)
                })?;
            let owner = function_bridge.identity.clone();
            let host_for_call = Arc::clone(&host);
            let err_for_call = Arc::clone(&function_err);
            let function = Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, rest: Rest<Value<'js>>| -> rquickjs::Result<Value<'js>> {
                    let mut args = Vec::with_capacity(rest.0.len());
                    for value in rest.0 {
                        args.push(js_to_seam_value(&value).map_err(|message| {
                            throw_host_error(
                                &ctx,
                                ScriptError::InvocationFailed(message),
                                &err_for_call,
                            )
                        })?);
                    }
                    match host_for_call.invoke_function(&owner, handle, &args) {
                        Ok(Some(value)) => seam_value_to_js(&ctx, value),
                        Ok(None) => Ok(Value::new_undefined(ctx.clone())),
                        Err(message) => fail(&ctx, &err_for_call, message),
                    }
                },
            )?;
            Ok(function.into_value())
        },
    )
    .map_js(ctx, last_err)?;
    hooks
        .set("getFunction", get_function.clone())
        .map_js(ctx, last_err)?;
    hooks
        .set("GetFunction", get_function)
        .map_js(ctx, last_err)?;

    for (canonical, alias) in [
        ("getReturn", "GetReturn"),
        ("getArg", "GetArg"),
        ("setArg", "SetArg"),
        ("next", "Next"),
        ("block", "Block"),
    ] {
        let function: Function = hooks.get(canonical).map_js(ctx, last_err)?;
        hooks.set(alias, function).map_js(ctx, last_err)?;
    }
    freeze_js_object(ctx, &hooks, last_err)?;
    simoder.prop("hooks", hooks).map_js(ctx, last_err)?;
    Ok(())
}
