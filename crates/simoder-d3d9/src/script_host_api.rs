//! Host adapters exposing the owner-bound renderer bridge and generic UI actions to standalone
//! Luau/JavaScript/TypeScript VMs and native modules.
//!
//! Base-hosted Luau mods receive the same capabilities through the host-built api table in
//! base_bridge; this module is the equivalent narrow backend for the simoder-scripting VMs, and
//! its renderer request function is shared with the native-module renderer table. Every operation
//! is owner-bound and fail-closed: renderer requests re-check the live renderer.shader capability
//! and pass the mod id as the renderer owner; UI action requests use a generation-scoped owner key
//! so a staged or retired generation cannot affect a newer one.

#![allow(dead_code)]

use serde_json::Value;

use simoder_scripting::{
    ModIdentity, RendererHost, ScriptError, UiActionsHost, valid_ui_action_id,
};

use crate::proxy_ffi::global_simoder_runtime;
use crate::renderer_bridge::limits::limits as renderer_limits;
use crate::renderer_bridge::runtime;

/// Default renderer catalogue page size, matching Base-hosted api.renderer.programs().
const DEFAULT_PROGRAMS_LIMIT: usize = 50;

/// Owner key for standalone/native UI action requests, unique per owner generation.
pub(crate) fn ui_action_owner_key(identity: &ModIdentity) -> String {
    format!("{}#{}", identity.mod_id, identity.generation.get())
}

/// Read one optional non-negative integer from a renderer request object.
fn optional_u64(args: &Value, field: &str) -> Result<Option<u64>, String> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => number
            .as_u64()
            .map(Some)
            .ok_or_else(|| format!("renderer.programs: '{field}' must be a non-negative integer")),
        _ => Err(format!(
            "renderer.programs: '{field}' must be a non-negative integer"
        )),
    }
}

/// Execute one owner-bound renderer request shared by standalone scripts and native modules.
///
/// The caller has already validated the owner; this function re-checks the live
/// renderer.shader capability and performs the owner-bound bridge operation.
pub(crate) fn renderer_request(mod_id: &str, method: &str, args: &Value) -> Result<Value, String> {
    if !runtime::mod_has_renderer_capability(mod_id) {
        return Err(format!(
            "mod '{}' does not declare the 'renderer.shader' capability in its manifest",
            mod_id
        ));
    }
    let owner = Some(mod_id);
    match method {
        "status" => Ok(runtime::status_json()),
        "packs" => Ok(runtime::packs_json()),
        "errors" => Ok(runtime::errors_json()),
        "programs" => {
            let offset = optional_u64(args, "offset")?.unwrap_or(0);
            let limit = optional_u64(args, "limit")?.unwrap_or(DEFAULT_PROGRAMS_LIMIT as u64);
            let max_limit = renderer_limits().max_catalogue_page as u64;
            if limit == 0 || limit > max_limit {
                return Err(format!(
                    "renderer.programs: 'limit' must be between 1 and {max_limit}"
                ));
            }
            let offset = usize::try_from(offset)
                .map_err(|_| "renderer.programs: 'offset' is too large".to_string())?;
            Ok(runtime::programs_json(offset, limit as usize))
        }
        "inspect" => {
            let pack_id = args
                .get("packId")
                .and_then(Value::as_str)
                .ok_or_else(|| "renderer.inspect requires a pack id string".to_string())?;
            runtime::inspect_pack(owner, pack_id)
        }
        "select" => {
            let pack_id = match args.get("packId") {
                None | Some(Value::Null) => None,
                Some(Value::String(text)) => Some(text.as_str()),
                _ => return Err("renderer.select expects a pack id string or null".into()),
            };
            runtime::select_pack(owner, pack_id)
        }
        "reload" => runtime::reload_active(owner),
        "refresh" => runtime::refresh_packs(owner),
        _ => Err(format!("unsupported renderer API method '{method}'")),
    }
}

/// Host adapter for standalone api.renderer.
pub(crate) struct ScriptRendererHost;

impl RendererHost for ScriptRendererHost {
    fn has_renderer_capability(&self, mod_id: &str) -> bool {
        runtime::mod_has_renderer_capability(mod_id)
    }

    fn renderer_request(
        &self,
        identity: &ModIdentity,
        method: &str,
        args: &Value,
    ) -> Result<Value, String> {
        renderer_request(&identity.mod_id, method, args)
    }
}

/// Host adapter for standalone api.uiActions.
pub(crate) struct ScriptUiActionsHost;

impl UiActionsHost for ScriptUiActionsHost {
    fn set_ui_action(
        &self,
        identity: &ModIdentity,
        action_id: &str,
        enabled: bool,
    ) -> Result<(), ScriptError> {
        if !valid_ui_action_id(action_id) {
            return Err(ScriptError::InvalidConfig(format!(
                "invalid UI action id '{action_id}'"
            )));
        }
        global_simoder_runtime().set_mod_ui_action(
            &ui_action_owner_key(identity),
            action_id,
            enabled,
        );
        Ok(())
    }

    fn get_ui_action(&self, action_id: &str) -> bool {
        global_simoder_runtime()
            .ui_actions()
            .get(action_id)
            .copied()
            .unwrap_or(false)
    }

    fn revoke_ui_actions(&self, identity: &ModIdentity) {
        global_simoder_runtime().revoke_mod_ui_actions(&ui_action_owner_key(identity));
    }
}
