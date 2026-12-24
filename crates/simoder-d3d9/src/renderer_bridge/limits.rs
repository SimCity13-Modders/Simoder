#![forbid(unsafe_code)]

//! Process-lifetime capability limits for renderer shader packs and the program catalogue.
//!
//! Byte budgets ([`super::MAX_MANIFEST_BYTES`], [`super::MAX_PACK_TOTAL_BYTES`],
//! [`super::MAX_PAYLOAD_BYTES`], [`super::MAX_TOTAL_LOADED_PAYLOAD_BYTES`]) stay fixed safety
//! bounds. The *count* limits below default to the published constants in [`super`] and can be
//! raised through environment overrides within explicit safety ceilings, so large installations
//! with many packs/programs do not silently lose capability while memory stays bounded by the
//! byte budgets. Values are read once per process (tests call [`RendererPackLimits::from_values`]
//! directly instead of mutating process-wide environment).

use std::sync::OnceLock;

use super::{
    MAX_CATALOGUE_PAGE, MAX_OVERRIDES_PER_PACK, MAX_PACK_ENTRIES, MAX_PACK_FILES, MAX_PACKS,
    MAX_PROGRAMS,
};

/// Environment override for [`RendererPackLimits::max_packs`] (`1..=8192`).
pub(crate) const MAX_PACKS_ENV: &str = "SIMODER_RENDERER_MAX_PACKS";
/// Environment override for [`RendererPackLimits::max_overrides_per_pack`] (`1..=8192`).
pub(crate) const MAX_OVERRIDES_PER_PACK_ENV: &str = "SIMODER_RENDERER_MAX_OVERRIDES_PER_PACK";
/// Environment override for [`RendererPackLimits::max_pack_files`] (`1..=131072`).
pub(crate) const MAX_PACK_FILES_ENV: &str = "SIMODER_RENDERER_MAX_PACK_FILES";
/// Environment override for [`RendererPackLimits::max_pack_entries`] (`1..=262144`).
pub(crate) const MAX_PACK_ENTRIES_ENV: &str = "SIMODER_RENDERER_MAX_PACK_ENTRIES";
/// Environment override for [`RendererPackLimits::max_programs`] (`1..=1048576`).
pub(crate) const MAX_PROGRAMS_ENV: &str = "SIMODER_RENDERER_MAX_PROGRAMS";
/// Environment override for [`RendererPackLimits::max_catalogue_page`] (`1..=65536`).
pub(crate) const MAX_CATALOGUE_PAGE_ENV: &str = "SIMODER_RENDERER_MAX_CATALOGUE_PAGE";

/// Safety ceiling for the configured pack count.
pub(crate) const MAX_PACKS_CEILING: usize = 8192;
/// Safety ceiling for the configured per-pack override count.
pub(crate) const MAX_OVERRIDES_PER_PACK_CEILING: usize = 8192;
/// Safety ceiling for the configured per-pack file count.
pub(crate) const MAX_PACK_FILES_CEILING: usize = 131_072;
/// Safety ceiling for the configured per-pack directory entry count.
pub(crate) const MAX_PACK_ENTRIES_CEILING: usize = 262_144;
/// Safety ceiling for the configured catalogue program count.
pub(crate) const MAX_PROGRAMS_CEILING: usize = 1_048_576;
/// Safety ceiling for the configured catalogue page size.
pub(crate) const MAX_CATALOGUE_PAGE_CEILING: usize = 65_536;

/// Effective renderer pack/catalogue count limits for this process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RendererPackLimits {
    /// Maximum packs discovered across all allowed roots.
    pub(crate) max_packs: usize,
    /// Maximum overrides declared by one pack.
    pub(crate) max_overrides_per_pack: usize,
    /// Maximum regular files in one pack tree.
    pub(crate) max_pack_files: usize,
    /// Maximum directory entries (files, directories, links) in one pack tree.
    pub(crate) max_pack_entries: usize,
    /// Maximum program entries retained in the run catalogue.
    pub(crate) max_programs: usize,
    /// Maximum catalogue page size returned by one `programs()` request.
    pub(crate) max_catalogue_page: usize,
}

impl Default for RendererPackLimits {
    fn default() -> Self {
        Self {
            max_packs: MAX_PACKS,
            max_overrides_per_pack: MAX_OVERRIDES_PER_PACK,
            max_pack_files: MAX_PACK_FILES,
            max_pack_entries: MAX_PACK_ENTRIES,
            max_programs: MAX_PROGRAMS,
            max_catalogue_page: MAX_CATALOGUE_PAGE,
        }
    }
}

/// Resolve one count override; absent/invalid values use `default`, accepted values clamp to
/// `1..=ceiling`.
fn resolve(raw: Option<&str>, default: usize, ceiling: usize) -> usize {
    raw.and_then(|value| value.trim().parse::<usize>().ok())
        .map_or(default, |value| value.clamp(1, ceiling))
}

impl RendererPackLimits {
    /// Resolve limits from explicit override strings (see the `*_ENV` constants for order).
    pub(crate) fn from_values(
        packs: Option<&str>,
        overrides: Option<&str>,
        files: Option<&str>,
        entries: Option<&str>,
        programs: Option<&str>,
        page: Option<&str>,
    ) -> Self {
        let defaults = Self::default();
        Self {
            max_packs: resolve(packs, defaults.max_packs, MAX_PACKS_CEILING),
            max_overrides_per_pack: resolve(
                overrides,
                defaults.max_overrides_per_pack,
                MAX_OVERRIDES_PER_PACK_CEILING,
            ),
            max_pack_files: resolve(files, defaults.max_pack_files, MAX_PACK_FILES_CEILING),
            max_pack_entries: resolve(entries, defaults.max_pack_entries, MAX_PACK_ENTRIES_CEILING),
            max_programs: resolve(programs, defaults.max_programs, MAX_PROGRAMS_CEILING),
            max_catalogue_page: resolve(
                page,
                defaults.max_catalogue_page,
                MAX_CATALOGUE_PAGE_CEILING,
            ),
        }
    }

    /// Resolve limits from the process environment.
    pub(crate) fn from_env() -> Self {
        let packs = std::env::var(MAX_PACKS_ENV).ok();
        let overrides = std::env::var(MAX_OVERRIDES_PER_PACK_ENV).ok();
        let files = std::env::var(MAX_PACK_FILES_ENV).ok();
        let entries = std::env::var(MAX_PACK_ENTRIES_ENV).ok();
        let programs = std::env::var(MAX_PROGRAMS_ENV).ok();
        let page = std::env::var(MAX_CATALOGUE_PAGE_ENV).ok();
        Self::from_values(
            packs.as_deref(),
            overrides.as_deref(),
            files.as_deref(),
            entries.as_deref(),
            programs.as_deref(),
            page.as_deref(),
        )
    }
}

/// Effective process-lifetime renderer limits (environment read once).
pub(crate) fn limits() -> RendererPackLimits {
    static LIMITS: OnceLock<RendererPackLimits> = OnceLock::new();
    *LIMITS.get_or_init(RendererPackLimits::from_env)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_published_constants_and_overrides_clamp() {
        assert_eq!(
            RendererPackLimits::from_values(None, None, None, None, None, None),
            RendererPackLimits::default()
        );
        let raised = RendererPackLimits::from_values(
            Some("2048"),
            Some("1024"),
            Some("8192"),
            Some("16384"),
            Some("131072"),
            Some("8192"),
        );
        assert_eq!(raised.max_packs, 2048);
        assert_eq!(raised.max_overrides_per_pack, 1024);
        assert_eq!(raised.max_pack_files, 8192);
        assert_eq!(raised.max_pack_entries, 16384);
        assert_eq!(raised.max_programs, 131072);
        assert_eq!(raised.max_catalogue_page, 8192);

        let clamped = RendererPackLimits::from_values(
            Some("0"),
            Some("999999999"),
            Some("invalid"),
            Some("999999999"),
            Some("0"),
            Some("999999999"),
        );
        assert_eq!(clamped.max_packs, 1);
        assert_eq!(
            clamped.max_overrides_per_pack,
            MAX_OVERRIDES_PER_PACK_CEILING
        );
        assert_eq!(clamped.max_pack_files, MAX_PACK_FILES);
        assert_eq!(clamped.max_pack_entries, MAX_PACK_ENTRIES_CEILING);
        assert_eq!(clamped.max_programs, 1);
        assert_eq!(clamped.max_catalogue_page, MAX_CATALOGUE_PAGE_CEILING);
    }
}
