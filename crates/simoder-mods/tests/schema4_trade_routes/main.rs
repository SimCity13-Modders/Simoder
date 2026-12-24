//! `08068AEE` trade routing table tests: deterministic auto
//! derivation, explicit authoring equivalence, Fixture A1/A2/B/B2 decoded tables, row validation,
//! wire-format encode/decode and fail-closed `[trade]` authoring.

#[path = "../common/mod.rs"]
mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::game_data::ensure_game_data;

use common::schema4::*;

use simoder_core::Tgi;

use simoder_formats::MemoryPackage;

use simoder_mods::schema4::{
    PairScope, REGION_VIEW_BOX_UID_BASE, RetailTemplate, RuleId, TRADE_GREAT_WORK_ID,
    TRADE_PAIR_IDS, TRADE_REGION_GROUP_ID, TRADE_REGION_LINK_ID, TRADE_SELF_ID, TradeMode,
    TradeTable, build_trade_table, decode_trade_routes, encode_trade_routes, great_work_site_uid,
    great_work_site_uids, is_known_trade_id, plan_region, trade_pair_id, trade_pair_round,
    validate_trade_rows,
};

const REGION: &str = "routes";

fn region_32km(region: &str, cities: &[(&str, f64, f64)], great_works: &str) -> String {
    let mut text = region_toml(region)
        .replace("widthMeters = 8192", "widthMeters = 32768")
        .replace("heightMeters = 8192", "heightMeters = 32768");
    text.push_str("\n[map]\n");
    for (name, x, y) in cities {
        text.push_str(&format!(
            "[[map.cities]]\ncity = \"{name}\"\nxMeters = {x:.1}\nyMeters = {y:.1}\n"
        ));
    }
    text.push_str(great_works);
    text
}

fn write_mod(
    region_text: &str,
    cities: &[(&str, f64, f64)],
    routes: Option<&str>,
) -> tempfile::TempDir {
    ensure_game_data();
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(root, "mod.toml", manifest(&[REGION]).as_bytes());
    write(
        root,
        &format!("regions/{REGION}/region.toml"),
        region_text.as_bytes(),
    );
    let png = grayscale16_png(1, 1);
    for image in [
        "images/icon.png",
        "images/thumb.png",
        "images/map.png",
        "images/city.png",
    ] {
        write(root, image, &png);
    }
    for (city, _, _) in cities {
        write(
            root,
            &format!("regions/{REGION}/cities/{city}/city.toml"),
            city_toml(city).as_bytes(),
        );
    }
    if let Some(routes) = routes {
        write(
            root,
            &format!("regions/{REGION}/routes.toml"),
            routes.as_bytes(),
        );
    }
    dir
}

const FIXTURE_A_CITIES: [(&str, f64, f64); 6] = [
    ("a1", -12288.0, 12288.0),
    ("a2", -12288.0, 4096.0),
    ("b1", 4096.0, 12288.0),
    ("b2", 4096.0, 4096.0),
    ("c1", -4096.0, -4096.0),
    ("c2", -4096.0, -12288.0),
];

const FIXTURE_A_GREAT_WORKS: &str = "\n[[map.greatWorks]]\nid = \"gw1\"\nxMeters = -4096.0\nyMeters = 4096.0\n\n[[map.greatWorks]]\nid = \"gw2\"\nxMeters = 4096.0\nyMeters = -12288.0\n";

const FIXTURE_A_ROADS: &str = "[[roads]]
id = \"a-spine\"
points = [[-10240.0, -16384.0], [-10240.0, 16384.0]]

[[roads]]
id = \"b-spine\"
points = [[6144.0, 0.0], [6144.0, 4096.0], [6144.0, 16384.0]]

[[roads]]
id = \"b-gw1-spur\"
points = [[6144.0, 4096.0], [-4096.0, 4096.0]]

[[roads]]
id = \"c-spine\"
points = [[-2048.0, -16384.0], [-2048.0, -12288.0], [-2048.0, 0.0]]

[[roads]]
id = \"c-gw2-spur\"
points = [[-2048.0, -12288.0], [4096.0, -12288.0]]
";

fn fixture_a_mod(trade: &str) -> tempfile::TempDir {
    let routes = format!("{FIXTURE_A_ROADS}\n{trade}");
    write_mod(
        &region_32km(REGION, &FIXTURE_A_CITIES, FIXTURE_A_GREAT_WORKS),
        &FIXTURE_A_CITIES,
        Some(&routes),
    )
}

const FIXTURE_B_CITIES: [(&str, f64, f64); 6] = [
    ("b1", -8192.0, -8192.0),
    ("b2", 0.0, -8192.0),
    ("b3", 8192.0, -8192.0),
    ("t1", -8192.0, 8192.0),
    ("t2", 0.0, 8192.0),
    ("t3", 8192.0, 8192.0),
];

const FIXTURE_B_GREAT_WORKS: &str = "\n[[map.greatWorks]]\nid = \"gw1\"\nxMeters = -8192.0\nyMeters = 0.0\n\n[[map.greatWorks]]\nid = \"gw2\"\nxMeters = 0.0\nyMeters = 0.0\n\n[[map.greatWorks]]\nid = \"gw3\"\nxMeters = 8192.0\nyMeters = 0.0\n";

fn fixture_b_mod(t2_top: Option<(f64, f64)>, trade: &str) -> tempfile::TempDir {
    let (t2_start, t2_end) = t2_top.unwrap_or((2600.0, 12288.0));
    let routes = format!(
        "[[roads]]
points = [[-12288.0, 2600.0], [-6144.0, 2600.0], [2048.0, 2600.0], [10240.0, 2600.0], [12288.0, 2600.0]]

[[roads]]
points = [[-12288.0, -2600.0], [-6144.0, -2600.0], [2048.0, -2600.0], [10240.0, -2600.0], [12288.0, -2600.0]]

[[roads]]
points = [[-12288.0, -2600.0], [-12288.0, 0.0], [-12288.0, 2600.0]]

[[roads]]
points = [[12288.0, -2600.0], [12288.0, 0.0], [12288.0, 2600.0]]

[[roads]]
points = [[-16384.0, 0.0], [-12288.0, 0.0], [0.0, 0.0], [12288.0, 0.0], [16384.0, 0.0]]

[[roads]]
points = [[-6144.0, 2600.0], [-6144.0, 12288.0]]

[[roads]]
points = [[2048.0, {t2_start:.1}], [2048.0, {t2_end:.1}]]

[[roads]]
points = [[10240.0, 2600.0], [10240.0, 12288.0]]

[[roads]]
points = [[-6144.0, -12288.0], [-6144.0, -2600.0]]

[[roads]]
points = [[2048.0, -12288.0], [2048.0, -2600.0]]

[[roads]]
points = [[10240.0, -12288.0], [10240.0, -2600.0]]

{trade}"
    );
    write_mod(
        &region_32km(REGION, &FIXTURE_B_CITIES, FIXTURE_B_GREAT_WORKS),
        &FIXTURE_B_CITIES,
        Some(&routes),
    )
}

/// Plan `dir` and return the routes TGI, raw routes payload, decoded table and the full plan.
fn routed_plan(
    dir: &tempfile::TempDir,
) -> (
    Tgi,
    Vec<u8>,
    TradeTable,
    simoder_mods::schema4::SynthesisPlan,
) {
    let region = only_region(dir.path());
    let plan = plan_region(dir.path(), &region).expect("plan builds");
    let routes_entry = plan
        .entries
        .iter()
        .find(|entry| entry.role() == "region.routes")
        .expect("routes entry");
    let bytes = routes_entry.data.clone();
    let tgi = routes_entry.resource;
    let table = decode_trade_routes(&bytes).expect("routes decode");
    assert_eq!(table.encode(), bytes, "re-encode is byte-identical");
    (tgi, bytes, table, plan)
}

fn city_uids(names: &[&str]) -> BTreeMap<String, u32> {
    names
        .iter()
        .enumerate()
        .map(|(index, name)| ((*name).to_string(), REGION_VIEW_BOX_UID_BASE + index as u32))
        .collect()
}

fn trade_rejection(trade: &str, with_roads: bool) -> (RuleId, String, String) {
    let routes = if with_roads {
        format!("{FIXTURE_A_ROADS}\n{trade}")
    } else {
        trade.to_string()
    };
    let dir = write_mod(
        &region_32km(REGION, &FIXTURE_A_CITIES, FIXTURE_A_GREAT_WORKS),
        &FIXTURE_A_CITIES,
        Some(&routes),
    );
    let rejected = rejection(dir.path());
    (
        rejected.rule(),
        rejected.location().to_string(),
        rejected.message().to_string(),
    )
}

mod trade_authoring;
mod trade_fixtures;
mod trade_wire;
