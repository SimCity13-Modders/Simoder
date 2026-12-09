#![forbid(unsafe_code)]

//! `api.hooks` capability: declaration and lifetime of native seam hooks owned by one mod.

use std::str::FromStr;
use std::sync::Arc;

use mlua::{Lua, Table};

use super::EngineOwner;

/// Where a capability's hook operations land.
#[derive(Clone)]
pub(super) enum HookHost {
    /// Live capability. Hook operations consult the reload-draft slot on every call, so a
    /// generation built while a draft was open is not frozen forever once the draft closes.
    Live { draft: super::ReloadDraftSlot },
    /// Staging candidate. Operations validate against a private registry and never touch the
    /// process, so script validation cannot install, remove, or observe a live hook.
    Staging,
}

impl HookHost {
    /// Whether a reload draft is open right now.
    fn frozen(&self) -> bool {
        match self {
            Self::Live { draft } => draft.lock().is_some(),
            Self::Staging => false,
        }
    }

    /// Whether this capability changes process state (a staging candidate does not).
    fn live(&self) -> bool {
        matches!(self, Self::Live { .. })
    }
}

/// Registry owner for one engine capability: the Base key for Base, the mod id and generation else.
fn hook_owner_for(owner: &EngineOwner) -> mlua::Result<crate::hooks::HookOwner> {
    let (mod_id, generation) = match owner {
        EngineOwner::Base => (crate::hooks::BASE_OWNER_ID.to_owned(), 1),
        EngineOwner::Mod(mod_id, generation) => (mod_id.clone(), *generation),
    };
    crate::hooks::HookOwner::new(mod_id, generation)
        .map_err(|error| mlua::Error::runtime(error.to_string()))
}

/// Project one registry record into a frozen Lua table with camelCase fields.
fn hook_record_table(lua: &Lua, record: &crate::hooks::HookRecord) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    table.set("id", record.id.as_u64())?;
    table.set("seam", record.seam.to_string())?;
    table.set("kind", record.kind.to_string())?;
    table.set("owner", record.owner.mod_id.as_str())?;
    table.set("generation", record.owner.generation)?;
    table.set("state", record.state.to_string())?;
    table.set_readonly(true);
    Ok(table)
}

/// Return the registry backing one capability: a private one for staging, the process one else.
fn registry_for(private: &Option<Arc<crate::hooks::HookRegistry>>) -> &crate::hooks::HookRegistry {
    match private {
        Some(registry) => registry,
        None => crate::hooks::global_hook_registry(),
    }
}

/// Build the `api.hooks` capability: declare, remove, and list native seam hooks.
///
/// Registrations are scoped to the calling capability, so a mod cannot remove another mod's hook.
/// A live capability is frozen while a reload draft is open, so a candidate that is later rejected
/// cannot leave a hook (or a removed one) behind. A staging candidate validates against a private
/// registry, so script validation never touches process state.
pub(super) fn build_hooks_api(
    lua: &Lua,
    owner: EngineOwner,
    host: HookHost,
) -> mlua::Result<Table> {
    let hooks = lua.create_table()?;
    let hook_owner = hook_owner_for(&owner)?;
    let host_for_install = host.clone();
    let host_for_remove = host.clone();
    let private: Option<Arc<crate::hooks::HookRegistry>> = match host {
        HookHost::Staging => Some(Arc::new(crate::hooks::HookRegistry::without_installer())),
        HookHost::Live { .. } => None,
    };

    hooks.set("version", 1)?;

    let install_owner = hook_owner.clone();
    let install_private = private.clone();
    hooks.set(
        "install",
        lua.create_function(move |lua, spec: Table| {
            if host_for_install.frozen() {
                return Err(mlua::Error::runtime(
                    "engine hooks are frozen during a reload draft",
                ));
            }
            if host_for_install.live() && !crate::hooks::bootstrap_ready() {
                return Err(mlua::Error::runtime(
                    "region-engine bootstrap batch is not ready; engine hooks are disabled",
                ));
            }
            let seam_name: String = spec.get("seam")?;
            let kind_name: String = spec.get("kind")?;
            let seam = crate::hooks::seams::RegionSeam::from_str(&seam_name)
                .map_err(|_| mlua::Error::runtime(format!("unknown seam '{seam_name}'")))?;
            let kind = crate::hooks::HookKind::from_str(&kind_name)
                .map_err(|_| mlua::Error::runtime(format!("unknown hook kind '{kind_name}'")))?;
            let descriptor =
                crate::hooks::HookDescriptor::new(seam, kind, install_owner.clone());
            let record = registry_for(&install_private)
                .install(descriptor)
                .map_err(|error| mlua::Error::runtime(error.to_string()))?;
            hook_record_table(lua, &record)
        })?,
    )?;

    let remove_owner = hook_owner;
    let remove_private = private.clone();
    hooks.set(
        "remove",
        lua.create_function(move |_, id: u64| {
            if host_for_remove.frozen() {
                return Err(mlua::Error::runtime(
                    "engine hooks are frozen during a reload draft",
                ));
            }
            if host_for_remove.live() && !crate::hooks::bootstrap_ready() {
                return Err(mlua::Error::runtime(
                    "region-engine bootstrap batch is not ready; engine hooks are disabled",
                ));
            }
            registry_for(&remove_private)
                .uninstall(crate::hooks::HookId::from_raw(id), &remove_owner)
                .map_err(|error| mlua::Error::runtime(error.to_string()))
        })?,
    )?;

    let list_private = private;
    hooks.set(
        "list",
        lua.create_function(move |lua, ()| {
            let out = lua.create_table()?;
            for (index, record) in registry_for(&list_private).list().into_iter().enumerate() {
                out.set(index + 1, hook_record_table(lua, &record)?)?;
            }
            out.set_readonly(true);
            Ok(out)
        })?,
    )?;

    hooks.set_readonly(true);
    Ok(hooks)
}

#[cfg(test)]
mod tests {
    use parking_lot::Mutex;

    use super::*;

    /// Serializes tests that touch the process-wide hook registry.
    static GLOBAL_HOOKS: Mutex<()> = Mutex::new(());

    fn expose(lua: &Lua, name: &str, owner: EngineOwner, host: HookHost) {
        if !matches!(host, HookHost::Staging) {
            // A live capability is gated on the loader batch; tests stand in for the loader.
            crate::hooks::mark_bootstrap_ready();
        }
        let api = build_hooks_api(lua, owner, host).expect("api");
        lua.globals().set(name, api).expect("expose");
    }

    fn live() -> HookHost {
        HookHost::Live {
            draft: Arc::new(Mutex::new(None)),
        }
    }

    fn owner(generation: u64) -> EngineOwner {
        EngineOwner::Mod("test.hooks.own".to_owned(), generation)
    }

    #[test]
    fn staging_validates_against_a_private_registry() {
        let _guard = GLOBAL_HOOKS.lock();
        let lua = Lua::new();
        expose(&lua, "hooks", owner(1), HookHost::Staging);
        let id = lua
            .load(
                r#"local record = hooks.install({ seam = "zoningGridInit", kind = "post" })
                   assert(record.state == "declared", record.state)
                   assert(#hooks.list() == 1)
                   return record.id"#,
            )
            .eval::<u64>()
            .expect("staging install validates");
        lua.load(format!("hooks.remove({id})"))
            .exec()
            .expect("staging remove");
        assert_eq!(
            crate::hooks::global_hook_registry().len(),
            0,
            "staging must not touch the process registry"
        );
    }

    #[test]
    fn live_capability_tracks_the_draft_slot_per_call() {
        let _guard = GLOBAL_HOOKS.lock();
        let lua = Lua::new();
        let draft: super::super::ReloadDraftSlot = Arc::new(Mutex::new(Some(
            super::super::ModReloadDraft::new("test.hooks.own", 2),
        )));
        expose(
            &lua,
            "hooks",
            owner(2),
            HookHost::Live {
                draft: draft.clone(),
            },
        );

        // While the draft is open, a candidate must not change process state.
        let frozen = lua
            .load(r#"hooks.install({ seam = "zoningGridInit", kind = "post" })"#)
            .exec()
            .unwrap_err();
        assert!(frozen.to_string().contains("frozen"), "{frozen}");
        let remove = lua.load("hooks.remove(1)").exec().unwrap_err();
        assert!(remove.to_string().contains("frozen"), "{remove}");
        assert_eq!(crate::hooks::global_hook_registry().len(), 0);

        // The flag is consulted per call: once the draft closes, the same capability works.
        *draft.lock() = None;
        let id = lua
            .load(r#"return hooks.install({ seam = "zoningGridInit", kind = "post" }).id"#)
            .eval::<u64>()
            .expect("install after the draft closed");
        lua.load(format!("hooks.remove({id})"))
            .exec()
            .expect("remove after the draft closed");
        assert_eq!(crate::hooks::global_hook_registry().len(), 0);
    }

    #[test]
    fn live_mod_declares_lists_and_removes_its_hook() {
        let _guard = GLOBAL_HOOKS.lock();
        let lua = Lua::new();
        expose(&lua, "hooks", owner(1), live());
        let id = lua
            .load(
                r#"local record = hooks.install({ seam = "zoningGridInit", kind = "post" })
                   assert(record.state == "declared", record.state)
                   assert(record.owner == "test.hooks.own", record.owner)
                   assert(record.generation == 1)
                   local listed = hooks.list()
                   assert(#listed == 1)
                   assert(listed[1].id == record.id)
                   return record.id"#,
            )
            .eval::<u64>()
            .expect("install");
        assert_eq!(crate::hooks::global_hook_registry().len(), 1);
        lua.load(format!("hooks.remove({id})"))
            .exec()
            .expect("remove");
        assert_eq!(crate::hooks::global_hook_registry().len(), 0);
    }

    #[test]
    fn call_site_seam_and_unknown_kind_are_refused() {
        let _guard = GLOBAL_HOOKS.lock();
        let lua = Lua::new();
        expose(&lua, "hooks", owner(1), live());
        let seam_error = lua
            .load(r#"hooks.install({ seam = "stampHalf", kind = "post" })"#)
            .exec()
            .unwrap_err();
        assert!(
            seam_error.to_string().contains("not installable"),
            "{seam_error}"
        );
        let kind_error = lua
            .load(r#"hooks.install({ seam = "zoningGridInit", kind = "override" })"#)
            .exec()
            .unwrap_err();
        assert!(
            kind_error.to_string().contains("not supported"),
            "{kind_error}"
        );
        let name_error = lua
            .load(r#"hooks.install({ seam = "notASeam", kind = "post" })"#)
            .exec()
            .unwrap_err();
        assert!(
            name_error.to_string().contains("unknown seam"),
            "{name_error}"
        );
        assert_eq!(crate::hooks::global_hook_registry().len(), 0);
    }

    #[test]
    fn another_mod_cannot_remove_a_hook() {
        let _guard = GLOBAL_HOOKS.lock();
        let lua = Lua::new();
        expose(&lua, "owner", owner(1), live());
        expose(
            &lua,
            "intruder",
            EngineOwner::Mod("test.hooks.intruder".to_owned(), 1),
            live(),
        );
        let id = lua
            .load(r#"return owner.install({ seam = "zoningGridPointQuery", kind = "pre" }).id"#)
            .eval::<u64>()
            .expect("install");
        let error = lua
            .load(format!("intruder.remove({id})"))
            .exec()
            .unwrap_err();
        assert!(error.to_string().contains("owned by"), "{error}");
        assert_eq!(crate::hooks::global_hook_registry().len(), 1);
        lua.load(format!("owner.remove({id})"))
            .exec()
            .expect("cleanup");
        assert_eq!(crate::hooks::global_hook_registry().len(), 0);
    }
}
