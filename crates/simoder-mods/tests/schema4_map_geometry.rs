//! Authored region-map geometry (`[map]`/`[[map.cities]]`) + city-list Vector2 emission tests
//! Validates the schema rules, canonical declaration metadata,
//! city-list position emission and backward compatibility when `[map]` is absent.
//!
//! The region-map invariant is that a city's box footprint is its **real terrain extent**: an
//! authored `widthMeters`/`heightMeters` may enlarge the footprint but never shrink it below the
//! city extent, and the bounds/overlap checks use the real (effective) footprint so a fake small
//! box cannot hide overlapping or out-of-bounds cities. Touching edges stay allowed.

mod common;

use std::fs;

use common::schema4::*;
use simoder_formats::MemoryPackage;
use simoder_mods::schema4::{
    Delivery, RuleId, STRUCTURAL_CITY_ENVIRONMENT, STRUCTURAL_CITY_UID, city_list_payload,
    city_list_payload_for_cities, plan_region,
};

const REGION: &str = "superflat";
const CITY: &str = "superflat-city";

fn map_region_text(entries: &str) -> String {
    format!("{}\n[map]\n{entries}", region_toml(REGION))
}

fn single_map_entry(x: f64, y: f64, width: Option<f64>, height: Option<f64>) -> String {
    let mut text = format!("[[map.cities]]\ncity = \"{CITY}\"\nxMeters = {x}\nyMeters = {y}\n");
    if let Some(width) = width {
        text.push_str(&format!("widthMeters = {width}\n"));
    }
    if let Some(height) = height {
        text.push_str(&format!("heightMeters = {height}\n"));
    }
    text
}

/// Complete 8 km-city mod: manifest, region/city TOML, images and 1024² height rasters.
/// `extent` is the region side in meters and `cities` are 8 km city folder names. `map_entries =
/// None` keeps the region without `[map]`.
fn map_mod_fixture(extent: u32, map_entries: Option<&str>, cities: &[&str]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(root, "mod.toml", manifest(&[REGION]).as_bytes());
    let mut region_text = region_toml(REGION)
        .replace("widthMeters = 8192", &format!("widthMeters = {extent}"))
        .replace("heightMeters = 8192", &format!("heightMeters = {extent}"));
    if let Some(entries) = map_entries {
        region_text.push_str(&format!("\n[map]\n{entries}"));
    }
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
    for city in cities {
        write(
            root,
            &format!("regions/{REGION}/cities/{city}/city.toml"),
            city_toml(city).as_bytes(),
        );
    }
    write_region_terrain(root, REGION);
    dir
}

/// Complete single-city 8 km mod (see [`map_mod_fixture`]).
fn map_fixture(map_entries: Option<&str>) -> tempfile::TempDir {
    map_mod_fixture(8192, map_entries, &[CITY])
}

fn entry<'a>(plan: &'a simoder_mods::schema4::SynthesisPlan, role: &str) -> &'a [u8] {
    plan.entries
        .iter()
        .find(|entry| entry.role() == role)
        .unwrap_or_else(|| panic!("missing role {role}"))
        .data
        .as_slice()
}

#[test]
fn authored_map_geometry_emits_declaration_map_and_city_list_position() {
    let _ = common::game_data::ensure_game_data();
    // A 32 km region with one 8 km city at (-8192, 0) whose authored box is enlarged to
    // 16384 x 16384 m (the box may not be smaller than the city extent; an enlarged box is a
    // reserved region-map footprint). The box is emitted as authored while the icon footprint
    // follows the ADR-0004 city-extent rule (8192/32768 = 0.25 on both axes).
    let entries = single_map_entry(-8192.0, 0.0, Some(16384.0), Some(16384.0));
    let dir = map_mod_fixture(32768, Some(&entries), &[CITY]);
    let region = only_region(dir.path());
    let map = region.map.as_ref().expect("validated map");
    assert_eq!(map.cities.len(), 1);
    let city = &map.cities[0];
    assert_eq!(city.city, CITY);
    assert_eq!(
        (
            city.x_meters,
            city.y_meters,
            city.width_meters,
            city.height_meters
        ),
        (-8192.0, 0.0, 16384.0, 16384.0)
    );
    assert_eq!(
        (city.icon_width_fraction, city.icon_height_fraction),
        (0.25, 0.25)
    );

    let plan = plan_region(dir.path(), &region).expect("plan builds");
    let declaration: serde_json::Value =
        serde_json::from_slice(entry(&plan, "region.declaration")).expect("declaration JSON");
    assert_eq!(declaration["schema"], "simoder.region.declaration.v1");
    // Geometry lives under `mapGeometry` (retail `map` keeps the retail template shape).
    assert_eq!(
        declaration["mapGeometry"]["schema"],
        "simoder.region.map.v1"
    );
    assert_eq!(declaration["mapGeometry"]["unit"], "meters");
    assert_eq!(declaration["mapGeometry"]["origin"], "region-center");
    let mapped = &declaration["mapGeometry"]["cities"][0];
    assert_eq!(mapped["city"], CITY);
    assert_eq!(mapped["xMeters"], -8192.0);
    assert_eq!(mapped["yMeters"], 0.0);
    assert_eq!(mapped["widthMeters"], 16384.0);
    assert_eq!(mapped["heightMeters"], 16384.0);
    assert_eq!(mapped["icon"]["widthFraction"], 0.25);
    assert_eq!(mapped["icon"]["heightFraction"], 0.25);

    // Retail template superset (Create Game): legacy OpenSCPHalfCoast shape mirrored.
    let retail = simoder_mods::schema4::RetailTemplate::for_region(REGION);
    assert_eq!(declaration["name"], REGION);
    assert_eq!(declaration["localizedName"], REGION);
    assert_eq!(declaration["key"], retail.catalog_group().to_string());
    assert_eq!(declaration["status"], "ACTIVE");
    assert_eq!(declaration["width"], 4);
    assert_eq!(declaration["height"], 4);
    assert_eq!(declaration["priority_order"], 15);
    assert_eq!(
        declaration["postcard"],
        "http://s3.amazonaws.com/sc-euwest1-prod-global/images/region_templates/missing_region_template.png"
    );
    assert_eq!(declaration["boxes"][0]["isClaimed"], "false");
    assert_eq!(declaration["boxes"][0]["isFriend"], "false");
    assert_eq!(declaration["boxes"][0]["isTutorial"], "false");
    // Retail launcher claim-map frame: 32 km region -> x2 scale to 16 km (+-8192); the authored
    // canonical -8192 m center is emitted as -4096 map units (see `retail_map_coordinate`).
    assert_eq!(declaration["boxes"][0]["x"], -4096);
    assert_eq!(declaration["boxes"][0]["y"], 0);
    assert_eq!(
        declaration["map"]["cities"][0]["uid"],
        STRUCTURAL_CITY_UID.to_string()
    );
    assert_eq!(declaration["map"]["cities"][0]["x"], -4096);
    assert_eq!(declaration["map"]["cities"][0]["y"], 0);
    assert_eq!(declaration["map"]["cities"][0]["z"], -1024.0);
    assert_eq!(declaration["map"]["greatWorks"], serde_json::json!([]));
    // The geometry must not be emitted under the retail `map` key.
    assert!(declaration["map"].get("schema").is_none());
    // `mapGeometry` keeps canonical region-space metres (the 16 km UI frame is only for the retail
    // declaration rows and the launcher claim map).
    assert_eq!(mapped["xMeters"], -8192.0);

    // City-list F01DE4B1 Vector2 carries the authored center position (canonical meters, origin at
    // the region center); the legacy zero-vector payload is different.
    let retail = simoder_mods::schema4::RetailTemplate::for_region(REGION);
    let with_position = city_list_payload_for_cities(
        &retail,
        &[(
            STRUCTURAL_CITY_UID,
            STRUCTURAL_CITY_ENVIRONMENT,
            [-8192.0, 0.0],
        )],
    );
    assert_eq!(entry(&plan, "region.city-list"), with_position.as_slice());
    assert_ne!(
        entry(&plan, "region.city-list"),
        city_list_payload(&retail, STRUCTURAL_CITY_UID, STRUCTURAL_CITY_ENVIRONMENT).as_slice()
    );

    // Determinism + DBPF round-trip: same plan bytes twice and a parseable package with all
    // planned entries.
    let plan_again = plan_region(dir.path(), &region).expect("second plan");
    assert_eq!(plan.entries.len(), plan_again.entries.len());
    for (left, right) in plan.entries.iter().zip(&plan_again.entries) {
        assert_eq!(left.role(), right.role());
        assert_eq!(
            left.data,
            right.data,
            "plan determinism for {}",
            left.role()
        );
    }
    let package = plan.package_bytes().expect("package bytes");
    let parsed = MemoryPackage::parse(&package).expect("DBPF round-trip");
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
fn map_box_cannot_shrink_below_the_city_extent() {
    // Regression for the old `threecities` layout: three 8 km cities in an 8 km region with
    // authored 2560 m boxes. A city's box is its real 8 km terrain extent; the fake small
    // footprint is rejected instead of hiding the 100% overlap.
    let old_threecities = "\
[[map.cities]]
city = \"north\"
xMeters = -2560.0
yMeters = 2560.0
widthMeters = 2560.0
heightMeters = 2560.0
[[map.cities]]
city = \"east\"
xMeters = 2560.0
yMeters = 0.0
widthMeters = 2560.0
heightMeters = 2560.0
[[map.cities]]
city = \"south\"
xMeters = -2560.0
yMeters = -2560.0
widthMeters = 2560.0
heightMeters = 2560.0
";
    let dir = map_mod_fixture(8192, Some(old_threecities), &["north", "east", "south"]);
    let rejected = rejection(dir.path());
    assert_eq!(rejected.rule(), RuleId::InvalidMapBox, "{rejected}");
    assert!(
        rejected.location().ends_with("map.cities[0].widthMeters"),
        "{rejected}"
    );
    for needle in ["smaller than the city's extent", "2560", "8192", "north"] {
        assert!(rejected.message().contains(needle), "{needle}: {rejected}");
    }

    // One undersized axis is enough; the reported location names that axis.
    let short_height = single_map_entry(0.0, 0.0, Some(8192.0), Some(4096.0));
    let dir = map_mod_fixture(8192, Some(&short_height), &[CITY]);
    let rejected = rejection(dir.path());
    assert_eq!(rejected.rule(), RuleId::InvalidMapBox, "{rejected}");
    assert!(rejected.location().ends_with("heightMeters"), "{rejected}");
    assert!(
        rejected
            .message()
            .contains("smaller than the city's extent"),
        "{rejected}"
    );

    // Omitting the override keeps the city extent as the box and validates.
    let default_entries = single_map_entry(0.0, 0.0, None, None);
    let dir = map_mod_fixture(8192, Some(&default_entries), &[CITY]);
    let region = only_region(dir.path());
    let mapped = &region.map.as_ref().expect("valid map").cities[0];
    assert_eq!(
        (mapped.width_meters, mapped.height_meters),
        (8192.0, 8192.0)
    );
}

#[test]
fn real_extents_drive_overlap_and_bounds_and_touching_edges_are_allowed() {
    // Three 8 km cities occupy three cells of a 32 km region's 4x4 grid (8 km cells): the boxes
    // touch at cell edges and validate (touching edges are allowed; the 32 km extent is the only
    // v1 square extent class that fits more than one 8 km city).
    let cells = "\
[[map.cities]]
city = \"north\"
xMeters = -4096.0
yMeters = 4096.0
[[map.cities]]
city = \"east\"
xMeters = 4096.0
yMeters = -4096.0
[[map.cities]]
city = \"south\"
xMeters = -4096.0
yMeters = -4096.0
";
    let dir = map_mod_fixture(32768, Some(cells), &["north", "east", "south"]);
    let region = only_region(dir.path());
    let map = region.map.as_ref().expect("valid map");
    let rows: Vec<(&str, f64, f64, f64, f64)> = map
        .cities
        .iter()
        .map(|city| {
            (
                city.city.as_str(),
                city.x_meters,
                city.y_meters,
                city.width_meters,
                city.height_meters,
            )
        })
        .collect();
    // Map entries are stored in lexical city order (east, north, south); boxes default to 8 km
    // and the icon fractions are city extent / region extent = 8192 / 32768.
    assert_eq!(
        rows,
        vec![
            ("east", 4096.0, -4096.0, 8192.0, 8192.0),
            ("north", -4096.0, 4096.0, 8192.0, 8192.0),
            ("south", -4096.0, -4096.0, 8192.0, 8192.0),
        ]
    );
    for city in &map.cities {
        assert_eq!(
            (city.icon_width_fraction, city.icon_height_fraction),
            (0.25, 0.25)
        );
    }

    // Two 8 km cities with centers 4 km apart overlap: the real extents catch it (`a` spans
    // x -8192..0, `b` spans -4096..4096).
    let overlap = "\
[[map.cities]]
city = \"a\"
xMeters = -4096.0
yMeters = 0.0
[[map.cities]]
city = \"b\"
xMeters = 0.0
yMeters = 0.0
";
    let dir = map_mod_fixture(32768, Some(overlap), &["a", "b"]);
    let rejected = rejection(dir.path());
    assert_eq!(rejected.rule(), RuleId::OverlappingMapBoxes, "{rejected}");
    assert!(
        rejected.message().contains("touching edges are allowed"),
        "{rejected}"
    );

    // An enlarged authored box participates in the footprint: with real extents alone `a`
    // (-8192, 0) and `b` (0, 0) touch at x = -4096, but `a`'s authored 16 km box spans
    // -16384..0 and overlaps `b`.
    let enlarged_overlap = "\
[[map.cities]]
city = \"a\"
xMeters = -8192.0
yMeters = 0.0
widthMeters = 16384.0
heightMeters = 8192.0
[[map.cities]]
city = \"b\"
xMeters = 0.0
yMeters = 0.0
";
    let dir = map_mod_fixture(32768, Some(enlarged_overlap), &["a", "b"]);
    let rejected = rejection(dir.path());
    assert_eq!(rejected.rule(), RuleId::OverlappingMapBoxes, "{rejected}");

    // The real extent drives the bounds check: an 8 km city at x = 12288 in a 32 km region ends
    // exactly on the region edge (in bounds); at x = 16384 it extends past it.
    let edge_ok = "[[map.cities]]\ncity = \"a\"\nxMeters = 12288.0\nyMeters = 0.0\n";
    let dir = map_mod_fixture(32768, Some(edge_ok), &["a"]);
    assert_eq!(
        only_region(dir.path()).map.expect("map").cities[0].x_meters,
        12288.0
    );
    let edge_bad = "[[map.cities]]\ncity = \"a\"\nxMeters = 16384.0\nyMeters = 0.0\n";
    let dir = map_mod_fixture(32768, Some(edge_bad), &["a"]);
    assert_eq!(rejection(dir.path()).rule(), RuleId::MapPositionOutOfBounds);

    // An enlarged authored box that extends outside the region is also out of bounds.
    let enlarged_oob = "\
[[map.cities]]
city = \"a\"
xMeters = -8192.0
yMeters = 0.0
widthMeters = 32768.0
heightMeters = 8192.0
";
    let dir = map_mod_fixture(32768, Some(enlarged_oob), &["a"]);
    assert_eq!(rejection(dir.path()).rule(), RuleId::MapPositionOutOfBounds);
}

#[test]
fn absent_map_keeps_previous_declaration_json_and_zero_city_list() {
    let _ = common::game_data::ensure_game_data();
    let dir = map_fixture(None);
    let region = only_region(dir.path());
    assert!(region.map.is_none(), "no [map] -> no map facts");
    let plan = plan_region(dir.path(), &region).expect("plan builds");
    let declaration: serde_json::Value =
        serde_json::from_slice(entry(&plan, "region.declaration")).expect("declaration JSON");
    assert!(
        declaration.get("mapGeometry").is_none(),
        "absent [map] must not add mapGeometry to the declaration JSON: {declaration}"
    );
    // Retail template metadata is always emitted with canonical default positions.
    assert_eq!(declaration["map"]["cities"][0]["x"], 0);
    assert_eq!(declaration["map"]["cities"][0]["y"], 0);
    assert_eq!(declaration["map"]["cities"][0]["z"], -1024.0);
    assert_eq!(declaration["boxes"][0]["x"], 0);
    assert_eq!(declaration["boxes"][0]["y"], 0);
    assert_eq!(declaration["status"], "ACTIVE");
    let retail = simoder_mods::schema4::RetailTemplate::for_region(REGION);
    assert_eq!(
        entry(&plan, "region.city-list"),
        city_list_payload(&retail, STRUCTURAL_CITY_UID, STRUCTURAL_CITY_ENVIRONMENT).as_slice(),
        "absent [map] keeps the legacy zero-vector city list"
    );
}

/// Every `[[map.cities]].anchor` mode converts the authored point to the plot centre before
/// validation, `mapGeometry`, retail `map.cities` and the city-list Vector2 emit the same centre;
/// omitting `anchor` equals `mid-mid`, and an unknown mode fails closed as `invalid-manifest`.
#[test]
fn map_anchor_modes_convert_the_authored_point_to_the_plot_centre() {
    let _ = common::game_data::ensure_game_data();
    // (anchor, centre minus authored point) for an 8192 x 8192 m box; north = +y, west = -x.
    let cases: [(Option<&str>, f64, f64); 10] = [
        (None, 0.0, 0.0),
        (Some("mid-mid"), 0.0, 0.0),
        (Some("top-left"), 4096.0, -4096.0),
        (Some("top-mid"), 0.0, -4096.0),
        (Some("top-right"), -4096.0, -4096.0),
        (Some("left-mid"), 4096.0, 0.0),
        (Some("right-mid"), -4096.0, 0.0),
        (Some("bottom-left"), 4096.0, 4096.0),
        (Some("bottom-mid"), 0.0, 4096.0),
        (Some("bottom-right"), -4096.0, 4096.0),
    ];
    for (anchor, offset_x, offset_y) in cases {
        let anchor_line = anchor.map_or(String::new(), |mode| format!("anchor = \"{mode}\"\n"));
        let entries = format!(
            "[[map.cities]]\ncity = \"{CITY}\"\nxMeters = {}\nyMeters = {}\n{anchor_line}widthMeters = 8192.0\nheightMeters = 8192.0\n",
            -offset_x, -offset_y
        );
        let dir = map_mod_fixture(32768, Some(&entries), &[CITY]);
        let region = only_region(dir.path());
        let city = &region.map.as_ref().expect("valid map").cities[0];
        assert_eq!(
            (city.x_meters, city.y_meters),
            (0.0, 0.0),
            "anchor {anchor:?} converts to the plot centre"
        );
        let plan = plan_region(dir.path(), &region).expect("plan builds");
        let declaration: serde_json::Value =
            serde_json::from_slice(entry(&plan, "region.declaration")).expect("declaration JSON");
        assert_eq!(
            (
                declaration["mapGeometry"]["cities"][0]["xMeters"].as_f64(),
                declaration["mapGeometry"]["cities"][0]["yMeters"].as_f64(),
            ),
            (Some(0.0), Some(0.0)),
            "anchor {anchor:?} mapGeometry centre"
        );
        assert_eq!(
            (
                declaration["map"]["cities"][0]["x"].as_i64(),
                declaration["map"]["cities"][0]["y"].as_i64(),
            ),
            (Some(0), Some(0)),
            "anchor {anchor:?} retail map centre"
        );
    }
    // Unknown anchor mode is a region TOML parse error -> invalid-manifest.
    let bad_anchor = map_fixture(Some(
        "[[map.cities]]\ncity = \"superflat-city\"\nxMeters = 0.0\nyMeters = 0.0\nanchor = \"center\"\n",
    ));
    assert_eq!(rejection(bad_anchor.path()).rule(), RuleId::InvalidManifest);
}

#[test]
fn map_validation_rejects_missing_duplicate_and_unsafe_geometry() {
    // Missing city entry ([map] present but no entry for superflat-city).
    let dir = map_fixture(Some(
        "[[map.cities]]\ncity = \"superflat-city\"\nxMeters = 0.0\nyMeters = 0.0\n",
    ));
    assert!(only_region(dir.path()).map.is_some());
    drop(dir);

    // [map] present with an entry for an unknown city -> invalid-map-position.
    let bad_unknown = map_fixture(Some(
        single_map_entry(0.0, 0.0, None, None)
            .replace(CITY, "ghost")
            .as_str(),
    ));
    assert_eq!(
        rejection(bad_unknown.path()).rule(),
        RuleId::InvalidMapPosition
    );

    // Duplicate city entry -> invalid-map-position.
    let mut duplicate = single_map_entry(0.0, 0.0, None, None);
    duplicate.push_str(&single_map_entry(0.0, 0.0, None, None));
    let bad_duplicate = map_fixture(Some(&duplicate));
    assert_eq!(
        rejection(bad_duplicate.path()).rule(),
        RuleId::InvalidMapPosition
    );

    // Non-finite coordinate -> invalid-map-position.
    let bad_nan = map_fixture(Some(
        "[[map.cities]]\ncity = \"superflat-city\"\nxMeters = nan\nyMeters = 0.0\n",
    ));
    assert_eq!(rejection(bad_nan.path()).rule(), RuleId::InvalidMapPosition);

    // Box width larger than the region -> invalid-map-box.
    let bad_box = map_fixture(Some(&single_map_entry(0.0, 0.0, Some(16384.0), None)));
    assert_eq!(rejection(bad_box.path()).rule(), RuleId::InvalidMapBox);

    // Box extending outside the region -> map-position-out-of-bounds.
    let bad_bounds = map_fixture(Some(&single_map_entry(4096.0, 0.0, None, None)));
    assert_eq!(
        rejection(bad_bounds.path()).rule(),
        RuleId::MapPositionOutOfBounds
    );

    // Missing `[map]` entry for a city: build a [map] with only an unknown city -> invalid-map-position
    // (already covered) and a 2-city region where one city is mapped -> missing city is reported.
    let dir = valid_mod();
    let root = dir.path();
    let small_city = city_toml(CITY)
        .replace("widthMeters = 8192", "widthMeters = 2048")
        .replace("heightMeters = 8192", "heightMeters = 2048");
    let second = small_city.replace(CITY, "second-city");
    let region_text = map_region_text(&single_map_entry(-1024.0, 0.0, None, None));
    write_region(root, REGION, &region_text, CITY, &small_city);
    write(
        root,
        &format!("regions/{REGION}/cities/second-city/city.toml"),
        second.as_bytes(),
    );
    let dir = tempfile::tempdir().expect("temp dir");
    // Rebuild in the new temp dir to keep the fixture self-contained.
    let root = dir.path();
    write(root, "mod.toml", manifest(&[REGION]).as_bytes());
    write_region(root, REGION, &region_text, CITY, &small_city);
    write(
        root,
        &format!("regions/{REGION}/cities/second-city/city.toml"),
        second.as_bytes(),
    );
    assert_eq!(rejection(root).rule(), RuleId::InvalidMapPosition);
    let _ = fs::metadata(root);
}

#[test]
fn multi_city_city_list_payload_aligns_one_entry_per_city() {
    let retail = simoder_mods::schema4::RetailTemplate::for_region(REGION);
    let positions = [
        (1026_u32, 0xE11F_2425_u32, [-1024.0_f32, 0.0_f32]),
        (1027, 0x6BEC_5DFF, [1024.0, 0.0]),
    ];
    let payload = city_list_payload_for_cities(&retail, &positions);
    let single = city_list_payload(&retail, 1026, 0xE11F_2425);
    assert!(
        payload.len() > single.len(),
        "two-city city list carries two array items"
    );
    assert_eq!(
        payload,
        city_list_payload_for_cities(&retail, &positions),
        "deterministic"
    );
    // Distinct positions yield distinct payloads (the Vector2 array is really written).
    let shifted = [
        (1026_u32, 0xE11F_2425_u32, [0.0_f32, 0.0_f32]),
        (1027, 0x6BEC_5DFF, [0.0, 0.0]),
    ];
    assert_ne!(payload, city_list_payload_for_cities(&retail, &shifted));
}

/// Exact legacy metadata JSON extracted from `simoder.superflat-region/assets/superflat.package`
/// (`0A98EAF0:77FA899E:4529F96F`, 406 B, stored plain in the legacy DBPF v3 package).
const LEGACY_SUPERFLAT_METADATA: &str = r#"{"boxes":[{"isClaimed":"false","isFriend":"false","isTutorial":"false","x":0,"y":0}],"height":4,"key":"2012907934","localizedName":"OpenSCPHalfCoast","map":{"cities":[{"uid":"1026","x":0,"y":0,"z":-870}],"greatWorks":[]},"name":"OpenSCPHalfCoast","postcard":"http://s3.amazonaws.com/sc-euwest1-prod-global/images/region_templates/missing_region_template.png","priority_order":1,"status":"ACTIVE","width":4}"#;

#[test]
fn migrated_superflat_declaration_mirrors_the_retail_template_shape() {
    let _ = common::game_data::ensure_game_data();
    // Build a mod whose region is named like the legacy template (`OpenSCPHalfCoast`), no [map].
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    let region = "OpenSCPHalfCoast";
    let city = "legacy-city";
    write(root, "mod.toml", manifest(&[region]).as_bytes());
    write_region(root, region, &region_toml(region), city, &city_toml(city));
    let png = grayscale16_png(1, 1);
    for image in [
        "images/icon.png",
        "images/thumb.png",
        "images/map.png",
        "images/city.png",
    ] {
        write(root, image, &png);
    }
    write_region_terrain(root, region);
    let region_source = only_region(root);
    let plan = plan_region(root, &region_source).expect("plan builds");
    let declaration: serde_json::Value =
        serde_json::from_slice(entry(&plan, "region.declaration")).expect("declaration JSON");
    let legacy: serde_json::Value =
        serde_json::from_str(LEGACY_SUPERFLAT_METADATA).expect("legacy JSON");

    // Mirrored retail fields: boxes, height/width grid cells, postcard, status, map city x/y/z,
    // greatWorks, name/localizedName.
    assert_eq!(declaration["boxes"], legacy["boxes"]);
    assert_eq!(declaration["height"], legacy["height"]);
    assert_eq!(declaration["width"], legacy["width"]);
    assert_eq!(declaration["postcard"], legacy["postcard"]);
    assert_eq!(declaration["status"], legacy["status"]);
    assert_eq!(
        declaration["map"]["cities"][0]["x"],
        legacy["map"]["cities"][0]["x"]
    );
    assert_eq!(
        declaration["map"]["cities"][0]["y"],
        legacy["map"]["cities"][0]["y"]
    );
    // - `map.cities[].z` is the per-city derived terrain anchor (zero region terrain -> -1024),
    //   replacing the legacy retail constant -870:
    assert_eq!(declaration["map"]["cities"][0]["z"], -1024.0);
    assert_eq!(legacy["map"]["cities"][0]["z"], -870);
    assert_eq!(
        declaration["map"]["greatWorks"],
        legacy["map"]["greatWorks"]
    );
    assert_eq!(declaration["name"], legacy["name"]);
    assert_eq!(declaration["localizedName"], legacy["localizedName"]);

    // Identity-derived fields (documented deviations from the legacy clone):
    // - key = catalog group of the declared template (`fnv1("{slug}_template_resources")`), which
    //   is the `0A98EAF0:<catalog>:4529F96F` metadata group (legacy shipped key 2012907934);
    let retail = simoder_mods::schema4::RetailTemplate::for_region(region);
    assert_eq!(declaration["key"], retail.catalog_group().to_string());
    assert_eq!(
        retail.catalog_group().to_string(),
        declaration["key"].as_str().unwrap()
    );
    // - city uid is the canonical structural/fresh-city uid (`REGION_VIEW_BOX_UID_BASE` = 1026 for
    //   the first city). The legacy clone also used the retail first box uid 1026, so the value
    //   now intentionally coincides with it instead of using the old high Simoder base;
    assert_eq!(
        declaration["map"]["cities"][0]["uid"],
        STRUCTURAL_CITY_UID.to_string()
    );
    assert_eq!(
        declaration["map"]["cities"][0]["uid"], legacy["map"]["cities"][0]["uid"],
        "default low box uids match the retail/legacy first-city uid convention"
    );
    // - priority_order is 15 (after retail rows 1..14; the legacy clone used 1).
    assert_eq!(legacy["priority_order"], 1);
    assert_eq!(declaration["priority_order"], 15);
    // Simoder fields are kept alongside the retail shape.
    assert_eq!(declaration["schema"], "simoder.region.declaration.v1");
    assert_eq!(declaration["widthMeters"], 8192);
    assert_eq!(declaration["heightMeters"], 8192);
    assert_eq!(declaration["levelNameKey"], format!("region.{region}.name"));
    assert_eq!(
        declaration["levelDescriptionKey"],
        format!("region.{region}.description")
    );
    assert!(declaration["imageSlots"].is_object());
    assert!(declaration.get("mapGeometry").is_none());
}
