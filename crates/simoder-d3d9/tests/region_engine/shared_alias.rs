#![forbid(unsafe_code)]

//! Saved/fresh shared-alias site state, preview and mid-C city behavior.

use super::*;

/// Live regression: an existing saved 8 km region (`East Shore`,
/// region 67) has a profile-side site-0 state (`state_side=512`) under the shared alias. With the
/// 8 km profile already active from load dispatch, the adopter must arm only the alternate
/// environment so the site-0 read uses 512 dimensions — without changing the active profile,
/// city scope, scalar side, UV upload or chunk world space — and the city's own next `InitGame`
/// clears that temporary alternate again.
#[test]
fn existing_saved_shared_alias_site_state_opens_the_gate_without_clobbering_the_city() {
    use std::sync::atomic::Ordering;

    const SHARED_ALIAS: u32 = REGION_ENVIRONMENT;
    const SUPERFLAT_CITY: u32 = 0x534D_0000;
    let (registry, superflat_8k, _) = shared_alias_registry();
    let alternate = || {
        registry
            .active_scalars()
            .alternate_environment_id
            .load(Ordering::Acquire)
    };

    // Load dispatch / UI observation selected East Shore's 8 km profile before the site-0 read.
    assert!(adopt_city_environment(&registry, u64::from(SUPERFLAT_CITY)).is_custom());
    assert_eq!(registry.city_scope(), Some(SUPERFLAT_CITY));
    assert_eq!(
        registry.city_scope_source(),
        Some(CityScopeSource::CityObservation)
    );
    assert_eq!(
        registry.active_environment_id(),
        Some(u64::from(SUPERFLAT_CITY))
    );
    assert_eq!(
        alternate(),
        0,
        "the shared alias is not published by default"
    );

    // Region 67 is the active region and its saved site-0 state is 512-side.
    let layout = registry.prepare_shared_alias_site_state(
        SHARED_ALIAS,
        Some(512),
        AliasStateSource::ActiveRegionState,
    );
    assert_eq!(layout, SharedAliasSiteLayout::ActiveProfile);
    assert_eq!(layout.as_str(), "profile-active");
    assert_eq!(alternate(), u64::from(SHARED_ALIAS));
    assert_eq!(
        registry.city_scope(),
        Some(SUPERFLAT_CITY),
        "the city scope must not be clobbered by the site-0 read"
    );
    assert_eq!(
        registry.city_scope_source(),
        Some(CityScopeSource::CityObservation),
        "the scope publisher must not change"
    );
    assert_eq!(
        registry.active_environment_id(),
        Some(u64::from(SUPERFLAT_CITY))
    );
    assert_eq!(registry.active_city_scope_profile(), Some(superflat_8k));
    assert_eq!(
        registry
            .active_scalars()
            .side_meters_f32_bits
            .load(Ordering::Acquire),
        8192.0_f32.to_bits(),
        "the scalar side stays the active 8 km profile"
    );

    // The instance gate now opens the shared alias for this site-0 read with 512 dimensions.
    publish_city_environment(&registry, SHARED_ALIAS);
    assert_eq!(
        registry.instance_environment_match(SHARED_ALIAS),
        InstanceEnvironmentMatch::Alias
    );
    assert!(registry.is_city_custom_active());
    assert_eq!(
        registry.active_scalars().eco_side_pair[0].load(Ordering::Acquire),
        512,
        "the site-0 read gets the saved state's 512-side eco dimensions"
    );
    assert_eq!(
        registry.city_scope(),
        Some(SUPERFLAT_CITY),
        "the site-0 read never publishes its own scope"
    );

    // The city's own state initializes next: the idempotent adoption re-derives the profile and
    // clears the temporary shared-alias alternate.
    publish_city_environment(&registry, SUPERFLAT_CITY);
    assert_eq!(registry.adopt_state_environment(SUPERFLAT_CITY), None);
    assert_eq!(
        alternate(),
        0,
        "the next city InitGame clears the temporary shared-alias alternate"
    );
    assert_eq!(
        registry.instance_environment_match(SHARED_ALIAS),
        InstanceEnvironmentMatch::None
    );
    assert!(registry.is_city_custom_active());
    assert_eq!(registry.city_scope(), Some(SUPERFLAT_CITY));
    assert_eq!(registry.active_city_scope_profile(), Some(superflat_8k));
}

/// Live regression: creating a brand-new `MixedSizes` region (`Mid C`,
/// 4 km) in a Create Game UI flow has no load-dispatch active region, so the save scan's newest
/// site-0 state can come from another existing 8 km region (`observed_side=512`). A non-active
/// source must stay `shared-retail` (`alias=0`) and never clobber Mid C's 4 km scope, profile or
/// scalar side; a side mismatch on the active-region source also fails closed.
#[test]
fn fresh_shared_alias_region_state_stays_retail_and_never_clobbers_mid_c() {
    use std::sync::atomic::Ordering;

    const SHARED_ALIAS: u32 = REGION_ENVIRONMENT;
    const MID_C_CITY: u32 = 0x534D_0003;
    let (registry, _, mid_c_4k) = shared_alias_registry();
    let alternate = || {
        registry
            .active_scalars()
            .alternate_environment_id
            .load(Ordering::Acquire)
    };
    let side_bits = || {
        registry
            .active_scalars()
            .side_meters_f32_bits
            .load(Ordering::Acquire)
    };

    // Mid C (4 km) is the active city of the fresh MixedSizes region.
    assert!(adopt_city_environment(&registry, u64::from(MID_C_CITY)).is_custom());
    assert_eq!(registry.city_scope(), Some(MID_C_CITY));
    assert_eq!(registry.active_city_scope_profile(), Some(mid_c_4k));
    assert_eq!(side_bits(), 4096.0_f32.to_bits());
    assert_eq!(alternate(), 0);

    // No active region identity: the newest site-0 state on disk is 512-side from another region.
    let layout = registry.prepare_shared_alias_site_state(
        SHARED_ALIAS,
        Some(512),
        AliasStateSource::NewestRegionState,
    );
    assert_eq!(layout, SharedAliasSiteLayout::Retail);
    assert_eq!(layout.as_str(), "retail");
    assert_eq!(
        alternate(),
        0,
        "a fresh region must not pick up the 8 km alias"
    );
    assert_eq!(registry.city_scope(), Some(MID_C_CITY));
    assert_eq!(
        registry.active_environment_id(),
        Some(u64::from(MID_C_CITY))
    );
    assert_eq!(registry.active_city_scope_profile(), Some(mid_c_4k));
    assert_eq!(side_bits(), 4096.0_f32.to_bits());
    assert_eq!(
        registry.instance_environment_match(SHARED_ALIAS),
        InstanceEnvironmentMatch::None
    );

    // Even an active-region source with a 512-side state cannot open the 4 km profile's gate: the
    // side mismatch fails closed instead of clobbering Mid C to 8 km.
    let layout = registry.prepare_shared_alias_site_state(
        SHARED_ALIAS,
        Some(512),
        AliasStateSource::ActiveRegionState,
    );
    assert_eq!(layout, SharedAliasSiteLayout::Retail);
    assert_eq!(alternate(), 0);
    assert_eq!(registry.city_scope(), Some(MID_C_CITY));
    assert_eq!(registry.active_city_scope_profile(), Some(mid_c_4k));
    assert_eq!(side_bits(), 4096.0_f32.to_bits());
}

/// Active `Mid C` (4 km) + a shared-alias site-0 `InitGame` (`0x6BEC5DFF`) never clobbers the
/// published city scope, scalar side or reserved-uniform scope to the 8 km profile — neither the
/// fresh `128 x 128` bootstrap nor an old profile-side `512` state from another region.
#[test]
fn active_mid_c_ignores_the_shared_alias_region_view_state() {
    use std::sync::atomic::Ordering;

    const SHARED_ALIAS: u32 = REGION_ENVIRONMENT;
    const MID_C_CITY: u32 = 0x534D_0003;
    let (registry, _, mid_c_4k) = shared_alias_registry();
    let alternate = || {
        registry
            .active_scalars()
            .alternate_environment_id
            .load(Ordering::Acquire)
    };
    let side_bits = || {
        registry
            .active_scalars()
            .side_meters_f32_bits
            .load(Ordering::Acquire)
    };

    assert!(adopt_city_environment(&registry, u64::from(MID_C_CITY)).is_custom());
    assert_eq!(registry.city_scope(), Some(MID_C_CITY));
    assert_eq!(registry.active_city_scope_profile(), Some(mid_c_4k));
    assert_eq!(side_bits(), 4096.0_f32.to_bits());

    for saved_side in [Some(128), Some(512), None] {
        let layout = registry.prepare_shared_alias_site_state(
            SHARED_ALIAS,
            saved_side,
            AliasStateSource::ActiveRegionState,
        );
        assert_eq!(
            layout,
            SharedAliasSiteLayout::Retail,
            "saved_side={saved_side:?}"
        );
        assert_eq!(alternate(), 0, "saved_side={saved_side:?}");
        assert_eq!(registry.city_scope(), Some(MID_C_CITY));
        assert_eq!(
            registry.active_environment_id(),
            Some(u64::from(MID_C_CITY))
        );
        assert_eq!(registry.active_city_scope_profile(), Some(mid_c_4k));
        assert_eq!(side_bits(), 4096.0_f32.to_bits());
    }

    // Simulate the engine initializing the shared-alias region state while Mid C is active.
    publish_city_environment(&registry, SHARED_ALIAS);
    assert!(!registry.is_city_custom_active());
    assert_eq!(
        registry.adopt_state_environment_with_layout(
            SHARED_ALIAS,
            StateEnvironmentLayout::AliasBootstrap,
        ),
        None
    );
    assert_eq!(alternate(), 0);
    assert_eq!(registry.city_scope(), Some(MID_C_CITY));
    assert_eq!(
        registry.city_scope_source(),
        Some(CityScopeSource::CityObservation)
    );
    assert_eq!(
        registry.active_environment_id(),
        Some(u64::from(MID_C_CITY))
    );
    assert_eq!(registry.active_city_scope_profile(), Some(mid_c_4k));
    assert_eq!(side_bits(), 4096.0_f32.to_bits());
    assert!(registry.is_city_scope_custom());
    assert_eq!(
        registry.instance_environment_match(SHARED_ALIAS),
        InstanceEnvironmentMatch::None
    );

    // Returning to Mid C's own state keeps its 4 km scope and scalars.
    publish_city_environment(&registry, MID_C_CITY);
    assert_eq!(registry.adopt_state_environment(MID_C_CITY), None);
    assert_eq!(registry.city_scope(), Some(MID_C_CITY));
    assert_eq!(registry.active_city_scope_profile(), Some(mid_c_4k));
    assert_eq!(side_bits(), 4096.0_f32.to_bits());
    assert!(registry.is_city_custom_active());
    assert_eq!(alternate(), 0);
}

/// No city is active yet (Resume UI, before any profile is selected): an existing saved
/// profile-side shared-alias site-0 state previews the matching profile's scalars and alternate
/// environment for that read only — the city scope stays empty and the next city `InitGame`
/// switches to the city's own profile. A published different-size scope is never clobbered.
#[test]
fn a_saved_shared_alias_site_state_previews_its_side_when_no_city_is_active() {
    use std::sync::atomic::Ordering;

    const SHARED_ALIAS: u32 = REGION_ENVIRONMENT;
    const SUPERFLAT_CITY: u32 = 0x534D_0000;
    const MID_C_CITY: u32 = 0x534D_0003;
    let (registry, superflat_8k, mid_c_4k) = shared_alias_registry();
    let alternate = || {
        registry
            .active_scalars()
            .alternate_environment_id
            .load(Ordering::Acquire)
    };
    let side_bits = || {
        registry
            .active_scalars()
            .side_meters_f32_bits
            .load(Ordering::Acquire)
    };
    assert_eq!(registry.active_environment_id(), None);
    assert_eq!(registry.city_scope(), None);

    let layout = registry.prepare_shared_alias_site_state(
        SHARED_ALIAS,
        Some(512),
        AliasStateSource::ActiveRegionState,
    );
    assert_eq!(layout, SharedAliasSiteLayout::ProvisionedProfile);
    assert_eq!(layout.as_str(), "profile-provisioned");
    assert_eq!(
        registry.city_scope(),
        None,
        "the preview never publishes a city scope"
    );
    assert_eq!(
        registry.active_environment_id(),
        Some(u64::from(SUPERFLAT_CITY))
    );
    assert_eq!(registry.active_profile(), Some(superflat_8k));
    assert_eq!(side_bits(), 8192.0_f32.to_bits());
    assert_eq!(alternate(), u64::from(SHARED_ALIAS));
    publish_city_environment(&registry, SHARED_ALIAS);
    assert!(registry.is_city_custom_active());

    // The city's own 4 km state initializes next: the preview profile is replaced and the
    // temporary alternate is cleared.
    publish_city_environment(&registry, MID_C_CITY);
    assert_eq!(registry.adopt_state_environment(MID_C_CITY), Some(mid_c_4k));
    assert_eq!(registry.city_scope(), Some(MID_C_CITY));
    assert_eq!(registry.active_city_scope_profile(), Some(mid_c_4k));
    assert_eq!(side_bits(), 4096.0_f32.to_bits());
    assert_eq!(alternate(), 0);

    // A published 4 km scope without an active profile must not be clobbered by a 512 preview.
    let guarded = shared_alias_registry().0;
    guarded.set_city_scope(Some(MID_C_CITY), CityScopeSource::LoadDispatch);
    let layout = guarded.prepare_shared_alias_site_state(
        SHARED_ALIAS,
        Some(512),
        AliasStateSource::ActiveRegionState,
    );
    assert_eq!(layout, SharedAliasSiteLayout::Retail);
    assert_eq!(guarded.active_environment_id(), None);
    assert_eq!(guarded.city_scope(), Some(MID_C_CITY));
    assert_eq!(
        guarded
            .active_scalars()
            .alternate_environment_id
            .load(Ordering::Acquire),
        0
    );
}

/// A freshly created custom region's site-0 state is the package's retail `128 x 128` bootstrap.
/// The region instance must stay retail so its per-map count check matches the serialized maps;
/// the following city instance (whose own state carries the profile environment and `eco_side`
/// maps) then opens the profile and publishes the owning scope.
#[test]
fn a_fresh_region_bootstrap_stays_retail_until_the_city_state_opens_the_profile() {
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

    // Template activation may already have armed the profile before the state read; the fresh
    // bootstrap must clear both the profile selection and any stale custom scope.
    registry
        .activate_environment(u64::from(CITY_ENVIRONMENT))
        .expect("the declared profile was armed");
    registry.set_city_scope(Some(CITY_ENVIRONMENT), CityScopeSource::TemplateDeclaration);

    publish_city_environment(&registry, REGION_ENVIRONMENT);
    assert_eq!(
        registry.adopt_state_environment_with_layout(
            REGION_ENVIRONMENT,
            StateEnvironmentLayout::AliasBootstrap,
        ),
        None,
        "the fresh region bootstrap leaves the region instance retail"
    );
    assert!(!registry.is_custom_active());
    assert!(!registry.is_city_custom_active());
    assert_eq!(registry.active_environment_id(), None);
    assert_eq!(registry.city_scope(), None);
    assert!(
        registry
            .state_environment_owner(REGION_ENVIRONMENT)
            .is_some(),
        "the registered profile and its alias stay available for the city read"
    );

    // The city state carries the profile environment and 512x512 maps; it opens the profile and
    // publishes the owning profile's scope.
    publish_city_environment(&registry, CITY_ENVIRONMENT);
    assert_eq!(
        registry.adopt_state_environment_with_layout(
            CITY_ENVIRONMENT,
            StateEnvironmentLayout::Profile,
        ),
        Some(profile)
    );
    assert!(registry.is_city_custom_active());
    assert_eq!(registry.city_scope(), Some(CITY_ENVIRONMENT));
    assert_eq!(
        registry.city_scope_source(),
        Some(CityScopeSource::InstanceGate)
    );
    assert!(registry.is_city_scope_custom());

    // The alias hint can only narrow an alias; the profile's own environment always opens.
    assert_eq!(
        registry.adopt_state_environment_with_layout(
            CITY_ENVIRONMENT,
            StateEnvironmentLayout::AliasBootstrap,
        ),
        None,
        "an already active profile is an idempotent confirmation"
    );
    assert!(registry.is_city_custom_active());
}

/// A saved custom region's site-0 state carries the profile's `eco_side` maps and keeps opening the
/// custom gate under the provisioned alias, exactly as before the fresh-bootstrap split.
#[test]
fn a_saved_region_state_keeps_opening_the_custom_alias_gate() {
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

    publish_city_environment(&registry, REGION_ENVIRONMENT);
    assert_eq!(
        registry.adopt_state_environment_with_layout(
            REGION_ENVIRONMENT,
            StateEnvironmentLayout::Profile,
        ),
        Some(profile)
    );
    assert!(registry.is_city_custom_active());
    assert_eq!(registry.city_scope(), Some(CITY_ENVIRONMENT));
}

/// Unknown and vanilla state environments must not arm anything: the previous city's profile may
/// stay selected, but the gate still replays retail and the vanilla city keeps the retail lanes.
#[test]
fn unprovisioned_and_vanilla_state_environments_keep_the_retail_path() {
    const VANILLA_ENVIRONMENT: u32 = 0x1234_5678;
    const FOREIGN_ENVIRONMENT: u32 = 0xDEAD_BEEF;

    let registry = RegionEnvironmentRegistry::new();
    let profile = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).expect("profile is valid");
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

    // A previous custom city is selected.
    registry
        .activate_environment(u64::from(CITY_ENVIRONMENT))
        .expect("the previous custom city is active");
    publish_city_environment(&registry, CITY_ENVIRONMENT);
    assert!(registry.adopt_state_environment(CITY_ENVIRONMENT).is_none());
    assert!(registry.is_city_custom_active());

    // The pre-init header value is never evidence of a city.
    assert_eq!(registry.adopt_state_environment(0), None);

    // A foreign id is not provisioned: the state header cannot open the gate.
    publish_city_environment(&registry, FOREIGN_ENVIRONMENT);
    assert_eq!(registry.adopt_state_environment(FOREIGN_ENVIRONMENT), None);
    assert!(
        !registry.is_city_custom_active(),
        "an unprovisioned environment must replay retail"
    );
    assert!(
        registry.active_city_profile().is_none(),
        "the custom-only lanes keep the retail path for a foreign city"
    );

    // A declared vanilla profile is provisioned but never arms the custom dimensions.
    publish_city_environment(&registry, VANILLA_ENVIRONMENT);
    assert_eq!(registry.adopt_state_environment(VANILLA_ENVIRONMENT), None);
    assert!(!registry.is_city_custom_active());
    assert!(
        registry.active_city_profile().is_none(),
        "a vanilla state still keeps the custom-only lanes on the retail path"
    );
}
