#![forbid(unsafe_code)]

//! Live `Simoder-Base` HotReload watcher (`scripts/**/*.luau` and `ui/applicator.js`) with
//! atomic Luau VM replacement and versioned applicator loading.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use simoder_core::{Digest, Sha256};
use walkdir::WalkDir;

pub(crate) type ScriptFingerprint = BTreeMap<String, [u8; 32]>;

pub(crate) use simoder_typescript::is_ignored_directory as is_ignored_script_directory;

/// Recognize edits that change executable JS without changing the host package contract.
#[cfg(windows)]
pub(crate) fn is_javascript_code_edit(paths: &[String]) -> bool {
    let executable = |path: &str| {
        path.starts_with("scripts/")
            && matches!(
                Path::new(path).extension().and_then(|ext| ext.to_str()),
                Some("js" | "mjs" | "cjs")
            )
    };
    paths.iter().any(|path| executable(path))
        && paths.iter().all(|path| {
            executable(path)
                || path.strip_suffix(".map").is_some_and(executable)
                || matches!(
                    Path::new(path).extension().and_then(|ext| ext.to_str()),
                    Some("ts" | "tsx" | "mts" | "cts")
                )
        })
}

/// Validate a saved package without running its code or publishing a generation.
#[cfg(windows)]
pub(crate) fn validate_script_candidate(
    base_dir: &Path,
    mod_id: &str,
    root: &Path,
    observation: simoder_mods::UiViewObservation,
) -> Result<(), String> {
    let definition = simoder_mods::load_mod_definition(root).map_err(|error| error.to_string())?;
    if definition.manifest.id != mod_id || definition.native().is_some() {
        return Err("package identity or native entry changed; restart required".into());
    }
    let script = definition.scripts().ok_or("script entry was removed")?;
    if script.language == "js" {
        validate_javascript(root, mod_id, script)?;
    } else {
        let lua = mlua::Lua::new();
        if script.resolved_path.starts_with(root.join("scripts")) {
            for (key, source) in crate::base_bridge::read_luau_scripts_tree(&root.join("scripts"))?
            {
                lua.load(&source)
                    .set_name(&key)
                    .into_function()
                    .map_err(|error| format!("{key}: {error}"))?;
            }
        } else {
            let source = fs::read(&script.resolved_path).map_err(|error| error.to_string())?;
            lua.load(source)
                .into_function()
                .map_err(|error| error.to_string())?;
        }
        crate::base_bridge::BaseRuntimeHost::stage_mod_for_reload(
            base_dir,
            root,
            mod_id,
            &script.resolved_path,
            observation,
        )?;
    }
    Ok(())
}

/// Stage JavaScript in the existing sandbox without access to the live host.
#[cfg(windows)]
fn validate_javascript(
    root: &Path,
    mod_id: &str,
    script: &simoder_mods::ScriptModConfig,
) -> Result<(), String> {
    use simoder_scripting::{FaultPolicy, PropHostAccess, ScriptScheduler};
    let definition = read_javascript_definition(root, mod_id, script)?;
    let scheduler = ScriptScheduler::new(FaultPolicy::Regular);
    let candidate = scheduler
        .stage_script(&definition, PropHostAccess::Detached)
        .map_err(|error| error.to_string())?;
    scheduler
        .discard_staged(&candidate)
        .map_err(|error| error.to_string())
}

/// Read the bounded source tree used for both preparation and live JavaScript.
#[cfg(windows)]
pub(crate) fn read_javascript_definition(
    root: &Path,
    mod_id: &str,
    script: &simoder_mods::ScriptModConfig,
) -> Result<simoder_scripting::ScriptDefinition, String> {
    use simoder_scripting::config::MAX_SCRIPT_SOURCE_BYTES;
    let limits = javascript_limits(script)?;

    let mut remaining = MAX_SCRIPT_SOURCE_BYTES;
    let mut read_source = |path: &Path| -> Result<String, String> {
        let mut source = String::new();
        fs::File::open(path)
            .and_then(|file| file.take(remaining as u64 + 1).read_to_string(&mut source))
            .map_err(|error| format!("{}: {error}", path.display()))?;
        remaining = remaining
            .checked_sub(source.len())
            .ok_or("JavaScript package source limit exceeded")?;
        Ok(source)
    };
    let entry_code = read_source(&script.resolved_path)?;
    let modules = collect_javascript_modules(root, script, read_source)?;
    let mut definition =
        javascript_definition(mod_id, script.entry.clone(), entry_code, modules, limits);
    crate::prop_host::aliases::populate_script_definition_aliases(&mut definition, root)?;
    Ok(definition)
}

/// Apply manifest VM limits equally to JavaScript source and TypeScript bundles.
#[cfg(windows)]
pub(crate) fn javascript_limits(
    script: &simoder_mods::ScriptModConfig,
) -> Result<simoder_scripting::ScriptLimits, String> {
    let mut limits = simoder_scripting::ScriptLimits::default();
    if let Some(memory_mib) = script.memory_mib {
        limits.memory_bytes = (memory_mib as usize)
            .checked_mul(1024 * 1024)
            .ok_or("script memory budget overflow")?;
    }
    if let Some(budget_ms) = script.budget_ms {
        limits.budget_ms = budget_ms;
    }
    limits.validate().map_err(|error| error.to_string())?;
    Ok(limits)
}

/// Read contained CommonJS dependencies for a JavaScript entry.
#[cfg(windows)]
fn collect_javascript_modules(
    root: &Path,
    script: &simoder_mods::ScriptModConfig,
    mut read_source: impl FnMut(&Path) -> Result<String, String>,
) -> Result<Vec<simoder_scripting::ScriptModuleSource>, String> {
    let mut modules = Vec::new();
    for entry in WalkDir::new(root.join("scripts")).follow_links(false) {
        let entry = entry.map_err(|error| error.to_string())?;
        if entry.file_type().is_symlink() {
            return Err(format!(
                "symbolic link in JavaScript package: {}",
                entry.path().display()
            ));
        }
        let path = entry.path();
        if !entry.file_type().is_file()
            || path == script.resolved_path
            || !matches!(
                path.extension().and_then(|ext| ext.to_str()),
                Some("js" | "cjs" | "mjs")
            )
        {
            continue;
        }
        let relative = path.strip_prefix(root).map_err(|error| error.to_string())?;
        let path_name = relative
            .to_str()
            .ok_or("non-UTF-8 JavaScript module path")?;
        modules.push(simoder_scripting::ScriptModuleSource {
            path: path_name.replace('\\', "/"),
            code: read_source(path)?,
        });
    }
    Ok(modules)
}

/// Build a scheduler definition shared by source packages and compiler output.
#[cfg(windows)]
pub(crate) fn javascript_definition(
    mod_id: &str,
    entry: String,
    entry_code: String,
    modules: Vec<simoder_scripting::ScriptModuleSource>,
    limits: simoder_scripting::ScriptLimits,
) -> simoder_scripting::ScriptDefinition {
    simoder_scripting::ScriptDefinition {
        assets: Default::default(),
        mod_id: mod_id.to_owned(),
        language: simoder_scripting::ScriptLanguage::JavaScript,
        entry,
        entry_code,
        modules,
        limits,
        resource_aliases: BTreeMap::new(),
        property_aliases: BTreeMap::new(),
        bootstrap_base: false,
    }
}

/// Track the latest stable file generation without accepting an in-progress save.
#[derive(Default)]
pub(crate) struct ScriptModChanges {
    observed: Option<ScriptFingerprint>,
    settled: Option<ScriptFingerprint>,
    attempted: Option<ScriptFingerprint>,
}

impl ScriptModChanges {
    /// Return changed paths after two matching observations, including deleted files.
    pub(crate) fn observe(&mut self, current: ScriptFingerprint) -> Option<Vec<String>> {
        let Some(settled) = self.settled.as_ref() else {
            self.settled = Some(current);
            return None;
        };
        if *settled == current {
            self.observed = None;
            self.attempted = None;
            return None;
        }
        if self.attempted.as_ref() == Some(&current) {
            self.observed = None;
            return None;
        }
        if self.observed.as_ref() != Some(&current) {
            self.observed = Some(current);
            return None;
        }
        let changed = settled
            .keys()
            .chain(current.keys())
            .filter(|path| settled.get(*path) != current.get(*path))
            .cloned()
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        self.observed = None;
        self.attempted = Some(current);
        Some(changed)
    }

    /// Advance the comparison baseline only after a generation was actually committed.
    pub(crate) fn accept(&mut self, current: ScriptFingerprint) {
        self.settled = Some(current);
        self.attempted = None;
        self.observed = None;
    }

    /// Require consecutive successful reads before treating an edit as stable.
    pub(crate) fn interrupt(&mut self) {
        self.observed = None;
    }
}

use crate::base_bridge::{BaseRuntimeHost, ModsActionBackend, UiStateHost};

/// Summary emitted when [`BaseHotReloadState::check_and_reload`] swaps in a new `Simoder-Base` generation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseHotReloadReport {
    /// Monotonically increasing reload generation after a successful swap.
    pub reload_gen: u64,
    /// Whether `ui/applicator.js` was loaded from `Simoder-Base` with a compatible protocol header.
    pub external_applicator: bool,
    /// Whether the Luau VM changed along with the renderer.
    pub lua_reloaded: bool,
}

/// Polls `Simoder-Base` (`scripts/**/*.luau` and `ui/applicator.js`) for live edits and swaps
/// both the sandboxed Luau runtime and the EAWebKit DOM applicator atomically.
pub struct BaseHotReloadState {
    base_dir: PathBuf,
    last_fingerprint: BTreeMap<String, (u64, u128)>,
    applicator_script: String,
    reload_gen: u64,
    lua_generation: u64,
}

impl BaseHotReloadState {
    /// Original Base package used to prepare a detached script candidate.
    #[cfg(all(windows, not(test)))]
    pub(crate) fn base_dir(&self) -> &Path {
        &self.base_dir
    }
    /// Capture the initial file fingerprint and load `ui/applicator.js`.
    pub fn new(base_dir: PathBuf) -> Self {
        let last_fingerprint = scan_base_fingerprint(&base_dir);
        let (applicator_script, _) = load_applicator_script(&base_dir);
        Self {
            base_dir,
            last_fingerprint,
            applicator_script,
            reload_gen: 0,
            lua_generation: 0,
        }
    }

    /// Return the current hot-reload generation (`0` before the first live reload).
    pub fn reload_gen(&self) -> u64 {
        self.reload_gen
    }

    /// Generation of the Luau VM and its registered mod callbacks.
    pub fn lua_generation(&self) -> u64 {
        self.lua_generation
    }

    /// Return the active EAWebKit DOM applicator JS source.
    pub fn applicator_script(&self) -> &str {
        &self.applicator_script
    }

    /// Re-scan `base_dir` and atomically swap `*host` + `applicator_script` when any watched file changed.
    ///
    /// If the edited Luau scripts fail to compile or initialize, `*host` and `applicator_script`
    /// stay on the previous working generation and `Err` is returned.
    pub fn check_and_reload(
        &mut self,
        host: &mut BaseRuntimeHost,
        runtime: Arc<dyn UiStateHost>,
        backend: Arc<dyn ModsActionBackend>,
    ) -> Result<Option<BaseHotReloadReport>, String> {
        let current = scan_base_fingerprint(&self.base_dir);
        if current == self.last_fingerprint {
            return Ok(None);
        }
        let lua_changed = current
            .iter()
            .filter(|(path, _)| path.ends_with(".luau"))
            .ne(self
                .last_fingerprint
                .iter()
                .filter(|(path, _)| path.ends_with(".luau")));
        // Update fingerprint immediately so a broken edit logs once until edited again.
        self.last_fingerprint = current;

        let (script, external_applicator) = load_applicator_script(&self.base_dir);
        if lua_changed {
            let fresh_host =
                BaseRuntimeHost::start_from_base_dir(&self.base_dir, runtime, backend)?;
            *host = fresh_host;
            // Refresh composed patches after the previous host revokes its generation.
            host.refresh_ui()?;
            self.lua_generation = self.lua_generation.saturating_add(1);
        }
        self.applicator_script = script;
        self.reload_gen = self.reload_gen.saturating_add(1);
        Ok(Some(BaseHotReloadReport {
            reload_gen: self.reload_gen,
            external_applicator,
            lua_reloaded: lua_changed,
        }))
    }
}

/// Load `base_dir/ui/applicator.js` only when it declares the supported renderer protocol.
pub fn load_applicator_script(base_dir: &Path) -> (String, bool) {
    let ext_path = base_dir.join("ui").join("applicator.js");
    if let Ok(meta) = fs::symlink_metadata(&ext_path)
        && !meta.file_type().is_symlink()
        && meta.is_file()
        && let Ok(text) = fs::read_to_string(&ext_path)
        && crate::ui_patch_host::applicator_body(&text).is_some()
    {
        return (text, true);
    }
    (String::new(), false)
}

/// Fingerprint all non-symlink `.luau` files under `base_dir/scripts` and `base_dir/ui/applicator.js`.
pub fn scan_base_fingerprint(base_dir: &Path) -> BTreeMap<String, (u64, u128)> {
    let mut out = BTreeMap::new();
    let scripts_dir = base_dir.join("scripts");
    if scripts_dir.is_dir() {
        for entry in WalkDir::new(&scripts_dir)
            .follow_links(false)
            .into_iter()
            .filter_map(Result::ok)
        {
            if entry.file_type().is_symlink() || !entry.file_type().is_file() {
                continue;
            }
            if entry.path().extension().and_then(|e| e.to_str()) != Some("luau") {
                continue;
            }
            if let Some(stamp) = file_stamp(entry.path())
                && let Ok(rel) = entry.path().strip_prefix(base_dir)
            {
                out.insert(rel.to_string_lossy().replace('\\', "/"), stamp);
            }
        }
    }
    let applicator_path = base_dir.join("ui").join("applicator.js");
    if let Some(stamp) = file_stamp(&applicator_path) {
        out.insert("ui/applicator.js".to_string(), stamp);
    }
    out
}

fn file_stamp(path: &Path) -> Option<(u64, u128)> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return None;
    }
    let modified_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Some((meta.len(), modified_ns))
}

/// Fingerprint a script mod's files by content without following symbolic links.
///
/// Errors are returned rather than presenting an incomplete scan as a committed generation.
pub fn scan_script_mod_fingerprint(mod_dir: &Path) -> Result<ScriptFingerprint, String> {
    let root =
        simoder_mods::reject_reparse_or_symlink(mod_dir).map_err(|error| error.to_string())?;
    if !root.is_dir() {
        return Err(format!(
            "invalid script mod directory: {}",
            mod_dir.display()
        ));
    }
    let mut files = BTreeMap::new();
    let entries = WalkDir::new(mod_dir)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| {
            entry.depth() == 0 || !is_ignored_script_directory(entry.file_name())
        });
    for item in entries {
        let item = item.map_err(|error| error.to_string())?;
        let metadata = simoder_mods::reject_reparse_or_symlink(item.path())
            .map_err(|error| error.to_string())?;
        if !metadata.is_file() {
            continue;
        }
        let relative = item
            .path()
            .strip_prefix(mod_dir)
            .map_err(|error| error.to_string())?;
        let name = relative
            .to_str()
            .ok_or_else(|| "non-UTF-8 script mod path".to_string())?
            .replace('\\', "/");
        let mut file = fs::File::open(item.path()).map_err(|error| error.to_string())?;
        let mut hash = Sha256::new();
        let mut buffer = [0u8; 65536];
        loop {
            let count = file.read(&mut buffer).map_err(|error| error.to_string())?;
            if count == 0 {
                break;
            }
            hash.update(&buffer[..count]);
        }
        files.insert(name, hash.finalize().into());
    }
    Ok(files)
}

/// Recognize files consumed by a TypeScript generation or its asset snapshot.
#[cfg(windows)]
pub(crate) fn is_typescript_runtime_input(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name == "mod.toml"
        || (name.starts_with("scripts/")
            && simoder_typescript::has_script_extension(
                &name,
                simoder_typescript::COMPILER_SCRIPT_EXTENSIONS,
            ))
        || (name.starts_with("ui/images/") && name.ends_with(".png"))
        || ((name.starts_with("data/") || name.starts_with("locs/")) && name.ends_with(".toon"))
}

/// Revalidate only bounded TypeScript and asset inputs before committing a VM.
#[cfg(windows)]
pub(crate) fn scan_typescript_runtime_inputs(mod_dir: &Path) -> Result<ScriptFingerprint, String> {
    // Manifest (8 MiB), compiler sources (8 MiB), and script assets (4 MiB).
    const MAX_INPUT_BYTES: u64 = 20 * 1024 * 1024;
    const MAX_INPUT_ENTRIES: usize = 4096;
    let root =
        simoder_mods::reject_reparse_or_symlink(mod_dir).map_err(|error| error.to_string())?;
    if !root.is_dir() {
        return Err("invalid script mod directory".into());
    }
    let entries = WalkDir::new(mod_dir)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| {
            if entry.depth() == 0 {
                return true;
            }
            if is_ignored_script_directory(entry.file_name()) {
                return false;
            }
            let Ok(relative) = entry.path().strip_prefix(mod_dir) else {
                return false;
            };
            let name = relative
                .to_string_lossy()
                .replace('\\', "/")
                .to_ascii_lowercase();
            if entry.file_type().is_dir() || entry.file_type().is_symlink() {
                return matches!(
                    name.as_str(),
                    "scripts" | "ui" | "ui/images" | "data" | "locs"
                ) || name.starts_with("scripts/")
                    || name.starts_with("ui/images/")
                    || name.starts_with("data/")
                    || name.starts_with("locs/");
            }
            is_typescript_runtime_input(&name)
        });
    let mut files = BTreeMap::new();
    let mut remaining = MAX_INPUT_BYTES;
    for (index, item) in entries.enumerate() {
        if index >= MAX_INPUT_ENTRIES {
            return Err("TypeScript input entry limit exceeded".into());
        }
        let item = item.map_err(|error| error.to_string())?;
        let metadata = simoder_mods::reject_reparse_or_symlink(item.path())
            .map_err(|error| error.to_string())?;
        if !metadata.is_file() {
            continue;
        }
        let relative = item
            .path()
            .strip_prefix(mod_dir)
            .map_err(|error| error.to_string())?;
        let name = relative
            .to_str()
            .ok_or("non-UTF-8 TypeScript input path")?
            .replace('\\', "/")
            .to_ascii_lowercase();
        if !is_typescript_runtime_input(&name) {
            continue;
        }
        if metadata.len() > remaining {
            return Err("TypeScript input size limit exceeded".into());
        }
        let mut file = fs::File::open(item.path())
            .map_err(|error| error.to_string())?
            .take(remaining + 1);
        let mut hasher = Sha256::new();
        let mut buffer = [0u8; 65536];
        loop {
            let count = file.read(&mut buffer).map_err(|error| error.to_string())?;
            if count == 0 {
                break;
            }
            remaining = remaining
                .checked_sub(count as u64)
                .ok_or("TypeScript input size limit exceeded")?;
            hasher.update(&buffer[..count]);
        }
        if files
            .insert(name.clone(), hasher.finalize().into())
            .is_some()
        {
            return Err(format!("ambiguous TypeScript input path: {name}"));
        }
    }
    Ok(files)
}

#[cfg(test)]
mod script_fingerprint_tests {
    use super::{ScriptFingerprint, ScriptModChanges, scan_script_mod_fingerprint};

    /// TypeScript commit checks ignore unrelated large files but detect source edits.
    #[cfg(windows)]
    #[test]
    fn typescript_commit_scan_only_reads_bounded_runtime_inputs() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("scripts")).unwrap();
        std::fs::write(dir.path().join("mod.toml"), "manifest").unwrap();
        std::fs::write(dir.path().join("scripts/main.ts"), "first").unwrap();
        std::fs::create_dir(dir.path().join("scripts/node_modules")).unwrap();
        std::fs::write(
            dir.path().join("scripts/node_modules/ignored.ts"),
            "ignored",
        )
        .unwrap();
        let large = std::fs::File::create(dir.path().join("unrelated.bin")).unwrap();
        large.set_len(64 * 1024 * 1024).unwrap();
        let first = super::scan_typescript_runtime_inputs(dir.path()).unwrap();
        assert!(!first.contains_key("unrelated.bin"));
        assert!(!first.contains_key("scripts/node_modules/ignored.ts"));
        std::fs::write(dir.path().join("scripts/main.ts"), "other").unwrap();
        let second = super::scan_typescript_runtime_inputs(dir.path()).unwrap();
        assert_ne!(first, second);
    }

    /// TypeScript input scanning treats Windows path spelling consistently.
    #[cfg(windows)]
    #[test]
    fn typescript_scan_normalizes_windows_path_case() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("Scripts")).unwrap();
        std::fs::create_dir_all(dir.path().join("UI/Images")).unwrap();
        std::fs::write(dir.path().join("Scripts/MAIN.TS"), "first").unwrap();
        std::fs::write(dir.path().join("UI/Images/ICON.PNG"), "image").unwrap();
        let scan = super::scan_typescript_runtime_inputs(dir.path()).unwrap();
        assert!(scan.contains_key("scripts/main.ts"));
        assert!(scan.contains_key("ui/images/icon.png"));
    }

    /// The combined scan permits the separate manifest, source and asset budgets.
    #[cfg(windows)]
    #[test]
    fn typescript_scan_allows_combined_input_budgets() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("scripts")).unwrap();
        std::fs::create_dir(dir.path().join("data")).unwrap();
        for (path, size) in [
            ("mod.toml", 8),
            ("scripts/main.ts", 8),
            ("data/item.toon", 4),
        ] {
            std::fs::File::create(dir.path().join(path))
                .unwrap()
                .set_len(size * 1024 * 1024)
                .unwrap();
        }
        assert_eq!(
            super::scan_typescript_runtime_inputs(dir.path())
                .unwrap()
                .len(),
            3
        );
    }

    /// A compiler's source map may accompany emitted JS, but assets need a package transaction.
    #[cfg(windows)]
    #[test]
    fn recognizes_built_javascript_edits_without_publishing_asset_changes() {
        let paths = |values: &[&str]| {
            values
                .iter()
                .map(|value| (*value).to_owned())
                .collect::<Vec<_>>()
        };
        assert!(super::is_javascript_code_edit(&paths(&[
            "scripts/main.js",
            "scripts/main.js.map",
            "src/main.ts"
        ])));
        assert!(!super::is_javascript_code_edit(&paths(&["src/main.ts"])));
        assert!(!super::is_javascript_code_edit(&paths(&[
            "scripts/main.js",
            "locs/en.toon"
        ])));
        assert!(!super::is_javascript_code_edit(&paths(&[
            "scripts/main.js",
            "mod.toml"
        ])));
    }

    /// Load a JavaScript dependency and reject a failing initializer without a live host.
    #[cfg(windows)]
    #[test]
    fn stages_javascript_package_and_rejects_failed_enable() {
        let package = tempfile::tempdir().unwrap();
        let root = package.path();
        let scripts = root.join("scripts");
        std::fs::create_dir(&scripts).unwrap();
        std::fs::write(
            root.join("mod.toml"),
            r#"
schemaVersion = 2
format = "simoder.authoring"
[metadata]
id = "test.script"
name = "Script candidate"
version = "1.0.0"
author = "Test"
[scripts]
language = "js"
entry = "scripts/main.js"
budgetMs = 20
"#,
        )
        .unwrap();
        let helper = scripts.join("helper.js");
        std::fs::write(&helper, "module.exports = { value: 42 };").unwrap();
        std::fs::write(
            scripts.join("main.js"),
            r#"
const helper = require("./helper.js");
module.exports = { onEnable() {
    if (helper.value !== 42) throw new Error("replacement rejected");
} };
"#,
        )
        .unwrap();
        let validate =
            || super::validate_script_candidate(root, "test.script", root, Default::default());
        validate().unwrap();
        std::fs::write(&helper, "module.exports = { value: 0 };").unwrap();
        let error = validate().unwrap_err();
        assert!(error.contains("replacement rejected"), "{error}");
    }

    /// A partial or interrupted save must not become a stable candidate.
    #[test]
    fn reports_only_consecutive_matching_scans() {
        let mut changes = ScriptModChanges::default();
        let original = [("init.luau".to_string(), [1; 32])].into();
        let partial = [("init.luau".to_string(), [2; 32])].into();
        let saved = ScriptFingerprint::from([("locs/en.toon".to_string(), [3; 32])]);
        assert!(changes.observe(original).is_none());
        assert!(changes.observe(partial).is_none());
        assert!(changes.observe(saved.clone()).is_none());
        changes.interrupt();
        assert!(changes.observe(saved.clone()).is_none());
        assert_eq!(
            changes.observe(saved.clone()).unwrap(),
            ["init.luau", "locs/en.toon"]
        );
        assert!(changes.observe(saved).is_none());
    }

    /// Previously rejected files remain in the next edit until a successful commit.
    #[test]
    fn keeps_rejected_files_in_the_publication_diff() {
        let mut changes = ScriptModChanges::default();
        changes.observe(ScriptFingerprint::new());
        let mut edits = ScriptFingerprint::from([("unsupported".into(), [1; 32])]);
        changes.observe(edits.clone());
        assert_eq!(changes.observe(edits.clone()).unwrap(), ["unsupported"]);
        edits.insert("scripts/init.luau".into(), [2; 32]);
        changes.observe(edits.clone());
        assert_eq!(
            changes.observe(edits.clone()).unwrap(),
            ["scripts/init.luau", "unsupported"]
        );
        changes.accept(edits.clone());
        assert!(changes.observe(edits).is_none());
    }

    #[test]
    fn detects_equal_length_edits_additions_and_deletions() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("init.luau");
        std::fs::write(&file, "abc").unwrap();
        let first = scan_script_mod_fingerprint(dir.path()).unwrap();
        std::fs::write(&file, "def").unwrap();
        let second = scan_script_mod_fingerprint(dir.path()).unwrap();
        assert_ne!(first, second);
        let asset = dir.path().join("image.png");
        std::fs::write(&asset, "data").unwrap();
        assert_ne!(second, scan_script_mod_fingerprint(dir.path()).unwrap());
        std::fs::remove_file(asset).unwrap();
        assert_eq!(second, scan_script_mod_fingerprint(dir.path()).unwrap());
    }
}
