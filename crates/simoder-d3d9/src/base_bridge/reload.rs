//! Replace one sandboxed Luau generation under the shared Base VM lock, and drive the
//! `onTick`/`onDisable` half of the mod lifecycle that the enable path opened with `onEnable`.

use mlua::RegistryKey;
use simoder_core::LogLevel;

use super::*;

impl ModuleLoaderState {
    /// Create a fresh module cache isolated from Base and every other generation.
    pub(super) fn for_mod(scripts: BTreeMap<String, String>, log_owner: &str) -> Arc<Mutex<Self>> {
        Arc::new(Mutex::new(Self {
            assets: Default::default(),
            trusted_base: false,
            log_owner: Some(log_owner.to_owned()),
            scripts,
            loaded: BTreeMap::new(),
            loading: HashSet::new(),
        }))
    }
}

/// Lifecycle callbacks retained for one admitted Base-hosted Luau mod generation.
///
/// `onEnable` runs inside [`BaseRuntimeHost::initialize_mod`]; the remaining hooks are captured
/// here from the same entry table, so `onTick`/`onDisable` cannot be lost between generations and
/// no second script load is needed to reach them.
pub(super) struct LuauModLifecycle {
    /// Generation that returned this entry table.
    generation: u64,
    /// Optional `onTick(deltaSeconds)` callback.
    on_tick: Option<RegistryKey>,
    /// Optional `onDisable()` callback, invoked once when the generation is retired.
    on_disable: Option<RegistryKey>,
}

impl LuauModLifecycle {
    /// Capture the optional lifecycle hooks of a mod entry table.
    ///
    /// A hook declared with a non-function value is reported and ignored: the enable that
    /// already succeeded must not be undone by a malformed optional callback.
    pub(super) fn capture(
        lua: &Lua,
        mod_id: &str,
        generation: u64,
        table: &Table,
    ) -> Result<Self, String> {
        let mut lifecycle = Self {
            generation,
            on_tick: None,
            on_disable: None,
        };
        for (name, slot) in [
            ("onTick", &mut lifecycle.on_tick),
            ("onDisable", &mut lifecycle.on_disable),
        ] {
            match table
                .get::<Value>(name)
                .map_err(|error| format!("mod '{mod_id}' entry '{name}' unreadable: {error}"))?
            {
                Value::Nil => {}
                Value::Function(function) => {
                    *slot = Some(
                        lua.create_registry_value(function)
                            .map_err(|error| error.to_string())?,
                    );
                }
                other => log_mod_runtime(
                    mod_id,
                    LogLevel::Warning,
                    &format!(
                        "ignoring '{name}' because it is a {} instead of a function",
                        other.type_name()
                    ),
                ),
            }
        }
        Ok(lifecycle)
    }

    /// Whether this generation is still the admitted owner of its region environments etc.
    pub(super) const fn generation(&self) -> u64 {
        self.generation
    }

    /// Release the retained callbacks of a generation that is being replaced or revoked.
    pub(super) fn clear(mut self, lua: &Lua) {
        for key in [self.on_tick.take(), self.on_disable.take()]
            .into_iter()
            .flatten()
        {
            let _ = lua.remove_registry_value(key);
        }
    }

    /// Invoke and release `onDisable()`, reporting a failing hook without aborting the revoke.
    pub(super) fn run_on_disable(mut self, lua: &Lua, mod_id: &str) {
        let Some(key) = self.on_disable.take() else {
            self.clear(lua);
            return;
        };
        let callback = lua.registry_value::<Function>(&key);
        let _ = lua.remove_registry_value(key);
        match callback {
            Ok(callback) => {
                Self::run_bounded(lua, mod_id, "onDisable", || callback.call::<()>(()));
            }
            Err(error) => log_mod_runtime(
                mod_id,
                LogLevel::Warning,
                &format!("onDisable callback unavailable: {error}"),
            ),
        }
        self.clear(lua);
    }

    /// Run one lifecycle callback with the shared per-callback budget as an interrupt.
    fn run_bounded(lua: &Lua, mod_id: &str, hook: &str, call: impl FnOnce() -> mlua::Result<()>) {
        let budget = u64::from(simoder_scripting::config::DEFAULT_CALLBACK_BUDGET_MS);
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(budget);
        let hook_name = hook.to_owned();
        lua.set_interrupt(move |_| {
            if std::time::Instant::now() >= deadline {
                Err(mlua::Error::runtime(format!(
                    "{hook_name} exceeded its {budget} ms callback budget"
                )))
            } else {
                Ok(mlua::VmState::Continue)
            }
        });
        let result = call();
        lua.remove_interrupt();
        if let Err(error) = result {
            log_mod_runtime(
                mod_id,
                LogLevel::Warning,
                &format!("{hook} failed: {error}"),
            );
        }
    }
}

/// Longest forwarded `print` line, matching the documented per-message mod log bound.
const MAX_PRINTED_BYTES: usize = 2048;

/// Forward one sandboxed mod `print` line to the attributed mod log.
///
/// A script-only mod cannot open the Developer Console or write `simoder/logs` directly; without
/// this line its only observation channel is a lifecycle failure raised through `onTick`.
pub(super) fn log_printed_line(mod_id: &str, message: &str) {
    let mut message = message;
    if message.len() > MAX_PRINTED_BYTES {
        let mut end = MAX_PRINTED_BYTES;
        while !message.is_char_boundary(end) {
            end -= 1;
        }
        message = &message[..end];
    }
    log_mod_runtime(mod_id, LogLevel::Info, message);
}

/// Record one sandboxed Luau mod lifecycle diagnostic in the shared loader log.
///
/// A script-only mod cannot write `simoder/logs` itself, so a failing hook is otherwise invisible.
#[cfg(all(windows, not(test)))]
fn log_mod_runtime(mod_id: &str, level: LogLevel, message: &str) {
    crate::win32_loader::emit_log(level, simoder_core::LogSourceType::Mod, mod_id, message);
}

/// No-op lifecycle log outside the Windows loader (unit tests and host-side test builds).
#[cfg(any(not(windows), test))]
fn log_mod_runtime(_mod_id: &str, _level: LogLevel, _message: &str) {}

/// Remove every hook record owned by a generation older than `keep_generation` after a successful
/// reload. Adopted records owned by the new generation remain; adopted chains handed back to an
/// even older generation are retired in descending generation order so no superseded callback
/// survives the reload. A failed native uninstall keeps its record and is logged, never retried in
/// a tight loop.
fn retire_older_generation_hooks(mod_id: &str, keep_generation: u64) {
    let registry = crate::hooks::global_hook_registry();
    for _ in 0..64 {
        let Some(oldest) = registry
            .list()
            .iter()
            .filter(|record| {
                record.owner.mod_id == mod_id
                    && record.owner.generation < keep_generation
                    && record.kind.is_mod_kind()
                    && !record.owner.is_loader()
            })
            .map(|record| record.owner.generation)
            .max()
        else {
            return;
        };
        if registry.uninstall_generation(mod_id, oldest) == 0 {
            log_mod_runtime(
                mod_id,
                LogLevel::Warning,
                &format!(
                    "hot reload could not retire generation {oldest} hooks; the registry kept their records"
                ),
            );
            return;
        }
    }
}

impl BaseRuntimeHost {
    /// Store or replace the lifecycle callbacks of `mod_id` after a successful enable/reload.
    ///
    /// Retains one generation at a time; the replaced generation's registry keys are released so
    /// a hot-reload cannot keep a discarded VM alive. A validation-only staging host never
    /// publishes, so its candidate callbacks are dropped instead of being ticked or disabled.
    pub(super) fn install_mod_lifecycle(
        &self,
        lua: &Lua,
        mod_id: &str,
        lifecycle: LuauModLifecycle,
    ) {
        if self.staging {
            lifecycle.clear(lua);
            return;
        }
        if let Some(previous) = self
            .mod_lifecycles
            .lock()
            .insert(mod_id.to_owned(), lifecycle)
        {
            previous.clear(lua);
        }
    }

    /// Deliver `onTick(deltaSeconds)` once to every admitted sandboxed Luau mod.
    ///
    /// The delta is wall-clock time since the host's previous lifecycle tick, which is the same
    /// cadence `Simoder-Base`'s `mods-ui.tick()` observes. A failing mod is logged and the
    /// remaining mods still tick; the generation is retained, matching `onEnable` isolation.
    pub(super) fn tick_luau_mods(&self, lua: &Lua) {
        if self.staging {
            return;
        }
        let delta_seconds = {
            let mut last = self.last_mod_tick.lock();
            let now = std::time::Instant::now();
            let delta = last.map_or(0.0, |previous| now.duration_since(previous).as_secs_f64());
            *last = Some(now);
            delta
        };
        let callbacks: Vec<(String, u64, Function)> = {
            let lifecycles = self.mod_lifecycles.lock();
            lifecycles
                .iter()
                .filter_map(|(mod_id, lifecycle)| {
                    let key = lifecycle.on_tick.as_ref()?;
                    let callback = lua.registry_value::<Function>(key).ok()?;
                    Some((mod_id.clone(), lifecycle.generation(), callback))
                })
                .collect()
        };
        for (mod_id, generation, callback) in callbacks {
            // A retired generation keeps its Lua function alive only until this collection; never
            // hand a callback to a mod whose engine/region capabilities were already revoked.
            if !self
                .engine_subscriptions
                .is_admitted(&EngineOwner::Mod(mod_id.clone(), generation))
            {
                continue;
            }
            LuauModLifecycle::run_bounded(lua, &mod_id, "onTick", || {
                callback.call::<()>(delta_seconds)
            });
        }
    }
}

/// Finish in reverse order so deferred interface callbacks see all other services committed.
fn finish_services(finishes: Vec<Function>, commit: bool) -> Result<(), String> {
    let mut error = None;
    for finish in finishes.into_iter().rev() {
        if let Err(cause) = finish.call::<()>(commit) {
            error.get_or_insert_with(|| cause.to_string());
        }
    }
    error.map_or(Ok(()), Err)
}

impl BaseRuntimeHost {
    /// Stage every mod registration and replace native effects only after the caller
    /// rechecks the effective package and accepts the complete draft. Rejection retains the
    /// previous resolver, catalog, callbacks, visible UI and keybinds.
    /// Reload one Luau mod generation, unless the mod declares a region.
    ///
    /// A mod whose root declares a region (legacy `region.toon` or schema-4 `mod.toml`) is refused
    /// **before** any staging work: the live generation, its callbacks and the owner's region
    /// profiles stay untouched, nothing is executed and the named
    /// [`REGION_HOT_RELOAD_REFUSED`] reason is returned for the
    /// caller to log. This is the fail-closed guard until region reload lands; see
    /// `region_reload`. Non-region mods (including schema-2/3 script, UI and prop mods
    /// without `region.toon`) keep the normal reload path.
    pub fn reload_luau_mod(
        &self,
        mod_id: &str,
        generation: u64,
        root: &Path,
        entry: &Path,
        publish: impl FnOnce(ModReloadDraft) -> Result<(), String>,
    ) -> Result<(), String> {
        // Fail closed BEFORE reading scripts, staging a draft, executing `onEnable`, swapping
        // catalogs or publishing a profile replacement: a reload of a region-declaring mod would
        // exact-replace the owner's profiles and prune the declared region profile.
        if let Some(reason) =
            super::region_reload::region_reload_decision(root).refusal_reason(mod_id)
        {
            return Err(reason);
        }
        let scripts_root = root.join("scripts");
        let (scripts, key) = if let Ok(relative) = entry.strip_prefix(&scripts_root) {
            let key = relative.with_extension("");
            (
                read_luau_scripts_tree(&scripts_root)?,
                key.to_str()
                    .ok_or("non-UTF-8 script entry")?
                    .replace('\\', "/"),
            )
        } else {
            let metadata = simoder_formats::reject_reparse_or_symlink(entry)
                .map_err(|error| error.to_string())?;
            if !entry.starts_with(root) || !metadata.is_file() {
                return Err("invalid standalone mod entry".into());
            }
            let source = fs::read_to_string(entry).map_err(|error| error.to_string())?;
            (BTreeMap::from([("init".into(), source)]), "init".to_owned())
        };
        let locale = self.runtime.get_ui_observation().locale;
        let catalog = load_mod_catalog(mod_id, root, &locale)?;
        let aliases = crate::prop_host::aliases::load_optional_script_symbol_aliases(root);
        let lua = self.lua.lock();
        for (key, source) in &scripts {
            lua.load(source)
                .set_name(key)
                .into_function()
                .map_err(|error| error.to_string())?;
        }
        let loader = ModuleLoaderState::for_mod(scripts, mod_id);
        loader.lock().assets = crate::script_assets::load(root)?;
        let services = lua
            .globals()
            .get::<Table>("__simoder_base_exports")
            .and_then(|exports| exports.get::<Table>("services"))
            .map_err(|error| error.to_string())?;
        let stage_ui = services
            .get::<Table>("ui-manager")
            .and_then(|service| service.get::<Function>("stageReloadPatches"))
            .map_err(|error| format!("missing Base UI reload contract: {error}"))?;
        let mut finishes = Vec::new();
        for name in [
            "mod-interfaces",
            "ui-manager",
            "window-manager",
            "dev-tools",
            "keybind-dispatcher",
        ] {
            let result = services
                .get::<Table>(name)
                .and_then(|service| service.get::<Function>("beginReload"))
                .and_then(|begin| begin.call::<Function>(mod_id));
            match result {
                Ok(finish) => finishes.push(finish),
                Err(error) => {
                    finish_services(finishes, false)?;
                    return Err(format!("could not prepare {name}: {error}"));
                }
            }
        }
        let old_catalog = self
            .catalogs
            .lock()
            .insert(mod_id.to_owned(), (root.to_owned(), locale, catalog));
        // Remove the old shared-registry entries while staging so external callers cannot
        // resolve a generation that is being replaced; restore them if the candidate fails.
        let interface_snapshot = self.take_owner_interfaces(mod_id);
        *self.reload_draft.lock() = Some(ModReloadDraft::new(mod_id, generation));
        Self::bound_candidate_execution(&lua);
        let mut pending_lifecycle = None;
        let initialized = self.initialize_mod(
            &lua, mod_id, mod_id, generation, &loader, &key, "onEnable", &aliases,
        );
        let initialized_engine_owner = initialized.is_ok();
        let prepared = match initialized {
            Ok(lifecycle) => {
                pending_lifecycle = Some(lifecycle);
                stage_ui.call::<()>(()).map_err(|error| error.to_string())
            }
            Err(error) => Err(error),
        };
        lua.remove_interrupt();
        let draft = self.reload_draft.lock().take();
        let published =
            prepared.and_then(|()| publish(draft.ok_or("missing native reload draft")?));
        if initialized_engine_owner {
            self.engine_subscriptions
                .finish(mod_id, generation, published.is_ok());
        }
        if let Err(error) = published {
            if let Some(lifecycle) = pending_lifecycle {
                lifecycle.clear(&lua);
            }
            let mut catalogs = self.catalogs.lock();
            if let Some(previous) = old_catalog {
                catalogs.insert(mod_id.to_owned(), previous);
            } else {
                catalogs.remove(mod_id);
            }
            drop(catalogs);
            // Discard any registry entries the rejected candidate registered, then restore the
            // previous generation's entries.
            self.retire_owner_interfaces(mod_id);
            self.restore_owner_interfaces(interface_snapshot);
            finish_services(finishes, false)?;
            return Err(error);
        }
        // Retire every superseded generation's non-adopted hooks now that the new generation is
        // published. Records adopted by the new generation stay owned by it; older non-adopted
        // records (including adopted chains handed back to an older generation) are removed so
        // stale callbacks can neither run nor linger as unremovable foreign records.
        retire_older_generation_hooks(mod_id, generation);
        if let Some(lifecycle) = pending_lifecycle {
            self.install_mod_lifecycle(&lua, mod_id, lifecycle);
        }
        self.mod_loaders.lock().insert(mod_id.to_owned(), loader);
        finish_services(finishes, true)
    }
}
