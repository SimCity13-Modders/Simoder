#![forbid(unsafe_code)]

//! `vs_3_0` token framing and the anchored world→UV rewrites.
//!
//! See the [module documentation](super) for the shared contract. Every public item is
//! `pub(crate)` because the only consumers are the in-memory surface lane and the region-engine
//! vertex-shader-cache seam.
//!
//! Five anchored families share the token walker and the legality gate: the compiled terrain
//! control-map `mad` (`oT#.zw`), the compiled and runtime-authored grass-billboard `mad`
//! (`oT#.xy`/`oT#.xyzw`, retargeted at [`SPARE_UNIFORM_REGISTER`]), the compiled ground-decal `mad`
//! (`oT#.xy`, retargeted at [`SPARE_GROUND_UNIFORM_REGISTER`]), and the compiled temporary
//! height-map lookup `mad` (lot/bridge height matching, grass slices and the grass-mask blur, also
//! retargeted at [`SPARE_UNIFORM_REGISTER`]).
//!
//! # One constant register per instruction
//!
//! `CreateVertexShader` rejects a `vs_3_0` instruction that reads two different constant registers
//! (`D3DERR_INVALIDCALL`; the D3DX assembler reports `X5752`). The retail terrain anchor reads the
//! shared `1 / 2048` multiplier and the `0.5` offset from the *same* register, so every retarget
//! here keeps both operands in one register:
//!
//! - a spare component of that register is reused (length-preserving), or
//! - a `def c<register>, 1 / city_meters, 0.5, 0, 0` is inserted after the comment chain and both
//!   operands are pointed at it (the program grows by 24 bytes).
//!
//! [`vs30_legality_error`] re-checks the whole rewritten stream (framing, declaration ordering and
//! the one-constant-register rule) before it is handed to D3D9.

use std::collections::BTreeSet;

use crate::resource_bridge::surface_targets::{contains, read_u32_le};

/// D3D9 `vs_3_0` version token (`0xFFFE_0300`).
pub(crate) const VS_3_0_VERSION_TOKEN: u32 = 0xFFFE_0300;

/// `vs_3_0` program header: the version token followed by the first comment token.
pub(crate) const VS_3_0_PROGRAM_HEADER: [u8; 6] = [0x00, 0x03, 0xFE, 0xFF, 0xFE, 0xFF];

/// Retail world-to-control-map-UV scale (`1 / 2048`).
pub(crate) const INV_2048_BITS: u32 = 0x3A00_0000;

/// The `0.5` control-map UV offset folded next to [`INV_2048_BITS`].
const HALF_BITS: u32 = 0x3F00_0000;

/// D3D9 shader-model 3.0 `END` token.
const END_TOKEN: u32 = 0x0000_FFFF;

/// `def` opcode token with its five trailing DWORDs (`dst` plus four immediates).
pub(crate) const DEF_OPCODE_TOKEN: u32 = 0x0500_0051;

/// Terrain marker carried in the compiled revisions' `DBUG` comment block.
pub(crate) const HEIGHT_MAP_UV_MARKER: &[u8] = b"heightMapUV";

/// Highest `vs_3_0` constant register (`MaxVertexShaderConst` is `256`, i.e. `c0..c255`).
pub(crate) const MAX_APPENDED_CONSTANT_REGISTER: u16 = 255;

/// `def` opcode.
const DEF_OPCODE: u16 = 0x0051;

/// `mad` opcode.
const MAD_OPCODE: u16 = 0x0004;

/// Declaration opcode (`dcl_*`); its operand words name registers and are not constant reads.
const DCL_OPCODE: u16 = 0x001F;

/// D3D9 constant register type (bits `28..=30` of a parameter token).
const CONSTANT_REGISTER_TYPE: u32 = 2;

/// D3D9 vertex-shader output register type.
const OUTPUT_REGISTER_TYPE: u32 = 6;

/// D3D9 source-token relative-addressing bit (`c[a0.x]`-style constant reads).
const RELATIVE_ADDRESSING_BIT: u32 = 0x2000;

/// One parsed instruction token and its operand words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Instruction {
    /// Byte offset of the instruction token inside the program.
    pub(crate) offset: usize,
    /// Full instruction (opcode) token.
    pub(crate) token: u32,
    /// The operand DWORDs that follow the token (`(token >> 24) & 0xF` of them).
    pub(crate) parameters: Vec<u32>,
}

impl Instruction {
    /// Opcode of this instruction (token bits `0..=15`).
    pub(crate) fn opcode(&self) -> u16 {
        (self.token & 0xFFFF) as u16
    }

    /// Number of operand DWORDs that follow the token.
    pub(crate) fn operand_words(&self) -> usize {
        ((self.token >> 24) & 0xF) as usize
    }
}

/// A `vs_3_0` program framed from its version token through its `END` token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProgramLayout {
    /// Offset of the first instruction token after the comment chain.
    pub(crate) instruction_start: usize,
    /// Every instruction in the program, in stream order.
    pub(crate) instructions: Vec<Instruction>,
    /// Offset of the `END` token; `end + 4` is the declared program length.
    pub(crate) end: usize,
}

/// Walk one program's leading comment chain and return the first instruction offset.
///
/// Returns `None` for an empty or overrunning comment block. A stream that does not start with a
/// comment token returns `start` unchanged, so a comment-less program is framed but carries no
/// terrain marker.
pub(crate) fn comment_chain_end(data: &[u8], start: usize) -> Option<usize> {
    let mut cursor = start;
    while cursor + 4 <= data.len() {
        let token = read_u32_le(data, cursor)?;
        if (token & 0xFFFF) != 0xFFFE {
            break;
        }
        let step = 4 * (1 + (token >> 16) as usize);
        if step <= 4 || cursor + step > data.len() {
            return None;
        }
        cursor += step;
    }
    Some(cursor)
}

/// Decode the instruction stream at `start`, accepting mid-stream comment blocks.
///
/// Returns the decoded instructions and the byte offset of the `END` token. A zero-length
/// instruction, an operand window that leaves `data`, or a missing `END` token is a fail-closed
/// error so a malformed stream is never rewritten from a guessed layout.
pub(crate) fn instructions_from(
    data: &[u8],
    start: usize,
) -> Result<(Vec<Instruction>, usize), String> {
    if start > data.len() {
        return Err(format!(
            "shader-model 3.0 instruction start 0x{start:08X} is past the {}-byte buffer",
            data.len()
        ));
    }
    let mut instructions = Vec::new();
    let mut cursor = start;
    loop {
        let Some(token) = read_u32_le(data, cursor) else {
            return Err(format!(
                "truncated shader-model 3.0 instruction stream at byte 0x{cursor:08X}"
            ));
        };
        if token == END_TOKEN {
            return Ok((instructions, cursor));
        }
        if (token & 0xFFFF) == 0xFFFE {
            let step = 4 * (1 + (token >> 16) as usize);
            if step <= 4 || cursor + step > data.len() {
                return Err(format!(
                    "malformed shader-model 3.0 comment block at byte 0x{cursor:08X}"
                ));
            }
            cursor += step;
            continue;
        }
        let opcode = (token & 0xFFFF) as u16;
        let words = ((token >> 24) & 0xF) as usize;
        // Valid D3D9 Shader Model 3.0 zero-operand control-flow / no-op opcodes (`d3d9types.h`):
        // NOP (0x00), RET (0x1C), ENDLOOP (0x1D), ENDREP (0x27), ELSE (0x2A), ENDIF (0x2B),
        // BREAK (0x2C). All other opcodes carry >= 1 parameter token.
        let valid_zero_operand = matches!(
            opcode,
            0x0000 | 0x001C | 0x001D | 0x0027 | 0x002A | 0x002B | 0x002C
        );
        if (words == 0 && !valid_zero_operand) || cursor + 4 * (1 + words) > data.len() {
            return Err(format!(
                "malformed shader-model 3.0 instruction at byte 0x{cursor:08X} (opcode=0x{opcode:04X}, words={words})"
            ));
        }
        let mut parameters = Vec::with_capacity(words);
        for word in 1..=words {
            let Some(parameter) = read_u32_le(data, cursor + 4 * word) else {
                return Err(format!(
                    "truncated shader-model 3.0 instruction at byte 0x{cursor:08X}"
                ));
            };
            parameters.push(parameter);
        }
        instructions.push(Instruction {
            offset: cursor,
            token,
            parameters,
        });
        cursor += 4 * (1 + words);
    }
}

/// Frame one declared `vs_3_0` program from its version token through its `END` token.
///
/// Unlike [`instructions_from`], this also requires the `END` token to terminate the **declared**
/// buffer exactly (the shader-cache loader's length is the program's authority), which is what lets
/// the seam reject a short or overlong token stream instead of reading into the next program.
pub(crate) fn parse_vs30_program(program: &[u8]) -> Result<ProgramLayout, String> {
    if read_u32_le(program, 0) != Some(VS_3_0_VERSION_TOKEN) {
        return Err(format!(
            "not a vs_3_0 program (version token {:?})",
            read_u32_le(program, 0)
        ));
    }
    let instruction_start = comment_chain_end(program, 4)
        .ok_or_else(|| "malformed vs_3_0 comment chain".to_string())?;
    let (instructions, end) = instructions_from(program, instruction_start)?;
    if end + 4 != program.len() {
        return Err(format!(
            "vs_3_0 END token at byte 0x{end:08X} does not terminate the {}-byte declared program",
            program.len()
        ));
    }
    Ok(ProgramLayout {
        instruction_start,
        instructions,
        end,
    })
}

/// Register type of a D3D9 parameter token (bits `28..=30`).
fn register_type(token: u32) -> u32 {
    (token >> 28) & 0x7
}

/// Register number of a D3D9 parameter token (bits `0..=10`).
fn register_number(token: u32) -> u16 {
    (token & 0x7FF) as u16
}

/// Four-component source swizzle of a D3D9 source token (`2` bits per component).
fn source_swizzle(token: u32) -> [u8; 4] {
    [0, 1, 2, 3].map(|component| ((token >> (16 + 2 * component)) & 0x3) as u8)
}

/// One defined component of a program-local `DEF` constant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ConstantComponent {
    register: u16,
    component: u8,
    bits: u32,
    offset: usize,
}

/// Every program-local `DEF` component and every constant component the program reads.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct ConstantInventory {
    components: Vec<ConstantComponent>,
    reads: BTreeSet<(u16, u8)>,
}

impl ConstantInventory {
    fn value(&self, register: u16, component: u8) -> Option<u32> {
        self.components
            .iter()
            .find(|candidate| candidate.register == register && candidate.component == component)
            .map(|candidate| candidate.bits)
    }

    /// First defined component of `register` that no instruction reads.
    ///
    /// Only components of one register are candidates: a `vs_3_0` instruction may read at most one
    /// constant register (`CreateVertexShader` rejects a stream that reads two), so the retargeted
    /// multiplier has to stay in the register the anchored `mad` already reads.
    fn spare_in_register(&self, register: u16) -> Option<(u16, u8, usize)> {
        for component in 0..4u8 {
            if self.reads.contains(&(register, component)) {
                continue;
            }
            if let Some(candidate) = self
                .components
                .iter()
                .find(|c| c.register == register && c.component == component)
            {
                return Some((register, component, candidate.offset));
            }
        }
        None
    }

    /// Highest `vs_3_0` constant register that is neither defined nor read by the program.
    fn free_register(&self) -> Option<u16> {
        let defined: BTreeSet<u16> = self.components.iter().map(|c| c.register).collect();
        (0..=MAX_APPENDED_CONSTANT_REGISTER).rev().find(|register| {
            !defined.contains(register)
                && (0..4u8).all(|component| !self.reads.contains(&(*register, component)))
        })
    }
}

/// Collect the program-local `DEF` constants and every constant component the program reads.
///
/// `dcl` operands are declarations, and `def` immediates are values, so neither is counted as a
/// constant read.
fn scan_constants(data: &[u8], instructions: &[Instruction]) -> ConstantInventory {
    let mut inventory = ConstantInventory::default();
    for instruction in instructions {
        match instruction.opcode() {
            DEF_OPCODE if instruction.parameters.len() == 5 => {
                let register = register_number(instruction.parameters[0]);
                for component in 0..4u8 {
                    let at = instruction.offset + 8 + component as usize * 4;
                    inventory.components.push(ConstantComponent {
                        register,
                        component,
                        bits: read_u32_le(data, at).unwrap_or(0),
                        offset: at,
                    });
                }
            }
            DCL_OPCODE => {}
            _ => {
                for parameter in instruction.parameters.iter().skip(1) {
                    if register_type(*parameter) != CONSTANT_REGISTER_TYPE {
                        continue;
                    }
                    let register = register_number(*parameter);
                    for component in source_swizzle(*parameter) {
                        inventory.reads.insert((register, component));
                    }
                }
            }
        }
    }
    inventory
}

/// One world-position control-map `mad` inside a terrain revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ControlMapMad {
    /// Offset of the constant-multiplier (`src1`) token.
    pub(crate) src1: usize,
    /// Original `src1` token; its modifier and reserved bits are preserved on retarget.
    pub(crate) original_src1: u32,
    /// Offset of the `0.5` offset (`src2`) token.
    pub(crate) src2: usize,
    /// Original `src2` token; its modifier and reserved bits are preserved on retarget.
    pub(crate) original_src2: u32,
    /// The single constant register both sources read (`vs_3_0` allows at most one per instruction).
    pub(crate) constant_register: u16,
    /// Value of the constant component `src1` reads, when the program defines it.
    pub(crate) multiplier_value: Option<u32>,
    /// Spare `(register, component, byte offset)` for `1 / city_meters`, when one exists.
    ///
    /// The register is always [`Self::constant_register`]: a spare component elsewhere would make
    /// the instruction read two constant registers, which `CreateVertexShader` rejects.
    pub(crate) spare: Option<(u16, u8, usize)>,
}

/// Locate every world-position control-map `mad` in one instruction stream.
///
/// The exact shape is `mad oT#.zw, <world>.xyxy, cInv.<c>, cHalf.<c+1>`: the destination is a
/// vertex-shader output register whose `z`/`w` mask carries the control-map UV, the first source is
/// the world-position temp (`x,y,x,y` swizzle), and the two constant sources select the shared
/// `1 / 2048` component and its `0.5` offset **from the same constant register**. No page-local
/// `gridUV` / `heightMapUV` / `heightMapUVPS` instruction matches this shape.
pub(crate) fn control_map_mads(
    data: &[u8],
    instructions: &[Instruction],
) -> Result<Vec<ControlMapMad>, String> {
    let constants = scan_constants(data, instructions);
    let mut mads = Vec::new();
    for instruction in instructions {
        if instruction.opcode() != MAD_OPCODE || instruction.operand_words() != 4 {
            continue;
        }
        let [dst, src0, src1, src2] = match instruction.parameters.as_slice() {
            [dst, src0, src1, src2] => [*dst, *src0, *src1, *src2],
            _ => continue,
        };
        if register_type(dst) != OUTPUT_REGISTER_TYPE || (dst >> 16) & 0xC != 0xC {
            continue;
        }
        if register_type(src0) != 0 || source_swizzle(src0) != [0, 1, 0, 1] {
            continue;
        }
        if register_type(src1) != CONSTANT_REGISTER_TYPE
            || register_type(src2) != CONSTANT_REGISTER_TYPE
        {
            continue;
        }
        let inv_swizzle = source_swizzle(src1);
        let half_swizzle = source_swizzle(src2);
        if inv_swizzle[2] != inv_swizzle[3] || half_swizzle[2] != half_swizzle[3] {
            continue;
        }
        let inv = (register_number(src1), inv_swizzle[2]);
        let half = (register_number(src2), half_swizzle[2]);
        // The retail revisions always read one constant register; a two-register stream is not a
        // legal `vs_3_0` instruction, so it is not this pass's anchor.
        if inv.0 != half.0 {
            continue;
        }
        if constants.value(half.0, half.1) != Some(HALF_BITS) {
            continue;
        }
        mads.push(ControlMapMad {
            src1: instruction.offset + 12,
            original_src1: src1,
            src2: instruction.offset + 16,
            original_src2: src2,
            constant_register: inv.0,
            multiplier_value: constants.value(inv.0, inv.1),
            spare: constants.spare_in_register(inv.0),
        });
    }
    Ok(mads)
}

/// The `1 / city_meters` retarget mechanism a rewrite used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RewriteMechanism {
    /// An existing spare `DEF` component **of the anchored `mad`'s own constant register** now
    /// carries `1 / city_meters`, so the instruction still reads that one register.
    SpareComponent {
        /// `DEF` register the multiplier reads.
        register: u16,
        /// Component of that register the multiplier reads.
        component: u8,
    },
    /// A new `def c<register>` carrying both `1 / city_meters` and the `0.5` offset was inserted
    /// immediately after the comment chain; both constant operands of the anchored `mad` read it,
    /// so the instruction still reads one constant register.
    InsertedDef {
        /// Register of the inserted `DEF`.
        register: u16,
    },
    /// A runtime-authored program was repointed at the host-uploaded spare-uniform register
    /// ([`SPARE_UNIFORM_REGISTER`]): the multiplier now reads
    /// [`SPARE_UNIFORM_BILLBOARD_SCALE_COMPONENT`] and the `0.5` offset reads
    /// [`SPARE_UNIFORM_BILLBOARD_HALF_COMPONENT`], so the program follows the per-city upload
    /// without a `def` and without a length change.
    SpareUniform {
        /// Reserved constant register the anchor reads.
        register: u16,
        /// Component the multiplier reads.
        multiplier_component: u8,
        /// Component the `0.5` offset reads.
        half_component: u8,
    },
}

/// Outcome of applying the anchored control-map rewrite to one declared program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TerrainControlMapRewrite {
    /// Not a terrain control-map program, a page-local-only revision, or a constant layout this
    /// pass does not own: the retail bytecode is forwarded unchanged.
    NotApplicable,
    /// The multiplier already reads `1 / city_meters` (the in-memory lane or an earlier seam pass
    /// retargeted it), so the program is left byte-identical.
    AlreadyRetargeted,
    /// A new program buffer whose only difference is the retargeted multiplier (plus the inserted
    /// `def` when no spare component existed).
    Rewritten {
        /// Rewritten program bytes, still framed from the version token through `END`.
        program: Vec<u8>,
        /// How the multiplier was retargeted.
        mechanism: RewriteMechanism,
    },
}

/// Preserve the source token's modifier/type bits and point it at `register.component`.
fn retarget_token(original: u32, register: u16, component: u8) -> u32 {
    (original & !(0x00FF_07FF)) | u32::from(register) | ((u32::from(component) * 0x55) << 16)
}

/// Return the single control-map `mad` of `mads`, failing closed on more than one.
fn single_control_mad(mads: &[ControlMapMad]) -> Result<Option<ControlMapMad>, String> {
    match mads {
        [] => Ok(None),
        [mad] => Ok(Some(*mad)),
        _ => Err(format!(
            "expected at most one world-position control-map multiplier, found {}",
            mads.len()
        )),
    }
}

/// Why one declared `vs_3_0` token stream is not a legal `CreateVertexShader` input.
///
/// The checks mirror the D3DX assembler's `X5731`/`X5752` rules and were confirmed against a live
/// `IDirect3DDevice9::CreateVertexShader` (a stream that breaks them returns
/// `D3DERR_INVALIDCALL`):
///
/// - the version token is `vs_3_0`, the declared buffer frames exactly one `END`-terminated stream
///   and its length is a whole number of DWORD tokens;
/// - every `def`/`dcl` declaration precedes the first executable instruction, and `END` stays last;
/// - an executable instruction reads **at most one distinct constant register** (several components
///   of the same register are fine; a relative `c[a0.x]` read counts as one unknown register).
///
/// Returns `None` when the stream is legal and `Some(reason)` otherwise. The region-engine seam
/// forwards the retail program whenever this reports a reason, so an invalid rewrite is never
/// published to D3D9.
pub(crate) fn vs30_legality_error(program: &[u8]) -> Option<String> {
    if !program.len().is_multiple_of(4) {
        return Some(format!(
            "vs_3_0 program length {} is not a whole number of DWORD tokens",
            program.len()
        ));
    }
    let layout = match parse_vs30_program(program) {
        Ok(layout) => layout,
        Err(error) => return Some(error),
    };
    let mut executable = false;
    for instruction in &layout.instructions {
        if is_declaration(instruction) {
            if executable {
                return Some(format!(
                    "{} token at byte 0x{:08X} follows the first executable instruction",
                    declaration_name(instruction),
                    instruction.offset
                ));
            }
            if let Some(reason) = illegal_declaration(instruction) {
                return Some(reason);
            }
            continue;
        }
        executable = true;
        if let Some(reason) = constant_register_reads_error(instruction) {
            return Some(reason);
        }
    }
    None
}

/// Whether `instruction` is a declaration (`def`/`dcl`) rather than an executable instruction.
fn is_declaration(instruction: &Instruction) -> bool {
    matches!(instruction.opcode(), DEF_OPCODE | DCL_OPCODE)
}

/// Mnemonic of a declaration for diagnostics.
fn declaration_name(instruction: &Instruction) -> &'static str {
    if instruction.opcode() == DEF_OPCODE {
        "def"
    } else {
        "dcl"
    }
}

/// Validate the destination shape of one `def` declaration.
fn illegal_declaration(instruction: &Instruction) -> Option<String> {
    if instruction.opcode() != DEF_OPCODE {
        return None;
    }
    let Some(destination) = instruction.parameters.first() else {
        return Some(format!(
            "def token at byte 0x{:08X} has no destination",
            instruction.offset
        ));
    };
    if register_type(*destination) != CONSTANT_REGISTER_TYPE {
        return Some(format!(
            "def token at byte 0x{:08X} does not define a constant register",
            instruction.offset
        ));
    }
    if (*destination >> 16) & 0xF != 0xF {
        return Some(format!(
            "def token at byte 0x{:08X} does not write every component",
            instruction.offset
        ));
    }
    None
}

/// Reject one instruction that reads more than one distinct constant register.
fn constant_register_reads_error(instruction: &Instruction) -> Option<String> {
    let mut registers: Vec<Option<u16>> = Vec::new();
    for parameter in instruction.parameters.iter().skip(1) {
        if register_type(*parameter) != CONSTANT_REGISTER_TYPE {
            continue;
        }
        let register = if *parameter & RELATIVE_ADDRESSING_BIT != 0 {
            None
        } else {
            Some(register_number(*parameter))
        };
        if !registers.contains(&register) {
            registers.push(register);
        }
    }
    if registers.len() > 1 {
        return Some(format!(
            "instruction at byte 0x{:08X} reads {} different constant registers; vs_3_0 allows at \
             most one per instruction",
            instruction.offset,
            registers.len()
        ));
    }
    None
}

/// Re-parse a rewritten program, prove it is a legal `vs_3_0` stream and that its multiplier now
/// reads `1 / city_meters`.
fn verify_rewritten(program: &[u8], inv_city: u32, expected_src1: usize) -> Result<(), String> {
    if let Some(reason) = vs30_legality_error(program) {
        return Err(format!("rewritten program is not legal vs_3_0: {reason}"));
    }
    let layout = parse_vs30_program(program)?;
    let mads = control_map_mads(program, &layout.instructions)?;
    let Some(mad) = single_control_mad(&mads)? else {
        return Err("rewritten program lost its control-map multiplier".into());
    };
    if mad.src1 != expected_src1 || mad.multiplier_value != Some(inv_city) {
        return Err("rewritten program failed its post-condition".into());
    }
    Ok(())
}

/// Rewrite the terrain control-map multiplier of one declared `vs_3_0` program.
///
/// Only the single world-position `mad` that feeds the control map is retargeted; the shared
/// `1 / 2048` `DEF` (and therefore every page-local grid/height UV) is never rewritten. The
/// retarget keeps the instruction reading **one** constant register:
///
/// - when the anchored `mad`'s register has an unread component, the rewrite parks
///   `1 / city_meters` there and points the multiplier at it (length-preserving);
/// - otherwise a `def c<register>` carrying both `1 / city_meters` and the `0.5` offset is inserted
///   immediately after the version token and comment chain, and both constant operands of the
///   anchored `mad` are moved to it (the program grows by 24 bytes).
///
/// A program that already reads `1 / city_meters` is
/// [`TerrainControlMapRewrite::AlreadyRetargeted`], which makes the seam idempotent for the programs
/// the in-memory lane already patched and for a repeated create of the same program.
///
/// The plan is applied to an owned copy and re-verified with [`vs30_legality_error`] and
/// [`parse_vs30_program`] before it is returned, so a rejected program leaves the caller's bytes
/// untouched.
///
/// # Errors
///
/// Fails closed on a malformed token stream, on more than one control-map multiplier, on a rewrite
/// that would not be a legal `vs_3_0` stream, and when a no-spare revision needs an inserted `def`
/// but no vertex-shader constant register is free.
pub(crate) fn rewrite_terrain_control_map_uv(
    program: &[u8],
    city_meters: u32,
) -> Result<TerrainControlMapRewrite, String> {
    if city_meters <= 2048 {
        return Ok(TerrainControlMapRewrite::NotApplicable);
    }
    let layout = parse_vs30_program(program)?;
    if !contains(&program[4..layout.instruction_start], HEIGHT_MAP_UV_MARKER) {
        return Ok(TerrainControlMapRewrite::NotApplicable);
    }
    let mads = control_map_mads(program, &layout.instructions)?;
    let Some(mad) = single_control_mad(&mads)? else {
        return Ok(TerrainControlMapRewrite::NotApplicable);
    };
    let inv_city = (1.0_f32 / city_meters as f32).to_bits();
    match mad.multiplier_value {
        Some(value) if value == INV_2048_BITS => {}
        Some(value) if value == inv_city => return Ok(TerrainControlMapRewrite::AlreadyRetargeted),
        _ => return Ok(TerrainControlMapRewrite::NotApplicable),
    }

    if let Some((register, component, offset)) = mad.spare {
        let mut rewritten = program.to_vec();
        rewritten[offset..offset + 4].copy_from_slice(&inv_city.to_le_bytes());
        rewritten[mad.src1..mad.src1 + 4]
            .copy_from_slice(&retarget_token(mad.original_src1, register, component).to_le_bytes());
        verify_rewritten(&rewritten, inv_city, mad.src1)?;
        return Ok(TerrainControlMapRewrite::Rewritten {
            program: rewritten,
            mechanism: RewriteMechanism::SpareComponent {
                register,
                component,
            },
        });
    }

    let constants = scan_constants(program, &layout.instructions);
    let register = constants.free_register().ok_or_else(|| {
        "no free vs_3_0 constant register for the terrain control-map scale".to_string()
    })?;
    // Insert at the first instruction offset: the new declaration joins the existing `def`/`dcl`
    // block, so every declaration still precedes the first executable instruction and the `END`
    // token stays last. For a comment-less program this is byte 4, immediately after the version
    // token.
    let insert_at = layout.instruction_start;
    let def = [
        DEF_OPCODE_TOKEN,
        0xA00F_0000 | u32::from(register),
        inv_city,
        HALF_BITS,
        0,
        0,
    ];
    let mut rewritten = Vec::with_capacity(program.len() + 24);
    rewritten.extend_from_slice(&program[..insert_at]);
    for word in def {
        rewritten.extend_from_slice(&word.to_le_bytes());
    }
    rewritten.extend_from_slice(&program[insert_at..]);
    let new_src1 = mad.src1 + 24;
    let new_src2 = mad.src2 + 24;
    rewritten[new_src1..new_src1 + 4]
        .copy_from_slice(&retarget_token(mad.original_src1, register, 0).to_le_bytes());
    rewritten[new_src2..new_src2 + 4]
        .copy_from_slice(&retarget_token(mad.original_src2, register, 1).to_le_bytes());
    verify_rewritten(&rewritten, inv_city, new_src1)?;
    Ok(TerrainControlMapRewrite::Rewritten {
        program: rewritten,
        mechanism: RewriteMechanism::InsertedDef { register },
    })
}

/// Reserved `vs_3_0` constant register carrying the terrain control-map scale and `0.5` offset.
///
/// The B2 lane's mount-time retarget points the world-position control-map `mad` at
/// `c255.x` (scale) and `c255.y` (the `0.5` offset) and the host uploads the pair once per city
/// scope with `IDirect3DDevice9::SetVertexShaderConstantF`. Both operands read the same constant
/// register, which is what keeps the instruction a legal `vs_3_0` instruction.
///
/// # Inventory proof (never read or written by a retail program)
///
/// Measured over all `vs_3_0` programs of the four retail `0x40212004` pixel-cache instances
/// (`0469A3F7:40212004:0000000000000000..3`, extracted from the local `SimCity_App.package` and
/// digest-pinned in [`crate::resource_bridge::SURFACE_RESOURCE_ENTRIES`]):
///
/// | instance | sha256 (retail) | `vs_3_0` programs | `heightMapUV` | uses of `c255` |
/// | --- | --- | --- | --- | --- |
/// | 0 | `0a1cf385…2929bf` | 1700 | 21 | 0 |
/// | 1 | `502c766e…4f6a54` | 1693 | 21 | 0 |
/// | 2 | `3d565aca…33bead` | 1694 | 21 | 0 |
/// | 3 | `d92f85f4…5f2ebe` | 1694 | 21 | 0 |
///
/// The inventory also rejected the issue's candidate `c223`: six programs per instance read it
/// (`0x2ED0A9`, `0x2F6C4A`, `0x31EFA3`, `0x329810`, `0x337D60` [`texcoord7`], `0x33D491` in
/// instance 0; the other instances shift by the payload edit). `c249`–`c255` are the only globally
/// unread holding registers; `c255` is the highest legal `vs_3_0` constant.
pub(crate) const SPARE_UNIFORM_REGISTER: u16 = 255;

/// Component of [`SPARE_UNIFORM_REGISTER`] carrying `1 / city_meters`.
pub(crate) const SPARE_UNIFORM_SCALE_COMPONENT: u8 = 0;

/// Component of [`SPARE_UNIFORM_REGISTER`] carrying the control-map `0.5` offset.
pub(crate) const SPARE_UNIFORM_HALF_COMPONENT: u8 = 1;

/// Component of [`SPARE_UNIFORM_REGISTER`] carrying the runtime grass-billboard scale.
pub(crate) const SPARE_UNIFORM_BILLBOARD_SCALE_COMPONENT: u8 = 2;

/// Component of [`SPARE_UNIFORM_REGISTER`] carrying the runtime grass-billboard `0.5` offset.
pub(crate) const SPARE_UNIFORM_BILLBOARD_HALF_COMPONENT: u8 = 3;

/// Reserved `vs_3_0` constant register carrying the compiled ground/lot world→UV pair.
///
/// The compiled `ground-decal` family is the three lot/bridge ground vertex programs
/// (`lotInstanceInfo`/`flatteningExpansion` revisions, nine cached copies in each of the four
/// `0x40212004` quality payloads) whose single anchored instruction computes
/// `topDownUV = worldPosition.xy * (1 / 2048) + 0.5` for the ground decal and lot-overlay program
/// family that samples `combinedEcoMapRT`/`combinedContourMapRT` and the lot overlay/detail maps
/// The retail `1 / 2048` maps the whole `2048 m` city,
/// so on a `side_meters` city the ground decal content is magnified `side / 2048` times.
///
/// [`SPARE_UNIFORM_REGISTER`] (`c255`) is fully allocated by the terrain (`x`/`y`) and runtime
/// grass-billboard (`z`/`w`) families, so this family takes the next highest legal holding
/// register, `c254`, and the host upload fills both registers in one contiguous
/// `SetVertexShaderConstantF(device, c254, [8 floats], 2)` call.
///
/// # Inventory proof (never read or written by a retail program)
///
/// Measured over all `vs_3_0` and `ps_3_0` programs of the four retail `0x40212004`
/// pixel-cache instances (retail `SimCity_App.package`, the payloads pinned by
/// [`crate::resource_bridge::SURFACE_RESOURCE_ENTRIES`]):
///
/// | instance | programs | reads of `c254` | defs of `c254` |
/// | --- | --- | --- | --- |
/// | `0469A3F7:40212004:0` | 1838 | 0 | 0 |
/// | `0469A3F7:40212004:1` | 1822 | 0 | 0 |
/// | `0469A3F7:40212004:2` | 1814 | 0 | 0 |
/// | `0469A3F7:40212004:3` | 1813 | 0 | 0 |
///
/// The existing inventory on [`SPARE_UNIFORM_REGISTER`] shows the retail family never reads
/// `c249`–`c255`, and `c254` is the highest still-free register below the taken `c255`.
pub(crate) const SPARE_GROUND_UNIFORM_REGISTER: u16 = 254;

/// Component of [`SPARE_GROUND_UNIFORM_REGISTER`] carrying `1 / city_meters`.
pub(crate) const SPARE_GROUND_SCALE_COMPONENT: u8 = 0;

/// Component of [`SPARE_GROUND_UNIFORM_REGISTER`] carrying the `0.5` UV bias.
pub(crate) const SPARE_GROUND_HALF_COMPONENT: u8 = 1;

/// Outcome of retargeting one terrain program at the reserved spare-uniform register.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SpareUniformPatch {
    /// Not a terrain control-map program: the bytes are left untouched.
    NotApplicable,
    /// The anchored `mad` already reads the reserved register: a repeated mount is a no-op.
    AlreadyPatched,
    /// Both constant operands of the anchored `mad` now read the reserved register.
    Patched,
}

/// Whether one instruction reads any component of the reserved spare-uniform register.
fn reads_spare_uniform(instruction: &Instruction) -> bool {
    instruction.parameters.iter().skip(1).any(|parameter| {
        register_type(*parameter) == CONSTANT_REGISTER_TYPE
            && register_number(*parameter) == SPARE_UNIFORM_REGISTER
    })
}

/// Offsets of the anchored `mad`'s `src1` tokens that already read the reserved register.
///
/// The patched shape is `mad oT#.zw, <world>.xyxy, c255.xxxx, c255.yyyy`: same destination and
/// world-position source as the retail anchor, both constant operands on the reserved register with
/// the scale and offset swizzles. This is the idempotency predicate the mount lane and the
/// `CreateVertexShaderCache` seam use to recognise an already-retargeted program.
pub(crate) fn spare_uniform_anchors(instructions: &[Instruction]) -> Vec<usize> {
    let mut anchors = Vec::new();
    for instruction in instructions {
        if instruction.opcode() != MAD_OPCODE || instruction.operand_words() != 4 {
            continue;
        }
        let [dst, src0, src1, src2] = match instruction.parameters.as_slice() {
            [dst, src0, src1, src2] => [*dst, *src0, *src1, *src2],
            _ => continue,
        };
        if register_type(dst) != OUTPUT_REGISTER_TYPE || (dst >> 16) & 0xC != 0xC {
            continue;
        }
        if register_type(src0) != 0 || source_swizzle(src0) != [0, 1, 0, 1] {
            continue;
        }
        if register_type(src1) != CONSTANT_REGISTER_TYPE
            || register_type(src2) != CONSTANT_REGISTER_TYPE
        {
            continue;
        }
        if register_number(src1) != SPARE_UNIFORM_REGISTER
            || register_number(src2) != SPARE_UNIFORM_REGISTER
        {
            continue;
        }
        if source_swizzle(src1) != [SPARE_UNIFORM_SCALE_COMPONENT; 4]
            || source_swizzle(src2) != [SPARE_UNIFORM_HALF_COMPONENT; 4]
        {
            continue;
        }
        anchors.push(instruction.offset + 12);
    }
    anchors
}

/// `true` when this program's anchored control-map `mad` already reads the reserved register.
pub(crate) fn spare_uniform_retargeted(program: &[u8]) -> Result<bool, String> {
    let layout = parse_vs30_program(program)?;
    Ok(!spare_uniform_anchors(&layout.instructions).is_empty())
}

/// Retarget one terrain program's world-position control-map `mad` at the reserved register.
///
/// Only the anchored instruction's two constant operands change: `src1` reads
/// `c255.x` (`1 / city_meters`) and `src2` reads `c255.y` (the `0.5` offset). The shared
/// `1 / 2048` `DEF` is never rewritten, no `def` is inserted and the program length is unchanged,
/// so the mount lane stays length-preserving and the page-local UVs keep their retail values.
///
/// # Errors
///
/// Fails closed when the program is not a framed, legal `vs_3_0` stream, when it already carries a
/// different use of the reserved register (a `def` or any other read), when more than one
/// world-position control-map `mad` matches, or when the retargeted stream fails
/// [`vs30_legality_error`]/the post-condition.
pub(crate) fn patch_control_map_to_spare_uniform(
    program: &mut [u8],
) -> Result<SpareUniformPatch, String> {
    let layout = parse_vs30_program(program)?;
    if !contains(&program[4..layout.instruction_start], HEIGHT_MAP_UV_MARKER) {
        return Ok(SpareUniformPatch::NotApplicable);
    }
    let existing = spare_uniform_anchors(&layout.instructions);
    match existing.len() {
        0 => {}
        1 => return Ok(SpareUniformPatch::AlreadyPatched),
        count => {
            return Err(format!(
                "expected at most one spare-uniform control-map multiplier, found {count}"
            ));
        }
    }
    let mads = control_map_mads(program, &layout.instructions)?;
    let Some(mad) = single_control_mad(&mads)? else {
        return Ok(SpareUniformPatch::NotApplicable);
    };
    if mad.multiplier_value != Some(INV_2048_BITS) {
        return Ok(SpareUniformPatch::NotApplicable);
    }
    // A program that already uses the reserved register for anything else would be corrupted by
    // the host upload, so the patch is refused instead of taking the register over.
    for instruction in &layout.instructions {
        if instruction.opcode() == DEF_OPCODE
            && instruction.parameters.len() == 5
            && register_number(instruction.parameters[0]) == SPARE_UNIFORM_REGISTER
        {
            return Err(format!(
                "vs_3_0 program at 0x{:08X} defines the reserved spare register c{}",
                instruction.offset, SPARE_UNIFORM_REGISTER
            ));
        }
        if instruction.opcode() != DEF_OPCODE
            && instruction.opcode() != DCL_OPCODE
            && reads_spare_uniform(instruction)
        {
            return Err(format!(
                "vs_3_0 program at 0x{:08X} already reads the reserved spare register c{}",
                instruction.offset, SPARE_UNIFORM_REGISTER
            ));
        }
    }
    let anchor_offset = mad.src1 - 12;
    program[mad.src1..mad.src1 + 4].copy_from_slice(
        &retarget_token(
            mad.original_src1,
            SPARE_UNIFORM_REGISTER,
            SPARE_UNIFORM_SCALE_COMPONENT,
        )
        .to_le_bytes(),
    );
    program[mad.src2..mad.src2 + 4].copy_from_slice(
        &retarget_token(
            mad.original_src2,
            SPARE_UNIFORM_REGISTER,
            SPARE_UNIFORM_HALF_COMPONENT,
        )
        .to_le_bytes(),
    );
    if let Some(reason) = vs30_legality_error(program) {
        return Err(format!(
            "spare-uniform retarget is not legal vs_3_0: {reason}"
        ));
    }
    let patched = parse_vs30_program(program)?;
    if spare_uniform_anchors(&patched.instructions).len() != 1 {
        return Err("spare-uniform retarget lost its anchored multiplier".into());
    }
    for instruction in &patched.instructions {
        if instruction.offset != anchor_offset
            && instruction.opcode() != DEF_OPCODE
            && instruction.opcode() != DCL_OPCODE
            && reads_spare_uniform(instruction)
        {
            return Err(format!(
                "spare-uniform retarget wrote the reserved register into instruction 0x{:08X}",
                instruction.offset
            ));
        }
    }
    Ok(SpareUniformPatch::Patched)
}

/// `mul` opcode.
const MUL_OPCODE: u16 = 0x0005;

/// D3D9 `vs_3_0` `texldl` opcode (the only consumer of the compiled height-map lookup UV).
const TEXLDL_OPCODE: u16 = 0x005F;

/// IEEE-754 bits of `1.0f32`, the multiplier component the compiled grass-mask-blur UV uses when
/// it converts its `position / 1024 + 1` intermediate into a world UV.
const ONE_BITS: u32 = 0x3F80_0000;

/// Marker carried by the compiled lot/bridge, grass-slice and grass-mask-blur revisions that sample
/// a height map; gates the height-map UV rewrite to those families only.
const HEIGHT_MAP_MARKER: &[u8] = b"HeightMap";

/// Operand shape of a temporary-destination `mad` that builds a `float2` world UV from a world
/// `x,y` pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TempWorldMadShape {
    /// Offset of the `mad` instruction token.
    anchor: usize,
    /// Temporary register number written by the `mad`.
    dst_register: u16,
    /// Offset of the constant-multiplier (`src1`) token.
    src1: usize,
    /// Original `src1` token; modifiers and reserved bits are preserved on retarget.
    original_src1: u32,
    /// Offset of the `0.5`-offset (`src2`) token.
    src2: usize,
    /// Original `src2` token; modifiers and reserved bits are preserved on retarget.
    original_src2: u32,
    /// Swizzle of `src1`; lanes `0..=1` are the multiplier component and lanes `2..=3` the
    /// component the retail `.zw` lanes read.
    swizzle1: [u8; 4],
    /// Swizzle of `src2`; lanes `0..=1` are the `0.5` component and lanes `2..=3` the component the
    /// retail `.zw` lanes read.
    swizzle2: [u8; 4],
    /// The single constant register both sources read.
    constant_register: u16,
}

/// Test one instruction for the temporary-destination world-UV `mad` operand shape.
///
/// Accepted shapes:
/// - destination: a `vs_3_0` temporary (`r0`..`r11`) written with the `.xyzw` mask;
/// - first source: a temporary or input world-position pair (`x`/`y` in the first two swizzle
///   components);
/// - second and third sources: two components of the **same** constant register, with the
///   multiplier and `0.5` components replicated over lanes `0..=1` and the remaining component
///   replicated over lanes `2..=3`.
fn temp_world_mad_shape(instruction: &Instruction) -> Option<TempWorldMadShape> {
    if instruction.opcode() != MAD_OPCODE || instruction.operand_words() != 4 {
        return None;
    }
    let [dst, src0, src1, src2] = match instruction.parameters.as_slice() {
        [dst, src0, src1, src2] => [*dst, *src0, *src1, *src2],
        _ => return None,
    };
    if register_type(dst) != TEMP_REGISTER_TYPE || (dst >> 16) & 0xF != WRITE_MASK_XYZW {
        return None;
    }
    let world = source_swizzle(src0);
    if world[0] == world[1] || world[0] > 1 || world[1] > 1 {
        return None;
    }
    let world_register_ok = match register_type(src0) {
        TEMP_REGISTER_TYPE => register_number(src0) <= MAX_VS30_TEMP_REGISTER,
        INPUT_REGISTER_TYPE => register_number(src0) <= MAX_VS30_INPUT_REGISTER,
        _ => false,
    };
    if !world_register_ok {
        return None;
    }
    if register_type(src1) != CONSTANT_REGISTER_TYPE
        || register_type(src2) != CONSTANT_REGISTER_TYPE
    {
        return None;
    }
    let swizzle1 = source_swizzle(src1);
    let swizzle2 = source_swizzle(src2);
    if swizzle1[0] != swizzle1[1]
        || swizzle1[2] != swizzle1[3]
        || swizzle2[0] != swizzle2[1]
        || swizzle2[2] != swizzle2[3]
    {
        return None;
    }
    let constant_register = register_number(src1);
    if register_number(src2) != constant_register || constant_register > 255 {
        return None;
    }
    Some(TempWorldMadShape {
        anchor: instruction.offset,
        dst_register: register_number(dst),
        src1: instruction.offset + 12,
        original_src1: src1,
        src2: instruction.offset + 16,
        original_src2: src2,
        swizzle1,
        swizzle2,
        constant_register,
    })
}

/// The compiled retail temporary world-UV shape a program carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HeightMapUvFamily {
    /// `mad r#.xyzw, world.xyxx, cInv.xxyy, cHalf.zzyy` immediately followed by the `texldl` that
    /// samples `HeightMapVS` for terrain-height matching (lot/bridge ground, grass slices). Only
    /// the `.xy` lanes are read by the `texldl` coordinate; the `.zw` lanes written by the same
    /// instruction are dead.
    HeightSample,
    /// `mad r#.xyzw, world.xyxy, cInv.yyxx, cHalf.wwzz` followed by
    /// `mul oT#.xyzw, r#.zwzw, cHalf.wwww` (grass-mask blur): both the height sample (`.xy`) and
    /// the world→UV output (`oT#`, computed from `.zw * 0.5`) depend on the retail `1 / 2048`
    /// constant, so both instructions are retargeted.
    GrassMaskBlur {
        /// Component of the shared `DEF` constant that holds `1.0`, used to keep the companion
        /// `mul` equal to `r#.zw` after the `mad` writes the world UV into `.zw`.
        one_component: u8,
        /// Offset of the `mul`'s `src1` constant token.
        mul_src1: usize,
        /// Original `mul` `src1` token.
        mul_original_src1: u32,
    },
}

/// One matched height-map world-UV family site.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct HeightMapUvAnchor {
    shape: TempWorldMadShape,
    family: HeightMapUvFamily,
}

/// Match the compiled height-map world-UV instruction shape against the program's `DEF` constants.
fn height_map_uv_anchor(
    instruction: &Instruction,
    next: Option<&Instruction>,
    constants: &ConstantInventory,
) -> Option<HeightMapUvAnchor> {
    let shape = temp_world_mad_shape(instruction)?;
    let register = shape.constant_register;
    let [m, _, o1a, o1b] = shape.swizzle1;
    let [h, _, o2a, o2b] = shape.swizzle2;
    if o1a != o1b || o2a != o2b {
        return None;
    }
    let (o1, o2) = (o1a, o2a);
    if m == h || m == o1 || h == o1 || m == o2 || h == o2 {
        return None;
    }
    if constants.value(register, m) != Some(INV_2048_BITS)
        || constants.value(register, h) != Some(HALF_BITS)
    {
        return None;
    }
    if o1 == o2 {
        if constants.value(register, o1) != Some(0) {
            return None;
        }
        let next = next?;
        if next.opcode() != TEXLDL_OPCODE || next.parameters.len() < 2 {
            return None;
        }
        if register_type(next.parameters[1]) != TEMP_REGISTER_TYPE
            || register_number(next.parameters[1]) != shape.dst_register
        {
            return None;
        }
        return Some(HeightMapUvAnchor {
            shape,
            family: HeightMapUvFamily::HeightSample,
        });
    }
    if constants.value(register, o2) != Some(ONE_BITS) {
        return None;
    }
    let next = next?;
    if next.opcode() != MUL_OPCODE || next.parameters.len() != 3 {
        return None;
    }
    let [dst, src0, src1] = match next.parameters.as_slice() {
        [dst, src0, src1] => [*dst, *src0, *src1],
        _ => return None,
    };
    if register_type(dst) != OUTPUT_REGISTER_TYPE || (dst >> 16) & 0xF != WRITE_MASK_XYZW {
        return None;
    }
    if register_type(src0) != TEMP_REGISTER_TYPE
        || register_number(src0) != shape.dst_register
        || source_swizzle(src0) != [2, 3, 2, 3]
    {
        return None;
    }
    if register_type(src1) != CONSTANT_REGISTER_TYPE
        || register_number(src1) != register
        || source_swizzle(src1) != [h, h, h, h]
    {
        return None;
    }
    Some(HeightMapUvAnchor {
        shape,
        family: HeightMapUvFamily::GrassMaskBlur {
            one_component: o2,
            mul_src1: next.offset + 12,
            mul_original_src1: src1,
        },
    })
}

/// Rewrite a constant source token to the replicated `component` of `register`, preserving source
/// modifiers and reserved bits.
fn retarget_const_component(original: u32, register: u16, component: u8) -> u32 {
    let c = (component & 0x3) as u32;
    let swizzle = c | (c << 2) | (c << 4) | (c << 6);
    let cleared = original & !0x70FF_1FFF;
    cleared
        | 0x8000_0000
        | (CONSTANT_REGISTER_TYPE << 28)
        | (swizzle << 16)
        | (register as u32 & 0x7FF)
}

/// Whether the program's height-map world-UV anchor already reads the reserved register `c255`.
///
/// This is the idempotency predicate of [`rewrite_height_map_world_uvs`]: the retargeted anchor no
/// longer reads its program-local `DEF`, so the value-based match cannot see it.
fn height_map_uv_already_retargeted(instructions: &[Instruction]) -> bool {
    instructions.iter().any(|instruction| {
        let Some(shape) = temp_world_mad_shape(instruction) else {
            return false;
        };
        if shape.constant_register != SPARE_UNIFORM_REGISTER {
            return false;
        }
        let [m, m2, _, _] = shape.swizzle1;
        let [h, h2, _, _] = shape.swizzle2;
        m == m2
            && h == h2
            && m == SPARE_UNIFORM_SCALE_COMPONENT
            && h == SPARE_UNIFORM_HALF_COMPONENT
    })
}

/// Outcome of [`rewrite_height_map_world_uvs`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HeightMapUvRewrite {
    /// The program does not carry the compiled height-map world-UV shape (or is a Vanilla-sized
    /// profile), so it is forwarded byte-identical.
    NotApplicable {
        /// Stable reason label for diagnostics.
        reason: &'static str,
    },
    /// The anchor already reads `c255.x/.y`, so the program is left byte-identical.
    AlreadyRetargeted,
    /// A rewritten program whose only differences are the retargeted constant operands.
    Rewritten {
        /// Rewritten program bytes, still framed from the version token through `END`.
        program: Vec<u8>,
        /// Number of retail height-map world-UV anchors retargeted.
        anchors: usize,
        /// Number of companion `mul` operands retargeted (the grass-mask-blur UV offset).
        companion_sites: usize,
    },
}

/// Retarget the compiled height-map world-UV constants of lot/bridge, grass-slice and grass-mask
/// blur vertex revisions onto the reserved `c255.x/.y` terrain bank.
///
/// Retail compiles the height-map lookup as `world.xy / 2048 + 0.5` into a temporary `mad`. On a
/// custom city the world-mapped `currentHeightMap` spans `city_meters`, so the retail lookup reads
/// the central `2 km` of the map with 4× magnification: lot/bridge ground height matching and
/// grass-slice heights follow a 4×-magnified terrain field, and the grass-mask blur's world UV
/// stretches the grass mask 4×. The rewrite points the temporary `mad`'s multiplier and `0.5`
/// operands at the host-uploaded `c255.x` (`1 / city_meters`) and `c255.y` (`0.5`) values, keeping
/// every instruction on **one** constant register and preserving program length. For the
/// grass-mask-blur family the companion `mul`'s `0.5` operand becomes the `1.0` component of the
/// same program-local `DEF`, so the output UV stays `world / city_meters + 0.5`.
///
/// # Errors
///
/// Fails closed on a malformed token stream, on more than one anchor, on a program that reads or
/// defines `c255` outside the anchor, and on a rewrite that would not be a legal `vs_3_0` stream.
pub(crate) fn rewrite_height_map_world_uvs(
    program: &[u8],
    city_meters: u32,
) -> Result<HeightMapUvRewrite, String> {
    if city_meters <= 2048 {
        return Ok(HeightMapUvRewrite::NotApplicable {
            reason: "profile-not-scaled",
        });
    }
    let layout = parse_vs30_program(program)?;
    if !contains(&program[4..layout.instruction_start], HEIGHT_MAP_MARKER) {
        return Ok(HeightMapUvRewrite::NotApplicable {
            reason: "no-height-map-marker",
        });
    }
    if height_map_uv_already_retargeted(&layout.instructions) {
        return Ok(HeightMapUvRewrite::AlreadyRetargeted);
    }
    let constants = scan_constants(program, &layout.instructions);
    let mut anchors = Vec::new();
    for (index, instruction) in layout.instructions.iter().enumerate() {
        if let Some(anchor) =
            height_map_uv_anchor(instruction, layout.instructions.get(index + 1), &constants)
        {
            anchors.push(anchor);
        }
    }
    let anchor = match anchors.as_slice() {
        [] => {
            return Ok(HeightMapUvRewrite::NotApplicable {
                reason: "no-height-map-anchor",
            });
        }
        [anchor] => *anchor,
        _ => {
            return Err(format!(
                "expected at most one height-map world-UV anchor, found {}",
                anchors.len()
            ));
        }
    };
    let spare_in_use = constants
        .reads
        .iter()
        .any(|(register, _)| *register == SPARE_UNIFORM_REGISTER)
        || constants
            .components
            .iter()
            .any(|component| component.register == SPARE_UNIFORM_REGISTER);
    if spare_in_use {
        return Err(format!(
            "vs_3_0 program uses the reserved height-map register c{} before the rewrite",
            SPARE_UNIFORM_REGISTER
        ));
    }
    let mut rewritten = program.to_vec();
    let shape = anchor.shape;
    let scale = retarget_const_component(
        shape.original_src1,
        SPARE_UNIFORM_REGISTER,
        SPARE_UNIFORM_SCALE_COMPONENT,
    );
    let half = retarget_const_component(
        shape.original_src2,
        SPARE_UNIFORM_REGISTER,
        SPARE_UNIFORM_HALF_COMPONENT,
    );
    rewritten[shape.src1..shape.src1 + 4].copy_from_slice(&scale.to_le_bytes());
    rewritten[shape.src2..shape.src2 + 4].copy_from_slice(&half.to_le_bytes());
    let mut companion_sites = 0usize;
    if let HeightMapUvFamily::GrassMaskBlur {
        one_component,
        mul_src1,
        mul_original_src1,
    } = anchor.family
    {
        let one =
            retarget_const_component(mul_original_src1, shape.constant_register, one_component);
        rewritten[mul_src1..mul_src1 + 4].copy_from_slice(&one.to_le_bytes());
        companion_sites += 1;
    }
    if let Some(reason) = vs30_legality_error(&rewritten) {
        return Err(format!(
            "height-map world-UV rewrite is not legal vs_3_0: {reason}"
        ));
    }
    verify_height_map_rewritten(&rewritten, anchor.family)?;
    Ok(HeightMapUvRewrite::Rewritten {
        program: rewritten,
        anchors: 1,
        companion_sites,
    })
}

/// Re-parse a rewritten height-map program and prove only the reserved operands changed.
fn verify_height_map_rewritten(program: &[u8], family: HeightMapUvFamily) -> Result<(), String> {
    if let Some(reason) = vs30_legality_error(program) {
        return Err(format!("rewritten program is not legal vs_3_0: {reason}"));
    }
    let layout = parse_vs30_program(program)?;
    let constants = scan_constants(program, &layout.instructions);
    let anchor_shapes: Vec<TempWorldMadShape> = layout
        .instructions
        .iter()
        .filter_map(temp_world_mad_shape)
        .filter(|shape| shape.constant_register == SPARE_UNIFORM_REGISTER)
        .collect();
    if anchor_shapes.len() != 1 {
        return Err(format!(
            "height-map rewrite expected one reserved anchor, found {}",
            anchor_shapes.len()
        ));
    }
    let anchor_shape = anchor_shapes[0];
    if anchor_shape.swizzle1 != [SPARE_UNIFORM_SCALE_COMPONENT; 4]
        || anchor_shape.swizzle2 != [SPARE_UNIFORM_HALF_COMPONENT; 4]
    {
        return Err(
            "height-map rewrite anchor does not read the reserved c255.x/c255.y pair".into(),
        );
    }
    let anchor_offset = anchor_shape.anchor;
    for instruction in &layout.instructions {
        if instruction.opcode() == DEF_OPCODE
            && instruction.parameters.len() == 5
            && register_number(instruction.parameters[0]) == SPARE_UNIFORM_REGISTER
        {
            return Err(
                "height-map rewrite defined the reserved register instead of reading the upload"
                    .into(),
            );
        }
        if instruction.opcode() != DEF_OPCODE
            && instruction.opcode() != DCL_OPCODE
            && reads_spare_uniform(instruction)
            && instruction.offset != anchor_offset
        {
            return Err(format!(
                "height-map rewrite wrote the reserved register into instruction 0x{:08X}",
                instruction.offset
            ));
        }
    }
    if matches!(family, HeightMapUvFamily::GrassMaskBlur { .. }) {
        let anchor_index = layout
            .instructions
            .iter()
            .position(|instruction| instruction.offset == anchor_offset)
            .ok_or("height-map rewrite lost its anchor instruction")?;
        let mul = layout
            .instructions
            .get(anchor_index + 1)
            .filter(|instruction| instruction.opcode() == MUL_OPCODE)
            .ok_or("height-map rewrite lost its grass-mask-blur mul")?;
        let src1 = mul
            .parameters
            .get(2)
            .copied()
            .ok_or("malformed mul operand")?;
        if register_type(src1) != CONSTANT_REGISTER_TYPE
            || constants.value(register_number(src1), source_swizzle(src1)[0]) != Some(ONE_BITS)
        {
            return Err(
                "grass-mask-blur rewrite lost the 1.0 multiplier of its companion mul".into(),
            );
        }
    }
    Ok(())
}

/// `vs_3_0` output-register write mask for a two-component `.xy` write (`dst` bits `16..=19`).
const WRITE_MASK_XY: u32 = 0x3;

/// `vs_3_0` output-register write mask for a four-component `.xyzw` write (`dst` bits `16..=19`).
///
/// The compiled retail `terrainRegionDefaultOutputVS` grass-billboard revisions write the whole
/// `float4` TEXCOORD (`texcoord2.xyzw`) with `mad oT#.xyzw, rWorld.xyxy, 1/2048, 0.5`, while the
/// terrain control-map family writes only `.zw`. The write mask therefore separates them.
const WRITE_MASK_XYZW: u32 = 0xF;

/// D3D9 parameter-token register type of a `vs_3_0` temporary (`r0`..`r11`).
const TEMP_REGISTER_TYPE: u32 = 0;

/// D3D9 parameter-token register type of a `vs_3_0` input declaration register (`v0`..`v15`).
const INPUT_REGISTER_TYPE: u32 = 1;

/// Highest `vs_3_0` temporary register (`r11`).
const MAX_VS30_TEMP_REGISTER: u16 = 11;

/// Highest `vs_3_0` input register (`v15`).
const MAX_VS30_INPUT_REGISTER: u16 = 15;

/// One grass-billboard texcoord `mad` inside a compiled (usually comment-less) revision.
///
/// The retail anchor is `mad oT#.xy{,zw}, rWorld.xyxy, cInv.<c>, cHalf.<c+1>`: the destination is a
/// `vs_3_0` output register written with the `.xy` mask (compiled lot/ground revisions) or the
/// `.xyzw` mask (compiled grass-billboard revisions), the first source is the billboard
/// world-position temp (an `x,y` pair), and both constant sources read **one** register — the
/// program's `1 / 2048` `DEF` and its `0.5` partner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BillboardMad {
    /// Offset of the `mad` instruction token.
    pub(crate) anchor: usize,
    /// Offset of the constant-multiplier (`src1`) token.
    pub(crate) src1: usize,
    /// Original `src1` token; its modifier and reserved bits are preserved on retarget.
    pub(crate) original_src1: u32,
    /// Offset of the `0.5` offset (`src2`) token.
    pub(crate) src2: usize,
    /// Original `src2` token; its modifier and reserved bits are preserved on retarget.
    pub(crate) original_src2: u32,
    /// The single constant register both sources read.
    pub(crate) constant_register: u16,
    /// Component the multiplier source reads.
    pub(crate) multiplier_component: u8,
    /// Component the `0.5` source reads.
    pub(crate) half_component: u8,
    /// Value of the constant component `src1` reads, when the program defines it.
    pub(crate) multiplier_value: Option<u32>,
    /// Destination write mask (bits `16..=19` of the destination token).
    pub(crate) write_mask: u32,
    /// Spare `(register, component, byte offset)` for `1 / city_meters`, when one exists.
    pub(crate) spare: Option<(u16, u8, usize)>,
}

impl ConstantInventory {
    /// Every constant register that defines `bits` in at least one component.
    fn registers_with_value(&self, bits: u32) -> BTreeSet<u16> {
        self.components
            .iter()
            .filter(|component| component.bits == bits)
            .map(|component| component.register)
            .collect()
    }
}

/// Operand roles of one candidate grass-billboard `mad`, before any constant-value check.
///
/// This is the shape both the anchored matcher and the uniform-multiplier diagnostic share: an
/// output register written with the `.xy` or `.xyzw` mask, a world-position pair source and two
/// constant sources naming the **same** register. Whether the referenced constant components carry
/// a program-local `DEF` value is decided by the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BillboardMadShape {
    /// Offset of the `mad` instruction token.
    anchor: usize,
    /// Offset of the constant-multiplier (`src1`) token.
    src1: usize,
    /// Offset of the `0.5` offset (`src2`) token.
    src2: usize,
    /// Original `src1` token; its modifier and reserved bits are preserved on retarget.
    original_src1: u32,
    /// Original `src2` token; its modifier and reserved bits are preserved on retarget.
    original_src2: u32,
    /// The single constant register both sources read.
    constant_register: u16,
    /// Component of [`Self::constant_register`] the multiplier source reads.
    multiplier_component: u8,
    /// Component of [`Self::constant_register`] the `0.5` source reads.
    half_component: u8,
    /// Destination write mask (bits `16..=19` of the destination token).
    write_mask: u32,
}

/// Test one instruction for the grass-billboard `mad` operand shape.
///
/// Accepted shapes (the analysis leaves the TEXCOORD index and the multiplicand register open):
///
/// - destination: **any** output register (`oT0`..`oT15`, so `oT2` is accepted, not only the
///   terrain `oT1`) written with the `.xy` or `.xyzw` mask: the compiled ground/lot family writes
///   `.xy` and the compiled grass-billboard family writes all four components;
/// - first source: a `vs_3_0` world-position pair, either a temporary `r0`..`r11` (the common
///   post-transform form) or an input `v0`..`v15` (`dcl_position`), whose first two swizzle
///   components are the distinct `x`/`y` pair (`xyxy`, `yxxx`, `xyyy`, `yxyx`, …);
/// - second and third sources: two components of the **same** constant register (`cN.x`/`cN.y`,
///   `cN.a`/`cN.b`, `cN.z`/`cN.w`, …), each read with one replicated component.
fn billboard_mad_shape(instruction: &Instruction) -> Option<BillboardMadShape> {
    if instruction.opcode() != MAD_OPCODE || instruction.operand_words() != 4 {
        return None;
    }
    let [dst, src0, src1, src2] = match instruction.parameters.as_slice() {
        [dst, src0, src1, src2] => [*dst, *src0, *src1, *src2],
        _ => return None,
    };
    let write_mask = (dst >> 16) & 0xF;
    if register_type(dst) != OUTPUT_REGISTER_TYPE
        || (write_mask != WRITE_MASK_XY && write_mask != WRITE_MASK_XYZW)
    {
        return None;
    }
    let world = source_swizzle(src0);
    if world[0] == world[1] || world[0] > 1 || world[1] > 1 {
        return None;
    }
    let world_register_ok = match register_type(src0) {
        TEMP_REGISTER_TYPE => register_number(src0) <= MAX_VS30_TEMP_REGISTER,
        INPUT_REGISTER_TYPE => register_number(src0) <= MAX_VS30_INPUT_REGISTER,
        _ => false,
    };
    if !world_register_ok {
        return None;
    }
    if register_type(src1) != CONSTANT_REGISTER_TYPE
        || register_type(src2) != CONSTANT_REGISTER_TYPE
    {
        return None;
    }
    let inv_swizzle = source_swizzle(src1);
    let half_swizzle = source_swizzle(src2);
    if inv_swizzle[0] != inv_swizzle[1] || half_swizzle[0] != half_swizzle[1] {
        return None;
    }
    let register = register_number(src1);
    if register_number(src2) != register {
        return None;
    }
    Some(BillboardMadShape {
        anchor: instruction.offset,
        src1: instruction.offset + 12,
        src2: instruction.offset + 16,
        original_src1: src1,
        original_src2: src2,
        constant_register: register,
        multiplier_component: inv_swizzle[0],
        half_component: half_swizzle[0],
        write_mask,
    })
}

/// Locate every grass-billboard texcoord `mad` in one instruction stream.
///
/// The shape is strict so a page-local UV or a different output write never matches: an output
/// register destination with the `.xy` or `.xyzw` write mask ([`billboard_mad_shape`] documents the
/// accepted register/swizzle space), and two constant sources that name the **same** register with
/// the `1 / 2048` multiplier component paired against the `0.5` offset component.
pub(crate) fn billboard_uv_mads(data: &[u8], instructions: &[Instruction]) -> Vec<BillboardMad> {
    let constants = scan_constants(data, instructions);
    let mut mads = Vec::new();
    for shape in instructions.iter().filter_map(billboard_mad_shape) {
        if constants.value(shape.constant_register, shape.half_component) != Some(HALF_BITS) {
            continue;
        }
        mads.push(BillboardMad {
            anchor: shape.anchor,
            src1: shape.src1,
            original_src1: shape.original_src1,
            src2: shape.src2,
            original_src2: shape.original_src2,
            constant_register: shape.constant_register,
            multiplier_component: shape.multiplier_component,
            half_component: shape.half_component,
            multiplier_value: constants.value(shape.constant_register, shape.multiplier_component),
            write_mask: shape.write_mask,
            spare: constants.spare_in_register(shape.constant_register),
        });
    }
    mads
}

/// Whether the program carries the grass-billboard operand shape with a **uniform** multiplier.
///
/// The compiler folds `pos / 1024 * 0.5 + 0.5` into a program-local `DEF` when the scale is a
/// literal, but a source that loads the multiplier from a shader constant leaves it as a uniform
/// the CPU uploads later. Such a stream has the anchor shape but no `DEF` value for the multiplier
/// component, so no byte-level rewrite can retarget it: the compile seam forwards the retail buffer
/// and reports this concrete case instead of guessing which constant the upload would target.
///
/// # Errors
///
/// A stream that is not a framed `vs_3_0` program (the caller's forward decision then uses the
/// rewrite's own `malformed` reason).
pub(crate) fn billboard_multiplier_is_uniform(program: &[u8]) -> Result<bool, String> {
    let layout = parse_vs30_program(program)?;
    let constants = scan_constants(program, &layout.instructions);
    Ok(layout
        .instructions
        .iter()
        .filter_map(billboard_mad_shape)
        .any(|shape| {
            constants
                .value(shape.constant_register, shape.multiplier_component)
                .is_none()
        }))
}

/// Outcome of applying the grass-billboard UV rewrite to one declared program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BillboardRewrite {
    /// Not a comment-less grass-billboard program (or a state this pass does not own); the retail
    /// bytecode is forwarded unchanged and `reason` names the decision for the probe log.
    NotApplicable {
        /// Stable reason label for `REGION_VS30 billboard forwarded-retail reason=…`.
        reason: &'static str,
    },
    /// The multiplier already reads `1 / city_meters` (an earlier seam pass retargeted it), so the
    /// program is left byte-identical.
    AlreadyRetargeted,
    /// A new program buffer whose only difference is the retargeted multiplier (plus the inserted
    /// `def` when no spare component existed).
    Rewritten {
        /// Rewritten program bytes, still framed from the version token through `END`.
        program: Vec<u8>,
        /// How the multiplier was retargeted.
        mechanism: RewriteMechanism,
        /// Offset of the retail `mad` anchor that was retargeted.
        anchor_offset: usize,
    },
}

/// Re-parse a rewritten billboard program and prove its anchor now reads the reserved register.
///
/// The retargeted shape is `mad oT#.xy, <world>.xyxy, c255.zzzz, c255.wwww`: the reserved
/// register's billboard components, never a program-local `def`. A surviving retail anchor or an
/// illegal stream fails closed.
fn verify_billboard_rewritten(program: &[u8]) -> Result<(), String> {
    if let Some(reason) = vs30_legality_error(program) {
        return Err(format!("rewritten program is not legal vs_3_0: {reason}"));
    }
    let layout = parse_vs30_program(program)?;
    if !billboard_anchor_reads_spare(&layout.instructions) {
        return Err("rewritten program lost its grass-billboard spare-uniform anchor".into());
    }
    if layout
        .instructions
        .iter()
        .filter_map(billboard_mad_shape)
        .any(|shape| shape.constant_register != SPARE_UNIFORM_REGISTER)
    {
        return Err("rewritten program kept a retail grass-billboard anchor".into());
    }
    Ok(())
}

/// Whether any instruction has the grass-billboard anchor shape reading the reserved register's
/// billboard components (`c255.z` scale, `c255.w` `0.5`).
///
/// This is the idempotency predicate of the runtime-authored pass: the retargeted anchor no longer
/// has a program-local `DEF` value, so the value-based match in [`billboard_uv_mads`] cannot see it.
fn billboard_anchor_reads_spare(instructions: &[Instruction]) -> bool {
    instructions
        .iter()
        .filter_map(billboard_mad_shape)
        .any(|shape| {
            shape.constant_register == SPARE_UNIFORM_REGISTER
                && shape.multiplier_component == SPARE_UNIFORM_BILLBOARD_SCALE_COMPONENT
                && shape.half_component == SPARE_UNIFORM_BILLBOARD_HALF_COMPONENT
        })
}

/// Rewrite the grass-billboard texcoord multiplier of one declared `vs_3_0` program.
///
/// The compiled grass billboard is created at runtime from a shader cache the text RenderScript
/// lane never sees and its token stream carries **no `DBUG` chain**, so it is framed straight from
/// the version token by [`parse_vs30_program`] (which already falls back to byte 4 when no comment
/// block is present). The program is identified by content instead of a marker:
///
/// - exactly one `DEF` register defines the retail `1 / 2048` multiplier;
/// - exactly one instruction is the `mad oT#.xy, <world>.x/y, cInv.<c>, cHalf.<c+1>` anchor
///   ([`billboard_uv_mads`]) whose multiplier component is that `1 / 2048` value and whose `0.5`
///   partner lives in the same constant register.
///
/// The retarget mirrors the terrain control-map rule, keeping the instruction reading **one**
/// constant register: both constant operands move to the host-uploaded spare register
/// [`SPARE_UNIFORM_REGISTER`] — the multiplier to
/// [`SPARE_UNIFORM_BILLBOARD_SCALE_COMPONENT`] (`c255.z`) and the `0.5` offset to
/// [`SPARE_UNIFORM_BILLBOARD_HALF_COMPONENT`] (`c255.w`). The rewrite is length-preserving, inserts
/// no `def` and leaves the program's retail `1 / 2048` `DEF` untouched, so every other reader keeps
/// its retail value and this one program follows the per-city upload at draw time instead of being
/// frozen at its compile-time value.
///
/// A program whose `heightMapUV` comment marker is present is [`BillboardRewrite::NotApplicable`]:
/// that revision belongs to [`rewrite_terrain_control_map_uv`] and must never be touched here.
///
/// # Errors
///
/// Fails closed on a malformed token stream, on more than one matching billboard anchor, on a
/// program that already reads or defines the reserved register outside the anchor, and on a rewrite
/// that would not be a legal `vs_3_0` stream.
pub(crate) fn rewrite_grass_billboard_uv(
    program: &[u8],
    city_meters: u32,
) -> Result<BillboardRewrite, String> {
    if city_meters <= 2048 {
        return Ok(BillboardRewrite::NotApplicable {
            reason: "profile-not-scaled",
        });
    }
    let layout = parse_vs30_program(program)?;
    if contains(&program[4..layout.instruction_start], HEIGHT_MAP_UV_MARKER) {
        return Ok(BillboardRewrite::NotApplicable {
            reason: "terrain-marker",
        });
    }
    let constants = scan_constants(program, &layout.instructions);
    let anchors = billboard_uv_mads(program, &layout.instructions);
    let inv_city = (1.0_f32 / city_meters as f32).to_bits();
    if billboard_anchor_reads_spare(&layout.instructions) {
        return Ok(BillboardRewrite::AlreadyRetargeted);
    }
    if anchors
        .iter()
        .any(|anchor| anchor.multiplier_value == Some(inv_city))
    {
        return Ok(BillboardRewrite::AlreadyRetargeted);
    }
    let inv_registers = constants.registers_with_value(INV_2048_BITS);
    let mut retail = anchors
        .iter()
        .filter(|anchor| anchor.multiplier_value == Some(INV_2048_BITS));
    let Some(mad) = retail.next().copied() else {
        return Ok(BillboardRewrite::NotApplicable {
            reason: if inv_registers.is_empty() {
                "no-1/2048-def"
            } else {
                "no-billboard-anchor"
            },
        });
    };
    if retail.next().is_some() {
        return Err(format!(
            "expected at most one grass-billboard texcoord.xy anchor, found {}",
            anchors
                .iter()
                .filter(|anchor| anchor.multiplier_value == Some(INV_2048_BITS))
                .count()
        ));
    }
    if inv_registers.len() != 1 {
        // A program that defines `1 / 2048` in more than one constant register has no single
        // retail DEF to reason about; forward it instead of guessing which one the anchor means.
        return Ok(BillboardRewrite::NotApplicable {
            reason: "multiple-1/2048-defs",
        });
    }

    // A retail program that already reads or defines the reserved register for anything else would
    // be corrupted by the host upload, so the rewrite is refused instead of taking the register over.
    for instruction in &layout.instructions {
        if instruction.offset == mad.anchor {
            continue;
        }
        if instruction.opcode() == DEF_OPCODE
            && instruction.parameters.len() == 5
            && register_number(instruction.parameters[0]) == SPARE_UNIFORM_REGISTER
        {
            return Err(format!(
                "vs_3_0 program at 0x{:08X} defines the reserved spare register c{}",
                instruction.offset, SPARE_UNIFORM_REGISTER
            ));
        }
        if instruction.opcode() != DEF_OPCODE
            && instruction.opcode() != DCL_OPCODE
            && reads_spare_uniform(instruction)
        {
            return Err(format!(
                "vs_3_0 program at 0x{:08X} already reads the reserved spare register c{}",
                instruction.offset, SPARE_UNIFORM_REGISTER
            ));
        }
    }
    let mut rewritten = program.to_vec();
    rewritten[mad.src1..mad.src1 + 4].copy_from_slice(
        &retarget_token(
            mad.original_src1,
            SPARE_UNIFORM_REGISTER,
            SPARE_UNIFORM_BILLBOARD_SCALE_COMPONENT,
        )
        .to_le_bytes(),
    );
    rewritten[mad.src2..mad.src2 + 4].copy_from_slice(
        &retarget_token(
            mad.original_src2,
            SPARE_UNIFORM_REGISTER,
            SPARE_UNIFORM_BILLBOARD_HALF_COMPONENT,
        )
        .to_le_bytes(),
    );
    verify_billboard_rewritten(&rewritten)?;
    Ok(BillboardRewrite::Rewritten {
        program: rewritten,
        mechanism: RewriteMechanism::SpareUniform {
            register: SPARE_UNIFORM_REGISTER,
            multiplier_component: SPARE_UNIFORM_BILLBOARD_SCALE_COMPONENT,
            half_component: SPARE_UNIFORM_BILLBOARD_HALF_COMPONENT,
        },
        anchor_offset: mad.anchor,
    })
}

/// Locate every compiled ground/lot world→UV `mad` in one declared `vs_3_0` program.
///
/// The compiled ground/lot vertex programs write a `topDownUV` TEXCOORD for the ground decal and
/// lot/overlay pixel programs. Their retail anchor is
/// `mad oT#.xy, <world>.xyxy, cInv.<c>, cHalf.<c+1>` — the same operand shape as the runtime grass
/// billboard ([`billboard_uv_mads`]) but with the retail `1 / 2048` multiplier instead of the
/// `1 / 2048` billboard literal folded from `1 / 1024 * 0.5`; both compile to the same bits, so the
/// multiplier value alone cannot separate them. The family is selected by the caller: the compiled
/// pixel-cache lane only ever passes declared `vs_3_0` programs of the pinned `0x40212004` payload
/// and pins the `9`-anchor count, while the runtime billboard lane keys on the D3DX-authored
/// program's marker-less content.
///
/// The result is the retail-only anchor list: a program whose anchor already reads
/// [`SPARE_GROUND_UNIFORM_REGISTER`] is reported by [`ground_uv_anchors`] instead, so a second
/// mount never retargets the same program twice.
pub(crate) fn ground_uv_mads(data: &[u8], instructions: &[Instruction]) -> Vec<BillboardMad> {
    billboard_uv_mads(data, instructions)
        .into_iter()
        .filter(|mad| {
            mad.write_mask == WRITE_MASK_XY && mad.multiplier_value == Some(INV_2048_BITS)
        })
        .collect()
}

/// Offsets of the anchored `src1` tokens that already read the reserved ground register.
///
/// The patched shape is `mad oT#.xy, <world>.xyxy, c254.xxxx, c254.yyyy`; this is the idempotency
/// predicate of the compiled ground-decal pass.
pub(crate) fn ground_uv_anchors(instructions: &[Instruction]) -> Vec<usize> {
    instructions
        .iter()
        .filter_map(billboard_mad_shape)
        .filter(|shape| {
            shape.write_mask == WRITE_MASK_XY
                && shape.constant_register == SPARE_GROUND_UNIFORM_REGISTER
                && shape.multiplier_component == SPARE_GROUND_SCALE_COMPONENT
                && shape.half_component == SPARE_GROUND_HALF_COMPONENT
        })
        .map(|shape| shape.src1)
        .collect()
}

/// `true` when this program's ground/lot world→UV anchor already reads the reserved register.
///
/// # Errors
///
/// Fails closed when the program is not a framed, legal `vs_3_0` stream.
pub(crate) fn ground_uv_retargeted(program: &[u8]) -> Result<bool, String> {
    let layout = parse_vs30_program(program)?;
    Ok(!ground_uv_anchors(&layout.instructions).is_empty())
}

/// Retarget one compiled ground/lot world→UV `mad` at the reserved ground register.
///
/// The program is the retail lot/bridge ground vertex revision: it carries exactly one
/// `mad oT#.xy, <world>.xyxy, cInv, cHalf` with the retail `1 / 2048` multiplier and its `0.5`
/// partner in the **same** constant register. The rewrite points both constant operands at
/// [`SPARE_GROUND_UNIFORM_REGISTER`] (`c254.x` scale, `c254.y` bias), so the instruction still reads
/// one constant register (a `vs_3_0` instruction may read at most one; D3D9
/// `D3DERR_INVALIDCALL`, D3DX `X5752`) and the program length is unchanged. The retail `1 / 2048`
/// `DEF` is never rewritten, so any other reader keeps its retail value.
///
/// # Errors
///
/// Fails closed on a malformed token stream, on more than one anchored multiplier, on a program
/// that defines or reads the reserved ground register outside the anchor, and on a rewrite that
/// would not be a legal `vs_3_0` stream. A program whose anchor already reads the reserved register
/// is [`SpareUniformPatch::AlreadyPatched`]; a program without the anchored shape is
/// [`SpareUniformPatch::NotApplicable`] so the caller can enforce its own count.
pub(crate) fn patch_ground_uv_to_spare_uniform(
    program: &mut [u8],
) -> Result<SpareUniformPatch, String> {
    let layout = parse_vs30_program(program)?;
    let anchors = ground_uv_mads(program, &layout.instructions);
    let existing = ground_uv_anchors(&layout.instructions);
    if !existing.is_empty() {
        if existing.len() == 1 && anchors.is_empty() {
            return Ok(SpareUniformPatch::AlreadyPatched);
        }
        return Err(format!(
            "expected at most one reserved ground-decal multiplier, found {} reserved and {} retail",
            existing.len(),
            anchors.len()
        ));
    }
    let mad = match anchors.as_slice() {
        [] => return Ok(SpareUniformPatch::NotApplicable),
        [mad] => *mad,
        _ => {
            return Err(format!(
                "expected at most one ground-decal world-to-UV multiplier, found {}",
                anchors.len()
            ));
        }
    };
    // A retail program that already uses the reserved register for anything else would be
    // corrupted by the host upload, so the patch is refused instead of taking the register over.
    for instruction in &layout.instructions {
        if instruction.opcode() == DEF_OPCODE
            && instruction.parameters.len() == 5
            && register_number(instruction.parameters[0]) == SPARE_GROUND_UNIFORM_REGISTER
        {
            return Err(format!(
                "vs_3_0 program at 0x{:08X} defines the reserved ground register c{}",
                instruction.offset, SPARE_GROUND_UNIFORM_REGISTER
            ));
        }
        if instruction.opcode() != DEF_OPCODE
            && instruction.opcode() != DCL_OPCODE
            && instruction.offset != mad.anchor
            && instruction.parameters.iter().skip(1).any(|parameter| {
                register_type(*parameter) == CONSTANT_REGISTER_TYPE
                    && register_number(*parameter) == SPARE_GROUND_UNIFORM_REGISTER
            })
        {
            return Err(format!(
                "vs_3_0 program at 0x{:08X} already reads the reserved ground register c{}",
                instruction.offset, SPARE_GROUND_UNIFORM_REGISTER
            ));
        }
    }
    let anchor_offset = mad.anchor;
    program[mad.src1..mad.src1 + 4].copy_from_slice(
        &retarget_token(
            mad.original_src1,
            SPARE_GROUND_UNIFORM_REGISTER,
            SPARE_GROUND_SCALE_COMPONENT,
        )
        .to_le_bytes(),
    );
    program[mad.src2..mad.src2 + 4].copy_from_slice(
        &retarget_token(
            mad.original_src2,
            SPARE_GROUND_UNIFORM_REGISTER,
            SPARE_GROUND_HALF_COMPONENT,
        )
        .to_le_bytes(),
    );
    if let Some(reason) = vs30_legality_error(program) {
        return Err(format!(
            "ground-decal retarget is not legal vs_3_0: {reason}"
        ));
    }
    let patched = parse_vs30_program(program)?;
    if ground_uv_anchors(&patched.instructions).len() != 1 {
        return Err("ground-decal retarget lost its anchored multiplier".into());
    }
    for instruction in &patched.instructions {
        if instruction.offset != anchor_offset
            && instruction.opcode() != DEF_OPCODE
            && instruction.opcode() != DCL_OPCODE
            && instruction.parameters.iter().skip(1).any(|parameter| {
                register_type(*parameter) == CONSTANT_REGISTER_TYPE
                    && register_number(*parameter) == SPARE_GROUND_UNIFORM_REGISTER
            })
        {
            return Err(format!(
                "ground-decal retarget wrote the reserved register into instruction 0x{:08X}",
                instruction.offset
            ));
        }
    }
    Ok(SpareUniformPatch::Patched)
}
