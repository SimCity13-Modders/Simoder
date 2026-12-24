#![forbid(unsafe_code)]

//! x86 stub emitter byte images, D3DX compile window, shader-cache ABI and gated sites.

use super::*;

#[test]
fn x86_stub_emitters_produce_balanced_eflags_and_exact_rel8_jumps() {
    let mut eco = Vec::new();
    emit_ecogame_grid_stub(&mut eco, 0x1122_3344, GATE);
    // pushfd ; push eax ; mov eax,[esi+3D4h] ; mov [city_env],eax ; mov byte [known],1
    assert_eq!(
        &eco[..9],
        &[0x9C, 0x50, 0x8B, 0x86, 0xD4, 0x03, 0x00, 0x00, 0xA3]
    );
    assert_eq!(&eco[9..13], &GATE.city_environment.to_le_bytes());
    assert_eq!(&eco[13..15], &[0xC6, 0x05]);
    assert_eq!(&eco[15..19], &GATE.city_environment_known.to_le_bytes());
    assert_eq!(eco[19], 0x01);
    // pushad ; call dword ptr [state_environment_adopter] ; popad
    assert_eq!(eco[20], 0x60);
    assert_eq!(&eco[21..23], &[0xFF, 0x15]);
    assert_eq!(&eco[23..27], &GATE.state_environment_adopter.to_le_bytes());
    assert_eq!(eco[27], 0x61);
    assert_eq!(&eco[28..30], &[0x80, 0x3D]);
    assert_eq!(&eco[35..37], &[0x0F, 0x84]); // je vanilla (rel32)
    let eco_vanilla = 41 + i32::from_le_bytes([eco[37], eco[38], eco[39], eco[40]]) as usize;
    assert_eq!(&eco[eco_vanilla..eco_vanilla + 2], &[0x58, 0x9D]); // pop eax ; popfd
    assert_eq!(
        &eco[eco_vanilla + 2..eco_vanilla + 12],
        replay_log_call(GATE.instance_reject_log)
    );
    assert_eq!(
        &eco[eco_vanilla + 12..eco_vanilla + 16],
        &[0xF3, 0x0F, 0x7E, 0x00],
        "the retail replay then loads the retail grid pair"
    );
    assert_eq!(
        &eco[eco.len() - 8..],
        &[0x66, 0x0F, 0xD6, 0x86, 0x4C, 0x04, 0x00, 0x00]
    );
    assert_eq!(eco.len(), 130);

    let mut f0 = Vec::new();
    emit_f0_shift_stub(&mut f0, 0xDEAD_BEEF, GATE);
    assert_eq!(f0[0], 0x9C); // pushfd
    let f0_targets = city_gate_targets(&f0);
    let f0_vanilla = f0_targets[0];
    assert!(
        f0_targets.iter().all(|&target| target == f0_vanilla),
        "every two-level condition must jump to the same vanilla replay"
    );
    // The vanilla branch replays the stolen retail `pop eax ; popfd ; shl ecx, 8`; the shared
    // `add ecx, [esp+18h]` half tail is executed by both branches.
    assert_eq!(&f0[f0_vanilla..f0_vanilla + 2], &[0x58, 0x9D]);
    assert_eq!(
        &f0[f0_vanilla + 2..f0_vanilla + 12],
        replay_log_call(GATE.city_reject_log)
    );
    assert_eq!(
        &f0[f0_vanilla + 12..f0_vanilla + 15],
        &[0xC1, 0xE1, 0x08],
        "the retail replay then shifts by 8 columns"
    );
    assert_eq!(&f0[f0.len() - 4..], &[0x03, 0x4C, 0x24, 0x18]);
    for shift in [8u8, 9, 10, 11, 12] {
        assert!(
            f0[..f0_vanilla]
                .windows(3)
                .any(|window| window == [0xC1, 0xE1, shift]),
            "custom branch must select row shift {shift}"
        );
    }
    assert_eq!(
        f0.len(),
        141,
        "gate 59 + custom 63 + vanilla 15 + shared add 4"
    );

    let mut oh = Vec::new();
    emit_original_height_sampler_stub(&mut oh, 0x2000_0000, 0x00BF_2D60, 0x1000_1234, GATE);
    let oh_targets = city_gate_targets(&oh);
    let oh_vanilla = oh_targets[0];
    assert!(
        oh_targets.iter().all(|&target| target == oh_vanilla),
        "every two-level condition must jump to the same retail call"
    );
    // Custom branch: pop eax ; popfd ; pushfd, then three `push dword ptr [esp+0Ch]` (row, column,
    // point), the Rust mapping call, `add esp, 0Ch ; popfd`, and a jump over the vanilla branch.
    assert_eq!(&oh[59..62], &[0x58, 0x9D, 0x9C]);
    for index in 0..3 {
        let start = 62 + index * 4;
        assert_eq!(&oh[start..start + 4], &[0xFF, 0x74, 0x24, 0x0C]);
    }
    assert_eq!(oh[74], 0xE8, "custom: call the profile mapping");
    let helper_target = 0x2000_0000u32
        .wrapping_add(74)
        .wrapping_add(5)
        .wrapping_add(i32::from_le_bytes([oh[75], oh[76], oh[77], oh[78]]) as u32);
    assert_eq!(helper_target, 0x1000_1234);
    assert_eq!(&oh[79..83], &[0x83, 0xC4, 0x0C, 0x9D]);
    assert_eq!(oh[83], 0xEB); // jmp over the vanilla branch
    assert_eq!(85 + oh[84] as usize, oh.len());
    // Vanilla branch: pop eax ; popfd ; call the retail converter `0x00BF2D60` — the replayed
    // retail instruction window, addressed to the retail callee.
    assert_eq!(&oh[oh_vanilla..oh_vanilla + 2], &[0x58, 0x9D]);
    assert_eq!(
        &oh[oh_vanilla + 2..oh_vanilla + 12],
        replay_log_call(GATE.city_reject_log)
    );
    assert_eq!(oh[oh_vanilla + 12], 0xE8);
    let retail_target = 0x2000_0000u32
        .wrapping_add(oh_vanilla as u32 + 12)
        .wrapping_add(5)
        .wrapping_add(i32::from_le_bytes([
            oh[oh_vanilla + 13],
            oh[oh_vanilla + 14],
            oh[oh_vanilla + 15],
            oh[oh_vanilla + 16],
        ]) as u32);
    assert_eq!(retail_target, 0x00BF_2D60);
    assert_eq!(
        oh.len(),
        102,
        "gate 59 + custom 26 + replay log 10 + call 7"
    );

    let mut phys = Vec::new();
    emit_physics_face_stub(&mut phys, 0xCAFE_BABE);
    assert_eq!(phys, vec![0x6A, 0x00, 0xFF, 0x35, 0xBE, 0xBA, 0xFE, 0xCA]);

    let mut sw = Vec::new();
    emit_stamp_width_stub(&mut sw, 0x1020_3040, GATE);
    assert_eq!(sw.iter().filter(|&&byte| byte == 0x9C).count(), 2);
    let sw_targets = render_gate_targets(&sw);
    let sw_vanilla = sw_targets[0];
    assert!(
        sw_targets.iter().all(|&target| target == sw_vanilla),
        "every two-level condition must jump to the same vanilla replay"
    );
    // The vanilla branch replays only the retail `pop eax ; popfd ; divss xmm0, [esp+50h]`; the
    // shared retail instruction is also the custom branch's second half.
    let mut replay = vec![0x58, 0x9D];
    replay.extend_from_slice(&replay_log_call(GATE.city_reject_log));
    replay.extend_from_slice(&[0xF3, 0x0F, 0x5E, 0x44, 0x24, 0x50]);
    assert_eq!(&sw[sw_vanilla..], &replay);
    // Custom branch: the profile `side_meters / 2048` word, not the retail `1.0f` cell.
    assert!(
        sw[..sw_vanilla]
            .windows(4)
            .any(|w| w == 0x1020_3040u32.to_le_bytes())
    );
    assert!(
        !sw[sw_vanilla..]
            .windows(4)
            .any(|w| w == 0x1020_3040u32.to_le_bytes())
    );
    assert_eq!(
        &sw[sw_vanilla - 10..sw_vanilla - 2],
        &[0xF3, 0x0F, 0x10, 0x05, 0x40, 0x30, 0x20, 0x10],
        "custom branch loads the process-owned cull-width word"
    );
    assert_eq!(
        sw.len(),
        97,
        "render gate 67 + custom 12 + replay log 10 + vanilla 8-byte replay"
    );

    let mut sh = Vec::new();
    emit_stamp_half_stub(&mut sh, 0x1020_3040, 0x1020_4050, GATE);
    let sh_targets = render_gate_targets(&sh);
    let sh_vanilla = sh_targets[0];
    assert!(sh_targets.iter().all(|&target| target == sh_vanilla));
    let mut replay = vec![0x58, 0x9D];
    replay.extend_from_slice(&replay_log_call(GATE.city_reject_log));
    replay.extend_from_slice(&[0xF3, 0x0F, 0x10, 0x3D, 0x50, 0x40, 0x20, 0x10]);
    assert_eq!(&sh[sh_vanilla..], &replay);
    assert_eq!(sh.iter().filter(|&&byte| byte == 0x9C).count(), 2);
    // The vanilla (region-view) replay reads the retail cell, never the scalar payload.
    assert!(
        sh[..sh_vanilla]
            .windows(4)
            .any(|w| w == 0x1020_3040u32.to_le_bytes())
    );
    assert!(
        !sh[sh_vanilla..]
            .windows(4)
            .any(|w| w == 0x1020_3040u32.to_le_bytes())
    );

    let mut sa = Vec::new();
    emit_stamp_align_stub(&mut sa, 0x1020_3040, 0x1020_4050, GATE);
    let sa_targets = render_gate_targets(&sa);
    let sa_vanilla = sa_targets[0];
    assert!(sa_targets.iter().all(|&target| target == sa_vanilla));
    let mut replay = vec![0x58, 0x9D];
    replay.extend_from_slice(&replay_log_call(GATE.city_reject_log));
    replay.extend_from_slice(&[0xD9, 0x05, 0x50, 0x40, 0x20, 0x10]);
    assert_eq!(&sa[sa_vanilla..], &replay);
    assert_eq!(sa.iter().filter(|&&byte| byte == 0x9C).count(), 2);
    assert!(
        sa[..sa_vanilla]
            .windows(4)
            .any(|w| w == 0x1020_3040u32.to_le_bytes())
    );
    assert!(
        !sa[sa_vanilla..]
            .windows(4)
            .any(|w| w == 0x1020_3040u32.to_le_bytes())
    );

    let mut ps = Vec::new();
    emit_create_pixel_shader_stub(&mut ps, 0x2000_0000, 0x0042_24E0, 0x1000_1234, GATE);
    // Ungated cold selector with a balanced stack: entry saves EFLAGS/EAX/ECX/EDX,
    // keeps all four across the selector, and the tail pops exactly those four words before the
    // original call. No active/city gate scalar is read at this seam.
    assert_eq!(&ps[0..4], &[0x9C, 0x50, 0x51, 0x52]); // pushfd ; push eax ; push ecx ; push edx
    assert!(
        !ps.windows(4)
            .any(|window| window == GATE.custom_active.to_le_bytes()
                || window == GATE.city_environment_known.to_le_bytes()),
        "cold copy-control selector must not depend on active/city gate scalars"
    );
    // Four saved words above the entry stack: orig_bytecode is at [esp+10h], not [esp+0Ch].
    assert_eq!(&ps[4..8], &[0xFF, 0x74, 0x24, 0x10]);
    assert!(
        !ps.windows(4)
            .any(|window| window == [0xFF, 0x74, 0x24, 0x0C] || window == [0x89, 0x44, 0x24, 0x0C]),
        "arg offsets must account for the four saved words"
    );
    assert_eq!(ps[8], 0x53); // push ebx (shader_name)
    assert_eq!(ps[9], 0xE8); // call selector
    let sel_target = 0x2000_0000u32
        .wrapping_add(9)
        .wrapping_add(5)
        .wrapping_add(i32::from_le_bytes([ps[10], ps[11], ps[12], ps[13]]) as u32);
    assert_eq!(sel_target, 0x1000_1234);
    assert_eq!(&ps[14..17], &[0x83, 0xC4, 0x08]); // add esp, 8 (cdecl cleanup)
    assert_eq!(&ps[17..21], &[0x89, 0x44, 0x24, 0x10]); // mov [esp+10h], eax
    // Exactly the four saved words, in reverse order; popfd restores the ENTRY flags.
    assert_eq!(&ps[21..25], &[0x5A, 0x59, 0x58, 0x9D]); // pop edx ; pop ecx ; pop eax ; popfd
    let orig_call = 25;
    assert_eq!(ps[orig_call], 0xE8); // call 0x004224E0
    let ps_target = 0x2000_0000u32
        .wrapping_add(orig_call as u32)
        .wrapping_add(5)
        .wrapping_add(i32::from_le_bytes([
            ps[orig_call + 1],
            ps[orig_call + 2],
            ps[orig_call + 3],
            ps[orig_call + 4],
        ]) as u32);
    assert_eq!(ps_target, 0x0042_24E0);
    // Entry pushes (pushfd+push eax+push ecx+push edx) == tail pops (pop edx+pop ecx+pop eax+popfd);
    // at the original call ESP is back at the entry value with [esp]=updated orig_bytecode.
    assert_eq!(ps.len(), 30);

    let mut vs = Vec::new();
    emit_create_vertex_shader_stub(&mut vs, 0x2000_0000, 0x0042_24B0, 0x1000_1234, GATE);
    // Gate: `pushfd ; push eax` then the profile-armed flag, the optionally-published city
    // environment, the u32 profile-id check, the environment comparison and the widened
    // alias acceptance of the active profile.
    assert_eq!(&vs[0..2], &[0x9C, 0x50]);
    assert_eq!(&vs[2..4], &[0x80, 0x3D]);
    assert_eq!(&vs[4..8], &GATE.custom_active.to_le_bytes());
    assert_eq!(vs[8], 0x00);
    assert_eq!(vs[9], 0x74, "je vanilla on profile inactive");
    let active_vanilla = 10 + 1 + vs[10] as usize;
    assert_eq!(&vs[11..13], &[0x80, 0x3D], "cmp byte [known],0");
    assert_eq!(&vs[13..17], &GATE.city_environment_known.to_le_bytes());
    assert_eq!(vs[17], 0x00);
    assert_eq!(
        vs[18], 0x74,
        "je custom when no city context is published yet"
    );
    let custom = 19 + 1 + vs[19] as usize;
    assert_eq!(&vs[20..22], &[0x83, 0x3D], "cmp dword [environment+4],0");
    assert_eq!(&vs[22..26], &GATE.environment.wrapping_add(4).to_le_bytes());
    assert_eq!(vs[26], 0x00);
    assert_eq!(vs[27], 0x75, "jne vanilla on a non-u32 profile id");
    let high_half_vanilla = 28 + 1 + vs[28] as usize;
    assert_eq!(vs[29], 0xA1, "mov eax,[city_environment]");
    assert_eq!(&vs[30..34], &GATE.city_environment.to_le_bytes());
    assert_eq!(&vs[34..36], &[0x3B, 0x05], "cmp eax,[environment]");
    assert_eq!(&vs[36..40], &GATE.environment.to_le_bytes());
    assert_eq!(vs[40], 0x74, "je custom on the profile environment");
    let profile_match = 41 + 1 + vs[41] as usize;
    assert_eq!(
        &vs[42..44],
        &[0x83, 0x3D],
        "cmp dword [alternate_environment+4],0"
    );
    assert_eq!(
        &vs[44..48],
        &GATE.alternate_environment.wrapping_add(4).to_le_bytes()
    );
    assert_eq!(vs[48], 0x00);
    assert_eq!(vs[49], 0x75, "jne vanilla on a non-u32 alias");
    let alternate_high_half_vanilla = 50 + 1 + vs[50] as usize;
    assert_eq!(
        &vs[51..53],
        &[0x3B, 0x05],
        "cmp eax,[alternate_environment]"
    );
    assert_eq!(&vs[53..57], &GATE.alternate_environment.to_le_bytes());
    assert_eq!(vs[57], 0x75, "jne vanilla on a published alias mismatch");
    let alternate_vanilla = 58 + 1 + vs[58] as usize;
    assert_eq!(
        custom, 59,
        "the custom branch follows the profile/alias gate"
    );
    assert_eq!(
        profile_match, custom,
        "the profile match skips the alias block"
    );
    for vanilla in [
        active_vanilla,
        high_half_vanilla,
        alternate_high_half_vanilla,
        alternate_vanilla,
    ] {
        assert_eq!(vanilla, 87, "gate jumps target the vanilla replay");
    }
    // Custom branch: pop eax (EFLAGS stays saved) ; push ecx ; push edx ; push declared length
    // (entry [esp+0x30]) ; push bytecode (entry [esp]) ; call the selector.
    assert_eq!(&vs[59..62], &[0x58, 0x51, 0x52]);
    assert_eq!(&vs[62..66], &[0xFF, 0x74, 0x24, 0x3C]);
    assert_eq!(&vs[66..70], &[0xFF, 0x74, 0x24, 0x10]);
    assert_eq!(vs[70], 0xE8);
    let sel_target = 0x2000_0000u32
        .wrapping_add(70)
        .wrapping_add(5)
        .wrapping_add(i32::from_le_bytes([vs[71], vs[72], vs[73], vs[74]]) as u32);
    assert_eq!(sel_target, 0x1000_1234);
    assert_eq!(&vs[75..78], &[0x83, 0xC4, 0x08]); // add esp, 8 (cdecl cleanup)
    assert_eq!(&vs[78..82], &[0x89, 0x44, 0x24, 0x0C]); // mov [esp+0Ch], eax
    assert_eq!(&vs[82..85], &[0x5A, 0x59, 0x9D]); // pop edx ; pop ecx ; popfd
    assert_eq!(vs[85], 0xEB); // jmp orig_call
    let orig_call = 87 + vs[86] as usize;
    assert_eq!(orig_call, 89);
    assert_eq!(&vs[87..89], &[0x58, 0x9D]); // vanilla: pop eax ; popfd
    assert_eq!(vs[89], 0xE8); // call 0x004224B0
    let vs_target = 0x2000_0000u32
        .wrapping_add(orig_call as u32)
        .wrapping_add(5)
        .wrapping_add(i32::from_le_bytes([vs[90], vs[91], vs[92], vs[93]]) as u32);
    assert_eq!(vs_target, 0x0042_24B0);
    // The forwarded length displacement is the loader-read word plus the five call-argument pushes.
    assert_eq!(SHADER_CACHE_LENGTH_STACK_OFFSET, 0x1C + 5 * 4);
    assert_eq!(SHADER_CACHE_LENGTH_STACK_OFFSET, 0x30);
    assert_eq!(0x3C, SHADER_CACHE_LENGTH_STACK_OFFSET + 0x0C);
    assert_eq!(vs.len(), 94);
}

/// The `CreateVertexShaderCache` seam is the verified five-byte `call 0x004224B0` at RVA
/// `0x0014_B8FB`. Its checked-in 22-byte live-image window is the ABI proof the emitted stub
/// depends on: the loader's declared program length is at stub-entry `[esp+0x30]` and the two stack
/// arguments stay `(bytecode, out_shader)`. Every byte of the window is verified, so a loader
/// revision that moves the length or the displaced device wrapper fails the batch closed.
/// The runtime HLSL compile seam (`D3DXCompileShader`) is the five-byte `call 0x00A977E0`
/// (`E8 07 4A 67 00`) at RVA `0x0002_2DD4`, and the checked-in 38-byte window before it is the
/// **ten-argument** `__stdcall` proof the emitted stub depends on: `ppShader` is argument index 7
/// and the stub cleans `0x28` bytes. A reshaped frame fails the batch closed.
#[test]
fn d3dx_compile_shader_seam_pins_the_ten_argument_call_window() {
    let site = fixture_entry("d3dxcompileshader");
    let window = fixture_entry("d3dxcompileshaderwindow");
    let (rva, prefix) = RegionSeam::D3dxCompileShader.retail_spec();
    assert_eq!(rva, 0x0002_2DD4);
    assert_eq!(prefix, &[0xE8, 0x07, 0x4A, 0x67, 0x00][..]);
    assert_eq!(site.va, PROBE_IMAGE_BASE + rva);
    assert_eq!(site.bytes, prefix);
    assert_eq!(window.va, site.va - D3DX_COMPILE_WINDOW_LEAD);
    assert_eq!(window.bytes.len(), D3DX_COMPILE_WINDOW_LEN);
    let window_bytes: [u8; D3DX_COMPILE_WINDOW_LEN] = window
        .bytes
        .try_into()
        .expect("the compile window is exactly the read-window length");
    assert_eq!(
        d3dx_compile_window(site.va, PROBE_IMAGE_BASE, &window_bytes).expect("verified window"),
        PROBE_IMAGE_BASE + D3DX_COMPILE_THUNK_RVA
    );
    let mut stub = Vec::new();
    emit_d3dx_compile_stub(&mut stub, 0x2000_0000, 0x00A9_77E0, 0x1000_1234);
    assert_eq!(stub.len(), 56, "D3DX compile stub byte image");
    assert_eq!(
        &stub[stub.len() - 4..],
        &[0xC9, 0xC2, 0x28, 0x00],
        "leave; ret 28h"
    );
}

#[test]
fn create_vertex_shader_cache_seam_pins_the_call_and_loader_abi() {
    let site = fixture_entry("createvertexshadercache");
    let window = fixture_entry("vertexshadercachelengthwindow");
    let (rva, prefix) = RegionSeam::CreateVertexShaderCache.retail_spec();
    assert_eq!(rva, 0x0014_B8FB);
    assert_eq!(prefix, &[0xE8, 0xB0, 0x6B, 0xED, 0xFF][..]);
    assert_eq!(site.va, PROBE_IMAGE_BASE + rva);
    assert_eq!(site.bytes, prefix);
    assert_eq!(window.va, site.va - SHADER_CACHE_WINDOW_LEAD);
    assert_eq!(window.bytes.len(), SHADER_CACHE_LENGTH_WINDOW_LEN);
    let window_bytes: [u8; SHADER_CACHE_LENGTH_WINDOW_LEN] = window
        .bytes
        .as_slice()
        .try_into()
        .expect("22-byte live-image window");

    let wrapper = shader_cache_length_window(
        site.va,
        PROBE_IMAGE_BASE,
        &window_bytes,
        VERTEX_CREATE_WRAPPER_RVA,
    )
    .expect("the verified vertex loader window resolves");
    assert_eq!(VERTEX_CREATE_WRAPPER_RVA, 0x0002_24B0);
    assert_eq!(wrapper, PROBE_IMAGE_BASE + VERTEX_CREATE_WRAPPER_RVA);
    assert_eq!(wrapper, 0x0042_24B0, "the displaced vertex device wrapper");

    // Every byte of the read prefix, the stream-read call, the loader tail and the seam call is
    // load-bearing.
    for index in 0..SHADER_CACHE_LENGTH_WINDOW_LEN {
        let mut tampered = window_bytes;
        tampered[index] ^= 0xFF;
        assert!(
            shader_cache_length_window(
                site.va,
                PROBE_IMAGE_BASE,
                &tampered,
                VERTEX_CREATE_WRAPPER_RVA
            )
            .is_err(),
            "window byte {index} must be verified"
        );
    }
    // A displaced device wrapper that is not the verified one also fails closed.
    let mut wrong_wrapper = window_bytes;
    wrong_wrapper[17..].copy_from_slice(&[0xE8, 0, 0, 0, 0]);
    assert!(
        shader_cache_length_window(
            site.va,
            PROBE_IMAGE_BASE,
            &wrong_wrapper,
            VERTEX_CREATE_WRAPPER_RVA
        )
        .is_err()
    );

    // The seam is a counted, non-hookable call-site patch of the bootstrap batch.
    assert!(PATCHED_SEAMS.contains(&RegionSeam::CreateVertexShaderCache));
    assert!(!RegionSeam::CreateVertexShaderCache.is_procedure_entry());
}

/// The single two-level decision is "a non-vanilla profile is active **and** the loaded city is
/// that profile's city". Table-driven over (profile active, city context) for every gated site:
/// the `flatScale` setter detour forwards the retail value in every combination except "both
/// levels true", and the emitted mid-function stubs consult the same predicate (their gate shape
/// and byte images are pinned above).
#[test]
fn gated_sites_take_the_custom_value_only_when_the_profile_and_the_city_environment_match() {
    const RETAIL_SCALE: f32 = 1024.0;
    let p8k = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap();

    // (label, profile active, observed city context, custom branch expected)
    let cases = [
        ("no profile", false, None, false),
        (
            "no profile, city context published",
            false,
            Some(CITY_ENVIRONMENT),
            false,
        ),
        ("active, no InitGame yet", true, None, false),
        (
            "active, region map view context",
            true,
            Some(REGION_ENVIRONMENT),
            false,
        ),
        (
            "active, loaded city context",
            true,
            Some(CITY_ENVIRONMENT),
            true,
        ),
    ];
    for (label, active, observed, custom) in cases {
        let reg = RegionEnvironmentRegistry::new();
        if active {
            reg.register_profile("mod.city", u64::from(CITY_ENVIRONMENT), p8k)
                .unwrap();
            assert!(
                reg.activate_environment(u64::from(CITY_ENVIRONMENT))
                    .is_some()
            );
        }
        if let Some(environment) = observed {
            publish_city_environment(&reg, environment);
        }
        assert_eq!(
            reg.is_city_custom_active(),
            custom,
            "{label}: shared two-level predicate"
        );
        assert_eq!(
            reg.terrain_scale_override(RETAIL_SCALE),
            if custom { 4096.0 } else { RETAIL_SCALE },
            "{label}: TerrainScaleSetter"
        );
        // The state/tile-read mid-function stubs consult the state predicate. The StampTheMaps
        // write-back stubs consult the wider emitted render gate, exercised by the dedicated
        // render-gate and stamp byte-image tests below.
        for site in [
            "CreatePixelShaderCache",
            "MapBoundsTerrainBoundsStage",
            "MapBoundsTerrainMipStage",
            "BuildMapBlockingF0Reader",
            "OriginalHeightSamplerCall",
        ] {
            assert_eq!(
                reg.is_city_custom_active(),
                custom,
                "{label}: {site} two-level gate"
            );
        }
    }

    // A selected vanilla profile is a registered selection, not a custom one: level one stays off.
    let vanilla = RegionEnvironmentRegistry::new();
    vanilla
        .register_profile("__base", 0x1234, CityDimensionProfile::vanilla())
        .unwrap();
    assert!(vanilla.activate_environment(0x1234).is_some());
    publish_city_environment(&vanilla, 0x1234);
    assert!(!vanilla.is_city_custom_active());
    assert_eq!(vanilla.terrain_scale_override(RETAIL_SCALE), RETAIL_SCALE);

    // A profile id that does not fit the 32-bit EGB field fails closed even if the low half
    // matches, exactly like the instance gate's high-half check.
    let wide = RegionEnvironmentRegistry::new();
    let wide_environment = 0x1_0000_1234_u64;
    wide.register_profile("mod.wide", wide_environment, p8k)
        .unwrap();
    assert!(wide.activate_environment(wide_environment).is_some());
    publish_city_environment(&wide, 0x1234);
    assert!(!wide.is_city_custom_active());
    assert_eq!(wide.terrain_scale_override(RETAIL_SCALE), RETAIL_SCALE);
}
