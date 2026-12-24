//! Single-owner validation for safe relative POSIX paths and prefix containment.
//!
//! This module is the workspace owner for deciding whether a string is an admissible relative
//! POSIX path. It uses an allowlist: only normalized relative paths made of ordinary segments
//! are accepted, and traversal, NUL, drive/UNC, Windows-unsafe trailing dot/space and wildcard
//! characters are rejected. Filesystem-specific symlink/reparse checks remain in the crate that
//! touches the filesystem ("simoder-formats::reject_reparse_or_symlink").

use std::path::{Path, PathBuf};

use relative_path::{Component, RelativePath, RelativePathBuf};

/// Maximum accepted byte length of a relative POSIX path.
pub const MAX_RELATIVE_PATH_BYTES: usize = 1024;

/// Reason a candidate relative path or prefix was rejected by ["RelativePosixPath"].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SafePathError {
    /// The path is empty, too long, absolute, or ends with a separator.
    #[error(
        "path '{0}' must be a non-empty relative POSIX path of at most {MAX_RELATIVE_PATH_BYTES} bytes"
    )]
    InvalidForm(String),
    /// The path contains a character outside the accepted relative POSIX allowlist (backslash,
    /// colon, NUL, control character, or Windows wildcard/reserved punctuation).
    #[error("path '{0}' contains forbidden character {1:?}")]
    ForbiddenCharacter(String, char),
    /// A segment is empty, "." or "..", or ends in a dot/space that Windows would strip.
    #[error("path '{0}' contains unsafe component '{1}'")]
    UnsafeComponent(String, String),
    /// The required prefix itself is not an admissible relative POSIX path.
    #[error("required prefix '{0}' is not a safe relative POSIX path")]
    InvalidPrefix(String),
    /// The normalized path does not name a child beneath the required prefix.
    #[error("normalized path '{path}' escapes required prefix '{prefix}'")]
    EscapesPrefix {
        /// Normalized path that failed containment.
        path: String,
        /// Required prefix the path had to reside under.
        prefix: String,
    },
}

/// A validated, normalized, relative POSIX path that cannot escape its root.
///
/// Construction goes through ["RelativePosixPath::parse"] (strict allowlist) or
/// ["RelativePosixPath::parse_prefix"] (a directory prefix, optionally with one trailing "/").
/// The inner representation is a "relative-path" "RelativePathBuf", so component-wise prefix
/// checks are portable and cannot be fooled by sibling names such as "scripts2".
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RelativePosixPath(RelativePathBuf);

impl RelativePosixPath {
    /// Parse and validate one strict relative POSIX path.
    ///
    /// Rejects empty/over-long paths, leading or trailing "/", backslashes, colons (drive
    /// letters, alternate data streams, UNC), NUL and ASCII control characters, Windows
    /// wildcard/reserved characters (* ? " < > |), empty/"."/".." segments, and segments ending
    /// in "." or space. The returned path is guaranteed to be normalized.
    ///
    /// # Errors
    ///
    /// Returns ["SafePathError"] describing the first rejected form or component.
    pub fn parse(raw: &str) -> Result<Self, SafePathError> {
        validate_raw(raw)?;
        let relative = RelativePath::new(raw);
        for component in relative.components() {
            match component {
                Component::Normal(part) if is_safe_segment(part) => {}
                Component::Normal(part) => {
                    return Err(SafePathError::UnsafeComponent(
                        raw.to_string(),
                        part.to_string(),
                    ));
                }
                Component::CurDir => {
                    return Err(SafePathError::UnsafeComponent(raw.to_string(), ".".into()));
                }
                Component::ParentDir => {
                    return Err(SafePathError::UnsafeComponent(raw.to_string(), "..".into()));
                }
            }
        }
        let normalized = relative.normalize();
        if normalized.as_str() != raw {
            return Err(SafePathError::InvalidForm(raw.to_string()));
        }
        Ok(Self(normalized))
    }

    /// Parse a directory prefix, allowing one optional trailing "/" (for example "scripts/").
    ///
    /// # Errors
    ///
    /// Returns ["SafePathError::InvalidPrefix"] when the prefix is not a safe relative path.
    pub fn parse_prefix(raw: &str) -> Result<Self, SafePathError> {
        let trimmed = raw.strip_suffix('/').unwrap_or(raw);
        if trimmed.is_empty() {
            return Err(SafePathError::InvalidPrefix(raw.to_string()));
        }
        Self::parse(trimmed).map_err(|_| SafePathError::InvalidPrefix(raw.to_string()))
    }

    /// Return the validated normalized path text.
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    /// Return the underlying "relative-path" value for portable path operations.
    pub fn as_relative_path(&self) -> &RelativePath {
        &self.0
    }

    /// Join this validated relative path onto "base", returning a platform path.
    pub fn join_to(&self, base: &Path) -> PathBuf {
        self.0.to_path(base)
    }

    /// Return "true" when this path names a descendant (not the prefix itself) of "prefix".
    pub fn is_under(&self, prefix: &RelativePosixPath) -> bool {
        self.0
            .strip_prefix(&prefix.0)
            .is_ok_and(|rest| !rest.as_str().is_empty())
    }
}

/// Normalize a relative POSIX module path under an optional base directory and require it to
/// remain a descendant of "required_prefix".
///
/// "requested" may contain "." and ".." components (for example a relative module import), which
/// are resolved lexically with "relative-path"; the normalized result must still be a strict
/// child of "required_prefix". "base_dir" may be empty or must itself be a safe relative path.
///
/// # Errors
///
/// Returns ["SafePathError"] when the request is not a relative POSIX path, the base or prefix is
/// invalid, or the normalized path escapes "required_prefix".
pub fn normalize_contained_posix_path(
    base_dir: &str,
    requested: &str,
    required_prefix: &str,
) -> Result<String, SafePathError> {
    let prefix = RelativePosixPath::parse_prefix(required_prefix)?;
    let base = if base_dir.is_empty() {
        None
    } else {
        Some(RelativePosixPath::parse(base_dir)?)
    };
    if requested.is_empty()
        || requested.ends_with('/')
        || requested.starts_with('/')
        || requested.len() > MAX_RELATIVE_PATH_BYTES
    {
        return Err(SafePathError::InvalidForm(requested.to_string()));
    }
    reject_forbidden_characters(requested)?;
    if requested.split('/').any(str::is_empty) {
        return Err(SafePathError::UnsafeComponent(
            requested.to_string(),
            String::new(),
        ));
    }
    let normalized = match &base {
        Some(base) => RelativePath::new(base.as_str()).join_normalized(requested),
        None => RelativePath::new(requested).normalize(),
    };
    let safe = RelativePosixPath::parse(normalized.as_str()).map_err(|_| {
        SafePathError::EscapesPrefix {
            path: normalized.as_str().to_string(),
            prefix: required_prefix.to_string(),
        }
    })?;
    if !safe.is_under(&prefix) {
        return Err(SafePathError::EscapesPrefix {
            path: safe.as_str().to_string(),
            prefix: required_prefix.to_string(),
        });
    }
    Ok(safe.as_str().to_string())
}

/// Validate the shared outer form of a relative POSIX path string.
fn validate_raw(raw: &str) -> Result<(), SafePathError> {
    if raw.is_empty()
        || raw.len() > MAX_RELATIVE_PATH_BYTES
        || raw.starts_with('/')
        || raw.ends_with('/')
    {
        return Err(SafePathError::InvalidForm(raw.to_string()));
    }
    reject_forbidden_characters(raw)?;
    if raw.split('/').any(str::is_empty) {
        return Err(SafePathError::UnsafeComponent(
            raw.to_string(),
            String::new(),
        ));
    }
    Ok(())
}

/// Reject characters outside the relative POSIX path allowlist.
fn reject_forbidden_characters(raw: &str) -> Result<(), SafePathError> {
    for character in raw.chars() {
        let forbidden = character == '\\'
            || character == ':'
            || character == '\0'
            || character.is_control()
            || matches!(character, '*' | '?' | '"' | '<' | '>' | '|');
        if forbidden {
            return Err(SafePathError::ForbiddenCharacter(
                raw.to_string(),
                character,
            ));
        }
    }
    Ok(())
}

/// Return "true" when a normal path segment is Windows-portable.
fn is_safe_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment != "."
        && segment != ".."
        && !segment.ends_with('.')
        && !segment.ends_with(' ')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_parse_accepts_plain_relative_posix_paths() {
        for raw in ["scripts/init.luau", "a/b/c.txt", "icon.png", "a b/c-d_e.f"] {
            let parsed = RelativePosixPath::parse(raw).expect("valid relative path");
            assert_eq!(parsed.as_str(), raw);
        }
    }

    #[test]
    fn strict_parse_rejects_traversal_absolute_backslash_drive_unc_and_nul() {
        for raw in [
            "",
            "/etc/passwd",
            "../escape.exe",
            "foo/../../bar",
            "a/../b",
            "a/./b",
            "a//b",
            "a/",
            "a\\b",
            "C:/Windows/x",
            "C:x",
            "\\\\server\\share\\x",
            "a\0b",
            "a/b\u{1}",
            "a/b.",
            "a/b ",
            "a*b",
            "a?b",
            "a|b",
            "a\"b",
            "a<b",
            "a>b",
        ] {
            assert!(
                RelativePosixPath::parse(raw).is_err(),
                "must reject unsafe path {raw:?}"
            );
        }
    }

    #[test]
    fn strict_parse_enforces_the_byte_limit() {
        let exact = "a".repeat(MAX_RELATIVE_PATH_BYTES);
        assert!(RelativePosixPath::parse(&exact).is_ok());
        let over = "a".repeat(MAX_RELATIVE_PATH_BYTES + 1);
        assert!(RelativePosixPath::parse(&over).is_err());
    }

    #[test]
    fn containment_is_component_wise_not_string_prefix() {
        let prefix = RelativePosixPath::parse_prefix("scripts/").expect("prefix");
        let inside = RelativePosixPath::parse("scripts/modules/helper.luau").expect("inside");
        let sibling = RelativePosixPath::parse("scripts2/helper.luau").expect("sibling");
        let root_only = RelativePosixPath::parse("scripts").expect("root only");
        assert_eq!(prefix.as_str(), "scripts");
        assert!(inside.is_under(&prefix));
        assert!(!sibling.is_under(&prefix));
        assert!(!root_only.is_under(&prefix));
    }

    #[test]
    fn normalization_keeps_relative_requires_inside_the_required_prefix() {
        assert_eq!(
            normalize_contained_posix_path("", "scripts/main.luau", "scripts/").unwrap(),
            "scripts/main.luau"
        );
        assert_eq!(
            normalize_contained_posix_path("scripts", "./helper.luau", "scripts/").unwrap(),
            "scripts/helper.luau"
        );
        assert_eq!(
            normalize_contained_posix_path("scripts/sub", "../lib/x.luau", "scripts/").unwrap(),
            "scripts/lib/x.luau"
        );
        assert_eq!(
            normalize_contained_posix_path("", "locs/en-US.toon", "locs/").unwrap(),
            "locs/en-US.toon"
        );
    }

    #[test]
    fn normalization_rejects_escapes_absolute_windows_and_root_aliases() {
        for (base, requested, prefix) in [
            ("scripts", "../../escape.luau", "scripts/"),
            ("", "../escape.luau", "scripts/"),
            ("", "/scripts/main.luau", "scripts/"),
            ("", "scripts\\main.luau", "scripts/"),
            ("", "scripts/main.luau\0", "scripts/"),
            ("", "scripts//main.luau", "scripts/"),
            ("", "scripts", "scripts/"),
            ("", "scripts/", "scripts/"),
            ("", "scripts2/main.luau", "scripts/"),
            ("../outside", "main.luau", "scripts/"),
            ("scripts", "../main.luau", "scripts"),
        ] {
            assert!(
                normalize_contained_posix_path(base, requested, prefix).is_err(),
                "must reject base={base:?} requested={requested:?} prefix={prefix:?}"
            );
        }
    }
}
