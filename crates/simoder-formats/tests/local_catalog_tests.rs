//! Synthetic-package tests for local game catalog indexing and deterministic declarations.

use std::fs;
use std::path::Path;

use simoder_core::Tgi;
use simoder_formats::sc_properties::{
    Key, Kind, PARENT_HASH, PropType, Property, PropertyEncoding, PropertyFile, Value,
};
use simoder_formats::symbol_dictionary::{
    LocalCatalogError, LocalGameCatalog, lookup_property_symbol, lookup_resource_symbol,
    render_luau_declarations, render_typescript_declarations, select_ecogame_script_packages,
};

fn scalar(hash: u32, prop_type: PropType, value: Value) -> Property {
    Property {
        hash,
        prop_type,
        kind: Kind::Scalar(value),
        encoding: PropertyEncoding::default(),
    }
}

fn encode_prop(properties: Vec<Property>) -> Vec<u8> {
    PropertyFile {
        claimed_count: properties.len() as u32,
        values: properties,
    }
    .encode_canonical()
    .expect("synthetic property file encodes")
}

fn write_package(path: &Path, entries: &[(Tgi, Vec<u8>)]) {
    fs::create_dir_all(path.parent().expect("package parent")).expect("create package dir");
    let bytes = simoder_formats::build_resource_overlay(entries).expect("build overlay package");
    fs::write(path, bytes).expect("write package");
}

fn property_id(symbol: &str) -> u32 {
    lookup_property_symbol(symbol)
        .expect("canonical property symbol")
        .property_id
}

fn resource_tgi(symbol: &str) -> Tgi {
    lookup_resource_symbol(symbol)
        .expect("canonical resource symbol")
        .tgi
}

#[test]
fn ecogame_selection_keeps_highest_numeric_version_and_orders_overrides_before_base() {
    let temp = tempfile::tempdir().expect("temp dir");
    for name in [
        "SimCity-Scripts_257365692.package",
        "SimCity-Scripts_287520926.package",
        "SimCityDLCEP1-Scripts_287520926.package",
        "Sandbox-Scripts_999.package",
        "Sandbox-Scripts_1000.package",
        "notes.txt",
    ] {
        fs::write(temp.path().join(name), b"").expect("write fixture");
    }
    let selected = select_ecogame_script_packages(temp.path());
    let names: Vec<String> = selected
        .iter()
        .map(|(_, path)| {
            path.file_name()
                .expect("file name")
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(
        names,
        vec![
            "Sandbox-Scripts_1000.package",
            "SimCityDLCEP1-Scripts_287520926.package",
            "SimCity-Scripts_287520926.package",
        ]
    );
}

#[test]
fn scan_game_root_selects_highest_versions_and_indexes_parent_and_known_symbols() {
    let temp = tempfile::tempdir().expect("temp dir");
    let root = temp.path();
    let ecogame_dir = root.join("SimCityUserData").join("EcoGame");
    let water_tower = resource_tgi("building.water_tower");
    let region_descriptor = resource_tgi("prop.resource.region_descriptor");
    let parent_tgi = Tgi {
        type_id: 0x00B1_B104,
        group: 0x40E0_C000,
        instance: 0x1111_2222,
    };
    let upkeep = property_id("prop.upkeep_cost");
    let production = property_id("prop.water.production");
    let parent_property = scalar(
        PARENT_HASH,
        PropType::Key,
        Value::Key(Key {
            instance: parent_tgi.instance,
            type_id: parent_tgi.type_id,
            group: parent_tgi.group,
        }),
    );
    // Older base script package must be ignored in favor of the numerically higher version.
    write_package(
        &ecogame_dir.join("SimCity-Scripts_100.package"),
        &[(
            water_tower,
            encode_prop(vec![scalar(upkeep, PropType::Float, Value::Float(1.0))]),
        )],
    );
    write_package(
        &ecogame_dir.join("SimCity-Scripts_200.package"),
        &[(
            water_tower,
            encode_prop(vec![
                parent_property,
                scalar(upkeep, PropType::Float, Value::Float(100.0)),
                scalar(production, PropType::Float, Value::Float(2.0)),
                scalar(0xDEAD_BEEF, PropType::Float, Value::Float(3.0)),
            ]),
        )],
    );

    // Numeric version comparison must pick _10 over _9, and override packages beat base scripts.
    write_package(
        &ecogame_dir.join("Sandbox-Scripts_9.package"),
        &[(
            region_descriptor,
            encode_prop(vec![scalar(upkeep, PropType::Float, Value::Float(1.0))]),
        )],
    );
    write_package(
        &ecogame_dir.join("Sandbox-Scripts_10.package"),
        &[(
            region_descriptor,
            encode_prop(vec![
                scalar(upkeep, PropType::Float, Value::Float(1.0)),
                scalar(production, PropType::Float, Value::Float(2.0)),
            ]),
        )],
    );

    // A corrupt PROP payload is skipped and counted instead of failing the scan.
    let corrupt_tgi = Tgi {
        type_id: 0x00B1_B104,
        group: 0x1234_0000,
        instance: 0x0000_0001,
    };
    write_package(
        &ecogame_dir.join("Broken-Scripts_1.package"),
        &[(corrupt_tgi, b"not a property file".to_vec())],
    );

    // SimCityData EP1 outranks the base Game package for the same TGI.
    let data_dir = root.join("SimCityData");
    let data_tgi = Tgi {
        type_id: 0x00B1_B104,
        group: 0x6BEC_5DFF,
        instance: 0x9999_0001,
    };
    write_package(
        &data_dir.join("Game.package"),
        &[(
            data_tgi,
            encode_prop(vec![scalar(upkeep, PropType::Float, Value::Float(1.0))]),
        )],
    );
    write_package(
        &data_dir.join("EP1.package"),
        &[(
            data_tgi,
            encode_prop(vec![
                scalar(upkeep, PropType::Float, Value::Float(1.0)),
                scalar(production, PropType::Float, Value::Float(2.0)),
            ]),
        )],
    );

    let catalog = LocalGameCatalog::scan_game_root(root).expect("catalog scan");
    assert_eq!(catalog.package_count, 5);
    assert_eq!(catalog.skipped_entries, 1);
    assert!(
        catalog.failed_packages.is_empty(),
        "{:?}",
        catalog.failed_packages
    );
    assert_eq!(catalog.entries.len(), 3);
    assert!(catalog.entries.windows(2).all(|pair| {
        (pair[0].tgi.type_id, pair[0].tgi.group, pair[0].tgi.instance)
            < (pair[1].tgi.type_id, pair[1].tgi.group, pair[1].tgi.instance)
    }));

    let water = catalog.find_by_tgi(water_tower).expect("water tower entry");
    assert_eq!(water.canonical_symbol, Some("building.water_tower"));
    assert_eq!(water.parent, Some(parent_tgi));
    assert_eq!(water.property_count, 4);
    assert_eq!(
        water.known_property_symbols,
        vec!["prop.upkeep_cost", "prop.water.production"]
    );
    assert_eq!(water.source_package, "SimCity-Scripts_200.package");

    let region = catalog
        .find_by_tgi(region_descriptor)
        .expect("region descriptor entry");
    assert_eq!(
        region.canonical_symbol,
        Some("prop.resource.region_descriptor")
    );
    assert_eq!(region.property_count, 2);
    assert_eq!(region.source_package, "Sandbox-Scripts_10.package");

    let data = catalog.find_by_tgi(data_tgi).expect("SimCityData entry");
    assert_eq!(data.canonical_symbol, None);
    assert_eq!(data.property_count, 2);
    assert_eq!(data.source_package, "EP1.package");
    assert!(catalog.find_by_tgi(corrupt_tgi).is_none());
}

#[test]
fn scan_packages_reports_bad_packages_without_panicking() {
    let temp = tempfile::tempdir().expect("temp dir");
    let water_tower = resource_tgi("building.water_tower");
    let good = temp.path().join("Good.package");
    let corrupt = temp.path().join("Corrupt.package");
    write_package(
        &good,
        &[(
            water_tower,
            encode_prop(vec![scalar(
                property_id("prop.upkeep_cost"),
                PropType::Float,
                Value::Float(100.0),
            )]),
        )],
    );
    fs::write(&corrupt, b"not a dbpf package").expect("write corrupt package");
    let catalog = LocalGameCatalog::scan_packages(&[corrupt.clone(), good])
        .expect("scan packages is resilient");
    assert_eq!(catalog.package_count, 1);
    assert_eq!(catalog.entries.len(), 1);
    assert_eq!(catalog.failed_packages.len(), 1);
    assert!(catalog.failed_packages[0].contains("Corrupt.package"));

    let missing = temp.path().join("NoSuchRoot");
    assert_eq!(
        LocalGameCatalog::scan_game_root(&missing),
        Err(LocalCatalogError::MissingGameRoot { path: missing })
    );
}

#[test]
fn declarations_are_deterministic_complete_and_never_dump_local_contents() {
    let temp = tempfile::tempdir().expect("temp dir");
    let root = temp.path();
    let ecogame_dir = root.join("SimCityUserData").join("EcoGame");
    let water_tower = resource_tgi("building.water_tower");
    write_package(
        &ecogame_dir.join("SimCity-Scripts_7.package"),
        &[(
            water_tower,
            encode_prop(vec![scalar(
                property_id("prop.upkeep_cost"),
                PropType::Float,
                Value::Float(100.0),
            )]),
        )],
    );
    let catalog = LocalGameCatalog::scan_game_root(root).expect("catalog scan");

    for render in [
        render_luau_declarations as fn(Option<&LocalGameCatalog>) -> String,
        render_typescript_declarations,
    ] {
        let without_local = render(None);
        assert_eq!(without_local, render(None));
        assert!(!without_local.contains("Local game catalog"));
        assert!(without_local.contains("SimoderSymbolsApi"));
        assert!(without_local.contains("CanonicalResourceSymbol"));
        assert!(without_local.contains("CanonicalPropertySymbol"));
        assert!(without_local.contains("CanonicalDepositSymbol"));
        assert!(without_local.contains("CanonicalFileTypeSymbol"));
        assert!(without_local.contains("Schema4RoleSymbol"));
        for symbol in [
            "building.water_tower",
            "building.sanitizer",
            "prop.resource.region_descriptor",
            "prop.upkeep_cost",
            "prop.water.production",
            "prop.water.min_output",
            "deposit.coal",
            "type.prop",
            "terrain.height",
            "city.deposits.coal",
            "ui.thumb",
        ] {
            assert!(
                without_local.contains(&format!("\"{symbol}\"")),
                "missing {symbol}"
            );
        }

        let with_local = render(Some(&catalog));
        assert_eq!(with_local, render(Some(&catalog)));
        assert!(with_local.contains("Local game catalog: 1 package(s) scanned"));
        assert!(with_local.contains("1 PROP definition(s) indexed"));
        assert!(with_local.contains("0 skipped"));
        // Bounded summary only: local package names and payloads are never dumped.
        assert!(!with_local.contains("SimCity-Scripts_7.package"));
    }

    let luau = render_luau_declarations(Some(&catalog));
    assert!(luau.contains("export type CanonicalResourceSymbol = "));
    assert!(luau.contains("export type SimoderSymbolsApi = {"));
    assert!(luau.contains("export type SimoderSymbolDescriptor = {"));
    assert!(luau.contains("schema4: { city: { deposits: { coal: \"city.deposits.coal\""));
    let ts = render_typescript_declarations(Some(&catalog));
    assert!(ts.contains("export type CanonicalResourceSymbol = "));
    assert!(ts.contains("export interface SimoderSymbolsApi {"));
    assert!(ts.contains("export interface SimoderSymbolDescriptor {"));
    assert!(ts.contains("schema4: { readonly city: { readonly deposits:"));
}
