//! Multi-city synthesis/emission for a mixed-size region (`2×2 km + 3×4 km`).
//!
//! Covers the per-city environment/uid assignment, the class→F0 downsample (authored 1024²
//! → policy F0 side 256/512), the per-city state pool TGI, per-city environment props, the
//! multi-city template binding and city-list positions, the declaration icon fractions, and the
//! non-8 km state-map side/stock policy, and side-generic synthesized city states without an
//! side-generic synthesized states for a MixedSizes (2/4 km) and a Confluence-shaped (5 × 2 km)
//! descriptor (mods never ship authored `city.egb`).

mod common;

use common::schema4::*;
use common::symbols::{property_id, type_id};
use simoder_formats::{Kind, MemoryPackage, PropertyFile, Value};
use simoder_mods::schema4::{
    CITY_ENVIRONMENT_INDEX_HASH, CITY_STATE_NEXT_UID, CityBinding, DepositLayerMasks, EntryOrigin,
    RetailTemplate, SIMODER_CITY_UID_BASE, SIMODER_ENVIRONMENT_BASE, StateHeader, SynthesisBinding,
    UnitTable, binding_payload_for_cities, city_list_payload_for_cities, city_state_instances,
    city_state_maps, decode_pathset_prefix, decode_state_prefix, encode_state_prefix, gunzip_state,
    stock_layer_default, synthesize_region_with_binding,
};

const REGION: &str = "mixed";
/// `(city, width_meters, x_meters, y_meters)` in region-map order; two 2 km cities share the
/// remaining 4 km quadrant beside three 4 km cities (boxes only touch).
const CITIES: [(&str, u32, f32, f32); 5] = [
    ("two-a", 2048, 1024.0, -3072.0),
    ("two-b", 2048, 3072.0, -3072.0),
    ("four-a", 4096, -2048.0, 2048.0),
    ("four-b", 4096, 2048.0, 2048.0),
    ("four-c", 4096, -2048.0, -2048.0),
];

fn region_toml() -> String {
    let mut map = String::from("\n[map]\n");
    for (city, _, x, y) in CITIES {
        map.push_str(&format!(
            "\n[[map.cities]]\ncity = \"{city}\"\nxMeters = {x}\nyMeters = {y}\n"
        ));
    }
    format!(
        "name = \"{REGION}\"\n\
         levelNameKey = \"region.{REGION}.name\"\n\
         levelDescriptionKey = \"region.{REGION}.description\"\n\
         icon = \"images/icon.png\"\n\
         widthMeters = 8192\n\
         heightMeters = 8192\n\
         \n\
         [imageSlots]\n\
         \"ui.thumb\" = \"images/thumb.png\"\n\
         \"ui.isometricMap\" = \"images/map.png\"\n\
         {map}"
    )
}

fn city_toml(city: &str, side: u32) -> String {
    format!(
        "name = \"{city}\"\n\
         nameKey = \"city.{city}.name\"\n\
         descriptionKey = \"city.{city}.description\"\n\
         icon = \"images/city.png\"\n\
         widthMeters = {side}\n\
         heightMeters = {side}\n\
         rasterWidth = 1024\n\
         rasterHeight = 1024\n\
         deposits = []\n"
    )
}

fn fixture() -> (tempfile::TempDir, simoder_mods::schema4::RegionSource) {
    fixture_with([2048, 2048, 4096, 4096, 4096])
}

/// Build the five-city descriptor with the given city extents. The side-generic synthesizer
/// builds every city state from the descriptor alone (no authored state).
fn fixture_with(sides: [u32; 5]) -> (tempfile::TempDir, simoder_mods::schema4::RegionSource) {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(root, "mod.toml", manifest(&[REGION]).as_bytes());
    write(
        root,
        &format!("regions/{REGION}/region.toml"),
        region_toml().as_bytes(),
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
    let region_side = REGION_TERRAIN_FIELD_PX as usize;
    let mut terrain = vec![0_u16; region_side * region_side];
    for ((city, _, x, y), side) in CITIES.iter().zip(sides) {
        let city_dir = format!("regions/{REGION}/cities/{city}");
        write(
            root,
            &format!("{city_dir}/city.toml"),
            city_toml(city, side).as_bytes(),
        );
        // The region terrain stamps each aligned city box with its constant F0 word (5696 for
        // 2 km, 5700 for 4 km); the city F0 is the 8 m/px crop of that box.
        let word = if side == 2048 { 5696_u16 } else { 5700_u16 };
        stamp_region_city_f0(&mut terrain, f64::from(*x), f64::from(*y), side, |_, _| {
            word
        });
    }
    write_region_terrain_words(root, REGION, &terrain);
    let region = only_region(root);
    (dir, region)
}

fn f0_side(payload: &[u8]) -> u32 {
    u32::from_be_bytes([payload[4], payload[5], payload[6], payload[7]])
}

#[test]
fn mixed_size_region_emits_all_cities_with_per_city_identity_and_f0_downsample() {
    let _ = common::game_data::ensure_game_data();
    let (_dir, region) = fixture();
    let binding = SynthesisBinding::defaults_for(&region);
    let synthesized =
        synthesize_region_with_binding(_dir.path(), "simoder.mixed-region", &region, &binding)
            .expect("mixed-size region synthesizes");
    let entries = &synthesized.plan.entries;
    let retail = RetailTemplate::for_region(REGION);
    let catalog = retail.catalog_group();
    let pool = city_state_instances(CITIES.len()).expect("pinned 5-city state pool");
    let state_pairs: Vec<(u32, u32)> = binding
        .cities
        .iter()
        .zip(pool)
        .map(|(city, instance)| (city.city_uid, *instance))
        .collect();
    let positions: Vec<(u32, u32, [f32; 2])> = binding
        .cities
        .iter()
        .map(|city| {
            let (_, _, x, y) = CITIES
                .iter()
                .find(|(name, _, _, _)| *name == city.city)
                .expect("fixture city");
            (city.city_uid, city.environment, [*x, *y])
        })
        .collect();

    // Every city has its own declaration, F0 terrain, opaque state, and environment prop.
    assert_eq!(
        entries
            .iter()
            .filter(|entry| entry.role() == "city.declaration")
            .count(),
        5
    );
    assert_eq!(
        entries
            .iter()
            .filter(|entry| entry.role() == "terrain.height")
            .count(),
        5
    );
    assert_eq!(
        entries
            .iter()
            .filter(|entry| entry.role() == "city.egb")
            .count(),
        5
    );
    assert_eq!(
        entries
            .iter()
            .filter(|entry| entry.role() == "city.environment")
            .count(),
        5
    );

    for (city_name, side, _, _) in CITIES.iter() {
        // `region.cities` order is the validator's canonical (directory/name) order; the binding
        // and the state pool follow that order, not the authored `[map]` order.
        let index = region
            .cities
            .iter()
            .position(|city| city.name == *city_name)
            .unwrap_or_else(|| panic!("missing region city {city_name}"));
        let expected_env = binding.cities[index].environment;
        let f0 = entries
            .iter()
            .find(|entry| entry.role() == "terrain.height" && entry.city() == Some(*city_name))
            .unwrap_or_else(|| panic!("missing F0 for {city_name}"));
        // City F0 = type.raster16:<allocated env>:8238C400 (constant instance, per-city group).
        assert_eq!(f0.resource.type_id, type_id("type.raster16"));
        assert_eq!(f0.resource.group, expected_env);
        assert_eq!(f0.resource.instance, 0x8238_C400);
        // Policy F0 side = side/8: 256 for 2 km, 512 for 4 km; downsample from authored 1024².
        let expected_side = side / 8;
        assert_eq!(f0_side(&f0.data), expected_side, "{city_name} F0 side");
        assert_eq!(
            f0.data.len(),
            20 + (expected_side as usize) * (expected_side as usize) * 2
        );
        // Every F0 word is the constant downsample of the authored 1024² field.
        let word = if *side == 2048 { 5696_u16 } else { 5700_u16 };
        assert!(
            f0.data[20..]
                .as_chunks::<2>()
                .0
                .iter()
                .all(|bytes| u16::from_le_bytes(*bytes) == word),
            "{city_name} F0 downsample words"
        );

        // City state is the pinned per-city pool instance under the catalog group and is
        // synthesized from the descriptor (gzip state, never authored).
        let egb = entries
            .iter()
            .find(|entry| entry.role() == "city.egb" && entry.city() == Some(*city_name))
            .unwrap_or_else(|| panic!("missing city.egb for {city_name}"));
        assert_eq!(egb.resource.type_id, type_id("type.egb_state"));
        assert_eq!(egb.resource.group, catalog);
        assert_eq!(egb.resource.instance, pool[index]);
        assert_eq!(
            egb.origin,
            EntryOrigin::Synthesized,
            "{city_name} state origin"
        );
        assert_eq!(&egb.data[..2], &[0x1F, 0x8B], "{city_name} state gzip");

        // Per-city environment property group = allocated environment.
        let env_prop = entries
            .iter()
            .find(|entry| entry.role() == "city.environment" && entry.city() == Some(*city_name))
            .unwrap_or_else(|| panic!("missing city.environment for {city_name}"));
        assert_eq!(env_prop.resource, {
            let mut tgi = retail.city_environment();
            tgi.group = expected_env;
            tgi
        });
        // `1B53D525` is the city's 0-based city-list index; native `cTerrainGfx` setup reads it
        // as the city terrain map index, so each city must carry its own index (not a constant 0).
        let env_fields = PropertyFile::parse(&env_prop.data).expect("city environment prop parses");
        let map_index = env_fields
            .values
            .iter()
            .find(|property| property.hash == CITY_ENVIRONMENT_INDEX_HASH)
            .expect("city environment index field");
        assert_eq!(
            map_index.kind,
            Kind::Scalar(Value::Int32(index as i32)),
            "{city_name} environment terrain map index"
        );
    }

    // Multi-city template binding: region state + the five pool state keys; uids [0, uid...].
    let binding_entry = entries
        .iter()
        .find(|entry| entry.role() == "region.template-binding")
        .expect("template binding");
    assert_eq!(binding_entry.resource, retail.bindings());
    assert_eq!(
        binding_entry.data,
        binding_payload_for_cities(&retail, &state_pairs),
        "binding keys/state pool/uids"
    );

    // City list: every city's uid/env/Vector2 region-map position, aligned by city order.
    let city_list = entries
        .iter()
        .find(|entry| entry.role() == "region.city-list")
        .expect("city list");
    assert_eq!(city_list.resource, retail.city_list());
    assert_eq!(
        city_list.data,
        city_list_payload_for_cities(&retail, &positions)
    );

    // Retail declaration map + canonical mapGeometry carry every city and the ADR-0004 icon
    // fractions (city extent / region extent: 0.25 for 2 km, 0.5 for 4 km).
    let declaration = entries
        .iter()
        .find(|entry| entry.role() == "region.declaration")
        .expect("declaration");
    let declaration: serde_json::Value =
        serde_json::from_slice(&declaration.data).expect("declaration JSON");
    assert_eq!(
        declaration["map"]["cities"]
            .as_array()
            .expect("map cities")
            .len(),
        5
    );
    let geometry = declaration["mapGeometry"]["cities"]
        .as_array()
        .expect("mapGeometry cities");
    assert_eq!(geometry.len(), 5);
    for (city, side, x, y) in CITIES.iter() {
        let city_json = geometry
            .iter()
            .find(|entry| entry["city"] == *city)
            .unwrap_or_else(|| panic!("missing mapGeometry entry for {city}"));
        assert_eq!(city_json["city"], *city);
        assert_eq!(city_json["xMeters"], *x as f64);
        assert_eq!(city_json["yMeters"], *y as f64);
        let fraction = f64::from(*side) / 8192.0;
        assert!((city_json["icon"]["widthFraction"].as_f64().unwrap() - fraction).abs() < 1e-6);
        assert!((city_json["icon"]["heightFraction"].as_f64().unwrap() - fraction).abs() < 1e-6);
        let uid = binding
            .cities
            .iter()
            .find(|bound| bound.city == *city)
            .expect("binding city")
            .city_uid
            .to_string();
        let map_city = declaration["map"]["cities"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["uid"] == uid)
            .unwrap_or_else(|| panic!("missing retail map city for {city}"));
        // Regions within the retail 16 km claim-map frame keep canonical region-space metres
        // (retail Confluence is 8 km with raw city coordinates); mapGeometry and the city-list
        // keep the same metres.
        assert_eq!(map_city["x"], *x as i64);
        assert_eq!(map_city["y"], *y as i64);
    }

    // Synthesized package contains every Package-delivered planned entry; state entries are
    // overlay-delivered and never serialized into the derived package (split).
    let package = MemoryPackage::parse(&synthesized.package).expect("package parses");
    let package_entries = entries
        .iter()
        .filter(|entry| entry.delivery == simoder_mods::schema4::Delivery::Package)
        .count();
    assert_eq!(package.entries().len(), package_entries);
    assert!(
        package
            .entries()
            .iter()
            .all(|entry| entry.id.type_id != type_id("type.egb_state")),
        "T2: package carries no EGB state entries"
    );
    assert_eq!(
        synthesized.states.len(),
        entries
            .iter()
            .filter(|entry| entry.delivery.is_overlay())
            .count(),
        "every overlay state entry is generated"
    );
    assert_eq!(
        synthesized
            .plan
            .derived
            .iter()
            .filter(|a| a.role() == "terrain.control")
            .count(),
        5
    );
    assert_eq!(
        synthesized
            .plan
            .derived
            .iter()
            .filter(|a| a.role() == "terrain.normal")
            .count(),
        5
    );
}

#[test]
fn reordered_allocated_binding_aligns_env_props_and_city_list_by_region_city_index() {
    let _ = common::game_data::ensure_game_data();
    let (_dir, region) = fixture();
    let count = region.cities.len();
    assert_eq!(count, CITIES.len());
    // Allocate env/uid in `region.cities` order, then rotate the binding vector so
    // `binding.cities` order differs from `region.cities` order at every index.
    let mut binding = SynthesisBinding {
        cities: region
            .cities
            .iter()
            .enumerate()
            .map(|(index, city)| CityBinding {
                city: city.name.clone(),
                environment: SIMODER_ENVIRONMENT_BASE + index as u32,
                city_uid: SIMODER_CITY_UID_BASE + index as u32,
            })
            .collect(),
        great_work_uids: Vec::new(),
        region_slot: None,
    };
    binding.cities.rotate_left(1);
    for index in 0..count {
        assert_ne!(
            binding.cities[index].city, region.cities[index].name,
            "binding must be reordered relative to region.cities"
        );
        // A regression that reads `binding.cities[index].environment` instead of the
        // `region.cities[index]`-bound environment would select the next city's environment and
        // fail the per-index assertions below.
        assert_ne!(
            binding.cities[index].environment,
            SIMODER_ENVIRONMENT_BASE + index as u32,
            "old binding.cities[index] lookup must disagree with the region index"
        );
    }

    let synthesized =
        synthesize_region_with_binding(_dir.path(), "simoder.mixed-region", &region, &binding)
            .expect("reordered allocation synthesizes");
    let entries = &synthesized.plan.entries;

    // Parse the city-list env/uid arrays; both are aligned to the `region.cities` index.
    let city_list = entries
        .iter()
        .find(|entry| entry.role() == "region.city-list")
        .expect("city list");
    let city_list = PropertyFile::parse(&city_list.data).expect("city-list properties parse");
    let list_envs: Vec<u32> = city_list
        .get(property_id("prop.city_list.environments"))
        .and_then(|property| property.array())
        .expect("city-list environment array")
        .iter()
        .map(|value| match value {
            Value::UInt32(environment) => *environment,
            other => panic!("unexpected city-list environment value {other:?}"),
        })
        .collect();
    let list_uids: Vec<String> = city_list
        .get(property_id("prop.city_list.uids"))
        .and_then(|property| property.array())
        .expect("city-list uid array")
        .iter()
        .map(|value| match value {
            Value::String8(uid) => uid.clone(),
            other => panic!("unexpected city-list uid value {other:?}"),
        })
        .collect();
    assert_eq!(list_envs.len(), count);
    assert_eq!(list_uids.len(), count);

    for (index, city) in region.cities.iter().enumerate() {
        let expected_env = SIMODER_ENVIRONMENT_BASE + index as u32;
        let expected_uid = SIMODER_CITY_UID_BASE + index as u32;
        // The environment prop for the city at `region.cities[index]` is keyed by that city's
        // allocated environment and carries its 0-based city-list index.
        let env_prop = entries
            .iter()
            .find(|entry| {
                entry.role() == "city.environment" && entry.city() == Some(city.name.as_str())
            })
            .unwrap_or_else(|| panic!("missing city.environment for {}", city.name));
        assert_eq!(
            env_prop.resource.group, expected_env,
            "{} environment prop group",
            city.name
        );
        let env_fields = PropertyFile::parse(&env_prop.data).expect("city environment prop parses");
        let map_index = env_fields
            .values
            .iter()
            .find(|property| property.hash == CITY_ENVIRONMENT_INDEX_HASH)
            .expect("city environment index field");
        assert_eq!(
            map_index.kind,
            Kind::Scalar(Value::Int32(index as i32)),
            "{} environment terrain map index",
            city.name
        );

        // Native `mCityGroupIds[index]` contract: the city-list payload entry at this
        // `region.cities` index carries the same env group as the env prop emitted for the index.
        assert_eq!(
            list_envs[index], env_prop.resource.group,
            "{} city-list env at index {index}",
            city.name
        );
        assert_eq!(
            list_envs[index], expected_env,
            "{} city-list env",
            city.name
        );
        assert_eq!(
            list_uids[index],
            expected_uid.to_string(),
            "{} city-list uid at index {index}",
            city.name
        );
    }
}

#[test]
fn non_eight_km_city_state_maps_use_their_own_eco_side_and_stock_defaults() {
    // / state policy: eco side = side/16 (2 km → 128, 4 km → 256, 8 km → 512)
    // non-overridden layers take the stock defaults (`0x6F9F6AB3` terrain = 5695).
    assert_eq!(stock_layer_default(0x6F9F_6AB3), 5695);
    for (side_meters, eco_side) in [(2048_u32, 128_u32), (4096, 256), (8192, 512)] {
        let maps = city_state_maps(eco_side, &DepositLayerMasks::empty()).expect("city maps");
        assert_eq!(maps.len(), 33);
        assert!(
            maps.iter().all(|map| map.side == eco_side),
            "{side_meters} m map sides"
        );
        let terrain = maps
            .iter()
            .find(|map| map.id == 0x6F9F_6AB3)
            .expect("terrain layer");
        assert!(terrain.values.iter().all(|&value| value == 5695));
        // Save/load round-trip of the local state map table at the city's own side.
        let raw = encode_state_prefix(
            &StateHeader::shipped(0x534D_0000 + side_meters, CITY_STATE_NEXT_UID),
            &maps,
        )
        .expect("encode state prefix");
        let (header, decoded, consumed) = decode_state_prefix(&raw).expect("decode state prefix");
        assert_eq!(consumed, raw.len());
        assert_eq!(header.environment, 0x534D_0000 + side_meters);
        assert_eq!(decoded.len(), 33);
        assert!(decoded.iter().all(|map| map.side == eco_side));
        assert_eq!(decoded, maps);
    }
    // City F0 side for the same ladder is side/8 (256/512/1024), not the authored 1024² class.
}

#[test]
fn existing_eight_km_single_city_synthesizes_its_donor_state_and_f0_unchanged() {
    let _ = common::game_data::ensure_game_data();
    // The 8 km single-city path remains the shipped-identity anchor: F0 side 1024, synthesized
    // (not authored) gzipped state, and the pool[0] state TGI (`031BDB87`).
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(root, "mod.toml", manifest(&["superflat"]).as_bytes());
    write_region(
        root,
        "superflat",
        &region_toml_for("superflat"),
        "superflat-city",
        &city_toml("superflat-city", 8192),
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
    let synthesized = synthesize_region_with_binding(
        root,
        "simoder.superflat-region",
        &region,
        &SynthesisBinding::shipped_single_city("superflat-city"),
    )
    .expect("8 km single city synthesizes");
    let entries = &synthesized.plan.entries;
    let f0 = entries
        .iter()
        .find(|entry| entry.role() == "terrain.height")
        .expect("F0");
    assert_eq!(f0_side(&f0.data), 1024);
    let retail = RetailTemplate::for_region("superflat");
    assert_eq!(f0.resource.type_id, type_id("type.raster16"));
    assert_eq!(f0.resource.instance, 0x8238_C400);
    assert_eq!(
        f0.resource.group,
        simoder_mods::schema4::CITY_STATE_ENVIRONMENT
    );
    let _ = retail;
    let egb = entries
        .iter()
        .find(|entry| entry.role() == "city.egb")
        .expect("state");
    assert_eq!(egb.origin, simoder_mods::schema4::EntryOrigin::Synthesized);
    let raw = gunzip_state(&egb.data).expect("gzip state");
    let (_, maps, _) = decode_state_prefix(&raw).expect("state prefix");
    assert!(maps.iter().all(|map| map.side == 512));
}

/// Region TOML without authored `[map]` (single-city 8 km). `[map]` is optional; the 5-city
/// `region_toml` above carries positions and must not leak into the single-city case.
fn region_toml_for(name: &str) -> String {
    format!(
        "name = \"{name}\"\n\
         levelNameKey = \"region.{name}.name\"\n\
         levelDescriptionKey = \"region.{name}.description\"\n\
         icon = \"images/icon.png\"\n\
         widthMeters = 8192\n\
         heightMeters = 8192\n\
         \n\
         [imageSlots]\n\
         \"ui.thumb\" = \"images/thumb.png\"\n\
         \"ui.isometricMap\" = \"images/map.png\"\n"
    )
}

/// Assert a five-city descriptor with the given extents synthesizes every city state with no
/// authored `city.egb`: side-correct EcoMaps/zones, the 14-record scaled donor fallback unit table
/// (edge markers at `x = side/4`, `y = ±side/2`, X/Y within the city half extent), the scaled
/// highway path set (`side/256` segments) and the pinned 19,844-byte city zone stock tail.
fn assert_descriptor_synthesizes_without_authored_states(sides: [u32; 5]) {
    let (_dir, region) = fixture_with(sides);
    let binding = SynthesisBinding::defaults_for(&region);
    let synthesized =
        synthesize_region_with_binding(_dir.path(), "simoder.mixed-region", &region, &binding)
            .expect("descriptor without authored city.egb synthesizes");
    let entries: Vec<_> = synthesized
        .plan
        .entries
        .iter()
        .filter(|entry| entry.role() == "city.egb")
        .collect();
    assert_eq!(entries.len(), 5);
    for entry in entries {
        let city = entry.city().expect("city state has a city");
        let index = CITIES
            .iter()
            .position(|(name, _, _, _)| *name == city)
            .unwrap_or_else(|| panic!("city {city}"));
        let side = sides[index];
        assert_eq!(entry.origin, EntryOrigin::Synthesized, "{city}");
        let raw = gunzip_state(&entry.data).expect("city state gzip");
        let (header, maps, offset) = decode_state_prefix(&raw).expect("state prefix");
        let expected_env = binding
            .cities
            .iter()
            .find(|bound| bound.city == city)
            .expect("binding city")
            .environment;
        assert_eq!(header.environment, expected_env, "{city} allocated env");
        let eco_side = side / 16;
        assert_eq!(maps.len(), 33);
        assert!(
            maps.iter().all(|map| map.side == eco_side),
            "{city} EcoMap side {eco_side}"
        );
        let (table, table_len) = UnitTable::parse_prefix(&raw[offset..]).expect("unit table");
        assert_eq!(table.units.len(), 14, "{city} donor fallback table");
        assert_eq!(header.next_uid, table.next_uid(), "{city} next uid");
        let half = side as f32 / 2.0;
        let edge_markers: Vec<_> = table
            .units
            .iter()
            .filter(|unit| unit.id == 0x22DD_0345)
            .collect();
        assert_eq!(edge_markers.len(), 2, "{city} edge markers");
        assert_eq!(edge_markers[0].position, [half / 2.0, -half, -846.0]);
        assert_eq!(edge_markers[1].position, [half / 2.0, half, -846.0]);
        assert!(
            table
                .units
                .iter()
                .all(|unit| unit.position[0].abs() <= half && unit.position[1].abs() <= half),
            "{city} units stay inside the city box"
        );
        let (path_set, path_len) =
            decode_pathset_prefix(&raw[offset + table_len..]).expect("highway path set");
        assert_eq!(
            path_set.points.len() as u32,
            side / 256 + 1,
            "{city} highway segments"
        );
        assert_eq!(path_set.points[0], [half / 2.0, -half, -846.0]);
        let zones_at = offset + table_len + path_len;
        let zone_side = u32::from_be_bytes(
            raw[zones_at + 20..zones_at + 24]
                .try_into()
                .expect("zone side word"),
        );
        assert_eq!(zone_side, eco_side, "{city} zone rows");
        assert_eq!(
            raw.len() - zones_at,
            24 + eco_side as usize * 12 + 19_844,
            "{city} zones rows + pinned city stock tail"
        );
    }
}

#[test]
fn mixed_size_descriptor_synthesizes_city_states_without_authored_city_egb() {
    let _ = common::game_data::ensure_game_data();
    assert_descriptor_synthesizes_without_authored_states([2048, 2048, 4096, 4096, 4096]);
}

#[test]
fn confluence_2km_descriptor_synthesizes_city_states_without_authored_city_egb() {
    let _ = common::game_data::ensure_game_data();
    assert_descriptor_synthesizes_without_authored_states([2048; 5]);
}
