//! Canonical-symbol projection tests: production constants resolve to the dictionary single owner.

use simoder_core::Tgi;
use simoder_formats::symbol_dictionary::{
    CAPE_TRINITY_PROP_INSTANCES, CAPE_TRINITY_REGION_GROUP, CITY_ENVIRONMENT_INDEX_PROPERTY_ID,
    DEPOSIT_COAL_INSTANCE, DEPOSIT_OIL_INSTANCE, DEPOSIT_ORE_INSTANCE, DEPOSIT_WATER_INSTANCE,
    ENVIRONMENT_PROP_INSTANCE, REGION_BRUSH_CLEARED_ARRAY_PROPERTY_IDS,
    REGION_DESCRIPTOR_PROP_INSTANCE, REGION_NUMERIC_ID_PROPERTY_ID,
    REGION_VISIBLE_SIZE_PROPERTY_ID, REGION_WATER_BOUNDS_PROPERTY_ID, WATER_BOUNDS_PROP_INSTANCE,
    find_deposit_by_instance, find_property_by_id, find_resource_by_tgi, lookup_deposit_symbol,
    lookup_property_symbol, lookup_resource_symbol, lookup_type_symbol,
};
use simoder_mods::schema4::{
    CITY_ENVIRONMENT_INDEX_HASH, CITY_ENVIRONMENT_PROP_INSTANCE, DEPOSIT_ORDER,
    DESCRIPTOR_REGION_ID_HASH, DESCRIPTOR_VISIBLE_SIZE_HASH, ENV_PROP_INSTANCE,
    REGION_DESCRIPTOR_INSTANCE, REGION_PROP_GAME_DATA_INSTANCES, REGION_PROP_GROUP,
    STATE_LAYER_ORDER, WATER_BOUNDS_HASH, WATER_BOUNDS_INSTANCE,
};

#[test]
fn region_and_deposit_constants_project_dictionary_entries() {
    let region_env = lookup_resource_symbol("prop.resource.region_environment").unwrap();
    assert_eq!(ENV_PROP_INSTANCE, region_env.tgi.instance);
    assert_eq!(CITY_ENVIRONMENT_PROP_INSTANCE, ENV_PROP_INSTANCE);
    assert_eq!(ENV_PROP_INSTANCE, ENVIRONMENT_PROP_INSTANCE);

    let descriptor = lookup_resource_symbol("prop.resource.region_descriptor").unwrap();
    assert_eq!(REGION_DESCRIPTOR_INSTANCE, descriptor.tgi.instance);
    assert_eq!(REGION_DESCRIPTOR_INSTANCE, REGION_DESCRIPTOR_PROP_INSTANCE);

    let water_bounds = lookup_resource_symbol("prop.resource.region_water_bounds").unwrap();
    assert_eq!(WATER_BOUNDS_INSTANCE, water_bounds.tgi.instance);
    assert_eq!(WATER_BOUNDS_INSTANCE, WATER_BOUNDS_PROP_INSTANCE);

    assert_eq!(REGION_PROP_GROUP, CAPE_TRINITY_REGION_GROUP);
    assert_eq!(REGION_PROP_GAME_DATA_INSTANCES, CAPE_TRINITY_PROP_INSTANCES);
    let prop_type = lookup_type_symbol("type.prop").unwrap().type_id;
    for &instance in &REGION_PROP_GAME_DATA_INSTANCES {
        let tgi = Tgi {
            type_id: prop_type,
            group: REGION_PROP_GROUP,
            instance,
        };
        assert!(
            find_resource_by_tgi(tgi)
                .is_some_and(|entry| entry.symbol.starts_with("prop.resource.cape_trinity.")),
            "cape_trinity instance 0x{instance:08X} must resolve through the dictionary"
        );
    }

    assert_eq!(
        DESCRIPTOR_REGION_ID_HASH,
        lookup_property_symbol("prop.region.numeric_id")
            .unwrap()
            .property_id
    );
    assert_eq!(DESCRIPTOR_REGION_ID_HASH, REGION_NUMERIC_ID_PROPERTY_ID);
    assert_eq!(
        DESCRIPTOR_VISIBLE_SIZE_HASH,
        lookup_property_symbol("prop.region.visible_size")
            .unwrap()
            .property_id
    );
    assert_eq!(
        DESCRIPTOR_VISIBLE_SIZE_HASH,
        REGION_VISIBLE_SIZE_PROPERTY_ID
    );
    assert_eq!(
        CITY_ENVIRONMENT_INDEX_HASH,
        lookup_property_symbol("prop.city_environment.value")
            .unwrap()
            .property_id
    );
    assert_eq!(
        CITY_ENVIRONMENT_INDEX_HASH,
        CITY_ENVIRONMENT_INDEX_PROPERTY_ID
    );
    assert_eq!(
        WATER_BOUNDS_HASH,
        lookup_property_symbol("prop.region.water_bounds")
            .unwrap()
            .property_id
    );
    assert_eq!(WATER_BOUNDS_HASH, REGION_WATER_BOUNDS_PROPERTY_ID);
    for &id in &REGION_BRUSH_CLEARED_ARRAY_PROPERTY_IDS {
        assert!(
            find_property_by_id(id)
                .is_some_and(|entry| entry.symbol.starts_with("prop.region_brush.effect_")),
            "cleared region-brush array 0x{id:08X} must resolve through the dictionary"
        );
    }
}

#[test]
fn state_layer_deposits_project_dictionary_deposit_symbols() {
    let expected = [
        ("deposit.coal", DEPOSIT_COAL_INSTANCE),
        ("deposit.ore", DEPOSIT_ORE_INSTANCE),
        ("deposit.oil", DEPOSIT_OIL_INSTANCE),
        ("deposit.water", DEPOSIT_WATER_INSTANCE),
    ];
    assert_eq!(DEPOSIT_ORDER, expected.map(|(_, id)| id));
    for (symbol, id) in expected {
        let entry = lookup_deposit_symbol(symbol).unwrap();
        assert_eq!(entry.instance, id);
        assert_eq!(find_deposit_by_instance(id).unwrap().symbol, symbol);
        assert!(
            STATE_LAYER_ORDER.contains(&id),
            "{symbol} must appear in STATE_LAYER_ORDER"
        );
    }
}
