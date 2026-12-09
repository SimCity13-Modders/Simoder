#![forbid(unsafe_code)]

//! Relocation of a function prologue into a trampoline buffer.
//!
//! A detour steals `min_len` bytes from the function start and jumps to a trampoline. The stolen
//! instructions must keep their meaning at the new address, so every relative branch or call that
//! leaves the copied block has its displacement recomputed against the original virtual address.
//! Anything the decoder cannot prove — unknown opcode, truncated instruction, a short branch that
//! no longer reaches — fails closed and the caller must not install the hook.

use super::x86_length::{DecodeError, instruction_len};

/// Why a prologue could not be relocated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RelocateError {
    /// The prologue could not be measured.
    #[error(transparent)]
    Decode(#[from] DecodeError),
    /// A short branch (`jmp`/`jcc rel8`) no longer reaches its original target.
    #[error("short branch at offset {offset} cannot reach its target from the trampoline")]
    ShortBranchOutOfRange {
        /// Offset of the branch inside the prologue.
        offset: usize,
    },
    /// A relocation arithmetic overflowed the 32-bit address space.
    #[error("relocation overflow at offset {offset}")]
    Overflow {
        /// Offset of the relocated instruction.
        offset: usize,
    },
}

/// A prologue copied out of the original function, with branch fixups applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelocatedPrologue {
    bytes: Vec<u8>,
    stolen_len: usize,
    source_base: u32,
    dest_base: u32,
}

impl RelocatedPrologue {
    /// Relocated instruction bytes, without the jump back.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Number of bytes taken from the original function.
    pub fn stolen_len(&self) -> usize {
        self.stolen_len
    }

    /// Original function address the bytes were copied from.
    pub fn source_base(&self) -> u32 {
        self.source_base
    }

    /// Trampoline address the bytes were copied to.
    pub fn dest_base(&self) -> u32 {
        self.dest_base
    }

    /// Address execution must resume at after the relocated prologue.
    pub fn resume_address(&self) -> Option<u32> {
        self.source_base.checked_add(self.stolen_len as u32)
    }

    /// Build the full trampoline body: the relocated prologue followed by a jump back to
    /// `source_base + stolen_len`.
    ///
    /// The caller places the bytes at [`Self::dest_base`]; the appended `E9 rel32` is computed for
    /// exactly that address.
    pub fn with_return_jump(&self) -> Result<Vec<u8>, RelocateError> {
        let resume = self
            .resume_address()
            .ok_or(RelocateError::Overflow { offset: 0 })?;
        let mut out = self.bytes.clone();
        let jump_at = self
            .dest_base
            .checked_add(out.len() as u32)
            .ok_or(RelocateError::Overflow { offset: out.len() })?;
        let displacement = (resume as i64) - ((jump_at as i64) + 5);
        let displacement =
            i32::try_from(displacement).map_err(|_| RelocateError::Overflow { offset: out.len() })?;
        out.push(0xE9);
        out.extend_from_slice(&displacement.to_le_bytes());
        Ok(out)
    }
}

/// Copy at least `min_len` bytes of the function at `source_base` into a trampoline at `dest_base`.
///
/// The copy always ends on an instruction boundary, so `stolen_len >= min_len` when the function is
/// long enough. Relative branches inside the copied block keep their displacement; branches and
/// calls that leave it are re-based against `dest_base`.
pub fn relocate_prologue(
    source: &[u8],
    source_base: u32,
    dest_base: u32,
    min_len: usize,
) -> Result<RelocatedPrologue, RelocateError> {
    // Measure whole instructions until the stolen window covers `min_len`.
    let mut boundaries = Vec::new();
    let mut total = 0usize;
    while total < min_len.max(1) {
        let length = instruction_len(&source[total..], total)?;
        boundaries.push((total, length));
        total += length;
        if total > 32 {
            return Err(DecodeError::TooLong { offset: 0 }.into());
        }
    }

    let mut bytes = source[..total].to_vec();
    for &(offset, length) in &boundaries {
        let Some(fixup) = relative_branch(&bytes[offset..offset + length]) else {
            continue;
        };
        let next = source_base
            .checked_add(offset as u32)
            .and_then(|value| value.checked_add(length as u32))
            .ok_or(RelocateError::Overflow { offset })?;
        let target = if fixup.is_relative_32 {
            let at = offset + fixup.displacement_at;
            let original = i32::from_le_bytes([
                bytes[at],
                bytes[at + 1],
                bytes[at + 2],
                bytes[at + 3],
            ]);
            i64::from(next) + i64::from(original)
        } else {
            let original = i8::from_le_bytes([bytes[offset + fixup.displacement_at]]);
            i64::from(next) + i64::from(original)
        };
        let inside_block =
            target >= i64::from(source_base) && target < i64::from(source_base) + total as i64;
        if inside_block {
            continue;
        }
        let new_next = i64::from(dest_base) + offset as i64 + length as i64;
        let displacement = target - new_next;
        if fixup.is_relative_32 {
            let value =
                i32::try_from(displacement).map_err(|_| RelocateError::Overflow { offset })?;
            let at = offset + fixup.displacement_at;
            bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
        } else {
            let value = i8::try_from(displacement)
                .map_err(|_| RelocateError::ShortBranchOutOfRange { offset })?;
            bytes[offset + fixup.displacement_at] = value.to_le_bytes()[0];
        }
    }

    Ok(RelocatedPrologue {
        bytes,
        stolen_len: total,
        source_base,
        dest_base,
    })
}

/// Where a relative branch stores its displacement.
struct RelativeBranch {
    displacement_at: usize,
    is_relative_32: bool,
}

/// Return the displacement location when `instruction` is a relative branch or call.
fn relative_branch(instruction: &[u8]) -> Option<RelativeBranch> {
    let mut cursor = 0;
    while cursor < instruction.len()
        && matches!(
            instruction[cursor],
            0x66 | 0x67 | 0xF0 | 0xF2 | 0xF3 | 0x2E | 0x36 | 0x3E | 0x26 | 0x64 | 0x65
        )
    {
        cursor += 1;
    }
    let opcode = *instruction.get(cursor)?;
    match opcode {
        0xE8 | 0xE9 => Some(RelativeBranch {
            displacement_at: cursor + 1,
            is_relative_32: true,
        }),
        0xEB | 0x70..=0x7F | 0xE0..=0xE3 => Some(RelativeBranch {
            displacement_at: cursor + 1,
            is_relative_32: false,
        }),
        0x0F => match *instruction.get(cursor + 1)? {
            0x80..=0x8F => Some(RelativeBranch {
                displacement_at: cursor + 2,
                is_relative_32: true,
            }),
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_whole_instructions_until_the_window_is_covered() {
        // push ebp; mov ebp,esp; and esp,-16; sub esp,52
        let source = [0x55, 0x8B, 0xEC, 0x83, 0xE4, 0xF0, 0x83, 0xEC, 0x34];
        let relocated = relocate_prologue(&source, 0x0046_0840, 0x1000_0000, 5).unwrap();
        // 1 + 2 + 3 bytes covers the five-byte window and ends on an instruction boundary.
        assert_eq!(relocated.stolen_len(), 6);
        assert_eq!(relocated.bytes(), &source[..6]);
        assert_eq!(relocated.resume_address(), Some(0x0046_0846));
    }

    #[test]
    fn keeps_branches_that_stay_inside_the_block() {
        // jmp -2 loops back to the first byte: the target stays inside the stolen window.
        let source = [0xEB, 0xFE, 0x90, 0x90];
        let relocated = relocate_prologue(&source, 0x0040_1000, 0x2000_0000, 4).unwrap();
        assert_eq!(relocated.stolen_len(), 4);
        assert_eq!(relocated.bytes(), &source, "an internal branch keeps its displacement");
    }

    #[test]
    fn rebases_calls_that_leave_the_block() {
        // call rel32 to source_base + 0x1000 from a 5-byte instruction at 0x401000.
        let source = [0xE8, 0xFB, 0x0F, 0x00, 0x00];
        let relocated = relocate_prologue(&source, 0x0040_1000, 0x2000_0000, 5).unwrap();
        let displacement = i32::from_le_bytes([
            relocated.bytes()[1],
            relocated.bytes()[2],
            relocated.bytes()[3],
            relocated.bytes()[4],
        ]);
        let target = 0x2000_0000i64 + 5 + i64::from(displacement);
        assert_eq!(target, 0x0040_2000, "call still reaches the same function");
    }

    #[test]
    fn refuses_a_short_branch_that_cannot_reach() {
        // jmp rel8 to +0x1000 is impossible to re-encode as rel8 from the trampoline.
        let source = [0xEB, 0x7F, 0x00];
        let error = relocate_prologue(&source, 0x0040_1000, 0x7000_0000, 2).unwrap_err();
        assert!(matches!(error, RelocateError::ShortBranchOutOfRange { .. }));
    }

    #[test]
    fn refuses_truncated_or_unknown_prologues() {
        assert!(matches!(
            relocate_prologue(&[0xE8, 0x01], 0x0040_1000, 0x2000_0000, 5),
            Err(RelocateError::Decode(DecodeError::Truncated { .. }))
        ));
        assert!(matches!(
            relocate_prologue(&[0xC5, 0xF8, 0x77], 0x0040_1000, 0x2000_0000, 3),
            Err(RelocateError::Decode(DecodeError::UnsupportedOpcode { .. }))
        ));
    }

    #[test]
    fn appends_a_return_jump_to_the_resume_address() {
        let source = [0x55, 0x8B, 0xEC, 0x90, 0x90];
        let relocated = relocate_prologue(&source, 0x0040_1000, 0x2000_0000, 3).unwrap();
        let trampoline = relocated.with_return_jump().unwrap();
        let jump_at = trampoline.len() - 5;
        assert_eq!(trampoline[jump_at], 0xE9);
        let displacement = i32::from_le_bytes([
            trampoline[jump_at + 1],
            trampoline[jump_at + 2],
            trampoline[jump_at + 3],
            trampoline[jump_at + 4],
        ]);
        let dest = 0x2000_0000i64 + jump_at as i64 + 5 + i64::from(displacement);
        assert_eq!(dest as u32, 0x0040_1000 + relocated.stolen_len() as u32);
    }
}
