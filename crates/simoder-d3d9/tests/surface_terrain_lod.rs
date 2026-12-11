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

use fixtures::{RETAIL_STAMP_INSTRUCTIONS, SLOT_SIZE, SLOT_START, lod_cache, surface_cache};
use simoder_d3d9::{
    CityDimensionProfile, R7_CONTOUR_DEF, R7_STAMP_BODY, R7_STAMP_FNV1A64, RETAIL_CONTOUR_FNV1A64,
    RETAIL_STAMP_FNV1A64, SHADER_LIBRARY_GROUP_ID, SURFACE_RESOURCE_ENTRIES, SurfaceResourceEntry,
    SurfaceResourceKind, TerrainLodProgramRevision, fnv1a64, patch_surface_shader_library,
    patch_terrain_lod_programs, substitute_surface_resource, terrain_lod_program_revision,
};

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
        assert_eq!(patched.len(), fixture.bytes.len(), "quality {quality} length");

        // Region stamp: version token + retail CTAB + zero padding comment + the r7 body.
        let stamp = &fixture.stamp;
        assert_eq!(&patched[stamp.start..stamp.start + 4], &[0x00, 0x03, 0xFF, 0xFF]);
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
            assert_eq!(body, expected.as_slice(), "quality {quality} contour {index} body");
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
        assert_eq!(&patched[fixture.decal.start..fixture.decal.start + 4], &[0x00, 0x03, 0xFF, 0xFF]);
        assert_eq!(&patched[fixture.uv[0].start..fixture.uv[0].start + 4], &[0x00, 0x03, 0xFF, 0xFF]);

        // Vanilla `2048 m` is never substituted: the retail mount stays byte-identical.
        let error = substitute_surface_resource(
            &entry,
            &fixture.bytes,
            &CityDimensionProfile::vanilla(),
        )
        .unwrap_err();
        assert!(error.contains("2048"), "{error}");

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
fn digest_gate_accepts_a_pinned_payload_and_rejects_unknown_ones() {
    let fixture = surface_cache(0);
    let entry = fabricated_entry(
        SurfaceResourceKind::ShaderLibrary,
        &digest_hex(&fixture.bytes),
    );
    let custom = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap();
    let mut expected = patch_surface_shader_library(&fixture.bytes, custom.side_meters())
        .expect("synthetic control-map frame accepts the first pass");
    patch_terrain_lod_programs(&mut expected).unwrap();
    let output = substitute_surface_resource(&entry, &fixture.bytes, &custom).unwrap();
    assert_eq!(output, expected, "the gateway composes both pixel-cache passes");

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
