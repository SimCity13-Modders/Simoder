use super::*;

/// The decal / ground-detail rule: proportional to the city
/// side, matching the terrain density under `quality` through the `8 km` maintainer city, with
/// the documented floor and cap and no dependence on the declared `ecoSide` above the floor.
#[test]
fn decal_family_is_proportional_with_a_floor_and_a_cap() {
    // `quality`: decal == terrain control side for 4/8 km, then capped at 4096.
    for (side, expected) in [
        (4096_u32, 2048_u32),
        (8192, 4096),
        (16_384, MAX_DECAL_RT_SIDE),
        (32_768, MAX_DECAL_RT_SIDE),
    ] {
        let profile = variant_profile(side, LayerVariant::Quality);
        let layers = profile.layer_resolutions();
        assert_eq!(layers.eco_rt_side, expected, "quality {side} m decal");
        if side <= 8192 {
            assert_eq!(
                layers.eco_rt_side, layers.control_rt_side,
                "quality {side} m decal matches the terrain density"
            );
        }
        // Meters per pixel stay at the terrain density until the cap, then double.
        let density = side as f32 / layers.eco_rt_side as f32;
        let expected_density = match side {
            4096 | 8192 => 2.0,
            16_384 => 4.0,
            _ => 8.0,
        };
        assert_eq!(density, expected_density, "{side} m");
    }
    // The cap is reported as `decal` in the clamp label.
    let capped = variant_profile(16_384, LayerVariant::Quality).layer_resolutions();
    assert!(capped.decal_clamped);
    assert!(capped.clamp_label().contains("decal"));

    // The declared `ecoSide` is a floor: a denser declaration is honoured, never downgraded.
    let dense = CityDimensionProfile::new(4096, 2048, 512, 2048, 2048)
        .unwrap()
        .layer_resolutions();
    assert_eq!(
        dense.eco_rt_side, 2048,
        "a 2048 px ecoSide declaration stays a minimum"
    );
    assert!(!dense.decal_raised);
    assert_eq!(dense.declaration_label(), "none");

    // Cheaper variants halve (`balanced`) and quarter (`minimal`) the quality decal side.
    let quality = variant_profile(8192, LayerVariant::Quality).layer_resolutions();
    let balanced = variant_profile(8192, LayerVariant::Balanced).layer_resolutions();
    let minimal = variant_profile(8192, LayerVariant::Minimal).layer_resolutions();
    assert_eq!(quality.eco_rt_side, 4096);
    assert_eq!(balanced.eco_rt_side, 2048);
    assert_eq!(minimal.eco_rt_side, 1024);
    assert!(minimal.eco_rt_side < balanced.eco_rt_side);
    assert!(balanced.eco_rt_side < quality.eco_rt_side);
    // VRAM stays ordered across every supported side.
    for side in [4096_u32, 8192, 16_384, 32_768] {
        let q = variant_profile(side, LayerVariant::Quality)
            .layer_resolutions()
            .layer_memory_bytes();
        let b = variant_profile(side, LayerVariant::Balanced)
            .layer_resolutions()
            .layer_memory_bytes();
        let m = variant_profile(side, LayerVariant::Minimal)
            .layer_resolutions()
            .layer_memory_bytes();
        assert!(m < b && b < q, "{side} m budgets stay ordered");
        let q_full = variant_profile(side, LayerVariant::Quality)
            .layer_resolutions()
            .layer_allocated_bytes();
        let b_full = variant_profile(side, LayerVariant::Balanced)
            .layer_resolutions()
            .layer_allocated_bytes();
        let m_full = variant_profile(side, LayerVariant::Minimal)
            .layer_resolutions()
            .layer_allocated_bytes();
        assert!(
            m_full < b_full && b_full < q_full,
            "{side} m full budgets stay ordered"
        );
    }
}

/// LMT-12: the decal cap is operator-configurable, clamped to the D3D9 texture ceiling, and
/// reported in the log line; the adapter exposes the clamp in config.
#[test]
fn decal_cap_override_parses_clamps_to_d3d9_and_changes_the_table() {
    assert_eq!(DECAL_RT_CAP_ENV, "SIMODER_MAX_DECAL_RT_SIDE");
    assert_eq!(decal_rt_cap_from(None), MAX_DECAL_RT_SIDE);
    assert_eq!(decal_rt_cap_from(Some("")), MAX_DECAL_RT_SIDE);
    assert_eq!(decal_rt_cap_from(Some("not-a-number")), MAX_DECAL_RT_SIDE);
    assert_eq!(decal_rt_cap_from(Some("8192")), MAX_LAYER_RT_SIDE);
    assert_eq!(
        decal_rt_cap_from(Some("16384")),
        MAX_LAYER_RT_SIDE,
        "the D3D9 safety clamp caps the override at 8192"
    );
    assert_eq!(decal_rt_cap_from(Some("2048")), 2048);
    assert_eq!(decal_rt_cap_from(Some(" 4096 ")), 4096);
    assert_eq!(
        decal_rt_cap_from(Some("3000")),
        2048,
        "a non-power-of-two override rounds down"
    );
    assert_eq!(decal_rt_cap_from(Some("8")), MIN_DECAL_RT_SIDE);
    assert_eq!(decal_rt_cap_from(Some("999999999999")), MAX_LAYER_RT_SIDE);

    // Raising the cap to the D3D9 ceiling lets 16 km keep the 2 m/px density.
    let sixteen = variant_profile(16_384, LayerVariant::Quality)
        .layer_resolutions_with_decal_cap(MAX_LAYER_RT_SIDE);
    assert_eq!(sixteen.decal_cap, MAX_LAYER_RT_SIDE);
    assert_eq!(sixteen.eco_rt_side, MAX_LAYER_RT_SIDE);
    assert!(!sixteen.decal_clamped);
    let thirty_two = variant_profile(32_768, LayerVariant::Quality)
        .layer_resolutions_with_decal_cap(MAX_LAYER_RT_SIDE);
    assert_eq!(thirty_two.eco_rt_side, MAX_LAYER_RT_SIDE);
    assert!(thirty_two.decal_clamped);
    assert!(thirty_two.eco_rt_side <= MAX_LAYER_RT_SIDE);
    // An attempted override above the D3D9 ceiling cannot exceed 8192.
    let beyond =
        variant_profile(32_768, LayerVariant::Quality).layer_resolutions_with_decal_cap(65_536);
    assert_eq!(beyond.eco_rt_side, MAX_LAYER_RT_SIDE);
    // A lower cap lowers the decal density (2048 -> 2x coarser at 8 km) and names the clamp.
    let lowered =
        variant_profile(8192, LayerVariant::Quality).layer_resolutions_with_decal_cap(2048);
    assert_eq!(lowered.eco_rt_side, 2048);
    assert!(lowered.decal_clamped);
    assert_eq!(lowered.clamp_label(), "decal");
    // Variant caps still win when smaller (Minimal stays <= 2048).
    let minimal = variant_profile(16_384, LayerVariant::Minimal)
        .layer_resolutions_with_decal_cap(MAX_LAYER_RT_SIDE);
    assert_eq!(minimal.decal_cap, MINIMAL_LAYER_RT_SIDE);
    assert!(minimal.eco_rt_side <= MINIMAL_LAYER_RT_SIDE);
    // The log line reports the effective cap.
    assert!(sixteen.log_line(16_384).contains("decalCap=8192"));
    assert!(
        variant_profile(16_384, LayerVariant::Quality)
            .layer_resolutions()
            .log_line(16_384)
            .contains("decalCap=4096")
    );
}
