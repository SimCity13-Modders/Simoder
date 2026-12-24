#![forbid(unsafe_code)]

//! EcoGame/instance/profile/city gate and stamp stubs emitted around the shared gate vocabulary.

use super::*;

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
/// Immediately after publishing, the gate calls the native state-header adopter through
/// [`GateAddresses::state_environment_adopter`]. That call activates the profile a declared custom
/// region provisioned for the just-published environment, so a UI-click load that never ran the
/// load-dispatch scope publication still takes the custom dimensions of its own city instead of
/// replaying retail and failing the state read. It never clears a
/// selection: an unprovisioned (vanilla or foreign) environment leaves the registry untouched and
/// the comparisons below fail closed.
///
/// The gate then takes the custom branch only when the profile is custom-active, the profile's
/// 64-bit environment id has a zero high half (the EGB field is `u32`), and the just-published
/// environment equals the profile's environment **or** its provisioned alternate environment (the
/// declared region's own environment group). Every other case jumps to the caller's vanilla replay,
/// so a genuinely foreign state still keeps the retail dimensions.
///
/// `EAX` is preserved across the gate (`push eax` first, `pop eax` on both paths) and `EFLAGS`
/// are restored by the single `pushfd` before either branch does work.
pub(crate) fn emit_instance_gate(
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
    // pushad ; call dword ptr [state_environment_adopter] ; popad
    //
    // Adopt the provisioned profile of the just-published state environment before the profile
    // check. `pushad`/`popad` keep every general-purpose register
    // (notably the published environment in `EAX`) across the cdecl call; `EFLAGS` were saved by
    // the single `pushfd` above and are popped before either branch runs, so the callee's flags do
    // not reach the retail continuation.
    code.push(0x60);
    code.extend_from_slice(&[0xFF, 0x15]);
    code.extend_from_slice(&gate.state_environment_adopter.to_le_bytes());
    code.push(0x61);
    // Reject jumps are collected and patched to the caller's vanilla replay at the end.
    let mut emit_reject = |code: &mut Vec<u8>, condition: u8| {
        let mut operands = Vec::with_capacity(1);
        emit_jcc_rel32(code, condition, &mut operands);
        vanilla_jumps.extend(operands);
    };
    // cmp byte ptr [custom_active], 0 ; je vanilla
    code.extend_from_slice(&[0x80, 0x3D]);
    code.extend_from_slice(&gate.custom_active.to_le_bytes());
    code.push(0x00);
    emit_reject(code, 0x84);
    // cmp dword ptr [environment+4], 0 ; jne vanilla (u64 id must fit the u32 EGB field)
    code.extend_from_slice(&[0x83, 0x3D]);
    code.extend_from_slice(&gate.environment.wrapping_add(4).to_le_bytes());
    code.push(0x00);
    emit_reject(code, 0x85);
    // cmp eax, [environment] ; je matched
    code.extend_from_slice(&[0x3B, 0x05]);
    code.extend_from_slice(&gate.environment.to_le_bytes());
    let mut matched_jumps = Vec::with_capacity(1);
    emit_jcc_rel32(code, 0x84, &mut matched_jumps);
    // cmp dword ptr [alternate_environment+4], 0 ; jne vanilla
    code.extend_from_slice(&[0x83, 0x3D]);
    code.extend_from_slice(&gate.alternate_environment.wrapping_add(4).to_le_bytes());
    code.push(0x00);
    emit_reject(code, 0x85);
    // cmp eax, [alternate_environment] ; jne vanilla
    code.extend_from_slice(&[0x3B, 0x05]);
    code.extend_from_slice(&gate.alternate_environment.to_le_bytes());
    emit_reject(code, 0x85);
    drop(emit_reject);
    // matched: the caller's custom branch starts here.
    let matched = code.len();
    for operand in matched_jumps {
        patch_rel32(code, operand, matched);
    }
}

/// Emit `cEcoGame` grid-dimension stub replacing `movq xmm0, [eax]; movq [esi+44Ch], xmm0`
/// (12 bytes at `0x005E8F57`).
///
/// The custom branch runs only when the instance gate passes (custom profile active **and** the
/// instance's EGB environment matches the profile); it loads `[eco_side, eco_side]` from the
/// profile scalars and stores it. Otherwise the exact retail `movq xmm0, [eax]` is replayed, so
/// the region game keeps the vanilla `128×128` `mMapBounds` pair. `EFLAGS` and `EAX` are preserved
/// on both paths.
pub fn emit_ecogame_grid_stub(code: &mut Vec<u8>, eco_pair_addr: u32, gate: GateAddresses) {
    let mut vanilla_jumps = Vec::new();
    emit_instance_gate(code, gate, &mut vanilla_jumps);
    // custom: pop eax ; popfd ; movq xmm0, qword ptr [eco_pair_addr] ; jmp common
    code.extend_from_slice(&[0x58, 0x9D]);
    code.extend_from_slice(&[0xF3, 0x0F, 0x7E, 0x05]);
    code.extend_from_slice(&eco_pair_addr.to_le_bytes());
    let jmp_operand = emit_jmp_rel32(code);
    // vanilla: pop eax ; popfd ; log the retail replay ; movq xmm0, qword ptr [eax]
    let vanilla_pos = code.len();
    code.extend_from_slice(&[0x58, 0x9D]);
    emit_gate_reject_log(code, gate.instance_reject_log);
    code.extend_from_slice(&[0xF3, 0x0F, 0x7E, 0x00]);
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
pub fn emit_ecogame_bounds_stub(code: &mut Vec<u8>, bounds_addr: u32, gate: GateAddresses) {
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
    // vanilla: pop eax ; popfd ; log the retail replay ; fld dword ptr [edi] ;
    //          fstp dword ptr [esi+434h]
    let vanilla_pos = code.len();
    code.extend_from_slice(&[0x58, 0x9D]);
    emit_gate_reject_log(code, gate.instance_reject_log);
    code.extend_from_slice(&[0xD9, 0x07]);
    code.extend_from_slice(&[0xD9, 0x9E, 0x34, 0x04, 0x00, 0x00]);
    // common: add esp, 0Ch
    let common_pos = code.len();
    code.extend_from_slice(&[0x83, 0xC4, 0x0C]);
    for operand in vanilla_jumps {
        patch_rel32(code, operand, vanilla_pos);
    }
    patch_rel32(code, jmp_operand, common_pos);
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
/// [`crate::region_engine::ActiveRegionScalars::f0_shift`] (`log2(f0_side)`, `8..12`), so an authored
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
    // vanilla: pop eax ; popfd ; log the retail replay ; shl ecx, 8 (the stolen retail
    // instruction)
    let vanilla_pos = code.len();
    for operand in vanilla_jumps {
        patch_rel8(code, operand, vanilla_pos);
    }
    code.extend_from_slice(&[0x58, 0x9D]);
    emit_gate_reject_log(code, gate.city_reject_log);
    code.extend_from_slice(&[0xC1, 0xE1, 0x08]);
    // done: add ecx, dword ptr [esp+18h]
    let done_pos = code.len();
    for jmp_pos in done_jumps {
        code[jmp_pos + 1] = (done_pos - (jmp_pos + 2)) as u8;
    }
    code.extend_from_slice(&[0x03, 0x4C, 0x24, 0x18]);
}

/// Emit `cTerrainGfx` `physicsFace` stub replacing `push 0; push 100h` (7 bytes at `0x00BF7BC9`).
///
/// The stub pushes the process-wide [`crate::region_engine::ActiveRegionScalars::physics_face`] word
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

/// Append the profile-level custom-dimension gate used by the collision seam and return the `rel8`
/// operand offset of its single jump to the caller's vanilla replay.
///
/// The gate is the machine-code form of
/// [`crate::region_engine::RegionEnvironmentRegistry::is_custom_active`]: `pushfd ; push eax`, then only the
/// process-wide "a non-vanilla `CityDimensionProfile` is selected" flag. The caller's vanilla
/// branch pops the saved `EAX`/`EFLAGS` before work, so the gate is invisible to the surrounding
/// retail code.
///
/// # Why this site skips the city-environment level
///
/// The shared two-level city gate needs `cEcoGame::InitGame` to have published the loaded city's
/// EGB environment. `CollisionAddTerrain` runs inside `cGraphicsGame::StartGame`, one of the first
/// terrain stages of a city start; the live cold-start ordering is that `cEcoGame::InitGame` has
/// not run yet, so the two-level gate is closed at this site even for the city the profile was
/// authored for and the Bullet extents would stay retail.
/// There is no earlier city-context scalar to discriminate on (`ActiveRegionScalars::city_environment`
/// is written only by that same `InitGame`), so the documented choice is the profile-only gate.
///
/// Trade-off: a custom profile that stays selected while a **vanilla `2048 m`** city starts also
/// widens that city's collision box to `side_meters / 2`. That is acceptable because the profile
/// is process-wide configuration the user enabled (the same exposure the ungated scalar sites
/// already have: the control-map ortho extents and the flattening shader slot read the process-wide
/// `side_meters` whatever city is loaded); and the only consequence at the vertical/horizontal
/// play-area level is that the Bullet field's horizontal sampling box is larger than the retail
/// city's rendered terrain, so the raycast fallback boundary moves outward from `±1024 m`. It
/// cannot introduce an invisible wall inside the retail city: the extents only ever grow away from
/// the retail centre that the vanilla city already occupies.
pub(crate) fn emit_profile_gate(code: &mut Vec<u8>, gate: GateAddresses) -> usize {
    // pushfd ; push eax
    code.extend_from_slice(&[0x9C, 0x50]);
    // cmp byte ptr [custom_active], 0 ; je vanilla
    code.extend_from_slice(&[0x80, 0x3D]);
    code.extend_from_slice(&gate.custom_active.to_le_bytes());
    code.push(0x00);
    emit_jcc_rel8(code, 0x74)
}

/// Append the shared two-level custom-path gate and return the `rel8` operand offsets of its jumps
/// to the vanilla branch.
///
/// The gate is the machine-code form of
/// [`crate::region_engine::RegionEnvironmentRegistry::is_city_custom_active`]:
/// `pushfd ; push eax`, then the profile-level flag, the city-environment-known flag, the profile
/// id high half, and finally the profile id **and its provisioned region alias** against the
/// published city environment; every failed comparison jumps to the caller's vanilla replay. The
/// alias comparison is the emitted half of
/// [`crate::region_engine::RegionEnvironmentRegistry::instance_environment_match`]: a declared custom region's
/// state header carries the template's region environment group (`0x6BEC5DFF` for the OpenSCP
/// HalfCoast package), not the city environment the profile is registered under
/// (`0xE11F2425`), so a gate that compared only [`GateAddresses::environment`] kept the retail eco
/// dimensions for exactly the events that must scale. Only the
/// **active** profile's alias word is compared, so an inactive profile's alias can never open the
/// gate.
///
/// Both the custom and the vanilla branch of every caller pop the saved `EAX` and `EFLAGS` before
/// doing work whose registers or flags the retail continuation could observe, so the gate is
/// invisible to the surrounding retail code.
///
/// Returns the `rel8` operand offsets of the five jumps to the caller's vanilla replay (profile
/// inactive, city context unpublished, non-`u32` profile id, non-`u32` alias, alias mismatch). The
/// profile-id match jumps forward to the alias-block end and is patched internally.
pub(crate) fn emit_city_gate(code: &mut Vec<u8>, gate: GateAddresses) -> [usize; 5] {
    // pushfd ; push eax
    code.extend_from_slice(&[0x9C, 0x50]);
    // cmp byte ptr [custom_active], 0 ; je vanilla
    code.extend_from_slice(&[0x80, 0x3D]);
    code.extend_from_slice(&gate.custom_active.to_le_bytes());
    code.push(0x00);
    let profile_inactive = emit_jcc_rel8(code, 0x74);
    // cmp byte ptr [city_environment_known], 0 ; je vanilla
    code.extend_from_slice(&[0x80, 0x3D]);
    code.extend_from_slice(&gate.city_environment_known.to_le_bytes());
    code.push(0x00);
    let city_unknown = emit_jcc_rel8(code, 0x74);
    // cmp dword ptr [environment+4], 0 ; jne vanilla (u64 id must fit the u32 EGB field)
    code.extend_from_slice(&[0x83, 0x3D]);
    code.extend_from_slice(&gate.environment.wrapping_add(4).to_le_bytes());
    code.push(0x00);
    let non_u32_profile = emit_jcc_rel8(code, 0x75);
    // mov eax, [city_environment] ; cmp eax, [environment] ; je matched
    code.push(0xA1);
    code.extend_from_slice(&gate.city_environment.to_le_bytes());
    code.extend_from_slice(&[0x3B, 0x05]);
    code.extend_from_slice(&gate.environment.to_le_bytes());
    let environment_match = emit_jcc_rel8(code, 0x74);
    // cmp dword ptr [alternate_environment+4], 0 ; jne vanilla
    code.extend_from_slice(&[0x83, 0x3D]);
    code.extend_from_slice(&gate.alternate_environment.wrapping_add(4).to_le_bytes());
    code.push(0x00);
    let non_u32_alias = emit_jcc_rel8(code, 0x75);
    // cmp eax, [alternate_environment] ; jne vanilla
    code.extend_from_slice(&[0x3B, 0x05]);
    code.extend_from_slice(&gate.alternate_environment.to_le_bytes());
    let alias_mismatch = emit_jcc_rel8(code, 0x75);
    // matched:
    let matched = code.len();
    patch_rel8(code, environment_match, matched);
    [
        profile_inactive,
        city_unknown,
        non_u32_profile,
        non_u32_alias,
        alias_mismatch,
    ]
}

/// Append the render/stamp gate used only by the `cTerrainPage::StampTheMaps` write-back stubs.
///
/// The gate is the emitted render/stamp decision. It keeps the state-read gate's
/// conditions — custom profile active, a `cEcoGame::InitGame` published the city environment,
/// the profile id and alias fit the 32-bit EGB field, and the published environment equals the
/// profile id or its unique alias — and then also accepts the active custom profile's
/// declared-region alias in [`GateAddresses::render_alias_environment`]. That extra comparison is
/// what lets a shared declared-region alias (the Schema-4 donor site-0 group `0x6BEC5DFF`) keep
/// the city/region `StampTheMaps` source window at the active profile's `side_meters` during
/// Region View, including a fresh `128`-side region state. The shared alias is never published as
/// [`GateAddresses::alternate_environment`], so the state/tile-read gate in [`emit_city_gate`]
/// stays fail-closed for it.
///
/// Returns the `rel8` operand offsets of the five jumps to the caller's vanilla replay (profile
/// inactive, city context unpublished, non-`u32` profile id, non-`u32` alias, render-alias
/// mismatch). Both the profile-id match and the unique-alias match jump forward to the matched
/// block and are patched internally. `EAX` and `EFLAGS` are preserved by the same `pushfd` /
/// `push eax` discipline as [`emit_city_gate`].
pub(crate) fn emit_render_city_gate(code: &mut Vec<u8>, gate: GateAddresses) -> [usize; 5] {
    // pushfd ; push eax
    code.extend_from_slice(&[0x9C, 0x50]);
    // cmp byte ptr [custom_active], 0 ; je vanilla
    code.extend_from_slice(&[0x80, 0x3D]);
    code.extend_from_slice(&gate.custom_active.to_le_bytes());
    code.push(0x00);
    let active = emit_jcc_rel8(code, 0x74);
    // cmp byte ptr [city_environment_known], 0 ; je vanilla
    code.extend_from_slice(&[0x80, 0x3D]);
    code.extend_from_slice(&gate.city_environment_known.to_le_bytes());
    code.push(0x00);
    let known = emit_jcc_rel8(code, 0x74);
    // cmp dword ptr [environment+4], 0 ; jne vanilla
    code.extend_from_slice(&[0x83, 0x3D]);
    code.extend_from_slice(&gate.environment.wrapping_add(4).to_le_bytes());
    code.push(0x00);
    let profile_high_half = emit_jcc_rel8(code, 0x75);
    // mov eax, [city_environment] ; cmp eax, [environment] ; je matched
    code.push(0xA1);
    code.extend_from_slice(&gate.city_environment.to_le_bytes());
    code.extend_from_slice(&[0x3B, 0x05]);
    code.extend_from_slice(&gate.environment.to_le_bytes());
    let profile_match = emit_jcc_rel8(code, 0x74);
    // cmp dword ptr [alternate_environment+4], 0 ; jne vanilla
    code.extend_from_slice(&[0x83, 0x3D]);
    code.extend_from_slice(&gate.alternate_environment.wrapping_add(4).to_le_bytes());
    code.push(0x00);
    let alternate_high_half = emit_jcc_rel8(code, 0x75);
    // cmp eax, [alternate_environment] ; je matched
    code.extend_from_slice(&[0x3B, 0x05]);
    code.extend_from_slice(&gate.alternate_environment.to_le_bytes());
    let alternate_match = emit_jcc_rel8(code, 0x74);
    // cmp eax, [render_alias_environment] ; jne vanilla
    code.extend_from_slice(&[0x3B, 0x05]);
    code.extend_from_slice(&gate.render_alias_environment.to_le_bytes());
    let render_alias_mismatch = emit_jcc_rel8(code, 0x75);
    // matched:
    let matched = code.len();
    patch_rel8(code, profile_match, matched);
    patch_rel8(code, alternate_match, matched);
    [
        active,
        known,
        profile_high_half,
        alternate_high_half,
        render_alias_mismatch,
    ]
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
/// While the render/stamp gate (`emit_render_city_gate`) holds the stub loads the profile's
/// `side_meters / 2048` word
/// ([`crate::region_engine::ActiveRegionScalars::stamp_cull_width_bits`]) into `xmm0` and then executes the retail
/// divide, so `xmm0` becomes `side_meters / (2048 << mip)` = the city width divided by the actual
/// page size (`4.0` for the `8 km` profile at mip 0) and the accepted set is every page overlapping
/// the city. Every other context replays only the retail divide on the entry `xmm0` (`1.0f`). The
/// retail `1.0f` load at `0x0080_A6C3` stays untouched: its other use is the width-independent
/// `U < 1.0` right-edge rejection, so widening the load would over-stamp pages on the wrong side.
pub fn emit_stamp_width_stub(code: &mut Vec<u8>, cull_width_addr: u32, gate: GateAddresses) {
    let vanilla_jumps = emit_render_city_gate(code, gate);
    // custom: pop eax ; popfd ; movss xmm0, dword ptr [cull_width_addr] ; jmp done
    code.extend_from_slice(&[0x58, 0x9D, 0xF3, 0x0F, 0x10, 0x05]);
    code.extend_from_slice(&cull_width_addr.to_le_bytes());
    let jmp_operand = code.len() + 1;
    code.extend_from_slice(&[0xEB, 0x00]);
    // vanilla: pop eax ; popfd ; log the retail replay
    let vanilla_pos = code.len();
    for operand in vanilla_jumps {
        patch_rel8(code, operand, vanilla_pos);
    }
    code.extend_from_slice(&[0x58, 0x9D]);
    emit_gate_reject_log(code, gate.city_reject_log);
    // done: divss xmm0, dword ptr [esp+50h] (the stolen retail instruction, shared by both paths)
    let done_pos = code.len();
    code[jmp_operand] = (done_pos - (jmp_operand + 1)) as u8;
    code.extend_from_slice(&[0xF3, 0x0F, 0x5E, 0x44, 0x24, 0x50]);
}

/// Emit the `cTerrainPage::StampTheMaps` half-extent stub replacing
/// `movss xmm7, dword ptr ds:[00D037FCh]` (8 bytes at `0x0080_A68A`; the next instruction is
/// `movaps xmm4, xmm0`).
///
/// The value is the `mPosInRegion - half` lower-left corner of the write-back. While the
/// render/stamp gate (`emit_render_city_gate`) holds the stub loads the profile's
/// `side_meters / 2` from `half_extent_addr`; every
/// other context replays the retail `1024.0f` cell read with its relocated `retail_disp`.
pub fn emit_stamp_half_stub(
    code: &mut Vec<u8>,
    half_extent_addr: u32,
    retail_disp: u32,
    gate: GateAddresses,
) {
    let vanilla_jumps = emit_render_city_gate(code, gate);
    // custom: pop eax ; popfd ; movss xmm7, dword ptr [half_extent_addr] ; jmp done
    code.extend_from_slice(&[0x58, 0x9D, 0xF3, 0x0F, 0x10, 0x3D]);
    code.extend_from_slice(&half_extent_addr.to_le_bytes());
    let jmp_operand = code.len() + 1;
    code.extend_from_slice(&[0xEB, 0x00]);
    // vanilla: pop eax ; popfd ; log the retail replay ; movss xmm7, dword ptr [retail_disp]
    let vanilla_pos = code.len();
    for operand in vanilla_jumps {
        patch_rel8(code, operand, vanilla_pos);
    }
    code.extend_from_slice(&[0x58, 0x9D]);
    emit_gate_reject_log(code, gate.city_reject_log);
    code.extend_from_slice(&[0xF3, 0x0F, 0x10, 0x3D]);
    code.extend_from_slice(&retail_disp.to_le_bytes());
    // done:
    let done_pos = code.len();
    code[jmp_operand] = (done_pos - (jmp_operand + 1)) as u8;
}

/// Emit one `cTerrainPage::StampTheMaps` ortho-align width stub replacing
/// `fld dword ptr ds:[00D23738h]` (6 bytes at `0x0080_A7DF` and `0x0080_A814`).
///
/// Both sites feed the width argument of the two `GetOrthoOffset` (`0x0067_E440`) calls of the
/// write-back. While the render/stamp gate (`emit_render_city_gate`) holds the stub pushes the
/// profile's `side_meters` from `side_meters_addr`; every other context replays the retail
/// `2048.0f` cell read.
pub fn emit_stamp_align_stub(
    code: &mut Vec<u8>,
    side_meters_addr: u32,
    retail_disp: u32,
    gate: GateAddresses,
) {
    let vanilla_jumps = emit_render_city_gate(code, gate);
    // custom: pop eax ; popfd ; fld dword ptr [side_meters_addr] ; jmp done
    code.extend_from_slice(&[0x58, 0x9D, 0xD9, 0x05]);
    code.extend_from_slice(&side_meters_addr.to_le_bytes());
    let jmp_operand = code.len() + 1;
    code.extend_from_slice(&[0xEB, 0x00]);
    // vanilla: pop eax ; popfd ; log the retail replay ; fld dword ptr [retail_disp]
    let vanilla_pos = code.len();
    for operand in vanilla_jumps {
        patch_rel8(code, operand, vanilla_pos);
    }
    code.extend_from_slice(&[0x58, 0x9D]);
    emit_gate_reject_log(code, gate.city_reject_log);
    code.extend_from_slice(&[0xD9, 0x05]);
    code.extend_from_slice(&retail_disp.to_le_bytes());
    // done:
    let done_pos = code.len();
    code[jmp_operand] = (done_pos - (jmp_operand + 1)) as u8;
}
