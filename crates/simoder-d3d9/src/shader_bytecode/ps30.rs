#![forbid(unsafe_code)]

//! Universal `ps_3_0` and `vs_3_0` bytecode transformation for the unified chunk renderer.
//!
//! Retail SimCity shaders bake world-extent constants (`1/2048`, `1/1024`, `±1024`) into read-only
//! `def` literals across both precompiled `0x40212004` cache payloads and runtime `D3DXCompileShader`
//! programs (`regionDecalSetupSHParams`, `regionDecalProject`, `combineEcoMapsForLayers`,
//! `terrainDataViewBlendOverlayPS`, grass billboards). Baking city-specific numbers into `def`s
//! breaks seamless city switching (`2 km ↔ 4 km ↔ 8 km ↔ 32 km ↔ RegionView`) because D3D9 shaders
//! are compiled once per device lifetime.
//!
//! This module retargets every verified world-UV and world-clip instruction (length-preserving,
//! respecting the D3D9 SM 3.0 one-constant-register-per-instruction rule) onto Simoder's globally
//! verified-free constant banks:
//!
//! - **PS bank `c218..=c222`** (measured `highest_used_c = 35` across all 2 376 retail `ps_3_0`
//!   programs in `q0..q3`; `c223` stays untouched for the `r7` contour data-view `DEF`):
//!   - `c222 = [1/side, 0.5, side/2, -side]` (`controlDecalPS`, `lot-uv`, `terrainDataView*`)
//!   - `c218 = [2/side, 0.5, side/2, 1.0]` (`regionDecalSetupSHParams`/`regionDecalProject` `1/1024`)
//! - **VS bank `c250..=c255`** (verified 0 uses across all 6 781 retail `vs_3_0` programs in `q0..q3`):
//!   - `c255 = [1/side, 0.5, 1/side, 0.5]` (terrain control-map `mad`, compiled and runtime
//!     grass billboard, and compiled height-map lookup `mad`s)
//!   - `c254 = [1/side, 0.5, 0.0, 0.0]` (compiled ground-decal `mad`)
//!   - `c253 = [1/side, 0.5, side/2, -side]` (reserved for future chunked VS passes; page-local
//!     `terrainHeightMapUV` vertex shaders stay intentionally untouched because they are page-local)
//! - **PS sampler audit**: `s7` (NearRingAtlas), `s8` (CoarseFallback), `s9` (PageTable) have
//!   `0` uses across all 2 376 retail `ps_3_0` programs in `q0..q3`. Any exotic runtime shader using
//!   all 16 samplers automatically selects [`ShaderAddressingMode::ToroidalWindow`] (`c220`).

use std::collections::{BTreeMap, BTreeSet};

use crate::chunk_renderer::{
    PS_CHUNK_CONST_END, PS_CHUNK_CONST_START, PS_SAMPLER_COARSE_FALLBACK, PS_SAMPLER_NEAR_ATLAS,
    PS_SAMPLER_PAGE_TABLE, ShaderAddressingMode, VS_CHUNK_CONST_START,
};
use crate::region_engine::layer_probe::{self, LayerFamily};
use crate::resource_bridge::surface_targets::{contains, read_u32_le};

use super::vs30::{
    INV_2048_BITS, Instruction, SpareUniformPatch, VS_3_0_VERSION_TOKEN, comment_chain_end,
    instructions_from, patch_control_map_to_spare_uniform, patch_ground_uv_to_spare_uniform,
    rewrite_grass_billboard_uv, rewrite_height_map_world_uvs, vs30_legality_error,
};

/// D3D9 `ps_3_0` version token (`0xFFFF_0300`).
pub(crate) const PS_3_0_VERSION_TOKEN: u32 = 0xFFFF_0300;

/// Retail `0.5_f32` IEEE-754 bit pattern.
const HALF_BITS: u32 = 0x3F00_0000;
/// Retail `1024.0_f32` IEEE-754 bit pattern (half of a `2048 m` city).
const F1024_BITS: u32 = 0x4480_0000;
/// Retail `-1024.0_f32` IEEE-754 bit pattern (`terrainDataView*` contour clip).
const NEG_F1024_BITS: u32 = 0xC480_0000;
/// Retail `1.0 / 1024.0` IEEE-754 bit pattern (`regionDecalSetupSHParams` projection scale).
const INV_1024_BITS: u32 = 0x3A80_0000;
/// Retail `2048.0_f32` IEEE-754 bit pattern (guarded so vertical height decode is never touched).
const F2048_BITS: u32 = 0x4500_0000;
/// SM 3.0 source-modifier nibble mask (`bits 24..=27`).
const SRC_MOD_MASK: u32 = 0x0F00_0000;
/// SM 3.0 source modifier `D3DSPSM_NEG` (`-operand`).
const SRC_MOD_NEGATE: u32 = 0x0100_0000;

/// SM 3.0 opcodes inspected by the universal chunk shader transformer.
const OP_ADD: u16 = 0x0002;
const OP_SUB: u16 = 0x0003;
const OP_MAD: u16 = 0x0004;
const OP_MUL: u16 = 0x0005;
const OP_SLT: u16 = 0x000C;
const OP_SGE: u16 = 0x000D;
const OP_DCL: u16 = 0x001F;
const OP_TEXKILL: u16 = 0x0041;
const OP_DEF: u16 = 0x0051;

/// D3D9 parameter register types (encoded across bits 28..=30 and bits 11..=12).
const REG_TYPE_CONST: u32 = 2;
const REG_TYPE_SAMPLER: u32 = 10;

/// Reserved `ps_3_0` register for universal world→UV & clip (`c222`: `[1/side, 0.5, side/2, -side]`).
pub(crate) const PS_WORLD_UV_CLIP_REGISTER: u16 = PS_CHUNK_CONST_END as u16;
/// Reserved `ps_3_0` register for deferred region decal projection (`c218`: `[2/side, 0.5, side/2, 1]`).
pub(crate) const PS_REGION_DECAL_REGISTER: u16 = PS_CHUNK_CONST_START as u16;

/// Static resource-usage summary of one `ps_3_0` bytecode stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Ps30ResourceUsage {
    /// Bitmask of used pixel-shader sampler stages (`bit i` = `s{i}`).
    pub(crate) sampler_mask: u16,
    /// All constant register indices (`c0..c223`) read or defined by this shader.
    pub(crate) const_registers: BTreeSet<u16>,
    /// Whether the shader contains at least one `texkill` (`clip(...)`) instruction.
    pub(crate) has_texkill: bool,
    /// Selected chunk addressing mode (`PageTable` when `s7`/`s8`/`s9` are free, else `ToroidalWindow`).
    pub(crate) addressing_mode: ShaderAddressingMode,
}

impl Ps30ResourceUsage {
    /// Whether the reserved chunk-renderer PS constant bank (`c218..=c222`) is completely unread/undef'd.
    pub(crate) fn chunk_const_bank_free(&self) -> bool {
        !(PS_CHUNK_CONST_START as u16..=PS_CHUNK_CONST_END as u16)
            .any(|reg| self.const_registers.contains(&reg))
    }

    /// Whether the reserved sampler trio (`s7`, `s8`, `s9`) is completely free in this shader.
    #[cfg(test)]
    pub(crate) fn chunk_samplers_free(&self) -> bool {
        let reserved = (1u16 << PS_SAMPLER_NEAR_ATLAS)
            | (1u16 << PS_SAMPLER_COARSE_FALLBACK)
            | (1u16 << PS_SAMPLER_PAGE_TABLE);
        (self.sampler_mask & reserved) == 0
    }
}

/// Result of inspecting and optionally transforming a `ps_3_0` or `vs_3_0` program for the
/// unified chunk renderer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChunkShaderTransform {
    /// Legal SM 3.0 bytecode ready to hand to `CreatePixelShader` / `CreateVertexShader`.
    pub(crate) bytecode: Vec<u8>,
    /// Number of world→UV `mad` instructions retargeted to our uniform bank.
    pub(crate) uv_retargets: usize,
    /// Number of horizontal `±1024` world-clip operands retargeted to `c222.z`.
    pub(crate) clip_retargets: usize,
    /// Number of `1/1024` region-decal projection multiplies retargeted to `c218.x`.
    pub(crate) decal_proj_retargets: usize,
    /// Selected chunk addressing mode for this shader.
    pub(crate) addressing_mode: ShaderAddressingMode,
}

impl ChunkShaderTransform {
    /// Total number of rewritten instruction sites.
    pub(crate) const fn total_retargets(&self) -> usize {
        self.uv_retargets + self.clip_retargets + self.decal_proj_retargets
    }
}

#[inline]
const fn param_reg_type(param: u32) -> u32 {
    ((param >> 28) & 0x7) | (((param >> 11) & 0x3) << 3)
}

#[inline]
const fn param_reg_num(param: u32) -> u16 {
    (param & 0x7FF) as u16
}

#[inline]
const fn param_replicated_component(param: u32) -> Option<u8> {
    let swizzle = (param >> 16) & 0xFF;
    let x = swizzle & 0x3;
    let y = (swizzle >> 2) & 0x3;
    let z = (swizzle >> 4) & 0x3;
    let w = (swizzle >> 6) & 0x3;
    if x == y && y == z && z == w {
        Some(x as u8)
    } else {
        None
    }
}

/// Replace register number and replicate `component` (`0..=3`) across `.xyzw` while keeping source
/// modifiers (`abs`, `negate`) and the MSB marker bit intact.
#[inline]
const fn retarget_const_replicated(original: u32, register: u16, component: u8) -> u32 {
    let c = (component & 0x3) as u32;
    let swizzle = c | (c << 2) | (c << 4) | (c << 6);
    // Clear register number (0..=10), register type high bits (11..=12), swizzle (16..=23),
    // and register type low bits (28..=30); set D3DSPR_CONST = 2.
    let cleared = original & !0x70FF_1FFF;
    cleared | 0x8000_0000 | (REG_TYPE_CONST << 28) | (swizzle << 16) | (register as u32 & 0x7FF)
}

fn parse_ps30_stream(program: &[u8]) -> Result<(usize, Vec<Instruction>, usize), String> {
    if program.len() < 8 || !program.len().is_multiple_of(4) {
        return Err("ps_3_0 bytecode must be a non-empty 4-byte-aligned stream".to_string());
    }
    let version =
        read_u32_le(program, 0).ok_or_else(|| "missing ps_3_0 version token".to_string())?;
    if version != PS_3_0_VERSION_TOKEN {
        return Err(format!(
            "expected ps_3_0 version 0xFFFF0300, found 0x{version:08X}"
        ));
    }
    let instr_start = comment_chain_end(program, 4)
        .ok_or_else(|| "malformed ps_3_0 comment block".to_string())?;
    let (instructions, end) = instructions_from(program, instr_start)?;
    if end + 4 != program.len() {
        return Err(format!(
            "ps_3_0 END token at 0x{end:08X} does not match declared length {}",
            program.len()
        ));
    }
    Ok((instr_start, instructions, end))
}

/// Validate that `program` is a legal D3D9 `ps_3_0` stream (framing, declaration order, max 1
/// constant register per executable instruction, valid `c0..c223` bounds).
pub(crate) fn ps30_legality_error(program: &[u8]) -> Option<String> {
    let (_start, instructions, _end) = match parse_ps30_stream(program) {
        Ok(parsed) => parsed,
        Err(err) => return Some(err),
    };
    let mut seen_exec = false;
    for instr in &instructions {
        let op = instr.opcode();
        if matches!(op, OP_DEF | OP_DCL | 0x0052 | 0x0053) {
            if seen_exec {
                return Some(format!(
                    "ps_3_0 declaration opcode 0x{op:04X} at 0x{:08X} follows an executable instruction",
                    instr.offset
                ));
            }
            continue;
        }
        seen_exec = true;
        // Executable instruction: verify at most one distinct `c#` register in source operands.
        let mut const_regs = BTreeSet::new();
        for &param in instr.parameters.iter().skip(1) {
            if (param & 0x8000_0000) == 0 {
                continue;
            }
            if param_reg_type(param) == REG_TYPE_CONST {
                let reg = param_reg_num(param);
                if reg >= 224 {
                    return Some(format!(
                        "ps_3_0 constant register c{reg} at 0x{:08X} exceeds c0..c223",
                        instr.offset
                    ));
                }
                const_regs.insert(reg);
            }
        }
        if const_regs.len() > 1 {
            return Some(format!(
                "ps_3_0 instruction at 0x{:08X} reads {} constant registers (max 1)",
                instr.offset,
                const_regs.len()
            ));
        }
    }
    None
}

/// Analyze sampler, constant-register, and `texkill` usage of one `ps_3_0` program.
pub(crate) fn analyze_ps30_resources(program: &[u8]) -> Result<Ps30ResourceUsage, String> {
    let (_start, instructions, _end) = parse_ps30_stream(program)?;
    let mut sampler_mask = 0u16;
    let mut const_registers = BTreeSet::new();
    let mut has_texkill = false;

    for instr in &instructions {
        let op = instr.opcode();
        if op == OP_TEXKILL {
            has_texkill = true;
        }
        if op == OP_DEF && instr.parameters.len() >= 5 {
            let dst = instr.parameters[0];
            if param_reg_type(dst) == REG_TYPE_CONST {
                const_registers.insert(param_reg_num(dst));
            }
            continue;
        }
        for &param in &instr.parameters {
            if (param & 0x8000_0000) == 0 {
                continue;
            }
            match param_reg_type(param) {
                REG_TYPE_SAMPLER => {
                    let s = param_reg_num(param);
                    if s < 16 {
                        sampler_mask |= 1u16 << s;
                    }
                }
                REG_TYPE_CONST => {
                    const_registers.insert(param_reg_num(param));
                }
                _ => {}
            }
        }
    }

    let reserved_samplers = (1u16 << PS_SAMPLER_NEAR_ATLAS)
        | (1u16 << PS_SAMPLER_COARSE_FALLBACK)
        | (1u16 << PS_SAMPLER_PAGE_TABLE);
    let addressing_mode = if (sampler_mask & reserved_samplers) == 0 && sampler_mask != 0xFFFF {
        ShaderAddressingMode::PageTable
    } else {
        ShaderAddressingMode::ToroidalWindow
    };

    Ok(Ps30ResourceUsage {
        sampler_mask,
        const_registers,
        has_texkill,
        addressing_mode,
    })
}

/// Collect `def c# -> [u32; 4]` immediate definitions from parsed instructions.
fn collect_def_table(instructions: &[Instruction]) -> BTreeMap<u16, [u32; 4]> {
    let mut defs = BTreeMap::new();
    for instr in instructions {
        if instr.opcode() == OP_DEF && instr.parameters.len() >= 5 {
            let dst = instr.parameters[0];
            if param_reg_type(dst) == REG_TYPE_CONST {
                defs.insert(
                    param_reg_num(dst),
                    [
                        instr.parameters[1],
                        instr.parameters[2],
                        instr.parameters[3],
                        instr.parameters[4],
                    ],
                );
            }
        }
    }
    defs
}

/// Inspect a `ps_3_0` program (from `0x40212004` cache OR live `CreatePixelShader`) and retarget
/// all verified world-UV (`1/2048` + `0.5`), horizontal world-clip (`±1024`), and deferred region
/// decal (`1/1024`) literals onto Simoder's live PS uniform bank (`c218`, `c222`).
///
/// Returns `Ok(None)` when the shader carries no world-extent anchor or already uses our reserved
/// bank, leaving non-world shaders byte-identical. Fails closed on any illegal or malformed stream.
pub(crate) fn retarget_ps30_for_chunk_renderer(
    program: &[u8],
) -> Result<Option<ChunkShaderTransform>, String> {
    retarget_ps30_with(program, layer_probe::disabled)
}

/// Core PS transform parameterized by the layer-scaling override predicate.
///
/// `disabled` is [`layer_probe::disabled`] in production; tests pass an explicit override mask.
fn retarget_ps30_with(
    program: &[u8],
    disabled: impl Fn(LayerFamily) -> bool,
) -> Result<Option<ChunkShaderTransform>, String> {
    let (instr_start, instructions, _end) = parse_ps30_stream(program)?;
    let usage = analyze_ps30_resources(program)?;
    if !usage.chunk_const_bank_free() {
        return Ok(None);
    }

    let defs = collect_def_table(&instructions);
    if defs.is_empty() {
        return Ok(None);
    }

    let comment_slice = &program[4..instr_start];
    // `roadMaskBridgeSetup` / `roadMaskTunnelSetup` normalize vertical `worldPosition.z` with
    // `(worldPosition.z + 1024.0) / 2048.0` (`def cK = [1024.0, 1/2048, 5/2048 or 50/2048, 0]`)
    // and call `clip(...)` (`texkill`). Vertical Z is always `±1024 m` regardless of city size;
    // retargeting `+1024.0` to horizontal `c222.z` (`side/2`) shifts `roadHeight` by `+1.5` on
    // 8 km cities, clipping every bridge embankment and road flattening pixel out of `controlMapRT`.
    let is_vertical_road_mask =
        contains(comment_slice, b"roadHeight") || contains(comment_slice, b"flatteningExpansion");
    let has_clip_world_marker = !is_vertical_road_mask
        && (contains(comment_slice, b"controlMap")
            || contains(comment_slice, b"worldPos")
            || contains(comment_slice, b"globalDataView")
            || contains(comment_slice, b"regionDecal"));
    let has_contour_clip_marker = !is_vertical_road_mask
        && contains(comment_slice, b"contourInfo")
        && contains(comment_slice, b"mTextureSize");
    let has_inv2048_def = defs
        .values()
        .any(|vals| vals.contains(&INV_2048_BITS) && vals.contains(&HALF_BITS));
    let has_inv1024_def = defs.values().any(|vals| vals.contains(&INV_1024_BITS));
    let has_clip1024_def = defs.values().any(|vals| vals.contains(&F1024_BITS));
    let has_neg_clip1024_def = defs.values().any(|vals| vals.contains(&NEG_F1024_BITS));

    let has_region_decal_marker =
        contains(comment_slice, b"regionDecal") || contains(comment_slice, b"camToTexture");
    if !has_inv2048_def
        && !(has_inv1024_def && has_region_decal_marker)
        && !(has_clip1024_def && has_clip_world_marker)
        && !(has_neg_clip1024_def && has_contour_clip_marker)
    {
        return Ok(None);
    }

    let mut rewritten = program.to_vec();
    let mut uv_retargets = 0usize;
    let mut clip_retargets = 0usize;
    let mut decal_proj_retargets = 0usize;
    let world_uv_enabled = !disabled(LayerFamily::WorldPsUv);

    for instr in &instructions {
        let op = instr.opcode();

        // Pattern A: `mad dst, <world>, cK.<1/2048>, cK.<0.5>` -> `c222.x, c222.y`
        if world_uv_enabled && op == OP_MAD && instr.parameters.len() == 4 {
            let src0 = instr.parameters[1];
            let src1 = instr.parameters[2];
            let src2 = instr.parameters[3];
            if param_reg_type(src0) != REG_TYPE_CONST
                && param_reg_type(src1) == REG_TYPE_CONST
                && param_reg_type(src2) == REG_TYPE_CONST
            {
                let r1 = param_reg_num(src1);
                let r2 = param_reg_num(src2);
                if r1 == r2
                    && let (Some(c1), Some(c2), Some(vals)) = (
                        param_replicated_component(src1),
                        param_replicated_component(src2),
                        defs.get(&r1),
                    )
                    && vals[usize::from(c1)] == INV_2048_BITS
                    && vals[usize::from(c2)] == HALF_BITS
                {
                    let new_src1 = retarget_const_replicated(src1, PS_WORLD_UV_CLIP_REGISTER, 0);
                    let new_src2 = retarget_const_replicated(src2, PS_WORLD_UV_CLIP_REGISTER, 1);
                    let p1_off = instr.offset + 4 + 2 * 4;
                    let p2_off = instr.offset + 4 + 3 * 4;
                    rewritten[p1_off..p1_off + 4].copy_from_slice(&new_src1.to_le_bytes());
                    rewritten[p2_off..p2_off + 4].copy_from_slice(&new_src2.to_le_bytes());
                    uv_retargets += 1;
                    continue;
                }
            }
        }

        // Pattern B: horizontal world-clip `add/sub/slt/sge dst, ..., cK.<1024.0>` -> `c222.z`
        // Guard: NEVER rewrite vertical height-encode/decode (`+2048.0` OR `1/2048` in the same
        // constant register, e.g. `roadMaskBridgeSetup`/`roadMaskTunnelSetup` `(z + 1024) / 2048`),
        // and require explicit horizontal world-clip evidence (`uv_retargets > 0 || has_clip_world_marker`,
        // never bare `texkill`).
        if matches!(op, OP_ADD | OP_SUB | OP_SLT | OP_SGE)
            && instr.parameters.len() == 3
            && !is_vertical_road_mask
            && (uv_retargets > 0
                || has_clip_world_marker
                || (op == OP_ADD && has_contour_clip_marker))
        {
            for (slot_idx, &src) in instr.parameters[1..].iter().enumerate() {
                if param_reg_type(src) != REG_TYPE_CONST {
                    continue;
                }
                let reg = param_reg_num(src);
                let Some(comp) = param_replicated_component(src) else {
                    continue;
                };
                let Some(vals) = defs.get(&reg) else {
                    continue;
                };
                let looks_like_vertical_height =
                    vals.contains(&F2048_BITS) || vals.contains(&INV_2048_BITS);
                if vals[usize::from(comp)] == F1024_BITS && !looks_like_vertical_height {
                    // Verify the other operand is NOT a different constant register.
                    let other_src = instr.parameters[1 + (1 - slot_idx)];
                    if param_reg_type(other_src) == REG_TYPE_CONST {
                        continue;
                    }
                    let new_src = retarget_const_replicated(src, PS_WORLD_UV_CLIP_REGISTER, 2);
                    let off = instr.offset + 4 + (1 + slot_idx) * 4;
                    rewritten[off..off + 4].copy_from_slice(&new_src.to_le_bytes());
                    clip_retargets += 1;
                } else if op == OP_ADD
                    && has_contour_clip_marker
                    && vals[usize::from(comp)] == NEG_F1024_BITS
                    && !looks_like_vertical_height
                    && (src & SRC_MOD_MASK) == 0
                {
                    // `terrainDataView*` contour shaders emit `add r0.xy, cK.<-1024.0>, v1_abs`.
                    // Rewrite to `-c222.zzzz`, which evaluates to `-1024.0` on Vanilla 2 km and
                    // `-side/2` on every custom city side.
                    let other_src = instr.parameters[1 + (1 - slot_idx)];
                    if param_reg_type(other_src) == REG_TYPE_CONST {
                        continue;
                    }
                    let new_src = retarget_const_replicated(src, PS_WORLD_UV_CLIP_REGISTER, 2)
                        | SRC_MOD_NEGATE;
                    let off = instr.offset + 4 + (1 + slot_idx) * 4;
                    rewritten[off..off + 4].copy_from_slice(&new_src.to_le_bytes());
                    clip_retargets += 1;
                }
            }
            continue;
        }

        // Pattern C: deferred region decal `mul dst, src, cK.<1/1024>` -> `c218.x` (`2/side`).
        // Strictly requires `regionDecal`/`camToTexture` markers (NEVER bare `texkill`) so
        // city-size-independent deferred decals like `PS@0x54a494` (`decalTexture`) stay untouched.
        if op == OP_MUL && instr.parameters.len() == 3 && has_region_decal_marker {
            for (slot_idx, &src) in instr.parameters[1..].iter().enumerate() {
                if param_reg_type(src) != REG_TYPE_CONST {
                    continue;
                }
                let reg = param_reg_num(src);
                let Some(comp) = param_replicated_component(src) else {
                    continue;
                };
                let Some(vals) = defs.get(&reg) else {
                    continue;
                };
                if vals[usize::from(comp)] == INV_1024_BITS {
                    let other_src = instr.parameters[1 + (1 - slot_idx)];
                    if param_reg_type(other_src) == REG_TYPE_CONST {
                        continue;
                    }
                    let new_src = retarget_const_replicated(src, PS_REGION_DECAL_REGISTER, 0);
                    let off = instr.offset + 4 + (1 + slot_idx) * 4;
                    rewritten[off..off + 4].copy_from_slice(&new_src.to_le_bytes());
                    decal_proj_retargets += 1;
                }
            }
        }
    }

    if uv_retargets == 0 && clip_retargets == 0 && decal_proj_retargets == 0 {
        return Ok(None);
    }
    if let Some(err) = ps30_legality_error(&rewritten) {
        return Err(format!("chunk PS rewrite failed legality check: {err}"));
    }

    Ok(Some(ChunkShaderTransform {
        bytecode: rewritten,
        uv_retargets,
        clip_retargets,
        decal_proj_retargets,
        addressing_mode: usage.addressing_mode,
    }))
}

/// Universal creation-time `vs_3_0` transformer for `IDirect3DDevice9::CreateVertexShader`.
///
/// Handles every city-world UV vertex family in one place (reusing the verified `vs30.rs`
/// anchors):
/// 1. Terrain control-map (`c255.x/.y`)
/// 2. Ground/bridge decal (`c254.x/.y`)
/// 3. Runtime-authored grass billboard (`c255.z/.w`)
/// 4. Compiled grass-billboard `texcoord2.xyzw` (`c255.z/.w`)
/// 5. Compiled height-map lookup UVs for lot/bridge terrain matching, grass slices and the
///    grass-mask blur (`c255.x/.y`)
///
/// Deliberately leaves `terrainHeightMapUV` vertex shaders untouched: all 6 retail revisions carry
/// `mMappingHi`/`mMappingPS` and compute **page-local** `2048 m` SVT page UVs (`flatPos / 2048 + 0.5`).
/// Always validates the rewritten stream with [`vs30_legality_error`] before returning.
pub(crate) fn retarget_vs30_for_chunk_renderer(
    program: &[u8],
) -> Result<Option<ChunkShaderTransform>, String> {
    retarget_vs30_with(program, layer_probe::disabled)
}

/// Core VS transform parameterized by the layer-scaling override predicate.
///
/// `disabled` is [`layer_probe::disabled`] in production; tests pass an explicit override mask.
fn retarget_vs30_with(
    program: &[u8],
    disabled: impl Fn(LayerFamily) -> bool,
) -> Result<Option<ChunkShaderTransform>, String> {
    if program.len() < 8 || !program.len().is_multiple_of(4) {
        return Ok(None);
    }
    if read_u32_le(program, 0) != Some(VS_3_0_VERSION_TOKEN) {
        return Ok(None);
    }
    let mut rewritten = program.to_vec();
    let mut uv_retargets = 0usize;

    // 1. Terrain control-map (c255.x/y)
    if let Ok(SpareUniformPatch::Patched) = patch_control_map_to_spare_uniform(&mut rewritten) {
        uv_retargets += 1;
    }

    // 2. Compiled ground-decal (c254.x/y)
    if let Ok(SpareUniformPatch::Patched) = patch_ground_uv_to_spare_uniform(&mut rewritten) {
        uv_retargets += 1;
    }

    // 3. Runtime grass billboard (c255.z/w; passes a custom sentinel so the spare-uniform rewrite runs
    //    unconditionally and scales dynamically from `c255.z/w` for all city sizes including Vanilla 2 km).
    if uv_retargets == 0
        && let Ok(super::vs30::BillboardRewrite::Rewritten { program: bb, .. }) =
            rewrite_grass_billboard_uv(&rewritten, 8192)
    {
        rewritten = bb;
        uv_retargets += 1;
    }

    // 4. Compiled grass-billboard (already covered by step 3 now that `.xyzw` is accepted) and
    //    compiled height-map lookup UVs (lot/bridge terrain matching, grass slices, grass-mask
    //    blur) at the terrain bank `c255.x/.y`.
    if !disabled(LayerFamily::HeightMapUv)
        && let Ok(super::vs30::HeightMapUvRewrite::Rewritten {
            program: height,
            anchors,
            ..
        }) = rewrite_height_map_world_uvs(&rewritten, 8192)
    {
        rewritten = height;
        uv_retargets += anchors;
    }

    if uv_retargets == 0 {
        return Ok(None);
    }
    if let Some(err) = vs30_legality_error(&rewritten) {
        return Err(format!("chunk VS rewrite failed legality check: {err}"));
    }
    let _ = VS_CHUNK_CONST_START;

    Ok(Some(ChunkShaderTransform {
        bytecode: rewritten,
        uv_retargets,
        clip_retargets: 0,
        decal_proj_retargets: 0,
        addressing_mode: ShaderAddressingMode::PageTable,
    }))
}

/// Convert a `&[u32]` D3D9 token slice into little-endian bytes for transformation, and convert a
/// transformed byte stream back into `Vec<u32>` for `CreateVertexShader` / `CreatePixelShader`.
pub(crate) fn dwords_to_bytes(tokens: &[u32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(tokens.len() * 4);
    for &word in tokens {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    bytes
}

/// Convert a 4-byte-aligned little-endian bytecode buffer back into D3D9 `DWORD` tokens.
pub(crate) fn bytes_to_dwords(bytes: &[u8]) -> Option<Vec<u32>> {
    if !bytes.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 4);
    for chunk in bytes.as_chunks::<4>().0 {
        out.push(u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_ps30(words: &[u32]) -> Vec<u8> {
        dwords_to_bytes(words)
    }

    #[test]
    fn ps30_retargets_control_decal_uv_and_1024_clip_to_c222_and_stays_legal() {
        // Minimal controlDecalPS-like stream:
        // def c1 = (1/2048, 0.5, 0, 0)
        // def c3 = (2.0, -1.0, 1024.0, -2048.0)
        // dcl_2d s14
        // mad r2.xy, v0, c1.xxxx, c1.yyyy
        // add r3.xy, -r0_abs, c3.zzzz
        // texkill r3
        // end
        let ps = build_ps30(&[
            PS_3_0_VERSION_TOKEN,
            0x0500_0051,
            0xA00F_0001,
            INV_2048_BITS,
            HALF_BITS,
            0,
            0,
            0x0500_0051,
            0xA00F_0003,
            0x4000_0000,
            0xBF80_0000,
            F1024_BITS,
            0xC500_0000,
            0x0200_001F,
            0x9000_0000,
            0xA00F_080E, // dcl_2d s14
            0x0400_0004,
            0x8003_0002,
            0x90E4_0000,
            0xA000_0001,
            0xA055_0001, // mad r2.xy, v0, c1.x, c1.y
            0x0300_0002,
            0x8003_0003,
            0x81E4_0000,
            0xA0AA_0003, // add r3.xy, -r0, c3.z
            0x0100_0041,
            0x800F_0003, // texkill r3
            0x0000_FFFF,
        ]);

        let usage = analyze_ps30_resources(&ps).unwrap();
        assert_eq!(usage.addressing_mode, ShaderAddressingMode::PageTable);
        assert!(usage.chunk_samplers_free());
        assert!(usage.chunk_const_bank_free());

        let result = retarget_ps30_for_chunk_renderer(&ps).unwrap().unwrap();
        assert_eq!(result.uv_retargets, 1);
        assert_eq!(result.clip_retargets, 1);
        assert_eq!(result.bytecode.len(), ps.len());
        assert_eq!(ps30_legality_error(&result.bytecode), None);

        // Verify rewritten tokens now read c222.x/y and c222.z
        let dwords = bytes_to_dwords(&result.bytecode).unwrap();
        assert_eq!(param_reg_num(dwords[19]), PS_WORLD_UV_CLIP_REGISTER);
        assert_eq!(param_replicated_component(dwords[19]), Some(0));
        assert_eq!(param_reg_num(dwords[20]), PS_WORLD_UV_CLIP_REGISTER);
        assert_eq!(param_replicated_component(dwords[20]), Some(1));
        assert_eq!(param_reg_num(dwords[24]), PS_WORLD_UV_CLIP_REGISTER);
        assert_eq!(param_replicated_component(dwords[24]), Some(2));
    }

    #[test]
    fn world_ps_uv_layer_switch_keeps_world_uv_defs_and_still_retargets_clip() {
        // A `controlMap` comment marks the horizontal world clip as retargetable even when the
        // world-UV `mad` itself stays on its retail DEF.
        let mut comment = b"controlMap".to_vec();
        while !comment.len().is_multiple_of(4) {
            comment.push(0);
        }
        let comment_dwords = (comment.len() / 4) as u32;
        let mut ps = Vec::new();
        ps.extend_from_slice(&PS_3_0_VERSION_TOKEN.to_le_bytes());
        ps.extend_from_slice(&((comment_dwords << 16) | 0xFFFE).to_le_bytes());
        ps.extend_from_slice(&comment);
        for word in [
            0x0500_0051u32,
            0xA00F_0001,
            INV_2048_BITS,
            HALF_BITS,
            0,
            0,
            0x0500_0051,
            0xA00F_0003,
            0x4000_0000,
            0xBF80_0000,
            F1024_BITS,
            0xC500_0000,
            0x0200_001F,
            0x9000_0000,
            0xA00F_080E,
            0x0400_0004,
            0x8003_0002,
            0x90E4_0000,
            0xA000_0001,
            0xA055_0001,
            0x0300_0002,
            0x8003_0003,
            0x81E4_0000,
            0xA0AA_0003,
            0x0100_0041,
            0x800F_0003,
            0x0000_FFFF,
        ] {
            ps.extend_from_slice(&word.to_le_bytes());
        }
        let mask = layer_probe::mask_of(&[LayerFamily::WorldPsUv]);
        let result = retarget_ps30_with(&ps, |family| layer_probe::disabled_in(mask, family))
            .unwrap()
            .unwrap();
        assert_eq!(
            result.uv_retargets, 0,
            "world-UV mad must stay on its retail DEF"
        );
        assert_eq!(
            result.clip_retargets, 1,
            "horizontal world clip still retargets"
        );
        assert_eq!(ps30_legality_error(&result.bytecode), None);
        let dwords = bytes_to_dwords(&result.bytecode).unwrap();
        let shift = 1 + comment_dwords as usize;
        assert_eq!(
            param_reg_num(dwords[19 + shift]),
            1,
            "world-UV mad still reads c1.x"
        );
        assert_eq!(
            param_reg_num(dwords[20 + shift]),
            1,
            "world-UV mad still reads c1.y"
        );
        assert_eq!(param_reg_num(dwords[24 + shift]), PS_WORLD_UV_CLIP_REGISTER);
    }

    #[test]
    fn ps30_retargets_region_decal_inv1024_mul_to_c218_x() {
        let mut comment = b"CTABcamToTexture".to_vec();
        while !comment.len().is_multiple_of(4) {
            comment.push(0);
        }
        let comment_dwords = (comment.len() / 4) as u32;
        let mut ps = Vec::new();
        ps.extend_from_slice(&PS_3_0_VERSION_TOKEN.to_le_bytes());
        ps.extend_from_slice(&((comment_dwords << 16) | 0xFFFE).to_le_bytes());
        ps.extend_from_slice(&comment);
        for word in [
            0x0500_0051u32,
            0xA00F_0000,
            INV_1024_BITS,
            HALF_BITS,
            0,
            0,
            0x0300_0005,
            0x8007_0001,
            0x80E4_0000,
            0xA000_0000, // mul r1.xyz, r0, c0.x
            0x0100_0041,
            0x800F_0001, // texkill r1
            0x0000_FFFF,
        ] {
            ps.extend_from_slice(&word.to_le_bytes());
        }
        let result = retarget_ps30_for_chunk_renderer(&ps).unwrap().unwrap();
        assert_eq!(result.decal_proj_retargets, 1);
        assert_eq!(ps30_legality_error(&result.bytecode), None);
        let dwords = bytes_to_dwords(&result.bytecode).unwrap();
        let mul_src_idx = 2 + comment_dwords as usize + 6 + 3;
        assert_eq!(param_reg_num(dwords[mul_src_idx]), PS_REGION_DECAL_REGISTER);
        assert_eq!(param_replicated_component(dwords[mul_src_idx]), Some(0));

        // City-size-independent deferred decal shader (`PS@0x54a494`, `decalTexture`) with `1/1024`
        // + `texkill` but no `regionDecal`/`camToTexture` marker MUST remain byte-identical.
        let non_region_decal = build_ps30(&[
            PS_3_0_VERSION_TOKEN,
            0x0500_0051,
            0xA00F_0006,
            INV_1024_BITS,
            (-1.0f32 / 2048.0).to_bits(),
            HALF_BITS,
            0,
            0x0300_0005,
            0x800F_0002,
            0x80E4_0000,
            0xA000_0006,
            0x0100_0041,
            0x800F_0002,
            0x0000_FFFF,
        ]);
        assert_eq!(
            retarget_ps30_for_chunk_renderer(&non_region_decal).unwrap(),
            None
        );
    }

    #[test]
    fn ps30_retargets_terrain_data_view_contour_neg1024_concat_to_neg_c222_z() {
        let mut comment = b"CTABcontourInfomTextureSize".to_vec();
        while !comment.len().is_multiple_of(4) {
            comment.push(0);
        }
        let comment_dwords = (comment.len() / 4) as u32;
        let mut ps = Vec::new();
        ps.extend_from_slice(&PS_3_0_VERSION_TOKEN.to_le_bytes());
        ps.extend_from_slice(&((comment_dwords << 16) | 0xFFFE).to_le_bytes());
        ps.extend_from_slice(&comment);
        for word in [
            0x0500_0051u32,
            0xA00F_0000,
            NEG_F1024_BITS,
            (-0.5f32).to_bits(),
            0,
            0,
            0x0300_0002,
            0x8003_0000,
            0xA000_0000,
            0x9BE4_0001, // add r0.xy, c0.x, v1_abs
            0x0000_FFFF,
        ] {
            ps.extend_from_slice(&word.to_le_bytes());
        }

        let result = retarget_ps30_for_chunk_renderer(&ps).unwrap().unwrap();
        assert_eq!(result.clip_retargets, 1);
        assert_eq!(result.uv_retargets, 0);
        assert_eq!(ps30_legality_error(&result.bytecode), None);

        let dwords = bytes_to_dwords(&result.bytecode).unwrap();
        let add_src0_idx = 2 + comment_dwords as usize + 6 + 2;
        let src0 = dwords[add_src0_idx];
        assert_eq!(param_reg_num(src0), PS_WORLD_UV_CLIP_REGISTER);
        assert_eq!(param_replicated_component(src0), Some(2));
        assert_eq!(src0 & SRC_MOD_MASK, SRC_MOD_NEGATE);
    }

    #[test]
    fn ps30_leaves_neg1024_without_contour_info_and_texture_size_untouched() {
        let mut comment = b"CTABterrainDataView".to_vec();
        while !comment.len().is_multiple_of(4) {
            comment.push(0);
        }
        let comment_dwords = (comment.len() / 4) as u32;
        let mut ps = Vec::new();
        ps.extend_from_slice(&PS_3_0_VERSION_TOKEN.to_le_bytes());
        ps.extend_from_slice(&((comment_dwords << 16) | 0xFFFE).to_le_bytes());
        ps.extend_from_slice(&comment);
        for word in [
            0x0500_0051u32,
            0xA00F_0000,
            NEG_F1024_BITS,
            (-0.5f32).to_bits(),
            0,
            0,
            0x0300_0002,
            0x8003_0000,
            0xA000_0000,
            0x9BE4_0001, // add r0.xy, c0.x, v1_abs
            0x0000_FFFF,
        ] {
            ps.extend_from_slice(&word.to_le_bytes());
        }
        assert_eq!(retarget_ps30_for_chunk_renderer(&ps).unwrap(), None);
    }

    #[test]
    fn ps30_switches_to_toroidal_fallback_when_all_16_samplers_are_used() {
        let mut words = vec![PS_3_0_VERSION_TOKEN];
        words.extend_from_slice(&[0x0500_0051, 0xA00F_0001, INV_2048_BITS, HALF_BITS, 0, 0]);
        for s in 0..16u32 {
            words.extend_from_slice(&[0x0200_001F, 0x9000_0000, 0xA00F_0800 | s]);
        }
        words.extend_from_slice(&[
            0x0400_0004,
            0x8003_0002,
            0x90E4_0000,
            0xA000_0001,
            0xA055_0001,
            0x0000_FFFF,
        ]);
        let ps = build_ps30(&words);
        let usage = analyze_ps30_resources(&ps).unwrap();
        assert_eq!(usage.addressing_mode, ShaderAddressingMode::ToroidalWindow);
        let result = retarget_ps30_for_chunk_renderer(&ps).unwrap().unwrap();
        assert_eq!(result.addressing_mode, ShaderAddressingMode::ToroidalWindow);
        assert_eq!(result.uv_retargets, 1);
    }

    #[test]
    fn ps30_never_touches_vertical_height_decode() {
        // Height decode `def c0 = (2048.0, -1024.0, 1024.0, 0)` must stay untouched even when the
        // shader also contains `texkill` (`AUD-D3D9-M7`).
        let ps = build_ps30(&[
            PS_3_0_VERSION_TOKEN,
            0x0500_0051,
            0xA00F_0000,
            F2048_BITS,
            0xC480_0000,
            F1024_BITS,
            0,
            0x0400_0004,
            0x8001_0000,
            0x8000_0001,
            0xA000_0000,
            0xA055_0000,
            0x0300_0002,
            0x8001_0002,
            0x8000_0000,
            0xA0AA_0000,
            0x0100_0041,
            0x800F_0002, // texkill r2
            0x0000_FFFF,
        ]);
        assert_eq!(retarget_ps30_for_chunk_renderer(&ps).unwrap(), None);
    }

    #[test]
    fn vs30_leaves_page_local_terrain_height_map_uv_untouched() {
        let mut comment = b"DBUGterrainHeightMapUVmMappingHi".to_vec();
        while !comment.len().is_multiple_of(4) {
            comment.push(0);
        }
        let comment_dwords = (comment.len() / 4) as u32;
        let mut vs = Vec::new();
        vs.extend_from_slice(&VS_3_0_VERSION_TOKEN.to_le_bytes());
        vs.extend_from_slice(&((comment_dwords << 16) | 0xFFFE).to_le_bytes());
        vs.extend_from_slice(&comment);
        for word in [
            0x0500_0051u32,
            0xA00F_0001,
            INV_2048_BITS,
            HALF_BITS,
            0x3880_0000,
            0,
            0x0400_0004,
            0x8003_0000,
            0x90E4_0000,
            0xA000_0001,
            0xA055_0001, // mad r0.xy, v0, c1.x, c1.y
            0x0000_FFFF,
        ] {
            vs.extend_from_slice(&word.to_le_bytes());
        }
        assert_eq!(
            retarget_vs30_for_chunk_renderer(&vs).unwrap(),
            None,
            "page-local terrainHeightMapUV shaders (with mMappingHi) must stay at 2048m page scale"
        );
    }

    #[test]
    fn retail_pixel_cache_corpus_q0_to_q3_transforms_legally_with_zero_errors() {
        let Some(dir) = crate::shader_bytecode::retail_shader_corpus_dir(
            "retail_pixel_cache_corpus_q0_to_q3_transforms_legally_with_zero_errors",
        ) else {
            return;
        };
        let dir = dir.as_path();
        let mut total_ps = 0usize;
        let mut retargeted_ps = 0usize;
        let mut total_uv = 0usize;
        let mut total_clip = 0usize;
        let mut total_vs = 0usize;
        let mut retargeted_vs = 0usize;
        for q in 0..4u32 {
            let path = dir.join(format!("0469A3F7-40212004-{q:016X}.bin"));
            let data = std::fs::read(&path).unwrap_or_else(|error| {
                panic!(
                    "required retail shader corpus file {} is unreadable: {error}",
                    path.display()
                )
            });
            // Scan all framed ps_3_0 programs (0xFFFF0300)
            let mut i = 0usize;
            while i + 8 <= data.len() {
                if data[i..i + 4] == [0x00, 0x03, 0xFF, 0xFF] {
                    if let Some(instr_start) = comment_chain_end(&data, i + 4)
                        && let Ok((_ins, end)) = instructions_from(&data, instr_start)
                    {
                        let prog = &data[i..end + 4];
                        total_ps += 1;
                        let usage = analyze_ps30_resources(prog).expect("retail ps_3_0 parses");
                        assert!(
                            usage.chunk_samplers_free(),
                            "s7/s8/s9 must be free in retail q{q}"
                        );
                        assert!(
                            usage.chunk_const_bank_free(),
                            "c218..c222 must be free in retail q{q}"
                        );
                        if let Some(t) = retarget_ps30_for_chunk_renderer(prog)
                            .expect("retail ps_3_0 rewrite must succeed legally")
                        {
                            assert_eq!(ps30_legality_error(&t.bytecode), None);
                            retargeted_ps += 1;
                            total_uv += t.uv_retargets;
                            total_clip += t.clip_retargets;
                        }
                        i = end + 4;
                        continue;
                    }
                } else if data[i..i + 4] == [0x00, 0x03, 0xFE, 0xFF]
                    && let Some(instr_start) = comment_chain_end(&data, i + 4)
                    && let Ok((_ins, end)) = instructions_from(&data, instr_start)
                {
                    let prog = &data[i..end + 4];
                    total_vs += 1;
                    if let Some(t) = retarget_vs30_for_chunk_renderer(prog)
                        .expect("retail vs_3_0 rewrite must succeed legally")
                    {
                        assert_eq!(vs30_legality_error(&t.bytecode), None);
                        retargeted_vs += 1;
                    }
                    i = end + 4;
                    continue;
                }
                i += 1;
            }
        }
        eprintln!(
            "retail q0..q3 corpus: ps={total_ps} (retargeted={retargeted_ps}, uv={total_uv}, clip={total_clip}), vs={total_vs} (retargeted={retargeted_vs})"
        );
        assert_eq!(
            total_ps, 2376,
            "expected all 2376 retail q0..q3 PS programs to parse"
        );
        assert_eq!(
            retargeted_ps, 68,
            "expected exact 52 world-UV PS + 16 terrainDataView contour clip PS (zero false positives)"
        );
        assert_eq!(
            total_uv, 52,
            "expected exact 13*4 world-UV retargets across q0..q3"
        );
        assert_eq!(
            total_clip, 20,
            "expected exact 4 controlDecalPS + 16 terrainDataView contour clip retargets across q0..q3 (zero vertical height clips)"
        );
        assert_eq!(
            total_vs, 6781,
            "expected all 6781 retail q0..q3 VS programs to parse"
        );
        assert_eq!(
            retargeted_vs, 176,
            "expected exact 72 terrain + 36 ground-decal + 24 compiled grass-billboard + 16 grass-mask-blur + 28 height-map-lookup VS retargets (zero page-local terrainHeightMapUV)"
        );
    }

    #[test]
    fn layer_probe_height_map_uv_off_skips_only_height_map_vs_retargets() {
        let Some(dir) = crate::shader_bytecode::retail_shader_corpus_dir(
            "layer_probe_height_map_uv_off_skips_only_height_map_vs_retargets",
        ) else {
            return;
        };
        let dir = dir.as_path();
        let mask = layer_probe::mask_of(&[LayerFamily::HeightMapUv]);
        let mut total_vs = 0usize;
        let mut retargeted_vs = 0usize;
        for q in 0..4u32 {
            let path = dir.join(format!("0469A3F7-40212004-{q:016X}.bin"));
            let data = std::fs::read(&path).unwrap_or_else(|error| {
                panic!(
                    "required retail shader corpus file {} is unreadable: {error}",
                    path.display()
                )
            });
            let mut i = 0usize;
            while i + 8 <= data.len() {
                if data[i..i + 4] == [0x00, 0x03, 0xFE, 0xFF]
                    && let Some(instr_start) = comment_chain_end(&data, i + 4)
                    && let Ok((_ins, end)) = instructions_from(&data, instr_start)
                {
                    let prog = &data[i..end + 4];
                    total_vs += 1;
                    if let Some(t) =
                        retarget_vs30_with(prog, |family| layer_probe::disabled_in(mask, family))
                            .expect("height-map-uv off must still rewrite legally")
                    {
                        assert_eq!(vs30_legality_error(&t.bytecode), None);
                        retargeted_vs += 1;
                    }
                    i = end + 4;
                    continue;
                }
                i += 1;
            }
        }
        assert_eq!(
            total_vs, 6781,
            "expected all 6781 retail q0..q3 VS programs to parse"
        );
        assert_eq!(
            retargeted_vs, 132,
            "disabling height-map-uv must drop exactly the 16 grass-mask-blur + 28 height-map-lookup VS retargets"
        );
    }

    #[test]
    fn ps30_leaves_road_mask_bridge_and_tunnel_vertical_height_untouched() {
        // Exact shape of retail `roadMaskBridgeSetup` (`PS@0x577029`) & `roadMaskTunnelSetup`
        // (`PS@0x576c24`): `def c0 = [1024.0, 50/2048, 1/2048, 0]`, `add r0.y, v1.z, c0.x`,
        // `texkill r1`. Vertical Z normalization MUST stay `±1024 m` on every city size.
        let bridge_ps = build_ps30(&[
            PS_3_0_VERSION_TOKEN,
            0x0500_0051,
            0xA00F_0000,
            F1024_BITS,
            (50.0f32 / 2048.0).to_bits(),
            INV_2048_BITS,
            0,
            0x0300_0002,
            0x8022_0000,
            0x90AA_0001,
            0xA000_0000, // add r0.y, v1.z, c0.x (1024.0)
            0x0100_0041,
            0x800F_0001, // texkill r1
            0x0000_FFFF,
        ]);
        assert_eq!(
            retarget_ps30_for_chunk_renderer(&bridge_ps).unwrap(),
            None,
            "roadMaskBridgeSetup/TunnelSetup vertical +1024 height offset must never be rewritten"
        );
    }

    #[test]
    fn ps30_parses_zero_operand_control_flow_instructions() {
        // Contains `if`, `else` (0 operands), `endif` (0 operands), `ret` (0 operands), and
        // a world-UV `mad` so live shaders with branching are retargeted rather than skipped.
        let ps = build_ps30(&[
            PS_3_0_VERSION_TOKEN,
            0x0500_0051,
            0xA00F_0000,
            INV_2048_BITS,
            HALF_BITS,
            0,
            0,
            0x0100_0028,
            0x9000_0000, // if b0
            0x0400_0004,
            0x8003_0000,
            0x90E4_0000,
            0xA000_0000,
            0xA055_0000, // mad r0.xy, v0, c0.x, c0.y
            0x0000_002A, // else (0 operands)
            0x0000_002B, // endif (0 operands)
            0x0000_001C, // ret (0 operands)
            0x0000_FFFF,
        ]);
        let result = retarget_ps30_for_chunk_renderer(&ps)
            .expect("zero-operand SM 3.0 control-flow opcodes must parse cleanly")
            .expect("world-UV mad inside branch must be retargeted");
        assert_eq!(result.uv_retargets, 1);
        assert_eq!(ps30_legality_error(&result.bytecode), None);
    }
}
