#![forbid(unsafe_code)]

//! Process-wide hook registry and its diagnostic observer.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use super::registry::{HookObserver, HookRegistry};
use super::types::{HookError, HookRecord};

static REGISTRY: OnceLock<HookRegistry> = OnceLock::new();

/// Whether the loader recorded its bootstrap batch, so the registry is authoritative.
static BOOTSTRAP_READY: AtomicBool = AtomicBool::new(false);

/// Mark the loader's bootstrap batch as recorded.
///
/// Until this is called, a mod-facing capability refuses hook operations: an invoker that could
/// not verify the loader's own patches must not let a mod detour over them.
pub fn mark_bootstrap_ready() {
    BOOTSTRAP_READY.store(true, Ordering::Release);
}

/// Whether the loader's bootstrap batch is recorded in the registry.
pub fn bootstrap_ready() -> bool {
    BOOTSTRAP_READY.load(Ordering::Acquire)
}

/// Return the process-wide hook registry shared by every mod.
///
/// Ownership, generations, and limits are therefore global. On the shipped non-probe x86 build
/// the process-wide registry is attached to the x86 target installer (fixed-base region adapters,
/// hooks-owned free entries, the shared `DtUpdate` chain and clock slots); on host/test builds
/// without an installer, registrations stay in `HookState::Declared` and are never reported live.
pub fn global_hook_registry() -> &'static HookRegistry {
    REGISTRY.get_or_init(|| {
        #[cfg(all(windows, target_arch = "x86", not(test)))]
        let installer = Some(
            Arc::new(super::x86::live_installer()) as Arc<dyn super::registry::TargetInstaller>
        );
        #[cfg(not(all(windows, target_arch = "x86", not(test))))]
        let installer = None;
        let registry = HookRegistry::new(installer, Some(Arc::new(DiagnosticObserver)));
        registry.set_base_invoker(
            super::targets::ids::CLOCK_TIME_CALLBACK_SLOT,
            super::slot_hooks::base_invoker_for_clock(),
        );
        #[cfg(all(windows, target_arch = "x86", not(test)))]
        super::x86::register_base_invokers(&registry);
        registry
    })
}

/// Routes registry events to the shared diagnostic log.
struct DiagnosticObserver;

impl HookObserver for DiagnosticObserver {
    fn installed(&self, record: &HookRecord) {
        log_line(
            false,
            &format!(
                "Hook {} seam={} kind={} owner={} state={}",
                record.id, record.seam, record.kind, record.owner, record.state
            ),
        );
    }

    fn uninstalled(&self, record: &HookRecord) {
        log_line(
            false,
            &format!(
                "Hook {} removed seam={} owner={}",
                record.id, record.seam, record.owner
            ),
        );
    }

    fn refused(&self, error: &HookError) {
        log_line(true, &format!("Hook refused: {error}"));
    }

    fn restored(&self, record: &HookRecord) {
        log_line(
            false,
            &format!(
                "Hook {} handed back to generation {} seam={} owner={}",
                record.id, record.owner.generation, record.seam, record.owner
            ),
        );
    }

    fn fault(&self, message: &str) {
        log_line(true, &format!("Hook dispatch: {message}"));
    }
}

/// Emit one hook lifecycle line; refusals are warnings, everything else is informational.
#[cfg(all(windows, not(test)))]
fn log_line(refusal: bool, message: &str) {
    crate::win32_loader::emit_log(
        if refusal {
            simoder_core::LogLevel::Warning
        } else {
            simoder_core::LogLevel::Info
        },
        simoder_core::LogSourceType::Loader,
        "simoder.hooks",
        message,
    );
}

/// Keep the observer total on hosts without the diagnostic log.
#[cfg(any(not(windows), test))]
fn log_line(_refusal: bool, _message: &str) {}
