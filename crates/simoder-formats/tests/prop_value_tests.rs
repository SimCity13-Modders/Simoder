//! Typed PROP value validation, JSON DTO round-trip, exact-bit comparison, and
//! `PropertyFile` canonical encoding/stride round-trip tests.

use serde_json::json;
use simoder_formats::sc_properties::{PropertyEncoding, Transform};
use simoder_formats::{
    Key, MAX_PROP_ARRAY_ITEMS, MAX_PROP_STRING_BYTES, PropScope, PropType, PropValue, PropValueDto,
    PropValueLimits, PropertyFile, Text, Value, parse_prop_kind, prop_type_kind_name,
};

fn all_scalar_samples() -> Vec<(PropType, Value)> {
    vec![
        (PropType::Bool, Value::Bool(true)),
        (PropType::Int32, Value::Int32(-42)),
        (PropType::UInt32, Value::UInt32(42)),
        (PropType::Float, Value::Float(1.25)),
        (PropType::String8, Value::String8("hello".into())),
        (PropType::String16, Value::String16("wide".into())),
        (
            PropType::Key,
            Value::Key(Key {
                instance: 1,
                type_id: 2,
                group: 3,
            }),
        ),
        (
            PropType::Text,
            Value::Text(Text {
                table_id: 4,
                instance_id: 5,
            }),
        ),
        (PropType::Vector2, Value::Vector2([1.0, 2.0])),
        (PropType::Vector3, Value::Vector3([1.0, 2.0, 3.0])),
        (
            PropType::ColorRgb,
            Value::ColorRgb {
                r: 0.25,
                g: 0.5,
                b: 0.75,
            },
        ),
        (PropType::Vector4, Value::Vector4([1.0, 2.0, 3.0, 4.0])),
        (
            PropType::ColorRgba,
            Value::ColorRgba {
                r: 0.25,
                g: 0.5,
                b: 0.75,
                a: 1.0,
            },
        ),
        (
            PropType::Transform,
            Value::Transform(Transform {
                flags: 0x0C,
                unknown: None,
                matrix: vec![1.0, 2.0, 3.0],
            }),
        ),
        (
            PropType::BoundingBox,
            Value::BoundingBox {
                min: [1.0, 2.0, 3.0],
                max: [4.0, 5.0, 6.0],
            },
        ),
    ]
}

#[test]
fn all_fifteen_scalar_types_and_arrays_validate_roundtrip_json_and_property_files() {
    let samples = all_scalar_samples();
    assert_eq!(samples.len(), 15);
    for (index, (prop_type, raw)) in samples.iter().enumerate() {
        assert_eq!(
            prop_type_kind_name(*prop_type),
            PropValue::Scalar(raw.clone()).kind_name()
        );
        let value = PropValue::Scalar(raw.clone());
        value.validate().unwrap();
        assert_eq!(value.prop_type(), *prop_type);
        assert!(!value.is_array());

        // Canonical tagged DTO serializes without `array` for scalars and round-trips.
        let serialized = serde_json::to_value(&value).unwrap();
        assert_eq!(serialized["kind"], prop_type_kind_name(*prop_type));
        assert!(
            serialized.get("array").is_none(),
            "scalar DTO must omit array"
        );
        let decoded: PropValue = serde_json::from_value(serialized).unwrap();
        assert!(
            value.same_bits(&decoded),
            "scalar JSON round-trip failed for {prop_type:?}"
        );
        assert_eq!(decoded, value);

        // PropertyFile canonical encode -> parse -> declared-stride validation for scalars.
        let hash = 0x1000_0000_u32 + index as u32;
        let prop = value.to_sc_property(hash, None).unwrap();
        let file = PropertyFile {
            values: vec![prop],
            claimed_count: 1,
        };
        file.validate_declared_strides().unwrap();
        let encoded = file.encode_canonical().unwrap();
        let parsed = PropertyFile::parse(&encoded).unwrap();
        parsed.validate_declared_strides().unwrap();
        let parsed_prop = parsed.get(hash).unwrap();
        let parsed_value = PropValue::from_sc_property(parsed_prop).unwrap();
        assert!(
            value.same_bits(&parsed_value),
            "scalar file round-trip failed for {prop_type:?}"
        );

        // Arrays: non-empty homogeneous array value, canonical DTO with array=true, and
        // PropertyFile canonical encode + declared stride validation round-trip.
        let array = PropValue::Array {
            prop_type: *prop_type,
            items: vec![raw.clone(), raw.clone()],
        };
        array.validate().unwrap();
        assert!(array.is_array());
        assert_eq!(array.prop_type(), *prop_type);
        let array_json = serde_json::to_value(&array).unwrap();
        assert_eq!(array_json["array"], true);
        assert_eq!(array_json["kind"], prop_type_kind_name(*prop_type));
        let array_decoded: PropValue = serde_json::from_value(array_json).unwrap();
        assert!(array.same_bits(&array_decoded));

        let array_hash = 0x2000_0000_u32 + index as u32;
        let array_prop = array.to_sc_property(array_hash, None).unwrap();
        let array_file = PropertyFile {
            values: vec![array_prop],
            claimed_count: 1,
        };
        array_file.validate_declared_strides().unwrap();
        let array_encoded = array_file.encode_canonical().unwrap();
        let array_parsed = PropertyFile::parse(&array_encoded).unwrap();
        array_parsed.validate_declared_strides().unwrap();
        let parsed_array = array_parsed.get(array_hash).unwrap();
        assert!(
            parsed_array.encoding.flags & 0x8000 != 0
                && parsed_array.encoding.flags & 0x30 != 0
                && parsed_array.encoding.flags & 0x40 == 0,
            "expected array flags for {prop_type:?}, got {:#06x}",
            parsed_array.encoding.flags
        );
        let parsed_array_value = PropValue::from_sc_property(parsed_array).unwrap();
        assert_eq!(parsed_array_value, array);
    }
}

#[test]
fn shape_change_resets_flags_so_encode_canonical_synthesizes_valid_flags() {
    // Scalar float flags patched to an array shape.
    let scalar = PropValue::Scalar(Value::Float(1.0))
        .to_sc_property(1, None)
        .unwrap();
    let scalar_file = PropertyFile {
        values: vec![scalar.clone()],
        claimed_count: 1,
    };
    let encoded_scalar = scalar_file.encode_canonical().unwrap();
    let parsed_scalar = PropertyFile::parse(&encoded_scalar).unwrap();
    assert_eq!(parsed_scalar.get(1).unwrap().encoding.flags, 0x8000);
    let array_value = PropValue::Array {
        prop_type: PropType::Float,
        items: vec![Value::Float(1.0), Value::Float(2.0)],
    };
    let changed = array_value
        .to_sc_property(1, Some(parsed_scalar.get(1).unwrap().encoding))
        .unwrap();
    assert_eq!(changed.encoding.flags, 0);
    assert_eq!(changed.encoding.array_item_size, Some(4));
    let changed_file = PropertyFile {
        values: vec![changed],
        claimed_count: 1,
    };
    changed_file.validate_declared_strides().unwrap();
    let parsed_changed = PropertyFile::parse(&changed_file.encode_canonical().unwrap()).unwrap();
    assert_eq!(parsed_changed.get(1).unwrap().encoding.flags, 0x809c);

    // Text and BoundingBox arrays synthesize the 0x801c class; incompatible existing flags reset.
    for prop_type in [PropType::Text, PropType::BoundingBox] {
        let items = vec![
            all_scalar_samples()
                .into_iter()
                .find(|(kind, _)| *kind == prop_type)
                .unwrap()
                .1,
        ];
        let value = PropValue::Array { prop_type, items };
        let prop = value
            .to_sc_property(
                2,
                Some(PropertyEncoding {
                    flags: 0x8000,
                    array_item_size: Some(1234),
                }),
            )
            .unwrap();
        assert_eq!(prop.encoding.flags, 0);
        let file = PropertyFile {
            values: vec![prop],
            claimed_count: 1,
        };
        file.validate_declared_strides().unwrap();
        let parsed = PropertyFile::parse(&file.encode_canonical().unwrap()).unwrap();
        parsed.validate_declared_strides().unwrap();
        assert_eq!(parsed.get(2).unwrap().encoding.flags, 0x801c);
    }
}

#[test]
fn same_bits_preserves_signed_zero_and_rejects_non_finite_and_invalid_bounds() {
    let neg_zero = PropValue::Scalar(Value::Float(-0.0));
    let pos_zero = PropValue::Scalar(Value::Float(0.0));
    assert!(!neg_zero.same_bits(&pos_zero));
    assert!(neg_zero.same_bits(&neg_zero));
    assert!(pos_zero.same_bits(&pos_zero));

    let neg_vector = PropValue::Scalar(Value::Vector3([0.0, -0.0, 1.0]));
    let pos_vector = PropValue::Scalar(Value::Vector3([0.0, 0.0, 1.0]));
    assert!(!neg_vector.same_bits(&pos_vector));

    assert!(
        PropValue::Scalar(Value::Float(f32::NAN))
            .validate()
            .is_err()
    );
    assert!(
        PropValue::Scalar(Value::Float(f32::INFINITY))
            .validate()
            .is_err()
    );
    assert!(
        PropValue::Scalar(Value::Vector2([1.0, f32::NAN]))
            .validate()
            .is_err()
    );
    assert!(
        PropValue::Scalar(Value::ColorRgb {
            r: 0.0,
            g: f32::INFINITY,
            b: 0.0
        })
        .validate()
        .is_err()
    );
    assert!(
        PropValue::Scalar(Value::BoundingBox {
            min: [0.0, 0.0, 0.0],
            max: [1.0, f32::NAN, 1.0]
        })
        .validate()
        .is_err()
    );
    assert!(
        PropValue::Scalar(Value::Transform(Transform {
            flags: 0x0D,
            unknown: Some(f32::NAN),
            matrix: vec![0.0; 4]
        }))
        .validate()
        .is_err()
    );
    assert!(
        PropValue::Scalar(Value::String8("x".repeat(MAX_PROP_STRING_BYTES + 1)))
            .validate()
            .is_err()
    );
    assert!(
        PropValue::Array {
            prop_type: PropType::Int32,
            items: vec![],
        }
        .validate()
        .is_err()
    );
    assert!(
        PropValue::Array {
            prop_type: PropType::Int32,
            items: (0..=MAX_PROP_ARRAY_ITEMS as i32)
                .map(Value::Int32)
                .collect(),
        }
        .validate()
        .is_err()
    );
    assert!(
        PropValue::Array {
            prop_type: PropType::Int32,
            items: vec![Value::Float(1.0)],
        }
        .validate()
        .is_err()
    );
    // Validated DTO shape and kind alias parsing.
    assert_eq!(parse_prop_kind("colorRgb").unwrap(), PropType::ColorRgb);
    assert_eq!(parse_prop_kind("colorrgba").unwrap(), PropType::ColorRgba);
    assert_eq!(parse_prop_kind("bbox").unwrap(), PropType::BoundingBox);
    assert_eq!(parse_prop_kind("float32").unwrap(), PropType::Float);
    let dto = PropValueDto {
        kind: "float".into(),
        value: json!(2.5),
        array: false,
    };
    assert_eq!(
        PropValue::from_dto(&dto).unwrap(),
        PropValue::Scalar(Value::Float(2.5))
    );
    let array_dto = PropValueDto {
        kind: "float".into(),
        value: json!([1.0, 2.0]),
        array: true,
    };
    assert_eq!(
        PropValue::from_dto(&array_dto).unwrap(),
        PropValue::Array {
            prop_type: PropType::Float,
            items: vec![Value::Float(1.0), Value::Float(2.0)],
        }
    );
    assert!(
        PropValue::from_dto(&PropValueDto {
            kind: "float".into(),
            value: json!([]),
            array: true,
        })
        .is_err()
    );
    assert!(PropScope::instance("").is_err());
    assert!(PropScope::instance("x".repeat(300)).is_err());
    assert_eq!(
        PropScope::instance("city:1:slot:2").unwrap().validate(),
        Ok(())
    );
}

#[test]
fn configurable_limits_raise_string_and_array_caps() {
    let raised = PropValueLimits::from_values(Some("1048576"), Some("5000"));
    let big_string = PropValue::Scalar(Value::String8("x".repeat(MAX_PROP_STRING_BYTES + 1)));
    assert!(big_string.validate().is_err());
    big_string.validate_with_limits(raised).unwrap();
    let big_array = PropValue::Array {
        prop_type: PropType::Int32,
        items: (0..=MAX_PROP_ARRAY_ITEMS as i32)
            .map(Value::Int32)
            .collect(),
    };
    assert!(big_array.validate().is_err());
    big_array.validate_with_limits(raised).unwrap();
    assert_eq!(
        PropValueLimits::from_values(Some("bad"), Some("0")),
        PropValueLimits {
            max_string_bytes: MAX_PROP_STRING_BYTES,
            max_array_items: 1,
        }
    );
}
