#![forbid(unsafe_code)]
#![allow(dead_code)]

//! Emitted stub byte-image and helper encoding tests.

use super::*;

const GATE: GateAddresses = GateAddresses {
    state_environment_adopter: 0x1122_BB44,
    custom_active: 0x5566_7788,
    environment: 0x99AA_BBCC,
    alternate_environment: 0x99AA_BC44,
    city_environment: 0xDDEE_FF11,
    city_environment_known: 0x2233_4455,
    render_alias_environment: 0x6677_8899,
    instance_reject_log: 0x3344_5566,
    city_reject_log: 0x7788_99AA,
};

fn contains(code: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && code.windows(needle.len()).any(|window| window == needle)
}

fn log_call(code: &[u8], slot: u32) -> bool {
    let mut needle = vec![0x60, 0x9C, 0xFF, 0x15];
    needle.extend_from_slice(&slot.to_le_bytes());
    needle.extend_from_slice(&[0x9D, 0x61]);
    contains(code, &needle)
}

#[test]
fn fp_preserving_thunk_aligns_stack_and_wraps_call_in_fxsave_fxrstor() {
    let mut code = Vec::new();
    let thunk_va = 0x1000_0100u32;
    let target_va = 0x6A20_1234u32;
    emit_fp_preserving_thunk(&mut code, thunk_va, target_va);
    assert_eq!(code.len(), FP_PRESERVING_THUNK_LEN);
    assert_eq!(
        &code[..16],
        &[
            0x55, 0x89, 0xE5, 0x83, 0xE4, 0xF0, 0x81, 0xEC, 0x00, 0x02, 0x00, 0x00, 0x0F, 0xAE,
            0x04, 0x24,
        ]
    );
    assert_eq!(code[16], 0xE8);
    let rel = i32::from_le_bytes([code[17], code[18], code[19], code[20]]);
    assert_eq!(
        thunk_va.wrapping_add(16 + 5).wrapping_add(rel as u32),
        target_va
    );
    assert_eq!(
        &code[21..],
        &[0x0F, 0xAE, 0x0C, 0x24, 0x89, 0xEC, 0x5D, 0xC3]
    );
}

#[test]
fn control_map_rt_side_stub_overrides_only_the_tagged_records() {
    let mut code = Vec::new();
    let stub_va = 0x1000_0000u32;
    let side_addr = 0x2000_0000u32;
    let created_addr = 0x2000_0010u32;
    let mip_scale_addr = 0x2000_0020u32;
    let continue_va = 0x1048_B8EAu32;
    emit_control_map_rt_side_stub(
        &mut code,
        stub_va,
        &CONTROL_MAP_SIDE_TAGS,
        side_addr,
        created_addr,
        mip_scale_addr,
        continue_va,
    );
    // Each tag: cmp dword ptr [esi+10h], tag ; je side
    let mut cursor = 0usize;
    for tag in CONTROL_MAP_SIDE_TAGS {
        assert_eq!(&code[cursor..cursor + 3], &[0x81, 0x7E, 0x10]);
        assert_eq!(&code[cursor + 3..cursor + 7], &tag.to_le_bytes());
        assert_eq!(code[cursor + 7], 0x74);
        cursor += 9;
    }
    // jmp original (rel8): skips the side block and lands on the stolen block.
    assert_eq!(code[cursor], 0xEB);
    let original_pos = cursor + 2 + code[cursor + 1] as i8 as usize;
    // Every je lands on the side block:
    // mov ebx, [side_addr] ; mov ebp, ebx ; mov [created_addr], ebx ; jmp continue_va
    let side_pos = cursor + 2;
    for i in 0..CONTROL_MAP_SIDE_TAGS.len() {
        let operand = i * 9 + 8;
        let target = operand + 1 + code[operand] as i8 as usize;
        assert_eq!(target, side_pos);
    }
    assert_eq!(
        &code[side_pos..side_pos + 6],
        &[0x8B, 0x1D, 0x00, 0x00, 0x00, 0x20]
    );
    assert_eq!(&code[side_pos + 6..side_pos + 8], &[0x89, 0xDD]);
    assert_eq!(
        &code[side_pos + 8..side_pos + 14],
        &[0x89, 0x1D, 0x10, 0x00, 0x00, 0x20],
        "the resolved side is recorded for the created-vs-expected diagnostic"
    );
    assert_eq!(code[side_pos + 14], 0xE9);
    let rel = i32::from_le_bytes([
        code[side_pos + 15],
        code[side_pos + 16],
        code[side_pos + 17],
        code[side_pos + 18],
    ]);
    assert_eq!(
        stub_va
            .wrapping_add((side_pos + 19) as u32)
            .wrapping_add(rel as u32),
        continue_va
    );
    // Every other record starts with the original manager's size calculation.
    let tail = original_pos + CONTROL_MAP_RT_SIDE_STOLEN_LEN;
    assert_eq!(&code[original_pos..tail], &CONTROL_MAP_RT_SIDE_STOLEN);
    // The road-stamp mip-chain block follows the stolen bytes unconditionally: it is the
    // production fix for the 32 m road-height cells at 8 km, not a probe-gated experiment.
    let s = &code[tail..];
    assert_eq!(s.len(), 388);
    // mov ecx, [mip_scale_addr] ; cmp ecx, 2/4/8/16 ; je shift_1..4 ; jmp exit
    assert_eq!(&s[..6], &[0x8B, 0x0D, 0x20, 0x00, 0x00, 0x20]);
    for (i, scale) in [2u8, 4, 8, 16].into_iter().enumerate() {
        let at = 6 + i * 5;
        assert_eq!(&s[at..at + 3], &[0x83, 0xF9, scale]);
        assert_eq!(s[at + 3], 0x74);
        let operand = at + 4;
        assert_eq!(operand + 1 + usize::from(s[operand]), 31 + i * 4);
    }
    assert_eq!(s[26], 0xE9);
    assert_eq!(
        i32::from_le_bytes(s[27..31].try_into().unwrap()),
        s.len() as i32 - 31
    );
    for (i, shift) in [1u8, 2, 3, 4].into_iter().enumerate() {
        let at = 31 + i * 4;
        assert_eq!(&s[at..at + 2], &[0xB1, shift]);
        assert_eq!(s[at + 2], 0xEB);
        assert_eq!(at + 4 + usize::from(s[at + 3]), 47);
    }
    // Eight stock records in render-script order: colour and depth at levels 1..3, colour
    // only at levels 4..5; both dimensions must be retail before the shift, and every
    // failure path jumps to the block end.
    let mut cursor = 47;
    for level in 1..=5u32 {
        let expected = 512u32 >> level;
        let names = ["controlMapRT_Mip", "controlMapDepth_Mip"];
        for name in names.into_iter().take(if level <= 3 { 2 } else { 1 }) {
            let tag = simoder_core::fnv1_name_hash(&format!("{name}{level}"));
            assert_eq!(&s[cursor..cursor + 3], &[0x81, 0x7E, 0x10]);
            assert_eq!(&s[cursor + 3..cursor + 7], &tag.to_le_bytes());
            assert_eq!(s[cursor + 7], 0x75);
            assert_eq!(cursor + 9 + usize::from(s[cursor + 8]), cursor + 42);
            assert_eq!(&s[cursor + 9..cursor + 11], &[0x81, 0xFB]);
            assert_eq!(&s[cursor + 11..cursor + 15], &expected.to_le_bytes());
            assert_eq!(&s[cursor + 15..cursor + 17], &[0x0F, 0x85]);
            let ebx_exit = i32::from_le_bytes(s[cursor + 17..cursor + 21].try_into().unwrap());
            assert_eq!(cursor + 21 + ebx_exit as usize, s.len());
            assert_eq!(&s[cursor + 21..cursor + 23], &[0x81, 0xFD]);
            assert_eq!(&s[cursor + 23..cursor + 27], &expected.to_le_bytes());
            assert_eq!(&s[cursor + 27..cursor + 29], &[0x0F, 0x85]);
            let ebp_exit = i32::from_le_bytes(s[cursor + 29..cursor + 33].try_into().unwrap());
            assert_eq!(cursor + 33 + ebp_exit as usize, s.len());
            assert_eq!(&s[cursor + 33..cursor + 37], &[0xD3, 0xE3, 0x89, 0xDD]);
            assert_eq!(s[cursor + 37], 0xE9);
            let done_exit = i32::from_le_bytes(s[cursor + 38..cursor + 42].try_into().unwrap());
            assert_eq!(cursor + 42 + done_exit as usize, s.len());
            cursor += 42;
        }
    }
    assert_eq!(cursor, s.len() - 5, "records end at the trailing jump");
    assert_eq!(
        &s[cursor..],
        &[0xE9, 0, 0, 0, 0],
        "non-matching tail falls through to exit"
    );
    assert_eq!(original_pos, side_pos + 19);
}

/// The appended mip block only acts for factors 2/4/8/16 and only when the record is one of the
/// eight stock tags at both retail dimensions. Any other factor (retail 1, unsupported 3/5, 0),
/// a non-stock tag, or a pre-expanded/already-scaled descriptor (e.g. the compiled Surface
/// RenderScript lane's `control/2` Mip1 = 2048) jumps to the block end with `EBX`/`EBP`
/// untouched; the control-family tags bypass the block entirely in the parent stub.
#[test]
fn control_mip_scale_stub_skips_other_factors_non_stock_and_pre_expanded_records() {
    let mut s = Vec::new();
    emit_control_mip_scale_stub(&mut s, 0x2000_0020);
    assert_eq!(s.len(), 388);
    // Factor preamble: only 2/4/8/16 select a shift; 1, 3, 5, 0 and larger fall to `jmp exit`.
    assert_eq!(&s[..6], &[0x8B, 0x0D, 0x20, 0x00, 0x00, 0x20]);
    for (i, scale) in [2u8, 4, 8, 16].into_iter().enumerate() {
        assert_eq!(&s[6 + i * 5..9 + i * 5], &[0x83, 0xF9, scale]);
    }
    assert_eq!(s[26], 0xE9, "other factors jump to exit");
    assert_eq!(
        i32::from_le_bytes(s[27..31].try_into().unwrap()),
        s.len() as i32 - 31
    );
    // Every stock record requires BOTH dimensions to equal the retail side before shifting;
    // a pre-expanded record (Mip1 2048, etc.) hits `jne exit` and stays untouched.
    let mut cursor = 47;
    let mut records = 0;
    for level in 1..=5u32 {
        let expected = 512u32 >> level;
        let names = ["controlMapRT_Mip", "controlMapDepth_Mip"];
        for name in names.into_iter().take(if level <= 3 { 2 } else { 1 }) {
            let tag = simoder_core::fnv1_name_hash(&format!("{name}{level}"));
            assert_eq!(&s[cursor + 3..cursor + 7], &tag.to_le_bytes());
            assert_eq!(
                cursor + 9 + usize::from(s[cursor + 8]),
                cursor + 42,
                "non-stock tag skips to next"
            );
            assert_eq!(&s[cursor + 11..cursor + 15], &expected.to_le_bytes());
            assert_eq!(
                &s[cursor + 15..cursor + 17],
                &[0x0F, 0x85],
                "EBX guard is rel32"
            );
            let ebx_exit = i32::from_le_bytes(s[cursor + 17..cursor + 21].try_into().unwrap());
            assert_eq!(cursor + 21 + ebx_exit as usize, s.len());
            assert_eq!(&s[cursor + 23..cursor + 27], &expected.to_le_bytes());
            assert_eq!(
                &s[cursor + 27..cursor + 29],
                &[0x0F, 0x85],
                "EBP guard is rel32"
            );
            let ebp_exit = i32::from_le_bytes(s[cursor + 29..cursor + 33].try_into().unwrap());
            assert_eq!(cursor + 33 + ebp_exit as usize, s.len());
            cursor += 42;
            records += 1;
        }
    }
    assert_eq!(records, 8);
    assert_eq!(cursor, s.len() - 5);
    assert_eq!(&s[cursor..], &[0xE9, 0, 0, 0, 0], "non-matching tail exits");
}

#[test]
fn terrain_region_grid_scale_stub_is_gated_guarded_and_replays_the_clamp_cmp() {
    use super::super::terrain_mesh::{TERRAIN_REGION_BASE_X_CELLS, TERRAIN_REGION_BASE_Z_CELLS};

    let gate = GateAddresses {
        state_environment_adopter: 0x3000_0004,
        custom_active: 0x3000_0000,
        environment: 0x3000_0008,
        alternate_environment: 0x3000_0010,
        city_environment: 0x3000_0018,
        city_environment_known: 0x3000_001C,
        render_alias_environment: 0x3000_0020,
        instance_reject_log: 0,
        city_reject_log: 0,
    };
    let scale_addr = 0x2000_0020u32;
    let mut code = Vec::new();
    emit_terrain_region_grid_scale_stub(&mut code, scale_addr, gate);

    assert_eq!(code.len(), 120);
    assert!(
        code.len() < 128,
        "the stub must fit the rel8 range from the gate"
    );

    // gate: pushfd ; push eax ; cmp byte ptr [custom_active], 0 ; je vanilla
    assert_eq!(&code[0..2], &[0x9C, 0x50], "gate saves EFLAGS and EAX");
    assert_eq!(
        &code[2..4],
        &[0x80, 0x3D],
        "gate compares the profile flag byte"
    );
    assert_eq!(&code[4..8], &gate.custom_active.to_le_bytes());
    assert_eq!(code[8], 0x00);
    assert_eq!(code[9], 0x74, "gate: je vanilla on profile inactive");
    // The profile-only gate must not read the city-environment level.
    for city_word in [
        gate.environment,
        gate.alternate_environment,
        gate.city_environment,
        gate.city_environment_known,
    ] {
        assert_eq!(
            code.windows(4)
                .filter(|window| *window == city_word.to_le_bytes())
                .count(),
            0,
            "the region-grid gate must not read the city-context level"
        );
    }

    // Custom branch: pop eax ; popfd ; read the profile factor and branch 2 / 4 / skip.
    assert_eq!(&code[11..13], &[0x58, 0x9D], "custom restores EAX/EFLAGS");
    assert_eq!(&code[13..20], &[0x83, 0x3D, 0x20, 0x00, 0x00, 0x20, 0x02]);
    assert_eq!(code[20], 0x74, "factor == 2 -> scale2");
    assert_eq!(&code[22..29], &[0x83, 0x3D, 0x20, 0x00, 0x00, 0x20, 0x04]);
    assert_eq!(
        code[29], 0x75,
        "factor != 4 (1 or unexpected) -> replay only"
    );

    let cmp_field = |disp: [u8; 4], base: u32, shift: u8| {
        let mut bytes = vec![0x81, 0xBE];
        bytes.extend_from_slice(&disp);
        bytes.extend_from_slice(&base.to_le_bytes());
        bytes.extend_from_slice(&[0x75, 7, 0xC1, 0xA6]);
        bytes.extend_from_slice(&disp);
        bytes.push(shift);
        bytes
    };
    let x_field = [0x10, 0x51, 0x02, 0x00];
    let z_field = [0x14, 0x51, 0x02, 0x00];
    let mut expected = Vec::new();
    expected.extend_from_slice(&[0x9C, 0x50, 0x80, 0x3D]);
    expected.extend_from_slice(&gate.custom_active.to_le_bytes());
    expected.extend_from_slice(&[0x00, 0x74, 100]);
    expected.extend_from_slice(&[0x58, 0x9D, 0x83, 0x3D]);
    expected.extend_from_slice(&scale_addr.to_le_bytes());
    expected.extend_from_slice(&[0x02, 0x74, 49, 0x83, 0x3D]);
    expected.extend_from_slice(&scale_addr.to_le_bytes());
    expected.extend_from_slice(&[0x04, 0x75, 82]);
    expected.extend_from_slice(&cmp_field(x_field, TERRAIN_REGION_BASE_X_CELLS, 2));
    expected.extend_from_slice(&cmp_field(z_field, TERRAIN_REGION_BASE_Z_CELLS, 2));
    expected.extend_from_slice(&[0xEB, 42]);
    expected.extend_from_slice(&cmp_field(x_field, TERRAIN_REGION_BASE_X_CELLS, 1));
    expected.extend_from_slice(&cmp_field(z_field, TERRAIN_REGION_BASE_Z_CELLS, 1));
    expected.extend_from_slice(&[0xEB, 2]);
    expected.extend_from_slice(&[0x58, 0x9D]);
    expected.extend_from_slice(&[0x83, 0xBE, 0x10, 0x51, 0x02, 0x00, 0x06]);
    assert_eq!(code, expected, "exact region-grid stub byte image");

    // Resolve the rel8 targets and pin the branch graph.
    let rel8_target = |operand: usize| -> usize {
        (operand as isize + 1 + code[operand] as i8 as isize) as usize
    };
    assert_eq!(
        rel8_target(10),
        111,
        "gate miss lands on vanilla pop eax/popfd"
    );
    assert_eq!(&code[111..113], &[0x58, 0x9D]);
    assert_eq!(
        rel8_target(21),
        71,
        "factor 2 lands on the shift-by-1 block"
    );
    assert_eq!(
        rel8_target(30),
        113,
        "factor 1/unexpected lands on the replay cmp"
    );
    assert_eq!(
        rel8_target(42),
        50,
        "4x X guard skip lands on the 4x Z guard"
    );
    assert_eq!(
        rel8_target(61),
        69,
        "4x Z guard skip lands on the 4x jmp replay"
    );
    assert_eq!(rel8_target(70), 113, "4x block jumps to the replay cmp");
    assert_eq!(
        rel8_target(82),
        90,
        "2x X guard skip lands on the 2x Z guard"
    );
    assert_eq!(
        rel8_target(101),
        109,
        "2x Z guard skip lands on the 2x jmp replay"
    );
    assert_eq!(rel8_target(110), 113, "2x block jumps to the replay cmp");

    // The shared tail is the stolen retail comparison, with the retail 6 clamp operand; the
    // continuation at 0x007F_BB6D consumes its EFLAGS. Both branches restore EAX/EFLAGS, and
    // the body contains no other push/pop or GPR write: only the guarded memory shifts and the
    // replayed compare remain.
    assert_eq!(
        &code[113..],
        &[0x83, 0xBE, 0x10, 0x51, 0x02, 0x00, 0x06],
        "replayed retail cmp dword ptr [esi+0x25110], 6"
    );
    assert_eq!(code.windows(2).filter(|w| *w == [0x58, 0x9D]).count(), 2);
    assert_eq!(
        cmp_field(x_field, TERRAIN_REGION_BASE_X_CELLS, 2),
        vec![
            0x81, 0xBE, 0x10, 0x51, 0x02, 0x00, 0x3C, 0x00, 0x00, 0x00, 0x75, 0x07, 0xC1, 0xA6,
            0x10, 0x51, 0x02, 0x00, 0x02
        ]
    );
    assert_eq!(
        cmp_field(z_field, TERRAIN_REGION_BASE_Z_CELLS, 1),
        vec![
            0x81, 0xBE, 0x14, 0x51, 0x02, 0x00, 0x28, 0x00, 0x00, 0x00, 0x75, 0x07, 0xC1, 0xA6,
            0x14, 0x51, 0x02, 0x00, 0x01
        ]
    );
}
