#![forbid(unsafe_code)]
//! Compile a bounded snapshot of a mod's TypeScript without Node.js.

mod esm;
mod limits;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

use anyhow::{Context, bail};
use oxc::ast::ast::{Argument, CallExpression, Expression, ImportExpression};
use oxc::ast_visit::{Visit, walk};
use oxc::codegen::{Codegen, CodegenOptions};
use oxc::semantic::SemanticBuilder;
use oxc::transformer::{JsxOptions, JsxRuntime, Module, TransformOptions, Transformer};
use oxc_sourcemap::ConcatSourceMapBuilder;
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

pub use limits::{
    MAX_FILES, MAX_FILES_CEILING, MAX_FILES_ENV, MAX_SOURCE_BYTES, MAX_SOURCE_BYTES_CEILING,
    MAX_SOURCE_BYTES_ENV, MAX_TREE_ENTRIES, MAX_TREE_ENTRIES_CEILING, MAX_TREE_ENTRIES_ENV,
    TypeScriptLimits, limits as type_script_limits,
};
/// Identifies the compiler and output contract for cache invalidation.
pub const CACHE_VERSION: &str = "oxc-0.158.0-simoder-5";
/// File extensions accepted by the `oxc` compiler pipeline (TypeScript, TSX, JSX, and JS modules).
pub const COMPILER_SCRIPT_EXTENSIONS: &[&str] = &["ts", "tsx", "jsx", "js", "mjs", "cjs"];
/// File extensions accepted when compiling a `language = "js"` package with JSX via `oxc`.
pub const JS_COMPILER_EXTENSIONS: &[&str] = &["jsx", "js", "mjs", "cjs"];
static CACHE_KEY: OnceLock<Result<[u8; 32], String>> = OnceLock::new();

/// Check whether `path` has one of `extensions` (case-insensitively) and is not a `.d.ts` declaration file.
pub fn has_script_extension(path: &str, extensions: &[&str]) -> bool {
    if path.to_ascii_lowercase().ends_with(".d.ts") {
        return false;
    }
    Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            extensions
                .iter()
                .any(|allowed| ext.eq_ignore_ascii_case(allowed))
        })
}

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
    files: BTreeMap<String, String>,
    entry: String,
    cwd: PathBuf,
}

/// Normalize module identifiers according to the host filesystem's case rules.
fn module_key(value: &str) -> String {
    if cfg!(windows) {
        value.to_ascii_lowercase()
    } else {
        value.to_owned()
    }
}

/// Exclude repository metadata and installed dependency directories from source scans.
pub fn is_ignored_directory(name: &std::ffi::OsStr) -> bool {
    name.to_str().is_some_and(|value| {
        if cfg!(windows) {
            value.eq_ignore_ascii_case(".git") || value.eq_ignore_ascii_case("node_modules")
        } else {
            matches!(value, ".git" | "node_modules")
        }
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
    getrandom::fill(&mut key)
        .map_err(|error| anyhow::anyhow!("cannot generate cache key: {error}"))?;
    Ok(key)
}

/// Load or compile a snapshot using the shared `mods/cache/typescript` cache.
/// root: The mod directory directly below the mods directory.
/// entry: The manifest entry relative to the mod directory.
/// Returns a compiled bundle and source map, or a diagnostic.
pub fn compile_cached(root: &Path, entry: &str) -> anyhow::Result<CompiledTypeScript> {
    let key = CACHE_KEY
        .get_or_init(|| {
            let mut key = [0; 32];
            getrandom::fill(&mut key)
                .map(|_| key)
                .map_err(|error| error.to_string())
        })
        .as_ref()
        .map_err(|error| anyhow::anyhow!("cannot initialize TypeScript cache: {error}"))?;
    compile_cached_with_key(root, entry, key)
}

/// Check whether a valid authenticated bundle already exists in the cache.
/// root: The mod directory directly below the mods directory.
/// entry: The manifest entry relative to the mod directory.
/// key: A cryptographically random session secret shared only with trusted workers.
/// Returns `Ok(Some(bundle))` on cache hit, `Ok(None)` on cache miss, or an input diagnostic.
pub fn read_cached_with_key(
    root: &Path,
    entry: &str,
    key: &[u8; 32],
) -> anyhow::Result<Option<CompiledTypeScript>> {
    let snapshot = Snapshot::read(root, entry)?;
    let fingerprint = snapshot.fingerprint();
    let (_, generation) = cache_paths(root, &fingerprint, key, false)?;
    Ok(read_cache(&generation, &fingerprint, key))
}

/// Load or compile using a private per-session cache authentication key.
/// root: The mod directory directly below the mods directory.
/// entry: The manifest entry relative to the mod directory.
/// key: A cryptographically random session secret shared only with trusted workers.
/// Returns a compiled bundle and source map, or a diagnostic.
pub fn compile_cached_with_key(
    root: &Path,
    entry: &str,
    key: &[u8; 32],
) -> anyhow::Result<CompiledTypeScript> {
    let snapshot = Snapshot::read(root, entry)?;
    let fingerprint = snapshot.fingerprint();
    let (cache, generation) = cache_paths(root, &fingerprint, key, true)?;
    if let Some(result) = read_cache(&generation, &fingerprint, key) {
        return Ok(result);
    }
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
    if std::fs::symlink_metadata(&generation).is_ok() {
        return Ok(result);
    }
    let staging = tempfile::tempdir_in(&cache)?;
    std::fs::write(
        staging.path().join("script.js"),
        result.javascript.as_bytes(),
    )?;
    std::fs::write(
        staging.path().join("script.js.map"),
        result.source_map.as_bytes(),
    )?;
    std::fs::write(
        staging.path().join("generation.json"),
        serde_json::to_vec(&descriptor)?,
    )?;
    if let Err(error) = std::fs::rename(staging.path(), &generation)
        && std::fs::symlink_metadata(&generation).is_err()
    {
        return Err(error.into());
    }
    Ok(result)
}

fn cache_paths(
    root: &Path,
    fingerprint: &str,
    key: &[u8; 32],
    create: bool,
) -> anyhow::Result<(PathBuf, PathBuf)> {
    let mods = root.parent().context("mod directory has no parent")?;
    let cache_root = mods.join("cache");
    let ts_cache = cache_root.join("typescript");
    let cache = if create {
        let _ = ensure_directory(&cache_root)?;
        ensure_directory(&ts_cache)?
    } else {
        ts_cache
    };
    let key_id = blake3::hash(key).to_hex().to_string();
    let generation = cache.join(format!("{fingerprint}-{}", &key_id[..16]));
    Ok((cache, generation))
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
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    let metadata = simoder_formats::reject_reparse_or_symlink(path)?;
    if !metadata.is_dir() {
        bail!("cache path must be an ordinary directory");
    }
    Ok(path.to_path_buf())
}

fn read_cache(path: &Path, fingerprint: &str, key: &[u8; 32]) -> Option<CompiledTypeScript> {
    let limits = limits::limits();
    let metadata = simoder_formats::reject_reparse_or_symlink(path).ok()?;
    if !metadata.is_dir() {
        return None;
    }
    let read = |name: &str, max: u64| read_bounded(&path.join(name), max as usize).ok();
    let descriptor: serde_json::Value =
        serde_json::from_slice(&read("generation.json", 4096)?).ok()?;
    if descriptor["version"].as_str()? != CACHE_VERSION
        || descriptor["fingerprint"].as_str()? != fingerprint
    {
        return None;
    }
    let javascript = read("script.js", limits.max_source_bytes as u64)?;
    let source_map = read("script.js.map", (limits.max_source_bytes * 4) as u64)?;
    let script_hash = descriptor["scriptSha256"].as_str()?;
    let map_hash = descriptor["mapSha256"].as_str()?;
    if descriptor["signature"].as_str()? != cache_signature(key, fingerprint, script_hash, map_hash)
        || script_hash != hex::encode(Sha256::digest(&javascript))
        || map_hash != hex::encode(Sha256::digest(&source_map))
    {
        return None;
    }
    Some(CompiledTypeScript {
        javascript: String::from_utf8(javascript).ok()?,
        source_map: String::from_utf8(source_map).ok()?,
        fingerprint: fingerprint.to_owned(),
        cache_hit: true,
    })
}

fn compile_snapshot(snapshot: Snapshot) -> anyhow::Result<CompiledTypeScript> {
    let fingerprint = snapshot.fingerprint();
    let mut visited = BTreeSet::new();
    let mut queue = VecDeque::new();
    visited.insert(snapshot.entry.clone());
    queue.push_back(snapshot.entry.clone());

    let mut modules = Vec::new();
    let mut resolutions: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();

    while let Some(module_path) = queue.pop_front() {
        let code = snapshot
            .files
            .get(&module_path)
            .context("module absent from snapshot")?;
        let compiled = compile_module(&snapshot.cwd, &module_path, code)?;
        let mut module_resolutions = BTreeMap::new();
        for specifier in compiled.requires {
            let resolved = snapshot.resolve_import(&module_path, &specifier)?;
            if visited.insert(resolved.clone()) {
                queue.push_back(resolved.clone());
            }
            module_resolutions.insert(specifier, resolved);
        }
        resolutions.insert(module_path.clone(), module_resolutions);
        modules.push((module_path, compiled.code, compiled.map));
    }

    let mut javascript = String::from(
        "(function() {\n\
         const __simoderModules = Object.create(null);\n\
         const __simoderCache = Object.create(null);\n\
         const __simoderResolutions = ",
    );
    javascript.push_str(&serde_json::to_string(&resolutions)?);
    javascript.push_str(
        ";\n\
         function __simoderLoad(id) {\n\
           if (Object.prototype.hasOwnProperty.call(__simoderCache, id)) return __simoderCache[id].exports;\n\
           const factory = __simoderModules[id];\n\
           if (!factory) throw new Error('Module factory missing: ' + id);\n\
           const module = { exports: {} };\n\
           __simoderCache[id] = module;\n\
           factory((next) => __simoderRequire(id, next), module, module.exports);\n\
           return module.exports;\n\
         }\n\
         function __simoderRequire(from, specifier) {\n\
           const table = __simoderResolutions[from];\n\
           const id = table && table[specifier];\n\
           if (!id) throw new Error('Module not found: ' + specifier);\n\
           return __simoderLoad(id);\n\
         }\n",
    );

    let mut line_offset = javascript.bytes().filter(|&byte| byte == b'\n').count() as u32;
    let mut owned_maps = Vec::new();

    for (module_path, code, map) in modules {
        let header = format!(
            "__simoderModules[{}] = function(require, module, exports) {{\n",
            serde_json::to_string(&module_path)?
        );
        javascript.push_str(&header);
        line_offset += 1;
        if let Some(map) = map {
            owned_maps.push((map, line_offset));
        }
        javascript.push_str(&code);
        if !code.ends_with('\n') {
            javascript.push('\n');
        }
        line_offset += code.bytes().filter(|&byte| byte == b'\n').count() as u32
            + u32::from(!code.ends_with('\n'));
        javascript.push_str("};\n");
        line_offset += 1;
    }

    javascript.push_str(&format!(
        "const __simoderLifecycle = __simoderLoad({}) || {{}};\n\
         if (typeof module === 'object' && module) module.exports = __simoderLifecycle;\n\
         globalThis.onEnable = __simoderLifecycle.onEnable;\n\
         globalThis.onTick = __simoderLifecycle.onTick;\n\
         globalThis.onDisable = __simoderLifecycle.onDisable;\n\
         }})();\n",
        serde_json::to_string(&snapshot.entry)?,
    ));

    if javascript.len() > limits::limits().max_source_bytes {
        bail!("TypeScript bundle exceeds the script size limit");
    }
    let source_map = ConcatSourceMapBuilder::from_owned_sourcemaps(owned_maps)
        .into_sourcemap()
        .to_json_string();
    Ok(CompiledTypeScript {
        javascript,
        source_map,
        fingerprint,
        cache_hit: false,
    })
}

struct CompiledModule {
    code: String,
    map: Option<oxc_sourcemap::SourceMap<'static>>,
    requires: Vec<String>,
}

fn compile_module(cwd: &Path, path: &str, code: &str) -> anyhow::Result<CompiledModule> {
    let allocator = oxc::allocator::Allocator::default();
    let source_type = oxc::span::SourceType::from_path(Path::new(path))?;
    let parsed = oxc::parser::Parser::new(&allocator, code, source_type).parse();
    if !parsed.diagnostics.is_empty() {
        bail!(
            "invalid TypeScript syntax in {path}: {:?}",
            parsed.diagnostics
        );
    }
    let mut program = parsed.program;
    if path.ends_with(".ts") || path.ends_with(".tsx") || path.ends_with(".jsx") {
        let mut validator = ImportValidator::default();
        validator.visit_program(&program);
        if validator.unsupported {
            bail!("dynamic imports and nonliteral require are not supported in {path}");
        }
    }

    let semantic = SemanticBuilder::new()
        .with_excess_capacity(2.0)
        .build(&program);
    if !semantic.diagnostics.is_empty() {
        bail!(
            "invalid TypeScript semantics in {path}: {:?}",
            semantic.diagnostics
        );
    }

    let mut options =
        TransformOptions::from_target("es2020").map_err(|error| anyhow::anyhow!(error))?;
    options.cwd = cwd.to_path_buf();
    options.env.module = Module::CommonJS;
    options.jsx = JsxOptions {
        runtime: JsxRuntime::Automatic,
        import_source: Some("simoder-base/ui".into()),
        ..Default::default()
    };

    let ret = Transformer::new(&allocator, Path::new(path), &options)
        .build_with_scoping(semantic.semantic.into_scoping(), &mut program);
    if !ret.diagnostics.is_empty() {
        bail!(
            "TypeScript transform failed in {path}: {:?}",
            ret.diagnostics
        );
    }

    esm::lower_to_commonjs(&allocator, &mut program);

    let mut collector = RequireCollector::default();
    collector.visit_program(&program);

    let generated = Codegen::new()
        .with_options(CodegenOptions {
            source_map_path: Some(PathBuf::from(path)),
            ..Default::default()
        })
        .build(&program);

    Ok(CompiledModule {
        code: generated.code,
        map: generated.map.map(|map| map.into_owned()),
        requires: collector.requires,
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
        Self::read_with_limits(root, entry, limits::limits())
    }

    /// Read the bounded source snapshot against explicit limits (tests and callers that already
    /// resolved the process policy).
    fn read_with_limits(
        root: &Path,
        entry: &str,
        limits: TypeScriptLimits,
    ) -> anyhow::Result<Self> {
        let entry = entry
            .strip_prefix("scripts/")
            .context("entry must be under scripts/")?;
        let entry = module_key(entry);
        if !has_script_extension(&entry, COMPILER_SCRIPT_EXTENSIONS)
            || Path::new(&entry)
                .components()
                .any(|c| !matches!(c, Component::Normal(_)))
        {
            bail!("entry must be a relative .ts, .tsx, .jsx, or .js script");
        }
        let scripts = root.join("scripts");
        let meta = simoder_formats::reject_reparse_or_symlink(&scripts)?;
        if !meta.is_dir() {
            bail!("scripts must be an ordinary directory");
        }
        let mut files = BTreeMap::new();
        let mut total = 0usize;
        let entries = WalkDir::new(&scripts)
            .follow_links(false)
            .into_iter()
            .filter_entry(|entry| entry.depth() == 0 || !is_ignored_directory(entry.file_name()));
        for (index, item) in entries.enumerate() {
            if index >= limits.max_tree_entries {
                bail!(
                    "TypeScript source tree entry limit ({}) exceeded; raise {}",
                    limits.max_tree_entries,
                    limits::MAX_TREE_ENTRIES_ENV
                );
            }
            let item = item?;
            let metadata = simoder_formats::reject_reparse_or_symlink(item.path())
                .map_err(|error| anyhow::anyhow!("links are not allowed in scripts/: {error}"))?;
            if !metadata.is_file() {
                continue;
            }
            let relative = module_key(
                &item
                    .path()
                    .strip_prefix(&scripts)?
                    .to_str()
                    .context("non-UTF-8 script path")?
                    .replace('\\', "/"),
            );
            if !has_script_extension(&relative, COMPILER_SCRIPT_EXTENSIONS) {
                continue;
            }
            let bytes = read_bounded(item.path(), limits.max_source_bytes.saturating_sub(total))?;
            total = total
                .checked_add(bytes.len())
                .context("source size overflow")?;
            if total > limits.max_source_bytes || files.len() >= limits.max_files {
                bail!(
                    "TypeScript source limits exceeded (max {} bytes, {} files; see {} / {})",
                    limits.max_source_bytes,
                    limits.max_files,
                    limits::MAX_SOURCE_BYTES_ENV,
                    limits::MAX_FILES_ENV
                );
            }
            let text = String::from_utf8(bytes).context("TypeScript source must be UTF-8")?;
            if files.insert(relative.clone(), text).is_some() {
                bail!("ambiguous TypeScript path: {relative}");
            }
        }
        // Base owns this shared JSX runtime; it is the only permitted non-local module.
        if let Some(mods) = root.parent() {
            let base = mods.join("simoder.base");
            let ui = base.join("ui");
            let runtime = ui.join("jsx-runtime.js");
            if runtime.exists() {
                for path in [&base, &ui, &runtime] {
                    simoder_formats::reject_reparse_or_symlink(path).map_err(|error| {
                        anyhow::anyhow!("Base JSX runtime must not use links: {error}")
                    })?;
                }
                let bytes = read_bounded(&runtime, limits.max_source_bytes.saturating_sub(total))?;
                total = total
                    .checked_add(bytes.len())
                    .context("source size overflow")?;
                if total > limits.max_source_bytes {
                    bail!(
                        "TypeScript source limits exceeded (max {} bytes; set {})",
                        limits.max_source_bytes,
                        limits::MAX_SOURCE_BYTES_ENV
                    );
                }
                files.insert(
                    "__simoder_base__/jsx-runtime.js".into(),
                    String::from_utf8(bytes)?,
                );
            }
        }
        if !files.contains_key(&entry) {
            bail!("TypeScript entry not found");
        }
        let cwd = root
            .parent()
            .context("mod directory has no parent")?
            .canonicalize()?;
        Ok(Self { files, entry, cwd })
    }

    fn resolve_import(&self, importer: &str, specifier: &str) -> anyhow::Result<String> {
        if specifier == "simoder-base/ui/jsx-runtime" {
            let path = "__simoder_base__/jsx-runtime.js";
            if !self.files.contains_key(path) {
                bail!("Simoder-Base JSX runtime is missing");
            }
            return Ok(path.to_owned());
        }
        if !specifier.starts_with("./") && !specifier.starts_with("../") {
            bail!("only relative TypeScript imports are supported: {specifier}");
        }
        let mut parts: Vec<&str> = importer.split('/').collect();
        parts.pop();
        for part in specifier.split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    if parts.pop().is_none() {
                        bail!("import escapes scripts/");
                    }
                }
                value if value.contains('\\') || value.contains(':') => {
                    bail!("invalid import path")
                }
                value => parts.push(value),
            }
        }
        let base = module_key(&parts.join("/"));
        let stem = base.strip_suffix(".js").unwrap_or(&base);
        let candidates = [
            base.clone(),
            format!("{stem}.ts"),
            format!("{stem}.tsx"),
            format!("{stem}.jsx"),
            format!("{stem}.js"),
            format!("{base}/index.ts"),
            format!("{base}/index.tsx"),
            format!("{base}/index.jsx"),
            format!("{base}/index.js"),
        ];
        candidates
            .into_iter()
            .find(|candidate| self.files.contains_key(candidate))
            .with_context(|| format!("TypeScript import not found: {specifier}"))
    }
}

fn read_bounded(path: &Path, limit: usize) -> anyhow::Result<Vec<u8>> {
    let meta = simoder_formats::reject_reparse_or_symlink(path)?;
    if !meta.is_file() || meta.len() > limit as u64 {
        bail!(
            "file is not ordinary or exceeds the size limit: {}",
            path.display()
        );
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        bail!("file exceeds the size limit: {}", path.display());
    }
    Ok(bytes)
}

#[derive(Default)]
struct RequireCollector {
    requires: Vec<String>,
}

impl<'a> Visit<'a> for RequireCollector {
    fn visit_call_expression(&mut self, node: &CallExpression<'a>) {
        if matches!(&node.callee, Expression::Identifier(name) if name.name == "require")
            && let Some(Argument::StringLiteral(literal)) = node.arguments.first()
            && let Some(specifier) = literal.value.as_str()
        {
            self.requires.push(specifier.to_owned());
        }
        walk::walk_call_expression(self, node);
    }
}

#[derive(Default)]
struct ImportValidator {
    unsupported: bool,
}

impl<'a> Visit<'a> for ImportValidator {
    fn visit_import_expression(&mut self, node: &ImportExpression<'a>) {
        self.unsupported = true;
        walk::walk_import_expression(self, node);
    }

    fn visit_call_expression(&mut self, node: &CallExpression<'a>) {
        if matches!(&node.callee, Expression::Identifier(name) if name.name == "require")
            && !matches!(node.arguments.first(), Some(Argument::StringLiteral(_)))
        {
            self.unsupported = true;
        }
        walk::walk_call_expression(self, node);
    }
}

/// Remap `compiled_path:line[:col]` references in a runtime error/traceback using a V3 source map.
///
/// `wrapper_lines` is the number of 1-based lines prepended before line 1 of the compiled bundle
/// (for example by `new Function(...)` + `'use strict';`).
pub fn remap_stack_trace(
    message: &str,
    compiled_path: &str,
    source_map_json: &str,
    wrapper_lines: u32,
) -> String {
    let Ok(map) = oxc_sourcemap::SourceMap::from_json_string(source_map_json) else {
        return message.to_owned();
    };
    let lookup_table = map.generate_lookup_table();
    let mut out = String::with_capacity(message.len());
    let mut rest = message;
    while let Some(idx) = rest.find(compiled_path) {
        out.push_str(&rest[..idx]);
        let after_path = &rest[idx + compiled_path.len()..];
        if let Some(after_colon) = after_path.strip_prefix(':')
            && let Some((line, after_line)) = parse_u32_prefix(after_colon)
        {
            let (col, remainder) = if let Some(after_col_colon) = after_line.strip_prefix(':')
                && let Some((c, rem)) = parse_u32_prefix(after_col_colon)
            {
                (Some(c), rem)
            } else {
                (None, after_line)
            };
            let gen_line = line.saturating_sub(1 + wrapper_lines);
            let gen_col = col.unwrap_or(1).saturating_sub(1);
            let token = map
                .lookup_source_view_token(&lookup_table, gen_line, gen_col)
                .or_else(|| {
                    lookup_table
                        .get(gen_line as usize)
                        .and_then(|row| row.first().copied())
                        .map(|tok| oxc_sourcemap::SourceViewToken::new(tok, &map))
                });
            if let Some(token) = token
                && let Some(src) = token.get_source()
            {
                let orig_line = token.get_src_line() + 1;
                if col.is_some() {
                    let orig_col = token.get_src_col() + 1;
                    out.push_str(&format!("{src}:{orig_line}:{orig_col}"));
                } else {
                    out.push_str(&format!("{src}:{orig_line}"));
                }
                rest = remainder;
                continue;
            }
        }
        out.push_str(compiled_path);
        rest = after_path;
    }
    out.push_str(rest);
    out
}

fn parse_u32_prefix(input: &str) -> Option<(u32, &str)> {
    let digits = input.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits == 0 {
        return None;
    }
    let num = input[..digits].parse::<u32>().ok()?;
    Some((num, &input[digits..]))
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
        std::fs::write(
            scripts.join("value.ts"),
            "export const value: string = 'compiled';",
        )
        .unwrap();
        std::fs::write(scripts.join("unused.ts"), "export function unfinished( {").unwrap();
        std::fs::write(scripts.join("main.ts"), "import { value } from './value'; export function onEnable(): void { simoder.log(value); }").unwrap();
        let result = compile_cached(&package, "scripts/main.ts").unwrap();
        assert!(result.javascript.contains("compiled"));
        assert!(result.javascript.contains("globalThis.onEnable"));
        assert!(result.source_map.contains("main.ts"));
        let cached = compile_cached(&package, "scripts/main.ts").unwrap();
        assert!(cached.cache_hit);
        assert_eq!(result.javascript, cached.javascript);

        std::fs::write(
            scripts.join("main.ts"),
            "import '../secret'; export function onEnable() {};",
        )
        .unwrap();
        assert!(compile_cached(&package, "scripts/main.ts").is_err());
        std::fs::write(scripts.join("main.ts"), "export function onEnable( {;").unwrap();
        let error = compile_cached(&package, "scripts/main.ts")
            .err()
            .unwrap()
            .to_string();
        assert!(
            error.contains("main.ts") && error.contains("syntax"),
            "{error}"
        );
        std::fs::write(
            scripts.join("main.ts"),
            "export function onEnable() { const path = './value'; import(path); }",
        )
        .unwrap();
        assert!(compile(&package, "scripts/main.ts").is_err());
        std::fs::write(
            scripts.join("main.ts"),
            "export function onEnable() { const path = './value'; require(path); }",
        )
        .unwrap();
        assert!(compile(&package, "scripts/main.ts").is_err());
    }

    /// Resolve the trusted Base JSX runtime for an actual TSX expression.
    #[test]
    fn configurable_limits_accept_more_than_default_file_count() {
        let root = tempfile::tempdir().unwrap();
        let package = root.path().join("mods").join("many");
        let scripts = package.join("scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        std::fs::write(
            scripts.join("main.ts"),
            "export function onEnable(): void {}",
        )
        .unwrap();
        for index in 0..MAX_FILES {
            std::fs::write(
                scripts.join(format!("module{index}.ts")),
                "export const value = 1;",
            )
            .unwrap();
        }
        // Default policy rejects more than MAX_FILES scripts.
        assert!(Snapshot::read(&package, "scripts/main.ts").is_err());
        let raised = TypeScriptLimits::from_values(None, Some("512"), Some("4096"));
        let snapshot = Snapshot::read_with_limits(&package, "scripts/main.ts", raised).unwrap();
        assert_eq!(snapshot.files.len(), MAX_FILES + 1);
    }

    #[test]
    fn compiles_tsx_with_base_runtime() {
        let temp = tempfile::tempdir().unwrap();
        let mods = temp.path().join("mods");
        let package = mods.join("example");
        let scripts = package.join("scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        let ui = mods.join("simoder.base").join("ui");
        std::fs::create_dir_all(&ui).unwrap();
        std::fs::write(
            ui.join("jsx-runtime.js"),
            "export function jsx(type, props) { return {type, props}; } export const jsxs = jsx;",
        )
        .unwrap();
        std::fs::write(scripts.join("main.tsx"), "export function onEnable() { const node = <panel title='Hello'/>; simoder.log(node.props.title); }").unwrap();
        let result = compile(&package, "scripts/main.tsx").unwrap();
        assert!(result.javascript.contains("Hello"));

        std::fs::write(
            scripts.join("helper.js"),
            "export const subtitle = 'JSX-OK';",
        )
        .unwrap();
        std::fs::write(scripts.join("main.jsx"), "import { subtitle } from './helper'; export function onEnable() { const node = <panel title={subtitle}/>; simoder.log(node.props.title); }").unwrap();
        let jsx_result = compile(&package, "scripts/main.jsx").unwrap();
        assert!(jsx_result.javascript.contains("JSX-OK"));
    }

    /// Remap compiled bundle traceback locations back to original TypeScript source files.
    #[test]
    fn remaps_compiled_traceback_locations_via_source_map() {
        let temp = tempfile::tempdir().unwrap();
        let package = temp.path().join("mods").join("example");
        let scripts = package.join("scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        std::fs::write(
            scripts.join("main.ts"),
            "export function onEnable(): void {\n  const x = 1;\n  throw new Error('boom');\n}\n",
        )
        .unwrap();
        let compiled = compile(&package, "scripts/main.ts").unwrap();
        let throw_line_1based = compiled
            .javascript
            .lines()
            .position(|line| line.contains("boom"))
            .expect("compiled bundle must contain throw line")
            as u32
            + 1;
        let err_msg = format!(
            "Error: boom\n    at onEnable (scripts/__compiled.js:{}:1)",
            throw_line_1based + 3
        );
        let remapped =
            remap_stack_trace(&err_msg, "scripts/__compiled.js", &compiled.source_map, 3);
        assert!(
            remapped.contains("main.ts:3:"),
            "expected remapped line 3 in: {remapped}"
        );
    }

    /// Resolve TypeScript paths using Windows case-insensitive filesystem rules.
    #[cfg(windows)]
    #[test]
    fn resolves_windows_case_variants() {
        let temp = tempfile::tempdir().unwrap();
        let package = temp.path().join("mods").join("example");
        let scripts = package.join("Scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        std::fs::write(
            scripts.join("MAIN.TS"),
            "import { value } from './VaLuE'; export function onEnable() { simoder.log(value); }",
        )
        .unwrap();
        std::fs::write(
            scripts.join("VALUE.TS"),
            "export const value = 'case-safe';",
        )
        .unwrap();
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
        std::fs::write(
            scripts.join("main.ts"),
            "export function onEnable() { simoder.log('safe'); }",
        )
        .unwrap();
        let fingerprint = source_fingerprint(&package, "scripts/main.ts").unwrap();
        let key = [42; 32];
        let key_id = blake3::hash(&key).to_hex().to_string();
        let cache = mods
            .join("cache/typescript")
            .join(format!("{fingerprint}-{}", &key_id[..16]));
        std::fs::create_dir_all(&cache).unwrap();
        let fake = "simoder.log('injected')";
        let map = "{}";
        std::fs::write(cache.join("script.js"), fake).unwrap();
        std::fs::write(cache.join("script.js.map"), map).unwrap();
        std::fs::write(
            cache.join("generation.json"),
            serde_json::to_vec(&serde_json::json!({
                "version": CACHE_VERSION, "fingerprint": fingerprint,
                "scriptSha256": hex::encode(Sha256::digest(fake.as_bytes())),
                "mapSha256": hex::encode(Sha256::digest(map.as_bytes())),
            }))
            .unwrap(),
        )
        .unwrap();
        let result = compile_cached_with_key(&package, "scripts/main.ts", &key).unwrap();
        assert!(result.javascript.contains("safe"));
        assert!(!result.javascript.contains("injected"));
    }

    /// Cache lookup returns `None` on miss and `Some` with `cache_hit` on valid hit.
    #[test]
    fn reads_authenticated_cache_without_recompiling() {
        let temp = tempfile::tempdir().unwrap();
        let package = temp.path().join("mods").join("example");
        let scripts = package.join("scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        std::fs::write(
            scripts.join("main.ts"),
            "export function onEnable() { simoder.log('ok'); }",
        )
        .unwrap();
        let key = [7; 32];

        assert!(
            read_cached_with_key(&package, "scripts/main.ts", &key)
                .unwrap()
                .is_none()
        );
        let compiled = compile_cached_with_key(&package, "scripts/main.ts", &key).unwrap();
        assert!(!compiled.cache_hit);

        let hit = read_cached_with_key(&package, "scripts/main.ts", &key)
            .unwrap()
            .unwrap();
        assert!(hit.cache_hit);
        assert_eq!(hit.javascript, compiled.javascript);
        assert_eq!(hit.source_map, compiled.source_map);

        std::fs::write(
            scripts.join("main.ts"),
            "export function onEnable() { simoder.log('changed'); }",
        )
        .unwrap();
        assert!(
            read_cached_with_key(&package, "scripts/main.ts", &key)
                .unwrap()
                .is_none()
        );
    }

    /// Lower default, namespace, and re-export ESM declarations into CommonJS.
    #[test]
    fn lowers_reexports_and_default_exports() {
        let temp = tempfile::tempdir().unwrap();
        let package = temp.path().join("mods").join("example");
        let scripts = package.join("scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        std::fs::write(
            scripts.join("leaf.ts"),
            "export default function greet() { return 'hi'; } export const tag = 'v1';",
        )
        .unwrap();
        std::fs::write(
            scripts.join("barrel.ts"),
            "export { default as greet, tag } from './leaf'; export * from './leaf';",
        )
        .unwrap();
        std::fs::write(scripts.join("main.ts"), "import * as barrel from './barrel'; export function onEnable() { simoder.log(barrel.greet() + barrel.tag); }").unwrap();

        let result = compile(&package, "scripts/main.ts").unwrap();
        assert!(result.javascript.contains("greet"));
        assert!(result.javascript.contains("Object.assign(exports"));
    }
}
