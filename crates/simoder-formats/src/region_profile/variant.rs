//! Per-city layer-density variants and the side-based default resolver.

use std::str::FromStr;

use serde::{Deserialize, Serialize};
use strum::{EnumString, IntoStaticStr};

use super::*;

/// Per-city layer-density variant of the render-target policy.
///
/// The variant is a **per-city declaration** (the optional `layerVariant` field of the region
/// `city` entry). It only changes the density divisors and the per-dimension cap of
/// [`CityDimensionProfile::layer_resolutions`]; the render-target *formats* are unchanged
/// (`R32F` control family, `RGBA8` masks), so the variant never touches shader formats.
///
/// | variant | control | decal | grass | road | cap | default for side |
/// | --- | --- | --- | --- | --- | --- | --- |
/// | [`Self::Quality`] | `side / 2` | `side / 2` | `side / 2` | `side` | `8192` | `2 km`, `4 km` |
/// | [`Self::Balanced`] | `side / 2` | `side / 4` | `side / 2` | `side / 2` | `4096` | `8 km`, `16 km` |
/// | [`Self::Minimal`] | `side / 4` | `side / 8` | `side / 4` | `side / 4` | `2048` | `32 km` |
///
/// `Quality` is byte-identical to the pre-variant policy and is the
/// stored raw default; when no explicit `layerVariant` is declared the effective default is
/// resolved by city side at registration/activation ([`default_layer_variant_for_side`],
/// maintainer decision 2026-12-15). `Balanced` is the documented memory/quality trade-off: control
/// and grass keep the vanilla density, only the `1.0 m/px` roadbed halves to `2.0 m/px`
/// `Minimal` is the weak-GPU fallback.
///
/// The **decal / ground-detail** family (`combinedEcoMapRT`, the layer the
/// decal and lot/overlay-UV programs sample) is `side / 2` under `quality` so it matches the terrain
/// control density; the cheaper variants halve it (`balanced`) and quarter it (`minimal`) instead of
/// keeping the old fixed `ecoSide`. The family has its own floor and ceiling
/// ([`MIN_DECAL_RT_SIDE`], [`MAX_DECAL_RT_SIDE`]) and is never coarser than a declared `ecoSide`.
/// `combinedContourMapRT` is not part of this family: the data-view contour map follows the
/// simulation `ecoSide` (`16 m/cell`), so it stays `128/256/512/1024/2048` at `2/4/8/16/32 km`.
///
/// The string form is single-sourced through `strum` (`"quality"`, `"balanced"`, `"minimal"`,
/// ASCII-case-insensitive) and serialized/deserialized as exactly those names; an unknown value in
/// a persisted TOON/JSON declaration is rejected with an error naming the field and allowed values.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, EnumString, IntoStaticStr,
)]
#[serde(rename_all = "camelCase")]
#[strum(serialize_all = "camelCase", ascii_case_insensitive)]
#[non_exhaustive]
pub enum LayerVariant {
    /// Shipped quality policy: control/grass `side / 2`, road `side`, cap `8192 px` (stored default).
    #[default]
    Quality,
    /// Control/grass `side / 2`, road `side / 2`, every family capped at `4096 px`.
    Balanced,
    /// Control/grass/road `side / 4`, decal `side / 8`, every family capped at `2048 px`; drops the
    /// control-depth target and its mip chain.
    Minimal,
}

impl LayerVariant {
    /// Every variant the policy defines, in [`Self::Quality`], [`Self::Balanced`],
    /// [`Self::Minimal`] order (the order the declaration error names).
    pub const ALL: [Self; 3] = [Self::Quality, Self::Balanced, Self::Minimal];

    /// Stable lowercase name used by declarations, logs and docs.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Quality => "quality",
            Self::Balanced => "balanced",
            Self::Minimal => "minimal",
        }
    }

    /// Per-dimension cap of this variant's layered render targets.
    pub const fn layer_rt_cap(self) -> u32 {
        match self {
            Self::Quality => MAX_LAYER_RT_SIDE,
            Self::Balanced => BALANCED_LAYER_RT_SIDE,
            Self::Minimal => MINIMAL_LAYER_RT_SIDE,
        }
    }

    /// The `(control, grass, road)` density divisors of this variant (`side / divisor`).
    pub const fn density_divisors(self) -> (u32, u32, u32) {
        match self {
            Self::Quality => (
                CONTROL_LAYER_DENSITY_DIVISOR,
                GRASS_LAYER_DENSITY_DIVISOR,
                ROAD_LAYER_DENSITY_DIVISOR,
            ),
            Self::Balanced => (
                CONTROL_LAYER_DENSITY_DIVISOR,
                GRASS_LAYER_DENSITY_DIVISOR,
                2,
            ),
            Self::Minimal => (4, 4, 4),
        }
    }

    /// Density divisor of the decal / ground-detail family (`side / divisor`).
    ///
    /// `Quality` matches the terrain control density (`side / 2`) so ground decals around bridge
    /// supports are no coarser than the terrain mask; `Balanced`
    /// uses `side / 4` and `Minimal` `side / 8`, keeping the family a quality step between the
    /// terrain and the cheaper masks without exceeding the variant VRAM budget.
    pub const fn decal_density_divisor(self) -> u32 {
        match self {
            Self::Quality => DECAL_LAYER_DENSITY_DIVISOR,
            Self::Balanced => 4,
            Self::Minimal => 8,
        }
    }

    /// Per-dimension cap of the decal / ground-detail family: the variant cap, capped at
    /// [`MAX_DECAL_RT_SIDE`].
    pub const fn decal_rt_cap(self) -> u32 {
        self.decal_rt_cap_with(MAX_DECAL_RT_SIDE)
    }

    /// Per-dimension cap of the decal / ground-detail family for an operator-configured ceiling.
    ///
    /// The result is the smaller of this variant's [`Self::layer_rt_cap`] and `configured_cap`;
    /// callers clamp `configured_cap` to [`MIN_DECAL_RT_SIDE`]`..=`[`MAX_LAYER_RT_SIDE`] so the D3D9
    /// texture ceiling always holds.
    pub const fn decal_rt_cap_with(self, configured_cap: u32) -> u32 {
        let variant_cap = self.layer_rt_cap();
        if variant_cap < configured_cap {
            variant_cap
        } else {
            configured_cap
        }
    }

    /// Number of full-size control-family targets the variant arms.
    ///
    /// `Quality`/`Balanced` keep the three retail control targets (`controlMapRT`,
    /// `controlMap4Cpu`, `controlMapDepth`); `Minimal` drops the depth target (and its mip chain)
    /// as the design's memory table assumes.
    pub const fn control_target_count(self) -> u32 {
        match self {
            Self::Quality | Self::Balanced => 3,
            Self::Minimal => 2,
        }
    }

    /// Whether the variant arms a control-depth render target and its mip chain.
    pub const fn has_depth_targets(self) -> bool {
        !matches!(self, Self::Minimal)
    }
}

impl std::fmt::Display for LayerVariant {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Where a profile's [`LayerVariant`] came from: an explicit declaration or the side-based default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LayerVariantSource {
    /// No explicit variant was supplied; the effective variant comes from
    /// [`default_layer_variant_for_side`] at activation.
    #[default]
    Default,
    /// An explicit per-city `layerVariant` declaration; it wins over the side default.
    Config,
}

impl LayerVariantSource {
    /// Stable lowercase token for the `layer-variant` log line and diagnostics.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Config => "config",
        }
    }
}

/// Resolve the maintainer-approved **default** layer variant for a city side.
///
/// | city side | default variant | full 17-record allocation |
/// | --- | --- | --- |
/// | `2048 m` (retail/vanilla) | `quality` | `42.8 MiB` (retail table, unchanged by variants) |
/// | `4096 m` (4 km) | `quality` | `186.8 MiB` |
/// | `8192 m` (8 km) | `balanced` | `507.3 MiB` |
/// | `16384 m` (16 km) | `balanced` | `558.3 MiB` |
/// | `32768 m` (32 km) | `minimal` | `133.3 MiB` |
/// | `65536 m` (64 km) | `minimal` | `133.3 MiB` (layer targets clamped at `8192 px`) |
///
/// Unknown sides — outside `2048..=65536` or not a power of two — fail closed with
/// [`RegionProfileError::InvalidSideMeters`] (the same validation as [`CityDimensionProfile::new`]).
/// An explicit `layerVariant` declaration always wins; this resolver is only used when
/// [`LayerVariantSource::Default`] is in effect.
pub fn default_layer_variant_for_side(
    side_meters: u32,
) -> Result<LayerVariant, RegionProfileError> {
    if !(VANILLA_CITY_SIDE_METERS..=MAX_CUSTOM_CITY_SIDE_METERS).contains(&side_meters)
        || !side_meters.is_power_of_two()
    {
        return Err(RegionProfileError::InvalidSideMeters(side_meters));
    }
    Ok(match side_meters {
        side if side >= 32_768 => LayerVariant::Minimal,
        8192 | 16384 => LayerVariant::Balanced,
        _ => LayerVariant::Quality,
    })
}

/// Deserialize a [`LayerVariant`] name, rejecting an unknown value with a typed field error.
///
/// Returns a `serde` error naming the rejected value and the accepted names
/// (`quality`, `balanced`, `minimal`) so a persisted `layerVariant` typo is actionable instead of
/// silently falling back to the default.
impl<'de> Deserialize<'de> for LayerVariant {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::from_str(&value).map_err(|_| {
            serde::de::Error::custom(format!(
                "layerVariant '{value}' is not a layer variant (expected quality, balanced or minimal)"
            ))
        })
    }
}
