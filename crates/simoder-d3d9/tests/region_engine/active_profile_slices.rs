#![forbid(unsafe_code)]

//! Process-owned side meters and the installed 44-patch batch.

use super::*;

/// The process-owned `side_meters` word is the single city width the control-map ortho readers,
/// the F0 original-height sampler and the `StampTheMaps` source extents read,
/// `stamp_cull_width_bits` is that width in retail page units (`side_meters / 2048`) for the gated
/// source-width bound, and `half_extent_bits` / `f0_shift` are the sampler's `side_meters / 2`
/// half extent and `log2(f0_side)` row stride. The `cRegionDecals` redirects add
/// `negative_half_extent_bits` (`-side_meters / 2`) and `inv_half_extent_bits` (`1 / half` =
/// `2 / side_meters`), the CPU-side twin of the PS `c218.x = 2/side` projection. The
/// active-profile mechanism publishes them in one atomic store (`2048.0f`, `1.0f`, `1024.0f`,
/// `-1024.0f`, `1/1024`, shift `8` for vanilla), so a profile change re-targets the same patch
/// bytes without touching any retail data cell.
#[test]
fn the_process_owned_side_meters_follow_the_active_profile() {
    use std::sync::atomic::Ordering;

    let reg = RegionEnvironmentRegistry::new();
    let side = || {
        reg.active_scalars()
            .side_meters_f32_bits
            .load(Ordering::Acquire)
    };
    let cull = || {
        reg.active_scalars()
            .stamp_cull_width_bits
            .load(Ordering::Acquire)
    };
    let half = || {
        reg.active_scalars()
            .half_extent_bits
            .load(Ordering::Acquire)
    };
    let negative_half = || {
        reg.active_scalars()
            .negative_half_extent_bits
            .load(Ordering::Acquire)
    };
    let inv_half = || {
        reg.active_scalars()
            .inv_half_extent_bits
            .load(Ordering::Acquire)
    };
    let f0_shift = || reg.active_scalars().f0_shift.load(Ordering::Acquire);
    // Vanilla: exactly the retail cell value the redirects replaced, and one retail page wide.
    assert_eq!(side(), 0x4500_0000, "vanilla process value is 2048.0f");
    assert_eq!(
        cull(),
        1.0f32.to_bits(),
        "vanilla map is one retail page wide"
    );
    assert_eq!(half(), 0x4480_0000, "vanilla half extent is 1024.0f");
    assert_eq!(
        negative_half(),
        0xC480_0000,
        "vanilla negative half extent is -1024.0f"
    );
    assert_eq!(
        inv_half(),
        0x3A80_0000,
        "vanilla inv half is 1/1024 = 2/2048"
    );
    assert_eq!(
        f0_shift(),
        8,
        "vanilla F0 row stride is the retail `shl ecx, 8`"
    );

    let p8k = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap();
    reg.register_profile("mod.side", u64::from(CITY_ENVIRONMENT), p8k)
        .unwrap();
    // Registration alone selects nothing: the value only follows an activation.
    assert_eq!(side(), 0x4500_0000);
    assert_eq!(cull(), 1.0f32.to_bits());
    assert_eq!(half(), 0x4480_0000);
    assert_eq!(negative_half(), 0xC480_0000);
    assert_eq!(inv_half(), 0x3A80_0000);
    assert_eq!(f0_shift(), 8);

    assert!(
        reg.activate_environment(u64::from(CITY_ENVIRONMENT))
            .is_some()
    );
    assert_eq!(side(), 0x4600_0000, "8 km process value is 8192.0f");
    assert_eq!(
        cull(),
        4.0f32.to_bits(),
        "8 km map is four retail pages wide, so the mip-0 bound is 4.0"
    );
    assert_eq!(half(), 0x4580_0000, "8 km sampler half extent is 4096.0f");
    assert_eq!(
        negative_half(),
        0xC580_0000,
        "8 km negative half extent is -4096.0f"
    );
    assert_eq!(inv_half(), 0x3980_0000, "8 km inv half is 1/4096 = 2/8192");
    assert_eq!(f0_shift(), 10, "8 km authored field is 1024 columns");
    assert_ne!(
        cull(),
        2048.0f32.to_bits(),
        "the cull width is a source extent, never the page-lattice unit"
    );

    // A profile change re-publishes the same words; the `.text` operand redirect never moves.
    let p4k = CityDimensionProfile::new(4096, 256, 512, 512, 2048).unwrap();
    reg.replace_owner_profiles("mod.side", &[(u64::from(CITY_ENVIRONMENT), p4k)])
        .unwrap();
    assert_eq!(side(), 0x4580_0000, "4 km process value is 4096.0f");
    assert_eq!(
        cull(),
        2.0f32.to_bits(),
        "4 km map is two retail pages wide"
    );
    assert_eq!(half(), 0x4500_0000, "4 km sampler half extent is 2048.0f");
    assert_eq!(
        negative_half(),
        0xC500_0000,
        "4 km negative half extent is -2048.0f"
    );
    assert_eq!(inv_half(), 0x3A00_0000, "4 km inv half is 1/2048");
    assert_eq!(f0_shift(), 9, "4 km authored field is 512 columns");

    reg.clear_active_environment();
    assert_eq!(
        side(),
        0x4500_0000,
        "clearing restores the retail process value"
    );
    assert_eq!(
        cull(),
        1.0f32.to_bits(),
        "clearing restores the retail bound"
    );
    assert_eq!(
        negative_half(),
        0xC480_0000,
        "clearing restores the retail negative half extent"
    );
    assert_eq!(
        inv_half(),
        0x3A80_0000,
        "clearing restores the retail 1/1024 normaliser"
    );
}

/// The installed batch is exactly 44 patches: ten detours, twenty-two mid-function stubs, eleven
/// `imm32` operand redirects and one IAT pointer slot, and **no retail data cell**. The `imm32`
/// redirects are the two control-map ortho readers, the six `cRegionDecals` extent/transform
/// readers, the flattening shader slot, the camera-constrain target and the F0 height-cell unit
/// (`TerrainHeightCellUnit` keeps the retail F0 tile extent). The F0
/// original-height sampler pair (`OriginalHeightSamplerCall` + the gated `BuildMapBlockingF0Reader`
/// row stride), the gated `CollisionAddTerrain` bounds and the `ControlMapRtSide` render-target
/// resolver are mid-function stubs. The compiled shader-cache call sites are two mid-function
/// stubs: `CreatePixelShaderCache` (the `ps_3_0` substitution) and `CreateVertexShaderCache` (the
/// terrain `vs_3_0` control-map UV retarget, including the inserted `def` that completes the
/// revisions without an in-register spare). Two verified sites are
/// deliberately **not** installed: the vertical height-span `maxScale` setter (`0x00BF2C00`, the
/// authored `2048.0f` contract that the F0, raster and Bullet decoders share) and the
/// `cTerrainPage::StampTheMaps` page-unit site (`0x0080_A64E`, the fixed `2048 m` page lattice).
/// Both execute their retail bytes unchanged.
#[test]
fn the_installed_batch_is_44_text_patches_and_no_retail_data_cell() {
    /// The retail data cells/constants the seams read but must never patch: the three
    /// environment cells plus the `cRegionDecals` z (`2048.0f`) and `1/1024` constants (the
    /// latter is shared with an unrelated reader at RVA `0x003E_EDF3`).
    const RETAIL_CELL_RVAS: [u32; 5] = [
        0x0092_3738,
        0x0090_37FC,
        0x0092_29EC,
        0x0092_B5BC,
        0x0092_A4B0,
    ];
    /// The eleven `imm32` operand redirects.
    const IMM32_SEAMS: &[RegionSeam] = &[
        RegionSeam::FlatteningSlot730,
        RegionSeam::CameraConstrainTarget,
        RegionSeam::TerrainHeightCellUnit,
        RegionSeam::ControlExtentX,
        RegionSeam::ControlExtentY,
        RegionSeam::RegionDecalBoxDepth,
        RegionSeam::RegionDecalBoxMin,
        RegionSeam::RegionDecalBoxMax,
        RegionSeam::RegionDecalTransformOffset,
        RegionSeam::RegionDecalTransformMatrixOffset,
        RegionSeam::RegionDecalTransformScale,
    ];
    /// The twenty-two mid-function/entry `E9` stubs.
    const MID_FUNCTION_STUBS: &[RegionSeam] = &[
        RegionSeam::EcoGameGrid,
        RegionSeam::EcoGameBounds,
        RegionSeam::TerrainPhysicsFace,
        RegionSeam::CollisionAddTerrain,
        RegionSeam::BuildMapBlockingF0Reader,
        RegionSeam::OriginalHeightSamplerCall,
        RegionSeam::MapBoundsTerrainBoundsStage,
        RegionSeam::MapBoundsTerrainMipStage,
        RegionSeam::StampHalf,
        RegionSeam::StampWidth,
        RegionSeam::StampAlignX,
        RegionSeam::StampAlignY,
        RegionSeam::CreatePixelShaderCache,
        RegionSeam::CreateVertexShaderCache,
        RegionSeam::D3dxCompileShader,
        RegionSeam::TerrainRenderScriptInit,
        RegionSeam::TerrainHeightRtSide,
        RegionSeam::TerrainNormalRtSide,
        RegionSeam::ControlMapRtSide,
        RegionSeam::TerrainRegionGridScale,
        RegionSeam::TerrainForestTopDownTextures,
        RegionSeam::TerrainPageUpdate,
    ];

    /// The single IAT pointer slot: `d3dx9_43!D3DXCompileShader` (seam 29).
    const IAT_SLOT_SEAMS: &[RegionSeam] = &[RegionSeam::D3dxCompileShaderIat];

    assert_eq!(PATCHED_SEAMS.len(), 44, "installed bootstrap batch");
    let detours = PATCHED_SEAMS
        .iter()
        .filter(|seam| seam.is_procedure_entry())
        .count();
    let imm32 = PATCHED_SEAMS
        .iter()
        .filter(|seam| IMM32_SEAMS.contains(seam))
        .count();
    let stubs = PATCHED_SEAMS
        .iter()
        .filter(|seam| MID_FUNCTION_STUBS.contains(seam))
        .count();
    let slots = PATCHED_SEAMS
        .iter()
        .filter(|seam| IAT_SLOT_SEAMS.contains(seam))
        .count();
    assert_eq!(
        (detours, stubs, imm32, slots),
        (10, 22, 11, 1),
        "mechanism split"
    );
    assert_eq!(
        detours + stubs + imm32 + slots,
        PATCHED_SEAMS.len(),
        "every installed patch is one of the four mechanism shapes"
    );
    // The physics map derives both strides from runtime fields the catalogue already feeds:
    // `physicsFace` from the `TerrainPhysicsFace` raster and the control-map side from the compiled
    // surface lane. `UpdatePhysicsMap` itself has no substitutable constant, so it stays an anchor.
    assert!(
        PATCHED_SEAMS.contains(&RegionSeam::TerrainPhysicsFace),
        "the physics raster side is profile-driven"
    );
    assert!(
        !PATCHED_SEAMS.contains(&RegionSeam::UpdatePhysicsMap),
        "UpdatePhysicsMap derives both divisors; it needs no patch site"
    );
    assert!(
        PATCHED_SEAMS.contains(&RegionSeam::CollisionAddTerrain),
        "the gated Bullet AddTerrain extents are installed"
    );
    // The page-unit site is an unpatched retail anchor: installing it would scale the destination
    // page rect off the fixed lattice and squeeze the city surface into a page (the ghost).
    assert!(
        !PATCHED_SEAMS.contains(&RegionSeam::StampPageUnit),
        "the page-unit site must execute the retail `mulss xmm2, [0xD23738]`"
    );
    assert_eq!(
        RegionSeam::StampPageUnit.retail_spec(),
        (
            0x0080_A64E,
            &[0xF3, 0x0F, 0x59, 0x15, 0x38, 0x37, 0xD2, 0x00][..]
        ),
        "the page-unit site is a verified retail instruction, not a slot"
    );
    assert!(
        PATCHED_SEAMS.contains(&RegionSeam::StampWidth),
        "the gated source-width bound is installed"
    );
    // The vertical height-span setter is a verified-but-unpatched anchor: the cell it writes
    // (`[0x0103E884]`) is the authored `2048.0f` height contract every decoder shares, so a
    // profile substitution here re-introduces the invisible hill/tunnel.
    assert!(
        !PATCHED_SEAMS.contains(&RegionSeam::TerrainMaxScaleSetter),
        "the vertical height span must execute the retail `movss`"
    );
    assert_eq!(
        RegionSeam::TerrainMaxScaleSetter.retail_spec(),
        (0x007F_2C00, &[0xF3, 0x0F, 0x10, 0x44, 0x24, 0x04][..]),
        "the maxScale setter is a verified retail instruction, not a slot"
    );
    for seam in PATCHED_SEAMS {
        assert!(
            !RETAIL_CELL_RVAS.contains(&seam.retail_spec().0),
            "{seam} would target a retail data cell"
        );
    }
    // Every `imm32` seam declares an operand offset, and every `cRegionDecals` redirect is one
    // of the six installed `cRegionDecals` extents (the retail cells stay untouched).
    for seam in IMM32_SEAMS {
        assert!(
            seam.imm32_offset().is_some(),
            "{seam}: an imm32 operand redirect must declare its operand offset"
        );
    }
    for seam in [
        RegionSeam::RegionDecalBoxDepth,
        RegionSeam::RegionDecalBoxMin,
        RegionSeam::RegionDecalBoxMax,
        RegionSeam::RegionDecalTransformOffset,
        RegionSeam::RegionDecalTransformMatrixOffset,
        RegionSeam::RegionDecalTransformScale,
    ] {
        assert!(
            PATCHED_SEAMS.contains(&seam),
            "{seam}: the region-decal extent redirect is installed"
        );
        assert_eq!(
            seam.imm32_offset(),
            Some(4),
            "{seam}: 8-byte absolute window"
        );
        assert!(
            seam.region_decal_extent_word().is_some(),
            "{seam}: maps to a process-owned scalar word"
        );
    }
}
