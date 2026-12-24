#![forbid(unsafe_code)]

//! `api.hooks` capability v2: multi-owner native seam hooks with pre/post/override callbacks,
//! per-thread GetReturn/GetArg/SetArg/Next/Block helpers, GetFunction handles and SuperBLT-style
//! aliases, while preserving v1 data-slot read/write/ensure behavior.

use std::collections::BTreeMap;
use std::str::FromStr;
use std::sync::{Arc, Weak};

use mlua::{Function, Lua, MultiValue, Table, Value};
use parking_lot::Mutex;

use crate::hooks::targets::{
    ArgAccess, TargetDescriptor, resolve_target_name, resolve_target_or_seam,
};
use crate::hooks::types::{
    EngineSeam, HookDescriptor, HookId, HookKind, HookOwner, HookRecord, OwnerOrigin,
};

use super::EngineOwner;
use super::hook_luau::{
    LIVE_SELF_TOKEN_KEY, active_frame, hook_record_table, lua_to_native, make_live_callback,
    native_to_lua, parse_registration, resolve_arg_index, runtime_error, target_table,
};

/// Where a capability's hook operations land.
#[derive(Clone)]
pub(super) enum HookHost {
    /// Live capability. Hook operations consult the reload-draft slot on every call, so a
    /// generation built while a draft was open is not frozen forever once the draft closes.
    Live {
        draft: super::ReloadDraftSlot,
        lua: Weak<Mutex<Lua>>,
    },
    /// Staging candidate. Operations validate against a private registry and never touch the
    /// process, so script validation cannot install, remove, or observe a live hook.
    Staging,
}

impl HookHost {
    /// Whether a reload draft is open right now.
    pub(super) fn frozen(&self) -> bool {
        match self {
            Self::Live { draft, .. } => draft.lock().is_some(),
            Self::Staging => false,
        }
    }

    /// Borrow the owning Lua VM handle on live hosts.
    fn lua_weak(&self) -> Option<&Weak<Mutex<Lua>>> {
        match self {
            Self::Live { lua, .. } => Some(lua),
            Self::Staging => None,
        }
    }
}

/// Refuse hook mutations while a reload draft is open.
fn ensure_not_frozen(host: &HookHost) -> mlua::Result<()> {
    if host.frozen() {
        return Err(runtime_error(
            "engine hooks are frozen during a reload draft",
        ));
    }
    Ok(())
}

/// Refuse live region target operations until the loader bootstrap batch is ready.
fn ensure_bootstrap_for_target(host: &HookHost, target: &TargetDescriptor) -> mlua::Result<()> {
    if host.lua_weak().is_some()
        && matches!(target.seam, EngineSeam::Region(_))
        && !crate::hooks::bootstrap_ready()
    {
        return Err(runtime_error(
            "region-engine bootstrap batch is not ready; region hooks are disabled",
        ));
    }
    Ok(())
}

/// Map a script capability owner to its registry owner key and origin.
fn hook_owner_for(owner: &EngineOwner) -> mlua::Result<HookOwner> {
    match owner {
        EngineOwner::Base => {
            return Err(runtime_error(
                "api.hooks is only exposed to mod capabilities; the Base capability has no hook registration",
            ));
        }
        EngineOwner::Mod(mod_id, generation) => {
            HookOwner::with_origin(mod_id.clone(), *generation, OwnerOrigin::Script)
        }
    }
    .map_err(runtime_error)
}

/// Select the private staging registry or the process-wide live registry.
fn registry_for(private: &Option<Arc<crate::hooks::HookRegistry>>) -> &crate::hooks::HookRegistry {
    match private {
        Some(registry) => registry.as_ref(),
        None => crate::hooks::global_hook_registry(),
    }
}

#[allow(clippy::too_many_arguments)]
/// Validate one registration request, bind a live callback when possible, and install it.
fn install_hook(
    lua: &Lua,
    host: &HookHost,
    owner: &HookOwner,
    private: &Option<Arc<crate::hooks::HookRegistry>>,
    live_lua: &Option<Weak<Mutex<Lua>>>,
    staging_data: &Option<Arc<Mutex<BTreeMap<u64, f64>>>>,
    kind: HookKind,
    target_name: &str,
    key: String,
    priority: i32,
    handler: Option<Function>,
    require_handler: bool,
) -> mlua::Result<Table> {
    ensure_not_frozen(host)?;
    let target = resolve_target_or_seam(target_name).map_err(runtime_error)?;
    ensure_bootstrap_for_target(host, target)?;
    if require_handler && handler.is_none() && target.is_callable() && kind != HookKind::Data {
        return Err(runtime_error(format!(
            "{kind} hook on target '{}' requires a callback function",
            target.id
        )));
    }
    let callback = if kind == HookKind::Data {
        None
    } else {
        make_live_callback(lua, live_lua, handler)?
    };
    let descriptor = HookDescriptor {
        seam: target.seam,
        kind,
        owner: owner.clone(),
        key: Some(key),
        priority,
        callback,
    };
    let record = registry_for(private)
        .install(descriptor)
        .map_err(runtime_error)?;
    if let Some(data_map) = staging_data
        && kind == HookKind::Data
    {
        data_map.lock().insert(record.id.as_u64(), 0.0);
    }
    hook_record_table(lua, &record)
}

/// Look up hook id and verify that the capability owner owns it.
fn lookup_owned(
    registry: &crate::hooks::HookRegistry,
    id: u64,
    owner: &HookOwner,
) -> mlua::Result<HookRecord> {
    let hook_id = HookId::from_raw(id);
    let record = registry.get(hook_id).ok_or_else(|| {
        runtime_error(crate::hooks::HookError::UnknownHook { id: hook_id }.to_string())
    })?;
    if &record.owner != owner {
        return Err(runtime_error(
            crate::hooks::HookError::ForeignHook {
                id: hook_id,
                actual: record.owner,
                requested: owner.clone(),
            }
            .to_string(),
        ));
    }
    Ok(record)
}

/// Build the `api.hooks` capability v2.
pub(super) fn build_hooks_api(
    lua: &Lua,
    owner: EngineOwner,
    host: HookHost,
) -> mlua::Result<Table> {
    let hooks = lua.create_table()?;
    let hook_owner = hook_owner_for(&owner)?;
    let private: Option<Arc<crate::hooks::HookRegistry>> = match host {
        HookHost::Staging => Some(Arc::new(crate::hooks::HookRegistry::without_installer())),
        HookHost::Live { .. } => None,
    };
    let live_lua = host.lua_weak().cloned();
    let staging_data: Option<Arc<Mutex<BTreeMap<u64, f64>>>> = match host {
        HookHost::Staging => Some(Arc::new(Mutex::new(BTreeMap::new()))),
        HookHost::Live { .. } => None,
    };
    hooks.set("version", 2)?;

    // --- registration ----------------------------------------------------------------
    let install_host = host.clone();
    let install_owner = hook_owner.clone();
    let install_private = private.clone();
    let install_live = live_lua.clone();
    let install_data = staging_data.clone();
    hooks.set(
        "install",
        lua.create_function(move |lua, spec: Table| {
            ensure_not_frozen(&install_host)?;
            let name = spec
                .get::<Option<String>>("seam")?
                .or(spec.get::<Option<String>>("target")?)
                .ok_or_else(|| runtime_error("install spec requires 'seam' or 'target'"))?;
            let kind_name: String = spec.get("kind")?;
            let kind = HookKind::from_str(&kind_name)
                .map_err(|_| runtime_error(format!("unknown hook kind '{kind_name}'")))?;
            let handler: Option<Function> = spec.get("handler")?;
            let key: Option<String> = spec.get("key")?;
            let priority: i32 = spec.get::<Option<i32>>("priority")?.unwrap_or(0);
            let target = resolve_target_or_seam(&name).map_err(runtime_error)?;
            if kind == HookKind::Override && target.allow_block && handler.is_none() {
                return Err(runtime_error(format!(
                    "override hook on target '{}' requires a 'handler' function",
                    target.id
                )));
            }
            let require_handler = false;
            let key = key.unwrap_or_else(|| kind.default_key().to_owned());
            // v1 legacy form: pre/post may be declaration-only (no handler), override needs one.
            install_hook(
                lua,
                &install_host,
                &install_owner,
                &install_private,
                &install_live,
                &install_data,
                kind,
                target.id.as_str(),
                key,
                priority,
                handler,
                require_handler,
            )
        })?,
    )?;

    for (name, kind, default_key) in [
        ("pre", HookKind::Pre, "pre"),
        ("post", HookKind::Post, "post"),
        ("override", HookKind::Override, "override"),
    ] {
        let host = host.clone();
        let owner = hook_owner.clone();
        let private = private.clone();
        let live = live_lua.clone();
        let data = staging_data.clone();
        let function = lua.create_function(move |lua, args: MultiValue| {
            let (target, key, func, priority) = parse_registration(args, default_key)?;
            let Some(func) = func else {
                return Err(runtime_error(format!(
                    "{name} hook requires a callback function"
                )));
            };
            install_hook(
                lua,
                &host,
                &owner,
                &private,
                &live,
                &data,
                kind,
                &target,
                key,
                priority,
                Some(func),
                true,
            )
        })?;
        hooks.set(name, function.clone())?;
        match name {
            "pre" => hooks.set("PreHook", function)?,
            "post" => hooks.set("PostHook", function)?,
            _ => hooks.set("OverrideFunction", function)?,
        }
    }

    // --- lifecycle/list ----------------------------------------------------------------
    let remove_host = host.clone();
    let remove_owner = hook_owner.clone();
    let remove_private = private.clone();
    let remove_data = staging_data.clone();
    hooks.set(
        "remove",
        lua.create_function(move |_, id: u64| {
            ensure_not_frozen(&remove_host)?;
            let registry = registry_for(&remove_private);
            registry
                .uninstall(HookId::from_raw(id), &remove_owner)
                .map_err(runtime_error)?;
            if let Some(data_map) = &remove_data {
                data_map.lock().remove(&id);
            }
            Ok(())
        })?,
    )?;

    let list_private = private.clone();
    hooks.set(
        "list",
        lua.create_function(move |lua, target: Option<String>| {
            let registry = registry_for(&list_private);
            let out = lua.create_table()?;
            let records = match target {
                None => registry.list(),
                Some(name) => {
                    let target = resolve_target_or_seam(&name).map_err(runtime_error)?;
                    registry.hooks_for_target(target.id)
                }
            };
            for (index, record) in records.iter().enumerate() {
                out.set(index + 1, hook_record_table(lua, record)?)?;
            }
            out.set_readonly(true);
            Ok(out)
        })?,
    )?;

    let inspect_private = private.clone();
    hooks.set(
        "inspect",
        lua.create_function(move |lua, name: String| {
            let target = resolve_target_or_seam(&name).map_err(runtime_error)?;
            let inspection = registry_for(&inspect_private).inspect_target(target.id);
            let out = lua.create_table()?;
            out.set("target", target.id.as_str())?;
            out.set("winner", inspection.winner.map(HookId::as_u64))?;
            let list = |records: &[HookRecord]| -> mlua::Result<Table> {
                let table = lua.create_table()?;
                for (index, record) in records.iter().enumerate() {
                    table.set(index + 1, hook_record_table(lua, record)?)?;
                }
                table.set_readonly(true);
                Ok(table)
            };
            out.set("pre", list(&inspection.pre)?)?;
            out.set("post", list(&inspection.post)?)?;
            out.set("overrides", list(&inspection.overrides)?)?;
            out.set("data", list(&inspection.data)?)?;
            out.set(
                "base",
                inspection
                    .base
                    .as_ref()
                    .map(|record| hook_record_table(lua, record))
                    .transpose()?,
            )?;
            out.set_readonly(true);
            Ok(out)
        })?,
    )?;

    let targets_private = private.clone();
    hooks.set(
        "targets",
        lua.create_function(move |lua, ()| {
            let _ = &targets_private;
            let out = lua.create_table()?;
            for (index, target) in crate::hooks::hookable_target_ids().into_iter().enumerate() {
                out.set(index + 1, target.as_str())?;
            }
            out.set_readonly(true);
            Ok(out)
        })?,
    )?;
    hooks.set(
        "describe",
        lua.create_function(move |lua, name: String| {
            let target = resolve_target_or_seam(&name).map_err(runtime_error)?;
            target_table(lua, target)
        })?,
    )?;

    let ready_host = host.clone();
    hooks.set(
        "isReady",
        lua.create_function(move |_, name: String| {
            let target = resolve_target_name(&name);
            if matches!(ready_host, HookHost::Staging) {
                if target.is_none() && EngineSeam::from_str(&name).is_err() {
                    return Err(runtime_error(format!("unknown seam '{name}'")));
                }
                return Ok(true);
            }
            if let Some(target) = target {
                return Ok(crate::hooks::slot_hooks::is_seam_ready(target.seam));
            }
            let seam = EngineSeam::from_str(&name)
                .map_err(|_| runtime_error(format!("unknown seam '{name}'")))?;
            Ok(crate::hooks::slot_hooks::is_seam_ready(seam))
        })?,
    )?;

    // --- v1 pointer/data compatibility --------------------------------------------------
    let read_owner = hook_owner.clone();
    let read_private = private.clone();
    let read_data = staging_data.clone();
    hooks.set(
        "read",
        lua.create_function(move |_, id: u64| {
            let registry = registry_for(&read_private);
            let record = lookup_owned(registry, id, &read_owner)?;
            if record.kind != HookKind::Data {
                return Err(runtime_error(format!("hook #{id} is not a data slot")));
            }
            if let Some(data_map) = &read_data {
                return Ok(data_map.lock().get(&id).copied().unwrap_or(0.0));
            }
            crate::hooks::slot_hooks::read_f64_slot(record.seam).map_err(runtime_error)
        })?,
    )?;

    let write_host = host.clone();
    let write_owner = hook_owner.clone();
    let write_private = private.clone();
    let write_data = staging_data.clone();
    hooks.set(
        "write",
        lua.create_function(move |_, (id, value): (u64, f64)| {
            ensure_not_frozen(&write_host)?;
            if !value.is_finite() {
                return Err(runtime_error("DataSlot write value must be finite"));
            }
            let registry = registry_for(&write_private);
            let record = lookup_owned(registry, id, &write_owner)?;
            if record.kind != HookKind::Data {
                return Err(runtime_error(format!("hook #{id} is not a data slot")));
            }
            if let Some(data_map) = &write_data {
                data_map.lock().insert(id, value);
                return Ok(());
            }
            crate::hooks::slot_hooks::write_f64_slot(record.seam, value).map_err(runtime_error)
        })?,
    )?;

    let ensure_host = host.clone();
    let ensure_owner = hook_owner.clone();
    let ensure_private = private.clone();
    hooks.set(
        "ensure",
        lua.create_function(move |_, id: u64| {
            ensure_not_frozen(&ensure_host)?;
            let registry = registry_for(&ensure_private);
            let record = lookup_owned(registry, id, &ensure_owner)?;
            let Some(target) = crate::hooks::target_for_seam(record.seam) else {
                return Err(runtime_error(format!(
                    "seam '{}' is not a live PointerSlot target",
                    record.seam
                )));
            };
            if target.install_kind != crate::hooks::InstallKind::PointerSlot {
                return Err(runtime_error(format!(
                    "target '{}' is not a live PointerSlot",
                    target.id
                )));
            }
            if ensure_host.lua_weak().is_none() {
                return Ok(false);
            }
            crate::hooks::slot_hooks::ensure_pointer_slot(record.seam).map_err(runtime_error)
        })?,
    )?;

    // --- callback-side per-thread helpers -----------------------------------------------
    hooks.set(
        "getReturn",
        lua.create_function(move |lua, ()| {
            let handle = active_frame()?;
            match handle.get_return() {
                Some(value) => native_to_lua(lua, value),
                None => Ok(Value::Nil),
            }
        })?,
    )?;
    hooks.set(
        "setReturn",
        lua.create_function(move |_, value: Value| {
            let handle = active_frame()?;
            let expected = handle
                .target()
                .return_type()
                .ok_or_else(|| runtime_error("target has no return value"))?;
            let native = lua_to_native(&value, expected).map_err(runtime_error)?;
            handle.set_return(native).map_err(runtime_error)
        })?,
    )?;
    hooks.set(
        "getArg",
        lua.create_function(move |lua, key: Value| {
            let handle = active_frame()?;
            let index = resolve_arg_index(&handle, key)?;
            let value = handle.get_arg(index).map_err(runtime_error)?;
            native_to_lua(lua, value)
        })?,
    )?;
    hooks.set(
        "setArg",
        lua.create_function(move |_, (key, value): (Value, Value)| {
            let handle = active_frame()?;
            let index = resolve_arg_index(&handle, key)?;
            let Some(arg) = handle.target().signature.args.get(index) else {
                return Err(runtime_error("hook argument index is out of range"));
            };
            if arg.access != ArgAccess::ReadWrite {
                return Err(runtime_error(format!(
                    "hook argument '{}' is read-only",
                    arg.name
                )));
            }
            let native = lua_to_native(&value, arg.ty).map_err(runtime_error)?;
            handle.set_arg(index, native).map_err(runtime_error)
        })?,
    )?;
    hooks.set(
        "block",
        lua.create_function(move |_, fallback: Option<Value>| {
            let handle = active_frame()?;
            if let Some(value) = fallback {
                let expected = handle
                    .target()
                    .return_type()
                    .ok_or_else(|| runtime_error("target has no return value"))?;
                let native = lua_to_native(&value, expected).map_err(runtime_error)?;
                handle.set_return(native).map_err(runtime_error)?;
            }
            handle.block().map_err(runtime_error)
        })?,
    )?;
    hooks.set(
        "next",
        lua.create_function(move |lua, ()| {
            let handle = active_frame()?;
            match handle.next().map_err(runtime_error)? {
                Some(value) => native_to_lua(lua, value),
                None => Ok(Value::Nil),
            }
        })?,
    )?;

    let get_function_private = private.clone();
    let get_function_owner = hook_owner.clone();
    let get_function = lua.create_function(move |lua, name: String| {
        let target = resolve_target_or_seam(&name).map_err(runtime_error)?;
        if !target.is_callable() {
            return Err(runtime_error(format!(
                "target '{}' has no callable body",
                target.id
            )));
        }
        let registry = registry_for(&get_function_private);
        let handle = registry
            .get_function(target.id, &get_function_owner)
            .map_err(runtime_error)?;
        let private = get_function_private.clone();
        lua.create_function(move |lua, args: MultiValue| {
            let values: Vec<Value> = args.into_iter().collect();
            let mut cursor = 0usize;
            let this = if target.signature.has_implicit_this {
                let Some(Value::Table(self_table)) = values.first() else {
                    return Err(runtime_error(format!(
                        "target '{}' requires a live self handle from an active callback as its first argument",
                        target.id
                    )));
                };
                let token = self_table
                    .get::<String>(LIVE_SELF_TOKEN_KEY)
                    .map_err(|_| {
                        runtime_error(
                            "self argument is not a live hook self handle from an active callback",
                        )
                    })?
                    .parse::<u64>()
                    .map_err(|_| runtime_error("self handle token is malformed"))?;
                cursor = 1;
                crate::hooks::chain::resolve_live_self(token, target.id).map_err(runtime_error)?
            } else {
                0
            };
            let expected = target.signature.args.len();
            let provided = values.len().saturating_sub(cursor);
            if provided != expected {
                return Err(runtime_error(format!(
                    "target '{}' expects {expected} argument(s), got {provided}",
                    target.id
                )));
            }
            let mut native_args = Vec::with_capacity(expected);
            for (offset, spec) in target.signature.args.iter().enumerate() {
                let value = &values[cursor + offset];
                if spec.ty == crate::hooks::value::ValueType::Ptr {
                    return Err(runtime_error(format!(
                        "argument '{}' of '{}' is an opaque native pointer and cannot be passed to GetFunction from script",
                        spec.name, target.id
                    )));
                }
                native_args.push(lua_to_native(value, spec.ty).map_err(runtime_error)?);
            }
            let frame =
                crate::hooks::HookFrame::new(target, this, native_args).map_err(runtime_error)?;
            let registry = registry_for(&private);
            let outcome = registry.invoke_function(&handle, frame);
            if let Some(fault) = outcome.fatal {
                return Err(runtime_error(format!(
                    "GetFunction invocation failed: {fault}"
                )));
            }
            match outcome.frame.get_return() {
                Some(value) => native_to_lua(lua, value),
                None => Ok(Value::Nil),
            }
        })
    })?;
    hooks.set("getFunction", get_function.clone())?;
    hooks.set("GetFunction", get_function)?;
    hooks.set(
        "GetReturn",
        hooks
            .get::<Function>("getReturn")
            .map_err(|error| runtime_error(format!("missing hook helper getReturn: {error}")))?,
    )?;
    for (canonical, alias) in [
        ("getArg", "GetArg"),
        ("setArg", "SetArg"),
        ("next", "Next"),
        ("block", "Block"),
    ] {
        let function = hooks
            .get::<Function>(canonical)
            .map_err(|error| runtime_error(format!("missing hook helper {canonical}: {error}")))?;
        hooks.set(alias, function)?;
    }

    hooks.set_readonly(true);
    Ok(hooks)
}
#[cfg(test)]
#[path = "hook_bindings_tests.rs"]
mod tests;
