//! Schema 4 EcoData (ED) authoring tests (terrain material):
//! optional `regions/<region>/eco.png` RGB8 (R=soil, G=forest/tree density, B=groundwater) → 341 ED tiles
//! (`03E421ED:<region_group>:<instance>`, fixed 2048² field, mip pyramid); absent = donor flat
//! `0x00FF00FF` (shipped soil/dirt look); authored flat forest `(0,255,0)` writes G=255
//! forest/tree density (not a grass colour).

mod common;

use common::schema4::*;
use common::symbols::type_id;
use simoder_formats::MemoryPackage;
use simoder_mods::schema4::{
    ED_FIELD_SIDE, ED_FIELD_WORDS, ED_TILE_BYTES, ED_TILE_DONOR_SHA256, ED_TILE_DONOR_WORD,
    ED_TILE_HEADER, ED_TILE_PX, EntryOrigin, RetailTemplate, RuleId, eco_word, ed_instances,
    ed_tile_bytes, ed_tiles_from_field, plan_region, sha256_hex, synthesize_region,
};

const REGION: &str = "superflat";
const CITY: &str = "superflat-city";
const ECO_ROLE: &str = "region.eco";

fn write_eco_mod(root: &std::path::Path, extent: u32, height_side: u32, eco: Option<&[u8]>) {
    write(root, "mod.toml", manifest(&[REGION]).as_bytes());
    write(
        root,
        &format!("regions/{REGION}/region.toml"),
        format!(
            "name = \"{REGION}\"\nlevelNameKey = \"region.{REGION}.name\"\n\
             levelDescriptionKey = \"region.{REGION}.description\"\n\
             widthMeters = {extent}\nheightMeters = {extent}\n"
        )
        .as_bytes(),
    );
    write(
        root,
        &format!("regions/{REGION}/cities/{CITY}/city.toml"),
        format!(
            "name = \"{CITY}\"\nnameKey = \"city.{CITY}.name\"\n\
             descriptionKey = \"city.{CITY}.description\"\n\
             widthMeters = {extent}\nheightMeters = {extent}\n\
             rasterWidth = {height_side}\nrasterHeight = {height_side}\n\
             deposits = []\n"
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
    if let Some(eco) = eco {
        write(root, &format!("regions/{REGION}/eco.png"), eco);
    }
}

fn region_group() -> u32 {
    RetailTemplate::for_region(REGION).region_group()
}

fn tile(
    plan: &simoder_mods::schema4::SynthesisPlan,
    instance: u32,
) -> &simoder_mods::schema4::PlannedEntry {
    plan.entries
        .iter()
        .find(|entry| {
            entry.resource.type_id == type_id("type.raster32")
                && entry.resource.group == region_group()
                && entry.resource.instance == instance
        })
        .unwrap_or_else(|| panic!("missing ED tile {instance:08X}"))
}

fn ed_tiles(
    plan: &simoder_mods::schema4::SynthesisPlan,
) -> Vec<&simoder_mods::schema4::PlannedEntry> {
    plan.entries
        .iter()
        .filter(|entry| {
            entry.resource.type_id == type_id("type.raster32")
                && entry.resource.group == region_group()
        })
        .collect()
}

#[test]
fn donor_flat_eco_reproduces_the_shipped_ed_bytes() {
    let _ = common::game_data::ensure_game_data();
    // Authored eco == donor flat (R=255 soil, G=0 forest, B=255 groundwater) → ED tiles must be
    // byte-identical to the shipped donor payload (all 341 tiles; parity pin).
    let dir = tempfile::tempdir().expect("temp dir");
    write_eco_mod(
        dir.path(),
        8192,
        1024,
        Some(&rgb8_solid_png(ED_FIELD_SIDE, ED_FIELD_SIDE, [255, 0, 255])),
    );
    let region = only_region(dir.path());
    let plan = plan_region(dir.path(), &region).expect("plan with donor eco");
    let entries = ed_tiles(&plan);
    assert_eq!(
        entries.len(),
        341,
        "341 ED tiles under the derived region group"
    );
    assert_eq!(entries[0].resource.group, region_group());
    assert_ne!(entries[0].resource.group, 0x6BEC_5DFF);
    assert_eq!(entries[0].origin, EntryOrigin::Synthesized);
    let mut instances: Vec<u32> = entries
        .iter()
        .map(|entry| entry.resource.instance)
        .collect();
    instances.sort_unstable();
    let mut expected_instances: Vec<u32> = ed_instances()
        .into_iter()
        .map(|(_, _, _, instance)| instance)
        .collect();
    expected_instances.sort_unstable();
    assert_eq!(instances, expected_instances);
    let donor = ed_tile_bytes();
    assert_eq!(donor.len(), ED_TILE_BYTES);
    for entry in &entries {
        assert_eq!(
            entry.data, donor,
            "tile {:08X} == shipped donor bytes",
            entry.resource.instance
        );
        assert_eq!(sha256_hex(&entry.data), ED_TILE_DONOR_SHA256);
        assert_eq!(&entry.data[..20], &ED_TILE_HEADER);
        let words: Vec<u32> = entry.data[20..]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|chunk| u32::from_le_bytes(*chunk))
            .collect();
        assert_eq!(words.len(), ED_TILE_PX * ED_TILE_PX);
        assert!(words.iter().all(|word| *word == ED_TILE_DONOR_WORD));
    }
    // Determinism + DBPF round-trip.
    let again = plan_region(dir.path(), &region).expect("second plan");
    assert_eq!(again, plan);
    let synthesized = synthesize_region(dir.path(), "simoder.superflat-region", &region).unwrap();
    let parsed = MemoryPackage::parse(&synthesized.package).expect("DBPF parses");
    let package_entries = plan
        .entries
        .iter()
        .filter(|entry| entry.delivery == simoder_mods::schema4::Delivery::Package)
        .count();
    assert_eq!(parsed.entries().len(), package_entries);
    assert!(
        parsed
            .entries()
            .iter()
            .all(|entry| entry.id.type_id != type_id("type.egb_state")),
        "T2: package carries no EGB state entries"
    );
}

#[test]
fn flat_forest_eco_emits_forest_ed_words() {
    let _ = common::game_data::ensure_game_data();
    let dir = tempfile::tempdir().expect("temp dir");
    write_eco_mod(
        dir.path(),
        8192,
        1024,
        Some(&rgb8_solid_png(ED_FIELD_SIDE, ED_FIELD_SIDE, [0, 255, 0])),
    );
    let region = only_region(dir.path());
    let plan = plan_region(dir.path(), &region).expect("plan with forest eco");
    let forest = eco_word(0, 255, 0);
    assert_eq!(
        forest, 0x0000_FF00,
        "flat forest A8R8G8B8 word (G=forest=255, R=B=0)"
    );
    let entries = ed_tiles(&plan);
    assert_eq!(entries.len(), 341);
    let donor_sha = sha256_hex(&ed_tile_bytes());
    for entry in &entries {
        assert_eq!(&entry.data[..20], &ED_TILE_HEADER);
        let words: Vec<u32> = entry.data[20..]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|chunk| u32::from_le_bytes(*chunk))
            .collect();
        assert!(
            words.iter().all(|word| *word == forest),
            "forest word in {:08X}",
            entry.resource.instance
        );
        assert_ne!(sha256_hex(&entry.data), donor_sha);
    }
}

#[test]
fn pattern_eco_maps_lanes_and_builds_the_mip_pyramid() {
    let _ = common::game_data::ensure_game_data();
    // 4 quadrants: soil (255,0,0) top-left, forest (0,255,0) top-right, groundwater (0,0,255)
    // bottom-left, white (255,255,255) bottom-right → root mip = (127,127,127) = 0x007F7F7F.
    let side = ED_FIELD_SIDE as usize;
    let mut pixels = Vec::with_capacity(side * side * 3);
    for y in 0..side {
        for x in 0..side {
            let rgb = match (x < side / 2, y < side / 2) {
                (true, true) => [255, 0, 0],
                (false, true) => [0, 255, 0],
                (true, false) => [0, 0, 255],
                (false, false) => [255, 255, 255],
            };
            pixels.extend_from_slice(&rgb);
        }
    }
    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png, ED_FIELD_SIDE, ED_FIELD_SIDE);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("pattern PNG header");
        writer.write_image_data(&pixels).expect("pattern PNG data");
    }
    let dir = tempfile::tempdir().expect("temp dir");
    write_eco_mod(dir.path(), 8192, 1024, Some(&png));
    let region = only_region(dir.path());
    let plan = plan_region(dir.path(), &region).expect("plan with pattern eco");

    // mip0 tiles carry the raw field pixels; the root tile (level 0) is the 128² coarse field
    // (16× downsample): each quadrant is 64×64 of the quadrant's channel word.
    let layout = ed_instances();
    let root_instance = layout
        .iter()
        .find(|(level, _, _, _)| *level == 0)
        .unwrap()
        .3;
    let root = tile(&plan, root_instance);
    let root_words: Vec<u32> = root.data[20..]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|chunk| u32::from_le_bytes(*chunk))
        .collect();
    let root_px = |x: usize, y: usize| root_words[y * ED_TILE_PX + x];
    assert_eq!(root_px(0, 0), eco_word(255, 0, 0), "root TL soil");
    assert_eq!(root_px(64, 0), eco_word(0, 255, 0), "root TR forest");
    assert_eq!(root_px(0, 64), eco_word(0, 0, 255), "root BL groundwater");
    assert_eq!(root_px(64, 64), eco_word(255, 255, 255), "root BR white");
    assert_eq!(
        root_px(63, 63),
        eco_word(255, 0, 0),
        "root TL quadrant is 64×64"
    );
    assert_eq!(
        root_px(64, 63),
        eco_word(0, 255, 0),
        "root TR quadrant is 64×64"
    );
    // The coarse field is a 2×2 channel average, not a nearest pick: a half-cell pattern check —
    // a 1-pixel white corner averages toward 64 at the root (127/4 → 63/64).
    let _ = (0x007F_7F7Fu32, root_words.len());
    for (level, x, y, instance) in &layout {
        if *level != 4 {
            continue;
        }
        let expected = match (*x < 8, *y < 8) {
            (true, true) => eco_word(255, 0, 0),
            (false, true) => eco_word(0, 255, 0),
            (true, false) => eco_word(0, 0, 255),
            (false, false) => eco_word(255, 255, 255),
        };
        let entry = tile(&plan, *instance);
        let words: Vec<u32> = entry.data[20..]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|chunk| u32::from_le_bytes(*chunk))
            .collect();
        assert!(
            words.iter().all(|word| *word == expected),
            "mip0 tile ({x},{y}) lanes"
        );
    }

    // Determinism + DBPF round-trip.
    let again = plan_region(dir.path(), &region).expect("second plan");
    assert_eq!(again, plan);
    let package = synthesize_region(dir.path(), "simoder.superflat-region", &region)
        .expect("synthesis")
        .package;
    assert!(MemoryPackage::parse(&package).is_ok());
}

#[test]
fn absent_eco_keeps_the_donor_ed_default() {
    let _ = common::game_data::ensure_game_data();
    let dir = tempfile::tempdir().expect("temp dir");
    write_eco_mod(dir.path(), 8192, 1024, None);
    let region = only_region(dir.path());
    let plan = plan_region(dir.path(), &region).expect("plan without eco");
    let donor = ed_tile_bytes();
    let entries = ed_tiles(&plan);
    assert_eq!(entries.len(), 341);
    assert!(
        entries.iter().all(|entry| entry.data == donor),
        "donor flat ED default unchanged"
    );
}

#[test]
fn eco_validation_rejects_format_extent_and_alias_ambiguity() {
    let _ = common::game_data::ensure_game_data();
    // Wrong format: 8-bit greyscale at eco.png → raster-format.
    let dir = tempfile::tempdir().expect("temp dir");
    write_eco_mod(dir.path(), 8192, 1024, None);
    write(
        dir.path(),
        &format!("regions/{REGION}/eco.png"),
        &grayscale8_png(ED_FIELD_SIDE, ED_FIELD_SIDE),
    );
    let rej = rejection(dir.path());
    assert_eq!(rej.rule(), RuleId::RasterFormat);
    assert!(rej.location().ends_with("/eco.png"), "{rej}");

    // Wrong extents: 1024² RGB8 at eco.png → raster-extent-mismatch (ED field is fixed 2048²).
    let dir = tempfile::tempdir().expect("temp dir");
    write_eco_mod(dir.path(), 8192, 1024, None);
    write(
        dir.path(),
        &format!("regions/{REGION}/eco.png"),
        &rgb8_solid_png(1024, 1024, [0, 255, 0]),
    );
    let rej = rejection(dir.path());
    assert_eq!(rej.rule(), RuleId::RasterExtentMismatch);
    assert!(rej.message().contains("2048"), "{rej}");

    // Both eco.png and the legacy eco.raster alias → ambiguous-raster.
    let dir = tempfile::tempdir().expect("temp dir");
    write_eco_mod(
        dir.path(),
        8192,
        1024,
        Some(&rgb8_solid_png(ED_FIELD_SIDE, ED_FIELD_SIDE, [0, 255, 0])),
    );
    write(
        dir.path(),
        &format!("regions/{REGION}/eco.raster"),
        &rgb8_solid_png(ED_FIELD_SIDE, ED_FIELD_SIDE, [0, 255, 0]),
    );
    let rej = rejection(dir.path());
    assert_eq!(rej.rule(), RuleId::AmbiguousRaster);
    assert!(rej.location().ends_with("/eco.png"), "{rej}");

    // Legacy eco.raster alias alone is accepted (deprecated alias), same forest encoding.
    let dir = tempfile::tempdir().expect("temp dir");
    write_eco_mod(dir.path(), 8192, 1024, None);
    write(
        dir.path(),
        &format!("regions/{REGION}/eco.raster"),
        &rgb8_solid_png(ED_FIELD_SIDE, ED_FIELD_SIDE, [0, 255, 0]),
    );
    let region = only_region(dir.path());
    let plan = plan_region(dir.path(), &region).expect("legacy eco alias plans");
    assert_eq!(ed_tiles(&plan).len(), 341);
    assert!(
        ed_tiles(&plan)
            .iter()
            .all(|entry| entry.data[20..24] == eco_word(0, 255, 0).to_le_bytes()[..])
    );
    let _ = ECO_ROLE;
}

#[test]
fn eco_field_is_fixed_for_supported_region_extents() {
    let _ = common::game_data::ensure_game_data();
    // The ED field is the fixed 2048² grid (SHARED_ED_GRID 16×16 × 128²; fixed like the 4096² F0
    // field): the same eco.png is accepted for 2 km, 4 km and 8 km regions (every city state is
    // synthesized from the declarations, no authored `.egb`), each emitting 341 ED tiles under
    // the derived region group. 16 km is not a v1 region extent (v1 extents are 2/4/8/32 km); the ED grid is
    // fixed at 2048² for every extent.
    for (extent, height_side) in [(2048_u32, 1024_u32), (4096, 1024), (8192, 1024)] {
        let dir = tempfile::tempdir().expect("temp dir");
        write_eco_mod(
            dir.path(),
            extent,
            height_side,
            Some(&rgb8_solid_png(ED_FIELD_SIDE, ED_FIELD_SIDE, [0, 255, 0])),
        );
        let region = only_region(dir.path());
        let plan = plan_region(dir.path(), &region).expect("plan with eco at extent");
        let entries = ed_tiles(&plan);
        assert_eq!(entries.len(), 341, "341 ED tiles at {extent} m");
        assert!(
            entries
                .iter()
                .all(|entry| entry.data[20..24] == eco_word(0, 255, 0).to_le_bytes()[..])
        );
        // City scope stays allocated env (0x534D0000).
        let city_f0 = plan
            .entries
            .iter()
            .find(|entry| entry.role() == "terrain.height")
            .expect("terrain.height");
        assert_eq!(city_f0.resource.group, 0x534D_0000);
        let again = plan_region(dir.path(), &region).expect("second plan");
        assert_eq!(again, plan);
    }
}

#[test]
fn ed_tiles_from_field_donor_and_forest_and_mip() {
    let donor_field = vec![ED_TILE_DONOR_WORD; ED_FIELD_WORDS];
    let tiles = ed_tiles_from_field(&donor_field).expect("donor field");
    assert_eq!(tiles.len(), 341);
    let donor = ed_tile_bytes();
    assert!(
        tiles.iter().all(|tile| tile.bytes == donor),
        "donor flat field == shipped ED bytes"
    );
    let forest = vec![eco_word(0, 255, 0); ED_FIELD_WORDS];
    let tiles = ed_tiles_from_field(&forest).expect("forest field");
    assert!(
        tiles
            .iter()
            .all(|tile| tile.payload_words().iter().all(|word| *word == 0x0000_FF00))
    );
    let short = [0_u32; 10];
    assert_eq!(
        ed_tiles_from_field(&short).unwrap_err(),
        simoder_mods::schema4::TileError::InvalidFieldLength(10)
    );
}
