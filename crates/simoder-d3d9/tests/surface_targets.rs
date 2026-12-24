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

/// Retail `regionCityPaths` node id: FNV-1 32-bit of the lowercase node name.
const REGION_CITY_PATHS_NODE_ID: u32 = 0x5825_640C;
/// Retail `regionCityPaths` producer world→UV pair: `1/2048`, `0.5` (big-endian f32).
const REGION_CITY_PATHS_RETAIL_UV_PAIR: [u8; 8] = [0x00, 0x00, 0x00, 0x3A, 0x00, 0x00, 0x00, 0x3F];

/// Shape of the synthetic `regionCityPaths` command block (`0x40212005`/`0x40212015` graph).
#[derive(Clone, Copy, PartialEq, Eq)]
enum RegionPathsFixture {
    /// One node record, one retail `1/2048`+`0.5` pair inside the block, plus an out-of-block decoy.
    Retail,
    /// No `regionCityPaths` node record at all.
    MissingNode,
    /// Node record and terminator, but no retail pair inside the block (only the out-of-block decoy).
    MissingPair,
    /// Two retail pairs inside the block.
    DuplicatePair,
    /// No pair inside the block; the only retail pair sits after the block terminator.
    PairOutsideBlock,
    /// Node record and pair, but no `RenderGlobalShadows` block terminator.
    MissingTerminator,
    /// Two `regionCityPaths` node records.
    DuplicateNode,
}

struct RenderScriptFixture {
    bytes: Vec<u8>,
    /// `(target name, offset of its big-endian width word)` in the fixture.
    targets: Vec<(&'static str, usize)>,
    /// Offset of the retail `s14` sampler state.
    s14_at: usize,
    /// Offset of the in-block retail `1/2048` word the transform must rewrite.
    region_uv_at: usize,
    /// Offset of the out-of-block decoy pair that must stay retail.
    region_decoy_at: usize,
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

/// Append the synthetic `regionCityPaths` node block and return `(uv_at, decoy_at)`.
fn push_region_city_paths(bytes: &mut Vec<u8>, mode: RegionPathsFixture) -> (usize, usize) {
    let mut uv_at = 0;
    if mode != RegionPathsFixture::MissingNode {
        if mode == RegionPathsFixture::DuplicateNode {
            bytes.extend_from_slice(&(b"regionCityPaths".len() as u32).to_be_bytes());
            bytes.extend_from_slice(b"regionCityPaths");
            bytes.extend_from_slice(&REGION_CITY_PATHS_NODE_ID.to_be_bytes());
            bytes.extend_from_slice(&[0x10; 12]);
        }
        bytes.extend_from_slice(&(b"regionCityPaths".len() as u32).to_be_bytes());
        bytes.extend_from_slice(b"regionCityPaths");
        bytes.extend_from_slice(&REGION_CITY_PATHS_NODE_ID.to_be_bytes());
        bytes.extend_from_slice(&[0x11; 8]);
        if mode != RegionPathsFixture::MissingPair && mode != RegionPathsFixture::PairOutsideBlock {
            uv_at = bytes.len();
            bytes.extend_from_slice(&REGION_CITY_PATHS_RETAIL_UV_PAIR);
        } else {
            // Keep the block's `0.5` companion so only the scale word is missing.
            bytes.extend_from_slice(&[0x00, 0x00, 0x00, 0x3F]);
        }
        if mode == RegionPathsFixture::DuplicatePair {
            bytes.extend_from_slice(&[0x33; 4]);
            bytes.extend_from_slice(&REGION_CITY_PATHS_RETAIL_UV_PAIR);
        }
        bytes.extend_from_slice(&[0x22; 8]);
    }
    if mode != RegionPathsFixture::MissingTerminator {
        bytes.extend_from_slice(&(b"RenderGlobalShadows".len() as u32).to_be_bytes());
        bytes.extend_from_slice(b"RenderGlobalShadows");
        bytes.extend_from_slice(&0x01FF_FD9Fu32.to_be_bytes());
        bytes.extend_from_slice(&[0x44; 16]);
    }
    // Every fixture carries a retail pair after the block: a global scan would rewrite it, the
    // bounded block scan must leave it byte-identical.
    bytes.extend_from_slice(&[0x55; 8]);
    let decoy_at = bytes.len();
    bytes.extend_from_slice(&REGION_CITY_PATHS_RETAIL_UV_PAIR);
    (uv_at, decoy_at)
}

fn renderscript_fixture(skip: Option<&str>) -> RenderScriptFixture {
    renderscript_fixture_with(skip, RegionPathsFixture::Retail)
}

fn renderscript_fixture_with(
    skip: Option<&str>,
    region_paths: RegionPathsFixture,
) -> RenderScriptFixture {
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
    let (region_uv_at, region_decoy_at) = push_region_city_paths(&mut bytes, region_paths);
    RenderScriptFixture {
        bytes,
        targets,
        s14_at,
        region_uv_at,
        region_decoy_at,
    }
}

fn expected_render_target_side(name: &str, profile: &CityDimensionProfile) -> u32 {
    let layers = profile.layer_resolutions();
    let eco = layers.eco_rt_side;
    let contour = layers.contour_rt_side;
    let control = layers.control_rt_side;
    match name {
        "combinedEcoMapRT" => eco,
        "combinedContourMapRT" => contour,
        "controlMapRT" | "controlMapRT2" | "controlMapDepth" | "controlMap4Cpu" => control,
        "controlMapRT_Mip1" | "controlMapDepth_Mip1" => control / 2,
        "controlMapRT_Mip2" | "controlMapDepth_Mip2" => control / 4,
        "controlMapRT_Mip3" | "controlMapDepth_Mip3" => control / 8,
        "controlMapRT_Mip4" => control / 16,
        "controlMapRT_Mip5" => control / 32,
        "grassXYNormalRT" | "grassXYColorRT" => layers.grass_rt_side,
        "regionCityRoads" => layers.road_rt_side,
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
            let expected = expected_render_target_side(name, &profile);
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
        let policy_control = profile.layer_resolutions().control_rt_side;
        for name in [
            "controlMapRT",
            "controlMapRT2",
            "controlMapDepth",
            "controlMap4Cpu",
        ] {
            let (_, width_at) = fixture
                .targets
                .iter()
                .find(|(target, _)| *target == name)
                .unwrap_or_else(|| panic!("fixture target {name}"));
            assert_eq!(
                &patched[*width_at..*width_at + 4],
                &policy_control.to_be_bytes(),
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

        // The `regionCityPaths` producer pair: `1/2048` → `1/side`, the `0.5` stays, and the
        // out-of-block decoy pair is not touched.
        assert_eq!(
            &patched[fixture.region_uv_at..fixture.region_uv_at + 4],
            &(1.0_f32 / side as f32).to_be_bytes(),
            "{side} m regionCityPaths producer UV scale"
        );
        assert_eq!(
            &patched[fixture.region_uv_at + 4..fixture.region_uv_at + 8],
            &[0x00, 0x00, 0x00, 0x3F],
            "{side} m regionCityPaths producer UV offset stays 0.5"
        );
        assert_eq!(
            &patched[fixture.region_decoy_at..fixture.region_decoy_at + 8],
            &REGION_CITY_PATHS_RETAIL_UV_PAIR,
            "{side} m out-of-block retail pair is untouched"
        );

        // Byte-exact: nothing outside the dimension words, the sampler filters and the in-block
        // `regionCityPaths` scale word may change.
        let mut expected = fixture.bytes.clone();
        for (name, width_at) in &fixture.targets {
            let expected_side = expected_render_target_side(name, &profile);
            let mut words = [0_u8; 8];
            words[0..4].copy_from_slice(&expected_side.to_be_bytes());
            words[4..8].copy_from_slice(&expected_side.to_be_bytes());
            expected[*width_at..*width_at + 8].copy_from_slice(&words);
        }
        expected[filters..filters + 12].copy_from_slice(&[1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0]);
        expected[fixture.region_uv_at..fixture.region_uv_at + 4]
            .copy_from_slice(&(1.0_f32 / side as f32).to_be_bytes());
        assert_eq!(patched, expected, "{side} m patched image");
    }
}

/// The layer-resolution policy is the single source of truth: the compiled RenderScript record for
/// every derived layer is exactly the policy value, so changing the policy value changes every
/// consumer (no hard-coded `1024`/`2048` behind the table).
#[test]
fn layer_policy_sizes_reach_the_compiled_render_target_records() {
    let fixture = renderscript_fixture(None);
    let mut observed_grass = Vec::new();
    for (side, eco, control) in [
        (4096_u32, 256_u32, 2048_u32),
        (8192, 512, 2048),
        (16_384, 512, 2048),
        (32_768, 512, 4096),
    ] {
        let profile = CityDimensionProfile::new(side, eco, side / 8, 512, control).unwrap();
        let layers = profile.layer_resolutions();
        let patched = patch_surface_renderscript(&fixture.bytes, &profile).unwrap();
        for (name, width_at) in &fixture.targets {
            let record = u32::from_be_bytes(patched[*width_at..*width_at + 4].try_into().unwrap());
            let expected = match *name {
                "grassXYNormalRT" | "grassXYColorRT" => layers.grass_rt_side,
                "regionCityRoads" => layers.road_rt_side,
                _ => continue,
            };
            assert_eq!(record, expected, "{side} m {name} follows the policy");
        }
        let grass_at = fixture
            .targets
            .iter()
            .find(|(name, _)| *name == "grassXYNormalRT")
            .expect("fixture grass target")
            .1;
        observed_grass.push(u32::from_be_bytes(
            patched[grass_at..grass_at + 4].try_into().unwrap(),
        ));
    }
    assert_eq!(
        observed_grass,
        vec![2048, 4096, 8192, 8192],
        "the grass consumer stages through the policy, not a fixed retail side"
    );
    assert_eq!(
        CityDimensionProfile::vanilla()
            .layer_resolutions()
            .grass_rt_side,
        CityDimensionProfile::vanilla().side_meters() / 2,
        "vanilla control/grass keep the 2.0 m/px anchor"
    );
    assert_eq!(
        CityDimensionProfile::new(8192, 512, 1024, 512, 2048)
            .unwrap()
            .layer_resolutions()
            .grass_rt_side,
        8192 / 2,
        "the custom 8 km profile lands on the same 2.0 m/px anchor"
    );
}

/// The combined surface split: `combinedEcoMapRT` is sized
/// by the derived decal rule, while `combinedContourMapRT` keeps the declared `ecoSide` (`16 m/cell`)
/// so the data-view r7 mapping stays full-city. Vanilla stays inert.
#[test]
fn decal_ground_detail_records_follow_the_city_side_policy() {
    let fixture = renderscript_fixture(None);
    // The shipped `8 km` declaration carries `ecoSide = 512` (the old fixed decal side).
    let profile = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap();
    let layers = profile.layer_resolutions();
    let patched = patch_surface_renderscript(&fixture.bytes, &profile).unwrap();
    for (name, expected, expected_label) in [
        ("combinedEcoMapRT", layers.eco_rt_side, "decal policy"),
        (
            "combinedContourMapRT",
            layers.contour_rt_side,
            "declared ecoSide",
        ),
    ] {
        let at = fixture
            .targets
            .iter()
            .find(|(target, _)| *target == name)
            .expect("fixture combined surface target")
            .1;
        let side = u32::from_be_bytes(patched[at..at + 4].try_into().unwrap());
        assert_eq!(side, expected, "{name} follows the {expected_label}");
    }
    assert_eq!(
        layers.eco_rt_side, 4096,
        "8 km decal family matches the terrain control density"
    );
    assert_eq!(
        layers.contour_rt_side, 512,
        "8 km data-view contour keeps Vanilla 16 m/cell density"
    );
    assert!(
        layers.eco_rt_side > 512,
        "the declared ecoSide is no longer the decal side"
    );
    assert_eq!(
        layers.lot_uv_rt_side(),
        layers.eco_rt_side,
        "lot-UV follows the decal"
    );
    // The vanilla mount never rewrites a compiled payload: retail stays byte-identical.
    let vanilla = CityDimensionProfile::vanilla();
    assert_eq!(vanilla.layer_resolutions().eco_rt_side, 128);
    assert_eq!(vanilla.layer_resolutions().contour_rt_side, 128);
    assert!(
        patch_surface_renderscript(&fixture.bytes, &vanilla).is_err(),
        "the compiled lane is inert for the retail 2048 m mount"
    );
}

#[test]
fn render_script_stride_validation_accepts_integer_control_to_physics_ratios_only() {
    let fixture = renderscript_fixture(None);
    let profile = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap();
    let patched = patch_surface_renderscript(&fixture.bytes, &profile).unwrap();
    for physics_side in [256_u32, 512, 1024, 2048, 4096] {
        validate_render_target_strides(&patched, physics_side).unwrap();
    }
    assert!(validate_render_target_strides(&patched, 0).is_err());
    assert!(
        validate_render_target_strides(&patched, 8192).is_err(),
        "a 4096-wide control map cannot serve an 8192 physics grid"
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
    let error =
        patch_surface_renderscript(&fixture.bytes, &CityDimensionProfile::vanilla()).unwrap_err();
    assert!(error.contains("vanilla 2048 m"), "{error}");
}

/// The `regionCityPaths` producer world→UV pair (`1/2048` + `0.5`) is retargeted to `1/side` for
/// every custom side, keeping the offset and every byte outside the in-block scale word intact.
#[test]
fn region_paths_producer_uv_pair_follows_the_city_side() {
    for (side, expected_bits) in [
        (4096_u32, 0x3980_0000_u32), // 1/4096
        (8192, 0x3900_0000),         // 1/8192
        (16_384, 0x3880_0000),       // 1/16384
        (32_768, 0x3800_0000),       // 1/32768
    ] {
        let fixture = renderscript_fixture(None);
        let profile = CityDimensionProfile::new(side, 512, side / 8, 512, 2048).unwrap();
        let patched = patch_surface_renderscript(&fixture.bytes, &profile).unwrap();
        assert_eq!(
            patched.len(),
            fixture.bytes.len(),
            "{side} m length preserved"
        );

        // The fixture starts from the retail pair (`1/2048`, `0.5`).
        assert_eq!(
            &fixture.bytes[fixture.region_uv_at..fixture.region_uv_at + 8],
            &REGION_CITY_PATHS_RETAIL_UV_PAIR
        );
        let expected = (1.0_f32 / side as f32).to_be_bytes();
        assert_eq!(
            u32::from_be_bytes(expected),
            expected_bits,
            "{side} m expected f32 bits"
        );
        assert_eq!(
            &patched[fixture.region_uv_at..fixture.region_uv_at + 4],
            &expected,
            "{side} m producer UV scale"
        );
        assert_eq!(
            &patched[fixture.region_uv_at + 4..fixture.region_uv_at + 8],
            &[0x00, 0x00, 0x00, 0x3F],
            "{side} m producer UV 0.5 offset must stay retail"
        );

        // The scale word is the only regionCityPaths byte that changes: build the exact expected
        // image from the fixture (dimension words + s14 filters + the in-block producer word).
        assert_ne!(
            &fixture.bytes[fixture.region_uv_at..fixture.region_uv_at + 4],
            &expected,
            "{side} m the producer scale word must change from retail 1/2048"
        );
        let mut expected_image = fixture.bytes.clone();
        for (name, width_at) in &fixture.targets {
            let expected_side = expected_render_target_side(name, &profile);
            let mut words = [0_u8; 8];
            words[0..4].copy_from_slice(&expected_side.to_be_bytes());
            words[4..8].copy_from_slice(&expected_side.to_be_bytes());
            expected_image[*width_at..*width_at + 8].copy_from_slice(&words);
        }
        let filters = fixture.s14_at + 8;
        expected_image[filters..filters + 12]
            .copy_from_slice(&[1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0]);
        expected_image[fixture.region_uv_at..fixture.region_uv_at + 4].copy_from_slice(&expected);
        assert_eq!(patched, expected_image, "{side} m patched image byte-exact");
        // The out-of-block retail pair is never touched.
        assert_eq!(
            &patched[fixture.region_decoy_at..fixture.region_decoy_at + 8],
            &REGION_CITY_PATHS_RETAIL_UV_PAIR,
            "{side} m out-of-block pair untouched"
        );
    }
}

/// The `regionCityPaths` block is derived from the node record and its terminator; a missing node,
/// missing terminator, missing pair, duplicated pair or pair outside the block fail closed.
#[test]
fn region_paths_producer_uv_block_fails_closed_when_not_uniquely_pinned() {
    let profile = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap();

    let missing_node = renderscript_fixture_with(None, RegionPathsFixture::MissingNode);
    let error = patch_surface_renderscript(&missing_node.bytes, &profile).unwrap_err();
    assert!(
        error.contains("regionCityPaths") && error.contains("missing"),
        "{error}"
    );

    let missing_terminator = renderscript_fixture_with(None, RegionPathsFixture::MissingTerminator);
    let error = patch_surface_renderscript(&missing_terminator.bytes, &profile).unwrap_err();
    assert!(
        error.contains("terminator") && error.contains("RenderGlobalShadows"),
        "{error}"
    );

    // Missing inside the block: the out-of-block decoy pair must not satisfy the requirement.
    let missing_pair = renderscript_fixture_with(None, RegionPathsFixture::MissingPair);
    let error = patch_surface_renderscript(&missing_pair.bytes, &profile).unwrap_err();
    assert!(
        error.contains("exactly one") && error.contains("found 0"),
        "{error}"
    );

    let duplicate_pair = renderscript_fixture_with(None, RegionPathsFixture::DuplicatePair);
    let error = patch_surface_renderscript(&duplicate_pair.bytes, &profile).unwrap_err();
    assert!(
        error.contains("exactly one") && error.contains("found 2"),
        "{error}"
    );

    // The only pair is after the terminator: outside the bounded block, so it is not selected.
    let outside_pair = renderscript_fixture_with(None, RegionPathsFixture::PairOutsideBlock);
    let error = patch_surface_renderscript(&outside_pair.bytes, &profile).unwrap_err();
    assert!(
        error.contains("exactly one") && error.contains("found 0"),
        "{error}"
    );

    let duplicate_node = renderscript_fixture_with(None, RegionPathsFixture::DuplicateNode);
    let error = patch_surface_renderscript(&duplicate_node.bytes, &profile).unwrap_err();
    assert!(
        error.contains("ambiguous or missing") && error.contains("(2 matches)"),
        "{error}"
    );

    // A corrupted offset word (`0.5` → `1.0`) breaks the pair; the bounded scan then finds zero
    // pairs and refuses before any write.
    let fixture = renderscript_fixture(None);
    let mut wrong_offset = fixture.bytes.clone();
    wrong_offset[fixture.region_uv_at + 4..fixture.region_uv_at + 8]
        .copy_from_slice(&[0x00, 0x00, 0x00, 0x40]);
    let error = patch_surface_renderscript(&wrong_offset, &profile).unwrap_err();
    assert!(
        error.contains("exactly one") && error.contains("found 0"),
        "{error}"
    );

    // Even a uniquely pinned block never substitutes a vanilla (2048 m) profile.
    let retail = renderscript_fixture(None);
    let error =
        patch_surface_renderscript(&retail.bytes, &CityDimensionProfile::vanilla()).unwrap_err();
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
    /// Byte offsets the vertex control-map retarget may change inside each synthetic revision.
    vs_sites: Vec<VsPatchSites>,
    /// `src1` multiplier token offsets of the 9 compiled ground-decal `vs_3_0` revisions.
    ground_src1: Vec<usize>,
}

/// Offset pair the vertex retarget writes inside one synthetic `vs_3_0` revision.
struct VsPatchSites {
    /// `src1` multiplier token of the world-position control-map `mad`.
    control_src1: Option<usize>,
}

fn push_dbprogram(
    bytes: &mut Vec<u8>,
    version: [u8; 4],
    comment: &[u8],
    instructions: &[u8],
) -> usize {
    assert_eq!(comment.len() % 4, 0, "comment payload must DWORD align");
    // Every real pixel-cache program is preceded by its big-endian declared length word; the mount
    // lane frames each terrain revision with that authority.
    let length_at = bytes.len();
    bytes.extend_from_slice(&[0u8; 4]);
    let program = bytes.len();
    bytes.extend_from_slice(&version);
    bytes.extend_from_slice(&0x0003_FFFE_u32.to_le_bytes());
    bytes.extend_from_slice(b"DBUG\0\0\0\0\0\0\0\0");
    let token = (((comment.len() / 4) as u32) << 16) | 0xFFFE;
    bytes.extend_from_slice(&token.to_le_bytes());
    bytes.extend_from_slice(comment);
    let instructions_at = bytes.len();
    bytes.extend_from_slice(instructions);
    let length = (bytes.len() - program) as u32;
    bytes[length_at..length_at + 4].copy_from_slice(&length.to_be_bytes());
    instructions_at
}

/// One synthetic `vs_3_0` terrain revision shape, mirroring the verified retail families.
#[derive(Clone, Copy)]
enum VsRevisionShape {
    /// Shared `DEF` plus a spare height-`DEF` component: retargetable.
    Retargetable,
    /// Every component of the only `DEF` is read: no spare constant component.
    NoSpareConstant,
    /// Page-local UV only: the terrain marker is present but no control-map `mad` exists.
    NoControlMap,
}

const VS_DEF: u32 = 0x0500_0051;
const VS_MAD: u32 = 0x0400_0004;
const VS_ADD: u32 = 0x0300_0002;
const VS_END: u32 = 0x0000_FFFF;
const INV_2048_BITS: u32 = 0x3A00_0000;

fn vs_swizzle(swizzle: [u32; 4]) -> u32 {
    swizzle
        .iter()
        .enumerate()
        .fold(0, |bits, (component, value)| {
            bits | (value << (2 * component))
        })
}

fn vs_temp_dest(register: u32, mask: u32) -> u32 {
    0x8000_0000 | (mask << 16) | register
}

fn vs_output_dest(register: u32, mask: u32) -> u32 {
    0xE000_0000 | (mask << 16) | register
}

fn vs_temp_src(register: u32, swizzle: [u32; 4]) -> u32 {
    0x8000_0000 | (vs_swizzle(swizzle) << 16) | register
}

fn vs_const_src(register: u32, swizzle: [u32; 4]) -> u32 {
    0x2000_0000 | (vs_swizzle(swizzle) << 16) | register
}

fn vs_def(register: u32, values: [u32; 4]) -> Vec<u32> {
    let mut words = vec![VS_DEF, 0xA00F_0000 | register];
    words.extend(values);
    words
}

fn vs_page_local_uv(register: u32) -> Vec<u32> {
    vec![
        VS_MAD,
        vs_temp_dest(0, 0x3),
        vs_temp_src(1, [0, 1, 0, 1]),
        vs_const_src(register, [0, 0, 0, 0]),
        vs_const_src(register, [1, 1, 1, 1]),
    ]
}

fn vs_control_map(register: u32) -> Vec<u32> {
    vec![
        VS_MAD,
        vs_output_dest(1, 0xC),
        vs_temp_src(1, [0, 1, 0, 1]),
        vs_const_src(register, [0, 0, 0, 0]),
        vs_const_src(register, [1, 1, 1, 1]),
    ]
}

/// Append one synthetic terrain `vs_3_0` revision and return the bytes it may change.
fn push_terrain_vs_revision(bytes: &mut Vec<u8>, shape: VsRevisionShape) -> VsPatchSites {
    let (words, control_word) = match shape {
        VsRevisionShape::Retargetable => {
            let mut words = vs_def(
                2,
                [
                    INV_2048_BITS,
                    0.5_f32.to_bits(),
                    (-1.0_f32 / 2048.0).to_bits(),
                    0.0_f32.to_bits(),
                ],
            );
            // A second program-local `DEF` that no instruction reads: a spare there is *not*
            // usable, because the anchored `mad` may read only one constant register.
            words.extend(vs_def(
                7,
                [
                    2048.0_f32.to_bits(),
                    (-1024.0_f32).to_bits(),
                    0.0_f32.to_bits(),
                    0.0_f32.to_bits(),
                ],
            ));
            words.extend(vs_page_local_uv(2));
            // Reads `c2.z`, leaving the `.w` component of the anchored register spare.
            words.extend(vec![
                VS_ADD,
                vs_temp_dest(2, 0x1),
                vs_temp_src(1, [0, 0, 0, 0]),
                vs_const_src(2, [2, 2, 2, 2]),
            ]);
            words.extend(vs_control_map(2));
            let control_word = words.len() - 2;
            words.push(VS_END);
            (words, Some(control_word))
        }
        VsRevisionShape::NoSpareConstant => {
            let mut words = vs_def(
                1,
                [
                    INV_2048_BITS,
                    0.5_f32.to_bits(),
                    1.0_f32.to_bits(),
                    0.0_f32.to_bits(),
                ],
            );
            words.extend(vs_page_local_uv(1));
            words.extend(vec![
                VS_ADD,
                vs_temp_dest(2, 0x1),
                vs_temp_src(1, [0, 0, 0, 0]),
                vs_const_src(1, [2, 2, 2, 2]),
            ]);
            words.extend(vec![
                VS_ADD,
                vs_temp_dest(3, 0x2),
                vs_temp_src(1, [1, 1, 1, 1]),
                vs_const_src(1, [3, 3, 3, 3]),
            ]);
            words.extend(vs_control_map(1));
            let control_word = words.len() - 2;
            words.push(VS_END);
            (words, Some(control_word))
        }
        VsRevisionShape::NoControlMap => {
            let mut words = vs_def(
                1,
                [
                    INV_2048_BITS,
                    0.5_f32.to_bits(),
                    0.0_f32.to_bits(),
                    1.0_f32.to_bits(),
                ],
            );
            words.extend(vs_page_local_uv(1));
            words.push(VS_END);
            (words, None)
        }
    };
    let instruction_bytes: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
    let instruction = push_dbprogram(
        bytes,
        [0x00, 0x03, 0xFE, 0xFF],
        b"heightMapUV\0",
        &instruction_bytes,
    );
    VsPatchSites {
        control_src1: control_word.map(|index| instruction + 4 * index),
    }
}

/// The verified shape: 18 anchored multipliers (both retail `DEF` layouts are patchable at `c255`)
/// plus 3 page-local-only revisions without a control `mad`.
fn expected_vs_shapes() -> Vec<VsRevisionShape> {
    let mut shapes = vec![VsRevisionShape::Retargetable; 18];
    shapes.extend([VsRevisionShape::NoControlMap; 3]);
    shapes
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

fn shader_library_fixture(
    uv_programs: usize,
    vs_shapes: &[VsRevisionShape],
) -> ShaderLibraryFixture {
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
        [0x00, 0x03, 0xFF, 0xFF],
        b"controlMapTex cameraToWorld\0\0\0\0\0",
        &decal_instructions(),
    );
    let mut uv_instructions_at = Vec::new();
    for _ in 0..uv_programs {
        uv_instructions_at.push(push_dbprogram(
            &mut bytes,
            [0x00, 0x03, 0xFF, 0xFF],
            b"heightMapUV\0",
            &lot_uv_instructions(),
        ));
    }
    let vs_sites = vs_shapes
        .iter()
        .map(|shape| push_terrain_vs_revision(&mut bytes, *shape))
        .collect();
    let mut ground_src1 = Vec::with_capacity(9);
    for _ in 0..9 {
        let mut words = vs_def(
            4,
            [
                INV_2048_BITS,
                0.5_f32.to_bits(),
                13.0_f32.to_bits(),
                255.0_f32.to_bits(),
            ],
        );
        words.extend([
            VS_MAD,
            vs_output_dest(10, 0x3),
            vs_temp_src(0, [0, 1, 0, 1]),
            vs_const_src(4, [0, 0, 0, 0]),
            vs_const_src(4, [1, 1, 1, 1]),
        ]);
        let src1_word = words.len() - 2;
        words.push(VS_END);
        let instruction_bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let instruction = push_dbprogram(
            &mut bytes,
            [0x00, 0x03, 0xFE, 0xFF],
            b"lotInstanceInfo\0",
            &instruction_bytes,
        );
        ground_src1.push(instruction + 4 * src1_word);
    }
    ShaderLibraryFixture {
        bytes,
        decal_instructions_at,
        uv_instructions_at,
        vs_sites,
        ground_src1,
    }
}

/// The verified retail framing: twelve lot/UV sites and the 21-revision vertex family.
fn verified_shader_library_fixture() -> ShaderLibraryFixture {
    shader_library_fixture(3, &expected_vs_shapes())
}

#[test]
fn shader_library_patch_is_byte_exact_for_the_slot_decal_uv_and_vertex_sites() {
    let fixture = verified_shader_library_fixture();
    let patched = patch_surface_shader_library(&fixture.bytes, 8192).unwrap();
    assert_eq!(patched.len(), fixture.bytes.len());

    // The retail 740-byte slot keeps its container header, `CCM4` pad comment, and `CTAB`, and
    // receives the 572-byte 4-tap body in its last 572 bytes.
    let slot = SLOT_START..SLOT_START + 740;
    assert_eq!(
        &patched[slot.start..slot.start + 4],
        &[0x00, 0x03, 0xFF, 0xFF]
    );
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
    assert_eq!(
        &patched[decal + 0x20..decal + 0x24],
        &4096.0_f32.to_le_bytes()
    );
    assert_eq!(
        &patched[decal + 0x98..decal + 0x9C],
        &0xA055_0001_u32.to_le_bytes()
    );
    assert_eq!(
        &patched[decal + 0x14C..decal + 0x150],
        &0xA000_0002_u32.to_le_bytes()
    );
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

    // The 21 terrain `vs_3_0` revisions: every one of the 18 world-position control-map multipliers
    // reads the reserved spare-uniform register (`c255.x` scale, `c255.y` offset); the shared 1/2048
    // `DEF` is never rewritten and no `def` is inserted.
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
    let mut retargeted = 0usize;
    for sites in &fixture.vs_sites {
        let Some(src1) = sites.control_src1 else {
            continue;
        };
        retargeted += 1;
        let retail = read_word(&fixture.bytes, src1);
        assert!(
            retail == 0x2000_0001 || retail == 0x2000_0002,
            "retail control-map multiplier at {src1} reads its own DEF register"
        );
        assert_eq!(
            &patched[src1..src1 + 4],
            0x2000_00FF_u32.to_le_bytes(),
            "retargeted scale at {src1} reads c255.x"
        );
        assert_eq!(
            &patched[src1 + 4..src1 + 8],
            0x2055_00FF_u32.to_le_bytes(),
            "retargeted offset at {src1} reads c255.y"
        );
        replaced.push(src1..src1 + 4);
        replaced.push(src1 + 4..src1 + 8);
    }
    assert_eq!(retargeted, 18, "verified spare-uniform retarget count");
    for &src1 in &fixture.ground_src1 {
        assert_eq!(
            &patched[src1..src1 + 4],
            0x2000_00FE_u32.to_le_bytes(),
            "retargeted ground-decal scale at {src1} reads c254.x"
        );
        assert_eq!(
            &patched[src1 + 4..src1 + 8],
            0x2055_00FE_u32.to_le_bytes(),
            "retargeted ground-decal offset at {src1} reads c254.y"
        );
        replaced.push(src1..src1 + 8);
    }
    assert_eq!(
        fixture.ground_src1.len(),
        9,
        "verified ground-decal retarget count"
    );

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
    let fixture = verified_shader_library_fixture();
    let custom = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap();

    // The vanilla 2048 m mount must never be substituted.
    let error = patch_surface_shader_library(&fixture.bytes, 2048).unwrap_err();
    assert!(error.contains("2048"), "{error}");

    // Exactly twelve UV constants are required; eight must be rejected.
    let short = shader_library_fixture(2, &expected_vs_shapes());
    let error = patch_surface_shader_library(&short.bytes, 8192).unwrap_err();
    assert!(error.contains("lot_uv=8"), "{error}");

    // Exactly 21 `heightMapUV` vertex revisions are required; 20 and 22 must be rejected.
    let too_few = shader_library_fixture(3, &[VsRevisionShape::Retargetable; 20]);
    let error = patch_surface_shader_library(&too_few.bytes, 8192).unwrap_err();
    assert!(
        error.contains("exactly 21 heightMapUV vs_3_0 revisions") && error.contains("found 20"),
        "{error}"
    );
    let too_many = shader_library_fixture(3, &[VsRevisionShape::Retargetable; 22]);
    let error = patch_surface_shader_library(&too_many.bytes, 8192).unwrap_err();
    assert!(error.contains("found 22"), "{error}");

    // 21 revisions but only 17 world-position multipliers.
    let mut shapes = vec![VsRevisionShape::Retargetable; 13];
    shapes.extend([VsRevisionShape::NoSpareConstant; 4]);
    shapes.extend([VsRevisionShape::NoControlMap; 4]);
    let short_mads = shader_library_fixture(3, &shapes);
    let error = patch_surface_shader_library(&short_mads.bytes, 8192).unwrap_err();
    assert!(error.contains("exactly 18"), "{error}");
    assert!(error.contains("found 17"), "{error}");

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

#[test]
fn shader_library_patch_ignores_unmarked_vertex_programs() {
    let fixture = verified_shader_library_fixture();
    let mut bytes = fixture.bytes.clone();
    // An unrelated vertex program holding the same retail 1/2048 constant and a control-shaped mad
    // must keep both: only the `heightMapUV` terrain revisions carry the control-map consumer.
    let mut words = vs_def(
        2,
        [
            INV_2048_BITS,
            0.5_f32.to_bits(),
            0.0_f32.to_bits(),
            0.0_f32.to_bits(),
        ],
    );
    words.extend(vs_control_map(2));
    words.push(VS_END);
    let instruction_bytes: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
    let program = bytes.len();
    let instruction = push_dbprogram(
        &mut bytes,
        [0x00, 0x03, 0xFE, 0xFF],
        b"grassVS\0",
        &instruction_bytes,
    );
    let program_end = bytes.len();
    let before = bytes[program..program_end].to_vec();

    let patched = patch_surface_shader_library(&bytes, 8192).unwrap();
    assert_eq!(
        &patched[program..program_end],
        before.as_slice(),
        "an unmarked vertex program keeps its retail framing and constants"
    );
    assert_eq!(read_word(&patched, instruction + 8), INV_2048_BITS);
}

fn read_word(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().expect("four bytes"))
}

#[test]
fn shader_library_patch_rejects_an_already_patched_payload() {
    // Chosen idempotency contract: the transform is not idempotent. A second application fails
    // closed at the `copyControlMapToHeightMap` anchor before any pass runs, so the lane can never
    // double-patch a payload that is already 8 km.
    let fixture = verified_shader_library_fixture();
    let patched = patch_surface_shader_library(&fixture.bytes, 8192).unwrap();
    let error = patch_surface_shader_library(&patched, 8192).unwrap_err();
    assert!(
        error.contains("copyControlMapToHeightMap") && error.contains("found 0"),
        "{error}"
    );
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
        (
            RUNTIME_RENDERSCRIPT_GROUP_ID,
            SurfaceResourceKind::RuntimeRenderScript,
        ),
        (
            AUTHORED_RENDERSCRIPT_GROUP_ID,
            SurfaceResourceKind::AuthoredRenderScript,
        ),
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
    assert!(
        surface_resource_entry(simoder_d3d9::SURFACE_RENDERSCRIPT_TYPE_ID, 0x4021_2002, 0)
            .is_none()
    );
    assert!(
        surface_resource_entry(
            simoder_d3d9::SURFACE_RENDERSCRIPT_TYPE_ID,
            RUNTIME_RENDERSCRIPT_GROUP_ID,
            4
        )
        .is_none()
    );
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
        &[
            "eaab68aac08119bb9855024a81970e8899b3f4dd812e6ab6bf602fdbace01657",
            "0a1cf385ec92c330403d32d839f827f77c354dc93136ea9cfb68cfcf710929bf",
        ],
        &[
            "bb13caf3f9689f8aa233bab86fd5781b0bb9ca42ac3a727a1edbcc0862290f72",
            "502c766e96d6a76830dbc746c33c1cba5ca1f88bccecce872eae21cba04f6a54",
        ],
        &[
            "035809139022ad4ce9b023e7179c1e6659ab12dabd6de217546b5b9442c636cb",
            "3d565acad079919876f3cd13ca94c6aac2d800fa23f6297b1595e0b6eebb3ead",
        ],
        &[
            "a2ae3db91b1a52320b76458eb975aeb46c430e5b7975711204d0fc1d451aab4c",
            "d92f85f4904609e63acd4b3d190e1096a84f7ae9539c0de801b0f1a5505f2ebe",
        ],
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
    let entry = fabricated_entry(
        SurfaceResourceKind::RuntimeRenderScript,
        &sha256_hex(source),
    );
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
