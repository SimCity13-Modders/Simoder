//! Loader-bridge tests: schema-4 mod routing, the
//! `RegionDeclaration` adapter, and the strict allocation-state TOON codec.

mod common;

use std::collections::BTreeMap;

use common::schema4::*;
use serde::Serialize;
use simoder_formats::region_profile::{LayerVariant, RasterFamily};
use simoder_formats::toon_to_string;
use simoder_mods::schema4::{
    ALLOCATION_STATE_SCHEMA, AllocationState, AllocationStateError, DeclarationAdapterError,
    ModRoute, Schema4MountInput, decode_allocation_state, derived_cache_label, detect_mod_route,
    encode_allocation_state, load_allocation_state, prepare_schema4_mod, prepare_schema4_mods,
    region_declaration, write_allocation_state,
};

#[test]
fn routing_classifies_schema4_legacy_and_neither() {
    // Valid `mod.toml` with `schemaVersion = 4`.
    let schema4 = valid_mod();
    assert_eq!(detect_mod_route(schema4.path()), ModRoute::Schema4);
    assert!(ModRoute::Schema4.is_schema4());
    assert_eq!(ModRoute::Schema4.as_str(), "schema4");

    // Schema-2/3 manifest routes to the legacy path, with or without `region.toon`.
    let legacy = tempfile::tempdir().expect("temp dir");
    write(
        legacy.path(),
        "mod.toml",
        b"schemaVersion = 3\ncontract = \"simoder.region\"\n[[regions]]\nname = \"x\"\n",
    );
    assert_eq!(detect_mod_route(legacy.path()), ModRoute::Legacy);
    assert!(ModRoute::Legacy.is_legacy());

    // `region.toon` alone (no mod.toml) is the installed legacy declaration.
    let region_toon = tempfile::tempdir().expect("temp dir");
    write(
        region_toon.path(),
        "region.toon",
        b"region: { id: \"x\", resources: [], city: [] }\n",
    );
    assert_eq!(detect_mod_route(region_toon.path()), ModRoute::Legacy);

    // Neither: empty directory, empty mod.toml (no schemaVersion), or an unknown schema.
    let empty = tempfile::tempdir().expect("temp dir");
    assert_eq!(detect_mod_route(empty.path()), ModRoute::Neither);
    let no_version = tempfile::tempdir().expect("temp dir");
    write(
        no_version.path(),
        "mod.toml",
        b"contract = \"simoder.region\"\n",
    );
    assert_eq!(detect_mod_route(no_version.path()), ModRoute::Neither);
    let unknown = tempfile::tempdir().expect("temp dir");
    write(
        unknown.path(),
        "mod.toml",
        b"schemaVersion = 5\ncontract = \"simoder.region\"\n",
    );
    assert_eq!(detect_mod_route(unknown.path()), ModRoute::Neither);
    // `region.toon` plus a schema-5 manifest is still legacy evidence (not schema 4).
    let mixed = tempfile::tempdir().expect("temp dir");
    write(
        mixed.path(),
        "region.toon",
        b"region: { id: \"x\", resources: [], city: [] }\n",
    );
    write(
        mixed.path(),
        "mod.toml",
        b"schemaVersion = 5\ncontract = \"simoder.region\"\n",
    );
    assert_eq!(detect_mod_route(mixed.path()), ModRoute::Legacy);
}

#[test]
fn a_malformed_manifest_declaring_schema4_still_routes_to_schema4_and_reports_a_rule_id() {
    let root = tempfile::tempdir().expect("temp dir");
    let mod_root = root.path().join("simoder.malformed");
    write(
        &mod_root,
        "mod.toml",
        b"schemaVersion = 4 # Schema 4, broken below\n[[regions]\nname = \"broken\"\n",
    );
    // Tolerant scan sees the schemaVersion = 4 declaration even though the TOML is invalid.
    assert_eq!(detect_mod_route(&mod_root), ModRoute::Schema4);
    // On the Schema 4 path the mount reports a FailedMod with a stable RuleId (not "neither").
    let plan = prepare_schema4_mods(
        &[Schema4MountInput {
            mod_root: &mod_root,
            activation_order: 0,
        }],
        &AllocationState::default(),
    );
    assert!(plan.mounted.is_empty());
    assert_eq!(plan.failed_mods.len(), 1);
    assert_eq!(plan.failed_mods[0].mod_id, "simoder.malformed");
    assert_eq!(plan.failed_mods[0].rule.as_str(), "invalid-manifest");
    assert!(plan.log_lines().iter().any(|line| {
        line.contains("schema4-mod-failed mod=simoder.malformed rule=invalid-manifest")
    }));
    // The single-mod entry point surfaces the same mod-level error as `Err`.
    assert!(prepare_schema4_mod(&mod_root, 0, &AllocationState::default()).is_err());
}

#[test]
fn region_declaration_adapter_maps_schema4_region_and_city_identities() {
    let _ = common::game_data::ensure_game_data();
    let root = tempfile::tempdir().expect("temp dir");
    let mod_root = write_complete_mod(root.path(), "simoder.adapter", &["superflat"]);
    let plan = prepare_schema4_mod(&mod_root, 0, &AllocationState::default()).expect("prepares");
    let mounted = &plan.mounted[0];
    let region = only_region(&mod_root);
    let declaration = region_declaration(&region, mounted).expect("declaration");

    assert_eq!(declaration.region_id(), "superflat");
    let expected_label = format!(
        "cache/regions/simoder.adapter/{}/manifest.json",
        mounted.cache_key.digest_hex()
    );
    assert_eq!(derived_cache_label(mounted).expect("label"), expected_label);
    assert_eq!(declaration.resources().len(), 1);
    assert_eq!(declaration.resources()[0], expected_label);
    assert_eq!(declaration.cities().len(), 1);
    let city = &declaration.cities()[0];
    assert_eq!(city.box_id(), "superflat-city", "box id = city name");
    assert_eq!(
        city.environment(),
        0x5352_AFC5,
        "follows from the region and city name"
    );
    let profile = city.profile();
    assert_eq!(profile.side_meters(), 8192);
    assert_eq!(profile.eco_side(), 512);
    assert_eq!(profile.f0_side(), 1024);
    assert_eq!(profile.physics_face(), 1024);
    assert_eq!(profile.control_rt_side(), 4096);
    assert_eq!(profile.layer_variant(), LayerVariant::Quality);
    // Declared rasters mirror the authored `[rasters]` table (validated against the same policy).
    let authored = &region.cities[0].rasters;
    assert_eq!(city.declared_rasters(), authored);
    assert_eq!(
        city.raster_resolutions(),
        region.cities[0].raster_resolutions()
    );

    // Fail-closed adapters: region/city mismatch, unsupported extent shape, unsafe mod id.
    let mut wrong_id = mounted.clone();
    wrong_id.region_id = "other".to_string();
    assert_eq!(
        region_declaration(&region, &wrong_id),
        Err(DeclarationAdapterError::RegionMismatch {
            region: "superflat".to_string(),
            mounted: "other".to_string(),
        })
    );
    let mut missing_city = mounted.clone();
    missing_city.cities.clear();
    assert!(matches!(
        region_declaration(&region, &missing_city),
        Err(DeclarationAdapterError::CitySetMismatch { .. })
    ));
    let mut non_square = region.clone();
    non_square.cities[0].width_meters = 4096;
    assert!(matches!(
        region_declaration(&non_square, mounted),
        Err(DeclarationAdapterError::UnsupportedShape { .. })
    ));
    let mut bad_mod = mounted.clone();
    bad_mod.mod_id = "bad mod!".to_string();
    assert!(matches!(
        region_declaration(&region, &bad_mod),
        Err(DeclarationAdapterError::InvalidLabel { .. })
    ));
}

/// The authored `[rasters]` table carries the **file class** (`1024 px` for `2/4/8 km` cities),
/// while `DeclaredCitySpec.rasters` and `RegionDeclaration` validation carry the **policy-derived**
/// sides (`side_meters / 8`): `512 px` for a `4 km` city and `256 px` for a declared `2 km` city.
/// The adapter must translate the class to the policy side (fix); copying the authored class
/// verbatim rejected the region with `raster 'terrain.height' declares 1024px but policy requires
/// 512px for side_meters=4096`.
#[test]
fn declaration_adapter_translates_authored_raster_class_to_policy_sides_for_4km_and_2km_cities() {
    let _ = common::game_data::ensure_game_data();
    let root = tempfile::tempdir().expect("temp dir");
    let mod_root = root.path().join("simoder.mixeddecl");
    write(&mod_root, "mod.toml", manifest(&["mixeddecl"]).as_bytes());
    let png_1 = grayscale16_png(1, 1);
    for image in [
        "images/icon.png",
        "images/thumb.png",
        "images/map.png",
        "images/city.png",
    ] {
        write(&mod_root, image, &png_1);
    }
    let raster = grayscale16_png(1024, 1024);
    for (city, side) in [("mid-a", 4096_u32), ("small-a", 2048_u32)] {
        let city_text = city_toml(city)
            .replace("widthMeters = 8192", &format!("widthMeters = {side}"))
            .replace("heightMeters = 8192", &format!("heightMeters = {side}"));
        write_region(
            &mod_root,
            "mixeddecl",
            &region_toml("mixeddecl"),
            city,
            &city_text,
        );
        let city_dir = format!("regions/mixeddecl/cities/{city}");
        write(&mod_root, &format!("{city_dir}/masks/coal.png"), &raster);
        write(&mod_root, &format!("{city_dir}/masks/ore.png"), &raster);
        // Non-8 km city states are synthesized from the declaration; mods never ship
        // `city.egb`, and the validator rejects any `.egb` file.
    }

    let plan = prepare_schema4_mod(&mod_root, 0, &AllocationState::default()).expect("prepares");
    assert!(
        !plan.mounted.is_empty(),
        "expected a mounted region: logs={:?}",
        plan.logs
    );
    let mounted = &plan.mounted[0];
    let region = only_region(&mod_root);
    let declaration = region_declaration(&region, mounted).expect("declaration");

    // The authored file contract is still the `1024 px` class; per-city terrain.height is
    // retired (city F0 derives from the region terrain).
    for city in &region.cities {
        assert!(!city.rasters.contains_key("terrain.height"));
        assert_eq!(city.rasters["deposits.ore"], 1024);
    }

    // 4 km: authored class 1024 -> policy side 512; profile derives (256, 512, 512, 2048).
    let mid = declaration
        .cities()
        .iter()
        .find(|city| city.box_id() == "mid-a")
        .expect("4 km city declared");
    assert_eq!(
        (
            mid.profile().side_meters(),
            mid.profile().eco_side(),
            mid.profile().f0_side(),
            mid.profile().physics_face(),
            mid.profile().control_rt_side()
        ),
        (4096, 256, 512, 512, 2048)
    );
    assert!(!mid.declared_rasters().contains_key("terrain.height"));
    assert_eq!(mid.declared_rasters()["deposits.ore"], 512);
    assert_eq!(
        mid.raster_resolutions()
            .side_px(RasterFamily::TerrainHeight),
        512
    );

    // 2 km: authored class 1024 -> policy side 256; the profile is dimensionally the retail one.
    let small = declaration
        .cities()
        .iter()
        .find(|city| city.box_id() == "small-a")
        .expect("2 km city declared");
    assert_eq!(
        (
            small.profile().side_meters(),
            small.profile().eco_side(),
            small.profile().f0_side(),
            small.profile().physics_face(),
            small.profile().control_rt_side()
        ),
        (2048, 128, 256, 256, 1024)
    );
    assert!(!small.declared_rasters().contains_key("terrain.height"));
    assert_eq!(small.declared_rasters()["deposits.ore"], 256);
    assert_eq!(
        small
            .raster_resolutions()
            .side_px(RasterFamily::TerrainHeight),
        256
    );
}

#[test]
fn allocation_state_toon_codec_round_trips_deterministically_and_rejects_bad_documents() {
    let mut state = AllocationState::default();
    state.region_slots.insert("superflat".to_string(), 15);
    state
        .environments
        .insert("superflat/superflat-city".into(), 0x534D_0000);
    state
        .city_uids
        .insert("superflat/superflat-city".into(), 0x534D_0000);
    state
        .box_slots
        .insert("superflat/superflat-city".into(), 1042);
    state
        .environments
        .insert("alpha/alpha-city".into(), 0x534D_0001);

    // Deterministic encode: repeats are byte-identical, and region slots are not persisted.
    let text = encode_allocation_state(&state).expect("encode");
    assert_eq!(encode_allocation_state(&state).expect("repeat"), text);
    let decoded = decode_allocation_state(&text).expect("decode");
    let mut expected = state.clone();
    expected.region_slots.clear();
    assert_eq!(
        decoded, expected,
        "region slots stay with region_slots.toon"
    );

    // File round-trip through the shared strict TOON loader / atomic writer.
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("allocation-state.toon");
    assert_eq!(load_allocation_state(&path).expect("missing is None"), None);
    write_allocation_state(&path, &state).expect("write");
    let loaded = load_allocation_state(&path)
        .expect("load")
        .expect("present");
    assert_eq!(loaded, expected);
    assert_eq!(
        std::fs::read_to_string(&path).expect("text"),
        text,
        "persisted text is the encoded document"
    );

    // Deterministic order: the same pins inserted in reverse produce the same text.
    let mut reversed = AllocationState::default();
    for (key, value) in expected.environments.iter().rev() {
        reversed.environments.insert(key.clone(), *value);
    }
    reversed.city_uids = expected.city_uids.clone();
    reversed.box_slots = expected.box_slots.clone();
    assert_eq!(encode_allocation_state(&reversed).expect("reversed"), text);

    // Unknown fields are rejected (strict DTO).
    #[derive(Serialize)]
    struct WithUnknown {
        schema: String,
        environments: BTreeMap<String, u32>,
        mystery: u32,
    }
    let unknown = toon_to_string(&WithUnknown {
        schema: ALLOCATION_STATE_SCHEMA.to_string(),
        environments: BTreeMap::new(),
        mystery: 1,
    })
    .expect("toon");
    assert!(matches!(
        decode_allocation_state(&unknown),
        Err(AllocationStateError::Format(_))
    ));

    // Foreign schema id.
    #[derive(Serialize)]
    struct OtherSchema {
        schema: String,
    }
    let other = toon_to_string(&OtherSchema {
        schema: "simoder.other.v9".to_string(),
    })
    .expect("toon");
    assert_eq!(
        decode_allocation_state(&other),
        Err(AllocationStateError::Schema {
            found: "simoder.other.v9".to_string(),
        })
    );

    // Invalid pin key and duplicate root field rejection.
    let mut bad_key = AllocationState::default();
    bad_key.environments.insert("no-slash".into(), 1);
    assert_eq!(
        encode_allocation_state(&bad_key),
        Err(AllocationStateError::InvalidPinKey {
            key: "no-slash".to_string(),
        })
    );
    // LMT-16: the old 4,096-pin count cap is gone; 5,000 pins round-trip and only the strict
    // TOON document byte ceiling rejects a genuinely oversized document.
    let mut large = AllocationState::default();
    for index in 0..5_000_u32 {
        large.environments.insert(format!("r{index}/c{index}"), 1);
    }
    let encoded = encode_allocation_state(&large).expect("5,000 pins encode");
    let decoded = decode_allocation_state(&encoded).expect("5,000 pins decode");
    assert_eq!(decoded.environments.len(), 5_000);
    let mut exhausted = AllocationState::default();
    for index in 0..60_000_u32 {
        exhausted
            .environments
            .insert(format!("region{index}/city{index}"), 1);
    }
    let oversized = encode_allocation_state(&exhausted).expect("oversized TOON serializes");
    assert!(oversized.len() > simoder_formats::toon::TOON_MAX_FILE_BYTES);
    assert!(
        matches!(
            decode_allocation_state(&oversized),
            Err(AllocationStateError::Format(_))
        ),
        "an over-ceiling document fails as a format error"
    );
    let duplicate = format!("{text}\nschema: \"{ALLOCATION_STATE_SCHEMA}\"");
    assert!(
        decode_allocation_state(&duplicate).is_err(),
        "a duplicate schema field is refused"
    );
}
