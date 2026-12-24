#![forbid(unsafe_code)]

//! Pixel/vertex shader creation, shader-cache window and D3DX compile seams.

use super::*;

/// Emit `CreatePixelShaderCache` stub replacing `call 004224E0` (5 bytes at `0x00548EBB`).
///
/// Stack on entry: `[esp] = orig_bytecode`, `[esp+4] = out_shader`, `ebx = shader_name_ptr`.
/// `ebx` is the game's 0x150-byte shader-cache record base; its first `0x40` bytes hold the
/// **32-wide-character UTF-16 name** read from the cache stream by the loader's `0x008F1420`
/// helper (the `0x20` WCHAR count is doubled to `0x40` bytes and each 16-bit word is byte-swapped
/// to little-endian), not a 32-byte ASCII buffer. The selector accepts either the UTF-16
/// record form or the ASCII name+NUL.
///
/// The five stolen bytes are a `call`, which neither rotates the stack nor modifies `EFLAGS`, so
/// the retail `0x004224E0` observes the caller's `EFLAGS` and register state at entry. That
/// routine (verified on the exported live `.text`) reads only its two stack arguments and
/// overwrites `EDX` immediately, so it has no register input contract; `EFLAGS`, `EAX`, `ECX`, and
/// `EDX` are still saved and restored so the detour stays invisible to callers that rely on a
/// `call` preserving flags. `EAX` carries the selected bytecode, which replaces the first stack
/// argument; `ESP` returns to its entry value and the entry `EFLAGS` are restored before the
/// original call.
///
/// # Stack balance
///
/// At entry `S = ESP` with `[S] = orig_bytecode`, `[S+4] = out_shader`, `ebx = shader_name`.
/// The stub saves `pushfd`, `push eax`, `push ecx`, `push edx`
/// and keeps **all four** saved words on the stack across the selector; it no longer pops
/// `EFLAGS`/`EAX` before the call. With four saved words the bytecode slot is at
/// `[esp+0x10]` (not `0x0C`): `push dword ptr [esp+0x10]` forwards `orig_bytecode` as the second
/// cdecl argument and `mov [esp+0x10], eax` updates the entry slot after `add esp, 8`. The tail
/// then pops exactly the saved words (`pop edx; pop ecx; pop eax; popfd`) before
/// `call orig_create_ps_va`, so `[esp]` is again `orig_bytecode`-updated, `[esp+4]` is
/// `out_shader`, `ESP` is back at `S`, and `EFLAGS` are the entry flags. The previous ungated
/// form (`pushfd; push eax; pop eax; popfd; push ecx; push edx … pop edx; pop ecx; popfd`)
/// consumed the saved flags at entry but still popped at the tail, so `popfd` popped the
/// `orig_bytecode` slot / shifted `ESP` and the original call returned into garbage (AV
/// the emitted stub).
///
/// # Why this site is profile-gated, not city-gated
///
/// `copyControlMapToHeightMap` is created by the cold shader-cache compile before
/// `activateRegionEnvironment` and `cEcoGame::InitGame` publish the active environment and city
/// scope. A gate on either scalar rejects there, so the cold stub calls
/// `select_pixel_shader_bytecode` **unconditionally**: the selector is the single decision point
/// (it resolves the sole declared/registered custom profile while the active environment is
/// `None`, keeps the original bytecode for a published non-custom scope, and logs a bounded
/// `REGION_SHADER copyControlMap skip reason=…`). Installing the neutral 4-tap RG-decode body at
/// this seam pairs with the RenderScript `s14` `D3DTEXF_POINT` switch; without it the retail stock
/// body samples the control map nearest-neighbour rather than bilinear.
pub fn emit_create_pixel_shader_stub(
    code: &mut Vec<u8>,
    stub_base_va: u32,
    orig_create_ps_va: u32,
    selector_fn_va: u32,
    _gate: GateAddresses,
) {
    // Save EFLAGS, EAX, ECX and EDX for the whole selector call; all four stay on the stack and
    // are popped in reverse order at the tail. No gate: cold compile has no active/city
    // scalar yet; the selector resolves the declared profile or returns the original bytecode.
    code.extend_from_slice(&[0x9C, 0x50, 0x51, 0x52]);
    // push dword ptr [esp+10h]  (orig_bytecode; four saved words + return address on top)
    code.extend_from_slice(&[0xFF, 0x74, 0x24, 0x10]);
    // push ebx                  (shader_name_ptr, the first cdecl argument)
    code.push(0x53);
    // call selector_fn_va
    let sel_call_va = stub_base_va.wrapping_add(code.len() as u32);
    let sel_rel = selector_fn_va.wrapping_sub(sel_call_va.wrapping_add(5)) as i32;
    code.push(0xE8);
    code.extend_from_slice(&sel_rel.to_le_bytes());
    // add esp, 8
    code.extend_from_slice(&[0x83, 0xC4, 0x08]);
    // mov dword ptr [esp+10h], eax  (publish the selected bytecode to the entry stack slot)
    code.extend_from_slice(&[0x89, 0x44, 0x24, 0x10]);
    // pop edx ; pop ecx ; pop eax ; popfd  (exactly the four saved words)
    code.push(0x5A);
    code.push(0x59);
    code.push(0x58);
    code.push(0x9D);
    // orig_call:
    emit_call_rel32(code, stub_base_va, orig_create_ps_va);
}

/// RVA of the vertex-shader device wrapper the compiled-cache vertex stub displaces
/// (`0x004224B0`, which reads device vtable `+0x16C`).
pub const VERTEX_CREATE_WRAPPER_RVA: u32 = 0x0002_24B0;

/// RVA of the stream reader both compiled-shader-cache loaders call before the device create.
///
/// The helper (`0x004F13D0`, live VA `0x008F13D0`) is a `cdecl` three-argument stream read that
/// returns `true` when it read the requested byte count. The vertex loader calls it with
/// `(stream, esi, declared_length)`; the five words those two call sites push between the length
/// load and the displaced device call are what fixes the length's stub-entry displacement.
pub const SHADER_CACHE_LENGTH_READER_RVA: u32 = 0x004F_13D0;

/// Stub-entry displacement of the compiled-cache loader's declared program length.
///
/// The loader reads it at `mov ecx, [esp+1Ch]` (`site - 0x11`) and then pushes the read-call's three
/// arguments and the device call's two arguments (`5 * 4 = 0x14` bytes), so at the seam's entry
/// `ESP = X - 0x14` and the length word is at `[ESP + 0x30]` (the pinned
/// [`SHADER_CACHE_LENGTH_STACK_OFFSET`]).
pub const SHADER_CACHE_LENGTH_STACK_OFFSET: u32 = 0x1C + 5 * 4;

/// Distance from the seam `call` back to the verified loader window start (`mov ecx,[esp+1Ch]`).
pub const SHADER_CACHE_WINDOW_LEAD: u32 = 0x11;

/// Bytes both compiled-shader-cache loaders execute immediately before the patched call.
///
/// Verified in the live image at `RVA 0x0014_8EB6` (pixel) and `RVA 0x0014_B8F6` (vertex):
/// `lea eax,[ebx+40h] ; push eax ; push esi`. `ebx` is the game-owned 32-character program-name
/// record, `esi` the compiled program pointer and `[ebx+40h]` the output shader slot, so the seam
/// entry contract is `[esp] = bytecode`, `[esp+4] = out_shader`, `ebx = name`.
pub(crate) const SHADER_CACHE_LOADER_TAIL: [u8; 5] = [0x8D, 0x43, 0x40, 0x50, 0x56];

/// The `mov ecx,[esp+1Ch] ; push ecx ; push esi ; push edi` read window both loaders share.
pub(crate) const SHADER_CACHE_READ_PREFIX: [u8; 7] = [0x8B, 0x4C, 0x24, 0x1C, 0x51, 0x56, 0x57];

/// Size of the verified 22-byte window: read prefix, stream-read call, loader tail, seam call.
pub const SHADER_CACHE_LENGTH_WINDOW_LEN: usize = 22;

/// Verify one compiled-shader-cache site's read window and return the displaced device wrapper.
///
/// `window` is the twenty-two bytes at `site_va - SHADER_CACHE_WINDOW_LEAD`:
///
/// ```text
/// +0x00  mov ecx,[esp+1Ch]   ; the loader's declared program length
/// +0x04  push ecx ; push esi ; push edi
/// +0x07  call 0x004F13D0     ; stream read(stream, esi, length)
/// +0x0C  lea eax,[ebx+40h] ; push eax ; push esi
/// +0x11  call <device wrapper>   ; the seam's displaced call (site_va)
/// ```
///
/// This is the ABI proof the stub depends on: the declared program length stays at
/// [`SHADER_CACHE_LENGTH_STACK_OFFSET`] from the stub entry, and `[esp]` / `[esp+4]` stay the
/// bytecode pointer and the output shader slot. A loader revision that moves any of those fails the
/// whole installation closed instead of forwarding a wrong stack word to the selector.
///
/// # Errors
///
/// Returns the observed mismatch (prefix bytes, stream-reader target, loader tail or displaced
/// wrapper target) so the installer reports why it refused to patch.
pub fn shader_cache_length_window(
    site_va: u32,
    image_base: u32,
    window: &[u8; SHADER_CACHE_LENGTH_WINDOW_LEN],
    expected_wrapper_rva: u32,
) -> Result<u32, String> {
    let window_va = site_va.wrapping_sub(SHADER_CACHE_WINDOW_LEAD);
    if window[..SHADER_CACHE_READ_PREFIX.len()] != SHADER_CACHE_READ_PREFIX {
        return Err(format!(
            "shader-cache read window at 0x{window_va:08X} does not carry the verified \
             `mov ecx,[esp+1Ch] ; push ecx ; push esi ; push edi` prefix: {:02X?}",
            &window[..SHADER_CACHE_READ_PREFIX.len()]
        ));
    }
    let read_call = SHADER_CACHE_READ_PREFIX.len();
    if window[read_call] != 0xE8 {
        return Err(format!(
            "shader-cache read window at 0x{window_va:08X} does not call the stream reader"
        ));
    }
    let read_rel = i32::from_le_bytes([
        window[read_call + 1],
        window[read_call + 2],
        window[read_call + 3],
        window[read_call + 4],
    ]);
    let read_target = window_va
        .wrapping_add(read_call as u32 + 5)
        .wrapping_add(read_rel as u32);
    let expected_read = image_base.wrapping_add(SHADER_CACHE_LENGTH_READER_RVA);
    if read_target != expected_read {
        return Err(format!(
            "shader-cache read window at 0x{window_va:08X} reads through 0x{read_target:08X}, \
             expected the verified stream reader 0x{expected_read:08X} (RVA \
             0x{SHADER_CACHE_LENGTH_READER_RVA:08X})"
        ));
    }
    let tail = read_call + 5;
    if window[tail..tail + SHADER_CACHE_LOADER_TAIL.len()] != SHADER_CACHE_LOADER_TAIL {
        return Err(format!(
            "shader-cache read window at 0x{window_va:08X} does not carry the verified \
             `lea eax,[ebx+40h] ; push eax ; push esi` loader tail: {:02X?}",
            &window[tail..tail + SHADER_CACHE_LOADER_TAIL.len()]
        ));
    }
    let site = SHADER_CACHE_WINDOW_LEAD as usize;
    if window[site] != 0xE8 {
        return Err(format!(
            "shader-cache call site at 0x{site_va:08X} is not a five-byte `call`"
        ));
    }
    let site_rel = i32::from_le_bytes([
        window[site + 1],
        window[site + 2],
        window[site + 3],
        window[site + 4],
    ]);
    let target = site_va.wrapping_add(5).wrapping_add(site_rel as u32);
    let expected_wrapper = image_base.wrapping_add(expected_wrapper_rva);
    if target != expected_wrapper {
        return Err(format!(
            "shader-cache call site at 0x{site_va:08X} calls 0x{target:08X}, expected the verified \
             device wrapper 0x{expected_wrapper:08X} (RVA 0x{expected_wrapper_rva:08X})"
        ));
    }
    Ok(target)
}

/// Emit the compiled-cache vertex seam's custom-path gate.
///
/// The gate is the profile-armed discipline of the other shader-cache seam with the published-city
/// level added when it exists: the custom branch opens while a non-vanilla profile is armed **and**
/// either no `cEcoGame::InitGame` has published a city environment yet (the cold shader-item load)
/// or the published city environment is the profile's own **or its provisioned region alias** (the
/// same widened accepted set as [`emit_city_gate`], so a declared region's state header opens this
/// seam too). Every failed comparison jumps to the caller's vanilla replay. `EAX`/`EFLAGS` are
/// saved by `pushfd`/`push eax`; the custom branch pops only the saved `EAX` and leaves `EFLAGS` on
/// the stack for
/// [`emit_create_vertex_shader_stub`]'s epilogue, exactly like the shared city gate.
///
/// Returns the `rel8` operand offsets of the four jumps to the vanilla replay (profile inactive,
/// non-`u32` profile id, non-`u32` alias, published city/alias mismatch). The "city context not yet
/// published" and profile-id match jumps are patched internally to the custom label.
pub(crate) fn emit_vertex_shader_cache_gate(code: &mut Vec<u8>, gate: GateAddresses) -> [usize; 4] {
    // pushfd ; push eax
    code.extend_from_slice(&[0x9C, 0x50]);
    // cmp byte ptr [custom_active], 0 ; je vanilla
    code.extend_from_slice(&[0x80, 0x3D]);
    code.extend_from_slice(&gate.custom_active.to_le_bytes());
    code.push(0x00);
    let active_jump = emit_jcc_rel8(code, 0x74);
    // cmp byte ptr [city_environment_known], 0 ; je custom (no InitGame yet)
    code.extend_from_slice(&[0x80, 0x3D]);
    code.extend_from_slice(&gate.city_environment_known.to_le_bytes());
    code.push(0x00);
    let unknown_city_jump = emit_jcc_rel8(code, 0x74);
    // cmp dword ptr [environment+4], 0 ; jne vanilla (u64 id must fit the u32 EGB field)
    code.extend_from_slice(&[0x83, 0x3D]);
    code.extend_from_slice(&gate.environment.wrapping_add(4).to_le_bytes());
    code.push(0x00);
    let high_half_jump = emit_jcc_rel8(code, 0x75);
    // mov eax, [city_environment] ; cmp eax, [environment] ; je custom
    code.push(0xA1);
    code.extend_from_slice(&gate.city_environment.to_le_bytes());
    code.extend_from_slice(&[0x3B, 0x05]);
    code.extend_from_slice(&gate.environment.to_le_bytes());
    let environment_match = emit_jcc_rel8(code, 0x74);
    // cmp dword ptr [alternate_environment+4], 0 ; jne vanilla
    code.extend_from_slice(&[0x83, 0x3D]);
    code.extend_from_slice(&gate.alternate_environment.wrapping_add(4).to_le_bytes());
    code.push(0x00);
    let alternate_high_half_jump = emit_jcc_rel8(code, 0x75);
    // cmp eax, [alternate_environment] ; jne vanilla
    code.extend_from_slice(&[0x3B, 0x05]);
    code.extend_from_slice(&gate.alternate_environment.to_le_bytes());
    let alternate_jump = emit_jcc_rel8(code, 0x75);
    // custom:
    let custom = code.len();
    patch_rel8(code, environment_match, custom);
    patch_rel8(code, unknown_city_jump, custom);
    [
        active_jump,
        high_half_jump,
        alternate_high_half_jump,
        alternate_jump,
    ]
}

/// Emit the compiled vertex-shader cache stub (`CreateVertexShaderCache`, `RVA 0x0014_B8FB`).
///
/// Installed at the vertex twin of the pixel seam, replacing the five-byte
/// `call 0x004224B0`. The two sites have the same verified shape (see
/// [`shader_cache_length_window`]); the vertex seam forwards the loader's **declared program
/// length** as a second selector argument because the vertex revision is identified from its
/// `vs_3_0` bytecode, and it publishes the selected pointer back into the entry bytecode slot.
///
/// Stack on entry: `[esp] = orig_bytecode`, `[esp+4] = out_shader`, `[esp+0x30] = declared program
/// length` ([`SHADER_CACHE_LENGTH_STACK_OFFSET`]; the five read/device argument pushes between the
/// length load and the seam), `ebx = program-name record`.
///
/// The custom branch (`EAX` restored, `EFLAGS` still saved) pushes `(bytecode, length)` for the
/// `cdecl` selector and publishes its return value into the entry `[esp]` slot:
///
/// ```text
/// custom: pop eax ; push ecx ; push edx
///         push [esp+3Ch]   ; declared length (entry [esp+0x30])
///         push [esp+10h]   ; orig_bytecode (entry [esp])
///         call selector
///         add esp, 8
///         mov [esp+0Ch], eax   ; publish into the entry [esp] slot
///         pop edx ; pop ecx ; popfd
/// ```
///
/// Both branches end in exactly one `pushfd`/`popfd` (and one saved `EAX` on the vanilla path), so
/// `ESP` returns to its entry value; the retail wrapper only reads its two stack arguments and
/// overwrites `EAX`, so saving `ECX`/`EDX`/`EFLAGS` keeps the detour transparent.
///
/// The selected buffer is a raw D3D9 token stream (version token first, `END` last): the loader's
/// declared length is only the framing authority the selector validates, and D3D9 derives the
/// program end from the `END` token, so the rewritten buffer may grow (an inserted `def`) without a
/// container length to update. The displaced `0x0042_24B0` wrapper takes no length argument, and
/// the game's declared length is only consumed by the stream read *before* the seam, so the grown
/// program is published as a pointer only. The inserted declaration carries both `1 / side_meters`
/// and the `0.5` offset and both constant operands of the anchored `mad` move to it, so the
/// instruction reads exactly one constant register — `CreateVertexShader` rejects a `vs_3_0`
/// instruction that reads two. The selector re-parses and re-validates the grown stream and
/// publishes it only after that check; an illegal rewrite forwards the retail pointer.
pub fn emit_create_vertex_shader_stub(
    code: &mut Vec<u8>,
    stub_base_va: u32,
    orig_create_vs_va: u32,
    selector_fn_va: u32,
    gate: GateAddresses,
) {
    let vanilla_jumps = emit_vertex_shader_cache_gate(code, gate);
    // custom: pop eax (restore the entry EAX; the saved EFLAGS stays on the stack) ;
    //         push ecx ; push edx
    code.extend_from_slice(&[0x58, 0x51, 0x52]);
    // push dword ptr [esp+3Ch] (the loader's declared program length at entry [esp+0x30])
    code.extend_from_slice(&[0xFF, 0x74, 0x24, 0x3C]);
    // push dword ptr [esp+10h] (the entry bytecode pointer at entry [esp])
    code.extend_from_slice(&[0xFF, 0x74, 0x24, 0x10]);
    // call selector_fn_va (cdecl: bytecode, declared_len)
    emit_call_rel32(code, stub_base_va, selector_fn_va);
    // add esp, 8
    code.extend_from_slice(&[0x83, 0xC4, 0x08]);
    // mov dword ptr [esp+0Ch], eax (publish the selected bytecode to the entry bytecode slot)
    code.extend_from_slice(&[0x89, 0x44, 0x24, 0x0C]);
    // pop edx ; pop ecx ; popfd
    code.extend_from_slice(&[0x5A, 0x59, 0x9D]);
    // jmp orig_call (skip the vanilla pop eax/popfd)
    let jmp_pos = code.len();
    code.extend_from_slice(&[0xEB, 0x00]);
    // vanilla_branch: pop eax ; popfd
    let vanilla_pos = code.len();
    for operand in vanilla_jumps {
        patch_rel8(code, operand, vanilla_pos);
    }
    code.extend_from_slice(&[0x58, 0x9D]);
    // orig_call:
    let orig_pos = code.len();
    code[jmp_pos + 1] = (orig_pos - (jmp_pos + 2)) as u8;
    emit_call_rel32(code, stub_base_va, orig_create_vs_va);
}

/// Retail bytes stolen by [`emit_original_height_sampler_stub`]: the `E8 rel32` call to the
/// 256-column coordinate converter `0x00BF2D60` (5 bytes at `0x007E_FEB9`).
pub const ORIGINAL_HEIGHT_SAMPLER_STOLEN_LEN: usize = 5;

/// Emit the `PointSampleOriginalHeight` coordinate-converter stub replacing
/// `call 00BF2D60` (5 seam bytes at RVA `0x007E_FEB9`, live VA `0x00BE_FEB9`; the next instruction
/// is `mov ecx, [esp+48h]`).
///
/// The stolen instruction is a `call`, so the `E9` site never pushes a return address: on entry
/// `[esp+0]` is the world `Vec3` pointer, `[esp+4]` the column `int` output and `[esp+8]` the row
/// `int` output — exactly the three `cdecl` arguments the retail converter consumes, because it
/// would have seen them at `[esp+4..0Ch]` behind its own return address. Both branches fall
/// through to the retail continuation (`0x007E_FEBE`).
///
/// The retail converter normalises the point by the map half extent and scales it by the shared
/// `255.0f` maximum, i.e. the retail `256 × 256` `0x03E421F0` contract. While the two-level city
/// gate holds the stub calls `coordinates_fn` (the profile-driven
/// [`crate::region_engine::original_height_sample_index`] mapping over the authored `f0_side`-column field) and
/// preserves the entry `EFLAGS` around the Rust helper; every other context replays the retail
/// `call 00BF2D60` — the vanilla and region-map sampler keeps its retail coordinates.
pub fn emit_original_height_sampler_stub(
    code: &mut Vec<u8>,
    stub_base_va: u32,
    retail_coordinates_va: u32,
    coordinates_fn_va: u32,
    gate: GateAddresses,
) {
    let vanilla_jumps = emit_city_gate(code, gate);
    // custom: pop eax ; popfd ; pushfd (EFLAGS are restored after the Rust helper runs)
    code.extend_from_slice(&[0x58, 0x9D, 0x9C]);
    // push dword ptr [esp+0Ch] three times: row, column, point (right-to-left `cdecl` order)
    for _ in 0..3 {
        code.extend_from_slice(&[0xFF, 0x74, 0x24, 0x0C]);
    }
    // call coordinates_fn
    emit_call_rel32(code, stub_base_va, coordinates_fn_va);
    // add esp, 0Ch ; popfd ; jmp done
    code.extend_from_slice(&[0x83, 0xC4, 0x0C, 0x9D]);
    let jmp_operand = code.len() + 1;
    code.extend_from_slice(&[0xEB, 0x00]);
    // vanilla: pop eax ; popfd ; log the retail replay ; call retail_coordinates_va
    let vanilla_pos = code.len();
    for operand in vanilla_jumps {
        patch_rel8(code, operand, vanilla_pos);
    }
    code.extend_from_slice(&[0x58, 0x9D]);
    emit_gate_reject_log(code, gate.city_reject_log);
    emit_call_rel32(code, stub_base_va, retail_coordinates_va);
    // done:
    let done_pos = code.len();
    code[jmp_operand] = (done_pos - (jmp_operand + 1)) as u8;
}
/// RVA of the `d3dx9_43!D3DXCompileShader` linker thunk the runtime vertex compiler calls.
///
/// Verified in the exported live `.text` of `SimCity.exe 10.3.6.0`: the five bytes at RVA
/// `0x0042_2DD4` are `E8 07 4A 67 00` (`call` VA `0x00A9_77E0`, i.e. RVA `0x0069_77E0` with the
/// image base at `0x0040_0000`) and that byte sequence occurs exactly once in the whole image,
/// inside the only runtime vertex-compile wrapper (`0x0042_2D60`).
pub const D3DX_COMPILE_THUNK_RVA: u32 = 0x0069_77E0;

/// Distance from the compile call site back to the first of the ten verified argument pushes.
pub const D3DX_COMPILE_WINDOW_LEAD: u32 = 0x21;

/// Size of the verified read window: ten argument pushes plus the five-byte `call`.
pub const D3DX_COMPILE_WINDOW_LEN: usize = 0x26;

/// Number of `__stdcall` stack arguments of `D3DXCompileShader` (`9 * 4 + 4 = 0x28` bytes).
///
/// `d3dx9shader.h` declares ten parameters — `pSrcData, SrcDataLen, pDefines, pInclude,
/// pFunctionName, pProfile, Flags, ppShader, ppErrorMsgs, ppConstantTable` — and the wrapper pushes
/// all ten right-to-left. It is **not** nine arguments: the retail sequence pushes the two output
/// pointers, `ppShader`, the flags, the profile (`"vs_3_0"`), the entry name, a null `pInclude`, the
/// macro table, the source length and the source pointer, then immediately tests `EAX` with no
/// `add esp`, so the callee cleans `0x28`. The task analysis' `9 args / 0x24` reading is wrong; the
/// window below is the byte proof of the ten-argument frame.
pub const D3DX_COMPILE_STACK_BYTES: u32 = 0x28;

/// Stub-entry displacement of the `ppShader` output slot (`[ebp+24h]` under the stub frame).
///
/// The slot is pushed **third**, i.e. it is argument index 7 of the ten-argument frame, the third
/// push from the last. With the stub's `push ebp; mov ebp, esp` frame it is at
/// `[ebp + 8 + 7 * 4] = [ebp + 0x24]`.
pub const D3DX_COMPILE_PPSHADER_SLOT: u8 = 0x24;

/// The ten argument pushes the retail wrapper executes immediately before the compile call.
///
/// `6A 00` `ppConstantTable = NULL`; `6A 00` `ppErrorMsgs = NULL`; `8D 4C 24 14 51`
/// `&ppShader` (the wrapper's own output slot); `8B 4C 24 10 50` `Flags`; `68 C4 F2 DD 00`
/// `pProfile = "vs_3_0"` (`0x00DD_F2C4`); `68 78 A2 CF 00` `pFunctionName` (`0x00CF_A278`);
/// `6A 00` `pInclude = NULL`; `52` `pDefines` (`[0x00E5_2DF0]`); `50` `SrcDataLen`; `51` `pSrcData`.
pub(crate) const D3DX_COMPILE_PUSHES: [u8; D3DX_COMPILE_WINDOW_LEAD as usize] = [
    0x6A, 0x00, 0x6A, 0x00, 0x8D, 0x4C, 0x24, 0x14, 0x51, 0x8B, 0x4C, 0x24, 0x10, 0x50, 0x8B, 0x44,
    0x24, 0x18, 0x68, 0xC4, 0xF2, 0xDD, 0x00, 0x68, 0x78, 0xA2, 0xCF, 0x00, 0x6A, 0x00, 0x52, 0x50,
    0x51,
];

/// Verify the D3DX compile site's read window and return the detached `D3DXCompileShader` callee.
///
/// `window` is the [`D3DX_COMPILE_WINDOW_LEN`] bytes at `site_va - D3DX_COMPILE_WINDOW_LEAD`:
///
/// ```text
/// +0x00  push 0 ; push 0            ; ppConstantTable, ppErrorMsgs
/// +0x04  lea ecx,[esp+14h] ; push ecx ; mov ecx,[esp+10h] ; push eax
/// +0x0C  mov eax,[esp+18h] ; push 0DDF2C4h ; push 0CFA278h
/// +0x16  push 0 ; push edx ; push eax ; push ecx
/// +0x21  call 0x00A977E0            ; the seam's displaced call (site_va)
/// ```
///
/// This is the ABI proof the stub depends on: the ten-push window proves both the `__stdcall`
/// `0x28` argument count the stub's `ret 0x28` cleans and that the compiler's `ppShader` slot is
/// argument index 7 (`[ebp+0x24]` from the stub frame). A revision that reshapes the frame fails
/// the whole installation closed instead of publishing a buffer into a wrong stack word.
///
/// # Errors
///
/// Returns the observed mismatch (push bytes or call target) so the installer reports why it
/// refused to patch.
pub fn d3dx_compile_window(
    site_va: u32,
    image_base: u32,
    window: &[u8; D3DX_COMPILE_WINDOW_LEN],
) -> Result<u32, String> {
    let window_va = site_va.wrapping_sub(D3DX_COMPILE_WINDOW_LEAD);
    if window[..D3DX_COMPILE_PUSHES.len()] != D3DX_COMPILE_PUSHES {
        return Err(format!(
            "D3DX compile window at 0x{window_va:08X} does not carry the ten verified argument \
             pushes: {:02X?}",
            &window[..D3DX_COMPILE_PUSHES.len()]
        ));
    }
    let site = D3DX_COMPILE_WINDOW_LEAD as usize;
    if window[site] != 0xE8 {
        return Err(format!(
            "D3DX compile call site at 0x{site_va:08X} is not a five-byte `call`"
        ));
    }
    let rel = i32::from_le_bytes([
        window[site + 1],
        window[site + 2],
        window[site + 3],
        window[site + 4],
    ]);
    let target = site_va.wrapping_add(5).wrapping_add(rel as u32);
    let expected = image_base.wrapping_add(D3DX_COMPILE_THUNK_RVA);
    if target != expected {
        return Err(format!(
            "D3DX compile call site at 0x{site_va:08X} calls 0x{target:08X}, expected the verified \
             D3DXCompileShader thunk 0x{expected:08X} (RVA 0x{D3DX_COMPILE_THUNK_RVA:08X})"
        ));
    }
    Ok(target)
}

/// Emit the runtime vertex-compile stub (`D3DXCompileShader`, RVA `0x0042_2DD4`).
///
/// The stub **replaces the callee**: it re-pushes the ten entry arguments as its own
/// `__stdcall` frame and calls the original `D3DXCompileShader` thunk (which cleans those ten
/// words). It then calls the Rust selector **unconditionally** with the compiler's `ppShader` slot
/// address (`[ebp+24h]`) and the call's `HRESULT`, so a failed compile is observable as
/// `reason=compile-failed` instead of being skipped silently. The selector inspects the freshly
/// compiled `ID3DXBuffer` and retargets the grass billboard when armed; it may rewrite the buffer in
/// place or publish a replacement `ID3DXBuffer` into the slot. The stub restores the true `HRESULT`
/// in `EAX`, leaves `EBP` as it found it, and cleans the caller's ten argument words with
/// `ret 28h` so the wrapper observes the same stack state as a direct call.
///
/// Stack on entry: `[esp]` = return address into the wrapper, `[esp+4..=0x28]` = the ten
/// `D3DXCompileShader` arguments (argument 7, `ppShader`, at `[esp+0x20]`).
pub fn emit_d3dx_compile_stub(
    code: &mut Vec<u8>,
    stub_base_va: u32,
    orig_compile_va: u32,
    selector_fn_va: u32,
) {
    // push ebp ; mov ebp, esp — keeps the entry argument words addressable while the original call
    // consumes its own copy of them.
    code.extend_from_slice(&[0x55, 0x8B, 0xEC]);
    // push dword ptr [ebp+2Ch] ... [ebp+08h]: replay the ten-argument __stdcall frame right-to-left.
    for step in 0..10u8 {
        code.extend_from_slice(&[0xFF, 0x75, 0x2C - 4 * step]);
    }
    emit_call_rel32(code, stub_base_va, orig_compile_va);
    // push eax (the compile HRESULT) ; mov eax, [ebp+24h] ; push eax — the selector is called for
    // every attempt, before checking the HRESULT, so a failed compile is still reported.
    code.push(0x50);
    code.extend_from_slice(&[0x8B, 0x45, D3DX_COMPILE_PPSHADER_SLOT]);
    code.push(0x50);
    emit_call_rel32(code, stub_base_va, selector_fn_va);
    // add esp, 4 ; pop eax — drop the `ppShader` argument and restore the compile HRESULT in EAX.
    code.extend_from_slice(&[0x83, 0xC4, 0x04]);
    code.push(0x58);
    // leave ; ret 28h (the ten __stdcall arguments)
    code.push(0xC9);
    let stack_bytes = D3DX_COMPILE_STACK_BYTES as u16;
    code.extend_from_slice(&[0xC2]);
    code.extend_from_slice(&stack_bytes.to_le_bytes());
}
