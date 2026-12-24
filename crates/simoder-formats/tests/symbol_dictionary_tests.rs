//! Canonical symbol dictionary integrity, reverse lookup, reservation, and formatter tests.

use std::collections::HashSet;

use simoder_core::Tgi;
use simoder_formats::PropType;
use simoder_formats::symbol_dictionary::{
    DEPOSIT_SYMBOLS, FILE_TYPE_SYMBOLS, PROPERTY_SYMBOLS, RESERVED_SYMBOL_PREFIXES,
    RESOURCE_SYMBOLS, SCHEMA4_ROLES, SYMBOL_DICTIONARY_VERSION, SymbolProvenance, all_symbols,
    find_deposit_by_instance, find_property_by_id, find_resource_by_tgi, find_type_by_id,
    format_property_with_symbol, format_tgi_with_symbol, format_type_with_symbol,
    is_reserved_symbol_name, lookup_deposit_symbol, lookup_property_symbol, lookup_resource_symbol,
    lookup_schema4_role, lookup_type_symbol, symbol_namespaces,
};

/// Preserved Schema 4 names that intentionally retain their original camelCase spelling.
const LEGACY_CAMELCASE_ROLES: [&str; 3] = [
    "ui.isometricMap",
    "ui.loadingBackdrop",
    "ui.browseSellSheet",
];

fn is_dotted_snake_case(symbol: &str) -> bool {
    symbol.contains('.')
        && symbol.split('.').all(|segment| {
            !segment.is_empty()
                && segment
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
        })
}

#[test]
fn tables_have_no_duplicate_names_or_identities() {
    let mut names = HashSet::new();
    for (name, _category) in all_symbols() {
        assert!(
            names.insert(name),
            "duplicate canonical symbol name '{name}'"
        );
    }

    let mut resource_tgis: HashSet<Tgi> = HashSet::new();
    for entry in &RESOURCE_SYMBOLS {
        assert!(
            resource_tgis.insert(entry.tgi),
            "duplicate resource TGI {} for {}",
            entry.tgi,
            entry.symbol
        );
    }
    let mut property_ids = HashSet::new();
    for entry in &PROPERTY_SYMBOLS {
        assert!(
            property_ids.insert(entry.property_id),
            "duplicate property ID 0x{:08X} for {}",
            entry.property_id,
            entry.symbol
        );
    }
    let mut type_ids = HashSet::new();
    for entry in &FILE_TYPE_SYMBOLS {
        assert!(
            type_ids.insert(entry.type_id),
            "duplicate file type ID 0x{:08X} for {}",
            entry.type_id,
            entry.symbol
        );
    }
    let mut deposit_instances = HashSet::new();
    for entry in &DEPOSIT_SYMBOLS {
        assert!(
            deposit_instances.insert(entry.instance),
            "duplicate deposit instance 0x{:08X} for {}",
            entry.instance,
            entry.symbol
        );
    }
    let mut role_names = HashSet::new();
    for entry in &SCHEMA4_ROLES {
        assert!(
            role_names.insert(entry.symbol),
            "duplicate Schema 4 role '{}'",
            entry.symbol
        );
    }
    assert_eq!(SYMBOL_DICTIONARY_VERSION, 2);
}

#[test]
fn canonical_names_are_dotted_snake_case_and_reserved() {
    for (name, _category) in all_symbols() {
        assert!(
            RESERVED_SYMBOL_PREFIXES
                .iter()
                .any(|prefix| name.starts_with(prefix)),
            "canonical symbol '{name}' must use a reserved prefix"
        );
        if LEGACY_CAMELCASE_ROLES.contains(&name) {
            continue;
        }
        assert!(
            is_dotted_snake_case(name),
            "canonical symbol '{name}' is not dotted snake_case"
        );
    }
    assert!(
        SCHEMA4_ROLES
            .iter()
            .all(|entry| is_reserved_symbol_name(entry.symbol))
    );
}

#[test]
fn reverse_lookup_round_trips_every_entry_and_formats_known_symbols() {
    for entry in &RESOURCE_SYMBOLS {
        assert_eq!(lookup_resource_symbol(entry.symbol).unwrap().tgi, entry.tgi);
        assert_eq!(
            find_resource_by_tgi(entry.tgi).unwrap().symbol,
            entry.symbol
        );
    }
    for entry in &PROPERTY_SYMBOLS {
        assert_eq!(
            lookup_property_symbol(entry.symbol).unwrap().property_id,
            entry.property_id
        );
        assert_eq!(
            find_property_by_id(entry.property_id).unwrap().symbol,
            entry.symbol
        );
    }
    for entry in &FILE_TYPE_SYMBOLS {
        assert_eq!(
            lookup_type_symbol(entry.symbol).unwrap().type_id,
            entry.type_id
        );
        assert_eq!(find_type_by_id(entry.type_id).unwrap().symbol, entry.symbol);
    }
    for entry in &DEPOSIT_SYMBOLS {
        assert_eq!(
            lookup_deposit_symbol(entry.symbol).unwrap().instance,
            entry.instance
        );
        assert_eq!(
            find_deposit_by_instance(entry.instance).unwrap().symbol,
            entry.symbol
        );
    }
    for entry in &SCHEMA4_ROLES {
        assert_eq!(
            lookup_schema4_role(entry.symbol).unwrap().symbol,
            entry.symbol
        );
        if let Some(instance) = entry.deposit_map_instance() {
            assert_eq!(
                find_deposit_by_instance(instance).unwrap().instance,
                instance
            );
        }
    }

    let water_tower = Tgi {
        type_id: 0x00B1_B104,
        group: 0x40E0_C000,
        instance: 0xBBF2_40B9,
    };
    assert_eq!(
        format_tgi_with_symbol(water_tower),
        "building.water_tower (00B1B104:40E0C000:BBF240B9)"
    );
    assert_eq!(
        format_property_with_symbol(0x09AE_19D7),
        "prop.upkeep_cost (0x09AE19D7)"
    );
    assert_eq!(
        format_type_with_symbol(0x00B1_B104),
        "type.prop (0x00B1B104)"
    );
}

#[test]
fn unknown_lookup_errors_name_the_dictionary_version() {
    let unknown_symbol = "building.unknown";
    let error = lookup_resource_symbol(unknown_symbol).unwrap_err();
    assert_eq!(error.dictionary_version(), SYMBOL_DICTIONARY_VERSION);
    assert!(error.to_string().contains(unknown_symbol));
    assert!(
        error
            .to_string()
            .contains(&format!("v{SYMBOL_DICTIONARY_VERSION}"))
    );

    for error in [
        lookup_property_symbol("prop.unknown").unwrap_err(),
        lookup_type_symbol("type.unknown").unwrap_err(),
        lookup_deposit_symbol("deposit.unknown").unwrap_err(),
        lookup_schema4_role("terrain.unknown").unwrap_err(),
    ] {
        assert_eq!(error.dictionary_version(), SYMBOL_DICTIONARY_VERSION);
        assert!(
            error
                .to_string()
                .contains(&format!("v{SYMBOL_DICTIONARY_VERSION}"))
        );
    }

    let unknown_tgi = Tgi {
        type_id: 0x00B1_B104,
        group: 0x1234_5678,
        instance: 0x9ABC_DEF0,
    };
    assert_eq!(format_tgi_with_symbol(unknown_tgi), unknown_tgi.to_string());
    assert_eq!(format_property_with_symbol(0x1234_5678), "0x12345678");
    assert_eq!(format_type_with_symbol(0x1234_5678), "0x12345678");
    assert!(find_resource_by_tgi(unknown_tgi).is_none());
    assert!(find_property_by_id(0x1234_5678).is_none());
    assert!(find_type_by_id(0x1234_5678).is_none());
    assert!(find_deposit_by_instance(0x1234_5678).is_none());
}

#[test]
fn reserved_names_reject_canonical_prefixes_and_allow_mod_local_aliases() {
    for prefix in RESERVED_SYMBOL_PREFIXES {
        assert!(is_reserved_symbol_name(&format!("{prefix}custom")));
    }
    for entry in &RESOURCE_SYMBOLS {
        assert!(is_reserved_symbol_name(entry.symbol));
    }
    for entry in &PROPERTY_SYMBOLS {
        assert!(is_reserved_symbol_name(entry.symbol));
    }
    for alias in [
        "sanitizer",
        "water_tower",
        "operatingCost",
        "mymod.custom_tower",
        "cost",
        "unit",
    ] {
        assert!(
            !is_reserved_symbol_name(alias),
            "mod-local alias '{alias}' must stay allowed"
        );
    }
}

#[test]
fn t3_region_prop_symbols_match_the_extraction_inputs() {
    // Group 0xC2A9C48F is the retail CapeTrinity region group; extracts these fourteen
    // PROP resources from SimCity_RegionTerrain0.package.
    let expected_resources = [
        ("prop.resource.cape_trinity.ore_brushes", 0x0284_3A04),
        ("prop.resource.cape_trinity.forest_brushes", 0x06F0_82FB),
        ("prop.resource.cape_trinity.terrain_editor", 0x0A20_698B),
        ("prop.resource.cape_trinity.soil_brushes", 0x196F_C73D),
        (
            "prop.resource.cape_trinity.desirability_brushes",
            0x277B_D429,
        ),
        ("prop.resource.cape_trinity.tessendorf_water", 0x2FFD_7EED),
        ("prop.resource.cape_trinity.heightmap_brushes", 0x3BAB_B8DB),
        ("prop.resource.cape_trinity.region_descriptor", 0x51E7_A18D),
        ("prop.resource.cape_trinity.forest_map_min_max", 0x5950_4252),
        (
            "prop.resource.cape_trinity.desirability_two_brushes",
            0x6682_666B,
        ),
        ("prop.resource.cape_trinity.oil_brushes", 0x9B2B_B418),
        ("prop.resource.cape_trinity.coal_brushes", 0xAD03_BA05),
        (
            "prop.resource.cape_trinity.water_table_brushes",
            0xAE71_A653,
        ),
        ("prop.resource.cape_trinity.grass", 0xFD3D_2ED9),
    ];
    for (symbol, instance) in expected_resources {
        let tgi = Tgi {
            type_id: 0x00B1_B104,
            group: 0xC2A9_C48F,
            instance,
        };
        let entry = lookup_resource_symbol(symbol).unwrap();
        assert_eq!(entry.tgi, tgi, "{symbol} TGI");
        assert_eq!(entry.provenance, SymbolProvenance::T3RuntimeExtraction);
        assert_eq!(find_resource_by_tgi(tgi).unwrap().symbol, symbol);
        assert_eq!(format_tgi_with_symbol(tgi), format!("{symbol} ({tgi})"));
    }

    let expected_properties = [
        ("prop.region_brush.effect_keys", 0x02A9_07B5, PropType::Key),
        (
            "prop.region_brush.effect_transforms",
            0x02A9_07B6,
            PropType::Transform,
        ),
        (
            "prop.region_brush.effect_time",
            0x03A2_3F97,
            PropType::Float,
        ),
        (
            "prop.region_brush.effect_seed",
            0x03DD_8E59,
            PropType::UInt32,
        ),
        (
            "prop.region_brush.effect_intensity",
            0x03DD_8E5A,
            PropType::Float,
        ),
        (
            "prop.region_brush.target_heightmap",
            0x0DBA_3A9C,
            PropType::String8,
        ),
        (
            "prop.region_brush.resolution",
            0x0DC0_97E3,
            PropType::UInt32,
        ),
        ("prop.region_brush.map_type", 0x0DE4_3899, PropType::UInt32),
        (
            "prop.region.height_half_range",
            0x00FE_AAB3,
            PropType::Float,
        ),
        ("prop.region.sea_level", 0x0E16_BE1A, PropType::Float),
        ("prop.region.full_extent", 0xB0AA_B5B1, PropType::Int32),
        (
            "prop.region.forest_map_min_max",
            0xEFE6_54C7,
            PropType::Vector2,
        ),
    ];
    for (symbol, property_id, prop_type) in expected_properties {
        let entry = lookup_property_symbol(symbol).unwrap();
        assert_eq!(entry.property_id, property_id, "{symbol} id");
        assert_eq!(entry.prop_type, prop_type, "{symbol} type");
        assert_eq!(entry.provenance, SymbolProvenance::T3RuntimeExtraction);
        assert_eq!(find_property_by_id(property_id).unwrap().symbol, symbol);
        assert_eq!(
            format_property_with_symbol(property_id),
            format!("{symbol} (0x{property_id:08X})")
        );
    }

    // The shared 00B2CCCA name field is already canonical for environment/brush list names.
    assert_eq!(
        lookup_property_symbol("prop.region_environment.name")
            .unwrap()
            .property_id,
        0x00B2_CCCA
    );

    // The generated style declarations group the new resources/properties under their dotted
    // namespaces (the nested tree is derived from the same static tables).
    let namespaces = symbol_namespaces();
    let Some(simoder_formats::symbol_dictionary::SymbolNamespaceEntry::Namespace(cape_trinity)) =
        namespaces.resources.get("cape_trinity")
    else {
        panic!("resources.cape_trinity namespace missing");
    };
    assert_eq!(cape_trinity.len(), 14);
    assert_eq!(
        cape_trinity.get("region_descriptor"),
        Some(
            &simoder_formats::symbol_dictionary::SymbolNamespaceEntry::Symbol(
                "prop.resource.cape_trinity.region_descriptor"
            )
        )
    );
    let Some(simoder_formats::symbol_dictionary::SymbolNamespaceEntry::Namespace(region_brush)) =
        namespaces.props.get("region_brush")
    else {
        panic!("props.region_brush namespace missing");
    };
    assert_eq!(region_brush.len(), 8);
}
