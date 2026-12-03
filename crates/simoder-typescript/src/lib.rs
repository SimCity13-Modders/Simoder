#![forbid(unsafe_code)]
//! Compile a bounded snapshot of a mod's TypeScript without Node.js.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Component, Path};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{Context, bail};
use oxc::ast::ast::{Argument, CallExpression, Expression, ImportExpression};
use oxc::ast_visit::{Visit, walk};
use rolldown::{Bundler, BundlerOptions, OutputFormat, SourceMapType, TsConfig};
use rolldown::plugin::{
    HookLoadArgs, HookLoadOutput, HookLoadReturn, HookResolveIdArgs, HookResolveIdOutput,
    HookResolveIdReturn, HookUsage, Plugin, PluginContext, SharedLoadPluginContext,
};
use rolldown_common::{BundlerTransformOptions, Either, JsxOptions, Output};
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

const MAX_SOURCE_BYTES: usize = 8 * 1024 * 1024;
const MAX_FILES: usize = 256;
const MAX_TREE_ENTRIES: usize = 2048;
const PREFIX: &str = "/simoder/";
/// Identifies the compiler and output contract for cache invalidation.
pub const CACHE_VERSION: &str = "rolldown-1.3.2-simoder-4";
static CACHE_KEY: OnceLock<Result<[u8; 32], String>> = OnceLock::new();

/// Compiled JavaScript and its V3 source map.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct CompiledTypeScript {
    /// A single QuickJS-compatible script with exported lifecycle functions.
    pub javascript: String,
    /// Source map corresponding to the emitted JavaScript.
    pub source_map: String,
    /// Fingerprint of the exact source snapshot used for this bundle.
    pub fingerprint: String,
    /// Whether the authenticated result was read from the cache.
    pub cache_hit: bool,
}

#[derive(Debug)]
struct Snapshot {
    files: BTreeMap<String, Arc<str>>,
    entry: String,
    cwd: std::path::PathBuf,
    diagnostic: Arc<Mutex<Option<String>>>,
}

/// Normalize module identifiers according to the host filesystem's case rules.
fn module_key(value: &str) -> String {
    if cfg!(windows) { value.to_ascii_lowercase() } else { value.to_owned() }
}

/// Exclude repository metadata and installed dependency directories from source scans.
pub fn is_ignored_directory(name: &std::ffi::OsStr) -> bool {
    name.to_str().is_some_and(|value| {
        if cfg!(windows) { value.eq_ignore_ascii_case(".git") || value.eq_ignore_ascii_case("node_modules") }
        else { matches!(value, ".git" | "node_modules") }
    })
}

/// Compile a mod's scripts from a bounded snapshot.
/// root: The mod directory containing `scripts/`.
/// entry: The manifest entry, relative to the mod directory.
/// Returns a standalone bundle and source map, or a diagnostic.
pub fn compile(root: &Path, entry: &str) -> anyhow::Result<CompiledTypeScript> {
    let snapshot = Snapshot::read(root, entry)?;
    compile_snapshot(snapshot)
}

/// Fingerprint all source and compiler inputs used for a TypeScript build.
/// root: The mod directory containing `scripts/`.
/// entry: The manifest entry relative to the mod directory.
/// Returns a stable content hash, or a diagnostic for invalid inputs.
pub fn source_fingerprint(root: &Path, entry: &str) -> anyhow::Result<String> {
    Ok(Snapshot::read(root, entry)?.fingerprint())
}

/// Create a random secret for authenticating a game session's compiler cache.
/// Returns a 256-bit secret sourced from the operating system.
pub fn new_cache_key() -> anyhow::Result<[u8; 32]> {
    let mut key = [0; 32];
    getrandom::fill(&mut key).map_err(|error| anyhow::anyhow!("cannot generate cache key: {error}"))?;
    Ok(key)
}

/// Load or compile a snapshot using the shared `mods/cache/typescript` cache.
/// root: The mod directory directly below the mods directory.
/// entry: The manifest entry relative to the mod directory.
/// Returns a compiled bundle and source map, or a diagnostic.
pub fn compile_cached(root: &Path, entry: &str) -> anyhow::Result<CompiledTypeScript> {
    let key = CACHE_KEY.get_or_init(|| {
        let mut key = [0; 32];
        getrandom::fill(&mut key).map(|_| key).map_err(|error| error.to_string())
    }).as_ref().map_err(|error| anyhow::anyhow!("cannot initialize TypeScript cache: {error}"))?;
    compile_cached_with_key(root, entry, key)
}

/// Load or compile using a private per-session cache authentication key.
/// root: The mod directory directly below the mods directory.
/// entry: The manifest entry relative to the mod directory.
/// key: A cryptographically random session secret shared only with trusted workers.
/// Returns a compiled bundle and source map, or a diagnostic.
pub fn compile_cached_with_key(root: &Path, entry: &str, key: &[u8; 32]) -> anyhow::Result<CompiledTypeScript> {
    let snapshot = Snapshot::read(root, entry)?;
    let fingerprint = snapshot.fingerprint();
    let mods = root.parent().context("mod directory has no parent")?;
    let cache = ensure_directory(&mods.join("cache"))?;
    let cache = ensure_directory(&cache.join("typescript"))?;
    let key_id = blake3::hash(key).to_hex().to_string();
    let generation = cache.join(format!("{fingerprint}-{}", &key_id[..16]));
    if let Some(result) = read_cache(&generation, &fingerprint, key) { return Ok(result); }
    let result = compile_snapshot(snapshot)?;
    let hashes = (
        hex::encode(Sha256::digest(result.javascript.as_bytes())),
        hex::encode(Sha256::digest(result.source_map.as_bytes())),
    );
    let signature = cache_signature(key, &fingerprint, &hashes.0, &hashes.1);
    let descriptor = serde_json::json!({
        "version": CACHE_VERSION,
        "fingerprint": fingerprint,
        "scriptSha256": hashes.0,
        "mapSha256": hashes.1,
        "signature": signature,
    });
    // Existing entries are immutable. If one is corrupted, execute the fresh result
    // without replacing anything at the untrusted cache path.
    if std::fs::symlink_metadata(&generation).is_ok() { return Ok(result); }
    let staging = tempfile::tempdir_in(&cache)?;
    std::fs::write(staging.path().join("script.js"), result.javascript.as_bytes())?;
    std::fs::write(staging.path().join("script.js.map"), result.source_map.as_bytes())?;
    std::fs::write(staging.path().join("generation.json"), serde_json::to_vec(&descriptor)?)?;
    if let Err(error) = std::fs::rename(staging.path(), &generation)
        && std::fs::symlink_metadata(&generation).is_err() { return Err(error.into()); }
    Ok(result)
}

fn cache_signature(key: &[u8; 32], fingerprint: &str, script: &str, map: &str) -> String {
    let mut hasher = blake3::Hasher::new_keyed(key);
    for field in [CACHE_VERSION, fingerprint, script, map] {
        hasher.update(field.as_bytes());
        hasher.update(&[0]);
    }
    hasher.finalize().to_hex().to_string()
}

fn ensure_directory(path: &Path) -> anyhow::Result<std::path::PathBuf> {
    match std::fs::create_dir(path) {
        Ok(()) => {},
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {},
        Err(error) => return Err(error.into()),
    }
    let metadata = std::fs::symlink_metadata(path)?;
    if !metadata.is_dir() || is_link(&metadata) { bail!("cache path must be an ordinary directory"); }
    Ok(path.to_path_buf())
}

fn read_cache(path: &Path, fingerprint: &str, key: &[u8; 32]) -> Option<CompiledTypeScript> {
    let metadata = std::fs::symlink_metadata(path).ok()?;
    if !metadata.is_dir() || is_link(&metadata) { return None; }
    let read = |name: &str, max: u64| read_bounded(&path.join(name), max as usize).ok();
    let descriptor: serde_json::Value = serde_json::from_slice(&read("generation.json", 4096)?).ok()?;
    if descriptor["version"].as_str()? != CACHE_VERSION || descriptor["fingerprint"].as_str()? != fingerprint { return None; }
    let javascript = read("script.js", MAX_SOURCE_BYTES as u64)?;
    let source_map = read("script.js.map", (MAX_SOURCE_BYTES * 4) as u64)?;
    let script_hash = descriptor["scriptSha256"].as_str()?;
    let map_hash = descriptor["mapSha256"].as_str()?;
    if descriptor["signature"].as_str()? != cache_signature(key, fingerprint, script_hash, map_hash)
        || script_hash != hex::encode(Sha256::digest(&javascript))
        || map_hash != hex::encode(Sha256::digest(&source_map)) { return None; }
    Some(CompiledTypeScript { javascript: String::from_utf8(javascript).ok()?, source_map: String::from_utf8(source_map).ok()?, fingerprint: fingerprint.to_owned(), cache_hit: true })
}

fn compile_snapshot(snapshot: Snapshot) -> anyhow::Result<CompiledTypeScript> {
    let fingerprint = snapshot.fingerprint();
    let entry_id = format!("{PREFIX}{}", snapshot.entry);
    let cwd = snapshot.cwd.clone();
    let diagnostic = Arc::clone(&snapshot.diagnostic);
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
    runtime.block_on(async move {
        let options = BundlerOptions {
            input: Some(vec![entry_id.into()]),
            cwd: Some(cwd),
            format: Some(OutputFormat::Iife),
            name: Some("__simoderTypescriptBundle".into()),
            file: Some("script.js".into()),
            sourcemap: Some(SourceMapType::File),
            tsconfig: Some(TsConfig::Auto(false)),
            transform: Some(BundlerTransformOptions {
                target: Some(Either::Left("es2020".into())),
                jsx: Some(Either::Right(JsxOptions {
                    import_source: Some("simoder-base/ui".into()),
                    ..Default::default()
                })),
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut bundler = Bundler::with_plugins(options, vec![Snapshot::new_shared(snapshot)])?;
        let output = bundler.generate().await.map_err(|error| {
            let detail = diagnostic.lock().ok().and_then(|value| value.clone());
            anyhow::anyhow!("{}", detail.unwrap_or_else(|| error.to_string()))
        })?;
        let mut chunks = output.assets.iter().filter_map(|asset| match asset {
            Output::Chunk(chunk) => Some(chunk),
            Output::Asset(_) => None,
        });
        let chunk = chunks.next().context("TypeScript compilation produced no bundle")?;
        if chunks.next().is_some() || !chunk.imports.is_empty() || !chunk.dynamic_imports.is_empty() {
            bail!("TypeScript compilation must produce one self-contained bundle");
        }
        let source_map = chunk.map.as_ref().context("TypeScript source map is missing")?.to_json_string();
        let javascript = format!(
            "{}\n;const __simoderLifecycle = typeof __simoderTypescriptBundle === 'undefined' ? {{}} : __simoderTypescriptBundle;\n\
             if (typeof module === 'object' && module) module.exports = __simoderLifecycle;\n\
             globalThis.onEnable = __simoderLifecycle.onEnable;\n\
             globalThis.onTick = __simoderLifecycle.onTick;\n\
             globalThis.onDisable = __simoderLifecycle.onDisable;\n",
            chunk.code
        );
        if javascript.len() > MAX_SOURCE_BYTES {
            bail!("TypeScript bundle exceeds the script size limit");
        }
        Ok(CompiledTypeScript { javascript, source_map, fingerprint, cache_hit: false })
    })
}

impl Snapshot {
    fn fingerprint(&self) -> String {
        let mut digest = Sha256::new();
        digest.update(CACHE_VERSION.as_bytes());
        digest.update([0]);
        digest.update(self.entry.as_bytes());
        for (path, text) in &self.files {
            digest.update([0]);
            digest.update(path.as_bytes());
            digest.update([0]);
            digest.update((text.len() as u64).to_le_bytes());
            digest.update(text.as_bytes());
        }
        hex::encode(digest.finalize())
    }

    fn read(root: &Path, entry: &str) -> anyhow::Result<Self> {
        let entry = entry.strip_prefix("scripts/").context("entry must be under scripts/")?;
        let entry = module_key(entry);
        if !matches!(Path::new(&entry).extension().and_then(|v| v.to_str()), Some("ts" | "tsx"))
            || Path::new(&entry).components().any(|c| !matches!(c, Component::Normal(_)))
        {
            bail!("entry must be a relative .ts or .tsx script");
        }
        let scripts = root.join("scripts");
        let meta = std::fs::symlink_metadata(&scripts)?;
        if !meta.is_dir() || is_link(&meta) { bail!("scripts must be an ordinary directory"); }
        let mut files = BTreeMap::new();
        let mut total = 0usize;
        let entries = WalkDir::new(&scripts).follow_links(false).into_iter().filter_entry(|entry| {
            entry.depth() == 0 || !is_ignored_directory(entry.file_name())
        });
        for (index, item) in entries.enumerate() {
            if index >= MAX_TREE_ENTRIES { bail!("TypeScript source tree entry limit exceeded"); }
            let item = item?;
            let metadata = std::fs::symlink_metadata(item.path())?;
            if is_link(&metadata) { bail!("links are not allowed in scripts/"); }
            if !metadata.is_file() { continue; }
            let relative = module_key(&item.path().strip_prefix(&scripts)?.to_str().context("non-UTF-8 script path")?.replace('\\', "/"));
            if !(relative.ends_with(".ts") || relative.ends_with(".tsx")) || relative.ends_with(".d.ts") { continue; }
            let bytes = read_bounded(item.path(), MAX_SOURCE_BYTES - total)?;
            total = total.checked_add(bytes.len()).context("source size overflow")?;
            if total > MAX_SOURCE_BYTES || files.len() >= MAX_FILES { bail!("TypeScript source limits exceeded"); }
            let text = String::from_utf8(bytes).context("TypeScript source must be UTF-8")?;
            if files.insert(relative.clone(), Arc::from(text)).is_some() { bail!("ambiguous TypeScript path: {relative}"); }
        }
        // Base owns this shared JSX runtime; it is the only permitted non-local module.
        if let Some(mods) = root.parent() {
            let base = mods.join("simoder.base");
            let ui = base.join("ui");
            let runtime = ui.join("jsx-runtime.js");
            if runtime.exists() {
                for path in [&base, &ui, &runtime] {
                    if is_link(&std::fs::symlink_metadata(path)?) { bail!("Base JSX runtime must not use links"); }
                }
                let bytes = read_bounded(&runtime, MAX_SOURCE_BYTES - total)?;
                total = total.checked_add(bytes.len()).context("source size overflow")?;
                if total > MAX_SOURCE_BYTES { bail!("TypeScript source limits exceeded"); }
                files.insert("__simoder_base__/jsx-runtime.js".into(), Arc::from(String::from_utf8(bytes)?));
            }
        }
        if !files.contains_key(&entry) { bail!("TypeScript entry not found"); }
        let cwd = root.parent().context("mod directory has no parent")?.canonicalize()?;
        Ok(Self { files, entry, cwd, diagnostic: Arc::new(Mutex::new(None)) })
    }
}

fn is_link(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    { meta.file_type().is_symlink() }
}

fn read_bounded(path: &Path, limit: usize) -> anyhow::Result<Vec<u8>> {
    let meta = std::fs::symlink_metadata(path)?;
    if !meta.is_file() || is_link(&meta) || meta.len() > limit as u64 {
        bail!("file is not ordinary or exceeds the size limit: {}", path.display());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)?.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit { bail!("file exceeds the size limit: {}", path.display()); }
    Ok(bytes)
}

impl Plugin for Snapshot {
    fn name(&self) -> Cow<'static, str> { "simoder-typescript-snapshot".into() }
    fn register_hook_usage(&self) -> HookUsage { HookUsage::ResolveId | HookUsage::Load }

    async fn resolve_id(&self, _: &PluginContext, args: &HookResolveIdArgs<'_>) -> HookResolveIdReturn {
        if args.is_entry {
            return Ok(Some(HookResolveIdOutput::from_id(format!("{PREFIX}{}", self.entry))));
        }
        if args.specifier == "simoder-base/ui/jsx-runtime" {
            let path = "__simoder_base__/jsx-runtime.js";
            if !self.files.contains_key(path) { bail!("Simoder-Base JSX runtime is missing"); }
            return Ok(Some(HookResolveIdOutput::from_id(format!("{PREFIX}{path}"))));
        }
        if !args.specifier.starts_with("./") && !args.specifier.starts_with("../") {
            bail!("only relative TypeScript imports are supported: {}", args.specifier);
        }
        let importer = args.importer.and_then(|id| id.strip_prefix(PREFIX)).context("invalid importer")?;
        let mut parts: Vec<&str> = importer.split('/').collect();
        parts.pop();
        for part in args.specifier.split('/') {
            match part {
                "" | "." => {},
                ".." => { if parts.pop().is_none() { bail!("import escapes scripts/"); } },
                value if value.contains('\\') || value.contains(':') => bail!("invalid import path"),
                value => parts.push(value),
            }
        }
        let base = module_key(&parts.join("/"));
        let stem = base.strip_suffix(".js").unwrap_or(&base);
        let candidates = [base.clone(), format!("{stem}.ts"), format!("{stem}.tsx"), format!("{base}/index.ts"), format!("{base}/index.tsx")];
        let path = candidates.iter().find(|candidate| self.files.contains_key(*candidate))
            .with_context(|| format!("TypeScript import not found: {}", args.specifier))?;
        Ok(Some(HookResolveIdOutput::from_id(format!("{PREFIX}{path}"))))
    }

    async fn load(&self, _: SharedLoadPluginContext, args: &HookLoadArgs<'_>) -> HookLoadReturn {
        let path = args.id.strip_prefix(PREFIX).context("invalid module identifier")?;
        let code = self.files.get(path).context("module absent from snapshot")?;
        if (path.ends_with(".ts") || path.ends_with(".tsx"))
            && let Err(error) = validate_imports(path, code) {
            if let Ok(mut diagnostic) = self.diagnostic.lock() { *diagnostic = Some(error.to_string()); }
            return Err(error);
        }
        Ok(Some(HookLoadOutput { code: code.as_ref().into(), ..Default::default() }))
    }
}

fn validate_imports(path: &str, code: &str) -> anyhow::Result<()> {
    let allocator = oxc::allocator::Allocator::default();
    let source_type = oxc::span::SourceType::from_path(Path::new(path))?;
    let parsed = oxc::parser::Parser::new(&allocator, code, source_type).parse();
    if !parsed.diagnostics.is_empty() { bail!("invalid TypeScript syntax in {path}: {:?}", parsed.diagnostics); }
    let mut validator = ImportValidator::default();
    validator.visit_program(&parsed.program);
    if validator.unsupported { bail!("dynamic imports and nonliteral require are not supported in {path}"); }
    Ok(())
}

#[derive(Default)]
struct ImportValidator { unsupported: bool }

impl<'a> Visit<'a> for ImportValidator {
    fn visit_import_expression(&mut self, node: &ImportExpression<'a>) {
        self.unsupported = true;
        walk::walk_import_expression(self, node);
    }

    fn visit_call_expression(&mut self, node: &CallExpression<'a>) {
        if matches!(&node.callee, Expression::Identifier(name) if name.name == "require")
            && !matches!(node.arguments.first(), Some(Argument::StringLiteral(_))) {
            self.unsupported = true;
        }
        walk::walk_call_expression(self, node);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Compile a TS-only module graph and reject paths outside its snapshot.
    #[test]
    fn compiles_local_typescript_and_rejects_escape() {
        let root = tempfile::tempdir().unwrap();
        let package = root.path().join("mods").join("example");
        let scripts = package.join("scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        std::fs::write(scripts.join("value.ts"), "export const value: string = 'compiled';").unwrap();
        std::fs::write(scripts.join("unused.ts"), "export function unfinished( {").unwrap();
        std::fs::write(scripts.join("main.ts"), "import { value } from './value'; export function onEnable(): void { simoder.log(value); }").unwrap();
        let result = compile_cached(&package, "scripts/main.ts").unwrap();
        assert!(result.javascript.contains("compiled"));
        assert!(result.javascript.contains("globalThis.onEnable"));
        assert!(result.source_map.contains("main.ts"));
        let cached = compile_cached(&package, "scripts/main.ts").unwrap();
        assert!(cached.cache_hit);
        assert_eq!(result.javascript, cached.javascript);

        std::fs::write(scripts.join("main.ts"), "import '../secret'; export function onEnable() {};").unwrap();
        assert!(compile_cached(&package, "scripts/main.ts").is_err());
        std::fs::write(scripts.join("main.ts"), "export function onEnable( {;").unwrap();
        let error = compile_cached(&package, "scripts/main.ts").err().unwrap().to_string();
        assert!(error.contains("main.ts") && error.contains("syntax"), "{error}");
        std::fs::write(scripts.join("main.ts"), "export function onEnable() { const path = './value'; import(path); }").unwrap();
        assert!(compile(&package, "scripts/main.ts").is_err());
        std::fs::write(scripts.join("main.ts"), "export function onEnable() { const path = './value'; require(path); }").unwrap();
        assert!(compile(&package, "scripts/main.ts").is_err());
    }

    /// Resolve the trusted Base JSX runtime for an actual TSX expression.
    #[test]
    fn compiles_tsx_with_base_runtime() {
        let temp = tempfile::tempdir().unwrap();
        let mods = temp.path().join("mods");
        let package = mods.join("example");
        let scripts = package.join("scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        let ui = mods.join("simoder.base").join("ui");
        std::fs::create_dir_all(&ui).unwrap();
        std::fs::write(ui.join("jsx-runtime.js"), "export function jsx(type, props) { return {type, props}; } export const jsxs = jsx;").unwrap();
        std::fs::write(scripts.join("main.tsx"), "export function onEnable() { const node = <panel title='Hello'/>; simoder.log(node.props.title); }").unwrap();
        let result = compile(&package, "scripts/main.tsx").unwrap();
        assert!(result.javascript.contains("Hello"));
    }

    /// Resolve TypeScript paths using Windows case-insensitive filesystem rules.
    #[cfg(windows)]
    #[test]
    fn resolves_windows_case_variants() {
        let temp = tempfile::tempdir().unwrap();
        let package = temp.path().join("mods").join("example");
        let scripts = package.join("Scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        std::fs::write(scripts.join("MAIN.TS"), "import { value } from './VaLuE'; export function onEnable() { simoder.log(value); }").unwrap();
        std::fs::write(scripts.join("VALUE.TS"), "export const value = 'case-safe';").unwrap();
        std::fs::create_dir(scripts.join("NODE_MODULES")).unwrap();
        std::fs::write(scripts.join("NODE_MODULES/broken.ts"), "invalid !! code").unwrap();
        let result = compile(&package, "scripts/main.ts").unwrap();
        assert!(result.javascript.contains("case-safe"));
    }

    /// A cache descriptor supplied by a mod cannot authenticate its own JavaScript.
    #[test]
    fn ignores_prepopulated_cache_until_compiled_in_process() {
        let temp = tempfile::tempdir().unwrap();
        let mods = temp.path().join("mods");
        let package = mods.join("example");
        let scripts = package.join("scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        std::fs::write(scripts.join("main.ts"), "export function onEnable() { simoder.log('safe'); }").unwrap();
        let fingerprint = source_fingerprint(&package, "scripts/main.ts").unwrap();
        let key = [42; 32];
        let key_id = blake3::hash(&key).to_hex().to_string();
        let cache = mods.join("cache/typescript").join(format!("{fingerprint}-{}", &key_id[..16]));
        std::fs::create_dir_all(&cache).unwrap();
        let fake = "simoder.log('injected')";
        let map = "{}";
        std::fs::write(cache.join("script.js"), fake).unwrap();
        std::fs::write(cache.join("script.js.map"), map).unwrap();
        std::fs::write(cache.join("generation.json"), serde_json::to_vec(&serde_json::json!({
            "version": CACHE_VERSION, "fingerprint": fingerprint,
            "scriptSha256": hex::encode(Sha256::digest(fake.as_bytes())),
            "mapSha256": hex::encode(Sha256::digest(map.as_bytes())),
        })).unwrap()).unwrap();
        let result = compile_cached_with_key(&package, "scripts/main.ts", &key).unwrap();
        assert!(result.javascript.contains("safe"));
        assert!(!result.javascript.contains("injected"));
    }
}
