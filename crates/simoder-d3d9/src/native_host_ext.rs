#![allow(unsafe_code)]

//! Additive host services (`SdHostExtV2`, `SdObservationApiV2`, `SdToolApiV2`) and owner/path
//! state for admitted native `.dll` mods.
//!
//! This module owns the per-owner host-extension table (`log_message`, `query_mod_path`, vehicle
//! hook chain pointer), the additive observation and native-tool tables, the base `SdHostApiV2`
//! table publication, and the owner registry (including admission/quiesce gates and tool/observation
//! ownership). The `SdLifecycleApi` (C08 admission/in-flight/self-unsubscribe/drain semantics) lives
//! in the [`lifecycle`] submodule and is re-exported here for the runtime and Win32 callers.
//!
//! All state here is decoupled from `IntegratedSimoderRuntime::native_host` so callbacks invoked
//! by a module during `PrepareV2`, `AdmitV2`, `QuiesceV2`, or `DrainV2` never contend on or
//! deadlock the `native_host` mutex.

use std::mem::{offset_of, size_of};
use std::path::PathBuf;

use parking_lot::Mutex;
use simoder_core::{LogLevel, LogSourceType};
use simoder_mods::{SdHandle, SdHeader, SdResult};

mod lifecycle;
#[cfg(test)]
mod lifecycle_tests;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;

pub(crate) use lifecycle::{lifecycle_api_ptr, set_city_ready, sync_lifecycle_state};

/// Emit an attributed host log line (test builds use a no-op).
#[cfg(not(test))]
pub(crate) fn emit_log(level: LogLevel, source_type: LogSourceType, source: &str, msg: &str) {
    crate::win32_loader::emit_log(level, source_type, source, msg);
}

/// Test stub for [`crate::win32_loader::emit_log`].
#[cfg(test)]
pub(crate) fn emit_log(_level: LogLevel, _source_type: LogSourceType, _source: &str, _msg: &str) {}

/// Copy `payload` into caller-provided `out_buf`/`out_len`, matching `win32_semantic_abi`.
///
/// Always writes the required length to `*out_len`; a too-small buffer or null buffer returns
/// [`SdResult::BufferSmall`] without copying.
pub(crate) fn write_bytes_to_out_buf(
    payload: &[u8],
    out_buf: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
) -> u32 {
    #[cfg(not(test))]
    {
        crate::win32_semantic_abi::write_bytes_to_out_buf(payload, out_buf, out_cap, out_len)
    }
    #[cfg(test)]
    {
        if out_len.is_null() {
            return SdResult::Invalid as u32;
        }
        // SAFETY: Caller passed a non-null `out_len`.
        unsafe { *out_len = payload.len() };
        if payload.len() > out_cap || out_buf.is_null() {
            return SdResult::BufferSmall as u32;
        }
        if !payload.is_empty() {
            // SAFETY: `out_buf` has `out_cap >= payload.len()`.
            unsafe { std::ptr::copy_nonoverlapping(payload.as_ptr(), out_buf, payload.len()) };
        }
        SdResult::Ok as u32
    }
}

/// Schema version of `SdHostExtV2Raw` (`1`).
pub(crate) const SD_HOST_EXT_V2_VERSION: u32 = 1;
/// Maximum UTF-8 log message length accepted from a native module (`4096`).
const MAX_EXT_LOG_BYTES: usize = 4096;

const SD_PATH_MOD_DIR: u32 = 1;
const SD_PATH_CONFIG_DIR: u32 = 2;
const SD_PATH_LOGS_DIR: u32 = 3;
const SD_PATH_GAME_ROOT: u32 = 4;
const SD_PATH_MOD_ID: u32 = 5;

/// Base `SdHostApiV2` table delivered to `SimoderModule_PrepareV2`.
///
/// The SDK contract borrows this immutable table until a successful drain
/// (`SdModulePrepareV2`: "borrowed through safe drain"), so it is stored in a
/// stable owner-scoped allocation rather than on the caller's stack.
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct SdHostApiV2Raw {
    pub(crate) header: SdHeader,
    pub(crate) owner: SdHandle,
    pub(crate) lifecycle_api_ptr: usize,
    pub(crate) dispatch_api_ptr: usize,
    pub(crate) credential_api_ptr: usize,
    pub(crate) semantic_api_ptr: usize,
}

#[repr(C, packed(4))]
#[derive(Clone, Copy)]
pub(crate) struct SdHostExtV2Raw {
    pub(crate) header: SdHeader,
    pub(crate) owner: SdHandle,
    pub(crate) log_message: Option<
        unsafe extern "C" fn(
            owner: SdHandle,
            level: u32,
            msg_ptr: *const u8,
            msg_len: usize,
        ) -> u32,
    >,
    pub(crate) query_mod_path: Option<
        unsafe extern "C" fn(
            owner: SdHandle,
            kind: u32,
            out_buf: *mut u8,
            out_cap: usize,
            out_len: *mut usize,
        ) -> u32,
    >,
    pub(crate) vehicle_dt_update: *const crate::native_vehicle_hook::SdVehicleDtUpdateApiRaw,
}

const _: () = {
    assert!(offset_of!(SdHostExtV2Raw, owner) == 8);
    assert!(offset_of!(SdHostExtV2Raw, log_message) == 16);
};

#[cfg(target_pointer_width = "32")]
const _: () = {
    assert!(size_of::<SdHostApiV2Raw>() == 32);
    assert!(offset_of!(SdHostApiV2Raw, lifecycle_api_ptr) == 16);
    assert!(offset_of!(SdHostApiV2Raw, semantic_api_ptr) == 28);
    assert!(size_of::<SdHostExtV2Raw>() == 28);
    assert!(offset_of!(SdHostExtV2Raw, query_mod_path) == 20);
    assert!(offset_of!(SdHostExtV2Raw, vehicle_dt_update) == 24);
};

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(size_of::<SdHostApiV2Raw>() == 48);
    assert!(offset_of!(SdHostApiV2Raw, lifecycle_api_ptr) == 16);
    assert!(offset_of!(SdHostApiV2Raw, semantic_api_ptr) == 40);
    assert!(size_of::<SdHostExtV2Raw>() == 40);
    assert!(offset_of!(SdHostExtV2Raw, query_mod_path) == 24);
    assert!(offset_of!(SdHostExtV2Raw, vehicle_dt_update) == 32);
};

struct NativeOwnerContext {
    owner: SdHandle,
    mod_id: String,
    mod_dir: PathBuf,
    data_root: PathBuf,
    config_dir: PathBuf,
    logs_dir: PathBuf,
    game_root: PathBuf,
    active: bool,
    /// True after the host admitted this generation and before quiesce/drain; gates native tool
    /// registration.
    admitted: bool,
    /// True after quiesce starts and before deactivation; blocks renderer and UI-action requests
    /// from a draining generation even while it remains active for logging/observations.
    quiescing: bool,
    /// Stable heap allocation of the additive host-extension table.
    ///
    /// `SimoderModule_SetHostExtV2` receives this address and a module may keep
    /// it until `DrainV2`, so the pointee must never move or be freed while the
    /// process runs (entries are never removed from [`OWNERS`]).
    host_ext: Box<SdHostExtV2Raw>,
    /// Stable heap allocation of the additive native tool-registration table.
    tool_api: Box<crate::native_mod_tools::SdToolApiV2Raw>,
    /// Stable heap allocation of the additive read-only observation table.
    observation_api: Box<crate::native_observation::SdObservationApiV2Raw>,
    /// Stable heap allocation of the additive per-mod settings table.
    settings_api: Box<crate::native_settings::SdSettingsApiV2Raw>,
    /// Stable heap allocation of the additive native renderer table.
    #[allow(dead_code)]
    renderer_api: Box<crate::native_renderer::SdRendererApiV1Raw>,
    /// Stable heap allocation of the additive native UI-actions table.
    #[allow(dead_code)]
    ui_actions_api: Box<crate::native_ui_actions::SdUiActionsApiV1Raw>,
    /// Stable heap allocation of the base [`SdHostApiV2Raw`] table, published on
    /// first `PrepareV2` and retained for the same process-lifetime reason.
    host_api: Option<Box<SdHostApiV2Raw>>,
}

// SAFETY: The non-`Send` members are pointers to process-lifetime immutable host tables/callbacks
// or the vehicle API static; moving the owning context between threads cannot invalidate them or
// create a data race.
unsafe impl Send for NativeOwnerContext {}

/// Per-owner path/attribution context, retained for the process lifetime.
static OWNERS: Mutex<Vec<NativeOwnerContext>> = Mutex::new(Vec::new());

/// Register per-owner path and attribution metadata before `SetHostExtV2` / `PrepareV2`.
#[cfg_attr(not(all(target_arch = "x86", not(test))), allow(dead_code))]
pub(crate) fn register_native_owner(
    owner: SdHandle,
    mod_id: &str,
    mod_dir: PathBuf,
    data_root: &std::path::Path,
    game_root: PathBuf,
) {
    let mut owners = OWNERS.lock();
    if let Some(existing) = owners.iter_mut().find(|o| o.owner == owner) {
        // Keep the existing host tables: their addresses are already published to
        // the module and must stay stable across re-registration of the same owner.
        existing.mod_id = mod_id.to_string();
        existing.mod_dir = mod_dir;
        existing.data_root = data_root.to_path_buf();
        existing.config_dir = data_root.join("config");
        existing.logs_dir = data_root.join("logs");
        existing.game_root = game_root;
        existing.active = true;
        existing.quiescing = false;
        return;
    }
    owners.push(NativeOwnerContext {
        owner,
        mod_id: mod_id.to_string(),
        mod_dir,
        data_root: data_root.to_path_buf(),
        config_dir: data_root.join("config"),
        logs_dir: data_root.join("logs"),
        game_root,
        active: true,
        admitted: false,
        quiescing: false,
        host_ext: Box::new(build_host_ext_v2(owner)),
        tool_api: Box::new(crate::native_mod_tools::build_tool_api_v2(owner)),
        observation_api: Box::new(crate::native_observation::build_observation_api_v2(owner)),
        settings_api: Box::new(crate::native_settings::build_settings_api_v2(owner)),
        renderer_api: Box::new(crate::native_renderer::build_renderer_api_v1()),
        ui_actions_api: Box::new(crate::native_ui_actions::build_ui_actions_api_v1()),
        host_api: None,
    });
}

/// Deactivate `owner`: clean up seam hooks, close/drain/remove lifecycle subscriptions, remove
/// residual native tools, and mark the owner inactive/admission-closed.
///
/// The owner is marked inactive under [`OWNERS`] before [`lifecycle::close_owner_subscriptions`]
/// closes admission and waits for in-flight callbacks, so a callback that queries owner paths,
/// observations, or snapshots cannot deadlock against deactivation. Any subscription that raced
/// with this call either was inserted before the owner became inactive and is drained/removed
/// here, or observes the inactive owner and fails with `Stale`.
///
/// Seam-hook cleanup runs first and tool revocation/observation teardown runs after the lifecycle
/// drain; observation/tool tables and the owner's host tables are retained for the process
/// lifetime (a module may still log or query during `QuiesceV2`/`DrainV2`, and loaded images are
/// never unloaded). Entries are never removed from [`OWNERS`], which bounds retention by the
/// admission ceiling.
#[cfg_attr(not(all(target_arch = "x86", not(test))), allow(dead_code))]
pub(crate) fn deactivate_native_owner(owner: SdHandle) {
    // Remove any seam hooks and function handles owned by this native generation. Records adopted
    // by a newer generation have already moved owner and are preserved by generation matching.
    crate::hooks_native::cleanup_owner(owner);
    crate::diagnostic_seams::cleanup_owner(owner);
    if let Some(entry) = OWNERS.lock().iter_mut().find(|o| o.owner == owner) {
        entry.active = false;
        entry.admitted = false;
        entry.quiescing = true;
    }
    lifecycle::close_owner_subscriptions(owner);
    // Drain/deactivation is terminal: remove any residual tools for this generation even when the
    // caller took a failure path that skipped quiesce.
    let _ = crate::native_mod_tools::revoke_owner_tools(owner);
    crate::native_mod_tools::on_owner_deactivated(owner);
    crate::native_ui_actions::revoke_owner(owner);
}

/// Return the stable address of `owner`'s [`SdHostExtV2Raw`] table, if registered.
///
/// The boxed table is created with the owner and never freed, so the address can
/// be published to `SimoderModule_SetHostExtV2` and dereferenced later by
/// `AdmitV2` and the vehicle-tick path.
pub(crate) fn host_ext_v2_ptr(owner: SdHandle) -> Option<*const SdHostExtV2Raw> {
    OWNERS
        .lock()
        .iter()
        .find(|o| o.owner == owner)
        .map(|o| o.host_ext.as_ref() as *const SdHostExtV2Raw)
}

/// Return the stable address of `owner`'s additive native tool-registration table.
pub(crate) fn tool_api_v2_ptr(
    owner: SdHandle,
) -> Option<*const crate::native_mod_tools::SdToolApiV2Raw> {
    OWNERS
        .lock()
        .iter()
        .find(|o| o.owner == owner)
        .map(|o| o.tool_api.as_ref() as *const crate::native_mod_tools::SdToolApiV2Raw)
}

/// Return the stable address of `owner`'s additive read-only observation table.
pub(crate) fn observation_api_v2_ptr(
    owner: SdHandle,
) -> Option<*const crate::native_observation::SdObservationApiV2Raw> {
    OWNERS.lock().iter().find(|o| o.owner == owner).map(|o| {
        o.observation_api.as_ref() as *const crate::native_observation::SdObservationApiV2Raw
    })
}

/// Return the stable address of `owner`'s additive per-mod settings table.
pub(crate) fn settings_api_v2_ptr(
    owner: SdHandle,
) -> Option<*const crate::native_settings::SdSettingsApiV2Raw> {
    OWNERS
        .lock()
        .iter()
        .find(|o| o.owner == owner)
        .map(|o| o.settings_api.as_ref() as *const crate::native_settings::SdSettingsApiV2Raw)
}

/// Return the stable address of the additive native renderer table.
#[allow(dead_code)]
pub(crate) fn renderer_api_v1_ptr(
    owner: SdHandle,
) -> Option<*const crate::native_renderer::SdRendererApiV1Raw> {
    OWNERS
        .lock()
        .iter()
        .find(|o| o.owner == owner)
        .map(|o| o.renderer_api.as_ref() as *const crate::native_renderer::SdRendererApiV1Raw)
}

/// Return the stable address of the additive native UI-actions table.
#[allow(dead_code)]
pub(crate) fn ui_actions_api_v1_ptr(
    owner: SdHandle,
) -> Option<*const crate::native_ui_actions::SdUiActionsApiV1Raw> {
    OWNERS
        .lock()
        .iter()
        .find(|o| o.owner == owner)
        .map(|o| o.ui_actions_api.as_ref() as *const crate::native_ui_actions::SdUiActionsApiV1Raw)
}

/// Return `(mod_id, data_root)` for an active native owner, or `None` if stale.
///
/// Settings callbacks resolve their target exclusively from this identity, so a module can only
/// read or mutate its own settings file.
pub(crate) fn owner_settings_identity(owner: SdHandle) -> Option<(String, PathBuf)> {
    OWNERS
        .lock()
        .iter()
        .find(|o| o.owner == owner && o.active)
        .map(|o| (o.mod_id.clone(), o.data_root.clone()))
}

/// Whether `owner` is registered and active (not yet drained/deactivated).
pub(crate) fn owner_is_active(owner: SdHandle) -> bool {
    OWNERS.lock().iter().any(|o| o.owner == owner && o.active)
}

/// Whether `owner` is registered, active and not yet quiescing.
///
/// Renderer and UI-action requests use this stricter gate than logging/observation so a
/// quiescing generation cannot re-assert host state after quiesce-time revocation.
pub(crate) fn owner_is_accepting_requests(owner: SdHandle) -> bool {
    OWNERS
        .lock()
        .iter()
        .any(|o| o.owner == owner && o.active && !o.quiescing)
}

/// Whether `owner` was admitted and is still accepting native tool registrations/invocations.
pub(crate) fn owner_is_admitted_and_accepting(owner: SdHandle) -> bool {
    OWNERS
        .lock()
        .iter()
        .any(|o| o.owner == owner && o.active && o.admitted)
}

/// Return the verified logs directory of an active native owner (used by the `logs` observation).
pub(crate) fn owner_logs_dir(owner: SdHandle) -> Option<PathBuf> {
    OWNERS
        .lock()
        .iter()
        .find(|o| o.owner == owner && o.active)
        .map(|o| o.logs_dir.clone())
}

/// Mark `owner` admitted and accepting tool registration/invocation.
///
/// Called by the host immediately before invoking the module's `AdmitV2` so the module can register
/// its tools from inside its admission callback.
pub(crate) fn mark_native_owner_admitted(owner: SdHandle) {
    let marked = if let Some(entry) = OWNERS.lock().iter_mut().find(|o| o.owner == owner) {
        entry.active = true;
        entry.admitted = true;
        entry.quiescing = false;
        true
    } else {
        false
    };
    if marked {
        crate::native_mod_tools::enable_owner(owner);
    }
}

/// Stop accepting new native tool registrations/invocations for `owner` (quiesce/drain path).
pub(crate) fn mark_native_owner_quiescing(owner: SdHandle) {
    if let Some(entry) = OWNERS.lock().iter_mut().find(|o| o.owner == owner) {
        entry.admitted = false;
        entry.quiescing = true;
    }
    crate::native_ui_actions::revoke_owner(owner);
}

/// Publish `table` as `owner`'s process-lifetime [`SdHostApiV2Raw`] and return its stable address.
///
/// Returns `None` when `owner` is not registered, so the caller can fail admission
/// instead of passing a stack temporary to `SimoderModule_PrepareV2`.
pub(crate) fn publish_host_api_table(
    owner: SdHandle,
    table: SdHostApiV2Raw,
) -> Option<*const SdHostApiV2Raw> {
    let mut owners = OWNERS.lock();
    let entry = owners.iter_mut().find(|o| o.owner == owner)?;
    entry.host_api = Some(Box::new(table));
    entry
        .host_api
        .as_ref()
        .map(|b| b.as_ref() as *const SdHostApiV2Raw)
}

/// Return the address of `owner`'s published [`SdHostApiV2Raw`] table, if any.
#[cfg(test)]
pub(crate) fn host_api_ptr(owner: SdHandle) -> Option<*const SdHostApiV2Raw> {
    OWNERS
        .lock()
        .iter()
        .find(|o| o.owner == owner)
        .and_then(|o| o.host_api.as_ref())
        .map(|b| b.as_ref() as *const SdHostApiV2Raw)
}

/// Return the `mod_id` for an active native owner handle, or `None` if stale.
pub(crate) fn active_owner_mod_id(owner: SdHandle) -> Option<String> {
    OWNERS
        .lock()
        .iter()
        .find(|o| o.owner == owner && o.active)
        .map(|o| o.mod_id.clone())
}

/// Return the `(mod_id, generation)` identity of a registered native owner, active or retained.
///
/// Used by the seam-hook export to keep hook ownership and cleanup scoped to the admitted handle
/// even after its active flag is cleared (for example while unregistering or tearing down).
pub(crate) fn owner_identity(owner: SdHandle) -> Option<(String, u64)> {
    OWNERS
        .lock()
        .iter()
        .find(|o| o.owner == owner)
        .map(|o| (o.mod_id.clone(), u64::from(owner.generation)))
}

/// Whether another active owner for `mod_id` still exists apart from `owner`.
///
/// Native teardown uses this to distinguish retiring one generation while another is still live
/// (restore/uninstall only that generation) from removing the last live generation (drop every
/// record, including any adopted from already-retired generations).
pub(crate) fn has_other_active_owner(mod_id: &str, owner: SdHandle) -> bool {
    OWNERS
        .lock()
        .iter()
        .any(|o| o.active && o.mod_id == mod_id && o.owner != owner)
}

/// Return the highest active generation for `mod_id`, when any owner is live.
///
/// Teardown of an older generation while a newer one is live retires every record below the
/// newest live generation, so adopted callbacks are never restored to an already-retired one.
pub(crate) fn max_active_owner_generation(mod_id: &str) -> Option<u64> {
    OWNERS
        .lock()
        .iter()
        .filter(|o| o.active && o.mod_id == mod_id)
        .map(|o| u64::from(o.owner.generation))
        .max()
}

/// Resolve a `SD_PATH_*` directory or identifier string for an active native owner.
fn active_owner_path(owner: SdHandle, kind: u32) -> Result<String, SdResult> {
    let owners = OWNERS.lock();
    let Some(entry) = owners.iter().find(|o| o.owner == owner && o.active) else {
        return Err(SdResult::Stale);
    };
    let text = match kind {
        SD_PATH_MOD_DIR => entry.mod_dir.to_string_lossy().into_owned(),
        SD_PATH_CONFIG_DIR => entry.config_dir.to_string_lossy().into_owned(),
        SD_PATH_LOGS_DIR => entry.logs_dir.to_string_lossy().into_owned(),
        SD_PATH_GAME_ROOT => entry.game_root.to_string_lossy().into_owned(),
        SD_PATH_MOD_ID => entry.mod_id.clone(),
        _ => return Err(SdResult::Invalid),
    };
    Ok(text)
}

/// Host callback implementing [`SdHostExtV2::log_message`] for admitted native modules.
// SAFETY: Native-module host ABI entry; `msg_ptr`/`msg_len` are null/length-checked and bounded by `MAX_EXT_LOG_BYTES` before slice creation, and `owner` is validated.
unsafe extern "C" fn ext_log_message(
    owner: SdHandle,
    level: u32,
    msg_ptr: *const u8,
    msg_len: usize,
) -> u32 {
    if msg_ptr.is_null() || msg_len == 0 || msg_len > MAX_EXT_LOG_BYTES {
        return SdResult::Invalid as u32;
    }
    let Some(mod_id) = active_owner_mod_id(owner) else {
        return SdResult::Stale as u32;
    };
    // SAFETY: Non-null `msg_ptr` with bounded `msg_len` supplied for the duration of the call.
    let bytes = unsafe { std::slice::from_raw_parts(msg_ptr, msg_len) };
    let Ok(msg) = std::str::from_utf8(bytes) else {
        return SdResult::Invalid as u32;
    };
    let mapped_level = match level {
        0 => LogLevel::Trace,
        1 => LogLevel::Debug,
        2 => LogLevel::Info,
        3 => LogLevel::Warning,
        _ => LogLevel::Error,
    };
    emit_log(mapped_level, LogSourceType::Mod, &mod_id, msg);
    SdResult::Ok as u32
}

/// Host callback implementing [`SdHostExtV2::query_mod_path`] for admitted native modules.
// SAFETY: Native-module host ABI entry; `out_len` is null-checked and `out_buf`/`out_cap` are validated by the bounded writer, and `owner` is validated.
unsafe extern "C" fn ext_query_mod_path(
    owner: SdHandle,
    kind: u32,
    out_buf: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
) -> u32 {
    if out_len.is_null() {
        return SdResult::Invalid as u32;
    }
    match active_owner_path(owner, kind) {
        Ok(text) => write_bytes_to_out_buf(text.as_bytes(), out_buf, out_cap, out_len),
        Err(err) => err as u32,
    }
}

/// Construct the additive `SdHostExtV2Raw` table for `owner`.
#[cfg_attr(not(all(target_arch = "x86", not(test))), allow(dead_code))]
pub(crate) fn build_host_ext_v2(owner: SdHandle) -> SdHostExtV2Raw {
    SdHostExtV2Raw {
        header: SdHeader {
            size: size_of::<SdHostExtV2Raw>() as u32,
            version: SD_HOST_EXT_V2_VERSION,
        },
        owner,
        log_message: Some(ext_log_message),
        query_mod_path: Some(ext_query_mod_path),
        vehicle_dt_update: crate::native_vehicle_hook::vehicle_dt_update_api_ptr(),
    }
}
