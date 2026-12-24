#![forbid(unsafe_code)]

//! State-header scope publication, stale-scope clearing and declared multi-city custom profiles.

use super::*;

/// Two consecutive UI-click loads in different regions: the first city's scope must not survive the
/// menu, and the second load must open on **its own** scope, not the previous city's.
#[test]
fn region_engine_two_consecutive_state_header_loads_publish_their_own_scope() {
    const CITY_B_ENVIRONMENT: u32 = 0xA1B2_C3D4;
    const REGION_B_ENVIRONMENT: u32 = 0x0B0B_0B0B;

    let registry = RegionEnvironmentRegistry::new();
    let city_a =
        resolved(CityDimensionProfile::new(8192, 512, 1024, 512, 2048).expect("profile is valid"));
    let city_b = CityDimensionProfile::new(4096, 256, 512, 512, 1024).expect("profile is valid");
    registry
        .register_profile("mod.region-a", u64::from(CITY_ENVIRONMENT), city_a)
        .expect("city A profile registers");
    registry
        .provision_environment_alias(
            "mod.region-a",
            u64::from(CITY_ENVIRONMENT),
            u64::from(REGION_ENVIRONMENT),
        )
        .expect("region A aliases city A");
    registry
        .register_profile("mod.region-b", u64::from(CITY_B_ENVIRONMENT), city_b)
        .expect("city B profile registers");
    registry
        .provision_environment_alias(
            "mod.region-b",
            u64::from(CITY_B_ENVIRONMENT),
            u64::from(REGION_B_ENVIRONMENT),
        )
        .expect("region B aliases city B");

    // First UI-click load: city A's state header opens the gate and publishes A's scope.
    publish_city_environment(&registry, CITY_ENVIRONMENT);
    assert_eq!(
        registry.adopt_state_environment(CITY_ENVIRONMENT),
        Some(city_a)
    );
    assert_eq!(registry.city_scope(), Some(CITY_ENVIRONMENT));
    assert!(registry.is_city_scope_custom());

    // Back to the menu: the scope is cleared, so nothing of city A survives.
    clear_city_scope(
        &registry,
        "no-active-city",
        CityScopeSource::CityObservation,
    );
    assert_eq!(registry.city_scope(), None);
    assert!(!registry.is_city_scope_custom());

    // Second UI-click load in another region: its state carries the region B group, which the
    // instance gate accepted as B's provisioned alias. The scope must become B's, never stay A's.
    publish_city_environment(&registry, REGION_B_ENVIRONMENT);
    assert_eq!(
        registry.adopt_state_environment(REGION_B_ENVIRONMENT),
        Some(city_b)
    );
    assert_eq!(
        registry.city_scope(),
        Some(CITY_B_ENVIRONMENT),
        "the second load opens on its own profile's city environment, never B's alias"
    );
    assert_eq!(
        registry.city_scope_source(),
        Some(CityScopeSource::InstanceGate)
    );
    assert!(registry.is_city_scope_custom());
    assert_ne!(registry.city_scope(), Some(REGION_ENVIRONMENT));
    assert_ne!(registry.city_scope(), Some(REGION_B_ENVIRONMENT));
    assert_eq!(
        registry
            .active_city_scope_profile()
            .map(|p| p.side_meters()),
        Some(4096),
        "the scope carries city B's dimensions"
    );

    // B is the active profile: A's city environment and A's provisioned alias are outside B's
    // accepted set, so neither can open the gate or leak A's 8192 m dimensions into B's load.
    for city_a_environment in [CITY_ENVIRONMENT, REGION_ENVIRONMENT] {
        assert_eq!(
            registry.instance_environment_match(city_a_environment),
            InstanceEnvironmentMatch::None,
            "an inactive profile's id or alias must not match the active profile"
        );
        publish_city_environment(&registry, city_a_environment);
        assert!(
            !registry.is_city_custom_active(),
            "A's environment {city_a_environment:08X} must not open B's gate"
        );
        assert_eq!(registry.terrain_scale_override(1024.0), 1024.0);
    }
    // Re-publishing B's own alias still opens the gate with B's dimensions.
    publish_city_environment(&registry, REGION_B_ENVIRONMENT);
    assert_eq!(
        registry.instance_environment_match(REGION_B_ENVIRONMENT),
        InstanceEnvironmentMatch::Alias
    );
    assert_eq!(registry.terrain_scale_override(1024.0), 2048.0);
}

/// The accepted alias of the already-active profile keeps the owning profile's scope: it is an
/// idempotent confirmation, never a re-publication of the profile-less alias id.
#[test]
fn region_engine_an_accepted_alias_keeps_the_owning_profile_scope() {
    let registry = RegionEnvironmentRegistry::new();
    let profile = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).expect("profile is valid");
    registry
        .register_profile("mod.region", u64::from(CITY_ENVIRONMENT), profile)
        .expect("city profile registers");
    registry
        .provision_environment_alias(
            "mod.region",
            u64::from(CITY_ENVIRONMENT),
            u64::from(REGION_ENVIRONMENT),
        )
        .expect("region aliases the city profile");

    // The previous load activated the profile and left the city scope published.
    adopt_city_environment(&registry, u64::from(CITY_ENVIRONMENT));
    assert_eq!(registry.city_scope(), Some(CITY_ENVIRONMENT));

    // The next state header carries the provisioned region group: the scope stays the profile.
    publish_city_environment(&registry, REGION_ENVIRONMENT);
    assert_eq!(
        registry.adopt_state_environment(REGION_ENVIRONMENT),
        None,
        "the profile is already accepted, so the adoption is an idempotent confirmation"
    );
    assert_eq!(
        registry.city_scope(),
        Some(CITY_ENVIRONMENT),
        "the accepted alias never replaces the profile's scope with the alias id"
    );
    assert!(registry.is_city_scope_custom());
}

/// An unprovisioned state environment fails closed: the previous custom scope must be cleared so
/// none of its resource/shader transforms run for a city the gate replays retail.
#[test]
fn region_engine_an_unknown_state_environment_clears_a_stale_custom_scope() {
    const FOREIGN_ENVIRONMENT: u32 = 0xDEAD_BEEF;

    let registry = RegionEnvironmentRegistry::new();
    let profile =
        resolved(CityDimensionProfile::new(8192, 512, 1024, 512, 2048).expect("profile is valid"));
    registry
        .register_profile("mod.region", u64::from(CITY_ENVIRONMENT), profile)
        .expect("city profile registers");
    publish_city_environment(&registry, CITY_ENVIRONMENT);
    assert_eq!(
        registry.adopt_state_environment(CITY_ENVIRONMENT),
        Some(profile)
    );
    assert!(registry.is_city_scope_custom());

    publish_city_environment(&registry, FOREIGN_ENVIRONMENT);
    assert_eq!(registry.adopt_state_environment(FOREIGN_ENVIRONMENT), None);
    assert_eq!(
        registry.city_scope(),
        None,
        "an unprovisioned state environment leaves no scope open"
    );
    assert!(!registry.is_city_scope_custom());
}

/// A declared vanilla state environment also clears the stale custom scope: the vanilla city must
/// not inherit the previous city's custom lanes (ownership guarantee).
#[test]
fn region_engine_a_declared_vanilla_state_environment_clears_a_stale_custom_scope() {
    const VANILLA_ENVIRONMENT: u32 = 0x1234_5678;

    let registry = RegionEnvironmentRegistry::new();
    let profile =
        resolved(CityDimensionProfile::new(8192, 512, 1024, 512, 2048).expect("profile is valid"));
    registry
        .register_profile("mod.region", u64::from(CITY_ENVIRONMENT), profile)
        .expect("city profile registers");
    registry
        .register_profile(
            "mod.region",
            u64::from(VANILLA_ENVIRONMENT),
            CityDimensionProfile::vanilla(),
        )
        .expect("a registered vanilla profile is a legal declaration");

    publish_city_environment(&registry, CITY_ENVIRONMENT);
    assert_eq!(
        registry.adopt_state_environment(CITY_ENVIRONMENT),
        Some(profile)
    );
    assert!(registry.is_city_scope_custom());

    publish_city_environment(&registry, VANILLA_ENVIRONMENT);
    assert_eq!(registry.adopt_state_environment(VANILLA_ENVIRONMENT), None);
    assert_eq!(registry.city_scope(), None);
    assert!(!registry.is_city_scope_custom());
    assert!(!registry.is_city_custom_active());
}

/// A load that did publish the city scope before the state read (the MCP/native path) is unchanged:
/// the gate is already open and the adopter is a no-op.
#[test]
fn a_published_city_scope_keeps_the_two_level_gate_unchanged() {
    let registry = RegionEnvironmentRegistry::new();
    let profile = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).expect("profile is valid");
    registry
        .register_profile("mod.region", u64::from(CITY_ENVIRONMENT), profile)
        .expect("city profile registers");
    let adoption = adopt_city_environment(&registry, u64::from(CITY_ENVIRONMENT));
    assert!(adoption.is_custom());
    publish_city_environment(&registry, CITY_ENVIRONMENT);
    assert!(registry.is_city_scope_custom());
    assert!(registry.is_city_custom_active());
    assert_eq!(registry.adopt_state_environment(CITY_ENVIRONMENT), None);
    // Switching to a vanilla city closes both levels again (no leak).
    registry
        .register_profile("mod.region", 0x2222_3333, CityDimensionProfile::vanilla())
        .expect("vanilla profile registers");
    let vanilla = adopt_city_environment(&registry, 0x2222_3333);
    assert!(
        !vanilla.is_custom(),
        "the declared vanilla profile is not custom"
    );
    publish_city_environment(&registry, 0x2222_3333);
    assert!(!registry.is_city_scope_custom());
    assert!(!registry.is_city_custom_active());
}

/// A declared `2 km` custom city (Schema 4 `widthMeters = 2048`) has the same *dimensions*
/// the retail `2048 m` profile, but it is still a declared custom environment: `apply_region`
/// marks it declared-custom, the engine's region loop (`8 km` → `4 km` → other `2 km` city) keeps
/// the custom profiles opening, and the target `2 km` install adopts **its** profile with the gate
/// open (`custom=true … side=2048`) so the authored state is not read under the retail replay path.
/// A plain registered vanilla profile and an unregistered vanilla `2 km` city keep the retail path.
#[test]
fn declared_2km_custom_city_in_a_multi_city_region_adopts_its_profile() {
    use simoder_d3d9::region_engine::RegionSlotMap;
    use simoder_d3d9::region_engine::region_apply::apply_region;
    use simoder_mods::region_manifest::RegionDeclaration;
    use std::sync::atomic::Ordering;

    const EIGHT: u32 = 0x534D_0000;
    const FOUR: u32 = 0x534D_0001;
    const SMALL_A: u32 = 0x534D_0004;
    const SMALL_B: u32 = 0x534D_0005;
    const DECLARED_VANILLA: u32 = 0x1234_5678;
    const RETAIL_VANILLA: u32 = 0xB1AF_B935;

    let declaration: RegionDeclaration = serde_json::from_str(
        r#"{
            "id": "mixedsizes",
            "resources": ["assets/terrain.package"],
            "city": [
                {"box": "eight", "environment": 1397555200, "sideMeters": 8192},
                {"box": "four", "environment": 1397555201, "sideMeters": 4096},
                {"box": "small-a", "environment": 1397555204, "sideMeters": 2048},
                {"box": "small-b", "environment": 1397555205, "sideMeters": 2048}
            ]
        }"#,
    )
    .expect("multi-city declaration parses and validates");
    let registry = RegionEnvironmentRegistry::new();
    let mut slots = RegionSlotMap::new();
    let applied = apply_region(
        &registry,
        &mut slots,
        "mod.schema4-mixedsizes",
        &declaration,
    )
    .expect("multi-city region applies");
    assert_eq!(applied.cities().len(), 4);
    for environment in [EIGHT, FOUR, SMALL_A, SMALL_B] {
        assert!(
            registry.state_environment_is_custom(environment),
            "declared city env 0x{environment:08X} must be custom"
        );
    }
    assert_eq!(
        registry
            .get_profile(u64::from(SMALL_A))
            .map(|p| p.side_meters()),
        Some(2048),
        "the 2 km declared profile is registered at the retail side"
    );

    // The engine initializes the region state and every *other* city before the target: the
    // adopter follows each state-header env and the profiles (4/8 km and the other 2 km city)
    // open in turn. 4 km / 8 km are unchanged.
    for (environment, side) in [(EIGHT, 8192), (FOUR, 4096), (SMALL_B, 2048)] {
        publish_city_environment(&registry, environment);
        let adopted = registry
            .adopt_state_environment(environment)
            .unwrap_or_else(|| panic!("declared env 0x{environment:08X} must adopt"));
        assert_eq!(adopted.side_meters(), side);
        assert_eq!(
            registry
                .active_city_scope_profile()
                .map(|profile| profile.side_meters()),
            Some(side)
        );
        assert!(registry.is_city_custom_active());
    }

    // The target 2 km city: its profile is active, the city scope is published and the gate is
    // open (the custom branch applies the retail-equal 2 km scalars over the authored state).
    publish_city_environment(&registry, SMALL_A);
    let adopted = registry
        .adopt_state_environment(SMALL_A)
        .expect("the declared 2 km profile activates");
    assert_eq!(adopted.side_meters(), 2048);
    assert!(registry.is_custom_active());
    assert!(registry.is_city_custom_active());
    assert!(registry.is_city_scope_custom());
    assert_eq!(registry.city_scope(), Some(SMALL_A));
    let profile = registry
        .active_city_scope_profile()
        .expect("the 2 km profile is the published city scope");
    assert_eq!(
        (
            profile.side_meters(),
            profile.eco_side(),
            profile.f0_side(),
            profile.physics_face(),
            profile.height_rt_side()
        ),
        (2048, 128, 256, 256, 256),
        "the 2 km profile is dimensionally retail"
    );
    let scalars = registry.active_scalars();
    assert_eq!(scalars.eco_side_pair[0].load(Ordering::Acquire), 128);
    assert_eq!(scalars.f0_shift.load(Ordering::Acquire), 8);
    assert_eq!(scalars.terrain_height_rt_side.load(Ordering::Acquire), 256);
    assert_eq!(scalars.physics_face.load(Ordering::Acquire), 256);
    assert_eq!(
        scalars.play_area_bounds(),
        play_area_bounds(&CityDimensionProfile::vanilla()),
        "the custom branch's 2 km bounds equal the retail box (overriding authored metadata)"
    );
    assert_eq!(registry.active_environment_id(), Some(u64::from(SMALL_A)));

    // Vanilla 2 km retail unchanged: a deliberately registered vanilla profile is legal but not
    // custom (retail replay, no scope), and an unregistered vanilla city keeps the fast path.
    registry
        .register_profile(
            "mod.vanilla",
            u64::from(DECLARED_VANILLA),
            CityDimensionProfile::vanilla(),
        )
        .expect("a registered vanilla profile is a legal declaration");
    assert!(!registry.state_environment_is_custom(DECLARED_VANILLA));
    publish_city_environment(&registry, DECLARED_VANILLA);
    assert_eq!(registry.adopt_state_environment(DECLARED_VANILLA), None);
    assert!(!registry.is_city_custom_active());
    assert!(!registry.is_city_scope_custom());
    assert_eq!(registry.city_scope(), None);

    publish_city_environment(&registry, RETAIL_VANILLA);
    assert_eq!(registry.adopt_state_environment(RETAIL_VANILLA), None);
    assert!(!registry.is_custom_active());
    assert!(!registry.is_city_custom_active());
    assert_eq!(registry.city_scope(), None);
}
