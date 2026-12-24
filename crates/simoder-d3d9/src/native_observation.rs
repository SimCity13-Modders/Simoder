#![allow(unsafe_code)]

//! Additive read-only observation table (`SdObservationApiV2`) and owner-checked callback.
//!
//! The table is delivered through the optional `SimoderModule_SetObservationApiV2` export before
//! `PrepareV2`; it does not alter `SdHostApiV2` or [`SdHostExtV2`](super::native_host_ext).
//! Requests are bounded JSON, responses are bounded JSON, and every call checks that the supplied
//! owner is a registered, active native owner before touching host data.

use std::mem::{offset_of, size_of};

use serde_json::{Value, json};
use simoder_mods::{SdHandle, SdHeader, SdResult};

use crate::diagnostics_observation::{self, ObservationError, limits};
use crate::native_host_ext::{owner_is_active, owner_logs_dir, write_bytes_to_out_buf};

/// Schema version of [`SdObservationApiV2Raw`] (`1`).
pub(crate) const SD_OBSERVATION_API_V2_VERSION: u32 = 1;
/// Maximum accepted observation kind token length.
const MAX_KIND_BYTES: usize = 32;

/// Owner-checked read-only observation callback (`SdObserveFn` in `Native/host_ext.h`).
type SdObserveFn = unsafe extern "C" fn(
    owner: SdHandle,
    kind_ptr: *const u8,
    kind_len: usize,
    request_ptr: *const u8,
    request_len: usize,
    out_buf: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
) -> u32;

/// Additive observation table delivered to `SimoderModule_SetObservationApiV2`.
#[repr(C, packed(4))]
#[derive(Clone, Copy)]
pub(crate) struct SdObservationApiV2Raw {
    /// Negotiation header (`size`, `version = 1`).
    pub(crate) header: SdHeader,
    /// Host-issued owner of this module generation.
    pub(crate) owner: SdHandle,
    /// Owner-checked observation callback.
    pub(crate) observe: Option<SdObserveFn>,
}

const _: () = {
    assert!(offset_of!(SdObservationApiV2Raw, owner) == 8);
    assert!(offset_of!(SdObservationApiV2Raw, observe) == 16);
};

#[cfg(target_pointer_width = "32")]
const _: () = assert!(size_of::<SdObservationApiV2Raw>() == 20);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(size_of::<SdObservationApiV2Raw>() == 24);

/// Construct the additive observation table for `owner`.
pub(crate) fn build_observation_api_v2(owner: SdHandle) -> SdObservationApiV2Raw {
    SdObservationApiV2Raw {
        header: SdHeader {
            size: size_of::<SdObservationApiV2Raw>() as u32,
            version: SD_OBSERVATION_API_V2_VERSION,
        },
        owner,
        observe: Some(host_observe),
    }
}

/// Whether `token` is a valid observation kind shape (`[a-z0-9-]{1,32}`).
fn valid_kind_bytes(token: &[u8]) -> bool {
    !token.is_empty()
        && token.len() <= MAX_KIND_BYTES
        && token
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
}

/// Validate and decode the owner-checked request, then write the bounded JSON response.
///
/// `owner` is validated only as a registered active (or admitted/accepting) owner: it is a trusted
/// module identifier, not a capability bound to this table delivery. The module must pass its own
/// handle (see the ABI contract's trusted-owner caveat); native code is trusted and unsandboxed.
// SAFETY: Native-module host ABI entry; `kind_ptr`/`kind_len` and output pointers are length-bounded and validated before use, and `owner` is validated as a trusted module handle.
unsafe extern "C" fn host_observe(
    owner: SdHandle,
    kind_ptr: *const u8,
    kind_len: usize,
    request_ptr: *const u8,
    request_len: usize,
    out_buf: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
) -> u32 {
    if out_len.is_null() {
        return SdResult::Invalid as u32;
    }
    // SAFETY: Caller supplied a non-null output length pointer; initialize it before any outcome.
    unsafe { *out_len = 0 };
    if !owner_is_active(owner) {
        return SdResult::Stale as u32;
    }
    if kind_ptr.is_null() || kind_len == 0 || kind_len > MAX_KIND_BYTES {
        return SdResult::Invalid as u32;
    }
    // SAFETY: Non-null kind pointer with 1..=MAX_KIND_BYTES bytes for the duration of this call.
    if !valid_kind_bytes(unsafe { std::slice::from_raw_parts(kind_ptr, kind_len) }) {
        return SdResult::Invalid as u32;
    }
    let bounds = limits();
    if request_len > bounds.max_request_bytes {
        return SdResult::ResourceLimit as u32;
    }
    if request_len > 0 && request_ptr.is_null() {
        return SdResult::Invalid as u32;
    }
    // SAFETY: Non-null, validated kind bytes for the duration of this call.
    let kind_bytes = unsafe { std::slice::from_raw_parts(kind_ptr, kind_len) };
    let Ok(kind) = std::str::from_utf8(kind_bytes) else {
        return SdResult::Invalid as u32;
    };
    let request: Value = if request_len == 0 {
        json!({})
    } else {
        // SAFETY: Non-null, bounded request bytes for the duration of this call.
        let bytes = unsafe { std::slice::from_raw_parts(request_ptr, request_len) };
        let Ok(text) = std::str::from_utf8(bytes) else {
            return SdResult::Invalid as u32;
        };
        match serde_json::from_str::<Value>(text) {
            Ok(value) => value,
            Err(_) => return SdResult::Invalid as u32,
        }
    };
    let Some(logs_dir) = owner_logs_dir(owner) else {
        return SdResult::Stale as u32;
    };
    let payload = match diagnostics_observation::snapshot(kind, &request, &logs_dir) {
        Ok(value) => value,
        Err(ObservationError::Invalid(_)) => return SdResult::Invalid as u32,
        Err(ObservationError::OperationFailed(_)) => return SdResult::OperationFailed as u32,
    };
    let Ok(bytes) = serde_json::to_vec(&payload) else {
        return SdResult::OperationFailed as u32;
    };
    // Bound the response even when a caller supplies a larger buffer.
    let cap = out_cap.min(bounds.max_response_bytes);
    write_bytes_to_out_buf(&bytes, out_buf, cap, out_len)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagnostics_observation::{
        MAX_OBSERVATION_REQUEST_BYTES, MAX_OBSERVATION_RESPONSE_BYTES,
    };
    use crate::native_host_ext::{
        deactivate_native_owner, observation_api_v2_ptr, register_native_owner,
    };
    use std::path::PathBuf;
    use tempfile::tempdir;

    fn register(slot: u32, data_root: &std::path::Path) -> SdHandle {
        let owner = SdHandle {
            slot,
            generation: 1,
        };
        register_native_owner(
            owner,
            "test.observation",
            data_root.join("mods/test.observation"),
            data_root,
            PathBuf::from("C:/Games/SimCity"),
        );
        owner
    }

    fn observe(
        api: &SdObservationApiV2Raw,
        owner: SdHandle,
        kind: &str,
        request: &str,
        cap: usize,
    ) -> (u32, Vec<u8>) {
        let mut buf = vec![0u8; cap];
        let mut len = 0usize;
        let observe = api.observe;
        // SAFETY: Local valid buffers and API-owned callback; the table is a valid local copy.
        let code = unsafe {
            (observe.expect("observe callback"))(
                owner,
                kind.as_ptr(),
                kind.len(),
                request.as_ptr(),
                request.len(),
                buf.as_mut_ptr(),
                buf.len(),
                &mut len,
            )
        };
        buf.truncate(len.min(buf.len()));
        (code, buf)
    }

    #[test]
    fn table_layout_and_owner_check_follow_the_contract() {
        let owner = SdHandle {
            slot: 10_001,
            generation: 1,
        };
        let api = build_observation_api_v2(owner);
        assert_eq!(api.owner, owner);
        let header = api.header;
        assert_eq!(header.size as usize, size_of::<SdObservationApiV2Raw>());
        assert_eq!(header.version, SD_OBSERVATION_API_V2_VERSION);
        let observe_cb = api.observe;
        assert!(observe_cb.is_some());
        // Unregistered owner is stale before any pointer dereference of request data.
        let (code, _) = observe(
            &api,
            SdHandle {
                slot: 10_002,
                generation: 1,
            },
            "host-status",
            "{}",
            1024,
        );
        assert_eq!(code, SdResult::Stale as u32);
    }

    #[test]
    fn observation_api_serves_host_region_and_logs_with_owner_paths() {
        let root = tempdir().unwrap();
        let owner = register(10_003, root.path());
        let logs = root.path().join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(
            logs.join("sc13modloader.log"),
            "[LOADER] [simoder.region] [INFO] region-load ready\n",
        )
        .unwrap();
        let ptr = observation_api_v2_ptr(owner).expect("observation table");
        // SAFETY: Stable table allocated with the owner.
        let api = unsafe { *ptr };
        let (code, body) = observe(&api, owner, "host-status", "{}", 8192);
        assert_eq!(code, SdResult::Ok as u32);
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["available"], true);
        assert_eq!(value["observation"]["apiVersion"], 1);
        let (code, body) = observe(&api, owner, "region-load", "{}", 8192);
        assert_eq!(code, SdResult::Ok as u32);
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["capacity"], 32);
        let (code, body) = observe(&api, owner, "logs", "{\"contains\":\"ready\"}", 8192);
        assert_eq!(code, SdResult::Ok as u32);
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["available"], true);
        assert_eq!(value["matched"], 1);
        deactivate_native_owner(owner);
        let (code, _) = observe(&api, owner, "host-status", "{}", 1024);
        assert_eq!(code, SdResult::Stale as u32);
    }

    #[test]
    fn observation_api_enforces_kind_request_and_buffer_bounds() {
        let root = tempdir().unwrap();
        let owner = register(10_004, root.path());
        let api = build_observation_api_v2(owner);
        for kind in ["", "UPPER", "bad kind", "unknown"] {
            let (code, _) = observe(&api, owner, kind, "{}", 4096);
            assert_eq!(code, SdResult::Invalid as u32, "kind {kind:?}");
        }
        let (code, _) = observe(&api, owner, "host-status", "[]", 4096);
        assert_eq!(code, SdResult::Invalid as u32);
        let (code, _) = observe(&api, owner, "host-status", "{\"extra\":1}", 4096);
        assert_eq!(code, SdResult::Invalid as u32);
        let big = " ".repeat(MAX_OBSERVATION_REQUEST_BYTES + 1);
        let (code, _) = observe(&api, owner, "host-status", &big, 4096);
        assert_eq!(code, SdResult::ResourceLimit as u32);
        let (code, body) = observe(&api, owner, "host-status", "{}", 1);
        assert_eq!(code, SdResult::BufferSmall as u32);
        assert!(body.len() <= 1); // truncated to available cap; required length was written to out_len
        // Huge caller buffer still bounds the response to the documented maximum.
        let (code, _) = observe(
            &api,
            owner,
            "host-status",
            "{}",
            MAX_OBSERVATION_RESPONSE_BYTES + 1,
        );
        assert_eq!(code, SdResult::Ok as u32);
        deactivate_native_owner(owner);
    }

    #[test]
    fn observation_api_logs_with_escaped_text_fits_the_observation_response_bound() {
        let root = tempdir().unwrap();
        let owner = register(10_005, root.path());
        let logs = root.path().join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        // 200 lines x 1024 chars of control char, quote, backslash and emoji: raw bytes are
        // moderate, but JSON escaping would exceed 256 KiB without the serialized budget.
        let body = "\u{0001}\"\\😀".repeat(256);
        assert_eq!(body.chars().count(), 1024);
        let mut content = String::new();
        for index in 0..200 {
            content.push_str(&format!(
                "[LOADER] [simoder.region] [INFO] escaped-{index} {body}\n"
            ));
        }
        std::fs::write(logs.join("sc13modloader.log"), content).unwrap();
        let api = build_observation_api_v2(owner);
        let (code, bytes) = observe(
            &api,
            owner,
            "logs",
            r#"{"limit":200}"#,
            MAX_OBSERVATION_RESPONSE_BYTES,
        );
        assert_eq!(
            code,
            SdResult::Ok as u32,
            "escaped logs must not exceed the response buffer"
        );
        assert!(bytes.len() <= MAX_OBSERVATION_RESPONSE_BYTES);
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["matched"], 200);
        let returned = value["returned"].as_u64().unwrap();
        assert!(returned > 0 && returned < 200, "returned {returned}");
        assert_eq!(value["truncated"], true);
        assert_eq!(value["lines"].as_array().unwrap().len() as u64, returned);
        assert!(
            value["lines"]
                .as_array()
                .unwrap()
                .last()
                .unwrap()
                .as_str()
                .unwrap()
                .contains("escaped-199")
        );
        assert!(!bytes.contains(&0x01));
        deactivate_native_owner(owner);
    }

    #[test]
    fn observation_limits_are_configurable_and_large_requests_succeed() {
        use crate::diagnostics_observation::{
            MAX_OBSERVATION_REQUEST_SAFETY_BYTES, MAX_OBSERVATION_RESPONSE_SAFETY_BYTES,
            MIN_OBSERVATION_REQUEST_BYTES, MIN_OBSERVATION_RESPONSE_BYTES, ObservationLimits,
        };
        let custom = ObservationLimits::from_values(Some("32768"), Some("1048576"));
        assert_eq!(custom.max_request_bytes, 32_768);
        assert_eq!(custom.max_response_bytes, 1_048_576);
        let clamped = ObservationLimits::from_values(Some("0"), Some("999999999"));
        assert_eq!(clamped.max_request_bytes, MIN_OBSERVATION_REQUEST_BYTES);
        assert_eq!(
            clamped.max_response_bytes,
            MAX_OBSERVATION_RESPONSE_SAFETY_BYTES
        );
        let huge = ObservationLimits::from_values(Some("999999999"), Some("1"));
        assert_eq!(huge.max_request_bytes, MAX_OBSERVATION_REQUEST_SAFETY_BYTES);
        assert_eq!(huge.max_response_bytes, MIN_OBSERVATION_RESPONSE_BYTES);
        let defaults = ObservationLimits::from_values(None, None);
        assert_eq!(defaults.max_request_bytes, MAX_OBSERVATION_REQUEST_BYTES);
        assert_eq!(defaults.max_response_bytes, MAX_OBSERVATION_RESPONSE_BYTES);

        // A request larger than the old 8 KiB cap is accepted under the raised default.
        let root = tempdir().unwrap();
        let owner = register(10_006, root.path());
        let api = build_observation_api_v2(owner);
        let request = format!("{} {{}}", " ".repeat(32 * 1024));
        assert!(request.len() > 8 * 1024);
        let (code, body) = observe(&api, owner, "host-status", &request, 8192);
        assert_eq!(code, SdResult::Ok as u32);
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            value["observation"]["maxRequestBytes"],
            MAX_OBSERVATION_REQUEST_BYTES as u64
        );
        deactivate_native_owner(owner);
    }
}
