#![forbid(unsafe_code)]
// The native `D3DXCompileShader` seam that consumes the decision is compiled only for the x86
// release target; the host test target compiles the pure decision so its tests run there.
#![cfg_attr(not(all(windows, target_arch = "x86", not(test))), allow(dead_code))]

//! Decision for one freshly compiled runtime-authored `vs_3_0` program at the D3DX compile seam.
//!
//! The grass billboard is not a compiled-shader-cache entry: the game builds its HLSL at runtime
//! and hands it to `d3dx9_43!D3DXCompileShader` inside the vertex compile wrapper
//! (`0x0042_2D60`), so neither `CreateVertexShaderCache` (seam 27) nor the shared `cdecl` device
//! helper ever sees the compiled buffer. The seam at the wrapper's call site (`0x0042_2DD4`) sits
//! between the compiler returning and the wrapper's own inline `CreateVertexShader`
//! (`[device_vtable+0x16C]`), which is where this module's decision runs.
//!
//! The decision reuses the shared [`crate::shader_bytecode`] rewrite engine: a folded `1 / 2048`
//! `DEF` and the `mad oT#.xy, <world pair>, cN.<a>, cN.<b>` anchor are retargeted either at a spare
//! component of that same register (length-preserving) or with an inserted `def` (the program grows
//! by 24 bytes; the caller replaces the `ID3DXBuffer`). A stream whose multiplier is a **uniform**
//! the CPU uploads later has no `DEF` to retarget, so it is forwarded with a concrete reason rather
//! than a guessed rewrite.

use crate::shader_bytecode::{
    BillboardRewrite, RewriteMechanism, billboard_multiplier_is_uniform, rewrite_grass_billboard_uv,
};

/// Outcome of inspecting one freshly compiled runtime `vs_3_0` buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum D3dxCompileRewrite {
    /// The retail buffer is forwarded unchanged and `reason` names the probe decision.
    NotApplicable {
        /// Stable reason label for the `REGION_D3DXCOMPILE … reason=…` line.
        reason: &'static str,
    },
    /// The buffer already reads `1 / city_meters` (an earlier pass retargeted it); forward it.
    AlreadyRetargeted,
    /// A rewritten program whose only differences are the retargeted multiplier and, when no
    /// in-register spare existed, the inserted `def`.
    Retargeted {
        /// Rewritten program bytes, still framed from the version token through `END`.
        program: Vec<u8>,
        /// How the multiplier was retargeted (`spare-c<r>.<c>` or `inserted-def-c<r>`).
        mechanism: RewriteMechanism,
    },
}

/// Decide whether one runtime-compiled `vs_3_0` program is the grass billboard and rewrite it.
///
/// This is the pure policy the x86 compile stub runs; it performs no I/O. The caller has already
/// established that the profile is armed and the buffer is a framed `vs_3_0` program whose
/// `1 / 2048` multiplier is not a uniform (the seam reports that case itself).
pub(crate) fn rewrite_compiled_billboard(program: &[u8], city_meters: u32) -> D3dxCompileRewrite {
    // The rewrite points the anchor at the host-uploaded reserved register; without a recorded
    // upload for this city the program would read a stale/zero constant, so forward retail.
    #[cfg(all(windows, target_arch = "x86", not(test)))]
    if !crate::region_engine::region_uv::spare_uniform_ready(city_meters) {
        return D3dxCompileRewrite::NotApplicable {
            reason: "spare-uniform-upload-unavailable",
        };
    }
    match rewrite_grass_billboard_uv(program, city_meters) {
        Ok(BillboardRewrite::Rewritten {
            program, mechanism, ..
        }) => D3dxCompileRewrite::Retargeted { program, mechanism },
        Ok(BillboardRewrite::AlreadyRetargeted) => D3dxCompileRewrite::AlreadyRetargeted,
        Ok(BillboardRewrite::NotApplicable { reason }) => {
            let reason = if reason == "no-1/2048-def"
                && billboard_multiplier_is_uniform(program).unwrap_or(false)
            {
                "uniform-1/2048-multiplier"
            } else {
                reason
            };
            D3dxCompileRewrite::NotApplicable { reason }
        }
        Err(_) => D3dxCompileRewrite::NotApplicable {
            reason: "malformed",
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{D3dxCompileRewrite, rewrite_compiled_billboard};
    use crate::hooks::PATCHED_SEAMS;
    use crate::hooks::seams::RegionSeam;
    use crate::shader_bytecode::{RewriteMechanism, VS_3_0_VERSION_TOKEN};
    use strum::VariantArray;

    const MAD: u32 = 0x0400_0004;
    const ADD: u32 = 0x0300_0002;
    const DEF: u32 = 0x0500_0051;
    const END: u32 = 0x0000_FFFF;
    const HALF_BITS: u32 = 0x3F00_0000;
    const INV_2048_BITS: u32 = 0x3A00_0000;
    const INV_8192_BITS: u32 = 0x3900_0000;

    fn swizzle_bits(swizzle: [u32; 4]) -> u32 {
        swizzle
            .iter()
            .enumerate()
            .fold(0, |bits, (component, value)| {
                bits | (value << (2 * component))
            })
    }

    fn output_dest(register: u32, mask: u32) -> u32 {
        0xE000_0000 | (mask << 16) | register
    }

    fn temp_dest(register: u32, mask: u32) -> u32 {
        0x8000_0000 | (mask << 16) | register
    }

    fn temp_src(register: u32, swizzle: [u32; 4]) -> u32 {
        0x8000_0000 | (swizzle_bits(swizzle) << 16) | register
    }

    /// An `input` (`v#`) source token, the `dcl_position` multiplicand variant.
    fn input_src(register: u32, swizzle: [u32; 4]) -> u32 {
        0x1000_0000 | (swizzle_bits(swizzle) << 16) | register
    }

    fn const_src(register: u32, swizzle: [u32; 4]) -> u32 {
        0x2000_0000 | (swizzle_bits(swizzle) << 16) | register
    }

    fn def(register: u32, values: [u32; 4]) -> Vec<u32> {
        let mut words = vec![DEF, 0xA00F_0000 | register];
        words.extend(values);
        words
    }

    /// The `mad oT2.xy, <pair>, cN.<a>, cN.<b>` billboard anchor from the analysis.
    fn anchor(src0: u32, register: u32, multiplier: u32, half: u32) -> Vec<u32> {
        vec![
            MAD,
            output_dest(2, 0x3),
            src0,
            const_src(register, [multiplier; 4]),
            const_src(register, [half; 4]),
        ]
    }

    fn comment_less_program(instructions: &[u32]) -> Vec<u8> {
        let mut bytes = VS_3_0_VERSION_TOKEN.to_le_bytes().to_vec();
        for word in instructions {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        bytes
    }

    fn spare_program() -> Vec<u8> {
        let mut instructions = def(1, [INV_2048_BITS, HALF_BITS, 0, 0]);
        // Reads `c1.x`/`c1.y`, leaving `c1.z`/`c1.w` defined but unread: the spare component.
        instructions.extend(anchor(temp_src(0, [0, 1, 0, 1]), 1, 0, 1));
        instructions.push(END);
        comment_less_program(&instructions)
    }

    fn no_spare_program() -> Vec<u8> {
        let mut instructions = def(1, [INV_2048_BITS, HALF_BITS, 1.0_f32.to_bits(), 0]);
        // Read every component of the anchored register, so the rewrite must insert a `def`.
        instructions.extend(vec![
            ADD,
            temp_dest(1, 0x1),
            temp_src(0, [0, 0, 0, 0]),
            const_src(1, [2, 2, 2, 2]),
        ]);
        instructions.extend(vec![
            ADD,
            temp_dest(2, 0x1),
            temp_src(0, [0, 0, 0, 0]),
            const_src(1, [3, 3, 3, 3]),
        ]);
        instructions.extend(anchor(temp_src(0, [0, 1, 0, 1]), 1, 0, 1));
        instructions.push(END);
        comment_less_program(&instructions)
    }

    fn input_variadic_program() -> Vec<u8> {
        let mut instructions = def(1, [INV_2048_BITS, HALF_BITS, 0, 0]);
        instructions.extend(anchor(input_src(0, [1, 0, 1, 0]), 1, 0, 1));
        instructions.push(END);
        comment_less_program(&instructions)
    }

    fn uniform_program() -> Vec<u8> {
        // No `DEF` at all: both anchored components are uniforms the CPU uploads later.
        let mut instructions = anchor(temp_src(0, [0, 1, 0, 1]), 1, 0, 1);
        instructions.push(END);
        comment_less_program(&instructions)
    }

    #[test]
    fn seam_prefix_is_the_retail_ten_argument_compile_call() {
        let (rva, prefix) = RegionSeam::D3dxCompileShader.retail_spec();
        assert_eq!(rva, 0x0002_2DD4);
        assert_eq!(prefix, &[0xE8, 0x07, 0x4A, 0x67, 0x00]);
        assert!(PATCHED_SEAMS.contains(&RegionSeam::D3dxCompileShader));
        assert!(
            PATCHED_SEAMS.contains(&RegionSeam::D3dxCompileShaderIat),
            "seam 29 covers the pixel wrapper through the shared import slot"
        );
        assert_eq!(PATCHED_SEAMS.len(), 44, "the batch grows to 44 patches");
        assert_eq!(RegionSeam::VARIANTS.len(), 51, "51 catalogued seams");
    }

    #[test]
    fn mad_ot2_xy_with_a_folded_def_reads_the_uploaded_spare_uniform() {
        let program = spare_program();
        match rewrite_compiled_billboard(&program, 8192) {
            D3dxCompileRewrite::Retargeted {
                program: rewritten,
                mechanism,
            } => {
                assert_eq!(
                    mechanism,
                    RewriteMechanism::SpareUniform {
                        register: crate::shader_bytecode::SPARE_UNIFORM_REGISTER,
                        multiplier_component:
                            crate::shader_bytecode::SPARE_UNIFORM_BILLBOARD_SCALE_COMPONENT,
                        half_component:
                            crate::shader_bytecode::SPARE_UNIFORM_BILLBOARD_HALF_COMPONENT,
                    }
                );
                assert_eq!(rewritten.len(), program.len(), "length-preserving retarget");
            }
            other => panic!("expected a spare-uniform retarget, got {other:?}"),
        }
    }

    #[test]
    fn a_program_with_no_in_register_spare_still_uses_the_uploaded_spare_uniform() {
        let program = no_spare_program();
        match rewrite_compiled_billboard(&program, 8192) {
            D3dxCompileRewrite::Retargeted {
                program: rewritten,
                mechanism,
            } => {
                assert!(matches!(mechanism, RewriteMechanism::SpareUniform { .. }));
                assert_eq!(rewritten.len(), program.len(), "no def is inserted");
            }
            other => panic!("expected a spare-uniform retarget, got {other:?}"),
        }
    }

    #[test]
    fn input_register_multiplicand_is_accepted() {
        let program = input_variadic_program();
        assert!(matches!(
            rewrite_compiled_billboard(&program, 8192),
            D3dxCompileRewrite::Retargeted { .. }
        ));
    }

    #[test]
    fn uniform_multiplier_is_forwarded_with_the_concrete_reason() {
        let program = uniform_program();
        assert_eq!(
            rewrite_compiled_billboard(&program, 8192),
            D3dxCompileRewrite::NotApplicable {
                reason: "uniform-1/2048-multiplier",
            }
        );
    }

    #[test]
    fn malformed_program_is_forwarded() {
        assert_eq!(
            rewrite_compiled_billboard(b"\x00\xfe\x03\x00\xff\xff", 8192),
            D3dxCompileRewrite::NotApplicable {
                reason: "malformed",
            }
        );
    }

    #[test]
    fn already_retargeted_program_is_a_no_op() {
        let mut instructions = def(1, [INV_8192_BITS, HALF_BITS, 0, 0]);
        instructions.extend(anchor(temp_src(0, [0, 1, 0, 1]), 1, 0, 1));
        instructions.push(END);
        let program = comment_less_program(&instructions);
        assert_eq!(
            rewrite_compiled_billboard(&program, 8192),
            D3dxCompileRewrite::AlreadyRetargeted
        );
    }

    #[test]
    fn vanilla_profile_is_forwarded() {
        assert_eq!(
            rewrite_compiled_billboard(&spare_program(), 2048),
            D3dxCompileRewrite::NotApplicable {
                reason: "profile-not-scaled",
            }
        );
    }
}
