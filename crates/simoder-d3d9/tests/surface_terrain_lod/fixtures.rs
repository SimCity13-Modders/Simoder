//! Structurally exact pixel-cache fixtures for the offline r7 terrain-LOD tests.
//!
//! The region stamp instruction stream is the **verified retail** stream (696 bytes) extracted
//! from the local `SimCity_App.package`; see `RETAIL_STAMP_INSTRUCTIONS`. Every contour stream is
//! synthetic but carries the retail UV-projection and `-1024.0f` clip instructions, the retail
//! `contourInfo`/`mTextureSize` bindings, and the retail comment/CTAB geometry, so the rewrite
//! sees the same record shapes as the real payload. No game installation is required.

use std::ops::Range;

use simoder_d3d9::{
    CONTOUR_PROGRAMS_PER_QUALITY, ContourUvMode, R7_CONTOUR_CLIP, R7_CONTOUR_DEF, R7_CONTOUR_UV,
    RETAIL_CONTOUR_UV, RETAIL_COPY_CONTROL_INSTRUCTIONS,
};

// ---------------------------------------------------------------------------------------------
// Retail region stamp instruction stream (verified retail data, not synthetic).
// ---------------------------------------------------------------------------------------------

/// `regionStampHeightFromControlPS` retail instruction stream, 696 bytes.
///
/// Extracted from the local retail `0x0469A3F7:0x40212004` quality-0 payload
/// (`C:\Games\SimCity\SimCityData\SimCity_App.package`, build `16.04.11_18.23.25`). Its
/// FNV-1a64 is [`RETAIL_STAMP_FNV1A64`], which the r7 rewrite requires; this constant lets the
/// offline tests exercise that gate without the game installation.
#[rustfmt::skip]
pub const RETAIL_STAMP_INSTRUCTIONS: [u8; 696] = [
    0x51, 0x00, 0x00, 0x05, 0x00, 0x00, 0x0F, 0xA0, 0x00, 0x00, 0x80, 0x3F, 0x00, 0x00, 0x00, 0x40,
    0x81, 0x80, 0x80, 0x3B, 0x00, 0x00, 0x00, 0x39, 0x51, 0x00, 0x00, 0x05, 0x03, 0x00, 0x0F, 0xA0,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x1F, 0x00, 0x00, 0x02, 0x05, 0x00, 0x00, 0x80, 0x00, 0x00, 0x23, 0x90, 0x1F, 0x00, 0x00, 0x02,
    0x00, 0x00, 0x00, 0x80, 0x00, 0x10, 0x03, 0x90, 0x1F, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x90,
    0x00, 0x08, 0x0F, 0xA0, 0x1F, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x90, 0x01, 0x08, 0x0F, 0xA0,
    0x5B, 0x00, 0x00, 0x02, 0x00, 0x00, 0x23, 0x80, 0x00, 0x00, 0xE4, 0x90, 0x02, 0x00, 0x00, 0x03,
    0x00, 0x00, 0x2C, 0x80, 0x00, 0x00, 0x55, 0xA0, 0x00, 0x10, 0x44, 0x90, 0x02, 0x00, 0x00, 0x03,
    0x00, 0x00, 0x3C, 0x80, 0x00, 0x00, 0xE4, 0x80, 0x02, 0x00, 0x44, 0xA1, 0x02, 0x00, 0x00, 0x03,
    0x01, 0x00, 0x33, 0x80, 0x00, 0x00, 0x00, 0xA0, 0x00, 0x10, 0xE4, 0x91, 0x02, 0x00, 0x00, 0x03,
    0x00, 0x00, 0x2C, 0x80, 0x00, 0x00, 0xE4, 0x80, 0x01, 0x00, 0x44, 0x81, 0x04, 0x00, 0x00, 0x04,
    0x00, 0x00, 0x23, 0x80, 0x00, 0x00, 0xE4, 0x80, 0x00, 0x00, 0xAA, 0x80, 0x00, 0x00, 0xE4, 0x90,
    0x42, 0x00, 0x00, 0x03, 0x01, 0x00, 0x2F, 0x80, 0x00, 0x00, 0xE4, 0x80, 0x01, 0x08, 0xE4, 0xA0,
    0x04, 0x00, 0x00, 0x04, 0x00, 0x00, 0x24, 0x80, 0x01, 0x00, 0x55, 0x80, 0x00, 0x00, 0xAA, 0xA0,
    0x01, 0x00, 0x00, 0x80, 0x04, 0x00, 0x00, 0x04, 0x00, 0x00, 0x24, 0x80, 0x01, 0x00, 0xAA, 0x80,
    0x00, 0x00, 0xFF, 0xA1, 0x00, 0x00, 0xAA, 0x80, 0x42, 0x00, 0x00, 0x03, 0x02, 0x00, 0x2F, 0x80,
    0x00, 0x00, 0xE4, 0x80, 0x00, 0x08, 0xE4, 0xA0, 0x58, 0x00, 0x00, 0x04, 0x00, 0x00, 0x24, 0x80,
    0x01, 0x00, 0xAA, 0x81, 0x02, 0x00, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x80, 0x5C, 0x00, 0x00, 0x02,
    0x01, 0x00, 0x23, 0x80, 0x00, 0x00, 0xE4, 0x90, 0x04, 0x00, 0x00, 0x04, 0x01, 0x00, 0x2C, 0x80,
    0x01, 0x00, 0x44, 0x80, 0x00, 0x00, 0xFF, 0x80, 0x00, 0x00, 0x44, 0x90, 0x04, 0x00, 0x00, 0x04,
    0x00, 0x00, 0x23, 0x80, 0x01, 0x00, 0xE4, 0x80, 0x00, 0x00, 0xFF, 0x80, 0x00, 0x00, 0xE4, 0x80,
    0x42, 0x00, 0x00, 0x03, 0x02, 0x00, 0x2F, 0x80, 0x01, 0x00, 0xEE, 0x80, 0x00, 0x08, 0xE4, 0xA0,
    0x42, 0x00, 0x00, 0x03, 0x01, 0x00, 0x2F, 0x80, 0x01, 0x00, 0xEE, 0x80, 0x01, 0x08, 0xE4, 0xA0,
    0x04, 0x00, 0x00, 0x04, 0x00, 0x00, 0x28, 0x80, 0x01, 0x00, 0x55, 0x80, 0x00, 0x00, 0xAA, 0xA0,
    0x01, 0x00, 0x00, 0x80, 0x04, 0x00, 0x00, 0x04, 0x00, 0x00, 0x28, 0x80, 0x01, 0x00, 0xAA, 0x80,
    0x00, 0x00, 0xFF, 0xA1, 0x00, 0x00, 0xFF, 0x80, 0x58, 0x00, 0x00, 0x04, 0x00, 0x00, 0x28, 0x80,
    0x01, 0x00, 0xAA, 0x81, 0x02, 0x00, 0x00, 0x80, 0x00, 0x00, 0xFF, 0x80, 0x0A, 0x00, 0x00, 0x03,
    0x01, 0x00, 0x21, 0x80, 0x00, 0x00, 0xFF, 0x80, 0x00, 0x00, 0xAA, 0x80, 0x42, 0x00, 0x00, 0x03,
    0x02, 0x00, 0x2F, 0x80, 0x00, 0x00, 0xE4, 0x80, 0x00, 0x08, 0xE4, 0xA0, 0x42, 0x00, 0x00, 0x03,
    0x00, 0x00, 0x2F, 0x80, 0x00, 0x00, 0xE4, 0x80, 0x01, 0x08, 0xE4, 0xA0, 0x04, 0x00, 0x00, 0x04,
    0x00, 0x00, 0x21, 0x80, 0x00, 0x00, 0x55, 0x80, 0x00, 0x00, 0xAA, 0xA0, 0x00, 0x00, 0x00, 0x80,
    0x04, 0x00, 0x00, 0x04, 0x00, 0x00, 0x21, 0x80, 0x00, 0x00, 0xAA, 0x80, 0x00, 0x00, 0xFF, 0xA1,
    0x00, 0x00, 0x00, 0x80, 0x58, 0x00, 0x00, 0x04, 0x00, 0x00, 0x21, 0x80, 0x00, 0x00, 0xAA, 0x81,
    0x02, 0x00, 0x00, 0x80, 0x00, 0x00, 0x00, 0x80, 0x42, 0x00, 0x00, 0x03, 0x02, 0x00, 0x2F, 0x80,
    0x00, 0x00, 0xE4, 0x90, 0x00, 0x08, 0xE4, 0xA0, 0x42, 0x00, 0x00, 0x03, 0x03, 0x00, 0x2F, 0x80,
    0x00, 0x00, 0xE4, 0x90, 0x01, 0x08, 0xE4, 0xA0, 0x04, 0x00, 0x00, 0x04, 0x00, 0x00, 0x22, 0x80,
    0x03, 0x00, 0x55, 0x80, 0x00, 0x00, 0xAA, 0xA0, 0x03, 0x00, 0x00, 0x80, 0x04, 0x00, 0x00, 0x04,
    0x00, 0x00, 0x22, 0x80, 0x03, 0x00, 0xAA, 0x80, 0x00, 0x00, 0xFF, 0xA1, 0x00, 0x00, 0x55, 0x80,
    0x58, 0x00, 0x00, 0x04, 0x00, 0x00, 0x22, 0x80, 0x03, 0x00, 0xAA, 0x81, 0x02, 0x00, 0x00, 0x80,
    0x00, 0x00, 0x55, 0x80, 0x0A, 0x00, 0x00, 0x03, 0x01, 0x00, 0x22, 0x80, 0x00, 0x00, 0x00, 0x80,
    0x00, 0x00, 0x55, 0x80, 0x0A, 0x00, 0x00, 0x03, 0x00, 0x00, 0x21, 0x80, 0x01, 0x00, 0x00, 0x80,
    0x01, 0x00, 0x55, 0x80, 0x04, 0x00, 0x00, 0x04, 0x00, 0x08, 0x21, 0x80, 0x00, 0x00, 0x00, 0x80,
    0x01, 0x00, 0x00, 0xA0, 0x01, 0x00, 0x55, 0xA0, 0x01, 0x00, 0x00, 0x02, 0x00, 0x08, 0x2E, 0x80,
    0x03, 0x00, 0x00, 0xA0, 0xFF, 0xFF, 0x00, 0x00,
];

// ---------------------------------------------------------------------------------------------
// Pixel-cache framing helpers.
// ---------------------------------------------------------------------------------------------

/// Offset of the 740-byte control-map slot: 64 bytes of prefix plus its big-endian length word.
pub const SLOT_START: usize = 68;
/// Retail `copyControlMapToHeightMap` slot size.
pub const SLOT_SIZE: usize = 740;

/// Append one D3D9 comment block (`token`, four-character code, dword-aligned payload).
fn push_comment_block(bytes: &mut Vec<u8>, fourcc: &[u8; 4], payload: &[u8]) {
    let total = 8 + payload.len();
    assert_eq!(
        total % 4,
        0,
        "comment payload must keep the block DWORD aligned"
    );
    let token = (((total / 4 - 1) as u32) << 16) | 0xFFFE;
    bytes.extend_from_slice(&token.to_le_bytes());
    bytes.extend_from_slice(fourcc);
    bytes.extend_from_slice(payload);
}

/// Zero-pad `content` to `total` bytes, asserting it fits.
fn padded(content: &[u8], total: usize) -> Vec<u8> {
    assert!(content.len() <= total);
    let mut out = content.to_vec();
    out.resize(total, 0);
    out
}

/// One `CTAB` comment block of exactly `total` bytes carrying `bindings`.
fn ctab_block(bindings: &[u8], total: usize) -> Vec<u8> {
    assert!(total >= 8 && total.is_multiple_of(4));
    let mut block = Vec::with_capacity(total);
    push_comment_block(&mut block, b"CTAB", &padded(bindings, total - 8));
    assert_eq!(block.len(), total);
    block
}

/// One compiled program (`version`, comment chain, instructions) appended in place.
fn push_program(
    bytes: &mut Vec<u8>,
    dbug: &[u8],
    ctab: &[u8],
    instructions: &[u8],
) -> ProgramRange {
    let start = bytes.len();
    bytes.extend_from_slice(&[0x00, 0x03, 0xFF, 0xFF]);
    push_comment_block(bytes, b"DBUG", dbug);
    let ctab_start = bytes.len();
    bytes.extend_from_slice(ctab);
    let ctab_range = ctab_start..bytes.len();
    let instructions_at = bytes.len();
    bytes.extend_from_slice(instructions);
    ProgramRange {
        start,
        end: bytes.len(),
        ctab: ctab_range,
        instructions: instructions_at,
    }
}

/// Offsets of one program inside a fixture.
#[derive(Debug, Clone)]
pub struct ProgramRange {
    pub start: usize,
    pub end: usize,
    pub ctab: Range<usize>,
    pub instructions: usize,
}

/// Retail clip operand `v1` (`0x9BE4_0001`) for the clip instruction.
const RETAIL_CLIP_V1: u32 = 0x9BE4_0001;

/// `def c0` with a `-1024.0f` component plus `def c10`, the retail UV/clip pair, and filler.
///
/// Returns the instruction stream and the body the r7 rewrite must emit for it.
fn contour_stream(variant: usize) -> (Vec<u8>, Vec<u32>) {
    let component = variant % 4;
    let mut clip_constant = [1.0_f32, 2.0, 3.0, 4.0];
    clip_constant[component] = -1024.0;
    let mut definition = vec![0x0500_0051, 0xA00F_0000];
    definition.extend(clip_constant.iter().map(|value| value.to_bits()));
    let size = vec![
        0x0500_0051,
        0xA00F_000A,
        (128.0 + variant as f32).to_bits(),
        0,
        0,
        0,
    ];
    let swizzle = (component as u32) * 0x55;
    let negative_extent = 0xA000_0000 | (swizzle << 16);
    let clip = [0x0300_0002, 0x8023_0000, negative_extent, RETAIL_CLIP_V1];
    let filler = [0x0200_0001, 0x800F_0000, 0xA0E4_0001];

    let mut words = Vec::new();
    words.extend(&definition);
    words.extend(&size);
    words.extend(RETAIL_CONTOUR_UV);
    words.extend(clip);
    words.extend(filler);
    words.push(0xFFFF);

    let bytes = words.iter().flat_map(|word| word.to_le_bytes()).collect();

    let mut expected = Vec::new();
    expected.extend(R7_CONTOUR_DEF);
    expected.extend(&definition);
    expected.extend(&size);
    expected.extend(R7_CONTOUR_UV);
    expected.extend(R7_CONTOUR_CLIP);
    expected.extend(filler);
    expected.push(0xFFFF);
    (bytes, expected)
}

/// Body the r7 rewrite must emit for synthetic contour `variant` under `uv_mode`.
pub fn expected_contour_body(variant: usize, uv_mode: ContourUvMode) -> Vec<u32> {
    let (_, mut body) = contour_stream(variant);
    if uv_mode == ContourUvMode::RegionUvScaled {
        let position = body
            .windows(R7_CONTOUR_UV.len())
            .position(|window| window == R7_CONTOUR_UV)
            .expect("default expected body carries the r7 UV instruction");
        body.splice(position..position + R7_CONTOUR_UV.len(), RETAIL_CONTOUR_UV);
    }
    body
}

/// Comment sizes that mirror the retail record geometry (comments in, CTAB block included).
const COMMENT_SIZES: [[usize; 4]; 4] = [
    [5196, 6028, 4392, 5224],
    [5508, 6276, 4704, 5472],
    [5508, 6276, 4704, 5472],
    [5508, 6276, 4704, 5472],
];
/// Retail CTAB block sizes per quality instance.
const CTAB_SIZES: [[usize; 4]; 4] = [
    [1096, 1096, 960, 960],
    [1152, 1152, 1016, 1016],
    [1152, 1152, 1016, 1016],
    [1152, 1152, 1016, 1016],
];

/// A pixel cache carrying the region stamp program plus four contour programs.
pub struct LodCache {
    pub bytes: Vec<u8>,
    /// Region stamp program.
    pub stamp: ProgramRange,
    /// The four contour programs, in scan order.
    pub contours: Vec<ProgramRange>,
    /// Body the r7 rewrite must emit for each contour, in scan order.
    pub expected_bodies: Vec<Vec<u32>>,
}

/// Build the r7 fixture for one retail quality instance.
///
/// `comment_size` mirrors the retail comment chain, so the replacement padding is the same shape
/// as on the real payload.
pub fn lod_cache(quality: usize) -> LodCache {
    let mut bytes = vec![0xAA; 32];
    let stamp = push_program(
        &mut bytes,
        &padded(b"regionStampHeightFromControlPS", 1220),
        &ctab_block(b"blitInfo\0controlMap\0srcMap\0renderTargetInfo0\0", 340),
        &RETAIL_STAMP_INSTRUCTIONS,
    );

    let mut contours = Vec::with_capacity(CONTOUR_PROGRAMS_PER_QUALITY);
    let mut expected_bodies = Vec::with_capacity(CONTOUR_PROGRAMS_PER_QUALITY);
    for variant in 0..CONTOUR_PROGRAMS_PER_QUALITY {
        let (instructions, expected) = contour_stream(variant);
        let comment_size = COMMENT_SIZES[quality][variant];
        let ctab_size = CTAB_SIZES[quality][variant];
        let dbug = padded(b"contourMap\0", comment_size - ctab_size);
        let ctab = ctab_block(b"contourInfo\0mTextureSize\0", ctab_size);
        contours.push(push_program(&mut bytes, &dbug, &ctab, &instructions));
        expected_bodies.push(expected);
    }
    LodCache {
        bytes,
        stamp,
        contours,
        expected_bodies,
    }
}

/// One synthetic `vs_3_0` terrain revision shape, mirroring the verified retail families.
#[derive(Clone, Copy)]
enum VsRevisionShape {
    /// Shared `1 / 2048` `DEF` plus a spare height-`DEF` component: retargetable.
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

/// Instruction words of one synthetic terrain `vs_3_0` revision.
fn vs_revision_words(shape: VsRevisionShape) -> Vec<u32> {
    match shape {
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
            words.push(VS_END);
            words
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
            words.push(VS_END);
            words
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
            words
        }
    }
}

/// Append one synthetic `heightMapUV` `vs_3_0` revision (version token, `DBUG` chain, instructions).
fn push_terrain_vs_program(bytes: &mut Vec<u8>, shape: VsRevisionShape) {
    // Real pixel-cache programs are preceded by their big-endian declared length word, which is the
    // mount lane's framing authority.
    let length_at = bytes.len();
    bytes.extend_from_slice(&[0u8; 4]);
    let program = bytes.len();
    bytes.extend_from_slice(&[0x00, 0x03, 0xFE, 0xFF]);
    push_comment_block(bytes, b"DBUG", b"heightMapUV\0");
    for word in vs_revision_words(shape) {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    let length = (bytes.len() - program) as u32;
    bytes[length_at..length_at + 4].copy_from_slice(&length.to_be_bytes());
}

/// Append the verified 21-revision terrain vertex family plus the 9 compiled ground-decal
/// `vs_3_0` revisions (`lotInstanceInfo`).
fn push_terrain_vs_family(bytes: &mut Vec<u8>) {
    for shape in [VsRevisionShape::Retargetable; 6]
        .into_iter()
        .chain([VsRevisionShape::NoSpareConstant; 12])
        .chain([VsRevisionShape::NoControlMap; 3])
    {
        push_terrain_vs_program(bytes, shape);
    }
    for _ in 0..9 {
        let length_at = bytes.len();
        bytes.extend_from_slice(&[0u8; 4]);
        let program = bytes.len();
        bytes.extend_from_slice(&[0x00, 0x03, 0xFE, 0xFF]);
        push_comment_block(bytes, b"DBUG", b"lotInstanceInfo\0");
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
            VS_END,
        ]);
        for word in words {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        let length = (bytes.len() - program) as u32;
        bytes[length_at..length_at + 4].copy_from_slice(&length.to_be_bytes());
    }
}

/// One retail pixel cache with the control-map slot, decal, twelve UV programs, the r7 programs and
/// the 21-revision terrain vertex family.
pub struct SurfaceCache {
    pub bytes: Vec<u8>,
    pub decal: ProgramRange,
    pub uv: Vec<ProgramRange>,
    pub lod: LodCache,
}

/// Decal program instructions: world-to-UV `1/2048`, clip `1024`, bias register swap sites.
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

/// One lot/overlay UV constant definition (`def` with four `1/2048` components).
fn lot_uv_instructions() -> Vec<u8> {
    let mut instructions = vec![0_u8; 24];
    instructions[0..4].copy_from_slice(&0x0500_0051_u32.to_le_bytes());
    for component in 0..4 {
        let at = 8 + component * 4;
        instructions[at..at + 4].copy_from_slice(&(1.0_f32 / 2048.0).to_le_bytes());
    }
    instructions
}

/// Build a complete synthetic pixel cache for one quality instance.
pub fn surface_cache(quality: usize) -> SurfaceCache {
    let lod = lod_cache(quality);
    let mut bytes = vec![0_u8; SLOT_START - 4];
    bytes.extend_from_slice(&(SLOT_SIZE as u32).to_be_bytes());
    let mut slot = Vec::with_capacity(SLOT_SIZE);
    slot.extend_from_slice(&[0x00, 0x03, 0xFF, 0xFF]);
    slot.extend_from_slice(&0x0003_FFFE_u32.to_le_bytes());
    slot.extend_from_slice(b"CCM4\0\0\0\0\0\0\0\0");
    let mut ctab = Vec::with_capacity(148);
    ctab.extend_from_slice(&0x0024_FFFE_u32.to_le_bytes());
    ctab.extend_from_slice(b"CTAB");
    ctab.extend(std::iter::repeat_n(0x5A_u8, 140));
    slot.extend_from_slice(&ctab);
    slot.extend_from_slice(&0x0070_FFFE_u32.to_le_bytes());
    slot.extend(std::iter::repeat_n(0u8, 448));
    slot.extend_from_slice(&RETAIL_COPY_CONTROL_INSTRUCTIONS);
    assert_eq!(slot.len(), SLOT_SIZE);
    bytes.extend_from_slice(&slot);

    let decal = push_program(
        &mut bytes,
        b"controlMapTex cameraToWorld\0\0\0\0\0",
        &ctab_block(b"controlDecalPS", 64),
        &decal_instructions(),
    );
    // Retail has thirteen `heightMapUV`/`topDownUV` programs holding exactly twelve `1/2048`
    // constant words; three four-component definitions reproduce that verified count.
    let mut uv = Vec::new();
    for _ in 0..3 {
        uv.push(push_program(
            &mut bytes,
            b"heightMapUV\0",
            &ctab_block(b"heightMapUV", 64),
            &lot_uv_instructions(),
        ));
    }
    // The r7 programs live in the same cache; append them after the control-map programs.
    let mut appended = Vec::new();
    let stamp = push_program(
        &mut appended,
        &padded(b"regionStampHeightFromControlPS", 1220),
        &ctab_block(b"blitInfo\0controlMap\0srcMap\0renderTargetInfo0\0", 340),
        &RETAIL_STAMP_INSTRUCTIONS,
    );
    let mut contours = Vec::new();
    for variant in 0..CONTOUR_PROGRAMS_PER_QUALITY {
        let (instructions, _) = contour_stream(variant);
        contours.push(push_program(
            &mut appended,
            &padded(
                b"contourMap\0",
                COMMENT_SIZES[quality][variant] - CTAB_SIZES[quality][variant],
            ),
            &ctab_block(b"contourInfo\0mTextureSize\0", CTAB_SIZES[quality][variant]),
            &instructions,
        ));
    }
    let shift = bytes.len();
    bytes.extend_from_slice(&appended);
    let mut lod = lod;
    lod.stamp = shift_range(&stamp, shift);
    lod.contours = contours
        .iter()
        .map(|range| shift_range(range, shift))
        .collect();
    lod.bytes = Vec::new();
    push_terrain_vs_family(&mut bytes);
    SurfaceCache {
        bytes,
        decal,
        uv,
        lod,
    }
}

/// Translate a program range from the appended buffer into the assembled cache.
fn shift_range(range: &ProgramRange, shift: usize) -> ProgramRange {
    ProgramRange {
        start: range.start + shift,
        end: range.end + shift,
        ctab: range.ctab.start + shift..range.ctab.end + shift,
        instructions: range.instructions + shift,
    }
}
