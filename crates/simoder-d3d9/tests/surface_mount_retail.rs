//! Real-retail verification of the in-memory DBPF mount built for a custom profile.
//!
//! Set `SIMODER_RETAIL_APP_PACKAGE` to `.../SimCity_App.package` to run this test. It proves the
//! declared retail payloads survive the digest gate, are transformed per profile, and are written
//! back through `build_in_memory_dbpf_bytes_for_profile` with the expected TGI identities, while
//! the vanilla profile stays byte-identical to the declared payloads.

mod surface_retail;

use dbpf::MemoryPackage;
use simoder_d3d9::{
    SURFACE_RENDERSCRIPT_TYPE_ID, SurfaceResourceKind, build_in_memory_dbpf_bytes_for_profile,
    patch_surface_renderscript, patch_surface_shader_library, patch_terrain_lod_programs,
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
            let mut patched =
                patch_surface_shader_library(retail, profile.side_meters()).unwrap();
            patch_terrain_lod_programs(&mut patched).unwrap();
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
            let data = package.read_raw(entry).expect("overlay entry is stored").to_vec();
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

    // Vanilla: every declared byte is mounted verbatim.
    let vanilla = build_in_memory_dbpf_bytes_for_profile(&resources, None).unwrap();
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
            .unwrap_or_else(|| panic!("vanilla mount is missing {:08X}:{:08X}", entry.group, entry.instance));
        assert_eq!(mounted.3, retail, "vanilla mount must keep retail bytes");
    }

    for (profile, label) in custom_profiles() {
        let overlay = build_in_memory_dbpf_bytes_for_profile(&resources, Some(&profile))
            .unwrap_or_else(|error| panic!("{label} mount rejected the retail payloads: {error}"));
        let payloads = mount_payloads(&overlay);
        assert_eq!(payloads.len(), resources.len(), "{label} mounted resource count");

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
                .unwrap_or_else(|| panic!("{label} mount is missing {:08X}:{:08X}", entry.group, entry.instance));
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
    assert!(error.contains("compiled surface resource"), "{label} {error}");
    assert!(error.contains("unsupported retail payload"), "{label} {error}");
}
