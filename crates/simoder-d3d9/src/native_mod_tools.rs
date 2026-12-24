#![allow(unsafe_code)]

//! Additive native mod tool-registration table (`SdToolApiV2`) and `HostToolRegistry` bridge.
//!
//! A trusted, admitted native module registers MCP tool descriptors and a callback through
//! `SdToolApiV2::register_tool`. The host validates the strict descriptor, fills the owner identity
//! from its own registry, registers into [`HostToolRegistry`] under `(mod_id, generation)`, and
//! revokes that generation on quiesce/drain/shutdown. Tool callbacks run on the MCP caller thread;
//! an in-flight counter makes `DrainV2` return `SdResult::Busy` until they finish.
//!
//! `owner` is a trusted module identifier, not an authenticated capability: the host validates only
//! that it names an admitted, non-quiescing owner and cannot bind it to the table delivery. Each
//! module must pass its own handle; native modules are already unsandboxed under native SHA trust.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::c_void;
use std::mem::{offset_of, size_of};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use parking_lot::Mutex;
use serde::Deserialize;
use serde_json::{Value, json};
use simoder_core::{LogLevel, LogSourceType};
use simoder_mods::{
    ModToolAnnotations, ModToolDescriptor, ModToolHandler, SdHandle, SdHeader, SdResult,
};

use crate::native_host_ext::{emit_log, owner_identity, owner_is_admitted_and_accepting};

/// Schema version of [`SdToolApiV2Raw`] (`1`).
pub(crate) const SD_TOOL_API_V2_VERSION: u32 = 1;
/// Maximum size of one strict tool descriptor JSON document.
pub(crate) const MAX_TOOL_DESCRIPTOR_BYTES: usize = 64 * 1024;
// Tools per mod are not count-capped: each descriptor/schema/response already has an explicit
// byte budget, and the host tool registry grows dynamically. Admission/quiesce of the owning
// mod remains the lifecycle bound.
/// Maximum short tool name length.
const MAX_TOOL_NAME_BYTES: usize = 64;
/// Maximum description length.
const MAX_TOOL_DESCRIPTION_BYTES: usize = 4096;
/// Maximum serialized size of one JSON schema.
const MAX_TOOL_SCHEMA_BYTES: usize = 16 * 1024;
/// Maximum required-grant entries.
const MAX_REQUIRED_GRANTS: usize = 16;
/// Maximum length of one grant token.
const MAX_GRANT_BYTES: usize = 128;
/// Maximum UTF-8 JSON arguments handed to one tool callback.
const MAX_TOOL_ARGS_BYTES: usize = 128 * 1024;
/// Maximum UTF-8 JSON response accepted from one tool callback (MCP host buffer size).
const MAX_TOOL_RESPONSE_BYTES: usize = 256 * 1024;

/// Native tool callback (`SdModToolCallback` in `Native/host_ext.h`).
type SdModToolCallback = unsafe extern "C" fn(
    user: *mut c_void,
    args_ptr: *const u8,
    args_len: usize,
    out_buf: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
) -> u32;

/// Native tool registration callback (`SdRegisterModToolFn`).
type SdRegisterModToolFn = unsafe extern "C" fn(
    owner: SdHandle,
    descriptor_ptr: *const u8,
    descriptor_len: usize,
    handler: Option<SdModToolCallback>,
    user: *mut c_void,
    out_tool: *mut SdHandle,
) -> u32;

/// Additive tool-registration table delivered to `SimoderModule_SetToolApiV2`.
#[repr(C, packed(4))]
#[derive(Clone, Copy)]
pub(crate) struct SdToolApiV2Raw {
    /// Negotiation header (`size`, `version = 1`).
    pub(crate) header: SdHeader,
    /// Host-issued owner of this module generation.
    pub(crate) owner: SdHandle,
    /// Owner-checked tool-registration callback.
    pub(crate) register_tool: Option<SdRegisterModToolFn>,
}

const _: () = {
    assert!(offset_of!(SdToolApiV2Raw, owner) == 8);
    assert!(offset_of!(SdToolApiV2Raw, register_tool) == 16);
};

#[cfg(target_pointer_width = "32")]
const _: () = assert!(size_of::<SdToolApiV2Raw>() == 20);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(size_of::<SdToolApiV2Raw>() == 24);

/// Construct the additive tool-registration table for `owner`.
pub(crate) fn build_tool_api_v2(owner: SdHandle) -> SdToolApiV2Raw {
    SdToolApiV2Raw {
        header: SdHeader {
            size: size_of::<SdToolApiV2Raw>() as u32,
            version: SD_TOOL_API_V2_VERSION,
        },
        owner,
        register_tool: Some(host_register_tool),
    }
}

/// Strict annotations DTO (all four booleans required; unknown fields rejected).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct NativeToolAnnotations {
    destructive_hint: bool,
    idempotent_hint: bool,
    open_world_hint: bool,
    read_only_hint: bool,
}

/// Strict tool declaration DTO carried in `register_tool`'s descriptor bytes.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct NativeToolDeclaration {
    name: String,
    description: String,
    input_schema: Value,
    #[serde(default)]
    output_schema: Option<Value>,
    #[serde(default)]
    required_grants: Vec<String>,
    annotations: NativeToolAnnotations,
}

/// Validated registration request ready for [`HostToolRegistry`].
struct ValidatedDeclaration {
    descriptor: ModToolDescriptor,
}

/// Whether `name` is a valid short tool name (`[A-Za-z0-9_-]{1,64}`).
fn valid_tool_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_TOOL_NAME_BYTES
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

/// Whether `token` is a valid grant identifier (`[A-Za-z0-9._-]{1,128}`).
fn valid_grant_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= MAX_GRANT_BYTES
        && token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

/// Validate a serialized JSON schema object and its size bound.
fn validate_schema(field: &str, value: &Value) -> Result<(), SdResult> {
    if !value.is_object() {
        return Err(SdResult::Invalid);
    }
    let size = serde_json::to_vec(value)
        .map_err(|_| SdResult::Invalid)?
        .len();
    if size > MAX_TOOL_SCHEMA_BYTES {
        return Err(SdResult::Invalid);
    }
    let _ = field;
    Ok(())
}

/// Validate one decoded declaration and build its host descriptor.
fn validate_declaration(
    mod_id: &str,
    generation: u64,
    declaration: NativeToolDeclaration,
) -> Result<ValidatedDeclaration, SdResult> {
    if !valid_tool_name(&declaration.name) {
        return Err(SdResult::Invalid);
    }
    if declaration.description.trim().is_empty()
        || declaration.description.len() > MAX_TOOL_DESCRIPTION_BYTES
    {
        return Err(SdResult::Invalid);
    }
    validate_schema("inputSchema", &declaration.input_schema)?;
    if let Some(output_schema) = &declaration.output_schema {
        validate_schema("outputSchema", output_schema)?;
    }
    if declaration.required_grants.len() > MAX_REQUIRED_GRANTS {
        return Err(SdResult::Invalid);
    }
    let mut seen_grants = BTreeSet::new();
    for grant in &declaration.required_grants {
        if !valid_grant_token(grant) || !seen_grants.insert(grant.as_str()) {
            return Err(SdResult::Invalid);
        }
    }
    let annotations = ModToolAnnotations {
        destructive_hint: declaration.annotations.destructive_hint,
        idempotent_hint: declaration.annotations.idempotent_hint,
        open_world_hint: declaration.annotations.open_world_hint,
        read_only_hint: declaration.annotations.read_only_hint,
    };
    Ok(ValidatedDeclaration {
        descriptor: ModToolDescriptor {
            owner_mod_id: mod_id.to_owned(),
            owner_generation: generation,
            name: declaration.name,
            description: declaration.description,
            input_schema: declaration.input_schema,
            output_schema: declaration.output_schema,
            required_grants: declaration.required_grants,
            annotations,
        },
    })
}

/// Per-owner native tool invocation state: enabled owners and in-flight callback counts.
#[derive(Default)]
struct InvocationState {
    enabled: BTreeSet<SdHandle>,
    in_flight: BTreeMap<SdHandle, usize>,
}

static INVOCATIONS: Mutex<InvocationState> = Mutex::new(InvocationState {
    enabled: BTreeSet::new(),
    in_flight: BTreeMap::new(),
});

static NEXT_TOOL_SLOT: AtomicU32 = AtomicU32::new(1);

/// Enable tool invocation for an admitted owner.
pub(crate) fn enable_owner(owner: SdHandle) {
    INVOCATIONS.lock().enabled.insert(owner);
}

/// Return the number of native tool callbacks currently executing for `owner`.
pub(crate) fn in_flight_count(owner: SdHandle) -> usize {
    INVOCATIONS
        .lock()
        .in_flight
        .get(&owner)
        .copied()
        .unwrap_or(0)
}

/// Gate for `DrainV2`: returns `SdResult::Busy` while any callback for `owner` is in flight.
///
/// `Win32NativeCallbacks::drain_v2` calls this before invoking the module's drain callback and
/// deactivating the owner, so a module is never drained/unloaded while an MCP callback runs.
pub(crate) fn drain_gate(owner: SdHandle) -> Result<(), SdResult> {
    if in_flight_count(owner) > 0 {
        Err(SdResult::Busy)
    } else {
        Ok(())
    }
}

/// Project one registered tool into the `list_mod_tools` wire shape consumed by `simoder_mcp.dll`.
///
/// Includes the optional `outputSchema` when registered; per-generation revocation is applied by
/// `HostToolRegistry::list_tools` before this projection.
pub(crate) fn project_tool_descriptor(tool: &ModToolDescriptor) -> Value {
    let mut definition = json!({
        "name": tool.name,
        "description": tool.description,
        "inputSchema": tool.input_schema,
        "annotations": tool.annotations,
    });
    if let Some(output_schema) = &tool.output_schema {
        definition["outputSchema"] = output_schema.clone();
    }
    json!({
        "ownerModId": tool.owner_mod_id,
        "ownerGeneration": tool.owner_generation,
        "definition": definition,
        "requiredGrants": tool.required_grants,
    })
}

/// RAII guard for one executing native tool callback.
struct InvocationGuard {
    owner: SdHandle,
}

impl Drop for InvocationGuard {
    fn drop(&mut self) {
        let mut state = INVOCATIONS.lock();
        if let Some(count) = state.in_flight.get_mut(&self.owner) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                state.in_flight.remove(&self.owner);
            }
        }
    }
}

/// Enter one tool invocation if `owner` is enabled; returns `Stale` once quiesce has run.
fn begin_invocation(owner: SdHandle) -> Result<InvocationGuard, SdResult> {
    let mut state = INVOCATIONS.lock();
    if !state.enabled.contains(&owner) {
        return Err(SdResult::Stale);
    }
    *state.in_flight.entry(owner).or_insert(0) += 1;
    Ok(InvocationGuard { owner })
}

/// Revoke all tools registered for `owner`'s `(mod_id, generation)` in the runtime registry.
pub(crate) fn revoke_owner_tools(owner: SdHandle) -> usize {
    let Some((mod_id, generation)) = owner_identity(owner) else {
        return 0;
    };
    #[allow(clippy::useless_conversion)]
    let revoked = crate::proxy_ffi::global_simoder_runtime().with_tool_registry_mut(|registry| {
        registry.revoke_mod_generation(&mod_id, u64::from(generation))
    });
    if revoked > 0 {
        emit_log(
            LogLevel::Info,
            LogSourceType::Mod,
            &mod_id,
            &format!("revoked {revoked} native MCP tool(s) for generation {generation}"),
        );
    }
    revoked
}

/// Stop new tool registrations/invocations for `owner`, mark it quiescing and revoke its tools.
///
/// Called from `QuiesceV2` before the module's quiesce callback: in-flight tool callbacks may
/// finish, but the module's tools are no longer listed or callable. Safe to call repeatedly.
pub(crate) fn quiesce_owner(owner: SdHandle) {
    {
        let mut state = INVOCATIONS.lock();
        state.enabled.remove(&owner);
    }
    crate::native_host_ext::mark_native_owner_quiescing(owner);
    let _ = revoke_owner_tools(owner);
}

/// Drop per-owner invocation bookkeeping after the owner has been deactivated (drain/failure).
pub(crate) fn on_owner_deactivated(owner: SdHandle) {
    let mut state = INVOCATIONS.lock();
    state.enabled.remove(&owner);
    state.in_flight.remove(&owner);
}

/// Host callback: validate a strict descriptor and register a native tool with its generation.
///
/// `owner` must be the module's own admitted, non-quiescing handle; the host validates that state and
/// derives `(mod_id, generation)` from it, but cannot attest that the caller is that module (native
/// SHA trust is the boundary; see the module obligation in the ABI contract).
// SAFETY: Native-module host ABI entry; `out_tool` is null-checked, `descriptor_ptr`/`descriptor_len` are validated before reading, and `owner` is validated as an admitted generation.
unsafe extern "C" fn host_register_tool(
    owner: SdHandle,
    descriptor_ptr: *const u8,
    descriptor_len: usize,
    handler: Option<SdModToolCallback>,
    user: *mut c_void,
    out_tool: *mut SdHandle,
) -> u32 {
    if out_tool.is_null() {
        return SdResult::Invalid as u32;
    }
    if !owner_is_admitted_and_accepting(owner) {
        return SdResult::Stale as u32;
    }
    let Some((mod_id, owner_generation)) = owner_identity(owner) else {
        return SdResult::Stale as u32;
    };
    #[allow(clippy::useless_conversion)]
    let generation = u64::from(owner_generation);
    let Some(callback) = handler else {
        return SdResult::Invalid as u32;
    };
    if descriptor_ptr.is_null() || descriptor_len == 0 {
        return SdResult::Invalid as u32;
    }
    if descriptor_len > MAX_TOOL_DESCRIPTOR_BYTES {
        return SdResult::ResourceLimit as u32;
    }
    // SAFETY: Non-null, bounded descriptor bytes for the duration of this call.
    let bytes = unsafe { std::slice::from_raw_parts(descriptor_ptr, descriptor_len) };
    let Ok(text) = std::str::from_utf8(bytes) else {
        return SdResult::Invalid as u32;
    };
    let declaration: NativeToolDeclaration = match serde_json::from_str(text) {
        Ok(value) => value,
        Err(_) => return SdResult::Invalid as u32,
    };
    let validated = match validate_declaration(&mod_id, generation, declaration) {
        Ok(value) => value,
        Err(code) => return code as u32,
    };
    let descriptor = validated.descriptor;
    let canonical_name = format!("{}.{}", descriptor.owner_mod_id, descriptor.name);
    let native = Arc::new(NativeCallback {
        owner,
        callback,
        user: user as usize,
    });
    let handler: ModToolHandler = {
        let native = Arc::clone(&native);
        Arc::new(move |args: &Value| native.invoke(args))
    };
    let result = crate::proxy_ffi::global_simoder_runtime().with_tool_registry_mut(|registry| {
        // Re-check inside the registry lock so a concurrent quiesce that already marked the owner
        // cannot race a registration past its revocation pass.
        if !owner_is_admitted_and_accepting(owner) {
            return Err(SdResult::Stale);
        }
        if registry
            .list_tools()
            .iter()
            .any(|tool| tool.name == canonical_name)
        {
            return Err(SdResult::Conflict);
        }
        registry.set_active_mod_generation(&mod_id, generation);
        match registry.register_tool(descriptor, handler) {
            Ok(()) => Ok(()),
            Err(simoder_mods::ModError::ManifestValidation(message))
                if message.contains("duplicate") =>
            {
                Err(SdResult::Conflict)
            }
            Err(_) => Err(SdResult::OperationFailed),
        }
    });
    if let Err(code) = result {
        return code as u32;
    }
    let tool = SdHandle {
        slot: NEXT_TOOL_SLOT.fetch_add(1, Ordering::Relaxed),
        generation: owner.generation,
    };
    // SAFETY: Checked non-null; caller provides storage for one SdHandle.
    unsafe { std::ptr::write_unaligned(out_tool, tool) };
    SdResult::Ok as u32
}

/// One registered native tool callback plus its owner/lifetime context.
struct NativeCallback {
    owner: SdHandle,
    callback: SdModToolCallback,
    user: usize,
}

// SAFETY: The callback and `user` are valid for the loaded module's lifetime (images are retained
// to process exit); the host gates invocation on the owner's enabled generation and never calls
// after drain. The module contract requires callbacks to be thread-safe.
unsafe impl Send for NativeCallback {}
// SAFETY: See `Send`; callback may be invoked concurrently from multiple MCP request threads.
unsafe impl Sync for NativeCallback {}

impl NativeCallback {
    /// Invoke the native callback inside the in-flight guard and decode its JSON response.
    fn invoke(&self, args: &Value) -> Result<Value, String> {
        let _guard = begin_invocation(self.owner)
            .map_err(|_| "native mod tool owner is not active or is quiescing".to_owned())?;
        let args_bytes = serde_json::to_vec(args)
            .map_err(|error| format!("failed serializing tool arguments: {error}"))?;
        if args_bytes.len() > MAX_TOOL_ARGS_BYTES {
            return Err("tool arguments exceed the 128 KiB limit".to_owned());
        }
        let mut out = vec![0u8; MAX_TOOL_RESPONSE_BYTES];
        let mut out_len = 0usize;
        // SAFETY: Valid argument/response buffers and a callback retained for the module lifetime;
        // the in-flight guard prevents drain from completing while the callback executes.
        let code = unsafe {
            (self.callback)(
                self.user as *mut c_void,
                args_bytes.as_ptr(),
                args_bytes.len(),
                out.as_mut_ptr(),
                out.len(),
                &mut out_len,
            )
        };
        let actual = out_len.min(out.len());
        if code == SdResult::Ok as u32 {
            if out_len > out.len() {
                return Err("native mod tool response exceeded the 256 KiB limit".to_owned());
            }
            return serde_json::from_slice::<Value>(&out[..actual])
                .map_err(|error| format!("native mod tool returned invalid JSON ({error})"));
        }
        if code == SdResult::BufferSmall as u32 {
            return Err(format!(
                "native mod tool response exceeded the 256 KiB limit (required {out_len} bytes)"
            ));
        }
        let message = String::from_utf8_lossy(&out[..actual]).trim().to_owned();
        if message.is_empty() {
            Err(format!("native mod tool failed (SdResult={code})"))
        } else {
            Err(message)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native_host_ext::{
        deactivate_native_owner, mark_native_owner_admitted, register_native_owner, tool_api_v2_ptr,
    };
    use crate::proxy_ffi::global_simoder_runtime;
    use std::path::PathBuf;
    use std::sync::mpsc;
    use tempfile::tempdir;

    static LAST_ARGS: Mutex<Vec<u8>> = Mutex::new(Vec::new());
    /// Serialize tests that share the global host tool registry and owner slots.
    static TEST_LOCK: Mutex<()> = Mutex::new(());

    // SAFETY: Test tool callback invoked by the registry with the test-supplied `user`, a valid bounded args buffer, and valid response buffer/length pointers.
    unsafe extern "C" fn ok_callback(
        _user: *mut c_void,
        args_ptr: *const u8,
        args_len: usize,
        out_buf: *mut u8,
        out_cap: usize,
        out_len: *mut usize,
    ) -> u32 {
        // SAFETY: Host passes a valid bounded args buffer for the duration of the callback.
        let args = if args_len == 0 {
            &[][..]
        } else {
            unsafe { std::slice::from_raw_parts(args_ptr, args_len) }
        };
        *LAST_ARGS.lock() = args.to_vec();
        let payload = b"{\"ok\":true}";
        // SAFETY: Host passes a valid response buffer/length pointer for the duration of the callback.
        unsafe { *out_len = payload.len() };
        if payload.len() > out_cap || out_buf.is_null() {
            return SdResult::BufferSmall as u32;
        }
        // SAFETY: `out_buf` has `out_cap >= payload.len()`.
        unsafe { std::ptr::copy_nonoverlapping(payload.as_ptr(), out_buf, payload.len()) };
        SdResult::Ok as u32
    }

    // SAFETY: Test tool callback invoked by the registry with the test-owned context `user` and valid response buffer/length pointers.
    unsafe extern "C" fn blocking_callback(
        user: *mut c_void,
        _args_ptr: *const u8,
        _args_len: usize,
        out_buf: *mut u8,
        out_cap: usize,
        out_len: *mut usize,
    ) -> u32 {
        let (started, entered) =
            // SAFETY: `user` is the test-owned `(Sender, Receiver)` context kept alive until the callback returns.
            unsafe { &*(user as *const (mpsc::Sender<()>, mpsc::Receiver<()>)) };
        let _ = started.send(());
        let _ = entered.recv();
        let payload = b"{\"done\":true}";
        // SAFETY: `out_len` is the non-null output length pointer supplied by the tool registry for this callback.
        unsafe { *out_len = payload.len() };
        if payload.len() > out_cap || out_buf.is_null() {
            return SdResult::BufferSmall as u32;
        }
        // SAFETY: `out_buf` is non-null and `out_cap >= payload.len()` was checked above; `payload` is a static byte slice.
        unsafe { std::ptr::copy_nonoverlapping(payload.as_ptr(), out_buf, payload.len()) };
        SdResult::Ok as u32
    }

    fn descriptor(name: &str) -> String {
        format!(
            r#"{{"name":"{name}","description":"Read test status.","inputSchema":{{"type":"object"}},"requiredGrants":[],"annotations":{{"destructiveHint":false,"idempotentHint":true,"openWorldHint":false,"readOnlyHint":true}}}}"#
        )
    }

    fn register_owner(slot: u32) -> (SdHandle, tempfile::TempDir) {
        let root = tempdir().unwrap();
        let owner = SdHandle {
            slot,
            generation: 1,
        };
        register_native_owner(
            owner,
            "test.native-tools",
            root.path().join("mods/test.native-tools"),
            root.path(),
            PathBuf::from("C:/Games/SimCity"),
        );
        (owner, root)
    }

    fn register_via_api(
        api: &SdToolApiV2Raw,
        owner: SdHandle,
        descriptor: &str,
        handler: Option<SdModToolCallback>,
        user: *mut c_void,
    ) -> (u32, SdHandle) {
        let mut tool = SdHandle::default();
        let register = api.register_tool;
        // SAFETY: `register` is the test host `SdRegisterModToolFn` callback installed by the API table; `owner` and the descriptor/out pointers are valid locals.
        let code = unsafe {
            (register.expect("register callback"))(
                owner,
                descriptor.as_ptr(),
                descriptor.len(),
                handler,
                user,
                &mut tool,
            )
        };
        (code, tool)
    }

    #[test]
    fn tool_api_requires_admitted_owner_and_registers_with_host_identity() {
        let _serial = TEST_LOCK.lock();
        let (owner, _root) = register_owner(11_001);
        let ptr = tool_api_v2_ptr(owner).expect("tool api table");
        // SAFETY: Stable owner table.
        let api = unsafe { *ptr };
        assert_eq!(api.owner, owner);
        let header = api.header;
        assert_eq!(header.size as usize, size_of::<SdToolApiV2Raw>());
        assert_eq!(header.version, SD_TOOL_API_V2_VERSION);
        let (code, _) = register_via_api(
            &api,
            owner,
            &descriptor("status"),
            Some(ok_callback),
            std::ptr::null_mut(),
        );
        assert_eq!(
            code,
            SdResult::Stale as u32,
            "prepare-time registration must be stale"
        );
        mark_native_owner_admitted(owner);
        let (code, tool) = register_via_api(
            &api,
            owner,
            &descriptor("status"),
            Some(ok_callback),
            std::ptr::null_mut(),
        );
        assert_eq!(code, SdResult::Ok as u32);
        assert_eq!(tool.generation, owner.generation);
        assert_ne!(tool.slot, 0);
        let listed =
            global_simoder_runtime().with_tool_registry_mut(|registry| registry.list_tools());
        let registered = listed
            .iter()
            .find(|entry| entry.name == "test.native-tools.status")
            .expect("registered tool");
        assert_eq!(registered.owner_mod_id, "test.native-tools");
        assert_eq!(registered.owner_generation, u64::from(owner.generation));
        assert!(registered.required_grants.is_empty());
        // Invoking through the registry calls the native callback on this thread.
        // Resolve under the registry lock, then execute outside it (as `host_invoke_mod_tool` does).
        let handler = global_simoder_runtime()
            .with_tool_registry_mut(|registry| {
                registry.resolve_tool_handler("test.native-tools.status", &BTreeSet::new())
            })
            .unwrap();
        let result = handler(&serde_json::json!({"x":1})).unwrap();
        assert_eq!(result, serde_json::json!({"ok": true}));
        assert_eq!(*LAST_ARGS.lock(), br#"{"x":1}"#.to_vec());
        // Quiesce revokes the generation immediately.
        quiesce_owner(owner);
        assert!(global_simoder_runtime().with_tool_registry_mut(|registry| {
            registry
                .list_tools()
                .iter()
                .all(|entry| entry.name != "test.native-tools.status")
        }));
        deactivate_native_owner(owner);
    }

    #[test]
    fn registration_validates_descriptors_and_limits() {
        let _serial = TEST_LOCK.lock();
        let (owner, _root) = register_owner(11_002);
        mark_native_owner_admitted(owner);
        let api = build_tool_api_v2(owner);
        let invalid_descriptors = [
            "not json",
            "{}",
            r#"{"name":"bad name","description":"x","inputSchema":{"type":"object"},"annotations":{"destructiveHint":false,"idempotentHint":true,"openWorldHint":false,"readOnlyHint":true}}"#,
            r#"{"name":"ok","description":"","inputSchema":{"type":"object"},"annotations":{"destructiveHint":false,"idempotentHint":true,"openWorldHint":false,"readOnlyHint":true}}"#,
            r#"{"name":"ok","description":"x","inputSchema":[],"annotations":{"destructiveHint":false,"idempotentHint":true,"openWorldHint":false,"readOnlyHint":true}}"#,
            r#"{"name":"ok","description":"x","inputSchema":{"type":"object"},"extra":1,"annotations":{"destructiveHint":false,"idempotentHint":true,"openWorldHint":false,"readOnlyHint":true}}"#,
            r#"{"name":"ok","description":"x","inputSchema":{"type":"object"},"ownerModId":"evil.mod","ownerGeneration":9,"annotations":{"destructiveHint":false,"idempotentHint":true,"openWorldHint":false,"readOnlyHint":true}}"#,
            r#"{"name":"ok","description":"x","inputSchema":{"type":"object"},"requiredGrants":["bad grant"],"annotations":{"destructiveHint":false,"idempotentHint":true,"openWorldHint":false,"readOnlyHint":true}}"#,
            r#"{"name":"ok","description":"x","inputSchema":{"type":"object"},"annotations":{"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}}"#,
        ];
        for text in invalid_descriptors {
            let (code, _) =
                register_via_api(&api, owner, text, Some(ok_callback), std::ptr::null_mut());
            assert_eq!(code, SdResult::Invalid as u32, "{text}");
        }
        // Null handler is invalid.
        let (code, _) = register_via_api(
            &api,
            owner,
            &descriptor("nohandler"),
            None,
            std::ptr::null_mut(),
        );
        assert_eq!(code, SdResult::Invalid as u32);
        // Oversized descriptor is a resource-limit failure (checked before JSON).
        let huge = "x".repeat(MAX_TOOL_DESCRIPTOR_BYTES + 1);
        let (code, _) =
            register_via_api(&api, owner, &huge, Some(ok_callback), std::ptr::null_mut());
        assert_eq!(code, SdResult::ResourceLimit as u32);
        // Duplicate names conflict.
        let (code, _) = register_via_api(
            &api,
            owner,
            &descriptor("dup"),
            Some(ok_callback),
            std::ptr::null_mut(),
        );
        assert_eq!(code, SdResult::Ok as u32);
        let (code, _) = register_via_api(
            &api,
            owner,
            &descriptor("dup"),
            Some(ok_callback),
            std::ptr::null_mut(),
        );
        assert_eq!(code, SdResult::Conflict as u32);
        // No per-mod tool count cap: a mod may register well beyond the old 32-tool limit.
        for index in 0..64 {
            let (code, _) = register_via_api(
                &api,
                owner,
                &descriptor(&format!("tool_{index}")),
                Some(ok_callback),
                std::ptr::null_mut(),
            );
            assert_eq!(code, SdResult::Ok as u32, "tool {index}");
        }
        deactivate_native_owner(owner);
    }

    #[test]
    fn quiesce_revokes_and_in_flight_callback_blocks_drain_gate() {
        let _serial = TEST_LOCK.lock();
        let (owner, _root) = register_owner(11_003);
        mark_native_owner_admitted(owner);
        let api = build_tool_api_v2(owner);
        let (started_tx, started_rx) = mpsc::channel::<()>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let context = Box::leak(Box::new((started_tx, release_rx)));
        let (code, _) = register_via_api(
            &api,
            owner,
            &descriptor("blocking"),
            Some(blocking_callback),
            context as *const _ as *mut c_void,
        );
        assert_eq!(code, SdResult::Ok as u32);
        let runtime = global_simoder_runtime();
        let worker = std::thread::spawn(move || {
            let handler = runtime
                .with_tool_registry_mut(|registry| {
                    registry.resolve_tool_handler("test.native-tools.blocking", &BTreeSet::new())
                })
                .unwrap();
            handler(&serde_json::json!({}))
        });
        started_rx.recv().expect("callback started");
        assert_eq!(in_flight_count(owner), 1);
        assert_eq!(drain_gate(owner), Err(SdResult::Busy));
        quiesce_owner(owner);
        assert_eq!(
            in_flight_count(owner),
            1,
            "in-flight callback remains counted after quiesce"
        );
        assert_eq!(
            drain_gate(owner),
            Err(SdResult::Busy),
            "drain must stay Busy while the callback runs"
        );
        release_tx.send(()).unwrap();
        let result = worker.join().unwrap().unwrap();
        assert_eq!(result, serde_json::json!({"done": true}));
        assert_eq!(in_flight_count(owner), 0);
        assert_eq!(
            drain_gate(owner),
            Ok(()),
            "drain may proceed after the callback completes"
        );
        // New invocations are rejected once quiesced and tools are gone.
        let listed =
            global_simoder_runtime().with_tool_registry_mut(|registry| registry.list_tools());
        assert!(
            listed
                .iter()
                .all(|entry| entry.name != "test.native-tools.blocking")
        );
        deactivate_native_owner(owner);
    }

    #[test]
    fn list_projection_carries_output_schema_only_when_registered() {
        let base = ModToolDescriptor {
            owner_mod_id: "test.native-tools".to_owned(),
            owner_generation: 3,
            name: "test.native-tools.status".to_owned(),
            description: "Read status.".to_owned(),
            input_schema: serde_json::json!({"type": "object"}),
            output_schema: Some(serde_json::json!({"type": "object", "required": ["available"]})),
            required_grants: vec![],
            annotations: ModToolAnnotations::read_only(true),
        };
        let projected = project_tool_descriptor(&base);
        assert_eq!(projected["ownerModId"], "test.native-tools");
        assert_eq!(projected["ownerGeneration"], 3);
        assert_eq!(projected["definition"]["name"], "test.native-tools.status");
        assert_eq!(projected["definition"]["outputSchema"]["type"], "object");
        assert_eq!(projected["requiredGrants"], serde_json::json!([]));
        let without = ModToolDescriptor {
            output_schema: None,
            ..base
        };
        let projected_without = project_tool_descriptor(&without);
        assert!(
            projected_without["definition"]
                .get("outputSchema")
                .is_none()
        );
    }
}
