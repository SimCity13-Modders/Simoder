#![forbid(unsafe_code)]

//! Height-span, shader identity, control-map program and profile reload slices.

use super::*;

/// The vertical height span is the retail authored contract and is never profile-derived.
///
/// The `8 km` SuperFlat map authors its F0/water data against `z = word / 65535 * 2048 - 1024`
/// (`5696 -> -846.0 m`), and the F0 placement sampler, the `UpdatePhysicsMap` raster divide and
/// the Bullet `AddTerrain` z extent all consume that same span. A profile may widen only the
/// horizontal plane, so no seam may write the `maxScale` cell `[0x0103E884]`: the retail setter
/// `0x00BF2C00` is a verified-but-unpatched anchor and the site executes its retail bytes
/// unchanged for every context (custom and vanilla alike).
#[test]
fn vertical_height_span_stays_the_retail_2048_in_every_context() {
    // The authored contract span, derived from the unchanged vertical play area.
    assert_eq!(HEIGHT_SPAN_METERS, 2048.0);
    assert_eq!(HEIGHT_SPAN_METERS, 2.0 * PLAY_AREA_HALF_EXTENT);
    assert_eq!(HEIGHT_SPAN_BITS, 0x4500_0000, "2048.0f bit pattern");

    // The only installed terrain-scale substitution is the horizontal UV half extent.
    assert!(
        PATCHED_SEAMS.contains(&RegionSeam::TerrainScaleSetter),
        "the horizontal UV half extent is profile-scaled"
    );
    assert!(
        !PATCHED_SEAMS.contains(&RegionSeam::TerrainMaxScaleSetter),
        "the vertical height span setter must execute its retail bytes"
    );
    // Byte-exact retail replay by construction: no installed patch targets the retail setter.
    for seam in PATCHED_SEAMS {
        assert_ne!(
            seam.retail_spec().0,
            0x007F_2C00,
            "{seam} would substitute the vertical height span"
        );
    }
    // The site stays a resolved, prefix-checked catalogue anchor: this is the exact retail
    // `movss xmm0, [esp+4]` entry, so the resolver still fails closed on a drifted build.
    assert_eq!(
        RegionSeam::TerrainMaxScaleSetter.retail_spec(),
        (0x007F_2C00, &[0xF3, 0x0F, 0x10, 0x44, 0x24, 0x04][..]),
        "the maxScale setter anchor is the verified retail instruction"
    );
    assert!(RegionSeam::TerrainMaxScaleSetter.is_procedure_entry());
    assert!(RegionSeam::VARIANTS.contains(&RegionSeam::TerrainMaxScaleSetter));

    // Both city contexts keep the constant: a custom profile only changes the horizontal words.
    let reg = RegionEnvironmentRegistry::new();
    let p8k = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap();
    reg.register_profile("mod.city", u64::from(CITY_ENVIRONMENT), p8k)
        .unwrap();
    assert!(
        reg.activate_environment(u64::from(CITY_ENVIRONMENT))
            .is_some()
    );
    publish_city_environment(&reg, CITY_ENVIRONMENT);
    assert!(reg.is_city_custom_active());
    assert_eq!(
        reg.active_scalars()
            .half_extent_bits
            .load(std::sync::atomic::Ordering::Acquire),
        4096.0f32.to_bits(),
        "the horizontal UV half extent follows the 8 km profile"
    );
    // Vanilla context: the same constant, the retail half extent.
    reg.clear_active_environment();
    assert_eq!(
        reg.active_scalars()
            .half_extent_bits
            .load(std::sync::atomic::Ordering::Acquire),
        1024.0f32.to_bits()
    );
}

#[test]
fn shader_name_predicate_requires_the_exact_native_name() {
    assert!(is_copy_control_map_shader(COPY_CONTROL_MAP_SHADER_NAME));
    // Native CreatePixelShaderCache record: 32 WCHARs, UTF-16LE after the loader's word swap
    // (`0x008F1420`); the selector reads the first 26 WCHARs (name + NUL).
    let wide_le: Vec<u8> = COPY_CONTROL_MAP_SHADER_NAME
        .iter()
        .flat_map(|&byte| [byte, 0])
        .collect();
    assert!(is_copy_control_map_shader(&wide_le));
    let mut record = wide_le.clone();
    record.extend([0u8; 12]); // 32-WCHAR (64-byte) game record
    assert!(is_copy_control_map_shader(&record[..wide_le.len()]));
    assert!(!is_copy_control_map_shader(&record)); // trailing record bytes are not the name
    let wide_be: Vec<u8> = COPY_CONTROL_MAP_SHADER_NAME
        .iter()
        .flat_map(|&byte| [0, byte])
        .collect();
    assert!(is_copy_control_map_shader(&wide_be));
    let mut case_wide = wide_le.clone();
    case_wide[0] = b'C'; // wrong case never matches
    assert!(!is_copy_control_map_shader(&case_wide));
    // Missing, extended, trailing, or truncated names never select the float32 variant.
    assert!(!is_copy_control_map_shader(b"copyControlMapToHeightMap"));
    assert!(!is_copy_control_map_shader(
        b"copyControlMapToHeightMap\0\0"
    ));
    assert!(!is_copy_control_map_shader(b"copyControlMapToHeightMap2\0"));
    assert!(!is_copy_control_map_shader(b""));
}

/// Live build EC95AE0F (20:34:00.634) observed `EBX = 0x184A0008` as a 0x150-byte shader-cache
/// record whose first 20 bytes are a header (`01 00 00 00`, uninitialised `CD`s, a
/// pointer-ish word, `E7 00 00 00`, `06 00 08 00`) followed by the ASCII name at `+0x14`
/// (`SP_Graph…` for the first record). The copy-control record is later, so the name must be
/// located anywhere in the record sample — not at offset 0 and not as UTF-16.
#[test]
fn native_record_name_is_ascii_after_the_twenty_byte_header() {
    let live_header: [u8; 20] = [
        0x01, 0x00, 0x00, 0x00, 0xCD, 0xCD, 0xCD, 0xCD, 0x98, 0x2D, 0x95, 0x00, 0xE7, 0x00, 0x00,
        0x00, 0x06, 0x00, 0x08, 0x00,
    ];
    let mut first = [0u8; COPY_CONTROL_MAP_RECORD_SAMPLE_LEN];
    first[..live_header.len()].copy_from_slice(&live_header);
    first[live_header.len()..live_header.len() + 8].copy_from_slice(b"SP_Graph");
    assert_eq!(
        copy_control_map_name_offset(&first),
        None,
        "the first cache record is SP_Graph, not the copy-control shader"
    );

    // Same header + the ASCII copy-control name at +0x14.
    let mut copy = first;
    let at = live_header.len();
    copy[at..at + COPY_CONTROL_MAP_SHADER_NAME.len()].copy_from_slice(COPY_CONTROL_MAP_SHADER_NAME);
    assert_eq!(copy_control_map_name_offset(&copy), Some(0x14));

    // A header with one extra uninitialised byte (+0x15) is still located by the scan.
    let mut shifted = [0u8; COPY_CONTROL_MAP_RECORD_SAMPLE_LEN];
    shifted[..live_header.len()].copy_from_slice(&live_header);
    shifted[live_header.len()] = 0xCD;
    shifted[at + 1..at + 1 + COPY_CONTROL_MAP_SHADER_NAME.len()]
        .copy_from_slice(COPY_CONTROL_MAP_SHADER_NAME);
    assert_eq!(copy_control_map_name_offset(&shifted), Some(0x15));

    // Offset 0 (ASCII and UTF-16 LE/BE) remains supported for synthetic/other record forms.
    let mut ascii_at_zero = [0u8; COPY_CONTROL_MAP_RECORD_SAMPLE_LEN];
    ascii_at_zero[..COPY_CONTROL_MAP_SHADER_NAME.len()]
        .copy_from_slice(COPY_CONTROL_MAP_SHADER_NAME);
    assert_eq!(copy_control_map_name_offset(&ascii_at_zero), Some(0));
    let wide_le: Vec<u8> = COPY_CONTROL_MAP_SHADER_NAME
        .iter()
        .flat_map(|&byte| [byte, 0])
        .collect();
    let mut wide_record = [0u8; COPY_CONTROL_MAP_RECORD_SAMPLE_LEN];
    wide_record[..wide_le.len()].copy_from_slice(&wide_le);
    assert_eq!(copy_control_map_name_offset(&wide_record), Some(0));

    // Prefix/suffix/case variants never match, even at the right offset.
    let mut extended = copy;
    extended[at + 25] = b'2';
    assert_eq!(copy_control_map_name_offset(&extended), None);
    let mut wrong_case = copy;
    wrong_case[at] = b'C';
    assert_eq!(copy_control_map_name_offset(&wrong_case), None);
}

/// The cold cache record list starts with `SP_Graphics/...` shaders and the copy record's name is
/// not reliable, so the selector identifies the copy shader by its **compiled body**:
/// the retail 120-byte body (`RETAIL_COPY_CONTROL_INSTRUCTIONS`, at `+620..+740` of the 740-byte
/// slot) or the first 120 bytes of the canonical neutral 4-tap body when the pixel-cache lane
/// already substituted it.
#[test]
fn copy_control_map_program_is_identified_by_its_bytecode_body() {
    let mut stock = [0u8; COPY_CONTROL_MAP_PROGRAM_SLOT_LEN];
    stock[620..740].copy_from_slice(COPY_CONTROL_MAP_STOCK_BODY);
    assert_eq!(
        copy_control_map_program_kind(&stock, 4096),
        Some("stock"),
        "retail 120-byte body at the end of the 740-byte slot"
    );
    // Field at the `+620` program-body offset is only the first 120 bytes of the 572-byte body.
    let canonical_4k = copy_control_map_instruction_bytes(4096);
    let mut patched = [0u8; COPY_CONTROL_MAP_PROGRAM_SLOT_LEN];
    patched[620..740].copy_from_slice(&canonical_4k[..120]);
    assert_eq!(
        copy_control_map_program_kind(&patched, 4096),
        Some("patched")
    );
    assert_eq!(
        copy_control_map_program_kind(&patched, 8192),
        None,
        "canonical body is side-specific (4096 vs 8192 constants)"
    );
    let other = [0u8; COPY_CONTROL_MAP_PROGRAM_SLOT_LEN];
    assert_eq!(copy_control_map_program_kind(&other, 4096), None);
}

#[test]
fn owner_profile_replacement_is_atomic_prunes_and_restores_vanilla() {
    let reg = RegionEnvironmentRegistry::new();
    let p4k = CityDimensionProfile::new(4096, 256, 512, 512, 2048).unwrap();
    let p8k = resolved(CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap());
    reg.register_profile("mod.alpha", 1, p4k).unwrap();
    reg.register_profile("mod.alpha", 2, p4k).unwrap();
    assert_eq!(reg.activate_environment(1), Some(p4k));

    // Replacing the owner's whole set prunes the dropped generation and re-applies the new
    // dimensions of the still-active environment.
    reg.replace_owner_profiles("mod.alpha", &[(1, p8k), (3, p4k)])
        .unwrap();
    assert_eq!(reg.owner_profiles("mod.alpha"), vec![(1, p8k), (3, p4k)]);
    assert!(reg.get_profile(2).is_none());
    assert!(reg.is_custom_active());
    assert_eq!(reg.active_profile(), Some(p8k));

    // Dropping the active environment restores the vanilla 2048 m fast-path.
    reg.replace_owner_profiles("mod.alpha", &[(3, p4k)])
        .unwrap();
    assert_eq!(reg.active_environment_id(), None);
    assert!(!reg.is_custom_active());
    assert!(reg.active_profile().is_none());

    // LMT-16: replacing an owner's set is dynamic, not capped at 64 profiles.
    let before = reg.owner_profiles("mod.alpha");
    let large: Vec<(u64, CityDimensionProfile)> = (0..96_u64).map(|i| (100 + i, p4k)).collect();
    reg.replace_owner_profiles("mod.alpha", &large).unwrap();
    assert_eq!(reg.owner_profiles("mod.alpha").len(), 96);
    reg.replace_owner_profiles("mod.alpha", &before).unwrap();
    // Rejected replacements still mutate nothing.
    reg.register_profile("mod.beta", 7, p4k).unwrap();
    assert!(
        reg.replace_owner_profiles("mod.alpha", &[(7, p4k)])
            .is_err()
    );
    assert_eq!(reg.owner_profiles("mod.alpha"), before);
    assert_eq!(reg.owner_profiles("mod.beta"), vec![(7, p4k)]);

    // Duplicate environment ids collapse to the last value instead of failing.
    reg.replace_owner_profiles("mod.alpha", &[(9, p4k), (9, p8k)])
        .unwrap();
    assert_eq!(reg.get_profile(9), Some(p8k));
    assert_eq!(reg.owner_profiles("mod.alpha"), vec![(9, p8k)]);
    assert_eq!(before, vec![(3, p4k)]);
}

/// Region dimension profiles publish and roll back together with the other native effects.
#[test]
fn reload_region_profiles_publish_and_roll_back_atomically() {
    use simoder_d3d9::base_bridge::{ModReloadDraft, UiStateHost};
    use simoder_d3d9::runtime::IntegratedSimoderRuntime;
    use simoder_mods::UiPatchDescriptor;

    const OWNER: &str = "region.reload.owner";
    const OTHER: &str = "region.reload.other";
    const ACTIVE_ENV: u64 = 4_000_000_000_000_101;
    const SPAWNED_ENV: u64 = 4_000_000_000_000_102;
    const FOREIGN_ENV: u64 = 4_000_000_000_000_103;

    let runtime = IntegratedSimoderRuntime::new();
    let registry = global_region_registry();
    let p4k = CityDimensionProfile::new(4096, 256, 512, 512, 2048).unwrap();
    let p8k = resolved(CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap());
    let patch = |owner: &str, generation: u64| {
        serde_json::from_value::<UiPatchDescriptor>(serde_json::json!({
            "ownerModId": owner, "ownerGeneration": generation,
            "patchId": format!("{owner}.region"), "view": "main.menu", "slot": "menu.actions",
            "op": "append", "node": { "kind": "button" }
        }))
        .unwrap()
    };
    let draft = |generation: u64, entries: Vec<(u64, CityDimensionProfile)>| ModReloadDraft {
        region_environments: entries,
        ..ModReloadDraft::new(OWNER, generation)
    };

    assert_eq!(registry.owner_profiles(OWNER), Vec::new());
    runtime
        .publish_mod_reload(draft(2, vec![(ACTIVE_ENV, p4k)]))
        .unwrap();
    assert_eq!(registry.get_profile(ACTIVE_ENV), Some(p4k));
    // Select the published environment so the rollback has a selection to restore.
    assert_eq!(registry.activate_environment(ACTIVE_ENV), Some(p4k));

    // A generation rejected by any other authoring effect must roll back both the pruning it
    // staged and the environment selection that pruning cleared.
    let mut rejected = draft(3, vec![(SPAWNED_ENV, p4k)]);
    rejected.ui_patches = Some((9, vec![patch(OWNER, 2)]));
    assert!(runtime.publish_mod_reload(rejected).is_err());
    assert_eq!(registry.get_profile(ACTIVE_ENV), Some(p4k));
    assert!(registry.get_profile(SPAWNED_ENV).is_none());
    assert_eq!(registry.active_environment_id(), Some(ACTIVE_ENV));
    assert_eq!(registry.active_profile(), Some(p4k));

    // A cross-owner `environment_id` collision rejects the whole draft before anything is pruned.
    registry.register_profile(OTHER, FOREIGN_ENV, p4k).unwrap();
    let mut collision = draft(3, vec![(FOREIGN_ENV, p8k)]);
    collision.ui_patches = Some((9, vec![patch(OWNER, 3)]));
    assert!(runtime.publish_mod_reload(collision).is_err());
    assert_eq!(registry.owner_profiles(OWNER), vec![(ACTIVE_ENV, p4k)]);
    assert_eq!(registry.get_profile(FOREIGN_ENV), Some(p4k));

    // A successful generation prunes the profile it no longer registers, including the selection.
    runtime
        .publish_mod_reload(draft(3, vec![(SPAWNED_ENV, p8k)]))
        .unwrap();
    assert_eq!(registry.owner_profiles(OWNER), vec![(SPAWNED_ENV, p8k)]);
    assert!(registry.get_profile(ACTIVE_ENV).is_none());
    assert_eq!(registry.active_environment_id(), None);
    assert!(!registry.is_custom_active());

    // LMT-16: publishing >64 region environments succeeds and prunes the previous generation.
    let large: Vec<(u64, CityDimensionProfile)> =
        (0..96_u64).map(|index| (1000 + index, p4k)).collect();
    runtime.publish_mod_reload(draft(4, large)).unwrap();
    assert_eq!(registry.owner_profiles(OWNER).len(), 96);
    assert!(registry.get_profile(SPAWNED_ENV).is_none());

    registry.unregister_owner_profiles(OWNER);
    registry.unregister_owner_profiles(OTHER);
}

#[test]
fn zoning_chunk_slot_mirrors_the_retail_slot_header() {
    use std::mem::offset_of;

    // Retail walks 49 slots with `add esi, 24h`, and `clear` (`0x0062_3440`) resets the first
    // vector and the count while the constructor empties the second one, so every offset below is
    // part of the ABI the detour has to preserve.
    assert_eq!(std::mem::size_of::<ZoningChunkSlot>(), 36);
    assert_eq!(offset_of!(ZoningChunkSlot, aux_begin), 0x00);
    assert_eq!(offset_of!(ZoningChunkSlot, aux_end), 0x04);
    assert_eq!(offset_of!(ZoningChunkSlot, aux_capacity), 0x08);
    assert_eq!(offset_of!(ZoningChunkSlot, reserved_0c), 0x0C);
    assert_eq!(offset_of!(ZoningChunkSlot, count), 0x10);
    assert_eq!(offset_of!(ZoningChunkSlot, begin), 0x14);
    assert_eq!(offset_of!(ZoningChunkSlot, end), 0x18);
    assert_eq!(offset_of!(ZoningChunkSlot, capacity), 0x1C);
    assert_eq!(offset_of!(ZoningChunkSlot, reserved_20), 0x20);

    // A default-initialised slot is what the retail constructor produces: both vectors empty and
    // the shared count zeroed, which is the null-begin/null-capacity sequence `push_back` accepts.
    let slot = ZoningChunkSlot::default();
    assert_eq!((slot.aux_begin, slot.aux_end, slot.aux_capacity), (0, 0, 0));
    assert_eq!(slot.count, 0);
    assert_eq!((slot.begin, slot.end, slot.capacity), (0, 0, 0));
}
