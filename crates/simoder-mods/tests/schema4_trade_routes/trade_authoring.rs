//! Thematic trade routing table tests: trade authoring.

use super::*;

#[test]
fn trade_authoring_validation_rejects_bad_specs_and_keeps_mode_none_empty() {
    // Unknown mode.
    let (rule, location, message) = trade_rejection("[trade]\nmode = \"bogus\"\n", true);
    assert_eq!(rule, RuleId::InvalidTradeRoutes);
    assert!(location.ends_with("trade.mode"), "{location}");
    assert!(message.contains("unknown trade mode 'bogus'"), "{message}");

    // Auto-only knob with explicit mode.
    let (rule, location, message) =
        trade_rejection("[trade]\nmode = \"explicit\"\npairScope = \"all\"\n", true);
    assert_eq!(rule, RuleId::InvalidTradeRoutes);
    assert!(location.ends_with("trade.pairScope"), "{location}");
    assert!(
        message.contains("only valid with mode = \"auto\""),
        "{message}"
    );

    // Explicit-only field with auto mode.
    let (rule, location, message) =
        trade_rejection("[trade]\nmode = \"auto\"\nselfSites = [\"a1\"]\n", true);
    assert_eq!(rule, RuleId::InvalidTradeRoutes);
    assert!(location.ends_with("trade.selfSites"), "{location}");
    assert!(
        message.contains("only valid with mode = \"explicit\""),
        "{message}"
    );

    // Explicit-only field with mode none.
    let (rule, _, message) = trade_rejection(
        "[trade]\nmode = \"none\"\n[[trade.regionGroups]]\ncities = [\"a1\"]\n",
        true,
    );
    assert_eq!(rule, RuleId::InvalidTradeRoutes);
    assert!(
        message.contains("only valid with mode = \"explicit\""),
        "{message}"
    );

    // Pair tradeId not a B id.
    let (rule, location, message) = trade_rejection(
        "[trade]\nmode = \"explicit\"\n[[trade.pairGroups]]\ntradeId = 0xCCCCCCC2\npairs = [[\"a1\", \"a2\"]]\n",
        true,
    );
    assert_eq!(rule, RuleId::InvalidTradeRoutes);
    assert!(
        location.ends_with("trade.pairGroups[0].tradeId"),
        "{location}"
    );
    assert!(
        message.contains("not a pairwise B1..B8 trade id"),
        "{message}"
    );

    // Pair site is a Great Work id, not a city.
    let (rule, location, message) = trade_rejection(
        "[trade]\nmode = \"explicit\"\n[[trade.pairGroups]]\ntradeId = 0xB1111112\npairs = [[\"a1\", \"gw1\"]]\n",
        true,
    );
    assert_eq!(rule, RuleId::InvalidTradeRoutes);
    assert!(
        location.ends_with("trade.pairGroups[0].pairs[0].second"),
        "{location}"
    );
    assert!(message.contains("not a city of this region"), "{message}");

    // Pair connecting a city to itself.
    let (rule, _, message) = trade_rejection(
        "[trade]\nmode = \"explicit\"\n[[trade.pairGroups]]\ntradeId = 0xB1111112\npairs = [[\"a1\", \"a1\"]]\n",
        true,
    );
    assert_eq!(rule, RuleId::InvalidTradeRoutes);
    assert!(message.contains("connects a city to itself"), "{message}");

    // Duplicate unordered pair across groups.
    let (rule, _, message) = trade_rejection(
        "[trade]\nmode = \"explicit\"\n[[trade.pairGroups]]\ntradeId = 0xB1111112\npairs = [[\"a1\", \"a2\"]]\n\n[[trade.pairGroups]]\ntradeId = 0xB2222222\npairs = [[\"a2\", \"a1\"]]\n",
        true,
    );
    assert_eq!(rule, RuleId::InvalidTradeRoutes);
    assert!(
        message.contains("appears more than once across pairGroups"),
        "{message}"
    );

    // Self site listed twice.
    let (rule, location, message) = trade_rejection(
        "[trade]\nmode = \"explicit\"\nselfSites = [\"a1\", \"a1\"]\n",
        true,
    );
    assert_eq!(rule, RuleId::InvalidTradeRoutes);
    assert!(location.ends_with("trade.selfSites[1]"), "{location}");
    assert!(message.contains("listed more than once"), "{message}");

    // Unknown Great Work in a link.
    let (rule, location, message) = trade_rejection(
        "[trade]\nmode = \"explicit\"\n[[trade.greatWorkLinks]]\nwork = \"gw9\"\ncities = [\"b1\"]\n",
        true,
    );
    assert_eq!(rule, RuleId::InvalidTradeRoutes);
    assert!(
        location.ends_with("trade.greatWorkLinks[0].work"),
        "{location}"
    );
    assert!(
        message.contains("not declared by [[map.greatWorks]]"),
        "{message}"
    );

    // Great Works link to a city not road-connected to that slot.
    let (rule, location, message) = trade_rejection(
        "[trade]\nmode = \"explicit\"\n[[trade.greatWorkLinks]]\nwork = \"gw1\"\ncities = [\"a1\"]\n",
        true,
    );
    assert_eq!(rule, RuleId::InvalidTradeRoutes);
    assert!(
        location.ends_with("trade.greatWorkLinks[0].cities[0]"),
        "{location}"
    );
    assert!(
        message.contains("not road-connected to Great Work 'gw1'"),
        "{message}"
    );

    // Great Works link without any authored road network.
    let (rule, location, message) = trade_rejection(
        "[trade]\nmode = \"explicit\"\n[[trade.greatWorkLinks]]\nwork = \"gw1\"\ncities = [\"b1\"]\n",
        false,
    );
    assert_eq!(rule, RuleId::InvalidTradeRoutes);
    assert!(
        location.ends_with("trade.greatWorkLinks[0].work"),
        "{location}"
    );
    assert!(
        message.contains("require an authored road network"),
        "{message}"
    );

    // Unknown city in a region group.
    let (rule, location, message) = trade_rejection(
        "[trade]\nmode = \"explicit\"\n[[trade.regionGroups]]\ncities = [\"ghost\"]\n",
        true,
    );
    assert_eq!(rule, RuleId::InvalidTradeRoutes);
    assert!(
        location.ends_with("trade.regionGroups[0].cities[0]"),
        "{location}"
    );
    assert!(message.contains("not a city of this region"), "{message}");

    // Unknown auto pairScope / regionGroup.
    let (rule, location, _) =
        trade_rejection("[trade]\nmode = \"auto\"\npairScope = \"some\"\n", true);
    assert_eq!(rule, RuleId::InvalidTradeRoutes);
    assert!(location.ends_with("trade.pairScope"), "{location}");
    let (rule, location, _) =
        trade_rejection("[trade]\nmode = \"auto\"\nregionGroup = \"some\"\n", true);
    assert_eq!(rule, RuleId::InvalidTradeRoutes);
    assert!(location.ends_with("trade.regionGroup"), "{location}");

    // mode = "none" emits the empty 12-byte table even with roads and Great Works.
    let dir = fixture_a_mod("[trade]\nmode = \"none\"\n");
    let region = only_region(dir.path());
    assert!(region.trade_routes.as_ref().expect("spec").is_empty());
    let (_, bytes, table, plan) = routed_plan(&dir);
    assert_eq!(bytes, vec![0_u8; 12]);
    assert!(table.first.is_empty() && table.second.is_empty());
    // The routes entry is still emitted once.
    assert_eq!(
        plan.entries
            .iter()
            .filter(|entry| entry.role() == "region.routes")
            .count(),
        1
    );
}

#[test]
fn roads_without_trade_table_auto_derive_and_routes_less_mods_stay_empty() {
    // routes.toml with roads only: auto derivation (default pairScope=connected, regionGroup).
    let dir = fixture_a_mod("");
    let region = only_region(dir.path());
    let spec = region
        .trade_routes
        .as_ref()
        .expect("auto spec when roads are authored");
    assert_eq!(spec.mode, TradeMode::Auto);
    assert_eq!(spec.pair_scope, PairScope::Connected);
    let (_, bytes, table, _) = routed_plan(&dir);
    assert_ne!(bytes, vec![0_u8; 12]);
    // 6 self + 4 D + 6 A + 6 B (3 connected pairs) + 4 E = 26 first rows.
    assert_eq!(table.first.len(), 26);
    assert_eq!(table.second.len(), 32);

    // No routes.toml at all: empty 12-byte table, no road network, no trade spec.
    let dir = write_mod(
        &region_32km(REGION, &FIXTURE_A_CITIES, FIXTURE_A_GREAT_WORKS),
        &FIXTURE_A_CITIES,
        None,
    );
    let region = only_region(dir.path());
    assert!(region.roads.is_none());
    assert!(region.trade_routes.is_none());
    let plan = plan_region(dir.path(), &region).expect("plan builds");
    let routes = plan
        .entries
        .iter()
        .find(|entry| entry.role() == "region.routes")
        .expect("routes entry");
    assert_eq!(routes.data, vec![0_u8; 12]);
    assert_eq!(routes.resource, RetailTemplate::for_region(REGION).routes());
}

#[test]
fn explicit_authoring_is_normalized_to_the_canonical_order() {
    // Canonical explicit authoring: B1 then B2; GW1 then GW2; cities in city order; one E group.
    let canonical = "[trade]\nmode = \"explicit\"\n\n[[trade.pairGroups]]\ntradeId = 0xB1111112\npairs = [[\"a1\", \"a2\"], [\"b1\", \"b2\"]]\n\n[[trade.pairGroups]]\ntradeId = 0xB2222222\npairs = [[\"c1\", \"c2\"]]\n\n[[trade.greatWorkLinks]]\nwork = \"gw1\"\ncities = [\"b1\", \"b2\"]\n\n[[trade.greatWorkLinks]]\nwork = \"gw2\"\ncities = [\"c1\", \"c2\"]\n\n[[trade.regionGroups]]\ncities = [\"b1\", \"b2\", \"c1\", \"c2\"]\n";
    // Same rows authored scrambled: sites reversed, B2 before B1, reversed city pairs, GW2 before
    // GW1 with reversed cities, reversed E group.
    let scrambled = "[trade]\nmode = \"explicit\"\nselfSites = [\"c2\", \"a1\", \"b2\", \"a2\", \"c1\", \"b1\"]\nregionSites = [\"b1\", \"c2\", \"a2\", \"c1\", \"a1\", \"b2\"]\n\n[[trade.pairGroups]]\ntradeId = 0xB2222222\npairs = [[\"c2\", \"c1\"]]\n\n[[trade.pairGroups]]\ntradeId = 0xB1111112\npairs = [[\"b2\", \"b1\"], [\"a2\", \"a1\"]]\n\n[[trade.greatWorkLinks]]\nwork = \"gw2\"\ncities = [\"c2\", \"c1\"]\n\n[[trade.greatWorkLinks]]\nwork = \"gw1\"\ncities = [\"b2\", \"b1\"]\n\n[[trade.regionGroups]]\ncities = [\"c1\", \"b2\", \"b1\", \"c2\"]\n";
    let canonical_dir = fixture_a_mod(canonical);
    let scrambled_dir = fixture_a_mod(scrambled);
    let (_, _, canonical_table, _) = routed_plan(&canonical_dir);
    let (_, _, scrambled_table, _) = routed_plan(&scrambled_dir);
    assert_eq!(
        scrambled_table, canonical_table,
        "explicit author listing order must not change the emitted rows"
    );

    // First rows: D in Great Work order (GW1 before GW2), then B1 rows before B2 rows.
    let names = ["a1", "a2", "b1", "b2", "c1", "c2"];
    let uids = city_uids(&names);
    let gw1 = great_work_site_uid(REGION_VIEW_BOX_UID_BASE, 6, 0).expect("default GW1 uid");
    let gw2 = great_work_site_uid(REGION_VIEW_BOX_UID_BASE, 6, 1).expect("default GW2 uid");
    assert_eq!(
        canonical_table.first[6..10]
            .iter()
            .map(|row| (row[0], row[3]))
            .collect::<Vec<_>>(),
        vec![
            (gw1, uids["b1"]),
            (gw1, uids["b2"]),
            (gw2, uids["c1"]),
            (gw2, uids["c2"]),
        ]
    );
    let pair_first: Vec<(u32, u32)> = canonical_table
        .first
        .iter()
        .filter(|row| TRADE_PAIR_IDS.contains(&row[2]))
        .map(|row| (row[2], row[3]))
        .collect();
    assert_eq!(
        pair_first,
        vec![
            (TRADE_PAIR_IDS[0], uids["a1"]),
            (TRADE_PAIR_IDS[0], uids["a2"]),
            (TRADE_PAIR_IDS[0], uids["b1"]),
            (TRADE_PAIR_IDS[0], uids["b2"]),
            (TRADE_PAIR_IDS[1], uids["c1"]),
            (TRADE_PAIR_IDS[1], uids["c2"]),
        ]
    );
    // Every city's second rows are sorted by trade id ascending (0x2 < AAAA < B1..B8 < CCCC <
    // DDDD < EEEE).
    for name in names {
        let row_ids: Vec<u32> = canonical_table
            .second
            .iter()
            .filter(|row| row[0] == uids[name])
            .map(|row| row[1])
            .collect();
        let mut sorted = row_ids.clone();
        sorted.sort_unstable();
        assert_eq!(row_ids, sorted, "second rows of {name} sorted by trade id");
    }
}

#[test]
fn auto_connected_requires_roads_and_all_pairs_works_without_them() {
    // auto + connected without roads: rejected (it would silently emit only self/A rows).
    for trade in [
        "[trade]\nmode = \"auto\"\n",
        "[trade]\nmode = \"auto\"\npairScope = \"connected\"\n",
    ] {
        let (rule, location, message) = trade_rejection(trade, false);
        assert_eq!(rule, RuleId::InvalidTradeRoutes);
        assert!(location.ends_with("trade.pairScope"), "{location}");
        assert!(
            message.contains("requires an authored road network"),
            "{message}"
        );
        assert!(message.contains("pairScope = \"all\""), "{message}");
    }

    // auto + all without roads: all unordered city pairs are emitted as B rows (no D/E rows).
    let dir = write_mod(
        &region_32km(REGION, &FIXTURE_A_CITIES, FIXTURE_A_GREAT_WORKS),
        &FIXTURE_A_CITIES,
        Some("[trade]\nmode = \"auto\"\npairScope = \"all\"\n"),
    );
    let region = only_region(dir.path());
    assert!(region.roads.is_none());
    let (_, bytes, table, _) = routed_plan(&dir);
    assert_ne!(bytes, vec![0_u8; 12]);
    // 6 self + 6 A + 30 B first rows; no D/E rows because there is no connectivity.
    assert_eq!(table.first.len(), 42);
    assert_eq!(table.second.len(), 48);
    assert!(
        table
            .first
            .iter()
            .all(|row| row[2] != TRADE_GREAT_WORK_ID && row[2] != TRADE_REGION_GROUP_ID),
        "no D/E rows without roads"
    );
    assert_eq!(
        table
            .first
            .iter()
            .filter(|row| TRADE_PAIR_IDS.contains(&row[2]))
            .count(),
        30,
        "all 15 city pairs x 2 first rows"
    );
}
