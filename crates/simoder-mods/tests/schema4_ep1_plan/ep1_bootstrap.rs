//! Thematic EP1 Confluence plan tests: ep1 bootstrap.

use super::*;
use common::symbols::deposit_instance;

#[test]
fn confluence_plan_uses_ep1_city_bootstrap_states_end_to_end() {
    ensure_game_data();
    let (coal, ore, oil, water) = (
        deposit_instance("deposit.coal"),
        deposit_instance("deposit.ore"),
        deposit_instance("deposit.oil"),
        deposit_instance("deposit.water"),
    );
    let temp = tempfile::Builder::new()
        .prefix("confluence-e2e-")
        .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
        .expect("temp dir");
    let mod_root = write_confluence_test_mod(temp.path(), &default_layout());
    let loaded = load_region_mod(&mod_root).expect("synthetic Confluence mod loads");
    let region = loaded.valid_regions().next().expect("valid region").clone();
    let binding = SynthesisBinding::defaults_for(&region);
    let states = confluence_city_states().expect("city states");
    let plan = plan_region(&mod_root, &region).expect("synthetic Confluence region plans");
    assert_confluence_plan_uses_ep1(&plan, &region, &binding, &states, using_real_game_data());

    // E1-06: city-1027's portal sits at its destination hub outside the 2 km city box; the EP1
    // plan must not run the discarded synthetic city-tail edge-marker gate.
    assert!(
        canonical_hubs()[1].0 > SYNTHETIC_CONFLUENCE_CITY_CENTERS[1].0 + 1024.0,
        "1027 destination hub lies outside its 2 km box"
    );

    // Declared terrain/coal override the bootstrap; absent masks keep the matching EP1 maps.
    let state_1026 = &states[0];
    let city = plan
        .entries
        .iter()
        .find(|entry| entry.role() == "city.egb" && entry.city() == Some("city-1026"))
        .expect("city-1026 state");
    let raw = gunzip_state(&city.data).expect("city state gzip");
    let (_, maps, _) = decode_state_prefix(&raw).expect("prefix");
    assert!(map(&maps, 0x6F9F_6AB3).iter().all(|&v| v == 3000));
    assert!(map(&maps, 0xAB4A_0EA0).iter().all(|&v| v == 1880));
    assert!(map(&maps, coal).iter().all(|&v| v == 20_000));
    for kept in [
        ore,         // ore (no mask declared)
        oil,         // oil
        water,       // water
        0xF99E_6CEA, // static water base
        0x138E_B1EF, // static oil base
        simoder_mods::schema4::FOREST_STATE_LAYER_ID,
        simoder_mods::schema4::SOIL_STATE_LAYER_ID,
        simoder_mods::schema4::WIND_STATE_LAYER_ID,
    ] {
        assert_eq!(
            map(&maps, kept),
            map(&state_1026.maps, kept),
            "absent-mask layer 0x{kept:08X} keeps the EP1 bootstrap map"
        );
    }
}

/// The city-state EcoMap terrain (`0x6F9F6AB3`) and water-depth (`0xAB4A0EA0`) layers are native
/// south-first, matching the authored region `terrain.png` and the F0 height payload (`03E421F0`).
/// A row-banded region terrain field proves the EcoMap layers keep the F0 row order, including on
/// the EP1 bootstrap overlay path used by the Confluence fixture.
#[test]
fn city_ecomap_terrain_keeps_the_f0_south_first_row_order() {
    ensure_game_data();
    let temp = tempfile::Builder::new()
        .prefix("confluence-orientation-")
        .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
        .expect("temp dir");
    let mod_root = write_confluence_test_mod(temp.path(), &default_layout());
    // city-1026 sits at (-1536, 2560), 2 km: its F0 256² field samples region rows 2240..=2495 and
    // cols 1728..=1983 (south-first, 8 m/px). Author region rows 2240 + r with 1001 + 4r so F0
    // row 0 = 1001 and row 255 = 2021; the rest of the region stays 3000. The EcoMap (128²)
    // averages F0 pairs: south row 0 = 1003 and last row = 2019.
    let side = REGION_TERRAIN_FIELD_PX as usize;
    let mut terrain = vec![3000_u16; side * side];
    for row in 0..256_usize {
        let value = 1001 + 4 * row as u16;
        for col in 1728..1984 {
            terrain[(2240 + row) * side + col] = value;
        }
    }
    write_region_terrain_words(&mod_root, "confluence-s4", &terrain);
    let plan = load_plan(&mod_root).expect("confluence orientation plan");
    // MetaData `map.cities[].z` uses the shared-plot declared anchor Z (the same value as the
    // `0x8C9C3F0F` plot anchor), not the region-terrain-derived F0 centre.
    let declaration: serde_json::Value = serde_json::from_slice(
        plan.entries
            .iter()
            .find(|entry| entry.role() == "region.declaration")
            .expect("region declaration")
            .data
            .as_slice(),
    )
    .expect("declaration JSON");
    let z_values: Vec<f64> = declaration["map"]["cities"]
        .as_array()
        .expect("map.cities")
        .iter()
        .map(|entry| entry["z"].as_f64().expect("map city z"))
        .collect();
    // Fixture binding order: city-1026..city-1030 with declared shared-plot anchor Z values.
    assert_eq!(
        z_values,
        vec![-870.0, -870.0, -870.0, -870.0, -855.0],
        "shared-plot anchor Z"
    );
    // F0 keeps the authored south-first order.
    let f0 = plan
        .entries
        .iter()
        .find(|entry| entry.role() == "terrain.height" && entry.city() == Some("city-1026"))
        .expect("city-1026 F0 entry");
    assert_eq!(f0.data.len(), 20 + 256 * 256 * 2, "2 km city F0 payload");
    let f0_word = |row: usize| -> u16 {
        let offset = 20 + row * 256 * 2;
        u16::from_le_bytes([f0.data[offset], f0.data[offset + 1]])
    };
    assert_eq!(
        f0_word(0),
        1001,
        "F0 row 0 is the authored south band (south-first)"
    );
    assert_eq!(f0_word(255), 2021, "F0 last row is the authored north band");
    // EcoMap terrain and water depth keep the south-first row order.
    let city = plan
        .entries
        .iter()
        .find(|entry| entry.role() == "city.egb" && entry.city() == Some("city-1026"))
        .expect("city-1026 state");
    let raw = gunzip_state(&city.data).expect("city state gzip");
    let (_, maps, _) = decode_state_prefix(&raw).expect("prefix");
    let terrain = map(&maps, 0x6F9F_6AB3);
    let depth = map(&maps, 0xAB4A_0EA0);
    assert_eq!(terrain.len(), (SIDE * SIDE) as usize, "2 km city eco side");
    let last_row = (SIDE * SIDE - SIDE) as usize;
    assert_eq!(
        terrain[0], 1003,
        "EcoMap terrain row 0 is the authored south band"
    );
    assert_eq!(
        terrain[last_row], 2019,
        "EcoMap terrain last row is the authored north band"
    );
    assert_eq!(depth[0], 4880 - 1003, "south row water depth");
    assert_eq!(depth[last_row], 4880 - 2019, "north row water depth");
    assert!(depth[last_row] < depth[0], "north row is deeper");
}

/// Committed (tracked) 81-path + EP1 interaction: a synthetic Confluence-shaped 5-city
/// region carries 81 mixed-mode paths in exact retail order and all 14 entries, while the five
/// EP1-bootstrapped city states keep their own bootstrap path counts (not the region's 81).
#[test]
fn confluence_ep1_cities_keep_bootstrap_paths_when_region_carries_synthetic_81_paths() {
    ensure_game_data();
    let states = confluence_city_states().expect("EP1 city states");
    let bootstrap_counts: BTreeSet<usize> = states
        .iter()
        .map(|state| {
            decode_pathset_prefix(&state.path_set)
                .expect("bootstrap path set")
                .0
                .paths
                .len()
        })
        .collect();
    assert!(
        bootstrap_counts.iter().all(|&count| count != 81),
        "EP1 bootstrap city paths must not be the 81 region paths: {bootstrap_counts:?}"
    );
    let temp = tempfile::Builder::new()
        .prefix("confluence-81-path-")
        .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
        .expect("temp dir");
    let mod_root = write_confluence_test_mod(temp.path(), &default_layout());
    let routes = synthetic_confluence_81_path_routes(&canonical_hubs());
    fs::write(
        mod_root.join("regions/confluence-s4/routes.toml"),
        routes.as_bytes(),
    )
    .expect("write synthetic 81-path routes");
    let loaded = load_region_mod(&mod_root).expect("synthetic 81-path Confluence mod loads");
    let rejections: Vec<String> = loaded
        .rejections()
        .map(|rejection| {
            format!(
                "{} at {}: {}",
                rejection.rule(),
                rejection.location(),
                rejection.message()
            )
        })
        .collect();
    assert!(
        rejections.is_empty(),
        "synthetic 81-path routes must validate: {rejections:?}"
    );
    let region = loaded.valid_regions().next().expect("valid region").clone();
    let roads = region.roads.as_ref().expect("transport network");
    assert_eq!(
        (roads.roads.len(), roads.rail.len(), roads.waterways.len()),
        (28, 36, 17)
    );
    let plan = plan_region(&mod_root, &region).expect("81-path Confluence region plans");
    let binding = SynthesisBinding::defaults_for(&region);
    assert_confluence_plan_uses_ep1(&plan, &region, &binding, &states, using_real_game_data());
    // Region state carries all 81 region paths in exact retail order with the pinned entries.
    let region_state = plan
        .entries
        .iter()
        .find(|entry| matches!(entry.role, EntryRole::RegionState))
        .expect("region state");
    let raw = gunzip_state(&region_state.data).expect("region state gzip");
    let (_, _, tail) = decode_state_prefix(&raw).expect("region state prefix");
    let (_, table_len) = SparseUnitTable::parse_prefix(&raw[tail..]).expect("region units");
    let (region_paths, _) =
        decode_pathset_prefix(&raw[tail + table_len..]).expect("region path set");
    assert_eq!(
        region_paths.paths.len(),
        81,
        "region carries 81 transport paths"
    );
    let mut expected = Vec::new();
    expected.extend([0x017A_430A_u32; 9]); // orders 0-8: hub + extra highways
    expected.extend([0x4CB8_F48E; 2]); // 9-10 bridge
    expected.extend([0x5203_387D; 4]); // 11-14 ramp
    expected.extend([0x04F9_0CCD; 10]); // 15-24 water-a
    expected.extend([0xF2C4_6AA3; 4]); // 25-28 water-b
    expected.extend([0xB6D3_0176; 3]); // 29-31 water-c
    expected.extend([0x7B7A_0394; 11]); // 32-42 rail-a
    expected.extend([0x6F14_0E38; 12]); // 43-54 rail-b
    expected.extend([0xC24E_2FF4; 6]); // 55-60 rail-c
    expected.extend([0x5509_DDA9; 7]); // 61-67 rail-d
    expected.extend([0x173E_62C1; 8]); // 68-75 access
    expected.extend([0x7BCA_0112; 3]); // 76-78 stub
    expected.push(0x6F3F_4505); // 79 city-spur
    expected.push(0xBFE0_1791); // 80 great-works-access
    assert_eq!(expected.len(), 81);
    assert_eq!(
        region_paths
            .paths
            .iter()
            .map(|path| path.entry_id)
            .collect::<Vec<_>>(),
        expected,
        "region path entries follow retail order 0..=80"
    );
    // The five EP1 city states keep the bootstrap path count; the 81-path region set is not
    // copied into them (assert_confluence_plan_uses_ep1 already checked the bootstrap set).
    for entry in plan
        .entries
        .iter()
        .filter(|entry| entry.role() == "city.egb")
    {
        let city = entry.city().expect("city state names its city");
        let city_raw = gunzip_state(&entry.data).expect("city state gzip");
        let (_, _, tail) = decode_state_prefix(&city_raw).expect("city state prefix");
        let (_, table_len) = SparseUnitTable::parse_prefix(&city_raw[tail..]).expect("city units");
        let (city_paths, _) =
            decode_pathset_prefix(&city_raw[tail + table_len..]).expect("city path set");
        assert!(
            bootstrap_counts.contains(&city_paths.paths.len()),
            "{city} keeps an EP1 bootstrap path count (got {})",
            city_paths.paths.len()
        );
        assert_ne!(
            city_paths.paths.len(),
            81,
            "{city} must not carry the region's 81 paths"
        );
    }
}
