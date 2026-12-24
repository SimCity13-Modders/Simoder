//! Real-retail verification of the compiled `0x40212004` pixel-cache transform.
//!
//! Set `SIMODER_RETAIL_APP_PACKAGE` to `.../SimCity_App.package` to run these tests. They locate
//! the verified sites in the actual retail payload and prove the transform rewrites exactly the
//! 740-byte `copyControlMapToHeightMap` slot, the `controlDecalPS` constants, and twelve
//! lot/overlay UV constants, leaving every other byte untouched.

mod surface_retail;

use simoder_d3d9::{
    ContourUvMode, RETAIL_COPY_CONTROL_INSTRUCTIONS, SurfaceResourceKind,
    patch_surface_shader_library, patch_terrain_lod_programs_for_f0_with_contour_mode,
    substitute_surface_resource,
};
use surface_retail::{
    be_u32, contains, custom_profiles, dbug_programs, decal_instruction_offset, diff_within,
    le_u32, lot_uv_definition_ranges, retail_package, retail_payload, surface_entries,
    terrain_vertex_control_mads,
};

const SLOT_SIZE: usize = 740;
const SLOT_BODY_START: usize = 168;

/// Walk the retail slot's comment chain and return the `CTAB` block range.
fn ctab_range(data: &[u8], slot_start: usize) -> std::ops::Range<usize> {
    let body = slot_start + 620;
    let mut cursor = slot_start + 4;
    while cursor + 4 <= body {
        let token = le_u32(data, cursor).expect("comment token");
        if token & 0xFFFF != 0xFFFE {
            panic!("malformed comment chain at {cursor}");
        }
        let step = 4 * (1 + (token >> 16) as usize);
        let end = cursor + step;
        if data.get(cursor + 4..cursor + 8) == Some(b"CTAB") {
            return cursor..end;
        }
        cursor = end;
    }
    panic!("no CTAB in retail pixel-cache slot at {slot_start}");
}

#[test]
fn retail_shader_library_ladder_rewrites_only_the_verified_sites() {
    let Some(package) = retail_package() else {
        return;
    };
    let shader_entries = surface_entries()
        .iter()
        .filter(|entry| entry.kind == SurfaceResourceKind::ShaderLibrary);
    for entry in shader_entries {
        let source = retail_payload(&package, entry);

        // Retail layout preconditions.
        let stock_hits: Vec<usize> = source
            .windows(RETAIL_COPY_CONTROL_INSTRUCTIONS.len())
            .enumerate()
            .filter(|(_, window)| *window == RETAIL_COPY_CONTROL_INSTRUCTIONS)
            .map(|(index, _)| index)
            .collect();
        assert_eq!(
            stock_hits.len(),
            1,
            "retail {:08X}:{:08X} must carry exactly one stock copy body",
            entry.group,
            entry.instance
        );
        let insn_at = stock_hits[0];
        let slot_start = insn_at + RETAIL_COPY_CONTROL_INSTRUCTIONS.len() - SLOT_SIZE;
        assert_eq!(
            be_u32(&source, slot_start - 4),
            Some(SLOT_SIZE as u32),
            "retail slot length for {:08X}:{:08X}",
            entry.group,
            entry.instance
        );
        assert_eq!(
            &source[slot_start..slot_start + 4],
            &[0x00, 0x03, 0xFF, 0xFF]
        );

        let decal = decal_instruction_offset(&source);
        assert_eq!(le_u32(&source, decal), Some(0x0500_0051));
        assert_eq!(
            &source[decal + 8..decal + 12],
            &(1.0_f32 / 2048.0).to_le_bytes()
        );
        assert_eq!(le_u32(&source, decal + 0x0C), Some(0.5_f32.to_bits()));
        assert_eq!(le_u32(&source, decal + 0x20), Some(0.5_f32.to_bits()));
        assert_eq!(le_u32(&source, decal + 0x98), Some(0xA000_0002));
        assert_eq!(le_u32(&source, decal + 0x14C), Some(0xA0AA_0003));

        let uv_defs = lot_uv_definition_ranges(&source);
        assert!(
            !uv_defs.is_empty(),
            "retail lot/UV programs must be present"
        );

        // Eighteen world-position control-map multipliers across the 21 marked vertex revisions;
        // six keep an unread component in the register the anchored `mad` reads, which is the only
        // in-place retarget a `vs_3_0` instruction can express (one constant register per
        // instruction).
        let vs_mads = terrain_vertex_control_mads(&source);
        assert_eq!(vs_mads.len(), 18, "retail control-map multiplier count");
        let retargeted: Vec<_> = vs_mads
            .iter()
            .filter(|mad| mad.spare_constant.is_some())
            .collect();
        assert_eq!(
            retargeted.len(),
            6,
            "retail in-place retargetable multiplier count"
        );

        for (profile, label) in custom_profiles() {
            let city = profile.side_meters();
            let patched = patch_surface_shader_library(&source, city).unwrap_or_else(|error| {
                panic!(
                    "{label} pixel-cache transform rejected retail {:08X}:{:08X}: {error}",
                    entry.group, entry.instance
                )
            });
            assert_eq!(
                patched.len(),
                source.len(),
                "{label} must not resize the payload"
            );

            // The 740-byte slot keeps its container magic, gains the CCM4 pad comment, preserves
            // the retail CTAB block, and receives the 4-tap RG-decode body.
            assert_eq!(
                &patched[slot_start..slot_start + 4],
                &source[slot_start..slot_start + 4],
                "{label} container magic"
            );
            assert_eq!(
                &patched[slot_start + 4..slot_start + 8],
                &0x0003_FFFE_u32.to_le_bytes(),
                "{label} pad comment token"
            );
            assert_eq!(
                &patched[slot_start + 8..slot_start + 12],
                b"CCM4",
                "{label} pad comment"
            );
            let ctab = ctab_range(&source, slot_start);
            assert_eq!(ctab.len(), 148, "retail CTAB block size");
            assert_eq!(
                &patched[slot_start + 20..slot_start + SLOT_BODY_START],
                &source[ctab],
                "{label} retail CTAB preserved"
            );
            assert_eq!(
                &patched[slot_start + SLOT_BODY_START..slot_start + SLOT_BODY_START + 4],
                &[0x51, 0x00, 0x00, 0x05],
                "{label} patched body header"
            );
            assert_eq!(
                &patched[slot_start + SLOT_SIZE - 4..slot_start + SLOT_SIZE],
                &[0xFF, 0xFF, 0x00, 0x00],
                "{label} patched body end"
            );
            assert!(
                !contains(&patched, &RETAIL_COPY_CONTROL_INSTRUCTIONS),
                "{label} stock copy body must be gone"
            );

            // controlDecalPS world-space constants.
            let inv_city = (1.0_f32 / city as f32).to_le_bytes();
            let half_city = ((city / 2) as f32).to_le_bytes();
            let decal_ranges = [
                decal + 8..decal + 12,
                decal + 0x20..decal + 0x24,
                decal + 0x98..decal + 0x9C,
                decal + 0x14C..decal + 0x150,
            ];
            assert_eq!(
                &patched[decal_ranges[0].clone()],
                &inv_city,
                "{label} decal 1/side"
            );
            assert_eq!(
                &patched[decal_ranges[1].clone()],
                &half_city,
                "{label} decal half extent"
            );
            assert_eq!(
                &patched[decal_ranges[2].clone()],
                &0xA055_0001_u32.to_le_bytes(),
                "{label} decal bias register"
            );
            assert_eq!(
                &patched[decal_ranges[3].clone()],
                &0xA000_0002_u32.to_le_bytes(),
                "{label} decal source register"
            );

            // Exactly twelve lot/overlay UV components move from 1/2048 to 1/city.
            let mut rewritten_uv_words = 0usize;
            for def in &uv_defs {
                for component in 0..4 {
                    let at = def.start + component * 4;
                    let before = le_u32(&source, at).expect("uv word");
                    let after = le_u32(&patched, at).expect("uv word");
                    if before != after {
                        assert_eq!(
                            before,
                            (1.0_f32 / 2048.0).to_bits(),
                            "{label} unexpected UV source constant at {at}"
                        );
                        assert_eq!(
                            after,
                            (1.0_f32 / city as f32).to_bits(),
                            "{label} unexpected UV target constant at {at}"
                        );
                        rewritten_uv_words += 1;
                    }
                }
            }
            assert_eq!(rewritten_uv_words, 12, "{label} lot/UV rewrite count");

            // The six in-place retargetable world-position multipliers read the profile scale from
            // their spare in-register `DEF` component; the shared `1 / 2048` `DEF` and every
            // page-local UV stay retail, and the twelve revisions without such a spare stay retail
            // (the `CreateVertexShaderCache` seam completes them with an inserted `def`).
            for mad in &retargeted {
                let constant = mad.spare_constant.expect("retargetable multiplier");
                assert_eq!(
                    le_u32(&source, mad.src1),
                    Some(mad.original_src1),
                    "{label} retail multiplier token at 0x{:08X}",
                    mad.src1
                );
                let retargeted_token = le_u32(&patched, mad.src1).expect("retargeted token");
                assert_eq!(
                    retargeted_token & 0x7000_0000,
                    0x2000_0000,
                    "{label} multiplier at 0x{:08X} must stay a constant source",
                    mad.src1
                );
                assert_ne!(
                    retargeted_token, mad.original_src1,
                    "{label} multiplier at 0x{:08X} must be retargeted",
                    mad.src1
                );
                assert_eq!(
                    le_u32(&source, constant),
                    Some(0.0_f32.to_bits()),
                    "{label} spare component at 0x{constant:08X} must start zeroed"
                );
                assert_eq!(
                    &patched[constant..constant + 4],
                    &inv_city,
                    "{label} spare component at 0x{constant:08X}"
                );
            }
            for mad in vs_mads.iter().filter(|mad| mad.spare_constant.is_none()) {
                assert_eq!(
                    le_u32(&patched, mad.src1),
                    Some(mad.original_src1),
                    "{label} no-spare multiplier at 0x{:08X} must stay retail",
                    mad.src1
                );
            }

            // Byte-exact outside the slot body, the four decal words, the UV definitions and the
            // six in-place retargeted vertex multipliers.
            let mut allowed = Vec::new();
            allowed.push(slot_start + 4..slot_start + SLOT_SIZE);
            allowed.extend(decal_ranges);
            allowed.extend(uv_defs.iter().cloned());
            for mad in &retargeted {
                allowed.push(mad.src1..mad.src1 + 4);
                allowed.push(
                    mad.spare_constant.expect("retargetable multiplier")
                        ..mad.spare_constant.expect("retargetable multiplier") + 4,
                );
            }
            let report = diff_within(&source, &patched, &allowed);
            assert!(
                report.outside.is_empty(),
                "{label} changed bytes outside the verified sites: {:?}",
                report.outside
            );
            assert!(report.changed > 0, "{label} transform must change bytes");
            eprintln!(
                "{label} pixel cache {:08X}:{:08X}: {} bytes changed",
                entry.group, entry.instance, report.changed
            );
        }
    }
}

#[test]
fn retail_shader_library_gateway_and_tamper_rejection() {
    let Some(package) = retail_package() else {
        return;
    };
    let (profile, label) = custom_profiles()[1];
    let city = profile.side_meters();
    for entry in surface_entries()
        .iter()
        .filter(|entry| entry.kind == SurfaceResourceKind::ShaderLibrary)
    {
        let source = retail_payload(&package, entry);
        let mut direct = patch_surface_shader_library(&source, city).unwrap();
        patch_terrain_lod_programs_for_f0_with_contour_mode(
            &mut direct,
            profile.f0_side(),
            ContourUvMode::RegionUvScaled,
        )
        .unwrap();
        let gated = substitute_surface_resource(entry, &source, &profile).unwrap();
        assert_eq!(gated, direct);

        // Unknown retail revision: the digest gate fails closed.
        let mut tampered = source.clone();
        let middle = tampered.len() / 2;
        tampered[middle] ^= 0xFF;
        let error = substitute_surface_resource(entry, &tampered, &profile).unwrap_err();
        assert!(
            error.contains("unsupported retail payload"),
            "{label} {error}"
        );

        // The vanilla 2048 m side is never substituted.
        let error = patch_surface_shader_library(&source, 2048).unwrap_err();
        assert!(error.contains("2048"), "{label} {error}");
        assert!(patch_surface_shader_library(&source, 1024).is_err());

        // A duplicated stock body is ambiguous and must be rejected.
        let mut duplicated = source.clone();
        duplicated.extend_from_slice(&RETAIL_COPY_CONTROL_INSTRUCTIONS);
        let error = patch_surface_shader_library(&duplicated, city).unwrap_err();
        assert!(error.contains("exactly one"), "{label} {error}");

        // Without the stock body there is no slot anchor.
        let mut missing = source.clone();
        let hit = missing
            .windows(RETAIL_COPY_CONTROL_INSTRUCTIONS.len())
            .position(|window| window == RETAIL_COPY_CONTROL_INSTRUCTIONS)
            .expect("stock body");
        missing[hit] ^= 0xFF;
        let error = patch_surface_shader_library(&missing, city).unwrap_err();
        assert!(
            error.contains("copyControlMapToHeightMap"),
            "{label} {error}"
        );
    }
}

/// The verified `DBUG` program families the transform anchors on exist in every quality instance.
#[test]
fn retail_pixel_cache_program_families_are_present() {
    let Some(package) = retail_package() else {
        return;
    };
    for entry in surface_entries()
        .iter()
        .filter(|entry| entry.kind == SurfaceResourceKind::ShaderLibrary)
    {
        let source = retail_payload(&package, entry);
        let programs = dbug_programs(&source);
        assert!(programs.len() > 100, "retail pixel cache has many programs");
        let control_decal = programs
            .iter()
            .filter(|program| contains(&source[program.comments.clone()], b"controlMapTex"))
            .count();
        assert_eq!(
            control_decal, 1,
            "quality {:08X} must have exactly one controlDecalPS program",
            entry.instance
        );
        assert!(!lot_uv_definition_ranges(&source).is_empty());
    }
}
