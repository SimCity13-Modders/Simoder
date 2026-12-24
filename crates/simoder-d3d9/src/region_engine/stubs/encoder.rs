#![forbid(unsafe_code)]

//! Raw x86 encoder primitives: thunks, gate-reject log calls and rel8/rel32 jump emission and patching.

/// Byte length of [`emit_fp_preserving_thunk`].
///
/// Exact 29-byte x86-32 thunk:
/// `push ebp; mov ebp, esp; and esp, -16; sub esp, 512; fxsave [esp]; call rel32; fxrstor [esp]; mov esp, ebp; pop ebp; ret`.
pub const FP_PRESERVING_THUNK_LEN: usize = 29;

/// Emit a 29-byte x86-32 thunk that preserves all SSE (`XMM0..XMM7`, `MXCSR`) and x87 FPU
/// (`ST(0)..ST(7)`, control/status/tag words) state across a zero-argument `cdecl` Rust callback.
///
/// Mid-function stubs (`StampHalf`, `StampWidth`, `StampAlignX/Y`, `EcoGameGrid`, `EcoGameBounds`,
/// `BuildMapBlockingF0Reader`) enter while `SimCity.exe` holds live floating-point values in
/// `XMM0..XMM7` and the x87 stack. `pushad`/`pushfd` save only integer GPRs and `EFLAGS`; on
/// `i686-pc-windows-msvc`, `XMM0..XMM7` are volatile across `cdecl` calls, so invoking a Rust
/// callback directly clobbered live `xmm0` (`1.0f`) / `xmm2` / `xmm7` inside
/// `cTerrainPage::StampTheMaps` on every vanilla `2048 m` city. Wrapping each callback slot in
/// `fxsave [esp]` / `fxrstor [esp]` on a 16-byte-aligned 512-byte stack frame restores the full
/// SIMD + x87 state without changing any stub's byte length or `rel8` branch offsets.
pub fn emit_fp_preserving_thunk(code: &mut Vec<u8>, thunk_va: u32, target_va: u32) {
    let start = code.len();
    // push ebp ; mov ebp, esp ; and esp, -16 ; sub esp, 0x200 ; fxsave [esp]
    code.extend_from_slice(&[
        0x55, 0x89, 0xE5, 0x83, 0xE4, 0xF0, 0x81, 0xEC, 0x00, 0x02, 0x00, 0x00, 0x0F, 0xAE, 0x04,
        0x24,
    ]);
    // call rel32 target_va
    let call_va = thunk_va.wrapping_add((code.len() - start) as u32);
    let rel = target_va.wrapping_sub(call_va.wrapping_add(5)) as i32;
    code.push(0xE8);
    code.extend_from_slice(&rel.to_le_bytes());
    // fxrstor [esp] ; mov esp, ebp ; pop ebp ; ret
    code.extend_from_slice(&[0x0F, 0xAE, 0x0C, 0x24, 0x89, 0xEC, 0x5D, 0xC3]);
    debug_assert_eq!(code.len() - start, FP_PRESERVING_THUNK_LEN);
}

/// Append the production gate-rejection log call:
/// `pushad ; pushfd ; call dword ptr [log_slot] ; popfd ; popad`.
///
/// Emitted on the retail-replay branch only, after the branch restored the entry `EAX`/`EFLAGS`.
/// The logger derives the branch reason from the live gate words (see `crate::region_engine::gate_log`), so the
/// call carries no arguments and the stub stays 10 bytes longer on the replay path. `pushad`/
/// `popfd`/`popad` keep every general-purpose register and the flags intact, and the installed slot
/// points to an [`emit_fp_preserving_thunk`] wrapper so `XMM0..XMM7`, `MXCSR`, and x87 FPU state
/// are preserved as well; the call is stack-neutral.
pub(crate) fn emit_gate_reject_log(code: &mut Vec<u8>, log_slot: u32) {
    code.extend_from_slice(&[0x60, 0x9C, 0xFF, 0x15]);
    code.extend_from_slice(&log_slot.to_le_bytes());
    code.extend_from_slice(&[0x9D, 0x61]);
}

/// Append a `jmp rel8` placeholder and return the operand position for [`patch_rel8`].
pub(crate) fn emit_jmp_rel8(code: &mut Vec<u8>) -> usize {
    code.extend_from_slice(&[0xEB, 0x00]);
    code.len() - 1
}

/// Append a `jcc rel8` placeholder and return the operand position for [`patch_rel8`].
pub(crate) fn emit_jcc_rel8(code: &mut Vec<u8>, condition: u8) -> usize {
    code.extend_from_slice(&[condition, 0x00]);
    code.len() - 1
}

/// Patch one `rel8` operand to jump to `target`.
///
/// Every caller reaches a branch target that is well inside the `rel8` range; the assertion keeps a
/// future stub-body growth from silently wrapping through the `as i8` cast.
pub(crate) fn patch_rel8(code: &mut [u8], operand: usize, target: usize) {
    let rel = target as i64 - (operand as i64 + 1);
    debug_assert!(
        (-128..=127).contains(&rel),
        "rel8 branch {rel} out of range at operand {operand}"
    );
    code[operand] = rel as i8 as u8;
}

/// Append a `0F <condition> rel32` conditional jump and record its operand position for
/// [`patch_rel32`].
///
/// `condition` is the **`0F`-prefixed rel32 second opcode** (`0x84` `je`, `0x85` `jne`, …), not the
/// single-byte rel8 condition code (`0x74`/`0x75`); the two differ by `0x10`. Passing a rel8 code
/// here emits the MMX `0F 74`/`0F 75` (`pcmpeqb`/`pcmpeqw`) opcodes instead of a branch.
pub(crate) fn emit_jcc_rel32(code: &mut Vec<u8>, condition: u8, lazy_jumps: &mut Vec<usize>) {
    lazy_jumps.push(code.len() + 2);
    code.extend_from_slice(&[0x0F, condition, 0, 0, 0, 0]);
}

/// Append a `jmp rel32` placeholder and return the operand position for [`patch_rel32`].
pub(crate) fn emit_jmp_rel32(code: &mut Vec<u8>) -> usize {
    let operand = code.len() + 1;
    code.push(0xE9);
    code.extend_from_slice(&[0, 0, 0, 0]);
    operand
}

/// Patch one `rel32` operand to jump to `target`.
pub(crate) fn patch_rel32(code: &mut [u8], operand: usize, target: usize) {
    let rel = (target as i64 - (operand as i64 + 4)) as i32;
    code[operand..operand + 4].copy_from_slice(&rel.to_le_bytes());
}

/// Append `call rel32` to `target` for a stub emitted at `stub_base_va` plus the current length.
///
/// The stub page is allocated within `rel32` reach of `.text`, so the `E8` encoding of a
/// call-site stub body is the same one retail uses when it calls the detached callee.
pub(crate) fn emit_call_rel32(code: &mut Vec<u8>, stub_base_va: u32, target: u32) {
    let call_va = stub_base_va.wrapping_add(code.len() as u32);
    let rel = target.wrapping_sub(call_va.wrapping_add(5)) as i32;
    code.push(0xE8);
    code.extend_from_slice(&rel.to_le_bytes());
}
