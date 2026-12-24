#![forbid(unsafe_code)]

//! Player/hardware renderer configuration schema (`renderer:` in `config.toon`).
//!
//! Mods declare only **world facts** (`sideMeters`, region extent, authored rasters) in
//! `region.toon` / Schema 4. Hardware rendering quality (Render Distance, Near-Ring decal density,
//! Fog, VRAM budget for the 32-bit x86 process, and per-frame dirty-chunk budget) belongs to the
//! player and Simoder via [`RendererConfig`].
//!
//! Four curated [`RendererPreset`] values (`low`, `balanced`, `high`, `ultra`) cover standard
//! hardware profiles, while [`RendererPreset::Custom`] unlocks explicit overrides of every
//! advanced parameter with strict bounds preventing x86 address-space exhaustion.

use serde::{Deserialize, Serialize};
use strum::{EnumString, IntoStaticStr, VariantArray};

use crate::FormatError;

/// World edge of one chunk in meters (aligned 1:1 with `cZoningGrid` and 1/8 of the 2048 m SVT page).
pub const RENDERER_CHUNK_SIZE_METERS: u32 = 256;

/// Minimum allowed Render Distance in `256 m` chunks (`1 024 m` radius).
pub const MIN_RENDER_DISTANCE_CHUNKS: u32 = 4;
/// Maximum allowed Render Distance in `256 m` chunks (`32 768 m` radius, covering a maximum-size
/// `65 536 m` city from its centre). The actual memory cost is bounded by
/// [`MAX_VRAM_BUDGET_MIB`] and the chunk-atlas budget, not by this tuning cap.
pub const MAX_RENDER_DISTANCE_CHUNKS: u32 = 128;

/// Minimum allowed high-resolution Near Ring radius in `256 m` chunks (`256 m`).
pub const MIN_NEAR_RING_CHUNKS: u32 = 1;
/// Maximum allowed high-resolution Near Ring radius in `256 m` chunks (`8 192 m`); the resolved
/// near ring must also not exceed `renderDistanceChunks`.
pub const MAX_NEAR_RING_CHUNKS: u32 = 32;

/// Minimum fog start ratio as a percentage of `renderDistanceChunks * 256 m`.
pub const MIN_FOG_START_PERCENT: u8 = 30;
/// Maximum fog start ratio as a percentage of `renderDistanceChunks * 256 m`.
pub const MAX_FOG_START_PERCENT: u8 = 95;
/// Minimum fog full-opacity ratio as a percentage of `renderDistanceChunks * 256 m`.
pub const MIN_FOG_END_PERCENT: u8 = 50;
/// Maximum fog full-opacity ratio as a percentage of `renderDistanceChunks * 256 m`.
pub const MAX_FOG_END_PERCENT: u8 = 100;

/// Minimum GPU chunk-atlas VRAM budget in MiB.
pub const MIN_VRAM_BUDGET_MIB: u32 = 32;
/// Hard x86 32-bit safety ceiling for chunk-atlas VRAM budget in MiB.
pub const MAX_VRAM_BUDGET_MIB: u32 = 512;

/// Minimum dirty chunks rasterized per presented frame.
pub const MIN_CHUNKS_PER_FRAME_BUDGET: u32 = 1;
/// Maximum dirty chunks rasterized per presented frame. A tuning cap for frame pacing; it never
/// increases total memory (the chunk-atlas and VRAM budget bound residency).
pub const MAX_CHUNKS_PER_FRAME_BUDGET: u32 = 256;

/// Default fog start percentage for [`FogMode::Auto`].
pub const DEFAULT_AUTO_FOG_START_PERCENT: u8 = 70;
/// Default fog end percentage for [`FogMode::Auto`].
pub const DEFAULT_AUTO_FOG_END_PERCENT: u8 = 98;

/// Default terrain control-map density: `2` world meters per texel — the **retail Vanilla anchor**.
///
/// The retail `2048 m` city binds the control-map family at `1024 px` (`1024 px` across `2048 m`
/// = `2 m/px`; the OpenSCP `WIDTHS` retail table and the anchor). A
/// custom city keeps the same texel density (`4096 px` at `8 km`, `8192 px` at `16 km`, capped at
/// `8192` beyond). `4` or `8` coarsen the texel size (lower the mask / ground-detail resolution)
/// for every city, Vanilla included; `1` doubles it.
pub const DEFAULT_CONTROL_MAP_METERS_PER_PIXEL: u32 = 2;
/// Finest allowed terrain control-map density (`1 m/px`, twice as fine as the retail Vanilla 2 m/px).
pub const MIN_CONTROL_MAP_METERS_PER_PIXEL: u32 = 1;
/// Coarsest allowed terrain control-map density (`8 m/px`, four times coarser than Vanilla).
pub const MAX_CONTROL_MAP_METERS_PER_PIXEL: u32 = 8;
/// Largest control-map side the D3D9 device can hold (`MaxTextureWidth` = `8192`).
pub const MAX_CONTROL_MAP_SIDE: u32 = 8192;

/// Hardware quality preset for the 100% chunk-based D3D9 renderer.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    EnumString,
    IntoStaticStr,
    VariantArray,
)]
#[serde(rename_all = "kebab-case")]
#[strum(serialize_all = "kebab-case", ascii_case_insensitive)]
pub enum RendererPreset {
    /// Compact VRAM footprint (`64 MiB`, `R = 5` chunks = `1.28 km`, Vanilla `2.0 m/px` decals).
    Low,
    /// Recommended default (`128 MiB`, `R = 8` chunks = `2.05 km`, Near Ring `1.0 m/px` decals).
    #[default]
    Balanced,
    /// Wide view (`256 MiB`, `R = 12` chunks = `3.07 km`, Near Ring `1.0 m/px` decals).
    High,
    /// Maximum horizon (`384 MiB`, `R = 16` chunks = `4.10 km`, Near Ring `1.0 m/px` decals).
    Ultra,
    /// Unlocks manual tuning of every advanced renderer field in [`RendererConfig`].
    Custom,
}

impl RendererPreset {
    /// Stable kebab-case identifier used in `config.toon` and logs.
    pub fn as_str(self) -> &'static str {
        self.into()
    }

    /// Terrain-mesh density factor selected by this renderer preset (Phase B).
    ///
    /// `Low` keeps the retail `cTerrainRegion` LOD grid counts (`1×`: 61×61 X / 41×41 Z at
    /// Vanilla-style density); `Balanced` doubles them (`2×`: 121×121 / 81×81, ~17 m cells on a
    /// `2048 m` chunk); `High` and `Ultra` quadruple them (`4×`: 241×241 / 161×161, ~8.5 m);
    /// `Custom` falls back to `2×`. The factor scales only the visible `cTerrainRegion` LOD grid
    /// on custom cities; Vanilla (`2048 m`) always replays retail. The `4×` cap is the 16-bit
    /// index ceiling (`241 × 241 = 58 081` vertices < `65 536`).
    pub const fn terrain_mesh_scale(self) -> u32 {
        match self {
            Self::Low => 1,
            Self::Balanced | Self::Custom => 2,
            Self::High | Self::Ultra => 4,
        }
    }

    /// Baseline [`ResolvedRendererConfig`] values implied by this preset (used directly for
    /// non-`Custom` presets, and as fallback defaults for omitted fields in `Custom`).
    pub const fn baseline(self, chunked_rendering: bool) -> ResolvedRendererConfig {
        match self {
            Self::Low => ResolvedRendererConfig {
                chunked_rendering,
                preset: self,
                render_distance_chunks: 5,
                near_ring_chunks: 2,
                fog_mode: FogMode::Auto,
                fog_start_percent: DEFAULT_AUTO_FOG_START_PERCENT,
                fog_end_percent: DEFAULT_AUTO_FOG_END_PERCENT,
                vram_budget_mib: 64,
                chunks_per_frame_budget: 2,
                near_decal_high_res: false,
                control_map_meters_per_pixel: DEFAULT_CONTROL_MAP_METERS_PER_PIXEL,
            },
            Self::Balanced | Self::Custom => ResolvedRendererConfig {
                chunked_rendering,
                preset: self,
                render_distance_chunks: 8,
                near_ring_chunks: 4,
                fog_mode: FogMode::Auto,
                fog_start_percent: DEFAULT_AUTO_FOG_START_PERCENT,
                fog_end_percent: DEFAULT_AUTO_FOG_END_PERCENT,
                vram_budget_mib: 128,
                chunks_per_frame_budget: 4,
                near_decal_high_res: true,
                control_map_meters_per_pixel: DEFAULT_CONTROL_MAP_METERS_PER_PIXEL,
            },
            Self::High => ResolvedRendererConfig {
                chunked_rendering,
                preset: self,
                render_distance_chunks: 12,
                near_ring_chunks: 5,
                fog_mode: FogMode::Auto,
                fog_start_percent: DEFAULT_AUTO_FOG_START_PERCENT,
                fog_end_percent: DEFAULT_AUTO_FOG_END_PERCENT,
                vram_budget_mib: 256,
                chunks_per_frame_budget: 8,
                near_decal_high_res: true,
                control_map_meters_per_pixel: DEFAULT_CONTROL_MAP_METERS_PER_PIXEL,
            },
            Self::Ultra => ResolvedRendererConfig {
                chunked_rendering,
                preset: self,
                render_distance_chunks: 16,
                near_ring_chunks: 6,
                fog_mode: FogMode::Auto,
                fog_start_percent: DEFAULT_AUTO_FOG_START_PERCENT,
                fog_end_percent: DEFAULT_AUTO_FOG_END_PERCENT,
                vram_budget_mib: 384,
                chunks_per_frame_budget: 12,
                near_decal_high_res: true,
                control_map_meters_per_pixel: DEFAULT_CONTROL_MAP_METERS_PER_PIXEL,
            },
        }
    }
}

/// Fog curve policy tied to the active chunk Render Distance.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    EnumString,
    IntoStaticStr,
    VariantArray,
)]
#[serde(rename_all = "kebab-case")]
#[strum(serialize_all = "kebab-case", ascii_case_insensitive)]
pub enum FogMode {
    /// Align fog fade (`70%..98%`) automatically to `renderDistanceChunks * 256 m`.
    #[default]
    Auto,
    /// Leave the retail game fog parameters untouched (coarse `512²` fallback covers the horizon).
    Vanilla,
    /// Use explicit `fogStartPercent` / `fogEndPercent` ratios relative to Render Distance.
    Custom,
}

impl FogMode {
    /// Stable kebab-case identifier used in `config.toon` and logs.
    pub fn as_str(self) -> &'static str {
        self.into()
    }
}

/// Persisted `renderer:` preference table in `config.toon`.
///
/// Unknown nested keys are collected by `LoaderConfig::unknown_config_keys`, while invalid numeric
/// ranges on declared fields are rejected cleanly with [`FormatError::ConfigValidation`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RendererConfig {
    /// Master switch for the unified 100% chunk-based D3D9 renderer (default `true`).
    #[serde(alias = "chunked_rendering")]
    pub chunked_rendering: bool,
    /// Active quality preset (`low`, `balanced`, `high`, `ultra`, or `custom`).
    pub preset: RendererPreset,
    /// Advanced override (`preset: custom`): active radius around camera in `256 m` chunks (`4..=24`).
    #[serde(
        alias = "render_distance_chunks",
        skip_serializing_if = "Option::is_none"
    )]
    pub render_distance_chunks: Option<u32>,
    /// Advanced override (`preset: custom`): high-res Near Ring radius in `256 m` chunks (`1..=8`).
    #[serde(alias = "near_ring_chunks", skip_serializing_if = "Option::is_none")]
    pub near_ring_chunks: Option<u32>,
    /// Advanced override (`preset: custom`): fog curve mode (`auto`, `vanilla`, `custom`).
    #[serde(alias = "fog_mode", skip_serializing_if = "Option::is_none")]
    pub fog_mode: Option<FogMode>,
    /// Advanced override (`preset: custom` + `fogMode: custom`): fog start ratio (`30..=95`).
    #[serde(alias = "fog_start_percent", skip_serializing_if = "Option::is_none")]
    pub fog_start_percent: Option<u8>,
    /// Advanced override (`preset: custom` + `fogMode: custom`): fog full-opacity ratio (`50..=100`).
    #[serde(alias = "fog_end_percent", skip_serializing_if = "Option::is_none")]
    pub fog_end_percent: Option<u8>,
    /// Advanced override (`preset: custom`): hard GPU atlas VRAM ceiling in MiB (`32..=512`).
    #[serde(
        alias = "vramBudgetMiB",
        alias = "vram_budget_mib",
        skip_serializing_if = "Option::is_none"
    )]
    pub vram_budget_mib: Option<u32>,
    /// Advanced override (`preset: custom`): max dirty chunks rasterized per frame (`1..=32`).
    #[serde(
        alias = "chunks_per_frame_budget",
        skip_serializing_if = "Option::is_none"
    )]
    pub chunks_per_frame_budget: Option<u32>,
    /// Advanced override (`preset: custom`): whether Near Ring decal/road chunks use `1.0 m/px` (`256 px`).
    #[serde(alias = "near_decal_high_res", skip_serializing_if = "Option::is_none")]
    pub near_decal_high_res: Option<bool>,
    /// Global terrain control-map density in world meters per texel (`1`, `2`, `4`, or `8`).
    ///
    /// `2` (default) is the retail Vanilla anchor (`1024 px` per `2048 m`). Unlike the `preset`
    /// advanced overrides, this quality setting applies with every preset and to every city —
    /// Vanilla and custom — so `4` halves (and `1` doubles) the mask / ground-detail resolution
    /// over the whole map: `2048 m` → `512`/`2048 px`, `8 km` → `2048`/`8192 px`.
    #[serde(
        alias = "control_map_meters_per_pixel",
        skip_serializing_if = "Option::is_none"
    )]
    pub control_map_meters_per_pixel: Option<u32>,
}

impl Default for RendererConfig {
    fn default() -> Self {
        Self {
            chunked_rendering: true,
            preset: RendererPreset::Balanced,
            render_distance_chunks: None,
            near_ring_chunks: None,
            fog_mode: None,
            fog_start_percent: None,
            fog_end_percent: None,
            vram_budget_mib: None,
            chunks_per_frame_budget: None,
            near_decal_high_res: None,
            control_map_meters_per_pixel: None,
        }
    }
}

/// Concrete, validated renderer settings consumed by the runtime chunk renderer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedRendererConfig {
    /// Whether the unified 100% chunk-based D3D9 renderer is active.
    pub chunked_rendering: bool,
    /// Preset that produced this resolved configuration.
    pub preset: RendererPreset,
    /// Active chunk streaming radius around the camera (`4..=24` chunks of `256 m`).
    pub render_distance_chunks: u32,
    /// High-res Near Ring radius around the camera (`1..=8`, always `<= render_distance_chunks`).
    pub near_ring_chunks: u32,
    /// Fog blending mode aligned with Render Distance.
    pub fog_mode: FogMode,
    /// Fog start distance as a percentage of Render Distance (`30..=95`).
    pub fog_start_percent: u8,
    /// Fog full-opacity distance as a percentage of Render Distance (`50..=100`, `> fog_start_percent`).
    pub fog_end_percent: u8,
    /// Hard VRAM ceiling for all chunk atlases combined, in MiB (`32..=512`).
    pub vram_budget_mib: u32,
    /// Maximum dirty chunks rasterized per presented frame (`1..=32`).
    pub chunks_per_frame_budget: u32,
    /// Whether Near Ring decal/roadbed chunks run at `1.0 m/px` (`256 px/chunk`) vs Vanilla `2.0 m/px` (`128 px/chunk`).
    pub near_decal_high_res: bool,
    /// Terrain control-map density in world meters per texel (`1`, `2`, `4`, or `8`).
    ///
    /// `2` matches the retail Vanilla texel density (`1024 px` per `2048 m`).
    pub control_map_meters_per_pixel: u32,
}

impl ResolvedRendererConfig {
    /// Terrain-mesh density factor for the active preset (see [`RendererPreset::terrain_mesh_scale`]).
    pub const fn terrain_mesh_scale(self) -> u32 {
        self.preset.terrain_mesh_scale()
    }

    /// Render Distance radius in world meters (`render_distance_chunks * 256`).
    pub const fn render_distance_meters(self) -> u32 {
        self.render_distance_chunks * RENDERER_CHUNK_SIZE_METERS
    }

    /// Near Ring radius in world meters (`near_ring_chunks * 256`).
    pub const fn near_ring_meters(self) -> u32 {
        self.near_ring_chunks * RENDERER_CHUNK_SIZE_METERS
    }

    /// Total chunk-atlas VRAM budget in bytes.
    pub const fn vram_budget_bytes(self) -> u64 {
        (self.vram_budget_mib as u64) * 1024 * 1024
    }

    /// Fog start distance in world meters.
    pub fn fog_start_meters(self) -> f32 {
        (self.render_distance_meters() as f32) * (f32::from(self.fog_start_percent) / 100.0)
    }

    /// Fog full-opacity end distance in world meters.
    pub fn fog_end_meters(self) -> f32 {
        (self.render_distance_meters() as f32) * (f32::from(self.fog_end_percent) / 100.0)
    }

    /// Target side of the engine terrain control-map render target for a city of `side_meters`.
    ///
    /// `side_meters / control_map_meters_per_pixel`, clamped to [`MAX_CONTROL_MAP_SIDE`]. With
    /// the default `2 m/px` this is the retail Vanilla `1024 px` for a `2048 m` city, `2048 px`
    /// for `4 km`, `4096 px` for `8 km` and `8192 px` (clamped) for `16 km`+ — the same `2 m/px`
    /// texel density as Vanilla at any city size; `4`/`8 m/px` halve/quarter both, `1 m/px`
    /// doubles both.
    pub fn control_map_side(self, side_meters: u32) -> u32 {
        let side = side_meters / self.control_map_meters_per_pixel.max(1);
        side.clamp(1, MAX_CONTROL_MAP_SIDE)
    }
}

impl RendererConfig {
    /// Validate declared fields and resolve the active [`ResolvedRendererConfig`].
    ///
    /// Advanced fields are always range-checked when present (so typos or out-of-range values
    /// surface immediately), and are applied onto the baseline only when
    /// `self.preset == RendererPreset::Custom`.
    pub fn resolve(&self) -> Result<ResolvedRendererConfig, FormatError> {
        if let Some(rd) = self.render_distance_chunks
            && !(MIN_RENDER_DISTANCE_CHUNKS..=MAX_RENDER_DISTANCE_CHUNKS).contains(&rd)
        {
            return Err(FormatError::ConfigValidation(format!(
                "renderer.renderDistanceChunks must be in {MIN_RENDER_DISTANCE_CHUNKS}..={MAX_RENDER_DISTANCE_CHUNKS} (found {rd})"
            )));
        }
        if let Some(near) = self.near_ring_chunks
            && !(MIN_NEAR_RING_CHUNKS..=MAX_NEAR_RING_CHUNKS).contains(&near)
        {
            return Err(FormatError::ConfigValidation(format!(
                "renderer.nearRingChunks must be in {MIN_NEAR_RING_CHUNKS}..={MAX_NEAR_RING_CHUNKS} (found {near})"
            )));
        }
        if let Some(start) = self.fog_start_percent
            && !(MIN_FOG_START_PERCENT..=MAX_FOG_START_PERCENT).contains(&start)
        {
            return Err(FormatError::ConfigValidation(format!(
                "renderer.fogStartPercent must be in {MIN_FOG_START_PERCENT}..={MAX_FOG_START_PERCENT} (found {start})"
            )));
        }
        if let Some(end) = self.fog_end_percent
            && !(MIN_FOG_END_PERCENT..=MAX_FOG_END_PERCENT).contains(&end)
        {
            return Err(FormatError::ConfigValidation(format!(
                "renderer.fogEndPercent must be in {MIN_FOG_END_PERCENT}..={MAX_FOG_END_PERCENT} (found {end})"
            )));
        }
        if let Some(vram) = self.vram_budget_mib
            && !(MIN_VRAM_BUDGET_MIB..=MAX_VRAM_BUDGET_MIB).contains(&vram)
        {
            return Err(FormatError::ConfigValidation(format!(
                "renderer.vramBudgetMiB must be in {MIN_VRAM_BUDGET_MIB}..={MAX_VRAM_BUDGET_MIB} (found {vram})"
            )));
        }
        if let Some(budget) = self.chunks_per_frame_budget
            && !(MIN_CHUNKS_PER_FRAME_BUDGET..=MAX_CHUNKS_PER_FRAME_BUDGET).contains(&budget)
        {
            return Err(FormatError::ConfigValidation(format!(
                "renderer.chunksPerFrameBudget must be in {MIN_CHUNKS_PER_FRAME_BUDGET}..={MAX_CHUNKS_PER_FRAME_BUDGET} (found {budget})"
            )));
        }
        if let Some(mpp) = self.control_map_meters_per_pixel
            && (!(MIN_CONTROL_MAP_METERS_PER_PIXEL..=MAX_CONTROL_MAP_METERS_PER_PIXEL)
                .contains(&mpp)
                || !mpp.is_power_of_two())
        {
            return Err(FormatError::ConfigValidation(format!(
                "renderer.controlMapMetersPerPixel must be a power of two in \
                 {MIN_CONTROL_MAP_METERS_PER_PIXEL}..={MAX_CONTROL_MAP_METERS_PER_PIXEL} (found {mpp})"
            )));
        }

        let mut resolved = self.preset.baseline(self.chunked_rendering);
        // Global quality setting: applied with every preset (Vanilla and custom cities alike),
        // unlike the `custom`-preset-only advanced overrides below.
        if let Some(mpp) = self.control_map_meters_per_pixel {
            resolved.control_map_meters_per_pixel = mpp;
        }
        if self.preset == RendererPreset::Custom {
            if let Some(rd) = self.render_distance_chunks {
                resolved.render_distance_chunks = rd;
            }
            if let Some(near) = self.near_ring_chunks {
                resolved.near_ring_chunks = near;
            }
            if let Some(mode) = self.fog_mode {
                resolved.fog_mode = mode;
            }
            if let Some(start) = self.fog_start_percent {
                resolved.fog_start_percent = start;
            }
            if let Some(end) = self.fog_end_percent {
                resolved.fog_end_percent = end;
            }
            if let Some(vram) = self.vram_budget_mib {
                resolved.vram_budget_mib = vram;
            }
            if let Some(budget) = self.chunks_per_frame_budget {
                resolved.chunks_per_frame_budget = budget;
            }
            if let Some(high_res) = self.near_decal_high_res {
                resolved.near_decal_high_res = high_res;
            }
        }

        if resolved.near_ring_chunks > resolved.render_distance_chunks {
            return Err(FormatError::ConfigValidation(format!(
                "renderer.nearRingChunks ({}) cannot exceed renderer.renderDistanceChunks ({})",
                resolved.near_ring_chunks, resolved.render_distance_chunks
            )));
        }
        if resolved.fog_end_percent <= resolved.fog_start_percent {
            return Err(FormatError::ConfigValidation(format!(
                "renderer.fogEndPercent ({}) must be greater than renderer.fogStartPercent ({})",
                resolved.fog_end_percent, resolved.fog_start_percent
            )));
        }
        Ok(resolved)
    }

    /// True when the table matches [`Self::default`], keeping default `config.toon` files concise.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// Key names accepted inside `renderer:` in `config.toon` (both camelCase and snake_case).
pub(crate) const CONFIG_RENDERER_KEYS: &[&str] = &[
    "chunkedRendering",
    "chunked_rendering",
    "preset",
    "renderDistanceChunks",
    "render_distance_chunks",
    "nearRingChunks",
    "near_ring_chunks",
    "fogMode",
    "fog_mode",
    "fogStartPercent",
    "fog_start_percent",
    "fogEndPercent",
    "fog_end_percent",
    "vramBudgetMib",
    "vramBudgetMiB",
    "vram_budget_mib",
    "chunksPerFrameBudget",
    "chunks_per_frame_budget",
    "nearDecalHighRes",
    "near_decal_high_res",
    "controlMapMetersPerPixel",
    "control_map_meters_per_pixel",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_resolve_monotonically_within_x86_vram_bounds() {
        let presets = [
            RendererPreset::Low,
            RendererPreset::Balanced,
            RendererPreset::High,
            RendererPreset::Ultra,
        ];
        let mut prev_rd = 0;
        let mut prev_vram = 0;
        for preset in presets {
            let cfg = RendererConfig {
                preset,
                ..RendererConfig::default()
            };
            let resolved = cfg.resolve().expect("built-in preset must resolve");
            assert!(resolved.render_distance_chunks > prev_rd);
            assert!(resolved.vram_budget_mib > prev_vram);
            assert!(resolved.near_ring_chunks <= resolved.render_distance_chunks);
            assert!(resolved.vram_budget_mib <= MAX_VRAM_BUDGET_MIB);
            prev_rd = resolved.render_distance_chunks;
            prev_vram = resolved.vram_budget_mib;
        }
    }

    #[test]
    fn non_custom_preset_ignores_overrides_while_still_validating_ranges() {
        let cfg = RendererConfig {
            preset: RendererPreset::Low,
            render_distance_chunks: Some(12),
            ..RendererConfig::default()
        };
        let resolved = cfg.resolve().expect("valid range must pass");
        assert_eq!(resolved.render_distance_chunks, 5);

        let bad = RendererConfig {
            preset: RendererPreset::Low,
            render_distance_chunks: Some(MAX_RENDER_DISTANCE_CHUNKS + 1),
            ..RendererConfig::default()
        };
        assert!(bad.resolve().is_err());
    }

    #[test]
    fn custom_preset_unlocks_advanced_fields_and_rejects_inconsistent_bounds() {
        let cfg = RendererConfig {
            preset: RendererPreset::Custom,
            render_distance_chunks: Some(10),
            near_ring_chunks: Some(3),
            fog_mode: Some(FogMode::Custom),
            fog_start_percent: Some(60),
            fog_end_percent: Some(95),
            vram_budget_mib: Some(192),
            chunks_per_frame_budget: Some(6),
            near_decal_high_res: Some(true),
            chunked_rendering: true,
            control_map_meters_per_pixel: None,
        };
        let resolved = cfg.resolve().expect("custom preset must resolve");
        assert_eq!(resolved.render_distance_meters(), 2560);
        assert_eq!(resolved.near_ring_meters(), 768);
        assert_eq!(resolved.fog_mode, FogMode::Custom);
        assert_eq!(resolved.vram_budget_mib, 192);
        assert_eq!(resolved.chunks_per_frame_budget, 6);

        let inverted_fog = RendererConfig {
            fog_start_percent: Some(90),
            fog_end_percent: Some(80),
            ..cfg.clone()
        };
        assert!(inverted_fog.resolve().is_err());

        let near_gt_rd = RendererConfig {
            render_distance_chunks: Some(4),
            near_ring_chunks: Some(6),
            ..cfg
        };
        assert!(near_gt_rd.resolve().is_err());
    }

    #[test]
    fn raised_tuning_caps_accept_wide_ranges_and_reject_only_out_of_bounds() {
        let wide = RendererConfig {
            preset: RendererPreset::Custom,
            render_distance_chunks: Some(MAX_RENDER_DISTANCE_CHUNKS),
            near_ring_chunks: Some(MAX_NEAR_RING_CHUNKS),
            chunks_per_frame_budget: Some(MAX_CHUNKS_PER_FRAME_BUDGET),
            ..RendererConfig::default()
        }
        .resolve()
        .expect("the raised caps are accepted by the custom preset");
        assert_eq!(wide.render_distance_chunks, MAX_RENDER_DISTANCE_CHUNKS);
        assert_eq!(wide.near_ring_chunks, MAX_NEAR_RING_CHUNKS);
        assert_eq!(wide.chunks_per_frame_budget, MAX_CHUNKS_PER_FRAME_BUDGET);

        for over in [
            RendererConfig {
                preset: RendererPreset::Custom,
                render_distance_chunks: Some(MAX_RENDER_DISTANCE_CHUNKS + 1),
                ..RendererConfig::default()
            },
            RendererConfig {
                preset: RendererPreset::Custom,
                near_ring_chunks: Some(MAX_NEAR_RING_CHUNKS + 1),
                render_distance_chunks: Some(MAX_RENDER_DISTANCE_CHUNKS),
                ..RendererConfig::default()
            },
            RendererConfig {
                preset: RendererPreset::Custom,
                chunks_per_frame_budget: Some(MAX_CHUNKS_PER_FRAME_BUDGET + 1),
                ..RendererConfig::default()
            },
        ] {
            assert!(over.resolve().is_err());
        }
    }

    #[test]
    fn control_map_density_defaults_to_vanilla_and_overrides_every_preset() {
        // Default: retail Vanilla anchor (2 m/px) — 1024 px at 2 km, 4096 px at 8 km.
        let default = RendererConfig::default().resolve().unwrap();
        assert_eq!(default.control_map_meters_per_pixel, 2);
        assert_eq!(default.control_map_side(2048), 1024);
        assert_eq!(default.control_map_side(4096), 2048);
        assert_eq!(default.control_map_side(8192), 4096);
        assert_eq!(default.control_map_side(32768), 8192, "capped at D3D9 8192");

        // The density override is global: it applies with a non-`custom` preset too, and to
        // Vanilla-sized cities, so a player can lower Vanilla quality below the retail anchor.
        let halved = RendererConfig {
            preset: RendererPreset::Balanced,
            control_map_meters_per_pixel: Some(4),
            ..RendererConfig::default()
        }
        .resolve()
        .unwrap();
        assert_eq!(halved.control_map_meters_per_pixel, 4);
        assert_eq!(halved.control_map_side(2048), 512);
        assert_eq!(halved.control_map_side(8192), 2048);
        assert_eq!(halved.control_map_side(32768), 8192, "capped at D3D9 8192");

        let quartered = RendererConfig {
            control_map_meters_per_pixel: Some(8),
            ..RendererConfig::default()
        }
        .resolve()
        .unwrap();
        assert_eq!(quartered.control_map_side(2048), 256);
        assert_eq!(quartered.control_map_side(8192), 1024);

        let finest = RendererConfig {
            control_map_meters_per_pixel: Some(1),
            ..RendererConfig::default()
        }
        .resolve()
        .unwrap();
        assert_eq!(finest.control_map_side(2048), 2048);
        assert_eq!(finest.control_map_side(8192), 8192);

        // Non-power-of-two or out-of-range densities are rejected up front.
        for bad in [0, 3, 5, 16] {
            let cfg = RendererConfig {
                control_map_meters_per_pixel: Some(bad),
                ..RendererConfig::default()
            };
            assert!(cfg.resolve().is_err(), "density {bad} must be rejected");
        }
        for good in [1, 2, 4, 8] {
            let cfg = RendererConfig {
                control_map_meters_per_pixel: Some(good),
                ..RendererConfig::default()
            };
            assert!(cfg.resolve().is_ok(), "density {good} must be accepted");
        }
    }
}
