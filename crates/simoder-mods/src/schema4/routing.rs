#![forbid(unsafe_code)]

//! Schema 4 mod routing detector.
//!
//! The d3d9 loader runs two region-mod paths: the installed legacy `region.toon` path
//! (`region_declaration_loader`) and the Schema 4 `mod.toml` path (mount preparation). This module
//! classifies a mod directory so the loader can route it before trying either path:
//!
//! | evidence | route |
//! | --- | --- |
//! | `mod.toml` declares `schemaVersion = 4` | [`ModRoute::Schema4`] |
//! | `mod.toml` declares `schemaVersion = 2` or `3` | [`ModRoute::Legacy`] |
//! | `region.toon` exists without a schema-4 `mod.toml` | [`ModRoute::Legacy`] |
//! | anything else | [`ModRoute::Neither`] |
//!
//! A **malformed** `mod.toml` that still declares `schemaVersion = 4` routes to
//! [`ModRoute::Schema4`] so the Schema 4 mount reports a `FailedMod` with a stable [`RuleId`] instead
//! of silently treating the mod as "no region declaration" (the legacy loader's behaviour for a
//! missing `region.toon`). The tolerant declaration scan is only a routing hint: the Schema 4
//! loader re-validates the manifest strictly and fails closed with its typed error.
//!
//! Detection is read-only and never fails: unreadable/non-UTF-8 `mod.toml` is treated as malformed.

use std::fs;
use std::path::Path;

use crate::config;

/// Which region-mod code path a mod directory belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModRoute {
    /// `mod.toml` declares Schema 4 (`schemaVersion = 4`); route to the Schema 4 mount.
    Schema4,
    /// Legacy `region.toon` mod or schema-2/3 manifest; route to the installed legacy loader.
    Legacy,
    /// No region declaration of either schema; the mod is not a region mod.
    Neither,
}

impl ModRoute {
    /// Stable lowercase route name for logs (`schema4`, `legacy`, `neither`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Schema4 => "schema4",
            Self::Legacy => "legacy",
            Self::Neither => "neither",
        }
    }

    /// `true` for [`Self::Schema4`].
    pub const fn is_schema4(self) -> bool {
        matches!(self, Self::Schema4)
    }

    /// `true` for [`Self::Legacy`].
    pub const fn is_legacy(self) -> bool {
        matches!(self, Self::Legacy)
    }
}

/// Classify a mod directory for the loader (read-only; never fails).
///
/// See the module docs for the precedence. `mod.toml` is read as bounded text; a syntactically
/// valid document is classified by its top-level `schemaVersion` integer (integer `4` → Schema4,
/// `2`/`3` → Legacy). A malformed document falls back to a tolerant top-level
/// `schemaVersion = 4` declaration scan so a broken Schema 4 manifest still reaches the Schema 4
/// path and its typed `RuleId`. `region.toon` presence is the legacy fallback.
pub fn detect_mod_route(mod_root: &Path) -> ModRoute {
    let manifest_path = mod_root.join(config::MOD_MANIFEST_FILE_NAME);
    let legacy_declaration = fs::symlink_metadata(mod_root.join("region.toon")).is_ok();
    let manifest_text = fs::read(&manifest_path)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok());
    let Some(text) = manifest_text else {
        return if legacy_declaration {
            ModRoute::Legacy
        } else {
            ModRoute::Neither
        };
    };
    match text.parse::<toml::Value>() {
        Ok(value) => match value.get("schemaVersion").and_then(schema_version_number) {
            Some(4) => ModRoute::Schema4,
            Some(2) | Some(3) => ModRoute::Legacy,
            _ => {
                if legacy_declaration {
                    ModRoute::Legacy
                } else {
                    ModRoute::Neither
                }
            }
        },
        Err(_) => {
            if declares_schema_version_4(&text) {
                ModRoute::Schema4
            } else if legacy_declaration {
                ModRoute::Legacy
            } else {
                ModRoute::Neither
            }
        }
    }
}

/// Read `schemaVersion` as a number (integer `4`, or a quoted `"4"` string).
fn schema_version_number(value: &toml::Value) -> Option<u32> {
    match value {
        toml::Value::Integer(number) => u32::try_from(*number).ok(),
        toml::Value::String(text) => text.trim().parse::<u32>().ok(),
        _ => None,
    }
}

/// Tolerant scan for a top-level `schemaVersion = 4` declaration in a malformed manifest.
fn declares_schema_version_4(text: &str) -> bool {
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key.trim() != "schemaVersion" {
            continue;
        }
        let value = value.trim().trim_matches('"').trim_matches('\'').trim();
        return value == "4";
    }
    false
}
