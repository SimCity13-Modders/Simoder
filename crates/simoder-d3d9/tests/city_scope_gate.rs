//! City-scoped custom-transform gate regression tests.
//!
//! A region profile armed at startup (`activateRegionEnvironment`) only says a mod registered
//! dimensions; it does **not** say that the city the process is about to load is that profile's
//! city. Every custom resource/shader/data-lane transform therefore consults
//! [`RegionEnvironmentRegistry::active_city_scope_profile`], which the load-time city decision
//! publishes from the city's saved environment or from its declared region template. These tests
//! pin the retail default, the per-city enable, and the no-carryover switch behaviour.

use std::sync::atomic::Ordering;

use simoder_core::Digest;
use simoder_d3d9::region_engine::activation::{
    CityScopeSource, adopt_load_dispatch_decision, decide_city_environment,
};
use simoder_d3d9::region_engine::{
    CityDimensionProfile, EnvironmentAdoption, RegionEnvironmentRegistry, adopt_city_environment,
    clear_city_scope,
};
use simoder_d3d9::resource_bridge::build_in_memory_dbpf_bytes_for_profile;
use simoder_mods::{ActiveRawResource, RawResourceOperation};

/// Environment of the measured custom city (`0xE11F2425`).
const CITY_A_ENVIRONMENT: u32 = 0xE11F_2425;
/// Second custom city in the same region, with a different side.
const CITY_B_ENVIRONMENT: u32 = 0xE11F_2426;
/// Environment of a vanilla city nobody registered.
const VANILLA_ENVIRONMENT: u32 = 0x1234_5678;

/// A custom `2048 m` city (custom control-map density, so it is not the vanilla profile).
fn city_a() -> CityDimensionProfile {
    CityDimensionProfile::new(2048, 128, 256, 256, 2048).expect("custom 2048 m profile is valid")
}

/// A custom `4096 m` city in the same region.
fn city_b() -> CityDimensionProfile {
    CityDimensionProfile::new(4096, 256, 512, 512, 2048).expect("custom 4096 m profile is valid")
}

/// The measured custom `8 km` city profile (`REGION_VS30 retargeted side=8192`).
fn city_8k() -> CityDimensionProfile {
    CityDimensionProfile::new(8192, 512, 1024, 512, 2048).expect("custom 8192 m profile is valid")
}

/// One declared UTF-8 RenderScript whose control map the custom lane rescales.
fn lands_text_renderscript() -> ActiveRawResource {
    let bytes = b"renderTarget controlMap4 1024 1024 A8R8G8B8 10240\n".to_vec();
    ActiveRawResource {
        owner: "test.city-scope".into(),
        id: "0469A3F7:40212002:000000000469A3F7".into(),
        operation: RawResourceOperation::Replace,
        sha256: simoder_core::hex::encode(simoder_core::Sha256::digest(&bytes)),
        bytes,
    }
}

/// Read the mounted RenderScript payload back out of the in-memory DBPF overlay.
fn mounted_renderscript(overlay: &[u8]) -> String {
    let package = dbpf::MemoryPackage::parse(overlay).expect("overlay parses");
    let entry = package
        .entries()
        .iter()
        .find(|entry| entry.id.type_id == 0x0469_A3F7)
        .expect("declared RenderScript is mounted");
    String::from_utf8(package.read_raw(entry).unwrap().to_vec()).expect("RenderScript is UTF-8")
}

/// Publish the city environment the `cEcoGame::InitGame` instance gate observes.
fn publish_city_environment(registry: &RegionEnvironmentRegistry, environment: u32) {
    registry
        .active_scalars()
        .city_environment
        .store(environment, Ordering::Release);
    registry
        .active_scalars()
        .city_environment_known
        .store(true, Ordering::Release);
}

/// One declared RenderScript resource, as the surface lane receives it.
fn lands_renderscript() -> ActiveRawResource {
    let bytes = b"renderTarget controlMap4 1024 1024 A8R8G8B8 10240\n".to_vec();
    ActiveRawResource {
        owner: "test.city-scope".into(),
        id: "0469A3F7:40212005:0000000000000000".into(),
        operation: RawResourceOperation::Replace,
        sha256: simoder_core::hex::encode(simoder_core::Sha256::digest(&bytes)),
        bytes,
    }
}

/// The regression: a profile armed at startup, before any city identity is known, must leave every
/// custom transform on the retail path.
#[test]
fn region_engine_armed_profile_without_a_city_stays_retail() {
    let registry = RegionEnvironmentRegistry::new();
    registry
        .register_profile("mod.superflat", u64::from(CITY_A_ENVIRONMENT), city_a())
        .unwrap();
    // Exactly what the mod's startup `activateRegionEnvironment` call does.
    registry
        .activate_environment(u64::from(CITY_A_ENVIRONMENT))
        .expect("registered environment activates");

    assert!(registry.is_custom_active(), "profile level is armed");
    assert_eq!(
        registry.city_scope(),
        None,
        "no city identity is known yet, so no city scope may be open"
    );
    assert!(!registry.is_city_scope_custom());
    assert_eq!(
        registry.active_city_scope_profile(),
        None,
        "every custom seam forwards retail bytes while the city is unknown"
    );

    // The data lane is built from the same accessor, so the mount is retail byte-identical.
    let resources = [lands_renderscript()];
    let overlay = build_in_memory_dbpf_bytes_for_profile(
        &resources,
        registry.active_city_scope_profile().as_ref(),
    )
    .expect("retail build succeeds");
    let package = dbpf::MemoryPackage::parse(&overlay).expect("overlay parses");
    let entry = package
        .entries()
        .iter()
        .find(|entry| entry.id.type_id == 0x0469_A3F7)
        .expect("declared resource is mounted");
    assert_eq!(
        package.read_raw(entry).unwrap().to_vec(),
        b"renderTarget controlMap4 1024 1024 A8R8G8B8 10240\n".to_vec(),
        "vanilla city mount keeps the retail RenderScript bytes"
    );
}

/// The load-time decision opens the custom path only for the city it names.
#[test]
fn region_engine_city_scope_opens_for_the_matching_city_only() {
    let registry = RegionEnvironmentRegistry::new();
    registry
        .register_profile("mod.superflat", u64::from(CITY_A_ENVIRONMENT), city_a())
        .unwrap();
    registry
        .activate_environment(u64::from(CITY_A_ENVIRONMENT))
        .unwrap();

    // The city's saved state (or declared template) names the custom environment.
    let adoption = adopt_city_environment(&registry, u64::from(CITY_A_ENVIRONMENT));
    assert!(adoption.is_custom());
    assert_eq!(registry.city_scope(), Some(CITY_A_ENVIRONMENT));
    assert_eq!(
        registry.active_city_scope_profile(),
        Some(city_a()),
        "custom shaders/resources are armed for the custom city"
    );

    // Entering a vanilla (unregistered) city clears both levels.
    let adoption = adopt_city_environment(&registry, u64::from(VANILLA_ENVIRONMENT));
    assert_eq!(
        adoption,
        simoder_d3d9::region_engine::EnvironmentAdoption::VanillaUnregistered
    );
    assert_eq!(registry.city_scope(), Some(VANILLA_ENVIRONMENT));
    assert!(!registry.is_city_scope_custom());
    assert_eq!(
        registry.active_city_scope_profile(),
        None,
        "a vanilla city always takes the retail path"
    );
}

/// Switching between two differently sized custom cities and back must re-apply each profile with
/// no carryover from the previous city (per-city requirement).
#[test]
fn region_engine_city_scope_switches_profiles_without_carryover() {
    let registry = RegionEnvironmentRegistry::new();
    registry
        .register_profile("mod.region", u64::from(CITY_A_ENVIRONMENT), city_a())
        .unwrap();
    registry
        .register_profile("mod.region", u64::from(CITY_B_ENVIRONMENT), city_b())
        .unwrap();
    registry
        .activate_environment(u64::from(CITY_A_ENVIRONMENT))
        .unwrap();

    adopt_city_environment(&registry, u64::from(CITY_A_ENVIRONMENT));
    assert_eq!(
        registry
            .active_city_scope_profile()
            .map(|p| p.side_meters()),
        Some(2048)
    );

    // Same region, bigger city: the new city's profile is re-applied, not the previous one.
    adopt_city_environment(&registry, u64::from(CITY_B_ENVIRONMENT));
    assert_eq!(registry.city_scope(), Some(CITY_B_ENVIRONMENT));
    assert_eq!(
        registry
            .active_city_scope_profile()
            .map(|p| p.side_meters()),
        Some(4096)
    );

    // Return to the first city: its own dimensions come back.
    adopt_city_environment(&registry, u64::from(CITY_A_ENVIRONMENT));
    assert_eq!(
        registry
            .active_city_scope_profile()
            .map(|p| p.side_meters()),
        Some(2048)
    );

    // Return to the menu: no city is being loaded, so every transform AND every ungated
    // `cGraphicsGame::StartGame` scalar (`physics_face`, `half_extent`, `side_meters`,
    // `flattening_slot_730`) returns to retail `2048 m` while the profile stays registered.
    clear_city_scope(
        &registry,
        "no-active-city",
        CityScopeSource::CityObservation,
    );
    assert_eq!(registry.city_scope(), None);
    assert_eq!(registry.active_city_scope_profile(), None);
    assert_eq!(registry.active_profile(), None);
    assert!(!registry.is_custom_active());
    assert_eq!(
        registry
            .active_scalars()
            .physics_face
            .load(Ordering::Acquire),
        256
    );
    assert_eq!(
        registry
            .active_scalars()
            .side_meters_f32_bits
            .load(Ordering::Acquire),
        2048.0f32.to_bits()
    );
    assert!(
        registry
            .get_profile(u64::from(CITY_A_ENVIRONMENT))
            .is_some()
    );
    assert!(
        registry
            .get_profile(u64::from(CITY_B_ENVIRONMENT))
            .is_some()
    );
}

/// The published `cEcoGame` gate and the load-time scope agree once the city initialized, and the
/// scope alone never opens the gate for a city whose environment is foreign.
#[test]
fn region_engine_city_scope_and_published_environment_agree() {
    let registry = RegionEnvironmentRegistry::new();
    registry
        .register_profile("mod.superflat", u64::from(CITY_A_ENVIRONMENT), city_a())
        .unwrap();
    registry
        .activate_environment(u64::from(CITY_A_ENVIRONMENT))
        .unwrap();

    adopt_city_environment(&registry, u64::from(CITY_A_ENVIRONMENT));
    assert!(
        !registry.is_city_custom_active(),
        "InitGame has not published yet"
    );

    publish_city_environment(&registry, CITY_A_ENVIRONMENT);
    assert!(registry.is_city_custom_active());
    assert_eq!(registry.active_city_scope_profile(), Some(city_a()));

    // A foreign published environment closes the draw-time gate again.
    publish_city_environment(&registry, VANILLA_ENVIRONMENT);
    assert!(!registry.is_city_custom_active());
    // The load-time scope (still the custom city's until the loader reports the next city) is a
    // separate level; the draw-time predicate remains the fail-closed one for per-frame paths.
    assert!(registry.is_city_scope_custom());
}

/// The load dispatch resolves the target city **before** the engine creates any of its shaders,
/// render targets or mounted resources, so the first creation already sees the custom profile.
#[test]
fn region_engine_load_dispatch_publishes_the_scope_before_first_creation() {
    let registry = RegionEnvironmentRegistry::new();
    registry
        .register_profile("mod.superflat", u64::from(CITY_A_ENVIRONMENT), city_8k())
        .unwrap();
    registry
        .activate_environment(u64::from(CITY_A_ENVIRONMENT))
        .unwrap();

    // (1) Pre-creation: the engine has not been told which city it is entering, so a
    // shader-creation selector forwards retail bytes.
    assert_eq!(registry.active_city_scope_profile(), None);

    // (2) The native host resolved the target city's saved environment before `loadGame`.
    let adoption = adopt_load_dispatch_decision(
        &registry,
        decide_city_environment(Some(CITY_A_ENVIRONMENT), None),
    );
    assert!(adoption.is_some_and(|adoption| adoption.is_custom()));

    // (3) The very first creation already sees the custom side; no UI tick is needed first.
    assert_eq!(registry.city_scope(), Some(CITY_A_ENVIRONMENT));
    assert_eq!(
        registry
            .active_city_scope_profile()
            .map(|profile| profile.side_meters()),
        Some(8192),
        "the first-frame selector must not report `side=8192` only after a later observation"
    );

    // The in-memory data lane reads the same accessor, so its first mount is the custom one.
    let resources = [lands_text_renderscript()];
    let overlay = build_in_memory_dbpf_bytes_for_profile(
        &resources,
        registry.active_city_scope_profile().as_ref(),
    )
    .expect("custom build succeeds");
    let mounted = mounted_renderscript(&overlay);
    assert!(
        mounted.contains("controlMap4 ") && !mounted.contains("controlMap4 1024 1024"),
        "the first custom mount rescales the retail RenderScript: {mounted}"
    );
    assert!(
        mounted.contains("R32F"),
        "the first custom mount uses the custom control-map format: {mounted}"
    );
}

/// A fresh custom city with no saved state is still resolved at dispatch time from its declared
/// region template.
#[test]
fn region_engine_load_dispatch_uses_the_declared_template_for_a_fresh_city() {
    let registry = RegionEnvironmentRegistry::new();
    registry
        .register_profile("mod.superflat", u64::from(CITY_A_ENVIRONMENT), city_8k())
        .unwrap();

    let adoption = adopt_load_dispatch_decision(
        &registry,
        decide_city_environment(None, Some(CITY_A_ENVIRONMENT)),
    );
    assert!(adoption.is_some_and(|adoption| adoption.is_custom()));
    assert_eq!(
        registry
            .active_city_scope_profile()
            .map(|profile| profile.side_meters()),
        Some(8192)
    );
}

/// Repeated publication is idempotent, and a vanilla load dispatched after a custom one never
/// inherits the custom constants.
#[test]
fn region_engine_load_dispatch_is_idempotent_and_vanilla_is_retail() {
    let registry = RegionEnvironmentRegistry::new();
    registry
        .register_profile("mod.superflat", u64::from(CITY_A_ENVIRONMENT), city_8k())
        .unwrap();
    registry
        .activate_environment(u64::from(CITY_A_ENVIRONMENT))
        .unwrap();

    let first = adopt_load_dispatch_decision(
        &registry,
        decide_city_environment(Some(CITY_A_ENVIRONMENT), None),
    );
    assert!(first.is_some_and(|adoption| adoption.is_custom()));
    let published = registry.active_city_scope_profile();

    // A duplicate dispatch for the same city publishes the same scope: no churn.
    let second = adopt_load_dispatch_decision(
        &registry,
        decide_city_environment(Some(CITY_A_ENVIRONMENT), None),
    );
    assert!(second.is_some());
    assert_eq!(registry.active_city_scope_profile(), published);

    // A vanilla city's saved environment is unregistered, so the dispatch clears the custom scope.
    let vanilla = adopt_load_dispatch_decision(
        &registry,
        decide_city_environment(Some(VANILLA_ENVIRONMENT), None),
    );
    assert_eq!(vanilla, Some(EnvironmentAdoption::VanillaUnregistered));
    assert_eq!(registry.active_city_scope_profile(), None);

    // The vanilla mount is byte-identical to retail: no custom constant leaked into it.
    let resources = [lands_text_renderscript()];
    let overlay = build_in_memory_dbpf_bytes_for_profile(
        &resources,
        registry.active_city_scope_profile().as_ref(),
    )
    .expect("retail build succeeds");
    let mounted = mounted_renderscript(&overlay);
    assert!(
        mounted.contains("controlMap4 1024 1024 A8R8G8B8 10240"),
        "a vanilla city after a custom one still mounts retail RenderScript bytes: {mounted}"
    );
    assert!(
        !mounted.contains("2048 2048 R32F"),
        "custom constants never leak into a vanilla city"
    );
}

/// If the identity cannot be resolved before creation, the load stays retail (never a leak) and the
/// pending decision is logged for the UI fallback to re-adopt later.
#[test]
fn region_engine_load_dispatch_without_identity_clears_the_previous_city() {
    let registry = RegionEnvironmentRegistry::new();
    registry
        .register_profile("mod.superflat", u64::from(CITY_A_ENVIRONMENT), city_8k())
        .unwrap();
    registry
        .activate_environment(u64::from(CITY_A_ENVIRONMENT))
        .unwrap();
    adopt_load_dispatch_decision(
        &registry,
        decide_city_environment(Some(CITY_A_ENVIRONMENT), None),
    );
    assert!(registry.is_city_scope_custom());

    // Nothing readable: fail-safe to retail instead of carrying the previous city's dimensions.
    assert_eq!(
        adopt_load_dispatch_decision(&registry, decide_city_environment(None, None)),
        None
    );
    assert_eq!(registry.city_scope(), None);
    assert_eq!(registry.active_city_scope_profile(), None);

    // Conflicting sources fail closed the same way.
    adopt_load_dispatch_decision(
        &registry,
        decide_city_environment(Some(CITY_A_ENVIRONMENT), None),
    );
    assert_eq!(
        adopt_load_dispatch_decision(
            &registry,
            decide_city_environment(Some(VANILLA_ENVIRONMENT), Some(CITY_A_ENVIRONMENT)),
        ),
        None
    );
    assert_eq!(registry.active_city_scope_profile(), None);
}
