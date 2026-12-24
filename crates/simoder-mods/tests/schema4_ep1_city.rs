#![forbid(unsafe_code)]

//! EP1 Confluence city bootstrap extraction, layout matching and identity rewriting.
//!
//! These tests never ship EA record bytes: they exercise the runtime extractor against real or
//! synthetic game data, the fail-closed layout/geometry contract, reordered declared cities and the
//! identity rewrite. Plan-level behaviour lives in `schema4_ep1_plan.rs`.

mod common;

use std::collections::BTreeSet;

use common::game_data::{
    SYNTHETIC_CONFLUENCE_CITY_CENTERS, SYNTHETIC_CONFLUENCE_CITY_TIERS, ensure_game_data,
    synthetic_game_data_dir_omitting_city_state, using_real_game_data,
};
use simoder_mods::schema4::{
    CITY_BOX_ID, CONFLUENCE_CITY_STATE_INSTANCES, CityBinding, DATA_VIEW_ID, DEPOSIT_ORDER,
    DepositLayerMasks, Ep1CityError, Ep1CityIdentity, FOREST_STATE_LAYER_ID, HAS_COAL_BIN_ID,
    RegionCityPlacement, SHARED_PLOT_ANCHOR_ID, SIMODER_CITY_UID_BASE, SIMODER_ENVIRONMENT_BASE,
    SOIL_STATE_LAYER_ID, STATE_LAYER_ORDER, STATIC_OIL_STATE_LAYER_ID, STATIC_WATER_STATE_LAYER_ID,
    SparseUnitTable, TERRAIN_STATE_LAYER_ID, WATER_DEPTH_STATE_LAYER_ID, WIND_STATE_LAYER_ID,
    city_state_maps_with_terrain, confluence_city_states, decode_pathset_prefix,
    decode_state_prefix, encode_state_prefix, extract_confluence_city_states,
    match_confluence_city_states, parse_ep1_city_state, region_shape_templates,
    rewrite_ep1_city_state,
};

const SIDE: u32 = 128;
const CELLS: usize = 128 * 128;

fn record(table: &SparseUnitTable, id: u32) -> &simoder_mods::schema4::UnitRecord {
    table
        .table
        .units
        .iter()
        .find(|unit| unit.id == id)
        .unwrap_or_else(|| panic!("unit 0x{id:08X} missing"))
}

fn map(maps: &[simoder_mods::schema4::StateMap], id: u32) -> &[i32] {
    &maps
        .iter()
        .find(|map| map.id == id)
        .unwrap_or_else(|| panic!("map 0x{id:08X} missing"))
        .values
}

fn canonical_placements() -> Vec<RegionCityPlacement> {
    SYNTHETIC_CONFLUENCE_CITY_CENTERS
        .iter()
        .enumerate()
        .map(|(index, (x, y))| RegionCityPlacement {
            uid: SIMODER_CITY_UID_BASE + index as u32,
            x_meters: *x,
            y_meters: *y,
            anchor_z: -870.0,
            box_half_meters: [1024.0, 1024.0],
            deposit_ratings: None,
        })
        .collect()
}

fn canonical_bindings() -> Vec<CityBinding> {
    SYNTHETIC_CONFLUENCE_CITY_CENTERS
        .iter()
        .enumerate()
        .map(|(index, _)| CityBinding {
            city: format!("city-{}", 1026 + index),
            environment: SIMODER_ENVIRONMENT_BASE + index as u32,
            city_uid: SIMODER_CITY_UID_BASE + index as u32,
        })
        .collect()
}

fn canonical_great_work_uid() -> u32 {
    SIMODER_CITY_UID_BASE + SYNTHETIC_CONFLUENCE_CITY_CENTERS.len() as u32
}

/// Declared terrain, coal, ore, oil and water 128² maps used by the rewrite tests.
type DeclaredMaps = (Vec<u16>, Vec<u16>, Vec<u16>, Vec<u16>, Vec<u16>);

fn canonical_declared_maps() -> DeclaredMaps {
    (
        vec![3000_u16; CELLS],
        vec![1111_u16; CELLS],
        vec![2222_u16; CELLS],
        vec![3333_u16; CELLS],
        vec![4444_u16; CELLS],
    )
}

#[test]
fn ep1_city_states_extract_from_game_data() {
    ensure_game_data();
    let real = using_real_game_data();
    let states = confluence_city_states().expect("Confluence bootstrap city states");
    assert_eq!(states.len(), 5, "five Confluence bootstrap city states");
    assert_eq!(
        states
            .iter()
            .map(|state| state.instance)
            .collect::<Vec<_>>(),
        CONFLUENCE_CITY_STATE_INSTANCES.to_vec()
    );
    for (index, state) in states.iter().enumerate() {
        assert_eq!(state.header.version, 17, "city {index} version");
        assert_eq!(state.header.map_version, 3, "city {index} map version");
        assert_eq!(state.header.ticks, 0, "city {index} ticks");
        assert_eq!(state.maps.len(), STATE_LAYER_ORDER.len());
        assert!(state.maps.iter().all(|map| map.side == SIDE));
        assert_eq!(state.city_boxes.len(), 5, "city {index} CityBoxes");
        assert!(
            state
                .city_boxes
                .iter()
                .any(|b| b.x_meters.abs() < 1e-3 && b.y_meters.abs() < 1e-3),
            "city {index} own CityBox at 0,0"
        );
        let tiers = &state.deposit_tiers;
        let (coal, ore, oil, _water) = SYNTHETIC_CONFLUENCE_CITY_TIERS[index];
        // Retail zone Global Resource Bins agree with the tracked retail anchor tiers.
        assert_eq!((tiers.coal, tiers.ore, tiers.oil), (coal, ore, oil));
        let forest = map(&state.maps, FOREST_STATE_LAYER_ID);
        let soil = map(&state.maps, SOIL_STATE_LAYER_ID);
        let wind = map(&state.maps, WIND_STATE_LAYER_ID);
        assert!(forest.iter().any(|&value| value > 0), "city {index} forest");
        assert!(soil.iter().any(|&value| value > 0), "city {index} soil");
        assert!(wind.iter().any(|&value| value > 0), "city {index} wind");
        assert_eq!(state.zones.len(), 21_404, "city {index} zones length");
        let (path_set, path_len) = decode_pathset_prefix(&state.path_set).expect("path set");
        assert_eq!(path_len, state.path_set.len());
        let units = state.table.table.units.len();
        assert!(
            matches!(units, 37 | 38),
            "city {index} bootstrap unit count {units}"
        );
        if real {
            let (expected_units, paths) = match index {
                0 => (38, 73),
                1 => (37, 74),
                2 => (38, 73),
                3 => (38, 72),
                _ => (38, 73),
            };
            assert_eq!(units, expected_units, "city {index} retail units");
            assert_eq!(path_set.paths.len(), paths, "city {index} retail paths");
        }
    }
}

#[test]
fn missing_or_malformed_confluence_city_state_fails_closed() {
    ensure_game_data();
    let states = confluence_city_states().expect("states");
    // Extraction: a package without one of the five city-state TGIs is a typed failure.
    let missing = CONFLUENCE_CITY_STATE_INSTANCES[2];
    let dir = synthetic_game_data_dir_omitting_city_state(missing);
    let error = extract_confluence_city_states(Some(dir.path()))
        .expect_err("missing bootstrap city state must fail extraction");
    let message = error.to_string().to_ascii_uppercase();
    assert!(
        message.contains("MISSING CONFLUENCE BOOTSTRAP CITY"),
        "unexpected extraction error: {error}"
    );
    assert!(
        message.contains(&format!("{missing:08X}")),
        "extraction error should name the missing instance {missing:08X}: {error}"
    );
    // Parsing: a truncated zones section is rejected structurally.
    let mut raw = encode_state_prefix(&states[0].header, &states[0].maps).expect("prefix");
    raw.extend_from_slice(&states[0].table.encode());
    raw.extend_from_slice(&states[0].path_set);
    raw.extend_from_slice(&states[0].zones[..states[0].zones.len() - 1]);
    let error =
        parse_ep1_city_state(states[0].instance, &raw).expect_err("truncated zones must not parse");
    assert!(
        matches!(error, Ep1CityError::Invalid { .. }),
        "unexpected parse error: {error}"
    );
    // A matching region whose state list is missing one state is rejected, not silently matched.
    let bindings = canonical_bindings();
    let bound: Vec<&CityBinding> = bindings.iter().collect();
    let error = match_confluence_city_states(
        &states[..4],
        &region_shape_templates().expect("templates").confluence,
        &canonical_placements(),
        &bound,
        &[canonical_great_work_uid()],
    )
    .expect_err("four states must fail the five-state Confluence match");
    assert!(
        error
            .detail()
            .contains("expected 5 EP1 bootstrap city states"),
        "unexpected match error: {error}"
    );
}

#[test]
fn confluence_bootstrap_matches_layout_and_rewrites_identity() {
    ensure_game_data();
    let states = confluence_city_states().expect("states");
    let templates = region_shape_templates().expect("shape templates");
    let placements = canonical_placements();
    let bindings = canonical_bindings();
    let bound: Vec<&CityBinding> = bindings.iter().collect();
    let great_work_uid = canonical_great_work_uid();
    let bootstrap = match_confluence_city_states(
        &states,
        &templates.confluence,
        &placements,
        &bound,
        &[great_work_uid],
    )
    .expect("canonical Confluence layout matches the EP1 bootstrap states");
    assert_eq!(bootstrap.cities.len(), 5);
    assert_eq!(bootstrap.uid_map.len(), 6);
    for (index, (coal, ore, oil, water)) in SYNTHETIC_CONFLUENCE_CITY_TIERS.iter().enumerate() {
        assert_eq!(bootstrap.cities[index].retail_uid, 1026 + index as u32);
        assert_eq!(
            bootstrap.uid_map.get(&(1026 + index as u32)),
            Some(&(SIMODER_CITY_UID_BASE + index as u32))
        );
        let ratings = bootstrap.cities[index].deposit_ratings;
        assert_eq!(
            (ratings.coal, ratings.ore, ratings.oil, ratings.water),
            (*coal, *ore, *oil, *water),
            "city {index} anchor deposit ratings"
        );
    }
    assert_eq!(bootstrap.uid_map.get(&1032), Some(&great_work_uid));

    let (terrain, coal, ore, oil, water) = canonical_declared_maps();
    let masks = DepositLayerMasks {
        coal: Some(&coal),
        ore: Some(&ore),
        oil: Some(&oil),
        water: Some(&water),
    };
    let declared =
        city_state_maps_with_terrain(SIDE, &masks, Some(&terrain)).expect("declared maps");
    let reserved_city_base = 0x6000_0100_u32;
    let site_uids: BTreeSet<u32> = bootstrap.uid_map.values().copied().collect();

    for (index, city) in bootstrap.cities.iter().enumerate() {
        let state = &states[city.state_index];
        let identity = Ep1CityIdentity {
            environment: SIMODER_ENVIRONMENT_BASE + index as u32,
            city_center_meters: [
                SYNTHETIC_CONFLUENCE_CITY_CENTERS[index].0,
                SYNTHETIC_CONFLUENCE_CITY_CENTERS[index].1,
            ],
            city_half_meters: 1024.0,
            site_uids: &bootstrap.uid_map,
            internal_uid_base: reserved_city_base,
        };
        let raw = rewrite_ep1_city_state(state, &identity, &declared, &masks)
            .unwrap_or_else(|error| panic!("city {index} rewrite: {error}"));
        let (header, maps, tail_offset) = decode_state_prefix(&raw).expect("rewritten prefix");
        assert_eq!(header.version, 17);
        assert_eq!(header.map_version, 3);
        assert_eq!(header.environment, identity.environment);
        assert_eq!(header.ticks, 0);
        assert_eq!(maps.len(), STATE_LAYER_ORDER.len());
        assert!(
            map(&maps, TERRAIN_STATE_LAYER_ID)
                .iter()
                .all(|&v| v == 3000)
        );
        assert!(
            map(&maps, WATER_DEPTH_STATE_LAYER_ID)
                .iter()
                .all(|&v| v == 1880)
        );
        assert!(map(&maps, DEPOSIT_ORDER[0]).iter().all(|&v| v == 1111));
        assert!(map(&maps, DEPOSIT_ORDER[1]).iter().all(|&v| v == 2222));
        assert!(map(&maps, DEPOSIT_ORDER[2]).iter().all(|&v| v == 3333));
        assert!(map(&maps, DEPOSIT_ORDER[3]).iter().all(|&v| v == 4444));
        assert!(
            map(&maps, STATIC_WATER_STATE_LAYER_ID)
                .iter()
                .all(|&v| v == 4444)
        );
        assert!(
            map(&maps, STATIC_OIL_STATE_LAYER_ID)
                .iter()
                .all(|&v| v == 3333)
        );
        for keep in [
            FOREST_STATE_LAYER_ID,
            SOIL_STATE_LAYER_ID,
            WIND_STATE_LAYER_ID,
            0xCC7A_0AE4_u32,
        ] {
            assert_eq!(
                map(&maps, keep),
                map(&state.maps, keep),
                "city {index} keeps 0x{keep:08X}"
            );
        }

        // Unit table: identity rebound, retail slots and connections preserved.
        let (table, table_len) = SparseUnitTable::parse_prefix(&raw[tail_offset..]).expect("units");
        assert_eq!(
            table.slots, state.table.slots,
            "city {index} slots preserved"
        );
        assert_eq!(table.table.units.len(), state.table.table.units.len());
        assert_eq!(header.next_uid, table.table.next_uid());
        let box_units: Vec<_> = table
            .table
            .units
            .iter()
            .filter(|unit| unit.id == CITY_BOX_ID)
            .collect();
        assert_eq!(box_units.len(), 5);
        for unit in &box_units {
            let uid = unit.site_uid().expect("CityBox site bin");
            assert_eq!(unit.uid, uid, "CityBox uid equals its allocated site uid");
            assert!(
                site_uids.contains(&uid),
                "CityBox uid is an allocated site uid"
            );
        }
        for unit in &table.table.units {
            if let Some(site) = unit.site_uid() {
                assert!(
                    site == 0 || site_uids.contains(&site),
                    "site bin 0x{site:08X} is allocated or the unused zero sentinel"
                );
            }
            if unit.id == 0x3232_4E80 || unit.id == 0x8C21_4A11 {
                assert_eq!(unit.site_uid(), Some(great_work_uid));
            }
        }
        // N-06 regression: no other bin of any rewritten unit may retain a matched retail site uid.
        for unit in &table.table.units {
            for (key, value) in &unit.bins {
                if *key == simoder_mods::schema4::SITE_UID_BIN_KEY {
                    continue;
                }
                assert!(
                    !(1026..=1032).contains(value),
                    "city {index} unit 0x{:08X} bin 0x{key:08X} retains retail-uid residue {value}",
                    unit.id
                );
            }
        }
        let mut expected_internal = reserved_city_base;
        for unit in &table.table.units {
            if unit.id == CITY_BOX_ID {
                continue;
            }
            assert_eq!(
                unit.uid, expected_internal,
                "city {index} internal uid order"
            );
            assert!(
                !site_uids.contains(&unit.uid),
                "internal uid never collides with a site uid"
            );
            expected_internal += 1;
        }
        let data_view = record(&table, DATA_VIEW_ID);
        assert_eq!(
            data_view.position[0],
            SYNTHETIC_CONFLUENCE_CITY_CENTERS[index].0
        );
        assert_eq!(
            data_view.position[1],
            SYNTHETIC_CONFLUENCE_CITY_CENTERS[index].1
        );
        let [mx, my] = simoder_mods::schema4::map_xy(data_view.position, 1024.0);
        assert_eq!((data_view.map_x, data_view.map_y), (mx, my));

        // EcoPathSet and zones bytes are preserved verbatim.
        let path_start = tail_offset + table_len;
        let (_, path_len) = decode_pathset_prefix(&raw[path_start..]).expect("path set");
        assert_eq!(
            &raw[path_start..path_start + path_len],
            state.path_set.as_slice()
        );
        assert_eq!(&raw[path_start + path_len..], state.zones.as_slice());
    }

    // Without a bound region slot, internal uids start at max(allocated site uid) + 1.
    let state = &states[bootstrap.cities[1].state_index];
    let identity = Ep1CityIdentity {
        environment: SIMODER_ENVIRONMENT_BASE + 1,
        city_center_meters: [
            SYNTHETIC_CONFLUENCE_CITY_CENTERS[1].0,
            SYNTHETIC_CONFLUENCE_CITY_CENTERS[1].1,
        ],
        city_half_meters: 1024.0,
        site_uids: &bootstrap.uid_map,
        internal_uid_base: great_work_uid + 1,
    };
    let raw =
        rewrite_ep1_city_state(state, &identity, &declared, &masks).expect("unreserved rewrite");
    let (_, _, tail_offset) = decode_state_prefix(&raw).expect("prefix");
    let (table, _) = SparseUnitTable::parse_prefix(&raw[tail_offset..]).expect("units");
    let first_internal = table
        .table
        .units
        .iter()
        .filter(|unit| unit.id != CITY_BOX_ID)
        .map(|unit| unit.uid)
        .min()
        .expect("internal units");
    assert_eq!(first_internal, great_work_uid + 1);
    assert_eq!(first_internal, site_uids.iter().copied().max().unwrap() + 1);
}

#[test]
fn confluence_match_fails_closed_and_reports_city_or_layout_reason() {
    ensure_game_data();
    let states = confluence_city_states().expect("states");
    let templates = region_shape_templates().expect("shape templates");
    let placements = canonical_placements();
    let bindings = canonical_bindings();
    let bound: Vec<&CityBinding> = bindings.iter().collect();
    let great_work_uid = canonical_great_work_uid();

    // A 100 m shift of one city breaks the relative CityBox layout: fail closed, no fallback.
    let mut shifted = placements.clone();
    shifted[2].x_meters += 100.0;
    let error = match_confluence_city_states(
        &states,
        &templates.confluence,
        &shifted,
        &bound,
        &[great_work_uid],
    )
    .expect_err("shifted layout must fail closed");
    assert!(
        error.detail().contains("CityBox offsets do not match"),
        "unexpected shifted-layout error: {error}"
    );
    assert!(
        error.detail().contains("city '"),
        "shifted-layout error should name the city: {error}"
    );

    // Translated layouts keep the relative offsets but move the anchors: fail closed.
    let translated: Vec<RegionCityPlacement> = placements
        .iter()
        .map(|placement| RegionCityPlacement {
            x_meters: placement.x_meters + 100.0,
            ..*placement
        })
        .collect();
    let error = match_confluence_city_states(
        &states,
        &templates.confluence,
        &translated,
        &bound,
        &[great_work_uid],
    )
    .expect_err("translated layout must fail closed");
    assert!(
        error
            .detail()
            .contains("translated layouts are not supported"),
        "unexpected translated-layout error: {error}"
    );
    assert!(error.detail().contains("city-1026"), "{error}");

    // Wrong city count, wrong extent and no Great Work are rejected by the matcher.
    let error = match_confluence_city_states(
        &states,
        &templates.confluence,
        &placements[..4],
        &bound[..4],
        &[great_work_uid],
    )
    .expect_err("four-city layout must fail");
    assert!(error.detail().contains("4 city placement(s)"), "{error}");
    let mut enlarged = placements.clone();
    enlarged[0].box_half_meters = [2048.0, 2048.0];
    let error = match_confluence_city_states(
        &states,
        &templates.confluence,
        &enlarged,
        &bound,
        &[great_work_uid],
    )
    .expect_err("non-2 km box must fail");
    assert!(error.detail().contains("2 km Confluence shape"), "{error}");
    let error =
        match_confluence_city_states(&states, &templates.confluence, &placements, &bound, &[])
            .expect_err("missing Great Work uid must fail");
    assert!(
        error.detail().contains("exactly one Great Work site uid"),
        "{error}"
    );

    // Missing anchor rating fails closed with the city/bin named.
    let mut anchors = templates.confluence.clone();
    let anchor = anchors
        .table
        .units
        .iter_mut()
        .find(|unit| unit.id == SHARED_PLOT_ANCHOR_ID && unit.uid == 1026)
        .expect("anchor 1026");
    anchor.bins.retain(|(key, _)| *key != HAS_COAL_BIN_ID);
    let error =
        match_confluence_city_states(&states, &anchors, &placements, &bound, &[great_work_uid])
            .expect_err("missing anchor rating must fail");
    assert!(
        error.detail().contains("city-1026") && error.detail().contains("coal deposit rating"),
        "unexpected missing-rating error: {error}"
    );

    // Zone deposit tiers must agree with the anchor ratings.
    let mut mismatched = states.to_vec();
    let first = mismatched
        .iter_mut()
        .find(|state| state.instance == CONFLUENCE_CITY_STATE_INSTANCES[0])
        .expect("city-1026 state");
    first.deposit_tiers.coal = 3;
    let error = match_confluence_city_states(
        &mismatched,
        &templates.confluence,
        &placements,
        &bound,
        &[great_work_uid],
    )
    .expect_err("zone/anchor tier mismatch must fail");
    assert!(
        error.detail().contains("zone deposit tiers") && error.detail().contains("city-1026"),
        "unexpected tier-mismatch error: {error}"
    );

    // An allocated Great Work uid that collides with an allocated city uid is rejected.
    let error = match_confluence_city_states(
        &states,
        &templates.confluence,
        &placements,
        &bound,
        &[SIMODER_CITY_UID_BASE],
    )
    .expect_err("colliding Great Work uid must fail");
    assert!(
        error
            .detail()
            .contains("collides with an allocated city uid"),
        "unexpected collision error: {error}"
    );
}

#[test]
fn reordered_declared_cities_map_by_geometry_and_anchor_uid() {
    ensure_game_data();
    let states = confluence_city_states().expect("states");
    let templates = region_shape_templates().expect("shape templates");
    // Declared city order differs from retail order; binding uids are allocated in declared order.
    let order = [4_usize, 2, 0, 3, 1];
    let placements: Vec<RegionCityPlacement> = order
        .iter()
        .enumerate()
        .map(|(declared, &retail_index)| RegionCityPlacement {
            uid: SIMODER_CITY_UID_BASE + declared as u32,
            x_meters: SYNTHETIC_CONFLUENCE_CITY_CENTERS[retail_index].0,
            y_meters: SYNTHETIC_CONFLUENCE_CITY_CENTERS[retail_index].1,
            anchor_z: -870.0,
            box_half_meters: [1024.0, 1024.0],
            deposit_ratings: None,
        })
        .collect();
    let bindings: Vec<CityBinding> = order
        .iter()
        .enumerate()
        .map(|(declared, &retail_index)| CityBinding {
            city: format!("city-{}", 1026 + retail_index),
            environment: SIMODER_ENVIRONMENT_BASE + declared as u32,
            city_uid: SIMODER_CITY_UID_BASE + declared as u32,
        })
        .collect();
    let bound: Vec<&CityBinding> = bindings.iter().collect();
    let great_work_uid = canonical_great_work_uid();
    let bootstrap = match_confluence_city_states(
        &states,
        &templates.confluence,
        &placements,
        &bound,
        &[great_work_uid],
    )
    .expect("reordered declared cities still match by geometry and anchor uid");
    for (declared, &retail_index) in order.iter().enumerate() {
        let retail_uid = 1026 + retail_index as u32;
        assert_eq!(bootstrap.cities[declared].retail_uid, retail_uid);
        assert_eq!(
            bootstrap.cities[declared].state_index,
            states
                .iter()
                .position(|state| state.instance == CONFLUENCE_CITY_STATE_INSTANCES[retail_index])
                .expect("state instance")
        );
        assert_eq!(
            bootstrap.uid_map.get(&retail_uid),
            Some(&(SIMODER_CITY_UID_BASE + declared as u32)),
            "retail uid {retail_uid} maps to the declared allocation"
        );
        let (coal, ore, oil, water) = SYNTHETIC_CONFLUENCE_CITY_TIERS[retail_index];
        let ratings = bootstrap.cities[declared].deposit_ratings;
        assert_eq!(
            (ratings.coal, ratings.ore, ratings.oil, ratings.water),
            (coal, ore, oil, water)
        );
        // Rewriting a reordered city binds the allocated environment and site uid of its declared slot.
        let state = &states[bootstrap.cities[declared].state_index];
        let terrain = vec![3000_u16; CELLS];
        let masks = DepositLayerMasks::empty();
        let declared_maps =
            city_state_maps_with_terrain(SIDE, &masks, Some(&terrain)).expect("maps");
        let identity = Ep1CityIdentity {
            environment: SIMODER_ENVIRONMENT_BASE + declared as u32,
            city_center_meters: [placements[declared].x_meters, placements[declared].y_meters],
            city_half_meters: 1024.0,
            site_uids: &bootstrap.uid_map,
            internal_uid_base: canonical_great_work_uid() + 1,
        };
        let raw =
            rewrite_ep1_city_state(state, &identity, &declared_maps, &masks).expect("rewrite");
        let (_, _, tail_offset) = decode_state_prefix(&raw).expect("prefix");
        let (table, _) = SparseUnitTable::parse_prefix(&raw[tail_offset..]).expect("units");
        let own_box = table
            .table
            .units
            .iter()
            .find(|unit| {
                unit.id == CITY_BOX_ID
                    && unit.position[0].abs() < 1e-3
                    && unit.position[1].abs() < 1e-3
            })
            .expect("own CityBox");
        assert_eq!(
            own_box.uid, bound[declared].city_uid,
            "own CityBox takes the declared allocation uid"
        );
    }
}

#[test]
fn rewrite_rejects_unmapped_retail_site_uid() {
    ensure_game_data();
    let states = confluence_city_states().expect("states");
    let templates = region_shape_templates().expect("templates");
    let placements = canonical_placements();
    let bindings = canonical_bindings();
    let bound: Vec<&CityBinding> = bindings.iter().collect();
    let great_work_uid = canonical_great_work_uid();
    let bootstrap = match_confluence_city_states(
        &states,
        &templates.confluence,
        &placements,
        &bound,
        &[great_work_uid],
    )
    .expect("match");
    let mut state = states[bootstrap.cities[0].state_index].clone();
    let box_unit = state
        .table
        .table
        .units
        .iter_mut()
        .find(|unit| unit.id == CITY_BOX_ID)
        .expect("CityBox");
    for (key, value) in &mut box_unit.bins {
        if *key == simoder_mods::schema4::SITE_UID_BIN_KEY {
            *value = 9999;
        }
    }
    let terrain = vec![3000_u16; CELLS];
    let masks = DepositLayerMasks::empty();
    let declared = city_state_maps_with_terrain(SIDE, &masks, Some(&terrain)).expect("declared");
    let identity = Ep1CityIdentity {
        environment: SIMODER_ENVIRONMENT_BASE,
        city_center_meters: [
            SYNTHETIC_CONFLUENCE_CITY_CENTERS[0].0,
            SYNTHETIC_CONFLUENCE_CITY_CENTERS[0].1,
        ],
        city_half_meters: 1024.0,
        site_uids: &bootstrap.uid_map,
        internal_uid_base: 0x6000_0100,
    };
    match rewrite_ep1_city_state(&state, &identity, &declared, &masks) {
        Err(Ep1CityError::UnknownSiteUid { uid: 9999, .. }) => {}
        other => panic!("expected UnknownSiteUid(9999), got {other:?}"),
    }
}
