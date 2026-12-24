//! Self-contained unit tests for the terrain spare-uniform retarget of the compiled pixel cache.
//!
//! Every buffer is synthetic D3D9 bytecode assembled here: `vs_3_0`/`ps_3_0` version tokens,
//! big-endian program length words, `DBUG` comment chains, `DEF` constants and `0x0000FFFF` end
//! tokens. No game asset is read. The tests pin the reserved-register retarget
//! (`mad oT#.zw, r#.xyxy, c255.x, c255.y`), the untouched shared `1 / 2048` `DEF` and page-local UV
//! instructions, the fail-closed 21/18/18 counts, the upload-unavailable skip, and the
//! idempotency/double-application contract.

use super::{
    GROUND_DECAL_ANCHOR_COUNT, GROUND_DECAL_PROGRAM_COUNT, INV_2048_BITS, REGION_PATHS_FAMILY,
    REGION_PATHS_UNAVAILABLE_REASON, SpareUniformOutcome, TERRAIN_CONTROL_MAP_MAD_COUNT,
    TERRAIN_CONTROL_MAP_RETARGET_COUNT, TERRAIN_VERTEX_REVISION_COUNT, TerrainSpareUniformOutcome,
    VS_3_0_PROGRAM_HEADER, mount_families_text, patch_compiled_uv_literals, patch_ground_decal_uvs,
    patch_terrain_control_map_uvs, region_paths_unavailable_line,
};
use crate::shader_bytecode::{
    SPARE_GROUND_HALF_COMPONENT, SPARE_GROUND_SCALE_COMPONENT, SPARE_GROUND_UNIFORM_REGISTER,
    SPARE_UNIFORM_HALF_COMPONENT, SPARE_UNIFORM_REGISTER, SPARE_UNIFORM_SCALE_COMPONENT,
    TerrainControlMapRewrite, ground_uv_anchors, ground_uv_retargeted,
    rewrite_terrain_control_map_uv, spare_uniform_retargeted, vs30_legality_error,
};

/// Split the synthetic library into per-program slices so each retargeted stream is validated.
const CITY_METERS: u32 = 8192;

/// `DBUG` payload marking one terrain revision (DWORD aligned).
const HEIGHT_MAP_MARKER: &[u8] = b"heightMapUV\0";
/// `DBUG` payload of an unrelated vertex program (DWORD aligned).
const GRASS_MARKER: &[u8] = b"grassVS\0";
/// `DBUG` payload of a pixel-shader program reusing the same symbols.
const PIXEL_MARKER: &[u8] = b"terrainRegionPS\0";
/// `DBUG` payload of a compiled lot/bridge ground vertex revision (`DBUG` payloads are DWORD
/// aligned, so the marker carries one `NUL` terminator).
const GROUND_MARKER: &[u8] = b"lotInstanceInfo\0";

const MAD: u32 = 0x0400_0004;
const ADD: u32 = 0x0300_0002;
const DEF: u32 = 0x0500_0051;
const END: u32 = 0x0000_FFFF;

fn temp_dest(register: u32, mask: u32) -> u32 {
    0x8000_0000 | (mask << 16) | register
}

fn output_dest(register: u32, mask: u32) -> u32 {
    0xE000_0000 | (mask << 16) | register
}

fn temp_src(register: u32, swizzle: [u32; 4]) -> u32 {
    0x8000_0000 | (swizzle_bits(swizzle) << 16) | register
}

fn const_src(register: u32, swizzle: [u32; 4]) -> u32 {
    0x2000_0000 | (swizzle_bits(swizzle) << 16) | register
}

fn swizzle_bits(swizzle: [u32; 4]) -> u32 {
    swizzle
        .iter()
        .enumerate()
        .fold(0, |bits, (component, value)| {
            bits | (value << (2 * component))
        })
}

/// `def c<register> = [x, y, z, w]`.
fn def(register: u32, values: [u32; 4]) -> Vec<u32> {
    let mut words = vec![DEF, 0xA00F_0000 | register];
    words.extend(values);
    words
}

/// The shared `1 / 2048`, `0.5`, `-1 / 2048`, `0` constant (`c2`).
fn shared_uv_def() -> Vec<u32> {
    def(
        2,
        [
            INV_2048_BITS,
            0.5_f32.to_bits(),
            (-1.0_f32 / 2048.0).to_bits(),
            0.0_f32.to_bits(),
        ],
    )
}

/// A second program-local `DEF` (`c7`) that no instruction reads: no longer elected, since the
/// retarget always uses the reserved register.
fn unread_def() -> Vec<u32> {
    def(
        7,
        [
            2048.0_f32.to_bits(),
            (-1024.0_f32).to_bits(),
            0.0_f32.to_bits(),
            0.0_f32.to_bits(),
        ],
    )
}

/// Page-local `gridUV = localFlatPos * 1 / 2048 + 0.5` (`mad r0.xy, ...`), which must stay retail.
fn page_local_uv_instruction(register: u32) -> Vec<u32> {
    vec![
        MAD,
        temp_dest(0, 0x3),
        temp_src(1, [0, 1, 0, 1]),
        const_src(register, [0, 0, 0, 0]),
        const_src(register, [1, 1, 1, 1]),
    ]
}

/// World-position `controlMapUV = worldPosition.xy * 1 / 2048 + 0.5` (`mad o1.zw, ...`).
fn control_map_instruction(register: u32) -> Vec<u32> {
    vec![
        MAD,
        output_dest(1, 0xC),
        temp_src(1, [0, 1, 0, 1]),
        const_src(register, [0, 0, 0, 0]),
        const_src(register, [1, 1, 1, 1]),
    ]
}

/// The retail ground/lot world→UV pair (`c4 = 1/2048, 0.5, 13, 255`).
fn ground_uv_def() -> Vec<u32> {
    def(
        4,
        [
            INV_2048_BITS,
            0.5_f32.to_bits(),
            13.0_f32.to_bits(),
            255.0_f32.to_bits(),
        ],
    )
}

/// `topDownUV = worldPosition.xy * 1 / 2048 + 0.5` (`mad o10.xy, v0.xyzw, c4.xxxx, c4.yyyy`).
fn ground_uv_instruction() -> Vec<u32> {
    vec![
        MAD,
        output_dest(10, 0x3),
        temp_src(0, [0, 1, 0, 1]),
        const_src(4, [0, 0, 0, 0]),
        const_src(4, [1, 1, 1, 1]),
    ]
}

/// One synthetic compiled ground/lot revision: `program` start, declared `length`, and the two
/// constant-source token offsets of the anchored `mad`.
struct SyntheticGroundRevision {
    program: usize,
    length: usize,
    src1: usize,
    src2: usize,
}

/// A synthetic compiled chip carrying [`GROUND_DECAL_PROGRAM_COUNT`] ground/lot revisions.
fn ground_library() -> (Vec<u8>, Vec<SyntheticGroundRevision>) {
    let mut bytes = Vec::new();
    let mut revisions = Vec::new();
    for _ in 0..GROUND_DECAL_PROGRAM_COUNT {
        let mut instructions = ground_uv_def();
        instructions.extend(ground_uv_instruction());
        instructions.push(END);
        let (program, instruction, end) = push_program(
            &mut bytes,
            [0x00, 0x03, 0xFE, 0xFF],
            GROUND_MARKER,
            &instructions,
        );
        // The `mad` token starts right after the 24-byte `def`; `src1` is its fourth word, `src2`
        // the fifth.
        let mad = instruction + 24;
        revisions.push(SyntheticGroundRevision {
            program,
            length: end - program,
            src1: mad + 12,
            src2: mad + 16,
        });
    }
    (bytes, revisions)
}

/// One synthetic terrain revision shape.
#[derive(Clone, Copy)]
enum RevisionShape {
    /// A marked revision with one world-position control-map `mad`.
    ControlMap,
    /// A marked page-local-only revision: no anchored `mad`.
    NoControlMap,
}

/// Where one synthetic revision's control-map multiplier tokens live.
struct SyntheticRevision {
    program: usize,
    length: usize,
    /// `(src1, src2)` token offsets of the control-map `mad`, when the revision has one.
    control: Option<(usize, usize)>,
}

struct SyntheticVertexLibrary {
    bytes: Vec<u8>,
    revisions: Vec<SyntheticRevision>,
}

fn push_comment_block(bytes: &mut Vec<u8>, fourcc: &[u8; 4], payload: &[u8]) {
    let total = 8 + payload.len();
    assert_eq!(total % 4, 0, "comment payload must stay DWORD aligned");
    let token = ((((total / 4) - 1) as u32) << 16) | 0xFFFE;
    bytes.extend_from_slice(&token.to_le_bytes());
    bytes.extend_from_slice(fourcc);
    bytes.extend_from_slice(payload);
}

/// Append one framed program (big-endian length, version token, `DBUG` chain, instructions).
fn push_program(
    bytes: &mut Vec<u8>,
    version: [u8; 4],
    dbug: &[u8],
    instructions: &[u32],
) -> (usize, usize, usize) {
    let length_at = bytes.len();
    bytes.extend_from_slice(&[0u8; 4]);
    let program = bytes.len();
    bytes.extend_from_slice(&version);
    push_comment_block(bytes, b"DBUG", dbug);
    let instruction = bytes.len();
    for word in instructions {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    let end = bytes.len();
    let length = (end - program) as u32;
    bytes[length_at..length_at + 4].copy_from_slice(&length.to_be_bytes());
    (program, instruction, end)
}

fn vertex_library(shapes: &[RevisionShape]) -> SyntheticVertexLibrary {
    let mut bytes = Vec::new();
    let mut revisions = Vec::new();
    for shape in shapes {
        let mut instructions = shared_uv_def();
        instructions.extend(unread_def());
        instructions.extend(page_local_uv_instruction(2));
        // Reads `c2.z` only, leaving `c2.w` spare in the retail program: the B2 retarget ignores
        // this in-register spare and always writes the reserved register.
        instructions.extend(vec![
            ADD,
            temp_dest(2, 0x1),
            temp_src(1, [0, 0, 0, 0]),
            const_src(2, [2, 2, 2, 2]),
        ]);
        let control = if matches!(shape, RevisionShape::ControlMap) {
            let before = instructions.len();
            instructions.extend(control_map_instruction(2));
            // `src1` is the fourth word of the five-word `mad`, `src2` the fifth.
            Some(before)
        } else {
            None
        };
        instructions.push(END);
        let (program, instruction, end) = push_program(
            &mut bytes,
            [0x00, 0x03, 0xFE, 0xFF],
            HEIGHT_MAP_MARKER,
            &instructions,
        );
        revisions.push(SyntheticRevision {
            program,
            length: end - program,
            control: control.map(|before| {
                let src1 = instruction + 4 * before + 12;
                (src1, src1 + 4)
            }),
        });
    }
    SyntheticVertexLibrary { bytes, revisions }
}

fn expected_shapes() -> Vec<RevisionShape> {
    let mut shapes = Vec::new();
    for _ in 0..TERRAIN_CONTROL_MAP_MAD_COUNT {
        shapes.push(RevisionShape::ControlMap);
    }
    for _ in 0..(TERRAIN_VERTEX_REVISION_COUNT - TERRAIN_CONTROL_MAP_MAD_COUNT) {
        shapes.push(RevisionShape::NoControlMap);
    }
    shapes
}

fn read_u32(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().expect("four bytes"))
}

fn inv_count(bytes: &[u8]) -> usize {
    bytes
        .windows(4)
        .filter(|window| *window == INV_2048_BITS.to_le_bytes())
        .count()
}

#[test]
fn every_control_map_mad_is_retargeted_at_the_reserved_register() {
    let library = vertex_library(&expected_shapes());
    assert_eq!(
        library
            .bytes
            .windows(VS_3_0_PROGRAM_HEADER.len())
            .filter(|window| *window == VS_3_0_PROGRAM_HEADER)
            .count(),
        TERRAIN_VERTEX_REVISION_COUNT
    );
    let original = library.bytes.clone();
    let mut bytes = original.clone();
    let outcome = patch_terrain_control_map_uvs(&mut bytes, true, CITY_METERS).unwrap();
    assert_eq!(
        outcome,
        TerrainSpareUniformOutcome::Patched(TERRAIN_CONTROL_MAP_RETARGET_COUNT)
    );
    assert_eq!(
        TERRAIN_CONTROL_MAP_RETARGET_COUNT, TERRAIN_CONTROL_MAP_MAD_COUNT,
        "the spare-uniform lane retargets every anchored multiplier"
    );

    let mut retargeted = 0usize;
    for revision in &library.revisions {
        let program = &bytes[revision.program..revision.program + revision.length];
        assert!(
            vs30_legality_error(program).is_none(),
            "retargeted program must stay a legal vs_3_0 stream"
        );
        if let Some((src1, src2)) = revision.control {
            retargeted += 1;
            // `c255.xxxx` / `c255.yyyy` — same constant register, which is the legal shape.
            let scale_token = read_u32(&bytes, src1);
            let half_token = read_u32(&bytes, src2);
            assert_eq!(scale_token & 0x7000_0000, 0x2000_0000);
            assert_eq!(scale_token & 0x7FF, u32::from(SPARE_UNIFORM_REGISTER));
            assert_eq!(
                (scale_token >> 16) & 0xFF,
                u32::from(SPARE_UNIFORM_SCALE_COMPONENT) * 0x55,
                "scale reads c255.x"
            );
            assert_eq!(half_token & 0x7FF, u32::from(SPARE_UNIFORM_REGISTER));
            assert_eq!(
                (half_token >> 16) & 0xFF,
                u32::from(SPARE_UNIFORM_HALF_COMPONENT) * 0x55,
                "offset reads c255.y"
            );
        } else {
            // A page-local-only revision keeps its program bytes untouched.
            assert_eq!(
                program,
                &original[revision.program..revision.program + revision.length]
            );
        }
    }
    assert_eq!(retargeted, TERRAIN_CONTROL_MAP_MAD_COUNT);

    // Length-preserving: no `def` inserted and the shared retail constant untouched.
    assert_eq!(bytes.len(), original.len());
    assert_eq!(inv_count(&bytes), inv_count(&original));
    for revision in &library.revisions {
        let program = &bytes[revision.program..revision.program + revision.length];
        assert!(
            !program
                .windows(8)
                .any(|window| window == [0x51, 0x00, 0x00, 0x05, 0xFF, 0x00, 0x0F, 0xA0])
        );
        assert_eq!(
            spare_uniform_retargeted(program).unwrap(),
            revision.control.is_some(),
            "only anchored revisions read the reserved register"
        );
    }
}

#[test]
fn the_creation_time_seam_leaves_a_spare_uniform_program_unchanged() {
    let library = vertex_library(&expected_shapes());
    let mut bytes = library.bytes.clone();
    patch_terrain_control_map_uvs(&mut bytes, true, CITY_METERS).unwrap();
    for revision in &library.revisions {
        let program = &bytes[revision.program..revision.program + revision.length];
        assert_eq!(
            rewrite_terrain_control_map_uv(program, CITY_METERS).unwrap(),
            TerrainControlMapRewrite::NotApplicable,
            "seam 27 must forward a B2-patched program unchanged (no double application)"
        );
    }
}

#[test]
fn an_unavailable_upload_leaves_every_multiplier_retail() {
    let library = vertex_library(&expected_shapes());
    let mut bytes = library.bytes.clone();
    let before = bytes.clone();
    let outcome = patch_terrain_control_map_uvs(&mut bytes, false, CITY_METERS).unwrap();
    assert_eq!(
        outcome,
        TerrainSpareUniformOutcome::Skipped {
            anchors: TERRAIN_CONTROL_MAP_MAD_COUNT,
            reason: "spare-uniform-upload-unavailable",
        }
    );
    assert_eq!(
        bytes, before,
        "no retarget may be written without the upload"
    );
}

#[test]
fn pixel_shader_streams_are_outside_the_vertex_pass() {
    let library = vertex_library(&expected_shapes());
    let mut pixel_words = vec![MAD, output_dest(1, 0xC), temp_src(1, [0, 1, 0, 1])];
    pixel_words.extend([const_src(2, [0, 0, 0, 0]), const_src(2, [1, 1, 1, 1])]);
    pixel_words.push(END);
    let mut bytes = Vec::new();
    let (program, _, pixel_end) = push_program(
        &mut bytes,
        [0x00, 0x03, 0xFF, 0xFF],
        PIXEL_MARKER,
        &pixel_words,
    );
    bytes.extend_from_slice(&library.bytes);
    let before = bytes[program..pixel_end].to_vec();
    patch_terrain_control_map_uvs(&mut bytes, true, CITY_METERS).unwrap();
    assert_eq!(&bytes[program..pixel_end], before.as_slice());
}

#[test]
fn marker_less_vertex_programs_are_left_alone() {
    let library = vertex_library(&expected_shapes());
    let mut instructions = shared_uv_def();
    instructions.extend(page_local_uv_instruction(2));
    instructions.extend(control_map_instruction(2));
    instructions.push(END);
    let mut bytes = library.bytes.clone();
    let (program, _, program_end) = push_program(
        &mut bytes,
        [0x00, 0x03, 0xFE, 0xFF],
        GRASS_MARKER,
        &instructions,
    );
    let before = bytes.clone();
    patch_terrain_control_map_uvs(&mut bytes, true, CITY_METERS).unwrap();
    assert_eq!(&bytes[program..program_end], &before[program..program_end]);
}

#[test]
fn the_pass_fails_closed_on_the_verified_counts() {
    let mut shapes = expected_shapes();
    shapes.pop();
    let too_few = vertex_library(&shapes);
    let mut bytes = too_few.bytes.clone();
    let before = bytes.clone();
    let error = patch_terrain_control_map_uvs(&mut bytes, true, CITY_METERS).unwrap_err();
    assert!(error.contains("exactly 21"), "{error}");
    assert!(error.contains("found 20"), "{error}");
    assert_eq!(bytes, before);

    let too_many = vertex_library(&[RevisionShape::ControlMap; 22]);
    let mut bytes = too_many.bytes.clone();
    let before = bytes.clone();
    let error = patch_terrain_control_map_uvs(&mut bytes, true, CITY_METERS).unwrap_err();
    assert!(error.contains("found 22"), "{error}");
    assert_eq!(bytes, before);

    // 21 revisions but only 17 anchored multipliers.
    let mut shapes = vec![RevisionShape::ControlMap; 17];
    shapes.extend([RevisionShape::NoControlMap; 4]);
    let short = vertex_library(&shapes);
    let mut bytes = short.bytes.clone();
    let before = bytes.clone();
    let error = patch_terrain_control_map_uvs(&mut bytes, true, CITY_METERS).unwrap_err();
    assert!(error.contains("exactly 18"), "{error}");
    assert!(error.contains("found 17"), "{error}");
    assert_eq!(bytes, before);
}

#[test]
fn the_pass_rejects_a_malformed_marked_revision_without_rewriting() {
    let library = vertex_library(&expected_shapes());
    let mut bytes = library.bytes.clone();
    // Drop the final END token: the declared length no longer terminates with END.
    bytes.truncate(bytes.len() - 4);
    let before = bytes.clone();
    let error = patch_terrain_control_map_uvs(&mut bytes, true, CITY_METERS).unwrap_err();
    assert!(error.contains("vs_3_0"), "{error}");
    assert_eq!(bytes, before);
}

#[test]
fn a_second_application_is_recognised_and_rejected() {
    let library = vertex_library(&expected_shapes());
    let mut bytes = library.bytes.clone();
    patch_terrain_control_map_uvs(&mut bytes, true, CITY_METERS).unwrap();
    let patched = bytes.clone();
    let error = patch_terrain_control_map_uvs(&mut bytes, true, CITY_METERS).unwrap_err();
    assert!(
        error.contains("already carries the spare-uniform retarget"),
        "{error}"
    );
    assert_eq!(bytes, patched);
}

#[test]
fn a_program_that_already_reads_the_reserved_register_is_refused() {
    let library = vertex_library(&expected_shapes());
    // Make the first revision read `c255` outside its `mad`, which proves the register is not ours.
    let first = &library.revisions[0];
    let mut bytes = library.bytes.clone();
    // version(4) + `DBUG` comment block(8 + 12) + two `def`s(24 each) + page-local `mad`(20) +
    // the first `ADD`'s constant source word.
    let add_source = first.program + 4 + 8 + HEIGHT_MAP_MARKER.len() + 24 + 24 + 20 + 12;
    let token = const_src(u32::from(SPARE_UNIFORM_REGISTER), [0, 0, 0, 0]);
    bytes[add_source..add_source + 4].copy_from_slice(&token.to_le_bytes());
    let error = patch_terrain_control_map_uvs(&mut bytes, true, CITY_METERS).unwrap_err();
    assert!(error.contains("reserved spare register c255"), "{error}");
}

/// The `regionCityRoads` consumer family is reported fail-closed, never retargeted on a guess.
///
/// No compiled `vs_3_0`/`ps_3_0` program of the digest-pinned `0x40212004` library names the layer
/// (the name occurs only in the runtime RenderScript graphs, which bind it to whole passes), so the
/// mount line and the targeted `REGION_UV region-paths=…` line must report it unavailable while the
/// shipped mount transform keeps every program retail for that family.
#[test]
fn the_region_paths_family_is_reported_unavailable_and_never_retargeted() {
    assert_eq!(REGION_PATHS_FAMILY, "region-paths");
    assert_eq!(REGION_PATHS_UNAVAILABLE_REASON, "no-shader-def-anchor");
    assert_eq!(
        mount_families_text("terrain:18", "ground-decal:9", 1, 12),
        "terrain:18,ground-decal:9,billboard:runtime,decal:1,lot-uv:12,region-paths:unavailable"
    );
    assert_eq!(
        mount_families_text("terrain:0/18-retail", "ground-decal:0/9-retail", 1, 12),
        "terrain:0/18-retail,ground-decal:0/9-retail,billboard:runtime,decal:1,lot-uv:12,\
         region-paths:unavailable"
    );
    assert_eq!(
        region_paths_unavailable_line(CITY_METERS),
        "REGION_UV region-paths=unavailable side=8192 reason=no-shader-def-anchor"
    );
    // The mount transform has no region-paths rewrite: a synthetic payload only loses the 18
    // terrain anchors, so the family status is purely informational and cannot corrupt bytes.
    let library = vertex_library(&expected_shapes());
    let mut bytes = library.bytes.clone();
    let retail = bytes.clone();
    patch_terrain_control_map_uvs(&mut bytes, true, CITY_METERS).unwrap();
    assert_eq!(
        bytes
            .windows(4)
            .filter(|window| *window == INV_2048_BITS.to_le_bytes())
            .count(),
        retail
            .windows(4)
            .filter(|window| *window == INV_2048_BITS.to_le_bytes())
            .count(),
        "the shared 1/2048 DEF stays retail for non-anchored readers"
    );
}

#[test]
fn every_compiled_ground_uv_anchor_is_retargeted_at_the_reserved_ground_register() {
    let (mut bytes, revisions) = ground_library();
    let original = bytes.clone();
    let outcome = patch_ground_decal_uvs(&mut bytes, true, CITY_METERS).unwrap();
    assert_eq!(
        outcome,
        SpareUniformOutcome::Patched(GROUND_DECAL_ANCHOR_COUNT)
    );
    assert_eq!(
        bytes.len(),
        original.len(),
        "the retarget is length-preserving"
    );
    assert_eq!(
        inv_count(&bytes),
        inv_count(&original),
        "the retail 1/2048 DEF stays untouched for every other reader"
    );
    for revision in &revisions {
        let program = &bytes[revision.program..revision.program + revision.length];
        assert!(
            vs30_legality_error(program).is_none(),
            "retargeted ground program must stay a legal vs_3_0 stream"
        );
        let scale = read_u32(&bytes, revision.src1);
        let half = read_u32(&bytes, revision.src2);
        assert_eq!(scale & 0x7000_0000, 0x2000_0000);
        assert_eq!(half & 0x7000_0000, 0x2000_0000);
        assert_eq!(scale & 0x7FF, u32::from(SPARE_GROUND_UNIFORM_REGISTER));
        assert_eq!(half & 0x7FF, u32::from(SPARE_GROUND_UNIFORM_REGISTER));
        assert_eq!(
            (scale >> 16) & 0xFF,
            u32::from(SPARE_GROUND_SCALE_COMPONENT) * 0x55,
            "the multiplier reads c254.x"
        );
        assert_eq!(
            (half >> 16) & 0xFF,
            u32::from(SPARE_GROUND_HALF_COMPONENT) * 0x55,
            "the 0.5 offset reads c254.y"
        );
        assert_eq!(
            ground_uv_anchors(&ground_uv_instructions(program)),
            vec![revision.src1 - revision.program],
            "exactly one reserved ground anchor survives per program"
        );
        assert!(ground_uv_retargeted(program).unwrap());
    }
}

/// Decode one program's instruction tokens for anchor assertions.
fn ground_uv_instructions(program: &[u8]) -> Vec<crate::shader_bytecode::Instruction> {
    let instruction = {
        let mut cursor = 4;
        loop {
            let token = read_u32(program, cursor);
            if (token & 0xFFFF) != 0xFFFE {
                break cursor;
            }
            cursor += 4 * (1 + (token >> 16) as usize);
        }
    };
    crate::shader_bytecode::instructions_from(program, instruction)
        .expect("framed instruction stream")
        .0
}

#[test]
fn an_unavailable_upload_leaves_every_ground_uv_multiplier_retail() {
    let (mut bytes, _) = ground_library();
    let before = bytes.clone();
    let outcome = patch_ground_decal_uvs(&mut bytes, false, CITY_METERS).unwrap();
    assert_eq!(
        outcome,
        SpareUniformOutcome::Skipped {
            anchors: GROUND_DECAL_ANCHOR_COUNT,
            reason: "ground-decal-upload-unavailable",
        }
    );
    assert_eq!(
        bytes, before,
        "no ground retarget may be written without the upload"
    );
}

#[test]
fn a_second_ground_application_is_recognised_and_rejected() {
    let (mut bytes, _) = ground_library();
    patch_ground_decal_uvs(&mut bytes, true, CITY_METERS).unwrap();
    let patched = bytes.clone();
    let error = patch_ground_decal_uvs(&mut bytes, true, CITY_METERS).unwrap_err();
    assert!(
        error.contains("already carries the ground-decal retarget"),
        "{error}"
    );
    assert_eq!(bytes, patched);
}

#[test]
fn the_ground_pass_fails_closed_on_the_verified_counts() {
    for programs in [
        GROUND_DECAL_PROGRAM_COUNT - 1,
        GROUND_DECAL_PROGRAM_COUNT + 1,
    ] {
        let mut bytes = Vec::new();
        for _ in 0..programs {
            let mut instructions = ground_uv_def();
            instructions.extend(ground_uv_instruction());
            instructions.push(END);
            push_program(
                &mut bytes,
                [0x00, 0x03, 0xFE, 0xFF],
                GROUND_MARKER,
                &instructions,
            );
        }
        let before = bytes.clone();
        let error = patch_ground_decal_uvs(&mut bytes, true, CITY_METERS).unwrap_err();
        assert!(error.contains("ground-decal"), "{error}");
        assert_eq!(bytes, before);
    }
}

#[test]
fn a_ground_program_that_already_reads_the_reserved_ground_register_is_refused() {
    let mut bytes = Vec::new();
    for index in 0..GROUND_DECAL_PROGRAM_COUNT {
        let mut instructions = ground_uv_def();
        if index == 0 {
            // A retail program that already reads `c254` outside its anchor must be refused.
            instructions.extend([
                ADD,
                temp_dest(3, 0x1),
                temp_src(1, [0, 0, 0, 0]),
                const_src(u32::from(SPARE_GROUND_UNIFORM_REGISTER), [0, 0, 0, 0]),
            ]);
        }
        instructions.extend(ground_uv_instruction());
        instructions.push(END);
        push_program(
            &mut bytes,
            [0x00, 0x03, 0xFE, 0xFF],
            GROUND_MARKER,
            &instructions,
        );
    }
    let error = patch_ground_decal_uvs(&mut bytes, true, CITY_METERS).unwrap_err();
    assert!(error.contains("reserved ground register c254"), "{error}");
}

/// The terrain and ground families are disjoint: the terrain `.zw` pass never touches the `.xy`
/// ground anchors, and the ground pass never touches the terrain `.zw` anchors.
#[test]
fn the_terrain_and_ground_families_do_not_overlap() {
    let terrain = vertex_library(&expected_shapes());
    let (ground, _) = ground_library();
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&terrain.bytes);
    bytes.extend_from_slice(&ground);
    let ground_offset = terrain.bytes.len();
    let ground_before = bytes[ground_offset..].to_vec();
    let mut data = bytes.clone();
    patch_terrain_control_map_uvs(&mut data, true, CITY_METERS).unwrap();
    assert_eq!(
        &data[ground_offset..],
        ground_before.as_slice(),
        "the terrain pass leaves the ground family byte-identical"
    );
    patch_ground_decal_uvs(&mut data, true, CITY_METERS).unwrap();
    // The ground pass adds `c254` reads only to the ground programs; the `.zw` terrain anchors
    // keep their `c255` retarget and never read the ground register.
    for revision in &terrain.revisions {
        let program = &data[revision.program..revision.program + revision.length];
        assert!(vs30_legality_error(program).is_none());
        assert!(!ground_uv_retargeted(program).unwrap());
        assert!(
            !program.windows(4).any(|window| {
                let token = u32::from_le_bytes(window.try_into().expect("four bytes"));
                (token >> 28) & 0x7 == 2
                    && (token & 0x7FF) == u32::from(SPARE_GROUND_UNIFORM_REGISTER)
            }),
            "the ground retarget must not write into a terrain program"
        );
    }
}

/// Synthetic compiled pixel cache holding one `controlDecalPS` and twelve lot/overlay
/// `heightMapUV` revisions with retail `1 / 2048` literals, for the decal/lot switches.
fn uv_literal_cache() -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut instructions = vec![0u32; 0x150 / 4];
    instructions[0] = 0x0500_0051;
    instructions[1] = 0xA00F_0001;
    instructions[2] = INV_2048_BITS;
    instructions[3] = 0.5_f32.to_bits();
    instructions[8] = 0.5_f32.to_bits(); // instruction + 0x20
    instructions[0x98 / 4] = 0xA000_0002;
    instructions[0x14C / 4] = 0xA0AA_0003;
    let mut decal_dbug = b"controlMapTexcameraToWorld".to_vec();
    while !decal_dbug.len().is_multiple_of(4) {
        decal_dbug.push(0);
    }
    push_program(
        &mut bytes,
        [0x00, 0x03, 0xFF, 0xFF],
        &decal_dbug,
        &instructions,
    );
    for _ in 0..12 {
        let lot_instructions = [DEF, 0xA00F_0001, INV_2048_BITS, 0, 0, 0];
        push_program(
            &mut bytes,
            [0x00, 0x03, 0xFF, 0xFF],
            HEIGHT_MAP_MARKER,
            &lot_instructions,
        );
    }
    bytes
}

fn count_subslice(haystack: &[u8], needle: &[u8]) -> usize {
    haystack
        .windows(needle.len())
        .filter(|window| *window == needle)
        .count()
}

/// Each disabled family keeps its retail `1 / 2048` literals and the pass still verifies
/// the expected `0` count; enabled families patch exactly one decal and twelve lot components.
#[test]
fn layer_probe_decal_and_lot_switches_keep_retail_literals() {
    let inv_2048 = INV_2048_BITS.to_le_bytes();
    let inv_city = (1.0_f32 / CITY_METERS as f32).to_le_bytes();

    let original = uv_literal_cache();
    assert_eq!(count_subslice(&original, &inv_2048), 13);

    let mut both_off = original.clone();
    assert_eq!(
        patch_compiled_uv_literals(&mut both_off, CITY_METERS, false, false).unwrap(),
        (0, 0)
    );
    assert_eq!(
        both_off, original,
        "both disabled families keep every retail literal"
    );

    let mut decal_off = original.clone();
    assert_eq!(
        patch_compiled_uv_literals(&mut decal_off, CITY_METERS, false, true).unwrap(),
        (0, 12)
    );
    assert_eq!(
        count_subslice(&decal_off, &inv_2048),
        1,
        "decal literal stays retail"
    );
    assert_eq!(count_subslice(&decal_off, &inv_city), 12);

    let mut lot_off = original.clone();
    assert_eq!(
        patch_compiled_uv_literals(&mut lot_off, CITY_METERS, true, false).unwrap(),
        (1, 0)
    );
    assert_eq!(
        count_subslice(&lot_off, &inv_2048),
        12,
        "lot literals stay retail"
    );
    assert_eq!(count_subslice(&lot_off, &inv_city), 1);

    let mut both_on = original;
    assert_eq!(
        patch_compiled_uv_literals(&mut both_on, CITY_METERS, true, true).unwrap(),
        (1, 12)
    );
    assert_eq!(count_subslice(&both_on, &inv_2048), 0);
    assert_eq!(count_subslice(&both_on, &inv_city), 13);
}
