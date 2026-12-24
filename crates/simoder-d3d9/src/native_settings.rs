#![allow(unsafe_code)]

//! Additive native ABI v2 per-mod settings table (`SdSettingsApiV2`, zero cross-mod API).
//!
//! The table is delivered through the optional `SimoderModule_SetSettingsApiV2` export before
//! `PrepareV2`; it does not alter `SdHostApiV2` or [`SdHostExtV2`](super::native_host_ext).
//! There is no `modId` argument: every callback resolves `(mod_id, data_root)` exclusively from
//! the registered active owner, so a module can only read or mutate its own settings.

use std::mem::{offset_of, size_of};

use parking_lot::Mutex;
use serde_json::Value;
use simoder_formats::MOD_SETTINGS_MAX_BYTES;
use simoder_mods::{SdHandle, SdHeader, SdResult};

use crate::native_host_ext::{owner_settings_identity, write_bytes_to_out_buf};

/// Schema version of [`SdSettingsApiV2Raw`] (`1`).
pub(crate) const SD_SETTINGS_API_V2_VERSION: u32 = 1;

/// Serializes settings mutations across owners so concurrent `set`/`patch`/`reset` calls cannot
/// interleave read-modify-write cycles on the same `settings.toon`.
static SETTINGS_MUTATION_LOCK: Mutex<()> = Mutex::new(());

/// Owner-checked settings read callback (`SdSettingsGetFn` in `Native/host_ext.h`).
type SdSettingsGetFn = unsafe extern "C" fn(
    owner: SdHandle,
    out_buf: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
) -> u32;

/// Owner-checked settings mutation callback (`SdSettingsMutateFn`), used for both `set_settings`
/// and `patch_settings`.
type SdSettingsMutateFn =
    unsafe extern "C" fn(owner: SdHandle, json_ptr: *const u8, json_len: usize) -> u32;

/// Owner-checked settings reset callback (`SdSettingsResetFn`).
type SdSettingsResetFn = unsafe extern "C" fn(owner: SdHandle) -> u32;

/// Additive per-mod settings table delivered to `SimoderModule_SetSettingsApiV2`.
#[repr(C, packed(4))]
#[derive(Clone, Copy)]
pub(crate) struct SdSettingsApiV2Raw {
    /// Negotiation header (`size`, `version = 1`).
    pub(crate) header: SdHeader,
    /// Host-issued owner of this module generation.
    pub(crate) owner: SdHandle,
    /// Owner-checked settings read callback.
    pub(crate) get_settings: Option<SdSettingsGetFn>,
    /// Owner-checked full-replace settings callback.
    pub(crate) set_settings: Option<SdSettingsMutateFn>,
    /// Owner-checked merge-patch settings callback.
    pub(crate) patch_settings: Option<SdSettingsMutateFn>,
    /// Owner-checked reset-to-defaults callback.
    pub(crate) reset_settings: Option<SdSettingsResetFn>,
}

const _: () = {
    assert!(offset_of!(SdSettingsApiV2Raw, owner) == 8);
    assert!(offset_of!(SdSettingsApiV2Raw, get_settings) == 16);
};

#[cfg(target_pointer_width = "32")]
const _: () = {
    assert!(size_of::<SdSettingsApiV2Raw>() == 32);
    assert!(offset_of!(SdSettingsApiV2Raw, set_settings) == 20);
    assert!(offset_of!(SdSettingsApiV2Raw, patch_settings) == 24);
    assert!(offset_of!(SdSettingsApiV2Raw, reset_settings) == 28);
};

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(size_of::<SdSettingsApiV2Raw>() == 48);
    assert!(offset_of!(SdSettingsApiV2Raw, set_settings) == 24);
    assert!(offset_of!(SdSettingsApiV2Raw, patch_settings) == 32);
    assert!(offset_of!(SdSettingsApiV2Raw, reset_settings) == 40);
};

/// Construct the additive settings table for `owner`.
pub(crate) fn build_settings_api_v2(owner: SdHandle) -> SdSettingsApiV2Raw {
    SdSettingsApiV2Raw {
        header: SdHeader {
            size: size_of::<SdSettingsApiV2Raw>() as u32,
            version: SD_SETTINGS_API_V2_VERSION,
        },
        owner,
        get_settings: Some(host_get_settings),
        set_settings: Some(host_set_settings),
        patch_settings: Some(host_patch_settings),
        reset_settings: Some(host_reset_settings),
    }
}

/// Map a [`simoder_formats::ModSettingsError`] to the closest [`SdResult`] code.
fn map_settings_error(err: &simoder_formats::ModSettingsError) -> SdResult {
    use simoder_formats::ModSettingsError;
    match err {
        ModSettingsError::SizeLimitExceeded { .. } => SdResult::ResourceLimit,
        ModSettingsError::InvalidModId(_)
        | ModSettingsError::PathSafety(_)
        | ModSettingsError::SchemaViolation(_) => SdResult::Invalid,
        ModSettingsError::Format(_) | ModSettingsError::Io(_) => SdResult::OperationFailed,
    }
}

/// Read the active owner's settings as a JSON object.
// SAFETY: Native-module host ABI entry; `out_buf`/`out_len` are null/capacity-checked by the settings writer and `owner` is validated.
unsafe extern "C" fn host_get_settings(
    owner: SdHandle,
    out_buf: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
) -> u32 {
    if out_len.is_null() {
        return SdResult::Invalid as u32;
    }
    // SAFETY: Caller supplied a non-null output length pointer; initialize it before any outcome.
    unsafe { *out_len = 0 };
    let Some((mod_id, data_root)) = owner_settings_identity(owner) else {
        return SdResult::Stale as u32;
    };
    let loaded = match simoder_formats::load_mod_settings(&data_root, &mod_id, None) {
        Ok(loaded) => loaded,
        Err(err) => return map_settings_error(&err) as u32,
    };
    let payload = Value::Object(loaded.values);
    let Ok(bytes) = serde_json::to_vec(&payload) else {
        return SdResult::OperationFailed as u32;
    };
    let cap = out_cap.min(MOD_SETTINGS_MAX_BYTES);
    write_bytes_to_out_buf(&bytes, out_buf, cap, out_len)
}

/// Parse a bounded UTF-8 JSON object payload supplied by a module.
// SAFETY: `json_ptr` points to `json_len` readable bytes for the call, with `json_len` bounded by `MOD_SETTINGS_MAX_BYTES` before slice creation.
unsafe fn parse_settings_object(json_ptr: *const u8, json_len: usize) -> Result<Value, SdResult> {
    if json_len == 0 || json_len > MOD_SETTINGS_MAX_BYTES {
        return Err(SdResult::ResourceLimit);
    }
    if json_ptr.is_null() {
        return Err(SdResult::Invalid);
    }
    // SAFETY: Non-null, bounded JSON bytes for the duration of this call.
    let bytes = unsafe { std::slice::from_raw_parts(json_ptr, json_len) };
    let Ok(text) = std::str::from_utf8(bytes) else {
        return Err(SdResult::Invalid);
    };
    let value: Value = serde_json::from_str(text).map_err(|_| SdResult::Invalid)?;
    if !value.is_object() {
        return Err(SdResult::Invalid);
    }
    Ok(value)
}

/// Replace the active owner's settings with the supplied JSON object.
// SAFETY: Native-module host ABI entry; `json_ptr`/`json_len` are validated and bounded by `parse_settings_object`, and `owner` is validated.
unsafe extern "C" fn host_set_settings(
    owner: SdHandle,
    json_ptr: *const u8,
    json_len: usize,
) -> u32 {
    let Some((mod_id, data_root)) = owner_settings_identity(owner) else {
        return SdResult::Stale as u32;
    };
    // SAFETY: `json_ptr` is the module-supplied payload of `json_len` bytes, bounded before reading.
    let value = match unsafe { parse_settings_object(json_ptr, json_len) } {
        Ok(value) => value,
        Err(code) => return code as u32,
    };
    let Value::Object(map) = value else {
        return SdResult::Invalid as u32;
    };
    let _guard = SETTINGS_MUTATION_LOCK.lock();
    match simoder_formats::save_mod_settings(&data_root, &mod_id, &map, None) {
        Ok(_) => SdResult::Ok as u32,
        Err(err) => map_settings_error(&err) as u32,
    }
}

/// Merge-patch the active owner's settings with the supplied JSON object (`null` removes keys).
// SAFETY: Native-module host ABI entry; `json_ptr`/`json_len` are validated and bounded by `parse_settings_object`, and `owner` is validated.
unsafe extern "C" fn host_patch_settings(
    owner: SdHandle,
    json_ptr: *const u8,
    json_len: usize,
) -> u32 {
    let Some((mod_id, data_root)) = owner_settings_identity(owner) else {
        return SdResult::Stale as u32;
    };
    // SAFETY: `json_ptr` is the module-supplied payload of `json_len` bytes, bounded before reading.
    let value = match unsafe { parse_settings_object(json_ptr, json_len) } {
        Ok(value) => value,
        Err(code) => return code as u32,
    };
    let Value::Object(map) = value else {
        return SdResult::Invalid as u32;
    };
    let _guard = SETTINGS_MUTATION_LOCK.lock();
    match simoder_formats::patch_mod_settings(&data_root, &mod_id, &map, None) {
        Ok(_) => SdResult::Ok as u32,
        Err(err) => map_settings_error(&err) as u32,
    }
}

/// Reset the active owner's settings to defaults.
// SAFETY: Native-module host ABI entry taking only an owner handle; no pointers are dereferenced.
unsafe extern "C" fn host_reset_settings(owner: SdHandle) -> u32 {
    let Some((mod_id, data_root)) = owner_settings_identity(owner) else {
        return SdResult::Stale as u32;
    };
    let _guard = SETTINGS_MUTATION_LOCK.lock();
    match simoder_formats::reset_mod_settings(&data_root, &mod_id) {
        Ok(_) => SdResult::Ok as u32,
        Err(err) => map_settings_error(&err) as u32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native_host_ext::{
        deactivate_native_owner, register_native_owner, settings_api_v2_ptr,
    };
    use std::path::PathBuf;
    use tempfile::tempdir;

    fn register(slot: u32, mod_id: &str, data_root: &std::path::Path) -> SdHandle {
        let owner = SdHandle {
            slot,
            generation: 1,
        };
        register_native_owner(
            owner,
            mod_id,
            data_root.join("mods").join(mod_id),
            data_root,
            PathBuf::from("C:/Games/SimCity"),
        );
        owner
    }

    fn get(api: &SdSettingsApiV2Raw, owner: SdHandle, cap: usize) -> (u32, Vec<u8>) {
        let mut buf = vec![0u8; cap];
        let mut len = 0usize;
        let get_fn = api.get_settings;
        // SAFETY: Local valid buffers and API-owned callback; the table is a valid local copy.
        let code = unsafe {
            (get_fn.expect("get callback"))(owner, buf.as_mut_ptr(), buf.len(), &mut len)
        };
        buf.truncate(len.min(buf.len()));
        (code, buf)
    }

    fn set(api: &SdSettingsApiV2Raw, owner: SdHandle, json: &str) -> u32 {
        let set_fn = api.set_settings;
        // SAFETY: Local valid JSON bytes and API-owned callback.
        unsafe { (set_fn.expect("set callback"))(owner, json.as_ptr(), json.len()) }
    }

    fn patch(api: &SdSettingsApiV2Raw, owner: SdHandle, json: &str) -> u32 {
        let patch_fn = api.patch_settings;
        // SAFETY: Local valid JSON bytes and API-owned callback.
        unsafe { (patch_fn.expect("patch callback"))(owner, json.as_ptr(), json.len()) }
    }

    fn reset(api: &SdSettingsApiV2Raw, owner: SdHandle) -> u32 {
        let reset_fn = api.reset_settings;
        // SAFETY: API-owned callback.
        unsafe { (reset_fn.expect("reset callback"))(owner) }
    }

    #[test]
    fn settings_api_round_trips_get_set_patch_reset() {
        let root = tempdir().unwrap();
        let owner = register(20_001, "test.settings", root.path());
        let ptr = settings_api_v2_ptr(owner).expect("settings table");
        // SAFETY: Stable table allocated with the owner.
        let api = unsafe { *ptr };
        let header = api.header;
        assert_eq!(header.size as usize, size_of::<SdSettingsApiV2Raw>());
        assert_eq!(header.version, SD_SETTINGS_API_V2_VERSION);

        // Empty defaults.
        let (code, body) = get(&api, owner, 4096);
        assert_eq!(code, SdResult::Ok as u32);
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value, serde_json::json!({}));

        // Set then read back.
        assert_eq!(
            set(&api, owner, r#"{"volume":7,"mute":false}"#),
            SdResult::Ok as u32
        );
        let (code, body) = get(&api, owner, 4096);
        assert_eq!(code, SdResult::Ok as u32);
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["volume"], 7);
        assert_eq!(value["mute"], false);

        // BufferSmall sizing then retry.
        let (code, _) = get(&api, owner, 1);
        assert_eq!(code, SdResult::BufferSmall as u32);

        // Patch with null removal.
        assert_eq!(
            patch(&api, owner, r#"{"volume":9,"mute":null}"#),
            SdResult::Ok as u32
        );
        let (code, body) = get(&api, owner, 4096);
        assert_eq!(code, SdResult::Ok as u32);
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["volume"], 9);
        assert!(value.get("mute").is_none());

        // Reset back to defaults.
        assert_eq!(reset(&api, owner), SdResult::Ok as u32);
        let (code, body) = get(&api, owner, 4096);
        assert_eq!(code, SdResult::Ok as u32);
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value, serde_json::json!({}));
        deactivate_native_owner(owner);
    }

    #[test]
    fn settings_api_isolates_two_native_owners() {
        let root = tempdir().unwrap();
        let owner_a = register(20_002, "test.settings.a", root.path());
        let owner_b = register(20_003, "test.settings.b", root.path());
        let api_a = build_settings_api_v2(owner_a);
        let api_b = build_settings_api_v2(owner_b);

        assert_eq!(set(&api_a, owner_a, r#"{"only":"a"}"#), SdResult::Ok as u32);
        assert_eq!(set(&api_b, owner_b, r#"{"only":"b"}"#), SdResult::Ok as u32);

        let (code, body) = get(&api_a, owner_a, 4096);
        assert_eq!(code, SdResult::Ok as u32);
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["only"], "a");

        let (code, body) = get(&api_b, owner_b, 4096);
        assert_eq!(code, SdResult::Ok as u32);
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["only"], "b");

        deactivate_native_owner(owner_a);
        deactivate_native_owner(owner_b);
    }

    #[test]
    fn settings_api_rejects_deactivated_owner_and_preserves_file() {
        let root = tempdir().unwrap();
        let owner = register(20_004, "test.settings.stale", root.path());
        let api = build_settings_api_v2(owner);
        assert_eq!(set(&api, owner, r#"{"keep":1}"#), SdResult::Ok as u32);
        let settings_path = root
            .path()
            .join("mod-settings/test.settings.stale/settings.toon");
        let before = std::fs::read(&settings_path).unwrap();

        deactivate_native_owner(owner);
        let (code, _) = get(&api, owner, 4096);
        assert_eq!(code, SdResult::Stale as u32);
        assert_eq!(set(&api, owner, r#"{"keep":2}"#), SdResult::Stale as u32);
        assert_eq!(patch(&api, owner, r#"{"keep":3}"#), SdResult::Stale as u32);
        assert_eq!(reset(&api, owner), SdResult::Stale as u32);

        let after = std::fs::read(&settings_path).unwrap();
        assert_eq!(before, after);
    }

    #[test]
    fn settings_api_enforces_payload_bounds_and_object_shape() {
        let root = tempdir().unwrap();
        let owner = register(20_005, "test.settings.bounds", root.path());
        let api = build_settings_api_v2(owner);

        let big = format!("{{\"k\":\"{}\"}}", "x".repeat(MOD_SETTINGS_MAX_BYTES));
        assert!(big.len() > MOD_SETTINGS_MAX_BYTES);
        assert_eq!(set(&api, owner, &big), SdResult::ResourceLimit as u32);
        assert_eq!(patch(&api, owner, &big), SdResult::ResourceLimit as u32);

        assert_eq!(set(&api, owner, "[]"), SdResult::Invalid as u32);
        assert_eq!(set(&api, owner, "not json"), SdResult::Invalid as u32);
        assert_eq!(patch(&api, owner, "42"), SdResult::Invalid as u32);

        deactivate_native_owner(owner);
    }
}
