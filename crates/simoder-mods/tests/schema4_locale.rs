//! Locale merge and retail locale-table serialization tests.

use std::collections::BTreeMap;

use simoder_mods::schema4::{
    LOCALE_BOM, LocaleLayer, LocaleScope, SynthesisError, locale_tags, merge_locale_layers,
    parse_locale_file, serialize_locale_table,
};

/// The exact 194-byte shipped payload `0A98EAF0:02FABF01:477A301C` (OpenSCP `retail.rs:576-590`).
const SHIPPED_LOCALE_TABLE: &str = "\u{feff}{\r\n    \"0x384614f4\": \"Half Coast\",\r\n    \"0x2d9fdcc1\": \"An eight-kilometre coast with one city.\",\r\n    \"0x944da9f3\": \"East Shore\",\r\n    \"0xffed1a1c\": \"A highway crosses the eastern half.\"\r\n}\r\n";

#[test]
fn the_serializer_reproduces_the_shipped_194_byte_locale_table() {
    let bytes = serialize_locale_table(&[
        ("openscp_halfcoast_region_name", "Half Coast"),
        (
            "openscp_halfcoast_region_description",
            "An eight-kilometre coast with one city.",
        ),
        ("openscp_halfcoast_city_name", "East Shore"),
        (
            "openscp_halfcoast_city_description",
            "A highway crosses the eastern half.",
        ),
    ]);
    assert_eq!(bytes, SHIPPED_LOCALE_TABLE.as_bytes());
    assert_eq!(bytes.len(), 194);
    assert_eq!(&bytes[..3], &LOCALE_BOM);
    assert_eq!(&bytes[bytes.len() - 3..], b"}\r\n");
}

#[test]
fn layers_merge_mod_then_region_then_city_with_later_override() {
    let layer = |scope, city: Option<&str>, entries: &[(&str, &str)]| LocaleLayer {
        scope,
        city: city.map(str::to_string),
        locale: "en".to_string(),
        entries: entries
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect::<BTreeMap<_, _>>(),
    };
    let layers = vec![
        // Passed out of order on purpose; merge sorts by scope then city name.
        layer(
            LocaleScope::City,
            Some("city-b"),
            &[("city.b.name", "City B"), ("shared", "from city-b")],
        ),
        layer(
            LocaleScope::Mod,
            None,
            &[("shared", "from mod"), ("region.name", "Mod Name")],
        ),
        layer(
            LocaleScope::Region,
            None,
            &[("shared", "from region"), ("region.desc", "Region Desc")],
        ),
        layer(
            LocaleScope::City,
            Some("city-a"),
            &[("shared", "from city-a"), ("city.a.name", "City A")],
        ),
    ];
    assert_eq!(locale_tags(&layers), ["en"]);
    let payload = merge_locale_layers(&layers, "en");
    let merged: Vec<(&str, &str)> = vec![
        ("city.a.name", "City A"),
        ("city.b.name", "City B"),
        ("region.desc", "Region Desc"),
        ("region.name", "Mod Name"),
        ("shared", "from city-b"),
    ];
    assert_eq!(payload, serialize_locale_table(&merged));
    assert_eq!(
        payload,
        merge_locale_layers(&layers, "en"),
        "deterministic repeated merge"
    );
    // A locale with no layers merges to an empty table.
    assert_eq!(
        merge_locale_layers(&layers, "de"),
        b"\xef\xbb\xbf{\r\n}\r\n"
    );
}

#[test]
fn locale_files_are_flat_toml_string_maps() {
    let entries = parse_locale_file(
        "\"region.superflat.name\" = \"Super Flat\"\n\"city.a.name\" = \"City A\"\n",
        "locale/en.toml",
    )
    .expect("valid locale file");
    assert_eq!(entries["region.superflat.name"], "Super Flat");
    assert_eq!(entries.len(), 2);
    assert!(matches!(
        parse_locale_file("[nested]\nkey = \"value\"\n", "locale/en.toml"),
        Err(SynthesisError::Locale { path, .. }) if path == "locale/en.toml"
    ));
    assert!(matches!(
        parse_locale_file("key = 7\n", "locale/en.toml"),
        Err(SynthesisError::Locale { .. })
    ));
}
