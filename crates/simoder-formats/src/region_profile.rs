#![forbid(unsafe_code)]

//! Validated city dimension profiles shared by the mod manifest layer and the `d3d9` loader.
//!
//! [`CityDimensionProfile`] describes one city `environment`: the world-space side length plus the
//! four secondary raster sizes retail derives from it. Fields are private and validated on both
//! [`CityDimensionProfile::new`] and `Deserialize`, so the invariants (`side_meters >= 2048`,
//! power-of-two bounds, `UpdatePhysicsMap` divisibility) cannot be bypassed by a declaration that
//! simply omits a field.
//!
//! The type lives here, below both `simoder-mods` and `simoder-d3d9`, so a mod manifest can validate
//! its declaration without depending on the loader crate.

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Vanilla SimCity city edge length in meters (`2048 m`).
pub const VANILLA_CITY_SIDE_METERS: u32 = 2048;

/// Fixed world-space width in meters of a single `cZoningGrid` chunk (`256 m`).
pub const ZONING_CHUNK_WIDTH_METERS: u32 = 256;

/// Maximum supported custom city edge length in meters (`32 768 m`).
pub const MAX_CUSTOM_CITY_SIDE_METERS: u32 = 32_768;

/// Validation errors returned when constructing a [`CityDimensionProfile`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RegionProfileError {
    /// `side_meters` must be a power of two in `2048..=32768`.
    #[error("side_meters ({0}) must be a power of two between 2048 and 32768")]
    InvalidSideMeters(u32),
    /// `eco_side` must be a non-zero power of two not exceeding `2048`.
    #[error("eco_side ({0}) must be a non-zero power of two <= 2048")]
    InvalidEcoSide(u32),
    /// `f0_side` must be a power of two in `256..=4096`.
    #[error("f0_side ({0}) must be a power of two between 256 and 4096")]
    InvalidF0Side(u32),
    /// `control_rt_side` must be a power of two in `1024..=4096`.
    #[error("control_rt_side ({0}) must be a power of two between 1024 and 4096")]
    InvalidControlRtSide(u32),
    /// `physics_face` must be non-zero, divisible by `eco_side`, and divide `control_rt_side`.
    #[error(
        "physics_face ({physics_face}) must be > 0, divisible by eco_side ({eco_side}), and divide control_rt_side ({control_rt_side})"
    )]
    IncompatiblePhysicsFace {
        /// Requested terrain physics face resolution.
        physics_face: u32,
        /// Requested `cEcoGame` grid side.
        eco_side: u32,
        /// Requested `controlMap*` render target side.
        control_rt_side: u32,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawCityDimensionProfile {
    side_meters: u32,
    eco_side: u32,
    f0_side: u32,
    physics_face: u32,
    control_rt_side: u32,
}

/// Dimension parameters describing one custom or vanilla city `environment`.
///
/// Fields are private and validated on both [`Self::new`] and [`Deserialize`] so invariants
/// (`side_meters >= 2048`, power-of-two bounds, `UpdatePhysicsMap` divisibility) cannot be bypassed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawCityDimensionProfile", rename_all = "camelCase")]
pub struct CityDimensionProfile {
    side_meters: u32,
    eco_side: u32,
    f0_side: u32,
    physics_face: u32,
    control_rt_side: u32,
}

impl TryFrom<RawCityDimensionProfile> for CityDimensionProfile {
    type Error = RegionProfileError;

    fn try_from(raw: RawCityDimensionProfile) -> Result<Self, Self::Error> {
        Self::new(
            raw.side_meters,
            raw.eco_side,
            raw.f0_side,
            raw.physics_face,
            raw.control_rt_side,
        )
    }
}

impl CityDimensionProfile {
    /// Construct and validate a [`CityDimensionProfile`].
    ///
    /// Enforces power-of-two bounds and the integer divisibility invariants required by
    /// `UpdatePhysicsMap` (`physics_face % eco_side == 0` and `control_rt_side % physics_face == 0`).
    pub fn new(
        side_meters: u32,
        eco_side: u32,
        f0_side: u32,
        physics_face: u32,
        control_rt_side: u32,
    ) -> Result<Self, RegionProfileError> {
        if !(VANILLA_CITY_SIDE_METERS..=MAX_CUSTOM_CITY_SIDE_METERS).contains(&side_meters)
            || !side_meters.is_power_of_two()
        {
            return Err(RegionProfileError::InvalidSideMeters(side_meters));
        }
        if eco_side == 0 || eco_side > 2048 || !eco_side.is_power_of_two() {
            return Err(RegionProfileError::InvalidEcoSide(eco_side));
        }
        if !(256..=4096).contains(&f0_side) || !f0_side.is_power_of_two() {
            return Err(RegionProfileError::InvalidF0Side(f0_side));
        }
        if !(1024..=4096).contains(&control_rt_side) || !control_rt_side.is_power_of_two() {
            return Err(RegionProfileError::InvalidControlRtSide(control_rt_side));
        }
        if physics_face == 0
            || !physics_face.is_multiple_of(eco_side)
            || !control_rt_side.is_multiple_of(physics_face)
        {
            return Err(RegionProfileError::IncompatiblePhysicsFace {
                physics_face,
                eco_side,
                control_rt_side,
            });
        }
        Ok(Self {
            side_meters,
            eco_side,
            f0_side,
            physics_face,
            control_rt_side,
        })
    }

    /// Standard retail `2048 m` city profile.
    pub const fn vanilla() -> Self {
        Self {
            side_meters: VANILLA_CITY_SIDE_METERS,
            eco_side: 128,
            f0_side: 256,
            physics_face: 256,
            control_rt_side: 1024,
        }
    }

    /// World-space city side length in meters (`2048`..`32768`).
    pub const fn side_meters(&self) -> u32 {
        self.side_meters
    }

    /// `cEcoGame` simulation grid cells per edge.
    pub const fn eco_side(&self) -> u32 {
        self.eco_side
    }

    /// Authored original-height (`0x03E421F0`) F0 field pixels per edge.
    ///
    /// `256` is the retail `256 × 256` tile; a custom city authors `f0_side` samples across
    /// `±side_meters / 2` and the `PointSampleOriginalHeight` sampler seam maps the world point to
    /// that field (rather than the retail `256`-column mapping).
    pub const fn f0_side(&self) -> u32 {
        self.f0_side
    }

    /// Terrain physics face resolution.
    pub const fn physics_face(&self) -> u32 {
        self.physics_face
    }

    /// `controlMap*` render-target resolution (`1024`, `2048`, or `4096`).
    pub const fn control_rt_side(&self) -> u32 {
        self.control_rt_side
    }

    /// Return `true` when this profile matches stock `2048 m` dimensions.
    pub const fn is_vanilla(&self) -> bool {
        self.side_meters == VANILLA_CITY_SIDE_METERS
            && self.eco_side == 128
            && self.f0_side == 256
            && self.physics_face == 256
            && self.control_rt_side == 1024
    }

    /// Half-extent in meters (`side_meters / 2`), matching `terrainScale` / `stampHalf`.
    pub fn half_extent_meters(&self) -> f32 {
        self.side_meters as f32 * 0.5
    }

    /// Number of `256 m` `cZoningGrid` chunks along one edge: `(side_meters / 256) - 1`.
    pub const fn chunk_grid_side(&self) -> u32 {
        (self.side_meters / ZONING_CHUNK_WIDTH_METERS) - 1
    }

    /// Total `cZoningGrid` chunk slots (`chunk_grid_side²`, e.g. `16_129` for `32 768 m`).
    pub const fn chunk_count(&self) -> usize {
        let side = self.chunk_grid_side() as usize;
        side * side
    }

    /// Bit shift (`log2(f0_side)`, `8..12`) of the original-height F0 row stride.
    ///
    /// The `PointSampleOriginalHeight` sampler flattens its `(row, column)` pair to
    /// `row << 8 | column`; the sampler seam shifts by this value so an `f0_side`-column field is
    /// addressed with the correct row stride.
    pub const fn f0_shift(&self) -> u8 {
        self.f0_side.trailing_zeros() as u8
    }

    /// Constant vector loaded into shader slot `730` (`flatteningExpansion`).
    pub fn flattening_slot_730(&self) -> [f32; 4] {
        [1.0, 0.0, 1.0 / (self.side_meters as f32), 0.5]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vanilla_profile_matches_stock_dimensions() {
        let vanilla = CityDimensionProfile::vanilla();
        assert!(vanilla.is_vanilla());
        assert_eq!(vanilla.side_meters(), 2048);
        assert_eq!(vanilla.chunk_grid_side(), 7);
        assert_eq!(vanilla.chunk_count(), 49);
        assert_eq!(vanilla.half_extent_meters(), 1024.0);
    }

    #[test]
    fn every_field_bound_is_enforced() {
        assert_eq!(
            CityDimensionProfile::new(3000, 128, 256, 256, 1024),
            Err(RegionProfileError::InvalidSideMeters(3000))
        );
        assert_eq!(
            CityDimensionProfile::new(4096, 0, 512, 512, 2048),
            Err(RegionProfileError::InvalidEcoSide(0))
        );
        assert!(matches!(
            CityDimensionProfile::new(8192, 512, 1024, 256, 2048),
            Err(RegionProfileError::IncompatiblePhysicsFace { .. })
        ));
    }

    #[test]
    fn a_valid_custom_profile_exposes_its_derived_shape() {
        let profile = CityDimensionProfile::new(32_768, 512, 4096, 1024, 4096).unwrap();
        assert_eq!(profile.chunk_grid_side(), 127);
        assert_eq!(profile.chunk_count(), 16_129);
        assert_eq!(profile.f0_shift(), 12);
        assert_eq!(profile.flattening_slot_730()[2], 1.0 / 32_768.0);
    }

    #[test]
    fn deserialization_cannot_bypass_validation() {
        let bad = r#"{"sideMeters":3000,"ecoSide":128,"f0Side":256,"physicsFace":256,"controlRtSide":1024}"#;
        assert!(serde_json::from_str::<CityDimensionProfile>(bad).is_err());
    }
}
