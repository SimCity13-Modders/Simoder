#![allow(unsafe_code)]

//! Audited Win32 vtable hook for `EAWebKitClient::DebugLog` (`vtable[3]` / `+0x0C`).
//!
//! Resolves `gEAWebKitClient` dynamically from the loaded `EAWebKit.dll` via
//! [`crate::eawebkit_debuglog_resolver::resolve_eawebkit_client_global`] (String-XREF
//! anchor, zero hardcoded RVAs), verifies the live `EAWebKitClient` vtable pointer,
//! and atomically swaps only the 4-byte `DebugLog` slot (`+0x0C`) while preserving
//! `GetLastError()`, chaining to the original slot, and restoring on shutdown.
//!
//! # Hot-path contract
//!
//! The hook runs on the game thread for every EAWebKit debug line, so the log pipeline is
//! published into a process-lifetime [`OnceLock`] and read lock-free (no global `Mutex`, no `Arc`
//! clone per line). A message first passes the reentrancy guard and an atomic capture gate: when
//! the hook is disassembled or the bounded log queue is full (`DiagnosticLogPipeline::is_full`),
//! the remote text is never read and no message string is formatted. Accepted lines are read into a
//! bounded stack buffer and handed to the existing pipeline, which keeps truncation, redaction and
//! queue semantics unchanged. Atomic counters summarize what the hook saw for diagnostics/tests.

use std::sync::Arc;
#[cfg(any(test, target_arch = "x86"))]
use std::sync::OnceLock;
#[cfg(any(test, target_arch = "x86"))]
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use simoder_core::DiagnosticLogPipeline;
#[cfg(any(test, target_arch = "x86"))]
use simoder_core::{LogLevel, LogSourceType};

/// Maximum bytes read from one `EaWebKitDebugLogInfo::mp_log_text` before NUL handling.
#[cfg(all(windows, target_arch = "x86", not(test)))]
const MAX_DEBUGLOG_BYTES: usize = 4096;
/// `EaWebKitDebugLogInfo::m_type` value for JavaScript console lines (`EAWebKit::Console`).
#[cfg(any(test, target_arch = "x86"))]
const EAWEBKIT_DEBUGLOG_TYPE_JAVASCRIPT: i32 = 1;

/// Snapshot of the hook's online counters.
#[cfg(any(test, target_arch = "x86"))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct DebugLogCounters {
    /// Intercepted messages that passed the reentrancy guard and reached the capture gate.
    pub(crate) messages: u64,
    /// Messages accepted by the bounded pipeline queue.
    pub(crate) queued: u64,
    /// Messages skipped because the hook was not installed/enabled or had no published pipeline.
    pub(crate) disabled: u64,
    /// Messages skipped because the bounded queue was already full (gate or push race).
    pub(crate) queue_full: u64,
    /// Hook entries skipped because the same thread was already inside the capture path.
    pub(crate) reentrant: u64,
    /// Messages whose info struct/text pointer was null or unreadable.
    pub(crate) unreadable: u64,
    /// Messages that became empty after trimming trailing CR/LF.
    pub(crate) empty: u64,
}

/// Atomic field set backing [`DebugLogCounters`].
#[cfg(any(test, target_arch = "x86"))]
#[derive(Default)]
struct AtomicDebugLogCounters {
    messages: AtomicU64,
    queued: AtomicU64,
    disabled: AtomicU64,
    queue_full: AtomicU64,
    reentrant: AtomicU64,
    unreadable: AtomicU64,
    empty: AtomicU64,
}

#[cfg(any(test, target_arch = "x86"))]
impl AtomicDebugLogCounters {
    /// Build zeroed counters for a process-lifetime static.
    const fn new() -> Self {
        Self {
            messages: AtomicU64::new(0),
            queued: AtomicU64::new(0),
            disabled: AtomicU64::new(0),
            queue_full: AtomicU64::new(0),
            reentrant: AtomicU64::new(0),
            unreadable: AtomicU64::new(0),
            empty: AtomicU64::new(0),
        }
    }

    /// Load a consistent-enough diagnostic snapshot of all counters.
    fn snapshot(&self) -> DebugLogCounters {
        DebugLogCounters {
            messages: self.messages.load(Ordering::Relaxed),
            queued: self.queued.load(Ordering::Relaxed),
            disabled: self.disabled.load(Ordering::Relaxed),
            queue_full: self.queue_full.load(Ordering::Relaxed),
            reentrant: self.reentrant.load(Ordering::Relaxed),
            unreadable: self.unreadable.load(Ordering::Relaxed),
            empty: self.empty.load(Ordering::Relaxed),
        }
    }
}

/// Result of the lock-free capture gate: either a pipeline ready to accept a message, or the
/// reason to skip the remote read entirely.
#[cfg(any(test, target_arch = "x86"))]
enum CaptureGate<'a> {
    /// The pipeline has room and the hook is enabled; read and record the message.
    Ready(&'a DiagnosticLogPipeline),
    /// The hook is not installed/enabled or no pipeline has been published.
    Disabled,
    /// The bounded queue is full, so the message would be dropped by `push` anyway.
    QueueFull,
}

/// Lock-free publisher and fast-path gate for the EAWebKit debug-log hook.
#[cfg(any(test, target_arch = "x86"))]
struct DebugLogPublisher {
    pipeline: OnceLock<Arc<DiagnosticLogPipeline>>,
    enabled: AtomicBool,
    counters: AtomicDebugLogCounters,
}

#[cfg(any(test, target_arch = "x86"))]
impl DebugLogPublisher {
    /// Build an empty, disabled publisher.
    const fn new() -> Self {
        Self {
            pipeline: OnceLock::new(),
            enabled: AtomicBool::new(false),
            counters: AtomicDebugLogCounters::new(),
        }
    }

    /// Bind the process-lifetime log pipeline and enable capture.
    ///
    /// Returns `Err` when a different pipeline was already bound; the pipeline is never dropped so
    /// lock-free readers can hold a reference across concurrent uninstall/reinstall.
    fn publish(&self, pipeline: Arc<DiagnosticLogPipeline>) -> Result<(), String> {
        match self.pipeline.get() {
            Some(existing) => {
                if !Arc::ptr_eq(existing, &pipeline) {
                    return Err(
                        "EAWebKit debug-log hook is already bound to a different log pipeline"
                            .to_string(),
                    );
                }
            }
            None => {
                let candidate = Arc::clone(&pipeline);
                if self.pipeline.set(candidate).is_err() {
                    let Some(existing) = self.pipeline.get() else {
                        return Err("EAWebKit debug-log pipeline publication failed".to_string());
                    };
                    if !Arc::ptr_eq(existing, &pipeline) {
                        return Err(
                            "EAWebKit debug-log hook is already bound to a different log pipeline"
                                .to_string(),
                        );
                    }
                }
            }
        }
        self.enabled.store(true, Ordering::Release);
        Ok(())
    }

    /// Disable capture without dropping the published pipeline (vtable restoration still gates it).
    fn disarm(&self) {
        self.enabled.store(false, Ordering::Release);
    }

    /// Take the lock-free capture decision, updating the gate counters.
    fn capture_gate(&self) -> CaptureGate<'_> {
        self.counters.messages.fetch_add(1, Ordering::Relaxed);
        if !self.enabled.load(Ordering::Acquire) {
            self.counters.disabled.fetch_add(1, Ordering::Relaxed);
            return CaptureGate::Disabled;
        }
        let Some(pipeline) = self.pipeline.get() else {
            self.counters.disabled.fetch_add(1, Ordering::Relaxed);
            return CaptureGate::Disabled;
        };
        if pipeline.is_full() {
            self.counters.queue_full.fetch_add(1, Ordering::Relaxed);
            return CaptureGate::QueueFull;
        }
        CaptureGate::Ready(pipeline)
    }

    /// Record that a reentrant hook entry was skipped.
    fn note_reentrant(&self) {
        self.counters.reentrant.fetch_add(1, Ordering::Relaxed);
    }

    /// Record that an info struct or remote text pointer could not be read.
    fn note_unreadable(&self) {
        self.counters.unreadable.fetch_add(1, Ordering::Relaxed);
    }

    /// Classify and queue one accepted debug-log line, preserving the existing trim/level/source
    /// mapping and delegating truncation, redaction and queueing to `DiagnosticLogPipeline::push`.
    fn record(
        &self,
        pipeline: &DiagnosticLogPipeline,
        m_type: i32,
        raw_text: &str,
        timestamp_ms: u64,
        thread_id: u32,
    ) -> bool {
        let trimmed = raw_text.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            self.counters.empty.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        let level = classify_level(trimmed);
        let source = classify_source(m_type);
        let accepted = pipeline.push(
            timestamp_ms,
            LogSourceType::Game,
            source,
            level,
            thread_id,
            trimmed,
        );
        if accepted {
            self.counters.queued.fetch_add(1, Ordering::Relaxed);
        } else {
            self.counters.queue_full.fetch_add(1, Ordering::Relaxed);
        }
        accepted
    }

    /// Read the current counter snapshot.
    fn snapshot(&self) -> DebugLogCounters {
        self.counters.snapshot()
    }
}

/// Map a trimmed EAWebKit debug-log line to the existing severity convention.
#[cfg(any(test, target_arch = "x86"))]
fn classify_level(trimmed: &str) -> LogLevel {
    if trimmed.starts_with("JSError:") {
        LogLevel::Error
    } else if trimmed.starts_with("JSWarning:") {
        LogLevel::Warning
    } else {
        LogLevel::Info
    }
}

/// Map `EaWebKitDebugLogInfo::m_type` to the existing source label.
#[cfg(any(test, target_arch = "x86"))]
fn classify_source(m_type: i32) -> &'static str {
    if m_type == EAWEBKIT_DEBUGLOG_TYPE_JAVASCRIPT {
        "EAWebKit::Console"
    } else {
        "EAWebKit::DebugLog"
    }
}

#[cfg(all(windows, not(test), not(target_arch = "x86")))]
/// Install the `EAWebKitClient::DebugLog` vtable hook on 32-bit `x86` Windows builds.
///
/// Returns `Ok(true)` when newly installed, `Ok(false)` when already installed, or `Err(reason)` if
/// `EAWebKit.dll` or `gEAWebKitClient` is not ready or fails validation. This stub covers host builds
/// and unit tests where the x86 vtable hook is not compiled.
pub(crate) fn install_eawebkit_debuglog_hook(
    _pipeline: Arc<DiagnosticLogPipeline>,
) -> Result<bool, String> {
    Ok(false)
}

#[cfg(all(windows, not(test), not(target_arch = "x86")))]
/// Restore the original `EAWebKitClient::DebugLog` vtable slot if patched (no-op on host builds).
pub(crate) fn uninstall_eawebkit_debuglog_hook() {}

#[cfg(all(windows, target_arch = "x86", not(test)))]
mod x86_impl {
    use std::cell::Cell;
    use std::ffi::c_void;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use parking_lot::Mutex;
    use simoder_core::DiagnosticLogPipeline;
    use simoder_crash::EAWEBKIT_CLIENT_DEBUGLOG_VTABLE_OFFSET;
    use windows_sys::Win32::Foundation::{GetLastError, SetLastError};
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    use super::{CaptureGate, DebugLogPublisher, MAX_DEBUGLOG_BYTES};
    use crate::config::MIN_VALID_USER_ADDRESS;
    use crate::pe::resolve_eawebkit_client_global;
    use crate::win32_console::{current_thread_id, unix_time_ms};
    use crate::win32_cstr::terminated_len;
    use crate::win32_hook_util::{
        patch_pointer_slot, read_bytes_exact, read_struct, snapshot_loaded_module,
    };

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct EaWebKitDebugLogInfo {
        mp_view: usize,
        mp_user_data: usize,
        mp_log_text: *const u8,
        m_type: i32,
    }

    // Game/EAWebKit ABI payload crossing the hooked vtable call; size pinned per target width.
    #[cfg(target_pointer_width = "32")]
    const _: () = assert!(std::mem::size_of::<EaWebKitDebugLogInfo>() == 16);
    #[cfg(target_pointer_width = "64")]
    const _: () = assert!(std::mem::size_of::<EaWebKitDebugLogInfo>() == 32);

    type FnDebugLog = unsafe extern "thiscall" fn(*mut c_void, *const EaWebKitDebugLogInfo);

    static DEBUGLOG_PUBLISHER: DebugLogPublisher = DebugLogPublisher::new();
    static PATCHED_VTABLE_SLOT: Mutex<Option<(usize, usize)>> = Mutex::new(None);
    static ORIG_DEBUGLOG_FN: AtomicUsize = AtomicUsize::new(0);

    thread_local! {
        static IN_DEBUGLOG: Cell<bool> = const { Cell::new(false) };
    }

    /// Read a bounded NUL-terminated engine string into `buf` without a heap allocation.
    ///
    /// Uses the same partial-read acceptance rule as [`crate::win32_hook_util::read_remote_cstr`]
    /// ([`terminated_len`]); returns the valid prefix length or `None` when unreadable/unbounded.
    fn read_debuglog_bytes(addr: usize, buf: &mut [u8]) -> Option<usize> {
        if addr < MIN_VALID_USER_ADDRESS as usize || buf.is_empty() {
            return None;
        }
        let mut read_len = 0usize;
        // SAFETY: `buf` has `buf.len()` writable bytes, `ReadProcessMemory` writes at most that many
        // into the current process, and `GetCurrentProcess()` is a pseudo-handle needing no cleanup.
        let ok = unsafe {
            ReadProcessMemory(
                GetCurrentProcess(),
                addr as *const c_void,
                buf.as_mut_ptr() as *mut c_void,
                buf.len(),
                &mut read_len,
            )
        };
        terminated_len(buf, read_len, ok != 0)
    }

    // SAFETY: `thiscall` replacement for the EAWebKit debug-log method invoked with a live `this` and `info_ptr`; the body reads only bounded fields after validating pointers.
    unsafe extern "thiscall" fn hook_eawebkit_debuglog(
        this: *mut c_void,
        info_ptr: *const EaWebKitDebugLogInfo,
    ) {
        // SAFETY: Preserves caller `GetLastError()`, chains to the original `DebugLog` slot,
        // guards against re-entrancy, and reads `EaWebKitDebugLogInfo` + text via checked
        // `ReadProcessMemory` into a bounded stack buffer.
        unsafe {
            let saved_err = GetLastError();
            let orig_addr = ORIG_DEBUGLOG_FN.load(Ordering::Acquire);
            if orig_addr != 0 {
                let orig: FnDebugLog = std::mem::transmute(orig_addr);
                orig(this, info_ptr);
            }

            let entered = IN_DEBUGLOG.with(|flag| {
                if flag.get() {
                    false
                } else {
                    flag.set(true);
                    true
                }
            });

            if !entered {
                DEBUGLOG_PUBLISHER.note_reentrant();
            } else {
                match DEBUGLOG_PUBLISHER.capture_gate() {
                    CaptureGate::Disabled | CaptureGate::QueueFull => {}
                    CaptureGate::Ready(pipeline) => {
                        if info_ptr.is_null() {
                            DEBUGLOG_PUBLISHER.note_unreadable();
                        } else if let Some(info) =
                            read_struct::<EaWebKitDebugLogInfo>(info_ptr as usize)
                        {
                            if info.mp_log_text.is_null() {
                                DEBUGLOG_PUBLISHER.note_unreadable();
                            } else {
                                let mut buf = [0u8; MAX_DEBUGLOG_BYTES];
                                if let Some(len) =
                                    read_debuglog_bytes(info.mp_log_text as usize, &mut buf)
                                {
                                    let bytes = &buf[..len];
                                    let timestamp_ms = unix_time_ms();
                                    let thread_id = current_thread_id();
                                    match std::str::from_utf8(bytes) {
                                        Ok(text) => {
                                            let _ = DEBUGLOG_PUBLISHER.record(
                                                pipeline,
                                                info.m_type,
                                                text,
                                                timestamp_ms,
                                                thread_id,
                                            );
                                        }
                                        Err(_) => {
                                            let lossy = String::from_utf8_lossy(bytes);
                                            let _ = DEBUGLOG_PUBLISHER.record(
                                                pipeline,
                                                info.m_type,
                                                &lossy,
                                                timestamp_ms,
                                                thread_id,
                                            );
                                        }
                                    }
                                } else {
                                    DEBUGLOG_PUBLISHER.note_unreadable();
                                }
                            }
                        } else {
                            DEBUGLOG_PUBLISHER.note_unreadable();
                        }
                    }
                }
                IN_DEBUGLOG.with(|flag| flag.set(false));
            }

            SetLastError(saved_err);
        }
    }

    pub(crate) fn install_eawebkit_debuglog_hook(
        pipeline: Arc<DiagnosticLogPipeline>,
    ) -> Result<bool, String> {
        let mut slot_guard = PATCHED_VTABLE_SLOT.lock();
        if slot_guard.is_some() {
            return Ok(false);
        }

        let snap = snapshot_loaded_module(Some("EAWebKit.dll"))?;
        let resolved = resolve_eawebkit_client_global(
            snap.image_base,
            snap.text_rva,
            &snap.text,
            snap.rdata_rva,
            &snap.rdata,
        )
        .ok_or_else(|| {
            "EAWebKitClient::DebugLog String-XREF anchor did not match uniquely".to_string()
        })?;

        let client_ptr = read_struct::<u32>(resolved.client_global_ptr_va as usize)
            .filter(|&p| p >= MIN_VALID_USER_ADDRESS)
            .ok_or_else(|| "gEAWebKitClient is null or uninitialized".to_string())?;

        let vtable_ptr = read_struct::<u32>(client_ptr as usize)
            .filter(|&p| p >= MIN_VALID_USER_ADDRESS)
            .ok_or_else(|| "EAWebKitClient vtable pointer is invalid".to_string())?;

        let slot_addr = vtable_ptr
            .checked_add(EAWEBKIT_CLIENT_DEBUGLOG_VTABLE_OFFSET)
            .ok_or_else(|| "EAWebKitClient vtable slot overflow".to_string())?;

        let orig_fn = read_struct::<u32>(slot_addr as usize)
            .filter(|&p| p >= MIN_VALID_USER_ADDRESS)
            .ok_or_else(|| "EAWebKitClient::DebugLog slot target is invalid".to_string())?;

        let mut code_probe = [0u8; 3];
        if !read_bytes_exact(orig_fn as usize, &mut code_probe) {
            return Err("EAWebKitClient::DebugLog slot target is unreadable".to_string());
        }

        DEBUGLOG_PUBLISHER.publish(Arc::clone(&pipeline))?;
        ORIG_DEBUGLOG_FN.store(orig_fn as usize, Ordering::Release);

        let hook_addr = hook_eawebkit_debuglog as *const () as usize;
        if !patch_pointer_slot(slot_addr as usize, hook_addr) {
            ORIG_DEBUGLOG_FN.store(0, Ordering::Release);
            DEBUGLOG_PUBLISHER.disarm();
            return Err("VirtualProtect failed on EAWebKitClient vtable slot".to_string());
        }

        *slot_guard = Some((slot_addr as usize, orig_fn as usize));
        Ok(true)
    }

    pub(crate) fn uninstall_eawebkit_debuglog_hook() {
        let mut slot_guard = PATCHED_VTABLE_SLOT.lock();
        if let Some((slot_addr, orig_fn)) = slot_guard.take() {
            let _ = patch_pointer_slot(slot_addr, orig_fn);
        }
        ORIG_DEBUGLOG_FN.store(0, Ordering::Release);
        let counters = DEBUGLOG_PUBLISHER.snapshot();
        if counters.messages > 0
            && let Some(pipeline) = DEBUGLOG_PUBLISHER.pipeline.get()
        {
            let _ = pipeline.push(
                unix_time_ms(),
                simoder_core::LogSourceType::Loader,
                "simoder.ui",
                simoder_core::LogLevel::Debug,
                current_thread_id(),
                &format!(
                    "EAWebKit debuglog summary messages={} queued={} disabled={} queue_full={} reentrant={} unreadable={} empty={}",
                    counters.messages,
                    counters.queued,
                    counters.disabled,
                    counters.queue_full,
                    counters.reentrant,
                    counters.unreadable,
                    counters.empty,
                ),
            );
        }
        DEBUGLOG_PUBLISHER.disarm();
    }
}

#[cfg(all(windows, target_arch = "x86", not(test)))]
pub(crate) use x86_impl::{install_eawebkit_debuglog_hook, uninstall_eawebkit_debuglog_hook};

#[cfg(test)]
mod tests {
    use simoder_core::{DiagnosticLogPipeline, LogLevel, LogSourceType};

    use super::{CaptureGate, DebugLogPublisher, classify_level, classify_source};

    #[test]
    fn disabled_publisher_skips_before_reading_or_formatting() {
        let publisher = DebugLogPublisher::new();
        assert!(matches!(publisher.capture_gate(), CaptureGate::Disabled));
        let counters = publisher.snapshot();
        assert_eq!(counters.messages, 1);
        assert_eq!(counters.disabled, 1);
        assert_eq!(counters.queued, 0);
        assert_eq!(counters.queue_full, 0);
    }

    #[test]
    fn full_pipeline_is_skipped_at_the_gate_and_rearmed_after_drain() {
        let pipeline = std::sync::Arc::new(DiagnosticLogPipeline::with_limits(2, 2));
        let publisher = DebugLogPublisher::new();
        publisher
            .publish(std::sync::Arc::clone(&pipeline))
            .expect("publish");
        for index in 0..2 {
            assert!(pipeline.push(
                index,
                LogSourceType::Game,
                "EAWebKit::DebugLog",
                LogLevel::Info,
                1,
                "fill",
            ));
        }
        assert!(pipeline.is_full());
        assert!(matches!(publisher.capture_gate(), CaptureGate::QueueFull));
        let counters = publisher.snapshot();
        assert_eq!(counters.messages, 1);
        assert_eq!(counters.queue_full, 1);
        assert_eq!(counters.queued, 0);

        let batch = pipeline.drain_batch(10, simoder_core::LogConsoleFilter::default());
        assert_eq!(batch.file_records.len(), 2);
        assert!(!pipeline.is_full());
        match publisher.capture_gate() {
            CaptureGate::Ready(ready) => assert!(ready.is_empty()),
            _ => panic!("capture must be ready again once the queue drains"),
        }
    }

    #[test]
    fn record_preserves_trim_level_source_and_pipeline_redaction() {
        let shared = std::sync::Arc::new(DiagnosticLogPipeline::with_limits(8, 8));
        let publisher = DebugLogPublisher::new();
        publisher
            .publish(std::sync::Arc::clone(&shared))
            .expect("publish");
        assert!(matches!(publisher.capture_gate(), CaptureGate::Ready(_)));
        assert!(publisher.record(&shared, 1, "JSError: password=secret123\r\n", 1234, 42,));
        assert!(publisher.record(&shared, 0, "plain line\n", 1235, 43));
        let batch = shared.drain_batch(99, simoder_core::LogConsoleFilter::default());
        assert_eq!(batch.file_records.len(), 2);
        let error = &batch.file_records[0];
        assert_eq!(error.timestamp_ms, 1234);
        assert_eq!(error.thread_id, 42);
        assert_eq!(error.level, LogLevel::Error);
        assert_eq!(error.source_name, "EAWebKit::Console");
        assert_eq!(error.message, "JSError: password=<REDACTED>");
        let plain = &batch.file_records[1];
        assert_eq!(plain.level, LogLevel::Info);
        assert_eq!(plain.source_name, "EAWebKit::DebugLog");
        assert_eq!(plain.message, "plain line");
        let counters = publisher.snapshot();
        assert_eq!(counters.queued, 2);
    }

    #[test]
    fn empty_lines_and_unreadable_messages_are_counted_without_queueing() {
        let shared = std::sync::Arc::new(DiagnosticLogPipeline::with_limits(4, 4));
        let publisher = DebugLogPublisher::new();
        publisher
            .publish(std::sync::Arc::clone(&shared))
            .expect("publish");
        assert!(!publisher.record(&shared, 0, "\r\n", 1, 1));
        publisher.note_unreadable();
        publisher.note_reentrant();
        let counters = publisher.snapshot();
        assert_eq!(counters.empty, 1);
        assert_eq!(counters.unreadable, 1);
        assert_eq!(counters.reentrant, 1);
        assert_eq!(counters.queued, 0);
        assert!(shared.is_empty());
    }

    #[test]
    fn publish_rejects_a_different_pipeline_and_reinstall_reuses_the_bound_one() {
        let first = std::sync::Arc::new(DiagnosticLogPipeline::new());
        let second = std::sync::Arc::new(DiagnosticLogPipeline::new());
        let publisher = DebugLogPublisher::new();
        publisher
            .publish(std::sync::Arc::clone(&first))
            .expect("first");
        let error = publisher
            .publish(std::sync::Arc::clone(&second))
            .expect_err("different pipeline must be refused");
        assert!(error.contains("different log pipeline"));
        publisher.disarm();
        assert!(matches!(publisher.capture_gate(), CaptureGate::Disabled));
        publisher.publish(first).expect("same pipeline re-enables");
        assert!(matches!(publisher.capture_gate(), CaptureGate::Ready(_)));
    }

    #[test]
    fn level_and_source_classification_match_the_legacy_strings() {
        assert_eq!(classify_level("JSError: x"), LogLevel::Error);
        assert_eq!(classify_level("JSWarning: x"), LogLevel::Warning);
        assert_eq!(classify_level("JSError"), LogLevel::Info);
        assert_eq!(classify_source(1), "EAWebKit::Console");
        assert_eq!(classify_source(0), "EAWebKit::DebugLog");
        assert_eq!(classify_source(7), "EAWebKit::DebugLog");
    }

    /// Release-profile microbenchmark for the lock-free debug-log capture gate and the accepted
    /// line record path. The x86 remote read (`read_debuglog_bytes`) is not compiled in host
    /// tests and is not covered here; the gate runs before that read in the shipped hook.
    ///
    /// Run with `cargo test --release -p simoder-d3d9 --lib --offline -- --ignored --nocapture
    /// debuglog_gate_and_record`.
    #[test]
    #[ignore = "microbenchmark; run with --ignored --nocapture"]
    fn debuglog_gate_and_record_microbenchmark() {
        use std::sync::Arc;
        use std::time::Instant;

        const GATE_ITERATIONS: u32 = 5_000_000;
        const WARMUP: u32 = 1_000;
        const RECORD_ROUNDS: u32 = 1_000;
        const RECORD_BATCH: u32 = 1_024;

        let disabled = DebugLogPublisher::new();
        for _ in 0..WARMUP {
            std::hint::black_box(disabled.capture_gate());
        }
        let start = Instant::now();
        for _ in 0..GATE_ITERATIONS {
            std::hint::black_box(disabled.capture_gate());
        }
        let disabled_ns = start.elapsed().as_nanos() as f64 / f64::from(GATE_ITERATIONS);
        let counters = disabled.snapshot();
        assert_eq!(counters.messages, u64::from(GATE_ITERATIONS + WARMUP));
        assert_eq!(counters.disabled, u64::from(GATE_ITERATIONS + WARMUP));
        println!("debuglog gate disabled: ns/call={disabled_ns:.2}");

        let pipeline = Arc::new(DiagnosticLogPipeline::with_limits(2_048, 64));
        let ready = DebugLogPublisher::new();
        ready.publish(Arc::clone(&pipeline)).expect("publish");
        for _ in 0..WARMUP {
            std::hint::black_box(ready.capture_gate());
        }
        let start = Instant::now();
        for _ in 0..GATE_ITERATIONS {
            std::hint::black_box(ready.capture_gate());
        }
        let ready_ns = start.elapsed().as_nanos() as f64 / f64::from(GATE_ITERATIONS);
        let counters = ready.snapshot();
        assert_eq!(counters.messages, u64::from(GATE_ITERATIONS + WARMUP));
        assert_eq!(counters.disabled, 0);
        assert_eq!(counters.queue_full, 0);
        println!("debuglog gate ready: ns/call={ready_ns:.2}");

        for index in 0..2_048u64 {
            assert!(pipeline.push(
                index,
                LogSourceType::Game,
                "EAWebKit::DebugLog",
                LogLevel::Info,
                1,
                "fill",
            ));
        }
        assert!(pipeline.is_full());
        assert!(matches!(ready.capture_gate(), CaptureGate::QueueFull));
        let start = Instant::now();
        for _ in 0..GATE_ITERATIONS {
            std::hint::black_box(ready.capture_gate());
        }
        let full_ns = start.elapsed().as_nanos() as f64 / f64::from(GATE_ITERATIONS);
        let counters = ready.snapshot();
        assert_eq!(counters.queue_full, u64::from(GATE_ITERATIONS) + 1);
        println!("debuglog gate queue_full: ns/call={full_ns:.2}");

        // Match the drain batch size to the per-round fill so each round drains exactly one batch.
        let record_pipeline = Arc::new(DiagnosticLogPipeline::with_limits(2_048, 2_048));
        let recorder = DebugLogPublisher::new();
        recorder
            .publish(Arc::clone(&record_pipeline))
            .expect("publish");
        let mut accepted = 0u64;
        let start = Instant::now();
        for round in 0..RECORD_ROUNDS {
            for index in 0..RECORD_BATCH {
                if recorder.record(
                    &record_pipeline,
                    1,
                    "JSError: sample debug log line password=secret123\r\n",
                    1_000 + u64::from(round) * u64::from(RECORD_BATCH) + u64::from(index),
                    7,
                ) {
                    accepted += 1;
                }
            }
            let batch =
                record_pipeline.drain_batch(2_048, simoder_core::LogConsoleFilter::default());
            assert_eq!(batch.file_records.len(), RECORD_BATCH as usize);
        }
        let total = u64::from(RECORD_ROUNDS) * u64::from(RECORD_BATCH);
        assert_eq!(accepted, total);
        let record_ns = start.elapsed().as_nanos() as f64 / total as f64;
        println!(
            "debuglog record (trim/classify/redact/queue + batch drain): ns/line={record_ns:.1} lines={total}"
        );
    }
}
