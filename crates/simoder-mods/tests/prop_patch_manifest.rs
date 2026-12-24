//! Schema 2 typed PROP manifest and `props.read`/`props.write` capability tests.

mod common;

use std::fs;
use std::str::FromStr;
use std::sync::Arc;

use simoder_formats::{PropType, PropValue, Value};
use simoder_mods::{
    ModError, ModManager, PatchRegistry, PropertyValueType, RuntimeCapability, load_mod_definition,
};

use common::prop_fixtures::all_prop_types;

#[test]
fn schema2_manifest_parses_all_fifteen_types_arrays_and_symbol_types() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("prop-types");
    fs::create_dir_all(&dir).unwrap();
    let manifest = r#"schemaVersion = 2
format = "simoder.authoring"

[metadata]
id = "author.prop-types"
name = "Prop Types"
version = "1.0.0"

[[symbols.properties]]
name = "tint"
id = "0x00000030"
type = "colorRgb"
source = "Test"

[[patches]]
target = "00B1B104:61EFC000:719436BD"

[[patches.properties]]
id = "0x00000001"
type = "bool"
operation = "set"
value = true

[[patches.properties]]
id = "0x00000002"
type = "int32"
operation = "set"
value = -7

[[patches.properties]]
id = "0x00000003"
type = "uint32"
operation = "set"
value = 4294967295

[[patches.properties]]
id = "0x00000004"
type = "float"
operation = "set"
value = 1.5

[[patches.properties]]
id = "0x00000005"
type = "string8"
operation = "set"
value = "hello"

[[patches.properties]]
id = "0x00000006"
type = "string16"
operation = "set"
value = "wide"

[[patches.properties]]
id = "0x00000007"
type = "key"
operation = "set"
value = { instance = 0x1, typeId = 0x2, group = 0x3 }

[[patches.properties]]
id = "0x00000008"
type = "text"
operation = "set"
value = { tableId = 0x4, instanceId = 0x5 }

[[patches.properties]]
id = "0x00000009"
type = "vector2"
operation = "set"
value = { x = 1.0, y = 2.0 }

[[patches.properties]]
id = "0x0000000a"
type = "vector3"
operation = "set"
value = [1.0, 2.0, 3.0]

[[patches.properties]]
id = "0x0000000b"
type = "colorRgb"
operation = "set"
value = { r = 0.25, g = 0.5, b = 0.75 }

[[patches.properties]]
id = "0x0000000c"
type = "vector4"
operation = "set"
value = { x = 1.0, y = 2.0, z = 3.0, w = 4.0 }

[[patches.properties]]
id = "0x0000000d"
type = "colorRgba"
operation = "set"
value = { r = 0.25, g = 0.5, b = 0.75, a = 1.0 }

[[patches.properties]]
id = "0x0000000e"
type = "transform"
operation = "set"
value = { flags = 12, matrix = [1.0, 2.0, 3.0] }

[[patches.properties]]
id = "0x0000000f"
type = "bbox"
operation = "set"
value = { min = [1.0, 2.0, 3.0], max = [4.0, 5.0, 6.0] }

[[patches.properties]]
id = "0x00000010"
type = "float"
array = true
operation = "set"
value = [1.0, 2.0, 3.0]

[[patches.properties]]
name = "tint"
type = "colorRgb"
operation = "set"
value = { r = 1.0, g = 0.0, b = 0.0 }
"#;
    fs::write(dir.join("mod.toml"), manifest).unwrap();
    let definition = load_mod_definition(&dir).unwrap();
    let patch = &definition.patches()[0];
    assert_eq!(patch.properties.len(), 17);
    assert!(
        patch.properties[0]
            .value
            .same_bits(&PropValue::Scalar(Value::Bool(true)))
    );
    assert!(
        patch.properties[1]
            .value
            .same_bits(&PropValue::Scalar(Value::Int32(-7)))
    );
    assert!(
        patch.properties[2]
            .value
            .same_bits(&PropValue::Scalar(Value::UInt32(u32::MAX)))
    );
    assert!(
        patch.properties[3]
            .value
            .same_bits(&PropValue::Scalar(Value::Float(1.5)))
    );
    assert_eq!(
        patch.properties[15].value,
        PropValue::Array {
            prop_type: PropType::Float,
            items: vec![Value::Float(1.0), Value::Float(2.0), Value::Float(3.0)],
        }
    );
    assert_eq!(
        patch.properties[16]
            .symbol_origin
            .as_ref()
            .map(|s| s.name.as_str()),
        Some("tint")
    );
    for (prop_type, index) in all_prop_types().into_iter().zip(0..15) {
        assert_eq!(patch.properties[index].value_type.to_prop_type(), prop_type);
        assert_eq!(
            PropertyValueType::from_prop_type(prop_type),
            patch.properties[index].value_type
        );
        patch.properties[index].validate().unwrap();
    }
    assert_eq!(
        PropertyValueType::from_str("colorrgb").unwrap(),
        PropertyValueType::ColorRgb
    );
    assert_eq!(
        PropertyValueType::from_str("colorRgba").unwrap(),
        PropertyValueType::ColorRgba
    );
    assert_eq!(
        PropertyValueType::from_str("bbox").unwrap(),
        PropertyValueType::BoundingBox
    );
    assert_eq!(
        PropertyValueType::from_str("float32").unwrap(),
        PropertyValueType::Float
    );

    // Declared symbol type mismatch is rejected.
    let bad_manifest = manifest.replace(
        "[[patches.properties]]\nname = \"tint\"\ntype = \"colorRgb\"\noperation = \"set\"\nvalue = { r = 1.0, g = 0.0, b = 0.0 }",
        "[[patches.properties]]\nname = \"tint\"\ntype = \"float\"\noperation = \"set\"\nvalue = 1.0",
    );
    fs::write(dir.join("mod.toml"), bad_manifest).unwrap();
    assert!(matches!(
        load_mod_definition(&dir),
        Err(ModError::PatchValidation(_))
    ));
}

#[test]
fn props_read_and_props_write_capabilities_parse_deserialize_and_report_through_manager() {
    assert_eq!(RuntimeCapability::PropsRead.as_str(), "props.read");
    assert_eq!(RuntimeCapability::PropsWrite.as_str(), "props.write");
    assert_eq!(
        RuntimeCapability::from_str("props.read").unwrap(),
        RuntimeCapability::PropsRead
    );
    assert_eq!(
        RuntimeCapability::from_str("props.write").unwrap(),
        RuntimeCapability::PropsWrite
    );
    let temp = tempfile::tempdir().unwrap();
    let mods_dir = temp.path().join("mods");
    let dir = mods_dir.join("PropMod");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("mod.toml"),
        r#"schemaVersion = 2
format = "simoder.authoring"
requiredCapabilities = ["props.read", "props.write"]

[metadata]
id = "author.prop-mod"
name = "Prop Mod"
version = "0.1.0"
"#,
    )
    .unwrap();
    let definition = load_mod_definition(&dir).unwrap();
    assert!(definition.has_capability(RuntimeCapability::PropsRead));
    assert!(definition.has_capability(RuntimeCapability::PropsWrite));
    assert!(!definition.has_capability(RuntimeCapability::RendererShader));
    let manager = ModManager::new(
        &mods_dir,
        temp.path().join("state.toon"),
        Arc::new(PatchRegistry::new()),
    );
    manager.initialize().unwrap();
    assert!(manager.mod_has_capability("author.prop-mod", RuntimeCapability::PropsRead));
    assert!(manager.mod_has_capability("author.prop-mod", RuntimeCapability::PropsWrite));
    assert!(!manager.mod_has_capability("author.prop-mod", RuntimeCapability::ResourceRegister));

    // Unknown capability still fails closed.
    fs::write(
        dir.join("mod.toml"),
        r#"schemaVersion = 2
format = "simoder.authoring"
requiredCapabilities = ["props.magic"]

[metadata]
id = "author.prop-mod"
name = "Prop Mod"
version = "0.1.0"
"#,
    )
    .unwrap();
    assert!(matches!(
        load_mod_definition(&dir),
        Err(ModError::ManifestValidation(_))
    ));
}
