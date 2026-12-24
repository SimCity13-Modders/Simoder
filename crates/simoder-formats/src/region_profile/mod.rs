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

mod layers;
mod limits;
mod profile;
mod raster;
mod variant;

pub use layers::LayerResolutions;
pub use limits::{
    AUTHORED_RASTER_METERS_PER_PIXEL, BALANCED_LAYER_RT_SIDE, CONTROL_LAYER_DENSITY_DIVISOR,
    DECAL_LAYER_DENSITY_DIVISOR, DECAL_RT_CAP_ENV, GRASS_LAYER_DENSITY_DIVISOR,
    MAX_CUSTOM_CITY_SIDE_METERS, MAX_DECAL_RT_SIDE, MAX_LAYER_RT_SIDE, MIN_DECAL_RT_SIDE,
    MINIMAL_LAYER_RT_SIDE, RASTER_POLICY_VERSION, RETAIL_F0_RASTER_SIDE, RETAIL_GRASS_RT_SIDE,
    RETAIL_ROAD_RT_SIDE, RETAIL_TERRAIN_HEIGHT_RT_SIDE, ROAD_LAYER_DENSITY_DIVISOR,
    TERRAIN_HEIGHT_RT_METERS_PER_PIXEL, VANILLA_CITY_SIDE_METERS, VANILLA_CONTROL_METERS_PER_PIXEL,
    ZONING_CHUNK_WIDTH_METERS, configured_decal_rt_cap, decal_rt_cap_from,
};
pub use profile::{CityDimensionProfile, RegionProfileError};
pub use raster::{RasterFamily, RasterResolution, RasterResolutionError, RasterResolutions};
pub use variant::{LayerVariant, LayerVariantSource, default_layer_variant_for_side};

#[cfg(test)]
mod tests;
