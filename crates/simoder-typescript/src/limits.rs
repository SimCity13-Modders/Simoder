//! Process-lifetime count limits for compiling a mod's TypeScript source tree.
//!
//! The source byte budget is a memory safety bound; file and tree-entry counts are capability
//! limits. Both default to the published values and can be raised through environment overrides
//! within explicit safety ceilings so larger multi-file mods compile without relaxing memory
//! bounds. Values are read once per process; tests exercise [`TypeScriptLimits::from_values`]
//! directly.

use std::sync::OnceLock;

/// Default maximum total source bytes compiled for one mod (`8 MiB`).
pub const MAX_SOURCE_BYTES: usize = 8 * 1024 * 1024;
/// Default maximum number of script files compiled for one mod.
pub const MAX_FILES: usize = 256;
/// Default maximum number of directory entries visited under `scripts/`.
pub const MAX_TREE_ENTRIES: usize = 2048;

/// Environment override for [`TypeScriptLimits::max_source_bytes`] (`1..=67108864`).
pub const MAX_SOURCE_BYTES_ENV: &str = "SIMODER_TYPESCRIPT_MAX_SOURCE_BYTES";
/// Environment override for [`TypeScriptLimits::max_files`] (`1..=16384`).
pub const MAX_FILES_ENV: &str = "SIMODER_TYPESCRIPT_MAX_FILES";
/// Environment override for [`TypeScriptLimits::max_tree_entries`] (`1..=131072`).
pub const MAX_TREE_ENTRIES_ENV: &str = "SIMODER_TYPESCRIPT_MAX_TREE_ENTRIES";
/// Safety ceiling for configured total source bytes (`64 MiB`).
pub const MAX_SOURCE_BYTES_CEILING: usize = 64 * 1024 * 1024;
/// Safety ceiling for configured script file count.
pub const MAX_FILES_CEILING: usize = 16_384;
/// Safety ceiling for configured tree entry count.
pub const MAX_TREE_ENTRIES_CEILING: usize = 131_072;

/// Effective TypeScript source-tree limits for this process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TypeScriptLimits {
    /// Maximum total source bytes read across all files of one mod.
    pub max_source_bytes: usize,
    /// Maximum number of script files included in one snapshot.
    pub max_files: usize,
    /// Maximum directory entries visited while walking `scripts/`.
    pub max_tree_entries: usize,
}

impl Default for TypeScriptLimits {
    fn default() -> Self {
        Self {
            max_source_bytes: MAX_SOURCE_BYTES,
            max_files: MAX_FILES,
            max_tree_entries: MAX_TREE_ENTRIES,
        }
    }
}

impl TypeScriptLimits {
    /// Resolve limits from explicit override strings; absent or invalid values use the defaults
    /// and accepted values clamp to `1..=ceiling`.
    pub fn from_values(
        source_bytes: Option<&str>,
        files: Option<&str>,
        tree_entries: Option<&str>,
    ) -> Self {
        let defaults = Self::default();
        Self {
            max_source_bytes: source_bytes
                .and_then(|raw| raw.trim().parse::<usize>().ok())
                .map_or(defaults.max_source_bytes, |value| {
                    value.clamp(1, MAX_SOURCE_BYTES_CEILING)
                }),
            max_files: files
                .and_then(|raw| raw.trim().parse::<usize>().ok())
                .map_or(defaults.max_files, |value| {
                    value.clamp(1, MAX_FILES_CEILING)
                }),
            max_tree_entries: tree_entries
                .and_then(|raw| raw.trim().parse::<usize>().ok())
                .map_or(defaults.max_tree_entries, |value| {
                    value.clamp(1, MAX_TREE_ENTRIES_CEILING)
                }),
        }
    }

    /// Resolve limits from the process environment.
    pub fn from_env() -> Self {
        let source_bytes = std::env::var(MAX_SOURCE_BYTES_ENV).ok();
        let files = std::env::var(MAX_FILES_ENV).ok();
        let tree_entries = std::env::var(MAX_TREE_ENTRIES_ENV).ok();
        Self::from_values(
            source_bytes.as_deref(),
            files.as_deref(),
            tree_entries.as_deref(),
        )
    }
}

/// Effective process-lifetime TypeScript limits (environment read once).
pub fn limits() -> TypeScriptLimits {
    static LIMITS: OnceLock<TypeScriptLimits> = OnceLock::new();
    *LIMITS.get_or_init(TypeScriptLimits::from_env)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_overrides_clamp() {
        assert_eq!(
            TypeScriptLimits::from_values(None, None, None),
            TypeScriptLimits::default()
        );
        let raised = TypeScriptLimits::from_values(Some("16777216"), Some("1024"), Some("8192"));
        assert_eq!(raised.max_source_bytes, 16 * 1024 * 1024);
        assert_eq!(raised.max_files, 1024);
        assert_eq!(raised.max_tree_entries, 8192);
        let clamped = TypeScriptLimits::from_values(Some("0"), Some("999999"), Some("bad"));
        assert_eq!(clamped.max_source_bytes, 1);
        assert_eq!(clamped.max_files, MAX_FILES_CEILING);
        assert_eq!(clamped.max_tree_entries, MAX_TREE_ENTRIES);
    }
}
