#![forbid(unsafe_code)]

//! Private `__simoder_base` capability table bindings exposed exclusively to `Simoder-Base`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use mlua::serde::SerializeOptions;
use mlua::{Function, Lua, LuaSerdeExt, Table, Value};
use parking_lot::Mutex;
use serde::Serialize;
use simoder_mods::{KeyChord, KeybindContext, KeybindDescriptor, UiNode, UiPatchDescriptor};
use simoder_scripting::engine_events::{
    DeferredEngineEvents, ENGINE_EVENT_API_VERSION, EngineEventId, EngineEventPayload,
    supported_engine_event,
};
use simoder_scripting::localization::{
    ModLocalizationCatalog, ModLocalizationConfig, ResolvedText, StagedLocaleFile,
    missing_translation_marker,
};

use super::{ModsActionBackend, ReloadDraftSlot, UiStateHost};
use crate::app_windows::AppWindowSpec;

const SERDE_NIL_OPTIONS: SerializeOptions = SerializeOptions::new()
    .serialize_none_to_null(false)
    .serialize_unit_to_null(false);

#[cfg(test)]
#[test]
fn serde_options_keep_none_and_unit_as_lua_nil() {
    let lua = mlua::Lua::new();
    let none: Option<()> = None;
    let none_value = lua
        .to_value_with(&none, SERDE_NIL_OPTIONS)
        .expect("none serializes");
    assert!(matches!(none_value, mlua::Value::Nil));
    let unit_value = lua
        .to_value_with(&(), SERDE_NIL_OPTIONS)
        .expect("unit serializes");
    assert!(matches!(unit_value, mlua::Value::Nil));
}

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

/// Host-owned registry of `Simoder-Base` engine-event Lua handlers (semantic IDs only).
///
/// Subscriptions belong to one Base VM. The host dispatches them in registration order
/// during its normal game thread turn.
pub(super) struct EngineEventLuauRegistry {
    state: Mutex<EngineSubscriptions>,
}

/// Identity bound into a frozen engine capability for its lifetime.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum EngineOwner {
    Base,
    Mod(String, u64),
}

#[derive(Default)]
struct EngineSubscriptions {
    admitted: BTreeSet<EngineOwner>,
    events: DeferredEngineEvents<EngineOwner, Function>,
}

impl EngineEventLuauRegistry {
    /// Create an empty registry.
    pub(super) fn new() -> Self {
        Self {
            state: Mutex::new(EngineSubscriptions::default()),
        }
    }

    /// Retain `handler` for the validated semantic `event` and return an owner-checked token.
    fn subscribe(
        &self,
        owner: EngineOwner,
        event: EngineEventId,
        handler: Function,
    ) -> mlua::Result<u64> {
        let mut state = self.state.lock();
        if owner != EngineOwner::Base && !state.admitted.contains(&owner) {
            return Err(mlua::Error::runtime("stale engine subscription owner"));
        }
        state
            .events
            .subscribe_script(owner, event, handler)
            .map_err(mlua::Error::runtime)
    }

    /// Remove the subscription bound to `token`, returning `true` when it existed.
    fn unsubscribe(&self, owner: &EngineOwner, token: u64) -> bool {
        self.state.lock().events.unsubscribe_script(owner, token)
    }

    /// Admit a mod candidate while its initializer runs on the Base VM lane.
    pub(super) fn begin(&self, mod_id: &str, generation: u64) -> Result<(), String> {
        if self
            .state
            .lock()
            .admitted
            .insert(EngineOwner::Mod(mod_id.into(), generation))
        {
            Ok(())
        } else {
            Err(format!(
                "engine generation {generation} already registered for '{mod_id}'"
            ))
        }
    }

    /// Retire the rejected candidate or the generations replaced by a successful candidate.
    pub(super) fn finish(&self, mod_id: &str, generation: u64, published: bool) {
        self.retire(|owner| {
            matches!(owner, EngineOwner::Mod(id, owner_generation)
            if id == mod_id && (*owner_generation == generation) != published)
        });
    }

    /// Revoke all generations and callbacks for a disabled mod.
    pub(super) fn revoke(&self, mod_id: &str) {
        self.retire(|owner| matches!(owner, EngineOwner::Mod(id, _) if id == mod_id));
    }

    /// Return `true` when `owner` is `Base` or an admitted, non-revoked mod generation.
    pub(super) fn is_admitted(&self, owner: &EngineOwner) -> bool {
        *owner == EngineOwner::Base || self.state.lock().admitted.contains(owner)
    }

    /// Retire capability identities together with the handlers they own.
    fn retire(&self, matches: impl Fn(&EngineOwner) -> bool) {
        let mut state = self.state.lock();
        state.admitted.retain(|owner| !matches(owner));
        state.events.retain(|owner| !matches(owner));
    }

    /// Return the number of retained subscriptions for tests.
    #[cfg(test)]
    pub(super) fn subscription_count(&self) -> usize {
        self.state.lock().events.subscription_count()
    }

    /// Queue a typed event for its current subscribers, returning false on a full queue.
    pub(super) fn enqueue(&self, payload: EngineEventPayload) -> bool {
        self.state.lock().events.enqueue(payload)
    }

    /// Run pending callbacks on the Base VM lane within a shared per-turn deadline.
    ///
    /// At least one queued delivery is always processed: a loaded host can deschedule this lane
    /// for longer than `SCHEDULER_SOFT_CYCLE_BUDGET_MS`, and a turn that returned having
    /// delivered nothing would starve the queue for that whole turn.
    pub(super) fn drain(&self, lua: &Lua) -> mlua::Result<Vec<String>> {
        use simoder_scripting::config::{
            DEFAULT_CALLBACK_BUDGET_MS, SCHEDULER_SOFT_CYCLE_BUDGET_MS,
        };
        use std::time::{Duration, Instant};

        let callback_budget = Duration::from_millis(u64::from(DEFAULT_CALLBACK_BUDGET_MS));
        let turn_deadline = Instant::now() + Duration::from_millis(SCHEDULER_SOFT_CYCLE_BUDGET_MS);
        let mut delivered = 0usize;
        let mut errors = Vec::new();
        while delivered == 0 || Instant::now() < turn_deadline {
            let delivery = self.state.lock().events.next_delivery();
            let Some(delivery) = delivery else { break };
            delivered += 1;
            let simoder_scripting::DeferredEngineDelivery {
                payload,
                token,
                owner,
                callback,
            } = delivery;
            let value = lua.to_value_with(&payload, SERDE_NIL_OPTIONS)?;
            // Cap a callback by what is left of the turn, but never hand it a deadline that has
            // already elapsed: the guaranteed first delivery may start after the soft budget.
            let now = Instant::now();
            let per_callback = now + callback_budget;
            let deadline = if turn_deadline > now {
                turn_deadline.min(per_callback)
            } else {
                per_callback
            };
            lua.set_interrupt(move |_| {
                if Instant::now() >= deadline {
                    Err(mlua::Error::runtime(
                        "engine callback exceeded its execution budget",
                    ))
                } else {
                    Ok(mlua::VmState::Continue)
                }
            });
            let result = callback.call::<()>(value);
            lua.remove_interrupt();
            if let Err(error) = result {
                errors.push(format!(
                    "{} subscription {token} ({owner:?}): {error}",
                    payload.event_id().as_str()
                ));
            }
        }
        Ok(errors)
    }

    #[cfg(test)]
    fn dispatch(&self, lua: &Lua, payload: &EngineEventPayload) -> mlua::Result<Vec<String>> {
        assert!(self.enqueue(*payload));
        self.drain(lua)
    }
}

/// Install the frozen `engine` capability table (`subscribe` / `unsubscribe` / `events`).
fn install_engine_bindings(
    lua: &Lua,
    host: &Table,
    registry: &Arc<EngineEventLuauRegistry>,
    allow_external_effects: bool,
    reload_draft: ReloadDraftSlot,
) -> Result<(), String> {
    let engine = build_engine_api(
        lua,
        registry,
        EngineOwner::Base,
        |_| true,
        allow_external_effects,
        reload_draft,
    )
    .map_err(|e| e.to_string())?;
    host.set("engine", engine).map_err(|e| e.to_string())
}

/// Record a region-environment selection change in the shared diagnostic log.
///
/// Selection is the only input that switches native seams between the stock `2048 m` path and a
/// custom profile, so it must be auditable from `simoder/logs` alone; without this line an
/// activation is invisible unless the selecting mod happens to log on its own channel.
#[cfg(all(windows, not(test)))]
fn log_region_selection(message: &str) {
    crate::win32_loader::emit_log(
        simoder_core::LogLevel::Info,
        simoder_core::LogSourceType::Loader,
        "simoder.region_engine",
        message,
    );
}

/// Record a region-environment selection change in the shared diagnostic log.
#[cfg(any(not(windows), test))]
fn log_region_selection(_message: &str) {}

/// Registry owner key for one engine capability (`"__base"` for Base, the mod id otherwise).
///
/// The region registry keys profiles by owner string, so capability identity and registry
/// ownership must use the same mapping for selection checks to be meaningful.
fn region_owner_key(owner: &EngineOwner) -> &str {
    match owner {
        EngineOwner::Base => crate::hooks::BASE_OWNER_ID,
        EngineOwner::Mod(mod_id, _) => mod_id.as_str(),
    }
}

/// Whether `owner` may select `environment_id`: Base may select any, a mod only what it owns.
fn owns_region_environment(owner: &EngineOwner, environment_id: u64) -> bool {
    if matches!(owner, EngineOwner::Base) {
        return true;
    }
    crate::region_engine::global_region_registry()
        .owner_profiles(region_owner_key(owner))
        .iter()
        .any(|(registered_id, _)| *registered_id == environment_id)
}

/// Create a frozen engine capability bound to one owner and a host availability check.
pub(super) fn build_engine_api(
    lua: &Lua,
    registry: &Arc<EngineEventLuauRegistry>,
    owner: EngineOwner,
    supports: fn(EngineEventId) -> bool,
    allow_external_effects: bool,
    reload_draft: ReloadDraftSlot,
) -> mlua::Result<Table> {
    let engine = lua.create_table()?;
    engine.set("version", ENGINE_EVENT_API_VERSION)?;
    let reg_sub = Arc::downgrade(registry);
    let subscriber = owner.clone();
    engine.set(
        "subscribe",
        lua.create_function(move |_, (event_id, handler): (String, Function)| {
            let id = supported_engine_event(&event_id, supports).map_err(mlua::Error::runtime)?;
            let registry = reg_sub
                .upgrade()
                .ok_or_else(|| mlua::Error::runtime("engine subscription host retired"))?;
            registry.subscribe(subscriber.clone(), id, handler)
        })?,
    )?;
    let reg_unsub = Arc::downgrade(registry);
    let unsub_owner = owner.clone();
    engine.set(
        "unsubscribe",
        lua.create_function(move |_, token: u64| {
            Ok(reg_unsub
                .upgrade()
                .is_some_and(|registry| registry.unsubscribe(&unsub_owner, token)))
        })?,
    )?;
    engine.set(
        "events",
        lua.create_function(move |lua, ()| {
            let ids = simoder_scripting::engine_events::all_engine_event_ids()
                .iter()
                .copied()
                .filter(|id| supports(*id))
                .map(|id| id.as_str())
                .collect::<Vec<_>>();
            lua.to_value(&ids)
        })?,
    )?;
    let reg_region = Arc::downgrade(registry);
    let region_owner = owner.clone();
    let draft_for_register = reload_draft.clone();
    engine.set(
        "registerRegionEnvironment",
        lua.create_function(
            move |_,
                  (env_id, side_meters, eco_side, f0_side, physics_face, control_rt_side): (
                u64,
                u32,
                u32,
                u32,
                u32,
                u32,
            )| {
                let profile = crate::region_engine::CityDimensionProfile::new(
                    side_meters,
                    eco_side,
                    f0_side,
                    physics_face,
                    control_rt_side,
                )
                .map_err(mlua::Error::runtime)?;
                let reg = reg_region
                    .upgrade()
                    .ok_or_else(|| mlua::Error::runtime("engine subscription host retired"))?;
                if !reg.is_admitted(&region_owner) {
                    return Err(mlua::Error::runtime(
                        "stale mod cannot register region environments",
                    ));
                }
                let mut draft = draft_for_register.lock();
                if let Some(draft) = draft.as_mut() {
                    if !matches!(&region_owner, EngineOwner::Mod(id, generation)
                        if *id == draft.owner && *generation == draft.generation)
                    {
                        return Err(mlua::Error::runtime(
                            "stale region environment owner during reload",
                        ));
                    }
                    match draft
                        .region_environments
                        .iter_mut()
                        .find(|(id, _)| *id == env_id)
                    {
                        Some(slot) => slot.1 = profile,
                        None => draft.region_environments.push((env_id, profile)),
                    }
                    return Ok(true);
                }
                drop(draft);
                if !allow_external_effects {
                    // Staging keeps global region state untouched: the profile is validated
                    // above and the caller's `onEnable` sees the same `true` a live host returns.
                    return Ok(true);
                }
                let owner_key = region_owner_key(&region_owner);
                crate::region_engine::global_region_registry()
                    .register_profile(owner_key, env_id, profile)
                    .map_err(mlua::Error::runtime)?;
                Ok(true)
            },
        )?,
    )?;
    let act_owner = owner.clone();
    let draft_for_activate = reload_draft.clone();
    engine.set(
        "activateRegionEnvironment",
        lua.create_function(move |lua, env_id: u64| {
            if !allow_external_effects {
                return Err(mlua::Error::runtime(
                    "staging host cannot activate region environments",
                ));
            }
            if draft_for_activate.lock().is_some() {
                return Err(mlua::Error::runtime(
                    "region environment selection is frozen during a reload draft",
                ));
            }
            if !owns_region_environment(&act_owner, env_id) {
                return Err(mlua::Error::runtime(format!(
                    "only the owner of region environment {env_id} or live Simoder-Base may activate it",
                )));
            }
            let profile = crate::region_engine::global_region_registry()
                .activate_environment(env_id)
                .ok_or_else(|| mlua::Error::runtime(format!("unknown region environment {env_id}")))?;
            log_region_selection(&format!(
                "Selected region environment {env_id} (side={} m, layerVariant={}, controlRt={} px); native seams use the custom path",
                profile.side_meters(),
                profile.layer_variant(),
                profile.layer_resolutions().control_rt_side,
            ));
            if !profile.is_vanilla() {
                log_region_selection(&profile.layer_resolutions().log_line(profile.side_meters()));
            }
            lua.to_value_with(&profile, SERDE_NIL_OPTIONS)
        })?,
    )?;
    let clr_owner = owner;
    engine.set(
        "clearRegionEnvironment",
        lua.create_function(move |_, ()| {
            if !allow_external_effects {
                return Err(mlua::Error::runtime(
                    "staging host cannot clear region environments",
                ));
            }
            if reload_draft.lock().is_some() {
                return Err(mlua::Error::runtime(
                    "region environment selection is frozen during a reload draft",
                ));
            }
            let active = crate::region_engine::global_region_registry().active_environment_id();
            let allowed = active
                .is_none_or(|environment_id| owns_region_environment(&clr_owner, environment_id));
            if !allowed {
                return Err(mlua::Error::runtime(
                    "only the owner of the selected region environment or live Simoder-Base may clear it",
                ));
            }
            crate::region_engine::global_region_registry().clear_active_environment();
            log_region_selection("Cleared the region environment selection; the stock 2048 m fast path is restored");
            Ok(())
        })?,
    )?;
    engine.set(
        "getRegionEnvironment",
        lua.create_function(move |lua, env_id: Option<u64>| {
            if !allow_external_effects {
                // Staging stays hermetic: no live profile is readable and none is created.
                return Ok(Value::Nil);
            }
            let reg = crate::region_engine::global_region_registry();
            let profile = match env_id {
                Some(id) => reg.get_profile(id),
                None => reg.active_profile(),
            };
            lua.to_value_with(&profile, SERDE_NIL_OPTIONS)
        })?,
    )?;
    engine.set_readonly(true);
    Ok(engine)
}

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
        default_fallback: simoder_mods::read_localization_fallback(mod_dir)
            .unwrap_or_else(|| simoder_formats::DEFAULT_LOCALE_TAG.to_string()),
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
    engine_subscriptions: Arc<EngineEventLuauRegistry>,
) -> Result<(), String> {
    let host = lua.create_table().map_err(|e| e.to_string())?;
    if let Some(config) = crate::base_limits::host_config_table() {
        let value = lua
            .to_value_with(&config, SERDE_NIL_OPTIONS)
            .map_err(|e| e.to_string())?;
        host.set("config", value).map_err(|e| e.to_string())?;
    }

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

    install_windows_bindings(
        lua,
        &host,
        &runtime,
        allow_external_effects,
        reload_draft.clone(),
    )?;
    install_i18n_bindings(lua, &host, &runtime, catalogs)?;
    install_mods_bindings(lua, &host, &backend)?;
    install_keybinds_bindings(lua, &host, &backend)?;
    if allow_external_effects {
        install_net_and_system_bindings(lua, &host)?;
    }
    install_update_bindings(lua, &host, allow_external_effects)?;
    host.set(
        "renderer",
        super::renderer_bindings::build_host_renderer_api(lua).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    install_engine_bindings(
        lua,
        &host,
        &engine_subscriptions,
        allow_external_effects,
        reload_draft.clone(),
    )?;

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
    let b_refresh = backend.clone();
    mods_tbl
        .set(
            "refresh",
            lua.create_function(move |lua, ()| action_result_to_lua(lua, b_refresh.refresh_mods()))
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

fn install_update_bindings(
    lua: &Lua,
    host: &Table,
    allow_external_effects: bool,
) -> Result<(), String> {
    let updates = lua.create_table().map_err(|e| e.to_string())?;
    updates
        .set(
            "check",
            lua.create_function(
                move |lua,
                      (provider, mod_id, repository, channel, current_version): (
                    String,
                    String,
                    String,
                    String,
                    String,
                )| {
                    let value = if allow_external_effects {
                        crate::mod_updates::check(
                            &provider,
                            &mod_id,
                            &repository,
                            &channel,
                            &current_version,
                        )
                    } else {
                        serde_json::json!({
                            "ok": false,
                            "error": "update service is unavailable during staged validation"
                        })
                    };
                    lua.to_value_with(&value, SERDE_NIL_OPTIONS)
                },
            )
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    updates
        .set(
            "install",
            lua.create_function(move |lua, plan_id: String| {
                let value = if allow_external_effects {
                    crate::mod_updates::install(&plan_id)
                } else {
                    serde_json::json!({
                        "ok": false,
                        "error": "update service is unavailable during staged validation"
                    })
                };
                lua.to_value_with(&value, SERDE_NIL_OPTIONS)
            })
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    updates
        .set(
            "discard",
            lua.create_function(move |_, plan_id: String| {
                if allow_external_effects {
                    crate::mod_updates::discard(&plan_id);
                }
                Ok(())
            })
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    host.set("updates", updates).map_err(|e| e.to_string())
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
    win_tbl
        .set(
            "invokeDevUi",
            lua.create_function(
                move |_, (owner, window, mod_id, command): (String, String, String, String)| {
                    if !allow_external_effects {
                        return Ok("unavailable");
                    }
                    Ok(crate::app_windows::invoke_app_window_dev_ui(
                        &owner, &window, &mod_id, &command,
                    ))
                },
            )
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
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
                    inspection: match spec.get::<Value>("inspection")? {
                        Value::Nil => false,
                        Value::Boolean(enabled) => enabled,
                        _ => return Err(mlua::Error::runtime("inspection must be a boolean")),
                    },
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
                    if spec.owner_mod_id != draft.owner || spec.owner_generation != draft.generation
                    {
                        return Err(mlua::Error::runtime("stale window owner during reload"));
                    }
                    draft.windows.insert(spec.window_id.clone(), spec);
                    Ok(revision)
                } else {
                    rt_open
                        .upsert_app_window(spec)
                        .map_err(mlua::Error::runtime)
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
                    return Ok(
                        draft.owner == owner_mod_id && draft.windows.remove(&window_id).is_some()
                    );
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
                    return Ok(missing_translation_marker(&key));
                };
                if *cached_loc != loc
                    && let Ok(updated) = load_mod_catalog(&mod_id, dir, &loc)
                {
                    *cached_loc = loc;
                    *cat = updated;
                }
                Ok(match cat.resolve(&key) {
                    ResolvedText::Found { text, .. } => text.to_string(),
                    ResolvedText::MissingDiagnostic(missing) => {
                        missing_translation_marker(&missing)
                    }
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

#[cfg(test)]
mod region_environment_tests {
    use super::*;
    use crate::base_bridge::ModReloadDraft;

    /// Serializes tests that mutate the process-wide region registry selection.
    static GLOBAL_REGION_STATE: Mutex<()> = Mutex::new(());

    /// Expose one `engine` capability bound to `owner` against a shared reload-draft slot.
    fn expose(
        lua: &Lua,
        registry: &Arc<EngineEventLuauRegistry>,
        name: &str,
        owner: EngineOwner,
        allow_external_effects: bool,
        draft: ReloadDraftSlot,
    ) {
        let api = build_engine_api(
            lua,
            registry,
            owner,
            |_| true,
            allow_external_effects,
            draft,
        )
        .unwrap();
        lua.globals().set(name, api).unwrap();
    }

    /// A reload draft only accepts registrations from its own owner and generation.
    #[test]
    fn reload_draft_rejects_foreign_and_stale_region_owners() {
        let lua = Lua::new();
        let registry = Arc::new(EngineEventLuauRegistry::new());
        for (mod_id, generation) in [("test.reload", 2u64), ("test.other", 1), ("test.reload", 1)] {
            registry.begin(mod_id, generation).unwrap();
        }
        let draft = Arc::new(Mutex::new(Some(ModReloadDraft::new("test.reload", 2))));
        expose(
            &lua,
            &registry,
            "reloader",
            EngineOwner::Mod("test.reload".into(), 2),
            true,
            draft.clone(),
        );
        expose(
            &lua,
            &registry,
            "foreign",
            EngineOwner::Mod("test.other".into(), 1),
            true,
            draft.clone(),
        );
        expose(
            &lua,
            &registry,
            "stale",
            EngineOwner::Mod("test.reload".into(), 1),
            true,
            draft.clone(),
        );

        lua.load(
            "assert(reloader.registerRegionEnvironment(11, 4096, 256, 512, 512, 2048) == true)",
        )
        .exec()
        .unwrap();
        for name in ["foreign", "stale"] {
            let error = lua
                .load(format!(
                    "{name}.registerRegionEnvironment(12, 4096, 256, 512, 512, 2048)"
                ))
                .exec()
                .unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("stale region environment owner during reload"),
                "{error}"
            );
        }
        let staged = draft.lock();
        let entries = &staged.as_ref().unwrap().region_environments;
        assert_eq!(
            entries.len(),
            1,
            "foreign registrations must not be attributed to the draft"
        );
        assert_eq!(entries[0].0, 11);
    }

    /// Draft staging deduplicates by `environment_id` and is not capped at 64 per owner.
    #[test]
    fn reload_draft_deduplicates_and_caps_region_environments() {
        let lua = Lua::new();
        let registry = Arc::new(EngineEventLuauRegistry::new());
        registry.begin("test.cap", 1).unwrap();
        let draft = Arc::new(Mutex::new(Some(ModReloadDraft::new("test.cap", 1))));
        expose(
            &lua,
            &registry,
            "cap",
            EngineOwner::Mod("test.cap".into(), 1),
            true,
            draft.clone(),
        );

        lua.load(
            r#"
            assert(cap.registerRegionEnvironment(5, 4096, 256, 512, 512, 2048) == true)
            assert(cap.registerRegionEnvironment(5, 8192, 512, 1024, 512, 2048) == true)
        "#,
        )
        .exec()
        .unwrap();
        {
            let staged = draft.lock();
            let entries = &staged.as_ref().unwrap().region_environments;
            assert_eq!(
                entries.len(),
                1,
                "the same environment_id must not stage twice"
            );
            assert_eq!(entries[0].0, 5);
            assert_eq!(
                entries[0].1.side_meters(),
                8192,
                "the last registration wins"
            );
        }

        // LMT-16: staging is dynamic; >64 distinct environment ids are accepted, and an invalid
        // profile side is still rejected without disturbing the staged entry.
        const STAGED: u64 = 96;
        lua.load(format!(
            r#"
            for id = 1, {STAGED} do
                assert(cap.registerRegionEnvironment(id, 4096, 256, 512, 512, 2048) == true)
            end
            assert(not pcall(cap.registerRegionEnvironment, 5, 3000, 256, 512, 512, 2048))
        "#
        ))
        .exec()
        .unwrap();
        let staged = draft.lock();
        let entries = &staged.as_ref().unwrap().region_environments;
        assert_eq!(entries.len(), STAGED as usize);
        assert_eq!(
            entries
                .iter()
                .find(|(id, _)| *id == 5)
                .map(|(_, p)| p.side_meters()),
            Some(4096),
            "a rejected update keeps the previously staged profile"
        );
    }

    /// A live owner may select only the region environments it registered itself.
    #[test]
    fn live_owner_selects_only_its_own_region_environment() {
        let _guard = GLOBAL_REGION_STATE.lock();
        const OWN_ENV: u64 = 4_000_000_000_000_201;
        const FOREIGN_ENV: u64 = 4_000_000_000_000_202;
        let lua = Lua::new();
        let registry = Arc::new(EngineEventLuauRegistry::new());
        registry.begin("test.owner", 1).unwrap();
        registry.begin("test.foreign", 1).unwrap();
        let drafts = Arc::new(Mutex::new(None));
        expose(
            &lua,
            &registry,
            "own",
            EngineOwner::Mod("test.owner".into(), 1),
            true,
            drafts.clone(),
        );
        expose(
            &lua,
            &registry,
            "other",
            EngineOwner::Mod("test.foreign".into(), 1),
            true,
            drafts.clone(),
        );
        expose(&lua, &registry, "base", EngineOwner::Base, true, drafts);

        lua.load(format!(r#"
            assert(own.registerRegionEnvironment({OWN_ENV}, 4096, 256, 512, 512, 2048) == true)
            assert(other.registerRegionEnvironment({FOREIGN_ENV}, 4096, 256, 512, 512, 2048) == true)
        "#))
        .exec()
        .unwrap();
        let global = crate::region_engine::global_region_registry();

        // The owning mod selects its own environment.
        lua.load(format!(
            "local p = own.activateRegionEnvironment({OWN_ENV}); assert(p.sideMeters == 4096)"
        ))
        .exec()
        .unwrap();
        assert_eq!(global.active_environment_id(), Some(OWN_ENV));

        // A foreign environment is rejected and the live selection is untouched.
        let error = lua
            .load(format!("own.activateRegionEnvironment({FOREIGN_ENV})"))
            .exec()
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("only the owner of region environment"),
            "{error}"
        );
        assert_eq!(global.active_environment_id(), Some(OWN_ENV));

        // Base may select anything, and only Base (or the owner) may clear that selection.
        lua.load(format!(
            "local p = base.activateRegionEnvironment({FOREIGN_ENV}); assert(p.sideMeters == 4096)"
        ))
        .exec()
        .unwrap();
        assert_eq!(global.active_environment_id(), Some(FOREIGN_ENV));
        let error = lua.load("own.clearRegionEnvironment()").exec().unwrap_err();
        assert!(
            error
                .to_string()
                .contains("only the owner of the selected region environment"),
            "{error}"
        );
        assert_eq!(global.active_environment_id(), Some(FOREIGN_ENV));
        lua.load("base.clearRegionEnvironment()").exec().unwrap();
        assert_eq!(global.active_environment_id(), None);

        // The owning mod clears its own selection again.
        lua.load(format!("own.activateRegionEnvironment({OWN_ENV})"))
            .exec()
            .unwrap();
        lua.load("own.clearRegionEnvironment()").exec().unwrap();
        assert_eq!(global.active_environment_id(), None);

        global.unregister_owner_profiles("test.owner");
        global.unregister_owner_profiles("test.foreign");
    }

    /// Staging validates profiles but never touches the process-wide registry.
    #[test]
    fn staging_validates_region_profiles_without_mutating_global_state() {
        let _guard = GLOBAL_REGION_STATE.lock();
        // `environment_id` must stay exactly representable as a Luau number.
        const ENV_ID: u64 = 4_000_000_000_000_001;
        let lua = Lua::new();
        let registry = Arc::new(EngineEventLuauRegistry::new());
        expose(
            &lua,
            &registry,
            "staging",
            EngineOwner::Base,
            false,
            Arc::new(Mutex::new(None)),
        );
        lua.load(format!(r#"
            assert(staging.registerRegionEnvironment({ENV_ID}, 4096, 256, 512, 512, 2048) == true)
            assert(staging.getRegionEnvironment({ENV_ID}) == nil)
            assert(not pcall(staging.registerRegionEnvironment, {ENV_ID}, 3000, 256, 512, 512, 2048))
            assert(not pcall(staging.activateRegionEnvironment, {ENV_ID}))
            assert(not pcall(staging.clearRegionEnvironment))
        "#))
        .exec()
        .unwrap();
        assert!(
            crate::region_engine::global_region_registry()
                .get_profile(ENV_ID)
                .is_none()
        );
    }
}

#[cfg(test)]
mod engine_surface_tests {
    use super::*;
    use mlua::Lua;

    #[test]
    fn engine_surface_validates_semantic_ids_and_retains_handlers() {
        let lua = Lua::new();
        let registry = Arc::new(EngineEventLuauRegistry::new());
        let host = lua.create_table().unwrap();
        install_engine_bindings(&lua, &host, &registry, true, Arc::new(Mutex::new(None))).unwrap();
        lua.globals().set("host", host).unwrap();

        let events: Vec<String> = lua.load(r"return host.engine.events()").eval().unwrap();
        assert!(events.contains(&"engine.loading.progress".to_string()));
        assert!(events.contains(&"engine.loading.stage".to_string()));

        let token: u64 = lua
            .load(
                r#"return host.engine.subscribe("engine.loading.progress", function(payload) end)"#,
            )
            .eval()
            .unwrap();
        assert_eq!(registry.subscription_count(), 1);
        assert!(registry.unsubscribe(&EngineOwner::Base, token));
        assert_eq!(registry.subscription_count(), 0);
    }

    #[test]
    fn engine_dispatch_filters_events_and_isolates_callback_faults() {
        use simoder_scripting::engine_events::LoadingProgress;

        let lua = Lua::new();
        let registry = Arc::new(EngineEventLuauRegistry::new());
        let host = lua.create_table().unwrap();
        install_engine_bindings(&lua, &host, &registry, true, Arc::new(Mutex::new(None))).unwrap();
        lua.globals().set("host", host).unwrap();
        lua.load(r#"
            samples = {}
            host.engine.subscribe("engine.loading.stage", function() error("wrong event") end)
            host.engine.subscribe("engine.loading.progress", function() error("callback failed") end)
            host.engine.subscribe("engine.loading.progress", function(payload)
                table.insert(samples, payload["remaining-items"])
            end)
        "#).exec().unwrap();
        let payload = EngineEventPayload::loading_progress_with_remaining(
            LoadingProgress::Indeterminate,
            Some(7),
        );
        let errors = registry.dispatch(&lua, &payload).unwrap();
        assert_eq!(errors.len(), 1);
        assert!(errors[0].contains("callback failed"));
        assert_eq!(lua.globals().get::<Vec<u32>>("samples").unwrap(), vec![7]);
    }

    #[test]
    fn mod_engine_api_owns_tokens_and_retires_generations() {
        let lua = Lua::new();
        let registry = Arc::new(EngineEventLuauRegistry::new());
        let draft = Arc::new(Mutex::new(None));
        let expose = |name, owner, generation| {
            registry.begin(owner, generation).unwrap();
            let api = build_engine_api(
                &lua,
                &registry,
                EngineOwner::Mod(owner.into(), generation),
                |id| id == EngineEventId::LoadingStage,
                true,
                draft.clone(),
            )
            .unwrap();
            lua.globals().set(name, api).unwrap();
        };
        let run = |source| lua.load(source).exec().unwrap();
        let event = EngineEventPayload::loading_stage(
            simoder_scripting::engine_events::LoadingStage::Waiting,
        );
        expose("first", "test.first", 1);
        expose("other", "test.other", 1);
        run(r#"
            assert(first.version == 1 and table.isfrozen(first))
            assert(#first.events() == 1 and first.events()[1] == "engine.loading.stage")
            assert(not pcall(first.subscribe, "engine.loading.progress", function() end))
            seen = {}
            firstToken = first.subscribe("engine.loading.stage", function() table.insert(seen, "first") end)
            assert(other.unsubscribe(firstToken) == false)
            other.subscribe("engine.loading.stage", function() table.insert(seen, "other") end)
        "#);
        expose("candidate", "test.first", 2);
        run(
            r#"candidate.subscribe("engine.loading.stage", function() error("rejected callback") end)"#,
        );
        registry.finish("test.first", 2, false);
        assert!(registry.dispatch(&lua, &event).unwrap().is_empty());
        run(r#"assert(table.concat(seen, ",") == "first,other")"#);
        assert!(registry.enqueue(event));
        expose("replacement", "test.first", 3);
        run(
            r#"replacement.subscribe("engine.loading.stage", function() table.insert(seen, "new") end)"#,
        );
        registry.finish("test.first", 3, true);
        registry.revoke("test.other");
        assert!(registry.drain(&lua).unwrap().is_empty());
        run(r#"assert(table.concat(seen, ",") == "first,other")"#);
        assert!(registry.dispatch(&lua, &event).unwrap().is_empty());
        run(r#"
            assert(table.concat(seen, ",") == "first,other,new")
            assert(not pcall(first.subscribe, "engine.loading.stage", function() end))
            assert(not pcall(other.subscribe, "engine.loading.stage", function() end))
        "#);
    }

    #[test]
    fn engine_surface_rejects_non_semantic_event_ids() {
        let lua = Lua::new();
        let registry = Arc::new(EngineEventLuauRegistry::new());
        let host = lua.create_table().unwrap();
        install_engine_bindings(&lua, &host, &registry, true, Arc::new(Mutex::new(None))).unwrap();
        lua.globals().set("host", host).unwrap();

        let err = lua
            .load(r#"host.engine.subscribe("0x00232EE0", function() end)"#)
            .eval::<()>()
            .unwrap_err();
        assert!(err.to_string().contains("unknown engine event"), "{err}");
        assert_eq!(registry.subscription_count(), 0);
    }
}

#[cfg(test)]
mod mods_refresh_binding_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use crate::ModsUiSnapshot;

    struct RefreshBackend {
        calls: Arc<AtomicUsize>,
        error: Option<String>,
    }

    impl ModsActionBackend for RefreshBackend {
        fn list_mods(&self) -> ModsUiSnapshot {
            ModsUiSnapshot {
                native_mods: Vec::new(),
                dev_ui_mods: Vec::new(),
                authoring_mods: Vec::new(),
                base_ready: true,
                region_failures: Vec::new(),
                load_failure: None,
            }
        }

        fn approve_native(&self, _mod_id: &str, _sha256: &str) -> Result<(), String> {
            Ok(())
        }

        fn deny_native(&self, _mod_id: &str, _sha256: &str) -> Result<(), String> {
            Ok(())
        }

        fn revoke_native(&self, _mod_id: &str) -> Result<(), String> {
            Ok(())
        }

        fn refresh_mods(&self) -> Result<(), String> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            match &self.error {
                Some(error) => Err(error.clone()),
                None => Ok(()),
            }
        }

        fn set_enabled(&self, _mod_id: &str, _enabled: bool) -> Result<(), String> {
            Ok(())
        }
    }

    #[test]
    fn mods_refresh_binding_calls_backend_and_maps_action_result() {
        let calls = Arc::new(AtomicUsize::new(0));
        let backend: Arc<dyn ModsActionBackend> = Arc::new(RefreshBackend {
            calls: Arc::clone(&calls),
            error: None,
        });
        let lua = Lua::new();
        let host = lua.create_table().unwrap();
        install_mods_bindings(&lua, &host, &backend).unwrap();
        lua.globals().set("host", host).unwrap();
        lua.load(
            r#"
                local r = host.mods.refresh()
                assert(type(r) == "table" and r.ok == true, "refresh must return ok=true")
                local listed = host.mods.list()
                assert(type(listed) == "table" and listed.baseReady == true)
            "#,
        )
        .exec()
        .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let failing: Arc<dyn ModsActionBackend> = Arc::new(RefreshBackend {
            calls: Arc::clone(&calls),
            error: Some("mods directory unreadable".into()),
        });
        let lua = Lua::new();
        let host = lua.create_table().unwrap();
        install_mods_bindings(&lua, &host, &failing).unwrap();
        lua.globals().set("host", host).unwrap();
        lua.load(
            r#"
                local r = host.mods.refresh()
                assert(type(r) == "table" and r.ok == false, "failed refresh must return ok=false")
                assert(r.error == "mods directory unreadable", "refresh error must be preserved")
            "#,
        )
        .exec()
        .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }
}
