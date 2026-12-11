//! Integration tests for the compiled-program constant rewrite used by both shader-cache seams
//! (`CreatePixelShaderCache` / `CreateVertexShaderCache`, `MiamiCenter/Simoder#71`).
//!
//! The pure transform and its micro-cases live next to the implementation in
//! `region_engine::shader_constants`; this suite proves the exported contract: the active
//! [`CityDimensionProfile`] publishes the two process-owned constant words, the two city-box pixel
//! families rewrite only their retail `def` words at `4 km`, `8 km` and `32 km`, the terrain
//! control-map family rewrites only its world-to-UV scale (never the shared height-decode
//! constants), the vertex seam rewrites the same reciprocal in every matched `vs_3_0` program, the
//! two stage token streams stay separate, and the vanilla profile is byte-identical.

use simoder_d3d9::region_engine::{
    CityDimensionProfile, MAX_PROGRAM_NAME_BYTES, PS30_END_TOKEN, PS30_VERSION_TOKEN, ProgramFamily,
    ProgramRewrite, RETAIL_CLIP_HALF_EXTENT, RETAIL_UV_SCALE, RegionEnvironmentRegistry,
    RewriteError, VERTEX_TERRAIN_CONTROL_MAP_NAME_PREFIXES, VS30_VERSION_TOKEN, decode_program_name,
    is_program_version_token, program_family, ps30_token_len, rewrite_program_constants,
    vertex_program_family,
};

fn push_u32(program: &mut Vec<u8>, word: u32) {
    program.extend_from_slice(&word.to_le_bytes());
}

fn push_def(program: &mut Vec<u8>, register: u32, values: [f32; 4]) {
    push_u32(program, 0x0500_0051);
    push_u32(program, 0xA00F_0000 | register);
    for value in values {
        push_u32(program, value.to_bits());
    }
}

fn finish(program: &mut Vec<u8>) {
    push_u32(program, 0x0200_0001);
    push_u32(program, 0x800F_0800);
    push_u32(program, 0x80E4_0000);
    push_u32(program, PS30_END_TOKEN);
}

/// The verified retail control-decal `def` trio.
fn control_decal_program() -> Vec<u8> {
    let mut program = Vec::new();
    push_u32(&mut program, PS30_VERSION_TOKEN);
    push_def(&mut program, 1, [RETAIL_UV_SCALE, 0.5, 1.0 / 6.0, 0.0]);
    push_def(&mut program, 2, [0.5, 1.0, 1.0 / 255.0, 1.53787e-05]);
    push_def(&mut program, 3, [2.0, -1.0, RETAIL_CLIP_HALF_EXTENT, -2048.0]);
    finish(&mut program);
    program
}

/// The data-view overlay shape: one clip `def` and the folded `/1024 * 0.5` UV scale.
fn overlay_program() -> Vec<u8> {
    let mut program = Vec::new();
    push_u32(&mut program, PS30_VERSION_TOKEN);
    push_def(&mut program, 1, [RETAIL_UV_SCALE, 0.5, 0.0, 0.0]);
    push_def(&mut program, 2, [RETAIL_CLIP_HALF_EXTENT, 0.0, 0.0, 0.0]);
    finish(&mut program);
    program
}

/// The terrain/grass shape: the control-map UV scale next to the untouched height decode.
fn terrain_program() -> Vec<u8> {
    let mut program = Vec::new();
    push_u32(&mut program, PS30_VERSION_TOKEN);
    push_def(&mut program, 1, [RETAIL_UV_SCALE, 0.5, 0.25, 0.0]);
    push_def(&mut program, 2, [2048.0, -1024.0, 2.0, -1.0]);
    finish(&mut program);
    program
}

/// The compiled `vs_3_0` terrain/grass shape: the same reciprocal and height decode as the pixel
/// terrain programs, but framed with the vertex-shader version token.
fn vertex_program() -> Vec<u8> {
    let mut program = Vec::new();
    push_u32(&mut program, VS30_VERSION_TOKEN);
    push_def(&mut program, 1, [RETAIL_UV_SCALE, 0.5, 1.0 / 64.0, 0.0]);
    push_def(&mut program, 2, [2048.0, -1024.0, 2.0, -1.0]);
    finish(&mut program);
    program
}

/// The vertex names the captured RenderScript evidence ties to the control-map/terrain-frame
/// `1 / 2048` constant; every [`VERTEX_TERRAIN_CONTROL_MAP_NAME_PREFIXES`] entry matches one.
const MATCHED_VERTEX_NAMES: &[&str] = &[
    "grassVS2",
    "grassSliceVS",
    "quadVS",
    "terrainWorldTableVS",
    "terrainRegionVS",
    "hdWaterVS",
];

fn changed_offsets(before: &[u8], after: &[u8]) -> Vec<usize> {
    before
        .iter()
        .zip(after)
        .enumerate()
        .filter_map(|(index, (left, right))| (left != right).then_some(index))
        .collect()
}

/// The two new process-owned words follow the active profile like the existing scalar redirects.
#[test]
fn active_profile_publishes_the_compiled_shader_constants() {
    use std::sync::atomic::Ordering;

    let reg = RegionEnvironmentRegistry::new();
    let plan = || reg.active_scalars().shader_constant_plan();
    assert_eq!(plan().clip_half_extent, RETAIL_CLIP_HALF_EXTENT);
    assert_eq!(plan().uv_scale, RETAIL_UV_SCALE);

    let p8k = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap();
    reg.register_profile("mod.shader", 7, p8k).unwrap();
    assert_eq!(plan().clip_half_extent, RETAIL_CLIP_HALF_EXTENT, "registration selects nothing");
    assert!(reg.activate_environment(7).is_some());
    assert_eq!(plan().clip_half_extent, 4096.0);
    assert_eq!(plan().uv_scale, 1.0 / 8192.0);
    assert_eq!(
        reg.active_scalars()
            .shader_clip_half_extent_bits
            .load(Ordering::Acquire),
        4096.0f32.to_bits()
    );

    let p32k = CityDimensionProfile::new(32768, 512, 4096, 1024, 4096).unwrap();
    reg.replace_owner_profiles("mod.shader", &[(7, p32k)]).unwrap();
    assert_eq!(plan().clip_half_extent, 16384.0);
    assert_eq!(plan().uv_scale, 1.0 / 32768.0);

    reg.clear_active_environment();
    assert_eq!(plan().clip_half_extent, RETAIL_CLIP_HALF_EXTENT);
    assert_eq!(plan().uv_scale, RETAIL_UV_SCALE);
}

/// Both city-box families rewrite exactly the clip and UV words at every custom side.
#[test]
fn city_box_families_rewrite_only_the_two_constant_words() {
    for (side, clip, uv) in [
        (4096u32, 2048.0f32, 1.0f32 / 4096.0),
        (8192, 4096.0, 1.0 / 8192.0),
        (32768, 16384.0, 1.0 / 32768.0),
    ] {
        for (family, source) in [
            (ProgramFamily::ControlDecal, control_decal_program()),
            (ProgramFamily::DataViewBlendOverlay, overlay_program()),
        ] {
            let mut patched = source.clone();
            let outcome = rewrite_program_constants(&mut patched, family, clip, uv)
                .unwrap_or_else(|error| panic!("{family:?} at {side} m: {error}"));
            let ProgramRewrite::Rewritten {
                clip_offset,
                uv_offset,
                ..
            } = outcome
            else {
                panic!("{family:?} at {side} m must rewrite, got {outcome:?}");
            };
            let clip_offset = clip_offset.expect("city-box family has a clip constant");
            assert_eq!(
                u32::from_le_bytes(patched[clip_offset..clip_offset + 4].try_into().unwrap()),
                clip.to_bits(),
                "{family:?} clip at {side} m"
            );
            assert_eq!(
                u32::from_le_bytes(patched[uv_offset..uv_offset + 4].try_into().unwrap()),
                uv.to_bits(),
                "{family:?} UV scale at {side} m"
            );
            let changed = changed_offsets(&source, &patched);
            assert!(!changed.is_empty(), "{family:?} at {side} m must change bytes");
            assert!(changed.iter().all(|offset| {
                (clip_offset..clip_offset + 4).contains(offset)
                    || (uv_offset..uv_offset + 4).contains(offset)
            }));
        }
    }
}

/// The terrain control-map family rewrites only the reciprocal; the shared height decode stays.
#[test]
fn terrain_family_rewrites_only_the_control_map_scale() {
    for (side, uv) in [
        (4096u32, 1.0f32 / 4096.0),
        (8192, 1.0 / 8192.0),
        (32768, 1.0 / 32768.0),
    ] {
        let source = terrain_program();
        let mut patched = source.clone();
        let outcome = rewrite_program_constants(&mut patched, ProgramFamily::TerrainControlMap, side as f32 / 2.0, uv)
            .unwrap_or_else(|error| panic!("terrain at {side} m: {error}"));
        let ProgramRewrite::Rewritten {
            clip_offset,
            uv_offset,
            ..
        } = outcome
        else {
            panic!("terrain at {side} m must rewrite, got {outcome:?}");
        };
        assert_eq!(clip_offset, None, "terrain family has no clip constant");
        let changed = changed_offsets(&source, &patched);
        assert!(!changed.is_empty(), "terrain at {side} m must change bytes");
        assert!(changed.iter().all(|offset| (uv_offset..uv_offset + 4).contains(offset)));
        let height = source
            .windows(4)
            .position(|window| window == 2048.0f32.to_le_bytes())
            .expect("height scale");
        let offset = source
            .windows(4)
            .position(|window| window == (-1024.0f32).to_le_bytes())
            .expect("height offset");
        assert_eq!(patched[height..height + 4], source[height..height + 4]);
        assert_eq!(patched[offset..offset + 4], source[offset..offset + 4]);
    }
}

/// Every matched vertex family rewrites exactly its single `1 / 2048` `def` word at every custom
/// side. The `vs_3_0` version token is accepted by the shared walker, and the clip rule stays absent
/// so the `1024.0f` height offset can never be located or written.
#[test]
fn vertex_families_rewrite_only_the_control_map_scale() {
    // Every catalogued prefix is exercised by at least one verified program name.
    for prefix in VERTEX_TERRAIN_CONTROL_MAP_NAME_PREFIXES {
        assert!(
            MATCHED_VERTEX_NAMES
                .iter()
                .any(|name| name.as_bytes().starts_with(prefix)),
            "vertex prefix {prefix:?} has no verified program name"
        );
    }

    for (side, uv) in [
        (4096u32, 1.0f32 / 4096.0),
        (8192, 1.0 / 8192.0),
        (32768, 1.0 / 32768.0),
    ] {
        for name in MATCHED_VERTEX_NAMES {
            assert_eq!(
                vertex_program_family(name.as_bytes()),
                Some(ProgramFamily::TerrainControlMap),
                "{name} must select the vertex terrain-control-map rule"
            );
            let source = vertex_program();
            let mut patched = source.clone();
            let outcome = rewrite_program_constants(
                &mut patched,
                ProgramFamily::TerrainControlMap,
                side as f32 / 2.0,
                uv,
            )
            .unwrap_or_else(|error| panic!("{name} at {side} m: {error}"));
            let ProgramRewrite::Rewritten {
                clip_offset,
                uv_offset,
                ..
            } = outcome
            else {
                panic!("{name} at {side} m must rewrite, got {outcome:?}");
            };
            assert_eq!(clip_offset, None, "{name}: the vertex rule has no clip constant");
            assert_eq!(
                u32::from_le_bytes(patched[uv_offset..uv_offset + 4].try_into().unwrap()),
                uv.to_bits(),
                "{name}: UV scale at {side} m"
            );
            assert_eq!(
                &patched[..4],
                &VS30_VERSION_TOKEN.to_le_bytes(),
                "{name}: the version token stays the retail vertex token"
            );
            let changed = changed_offsets(&source, &patched);
            assert!(!changed.is_empty(), "{name} at {side} m must change bytes");
            assert!(
                changed.iter().all(|offset| (uv_offset..uv_offset + 4).contains(offset)),
                "{name} at {side} m changed a byte outside the single UV word: {changed:?}"
            );
            // The shared height decode (`2048.0f` scale and `-1024.0f` offset) stays retail.
            let height = source
                .windows(4)
                .position(|window| window == 2048.0f32.to_le_bytes())
                .expect("height scale");
            let offset = source
                .windows(4)
                .position(|window| window == (-1024.0f32).to_le_bytes())
                .expect("height offset");
            assert_eq!(patched[height..height + 4], source[height..height + 4]);
            assert_eq!(patched[offset..offset + 4], source[offset..offset + 4]);
            // Idempotent: a second pass over the rewritten buffer writes nothing.
            let after_first = patched.clone();
            assert_eq!(
                rewrite_program_constants(
                    &mut patched,
                    ProgramFamily::TerrainControlMap,
                    side as f32 / 2.0,
                    uv
                ),
                Ok(ProgramRewrite::Unchanged),
                "{name} at {side} m idempotence"
            );
            assert_eq!(patched, after_first);
        }
    }
}

/// The vanilla vertex plan is an identity: the retail program bytes are forwarded untouched.
#[test]
fn vertex_vanilla_identity_and_stage_tokens() {
    let source = vertex_program();
    let mut vanilla = source.clone();
    assert_eq!(
        rewrite_program_constants(
            &mut vanilla,
            ProgramFamily::TerrainControlMap,
            RETAIL_CLIP_HALF_EXTENT,
            RETAIL_UV_SCALE
        ),
        Ok(ProgramRewrite::Unchanged)
    );
    assert_eq!(vanilla, source);

    // Both shader-model 3.0 stage tokens are accepted by the shared walker; a 2.0 or corrupt token
    // fails closed before any byte is considered.
    assert!(is_program_version_token(PS30_VERSION_TOKEN));
    assert!(is_program_version_token(VS30_VERSION_TOKEN));
    assert!(!is_program_version_token(0xFFFF_0200), "ps_2_0 is not a rewrite target");
    assert!(!is_program_version_token(0xFFFE_0200), "vs_2_0 is not a rewrite target");
    assert_eq!(
        simoder_d3d9::region_engine::compiled_program_len(&source),
        Ok(source.len())
    );

    let mut ps20 = Vec::new();
    push_u32(&mut ps20, 0xFFFF_0200);
    push_u32(&mut ps20, PS30_END_TOKEN);
    let original = ps20.clone();
    assert_eq!(
        rewrite_program_constants(
            &mut ps20,
            ProgramFamily::TerrainControlMap,
            4096.0,
            1.0 / 8192.0
        ),
        Err(RewriteError::MissingVersionToken)
    );
    assert_eq!(ps20, original, "an unsupported stage token must not be written");
}

/// A duplicated or malformed `vs_3_0` program fails closed without touching the buffer.
#[test]
fn vertex_fail_closed_layouts_leave_the_program_unchanged() {
    // Two retail reciprocals are ambiguous.
    let mut duplicated = Vec::new();
    push_u32(&mut duplicated, VS30_VERSION_TOKEN);
    push_def(&mut duplicated, 1, [RETAIL_UV_SCALE, 0.5, 0.0, 0.0]);
    push_def(&mut duplicated, 2, [RETAIL_UV_SCALE, 1.0, 0.0, 0.0]);
    finish(&mut duplicated);
    let original = duplicated.clone();
    assert_eq!(
        rewrite_program_constants(
            &mut duplicated,
            ProgramFamily::TerrainControlMap,
            4096.0,
            1.0 / 8192.0
        ),
        Err(RewriteError::UvScaleConstantCount(2))
    );
    assert_eq!(duplicated, original);

    // No retail reciprocal at all.
    let mut missing = Vec::new();
    push_u32(&mut missing, VS30_VERSION_TOKEN);
    push_def(&mut missing, 1, [2048.0, -1024.0, 0.5, 0.0]);
    finish(&mut missing);
    assert_eq!(
        rewrite_program_constants(
            &mut missing,
            ProgramFamily::TerrainControlMap,
            4096.0,
            1.0 / 8192.0
        ),
        Err(RewriteError::UvScaleConstantCount(0))
    );

    // A malformed zero-length instruction token.
    let mut malformed = Vec::new();
    push_u32(&mut malformed, VS30_VERSION_TOKEN);
    push_u32(&mut malformed, 0x0000_0051);
    let original = malformed.clone();
    assert!(
        rewrite_program_constants(
            &mut malformed,
            ProgramFamily::TerrainControlMap,
            4096.0,
            1.0 / 8192.0
        )
        .is_err()
    );
    assert_eq!(malformed, original);
}

/// The pixel and vertex matchers stay separate: a `*VS` name never selects a pixel family and a
/// pixel name never selects the vertex rule.
#[test]
fn pixel_and_vertex_name_matchers_stay_separate() {
    assert_eq!(program_family(b"grassVS2"), None);
    assert_eq!(
        vertex_program_family(b"grassVS2"),
        Some(ProgramFamily::TerrainControlMap)
    );
    assert_eq!(vertex_program_family(b"controlDecalPS"), None);
    assert_eq!(vertex_program_family(b"terrainDataViewBlendOverlayPS"), None);
    assert_eq!(vertex_program_family(b"solidSelectionPS"), None);
    assert_eq!(vertex_program_family(b"treeParticleStandardTransformVS"), None);
}

/// The vanilla plan is an identity and a second pass over a rewritten buffer writes nothing.
#[test]
fn vanilla_identity_and_idempotence() {
    for (family, source) in [
        (ProgramFamily::ControlDecal, control_decal_program()),
        (ProgramFamily::DataViewBlendOverlay, overlay_program()),
        (ProgramFamily::TerrainControlMap, terrain_program()),
    ] {
        let mut vanilla = source.clone();
        assert_eq!(
            rewrite_program_constants(
                &mut vanilla,
                family,
                RETAIL_CLIP_HALF_EXTENT,
                RETAIL_UV_SCALE
            ),
            Ok(ProgramRewrite::Unchanged),
            "{family:?} vanilla identity"
        );
        assert_eq!(vanilla, source, "{family:?} vanilla bytes");

        let mut patched = source.clone();
        rewrite_program_constants(&mut patched, family, 4096.0, 1.0 / 8192.0)
            .expect("custom values rewrite");
        let after_first = patched.clone();
        assert_eq!(
            rewrite_program_constants(&mut patched, family, 4096.0, 1.0 / 8192.0),
            Ok(ProgramRewrite::Unchanged),
            "{family:?} idempotence"
        );
        assert_eq!(patched, after_first, "{family:?} second pass writes nothing");
    }
}

/// Names select exactly one family, including the source and compiled-cache spellings.
#[test]
fn program_names_select_the_expected_family() {
    assert_eq!(program_family(b"controlDecalPS"), Some(ProgramFamily::ControlDecal));
    assert_eq!(program_family(b"decalShader"), Some(ProgramFamily::ControlDecal));
    assert_eq!(
        program_family(b"terrainDataViewBlendOverlayPS"),
        Some(ProgramFamily::DataViewBlendOverlay)
    );
    assert_eq!(
        program_family(b"terrainDataViewBlendColorsShader"),
        Some(ProgramFamily::DataViewBlendOverlay)
    );
    assert_eq!(
        program_family(b"solidSelectionPS"),
        Some(ProgramFamily::TerrainControlMap)
    );
    assert_eq!(program_family(b"damageDecalPS"), None);
    assert_eq!(program_family(b"copyControlMapToHeightMap"), None);
    assert_eq!(program_family(b"grassVS2"), None, "a vertex name is not a pixel family");

    let mut decoded = [0u8; MAX_PROGRAM_NAME_BYTES];
    let (encoding, length) = decode_program_name(b"grassVS2\0", &mut decoded).unwrap();
    assert_eq!(&decoded[..length], b"grassVS2");
    assert_eq!(
        encoding,
        simoder_d3d9::region_engine::NameEncoding::Bytes
    );
    assert_eq!(
        vertex_program_family(&decoded[..length]),
        Some(ProgramFamily::TerrainControlMap)
    );
}

/// A malformed or duplicated retail layout fails closed without touching the buffer.
#[test]
fn fail_closed_layouts_leave_the_program_unchanged() {
    // No retail constants at all.
    let mut missing = vec![0u8; 8];
    missing[..4].copy_from_slice(&PS30_VERSION_TOKEN.to_le_bytes());
    missing[4..].copy_from_slice(&PS30_END_TOKEN.to_le_bytes());
    let original = missing.clone();
    assert_eq!(
        rewrite_program_constants(&mut missing, ProgramFamily::ControlDecal, 4096.0, 1.0 / 8192.0),
        Err(RewriteError::ClipConstantCount(0))
    );
    assert_eq!(missing, original);

    // Two clip constants are ambiguous.
    let mut duplicated = Vec::new();
    push_u32(&mut duplicated, PS30_VERSION_TOKEN);
    push_def(&mut duplicated, 1, [RETAIL_UV_SCALE, 0.5, 0.0, 0.0]);
    push_def(&mut duplicated, 2, [RETAIL_CLIP_HALF_EXTENT, 0.0, 0.0, 0.0]);
    push_def(&mut duplicated, 3, [RETAIL_CLIP_HALF_EXTENT, 0.0, 0.0, 0.0]);
    push_u32(&mut duplicated, PS30_END_TOKEN);
    assert_eq!(
        rewrite_program_constants(&mut duplicated, ProgramFamily::ControlDecal, 4096.0, 1.0 / 8192.0),
        Err(RewriteError::ClipConstantCount(2))
    );

    // A malformed zero-length instruction token.
    let mut malformed = Vec::new();
    push_u32(&mut malformed, PS30_VERSION_TOKEN);
    push_u32(&mut malformed, 0x0000_0051);
    let original = malformed.clone();
    assert!(rewrite_program_constants(
        &mut malformed,
        ProgramFamily::TerrainControlMap,
        4096.0,
        1.0 / 8192.0
    )
    .is_err());
    assert_eq!(malformed, original);

    // Missing version token.
    let mut no_version = vec![0u8; 8];
    no_version[4..].copy_from_slice(&PS30_END_TOKEN.to_le_bytes());
    assert_eq!(
        rewrite_program_constants(&mut no_version, ProgramFamily::ControlDecal, 4096.0, 1.0 / 8192.0),
        Err(RewriteError::MissingVersionToken)
    );

    // Unterminated program.
    let mut no_end = Vec::new();
    push_u32(&mut no_end, PS30_VERSION_TOKEN);
    push_def(&mut no_end, 1, [RETAIL_UV_SCALE, 0.5, 0.0, 0.0]);
    assert_eq!(
        rewrite_program_constants(&mut no_end, ProgramFamily::ControlDecal, 4096.0, 1.0 / 8192.0),
        Err(RewriteError::MissingEndToken)
    );
}

/// The program-name record decodes both the narrow and the wide loader spelling.
#[test]
fn program_name_record_decodes_both_encodings() {
    use simoder_d3d9::region_engine::NameEncoding;

    let mut decoded = [0u8; MAX_PROGRAM_NAME_BYTES];
    let (encoding, length) = decode_program_name(b"controlDecalPS\0", &mut decoded).unwrap();
    assert_eq!(encoding, NameEncoding::Bytes);
    assert_eq!(&decoded[..length], b"controlDecalPS");

    let mut wide = Vec::new();
    for character in b"terrainDataViewBlendOverlayPS\0" {
        wide.push(*character);
        wide.push(0);
    }
    let (encoding, length) = decode_program_name(&wide, &mut decoded).unwrap();
    assert_eq!(encoding, NameEncoding::Utf16Le);
    assert_eq!(&decoded[..length], b"terrainDataViewBlendOverlayPS");

    assert_eq!(decode_program_name(b"\0", &mut decoded), None);
    assert_eq!(decode_program_name(b"a", &mut decoded), None);
}

/// The token framing used by the streaming detour matches the slice-based parser.
#[test]
fn token_framing_is_shared_by_the_offline_parser() {
    assert_eq!(ps30_token_len(PS30_END_TOKEN), Some(4));
    assert_eq!(ps30_token_len(0x0500_0051), Some(24));
    assert_eq!(ps30_token_len(0x0000_FFFE), Some(4));
    assert_eq!(ps30_token_len(0x0000_0002), None);
}
