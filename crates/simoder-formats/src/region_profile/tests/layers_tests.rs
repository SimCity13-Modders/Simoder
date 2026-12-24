use super::*;

/// The policy table for the four supported custom sides: vanilla density (`2.0 m/px`
/// control/grass, `1.0 m/px` road), powers of two, monotonic, with explicit clamps.
#[test]
fn layer_resolution_policy_matches_the_vanilla_density_anchor() {
    assert_eq!(
        CityDimensionProfile::vanilla().layer_resolutions(),
        LayerResolutions {
            variant: LayerVariant::Quality,
            control_rt_side: 1024,
            eco_rt_side: 128,
            decal_cap: MAX_DECAL_RT_SIDE,
            contour_rt_side: 128,
            grass_rt_side: 1024,
            road_rt_side: 2048,
            control_clamped: false,
            control_raised: false,
            grass_clamped: false,
            road_clamped: false,
            decal_clamped: false,
            decal_raised: false,
        },
        "the vanilla mount keeps the retail table byte-identically"
    );
    // `declared` is the shipped `derive_secondary_sides` control declaration (a minimum).
    for (
        side,
        declared,
        expected_control,
        expected_grass,
        expected_road,
        expected_decal,
        clamp,
        raised,
    ) in [
        (
            4096_u32, 2048_u32, 2048_u32, 2048_u32, 4096_u32, 2048_u32, "none", "decal",
        ),
        (8192, 2048, 4096, 4096, 8192, 4096, "none", "control,decal"),
        (
            16_384,
            4096,
            8192,
            8192,
            8192,
            4096,
            "road,decal",
            "control",
        ),
        (
            32_768,
            4096,
            8192,
            8192,
            8192,
            4096,
            "control,grass,road,decal",
            "none",
        ),
    ] {
        let eco = if side == 4096 { 256 } else { 512 };
        let profile = CityDimensionProfile::new(side, eco, side / 8, 512, declared).unwrap();
        let layers = profile.layer_resolutions();
        assert_eq!(layers.control_rt_side, expected_control, "{side} m control");
        assert_eq!(layers.grass_rt_side, expected_grass, "{side} m grass");
        assert_eq!(layers.road_rt_side, expected_road, "{side} m road");
        assert_eq!(layers.eco_rt_side, expected_decal, "{side} m decal");
        assert_eq!(
            layers.contour_rt_side, eco,
            "{side} m contour follows ecoSide"
        );
        assert_eq!(layers.lot_uv_rt_side(), expected_decal, "{side} m lot-uv");
        assert_eq!(layers.clamp_label(), clamp, "{side} m clamp");
        assert_eq!(layers.declaration_label(), raised, "{side} m declaration");
        for (name, layer) in layers.layers() {
            assert!(layer.is_power_of_two(), "{side} m {name} = {layer}");
            assert!(layer <= MAX_LAYER_RT_SIDE, "{side} m {name} = {layer}");
        }
        // The quality anchor: control and grass are `2.0 m/px`, the roadbed `<= 1.0 m/px`
        // before the hardware clamp.
        let mpp = layers.meters_per_pixel(side);
        assert_eq!(mpp[0].0, "control");
        assert_eq!(mpp[2].0, "grass");
        assert_eq!(mpp[2].1, side as f32 / expected_grass as f32);
        if !clamp.contains("road") {
            assert_eq!(mpp[3].1, 1.0, "{side} m road density");
        }
        if side <= 8192 {
            assert_eq!(mpp[0].1, 2.0, "{side} m control density");
            assert_eq!(mpp[2].1, 2.0, "{side} m grass density");
            assert_eq!(
                mpp[1].0, "decal",
                "the combined surface family is the decal carrier"
            );
            assert_eq!(
                mpp[1].1, 2.0,
                "{side} m decal density matches the terrain density"
            );
        }
    }
    // Monotonic non-decreasing across the four sides, never above the ceiling.
    let sides = [4096_u32, 8192, 16_384, 32_768];
    let tables: Vec<LayerResolutions> = sides
        .iter()
        .map(|side| {
            CityDimensionProfile::new(*side, 512, side / 8, 512, 2048)
                .unwrap()
                .layer_resolutions()
        })
        .collect();
    for pair in tables.windows(2) {
        assert!(pair[0].control_rt_side <= pair[1].control_rt_side);
        assert!(pair[0].grass_rt_side <= pair[1].grass_rt_side);
        assert!(pair[0].road_rt_side <= pair[1].road_rt_side);
    }
}

/// A declaration coarser than the policy is raised to the policy side, never allowed to lower
/// quality; a denser declaration is honoured. Both are explicit in the log line.
#[test]
fn a_declaration_is_a_minimum_never_a_quality_downgrade() {
    let coarser = CityDimensionProfile::new(8192, 512, 1024, 512, 2048)
        .unwrap()
        .layer_resolutions();
    assert_eq!(
        coarser.control_rt_side, 4096,
        "the 2048 declaration is raised"
    );
    assert!(coarser.control_raised);
    assert_eq!(coarser.declaration_label(), "control,decal");
    assert!(coarser.log_line(8192).contains("raised=control,decal"));

    let denser = CityDimensionProfile::new(8192, 512, 1024, 512, 4096)
        .unwrap()
        .layer_resolutions();
    assert_eq!(
        denser.control_rt_side, 4096,
        "a denser declaration is honoured"
    );
    assert!(!denser.control_raised);
    assert_eq!(
        denser.declaration_label(),
        "decal",
        "the declared ecoSide is still coarser than the decal policy at 8 km"
    );

    // At 32 km the declaration can never reach the clamped policy side, so the clamp (not a
    // "raised" declaration) is what reports the quality loss.
    let capped = CityDimensionProfile::new(32_768, 512, 4096, 1024, 4096)
        .unwrap()
        .layer_resolutions();
    assert_eq!(capped.control_rt_side, MAX_LAYER_RT_SIDE);
    assert!(capped.control_clamped);
    assert!(!capped.control_raised);
}

/// The memory estimate is the documented `side² × bytes_per_pixel` sum over the four families,
/// and the single log line carries the full table, both budgets and the clamp/raise labels.
#[test]
fn layer_resolution_memory_estimate_matches_the_documented_sum() {
    let layers = CityDimensionProfile::new(8192, 512, 1024, 512, 2048)
        .unwrap()
        .layer_resolutions();
    let expected_pixels = 4096_u64 * 4096 + 4096 * 4096 + 4096 * 4096 + 8192 * 8192;
    assert_eq!(layers.rgba8_total_bytes(), expected_pixels * 4);
    assert_eq!(layers.rgba32f_total_bytes(), expected_pixels * 16);
    assert_eq!(layers.rgba8_total_bytes() / (1024 * 1024), 448);
    assert_eq!(layers.rgba32f_total_bytes() / (1024 * 1024), 1792);
    // The log model floor (omits controlMapRT2 + second grass) and the full 17-record set.
    let model_mib = layers.layer_memory_bytes() as f64 / (1024.0 * 1024.0);
    let allocated_mib = layers.layer_allocated_bytes() as f64 / (1024.0 * 1024.0);
    assert!((model_mib - 619.3).abs() < 0.06, "model {model_mib:.1} MiB");
    assert!(
        (allocated_mib - 747.3).abs() < 0.06,
        "allocated {allocated_mib:.1} MiB"
    );
    // Full set = model + controlMapRT2 + second grass target, both at the policy sides.
    assert_eq!(
        layers.layer_allocated_bytes(),
        layers.layer_memory_bytes() + (4096_u64 * 4096 + 4096 * 4096) * 4
    );
    let line = layers.log_line(8192);
    assert_eq!(
        line,
        "layer-resolutions variant=quality side=8192 control=4096 decal=4096 decalCap=4096 contour=512 \
         lot-uv=4096 grass=4096 road=8192 memory=619.3MiB-layer/448.0MiB-rgba8/1792.0MiB-rgba32f \
         allocated=747.3MiB-layer clamp=none raised=control,decal"
    );
    // 16/32 km keep the clamped set inside the same budget and name the loss.
    for side in [16_384_u32, 32_768] {
        let capped = CityDimensionProfile::new(side, 512, side / 8, 512, 4096)
            .unwrap()
            .layer_resolutions();
        assert_eq!(capped.rgba8_total_bytes() / (1024 * 1024), 832, "{side} m");
        assert_eq!(
            capped.rgba32f_total_bytes() / (1024 * 1024),
            3328,
            "{side} m"
        );
        assert!(capped.log_line(side).contains("clamp="));
        assert!(!capped.log_line(side).contains("clamp=none"));
    }
}

/// The retail mount ignores the variant: every variant returns the retail table unchanged.
#[test]
fn the_retail_profile_ignores_the_variant() {
    let retail = CityDimensionProfile::vanilla().layer_resolutions();
    for variant in LayerVariant::ALL {
        let profile = CityDimensionProfile::vanilla().with_layer_variant(variant);
        let layers = profile.layer_resolutions();
        assert_eq!(layers.control_rt_side, retail.control_rt_side, "{variant}");
        assert_eq!(layers.eco_rt_side, retail.eco_rt_side, "{variant}");
        assert_eq!(layers.contour_rt_side, retail.contour_rt_side, "{variant}");
        assert_eq!(layers.grass_rt_side, retail.grass_rt_side, "{variant}");
        assert_eq!(layers.road_rt_side, retail.road_rt_side, "{variant}");
        assert_eq!(
            layers.variant(),
            LayerVariant::Quality,
            "{variant}: the retail table is the fixed quality set"
        );
        assert_eq!(layers.control_rt_side, 1024);
        assert_eq!(layers.eco_rt_side, retail.eco_rt_side);
        assert_eq!(layers.contour_rt_side, 128);
        assert_eq!(layers.lot_uv_rt_side(), retail.lot_uv_rt_side());
        assert_eq!(layers.grass_rt_side, RETAIL_GRASS_RT_SIDE);
        assert_eq!(layers.road_rt_side, RETAIL_ROAD_RT_SIDE);
    }
}

/// The retail (`2 km` Vanilla) table's projected memory is documented (`34.8 MiB` model floor,
/// `42.8 MiB` full set) and identical under every variant: the retail record set is never a
/// variant of the custom policy.
#[test]
fn retail_layer_table_memory_and_allocation_are_documented_and_variant_independent() {
    let layers = CityDimensionProfile::vanilla().layer_resolutions();
    let model_mib = layers.layer_memory_bytes() as f64 / (1024.0 * 1024.0);
    let allocated_mib = layers.layer_allocated_bytes() as f64 / (1024.0 * 1024.0);
    assert!(
        (model_mib - 34.8).abs() < 0.06,
        "vanilla model floor {model_mib:.1} MiB"
    );
    assert!(
        (allocated_mib - 42.8).abs() < 0.06,
        "vanilla full allocation {allocated_mib:.1} MiB"
    );
    for variant in LayerVariant::ALL {
        let other = CityDimensionProfile::vanilla()
            .with_layer_variant(variant)
            .layer_resolutions();
        assert_eq!(
            other.layer_memory_bytes(),
            layers.layer_memory_bytes(),
            "{variant} must not change the retail model floor"
        );
        assert_eq!(
            other.layer_allocated_bytes(),
            layers.layer_allocated_bytes(),
            "{variant} must not change the retail full allocation"
        );
    }
}

/// Current-order formats: every layered target is `4 B/px` under
/// every variant (the UTF-8 lane upgrades control/contour tokens to `R32F`; masks stay
/// `A8R8G8B8`-class; no lane arms `A32B32G32R32F`), so the full allocation is the record list
/// derived here plus the control colour mip chain and, when armed, the depth mip chain. The only
/// lever a variant pulls is density/cap plus the `minimal` depth-target drop.
#[test]
fn layer_allocation_counts_every_record_at_the_4_bpp_format_policy() {
    for variant in LayerVariant::ALL {
        let layers = variant_profile(8192, variant).layer_resolutions();
        let control = u64::from(layers.control_rt_side);
        let grass = u64::from(layers.grass_rt_side);
        let road = u64::from(layers.road_rt_side);
        let decal = u64::from(layers.eco_rt_side);
        let contour = u64::from(layers.contour_rt_side);
        let depth = u64::from(variant.has_depth_targets());
        // 17 records for quality/balanced, 13 for minimal: 3 control colour + depth +
        // 2 grass + 1 roadbed + 1 combined surface + 1 contour + 5 control colour mips +
        // 3 depth mips.
        let base = (3 + depth) * control * control
            + 2 * grass * grass
            + road * road
            + decal * decal
            + contour * contour;
        let mut mips = 0u64;
        for divisor in [2u64, 4, 8, 16, 32] {
            let side = control / divisor;
            mips += side * side;
        }
        for divisor in [2u64, 4, 8] {
            let side = control / divisor;
            mips += depth * side * side;
        }
        assert_eq!(
            layers.layer_allocated_bytes(),
            (base + mips) * 4,
            "{variant}: every record at 4 B/px including both mip chains"
        );
    }
    // The task's 8 km comparison: same format policy, density is the only lever.
    let balanced = variant_profile(8192, LayerVariant::Balanced).layer_resolutions();
    let minimal = variant_profile(8192, LayerVariant::Minimal).layer_resolutions();
    assert_eq!(balanced.layer_allocated_bytes() / (1024 * 1024), 507);
    assert_eq!(minimal.layer_allocated_bytes() / (1024 * 1024), 106);
    assert!(
        balanced.layer_allocated_bytes() - minimal.layer_allocated_bytes() > 400 * 1024 * 1024,
        "balanced -> minimal saves > 400 MiB at 8 km"
    );
}

/// A per-city variant change re-evaluates the policy at the same city side: there is no cached
/// table keyed by `side_meters` alone.
#[test]
fn the_policy_is_recomputed_from_side_and_variant_not_side_alone() {
    let quality = variant_profile(8192, LayerVariant::Quality).layer_resolutions();
    let balanced = variant_profile(8192, LayerVariant::Balanced).layer_resolutions();
    let minimal = variant_profile(8192, LayerVariant::Minimal).layer_resolutions();
    assert_ne!(
        quality, balanced,
        "same side, different variant -> different table"
    );
    assert_ne!(balanced, minimal);
    assert_ne!(
        quality.road_rt_side, balanced.road_rt_side,
        "the roadbed is the density the variant changes first"
    );
    for (variant, side) in [
        (LayerVariant::Quality, 8192),
        (LayerVariant::Balanced, 8192),
        (LayerVariant::Minimal, 8192),
    ] {
        assert!(
            variant_profile(side, variant)
                .layer_resolutions()
                .log_line(side)
                .contains(&format!("variant={variant}")),
            "{variant} is named in the adoption log line"
        );
    }
}
