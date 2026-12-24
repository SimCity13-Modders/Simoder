#![forbid(unsafe_code)]

//! Lock-free Present fast-path gate for the chunk renderer runtime.
//!
//! `on_present_before` runs on every D3D9 `Present`. The steady state (an active world space with a
//! clean page table and current GPU resources) must not take the runtime state mutex: the gate
//! holds the enabled, pending and realloc flags as atomics, and only `PresentPlan::Work` lets the
//! render thread lock [`super::runtime::RuntimeState`]. `arm` is called whenever a space switch,
//! device creation/reset or failed upload can make the page table dirty; `complete_present` records
//! whether work remains after a locked pass so retries stay bounded to real dirty state.

use std::sync::atomic::{AtomicBool, Ordering};

/// Work the render thread must perform before `Present` may proceed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PresentPlan {
    /// Nothing to do; steady-state `Present` skips the runtime state mutex.
    NoWork,
    /// Rendering is disabled and a GPU reallocation was requested: release GPU resources under the
    /// state lock and return without chunk-renderer Present work.
    ReleaseGpu,
    /// Take the state lock and run the Present pass; `release_gpu` also releases stale GPU
    /// resources before re-ensuring the page table.
    Work {
        /// Whether the pass starts by releasing stale GPU resources.
        release_gpu: bool,
    },
}

/// Atomic fast-path state consulted by [`super::runtime::ChunkRendererRuntime::on_present_before`].
pub(crate) struct PresentGate {
    enabled: AtomicBool,
    pending: AtomicBool,
    realloc_pending: AtomicBool,
}

impl PresentGate {
    /// Build a gate with the configured enabled state and no pending Present work.
    pub(crate) fn new(enabled: bool) -> Self {
        Self {
            enabled: AtomicBool::new(enabled),
            pending: AtomicBool::new(false),
            realloc_pending: AtomicBool::new(false),
        }
    }

    /// Whether chunk rendering is currently enabled.
    pub(crate) fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Acquire)
    }

    /// Update the configured enabled state without arming or clearing pending work.
    pub(crate) fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Release);
    }

    /// Mark page-table upload/dirty Present work as pending.
    pub(crate) fn arm(&self) {
        self.pending.store(true, Ordering::Release);
    }

    /// Clear pending Present work without locking (used when the active space is inactive).
    pub(crate) fn disarm(&self) {
        self.pending.store(false, Ordering::Release);
    }

    /// Whether the gate currently arms a locked Present pass while enabled.
    #[cfg(test)]
    pub(crate) fn pending(&self) -> bool {
        self.pending.load(Ordering::Acquire)
    }

    /// Request a render-thread GPU resource reconciliation on the next Present.
    pub(crate) fn request_gpu_realloc(&self) {
        self.realloc_pending.store(true, Ordering::Release);
    }

    /// Consume the current Present decision. The reallocation request is single-consumer; the
    /// pending flag stays armed until a locked pass calls [`Self::complete_present`].
    pub(crate) fn take_plan(&self) -> PresentPlan {
        let realloc = self.realloc_pending.swap(false, Ordering::AcqRel);
        if !self.enabled.load(Ordering::Acquire) {
            return if realloc {
                PresentPlan::ReleaseGpu
            } else {
                PresentPlan::NoWork
            };
        }
        if realloc || self.pending.load(Ordering::Acquire) {
            PresentPlan::Work {
                release_gpu: realloc,
            }
        } else {
            PresentPlan::NoWork
        }
    }

    /// Record whether a locked Present pass could not finish its work.
    pub(crate) fn complete_present(&self, still_pending: bool) {
        self.pending.store(still_pending, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::{PresentGate, PresentPlan};

    #[test]
    fn steady_state_present_never_requests_the_state_lock() {
        let gate = PresentGate::new(true);
        assert!(gate.enabled());
        for _ in 0..64 {
            assert_eq!(gate.take_plan(), PresentPlan::NoWork);
        }
        assert!(!gate.pending());
    }

    #[test]
    fn enabled_pending_work_locks_once_then_returns_to_fast_path() {
        let gate = PresentGate::new(true);
        gate.arm();
        gate.disarm();
        assert!(!gate.pending());
        gate.arm();
        assert_eq!(gate.take_plan(), PresentPlan::Work { release_gpu: false });
        // `arm` remains armed until the locked pass reports completion, so a skipped lock retries.
        assert_eq!(gate.take_plan(), PresentPlan::Work { release_gpu: false });
        gate.complete_present(false);
        assert_eq!(gate.take_plan(), PresentPlan::NoWork);
    }

    #[test]
    fn failed_present_keeps_work_armed_for_retry() {
        let gate = PresentGate::new(true);
        gate.arm();
        assert_eq!(gate.take_plan(), PresentPlan::Work { release_gpu: false });
        gate.complete_present(true);
        assert_eq!(gate.take_plan(), PresentPlan::Work { release_gpu: false });
        gate.complete_present(false);
        assert_eq!(gate.take_plan(), PresentPlan::NoWork);
    }

    #[test]
    fn realloc_request_is_consumed_once_and_combines_with_present_work() {
        let gate = PresentGate::new(true);
        gate.request_gpu_realloc();
        assert_eq!(gate.take_plan(), PresentPlan::Work { release_gpu: true });
        gate.complete_present(false);
        assert_eq!(gate.take_plan(), PresentPlan::NoWork);
    }

    #[test]
    fn disabled_gate_skips_pending_work_but_still_releases_gpu_resources() {
        let gate = PresentGate::new(false);
        gate.arm();
        assert_eq!(gate.take_plan(), PresentPlan::NoWork);
        gate.request_gpu_realloc();
        assert_eq!(gate.take_plan(), PresentPlan::ReleaseGpu);
        assert_eq!(gate.take_plan(), PresentPlan::NoWork);
    }

    #[test]
    fn re_enabling_the_renderer_resumes_armed_work() {
        let gate = PresentGate::new(false);
        assert!(!gate.enabled());
        gate.arm();
        assert_eq!(gate.take_plan(), PresentPlan::NoWork);
        gate.set_enabled(true);
        assert!(gate.enabled());
        assert_eq!(gate.take_plan(), PresentPlan::Work { release_gpu: false });
        gate.complete_present(false);
        assert_eq!(gate.take_plan(), PresentPlan::NoWork);
    }

    #[test]
    fn concurrent_arm_and_plan_never_loses_a_wakeup() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let gate = Arc::new(PresentGate::new(true));
        let work = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let producer = {
            let gate = Arc::clone(&gate);
            let stop = Arc::clone(&stop);
            std::thread::spawn(move || {
                while !stop.load(Ordering::Acquire) {
                    gate.arm();
                    std::thread::yield_now();
                }
            })
        };
        let consumer = {
            let gate = Arc::clone(&gate);
            let work = Arc::clone(&work);
            let stop = Arc::clone(&stop);
            std::thread::spawn(move || {
                while !stop.load(Ordering::Acquire) {
                    if let PresentPlan::Work { .. } = gate.take_plan() {
                        work.fetch_add(1, Ordering::Relaxed);
                        gate.complete_present(false);
                    } else {
                        std::thread::yield_now();
                    }
                }
            })
        };
        std::thread::sleep(std::time::Duration::from_millis(30));
        stop.store(true, Ordering::Release);
        producer.join().expect("producer");
        consumer.join().expect("consumer");
        assert!(work.load(Ordering::Relaxed) > 0);
    }

    /// Release-profile microbenchmark for the lock-free Present fast path.
    ///
    /// Run with `cargo test --release -p simoder-d3d9 --lib --offline -- --ignored --nocapture
    /// present_gate_fast_path`. The live `on_present_before` body lives in the runtime module and
    /// is not compiled in host tests.
    #[test]
    #[ignore = "microbenchmark; run with --ignored --nocapture"]
    fn present_gate_fast_path_microbenchmark() {
        const ITERATIONS: u32 = 20_000_000;

        let gate = PresentGate::new(true);
        for _ in 0..1_000 {
            assert_eq!(std::hint::black_box(gate.take_plan()), PresentPlan::NoWork);
        }
        let start = std::time::Instant::now();
        let mut no_work = 0u32;
        for _ in 0..ITERATIONS {
            if matches!(std::hint::black_box(gate.take_plan()), PresentPlan::NoWork) {
                no_work += 1;
            }
        }
        let elapsed = start.elapsed();
        assert_eq!(no_work, ITERATIONS);
        println!(
            "present_gate steady_state (enabled, clean page table): ns/plan={:.2} iterations={ITERATIONS}",
            elapsed.as_nanos() as f64 / f64::from(ITERATIONS)
        );

        let disabled = PresentGate::new(false);
        let start = std::time::Instant::now();
        let mut no_work = 0u32;
        for _ in 0..ITERATIONS {
            if matches!(
                std::hint::black_box(disabled.take_plan()),
                PresentPlan::NoWork
            ) {
                no_work += 1;
            }
        }
        let elapsed = start.elapsed();
        assert_eq!(no_work, ITERATIONS);
        println!(
            "present_gate disabled: ns/plan={:.2} iterations={ITERATIONS}",
            elapsed.as_nanos() as f64 / f64::from(ITERATIONS)
        );

        let armed = PresentGate::new(true);
        let start = std::time::Instant::now();
        for _ in 0..ITERATIONS {
            armed.arm();
            assert!(matches!(
                std::hint::black_box(armed.take_plan()),
                PresentPlan::Work { release_gpu: false }
            ));
            armed.complete_present(false);
        }
        let elapsed = start.elapsed();
        println!(
            "present_gate arm/take/complete cycle: ns/cycle={:.2} iterations={ITERATIONS}",
            elapsed.as_nanos() as f64 / f64::from(ITERATIONS)
        );
    }
}
