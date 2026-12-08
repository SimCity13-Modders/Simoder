#![forbid(unsafe_code)]

//! Pure x86 machine-code stub emitters for `10.3.6.0` mid-function detours.
//!
//! Kept `#![forbid(unsafe_code)]` and compiled on all targets under `#[cfg(test)]` so every
//! emitted opcode, `EFLAGS` save/restore, and `rel8` jump target is regression-tested on
//! both `x86_64` and `i686-pc-windows-msvc`.

/// Emit `cEcoGame` grid-dimension stub replacing `movq xmm0, [eax]; movq [esi+44Ch], xmm0`
/// (12 bytes at `0x005E8F57`), preserving `EFLAGS` around the branch.
pub fn emit_ecogame_grid_stub(code: &mut Vec<u8>, eco_pair_addr: u32, custom_flag_addr: u32) {
    // pushfd
    code.push(0x9C);
    // cmp byte ptr [custom_flag_addr], 0
    code.extend_from_slice(&[0x80, 0x3D]);
    code.extend_from_slice(&custom_flag_addr.to_le_bytes());
    code.push(0x00);
    // je vanilla_branch (symbolic rel8)
    let je_pos = code.len();
    code.extend_from_slice(&[0x74, 0x00]);
    // custom: popfd ; movq xmm0, qword ptr [eco_pair_addr] ; jmp common
    code.push(0x9D);
    code.extend_from_slice(&[0xF3, 0x0F, 0x7E, 0x05]);
    code.extend_from_slice(&eco_pair_addr.to_le_bytes());
    let jmp_pos = code.len();
    code.extend_from_slice(&[0xEB, 0x00]);
    // vanilla: popfd ; movq xmm0, [eax]
    let vanilla_pos = code.len();
    code[je_pos + 1] = (vanilla_pos - (je_pos + 2)) as u8;
    code.push(0x9D);
    code.extend_from_slice(&[0xF3, 0x0F, 0x7E, 0x00]);
    // common: movq [esi+44Ch], xmm0
    let common_pos = code.len();
    code[jmp_pos + 1] = (common_pos - (jmp_pos + 2)) as u8;
    code.extend_from_slice(&[0x66, 0x0F, 0xD6, 0x86, 0x4C, 0x04, 0x00, 0x00]);
}

/// Emit `BuildMapBlockingGeometry` `0x03E421F0` shift stub replacing `shl ecx, 8; add ecx, [esp+18h]`
/// (7 bytes at `0x00BEFECA`), preserving `EFLAGS` and all general-purpose registers.
pub fn emit_f0_shift_stub(code: &mut Vec<u8>, shift_addr: u32) {
    let mut done_jumps = Vec::with_capacity(4);
    // pushfd
    code.push(0x9C);
    for shift in [8u8, 9, 10, 11] {
        // cmp byte ptr [shift_addr], shift
        code.extend_from_slice(&[0x80, 0x3D]);
        code.extend_from_slice(&shift_addr.to_le_bytes());
        code.push(shift);
        // jne next_branch
        let jne_pos = code.len();
        code.extend_from_slice(&[0x75, 0x00]);
        // popfd ; shl ecx, shift ; jmp done
        code.push(0x9D);
        code.extend_from_slice(&[0xC1, 0xE1, shift]);
        done_jumps.push(code.len());
        code.extend_from_slice(&[0xEB, 0x00]);
        let next_pos = code.len();
        code[jne_pos + 1] = (next_pos - (jne_pos + 2)) as u8;
    }
    // fallback shift 12 (4096x4096): popfd ; shl ecx, 12
    code.push(0x9D);
    code.extend_from_slice(&[0xC1, 0xE1, 0x0C]);
    let done_pos = code.len();
    for jmp_pos in done_jumps {
        code[jmp_pos + 1] = (done_pos - (jmp_pos + 2)) as u8;
    }
    // add ecx, dword ptr [esp+18h]
    code.extend_from_slice(&[0x03, 0x4C, 0x24, 0x18]);
}

/// Emit `cTerrainGfx` `physicsFace` stub replacing `push 0; push 100h` (7 bytes at `0x00BF7BC9`).
pub fn emit_physics_face_stub(code: &mut Vec<u8>, physics_face_addr: u32) {
    code.extend_from_slice(&[0x6A, 0x00]);
    code.extend_from_slice(&[0xFF, 0x35]);
    code.extend_from_slice(&physics_face_addr.to_le_bytes());
}

/// Emit `cTerrainPage::StampTheMaps` `stampWidth` stub replacing `divss xmm0, [esp+50h]`
/// (6 bytes at `0x00C0A6D9`), dividing by `side_meters_addr` when `custom_flag_addr` is set.
pub fn emit_stamp_width_stub(
    code: &mut Vec<u8>,
    side_meters_addr: u32,
    custom_flag_addr: u32,
) {
    // pushfd
    code.push(0x9C);
    // cmp byte ptr [custom_flag_addr], 0
    code.extend_from_slice(&[0x80, 0x3D]);
    code.extend_from_slice(&custom_flag_addr.to_le_bytes());
    code.push(0x00);
    // je vanilla_branch
    let je_pos = code.len();
    code.extend_from_slice(&[0x74, 0x00]);
    // custom: popfd ; divss xmm0, dword ptr [side_meters_addr] ; jmp done
    code.push(0x9D);
    code.extend_from_slice(&[0xF3, 0x0F, 0x5E, 0x05]);
    code.extend_from_slice(&side_meters_addr.to_le_bytes());
    let jmp_pos = code.len();
    code.extend_from_slice(&[0xEB, 0x00]);
    // vanilla: popfd ; divss xmm0, dword ptr [esp+50h]
    let vanilla_pos = code.len();
    code[je_pos + 1] = (vanilla_pos - (je_pos + 2)) as u8;
    code.push(0x9D);
    code.extend_from_slice(&[0xF3, 0x0F, 0x5E, 0x44, 0x24, 0x50]);
    // done:
    let done_pos = code.len();
    code[jmp_pos + 1] = (done_pos - (jmp_pos + 2)) as u8;
}

/// Emit `CreatePixelShaderCache` stub replacing `call 004224E0` (5 bytes at `0x00548EBB`).
///
/// Stack on entry: `[esp] = orig_bytecode`, `[esp+4] = out_shader`, `ebx = shader_name_ptr`.
///
/// The five stolen bytes are a `call`, which neither rotates the stack nor modifies `EFLAGS`, so
/// the retail `0x004224E0` observes the caller's `EFLAGS` and register state at entry. That
/// routine (verified on the exported live `.text`) reads only its two stack arguments and
/// overwrites `EDX` immediately, so it has no register input contract; `EFLAGS`, `ECX`, and
/// `EDX` are still saved and restored so the detour stays invisible to callers that rely on a
/// `call` preserving flags. `EAX` carries the selected bytecode, which replaces the first stack
/// argument when the custom flag is set; `ESP` returns to its entry value on both branches.
pub fn emit_create_pixel_shader_stub(
    code: &mut Vec<u8>,
    stub_base_va: u32,
    orig_create_ps_va: u32,
    selector_fn_va: u32,
    custom_flag_addr: u32,
) {
    // pushfd
    code.push(0x9C);
    // cmp byte ptr [custom_flag_addr], 0
    code.extend_from_slice(&[0x80, 0x3D]);
    code.extend_from_slice(&custom_flag_addr.to_le_bytes());
    code.push(0x00);
    // je vanilla_branch
    let je_pos = code.len();
    code.extend_from_slice(&[0x74, 0x00]);
    // push ecx ; push edx  (volatiles clobbered by the selector call)
    code.push(0x51);
    code.push(0x52);
    // push dword ptr [esp+0Ch]  (orig_bytecode; three words now sit above it)
    code.extend_from_slice(&[0xFF, 0x74, 0x24, 0x0C]);
    // push ebx                  (shader_name_ptr, the first cdecl argument)
    code.push(0x53);
    // call selector_fn_va
    let sel_call_va = stub_base_va.wrapping_add(code.len() as u32);
    let sel_rel = selector_fn_va.wrapping_sub(sel_call_va.wrapping_add(5)) as i32;
    code.push(0xE8);
    code.extend_from_slice(&sel_rel.to_le_bytes());
    // add esp, 8
    code.extend_from_slice(&[0x83, 0xC4, 0x08]);
    // mov dword ptr [esp+0Ch], eax  (publish the selected bytecode to the entry stack slot)
    code.extend_from_slice(&[0x89, 0x44, 0x24, 0x0C]);
    // pop edx ; pop ecx ; popfd
    code.push(0x5A);
    code.push(0x59);
    code.push(0x9D);
    // jmp orig_call (skip the vanilla popfd)
    let jmp_pos = code.len();
    code.extend_from_slice(&[0xEB, 0x00]);
    // vanilla_branch: popfd
    let vanilla_pos = code.len();
    code[je_pos + 1] = (vanilla_pos - (je_pos + 2)) as u8;
    code.push(0x9D);
    // orig_call:
    let orig_pos = code.len();
    code[jmp_pos + 1] = (orig_pos - (jmp_pos + 2)) as u8;
    let ps_call_va = stub_base_va.wrapping_add(code.len() as u32);
    let ps_rel = orig_create_ps_va.wrapping_sub(ps_call_va.wrapping_add(5)) as i32;
    code.push(0xE8);
    code.extend_from_slice(&ps_rel.to_le_bytes());
}
