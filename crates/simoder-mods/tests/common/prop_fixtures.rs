//! Shared typed PROP patch fixtures for mods integration tests.

use simoder_core::Tgi;
use simoder_formats::sc_properties::Transform;
use simoder_formats::{Key, PropType, PropValue, Text, Value};
use simoder_mods::{
    PatchOperation, PropertyPatch, PropertyValueType, RegisteredPatch, ResourcePatchDefinition,
};

#[allow(unused_imports)] // Re-exported to every test crate that includes `common`.
pub use super::{sanitizer_tgi, target_tgi};

pub fn sample_scalar(prop_type: PropType) -> Value {
    match prop_type {
        PropType::Bool => Value::Bool(true),
        PropType::Int32 => Value::Int32(-42),
        PropType::UInt32 => Value::UInt32(42),
        PropType::Float => Value::Float(1.25),
        PropType::String8 => Value::String8("hello".into()),
        PropType::String16 => Value::String16("wide".into()),
        PropType::Key => Value::Key(Key {
            instance: 1,
            type_id: 2,
            group: 3,
        }),
        PropType::Text => Value::Text(Text {
            table_id: 4,
            instance_id: 5,
        }),
        PropType::Vector2 => Value::Vector2([1.0, 2.0]),
        PropType::Vector3 => Value::Vector3([1.0, 2.0, 3.0]),
        PropType::ColorRgb => Value::ColorRgb {
            r: 0.25,
            g: 0.5,
            b: 0.75,
        },
        PropType::Vector4 => Value::Vector4([1.0, 2.0, 3.0, 4.0]),
        PropType::ColorRgba => Value::ColorRgba {
            r: 0.25,
            g: 0.5,
            b: 0.75,
            a: 1.0,
        },
        PropType::Transform => Value::Transform(Transform {
            flags: 0x0C,
            unknown: None,
            matrix: vec![1.0, 2.0, 3.0],
        }),
        PropType::BoundingBox => Value::BoundingBox {
            min: [1.0, 2.0, 3.0],
            max: [4.0, 5.0, 6.0],
        },
    }
}

pub fn altered_scalar(prop_type: PropType) -> Value {
    match sample_scalar(prop_type) {
        Value::Bool(flag) => Value::Bool(!flag),
        Value::Int32(value) => Value::Int32(value + 100),
        Value::UInt32(value) => Value::UInt32(value + 100),
        Value::Float(value) => Value::Float(value + 10.0),
        Value::String8(text) => Value::String8(format!("{text}-updated")),
        Value::String16(text) => Value::String16(format!("{text}-updated")),
        Value::Key(key) => Value::Key(Key {
            instance: key.instance + 1,
            type_id: key.type_id + 1,
            group: key.group + 1,
        }),
        Value::Text(text) => Value::Text(Text {
            table_id: text.table_id + 1,
            instance_id: text.instance_id + 1,
        }),
        Value::Vector2(values) => Value::Vector2([values[0] + 1.0, values[1] + 1.0]),
        Value::Vector3(values) => {
            Value::Vector3([values[0] + 1.0, values[1] + 1.0, values[2] + 1.0])
        }
        Value::ColorRgb { r, g, b } => Value::ColorRgb {
            r: r + 0.1,
            g: g + 0.1,
            b: b + 0.1,
        },
        Value::Vector4(values) => Value::Vector4([
            values[0] + 1.0,
            values[1] + 1.0,
            values[2] + 1.0,
            values[3] + 1.0,
        ]),
        Value::ColorRgba { r, g, b, a } => Value::ColorRgba {
            r: r + 0.1,
            g: g + 0.1,
            b: b + 0.1,
            a,
        },
        Value::BoundingBox { min, max } => Value::BoundingBox {
            min: [min[0] + 1.0, min[1], min[2]],
            max: [max[0] + 1.0, max[1], max[2]],
        },
        Value::Transform(transform) => Value::Transform(Transform {
            flags: transform.flags,
            unknown: transform.unknown,
            matrix: transform
                .matrix
                .iter()
                .map(|component| component + 1.0)
                .collect(),
        }),
    }
}

pub fn all_prop_types() -> [PropType; 15] {
    [
        PropType::Bool,
        PropType::Int32,
        PropType::UInt32,
        PropType::Float,
        PropType::String8,
        PropType::String16,
        PropType::Key,
        PropType::Text,
        PropType::Vector2,
        PropType::Vector3,
        PropType::ColorRgb,
        PropType::Vector4,
        PropType::ColorRgba,
        PropType::Transform,
        PropType::BoundingBox,
    ]
}

pub fn property_patch(property_id: u32, prop_type: PropType, value: PropValue) -> PropertyPatch {
    PropertyPatch {
        property_id,
        value_type: PropertyValueType::from_prop_type(prop_type),
        operation: PatchOperation::Set,
        value,
        symbol_origin: None,
    }
}

pub fn registered(
    target: Tgi,
    owner: &str,
    sequence: u64,
    properties: Vec<PropertyPatch>,
) -> RegisteredPatch {
    RegisteredPatch {
        owner: owner.into(),
        patch: ResourcePatchDefinition {
            target,
            symbol: None,
            properties,
        },
        sequence,
    }
}

pub fn resource_patch(target: Tgi, property_id: u32, value: f32) -> ResourcePatchDefinition {
    ResourcePatchDefinition {
        target,
        symbol: None,
        properties: vec![PropertyPatch {
            property_id,
            value_type: PropertyValueType::Float,
            operation: PatchOperation::Set,
            value: PropValue::Scalar(Value::Float(value)),
            symbol_origin: None,
        }],
    }
}
