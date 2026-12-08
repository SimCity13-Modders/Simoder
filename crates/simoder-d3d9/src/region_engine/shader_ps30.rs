#![forbid(unsafe_code)]

//! Validated 4-sample `ps_3_0` `float32` `copyControlMapToHeightMap` shader bytecode.
//!
//! When `controlMap*` render targets use `float32` (`R32F`) for `4 km`..`32 km` regions,
//! the stock packed `R8G8` decode in `copyControlMapToHeightMap` wraps at `8,031 m` and
//! creates terrain spikes. This module provides a deterministic 4-sample offset `ps_3_0`
//! filter validated through both a D3D9 SM3 instruction-stream parser and
//! [`crate::vftable::inspect_shader_blob`].

use crate::vftable::{ShaderBytecodeSummary, ShaderKind, inspect_shader_blob};

/// Native `copyControlMapToHeightMap` shader name, including its NUL terminator.
///
/// `SC::cGraphicsDataView::CreatePixelShaderCache` (`0x0054_8EBB`) fills a 32-byte
/// NUL-terminated name buffer at `0x0054_8E43` and passes it in `EBX`; the region-engine
/// detour compares exactly these bytes before substituting [`COPY_CONTROL_MAP_FLOAT32_PS30`].
pub const COPY_CONTROL_MAP_SHADER_NAME: &[u8] = b"copyControlMapToHeightMap\0";

/// Whether `shader_name` (name bytes plus NUL terminator) selects the `float32` variant.
///
/// The comparison is a strict equality against [`COPY_CONTROL_MAP_SHADER_NAME`], so a shorter,
/// longer, or prefixed name never matches. Keeping the decision pure lets both `x86_64` and
/// `i686-pc-windows-msvc` tests cover it without entering the native detour.
pub fn is_copy_control_map_shader(shader_name: &[u8]) -> bool {
    shader_name == COPY_CONTROL_MAP_SHADER_NAME
}

/// Validated D3D9 `ps_3_0` bytecode for 4-sample `float32` `copyControlMapToHeightMap`.
///
/// Instruction stream (all D3D9 SM3 lengths in bits `[27:24]`):
/// - `ps_3_0` (`0xFFFF_0300`)
/// - `dcl_texcoord0 v0.xy`: `0x0200_001F, 0x8000_0005, 0x9003_0000`
/// - `dcl_2d s0`: `0x0200_001F, 0x9000_0000, 0xA00F_0800`
/// - `def c0, 0.25, 0.25, 0.25, 0.25`
/// - `def c1, +1/4096, +1/4096, 0.0, 0.0`
/// - `def c2, -1/4096, +1/4096, 0.0, 0.0`
/// - `def c3, +1/4096, -1/4096, 0.0, 0.0`
/// - `def c4, -1/4096, -1/4096, 0.0, 0.0`
/// - 4 offset `add r2.xy, v0, c1..c4` + `texld r1, r2, s0` + `add r0, r0, r1`
/// - `mul oC0, r0, c0`
/// - `end` (`0x0000_FFFF`)
#[rustfmt::skip]
pub const COPY_CONTROL_MAP_FLOAT32_PS30: &[u32] = &[
    0xFFFF_0300, // ps_3_0
    // dcl_texcoord0 v0.xy (2 operand tokens: usage=TEXCOORD(5), dst=v0.xy)
    0x0200_001F, 0x8000_0005, 0x9003_0000,
    // dcl_2d s0 (2 operand tokens: sampler_type=2D, dst=s0)
    0x0200_001F, 0x9000_0000, 0xA00F_0800,
    // def c0, 0.25, 0.25, 0.25, 0.25
    0x0500_0051, 0xA00F_0000, 0x3E80_0000, 0x3E80_0000, 0x3E80_0000, 0x3E80_0000,
    // def c1..c4: 4-tap +/- (1/4096 = 0x3980_0000, -1/4096 = 0xB980_0000) offsets
    0x0500_0051, 0xA00F_0001, 0x3980_0000, 0x3980_0000, 0x0000_0000, 0x0000_0000,
    0x0500_0051, 0xA00F_0002, 0xB980_0000, 0x3980_0000, 0x0000_0000, 0x0000_0000,
    0x0500_0051, 0xA00F_0003, 0x3980_0000, 0xB980_0000, 0x0000_0000, 0x0000_0000,
    0x0500_0051, 0xA00F_0004, 0xB980_0000, 0xB980_0000, 0x0000_0000, 0x0000_0000,
    // tap 0: add r2.xy, v0, c1 ; texld r0, r2, s0
    0x0300_0002, 0x8003_0002, 0x90E4_0000, 0xA0E4_0001,
    0x0300_0042, 0x800F_0000, 0x80E4_0002, 0xA0E4_0800,
    // tap 1: add r2.xy, v0, c2 ; texld r1, r2, s0 ; add r0, r0, r1
    0x0300_0002, 0x8003_0002, 0x90E4_0000, 0xA0E4_0002,
    0x0300_0042, 0x800F_0001, 0x80E4_0002, 0xA0E4_0800,
    0x0300_0002, 0x800F_0000, 0x80E4_0000, 0x80E4_0001,
    // tap 2: add r2.xy, v0, c3 ; texld r1, r2, s0 ; add r0, r0, r1
    0x0300_0002, 0x8003_0002, 0x90E4_0000, 0xA0E4_0003,
    0x0300_0042, 0x800F_0001, 0x80E4_0002, 0xA0E4_0800,
    0x0300_0002, 0x800F_0000, 0x80E4_0000, 0x80E4_0001,
    // tap 3: add r2.xy, v0, c4 ; texld r1, r2, s0 ; add r0, r0, r1
    0x0300_0002, 0x8003_0002, 0x90E4_0000, 0xA0E4_0004,
    0x0300_0042, 0x800F_0001, 0x80E4_0002, 0xA0E4_0800,
    0x0300_0002, 0x800F_0000, 0x80E4_0000, 0x80E4_0001,
    // mul oC0, r0, c0
    0x0300_0005, 0x800F_0800, 0x80E4_0000, 0xA0E4_0000,
    // end
    0x0000_FFFF,
];

/// Validate D3D9 SM3 instruction-token framing (`ps_3_0` header, per-instruction DWORD
/// counts in bits `[27:24]`, and trailing `0x0000_FFFF` end token).
pub fn validate_ps30_token_stream(words: &[u32]) -> Result<usize, String> {
    if words.first().copied() != Some(0xFFFF_0300) {
        return Err("missing ps_3_0 version token 0xFFFF0300".into());
    }
    let mut idx = 1usize;
    let mut instructions = 0usize;
    while idx < words.len() {
        let op = words[idx];
        if op == 0x0000_FFFF {
            return if idx + 1 == words.len() {
                Ok(instructions)
            } else {
                Err("trailing tokens after ps_3_0 END token".into())
            };
        }
        let operand_len = ((op >> 24) & 0x0F) as usize;
        if operand_len == 0 || idx + 1 + operand_len >= words.len() {
            return Err(format!("invalid operand length {operand_len} at word {idx}"));
        }
        idx += 1 + operand_len;
        instructions += 1;
    }
    Err("missing ps_3_0 END token 0x0000FFFF".into())
}

/// Return the little-endian byte stream of [`COPY_CONTROL_MAP_FLOAT32_PS30`] after verifying
/// both its SM3 instruction framing and [`inspect_shader_blob`].
pub fn copy_control_map_float32_ps30_bytes() -> Result<(Vec<u8>, ShaderBytecodeSummary), String> {
    validate_ps30_token_stream(COPY_CONTROL_MAP_FLOAT32_PS30)?;
    let mut bytes = Vec::with_capacity(COPY_CONTROL_MAP_FLOAT32_PS30.len() * 4);
    for &dword in COPY_CONTROL_MAP_FLOAT32_PS30 {
        bytes.extend_from_slice(&dword.to_le_bytes());
    }
    let total_len = u32::try_from(bytes.len() + 4)
        .map_err(|_| "shader bytecode exceeds u32 length".to_string())?;
    let mut container = Vec::with_capacity(bytes.len() + 4);
    container.extend_from_slice(&total_len.to_le_bytes());
    container.extend_from_slice(&bytes);

    let summary = inspect_shader_blob(&container)
        .ok_or_else(|| "COPY_CONTROL_MAP_FLOAT32_PS30 failed D3D9 shader validation".to_string())?;
    if summary.kind != ShaderKind::Pixel || summary.major_version != 3 || summary.minor_version != 0
    {
        return Err(format!("unexpected shader summary: {summary:?}"));
    }
    Ok((bytes, summary))
}
