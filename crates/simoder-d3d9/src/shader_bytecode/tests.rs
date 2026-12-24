//! Pure unit tests for the shared `vs_3_0` terrain control-map rewrite.
//!
//! Every buffer is synthetic D3D9 bytecode assembled here: a `vs_3_0` version token, a `DBUG`
//! comment chain, `DEF` constants, the anchored world-position `mad`, page-local UV instructions and
//! the `0x0000FFFF` end token. No game asset is read. The tests pin the spare-component retarget,
//! the inserted-`def` path the revisions without an in-register spare need, the untouched shared
//! `1 / 2048` `DEF`, the one-constant-register rule that `CreateVertexShader` enforces, the
//! idempotent no-op on an already retargeted program, the gate-off forward, and the fail-closed
//! malformed/ambiguous inputs.

use super::retarget_vs30_for_chunk_renderer;
use super::vs30::{
    BillboardRewrite, ControlMapMad, HeightMapUvRewrite, INV_2048_BITS,
    MAX_APPENDED_CONSTANT_REGISTER, RewriteMechanism, SPARE_GROUND_HALF_COMPONENT,
    SPARE_GROUND_SCALE_COMPONENT, SPARE_GROUND_UNIFORM_REGISTER,
    SPARE_UNIFORM_BILLBOARD_HALF_COMPONENT, SPARE_UNIFORM_BILLBOARD_SCALE_COMPONENT,
    SPARE_UNIFORM_HALF_COMPONENT, SPARE_UNIFORM_REGISTER, SPARE_UNIFORM_SCALE_COMPONENT,
    SpareUniformPatch, TerrainControlMapRewrite, VS_3_0_VERSION_TOKEN, billboard_uv_mads,
    comment_chain_end, control_map_mads, ground_uv_anchors, ground_uv_mads, ground_uv_retargeted,
    instructions_from, parse_vs30_program, patch_control_map_to_spare_uniform,
    patch_ground_uv_to_spare_uniform, rewrite_grass_billboard_uv, rewrite_height_map_world_uvs,
    rewrite_terrain_control_map_uv, spare_uniform_retargeted, vs30_legality_error,
};

/// `1 / 8192`, the value an `8 km` rewrite emits.
const INV_8192_BITS: u32 = 0x3900_0000;

/// The `0.5` offset the anchored `mad` adds to the world-space control-map UV.
const HALF_BITS: u32 = 0x3F00_0000;

/// `DBUG` payload marking one terrain revision (DWORD aligned).
const HEIGHT_MAP_MARKER: &[u8] = b"heightMapUV\0";

const MAD: u32 = 0x0400_0004;
const ADD: u32 = 0x0300_0002;
const DEF: u32 = 0x0500_0051;
const DCL: u32 = 0x0200_001F;
const END: u32 = 0x0000_FFFF;

fn swizzle_bits(swizzle: [u32; 4]) -> u32 {
    swizzle
        .iter()
        .enumerate()
        .fold(0, |bits, (component, value)| {
            bits | (value << (2 * component))
        })
}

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

fn def(register: u32, values: [u32; 4]) -> Vec<u32> {
    let mut words = vec![DEF, 0xA00F_0000 | register];
    words.extend(values);
    words
}

fn shared_uv_def() -> Vec<u32> {
    def(
        2,
        [
            INV_2048_BITS,
            HALF_BITS,
            (-1.0_f32 / 2048.0).to_bits(),
            0.0_f32.to_bits(),
        ],
    )
}

fn height_def() -> Vec<u32> {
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

/// Page-local `gridUV = localFlatPos * 1 / 2048 + 0.5` (`mad r0.xy, ...``), which must stay retail.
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
///
/// Both constant sources read the same register, which is what `vs_3_0` requires.
fn control_map_instruction(inv_register: u32, half_component: u32) -> Vec<u32> {
    vec![
        MAD,
        output_dest(1, 0xC),
        temp_src(1, [0, 1, 0, 1]),
        const_src(inv_register, [0, 0, 0, 0]),
        const_src(inv_register, [half_component; 4]),
    ]
}

fn push_comment_block(bytes: &mut Vec<u8>, fourcc: &[u8; 4], payload: &[u8]) {
    let total = 8 + payload.len();
    assert_eq!(total % 4, 0, "comment payload must stay DWORD aligned");
    let token = ((((total / 4) - 1) as u32) << 16) | 0xFFFE;
    bytes.extend_from_slice(&token.to_le_bytes());
    bytes.extend_from_slice(fourcc);
    bytes.extend_from_slice(payload);
}

/// One declared `vs_3_0` program from a comment marker and instruction words.
fn program(marker: &[u8], instructions: &[u32]) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&VS_3_0_VERSION_TOKEN.to_le_bytes());
    push_comment_block(&mut bytes, b"DBUG", marker);
    for word in instructions {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    bytes
}

fn read_u32(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().expect("four bytes"))
}

/// Number of retail `1 / 2048` immediates in one buffer.
fn inv_count(bytes: &[u8]) -> usize {
    bytes
        .windows(4)
        .filter(|window| *window == INV_2048_BITS.to_le_bytes())
        .count()
}

/// A revision that keeps a spare component **inside the anchored `mad`'s own constant register**.
///
/// `c2` holds the shared `1 / 2048`, `0.5`, `-1 / 2048`; the anchored `mad` reads `c2.x`/`c2.y` and a
/// page-local instruction reads `c2.x`/`c2.y`, so `c2.w` is the in-register spare. `c7` is a second
/// program-local `DEF` that no instruction reads: a spare there must never be elected.
fn retargetable_program() -> Vec<u8> {
    let mut instructions = shared_uv_def();
    instructions.extend(height_def());
    instructions.extend(page_local_uv_instruction(2));
    // Reads `c2.z`, leaving the `.w` component of the anchored register spare.
    instructions.extend(vec![
        ADD,
        temp_dest(2, 0x1),
        temp_src(1, [0, 0, 0, 0]),
        const_src(2, [2, 2, 2, 2]),
    ]);
    instructions.extend(control_map_instruction(2, 1));
    instructions.push(END);
    program(HEIGHT_MAP_MARKER, &instructions)
}

/// A revision that reads every component of its only `DEF`, so it needs an inserted `def`.
fn no_spare_program() -> Vec<u8> {
    let mut instructions = def(
        1,
        [
            INV_2048_BITS,
            HALF_BITS,
            1.0_f32.to_bits(),
            0.0_f32.to_bits(),
        ],
    );
    instructions.extend(page_local_uv_instruction(1));
    instructions.extend(vec![
        ADD,
        temp_dest(2, 0x1),
        temp_src(1, [0, 0, 0, 0]),
        const_src(1, [2, 2, 2, 2]),
    ]);
    instructions.extend(vec![
        ADD,
        temp_dest(3, 0x2),
        temp_src(1, [1, 1, 1, 1]),
        const_src(1, [3, 3, 3, 3]),
    ]);
    instructions.extend(control_map_instruction(1, 1));
    instructions.push(END);
    program(HEIGHT_MAP_MARKER, &instructions)
}

/// A revision whose only spare component lives in a *different* register than the anchored `mad`
/// reads. `vs_3_0` allows one constant register per instruction, so the rewrite must grow instead.
fn cross_register_spare_program() -> Vec<u8> {
    let mut instructions = def(
        1,
        [
            INV_2048_BITS,
            HALF_BITS,
            1.0_f32.to_bits(),
            0.0_f32.to_bits(),
        ],
    );
    // No instruction reads this `DEF`: its components are spare, but in register `c7`.
    instructions.extend(height_def());
    instructions.extend(page_local_uv_instruction(1));
    instructions.extend(vec![
        ADD,
        temp_dest(2, 0x1),
        temp_src(1, [0, 0, 0, 0]),
        const_src(1, [2, 2, 2, 2]),
    ]);
    instructions.extend(vec![
        ADD,
        temp_dest(3, 0x2),
        temp_src(1, [1, 1, 1, 1]),
        const_src(1, [3, 3, 3, 3]),
    ]);
    instructions.extend(control_map_instruction(1, 1));
    instructions.push(END);
    program(HEIGHT_MAP_MARKER, &instructions)
}

fn control_mad(program: &[u8]) -> ControlMapMad {
    let layout = parse_vs30_program(program).expect("framed program");
    let mads = control_map_mads(program, &layout.instructions).expect("mads");
    assert_eq!(mads.len(), 1, "one control-map multiplier");
    mads[0]
}

fn assert_legal(program: &[u8]) {
    assert_eq!(vs30_legality_error(program), None);
}

fn assert_same_except(original: &[u8], rewritten: &[u8], allowed: &[(usize, usize)]) {
    assert_eq!(original.len(), rewritten.len(), "length-preserving rewrite");
    for (index, (before, after)) in original.iter().zip(rewritten).enumerate() {
        if allowed
            .iter()
            .any(|&(start, len)| index >= start && index < start + len)
        {
            continue;
        }
        assert_eq!(before, after, "unexpected change at byte {index}");
    }
}

#[test]
fn spare_component_retarget_rewrites_only_the_world_position_multiplier() {
    let original = retargetable_program();
    assert_legal(&original);
    let mad = control_mad(&original);
    let layout = parse_vs30_program(&original).expect("framed program");
    // Layout: `def c2` first (its `.w` is the spare), then `def c7`.
    let shared_constant = layout.instruction_start + 8;
    let spare = layout.instruction_start + 8 + 3 * 4;
    assert_eq!(read_u32(&original, shared_constant), INV_2048_BITS);
    assert_eq!(read_u32(&original, spare), 0.0f32.to_bits());

    let TerrainControlMapRewrite::Rewritten {
        program: rewritten,
        mechanism,
    } = rewrite_terrain_control_map_uv(&original, 8192).expect("rewrite")
    else {
        panic!("retail terrain revision must be rewritten");
    };
    assert_eq!(
        mechanism,
        RewriteMechanism::SpareComponent {
            register: 2,
            component: 3
        }
    );
    assert_same_except(&original, &rewritten, &[(mad.src1, 4), (spare, 4)]);
    assert_eq!(
        read_u32(&original, mad.src1),
        0x2000_0002,
        "retail multiplier"
    );
    assert_eq!(
        read_u32(&rewritten, mad.src1),
        0x20FF_0002,
        "retargeted multiplier reads c2.wwww (same constant register)"
    );
    assert_eq!(read_u32(&rewritten, spare), INV_8192_BITS);
    assert_eq!(
        read_u32(&rewritten, shared_constant),
        INV_2048_BITS,
        "the shared page-local DEF component stays retail"
    );
    // A page-local instruction still reads the shared `c2.xxxx`: no additional `DEF` word changed.
    assert_eq!(
        rewritten
            .windows(4)
            .filter(|window| *window == INV_2048_BITS.to_le_bytes())
            .count(),
        original
            .windows(4)
            .filter(|window| *window == INV_2048_BITS.to_le_bytes())
            .count()
    );
    // The retargeted instruction still reads exactly one constant register.
    assert_legal(&rewritten);

    // A second application is the documented idempotent no-op.
    assert_eq!(
        rewrite_terrain_control_map_uv(&rewritten, 8192).expect("idempotent"),
        TerrainControlMapRewrite::AlreadyRetargeted
    );
}

#[test]
fn no_spare_revision_gets_an_inserted_constant_pair_and_grows_by_one_def() {
    let original = no_spare_program();
    assert_legal(&original);
    let mad = control_mad(&original);
    let layout = parse_vs30_program(&original).expect("framed program");
    let first_instruction = layout.instruction_start;
    let shared_constant = original
        .windows(4)
        .position(|window| window == INV_2048_BITS.to_le_bytes())
        .expect("shared 1/2048 DEF component");
    assert_eq!(
        shared_constant,
        first_instruction + 8,
        "first DEF component"
    );

    let TerrainControlMapRewrite::Rewritten {
        program: rewritten,
        mechanism,
    } = rewrite_terrain_control_map_uv(&original, 8192).expect("rewrite")
    else {
        panic!("the no-spare revision must be completed with an inserted def");
    };
    assert_eq!(
        mechanism,
        RewriteMechanism::InsertedDef {
            register: MAX_APPENDED_CONSTANT_REGISTER
        }
    );
    assert_eq!(rewritten.len(), original.len() + 24, "one DEF is 24 bytes");
    // The version token and the comment chain stay byte-identical; the new `def` is the first token
    // after them, so every declaration still precedes the first executable instruction.
    assert_eq!(
        rewritten[..first_instruction],
        original[..first_instruction]
    );
    let inserted = first_instruction;
    assert_eq!(read_u32(&rewritten, inserted), DEF);
    assert_eq!(
        read_u32(&rewritten, inserted + 4),
        0xA00F_0000 | u32::from(MAX_APPENDED_CONSTANT_REGISTER)
    );
    // The inserted declaration carries both the scale and the `0.5` offset.
    assert_eq!(read_u32(&rewritten, inserted + 8), INV_8192_BITS);
    assert_eq!(read_u32(&rewritten, inserted + 12), HALF_BITS);
    // Both constant operands move to the inserted register, so the anchored `mad` still reads one
    // constant register.
    assert_eq!(
        read_u32(&rewritten, mad.src1 + 24),
        0x2000_00FF,
        "c255.xxxx"
    );
    assert_eq!(
        read_u32(&rewritten, mad.src2 + 24),
        0x2055_00FF,
        "c255.yyyy"
    );
    assert_eq!(
        read_u32(&rewritten, mad.src2 + 24) >> 28 & 0x7,
        2,
        "the offset operand is still a constant register"
    );
    assert_eq!(
        read_u32(&rewritten, mad.src1 + 24) & 0x7FF,
        read_u32(&rewritten, mad.src2 + 24) & 0x7FF,
        "both operands read the same constant register"
    );
    assert_eq!(read_u32(&rewritten, shared_constant + 24), INV_2048_BITS);
    assert_eq!(
        read_u32(&rewritten, rewritten.len() - 4),
        END,
        "END terminates the grown program"
    );
    let rewritten_layout = parse_vs30_program(&rewritten).expect("grown program frames");
    assert_eq!(rewritten_layout.end + 4, rewritten.len());
    assert_eq!(
        rewritten.len() % 4,
        0,
        "the grown stream stays DWORD framed"
    );
    assert_legal(&rewritten);
    assert_eq!(
        rewrite_terrain_control_map_uv(&rewritten, 8192).expect("idempotent"),
        TerrainControlMapRewrite::AlreadyRetargeted
    );
}

#[test]
fn a_spare_outside_the_anchored_register_is_never_elected() {
    let original = cross_register_spare_program();
    assert_legal(&original);
    // `c7` is entirely unread, so a per-register election would have picked it; that retarget would
    // make the `mad` read `c7` and `c1`, which `vs_3_0` rejects.
    let TerrainControlMapRewrite::Rewritten {
        program: rewritten,
        mechanism,
    } = rewrite_terrain_control_map_uv(&original, 8192).expect("rewrite")
    else {
        panic!("the revision must be completed with an inserted def");
    };
    assert_eq!(
        mechanism,
        RewriteMechanism::InsertedDef {
            register: MAX_APPENDED_CONSTANT_REGISTER
        }
    );
    let retargeted = control_mad(&rewritten);
    assert_eq!(retargeted.constant_register, MAX_APPENDED_CONSTANT_REGISTER);
    assert_legal(&rewritten);
}

#[test]
fn legality_gate_rejects_two_constant_registers_in_one_instruction() {
    let mut instructions = shared_uv_def();
    instructions.extend(vec![
        MAD,
        output_dest(1, 0xC),
        temp_src(1, [0, 1, 0, 1]),
        const_src(2, [0, 0, 0, 0]),
        const_src(3, [1, 1, 1, 1]),
    ]);
    instructions.push(END);
    let illegal = program(HEIGHT_MAP_MARKER, &instructions);
    let reason = vs30_legality_error(&illegal).expect("two constant registers are illegal");
    assert!(reason.contains("different constant registers"), "{reason}");

    // The same instruction with both sources in one register is legal.
    let mut legal_instructions = shared_uv_def();
    legal_instructions.extend(control_map_instruction(2, 1));
    legal_instructions.push(END);
    let legal = program(HEIGHT_MAP_MARKER, &legal_instructions);
    assert_eq!(vs30_legality_error(&legal), None);

    // The rewrite of the synthetic retail revision is legal; a hand-made two-register retarget is
    // rejected by the same gate (this is the regression the seam now forwards the retail for).
    let retail = retargetable_program();
    let TerrainControlMapRewrite::Rewritten {
        program: rewritten, ..
    } = rewrite_terrain_control_map_uv(&retail, 8192).expect("rewrite")
    else {
        panic!("rewrite expected");
    };
    let mut invalid = rewritten.clone();
    let mad = control_mad(&rewritten);
    let two_registers = (read_u32(&invalid, mad.src2) & !0x7FF) | 0x7;
    invalid[mad.src2..mad.src2 + 4].copy_from_slice(&two_registers.to_le_bytes());
    let reason = vs30_legality_error(&invalid).expect("cross-register retarget is illegal");
    assert!(reason.contains("different constant registers"), "{reason}");
}

#[test]
fn legality_gate_rejects_a_declaration_after_an_executable_instruction() {
    let mut instructions = shared_uv_def();
    instructions.extend(page_local_uv_instruction(2));
    // `def c7` after an executable `mad`: D3DX reports X5731 and D3D9 rejects the shader.
    instructions.extend(height_def());
    instructions.push(END);
    let illegal = program(HEIGHT_MAP_MARKER, &instructions);
    let reason = vs30_legality_error(&illegal).expect("late declaration is illegal");
    assert!(
        reason.contains("follows the first executable instruction"),
        "{reason}"
    );

    // A declaration token after the version/comment chain is fine: this is where the seam inserts
    // its `def`.
    let mut legal_instructions = vec![DEF, 0xA00F_0000 | 7, 0, 0, 0, 0];
    legal_instructions.extend([DCL, 0x8000_0000, 0x900F_0000]);
    legal_instructions.push(END);
    let legal = program(HEIGHT_MAP_MARKER, &legal_instructions);
    assert_eq!(vs30_legality_error(&legal), None);
}

#[test]
fn page_local_only_and_unmarked_programs_are_not_applicable() {
    let mut page_local = shared_uv_def();
    page_local.extend(page_local_uv_instruction(2));
    page_local.push(END);
    let page_local = program(HEIGHT_MAP_MARKER, &page_local);
    assert_eq!(
        rewrite_terrain_control_map_uv(&page_local, 8192).expect("page-local revision"),
        TerrainControlMapRewrite::NotApplicable
    );

    let mut unmarked = shared_uv_def();
    unmarked.extend(control_map_instruction(2, 1));
    unmarked.push(END);
    let unmarked = program(b"grassVS\0", &unmarked);
    assert_eq!(
        rewrite_terrain_control_map_uv(&unmarked, 8192).expect("unmarked program"),
        TerrainControlMapRewrite::NotApplicable
    );

    // A vanilla `2048 m` side is the gate-off forward: byte-identical, no rewrite.
    let retail = retargetable_program();
    assert_eq!(
        rewrite_terrain_control_map_uv(&retail, 2048).expect("vanilla side"),
        TerrainControlMapRewrite::NotApplicable
    );
}

#[test]
fn an_already_retargeted_scale_other_than_the_active_city_forwards() {
    let retail = retargetable_program();
    let TerrainControlMapRewrite::Rewritten {
        program: at_8km, ..
    } = rewrite_terrain_control_map_uv(&retail, 8192).expect("8 km rewrite")
    else {
        panic!("rewrite expected");
    };
    // `1 / 8192` is not `1 / 4096`, so the program is not this pass's output: forward unchanged.
    assert_eq!(
        rewrite_terrain_control_map_uv(&at_8km, 4096).expect("foreign scale"),
        TerrainControlMapRewrite::NotApplicable
    );
}

#[test]
fn unknown_multiplier_values_and_ambiguous_mads_fail_closed() {
    // A control-map-shaped `mad` whose multiplier reads a component the program never defines is
    // not a retail anchor: no rewrite.
    let mut undefined = vec![DEF, 0xA00F_0001, HALF_BITS, 0, 0, 0];
    undefined.extend(control_map_instruction(9, 0));
    undefined.push(END);
    let undefined = program(HEIGHT_MAP_MARKER, &undefined);
    assert_eq!(
        rewrite_terrain_control_map_uv(&undefined, 8192).expect("undefined multiplier"),
        TerrainControlMapRewrite::NotApplicable
    );

    // Two anchored world-position multipliers are ambiguous: fail closed.
    let mut ambiguous = shared_uv_def();
    ambiguous.extend(control_map_instruction(2, 1));
    ambiguous.extend(control_map_instruction(2, 1));
    ambiguous.push(END);
    let ambiguous = program(HEIGHT_MAP_MARKER, &ambiguous);
    let error = rewrite_terrain_control_map_uv(&ambiguous, 8192).expect_err("ambiguous");
    assert!(error.contains("at most one"), "{error}");
}

#[test]
fn malformed_programs_fail_closed() {
    let valid = retargetable_program();

    let mut truncated = valid.clone();
    truncated.truncate(truncated.len() - 4);
    assert!(rewrite_terrain_control_map_uv(&truncated, 8192).is_err());
    assert!(vs30_legality_error(&truncated).is_some());

    // Trailing bytes after END: the declared length is not the token stream's length.
    let mut trailing = valid.clone();
    trailing.extend_from_slice(&MAD.to_le_bytes());
    let error = rewrite_terrain_control_map_uv(&trailing, 8192).expect_err("trailing bytes");
    assert!(error.contains("does not terminate"), "{error}");
    assert!(vs30_legality_error(&trailing).is_some());

    // A zero operand length can never be a valid instruction.
    let mut zero_length = valid.clone();
    let layout = parse_vs30_program(&valid).expect("valid layout");
    zero_length[layout.instruction_start..layout.instruction_start + 4]
        .copy_from_slice(&0x0000_0001u32.to_le_bytes());
    assert!(rewrite_terrain_control_map_uv(&zero_length, 8192).is_err());
    assert!(vs30_legality_error(&zero_length).is_some());

    // A pixel-shader version token is not ours.
    let mut pixel = valid.clone();
    pixel[..4].copy_from_slice(&0xFFFF_0300u32.to_le_bytes());
    assert!(rewrite_terrain_control_map_uv(&pixel, 8192).is_err());
    assert!(vs30_legality_error(&pixel).is_some());

    // A length that is not DWORD framed is rejected before any parse.
    let mut misaligned = valid.clone();
    misaligned.push(0);
    let reason = vs30_legality_error(&misaligned).expect("misaligned length");
    assert!(reason.contains("DWORD"), "{reason}");
}

#[test]
fn parser_helpers_frame_the_comment_chain_and_instruction_stream() {
    let program = retargetable_program();
    assert_eq!(
        comment_chain_end(&program, 4),
        parse_vs30_program(&program)
            .map(|layout| layout.instruction_start)
            .ok()
    );
    let layout = parse_vs30_program(&program).expect("layout");
    let (instructions, end) =
        instructions_from(&program, layout.instruction_start).expect("instructions");
    assert_eq!(end, layout.end);
    assert_eq!(instructions.len(), layout.instructions.len());
    let mads: Vec<ControlMapMad> = control_map_mads(&program, &instructions).expect("mads");
    assert_eq!(mads.len(), 1);
    assert_eq!(mads[0].constant_register, 2);
}

// -------------------------------------------------------------------------------------------------
// Grass-billboard fallback (`rewrite_grass_billboard_uv`).
//
// The retail grass billboard is created at runtime from a cache the text RenderScript lane never
// sees and its compiled token stream carries no `DBUG` chain, so these synthetic programs are
// comment-less: a `vs_3_0` version token immediately followed by the instruction stream.
// -------------------------------------------------------------------------------------------------

/// One comment-less `vs_3_0` program: version token, then the instruction words and `END`.
fn comment_less_program(instructions: &[u32]) -> Vec<u8> {
    let mut bytes = VS_3_0_VERSION_TOKEN.to_le_bytes().to_vec();
    for word in instructions {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    bytes
}

/// The retail grass-billboard anchor `mad o3.xy, r1.xyxy, cInv.<a>, cHalf.<b>`.
fn billboard_anchor(
    inv_register: u32,
    inv_component: u32,
    half_register: u32,
    half_component: u32,
) -> Vec<u32> {
    vec![
        MAD,
        output_dest(3, 0x3),
        temp_src(1, [0, 1, 0, 1]),
        const_src(inv_register, [inv_component; 4]),
        const_src(half_register, [half_component; 4]),
    ]
}

/// A comment-less billboard revision with a spare component (`c2.z`) in the anchored register.
fn billboard_spare_program() -> Vec<u8> {
    let mut instructions = def(
        2,
        [
            INV_2048_BITS,
            HALF_BITS,
            0.0_f32.to_bits(),
            0.0_f32.to_bits(),
        ],
    );
    // Reads only `c2.x`, so `c2.z`/`c2.w` stay spare.
    instructions.extend(vec![
        ADD,
        temp_dest(0, 0x1),
        temp_src(1, [0, 0, 0, 0]),
        const_src(2, [0, 0, 0, 0]),
    ]);
    instructions.extend(billboard_anchor(2, 0, 2, 1));
    instructions.push(END);
    comment_less_program(&instructions)
}

/// A comment-less billboard revision that reads every component of its only `DEF`: the rewrite must
/// insert `def c255, 1 / side, 0.5, 0, 0` before the first instruction.
fn billboard_no_spare_program() -> Vec<u8> {
    let mut instructions = def(
        2,
        [
            INV_2048_BITS,
            HALF_BITS,
            1.0_f32.to_bits(),
            (-1.0_f32).to_bits(),
        ],
    );
    instructions.extend(vec![
        ADD,
        temp_dest(2, 0x1),
        temp_src(1, [0, 0, 0, 0]),
        const_src(2, [2, 2, 2, 2]),
    ]);
    instructions.extend(vec![
        ADD,
        temp_dest(3, 0x2),
        temp_src(1, [1, 1, 1, 1]),
        const_src(2, [3, 3, 3, 3]),
    ]);
    instructions.extend(billboard_anchor(2, 0, 2, 1));
    instructions.push(END);
    comment_less_program(&instructions)
}

fn assert_billboard_multiplier(program: &[u8], expected: u32) {
    let layout = parse_vs30_program(program).expect("framed program");
    let mads = billboard_uv_mads(program, &layout.instructions);
    let mut matching = mads
        .iter()
        .filter(|mad| mad.multiplier_value == Some(expected));
    assert!(
        matching.next().is_some(),
        "billboard multiplier {expected:#010X}"
    );
    assert!(matching.next().is_none(), "exactly one retargeted anchor");
}

/// Assert the anchor's two constant tokens read `c255.z` (scale) and `c255.w` (`0.5`).
fn assert_billboard_reads_spare(src1: usize, src2: usize, program: &[u8]) {
    for (offset, component) in [
        (src1, SPARE_UNIFORM_BILLBOARD_SCALE_COMPONENT),
        (src2, SPARE_UNIFORM_BILLBOARD_HALF_COMPONENT),
    ] {
        let token = read_u32(program, offset);
        assert_eq!(token & 0x7FF, u32::from(SPARE_UNIFORM_REGISTER));
        assert_eq!(
            (token >> 16) & 0xFF,
            u32::from(component) * 0x55,
            "component {component} of the reserved register"
        );
    }
}

#[test]
fn comment_less_billboard_program_is_framed_and_retargeted_at_a_spare_component() {
    let original = billboard_spare_program();
    assert_legal(&original);
    // The parser frames a comment-less stream from byte 4, immediately after the version token.
    let layout = parse_vs30_program(&original).expect("comment-less program frames");
    assert_eq!(layout.instruction_start, 4);
    let retail = billboard_uv_mads(&original, &layout.instructions);
    assert_eq!(retail.len(), 1, "one retail billboard anchor");
    assert_eq!(retail[0].multiplier_value, Some(INV_2048_BITS));

    let rewritten = match rewrite_grass_billboard_uv(&original, 8192).expect("rewrite") {
        BillboardRewrite::Rewritten {
            program, mechanism, ..
        } => {
            assert_eq!(
                mechanism,
                RewriteMechanism::SpareUniform {
                    register: SPARE_UNIFORM_REGISTER,
                    multiplier_component: SPARE_UNIFORM_BILLBOARD_SCALE_COMPONENT,
                    half_component: SPARE_UNIFORM_BILLBOARD_HALF_COMPONENT,
                }
            );
            program
        }
        other => panic!("expected a spare-uniform rewrite, got {other:?}"),
    };
    assert_eq!(rewritten.len(), original.len(), "length-preserving");
    assert_legal(&rewritten);
    // Only the anchor's two constant operands changed; the retail `1 / 2048` DEF stays untouched.
    let layout = parse_vs30_program(&original).expect("layout");
    let anchor = billboard_uv_mads(&original, &layout.instructions)[0];
    let spare_offset = layout.instruction_start + 8 + 2 * 4;
    assert_same_except(&original, &rewritten, &[(anchor.src1, 4), (anchor.src2, 4)]);
    assert_eq!(
        read_u32(&rewritten, spare_offset),
        read_u32(&original, spare_offset),
        "the program-local DEF stays retail"
    );
    assert_billboard_reads_spare(anchor.src1, anchor.src2, &rewritten);
    // Idempotent: an already retargeted program is a byte-identical no-op.
    assert_eq!(
        rewrite_grass_billboard_uv(&rewritten, 8192).expect("second pass"),
        BillboardRewrite::AlreadyRetargeted
    );
}

#[test]
fn comment_less_billboard_program_without_an_in_register_spare_uses_the_upload() {
    let original = billboard_no_spare_program();
    assert_legal(&original);
    let layout = parse_vs30_program(&original).expect("layout");
    let retail_anchor = billboard_uv_mads(&original, &layout.instructions);
    assert_eq!(retail_anchor.len(), 1);

    let rewritten = match rewrite_grass_billboard_uv(&original, 8192).expect("rewrite") {
        BillboardRewrite::Rewritten {
            program,
            mechanism,
            anchor_offset,
        } => {
            assert_eq!(anchor_offset, retail_anchor[0].anchor);
            assert_eq!(
                mechanism,
                RewriteMechanism::SpareUniform {
                    register: SPARE_UNIFORM_REGISTER,
                    multiplier_component: SPARE_UNIFORM_BILLBOARD_SCALE_COMPONENT,
                    half_component: SPARE_UNIFORM_BILLBOARD_HALF_COMPONENT,
                }
            );
            program
        }
        other => panic!("expected a spare-uniform rewrite, got {other:?}"),
    };
    assert_eq!(
        rewritten.len(),
        original.len(),
        "the spare-uniform retarget never inserts a def"
    );
    assert_eq!(
        read_u32(&rewritten, 0),
        VS_3_0_VERSION_TOKEN,
        "version token stays first"
    );
    assert_legal(&rewritten);
    assert_billboard_reads_spare(retail_anchor[0].src1, retail_anchor[0].src2, &rewritten);
    // Idempotent: the retail `1 / 2048` DEF survives, but a second pass is a no-op.
    assert_eq!(
        rewrite_grass_billboard_uv(&rewritten, 8192).expect("second pass"),
        BillboardRewrite::AlreadyRetargeted
    );
}

#[test]
fn billboard_anchor_with_two_constant_registers_is_forwarded() {
    // `mad o3.xy, r1.xyxy, c2.x, c5.y`: the multiplier and the `0.5` addend live in different
    // constant registers, which `vs_3_0` rejects (`X5752`), so the anchor is not ours.
    let mut instructions = def(
        2,
        [
            INV_2048_BITS,
            0.0_f32.to_bits(),
            0.0_f32.to_bits(),
            0.0_f32.to_bits(),
        ],
    );
    instructions.extend(def(
        5,
        [
            0.0_f32.to_bits(),
            HALF_BITS,
            0.0_f32.to_bits(),
            0.0_f32.to_bits(),
        ],
    ));
    instructions.extend(billboard_anchor(2, 0, 5, 1));
    instructions.push(END);
    let program = comment_less_program(&instructions);
    assert!(
        vs30_legality_error(&program).is_some(),
        "illegal retail shape"
    );
    assert_eq!(
        rewrite_grass_billboard_uv(&program, 8192).expect("decision"),
        BillboardRewrite::NotApplicable {
            reason: "no-billboard-anchor"
        }
    );
}

#[test]
fn more_than_one_billboard_anchor_fails_closed() {
    let mut instructions = def(
        2,
        [
            INV_2048_BITS,
            HALF_BITS,
            0.0_f32.to_bits(),
            0.0_f32.to_bits(),
        ],
    );
    instructions.extend(billboard_anchor(2, 0, 2, 1));
    instructions.extend(vec![
        MAD,
        output_dest(4, 0x3),
        temp_src(1, [0, 1, 0, 1]),
        const_src(2, [0, 0, 0, 0]),
        const_src(2, [1, 1, 1, 1]),
    ]);
    instructions.push(END);
    let program = comment_less_program(&instructions);
    assert!(rewrite_grass_billboard_uv(&program, 8192).is_err());
}

#[test]
fn a_billboard_program_that_already_reads_the_reserved_register_is_rejected() {
    // The host upload would overwrite this read, corrupting a program the lane does not own, so
    // the rewrite must refuse instead of taking the reserve over.
    let mut instructions = def(
        2,
        [
            INV_2048_BITS,
            HALF_BITS,
            0.0_f32.to_bits(),
            0.0_f32.to_bits(),
        ],
    );
    instructions.extend(vec![
        ADD,
        temp_dest(0, 0x1),
        temp_src(1, [0, 0, 0, 0]),
        const_src(u32::from(SPARE_UNIFORM_REGISTER), [0, 0, 0, 0]),
    ]);
    instructions.extend(billboard_anchor(2, 0, 2, 1));
    instructions.push(END);
    let program = comment_less_program(&instructions);
    assert!(rewrite_grass_billboard_uv(&program, 8192).is_err());
}

#[test]
fn malformed_comment_less_billboard_streams_fail_closed() {
    // Missing `END`: the declared length never frames the stream.
    let mut instructions = def(
        2,
        [
            INV_2048_BITS,
            HALF_BITS,
            0.0_f32.to_bits(),
            0.0_f32.to_bits(),
        ],
    );
    instructions.extend(billboard_anchor(2, 0, 2, 1));
    let no_end = comment_less_program(&instructions);
    assert!(rewrite_grass_billboard_uv(&no_end, 8192).is_err());
    assert!(vs30_legality_error(&no_end).is_some());

    // An overlong operand window that leaves the declared buffer.
    let mut truncated = comment_less_program(&instructions);
    truncated.truncate(truncated.len() - 4);
    assert!(rewrite_grass_billboard_uv(&truncated, 8192).is_err());
}

#[test]
fn a_marked_terrain_revision_is_never_rewritten_by_the_billboard_pass() {
    let marked = retargetable_program();
    assert_eq!(
        rewrite_grass_billboard_uv(&marked, 8192).expect("decision"),
        BillboardRewrite::NotApplicable {
            reason: "terrain-marker"
        }
    );
}

/// Offsets of the anchored `mad`'s two constant operands in a parsed program.
fn spare_uniform_operands(program: &[u8]) -> (usize, usize) {
    let layout = parse_vs30_program(program).expect("framed program");
    let mad = layout
        .instructions
        .iter()
        .find(|instruction| {
            instruction.opcode() == 0x0004
                && instruction.operand_words() == 4
                && instruction
                    .parameters
                    .first()
                    .is_some_and(|dst| (dst >> 28) & 0x7 == 6)
        })
        .expect("anchored mad");
    (mad.offset + 12, mad.offset + 16)
}

#[test]
fn the_spare_uniform_patch_retargets_only_the_anchor_at_c255() {
    assert_eq!(SPARE_UNIFORM_REGISTER, 255);
    assert_eq!(SPARE_UNIFORM_SCALE_COMPONENT, 0);
    assert_eq!(SPARE_UNIFORM_HALF_COMPONENT, 1);
    // The runtime grass-billboard family uses the other two components of the same reserved
    // register, so one host upload keeps every patched family current.
    assert_eq!(SPARE_UNIFORM_BILLBOARD_SCALE_COMPONENT, 2);
    assert_eq!(SPARE_UNIFORM_BILLBOARD_HALF_COMPONENT, 3);
    let retail = retargetable_program();
    let (src1, src2) = spare_uniform_operands(&retail);
    let mut patched = retail.clone();
    assert_eq!(
        patch_control_map_to_spare_uniform(&mut patched).unwrap(),
        SpareUniformPatch::Patched
    );
    assert_eq!(patched.len(), retail.len(), "length-preserving");
    assert!(
        vs30_legality_error(&patched).is_none(),
        "the retargeted stream must stay a legal vs_3_0 program"
    );
    assert_eq!(
        read_u32(&patched, src1) & 0x7FF,
        u32::from(SPARE_UNIFORM_REGISTER)
    );
    assert_eq!(
        (read_u32(&patched, src1) >> 16) & 0xFF,
        u32::from(SPARE_UNIFORM_SCALE_COMPONENT) * 0x55,
        "scale reads c255.x"
    );
    assert_eq!(
        read_u32(&patched, src2) & 0x7FF,
        u32::from(SPARE_UNIFORM_REGISTER)
    );
    assert_eq!(
        (read_u32(&patched, src2) >> 16) & 0xFF,
        u32::from(SPARE_UNIFORM_HALF_COMPONENT) * 0x55,
        "offset reads c255.y"
    );
    // Only the two operand tokens changed: no `def` insertion and the shared retail `DEF` intact.
    let changed: Vec<usize> = retail
        .iter()
        .zip(&patched)
        .enumerate()
        .filter(|(_, (before, after))| before != after)
        .map(|(index, _)| index)
        .collect();
    assert!(
        changed
            .iter()
            .all(|index| (src1..src1 + 4).contains(index) || (src2..src2 + 4).contains(index))
    );
    assert_eq!(
        patched
            .windows(4)
            .filter(|window| *window == INV_2048_BITS.to_le_bytes())
            .count(),
        retail
            .windows(4)
            .filter(|window| *window == INV_2048_BITS.to_le_bytes())
            .count()
    );
    assert!(spare_uniform_retargeted(&patched).unwrap());
    // Seam 27 must not transform the already-B2-patched program a second time.
    assert_eq!(
        rewrite_terrain_control_map_uv(&patched, 8192).unwrap(),
        TerrainControlMapRewrite::NotApplicable
    );
}

#[test]
fn a_second_spare_uniform_patch_is_a_detected_no_op() {
    let mut patched = retargetable_program();
    patch_control_map_to_spare_uniform(&mut patched).unwrap();
    let before = patched.clone();
    assert_eq!(
        patch_control_map_to_spare_uniform(&mut patched).unwrap(),
        SpareUniformPatch::AlreadyPatched
    );
    assert_eq!(patched, before);
}

#[test]
fn a_program_reserving_c255_elsewhere_is_refused() {
    // A page-local `mad` that reads `c255` proves the register is not ours to take over.
    let mut instructions = shared_uv_def();
    instructions.extend(height_def());
    instructions.extend(vec![
        MAD,
        temp_dest(0, 0x3),
        temp_src(1, [0, 1, 0, 1]),
        const_src(u32::from(SPARE_UNIFORM_REGISTER), [0, 0, 0, 0]),
        const_src(u32::from(SPARE_UNIFORM_REGISTER), [1, 1, 1, 1]),
    ]);
    instructions.extend(control_map_instruction(2, 1));
    instructions.push(END);
    let mut program = program(HEIGHT_MAP_MARKER, &instructions);
    let error = patch_control_map_to_spare_uniform(&mut program).unwrap_err();
    assert!(error.contains("reserved spare register c255"), "{error}");
}

#[test]
fn a_markerless_program_is_not_a_spare_uniform_target() {
    let mut instructions = shared_uv_def();
    instructions.extend(control_map_instruction(2, 1));
    instructions.push(END);
    let mut program = program(b"grassVS\0", &instructions);
    assert_eq!(
        patch_control_map_to_spare_uniform(&mut program).unwrap(),
        SpareUniformPatch::NotApplicable
    );
}

#[test]
fn two_anchored_mads_are_rejected() {
    let mut instructions = shared_uv_def();
    instructions.extend(control_map_instruction(2, 1));
    instructions.extend(control_map_instruction(2, 1));
    instructions.push(END);
    let mut program = program(HEIGHT_MAP_MARKER, &instructions);
    let error = patch_control_map_to_spare_uniform(&mut program).unwrap_err();
    assert!(
        error.contains("at most one world-position control-map multiplier"),
        "{error}"
    );
}

// ---------------------------------------------------------------------------------------------------
// Compiled ground-decal family: the lot/bridge ground
// vertex programs write `topDownUV = worldPosition.xy * 1/2048 + 0.5`; the retarget moves only that
// anchored `mad` to the reserved `c254` register.
// ---------------------------------------------------------------------------------------------------

/// `DBUG` payload marking one compiled ground/lot revision (DWORD aligned).
const LOT_MARKER: &[u8] = b"lotInstanceInfo\0";

/// The retail ground/lot pair: `c4 = 1/2048, 0.5, 13, 255`.
fn ground_uv_def() -> Vec<u32> {
    def(
        4,
        [
            INV_2048_BITS,
            HALF_BITS,
            13.0_f32.to_bits(),
            255.0_f32.to_bits(),
        ],
    )
}

/// `mad oT10.xy, r1.xyxy, c4.xxxx, c4.yyyy` at a fixed instruction offset.
fn ground_uv_mad() -> Vec<u32> {
    vec![
        MAD,
        output_dest(10, 0x3),
        temp_src(1, [0, 1, 0, 1]),
        const_src(4, [0, 0, 0, 0]),
        const_src(4, [1, 1, 1, 1]),
    ]
}

/// A compiled ground/lot revision with one anchored world→UV `mad` and one unrelated `c4.z` read.
fn ground_program() -> Vec<u8> {
    let mut instructions = ground_uv_def();
    instructions.extend(vec![
        ADD,
        temp_dest(2, 0x1),
        temp_src(1, [0, 0, 0, 0]),
        const_src(4, [2, 2, 2, 2]),
    ]);
    instructions.extend(ground_uv_mad());
    instructions.push(END);
    program(LOT_MARKER, &instructions)
}

/// Byte offsets of the grounded `mad`'s two constant sources: version(4) + `DBUG`(8+16) +
/// `def`(24) + `add`(16) + 12/16.
const GROUND_SRC1: usize = 4 + 8 + 16 + 24 + 16 + 12;
const GROUND_SRC2: usize = GROUND_SRC1 + 4;

#[test]
fn the_ground_uv_anchor_is_retargeted_at_the_reserved_ground_register_only() {
    let original = ground_program();
    assert_legal(&original);
    let layout = parse_vs30_program(&original).expect("framed program");
    assert_eq!(ground_uv_mads(&original, &layout.instructions).len(), 1);
    assert!(ground_uv_anchors(&layout.instructions).is_empty());

    let mut patched = original.clone();
    assert_eq!(
        patch_ground_uv_to_spare_uniform(&mut patched).unwrap(),
        SpareUniformPatch::Patched
    );
    assert_legal(&patched);
    assert_eq!(patched.len(), original.len(), "length-preserving retarget");
    assert_same_except(&original, &patched, &[(GROUND_SRC1, 4), (GROUND_SRC2, 4)]);
    assert_eq!(
        inv_count(&patched),
        inv_count(&original),
        "the shared 1/2048 DEF stays untouched for the other c4 readers"
    );

    let scale = read_u32(&patched, GROUND_SRC1);
    let half = read_u32(&patched, GROUND_SRC2);
    assert_eq!(scale & 0x7FF, u32::from(SPARE_GROUND_UNIFORM_REGISTER));
    assert_eq!(half & 0x7FF, u32::from(SPARE_GROUND_UNIFORM_REGISTER));
    assert_eq!(
        (scale >> 16) & 0xFF,
        u32::from(SPARE_GROUND_SCALE_COMPONENT) * 0x55
    );
    assert_eq!(
        (half >> 16) & 0xFF,
        u32::from(SPARE_GROUND_HALF_COMPONENT) * 0x55
    );
    assert!(ground_uv_retargeted(&patched).unwrap());

    // A second application is a no-op, never a double scale.
    assert_eq!(
        patch_ground_uv_to_spare_uniform(&mut patched).unwrap(),
        SpareUniformPatch::AlreadyPatched
    );
}

#[test]
fn a_program_without_a_ground_anchor_is_not_applicable() {
    let mut instructions = ground_uv_def();
    instructions.push(END);
    let mut program = program(LOT_MARKER, &instructions);
    assert_eq!(
        patch_ground_uv_to_spare_uniform(&mut program).unwrap(),
        SpareUniformPatch::NotApplicable
    );
}

#[test]
fn a_markerless_or_non_2048_multiplier_ground_anchor_is_not_applicable() {
    // A different folded multiplier (e.g. the retail `1/1024 * 0.5` billboard) is not this family.
    let mut instructions = def(
        4,
        [
            (1.0_f32 / 1024.0).to_bits(),
            HALF_BITS,
            0.0_f32.to_bits(),
            0.0_f32.to_bits(),
        ],
    );
    instructions.extend(ground_uv_mad());
    instructions.push(END);
    let mut program = program(LOT_MARKER, &instructions);
    assert_eq!(
        patch_ground_uv_to_spare_uniform(&mut program).unwrap(),
        SpareUniformPatch::NotApplicable
    );
}

// ---- Compiled `.xyzw` grass billboard, height-map lookup and grass-mask-blur families ----

/// Retail `1 / 1024` used by the compiled grass-mask-blur `DEF`.
const INV_1024_BITS: u32 = 0x3A80_0000;
/// Retail `1.0` used by the compiled grass-mask-blur companion `mul`.
const ONE_BITS: u32 = 0x3F80_0000;
const MUL: u32 = 0x0300_0005;
const TEXLDL: u32 = 0x0300_005F;

/// `texldl r1.xyzw, r1.xyzw, s0.xyzw`: the `HeightMapVS` coordinate consumer.
fn height_lookup_texldl() -> Vec<u32> {
    vec![TEXLDL, temp_dest(1, 0xF), 0x80E4_0001, 0xA0E4_0800]
}

/// The compiled retail `terrainRegionDefaultOutputVS` grass-billboard shape:
/// `def c4, 1.0, 0.0, 1/2048, 0.5; mad o3.xyzw, r0.xyxy, c4.zzzz, c4.wwww`.
fn compiled_billboard_program() -> Vec<u8> {
    let mut instructions = def(4, [ONE_BITS, 0.0_f32.to_bits(), INV_2048_BITS, HALF_BITS]);
    instructions.extend(vec![
        MAD,
        output_dest(3, 0xF),
        temp_src(0, [0, 1, 0, 1]),
        const_src(4, [2, 2, 2, 2]),
        const_src(4, [3, 3, 3, 3]),
    ]);
    instructions.push(END);
    program(b"worldPosition\0localPosition\0", &instructions)
}

/// The compiled `copyLotUVsColors`/`grassSliceVS` height-map lookup shape, plus one unrelated
/// reader of the shared `c4.x` `1/2048` component.
///
/// `def c4, 1/2048, 0.0, 0.5, -1.0; mad r1.xyzw, v0.xyxx, c4.xxyy, c4.zzyy; texldl r1, r1, s0`.
fn compiled_height_lookup_program() -> Vec<u8> {
    let mut instructions = def(
        4,
        [
            INV_2048_BITS,
            0.0_f32.to_bits(),
            HALF_BITS,
            (-1.0_f32).to_bits(),
        ],
    );
    // Shared-DEF reader: `mul o0.xy, v0.xyxx, c4.xxxx` must keep its retail c4.x value.
    instructions.extend(vec![
        MUL,
        output_dest(0, 0x3),
        temp_src(0, [0, 1, 0, 0]),
        const_src(4, [0, 0, 0, 0]),
    ]);
    instructions.extend(vec![
        MAD,
        temp_dest(1, 0xF),
        temp_src(0, [0, 1, 0, 0]),
        const_src(4, [0, 0, 1, 1]),
        const_src(4, [2, 2, 1, 1]),
    ]);
    instructions.extend(height_lookup_texldl());
    instructions.push(END);
    program(b"HeightMapVS\0", &instructions)
}

/// The compiled `GrassMaskBlur9x9_Y_VS` shape:
/// `def c4, 1/1024, 1/2048, 1.0, 0.5; mad r0.xyzw, v0.xyxy, c4.yyxx, c4.wwzz;
/// mul o2.xyzw, r0.zwzw, c4.wwww; mov r0.zw, c5.xxxx; texldl r0, r0, s0`.
fn compiled_grass_mask_blur_program() -> Vec<u8> {
    let mut instructions = def(4, [INV_1024_BITS, INV_2048_BITS, ONE_BITS, HALF_BITS]);
    instructions.extend(vec![
        MAD,
        temp_dest(0, 0xF),
        temp_src(0, [0, 1, 0, 1]),
        const_src(4, [1, 1, 0, 0]),
        const_src(4, [3, 3, 2, 2]),
    ]);
    instructions.extend(vec![
        MUL,
        output_dest(2, 0xF),
        temp_src(0, [2, 3, 2, 3]),
        const_src(4, [3, 3, 3, 3]),
    ]);
    // `mov r0.xy, r0.xyzw; mov r0.zw, c5.xxxx` are folded here as a shared-DEF reader of c5.
    instructions.extend(vec![
        MUL,
        temp_dest(0, 0x3),
        temp_src(0, [0, 1, 0, 0]),
        const_src(5, [0, 0, 0, 0]),
    ]);
    instructions.extend(vec![TEXLDL, temp_dest(0, 0xF), 0x80E4_0000, 0xA0E4_0800]);
    instructions.push(END);
    program(b"HeightMap\0modelToClip\0\0\0", &instructions)
}

/// Find the `mad` whose destination token equals `dst`.
fn find_mad(program: &[u8], dst: u32) -> usize {
    let layout = parse_vs30_program(program).expect("framed program");
    layout
        .instructions
        .iter()
        .find(|instruction| {
            instruction.opcode() == 0x4 && instruction.parameters.first().copied() == Some(dst)
        })
        .expect("anchored mad")
        .offset
}

/// The compiled `.xyzw` grass billboard is retargeted to `c255.z/.w`, not the ground register.
#[test]
fn compiled_xyzw_grass_billboard_uses_the_billboard_components_of_c255() {
    let original = compiled_billboard_program();
    assert_legal(&original);
    let layout = parse_vs30_program(&original).expect("framed program");
    assert_eq!(billboard_uv_mads(&original, &layout.instructions).len(), 1);
    assert!(
        ground_uv_mads(&original, &layout.instructions).is_empty(),
        "a `.xyzw` billboard write must not count as a compiled `.xy` ground-decal anchor"
    );

    let anchor = find_mad(&original, output_dest(3, 0xF));
    let (src1, src2) = (anchor + 12, anchor + 16);
    let rewritten = match rewrite_grass_billboard_uv(&original, 8192).expect("rewrite") {
        BillboardRewrite::Rewritten { program, .. } => program,
        other => panic!("expected a rewrite, got {other:?}"),
    };
    assert_legal(&rewritten);
    assert_same_except(&original, &rewritten, &[(src1, 4), (src2, 4)]);
    assert_billboard_reads_spare(src1, src2, &rewritten);
    assert_eq!(
        rewrite_grass_billboard_uv(&rewritten, 8192).unwrap(),
        BillboardRewrite::AlreadyRetargeted
    );
    let transform = retarget_vs30_for_chunk_renderer(&original)
        .expect("creation transform")
        .expect("retargeted");
    assert_eq!(transform.uv_retargets, 1);
    assert_eq!(transform.bytecode, rewritten);
}

/// Compiled lot/bridge and grass-slice height-map lookups move to `c255.x/.y` while the shared
/// `1 / 2048` `DEF` and the vertical height pair stay untouched.
#[test]
fn compiled_height_map_lookup_uses_c255_xy_and_leaves_the_shared_def_alone() {
    let original = compiled_height_lookup_program();
    assert_legal(&original);
    let anchor = find_mad(&original, temp_dest(1, 0xF));
    let (src1, src2) = (anchor + 12, anchor + 16);
    let rewritten = match rewrite_height_map_world_uvs(&original, 8192).expect("rewrite") {
        HeightMapUvRewrite::Rewritten {
            program,
            anchors,
            companion_sites,
        } => {
            assert_eq!((anchors, companion_sites), (1, 0));
            program
        }
        other => panic!("expected a rewrite, got {other:?}"),
    };
    assert_legal(&rewritten);
    assert_same_except(&original, &rewritten, &[(src1, 4), (src2, 4)]);
    assert_eq!(read_u32(&rewritten, src1), 0xA000_00FF, "c255.x scale");
    assert_eq!(read_u32(&rewritten, src2), 0xA055_00FF, "c255.y offset");
    assert_eq!(
        inv_count(&rewritten),
        inv_count(&original),
        "the shared 1/2048 DEF must stay retail for the other c4 readers"
    );
    assert_eq!(
        rewrite_height_map_world_uvs(&rewritten, 8192).unwrap(),
        HeightMapUvRewrite::AlreadyRetargeted
    );
    assert_eq!(
        rewrite_height_map_world_uvs(&original, 2048).unwrap(),
        HeightMapUvRewrite::NotApplicable {
            reason: "profile-not-scaled"
        }
    );
    let transform = retarget_vs30_for_chunk_renderer(&original)
        .expect("creation transform")
        .expect("retargeted");
    assert_eq!(transform.uv_retargets, 1);
    assert_eq!(transform.bytecode, rewritten);
}

/// The compiled grass-mask blur retargets both its height sample and its world-UV output.
#[test]
fn compiled_grass_mask_blur_retargets_the_mad_and_its_companion_mul() {
    let original = compiled_grass_mask_blur_program();
    assert_legal(&original);
    let anchor = find_mad(&original, temp_dest(0, 0xF));
    let (src1, src2) = (anchor + 12, anchor + 16);
    // `mad` is 5 DWORDs (20 bytes): the companion `mul` token starts at `anchor + 20`.
    let mul_src1 = anchor + 20 + 12;
    let rewritten = match rewrite_height_map_world_uvs(&original, 8192).expect("rewrite") {
        HeightMapUvRewrite::Rewritten {
            program,
            anchors,
            companion_sites,
        } => {
            assert_eq!((anchors, companion_sites), (1, 1));
            program
        }
        other => panic!("expected a rewrite, got {other:?}"),
    };
    assert_legal(&rewritten);
    assert_same_except(
        &original,
        &rewritten,
        &[(src1, 4), (src2, 4), (mul_src1, 4)],
    );
    assert_eq!(read_u32(&rewritten, src1), 0xA000_00FF, "c255.x scale");
    assert_eq!(read_u32(&rewritten, src2), 0xA055_00FF, "c255.y offset");
    assert_eq!(
        read_u32(&rewritten, mul_src1),
        0xA0AA_0004,
        "companion mul must read c4.z (1.0), keeping oT = world / city + 0.5"
    );
    assert_eq!(
        rewrite_height_map_world_uvs(&rewritten, 8192).unwrap(),
        HeightMapUvRewrite::AlreadyRetargeted
    );
    let transform = retarget_vs30_for_chunk_renderer(&original)
        .expect("creation transform")
        .expect("retargeted");
    assert_eq!(transform.uv_retargets, 1);
    assert_eq!(transform.bytecode, rewritten);
}

/// A height-map program that already uses `c255` is refused instead of being corrupted.
#[test]
fn a_height_map_program_using_c255_is_refused() {
    let mut instructions = def(
        4,
        [
            INV_2048_BITS,
            0.0_f32.to_bits(),
            HALF_BITS,
            (-1.0_f32).to_bits(),
        ],
    );
    instructions.extend(vec![
        MUL,
        output_dest(0, 0x3),
        temp_src(0, [0, 1, 0, 0]),
        const_src(255, [0, 0, 0, 0]),
    ]);
    instructions.extend(vec![
        MAD,
        temp_dest(1, 0xF),
        temp_src(0, [0, 1, 0, 0]),
        const_src(4, [0, 0, 1, 1]),
        const_src(4, [2, 2, 1, 1]),
    ]);
    instructions.extend(height_lookup_texldl());
    instructions.push(END);
    let program = program(b"HeightMapVS\0", &instructions);
    assert!(rewrite_height_map_world_uvs(&program, 8192).is_err());
}

/// The page-local `terrainHeightMapUV` shape (`mad r0.xy, v0, c1.x, c1.y`) is never retargeted.
#[test]
fn a_page_local_height_map_shader_is_not_applicable_to_this_rewrite() {
    let mut instructions = def(1, [INV_2048_BITS, HALF_BITS, 0, 0]);
    instructions.extend(vec![
        MAD,
        temp_dest(0, 0x3),
        temp_src(0, [0, 1, 2, 3]),
        const_src(1, [0, 0, 0, 0]),
        const_src(1, [1, 1, 1, 1]),
    ]);
    instructions.push(END);
    let program = program(b"HeightMapVS\0", &instructions);
    assert_eq!(
        rewrite_height_map_world_uvs(&program, 8192).unwrap(),
        HeightMapUvRewrite::NotApplicable {
            reason: "no-height-map-anchor"
        }
    );
}

/// Byte-pinned retail-cache check for the four compiled VS families in `q0`.
#[test]
fn q0_compiled_height_billboard_and_grass_mask_families_are_byte_pinned() {
    let Some(dir) = super::retail_shader_corpus_dir(
        "q0_compiled_height_billboard_and_grass_mask_families_are_byte_pinned",
    ) else {
        return;
    };
    let path = dir.join("0469A3F7-40212004-0000000000000000.bin");
    let data = std::fs::read(&path).unwrap_or_else(|error| {
        panic!(
            "required retail shader corpus file {} is unreadable: {error}",
            path.display()
        )
    });
    let frame = |start: usize| -> &[u8] {
        assert_eq!(read_u32(&data, start), VS_3_0_VERSION_TOKEN);
        let instr_start = comment_chain_end(&data, start + 4).expect("comment chain");
        let (_instructions, end) = instructions_from(&data, instr_start).expect("instructions");
        &data[start..end + 4]
    };
    // (program start, expected changed DWORD offsets, expected new tokens)
    let cases: &[(usize, &[(usize, u32)])] = &[
        // `terrainRegionDefaultOutputVS` (grass billboard): `mad o3.xyzw` at 0x2121BB.
        (
            0x211BE3,
            &[(0x2121C7, 0xA0AA_00FF), (0x2121CB, 0xA0FF_00FF)],
        ),
        // `GrassMaskBlur9x9_Y_VS`: `mad r0` at 0x217899, `mul o2` at 0x2178AD.
        (
            0x217371,
            &[
                (0x2178A5, 0xA000_00FF),
                (0x2178A9, 0xA055_00FF),
                (0x2178B9, 0xA0AA_0004),
            ],
        ),
        // `copyLotUVsColors` with `matchTerrainHeight`: height `mad r1` at 0x219EFE.
        (
            0x21943A,
            &[(0x219F0A, 0xA000_00FF), (0x219F0E, 0xA055_00FF)],
        ),
        // `grassSliceVS`: height `mad r0` at 0x45FBC8.
        (
            0x45F79C,
            &[(0x45FBD4, 0xA000_00FF), (0x45FBD8, 0xA055_00FF)],
        ),
        // `copyZoneUVsNormals`: ground `mad o10.xy` at 0x219381 + height `mad r1` at 0x21916D.
        (
            0x2185A5,
            &[
                (0x21938D, 0xA000_00FE),
                (0x219391, 0xA055_00FE),
                (0x219179, 0xA000_00FF),
                (0x21917D, 0xA055_00FF),
            ],
        ),
    ];
    for &(start, changes) in cases {
        let original = frame(start);
        let transform = retarget_vs30_for_chunk_renderer(original)
            .expect("creation transform")
            .expect("retargeted");
        assert_eq!(
            transform.bytecode.len(),
            original.len(),
            "length-preserving at {start:#x}"
        );
        let mut changed = Vec::new();
        for (index, (before, after)) in original.iter().zip(&transform.bytecode).enumerate() {
            if before != after {
                changed.push(start + index);
            }
        }
        // Only bytes whose value actually changes count; the billboard rewrite preserves the retail
        // type/swizzle bits and may change only the low register byte.
        let mut expected = Vec::new();
        for &(offset, token) in changes {
            let new = token.to_le_bytes();
            for byte in 0..4 {
                if original[offset - start + byte] != new[byte] {
                    expected.push(offset + byte);
                }
            }
        }
        expected.sort_unstable();
        assert_eq!(changed, expected, "changed bytes at {start:#x}");
        for &(offset, token) in changes {
            assert_eq!(
                read_u32(&transform.bytecode, offset - start),
                token,
                "token at {offset:#x}"
            );
        }
    }
}

#[test]
fn a_ground_program_that_defines_the_reserved_ground_register_is_refused() {
    let mut instructions = ground_uv_def();
    instructions.extend(ground_uv_mad());
    instructions.extend(def(u32::from(SPARE_GROUND_UNIFORM_REGISTER), [0, 0, 0, 0]));
    instructions.push(END);
    let mut program = program(LOT_MARKER, &instructions);
    let error = patch_ground_uv_to_spare_uniform(&mut program).unwrap_err();
    assert!(
        error.contains("defines the reserved ground register c254"),
        "{error}"
    );
}

#[test]
fn two_ground_anchors_are_rejected() {
    let mut instructions = ground_uv_def();
    instructions.extend(ground_uv_mad());
    instructions.extend(ground_uv_mad());
    instructions.push(END);
    let mut program = program(LOT_MARKER, &instructions);
    let error = patch_ground_uv_to_spare_uniform(&mut program).unwrap_err();
    assert!(
        error.contains("at most one ground-decal world-to-UV multiplier"),
        "{error}"
    );
}
