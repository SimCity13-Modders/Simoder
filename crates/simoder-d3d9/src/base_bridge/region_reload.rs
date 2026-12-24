#![forbid(unsafe_code)]

//! Region-declaring mod hot-reload guard.
//!
//! Schema 4 and legacy `region.toon` declarations are registered by the region declaration loader
//! at startup and re-applied by the Mods backend whenever the enabled region-declaring mod set
//! changes (enable/disable/refresh; profiles are applied under the mod id as owner). A Luau
//! script reload
//! publishes a new generation by **exact-replacing** the owner's profiles ([`super::ModReloadDraft`]
//! → `replace_owner_profiles`), so a reload of a region-declaring mod would silently prune the
//! declared profile and fall back to vanilla dimensions. The reload publication does not re-stage
//! region declarations, so this refusal remains fail-closed.
//!
//! This module owns the fail-closed decision. [`region_reload_decision`] is pure and read-only:
//!
//! - **schema-4 region mod** — `mod.toml` declares `schemaVersion = 4` (including a malformed
//!   manifest, mirroring [`simoder_mods::detect_mod_route`]) → refuse with
//!   [`RegionDeclaration::Schema4Manifest`];
//! - **legacy region mod** — `region.toon` exists at the mod root (even as an unexpected entry) →
//!   refuse with [`RegionDeclaration::LegacyRegionToon`];
//! - **everything else** → allow. A schema-2/3 `mod.toml` *without* `region.toon` is an ordinary
//!   script/UI/prop mod (e.g. `simoder.ui_gallery`), not a region declaration, and keeps hot
//!   reloading (text, locale, icons, script logic, deposit view).
//!
//! [`BaseRuntimeHost::reload_luau_mod`](super::BaseRuntimeHost::reload_luau_mod) checks the decision
//! **before** reading scripts, staging a draft, executing `onEnable` or touching catalogs/profiles;
//! on refusal the previous generation and the active region profile stay in place and the named
//! reason ([`REGION_HOT_RELOAD_REFUSED`]) is returned to the caller, which logs it as
//! `Luau generation rejected: REGION_HOT_RELOAD_REFUSED: ...` (mod log warning). Region reload
//! itself is not yet supported; the supported way to apply an edited region mod is to disable and re-enable it
//! in the Mods menu (which re-reads the declaration) or restart the game.
//!
//! The JS/TS script reload path (`replace_javascript` / `publish_javascript`) never publishes a
//! [`super::ModReloadDraft`] and therefore cannot prune region profiles; it is not affected by this
//! guard: enabling/disabling a region mod re-applies or unregisters its declaration in
//! `IntegratedSimoderRuntime::refresh_region_declarations_after_mod_change` (it never publishes a
//! Luau reload draft, so it cannot prune the declaration's profiles).

use std::fs;
use std::path::Path;

use simoder_mods::{config::REGION_DECLARATION_FILE_NAME, detect_mod_route};

/// Stable named refusal prefix (logs, errors and docs cite this identifier).
pub const REGION_HOT_RELOAD_REFUSED: &str = "REGION_HOT_RELOAD_REFUSED";

/// What the mod root declares, and therefore why its reload is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegionDeclaration {
    /// Legacy region mod: `region.toon` at the mod root.
    LegacyRegionToon,
    /// Schema 4 region mod: `mod.toml` declares `schemaVersion = 4` (even when malformed).
    Schema4Manifest,
}

impl RegionDeclaration {
    /// Stable human/machine phrase used in the named refusal reason.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LegacyRegionToon => "legacy region.toon",
            Self::Schema4Manifest => "schema-4 mod.toml",
        }
    }
}

/// Pure hot-reload decision for one mod root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegionReloadDecision {
    /// The mod does not declare a region; hot reload is allowed (non-region hot classes).
    Allow,
    /// The mod declares a region; reload must fail closed to protect the active profile.
    Refuse {
        /// Which declaration was detected.
        declaration: RegionDeclaration,
    },
}

impl RegionReloadDecision {
    /// `true` when reloading the mod is allowed.
    pub const fn is_allowed(self) -> bool {
        matches!(self, Self::Allow)
    }

    /// The named refusal reason for `mod_id`, or `None` when the reload is allowed.
    ///
    /// The message starts with [`REGION_HOT_RELOAD_REFUSED`] and names the mod, the detected
    /// declaration and the reason/action, so logs distinguish this from ordinary script failures.
    pub fn refusal_reason(self, mod_id: &str) -> Option<String> {
        match self {
            Self::Allow => None,
            Self::Refuse { declaration } => Some(format!(
                "{REGION_HOT_RELOAD_REFUSED}: mod '{mod_id}' declares a region ({}) - reloading it \
                 would replace the owner's profiles and remove the active region profile, so the live \
                 generation and region profile are kept; disable and re-enable the mod (or restart the \
                 game) to apply region-mod changes (script hot reload of a region-declaring mod stays \
                 refused, #69)",
                declaration.as_str()
            )),
        }
    }
}

/// Decide whether a mod root may be hot-reloaded.
///
/// Read-only and infallible: unreadable manifests are treated as malformed by
/// [`detect_mod_route`], and a schema-4 declaration still fails closed. A `Legacy` route alone is
/// **not** a region declaration: schema-2/3 script/UI/prop mods route `Legacy` too; only an actual
/// `region.toon` entry makes a mod region-declaring (the legacy region declaration loader's input).
pub fn region_reload_decision(mod_root: &Path) -> RegionReloadDecision {
    // Schema 4 first: the loader routes a schema-4 mod.toml (including a malformed one) to the
    // schema-4 mount, so that declaration is the one that owns the region profiles.
    if detect_mod_route(mod_root).is_schema4() {
        return RegionReloadDecision::Refuse {
            declaration: RegionDeclaration::Schema4Manifest,
        };
    }
    // Legacy region declaration: `region.toon` at the root (symlink_metadata is fail-closed for
    // directories, symlinks and reparse points: any entry counts as a declaration).
    if fs::symlink_metadata(mod_root.join(REGION_DECLARATION_FILE_NAME)).is_ok() {
        return RegionReloadDecision::Refuse {
            declaration: RegionDeclaration::LegacyRegionToon,
        };
    }
    RegionReloadDecision::Allow
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, relative: &str, text: &str) {
        let path = root.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, text).unwrap();
    }

    const SCHEMA2_SCRIPT_MOD: &str = "schemaVersion = 2\nformat = \"simoder.authoring\"\n\n[metadata]\nid = \"test.script\"\nname = \"Script\"\nauthor = \"Test\"\nversion = \"0.1.0\"\ndescription = \"non-region script mod\"\n\n[scripts]\nlanguage = \"luau\"\nentry = \"scripts/init.luau\"\nmemoryMiB = 8\nbudgetMs = 2\n";
    const SCHEMA4_REGION_MOD: &str =
        "schemaVersion = 4\ncontract = \"simoder.region\"\n\n[[regions]]\nname = \"test\"\n";

    #[test]
    fn non_region_script_mods_keep_hot_reloading() {
        let root = tempfile::tempdir().unwrap();
        write(root.path(), "mod.toml", SCHEMA2_SCRIPT_MOD);
        write(
            root.path(),
            "scripts/init.luau",
            "return { onEnable = function() end }\n",
        );
        let decision = region_reload_decision(root.path());
        assert_eq!(decision, RegionReloadDecision::Allow);
        assert!(decision.is_allowed());
        assert_eq!(decision.refusal_reason("test.script"), None);
    }

    #[test]
    fn missing_directory_and_plain_directories_are_not_region_declarations() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(
            region_reload_decision(root.path()),
            RegionReloadDecision::Allow
        );
        assert_eq!(
            region_reload_decision(&root.path().join("does-not-exist")),
            RegionReloadDecision::Allow
        );
        // A nested region.toon (not at the mod root) is not a declaration.
        write(root.path(), "nested/region.toon", "name = \"nested\"\n");
        write(root.path(), "mod.toml", SCHEMA2_SCRIPT_MOD);
        assert_eq!(
            region_reload_decision(root.path()),
            RegionReloadDecision::Allow
        );
    }

    #[test]
    fn legacy_region_toon_mods_are_refused_with_a_named_reason() {
        let root = tempfile::tempdir().unwrap();
        write(root.path(), "mod.toml", SCHEMA2_SCRIPT_MOD);
        write(root.path(), "region.toon", "name = \"superflat\"\n");
        let decision = region_reload_decision(root.path());
        assert_eq!(
            decision,
            RegionReloadDecision::Refuse {
                declaration: RegionDeclaration::LegacyRegionToon
            }
        );
        let reason = decision.refusal_reason("simoder.superflat-region").unwrap();
        assert!(reason.starts_with(REGION_HOT_RELOAD_REFUSED), "{reason}");
        assert!(reason.contains("simoder.superflat-region"), "{reason}");
        assert!(reason.contains("legacy region.toon"), "{reason}");
        assert!(reason.contains("#69"), "{reason}");
    }

    #[test]
    fn schema4_region_mods_are_refused_even_when_the_manifest_is_malformed() {
        let root = tempfile::tempdir().unwrap();
        write(root.path(), "mod.toml", SCHEMA4_REGION_MOD);
        assert_eq!(
            region_reload_decision(root.path()),
            RegionReloadDecision::Refuse {
                declaration: RegionDeclaration::Schema4Manifest
            }
        );
        let reason = region_reload_decision(root.path())
            .refusal_reason("region.example")
            .unwrap();
        assert!(reason.contains("schema-4 mod.toml"), "{reason}");

        // Malformed TOML that still declares schemaVersion = 4 routes Schema4 (fail closed).
        let malformed = tempfile::tempdir().unwrap();
        write(
            malformed.path(),
            "mod.toml",
            "schemaVersion = 4\ncontract = [broken\n",
        );
        assert_eq!(
            region_reload_decision(malformed.path()),
            RegionReloadDecision::Refuse {
                declaration: RegionDeclaration::Schema4Manifest
            }
        );
    }

    #[test]
    fn region_toon_entries_fail_closed_and_schema4_takes_precedence() {
        // A region.toon directory/symlink still counts as a declaration.
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("region.toon")).unwrap();
        assert_eq!(
            region_reload_decision(root.path()),
            RegionReloadDecision::Refuse {
                declaration: RegionDeclaration::LegacyRegionToon
            }
        );
        // Both declarations: the schema-4 manifest is the loader's route and owns the profiles.
        let both = tempfile::tempdir().unwrap();
        write(both.path(), "region.toon", "name = \"test\"\n");
        write(both.path(), "mod.toml", SCHEMA4_REGION_MOD);
        assert_eq!(
            region_reload_decision(both.path()),
            RegionReloadDecision::Refuse {
                declaration: RegionDeclaration::Schema4Manifest
            }
        );
    }
}
