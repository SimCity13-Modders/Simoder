//! Integration tests for the Schema 4 region-mod parser, dictionary and named rejection rules
//! (ADR-0004): positive parsing plus the manifest/role/raster/container/
//! legacy rules.

mod common;

use common::schema4::*;
use common::symbols::deposit_instance;
use simoder_mods::schema4::{
    RESOURCE_DICTIONARY_VERSION, RESOURCE_ROLES, RuleId, load_region_mod, resolve_role,
};

// --- positive ---------------------------------------------------------------------------------

#[test]
fn a_valid_schema4_mod_resolves_roles_profiles_and_policy_sizes() {
    let dir = valid_mod();
    let loaded = load_region_mod(dir.path()).expect("valid mod loads");
    assert_eq!(loaded.manifest().schema_version, 4);
    assert_eq!(loaded.manifest().contract, "simoder.region");
    assert_eq!(loaded.manifest().regions, ["superflat"]);
    let region = only_region(dir.path());
    assert_eq!(region.name, "superflat");
    assert_eq!((region.width_meters, region.height_meters), (8192, 8192));
    assert_eq!(region.level_name_key, "region.superflat.name");
    assert_eq!(region.icon.as_deref(), Some("images/icon.png"));
    assert_eq!(region.image_slots["ui.thumb"], "images/thumb.png");
    assert_eq!(region.image_slots.len(), 2);

    let city = &region.cities[0];
    assert_eq!(city.name, "superflat-city");
    assert_eq!((city.width_meters, city.height_meters), (8192, 8192));
    assert_eq!((city.raster_width, city.raster_height), (1024, 1024));
    assert_eq!(city.profile().side_meters(), 8192);
    assert_eq!(
        city.raster_resolutions()
            .side_px(simoder_formats::region_profile::RasterFamily::TerrainHeight),
        1024
    );
    assert_eq!(
        city.deposits
            .iter()
            .map(|layer| (layer.role, layer.instance))
            .collect::<Vec<_>>(),
        [
            ("city.deposits.coal", deposit_instance("deposit.coal")),
            ("city.deposits.ore", deposit_instance("deposit.ore")),
        ]
    );
    assert!(
        !city.rasters.contains_key("terrain.height"),
        "per-city terrain.height is retired"
    );
    assert_eq!(city.rasters["deposits.ore"], 1024);
}

#[test]
fn the_dictionary_seeds_every_adr_role_and_pins_the_deposit_ids() {
    assert_eq!(RESOURCE_DICTIONARY_VERSION, 1);
    assert_eq!(RESOURCE_ROLES.len(), 11);
    for role in [
        "terrain.height",
        "terrain.water",
        "terrain.pollution",
        "city.deposits.coal",
        "city.deposits.ore",
        "city.deposits.oil",
        "city.deposits.water",
        "ui.thumb",
        "ui.isometricMap",
        "ui.loadingBackdrop",
        "ui.browseSellSheet",
    ] {
        assert!(resolve_role(role).is_ok(), "seed role {role}");
    }
    for (role, symbol) in [
        ("city.deposits.coal", "deposit.coal"),
        ("city.deposits.ore", "deposit.ore"),
        ("city.deposits.oil", "deposit.oil"),
        ("city.deposits.water", "deposit.water"),
    ] {
        let instance = deposit_instance(symbol);
        assert_eq!(
            resolve_role(role).unwrap().deposit_map_instance(),
            Some(instance),
            "{role}"
        );
    }
    let error = resolve_role("terrain.fog").expect_err("unknown role");
    let text = error.to_string();
    assert!(text.contains("terrain.fog"), "{text}");
    assert!(text.contains("dictionary v1"), "{text}");
}

// --- unknown-field ----------------------------------------------------------------------------

#[test]
fn unknown_fields_are_rejected_with_the_named_rule_in_every_manifest() {
    let dir = valid_mod();
    write(
        dir.path(),
        "mod.toml",
        format!("mystery = 1\n{}", manifest(&["superflat"])).as_bytes(),
    );
    let error = load_region_mod(dir.path()).expect_err("unknown mod field refused");
    assert_eq!(error.rule(), RuleId::UnknownField, "{error}");
    assert_eq!(error.location(), "mod.toml");

    let dir = valid_mod();
    write_region(
        dir.path(),
        "superflat",
        &format!("mystery = 1\n{}", region_toml("superflat")),
        "superflat-city",
        &city_toml("superflat-city"),
    );
    let rejected = rejection(dir.path());
    assert_eq!(rejected.rule(), RuleId::UnknownField, "{rejected}");
    assert!(
        rejected
            .location()
            .ends_with("regions/superflat/region.toml")
    );

    let dir = valid_mod();
    write_region(
        dir.path(),
        "superflat",
        &region_toml("superflat"),
        "superflat-city",
        &format!("mystery = 1\n{}", city_toml("superflat-city")),
    );
    let rejected = rejection(dir.path());
    assert_eq!(rejected.rule(), RuleId::UnknownField, "{rejected}");
    assert!(
        rejected.location().ends_with("city.toml"),
        "{}",
        rejected.location()
    );
}

// --- unknown-role / role kind -----------------------------------------------------------------

#[test]
fn unknown_roles_are_rejected_naming_the_role_and_dictionary_version() {
    let dir = valid_mod();
    write_region(
        dir.path(),
        "superflat",
        &region_toml("superflat"),
        "superflat-city",
        &city_toml("superflat-city").replace(
            "deposits = [\"city.deposits.coal\", \"city.deposits.ore\"]",
            "deposits = [\"city.deposits.gold\"]",
        ),
    );
    let rejected = rejection(dir.path());
    assert_eq!(rejected.rule(), RuleId::UnknownRole, "{rejected}");
    assert!(
        rejected.message().contains("city.deposits.gold"),
        "{rejected}"
    );
    assert!(rejected.message().contains("dictionary v1"), "{rejected}");
    assert!(rejected.location().contains("deposits.city.deposits.gold"));

    // Hex in a mod is not a role: it fails closed like any unknown role.
    // The hex is the canonical dictionary deposit instance, proving even a real id is rejected
    // where the symbolic role name is required.
    let coal_hex = format!("0x{:08X}", deposit_instance("deposit.coal"));
    let dir = valid_mod();
    write_region(
        dir.path(),
        "superflat",
        &region_toml("superflat"),
        "superflat-city",
        &city_toml("superflat-city").replace(
            "deposits = [\"city.deposits.coal\", \"city.deposits.ore\"]",
            &format!("deposits = [\"{coal_hex}\"]"),
        ),
    );
    let rejected = rejection(dir.path());
    assert_eq!(rejected.rule(), RuleId::UnknownRole, "{rejected}");
    assert!(rejected.message().contains(&coal_hex), "{rejected}");

    let dir = valid_mod();
    write_region(
        dir.path(),
        "superflat",
        &region_toml("superflat").replace(
            "\"ui.isometricMap\" = \"images/map.png\"",
            "\"ui.mystery\" = \"images/map.png\"",
        ),
        "superflat-city",
        &city_toml("superflat-city"),
    );
    let rejected = rejection(dir.path());
    assert_eq!(rejected.rule(), RuleId::UnknownRole, "{rejected}");
    assert!(rejected.message().contains("ui.mystery"), "{rejected}");
    assert!(rejected.message().contains("dictionary v1"), "{rejected}");

    let dir = valid_mod();
    write_region(
        dir.path(),
        "superflat",
        &region_toml("superflat"),
        "superflat-city",
        &city_toml("superflat-city").replace("\"deposits.ore\" = 1024", "\"terrain.fog\" = 1024"),
    );
    let rejected = rejection(dir.path());
    assert_eq!(rejected.rule(), RuleId::UnknownRole, "{rejected}");
    assert!(rejected.message().contains("terrain.fog"), "{rejected}");
    assert!(rejected.message().contains("policy v1"), "{rejected}");
}

#[test]
fn a_known_role_used_in_the_wrong_slot_is_a_role_kind_mismatch() {
    let dir = valid_mod();
    write_region(
        dir.path(),
        "superflat",
        &region_toml("superflat").replace(
            "\"ui.isometricMap\" = \"images/map.png\"",
            "\"city.deposits.coal\" = \"images/map.png\"",
        ),
        "superflat-city",
        &city_toml("superflat-city"),
    );
    let rejected = rejection(dir.path());
    assert_eq!(rejected.rule(), RuleId::RoleKindMismatch, "{rejected}");

    let dir = valid_mod();
    write_region(
        dir.path(),
        "superflat",
        &region_toml("superflat"),
        "superflat-city",
        &city_toml("superflat-city").replace(
            "deposits = [\"city.deposits.coal\", \"city.deposits.ore\"]",
            "deposits = [\"ui.thumb\"]",
        ),
    );
    let rejected = rejection(dir.path());
    assert_eq!(rejected.rule(), RuleId::RoleKindMismatch, "{rejected}");
}

// --- bad-raster-class -------------------------------------------------------------------------

#[test]
fn bad_raster_classes_are_rejected_with_the_policy_expectation() {
    for (width, height, needles) in [
        (1000, 1000, vec!["1000", "not one of"]),
        (1024, 2048, vec!["1024", "2048", "equal raster classes"]),
    ] {
        let dir = valid_mod();
        write_region(
            dir.path(),
            "superflat",
            &region_toml("superflat"),
            "superflat-city",
            &city_toml("superflat-city")
                .replace("rasterWidth = 1024", &format!("rasterWidth = {width}"))
                .replace("rasterHeight = 1024", &format!("rasterHeight = {height}")),
        );
        let rejected = rejection(dir.path());
        assert_eq!(rejected.rule(), RuleId::BadRasterClass, "{rejected}");
        assert!(
            rejected.location().contains("city.toml:raster"),
            "{rejected}"
        );
        for needle in needles {
            assert!(rejected.message().contains(needle), "{needle}: {rejected}");
        }
    }

    // The `[rasters]` table is owned by the data-raster policy and is never rescaled.
    let dir = valid_mod();
    write_region(
        dir.path(),
        "superflat",
        &region_toml("superflat"),
        "superflat-city",
        &city_toml("superflat-city").replace("\"deposits.ore\" = 1024", "\"deposits.ore\" = 2048"),
    );
    let rejected = rejection(dir.path());
    assert_eq!(rejected.rule(), RuleId::BadRasterClass, "{rejected}");
    for needle in [
        "deposits.ore",
        "2048",
        "1024",
        "policy v1",
        "side_meters=8192",
    ] {
        assert!(rejected.message().contains(needle), "{needle}: {rejected}");
    }
}

// --- disallowed-container ---------------------------------------------------------------------

#[test]
fn package_scmod_and_dbpf_magic_anywhere_in_the_mod_are_rejected() {
    let dir = valid_mod();
    write(
        dir.path(),
        "assets/extra.package",
        b"not even a real package",
    );
    let error = load_region_mod(dir.path()).expect_err("package refused");
    assert_eq!(error.rule(), RuleId::DisallowedContainer, "{error}");
    assert_eq!(error.location(), "assets/extra.package");

    let dir = valid_mod();
    write(dir.path(), "Masks/Thing.SCMOD", b"mod container");
    let error = load_region_mod(dir.path()).expect_err("scmod refused");
    assert_eq!(error.rule(), RuleId::DisallowedContainer, "{error}");
    assert_eq!(error.location(), "Masks/Thing.SCMOD");

    let dir = valid_mod();
    write(dir.path(), "assets/blob.bin", b"DBPF\x00\x00\x00\x00");
    let error = load_region_mod(dir.path()).expect_err("DBPF magic refused");
    assert_eq!(error.rule(), RuleId::DisallowedContainer, "{error}");
    assert_eq!(error.location(), "assets/blob.bin");
    assert!(error.message().contains("DBPF"), "{error}");
}

// --- legacy-schema ----------------------------------------------------------------------------

#[test]
fn the_installed_schema2_superflat_layout_is_rejected_with_a_migration_message() {
    let dir = tempfile::tempdir().expect("temp dir");
    write(
        dir.path(),
        "mod.toml",
        b"schemaVersion = 2\nformat = \"simoder.authoring\"\n\n[metadata]\nid = \"simoder.superflat-region\"\nname = \"SuperFlat Region\"\nversion = \"0.1.0-alpha\"\n",
    );
    write(
        dir.path(),
        "region.toon",
        b"region:\n  id: superflat\n  resources[1]: assets/superflat.package\n  city[1]{box,environment,sideMeters,controlRtSide}:\n    superflat-city,3776914469,8192,2048\npreferredSlot: 9\n",
    );
    write(dir.path(), "assets/superflat.package", b"DBPF");
    let error = load_region_mod(dir.path()).expect_err("schema 2 refused");
    assert_eq!(error.rule(), RuleId::LegacySchema, "{error}");
    for needle in [
        "migration",
        "region.toon",
        "no schema-2/3 fallback",
        "regions/<name>/region.toml",
    ] {
        assert!(error.message().contains(needle), "{needle}: {error}");
    }
    assert_eq!(error.location(), "region.toon");
}

#[test]
fn schema2_and_schema3_manifests_and_a_lone_region_toon_have_no_accept_path() {
    // Schema 3 raw-resources manifest only.
    let dir = tempfile::tempdir().expect("temp dir");
    write(
        dir.path(),
        "mod.toml",
        b"schemaVersion = 3\ncontract = \"simoder.raw-resources\"\nrequiredCapabilities = [\"resource.replace\"]\n",
    );
    let error = load_region_mod(dir.path()).expect_err("schema 3 refused");
    assert_eq!(error.rule(), RuleId::LegacySchema, "{error}");
    assert!(error.message().contains("migration"), "{error}");

    // A lone schema-2 region.toon without a manifest is the same retired layout.
    let dir = tempfile::tempdir().expect("temp dir");
    write(
        dir.path(),
        "region.toon",
        b"region:\n  id: superflat\npreferredSlot: 9\n",
    );
    let error = load_region_mod(dir.path()).expect_err("region.toon refused");
    assert_eq!(error.rule(), RuleId::LegacySchema, "{error}");
    assert!(error.message().contains("migration"), "{error}");

    // A future schema version is an unsupported manifest, not a legacy layout.
    let dir = tempfile::tempdir().expect("temp dir");
    write(
        dir.path(),
        "mod.toml",
        b"schemaVersion = 5\ncontract = \"simoder.region\"\n",
    );
    let error = load_region_mod(dir.path()).expect_err("schema 5 refused");
    assert_eq!(error.rule(), RuleId::InvalidManifest, "{error}");
}
