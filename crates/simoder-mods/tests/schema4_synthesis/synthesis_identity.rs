//! Thematic Schema 4 synthesis tests: synthesis identity.

use super::*;

#[test]
fn a_missing_region_terrain_falls_back_to_flat_and_an_unsafe_mod_id_is_typed_error() {
    let _ = common::game_data::ensure_game_data();
    let dir = synthesis_fixture(true);
    let region = load_region(dir.path());
    assert!(matches!(
        synthesize_region(dir.path(), "../escape", &region),
        Err(SynthesisError::InvalidModId(_))
    ));

    // Removing the region terrain.png (there is no per-city height.png anymore) keeps the city
    // plan-nable with the shipped flat 5696 field and -846 m plot anchor.
    let terrain = dir.path().join("regions/superflat/terrain.png");
    fs::remove_file(&terrain).expect("remove region terrain");
    let flat = synthesize_region(dir.path(), "simoder.superflat-region", &region)
        .expect("flat fallback synthesizes");
    let height = flat
        .plan
        .entries
        .iter()
        .find(|entry| entry.role() == "terrain.height")
        .expect("city F0 entry");
    assert_eq!(
        &height.data[..20],
        &[0, 0, 0, 0, 0, 0, 4, 0, 0, 0, 4, 0, 0, 0, 0, 7, 0, 32, 0, 0]
    );
    assert!(
        height.data[20..]
            .as_chunks::<2>()
            .0
            .iter()
            .all(|bytes| u16::from_le_bytes(*bytes) == 5696),
        "flat fallback F0 is the shipped 5696 field"
    );
    let declaration: serde_json::Value = serde_json::from_slice(
        flat.plan
            .entries
            .iter()
            .find(|entry| entry.role() == "region.declaration")
            .expect("region declaration")
            .data
            .as_slice(),
    )
    .expect("declaration JSON");
    assert_eq!(declaration["map"]["cities"][0]["z"], -846.0);
}

#[test]
fn allocated_binding_threads_environment_and_uid_into_the_synthesized_identity() {
    let _ = common::game_data::ensure_game_data();
    let (f0_type, prop_type) = (type_id("type.raster16"), type_id("type.prop"));
    let dir = synthesis_fixture(true);
    let region = load_region(dir.path());
    let city = region.cities[0].name.clone();
    let retail = RetailTemplate::for_region("superflat");
    let env: u32 = 0x534D_0000;
    // Default-binding first city uid: low region-view box uid (`REGION_VIEW_BOX_UID_BASE`).
    let uid: u32 = 1026;
    let binding = SynthesisBinding {
        cities: vec![CityBinding {
            city: city.clone(),
            environment: env,
            city_uid: uid,
        }],
        great_work_uids: Vec::new(),
        region_slot: None,
    };
    let synthesized =
        synthesize_region_with_binding(dir.path(), "simoder.superflat-region", &region, &binding)
            .expect("synthesis with allocated binding");
    let entries = &synthesized.plan.entries;
    let by_role = |role: &str| {
        entries
            .iter()
            .find(|entry| entry.role() == role)
            .unwrap_or_else(|| panic!("missing role {role}"))
    };

    // 1) City state (EGB) header env = allocated env; region state env = the region's derived
    // environment (the same group as its F0/ED/props).
    let egb = by_role("city.egb");
    assert_eq!(egb.resource, retail.city_state());
    let raw = gunzip_state(&egb.data).expect("gunzip city state");
    let (header, maps, _) = decode_state_prefix(&raw).expect("city state prefix");
    assert_eq!(
        header.environment, env,
        "city state header uses the allocated env"
    );
    assert_eq!(header.next_uid, simoder_mods::schema4::CITY_STATE_NEXT_UID);
    assert_eq!(maps.len(), 33);
    assert_ne!(
        header.environment,
        simoder_mods::schema4::CITY_STATE_ENVIRONMENT
    );
    let region_state = by_role("region.state");
    let region_raw = gunzip_state(&region_state.data).expect("gunzip region state");
    let (region_header, _, _) = decode_state_prefix(&region_raw).expect("region state prefix");
    assert_eq!(
        region_header.environment,
        retail.region_group(),
        "region state env is the derived region environment"
    );
    assert_ne!(region_header.environment, 0x6BEC_5DFF);
    assert_ne!(
        region_header.environment,
        simoder_mods::schema4::REGION_STATE_ENVIRONMENT
    );

    // 2) City F0 TGI group and city environment prop (`494F8678`) group = allocated env.
    assert_eq!(
        by_role("terrain.height").resource,
        simoder_core::Tgi {
            type_id: f0_type,
            group: env,
            instance: 0x8238_C400,
        },
        "city F0 TGI group is the allocated env"
    );
    assert_eq!(
        by_role("city.environment").resource,
        simoder_core::Tgi {
            type_id: prop_type,
            group: env,
            instance: simoder_mods::schema4::ENV_PROP_INSTANCE,
        },
        "city environment prop TGI group is the allocated env"
    );
    assert_eq!(
        by_role("city.environment").data,
        simoder_mods::schema4::city_environment_payload(&retail, 0)
    );
    assert_eq!(
        by_role("region.prop.494F8678").resource,
        retail.region_environment()
    );

    // 3) City-list env/uid, binding uid and declaration map.cities[].uid = allocated values.
    assert_eq!(
        by_role("region.city-list").data,
        city_list_payload_for_cities(&retail, &[(uid, env, [0.0, 0.0])])
    );
    assert_eq!(
        by_role("region.template-binding").data,
        binding_payload(&retail, uid)
    );
    let declaration: serde_json::Value =
        serde_json::from_slice(&by_role("region.declaration").data).expect("declaration JSON");
    assert_eq!(declaration["map"]["cities"][0]["uid"], uid.to_string());
    // Zero region terrain -> the city F0 plot-anchor word is 0 -> z = 0 / 32 - 1024 = -1024.
    assert_eq!(declaration["map"]["cities"][0]["z"], -1024.0);
    assert_eq!(declaration["key"], retail.catalog_group().to_string());

    // 4) Cache key/receipt include the allocated binding; a different env/uid re-synthesizes.
    assert_eq!(synthesized.cache_key.allocation, binding.cache_string());
    assert_eq!(
        synthesized.manifest.allocation_binding,
        binding.cache_string()
    );
    assert_eq!(
        synthesized.cache_key,
        CacheKey::for_source_with_allocation(
            synthesized.source_digest.clone(),
            binding.cache_string()
        )
    );
    let other_binding = SynthesisBinding {
        cities: vec![CityBinding {
            city: city.clone(),
            environment: 0x534D_0001,
            city_uid: 0x534D_0002,
        }],
        great_work_uids: Vec::new(),
        region_slot: None,
    };
    let other = synthesize_region_with_binding(
        dir.path(),
        "simoder.superflat-region",
        &region,
        &other_binding,
    )
    .expect("synthesis with other binding");
    assert_ne!(
        other.cache_key.digest_hex(),
        synthesized.cache_key.digest_hex()
    );
    assert_ne!(other.package_digest, synthesized.package_digest);
    let other_raw = gunzip_state(
        &other
            .plan
            .entries
            .iter()
            .find(|entry| entry.role() == "city.egb")
            .expect("city.egb")
            .data,
    )
    .expect("gunzip");
    assert_eq!(
        decode_state_prefix(&other_raw).unwrap().0.environment,
        0x534D_0001
    );

    // 5) Determinism + DBPF round-trip.
    let again =
        synthesize_region_with_binding(dir.path(), "simoder.superflat-region", &region, &binding)
            .expect("second synthesis");
    assert_eq!(again.package_digest, synthesized.package_digest);
    let parsed = MemoryPackage::parse(&synthesized.package).expect("DBPF parses");
    assert_eq!(
        parsed.entries().len(),
        synthesized
            .plan
            .entries
            .iter()
            .filter(|entry| entry.delivery == Delivery::Package)
            .count()
    );

    // 6) Default plan binding = allocated bases; shipped donor encoder keeps its shipped env.
    let defaults = SynthesisBinding::defaults_for(&region);
    assert_eq!(
        defaults.cities[0].environment,
        simoder_mods::schema4::SIMODER_ENVIRONMENT_BASE
    );
    assert_eq!(
        defaults.cities[0].city_uid,
        simoder_mods::schema4::REGION_VIEW_BOX_UID_BASE
    );
    assert_eq!(
        plan_region_with_binding(dir.path(), &region, &defaults).expect("default binding plan"),
        plan_region(dir.path(), &region).expect("default plan")
    );
    assert_eq!(defaults, binding);
    let shipped_maps = city_state_maps(
        512,
        &DepositLayerMasks {
            coal: None,
            ore: None,
            oil: None,
            water: None,
        },
    )
    .expect("state maps");
    let shipped_raw = encode_donor_city_state(&shipped_maps).expect("shipped donor encoder");
    let (shipped_header, _, _) = decode_state_prefix(&shipped_raw).expect("shipped prefix");
    assert_eq!(
        shipped_header.environment,
        simoder_mods::schema4::CITY_STATE_ENVIRONMENT
    );
    assert_eq!(shipped_header, StateHeader::shipped_city());
    assert_ne!(shipped_header.environment, env);
}

#[test]
fn region_scope_entries_use_the_derived_region_environment_group() {
    let _ = common::game_data::ensure_game_data();
    let (f0_type, ed_type, prop_type) = (
        type_id("type.raster16"),
        type_id("type.raster32"),
        type_id("type.prop"),
    );
    // Multi-region collision fix: every region-scope entry (region F0/ED tiles, region props,
    // region env/descriptor props) and the region state header use the region's own derived
    // `fnv1_lower(region_numeric_id)` environment (0x99305B2D for "superflat"), matching the retail
    // invariant (15/15 EP1 region states: header env == unique F0/ED tile group). A single fixed
    // donor group (0x6BEC5DFF) made every installed Schema 4 region share region-scope TGIs, so
    // the first mounted flat package shadowed the active region's terrain and water. The shipped
    // OpenSCPHalfCoast identity still hashes to 0x6BEC5DFF (donor parity stays byte-exact).
    let dir = synthesis_fixture(true);
    let region = load_region(dir.path());
    let retail = RetailTemplate::for_region("superflat");
    let synthesized =
        synthesize_region(dir.path(), "simoder.superflat-region", &region).expect("synthesis");
    let entries = &synthesized.plan.entries;
    let region_group = retail.region_group();
    assert_eq!(region_group, 0x9930_5B2D);
    // The fixed shared donor group must never key a region entry.
    assert_ne!(region_group, 0x6BEC_5DFF);
    // The descriptor numeric id stays the schema-4 numeric id (`fnv1a_32("superflat")` = 3877869323,
    // String8 under the `prop.region.numeric_id` key) — unchanged by the region-group fix.
    assert_eq!(
        retail.region_numeric_id(),
        simoder_mods::schema4::fnv1a_32(b"superflat").to_string()
    );
    assert_eq!(retail.region_numeric_id(), "3877869323");

    // Region F0 and ED: 341 tiles each, group = the derived region environment.
    for (type_id, label) in [(f0_type, "region F0"), (ed_type, "region ED")] {
        let count = entries
            .iter()
            .filter(|entry| {
                entry.resource.type_id == type_id && entry.resource.group == region_group
            })
            .count();
        assert_eq!(
            count, 341,
            "{label} tiles keyed by the derived region group"
        );
    }
    // Region props: 15 donor props + region env prop (494F8678), all under the derived group.
    let region_props: Vec<&simoder_mods::schema4::PlannedEntry> = entries
        .iter()
        .filter(|entry| entry.resource.type_id == prop_type && entry.resource.group == region_group)
        .collect();
    assert_eq!(region_props.len(), 16, "15 donor props + region env prop");
    assert!(
        region_props
            .iter()
            .any(|entry| entry.resource.instance == simoder_mods::schema4::ENV_PROP_INSTANCE)
    );
    assert!(
        region_props
            .iter()
            .any(|entry| entry.resource.instance
                == simoder_mods::schema4::REGION_DESCRIPTOR_INSTANCE)
    );
    // Region state TGI stays catalog-keyed; its state header env = the derived region group.
    let region_state = entries
        .iter()
        .find(|entry| entry.role() == "region.state")
        .expect("region.state");
    assert_eq!(region_state.resource, retail.region_state());
    assert_eq!(region_state.resource.group, retail.catalog_group());
    let region_raw = gunzip_state(&region_state.data).expect("gunzip region state");
    assert_eq!(
        decode_state_prefix(&region_raw)
            .expect("region state prefix")
            .0
            .environment,
        region_group
    );
    // No entry anywhere uses the fixed shared donor region group 0x6BEC5DFF.
    assert!(
        entries
            .iter()
            .all(|entry| entry.resource.group != 0x6BEC_5DFF),
        "fixed donor region group must not key any entry"
    );
    // City-scope groups remain the allocated city env / catalog (unchanged).
    let height = entries
        .iter()
        .find(|entry| entry.role() == "terrain.height")
        .expect("terrain.height");
    assert_eq!(height.resource.group, STRUCTURAL_CITY_ENVIRONMENT);
    assert_eq!(height.resource.group, 0x534D_0000);
    let city_env = entries
        .iter()
        .find(|entry| entry.role() == "city.environment")
        .expect("city.environment");
    assert_eq!(city_env.resource.group, STRUCTURAL_CITY_ENVIRONMENT);
    assert_eq!(
        entries
            .iter()
            .find(|entry| entry.role() == "region.template-binding")
            .expect("binding")
            .resource
            .type_id,
        prop_type
    );
    assert_eq!(
        entries
            .iter()
            .find(|entry| entry.role() == "region.city-list")
            .expect("city list")
            .resource
            .group,
        retail.city_list_group()
    );

    // Determinism + DBPF round-trip: the engine-readable region tiles are in the package under
    // the derived region group, never under the fixed shared donor group.
    let again = synthesize_region(dir.path(), "simoder.superflat-region", &region)
        .expect("second synthesis");
    assert_eq!(again.package_digest, synthesized.package_digest);
    let parsed = MemoryPackage::parse(&synthesized.package).expect("DBPF parses");
    let count = |type_id: u32, group: u32| {
        parsed
            .entries()
            .iter()
            .filter(|resource| resource.id.type_id == type_id && resource.id.group == group)
            .count()
    };
    assert_eq!(
        count(f0_type, region_group),
        341,
        "region F0 under the derived region group"
    );
    assert_eq!(
        count(ed_type, region_group),
        341,
        "region ED under the derived region group"
    );
    assert_eq!(
        count(prop_type, region_group),
        16,
        "region props under the derived region group"
    );
    assert_eq!(
        count(f0_type, 0x6BEC_5DFF),
        0,
        "no region F0 under fixed donor group"
    );
    assert_eq!(
        count(ed_type, 0x6BEC_5DFF),
        0,
        "no region ED under fixed donor group"
    );
    assert_eq!(
        count(prop_type, 0x6BEC_5DFF),
        0,
        "no region props under fixed donor group"
    );
}
