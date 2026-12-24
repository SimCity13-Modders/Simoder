//! Thematic trade routing table tests: trade fixtures.

use super::*;
use common::symbols::property_id;

#[test]
fn fixture_a1_all_pairs_routes_match_caspiar_shape_and_decode_from_package() {
    let routes_key = property_id("prop.binding.routes");
    let dir = fixture_a_mod("[trade]\nmode = \"auto\"\npairScope = \"all\"\n");
    let region = only_region(dir.path());
    let spec = region.trade_routes.as_ref().expect("trade spec");
    assert_eq!(spec.mode, TradeMode::Auto);
    assert_eq!(spec.pair_scope, PairScope::All);
    let (routes_tgi, bytes, table, plan) = routed_plan(&dir);
    let retail = RetailTemplate::for_region(REGION);
    assert_eq!(routes_tgi, retail.routes());

    // The `prop.binding.routes` property still points at the same routes TGI.
    let binding_bytes = plan
        .entries
        .iter()
        .find(|entry| entry.role() == "region.template-binding")
        .expect("binding entry")
        .data
        .clone();
    let binding = simoder_formats::PropertyFile::parse(&binding_bytes).expect("binding parse");
    let Some(simoder_formats::Kind::Scalar(simoder_formats::Value::Key(key))) =
        binding.get(routes_key).map(|property| &property.kind)
    else {
        panic!("prop.binding.routes binding key");
    };
    assert_eq!(
        Tgi {
            type_id: key.type_id,
            group: key.group,
            instance: key.instance,
        },
        routes_tgi,
        "prop.binding.routes must resolve to the region.routes TGI"
    );

    // Decode the routes entry from the built DBPF package bytes too: same table, big-endian.
    let built_package = plan.package_bytes().expect("package bytes");
    let package = MemoryPackage::parse(&built_package).expect("package parse");
    let package_entry = package
        .entries()
        .iter()
        .find(|entry| {
            entry.id.type_id == routes_tgi.type_id
                && entry.id.group == routes_tgi.group
                && entry.id.instance == routes_tgi.instance
        })
        .expect("routes entry in package");
    let package_bytes = package.read_raw(package_entry).expect("routes payload");
    assert_eq!(package_bytes, bytes.as_slice());
    assert_eq!(
        decode_trade_routes(package_bytes).expect("package routes decode"),
        table
    );

    // Caspiar-shaped counts: 50 first rows / 56 second rows; length 12 + 50*16 + 56*20 = 1932.
    assert_eq!(table.first.len(), 50);
    assert_eq!(table.second.len(), 56);
    assert_eq!(bytes.len(), 12 + 50 * 16 + 56 * 20);
    assert_eq!(&bytes[..8], &[0, 0, 0, 0, 0, 0, 0, 50]);

    let names = ["a1", "a2", "b1", "b2", "c1", "c2"];
    let uids = city_uids(&names);
    let uid = |name: &str| uids[name];
    let gw1 = great_work_site_uid(REGION_VIEW_BOX_UID_BASE, 6, 0).expect("default GW1 uid");
    let gw2 = great_work_site_uid(REGION_VIEW_BOX_UID_BASE, 6, 1).expect("default GW2 uid");
    let start = REGION_VIEW_BOX_UID_BASE + 6 + 2; // first city uid + cities + GWs = Caspiar 1034

    // First rows: self (city order).
    for (index, name) in names.iter().enumerate() {
        assert_eq!(
            table.first[index],
            [uid(name), uid(name), TRADE_SELF_ID, uid(name)],
            "self row {name}"
        );
    }
    // D rows: GW order, road-connected cities ascending (b1,b2 -> GW1; c1,c2 -> GW2).
    assert_eq!(
        &table.first[6..10],
        &[
            [gw1, gw1, TRADE_GREAT_WORK_ID, uid("b1")],
            [gw1, gw1, TRADE_GREAT_WORK_ID, uid("b2")],
            [gw2, gw2, TRADE_GREAT_WORK_ID, uid("c1")],
            [gw2, gw2, TRADE_GREAT_WORK_ID, uid("c2")],
        ]
    );
    // A rows: one per city, row uids allocated sequentially from `start`.
    for (index, name) in names.iter().enumerate() {
        let row = start + index as u32;
        assert_eq!(
            table.first[10 + index],
            [row, row, TRADE_REGION_LINK_ID, uid(name)],
            "A row {name}"
        );
    }
    // B rows: rounds ascending; within a round pairs in city-index order; 2 rows per pair.
    let mut expected_b: Vec<[u32; 4]> = Vec::new();
    let mut expected_b_pairs: Vec<(u32, usize, usize, u32, u32)> = Vec::new();
    let mut row = start + 6;
    for round in 1..=8_u32 {
        let trade_id = trade_pair_id(round).unwrap();
        for first in 0..6_usize {
            for second in first + 1..6_usize {
                if trade_pair_round(first, second) != round {
                    continue;
                }
                expected_b.push([row, row, trade_id, uid(names[first])]);
                expected_b_pairs.push((trade_id, first, second, row, row + 1));
                expected_b.push([row + 1, row + 1, trade_id, uid(names[second])]);
                row += 2;
            }
        }
    }
    assert_eq!(expected_b.len(), 30);
    assert_eq!(&table.first[16..46], expected_b.as_slice());
    // Caspiar grouping: B1 = the three within-cluster pairs; B2..B7 = the cross pairs.
    let b1_pairs: Vec<(usize, usize)> = expected_b_pairs
        .iter()
        .filter(|(trade, ..)| *trade == TRADE_PAIR_IDS[0])
        .map(|(_, first, second, ..)| (*first, *second))
        .collect();
    assert_eq!(b1_pairs, vec![(0, 1), (2, 3), (4, 5)]);
    let mut b2_pairs: Vec<(usize, usize)> = expected_b_pairs
        .iter()
        .filter(|(trade, ..)| *trade == TRADE_PAIR_IDS[1])
        .map(|(_, first, second, ..)| (*first, *second))
        .collect();
    b2_pairs.sort_unstable();
    assert_eq!(b2_pairs, vec![(0, 2), (1, 3)]);
    let pair_trade: BTreeMap<(u32, u32), u32> = expected_b_pairs
        .iter()
        .flat_map(|(trade, first, second, row_first, row_second)| {
            [
                ((uid(names[*first]), uid(names[*second])), *trade),
                ((uid(names[*second]), uid(names[*first])), *trade),
            ]
            .into_iter()
            .chain(std::iter::once(((*row_first, *row_second), *trade)))
        })
        .collect();
    let _ = pair_trade;
    // E rows: over the cities connected to at least one GW (b1,b2,c1,c2).
    let e_start = start + 6 + 30;
    for (offset, name) in ["b1", "b2", "c1", "c2"].iter().enumerate() {
        let row = e_start + offset as u32;
        assert_eq!(
            table.first[46 + offset],
            [row, row, TRADE_REGION_GROUP_ID, uid(name)],
            "E row {name}"
        );
    }

    // Second rows: city order, trade id ascending. Check the per-city trade-id sequence.
    let expected_trade_sequence = |city: &str| -> Vec<u32> {
        let mut ids = vec![2, TRADE_REGION_LINK_ID];
        let mut b_ids: Vec<u32> = expected_b_pairs
            .iter()
            .filter(|(_, first, second, ..)| names[*first] == city || names[*second] == city)
            .map(|(trade, ..)| *trade)
            .collect();
        b_ids.sort_unstable();
        ids.extend(b_ids);
        ids.push(TRADE_SELF_ID);
        if matches!(city, "b1" | "b2" | "c1" | "c2") {
            ids.push(TRADE_GREAT_WORK_ID);
            ids.push(TRADE_REGION_GROUP_ID);
        }
        ids
    };
    let mut cursor = 0_usize;
    for name in names {
        let expected = expected_trade_sequence(name);
        assert_eq!(
            table.second[cursor..cursor + expected.len()]
                .iter()
                .map(|row| row[1])
                .collect::<Vec<_>>(),
            expected,
            "second-row trade-id sequence for {name}"
        );
        for row in &table.second[cursor..cursor + expected.len()] {
            assert_eq!(row[0], uid(name), "sourceSite");
            assert_eq!(row[4], uid(name), "last field equals sourceSite");
        }
        cursor += expected.len();
    }
    assert_eq!(cursor, 56);

    // Spot-check the row links: A, B partner, self-special, D and E rows.
    let second_for = |source: u32, in_trade: u32| -> [u32; 5] {
        *table
            .second
            .iter()
            .find(|row| row[0] == source && row[1] == in_trade)
            .unwrap_or_else(|| panic!("second row for {source}/0x{in_trade:08X}"))
    };
    // a1 self-special resolves to the CCCC self row.
    assert_eq!(
        second_for(uid("a1"), 2),
        [uid("a1"), 2, uid("a1"), TRADE_SELF_ID, uid("a1")]
    );
    // a1 A-row points at its own A row uid (start+0); b1 at start+2.
    assert_eq!(second_for(uid("a1"), TRADE_REGION_LINK_ID)[2], start);
    assert_eq!(second_for(uid("b1"), TRADE_REGION_LINK_ID)[2], start + 2);
    // a1-B1 points at a2's B1 row (start+7); b1-B1 points at b2's B1 row (start+9).
    assert_eq!(second_for(uid("a1"), TRADE_PAIR_IDS[0])[2], start + 7);
    assert_eq!(second_for(uid("a2"), TRADE_PAIR_IDS[0])[2], start + 6);
    assert_eq!(second_for(uid("b1"), TRADE_PAIR_IDS[0])[2], start + 9);
    assert_eq!(second_for(uid("c2"), TRADE_PAIR_IDS[0])[2], start + 10);
    // Cross-cluster B2: a1 <-> b1 (a1's B2 row is start+12, b1's is start+13).
    assert_eq!(second_for(uid("a1"), TRADE_PAIR_IDS[1])[2], start + 13);
    assert_eq!(second_for(uid("b1"), TRADE_PAIR_IDS[1])[2], start + 12);
    // D rows reference the GW slot uid; E rows reference the city's E row uid.
    assert_eq!(
        second_for(uid("b1"), TRADE_GREAT_WORK_ID),
        [
            uid("b1"),
            TRADE_GREAT_WORK_ID,
            gw1,
            TRADE_GREAT_WORK_ID,
            uid("b1")
        ]
    );
    assert_eq!(
        second_for(uid("b1"), TRADE_REGION_GROUP_ID),
        [
            uid("b1"),
            TRADE_REGION_GROUP_ID,
            e_start,
            TRADE_REGION_GROUP_ID,
            uid("b1")
        ]
    );
    assert_eq!(second_for(uid("c2"), TRADE_REGION_GROUP_ID)[2], e_start + 3);

    // Row uids: allocated A/B/E rows are the consecutive range [start, start+40).
    let mut allocated: Vec<u32> = table
        .first
        .iter()
        .map(|row| row[1])
        .filter(|row_uid| {
            !uids.values().any(|city_uid| city_uid == row_uid) && *row_uid != gw1 && *row_uid != gw2
        })
        .collect();
    allocated.sort_unstable();
    assert_eq!(allocated, (start..start + 40).collect::<Vec<_>>());

    // The table validates against the resolved sites and connectivity.
    let city_set: BTreeSet<u32> = uids.values().copied().collect();
    let mut gw_map: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    gw_map.insert(gw1, [uid("b1"), uid("b2")].into_iter().collect());
    gw_map.insert(gw2, [uid("c1"), uid("c2")].into_iter().collect());
    validate_trade_rows(&table, &city_set, &gw_map).expect("generated A1 table validates");
}

#[test]
fn fixture_a2_connected_pairs_match_explicit_authoring_and_differ_from_a1_only_in_b_rows() {
    let auto_dir = fixture_a_mod("[trade]\nmode = \"auto\"\npairScope = \"connected\"\n");
    let (_, auto_bytes, auto_table, _) = routed_plan(&auto_dir);
    assert_eq!(auto_table.first.len(), 26);
    assert_eq!(auto_table.second.len(), 32);
    assert_eq!(auto_bytes.len(), 12 + 26 * 16 + 32 * 20);

    // Explicit equivalent: default self/region sites (all cities); B1 = the three within-cluster
    // pairs; GW1 -> b1,b2; GW2 -> c1,c2; E over b1,b2,c1,c2.
    let explicit = "[[trade.pairGroups]]
tradeId = 0xB1111112
pairs = [[\"a1\", \"a2\"], [\"b1\", \"b2\"], [\"c1\", \"c2\"]]

[[trade.greatWorkLinks]]
work = \"gw1\"
cities = [\"b1\", \"b2\"]

[[trade.greatWorkLinks]]
work = \"gw2\"
cities = [\"c1\", \"c2\"]

[[trade.regionGroups]]
cities = [\"b1\", \"b2\", \"c1\", \"c2\"]
";
    let explicit_routes = format!("{FIXTURE_A_ROADS}\n[trade]\nmode = \"explicit\"\n\n{explicit}");
    let explicit_dir = write_mod(
        &region_32km(REGION, &FIXTURE_A_CITIES, FIXTURE_A_GREAT_WORKS),
        &FIXTURE_A_CITIES,
        Some(&explicit_routes),
    );
    let (_, _, explicit_table, _) = routed_plan(&explicit_dir);
    assert_eq!(
        explicit_table, auto_table,
        "explicit authoring and auto pairScope=connected produce identical rows"
    );

    // A2 keeps the A1 self, D and A rows; B rows only B1 (the 3 cluster pairs); E unchanged.
    let a1_dir = fixture_a_mod("[trade]\nmode = \"auto\"\npairScope = \"all\"\n");
    let (_, _, a1_table, _) = routed_plan(&a1_dir);
    assert_eq!(
        &auto_table.first[..10],
        &a1_table.first[..10],
        "self + D rows match A1"
    );
    assert_eq!(
        &auto_table.first[10..16],
        &a1_table.first[10..16],
        "A rows match A1"
    );
    let b_rows: Vec<&[u32; 4]> = auto_table.first[16..22].iter().collect();
    assert_eq!(b_rows.len(), 6, "3 pairs x 2 first rows");
    assert!(
        b_rows.iter().all(|row| row[2] == TRADE_PAIR_IDS[0]),
        "only B1"
    );
    let counter = [
        ("a1", 0),
        ("a2", 1),
        ("b1", 2),
        ("b2", 3),
        ("c1", 4),
        ("c2", 5),
    ];
    let uids = city_uids(&counter.map(|(name, _)| name));
    let expected_pairs = [(0, 1), (2, 3), (4, 5)];
    let start = REGION_VIEW_BOX_UID_BASE + 6 + 2;
    for (pair_index, (first, second)) in expected_pairs.iter().enumerate() {
        let row = start + 6 + (pair_index as u32) * 2;
        assert_eq!(
            auto_table.first[16 + pair_index * 2],
            [row, row, TRADE_PAIR_IDS[0], uids[counter[*first].0]]
        );
        assert_eq!(
            auto_table.first[17 + pair_index * 2],
            [
                row + 1,
                row + 1,
                TRADE_PAIR_IDS[0],
                uids[counter[*second].0]
            ]
        );
    }
    // E rows start after the reduced B block (row uids start+12..start+16).
    assert_eq!(
        auto_table.first[22..26]
            .iter()
            .map(|row| (row[2], row[3]))
            .collect::<Vec<_>>(),
        vec![
            (TRADE_REGION_GROUP_ID, uids["b1"]),
            (TRADE_REGION_GROUP_ID, uids["b2"]),
            (TRADE_REGION_GROUP_ID, uids["c1"]),
            (TRADE_REGION_GROUP_ID, uids["c2"]),
        ]
    );
    assert_eq!(
        auto_table.first[22..26]
            .iter()
            .map(|row| row[1])
            .collect::<Vec<_>>(),
        vec![start + 12, start + 13, start + 14, start + 15]
    );

    // Validate against connectivity.
    let region = only_region(auto_dir.path());
    let connectivity = &region.roads.as_ref().expect("roads").connectivity;
    let cities: Vec<(String, u32)> = counter
        .iter()
        .map(|(name, _)| ((*name).to_string(), uids[*name]))
        .collect();
    let great_works = &region.map.as_ref().expect("map").great_works;
    let great_work_uids =
        great_work_site_uids(REGION_VIEW_BOX_UID_BASE, 6, 2).expect("default Great Work site uids");
    let rebuilt = build_trade_table(
        region.trade_routes.as_ref().expect("spec"),
        &cities,
        great_works,
        &great_work_uids,
        Some(connectivity),
    )
    .expect("rebuild table");
    assert_eq!(rebuilt, auto_table);
}

#[test]
fn fixture_b_routes_give_every_city_all_three_great_works_and_b2_drops_t2() {
    // Fixture B, all connected: 6 self + 18 D + 6 A + 30 B + 6 E = 66 first rows;
    // 12 self + 6 A + 30 B + 18 D + 6 E = 72 second rows.
    let dir = fixture_b_mod(None, "[trade]\nmode = \"auto\"\n");
    let region = only_region(dir.path());
    let connectivity = &region.roads.as_ref().expect("roads").connectivity;
    assert_eq!(connectivity.component_count(), 1);
    let (_, bytes, table, _) = routed_plan(&dir);
    assert_eq!(table.first.len(), 66);
    assert_eq!(table.second.len(), 72);
    assert_eq!(bytes.len(), 12 + 66 * 16 + 72 * 20);
    let names = ["b1", "b2", "b3", "t1", "t2", "t3"];
    let uids = city_uids(&names);
    let gw = [
        great_work_site_uid(REGION_VIEW_BOX_UID_BASE, 6, 0).expect("default GW1 uid"),
        great_work_site_uid(REGION_VIEW_BOX_UID_BASE, 6, 1).expect("default GW2 uid"),
        great_work_site_uid(REGION_VIEW_BOX_UID_BASE, 6, 2).expect("default GW3 uid"),
    ];
    // D first rows: 3 GWs x 6 cities = 18, GW order then city order.
    for (work_index, work_uid) in gw.iter().enumerate() {
        for (city_index, name) in names.iter().enumerate() {
            assert_eq!(
                table.first[6 + work_index * 6 + city_index],
                [*work_uid, *work_uid, TRADE_GREAT_WORK_ID, uids[*name]],
                "D row GW{work_index} -> {name}"
            );
        }
    }
    // All 15 unordered pairs are present as B rows, each city's second-row D set covers 3 GWs.
    for name in names {
        let d_rows: Vec<[u32; 5]> = table
            .second
            .iter()
            .copied()
            .filter(|row| row[0] == uids[name] && row[1] == TRADE_GREAT_WORK_ID)
            .collect();
        assert_eq!(d_rows.len(), 3, "{name} has 3 D second rows");
        let out_uids: BTreeSet<u32> = d_rows.iter().map(|row| row[2]).collect();
        assert_eq!(out_uids, gw.iter().copied().collect::<BTreeSet<_>>());
    }
    let b_trades: BTreeSet<u32> = table
        .first
        .iter()
        .filter(|row| {
            row[2] != TRADE_SELF_ID
                && row[2] != TRADE_REGION_LINK_ID
                && row[2] != TRADE_GREAT_WORK_ID
                && row[2] != TRADE_REGION_GROUP_ID
        })
        .map(|row| row[2])
        .collect();
    assert_eq!(
        b_trades,
        TRADE_PAIR_IDS[..7].iter().copied().collect::<BTreeSet<_>>()
    );

    // B2: T2's top spine detached -> T2 has no B, D or E rows; 10 pairs remain.
    let dir = fixture_b_mod(Some((4096.0, 12288.0)), "[trade]\nmode = \"auto\"\n");
    let (_, _, b2_table, _) = routed_plan(&dir);
    assert_eq!(b2_table.first.len(), 52);
    assert_eq!(b2_table.second.len(), 58);
    let t2 = uids["t2"];
    let t2_rows: Vec<[u32; 5]> = b2_table
        .second
        .iter()
        .copied()
        .filter(|row| row[0] == t2)
        .collect();
    // Only T2's own self/region-link rows remain (no B, D or E rows).
    assert_eq!(t2_rows.len(), 3);
    assert!(t2_rows.iter().all(|row| matches!(
        row[1],
        x if x == 2 || x == TRADE_SELF_ID || x == TRADE_REGION_LINK_ID
    )));
    for name in ["b1", "b2", "b3", "t1", "t3"] {
        let d_rows = b2_table
            .second
            .iter()
            .filter(|row| row[0] == uids[name] && row[1] == TRADE_GREAT_WORK_ID)
            .count();
        assert_eq!(d_rows, 3, "{name} still reaches all 3 GWs");
    }
    let d_first = b2_table
        .first
        .iter()
        .filter(|row| row[2] == TRADE_GREAT_WORK_ID)
        .count();
    assert_eq!(d_first, 15, "3 GWs x 5 connected cities");
    let e_first = b2_table
        .first
        .iter()
        .filter(|row| row[2] == TRADE_REGION_GROUP_ID)
        .count();
    assert_eq!(e_first, 5, "E excludes detached T2");
    assert!(
        b2_table
            .first
            .iter()
            .filter(|row| row[2] == TRADE_REGION_GROUP_ID)
            .all(|row| row[3] != t2)
    );
}
