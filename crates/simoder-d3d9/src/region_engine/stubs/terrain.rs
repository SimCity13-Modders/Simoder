#![forbid(unsafe_code)]

//! Terrain render-target side, region-grid scale, collision-bounds and map-bounds seams.

use super::*;

/// Retail bytes stolen by [`emit_terrain_rt_side_stub`]: `push 0x100` (5 bytes at RVA
/// `0x0080_8946` and RVA `0x0080_899E`).
pub const TERRAIN_HEIGHT_RT_SIDE_STOLEN_LEN: usize = 5;

/// Expected byte delta between `TerrainNormalRtSide` (`0x0080_899E`) and `TerrainHeightRtSide`
/// (`0x0080_8946`) inside `cTerrainHeightMap::Init`.
pub const TERRAIN_RT_SIDE_PAIR_DELTA: u32 = 0x58;

/// Emit a profile-gated `cTerrainHeightMap::Init` height/normal RTT side stub replacing
/// `push 0x100` (5 bytes at RVA `0x0080_8946` or `0x0080_899E`).
///
/// When a non-vanilla city profile is active, pushes `dword ptr [rt_side_addr]`
/// (`ActiveRegionScalars::terrain_height_rt_side`, equal to `profile.f0_side()` = `side_meters / 8`,
/// preserving the vanilla `8 m/px` height/normal strata density across `4 km..32 km` cities).
/// Otherwise replays the exact retail `push 0x100` (`256²`) without clobbering any GPR, EFLAGS,
/// or SSE/x87 register.
pub fn emit_terrain_rt_side_stub(code: &mut Vec<u8>, rt_side_addr: u32, gate: GateAddresses) {
    let miss = emit_profile_gate(code, gate);
    // custom: pop eax ; popfd ; push dword ptr [rt_side_addr] ; jmp done
    code.extend_from_slice(&[0x58, 0x9D, 0xFF, 0x35]);
    code.extend_from_slice(&rt_side_addr.to_le_bytes());
    let jmp_operand = code.len() + 1;
    code.extend_from_slice(&[0xEB, 0x00]);
    // vanilla: pop eax ; popfd ; push 0x100
    let vanilla_pos = code.len();
    patch_rel8(code, miss, vanilla_pos);
    code.extend_from_slice(&[0x58, 0x9D, 0x68, 0x00, 0x01, 0x00, 0x00]);
    // done:
    let done_pos = code.len();
    code[jmp_operand] = (done_pos - (jmp_operand + 1)) as u8;
}

/// Retail bytes stolen by [`emit_terrain_region_grid_scale_stub`]: the `cTerrainRegion` clamp
/// comparison `cmp dword ptr [esi+0x25110], 6` at RVA `0x007F_BB66` (seven bytes).
pub const TERRAIN_REGION_GRID_SCALE_STOLEN_LEN: usize = 7;

/// Emit the profile-gated `cTerrainRegion` region-grid cell-scale stub replacing
/// `cmp dword ptr [esi+0x25110], 6` at RVA `0x007F_BB66`.
///
/// The visible terrain is the `SC::cTerrainRegion` LOD grid: the clamp block reads the region's X
/// cell count `[esi+0x25110]` (retail `60`) and Z cell count `[esi+0x25114]` (retail `40`), and
/// `cTerrainGrid::Init` turns them into the retail `61 × 61`/`31 × 31` and `41 × 41`/`21 × 21`
/// vertex grids. While the profile-level custom flag is open, the stub scales either field by the
/// profile factor [`crate::region_engine::ActiveRegionScalars::terrain_mesh_scale`]: `2` shifts both fields
/// left by one (`120`/`80` → `121 × 121`/`81 × 81` grids) and `4` shifts both left by two
/// (`240`/`160` → `241 × 241`/`161 × 161` grids). A factor of `1` (Vanilla or a `2 km` custom
/// profile) or any unexpected value leaves the fields untouched.
///
/// A field is scaled only when it equals its retail base count (`60` X / `40` Z, the rule of
/// [`crate::region_engine::terrain_mesh::region_cells_scalable`]); an already-scaled count (`120`/`240`), a larger
/// unexpected count or a smaller non-base count is left untouched, so the clamp site's repeated
/// calls per load are idempotent and never multiply a count out of the 16-bit grid range.
///
/// Both branches restore the gate's saved `EAX`/`EFLAGS` and converge on the replayed retail
/// `cmp dword ptr [esi+0x25110], 6`; its flags are the continuation's input at `0x007F_BB6D`
/// (`lea eax,[esi+0x25110]`). The body touches no general-purpose register beyond the gate's
/// saved/restored `EAX`, and the replayed comparison overwrites every flag the shifts set. The
/// dispatch is emitted before `prepare_mid_stub` appends the `E9` back to `0x007F_BB6D`.
pub fn emit_terrain_region_grid_scale_stub(
    code: &mut Vec<u8>,
    scale_addr: u32,
    gate: GateAddresses,
) {
    let miss = emit_profile_gate(code, gate);
    // custom: pop eax ; popfd
    code.extend_from_slice(&[0x58, 0x9D]);
    // cmp dword ptr [scale_addr], 2 ; je scale2
    code.extend_from_slice(&[0x83, 0x3D]);
    code.extend_from_slice(&scale_addr.to_le_bytes());
    code.push(0x02);
    let to_scale2 = emit_jcc_rel8(code, 0x74);
    // cmp dword ptr [scale_addr], 4 ; jne replay
    code.extend_from_slice(&[0x83, 0x3D]);
    code.extend_from_slice(&scale_addr.to_le_bytes());
    code.push(0x04);
    let to_replay_from_skip = emit_jcc_rel8(code, 0x75);
    // 4x (fallthrough): shift both fields left by two, guarded at the retail base counts.
    emit_region_grid_scale_pair(code, 2);
    let to_replay_from_scale4 = emit_jmp_rel8(code);
    // scale2:
    let scale2_pos = code.len();
    patch_rel8(code, to_scale2, scale2_pos);
    emit_region_grid_scale_pair(code, 1);
    let to_replay_from_scale2 = emit_jmp_rel8(code);
    // vanilla:
    let vanilla_pos = code.len();
    patch_rel8(code, miss, vanilla_pos);
    code.extend_from_slice(&[0x58, 0x9D]);
    // replay: the stolen retail `cmp dword ptr [esi+0x25110], 6`; the continuation at
    // `0x007F_BB6D` consumes its flags.
    let replay_pos = code.len();
    patch_rel8(code, to_replay_from_skip, replay_pos);
    patch_rel8(code, to_replay_from_scale4, replay_pos);
    patch_rel8(code, to_replay_from_scale2, replay_pos);
    code.extend_from_slice(&TERRAIN_REGION_GRID_SCALE_STOLEN);
}

/// The stolen retail `cmp dword ptr [esi+0x25110], 6` the region-grid stub replays before the
/// `prepare_mid_stub` jump back to `0x007F_BB6D`.
pub(crate) const TERRAIN_REGION_GRID_SCALE_STOLEN: [u8; TERRAIN_REGION_GRID_SCALE_STOLEN_LEN] =
    [0x83, 0xBE, 0x10, 0x51, 0x02, 0x00, 0x06];

/// Append the guarded `shl` for both `cTerrainRegion` cell fields, `shift` bits left.
pub(crate) fn emit_region_grid_scale_pair(code: &mut Vec<u8>, shift: u8) {
    emit_region_grid_field_scale(
        code,
        0x0002_5110,
        crate::region_engine::terrain_mesh::TERRAIN_REGION_BASE_X_CELLS,
        shift,
    );
    emit_region_grid_field_scale(
        code,
        0x0002_5114,
        crate::region_engine::terrain_mesh::TERRAIN_REGION_BASE_Z_CELLS,
        shift,
    );
}

/// Append `cmp dword ptr [esi+disp], base_cells ; jne skip ; shl dword ptr [esi+disp], shift`.
///
/// The guard compares against the retail base cell count with the unsigned/signed equality form
/// (`jne`), so only `base_cells` is scaled. The `imm32` compare keeps the guard independent of an
/// `imm8` range limit on the authored base constant.
pub(crate) fn emit_region_grid_field_scale(
    code: &mut Vec<u8>,
    disp: u32,
    base_cells: u32,
    shift: u8,
) {
    // cmp dword ptr [esi+disp], base_cells
    code.extend_from_slice(&[0x81, 0xBE]);
    code.extend_from_slice(&disp.to_le_bytes());
    code.extend_from_slice(&base_cells.to_le_bytes());
    let skip = emit_jcc_rel8(code, 0x75);
    // shl dword ptr [esi+disp], shift
    code.extend_from_slice(&[0xC1, 0xA6]);
    code.extend_from_slice(&disp.to_le_bytes());
    code.push(shift);
    let target = code.len();
    patch_rel8(code, skip, target);
}

/// Retail bytes stolen by [`emit_collision_terrain_bounds_stub`]: `add esp, 18h` plus the
/// `lea eax, [esp+28h]` that produces the extents-vector argument of the following
/// `cPhysicsWorld::AddTerrain` call (7 bytes at RVA `0x0028_ABF1`).
pub const COLLISION_TERRAIN_BOUNDS_STOLEN_LEN: usize = 7;

/// The `COLLISION_TERRAIN_BOUNDS_STOLEN_LEN` retail instructions, replayed byte-for-byte by both
/// branches of every collision-extents stub.
pub(crate) const COLLISION_TERRAIN_BOUNDS_STOLEN: [u8; COLLISION_TERRAIN_BOUNDS_STOLEN_LEN] =
    [0x83, 0xC4, 0x18, 0x8D, 0x44, 0x24, 0x28];

/// Emit the `cPhysicsWorld::AddTerrain` collision-bounds stub replacing
/// `add esp, 18h; lea eax, [esp+28h]` (7 bytes at RVA `0x0028_ABF1`).
///
/// The containing `cGraphicsGame::StartGame` path reads two `vec3` terrain-config properties
/// (`0x094C1884` extents, `0x094C1885` centre; retail values `(1024, 1024, 2048)` and
/// `(0, 0, -1024)` from the shared `SimCity_Game.package`) and hands them to
/// `cPhysicsWorld::AddTerrain`, which builds the Bullet height field the cursor, road and RCI
/// placement raycasts hit. The field samples the extents box at `2 × half_extent / faceSize`
/// (the retail `8 m`: `2 × 1024 / 256`), so the retail `±1024 m` box only covers the centre of a
/// widened city and there is no ground to pick or validate against outside it.
///
/// The gate is the **profile-level** one (`emit_profile_gate`), not the shared two-level city
/// gate: this site runs in `cGraphicsGame::StartGame`, which is one of the earliest terrain stages
/// of a city start and therefore before `cEcoGame::InitGame` publishes the city environment. A
/// two-level gate would be closed here even for the city it was authored for, so the extents would
/// stay retail. With a non-vanilla `CityDimensionProfile` active the stub stores the profile's
/// `side_meters / 2` ([`crate::region_engine::ActiveRegionScalars::half_extent_bits`]) into the extents vector's
/// `x`/`y` slots, which sit at `[esp+0x58]` / `[esp+0x5Ch]` at stub entry and at
/// `[esp+0x40]` / `[esp+0x44]` after the stolen `add esp, 18h`. The shared tail then executes the
/// stolen stack cleanup and `lea` byte-for-byte. The `z` extent and the centre vector stay retail:
/// the vertical play area is the fixed `±1024 m` box, so only the horizontal extents are a city
/// dimension. With no custom profile active (vanilla `2048 m` city, no selection) the stub replays
/// only the retail window byte-for-byte and writes nothing.
pub fn emit_collision_terrain_bounds_stub(
    code: &mut Vec<u8>,
    half_extent_addr: u32,
    gate: GateAddresses,
) {
    let miss = emit_profile_gate(code, gate);
    emit_collision_custom_branch(code, half_extent_addr);
    let jmp_operand = code.len() + 1;
    code.extend_from_slice(&[0xEB, 0x00]);
    // vanilla: pop eax ; popfd
    let vanilla_pos = code.len();
    patch_rel8(code, miss, vanilla_pos);
    code.extend_from_slice(&[0x58, 0x9D]);
    // done: the stolen retail instructions, shared by both branches
    let done_pos = code.len();
    code[jmp_operand] = (done_pos - (jmp_operand + 1)) as u8;
    code.extend_from_slice(&COLLISION_TERRAIN_BOUNDS_STOLEN);
}

/// Emit the custom branch of the collision-extents stub: load the profile half extent and store it
/// into the extents vector's `x`/`y` slots at `[esp+0x58]`/`[esp+0x5Ch]` (entry `ESP`).
///
/// Leaves the half-extent word in `EAX`.
pub(crate) fn emit_collision_custom_branch(code: &mut Vec<u8>, half_extent_addr: u32) {
    // pop eax ; popfd ; mov eax, [half_extent_addr]
    code.extend_from_slice(&[0x58, 0x9D, 0xA1]);
    code.extend_from_slice(&half_extent_addr.to_le_bytes());
    code.extend_from_slice(&[0x89, 0x44, 0x24, 0x58]);
    code.extend_from_slice(&[0x89, 0x44, 0x24, 0x5C]);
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
    // vanilla: pop eax ; popfd ; log the retail replay ; mov edx, [eax] ;
    //          mov [ebp+14Ch], edx
    let vanilla_pos = code.len();
    for operand in vanilla_jumps {
        patch_rel8(code, operand, vanilla_pos);
    }
    code.extend_from_slice(&[0x58, 0x9D]);
    emit_gate_reject_log(code, gate.city_reject_log);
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
pub fn emit_map_bounds_terrain_mip_stub(code: &mut Vec<u8>, pair_addr: u32, gate: GateAddresses) {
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
    // vanilla: pop eax ; popfd ; log the retail replay ; mov ecx,[eax] ; mov edx,[eax+4] ;
    //          mov [esp+2Ch],ecx ; mov [esp+1Ch],edx
    let vanilla_pos = code.len();
    for operand in vanilla_jumps {
        patch_rel8(code, operand, vanilla_pos);
    }
    code.extend_from_slice(&[0x58, 0x9D]);
    emit_gate_reject_log(code, gate.city_reject_log);
    code.extend_from_slice(&[0x8B, 0x08, 0x8B, 0x50, 0x04]);
    code.extend_from_slice(&[0x89, 0x4C, 0x24, PAIR_FIRST_STACK]);
    code.extend_from_slice(&[0x89, 0x54, 0x24, PAIR_SECOND_STACK]);
    // done:
    let done_pos = code.len();
    code[jmp_operand] = (done_pos - (jmp_operand + 1)) as u8;
}
