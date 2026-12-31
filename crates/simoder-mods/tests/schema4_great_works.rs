//! Great Works authoring, validation and metadata emission tests.
//!
//! Covers the optional `region.toml` `[[map.greatWorks]]` table: defaults (name/id/footprint/site
//! uid), fail-closed validation, retail `map.greatWorks` + canonical `mapGeometry.greatWorks`
//! emission, and the invariant that Great Works are **not** cities (no city-list, binding,
//! city-state or city-declaration rows).

mod common;

use common::game_data::ensure_game_data;
use common::schema4::*;
use common::symbols::property_id;
use simoder_mods::schema4::{
    AllocationState, DEFAULT_GREAT_WORK_FOOTPRINT_METERS, DEFAULT_GREAT_WORK_NAME, Delivery,
    MountedRegion, REGION_VIEW_BOX_UID_BASE, RuleId, Schema4MountInput, TRADE_GREAT_WORK_ID,
    decode_trade_routes, great_work_site_uid, plan_region, prepare_schema4_mods,
};

const REGION: &str = "greatworks";
const ALPHA: &str = "alpha";
const BETA: &str = "beta";

fn regional32(extra_map: &str) -> String {
    let mut text = region_toml(REGION)
        .replace("widthMeters = 8192", "widthMeters = 32768")
        .replace("heightMeters = 8192", "heightMeters = 32768");
    text.push_str("\n[map]\n");
    text.push_str(&format!(
        "[[map.cities]]\ncity = \"{ALPHA}\"\nxMeters = -12288.0\nyMeters = 0.0\n"
    ));
    text.push_str(&format!(
        "[[map.cities]]\ncity = \"{BETA}\"\nxMeters = 12288.0\nyMeters = 0.0\n"
    ));
    text.push_str(extra_map);
    text
}

/// 32 km region with two 8 km cities at (-12288, 0) and (12288, 0), optional `[[map.greatWorks]]`
/// rows and two cities' synthesis assets.
fn great_works_mod(great_works: &str) -> tempfile::TempDir {
    ensure_game_data();
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(root, "mod.toml", manifest(&[REGION]).as_bytes());
    write(
        root,
        &format!("regions/{REGION}/region.toml"),
        regional32(great_works).as_bytes(),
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
    for city in [ALPHA, BETA] {
        write(
            root,
            &format!("regions/{REGION}/cities/{city}/city.toml"),
            city_toml(city).as_bytes(),
        );
    }
    dir
}

fn entry<'a>(plan: &'a simoder_mods::schema4::SynthesisPlan, role: &str) -> &'a [u8] {
    plan.entries
        .iter()
        .find(|entry| entry.role() == role)
        .unwrap_or_else(|| panic!("missing role {role}"))
        .data
        .as_slice()
}

fn rejection_rule(dir: &tempfile::TempDir) -> (RuleId, String, String) {
    let rejected = rejection(dir.path());
    (
        rejected.rule(),
        rejected.location().to_string(),
        rejected.message().to_string(),
    )
}

#[test]
fn great_works_emit_in_retail_map_and_map_geometry_and_are_not_cities() {
    let dir = great_works_mod(
        "\n[[map.greatWorks]]\nid = \"gw1\"\nxMeters = 0.0\nyMeters = 0.0\n\n[[map.greatWorks]]\nid = \"gw2\"\nname = \"CustomWork\"\nxMeters = 0.0\nyMeters = 8192.0\nwidthMeters = 2048.0\nheightMeters = 2048.0\n",
    );
    let region = only_region(dir.path());
    let map = region.map.as_ref().expect("map");
    assert_eq!(map.cities.len(), 2);
    assert_eq!(map.great_works.len(), 2);
    let first = &map.great_works[0];
    assert_eq!(first.id, "gw1");
    assert_eq!(first.name, DEFAULT_GREAT_WORK_NAME);
    assert_eq!((first.x_meters, first.y_meters), (0.0, 0.0));
    assert_eq!(
        (first.width_meters, first.height_meters),
        (
            DEFAULT_GREAT_WORK_FOOTPRINT_METERS,
            DEFAULT_GREAT_WORK_FOOTPRINT_METERS
        )
    );
    let second = &map.great_works[1];
    assert_eq!(second.id, "gw2");
    assert_eq!(second.name, "CustomWork");
    assert_eq!((second.x_meters, second.y_meters), (0.0, 8192.0));

    // Site uid = base city uid + city count + slot index (Vanilla Caspiar: 1026 + 6 + index).
    assert_eq!(
        great_work_site_uid(REGION_VIEW_BOX_UID_BASE, 2, 0),
        Some(REGION_VIEW_BOX_UID_BASE + 2)
    );
    assert_eq!(first.site_uid, REGION_VIEW_BOX_UID_BASE + 2);
    assert_eq!(second.site_uid, REGION_VIEW_BOX_UID_BASE + 3);

    let plan = plan_region(dir.path(), &region).expect("plan builds");
    let declaration: serde_json::Value =
        serde_json::from_slice(entry(&plan, "region.declaration")).expect("declaration JSON");

    // Retail template metadata: map.greatWorks = [{name, x, y}] (integers; EP1 shape).
    assert_eq!(
        declaration["map"]["greatWorks"],
        serde_json::json!([
            {"name": DEFAULT_GREAT_WORK_NAME, "x": 0, "y": 0},
            // 32 km region -> retail 16 km UI frame x0.5: canonical y 8192 m is emitted as 4096.
            {"name": "CustomWork", "x": 0, "y": 4096}
        ])
    );
    // Great Works are not cities: map.cities stays the two city rows, ordered by uid/binding.
    let cities = declaration["map"]["cities"].as_array().expect("cities");
    assert_eq!(cities.len(), 2);
    assert_eq!(cities[0]["uid"], (REGION_VIEW_BOX_UID_BASE).to_string());
    assert_eq!(cities[1]["uid"], (REGION_VIEW_BOX_UID_BASE + 1).to_string());

    // Canonical mapGeometry gains the additive greatWorks array with allocated siteUid values.
    let geometry = &declaration["mapGeometry"];
    assert_eq!(geometry["schema"], "simoder.region.map.v1");
    assert_eq!(geometry["cities"].as_array().expect("cities").len(), 2);
    let works = geometry["greatWorks"].as_array().expect("greatWorks");
    assert_eq!(works.len(), 2);
    assert_eq!(works[0]["id"], "gw1");
    assert_eq!(works[0]["name"], DEFAULT_GREAT_WORK_NAME);
    assert_eq!(works[0]["xMeters"], 0.0);
    assert_eq!(works[0]["yMeters"], 0.0);
    assert_eq!(works[0]["widthMeters"], 2048.0);
    assert_eq!(works[0]["heightMeters"], 2048.0);
    assert_eq!(works[0]["siteUid"], REGION_VIEW_BOX_UID_BASE + 2);
    assert_eq!(works[1]["id"], "gw2");
    assert_eq!(works[1]["siteUid"], REGION_VIEW_BOX_UID_BASE + 3);

    // No city-list / binding / state rows are added for Great Works: the binding has one region
    // state key plus one key per city (2), and the city list has 2 uid/environment pairs.
    let binding = simoder_formats::PropertyFile::parse(entry(&plan, "region.template-binding"))
        .expect("binding properties");
    let Some(simoder_formats::Kind::Array(state_keys)) = binding
        .get(property_id("prop.binding.state_keys"))
        .map(|property| &property.kind)
    else {
        panic!("binding state key array");
    };
    assert_eq!(
        state_keys.len(),
        1 + 2,
        "region state + 2 cities, no GW state"
    );
    let Some(simoder_formats::Kind::Array(uids)) = binding
        .get(property_id("prop.binding.city_uids"))
        .map(|property| &property.kind)
    else {
        panic!("binding uid array");
    };
    assert_eq!(uids.len(), 1 + 2, "0 + 2 city uids, no GW uid");
    let city_list = simoder_formats::PropertyFile::parse(entry(&plan, "region.city-list"))
        .expect("city-list properties");
    let Some(simoder_formats::Kind::Array(list_uids)) = city_list
        .get(property_id("prop.city_list.uids"))
        .map(|property| &property.kind)
    else {
        panic!("city-list uid array");
    };
    assert_eq!(list_uids.len(), 2, "one city-list row per city, no GW row");

    // Only the declaration payload differs from the same mod without Great Works: no extra entry.
    let baseline = great_works_mod("");
    let baseline_region = only_region(baseline.path());
    let baseline_plan = plan_region(baseline.path(), &baseline_region).expect("baseline plan");
    assert_eq!(plan.entries.len(), baseline_plan.entries.len());
    let baseline_declaration: serde_json::Value =
        serde_json::from_slice(entry(&baseline_plan, "region.declaration")).expect("baseline JSON");
    assert_eq!(
        baseline_declaration["map"]["greatWorks"],
        serde_json::json!([])
    );
    assert!(
        baseline_declaration["mapGeometry"]
            .get("greatWorks")
            .is_none(),
        "mods without Great Works keep the v1 mapGeometry bytes (no greatWorks key)"
    );
    // Routes stay the empty 12-byte table when no routes are authored.
    assert_eq!(entry(&plan, "region.routes"), &[0_u8; 12]);

    // Deterministic plan + parseable DBPF package.
    let again = plan_region(dir.path(), &region).expect("second plan");
    for (left, right) in plan.entries.iter().zip(&again.entries) {
        assert_eq!(left.role(), right.role());
        assert_eq!(
            left.data,
            right.data,
            "plan determinism for {}",
            left.role()
        );
    }
    let package = plan.package_bytes().expect("package bytes");
    let parsed = simoder_formats::MemoryPackage::parse(&package).expect("DBPF round-trip");
    // Cache/overlay split: EcoGame state entries are overlay-delivered and never serialized
    // into the derived package, so the package holds only the plan's Package-delivery entries.
    assert_eq!(
        parsed.entries().len(),
        plan.entries
            .iter()
            .filter(|entry| entry.delivery == Delivery::Package)
            .count()
    );
}

#[test]
fn great_works_validation_fails_closed_with_field_locations() {
    // Non-finite coordinate.
    let dir = great_works_mod("\n[[map.greatWorks]]\nxMeters = nan\nyMeters = 0.0\n");
    let (rule, location, message) = rejection_rule(&dir);
    assert_eq!(rule, RuleId::InvalidGreatWork);
    assert!(
        location.ends_with("map.greatWorks[0].xMeters"),
        "{location}"
    );
    assert!(message.contains("finite"), "{message}");

    // Out of bounds: 2048 m footprint at x = 16000 in a 32 km region (edge at 16384).
    let dir = great_works_mod("\n[[map.greatWorks]]\nxMeters = 16000.0\nyMeters = 0.0\n");
    let (rule, location, message) = rejection_rule(&dir);
    assert_eq!(rule, RuleId::InvalidGreatWork);
    assert!(
        location.ends_with("map.greatWorks[0].xMeters"),
        "{location}"
    );
    assert!(message.contains("extends outside the region"), "{message}");

    // Overlap with a city box (alpha spans x -16384..-8192; GW at -12288, 0).
    let dir = great_works_mod("\n[[map.greatWorks]]\nxMeters = -12288.0\nyMeters = 0.0\n");
    let (rule, _, message) = rejection_rule(&dir);
    assert_eq!(rule, RuleId::InvalidGreatWork);
    assert!(
        message.contains("overlaps the map box of city 'alpha'"),
        "{message}"
    );

    // Two slots overlapping each other (centres 1024 m apart, 2048 m footprints).
    let dir = great_works_mod(
        "\n[[map.greatWorks]]\nxMeters = 0.0\nyMeters = 0.0\n\n[[map.greatWorks]]\nxMeters = 0.0\nyMeters = 1024.0\n",
    );
    let (rule, _, message) = rejection_rule(&dir);
    assert_eq!(rule, RuleId::InvalidGreatWork);
    assert!(message.contains("overlaps Great Work 'gw1'"), "{message}");

    // Duplicate id.
    let dir = great_works_mod(
        "\n[[map.greatWorks]]\nid = \"slot\"\nxMeters = 0.0\nyMeters = 0.0\n\n[[map.greatWorks]]\nid = \"slot\"\nxMeters = 0.0\nyMeters = 8192.0\n",
    );
    let (rule, location, message) = rejection_rule(&dir);
    assert_eq!(rule, RuleId::InvalidGreatWork);
    assert!(location.ends_with("map.greatWorks[1].id"), "{location}");
    assert!(message.contains("used more than once"), "{message}");

    // Id colliding with a city name.
    let dir =
        great_works_mod("\n[[map.greatWorks]]\nid = \"alpha\"\nxMeters = 0.0\nyMeters = 0.0\n");
    let (rule, location, message) = rejection_rule(&dir);
    assert_eq!(rule, RuleId::InvalidGreatWork);
    assert!(location.ends_with("map.greatWorks[0].id"), "{location}");
    assert!(message.contains("collides with a city name"), "{message}");

    // More slots than cities (3 slots for 2 cities) is permitted when footprints do not overlap.
    let dir = great_works_mod(
        "\n[[map.greatWorks]]\nxMeters = 0.0\nyMeters = 0.0\n\n[[map.greatWorks]]\nxMeters = 0.0\nyMeters = 8192.0\n\n[[map.greatWorks]]\nxMeters = 0.0\nyMeters = -8192.0\n",
    );
    let region = only_region(dir.path());
    assert_eq!(region.map.as_ref().expect("map").great_works.len(), 3);

    // Oversized footprint.
    let dir = great_works_mod(
        "\n[[map.greatWorks]]\nxMeters = 0.0\nyMeters = 0.0\nwidthMeters = 40000.0\n",
    );
    let (rule, location, message) = rejection_rule(&dir);
    assert_eq!(rule, RuleId::InvalidGreatWork);
    assert!(
        location.ends_with("map.greatWorks[0].widthMeters"),
        "{location}"
    );
    assert!(message.contains("larger than the region"), "{message}");

    // Non-positive footprint.
    let dir =
        great_works_mod("\n[[map.greatWorks]]\nxMeters = 0.0\nyMeters = 0.0\nheightMeters = 0.0\n");
    assert_eq!(rejection_rule(&dir).0, RuleId::InvalidGreatWork);

    // Empty name.
    let dir =
        great_works_mod("\n[[map.greatWorks]]\nname = \"  \"\nxMeters = 0.0\nyMeters = 0.0\n");
    let (rule, location, message) = rejection_rule(&dir);
    assert_eq!(rule, RuleId::InvalidGreatWork);
    assert!(location.ends_with("map.greatWorks[0].name"), "{location}");
    assert!(message.contains("non-empty"), "{message}");

    // Unknown key inside [[map.greatWorks]] -> unknown-field (strict DTO).
    let dir = great_works_mod("\n[[map.greatWorks]]\nxMeters = 0.0\nyMeters = 0.0\nuid = 1032\n");
    assert_eq!(rejection_rule(&dir).0, RuleId::UnknownField);

    // Touching a city box edge is allowed: GW at x = -8192 + 1024 = -7168 spans -8192..-6144 and
    // touches alpha's east edge at -8192; default footprint at y = 0. Succeeds.
    let dir = great_works_mod("\n[[map.greatWorks]]\nxMeters = -7168.0\nyMeters = 0.0\n");
    let region = only_region(dir.path());
    assert_eq!(region.map.expect("map").great_works[0].x_meters, -7168.0);
}

fn regional32_named(region: &str, cities: &[(&str, f64, f64)], great_works: &str) -> String {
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

fn package_payload(mounted: &MountedRegion, role: &str) -> Vec<u8> {
    let entry = mounted
        .manifest
        .entries
        .iter()
        .find(|entry| entry.role == role)
        .unwrap_or_else(|| panic!("manifest role {role}"));
    let parts: Vec<u32> = entry
        .tgi
        .split(':')
        .map(|part| u32::from_str_radix(part, 16).expect("hex TGI"))
        .collect();
    assert_eq!(parts.len(), 3, "TGI has three words");
    let package = simoder_formats::MemoryPackage::parse(&mounted.package).expect("package");
    let resource = package
        .entries()
        .iter()
        .find(|resource| {
            resource.id.type_id == parts[0]
                && resource.id.group == parts[1]
                && resource.id.instance == parts[2]
        })
        .unwrap_or_else(|| panic!("package entry for role {role}"));
    package.read_raw(resource).expect("payload").to_vec()
}

#[test]
fn multi_region_great_work_uids_follow_allocation_and_never_collide_with_city_uids() {
    // Mod with alpha (2 cities + 1 Great Work + roads/trade) followed by beta (2 cities, no
    // Great Work): allocation reserves alpha's slot uid after alpha's two city uids, so beta's
    // city uids start after it. Declaration, trade rows and EGB all consume the allocated uid.
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().join("mod.multiregion");
    write(&root, "mod.toml", manifest(&["alpha", "beta"]).as_bytes());
    let png = grayscale16_png(1, 1);
    for image in [
        "images/icon.png",
        "images/thumb.png",
        "images/map.png",
        "images/city.png",
    ] {
        write(&root, image, &png);
    }
    let alpha_cities = [("a1", -12288.0, 0.0), ("a2", 12288.0, 0.0)];
    let beta_cities = [("b1", -12288.0, 0.0), ("b2", 12288.0, 0.0)];
    let alpha_great_works = "\n[[map.greatWorks]]\nid = \"gw1\"\nxMeters = 0.0\nyMeters = 0.0\n";
    for (region, cities, great_works) in [
        ("alpha", &alpha_cities[..], alpha_great_works),
        ("beta", &beta_cities[..], ""),
    ] {
        write(
            &root,
            &format!("regions/{region}/region.toml"),
            regional32_named(region, cities, great_works).as_bytes(),
        );
        for (city, _, _) in cities {
            write(
                &root,
                &format!("regions/{region}/cities/{city}/city.toml"),
                city_toml(city).as_bytes(),
            );
        }
    }
    // Alpha gets a border-to-border road through both cities and its slot, plus auto trade rows.
    write(
        &root,
        "regions/alpha/routes.toml",
        b"[[roads]]\npoints = [[-16384.0, 0.0], [16384.0, 0.0]]\n\n[trade]\nmode = \"auto\"\n",
    );

    // This PC numbered both regions locally before, so their uids count up from one base.
    let state = AllocationState {
        region_slots: [("alpha".to_string(), 15), ("beta".to_string(), 16)].into(),
        ..AllocationState::default()
    };
    let plan = prepare_schema4_mods(
        &[Schema4MountInput {
            mod_root: &root,
            activation_order: 0,
        }],
        &state,
    );
    if plan.failed.iter().any(|failed| {
        let detail = format!("{:?}", failed.failure);
        detail.contains("GameDataUnavailable")
            || detail.contains("SimCity game data is unavailable")
    }) {
        eprintln!(
            "SKIP: retail SimCity data is not configured; multi-region great-work allocation did not run"
        );
        return;
    }
    assert!(plan.failed.is_empty(), "mount failures: {:?}", plan.failed);
    let alpha = plan
        .mounted
        .iter()
        .find(|mounted| mounted.region_id == "alpha")
        .expect("alpha mounted");
    let beta = plan
        .mounted
        .iter()
        .find(|mounted| mounted.region_id == "beta")
        .expect("beta mounted");
    let alpha_city_uids: Vec<u32> = alpha.cities.iter().map(|city| city.city_uid).collect();
    let beta_city_uids: Vec<u32> = beta.cities.iter().map(|city| city.city_uid).collect();
    assert_eq!(
        alpha_city_uids,
        [REGION_VIEW_BOX_UID_BASE, REGION_VIEW_BOX_UID_BASE + 1]
    );
    assert_eq!(alpha.great_work_uids, vec![REGION_VIEW_BOX_UID_BASE + 2]);
    assert_eq!(
        beta_city_uids,
        [REGION_VIEW_BOX_UID_BASE + 3, REGION_VIEW_BOX_UID_BASE + 4],
        "beta city uids are allocated after alpha's reserved Great Work slot uid"
    );
    // The audit-probe collision (alpha GW == beta b1) is impossible now.
    assert!(!beta_city_uids.contains(&alpha.great_work_uids[0]));
    assert!(beta.great_work_uids.is_empty());

    // Declaration mapGeometry carries the allocated site uid; beta's city uids stay distinct.
    let declaration: serde_json::Value =
        serde_json::from_slice(&package_payload(alpha, "region.declaration"))
            .expect("alpha declaration JSON");
    assert_eq!(
        declaration["mapGeometry"]["greatWorks"][0]["siteUid"],
        REGION_VIEW_BOX_UID_BASE + 2
    );
    assert_eq!(declaration["mapGeometry"]["cities"][0]["xMeters"], -12288.0);
    // The 08068AEE D rows reference the same allocated slot uid and alpha's city uids only.
    let routes =
        decode_trade_routes(&package_payload(alpha, "region.routes")).expect("routes decode");
    let d_rows: Vec<[u32; 4]> = routes
        .first
        .iter()
        .copied()
        .filter(|row| row[2] == TRADE_GREAT_WORK_ID)
        .collect();
    assert_eq!(d_rows.len(), 2, "gw1 <-> a1, a2");
    assert!(
        d_rows
            .iter()
            .all(|row| row[0] == REGION_VIEW_BOX_UID_BASE + 2)
    );
    assert_eq!(
        d_rows.iter().map(|row| row[3]).collect::<Vec<_>>(),
        alpha_city_uids
    );
    // Beta's package declaration has no Great Work rows and its city uids are the allocated ones.
    let beta_declaration: serde_json::Value =
        serde_json::from_slice(&package_payload(beta, "region.declaration"))
            .expect("beta declaration JSON");
    assert_eq!(beta_declaration["map"]["greatWorks"], serde_json::json!([]));
    assert_eq!(
        beta_declaration["map"]["cities"][0]["uid"],
        (REGION_VIEW_BOX_UID_BASE + 3).to_string()
    );
}
