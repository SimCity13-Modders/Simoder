//! Hard limits, density divisors and the operator-tunable decal render-target cap.

use std::sync::OnceLock;

/// Vanilla SimCity city edge length in meters (`2048 m`).
pub const VANILLA_CITY_SIDE_METERS: u32 = 2048;

/// Fixed world-space width in meters of a single `cZoningGrid` chunk (`256 m`).
pub const ZONING_CHUNK_WIDTH_METERS: u32 = 256;

/// Maximum supported custom city edge length in meters (`65 536 m`).
///
/// Aligned with the chunk renderer's `MAX_WORLD_SIDE_METERS` world bound (256 m chunks, so
/// `65 536 m` is a `256 × 256` chunk grid). This is the largest square world the chunk grid
/// coordinates (`u16`) represent; the actual per-profile feasibility is bounded by the D3D9
/// render-target ceiling [`MAX_LAYER_RT_SIDE`] (layer targets clamp to `8192 px`) and by the
/// runtime layered render-target VRAM budget (`SIMODER_RT_VRAM_BUDGET_MIB`, default `1024 MiB`,
/// `32..=4096` in `region_engine::vram_budget`), which refuses an over-budget profile instead of
/// allocating it. A `65 536 m` profile therefore derives the same `8192 px` layer targets as
/// `32 768 m` (default variant `minimal`) and `8192 px` data rasters (`8 m/px`).
pub const MAX_CUSTOM_CITY_SIDE_METERS: u32 = 65_536;

/// Highest per-dimension side a profile-derived layer render target may take (`8192 px`).
///
/// The compiled `0x0469A3F7` lane sizes every custom layer from the city side. The ceiling exists
/// because D3D9 hardware does not guarantee a texture larger than `8192 px` per dimension
/// (`D3DCAPS9::MaxTextureWidth`/`MaxTextureHeight`; the D3D9 specification floor is `2048`,
/// common dedicated hardware reports `8192`, and `16384` exists only on some parts). `8192` is
/// the **documented hardware assumption** of this policy: the maintainer accepted the VRAM cost
/// (a `8192² RGBA32F` target is `256 MiB`, see the [`CityDimensionProfile::layer_resolutions`](crate::region_profile::CityDimensionProfile::layer_resolutions)
/// memory table) and deferred optimization. A derived family above the ceiling is clamped to
/// `8192` and named in the `layer-resolutions` log line (`clamp=road`, `clamp=control,grass,road`,
/// …) instead of failing the load; the resulting quality loss is documented there.
///
/// At 16 km only the roadbed exceeds the ceiling (`side = 16384`), so it lands at `2.0 m/px` instead
/// of the policy `1.0 m/px`; at 32 km control, grass and road all land at `4.0 m/px` instead of
/// `2.0/2.0/1.0 m/px`.
pub const MAX_LAYER_RT_SIDE: u32 = 8192;

/// Quality anchor: vanilla SimCity renders a `2048 m` city with `1024 px` control/grass rasters
/// (`2.0 m/px`) and a `2048 px` roadbed (`1.0 m/px`).
///
/// The maintainer requirement is that an expanded city look **as smooth as vanilla** around roads
/// and embankments, so every derived family targets that
/// density instead of a coarser one.
pub const VANILLA_CONTROL_METERS_PER_PIXEL: u32 = 2;

/// Density divisor of the control-map render-target family: `side_meters / 2` px per edge.
///
/// `side / 2` is exactly the vanilla anchor [`VANILLA_CONTROL_METERS_PER_PIXEL`]: `4096 m → 2048`,
/// `8192 m → 4096` (`2.0 m/px`), `16 384 m → 8192`, `32 768 m → 8192` (clamped by
/// [`MAX_LAYER_RT_SIDE`]). The compiled `controlMap*` family plus its mip pyramid read this side.
pub const CONTROL_LAYER_DENSITY_DIVISOR: u32 = 2;

/// Density divisor of the grass/mask render-target family: `side_meters / 2` px per edge.
///
/// The terrain mask around roads and embankments is the exact consumer of the maintainer's
/// vanilla-quality requirement, so `grassXYNormalRT`/`grassXYColorRT` use the control-map density
/// (`2.0 m/px` at every supported custom side) rather than the older `side / 4`.
pub const GRASS_LAYER_DENSITY_DIVISOR: u32 = 2;

/// Density divisor of the roadbed render-target family: `side_meters` px per edge (`1.0 m/px`).
///
/// Retail `regionCityRoads` is `2048 px` over `2048 m` (`1.0 m/px`); the roadbed keeps the full
/// city-side density so a `8192 m` city asks for `8192 px`. At `16 384 m`/`32 768 m` the derived
/// side exceeds [`MAX_LAYER_RT_SIDE`] and is clamped (`2.0 m/px`, then `4.0 m/px`) with a logged
/// warning.
pub const ROAD_LAYER_DENSITY_DIVISOR: u32 = 1;

/// Per-dimension cap of the `balanced` [`LayerVariant`](crate::region_profile::LayerVariant)(crate::region_profile::LayerVariant) (`4096 px`).
///
/// `4096 px` keeps the vanilla `2.0 m/px` control/grass density at `8 km` (`4096 px` over
/// `8192 m`) and drops the roadbed to the same `2.0 m/px`; at `16 km`/`32 km` every family lands
/// at `4.0 m/px`.
pub const BALANCED_LAYER_RT_SIDE: u32 = 4096;

/// Per-dimension cap of the `minimal` [`LayerVariant`](crate::region_profile::LayerVariant) (`2048 px`).
///
/// `2048 px` is the D3D9 guaranteed `MaxTextureWidth` floor, so a GPU that cannot create a
/// `4096 px` render target can still mount a custom city. At `8 km` it is `4.0 m/px`; at
/// `16 km`/`32 km` it is `8.0 m/px`.
pub const MINIMAL_LAYER_RT_SIDE: u32 = 2048;

/// Retail `grassXYNormalRT`/`grassXYColorRT` side (`1024 px`).
pub const RETAIL_GRASS_RT_SIDE: u32 = 1024;

/// Retail `regionCityRoads` side (`2048 px`).
pub const RETAIL_ROAD_RT_SIDE: u32 = 2048;

/// Density divisor of the decal / ground-detail render-target family at `quality`: `side_meters / 2`.
///
/// The decal family is the combined surface family (`combinedEcoMapRT`): the ground material map
/// that the decal programs and the lot/overlay UVs sample. `combinedContourMapRT` is the separate
/// data-view contour family and follows `ecoSide` (`16 m/cell`), not this decal divisor. The maintainer report
/// is that ground decals around bridge supports look blocky on an
/// `8 km` city because this family stayed at the declared `ecoSide` (`512 px`, `16.0 m/px`), four
/// times coarser than the terrain control family. `side / 2` makes the decal family match the
/// terrain density exactly (`2.0 m/px`), so a support detail spans as many decal texels as it does
/// control-map texels. See [`MAX_DECAL_RT_SIDE`] for the `16 km`/`32 km` ceiling.
pub const DECAL_LAYER_DENSITY_DIVISOR: u32 = 2;

/// Lower bound of the decal / ground-detail render-target family (`512 px`).
///
/// The custom policy never takes the decal family below the `512 px` the shipped `4 km`/`8 km`
/// declarations used, so a small city (or a future cheaper variant) keeps usable ground detail.
pub const MIN_DECAL_RT_SIDE: u32 = 512;

/// Upper bound of the decal / ground-detail render-target family (`4096 px`).
///
/// The decal family is the largest beneficiary of a raised side at `8 km` (`4096 px`, `2.0 m/px`),
/// which is the maintainer's custom city. Beyond that the family is capped at `4096 px` so the
/// `16 km`/`32 km` cities add at most `2 × (4096² - 512²) × 4 B = 126.0 MiB` instead of the
/// `511.5 MiB` an `8192 px` cap would cost; the resulting `4.0 m/px` is still `2×` the terrain
/// control density at `32 km` and is named in the `layer-resolutions` clamp label.
/// This is the **default** policy cap. An operator can override it through
/// [`DECAL_RT_CAP_ENV`] ([`decal_rt_cap_from`] / [`configured_decal_rt_cap`]); every override is
/// clamped to [`MAX_LAYER_RT_SIDE`] (the D3D9 `8192 px` texture ceiling), so the safety clamp
/// always holds and the effective cap is reported as `decalCap=` in `layer-resolutions`.
pub const MAX_DECAL_RT_SIDE: u32 = 4096;

/// Environment override for the decal / ground-detail render-target cap, in pixels.
///
/// Valid values are rounded down to a power of two and clamped to
/// [`MIN_DECAL_RT_SIDE`]`..=`[`MAX_LAYER_RT_SIDE`] (the D3D9 texture ceiling); absent or
/// unparseable values keep the [`MAX_DECAL_RT_SIDE`] default.
pub const DECAL_RT_CAP_ENV: &str = "SIMODER_MAX_DECAL_RT_SIDE";

/// Parse one decal render-target cap override into a D3D9-safe power-of-two pixel side.
///
/// Absent or unparseable input returns [`MAX_DECAL_RT_SIDE`]. Values below
/// [`MIN_DECAL_RT_SIDE`] clamp to the floor, values above [`MAX_LAYER_RT_SIDE`] clamp to the D3D9
/// texture ceiling, and non-power-of-two values round down so every derived layer side stays a
/// power of two.
pub fn decal_rt_cap_from(value: Option<&str>) -> u32 {
    let Some(parsed) = value.and_then(|raw| raw.trim().parse::<u64>().ok()) else {
        return MAX_DECAL_RT_SIDE;
    };
    let clamped = parsed.clamp(u64::from(MIN_DECAL_RT_SIDE), u64::from(MAX_LAYER_RT_SIDE)) as u32;
    if clamped.is_power_of_two() {
        clamped
    } else {
        1 << (31 - clamped.leading_zeros())
    }
}

/// Process-lifetime decal render-target cap, reading [`DECAL_RT_CAP_ENV`] once.
pub fn configured_decal_rt_cap() -> u32 {
    static CAP: OnceLock<u32> = OnceLock::new();
    *CAP.get_or_init(|| {
        let value = std::env::var_os(DECAL_RT_CAP_ENV);
        decal_rt_cap_from(value.as_deref().and_then(|raw| raw.to_str()))
    })
}

/// Version of the data-raster resolution policy.
///
/// Bumped whenever a [`RasterFamily`](crate::region_profile::RasterFamily)(crate::region_profile::RasterFamily) density, pixel format or clamp changes. A rejected
/// declaration names the version that produced the expected size, so an author can tell a policy
/// change from a typo.
pub const RASTER_POLICY_VERSION: u32 = 1;

/// Authored-region data-raster density: one pixel per `8 m`.
///
/// The retail original-height F0 tile (`0x03E421F0`) is a `256 × 256` `L16` field over a `2048 m`
/// city (`8 m/px`, [`RETAIL_F0_RASTER_SIDE`]), so `8 m/px` is the retail density rather than an
/// invented one. Applied to the four supported custom sides it yields `512/1024/2048/4096 px` for
/// `4/8/16/32 km`. A family that needs another density must document its own retail anchor in
/// [`RasterFamily`](crate::region_profile::RasterFamily); no caller may carry a per-side raster size of its own.
pub const AUTHORED_RASTER_METERS_PER_PIXEL: u32 = 8;

/// Retail F0 original-height raster side (`256 px`): `2048 m / 8 m`.
pub const RETAIL_F0_RASTER_SIDE: u32 = 256;

/// World-space meters per pixel of the near terrain height/normal render targets on a custom city
/// (`4 m/px`).
///
/// The near height and normal render targets match the **Vanilla** `8 m/px` density measured from
/// the retail runtime: a Vanilla `2048 m` city binds its `cTerrainHeightMap::Init` height and
/// normal targets at `256²` (`256 px` over `2048 m`). A custom city therefore derives
/// `side_meters / 8` — the same density as the authored `f0_side` original-height raster — so the
/// `8 km` near height map is `1024²` and the terrain texel density is identical to Vanilla's
/// density.
pub const TERRAIN_HEIGHT_RT_METERS_PER_PIXEL: u32 = 8;

/// Retail `cTerrainHeightMap::Init` height/normal RTT side (`256 px`): `2048 m / 8 m`.
///
/// The `H6`/`H7` seams replay the retail `push 0x100` for Vanilla and for the menu / RegionView; a
/// custom city publishes [`CityDimensionProfile::height_rt_side`](crate::region_profile::CityDimensionProfile::height_rt_side) instead.
pub const RETAIL_TERRAIN_HEIGHT_RT_SIDE: u32 = 256;
