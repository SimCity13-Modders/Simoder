//! Ignored microbenchmark for the hook dispatch hot path (PRF-02).
//!
//! Counts heap allocations per dispatch with a wrapping global allocator and reports latency for
//! the public generic `dispatch_with` path with zero mods and with one/two published callbacks.
//! Run with: `cargo test -p simoder-d3d9 --test perf_hotpaths --offline -- --ignored --nocapture`.
//! Production typed adapters use the crate-internal allocation-free function-pointer base body;
//! this harness measures the public API path available to integration tests.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use simoder_d3d9::hooks::{
    CallbackOutcome, ClockSeam, EngineSeam, FnHookCallback, HookDescriptor, HookFault, HookFrame,
    HookKind, HookOwner, HookRegistry, NativeValue,
    targets::{ids, target_descriptor},
};

struct CountingAllocator;

static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);

// SAFETY: delegates every allocation operation to the system allocator and only increments an
// atomic counter first.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

fn base_body(frame: &mut HookFrame) -> Result<(), HookFault> {
    frame.set_body_return(NativeValue::F64(1.0))
}

fn post_descriptor(owner: &HookOwner, key: &str) -> HookDescriptor {
    let mut descriptor = HookDescriptor::new(
        EngineSeam::Clock(ClockSeam::ClockSimCityTimeCallback),
        HookKind::Post,
        owner.clone(),
    );
    descriptor.key = Some(key.to_owned());
    descriptor.callback = Some(Arc::new(FnHookCallback::new(
        |_kind: HookKind, _ctx: &mut simoder_d3d9::hooks::HookContext| {
            Ok(CallbackOutcome::Continue)
        },
    )));
    descriptor
}

fn pre_descriptor(owner: &HookOwner, key: &str) -> HookDescriptor {
    let mut descriptor = HookDescriptor::new(
        EngineSeam::Clock(ClockSeam::ClockSimCityTimeCallback),
        HookKind::Pre,
        owner.clone(),
    );
    descriptor.key = Some(key.to_owned());
    descriptor.callback = Some(Arc::new(FnHookCallback::new(
        |_kind: HookKind, _ctx: &mut simoder_d3d9::hooks::HookContext| {
            Ok(CallbackOutcome::Continue)
        },
    )));
    descriptor
}

fn measure(iterations: u32, registry: &HookRegistry) -> (u64, f64) {
    let target = target_descriptor(ids::CLOCK_SIMCITY_TIME_CALLBACK).expect("target");
    for _ in 0..200 {
        let frame = HookFrame::new(target, 0, Vec::new()).expect("frame");
        let outcome = registry.dispatch_with(target.id, frame, base_body);
        assert!(outcome.fatal.is_none());
    }
    let before = ALLOCATIONS.load(Ordering::Relaxed);
    let start = Instant::now();
    for _ in 0..iterations {
        let frame = HookFrame::new(target, 0, Vec::new()).expect("frame");
        let outcome = registry.dispatch_with(target.id, frame, base_body);
        assert!(outcome.fatal.is_none());
    }
    let elapsed = start.elapsed();
    let allocations = ALLOCATIONS.load(Ordering::Relaxed) - before;
    let ns_per_call = elapsed.as_nanos() as f64 / f64::from(iterations);
    (allocations, ns_per_call)
}

#[test]
#[ignore = "microbenchmark; run with --ignored --nocapture"]
fn hook_dispatch_allocation_and_latency_benchmark() {
    const ITERATIONS: u32 = 20_000;
    let owner = HookOwner::new("perf.bench", 1).expect("owner");

    let registry = HookRegistry::without_installer();
    let (allocs, ns) = measure(ITERATIONS, &registry);
    println!(
        "no_mods: allocs/call={:.3} ns/call={ns:.1}",
        allocs as f64 / f64::from(ITERATIONS)
    );
    assert_eq!(allocs, 0, "no-mods dispatch must not allocate");

    let registry = HookRegistry::without_installer();
    registry
        .install(post_descriptor(&owner, "post"))
        .expect("post installs");
    let (allocs, ns) = measure(ITERATIONS, &registry);
    println!(
        "post_only: allocs/call={:.3} ns/call={ns:.1}",
        allocs as f64 / f64::from(ITERATIONS)
    );
    assert!(
        allocs <= u64::from(ITERATIONS),
        "modded generic path keeps at most one Arc base allocation per call"
    );

    let registry = HookRegistry::without_installer();
    registry
        .install(pre_descriptor(&owner, "pre"))
        .expect("pre installs");
    registry
        .install(post_descriptor(&owner, "post"))
        .expect("post installs");
    let (allocs, ns) = measure(ITERATIONS, &registry);
    println!(
        "pre_and_post: allocs/call={:.3} ns/call={ns:.1}",
        allocs as f64 / f64::from(ITERATIONS)
    );
    assert!(
        allocs <= u64::from(ITERATIONS),
        "modded generic path keeps at most one Arc base allocation per call"
    );
}
