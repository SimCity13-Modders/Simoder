#![forbid(unsafe_code)]

//! Sandboxed `rquickjs` (QuickJS-NG) UI host for `Simoder-Base`'s compiled TSX `Mods UI`
//! (`ui/mods-ui.bundle.js`) and `locs/*.toon` localization (`ModLocalizationCatalog`).

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use parking_lot::Mutex;
use rquickjs::{Context, Ctx, Function, Object, Runtime, Value};
use simoder_scripting::localization::{
    ModLocalizationCatalog, ModLocalizationConfig, ResolvedText, StagedLocaleFile,
    interpolate_template,
};

use crate::base_bridge::{ModsActionBackend, UiStateHost};

const BASE_JS_UI_MEMORY_LIMIT: usize = 16 * 1024 * 1024;

/// Embedded QuickJS host running `Simoder-Base`'s compiled TSX `Mods UI` bundle.
pub struct BaseUiQuickJsHost {
    runtime: Runtime,
    context: Context,
    catalog: Arc<Mutex<ModLocalizationCatalog>>,
}

impl BaseUiQuickJsHost {
    /// Boot `BaseUiQuickJsHost` from `base_dir/ui/mods-ui.bundle.js` and `base_dir/locs/*.toon`.
    pub fn start_from_base_dir(
        base_dir: &Path,
        _ui_host: Arc<dyn UiStateHost>,
        _backend: Arc<dyn ModsActionBackend>,
    ) -> Result<Option<Self>, String> {
        let bundle_path = base_dir.join("ui").join("mods-ui.bundle.js");
        if !bundle_path.is_file() {
            return Ok(None);
        }
        let bundle_code = fs::read_to_string(&bundle_path)
            .map_err(|e| format!("failed reading '{}': {e}", bundle_path.display()))?;

        let catalog = load_base_localization(base_dir, "en-us")?;
        let catalog_arc = Arc::new(Mutex::new(catalog));

        let runtime = Runtime::new()
            .map_err(|e| format!("failed creating QuickJS UI runtime: {e}"))?;
        let context = Context::full(&runtime)
            .map_err(|e| format!("failed creating QuickJS UI context: {e}"))?;

        context
            .with(|ctx| -> Result<(), String> {
                install_i18n_binding(&ctx, Arc::clone(&catalog_arc))?;
                ctx.eval::<Value, _>(bundle_code.as_str())
                    .map_err(|e| format!("failed evaluating mods-ui.bundle.js: {e}"))?;
                Ok(())
            })?;

        // Set memory limit outside `context.with` to avoid re-entrant `Runtime` lock under `parallel`.
        runtime.set_memory_limit(BASE_JS_UI_MEMORY_LIMIT);

        Ok(Some(Self {
            runtime,
            context,
            catalog: catalog_arc,
        }))
    }

    /// Update active game locale and reload `locs/*.toon` dictionaries if needed.
    ///
    /// No production caller today: the host boots with `en-us` and the caller keeps the bundle alive.
    /// It is also the only reader of `catalog`, so removing it would make the stored state dead.
    pub fn set_locale(&self, base_dir: &Path, game_locale: &str) -> Result<(), String> {
        let updated = load_base_localization(base_dir, game_locale)?;
        *self.catalog.lock() = updated;
        Ok(())
    }

    /// Return current QuickJS UI heap usage in bytes.
    pub fn memory_bytes(&self) -> usize {
        self.runtime.memory_usage().malloc_size.max(0) as usize
    }

    /// Run QuickJS garbage collection inside the UI context.
    ///
    /// No production caller today; it is the only reader of `context`, whose drop would tear the
    /// QuickJS context down, so the method stays documented rather than deleted.
    pub fn collect_garbage(&self) {
        self.context.with(|_| {});
        self.runtime.run_gc();
    }
}

fn install_i18n_binding(
    ctx: &Ctx<'_>,
    catalog: Arc<Mutex<ModLocalizationCatalog>>,
) -> Result<(), String> {
    let globals = ctx.globals();
    let i18n = Object::new(ctx.clone()).map_err(|e| e.to_string())?;
    let t_fn = Function::new(ctx.clone(), move |key: String| -> String {
        let guard = catalog.lock();
        match guard.resolve(&key) {
            ResolvedText::Found { text, .. } => interpolate_template(text, &HashMap::new()),
            ResolvedText::MissingDiagnostic(missing) => missing,
        }
    })
    .map_err(|e| e.to_string())?;
    i18n.set("t", t_fn).map_err(|e| e.to_string())?;
    globals
        .set("__simoder_base_i18n", i18n)
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn load_base_localization(
    base_dir: &Path,
    game_locale: &str,
) -> Result<ModLocalizationCatalog, String> {
    let locs_dir = base_dir.join("locs");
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
            let bytes = fs::read(&path)
                .map_err(|e| format!("failed reading '{}': {e}", path.display()))?;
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
        mod_id: "simoder.base".to_string(),
        game_locale: game_locale.to_string(),
        default_fallback: simoder_mods::read_localization_fallback(base_dir)
            .unwrap_or_else(|| simoder_formats::DEFAULT_LOCALE_TAG.to_string()),
    };
    ModLocalizationCatalog::load(&config, &staged, 1).map_err(|e| e.to_string())
}
