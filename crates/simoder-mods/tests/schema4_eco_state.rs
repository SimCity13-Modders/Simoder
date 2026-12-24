//! City-state forest (`0x1D52BE3E`) / soil (`0x28F896A4`) EcoMap derivation from the authored
//! region `eco.png` crop (PO Swarzędz: in-city trees/ground material must match the region ED
//! field outside the plot; absent eco keeps the stock `forest = 0` / `soil = 65534` defaults).

mod common;

use common::schema4::*;
use common::symbols::deposit_instance;
use simoder_mods::schema4::{
    ED_FIELD_SIDE, FOREST_STATE_LAYER_ID, SOIL_STATE_LAYER_ID, StateMap, SynthesisPlan,
    TERRAIN_STATE_LAYER_ID, WATER_DEPTH_STATE_LAYER_ID, decode_state_prefix, eco_lane_to_state,
    gunzip_state, plan_region,
};

const REGION: &str = "eco-state";
const CITY: &str = "swarzedz";

/// Write a one-city Schema 4 mod: `region_extent`² region with a `city_extent`² city, optionally
/// positioned by `[map.cities]` and optionally carrying an authored `eco.png`.
fn write_eco_state_mod(
    root: &std::path::Path,
    region_extent: u32,
    city_extent: u32,
    city_center: Option<(f64, f64)>,
    eco: Option<&[u8]>,
) {
    write(root, "mod.toml", manifest(&[REGION]).as_bytes());
    let mut region = format!(
        "name = \"{REGION}\"\nlevelNameKey = \"region.{REGION}.name\"\n\
         levelDescriptionKey = \"region.{REGION}.description\"\n\
         widthMeters = {region_extent}\nheightMeters = {region_extent}\n"
    );
    if let Some((x, y)) = city_center {
        region.push_str(&format!(
            "\n[map]\n\n[[map.cities]]\ncity = \"{CITY}\"\nxMeters = {x}\nyMeters = {y}\n"
        ));
    }
    write(
        root,
        &format!("regions/{REGION}/region.toml"),
        region.as_bytes(),
    );
    write(
        root,
        &format!("regions/{REGION}/cities/{CITY}/city.toml"),
        format!(
            "name = \"{CITY}\"\nnameKey = \"city.{CITY}.name\"\n\
             descriptionKey = \"city.{CITY}.description\"\n\
             widthMeters = {city_extent}\nheightMeters = {city_extent}\n\
             rasterWidth = 1024\nrasterHeight = 1024\ndeposits = []\n"
        )
        .as_bytes(),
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
    write_region_terrain(root, REGION);
    if let Some(eco) = eco {
        write(root, &format!("regions/{REGION}/eco.png"), eco);
    }
}

/// Encode an RGB8 PNG from a per-pixel closure over on-disk `(column, row)` coordinates.
fn rgb8_png_with(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 3]) -> Vec<u8> {
    let mut pixels = Vec::with_capacity((width as usize) * (height as usize) * 3);
    for y in 0..height {
        for x in 0..width {
            pixels.extend_from_slice(&pixel(x, y));
        }
    }
    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png, width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("synthetic RGB8 PNG header");
        writer
            .write_image_data(&pixels)
            .expect("synthetic RGB8 PNG data");
    }
    png
}

/// Decode the synthesized `city.egb` entry's 33 state maps.
fn city_state_maps(plan: &SynthesisPlan, city: &str) -> Vec<StateMap> {
    let entry = plan
        .entries
        .iter()
        .find(|entry| entry.role() == "city.egb" && entry.city() == Some(city))
        .expect("city.egb entry");
    let raw = gunzip_state(&entry.data).expect("city state gzip");
    let (_, maps, _) = decode_state_prefix(&raw).expect("city state prefix");
    maps
}

fn layer(maps: &[StateMap], id: u32) -> &StateMap {
    maps.iter().find(|map| map.id == id).expect("state layer")
}

/// Swarzędz-like geometry: 32 km region, 4 km city at `(6144, 0)` (16 m/px, 1:1 eco crop). The
/// authored eco field puts `soil = row-from-north`, `forest = column-from-west` inside the city's
/// north-up crop (`rows 896..1152`, `cols 1280..1536`) and a decoy `[1, 2, 3]` elsewhere, with the
/// on-disk rows written south-first. The state maps keep the on-disk south-first order (row 0 =
/// south edge), columns west→east, scaled to the `0..=65534` state range; the other 31 layers are
/// unchanged.
#[test]
fn authored_eco_derives_city_forest_and_soil_at_the_city_box() {
    let _ = common::game_data::ensure_game_data();
    const ROW0: usize = 896;
    const COL0: usize = 1280;
    const CROP: usize = 256;
    let eco = rgb8_png_with(ED_FIELD_SIDE, ED_FIELD_SIDE, |x, y| {
        // On-disk rows are south-first; `north_row` is measured from the north edge.
        let north_row = (ED_FIELD_SIDE as usize - 1) - y as usize;
        let col = x as usize;
        if (ROW0..ROW0 + CROP).contains(&north_row) && (COL0..COL0 + CROP).contains(&col) {
            [(north_row - ROW0) as u8, (col - COL0) as u8, 200]
        } else {
            [1, 2, 3]
        }
    });
    let dir = tempfile::tempdir().expect("temp dir");
    write_eco_state_mod(dir.path(), 32_768, 4096, Some((6144.0, 0.0)), Some(&eco));
    let region = only_region(dir.path());
    let plan = plan_region(dir.path(), &region).expect("plan with authored eco");
    let maps = city_state_maps(&plan, CITY);
    let forest = layer(&maps, FOREST_STATE_LAYER_ID);
    let soil = layer(&maps, SOIL_STATE_LAYER_ID);
    assert_eq!(forest.side, CROP as u32);
    assert_eq!(soil.side, CROP as u32);
    for south_row in 0..CROP {
        for col in 0..CROP {
            let index = south_row * CROP + col;
            let north_row = 255 - south_row;
            assert_eq!(
                soil.values[index],
                i32::from(eco_lane_to_state(north_row as u8)),
                "soil at south row {south_row}, column {col}"
            );
            assert_eq!(
                forest.values[index],
                i32::from(eco_lane_to_state(col as u8)),
                "forest at south row {south_row}, column {col}"
            );
        }
    }
    // State row 0 is the south edge (on-disk crop row 1151, north row 255): soil 65534; row 255
    // is the north edge: soil 0. Columns stay west→east: forest 0 at the west edge.
    assert_eq!(soil.values[0], 65_534);
    assert_eq!(soil.values[CROP], i32::from(eco_lane_to_state(254)));
    assert_eq!(soil.values[128 * CROP], 32_639);
    assert_eq!(soil.values[255 * CROP], 0);
    assert_eq!(forest.values[0], 0);
    assert_eq!(forest.values[128], 32_896);
    assert_eq!(forest.values[255], 65_534);
    // Terrain/water depth stay the height-field derivation (flat 0 height -> depth 4880);
    // deposit layers keep the stock FULL default.
    assert!(
        layer(&maps, TERRAIN_STATE_LAYER_ID)
            .values
            .iter()
            .all(|value| *value == 0)
    );
    assert!(
        layer(&maps, WATER_DEPTH_STATE_LAYER_ID)
            .values
            .iter()
            .all(|value| *value == 4880)
    );
    assert!(
        layer(&maps, deposit_instance("deposit.coal"))
            .values
            .iter()
            .all(|value| *value == 65_534)
    );
}

/// No authored `eco.png` keeps the stock synthesized city defaults (`forest = 0`, `soil = 65534`).
#[test]
fn no_authored_eco_keeps_stock_forest_and_soil_defaults() {
    let _ = common::game_data::ensure_game_data();
    let dir = tempfile::tempdir().expect("temp dir");
    write_eco_state_mod(dir.path(), 32_768, 4096, Some((6144.0, 0.0)), None);
    let region = only_region(dir.path());
    let plan = plan_region(dir.path(), &region).expect("plan without eco");
    let maps = city_state_maps(&plan, CITY);
    let forest = layer(&maps, FOREST_STATE_LAYER_ID);
    let soil = layer(&maps, SOIL_STATE_LAYER_ID);
    assert_eq!(forest.side, 256);
    assert_eq!(soil.side, 256);
    assert!(
        forest.values.iter().all(|value| *value == 0),
        "stock forest default 0"
    );
    assert!(
        soil.values.iter().all(|value| *value == 65_534),
        "stock soil default 65534"
    );
}

/// A flat donor eco `(255, 0, 255)` maps to `soil = 65534`, `forest = 0` — exactly the stock
/// defaults — so the whole plan is byte-identical to a mod with no `eco.png` (SuperFlat parity).
#[test]
fn flat_donor_eco_synthesizes_the_same_plan_as_absent_eco() {
    let _ = common::game_data::ensure_game_data();
    let without = tempfile::tempdir().expect("temp dir");
    write_eco_state_mod(without.path(), 8192, 8192, None, None);
    let without_plan =
        plan_region(without.path(), &only_region(without.path())).expect("plan without eco");
    let with = tempfile::tempdir().expect("temp dir");
    write_eco_state_mod(
        with.path(),
        8192,
        8192,
        None,
        Some(&rgb8_solid_png(ED_FIELD_SIDE, ED_FIELD_SIDE, [255, 0, 255])),
    );
    let with_plan =
        plan_region(with.path(), &only_region(with.path())).expect("plan with donor eco");
    let without_maps = city_state_maps(&without_plan, CITY);
    let with_maps = city_state_maps(&with_plan, CITY);
    assert_eq!(layer(&with_maps, FOREST_STATE_LAYER_ID).side, 512);
    assert!(
        layer(&with_maps, FOREST_STATE_LAYER_ID)
            .values
            .iter()
            .all(|value| *value == 0)
    );
    assert!(
        layer(&with_maps, SOIL_STATE_LAYER_ID)
            .values
            .iter()
            .all(|value| *value == 65_534)
    );
    assert_eq!(
        without_maps, with_maps,
        "flat donor eco keeps the city state maps unchanged"
    );
    assert_eq!(
        without_plan, with_plan,
        "flat donor eco plan (ED + states) matches absent eco"
    );
}
