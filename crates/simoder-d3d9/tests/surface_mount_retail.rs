//! Real-retail verification of the in-memory DBPF mount built for a custom profile.
//!
//! Set `SIMODER_RETAIL_APP_PACKAGE` to `.../SimCity_App.package` to run this test. It proves the
//! declared retail payloads survive the digest gate, are transformed per profile, and are written
//! back through `build_in_memory_dbpf_bytes_for_profile` with the expected TGI identities, while
//! the vanilla profile stays byte-identical to the declared payloads.
//!
//! Set `SIMODER_GENERATED_SURFACE_MOD` to a directory with a Schema 3 raw-resources mod carrying the
//! twelve surface payloads to prove that it validates and makes the compiled surface lane substitute
//! its declared payloads. The developer generator that produces such a directory lives outside the
//! shipped Simoder crate (developer tooling belongs to the DevTools repositories).

mod surface_retail;

use std::path::Path;

use dbpf::MemoryPackage;
use simoder_d3d9::{
    ContourUvMode, SURFACE_RENDERSCRIPT_TYPE_ID, SurfaceLaneReport, SurfaceResourceKind,
    build_in_memory_dbpf_bytes_for_profile, build_in_memory_dbpf_bytes_for_profile_with_report,
    patch_surface_renderscript, patch_surface_shader_library_with_control_side,
    patch_terrain_lod_programs_for_f0_with_contour_mode, substitute_surface_resource,
};
use simoder_mods::{ActiveRawResource, RawResourceOperation};
use surface_retail::{
    custom_profiles, retail_package, retail_payload, sha256_hex, surface_entries,
};

fn declared_resources(package: &dbpf::Package) -> Vec<ActiveRawResource> {
    surface_entries()
        .iter()
        .map(|entry| {
            let payload = retail_payload(package, entry);
            ActiveRawResource {
                owner: "retail.surface.verification".into(),
                id: format!(
                    "{SURFACE_RENDERSCRIPT_TYPE_ID:08X}:{:08X}:{:016X}",
                    entry.group, entry.instance
                ),
                operation: RawResourceOperation::Replace,
                sha256: sha256_hex(&payload),
                bytes: payload,
            }
        })
        .collect()
}

fn expected_payload(
    entry: &simoder_d3d9::SurfaceResourceEntry,
    retail: &[u8],
    profile: &simoder_d3d9::CityDimensionProfile,
) -> Vec<u8> {
    match entry.kind {
        SurfaceResourceKind::RuntimeRenderScript | SurfaceResourceKind::AuthoredRenderScript => {
            patch_surface_renderscript(retail, profile).unwrap()
        }
        SurfaceResourceKind::ShaderLibrary => {
            let mut patched = patch_surface_shader_library_with_control_side(
                retail,
                profile.side_meters(),
                profile.layer_resolutions().control_rt_side,
            )
            .unwrap();
            patch_terrain_lod_programs_for_f0_with_contour_mode(
                &mut patched,
                profile.f0_side(),
                ContourUvMode::RegionUvScaled,
            )
            .unwrap();
            patched
        }
    }
}

fn mount_payloads(bytes: &[u8]) -> Vec<(u32, u32, u32, Vec<u8>)> {
    let package = MemoryPackage::parse(bytes).expect("built DBPF parses");
    package
        .entries()
        .iter()
        .map(|entry| {
            let data = package
                .read_raw(entry)
                .expect("overlay entry is stored")
                .to_vec();
            (entry.id.type_id, entry.id.group, entry.id.instance, data)
        })
        .collect()
}

#[test]
fn retail_payloads_build_the_patched_in_memory_mount_for_every_profile() {
    let Some(retail_package) = retail_package() else {
        return;
    };
    let mut resources = declared_resources(&retail_package);
    // A non-surface resource must pass through untouched on every path.
    resources.push(ActiveRawResource {
        owner: "retail.surface.verification".into(),
        id: "2F7D0004:00000000:00000000F1447002".into(),
        operation: RawResourceOperation::Replace,
        sha256: sha256_hex(b"ordinary-resource"),
        bytes: b"ordinary-resource".to_vec(),
    });

    // Vanilla: every declared byte is mounted verbatim, and the lane report says it stayed inert.
    let mut vanilla_report = SurfaceLaneReport::default();
    let vanilla =
        build_in_memory_dbpf_bytes_for_profile_with_report(&resources, None, &mut vanilla_report)
            .unwrap();
    let payloads = mount_payloads(&vanilla);
    assert_eq!(payloads.len(), resources.len());
    for entry in surface_entries() {
        let retail = retail_payload(&retail_package, entry);
        let mounted = payloads
            .iter()
            .find(|(type_id, group, instance, _)| {
                *type_id == SURFACE_RENDERSCRIPT_TYPE_ID
                    && *group == entry.group
                    && *instance == entry.instance
            })
            .unwrap_or_else(|| {
                panic!(
                    "vanilla mount is missing {:08X}:{:08X}",
                    entry.group, entry.instance
                )
            });
        assert_eq!(mounted.3, retail, "vanilla mount must keep retail bytes");
    }
    assert_eq!(vanilla_report.compiled_declared(), 12);
    assert_eq!(vanilla_report.retail_copied(), 12);
    assert_eq!(vanilla_report.substituted(), 0);
    assert_eq!(vanilla_report.rejected(), 0);
    let vanilla_line = vanilla_report.render(resources.len(), None);
    assert!(vanilla_line.contains("profile=vanilla"), "{vanilla_line}");
    assert!(
        vanilla_line.contains("substituted=0 copied=12 rejected=0"),
        "{vanilla_line}"
    );

    for (profile, label) in custom_profiles() {
        let mut report = SurfaceLaneReport::default();
        let overlay = build_in_memory_dbpf_bytes_for_profile_with_report(
            &resources,
            Some(&profile),
            &mut report,
        )
        .unwrap_or_else(|error| panic!("{label} mount rejected the retail payloads: {error}"));
        assert_eq!(report.compiled_declared(), 12, "{label} compiled declared");
        assert_eq!(report.substituted(), 12, "{label} substituted");
        assert_eq!(report.rejected(), 0, "{label} rejected");
        let line = report.render(resources.len(), Some(&profile));
        assert!(
            line.contains(&format!(
                "profile=custom side={} m variant={} control={} px eco={} px",
                profile.side_meters(),
                profile.layer_variant(),
                profile.layer_resolutions().control_rt_side,
                profile.eco_side()
            )),
            "{label} {line}"
        );
        assert!(
            line.contains("substituted=12 copied=0 rejected=0"),
            "{label} {line}"
        );
        assert!(
            line.contains("40212004:00000000=substituted("),
            "{label} {line}"
        );
        let payloads = mount_payloads(&overlay);
        assert_eq!(
            payloads.len(),
            resources.len(),
            "{label} mounted resource count"
        );

        for entry in surface_entries() {
            let retail = retail_payload(&retail_package, entry);
            let expected = expected_payload(entry, &retail, &profile);
            let mounted = payloads
                .iter()
                .find(|(type_id, group, instance, _)| {
                    *type_id == SURFACE_RENDERSCRIPT_TYPE_ID
                        && *group == entry.group
                        && *instance == entry.instance
                })
                .unwrap_or_else(|| {
                    panic!(
                        "{label} mount is missing {:08X}:{:08X}",
                        entry.group, entry.instance
                    )
                });
            assert_eq!(
                mounted.3, expected,
                "{label} mounted bytes for {:08X}:{:08X}",
                entry.group, entry.instance
            );
            assert_ne!(
                mounted.3, retail,
                "{label} surface payload for {:08X}:{:08X} must be transformed",
                entry.group, entry.instance
            );
        }

        let ordinary = payloads
            .iter()
            .find(|(type_id, _, _, _)| *type_id == 0x2F7D_0004)
            .expect("ordinary resource mounted");
        assert_eq!(ordinary.3, b"ordinary-resource");
    }

    // A tampered compiled payload is a hard failure, never a partially patched mount.
    let mut tampered = resources.clone();
    let target = tampered
        .iter_mut()
        .find(|resource| resource.id.ends_with(":40212005:0000000000000000"))
        .expect("runtime RenderScript resource");
    let byte = target.bytes.len() / 2;
    target.bytes[byte] ^= 0xFF;
    let (profile, label) = custom_profiles()[1];
    let error = build_in_memory_dbpf_bytes_for_profile(&tampered, Some(&profile)).unwrap_err();
    assert!(
        error.contains("compiled surface resource"),
        "{label} {error}"
    );
    assert!(
        error.contains("unsupported retail payload"),
        "{label} {error}"
    );
}

/// A mod that ships an already-r7 pixel cache instead of the retail payload must be rejected: the
/// digest pin cannot accept it, and the double-transform guard names the reason.
#[test]
fn retail_mount_rejects_an_already_patched_pixel_cache() {
    let Some(retail_package) = retail_package() else {
        return;
    };
    let entry = surface_entries()
        .iter()
        .find(|entry| entry.kind == SurfaceResourceKind::ShaderLibrary)
        .expect("pixel-cache entry");
    let retail = retail_payload(&retail_package, entry);
    let (profile, _) = custom_profiles()[1];
    let patched = substitute_surface_resource(entry, &retail, &profile).expect("r7 transform");
    let resources = [ActiveRawResource {
        owner: "retail.surface.verification".into(),
        id: format!(
            "{SURFACE_RENDERSCRIPT_TYPE_ID:08X}:{:08X}:{:016X}",
            entry.group, entry.instance
        ),
        operation: RawResourceOperation::Replace,
        sha256: sha256_hex(&patched),
        bytes: patched,
    }];
    let mut report = SurfaceLaneReport::default();
    let error =
        build_in_memory_dbpf_bytes_for_profile_with_report(&resources, Some(&profile), &mut report)
            .unwrap_err();
    assert!(
        error.contains("already carries the r7 terrain-LOD programs"),
        "{error}"
    );
    assert_eq!(report.rejected(), 1);
    assert_eq!(report.substituted(), 0);
}

/// A Schema 3 raw-resources mod declaring the twelve surface payloads must validate through
/// `simoder-mods` and make the lane substitute all twelve payloads. Gated by
/// `SIMODER_GENERATED_SURFACE_MOD`.
#[test]
fn generated_mod_directory_activates_the_compiled_surface_lane() {
    let Some(directory) =
        std::env::var_os("SIMODER_GENERATED_SURFACE_MOD").filter(|value| !value.is_empty())
    else {
        return;
    };
    let directory = Path::new(&directory);
    let definition = simoder_mods::load_mod_definition(directory)
        .unwrap_or_else(|error| panic!("generated mod does not validate: {error}"));
    let raw = definition
        .raw_resources()
        .expect("generated mod is Schema 3 raw-resources");
    assert_eq!(
        raw.resources.len(),
        12,
        "generated mod declares 12 payloads"
    );
    let resources: Vec<ActiveRawResource> = raw
        .resources
        .iter()
        .map(|resource| {
            let bytes = std::fs::read(&resource.resolved_path).unwrap_or_else(|error| {
                panic!(
                    "generated payload '{}' is unreadable: {error}",
                    resource.resolved_path.display()
                )
            });
            assert_eq!(sha256_hex(&bytes), resource.sha256);
            ActiveRawResource {
                owner: definition.manifest.id.clone(),
                id: resource.id.clone(),
                operation: resource.operation,
                sha256: resource.sha256.clone(),
                bytes,
            }
        })
        .collect();
    let (profile, label) = custom_profiles()[1];
    let mut report = SurfaceLaneReport::default();
    build_in_memory_dbpf_bytes_for_profile_with_report(&resources, Some(&profile), &mut report)
        .unwrap_or_else(|error| panic!("{label} generated-mod mount failed: {error}"));
    assert_eq!(report.compiled_declared(), 12, "{label}");
    assert_eq!(report.substituted(), 12, "{label}");
    assert_eq!(report.rejected(), 0, "{label}");
    eprintln!("{}", report.render(resources.len(), Some(&profile)));
}
