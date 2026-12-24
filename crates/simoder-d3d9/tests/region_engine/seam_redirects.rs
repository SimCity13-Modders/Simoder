#![forbid(unsafe_code)]

//! Control-extent, decal-extent and stamp write-back operand redirects.

use super::*;

/// The two `SetupOrthoViewForControlMap` extent readers are the only city-width readers of
/// `[0x00D23738]` outside the stamp stubs. Their verified retail window is a six-byte
/// `fld dword ptr [disp32]`; the loader overwrites only the `disp32` with the address of the
/// process-owned `side_meters` word. The redirect image is exactly the shape the previous live build
/// carried at both sites (`D9 05 3C 54 11 6E`), which proves the mechanism without ever scaling the
/// shared retail cell.
#[test]
fn control_extent_ortho_readers_redirect_only_the_operand() {
    /// Address the previous live build redirected both readers to (`live-image2.bin`).
    const PREVIOUS_BUILD_SIDE_WORD: u32 = 0x6E11_543C;

    for (seam, name) in [
        (RegionSeam::ControlExtentX, "controlextentx"),
        (RegionSeam::ControlExtentY, "controlextenty"),
    ] {
        let record = fixture_entry(name);
        let (rva, prefix) = seam.retail_spec();
        assert_eq!(
            rva,
            record.va - PROBE_IMAGE_BASE,
            "{seam}: authored RVA drift"
        );
        assert_eq!(
            record.bytes.len(),
            6,
            "{seam}: one absolute `fld dword ptr` window"
        );
        assert_eq!(record.bytes, prefix, "{seam}: retail prefix drift");
        let retail = record.bytes;
        assert_eq!(
            &retail[..2],
            &[0xD9, 0x05],
            "{seam}: retail site must be `fld dword ptr [disp32]`"
        );
        assert_eq!(
            u32::from_le_bytes(retail[2..6].try_into().expect("disp32")),
            0x00D2_3738,
            "{seam}: retail operand is the shared control extent cell"
        );

        // The redirect image keeps the opcode and the instruction length; only the absolute operand
        // moves, exactly like the previous build at both sites.
        let mut patched = retail.clone();
        patched[2..6].copy_from_slice(&PREVIOUS_BUILD_SIDE_WORD.to_le_bytes());
        assert_eq!(
            patched,
            vec![0xD9, 0x05, 0x3C, 0x54, 0x11, 0x6E],
            "{seam}: redirect image must be `fld dword ptr [side_meters]`"
        );
        // The installer patches at `rva + 2`, i.e. exactly the disp32 this image replaced.
        assert_eq!(
            rva.wrapping_add(2).wrapping_add(PROBE_IMAGE_BASE),
            record.va + 2
        );
    }
}

/// The `cRegionDecals` extent/transform family: `BuildVertexBuffer` (`0x0044_3330`) builds each
/// decal box from `-1024` / `+1024` / a separate `.rdata 2048.0f`, and `SetTransform`
/// (`0x0044_3750`) adds `-1024` to the translation z and matrix column 2 and normalises by
/// `1/1024`. Every retail window below is the exact 8-byte absolute-operand instruction recorded
/// from the decrypted live image. The loader
/// rewrites only the operand at `imm32_offset()` to the process-owned scalar word; the retail
/// cells (`0x00D23738`, `0x00D037FC`, `0x00D229EC`, `0x00D2B5BC`, `0x00D2A4B0`) are never written
/// (the `1/1024` cell is shared with a reader at RVA `0x003E_EDF3`).
#[test]
fn region_decal_extent_seams_redirect_only_their_operands() {
    use std::sync::atomic::Ordering;

    use simoder_d3d9::RegionDecalExtentWord;
    use simoder_d3d9::region_engine::profile::region_decal_redirect_targets;

    const CELL_2048_Z: u32 = 0x00D2_B5BC;
    const CELL_HALF: u32 = 0x00D0_37FC;
    const CELL_NEG_HALF: u32 = 0x00D2_29EC;
    const CELL_INV_HALF: u32 = 0x00D2_A4B0;
    /// The retail data cells/constants the six redirects replace; none may be a patch target or a
    /// redirect destination.
    const RETAIL_CELLS: [u32; 5] = [
        0x0092_3738,
        0x0092_B5BC,
        0x0090_37FC,
        0x0092_29EC,
        0x0092_A4B0,
    ];

    // (seam, RVA, exact 8-byte retail window, disp32 offset, retail cell, process word, opcode)
    type DecalExtentExpectation = (
        RegionSeam,
        u32,
        [u8; 8],
        u32,
        u32,
        RegionDecalExtentWord,
        [u8; 4],
    );
    let expected: [DecalExtentExpectation; 6] = [
        (
            RegionSeam::RegionDecalBoxDepth,
            0x0044_3401,
            [0xF3, 0x0F, 0x10, 0x2D, 0xBC, 0xB5, 0xD2, 0x00],
            4,
            CELL_2048_Z,
            RegionDecalExtentWord::SideMeters,
            [0xF3, 0x0F, 0x10, 0x2D],
        ),
        (
            RegionSeam::RegionDecalBoxMin,
            0x0044_340C,
            [0xF3, 0x0F, 0x10, 0x25, 0xEC, 0x29, 0xD2, 0x00],
            4,
            CELL_NEG_HALF,
            RegionDecalExtentWord::NegativeHalfExtent,
            [0xF3, 0x0F, 0x10, 0x25],
        ),
        (
            RegionSeam::RegionDecalBoxMax,
            0x0044_3414,
            [0xF3, 0x0F, 0x10, 0x1D, 0xFC, 0x37, 0xD0, 0x00],
            4,
            CELL_HALF,
            RegionDecalExtentWord::HalfExtent,
            [0xF3, 0x0F, 0x10, 0x1D],
        ),
        (
            RegionSeam::RegionDecalTransformOffset,
            0x0044_379A,
            [0xF3, 0x0F, 0x5C, 0x05, 0xFC, 0x37, 0xD0, 0x00],
            4,
            CELL_HALF,
            RegionDecalExtentWord::HalfExtent,
            [0xF3, 0x0F, 0x5C, 0x05],
        ),
        (
            RegionSeam::RegionDecalTransformMatrixOffset,
            0x0044_38FB,
            [0xF3, 0x0F, 0x5C, 0x05, 0xFC, 0x37, 0xD0, 0x00],
            4,
            CELL_HALF,
            RegionDecalExtentWord::HalfExtent,
            [0xF3, 0x0F, 0x5C, 0x05],
        ),
        (
            RegionSeam::RegionDecalTransformScale,
            0x0044_38DB,
            [0xF3, 0x0F, 0x10, 0x0D, 0xB0, 0xA4, 0xD2, 0x00],
            4,
            CELL_INV_HALF,
            RegionDecalExtentWord::InvHalfExtent,
            [0xF3, 0x0F, 0x10, 0x0D],
        ),
    ];

    let reg = RegionEnvironmentRegistry::new();
    let scalars = reg.active_scalars();
    let targets = region_decal_redirect_targets(scalars);
    assert_eq!(
        targets.len(),
        6,
        "one redirect per cRegionDecals extent site"
    );
    let target_of = |seam: RegionSeam| {
        targets
            .iter()
            .find(|(candidate, _)| *candidate == seam)
            .map(|(_, target)| *target)
    };
    let side_word = (&raw const scalars.side_meters_f32_bits) as u32;
    let half_word = (&raw const scalars.half_extent_bits) as u32;
    let negative_half_word = (&raw const scalars.negative_half_extent_bits) as u32;
    let inv_half_word = (&raw const scalars.inv_half_extent_bits) as u32;
    let process_owned = [side_word, half_word, negative_half_word, inv_half_word];

    for (seam, rva, window, offset, cell, word, opcode) in expected {
        let (spec_rva, prefix) = seam.retail_spec();
        assert_eq!(spec_rva, rva, "{seam}: authored RVA drift");
        assert_eq!(prefix, &window[..], "{seam}: retail prefix drift");
        assert_eq!(
            seam.imm32_offset(),
            Some(offset),
            "{seam}: operand offset drift"
        );
        assert_eq!(
            seam.region_decal_extent_word(),
            Some(word),
            "{seam}: process-word mapping drift"
        );
        assert_eq!(&window[..4], &opcode, "{seam}: absolute-operand opcode");
        assert_eq!(
            u32::from_le_bytes(
                window[offset as usize..offset as usize + 4]
                    .try_into()
                    .expect("disp32")
            ),
            cell,
            "{seam}: retail operand is the recorded cell"
        );
        assert!(PATCHED_SEAMS.contains(&seam), "{seam}: installed");
        assert!(
            PATCHED_SEAMS
                .iter()
                .all(|candidate| !RETAIL_CELLS.contains(&candidate.retail_spec().0)),
            "{seam}: a retail cell may never be a seam"
        );
        assert!(
            !RETAIL_CELLS.contains(&cell),
            "{seam}: the retail cell RVA is listed as a cell, not a seam"
        );

        let target = target_of(seam).unwrap_or_else(|| panic!("{seam}: no redirect target"));
        let expected_word = match word {
            RegionDecalExtentWord::SideMeters => side_word,
            RegionDecalExtentWord::HalfExtent => half_word,
            RegionDecalExtentWord::NegativeHalfExtent => negative_half_word,
            RegionDecalExtentWord::InvHalfExtent => inv_half_word,
        };
        assert_eq!(
            target, expected_word,
            "{seam}: redirect target must be the mapped process-owned scalar word"
        );
        assert!(
            process_owned.contains(&target),
            "{seam}: redirect target is a process-owned word"
        );
        assert!(
            !RETAIL_CELLS
                .iter()
                .map(|rva| PROBE_IMAGE_BASE + rva)
                .any(|va| va == target)
                && target != cell,
            "{seam}: redirect target must not be a retail cell"
        );

        // Length-preserving redirect image: only the 4-byte operand changes, the absolute
        // load/sub opcode stays byte-identical and the operand becomes the process-owned word.
        let mut patched = window;
        patched[offset as usize..offset as usize + 4].copy_from_slice(&target.to_le_bytes());
        assert_eq!(
            &patched[..offset as usize],
            &window[..offset as usize],
            "{seam}: opcode bytes preserved"
        );
        assert_eq!(
            u32::from_le_bytes(
                patched[offset as usize..offset as usize + 4]
                    .try_into()
                    .expect("redirected disp32")
            ),
            target,
            "{seam}: redirected operand is the process-owned word"
        );
        // The redirect stays inside the verified instruction window and the installer writes at
        // `RVA + offset`, never at the retail cell RVA.
        assert!(
            offset as usize + 4 <= window.len(),
            "{seam}: redirect stays inside the verified window"
        );
        assert!(
            !RETAIL_CELLS.contains(&(rva + offset)),
            "{seam}: patch coordinate is the `.text` operand, never a retail cell"
        );
    }

    // Exact per-seam target mapping (not merely "some process word").
    let target = |seam| target_of(seam).expect("target");
    assert_eq!(target(RegionSeam::RegionDecalBoxDepth), side_word);
    assert_eq!(target(RegionSeam::RegionDecalBoxMin), negative_half_word);
    assert_eq!(target(RegionSeam::RegionDecalBoxMax), half_word);
    assert_eq!(target(RegionSeam::RegionDecalTransformOffset), half_word);
    assert_eq!(
        target(RegionSeam::RegionDecalTransformMatrixOffset),
        half_word
    );
    assert_eq!(target(RegionSeam::RegionDecalTransformScale), inv_half_word);
    assert_eq!(targets.map(|(_, target)| target), {
        [
            side_word,
            negative_half_word,
            half_word,
            half_word,
            half_word,
            inv_half_word,
        ]
    });

    // Vanilla words are exactly the retail constants the operands replaced: a redirected load
    // yields the same IEEE-754 value as the retail cell read, so Vanilla, the menu and the region
    // view are value-identical without any branch at the sites.
    assert_eq!(
        f32::from_bits(scalars.half_extent_bits.load(Ordering::Acquire)),
        1024.0
    );
    assert_eq!(
        f32::from_bits(scalars.negative_half_extent_bits.load(Ordering::Acquire)),
        -1024.0
    );
    assert_eq!(
        f32::from_bits(scalars.side_meters_f32_bits.load(Ordering::Acquire)),
        2048.0
    );
    assert_eq!(
        f32::from_bits(scalars.inv_half_extent_bits.load(Ordering::Acquire)),
        1.0 / 1024.0
    );
}

/// The `StampTheMaps` write-back sites and the fixed F0 tile extent match the checked-in
/// live-image slice: every authored RVA is module-relative, every retail prefix and the emitted
/// vanilla replay are the same bytes, and the height-cell redirect still reads an absolute
/// `2048.0f` word. The page-unit site is a byte-exact retail anchor that no patch targets, and the
/// three retail environment cells are recorded as untouched.
#[test]
fn stamp_write_back_seams_match_the_checked_in_live_image_slice() {
    use simoder_d3d9::region_engine::{
        TERRAIN_HEIGHT_CELL_EXTENT, TERRAIN_HEIGHT_CELL_EXTENT_BITS, terrain_height_cell_extent_va,
    };

    /// The three retail page-lattice cells (RVA, bit pattern, value): never written by the loader.
    const RETAIL_CELLS: [(u32, u32, f32); 3] = [
        (0x0092_3738, 0x4500_0000, 2048.0),  // [0x00D23738] =  2048.0f
        (0x0090_37FC, 0x4480_0000, 1024.0),  // [0x00D037FC] =  1024.0f
        (0x0092_29EC, 0xC480_0000, -1024.0), // [0x00D229EC] = -1024.0f
    ];

    // The destination page-unit multiply (`mulss xmm2, [0xD23738]`) is a **verified but unpatched**
    // retail anchor: the page rect must stay on the fixed `2048 m` lattice. The fixture records the
    // exact retail window and the installed-batch test proves no patch targets it, so the site's
    // replay is byte-exact retail by construction (`PATCHED_SEAMS` is the whole installed set).
    let page_unit = fixture_entry("stamppageunit");
    assert_eq!(
        page_unit.va - PROBE_IMAGE_BASE,
        RegionSeam::StampPageUnit.retail_spec().0,
        "page-unit RVA drift"
    );
    assert_eq!(
        page_unit.bytes,
        vec![0xF3, 0x0F, 0x59, 0x15, 0x38, 0x37, 0xD2, 0x00],
        "the page-unit site is the byte-exact retail multiply"
    );
    assert_eq!(
        u32::from_le_bytes(page_unit.bytes[4..8].try_into().unwrap()),
        0x00D2_3738,
        "the page unit is the retail shared cell"
    );
    assert!(
        !PATCHED_SEAMS.contains(&RegionSeam::StampPageUnit),
        "no installed patch may target the page-unit site"
    );
    assert!(
        PATCHED_SEAMS
            .iter()
            .all(|seam| seam.retail_spec().0 != 0x0080_A64E),
        "no installed seam may resolve to RVA 0x0080_A64E"
    );

    // The three installed source-extent stubs: half extent, ortho-align X/Y and the source-width
    // bound. Every emitted vanilla branch replays the retail instruction from the fixture; the
    // fixtures for `stamphalf` and `stampwidth` are reconstructed retail windows because the
    // checked-in live image was captured with the previous engine's patches in place.
    for (seam, name) in [
        (RegionSeam::StampHalf, "stamphalf"),
        (RegionSeam::StampWidth, "stampwidth"),
        (RegionSeam::StampAlignX, "stampalignx"),
        (RegionSeam::StampAlignY, "stampaligny"),
    ] {
        let record = fixture_entry(name);
        let (rva, prefix) = seam.retail_spec();
        assert_eq!(
            rva,
            record.va - PROBE_IMAGE_BASE,
            "{seam}: authored RVA drift"
        );
        assert_eq!(
            &record.bytes[..prefix.len()],
            prefix,
            "{seam}: prefix drift"
        );
        let bytes = record.bytes;
        assert!(
            PATCHED_SEAMS.contains(&seam),
            "{seam}: the source-extent site is installed"
        );

        let mut emitted = Vec::new();
        match seam {
            RegionSeam::StampHalf => {
                let disp = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
                emit_stamp_half_stub(&mut emitted, 0x1111_2222, disp, GATE);
            }
            RegionSeam::StampWidth => emit_stamp_width_stub(&mut emitted, 0x1111_2222, GATE),
            _ => {
                let disp = u32::from_le_bytes(bytes[2..6].try_into().unwrap());
                emit_stamp_align_stub(&mut emitted, 0x1111_2222, disp, GATE);
            }
        }
        // Every StampTheMaps write-back site carries the render/stamp gate shape, not the
        // state-read gate shape.
        let _ = render_gate_targets(&emitted);
        let retail_window = match seam {
            RegionSeam::StampHalf => &bytes[..8],
            _ => &bytes[..6],
        };
        assert_eq!(
            &emitted[emitted.len() - retail_window.len()..],
            retail_window,
            "{seam}: emitted vanilla replay is not the checked-in retail instruction"
        );
    }

    // The `cTerrainGfx` height-cell sampler multiplies the cached page coordinate by the *fixed*
    // F0 tile extent (256 x 256 L16 words at 8 m = 2048 m), never by a city side: its lookup
    // normalises by the hard-coded `1 / 2048` lattice, so `side_meters` would move the cell origin
    // by a whole number of cells and index outside the tile. The loader rewrites the absolute
    // operand of `movss xmm3, ds:[00D23738h]`; the byte image below proves the rewritten window
    // still decodes as that absolute load and reads a `2048.0f` word.
    let unit = fixture_entry("terrainheightcellunit");
    let (unit_rva, unit_prefix) = RegionSeam::TerrainHeightCellUnit.retail_spec();
    assert_eq!(
        unit.va - PROBE_IMAGE_BASE,
        unit_rva,
        "height-cell unit RVA drift"
    );
    assert_eq!(
        &unit.bytes[..unit_prefix.len()],
        unit_prefix,
        "height-cell unit prefix drift"
    );
    let unit_bytes = unit.bytes;
    assert_eq!(unit_bytes.len(), 8);
    assert_eq!(
        &unit_bytes[..4],
        &[0xF3, 0x0F, 0x10, 0x1D],
        "retail site must be an absolute `movss` load"
    );
    let mut patched = unit_bytes.clone();
    let operand = terrain_height_cell_extent_va();
    patched[4..8].copy_from_slice(&operand.to_le_bytes());
    assert_eq!(
        &patched[..4],
        &[0xF3, 0x0F, 0x10, 0x1D],
        "operand redirect must keep the absolute `movss` encoding"
    );
    assert_eq!(
        u32::from_le_bytes(patched[4..8].try_into().unwrap()),
        operand,
        "patched operand must be the process-owned cell-extent word"
    );
    assert_eq!(
        TERRAIN_HEIGHT_CELL_EXTENT.to_bits(),
        TERRAIN_HEIGHT_CELL_EXTENT_BITS,
        "redirected word content must be the declared bits"
    );
    assert_eq!(
        TERRAIN_HEIGHT_CELL_EXTENT_BITS,
        2048.0f32.to_bits(),
        "the fixed F0 tile extent is the retail 2048.0f page lattice unit"
    );
    assert_ne!(
        TERRAIN_HEIGHT_CELL_EXTENT_BITS,
        8192.0f32.to_bits(),
        "the height-cell unit must never follow an 8 km side"
    );

    // The retail environment cells are recorded here as the untouched page-lattice frame; the
    // installed-batch test proves no patch targets them. They are exactly the retail page unit,
    // half extent and negative half extent of the fixed `2048 m` lattice.
    for (cell_rva, expected_bits, expected_value) in RETAIL_CELLS {
        assert!(
            RegionSeam::VARIANTS
                .iter()
                .all(|seam| seam.retail_spec().0 != cell_rva),
            "RVA 0x{cell_rva:08X} must not be a seam at all"
        );
        assert_eq!(f32::from_bits(expected_bits), expected_value);
        assert_eq!(expected_value.to_bits(), expected_bits);
    }
}

/// Pure model of the verified `StampTheMaps` page geometry (`0x00C0_A5E0`): the destination page
/// rect stays on the fixed `2048 m` lattice, and only the source-overlap width carries the city
/// dimension. The retail `1.0f` load at `0x0080_A6C3` also rejects the page on the right
/// (`U < 1.0`), a source-width-independent test, so the width bound is formed by the following
/// `divss xmm0, [esp+50h]` (`1 / (1 << mip)`, the [`RegionSeam::StampWidth`] site), not by that
/// load: widening the load would over-stamp pages on the wrong side.
///
/// Page `idx` covers `[idx * pageSize - H, (idx + 1) * pageSize - H)`, the source patch is
/// `[cityOrigin - side / 2, cityOrigin + side / 2]`, and the normalised coordinate is
/// `U = (srcMin - pageMin) / pageSize`. A page is stamped only while `U < 1.0` and
/// `U + widthBound > 0`. The measured `8 km` city reports `H = 8192` (`[esi+0x252E8]`) and its
/// city origin is the region centre.
#[test]
fn the_widened_stamp_bound_accepts_the_full_8km_page_set() {
    use simoder_d3d9::region_engine::{PAGE_LATTICE_BITS, PAGE_LATTICE_METERS};

    /// SVT frame half extent `[esi+0x252E8]` measured for the `8 km` city.
    const FRAME_HALF: f32 = 8192.0;
    /// The `8 km` profile side.
    const SIDE: f32 = 8192.0;

    assert_eq!(PAGE_LATTICE_METERS, 2048.0);
    assert_eq!(PAGE_LATTICE_BITS, 0x4500_0000);

    // Accepted `(tile index, page minimum)` pairs on one axis for a source patch whose lower-left
    // corner is `source_min`. `width_bound` is the value the retail divide produces.
    fn accepted(mip: u32, source_min: f32, width_bound: f32) -> Vec<(u32, f32)> {
        let page_size = PAGE_LATTICE_METERS * (1u32 << mip) as f32;
        let page_count = (2.0 * FRAME_HALF / page_size) as u32;
        (0..page_count)
            .map(|index| (index, index as f32 * page_size - FRAME_HALF))
            .filter(|&(_, page_min)| {
                let u = (source_min - page_min) / page_size;
                u < 1.0 && u + width_bound > 0.0
            })
            .collect()
    }

    // The retail bound is exactly right when the source is one page wide (`side == 2048`): the
    // vanilla `2048 m` patch straddling the region centre is two mip-0 pages.
    assert_eq!(accepted(0, -1024.0, 1.0), vec![(3, -2048.0), (4, 0.0)]);

    let source_min = -SIDE / 2.0;
    // Retail bound: `1 / (1 << mip)` is the 2048 m source width, so the 8 km patch collapses to
    // the single central mip-0 page instead of the 4 x 4 page set it spans.
    assert_eq!(
        accepted(0, source_min, 1.0),
        vec![(2, -4096.0)],
        "retail bound stamps only the central 2048 m page"
    );

    // Fixed bound: the [`RegionSeam::StampWidth`] stub loads `side / 2048` from
    // `ActiveRegionScalars::stamp_cull_width_bits` and then executes the retail
    // `divss xmm0, [esp+50h]`, so `width_bound = side / pageSize` at every mip.
    for mip in 0..=4u32 {
        let page_size = PAGE_LATTICE_METERS * (1u32 << mip) as f32;
        let stub_width = (SIDE / PAGE_LATTICE_METERS) / (1u32 << mip) as f32;
        assert_eq!(stub_width, SIDE / page_size, "mip {mip} stub width");
        let pages = accepted(mip, source_min, stub_width);
        // Every accepted page overlaps the source patch and every rejected page does not.
        let page_count = (2.0 * FRAME_HALF / page_size) as u32;
        for index in 0..page_count {
            let page_min = index as f32 * page_size - FRAME_HALF;
            let overlaps = page_min < source_min + SIDE && page_min + page_size > source_min;
            assert_eq!(
                pages.iter().any(|&(tile, _)| tile == index),
                overlaps,
                "mip {mip} page {index} overlap classification"
            );
        }
    }

    let widened = accepted(0, source_min, SIDE / PAGE_LATTICE_METERS);
    assert_eq!(
        widened.iter().map(|&(tile, _)| tile).collect::<Vec<_>>(),
        vec![2, 3, 4, 5],
        "4 x 4 = 16 mip-0 pages cover the 8 km city"
    );
    // The destination quad width is still the retail page lattice: four 2048 m pages cover the
    // 8192 m city exactly, so the write-back is never squeezed.
    assert_eq!(widened.len() as f32 * PAGE_LATTICE_METERS, SIDE);
}
