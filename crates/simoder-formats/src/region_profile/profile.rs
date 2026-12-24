//! Validated city dimension profile type, validation rules and intrinsic accessors.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::*;

/// Validation errors returned when constructing a [`CityDimensionProfile`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RegionProfileError {
    /// `side_meters` must be a power of two in `2048..=65536`.
    #[error("side_meters ({0}) must be a power of two between 2048 and 65536")]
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
#[serde(deny_unknown_fields)]
struct RawCityDimensionProfile {
    side_meters: u32,
    eco_side: u32,
    f0_side: u32,
    physics_face: u32,
    control_rt_side: u32,
    /// Explicit per-city `layerVariant`; absent means the side-based default resolver applies.
    #[serde(default)]
    layer_variant: Option<LayerVariant>,
}

/// Dimension parameters describing one custom or vanilla city `environment`.
///
/// Fields are private and validated on both [`Self::new`] and [`Deserialize`] so invariants
/// (`side_meters >= 2048`, power-of-two bounds, `UpdatePhysicsMap` divisibility) cannot be bypassed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawCityDimensionProfile", rename_all = "camelCase")]
pub struct CityDimensionProfile {
    pub(super) side_meters: u32,
    pub(super) eco_side: u32,
    pub(super) f0_side: u32,
    pub(super) physics_face: u32,
    pub(super) control_rt_side: u32,
    pub(super) layer_variant: LayerVariant,
    /// Whether `layer_variant` was declared explicitly or is the stored pre-resolution default.
    #[serde(skip)]
    pub(super) layer_variant_source: LayerVariantSource,
}

impl TryFrom<RawCityDimensionProfile> for CityDimensionProfile {
    type Error = RegionProfileError;

    fn try_from(raw: RawCityDimensionProfile) -> Result<Self, Self::Error> {
        let profile = Self::new(
            raw.side_meters,
            raw.eco_side,
            raw.f0_side,
            raw.physics_face,
            raw.control_rt_side,
        )?;
        Ok(match raw.layer_variant {
            Some(variant) => profile.with_layer_variant(variant),
            None => profile,
        })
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
            layer_variant: LayerVariant::Quality,
            layer_variant_source: LayerVariantSource::Default,
        })
    }

    /// Return this profile with its per-city [`LayerVariant`] replaced.
    ///
    /// This marks the variant as explicitly configured ([`LayerVariantSource::Config`]) so it wins
    /// over [`default_layer_variant_for_side`] at activation. The variant never affects validation,
    /// only [`Self::layer_resolutions`].
    pub const fn with_layer_variant(mut self, layer_variant: LayerVariant) -> Self {
        self.layer_variant = layer_variant;
        self.layer_variant_source = LayerVariantSource::Config;
        self
    }

    /// Where this profile's stored variant came from (`default` or explicit `config`).
    pub const fn layer_variant_source(&self) -> LayerVariantSource {
        self.layer_variant_source
    }

    /// Resolve the effective variant: explicit declaration wins; otherwise the side-based default.
    ///
    /// Fails closed for an invalid side with [`RegionProfileError::InvalidSideMeters`].
    pub fn resolved_layer_variant(&self) -> Result<LayerVariant, RegionProfileError> {
        match self.layer_variant_source {
            LayerVariantSource::Config => Ok(self.layer_variant),
            LayerVariantSource::Default => default_layer_variant_for_side(self.side_meters),
        }
    }

    /// Return this profile with its effective variant materialized (source preserved).
    ///
    /// An explicit [`LayerVariantSource::Config`] profile is returned unchanged; a default profile
    /// gets the [`default_layer_variant_for_side`] variant while keeping `source=default` for the
    /// `layer-variant` log line. The registry applies this on registration/adoption so every
    /// runtime consumer (`layer_resolutions`, budget, RenderScript, logs) sees the resolved variant.
    pub fn resolve_layer_variant(mut self) -> Result<Self, RegionProfileError> {
        if self.layer_variant_source == LayerVariantSource::Default {
            self.layer_variant = default_layer_variant_for_side(self.side_meters)?;
        }
        Ok(self)
    }

    /// Standard retail `2048 m` city profile.
    pub const fn vanilla() -> Self {
        Self {
            side_meters: VANILLA_CITY_SIDE_METERS,
            eco_side: 128,
            f0_side: 256,
            physics_face: 256,
            control_rt_side: 1024,
            layer_variant: LayerVariant::Quality,
            layer_variant_source: LayerVariantSource::Default,
        }
    }

    /// World-space city side length in meters (`2048`..`65536`).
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

    /// Side of the near terrain height and normal render targets (`cTerrainHeightMap::Init`).
    ///
    /// Vanilla and the menu / RegionView keep the retail `256²` (`8 m/px`,
    /// [`RETAIL_TERRAIN_HEIGHT_RT_SIDE`]) so the retail mount stays byte-identical. A custom city
    /// uses the **Vanilla `8 m/px`** density ([`TERRAIN_HEIGHT_RT_METERS_PER_PIXEL`]), i.e.
    /// `side_meters / 8`, which equals the authored `f0_side` (`<`[`CityDimensionProfile::f0_side`]`>`):
    ///
    /// | city side | `height_rt_side` | density |
    /// | --- | --- | --- |
    /// | `2048 m` (retail) | `256` | `8 m/px` (retail replay) |
    /// | `4096 m` | `512` | `8 m/px` |
    /// | `8192 m` | `1024` | `8 m/px` |
    /// | `16384 m` | `2048` | `8 m/px` |
    /// | `32768 m` | `4096` | `8 m/px` |
    ///
    /// A Vanilla `2048 m` city binds its height and normal targets at `256²` (`8 m/px`); the
    /// `8 km` near height/normal maps at `1024²` therefore have the same texel density as Vanilla,
    /// and the `f0_side` F0 raster keeps the same density. The normal map follows the same side
    /// (the paired `H6`/`H7` push). A denser near height map is not the default: it is a
    /// quality option, and an `8 km` A/B showed it does not remove the road-mask fill.
    pub const fn height_rt_side(&self) -> u32 {
        if self.is_vanilla() {
            return RETAIL_TERRAIN_HEIGHT_RT_SIDE;
        }
        let derived = self.side_meters / TERRAIN_HEIGHT_RT_METERS_PER_PIXEL;
        if derived > MAX_LAYER_RT_SIDE {
            MAX_LAYER_RT_SIDE
        } else {
            derived
        }
    }

    /// Terrain physics face resolution.
    pub const fn physics_face(&self) -> u32 {
        self.physics_face
    }

    /// `controlMap*` render-target resolution (`1024`, `2048`, or `4096`).
    pub const fn control_rt_side(&self) -> u32 {
        self.control_rt_side
    }

    /// Per-city layer-density variant (`quality` unless the declaration chose otherwise).
    ///
    /// The variant is an input of [`Self::layer_resolutions`] besides `side_meters`, so a consumer
    /// that caches a table keyed by city side alone would keep a stale density after a per-city
    /// variant change.
    pub const fn layer_variant(&self) -> LayerVariant {
        self.layer_variant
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
