//! City F0 derivation from the region `terrain.png` (`R6c` heightmap removal): an authored
//! `4096²` south-first region field is cropped at each city's `[map.cities]` position into the
//! city F0 payload (`side / 8`), with aligned 4/8 km boxes bit-identical crops and off-grid 2 km
//! boxes bilinearly sampled at F0 cell centres. The city carries no `height.png`; its plot anchor
//! (`F0` centre word / 32 - 1024) feeds the region anchor unit and MetaData `map.cities[].z`, and
//! its state EcoMap terrain is the F0 downsample in the same south-first row order.

mod common;

use common::game_data::ensure_game_data;
use common::schema4::*;
use simoder_mods::schema4::{
    PlannedEntry, SHARED_PLOT_ANCHOR_ID, SparseUnitTable, SynthesisBinding, TERRAIN_STATE_LAYER_ID,
    WATER_DEPTH_STATE_LAYER_ID, city_f0_header, decode_state_prefix, gunzip_state,
    masks_downsample, plan_region,
};

const REGION: &str = "terrain-crop";
const REGION_EXTENT: u32 = 32_768;
/// `(name, side_meters, x_meters, y_meters)`; the 2 km city is deliberately off the 8 m grid.
const CITIES: [(&str, u32, f64, f64); 3] = [
    ("poznan", 8192, 0.0, 0.0),
    ("swarzedz", 4096, 6144.0, 0.0),
    ("suchy-las", 2048, -3300.0, 7500.0),
];

fn region_terrain() -> Vec<u16> {
    let side = REGION_TERRAIN_FIELD_PX as usize;
    let mut words = vec![0_u16; side * side];
    for row in 0..side {
        for col in 0..side {
            words[row * side + col] = ((row * 7 + col * 3) % 60_000) as u16;
        }
    }
    words
}

fn city_toml(name: &str, side_meters: u32) -> String {
    format!(
        "name = \"{name}\"\nnameKey = \"city.{name}.name\"\n\
         descriptionKey = \"city.{name}.description\"\n\
         icon = \"images/city.png\"\nwidthMeters = {side_meters}\nheightMeters = {side_meters}\n\
         rasterWidth = 1024\nrasterHeight = 1024\ndeposits = []\n"
    )
}

fn build_mod() -> (tempfile::TempDir, Vec<u16>) {
    let dir = tempfile::tempdir().expect("temp dir");
    let root_dir = dir.path();
    write(root_dir, "mod.toml", manifest(&[REGION]).as_bytes());
    let mut region = region_toml(REGION)
        .replace(
            "widthMeters = 8192",
            &format!("widthMeters = {REGION_EXTENT}"),
        )
        .replace(
            "heightMeters = 8192",
            &format!("heightMeters = {REGION_EXTENT}"),
        );
    region.push_str("\n[map]\n");
    for (name, _, x, y) in CITIES {
        region.push_str(&format!(
            "[[map.cities]]\ncity = \"{name}\"\nxMeters = {x}\nyMeters = {y}\n"
        ));
    }
    write(
        root_dir,
        &format!("regions/{REGION}/region.toml"),
        region.as_bytes(),
    );
    let png_1x1 = grayscale16_png(1, 1);
    for image in [
        "images/icon.png",
        "images/thumb.png",
        "images/map.png",
        "images/city.png",
    ] {
        write(root_dir, image, &png_1x1);
    }
    for (name, side_meters, _, _) in CITIES {
        let dir = format!("regions/{REGION}/cities/{name}");
        write(
            root_dir,
            &format!("{dir}/city.toml"),
            city_toml(name, side_meters).as_bytes(),
        );
        assert!(
            !root_dir.join(format!("{dir}/height.png")).exists(),
            "cities carry no per-city height.png"
        );
    }
    let terrain = region_terrain();
    write_region_terrain_words(root_dir, REGION, &terrain);
    // A road network connects the three cities so the planned region state carries the generic
    // plot-anchor unit table (anchors + plot auxiliaries) whose z is the derived anchor.
    write(
        root_dir,
        &format!("regions/{REGION}/routes.toml"),
        b"[[roads]]\nid = \"spine\"\nclass = \"highway\"\npoints = [[-16000.0, 0.0], [-3300.0, 0.0], [0.0, 0.0], [6144.0, 0.0], [8192.0, 0.0]]\n\n[[roads]]\nid = \"branch\"\nclass = \"highway\"\npoints = [[-3300.0, 0.0], [-3300.0, 8524.0]]\n\n[[portals]]\ncity = \"poznan\"\nxMeters = 0.0\nyMeters = 0.0\n\n[[portals]]\ncity = \"swarzedz\"\nxMeters = 6144.0\nyMeters = 0.0\n\n[[portals]]\ncity = \"suchy-las\"\nxMeters = -3300.0\nyMeters = 7500.0\n",
    );
    (dir, terrain)
}

fn f0_entry<'a>(plan: &'a simoder_mods::schema4::SynthesisPlan, city: &str) -> &'a PlannedEntry {
    plan.entries
        .iter()
        .find(|entry| entry.role() == "terrain.height" && entry.city() == Some(city))
        .unwrap_or_else(|| panic!("missing city F0 for {city}"))
}

fn f0_words(entry: &PlannedEntry) -> Vec<u16> {
    entry.data[20..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|bytes| u16::from_le_bytes(*bytes))
        .collect()
}

fn state_maps(
    plan: &simoder_mods::schema4::SynthesisPlan,
    city: &str,
) -> Vec<simoder_mods::schema4::StateMap> {
    let entry = plan
        .entries
        .iter()
        .find(|entry| entry.role() == "city.egb" && entry.city() == Some(city))
        .unwrap_or_else(|| panic!("missing city.egb for {city}"));
    let raw = gunzip_state(&entry.data).expect("city state gzip");
    let (_, maps, _) = decode_state_prefix(&raw).expect("city state prefix");
    maps
}

fn layer(maps: &[simoder_mods::schema4::StateMap], id: u32) -> &simoder_mods::schema4::StateMap {
    maps.iter().find(|map| map.id == id).expect("state layer")
}

/// Bilinear sample of the south-first region field at F0 cell `(row, col)` (spec R6c).
fn bilinear_f0_word(
    region: &[u16],
    center_x: f64,
    center_y: f64,
    side_meters: u32,
    side: usize,
    row: usize,
    col: usize,
) -> u16 {
    let region_px = REGION_TERRAIN_FIELD_PX as usize;
    let cell = f64::from(side_meters) / side as f64;
    let world_y = center_y - f64::from(side_meters) / 2.0 + (row as f64 + 0.5) * cell;
    let fy = world_y / 8.0 + 2047.5;
    let y0 = fy.floor() as isize;
    let ty = fy - fy.floor();
    let row0 = y0.clamp(0, region_px as isize - 1) as usize;
    let row1 = (row0 + 1).min(region_px - 1);
    let world_x = center_x - f64::from(side_meters) / 2.0 + (col as f64 + 0.5) * cell;
    let fx = world_x / 8.0 + 2047.5;
    let x0 = fx.floor() as isize;
    let tx = fx - fx.floor();
    let col0 = x0.clamp(0, region_px as isize - 1) as usize;
    let col1 = (col0 + 1).min(region_px - 1);
    let top = f64::from(region[row1 * region_px + col0]) * (1.0 - tx)
        + f64::from(region[row1 * region_px + col1]) * tx;
    let bottom = f64::from(region[row0 * region_px + col0]) * (1.0 - tx)
        + f64::from(region[row0 * region_px + col1]) * tx;
    let value = bottom * (1.0 - ty) + top * ty;
    (value + 0.5).floor().clamp(0.0, 65534.0) as u16
}

#[test]
fn city_f0_is_the_region_terrain_crop_and_drives_anchor_metadata_and_state() {
    ensure_game_data();
    let (dir, terrain) = build_mod();
    let region = only_region(dir.path());
    assert_eq!(region.cities.len(), CITIES.len());
    let binding = SynthesisBinding::defaults_for(&region);
    let plan = plan_region(dir.path(), &region).expect("region terrain plans");
    let declaration: serde_json::Value = serde_json::from_slice(
        plan.entries
            .iter()
            .find(|entry| entry.role() == "region.declaration")
            .expect("region declaration")
            .data
            .as_slice(),
    )
    .expect("declaration JSON");
    let region_state = plan
        .entries
        .iter()
        .find(|entry| entry.role() == "region.state")
        .expect("region state");
    let region_raw = gunzip_state(&region_state.data).expect("region state gzip");
    let (_, _, tail) = decode_state_prefix(&region_raw).expect("region state prefix");
    let (anchors, _) = SparseUnitTable::parse_prefix(&region_raw[tail..]).expect("region units");
    let mut seen_anchor_z: Vec<f32> = Vec::new();
    for (name, side_meters, x, y) in CITIES {
        let side = (side_meters / 8) as usize;
        let entry = f0_entry(&plan, name);
        let header = city_f0_header(side as u32);
        assert_eq!(&entry.data[..20], &header, "{name} F0 header");
        assert_eq!(
            entry.data.len(),
            20 + side * side * 2,
            "{name} F0 payload length"
        );
        let words = f0_words(entry);
        assert_eq!(words.len(), side * side, "{name} F0 word count");
        if let Some((row0, col0)) = region_f0_origin(x, y, side_meters) {
            // Aligned 4/8 km box: the F0 payload is the bit-identical region crop (south-first).
            let region_side = REGION_TERRAIN_FIELD_PX as usize;
            for row in 0..side {
                for col in 0..side {
                    assert_eq!(
                        words[row * side + col],
                        terrain[(row0 + row) * region_side + col0 + col],
                        "{name} F0 ({row},{col}) is the region crop"
                    );
                }
            }
        } else {
            // Off-grid 2 km box: bilinear interpolation at cell centres.
            for row in 0..side {
                for col in 0..side {
                    assert_eq!(
                        words[row * side + col],
                        bilinear_f0_word(&terrain, x, y, side_meters, side, row, col),
                        "{name} F0 ({row},{col}) bilinear"
                    );
                }
            }
        }
        // Plot anchor = F0 centre word / 32 - 1024.
        let anchor_word = words[(side / 2) * side + side / 2];
        let anchor_z = f32::from(anchor_word) / 32.0 - 1024.0;
        seen_anchor_z.push(anchor_z);
        let city_index = region
            .cities
            .iter()
            .position(|city| city.name == name)
            .expect("region city");
        let city_uid = binding.cities[city_index].city_uid;
        // Region plot anchor unit carries the derived elevation.
        let anchor = anchors
            .table
            .units
            .iter()
            .find(|unit| unit.id == SHARED_PLOT_ANCHOR_ID && unit.uid == city_uid)
            .unwrap_or_else(|| panic!("{name} plot anchor missing"));
        assert_eq!(
            anchor.position,
            [x as f32, y as f32, anchor_z],
            "{name} region plot anchor z"
        );
        // MetaData `map.cities[].z` = the same per-city anchor as a float.
        let uid = city_uid.to_string();
        let map_city = declaration["map"]["cities"]
            .as_array()
            .expect("map.cities")
            .iter()
            .find(|entry| entry["uid"] == uid.as_str())
            .unwrap_or_else(|| panic!("{name} MetaData map city missing"));
        let z = map_city["z"].as_f64().expect("MetaData z float");
        assert!(
            (z - f64::from(anchor_z)).abs() < 1e-9,
            "{name} MetaData z {z} != anchor {anchor_z}"
        );
    }
    // Per-city z values differ with the region terrain (not a shared constant).
    let mut distinct = seen_anchor_z.clone();
    distinct.sort_by(|a, b| a.partial_cmp(b).unwrap());
    distinct.dedup();
    assert_eq!(
        distinct.len(),
        CITIES.len(),
        "per-city anchors: {seen_anchor_z:?}"
    );

    // City state EcoMap terrain (0x6F9F6AB3) is the F0 downsample in the same south-first row
    // order; water depth is max(0, 4880 - terrain).
    let words = f0_words(f0_entry(&plan, "poznan"));
    let down = masks_downsample(&words, 1024, 512).expect("F0 downsample");
    let maps = state_maps(&plan, "poznan");
    let terrain_layer = layer(&maps, TERRAIN_STATE_LAYER_ID);
    let depth_layer = layer(&maps, WATER_DEPTH_STATE_LAYER_ID);
    assert_eq!(terrain_layer.side, 512);
    for row in 0..512 {
        for col in 0..512 {
            let expected = down[row * 512 + col];
            let index = row * 512 + col;
            assert_eq!(
                terrain_layer.values[index],
                i32::from(expected),
                "state terrain row {row}, col {col}"
            );
            assert_eq!(
                depth_layer.values[index],
                (4880 - i32::from(expected)).max(0),
                "state water depth row {row}, col {col}"
            );
        }
    }
}
