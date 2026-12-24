use super::super::raster::derived_raster_side;
use super::*;

/// The data-raster policy table: every family, every supported side, derived from the policy
/// density only. No expected side is hard-coded as a per-side list here.
#[test]
fn raster_resolution_policy_table_covers_every_family_and_side() {
    for (side_meters, expected_px, expected_mib) in [
        (4096_u32, 512_u32, 2_u64),
        (8192, 1024, 8),
        (16_384, 2048, 32),
        (32_768, 4096, 128),
    ] {
        let profile = CityDimensionProfile::new(side_meters, 512, side_meters / 8, 512, 2048)
            .expect("derived profile is valid");
        let rasters = profile.raster_resolutions();
        // Expected side comes from the documented density, not from a literal list.
        let density_side = side_meters / AUTHORED_RASTER_METERS_PER_PIXEL;
        assert_eq!(rasters.side_meters(), side_meters);
        assert_eq!(rasters.policy_version(), RASTER_POLICY_VERSION);
        assert_eq!(
            rasters.clamp_label(),
            "none",
            "{side_meters} m needs no clamp"
        );
        let mut sum = 0;
        for family in RasterFamily::ALL {
            let resolution = rasters.get(family);
            assert_eq!(resolution.family, family);
            assert_eq!(resolution.role(), family.role());
            assert_eq!(
                resolution.side_px,
                density_side,
                "{side_meters} m {}",
                family.role()
            );
            assert!(resolution.side_px.is_power_of_two());
            assert_eq!(resolution.bytes_per_pixel, family.bytes_per_pixel());
            assert_eq!(
                resolution.bytes(),
                (density_side as u64).pow(2) * family.bytes_per_pixel() as u64
            );
            // `validate` accepts the policy's own size and rejects one pixel more.
            assert!(rasters.validate(family, density_side).is_ok());
            assert!(rasters.validate(family, density_side + 1).is_err());
            sum += resolution.bytes();
        }
        assert_eq!(rasters.total_bytes(), sum);
        assert_eq!(
            rasters.total_bytes(),
            (density_side as u64).pow(2) * rasters.bytes_per_pixel_total() as u64
        );
        assert_eq!(rasters.total_bytes() / (1024 * 1024), expected_mib);
        assert_eq!(density_side, expected_px);
    }
}

/// The density is anchored to the retail F0 tile: `2048 m` reproduces `256²` exactly, so the
/// vanilla/retail mount needs no special case and no byte changes.
#[test]
fn retail_raster_table_is_unchanged_at_2048_m() {
    let vanilla = CityDimensionProfile::vanilla();
    let rasters = vanilla.raster_resolutions();
    assert_eq!(rasters.side_meters(), VANILLA_CITY_SIDE_METERS);
    assert_eq!(
        rasters.side_px(RasterFamily::TerrainHeight),
        RETAIL_F0_RASTER_SIDE
    );
    assert_eq!(
        rasters.side_px(RasterFamily::TerrainHeight),
        vanilla.f0_side(),
        "the height raster is the F0 field, so retail height is byte-identical"
    );
    for family in RasterFamily::ALL {
        assert_eq!(rasters.side_px(family), RETAIL_F0_RASTER_SIDE);
    }
    assert_eq!(
        rasters.total_bytes(),
        (RETAIL_F0_RASTER_SIDE as u64).pow(2) * 8,
        "retail table is 256² × (2+2+2+1+1) bytes"
    );
}

/// The derived side is monotonic across the supported sides and the explicit clamp reports
/// itself instead of silently shrinking authored data.
#[test]
fn raster_sides_are_monotonic_and_the_clamp_is_explicit() {
    let mut previous = 0;
    for side_meters in [2048_u32, 4096, 8192, 16_384, 32_768] {
        let eco = (side_meters / 16).clamp(128, 2048);
        let profile = CityDimensionProfile::new(
            side_meters,
            eco,
            (side_meters / 8).clamp(256, 4096),
            eco,
            2048,
        )
        .unwrap();
        let rasters = profile.raster_resolutions();
        assert!(rasters.side_px(RasterFamily::TerrainHeight) >= previous);
        previous = rasters.side_px(RasterFamily::TerrainHeight);
        for family in RasterFamily::ALL {
            assert!(rasters.side_px(family) <= MAX_LAYER_RT_SIDE);
        }
    }
    // The clamp itself: a hypothetical side above the supported range is reduced to the ceiling
    // and reported, rather than asking for a raster larger than the largest derived RT.
    assert_eq!(derived_raster_side(65_536), (MAX_LAYER_RT_SIDE, false));
    assert_eq!(derived_raster_side(131_072), (MAX_LAYER_RT_SIDE, true));
    assert_eq!(derived_raster_side(32_768), (4096, false));
}

/// A mismatch error names the role, the declared size, the expected size and the policy version.
#[test]
fn a_declared_raster_mismatch_is_a_typed_error_naming_the_policy() {
    let rasters = CityDimensionProfile::new(8192, 512, 1024, 512, 2048)
        .unwrap()
        .raster_resolutions();
    let error = rasters
        .validate_role("terrain.water", 512)
        .expect_err("half the policy side is refused");
    assert_eq!(
        error,
        RasterResolutionError::SizeMismatch {
            role: "terrain.water".to_string(),
            declared_side: 512,
            expected_side: 1024,
            policy_version: RASTER_POLICY_VERSION,
            side_meters: 8192,
            meters_per_pixel: AUTHORED_RASTER_METERS_PER_PIXEL,
        }
    );
    let text = error.to_string();
    for needle in [
        "terrain.water",
        "512px",
        "1024px",
        "policy v1",
        "side_meters=8192",
        "8 m/px",
    ] {
        assert!(text.contains(needle), "{needle} missing from {text}");
    }
    assert_eq!(
        rasters.validate_role("terrain.nope", 1024),
        Err(RasterResolutionError::UnknownFamily {
            role: "terrain.nope".to_string()
        })
    );
    assert!(rasters.validate_role("deposits.oil", 1024).is_ok());
    assert_eq!(
        rasters.log_line(),
        "raster-resolutions side=8192 policy=1 height=1024 water=1024 pollution=1024 \
         ore=1024 oil=1024 memory=8.0MiB clamp=none"
    );
}
