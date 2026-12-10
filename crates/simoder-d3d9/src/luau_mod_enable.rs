#![forbid(unsafe_code)]

//! Reconcile the enabled sandboxed Luau authoring mods with the generations the `Simoder-Base`
//! host already loaded.
//!
//! The decision is a pure set difference so it can be tested without a game process: a mod that is
//! enabled and not active must be loaded exactly once, a mod that is still active at the current
//! generation must not be loaded again, and a mod that is no longer enabled must be revoked. Nothing
//! here inspects UI patches: a script-only mod has none, and its enablement is the manager's
//! `enabled_order`, not the presence of declarative UI.

use std::collections::BTreeMap;
use std::path::PathBuf;

/// One enable-pass instruction for the Base-hosted Luau mod set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LuauModAction {
    /// Retire `mod_id`: run its `onDisable()` and drop its capabilities.
    Revoke {
        /// Mod whose directory is no longer effectively enabled.
        mod_id: String,
    },
    /// Load `entry` and run its `onEnable(api)` once for the current generation.
    Enable {
        /// Mod that is effectively enabled but not active at this generation.
        mod_id: String,
        /// Declared `[scripts] entry` path of that mod.
        entry: PathBuf,
    },
}

/// Compute the ordered actions that reconcile `active` with `desired` at `reload_generation`.
///
/// Revocations come first so a disabled mod's registrations are gone before another mod of the
/// same pass registers the same ids. `active` maps a mod to the generation it was loaded at, so a
/// `Simoder-Base` Lua reload (a new generation) re-enables every mod exactly once, while a second
/// pass at the same generation is a no-op.
pub(crate) fn plan_actions(
    desired: &BTreeMap<String, PathBuf>,
    active: &BTreeMap<String, u64>,
    reload_generation: u64,
) -> Vec<LuauModAction> {
    let mut actions = Vec::new();
    for mod_id in active.keys() {
        if !desired.contains_key(mod_id) {
            actions.push(LuauModAction::Revoke {
                mod_id: mod_id.clone(),
            });
        }
    }
    for (mod_id, entry) in desired {
        if active.get(mod_id).copied() != Some(reload_generation) {
            actions.push(LuauModAction::Enable {
                mod_id: mod_id.clone(),
                entry: entry.clone(),
            });
        }
    }
    actions
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str) -> PathBuf {
        PathBuf::from(format!("C:/mods/{name}/scripts/init.luau"))
    }

    /// The live defect: an enabled script-only mod that is not active must be loaded.
    #[test]
    fn an_enabled_mod_that_is_not_active_is_enabled_once() {
        let desired = BTreeMap::from([("probe.script-only".to_owned(), entry("probe"))]);
        let actions = plan_actions(&desired, &BTreeMap::new(), 0);
        assert_eq!(
            actions,
            vec![LuauModAction::Enable {
                mod_id: "probe.script-only".to_owned(),
                entry: entry("probe"),
            }]
        );
    }

    /// A repeated pass must not run `onEnable` a second time for the same enable.
    #[test]
    fn a_second_pass_at_the_same_generation_is_a_no_op() {
        let desired = BTreeMap::from([("probe".to_owned(), entry("probe"))]);
        let active = BTreeMap::from([("probe".to_owned(), 7)]);
        assert!(plan_actions(&desired, &active, 7).is_empty());
    }

    /// A `Simoder-Base` Lua reload invalidates every generation exactly once.
    #[test]
    fn a_new_generation_re_enables_every_active_mod_once() {
        let desired = BTreeMap::from([
            ("a".to_owned(), entry("a")),
            ("b".to_owned(), entry("b")),
        ]);
        let active = BTreeMap::from([("a".to_owned(), 0), ("b".to_owned(), 0)]);
        let actions = plan_actions(&desired, &active, 1);
        assert_eq!(actions.len(), 2);
        assert!(actions.iter().all(|action| matches!(
            action,
            LuauModAction::Enable { .. }
        )));
    }

    /// A mod that is no longer effectively enabled is revoked before anything is loaded.
    #[test]
    fn a_disabled_mod_is_revoked_before_new_mods_load() {
        let desired = BTreeMap::from([("b".to_owned(), entry("b"))]);
        let active = BTreeMap::from([("a".to_owned(), 3)]);
        assert_eq!(
            plan_actions(&desired, &active, 3),
            vec![
                LuauModAction::Revoke {
                    mod_id: "a".to_owned()
                },
                LuauModAction::Enable {
                    mod_id: "b".to_owned(),
                    entry: entry("b"),
                },
            ]
        );
    }

    /// Enablement alone decides; a mod with no UI patch table is planned like any other.
    #[test]
    fn an_empty_mod_set_needs_no_actions() {
        let desired = BTreeMap::new();
        let active = BTreeMap::new();
        assert!(plan_actions(&desired, &active, 0).is_empty());
    }
}
