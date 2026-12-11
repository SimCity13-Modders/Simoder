//! Offline proof of the digest-pinned compiled `0x0469A3F7` surface lane.
//!
//! Fixtures are synthetic but structurally exact: they reproduce the retail record framing the
//! transform locates (big-endian `u32`-prefixed RenderScript target names, the 740-byte pixel-cache
//! slot with its `CTAB` comment, and `DBUG` shader programs with `controlDecalPS`/`heightMapUV`
//! constants). No game installation is required.

use simoder_core::{Digest, Sha256};
use simoder_d3d9::{
    AUTHORED_RENDERSCRIPT_GROUP_ID, CityDimensionProfile, RETAIL_COPY_CONTROL_INSTRUCTIONS,
    RUNTIME_RENDERSCRIPT_GROUP_ID, SHADER_LIBRARY_GROUP_ID, SURFACE_RESOURCE_ENTRIES,
    SurfaceResourceEntry, SurfaceResourceKind, patch_surface_renderscript,
    patch_surface_shader_library, substitute_surface_resource, surface_resource_entry,
    validate_render_target_strides, verify_surface_source_digest,
};

fn sha256_hex(bytes: &[u8]) -> String {
    simoder_core::hex::encode(Sha256::digest(bytes))
}

// ---------------------------------------------------------------------------------------------
// Compiled RenderScript fixture (`0x40212005` / `0x40212015`).
// ---------------------------------------------------------------------------------------------

const CONTROL_MAP_SAMPLER_PASS: &[u8] = b"bindCurrentHeightMapAsTarget";

/// Retail `s14` sampler state: `s14`, address mode `1`, LINEAR/LINEAR/LINEAR filters.
const RETAIL_LINEAR_S14: [u8; 20] = [
    0x00, 0x00, 0x00, 0x0E, 0x01, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00,
    0x02, 0x00, 0x00, 0x00,
];

/// The seventeen named render targets in upstream table order.
const RENDER_TARGETS: [&str; 17] = [
    "combinedEcoMapRT",
    "combinedContourMapRT",
    "controlMapRT",
    "controlMapRT2",
    "controlMapDepth",
    "controlMap4Cpu",
    "controlMapRT_Mip1",
    "controlMapRT_Mip2",
    "controlMapRT_Mip3",
    "controlMapRT_Mip4",
    "controlMapRT_Mip5",
    "controlMapDepth_Mip1",
    "controlMapDepth_Mip2",
    "controlMapDepth_Mip3",
    "grassXYNormalRT",
    "grassXYColorRT",
    "regionCityRoads",
];

struct RenderScriptFixture {
    bytes: Vec<u8>,
    /// `(target name, offset of its big-endian width word)` in the fixture.
    targets: Vec<(&'static str, usize)>,
    /// Offset of the retail `s14` sampler state.
    s14_at: usize,
}

fn push_render_target(bytes: &mut Vec<u8>, name: &[u8], width: u32) -> usize {
    bytes.extend_from_slice(&(name.len() as u32).to_be_bytes());
    bytes.extend_from_slice(name);
    bytes.extend_from_slice(&[0xCC; 16]);
    let width_at = bytes.len();
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&width.to_be_bytes());
    width_at
}

fn renderscript_fixture(skip: Option<&str>) -> RenderScriptFixture {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&[0xAA; 12]);
    let s14_at = bytes.len();
    bytes.extend_from_slice(&RETAIL_LINEAR_S14);
    bytes.extend_from_slice(&[0xBB; 18]);
    bytes.extend_from_slice(&(CONTROL_MAP_SAMPLER_PASS.len() as u32).to_be_bytes());
    bytes.extend_from_slice(CONTROL_MAP_SAMPLER_PASS);
    let mut targets = Vec::new();
    for name in RENDER_TARGETS {
        if skip == Some(name) {
            continue;
        }
        let width_at = push_render_target(&mut bytes, name.as_bytes(), 512);
        targets.push((name, width_at));
    }
    RenderScriptFixture {
        bytes,
        targets,
        s14_at,
    }
}

fn expected_render_target_side(name: &str, eco: u32, control: u32) -> u32 {
    match name {
        "combinedEcoMapRT" | "combinedContourMapRT" => eco,
        "controlMapRT" | "controlMapRT2" | "controlMapDepth" | "controlMap4Cpu" => control,
        "controlMapRT_Mip1" | "controlMapDepth_Mip1" => control / 2,
        "controlMapRT_Mip2" | "controlMapDepth_Mip2" => control / 4,
        "controlMapRT_Mip3" | "controlMapDepth_Mip3" => control / 8,
        "controlMapRT_Mip4" => control / 16,
        "controlMapRT_Mip5" => control / 32,
        "grassXYNormalRT" | "grassXYColorRT" => 1024,
        "regionCityRoads" => 2048,
        other => panic!("unexpected render target '{other}'"),
    }
}

#[test]
fn render_script_table_maps_every_named_target_to_the_profile_dimensions() {
    for (side, eco, f0, physics, control) in [
        (4096_u32, 256_u32, 512_u32, 512_u32, 2048_u32),
        (8192, 512, 1024, 512, 2048),
        (32_768, 512, 4096, 1024, 4096),
    ] {
        let fixture = renderscript_fixture(None);
        let profile = CityDimensionProfile::new(side, eco, f0, physics, control).unwrap();
        let patched = patch_surface_renderscript(&fixture.bytes, &profile).unwrap();
        assert_eq!(patched.len(), fixture.bytes.len(), "{side} m length");

        for (name, width_at) in &fixture.targets {
            let expected = expected_render_target_side(name, eco, control);
            assert_eq!(
                &patched[*width_at..*width_at + 4],
                &expected.to_be_bytes(),
                "{side} m width of {name}"
            );
            assert_eq!(
                &patched[*width_at + 4..*width_at + 8],
                &expected.to_be_bytes(),
                "{side} m height of {name}"
            );
        }

        // The four plain control-map entries are exactly the records `UpdatePhysicsMap` reads.
        for name in ["controlMapRT", "controlMapRT2", "controlMapDepth", "controlMap4Cpu"] {
            let (_, width_at) = fixture
                .targets
                .iter()
                .find(|(target, _)| *target == name)
                .unwrap_or_else(|| panic!("fixture target {name}"));
            assert_eq!(
                &patched[*width_at..*width_at + 4],
                &control.to_be_bytes(),
                "{name} under {side} m"
            );
        }

        // `s14` filters become D3DTEXF_POINT (1, 1, 1).
        let filters = fixture.s14_at + 8;
        assert_eq!(
            &patched[filters..filters + 12],
            &[1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0],
            "{side} m s14 filters"
        );

        // Byte-exact: nothing outside the dimension words and the sampler filters may change.
        let mut expected = fixture.bytes.clone();
        for (name, width_at) in &fixture.targets {
            let expected_side = expected_render_target_side(name, eco, control);
            let mut words = [0_u8; 8];
            words[0..4].copy_from_slice(&expected_side.to_be_bytes());
            words[4..8].copy_from_slice(&expected_side.to_be_bytes());
            expected[*width_at..*width_at + 8].copy_from_slice(&words);
        }
        expected[filters..filters + 12].copy_from_slice(&[1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0]);
        assert_eq!(patched, expected, "{side} m patched image");
    }
}

#[test]
fn render_script_stride_validation_accepts_integer_control_to_physics_ratios_only() {
    let fixture = renderscript_fixture(None);
    let profile = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap();
    let patched = patch_surface_renderscript(&fixture.bytes, &profile).unwrap();
    for physics_side in [256_u32, 512, 1024] {
        validate_render_target_strides(&patched, physics_side).unwrap();
    }
    assert!(validate_render_target_strides(&patched, 0).is_err());
    assert!(
        validate_render_target_strides(&patched, 4096).is_err(),
        "a 2048-wide control map cannot serve a 4096 physics grid"
    );

    // A non-square or below-physics control map must be rejected.
    let mut corrupted = patched.clone();
    let (_, width_at) = fixture
        .targets
        .iter()
        .find(|(name, _)| *name == "controlMap4Cpu")
        .unwrap();
    corrupted[*width_at..*width_at + 4].copy_from_slice(&1000_u32.to_be_bytes());
    assert!(validate_render_target_strides(&corrupted, 512).is_err());
}

#[test]
fn render_script_fails_closed_on_ambiguous_missing_or_retail_sampler_state() {
    let fixture = renderscript_fixture(None);

    // Duplicate target name: the unique-name precondition is violated.
    let mut duplicated = fixture.bytes.clone();
    push_render_target(&mut duplicated, b"controlMapRT", 512);
    let profile = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap();
    let error = patch_surface_renderscript(&duplicated, &profile).unwrap_err();
    assert!(error.contains("ambiguous"), "{error}");

    // Missing target name: no render-target record to rewrite.
    let incomplete = renderscript_fixture(Some("grassXYColorRT"));
    let error = patch_surface_renderscript(&incomplete.bytes, &profile).unwrap_err();
    assert!(error.contains("render target"), "{error}");

    // Unexpected sampler state: retail LINEAR was already replaced by something else.
    let mut altered_sampler = fixture.bytes.clone();
    altered_sampler[fixture.s14_at + 8] = 0x03;
    let error = patch_surface_renderscript(&altered_sampler, &profile).unwrap_err();
    assert!(error.contains("controlMapSampler"), "{error}");

    // The vanilla 2048 m profile must never be substituted.
    let error = patch_surface_renderscript(&fixture.bytes, &CityDimensionProfile::vanilla())
        .unwrap_err();
    assert!(error.contains("vanilla 2048 m"), "{error}");
}

// ---------------------------------------------------------------------------------------------
// Compiled pixel-shader cache fixture (`0x40212004`).
// ---------------------------------------------------------------------------------------------

/// Offset of the 740-byte pixel-cache slot: 64 bytes of prefix plus its big-endian length word.
const SLOT_START: usize = 68;

struct ShaderLibraryFixture {
    bytes: Vec<u8>,
    decal_instructions_at: usize,
    uv_instructions_at: Vec<usize>,
}

fn push_dbprogram(bytes: &mut Vec<u8>, comment: &[u8], instructions: &[u8]) -> usize {
    assert_eq!(comment.len() % 4, 0, "comment payload must DWORD align");
    bytes.extend_from_slice(&[0x00, 0x03, 0xFF, 0xFF]);
    bytes.extend_from_slice(&0x0003_FFFE_u32.to_le_bytes());
    bytes.extend_from_slice(b"DBUG\0\0\0\0\0\0\0\0");
    let token = (((comment.len() / 4) as u32) << 16) | 0xFFFE;
    bytes.extend_from_slice(&token.to_le_bytes());
    bytes.extend_from_slice(comment);
    let instructions_at = bytes.len();
    bytes.extend_from_slice(instructions);
    instructions_at
}

fn decal_instructions() -> Vec<u8> {
    let mut instructions = vec![0_u8; 0x150];
    instructions[0..4].copy_from_slice(&0x0500_0051_u32.to_le_bytes());
    instructions[4..8].copy_from_slice(&0xA00F_0001_u32.to_le_bytes());
    instructions[8..12].copy_from_slice(&(1.0_f32 / 2048.0).to_le_bytes());
    instructions[0x0C..0x10].copy_from_slice(&0.5_f32.to_le_bytes());
    instructions[0x20..0x24].copy_from_slice(&0.5_f32.to_le_bytes());
    instructions[0x98..0x9C].copy_from_slice(&0xA000_0002_u32.to_le_bytes());
    instructions[0x14C..0x150].copy_from_slice(&0xA0AA_0003_u32.to_le_bytes());
    instructions
}

fn lot_uv_instructions() -> Vec<u8> {
    let mut instructions = vec![0_u8; 24];
    instructions[0..4].copy_from_slice(&0x0500_0051_u32.to_le_bytes());
    for component in 0..4 {
        let at = 8 + component * 4;
        instructions[at..at + 4].copy_from_slice(&(1.0_f32 / 2048.0).to_le_bytes());
    }
    instructions
}

fn shader_library_fixture(uv_programs: usize) -> ShaderLibraryFixture {
    let mut bytes = vec![0_u8; SLOT_START - 4];
    bytes.extend_from_slice(&740_u32.to_be_bytes());

    let mut slot = Vec::with_capacity(740);
    slot.extend_from_slice(&[0x00, 0x03, 0xFF, 0xFF]);
    slot.extend_from_slice(&0x0003_FFFE_u32.to_le_bytes());
    slot.extend_from_slice(b"CCM4\0\0\0\0\0\0\0\0");
    let mut ctab = Vec::with_capacity(148);
    ctab.extend_from_slice(&0x0024_FFFE_u32.to_le_bytes());
    ctab.extend_from_slice(b"CTAB");
    ctab.extend(std::iter::repeat_n(0x5A_u8, 140));
    assert_eq!(ctab.len(), 148);
    slot.extend_from_slice(&ctab);
    slot.extend_from_slice(&0x0070_FFFE_u32.to_le_bytes());
    slot.extend(std::iter::repeat_n(0x00_u8, 448));
    slot.extend_from_slice(&RETAIL_COPY_CONTROL_INSTRUCTIONS);
    assert_eq!(slot.len(), 740);
    bytes.extend_from_slice(&slot);

    let decal_instructions_at = push_dbprogram(
        &mut bytes,
        b"controlMapTex cameraToWorld\0\0\0\0\0",
        &decal_instructions(),
    );
    let mut uv_instructions_at = Vec::new();
    for _ in 0..uv_programs {
        uv_instructions_at.push(push_dbprogram(
            &mut bytes,
            b"heightMapUV\0",
            &lot_uv_instructions(),
        ));
    }
    ShaderLibraryFixture {
        bytes,
        decal_instructions_at,
        uv_instructions_at,
    }
}

#[test]
fn shader_library_patch_is_byte_exact_for_the_slot_decal_and_twelve_uv_sites() {
    let fixture = shader_library_fixture(3);
    let patched = patch_surface_shader_library(&fixture.bytes, 8192).unwrap();
    assert_eq!(patched.len(), fixture.bytes.len());

    // The retail 740-byte slot keeps its container header, `CCM4` pad comment, and `CTAB`, and
    // receives the 572-byte 4-tap body in its last 572 bytes.
    let slot = SLOT_START..SLOT_START + 740;
    assert_eq!(&patched[slot.start..slot.start + 4], &[0x00, 0x03, 0xFF, 0xFF]);
    assert_eq!(
        &patched[slot.start + 4..slot.start + 8],
        &0x0003_FFFE_u32.to_le_bytes()
    );
    assert_eq!(&patched[slot.start + 8..slot.start + 12], b"CCM4");
    assert_eq!(
        &patched[slot.start + 20..slot.start + 168],
        &fixture.bytes[slot.start + 20..slot.start + 168],
        "retail CTAB is preserved verbatim"
    );
    let body = slot.start + 168;
    assert_eq!(slot.end - body, 572);
    assert_eq!(&patched[body..body + 4], &[0x51, 0x00, 0x00, 0x05]);
    assert_eq!(&patched[slot.end - 4..slot.end], &[0xFF, 0xFF, 0x00, 0x00]);
    assert_ne!(
        &patched[body..slot.end],
        &fixture.bytes[body..slot.end],
        "the stock body must be replaced"
    );

    // `controlDecalPS`: world-to-UV 1/8192, clip half-extent 4096, bias register swap.
    let decal = fixture.decal_instructions_at;
    assert_eq!(
        &patched[decal + 8..decal + 12],
        &(1.0_f32 / 8192.0).to_le_bytes()
    );
    assert_eq!(&patched[decal + 0x20..decal + 0x24], &4096.0_f32.to_le_bytes());
    assert_eq!(&patched[decal + 0x98..decal + 0x9C], &0xA055_0001_u32.to_le_bytes());
    assert_eq!(&patched[decal + 0x14C..decal + 0x150], &0xA000_0002_u32.to_le_bytes());
    assert_eq!(&patched[decal..decal + 8], &fixture.bytes[decal..decal + 8]);

    // Twelve lot/overlay/selection `heightMapUV`/`topDownUV` constants become 1/8192.
    for at in &fixture.uv_instructions_at {
        for component in 0..4 {
            let word = at + 8 + component * 4;
            assert_eq!(
                &patched[word..word + 4],
                &(1.0_f32 / 8192.0).to_le_bytes(),
                "UV constant at {word}"
            );
        }
        assert_eq!(&patched[*at..*at + 8], &fixture.bytes[*at..*at + 8]);
    }

    // Byte-exact outside the intentional substitutions.
    let mut replaced = Vec::new();
    replaced.extend([
        body..slot.end,
        decal + 8..decal + 12,
        decal + 0x20..decal + 0x24,
        decal + 0x98..decal + 0x9C,
        decal + 0x14C..decal + 0x150,
    ]);
    for at in &fixture.uv_instructions_at {
        replaced.push(*at + 8..*at + 24);
    }
    for (index, byte) in patched.iter().enumerate() {
        if replaced.iter().any(|range| range.contains(&index)) {
            continue;
        }
        assert_eq!(
            *byte, fixture.bytes[index],
            "unexpected change at byte {index}"
        );
    }
}

#[test]
fn shader_library_patch_fails_closed_on_counts_and_revisions() {
    let fixture = shader_library_fixture(3);
    let custom = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap();

    // The vanilla 2048 m mount must never be substituted.
    let error = patch_surface_shader_library(&fixture.bytes, 2048).unwrap_err();
    assert!(error.contains("2048"), "{error}");

    // Exactly twelve UV constants are required; eight must be rejected.
    let short = shader_library_fixture(2);
    let error = patch_surface_shader_library(&short.bytes, 8192).unwrap_err();
    assert!(error.contains("lot_uv=8"), "{error}");

    // A duplicated retail body makes the anchor ambiguous instead of picking one silently.
    let mut duplicated = fixture.bytes.clone();
    duplicated.extend_from_slice(&RETAIL_COPY_CONTROL_INSTRUCTIONS);
    let error = patch_surface_shader_library(&duplicated, 8192).unwrap_err();
    assert!(error.contains("exactly one"), "{error}");

    // The whole gateway refuses a payload that is not a pinned retail revision.
    let entry = SURFACE_RESOURCE_ENTRIES
        .iter()
        .find(|entry| entry.group == SHADER_LIBRARY_GROUP_ID)
        .expect("shader-library table entry");
    let error = substitute_surface_resource(entry, &fixture.bytes, &custom).unwrap_err();
    assert!(error.contains("unsupported retail payload"), "{error}");
}

// ---------------------------------------------------------------------------------------------
// Table mapping and digest pinning.
// ---------------------------------------------------------------------------------------------

fn fabricated_entry(kind: SurfaceResourceKind, digest: &str) -> SurfaceResourceEntry {
    let digest: &'static str = Box::leak(digest.to_string().into_boxed_str());
    let accepted: &'static [&'static str] = Box::leak(vec![digest].into_boxed_slice());
    SurfaceResourceEntry {
        group: kind.group(),
        instance: 0,
        kind,
        accepted_source_sha256: accepted,
    }
}

#[test]
fn surface_entry_table_maps_the_four_quality_instances_for_each_named_group() {
    assert_eq!(SURFACE_RESOURCE_ENTRIES.len(), 12);
    for (group, kind) in [
        (RUNTIME_RENDERSCRIPT_GROUP_ID, SurfaceResourceKind::RuntimeRenderScript),
        (AUTHORED_RENDERSCRIPT_GROUP_ID, SurfaceResourceKind::AuthoredRenderScript),
        (SHADER_LIBRARY_GROUP_ID, SurfaceResourceKind::ShaderLibrary),
    ] {
        let family: Vec<_> = SURFACE_RESOURCE_ENTRIES
            .iter()
            .filter(|entry| entry.group == group)
            .collect();
        assert_eq!(family.len(), 4, "{group:08X} has four quality instances");
        for (instance, entry) in family.iter().enumerate() {
            assert_eq!(entry.instance, instance as u32);
            assert_eq!(entry.kind, kind);
            assert!(!entry.accepted_source_sha256.is_empty());
            assert!(
                entry
                    .accepted_source_sha256
                    .iter()
                    .all(|digest| digest.len() == 64
                        && digest.bytes().all(|byte| byte.is_ascii_hexdigit())),
                "pinned digests must be 64-character hex"
            );
            let resolved = surface_resource_entry(
                simoder_d3d9::SURFACE_RENDERSCRIPT_TYPE_ID,
                group,
                instance as u32,
            )
            .expect("table entry resolves");
            assert_eq!(resolved, *entry);
        }
    }

    // Unknown type, unknown group, and out-of-range instance are not substituted.
    assert!(surface_resource_entry(0x1234_5678, RUNTIME_RENDERSCRIPT_GROUP_ID, 0).is_none());
    assert!(surface_resource_entry(simoder_d3d9::SURFACE_RENDERSCRIPT_TYPE_ID, 0x4021_2002, 0).is_none());
    assert!(surface_resource_entry(simoder_d3d9::SURFACE_RENDERSCRIPT_TYPE_ID, RUNTIME_RENDERSCRIPT_GROUP_ID, 4).is_none());
}

#[test]
fn surface_entry_table_pins_the_retail_digests_including_the_four_shader_rows() {
    let runtime: Vec<_> = SURFACE_RESOURCE_ENTRIES
        .iter()
        .filter(|entry| entry.group == RUNTIME_RENDERSCRIPT_GROUP_ID)
        .collect();
    assert_eq!(
        runtime[0].accepted_source_sha256,
        &["5fa00d7cb68eb74f2050363960b093b384a4638ad4bf0f074965a25f9fd2d6ae"]
    );
    for entry in &runtime[1..] {
        assert_eq!(
            entry.accepted_source_sha256,
            &["a86d923ac6e41762cd7b49924fe4a680ad6679c006b1e4ae1071a80056813c6a"]
        );
    }

    let authored: Vec<_> = SURFACE_RESOURCE_ENTRIES
        .iter()
        .filter(|entry| entry.group == AUTHORED_RENDERSCRIPT_GROUP_ID)
        .collect();
    assert_eq!(
        authored[0].accepted_source_sha256,
        &["ea6b9c63784c78d14afc3973ab2aa0c2e3a097d8954f503ee2b47132a52539cc"]
    );
    for entry in &authored[1..] {
        assert_eq!(
            entry.accepted_source_sha256,
            &["0775f180d8b0d83e3b5861f6c68b58c4719e712e3e4fce9acd815dfa0b82d9a9"]
        );
    }

    let shader_rows: [&[&str]; 4] = [
        &["eaab68aac08119bb9855024a81970e8899b3f4dd812e6ab6bf602fdbace01657", "0a1cf385ec92c330403d32d839f827f77c354dc93136ea9cfb68cfcf710929bf"],
        &["bb13caf3f9689f8aa233bab86fd5781b0bb9ca42ac3a727a1edbcc0862290f72", "502c766e96d6a76830dbc746c33c1cba5ca1f88bccecce872eae21cba04f6a54"],
        &["035809139022ad4ce9b023e7179c1e6659ab12dabd6de217546b5b9442c636cb", "3d565acad079919876f3cd13ca94c6aac2d800fa23f6297b1595e0b6eebb3ead"],
        &["a2ae3db91b1a52320b76458eb975aeb46c430e5b7975711204d0fc1d451aab4c", "d92f85f4904609e63acd4b3d190e1096a84f7ae9539c0de801b0f1a5505f2ebe"],
    ];
    let library: Vec<_> = SURFACE_RESOURCE_ENTRIES
        .iter()
        .filter(|entry| entry.group == SHADER_LIBRARY_GROUP_ID)
        .collect();
    assert_eq!(library.len(), 4);
    for (row, entry) in shader_rows.iter().zip(&library) {
        assert_eq!(entry.accepted_source_sha256, *row);
    }
}

#[test]
fn digest_pin_accepts_a_pinned_revision_and_rejects_everything_else() {
    let source = b"pinned-synthetic-retail-payload";
    let entry = fabricated_entry(SurfaceResourceKind::RuntimeRenderScript, &sha256_hex(source));
    verify_surface_source_digest(&entry, source).unwrap();
    let error = verify_surface_source_digest(&entry, b"unknown-build-payload").unwrap_err();
    assert!(error.contains("unsupported retail payload"), "{error}");

    // The static table must not accept an arbitrary payload either.
    let retail = &SURFACE_RESOURCE_ENTRIES[0];
    assert!(verify_surface_source_digest(retail, source).is_err());
}

#[test]
fn gateway_verifies_the_digest_before_transforming_and_vanilla_keeps_retail_bytes() {
    let fixture = renderscript_fixture(None);
    let custom = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap();
    let entry = fabricated_entry(
        SurfaceResourceKind::RuntimeRenderScript,
        &sha256_hex(&fixture.bytes),
    );

    let patched = substitute_surface_resource(&entry, &fixture.bytes, &custom).unwrap();
    assert_eq!(
        patched,
        patch_surface_renderscript(&fixture.bytes, &custom).unwrap()
    );
    assert_ne!(patched, fixture.bytes, "the gateway actually transforms");

    let error = substitute_surface_resource(&entry, &fixture.bytes[1..], &custom).unwrap_err();
    assert!(error.contains("unsupported retail payload"), "{error}");

    // A pinned payload must still never be transformed for a vanilla profile.
    let error =
        substitute_surface_resource(&entry, &fixture.bytes, &CityDimensionProfile::vanilla())
            .unwrap_err();
    assert!(error.contains("vanilla 2048 m"), "{error}");
}
