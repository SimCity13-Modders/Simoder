//! Thematic trade routing table tests: trade wire.

use super::*;

#[test]
fn row_validation_and_wire_format_reject_inconsistent_tables() {
    // Empty table = 12 zero bytes; round-trips.
    assert_eq!(encode_trade_routes(&TradeTable::default()), vec![0_u8; 12]);
    assert_eq!(
        decode_trade_routes(&[0_u8; 12]).expect("empty table"),
        TradeTable::default()
    );

    // Build a valid small table (Fixture A2: 3 pairs, GW links) and derive its site/GW maps.
    let dir = fixture_a_mod("[trade]\nmode = \"auto\"\npairScope = \"connected\"\n");
    let region = only_region(dir.path());
    let connectivity = &region.roads.as_ref().expect("roads").connectivity;
    let names = ["a1", "a2", "b1", "b2", "c1", "c2"];
    let uids = city_uids(&names);
    let cities: Vec<(String, u32)> = names
        .iter()
        .map(|name| ((*name).to_string(), uids[*name]))
        .collect();
    let great_works = &region.map.as_ref().expect("map").great_works;
    let spec = region.trade_routes.as_ref().expect("spec");
    let great_work_uids =
        great_work_site_uids(REGION_VIEW_BOX_UID_BASE, 6, 2).expect("default Great Work site uids");
    let table = build_trade_table(
        spec,
        &cities,
        great_works,
        &great_work_uids,
        Some(connectivity),
    )
    .expect("table");
    let city_set: BTreeSet<u32> = uids.values().copied().collect();
    let gw1 = great_work_uids[0];
    let gw2 = great_work_uids[1];
    let mut gw_map: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    gw_map.insert(gw1, [uids["b1"], uids["b2"]].into_iter().collect());
    gw_map.insert(gw2, [uids["c1"], uids["c2"]].into_iter().collect());
    validate_trade_rows(&table, &city_set, &gw_map).expect("baseline valid");

    let invalid = |mutated: TradeTable| -> String {
        validate_trade_rows(&mutated, &city_set, &gw_map)
            .expect_err("mutated table must be rejected")
            .to_string()
    };
    // Second row sourceSite != last field.
    let mut bad = table.clone();
    bad.second[0][0] = 0x00DE_AD00;
    assert!(invalid(bad).contains("!= last field"));

    // Second row outUID does not resolve to a first row.
    let mut bad = table.clone();
    bad.second[1][2] = 0x0BAD_0BAD;
    assert!(invalid(bad).contains("does not resolve to a first-segment row"));

    // Second row (sourceSite, inTradeID) does not resolve to a first-segment target: repoint
    // b1's E row at a1 (a1 has no EEEEEEE2 first-segment row).
    let mut bad = table.clone();
    let e_row = bad
        .second
        .iter()
        .position(|row| row[0] == uids["b1"] && row[1] == TRADE_REGION_GROUP_ID)
        .expect("E second row");
    bad.second[e_row][0] = uids["a1"];
    bad.second[e_row][4] = uids["a1"];
    assert!(invalid(bad).contains("does not resolve to a first-segment target"));

    // Second row outTradeID differs from the first row trade id.
    let mut bad = table.clone();
    let b_row = bad
        .second
        .iter()
        .position(|row| row[0] == uids["a1"] && row[1] == TRADE_PAIR_IDS[0])
        .expect("B second row");
    bad.second[b_row][3] = TRADE_PAIR_IDS[1];
    assert!(invalid(bad).contains("not 0x"));

    // Self-special row must resolve to the CCCC self row.
    let mut bad = table.clone();
    let self_row = bad
        .second
        .iter()
        .position(|row| row[1] == 2)
        .expect("self row");
    // Point a1's self-special row at a2's CCCC self row: it resolves, but to the wrong source.
    bad.second[self_row][2] = uids["a2"];
    assert!(invalid(bad).contains("self row"));

    // First row lookupUID != outUID.
    let mut bad = table.clone();
    bad.first[0][0] += 1;
    assert!(invalid(bad).contains("lookupUID"));

    // First row tradeID outside the closed set.
    let mut bad = table.clone();
    bad.first[0][2] = 0x1234_5678;
    assert!(!is_known_trade_id(0x1234_5678));
    assert!(invalid(bad).contains("not a known route trade id"));

    // First row targetSite unknown.
    let mut bad = table.clone();
    bad.first[0][3] = 0x00DE_AD01;
    assert!(invalid(bad).contains("not a valid city site"));

    // Duplicate first-row outUID.
    let mut bad = table.clone();
    bad.first[1][0] = bad.first[0][0];
    bad.first[1][1] = bad.first[0][1];
    assert!(invalid(bad).contains("used by more than one first row"));

    // Orphan first row (no second row references its outUID/trade id): drop the E second rows.
    let mut bad = table.clone();
    bad.second.retain(|row| row[1] != TRADE_REGION_GROUP_ID);
    let error = invalid(bad);
    assert!(
        error.contains("not referenced by any second-segment row"),
        "{error}"
    );

    // D row for a city not road-connected to the slot: GW1 -> a1 (a1 is on cluster A).
    let mut bad = table.clone();
    let d_first = bad
        .first
        .iter()
        .position(|row| row[2] == TRADE_GREAT_WORK_ID && row[1] == gw1)
        .expect("GW1 first row");
    bad.first[d_first][3] = uids["a1"];
    let error = invalid(bad);
    assert!(error.contains("not road-connected to city site"), "{error}");
    // A D row for an unknown Great Work slot uid is rejected too.
    let mut bad = table.clone();
    let d_first = bad
        .first
        .iter()
        .position(|row| row[2] == TRADE_GREAT_WORK_ID)
        .expect("D first row");
    bad.first[d_first][0] = 0x00AA_AA01;
    bad.first[d_first][1] = 0x00AA_AA01;
    assert!(invalid(bad).contains("not a Great Work slot"));

    // Wire format: version 0, exact length, bounded rows.
    let bytes = table.encode();
    let mut wrong_version = bytes.clone();
    wrong_version[3] = 1;
    assert!(
        decode_trade_routes(&wrong_version)
            .unwrap_err()
            .to_string()
            .contains("version")
    );
    assert!(decode_trade_routes(&bytes[..bytes.len() - 1]).is_err());
    let mut trailing = bytes.clone();
    trailing.push(0);
    assert!(
        decode_trade_routes(&trailing)
            .unwrap_err()
            .to_string()
            .contains("payload length")
    );
    assert!(decode_trade_routes(&[]).is_err());
    let mut huge = vec![0_u8; 12];
    huge[4..8].copy_from_slice(&u32::MAX.to_be_bytes());
    assert!(
        decode_trade_routes(&huge)
            .unwrap_err()
            .to_string()
            .contains("row count")
    );
    let mut huge_second = vec![0_u8; 12];
    huge_second[8..12].copy_from_slice(&u32::MAX.to_be_bytes());
    assert!(
        decode_trade_routes(&huge_second)
            .unwrap_err()
            .to_string()
            .contains("second-segment")
    );
}
