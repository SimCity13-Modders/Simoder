//! Isolated ECMAScript engine backend (`rquickjs` QuickJS-NG) with heap/stack caps,
//! single-shot interrupt registration, frozen `simoder` APIs, and CommonJS `require`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use parking_lot::Mutex;
use rquickjs::function::{Constructor, Opt};
use rquickjs::{Context, Ctx, Exception, Function, Object, Runtime, Value};
use serde_json::Value as JsonValue;
use simoder_formats::sc_properties::PropType;

use crate::config::SCRIPT_API_VERSION;
use crate::delayed_calls::{DelayClock, DelayedCallPolicyOnNoCity};
use crate::hooks::HookValue;
use crate::types::{ScriptDefinition, ScriptError};
use crate::vm::{
    BudgetGuard, ExecutionBudgetTracker, HostBridge, PropertyKey, prop_codec, validate_u32_number,
};

const BAG_LIFECYCLE: &str = "__simoder_lifecycle";
const BAG_CACHE: &str = "__simoder_module_cache";
const BAG_DELAYED_CALLS: &str = "__simoder_delayed_calls";

pub(super) type LastHostError = Arc<Mutex<Option<(String, ScriptError)>>>;

pub(super) trait JsResultExt<T> {
    fn map_js(self, ctx: &Ctx<'_>, host_err: &LastHostError) -> Result<T, ScriptError>;
}

impl<T> JsResultExt<T> for rquickjs::Result<T> {
    fn map_js(self, ctx: &Ctx<'_>, host_err: &LastHostError) -> Result<T, ScriptError> {
        self.map_err(|err| map_ctx_error(ctx, err, None, host_err))
    }
}

pub(crate) struct JsBackend {
    // Context (and its userdata) must drop before Runtime.
    context: Context,
    runtime: Runtime,
    has_on_tick: bool,
    has_on_disable: bool,
    interrupted: Arc<AtomicBool>,
    last_host_error: LastHostError,
    bridge: Arc<HostBridge>,
}

impl JsBackend {
    pub(crate) fn spawn(
        bridge: &Arc<HostBridge>,
        definition: &ScriptDefinition,
        budget: &Arc<ExecutionBudgetTracker>,
    ) -> Result<Self, ScriptError> {
        let last_host_error = Arc::new(Mutex::new(None));
        let runtime = Runtime::new().map_err(|err| {
            ScriptError::MemoryLimitExceeded(format!("failed to create QuickJS runtime: {err}"))
        })?;
        runtime.set_max_stack_size(definition.limits.js_max_stack_bytes);

        let interrupted = Arc::new(AtomicBool::new(false));
        let budget_int = Arc::clone(budget);
        let flag_int = Arc::clone(&interrupted);
        // Registered once per VM; armed/disarmed lock-free via ExecutionBudgetTracker.
        runtime.set_interrupt_handler(Some(Box::new(move || {
            if budget_int.poll_exceeded().is_some() {
                flag_int.store(true, Ordering::Release);
                return true;
            }
            false
        })));

        let context = Context::full(&runtime).map_err(|err| {
            ScriptError::MemoryLimitExceeded(format!("failed to create QuickJS context: {err}"))
        })?;

        context.with(|ctx| -> Result<(), ScriptError> {
            let bag = Object::new(ctx.clone()).map_js(&ctx, &last_host_error)?;
            let cache = Object::new_proto(ctx.clone(), None).map_js(&ctx, &last_host_error)?;
            let delayed = Object::new_proto(ctx.clone(), None).map_js(&ctx, &last_host_error)?;
            let events = Object::new_proto(ctx.clone(), None).map_js(&ctx, &last_host_error)?;
            let interfaces = Object::new_proto(ctx.clone(), None).map_js(&ctx, &last_host_error)?;
            let native_hooks =
                Object::new_proto(ctx.clone(), None).map_js(&ctx, &last_host_error)?;
            bag.set(BAG_CACHE, cache).map_js(&ctx, &last_host_error)?;
            bag.set(
                super::native_hooks_js::BAG_NATIVE_HOOK_HANDLERS,
                native_hooks,
            )
            .map_js(&ctx, &last_host_error)?;
            bag.set(BAG_DELAYED_CALLS, delayed)
                .map_js(&ctx, &last_host_error)?;
            bag.set(super::js_cross_mod::BAG_EVENT_HANDLERS, events)
                .map_js(&ctx, &last_host_error)?;
            bag.set(super::js_cross_mod::BAG_INTERFACE_HANDLERS, interfaces)
                .map_js(&ctx, &last_host_error)?;
            ctx.store_userdata(bag).map_err(|_| {
                ScriptError::SchedulerError("failed to bind QuickJS userdata".into())
            })?;

            install_environment(&ctx, bridge, &last_host_error)
        })?;

        // Set memory limit outside `context.with` to avoid re-entrant `Runtime` lock under `parallel`.
        runtime.set_memory_limit(definition.limits.memory_bytes);

        let (has_enable, has_on_tick, has_on_disable) =
            context.with(|ctx| -> Result<(bool, bool, bool), ScriptError> {
                interrupted.store(false, Ordering::Release);
                *last_host_error.lock() = None;
                let guard = budget.arm(definition.limits.budget_ms);
                let cmd_guard = bridge.begin_callback();

                let req = build_require(
                    &ctx,
                    Arc::clone(bridge),
                    definition.entry.clone(),
                    Arc::clone(&last_host_error),
                )?;
                let exports =
                    eval_commonjs_module(&ctx, &definition.entry, &definition.entry_code, req)
                        .map_err(|err| {
                            finish_js_error(&ctx, err, &guard, &interrupted, &last_host_error)
                        })?;
                *last_host_error.lock() = None;

                let lifecycle = exports.into_object().ok_or_else(|| {
                    ScriptError::InvocationFailed(
                        "JS script entry must export a lifecycle object".into(),
                    )
                })?;
                let has_e = has_js_fn(&ctx, &lifecycle, "onEnable", &last_host_error)?;
                let has_t = has_js_fn(&ctx, &lifecycle, "onTick", &last_host_error)?;
                let has_d = has_js_fn(&ctx, &lifecycle, "onDisable", &last_host_error)?;

                if let Some(bag_guard) = ctx.userdata::<Object>() {
                    bag_guard
                        .set(BAG_LIFECYCLE, lifecycle)
                        .map_js(&ctx, &last_host_error)?;
                }
                cmd_guard.keep();
                Ok((has_e, has_t, has_d))
            })?;

        let backend = Self {
            context,
            runtime,
            has_on_tick,
            has_on_disable,
            interrupted,
            last_host_error,
            bridge: Arc::clone(bridge),
        };
        if has_enable {
            let guard = budget.arm(definition.limits.budget_ms);
            let cmd_guard = bridge.begin_callback();
            backend.call_lifecycle("onEnable", (), &guard)?;
            cmd_guard.keep();
        }
        Ok(backend)
    }

    pub(crate) fn call_tick(&self, dt: f64, guard: &BudgetGuard<'_>) -> Result<(), ScriptError> {
        if !self.has_on_tick {
            return Ok(());
        }
        self.call_lifecycle("onTick", (dt,), guard)
    }

    pub(crate) fn call_disable(&self, guard: &BudgetGuard<'_>) -> Result<(), ScriptError> {
        if !self.has_on_disable {
            return Ok(());
        }
        self.call_lifecycle("onDisable", (), guard)
    }

    pub(crate) fn call_delayed(
        &self,
        call_id: &str,
        guard: &BudgetGuard<'_>,
    ) -> Result<bool, ScriptError> {
        self.interrupted.store(false, Ordering::Release);
        *self.last_host_error.lock() = None;
        self.context.with(|ctx| {
            let Some(bag) = ctx.userdata::<Object>() else {
                return Err(ScriptError::RuntimeClosed(
                    "JS runtime userdata already released".into(),
                ));
            };
            let delayed: Object = bag
                .get(BAG_DELAYED_CALLS)
                .map_js(&ctx, &self.last_host_error)?;
            drop(bag);
            if delayed
                .contains_key(call_id)
                .map_js(&ctx, &self.last_host_error)?
            {
                let val: Value = delayed.get(call_id).map_js(&ctx, &self.last_host_error)?;
                delayed
                    .remove(call_id)
                    .map_js(&ctx, &self.last_host_error)?;
                if let Some(func) = val.into_function() {
                    return match func.call::<_, Value>(()) {
                        Ok(_) => {
                            *self.last_host_error.lock() = None;
                            Ok(true)
                        }
                        Err(err) => Err(finish_js_error(
                            &ctx,
                            err,
                            guard,
                            &self.interrupted,
                            &self.last_host_error,
                        )),
                    };
                }
            }
            if let Some(func) = get_lifecycle_fn(&ctx, "onDelayedCall", &self.last_host_error)? {
                return match func.call::<_, Value>((call_id,)) {
                    Ok(_) => {
                        *self.last_host_error.lock() = None;
                        Ok(true)
                    }
                    Err(err) => Err(finish_js_error(
                        &ctx,
                        err,
                        guard,
                        &self.interrupted,
                        &self.last_host_error,
                    )),
                };
            }
            Ok(false)
        })
    }

    pub(crate) fn call_native_hook(
        &self,
        callback_id: &str,
        guard: &BudgetGuard<'_>,
    ) -> Result<(), ScriptError> {
        self.interrupted.store(false, Ordering::Release);
        *self.last_host_error.lock() = None;
        self.context.with(|ctx| -> Result<(), ScriptError> {
            let Some(func) = super::native_hooks_js::hook_handler_function(
                &ctx,
                callback_id,
                &self.last_host_error,
            )?
            else {
                return Err(ScriptError::InvocationFailed(format!(
                    "native hook callback '{callback_id}' is missing"
                )));
            };
            let values = super::native_hooks_js::build_hook_call_args(
                &ctx,
                &self.bridge,
                &self.last_host_error,
            )?;
            let mut call_args = rquickjs::function::Args::new(ctx.clone(), values.len());
            if let Err(err) = call_args.push_args(values) {
                return Err(finish_js_error(
                    &ctx,
                    err,
                    guard,
                    &self.interrupted,
                    &self.last_host_error,
                ));
            }
            match func.call_arg::<Value>(call_args) {
                Ok(ret) => {
                    *self.last_host_error.lock() = None;
                    super::native_hooks_js::apply_hook_return(&ctx, ret, &self.last_host_error)
                }
                Err(err) => Err(finish_js_error(
                    &ctx,
                    err,
                    guard,
                    &self.interrupted,
                    &self.last_host_error,
                )),
            }
        })
    }

    pub(crate) fn call_interface_method(
        &self,
        interface_name: &str,
        method: &str,
        args: Vec<HookValue>,
        guard: &BudgetGuard<'_>,
    ) -> Result<HookValue, ScriptError> {
        self.interrupted.store(false, Ordering::Release);
        *self.last_host_error.lock() = None;
        self.context.with(|ctx| {
            let Some(bag) = ctx.userdata::<Object>() else {
                return Err(ScriptError::RuntimeClosed(
                    "JS runtime userdata already released".into(),
                ));
            };
            let ifaces: Object = bag
                .get(super::js_cross_mod::BAG_INTERFACE_HANDLERS)
                .map_js(&ctx, &self.last_host_error)?;
            drop(bag);
            let iface: Object = ifaces
                .get(interface_name)
                .map_js(&ctx, &self.last_host_error)?;
            let func_val: Value = iface.get(method).map_js(&ctx, &self.last_host_error)?;
            let func = func_val.into_function().ok_or_else(|| {
                ScriptError::InvocationFailed(format!(
                    "interface '{interface_name}.{method}' is not a function"
                ))
            })?;
            let mut js_args = Vec::with_capacity(args.len());
            for arg in args {
                js_args.push(
                    super::js_cross_mod::hook_to_js_value(
                        &ctx,
                        arg,
                        &self.bridge,
                        &self.last_host_error,
                    )
                    .map_js(&ctx, &self.last_host_error)?,
                );
            }
            let mut call_args = rquickjs::function::Args::new(ctx.clone(), js_args.len());
            call_args
                .push_args(js_args)
                .map_js(&ctx, &self.last_host_error)?;
            match func.call_arg::<Value>(call_args) {
                Ok(ret) => {
                    *self.last_host_error.lock() = None;
                    super::js_cross_mod::js_to_hook_value(&ctx, ret, &self.last_host_error)
                        .map_js(&ctx, &self.last_host_error)
                }
                Err(err) => Err(finish_js_error(
                    &ctx,
                    err,
                    guard,
                    &self.interrupted,
                    &self.last_host_error,
                )),
            }
        })
    }

    pub(crate) fn call_event_handler(
        &self,
        callback_id: &str,
        payload: HookValue,
        guard: &BudgetGuard<'_>,
        collect_return: bool,
    ) -> Result<Option<HookValue>, ScriptError> {
        self.interrupted.store(false, Ordering::Release);
        *self.last_host_error.lock() = None;
        self.context.with(|ctx| {
            let Some(bag) = ctx.userdata::<Object>() else {
                return Err(ScriptError::RuntimeClosed(
                    "JS runtime userdata already released".into(),
                ));
            };
            let handlers: Object = bag
                .get(super::js_cross_mod::BAG_EVENT_HANDLERS)
                .map_js(&ctx, &self.last_host_error)?;
            drop(bag);
            if !handlers
                .contains_key(callback_id)
                .map_js(&ctx, &self.last_host_error)?
            {
                return Ok(None);
            }
            let func_val: Value = handlers
                .get(callback_id)
                .map_js(&ctx, &self.last_host_error)?;
            let Some(func) = func_val.into_function() else {
                return Ok(None);
            };
            let js_payload = super::js_cross_mod::hook_to_js_value(
                &ctx,
                payload,
                &self.bridge,
                &self.last_host_error,
            )
            .map_js(&ctx, &self.last_host_error)?;
            match func.call::<_, Value>((js_payload,)) {
                Ok(ret) => {
                    *self.last_host_error.lock() = None;
                    if !collect_return || ret.is_undefined() || ret.is_null() {
                        Ok(None)
                    } else {
                        super::js_cross_mod::js_to_hook_value(&ctx, ret, &self.last_host_error)
                            .map(Some)
                            .map_js(&ctx, &self.last_host_error)
                    }
                }
                Err(err) => Err(finish_js_error(
                    &ctx,
                    err,
                    guard,
                    &self.interrupted,
                    &self.last_host_error,
                )),
            }
        })
    }

    fn call_lifecycle<'js, A>(
        &self,
        name: &str,
        args: A,
        guard: &BudgetGuard<'_>,
    ) -> Result<(), ScriptError>
    where
        A: for<'a> rquickjs::function::IntoArgs<'a>,
    {
        self.interrupted.store(false, Ordering::Release);
        *self.last_host_error.lock() = None;
        self.context.with(|ctx| {
            let func = get_lifecycle_fn(&ctx, name, &self.last_host_error)?
                .ok_or_else(|| ScriptError::InvocationFailed(format!("missing '{name}' export")))?;
            match func.call::<_, Value>(args) {
                Ok(_) => {
                    *self.last_host_error.lock() = None;
                    Ok(())
                }
                Err(err) => Err(finish_js_error(
                    &ctx,
                    err,
                    guard,
                    &self.interrupted,
                    &self.last_host_error,
                )),
            }
        })
    }

    pub(crate) fn release_userdata(&self) {
        self.context.with(|ctx| {
            let _ = ctx.remove_userdata::<Object>();
        });
        self.runtime.run_gc();
    }

    pub(crate) fn memory_bytes(&self) -> usize {
        self.runtime.memory_usage().malloc_size.max(0) as usize
    }
}

impl Drop for JsBackend {
    fn drop(&mut self) {
        self.release_userdata();
    }
}

fn install_environment<'js>(
    ctx: &Ctx<'js>,
    bridge: &Arc<HostBridge>,
    last_err: &LastHostError,
) -> Result<(), ScriptError> {
    let globals = ctx.globals();
    let simoder = Object::new(ctx.clone()).map_js(ctx, last_err)?;
    let assets = Object::new(ctx.clone()).map_js(ctx, last_err)?;
    let images = bridge.assets.clone();
    assets
        .prop(
            "image",
            Function::new(ctx.clone(), move |path: String| {
                images.images.get(&path).cloned()
            })
            .map_js(ctx, last_err)?,
        )
        .map_js(ctx, last_err)?;
    let docs = bridge.assets.clone();
    assets
        .prop(
            "toon",
            Function::new(ctx.clone(), move |ctx: Ctx<'js>, path: String| {
                match docs.documents.get(&path) {
                    Some(json) => ctx.json_parse(json.as_bytes()),
                    None => Ok(Value::new_null(ctx)),
                }
            })
            .map_js(ctx, last_err)?,
        )
        .map_js(ctx, last_err)?;
    freeze_js_object(ctx, &assets, last_err)?;
    simoder.prop("assets", assets).map_js(ctx, last_err)?;
    simoder
        .prop("apiVersion", SCRIPT_API_VERSION)
        .map_js(ctx, last_err)?;
    simoder
        .prop("modId", bridge.identity.mod_id.as_str())
        .map_js(ctx, last_err)?;

    let log_b = Arc::clone(bridge);
    let log_e = Arc::clone(last_err);
    let log_fn = Function::new(ctx.clone(), move |ctx: Ctx<'_>, msg: String| {
        log_b
            .log_message(&msg)
            .map_err(|e| throw_host_error(&ctx, e, &log_e))
    })
    .map_js(ctx, last_err)?;
    simoder.prop("log", log_fn.clone()).map_js(ctx, last_err)?;
    globals.set("print", log_fn.clone()).map_js(ctx, last_err)?;

    let console = Object::new(ctx.clone()).map_js(ctx, last_err)?;
    console.prop("log", log_fn).map_js(ctx, last_err)?;
    freeze_js_object(ctx, &console, last_err)?;
    globals.set("console", console).map_js(ctx, last_err)?;

    let time_b = Arc::clone(bridge);
    simoder
        .prop(
            "time",
            Function::new(ctx.clone(), move || time_b.elapsed_seconds()).map_js(ctx, last_err)?,
        )
        .map_js(ctx, last_err)?;

    let cap_b = Arc::clone(bridge);
    simoder
        .prop(
            "hasCapability",
            Function::new(ctx.clone(), move |name: String| cap_b.has_capability(&name))
                .map_js(ctx, last_err)?,
        )
        .map_js(ctx, last_err)?;

    let delayed_calls = Object::new(ctx.clone()).map_js(ctx, last_err)?;
    install_delayed_calls(ctx, &delayed_calls, bridge, last_err)?;
    freeze_js_object(ctx, &delayed_calls, last_err)?;
    simoder
        .prop("delayedCalls", delayed_calls)
        .map_js(ctx, last_err)?;

    super::js_cross_mod::install_cross_mod_apis(ctx, &simoder, bridge, last_err)?;
    super::native_hooks_js::install_native_hooks_api(ctx, &simoder, bridge, last_err)?;

    if !bridge.bootstrap_base {
        let symbols = super::symbols::build_js_symbols_object(ctx, last_err)?;
        simoder.prop("symbols", symbols).map_js(ctx, last_err)?;
        let props = Object::new(ctx.clone()).map_js(ctx, last_err)?;
        install_props(ctx, &props, bridge, last_err)?;
        freeze_js_object(ctx, &props, last_err)?;
        simoder.prop("props", props).map_js(ctx, last_err)?;
        super::settings::install_js_settings(ctx, &simoder, bridge, last_err)?;
        super::api_extensions::install_js_api_extensions(ctx, &simoder, bridge, last_err)?;
    }

    freeze_js_object(ctx, &simoder, last_err)?;
    globals.prop("simoder", simoder).map_js(ctx, last_err)
}

fn install_delayed_calls<'js>(
    ctx: &Ctx<'js>,
    delayed_calls: &Object<'js>,
    bridge: &Arc<HostBridge>,
    last_err: &LastHostError,
) -> Result<(), ScriptError> {
    let add_b = Arc::clone(bridge);
    let add_e = Arc::clone(last_err);
    delayed_calls
        .prop(
            "add",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>,
                      id: String,
                      delay_seconds: f64,
                      callback: Value<'js>,
                      options: rquickjs::function::Opt<Object<'js>>|
                      -> rquickjs::Result<()> {
                    if !callback.is_function() {
                        return Err(throw_host_error(
                            &ctx,
                            ScriptError::DelayedCallError(
                                "delayedCalls.add callback must be a function".into(),
                            ),
                            &add_e,
                        ));
                    }
                    let mut clock = DelayClock::Real;
                    let mut on_no_city = DelayedCallPolicyOnNoCity::Pause;
                    if let Some(opts) = options.0 {
                        if let Ok(raw_clock) = opts.get::<_, Option<String>>("clock")
                            && let Some(raw) = raw_clock
                        {
                            clock = raw.parse::<DelayClock>().map_err(|_| {
                                throw_host_error(
                                    &ctx,
                                    ScriptError::DelayedCallError(format!(
                                        "unknown delayed call clock '{raw}'"
                                    )),
                                    &add_e,
                                )
                            })?;
                        }
                        if let Ok(raw_policy) = opts.get::<_, Option<String>>("onNoCity")
                            && let Some(raw) = raw_policy
                        {
                            on_no_city =
                                raw.parse::<DelayedCallPolicyOnNoCity>().map_err(|_| {
                                    throw_host_error(
                                        &ctx,
                                        ScriptError::DelayedCallError(format!(
                                            "unknown onNoCity policy '{raw}'"
                                        )),
                                        &add_e,
                                    )
                                })?;
                        }
                    }
                    add_b
                        .queue_delayed_call(
                            id.clone(),
                            delay_seconds,
                            clock,
                            on_no_city,
                            HookValue::nil(),
                        )
                        .map_err(|e| throw_host_error(&ctx, e, &add_e))?;
                    let Some(bag) = ctx.userdata::<Object>() else {
                        return Err(throw_host_error(
                            &ctx,
                            ScriptError::RuntimeClosed(
                                "JS runtime userdata already released".into(),
                            ),
                            &add_e,
                        ));
                    };
                    let map: Object = bag.get(BAG_DELAYED_CALLS)?;
                    map.set(id, callback)?;
                    Ok(())
                },
            )
            .map_js(ctx, last_err)?,
        )
        .map_js(ctx, last_err)?;

    let rem_b = Arc::clone(bridge);
    let rem_e = Arc::clone(last_err);
    delayed_calls
        .prop(
            "remove",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, id: String| -> rquickjs::Result<()> {
                    rem_b
                        .queue_cancel_delayed_call(id.clone())
                        .map_err(|e| throw_host_error(&ctx, e, &rem_e))?;
                    if let Some(bag) = ctx.userdata::<Object>()
                        && let Ok(map) = bag.get::<_, Object>(BAG_DELAYED_CALLS)
                    {
                        let _ = map.remove(id);
                    }
                    Ok(())
                },
            )
            .map_js(ctx, last_err)?,
        )
        .map_js(ctx, last_err)
}

fn install_props<'js>(
    ctx: &Ctx<'js>,
    props: &Object<'js>,
    bridge: &Arc<HostBridge>,
    last_err: &LastHostError,
) -> Result<(), ScriptError> {
    let get_b = Arc::clone(bridge);
    let get_e = Arc::clone(last_err);
    props
        .prop(
            "get",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>,
                      res: String,
                      prop: Value<'js>,
                      opts: Opt<Value<'js>>|
                      -> rquickjs::Result<Value<'js>> {
                    let opts_json =
                        js_opt_to_json(opts).map_err(|e| throw_host_error(&ctx, e, &get_e))?;
                    let key = parse_prop_key(&ctx, prop, &get_e)?;
                    let result = prop_codec::bridge_get(&get_b, &res, key, opts_json.as_ref())
                        .map_err(|e| throw_host_error(&ctx, e, &get_e))?;
                    js_result_to_value(&ctx, result, &get_e)
                },
            )
            .map_js(ctx, last_err)?,
        )
        .map_js(ctx, last_err)?;

    let set_b = Arc::clone(bridge);
    let set_e = Arc::clone(last_err);
    props
        .prop(
            "set",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>,
                      res: String,
                      prop: Value<'js>,
                      value: Value<'js>,
                      opts: Opt<Value<'js>>|
                      -> rquickjs::Result<()> {
                    let key = parse_prop_key(&ctx, prop, &set_e)?;
                    let value_json = prop_codec::js_value_to_json(&value)
                        .map_err(|e| throw_host_error(&ctx, e, &set_e))?;
                    let opts_json =
                        js_opt_to_json(opts).map_err(|e| throw_host_error(&ctx, e, &set_e))?;
                    prop_codec::bridge_set(&set_b, &res, key, &value_json, opts_json.as_ref())
                        .map_err(|e| throw_host_error(&ctx, e, &set_e))
                },
            )
            .map_js(ctx, last_err)?,
        )
        .map_js(ctx, last_err)?;

    let clr_b = Arc::clone(bridge);
    let clr_e = Arc::clone(last_err);
    props
        .prop(
            "clear",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>,
                      res: String,
                      prop: Value<'js>,
                      opts: Opt<Value<'js>>|
                      -> rquickjs::Result<()> {
                    let key = parse_prop_key(&ctx, prop, &clr_e)?;
                    let opts_json =
                        js_opt_to_json(opts).map_err(|e| throw_host_error(&ctx, e, &clr_e))?;
                    prop_codec::bridge_clear(&clr_b, &res, key, opts_json.as_ref())
                        .map_err(|e| throw_host_error(&ctx, e, &clr_e))
                },
            )
            .map_js(ctx, last_err)?,
        )
        .map_js(ctx, last_err)?;

    let apply_b = Arc::clone(bridge);
    let apply_e = Arc::clone(last_err);
    props
        .prop(
            "apply",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, batch: Value<'js>| -> rquickjs::Result<()> {
                    let batch_json = prop_codec::js_value_to_json(&batch)
                        .map_err(|e| throw_host_error(&ctx, e, &apply_e))?;
                    prop_codec::bridge_apply(&apply_b, &batch_json)
                        .map_err(|e| throw_host_error(&ctx, e, &apply_e))
                },
            )
            .map_js(ctx, last_err)?,
        )
        .map_js(ctx, last_err)?;

    let inspect_b = Arc::clone(bridge);
    let inspect_e = Arc::clone(last_err);
    props
        .prop(
            "inspect",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, res: String| -> rquickjs::Result<Value<'js>> {
                    let result = prop_codec::bridge_inspect(&inspect_b, &res)
                        .map_err(|e| throw_host_error(&ctx, e, &inspect_e))?;
                    js_result_to_value(&ctx, result, &inspect_e)
                },
            )
            .map_js(ctx, last_err)?,
        )
        .map_js(ctx, last_err)?;

    let instances_b = Arc::clone(bridge);
    let instances_e = Arc::clone(last_err);
    props
        .prop(
            "instances",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>| -> rquickjs::Result<Value<'js>> {
                    let json = prop_codec::bridge_instances(&instances_b)
                        .map_err(|e| throw_host_error(&ctx, e, &instances_e))?;
                    let value = prop_codec::json_to_js_value(&ctx, &json)
                        .map_err(|e| throw_host_error(&ctx, e, &instances_e))?;
                    freeze_js_value_deep(&ctx, &value, &instances_e)
                        .map_err(|e| throw_host_error(&ctx, e, &instances_e))?;
                    Ok(value)
                },
            )
            .map_js(ctx, last_err)?,
        )
        .map_js(ctx, last_err)?;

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
        let get_b = Arc::clone(bridge);
        let get_e = Arc::clone(last_err);
        props
            .prop(
                name,
                Function::new(
                    ctx.clone(),
                    move |ctx: Ctx<'js>,
                          res: String,
                          prop: Value<'js>,
                          opts: Opt<Value<'js>>|
                          -> rquickjs::Result<Value<'js>> {
                        let opts_json =
                            js_opt_to_json(opts).map_err(|e| throw_host_error(&ctx, e, &get_e))?;
                        let key = parse_prop_key(&ctx, prop, &get_e)?;
                        let result = prop_codec::bridge_get_typed(
                            &get_b,
                            &res,
                            key,
                            opts_json.as_ref(),
                            kind,
                        )
                        .map_err(|e| throw_host_error(&ctx, e, &get_e))?;
                        js_result_to_value(&ctx, result, &get_e)
                    },
                )
                .map_js(ctx, last_err)?,
            )
            .map_js(ctx, last_err)?;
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
        let set_b = Arc::clone(bridge);
        let set_e = Arc::clone(last_err);
        props
            .prop(
                name,
                Function::new(
                    ctx.clone(),
                    move |ctx: Ctx<'js>,
                          res: String,
                          prop: Value<'js>,
                          value: Value<'js>,
                          opts: Opt<Value<'js>>|
                          -> rquickjs::Result<()> {
                        let key = parse_prop_key(&ctx, prop, &set_e)?;
                        let value_json = prop_codec::js_value_to_json(&value)
                            .map_err(|e| throw_host_error(&ctx, e, &set_e))?;
                        let opts_json =
                            js_opt_to_json(opts).map_err(|e| throw_host_error(&ctx, e, &set_e))?;
                        prop_codec::bridge_set_typed(
                            &set_b,
                            &res,
                            key,
                            &value_json,
                            opts_json.as_ref(),
                            kind,
                        )
                        .map_err(|e| throw_host_error(&ctx, e, &set_e))
                    },
                )
                .map_js(ctx, last_err)?,
            )
            .map_js(ctx, last_err)?;
    }

    let clear_float_b = Arc::clone(bridge);
    let clear_float_e = Arc::clone(last_err);
    props
        .prop(
            "clearFloat",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>,
                      res: String,
                      prop: Value<'js>,
                      opts: Opt<Value<'js>>|
                      -> rquickjs::Result<()> {
                    let key = parse_prop_key(&ctx, prop, &clear_float_e)?;
                    let opts_json = js_opt_to_json(opts)
                        .map_err(|e| throw_host_error(&ctx, e, &clear_float_e))?;
                    prop_codec::bridge_clear(&clear_float_b, &res, key, opts_json.as_ref())
                        .map_err(|e| throw_host_error(&ctx, e, &clear_float_e))
                },
            )
            .map_js(ctx, last_err)?,
        )
        .map_js(ctx, last_err)
}

/// Convert optional JavaScript options argument into optional JSON options.
fn js_opt_to_json(opts: Opt<Value<'_>>) -> Result<Option<JsonValue>, ScriptError> {
    let Some(value) = opts.0 else {
        return Ok(None);
    };
    let json = prop_codec::js_value_to_json(&value)?;
    if json.is_null() {
        Ok(None)
    } else {
        Ok(Some(json))
    }
}

/// Convert an optional JSON result into a JavaScript value (`None` maps to `null`).
fn js_result_to_value<'js>(
    ctx: &Ctx<'js>,
    result: Option<JsonValue>,
    last_err: &LastHostError,
) -> rquickjs::Result<Value<'js>> {
    let value = match result {
        Some(json) => prop_codec::json_to_js_value(ctx, &json)
            .map_err(|err| throw_host_error(ctx, err, last_err))?,
        None => Value::new_null(ctx.clone()),
    };
    if value.is_object()
        && let Ok(ctor) = ctx.globals().get::<_, Object>("Object")
        && let Ok(freeze) = ctor.get::<_, Function>("freeze")
    {
        let _: Value = freeze.call((value.clone(),))?;
    }
    Ok(value)
}

/// Recursively freeze every object/array value so returned building snapshots are immutable copies.
pub(super) fn freeze_js_value_deep<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    last_err: &LastHostError,
) -> Result<(), ScriptError> {
    if value.is_array() {
        let array = value
            .as_array()
            .ok_or_else(|| ScriptError::InvocationFailed("invalid JavaScript array".into()))?;
        for index in 0..array.len() {
            let item: Value<'js> = array.get(index).map_js(ctx, last_err)?;
            freeze_js_value_deep(ctx, &item, last_err)?;
        }
    } else if let Some(object) = value.as_object() {
        for entry in object.props::<String, Value<'js>>() {
            let (_, item) = entry.map_js(ctx, last_err)?;
            freeze_js_value_deep(ctx, &item, last_err)?;
        }
    }
    if value.is_object() || value.is_array() {
        let obj_ctor: Object = ctx.globals().get("Object").map_js(ctx, last_err)?;
        let freeze_fn: Function = obj_ctor.get("freeze").map_js(ctx, last_err)?;
        let _: Value = freeze_fn.call((value.clone(),)).map_js(ctx, last_err)?;
    }
    Ok(())
}

fn build_require<'js>(
    ctx: &Ctx<'js>,
    bridge: Arc<HostBridge>,
    caller_path: String,
    last_err: LastHostError,
) -> Result<Function<'js>, ScriptError> {
    let err_slot = Arc::clone(&last_err);
    Function::new(
        ctx.clone(),
        move |ctx: Ctx<'js>, requested: String| -> rquickjs::Result<Value<'js>> {
            let resolved = bridge
                .resolve_module_path(&caller_path, &requested, &["js", "mjs", "cjs"], ".js")
                .map_err(|e| throw_host_error(&ctx, e, &err_slot))?;
            let cache_obj: Option<Object<'js>> = ctx
                .userdata::<Object>()
                .and_then(|bag| bag.get(BAG_CACHE).ok());
            if let Some(cache) = &cache_obj
                && cache.contains_key(resolved.as_str())?
            {
                return cache.get(resolved.as_str());
            }

            let _cycle = bridge
                .begin_module_load(&resolved)
                .map_err(|e| throw_host_error(&ctx, e, &err_slot))?;
            let code = bridge.modules.get(&resolved).cloned().ok_or_else(|| {
                throw_host_error(
                    &ctx,
                    ScriptError::ModuleError(format!("JS module '{resolved}' missing")),
                    &err_slot,
                )
            })?;

            let child_req = build_require(
                &ctx,
                Arc::clone(&bridge),
                resolved.clone(),
                Arc::clone(&err_slot),
            )
            .map_err(|e| throw_host_error(&ctx, e, &err_slot))?;
            let exports = eval_commonjs_module(&ctx, &resolved, &code, child_req)?;
            if let Some(cache) = cache_obj {
                cache.set(resolved.as_str(), exports.clone())?;
            }
            Ok(exports)
        },
    )
    .map_js(ctx, &last_err)
}

fn eval_commonjs_module<'js>(
    ctx: &Ctx<'js>,
    path: &str,
    source: &str,
    require_fn: Function<'js>,
) -> rquickjs::Result<Value<'js>> {
    let exports_obj = Object::new(ctx.clone())?;
    let module_obj = Object::new(ctx.clone())?;
    module_obj.set("exports", exports_obj.clone())?;
    let fn_ctor: Constructor = ctx.globals().get("Function")?;
    let body = format!("'use strict';\n{source}\n//# sourceURL={path}\n");
    let module_fn: Function = fn_ctor.construct(("exports", "require", "module", body))?;
    let _: Value = module_fn.call((exports_obj, require_fn, module_obj.clone()))?;
    module_obj.get("exports")
}

fn has_js_fn<'js>(
    ctx: &Ctx<'js>,
    lifecycle: &Object<'js>,
    name: &str,
    last_err: &LastHostError,
) -> Result<bool, ScriptError> {
    let val: Value = lifecycle.get(name).map_js(ctx, last_err)?;
    if val.is_undefined() || val.is_null() {
        return Ok(false);
    }
    if !val.is_function() {
        return Err(ScriptError::InvocationFailed(format!(
            "JS lifecycle export '{name}' must be a function when provided"
        )));
    }
    Ok(true)
}

fn get_lifecycle_fn<'js>(
    ctx: &Ctx<'js>,
    name: &str,
    last_err: &LastHostError,
) -> Result<Option<Function<'js>>, ScriptError> {
    let Some(bag) = ctx.userdata::<Object>() else {
        return Err(ScriptError::RuntimeClosed(
            "JS runtime userdata already released".into(),
        ));
    };
    let lifecycle: Object = bag.get(BAG_LIFECYCLE).map_js(ctx, last_err)?;
    drop(bag);
    let val: Value = lifecycle.get(name).map_js(ctx, last_err)?;
    if val.is_undefined() || val.is_null() {
        return Ok(None);
    }
    val.into_function().map(Some).ok_or_else(|| {
        ScriptError::InvocationFailed(format!("JS export '{name}' is not a function"))
    })
}

pub(super) fn freeze_js_object<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    last_err: &LastHostError,
) -> Result<(), ScriptError> {
    let obj_ctor: Object = ctx.globals().get("Object").map_js(ctx, last_err)?;
    let freeze_fn: Function = obj_ctor.get("freeze").map_js(ctx, last_err)?;
    let _: Value = freeze_fn.call((obj.clone(),)).map_js(ctx, last_err)?;
    Ok(())
}

fn parse_prop_key<'js>(
    ctx: &Ctx<'js>,
    prop: Value<'js>,
    last_err: &LastHostError,
) -> rquickjs::Result<PropertyKey> {
    if let Some(num) = prop.as_number() {
        return validate_u32_number(num)
            .map(PropertyKey::Numeric)
            .map_err(|e| throw_host_error(ctx, e, last_err));
    }
    if let Some(text) = prop.as_string().and_then(|s| s.to_string().ok()) {
        return Ok(PropertyKey::Text(text));
    }
    Err(throw_host_error(
        ctx,
        ScriptError::PropApiError(
            "Property argument must be numeric uint32 or string alias/hex".into(),
        ),
        last_err,
    ))
}

pub(super) fn throw_host_error<'js>(
    ctx: &Ctx<'js>,
    err: ScriptError,
    last_err: &LastHostError,
) -> rquickjs::Error {
    let msg = err.to_string();
    *last_err.lock() = Some((msg.clone(), err));
    Exception::throw_message(ctx, &msg)
}

pub(super) fn finish_js_error(
    ctx: &Ctx<'_>,
    err: rquickjs::Error,
    guard: &BudgetGuard<'_>,
    interrupted: &AtomicBool,
    last_err: &LastHostError,
) -> ScriptError {
    let timeout = guard.into_timeout_error();
    if interrupted.swap(false, Ordering::AcqRel)
        && let Some(budget_err) = timeout
    {
        if ctx.has_exception() {
            let _ = ctx.catch();
        }
        *last_err.lock() = None;
        return budget_err;
    }
    map_ctx_error(ctx, err, timeout, last_err)
}

fn map_ctx_error(
    ctx: &Ctx<'_>,
    err: rquickjs::Error,
    timeout: Option<ScriptError>,
    last_err: &LastHostError,
) -> ScriptError {
    if let Some(budget_err) = timeout {
        if ctx.has_exception() {
            let _ = ctx.catch();
        }
        *last_err.lock() = None;
        return budget_err;
    }
    let pending = (matches!(err, rquickjs::Error::Exception) || ctx.has_exception()).then(|| {
        let caught = ctx.catch();
        if let Some(exc) = caught.as_exception() {
            exc.to_string()
        } else if let Some(s) = caught.as_string().and_then(|s| s.to_string().ok()) {
            s
        } else {
            format!("{caught:?}")
        }
    });

    if matches!(err, rquickjs::Error::Allocation)
        || pending
            .as_deref()
            .is_some_and(|m| m.to_ascii_lowercase().contains("out of memory"))
    {
        *last_err.lock() = None;
        return ScriptError::MemoryLimitExceeded(
            pending.unwrap_or_else(|| "QuickJS heap allocation limit exceeded".into()),
        );
    }

    if let Some((msg, host_err)) = last_err.lock().take()
        && pending.as_deref().is_some_and(|p| p.contains(&msg))
    {
        return host_err;
    }
    if pending
        .as_deref()
        .is_some_and(|m| m.to_ascii_lowercase().contains("interrupted"))
    {
        return ScriptError::BudgetExceeded {
            budget_ms: 0,
            elapsed_us: 0,
        };
    }

    ScriptError::InvocationFailed(pending.unwrap_or_else(|| err.to_string()))
}
