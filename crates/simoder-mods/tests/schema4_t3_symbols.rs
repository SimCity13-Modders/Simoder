//! Canonical symbol integration for runtime extraction.
//!
//! Extraction reads fourteen PROP resources from the installed CapeTrinity region group
//! (`00B1B104:0xC2A9C48F:<instance>`) and empties four instance-scoped brush arrays. These tests
//! prove the canonical dictionary covers exactly those extraction inputs and that extracted
//! payloads carry the named/typed fields the dictionary documents. Real-data assertions are gated
//! on `using_real_game_data()`; the synthetic fixture still proves the fail-closed extraction
//! contract and the cleared-array behavior offline.

mod common;

use std::collections::BTreeMap;

use common::game_data::{ensure_game_data, using_real_game_data};
use simoder_core::Tgi;
use simoder_formats::symbol_dictionary::{
    find_property_by_id, find_resource_by_tgi, find_type_by_id, lookup_property_symbol,
    lookup_resource_symbol, lookup_type_symbol, resource_symbols,
};
use simoder_formats::{Kind, PROPERTY_RESOURCE_TYPE, PropType, PropertyFile, Value};
use simoder_mods::schema4::{
    REGION_PROP_GAME_DATA_INSTANCES, REGION_PROP_GROUP, neutral_region_props,
};

/// The four instance-scoped arrays the neutralizer empties, named through the dictionary.
const CLEARED_ARRAY_SYMBOLS: [&str; 4] = [
    "prop.region_brush.effect_keys",
    "prop.region_brush.effect_transforms",
    "prop.region_brush.effect_time",
    "prop.region_brush.effect_intensity",
];

/// The three EP1 state-template TGIs `state_templates.rs`/`game_data.rs` read as raw extraction
/// inputs. They stay unmapped: `RESOURCE_SYMBOLS` is PROP-only and there is no state-template
/// resource category (only the EGB type `type.egb_state` is canonical).
const STATE_TEMPLATE_GROUPS: [(u32, u32); 3] = [
    (0xEE6D_27AF, 0x031B_DB89),
    (0xDACB_5A49, 0x031B_DB87),
    (0xDACB_5A49, 0x7439_CB9C),
];

fn property_id(symbol: &str) -> u32 {
    lookup_property_symbol(symbol).unwrap().property_id
}

fn property<'a>(properties: &'a PropertyFile, symbol: &str) -> &'a simoder_formats::Property {
    let id = property_id(symbol);
    properties
        .values
        .iter()
        .find(|property| property.hash == id)
        .unwrap_or_else(|| panic!("missing field {symbol} (0x{id:08X})"))
}

fn resource_instance(symbol: &str) -> u32 {
    lookup_resource_symbol(symbol).unwrap().tgi.instance
}

#[test]
fn dictionary_covers_exactly_the_t3_region_prop_extraction_inputs() {
    let group = lookup_resource_symbol("prop.resource.cape_trinity.region_descriptor")
        .unwrap()
        .tgi
        .group;
    assert_eq!(group, REGION_PROP_GROUP);
    let mut dictionary_instances: Vec<u32> = resource_symbols()
        .filter(|entry| entry.tgi.type_id == PROPERTY_RESOURCE_TYPE && entry.tgi.group == group)
        .map(|entry| entry.tgi.instance)
        .collect();
    dictionary_instances.sort_unstable();
    let mut extraction_instances = REGION_PROP_GAME_DATA_INSTANCES.to_vec();
    extraction_instances.sort_unstable();
    assert_eq!(dictionary_instances, extraction_instances);
    assert_eq!(dictionary_instances.len(), 14);

    for &instance in &REGION_PROP_GAME_DATA_INSTANCES {
        let tgi = Tgi {
            type_id: PROPERTY_RESOURCE_TYPE,
            group,
            instance,
        };
        let symbol = find_resource_by_tgi(tgi).expect("T3 region prop TGI is canonical");
        assert!(
            symbol.symbol.starts_with("prop.resource.cape_trinity."),
            "unexpected T3 resource symbol: {}",
            symbol.symbol
        );
    }

    for symbol_name in CLEARED_ARRAY_SYMBOLS {
        let symbol = lookup_property_symbol(symbol_name).unwrap();
        assert_eq!(
            find_property_by_id(symbol.property_id).unwrap().symbol,
            symbol_name
        );
        assert_eq!(symbol.provenance.script_name(), "t3_runtime_extraction");
    }
}

#[test]
fn state_templates_keep_the_egb_type_symbol_and_document_the_unmapped_tgis() {
    let egb_type = lookup_type_symbol("type.egb_state").unwrap().type_id;
    assert_eq!(find_type_by_id(egb_type).unwrap().symbol, "type.egb_state");
    for (group, instance) in STATE_TEMPLATE_GROUPS {
        let tgi = Tgi {
            type_id: egb_type,
            group,
            instance,
        };
        assert!(
            find_resource_by_tgi(tgi).is_none(),
            "state-template TGI {tgi} has no dictionary category yet"
        );
    }
}

#[test]
fn extracted_region_props_match_the_canonical_symbols_and_clear_the_named_arrays() {
    ensure_game_data();
    let real = using_real_game_data();
    let records = neutral_region_props().expect("neutral region props extract");
    assert_eq!(records.len(), REGION_PROP_GAME_DATA_INSTANCES.len());

    let cleared_ids: Vec<u32> = CLEARED_ARRAY_SYMBOLS
        .iter()
        .map(|symbol| property_id(symbol))
        .collect();
    let mut seen_cleared = [false; 4];
    let mut by_instance = BTreeMap::new();
    for (instance, payload) in records.iter() {
        let properties = PropertyFile::parse(payload).expect("neutral prop parses");
        for property in &properties.values {
            if let Some(position) = cleared_ids.iter().position(|id| *id == property.hash) {
                seen_cleared[position] = true;
                assert!(
                    matches!(&property.kind, Kind::Array(items) if items.is_empty()),
                    "{instance:08X} field {:08X} must be emptied",
                    property.hash
                );
            }
            if real && let Some(symbol) = find_property_by_id(property.hash) {
                assert_eq!(
                    property.prop_type, symbol.prop_type,
                    "{instance:08X} field {:08X} ({}) type",
                    property.hash, symbol.symbol
                );
            }
        }
        by_instance.insert(*instance, properties);
    }
    assert_eq!(
        seen_cleared, [true; 4],
        "all four cleared arrays were observed"
    );

    if !real {
        return;
    }

    // Real installed data: verify the descriptor scalar fields named by the dictionary.
    let descriptor =
        &by_instance[&resource_instance("prop.resource.cape_trinity.region_descriptor")];
    for (symbol, expected_type) in [
        ("prop.region.height_half_range", PropType::Float),
        ("prop.region.sea_level", PropType::Float),
        ("prop.region.full_extent", PropType::Int32),
        ("prop.region.numeric_id", PropType::String8),
        ("prop.region.visible_size", PropType::Int32),
    ] {
        assert_eq!(
            property(descriptor, symbol).prop_type,
            expected_type,
            "{symbol}"
        );
    }

    // Forest map min/max is a 341-entry Vector2 table.
    let forest = &by_instance[&resource_instance("prop.resource.cape_trinity.forest_map_min_max")];
    let forest_min_max = property(forest, "prop.region.forest_map_min_max");
    assert_eq!(forest_min_max.prop_type, PropType::Vector2);
    assert!(matches!(&forest_min_max.kind, Kind::Array(items) if items.len() == 341));

    // Each brush list carries the target heightmap, resolution and (where present) typed-map index
    // named by `prop.region_brush.*`; the base heightmap list has no typed-map index.
    let brush_targets = [
        (
            "prop.resource.cape_trinity.ore_brushes",
            "oreheightmap",
            128_u32,
            Some(6_u32),
        ),
        (
            "prop.resource.cape_trinity.forest_brushes",
            "forestheightmap",
            128,
            Some(3),
        ),
        (
            "prop.resource.cape_trinity.soil_brushes",
            "soilheightmap",
            128,
            Some(1),
        ),
        (
            "prop.resource.cape_trinity.desirability_brushes",
            "desirabilityheightmap",
            128,
            Some(8),
        ),
        (
            "prop.resource.cape_trinity.heightmap_brushes",
            "heightmap",
            256,
            None,
        ),
        (
            "prop.resource.cape_trinity.desirability_two_brushes",
            "desirabilityTwoheightmap",
            128,
            Some(9),
        ),
        (
            "prop.resource.cape_trinity.oil_brushes",
            "oilheightmap",
            128,
            Some(4),
        ),
        (
            "prop.resource.cape_trinity.coal_brushes",
            "coalheightmap",
            128,
            Some(5),
        ),
        (
            "prop.resource.cape_trinity.water_table_brushes",
            "watertableheightmap",
            128,
            Some(2),
        ),
    ];
    for (resource_symbol, target, resolution, map_type) in brush_targets {
        let instance = resource_instance(resource_symbol);
        let properties = &by_instance[&instance];
        assert_eq!(
            property(properties, "prop.region_brush.target_heightmap").kind,
            Kind::Scalar(Value::String8(target.to_string())),
            "{resource_symbol} target"
        );
        assert_eq!(
            property(properties, "prop.region_brush.resolution").kind,
            Kind::Scalar(Value::UInt32(resolution)),
            "{resource_symbol} resolution"
        );
        let map_type_id = property_id("prop.region_brush.map_type");
        let map_type_field = properties
            .values
            .iter()
            .find(|property| property.hash == map_type_id);
        match map_type {
            Some(value) => assert_eq!(
                map_type_field
                    .unwrap_or_else(|| panic!("{resource_symbol} missing map type"))
                    .kind,
                Kind::Scalar(Value::UInt32(value)),
                "{resource_symbol} map type"
            ),
            None => assert!(
                map_type_field.is_none(),
                "{resource_symbol} unexpectedly has a map type"
            ),
        }
        let brush_fields = CLEARED_ARRAY_SYMBOLS
            .into_iter()
            .chain(["prop.region_brush.effect_seed"]);
        for field_symbol in brush_fields {
            let field = property(properties, field_symbol);
            assert!(
                matches!(&field.kind, Kind::Array(items) if items.is_empty()),
                "{resource_symbol} {field_symbol} must be an empty array"
            );
        }
    }
}
