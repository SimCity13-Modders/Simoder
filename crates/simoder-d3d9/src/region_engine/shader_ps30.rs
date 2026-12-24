#![forbid(unsafe_code)]

//! Validated neutral 4-tap `ps_3_0` `float32` RG-decode `copyControlMapToHeightMap` bytecode.
//!
//! This module is the **single owner** of the `copyControlMapToHeightMap` replacement body. Both
//! substitution paths use it: the mounted pixel-cache lane (`resource_bridge::surface_shader_cache`,
//! `0x40212004`) via [`copy_control_map_instruction_bytes`], and the runtime-compiled
//! `CreatePixelShaderCache`/`d3dxCompileShader` detour (`region_engine::hooks`) via
//! [`validated_copy_control_map_ptr`]. The body is the neutral 4-tap `float32` RG-decode bilinear
//! (`def c2.z = 0.0`, no `1 + 7*B` road-corridor weight) parameterised for the active control-map
//! side: `def c0 = control_rt_side, -0.5, 0.5, 1/control_rt_side` and
//! `def c2 = 1/control_rt_side, 0.0, 0.0, 1.0` (`4096` for 8 km, `8192` for 16 km; the previous
//! 4-sample `±1/4096` body hardcoded 4096, blurred the fill onto the road at a bridge-ramp
//! junction, and lacked the RG decode — retired).
//!
//! When `controlMap*` render targets use `float32` (`R32F`) for custom regions, the stock packed
//! `R8G8` decode wraps at `8,031 m`; the RG-decode keeps the unpack exact, the neutral weight
//! matches Vanilla's cut/road behaviour, and the control-side texel step is exact for each side.
//! Every produced program is validated through both the D3D9 SM3 instruction-stream parser
//! ([`validate_ps30_program`]) and [`crate::vftable::inspect_shader_blob`]
//! ([`validated_ps30_bytes`]) before injection.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use parking_lot::Mutex;

use crate::vftable::{ShaderBytecodeSummary, ShaderKind, inspect_shader_blob};

/// Operator kill-switch for the `CreatePixelShaderCache` substitution.
///
/// Set to `1`/`true`/`yes`/`on` (case-insensitive) to keep the whole region engine enabled while
/// this one call-site substitution returns the game's original bytecode. Read once per process.
pub const SHADER_PATCH_DISABLE_ENV: &str = "SIMODER_DISABLE_SHADER_PATCH";

/// Maximum executable instructions accepted in a validated `ps_3_0` program.
const MAX_PS30_INSTRUCTIONS: usize = 128;

/// `dcl_*` opcode.
const PS30_OPCODE_DCL: u16 = 0x001F;
/// `def` opcode.
const PS30_OPCODE_DEF: u16 = 0x0051;
/// `mov` opcode (canonical RG-decode body).
const PS30_OPCODE_MOV: u16 = 0x0001;
/// `add` opcode.
const PS30_OPCODE_ADD: u16 = 0x0002;
/// `mad` opcode (canonical RG-decode body).
const PS30_OPCODE_MAD: u16 = 0x0004;
/// `texld` opcode.
const PS30_OPCODE_TEXLD: u16 = 0x0042;
/// `mul` opcode.
const PS30_OPCODE_MUL: u16 = 0x0005;
/// `rcp` opcode (canonical RG-decode body).
const PS30_OPCODE_RCP: u16 = 0x0006;
/// `dp3` opcode (canonical RG-decode body).
const PS30_OPCODE_DP3: u16 = 0x0008;
/// `lrp` opcode (canonical RG-decode body).
const PS30_OPCODE_LRP: u16 = 0x0012;
/// `frc` opcode (canonical RG-decode body).
const PS30_OPCODE_FRC: u16 = 0x0013;
/// `end` opcode.
const PS30_OPCODE_END: u16 = 0xFFFF;

/// Whether the shader call-site substitution is enabled given a raw kill-switch value.
///
/// Only explicit truthy values disable it; an absent or unrecognised value keeps the patch on.
pub fn shader_patch_enabled_from(value: Option<&str>) -> bool {
    !value.is_some_and(|raw| {
        matches!(
            raw.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

/// Whether the shader call-site substitution is enabled (reads the operator switch once).
pub fn shader_patch_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| {
        let value = std::env::var_os(SHADER_PATCH_DISABLE_ENV);
        shader_patch_enabled_from(value.as_deref().and_then(|raw| raw.to_str()))
    })
}

/// Return the `(name, operand count)` for the SM3 opcodes accepted in the injected shader.
fn ps30_opcode(opcode: u16) -> Option<(&'static str, usize)> {
    match opcode {
        PS30_OPCODE_DCL => Some(("dcl", 2)),
        PS30_OPCODE_DEF => Some(("def", 5)),
        PS30_OPCODE_MOV => Some(("mov", 2)),
        PS30_OPCODE_ADD => Some(("add", 3)),
        PS30_OPCODE_MAD => Some(("mad", 4)),
        PS30_OPCODE_TEXLD => Some(("texld", 3)),
        PS30_OPCODE_MUL => Some(("mul", 3)),
        PS30_OPCODE_RCP => Some(("rcp", 2)),
        PS30_OPCODE_DP3 => Some(("dp3", 3)),
        PS30_OPCODE_LRP => Some(("lrp", 4)),
        PS30_OPCODE_FRC => Some(("frc", 2)),
        _ => None,
    }
}

/// Native `copyControlMapToHeightMap` shader name, including its NUL terminator (ASCII form).
///
/// `SC::cGraphicsDataView::CreatePixelShaderCache` (`0x0054_8EBB`) passes the 0x150-byte shader
/// cache record base in `EBX`; the live record at `0x184A0008` has a **20-byte header** followed
/// by the shader name as an **ASCII NUL-terminated string at record+0x14** (the first
/// record is `SP_Graph…`). The loader's `0x008F1420` read is a different record field, not a
/// UTF-16 name at the base. The selector therefore scans the first
/// [`COPY_CONTROL_MAP_RECORD_SAMPLE_LEN`] bytes of the record for the ASCII name+NUL (or the wide
/// name+NUL form) at any offset, instead of assuming a fixed prefix.
pub const COPY_CONTROL_MAP_SHADER_NAME: &[u8] = b"copyControlMapToHeightMap\0";

/// Byte length of the returned [`COPY_CONTROL_MAP_SHADER_NAME`] (25 chars + NUL).
pub const COPY_CONTROL_MAP_SHADER_NAME_LEN: usize = COPY_CONTROL_MAP_SHADER_NAME.len();

/// Byte length of the native UTF-16 wide name+NUL (`25` `WCHAR`s + NUL = `52` bytes).
pub const COPY_CONTROL_MAP_SHADER_NAME_WIDE_LEN: usize = COPY_CONTROL_MAP_SHADER_NAME_LEN * 2;

/// Bytes of the native shader-cache record sampled by the selector.
///
/// Covers the observed 20-byte header (`+0x00..+0x14`), the ASCII name at `+0x14` (26 bytes), and
/// generous slack for a longer `SP_Graphics/...` name or a different prefix.
pub const COPY_CONTROL_MAP_RECORD_SAMPLE_LEN: usize = 160;

/// Stock retail `copyControlMapToHeightMap` instruction body (120 bytes) in compiled form.
///
/// Re-exported from the surface shader cache owner so the runtime selector can recognize the
/// copy shader by its compiled bytecode when the cache record name is not reliable.
pub const COPY_CONTROL_MAP_STOCK_BODY: &[u8] =
    &crate::resource_bridge::RETAIL_COPY_CONTROL_INSTRUCTIONS;

/// Compiled retail pixel-cache program slot length (`SHADER_LIBRARY_SLOT_SIZE`, 740 bytes).
///
/// The stock copy shader carries the 120-byte body at the end of this slot (`+620..+740`); a
/// patched pixel-cache copy program carries the canonical 572-byte body at the same start, so its
/// first 120 bytes are found within the first 740 bytes too.
pub const COPY_CONTROL_MAP_PROGRAM_SLOT_LEN: usize = 740;

/// Whether `shader_name` selects the `float32` variant.
///
/// Accepts exactly the ASCII name+NUL ([`COPY_CONTROL_MAP_SHADER_NAME`]) or the same name encoded
/// as 26 UTF-16 code units (25 characters + NUL, LE or BE) — the native cache record form. A
/// shorter, longer, prefixed, suffixed, or case-different name never matches. Keeping the decision
/// pure lets both `x86_64` and `i686-pc-windows-msvc` tests cover it without entering the native
/// detour.
pub fn is_copy_control_map_shader(shader_name: &[u8]) -> bool {
    if shader_name == COPY_CONTROL_MAP_SHADER_NAME {
        return true;
    }
    if shader_name.len() != COPY_CONTROL_MAP_SHADER_NAME_WIDE_LEN {
        return false;
    }
    shader_name
        .as_chunks::<2>()
        .0
        .iter()
        .zip(COPY_CONTROL_MAP_SHADER_NAME)
        .all(|(pair, &byte)| *pair == [byte, 0] || *pair == [0, byte])
}

/// Offset of the `copyControlMapToHeightMap` name inside a native shader-cache record sample, or
/// `None` when the name is absent.
///
/// The live record is a 0x150-byte structure with a 20-byte header and the ASCII name
/// `+0x14`; the scan accepts the exact ASCII name+NUL anywhere in `record` (header/prefix
/// tolerant) and also the 26-UTF-16-code-unit form (LE or BE) anywhere in `record`, so the
/// selector is not tied to a guessed prefix length. Matching stays exact: prefix/suffix/case
/// variants of the name never match.
pub fn copy_control_map_name_offset(record: &[u8]) -> Option<usize> {
    if let Some(offset) = record
        .windows(COPY_CONTROL_MAP_SHADER_NAME_LEN)
        .position(|window| window == COPY_CONTROL_MAP_SHADER_NAME)
    {
        return Some(offset);
    }
    if record.len() >= COPY_CONTROL_MAP_SHADER_NAME_WIDE_LEN {
        return (0..=record.len() - COPY_CONTROL_MAP_SHADER_NAME_WIDE_LEN).find(|&offset| {
            is_copy_control_map_shader(
                &record[offset..offset + COPY_CONTROL_MAP_SHADER_NAME_WIDE_LEN],
            )
        });
    }
    None
}

/// Identify a compiled `ps_3_0` program as the copy-control shader by its **bytecode body**,
/// independent of the cache record name.
///
/// Returns `Some("stock")` when the retail 120-byte body (`RETAIL_COPY_CONTROL_INSTRUCTIONS`) is
/// present, `Some("patched")` when the first 120 bytes of the canonical neutral 4-tap body for
/// `control_rt_side` are present (the pixel-cache lane already substituted it), or `None` for any
/// other shader. Both bodies are unique to this program (the surface lane requires exactly one
/// stock body per payload), so this is a content match rather than a guess.
pub fn copy_control_map_program_kind(program: &[u8], control_rt_side: u32) -> Option<&'static str> {
    let body_len = COPY_CONTROL_MAP_STOCK_BODY.len();
    if program
        .windows(body_len)
        .any(|window| window == COPY_CONTROL_MAP_STOCK_BODY)
    {
        return Some("stock");
    }
    let canonical = copy_control_map_instruction_bytes(control_rt_side);
    let prefix = &canonical[..body_len.min(canonical.len())];
    (program.len() >= prefix.len() && program.windows(prefix.len()).any(|window| window == prefix))
        .then_some("patched")
}

/// Default/canonical control-map side baked into `COPY_CONTROL_MAP_NEUTRAL_BODY` before
/// [`copy_control_map_ps30_words`] patches the active side (`2048` = retail 4 km control side).
pub const COPY_CONTROL_MAP_DEFAULT_CONTROL_RT_SIDE: u32 = 2048;

/// DWORD count of the instruction body (everything after the `ps_3_0` version token).
pub const COPY_CONTROL_MAP_BODY_WORDS: usize = 143;

/// DWORD count of the complete validated program (version token + body).
pub const COPY_CONTROL_MAP_PS30_WORDS: usize = COPY_CONTROL_MAP_BODY_WORDS + 1;

/// Canonical neutral 4-tap `float32` RG-decode instruction body (`def c0 .. end`, 572 bytes).
///
/// One owner for both substitution paths. The body's constants are patched by
/// [`copy_control_map_ps30_words`] for the active control side:
/// - `def c0` (body words 0..5): `control_rt_side, -0.5, 0.5, 1/control_rt_side`
/// - `def c1` (body words 6..11): `1.0, 1/255, -1/4096, 0` (RG decode constants)
/// - `def c2` (body words 12..17): `1/control_rt_side, 0.0, 0.0, 1.0` — `c2.z = 0.0` is the
///   neutral road-corridor weight (`1 + 0*B`, matching Vanilla; the retired `1 + 7*B` weight
///   pulled fill height onto the road at bridge-ramp junctions)
/// - sample taps use the c0/c2 offsets and decode `R`/`G` through c1; `oC0` is the decoded height.
#[rustfmt::skip]
const COPY_CONTROL_MAP_NEUTRAL_BODY: [u32; COPY_CONTROL_MAP_BODY_WORDS] = [
    0x05000051, 0xA00F0000, 0x45000000, 0xBF000000, 0x3F000000, 0x3A000000, 0x05000051, 0xA00F0001,
    0x3F800000, 0x3B808081, 0xB9800000, 0x00000000, 0x05000051, 0xA00F0002, 0x3A000000, 0x00000000,
    0x00000000, 0x3F800000, 0x0200001F, 0x80000005, 0x90030000, 0x0200001F, 0x90000000, 0xA00F080E,
    0x04000004, 0x80030000, 0x90E40000, 0xA0000000, 0xA0550000, 0x02000013, 0x800C0000, 0x80440000,
    0x03000002, 0x80030000, 0x81EE0000, 0x80E40000, 0x03000002, 0x80030000, 0x80E40000, 0xA0AA0000,
    0x03000005, 0x80030001, 0x80E40000, 0xA0FF0000, 0x03000042, 0x800F0001, 0x80E40001, 0xA0E4080E,
    0x02000001, 0x80010002, 0x80AA0001, 0x03000008, 0x80010001, 0x80E40001, 0xA0E40001, 0x04000004,
    0x80030003, 0x80E40000, 0xA0FF0000, 0xA0FF0000, 0x04000004, 0x800F0004, 0x80440000, 0xA0000002,
    0xA0140002, 0x03000042, 0x800F0003, 0x80E40003, 0xA0E4080E, 0x02000001, 0x80080002, 0x80AA0003,
    0x03000008, 0x80080001, 0x80E40003, 0xA0E40001, 0x03000042, 0x800F0003, 0x80E40004, 0xA0E4080E,
    0x03000042, 0x800F0004, 0x80EE0004, 0xA0E4080E, 0x02000001, 0x80020002, 0x80AA0003, 0x03000008,
    0x80020001, 0x80E40003, 0xA0E40001, 0x02000001, 0x80040002, 0x80AA0004, 0x03000008, 0x80040001,
    0x80E40004, 0xA0E40001, 0x04000004, 0x800F0002, 0x80E40002, 0xA0AA0002, 0xA0FF0002, 0x03000005,
    0x80030000, 0x80E80001, 0x80E80002, 0x04000004, 0x80030001, 0x80ED0001, 0x80ED0002, 0x81E40000,
    0x04000004, 0x80030000, 0x80AA0000, 0x80E40001, 0x80E40000, 0x04000012, 0x80010001, 0x80FF0000,
    0x80550000, 0x80000000, 0x04000012, 0x80060001, 0x80AA0000, 0x80F40002, 0x80E00002, 0x04000012,
    0x80010002, 0x80FF0000, 0x80AA0001, 0x80550001, 0x02000006, 0x80010000, 0x80000002, 0x03000005,
    0x80010800, 0x80000000, 0x80000001, 0x02000001, 0x800E0800, 0xA0550002, 0x0000FFFF,
];

/// Build the complete validated-shape `ps_3_0` program for `control_rt_side`.
///
/// The returned words start with the `0xFFFF_0300` version token followed by the canonical
/// neutral 4-tap RG-decode body patched for the side: `c0.x` (`control_rt_side`), `c0.w` and
/// `c2.x` (`1 / control_rt_side`), with `c2.z` fixed at `0.0` (neutral road weight). Sides are
/// clamped like the pixel-cache transform (`max(512)`); callers pass `2048`, `4096`, or `8192`.
pub fn copy_control_map_ps30_words(control_rt_side: u32) -> [u32; COPY_CONTROL_MAP_PS30_WORDS] {
    let mut words = [0u32; COPY_CONTROL_MAP_PS30_WORDS];
    words[0] = 0xFFFF_0300;
    words[1..].copy_from_slice(&COPY_CONTROL_MAP_NEUTRAL_BODY);
    let side = control_rt_side.max(512) as f32;
    let inv = 1.0_f32 / side;
    // Body indices: def c0 values at 2..5, def c2 values at 14..17 (program index = body + 1).
    words[1 + 2] = side.to_bits();
    words[1 + 5] = inv.to_bits();
    words[1 + 14] = inv.to_bits();
    words[1 + 16] = 0.0_f32.to_bits();
    words
}

/// The 572-byte instruction body (without the `ps_3_0` version token) for `control_rt_side`.
///
/// This is the exact byte slice the pixel-cache lane inserts into its 740-byte slot and the
/// runtime detour's returned array carries after its version token: both paths therefore ship
/// one byte-identical body for `4096` (8 km) and `8192` (16 km).
pub fn copy_control_map_instruction_bytes(
    control_rt_side: u32,
) -> [u8; COPY_CONTROL_MAP_BODY_WORDS * 4] {
    let words = copy_control_map_ps30_words(control_rt_side);
    let mut bytes = [0u8; COPY_CONTROL_MAP_BODY_WORDS * 4];
    for (index, word) in words[1..].iter().enumerate() {
        bytes[index * 4..index * 4 + 4].copy_from_slice(&word.to_le_bytes());
    }
    bytes
}

/// Which control-map side the runtime-compiled substitution should serve, or `None` to keep the
/// game's original bytecode.
///
/// Vanilla (`control_rt_side == 1024`) and any non-matching shader name keep the original; a
/// custom profile's `copyControlMapToHeightMap` uses the canonical body for its active side
/// (`2048`/`4096`/`8192` — no hardcoded 4096).
pub fn copy_control_map_control_side_for_runtime(
    control_rt_side: u32,
    shader_name_matches: bool,
) -> Option<u32> {
    (shader_name_matches && control_rt_side > 1024).then_some(control_rt_side)
}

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
            return Err(format!(
                "invalid operand length {operand_len} at word {idx}"
            ));
        }
        idx += 1 + operand_len;
        instructions += 1;
    }
    Err("missing ps_3_0 END token 0x0000FFFF".into())
}

/// Strongest bounded structural validation of an injected `ps_3_0` program before it reaches
/// `CreatePixelShaderCache`.
///
/// The system validator cannot be called from the call-site detour: `Direct3DShaderValidatorCreate9`
/// (ordinal 24, forwarded by the proxy) returns an `IDirect3DShaderValidator9` COM object whose
/// `Begin`/`Validate`/`End` methods need the game's `IDirect3DDevice9` and D3D9 compiler context,
/// which the CPU-side shader-cache detour does not receive (anchor: an
/// `IDirect3DDevice9::CreatePixelShader` device wrapper, slot 106, could validate the live device
/// stream). This validator is the bounded substitute: full
/// token framing plus SM3 opcode allowlist, exact operand counts, `dcl`-first/`def`-before-exec
/// ordering, exactly two `dcl`s, required `def`/`texld`, and an instruction bound. Together with
/// [`inspect_shader_blob`] in [`validated_ps30_bytes`], any corrupted version/opcode/operand
/// length/order/truncation is rejected before injection.
pub fn validate_ps30_program(words: &[u32]) -> Result<usize, String> {
    if words.first() != Some(&0xFFFF_0300) {
        return Err("ps_3_0 program must start with the 0xFFFF0300 version token".into());
    }
    let instructions = validate_ps30_token_stream(words)?;
    if instructions == 0 || instructions > MAX_PS30_INSTRUCTIONS {
        return Err(format!(
            "ps_3_0 instruction count {instructions} is outside 1..={MAX_PS30_INSTRUCTIONS}"
        ));
    }
    let mut idx = 1usize;
    let mut seen = 0usize;
    let mut dcl = 0usize;
    let mut defs = 0usize;
    let mut texld = 0usize;
    let mut exec_started = false;
    while idx < words.len() {
        let op_word = words[idx];
        if (op_word & 0xFFFF) as u16 == PS30_OPCODE_END {
            break;
        }
        let opcode = (op_word & 0xFFFF) as u16;
        let Some((name, expected_operands)) = ps30_opcode(opcode) else {
            return Err(format!(
                "unsupported ps_3_0 opcode 0x{opcode:04X} at word {idx}"
            ));
        };
        let operand_len = ((op_word >> 24) & 0x0F) as usize;
        if operand_len != expected_operands {
            return Err(format!(
                "ps_3_0 {name} at word {idx} has {operand_len} operand tokens, expected \
                 {expected_operands}"
            ));
        }
        match opcode {
            PS30_OPCODE_DCL => {
                if exec_started || dcl >= 2 {
                    return Err(format!(
                        "ps_3_0 dcl at word {idx} is misplaced or exceeds the two-declaration limit"
                    ));
                }
                dcl += 1;
            }
            PS30_OPCODE_DEF => {
                if exec_started {
                    return Err(format!(
                        "ps_3_0 def at word {idx} appears after an executable instruction"
                    ));
                }
                defs += 1;
            }
            _ => {
                exec_started = true;
                if opcode == PS30_OPCODE_TEXLD {
                    if dcl < 2 {
                        return Err(format!(
                            "ps_3_0 texld at word {idx} precedes its dcl declarations"
                        ));
                    }
                    texld += 1;
                }
            }
        }
        idx += 1 + operand_len;
        seen += 1;
    }
    if seen != instructions {
        return Err("ps_3_0 instruction count does not match the framed stream".into());
    }
    if dcl != 2 {
        return Err(format!(
            "ps_3_0 requires exactly two dcl instructions, found {dcl}"
        ));
    }
    if defs == 0 {
        return Err("ps_3_0 program has no def instruction".into());
    }
    if texld == 0 {
        return Err("ps_3_0 program has no texld instruction".into());
    }
    Ok(instructions)
}

/// Validate `words` structurally and through [`inspect_shader_blob`], then return the
/// little-endian D3D9 byte stream (without the leading length DWORD) and its summary.
pub fn validated_ps30_bytes(words: &[u32]) -> Result<(Vec<u8>, ShaderBytecodeSummary), String> {
    validate_ps30_program(words)?;
    let mut bytes = Vec::with_capacity(words.len() * 4);
    for &dword in words {
        bytes.extend_from_slice(&dword.to_le_bytes());
    }
    let total_len = u32::try_from(bytes.len() + 4)
        .map_err(|_| "shader bytecode exceeds u32 length".to_string())?;
    let mut container = Vec::with_capacity(bytes.len() + 4);
    container.extend_from_slice(&total_len.to_le_bytes());
    container.extend_from_slice(&bytes);
    let summary = inspect_shader_blob(&container)
        .ok_or_else(|| "shader bytecode failed D3D9 shader-blob validation".to_string())?;
    if summary.kind != ShaderKind::Pixel || summary.major_version != 3 || summary.minor_version != 0
    {
        return Err(format!("unexpected shader summary: {summary:?}"));
    }
    Ok((bytes, summary))
}

/// Log one bounded rejection line when the injected shader fails validation.
fn log_shader_validation_failure(reason: &str) {
    #[cfg(all(windows, not(test)))]
    crate::win32_loader::emit_log(
        simoder_core::LogLevel::Warning,
        simoder_core::LogSourceType::Loader,
        "simoder.region",
        &format!("REGION_SHADER reject reason={reason} fallback=vanilla"),
    );
    #[cfg(not(all(windows, not(test))))]
    let _ = reason;
}

/// Return the validated `ps_3_0` blob pointer for `control_rt_side`, or `None` when validation
/// fails.
///
/// The generated program is validated with [`validated_ps30_bytes`] (full SM3 framing plus
/// [`inspect_shader_blob`]); a valid program is leaked once per control side and cached. Failure
/// logs one `REGION_SHADER reject` WARN and makes the detour return the game's original bytecode
/// (vanilla path). The returned pointer is the version-token-first DWORD stream the
/// `CreatePixelShaderCache` seam expects.
pub fn validated_copy_control_map_ptr(control_rt_side: u32) -> Option<*const u8> {
    static VALIDATED: OnceLock<Mutex<BTreeMap<u32, usize>>> = OnceLock::new();
    let cache = VALIDATED.get_or_init(|| Mutex::new(BTreeMap::new()));
    {
        let guard = cache.lock();
        if let Some(pointer) = guard.get(&control_rt_side) {
            return Some(*pointer as *const u8);
        }
    }
    let words = copy_control_map_ps30_words(control_rt_side);
    match validated_ps30_bytes(&words) {
        Ok(_) => {
            // The game copies the bytecode inside `CreatePixelShader`, so a per-side static leak
            // (bounded to the three supported custom sides) is safe and keeps the pointer valid.
            let leaked: &'static [u32] = Box::leak(words.to_vec().into_boxed_slice());
            let pointer = leaked.as_ptr() as usize;
            let mut guard = cache.lock();
            guard.insert(control_rt_side, pointer);
            Some(pointer as *const u8)
        }
        Err(error) => {
            log_shader_validation_failure(&error);
            None
        }
    }
}

/// Return the little-endian byte stream of [`copy_control_map_ps30_words`] for `control_rt_side`
/// after verifying both SM3 instruction framing and [`inspect_shader_blob`].
pub fn copy_control_map_float32_ps30_bytes(
    control_rt_side: u32,
) -> Result<(Vec<u8>, ShaderBytecodeSummary), String> {
    let words = copy_control_map_ps30_words(control_rt_side);
    validated_ps30_bytes(&words)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_words(control_rt_side: u32) -> Vec<u32> {
        copy_control_map_ps30_words(control_rt_side).to_vec()
    }

    /// The neutral 4-tap RG-decode blob is accepted for every supported control side (2048/4096/
    /// 8192), keeps `c2.z = 0.0`, and decodes RG through the c1 constants instead of the retired
    /// 4-sample `±1/4096` average.
    #[test]
    fn shipped_blob_is_accepted_for_each_control_side() {
        for side in [2048u32, 4096, 8192] {
            let words = copy_control_map_ps30_words(side);
            let instructions = validate_ps30_program(&words).expect("valid ps_3_0");
            assert!(
                instructions >= 20,
                "expected full program, got {instructions}"
            );
            let (bytes, summary) = copy_control_map_float32_ps30_bytes(side).unwrap();
            assert_eq!(summary.kind, ShaderKind::Pixel);
            assert_eq!(summary.major_version, 3);
            assert_eq!(summary.minor_version, 0);
            assert_eq!(bytes.len(), COPY_CONTROL_MAP_PS30_WORDS * 4);
            assert!(validated_copy_control_map_ptr(side).is_some());
            let inv = 1.0_f32 / side as f32;
            assert_eq!(
                f32::from_bits(words[1 + 2]),
                side as f32,
                "c0.x = control side"
            );
            assert_eq!(f32::from_bits(words[1 + 3]), -0.5, "c0.y");
            assert_eq!(f32::from_bits(words[1 + 4]), 0.5, "c0.z");
            assert_eq!(f32::from_bits(words[1 + 5]), inv, "c0.w = 1/side");
            assert_eq!(f32::from_bits(words[1 + 14]), inv, "c2.x = 1/side");
            assert_eq!(
                f32::from_bits(words[1 + 16]),
                0.0,
                "c2.z neutral road weight"
            );
            assert_eq!(f32::from_bits(words[1 + 17]), 1.0, "c2.w");
            // def c1 is the RG-decode constant set: 1.0, 1/255, -1/4096, 0 (body values 8..11,
            // program indices 9..12).
            assert_eq!(words[1 + 8], 0x3F80_0000);
            assert_eq!(words[1 + 9], 0x3B80_8081);
            assert_eq!(words[1 + 10], 0xB980_0000);
            assert_eq!(words[1 + 11], 0);
            // No 4-sample averaging constant (0.25) and no ±1/4096 offset defs remain.
            assert!(
                !words.contains(&0x3E80_0000),
                "retired 0.25 average constant"
            );
            assert_eq!(
                words
                    .iter()
                    .filter(|&&word| word == 0xA00F_0003 || word == 0xA00F_0004)
                    .count(),
                0,
                "retired c3/c4 ±1/4096 offset defs"
            );
        }
    }

    /// One body owner: the runtime full program and the pixel-cache instruction body are the same
    /// bytes for 4096 and 8192, with only the version token differing; the two sides differ in
    /// their texel step.
    #[test]
    fn runtime_body_equals_pixel_cache_body_for_4096_and_8192() {
        let mut bodies = Vec::new();
        for side in [4096u32, 8192] {
            let words = copy_control_map_ps30_words(side);
            let mut from_program = Vec::with_capacity(572);
            for word in &words[1..] {
                from_program.extend_from_slice(&word.to_le_bytes());
            }
            let pixel_cache_body = copy_control_map_instruction_bytes(side);
            assert_eq!(pixel_cache_body.len(), 572);
            assert_eq!(pixel_cache_body.as_slice(), from_program.as_slice());
            bodies.push(pixel_cache_body);
        }
        assert_ne!(
            bodies[0], bodies[1],
            "4096 and 8192 must carry distinct texel steps"
        );
        assert_eq!(
            f32::from_bits(u32::from_le_bytes(bodies[0][8..12].try_into().unwrap())),
            4096.0
        );
        assert_eq!(
            f32::from_le_bytes(bodies[1][8..12].try_into().unwrap()),
            8192.0
        );
        assert_eq!(
            f32::from_le_bytes(bodies[0][64..68].try_into().unwrap()),
            0.0
        );
        assert_eq!(
            f32::from_le_bytes(bodies[1][64..68].try_into().unwrap()),
            0.0
        );
    }

    /// `select_pixel_shader_bytecode` decision: vanilla (1024) and non-matching names keep the
    /// original bytecode; custom control sides select their parameterised neutral body.
    #[test]
    fn runtime_selection_keeps_vanilla_and_non_copy_names_original() {
        for side in [4096u32, 8192] {
            assert_eq!(
                copy_control_map_control_side_for_runtime(side, true),
                Some(side)
            );
            assert_eq!(copy_control_map_control_side_for_runtime(side, false), None);
        }
        assert_eq!(copy_control_map_control_side_for_runtime(1024, true), None);
        assert_eq!(
            copy_control_map_control_side_for_runtime(2048, true),
            Some(2048)
        );
    }

    /// Stock `copyControlMapToHeightMap` and the canonical neutral 4-tap RG-decode body decode the
    /// same A8R8G8B8 RG-split control texel to the same normalized height; the retired 4-sample
    /// body averaged only R (`R/255`) and lost the fine G byte and B road cut, which doubles the
    /// fill mound and leaves `-4.02 m` flat step.
    #[test]
    fn canonical_body_matches_stock_height_geometry_and_retired_4sample_does_not() {
        // `copyHeightMapToRG`/`roadMaskPS` encode normalized `h` as R=floor(h*255)/255,
        // G=floor(frac(h*255)*255)/255, B=road weight; the height map is R32F normalized.
        fn encode_rg(z_meters: f32, road_b: u8) -> (f32, f32, f32) {
            let h = ((z_meters + 1024.0) / 2048.0).clamp(0.0, 1.0);
            let final_h = h * 255.0;
            let coarse = final_h.floor();
            let fine = ((final_h - coarse) * 255.0).floor();
            (coarse / 255.0, fine / 255.0, f32::from(road_b) / 255.0)
        }
        // Retail stock body: `mad r0.x, G, 1/255, R`; `mad o0.x, B, -1/4096, r0.x`.
        fn stock_decode((r, g, b): (f32, f32, f32)) -> f32 {
            let decoded = g * f32::from_bits(0x3B80_8081) + r; // c0.x = 1/255
            b * -f32::from_bits(0x3980_0000) + decoded // c0.y = 1/4096
        }
        // Canonical 4-tap body: `dp3 h, sample, c1` with c1 = (1.0, 1/255, -1/4096, 0).
        let words = copy_control_map_ps30_words(4096);
        let c1 = [
            f32::from_bits(words[1 + 8]),
            f32::from_bits(words[1 + 9]),
            f32::from_bits(words[1 + 10]),
        ];
        assert_eq!(c1, [1.0, 1.0 / 255.0, -1.0 / 4096.0]);
        fn canonical_decode((r, g, b): (f32, f32, f32), c1: [f32; 3]) -> f32 {
            r * c1[0] + g * c1[1] + b * c1[2]
        }
        let z_to_h = |h: f32| h * 2048.0 - 1024.0;
        let flat = encode_rg(0.0, 0);
        let fill = encode_rg(4.5, 255);
        let road = encode_rg(0.0, 255);
        for texel in [flat, fill, road] {
            assert!(
                (stock_decode(texel) - canonical_decode(texel, c1)).abs() < 1e-7,
                "canonical body must reproduce stock geometry for {texel:?}"
            );
        }
        // B=1 road cut: `-0.5/2048` normalized = -0.5 m; both bodies keep it.
        assert!((z_to_h(stock_decode(road)) - (-0.5)).abs() < 0.05);
        // Retired runtime 4-sample body: `def c0=0.25x4`, 4x texld average, output = mean(R).
        let retired_decode = |(r, _, _): (f32, f32, f32)| r;
        let flat_retired = z_to_h(retired_decode(flat));
        let fill_retired = z_to_h(retired_decode(fill));
        assert!(
            flat_retired < -4.0 && flat_retired > -4.1,
            "flat {flat_retired}"
        );
        assert!((fill_retired - 4.0).abs() < 0.05, "fill {fill_retired}");
        assert!(
            fill_retired - flat_retired > 8.0,
            "retired 4-sample body doubles the fill mound: {} m vs stock {} m",
            fill_retired - flat_retired,
            z_to_h(stock_decode(fill)) - z_to_h(stock_decode(flat)),
        );
    }

    /// Intentionally corrupted blobs are rejected before they can reach `CreatePixelShaderCache`.
    #[test]
    fn corrupted_blobs_are_rejected() {
        // Wrong version token.
        let mut words = valid_words(4096);
        words[0] = 0xFFFF_0200;
        assert!(validate_ps30_program(&words).is_err());

        // Unknown opcode in a DCL token (opcode 0x0099 is not in the SM3 allowlist).
        let mut words = valid_words(4096);
        words[1] = 0x0200_0099;
        assert!(validate_ps30_program(&words).is_err());

        // Wrong operand count on a DEF (claims 4 operand tokens instead of 5).
        let mut words = valid_words(4096);
        let def_index = words
            .iter()
            .position(|&word| (word & 0xFFFF) as u16 == PS30_OPCODE_DEF)
            .expect("def instruction");
        words[def_index] = 0x0400_0051;
        assert!(validate_ps30_program(&words).is_err());

        // Truncated stream (missing END and operand tokens).
        let words = valid_words(4096);
        assert!(validate_ps30_program(&words[..words.len() - 3]).is_err());

        // Trailing token after END.
        let mut words = valid_words(4096);
        words.push(0x0000_0000);
        assert!(validate_ps30_program(&words).is_err());

        // A program with no texld is not the 4-tap sampler.
        let mut words = valid_words(4096);
        words.retain(|&word| (word & 0xFFFF) as u16 != PS30_OPCODE_TEXLD);
        assert!(validate_ps30_program(&words).is_err());

        // DCL after executable instructions.
        let mut words = valid_words(4096);
        let dcl = words
            .iter()
            .position(|&word| (word & 0xFFFF) as u16 == PS30_OPCODE_DCL)
            .expect("dcl");
        let last = words.len() - 2;
        words.swap(dcl, last);
        assert!(validate_ps30_program(&words).is_err());
    }

    /// The per-patch kill-switch disables only this substitution; truthy spellings disable it and
    /// absent/unrecognised values leave it enabled.
    #[test]
    fn shader_patch_kill_switch_semantics() {
        for disabled in ["1", "true", "TRUE", " yes ", "On"] {
            assert!(
                !shader_patch_enabled_from(Some(disabled)),
                "{disabled:?} must disable the shader patch"
            );
        }
        for enabled in [
            None,
            Some("0"),
            Some("false"),
            Some("no"),
            Some("off"),
            Some(""),
        ] {
            assert!(
                shader_patch_enabled_from(enabled),
                "{enabled:?} must keep the shader patch enabled"
            );
        }
        assert_eq!(SHADER_PATCH_DISABLE_ENV, "SIMODER_DISABLE_SHADER_PATCH");
    }
}
