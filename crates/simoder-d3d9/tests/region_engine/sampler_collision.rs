#![forbid(unsafe_code)]

//! Original height sampler and collision terrain bounds seams.

use super::*;

/// The F0 original-height sampler seam matches the checked-in live-image slice: the authored RVA is
/// module-relative, the verified prefix is the retail `E8 rel32` call to the 256-column converter
/// `0x00BF2D60`, and the emitted stub's vanilla branch calls that exact retail converter — the
/// replayed retail instruction window.
///
/// The converter window proves the retail contract this seam replaces: it divides by the map half
/// extent cell `[0x0103E87C]` (`divss xmm0, ds:[0103E87Ch]`) and scales by the shared
/// `255.0f` maximum `[0x00D02BA4]` (`movss xmm3, ds:[00D02BA4h]`), and the sampler flattens the
/// `(row, column)` pair with the `shl ecx, 8` of [`RegionSeam::BuildMapBlockingF0Reader`].
#[test]
fn original_height_sampler_seam_matches_the_checked_in_live_image_slice() {
    let call = fixture_entry("originalheightsampler");
    let converter = fixture_entry("originalheightcoordinates");
    let maximum = fixture_entry("originalheightmaximum");

    let (rva, prefix) = RegionSeam::OriginalHeightSamplerCall.retail_spec();
    assert_eq!(
        rva,
        call.va - PROBE_IMAGE_BASE,
        "sampler call RVA must be module-relative"
    );
    assert_eq!(
        &call.bytes[..prefix.len()],
        prefix,
        "sampler call prefix drift"
    );
    assert_eq!(ORIGINAL_HEIGHT_SAMPLER_STOLEN_LEN, 5);
    assert_eq!(
        &prefix[..ORIGINAL_HEIGHT_SAMPLER_STOLEN_LEN],
        &call.bytes[..ORIGINAL_HEIGHT_SAMPLER_STOLEN_LEN],
        "the stolen window is the verified retail call"
    );
    let call_rel = i32::from_le_bytes(call.bytes[1..5].try_into().expect("call rel32"));
    let retail_converter_va = call.va + 5 + call_rel as u32;
    assert_eq!(
        retail_converter_va, converter.va,
        "the sampler call must target the retail 256-column converter"
    );
    assert_eq!(
        converter.va - PROBE_IMAGE_BASE,
        0x007F_2D60,
        "converter RVA drift"
    );

    // Retail converter prologue: `mov eax,[esp+4] ; movss xmm2,[eax] ; movss xmm3,[eax+4]`.
    assert_eq!(
        &converter.bytes[..13],
        &[
            0x8B, 0x44, 0x24, 0x04, 0xF3, 0x0F, 0x10, 0x10, 0xF3, 0x0F, 0x10, 0x58, 0x04
        ],
        "converter prologue drift"
    );
    // Offset 0x15: `divss xmm0, dword ptr ds:[0103E87Ch]` — the retail map half extent divisor.
    assert_eq!(
        &converter.bytes[0x15..0x19],
        &[0xF3, 0x0F, 0x5E, 0x05],
        "retail half-extent divisor instruction"
    );
    assert_eq!(
        u32::from_le_bytes(converter.bytes[0x19..0x1D].try_into().expect("divisor")),
        0x0103_E87C,
        "retail half-extent divisor cell"
    );
    // Offset 0x34: `movss xmm3, dword ptr ds:[00D02BA4h]` — the shared `255.0f` maximum.
    assert_eq!(
        &converter.bytes[0x34..0x38],
        &[0xF3, 0x0F, 0x10, 0x1D],
        "retail 255.0f maximum instruction"
    );
    assert_eq!(
        u32::from_le_bytes(converter.bytes[0x38..0x3C].try_into().expect("maximum")),
        0x00D0_2BA4,
        "retail 255.0f maximum cell"
    );
    assert_eq!(
        maximum.va - PROBE_IMAGE_BASE,
        0x0090_2BA4,
        "maximum cell RVA drift"
    );
    assert_eq!(
        f32::from_le_bytes(maximum.bytes[..4].try_into().expect("maximum value")),
        255.0,
        "the retail maximum is 255.0f"
    );

    // The emitted vanilla branch replays the retail call to this converter.
    let mut code = Vec::new();
    emit_original_height_sampler_stub(
        &mut code,
        0x2000_0000,
        retail_converter_va,
        0x1000_1234,
        GATE,
    );
    let vanilla = city_gate_targets(&code)[0];
    assert_eq!(&code[vanilla..vanilla + 2], &[0x58, 0x9D]);
    assert_eq!(
        &code[vanilla + 2..vanilla + 12],
        replay_log_call(GATE.city_reject_log)
    );
    assert_eq!(code[vanilla + 12], 0xE8);
    let target = 0x2000_0000u32
        .wrapping_add(vanilla as u32 + 12)
        .wrapping_add(5)
        .wrapping_add(i32::from_le_bytes([
            code[vanilla + 13],
            code[vanilla + 14],
            code[vanilla + 15],
            code[vanilla + 16],
        ]) as u32);
    assert_eq!(
        target, retail_converter_va,
        "the vanilla replay must call the retail converter"
    );
}

/// The profile mapping is byte-exact for the three custom city sides and for vanilla.
///
/// `4096 m` authors `512 × 512`, `8192 m` authors `1024 × 1024` and `32768 m` authors
/// `4096 × 4096` samples across `±side_meters / 2`; the published half extent and row shift are
/// asserted with their exact `f32` bit patterns, the centre/edge samples are exact integers, and a
/// vanilla profile reproduces the retail `255`-maximum sample for every probed coordinate.
#[test]
fn original_height_sampler_mapping_is_byte_exact_for_4096_8192_and_32768_m() {
    // (profile, half extent bits, f0_side, f0_shift)
    let cases = [
        (CityDimensionProfile::vanilla(), 0x4480_0000, 256u32, 8u8),
        (
            CityDimensionProfile::new(4096, 256, 512, 512, 2048).unwrap(),
            0x4500_0000,
            512,
            9,
        ),
        (
            CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap(),
            0x4580_0000,
            1024,
            10,
        ),
        (
            CityDimensionProfile::new(32_768, 512, 4096, 1024, 4096).unwrap(),
            0x4680_0000,
            4096,
            12,
        ),
    ];
    for (profile, half_bits, f0_side, f0_shift) in cases {
        assert_eq!(
            profile.half_extent_meters().to_bits(),
            half_bits,
            "{side} m half extent bits",
            side = profile.side_meters()
        );
        assert_eq!(profile.f0_side(), f0_side);
        assert_eq!(profile.f0_shift(), f0_shift);

        let half = profile.half_extent_meters();
        let max_index = (f0_side - 1) as i32;
        let index = |world: f32| original_height_sample_index(world, half, f0_side);
        // Centre: `uv = 0.5` -> `trunc((f0_side - 1) / 2 + 0.5)`.
        let centre = ((max_index as f32) * 0.5 + 0.5) as i32;
        assert_eq!(
            index(0.0),
            centre,
            "{side} m centre",
            side = profile.side_meters()
        );
        // Both play-area edges, and the saturation of points outside it.
        assert_eq!(
            index(-half),
            0,
            "{side} m west edge",
            side = profile.side_meters()
        );
        assert_eq!(
            index(half),
            max_index,
            "{side} m east edge",
            side = profile.side_meters()
        );
        assert_eq!(
            index(-half * 4.0),
            0,
            "{side} m far west saturates",
            side = profile.side_meters()
        );
        assert_eq!(
            index(half * 4.0),
            max_index,
            "{side} m far east saturates",
            side = profile.side_meters()
        );
        // NaN and infinities never produce a negative or oversized word index.
        assert_eq!(
            index(f32::NAN),
            0,
            "{side} m NaN",
            side = profile.side_meters()
        );
        assert_eq!(index(f32::NEG_INFINITY), 0);
        assert_eq!(index(f32::INFINITY), max_index);
        // Quarter-extent sample: `uv = 0.75`.
        let quarter = ((max_index as f32) * 0.75 + 0.5) as i32;
        assert_eq!(
            index(half * 0.5),
            quarter,
            "{side} m quarter extent",
            side = profile.side_meters()
        );
    }

    // Vanilla parity: the mapping with `f0_side = 256` must produce exactly the retail
    // `255.0f`-maximum sample `trunc(((w * (1/1024)) * 0.5 + 0.5) * 255 + 0.5)`.
    for world in [-1024.0f32, -777.5, -1.0, 0.0, 1.0, 299.25, 777.5, 1023.5] {
        let uv = world * (1.0 / 1024.0) * 0.5 + 0.5;
        let retail = if uv.is_nan() || uv <= 0.0 {
            0
        } else if uv >= 1.0 {
            255
        } else {
            (uv * 255.0 + 0.5) as i32
        };
        assert_eq!(
            original_height_sample_index(world, 1024.0, 256),
            retail,
            "vanilla sample at {world} m"
        );
    }
}

/// The sampler seam stays invisible to the vanilla city and the region map view, and a cleared
/// profile restores the retail words: the gate is the shared two-level predicate, the scalars are
/// only consumed by the gap-free custom branch, and the vanilla replay carries no scalar address at
/// all (it is the retail converter call plus `pop eax ; popfd`).
#[test]
fn original_height_sampler_is_invisible_for_vanilla_and_the_region_view() {
    use std::sync::atomic::Ordering;

    let reg = RegionEnvironmentRegistry::new();
    assert!(!reg.is_city_custom_active(), "no profile: retail path");
    assert_eq!(
        reg.active_scalars()
            .half_extent_bits
            .load(Ordering::Acquire),
        1024.0f32.to_bits()
    );
    assert_eq!(reg.active_scalars().f0_shift.load(Ordering::Acquire), 8);

    let p8k = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap();
    reg.register_profile("mod.city", u64::from(CITY_ENVIRONMENT), p8k)
        .unwrap();
    assert!(
        reg.activate_environment(u64::from(CITY_ENVIRONMENT))
            .is_some()
    );
    // The region map view publishes its own environment: the gate stays closed and the retail
    // converter + retail `shl ecx, 8` run even while the custom profile words are published.
    publish_city_environment(&reg, REGION_ENVIRONMENT);
    assert!(!reg.is_city_custom_active(), "region view keeps retail");
    // The emitted vanilla branch has no scalar operand: only the retail call is replayed.
    let mut code = Vec::new();
    emit_original_height_sampler_stub(&mut code, 0x2000_0000, 0x00BF_2D60, 0x1000_1234, GATE);
    let vanilla = city_gate_targets(&code)[0];
    assert_eq!(&code[vanilla..vanilla + 2], &[0x58, 0x9D]);
    assert_eq!(
        &code[vanilla + 2..vanilla + 12],
        replay_log_call(GATE.city_reject_log)
    );
    assert_eq!(code[vanilla + 12], 0xE8);
    assert_eq!(
        code.len() - vanilla,
        17,
        "the region-view replay is the production log call, the retail call and its two \
         saved-register restores"
    );

    // The loaded city publishes its matching environment: the custom branch is taken.
    publish_city_environment(&reg, CITY_ENVIRONMENT);
    assert!(
        reg.is_city_custom_active(),
        "loaded city takes the custom mapping"
    );

    // Clearing the active profile restores the retail words the stub reads.
    reg.clear_active_environment();
    assert!(!reg.is_city_custom_active());
    assert_eq!(
        reg.active_scalars()
            .half_extent_bits
            .load(Ordering::Acquire),
        1024.0f32.to_bits(),
        "clearing restores the retail half extent"
    );
    assert_eq!(reg.active_scalars().f0_shift.load(Ordering::Acquire), 8);
}

/// The profile-gated `cPhysicsWorld::AddTerrain` extents stub replaces a verified live-image window:
/// two retail instructions (`add esp, 18h ; lea eax, [esp+28h]`) at RVA `0x0028_ABF1`, whose next
/// instruction is `push eax` of the extents vector argument. The gate is the profile-level
/// `custom_active` byte only (the site runs before `cEcoGame::InitGame` publishes the city
/// environment). The custom branch stores the profile half extent into the extents vector's `x`/`y`
/// slots (`[esp+58h]`/`[esp+5Ch]` at stub entry), and the shared tail executes the stolen window
/// byte-for-byte.
#[test]
fn collision_terrain_bounds_stub_matches_the_checked_in_live_image_slice() {
    let record = fixture_entry("collisionaddterrain");
    let (rva, prefix) = RegionSeam::CollisionAddTerrain.retail_spec();
    assert_eq!(
        rva,
        record.va - PROBE_IMAGE_BASE,
        "collision-bounds RVA drift"
    );
    assert_eq!(
        prefix,
        &[0x83, 0xC4, 0x18, 0x8D, 0x44, 0x24, 0x28],
        "retail window is `add esp,18h ; lea eax,[esp+28h]`"
    );
    assert_eq!(
        &record.bytes[..prefix.len()],
        prefix,
        "fixture prefix drift"
    );
    assert_eq!(
        record.bytes.len(),
        COLLISION_TERRAIN_BOUNDS_STOLEN_LEN,
        "the seam steals exactly two complete retail instructions"
    );

    const HALF_EXTENT_WORD: u32 = 0x1122_3344;
    let mut code = Vec::new();
    emit_collision_terrain_bounds_stub(&mut code, HALF_EXTENT_WORD, GATE);
    // Profile-level gate: `pushfd ; push eax ; cmp byte [custom_active],0 ; je vanilla`. It is the
    // only condition: neither the city-environment-known word nor the profile/city environment
    // pair may appear, because the site runs before `cEcoGame::InitGame` publishes them.
    let gate_len = 11;
    assert_eq!(&code[0..2], &[0x9C, 0x50], "gate: pushfd ; push eax");
    assert_eq!(
        &code[2..4],
        &[0x80, 0x3D],
        "gate: cmp byte [custom_active],0"
    );
    assert_eq!(&code[4..8], &GATE.custom_active.to_le_bytes());
    assert_eq!(code[8], 0x00);
    assert_eq!(code[9], 0x74, "gate: je vanilla on profile inactive");
    let vanilla = 10 + 1 + code[10] as usize;
    for city_word in [
        GATE.city_environment,
        GATE.city_environment_known,
        GATE.environment,
    ] {
        assert_eq!(
            code.windows(4)
                .filter(|window| *window == city_word.to_le_bytes())
                .count(),
            0,
            "the collision gate must not read the city-context level"
        );
    }
    // Custom branch: pop eax ; popfd ; mov eax, [half extent] ; store x/y ; jmp shared tail.
    assert_eq!(&code[gate_len..gate_len + 3], &[0x58, 0x9D, 0xA1]);
    assert_eq!(
        &code[gate_len + 3..gate_len + 7],
        &HALF_EXTENT_WORD.to_le_bytes(),
        "the custom branch reads the process-owned half-extent word"
    );
    assert_eq!(
        &code[gate_len + 7..gate_len + 11],
        &[0x89, 0x44, 0x24, 0x58],
        "extents vector x is at [esp+58h] before the stolen `add esp, 18h`"
    );
    assert_eq!(
        &code[gate_len + 11..gate_len + 15],
        &[0x89, 0x44, 0x24, 0x5C],
        "extents vector y is at [esp+5Ch]"
    );
    assert_eq!(
        code[gate_len + 15],
        0xEB,
        "custom branch jumps to the shared tail"
    );
    assert_eq!(&code[vanilla..vanilla + 2], &[0x58, 0x9D]);
    assert_eq!(
        &code[vanilla + 2..],
        &record.bytes[..],
        "the vanilla replay is the checked-in retail window"
    );
    assert_eq!(
        &code[vanilla + 2..],
        &[0x83, 0xC4, 0x18, 0x8D, 0x44, 0x24, 0x28]
    );
    assert_eq!(
        code.len(),
        vanilla + 2 + COLLISION_TERRAIN_BOUNDS_STOLEN_LEN
    );
    assert_eq!(
        code.len(),
        37,
        "profile gate 11 + custom 17 + vanilla 2 + retail 7"
    );
    assert_eq!(code.iter().filter(|&&byte| byte == 0x9C).count(), 1);
    assert_eq!(code.iter().filter(|&&byte| byte == 0x9D).count(), 2);
}

/// The collision extents are published from the active profile and cleared back to retail:
/// `4096 m` -> `2048.0f` (`0x45000000`), `8192 m` -> `4096.0f` (`0x45800000`) and `32768 m` ->
/// `16384.0f` (`0x46800000`). The emitted stub reads the process-owned word; the vanilla replay
/// contains no scalar operand at all.
#[test]
fn collision_terrain_bounds_publish_the_profile_half_extent_for_4096_8192_and_32768_m() {
    use std::sync::atomic::Ordering;

    let reg = RegionEnvironmentRegistry::new();
    assert_eq!(
        reg.active_scalars()
            .half_extent_bits
            .load(Ordering::Acquire),
        1024.0f32.to_bits(),
        "no profile: retail half extent"
    );
    let cases = [
        (
            CityDimensionProfile::new(4096, 256, 512, 512, 2048).unwrap(),
            0x4500_0000u32,
        ),
        (
            CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap(),
            0x4580_0000,
        ),
        (
            CityDimensionProfile::new(32_768, 512, 4096, 1024, 4096).unwrap(),
            0x4680_0000,
        ),
    ];
    for (index, (profile, half_bits)) in cases.into_iter().enumerate() {
        let environment = u64::from(CITY_ENVIRONMENT + index as u32);
        reg.register_profile("mod.city", environment, profile)
            .unwrap();
        assert!(reg.activate_environment(environment).is_some());
        assert_eq!(
            reg.active_scalars()
                .half_extent_bits
                .load(Ordering::Acquire),
            half_bits,
            "{side} m half extent bits",
            side = profile.side_meters()
        );
        publish_city_environment(&reg, environment as u32);
        assert!(reg.is_city_custom_active());

        // `ActiveRegionScalars` is `#[repr(C)]` with `half_extent_bits` first, so the stub's
        // operand is the scalars block address.
        assert_eq!(
            std::mem::offset_of!(
                simoder_d3d9::region_engine::ActiveRegionScalars,
                half_extent_bits
            ),
            0
        );
        let addr = std::ptr::from_ref(reg.active_scalars()) as usize as u32;
        let mut code = Vec::new();
        emit_collision_terrain_bounds_stub(&mut code, addr, GATE);
        let gate_len = 11;
        assert_eq!(
            &code[gate_len + 3..gate_len + 7],
            &addr.to_le_bytes(),
            "the custom branch reads the published half-extent word"
        );
        let occurrences = code
            .windows(4)
            .filter(|window| *window == addr.to_le_bytes())
            .count();
        assert_eq!(occurrences, 1, "no scalar read on the vanilla replay");

        reg.clear_active_environment();
        assert!(!reg.is_city_custom_active());
        assert_eq!(
            reg.active_scalars()
                .half_extent_bits
                .load(Ordering::Acquire),
            1024.0f32.to_bits(),
            "clearing restores the retail half extent"
        );
    }
}

/// The collision seam is the one site that cannot use the two-level city gate: `cGraphicsGame::StartGame`
/// runs before `cEcoGame::InitGame` publishes the city environment, so a city-context comparison
/// would always be closed there. The profile-level `custom_active` flag is open in exactly that
/// window, and it stays open for a region instance that publishes a different environment (the
/// documented profile-only exposure). A vanilla profile selection and a cleared selection both
/// close it, which is what keeps the retail replay byte-identical.
#[test]
fn collision_terrain_profile_gate_opens_before_the_city_environment_is_published() {
    use std::sync::atomic::Ordering;

    let reg = RegionEnvironmentRegistry::new();
    assert!(
        !reg.is_custom_active(),
        "empty registry: profile gate closed"
    );
    assert!(!reg.is_city_custom_active());

    let profile = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap();
    reg.register_profile("mod.city", u64::from(CITY_ENVIRONMENT), profile)
        .unwrap();
    assert!(
        reg.activate_environment(u64::from(CITY_ENVIRONMENT))
            .is_some()
    );
    assert!(reg.is_custom_active());
    assert!(
        !reg.is_city_custom_active(),
        "the two-level gate is closed at cGraphicsGame::StartGame; the collision seam uses the profile level"
    );

    // The region game's own `InitGame` publishes its authored environment: the city gate stays
    // closed while the profile-level gate (and therefore the collision seam) stays open.
    publish_city_environment(&reg, REGION_ENVIRONMENT);
    assert!(reg.is_custom_active());
    assert!(!reg.is_city_custom_active());

    // The city `InitGame` publishes the matching environment: both levels are open.
    publish_city_environment(&reg, CITY_ENVIRONMENT);
    assert!(reg.is_city_custom_active());

    // A vanilla profile selection is not a custom profile: the collision stub replays retail.
    reg.clear_active_environment();
    let vanilla_environment = CITY_ENVIRONMENT + 1;
    reg.register_profile(
        "mod.city",
        u64::from(vanilla_environment),
        CityDimensionProfile::vanilla(),
    )
    .unwrap();
    assert!(
        reg.activate_environment(u64::from(vanilla_environment))
            .is_some()
    );
    assert!(!reg.is_custom_active());
    assert!(!reg.is_city_custom_active());
    assert_eq!(
        reg.active_scalars()
            .half_extent_bits
            .load(Ordering::Acquire),
        1024.0f32.to_bits(),
        "a vanilla profile publishes the retail half extent"
    );

    // Clearing the selection restores the retail scalar the stub reads.
    reg.clear_active_environment();
    assert!(!reg.is_custom_active());
    assert_eq!(
        reg.active_scalars()
            .half_extent_bits
            .load(Ordering::Acquire),
        1024.0f32.to_bits(),
        "clearing restores the retail half extent"
    );
}
