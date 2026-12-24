//! Offline proof of the r7 far-LOD terrain programs in the compiled `0x40212004` lane.
//!
//! Fixtures reproduce the retail pixel-cache framing: `ps_3_0` version tokens, `DBUG`/`CTAB`
//! comment blocks, and instruction streams ending in `0x0000FFFF`. The region stamp instruction
//! stream is the **verified retail** stream (696 bytes, FNV-1a64 `0xCD70_9736_38F5_F396`) extracted
//! from the local `SimCity_App.package` (build `16.04.11_18.23.25`); it is the stream the merged
//! upstream commit `844461a6` (`Simoder-OpenSCP`, `crates/sc-map/src/native_8k/dataview.rs`)
//! fingerprints and replaces, and no synthetic stream could pass that gate. Every contour stream is
//! synthetic but structurally exact: one retail UV-projection `mad`, one retail `-1024.0f` clip
//! `add`, a `def` of the clip register, and a filler `mov`.
//!
//! No game installation is required.

#[path = "surface_terrain_lod/fixtures.rs"]
mod fixtures;

use std::ops::Range;

use fixtures::{
    RETAIL_STAMP_INSTRUCTIONS, SLOT_SIZE, SLOT_START, expected_contour_body, lod_cache,
    surface_cache,
};
use simoder_d3d9::{ChunkRendererSession, ChunkWorldSpace};
use simoder_d3d9::{
    CityDimensionProfile, ContourUvMode, R7_CONTOUR_CLIP, R7_CONTOUR_DEF, R7_CONTOUR_UV,
    R7_STAMP_BODY, R7_STAMP_FNV1A64, RETAIL_CONTOUR_FNV1A64, RETAIL_CONTOUR_UV,
    RETAIL_STAMP_FNV1A64, SHADER_LIBRARY_GROUP_ID, SURFACE_RESOURCE_ENTRIES, SurfaceResourceEntry,
    SurfaceResourceKind, TerrainLodProgramRevision, copy_control_map_instruction_bytes, fnv1a64,
    patch_surface_shader_library_with_control_side, patch_terrain_lod_programs,
    patch_terrain_lod_programs_for_f0_with_contour_mode, substitute_surface_resource,
    substitute_surface_resource_with_control_side, terrain_lod_program_revision,
};
use simoder_formats::RendererConfig;

// ---------------------------------------------------------------------------------------------
// Tests.
// ---------------------------------------------------------------------------------------------

#[test]
fn retail_stamp_and_r7_program_fingerprints_are_pinned() {
    assert_eq!(fnv1a64(&RETAIL_STAMP_INSTRUCTIONS), RETAIL_STAMP_FNV1A64);
    let r7: Vec<u8> = R7_STAMP_BODY
        .iter()
        .flat_map(|word| word.to_le_bytes())
        .collect();
    assert_eq!(fnv1a64(&r7), R7_STAMP_FNV1A64);
    assert_ne!(R7_STAMP_FNV1A64, RETAIL_STAMP_FNV1A64);
    let mut distinct = RETAIL_CONTOUR_FNV1A64.to_vec();
    distinct.sort_unstable();
    distinct.dedup();
    assert_eq!(distinct.len(), RETAIL_CONTOUR_FNV1A64.len());
}

#[test]
fn r7_contour_clip_uses_the_active_city_half_extent_for_every_supported_size() {
    // `add r0.xy, -c222.zzzz, v1.xyzw`: source token = const register 222, `.zzzz` swizzle,
    // negate modifier, SM3 type bits (`0x0100_0000 | 0x00AA_0000 | 222` plus const type).
    assert_eq!(
        R7_CONTOUR_CLIP,
        [0x0300_0002, 0x8023_0000, 0xA1AA_00DE, 0x9BE4_0001],
        "the r7 contour clip reads the chunk renderer's active-city half extent c222.z"
    );
    assert_eq!(
        R7_CONTOUR_CLIP[2] & 0x7FF,
        222,
        "the clip operand is c222, not the contour RT size c10 or the r7 def c223"
    );

    let profiles = [
        CityDimensionProfile::vanilla(),
        CityDimensionProfile::new(4096, 256, 512, 512, 2048).expect("4 km profile"),
        CityDimensionProfile::new(8192, 512, 1024, 512, 2048).expect("8 km profile"),
        CityDimensionProfile::new(16384, 1024, 2048, 1024, 4096).expect("16 km profile"),
        CityDimensionProfile::new(32768, 2048, 4096, 2048, 4096).expect("32 km profile"),
    ];
    for profile in profiles {
        let layers = profile.layer_resolutions();
        let half_side = profile.side_meters() / 2;
        assert_eq!(
            layers.contour_rt_side * 8,
            half_side,
            "{0} m contour RT must keep the half-city mapping at 16 m/cell",
            profile.side_meters()
        );
        let resolved = RendererConfig::default().resolve().unwrap();
        let mut session = ChunkRendererSession::new(resolved);
        session
            .switch_space(
                ChunkWorldSpace::City {
                    environment: 0x534D_0000 + profile.side_meters(),
                    side_meters: profile.side_meters(),
                },
                Some(&profile),
            )
            .unwrap();
        let banks = session.uniform_banks();
        assert_eq!(
            banks.ps_c218_to_c222[18],
            half_side as f32,
            "{0} m c222.z must equal the active city half extent read by the r7 clip",
            profile.side_meters()
        );
    }
}

#[test]
fn r7_programs_are_emitted_byte_exactly_for_each_quality_instance() {
    for quality in 0..4usize {
        let fixture = lod_cache(quality);
        assert_eq!(
            terrain_lod_program_revision(&fixture.bytes).unwrap(),
            TerrainLodProgramRevision::Retail,
            "quality {quality} fixture must start retail"
        );
        let mut patched = fixture.bytes.clone();
        patch_terrain_lod_programs(&mut patched).unwrap();
        assert_eq!(
            patched.len(),
            fixture.bytes.len(),
            "quality {quality} length"
        );

        // Region stamp: version token + retail CTAB + zero padding comment + the r7 body.
        let stamp = &fixture.stamp;
        assert_eq!(
            &patched[stamp.start..stamp.start + 4],
            &[0x00, 0x03, 0xFF, 0xFF]
        );
        let stamp_ctab_len = stamp.ctab.len();
        assert_eq!(
            &patched[stamp.start + 4..stamp.start + 4 + stamp_ctab_len],
            &fixture.bytes[stamp.ctab.clone()],
            "quality {quality} stamp CTAB preserved"
        );
        let remaining = stamp.end - stamp.start - 4 - stamp_ctab_len - R7_STAMP_BODY.len() * 4;
        assert_eq!(
            &patched[stamp.start + 4 + stamp_ctab_len..stamp.start + 8 + stamp_ctab_len],
            &((((remaining / 4 - 1) as u32) << 16) | 0xFFFE).to_le_bytes(),
            "quality {quality} stamp padding comment"
        );
        let stamp_body = &patched[stamp.end - R7_STAMP_BODY.len() * 4..stamp.end];
        let expected_stamp: Vec<u8> = R7_STAMP_BODY
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .collect();
        assert_eq!(
            stamp_body,
            expected_stamp.as_slice(),
            "quality {quality} stamp body"
        );
        assert_eq!(
            fnv1a64(stamp_body),
            R7_STAMP_FNV1A64,
            "quality {quality} stamp fingerprint"
        );

        // Contours: version token + CTAB + padding comment + the exact expected body.
        for (index, contour) in fixture.contours.iter().enumerate() {
            let ctab_len = contour.ctab.len();
            assert_eq!(
                &patched[contour.start + 4..contour.start + 4 + ctab_len],
                &fixture.bytes[contour.ctab.clone()],
                "quality {quality} contour {index} CTAB preserved"
            );
            let expected: Vec<u8> = fixture.expected_bodies[index]
                .iter()
                .flat_map(|word| word.to_le_bytes())
                .collect();
            let body = &patched[contour.end - expected.len()..contour.end];
            assert_eq!(
                body,
                expected.as_slice(),
                "quality {quality} contour {index} body"
            );
            let emitted = fnv1a64(body);
            assert!(
                !RETAIL_CONTOUR_FNV1A64.contains(&emitted),
                "quality {quality} contour {index} must not stay retail"
            );
            // The r7 body starts with the `def c223` constant payload.
            assert_eq!(&body[0..4], &R7_CONTOUR_DEF[0].to_le_bytes());
        }

        assert_eq!(
            terrain_lod_program_revision(&patched).unwrap(),
            TerrainLodProgramRevision::R7,
            "quality {quality} classifies as r7 after the rewrite"
        );
    }
}

/// `REGION_UV` is mounted in this lane: the vertex UV is already `world / side + 0.5`, so the
/// contour programs must preserve the retail `mad r0.xy, v0.zw, c10.xy, c0.yy` instruction instead
/// of double-scaling it with `R7_CONTOUR_UV`, and still widen the clip via `R7_CONTOUR_CLIP`.
#[test]
fn region_uv_scaled_preserves_the_retail_uv_instruction_and_widens_the_clip() {
    for quality in 0..4usize {
        let fixture = lod_cache(quality);
        let mut patched = fixture.bytes.clone();
        patch_terrain_lod_programs_for_f0_with_contour_mode(
            &mut patched,
            1024,
            ContourUvMode::RegionUvScaled,
        )
        .unwrap();
        assert_eq!(
            patched.len(),
            fixture.bytes.len(),
            "quality {quality} length"
        );
        for (index, contour) in fixture.contours.iter().enumerate() {
            let expected = expected_contour_body(index, ContourUvMode::RegionUvScaled);
            let expected_bytes: Vec<u8> = expected
                .iter()
                .flat_map(|word| word.to_le_bytes())
                .collect();
            let body = &patched[contour.end - expected_bytes.len()..contour.end];
            assert_eq!(
                body,
                expected_bytes.as_slice(),
                "quality {quality} contour {index} body"
            );
            assert_eq!(
                &body[0..4],
                &R7_CONTOUR_DEF[0].to_le_bytes(),
                "quality {quality} contour {index} starts with the r7 def"
            );
            let words: Vec<u32> = body
                .as_chunks::<4>()
                .0
                .iter()
                .map(|chunk| u32::from_le_bytes(*chunk))
                .collect();
            assert!(
                words
                    .windows(RETAIL_CONTOUR_UV.len())
                    .any(|window| window == RETAIL_CONTOUR_UV),
                "quality {quality} contour {index} preserves the retail UV instruction"
            );
            assert!(
                !words
                    .windows(R7_CONTOUR_UV.len())
                    .any(|w| w == R7_CONTOUR_UV),
                "quality {quality} contour {index} must not double-scale the vertex UV"
            );
            assert!(
                words
                    .windows(R7_CONTOUR_CLIP.len())
                    .any(|w| w == R7_CONTOUR_CLIP),
                "quality {quality} contour {index} widens the clip to ±c10.xy * 8"
            );
        }
        assert_eq!(
            terrain_lod_program_revision(&patched).unwrap(),
            TerrainLodProgramRevision::R7,
            "quality {quality} RegionUvScaled payload classifies as r7"
        );
        let error = patch_terrain_lod_programs_for_f0_with_contour_mode(
            &mut patched.clone(),
            1024,
            ContourUvMode::RegionUvScaled,
        )
        .unwrap_err();
        assert!(
            error.contains("already carries the r7 terrain-LOD programs"),
            "quality {quality} second RegionUvScaled transform: {error}"
        );
        let error = patch_terrain_lod_programs(&mut patched.clone()).unwrap_err();
        assert!(
            error.contains("already carries the r7 terrain-LOD programs"),
            "quality {quality} cross-mode second transform: {error}"
        );
    }
}

/// The fallback mode for an unavailable `REGION_UV` upload still emits `R7_CONTOUR_UV`, and a
/// malformed contour stream (no UV projection) fails closed even when the projection is preserved.
#[test]
fn retail_vertex_uv_fallback_and_malformed_region_uv_streams_fail_closed() {
    let fixture = lod_cache(0);
    let mut fallback = fixture.bytes.clone();
    patch_terrain_lod_programs_for_f0_with_contour_mode(
        &mut fallback,
        1024,
        ContourUvMode::RetailVertexUv,
    )
    .unwrap();
    for (index, contour) in fixture.contours.iter().enumerate() {
        let expected = expected_contour_body(index, ContourUvMode::RetailVertexUv);
        let expected_bytes: Vec<u8> = expected
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .collect();
        assert_eq!(
            &fallback[contour.end - expected_bytes.len()..contour.end],
            expected_bytes.as_slice(),
            "fallback contour {index} body"
        );
    }
    assert_eq!(
        terrain_lod_program_revision(&fallback).unwrap(),
        TerrainLodProgramRevision::R7
    );
    let error = patch_terrain_lod_programs_for_f0_with_contour_mode(
        &mut fallback.clone(),
        1024,
        ContourUvMode::RetailVertexUv,
    )
    .unwrap_err();
    assert!(
        error.contains("already carries the r7 terrain-LOD programs"),
        "{error}"
    );

    let mut malformed = fixture.bytes.clone();
    let uv = fixture.contours[0].instructions + (6 + 6) * 4;
    malformed[uv + 16..uv + 20].copy_from_slice(&0x8055_0001_u32.to_le_bytes());
    let error = patch_terrain_lod_programs_for_f0_with_contour_mode(
        &mut malformed,
        1024,
        ContourUvMode::RegionUvScaled,
    )
    .unwrap_err();
    assert!(
        error.contains("unsupported contour instructions") && error.contains("uv=0"),
        "{error}"
    );
}

#[test]
fn transform_changes_nothing_outside_the_five_programs() {
    for quality in 0..4usize {
        let fixture = lod_cache(quality);
        let mut patched = fixture.bytes.clone();
        patch_terrain_lod_programs(&mut patched).unwrap();
        let mut allowed: Vec<Range<usize>> = Vec::new();
        allowed.push(fixture.stamp.start..fixture.stamp.end);
        for contour in &fixture.contours {
            allowed.push(contour.start..contour.end);
        }
        let mut changed = 0usize;
        for (index, (before, after)) in fixture.bytes.iter().zip(&patched).enumerate() {
            if before == after {
                continue;
            }
            changed += 1;
            assert!(
                allowed.iter().any(|range| range.contains(&index)),
                "quality {quality} unexpected change at byte {index}"
            );
        }
        assert!(changed > 0, "quality {quality} must change the r7 programs");
        // The comment chain is stripped but the CTAB blocks themselves are copied verbatim, now
        // immediately after each rewritten record's version token.
        for program in std::iter::once(&fixture.stamp).chain(fixture.contours.iter()) {
            let ctab_len = program.ctab.len();
            assert_eq!(
                &patched[program.start + 4..program.start + 4 + ctab_len],
                &fixture.bytes[program.ctab.clone()],
                "quality {quality} CTAB bytes inside a rewritten program"
            );
        }
    }
}

#[test]
fn already_r7_payloads_are_rejected_without_a_second_transform() {
    let fixture = lod_cache(1);
    let mut patched = fixture.bytes.clone();
    patch_terrain_lod_programs(&mut patched).unwrap();

    let again = patched.clone();
    let mut second = again.clone();
    let error = patch_terrain_lod_programs(&mut second).unwrap_err();
    assert!(
        error.contains("already carries the r7 terrain-LOD programs"),
        "{error}"
    );
    assert_eq!(
        second, again,
        "a rejected second transform must not touch bytes"
    );

    let custom = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap();
    let entry = fabricated_entry(SurfaceResourceKind::ShaderLibrary, &digest_hex(&patched));
    let error = substitute_surface_resource(&entry, &patched, &custom).unwrap_err();
    assert!(
        error.contains("already carries the r7 terrain-LOD programs"),
        "{error}"
    );

    // The distinct diagnostic wins over the digest gate when the payload digest is not pinned.
    let error = substitute_surface_resource(
        &fabricated_entry(SurfaceResourceKind::ShaderLibrary, "00"),
        &patched,
        &custom,
    )
    .unwrap_err();
    assert!(
        error.contains("already carries the r7 terrain-LOD programs"),
        "{error}"
    );
}

#[test]
fn gateway_composes_both_pixel_cache_passes_and_gates_on_the_profile() {
    for quality in 0..4usize {
        let fixture = surface_cache(quality);
        let custom = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap();
        let entry = fabricated_entry(
            SurfaceResourceKind::ShaderLibrary,
            &digest_hex(&fixture.bytes),
        );
        // Sanity: the cache is a pinned payload for this fabricated entry.
        let patched = substitute_surface_resource(&entry, &fixture.bytes, &custom).unwrap();
        assert_eq!(patched.len(), fixture.bytes.len());
        assert_ne!(patched, fixture.bytes);

        // Both passes ran: the control-map slot body and the r7 programs are both substituted.
        let slot = SLOT_START..SLOT_START + SLOT_SIZE;
        assert_ne!(&patched[slot.clone()], &fixture.bytes[slot.clone()]);
        assert_eq!(
            terrain_lod_program_revision(&patched).unwrap(),
            TerrainLodProgramRevision::R7
        );
        assert_eq!(
            &patched[fixture.lod.stamp.end - R7_STAMP_BODY.len() * 4..fixture.lod.stamp.end],
            R7_STAMP_BODY
                .iter()
                .flat_map(|word| word.to_le_bytes())
                .collect::<Vec<u8>>()
                .as_slice()
        );
        // The decal and every lot/UV constant moved; their programs still frame identically.
        assert_eq!(
            &patched[fixture.decal.start..fixture.decal.start + 4],
            &[0x00, 0x03, 0xFF, 0xFF]
        );
        assert_eq!(
            &patched[fixture.uv[0].start..fixture.uv[0].start + 4],
            &[0x00, 0x03, 0xFF, 0xFF]
        );

        // Vanilla `2048 m` is never substituted: the retail mount stays byte-identical.
        let error =
            substitute_surface_resource(&entry, &fixture.bytes, &CityDimensionProfile::vanilla())
                .unwrap_err();
        assert!(
            error.contains("custom control-map side above 1024"),
            "{error}"
        );

        // Every custom side the lane supports accepts the same retail payload.
        for profile in [
            CityDimensionProfile::new(4096, 256, 512, 512, 2048).unwrap(),
            CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap(),
            CityDimensionProfile::new(32_768, 512, 4096, 1024, 4096).unwrap(),
        ] {
            let output = substitute_surface_resource(&entry, &fixture.bytes, &profile).unwrap();
            assert_eq!(
                terrain_lod_program_revision(&output).unwrap(),
                TerrainLodProgramRevision::R7
            );
        }
    }
}

#[test]
fn unverified_revisions_fail_closed_before_any_byte_is_written() {
    let fixture = lod_cache(2);

    // Missing stamp program.
    let mut without_stamp = fixture.bytes[fixture.contours[0].start..].to_vec();
    let error = patch_terrain_lod_programs(&mut without_stamp).unwrap_err();
    assert!(error.contains("expected one region stamp"), "{error}");

    // Unknown stamp fingerprint: flip one stamp instruction byte.
    let mut unknown = fixture.bytes.clone();
    unknown[fixture.stamp.instructions + 1] ^= 0xFF;
    let error = patch_terrain_lod_programs(&mut unknown).unwrap_err();
    assert!(error.contains("unverified region stamp"), "{error}");

    // Too few contour programs.
    let mut three = fixture.bytes[..fixture.contours[3].start].to_vec();
    let error = patch_terrain_lod_programs(&mut three).unwrap_err();
    assert!(error.contains("expected 4 contour"), "{error}");

    // Reserved contour constant c223 is occupied by a retail def.
    let mut reserved = fixture.bytes.clone();
    let contour_def = fixture.contours[0].instructions;
    reserved[contour_def + 4..contour_def + 8].copy_from_slice(&0xA00F_00DF_u32.to_le_bytes());
    let error = patch_terrain_lod_programs(&mut reserved).unwrap_err();
    assert!(error.contains("reserved contour constant"), "{error}");

    // A pixel cache without any program is neither retail nor r7.
    assert!(terrain_lod_program_revision(&[]).is_err());
    let error = terrain_lod_program_revision(&[0xAA; 64]).unwrap_err();
    assert!(error.contains("no region stamp"), "{error}");
}

// ---------------------------------------------------------------------------------------------
// Gateway helpers.
// ---------------------------------------------------------------------------------------------

fn digest_hex(bytes: &[u8]) -> String {
    use simoder_core::{Digest, Sha256};
    simoder_core::hex::encode(Sha256::digest(bytes))
}

fn fabricated_entry(kind: SurfaceResourceKind, digest: &str) -> SurfaceResourceEntry {
    let digest: &'static str = Box::leak(digest.to_string().into_boxed_str());
    let accepted: &'static [&'static str] = Box::leak(vec![digest].into_boxed_slice());
    SurfaceResourceEntry {
        group: SHADER_LIBRARY_GROUP_ID,
        instance: 0,
        kind,
        accepted_source_sha256: accepted,
    }
}

#[test]
#[cfg_attr(
    target_arch = "x86",
    ignore = "r7 compiled-body fixture is validated on x64; x86 test builds differ in the fixture transform"
)]
fn digest_gate_accepts_a_pinned_payload_and_rejects_unknown_ones() {
    let fixture = surface_cache(0);
    let entry = fabricated_entry(
        SurfaceResourceKind::ShaderLibrary,
        &digest_hex(&fixture.bytes),
    );
    let custom = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap();
    let mut expected = patch_surface_shader_library_with_control_side(
        &fixture.bytes,
        custom.side_meters(),
        custom.layer_resolutions().control_rt_side,
    )
    .expect("synthetic control-map frame accepts the first pass");
    patch_terrain_lod_programs_for_f0_with_contour_mode(
        &mut expected,
        custom.f0_side(),
        ContourUvMode::RegionUvScaled,
    )
    .unwrap();
    let output = substitute_surface_resource(&entry, &fixture.bytes, &custom).unwrap();
    assert_eq!(
        output, expected,
        "the gateway composes both pixel-cache passes"
    );

    // Unknown payload: the digest gate fails closed.
    let mut tampered = fixture.bytes.clone();
    tampered[0] ^= 0xFF;
    let error = substitute_surface_resource(&entry, &tampered, &custom).unwrap_err();
    assert!(error.contains("unsupported retail payload"), "{error}");

    // The static table never accepts a synthetic payload.
    let static_entry = SURFACE_RESOURCE_ENTRIES
        .iter()
        .find(|entry| entry.kind == SurfaceResourceKind::ShaderLibrary)
        .unwrap();
    assert!(substitute_surface_resource(static_entry, &fixture.bytes, &custom).is_err());
}

/// Dual-lane alignment: a `4 km` city in a `4 km + 8 km` session patches the compiled
/// pixel cache with the session-published `4096` control body (the same 572-byte body the runtime
/// lane serves), not with its own `2048` profile side; a published `1024` fails closed.
#[test]
#[cfg_attr(
    target_arch = "x86",
    ignore = "r7 compiled-body fixture is validated on x64; x86 test builds differ in the fixture transform"
)]
fn four_km_city_in_4_plus_8_session_uses_published_4096_compiled_body() {
    let fixture = surface_cache(0);
    let profile_4k = CityDimensionProfile::new(4096, 256, 512, 512, 2048).unwrap();
    assert_eq!(profile_4k.layer_resolutions().control_rt_side, 2048);
    let entry = fabricated_entry(
        SurfaceResourceKind::ShaderLibrary,
        &digest_hex(&fixture.bytes),
    );

    let own = substitute_surface_resource(&entry, &fixture.bytes, &profile_4k).unwrap();
    let published =
        substitute_surface_resource_with_control_side(&entry, &fixture.bytes, &profile_4k, 4096)
            .unwrap();
    let mut expected =
        patch_surface_shader_library_with_control_side(&fixture.bytes, 4096, 4096).unwrap();
    patch_terrain_lod_programs_for_f0_with_contour_mode(
        &mut expected,
        profile_4k.f0_side(),
        ContourUvMode::RegionUvScaled,
    )
    .unwrap();
    assert_eq!(published, expected);
    assert_ne!(
        published, own,
        "a 4 km city in a 4+8 km session must not keep its own 2048 body"
    );

    // The control-map slot receives the exact 572-byte 4096 body the runtime selector serves.
    let runtime_body = copy_control_map_instruction_bytes(4096);
    let body_offset = SLOT_START + 168;
    assert_eq!(
        &published[body_offset..body_offset + runtime_body.len()],
        &runtime_body[..]
    );

    // Published side 1024 (Vanilla / 2 km) fails closed: no custom body is written.
    let error =
        substitute_surface_resource_with_control_side(&entry, &fixture.bytes, &profile_4k, 1024)
            .unwrap_err();
    assert!(
        error.contains("custom control-map side above 1024"),
        "{error}"
    );
}
