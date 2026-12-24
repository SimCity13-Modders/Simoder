#![forbid(unsafe_code)]

//! Per-profile render-target VRAM budget for custom region profiles.
//!
//! Control-map and surface layer render targets dominate VRAM. The full 17-record layered set is
//! already modelled by [`simoder_formats::LayerResolutions::layer_allocated_bytes`] (RGBA8, 4 B/px,
//! including the control/depth mip chains). At `quality` that is:
//!
//! | city side | derived `controlRt` (2 m/px, cap 4096) | full 17-record allocation | 4/8/32 km decision |
//! | --- | --- | --- | --- |
//! | `4 km` (`4096 m`) | `2048 px` | `186.8 MiB` | accept (custom) |
//! | `8 km` (`8192 m`) | `4096 px` | `747.3 MiB` | accept (custom) |
//! | `32 km` (`32768 m`) | `8192 px` (cap 8192) | `2041.2 MiB` | **refuse → vanilla fallback + WARN** |
//!
//! The default explicit limit is **1024 MiB** of projected layered render-target allocation. A
//! profile above it falls back to the vanilla path (no custom scope/patches) with a `WARN` line
//! naming the profile, the projected bytes, and the limit instead of letting the game allocate
//! whatever fits. The limit is operator-overridable with
//! `SIMODER_CONTROL_MAP_VRAM_BUDGET_MIB` (32..=4096 MiB; default 1024).
//!
//! The control-map family alone (`4 × controlRt² × 4 B`) is `64 MiB` at `2048`, `256 MiB` at
//! `4096` and `1024 MiB` at `8192`; the budget intentionally uses the full layered allocation
//! because the `32 km` profile also enlarges the decal/grass/road targets.

use std::sync::OnceLock;

use simoder_formats::CityDimensionProfile;

/// Default explicit layered render-target VRAM limit (MiB): admits 4 km and 8 km quality, refuses
/// 32 km quality (`2041.2 MiB`).
pub const DEFAULT_VRAM_BUDGET_MIB: u64 = 1024;

/// Environment override for the layered render-target VRAM limit, in MiB (`32..=4096`).
pub const VRAM_BUDGET_ENV: &str = "SIMODER_RT_VRAM_BUDGET_MIB";

/// Smallest accepted operator budget (MiB).
pub const MIN_VRAM_BUDGET_MIB: u64 = 32;

/// Largest accepted operator budget (MiB).
pub const MAX_VRAM_BUDGET_MIB: u64 = 4096;

/// Control-map family size in targets (`controlMapRT`, `controlMapRT2`, `controlMap4Cpu`,
/// `controlMapDepth`); informational for the documented `controlRt` cost.
pub const CONTROL_MAP_FAMILY_TARGETS: u64 = 4;

/// RGBA8 bytes per pixel for the control-map family.
pub const CONTROL_MAP_BYTES_PER_PIXEL: u64 = 4;

/// Estimated layered render-target VRAM of one profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProfileVramEstimate {
    /// City side in meters.
    pub side_meters: u32,
    /// Derived `controlRt` side in pixels.
    pub control_rt_side: u32,
    /// Full 17-record layered render-target allocation (`layer_allocated_bytes()`).
    pub layer_allocated_bytes: u64,
    /// Control-map family alone (`4 * side^2 * 4 B`).
    pub control_map_bytes: u64,
}

/// A profile whose layered render-target estimate exceeds the explicit budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VramBudgetExceeded {
    /// Projected estimates of the refused profile.
    pub estimate: ProfileVramEstimate,
    /// Explicit budget that was exceeded.
    pub limit_bytes: u64,
}

impl VramBudgetExceeded {
    /// Stable one-line WARN text naming the refused profile, its cost, and the limit.
    pub fn warn_line(&self) -> String {
        format!(
            "city-scope vram-budget fallback=vanilla side={} controlRt={} layerAllocatedBytes={} controlMapBytes={} limitBytes={}",
            self.estimate.side_meters,
            self.estimate.control_rt_side,
            self.estimate.layer_allocated_bytes,
            self.estimate.control_map_bytes,
            self.limit_bytes,
        )
    }
}

/// Control-map family cost for one `controlRt` side (`4 * side^2 * 4` bytes).
pub fn control_map_family_bytes(control_rt_side: u32) -> u64 {
    let side = u64::from(control_rt_side);
    CONTROL_MAP_FAMILY_TARGETS
        .saturating_mul(side)
        .saturating_mul(side)
        .saturating_mul(CONTROL_MAP_BYTES_PER_PIXEL)
}

/// Parse the operator budget override: absent/invalid falls back to [`DEFAULT_VRAM_BUDGET_MIB`];
/// valid values clamp to `32..=4096` MiB.
pub fn budget_mib_from(value: Option<&str>) -> u64 {
    value
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .map_or(DEFAULT_VRAM_BUDGET_MIB, |mib| {
            mib.clamp(MIN_VRAM_BUDGET_MIB, MAX_VRAM_BUDGET_MIB)
        })
}

/// Process-lifetime layered render-target budget in bytes (reads [`VRAM_BUDGET_ENV`] once).
pub fn budget_bytes() -> u64 {
    static BUDGET: OnceLock<u64> = OnceLock::new();
    let mib = *BUDGET.get_or_init(|| {
        let value = std::env::var_os(VRAM_BUDGET_ENV);
        budget_mib_from(value.as_deref().and_then(|raw| raw.to_str()))
    });
    mib.saturating_mul(1024 * 1024)
}

/// Estimate one profile's layered render-target VRAM from its derived layer resolutions.
pub fn estimate_for_profile(profile: &CityDimensionProfile) -> ProfileVramEstimate {
    let layers = profile.layer_resolutions();
    ProfileVramEstimate {
        side_meters: profile.side_meters(),
        control_rt_side: layers.control_rt_side,
        layer_allocated_bytes: layers.layer_allocated_bytes(),
        control_map_bytes: control_map_family_bytes(layers.control_rt_side),
    }
}

/// Check one profile against an explicit limit (bytes); equality is inside the budget.
pub fn check_vram_budget_with_limit(
    profile: &CityDimensionProfile,
    limit_bytes: u64,
) -> Result<ProfileVramEstimate, VramBudgetExceeded> {
    let estimate = estimate_for_profile(profile);
    if estimate.layer_allocated_bytes > limit_bytes {
        Err(VramBudgetExceeded {
            estimate,
            limit_bytes,
        })
    } else {
        Ok(estimate)
    }
}

/// Check one profile against the process budget ([`budget_bytes`]).
pub fn check_vram_budget(
    profile: &CityDimensionProfile,
) -> Result<ProfileVramEstimate, VramBudgetExceeded> {
    check_vram_budget_with_limit(profile, budget_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(side_meters: u32, control_rt_side: u32) -> CityDimensionProfile {
        let eco = (side_meters / 16).clamp(128, 2048);
        let f0 = (side_meters / 8).clamp(256, 4096);
        let physics = eco.max(512);
        CityDimensionProfile::new(side_meters, eco, f0, physics.min(2048), control_rt_side)
            .expect("test profile is valid")
    }

    const MIB: u64 = 1024 * 1024;

    /// The documented 4/8/32 km estimates with the contour split: 4 km 186.8 MiB,
    /// 8 km 747.3 MiB, 32 km 2041.2 MiB (`combinedContourMapRT` now follows `ecoSide`).
    #[test]
    fn vram_cost_table_for_4_8_and_32_km() {
        let p4 = estimate_for_profile(&profile(4096, 2048));
        assert_eq!(p4.side_meters, 4096);
        assert_eq!(p4.control_rt_side, 2048);
        assert_eq!(p4.control_map_bytes, 64 * MIB);
        assert!((p4.layer_allocated_bytes as f64 / MIB as f64 - 186.8).abs() < 0.1);

        let p8 = estimate_for_profile(&profile(8192, 4096));
        assert_eq!(p8.control_rt_side, 4096);
        assert_eq!(p8.control_map_bytes, 256 * MIB);
        assert!((p8.layer_allocated_bytes as f64 / MIB as f64 - 747.3).abs() < 0.1);

        let p32 = estimate_for_profile(&profile(32768, 4096));
        assert_eq!(p32.side_meters, 32768);
        assert_eq!(p32.control_rt_side, 8192);
        assert_eq!(p32.control_map_bytes, 1024 * MIB);
        assert!((p32.layer_allocated_bytes as f64 / MIB as f64 - 2041.2).abs() < 0.1);
    }

    /// Default 1024 MiB budget: 4 km and 8 km stay custom; 32 km (controlRt 4096, 2041.2 MiB)
    /// exceeds and falls back to vanilla.
    #[test]
    fn default_budget_admits_4_and_8_km_and_refuses_32_km() {
        let limit = budget_mib_from(None) * MIB;
        assert_eq!(limit, DEFAULT_VRAM_BUDGET_MIB * MIB);
        assert!(check_vram_budget_with_limit(&profile(4096, 2048), limit).is_ok());
        assert!(check_vram_budget_with_limit(&profile(8192, 4096), limit).is_ok());
        let exceeded = check_vram_budget_with_limit(&profile(32768, 4096), limit)
            .expect_err("32 km must exceed the default budget");
        assert_eq!(exceeded.estimate.control_rt_side, 8192);
        assert!((exceeded.estimate.layer_allocated_bytes as f64 / MIB as f64 - 2041.2).abs() < 0.1);
        assert_eq!(exceeded.limit_bytes, 1024 * MIB);
        let line = exceeded.warn_line();
        assert!(line.contains("fallback=vanilla"), "{line}");
        assert!(line.contains("side=32768"), "{line}");
        assert!(line.contains("controlRt=8192"), "{line}");
    }

    /// Explicit over/under limits: 747.3 MiB admits 8 km; one byte under refuses it.
    #[test]
    fn explicit_limit_boundary_is_inclusive() {
        let p8 = profile(8192, 4096);
        let estimate = estimate_for_profile(&p8);
        assert!(check_vram_budget_with_limit(&p8, estimate.layer_allocated_bytes).is_ok());
        assert!(check_vram_budget_with_limit(&p8, estimate.layer_allocated_bytes - 1).is_err());
    }

    /// The operator override parses valid MiB values and clamps/ignores invalid ones.
    #[test]
    fn budget_override_parses_and_clamps() {
        assert_eq!(budget_mib_from(None), 1024);
        assert_eq!(budget_mib_from(Some("2048")), 2048);
        assert_eq!(budget_mib_from(Some(" 512 ")), 512);
        assert_eq!(budget_mib_from(Some("8")), MIN_VRAM_BUDGET_MIB);
        assert_eq!(budget_mib_from(Some("999999")), MAX_VRAM_BUDGET_MIB);
        assert_eq!(budget_mib_from(Some("not-a-number")), 1024);
    }
}
