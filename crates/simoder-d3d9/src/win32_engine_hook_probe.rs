#![allow(unsafe_code)]

//! Local qualification of the retail x86 save-reader virtual call.
//!
//! The probe only records call entry and exit. It leaves stream objects and worker-thread
//! ownership with the game, and never invokes the script VMs on this native stack.

#[cfg(not(test))]
use std::mem::transmute;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use parking_lot::Mutex;
#[cfg(not(test))]
use simoder_core::{LogLevel, LogSourceType};
#[cfg(not(test))]
use simoder_scripting::NativeHookTarget;
use windows_sys::Win32::Foundation::{GetLastError, SetLastError};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;

#[cfg(not(test))]
use crate::win32_hook_util::snapshot_loaded_module;
#[cfg(not(test))]
use crate::win32_loader::{emit_log, pin_proxy_code};
#[cfg(not(test))]
use crate::win32_pointer_slot::compare_exchange_pointer_slot;

/// Retail dispatcher ABI. ECX is the receiver, six stack words are forwarded, and AL carries
/// the result. The stream and remaining native arguments are opaque to the probe.
type ReadSave =
    unsafe extern "thiscall-unwind" fn(usize, usize, usize, usize, usize, usize, usize) -> u8;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Calls {
    entered: u64,
    returned: u64,
    succeeded: u64,
    last_entry_thread: u32,
    last_return_thread: u32,
}

static ORIGINAL: OnceLock<ReadSave> = OnceLock::new();
static RECORD: AtomicBool = AtomicBool::new(false);
static CALLS: Mutex<Calls> = Mutex::new(Calls {
    entered: 0,
    returned: 0,
    succeeded: 0,
    last_entry_thread: 0,
    last_return_thread: 0,
});
#[cfg(not(test))]
static REPORTED: Mutex<Option<Calls>> = Mutex::new(None);

/// Read the identity of the executing thread.
fn current_thread_id() -> u32 {
    // SAFETY: This Win32 accessor takes no pointers and returns the calling thread ID.
    unsafe { GetCurrentThreadId() }
}

/// Forward every invocation to the original and retain the original Win32 error state.
unsafe extern "thiscall-unwind" fn observe_read_save(
    receiver: usize,
    stream: usize,
    arg2: usize,
    arg3: usize,
    arg4: usize,
    arg5: usize,
    arg6: usize,
) -> u8 {
    let Some(original) = ORIGINAL.get().copied() else {
        return 0;
    };
    if !RECORD.load(Ordering::Acquire) {
        // SAFETY: The installed thunk preserves the receiver and all six unmodified words.
        return unsafe { original(receiver, stream, arg2, arg3, arg4, arg5, arg6) };
    }

    // SAFETY: Read the current thread's error state before any diagnostic work.
    let before = unsafe { GetLastError() };
    {
        let mut calls = CALLS.lock();
        calls.entered = calls.entered.saturating_add(1);
        calls.last_entry_thread = current_thread_id();
    }
    // SAFETY: Restore the entry error state and forward the ABI unchanged to the verified original.
    let result = unsafe {
        SetLastError(before);
        original(receiver, stream, arg2, arg3, arg4, arg5, arg6)
    };
    // SAFETY: Capture the original's error state immediately after returning.
    let after = unsafe { GetLastError() };
    {
        let mut calls = CALLS.lock();
        calls.returned = calls.returned.saturating_add(1);
        calls.succeeded = calls.succeeded.saturating_add(u64::from(result != 0));
        calls.last_return_thread = current_thread_id();
    }
    // SAFETY: Preserve the original's observable result and thread-local error state.
    unsafe { SetLastError(after) };
    result
}

/// Publish the probe once in the verified main executable's vtable.
///
/// The main executable and the explicitly pinned callback are live until process exit.
/// Installation is one-shot. Quiescing the observer leaves forwarding available to
/// calls that may already have loaded the callback address.
#[cfg(not(test))]
pub(crate) fn install(build_sha256: &str) -> Result<(), String> {
    let image = snapshot_loaded_module(None)?;
    let slot = NativeHookTarget::ReadCitySave
        .resolve_candidate(build_sha256, &image.as_view())
        .ok_or("retail save-reader slot or entry did not match the verified snapshot")?;
    let replacement = observe_read_save as *const ();
    if !pin_proxy_code(replacement) {
        return Err("could not pin the save-reader callback module".into());
    }

    // SAFETY: The build, code prefix and original pointer were resolved in the main image.
    // The retail caller passes ECX and six words, consumes AL, and the original pops 24 bytes.
    let original = unsafe { transmute::<usize, ReadSave>(slot.original_va as usize) };
    ORIGINAL
        .set(original)
        .map_err(|_| "save-reader probe was already initialized")?;
    RECORD.store(true, Ordering::Release);
    // SAFETY: The slot is inside the main executable's committed read-only data. The
    // pointer exchange compares the currently loaded target and the callback module is pinned.
    let exchange = unsafe {
        compare_exchange_pointer_slot(
            slot.slot_va as usize,
            slot.original_va as usize,
            replacement as usize,
        )
    };
    match exchange {
        Ok(update)
            if update.previous == slot.original_va as usize && update.protection_restored =>
        {
            Ok(())
        }
        result => {
            stop();
            match result {
                Err(error) => Err(error.into()),
                Ok(update) if !update.protection_restored => Err(
                    "save-reader slot protection could not be restored; any installed callback is forwarding only".into(),
                ),
                Ok(_) => Err("save-reader slot changed before installation".into()),
            }
        }
    }
}

/// Stop recording during shutdown. Leave dispatch and the original valid until exit.
pub(crate) fn stop() {
    RECORD.store(false, Ordering::Release);
}

/// Report new call counts from the existing owning-thread UI tick.
#[cfg(not(test))]
pub(crate) fn report() {
    let calls = *CALLS.lock();
    if calls.entered == 0 {
        return;
    }
    let mut previous = REPORTED.lock();
    if *previous == Some(calls) {
        return;
    }
    *previous = Some(calls);
    drop(previous);
    emit_log(
        LogLevel::Info,
        LogSourceType::Game,
        "simoder.engine.probe",
        &format!(
            "engine.city.read-save entered={} returned={} succeeded={} enter_tid={} return_tid={} report_tid={}",
            calls.entered,
            calls.returned,
            calls.succeeded,
            calls.last_entry_thread,
            calls.last_return_thread,
            current_thread_id()
        ),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fixture that observes the entry error state and returns a distinct error state.
    unsafe extern "thiscall-unwind" fn original(
        receiver: usize,
        stream: usize,
        a: usize,
        b: usize,
        c: usize,
        d: usize,
        e: usize,
    ) -> u8 {
        // SAFETY: These operations are local to the fixture's calling thread.
        unsafe {
            let entry = GetLastError();
            SetLastError(194);
            u8::from(entry == 173 && [receiver, stream, a, b, c, d, e] == [1, 2, 3, 4, 5, 6, 7])
        }
    }

    #[test]
    fn observation_forwards_arguments_and_preserves_last_error() {
        assert!(ORIGINAL.set(original).is_ok());
        RECORD.store(true, Ordering::Release);
        // SAFETY: The installed original is the fixture above, which accepts all seven words.
        let run = || unsafe {
            SetLastError(173);
            let result = observe_read_save(1, 2, 3, 4, 5, 6, 7);
            (result, GetLastError())
        };
        assert_eq!(run(), (1, 194));
        stop();
        assert_eq!(run(), (1, 194));
        let calls = *CALLS.lock();
        assert_eq!((calls.entered, calls.returned, calls.succeeded), (1, 1, 1));
        assert_eq!(calls.last_entry_thread, current_thread_id());
        assert_eq!(calls.last_return_thread, current_thread_id());
    }
}
