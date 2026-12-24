#![allow(unsafe_code)]

//! Additive native-module renderer table (SdRendererApiV1) delivered before PrepareV2.
//!
//! The table is the native counterpart of the script-owned api.renderer capability: bounded JSON
//! requests are dispatched through the same owner-bound host request function used by standalone
//! Luau/JavaScript VMs. Every call validates the active owner, re-checks the live renderer.shader
//! capability, and writes a bounded JSON response.

use std::mem::{offset_of, size_of};

use serde_json::{Value, json};
use simoder_mods::{SdHandle, SdHeader, SdResult};

use crate::native_host_ext::{
    active_owner_mod_id, owner_is_accepting_requests, write_bytes_to_out_buf,
};

/// Schema version of SdRendererApiV1Raw (1).
pub(crate) const SD_RENDERER_API_V1_VERSION: u32 = 1;
/// Maximum accepted renderer method token length.
const MAX_METHOD_BYTES: usize = 32;
/// Maximum accepted renderer request JSON bytes.
const MAX_REQUEST_BYTES: usize = 4096;
/// Maximum renderer response bytes written into a caller buffer.
const MAX_RESPONSE_BYTES: usize = 64 * 1024;

/// Owner-checked renderer request callback (SdRendererRequestFn in Native/host_ext.h).
type SdRendererRequestFn = unsafe extern "C" fn(
    owner: SdHandle,
    method_ptr: *const u8,
    method_len: usize,
    args_ptr: *const u8,
    args_len: usize,
    out_buf: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
) -> u32;

/// Additive renderer table delivered to SimoderModule_SetRendererApiV1.
#[repr(C, packed(4))]
#[derive(Clone, Copy)]
pub(crate) struct SdRendererApiV1Raw {
    /// Negotiation header (size, version = 1).
    pub(crate) header: SdHeader,
    /// Owner-checked renderer request callback.
    pub(crate) request: Option<SdRendererRequestFn>,
}

const _: () = {
    assert!(offset_of!(SdRendererApiV1Raw, request) == 8);
};
#[cfg(target_pointer_width = "32")]
const _: () = assert!(size_of::<SdRendererApiV1Raw>() == 12);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(size_of::<SdRendererApiV1Raw>() == 16);

/// Construct the additive renderer table for owner.
pub(crate) fn build_renderer_api_v1() -> SdRendererApiV1Raw {
    SdRendererApiV1Raw {
        header: SdHeader {
            size: size_of::<SdRendererApiV1Raw>() as u32,
            version: SD_RENDERER_API_V1_VERSION,
        },
        request: Some(host_renderer_request),
    }
}

/// Validate and dispatch one bounded renderer request, then write the JSON response.
// SAFETY: Native-module host ABI entry; method/args pointers are length-bounded and validated before use, and owner is validated as a trusted active module handle.
unsafe extern "C" fn host_renderer_request(
    owner: SdHandle,
    method_ptr: *const u8,
    method_len: usize,
    args_ptr: *const u8,
    args_len: usize,
    out_buf: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
) -> u32 {
    if out_len.is_null() {
        return SdResult::Invalid as u32;
    }
    // SAFETY: Caller supplied a non-null output length pointer; initialize it before any outcome.
    unsafe { *out_len = 0 };
    if !owner_is_accepting_requests(owner) {
        return SdResult::Stale as u32;
    }
    let Some(mod_id) = active_owner_mod_id(owner) else {
        return SdResult::Stale as u32;
    };
    if method_ptr.is_null() || method_len == 0 || method_len > MAX_METHOD_BYTES {
        return SdResult::Invalid as u32;
    }
    // SAFETY: Non-null method pointer with 1..=MAX_METHOD_BYTES bytes for the duration of this call.
    let method_bytes = unsafe { std::slice::from_raw_parts(method_ptr, method_len) };
    let Ok(method) = std::str::from_utf8(method_bytes) else {
        return SdResult::Invalid as u32;
    };
    if args_len > MAX_REQUEST_BYTES || (args_len > 0 && args_ptr.is_null()) {
        return SdResult::Invalid as u32;
    }
    let args: Value = if args_len == 0 {
        json!({})
    } else {
        // SAFETY: Non-null, bounded args bytes for the duration of this call.
        let bytes = unsafe { std::slice::from_raw_parts(args_ptr, args_len) };
        let Ok(text) = std::str::from_utf8(bytes) else {
            return SdResult::Invalid as u32;
        };
        match serde_json::from_str::<Value>(text) {
            Ok(value) if value.is_object() => value,
            _ => return SdResult::Invalid as u32,
        }
    };
    if !crate::renderer_bridge::runtime::mod_has_renderer_capability(&mod_id) {
        return SdResult::Denied as u32;
    }
    let payload = match crate::script_host_api::renderer_request(&mod_id, method, &args) {
        Ok(value) => value,
        Err(error) if error.contains("renderer.shader") => return SdResult::Denied as u32,
        Err(_) => return SdResult::OperationFailed as u32,
    };
    let Ok(bytes) = serde_json::to_vec(&payload) else {
        return SdResult::OperationFailed as u32;
    };
    let cap = out_cap.min(MAX_RESPONSE_BYTES);
    write_bytes_to_out_buf(&bytes, out_buf, cap, out_len)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_layout_and_stale_owner_follow_the_contract() {
        let api = build_renderer_api_v1();
        let header = api.header;
        assert_eq!(header.size as usize, size_of::<SdRendererApiV1Raw>());
        assert_eq!(header.version, SD_RENDERER_API_V1_VERSION);
        let request = api.request.expect("request callback");
        let mut out = [0u8; 64];
        let mut len = 0usize;
        let stale = SdHandle {
            slot: 90_001,
            generation: 1,
        };
        // SAFETY: Local valid buffers; stale owner is checked before any request data dereference.
        let code = unsafe {
            request(
                stale,
                b"status".as_ptr(),
                b"status".len(),
                std::ptr::null(),
                0,
                out.as_mut_ptr(),
                out.len(),
                &mut len,
            )
        };
        assert_eq!(code, SdResult::Stale as u32);
        assert_eq!(len, 0);
    }

    #[test]
    fn active_owner_without_capability_is_denied() {
        let tmp = tempfile::tempdir().expect("temporary directory");
        let root = tmp.path().to_path_buf();
        let data = root.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let owner = SdHandle {
            slot: 90_011,
            generation: 1,
        };
        crate::native_host_ext::register_native_owner(
            owner,
            "mod.api.native.renderer",
            root.clone(),
            &data,
            root.clone(),
        );
        let api = build_renderer_api_v1();
        let request = api.request.expect("request callback");
        let mut out = [0u8; 64];
        let mut len = 0usize;
        // SAFETY: Local valid buffers and a registered owner; the callback validates every input.
        let code = unsafe {
            request(
                owner,
                b"status".as_ptr(),
                b"status".len(),
                std::ptr::null(),
                0,
                out.as_mut_ptr(),
                out.len(),
                &mut len,
            )
        };
        assert_eq!(code, SdResult::Denied as u32);
        crate::native_host_ext::deactivate_native_owner(owner);
    }
}
