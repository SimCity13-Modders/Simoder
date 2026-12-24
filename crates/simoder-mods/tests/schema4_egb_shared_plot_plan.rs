#![forbid(unsafe_code)]

//! Shared-plot plan hook + Confluence declaration tests (EGB removal).
//!
//! CI runs the **tracked** Confluence-5 declaration fixture
//! (`tests/fixtures/shared_plot/confluence-shared-plot.toml`, 157 records in 158 slots) through
//! the shipped parser, plan hook (`shared_plot_descriptor`) and shared-plot builder, and compares
//! the resulting table against the tracked `confluence-shared-plot-manifest.json` (slot, family,
//! uid, placement, rotation, flags, control words, connections and builder-generated bins; bins
//! for the four EP1-template-backed families are excluded because they come from the installed
//! game data, not the declaration). Both fixtures contain no EA unit-record bytes.
//!
//! The retail-extract converter test is `#[ignore]`d: it needs the local, gitignored retail
//! extract and fails
//! (never silently passes) when run without it. With `SIMODER_WRITE_SHARED_PLOT_FIXTURE=1` it
//! regenerates both tracked fixtures from the extract; otherwise it asserts the tracked fixtures
//! still match retail 69 and the extract conversion.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use common::game_data::ensure_game_data;
use common::schema4;
use common::shared_plot_extract::{
    CITY_UIDS, canonical_city_contexts, canonical_great_work, shared_plot_toml_from_retail_extract,
};
use serde_json::{Value, json};
use simoder_mods::schema4::{
    EntryRole, RuleId, SHARED_PLOT_ANCHOR_ID, SparseUnitTable, gunzip_state, load_region_mod,
    parse_shared_plot_document, plan_region, shared_plot_descriptor, shared_plot_region_unit_table,
};

/// Environment override for the local-only retail extract fixture (never committed).
const FIXTURE_ENV: &str = "SIMODER_SHARED_PLOT_FIXTURE";
const TRACKED_DIR: &str = "tests/fixtures/shared_plot";
const TRACKED_TOML: &str = "confluence-shared-plot.toml";
const TRACKED_MANIFEST: &str = "confluence-shared-plot-manifest.json";

fn fixture_path() -> PathBuf {
    match std::env::var_os(FIXTURE_ENV) {
        Some(value) => PathBuf::from(value),
        None => PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/local-only/confluence-retail69-extracted.json"),
    }
}

fn tracked_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(TRACKED_DIR)
        .join(name)
}

fn normalize_text(text: &str) -> String {
    text.replace("\r\n", "\n").trim().to_string()
}

/// The four families whose bin tables come from installed EP1 game data (or the capture seam),
/// not from the declaration: `7C69400A`, `0EAA3965`, pair `98222E38..3F`, `DA9FC2BA`.
fn template_backed(family: u32) -> bool {
    family == 0x7C69_400A
        || family == 0x0EAA_3965
        || family == 0xDA9F_C2BA
        || (0x9822_2E38..=0x9822_2E3F).contains(&family)
}

/// Deterministic EA-byte-free manifest of one synthesized shared-plot table.
fn manifest_value(table: &SparseUnitTable) -> Value {
    let records: Vec<Value> = table
        .slots
        .iter()
        .zip(&table.table.units)
        .map(|(slot, unit)| {
            let mut record = serde_json::Map::new();
            record.insert("slot".to_string(), json!(slot));
            record.insert("id".to_string(), json!(format!("0x{:08X}", unit.id)));
            record.insert("uid".to_string(), json!(unit.uid));
            record.insert("flags".to_string(), json!(unit.flags));
            record.insert("position".to_string(), json!(unit.position));
            record.insert("rotation".to_string(), json!(unit.rotation));
            record.insert("control16".to_string(), json!(unit.control16));
            record.insert("connections".to_string(), json!(unit.connections));
            if !template_backed(unit.id) {
                let bins: Vec<Value> = unit
                    .bins
                    .iter()
                    .map(|(key, value)| json!([format!("0x{key:08X}"), value]))
                    .collect();
                record.insert("bins".to_string(), Value::Array(bins));
            }
            Value::Object(record)
        })
        .collect();
    json!({
        "schema": "simoder.test.shared-plot-manifest.v1",
        "count": table.table.units.len(),
        "max_slots": table.max_slots,
        "next_uid": table.table.next_uid(),
        "records": records,
    })
}

fn tracked_declaration() -> simoder_mods::schema4::SharedPlotDeclaration {
    let path = tracked_path(TRACKED_TOML);
    let text = fs::read_to_string(&path).unwrap_or_else(|error| {
        panic!("tracked declaration {} unreadable: {error}", path.display())
    });
    parse_shared_plot_document(&text, &format!("{TRACKED_DIR}/{TRACKED_TOML}"))
        .expect("tracked declaration parses")
}

fn tracked_manifest_text() -> String {
    let path = tracked_path(TRACKED_MANIFEST);
    let text = fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("tracked manifest {} unreadable: {error}", path.display()));
    normalize_text(&text)
}

fn build_table(
    declaration: &simoder_mods::schema4::SharedPlotDeclaration,
) -> simoder_mods::schema4::SharedPlotDescriptor {
    shared_plot_descriptor(
        declaration,
        &canonical_city_contexts(),
        &canonical_great_work(),
    )
    .expect("descriptor")
}

fn hex_u32(value: &Value, what: &str) -> u32 {
    let text = value
        .as_str()
        .unwrap_or_else(|| panic!("{what}: not a string"));
    let digits = text.strip_prefix("0x").unwrap_or(text);
    u32::from_str_radix(digits, 16).unwrap_or_else(|_| panic!("{what}: bad hex '{text}'"))
}

fn vec3(value: &Value, what: &str) -> [f32; 3] {
    let items = value
        .as_array()
        .unwrap_or_else(|| panic!("{what}: not an array"));
    assert_eq!(items.len(), 3, "{what}");
    [
        items[0].as_f64().unwrap() as f32,
        items[1].as_f64().unwrap() as f32,
        items[2].as_f64().unwrap() as f32,
    ]
}

fn vec9(value: &Value, what: &str) -> [f32; 9] {
    let items = value
        .as_array()
        .unwrap_or_else(|| panic!("{what}: not an array"));
    assert_eq!(items.len(), 9, "{what}");
    let mut out = [0.0_f32; 9];
    for (index, item) in items.iter().enumerate() {
        out[index] = item.as_f64().unwrap() as f32;
    }
    out
}

fn close(actual: f32, expected: f32, what: &str) {
    assert!(
        (actual - expected).abs() <= 2e-3,
        "{what}: synthesized {actual} != retail {expected}"
    );
}

fn close3(actual: [f32; 3], expected: [f32; 3], what: &str) {
    for axis in 0..3 {
        close(actual[axis], expected[axis], &format!("{what}[{axis}]"));
    }
}

fn close9(actual: [f32; 9], expected: [f32; 9], what: &str) {
    for index in 0..9 {
        assert!(
            (actual[index] - expected[index]).abs() <= 2e-3,
            "{what}[{index}]: synthesized {} != retail {}",
            actual[index],
            expected[index]
        );
    }
}

/// CI parity test: tracked EA-byte-free declaration -> plan hook -> shared-plot builder -> tracked
/// 157-record manifest. Runs without the ignored retail extract and without expecting a
/// particular EP1 bin table (template-backed bins are manifest-excluded).
#[test]
fn tracked_confluence_shared_plot_declaration_matches_manifest() {
    ensure_game_data();
    let declaration = tracked_declaration();
    assert_eq!(declaration.cities.len(), 5);
    assert_eq!(declaration.great_works.len(), 1);
    assert_eq!(declaration.great_works[0].id, "gw1");
    assert_eq!(declaration.pairs.len(), 20);
    assert_eq!(
        declaration.road_aux_tail,
        [
            [-3725.9932, -2066.7197, -858.8725],
            [-3526.0, -2066.72, -858.7787],
        ]
    );
    let descriptor = build_table(&declaration);
    // Pair-marker Z is carried per ordered pair: retail 69 has 230.0, 231.5 and 243.5 m.
    let mut pair_z: Vec<f32> = descriptor.pairs.iter().map(|pair| pair.pair_z).collect();
    pair_z.sort_by(|left, right| left.partial_cmp(right).unwrap());
    close(pair_z[0], 230.0, "pair z min");
    close(pair_z[11], 230.0, "pair z 230 group");
    close(pair_z[12], 231.5, "pair z 231.5 group");
    close(pair_z[15], 231.5, "pair z 231.5 group end");
    close(pair_z[16], 243.5, "pair z 243.5 group");
    close(pair_z[19], 243.5, "pair z max");
    let table = shared_plot_region_unit_table(&descriptor).expect("shared-plot table");
    let encoded = table.encode();
    let read_u32 =
        |offset: usize| u32::from_be_bytes(encoded[offset..offset + 4].try_into().unwrap());
    assert_eq!(read_u32(0), 157, "record count");
    assert_eq!(read_u32(4), 158, "max_slots");
    assert_eq!(read_u32(8), 13, "unit-table version");
    assert_eq!(table.table.next_uid(), 1183, "next_uid");
    let (parsed, consumed) = SparseUnitTable::parse_prefix(&encoded).expect("round-trip parse");
    assert_eq!(consumed, encoded.len());
    assert_eq!(parsed, table);
    // Eight pair markers touch the -855 m anchor of city 1030 and carry 231.5/243.5 m.
    let non_230 = table
        .table
        .units
        .iter()
        .filter(|unit| {
            (0x9822_2E38..=0x9822_2E3F).contains(&unit.id)
                && (unit.position[2] - 230.0).abs() > 1e-3
        })
        .count();
    assert_eq!(non_230, 8, "pair markers with non-230 m retail Z");
    assert_eq!(
        normalize_text(
            &serde_json::to_string_pretty(&manifest_value(&table)).expect("manifest json")
        ),
        tracked_manifest_text(),
        "tracked manifest drifted"
    );
}

/// Local retail-parity test (NOT_RUN in CI): requires the gitignored retail extract. Never
/// silently skips: when run without the extract it fails with the exact path. With
/// `SIMODER_WRITE_SHARED_PLOT_FIXTURE=1` it regenerates the tracked TOML + manifest.
#[test]
#[ignore = "requires a local retail extract configured through SIMODER_SHARED_PLOT_FIXTURE (not committed; ignored in CI)"]
fn retail_extract_converts_to_tracked_declaration_and_matches_retail_69() {
    let path = fixture_path();
    assert!(
        path.is_file(),
        "retail extract fixture missing at {}; run with SIMODER_WRITE_SHARED_PLOT_FIXTURE=1 on a machine with the local extract (this test is ignored by default and NOT_RUN in CI)",
        path.display()
    );
    ensure_game_data();
    let extract: Value = serde_json::from_str(&fs::read_to_string(&path).expect("fixture read"))
        .expect("fixture json");
    let names: BTreeMap<u32, String> = CITY_UIDS
        .iter()
        .map(|uid| (*uid, format!("city-{uid}")))
        .collect();
    let toml = shared_plot_toml_from_retail_extract(&extract, &names, "gw1").expect("converter");
    let declaration = parse_shared_plot_document(&toml, "shared-plot.toml").expect("declaration");
    let descriptor = build_table(&declaration);
    // Pair-marker Z matches the retail extract for every ordered pair (230.0 / 231.5 / 243.5).
    for retail_pair in extract["pairs"]["ordered_pairs"]
        .as_array()
        .expect("ordered pairs")
    {
        let from = retail_pair["from_city_uid"].as_u64().unwrap() as u32;
        let to = retail_pair["to_city_uid"].as_u64().unwrap() as u32;
        let expected_z = vec3(
            &retail_pair["pair_marker"]["position"],
            "pair marker position",
        )[2];
        let pair = descriptor
            .pairs
            .iter()
            .find(|pair| CITY_UIDS[pair.from_city] == from && CITY_UIDS[pair.to_city] == to)
            .unwrap_or_else(|| panic!("pair {from}->{to} missing from descriptor"));
        close(
            pair.pair_z,
            expected_z,
            &format!("pair {from}->{to} pair_z"),
        );
    }
    let table = shared_plot_region_unit_table(&descriptor).expect("shared-plot table");
    // Structural parity with retail 69 (all 157 records, including pair-marker Z).
    let retail_units = extract["region_state"]["units"]
        .as_array()
        .expect("retail units");
    assert_eq!(retail_units.len(), 157);
    for retail in retail_units {
        let slot = retail["slot"].as_u64().unwrap() as u32;
        let index = table
            .slot_index(slot)
            .unwrap_or_else(|| panic!("slot {slot} missing from synthesized table"));
        let unit = &table.table.units[index];
        let family = hex_u32(&retail["id"], "retail unit id");
        assert_eq!(unit.id, family, "slot {slot} family");
        assert_eq!(
            unit.uid,
            retail["uid"].as_u64().unwrap() as u32,
            "slot {slot} uid"
        );
        if let Some(flags) = retail.get("flags") {
            assert_eq!(
                u64::from(unit.flags),
                flags.as_u64().unwrap(),
                "slot {slot} flags"
            );
        }
        close3(
            unit.position,
            vec3(&retail["position"], "position"),
            &format!("slot {slot} position"),
        );
        close9(
            unit.rotation,
            vec9(&retail["rotation"], "rotation"),
            &format!("slot {slot} rotation"),
        );
        let expected_control: Vec<u32> = retail["control16"]
            .as_array()
            .expect("control16")
            .iter()
            .map(|value| hex_u32(value, "control16"))
            .collect();
        assert_eq!(
            unit.control16.to_vec(),
            expected_control,
            "slot {slot} control16"
        );
        let expected_connections: Vec<u32> = retail["connections"]
            .as_array()
            .expect("connections")
            .iter()
            .map(|value| value.as_u64().unwrap() as u32)
            .collect();
        assert_eq!(
            unit.connections, expected_connections,
            "slot {slot} connections"
        );
        if !template_backed(family) {
            let expected_bins: Vec<(u32, i32)> = retail["bins"]
                .as_array()
                .expect("bins")
                .iter()
                .map(|bin| (hex_u32(&bin[0], "bin key"), bin[1].as_i64().unwrap() as i32))
                .collect();
            assert_eq!(unit.bins, expected_bins, "slot {slot} bins");
        }
    }
    let manifest = manifest_value(&table);
    if std::env::var_os("SIMODER_WRITE_SHARED_PLOT_FIXTURE").is_some() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join(TRACKED_DIR);
        fs::create_dir_all(&dir).expect("fixture dir");
        fs::write(dir.join(TRACKED_TOML), format!("{}\n", toml.trim_end()))
            .expect("write toml fixture");
        fs::write(
            dir.join(TRACKED_MANIFEST),
            format!(
                "{}\n",
                serde_json::to_string_pretty(&manifest).expect("manifest json")
            ),
        )
        .expect("write manifest fixture");
        return;
    }
    let tracked = tracked_path(TRACKED_TOML);
    let tracked_text = fs::read_to_string(&tracked).unwrap_or_else(|error| {
        panic!(
            "tracked declaration {} unreadable: {error}",
            tracked.display()
        )
    });
    assert_eq!(
        normalize_text(&tracked_text),
        normalize_text(&toml),
        "tracked {} drifted from the retail extract; regenerate with SIMODER_WRITE_SHARED_PLOT_FIXTURE=1",
        tracked.display()
    );
    assert_eq!(
        tracked_manifest_text(),
        normalize_text(&serde_json::to_string_pretty(&manifest).expect("manifest json")),
        "tracked manifest drifted from the retail extract; regenerate with SIMODER_WRITE_SHARED_PLOT_FIXTURE=1"
    );
}

#[test]
fn shared_plot_document_must_match_the_region() {
    // A valid mod with no [map] rejects a shared-plot declaration with InvalidSharedPlot.
    let dir = schema4::valid_mod();
    let declaration = [
        "roadAuxTail = [[0.0, 0.0, 0.0], [10.0, 0.0, 0.0]]",
        "",
        "[[cities]]",
        "city = \"superflat-city\"",
        "anchorZ = -870.0",
        "routeControllerZ = -66.875",
        "active = true",
        "approaches = []",
        "junctions = []",
        "",
        "[[greatWorks]]",
        "id = \"gw1\"",
        "zMeters = -646.0",
        "rotation = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]",
        "accessPosition = [0.0, 0.0, -646.0]",
        "accessRotation = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]",
        "componentCities = [\"superflat-city\"]",
        "",
    ]
    .join("\n");
    schema4::write(
        dir.path(),
        "regions/superflat/shared-plot.toml",
        declaration.as_bytes(),
    );
    let loaded = load_region_mod(dir.path()).expect("mod loads");
    let rejection = loaded
        .rejections()
        .next()
        .expect("shared-plot without [map] must reject");
    assert_eq!(
        rejection.rule(),
        RuleId::InvalidSharedPlot,
        "message: {} ({})",
        rejection.message(),
        rejection.location()
    );
    assert!(
        rejection.message().contains("requires [map]"),
        "unexpected message: {}",
        rejection.message()
    );
}

/// A declaration bound to a valid region (map + Great Work) but without `routes.toml` is rejected
/// at validation as `InvalidSharedPlot` at `regions/<r>/shared-plot.toml:routes`, not only later
/// at synthesis (the plan check stays as a backstop).
#[test]
fn shared_plot_without_routes_is_rejected_at_validation() {
    let root = tempfile::tempdir().expect("temp dir");
    let mod_root = schema4::write_complete_mod(root.path(), "plot-town-mod", &["plot-town"]);
    write_plot_town_region(&mod_root, false);
    schema4::write(
        &mod_root,
        "regions/plot-town/shared-plot.toml",
        plot_town_shared_plot().as_bytes(),
    );
    let loaded = load_region_mod(&mod_root).expect("mod loads");
    let rejection = loaded
        .rejections()
        .next()
        .expect("shared-plot without routes.toml must reject at validation");
    assert_eq!(rejection.rule(), RuleId::InvalidSharedPlot);
    assert_eq!(
        rejection.location(),
        "regions/plot-town/shared-plot.toml:routes"
    );
    assert!(
        rejection.message().contains("routes.toml"),
        "unexpected message: {}",
        rejection.message()
    );
}

#[test]
fn shared_plot_document_rejects_inconsistent_self_content() {
    let base = [
        "roadAuxTail = [[0.0, 0.0, 0.0], [10.0, 0.0, 0.0]]",
        "",
        "[[cities]]",
        "city = \"a\"",
        "anchorZ = -870.0",
        "routeControllerZ = -66.875",
        "active = false",
        "approaches = []",
        "junctions = []",
        "",
        "[[cities]]",
        "city = \"b\"",
        "anchorZ = -870.0",
        "routeControllerZ = -66.875",
        "active = false",
        "approaches = []",
        "junctions = []",
        "",
        "[[greatWorks]]",
        "id = \"gw1\"",
        "zMeters = -646.0",
        "rotation = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]",
        "accessPosition = [0.0, 0.0, -646.0]",
        "accessRotation = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]",
        "componentCities = [\"a\", \"b\"]",
        "",
    ];
    // Unknown field -> strict parse rejection.
    let mut with_unknown = base.to_vec();
    with_unknown.push("unknownKey = 1");
    let error = parse_shared_plot_document(&with_unknown.join("\n"), "shared-plot.toml")
        .expect_err("unknown field must reject");
    assert_eq!(error.rule(), RuleId::UnknownField);
    // Omitted pairZ defaults to 230.0.
    let pair_lines = |extra: &[&str]| -> Vec<String> {
        let mut lines: Vec<String> = base.iter().map(|line| (*line).to_string()).collect();
        lines.extend(
            [
                "[[pairs]]",
                "from = \"a\"",
                "to = \"b\"",
                "tradeFamily = 1",
                "marker1 = { position = [0.0, 0.0, 0.0], rotation = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0], controlWord1 = 1 }",
                "marker2 = { position = [0.0, 0.0, 0.0], rotation = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0], controlWord1 = 1 }",
                "marker3 = { position = [0.0, 0.0, 0.0], rotation = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0], controlWord1 = 1 }",
                "shadowControlWord1 = 1",
            ]
            .into_iter()
            .map(str::to_string),
        );
        lines.extend(extra.iter().map(|line| (*line).to_string()));
        lines
    };
    let parsed = parse_shared_plot_document(&pair_lines(&[]).join("\n"), "shared-plot.toml")
        .expect("pair without pairZ uses the default");
    assert_eq!(parsed.pairs[0].pair_z, 230.0);
    // tradeFamily >= 8 -> InvalidSharedPlot.
    let with_family = pair_lines(&[])
        .join("\n")
        .replace("tradeFamily = 1", "tradeFamily = 8");
    let error = parse_shared_plot_document(&with_family, "shared-plot.toml")
        .expect_err("tradeFamily 8 must reject");
    assert_eq!(error.rule(), RuleId::InvalidSharedPlot);
    assert!(
        error.message().contains("tradeFamily"),
        "{}",
        error.message()
    );
    // Control words above the retail-observed 0x00..=0x70 range -> InvalidSharedPlot.
    let with_control = pair_lines(&[])
        .join("\n")
        .replace("controlWord1 = 1", "controlWord1 = 113");
    let error = parse_shared_plot_document(&with_control, "shared-plot.toml")
        .expect_err("controlWord1 0x71 must reject");
    assert_eq!(error.rule(), RuleId::InvalidSharedPlot);
    assert!(
        error.location().ends_with("pairs[0].marker1.controlWord1"),
        "unexpected location: {}",
        error.location()
    );
    assert!(error.message().contains("0x71"), "{}", error.message());
    let with_shadow = pair_lines(&[])
        .join("\n")
        .replace("shadowControlWord1 = 1", "shadowControlWord1 = 113");
    let error = parse_shared_plot_document(&with_shadow, "shared-plot.toml")
        .expect_err("shadowControlWord1 0x71 must reject");
    assert_eq!(error.rule(), RuleId::InvalidSharedPlot);
    assert!(
        error.location().ends_with("pairs[0].shadowControlWord1"),
        "unexpected location: {}",
        error.location()
    );
    // Non-finite pairZ -> InvalidSharedPlot.
    let with_nan = pair_lines(&["pairZ = nan"]).join("\n");
    let error = parse_shared_plot_document(&with_nan, "shared-plot.toml")
        .expect_err("pairZ nan must reject");
    assert_eq!(error.rule(), RuleId::InvalidSharedPlot);
    assert!(
        error.location().ends_with("pairs[0].pairZ"),
        "{}",
        error.location()
    );
}

fn plot_town_region_toml() -> String {
    format!(
        "{}[map]\n[[map.cities]]\ncity = \"plot-town-city\"\nxMeters = 0.0\nyMeters = 0.0\n\n[[map.greatWorks]]\nid = \"gw1\"\nxMeters = 3000.0\nyMeters = 0.0\nwidthMeters = 512\nheightMeters = 512\n",
        schema4::region_toml("plot-town")
    )
}

fn plot_town_routes_toml() -> &'static str {
    "[[roads]]\nid = \"main\"\nclass = \"highway\"\npoints = [[-4090.0, 0.0], [-2000.0, 0.0], [0.0, 0.0], [3000.0, 0.0], [4090.0, 0.0]]\n\n[[portals]]\ncity = \"plot-town-city\"\nxMeters = 0.0\nyMeters = 0.0\n"
}

fn plot_town_shared_plot() -> &'static str {
    "roadAuxTail = [[-3000.0, 0.0, -858.0], [3000.0, 0.0, -858.0]]\n\n[[cities]]\ncity = \"plot-town-city\"\nanchorZ = -870.0\nrouteControllerZ = -66.875\nactive = false\napproaches = [{ position = [0.0, 500.0, -846.0], rotation = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0] }]\njunctions = []\n\n[[greatWorks]]\nid = \"gw1\"\nzMeters = -646.0\nrotation = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]\naccessPosition = [3000.0, 0.0, -643.0]\naccessRotation = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]\ncomponentCities = [\"plot-town-city\"]\n"
}

fn write_plot_town_region(mod_root: &Path, with_routes: bool) {
    let city_toml = [
        "name = \"plot-town-city\"",
        "nameKey = \"city.plot-town-city.name\"",
        "descriptionKey = \"city.plot-town-city.description\"",
        "icon = \"images/city.png\"",
        "widthMeters = 4096",
        "heightMeters = 4096",
        "rasterWidth = 1024",
        "rasterHeight = 1024",
        "deposits = [\"city.deposits.coal\", \"city.deposits.ore\"]",
        "",
        "[rasters]",
        "\"deposits.ore\" = 1024",
        "",
    ]
    .join("\n");
    schema4::write(
        mod_root,
        "regions/plot-town/region.toml",
        plot_town_region_toml().as_bytes(),
    );
    schema4::write(
        mod_root,
        "regions/plot-town/cities/plot-town-city/city.toml",
        city_toml.as_bytes(),
    );
    if with_routes {
        schema4::write(
            mod_root,
            "regions/plot-town/routes.toml",
            plot_town_routes_toml().as_bytes(),
        );
    }
}

/// End-to-end plan hook: a 4 km city + Great Work with authored roads and a shared-plot
/// declaration synthesizes the region state's unit table from the shared-plot builder (anchor
/// `0x8C9C3F0F` present) instead of the legacy Caspiar R1 controller (`0xCF251A6B`).
#[test]
fn region_plan_replaces_region_units_with_declared_shared_plot() {
    ensure_game_data();
    let root = tempfile::tempdir().expect("temp dir");
    let mod_root = schema4::write_complete_mod(root.path(), "plot-town-mod", &["plot-town"]);
    write_plot_town_region(&mod_root, true);
    schema4::write(
        &mod_root,
        "regions/plot-town/shared-plot.toml",
        plot_town_shared_plot().as_bytes(),
    );
    let loaded = load_region_mod(&mod_root).expect("mod loads");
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
    assert_eq!(
        loaded.valid_regions().count(),
        1,
        "rejections: {rejections:?}"
    );
    let region = loaded.valid_regions().next().expect("valid region").clone();
    assert!(
        region.shared_plot.is_some(),
        "shared-plot declaration must bind"
    );
    let plan = plan_region(&mod_root, &region).expect("plan synthesizes");
    let entry = plan
        .entries
        .iter()
        .find(|entry| matches!(entry.role, EntryRole::RegionState))
        .expect("region state entry");
    let raw = gunzip_state(&entry.data).expect("region state gunzip");
    let anchor_bytes = SHARED_PLOT_ANCHOR_ID.to_be_bytes();
    assert!(
        raw.windows(4).any(|window| window == anchor_bytes),
        "region state is missing the shared-plot 8C9C3F0F anchor"
    );
    let legacy_r1 = 0xCF25_1A6Bu32.to_be_bytes();
    assert!(
        !raw.windows(4).any(|window| window == legacy_r1),
        "region state still carries the legacy R1 region controller"
    );
}
