use std::str::FromStr;

use super::*;

/// The per-variant density/cap rule for `4/8/16/32 km`, in pixels and `m/px`, and the
/// documented projected memory table. Every expected value is
/// derived from the rule declared on [`LayerVariant`], never from a per-side literal list.
#[test]
fn layer_variant_table_covers_every_side_in_pixels_density_and_memory() {
    for (variant, memory_mib, allocated_mib) in [
        (
            LayerVariant::Quality,
            [154.8_f64, 619.3, 1514.2, 1514.2],
            [186.8_f64, 747.3, 2026.2, 2026.2],
        ),
        (
            LayerVariant::Balanced,
            [94.8, 379.3, 427.3, 427.3],
            [126.8, 507.3, 555.3, 555.3],
        ),
        (
            LayerVariant::Minimal,
            [18.6, 74.3, 86.3, 86.3],
            [26.6, 106.3, 118.3, 118.3],
        ),
    ] {
        let cap = variant.layer_rt_cap();
        for (index, side) in [4096_u32, 8192, 16_384, 32_768].into_iter().enumerate() {
            let profile = variant_profile(side, variant);
            let layers = profile.layer_resolutions();
            assert_eq!(layers.variant(), variant, "{variant} {side} m");
            // The decal family is proportional to the city side under every variant, floored
            // and capped; the declared `ecoSide` is only a minimum.
            let decal_cap = variant.decal_rt_cap();
            let expected_decal = (side / variant.decal_density_divisor())
                .max(MIN_DECAL_RT_SIDE)
                .min(decal_cap)
                .max(profile.eco_side().min(decal_cap));
            assert_eq!(
                layers.eco_rt_side, expected_decal,
                "{variant} {side} m decal"
            );
            assert_eq!(
                layers.contour_rt_side,
                profile.eco_side(),
                "{variant} {side} m contour follows the declared ecoSide"
            );
            assert_eq!(layers.lot_uv_rt_side(), expected_decal);
            let (control_divisor, grass_divisor, road_divisor) = variant.density_divisors();
            for (name, family_side, divisor) in [
                ("control", layers.control_rt_side, control_divisor),
                ("grass", layers.grass_rt_side, grass_divisor),
                ("road", layers.road_rt_side, road_divisor),
            ] {
                let expected = (side / divisor).min(cap);
                assert_eq!(family_side, expected, "{variant} {side} m {name}");
                assert!(family_side.is_power_of_two());
                assert!(
                    family_side <= cap,
                    "{variant} {side} m {name} exceeds the cap"
                );
            }
            let mpp = layers.meters_per_pixel(side);
            for (name, pixels) in [
                ("control", layers.control_rt_side),
                ("grass", layers.grass_rt_side),
                ("road", layers.road_rt_side),
            ] {
                let density = mpp
                    .iter()
                    .find(|(layer, _)| *layer == name)
                    .map(|(_, density)| *density)
                    .expect("every family is reported");
                assert_eq!(
                    density,
                    side as f32 / pixels as f32,
                    "{variant} {side} m {name} density"
                );
            }
            let expected_mib = memory_mib[index];
            let actual_mib = layers.layer_memory_bytes() as f64 / (1024.0 * 1024.0);
            assert!(
                (actual_mib - expected_mib).abs() < 0.06,
                "{variant} {side} m projected memory {actual_mib:.1} MiB, \
                 documented {expected_mib} MiB"
            );
            // The full 17-record set adds controlMapRT2 + the second grass target on top of
            // the model floor: `(control² + grass²) × 4 B` (the documented analysis table).
            let allocated = layers.layer_allocated_bytes() as f64 / (1024.0 * 1024.0);
            assert!(
                (allocated - allocated_mib[index]).abs() < 0.06,
                "{variant} {side} m allocated {allocated:.1} MiB, \
                 documented {} MiB",
                allocated_mib[index]
            );
            assert_eq!(
                layers.layer_allocated_bytes(),
                layers.layer_memory_bytes()
                    + (u64::from(layers.control_rt_side) * u64::from(layers.control_rt_side)
                        + u64::from(layers.grass_rt_side) * u64::from(layers.grass_rt_side))
                        * 4,
                "{variant} {side} m full set = model + controlMapRT2 + second grass"
            );
            // The documented fine print: the cap is inside the D3D9 ceiling and the variant
            // never exceeds the quality anchor's per-family side.
            assert!(cap <= MAX_LAYER_RT_SIDE);
        }
    }
    // `balanced` and `quality` share the control/grass density; only the roadbed halves.
    let quality = variant_profile(8192, LayerVariant::Quality).layer_resolutions();
    let balanced = variant_profile(8192, LayerVariant::Balanced).layer_resolutions();
    assert_eq!(quality.control_rt_side, balanced.control_rt_side);
    assert_eq!(quality.grass_rt_side, balanced.grass_rt_side);
    assert_eq!(quality.road_rt_side, 8192);
    assert_eq!(
        balanced.road_rt_side, 4096,
        "the accepted 2.0 m/px road trade-off"
    );
    // `minimal` is the only variant with no depth target/mip chain.
    assert!(
        LayerVariant::Minimal.control_target_count() < LayerVariant::Quality.control_target_count()
    );
    assert!(!LayerVariant::Minimal.has_depth_targets());
}

/// A declared `controlRtSide` stays a minimum under every variant: declaring the shipped
/// `side / 2` control side raises the `minimal` control family at `4 km` to `2048 px`, so the
/// pure variant table above is not silently applied over a denser declaration.
#[test]
fn a_declared_control_side_stays_a_minimum_under_every_variant() {
    let minimal = CityDimensionProfile::new(4096, 256, 512, 512, 2048)
        .expect("shipped 4 km declaration is valid")
        .with_layer_variant(LayerVariant::Minimal)
        .layer_resolutions();
    assert_eq!(
        minimal.control_rt_side, 2048,
        "the 2048 declaration is honoured"
    );
    assert!(!minimal.control_clamped);
    assert!(
        !minimal.control_raised,
        "denser than the minimal policy is not a raise"
    );
    assert_eq!(
        minimal.grass_rt_side, 1024,
        "only the declared family receives the floor"
    );
    assert_eq!(minimal.road_rt_side, 1024);
    assert_eq!(
        minimal.eco_rt_side, 512,
        "the minimal decal policy at 4 km is the 512 px floor"
    );
}

/// The raw stored default is `quality` and reproduces the pre-variant (`6243d1f`) tables; the
/// side-based default resolver is applied when a registry activates the profile.
#[test]
fn quality_variant_is_the_default_and_matches_the_pre_variant_policy() {
    assert_eq!(LayerVariant::default(), LayerVariant::Quality);
    let profile = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).expect("valid profile");
    assert_eq!(profile.layer_variant(), LayerVariant::Quality);
    assert_eq!(profile.layer_resolutions().variant(), LayerVariant::Quality);
    // The pre-variant policy: control/grass `side / 2`, road `side`, cap `8192`.
    assert_eq!(profile.layer_resolutions().control_rt_side, 4096);
    assert_eq!(profile.layer_resolutions().grass_rt_side, 4096);
    assert_eq!(profile.layer_resolutions().road_rt_side, 8192);
    assert_eq!(
        profile.layer_resolutions().eco_rt_side,
        4096,
        "quality sizes the decal family at the terrain density"
    );
    assert_eq!(profile.layer_resolutions().lot_uv_rt_side(), 4096);
}

/// The maintainer-approved default resolver: 4 km quality; 8/16 km balanced; 32 km minimal;
/// the retail 2 km side stays quality. Unknown sides fail closed with the named side error.
#[test]
fn default_layer_variant_resolves_by_city_side_and_rejects_unknown_sides() {
    for (side, expected) in [
        (2048, LayerVariant::Quality),
        (4096, LayerVariant::Quality),
        (8192, LayerVariant::Balanced),
        (16384, LayerVariant::Balanced),
        (32768, LayerVariant::Minimal),
        (65536, LayerVariant::Minimal),
    ] {
        assert_eq!(
            default_layer_variant_for_side(side)
                .unwrap_or_else(|error| panic!("side {side} must resolve: {error}")),
            expected,
            "side {side}"
        );
    }
    for invalid in [0, 1024, 3000, 12288, 131_072] {
        assert!(
            matches!(
                default_layer_variant_for_side(invalid),
                Err(RegionProfileError::InvalidSideMeters(value)) if value == invalid
            ),
            "side {invalid} must fail closed"
        );
    }
}

/// An omitted `layerVariant` keeps `source=default`; an explicit declaration (including
/// `quality` at 8 km) wins with `source=config`, and the resolver never overrides it.
#[test]
fn explicit_layer_variant_wins_over_the_side_default() {
    let defaulted: CityDimensionProfile = serde_json::from_str(
        r#"{"sideMeters":8192,"ecoSide":512,"f0Side":1024,"physicsFace":512,"controlRtSide":4096}"#,
    )
    .expect("defaulted profile");
    assert_eq!(
        defaulted.layer_variant_source(),
        LayerVariantSource::Default
    );
    assert_eq!(
        defaulted.resolved_layer_variant().unwrap(),
        LayerVariant::Balanced
    );
    let resolved = defaulted.resolve_layer_variant().unwrap();
    assert_eq!(resolved.layer_variant(), LayerVariant::Balanced);
    assert_eq!(resolved.layer_variant_source(), LayerVariantSource::Default);

    let explicit: CityDimensionProfile = serde_json::from_str(
        r#"{"sideMeters":8192,"ecoSide":512,"f0Side":1024,"physicsFace":512,"controlRtSide":4096,"layerVariant":"quality"}"#,
    )
    .expect("explicit profile");
    assert_eq!(explicit.layer_variant(), LayerVariant::Quality);
    assert_eq!(explicit.layer_variant_source(), LayerVariantSource::Config);
    assert_eq!(
        explicit.resolved_layer_variant().unwrap(),
        LayerVariant::Quality
    );
    assert_eq!(
        explicit.resolve_layer_variant().unwrap().layer_variant(),
        LayerVariant::Quality
    );
    assert_eq!(
        default_layer_variant_for_side(32768).unwrap().as_str(),
        "minimal"
    );
}

/// The single string representation is shared by the declaration, the log line and the docs;
/// an unknown persisted value is a typed error naming the field and the allowed values.
#[test]
fn the_variant_string_form_is_single_sourced_and_strict() {
    for variant in LayerVariant::ALL {
        assert_eq!(variant.to_string(), variant.as_str());
        assert_eq!(
            LayerVariant::from_str(variant.as_str()).expect("own name parses"),
            variant
        );
        let json = serde_json::to_string(&variant).expect("serializes");
        assert_eq!(json, format!("\"{}\"", variant.as_str()));
    }
    for (text, expected) in [
        (r#""quality""#, LayerVariant::Quality),
        (r#""balanced""#, LayerVariant::Balanced),
        (r#""minimal""#, LayerVariant::Minimal),
        (r#""BALANCED""#, LayerVariant::Balanced),
    ] {
        let parsed: LayerVariant = serde_json::from_str(text).expect("known variant");
        assert_eq!(parsed, expected);
    }
    for text in [r#""ultra""#, r#"" balanced""#, r#""""#] {
        let error =
            serde_json::from_str::<LayerVariant>(text).expect_err("unknown variant is rejected");
        let message = error.to_string();
        for needle in ["layerVariant", "quality", "balanced", "minimal"] {
            assert!(message.contains(needle), "{needle} missing from {message}");
        }
    }
    let profile: CityDimensionProfile = serde_json::from_str(
        r#"{"sideMeters":8192,"ecoSide":512,"f0Side":1024,"physicsFace":512,
            "controlRtSide":2048,"layerVariant":"balanced"}"#,
    )
    .expect("a variant-aware profile declaration parses");
    assert_eq!(profile.layer_variant(), LayerVariant::Balanced);
    // An omitted field keeps the default.
    let defaulted: CityDimensionProfile = serde_json::from_str(
        r#"{"sideMeters":8192,"ecoSide":512,"f0Side":1024,"physicsFace":512,
            "controlRtSide":2048}"#,
    )
    .expect("a variant-less declaration parses");
    assert_eq!(defaulted.layer_variant(), LayerVariant::Quality);
}
