#![forbid(unsafe_code)]

//! Bridge path resolution and live mod-owned shader-pack authorization.
//!
//! A mod-owned pack is trusted only while its owning mod is enabled for the active region and its
//! current manifest declares the closed `renderer.shader` capability. The provider is evaluated
//! on every discovery, selection, reload, validation and watcher authorization tick, so disabling
//! a mod (or removing the capability) revokes its packs without a game restart.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::super::cache::ShaderCache;

/// Callback returning the currently authorized mod shader-pack roots.
pub(crate) type ModRootProvider = Arc<dyn Fn() -> Vec<(String, PathBuf)> + Send + Sync>;

/// Source of currently capability-authorized mod shader-pack roots.
#[derive(Clone)]
pub(crate) struct ModRootsSource {
    /// Roots captured for fixed/test path bundles.
    fixed: Vec<(String, PathBuf)>,
    /// Live provider; when present it supersedes `fixed`.
    provider: Option<ModRootProvider>,
}

impl std::fmt::Debug for ModRootsSource {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ModRootsSource")
            .field("fixed", &self.fixed)
            .field("live", &self.provider.is_some())
            .finish()
    }
}

impl ModRootsSource {
    /// Fixed roots used by tests and explicit construction.
    #[cfg(test)]
    pub(crate) fn fixed(roots: Vec<(String, PathBuf)>) -> Self {
        Self {
            fixed: roots,
            provider: None,
        }
    }

    /// Live provider evaluated outside the core lock.
    pub(crate) fn live(provider: ModRootProvider) -> Self {
        Self {
            fixed: Vec::new(),
            provider: Some(provider),
        }
    }

    /// Resolve the current roots; may perform ModManager/file reads for a live provider.
    pub(crate) fn resolve(&self) -> Vec<(String, PathBuf)> {
        match &self.provider {
            Some(provider) => provider(),
            None => self.fixed.clone(),
        }
    }
}

/// Resolved directories and cache handle for one bootstrapped bridge instance.
#[derive(Debug, Clone)]
pub(crate) struct BridgePaths {
    /// `<data_root>/shader-packs` standalone pack root.
    pub(crate) standalone_root: PathBuf,
    /// Last discovered capability-approved mod shader-pack roots `(mod_id, <mod>/shader-packs)`.
    pub(crate) mod_roots: Vec<(String, PathBuf)>,
    /// Source of live mod roots (fixed in tests, provider in production).
    mod_root_source: ModRootsSource,
    /// Compilation cache rooted at `<data_root>/cache/shader-packs`.
    pub(crate) cache: ShaderCache,
}

impl BridgePaths {
    /// Build a path bundle with fixed mod roots (tests or explicit snapshots).
    #[cfg(test)]
    pub(crate) fn new(data_root: &Path, mod_roots: Vec<(String, PathBuf)>) -> Self {
        Self {
            standalone_root: data_root.join("shader-packs"),
            mod_roots: mod_roots.clone(),
            mod_root_source: ModRootsSource::fixed(mod_roots),
            cache: ShaderCache::new(data_root),
        }
    }

    /// Build a path bundle whose mod roots are re-evaluated live through `provider`.
    pub(crate) fn with_live_mod_roots(
        data_root: &Path,
        initial_mod_roots: Vec<(String, PathBuf)>,
        provider: ModRootProvider,
    ) -> Self {
        Self {
            standalone_root: data_root.join("shader-packs"),
            mod_roots: initial_mod_roots,
            mod_root_source: ModRootsSource::live(provider),
            cache: ShaderCache::new(data_root),
        }
    }

    /// Resolve the live authorized mod roots (evaluates the provider when present).
    pub(crate) fn live_mod_roots(&self) -> Vec<(String, PathBuf)> {
        self.mod_root_source.resolve()
    }

    /// Store the roots discovered by a refresh so status and future plans match the discovery.
    pub(crate) fn set_mod_roots(&mut self, roots: Vec<(String, PathBuf)>) {
        self.mod_roots = roots;
    }
}

/// Whether a pack record root is still authorized by `mod_roots`.
///
/// Standalone packs (`owner == None`) are always authorized; a mod-owned pack must be a direct
/// child of an authorized `<mod>/shader-packs` root for the same owner id.
pub(crate) fn pack_root_authorized(
    owner: Option<&str>,
    root: &Path,
    mod_roots: &[(String, PathBuf)],
) -> bool {
    let Some(owner) = owner else {
        return true;
    };
    mod_roots
        .iter()
        .any(|(mod_id, mod_root)| mod_id == owner && root.parent() == Some(mod_root.as_path()))
}

/// Replace an absolute path prefix in a diagnostic with a stable token.
pub(crate) fn redact_path(message: &str, path: &Path) -> String {
    let display = path.to_string_lossy();
    if display.is_empty() {
        return message.to_string();
    }
    let slash = display.replace('\\', "/");
    message
        .replace(display.as_ref(), "<path>")
        .replace(&slash, "<path>")
}

/// Whether the live manifest of `mod_id` declares the `renderer.shader` capability.
pub(crate) fn mod_has_renderer_capability(mod_id: &str) -> bool {
    let runtime = crate::proxy_ffi::global_simoder_runtime();
    runtime.with_mod_manager_mut(|manager| {
        manager.is_some_and(|manager| {
            manager.mod_has_capability(mod_id, simoder_mods::RuntimeCapability::RendererShader)
        })
    })
}

/// Only mods effective for the active region (global enablement plus region override) that ship a
/// `shader-packs/` directory and whose current manifest declares `renderer.shader` are returned.
pub(crate) fn live_mod_roots_with_warnings() -> (Vec<(String, PathBuf)>, Vec<String>) {
    let runtime = crate::proxy_ffi::global_simoder_runtime();
    let active_region = runtime.active_region();
    let directories = runtime.with_mod_manager_mut(|manager| {
        manager
            .map(|manager| manager.mod_directories())
            .unwrap_or_default()
    });
    let mut roots = Vec::new();
    let mut warnings = Vec::new();
    for (mod_id, directory) in directories {
        if !runtime.effective_mod_enabled(active_region.as_deref(), &mod_id) {
            continue;
        }
        let shader_packs = directory.join("shader-packs");
        if !shader_packs.exists() {
            continue;
        }
        match simoder_mods::load_mod_definition(&directory) {
            Ok(definition)
                if definition.has_capability(simoder_mods::RuntimeCapability::RendererShader) =>
            {
                roots.push((mod_id, shader_packs));
            }
            Ok(_) => warnings.push(format!(
                "mod '{mod_id}' ships shader-packs without the 'renderer.shader' capability; packs ignored"
            )),
            Err(error) => warnings.push(redact_path(
                &format!("enabled mod '{mod_id}' shader packs ignored: {error}"),
                &directory,
            )),
        }
    }
    (roots, warnings)
}

/// Evaluate the live authorized mod pack roots (production provider).
pub(crate) fn live_mod_roots() -> Vec<(String, PathBuf)> {
    live_mod_roots_with_warnings().0
}
