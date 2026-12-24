//! Real-retail verification of the digest pin and the compiled RenderScript ladder.
//!
//! Set `SIMODER_RETAIL_APP_PACKAGE` to `.../SimCity_App.package` to run these tests; without it
//! every test returns early. The byte-diff and target-side assertions prove the ladder writes
//! exactly the profile sides and nothing else, on the actual retail `0x40212005`/`0x40212015`
//! payloads rather than on a synthetic fixture.

mod surface_retail;

use simoder_d3d9::{
    RUNTIME_RENDERSCRIPT_GROUP_ID, SURFACE_RENDERSCRIPT_TYPE_ID, SurfaceResourceKind,
    patch_surface_renderscript, substitute_surface_resource, validate_render_target_strides,
    verify_surface_source_digest,
};
use surface_retail::{
    RENDER_TARGETS, custom_profiles, diff_within, expected_side, prefixed_offset,
    region_city_paths_uv_word_offset, renderscript_allowed_ranges, retail_package, retail_payload,
    sampler_state_offset, sha256_hex, surface_entries,
};

/// Upstream `runtime_targets::WIDTHS` offsets, which the name-derived lookup must reproduce.
const UPSTREAM_TARGET_OFFSETS: [usize; 17] = [
    0xc93, 0xcd0, 0xd05, 0xd3b, 0xd73, 0xdaa, 0xde4, 0xe1e, 0xe58, 0xe92, 0xecc, 0xf09, 0xf46,
    0xf83, 0xff0, 0x1027, 0x153d,
];

fn is_renderscript(entry: &simoder_d3d9::SurfaceResourceEntry) -> bool {
    matches!(
        entry.kind,
        SurfaceResourceKind::RuntimeRenderScript | SurfaceResourceKind::AuthoredRenderScript
    )
}

#[test]
fn retail_surface_digests_and_sizes_match_the_pinned_table() {
    let Some(package) = retail_package() else {
        return;
    };
    for (index, entry) in surface_entries().iter().enumerate() {
        let payload = retail_payload(&package, entry);
        let digest = sha256_hex(&payload);
        eprintln!(
            "local {:08X}:{:08X}:{:08X} size={} sha256={digest}",
            SURFACE_RENDERSCRIPT_TYPE_ID,
            entry.group,
            entry.instance,
            payload.len()
        );
        assert_eq!(
            payload.len(),
            surface_retail::RETAIL_PAYLOAD_SIZES[index],
            "payload size regression for {:08X}:{:08X}",
            entry.group,
            entry.instance
        );
        verify_surface_source_digest(entry, &payload).unwrap_or_else(|error| {
            panic!(
                "local retail payload {:08X}:{:08X} is not pinned: {error}",
                entry.group, entry.instance
            )
        });
        assert!(
            entry.accepted_source_sha256.contains(&digest.as_str()),
            "pin table rejects the verified local digest {digest}"
        );
    }
}

#[test]
fn retail_render_target_names_reproduce_the_upstream_fixed_offsets() {
    let Some(package) = retail_package() else {
        return;
    };
    for entry in surface_entries()
        .iter()
        .filter(|entry| is_renderscript(entry))
    {
        let payload = retail_payload(&package, entry);
        for (index, (name, _)) in RENDER_TARGETS.iter().enumerate() {
            let width_at = prefixed_offset(&payload, name) + name.len() + 16;
            assert_eq!(
                width_at,
                UPSTREAM_TARGET_OFFSETS[index],
                "target '{}' offset moved in {:08X}:{:08X}",
                String::from_utf8_lossy(name),
                entry.group,
                entry.instance
            );
        }
    }
}

#[test]
fn retail_renderscript_ladder_writes_the_profile_sides_and_nothing_else() {
    let Some(package) = retail_package() else {
        return;
    };
    for entry in surface_entries()
        .iter()
        .filter(|entry| is_renderscript(entry))
    {
        let source = retail_payload(&package, entry);
        let allowed = renderscript_allowed_ranges(&source);
        for (profile, label) in custom_profiles() {
            let patched = patch_surface_renderscript(&source, &profile).unwrap_or_else(|error| {
                panic!(
                    "{label} transform rejected retail {:08X}:{:08X}: {error}",
                    entry.group, entry.instance
                )
            });
            assert_eq!(
                patched.len(),
                source.len(),
                "{label} length for {:08X}",
                entry.group
            );

            for (name, span) in RENDER_TARGETS {
                let width_at = prefixed_offset(&source, name) + name.len() + 16;
                let expected = expected_side(span, &profile);
                assert_eq!(
                    &patched[width_at..width_at + 4],
                    &expected.to_be_bytes(),
                    "{label} width of '{}'",
                    String::from_utf8_lossy(name)
                );
                assert_eq!(
                    &patched[width_at + 4..width_at + 8],
                    &expected.to_be_bytes(),
                    "{label} height of '{}'",
                    String::from_utf8_lossy(name)
                );
            }

            let sampler = sampler_state_offset(&source);
            assert_eq!(
                &patched[sampler + 8..sampler + 20],
                &[1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0],
                "{label} s14 filter switch for {:08X}",
                entry.group
            );

            let uv_at = region_city_paths_uv_word_offset(&source)
                .expect("retail graph carries the regionCityPaths producer UV pair");
            assert_eq!(
                &patched[uv_at..uv_at + 4],
                &(1.0_f32 / profile.side_meters() as f32).to_be_bytes(),
                "{label} regionCityPaths producer UV scale for {:08X}",
                entry.group
            );
            assert_eq!(
                &patched[uv_at + 4..uv_at + 8],
                &[0x00, 0x00, 0x00, 0x3F],
                "{label} regionCityPaths producer UV offset for {:08X}",
                entry.group
            );

            let report = diff_within(&source, &patched, &allowed);
            assert!(
                report.outside.is_empty(),
                "{label} changed bytes outside the dimension/sampler ranges: {:?}",
                report.outside
            );
            assert!(report.changed > 0, "{label} transform must change bytes");
            eprintln!(
                "{label} RenderScript {:08X}:{:08X}: {} bytes changed",
                entry.group, entry.instance, report.changed
            );

            validate_render_target_strides(&patched, profile.physics_face()).unwrap();
            assert!(
                validate_render_target_strides(
                    &patched,
                    profile.layer_resolutions().control_rt_side * 2,
                )
                .is_err(),
                "{label} a physics face above the control-map side must be rejected"
            );
        }
    }
}

#[test]
fn retail_renderscript_gateway_and_tamper_rejection() {
    let Some(package) = retail_package() else {
        return;
    };
    let (profile, label) = custom_profiles()[1];
    for entry in surface_entries()
        .iter()
        .filter(|entry| is_renderscript(entry))
    {
        let source = retail_payload(&package, entry);

        // The digest-gated gateway produces exactly the same bytes as the direct transform.
        let gated = substitute_surface_resource(entry, &source, &profile).unwrap();
        assert_eq!(
            gated,
            patch_surface_renderscript(&source, &profile).unwrap()
        );

        // One flipped byte is an unknown retail revision: the gateway must fail closed.
        let mut tampered = source.clone();
        let middle = tampered.len() / 2;
        tampered[middle] ^= 0xFF;
        let error = substitute_surface_resource(entry, &tampered, &profile).unwrap_err();
        assert!(
            error.contains("unsupported retail payload"),
            "{label} {error}"
        );

        // An ambiguous duplicate render-target name must be rejected, not picked arbitrarily.
        let target = b"controlMapRT";
        let mut duplicated = Vec::with_capacity(source.len() + 32);
        duplicated.extend_from_slice(&(target.len() as u32).to_be_bytes());
        duplicated.extend_from_slice(target);
        duplicated.extend_from_slice(&[0xCC; 16]);
        duplicated.extend_from_slice(&512_u32.to_be_bytes());
        duplicated.extend_from_slice(&512_u32.to_be_bytes());
        duplicated.extend_from_slice(&source);
        let error = patch_surface_renderscript(&duplicated, &profile).unwrap_err();
        assert!(error.contains("ambiguous"), "{label} {error}");

        // A non-retail sampler state must be rejected before any dimension is written.
        let sampler = sampler_state_offset(&source);
        let mut altered = source.clone();
        altered[sampler + 8] = 0x03;
        let error = patch_surface_renderscript(&altered, &profile).unwrap_err();
        assert!(error.contains("controlMapSampler"), "{label} {error}");

        // Truncation and the vanilla profile are hard failures too.
        assert!(patch_surface_renderscript(&source[..100], &profile).is_err());
        let vanilla = simoder_d3d9::CityDimensionProfile::vanilla();
        assert!(patch_surface_renderscript(&source, &vanilla).is_err());
        assert!(
            patch_surface_renderscript(&source, &vanilla)
                .unwrap_err()
                .contains("vanilla")
        );
    }
}

/// The runtime family group constants must resolve to the observed retail groups.
#[test]
fn retail_groups_match_the_published_constants() {
    assert_eq!(RUNTIME_RENDERSCRIPT_GROUP_ID, 0x4021_2005);
    assert_eq!(simoder_d3d9::AUTHORED_RENDERSCRIPT_GROUP_ID, 0x4021_2015);
    assert_eq!(simoder_d3d9::SHADER_LIBRARY_GROUP_ID, 0x4021_2004);
}
