//! Per-mod `simoder.settings` host trait and Luau/JS VM bindings (zero cross-mod API).
#![forbid(unsafe_code)]

use std::path::PathBuf;
use std::sync::Arc;

use mlua::LuaSerdeExt as _;
use parking_lot::Mutex;
use serde_json::Value;
use simoder_formats::mod_settings::{
    ModSettingsObject, load_mod_settings, patch_mod_settings, reset_mod_settings, save_mod_settings,
};

use crate::ScriptError;
use crate::types::ModIdentity;
use crate::vm::HostBridge;
use crate::vm::cross_vm::json_to_lua_value;
use crate::vm::js::{JsResultExt, LastHostError, freeze_js_object, throw_host_error};
use crate::vm::luau::LuauResultExt as _;

/// Host interface for per-mod settings access from script VMs.
pub trait ModSettingsHost: Send + Sync {
    /// Return the current settings object for `identity`.
    fn get(&self, identity: &ModIdentity) -> Result<ModSettingsObject, ScriptError>;
    /// Replace the settings object for `identity`.
    fn set(&self, identity: &ModIdentity, values: &ModSettingsObject) -> Result<(), ScriptError>;
    /// Merge `patch` into the settings object for `identity`.
    fn patch(
        &self,
        identity: &ModIdentity,
        patch: &ModSettingsObject,
    ) -> Result<ModSettingsObject, ScriptError>;
    /// Remove the settings document for `identity`.
    fn reset(&self, identity: &ModIdentity) -> Result<bool, ScriptError>;
}

/// Disk-backed settings host writing under `<data_root>/mod-settings/<modId>/settings.toon`.
pub struct DiskModSettingsHost {
    data_root: PathBuf,
    lock: Mutex<()>,
}

impl DiskModSettingsHost {
    /// Create a new disk-backed settings host rooted at `data_root`.
    pub fn new(data_root: impl Into<PathBuf>) -> Arc<Self> {
        Arc::new(Self {
            data_root: data_root.into(),
            lock: Mutex::new(()),
        })
    }
}

impl ModSettingsHost for DiskModSettingsHost {
    fn get(&self, identity: &ModIdentity) -> Result<ModSettingsObject, ScriptError> {
        let _guard = self.lock.lock();
        let result = load_mod_settings(&self.data_root, &identity.mod_id, None)
            .map_err(|err| ScriptError::InvocationFailed(err.to_string()))?;
        Ok(result.values)
    }

    fn set(&self, identity: &ModIdentity, values: &ModSettingsObject) -> Result<(), ScriptError> {
        let _guard = self.lock.lock();
        save_mod_settings(&self.data_root, &identity.mod_id, values, None)
            .map(|_| ())
            .map_err(|err| ScriptError::InvocationFailed(err.to_string()))
    }

    fn patch(
        &self,
        identity: &ModIdentity,
        patch: &ModSettingsObject,
    ) -> Result<ModSettingsObject, ScriptError> {
        let _guard = self.lock.lock();
        patch_mod_settings(&self.data_root, &identity.mod_id, patch, None)
            .map_err(|err| ScriptError::InvocationFailed(err.to_string()))
    }

    fn reset(&self, identity: &ModIdentity) -> Result<bool, ScriptError> {
        let _guard = self.lock.lock();
        reset_mod_settings(&self.data_root, &identity.mod_id)
            .map_err(|err| ScriptError::InvocationFailed(err.to_string()))
    }
}

/// Convert a Lua value into a JSON settings object.
fn lua_table_to_settings_object(
    lua: &mlua::Lua,
    value: mlua::Value,
) -> Result<ModSettingsObject, String> {
    let value: Value = lua
        .from_value::<Value>(value)
        .map_err(|err| format!("settings value conversion failed: {err}"))?;
    match value {
        Value::Object(map) => Ok(map),
        _ => Err("settings value must be a table/object".to_owned()),
    }
}

/// Install the frozen `simoder.settings` table into a Luau VM.
pub(super) fn install_luau_settings(
    lua: &mlua::Lua,
    simoder: &mlua::Table,
    bridge: &Arc<HostBridge>,
) -> Result<(), ScriptError> {
    let settings = lua.create_table().map_luau(None)?;
    settings.set("version", 1_i64).map_luau(None)?;

    let bridge_get = Arc::clone(bridge);
    settings
        .set(
            "get",
            lua.create_function(move |lua, ()| {
                let values = bridge_get.settings_get().map_err(mlua::Error::external)?;
                json_to_lua_value(lua, &Value::Object(values))
            })
            .map_luau(None)?,
        )
        .map_luau(None)?;

    let bridge_set = Arc::clone(bridge);
    settings
        .set(
            "set",
            lua.create_function(move |lua, value: mlua::Value| {
                let values =
                    lua_table_to_settings_object(lua, value).map_err(mlua::Error::external)?;
                bridge_set
                    .settings_set(&values)
                    .map_err(mlua::Error::external)
            })
            .map_luau(None)?,
        )
        .map_luau(None)?;

    let bridge_patch = Arc::clone(bridge);
    settings
        .set(
            "patch",
            lua.create_function(move |lua, value: mlua::Value| {
                let patch =
                    lua_table_to_settings_object(lua, value).map_err(mlua::Error::external)?;
                let merged = bridge_patch
                    .settings_patch(&patch)
                    .map_err(mlua::Error::external)?;
                json_to_lua_value(lua, &Value::Object(merged))
            })
            .map_luau(None)?,
        )
        .map_luau(None)?;

    let bridge_reset = Arc::clone(bridge);
    settings
        .set(
            "reset",
            lua.create_function(move |_, ()| {
                bridge_reset.settings_reset().map_err(mlua::Error::external)
            })
            .map_luau(None)?,
        )
        .map_luau(None)?;

    settings.set_readonly(true);
    simoder.set("settings", settings).map_luau(None)?;
    Ok(())
}

/// Convert a JS value into a JSON settings object via JSON round-trip.
fn js_value_to_object<'js>(
    ctx: &rquickjs::Ctx<'js>,
    val: &rquickjs::Value<'js>,
) -> Result<ModSettingsObject, String> {
    let json = ctx
        .json_stringify(val.clone())
        .map_err(|err| format!("settings value serialization failed: {err}"))?
        .ok_or_else(|| "settings value must be a JSON-serializable object".to_owned())?;
    let text = json
        .get::<rquickjs::String>()
        .map_err(|err| format!("settings value serialization failed: {err}"))?
        .to_string()
        .map_err(|err| format!("settings value serialization failed: {err}"))?;
    let value: Value = serde_json::from_str(&text)
        .map_err(|err| format!("settings value is not valid JSON: {err}"))?;
    match value {
        Value::Object(map) => Ok(map),
        _ => Err("settings value must be an object".to_owned()),
    }
}

/// Convert a JSON settings object into a JS value via JSON round-trip.
fn settings_object_to_js<'js>(
    ctx: &rquickjs::Ctx<'js>,
    values: &ModSettingsObject,
) -> Result<rquickjs::Value<'js>, String> {
    let text = serde_json::to_string(&Value::Object(values.clone()))
        .map_err(|err| format!("settings value serialization failed: {err}"))?;
    let json = ctx
        .json_parse(text)
        .map_err(|err| format!("settings value parse failed: {err}"))?;
    Ok(json)
}

/// Install the frozen `simoder.settings` object into a QuickJS VM.
pub(super) fn install_js_settings<'js>(
    ctx: &rquickjs::Ctx<'js>,
    simoder: &rquickjs::Object<'js>,
    bridge: &Arc<HostBridge>,
    last_err: &LastHostError,
) -> Result<(), ScriptError> {
    let settings = rquickjs::Object::new(ctx.clone()).map_js(ctx, last_err)?;
    settings.set("version", 1_i32).map_js(ctx, last_err)?;

    let bridge_get = Arc::clone(bridge);
    let err_get = Arc::clone(last_err);
    let get_fn = rquickjs::Function::new(ctx.clone(), move |ctx: rquickjs::Ctx<'js>| {
        let values = bridge_get
            .settings_get()
            .map_err(|err| throw_host_error(&ctx, err, &err_get))?;
        settings_object_to_js(&ctx, &values)
            .map_err(|msg| throw_host_error(&ctx, ScriptError::InvocationFailed(msg), &err_get))
    })
    .map_js(ctx, last_err)?;
    settings.set("get", get_fn).map_js(ctx, last_err)?;

    let bridge_set = Arc::clone(bridge);
    let err_set = Arc::clone(last_err);
    let set_fn = rquickjs::Function::new(
        ctx.clone(),
        move |ctx: rquickjs::Ctx<'js>, val: rquickjs::Value<'js>| -> rquickjs::Result<()> {
            let values = js_value_to_object(&ctx, &val).map_err(|msg| {
                throw_host_error(&ctx, ScriptError::InvocationFailed(msg), &err_set)
            })?;
            bridge_set
                .settings_set(&values)
                .map_err(|err| throw_host_error(&ctx, err, &err_set))?;
            Ok(())
        },
    )
    .map_js(ctx, last_err)?;
    settings.set("set", set_fn).map_js(ctx, last_err)?;

    let bridge_patch = Arc::clone(bridge);
    let err_patch = Arc::clone(last_err);
    let patch_fn = rquickjs::Function::new(
        ctx.clone(),
        move |ctx: rquickjs::Ctx<'js>,
              val: rquickjs::Value<'js>|
              -> rquickjs::Result<rquickjs::Value<'js>> {
            let patch = js_value_to_object(&ctx, &val).map_err(|msg| {
                throw_host_error(&ctx, ScriptError::InvocationFailed(msg), &err_patch)
            })?;
            let merged = bridge_patch
                .settings_patch(&patch)
                .map_err(|err| throw_host_error(&ctx, err, &err_patch))?;
            settings_object_to_js(&ctx, &merged).map_err(|msg| {
                throw_host_error(&ctx, ScriptError::InvocationFailed(msg), &err_patch)
            })
        },
    )
    .map_js(ctx, last_err)?;
    settings.set("patch", patch_fn).map_js(ctx, last_err)?;

    let bridge_reset = Arc::clone(bridge);
    let err_reset = Arc::clone(last_err);
    let reset_fn = rquickjs::Function::new(
        ctx.clone(),
        move |ctx: rquickjs::Ctx<'js>| -> rquickjs::Result<bool> {
            bridge_reset
                .settings_reset()
                .map_err(|err| throw_host_error(&ctx, err, &err_reset))
        },
    )
    .map_js(ctx, last_err)?;
    settings.set("reset", reset_fn).map_js(ctx, last_err)?;

    freeze_js_object(ctx, &settings, last_err)?;
    simoder.prop("settings", settings).map_js(ctx, last_err)?;
    Ok(())
}
