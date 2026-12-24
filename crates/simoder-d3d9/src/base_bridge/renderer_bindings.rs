#![forbid(unsafe_code)]

//! `api.renderer` capability for mods and the host-private `renderer` table.
//!
//! Mods reach the renderer bridge through a frozen `api.renderer` table built by Simoder-Base's
//! `build_mod_api_table`; the Base VM itself can use the host-private `__simoder_base.renderer`
//! table. Mod calls require the mod's live manifest to declare `renderer.shader` and its
//! generation to still be admitted; otherwise every method returns `nil, reason` without touching
//! bridge state. Mutating calls are owner-bound: a mod may select only its own pack, may clear
//! only when the active pack is its own (or none), and may reload/refresh only its own active
//! pack. Because a selection is staged for the next Present boundary, `select`/`reload`/`refresh`
//! return the current status (with `pending*` fields) and `activePack` changes on the next frame.
//! Calls run synchronously on the Base VM lane (never the render thread); pack I/O and HLSL
//! compilation run outside the bridge core lock, but the Base lane waits for them.

#[cfg(test)]
use std::collections::BTreeMap;
use std::sync::Arc;
#[cfg(test)]
use std::sync::OnceLock;

use mlua::{Lua, Table, Value};
#[cfg(test)]
use parking_lot::Mutex;

use super::bindings::{EngineEventLuauRegistry, EngineOwner};
use crate::renderer_bridge::runtime;

/// Frozen renderer API version exposed as `api.renderer.version`.
const RENDERER_API_VERSION: i64 = 1;
/// Default number of catalogue entries returned by `programs()`.
const DEFAULT_PROGRAMS_LIMIT: u64 = 50;

/// Capability owner for one renderer API table.
#[derive(Clone)]
enum RendererScope {
    /// Host/Base scope (`__simoder_base.renderer`): no mod owner, admin over all packs.
    Host,
    /// Mod scope (`api.renderer`): owner-bound and gated by `renderer.shader`.
    Mod {
        mod_id: String,
        generation: u64,
        admission: Arc<EngineEventLuauRegistry>,
    },
}

impl RendererScope {
    /// Build a mod scope from the Base capability owner.
    fn from_owner(owner: &EngineOwner, admission: Arc<EngineEventLuauRegistry>) -> Self {
        match owner {
            EngineOwner::Mod(mod_id, generation) => Self::Mod {
                mod_id: mod_id.clone(),
                generation: *generation,
                admission,
            },
            EngineOwner::Base => Self::Host,
        }
    }

    /// Owner id used for owner-bound runtime operations (`None` for host).
    fn owner(&self) -> Option<&str> {
        match self {
            Self::Host => None,
            Self::Mod { mod_id, .. } => Some(mod_id.as_str()),
        }
    }

    /// Live authorization check for every API call.
    fn check(&self) -> Result<(), String> {
        let Self::Mod {
            mod_id,
            generation,
            admission,
        } = self
        else {
            return Ok(());
        };
        let identity = EngineOwner::Mod(mod_id.clone(), *generation);
        if !admission.is_admitted(&identity) {
            return Err(
                "stale renderer capability (mod generation was replaced or disabled)".into(),
            );
        }
        if !mod_has_renderer_capability(mod_id) {
            return Err(format!(
                "mod '{mod_id}' does not declare the 'renderer.shader' capability in its manifest"
            ));
        }
        Ok(())
    }
}

/// Test override for `renderer.shader` capability lookup; keyed by unique test mod id.
#[cfg(test)]
static TEST_CAPABILITIES: OnceLock<Mutex<BTreeMap<String, bool>>> = OnceLock::new();

/// Set a test-only manifest capability answer for `mod_id`.
#[cfg(test)]
pub(crate) fn set_test_capability(mod_id: &str, declared: bool) {
    TEST_CAPABILITIES
        .get_or_init(|| Mutex::new(BTreeMap::new()))
        .lock()
        .insert(mod_id.to_string(), declared);
}

/// Whether `mod_id`'s current admitted manifest declares `renderer.shader`.
fn mod_has_renderer_capability(mod_id: &str) -> bool {
    #[cfg(test)]
    if let Some(capabilities) = TEST_CAPABILITIES.get()
        && let Some(declared) = capabilities.lock().get(mod_id)
    {
        return *declared;
    }
    crate::renderer_bridge::runtime::mod_has_renderer_capability(mod_id)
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

/// Parse the optional `{ offset?, limit? }` argument of `programs(filter?)`.
fn parse_program_filter(filter: Value) -> Result<(usize, usize), String> {
    let (offset, limit) = match filter {
        Value::Nil => (0u64, DEFAULT_PROGRAMS_LIMIT),
        Value::Table(table) => {
            let raw_offset: Value = table.get("offset").map_err(|error| error.to_string())?;
            let raw_limit: Value = table.get("limit").map_err(|error| error.to_string())?;
            let offset = filter_int(raw_offset, "offset")?.unwrap_or(0);
            let limit = filter_int(raw_limit, "limit")?.unwrap_or(DEFAULT_PROGRAMS_LIMIT);
            (offset, limit)
        }
        _ => return Err("renderer.programs: filter must be a table or nil".into()),
    };
    let max_limit = crate::renderer_bridge::limits::limits().max_catalogue_page as u64;
    if limit == 0 || limit > max_limit {
        return Err(format!(
            "renderer.programs: 'limit' must be between 1 and {max_limit}"
        ));
    }
    let offset = usize::try_from(offset)
        .map_err(|_| "renderer.programs: 'offset' is too large".to_string())?;
    Ok((offset, limit as usize))
}

/// Read one optional nonnegative integer field from the `programs` filter table.
fn filter_int(value: Value, field: &str) -> Result<Option<u64>, String> {
    match value {
        Value::Nil => Ok(None),
        Value::Integer(number) if number >= 0 => Ok(Some(number as u64)),
        Value::Number(number)
            if number >= 0.0 && number.fract() == 0.0 && number <= u64::MAX as f64 =>
        {
            Ok(Some(number as u64))
        }
        _ => Err(format!(
            "renderer.programs: '{field}' must be a non-negative integer"
        )),
    }
}

/// Build the frozen `api.renderer` table for `owner` (mod or Base).
pub(super) fn build_renderer_api(
    lua: &Lua,
    owner: &EngineOwner,
    admission: Arc<EngineEventLuauRegistry>,
) -> mlua::Result<Table> {
    build_scoped_renderer_api(lua, RendererScope::from_owner(owner, admission))
}

/// Build the host-private `__simoder_base.renderer` table (admin scope, no capability gate).
pub(super) fn build_host_renderer_api(lua: &Lua) -> mlua::Result<Table> {
    build_scoped_renderer_api(lua, RendererScope::Host)
}

/// Build one renderer table bound to `scope`.
fn build_scoped_renderer_api(lua: &Lua, scope: RendererScope) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    table.set("version", RENDERER_API_VERSION)?;

    let status_scope = scope.clone();
    table.set(
        "status",
        lua.create_function(move |lua, ()| {
            if let Err(reason) = status_scope.check() {
                return fail(lua, reason);
            }
            ok(lua, &runtime::status_json())
        })?,
    )?;

    let packs_scope = scope.clone();
    table.set(
        "packs",
        lua.create_function(move |lua, ()| {
            if let Err(reason) = packs_scope.check() {
                return fail(lua, reason);
            }
            ok(lua, &runtime::packs_json())
        })?,
    )?;

    let programs_scope = scope.clone();
    table.set(
        "programs",
        lua.create_function(move |lua, filter: Value| {
            if let Err(reason) = programs_scope.check() {
                return fail(lua, reason);
            }
            match parse_program_filter(filter) {
                Ok((offset, limit)) => ok(lua, &runtime::programs_json(offset, limit)),
                Err(reason) => fail(lua, reason),
            }
        })?,
    )?;

    let errors_scope = scope.clone();
    table.set(
        "errors",
        lua.create_function(move |lua, ()| {
            if let Err(reason) = errors_scope.check() {
                return fail(lua, reason);
            }
            ok(lua, &runtime::errors_json())
        })?,
    )?;

    let inspect_scope = scope.clone();
    table.set(
        "inspect",
        lua.create_function(move |lua, pack_id: Value| {
            if let Err(reason) = inspect_scope.check() {
                return fail(lua, reason);
            }
            let Value::String(pack_id) = pack_id else {
                return fail(lua, "renderer.inspect requires a pack id string");
            };
            let Ok(pack_id) = pack_id.to_str() else {
                return fail(lua, "renderer.inspect pack id must be valid UTF-8");
            };
            match runtime::inspect_pack(inspect_scope.owner(), pack_id.as_ref()) {
                Ok(report) => ok(lua, &report),
                Err(reason) => fail(lua, reason),
            }
        })?,
    )?;

    let select_scope = scope.clone();
    table.set(
        "select",
        lua.create_function(move |lua, pack_id: Value| {
            if let Err(reason) = select_scope.check() {
                return fail(lua, reason);
            }
            let selected: Option<String> = match pack_id {
                Value::Nil => None,
                Value::String(text) => match text.to_str() {
                    Ok(text) => Some(text.to_string()),
                    Err(_) => return fail(lua, "renderer.select pack id must be valid UTF-8"),
                },
                _ => return fail(lua, "renderer.select expects a pack id string or nil"),
            };
            match runtime::select_pack(select_scope.owner(), selected.as_deref()) {
                Ok(status) => ok(lua, &status),
                Err(reason) => fail(lua, reason),
            }
        })?,
    )?;

    let reload_scope = scope.clone();
    table.set(
        "reload",
        lua.create_function(move |lua, ()| {
            if let Err(reason) = reload_scope.check() {
                return fail(lua, reason);
            }
            match runtime::reload_active(reload_scope.owner()) {
                Ok(status) => ok(lua, &status),
                Err(reason) => fail(lua, reason),
            }
        })?,
    )?;

    let refresh_scope = scope;
    table.set(
        "refresh",
        lua.create_function(move |lua, ()| {
            if let Err(reason) = refresh_scope.check() {
                return fail(lua, reason);
            }
            match runtime::refresh_packs(refresh_scope.owner()) {
                Ok(status) => ok(lua, &status),
                Err(reason) => fail(lua, reason),
            }
        })?,
    )?;

    table.set_readonly(true);
    Ok(table)
}

/// Create a scope and build a Lua renderer table for a test mod generation.
#[cfg(test)]
fn test_mod_api(lua: &Lua, mod_id: &str, generation: u64) -> Table {
    let admission = Arc::new(EngineEventLuauRegistry::new());
    admission
        .begin(mod_id, generation)
        .expect("admit test generation");
    let owner = EngineOwner::Mod(mod_id.to_string(), generation);
    build_renderer_api(lua, &owner, admission).expect("build renderer api")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::{Path, PathBuf};

    use crate::renderer_bridge::cache::ShaderCache;
    use crate::renderer_bridge::manifest::BuildPin;
    use crate::renderer_bridge::pack::discover_packs;
    use crate::renderer_bridge::program::{Stage, sha256_hex};
    use crate::renderer_bridge::runtime::{BridgeCore, BridgePaths, with_test_core};

    fn ps_min() -> Vec<u8> {
        [0xFFFF_0300u32, 0x0000_FFFF]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect()
    }

    fn write_pack(root: &Path, id: &str, target: &[u8]) -> (String, Vec<u8>) {
        let pack = root.join(id);
        fs::create_dir_all(pack.join("shaders")).unwrap();
        let hlsl = b"float4 main() : COLOR0 { return 0; }";
        fs::write(pack.join("shaders/main.hlsl"), hlsl).unwrap();
        let manifest = format!(
            r#"schema = 1
[pack]
id = "{id}"
name = "Test pack"
version = "0.1.0"
game_build = "{game}"
game_file_sha256 = "{file}"
game_text_sha256 = "{text}"

[[overrides]]
[overrides.target]
stage = "ps"
match = "baseline"
sha256 = "{target_sha}"
bytes = {target_len}
[overrides.payload]
kind = "hlsl"
source = "shaders/main.hlsl"
entry = "main"
sha256 = "{payload}"
"#,
            game = crate::config::SUPPORTED_GAME_VERSION,
            file = crate::config::SUPPORTED_GAME_FILE_SHA256,
            text = crate::config::SUPPORTED_GAME_TEXT_SHA256,
            target_sha = sha256_hex(target),
            target_len = target.len(),
            payload = sha256_hex(hlsl),
        );
        fs::write(pack.join("pack.toml"), manifest).unwrap();
        (sha256_hex(hlsl), hlsl.to_vec())
    }

    fn seed_cache(data_root: &Path, pack_id: &str, hlsl: &[u8]) {
        let cache = ShaderCache::new(data_root);
        let source_sha = sha256_hex(hlsl);
        let fingerprint =
            cache.fingerprint(pack_id, &source_sha, "main", Stage::Ps, "d3dx9-unavailable");
        cache
            .write(
                pack_id,
                &fingerprint,
                Stage::Ps,
                &source_sha,
                "main",
                &ps_min(),
            )
            .expect("seed cache");
    }

    struct Fixture {
        _temp: tempfile::TempDir,
        data_root: PathBuf,
        standalone: PathBuf,
        mod_roots: Vec<(String, PathBuf)>,
    }

    impl Fixture {
        fn new() -> Self {
            let temp = tempfile::tempdir().unwrap();
            let data_root = temp.path().join("data");
            let standalone = data_root.join("shader-packs");
            fs::create_dir_all(&standalone).unwrap();
            let mod_roots = vec![
                (
                    "test.renderer.own".to_string(),
                    data_root.join("mods/test.renderer.own/shader-packs"),
                ),
                (
                    "test.renderer.other".to_string(),
                    data_root.join("mods/test.renderer.other/shader-packs"),
                ),
            ];
            Self {
                _temp: temp,
                data_root,
                standalone,
                mod_roots,
            }
        }

        fn core(&self) -> BridgeCore {
            let discovery = discover_packs(
                Some(&self.standalone),
                &self.mod_roots,
                &BuildPin::from_config(),
            );
            let paths = BridgePaths::new(&self.data_root, self.mod_roots.clone());
            BridgeCore::from_discovery(paths, BuildPin::from_config(), discovery)
        }
    }

    #[test]
    fn renderer_api_is_frozen_and_gated_by_live_capability() {
        let lua = Lua::new();
        set_test_capability("test.renderer.cap", false);
        let api = test_mod_api(&lua, "test.renderer.cap", 1);
        lua.globals().set("renderer", api).unwrap();
        let (ok, reason): (bool, Option<String>) = lua
            .load("local r = renderer; assert(r.version == 1 and table.isfrozen(r)); local v, e = r.status(); return v == nil and type(e) == 'string' and string.find(e, 'renderer.shader') ~= nil, e")
            .eval()
            .unwrap();
        assert!(ok, "{reason:?}");
        // Missing capability denies every method without touching bridge state.
        let rejected: bool = lua
            .load("local v, e = renderer.select('anything'); local p, pe = renderer.packs(); local i, ie = renderer.inspect('x'); return v == nil and type(e) == 'string' and p == nil and type(pe) == 'string' and i == nil and type(ie) == 'string'")
            .eval()
            .unwrap();
        assert!(rejected);
    }

    #[test]
    fn stale_generation_is_rejected() {
        let lua = Lua::new();
        set_test_capability("test.renderer.stale", true);
        let admission = Arc::new(EngineEventLuauRegistry::new());
        admission.begin("test.renderer.stale", 1).unwrap();
        let owner = EngineOwner::Mod("test.renderer.stale".into(), 1);
        let api = build_renderer_api(&lua, &owner, Arc::clone(&admission)).unwrap();
        lua.globals().set("renderer", api).unwrap();
        admission.begin("test.renderer.stale", 2).unwrap();
        admission.finish("test.renderer.stale", 2, true);
        let stale: bool = lua
            .load("local v, e = renderer.status(); return v == nil and type(e) == 'string' and string.find(e, 'stale') ~= nil")
            .eval()
            .unwrap();
        assert!(stale);
    }

    #[test]
    fn owner_bound_mutations_and_read_projections() {
        let fx = Fixture::new();
        let target = ps_min();
        let (own_sha, own_hlsl) = write_pack(&fx.mod_roots[0].1, "own-pack", &target);
        let (other_sha, other_hlsl) = write_pack(&fx.mod_roots[1].1, "other-pack", &target);
        let (standalone_sha, standalone_hlsl) =
            write_pack(&fx.standalone, "standalone-pack", &target);
        seed_cache(&fx.data_root, "own-pack", &own_hlsl);
        seed_cache(&fx.data_root, "other-pack", &other_hlsl);
        seed_cache(&fx.data_root, "standalone-pack", &standalone_hlsl);
        let _ = (own_sha, other_sha, standalone_sha);
        let core = fx.core();
        set_test_capability("test.renderer.own", true);
        let lua = Lua::new();
        let admission = Arc::new(EngineEventLuauRegistry::new());
        admission.begin("test.renderer.own", 1).unwrap();
        let owner = EngineOwner::Mod("test.renderer.own".into(), 1);
        let api = build_renderer_api(&lua, &owner, admission).unwrap();
        lua.globals().set("renderer", api).unwrap();

        with_test_core(core, || {
            // Read-only projections return tables.
            let (bootstrapped, packs_total): (bool, i64) = lua
                .load("local s = renderer.status(); local p = renderer.packs(); assert(s and p); return s.bootstrapped, #p.packs")
                .eval()
                .unwrap();
            assert!(bootstrapped);
            assert_eq!(packs_total, 3);

            // Owner-scoped inspect: own works, foreign/standalone are denied with nil, reason.
            let own_inspect: String = lua
                .load("local p, e = renderer.inspect('own-pack'); assert(p, e); assert(e == nil); return p.pack")
                .eval()
                .unwrap();
            assert_eq!(own_inspect, "own-pack");
            let foreign_denied: bool = lua
                .load("local p, e = renderer.inspect('other-pack'); return p == nil and type(e) == 'string'")
                .eval()
                .unwrap();
            assert!(foreign_denied);
            let standalone_denied: bool = lua
                .load("local p, e = renderer.inspect('standalone-pack'); return p == nil and type(e) == 'string'")
                .eval()
                .unwrap();
            assert!(standalone_denied);

            // Mod may select only its own pack.
            let refresh_discovery: bool = lua
                .load(
                    "local r, e = renderer.refresh(); assert(r, e); return r.pendingAction == nil",
                )
                .eval()
                .unwrap();
            assert!(refresh_discovery);
            let own_select: String = lua
                .load(
                    "local s, e = renderer.select('own-pack'); assert(s, e); return s.pendingPack",
                )
                .eval()
                .unwrap();
            assert_eq!(own_select, "own-pack");
            let foreign_select: bool = lua
                .load("local s, e = renderer.select('other-pack'); return s == nil and type(e) == 'string' and string.find(e, 'not owned') ~= nil")
                .eval()
                .unwrap();
            assert!(foreign_select);
            let standalone_select: bool = lua
                .load("local s, e = renderer.select('standalone-pack'); return s == nil and type(e) == 'string'")
                .eval()
                .unwrap();
            assert!(standalone_select);

            // Present the pending own generation, then reload own is allowed.
            runtime::on_present_before(0);
            let (active, reload_pending): (String, String) = lua
                .load("local s = renderer.status(); assert(s.activePack == 'own-pack', tostring(s.activePack)); local r, e = renderer.reload(); assert(r, e); return s.activePack, r.pendingAction")
                .eval()
                .unwrap();
            assert_eq!(active, "own-pack");
            assert_eq!(reload_pending, "reload");
            runtime::on_present_before(0);

            // select(nil) clears the mod's own active pack.
            let cleared: bool = lua
                .load("local s = renderer.status(); assert(s.activePack == 'own-pack', tostring(s.activePack)); local r, e = renderer.select(); assert(r, e); return r.pendingAction == 'select'")
                .eval()
                .unwrap();
            assert!(cleared);
            runtime::on_present_before(0);
            let active_none: bool = lua
                .load("local s = renderer.status(); return s.activePack == nil and s.pendingAction == nil")
                .eval()
                .unwrap();
            assert!(active_none);

            // A host-selected foreign pack cannot be cleared/reloaded/refreshed by this mod.
            runtime::select_pack(None, Some("other-pack")).unwrap();
            runtime::on_present_before(0);
            let foreign_active: bool = lua
                .load("local s = renderer.status(); return s.activePack == 'other-pack' and s.activeOwner == 'test.renderer.other'")
                .eval()
                .unwrap();
            assert!(foreign_active);
            let denials: bool = lua
                .load("local c, ce = renderer.select(nil); local r, re = renderer.reload(); local f, fe = renderer.refresh(); return c == nil and type(ce) == 'string' and r == nil and type(re) == 'string' and f == nil and type(fe) == 'string'")
                .eval()
                .unwrap();
            assert!(denials);
            // A mod may still activate its own pack while another pack is active.
            let own_replace: bool = lua
                .load("local s, e = renderer.select('own-pack'); assert(s, e); return s.pendingPack == 'own-pack'")
                .eval()
                .unwrap();
            assert!(own_replace);
            runtime::on_present_before(0);
            let replaced: bool = lua
                .load("local s = renderer.status(); return s.activePack == 'own-pack' and s.activeOwner == 'test.renderer.own'")
                .eval()
                .unwrap();
            assert!(replaced);

            // programs(filter) validates its table and projects the catalogue page.
            let page_ok: bool = lua
                .load("local p, e = renderer.programs({offset = 0, limit = 10}); assert(p, e); return p.total == 0 and p.limit == 10")
                .eval()
                .unwrap();
            assert!(page_ok);
            let bad_limit: bool = lua
                .load("local p, e = renderer.programs({limit = 0}); return p == nil and type(e) == 'string'")
                .eval()
                .unwrap();
            assert!(bad_limit);
            let max_limit: bool = lua
                .load("local p, e = renderer.programs({limit = 4096}); assert(p, e); return p.limit == 4096")
                .eval()
                .unwrap();
            assert!(max_limit);
            let over_limit: bool = lua
                .load("local p, e = renderer.programs({limit = 4097}); return p == nil and type(e) == 'string' and e:find('4096', 1, true) ~= nil")
                .eval()
                .unwrap();
            assert!(over_limit);
            let errors_ok: bool = lua
                .load("local r = renderer.errors(); return type(r) == 'table' and type(r.errors) == 'table'")
                .eval()
                .unwrap();
            assert!(errors_ok);
        });
    }

    #[test]
    fn host_renderer_table_is_admin_scoped() {
        let fx = Fixture::new();
        let target = ps_min();
        let (_, hlsl) = write_pack(&fx.standalone, "host-pack", &target);
        seed_cache(&fx.data_root, "host-pack", &hlsl);
        let core = fx.core();
        let lua = Lua::new();
        let api = build_host_renderer_api(&lua).unwrap();
        lua.globals().set("renderer", api).unwrap();
        with_test_core(core, || {
            let selected: String = lua
                .load(
                    "local s, e = renderer.select('host-pack'); assert(s, e); return s.pendingPack",
                )
                .eval()
                .unwrap();
            assert_eq!(selected, "host-pack");
            runtime::on_present_before(0);
            let inspected: String = lua
                .load("local p, e = renderer.inspect('host-pack'); assert(p, e); return p.status")
                .eval()
                .unwrap();
            assert_eq!(inspected, "loaded");
        });
    }
}
