#![allow(unsafe_code)]

//! Additive native-module generic UI-actions table (SdUiActionsApiV1) delivered before PrepareV2.
//!
//! Native modules get the same owner-bound generic action channel as script mods api.uiActions.
//! Requests use a generation-scoped owner key so a retiring generation cannot clear actions owned by
//! a newer generation; the host still never interprets an action identifier.

use std::mem::{offset_of, size_of};

use simoder_mods::{SdHandle, SdHeader, SdResult};
use simoder_scripting::{MAX_UI_ACTION_ID_BYTES, valid_ui_action_id};

use crate::native_host_ext::{active_owner_mod_id, owner_identity, owner_is_accepting_requests};
use crate::proxy_ffi::global_simoder_runtime;

/// Schema version of SdUiActionsApiV1Raw (1).
pub(crate) const SD_UI_ACTIONS_API_V1_VERSION: u32 = 1;
/// Owner-checked set callback (SdUiActionSetFn in Native/host_ext.h).
type SdUiActionSetFn = unsafe extern "C" fn(
    owner: SdHandle,
    action_ptr: *const u8,
    action_len: usize,
    enabled: u32,
) -> u32;
/// Owner-checked get callback (SdUiActionGetFn in Native/host_ext.h).
type SdUiActionGetFn = unsafe extern "C" fn(
    owner: SdHandle,
    action_ptr: *const u8,
    action_len: usize,
    out_enabled: *mut u32,
) -> u32;

/// Additive UI actions table delivered to SimoderModule_SetUiActionsApiV1.
#[repr(C, packed(4))]
#[derive(Clone, Copy)]
pub(crate) struct SdUiActionsApiV1Raw {
    /// Negotiation header (size, version = 1).
    pub(crate) header: SdHeader,
    /// Owner-checked action set callback.
    pub(crate) set: Option<SdUiActionSetFn>,
    /// Owner-checked action state query callback.
    pub(crate) get: Option<SdUiActionGetFn>,
}

const _: () = {
    assert!(offset_of!(SdUiActionsApiV1Raw, set) == 8);
};
#[cfg(target_pointer_width = "32")]
const _: () = {
    assert!(offset_of!(SdUiActionsApiV1Raw, get) == 12);
    assert!(size_of::<SdUiActionsApiV1Raw>() == 16);
};
#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(offset_of!(SdUiActionsApiV1Raw, get) == 16);
    assert!(size_of::<SdUiActionsApiV1Raw>() == 24);
};

/// Construct the additive UI actions table.
pub(crate) fn build_ui_actions_api_v1() -> SdUiActionsApiV1Raw {
    SdUiActionsApiV1Raw {
        header: SdHeader {
            size: size_of::<SdUiActionsApiV1Raw>() as u32,
            version: SD_UI_ACTIONS_API_V1_VERSION,
        },
        set: Some(host_ui_action_set),
        get: Some(host_ui_action_get),
    }
}

/// Generation-scoped owner key shared by native set, state and revocation.
fn native_owner_key(mod_id: &str, generation: u32) -> String {
    format!("{mod_id}#native#{generation}")
}

/// Decode and validate one action identifier from raw bytes into an owned string.
// SAFETY: Caller guarantees ptr is valid for len bytes when non-null; the slice is bounded and UTF-8 validated.
unsafe fn decode_action(ptr: *const u8, len: usize) -> Option<String> {
    if ptr.is_null() || len == 0 || len > MAX_UI_ACTION_ID_BYTES {
        return None;
    }
    // SAFETY: Non-null pointer with bounded length for the duration of this call.
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    let text = std::str::from_utf8(bytes).ok()?;
    valid_ui_action_id(text).then(|| text.to_owned())
}

/// Set or withdraw one generic UI action owned by the calling native generation.
// SAFETY: Native-module host ABI entry; action pointer/length are bounded and validated, and owner is validated as trusted active handle.
unsafe extern "C" fn host_ui_action_set(
    owner: SdHandle,
    action_ptr: *const u8,
    action_len: usize,
    enabled: u32,
) -> u32 {
    if !owner_is_accepting_requests(owner) {
        return SdResult::Stale as u32;
    }
    let Some(mod_id) = active_owner_mod_id(owner) else {
        return SdResult::Stale as u32;
    };
    // SAFETY: Bounded/validated action pointer; decode_action checks null/length/UTF-8/id shape.
    let Some(action) = (unsafe { decode_action(action_ptr, action_len) }) else {
        return SdResult::Invalid as u32;
    };
    let key = native_owner_key(&mod_id, owner.generation);
    global_simoder_runtime().set_mod_ui_action(&key, &action, enabled != 0);
    SdResult::Ok as u32
}

/// Read the aggregate effective state of one generic UI action.
// SAFETY: Native-module host ABI entry; action pointer/length are bounded and validated, and owner is validated as trusted active handle.
unsafe extern "C" fn host_ui_action_get(
    owner: SdHandle,
    action_ptr: *const u8,
    action_len: usize,
    out_enabled: *mut u32,
) -> u32 {
    if out_enabled.is_null() {
        return SdResult::Invalid as u32;
    }
    // SAFETY: Caller supplied a non-null output pointer; initialize before any outcome.
    unsafe { *out_enabled = 0 };
    if !owner_is_accepting_requests(owner) {
        return SdResult::Stale as u32;
    }
    // SAFETY: Bounded/validated action pointer; decode_action checks null/length/UTF-8/id shape.
    let Some(action) = (unsafe { decode_action(action_ptr, action_len) }) else {
        return SdResult::Invalid as u32;
    };
    let enabled = global_simoder_runtime()
        .ui_actions()
        .get(&action)
        .copied()
        .unwrap_or(false);
    // SAFETY: Non-null output pointer validated above.
    unsafe { *out_enabled = u32::from(enabled) };
    SdResult::Ok as u32
}

/// Revoke every generic UI action owned by a retiring native generation.
pub(crate) fn revoke_owner(owner: SdHandle) {
    if let Some((mod_id, generation)) = owner_identity(owner) {
        global_simoder_runtime()
            .revoke_mod_ui_actions(&native_owner_key(&mod_id, generation as u32));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_layout_and_invalid_owner_follow_the_contract() {
        let api = build_ui_actions_api_v1();
        let header = api.header;
        assert_eq!(header.size as usize, size_of::<SdUiActionsApiV1Raw>());
        assert_eq!(header.version, SD_UI_ACTIONS_API_V1_VERSION);
        let set = api.set.expect("set callback");
        let get = api.get.expect("get callback");
        let stale = SdHandle {
            slot: 90_002,
            generation: 1,
        };
        let action = b"panel.open";
        // SAFETY: Local valid buffers; stale owner is rejected before any action data use.
        let set_code = unsafe { set(stale, action.as_ptr(), action.len(), 1) };
        assert_eq!(set_code, SdResult::Stale as u32);
        let mut enabled = 1u32;
        // SAFETY: Local valid buffer/pointer; stale owner is rejected before any action data use.
        let get_code = unsafe { get(stale, action.as_ptr(), action.len(), &mut enabled) };
        assert_eq!(get_code, SdResult::Stale as u32);
        assert_eq!(enabled, 0, "stale get resets output before owner check");
    }

    #[test]
    fn active_owner_set_get_invalid_id_and_quiesce_revocation() {
        let tmp = tempfile::tempdir().expect("temporary directory");
        let root = tmp.path().to_path_buf();
        let data = root.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let owner = SdHandle {
            slot: 90_010,
            generation: 1,
        };
        crate::native_host_ext::register_native_owner(
            owner,
            "mod.api.native",
            root.clone(),
            &data,
            root.clone(),
        );
        let api = build_ui_actions_api_v1();
        let set = api.set.expect("set callback");
        let get = api.get.expect("get callback");
        let action = b"native.panel";
        let mut enabled = 0u32;
        // SAFETY: Local valid buffers and a registered owner; callbacks reject invalid input.
        let set_code = unsafe { set(owner, action.as_ptr(), action.len(), 1) };
        assert_eq!(set_code, SdResult::Ok as u32);
        // SAFETY: Local valid buffer/pointer for a registered owner.
        let get_code = unsafe { get(owner, action.as_ptr(), action.len(), &mut enabled) };
        assert_eq!(get_code, SdResult::Ok as u32);
        assert_eq!(enabled, 1);
        let bad = b"bad id!";
        // SAFETY: Local valid buffer; the callback validates the action id shape.
        let bad_code = unsafe { set(owner, bad.as_ptr(), bad.len(), 1) };
        assert_eq!(bad_code, SdResult::Invalid as u32);

        crate::native_host_ext::mark_native_owner_quiescing(owner);
        // SAFETY: Local valid buffer/pointer; quiescing owner must be rejected.
        let quiesced_set = unsafe { set(owner, action.as_ptr(), action.len(), 1) };
        assert_eq!(quiesced_set, SdResult::Stale as u32);
        // SAFETY: Local valid buffer/pointer; quiescing owner must be rejected.
        let quiesced_get = unsafe { get(owner, action.as_ptr(), action.len(), &mut enabled) };
        assert_eq!(quiesced_get, SdResult::Stale as u32);
        assert!(
            !global_simoder_runtime()
                .ui_actions()
                .contains_key("native.panel")
        );
        crate::native_host_ext::deactivate_native_owner(owner);
    }
}
