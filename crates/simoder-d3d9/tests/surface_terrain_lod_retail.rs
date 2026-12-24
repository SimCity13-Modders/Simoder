//! Real-retail verification of the r7 far-LOD terrain programs in the `0x40212004` lane.
//!
//! Set `SIMODER_RETAIL_APP_PACKAGE` to `.../SimCity_App.package` to run these tests. They prove the
//! four verified retail pixel-cache revisions carry exactly one fingerprint-matching region stamp
//! program and four structurally verified contour programs, that the transform emits the pinned r7
//! bodies for every quality instance, changes nothing outside the five rewritten programs, and
//! rejects an already-r7 payload instead of transforming it twice.

mod surface_retail;

use std::ops::Range;

use simoder_d3d9::{
    CONTOUR_PROGRAMS_PER_QUALITY, CityDimensionProfile, ContourUvMode, R7_STAMP_BODY,
    R7_STAMP_FNV1A64, RETAIL_CONTOUR_FNV1A64, RETAIL_STAMP_FNV1A64, SHADER_LIBRARY_GROUP_ID,
    SurfaceResourceEntry, SurfaceResourceKind, TerrainLodProgramRevision, fnv1a64,
    patch_surface_shader_library, patch_terrain_lod_programs,
    patch_terrain_lod_programs_for_f0_with_contour_mode, substitute_surface_resource,
    terrain_lod_program_revision, verify_surface_source_digest,
};
use surface_retail::{
    custom_profiles, diff_within, retail_package, retail_payload, surface_entries,
};

/// FNV-1a64 of the emitted r7 contour body for each verified retail variant, in scan order.
///
/// The retail payload carries four contour variants per quality instance (quality 0: the first
/// four rows, qualities 1–3: the second four). The values were derived by applying the merged
/// upstream algorithm (`Simoder-OpenSCP` `844461a6`
/// `crates/sc-map/src/native_8k/dataview.rs::patch`) to the local retail streams and are pinned
/// here as a regression signal for every emitted body byte.
const R7_CONTOUR_BODY_FNV1A64: [[u64; 4]; 4] = [
    [
        0x4E22_64CF_2CC9_471E,
        0xD060_D5BA_4223_D65B,
        0xF03A_9B1F_8F06_C796,
        0x7DE1_BA27_8186_1602,
    ],
    [
        0x2F99_EA0F_0145_5191,
        0x4524_0DBA_8D30_3FD5,
        0x53BD_AD7B_0BC5_EE4C,
        0x286D_55F5_43E8_C270,
    ],
    [
        0x2F99_EA0F_0145_5191,
        0x4524_0DBA_8D30_3FD5,
        0x53BD_AD7B_0BC5_EE4C,
        0x286D_55F5_43E8_C270,
    ],
    [
        0x2F99_EA0F_0145_5191,
        0x4524_0DBA_8D30_3FD5,
        0x53BD_AD7B_0BC5_EE4C,
        0x286D_55F5_43E8_C270,
    ],
];

/// Container framing of one compiled program in a retail pixel cache.
struct Program {
    start: usize,
    end: usize,
    ctab: Range<usize>,
    instructions: usize,
}

impl Program {
    /// Program container bytes (version token + comment chain + instructions).
    fn range(&self) -> Range<usize> {
        self.start..self.end
    }

    /// Instruction stream bytes, terminator included.
    fn body<'a>(&self, data: &'a [u8]) -> &'a [u8] {
        &data[self.instructions..self.end]
    }
}

fn word(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(data[at..at + 4].try_into().unwrap())
}

fn has(data: &[u8], needle: &[u8]) -> bool {
    data.windows(needle.len()).any(|window| window == needle)
}

/// Scan a retail pixel cache exactly the way the transform does.
fn scan(data: &[u8]) -> Vec<Program> {
    let mut programs = Vec::new();
    let mut cursor = 0usize;
    while let Some(relative) = data[cursor..]
        .windows(6)
        .position(|window| window == [0x00, 0x03, 0xFF, 0xFF, 0xFE, 0xFF])
    {
        let start = cursor + relative;
        let mut at = start + 4;
        let mut ctab = None;
        while word(data, at) & 0xFFFF == 0xFFFE {
            let step = 4 * (1 + (word(data, at) >> 16) as usize);
            if data.get(at + 4..at + 8) == Some(b"CTAB") {
                ctab = Some(at..at + step);
            }
            at += step;
        }
        let mut end = at;
        loop {
            let op = word(data, end);
            if op == 0xFFFF {
                end += 4;
                break;
            }
            let opcode = op & 0xFFFF;
            let length = ((op >> 24) & 15) as usize;
            let zero_operand = matches!(opcode, 0 | 0x1C | 0x1D | 0x27 | 0x2A | 0x2B | 0x2C);
            assert!(
                length > 0 || zero_operand,
                "invalid retail instruction at {end}"
            );
            end += (1 + length) * 4;
            assert!(end <= data.len(), "retail instruction overrun at {end}");
        }
        if let Some(ctab) = ctab {
            programs.push(Program {
                start,
                end,
                ctab,
                instructions: at,
            });
        }
        cursor = end;
    }
    programs
}

fn is_stamp(data: &[u8], program: &Program) -> bool {
    let ctab = &data[program.ctab.clone()];
    has(ctab, b"blitInfo\0")
        && has(ctab, b"controlMap\0")
        && has(ctab, b"srcMap\0")
        && has(ctab, b"renderTargetInfo0\0")
}

fn is_contour(data: &[u8], program: &Program) -> bool {
    let ctab = &data[program.ctab.clone()];
    has(&data[program.start..program.instructions], b"contourMap\0")
        && has(ctab, b"contourInfo\0")
        && has(ctab, b"mTextureSize\0")
}

fn digest_hex(bytes: &[u8]) -> String {
    use simoder_core::{Digest, Sha256};
    simoder_core::hex::encode(Sha256::digest(bytes))
}

fn fabricated_entry(digest: &str) -> SurfaceResourceEntry {
    let digest: &'static str = Box::leak(digest.to_string().into_boxed_str());
    let accepted: &'static [&'static str] = Box::leak(vec![digest].into_boxed_slice());
    SurfaceResourceEntry {
        group: SHADER_LIBRARY_GROUP_ID,
        instance: 0,
        kind: SurfaceResourceKind::ShaderLibrary,
        accepted_source_sha256: accepted,
    }
}

#[test]
fn retail_r7_programs_are_emitted_byte_exactly_and_nothing_else_changes() {
    let Some(package) = retail_package() else {
        return;
    };
    let mut seen_stamp = 0usize;
    for entry in surface_entries()
        .iter()
        .filter(|entry| entry.kind == SurfaceResourceKind::ShaderLibrary)
    {
        let source = retail_payload(&package, entry);
        verify_surface_source_digest(entry, &source).unwrap_or_else(|error| {
            panic!(
                "retail {:08X}:{:08X} is not a pinned revision: {error}",
                entry.group, entry.instance
            )
        });

        let before = scan(&source);
        let stamps: Vec<&Program> = before
            .iter()
            .filter(|program| is_stamp(&source, program))
            .collect();
        let contours: Vec<&Program> = before
            .iter()
            .filter(|program| is_contour(&source, program))
            .collect();
        assert_eq!(
            stamps.len(),
            1,
            "retail stamp count for quality {}",
            entry.instance
        );
        assert_eq!(
            contours.len(),
            CONTOUR_PROGRAMS_PER_QUALITY,
            "retail contour count for quality {}",
            entry.instance
        );
        assert_eq!(
            fnv1a64(stamps[0].body(&source)),
            RETAIL_STAMP_FNV1A64,
            "retail stamp fingerprint for quality {}",
            entry.instance
        );
        for contour in &contours {
            assert!(
                RETAIL_CONTOUR_FNV1A64.contains(&fnv1a64(contour.body(&source))),
                "unverified retail contour stream for quality {}",
                entry.instance
            );
        }
        assert_eq!(
            terrain_lod_program_revision(&source).unwrap(),
            TerrainLodProgramRevision::Retail
        );

        let mut patched = source.clone();
        patch_terrain_lod_programs(&mut patched).unwrap_or_else(|error| {
            panic!(
                "r7 transform rejected retail quality {}: {error}",
                entry.instance
            )
        });
        assert_eq!(
            patched.len(),
            source.len(),
            "quality {} must not resize",
            entry.instance
        );
        let after = scan(&patched);
        let stamp = after
            .iter()
            .find(|program| is_stamp(&patched, program))
            .expect("patched stamp");
        assert_eq!(
            fnv1a64(stamp.body(&patched)),
            R7_STAMP_FNV1A64,
            "emitted stamp fingerprint for quality {}",
            entry.instance
        );
        let r7_stamp_bytes: Vec<u8> = R7_STAMP_BODY
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .collect();
        assert_eq!(
            stamp.body(&patched),
            r7_stamp_bytes.as_slice(),
            "emitted stamp body for quality {}",
            entry.instance
        );
        assert_eq!(
            &patched[stamp.start + 4..stamp.start + 4 + stamps[0].ctab.len()],
            &source[stamps[0].ctab.clone()],
            "stamp CTAB preserved for quality {}",
            entry.instance
        );

        let emitted: Vec<&Program> = after
            .iter()
            .filter(|program| is_contour(&patched, program))
            .collect();
        assert_eq!(emitted.len(), CONTOUR_PROGRAMS_PER_QUALITY);
        for (index, program) in emitted.iter().enumerate() {
            assert_eq!(
                fnv1a64(program.body(&patched)),
                R7_CONTOUR_BODY_FNV1A64[entry.instance as usize][index],
                "emitted contour {index} body for quality {}",
                entry.instance
            );
            assert_eq!(
                &patched[program.start + 4..program.start + 4 + contours[index].ctab.len()],
                &source[contours[index].ctab.clone()],
                "contour {index} CTAB preserved for quality {}",
                entry.instance
            );
        }

        // Nothing outside the five rewritten programs changes.
        let mut allowed: Vec<Range<usize>> = Vec::new();
        allowed.push(stamp.range());
        allowed.extend(emitted.iter().map(|program| program.range()));
        let report = diff_within(&source, &patched, &allowed);
        assert!(
            report.outside.is_empty(),
            "quality {} changed bytes outside the r7 programs: {:?}",
            entry.instance,
            report.outside
        );
        assert!(report.changed > 0);
        eprintln!(
            "quality {} r7 programs: {} bytes rewritten",
            entry.instance, report.changed
        );

        // The patched payload is classified as r7 and rejected on a second attempt.
        assert_eq!(
            terrain_lod_program_revision(&patched).unwrap(),
            TerrainLodProgramRevision::R7
        );
        let error = patch_terrain_lod_programs(&mut patched.clone()).unwrap_err();
        assert!(
            error.contains("already carries the r7 terrain-LOD programs"),
            "quality {} double patch: {error}",
            entry.instance
        );

        // The live `REGION_UV`-mounted contour mode preserves the retail UV instruction and is
        // recognized as r7, so either mode is rejected on a second transform.
        let mut region_scaled = source.clone();
        patch_terrain_lod_programs_for_f0_with_contour_mode(
            &mut region_scaled,
            1024,
            ContourUvMode::RegionUvScaled,
        )
        .unwrap_or_else(|error| {
            panic!(
                "RegionUvScaled r7 transform rejected retail quality {}: {error}",
                entry.instance
            )
        });
        assert_ne!(
            region_scaled, patched,
            "quality {} RegionUvScaled must differ from the RetailVertexUv fallback",
            entry.instance
        );
        assert_eq!(
            terrain_lod_program_revision(&region_scaled).unwrap(),
            TerrainLodProgramRevision::R7
        );
        let error = patch_terrain_lod_programs(&mut region_scaled.clone()).unwrap_err();
        assert!(
            error.contains("already carries the r7 terrain-LOD programs"),
            "quality {} RegionUvScaled double patch: {error}",
            entry.instance
        );

        // Gateway: the custom profile accepts the retail payload and composes both passes.
        let (profile, _label) = custom_profiles()[1];
        let gated = substitute_surface_resource(entry, &source, &profile).unwrap();
        let mut direct = patch_surface_shader_library(&source, profile.side_meters()).unwrap();
        patch_terrain_lod_programs_for_f0_with_contour_mode(
            &mut direct,
            profile.f0_side(),
            ContourUvMode::RegionUvScaled,
        )
        .unwrap();
        assert_eq!(
            gated, direct,
            "quality {} gateway composition",
            entry.instance
        );

        // The vanilla 2048 m mount never substitutes the pixel cache.
        assert!(
            substitute_surface_resource(entry, &source, &CityDimensionProfile::vanilla()).is_err()
        );

        // An r7 payload is detected before the digest gate and never transformed twice.
        let error = substitute_surface_resource(
            &fabricated_entry(&digest_hex(&patched)),
            &patched,
            &profile,
        )
        .unwrap_err();
        assert!(
            error.contains("already carries the r7 terrain-LOD programs"),
            "quality {} gateway double patch: {error}",
            entry.instance
        );
        seen_stamp += 1;
    }
    assert_eq!(seen_stamp, 4, "every quality instance was rewritten");
}
