use super::*;

mod decal_tests;
mod layers_tests;
mod profile_tests;
mod raster_tests;
mod variants_tests;

/// One custom profile for a `(side, variant)` pair at the documented secondary sizes.
///
/// `controlRtSide` is declared at its validation floor (`1024`) so the table below is the
/// **pure** `(side, variant)` policy: a denser declaration is a minimum and would raise the
/// control family above the variant side (see the floor test below).
fn variant_profile(side: u32, variant: LayerVariant) -> CityDimensionProfile {
    let eco = if side == 4096 { 256 } else { 512 };
    CityDimensionProfile::new(side, eco, side / 8, 512, 1024)
        .expect("derived profile is valid")
        .with_layer_variant(variant)
}
