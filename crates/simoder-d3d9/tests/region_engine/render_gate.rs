#![forbid(unsafe_code)]

//! Render-gate and shared-alias state transitions, stamp-width scaling and retail replay.

use super::*;

/// A declared-region alias provisioned by more than one profile (the shared Schema-4 donor
/// site-0 group `0x6BEC5DFF`) is ambiguous: it must never resolve to another region's profile or
/// clobber the active city's scope, side, UV upload or chunk space.
#[test]
fn shared_region_alias_never_adopts_or_clobbers_the_active_city() {
    use std::sync::atomic::Ordering;

    const SHARED_ALIAS: u32 = REGION_ENVIRONMENT;
    const SUPERFLAT_CITY: u32 = 0x534D_0000;
    const MID_C_CITY: u32 = 0x534D_0003;

    let registry = RegionEnvironmentRegistry::new();
    let superflat_8k = resolved(
        CityDimensionProfile::new(8192, 512, 1024, 512, 2048).expect("8 km profile is valid"),
    );
    let mid_c_4k = resolved(
        CityDimensionProfile::new(4096, 256, 512, 512, 2048).expect("4 km profile is valid"),
    );
    registry
        .register_profile("mod.superflat", u64::from(SUPERFLAT_CITY), superflat_8k)
        .expect("8 km profile registers");
    registry
        .provision_environment_alias(
            "mod.superflat",
            u64::from(SUPERFLAT_CITY),
            u64::from(SHARED_ALIAS),
        )
        .expect("shared alias provisions for the 8 km region");
    registry
        .register_profile("mod.mixedsizes", u64::from(MID_C_CITY), mid_c_4k)
        .expect("4 km profile registers");
    registry
        .provision_environment_alias(
            "mod.mixedsizes",
            u64::from(MID_C_CITY),
            u64::from(SHARED_ALIAS),
        )
        .expect("shared alias provisions for the 4 km region");

    assert_eq!(
        registry.state_environment_alias_profile_count(SHARED_ALIAS),
        2,
        "both profiles claim the donor alias"
    );
    assert!(registry.state_environment_is_shared_alias(SHARED_ALIAS));
    assert_eq!(
        registry.state_environment_owner(SHARED_ALIAS),
        None,
        "a shared alias resolves to no single profile"
    );
    assert!(
        !registry.state_environment_is_custom(SHARED_ALIAS),
        "a shared alias is not a custom state environment owner"
    );

    // Mid C (4 km) is the active city.
    publish_city_environment(&registry, MID_C_CITY);
    assert_eq!(registry.adopt_state_environment(MID_C_CITY), Some(mid_c_4k));
    assert_eq!(registry.city_scope(), Some(MID_C_CITY));
    assert_eq!(registry.active_city_scope_profile(), Some(mid_c_4k));
    assert_eq!(
        registry
            .active_scalars()
            .alternate_environment_id
            .load(Ordering::Acquire),
        0,
        "the shared alias must not be published to the instance gate"
    );
    assert_eq!(
        registry.instance_environment_match(SHARED_ALIAS),
        InstanceEnvironmentMatch::None,
        "a shared alias cannot open the active city's custom dimensions"
    );

    // Entering Region View loads the site-0 state under the shared alias. The adopter and the
    // instance gate must leave Mid C's scope, profile and scalars untouched and replay retail for
    // the region state.
    publish_city_environment(&registry, SHARED_ALIAS);
    assert!(!registry.is_city_custom_active());
    assert_eq!(
        registry.adopt_state_environment(SHARED_ALIAS),
        None,
        "the shared alias is never adopted"
    );
    assert_eq!(
        registry.adopt_state_environment_with_layout(
            SHARED_ALIAS,
            StateEnvironmentLayout::AliasBootstrap,
        ),
        None,
        "the bootstrap hint cannot clear the active city either"
    );
    assert_eq!(
        registry.city_scope(),
        Some(MID_C_CITY),
        "the active city scope survives the site-0 state read"
    );
    assert_eq!(
        registry.active_environment_id(),
        Some(u64::from(MID_C_CITY)),
        "the active profile survives the site-0 state read"
    );
    assert_eq!(
        registry.active_city_scope_profile(),
        Some(mid_c_4k),
        "the active 4 km profile and side survive the site-0 state read"
    );
    assert_eq!(
        registry
            .active_scalars()
            .side_meters_f32_bits
            .load(Ordering::Acquire),
        4096.0_f32.to_bits(),
        "the process-wide city side stays at Mid C's 4096 m"
    );

    // Returning to Mid C restores its own custom instance gate.
    publish_city_environment(&registry, MID_C_CITY);
    assert_eq!(registry.adopt_state_environment(MID_C_CITY), None);
    assert!(registry.is_city_custom_active());
    assert_eq!(registry.active_city_scope_profile(), Some(mid_c_4k));
}

/// The render/stamp gate opens for an active custom profile whose declared-region alias is shared
/// and for a fresh `128`-side region state, while the state-read gate stays fail-closed for that
/// same shared alias.
#[test]
fn render_gate_opens_for_the_active_profile_shared_alias_with_a_fresh_128_side_state() {
    use std::sync::atomic::Ordering;

    const SHARED_ALIAS: u32 = REGION_ENVIRONMENT;
    const MID_C_CITY: u32 = 0x534D_0003;
    let (registry, _, mid_c_4k) = shared_alias_registry();
    let scalars = registry.active_scalars();
    let alternate = || scalars.alternate_environment_id.load(Ordering::Acquire);
    let render_alias = || scalars.render_alias_environment.load(Ordering::Acquire);

    assert!(adopt_city_environment(&registry, u64::from(MID_C_CITY)).is_custom());
    assert_eq!(registry.city_scope(), Some(MID_C_CITY));
    assert_eq!(
        alternate(),
        0,
        "the shared alias must never be published as the unique alternate environment"
    );
    assert_eq!(
        render_alias(),
        u64::from(SHARED_ALIAS) as u32,
        "the render gate owns a dedicated shared-alias scalar"
    );
    assert_eq!(registry.active_city_scope_profile(), Some(mid_c_4k));

    // A fresh shared-alias region state is the retail 128-side bootstrap: the site-state
    // preparation must keep returning Retail and must not re-arm the alternate environment.
    let layout = registry.prepare_shared_alias_site_state(
        SHARED_ALIAS,
        Some(128),
        AliasStateSource::ActiveRegionState,
    );
    assert_eq!(layout, SharedAliasSiteLayout::Retail);
    assert_eq!(layout.as_str(), "retail");
    assert_eq!(
        alternate(),
        0,
        "saved_side=128 must not arm the state-read alternate environment"
    );
    assert_eq!(render_alias(), SHARED_ALIAS);

    // Entering Region View initializes the region `cEcoGame` under the shared alias.
    publish_city_environment(&registry, SHARED_ALIAS);
    assert!(
        !registry.is_city_custom_active(),
        "the state/tile-read gate must still reject the shared 128-side alias (#161)"
    );
    assert_eq!(
        registry.instance_environment_match(SHARED_ALIAS),
        InstanceEnvironmentMatch::None
    );
    assert!(
        render_gate_open(&registry),
        "the render/stamp gate must open for the active profile's shared declared-region alias"
    );
    assert_eq!(
        render_gate_match(&registry, SHARED_ALIAS),
        InstanceEnvironmentMatch::Alias
    );
    assert_eq!(
        registry.city_scope(),
        Some(MID_C_CITY),
        "the render gate never publishes a city scope"
    );
    assert_eq!(
        registry.active_environment_id(),
        Some(u64::from(MID_C_CITY))
    );
    assert_eq!(registry.active_city_scope_profile(), Some(mid_c_4k));

    // Returning to the city opens the state-read gate again.
    publish_city_environment(&registry, MID_C_CITY);
    assert!(registry.is_city_custom_active());
    assert!(render_gate_open(&registry));
    assert_eq!(registry.adopt_state_environment(MID_C_CITY), None);
    assert_eq!(render_alias(), SHARED_ALIAS);

    // Switching away from the provisioned custom profile clears the dedicated scalar; clearing
    // the selection clears it as well.
    registry.clear_active_environment();
    assert_eq!(
        render_alias(),
        0,
        "clearing the active profile clears the render alias scalar"
    );
    assert!(!render_gate_open(&registry));
    assert!(adopt_city_environment(&registry, u64::from(MID_C_CITY)).is_custom());
    assert_eq!(render_alias(), SHARED_ALIAS);
    let other = resolved(CityDimensionProfile::new(4096, 256, 512, 512, 2048).unwrap());
    registry
        .register_profile("mod.other", 0x534D_9999, other)
        .unwrap();
    assert!(registry.activate_environment(0x534D_9999).is_some());
    assert_eq!(
        render_alias(),
        0,
        "switching to a profile without a declared-region alias clears the scalar"
    );
    assert!(!render_gate_open(&registry));
}

/// The render/stamp gate replays retail when no custom profile is active, when the environment is
/// unregistered or not provisioned for the active profile, and when the alias differs from the
/// active profile's declared-region alias. The unique alias case keeps its existing alias match.
#[test]
fn render_gate_replays_retail_without_an_active_custom_profile_or_provisioned_alias() {
    use std::sync::atomic::Ordering;

    const SHARED_ALIAS: u32 = REGION_ENVIRONMENT;
    const MID_C_CITY: u32 = 0x534D_0003;
    const SUPERFLAT_CITY: u32 = 0x534D_0000;
    let (registry, _, mid_c_4k) = shared_alias_registry();
    let scalars = registry.active_scalars();

    // No custom profile selected: the shared alias never opens the render gate.
    publish_city_environment(&registry, SHARED_ALIAS);
    assert!(!render_gate_open(&registry));
    assert!(!registry.is_city_custom_active());

    // Active custom profile, but the published environment is unregistered/foreign.
    assert!(adopt_city_environment(&registry, u64::from(MID_C_CITY)).is_custom());
    publish_city_environment(&registry, 0xDEAD_BEEF);
    assert!(!render_gate_open(&registry));
    assert_eq!(
        render_gate_match(&registry, 0xDEAD_BEEF),
        InstanceEnvironmentMatch::None
    );

    // Active custom profile provisioned for the shared alias accepts exactly that alias plus its
    // own city environment; an unregistered id still fails closed.
    publish_city_environment(&registry, SHARED_ALIAS);
    assert!(render_gate_open(&registry));
    publish_city_environment(&registry, MID_C_CITY);
    assert!(render_gate_open(&registry));
    publish_city_environment(&registry, 0xCAFE_BABE);
    assert!(!render_gate_open(&registry));

    // Switch to the other profile sharing the alias: its own alias is published, still shared.
    assert!(adopt_city_environment(&registry, u64::from(SUPERFLAT_CITY)).is_custom());
    assert_eq!(
        scalars.render_alias_environment.load(Ordering::Acquire),
        SHARED_ALIAS
    );
    publish_city_environment(&registry, SHARED_ALIAS);
    assert!(render_gate_open(&registry));
    assert!(!registry.is_city_custom_active());

    // A custom profile with no declared-region alias never opens the shared-alias render context.
    let unaliased = RegionEnvironmentRegistry::new();
    let profile = resolved(CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap());
    unaliased
        .register_profile("mod.no-alias", u64::from(SUPERFLAT_CITY), profile)
        .unwrap();
    assert!(
        unaliased
            .activate_environment(u64::from(SUPERFLAT_CITY))
            .is_some()
    );
    assert_eq!(
        unaliased
            .active_scalars()
            .render_alias_environment
            .load(Ordering::Acquire),
        0
    );
    publish_city_environment(&unaliased, SHARED_ALIAS);
    assert!(!render_gate_open(&unaliased));
    publish_city_environment(&unaliased, SUPERFLAT_CITY);
    assert!(render_gate_open(&unaliased));

    // A selected vanilla profile is never custom: neither gate opens.
    let vanilla = RegionEnvironmentRegistry::new();
    vanilla
        .register_profile("__base", 0x1234, CityDimensionProfile::vanilla())
        .unwrap();
    assert!(vanilla.activate_environment(0x1234).is_some());
    assert_eq!(
        vanilla
            .active_scalars()
            .render_alias_environment
            .load(Ordering::Acquire),
        0
    );
    publish_city_environment(&vanilla, 0x1234);
    assert!(!render_gate_open(&vanilla));

    // The emitted render gate decodes to the same shape for the live registry addresses and
    // replays retail when closed: 1024.0f half extent, 2048.0f align width and the retail
    // `divss xmm0, [esp+50h]` (`1 / (1 << mip)`) width normaliser.
    let gate = registry_gate(&unaliased);
    let custom_addr = 0x1020_3040u32;
    let mut width = Vec::new();
    emit_stamp_width_stub(&mut width, custom_addr, gate);
    let width_targets = render_gate_targets_for(&width, gate);
    let width_vanilla = width_targets[0];
    assert!(
        width_targets.iter().all(|&target| target == width_vanilla),
        "closed render gate sends every reject to the retail replay"
    );
    assert_eq!(
        &width[width_vanilla..width_vanilla + 2],
        &[0x58, 0x9D],
        "retail branch restores EAX/EFLAGS"
    );
    assert_eq!(
        &width[width_vanilla + 12..],
        &[0xF3, 0x0F, 0x5E, 0x44, 0x24, 0x50],
        "closed gate replays the retail 1/(1<<mip) width divide"
    );
    assert!(
        width[..width_vanilla]
            .windows(4)
            .any(|window| window == custom_addr.to_le_bytes()),
        "custom scalar load stays in the unreachable custom branch"
    );
    assert!(
        !width[width_vanilla..]
            .windows(4)
            .any(|window| window == custom_addr.to_le_bytes()),
        "retail branch never reads the custom scalar"
    );

    let mut half = Vec::new();
    emit_stamp_half_stub(&mut half, custom_addr, 0x00D0_37FC, gate);
    let half_targets = render_gate_targets_for(&half, gate);
    let half_vanilla = half_targets[0];
    assert_eq!(
        &half[half_vanilla + 12..],
        &[0xF3, 0x0F, 0x10, 0x3D, 0xFC, 0x37, 0xD0, 0x00],
        "closed gate replays the retail 1024.0f half-extent cell read"
    );

    let mut align = Vec::new();
    emit_stamp_align_stub(&mut align, custom_addr, 0x00D2_3738, gate);
    let align_targets = render_gate_targets_for(&align, gate);
    let align_vanilla = align_targets[0];
    assert_eq!(
        &align[align_vanilla + 12..],
        &[0xD9, 0x05, 0x38, 0x37, 0xD2, 0x00],
        "closed gate replays the retail 2048.0f ortho-align cell read"
    );
    assert!(
        mid_c_4k.half_extent_meters() == 2048.0,
        "sanity: Mid C is a 4 km profile"
    );
}

/// Decode the emitted StampTheMaps write-back stubs under the render gate and assert the extents
/// they load from the active profile's scalars: `StampHalf = side/2`,
/// `StampWidth = side/(2048 << mip)` and `StampAlign = side`.
#[test]
fn render_gate_stamp_stubs_load_side_half_and_scaled_width_from_the_profile_scalars() {
    use std::sync::atomic::Ordering;

    const SHARED_ALIAS: u32 = REGION_ENVIRONMENT;
    const SUPERFLAT_CITY: u32 = 0x534D_0000;
    const MID_C_CITY: u32 = 0x534D_0003;
    let (registry, superflat_8k, mid_c_4k) = shared_alias_registry();
    let scalars = registry.active_scalars();

    for (city, profile, side_meters) in [
        (SUPERFLAT_CITY, superflat_8k, 8192u32),
        (MID_C_CITY, mid_c_4k, 4096u32),
    ] {
        assert!(adopt_city_environment(&registry, u64::from(city)).is_custom());
        publish_city_environment(&registry, SHARED_ALIAS);
        assert!(render_gate_open(&registry), "{side_meters} m render gate");
        let gate = registry_gate(&registry);
        let half = scalars.half_extent_bits.load(Ordering::Acquire);
        let side = scalars.side_meters_f32_bits.load(Ordering::Acquire);
        let width = scalars.stamp_cull_width_bits.load(Ordering::Acquire);
        assert_eq!(
            f32::from_bits(half),
            profile.half_extent_meters(),
            "{side_meters} m StampHalf = side/2"
        );
        assert_eq!(
            f32::from_bits(side),
            side_meters as f32,
            "{side_meters} m StampAlign = side"
        );
        assert_eq!(
            f32::from_bits(width),
            side_meters as f32 / 2048.0,
            "{side_meters} m source width scalar = side/2048"
        );
        for mip in 0..4u32 {
            let stamp_width = f32::from_bits(width) / (1u32 << mip) as f32;
            assert_eq!(
                stamp_width,
                side_meters as f32 / ((2048u32 << mip) as f32),
                "{side_meters} m mip {mip} StampWidth = side/(2048<<mip)"
            );
        }

        let mut half_stub = Vec::new();
        emit_stamp_half_stub(
            &mut half_stub,
            (&raw const scalars.half_extent_bits) as usize as u32,
            0x00D0_37FC,
            gate,
        );
        let half_targets = render_gate_targets_for(&half_stub, gate);
        let half_variant = half_targets[0];
        assert_eq!(
            &half_stub[half_variant - 10..half_variant - 2],
            &[
                0xF3,
                0x0F,
                0x10,
                0x3D,
                ((&raw const scalars.half_extent_bits) as usize as u32).to_le_bytes()[0],
                ((&raw const scalars.half_extent_bits) as usize as u32).to_le_bytes()[1],
                ((&raw const scalars.half_extent_bits) as usize as u32).to_le_bytes()[2],
                ((&raw const scalars.half_extent_bits) as usize as u32).to_le_bytes()[3],
            ],
            "{side_meters} m StampHalf loads the half_extent scalar"
        );

        let mut width_stub = Vec::new();
        emit_stamp_width_stub(
            &mut width_stub,
            (&raw const scalars.stamp_cull_width_bits) as usize as u32,
            gate,
        );
        let width_targets = render_gate_targets_for(&width_stub, gate);
        let width_variant = width_targets[0];
        assert_eq!(
            &width_stub[width_variant - 10..width_variant - 2],
            &[
                0xF3,
                0x0F,
                0x10,
                0x05,
                ((&raw const scalars.stamp_cull_width_bits) as usize as u32).to_le_bytes()[0],
                ((&raw const scalars.stamp_cull_width_bits) as usize as u32).to_le_bytes()[1],
                ((&raw const scalars.stamp_cull_width_bits) as usize as u32).to_le_bytes()[2],
                ((&raw const scalars.stamp_cull_width_bits) as usize as u32).to_le_bytes()[3],
            ],
            "{side_meters} m StampWidth loads the stamp_cull_width scalar"
        );
        assert_eq!(
            &width_stub[width_targets[0] + 12..],
            &[0xF3, 0x0F, 0x5E, 0x44, 0x24, 0x50],
            "{side_meters} m StampWidth still executes the retail page-scale divide"
        );

        let mut align_stub = Vec::new();
        emit_stamp_align_stub(
            &mut align_stub,
            (&raw const scalars.side_meters_f32_bits) as usize as u32,
            0x00D2_3738,
            gate,
        );
        let align_targets = render_gate_targets_for(&align_stub, gate);
        let align_variant = align_targets[0];
        assert_eq!(
            &align_stub[align_variant - 8..align_variant - 2],
            &[
                0xD9,
                0x05,
                ((&raw const scalars.side_meters_f32_bits) as usize as u32).to_le_bytes()[0],
                ((&raw const scalars.side_meters_f32_bits) as usize as u32).to_le_bytes()[1],
                ((&raw const scalars.side_meters_f32_bits) as usize as u32).to_le_bytes()[2],
                ((&raw const scalars.side_meters_f32_bits) as usize as u32).to_le_bytes()[3],
            ],
            "{side_meters} m StampAlign loads the side_meters scalar"
        );
    }
}
