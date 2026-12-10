#![forbid(unsafe_code)]

//! Method-body relocation with `iced-x86` (`MiamiCenter/Simoder#48`, audit R-05 escalation).
//!
//! The prologue decoder in [`crate::hooks::x86_length`] deliberately stops at prologues. Moving a
//! whole method body (`Override`) needs an audited disassembler, so this module decodes with
//! `iced-x86` and re-encodes the block at its new address, letting the encoder expand a short branch
//! that no longer reaches instead of failing or guessing. A [`RelocOp`] redirects a near branch or
//! replaces a 32-bit immediate before re-encoding; [`RelocatedBody::source_hash`] lets the installer
//! fail closed if the live bytes changed between authoring and install.

use iced_x86::{
    BlockEncoder, BlockEncoderOptions, Decoder, DecoderOptions, Instruction, InstructionBlock,
    OpKind,
};

use crate::hooks::detour::fnv1a32;

/// One edit applied to the body before it is re-encoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RelocOp {
    /// Offset of the instruction inside the source body.
    pub offset: usize,
    /// The edit to apply.
    pub kind: RelocOpKind,
}

/// What a [`RelocOp`] does to its instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelocOpKind {
    /// Set the instruction's 32-bit immediate (a constant patch).
    ReplaceImm32(u32),
    /// Redirect the instruction's near branch to this absolute address.
    ReplaceTarget(u32),
}

/// Why a body could not be relocated.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BodyRelocError {
    /// The source body produced no instruction.
    #[error("empty method body")]
    Empty,
    /// No instruction starts at an operation's offset.
    #[error("no instruction at body offset {offset:#x}")]
    NoInstruction {
        /// Offset the operation targeted.
        offset: usize,
    },
    /// The operation targets an instruction without the expected operand.
    #[error("instruction at body offset {offset:#x} has no {what}")]
    WrongOperand {
        /// Offset of the instruction.
        offset: usize,
        /// The operand the operation needed.
        what: &'static str,
    },
    /// `iced-x86` could not encode the block.
    #[error("iced-x86 could not encode the relocated body: {0}")]
    Encode(String),
    /// The return jump address overflowed the 32-bit space.
    #[error("relocation overflow")]
    Overflow,
}

/// A method body relocated to `dest_base`, with the integrity hash of its source bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelocatedBody {
    bytes: Vec<u8>,
    source_base: u32,
    dest_base: u32,
    source_len: usize,
    source_hash: u32,
}

impl RelocatedBody {
    /// Relocated instruction bytes, without the jump back.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Original address the bytes were copied from.
    pub fn source_base(&self) -> u32 {
        self.source_base
    }

    /// Destination address the bytes were relocated to.
    pub fn dest_base(&self) -> u32 {
        self.dest_base
    }

    /// Length of the relocated source body.
    pub fn source_len(&self) -> usize {
        self.source_len
    }

    /// FNV-1a hash of the source bytes, for install-time integrity checking.
    pub fn source_hash(&self) -> u32 {
        self.source_hash
    }

    /// Length of the relocated bytes.
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    /// Whether the relocated body is empty.
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    /// Append the `E9 rel32` back to `source_base + source_len`.
    pub fn with_return_jump(&self) -> Result<Vec<u8>, BodyRelocError> {
        let resume = self
            .source_base
            .checked_add(self.source_len as u32)
            .ok_or(BodyRelocError::Overflow)?;
        let mut out = self.bytes.clone();
        let jump_at = self
            .dest_base
            .checked_add(out.len() as u32)
            .ok_or(BodyRelocError::Overflow)?;
        let displacement = (resume as i64) - ((jump_at as i64) + 5);
        let displacement = i32::try_from(displacement).map_err(|_| BodyRelocError::Overflow)?;
        out.push(0xE9);
        out.extend_from_slice(&displacement.to_le_bytes());
        Ok(out)
    }
}

/// Relocate `source` from `source_base` to `dest_base`, applying `ops` first.
pub fn relocate_body(
    source: &[u8],
    source_base: u32,
    dest_base: u32,
    ops: &[RelocOp],
) -> Result<RelocatedBody, BodyRelocError> {
    let base = u64::from(source_base);
    let mut decoder = Decoder::with_ip(32, source, base, DecoderOptions::NONE);
    let mut instructions = Vec::new();
    while decoder.can_decode() {
        instructions.push(decoder.decode());
    }
    if instructions.is_empty() {
        return Err(BodyRelocError::Empty);
    }

    for op in ops {
        let target_ip = base + op.offset as u64;
        let index = instructions
            .iter()
            .position(|instruction| instruction.ip() == target_ip)
            .ok_or(BodyRelocError::NoInstruction { offset: op.offset })?;
        match op.kind {
            RelocOpKind::ReplaceImm32(value) => {
                if !has_operand(&instructions[index], OpKind::Immediate32) {
                    return Err(BodyRelocError::WrongOperand {
                        offset: op.offset,
                        what: "32-bit immediate",
                    });
                }
                instructions[index].set_immediate32(value);
            }
            RelocOpKind::ReplaceTarget(target) => {
                if !is_near_branch(&instructions[index]) {
                    return Err(BodyRelocError::WrongOperand {
                        offset: op.offset,
                        what: "near branch",
                    });
                }
                instructions[index].set_near_branch32(target);
            }
        }
    }

    let block = InstructionBlock::new(&instructions, u64::from(dest_base));
    let result = BlockEncoder::encode(32, block, BlockEncoderOptions::NONE)
        .map_err(|err| BodyRelocError::Encode(format!("{err:?}")))?;

    Ok(RelocatedBody {
        bytes: result.code_buffer,
        source_base,
        dest_base,
        source_len: source.len(),
        source_hash: fnv1a32(source),
    })
}

fn has_operand(instruction: &Instruction, kind: OpKind) -> bool {
    (0..instruction.op_count()).any(|index| instruction.op_kind(index) == kind)
}

fn is_near_branch(instruction: &Instruction) -> bool {
    (0..instruction.op_count()).any(|index| {
        matches!(
            instruction.op_kind(index),
            OpKind::NearBranch16 | OpKind::NearBranch32 | OpKind::NearBranch64
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode_at(bytes: &[u8], base: u32) -> Vec<Instruction> {
        let mut decoder = Decoder::with_ip(32, bytes, u64::from(base), DecoderOptions::NONE);
        let mut out = Vec::new();
        while decoder.can_decode() {
            out.push(decoder.decode());
        }
        out
    }

    /// `call rel32` from `0x1000` to `0x2000`.
    fn call_to_2000() -> Vec<u8> {
        let site = 0x1000u32;
        let displacement = i32::try_from(0x2000_i64 - (i64::from(site) + 5)).unwrap();
        let mut bytes = vec![0xE8];
        bytes.extend_from_slice(&displacement.to_le_bytes());
        bytes
    }

    #[test]
    fn call_keeps_its_absolute_target_after_relocation() {
        let source = call_to_2000();
        let relocated = relocate_body(&source, 0x1000, 0x5000, &[]).unwrap();
        let decoded = decode_at(relocated.bytes(), 0x5000);
        assert_eq!(decoded[0].near_branch_target(), 0x2000);
    }

    #[test]
    fn short_branch_target_survives_relocation() {
        // je +3: an internal branch (target offset 5 of 7) that moves with the block.
        let source = [0x74, 0x03, 0x90, 0x90, 0x90, 0x90, 0x90];
        let relocated = relocate_body(&source, 0x1000, 0x5000, &[]).unwrap();
        let decoded = decode_at(relocated.bytes(), 0x5000);
        assert_eq!(decoded[0].near_branch_target(), 0x5005);
    }

    #[test]
    fn replace_imm32_patches_the_constant() {
        // push 0x44332211
        let source = [0x68, 0x11, 0x22, 0x33, 0x44];
        let ops = [RelocOp {
            offset: 0,
            kind: RelocOpKind::ReplaceImm32(0xAABB_CCDD),
        }];
        let relocated = relocate_body(&source, 0x1000, 0x5000, &ops).unwrap();
        let decoded = decode_at(relocated.bytes(), 0x5000);
        assert_eq!(decoded[0].immediate32(), 0xAABB_CCDD);
    }

    #[test]
    fn replace_target_redirects_a_branch() {
        let source = call_to_2000();
        let ops = [RelocOp {
            offset: 0,
            kind: RelocOpKind::ReplaceTarget(0x9000),
        }];
        let relocated = relocate_body(&source, 0x1000, 0x5000, &ops).unwrap();
        let decoded = decode_at(relocated.bytes(), 0x5000);
        assert_eq!(decoded[0].near_branch_target(), 0x9000);
    }

    #[test]
    fn return_jump_resumes_after_the_source_body() {
        let source = call_to_2000();
        let relocated = relocate_body(&source, 0x1000, 0x5000, &[]).unwrap();
        let trampoline = relocated.with_return_jump().unwrap();
        let jump_at = trampoline.len() - 5;
        assert_eq!(trampoline[jump_at], 0xE9);
        let displacement = i32::from_le_bytes([
            trampoline[jump_at + 1],
            trampoline[jump_at + 2],
            trampoline[jump_at + 3],
            trampoline[jump_at + 4],
        ]);
        let target = (0x5000i64 + jump_at as i64 + 5 + i64::from(displacement)) as u32;
        assert_eq!(target, 0x1000 + relocated.source_len() as u32);
    }

    #[test]
    fn source_hash_is_the_fnv_digest_of_the_input() {
        let source = call_to_2000();
        let relocated = relocate_body(&source, 0x1000, 0x5000, &[]).unwrap();
        assert_eq!(relocated.source_hash(), fnv1a32(&source));
    }

    #[test]
    fn fails_closed_on_an_empty_body() {
        assert_eq!(
            relocate_body(&[], 0x1000, 0x5000, &[]),
            Err(BodyRelocError::Empty)
        );
    }

    #[test]
    fn fails_closed_on_an_operation_that_is_not_an_instruction_boundary() {
        let source = call_to_2000();
        let ops = [RelocOp {
            offset: 1,
            kind: RelocOpKind::ReplaceImm32(0),
        }];
        assert_eq!(
            relocate_body(&source, 0x1000, 0x5000, &ops),
            Err(BodyRelocError::NoInstruction { offset: 1 })
        );
    }

    #[test]
    fn fails_closed_when_the_operand_does_not_match() {
        let source = call_to_2000();
        // `call` has a near branch, not a 32-bit immediate.
        let ops = [RelocOp {
            offset: 0,
            kind: RelocOpKind::ReplaceImm32(1),
        }];
        assert_eq!(
            relocate_body(&source, 0x1000, 0x5000, &ops),
            Err(BodyRelocError::WrongOperand {
                offset: 0,
                what: "32-bit immediate"
            })
        );
    }
}
