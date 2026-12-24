#![forbid(unsafe_code)]

//! Agentic-first host MCP tools registered in [`HostToolRegistry`] under the reserved
//! `simoder.renderer` owner.
//!
//! Registration adds `simoder.renderer.{status,packs,programs,errors,validate,select,reload,refresh}`
//! to the release semantic `list_mod_tools`/`invoke_mod_tool` surface, so the installed MCP DevTool
//! lists and invokes them without any DevTools-MCP repository change. Every tool requires only the
//! always-granted `session.read` grant: MCP installation/session consent covers access, and there
//! is no per-tool consent or `session.mutate` gate for renderer pack management.

use std::sync::{Arc, Once};

use serde_json::{Value, json};
use simoder_core::LogLevel;
use simoder_mods::{HostToolRegistry, ModToolAnnotations, ModToolDescriptor, ModToolHandler};

use super::emit_bridge_log;
use super::runtime;

const OWNER: &str = "simoder.renderer";
const GENERATION: u64 = 1;
const READ_GRANT: &str = "session.read";

static REGISTERED: Once = Once::new();

/// Register the renderer host tools once for this process.
pub(crate) fn register_host_tools() {
    REGISTERED.call_once(|| {
        let result =
            crate::proxy_ffi::global_simoder_runtime().with_tool_registry_mut(register_into);
        if let Err(error) = result {
            emit_bridge_log(
                LogLevel::Warning,
                &format!("BRIDGE tool-registration-failed error={error}"),
            );
        }
    });
}

/// Register all renderer tools into one host registry (used in production and tests).
pub(crate) fn register_into(registry: &mut HostToolRegistry) -> Result<(), String> {
    let entries = tool_descriptors();
    for (descriptor, handler) in entries {
        registry
            .register_tool(descriptor, handler)
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// Build the descriptor/handler pairs for every renderer host tool.
fn tool_descriptors() -> Vec<(ModToolDescriptor, ModToolHandler)> {
    let no_args = json!({ "type": "object", "properties": {}, "additionalProperties": false });
    let read_only = |name: &str, description: &str, schema: Value| {
        descriptor(
            name,
            description,
            schema,
            ModToolAnnotations::read_only(true),
        )
    };
    let mut tools: Vec<(ModToolDescriptor, ModToolHandler)> = Vec::new();

    let status = read_only(
        "simoder.renderer.status",
        "Return renderer bridge status: active pack/owner/generation, counters, pack and program counts, handles and last error.",
        no_args.clone(),
    );
    tools.push((status, Arc::new(|_args: &Value| Ok(runtime::status_json()))));

    let packs = read_only(
        "simoder.renderer.packs",
        "List discovered standalone and mod-owned shader packs with loaded/rejected status and ownership.",
        no_args.clone(),
    );
    tools.push((packs, Arc::new(|_args: &Value| Ok(runtime::packs_json()))));

    let programs = read_only(
        "simoder.renderer.programs",
        "List observed SM3 programs from the run catalogue (SHA-256, stage, bytes, input/baseline ids, markers, roles, override state). Use the returned sha256/stage/bytes to author pack targets.",
        json!({
            "type": "object",
            "properties": {
                "offset": { "type": "integer", "minimum": 0 },
                "limit": { "type": "integer", "minimum": 1, "maximum": 256 }
            },
            "additionalProperties": false
        }),
    );
    tools.push((
        programs,
        Arc::new(|args: &Value| {
            let offset = arg_u64(args, "offset").unwrap_or(0) as usize;
            let limit = arg_u64(args, "limit").unwrap_or(50) as usize;
            Ok(runtime::programs_json(offset, limit))
        }),
    ));

    let errors = read_only(
        "simoder.renderer.errors",
        "Return the bounded recent renderer-bridge error ring (pack rejections, compile failures, create fallbacks).",
        no_args.clone(),
    );
    tools.push((errors, Arc::new(|_args: &Value| Ok(runtime::errors_json()))));

    let validate = descriptor(
        "simoder.renderer.validate",
        "Re-read and validate one discovered pack (strict manifest, paths, digests, HLSL compile/cache) without activating it. Writes shader-cache entries and records failures in the error ring, so it is annotated mutating (idempotent, non-destructive). Returns compiled target summaries or a concrete error.",
        json!({
            "type": "object",
            "properties": { "packId": { "type": "string" } },
            "required": ["packId"],
            "additionalProperties": false
        }),
        ModToolAnnotations::mutating(true, false),
    );
    tools.push((
        validate,
        Arc::new(|args: &Value| {
            let pack_id = arg_string(args, "packId")
                .ok_or_else(|| "validate requires a string 'packId' argument".to_string())?;
            runtime::validate_pack(pack_id)
        }),
    ));

    let select = descriptor(
        "simoder.renderer.select",
        "Select the active shader pack by id (or null/absent to clear back to retail). Compiles/caches the pack off the render thread and activates it for new shader creations; an invalid pack keeps the previous selection.",
        json!({
            "type": "object",
            "properties": { "packId": { "type": ["string", "null"] } },
            "additionalProperties": false
        }),
        ModToolAnnotations::mutating(false, false),
    );
    tools.push((
        select,
        Arc::new(|args: &Value| {
            let pack_id = match args.get("packId") {
                None | Some(Value::Null) => None,
                Some(Value::String(id)) => Some(id.as_str()),
                Some(_) => return Err("select 'packId' must be a string or null".into()),
            };
            runtime::select_pack(None, pack_id)
        }),
    ));

    let reload = descriptor(
        "simoder.renderer.reload",
        "Re-read and recompile the active shader pack from disk (cache reused by content fingerprint); keeps the previous selection on failure.",
        no_args.clone(),
        ModToolAnnotations::mutating(true, false),
    );
    tools.push((
        reload,
        Arc::new(|_args: &Value| runtime::reload_active(None)),
    ));

    let refresh = descriptor(
        "simoder.renderer.refresh",
        "Rediscover shader packs, invalidate the active pack's compile cache and recompile it from source; keeps the previous selection on failure. Phase A/B has no mount-lane remount.",
        no_args,
        ModToolAnnotations::mutating(false, false),
    );
    tools.push((
        refresh,
        Arc::new(|_args: &Value| runtime::refresh_packs(None)),
    ));

    tools
}

/// Build one namespaced tool descriptor with the shared read grant.
fn descriptor(
    name: &str,
    description: &str,
    input_schema: Value,
    annotations: ModToolAnnotations,
) -> ModToolDescriptor {
    ModToolDescriptor {
        owner_mod_id: OWNER.to_string(),
        owner_generation: GENERATION,
        name: name.to_string(),
        description: description.to_string(),
        input_schema,
        output_schema: None,
        required_grants: vec![READ_GRANT.to_string()],
        annotations,
    }
}

/// Read one optional non-negative integer argument.
fn arg_u64(args: &Value, name: &str) -> Option<u64> {
    args.get(name).and_then(Value::as_u64)
}

/// Read one optional string argument.
fn arg_string<'a>(args: &'a Value, name: &str) -> Option<&'a str> {
    args.get(name).and_then(Value::as_str)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_are_registered_with_the_read_grant_only() {
        let mut registry = HostToolRegistry::new();
        register_into(&mut registry).expect("register renderer tools");
        let tools = registry.list_tools();
        let names: Vec<&str> = tools.iter().map(|tool| tool.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "simoder.renderer.errors",
                "simoder.renderer.packs",
                "simoder.renderer.programs",
                "simoder.renderer.refresh",
                "simoder.renderer.reload",
                "simoder.renderer.select",
                "simoder.renderer.status",
                "simoder.renderer.validate",
            ]
        );
        for tool in &tools {
            assert_eq!(tool.owner_mod_id, "simoder.renderer");
            assert_eq!(tool.required_grants, vec!["session.read".to_string()]);
            assert!(
                !tool
                    .required_grants
                    .iter()
                    .any(|grant| grant == "session.mutate")
            );
        }
        let select = tools
            .iter()
            .find(|tool| tool.name.ends_with(".select"))
            .unwrap();
        assert!(!select.annotations.read_only_hint);
        let status = tools
            .iter()
            .find(|tool| tool.name.ends_with(".status"))
            .unwrap();
        assert!(status.annotations.read_only_hint);
        // External tools are listed/invoked only when the session holds their required grants.
        let grants = ["session.read".to_string()].into_iter().collect();
        assert!(
            registry
                .resolve_tool_handler("simoder.renderer.select", &grants)
                .is_ok()
        );
        let empty = std::collections::BTreeSet::new();
        assert!(
            registry
                .resolve_tool_handler("simoder.renderer.select", &empty)
                .is_err()
        );
    }
}
