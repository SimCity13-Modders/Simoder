#![allow(unsafe_code)]

//! Owner-bound front-end dispatch through the versioned native semantic host.

use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde_json::json;
use simoder_mods::SdResult;

use crate::game_operation_state::{OperationRegistry, OperationScope};
use crate::game_operations::{
    MAX_REQUEST_BYTES, MAX_TIMEOUT_MS, ROUTER, SandboxTarget, ScopedOperation, exit_after_save,
};
use crate::proxy_ffi::global_simoder_runtime;
use crate::win32_frame_capture::{capture_receipt_valid, capture_scoped};
use crate::win32_semantic_abi::{GameOperationPermitRaw, write_bytes_to_out_buf};
use crate::win32_window_dispatch::run_game_operation_job;

static OPERATIONS: OnceLock<Mutex<OperationRegistry>> = OnceLock::new();

/// Keep the controller's callback borrow valid only during the synchronous ABI call.
///
/// The queue can outlive that call after a timeout. Clearing the lease under the same lock used
/// by the checker ensures a late caller cannot touch controller memory or invoke controller code.
struct BorrowedPermit(Arc<Mutex<Option<GameOperationPermitRaw>>>);

impl Drop for BorrowedPermit {
    fn drop(&mut self) {
        self.0.lock().take();
    }
}

fn is_authorized(lease: &Mutex<Option<GameOperationPermitRaw>>) -> bool {
    let active = lease.lock();
    let Some(permit) = *active else { return false };
    global_simoder_runtime().native_owner_active_now(permit.owner)
        && permit
            .check
            .is_some_and(|check| check(permit.context) == SdResult::Ok as u32)
}

/// Dispatch or inspect one named operation. The controller supplies a live authorization callback.
///
/// The operation handle is published before enqueue so it survives a reply or transport error.
pub(crate) extern "C" fn host_scoped_game_operation(
    permit: *const GameOperationPermitRaw,
    request: *const u8,
    request_len: usize,
    out_buf: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
    out_id: *mut u64,
    timeout_ms: u32,
) -> u32 {
    let deadline =
        Instant::now() + Duration::from_millis(u64::from(timeout_ms.min(MAX_TIMEOUT_MS)));
    if permit.is_null()
        || request.is_null()
        || !(1..=MAX_REQUEST_BYTES).contains(&request_len)
        || out_buf.is_null()
        || out_len.is_null()
        || out_id.is_null()
        || timeout_ms == 0
    {
        return SdResult::Invalid as u32;
    }
    // SAFETY: An admitted native module supplies an aligned permit, initialized request bytes,
    // and writable output scalars for the duration of this synchronous call.
    let (permit, request) = unsafe {
        *out_len = 0;
        *out_id = 0;
        (*permit, std::slice::from_raw_parts(request, request_len))
    };
    if permit.scope == 0 || permit.owner.generation == 0 || permit.check.is_none() {
        return SdResult::Invalid as u32;
    }
    let Ok(operation) = serde_json::from_slice::<ScopedOperation>(request) else {
        return SdResult::Invalid as u32;
    };
    let scope = OperationScope {
        owner: permit.owner,
        session: permit.scope,
    };
    let lease = BorrowedPermit(Arc::new(Mutex::new(Some(permit))));
    if !is_authorized(&lease.0) {
        return SdResult::Denied as u32;
    }
    if matches!(operation, ScopedOperation::CaptureFrame { .. }) {
        let Some(capture) = capture_scoped(deadline).filter(|capture| capture.is_current()) else {
            let written = write_bytes_to_out_buf(b"no_frame", out_buf, out_cap, out_len);
            return if written == SdResult::Ok as u32 {
                SdResult::CapabilityUnavailable as u32
            } else {
                written
            };
        };
        if !is_authorized(&lease.0) {
            return SdResult::Denied as u32;
        }
        let written = write_bytes_to_out_buf(capture.response.as_bytes(), out_buf, out_cap, out_len);
        if written == SdResult::Ok as u32 {
            capture.issue(scope);
        }
        return written;
    }
    if let ScopedOperation::CaptureStatus { capture_id } = operation {
        let reply = json!({
            "ok": true,
            "result": {
                "captureId": format!("{capture_id:016x}"),
                "bindingValid": capture_receipt_valid(scope, capture_id)
            }
        });
        return write_bytes_to_out_buf(reply.to_string().as_bytes(), out_buf, out_cap, out_len);
    }
    let registry = OPERATIONS.get_or_init(|| Mutex::new(OperationRegistry::default()));
    if let ScopedOperation::OperationStatus { operation_id } = operation {
        let Some(record) = registry.lock().find(scope, operation_id) else {
            return SdResult::Stale as u32;
        };
        let reply = record.reply(operation_id);
        return write_bytes_to_out_buf(reply.as_bytes(), out_buf, out_cap, out_len);
    }
    let requires_sandbox = operation.requires_sandbox();
    let sandbox = requires_sandbox.then(SandboxTarget::configured).flatten();
    let packet = match operation.router_packet(sandbox) {
        Ok(Some(packet)) => packet,
        Ok(None) => return SdResult::Invalid as u32,
        Err(reason) => {
            let written = write_bytes_to_out_buf(reason.as_bytes(), out_buf, out_cap, out_len);
            return if written == SdResult::Ok as u32 {
                SdResult::Denied as u32
            } else {
                written
            };
        }
    };
    let prepare_save = operation.prepare_exit_save(sandbox);
    let Some((id, record)) = registry.lock().reserve(scope) else {
        return SdResult::ResourceLimit as u32;
    };
    // SAFETY: The caller provides a writable handle slot until this ABI call returns.
    unsafe { *out_id = id.raw() };

    let remaining_ms = deadline
        .saturating_duration_since(Instant::now())
        .as_millis() as u32;
    if remaining_ms == 0 {
        record.cancel_if_queued("Game operation expired before queue admission".into());
        return write_bytes_to_out_buf(record.reply(id).as_bytes(), out_buf, out_cap, out_len);
    }
    let worker_record = Arc::clone(&record);
    let worker_permit = Arc::clone(&lease.0);
    let queued = run_game_operation_job(remaining_ms, move |view| {
        let authorize = || {
            view.is_current()
                && (!requires_sandbox || SandboxTarget::configured() == sandbox)
                && is_authorized(&worker_permit)
        };
        worker_record.run(deadline, authorize, || {
            if let Some(save) = &prepare_save {
                exit_after_save(
                    save,
                    &packet,
                    || Instant::now() < deadline && authorize() && Instant::now() < deadline,
                    |request| view.evaluate(ROUTER, request),
                )
            } else {
                view.evaluate(ROUTER, &packet)
            }
        });
        Ok(String::new())
    });
    if let Err(reason) = queued {
        record.cancel_if_queued(reason);
    }
    let reply = record.reply(id);
    write_bytes_to_out_buf(reply.as_bytes(), out_buf, out_cap, out_len)
}
