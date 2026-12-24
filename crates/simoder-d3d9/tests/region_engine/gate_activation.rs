#![forbid(unsafe_code)]

//! Provisioned region/city environment and alias activation through the instance gate.

use super::*;

/// A declared region's own environment group (the state a cold `loadGame` reads for the region
/// map) is accepted by the instance gate once it is provisioned as an alias of the active city
/// profile, while a genuinely foreign environment still rejects (`SC_CITY_LOAD_FAILED_ERROR 102`
/// regression).
#[test]
fn provisioned_region_environment_opens_the_instance_gate_and_foreign_ids_still_reject() {
    use std::sync::atomic::Ordering;

    let registry = RegionEnvironmentRegistry::new();
    let profile =
        resolved(CityDimensionProfile::new(8192, 512, 1024, 512, 2048).expect("profile is valid"));
    registry
        .register_profile("mod.region", u64::from(CITY_ENVIRONMENT), profile)
        .expect("city profile registers");
    registry
        .provision_environment_alias(
            "mod.region",
            u64::from(CITY_ENVIRONMENT),
            u64::from(REGION_ENVIRONMENT),
        )
        .expect("the declared region group aliases the city profile");
    registry
        .activate_environment(u64::from(CITY_ENVIRONMENT))
        .expect("city environment activates");

    let scalars = registry.active_scalars();
    assert_eq!(
        scalars.alternate_environment_id.load(Ordering::Acquire),
        u64::from(REGION_ENVIRONMENT),
        "activating the city profile publishes its region-environment alias"
    );
    assert!(
        !registry.is_city_custom_active(),
        "before any InitGame publishes an environment the gate fails closed"
    );

    // The city instance's own `cEcoGame::InitGame` publishes the city environment.
    scalars
        .city_environment
        .store(CITY_ENVIRONMENT, Ordering::Release);
    scalars
        .city_environment_known
        .store(true, Ordering::Release);
    assert!(registry.is_city_custom_active());

    // A cold load reads the region state first: its EGB carries the declared region group, which
    // is provisioned on the same profile, so the gate must use the custom dimensions.
    scalars
        .city_environment
        .store(REGION_ENVIRONMENT, Ordering::Release);
    assert!(
        registry.is_city_custom_active(),
        "a provisioned region environment must take the custom path"
    );
    assert_eq!(
        registry.instance_environment_match(REGION_ENVIRONMENT),
        InstanceEnvironmentMatch::Alias,
        "the provisioned region group names the alias match kind"
    );
    assert_eq!(
        registry.instance_environment_match(CITY_ENVIRONMENT),
        InstanceEnvironmentMatch::Profile,
        "the registered city environment names the profile match kind"
    );
    assert_eq!(registry.terrain_scale_override(1024.0), 4096.0);

    // A foreign or corrupt state keeps the retail 128x128 replay and the gate reports closed.
    scalars
        .city_environment
        .store(0xDEAD_BEEF, Ordering::Release);
    assert!(
        !registry.is_city_custom_active(),
        "a genuinely foreign environment must still reject"
    );
    assert_eq!(
        registry.instance_environment_match(0xDEAD_BEEF),
        InstanceEnvironmentMatch::None
    );
    assert_eq!(registry.terrain_scale_override(1024.0), 1024.0);

    // A zero alias (no declared region group) can never be provisioned.
    assert!(
        registry
            .provision_environment_alias("mod.region", u64::from(CITY_ENVIRONMENT), 0)
            .is_err()
    );

    // A declared vanilla profile may provision an alias, but level one keeps the retail path: an
    // alias of a vanilla (or inactive) profile must never open the custom dimensions.
    const VANILLA_ENVIRONMENT: u32 = 0x1234_5678;
    let vanilla = RegionEnvironmentRegistry::new();
    vanilla
        .register_profile(
            "__base",
            u64::from(VANILLA_ENVIRONMENT),
            CityDimensionProfile::vanilla(),
        )
        .expect("the vanilla profile registers");
    vanilla
        .provision_environment_alias(
            "__base",
            u64::from(VANILLA_ENVIRONMENT),
            u64::from(REGION_ENVIRONMENT),
        )
        .expect("the vanilla profile may alias a declared region group");
    vanilla
        .activate_environment(u64::from(VANILLA_ENVIRONMENT))
        .expect("the vanilla profile activates");
    publish_city_environment(&vanilla, REGION_ENVIRONMENT);
    assert_eq!(
        vanilla.instance_environment_match(REGION_ENVIRONMENT),
        InstanceEnvironmentMatch::Alias,
        "the comparison names the alias even for a vanilla profile"
    );
    assert!(
        !vanilla.is_city_custom_active(),
        "a vanilla profile never opens the custom gate, alias or not"
    );
    assert_eq!(vanilla.terrain_scale_override(1024.0), 1024.0);
}

/// A UI-click load never runs the native `loadGame` dispatch, so no city scope is published before
/// the engine reads the state. The instance gate publishes the state header's EGB environment and
/// calls the adopter, which must open the gate **and** publish this load's city scope for a
/// **provisioned** environment.
#[test]
fn provisioned_city_environment_adopts_and_publishes_the_scope_from_the_state_header() {
    let registry = RegionEnvironmentRegistry::new();
    let profile =
        resolved(CityDimensionProfile::new(8192, 512, 1024, 512, 2048).expect("profile is valid"));
    registry
        .register_profile("mod.region", u64::from(CITY_ENVIRONMENT), profile)
        .expect("city profile registers");
    registry
        .provision_environment_alias(
            "mod.region",
            u64::from(CITY_ENVIRONMENT),
            u64::from(REGION_ENVIRONMENT),
        )
        .expect("region environment aliases the city profile");
    assert!(
        !registry.is_custom_active(),
        "a declared profile alone does not arm the custom dimensions"
    );
    assert!(
        registry.city_scope().is_none(),
        "a UI-click load has no published city scope"
    );

    // The instance gate publishes `[cEcoGame+0x3D4]` and then calls the adopter.
    publish_city_environment(&registry, CITY_ENVIRONMENT);
    assert_eq!(
        registry.adopt_state_environment(CITY_ENVIRONMENT),
        Some(profile),
        "the provisioned city environment is adopted from the state header"
    );
    assert!(
        registry.is_city_custom_active(),
        "the instance gate takes the custom dimensions"
    );
    assert_eq!(
        registry.city_scope(),
        Some(CITY_ENVIRONMENT),
        "the adopter publishes this load's scope before the state read"
    );
    assert_eq!(
        registry.city_scope_source(),
        Some(simoder_d3d9::region_engine::activation::CityScopeSource::InstanceGate),
        "the probe can name the scope publisher"
    );
    assert!(
        registry.is_city_scope_custom(),
        "the instance scope and the active profile agree for this load"
    );
    assert_eq!(
        registry.adopt_state_environment(CITY_ENVIRONMENT),
        None,
        "a second InitGame of the same state is an idempotent confirmation"
    );
    assert_eq!(
        registry.city_scope(),
        Some(CITY_ENVIRONMENT),
        "the repeated instance keeps the same scope"
    );
}

/// The declared region's own environment group is provisioned as an alias, so a cold state that
/// carries that group also opens the gate from the state header alone. The published scope must be
/// the **owning profile's** city environment, never the accepted alias: the alias owns no profile,
/// so publishing it made scope-gated sites resolve vanilla dimensions while the instance gate
/// applied the custom profile.
#[test]
fn provisioned_region_alias_adopts_and_publishes_the_owning_profile_scope() {
    let registry = RegionEnvironmentRegistry::new();
    // Explicit `layerVariant` wins over the side default (8 km would otherwise resolve Balanced).
    let profile = CityDimensionProfile::new(8192, 512, 1024, 512, 2048)
        .expect("profile is valid")
        .with_layer_variant(LayerVariant::Quality);
    assert_eq!(profile.layer_variant(), LayerVariant::Quality);
    assert_eq!(profile.layer_variant_source().as_str(), "config");
    registry
        .register_profile("mod.region", u64::from(CITY_ENVIRONMENT), profile)
        .expect("city profile registers");
    registry
        .provision_environment_alias(
            "mod.region",
            u64::from(CITY_ENVIRONMENT),
            u64::from(REGION_ENVIRONMENT),
        )
        .expect("region environment aliases the city profile");

    publish_city_environment(&registry, REGION_ENVIRONMENT);
    assert_eq!(
        registry.adopt_state_environment(REGION_ENVIRONMENT),
        Some(profile)
    );
    assert!(registry.is_city_custom_active());
    assert_eq!(
        registry
            .state_environment_owner(REGION_ENVIRONMENT)
            .map(|(id, profile)| (id, profile.side_meters(), profile.layer_variant())),
        Some((u64::from(CITY_ENVIRONMENT), 8192, LayerVariant::Quality)),
        "the alias resolves to the profile that provisioned it"
    );
    assert_eq!(
        registry.city_scope(),
        Some(CITY_ENVIRONMENT),
        "the accepted alias publishes its owning profile's city environment, never the alias id"
    );
    assert_eq!(
        registry.city_scope_source(),
        Some(CityScopeSource::InstanceGate)
    );
    assert_eq!(
        registry.active_city_scope_profile(),
        Some(profile),
        "the published scope resolves the owning profile's side and layer variant"
    );
    assert!(registry.is_city_scope_custom());
}
