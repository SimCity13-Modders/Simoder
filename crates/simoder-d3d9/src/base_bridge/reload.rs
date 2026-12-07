//! Replace one sandboxed Luau generation under the shared Base VM lock.

use super::*;

impl ModuleLoaderState {
    /// Create a fresh module cache isolated from Base and every other generation.
    pub(super) fn for_mod(scripts: BTreeMap<String, String>) -> Arc<Mutex<Self>> {
        Arc::new(Mutex::new(Self {
            assets: Default::default(),
            trusted_base: false,
            scripts,
            loaded: BTreeMap::new(),
            loading: HashSet::new(),
        }))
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
    pub fn reload_luau_mod(
        &self,
        mod_id: &str,
        generation: u64,
        root: &Path,
        entry: &Path,
        publish: impl FnOnce(ModReloadDraft) -> Result<(), String>,
    ) -> Result<(), String> {
        let scripts_root = root.join("scripts");
        let (scripts, key) = if let Ok(relative) = entry.strip_prefix(&scripts_root) {
            let key = relative.with_extension("");
            (read_luau_scripts_tree(&scripts_root)?, key.to_str().ok_or("non-UTF-8 script entry")?.replace('\\', "/"))
        } else {
            let metadata = fs::symlink_metadata(entry).map_err(|error| error.to_string())?;
            if !entry.starts_with(root) || !metadata.is_file() || metadata.file_type().is_symlink() {
                return Err("invalid standalone mod entry".into());
            }
            let source = fs::read_to_string(entry).map_err(|error| error.to_string())?;
            (BTreeMap::from([("init".into(), source)]), "init".to_owned())
        };
        let locale = self.runtime.get_ui_observation().locale;
        let catalog = load_mod_catalog(mod_id, root, &locale)?;
        let lua = self.lua.lock();
        for (key, source) in &scripts {
            lua.load(source).set_name(key).into_function().map_err(|error| error.to_string())?;
        }
        let loader = ModuleLoaderState::for_mod(scripts);
        loader.lock().assets = crate::script_assets::load(root)?;
        let services = lua.globals().get::<Table>("__simoder_base_exports")
            .and_then(|exports| exports.get::<Table>("services")).map_err(|error| error.to_string())?;
        let stage_ui = services.get::<Table>("ui-manager")
            .and_then(|service| service.get::<Function>("stageReloadPatches"))
            .map_err(|error| format!("missing Base UI reload contract: {error}"))?;
        let mut finishes = Vec::new();
        for name in ["mod-interfaces", "ui-manager", "window-manager", "dev-tools", "keybind-dispatcher"] {
            let result = services.get::<Table>(name)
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
        let old_catalog = self.catalogs.lock().insert(mod_id.to_owned(), (root.to_owned(), locale, catalog));
        *self.reload_draft.lock() = Some(ModReloadDraft {
            owner: mod_id.to_owned(),
            generation,
            windows: BTreeMap::new(),
            keybinds: Vec::new(),
            skip_intro: false,
            ui_patches: None,
        });
        Self::bound_candidate_execution(&lua);
        let initialized = self.initialize_mod(&lua, mod_id, mod_id, generation, &loader, &key, "onEnable");
        let initialized_engine_owner = initialized.is_ok();
        let prepared = initialized.and_then(|()| stage_ui.call::<()>(()).map_err(|error| error.to_string()));
        lua.remove_interrupt();
        let draft = self.reload_draft.lock().take();
        let published = prepared.and_then(|()| publish(draft.ok_or("missing native reload draft")?));
        if initialized_engine_owner {
            self.engine_subscriptions.finish(mod_id, generation, published.is_ok());
        }
        if let Err(error) = published {
            let mut catalogs = self.catalogs.lock();
            if let Some(previous) = old_catalog {
                catalogs.insert(mod_id.to_owned(), previous);
            } else {
                catalogs.remove(mod_id);
            }
            drop(catalogs);
            finish_services(finishes, false)?;
            return Err(error);
        }
        self.mod_loaders.lock().insert(mod_id.to_owned(), loader);
        finish_services(finishes, true)
    }
}
