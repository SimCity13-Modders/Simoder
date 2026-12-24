#![forbid(unsafe_code)]

//! Frozen `api.settings` Luau Base capability bound to one mod generation (zero cross-mod API).
//!
//! Mods reach per-mod settings storage through a frozen `api.settings` table built by
//! Simoder-Base's `build_mod_api_table`. Every call is bound to the owning mod id and generation:
//! if the generation is no longer admitted (hot-reload replacement or disable) or the storage root
//! is unavailable, the call returns `nil, reason` without touching disk. Settings are strictly
//! per-mod; there is no cross-mod access and no `modId` argument.

#[cfg(test)]
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
#[cfg(test)]
use std::sync::OnceLock;

use mlua::{Lua, LuaSerdeExt as _, Table, Value};
use parking_lot::Mutex;

use super::bindings::{EngineEventLuauRegistry, EngineOwner};

/// Frozen settings API version exposed as `api.settings.version`.
const SETTINGS_API_VERSION: i64 = 1;

/// Serializes concurrent read-modify-write settings calls across the Base lane.
static SETTINGS_LOCK: Mutex<()> = Mutex::new(());

/// Test override for the mod settings storage root; keyed by unique test mod id.
#[cfg(test)]
static TEST_DATA_ROOTS: OnceLock<Mutex<BTreeMap<String, PathBuf>>> = OnceLock::new();

/// Set a test-only settings storage root for `mod_id`.
#[cfg(test)]
pub(crate) fn set_test_data_root(mod_id: &str, root: PathBuf) {
    TEST_DATA_ROOTS
        .get_or_init(|| Mutex::new(BTreeMap::new()))
        .lock()
        .insert(mod_id.to_string(), root);
}

/// Resolve the mod settings storage root (`<game_root>/<SIMODER_DATA_DIR_NAME>`).
fn resolve_data_root(_mod_id: &str) -> Option<PathBuf> {
    #[cfg(test)]
    if let Some(roots) = TEST_DATA_ROOTS.get()
        && let Some(root) = roots.lock().get(_mod_id)
    {
        return Some(root.clone());
    }
    crate::proxy_ffi::global_simoder_runtime()
        .game_root()
        .map(|root| root.join(crate::SIMODER_DATA_DIR_NAME))
}

/// Capability owner for one settings API table (always a single mod generation).
#[derive(Clone)]
struct SettingsScope {
    mod_id: String,
    generation: u64,
    admission: Arc<EngineEventLuauRegistry>,
}

impl SettingsScope {
    /// Live authorization check for every API call; returns the resolved storage root.
    fn check(&self) -> Result<PathBuf, String> {
        let identity = EngineOwner::Mod(self.mod_id.clone(), self.generation);
        if !self.admission.is_admitted(&identity) {
            return Err(
                "stale settings capability (mod generation was replaced or disabled)".into(),
            );
        }
        resolve_data_root(&self.mod_id)
            .ok_or_else(|| "mod settings storage root is unavailable".to_string())
    }
}

/// Convert one JSON value into a Lua table/value.
fn json_to_lua(lua: &Lua, value: &serde_json::Value) -> mlua::Result<Value> {
    simoder_scripting::json_to_lua_value(lua, value)
}

/// Return `(value, nil)` for a successful call.
fn ok(lua: &Lua, value: &serde_json::Value) -> mlua::Result<(Value, Value)> {
    Ok((json_to_lua(lua, value)?, Value::Nil))
}

/// Return `(nil, reason)` for a denied or failed call.
fn fail(lua: &Lua, reason: impl AsRef<str>) -> mlua::Result<(Value, Value)> {
    Ok((
        Value::Nil,
        Value::String(lua.create_string(reason.as_ref())?),
    ))
}

/// Parse a Lua table argument into a `ModSettingsObject` (must be a JSON object).
fn parse_settings_object(
    lua: &Lua,
    value: Value,
) -> Result<simoder_formats::ModSettingsObject, String> {
    let Value::Table(_) = value else {
        return Err("settings payload must be a table".into());
    };
    let json: serde_json::Value = lua
        .from_value(value)
        .map_err(|error| format!("settings payload could not be decoded: {error}"))?;
    if !matches!(json, serde_json::Value::Object(_)) {
        return Err("settings payload must be a table".into());
    }
    serde_json::from_value(json).map_err(|error| format!("invalid settings payload: {error}"))
}

/// Build the frozen `api.settings` table for `owner` (mod only; Base fails closed).
pub(super) fn build_settings_api(
    lua: &Lua,
    owner: &EngineOwner,
    admission: Arc<EngineEventLuauRegistry>,
) -> mlua::Result<Table> {
    let EngineOwner::Mod(mod_id, generation) = owner else {
        return Err(mlua::Error::runtime(
            "settings capability requires a mod identity",
        ));
    };
    let scope = SettingsScope {
        mod_id: mod_id.clone(),
        generation: *generation,
        admission,
    };

    let table = lua.create_table()?;
    table.set("version", SETTINGS_API_VERSION)?;

    let get_scope = scope.clone();
    table.set(
        "get",
        lua.create_function(move |lua, ()| {
            let root = match get_scope.check() {
                Ok(root) => root,
                Err(reason) => return fail(lua, reason),
            };
            let _guard = SETTINGS_LOCK.lock();
            match simoder_formats::load_mod_settings(&root, &get_scope.mod_id, None) {
                Ok(res) => ok(lua, &serde_json::Value::Object(res.values)),
                Err(error) => fail(lua, error.to_string()),
            }
        })?,
    )?;

    let set_scope = scope.clone();
    table.set(
        "set",
        lua.create_function(move |lua, payload: Value| {
            let root = match set_scope.check() {
                Ok(root) => root,
                Err(reason) => return fail(lua, reason),
            };
            let obj = match parse_settings_object(lua, payload) {
                Ok(obj) => obj,
                Err(reason) => return fail(lua, reason),
            };
            let _guard = SETTINGS_LOCK.lock();
            match simoder_formats::save_mod_settings(&root, &set_scope.mod_id, &obj, None) {
                Ok(_) => Ok((Value::Boolean(true), Value::Nil)),
                Err(error) => fail(lua, error.to_string()),
            }
        })?,
    )?;

    let patch_scope = scope.clone();
    table.set(
        "patch",
        lua.create_function(move |lua, payload: Value| {
            let root = match patch_scope.check() {
                Ok(root) => root,
                Err(reason) => return fail(lua, reason),
            };
            let obj = match parse_settings_object(lua, payload) {
                Ok(obj) => obj,
                Err(reason) => return fail(lua, reason),
            };
            let _guard = SETTINGS_LOCK.lock();
            match simoder_formats::patch_mod_settings(&root, &patch_scope.mod_id, &obj, None) {
                Ok(merged) => {
                    let json = serde_json::to_value(&merged)
                        .map_err(|error| mlua::Error::runtime(error.to_string()))?;
                    ok(lua, &json)
                }
                Err(error) => fail(lua, error.to_string()),
            }
        })?,
    )?;

    let reset_scope = scope;
    table.set(
        "reset",
        lua.create_function(move |lua, ()| {
            let root = match reset_scope.check() {
                Ok(root) => root,
                Err(reason) => return fail(lua, reason),
            };
            let _guard = SETTINGS_LOCK.lock();
            match simoder_formats::reset_mod_settings(&root, &reset_scope.mod_id) {
                Ok(removed) => Ok((Value::Boolean(removed), Value::Nil)),
                Err(error) => fail(lua, error.to_string()),
            }
        })?,
    )?;

    table.set_readonly(true);
    Ok(table)
}

/// Create a scope and build a Lua settings table for a test mod generation.
#[cfg(test)]
fn test_mod_api(lua: &Lua, mod_id: &str, generation: u64) -> (Table, Arc<EngineEventLuauRegistry>) {
    let admission = Arc::new(EngineEventLuauRegistry::new());
    admission
        .begin(mod_id, generation)
        .expect("admit test generation");
    let owner = EngineOwner::Mod(mod_id.to_string(), generation);
    let api = build_settings_api(lua, &owner, Arc::clone(&admission)).expect("build settings api");
    (api, admission)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_frozen_table() {
        let temp = tempfile::tempdir().unwrap();
        let mod_id = "test.settings.roundtrip";
        set_test_data_root(mod_id, temp.path().to_path_buf());
        let lua = Lua::new();
        let (api, _admission) = test_mod_api(&lua, mod_id, 1);
        lua.globals().set("settings", api).unwrap();

        let frozen: bool = lua
            .load("return settings.version == 1 and table.isfrozen(settings)")
            .eval()
            .unwrap();
        assert!(frozen);

        let set_ok: bool = lua
            .load("local ok, e = settings.set({alpha = 1, nested = {beta = 'x'}}); return ok == true and e == nil")
            .eval()
            .unwrap();
        assert!(set_ok);

        let got: bool = lua
            .load("local v, e = settings.get(); return e == nil and v.alpha == 1 and v.nested.beta == 'x'")
            .eval()
            .unwrap();
        assert!(got);

        let patched: bool = lua
            .load("local v, e = settings.patch({alpha = 2}); return e == nil and v.alpha == 2 and v.nested.beta == 'x'")
            .eval()
            .unwrap();
        assert!(patched);

        let reset_ok: bool = lua
            .load("local removed, e = settings.reset(); return e == nil and removed == true")
            .eval()
            .unwrap();
        assert!(reset_ok);

        let after_reset: bool = lua
            .load("local v, e = settings.get(); return e == nil and v.alpha == nil")
            .eval()
            .unwrap();
        assert!(after_reset);
    }

    #[test]
    fn strict_isolation_between_mods() {
        let temp = tempfile::tempdir().unwrap();
        let root_a = temp.path().join("a");
        let root_b = temp.path().join("b");
        set_test_data_root("mod.base.a", root_a);
        set_test_data_root("mod.base.b", root_b);

        let lua = Lua::new();
        let (api_a, _adm_a) = test_mod_api(&lua, "mod.base.a", 1);
        let (api_b, _adm_b) = test_mod_api(&lua, "mod.base.b", 1);
        lua.globals().set("settings_a", api_a).unwrap();
        lua.globals().set("settings_b", api_b).unwrap();

        let wrote: bool = lua
            .load("local ok, e = settings_a.set({owner = 'a'}); return ok == true and e == nil")
            .eval()
            .unwrap();
        assert!(wrote);

        let isolated: bool = lua
            .load("local v, e = settings_b.get(); return e == nil and v.owner == nil")
            .eval()
            .unwrap();
        assert!(isolated);

        let own: bool = lua
            .load("local v, e = settings_a.get(); return e == nil and v.owner == 'a'")
            .eval()
            .unwrap();
        assert!(own);
    }

    #[test]
    fn stale_generation_and_revoked_mod_are_refused_without_disk_writes() {
        let temp = tempfile::tempdir().unwrap();
        let mod_id = "test.settings.stale";
        set_test_data_root(mod_id, temp.path().to_path_buf());
        let lua = Lua::new();
        let (api, admission) = test_mod_api(&lua, mod_id, 1);
        lua.globals().set("settings", api).unwrap();

        let seeded: bool = lua
            .load("local ok, e = settings.set({value = 1}); return ok == true and e == nil")
            .eval()
            .unwrap();
        assert!(seeded);

        // Hot-reload replacement: generation 2 admitted, generation 1 stale.
        admission.begin(mod_id, 2).unwrap();
        admission.finish(mod_id, 2, true);
        let stale: bool = lua
            .load("local v, e = settings.get(); local s, se = settings.set({value = 99}); local p, pe = settings.patch({value = 99}); local r, re = settings.reset(); return v == nil and type(e) == 'string' and string.find(e, 'stale') ~= nil and s == nil and type(se) == 'string' and p == nil and type(pe) == 'string' and r == nil and type(re) == 'string'")
            .eval()
            .unwrap();
        assert!(stale);

        // Disk must remain untouched by the refused writes.
        let on_disk = simoder_formats::load_mod_settings(temp.path(), mod_id, None).unwrap();
        assert_eq!(
            on_disk.values.get("value").and_then(|v| v.as_i64()),
            Some(1)
        );

        // Disable/revoke: generation 2 revoked, further calls refused.
        admission.revoke(mod_id);
        let revoked: bool = lua
            .load("local v, e = settings.get(); return v == nil and type(e) == 'string'")
            .eval()
            .unwrap();
        assert!(revoked);
    }

    #[test]
    fn non_table_payload_is_rejected_without_writing_disk() {
        let temp = tempfile::tempdir().unwrap();
        let mod_id = "test.settings.badpayload";
        set_test_data_root(mod_id, temp.path().to_path_buf());
        let lua = Lua::new();
        let (api, _admission) = test_mod_api(&lua, mod_id, 1);
        lua.globals().set("settings", api).unwrap();

        let rejected: bool = lua
            .load("local s, se = settings.set('not a table'); local p, pe = settings.patch(42); return s == nil and type(se) == 'string' and p == nil and type(pe) == 'string'")
            .eval()
            .unwrap();
        assert!(rejected);

        let on_disk = simoder_formats::load_mod_settings(temp.path(), mod_id, None).unwrap();
        assert!(!on_disk.exists && on_disk.values.is_empty());
    }
}
