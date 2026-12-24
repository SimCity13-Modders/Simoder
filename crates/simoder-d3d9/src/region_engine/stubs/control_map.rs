#![forbid(unsafe_code)]

//! Control-map render-target side, mip-scale and tag seams.

use super::*;

/// Retail bytes stolen by [`emit_control_map_rt_side_stub`]: the `w`/`h` resolution arithmetic in
/// the render-target-manager loop at RVA `0x0008_B8CC` (`0x1e` bytes).
pub const CONTROL_MAP_RT_SIDE_STOLEN_LEN: usize = 0x1E;

/// The `CONTROL_MAP_RT_SIDE_STOLEN_LEN` retail instructions. The block's `rel8` branches all target
/// instructions inside the block, so replaying the bytes verbatim in the stub preserves their
/// targets.
pub(crate) const CONTROL_MAP_RT_SIDE_STOLEN: [u8; CONTROL_MAP_RT_SIDE_STOLEN_LEN] = [
    0x8B, 0x4E, 0x20, 0x85, 0xC9, 0x7F, 0x06, 0xF7, 0xD9, 0xD3, 0xFB, 0xEB, 0x02, 0x8B, 0xD9, 0x8B,
    0x4E, 0x24, 0x85, 0xC9, 0x7F, 0x06, 0xF7, 0xD9, 0xD3, 0xFD, 0xEB, 0x02, 0x8B, 0xE9,
];

/// Record tag of the engine's shared terrain control-map render target (`controlMapRT`).
pub const CONTROL_MAP_RT_TAG: u32 = 0x092C_FE28;

/// Record tag of the second control-map render target (`controlMapRT2`).
///
/// The control-map generation script round-trips the live map through this record: the
/// `region↔control` pair stores the control map into it and then loads it back into
/// [`CONTROL_MAP_RT_TAG`]. With the live map at `control_map_rt_side` but this record at the retail
/// `512 px`, the store/load pair resolves the whole control map to `16 m/px` on an `8 km` city, so
/// the road cut/fill and the lot-base/control content stay at the retail corridor size while only
/// the sampled texture gets finer.
pub const CONTROL_MAP_RT2_TAG: u32 = 0x99D4_18CA;

/// Record tag of the CPU-readable control map (`controlMap4Cpu`).
///
/// The control↔region round-trip renders the control map into this CPU copy and samples it back;
/// it is the other retail `512 px` record of the control family and must follow the live
/// control-map side for the round-trip to stay one-to-one.
pub const CONTROL_MAP_CPU_TAG: u32 = 0x1E53_E618;

/// Record tag of the control-map depth buffer (`controlMapDepth`).
///
/// The control-map generation draws the road and lot-base layers into the live control map
/// through the control-map orthographic view; its depth/stencil target is this record (retail
/// `512 × 512`, the retail control-map side). With the colour target at `control_map_rt_side` but
/// the depth target left at `512`, the depth surface is smaller than the `2048 px` viewport, so the
/// layer draws cannot depth-test correctly and the fresh road cut/fill and lot-base content do not
/// reach the control map (the terrain then stays at its authored height across the road).
pub const CONTROL_MAP_DEPTH_TAG: u32 = 0x7EED_4E85;

/// Render-target records that follow the live control-map side: the sampled control map, its
/// second copy and CPU-readable copy of the control↔region round-trip, and the depth buffer of
/// the control-map layer render.
pub const CONTROL_MAP_SIDE_TAGS: [u32; 4] = [
    CONTROL_MAP_RT_TAG,
    CONTROL_MAP_RT2_TAG,
    CONTROL_MAP_CPU_TAG,
    CONTROL_MAP_DEPTH_TAG,
];

/// Emit the render-target-manager control-map side stub replacing the `0x1e`-byte `w`/`h`
/// resolution block (`0x0048_B8CC`).
///
/// The loop resolves every render-target record's side from `[rec+0x20]`/`[rec+0x24]` (or a
/// viewport-relative shift) and then reuses the existing RT only when its descriptor w/h match the
/// resolved values. This stub intercepts the control-family records tagged in `tags`
/// ([`CONTROL_MAP_SIDE_TAGS`]) and replaces their resolved `w`/`h` (`ebx`/`ebp`) with the
/// process-wide [`crate::region_engine::ActiveRegionScalars::control_map_rt_side`] word before the reuse check:
///
/// ```text
/// cmp dword ptr [esi+0x10], tag
/// je side
/// ... (one compare per tag)
/// jmp original
/// side:
/// mov ebx, dword ptr [side_addr]     ; w
/// mov ebp, ebx                       ; h = w
/// mov dword ptr [created_addr], ebx  ; record the resolved side for the boot diagnostic
/// jmp continue_va                    ; after the stolen block
/// original:
/// <0x1e stolen bytes>
/// ```
///
/// Every other record executes the retail bytes unchanged and then falls through the appended
/// road-stamp mip-scaling block (`emit_control_mip_scale_stub`), which only resizes the eight
/// stock mip records. `EBX`/`EBP` are the loop's resolved w/h at `continue_va`; `ECX` is
/// reloaded from `[eax]` before its next use there, and `EFLAGS` are not live across the block
/// boundary (the continuation's `test eax, eax` overwrites them).
pub fn emit_control_map_rt_side_stub(
    code: &mut Vec<u8>,
    stub_base_va: u32,
    tags: &[u32],
    control_side_addr: u32,
    created_side_addr: u32,
    mip_scale_addr: u32,
    continue_va: u32,
) {
    let mut side_jumps = Vec::with_capacity(tags.len());
    for tag in tags {
        // cmp dword ptr [esi+10h], tag ; je side
        code.extend_from_slice(&[0x81, 0x7E, 0x10]);
        code.extend_from_slice(&tag.to_le_bytes());
        side_jumps.push(emit_jcc_rel8(code, 0x74));
    }
    // jmp original — skip the side block (rel8 patched once the original block is placed).
    let jmp_original = code.len();
    code.extend_from_slice(&[0xEB, 0x00]);
    // mov ebx, dword ptr [control_side_addr] ; mov ebp, ebx
    let side_pos = code.len();
    for jump in side_jumps {
        patch_rel8(code, jump, side_pos);
    }
    code.extend_from_slice(&[0x8B, 0x1D]);
    code.extend_from_slice(&control_side_addr.to_le_bytes());
    code.extend_from_slice(&[0x89, 0xDD]);
    // mov dword ptr [created_side_addr], ebx — the side the manager will reuse or create.
    code.extend_from_slice(&[0x89, 0x1D]);
    code.extend_from_slice(&created_side_addr.to_le_bytes());
    // jmp continue_va
    let jmp_at = stub_base_va + code.len() as u32;
    let rel = continue_va.wrapping_sub(jmp_at.wrapping_add(5)) as i32;
    code.push(0xE9);
    code.extend_from_slice(&rel.to_le_bytes());
    // original: the stolen `w`/`h` resolution bytes
    let original_pos = code.len();
    let skip = original_pos as i64 - (jmp_original as i64 + 2);
    debug_assert!(
        (-128..=127).contains(&skip),
        "jmp original out of rel8 range"
    );
    code[jmp_original + 1] = skip as i8 as u8;
    code.extend_from_slice(&CONTROL_MAP_RT_SIDE_STOLEN);
    emit_control_mip_scale_stub(code, mip_scale_addr);
}

/// Append the road-stamp control-mip scaling block to the control-map side stub.
///
/// The render script creates `controlMapRT_Mip1..5` and `controlMapDepth_Mip1..3` as separate
/// render-target records with stock retail sides `256/128/64/32/16` (`512 >> level`). The base
/// control-family side override does not reach them, so on a city wider than `2048 m` the road
/// height is stamped from `controlMapRT_Mip1` in `8 m * factor` cells (`32 m` at `8 km`).
///
/// This block is reached only on the non-control-tag path after the stolen resolution bytes:
/// the four control-family tags jump directly to `continue_va` and bypass it. When the published
/// declared-reference factor [`crate::region_engine::ActiveRegionScalars::control_mip_scale`] is `2`, `4`, `8`
/// or `16` (see [`crate::region_engine::terrain_page::control_mip_scale_for_side`]) and a record carries one of
/// the eight stock mip tags with both resolved dimensions still equal to its retail side, it
/// shifts `EBX`/`EBP` left by `log2(factor)` so the manager reuses or creates the wider mip.
/// Every other record — including a pre-expanded compiled-lane descriptor or an already-scaled
/// one — and the retail (`1`) factor fall through with untouched dimensions. `ECX` and `EFLAGS`
/// are clobbered before the continuation reloads `ECX` / runs `test eax, eax`; `ESI` (the
/// record), `EAX` and `EDX` are preserved.
pub(crate) fn emit_control_mip_scale_stub(code: &mut Vec<u8>, mip_scale_addr: u32) {
    let mut exits: Vec<usize> = Vec::new();
    // mov ecx, dword ptr [mip_scale_addr]
    code.extend_from_slice(&[0x8B, 0x0D]);
    code.extend_from_slice(&mip_scale_addr.to_le_bytes());
    // cmp ecx, scale ; je one of the four shift blocks; anything else falls through to exit.
    let mut shift_jumps = Vec::with_capacity(4);
    for scale in [2u32, 4, 8, 16] {
        code.extend_from_slice(&[0x83, 0xF9, scale as u8]);
        shift_jumps.push(emit_jcc_rel8(code, 0x74));
    }
    exits.push(emit_jmp_rel32(code));
    // Each shift block loads only CL (`shl ebx, cl` reads CL) and joins the shared matcher.
    let mut shift_positions = Vec::with_capacity(4);
    let mut common_jumps = Vec::with_capacity(4);
    for shift in [1u8, 2, 3, 4] {
        shift_positions.push(code.len());
        code.extend_from_slice(&[0xB1, shift]);
        common_jumps.push(emit_jmp_rel8(code));
    }
    let common = code.len();
    for (jump, position) in shift_jumps.into_iter().zip(shift_positions) {
        patch_rel8(code, jump, position);
    }
    for jump in common_jumps {
        patch_rel8(code, jump, common);
    }
    // Match the eight stock mip tags; a match that is not at its retail extent (already scaled
    // by another attempt) jumps to exit without touching it.
    for level in 1..=5u32 {
        let expected = 512u32 >> level;
        let names = ["controlMapRT_Mip", "controlMapDepth_Mip"];
        for name in names.into_iter().take(if level <= 3 { 2 } else { 1 }) {
            let tag = simoder_core::fnv1_name_hash(&format!("{name}{level}"));
            // cmp dword ptr [esi+0x10], tag ; jne next_record
            code.extend_from_slice(&[0x81, 0x7E, 0x10]);
            code.extend_from_slice(&tag.to_le_bytes());
            let to_next = emit_jcc_rel8(code, 0x75);
            // cmp ebx, expected ; jne exit ; cmp ebp, expected ; jne exit
            code.extend_from_slice(&[0x81, 0xFB]);
            code.extend_from_slice(&expected.to_le_bytes());
            emit_jcc_rel32(code, 0x85, &mut exits);
            code.extend_from_slice(&[0x81, 0xFD]);
            code.extend_from_slice(&expected.to_le_bytes());
            emit_jcc_rel32(code, 0x85, &mut exits);
            // shl ebx, cl ; mov ebp, ebx ; jmp exit
            code.extend_from_slice(&[0xD3, 0xE3, 0x89, 0xDD]);
            exits.push(emit_jmp_rel32(code));
            let next = code.len();
            patch_rel8(code, to_next, next);
        }
    }
    // The trailing jump gives the final record's non-match branch its exit target.
    exits.push(emit_jmp_rel32(code));
    let end = code.len();
    for operand in exits {
        patch_rel32(code, operand, end);
    }
}
