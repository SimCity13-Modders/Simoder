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

/// Near height/normal RTT side follows the Vanilla `8 m/px` density (`side / 8` = `f0_side`):
/// retail `256`, custom `512/1024/2048/4096` for `4/8/16/32 km`, and the F0 raster side and row
/// stride keep the same `side / 8` density.
#[test]
fn height_rt_side_matches_the_vanilla_density_and_the_f0_anchor() {
    let vanilla = CityDimensionProfile::vanilla();
    assert_eq!(vanilla.height_rt_side(), 256);
    assert_eq!(vanilla.height_rt_side(), RETAIL_TERRAIN_HEIGHT_RT_SIDE);
    assert_eq!(vanilla.f0_side(), 256);
    assert_eq!(vanilla.f0_shift(), 8);

    // (side, f0_side, height_rt_side, f0_shift)
    let cases = [
        (4096u32, 512u32, 512u32, 9u8),
        (8192, 1024, 1024, 10),
        (16_384, 2048, 2048, 11),
        (32_768, 4096, 4096, 12),
    ];
    for (side, f0_side, height_rt_side, f0_shift) in cases {
        let profile = CityDimensionProfile::new(side, 512, f0_side, 1024, 4096).unwrap();
        assert_eq!(
            profile.height_rt_side(),
            height_rt_side,
            "{side} m height side"
        );
        assert_eq!(profile.f0_side(), f0_side, "{side} m F0 side unchanged");
        assert_eq!(profile.f0_shift(), f0_shift, "{side} m F0 stride unchanged");
        assert_eq!(
            profile.height_rt_side(),
            profile.f0_side(),
            "{side} m: the near height RT matches the F0 8 m/px Vanilla density"
        );
        assert_eq!(
            profile.height_rt_side() * TERRAIN_HEIGHT_RT_METERS_PER_PIXEL,
            side,
            "{side} m: height RT is the Vanilla 8 m/px density"
        );
    }

    // A custom `2048 m` profile is not the retail mount: it still gets the `8 m/px` density.
    let custom_2k = CityDimensionProfile::new(2048, 128, 256, 256, 2048).unwrap();
    assert!(!custom_2k.is_vanilla());
    assert_eq!(custom_2k.height_rt_side(), 256);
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
    let bad =
        r#"{"sideMeters":3000,"ecoSide":128,"f0Side":256,"physicsFace":256,"controlRtSide":1024}"#;
    assert!(serde_json::from_str::<CityDimensionProfile>(bad).is_err());
}
