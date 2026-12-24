//! `PropertyFile` typed patch application, canonical encoding, and stride validation tests.

mod common;

use simoder_formats::{PropType, PropValue, PropertyFile, Text, Value};
use simoder_mods::{
    ModError, PatchOperation, PropertyPatch, PropertyValueType, apply_patches_to_property_file,
};

use common::prop_fixtures::*;

#[test]
fn typed_patches_roundtrip_through_property_file_encode_and_validate_strides() {
    let mut base_values = Vec::new();
    let mut patches = Vec::new();
    for (index, prop_type) in all_prop_types().into_iter().enumerate() {
        let hash = 0x1000 + index as u32;
        let base = PropValue::Scalar(sample_scalar(prop_type))
            .to_sc_property(hash, None)
            .unwrap();
        base_values.push(base);
        patches.push(property_patch(
            hash,
            prop_type,
            PropValue::Scalar(altered_scalar(prop_type)),
        ));

        let array_hash = 0x2000 + index as u32;
        let array_base = PropValue::Array {
            prop_type,
            items: vec![sample_scalar(prop_type), sample_scalar(prop_type)],
        }
        .to_sc_property(array_hash, None)
        .unwrap();
        base_values.push(array_base);
        patches.push(property_patch(
            array_hash,
            prop_type,
            PropValue::Array {
                prop_type,
                items: vec![altered_scalar(prop_type), sample_scalar(prop_type)],
            },
        ));
    }
    // Shape changes: scalar float/text base values patched to arrays.
    let float_shape_hash = 0x3000;
    base_values.push(
        PropValue::Scalar(Value::Float(1.0))
            .to_sc_property(float_shape_hash, None)
            .unwrap(),
    );
    let float_array = PropValue::Array {
        prop_type: PropType::Float,
        items: vec![Value::Float(1.0), Value::Float(2.0)],
    };
    patches.push(property_patch(
        float_shape_hash,
        PropType::Float,
        float_array.clone(),
    ));
    let text_shape_hash = 0x3001;
    base_values.push(
        PropValue::Scalar(Value::Text(Text {
            table_id: 1,
            instance_id: 2,
        }))
        .to_sc_property(text_shape_hash, None)
        .unwrap(),
    );
    let text_array = PropValue::Array {
        prop_type: PropType::Text,
        items: vec![Value::Text(Text {
            table_id: 1,
            instance_id: 2,
        })],
    };
    patches.push(property_patch(
        text_shape_hash,
        PropType::Text,
        text_array.clone(),
    ));
    // Insert a new property on Set when absent from base.
    let inserted_hash = 0x4000;
    let inserted_value = PropValue::Scalar(Value::Vector4([9.0, 8.0, 7.0, 6.0]));
    patches.push(property_patch(
        inserted_hash,
        PropType::Vector4,
        inserted_value.clone(),
    ));

    // Arithmetic operations over updated scalar numeric properties.
    let float_hash = 0x1000 + 3;
    patches.push(PropertyPatch {
        property_id: float_hash,
        value_type: PropertyValueType::Float,
        operation: PatchOperation::Add,
        value: PropValue::Scalar(Value::Float(1.25)),
        symbol_origin: None,
    });
    let int_hash = 0x1000 + 1;
    patches.push(PropertyPatch {
        property_id: int_hash,
        value_type: PropertyValueType::Int32,
        operation: PatchOperation::Subtract,
        value: PropValue::Scalar(Value::Int32(7)),
        symbol_origin: None,
    });
    let uint_hash = 0x1000 + 2;
    patches.push(PropertyPatch {
        property_id: uint_hash,
        value_type: PropertyValueType::UInt32,
        operation: PatchOperation::Multiply,
        value: PropValue::Scalar(Value::UInt32(2)),
        symbol_origin: None,
    });

    let target = sanitizer_tgi();
    let base = PropertyFile {
        values: base_values,
        claimed_count: 0,
    };
    let base_encoded = base.encode_canonical().unwrap();
    let base = PropertyFile::parse(&base_encoded).unwrap();
    let registered_patches = vec![registered(target, "mod-a", 0, patches)];
    let patched = apply_patches_to_property_file(&base, &registered_patches).unwrap();
    patched.validate_declared_strides().unwrap();
    let reparsed = PropertyFile::parse(&patched.encode_canonical().unwrap()).unwrap();
    reparsed.validate_declared_strides().unwrap();

    for (index, prop_type) in all_prop_types().into_iter().enumerate() {
        let scalar_hash = 0x1000 + index as u32;
        let expected_scalar = match prop_type {
            PropType::Float => Value::Float(1.25 + 10.0 + 1.25),
            PropType::Int32 => Value::Int32(-42 + 100 - 7),
            PropType::UInt32 => Value::UInt32((42 + 100) * 2),
            _ => altered_scalar(prop_type),
        };
        let actual = PropValue::from_sc_property(reparsed.get(scalar_hash).unwrap()).unwrap();
        assert!(
            actual.same_bits(&PropValue::Scalar(expected_scalar)),
            "scalar patch mismatch for {prop_type:?}: {actual:?}"
        );
        let array_hash = 0x2000 + index as u32;
        let expected_array = PropValue::Array {
            prop_type,
            items: vec![altered_scalar(prop_type), sample_scalar(prop_type)],
        };
        let actual_array = PropValue::from_sc_property(reparsed.get(array_hash).unwrap()).unwrap();
        assert!(
            actual_array.same_bits(&expected_array),
            "array patch mismatch for {prop_type:?}"
        );
    }
    assert_eq!(
        PropValue::from_sc_property(reparsed.get(float_shape_hash).unwrap()).unwrap(),
        float_array
    );
    assert_eq!(
        reparsed.get(float_shape_hash).unwrap().encoding.flags,
        0x809c
    );
    assert_eq!(
        PropValue::from_sc_property(reparsed.get(text_shape_hash).unwrap()).unwrap(),
        text_array
    );
    assert_eq!(
        reparsed.get(text_shape_hash).unwrap().encoding.flags,
        0x801c
    );
    assert_eq!(
        PropValue::from_sc_property(reparsed.get(inserted_hash).unwrap()).unwrap(),
        inserted_value
    );
    assert_eq!(reparsed.get(inserted_hash).unwrap().encoding.flags, 0x8000);
}

#[test]
fn property_file_patch_validation_rejects_mismatch_overflow_and_unsupported_arithmetic() {
    let target = sanitizer_tgi();
    let base = PropertyFile {
        values: vec![
            PropValue::Scalar(Value::Bool(true))
                .to_sc_property(1, None)
                .unwrap(),
            PropValue::Scalar(Value::Int32(i32::MAX))
                .to_sc_property(2, None)
                .unwrap(),
            PropValue::Scalar(Value::UInt32(0))
                .to_sc_property(3, None)
                .unwrap(),
            PropValue::Scalar(Value::String8("x".into()))
                .to_sc_property(4, None)
                .unwrap(),
            PropValue::Array {
                prop_type: PropType::Float,
                items: vec![Value::Float(1.0)],
            }
            .to_sc_property(5, None)
            .unwrap(),
        ],
        claimed_count: 5,
    };
    let base = PropertyFile::parse(&base.encode_canonical().unwrap()).unwrap();

    let type_mismatch = property_patch(1, PropType::Int32, PropValue::Scalar(Value::Int32(1)));
    assert!(matches!(
        apply_patches_to_property_file(
            &base,
            &[registered(target, "mod-a", 0, vec![type_mismatch])]
        ),
        Err(ModError::PatchValidation(_))
    ));

    let arithmetic = |hash: u32, value_type, operation, value| PropertyPatch {
        property_id: hash,
        value_type,
        operation,
        value,
        symbol_origin: None,
    };
    let invalid_patches = vec![
        arithmetic(
            2,
            PropertyValueType::Int32,
            PatchOperation::Add,
            PropValue::Scalar(Value::Int32(1)),
        ),
        arithmetic(
            3,
            PropertyValueType::UInt32,
            PatchOperation::Subtract,
            PropValue::Scalar(Value::UInt32(1)),
        ),
        arithmetic(
            4,
            PropertyValueType::String8,
            PatchOperation::Add,
            PropValue::Scalar(Value::String8("y".into())),
        ),
        arithmetic(
            5,
            PropertyValueType::Float,
            PatchOperation::Add,
            PropValue::Scalar(Value::Float(1.0)),
        ),
        arithmetic(
            99,
            PropertyValueType::Float,
            PatchOperation::Add,
            PropValue::Scalar(Value::Float(1.0)),
        ),
        arithmetic(
            5,
            PropertyValueType::Float,
            PatchOperation::Divide,
            PropValue::Scalar(Value::Float(0.0)),
        ),
        property_patch(
            5,
            PropType::Float,
            PropValue::Array {
                prop_type: PropType::Float,
                items: vec![],
            },
        ),
    ];
    for patch in invalid_patches {
        assert!(
            matches!(
                apply_patches_to_property_file(
                    &base,
                    &[registered(target, "mod-a", 0, vec![patch])]
                ),
                Err(ModError::PatchValidation(_))
            ),
            "expected validation failure"
        );
    }
}
