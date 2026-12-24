//! Thematic Schema 4 synthesis tests: synthesis plan.

use super::*;

#[test]
fn a_synthetic_region_produces_a_deterministic_plan_package_and_manifest() {
    let _ = common::game_data::ensure_game_data();
    let (f0_type, ed_type, png_type) = (
        type_id("type.raster16"),
        type_id("type.raster32"),
        type_id("type.png"),
    );
    let dir = synthesis_fixture(true);
    let region = load_region(dir.path());
    let synthesized = synthesize_region(dir.path(), "simoder.superflat-region", &region)
        .expect("synthetic region synthesizes");

    // Entry plan: fixed role order; 341 region F0 tiles + 341 region ED tiles + 11 region/city
    // entries + 3 structural entries (routes, template binding, city list) + 17 donor/env
    // property entries (15 donor region props + region env + city env) = 713.
    // Authored deposit masks are source assets carried inside the city state maps, not
    // standalone `city.deposits.*` entries; the region state is its own `region.state` entry.
    let roles: Vec<String> = synthesized
        .plan
        .entries
        .iter()
        .map(|entry| entry.role())
        .collect();
    assert_eq!(
        roles.len(),
        713,
        "341 region F0 + 341 region ED + 11 region/city + 3 structural + 17 donor/env entries"
    );
    assert_eq!(
        roles
            .iter()
            .filter(|role| role.starts_with("region.prop."))
            .count(),
        16,
        "15 donor region props + region env prop"
    );
    assert!(roles.iter().any(|role| role == "city.environment"));
    assert!(!roles.iter().any(|role| role.starts_with("city.deposits.")));
    assert_eq!(
        roles
            .iter()
            .filter(|role| role.starts_with("region.terrain."))
            .count(),
        341
    );
    assert_eq!(
        roles
            .iter()
            .filter(|role| role.starts_with("region.ed."))
            .count(),
        341
    );
    let mut sorted = roles.clone();
    sorted.sort();
    assert_eq!(sorted, roles, "entries are sorted by role");
    for expected in [
        "city.declaration",
        "city.egb",
        "city.icon",
        "locale.en",
        "region.declaration",
        "region.icon",
        "region.state",
        "terrain.control",
        "terrain.height",
        "ui.isometricMap",
        "ui.thumb",
    ] {
        assert!(
            roles.iter().any(|role| role == expected),
            "missing role {expected}"
        );
    }
    let mut tgis = std::collections::BTreeSet::new();
    for entry in &synthesized.plan.entries {
        assert!(
            tgis.insert((
                entry.resource.type_id,
                entry.resource.group,
                entry.resource.instance
            )),
            "duplicate TGI for role {}",
            entry.role()
        );
    }
    // Pinned retail identities are used for the roles the shipped package pins; everything else
    // keeps the SMRW/SMOD placeholder.
    let retail = RetailTemplate::for_region("superflat");
    let entry = |role: &str| {
        synthesized
            .plan
            .entries
            .iter()
            .find(|entry| entry.role() == role)
            .unwrap_or_else(|| panic!("missing role {role}"))
    };
    assert_eq!(
        entry("region.declaration").resource,
        retail.template_metadata()
    );
    assert_eq!(
        entry("terrain.height").resource,
        simoder_core::Tgi {
            type_id: f0_type,
            group: STRUCTURAL_CITY_ENVIRONMENT,
            instance: 0x8238_C400,
        },
        "city F0 group is the allocated city environment"
    );
    assert_eq!(entry("city.egb").resource, retail.city_state());
    assert_eq!(
        entry("ui.thumb").resource,
        retail
            .ui_artwork("ui.thumb")
            .expect("ui.thumb retail artwork")
    );
    // UI artwork TGI rule: `type.png:0:<fnv1_lower(rule)>` for the declared template.
    let ui_thumb = &entry("ui.thumb").resource;
    assert_eq!(ui_thumb.type_id, png_type);
    assert_eq!(ui_thumb.group, 0);
    assert_eq!(
        ui_thumb.instance,
        simoder_core::fnv1_name_hash("thumb-superflat")
    );
    let ui_map = &entry("ui.isometricMap").resource;
    assert_eq!(ui_map.type_id, png_type);
    assert_eq!(ui_map.group, 0);
    assert_eq!(
        ui_map.instance,
        simoder_core::fnv1_name_hash("superflat_IsometricMap")
    );
    assert_eq!(
        entry("ui.thumb").data,
        grayscale16_png(1, 1),
        "UI PNG pass-through"
    );
    assert_eq!(
        entry("ui.isometricMap").resource,
        retail
            .ui_artwork("ui.isometricMap")
            .expect("ui.isometricMap retail artwork")
    );
    assert_eq!(entry("locale.en").resource, retail.locale_table());
    assert_eq!(entry("region.state").resource, retail.region_state());
    // The region state is the donor-shape `7439CB9C` record at 8 km with the region's derived
    // environment in the header (the shipped OpenSCPHalfCoast identity hashes to 0x6BEC5DFF and is
    // covered byte-exact by the donor-state tests in `schema4_state_tail`).
    let region_state = entry("region.state");
    assert_eq!(region_state.origin, EntryOrigin::Synthesized);
    let region_raw = gunzip_state(&region_state.data).expect("region state gunzips");
    assert_eq!(
        region_raw,
        encode_region_state_with_environment(8192, &region_state_maps(), retail.region_group())
            .expect("region state")
    );
    assert_eq!(
        decode_state_prefix(&region_raw)
            .expect("region state prefix")
            .0
            .environment,
        retail.region_group()
    );
    assert_eq!(region_raw.len(), 2_187_344);
    assert_eq!(
        sha256_hex(&region_state.data),
        sha256_hex(&gzip_state(&region_raw))
    );
    // 341 region F0 tiles: retail F0 type in the region group, instances from SHARED_TILE_GRID.
    let expected_tiles: std::collections::BTreeSet<u32> = f0_instances()
        .into_iter()
        .map(|(_, _, _, instance)| instance)
        .collect();
    let mut seen_tiles = std::collections::BTreeSet::new();
    for tile in synthesized
        .plan
        .entries
        .iter()
        .filter(|entry| entry.role().starts_with("region.terrain."))
    {
        assert_eq!(tile.resource.type_id, f0_type);
        assert_eq!(tile.resource.group, retail.region_group());
        assert_eq!(tile.data.len(), F0_TILE_BYTES);
        assert_eq!(&tile.data[..20], &F0_TILE_HEADER);
        assert!(seen_tiles.insert(tile.resource.instance));
    }
    assert_eq!(seen_tiles, expected_tiles);
    // 341 region ED tiles (`type.raster32`): donor payload, instances from SHARED_ED_GRID (disjoint from
    // the F0 set), shipped instance-set and per-tile payload digests.
    let expected_ed: std::collections::BTreeSet<u32> = ed_instances()
        .into_iter()
        .map(|(_, _, _, instance)| instance)
        .collect();
    assert_eq!(expected_ed.len(), 341);
    assert!(
        expected_ed.is_disjoint(&expected_tiles),
        "ED and F0 instances are disjoint"
    );
    let mut seen_ed = std::collections::BTreeSet::new();
    let ed_payload = ed_tile_bytes();
    assert_eq!(ed_payload.len(), ED_TILE_BYTES);
    assert_eq!(sha256_hex(&ed_payload), ED_TILE_DONOR_SHA256);
    for tile in synthesized
        .plan
        .entries
        .iter()
        .filter(|entry| entry.role().starts_with("region.ed."))
    {
        assert_eq!(tile.resource.type_id, ed_type);
        assert_eq!(tile.resource.group, retail.region_group());
        assert_eq!(
            tile.data, ed_payload,
            "all 341 ED tiles carry the donor payload"
        );
        assert!(seen_ed.insert(tile.resource.instance));
    }
    assert_eq!(seen_ed, expected_ed);
    // Structural entries derivable from the Schema 4 identity: empty route map, template
    // binding and city list (single-city). Their TGIs are the retail identities of the derived
    // template; the payloads match the pinned builders for the documented single-city uid/env.
    for (role, expected_tgi, expected_payload) in [
        ("region.routes", retail.routes(), routes_payload()),
        (
            "region.template-binding",
            retail.bindings(),
            binding_payload(&retail, STRUCTURAL_CITY_UID),
        ),
        (
            "region.city-list",
            retail.city_list(),
            city_list_payload(&retail, STRUCTURAL_CITY_UID, STRUCTURAL_CITY_ENVIRONMENT),
        ),
    ] {
        let entry = synthesized
            .plan
            .entries
            .iter()
            .find(|entry| entry.role() == role)
            .unwrap_or_else(|| panic!("missing structural role {role}"));
        assert_eq!(
            (
                entry.resource.type_id,
                entry.resource.group,
                entry.resource.instance
            ),
            (
                expected_tgi.type_id,
                expected_tgi.group,
                expected_tgi.instance
            ),
            "{role} TGI"
        );
        assert_eq!(entry.data, expected_payload, "{role} payload");
        assert_eq!(
            entry.origin,
            simoder_mods::schema4::EntryOrigin::Synthesized
        );
    }
    assert_eq!(routes_payload(), vec![0_u8; ROUTES_PAYLOAD_BYTES]);
    for placeholder_role in ["city.declaration", "region.icon", "terrain.control"] {
        let entry = entry(placeholder_role);
        assert_eq!(
            entry.resource.type_id, RAW_ASSET_TYPE_ID,
            "{placeholder_role}"
        );
        assert_eq!(
            entry.resource.group, MOD_ASSET_GROUP_ID,
            "{placeholder_role}"
        );
    }
    // The claim-card city image (`<template>_<uid>_Zoom`) is the retail 2F7D0004 slot.
    let city_icon = entry("city.icon");
    assert_eq!(city_icon.resource, retail.city_zoom(STRUCTURAL_CITY_UID));
    let height = synthesized
        .plan
        .entries
        .iter()
        .find(|entry| entry.role() == "terrain.height")
        .expect("height entry");
    assert_eq!(height.city(), Some("superflat-city"));
    // City height is re-encoded as the shipped city F0 payload: 20-byte header + L16 LE body.
    assert_eq!(height.data.len(), 20 + 1024 * 1024 * 2);
    assert_eq!(
        &height.data[..20],
        &[0, 0, 0, 0, 0, 0, 4, 0, 0, 0, 4, 0, 0, 0, 0, 7, 0, 32, 0, 0]
    );
    assert!(
        height.data[20..].iter().all(|byte| *byte == 0),
        "zero height field"
    );

    // Declaration metadata is synthesized from the validated types (claim amounts included).
    let city_decl = synthesized
        .plan
        .entries
        .iter()
        .find(|entry| entry.role() == "city.declaration")
        .expect("city declaration");
    let city_json: serde_json::Value = serde_json::from_slice(&city_decl.data).unwrap();
    assert_eq!(city_json["schema"], "simoder.city.declaration.v1");
    assert_eq!(city_json["name"], "superflat-city");
    assert_eq!(city_json["widthMeters"], 8192);
    assert_eq!(city_json["claimAmounts"][0]["kind"], "coal");
    assert_eq!(city_json["claimAmounts"][0]["total"], COAL_TOTAL);
    assert_eq!(city_json["claimAmounts"][1]["kind"], "ore");
    assert_eq!(city_json["claimAmounts"][1]["total"], ORE_TOTAL);
    let region_decl = synthesized
        .plan
        .entries
        .iter()
        .find(|entry| entry.role() == "region.declaration")
        .expect("region declaration");
    let region_json: serde_json::Value = serde_json::from_slice(&region_decl.data).unwrap();
    assert_eq!(region_json["schema"], "simoder.region.declaration.v1");
    assert_eq!(region_json["widthMeters"], 8192);
    assert_eq!(region_json["imageSlots"]["ui.thumb"], "images/thumb.png");

    // Derived artifacts: supplied control + supplied region terrain, normal always derived.
    let derived: Vec<(String, Option<String>)> = synthesized
        .plan
        .derived
        .iter()
        .map(|artifact| (artifact.role(), artifact.supplied_digest.clone()))
        .collect();
    assert_eq!(
        derived
            .iter()
            .map(|(role, _)| role.as_str())
            .collect::<Vec<_>>(),
        ["region.terrain", "terrain.control", "terrain.normal"]
    );
    assert!(
        derived[0].1.is_some(),
        "supplied terrain.png records its digest"
    );
    assert!(
        derived[1].1.is_some(),
        "supplied control.png records its digest"
    );
    assert!(derived[2].1.is_none(), "normal map is derived only");

    // The in-memory package is a valid DBPF read back through the shared overlay reader.
    assert_eq!(&synthesized.package[..4], b"DBPF");
    assert_eq!(synthesized.package_size, synthesized.package.len() as u64);
    assert_eq!(synthesized.package_digest.len(), 64);
    let parsed = MemoryPackage::parse(&synthesized.package).expect("package parses");
    let package_entries = synthesized
        .plan
        .entries
        .iter()
        .filter(|entry| entry.delivery == Delivery::Package)
        .count();
    assert_eq!(parsed.entries().len(), package_entries);
    assert!(
        parsed
            .entries()
            .iter()
            .all(|entry| entry.id.type_id != type_id("type.egb_state")),
        "T2: the derived package carries no EGB state entries"
    );
    for entry in synthesized
        .plan
        .entries
        .iter()
        .filter(|entry| entry.delivery == Delivery::Package)
    {
        let id = simoder_formats::ResourceId {
            type_id: entry.resource.type_id,
            group: entry.resource.group,
            instance: entry.resource.instance,
        };
        let index = parsed.entry(id).expect("planned entry present in package");
        assert_eq!(
            parsed.read_raw(index).expect("raw payload"),
            entry.data.as_slice()
        );
    }

    // Overlay states: the region and city states are generated but never in the package.
    assert!(
        synthesized
            .states
            .iter()
            .any(|state| state.is_region() && state.tgi.instance == 0x7439_CB9C),
        "the generated regional site-0 state is present"
    );
    assert!(
        synthesized
            .states
            .iter()
            .any(|state| state.city.as_deref() == Some("superflat-city")),
        "the generated city state is present"
    );
    for state in &synthesized.states {
        let id = simoder_formats::ResourceId {
            type_id: state.tgi.type_id,
            group: state.tgi.group,
            instance: state.tgi.instance,
        };
        assert!(
            parsed.entry(id).is_none(),
            "generated state {} is never serialized into the derived package",
            state.tgi
        );
    }

    // Manifest/receipt: entry digests, package digest, cache key, deterministic JSON round-trip.
    assert_eq!(synthesized.manifest.schema, "simoder.region-cache.v4");
    assert!(
        synthesized.manifest.state_digest.is_some(),
        "manifest pins the overlay-delivered state bundle"
    );
    assert_eq!(
        synthesized.manifest.computed_state_digest(),
        synthesized.manifest.state_digest
    );
    assert!(
        synthesized.manifest.entries.iter().any(|entry| {
            (entry.role == "region.state" || entry.role == "city.egb")
                && entry.delivery == "overlay"
        }),
        "state entries are recorded as overlay-delivered"
    );
    assert_eq!(
        synthesized.manifest.source_digest,
        synthesized.source_digest
    );
    assert_eq!(
        synthesized.manifest.cache_key,
        synthesized.cache_key.digest_hex()
    );
    assert_eq!(
        synthesized.manifest.package_digest,
        synthesized.package_digest
    );
    assert_eq!(synthesized.manifest.package_size, synthesized.package_size);
    assert_eq!(
        synthesized.manifest.entries.len(),
        synthesized.plan.entries.len()
    );
    assert_eq!(synthesized.manifest.derived.len(), 3);
    let json_a = synthesized.manifest_json().expect("manifest JSON");
    let json_b = synthesized.manifest_json().expect("manifest JSON repeated");
    assert_eq!(json_a, json_b);
    let roundtrip: DerivedManifest = serde_json::from_slice(&json_a).expect("manifest round-trips");
    assert_eq!(roundtrip, synthesized.manifest);

    // Deterministic repeat: identical plan, bytes, digest and manifest.
    let again = synthesize_region(dir.path(), "simoder.superflat-region", &region)
        .expect("second synthesis");
    assert_eq!(again.plan, synthesized.plan);
    assert_eq!(again.package, synthesized.package);
    assert_eq!(again.package_digest, synthesized.package_digest);
    assert_eq!(again.manifest, synthesized.manifest);
    assert_eq!(again.cache_key, synthesized.cache_key);
}

#[test]
fn absent_control_and_terrain_rasters_are_planned_as_derived_artifacts() {
    let _ = common::game_data::ensure_game_data();
    let dir = synthesis_fixture(false);
    let region = load_region(dir.path());
    let plan = plan_region(dir.path(), &region).expect("plan builds with derived artifacts");
    let roles: Vec<String> = plan.entries.iter().map(|entry| entry.role()).collect();
    assert!(!roles.contains(&"terrain.control".to_string()));
    assert!(!roles.contains(&"region.terrain".to_string()));
    assert!(roles.contains(&"terrain.height".to_string()));
    // 10 non-tile entries + 3 structural entries + 17 donor/env property entries + the 341
    // donor-derived ED tiles (the F0 terrain family is absent when no authored/derived terrain
    // field is planned).
    assert_eq!(plan.entries.len(), 371);
    assert_eq!(
        roles
            .iter()
            .filter(|role| role.starts_with("region.prop."))
            .count(),
        16
    );
    assert!(roles.iter().any(|role| role == "city.environment"));
    assert_eq!(
        roles
            .iter()
            .filter(|role| role.starts_with("region.ed."))
            .count(),
        341
    );
    for role in [
        "region.routes",
        "region.template-binding",
        "region.city-list",
    ] {
        assert!(
            roles.contains(&role.to_string()),
            "missing structural role {role}"
        );
    }

    let derived: Vec<(String, Option<String>, &str)> = plan
        .derived
        .iter()
        .map(|artifact| {
            (
                artifact.role(),
                artifact.city().map(str::to_string),
                artifact.algorithm,
            )
        })
        .collect();
    assert_eq!(
        derived,
        vec![
            (
                "region.terrain".to_string(),
                None,
                "schema4.region-terrain.v1"
            ),
            (
                "terrain.control".to_string(),
                Some("superflat-city".to_string()),
                "schema4.control-map.v1"
            ),
            (
                "terrain.normal".to_string(),
                Some("superflat-city".to_string()),
                "schema4.normal-map.v1"
            ),
        ]
    );
    let synthesized = synthesize_region(dir.path(), "simoder.superflat-region", &region)
        .expect("synthesis works without supplied derived-class rasters");
    for artifact in &synthesized.manifest.derived {
        assert!(artifact.derived_digest.is_none());
    }
    let control = synthesized
        .manifest
        .derived
        .iter()
        .find(|artifact| artifact.role == "terrain.control")
        .unwrap();
    assert!(control.supplied_digest.is_none());
}
