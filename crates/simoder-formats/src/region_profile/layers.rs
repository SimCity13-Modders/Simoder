//! Layer render-target table, density policy, decal budget and memory accounting.

use super::*;

/// Clamp one derived layer side to `cap`, reporting whether the ceiling applied.
///
/// `side_meters` is validated as a power of two by [`CityDimensionProfile::new`] and every density
/// divisor is a power of two, so the quotient is a power of two and needs no rounding; the clamp is
/// the only reduction.
const fn derived_layer_side(side_meters: u32, divisor: u32, cap: u32) -> (u32, bool) {
    let side = side_meters / divisor;
    if side > cap {
        (cap, true)
    } else {
        (side, false)
    }
}

/// Per-layer render-target sides one [`CityDimensionProfile`] arms.
///
/// Produced by [`CityDimensionProfile::layer_resolutions`]; the compiled `0x0469A3F7` lane writes
/// these sides into the RenderScript render-target records, and the `layer-resolutions` log line
/// reports the same table. The control side is the profile's declared field
/// ([`CityDimensionProfile::control_rt_side`]); [`Self::eco_rt_side`] is the derived decal /
/// ground-detail side of `combinedEcoMapRT`, *not* the declared `ecoSide` (which stays the
/// `cEcoGame` simulation grid and a minimum for this family). [`Self::contour_rt_side`] is the
/// separate data-view contour side, fixed at the declared `ecoSide` (`16 m/cell`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct LayerResolutions {
    /// The [`LayerVariant`] that produced this table.
    ///
    /// A consumer must include this in any cache key: the same city side with a different variant
    /// produces different layer sides. The retail (`2 km` Vanilla) table always reports
    /// [`LayerVariant::Quality`] because it is not variant-parameterized.
    pub variant: LayerVariant,
    /// `controlMap*` render-target side: `max(declared controlRtSide, side / 2)` clamped to
    /// the variant cap.
    pub control_rt_side: u32,
    /// Combined surface/decal map side of `combinedEcoMapRT` (the ground-detail family the decal
    /// and lot/overlay-UV programs sample).
    ///
    /// Derived as `max(declared ecoside, side / variant decal divisor, MIN_DECAL_RT_SIDE)` and
    /// capped by [`LayerVariant::decal_rt_cap_with`] at the effective [`Self::decal_cap`]; the
    /// declaration is a minimum, never a downgrade.
    /// The field keeps its historical name because it is the `eco` family of the
    /// policy model; the `cEcoGame` simulation grid remains
    /// [`CityDimensionProfile::eco_side`].
    pub eco_rt_side: u32,
    /// Effective decal / ground-detail ceiling in pixels: the configured cap
    /// ([`DECAL_RT_CAP_ENV`]) clamped to the D3D9-safe range and capped by the variant's layer
    /// cap. Reported as `decalCap=` in [`Self::log_line`].
    pub decal_cap: u32,
    /// `combinedContourMapRT` data-view contour side: the declared simulation `ecoSide`
    /// (`16 m/cell`; `128/256/512/1024/2048` at `2/4/8/16/32 km`).
    ///
    /// Kept separate from [`Self::eco_rt_side`]: the `terrainDataView*` contour programs (r7) read
    /// the runtime `mTextureSize`/RT size and compute `world/16 + mTextureSize/2 - 0.5` with a
    /// `±mTextureSize*8` clip. Sizing this record by the decal policy makes that formula and clip
    /// four times too large at `8 km` and keeps the visible overlay in the central `2 km`
    /// It follows the declared `ecoSide` under every variant and never
    /// the decal policy.
    pub contour_rt_side: u32,
    /// `grassXYNormalRT`/`grassXYColorRT` side (`side / 2`, clamped).
    pub grass_rt_side: u32,
    /// `regionCityRoads` side (`side`, clamped).
    pub road_rt_side: u32,
    /// Whether the derived control side was reduced to [`MAX_LAYER_RT_SIDE`].
    pub control_clamped: bool,
    /// Whether the declared `controlRtSide` was coarser than the policy and the policy side was
    /// used instead (a declaration is a minimum, never a downgrade).
    pub control_raised: bool,
    /// Whether the grass side was reduced to [`MAX_LAYER_RT_SIDE`].
    pub grass_clamped: bool,
    /// Whether the roadbed side was reduced to [`MAX_LAYER_RT_SIDE`].
    pub road_clamped: bool,
    /// Whether the decal / ground-detail side was reduced to [`Self::decal_cap`] (the configured
    /// cap, [`MAX_DECAL_RT_SIDE`] by default, or a smaller variant cap).
    pub decal_clamped: bool,
    /// Whether the declared `ecoSide` was coarser than the decal policy and the policy side was
    /// used instead (a declaration is a minimum, never a downgrade).
    pub decal_raised: bool,
}

/// Record counts of the full layered render-target set.
///
/// The single source for the `allocated=` budget; the record names and per-record evidence
/// are in the 17-record rewrite table in
/// `simoder-d3d9::resource_bridge::surface_targets::RENDERSCRIPT_RENDER_TARGETS`:
///
/// - [`LAYER_CONTROL_COLOUR_TARGETS`] = `controlMapRT`, `controlMapRT2`, `controlMap4Cpu`;
/// - the depth target `controlMapDepth` is armed only for variants with depth targets
///   ([`LayerVariant::has_depth_targets`]);
/// - [`LAYER_GRASS_TARGETS`] = `grassXYNormalRT`, `grassXYColorRT`;
/// - [`LAYER_ROAD_TARGETS`] = `regionCityRoads`;
/// - `LAYER_ECO_TARGETS` = `combinedEcoMapRT` (decal policy side) and `LAYER_CONTOUR_TARGETS` =
///   `combinedContourMapRT` (data-view `ecoSide`);
/// - the mip chains `controlMapRT_Mip1..5` and `controlMapDepth_Mip1..3` are added by
///   [`LayerResolutions::layer_target_bytes`].
const LAYER_CONTROL_COLOUR_TARGETS: u64 = 3;
const LAYER_GRASS_TARGETS: u64 = 2;
const LAYER_ROAD_TARGETS: u64 = 1;
const LAYER_ECO_TARGETS: u64 = 1;
const LAYER_CONTOUR_TARGETS: u64 = 1;

impl LayerResolutions {
    /// The variant that produced this table.
    pub const fn variant(&self) -> LayerVariant {
        self.variant
    }

    /// Every layer as a stable `(name, side)` list, in log/memory order.
    ///
    /// `decal` is the combined surface family ([`Self::eco_rt_side`]); the data-view contour family
    /// is reported separately by [`Self::contour_rt_side`], and the lot/overlay UV family has no
    /// render target and is sized by [`Self::lot_uv_rt_side`].
    pub const fn layers(&self) -> [(&'static str, u32); 4] {
        [
            ("control", self.control_rt_side),
            ("decal", self.eco_rt_side),
            ("grass", self.grass_rt_side),
            ("road", self.road_rt_side),
        ]
    }

    /// Effective sampling side of the lot/overlay UV family.
    ///
    /// The lot/overlay UV programs carry no render target: the pixel-cache pass rewrites their
    /// world→UV constants to `1 / side_meters`, and they sample the combined surface family. Their
    /// effective density therefore **follows the decal side** and costs no additional VRAM. True
    /// per-chunk decal/lot pages are a later follow-up; this change fixes
    /// the global decal side those pages will later tile.
    pub const fn lot_uv_rt_side(&self) -> u32 {
        self.eco_rt_side
    }

    /// Total bytes the four base layers occupy at `bytes_per_pixel`.
    pub const fn total_bytes(&self, bytes_per_pixel: u32) -> u64 {
        let mut total = 0u64;
        let mut index = 0;
        let layers = self.layers();
        while index < layers.len() {
            let side = layers[index].1 as u64;
            total += side * side * bytes_per_pixel as u64;
            index += 1;
        }
        total
    }

    /// Total bytes of the four base layers as `RGBA8` (`4 B/px`).
    pub const fn rgba8_total_bytes(&self) -> u64 {
        self.total_bytes(4)
    }

    /// Total bytes of the four base layers as `RGBA32F` (`16 B/px`), the worst-case cost.
    pub const fn rgba32f_total_bytes(&self) -> u64 {
        self.total_bytes(16)
    }

    /// Bytes of the layered RT set at `4 B/px` for the given record counts.
    ///
    /// One arithmetic path for both budgets: `control_targets` are full-size control-family
    /// targets (colour plus depth when armed), `grass_targets` the `grassXY*` targets,
    /// `road_targets` the `regionCityRoads` target, `eco_targets` the decal-policy
    /// `combinedEcoMapRT` and `contour_targets` the `ecoSide` `combinedContourMapRT`.
    /// The control colour mip chain (`/2..32`) and, for [`LayerVariant::Quality`]/
    /// [`LayerVariant::Balanced`], the depth mip chain (`/2..8`) are always added; mips are
    /// `4 B/px` like their base targets.
    const fn layer_target_bytes(
        &self,
        control_targets: u64,
        grass_targets: u64,
        road_targets: u64,
        eco_targets: u64,
        contour_targets: u64,
    ) -> u64 {
        const BYTES_PER_PIXEL: u64 = 4;
        let control = self.control_rt_side as u64;
        let grass = self.grass_rt_side as u64;
        let road = self.road_rt_side as u64;
        let eco = self.eco_rt_side as u64;
        let contour = self.contour_rt_side as u64;
        let mut bytes = (control_targets * control * control
            + grass_targets * grass * grass
            + road_targets * road * road
            + eco_targets * eco * eco
            + contour_targets * contour * contour)
            * BYTES_PER_PIXEL;
        let mut divisor = 2u64;
        while divisor <= 32 {
            let side = control / divisor;
            bytes += side * side * BYTES_PER_PIXEL;
            divisor *= 2;
        }
        if self.variant.has_depth_targets() {
            let mut divisor = 2u64;
            while divisor <= 8 {
                let side = control / divisor;
                bytes += side * side * BYTES_PER_PIXEL;
                divisor *= 2;
            }
        }
        bytes
    }

    /// Projected bytes of the **full 17-record layered RT set** at `4 B/px` — the `allocated=`
    /// budget.
    ///
    /// Counts the record list once (`LAYER_CONTROL_COLOUR_TARGETS` control colour targets,
    /// `controlMapDepth` when the variant arms depth, `LAYER_GRASS_TARGETS` grass targets,
    /// `LAYER_ROAD_TARGETS` roadbed, `LAYER_ECO_TARGETS` combined targets and both mip
    /// chains); `minimal` drops the depth target and its three depth mips, so its set is 13 records.
    /// Unlike [`Self::layer_memory_bytes`], it does **not** assume the
    /// `controlMapRT2` shrink or a single grass target: it includes both missing records, so it is
    /// `layer_memory_bytes() + (control² + grass²) × 4 B`.
    ///
    /// Documented table (`MiB`, recomputed here and asserted in the tests):
    ///
    /// | variant | `4 km` | `8 km` | `16 km` | `32 km` |
    /// | --- | --- | --- | --- | --- |
    /// | `quality` | `186.8` | `747.3` | `2026.2` | `2026.2` |
    /// | `balanced` | `126.8` | `507.3` | `555.3` | `555.3` |
    /// | `minimal` | `26.6` | `106.3` | `118.3` | `118.3` |
    ///
    /// This is policy arithmetic, not a live allocation measurement: the allocation/rt-dump slice
    /// (next step) confirms which of the 17 records are physically created and what their
    /// actual formats are. Until that proof, this is the truthful budget to quote and
    /// `controlMapRT2`/second-grass trimming stays blocked.
    pub const fn layer_allocated_bytes(&self) -> u64 {
        let depth_targets = if self.variant.has_depth_targets() {
            1
        } else {
            0
        };
        self.layer_target_bytes(
            LAYER_CONTROL_COLOUR_TARGETS + depth_targets,
            LAYER_GRASS_TARGETS,
            LAYER_ROAD_TARGETS,
            LAYER_ECO_TARGETS,
            LAYER_CONTOUR_TARGETS,
        )
    }

    /// Projected bytes of the **model floor** at `4 B/px` — the `memory=` log figure.
    ///
    /// This is the design's older memory model, not the full allocation: it counts the variant's
    /// [`LayerVariant::control_target_count`] control-family targets (for `quality`/`balanced`
    /// `controlMapRT`, `controlMap4Cpu` and `controlMapDepth`; for `minimal` two colour targets and
    /// no depth), **one** grass target, the roadbed, `combinedEcoMapRT` at the decal side and
    /// `combinedContourMapRT` at `ecoSide`
    /// (`combinedEcoMapRT` at the decal side + `combinedContourMapRT` at `ecoSide`) and the
    /// control/depth mip chains. It already
    /// assumes the `controlMapRT2` shrink and a single grass target, which is why the full
    /// [`Self::layer_allocated_bytes`] adds `control² + grass²` (`+128 MiB` at `8 km` `quality`).
    ///
    /// Documented table (`MiB`, recomputed here and asserted in the tests):
    ///
    /// | variant | `4 km` | `8 km` | `16 km` | `32 km` |
    /// | --- | --- | --- | --- | --- |
    /// | `quality` | `154.8` | `619.3` | `1514.2` | `1514.2` |
    /// | `balanced` | `94.8` | `379.3` | `427.3` | `427.3` |
    /// | `minimal` | `18.6` | `74.3` | `86.3` | `86.3` |
    ///
    /// The decal rule raises only `combinedEcoMapRT`; the contour
    /// target stays at `ecoSide`. The `8 km` deltas against the design budgets are
    /// `+63.0` MiB (`quality`, from `556.3`), `+15.0` MiB (`balanced`, from `364.3`) and `+3.0` MiB
    /// (`minimal`, from `71.3`), i.e. `(decal² - 512² + ecoSide² - 512²) × 4 B` per variant.
    /// `balanced` and `minimal` stay cheaper than `quality` at every side, and the `16 km`/`32 km`
    /// decal cap bounds the added cost to the same `63.0` MiB instead of `511.5` MiB.
    pub const fn layer_memory_bytes(&self) -> u64 {
        self.layer_target_bytes(
            self.variant.control_target_count() as u64,
            1,
            LAYER_ROAD_TARGETS,
            LAYER_ECO_TARGETS,
            LAYER_CONTOUR_TARGETS,
        )
    }

    /// Names of the families a ceiling reduced, or `"none"`.
    ///
    /// Covers [`MAX_LAYER_RT_SIDE`] for control/grass/road and the decal family's own cap
    /// ([`MAX_DECAL_RT_SIDE`], or a smaller variant cap); the names are comma-separated in
    /// `control,grass,road,decal` order.
    pub const fn clamp_label(&self) -> &'static str {
        const LABELS: [&str; 16] = [
            "none",
            "control",
            "grass",
            "control,grass",
            "road",
            "control,road",
            "grass,road",
            "control,grass,road",
            "decal",
            "control,decal",
            "grass,decal",
            "control,grass,decal",
            "road,decal",
            "control,road,decal",
            "grass,road,decal",
            "control,grass,road,decal",
        ];
        let index = self.control_clamped as usize
            | ((self.grass_clamped as usize) << 1)
            | ((self.road_clamped as usize) << 2)
            | ((self.decal_clamped as usize) << 3);
        LABELS[index]
    }

    /// Families whose declared size was coarser than the policy and were raised to the policy
    /// side, or `"none"`.
    ///
    /// Only the control family and the decal family's declared `ecoSide` floor have a declaration
    /// that could undercut the policy: grass and roadbed are always derived from `side_meters`.
    pub const fn declaration_label(&self) -> &'static str {
        match (self.control_raised, self.decal_raised) {
            (false, false) => "none",
            (true, false) => "control",
            (false, true) => "decal",
            (true, true) => "control,decal",
        }
    }

    /// Meters of city side one pixel spans per family, in [`Self::layers`] order.
    ///
    /// Used by the tests and the architecture table; the loader logs the pixel sides and budgets
    /// only. A clamped family reports the coarser density its reduced side implies.
    pub fn meters_per_pixel(&self, side_meters: u32) -> [(&'static str, f32); 4] {
        let mut out = [("control", 0.0f32); 4];
        let mut index = 0;
        let layers = self.layers();
        while index < layers.len() {
            out[index] = (layers[index].0, side_meters as f32 / layers[index].1 as f32);
            index += 1;
        }
        out
    }

    /// The one bounded `layer-resolutions …` line the loader logs when a custom profile arms.
    ///
    /// Format: `layer-resolutions variant=quality side=8192 control=4096 decal=4096 decalCap=4096 contour=512
    /// lot-uv=4096 grass=4096 road=8192 memory=619.3MiB-layer/448.0MiB-rgba8/1792.0MiB-rgba32f
    /// allocated=747.3MiB-layer clamp=none raised=control,decal`.
    ///
    /// The leading `variant=` makes a city-scope adoption auditable; the `memory=` segment names
    /// the [`Self::layer_memory_bytes`] model floor before the two four-base-layer `RGBA8`/
    /// `RGBA32F` estimates, and `allocated=` names the full 17-record
    /// [`Self::layer_allocated_bytes`] budget. The two differ by `controlMapRT2` and the second
    /// grass target (`+ control² + grass²`); `allocated=` is the budget to quote until the
    /// allocation measurement proves those records can be removed.
    ///
    /// `clamp` names the families [`MAX_LAYER_RT_SIDE`] reduced (quality loss); `raised` names a
    /// declaration that was coarser than the policy and was upgraded to it (never a downgrade).
    pub fn log_line(&self, side_meters: u32) -> String {
        format!(
            "layer-resolutions variant={} side={side_meters} control={} decal={} decalCap={} contour={} lot-uv={} grass={} road={} \
             memory={:.1}MiB-layer/{:.1}MiB-rgba8/{:.1}MiB-rgba32f allocated={:.1}MiB-layer \
             clamp={} raised={}",
            self.variant,
            self.control_rt_side,
            self.eco_rt_side,
            self.decal_cap,
            self.contour_rt_side,
            self.lot_uv_rt_side(),
            self.grass_rt_side,
            self.road_rt_side,
            self.layer_memory_bytes() as f64 / (1024.0 * 1024.0),
            self.rgba8_total_bytes() as f64 / (1024.0 * 1024.0),
            self.rgba32f_total_bytes() as f64 / (1024.0 * 1024.0),
            self.layer_allocated_bytes() as f64 / (1024.0 * 1024.0),
            self.clamp_label(),
            self.declaration_label(),
        )
    }
}

impl CityDimensionProfile {
    /// Resolve the render-target side of every layer this profile arms.
    ///
    /// This is the **single owner** of the per-layer resolution policy:
    /// the compiled RenderScript lane (`resource_bridge::surface_targets`), the probe log line and
    /// the tests all read [`LayerResolutions`], so no consumer carries a second copy of a layer size.
    ///
    /// | family | rule | retail `2048 m` | `4096 m` | `8192 m` | `16384 m` | `32768 m` |
    /// | --- | --- | --- | --- | --- | --- | --- |
    /// | control map (`controlMap*`, mips) | `max(declared, side / 2)` | `1024`* | `2048` | `4096` | `8192` | `8192` (clamped) |
    /// | decal / surface (`combinedEcoMapRT`) | `max(declared ecoSide, side / decal divisor, 512)`, decal cap `4096` | `128`* | `2048` | `4096` | `4096` (clamped) | `4096` (clamped) |
    /// | data-view contour (`combinedContourMapRT`) | declared `ecoSide` (`16 m/cell`) | `128`* | `256` | `512` | `1024` | `2048` |
    /// | grass (`grassXYNormalRT`, `grassXYColorRT`) | `side / 2` | `1024` (retail) | `2048` | `4096` | `8192` | `8192` (clamped) |
    /// | roadbed (`regionCityRoads`) | `side` | `2048` (retail) | `4096` | `8192` | `8192` (clamped) | `8192` (clamped) |
    ///
    /// `*` declared by the profile, not derived. Every derived side is a power of two by
    /// construction ([`Self::new`] validates `side_meters` as a power of two and the divisors are
    /// powers of two) and is clamped to [`MAX_LAYER_RT_SIDE`];
    /// [`LayerResolutions::clamp_label`] names the families a given profile clamps.
    ///
    /// # Decal / ground-detail family
    ///
    /// The `combinedEcoMapRT` record is the combined surface family: the ground material map
    /// that the decal programs (`controlDecalPS`) and the lot/overlay UV programs sample. It used
    /// to keep the declared `ecoSide` (`512 px` at `8 km`, i.e. `16 m/px`), while the terrain
    /// control family is `2 m/px`; that is the reported blocky "ground under bridge supports" on the
    /// maintainer's `8 km` city. The family is now sized by the decal rule:
    /// `max(declared ecoside, side / variant decal divisor, MIN_DECAL_RT_SIDE)` capped by
    /// [`LayerVariant::decal_rt_cap`]. `quality` therefore matches the terrain density at every
    /// supported side through `8 km`; the declared `ecoSide` stays a **minimum** (a denser
    /// declaration is honoured), never an upper bound. `combinedContourMapRT` is **not** part of
    /// this family: it is the data-view contour map consumed by the `terrainDataView*` programs and
    /// must keep Vanilla density (`16 m/cell`, i.e. `ecoSide`) so the r7 formula
    /// `world/16 + mTextureSize/2 - 0.5` and its `±mTextureSize*8` clip stay full-city; sizing it by
    /// the decal rule made `mTextureSize` (the RT width) four times too large at `8 km` and kept the
    /// visible contour at the central `2 km`. True per-chunk decal pages
    /// stay with the per-chunk layer streaming work.
    ///
    /// The **lot/overlay UV** family follows the decal side: the pixel-cache pass rewrites its
    /// world→UV constants to `1 / side_meters` (they are constants, not a render target), so the
    /// sampling density it gets is [`LayerResolutions::lot_uv_rt_side`] and it adds no VRAM.
    ///
    /// The control family is `max(declared controlRtSide, side / 2)`: a declaration is a
    /// **minimum**, never a downgrade. The shipped `region.toon` derivation still declares
    /// `controlRtSide = 2048` for `8 km`, which is coarser than the vanilla-quality policy
    /// (`4096`); such a profile is raised to the policy side and reports `raised=control` in the
    /// log line (see [`LayerResolutions::declaration_label`]). A package cannot lower the terrain
    /// mask below vanilla quality by declaring a small `controlRtSide`, and a denser declaration is
    /// honoured. Rejecting instead of raising was rejected as the behaviour change: it would break
    /// the shipped `4 km`/`8 km` declarations, while raising preserves quality and is explicit.
    ///
    /// # Memory estimate
    ///
    /// A target costs `side² × bytes_per_pixel`. The full four-family set
    /// (`control + decal + grass + road`) with the derived decal side is:
    ///
    /// | city side | control | eco | grass | roadbed | RGBA8 | RGBA32F |
    /// | --- | --- | --- | --- | --- | --- | --- |
    /// | `4096 m` | `2048²` | `2048²` | `2048²` | `4096²` | `112.0 MiB` | `448.0 MiB` |
    /// | `8192 m` | `4096²` | `4096²` | `4096²` | `8192²` | `448.0 MiB` | `1792.0 MiB` |
    /// | `16384 m` | `8192²` | `4096²` (clamped) | `8192²` | `8192²` (clamped) | `832.0 MiB` | `3328.0 MiB` |
    /// | `32768 m` | `8192²` (clamped) | `4096²` (clamped) | `8192²` (clamped) | `8192²` (clamped) | `832.0 MiB` | `3328.0 MiB` |
    ///
    /// The table is the four base families only (the contour family is counted in
    /// `memory=`/`allocated=` separately at `ecoSide`); the `memory=`/`allocated=` accounting in
    /// [`LayerResolutions::layer_memory_bytes`] and [`LayerResolutions::layer_allocated_bytes`]
    /// adds the control colour mip chain (`RT_Mip1..5`) and, for variants with depth targets, the
    /// depth mip chain (`Depth_Mip1..3`, about a third of the control base). Every target the two
    /// patch lanes arm today is `4 B/px`: the UTF-8 lane rewrites the `controlMap*`/
    /// `combinedContourMap` tokens `A8R8G8B8`/`G8R8` to `R32F`, the compiled lane rewrites
    /// dimensions only and leaves the retail `A8R8G8B8`-class mask formats in place, and no lane
    /// requests `A32B32G32R32F`. The `RGBA8` column is therefore the current budget and `RGBA32F`
    /// (`16 B/px`) is a theoretical upper bound only. Formats are identical under every
    /// [`LayerVariant`]: the variant changes density divisors and caps only (the
    /// format/packing/mip decision is recorded in `docs/architecture/region-engine.md`).
    /// Resolve the render-target sides with the process-configured decal cap
    /// ([`configured_decal_rt_cap`], [`DECAL_RT_CAP_ENV`]).
    pub fn layer_resolutions(&self) -> LayerResolutions {
        self.layer_resolutions_with_decal_cap(configured_decal_rt_cap())
    }

    /// Resolve the render-target sides with an explicit decal-family ceiling in pixels.
    ///
    /// `decal_cap` is clamped to [`MIN_DECAL_RT_SIDE`]`..=`[`MAX_LAYER_RT_SIDE`], so the D3D9
    /// `8192 px` texture safety limit can never be exceeded; the effective per-variant ceiling is
    /// [`LayerVariant::decal_rt_cap_with`]. [`Self::layer_resolutions`] passes the operator cap.
    pub fn layer_resolutions_with_decal_cap(&self, decal_cap: u32) -> LayerResolutions {
        let configured_decal_cap = decal_cap.clamp(MIN_DECAL_RT_SIDE, MAX_LAYER_RT_SIDE);
        if self.is_vanilla() {
            // The retail mount must stay byte-identical, so the retail table wins over the
            // derived density. It happens to equal the vanilla density already, and the per-city
            // variant is ignored: the retail tables are not a variant of the custom policy, so the
            // table reports the fixed retail (`quality`) record set and its memory floor/allocation
            // stay variant-independent.
            return LayerResolutions {
                variant: LayerVariant::Quality,
                control_rt_side: self.control_rt_side,
                eco_rt_side: self.eco_side,
                decal_cap: LayerVariant::Quality.decal_rt_cap_with(configured_decal_cap),
                contour_rt_side: self.eco_side,
                grass_rt_side: RETAIL_GRASS_RT_SIDE,
                road_rt_side: RETAIL_ROAD_RT_SIDE,
                control_clamped: false,
                control_raised: false,
                grass_clamped: false,
                road_clamped: false,
                decal_clamped: false,
                decal_raised: false,
            };
        }
        let (control_divisor, grass_divisor, road_divisor) = self.layer_variant.density_divisors();
        let cap = self.layer_variant.layer_rt_cap();
        let (derived_control, control_clamped) =
            derived_layer_side(self.side_meters, control_divisor, cap);
        let mut control_rt_side = if self.control_rt_side > derived_control {
            self.control_rt_side
        } else {
            derived_control
        };
        let mut control_clamped = control_clamped;
        if control_rt_side > cap {
            control_rt_side = cap;
            control_clamped = true;
        }
        let control_raised = !control_clamped && self.control_rt_side < control_rt_side;
        let (grass_rt_side, grass_clamped) =
            derived_layer_side(self.side_meters, grass_divisor, cap);
        let (road_rt_side, road_clamped) = derived_layer_side(self.side_meters, road_divisor, cap);
        let decal_cap = self.layer_variant.decal_rt_cap_with(configured_decal_cap);
        // Decal / ground-detail family: proportional to the city
        // side, floored so small cities keep detail, capped so `16 km`/`32 km` cannot spend an
        // unbounded amount of VRAM on ground decals, and never coarser than the declared `ecoSide`.
        let (derived_decal, derived_decal_clamped) = derived_layer_side(
            self.side_meters,
            self.layer_variant.decal_density_divisor(),
            decal_cap,
        );
        let mut eco_rt_side = if self.eco_side > derived_decal {
            self.eco_side
        } else {
            derived_decal
        };
        if eco_rt_side < MIN_DECAL_RT_SIDE {
            eco_rt_side = MIN_DECAL_RT_SIDE;
        }
        let mut decal_clamped = derived_decal_clamped;
        if eco_rt_side > decal_cap {
            eco_rt_side = decal_cap;
            decal_clamped = true;
        }
        let decal_raised = !decal_clamped && self.eco_side < eco_rt_side;
        LayerResolutions {
            variant: self.layer_variant,
            control_rt_side,
            eco_rt_side,
            decal_cap,
            contour_rt_side: self.eco_side,
            grass_rt_side,
            road_rt_side,
            control_clamped,
            control_raised,
            grass_clamped,
            road_clamped,
            decal_clamped,
            decal_raised,
        }
    }
}
