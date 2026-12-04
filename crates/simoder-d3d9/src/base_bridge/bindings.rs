#![forbid(unsafe_code)]

//! Private `__simoder_base` capability table bindings exposed exclusively to `Simoder-Base`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use mlua::serde::SerializeOptions;
use mlua::{Lua, LuaSerdeExt, Table, Value};
use parking_lot::Mutex;
use serde::Serialize;
use simoder_mods::{KeyChord, KeybindContext, KeybindDescriptor, UiNode, UiPatchDescriptor};
use simoder_scripting::localization::{
    ModLocalizationCatalog, ModLocalizationConfig, ResolvedText, StagedLocaleFile,
};

use super::{ModsActionBackend, ReloadDraftSlot, UiStateHost};
use crate::app_windows::AppWindowSpec;

const SERDE_NIL_OPTIONS: SerializeOptions = SerializeOptions::new().serialize_none_to_null(false);

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct LuaActionResult {
    ok: bool,
    error: Option<String>,
}

fn action_result_to_lua(lua: &Lua, res: Result<(), String>) -> mlua::Result<Value> {
    let dto = match res {
        Ok(()) => LuaActionResult {
            ok: true,
            error: None,
        },
        Err(err) => LuaActionResult {
            ok: false,
            error: Some(err),
        },
    };
    lua.to_value_with(&dto, SERDE_NIL_OPTIONS)
}

pub(super) type ModCatalogMap =
    Arc<Mutex<BTreeMap<String, (PathBuf, String, ModLocalizationCatalog)>>>;

pub(super) fn load_mod_catalog(
    mod_id: &str,
    mod_dir: &Path,
    game_locale: &str,
) -> Result<ModLocalizationCatalog, String> {
    let locs_dir = mod_dir.join("locs");
    let mut files_owned: Vec<(String, String, Vec<u8>)> = Vec::new();
    if locs_dir.is_dir() {
        let entries = fs::read_dir(&locs_dir)
            .map_err(|e| format!("failed reading '{}': {e}", locs_dir.display()))?;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("toon") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let bytes =
                fs::read(&path).map_err(|e| format!("failed reading '{}': {e}", path.display()))?;
            files_owned.push((stem.to_string(), format!("locs/{stem}.toon"), bytes));
        }
    }
    let staged: Vec<StagedLocaleFile<'_>> = files_owned
        .iter()
        .map(|(loc, rel, bytes)| StagedLocaleFile {
            locale: loc.as_str(),
            relative_path: rel.as_str(),
            bytes: bytes.as_slice(),
        })
        .collect();
    let config = ModLocalizationConfig {
        mod_id: mod_id.to_string(),
        game_locale: game_locale.to_string(),
        author_fallbacks: Vec::new(),
        mod_default: "en".to_string(),
    };
    ModLocalizationCatalog::load(&config, &staged, 1).map_err(|e| e.to_string())
}

pub(super) fn install_private_host_table(
    lua: &Lua,
    runtime: Arc<dyn UiStateHost>,
    backend: Arc<dyn ModsActionBackend>,
    catalogs: ModCatalogMap,
    allow_external_effects: bool,
    reload_draft: ReloadDraftSlot,
) -> Result<(), String> {
    let host = lua.create_table().map_err(|e| e.to_string())?;

    let values = lua.create_table().map_err(|e| e.to_string())?;
    values
        .set(
            "validate",
            lua.create_function(|_, (wire, _schema): (Value, Value)| Ok(wire))
                .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    values
        .set(
            "wire",
            lua.create_function(|_, val: Value| Ok(val))
                .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    host.set("values", values).map_err(|e| e.to_string())?;

    let tasks = lua.create_table().map_err(|e| e.to_string())?;
    tasks
        .set(
            "poll",
            lua.create_function(|_, _h: Value| Ok(Value::Nil))
                .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    tasks
        .set(
            "cancel",
            lua.create_function(|_, _h: Value| Ok((Value::Nil, "Unsupported")))
                .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    tasks
        .set(
            "observe",
            lua.create_function(|_, (_h, _cb): (Value, Value)| Ok("noop"))
                .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    tasks
        .set(
            "await",
            lua.create_function(|_, _h: Value| Ok((Value::Nil, "CoroutineNotRegistered")))
                .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    host.set("tasks", tasks).map_err(|e| e.to_string())?;

    let lifecycle = lua.create_table().map_err(|e| e.to_string())?;
    lifecycle
        .set(
            "snapshot",
            lua.create_function(|lua, ()| {
                let tbl = lua.create_table()?;
                tbl.set("epoch", "1")?;
                tbl.set("sequence", "1")?;
                Ok(tbl)
            })
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    lifecycle
        .set(
            "subscribe",
            lua.create_function(|_, _cb: Value| Ok("noop"))
                .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    host.set("lifecycle", lifecycle)
        .map_err(|e| e.to_string())?;

    let registry = lua.create_table().map_err(|e| e.to_string())?;
    registry
        .set(
            "descriptors",
            lua.create_function(|lua, ()| Ok((lua.create_table()?, 2i32)))
                .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    host.set("registry", registry).map_err(|e| e.to_string())?;

    let rt_tbl = lua.create_table().map_err(|e| e.to_string())?;
    rt_tbl
        .set(
            "run",
            lua.create_function(|_, _cb: Value| Ok("noop"))
                .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    rt_tbl
        .set(
            "request",
            lua.create_function(|_, (_m, _v): (Value, Value)| Ok((Value::Nil, "Unavailable")))
                .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    rt_tbl
        .set(
            "observeSession",
            lua.create_function(|_, (_t, _g, _l): (Value, Value, Value)| {
                Ok((Value::Nil, "Unavailable"))
            })
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    host.set("runtime", rt_tbl).map_err(|e| e.to_string())?;

    let ui_tbl = lua.create_table().map_err(|e| e.to_string())?;
    let rt_obs = runtime.clone();
    ui_tbl
        .set(
            "observeViews",
            lua.create_function(move |lua, ()| {
                lua.to_value_with(&rt_obs.get_ui_observation(), SERDE_NIL_OPTIONS)
            })
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    let rt_commit = runtime.clone();
    let patch_reload = reload_draft.clone();
    ui_tbl
        .set(
            "commitPatches",
            lua.create_function(move |lua, (rev, patches_val): (u64, Value)| {
                let patches: Vec<UiPatchDescriptor> = match &patches_val {
                    Value::Nil => Vec::new(),
                    Value::Table(t)
                        if t.raw_len() == 0 && t.pairs::<Value, Value>().next().is_none() =>
                    {
                        Vec::new()
                    }
                    _ => {
                        let mut raw_val: serde_json::Value = lua.from_value(patches_val)?;
                        normalize_empty_array_collections(&mut raw_val);
                        serde_json::from_value(raw_val).map_err(mlua::Error::external)?
                    }
                };
                if let Some(draft) = patch_reload.lock().as_mut() {
                    draft.ui_patches = Some((rev, patches));
                    return Ok(rev);
                }
                rt_commit
                    .commit_composed_ui_patches(rev, patches)
                    .map_err(mlua::Error::runtime)
            })
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    let rt_poll = runtime.clone();
    ui_tbl
        .set(
            "pollEvents",
            lua.create_function(move |lua, ()| {
                lua.to_value_with(&rt_poll.drain_ui_events(), SERDE_NIL_OPTIONS)
            })
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    let rt_has_layout = runtime.clone();
    ui_tbl
        .set(
            "hasGameLayout",
            lua.create_function(move |_, reference: String| {
                Ok(rt_has_layout.resolve_game_layout(&reference).is_some())
            })
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    let rt_list_layouts = runtime.clone();
    ui_tbl
        .set(
            "listGameLayouts",
            lua.create_function(move |lua, ()| {
                lua.to_value_with(&rt_list_layouts.list_game_layouts(), SERDE_NIL_OPTIONS)
            })
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    host.set("ui", ui_tbl).map_err(|e| e.to_string())?;

    install_windows_bindings(lua, &host, &runtime, allow_external_effects, reload_draft)?;
    install_i18n_bindings(lua, &host, &runtime, catalogs)?;
    install_mods_bindings(lua, &host, &backend)?;
    install_keybinds_bindings(lua, &host, &backend)?;
    if allow_external_effects {
        install_net_and_system_bindings(lua, &host)?;
    }

    lua.globals()
        .set("__simoder_base", host)
        .map_err(|e| e.to_string())
}

fn install_mods_bindings(
    lua: &Lua,
    host: &Table,
    backend: &Arc<dyn ModsActionBackend>,
) -> Result<(), String> {
    let mods_tbl = lua.create_table().map_err(|e| e.to_string())?;
    let b_list = backend.clone();
    mods_tbl
        .set(
            "list",
            lua.create_function(move |lua, ()| {
                lua.to_value_with(&b_list.list_mods(), SERDE_NIL_OPTIONS)
            })
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    let b_approve = backend.clone();
    mods_tbl
        .set(
            "approveNative",
            lua.create_function(move |lua, (mod_id, sha256): (String, String)| {
                action_result_to_lua(lua, b_approve.approve_native(&mod_id, &sha256))
            })
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    let b_deny = backend.clone();
    mods_tbl
        .set(
            "denyNative",
            lua.create_function(move |lua, (mod_id, sha256): (String, String)| {
                action_result_to_lua(lua, b_deny.deny_native(&mod_id, &sha256))
            })
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    let b_revoke = backend.clone();
    mods_tbl
        .set(
            "revokeNative",
            lua.create_function(move |lua, mod_id: String| {
                action_result_to_lua(lua, b_revoke.revoke_native(&mod_id))
            })
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    let b_toggle = backend.clone();
    mods_tbl
        .set(
            "setEnabled",
            lua.create_function(move |lua, (mod_id, enabled): (String, bool)| {
                action_result_to_lua(lua, b_toggle.set_enabled(&mod_id, enabled))
            })
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    let b_reg_get = backend.clone();
    mods_tbl
        .set(
            "getRegionMods",
            lua.create_function(move |lua, region_id: String| {
                lua.to_value_with(&b_reg_get.get_region_mods(&region_id), SERDE_NIL_OPTIONS)
            })
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    let b_reg_set = backend.clone();
    mods_tbl
        .set(
            "setRegionModEnabled",
            lua.create_function(
                move |lua, (region_id, mod_id, enabled): (String, String, bool)| {
                    action_result_to_lua(
                        lua,
                        b_reg_set.set_region_mod_enabled(&region_id, &mod_id, enabled),
                    )
                },
            )
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    mods_tbl
        .set(
            "extractZip",
            lua.create_function(|lua, (zip_path, target_dir): (String, String)| {
                let res =
                    crate::net::extract_zip_archive(Path::new(&zip_path), Path::new(&target_dir));
                let tbl = lua.create_table()?;
                match res {
                    Ok(count) => {
                        tbl.set("ok", true)?;
                        tbl.set("count", count)?;
                    }
                    Err(err) => {
                        tbl.set("ok", false)?;
                        tbl.set("error", err)?;
                    }
                }
                Ok(tbl)
            })
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    host.set("mods", mods_tbl).map_err(|e| e.to_string())
}

fn install_keybinds_bindings(
    lua: &Lua,
    host: &Table,
    backend: &Arc<dyn ModsActionBackend>,
) -> Result<(), String> {
    let keybinds_tbl = lua.create_table().map_err(|e| e.to_string())?;
    let b_kb_list = backend.clone();
    keybinds_tbl
        .set(
            "list",
            lua.create_function(move |lua, ()| {
                lua.to_value_with(&b_kb_list.list_keybinds(), SERDE_NIL_OPTIONS)
            })
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    let b_kb_reg = backend.clone();
    keybinds_tbl
        .set(
            "register",
            lua.create_function(move |lua, spec: Table| {
                let res = (|| -> Result<String, String> {
                    let owner_mod_id: String = spec
                        .get("modId")
                        .map_err(|e| format!("keybinds.register requires modId: {e}"))?;
                    let action_id: String = spec
                        .get("id")
                        .map_err(|e| format!("keybinds.register requires id: {e}"))?;
                    let title: String = spec
                        .get("title")
                        .map_err(|e| format!("keybinds.register requires title: {e}"))?;
                    let description: String = spec.get("description").unwrap_or_default();
                    let context_raw: String =
                        spec.get("context").unwrap_or_else(|_| "global".to_string());
                    let default_raw: Option<String> = spec.get("defaultKey").ok();
                    let default_chord = match default_raw
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        Some(raw) => Some(KeyChord::parse(raw)?),
                        None => None,
                    };
                    let desc = KeybindDescriptor {
                        owner_mod_id,
                        action_id,
                        title,
                        description,
                        context: KeybindContext::parse(&context_raw)?,
                        default_chord,
                    };
                    b_kb_reg.register_keybind(desc)
                })();
                let tbl = lua.create_table()?;
                match res {
                    Ok(id) => {
                        tbl.set("ok", true)?;
                        tbl.set("id", id)?;
                    }
                    Err(err) => {
                        tbl.set("ok", false)?;
                        tbl.set("error", err)?;
                    }
                }
                Ok(tbl)
            })
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    let b_kb_rebind = backend.clone();
    keybinds_tbl
        .set(
            "rebind",
            lua.create_function(move |lua, (id, chord): (String, Option<String>)| {
                let res = b_kb_rebind
                    .rebind_keybind(&id, chord.as_deref())
                    .map(|_| ());
                action_result_to_lua(lua, res)
            })
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    let b_kb_reset = backend.clone();
    keybinds_tbl
        .set(
            "reset",
            lua.create_function(move |lua, id: String| {
                action_result_to_lua(lua, b_kb_reset.reset_keybind(&id))
            })
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    host.set("keybinds", keybinds_tbl)
        .map_err(|e| e.to_string())
}

fn install_net_and_system_bindings(lua: &Lua, host: &Table) -> Result<(), String> {
    let net_tbl = lua.create_table().map_err(|e| e.to_string())?;
    net_tbl
        .set(
            "getJson",
            lua.create_function(|lua, url: String| {
                let res = crate::net::get_json(&url);
                let tbl = lua.create_table()?;
                match res {
                    Ok(json) => {
                        tbl.set("ok", true)?;
                        tbl.set("body", json)?;
                    }
                    Err(err) => {
                        tbl.set("ok", false)?;
                        tbl.set("error", err)?;
                    }
                }
                Ok(tbl)
            })
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    net_tbl
        .set(
            "downloadFile",
            lua.create_function(|lua, (url, dest_path): (String, String)| {
                let res = crate::net::download_file(&url, Path::new(&dest_path), |_cur, _tot| {});
                let tbl = lua.create_table()?;
                match res {
                    Ok(()) => {
                        tbl.set("ok", true)?;
                    }
                    Err(err) => {
                        tbl.set("ok", false)?;
                        tbl.set("error", err)?;
                    }
                }
                Ok(tbl)
            })
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    host.set("net", net_tbl).map_err(|e| e.to_string())?;

    let sys_tbl = lua.create_table().map_err(|e| e.to_string())?;
    sys_tbl
        .set(
            "openUrl",
            lua.create_function(|_, url: String| {
                #[cfg(all(windows, not(test)))]
                {
                    crate::win32_native::open_url_in_browser(&url);
                }
                #[cfg(any(not(windows), test))]
                {
                    let _ = url;
                }
                Ok(true)
            })
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    sys_tbl
        .set(
            "copyToClipboard",
            lua.create_function(|_, text: String| {
                #[cfg(all(windows, not(test)))]
                {
                    match crate::win32_native::copy_text_to_clipboard(&text) {
                        Ok(()) => Ok((true, Option::<String>::None)),
                        Err(err) => Ok((false, Some(err))),
                    }
                }
                #[cfg(any(not(windows), test))]
                {
                    let _ = text;
                    Ok((true, Option::<String>::None))
                }
            })
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    host.set("system", sys_tbl).map_err(|e| e.to_string())
}

fn install_windows_bindings(
    lua: &Lua,
    host: &Table,
    runtime: &Arc<dyn UiStateHost>,
    allow_external_effects: bool,
    reload_draft: ReloadDraftSlot,
) -> Result<(), String> {
    let win_tbl = lua.create_table().map_err(|e| e.to_string())?;
    win_tbl
        .set("supportsFrame", true)
        .map_err(|e| e.to_string())?;
    win_tbl.set(
        "invokeDevUi",
        lua.create_function(move |_, (owner, window, mod_id, command): (String, String, String, String)| {
            if !allow_external_effects {
                return Ok("unavailable");
            }
            Ok(crate::app_windows::invoke_app_window_dev_ui(&owner, &window, &mod_id, &command))
        }).map_err(|e| e.to_string())?,
    ).map_err(|e| e.to_string())?;
    let rt_open = runtime.clone();
    let open_reload = reload_draft.clone();
    win_tbl
        .set(
            "open",
            lua.create_function(move |lua, spec: Table| {
                let window_id: String = spec.get("windowId")?;
                let owner_mod_id: String = spec.get("ownerModId")?;
                let owner_generation: u64 = spec.get("ownerGeneration")?;
                let title: String = spec.get("title").unwrap_or_else(|_| window_id.clone());
                let width: u32 = spec.get("width").unwrap_or(960);
                let height: u32 = spec.get("height").unwrap_or(640);
                let min_width: u32 = spec.get("minWidth").unwrap_or(520);
                let min_height: u32 = spec.get("minHeight").unwrap_or(340);
                let frame: Option<crate::app_windows::AppWindowFrame> =
                    lua.from_value(spec.get::<Value>("frame")?)?;
                if frame
                    .as_ref()
                    .is_some_and(|frame| frame.close_action.trim().is_empty())
                {
                    return Err(mlua::Error::runtime("window frame requires a close action"));
                }
                let revision: u64 = spec.get("revision").unwrap_or(1);
                let node_val: Value = spec.get("node")?;
                let mut raw_json: serde_json::Value = lua.from_value(node_val)?;
                normalize_empty_array_collections(&mut raw_json);
                let node = UiNode::from_value(raw_json).map_err(mlua::Error::runtime)?;
                let spec = AppWindowSpec {
                        window_id,
                        owner_mod_id,
                        owner_generation,
                        title,
                        width,
                        height,
                        min_width,
                        min_height,
                        frame,
                        revision,
                        node,
                };
                if let Some(draft) = open_reload.lock().as_mut() {
                    if spec.owner_mod_id != draft.owner || spec.owner_generation != draft.generation {
                        return Err(mlua::Error::runtime("stale window owner during reload"));
                    }
                    draft.windows.insert(spec.window_id.clone(), spec);
                    Ok(revision)
                } else {
                    rt_open.upsert_app_window(spec).map_err(mlua::Error::runtime)
                }
            })
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    let rt_close = runtime.clone();
    let close_reload = reload_draft.clone();
    win_tbl
        .set(
            "close",
            lua.create_function(move |_, (owner_mod_id, window_id): (String, String)| {
                if let Some(draft) = close_reload.lock().as_mut() {
                    return Ok(draft.owner == owner_mod_id && draft.windows.remove(&window_id).is_some());
                }
                Ok(rt_close.close_app_window(&owner_mod_id, &window_id))
            })
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    let rt_close_mod = runtime.clone();
    win_tbl
        .set(
            "closeMod",
            lua.create_function(move |_, owner_mod_id: String| {
                Ok(rt_close_mod.close_mod_app_windows(&owner_mod_id))
            })
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    let rt_poll = runtime.clone();
    win_tbl
        .set(
            "pollEvents",
            lua.create_function(move |lua, ()| {
                lua.to_value_with(&rt_poll.drain_app_window_events(), SERDE_NIL_OPTIONS)
            })
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    host.set("windows", win_tbl).map_err(|e| e.to_string())
}

fn install_i18n_bindings(
    lua: &Lua,
    host: &Table,
    runtime: &Arc<dyn UiStateHost>,
    catalogs: ModCatalogMap,
) -> Result<(), String> {
    let i18n_tbl = lua.create_table().map_err(|e| e.to_string())?;
    let rt_loc = runtime.clone();
    i18n_tbl
        .set(
            "locale",
            lua.create_function(move |_, ()| Ok(rt_loc.get_ui_observation().locale))
                .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    let rt_res = runtime.clone();
    i18n_tbl
        .set(
            "resolve",
            lua.create_function(move |_, (mod_id, key): (String, String)| {
                let loc = rt_res.get_ui_observation().locale;
                let mut guard = catalogs.lock();
                let Some((dir, cached_loc, cat)) = guard.get_mut(&mod_id) else {
                    return Ok(key);
                };
                if *cached_loc != loc
                    && let Ok(updated) = load_mod_catalog(&mod_id, dir, &loc)
                {
                    *cached_loc = loc;
                    *cat = updated;
                }
                Ok(match cat.resolve(&key) {
                    ResolvedText::Found { text, .. } => text.to_string(),
                    ResolvedText::MissingDiagnostic(_) => key,
                })
            })
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    host.set("i18n", i18n_tbl).map_err(|e| e.to_string())
}

/// Convert empty Luau tables (`{}`) on known array-typed UI fields into JSON arrays (`[]`).
fn normalize_empty_array_collections(val: &mut serde_json::Value) {
    const ARRAY_KEYS: &[&str] = &[
        "children",
        "options",
        "states",
        "tabs",
        "columns",
        "rows",
        "cells",
        "layoutRefs",
        "slides",
    ];
    match val {
        serde_json::Value::Object(map) => {
            for (k, v) in map.iter_mut() {
                if ARRAY_KEYS.contains(&k.as_str())
                    && let serde_json::Value::Object(inner) = v
                    && inner.is_empty()
                {
                    *v = serde_json::Value::Array(Vec::new());
                    continue;
                }
                normalize_empty_array_collections(v);
            }
        }
        serde_json::Value::Array(arr) => {
            for item in arr.iter_mut() {
                normalize_empty_array_collections(item);
            }
        }
        _ => {}
    }
}
