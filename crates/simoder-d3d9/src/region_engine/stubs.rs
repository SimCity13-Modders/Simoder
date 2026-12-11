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

/// Addresses of the shared two-level custom-dimension gate read by the emitted x86 stubs.
///
/// The logical decision has exactly one implementation,
/// [`super::RegionEnvironmentRegistry::is_city_custom_active`]; these four words are the same state
/// it reads, so every gated site consults one predicate instead of a per-site flag:
///
/// - `custom_active`: the profile-level flag byte ([`super::RegionEnvironmentRegistry::is_custom_active`]);
/// - `environment`: the active profile's `environment_id` (`u64`; the high half must be zero
///   because the EGB environment field is a `u32`);
/// - `city_environment`: the EGB environment of the most recently initialized `cEcoGame`
///   (`[cEcoGame+0x3D4]`), published by the shared instance gate on every `cEcoGame::InitGame`;
/// - `city_environment_known`: a one-byte flag that is set once the instance gate has published a
///   real city environment, so a profile id of `0` cannot match the pre-init `0` default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GateAddresses {
    /// `custom_active` flag byte.
    pub custom_active: u32,
    /// Active profile `environment_id` (`u64`).
    pub environment: u32,
    /// Most recently initialized `cEcoGame` EGB environment (`u32`).
    pub city_environment: u32,
    /// One-byte "a `cEcoGame::InitGame` published a city environment" flag.
    pub city_environment_known: u32,
}

/// Append a `jcc rel8` placeholder and return the operand position for [`patch_rel8`].
fn emit_jcc_rel8(code: &mut Vec<u8>, condition: u8) -> usize {
    code.extend_from_slice(&[condition, 0x00]);
    code.len() - 1
}

/// Patch one `rel8` operand to jump to `target`.
///
/// Every caller reaches a branch target that is well inside the `rel8` range; the assertion keeps a
/// future stub-body growth from silently wrapping through the `as i8` cast.
fn patch_rel8(code: &mut [u8], operand: usize, target: usize) {
    let rel = target as i64 - (operand as i64 + 1);
    debug_assert!(
        (-128..=127).contains(&rel),
        "rel8 branch {rel} out of range at operand {operand}"
    );
    code[operand] = rel as i8 as u8;
}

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
/// The gate is also the **single writer** of the city-context level of the two-level
/// custom-dimension decision: before any profile check it publishes
/// `[esi+0x3D4]` (the EGB environment of the state this instance is initializing) into
/// [`GateAddresses::city_environment`] and sets [`GateAddresses::city_environment_known`]. The
/// city instance publishes the city environment and the region game publishes its own authored
/// environment, which is how the process-wide terrain sites tell the two apart without a
/// `cEcoGame` instance of their own.
///
/// The gate then takes the custom branch only when all three conditions hold: the profile's
/// custom-active flag is set, the profile's 64-bit environment id has a zero high half (the EGB
/// field is `u32`), and the low half equals the just-published environment. Every other case jumps
/// to the caller's vanilla replay.
///
/// `EAX` is preserved across the gate (`push eax` first, `pop eax` on both paths) and `EFLAGS`
/// are restored by the single `pushfd` before either branch does work.
fn emit_instance_gate(
    code: &mut Vec<u8>,
    gate: GateAddresses,
    vanilla_jumps: &mut Vec<usize>,
) {
    code.extend_from_slice(&[0x9C, 0x50]); // pushfd ; push eax
    // mov eax, [esi+3D4h] ; mov [city_environment], eax ; mov byte [known], 1
    code.extend_from_slice(&[0x8B, 0x86]);
    code.extend_from_slice(&ECO_GAME_ENVIRONMENT_OFFSET.to_le_bytes());
    code.push(0xA3);
    code.extend_from_slice(&gate.city_environment.to_le_bytes());
    code.extend_from_slice(&[0xC6, 0x05]);
    code.extend_from_slice(&gate.city_environment_known.to_le_bytes());
    code.push(0x01);
    // cmp byte ptr [custom_active], 0 ; je vanilla
    code.extend_from_slice(&[0x80, 0x3D]);
    code.extend_from_slice(&gate.custom_active.to_le_bytes());
    code.push(0x00);
    emit_jcc_rel32(code, 0x84, vanilla_jumps);
    // cmp dword ptr [environment+4], 0 ; jne vanilla (u64 id must fit the u32 EGB field)
    code.extend_from_slice(&[0x83, 0x3D]);
    code.extend_from_slice(&gate.environment.wrapping_add(4).to_le_bytes());
    code.push(0x00);
    emit_jcc_rel32(code, 0x85, vanilla_jumps);
    // cmp eax, [environment] ; jne vanilla
    code.extend_from_slice(&[0x3B, 0x05]);
    code.extend_from_slice(&gate.environment.to_le_bytes());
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
    gate: GateAddresses,
) {
    let mut vanilla_jumps = Vec::new();
    emit_instance_gate(code, gate, &mut vanilla_jumps);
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
    gate: GateAddresses,
) {
    /// First float of the derived block the stolen `fstp` used to write.
    const DERIVED_MIN_X: u32 = 0x434;
    /// `cEcoGame` six-float `PlayArea` mirror consumed by the derivation right after the stub.
    const PLAY_AREA_MIRROR: u32 = 0x41C;

    let mut vanilla_jumps = Vec::new();
    emit_instance_gate(code, gate, &mut vanilla_jumps);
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

/// Append `call rel32` to `target` for a stub emitted at `stub_base_va` plus the current length.
///
/// The stub page is allocated within `rel32` reach of `.text`, so the `E8` encoding of a
/// call-site stub body is the same one retail uses when it calls the detached callee.
fn emit_call_rel32(code: &mut Vec<u8>, stub_base_va: u32, target: u32) {
    let call_va = stub_base_va.wrapping_add(code.len() as u32);
    let rel = target.wrapping_sub(call_va.wrapping_add(5)) as i32;
    code.push(0xE8);
    code.extend_from_slice(&rel.to_le_bytes());
}

/// Emit the original-height (`0x03E421F0`) F0 row-stride stub replacing
/// `shl ecx, 8; add ecx, [esp+18h]` (7 seam bytes at RVA `0x007E_FECA`, live VA `0x00BE_FECA`),
/// preserving `EFLAGS` and all general-purpose registers.
///
/// The containing function is the `PointSampleOriginalHeight` sampler
/// (live VA `0x00BE_FDD0`..`0x00BE_FF53`), not a `BuildMapBlockingGeometry` reader: it obtains its
/// `0x03E421F0` map from the receiver's map table and flattens the converter's
/// `(row, column)` pair to `row << 8 | column` for the retail `256`-column field. While the
/// two-level city gate holds the stub shifts by the profile's
/// [`super::ActiveRegionScalars::f0_shift`] (`log2(f0_side)`, `8..12`), so an authored
/// `f0_side`-column field is addressed with the correct row stride; every other context replays
/// the retail `shl ecx, 8` byte-for-byte, which is what keeps the vanilla and region-map sampler
/// on the retail `256 × 256` field.
pub fn emit_f0_shift_stub(code: &mut Vec<u8>, shift_addr: u32, gate: GateAddresses) {
    let vanilla_jumps = emit_city_gate(code, gate);
    // custom: pop eax ; popfd
    code.extend_from_slice(&[0x58, 0x9D]);
    let mut done_jumps = Vec::with_capacity(5);
    for shift in [8u8, 9, 10, 11] {
        // cmp byte ptr [shift_addr], shift
        code.extend_from_slice(&[0x80, 0x3D]);
        code.extend_from_slice(&shift_addr.to_le_bytes());
        code.push(shift);
        // jne next_branch
        let jne_pos = code.len();
        code.extend_from_slice(&[0x75, 0x00]);
        // shl ecx, shift ; jmp done
        code.extend_from_slice(&[0xC1, 0xE1, shift]);
        done_jumps.push(code.len());
        code.extend_from_slice(&[0xEB, 0x00]);
        let next_pos = code.len();
        code[jne_pos + 1] = (next_pos - (jne_pos + 2)) as u8;
    }
    // fallback shift 12 (4096-column authored field): shl ecx, 12 ; jmp done
    code.extend_from_slice(&[0xC1, 0xE1, 0x0C]);
    done_jumps.push(code.len());
    code.extend_from_slice(&[0xEB, 0x00]);
    // vanilla: pop eax ; popfd ; shl ecx, 8 (the stolen retail instruction)
    let vanilla_pos = code.len();
    for operand in vanilla_jumps {
        patch_rel8(code, operand, vanilla_pos);
    }
    code.extend_from_slice(&[0x58, 0x9D, 0xC1, 0xE1, 0x08]);
    // done: add ecx, dword ptr [esp+18h]
    let done_pos = code.len();
    for jmp_pos in done_jumps {
        code[jmp_pos + 1] = (done_pos - (jmp_pos + 2)) as u8;
    }
    code.extend_from_slice(&[0x03, 0x4C, 0x24, 0x18]);
}

/// Emit `cTerrainGfx` `physicsFace` stub replacing `push 0; push 100h` (7 bytes at `0x00BF7BC9`).
///
/// The stub pushes the process-wide [`super::ActiveRegionScalars::physics_face`] word
/// unconditionally. The site has no per-`cEcoGame` observation and feeds both the Bullet terrain
/// and the `UpdatePhysicsMap` divisors, so the two-level city gate does not apply and the region
/// map view reads the same process-wide value; the site stays in the bootstrap batch.
///
/// This is the *only* site that sizes the physics height raster the caller's
/// `cPhysicsWorld::AddTerrain`/`SCBvhHeightField::Update` pair consumes: `0x00BEC970` stores the
/// side at `[raster+0xC]` and resizes the `u16` field at `[raster+0x14]` to `side² * 2` bytes.
/// `UpdatePhysicsMap` (`0x00BEC1B0`) then derives its two integer strides from that stored side
/// (`physicsFace / ecoSide` and `controlMap4Cpu.width / physicsFace`), so no further city
/// dimension reaches its arithmetic.
pub fn emit_physics_face_stub(code: &mut Vec<u8>, physics_face_addr: u32) {
    code.extend_from_slice(&[0x6A, 0x00]);
    code.extend_from_slice(&[0xFF, 0x35]);
    code.extend_from_slice(&physics_face_addr.to_le_bytes());
}

/// Retail bytes stolen by [`emit_collision_terrain_bounds_stub`]: `add esp, 18h` plus the
/// `lea eax, [esp+28h]` that produces the extents-vector argument of the following
/// `cPhysicsWorld::AddTerrain` call (7 bytes at RVA `0x0028_ABF1`).
pub const COLLISION_TERRAIN_BOUNDS_STOLEN_LEN: usize = 7;

/// Emit the `cPhysicsWorld::AddTerrain` collision-bounds stub replacing
/// `add esp, 18h; lea eax, [esp+28h]` (7 bytes at RVA `0x0028_ABF1`).
///
/// The containing `cGraphicsGame` start path reads two `vec3` terrain-config properties
/// (`0x094C1884` extents, `0x094C1885` centre; retail values `(1024, 1024, 2048)` and
/// `(0, 0, -1024)` from the shared `SimCity_Game.package`) and hands them to
/// `cPhysicsWorld::AddTerrain`, which builds the Bullet height field the cursor, road and RCI
/// placement raycasts hit. The field samples the extents box at `2 × half_extent / faceSize`
/// (the retail `8 m`: `2 × 1024 / 256`), so the retail `±1024 m` box only covers the centre of a
/// widened city and there is no ground to pick or validate against outside it.
///
/// While the two-level city gate holds the stub stores the profile's `side_meters / 2`
/// ([`super::ActiveRegionScalars::half_extent_bits`]) into the extents vector's `x`/`y` slots,
/// which sit at `[esp+0x58]` / `[esp+0x5Ch]` at stub entry and at `[esp+0x40]` / `[esp+0x44]` after
/// the stolen `add esp, 18h`. The shared tail then executes the stolen stack cleanup and `lea`
/// byte-for-byte. The `z` extent
/// and the centre vector stay retail: the vertical play area is the fixed `±1024 m` box, so only
/// the horizontal extents are a city dimension. Every other context — vanilla `2048 m`, the region
/// map view, and a city whose EGB environment is not the active profile — replays only the retail
/// window and writes nothing.
pub fn emit_collision_terrain_bounds_stub(
    code: &mut Vec<u8>,
    half_extent_addr: u32,
    gate: GateAddresses,
) {
    let vanilla_jumps = emit_city_gate(code, gate);
    // custom: pop eax ; popfd ; mov eax, [half_extent_addr] ;
    //         mov [esp+58h], eax ; mov [esp+5Ch], eax ; jmp done
    code.extend_from_slice(&[0x58, 0x9D, 0xA1]);
    code.extend_from_slice(&half_extent_addr.to_le_bytes());
    code.extend_from_slice(&[0x89, 0x44, 0x24, 0x58]);
    code.extend_from_slice(&[0x89, 0x44, 0x24, 0x5C]);
    let jmp_operand = code.len() + 1;
    code.extend_from_slice(&[0xEB, 0x00]);
    // vanilla: pop eax ; popfd
    let vanilla_pos = code.len();
    for operand in vanilla_jumps {
        patch_rel8(code, operand, vanilla_pos);
    }
    code.extend_from_slice(&[0x58, 0x9D]);
    // done: add esp, 18h ; lea eax, [esp+28h] (the stolen retail instructions, shared by both)
    let done_pos = code.len();
    code[jmp_operand] = (done_pos - (jmp_operand + 1)) as u8;
    code.extend_from_slice(&[0x83, 0xC4, 0x18, 0x8D, 0x44, 0x24, 0x28]);
}

/// Append the shared two-level custom-path gate and return the `rel8` operand offsets of its jumps
/// to the vanilla branch.
///
/// The gate is the machine-code form of
/// [`super::RegionEnvironmentRegistry::is_city_custom_active`]:
/// `pushfd ; push eax`, then the profile-level flag, the city-environment-known flag, the profile
/// id high half, and finally the profile id against the published city environment; every failed
/// comparison jumps to the caller's vanilla replay. Both the custom and the vanilla branch of every
/// caller pop the saved `EAX` and `EFLAGS` before doing work whose registers or flags the retail
/// continuation could observe, so the gate is invisible to the surrounding retail code.
fn emit_city_gate(code: &mut Vec<u8>, gate: GateAddresses) -> [usize; 4] {
    // pushfd ; push eax
    code.extend_from_slice(&[0x9C, 0x50]);
    // cmp byte ptr [custom_active], 0 ; je vanilla
    code.extend_from_slice(&[0x80, 0x3D]);
    code.extend_from_slice(&gate.custom_active.to_le_bytes());
    code.push(0x00);
    let active_jump = emit_jcc_rel8(code, 0x74);
    // cmp byte ptr [city_environment_known], 0 ; je vanilla
    code.extend_from_slice(&[0x80, 0x3D]);
    code.extend_from_slice(&gate.city_environment_known.to_le_bytes());
    code.push(0x00);
    let known_jump = emit_jcc_rel8(code, 0x74);
    // cmp dword ptr [environment+4], 0 ; jne vanilla (u64 id must fit the u32 EGB field)
    code.extend_from_slice(&[0x83, 0x3D]);
    code.extend_from_slice(&gate.environment.wrapping_add(4).to_le_bytes());
    code.push(0x00);
    let high_half_jump = emit_jcc_rel8(code, 0x75);
    // mov eax, [city_environment] ; cmp eax, [environment] ; jne vanilla
    code.push(0xA1);
    code.extend_from_slice(&gate.city_environment.to_le_bytes());
    code.extend_from_slice(&[0x3B, 0x05]);
    code.extend_from_slice(&gate.environment.to_le_bytes());
    let environment_jump = emit_jcc_rel8(code, 0x75);
    [active_jump, known_jump, high_half_jump, environment_jump]
}

/// Emit the `cTerrainPage::StampTheMaps` source-width stub replacing
/// `divss xmm0, dword ptr [esp+50h]` (6 bytes at `0x0080_A6D9`; the next instruction is
/// `movss dword ptr [esp+18h], xmm2`).
///
/// The retail instruction normalises the `1.0f` loaded at `0x0080_A6C3` by the page scale
/// (`1 << mip`) to form the width of the source map in page units: the write-back stamps a page
/// only while its normalised coordinate `U` satisfies `U < 1.0` (right edge) and
/// `U + width > 0` (left edge). The width is the full city extent only when the source map is one
/// page wide (retail `2048 m`); with a `side_meters` source map the retail `1 / (1 << mip)` bound
/// rejects every page outside the central `2048 m` page.
///
/// While the two-level city gate holds the stub loads the profile's `side_meters / 2048` word
/// ([`super::ActiveRegionScalars::stamp_cull_width_bits`]) into `xmm0` and then executes the retail
/// divide, so `xmm0` becomes `side_meters / (2048 << mip)` = the city width divided by the actual
/// page size (`4.0` for the `8 km` profile at mip 0) and the accepted set is every page overlapping
/// the city. Every other context replays only the retail divide on the entry `xmm0` (`1.0f`). The
/// retail `1.0f` load at `0x0080_A6C3` stays untouched: its other use is the width-independent
/// `U < 1.0` right-edge rejection, so widening the load would over-stamp pages on the wrong side.
pub fn emit_stamp_width_stub(code: &mut Vec<u8>, cull_width_addr: u32, gate: GateAddresses) {
    let vanilla_jumps = emit_city_gate(code, gate);
    // custom: pop eax ; popfd ; movss xmm0, dword ptr [cull_width_addr] ; jmp done
    code.extend_from_slice(&[0x58, 0x9D, 0xF3, 0x0F, 0x10, 0x05]);
    code.extend_from_slice(&cull_width_addr.to_le_bytes());
    let jmp_operand = code.len() + 1;
    code.extend_from_slice(&[0xEB, 0x00]);
    // vanilla: pop eax ; popfd
    let vanilla_pos = code.len();
    for operand in vanilla_jumps {
        patch_rel8(code, operand, vanilla_pos);
    }
    code.extend_from_slice(&[0x58, 0x9D]);
    // done: divss xmm0, dword ptr [esp+50h] (the stolen retail instruction, shared by both paths)
    let done_pos = code.len();
    code[jmp_operand] = (done_pos - (jmp_operand + 1)) as u8;
    code.extend_from_slice(&[0xF3, 0x0F, 0x5E, 0x44, 0x24, 0x50]);
}

/// Emit the `cTerrainPage::StampTheMaps` half-extent stub replacing
/// `movss xmm7, dword ptr ds:[00D037FCh]` (8 bytes at `0x0080_A68A`; the next instruction is
/// `movaps xmm4, xmm0`).
///
/// The value is the `mPosInRegion - half` lower-left corner of the write-back. While the two-level
/// city gate holds the stub loads the profile's `side_meters / 2` from `half_extent_addr`; every
/// other context replays the retail `1024.0f` cell read with its relocated `retail_disp`.
pub fn emit_stamp_half_stub(
    code: &mut Vec<u8>,
    half_extent_addr: u32,
    retail_disp: u32,
    gate: GateAddresses,
) {
    let vanilla_jumps = emit_city_gate(code, gate);
    // custom: pop eax ; popfd ; movss xmm7, dword ptr [half_extent_addr] ; jmp done
    code.extend_from_slice(&[0x58, 0x9D, 0xF3, 0x0F, 0x10, 0x3D]);
    code.extend_from_slice(&half_extent_addr.to_le_bytes());
    let jmp_operand = code.len() + 1;
    code.extend_from_slice(&[0xEB, 0x00]);
    // vanilla: pop eax ; popfd ; movss xmm7, dword ptr [retail_disp]
    let vanilla_pos = code.len();
    for operand in vanilla_jumps {
        patch_rel8(code, operand, vanilla_pos);
    }
    code.extend_from_slice(&[0x58, 0x9D, 0xF3, 0x0F, 0x10, 0x3D]);
    code.extend_from_slice(&retail_disp.to_le_bytes());
    // done:
    let done_pos = code.len();
    code[jmp_operand] = (done_pos - (jmp_operand + 1)) as u8;
}

/// Emit one `cTerrainPage::StampTheMaps` ortho-align width stub replacing
/// `fld dword ptr ds:[00D23738h]` (6 bytes at `0x0080_A7DF` and `0x0080_A814`).
///
/// Both sites feed the width argument of the two `GetOrthoOffset` (`0x0067_E440`) calls of the
/// write-back. While the two-level city gate holds the stub pushes the profile's `side_meters`
/// from `side_meters_addr`; every other context replays the retail `2048.0f` cell read.
pub fn emit_stamp_align_stub(
    code: &mut Vec<u8>,
    side_meters_addr: u32,
    retail_disp: u32,
    gate: GateAddresses,
) {
    let vanilla_jumps = emit_city_gate(code, gate);
    // custom: pop eax ; popfd ; fld dword ptr [side_meters_addr] ; jmp done
    code.extend_from_slice(&[0x58, 0x9D, 0xD9, 0x05]);
    code.extend_from_slice(&side_meters_addr.to_le_bytes());
    let jmp_operand = code.len() + 1;
    code.extend_from_slice(&[0xEB, 0x00]);
    // vanilla: pop eax ; popfd ; fld dword ptr [retail_disp]
    let vanilla_pos = code.len();
    for operand in vanilla_jumps {
        patch_rel8(code, operand, vanilla_pos);
    }
    code.extend_from_slice(&[0x58, 0x9D, 0xD9, 0x05]);
    code.extend_from_slice(&retail_disp.to_le_bytes());
    // done:
    let done_pos = code.len();
    code[jmp_operand] = (done_pos - (jmp_operand + 1)) as u8;
}

/// Byte offset from the verified terrain bounds `MapBounds` reader (`0x001F_AFC7`) to the
/// two-`int32` property pair copy [`emit_map_bounds_terrain_bounds_stub`] replaces.
///
/// The reader at the seam RVA only obtains the `0x0D4AE7FE` property array; the pair copy two
/// instructions further on is the smallest window that can substitute both values.
pub const MAP_BOUNDS_TERRAIN_BOUNDS_PAIR_OFFSET: u32 = 0x0000_001C;

/// Retail bytes stolen by [`emit_map_bounds_terrain_bounds_stub`]: `mov edx, [eax]` (2) plus
/// `mov [ebp+14Ch], edx` (6).
pub const MAP_BOUNDS_TERRAIN_BOUNDS_STOLEN_LEN: usize = 8;

/// Byte offset from the verified terrain mip-size `MapBounds` reader (`0x002F_179D`) to the
/// two-`int32` property pair copy [`emit_map_bounds_terrain_mip_stub`] replaces.
pub const MAP_BOUNDS_TERRAIN_MIP_PAIR_OFFSET: u32 = 0x0000_001E;

/// Retail bytes stolen by [`emit_map_bounds_terrain_mip_stub`]: `mov ecx,[eax]` (2),
/// `mov edx,[eax+4]` (3), and the two stack stores (4 + 4).
pub const MAP_BOUNDS_TERRAIN_MIP_STOLEN_LEN: usize = 13;

/// Emit the terrain bounds-stage `MapBounds` pair stub replacing
/// `mov edx,[eax] ; mov [ebp+14Ch],edx` (8 bytes at `VA 0x005FAFE3`).
///
/// The retail reader has just returned the script `MapBounds` property (`[esp+3Ch]` points at its
/// `[128,128]` array) and the stage copies the pair into `[ebp+14Ch]`/`[ebp+150h]`. The custom
/// branch stores the profile's `eco_side` (first dword of `pair_addr`) into `[ebp+14Ch]` and leaves
/// `eax = pair_addr - 4`; the untouched retail fall-through then performs `mov eax,[eax+4]` and the
/// store of `[ebp+150h]`, so both slots become the profile's `eco_side`. The vanilla branch replays
/// the stolen bytes byte-for-byte so a region/default build keeps the stock `[128,128]` pair.
pub fn emit_map_bounds_terrain_bounds_stub(
    code: &mut Vec<u8>,
    pair_addr: u32,
    gate: GateAddresses,
) {
    /// `cTerrainGfx`-family field receiving the first `mMapBounds` value.
    const PAIR_FIRST: u32 = 0x0000_014C;

    let vanilla_jumps = emit_city_gate(code, gate);
    // custom: pop eax ; popfd ; mov ecx, [pair_addr] ; mov [ebp+14Ch], ecx ;
    //         mov eax, pair_addr - 4 ; jmp done
    code.extend_from_slice(&[0x58, 0x9D]);
    code.extend_from_slice(&[0x8B, 0x0D]);
    code.extend_from_slice(&pair_addr.to_le_bytes());
    code.extend_from_slice(&[0x89, 0x8D]);
    code.extend_from_slice(&PAIR_FIRST.to_le_bytes());
    code.push(0xB8);
    code.extend_from_slice(&pair_addr.wrapping_sub(4).to_le_bytes());
    let jmp_operand = code.len() + 1;
    code.extend_from_slice(&[0xEB, 0x00]);
    // vanilla: pop eax ; popfd ; mov edx, [eax] ; mov [ebp+14Ch], edx
    let vanilla_pos = code.len();
    for operand in vanilla_jumps {
        patch_rel8(code, operand, vanilla_pos);
    }
    code.extend_from_slice(&[0x58, 0x9D]);
    code.extend_from_slice(&[0x8B, 0x10, 0x89, 0x95]);
    code.extend_from_slice(&PAIR_FIRST.to_le_bytes());
    // done:
    let done_pos = code.len();
    code[jmp_operand] = (done_pos - (jmp_operand + 1)) as u8;
}

/// Emit the terrain mip-size stage `MapBounds` pair stub replacing
/// `mov ecx,[eax] ; mov edx,[eax+4] ; mov [esp+2Ch],ecx ; mov [esp+1Ch],edx` (13 bytes at
/// `VA 0x006F17BB`).
///
/// The retail reader has just returned the script `MapBounds` property (`[esp+4Ch]` points at its
/// `[128,128]` array); the stage keeps the pair in two stack slots and in `edi`, which the following
/// instructions pass to the terrain map builder as its width/height. The custom branch stores the
/// profile's `eco_side` into both slots and, because the untouched continuation begins with
/// `mov edi, ecx`, loads it into `ecx`; the vanilla branch replays the stolen bytes byte-for-byte.
pub fn emit_map_bounds_terrain_mip_stub(
    code: &mut Vec<u8>,
    pair_addr: u32,
    gate: GateAddresses,
) {
    /// First stack slot of the pair relative to the entry `ESP`.
    const PAIR_FIRST_STACK: u8 = 0x2C;
    /// Second stack slot of the pair relative to the entry `ESP`.
    const PAIR_SECOND_STACK: u8 = 0x1C;

    let vanilla_jumps = emit_city_gate(code, gate);
    // custom: pop eax ; popfd ; mov ecx,[pair_addr] ; mov [esp+2Ch],ecx ; mov [esp+1Ch],ecx ;
    //         jmp done
    code.extend_from_slice(&[0x58, 0x9D]);
    code.extend_from_slice(&[0x8B, 0x0D]);
    code.extend_from_slice(&pair_addr.to_le_bytes());
    code.extend_from_slice(&[0x89, 0x4C, 0x24, PAIR_FIRST_STACK]);
    code.extend_from_slice(&[0x89, 0x4C, 0x24, PAIR_SECOND_STACK]);
    let jmp_operand = code.len() + 1;
    code.extend_from_slice(&[0xEB, 0x00]);
    // vanilla: pop eax ; popfd ; mov ecx,[eax] ; mov edx,[eax+4] ; mov [esp+2Ch],ecx ;
    //          mov [esp+1Ch],edx
    let vanilla_pos = code.len();
    for operand in vanilla_jumps {
        patch_rel8(code, operand, vanilla_pos);
    }
    code.extend_from_slice(&[0x58, 0x9D]);
    code.extend_from_slice(&[0x8B, 0x08, 0x8B, 0x50, 0x04]);
    code.extend_from_slice(&[0x89, 0x4C, 0x24, PAIR_FIRST_STACK]);
    code.extend_from_slice(&[0x89, 0x54, 0x24, PAIR_SECOND_STACK]);
    // done:
    let done_pos = code.len();
    code[jmp_operand] = (done_pos - (jmp_operand + 1)) as u8;
}

/// Emit `CreatePixelShaderCache` stub replacing `call 004224E0` (5 bytes at `0x00548EBB`).
///
/// Stack on entry: `[esp] = orig_bytecode`, `[esp+4] = out_shader`, `ebx = shader_name_ptr`.
///
/// The five stolen bytes are a `call`, which neither rotates the stack nor modifies `EFLAGS`, so
/// the retail `0x004224E0` observes the caller's `EFLAGS` and register state at entry. That
/// routine (verified on the exported live `.text`) reads only its two stack arguments and
/// overwrites `EDX` immediately, so it has no register input contract; `EFLAGS`, `EAX`, `ECX`, and
/// `EDX` are still saved and restored so the detour stays invisible to callers that rely on a
/// `call` preserving flags. `EAX` carries the selected bytecode, which replaces the first stack
/// argument when the two-level city gate holds; `ESP` returns to its entry value on both branches.
pub fn emit_create_pixel_shader_stub(
    code: &mut Vec<u8>,
    stub_base_va: u32,
    orig_create_ps_va: u32,
    selector_fn_va: u32,
    gate: GateAddresses,
) {
    let vanilla_jumps = emit_city_gate(code, gate);
    // custom: pop eax (restore the entry EAX) ; push ecx ; push edx
    code.extend_from_slice(&[0x58, 0x51, 0x52]);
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
    emit_call_rel32(code, stub_base_va, orig_create_ps_va);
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
/// [`super::original_height_sample_index`] mapping over the authored `f0_side`-column field) and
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
    // vanilla: pop eax ; popfd ; call retail_coordinates_va
    let vanilla_pos = code.len();
    for operand in vanilla_jumps {
        patch_rel8(code, operand, vanilla_pos);
    }
    code.extend_from_slice(&[0x58, 0x9D]);
    emit_call_rel32(code, stub_base_va, retail_coordinates_va);
    // done:
    let done_pos = code.len();
    code[jmp_operand] = (done_pos - (jmp_operand + 1)) as u8;
}
