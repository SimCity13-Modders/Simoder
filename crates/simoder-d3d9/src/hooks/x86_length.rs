#![forbid(unsafe_code)]

//! Bounded 32-bit x86 instruction-length decoding for hook prologues.
//!
//! This is deliberately *not* a disassembler. It answers one question — where does the next
//! instruction start — for the opcode classes that appear in the qualified `10.3.6.0` prologues
//! and in ordinary MSVC function prologues, and it **fails closed** on everything else. A hook that
//! cannot prove instruction boundaries must not be installed, because copying or jumping into the
//! middle of an instruction corrupts the game.
//!
//! The supported surface is the legacy prefix set, the one-byte map, ModRM/SIB/displacement, and
//! the immediates of the documented opcode groups. VEX/EVEX, three-byte maps, and any opcode outside
//! the table return [`DecodeError::UnsupportedOpcode`] instead of a guess.
//!
//! # Escalation threshold
//!
//! This table exists to cover function *prologues* — the seam entries a `Pre`/`Post` detour
//! relocates. If a hook must relocate an arbitrary method *body*, stop extending this table and
//! switch the decoder to an audited disassembler (`iced-x86`): hand-extending it past the prologue
//! surface trades proven coverage for guessed coverage.

/// Why an instruction could not be measured.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum DecodeError {
    /// The buffer ended before the instruction did.
    #[error("truncated instruction at offset {offset}")]
    Truncated {
        /// Offset of the instruction start.
        offset: usize,
    },
    /// The opcode is outside the supported table.
    #[error("unsupported opcode 0x{opcode:02X} at offset {offset}")]
    UnsupportedOpcode {
        /// First opcode byte.
        opcode: u8,
        /// Offset of the instruction start.
        offset: usize,
    },
    /// The instruction exceeds the architectural 15-byte limit.
    #[error("instruction at offset {offset} exceeds 15 bytes")]
    TooLong {
        /// Offset of the instruction start.
        offset: usize,
    },
}

/// One decoded instruction: its offset and total length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodedInstruction {
    /// Offset from the start of the decoded buffer.
    pub offset: usize,
    /// Total instruction length in bytes.
    pub length: usize,
}

/// Maximum instruction length on x86.
const MAX_INSTRUCTION_LEN: usize = 15;

/// Decode every complete instruction in `bytes`.
///
/// Returns one [`DecodedInstruction`] per instruction; a trailing partial instruction is reported as
/// [`DecodeError::Truncated`] rather than silently dropped, so a caller can fail closed.
pub fn decode_all(bytes: &[u8]) -> Result<Vec<DecodedInstruction>, DecodeError> {
    let mut out = Vec::new();
    let mut offset = 0;
    while offset < bytes.len() {
        let length = instruction_len(&bytes[offset..], offset)?;
        out.push(DecodedInstruction { offset, length });
        offset += length;
    }
    Ok(out)
}

/// Total length of the first `count` instructions, or the error that prevented measuring them.
pub fn block_len(bytes: &[u8], count: usize) -> Result<usize, DecodeError> {
    let mut offset = 0;
    for _ in 0..count {
        let length = instruction_len(&bytes[offset..], offset)?;
        offset += length;
    }
    Ok(offset)
}

/// Length of the instruction starting at `bytes[0]`.
///
/// `base` is the offset of `bytes[0]` inside the caller's buffer, used only in error messages.
pub fn instruction_len(bytes: &[u8], base: usize) -> Result<usize, DecodeError> {
    let mut cursor = 0usize;
    let mut operand_size_16 = false;
    let mut address_size_16 = false;

    // Legacy prefixes (repeatable, architectural maximum 15 bytes total).
    loop {
        let byte = *bytes
            .get(cursor)
            .ok_or(DecodeError::Truncated { offset: base })?;
        match byte {
            0x66 => operand_size_16 = true,
            0x67 => address_size_16 = true,
            // Lock, rep/repe/repne, and the segment overrides.
            0xF0 | 0xF2 | 0xF3 | 0x2E | 0x36 | 0x3E | 0x26 | 0x64 | 0x65 => {}
            _ => break,
        }
        cursor += 1;
        if cursor >= MAX_INSTRUCTION_LEN {
            return Err(DecodeError::TooLong { offset: base });
        }
    }

    let opcode = *bytes
        .get(cursor)
        .ok_or(DecodeError::Truncated { offset: base })?;
    cursor += 1;

    // Two-byte map (0F xx).
    let (opcode, two_byte) = if opcode == 0x0F {
        let second = *bytes
            .get(cursor)
            .ok_or(DecodeError::Truncated { offset: base })?;
        cursor += 1;
        (second, true)
    } else {
        (opcode, false)
    };

    let imm16 = |value: usize| if operand_size_16 { value / 2 } else { value };

    let mut has_modrm = false;
    let mut immediate = 0usize;

    if two_byte {
        match opcode {
            // jcc rel32.
            0x80..=0x8F => immediate = 4,
            // SSE moves and conversions with ModRM.
            0x10 | 0x11 | 0x28 | 0x29 | 0x2A | 0x2C | 0x2D | 0x2E | 0x2F | 0x51 | 0x54 | 0x55
            | 0x56 | 0x57 | 0x58 | 0x59 | 0x5A | 0x5C | 0x5D | 0x5E | 0x6E | 0x6F | 0x7E | 0x7F
            | 0xD6 | 0xD7 | 0xAF | 0xB6 | 0xB7 | 0xBE | 0xBF | 0xC2 | 0xC6 => has_modrm = true,
            // cmovcc, setcc, bt/bts/btr/btc and the ModRM+imm8 bit-test form.
            0x40..=0x4F | 0x90..=0x9F | 0xA3 | 0xAB | 0xB3 | 0xBB | 0xBA => has_modrm = true,
            // Ud2, fence/pause, endbr, prefetch: no operands.
            0x0B | 0x0D | 0x18 | 0x1E | 0x31 | 0x1F | 0xAE => {}
            _ => {
                return Err(DecodeError::UnsupportedOpcode {
                    opcode,
                    offset: base,
                });
            }
        }
    } else {
        match opcode {
            // inc/dec/push/pop register, nop/xchg eax, string ops, leave, ret, int3, cbw/cwd.
            0x40..=0x5F | 0x90..=0x99 | 0xA4..=0xA7 | 0xAA..=0xAF | 0xC3 | 0xC9 | 0xCC => {}
            // Short jcc and short jmp.
            0x70..=0x7F | 0xEB => immediate = 1,
            // call / jmp rel32.
            0xE8 | 0xE9 => immediate = 4,
            // ModRM + imm8 / imm32 arithmetic groups.
            0x80 => {
                has_modrm = true;
                immediate = 1;
            }
            0x81 => {
                has_modrm = true;
                immediate = imm16(4);
            }
            0x83 => {
                has_modrm = true;
                immediate = 1;
            }
            // Shift/rotate groups with ModRM only.
            0xC0 | 0xC1 | 0xD0 | 0xD1 | 0xD2 | 0xD3 => has_modrm = true,
            0xC6 => {
                has_modrm = true;
                immediate = 1;
            }
            0xC7 => {
                has_modrm = true;
                immediate = imm16(4);
            }
            // imul r, r/m, imm.
            0x69 => {
                has_modrm = true;
                immediate = imm16(4);
            }
            0x6B => {
                has_modrm = true;
                immediate = 1;
            }
            0xB0..=0xB7 => immediate = 1,
            0xB8..=0xBF => immediate = imm16(4),
            // Accumulator short/long forms.
            0x04 | 0x0C | 0x14 | 0x1C | 0x24 | 0x2C | 0x34 | 0x3C => immediate = 1,
            0x05 | 0x0D | 0x15 | 0x1D | 0x25 | 0x2D | 0x35 | 0x3D => immediate = imm16(4),
            0x68 => immediate = imm16(4),
            0x6A => immediate = 1,
            // ModRM-only arithmetic, data movement, and x87 escapes.
            0x00..=0x03
            | 0x08..=0x0B
            | 0x10..=0x13
            | 0x18..=0x1B
            | 0x20..=0x23
            | 0x28..=0x2B
            | 0x30..=0x33
            | 0x38..=0x3B
            | 0x62
            | 0x84..=0x8F
            | 0xD8..=0xDF
            | 0xFE
            | 0xFF => has_modrm = true,
            // moffs forms take an address-sized immediate.
            0xA0..=0xA3 => {
                immediate = if address_size_16 { 2 } else { 4 };
            }
            0xC2 | 0xCA => immediate = 2,
            0xCD | 0xE0..=0xE3 => immediate = 1,
            _ => {
                return Err(DecodeError::UnsupportedOpcode {
                    opcode,
                    offset: base,
                });
            }
        }
    }

    if has_modrm {
        let modrm = *bytes
            .get(cursor)
            .ok_or(DecodeError::Truncated { offset: base })?;
        cursor += 1;
        let mode = modrm >> 6;
        let rm = modrm & 0x07;
        let displacement = if mode == 0b11 {
            0
        } else {
            let mut sib_base_is_disp32 = false;
            if rm == 0b100 {
                let sib = *bytes
                    .get(cursor)
                    .ok_or(DecodeError::Truncated { offset: base })?;
                cursor += 1;
                sib_base_is_disp32 = (sib & 0x07) == 0b101 && mode == 0b00;
            }
            match mode {
                0b00 => usize::from(rm == 0b101 || sib_base_is_disp32) * 4,
                0b01 => 1,
                0b10 => 4,
                _ => 0,
            }
        };
        cursor = cursor
            .checked_add(displacement)
            .ok_or(DecodeError::TooLong { offset: base })?;
    }

    cursor = cursor
        .checked_add(immediate)
        .ok_or(DecodeError::TooLong { offset: base })?;
    if cursor > bytes.len() {
        return Err(DecodeError::Truncated { offset: base });
    }
    if cursor > MAX_INSTRUCTION_LEN {
        return Err(DecodeError::TooLong { offset: base });
    }
    Ok(cursor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walks_the_qualified_retail_prologues() {
        // `cZoningGrid::Init` (`0x0046_0840`): movss, push, push, push, mov.
        let init = [
            0xF3, 0x0F, 0x10, 0x44, 0x24, 0x04, 0x53, 0x56, 0x57, 0x8B, 0xF9,
        ];
        assert_eq!(decode_all(&init).unwrap().len(), 5);
        assert_eq!(block_len(&init, 5).unwrap(), init.len());

        // `cZoningGrid::Shutdown` (`0x0046_08C0`): push, push, mov, push, lea, mov.
        let shutdown = [
            0x53, 0x56, 0x8B, 0xD9, 0x57, 0x8D, 0x73, 0x14, 0xBF, 0x31, 0x00, 0x00, 0x00,
        ];
        assert_eq!(decode_all(&shutdown).unwrap().len(), 6);

        // `cZoningGrid::PointQuery` (`0x0046_05A0`): push ebp, mov ebp,esp, and esp,-16, sub esp,52.
        let point = [0x55, 0x8B, 0xEC, 0x83, 0xE4, 0xF0, 0x83, 0xEC, 0x34];
        assert_eq!(decode_all(&point).unwrap().len(), 4);
        assert_eq!(block_len(&point, 4).unwrap(), point.len());

        // `cZoningGrid::RemoveParcel` (`0x0046_0530`).
        let remove = [
            0x56, 0x8B, 0x74, 0x24, 0x08, 0x8B, 0x46, 0x44, 0x57, 0x85, 0xC0, 0x7C,
        ];
        // The first 11 bytes decode; the trailing `7C` starts a `jcc rel8` whose displacement lies
        // beyond the verified prefix, so the block must fail closed instead of guessing.
        assert_eq!(decode_all(&remove[..11]).unwrap().len(), 5);
        assert_eq!(
            decode_all(&remove).map(|_| ()),
            Err(DecodeError::Truncated { offset: 11 })
        );
    }

    #[test]
    fn rejects_truncated_and_unknown_instructions() {
        assert_eq!(
            instruction_len(&[0xE8, 0x01, 0x02], 0),
            Err(DecodeError::Truncated { offset: 0 })
        );
        // VEX prefix is outside the supported set.
        assert_eq!(
            instruction_len(&[0xC5, 0xF8, 0x77], 0),
            Err(DecodeError::UnsupportedOpcode {
                opcode: 0xC5,
                offset: 0
            })
        );
    }

    #[test]
    fn measures_branches_and_immediates() {
        assert_eq!(instruction_len(&[0xEB, 0x10], 0).unwrap(), 2);
        assert_eq!(instruction_len(&[0xE9, 1, 2, 3, 4], 0).unwrap(), 5);
        assert_eq!(instruction_len(&[0x0F, 0x84, 1, 2, 3, 4], 0).unwrap(), 6);
        assert_eq!(instruction_len(&[0x68, 1, 2, 3, 4], 0).unwrap(), 5);
        assert_eq!(instruction_len(&[0x6A, 0x00], 0).unwrap(), 2);
        assert_eq!(
            instruction_len(&[0xC7, 0x44, 0x24, 0x08, 1, 2, 3, 4], 0).unwrap(),
            8
        );
    }

    #[test]
    fn measures_modrm_sib_and_displacements() {
        // mov eax, [esp+4]: ModRM + SIB + disp8.
        assert_eq!(instruction_len(&[0x8B, 0x44, 0x24, 0x04], 0).unwrap(), 4);
        // mov eax, [eax]: ModRM only.
        assert_eq!(instruction_len(&[0x8B, 0x00], 0).unwrap(), 2);
        // mov eax, [disp32]: ModRM + disp32.
        assert_eq!(instruction_len(&[0x8B, 0x05, 1, 2, 3, 4], 0).unwrap(), 6);
        // mov eax, [esp+sib+disp32].
        assert_eq!(
            instruction_len(&[0x8B, 0x84, 0x8D, 1, 2, 3, 4], 0).unwrap(),
            7
        );
    }

    #[test]
    fn honours_prefixes_and_operand_size() {
        // movss xmm0, [esp+4]: rep prefix + two-byte map + ModRM/SIB/disp8.
        assert_eq!(
            instruction_len(&[0xF3, 0x0F, 0x10, 0x44, 0x24, 0x04], 0).unwrap(),
            6
        );
        // 66 81 C1 imm16 (add cx, imm16) is 2-byte immediate under the 0x66 prefix.
        assert_eq!(instruction_len(&[0x66, 0x81, 0xC1, 1, 2], 0).unwrap(), 5);
    }
}
