//! Host-built api.renderer and api.uiActions bindings for standalone script VMs.
//!
//! Base-hosted Luau mods receive these tables from simoder-d3d9; standalone Luau and
//! JavaScript/TypeScript VMs receive the same frozen tables here, backed by the scheduler-bound
//! RendererHost and UiActionsHost. Renderer calls are owner-bound and gated by the
//! renderer.shader capability; UI action requests are owner-bound and keyed by the VM generation.
#![forbid(unsafe_code)]

use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::{Value, json};

use crate::ScriptError;
use crate::types::{ModIdentity, ScriptRuntimeState};
use crate::vm::HostBridge;

/// Frozen renderer API version exposed as api.renderer.version.
const RENDERER_API_VERSION: i64 = 1;
/// Frozen UI action API version exposed as api.uiActions.version.
const UI_ACTIONS_API_VERSION: i64 = 1;
/// Maximum accepted UI action identifier bytes.
pub const MAX_UI_ACTION_ID_BYTES: usize = 64;

/// Host backend for the standalone api.renderer capability.
pub trait RendererHost: Send + Sync {
    /// Whether the manifest of mod_id declares renderer.shader.
    fn has_renderer_capability(&self, mod_id: &str) -> bool;
    /// Execute one renderer API request for identity.
    fn renderer_request(
        &self,
        identity: &ModIdentity,
        method: &str,
        args: &Value,
    ) -> Result<Value, String>;
}

/// Host backend for standalone api.uiActions requests.
pub trait UiActionsHost: Send + Sync {
    /// Record or withdraw one generic UI action for the VM owner identity.
    fn set_ui_action(
        &self,
        identity: &ModIdentity,
        action_id: &str,
        enabled: bool,
    ) -> Result<(), ScriptError>;
    /// Return the effective aggregate state of action_id across active owners.
    fn get_ui_action(&self, action_id: &str) -> bool;
    /// Revoke every UI action owned by identity (staged discard, replacement or disable).
    fn revoke_ui_actions(&self, identity: &ModIdentity);
}

/// Validate a generic UI action identifier shape (`[A-Za-z0-9_.:-]{1,64}`).
pub fn valid_ui_action_id(action_id: &str) -> bool {
    !action_id.is_empty()
        && action_id.len() <= MAX_UI_ACTION_ID_BYTES
        && action_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b':' | b'-'))
}

impl HostBridge {
    /// Bind the renderer host to this VM (set before VM spawn).
    pub fn set_renderer_host(&self, host: Option<Arc<dyn RendererHost>>) {
        *self.renderer_host.lock() = host;
    }

    /// Bind the UI actions host to this VM (set before VM spawn).
    pub fn set_ui_actions_host(&self, host: Option<Arc<dyn UiActionsHost>>) {
        *self.ui_actions_host.lock() = host;
    }

    /// Whether this VM is in the committed/running lifecycle state.
    fn is_running(&self) -> bool {
        self.mutable.lock().runtime_state == ScriptRuntimeState::Running
    }

    /// Execute one owner-bound renderer request for this VM.
    pub fn renderer_request(&self, method: &str, args: &Value) -> Result<Value, ScriptError> {
        let host = self.renderer_host.lock().clone().ok_or_else(|| {
            ScriptError::InvocationFailed("renderer host is unavailable in this VM".into())
        })?;
        if !self.has_capability("renderer.shader") {
            return Err(ScriptError::PermissionDenied(format!(
                "mod '{}' does not declare the 'renderer.shader' capability in its manifest",
                self.identity.mod_id
            )));
        }
        host.renderer_request(&self.identity, method, args)
            .map_err(ScriptError::InvocationFailed)
    }

    /// Record or withdraw one generic UI action for this VM generation.
    pub fn ui_action_set(&self, action_id: &str, enabled: bool) -> Result<(), ScriptError> {
        if !valid_ui_action_id(action_id) {
            return Err(ScriptError::InvalidConfig(format!(
                "invalid UI action id '{}': expected 1..={} characters from [A-Za-z0-9_.:-]",
                action_id, MAX_UI_ACTION_ID_BYTES
            )));
        }
        if self.is_running() {
            let host = self.ui_actions_host.lock().clone().ok_or_else(|| {
                ScriptError::InvocationFailed("UI actions host is unavailable in this VM".into())
            })?;
            host.set_ui_action(&self.identity, action_id, enabled)?;
        } else {
            let mut pending = self.pending_ui_actions.lock();
            if enabled {
                pending.insert(action_id.to_owned());
            } else {
                pending.remove(action_id);
            }
        }
        Ok(())
    }

    /// Read the aggregate state of a generic UI action.
    pub fn ui_action_get(&self, action_id: &str) -> bool {
        self.ui_actions_host
            .lock()
            .as_ref()
            .is_some_and(|host| host.get_ui_action(action_id))
    }

    /// Flush staged UI action requests to the owner-bound host (called on commit).
    pub(crate) fn flush_pending_ui_actions(&self) -> Result<(), ScriptError> {
        let pending: BTreeSet<String> = {
            let mut guard = self.pending_ui_actions.lock();
            std::mem::take(&mut *guard)
        };
        if pending.is_empty() {
            return Ok(());
        }
        let host = self.ui_actions_host.lock().clone().ok_or_else(|| {
            ScriptError::InvocationFailed("UI actions host is unavailable in this VM".into())
        })?;
        for action_id in pending {
            host.set_ui_action(&self.identity, &action_id, true)?;
        }
        Ok(())
    }
}

/// Convert a JSON value into a Luau `(value, nil)` success pair.
fn lua_ok(lua: &mlua::Lua, value: &Value) -> mlua::Result<(mlua::Value, mlua::Value)> {
    Ok((
        crate::vm::cross_vm::json_to_lua_value(lua, value)?,
        mlua::Value::Nil,
    ))
}

/// Build a Luau `(nil, reason)` failure pair.
fn lua_fail(lua: &mlua::Lua, reason: impl AsRef<str>) -> mlua::Result<(mlua::Value, mlua::Value)> {
    Ok((
        mlua::Value::Nil,
        mlua::Value::String(lua.create_string(reason.as_ref())?),
    ))
}

/// Build the Luau renderer table bound to bridge.
fn build_luau_renderer(
    lua: &mlua::Lua,
    bridge: &Arc<HostBridge>,
) -> Result<mlua::Table, ScriptError> {
    use crate::vm::luau::LuauResultExt as _;
    use mlua::LuaSerdeExt as _;
    let table = lua.create_table().map_luau(None)?;
    table.set("version", RENDERER_API_VERSION).map_luau(None)?;
    for method in ["status", "packs", "errors", "reload", "refresh"] {
        let bridge = Arc::clone(bridge);
        table
            .set(
                method,
                lua.create_function(move |lua, ()| {
                    match bridge.renderer_request(method, &json!({})) {
                        Ok(value) => lua_ok(lua, &value),
                        Err(error) => lua_fail(lua, error.to_string()),
                    }
                })
                .map_luau(None)?,
            )
            .map_luau(None)?;
    }
    let bridge_programs = Arc::clone(bridge);
    table
        .set(
            "programs",
            lua.create_function(move |lua, filter: mlua::Value| {
                let args: Value = if filter.is_nil() {
                    json!({})
                } else {
                    match lua.from_value::<Value>(filter) {
                        Ok(value) if value.is_object() => value,
                        _ => {
                            return lua_fail(
                                lua,
                                "renderer.programs: filter must be a table or nil",
                            );
                        }
                    }
                };
                match bridge_programs.renderer_request("programs", &args) {
                    Ok(value) => lua_ok(lua, &value),
                    Err(error) => lua_fail(lua, error.to_string()),
                }
            })
            .map_luau(None)?,
        )
        .map_luau(None)?;
    let bridge_inspect = Arc::clone(bridge);
    table
        .set(
            "inspect",
            lua.create_function(move |lua, pack_id: mlua::Value| {
                let mlua::Value::String(text) = pack_id else {
                    return lua_fail(lua, "renderer.inspect requires a pack id string");
                };
                let Ok(pack_id) = text.to_str() else {
                    return lua_fail(lua, "renderer.inspect pack id must be valid UTF-8");
                };
                match bridge_inspect
                    .renderer_request("inspect", &json!({"packId": pack_id.as_ref()}))
                {
                    Ok(value) => lua_ok(lua, &value),
                    Err(error) => lua_fail(lua, error.to_string()),
                }
            })
            .map_luau(None)?,
        )
        .map_luau(None)?;
    let bridge_select = Arc::clone(bridge);
    table
        .set(
            "select",
            lua.create_function(move |lua, pack_id: mlua::Value| {
                let selected: Option<String> = match pack_id {
                    mlua::Value::Nil => None,
                    mlua::Value::String(text) => match text.to_str() {
                        Ok(text) => Some(text.to_string()),
                        Err(_) => {
                            return lua_fail(lua, "renderer.select pack id must be valid UTF-8");
                        }
                    },
                    _ => return lua_fail(lua, "renderer.select expects a pack id string or nil"),
                };
                match bridge_select.renderer_request("select", &json!({"packId": selected})) {
                    Ok(value) => lua_ok(lua, &value),
                    Err(error) => lua_fail(lua, error.to_string()),
                }
            })
            .map_luau(None)?,
        )
        .map_luau(None)?;
    table.set_readonly(true);
    Ok(table)
}

/// Build the Luau UI actions table bound to bridge.
fn build_luau_ui_actions(
    lua: &mlua::Lua,
    bridge: &Arc<HostBridge>,
) -> Result<mlua::Table, ScriptError> {
    use crate::vm::luau::LuauResultExt as _;
    let table = lua.create_table().map_luau(None)?;
    table
        .set("version", UI_ACTIONS_API_VERSION)
        .map_luau(None)?;
    let set_bridge = Arc::clone(bridge);
    table
        .set(
            "set",
            lua.create_function(move |_, (action_id, enabled): (String, bool)| {
                set_bridge
                    .ui_action_set(&action_id, enabled)
                    .map_err(mlua::Error::external)
            })
            .map_luau(None)?,
        )
        .map_luau(None)?;
    let get_bridge = Arc::clone(bridge);
    table
        .set(
            "get",
            lua.create_function(move |_, action_id: String| {
                Ok(get_bridge.ui_action_get(&action_id))
            })
            .map_luau(None)?,
        )
        .map_luau(None)?;
    table.set_readonly(true);
    Ok(table)
}

/// Install api.renderer/api.uiActions and matching simoder aliases into a standalone Luau VM.
pub(super) fn install_luau_api_extensions(
    lua: &mlua::Lua,
    simoder: &mlua::Table,
    globals: &mlua::Table,
    bridge: &Arc<HostBridge>,
) -> Result<(), ScriptError> {
    use crate::vm::luau::LuauResultExt as _;
    let renderer = build_luau_renderer(lua, bridge)?;
    let ui_actions = build_luau_ui_actions(lua, bridge)?;
    simoder.set("renderer", renderer.clone()).map_luau(None)?;
    simoder
        .set("uiActions", ui_actions.clone())
        .map_luau(None)?;
    let api = lua.create_table().map_luau(None)?;
    api.set("renderer", renderer).map_luau(None)?;
    api.set("uiActions", ui_actions).map_luau(None)?;
    api.set_readonly(true);
    globals.set("api", api).map_luau(None)?;
    Ok(())
}

/// Convert one JavaScript value to a JSON object (null/undefined become `{}`).
fn js_value_to_json<'js>(
    ctx: &rquickjs::Ctx<'js>,
    value: &rquickjs::Value<'js>,
) -> Result<Value, String> {
    if value.is_undefined() || value.is_null() {
        return Ok(json!({}));
    }
    let json = ctx
        .json_stringify(value.clone())
        .map_err(|err| format!("renderer argument serialization failed: {err}"))?
        .ok_or_else(|| "renderer argument must be JSON-serializable".to_owned())?;
    let text = json
        .get::<rquickjs::String>()
        .map_err(|err| format!("renderer argument serialization failed: {err}"))?
        .to_string()
        .map_err(|err| format!("renderer argument serialization failed: {err}"))?;
    serde_json::from_str(&text).map_err(|err| format!("renderer argument is not valid JSON: {err}"))
}

/// Convert one JSON value into a QuickJS value.
fn json_to_js<'js>(
    ctx: &rquickjs::Ctx<'js>,
    value: &Value,
) -> Result<rquickjs::Value<'js>, String> {
    let text = serde_json::to_string(value)
        .map_err(|err| format!("renderer result serialization failed: {err}"))?;
    ctx.json_parse(text)
        .map_err(|err| format!("renderer result conversion failed: {err}"))
}

/// Build the QuickJS api.renderer object bound to bridge.
fn build_js_renderer<'js>(
    ctx: &rquickjs::Ctx<'js>,
    bridge: &Arc<HostBridge>,
    last_err: &crate::vm::js::LastHostError,
) -> Result<rquickjs::Object<'js>, ScriptError> {
    use crate::vm::js::{JsResultExt, throw_host_error};
    fn call_renderer<'js>(
        ctx: &rquickjs::Ctx<'js>,
        bridge: &Arc<HostBridge>,
        method: &str,
        args: Value,
        last_err: &crate::vm::js::LastHostError,
    ) -> rquickjs::Result<rquickjs::Value<'js>> {
        let value = bridge
            .renderer_request(method, &args)
            .map_err(|err| throw_host_error(ctx, err, last_err))?;
        json_to_js(ctx, &value)
            .map_err(|msg| throw_host_error(ctx, ScriptError::InvocationFailed(msg), last_err))
    }
    let table = rquickjs::Object::new(ctx.clone()).map_js(ctx, last_err)?;
    table
        .set("version", RENDERER_API_VERSION)
        .map_js(ctx, last_err)?;
    for method in ["status", "packs", "errors", "reload", "refresh"] {
        let bridge = Arc::clone(bridge);
        let err = last_err.clone();
        let function = rquickjs::Function::new(ctx.clone(), move |ctx: rquickjs::Ctx<'js>| {
            call_renderer(&ctx, &bridge, method, json!({}), &err)
        })
        .map_js(ctx, last_err)?;
        table.set(method, function).map_js(ctx, last_err)?;
    }
    let bridge_programs = Arc::clone(bridge);
    let err_programs = last_err.clone();
    let programs = rquickjs::Function::new(
        ctx.clone(),
        move |ctx: rquickjs::Ctx<'js>,
              filter: rquickjs::Value<'js>|
              -> rquickjs::Result<rquickjs::Value<'js>> {
            let args = match js_value_to_json(&ctx, &filter) {
                Ok(value) if value.is_object() => value,
                _ => {
                    return Err(throw_host_error(
                        &ctx,
                        ScriptError::InvocationFailed(
                            "renderer.programs: filter must be an object or nil".into(),
                        ),
                        &err_programs,
                    ));
                }
            };
            call_renderer(&ctx, &bridge_programs, "programs", args, &err_programs)
        },
    )
    .map_js(ctx, last_err)?;
    table.set("programs", programs).map_js(ctx, last_err)?;
    let bridge_inspect = Arc::clone(bridge);
    let err_inspect = last_err.clone();
    let inspect = rquickjs::Function::new(
        ctx.clone(),
        move |ctx: rquickjs::Ctx<'js>, pack_id: String| -> rquickjs::Result<rquickjs::Value<'js>> {
            call_renderer(
                &ctx,
                &bridge_inspect,
                "inspect",
                json!({"packId": pack_id}),
                &err_inspect,
            )
        },
    )
    .map_js(ctx, last_err)?;
    table.set("inspect", inspect).map_js(ctx, last_err)?;
    let bridge_select = Arc::clone(bridge);
    let err_select = last_err.clone();
    let select = rquickjs::Function::new(
        ctx.clone(),
        move |ctx: rquickjs::Ctx<'js>,
              pack_id: Option<String>|
              -> rquickjs::Result<rquickjs::Value<'js>> {
            call_renderer(
                &ctx,
                &bridge_select,
                "select",
                json!({"packId": pack_id}),
                &err_select,
            )
        },
    )
    .map_js(ctx, last_err)?;
    table.set("select", select).map_js(ctx, last_err)?;
    crate::vm::js::freeze_js_object(ctx, &table, last_err)?;
    Ok(table)
}

/// Build the QuickJS api.uiActions object bound to bridge.
fn build_js_ui_actions<'js>(
    ctx: &rquickjs::Ctx<'js>,
    bridge: &Arc<HostBridge>,
    last_err: &crate::vm::js::LastHostError,
) -> Result<rquickjs::Object<'js>, ScriptError> {
    use crate::vm::js::{JsResultExt, throw_host_error};
    let table = rquickjs::Object::new(ctx.clone()).map_js(ctx, last_err)?;
    table
        .set("version", UI_ACTIONS_API_VERSION)
        .map_js(ctx, last_err)?;
    let set_bridge = Arc::clone(bridge);
    let err_set = last_err.clone();
    let set = rquickjs::Function::new(
        ctx.clone(),
        move |ctx: rquickjs::Ctx<'js>, action_id: String, enabled: bool| -> rquickjs::Result<()> {
            set_bridge
                .ui_action_set(&action_id, enabled)
                .map_err(|err| throw_host_error(&ctx, err, &err_set))
        },
    )
    .map_js(ctx, last_err)?;
    table.set("set", set).map_js(ctx, last_err)?;
    let get_bridge = Arc::clone(bridge);
    let get = rquickjs::Function::new(ctx.clone(), move |action_id: String| {
        get_bridge.ui_action_get(&action_id)
    })
    .map_js(ctx, last_err)?;
    table.set("get", get).map_js(ctx, last_err)?;
    crate::vm::js::freeze_js_object(ctx, &table, last_err)?;
    Ok(table)
}

/// Install api.renderer/api.uiActions and matching simoder aliases into a standalone QuickJS VM.
pub(super) fn install_js_api_extensions<'js>(
    ctx: &rquickjs::Ctx<'js>,
    simoder: &rquickjs::Object<'js>,
    bridge: &Arc<HostBridge>,
    last_err: &crate::vm::js::LastHostError,
) -> Result<(), ScriptError> {
    use crate::vm::js::JsResultExt;
    let renderer = build_js_renderer(ctx, bridge, last_err)?;
    let ui_actions = build_js_ui_actions(ctx, bridge, last_err)?;
    let api = rquickjs::Object::new(ctx.clone()).map_js(ctx, last_err)?;
    api.set("renderer", renderer.clone())
        .map_js(ctx, last_err)?;
    api.set("uiActions", ui_actions.clone())
        .map_js(ctx, last_err)?;
    crate::vm::js::freeze_js_object(ctx, &api, last_err)?;
    simoder.prop("renderer", renderer).map_js(ctx, last_err)?;
    simoder
        .prop("uiActions", ui_actions)
        .map_js(ctx, last_err)?;
    ctx.globals().prop("api", api).map_js(ctx, last_err)?;
    Ok(())
}
