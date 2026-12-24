#![forbid(unsafe_code)]

//! Plan-level EP1 Confluence city bootstrap tests: end-to-end EP1 seeding, fail-closed layout and
//! geometry checks, the non-Confluence shared-plot fallback, installed-mod validation and cost.

#[path = "../common/mod.rs"]
mod common;

use std::collections::BTreeSet;

use std::fs;

use std::path::{Path, PathBuf};

use common::game_data::{
    SYNTHETIC_CONFLUENCE_CITY_CENTERS, SYNTHETIC_CONFLUENCE_CITY_TIERS,
    SYNTHETIC_CONFLUENCE_GREAT_WORK, ensure_game_data, using_real_game_data,
};

use common::schema4::{
    REGION_TERRAIN_FIELD_PX, grayscale16_png, grayscale16_png_words, manifest, write as write_file,
    write_region_terrain_solid, write_region_terrain_words,
};

use simoder_mods::schema4::{
    EntryRole, HAS_COAL_BIN_ID, HAS_OIL_BIN_ID, HAS_ORE_BIN_ID, HAS_WATER_BIN_ID,
    SHARED_PLOT_ANCHOR_ID, SparseUnitTable, SynthesisBinding, SynthesisError,
    confluence_city_states, decode_pathset_prefix, decode_state_prefix, gunzip_state,
    load_region_mod, parse_shared_plot_document, plan_region,
};

const SIDE: u32 = 128;

fn record(table: &SparseUnitTable, id: u32) -> &simoder_mods::schema4::UnitRecord {
    table
        .table
        .units
        .iter()
        .find(|unit| unit.id == id)
        .unwrap_or_else(|| panic!("unit 0x{id:08X} missing"))
}

fn bin(unit: &simoder_mods::schema4::UnitRecord, key: u32) -> Option<i32> {
    unit.bins
        .iter()
        .find(|(bin_key, _)| *bin_key == key)
        .map(|(_, value)| *value)
}

fn map(maps: &[simoder_mods::schema4::StateMap], id: u32) -> &[i32] {
    &maps
        .iter()
        .find(|map| map.id == id)
        .unwrap_or_else(|| panic!("map 0x{id:08X} missing"))
        .values
}

fn tracked_shared_plot_text() -> String {
    let tracked = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/shared_plot/confluence-shared-plot.toml");
    fs::read_to_string(&tracked).expect("tracked Confluence shared-plot declaration")
}

/// Canonical Confluence destination hubs (department marker1 of every pair targeting the city).
fn canonical_hubs() -> [(f32, f32); 5] {
    let declaration = parse_shared_plot_document(
        &tracked_shared_plot_text(),
        "tests/fixtures/shared_plot/confluence-shared-plot.toml",
    )
    .expect("tracked declaration");
    let mut hubs = [(0.0_f32, 0.0_f32); 5];
    for (index, hub) in hubs.iter_mut().enumerate() {
        let name = format!("city-{}", 1026 + index);
        let pair = declaration
            .pairs
            .iter()
            .find(|pair| pair.to == name)
            .expect("pair targeting city");
        *hub = (pair.marker_1.position[0], pair.marker_1.position[1]);
    }
    hubs
}

/// Declared layout for the plan fixture: city centres, Great Work and route portal positions.
struct ConfluenceLayout {
    centers: [(f32, f32); 5],
    great_work: (f32, f32),
    portals: [(f32, f32); 5],
}

fn default_layout() -> ConfluenceLayout {
    ConfluenceLayout {
        centers: SYNTHETIC_CONFLUENCE_CITY_CENTERS,
        great_work: SYNTHETIC_CONFLUENCE_GREAT_WORK,
        portals: canonical_hubs(),
    }
}

/// Build a self-contained 5-city Confluence-shape mod (canonical centres, 2 km cities, uniform
/// 3000 region terrain, coal mask per city, one horizontal road per city through its portal,
/// tracked shared-plot declaration) for plan tests.
fn write_confluence_test_mod(root: &Path, layout: &ConfluenceLayout) -> PathBuf {
    let mod_root = root.join("confluence-test");
    write_file(
        &mod_root,
        "mod.toml",
        manifest(&["confluence-s4"]).as_bytes(),
    );
    let png = grayscale16_png(1, 1);
    for image in [
        "images/icon.png",
        "images/thumb.png",
        "images/map.png",
        "images/city.png",
    ] {
        write_file(&mod_root, image, &png);
    }
    let mut region = String::from(
        "name = \"confluence-s4\"\n\
         levelNameKey = \"region.confluence-s4.name\"\n\
         levelDescriptionKey = \"region.confluence-s4.description\"\n\
         icon = \"images/icon.png\"\n\
         widthMeters = 8192\n\
         heightMeters = 8192\n\n\
         [imageSlots]\n\
         \"ui.thumb\" = \"images/thumb.png\"\n\
         \"ui.isometricMap\" = \"images/map.png\"\n\n\
         [map]\n",
    );
    for (index, (x, y)) in layout.centers.iter().enumerate() {
        region.push_str(&format!(
            "[[map.cities]]\ncity = \"city-{}\"\nxMeters = {x}\nyMeters = {y}\n",
            1026 + index
        ));
    }
    region.push_str(&format!(
        "[[map.greatWorks]]\nid = \"gw1\"\nname = \"Region_GreatWorks_Empty\"\n\
         widthMeters = 1024\nheightMeters = 1024\nxMeters = {}\nyMeters = {}\n",
        layout.great_work.0, layout.great_work.1
    ));
    write_file(
        &mod_root,
        "regions/confluence-s4/region.toml",
        region.as_bytes(),
    );
    let coal = vec![20_000_u16; 1024 * 1024];
    let coal_png = grayscale16_png_words(1024, 1024, &coal);
    write_region_terrain_solid(&mod_root, "confluence-s4", 3000);
    let mut routes = String::new();
    for (index, &(portal_x, portal_y)) in layout.portals.iter().enumerate() {
        let city = format!("city-{}", 1026 + index);
        let dir = format!("regions/confluence-s4/cities/{city}");
        let city_toml = format!(
            "name = \"{city}\"\nnameKey = \"city.confluence-s4-{city}.name\"\n\
             descriptionKey = \"city.confluence-s4-{city}.description\"\n\
             widthMeters = 2048\nheightMeters = 2048\nrasterWidth = 1024\nrasterHeight = 1024\n\
             deposits = [\"city.deposits.coal\"]\n"
        );
        write_file(&mod_root, &format!("{dir}/city.toml"), city_toml.as_bytes());
        write_file(&mod_root, &format!("{dir}/masks/coal.png"), &coal_png);
        let left = (portal_x - 2500.0).max(-4000.0);
        let right = (portal_x + 2500.0).min(4000.0);
        routes.push_str(&format!(
            "[[roads]]\nid = \"r{index}\"\nclass = \"highway\"\npoints = [[{left}, {portal_y}], [{portal_x}, {portal_y}], [{right}, {portal_y}]]\n\n\
             [[portals]]\ncity = \"{city}\"\nxMeters = {portal_x}\nyMeters = {portal_y}\n\n"
        ));
    }
    write_file(
        &mod_root,
        "regions/confluence-s4/routes.toml",
        routes.as_bytes(),
    );
    write_file(
        &mod_root,
        "regions/confluence-s4/shared-plot.toml",
        tracked_shared_plot_text().replace("\r\n", "\n").as_bytes(),
    );
    mod_root
}

/// Replace one literal in a fixture file, asserting the source text exists.
fn replace_in_file(path: &Path, old: &str, new: &str) {
    let text =
        fs::read_to_string(path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    assert!(
        text.contains(old),
        "fixture {} lacks {old:?}",
        path.display()
    );
    fs::write(path, text.replacen(old, new, 1)).expect("write edited fixture");
}

fn load_plan(root: &Path) -> Result<simoder_mods::schema4::SynthesisPlan, SynthesisError> {
    let loaded = load_region_mod(root).expect("fixture mod loads");
    let rejections: Vec<String> = loaded
        .rejections()
        .map(|r| format!("{} at {}: {}", r.rule(), r.location(), r.message()))
        .collect();
    assert!(rejections.is_empty(), "fixture rejections: {rejections:?}");
    let region = loaded.valid_regions().next().expect("valid region").clone();
    plan_region(root, &region)
}

fn expect_ep1_bootstrap_error(
    result: Result<simoder_mods::schema4::SynthesisPlan, SynthesisError>,
    needles: &[&str],
) -> String {
    match result {
        Err(SynthesisError::Ep1CityBootstrap(message)) => {
            for needle in needles {
                assert!(
                    message.contains(needle),
                    "EP1 bootstrap diagnostic {message:?} lacks {needle:?}"
                );
            }
            message
        }
        Err(other) => panic!("expected Ep1CityBootstrap, got {other}"),
        Ok(_) => panic!("expected Ep1CityBootstrap failure, but planning succeeded"),
    }
}

/// Assert a Confluence plan's city states and region anchors use the EP1 bootstrap content.
fn assert_confluence_plan_uses_ep1(
    plan: &simoder_mods::schema4::SynthesisPlan,
    region: &simoder_mods::schema4::RegionSource,
    binding: &SynthesisBinding,
    states: &[simoder_mods::schema4::Ep1CityState],
    retail_counts: bool,
) {
    let expected_units: BTreeSet<usize> = states
        .iter()
        .map(|state| state.table.table.units.len())
        .collect();
    let expected_paths: BTreeSet<usize> = states
        .iter()
        .map(|state| {
            decode_pathset_prefix(&state.path_set)
                .expect("bootstrap path set")
                .0
                .paths
                .len()
        })
        .collect();
    let mut cities = 0;
    for entry in &plan.entries {
        if entry.role() != "city.egb" {
            continue;
        }
        let city = entry.city().expect("city state names its city");
        let index = region
            .cities
            .iter()
            .position(|candidate| candidate.name == city)
            .unwrap_or_else(|| panic!("unknown city {city}"));
        let raw = gunzip_state(&entry.data).expect("city state gzip");
        let (header, maps, tail) = decode_state_prefix(&raw).expect("city state prefix");
        assert_eq!(
            header.environment, binding.cities[index].environment,
            "{city} env"
        );
        assert_eq!(maps.len(), 33);
        assert!(maps.iter().all(|map| map.side == SIDE), "{city} maps side");
        let (table, table_len) = SparseUnitTable::parse_prefix(&raw[tail..]).expect("units");
        let units = table.table.units.len();
        assert!(
            expected_units.contains(&units),
            "{city} EP1 unit count {units}"
        );
        if retail_counts {
            assert!(
                (37..=38).contains(&units),
                "{city} retail bootstrap unit count {units}"
            );
        }
        assert_eq!(header.next_uid, table.table.next_uid(), "{city} next_uid");
        let (path_set, path_len) = decode_pathset_prefix(&raw[tail + table_len..]).expect("paths");
        assert!(
            expected_paths.contains(&path_set.paths.len()),
            "{city} EP1 path count"
        );
        if retail_counts {
            assert!(
                (72..=74).contains(&path_set.paths.len()),
                "{city} retail bootstrap path count"
            );
        }
        let zones = &raw[tail + table_len + path_len..];
        assert_eq!(zones.len(), 21_404, "{city} retail zones length");
        let expected_center = region
            .map
            .as_ref()
            .and_then(|map| {
                map.cities
                    .iter()
                    .find(|entry| entry.city == city)
                    .map(|entry| [entry.x_meters as f32, entry.y_meters as f32])
            })
            .unwrap_or([0.0, 0.0]);
        let data_view = record(&table, simoder_mods::schema4::DATA_VIEW_ID);
        assert_eq!(
            (data_view.position[0], data_view.position[1]),
            (expected_center[0], expected_center[1]),
            "{city} data view centre"
        );
        cities += 1;
    }
    assert_eq!(cities, 5, "five Confluence city states");
    let region_state = plan
        .entries
        .iter()
        .find(|entry| matches!(entry.role, EntryRole::RegionState))
        .expect("region state");
    let raw = gunzip_state(&region_state.data).expect("region state gzip");
    let (_, _, tail) = decode_state_prefix(&raw).expect("region state prefix");
    let (table, _) = SparseUnitTable::parse_prefix(&raw[tail..]).expect("region units");
    let anchors: Vec<_> = table
        .table
        .units
        .iter()
        .filter(|unit| unit.id == SHARED_PLOT_ANCHOR_ID)
        .collect();
    assert_eq!(anchors.len(), 5, "five shared-plot anchors");
    for (index, city) in region.cities.iter().enumerate() {
        let anchor = anchors
            .iter()
            .find(|unit| unit.uid == binding.cities[index].city_uid)
            .unwrap_or_else(|| panic!("anchor for {} missing", city.name));
        let number = city
            .name
            .trim_start_matches("city-")
            .parse::<usize>()
            .unwrap_or_else(|_| panic!("city name {} does not carry its retail number", city.name));
        let (coal, ore, oil, water) = SYNTHETIC_CONFLUENCE_CITY_TIERS[number - 1026];
        assert_eq!(
            bin(anchor, HAS_COAL_BIN_ID),
            Some(i32::from(coal)),
            "{} coal",
            city.name
        );
        assert_eq!(
            bin(anchor, HAS_ORE_BIN_ID),
            Some(i32::from(ore)),
            "{} ore",
            city.name
        );
        assert_eq!(
            bin(anchor, HAS_OIL_BIN_ID),
            Some(i32::from(oil)),
            "{} oil",
            city.name
        );
        assert_eq!(
            bin(anchor, HAS_WATER_BIN_ID),
            Some(i32::from(water)),
            "{} water",
            city.name
        );
    }
}

/// Build the tracked shared-plot declaration without one city (drop its city block, pairs and
/// Great-Work component entry) for a non-Confluence shared-plot fallback fixture.
fn shared_plot_without_city(text: &str, omitted: &str) -> String {
    let text = text.replace("\r\n", "\n");
    let mut prefix: Vec<String> = Vec::new();
    let mut blocks: Vec<(String, Vec<String>)> = Vec::new();
    for line in text.lines() {
        if line.starts_with("[[") && line.ends_with("]]") {
            blocks.push((line.to_string(), vec![line.to_string()]));
        } else if let Some((_, block)) = blocks.last_mut() {
            block.push(line.to_string());
        } else {
            prefix.push(line.to_string());
        }
    }
    let omitted_city = format!("city = \"{omitted}\"");
    let omitted_from = format!("from = \"{omitted}\"");
    let omitted_to = format!("to = \"{omitted}\"");
    let mut pieces: Vec<String> = Vec::new();
    let prefix_text = prefix.join("\n");
    if !prefix_text.trim().is_empty() {
        pieces.push(prefix_text);
    }
    for (kind, block) in blocks {
        let omit = match kind.as_str() {
            "[[cities]]" => block.iter().any(|line| line == &omitted_city),
            "[[pairs]]" => block
                .iter()
                .any(|line| line == &omitted_from || line == &omitted_to),
            _ => false,
        };
        if omit {
            continue;
        }
        let mut block_text = block.join("\n");
        if kind == "[[greatWorks]]" {
            block_text = block_text.replace(&format!(", \"{omitted}\""), "");
        }
        pieces.push(block_text);
    }
    let mut joined = pieces.join("\n\n");
    joined.push('\n');
    joined
}

/// Copy a mod tree into `target` (regular files and directories only).
fn copy_tree(source: &Path, target: &Path) {
    fs::create_dir_all(target).expect("create copy dir");
    for entry in fs::read_dir(source).expect("read source dir").flatten() {
        let from = entry.path();
        let to = target.join(entry.file_name());
        if from.is_dir() {
            copy_tree(&from, &to);
        } else {
            fs::copy(&from, &to).expect("copy mod file");
        }
    }
}

/// Write the canonical destination-hub portal routes used by the installed-mod fallback copy.
fn write_hub_routes(path: &Path) {
    let hubs = canonical_hubs();
    let mut routes = String::new();
    for (index, (px, py)) in hubs.iter().enumerate() {
        let city = format!("city-{}", 1026 + index);
        let left = (*px - 2500.0).max(-4000.0);
        let right = (*px + 2500.0).min(4000.0);
        routes.push_str(&format!(
            "[[roads]]\nid = \"r{index}\"\nclass = \"highway\"\npoints = [[{left}, {py}], [{px}, {py}], [{right}, {py}]]\n\n\
             [[portals]]\ncity = \"{city}\"\nxMeters = {px}\nyMeters = {py}\n\n"
        ));
    }
    fs::write(path, routes).expect("write fallback routes");
}

/// Local Confluence mod used for the offline end-to-end validation/plan check; absent in CI.
fn installed_confluence_mod() -> Option<PathBuf> {
    if let Some(value) = std::env::var_os("SIMODER_CONFLUENCE_MOD_DIR") {
        let path = PathBuf::from(value);
        return path.is_dir().then_some(path);
    }
    let default = PathBuf::from(r"C:\Games\SimCity\mods\simoder.schema4-confluence-s4");
    default.is_dir().then_some(default)
}

fn files_with_extension(root: &Path, extension: &str, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            files_with_extension(&path, extension, out);
        } else if path.extension().and_then(|ext| ext.to_str()) == Some(extension) {
            out.push(path);
        }
    }
}

/// Remove retired per-city height files and `[rasters] terrain.height` lines from an installed
/// pre-R6c Confluence mod copy, keeping any other authored `[rasters]` roles.
fn migrate_retired_city_height(root: &Path) {
    let mut toml_files = Vec::new();
    files_with_extension(root, "toml", &mut toml_files);
    for path in toml_files {
        if path.file_name().and_then(|name| name.to_str()) != Some("city.toml") {
            continue;
        }
        let text = fs::read_to_string(&path).expect("city.toml read");
        let mut out: Vec<String> = Vec::new();
        let mut in_rasters = false;
        let mut rasters_header = false;
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('[') {
                in_rasters = trimmed == "[rasters]";
                if in_rasters {
                    rasters_header = false;
                    continue;
                }
            }
            if in_rasters && trimmed.starts_with("\"terrain.height\"") {
                continue;
            }
            if in_rasters && !trimmed.is_empty() && !trimmed.starts_with('#') && !rasters_header {
                out.push("[rasters]".to_string());
                rasters_header = true;
            }
            out.push(line.to_string());
        }
        let mut cleaned = out.join("\n");
        cleaned.push('\n');
        fs::write(&path, cleaned).expect("city.toml write");
    }
    let mut files = Vec::new();
    files_with_extension(root, "png", &mut files);
    files_with_extension(root, "raster", &mut files);
    for path in files {
        if matches!(
            path.file_name().and_then(|name| name.to_str()),
            Some("height.png" | "height.raster")
        ) {
            fs::remove_file(&path).expect("remove retired city height file");
        }
    }
}

/// Committed synthetic 81-path mixed-mode Confluence routes in retail path order: roads 0–14,
/// water 15–31, rail 32–67, roads 68–80; all 14 pinned entries; five highway paths through the
/// canonical destination hubs (the only authored portals). Coordinates are synthetic and
/// independent of the ignored local retail extract.
fn synthetic_confluence_81_path_routes(hubs: &[(f32, f32); 5]) -> String {
    let mut routes = String::new();
    for (index, &(hub_x, hub_y)) in hubs.iter().enumerate() {
        routes.push_str(&format!(
            "[[roads]]\nid = \"hub-{index}\"\nclass = \"highway\"\norder = {index}\npoints = [[{}, {}], [{}, {}]]\n\n",
            hub_x - 100.0,
            hub_y,
            hub_x + 100.0,
            hub_y
        ));
    }
    for (index, &(hub_x, hub_y)) in hubs.iter().enumerate() {
        routes.push_str(&format!(
            "[[portals]]\ncity = \"city-{}\"\nxMeters = {hub_x}\nyMeters = {hub_y}\n\n",
            1026 + index
        ));
    }
    let extra_roads = [
        (5, "highway"),
        (6, "highway"),
        (7, "highway"),
        (8, "highway"),
        (9, "bridge"),
        (10, "bridge"),
        (11, "ramp"),
        (12, "ramp"),
        (13, "ramp"),
        (14, "ramp"),
        (68, "access"),
        (69, "access"),
        (70, "access"),
        (71, "access"),
        (72, "access"),
        (73, "access"),
        (74, "access"),
        (75, "access"),
        (76, "stub"),
        (77, "stub"),
        (78, "stub"),
        (79, "city-spur"),
        (80, "great-works-access"),
    ];
    for (index, (order, class)) in extra_roads.into_iter().enumerate() {
        let y = -3300.0 + index as f32 * 280.0;
        routes.push_str(&format!(
            "[[roads]]\nid = \"extra-{order}\"\nclass = \"{class}\"\norder = {order}\npoints = [[-3600.0, {y:.1}], [-3400.0, {y:.1}]]\n\n"
        ));
    }
    let water_classes = [
        "water-a", "water-a", "water-a", "water-a", "water-a", "water-a", "water-a", "water-a",
        "water-a", "water-a", "water-b", "water-b", "water-b", "water-b", "water-c", "water-c",
        "water-c",
    ];
    for (index, class) in water_classes.into_iter().enumerate() {
        let order = 15 + index;
        let x = 2800.0 + index as f32 * 50.0;
        routes.push_str(&format!(
            "[[waterways]]\nid = \"water-{order}\"\nclass = \"{class}\"\norder = {order}\npoints = [[{x:.1}, 2000.0], [{x:.1}, 2200.0]]\n\n"
        ));
    }
    let rail_classes = [
        ("rail-a", 11usize),
        ("rail-b", 12),
        ("rail-c", 6),
        ("rail-d", 7),
    ];
    let mut order = 32;
    let mut x = -3900.0_f32;
    for (class, count) in rail_classes {
        for _ in 0..count {
            routes.push_str(&format!(
                "[[rail]]\nid = \"rail-{order}\"\nclass = \"{class}\"\norder = {order}\npoints = [[{x:.1}, -3800.0], [{x:.1}, -3600.0]]\n\n"
            ));
            order += 1;
            x += 15.0;
        }
    }
    routes
}

mod ep1_bootstrap;
mod ep1_validation;
