#![forbid(unsafe_code)]

//! EcoGame and map-bounds stub byte images, live image slices and loader seam failures.

use super::*;

/// The `EcoGameBounds` stub must match the reviewed byte image: one `pushfd`/`push eax` instance
/// gate that first publishes the instance environment as the city context
/// (`mov [city_environment], eax` / `mov byte [known], 1`) and then checks `custom_active`, the
/// profile-id high half zero, and `[esi+0x3D4]` against the profile low half; a custom branch that
/// pops the gate, writes the six-float `PlayArea` mirror and the stolen `[esi+434h]` store, then
/// jumps to the shared `add esp, 0Ch`; and a vanilla branch that replays the 11 stolen retail
/// bytes. Every jump is `rel32`; both paths are stack-neutral.
#[test]
fn ecogame_bounds_stub_matches_the_exact_expected_byte_image() {
    const BOUNDS: u32 = 0x1122_3344;
    /// Byte offset of the vanilla replay branch and of the shared retail cleanup.
    const VANILLA: usize = 166;
    const COMMON: usize = 186;
    /// Byte offset where the alternate-environment compare hands off to the custom branch.
    const MATCHED: usize = 91;

    let mut code = Vec::new();
    emit_ecogame_bounds_stub(&mut code, BOUNDS, GATE);

    let mut expected = vec![0x9C, 0x50, 0x8B, 0x86, 0xD4, 0x03, 0x00, 0x00, 0xA3];
    expected.extend_from_slice(&GATE.city_environment.to_le_bytes());
    expected.extend_from_slice(&[0xC6, 0x05]);
    expected.extend_from_slice(&GATE.city_environment_known.to_le_bytes());
    expected.push(0x01);
    // pushad ; call dword ptr [state_environment_adopter] ; popad
    expected.push(0x60);
    expected.extend_from_slice(&[0xFF, 0x15]);
    expected.extend_from_slice(&GATE.state_environment_adopter.to_le_bytes());
    expected.push(0x61);
    expected.extend_from_slice(&[0x80, 0x3D]);
    expected.extend_from_slice(&GATE.custom_active.to_le_bytes());
    expected.push(0x00);
    expected.extend_from_slice(&[0x0F, 0x84]);
    expected.extend_from_slice(&((VANILLA as i32) - 41).to_le_bytes()); // je vanilla
    expected.extend_from_slice(&[0x83, 0x3D]);
    expected.extend_from_slice(&GATE.environment.wrapping_add(4).to_le_bytes());
    expected.push(0x00);
    expected.extend_from_slice(&[0x0F, 0x85]);
    expected.extend_from_slice(&((VANILLA as i32) - 54).to_le_bytes()); // jne vanilla
    expected.extend_from_slice(&[0x3B, 0x05]);
    expected.extend_from_slice(&GATE.environment.to_le_bytes());
    expected.extend_from_slice(&[0x0F, 0x84]);
    expected.extend_from_slice(&((MATCHED as i32) - 66).to_le_bytes()); // je matched
    expected.extend_from_slice(&[0x83, 0x3D]);
    expected.extend_from_slice(&GATE.alternate_environment.wrapping_add(4).to_le_bytes());
    expected.push(0x00);
    expected.extend_from_slice(&[0x0F, 0x85]);
    expected.extend_from_slice(&((VANILLA as i32) - 79).to_le_bytes()); // jne vanilla
    expected.extend_from_slice(&[0x3B, 0x05]);
    expected.extend_from_slice(&GATE.alternate_environment.to_le_bytes());
    expected.extend_from_slice(&[0x0F, 0x85]);
    expected.extend_from_slice(&((VANILLA as i32) - 91).to_le_bytes()); // jne vanilla
    expected.extend_from_slice(&[0x58, 0x9D, 0x50, 0x51, 0xB9]);
    expected.extend_from_slice(&BOUNDS.to_le_bytes());
    expected.extend_from_slice(&[
        0x8B, 0x01, 0x89, 0x86, 0x1C, 0x04, 0x00, 0x00, 0x89, 0x86, 0x34, 0x04, 0x00, 0x00, 0x8B,
        0x41, 0x04, 0x89, 0x86, 0x20, 0x04, 0x00, 0x00, 0x8B, 0x41, 0x08, 0x89, 0x86, 0x24, 0x04,
        0x00, 0x00, 0x8B, 0x41, 0x0C, 0x89, 0x86, 0x28, 0x04, 0x00, 0x00, 0x8B, 0x41, 0x10, 0x89,
        0x86, 0x2C, 0x04, 0x00, 0x00, 0x8B, 0x41, 0x14, 0x89, 0x86, 0x30, 0x04, 0x00, 0x00, 0x59,
        0x58, 0xE9,
    ]);
    expected.extend_from_slice(&((COMMON as i32) - 166).to_le_bytes()); // jmp common
    expected.extend_from_slice(&[0x58, 0x9D]);
    expected.extend_from_slice(&replay_log_call(GATE.instance_reject_log));
    expected.extend_from_slice(&[
        0xD9, 0x07, 0xD9, 0x9E, 0x34, 0x04, 0x00, 0x00, 0x83, 0xC4, 0x0C,
    ]);
    assert_eq!(code, expected, "bounds stub byte image");
    assert_eq!(code.len(), 189);
    // One `pushfd` for the gate and one for the replay logger call; each branch pops its own gate
    // pair exactly once and the logger restores its own.
    assert_eq!(code.iter().filter(|&&b| b == 0x9C).count(), 2);
    assert_eq!(code.iter().filter(|&&b| b == 0x9D).count(), 3);
    assert_eq!(code[VANILLA], 0x58);
    assert_eq!(code[COMMON], 0x83);
}

/// The profile payload is read only on the custom branch: the instance gate publishes the city
/// context first, then checks `custom_active`, the profile-id high half, and `[esi+0x3D4]` against
/// the profile environment; the vanilla replay is the untouched retail window and never references
/// the scalar block.
#[test]
fn ecogame_bounds_stub_publishes_the_city_context_and_gates_the_write() {
    const BOUNDS: u32 = 0x1122_3344;

    let mut code = Vec::new();
    emit_ecogame_bounds_stub(&mut code, BOUNDS, GATE);

    // The gate publishes the instance environment before any profile check, so the process-wide
    // sites see the context of every `cEcoGame::InitGame`, including vanilla loads.
    assert_eq!(&code[..2], &[0x9C, 0x50]);
    assert_eq!(&code[2..8], &[0x8B, 0x86, 0xD4, 0x03, 0x00, 0x00]);
    assert_eq!(code[8], 0xA3);
    assert_eq!(&code[9..13], &GATE.city_environment.to_le_bytes());
    assert_eq!(&code[13..15], &[0xC6, 0x05]);
    assert_eq!(&code[15..19], &GATE.city_environment_known.to_le_bytes());
    assert_eq!(code[19], 0x01);
    // Profile id must fit the 32-bit EGB environment field (high half zero) ...
    let mut high_half = vec![0x83, 0x3D];
    high_half.extend_from_slice(&GATE.environment.wrapping_add(4).to_le_bytes());
    high_half.push(0x00);
    assert!(
        code.windows(high_half.len())
            .any(|window| window == high_half),
        "gate must compare the profile-id high half to zero"
    );
    // ... and the instance environment is compared with the profile id low half.
    assert!(
        code.windows(6)
            .any(|window| window == [0x8B, 0x86, 0xD4, 0x03, 0x00, 0x00]),
        "gate must read [esi+3D4h]"
    );
    let mut compare = vec![0x3B, 0x05];
    compare.extend_from_slice(&GATE.environment.to_le_bytes());
    assert!(
        code.windows(compare.len()).any(|window| window == compare),
        "gate must compare [esi+3D4h] with the profile environment"
    );

    let vanilla = 41 + i32::from_le_bytes([code[37], code[38], code[39], code[40]]) as usize;
    let mut replay = vec![0x58, 0x9D];
    replay.extend_from_slice(&replay_log_call(GATE.instance_reject_log));
    replay.extend_from_slice(&[
        0xD9, 0x07, 0xD9, 0x9E, 0x34, 0x04, 0x00, 0x00, 0x83, 0xC4, 0x0C,
    ]);
    assert_eq!(&code[vanilla..], &replay);
    assert!(
        !code[vanilla..]
            .windows(4)
            .any(|window| window == BOUNDS.to_le_bytes()),
        "the vanilla branch must not read the scalar payload"
    );
    assert!(
        code[..vanilla]
            .windows(4)
            .any(|window| window == BOUNDS.to_le_bytes()),
        "the custom branch must read the scalar payload"
    );
}
/// The two terrain `mMapBounds` pair stubs must match the reviewed byte image: the shared
/// two-level city gate, a custom branch that writes the profile's `eco_side` from the scalar pair
/// (and on the bounds stage points `eax` at `pair - 4` so the retail fall-through stores the same
/// value into the second slot), and a vanilla branch that replays the exact stolen retail pair
/// copy. Every jump is `rel8`; both paths are stack-neutral and restore the entry `EAX`/`EFLAGS`.
#[test]
fn map_bounds_terrain_pair_stubs_match_the_exact_expected_byte_images() {
    const PAIR: u32 = 0x1122_3344;
    /// Byte offsets of the vanilla replay branch and of the shared stub end.
    const BOUNDS_VANILLA: usize = 80;
    const MIP_VANILLA: usize = 77;

    let mut bounds = Vec::new();
    emit_map_bounds_terrain_bounds_stub(&mut bounds, PAIR, GATE);

    let mut expected = vec![0x9C, 0x50, 0x80, 0x3D];
    expected.extend_from_slice(&GATE.custom_active.to_le_bytes());
    expected.push(0x00);
    expected.extend_from_slice(&[0x74, 0x45]);
    expected.extend_from_slice(&[0x80, 0x3D]);
    expected.extend_from_slice(&GATE.city_environment_known.to_le_bytes());
    expected.push(0x00);
    expected.extend_from_slice(&[0x74, 0x3C]);
    expected.extend_from_slice(&[0x83, 0x3D]);
    expected.extend_from_slice(&GATE.environment.wrapping_add(4).to_le_bytes());
    expected.push(0x00);
    expected.extend_from_slice(&[0x75, 0x33]);
    expected.push(0xA1);
    expected.extend_from_slice(&GATE.city_environment.to_le_bytes());
    expected.extend_from_slice(&[0x3B, 0x05]);
    expected.extend_from_slice(&GATE.environment.to_le_bytes());
    expected.extend_from_slice(&[0x74, 0x11]);
    expected.extend_from_slice(&[0x83, 0x3D]);
    expected.extend_from_slice(&GATE.alternate_environment.wrapping_add(4).to_le_bytes());
    expected.push(0x00);
    expected.extend_from_slice(&[0x75, 0x1D]);
    expected.extend_from_slice(&[0x3B, 0x05]);
    expected.extend_from_slice(&GATE.alternate_environment.to_le_bytes());
    expected.extend_from_slice(&[0x75, 0x15]);
    expected.extend_from_slice(&[0x58, 0x9D, 0x8B, 0x0D]);
    expected.extend_from_slice(&PAIR.to_le_bytes());
    expected.extend_from_slice(&[0x89, 0x8D, 0x4C, 0x01, 0x00, 0x00]);
    expected.push(0xB8);
    expected.extend_from_slice(&PAIR.wrapping_sub(4).to_le_bytes());
    expected.extend_from_slice(&[0xEB, 0x14]);
    expected.extend_from_slice(&[0x58, 0x9D]);
    expected.extend_from_slice(&replay_log_call(GATE.city_reject_log));
    expected.extend_from_slice(&[0x8B, 0x10]);
    expected.extend_from_slice(&[0x89, 0x95, 0x4C, 0x01, 0x00, 0x00]);
    assert_eq!(bounds, expected, "terrain bounds pair stub byte image");
    assert_eq!(bounds.len(), 100);
    assert_eq!(bounds.iter().filter(|&&byte| byte == 0x9C).count(), 2);
    assert_eq!(bounds.iter().filter(|&&byte| byte == 0x9D).count(), 3);
    // The vanilla branch logs the retail replay, then replays the retail pair copy the seam claims
    // to steal.
    let mut vanilla_tail = vec![0x58, 0x9D];
    vanilla_tail.extend_from_slice(&replay_log_call(GATE.city_reject_log));
    vanilla_tail.extend_from_slice(&[0x8B, 0x10, 0x89, 0x95, 0x4C, 0x01, 0x00, 0x00]);
    assert_eq!(&bounds[BOUNDS_VANILLA..], &vanilla_tail);
    assert_eq!(MAP_BOUNDS_TERRAIN_BOUNDS_STOLEN_LEN, 8);

    let mut mip = Vec::new();
    emit_map_bounds_terrain_mip_stub(&mut mip, PAIR, GATE);

    let mut expected = vec![0x9C, 0x50, 0x80, 0x3D];
    expected.extend_from_slice(&GATE.custom_active.to_le_bytes());
    expected.push(0x00);
    expected.extend_from_slice(&[0x74, 0x42]);
    expected.extend_from_slice(&[0x80, 0x3D]);
    expected.extend_from_slice(&GATE.city_environment_known.to_le_bytes());
    expected.push(0x00);
    expected.extend_from_slice(&[0x74, 0x39]);
    expected.extend_from_slice(&[0x83, 0x3D]);
    expected.extend_from_slice(&GATE.environment.wrapping_add(4).to_le_bytes());
    expected.push(0x00);
    expected.extend_from_slice(&[0x75, 0x30]);
    expected.push(0xA1);
    expected.extend_from_slice(&GATE.city_environment.to_le_bytes());
    expected.extend_from_slice(&[0x3B, 0x05]);
    expected.extend_from_slice(&GATE.environment.to_le_bytes());
    expected.extend_from_slice(&[0x74, 0x11]);
    expected.extend_from_slice(&[0x83, 0x3D]);
    expected.extend_from_slice(&GATE.alternate_environment.wrapping_add(4).to_le_bytes());
    expected.push(0x00);
    expected.extend_from_slice(&[0x75, 0x1A]);
    expected.extend_from_slice(&[0x3B, 0x05]);
    expected.extend_from_slice(&GATE.alternate_environment.to_le_bytes());
    expected.extend_from_slice(&[0x75, 0x12]);
    expected.extend_from_slice(&[0x58, 0x9D, 0x8B, 0x0D]);
    expected.extend_from_slice(&PAIR.to_le_bytes());
    expected.extend_from_slice(&[0x89, 0x4C, 0x24, 0x2C]);
    expected.extend_from_slice(&[0x89, 0x4C, 0x24, 0x1C]);
    expected.extend_from_slice(&[0xEB, 0x19]);
    expected.extend_from_slice(&[0x58, 0x9D]);
    expected.extend_from_slice(&replay_log_call(GATE.city_reject_log));
    expected.extend_from_slice(&[
        0x8B, 0x08, 0x8B, 0x50, 0x04, 0x89, 0x4C, 0x24, 0x2C, 0x89, 0x54, 0x24, 0x1C,
    ]);
    assert_eq!(mip, expected, "terrain mip pair stub byte image");
    assert_eq!(mip.len(), 102);
    assert_eq!(mip.iter().filter(|&&byte| byte == 0x9C).count(), 2);
    assert_eq!(mip.iter().filter(|&&byte| byte == 0x9D).count(), 3);
    // The vanilla branch logs the retail replay, then replays the retail pair copy the seam claims
    // to steal.
    let mut vanilla_tail = vec![0x58, 0x9D];
    vanilla_tail.extend_from_slice(&replay_log_call(GATE.city_reject_log));
    vanilla_tail.extend_from_slice(&[
        0x8B, 0x08, 0x8B, 0x50, 0x04, 0x89, 0x4C, 0x24, 0x2C, 0x89, 0x54, 0x24, 0x1C,
    ]);
    assert_eq!(&mip[MIP_VANILLA..], &vanilla_tail);
    assert_eq!(MAP_BOUNDS_TERRAIN_MIP_STOLEN_LEN, 13);

    // Custom branches read the scalar pair; the vanilla branches never do.
    for (stub, vanilla) in [(&bounds, BOUNDS_VANILLA), (&mip, MIP_VANILLA)] {
        assert!(
            stub[..vanilla]
                .windows(4)
                .any(|window| window == PAIR.to_le_bytes()),
            "the custom branch must read the scalar pair"
        );
        assert!(
            !stub[vanilla..]
                .windows(4)
                .any(|window| window == PAIR.to_le_bytes()),
            "the vanilla branch must replay only the retail bytes"
        );
    }
}

/// The two terrain `MapBounds` seams are module-relative RVAs whose verified prefix and the exact
/// pair-copy the mid-function stub replaces both come from the checked-in live-image slice, and the
/// emitted vanilla replay is the same byte window.
#[test]
fn map_bounds_terrain_seams_match_the_checked_in_live_image_slice() {
    const BOUNDS_SITE: u32 = 0x005F_AFE3;
    const MIP_SITE: u32 = 0x006F_17BB;
    const STOLEN_BOUNDS: &[u8] = &[0x8B, 0x10, 0x89, 0x95, 0x4C, 0x01, 0x00, 0x00];
    const STOLEN_MIP: &[u8] = &[
        0x8B, 0x08, 0x8B, 0x50, 0x04, 0x89, 0x4C, 0x24, 0x2C, 0x89, 0x54, 0x24, 0x1C,
    ];

    for (seam, name, pair_offset, site, stolen) in [
        (
            RegionSeam::MapBoundsTerrainBoundsStage,
            "mapboundsterrainbounds",
            MAP_BOUNDS_TERRAIN_BOUNDS_PAIR_OFFSET,
            BOUNDS_SITE,
            STOLEN_BOUNDS,
        ),
        (
            RegionSeam::MapBoundsTerrainMipStage,
            "mapboundsterrainmip",
            MAP_BOUNDS_TERRAIN_MIP_PAIR_OFFSET,
            MIP_SITE,
            STOLEN_MIP,
        ),
    ] {
        let record = fixture_entry(name);
        let (rva, prefix) = seam.retail_spec();
        assert_eq!(
            rva,
            record.va - PROBE_IMAGE_BASE,
            "{seam}: authored value must be a module-relative RVA"
        );
        assert_eq!(
            &record.bytes[..prefix.len()],
            prefix,
            "{seam}: prefix drift"
        );
        let start = pair_offset as usize;
        assert_eq!(
            &record.bytes[start..start + stolen.len()],
            stolen,
            "{seam}: pair-copy window drift"
        );
        assert_eq!(
            rva.wrapping_add(pair_offset).wrapping_add(PROBE_IMAGE_BASE),
            site,
            "{seam}: patch site drift"
        );
        let mut code = Vec::new();
        match seam {
            RegionSeam::MapBoundsTerrainBoundsStage => {
                emit_map_bounds_terrain_bounds_stub(&mut code, 0x1111_2222, GATE);
            }
            _ => emit_map_bounds_terrain_mip_stub(&mut code, 0x1111_2222, GATE),
        }
        assert_eq!(
            &code[code.len() - stolen.len()..],
            stolen,
            "{seam}: emitted vanilla replay is not the checked-in retail window"
        );
    }
}

/// Drifting one byte of any loader-patched seam prefix (the two terrain `MapBounds` readers, the two
/// control-map ortho readers and the height-cell unit) refuses the whole bootstrap batch closed
/// instead of patching the wrong address.
#[test]
fn loader_patched_seams_fail_closed_on_a_mismatched_prefix() {
    const TEXT_RVA: u32 = 0x1000;
    fn view(text: &[u8]) -> LoadedModuleView<'_> {
        LoadedModuleView {
            image_base: 0x0040_0000,
            text_rva: 0x1000,
            text,
            rdata_rva: 0x0090_0000,
            rdata: &[],
        }
    }

    let mut text = vec![0xCCu8; 0x0082_0000];
    for &seam in RegionSeam::VARIANTS
        .iter()
        .filter(|seam| !seam.install_kind().is_slot())
    {
        let (rva, prefix) = seam.retail_spec();
        let offset = (rva - TEXT_RVA) as usize;
        text[offset..offset + prefix.len()].copy_from_slice(prefix);
    }
    ResolvedRegionSeams::resolve_retail(RETAIL_SIMCITY_EXE_SHA256, &view(&text))
        .expect("the clean catalogue image resolves");

    for seam in [
        RegionSeam::MapBoundsTerrainBoundsStage,
        RegionSeam::MapBoundsTerrainMipStage,
        RegionSeam::ControlExtentX,
        RegionSeam::ControlExtentY,
        RegionSeam::TerrainHeightCellUnit,
        RegionSeam::OriginalHeightSamplerCall,
        RegionSeam::RegionDecalBoxDepth,
        RegionSeam::RegionDecalBoxMin,
        RegionSeam::RegionDecalBoxMax,
        RegionSeam::RegionDecalTransformOffset,
        RegionSeam::RegionDecalTransformMatrixOffset,
        RegionSeam::RegionDecalTransformScale,
    ] {
        let (rva, _) = seam.retail_spec();
        let mut corrupted = text.clone();
        corrupted[(rva - TEXT_RVA) as usize] ^= 0xFF;
        assert!(
            ResolvedRegionSeams::resolve_retail(RETAIL_SIMCITY_EXE_SHA256, &view(&corrupted))
                .is_err(),
            "{seam}: a mismatched prefix must fail closed"
        );
    }
}
