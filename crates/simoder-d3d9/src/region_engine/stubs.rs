#![forbid(unsafe_code)]

//! Pure x86 machine-code stub emitters for `10.3.6.0` mid-function detours.
//!
//! Kept `#![forbid(unsafe_code)]` and compiled on all targets under `#[cfg(test)]` so every
//! emitted opcode, `EFLAGS` save/restore, and `rel8` jump target is regression-tested on
//! both `x86_64` and `i686-pc-windows-msvc`.

/// `cEcoGame` environment field used by the instance gate (`[this+0x3D4]`).
///
/// `cEcoGame::Read` stores the EGB environment there (`0x005EDA99`..`0x005EDAA8`) before it calls
/// `cEcoGame::InitGame` (`0x005EDB32`), so every `InitGame` stub sees the environment of the state
/// it is initializing. The custom `CityDimensionProfile` applies only when the active profile's
/// 32-bit environment id matches it; the region game's 128-cell state keeps the retail bytes.
pub const ECO_GAME_ENVIRONMENT_OFFSET: u32 = 0x3D4;

/// Append a `jcc rel32` placeholder and return the operand position for [`patch_rel32`].
fn emit_jcc_rel32(code: &mut Vec<u8>, condition: u8, lazy_jumps: &mut Vec<usize>) {
    lazy_jumps.push(code.len() + 2);
    code.extend_from_slice(&[0x0F, condition, 0, 0, 0, 0]);
}

/// Append a `jmp rel32` placeholder and return the operand position for [`patch_rel32`].
fn emit_jmp_rel32(code: &mut Vec<u8>) -> usize {
    let operand = code.len() + 1;
    code.push(0xE9);
    code.extend_from_slice(&[0, 0, 0, 0]);
    operand
}

/// Patch one `rel32` operand to jump to `target`.
fn patch_rel32(code: &mut [u8], operand: usize, target: usize) {
    let rel = (target as i64 - (operand as i64 + 4)) as i32;
    code[operand..operand + 4].copy_from_slice(&rel.to_le_bytes());
}

/// Emit the shared instance gate used by both `cEcoGame::InitGame` stubs.
///
/// The gate takes the custom branch only when all three conditions hold: the profile's
/// custom-active flag is set, the profile's 64-bit environment id has a zero high half (the EGB
/// field is `u32`), and the low half equals `[esi+0x3D4]` — the environment of the state this
/// `cEcoGame` instance is reading. Every other case jumps to the caller's vanilla replay.
///
/// `EAX` is preserved across the gate (`push eax` first, `pop eax` on both paths) and `EFLAGS`
/// are restored by the single `pushfd` before either branch does work.
fn emit_instance_gate(
    code: &mut Vec<u8>,
    custom_flag_addr: u32,
    environment_addr: u32,
    vanilla_jumps: &mut Vec<usize>,
) {
    code.extend_from_slice(&[0x9C, 0x50]); // pushfd ; push eax
    // cmp byte ptr [custom_flag_addr], 0 ; je vanilla
    code.extend_from_slice(&[0x80, 0x3D]);
    code.extend_from_slice(&custom_flag_addr.to_le_bytes());
    code.push(0x00);
    emit_jcc_rel32(code, 0x84, vanilla_jumps);
    // cmp dword ptr [environment_addr+4], 0 ; jne vanilla (u64 id must fit the u32 EGB field)
    code.extend_from_slice(&[0x83, 0x3D]);
    code.extend_from_slice(&environment_addr.wrapping_add(4).to_le_bytes());
    code.push(0x00);
    emit_jcc_rel32(code, 0x85, vanilla_jumps);
    // mov eax, [esi+3D4h] ; cmp eax, [environment_addr] ; jne vanilla
    code.extend_from_slice(&[0x8B, 0x86]);
    code.extend_from_slice(&ECO_GAME_ENVIRONMENT_OFFSET.to_le_bytes());
    code.extend_from_slice(&[0x3B, 0x05]);
    code.extend_from_slice(&environment_addr.to_le_bytes());
    emit_jcc_rel32(code, 0x85, vanilla_jumps);
}

/// Emit `cEcoGame` grid-dimension stub replacing `movq xmm0, [eax]; movq [esi+44Ch], xmm0`
/// (12 bytes at `0x005E8F57`).
///
/// The custom branch runs only when the instance gate passes (custom profile active **and** the
/// instance's EGB environment matches the profile); it loads `[eco_side, eco_side]` from the
/// profile scalars and stores it. Otherwise the exact retail `movq xmm0, [eax]` is replayed, so
/// the region game keeps the vanilla `128×128` `mMapBounds` pair. `EFLAGS` and `EAX` are preserved
/// on both paths.
pub fn emit_ecogame_grid_stub(
    code: &mut Vec<u8>,
    eco_pair_addr: u32,
    custom_flag_addr: u32,
    environment_addr: u32,
) {
    let mut vanilla_jumps = Vec::new();
    emit_instance_gate(code, custom_flag_addr, environment_addr, &mut vanilla_jumps);
    // custom: pop eax ; popfd ; movq xmm0, qword ptr [eco_pair_addr] ; jmp common
    code.extend_from_slice(&[0x58, 0x9D]);
    code.extend_from_slice(&[0xF3, 0x0F, 0x7E, 0x05]);
    code.extend_from_slice(&eco_pair_addr.to_le_bytes());
    let jmp_operand = emit_jmp_rel32(code);
    // vanilla: pop eax ; popfd ; movq xmm0, qword ptr [eax]
    let vanilla_pos = code.len();
    code.extend_from_slice(&[0x58, 0x9D, 0xF3, 0x0F, 0x7E, 0x00]);
    // common: movq [esi+44Ch], xmm0
    let common_pos = code.len();
    code.extend_from_slice(&[0x66, 0x0F, 0xD6, 0x86, 0x4C, 0x04, 0x00, 0x00]);
    for operand in vanilla_jumps {
        patch_rel32(code, operand, vanilla_pos);
    }
    patch_rel32(code, jmp_operand, common_pos);
}

/// Emit the `cEcoGame` `PlayArea` stub replacing `fld dword ptr [edi]; fstp dword ptr [esi+434h];`
/// `add esp, 0Ch` (11 bytes at `0x005E90C4`).
///
/// The stolen window was verified byte-for-byte in the live `10.3.6.0` image:
/// `D9 07` (2 bytes) / `D9 9E 34 04 00 00` (6 bytes) / `83 C4 0C` (3 bytes); the next instruction
/// at `+0x0B` is `D9 47 04` (`fld [edi+4]`), so the window ends on an instruction boundary and
/// `0x5E90C4` is reached only by falling through the property getter call at `0x5E90BF` inside
/// `cEcoGame::InitGame` (`esi = this` from the prologue).
///
/// `edi` holds the just-populated six-float `PlayArea` mirror at `[esi+41Ch]`; the retail block
/// copies its first float into `[esi+434h]` and `InitGame` then finishes the derived play-cell
/// fields (`+0x438`, `+0x43C`, `+0x440..+0x448`) from that mirror. When the instance gate passes
/// (custom profile active **and** `[esi+0x3D4]` equals the profile environment) the stub rewrites
/// the whole mirror with the profile-derived `[min_x, min_y, min_z, max_x, max_y, max_z]` box from
/// `bounds_addr` and performs the stolen `add esp, 0Ch` itself, so the retail derivation runs on
/// the widened box and yields the profile's play-cell size. Otherwise the vanilla branch replays
/// the retail instructions byte-for-byte (region instance stays `±1024`) and never touches
/// `bounds_addr`.
///
/// Both branches are stack-neutral: one `pushfd`/`push eax` pair is popped exactly once before
/// either branch's work, and the custom branch's `push eax`/`push ecx` are popped before the
/// shared `add esp, 0Ch`. The x87 stack has the same net depth on both paths because the stolen
/// `fld`/`fstp` pair is a net no-op that the custom branch omits entirely.
pub fn emit_ecogame_bounds_stub(
    code: &mut Vec<u8>,
    bounds_addr: u32,
    custom_flag_addr: u32,
    environment_addr: u32,
) {
    /// First float of the derived block the stolen `fstp` used to write.
    const DERIVED_MIN_X: u32 = 0x434;
    /// `cEcoGame` six-float `PlayArea` mirror consumed by the derivation right after the stub.
    const PLAY_AREA_MIRROR: u32 = 0x41C;

    let mut vanilla_jumps = Vec::new();
    emit_instance_gate(code, custom_flag_addr, environment_addr, &mut vanilla_jumps);
    // custom: pop eax (restore the entry EAX) ; popfd ; push eax ; push ecx ; mov ecx, bounds_addr
    code.extend_from_slice(&[0x58, 0x9D, 0x50, 0x51, 0xB9]);
    code.extend_from_slice(&bounds_addr.to_le_bytes());
    for index in 0..6u32 {
        // mov eax, dword ptr [ecx + index*4]
        if index == 0 {
            code.extend_from_slice(&[0x8B, 0x01]);
        } else {
            code.extend_from_slice(&[0x8B, 0x41, (index * 4) as u8]);
        }
        // mov dword ptr [esi + PLAY_AREA_MIRROR + index*4], eax
        code.extend_from_slice(&[0x89, 0x86]);
        code.extend_from_slice(&(PLAY_AREA_MIRROR + index * 4).to_le_bytes());
        if index == 0 {
            // mov dword ptr [esi+434h], eax (the store stolen from the retail block)
            code.extend_from_slice(&[0x89, 0x86]);
            code.extend_from_slice(&DERIVED_MIN_X.to_le_bytes());
        }
    }
    // pop ecx ; pop eax
    code.extend_from_slice(&[0x59, 0x58]);
    let jmp_operand = emit_jmp_rel32(code);
    // vanilla: pop eax ; popfd ; fld dword ptr [edi] ; fstp dword ptr [esi+434h]
    let vanilla_pos = code.len();
    code.extend_from_slice(&[0x58, 0x9D, 0xD9, 0x07]);
    code.extend_from_slice(&[0xD9, 0x9E, 0x34, 0x04, 0x00, 0x00]);
    // common: add esp, 0Ch
    let common_pos = code.len();
    code.extend_from_slice(&[0x83, 0xC4, 0x0C]);
    for operand in vanilla_jumps {
        patch_rel32(code, operand, vanilla_pos);
    }
    patch_rel32(code, jmp_operand, common_pos);
}
/// Emit a caller-capture entry stub (`engine-hook-probe` builds only).
///
/// The installer detours the retail entry to this stub, which records the retail return address
/// from `[esp]` into `caller_record_addr` and then jumps to the Rust observer. Only `EFLAGS` and
/// `EAX` are saved/restored; every other register and the stack are untouched, so the observer
/// and its verified trampoline see the exact retail entry state.
/// # `engine-hook-probe` builds only
///
/// Only the dev-only probe installer emits this stub; the release profile compiles it out.
#[cfg(feature = "engine-hook-probe")]
pub fn emit_caller_capture_stub(
    code: &mut Vec<u8>,
    stub_base_va: u32,
    observer_va: u32,
    caller_record_addr: u32,
) {
    // pushfd ; push eax
    code.extend_from_slice(&[0x9C, 0x50]);
    // mov eax, dword ptr [esp+8] (the retail return address, below pushfd/push eax)
    code.extend_from_slice(&[0x8B, 0x44, 0x24, 0x08]);
    // mov dword ptr [caller_record_addr], eax
    code.push(0xA3);
    code.extend_from_slice(&caller_record_addr.to_le_bytes());
    // pop eax ; popfd
    code.extend_from_slice(&[0x58, 0x9D]);
    // jmp observer_va
    code.push(0xE9);
    let rel = observer_va.wrapping_sub(
        stub_base_va
            .wrapping_add(code.len() as u32)
            .wrapping_add(4),
    );
    code.extend_from_slice(&rel.to_le_bytes());
}

/// Emit one `cEcoGame::Read` conditional-failure marker stub (`engine-hook-probe` builds only).
///
/// The retail instruction at the patched site is a complete 6-byte `0F 8x rel32` conditional jump.
/// The stub re-executes that condition against the still-live `EFLAGS` (the `E9` that entered the
/// stub does not modify them), so the retail control flow is preserved: a taken condition stores
/// `site_id` in `record_addr` and jumps to the original failure epilogue, a not-taken condition
/// jumps back to the instruction after the patch site. `condition` is the original second opcode
/// byte (`0x84` `je`, `0x87` `ja`, `0x8C` `jl`, `0x8D` `jge`).
/// # `engine-hook-probe` builds only
///
/// The stub is only emitted by the dev-only probe installer; the release profile compiles it out.
#[cfg(feature = "engine-hook-probe")]
pub fn emit_read_failure_marker_stub(
    code: &mut Vec<u8>,
    stub_base_va: u32,
    record_addr: u32,
    site_id: u32,
    continue_va: u32,
    failure_va: u32,
    condition: u8,
) {
    // 0F <condition> rel32 -> taken_branch (the branch itself is 6 bytes)
    code.extend_from_slice(&[0x0F, condition, 0x05, 0x00, 0x00, 0x00]);
    // not taken: jmp continue_va (the original instruction after the patched branch)
    code.push(0xE9);
    let continue_rel = continue_va.wrapping_sub(
        stub_base_va
            .wrapping_add(code.len() as u32)
            .wrapping_add(4),
    );
    code.extend_from_slice(&continue_rel.to_le_bytes());
    // taken_branch: mov dword ptr [record_addr], site_id
    code.extend_from_slice(&[0xC7, 0x05]);
    code.extend_from_slice(&record_addr.to_le_bytes());
    code.extend_from_slice(&site_id.to_le_bytes());
    // jmp failure_va (the shared retail failure epilogue)
    code.push(0xE9);
    let failure_rel = failure_va.wrapping_sub(
        stub_base_va
            .wrapping_add(code.len() as u32)
            .wrapping_add(4),
    );
    code.extend_from_slice(&failure_rel.to_le_bytes());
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
