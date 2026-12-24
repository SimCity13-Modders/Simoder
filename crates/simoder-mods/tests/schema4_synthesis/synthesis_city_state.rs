//! Thematic Schema 4 synthesis tests: synthesis city state.

use super::*;

#[test]
fn a_city_without_an_egb_synthesizes_the_donor_shape_state() {
    let _ = common::game_data::ensure_game_data();
    let (coal_id, ore_id, oil_id, water_id) = (
        deposit_instance("deposit.coal"),
        deposit_instance("deposit.ore"),
        deposit_instance("deposit.oil"),
        deposit_instance("deposit.water"),
    );
    let dir = synthesis_fixture(true);
    let region = load_region(dir.path());
    let synthesized = synthesize_region(dir.path(), "simoder.superflat-region", &region)
        .expect("synthetic region without city.egb synthesizes");
    let retail = RetailTemplate::for_region("superflat");
    let egb = synthesized
        .plan
        .entries
        .iter()
        .find(|entry| entry.role() == "city.egb")
        .expect("synthesized city.egb entry");
    assert_eq!(egb.resource, retail.city_state());
    assert_eq!(egb.origin, EntryOrigin::Synthesized);
    assert_eq!(&egb.data[..2], &[0x1f, 0x8b], "gzip record");
    // Authored masks (class 1024²) are resampled 2×2 sum/4 to the 512² eco-side maps
    // carried in the synthesized state. Fixture masks: coal[0..3]=100,200,300 and ore[0]=10, so
    // coal cells 0,1 = (100+200)/4 = 75 and (300+0)/4 = 75; ore cell 0 = 10/4 = 2.
    let mut coal_words = vec![0_u16; 1024 * 1024];
    coal_words[0] = 100;
    coal_words[1] = 200;
    coal_words[2] = 300;
    let coal = masks_downsample(&coal_words, 1024, 512).expect("coal downsample");
    let mut ore_words = vec![0_u16; 1024 * 1024];
    ore_words[0] = 10;
    let ore = masks_downsample(&ore_words, 1024, 512).expect("ore downsample");
    assert_eq!(coal[0], 75);
    assert_eq!(coal[1], 75);
    assert_eq!(coal[2], 0);
    assert_eq!(ore[0], 2);
    assert_eq!(ore[1], 0);
    let masks = DepositLayerMasks {
        coal: Some(&coal),
        ore: Some(&ore),
        oil: None,
        water: None,
    };
    // The zero region terrain derives a zero city F0 field, and the synthesized terrain EcoMap
    // layer carries those derived words (0 here) instead of the stock 5695 default.
    let fixture_height = vec![0_u16; 512 * 512];
    let expected_maps =
        city_state_maps_with_terrain(512, &masks, Some(&fixture_height)).expect("state maps");
    let expected_raw = simoder_mods::schema4::encode_synthesized_city_state(
        &expected_maps,
        STRUCTURAL_CITY_ENVIRONMENT,
    )
    .expect("synthesized donor-shape state");
    assert_eq!(egb.data, gzip_state(&expected_raw));
    let donor_raw = simoder_mods::schema4::encode_donor_city_state_with_environment(
        &expected_maps,
        STRUCTURAL_CITY_ENVIRONMENT,
    )
    .expect("donor parity state");
    assert_ne!(
        donor_raw, expected_raw,
        "synthesized state stages deposit bins over the unpatched donor stock tail"
    );
    assert_eq!(expected_raw.len(), CITY_STATE_RAW_BYTES);
    let raw = gunzip_state(&egb.data).expect("gunzip");
    assert_eq!(raw, expected_raw);
    let (header, maps, offset) = decode_state_prefix(&raw).expect("state prefix");
    // Synthesized city state header env = allocated first-city environment (0x534D0000), not the
    // shipped donor 0xE11F2425; the shipped encoder remains the parity path.
    assert_eq!(
        header,
        StateHeader::shipped(
            STRUCTURAL_CITY_ENVIRONMENT,
            simoder_mods::schema4::CITY_STATE_NEXT_UID
        )
    );
    assert_eq!(STRUCTURAL_CITY_ENVIRONMENT, 0x534D_0000);
    assert_ne!(
        header.environment,
        simoder_mods::schema4::CITY_STATE_ENVIRONMENT
    );
    assert_eq!(maps.len(), 33);
    assert!(maps.iter().all(|map| map.side == 512));
    let find = |id: u32| maps.iter().find(|map| map.id == id).expect("layer");
    assert_eq!(
        find(coal_id).values[0],
        75,
        "coal map carries resampled mask"
    );
    assert_eq!(
        find(coal_id).values[1],
        75,
        "coal map carries resampled mask"
    );
    assert_eq!(find(ore_id).values[0], 2, "ore map carries resampled mask");
    assert!(find(oil_id).values.iter().all(|value| *value == 65534));
    assert!(find(water_id).values.iter().all(|value| *value == 65534));
    // Terrain EcoMap layer (0x6F9F6AB3) carries the derived F0 height field (the zero region
    // terrain gives an all-zero F0), replacing the stock 5695 default.
    assert!(find(0x6F9F_6AB3).values.iter().all(|value| *value == 0));
    assert_eq!(maps, expected_maps);
    assert_eq!(offset, 52 + 34_603_536);
    assert_eq!(raw.len() - offset, 44_520);
    // Repeated synthesis is byte-identical.
    let again = synthesize_region(dir.path(), "simoder.superflat-region", &region).expect("repeat");
    assert_eq!(again.package_digest, synthesized.package_digest);
}

#[test]
fn a_non_eight_km_city_synthesizes_a_side_generic_state() {
    let _ = common::game_data::ensure_game_data();
    use common::schema4::{grayscale16_png, manifest, write};

    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(root, "mod.toml", manifest(&["superflat"]).as_bytes());
    write(
        root,
        "regions/superflat/region.toml",
        b"name = \"superflat\"\nlevelNameKey = \"region.superflat.name\"\n\
          levelDescriptionKey = \"region.superflat.description\"\nicon = \"images/icon.png\"\n\
          widthMeters = 8192\nheightMeters = 8192\n\n[imageSlots]\n\
          \"ui.thumb\" = \"images/thumb.png\"\n\"ui.isometricMap\" = \"images/map.png\"\n",
    );
    write(
        root,
        "regions/superflat/cities/small/city.toml",
        b"name = \"small\"\nnameKey = \"city.small.name\"\ndescriptionKey = \"city.small.description\"\n\
          icon = \"images/city.png\"\nwidthMeters = 4096\nheightMeters = 4096\n\
          rasterWidth = 1024\nrasterHeight = 1024\ndeposits = []\n",
    );
    let png_1 = grayscale16_png(1, 1);
    for image in [
        "images/icon.png",
        "images/thumb.png",
        "images/map.png",
        "images/city.png",
    ] {
        write(root, image, &png_1);
    }
    write_region_terrain(root, "superflat");
    let region = only_region(root);

    // The 4 km city synthesizes a side-generic state: 256² maps and zones, the scaled donor
    // fallback tail (16 highway segments, edge markers at x=1024, y=±2048) and the 19,844-byte city
    // zone stock tail.
    let synthesized =
        synthesize_region(root, "simoder.small", &region).expect("4 km city synthesizes");
    let egb = synthesized
        .plan
        .entries
        .iter()
        .find(|entry| entry.role() == "city.egb")
        .expect("synthesized city.egb entry");
    assert_eq!(egb.origin, EntryOrigin::Synthesized);
    let raw = gunzip_state(&egb.data).expect("synthesized gzip record");
    let (header, maps, offset) = decode_state_prefix(&raw).expect("state prefix");
    assert_eq!(header.next_uid, 1063, "donor 14-record unit table next uid");
    assert_eq!(maps.len(), 33);
    assert!(maps.iter().all(|map| map.side == 256), "4 km EcoMap side");
    let (table, table_len) = UnitTable::parse_prefix(&raw[offset..]).expect("unit table");
    assert_eq!(table.units.len(), 14);
    let edge_markers: Vec<_> = table
        .units
        .iter()
        .filter(|unit| unit.id == 0x22DD_0345)
        .collect();
    assert_eq!(edge_markers.len(), 2);
    assert_eq!(edge_markers[0].position, [1024.0, -2048.0, -846.0]);
    assert_eq!(edge_markers[1].position, [1024.0, 2048.0, -846.0]);
    assert_eq!(edge_markers[0].map_x, 0.75, "normalized UV stays fixed");
    assert_eq!(edge_markers[0].map_y, 0.0);
    let (path_set, path_len) =
        decode_pathset_prefix(&raw[offset + table_len..]).expect("highway path set");
    assert_eq!(path_set.points.len(), 17, "16 segments for 4 km");
    assert_eq!(path_set.points[0], [1024.0, -2048.0, -846.0]);
    assert_eq!(path_set.points[16], [1024.0, 2048.0, -846.0]);
    let zones_at = offset + table_len + path_len;
    let zone_words: Vec<u32> = raw[zones_at..zones_at + 24]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|chunk| u32::from_be_bytes(*chunk))
        .collect();
    assert_eq!(
        zone_words,
        vec![4, 4, 3, 0, 0x79D3_5EC4, 256],
        "zones follow the 4 km map side"
    );
    assert_eq!(
        raw.len() - zones_at,
        24 + 256 * 12 + 19_844,
        "side-generic zone rows + pinned city stock tail"
    );
}

#[test]
fn a_city_without_an_icon_reuses_the_region_thumb_as_its_claim_card_image() {
    let dir = synthesis_fixture(true);
    let text = city_toml("superflat-city").replace("icon = \"images/city.png\"\n", "");
    assert!(!text.contains("icon ="));
    write(
        dir.path(),
        "regions/superflat/cities/superflat-city/city.toml",
        text.as_bytes(),
    );
    let region = load_region(dir.path());
    let retail = RetailTemplate::for_region("superflat");
    let synthesized = synthesize_region(dir.path(), "simoder.superflat-region", &region)
        .expect("synthetic region synthesizes");
    let entry = synthesized
        .plan
        .entries
        .iter()
        .find(|entry| entry.role() == "city.zoom")
        .expect("fallback claim-card image entry");
    assert_eq!(entry.resource, retail.city_zoom(STRUCTURAL_CITY_UID));
    assert_eq!(
        entry.data,
        std::fs::read(dir.path().join("images/thumb.png")).expect("fixture thumb")
    );
    assert!(
        !synthesized
            .plan
            .entries
            .iter()
            .any(|entry| entry.role() == "city.icon"),
        "no authored icon means no city.icon entry"
    );
}

#[test]
fn merged_locale_table_carries_retail_compatible_tile_name_aliases() {
    let _ = common::game_data::ensure_game_data();
    // Create Game tile label lookup: the legacy merged locale table keyed the display text by
    // `fnv1_lower("{slug}_region_name")` etc. (shipped `openscp_halfcoast_region_name` ->
    // 0x384614f4, `..._region_description` -> 0x2d9fdcc1, `..._city_name` -> 0x944da9f3,
    // `..._city_description` -> 0xffed1a1c). Schema 4 emits the canonical keys AND these
    // retail-compatible alias keys (plus the region-name key matching `localizedName`), carrying
    // the resolved display text, so the declared template's tile shows "Half Coast".
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    let region = "superflat";
    let city = "superflat-city";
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
    write(
        root,
        &format!("regions/{region}/locale/en.toml"),
        b"\"region.superflat.name\" = \"Half Coast\"\n\
          \"region.superflat.description\" = \"An eight-kilometre coast with one city.\"\n",
    );
    write(
        root,
        &format!("regions/{region}/cities/{city}/locale/en.toml"),
        b"\"city.superflat-city.name\" = \"East Shore\"\n\
          \"city.superflat-city.description\" = \"A highway crosses the eastern half.\"\n",
    );
    let region_source = only_region(root);
    let plan = plan_region(root, &region_source).expect("plan builds");
    let entry = plan
        .entries
        .iter()
        .find(|entry| entry.role() == "locale.en")
        .expect("locale.en entry");
    let text = std::str::from_utf8(&entry.data)
        .expect("locale payload UTF-8")
        .trim_start_matches('\u{feff}');
    let table: std::collections::BTreeMap<String, String> =
        serde_json::from_str(text).expect("locale table JSON");
    let lookup = |key: &str| -> Option<&str> {
        table
            .get(&format!("0x{:08x}", simoder_core::fnv1_name_hash(key)))
            .map(String::as_str)
    };
    // Canonical Schema 4 keys.
    assert_eq!(lookup("region.superflat.name"), Some("Half Coast"));
    assert_eq!(
        lookup("region.superflat.description"),
        Some("An eight-kilometre coast with one city.")
    );
    assert_eq!(lookup("city.superflat-city.name"), Some("East Shore"));
    assert_eq!(
        lookup("city.superflat-city.description"),
        Some("A highway crosses the eastern half.")
    );
    // Retail-compatible aliases: legacy slug keys + the region name (`localizedName` hash).
    assert_eq!(lookup("superflat_region_name"), Some("Half Coast"));
    assert_eq!(lookup("superflat"), Some("Half Coast"));
    assert_eq!(
        lookup("superflat_region_description"),
        Some("An eight-kilometre coast with one city.")
    );
    assert_eq!(lookup("superflat_city_name"), Some("East Shore"));
    assert_eq!(
        lookup("superflat_city_description"),
        Some("A highway crosses the eastern half.")
    );
    // The legacy shipped key preimages (pinned evidence) hash to the shipped table keys.
    assert_eq!(
        simoder_core::fnv1_name_hash("openscp_halfcoast_region_name"),
        0x3846_14F4
    );
    assert_eq!(
        simoder_core::fnv1_name_hash("openscp_halfcoast_region_description"),
        0x2D9F_DCC1
    );
    assert_eq!(
        simoder_core::fnv1_name_hash("openscp_halfcoast_city_name"),
        0x944D_A9F3
    );
    assert_eq!(
        simoder_core::fnv1_name_hash("openscp_halfcoast_city_description"),
        0xFFED_1A1C
    );
    // Deterministic payload.
    let again = plan_region(root, &region_source).expect("second plan");
    assert_eq!(
        again
            .entries
            .iter()
            .find(|entry| entry.role() == "locale.en")
            .unwrap()
            .data,
        entry.data
    );
}
