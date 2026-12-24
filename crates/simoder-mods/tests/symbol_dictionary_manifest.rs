//! Declarative canonical-symbol patch resolution and D3 fail-closed manifest alias checks.

use std::fs;

use simoder_core::Tgi;
use simoder_formats::symbol_dictionary::{
    lookup_property_symbol, lookup_resource_symbol, lookup_type_symbol,
};
use simoder_formats::{PropValue, Value};
use simoder_mods::{ModError, load_mod_definition};

/// Canonical PROP resource TGI for `symbol` from the single-owner dictionary.
fn resource_tgi(symbol: &str) -> Tgi {
    lookup_resource_symbol(symbol)
        .unwrap_or_else(|_| panic!("dictionary resource '{symbol}' exists"))
        .tgi
}

/// Canonical property hash for `symbol` from the single-owner dictionary.
fn property_id(symbol: &str) -> u32 {
    lookup_property_symbol(symbol)
        .unwrap_or_else(|_| panic!("dictionary property '{symbol}' exists"))
        .property_id
}

fn write_manifest(dir: &std::path::Path, body: &str) {
    fs::create_dir_all(dir).unwrap();
    fs::write(
        dir.join("mod.toml"),
        format!(
            r#"schemaVersion = 2
format = "simoder.authoring"

[metadata]
id = "test.symbols.declarative"
name = "Declarative symbols"
version = "1.0.0"

{body}
"#
        ),
    )
    .unwrap();
}

#[test]
fn declarative_patches_reference_canonical_symbols_without_manifest_aliases() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("canonical-patch");
    write_manifest(
        &dir,
        r#"[[patches]]
target = "building.sanitizer"

[[patches.properties]]
name = "prop.upkeep_cost"
type = "float"
operation = "set"
value = 345.0

[[patches]]
[patches.target]
name = "building.water_tower"

[[patches.properties]]
name = "prop.water.production"
type = "float"
operation = "set"
value = 2.2
"#,
    );
    let definition = load_mod_definition(&dir).unwrap();
    let patches = definition.patches();
    assert_eq!(patches.len(), 2);
    assert_eq!(patches[0].target, resource_tgi("building.sanitizer"));
    assert_eq!(
        patches[0].properties[0].property_id,
        property_id("prop.upkeep_cost")
    );
    assert_eq!(
        patches[0].properties[0].value,
        PropValue::Scalar(Value::Float(345.0))
    );
    assert_eq!(
        patches[0].properties[0]
            .symbol_origin
            .as_ref()
            .map(|origin| origin.name.as_str()),
        Some("prop.upkeep_cost")
    );
    assert_eq!(patches[1].target, resource_tgi("building.water_tower"));
    assert_eq!(
        patches[1].properties[0].property_id,
        property_id("prop.water.production")
    );
    assert_eq!(
        patches[1].properties[0]
            .symbol_origin
            .as_ref()
            .map(|origin| origin.name.as_str()),
        Some("prop.water.production")
    );
}

#[test]
fn declarative_canonical_symbol_type_and_identity_mismatches_fail() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("type-mismatch");
    write_manifest(
        &dir,
        r#"[[patches]]
target = "building.sanitizer"

[[patches.properties]]
name = "prop.upkeep_cost"
type = "int32"
operation = "set"
value = 345
"#,
    );
    assert!(matches!(
        load_mod_definition(&dir),
        Err(ModError::PatchValidation(_))
    ));

    let dir = temp.path().join("id-mismatch");
    // The target name is the sanitizer while the explicit TGI fields are the water tower's:
    // a canonical name/identity mismatch must fail closed.
    let prop_type = lookup_type_symbol("type.prop").unwrap().type_id;
    let water_tower = resource_tgi("building.water_tower");
    let mismatch = format!(
        r#"[[patches]]
[patches.target]
name = "building.sanitizer"
type = "0x{prop_type:08X}"
group = "0x{:08X}"
instance = "0x{:08X}"

[[patches.properties]]
name = "prop.upkeep_cost"
type = "float"
operation = "set"
value = 345.0
"#,
        water_tower.group, water_tower.instance
    );
    write_manifest(&dir, &mismatch);
    assert!(matches!(
        load_mod_definition(&dir),
        Err(ModError::PatchValidation(_))
    ));
}

#[test]
fn manifest_symbol_aliases_cannot_shadow_canonical_names() {
    let temp = tempfile::tempdir().unwrap();
    let prop_type = lookup_type_symbol("type.prop").unwrap().type_id;
    let water_tower = resource_tgi("building.water_tower");
    let upkeep = property_id("prop.upkeep_cost");
    let cases = [
        (
            "resource-canonical",
            format!(
                r#"[[symbols.resources]]
name = "building.water_tower"
source = "shadow"
type = "0x{prop_type:08X}"
group = "0x{:08X}"
instance = "0x{:08X}"

[scripts]
language = "js"
entry = "scripts/main.js"
"#,
                water_tower.group, water_tower.instance
            ),
        ),
        (
            "property-prefix",
            format!(
                r#"[[symbols.properties]]
name = "prop.custom_cost"
id = "0x{upkeep:08X}"
source = "shadow"
type = "float"

[scripts]
language = "js"
entry = "scripts/main.js"
"#
            ),
        ),
        (
            "type-prefix",
            format!(
                r#"[[symbols.properties]]
name = "type.custom"
id = "0x{upkeep:08X}"
source = "shadow"
type = "float"

[scripts]
language = "js"
entry = "scripts/main.js"
"#
            ),
        ),
    ];
    for (case, body) in cases {
        let dir = temp.path().join(case);
        write_manifest(&dir, &body);
        fs::create_dir_all(dir.join("scripts")).unwrap();
        fs::write(dir.join("scripts/main.js"), "module.exports = {};").unwrap();
        let error = load_mod_definition(&dir).unwrap_err();
        assert!(
            matches!(error, ModError::ManifestValidation(_)),
            "{case}: {error:?}"
        );
        let text = error.to_string();
        assert!(
            text.contains("canonical symbol dictionary v2"),
            "{case}: {text}"
        );
        assert!(text.contains("reserved"), "{case}: {text}");
    }
}
