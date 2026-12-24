#![forbid(unsafe_code)]

//! `Pre` dispatch stub emission.
//!
//! A `Pre` hook cannot be expressed as a Rust `extern "thiscall"` fn with a variable signature, so
//! the installer emits a small machine-code stub at the seam entry instead. The stub saves the
//! caller's state, calls a fixed-signature Rust dispatcher with the seam id, and either resumes the
//! stock body (jump to the trampoline) or returns the refused value with the seam's `ret imm16`.
//! Emission is pure and tested by decoding the bytes back with `iced-x86`.

use crate::hooks::handlers::SeamAbi;

/// The value a denied `Pre` hook returns instead of running the stock body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DenyReturn {
    /// Return no value (`ThiscallVoid`).
    Void,
    /// Return `value` in EAX (`ThiscallEax`).
    Eax(u32),
    /// Return `+0.0` in ST0 (`ThiscallSt0`).
    St0Zero,
}

/// Why a `Pre` stub could not be emitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum StubError {
    /// The seam's calling convention is not verified, so no `ret`/deny value can be encoded.
    #[error("cannot emit a dispatch stub for an unverified ABI")]
    UnverifiedAbi,
    /// A relative displacement does not fit its field.
    #[error("dispatch stub branch displacement overflow")]
    Overflow,
}

/// Emit the `Pre` dispatch stub for one seam.
///
/// `stub_va` is the address the stub is placed at (the trampoline page slot); `dispatcher_va` is the
/// fixed-signature Rust dispatcher; `trampoline_va` resumes the stock body.
pub fn emit_pre_stub(
    seam_id: u32,
    abi: SeamAbi,
    deny: DenyReturn,
    stub_va: u32,
    dispatcher_va: u32,
    trampoline_va: u32,
) -> Result<Vec<u8>, StubError> {
    let stack_args = match abi {
        SeamAbi::ThiscallVoid { stack_args }
        | SeamAbi::ThiscallEax { stack_args }
        | SeamAbi::ThiscallEdxEax { stack_args }
        | SeamAbi::ThiscallSt0 { stack_args }
        | SeamAbi::StdcallEax { stack_args } => stack_args,
        SeamAbi::CdeclF64 | SeamAbi::CdeclVoid { .. } | SeamAbi::Unknown => {
            return Err(StubError::UnverifiedAbi);
        }
    };

    let mut out: Vec<u8> = Vec::with_capacity(40);
    // pushfd; pushad
    out.extend_from_slice(&[0x9C, 0x60]);
    // push <seam_id>
    out.push(0x68);
    out.extend_from_slice(&seam_id.to_le_bytes());
    // call <dispatcher>
    let call_at = out.len() as u32;
    out.push(0xE8);
    let call_rel = i64::from(dispatcher_va) - (i64::from(stub_va) + i64::from(call_at) + 5);
    let call_rel = i32::try_from(call_rel).map_err(|_| StubError::Overflow)?;
    out.extend_from_slice(&call_rel.to_le_bytes());
    // mov [esp+32], eax  (patch the saved-EAX slot of the pushad frame with the verdict)
    out.extend_from_slice(&[0x89, 0x44, 0x24, 0x20]);
    // add esp, 4  (drop the seam id)
    out.extend_from_slice(&[0x83, 0xC4, 0x04]);
    // popad; popfd
    out.extend_from_slice(&[0x61, 0x9D]);
    // test eax, eax
    out.extend_from_slice(&[0x85, 0xC0]);
    // jz .allow (rel8 patched below)
    let jz_at = out.len() as u32;
    out.extend_from_slice(&[0x74, 0x00]);
    // deny path
    match deny {
        DenyReturn::Void => {}
        DenyReturn::Eax(0) => out.extend_from_slice(&[0x31, 0xC0]),
        DenyReturn::Eax(value) => {
            out.push(0xB8);
            out.extend_from_slice(&value.to_le_bytes());
        }
        DenyReturn::St0Zero => out.extend_from_slice(&[0xD9, 0xEE]),
    }
    emit_ret(&mut out, stack_args);
    let allow_offset = out.len() as u32;
    let jz_rel = i64::from(allow_offset) - (i64::from(jz_at) + 2);
    let jz_rel = i8::try_from(jz_rel).map_err(|_| StubError::Overflow)?;
    out[jz_at as usize + 1] = jz_rel as u8;
    // .allow: jmp <trampoline>
    let jmp_at = out.len() as u32;
    out.push(0xE9);
    let jmp_rel = i64::from(trampoline_va) - (i64::from(stub_va) + i64::from(jmp_at) + 5);
    let jmp_rel = i32::try_from(jmp_rel).map_err(|_| StubError::Overflow)?;
    out.extend_from_slice(&jmp_rel.to_le_bytes());
    Ok(out)
}

fn emit_ret(out: &mut Vec<u8>, stack_args: u16) {
    if stack_args == 0 {
        out.push(0xC3);
    } else {
        out.push(0xC2);
        out.extend_from_slice(&stack_args.to_le_bytes());
    }
}

/// Emit the `Post` dispatch stub for one seam.
///
/// The stub first calls the trampoline (running the stock body, whose `ret imm16` pops the caller's
/// arguments), then saves state, asks the dispatcher for the value to return, and `ret`s without
/// popping the arguments again. `ThiscallVoid` only observes; `ThiscallEax` replaces `EAX`.
pub fn emit_post_stub(
    seam_id: u32,
    abi: SeamAbi,
    stub_va: u32,
    dispatcher_va: u32,
    trampoline_va: u32,
) -> Result<Vec<u8>, StubError> {
    let replace_eax = match abi {
        SeamAbi::ThiscallVoid { .. } => false,
        SeamAbi::ThiscallEax { .. } => true,
        // A float/64-bit Post must marshal ST0 or EDX; refuse until a consumer needs it.
        _ => return Err(StubError::UnverifiedAbi),
    };
    let mut out: Vec<u8> = Vec::with_capacity(40);
    // call <trampoline>
    let call_at = out.len() as u32;
    out.push(0xE8);
    let call_rel = i64::from(trampoline_va) - (i64::from(stub_va) + i64::from(call_at) + 5);
    let call_rel = i32::try_from(call_rel).map_err(|_| StubError::Overflow)?;
    out.extend_from_slice(&call_rel.to_le_bytes());
    // pushfd; pushad
    out.extend_from_slice(&[0x9C, 0x60]);
    if replace_eax {
        out.push(0x50); // push eax (the stock result)
    }
    out.push(0x68); // push <seam_id>
    out.extend_from_slice(&seam_id.to_le_bytes());
    let dcall_at = out.len() as u32;
    out.push(0xE8); // call <dispatcher>
    let dcall_rel = i64::from(dispatcher_va) - (i64::from(stub_va) + i64::from(dcall_at) + 5);
    let dcall_rel = i32::try_from(dcall_rel).map_err(|_| StubError::Overflow)?;
    out.extend_from_slice(&dcall_rel.to_le_bytes());
    // add esp, (replace_eax ? 8 : 4)
    out.extend_from_slice(&[0x83, 0xC4, if replace_eax { 0x08 } else { 0x04 }]);
    if replace_eax {
        out.extend_from_slice(&[0x89, 0x44, 0x24, 0x1C]); // mov [esp+28], eax (saved-EAX slot)
    }
    // popad; popfd; ret  (the stock body's ret imm16 already popped the caller's arguments)
    out.extend_from_slice(&[0x61, 0x9D, 0xC3]);
    Ok(out)
}

/// Emit the `Override` routing stub for one seam.
///
/// The stub compares the caller's `this` (`ECX`) against the owned instance: on a match it replaces
/// `ECX` with the private instance and jumps to the relocated body (preserving the caller's flags);
/// otherwise it jumps to the stock trampoline. `relocated_va` is the private copy produced by
/// [`crate::hooks::relocate_body::relocate_body`], `stock_va` the stock trampoline.
pub fn emit_override_route_stub(
    stub_va: u32,
    owner_slot_va: u32,
    grid_slot_va: u32,
    relocated_va: u32,
    stock_va: u32,
) -> Result<Vec<u8>, StubError> {
    let mut out: Vec<u8> = Vec::with_capacity(27);
    out.push(0x9C); // pushfd
    // cmp ecx, dword ptr [owner_slot]
    out.extend_from_slice(&[0x3B, 0x0D]);
    out.extend_from_slice(&owner_slot_va.to_le_bytes());
    // jne .stock (rel8 patched below)
    let jne_at = out.len() as u32;
    out.extend_from_slice(&[0x75, 0x00]);
    out.push(0x9D); // popfd
    // mov ecx, dword ptr [grid_slot]
    out.extend_from_slice(&[0x8B, 0x0D]);
    out.extend_from_slice(&grid_slot_va.to_le_bytes());
    // jmp relocated
    let jmp_relocated_at = out.len() as u32;
    out.push(0xE9);
    let relocated_rel =
        i64::from(relocated_va) - (i64::from(stub_va) + i64::from(jmp_relocated_at) + 5);
    let relocated_rel = i32::try_from(relocated_rel).map_err(|_| StubError::Overflow)?;
    out.extend_from_slice(&relocated_rel.to_le_bytes());
    // .stock: popfd; jmp stock
    let stock_at = out.len() as u32;
    let jne_rel = i64::from(stock_at) - (i64::from(jne_at) + 2);
    out[jne_at as usize + 1] = i8::try_from(jne_rel).map_err(|_| StubError::Overflow)? as u8;
    out.push(0x9D); // popfd
    let jmp_stock_at = out.len() as u32;
    out.push(0xE9);
    let stock_rel = i64::from(stock_va) - (i64::from(stub_va) + i64::from(jmp_stock_at) + 5);
    let stock_rel = i32::try_from(stock_rel).map_err(|_| StubError::Overflow)?;
    out.extend_from_slice(&stock_rel.to_le_bytes());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced_x86::{Decoder, DecoderOptions, FlowControl, Instruction, Mnemonic};

    fn decode(bytes: &[u8], base: u32) -> Vec<Instruction> {
        let mut decoder = Decoder::with_ip(32, bytes, u64::from(base), DecoderOptions::NONE);
        let mut out = Vec::new();
        while decoder.can_decode() {
            out.push(decoder.decode());
        }
        out
    }

    fn near_target(instr: &Instruction) -> u64 {
        instr.near_branch_target()
    }

    #[test]
    fn void_stub_calls_the_dispatcher_and_jumps_to_the_trampoline() {
        let stub = emit_pre_stub(
            7,
            SeamAbi::ThiscallVoid { stack_args: 0 },
            DenyReturn::Void,
            0x3000_0000,
            0x2000_0000,
            0x3000_0100,
        )
        .unwrap();
        // pushfd; pushad; push 7
        assert_eq!(&stub[..2], &[0x9C, 0x60]);
        assert_eq!(stub[2], 0x68);
        assert_eq!(&stub[3..7], &7u32.to_le_bytes());

        let decoded = decode(&stub, 0x3000_0000);
        let call = decoded
            .iter()
            .find(|i| i.mnemonic() == Mnemonic::Call)
            .expect("call dispatcher");
        assert_eq!(near_target(call), 0x2000_0000);

        let jmp = decoded
            .iter()
            .find(|i| i.mnemonic() == Mnemonic::Jmp)
            .expect("jmp trampoline");
        assert_eq!(near_target(jmp), 0x3000_0100);

        let ret = decoded
            .iter()
            .find(|i| i.mnemonic() == Mnemonic::Ret)
            .expect("ret");
        assert_eq!(ret.immediate16(), 0);
    }

    #[test]
    fn eax_deny_returns_the_configured_value_and_pops_the_arguments() {
        let stub = emit_pre_stub(
            9,
            SeamAbi::ThiscallEax { stack_args: 12 },
            DenyReturn::Eax(0),
            0x3000_0000,
            0x2000_0000,
            0x3000_0100,
        )
        .unwrap();
        let decoded = decode(&stub, 0x3000_0000);
        assert!(
            decoded
                .iter()
                .any(|i| i.mnemonic() == Mnemonic::Xor
                    && i.op1_register() == iced_x86::Register::EAX),
            "xor eax,eax sets the refused result"
        );
        let ret = decoded
            .iter()
            .find(|i| i.mnemonic() == Mnemonic::Ret)
            .expect("ret");
        assert_eq!(ret.immediate16(), 12, "ret imm16 pops the stack arguments");
    }

    #[test]
    fn st0_deny_loads_zero() {
        let stub = emit_pre_stub(
            3,
            SeamAbi::ThiscallSt0 { stack_args: 4 },
            DenyReturn::St0Zero,
            0x3000_0000,
            0x2000_0000,
            0x3000_0100,
        )
        .unwrap();
        let decoded = decode(&stub, 0x3000_0000);
        assert!(
            decoded.iter().any(|i| i.mnemonic() == Mnemonic::Fldz),
            "fldz returns +0.0 in ST0"
        );
    }

    #[test]
    fn unverified_abi_is_refused() {
        assert_eq!(
            emit_pre_stub(
                1,
                SeamAbi::Unknown,
                DenyReturn::Void,
                0x3000_0000,
                0x2000_0000,
                0x3000_0100
            ),
            Err(StubError::UnverifiedAbi)
        );
    }

    #[test]
    fn post_eax_stub_calls_the_trampoline_then_the_dispatcher() {
        let stub = emit_post_stub(
            9,
            SeamAbi::ThiscallEax { stack_args: 12 },
            0x3000_0000,
            0x2000_0000,
            0x3000_0100,
        )
        .unwrap();
        let decoded = decode(&stub, 0x3000_0000);
        let calls: Vec<_> = decoded
            .iter()
            .filter(|i| i.mnemonic() == Mnemonic::Call)
            .collect();
        assert_eq!(calls.len(), 2, "trampoline then dispatcher");
        assert_eq!(
            near_target(calls[0]),
            0x3000_0100,
            "first call runs the stock body"
        );
        assert_eq!(
            near_target(calls[1]),
            0x2000_0000,
            "second call runs the Post handler"
        );
        // The replacement is written into the saved-EAX slot and returned with `ret` (no args).
        assert!(
            stub.windows(4).any(|w| w == [0x89, 0x44, 0x24, 0x1C]),
            "mov [esp+28],eax stores the replacement"
        );
        let ret = decoded
            .iter()
            .find(|i| i.mnemonic() == Mnemonic::Ret)
            .expect("ret");
        assert_eq!(
            ret.immediate16(),
            0,
            "the stock body already popped the arguments"
        );
    }

    #[test]
    fn post_void_stub_only_observes() {
        let stub = emit_post_stub(
            7,
            SeamAbi::ThiscallVoid { stack_args: 4 },
            0x3000_0000,
            0x2000_0000,
            0x3000_0100,
        )
        .unwrap();
        assert!(
            !stub.windows(4).any(|w| w == [0x89, 0x44, 0x24, 0x1C]),
            "a void Post does not replace a value"
        );
        let decoded = decode(&stub, 0x3000_0000);
        let ret = decoded
            .iter()
            .find(|i| i.mnemonic() == Mnemonic::Ret)
            .expect("ret");
        assert_eq!(ret.immediate16(), 0);
    }

    #[test]
    fn post_refuses_a_float_result() {
        assert_eq!(
            emit_post_stub(
                3,
                SeamAbi::ThiscallSt0 { stack_args: 4 },
                0x3000_0000,
                0x2000_0000,
                0x3000_0100
            ),
            Err(StubError::UnverifiedAbi)
        );
    }

    #[test]
    fn override_routes_on_this_and_substitutes_the_private_instance() {
        let stub = emit_override_route_stub(
            0x3000_0000,
            0x4000_1000,
            0x4000_2000,
            0x3000_0200,
            0x3000_0300,
        )
        .unwrap();
        let decoded = decode(&stub, 0x3000_0000);

        let cmp = decoded
            .iter()
            .find(|i| i.mnemonic() == Mnemonic::Cmp)
            .expect("cmp ecx, [owner]");
        assert_eq!(cmp.memory_displacement64(), 0x4000_1000);

        let mov = decoded
            .iter()
            .find(|i| i.mnemonic() == Mnemonic::Mov)
            .expect("mov ecx, [grid]");
        assert_eq!(mov.memory_displacement64(), 0x4000_2000);

        let jne = decoded
            .iter()
            .find(|i| i.flow_control() == FlowControl::ConditionalBranch)
            .expect("jne stock");
        // The stock branch starts at the second `popfd; jmp` (offset 21).
        assert_eq!(jne.near_branch_target(), 0x3000_0000 + 21);

        let jmps: Vec<_> = decoded
            .iter()
            .filter(|i| i.mnemonic() == Mnemonic::Jmp)
            .collect();
        assert_eq!(jmps.len(), 2);
        assert_eq!(jmps[0].near_branch_target(), 0x3000_0200, "relocated body");
        assert_eq!(
            jmps[1].near_branch_target(),
            0x3000_0300,
            "stock trampoline"
        );
    }
}
