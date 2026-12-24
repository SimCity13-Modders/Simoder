//! Host-owned mod update service: provider abstraction, trusted release checks and transactional install.
//!
//! Update discovery, download, SHA-256 verification, safe extraction and atomic installation are
//! owned by the host. Simoder-Base supplies update UI and provider routing through the private
//! `__simoder_base.updates` table; it never downloads or extracts update archives itself.
//!
//! Trust model: only repositories owned by `SimCity13-Modders` are accepted. Installable plans
//! require a GitHub release asset ZIP whose SHA-256 digest is provided by the GitHub release API or
//! a checksum asset, and the extracted manifest id must match the installed target. Installation is
//! staged beside the mods directory and swapped atomically with rollback. Core runtime updates are
//! check-only because the loaded d3d9.dll cannot replace itself.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use serde_json::{Value, json};
use simoder_core::{Digest, Sha256};

use crate::net::{download_file, extract_zip_archive, get_json};

/// GitHub organization whose repositories are trusted update sources.
const ALLOWED_GITHUB_OWNER: &str = "SimCity13-Modders";
/// Reserved core runtime id; updates are installed by the release package, not in-process.
const CORE_MOD_ID: &str = "simoder";
/// Reserved Base mod id; updated as an installed mod directory.
const BASE_MOD_ID: &str = "simoder.base";
/// Update plan lifetime; plans are one-shot and must be installed soon after checking.
const PLAN_TTL: Duration = Duration::from_secs(600);
/// Maximum downloaded update archive bytes.
const MAX_UPDATE_ASSET_BYTES: u64 = 128 * 1024 * 1024;
/// Maximum release-note bytes surfaced to Base UI.
const MAX_RELEASE_NOTES_BYTES: usize = 16 * 1024;

/// One update check request routed to a concrete provider.
pub(crate) struct CheckRequest {
    /// GitHub repository `owner/name`.
    pub(crate) repository: String,
    /// `release` or `commit`.
    pub(crate) channel: String,
    /// Currently installed version.
    pub(crate) current_version: String,
}

/// Provider-independent update check result.
pub(crate) struct CheckOutcome {
    /// Whether a newer version is available.
    pub(crate) has_update: bool,
    /// Normalized current version.
    pub(crate) current_version: String,
    /// Latest version or short commit.
    pub(crate) latest_version: String,
    /// Release body or latest-commit summary.
    pub(crate) release_notes: String,
    /// Human release page or commit URL.
    pub(crate) html_url: String,
    /// Installable ZIP asset name, when one was selected.
    pub(crate) asset_name: Option<String>,
    /// Installable ZIP asset size in bytes, when reported.
    pub(crate) asset_size: Option<u64>,
    /// Installable ZIP asset URL, validated to the GitHub release download host.
    pub(crate) download_url: Option<String>,
    /// Trusted SHA-256 hex digest for the asset, when available.
    pub(crate) sha256: Option<String>,
    /// Why installation is unavailable even when a release exists.
    pub(crate) install_block_reason: Option<String>,
}

/// Abstract update provider contract. Concrete providers inherit/implement it and are selected by
/// name from the descriptors sent by Base.
pub(crate) trait UpdateProvider: Send + Sync {
    /// Stable provider name used in descriptors (for example `github`).
    fn name(&self) -> &'static str;
    /// Check one installed mod against its repository.
    ///
    /// # Errors
    ///
    /// Returns a human-readable diagnostic when the provider cannot produce a trustworthy answer.
    fn check(&self, request: &CheckRequest) -> Result<CheckOutcome, String>;
}

/// Concrete GitHub release/commit provider.
pub(crate) struct GitHubProvider;

impl UpdateProvider for GitHubProvider {
    fn name(&self) -> &'static str {
        "github"
    }

    fn check(&self, request: &CheckRequest) -> Result<CheckOutcome, String> {
        let repo = validate_repository(&request.repository)?;
        match request.channel.as_str() {
            "release" => {
                let url = format!("https://api.github.com/repos/{repo}/releases/latest");
                let body = get_json(&url)?;
                let mut outcome = parse_github_release(&body, &request.current_version)?;
                resolve_release_digest(&repo, &mut outcome)?;
                Ok(outcome)
            }
            "commit" => {
                let url = format!("https://api.github.com/repos/{repo}/commits/main");
                let body = get_json(&url)?;
                parse_github_commit(&body, &request.current_version, &repo)
            }
            other => Err(format!(
                "unsupported update channel '{other}'; expected release or commit"
            )),
        }
    }
}

/// Resolve one provider by name. Only the concrete GitHub provider is shipped today; the abstract
/// trait keeps future providers additive.
pub(crate) fn provider_by_name(name: &str) -> Option<&'static dyn UpdateProvider> {
    match name {
        "github" => Some(&GitHubProvider),
        _ => None,
    }
}

/// Stored one-shot install plan created by a successful release check.
struct UpdatePlan {
    mod_id: String,
    target: PathBuf,
    asset_name: String,
    download_url: String,
    sha256: String,
    version: String,
    html_url: String,
    created: Instant,
}

static PLANS: OnceLock<Mutex<HashMap<String, UpdatePlan>>> = OnceLock::new();
static PLAN_COUNTER: AtomicU64 = AtomicU64::new(1);

fn plans() -> &'static Mutex<HashMap<String, UpdatePlan>> {
    PLANS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn prune_plans(map: &mut HashMap<String, UpdatePlan>) {
    let now = Instant::now();
    map.retain(|_, plan| now.duration_since(plan.created) <= PLAN_TTL);
}

/// Check one update request through the named provider and return a Lua-friendly JSON table.
pub(crate) fn check(
    provider_name: &str,
    mod_id: &str,
    repository: &str,
    channel: &str,
    current_version: &str,
) -> Value {
    let mut response = json!({
        "ok": false,
        "provider": provider_name,
        "modId": mod_id,
        "repository": repository,
        "channel": channel,
        "hasUpdate": false,
        "currentVersion": current_version,
        "latestVersion": current_version,
        "installable": false,
    });
    let Some(provider) = provider_by_name(provider_name) else {
        response["error"] = json!(format!("unsupported update provider '{provider_name}'"));
        return response;
    };
    response["provider"] = json!(provider.name());
    if let Err(err) = validate_mod_id(mod_id) {
        response["error"] = json!(err);
        return response;
    }
    if let Err(err) = validate_repository(repository) {
        response["error"] = json!(err);
        return response;
    }
    let request = CheckRequest {
        repository: repository.to_string(),
        channel: channel.to_string(),
        current_version: current_version.to_string(),
    };
    let outcome = match provider.check(&request) {
        Ok(outcome) => outcome,
        Err(err) => {
            response["error"] = json!(err);
            return response;
        }
    };
    response["ok"] = json!(true);
    response["hasUpdate"] = json!(outcome.has_update);
    response["currentVersion"] = json!(outcome.current_version.clone());
    response["latestVersion"] = json!(outcome.latest_version.clone());
    response["releaseNotes"] = json!(outcome.release_notes.clone());
    response["htmlUrl"] = json!(outcome.html_url.clone());
    if let Some(asset_name) = outcome.asset_name.as_ref() {
        response["assetName"] = json!(asset_name);
    }
    if let Some(asset_size) = outcome.asset_size {
        response["assetSize"] = json!(asset_size);
    }
    if let Some(sha256) = outcome.sha256.as_ref() {
        response["sha256"] = json!(sha256);
    }
    let mut install_block = outcome.install_block_reason;

    if mod_id == CORE_MOD_ID {
        install_block = Some(
            "Core runtime updates are installed with the release package; update d3d9.dll and restart Simoder."
                .to_string(),
        );
    } else {
        match resolve_installed_target(mod_id) {
            Ok(target) => {
                if !outcome.has_update {
                    install_block = Some("Already at the latest version.".to_string());
                } else if install_block.is_none() {
                    match (outcome.download_url.as_ref(), outcome.sha256.as_ref()) {
                        (Some(url), Some(sha256)) => {
                            if url.len() > 4096 || !is_trusted_asset_url(url, repository) {
                                install_block = Some(
                                    "Update asset URL is not a trusted GitHub release URL."
                                        .to_string(),
                                );
                            } else {
                                let plan_id = new_plan_id();
                                let plan = UpdatePlan {
                                    mod_id: mod_id.to_string(),
                                    target,
                                    asset_name: outcome.asset_name.clone().unwrap_or_default(),
                                    download_url: url.clone(),
                                    sha256: sha256.clone(),
                                    version: outcome.latest_version.clone(),
                                    html_url: outcome.html_url.clone(),
                                    created: Instant::now(),
                                };
                                let mut map = plans().lock();
                                prune_plans(&mut map);
                                map.insert(plan_id.clone(), plan);
                                response["planId"] = json!(plan_id);
                                response["installable"] = json!(true);
                            }
                        }
                        (None, _) => {
                            install_block = Some(
                                "Release has no installable ZIP asset; download it manually."
                                    .to_string(),
                            );
                        }
                        (_, None) => {
                            install_block = Some(
                                "Release asset has no trusted SHA-256 digest; download it manually."
                                    .to_string(),
                            );
                        }
                    }
                }
            }
            Err(err) => {
                install_block = Some(err);
            }
        }
    }
    if let Some(reason) = install_block {
        response["installable"] = json!(false);
        response["installError"] = json!(reason);
    }
    response
}

/// Install a previously checked plan transactionally. Consumes the plan.
pub(crate) fn install(plan_id: &str) -> Value {
    let plan = {
        let mut map = plans().lock();
        prune_plans(&mut map);
        map.remove(plan_id)
    };
    let Some(plan) = plan else {
        return json!({"ok": false, "error": "update plan is missing or expired"});
    };
    match install_plan(&plan) {
        Ok(()) => json!({
            "ok": true,
            "modId": plan.mod_id,
            "version": plan.version,
            "target": plan.target.display().to_string(),
            "restartRequired": plan.mod_id == BASE_MOD_ID,
            "htmlUrl": plan.html_url,
        }),
        Err(err) => json!({"ok": false, "error": err}),
    }
}

/// Drop a pending plan without installing it.
pub(crate) fn discard(plan_id: &str) {
    plans().lock().remove(plan_id);
}

fn new_plan_id() -> String {
    let counter = PLAN_COUNTER.fetch_add(1, AtomicOrdering::Relaxed);
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("upd-{millis}-{counter}")
}

fn install_plan(plan: &UpdatePlan) -> Result<(), String> {
    let mods_root = crate::proxy_ffi::global_simoder_runtime()
        .mods_root()
        .ok_or_else(|| "mods directory is not initialized".to_string())?;
    validate_target(&plan.target, &mods_root, &plan.mod_id)?;
    let parent = mods_root
        .parent()
        .ok_or_else(|| "mods directory has no parent for update staging".to_string())?
        .to_path_buf();
    let work = parent.join(".simoder-updates");
    fs::create_dir_all(&work)
        .map_err(|err| format!("cannot create update staging directory: {err}"))?;
    let zip_path = work.join(format!("{}.zip", sanitize_token(&plan.asset_name)));
    let token = PLAN_COUNTER.load(AtomicOrdering::Relaxed);
    let staging_root = work.join(format!("staging-{token}"));
    let staging = staging_root.join(&plan.mod_id);
    let backup = work.join(format!("backup-{token}"));
    let _ = fs::remove_dir_all(&staging);
    let result = (|| -> Result<(), String> {
        download_file(&plan.download_url, &zip_path, |_, _| {})?;
        let size = fs::metadata(&zip_path)
            .map_err(|err| format!("cannot inspect downloaded update: {err}"))?
            .len();
        if size > MAX_UPDATE_ASSET_BYTES {
            return Err(format!(
                "downloaded update is {size} bytes, above the {MAX_UPDATE_ASSET_BYTES} byte limit"
            ));
        }
        verify_sha256_file(&zip_path, &plan.sha256)?;
        fs::create_dir_all(&staging_root)
            .map_err(|err| format!("cannot create update staging tree: {err}"))?;
        extract_zip_archive(&zip_path, &staging)?;
        validate_staged_manifest(&staging, &plan.mod_id)?;
        swap_staged_directory(&plan.target, &staging, &backup)?;
        Ok(())
    })();
    let _ = fs::remove_file(&zip_path);
    let _ = fs::remove_dir_all(&staging_root);
    if result.is_ok() {
        let _ = fs::remove_dir_all(&backup);
    }
    result
}

/// Resolve the installed mod directory for `mod_id`, requiring a matching manifest id.
fn resolve_installed_target(mod_id: &str) -> Result<PathBuf, String> {
    let mods_root = crate::proxy_ffi::global_simoder_runtime()
        .mods_root()
        .ok_or_else(|| "mods directory is not initialized".to_string())?;
    let target = mods_root.join(mod_id);
    validate_target(&target, &mods_root, mod_id)?;
    Ok(target)
}

fn validate_target(target: &Path, mods_root: &Path, mod_id: &str) -> Result<(), String> {
    validate_mod_id(mod_id)?;
    if target != mods_root.join(mod_id) {
        return Err("update target escapes the mods directory".to_string());
    }
    let meta = fs::symlink_metadata(target)
        .map_err(|_| format!("mod '{mod_id}' is not installed in the mods directory"))?;
    if meta.is_symlink() || !meta.is_dir() {
        return Err(format!(
            "mod '{mod_id}' is not a regular installed directory"
        ));
    }
    let installed = read_manifest_id(target)?;
    if installed != mod_id {
        return Err(format!(
            "installed mod id '{installed}' does not match target '{mod_id}'"
        ));
    }
    Ok(())
}

fn validate_staged_manifest(staging: &Path, mod_id: &str) -> Result<(), String> {
    let staged_id = read_manifest_id(staging)?;
    if staged_id != mod_id {
        return Err(format!(
            "downloaded package declares mod id '{staged_id}', expected '{mod_id}'; installed mod was left unchanged"
        ));
    }
    Ok(())
}

fn read_manifest_id(directory: &Path) -> Result<String, String> {
    let definition = if directory.file_name().and_then(|n| n.to_str()) == Some(BASE_MOD_ID) {
        simoder_mods::load_base_mod_definition(directory)
    } else {
        simoder_mods::load_mod_definition(directory)
    };
    match definition {
        Ok(definition) => Ok(definition.manifest.id),
        Err(err) => {
            // Schema 4 region packages derive their id from the directory name; the update staging
            // directory uses the mod id as its leaf name. Only a fully validated Schema 4 package
            // may use this path; malformed Schema 2/3 manifests stay rejected.
            let leaf = directory.file_name().and_then(|name| name.to_str());
            if leaf.is_some() && simoder_mods::load_region_mod(directory).is_ok() {
                return Ok(leaf.unwrap_or_default().to_string());
            }
            Err(format!(
                "manifest validation failed for '{}': {err}",
                directory.display()
            ))
        }
    }
}

fn swap_staged_directory(target: &Path, staging: &Path, backup: &Path) -> Result<(), String> {
    let _ = fs::remove_dir_all(backup);
    fs::rename(target, backup).map_err(|err| format!("cannot back up installed mod: {err}"))?;
    match fs::rename(staging, target) {
        Ok(()) => {
            let _ = fs::remove_dir_all(backup);
            Ok(())
        }
        Err(err) => {
            let _ = fs::rename(backup, target);
            Err(format!(
                "cannot activate downloaded update: {err}; previous installation restored"
            ))
        }
    }
}

fn verify_sha256_file(path: &Path, expected: &str) -> Result<(), String> {
    let bytes = fs::read(path).map_err(|err| format!("cannot read downloaded update: {err}"))?;
    let actual = simoder_core::hex::encode(Sha256::digest(&bytes));
    if !actual.eq_ignore_ascii_case(expected) {
        return Err(format!(
            "downloaded update SHA-256 mismatch: expected {expected}, got {actual}; installed mod was left unchanged"
        ));
    }
    Ok(())
}

fn sanitize_token(input: &str) -> String {
    input
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
                ch
            } else {
                '_'
            }
        })
        .take(96)
        .collect()
}

fn validate_mod_id(mod_id: &str) -> Result<(), String> {
    let valid = !mod_id.is_empty()
        && mod_id.len() <= 128
        && mod_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        && !mod_id.starts_with('.')
        && !mod_id.contains("..");
    if valid {
        Ok(())
    } else {
        Err(format!("invalid mod id '{mod_id}'"))
    }
}

/// Validate a GitHub repository and return normalized `owner/name`.
fn validate_repository(repository: &str) -> Result<String, String> {
    let mut parts = repository.split('/');
    let owner = parts.next().unwrap_or("");
    let name = parts.next().unwrap_or("");
    if parts.next().is_some()
        || owner != ALLOWED_GITHUB_OWNER
        || name.is_empty()
        || name.len() > 100
        || name.starts_with('.')
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(format!(
            "repository '{repository}' is not an allowed GitHub repository for '{ALLOWED_GITHUB_OWNER}'"
        ));
    }
    Ok(format!("{owner}/{name}"))
}

fn is_trusted_asset_url(url: &str, repository: &str) -> bool {
    let expected = format!("https://github.com/{repository}/releases/download/");
    url.starts_with(&expected) && !url.contains("..") && !url.chars().any(char::is_whitespace)
}

/// Parse GitHub `releases/latest` JSON into a provider outcome (without checksum fallback).
fn parse_github_release(body: &str, current_version: &str) -> Result<CheckOutcome, String> {
    let value: Value = serde_json::from_str(body)
        .map_err(|err| format!("GitHub release response is not valid JSON: {err}"))?;
    let tag = value
        .get("tag_name")
        .and_then(Value::as_str)
        .ok_or_else(|| "GitHub release response has no tag_name".to_string())?;
    let latest = normalize_version(tag);
    let html_url = value
        .get("html_url")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let notes = value
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or("")
        .chars()
        .take(MAX_RELEASE_NOTES_BYTES)
        .collect::<String>();
    let assets = value
        .get("assets")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let selected = select_release_asset(&assets)?;
    let has_update = version_is_newer(current_version, &latest);
    let mut install_block_reason = None;
    if !has_update {
        install_block_reason = Some("Already at the latest version.".to_string());
    } else if selected.as_ref().and_then(|a| a.sha256.as_ref()).is_none() {
        install_block_reason =
            Some("Release asset has no trusted SHA-256 digest; download it manually.".to_string());
    }
    let (asset_name, asset_size, download_url, sha256) = match selected {
        Some(asset) => (Some(asset.name), asset.size, Some(asset.url), asset.sha256),
        None => (None, None, None, None),
    };
    Ok(CheckOutcome {
        has_update,
        current_version: current_version.to_string(),
        latest_version: latest,
        release_notes: notes,
        html_url,
        asset_name,
        asset_size,
        download_url,
        sha256,
        install_block_reason,
    })
}

struct SelectedAsset {
    name: String,
    url: String,
    size: Option<u64>,
    sha256: Option<String>,
}

fn select_release_asset(assets: &[Value]) -> Result<Option<SelectedAsset>, String> {
    let mut best: Option<SelectedAsset> = None;
    for asset in assets {
        let Some(name) = asset.get("name").and_then(Value::as_str) else {
            continue;
        };
        if !name.to_ascii_lowercase().ends_with(".zip") {
            continue;
        }
        let Some(url) = asset.get("browser_download_url").and_then(Value::as_str) else {
            continue;
        };
        let sha256 = asset
            .get("digest")
            .and_then(Value::as_str)
            .and_then(parse_sha256_digest);
        let candidate = SelectedAsset {
            name: name.to_string(),
            url: url.to_string(),
            size: asset.get("size").and_then(Value::as_u64),
            sha256,
        };
        let replace = match &best {
            None => true,
            Some(existing) => existing.sha256.is_none() && candidate.sha256.is_some(),
        };
        if replace {
            best = Some(candidate);
        }
    }
    Ok(best)
}

fn parse_sha256_digest(raw: &str) -> Option<String> {
    let hex = raw.strip_prefix("sha256:").unwrap_or(raw).trim();
    if hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(hex.to_ascii_lowercase())
    } else {
        None
    }
}

/// Fill a missing asset digest from a checksum asset in the same release, when present.
fn resolve_release_digest(repo: &str, outcome: &mut CheckOutcome) -> Result<(), String> {
    if outcome.sha256.is_some() || outcome.download_url.is_none() {
        return Ok(());
    }
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let body = get_json(&url)?;
    let value: Value = serde_json::from_str(&body)
        .map_err(|err| format!("GitHub release response is not valid JSON: {err}"))?;
    let assets = value
        .get("assets")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let asset_name = outcome.asset_name.clone().unwrap_or_default();
    for asset in assets {
        let Some(name) = asset.get("name").and_then(Value::as_str) else {
            continue;
        };
        let is_checksum = name.eq_ignore_ascii_case("SHA256SUMS")
            || name.eq_ignore_ascii_case("SHA256SUMS.txt")
            || name.eq_ignore_ascii_case(&format!("{asset_name}.sha256"));
        if !is_checksum {
            continue;
        }
        let Some(check_url) = asset.get("browser_download_url").and_then(Value::as_str) else {
            continue;
        };
        if !check_url.starts_with(&format!("https://github.com/{repo}/releases/download/")) {
            continue;
        }
        let text = match get_json(check_url) {
            Ok(text) => text,
            Err(_) => continue,
        };
        if let Some(digest) = digest_from_checksum_body(&text, &asset_name) {
            outcome.sha256 = Some(digest);
            outcome.install_block_reason = None;
            return Ok(());
        }
    }
    Ok(())
}

fn digest_from_checksum_body(body: &str, asset_name: &str) -> Option<String> {
    let basename = asset_name.rsplit('/').next().unwrap_or(asset_name);
    for line in body.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let digest = parts.next()?;
        let Some(sha) = parse_sha256_digest(digest) else {
            continue;
        };
        let listed = parts.next().map(|n| n.trim_start_matches('*'));
        match listed {
            Some(name) if name == basename => return Some(sha),
            None if body.lines().filter(|l| !l.trim().is_empty()).count() == 1 => return Some(sha),
            _ => {}
        }
    }
    None
}

fn parse_github_commit(
    body: &str,
    current_version: &str,
    repo: &str,
) -> Result<CheckOutcome, String> {
    let value: Value = serde_json::from_str(body)
        .map_err(|err| format!("GitHub commit response is not valid JSON: {err}"))?;
    let sha = value
        .get("sha")
        .and_then(Value::as_str)
        .ok_or_else(|| "GitHub commit response has no sha".to_string())?;
    let short = sha.chars().take(7).collect::<String>();
    let current = current_version.chars().take(7).collect::<String>();
    let has_update = !short.eq_ignore_ascii_case(&current);
    Ok(CheckOutcome {
        has_update,
        current_version: current_version.to_string(),
        latest_version: short.clone(),
        release_notes: format!("Latest commit: {short}"),
        html_url: format!("https://github.com/{repo}/commit/{sha}"),
        asset_name: None,
        asset_size: None,
        download_url: None,
        sha256: None,
        install_block_reason: Some(
            "Commit-channel updates are check-only; install a release with a verified SHA-256 digest."
                .to_string(),
        ),
    })
}

fn normalize_version(tag: &str) -> String {
    let clean = tag.trim().trim_start_matches(['v', 'V']).to_string();
    if clean.is_empty() {
        tag.trim().to_string()
    } else {
        clean
    }
}

fn parse_version(raw: &str) -> Option<(u64, u64, u64)> {
    let clean = normalize_version(raw);
    let core = clean.split(['-', '+']).next().unwrap_or(&clean);
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

/// Compare release versions; unparseable versions fall back to normalized string equality/order.
fn version_is_newer(current: &str, latest: &str) -> bool {
    match (parse_version(current), parse_version(latest)) {
        (Some(c), Some(l)) => l > c,
        _ => normalize_version(latest) != normalize_version(current),
    }
}

/// Compare two versions for tests and diagnostics.
#[cfg(test)]
fn compare_versions(current: &str, latest: &str) -> std::cmp::Ordering {
    match (parse_version(current), parse_version(latest)) {
        (Some(c), Some(l)) => l.cmp(&c),
        _ => normalize_version(latest).cmp(&normalize_version(current)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering;
    use std::io::Write;

    #[test]
    fn provider_registry_exposes_github_and_rejects_unknown() {
        let provider = provider_by_name("github").expect("github provider");
        assert_eq!(provider.name(), "github");
        assert!(provider_by_name("custom").is_none());
    }

    #[test]
    fn version_comparison_handles_tags_and_prereleases() {
        assert_eq!(compare_versions("0.4.0", "v0.4.1"), Ordering::Greater);
        assert_eq!(compare_versions("0.4.0", "0.4.0"), Ordering::Equal);
        assert_eq!(compare_versions("0.4.0", "0.3.9"), Ordering::Less);
        assert!(version_is_newer("0.4.0", "v0.5.0"));
        assert!(!version_is_newer("0.5.0", "0.5.0"));
    }

    #[test]
    fn repository_allowlist_and_mod_ids_are_strict() {
        assert_eq!(
            validate_repository("SimCity13-Modders/Simoder-Base").unwrap(),
            "SimCity13-Modders/Simoder-Base"
        );
        assert!(validate_repository("attacker/Simoder-Base").is_err());
        assert!(validate_repository("SimCity13-Modders/../evil").is_err());
        assert!(validate_repository("https://github.com/SimCity13-Modders/Simoder").is_err());
        assert!(validate_mod_id("simoder.base").is_ok());
        assert!(validate_mod_id("../escape").is_err());
        assert!(validate_mod_id(".hidden").is_err());
    }

    #[test]
    fn release_selection_requires_zip_and_digest() {
        let digest = "a".repeat(64);
        let body = json!({
            "tag_name": "v0.5.0",
            "html_url": "https://github.com/SimCity13-Modders/Simoder-Base/releases/tag/v0.5.0",
            "body": "release notes",
            "assets": [
                {"name": "readme.txt", "browser_download_url": "https://github.com/SimCity13-Modders/Simoder-Base/releases/download/v0.5.0/readme.txt", "size": 4},
                {"name": "simoder-base.zip", "browser_download_url": "https://github.com/SimCity13-Modders/Simoder-Base/releases/download/v0.5.0/simoder-base.zip", "size": 12, "digest": format!("sha256:{digest}")}
            ]
        });
        let outcome = parse_github_release(&body.to_string(), "0.4.0").unwrap();
        assert!(outcome.has_update);
        assert_eq!(outcome.asset_name.as_deref(), Some("simoder-base.zip"));
        assert_eq!(outcome.sha256.as_deref(), Some(digest.as_str()));
        assert!(outcome.download_url.as_deref().unwrap().starts_with(
            "https://github.com/SimCity13-Modders/Simoder-Base/releases/download/v0.5.0/"
        ));
        assert!(outcome.install_block_reason.is_none());

        let no_digest = json!({
            "tag_name": "v0.5.0",
            "html_url": "https://github.com/SimCity13-Modders/Simoder-Base/releases/tag/v0.5.0",
            "body": "",
            "assets": [{"name": "simoder-base.zip", "browser_download_url": "https://github.com/SimCity13-Modders/Simoder-Base/releases/download/v0.5.0/simoder-base.zip", "size": 12}]
        });
        let outcome = parse_github_release(&no_digest.to_string(), "0.4.0").unwrap();
        assert!(outcome.sha256.is_none());
        assert!(outcome.install_block_reason.is_some());
    }

    #[test]
    fn checksum_asset_body_parses_matching_entry() {
        let digest = "b".repeat(64);
        let body = format!(
            "{digest}  simoder-base.zip\n{}  other.zip\n",
            "c".repeat(64)
        );
        assert_eq!(
            digest_from_checksum_body(&body, "simoder-base.zip").as_deref(),
            Some(digest.as_str())
        );
        assert!(digest_from_checksum_body(&body, "missing.zip").is_none());
        let bare = format!("{digest}\n");
        assert_eq!(
            digest_from_checksum_body(&bare, "simoder-base.zip").as_deref(),
            Some(digest.as_str())
        );
    }

    #[test]
    fn commit_check_is_check_only() {
        let body = json!({"sha": "abcdef0123456789"});
        let outcome =
            parse_github_commit(&body.to_string(), "1234567", "SimCity13-Modders/Simoder").unwrap();
        assert!(outcome.has_update);
        assert_eq!(outcome.latest_version, "abcdef0");
        assert!(outcome.download_url.is_none());
        assert!(outcome.install_block_reason.is_some());
    }

    #[test]
    fn sha256_verification_rejects_mismatch() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("asset.zip");
        let mut file = fs::File::create(&path).unwrap();
        file.write_all(b"payload").unwrap();
        let digest = simoder_core::hex::encode(Sha256::digest(b"payload"));
        assert!(verify_sha256_file(&path, &digest).is_ok());
        assert!(verify_sha256_file(&path, &"0".repeat(64)).is_err());
    }

    #[test]
    fn staging_swap_installs_and_rolls_back_on_id_mismatch() {
        let dir = tempfile::tempdir().unwrap();
        let mods = dir.path().join("mods");
        let target = mods.join("test.mod");
        let staging = dir.path().join("staging").join("test.mod");
        let backup = dir.path().join("backup");
        fs::create_dir_all(&target).unwrap();
        fs::create_dir_all(&staging).unwrap();
        for dir in [&target, &staging] {
            fs::create_dir_all(dir.join("scripts")).unwrap();
            fs::write(
                dir.join("scripts/init.luau"),
                "return { onEnable = function() end }",
            )
            .unwrap();
        }
        let manifest = |version: &str| {
            format!(
                "schemaVersion = 2\nformat = \"simoder.authoring\"\n\n[metadata]\nid = \"test.mod\"\nname = \"Test\"\nauthor = \"Test\"\nversion = \"{version}\"\ndescription = \"test\"\n\n[scripts]\nlanguage = \"luau\"\nentry = \"scripts/init.luau\"\nmemoryMiB = 8\nbudgetMs = 2\n"
            )
        };
        fs::write(target.join("mod.toml"), manifest("0.1.0")).unwrap();
        fs::write(target.join("old.txt"), "old").unwrap();
        fs::write(staging.join("mod.toml"), manifest("0.2.0")).unwrap();
        fs::write(staging.join("new.txt"), "new").unwrap();
        validate_staged_manifest(&staging, "test.mod").unwrap();
        swap_staged_directory(&target, &staging, &backup).unwrap();
        assert!(target.join("new.txt").is_file());
        assert!(!target.join("old.txt").exists());
        assert!(!backup.exists());
        let _ = fs::remove_dir_all(&backup);

        fs::create_dir_all(&staging).unwrap();
        fs::write(staging.join("mod.toml"), manifest("0.3.0")).unwrap();
        assert!(validate_staged_manifest(&staging, "other.mod").is_err());
        assert!(
            target.join("new.txt").is_file(),
            "target remains intact on validation failure"
        );
    }
}
