#![forbid(unsafe_code)]

//! Boot ordering for the engine's shared terrain control-map render-target family.
//!
//! The engine's render-target-manager loop (`0x0048_B7D0`) creates the `controlMapRT`,
//! `controlMapRT2`, `controlMap4Cpu` and `controlMapDepth` records as soon as the D3D9 device
//! exists, on the game thread, concurrently with the loader worker that mounts the mods' region
//! declarations. The `ControlMapRtSide` seam (`0x0048_B8CC`) resolves the family from the
//! process-wide [`crate::region_engine::ActiveRegionScalars::control_map_rt_side`] word, so the
//! word must already name the declared side when the first loop runs; a late publish leaves the
//! family at the Vanilla default (`1024 px`, `8 m/px` on an `8 km` city) because the city load
//! re-creates the RTs from those descriptors without running the manager loop again.
//!
//! Two mechanisms keep the ordering:
//!
//! 1. [`super::profile::RegionEnvironmentRegistry::pre_publish_declared_control_map_rt_side`]
//!    publishes the side from the enabled Schema 4 manifests' cheap city-extent pre-scan at the
//!    start of the declaration pass, before package validation/synthesis (which is what makes the
//!    pass slow).
//! 2. [`await_control_map_rt_side_before_device`] blocks the first `CreateDevice` completion (the
//!    device is not returned to the game yet, so no render-target-manager loop can run) until the
//!    pre-scan has resolved the side, bounded by [`DECLARED_CONTROL_MAP_SIDE_WAIT`]. If the
//!    timeout elapses the gate fails closed: it logs one line and keeps the current side instead
//!    of guessing.
//!
//! The `ControlMapRtSide` stub records the side it resolves for every control-family record
//! ([`super::stubs::CONTROL_MAP_RT_CREATED_SIDE`]); [`report_control_map_rt_created`] reads it on
//! the present path and emits one bounded `control-map-rt-created side=<created> expected=<expected>`
//! line per distinct pair, proving the side the family was actually registered at. A pair where
//! `created < expected` is the boot-race failure signature (the family was created before the
//! expected side was published).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use super::global_region_registry;
use super::stubs::CONTROL_MAP_RT_CREATED_SIDE;

/// Maximum time the first `CreateDevice` completion waits for the declaration pre-scan.
///
/// The pre-scan only reads the declared city extents from the enabled Schema 4 manifests, so it
/// normally completes within microseconds to a few milliseconds of bootstrap; the bound only
/// covers a loader that never reaches the declaration pass (for example a failed bootstrap) and
/// keeps the game from hanging. On expiry the gate logs the fail-closed line and keeps the side.
pub const DECLARED_CONTROL_MAP_SIDE_WAIT: Duration = Duration::from_millis(1500);

/// Sentinel in [`ControlMapRtCreatedReporter::last`] meaning "no side reported yet".
const NOT_REPORTED: u64 = u64::MAX;

/// Bounded once-per-pair reporter for the created-vs-expected control-map diagnostic.
///
/// The render-target-manager loop can run several times (launcher graph, main-menu graph, city
/// graph), so the stub overwrites the recorded side on each control-family record. Reporting on
/// every present would spam the log; this state keeps one line per distinct `(created, expected)`
/// pair and re-logs only when the pair changes (for example when a main-menu re-registration swaps
/// the family from the Vanilla default to the declared side).
pub struct ControlMapRtCreatedReporter {
    last: AtomicU64,
}

impl ControlMapRtCreatedReporter {
    /// Create a reporter that has not emitted any line yet.
    pub const fn new() -> Self {
        Self {
            last: AtomicU64::new(NOT_REPORTED),
        }
    }

    /// Observe the last side the render-target manager resolved.
    ///
    /// Returns the bounded line when `created` is non-zero and differs from the last reported
    /// `(created, expected)` pair; returns `None` while the family has not been registered yet
    /// (`created == 0`) or the same pair was already reported.
    pub fn observe(&self, created: u32, expected: u32) -> Option<String> {
        if created == 0 {
            return None;
        }
        let key = pair_key(created, expected);
        let mut current = self.last.load(Ordering::Acquire);
        loop {
            if current == key {
                return None;
            }
            match self
                .last
                .compare_exchange_weak(current, key, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => return Some(control_map_rt_created_line(created, expected)),
                Err(observed) => current = observed,
            }
        }
    }
}

impl Default for ControlMapRtCreatedReporter {
    fn default() -> Self {
        Self::new()
    }
}

/// Stable key for one `(created, expected)` report pair.
fn pair_key(created: u32, expected: u32) -> u64 {
    (u64::from(created) << 32) | u64::from(expected)
}

/// Format the bounded created-vs-expected control-map render-target diagnostic.
///
/// The format is a stable log contract (`control-map-rt-created side=<created> expected=<expected>`);
/// `created == expected` proves the family was registered at the declared side, and
/// `created < expected` is the late-publish boot race.
pub fn control_map_rt_created_line(created: u32, expected: u32) -> String {
    format!("control-map-rt-created side={created} expected={expected}")
}

/// Process-wide reporter used by [`report_control_map_rt_created`].
static CREATED_REPORTER: ControlMapRtCreatedReporter = ControlMapRtCreatedReporter::new();

/// Whether the first `CreateDevice` completion already passed the boot ordering gate.
static DEVICE_GATE_PASSED: AtomicBool = AtomicBool::new(false);

/// Hold the first `CreateDevice` completion until the declaration pass resolved the control side.
///
/// Called from the device-created callback, before the D3D9 device is returned to the game, so the
/// first render-target-manager loop cannot run before the declared side is published. Only the
/// first device creation waits; resets re-create the family from the descriptors registered by the
/// first loop. Returns whether the side was resolved before the timeout; on timeout the gate fails
/// closed with one bounded log line and keeps the current side.
pub fn await_control_map_rt_side_before_device() -> bool {
    if DEVICE_GATE_PASSED.swap(true, Ordering::AcqRel) {
        return true;
    }
    let registry = global_region_registry();
    let resolved = registry.wait_for_declared_control_map_rt_side(DECLARED_CONTROL_MAP_SIDE_WAIT);
    if !resolved {
        let side = registry
            .active_scalars()
            .control_map_rt_side
            .load(Ordering::Acquire);
        #[cfg(all(windows, not(test)))]
        crate::win32_loader::emit_log(
            simoder_core::LogLevel::Warning,
            simoder_core::LogSourceType::Loader,
            "simoder.region",
            &format!(
                "control-map-rt: expected side not published before D3D device creation; \
                 keeping side={side}px (fail closed)"
            ),
        );
        #[cfg(not(all(windows, not(test))))]
        let _ = side;
    }
    resolved
}

/// Emit the bounded created-vs-expected line when the manager resolved a new control-family side.
///
/// Called on the present path so it runs after the render-target-manager loop registered the
/// family. Reads the stub-recorded side and the registry's expected side; the reporter keeps one
/// line per distinct pair.
pub fn report_control_map_rt_created() {
    let created = CONTROL_MAP_RT_CREATED_SIDE.load(Ordering::Acquire);
    if created == 0 {
        return;
    }
    let expected = global_region_registry().expected_control_map_rt_side();
    if let Some(line) = CREATED_REPORTER.observe(created, expected) {
        #[cfg(all(windows, not(test)))]
        crate::win32_loader::emit_log(
            simoder_core::LogLevel::Info,
            simoder_core::LogSourceType::Loader,
            "simoder.region",
            &line,
        );
        #[cfg(not(all(windows, not(test))))]
        let _ = line;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::region_engine::profile::{
        CityDimensionProfile, RegionEnvironmentRegistry, VANILLA_CITY_SIDE_METERS,
    };

    fn side(registry: &RegionEnvironmentRegistry) -> u32 {
        registry
            .active_scalars()
            .control_map_rt_side
            .load(Ordering::Acquire)
    }

    /// The expected-side table for the three shipped city sizes at the retail `2 m/px` density:
    /// Vanilla `2 km` keeps `1024 px`, `4 km` is `2048 px`, `8 km` is `4096 px` — and the
    /// pre-scan publishes each before any profile is registered.
    #[test]
    fn pre_published_expected_side_matches_the_2_4_8_km_table() {
        for (city_side, expected) in [(VANILLA_CITY_SIDE_METERS, 1024), (4096, 2048), (8192, 4096)]
        {
            let registry = RegionEnvironmentRegistry::new();
            assert_eq!(side(&registry), 1024, "fresh registry is Vanilla");
            let published = registry.pre_publish_declared_control_map_rt_side(city_side);
            assert_eq!(published, expected, "published side for {city_side} m");
            assert_eq!(side(&registry), expected, "scalar side for {city_side} m");
            assert_eq!(
                registry.expected_control_map_rt_side(),
                expected,
                "expected side for {city_side} m"
            );
            assert!(registry.declared_control_map_rt_side_resolved());
        }
    }

    /// The boot pre-publish runs before the profile is registered and survives the later
    /// `refresh_active` re-publishes; it is the ordering invariant that lets the first
    /// render-target-manager loop create the family at the declared side.
    #[test]
    fn pre_publish_precedes_profile_registration_and_keeps_the_declared_side() {
        let registry = RegionEnvironmentRegistry::new();
        assert_eq!(
            registry.pre_publish_declared_control_map_rt_side(8192),
            4096
        );
        // The declaration pass later registers the authoritative 8 km profile: same side, no
        // shrink, still resolved.
        let profile = CityDimensionProfile::new(8192, 512, 1024, 512, 4096).expect("8 km profile");
        registry
            .register_profile("mod::schema4-superflat", 0x534D_0000, profile)
            .unwrap();
        assert_eq!(side(&registry), 4096);
        assert_eq!(registry.expected_control_map_rt_side(), 4096);
        // Unregistering a failed/removed declaration does not shrink a pre-sized control family
        // mid-session: the boot reference is a session lower bound.
        registry.unregister_owner_profiles("mod::schema4-superflat");
        assert_eq!(side(&registry), 4096);
        assert_eq!(registry.expected_control_map_rt_side(), 4096);
    }

    /// A later, smaller pre-publish cannot downgrade a larger declared reference.
    #[test]
    fn pre_publish_reference_only_grows() {
        let registry = RegionEnvironmentRegistry::new();
        assert_eq!(
            registry.pre_publish_declared_control_map_rt_side(8192),
            4096
        );
        assert_eq!(
            registry.pre_publish_declared_control_map_rt_side(4096),
            4096
        );
        assert_eq!(side(&registry), 4096);
    }

    /// The device gate waits for the pre-scan (and returns as soon as it resolves), and fails
    /// closed after the timeout when nothing resolves.
    #[test]
    fn device_gate_waits_for_the_pre_publish_and_times_out_fail_closed() {
        // Unresolved registry: the wait times out quickly and leaves the current side untouched.
        let unresolved = RegionEnvironmentRegistry::new();
        assert!(!unresolved.wait_for_declared_control_map_rt_side(Duration::from_millis(10)));
        assert_eq!(side(&unresolved), 1024, "timeout keeps the current side");
        assert!(!unresolved.declared_control_map_rt_side_resolved());

        // Resolved on another thread while the device gate is waiting.
        let registry = std::sync::Arc::new(RegionEnvironmentRegistry::new());
        let publisher = std::sync::Arc::clone(&registry);
        let handle = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            publisher.pre_publish_declared_control_map_rt_side(8192)
        });
        assert!(
            registry.wait_for_declared_control_map_rt_side(Duration::from_secs(2)),
            "the gate observes the pre-publish"
        );
        assert_eq!(handle.join().unwrap(), 4096);
        assert_eq!(side(&registry), 4096);
    }

    /// Marking resolved without a declaration settles the gate on the Vanilla side (used when
    /// mods are disabled or bootstrap exits before the declaration pass).
    #[test]
    fn mark_resolved_without_declarations_keeps_the_vanilla_side() {
        let registry = RegionEnvironmentRegistry::new();
        registry.mark_control_map_rt_side_resolved();
        assert!(registry.declared_control_map_rt_side_resolved());
        assert_eq!(side(&registry), 1024);
        assert_eq!(registry.expected_control_map_rt_side(), 1024);
    }

    /// The created-vs-expected line is the stable bounded contract, and the reporter emits it
    /// once per distinct `(created, expected)` pair only.
    #[test]
    fn created_vs_expected_diagnostic_is_bounded_once_per_pair() {
        assert_eq!(
            control_map_rt_created_line(4096, 4096),
            "control-map-rt-created side=4096 expected=4096"
        );
        assert_eq!(
            control_map_rt_created_line(1024, 4096),
            "control-map-rt-created side=1024 expected=4096"
        );

        let reporter = ControlMapRtCreatedReporter::new();
        assert_eq!(reporter.observe(0, 4096), None, "nothing registered yet");
        assert_eq!(
            reporter.observe(4096, 4096).as_deref(),
            Some("control-map-rt-created side=4096 expected=4096")
        );
        assert_eq!(
            reporter.observe(4096, 4096),
            None,
            "same pair is not re-logged"
        );
        // A late-published expected side after a Vanilla-default creation reports the mismatch.
        assert_eq!(
            reporter.observe(1024, 4096).as_deref(),
            Some("control-map-rt-created side=1024 expected=4096")
        );
        assert_eq!(reporter.observe(1024, 4096), None);
        // A main-menu re-registration at the declared side reports once more.
        assert_eq!(
            reporter.observe(4096, 4096).as_deref(),
            Some("control-map-rt-created side=4096 expected=4096")
        );
    }
}
