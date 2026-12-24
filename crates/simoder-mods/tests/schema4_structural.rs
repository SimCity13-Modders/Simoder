//! Structural entry payload tests.
//!
//! Shipped anchor parity for the three derivable structural entries — routes, template binding and
//! city list — plus plan emission: TGI, payload, count and DBPF round-trip/determinism. The
//! remaining shipped structural entries are donor/framework-owned.

mod common;

use std::collections::BTreeMap;

use common::game_data::{ensure_game_data, using_real_game_data};
use common::schema4::*;
use common::symbols::type_id;
use simoder_formats::{Kind, PropertyFile, Value};
use simoder_mods::schema4::{
    DESCRIPTOR_REGION_ID_HASH, DESCRIPTOR_VISIBLE_SIZE_HASH, EntryRole, REGION_DESCRIPTOR_INSTANCE,
    ROUTES_PAYLOAD_BYTES, RetailTemplate, STRUCTURAL_CITY_ENVIRONMENT, STRUCTURAL_CITY_UID,
    WATER_BOUNDS_INSTANCE, binding_payload, city_environment_payload, city_list_payload,
    neutral_region_props, plan_region, region_environment_payload, region_prop_instances,
    routes_payload, sha256_hex, synthesize_region, try_patched_region_props, water_bounds_payload,
};

const SHIPPED_TEMPLATE: &str = "OpenSCPHalfCoast";
const SHIPPED_SLUG: &str = "openscp_halfcoast";
const SHIPPED_REGION_ID: &str = "1840525230";

fn shipped_template() -> RetailTemplate<'static> {
    RetailTemplate::new(SHIPPED_TEMPLATE, SHIPPED_SLUG, SHIPPED_REGION_ID)
}

#[test]
fn the_structural_payloads_reproduce_the_shipped_anchors_for_the_shipped_identity() {
    let retail = shipped_template();

    // Routes: 08068AEE:77FA899E:F9B19BD3, 12 zero bytes (digest 15ec7bf0…).
    assert_eq!(
        (
            retail.routes().type_id,
            retail.routes().group,
            retail.routes().instance
        ),
        (type_id("type.routes"), 0x77FA_899E, 0xF9B1_9BD3)
    );
    let routes = routes_payload();
    assert_eq!(routes.len(), ROUTES_PAYLOAD_BYTES);
    assert_eq!(routes, vec![0_u8; 12]);
    assert_eq!(
        sha256_hex(&routes),
        "15ec7bf0b50732b49f8228e07d24365338f9e3ab994b00af08e5a3bffe55fd8b"
    );

    // Template binding: 00B1B104:95F4AEF0:C10F5D9E, 128 B (digest e4126855…).
    assert_eq!(
        (
            retail.bindings().type_id,
            retail.bindings().group,
            retail.bindings().instance
        ),
        (type_id("type.prop"), 0x95F4_AEF0, 0xC10F_5D9E)
    );
    let binding = binding_payload(&retail, 1026);
    assert_eq!(binding.len(), 128);
    assert_eq!(
        sha256_hex(&binding),
        "e41268554f376ebc3094fc623fa8daf9369c8f0255f1f3e9bc5a118f0716900b"
    );

    // City list: 00B1B104:A53A3CF6:2B9C480C, 120 B (digest ae887b7d…).
    assert_eq!(
        (
            retail.city_list().type_id,
            retail.city_list().group,
            retail.city_list().instance
        ),
        (type_id("type.prop"), 0xA53A_3CF6, 0x2B9C_480C)
    );
    let city_list = city_list_payload(&retail, 1026, 0xE11F_2425);
    assert_eq!(city_list.len(), 120);
    assert_eq!(
        sha256_hex(&city_list),
        "ae887b7d69c630469f2020a6e05e9a1a2fce53bbefe62140b3872761133c7085"
    );

    // Deterministic builders.
    assert_eq!(binding_payload(&retail, 1026), binding);
    assert_eq!(city_list_payload(&retail, 1026, 0xE11F_2425), city_list);
}

/// Shipped SHA-256 anchors for the fifteen region props: the historical donor payloads
/// that the real-data runtime extraction must reproduce byte-for-byte (EA-byte parity pins).
/// The instances come from the canonical dictionary-backed region-prop table (sorted by
/// instance); only the shipped payload digests are pinned here.
const SHIPPED_REGION_PROP_DIGESTS: [&str; 15] = [
    "e67c76baa6fa9eb042c51ebe84747f61e2b00c313deb10da6f93dc35b6c440b8", // prop.resource.cape_trinity.ore_brushes
    "fe30ca2ea34e8197a7fcf77353613cb7a0217e157a63ca43a735e22d16586db7", // prop.resource.cape_trinity.forest_brushes
    "a631acf9327c466ee57147d12970db7d7dc19a843d1b9ec2109c17c3a86a94b8", // prop.resource.cape_trinity.terrain_editor
    "86c3e5f42671980d7d1534d2971a5dbdf4d560c551ecaa9fc60727dcacabf024", // prop.resource.cape_trinity.soil_brushes
    "0096e25df6528e0445f8dce9756775cf9527dbc48ba4e36b7732751c31706e50", // prop.resource.cape_trinity.desirability_brushes
    "b763ae7968276741b093c4ad1a4b658c950ad56789467d26c671d8bf9e7dc0cd", // prop.resource.cape_trinity.tessendorf_water
    "321a29d3c42ce4235f5198b8d41f1691797e913ae5c2f2d3aedc93926bb92930", // prop.resource.cape_trinity.heightmap_brushes
    "0d637d26e5184827a92711a3df37ee77f6c23235177d2b4ec32f417cd95058fd", // prop.resource.cape_trinity.region_descriptor
    "bd19dcad3548ed04f6f33ee713ffbbc07d34bef406e36d50681bb6855548cf94", // prop.resource.cape_trinity.forest_map_min_max
    "c1b86b7a5359e4029e198b9fe12f3afb146e23248556e2dc4c544a0c51021bb8", // prop.resource.cape_trinity.desirability_two_brushes
    "f81e12d7e34277c2c871f2e692c1d2ab5ed5efe06712c4f864c6213b2221c163", // prop.resource.region_water_bounds
    "b26ef6713c9af5f9469307fbdffd6c52f5b9d642217d332f782adaf801d725dd", // prop.resource.cape_trinity.oil_brushes
    "6d92ce3c101ee3e2d03e758a9a646a4070cc8004233ed0cd9b7a13f92e108517", // prop.resource.cape_trinity.coal_brushes
    "a538ae1d400db5d06550c5929efa0c6944e4b3ffc4d2dd613cdbabb0c1afbdd6", // prop.resource.cape_trinity.water_table_brushes
    "d855197601c7d025613571800fb175bc144a3ea4105d54b82bbaf1275641f929", // prop.resource.cape_trinity.grass
];

/// Pair the dictionary-backed shipped region-prop instances with their pinned payload digests.
fn shipped_region_prop_digests() -> Vec<(u32, &'static str)> {
    let mut instances = simoder_mods::schema4::REGION_PROP_GAME_DATA_INSTANCES.to_vec();
    instances.push(WATER_BOUNDS_INSTANCE);
    instances.sort_unstable();
    instances
        .into_iter()
        .zip(SHIPPED_REGION_PROP_DIGESTS)
        .collect()
}

#[test]
fn the_region_props_are_built_from_runtime_neutral_props_with_identity_and_water_bounds() {
    // Identity/water-bounds invariants hold for every game-data source (real installed data or
    // the synthetic test package); only the shipped EA digests are gated on real game data.
    let _ = ensure_game_data();
    let retail = shipped_template();
    let field = vec![5696_u16; 4096 * 4096];
    let patched = try_patched_region_props(&retail, 8192, Some(&field))
        .expect("region props build from installed neutral props");
    assert_eq!(patched.len(), 15);
    // The fifteen instances are the sorted shipped set (the region env prop is built separately).
    let instances: Vec<u32> = patched.iter().map(|(instance, _)| *instance).collect();
    let shipped_sorted: Vec<u32> = shipped_region_prop_digests()
        .iter()
        .map(|(instance, _)| *instance)
        .collect();
    assert_eq!(instances, shipped_sorted);
    assert_eq!(region_prop_instances(), shipped_sorted);
    // The non-identity, non-water payloads are the runtime-extracted neutral props unchanged for
    // the shipped identity (key-group remapping is the identity mapping for it).
    let neutral = neutral_region_props().expect("neutral region props extract from game data");
    assert_eq!(neutral.len(), 14);
    let neutral_by_instance: BTreeMap<u32, &[u8]> = neutral
        .iter()
        .map(|(instance, payload)| (*instance, payload.as_slice()))
        .collect();
    let mut water_bounds_entry = None;
    for (instance, payload) in &patched {
        match *instance {
            REGION_DESCRIPTOR_INSTANCE => {}
            WATER_BOUNDS_INSTANCE => water_bounds_entry = Some(payload.as_slice()),
            _ => {
                let expected = neutral_by_instance
                    .get(instance)
                    .unwrap_or_else(|| panic!("neutral prop {instance:08X} extracted"));
                assert_eq!(
                    payload.as_slice(),
                    *expected,
                    "neutral region prop {instance:08X} is emitted unchanged for the shipped identity"
                );
            }
        }
    }
    // Region descriptor: only the two identity fields differ from the extracted neutral prop.
    let descriptor = patched
        .iter()
        .find(|(instance, _)| *instance == REGION_DESCRIPTOR_INSTANCE)
        .map(|(_, payload)| payload.as_slice())
        .expect("descriptor payload");
    let neutral_descriptor = *neutral_by_instance
        .get(&REGION_DESCRIPTOR_INSTANCE)
        .expect("neutral descriptor");
    let patched_file = PropertyFile::parse(descriptor).expect("patched descriptor parses");
    let neutral_file = PropertyFile::parse(neutral_descriptor).expect("neutral descriptor parses");
    assert_eq!(patched_file.values.len(), neutral_file.values.len());
    for property in &patched_file.values {
        let neutral_property = neutral_file
            .get(property.hash)
            .unwrap_or_else(|| panic!("neutral descriptor field {:08X}", property.hash));
        if property.hash == DESCRIPTOR_REGION_ID_HASH {
            assert_eq!(
                property.kind,
                Kind::Scalar(Value::String8(SHIPPED_REGION_ID.to_string())),
                "descriptor region numeric id"
            );
        } else if property.hash == DESCRIPTOR_VISIBLE_SIZE_HASH {
            assert_eq!(
                property.kind,
                Kind::Scalar(Value::Int32(8192)),
                "descriptor visible size"
            );
        } else {
            assert_eq!(
                property, neutral_property,
                "descriptor field {:08X} is the neutral value",
                property.hash
            );
        }
    }
    // Water bounds are derived from the field; the flat-5696 field reproduces the shipped map and
    // equals the generated no-field flat-5696 fallback.
    let water_bounds = water_bounds_payload(&field);
    assert_eq!(sha256_hex(&water_bounds), SHIPPED_REGION_PROP_DIGESTS[10]);
    assert_eq!(
        water_bounds_entry,
        Some(water_bounds.as_slice()),
        "authored flat-5696 field water bounds"
    );
    let no_field = try_patched_region_props(&retail, 8192, None)
        .expect("region props build without an authored field");
    assert_eq!(
        no_field
            .iter()
            .find(|(instance, _)| *instance == WATER_BOUNDS_INSTANCE)
            .map(|(_, payload)| payload.as_slice()),
        Some(water_bounds.as_slice()),
        "without an authored field the generated flat-5696 water bounds are emitted"
    );
    // Environment props: 56 B region env (`d08fb534…`), 36 B city env (`bded72c6…`).
    let region_env = region_environment_payload(&retail);
    assert_eq!(region_env.len(), 56);
    assert_eq!(
        sha256_hex(&region_env),
        "d08fb534f102fe48b7fbf51da229763e657113ef7af5284b0795ceac59827558"
    );
    let city_env = city_environment_payload(&retail, 0);
    assert_eq!(city_env.len(), 36);
    assert_eq!(
        sha256_hex(&city_env),
        "bded72c68afcf81dba0922877ce3345d581dc231a077fe1bb7c33bffc5a55421"
    );
}

#[test]
fn the_real_game_data_region_props_reproduce_the_shipped_byte_anchors() {
    if !using_real_game_data() {
        // The synthetic test package carries authored non-EA props; the shipped digest anchors
        // only apply to the installed retail data.
        return;
    }
    let retail = shipped_template();
    let field = vec![5696_u16; 4096 * 4096];
    let expected = shipped_region_prop_digests()
        .into_iter()
        .map(|(instance, digest)| (instance, digest.to_string()))
        .collect::<Vec<_>>();
    let actual = try_patched_region_props(&retail, 8192, Some(&field))
        .expect("region props build")
        .iter()
        .map(|(instance, payload)| (*instance, sha256_hex(payload)))
        .collect::<Vec<_>>();
    assert_eq!(
        actual, expected,
        "all fifteen region props byte-exact against the shipped anchors"
    );
    // Without an authored field the generated flat-5696 fallback reproduces the shipped water
    // bounds, so all fifteen anchors match again.
    let actual_no_field = try_patched_region_props(&retail, 8192, None)
        .expect("region props build without field")
        .iter()
        .map(|(instance, payload)| (*instance, sha256_hex(payload)))
        .collect::<Vec<_>>();
    assert_eq!(
        actual_no_field, expected,
        "all fifteen region props byte-exact without an authored field"
    );
}

#[test]
fn a_plan_emits_the_structural_entries_with_their_retail_identities_and_round_trips() {
    let _ = ensure_game_data();
    let root = tempfile::tempdir().expect("temp dir");
    let mod_dir = root.path().join("simoder.structural");
    write(&mod_dir, "mod.toml", manifest(&["superflat"]).as_bytes());
    write_region(
        &mod_dir,
        "superflat",
        &region_toml("superflat"),
        "superflat-city",
        &city_toml("superflat-city"),
    );
    let png = grayscale16_png(1, 1);
    for image in [
        "images/icon.png",
        "images/thumb.png",
        "images/map.png",
        "images/city.png",
    ] {
        write(&mod_dir, image, &png);
    }
    let region = only_region(&mod_dir);
    let plan = plan_region(&mod_dir, &region).expect("plan builds");

    // Minimal fixture: 9 region/city entries + 3 structural + 17 donor/env props + 341 ED tiles
    // (no terrain.png, so no F0 family; no locale, no control.png, no masks).
    let roles: Vec<String> = plan.entries.iter().map(|entry| entry.role()).collect();
    assert_eq!(plan.entries.len(), 370, "roles: {roles:?}");
    for role in [
        "region.routes",
        "region.template-binding",
        "region.city-list",
        "region.prop.51E7A18D",
        "region.prop.494F8678",
        "city.environment",
    ] {
        assert!(
            roles.contains(&role.to_string()),
            "missing {role}: {roles:?}"
        );
    }
    assert_eq!(
        roles
            .iter()
            .filter(|role| role.starts_with("region.prop."))
            .count(),
        16,
        "15 donor props + region env prop"
    );

    let retail = RetailTemplate::for_region(&region.name);
    let by_role = |role: &str| {
        plan.entries
            .iter()
            .find(|entry| entry.role() == role)
            .unwrap_or_else(|| panic!("missing role {role}"))
    };
    for (role, tgi, payload) in [
        ("region.routes", retail.routes(), routes_payload()),
        (
            "region.prop.51E7A18D",
            simoder_core::Tgi {
                type_id: type_id("type.prop"),
                group: retail.region_group(),
                instance: REGION_DESCRIPTOR_INSTANCE,
            },
            try_patched_region_props(&retail, region.width_meters, None)
                .expect("region props build")
                .into_iter()
                .find(|(instance, _)| *instance == REGION_DESCRIPTOR_INSTANCE)
                .map(|(_, payload)| payload)
                .expect("descriptor payload"),
        ),
        (
            "region.prop.494F8678",
            retail.region_environment(),
            region_environment_payload(&retail),
        ),
        (
            "city.environment",
            simoder_core::Tgi {
                type_id: type_id("type.prop"),
                group: STRUCTURAL_CITY_ENVIRONMENT,
                instance: simoder_mods::schema4::ENV_PROP_INSTANCE,
            },
            city_environment_payload(&retail, 0),
        ),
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
        let entry = by_role(role);
        assert_eq!(
            (
                entry.resource.type_id,
                entry.resource.group,
                entry.resource.instance
            ),
            (tgi.type_id, tgi.group, tgi.instance),
            "{role} TGI"
        );
        assert_eq!(entry.data, payload, "{role} payload");
    }
    // The plan's canonical single-city identity: allocated first-city uid base and environment base
    // (the shipped donor env 0xE11F2425 is only the parity-path constant `CITY_STATE_ENVIRONMENT`).
    assert_eq!(STRUCTURAL_CITY_UID, 1026);
    assert_eq!(STRUCTURAL_CITY_ENVIRONMENT, 0x534D_0000);
    assert!(matches!(
        by_role("region.routes").role,
        EntryRole::RegionRoutes
    ));
    assert!(matches!(
        by_role("region.template-binding").role,
        EntryRole::TemplateBinding
    ));
    assert!(matches!(
        by_role("region.city-list").role,
        EntryRole::CityList
    ));

    // Deterministic plan and DBPF round-trip: every planned structural entry is in the package.
    let again = plan_region(&mod_dir, &region).expect("second plan");
    assert_eq!(again, plan);
    let synthesized =
        synthesize_region(&mod_dir, "simoder.structural", &region).expect("synthesize");
    let parsed = simoder_formats::MemoryPackage::parse(&synthesized.package).expect("DBPF parses");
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
    for entry in &plan.entries {
        if !matches!(
            entry.role,
            EntryRole::RegionRoutes
                | EntryRole::TemplateBinding
                | EntryRole::CityList
                | EntryRole::RegionProp { .. }
                | EntryRole::CityEnvironment { .. }
        ) {
            continue;
        }
        let found = parsed
            .entries()
            .iter()
            .find(|resource| {
                resource.id.type_id == entry.resource.type_id
                    && resource.id.group == entry.resource.group
                    && resource.id.instance == entry.resource.instance
            })
            .unwrap_or_else(|| panic!("{} missing from the package", entry.role()));
        let data = parsed.read(found, 1 << 20).expect("entry reads");
        assert_eq!(data, entry.data, "{} round-trip bytes", entry.role());
    }
}
