#![forbid(unsafe_code)]

//! D3DX compile stub window, push-list and emitted-byte tests.

use super::*;

fn retail_window(image_base: u32) -> [u8; D3DX_COMPILE_WINDOW_LEN] {
    let site_va = 0x0042_2DD4u32;
    let mut window = [0u8; D3DX_COMPILE_WINDOW_LEN];
    window[..D3DX_COMPILE_PUSHES.len()].copy_from_slice(&D3DX_COMPILE_PUSHES);
    let site = D3DX_COMPILE_WINDOW_LEAD as usize;
    window[site] = 0xE8;
    let target = image_base.wrapping_add(D3DX_COMPILE_THUNK_RVA);
    let rel = target.wrapping_sub(site_va.wrapping_add(5)) as i32;
    window[site + 1..site + 5].copy_from_slice(&rel.to_le_bytes());
    window
}

#[test]
fn compile_window_proves_the_ten_argument_frame_and_the_thunk() {
    let image_base = 0x0040_0000;
    let window = retail_window(image_base);
    assert_eq!(
        d3dx_compile_window(0x0042_2DD4, image_base, &window).expect("verified window"),
        image_base.wrapping_add(D3DX_COMPILE_THUNK_RVA)
    );
}

#[test]
fn compile_window_fails_closed_on_a_reshaped_argument_frame() {
    let image_base = 0x0040_0000;
    // A nine-argument frame (the analysis' earlier reading) drops one leading `6A 00` push.
    let mut window = retail_window(image_base);
    window.copy_within(2.., 0);
    assert!(d3dx_compile_window(0x0042_2DD4, image_base, &window).is_err());
}

#[test]
fn compile_window_fails_closed_on_a_different_callee() {
    let image_base = 0x0040_0000;
    let mut window = retail_window(image_base);
    let site = D3DX_COMPILE_WINDOW_LEAD as usize;
    window[site + 1] = window[site + 1].wrapping_add(4);
    assert!(d3dx_compile_window(0x0042_2DD4, image_base, &window).is_err());
}

#[test]
fn compile_stub_replays_the_frame_and_cleans_the_ten_arguments() {
    let stub_base_va = 0x1000_0000u32;
    let mut code = Vec::new();
    emit_d3dx_compile_stub(&mut code, stub_base_va, 0x00A9_77E0, 0x1000_1000);
    assert_eq!(&code[..3], &[0x55, 0x8B, 0xEC], "stub frame");
    // Ten pushes from [ebp+2Ch] down to [ebp+08h]; the tenth is the source pointer.
    let mut cursor = 3;
    for step in 0..10u8 {
        assert_eq!(&code[cursor..cursor + 3], &[0xFF, 0x75, 0x2C - 4 * step]);
        cursor += 3;
    }
    // The third push (argument index 7) is the ppShader slot the stub publishes into.
    assert_eq!(&code[3 + 2 * 3..3 + 2 * 3 + 3], &[0xFF, 0x75, 0x24]);
    assert_eq!(code[cursor], 0xE8);
    let call_rel = i32::from_le_bytes(code[cursor + 1..cursor + 5].try_into().unwrap());
    let call_target = stub_base_va
        .wrapping_add(cursor as u32)
        .wrapping_add(5)
        .wrapping_add(call_rel as u32);
    assert_eq!(
        call_target, 0x00A9_77E0,
        "the original callee is re-entered"
    );
    assert_eq!(
        &code[code.len() - 4..],
        &[0xC9, 0xC2, 0x28, 0x00],
        "leave; ret 28h"
    );
}
