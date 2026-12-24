//! Integration tests for Tier A runtime PROP scalar decoding, patching, and validation.

use simoder_core::{
    RuntimeFloatPatchStatus, RuntimePropertyRecord, RuntimeTableStatus, RuntimeTierAValue,
    SCALAR_FLOAT_METADATA, is_inline_tier_a, patch_runtime_float, patch_runtime_tier_a,
    read_runtime_tier_a, runtime_metadata_for_scalar, validate_runtime_property_table,
};

#[test]
fn runtime_tier_a_round_trips_all_ten_inline_scalar_types() {
    assert_eq!(
        std::mem::size_of::<RuntimePropertyRecord>(),
        simoder_core::RUNTIME_PROPERTY_RECORD_BYTES
    );
    let samples = [
        (0x1000_u32, RuntimeTierAValue::Bool(true)),
        (0x1001, RuntimeTierAValue::Int32(-12_345)),
        (0x1002, RuntimeTierAValue::UInt32(0xDEAD_BEEF)),
        (0x1003, RuntimeTierAValue::Float(345.25)),
        (
            0x1004,
            RuntimeTierAValue::Key {
                instance: 0x1111_1111,
                type_id: 0x2222_2222,
                group: 0x3333_3333,
            },
        ),
        (0x1005, RuntimeTierAValue::Vector2([1.5, -2.25])),
        (0x1006, RuntimeTierAValue::Vector3([3.0, 4.0, 5.5])),
        (
            0x1007,
            RuntimeTierAValue::ColorRgb {
                r: 0.25,
                g: 0.5,
                b: 0.75,
            },
        ),
        (0x1008, RuntimeTierAValue::Vector4([1.0, 2.0, 3.0, 4.0])),
        (
            0x1009,
            RuntimeTierAValue::ColorRgba {
                r: 1.0,
                g: 0.0,
                b: 0.5,
                a: 0.25,
            },
        ),
    ];
    let mut table: Vec<RuntimePropertyRecord> = samples
        .iter()
        .map(|(id, value)| RuntimePropertyRecord {
            id: *id,
            value_bits: 0,
            auxiliary: [0xA5A5_A5A5; 3],
            metadata: value.metadata(),
        })
        .collect();
    for (id, value) in &samples {
        assert_eq!(
            value.metadata(),
            runtime_metadata_for_scalar(value.type_id())
        );
        assert!(is_inline_tier_a(value.metadata()));
        assert_eq!(
            validate_runtime_property_table(&table, table.len()),
            RuntimeTableStatus::Valid
        );
        patch_runtime_tier_a(&mut table, *id, *value).unwrap();
        assert_eq!(read_runtime_tier_a(&table, *id).unwrap(), *value);
    }
    // Trailing payload words not used by smaller Tier A types are preserved.
    assert_eq!(
        read_runtime_tier_a(&table, 0x1000).unwrap(),
        RuntimeTierAValue::Bool(true)
    );
    assert_eq!(table[0].auxiliary, [0xA5A5_A5A5; 3]);
    assert_eq!(table[4].auxiliary[2], 0xA5A5_A5A5);
    assert_eq!(table[5].auxiliary[2], 0xA5A5_A5A5);
    assert_eq!(table[6].auxiliary[2], 0xA5A5_A5A5);

    // Signed zero and exact float bits survive the runtime payload round trip.
    patch_runtime_tier_a(&mut table, 0x1003, RuntimeTierAValue::Float(-0.0)).unwrap();
    match read_runtime_tier_a(&table, 0x1003).unwrap() {
        RuntimeTierAValue::Float(value) => assert_eq!(value.to_bits(), (-0.0_f32).to_bits()),
        other => panic!("unexpected value {other:?}"),
    }
}

#[test]
fn runtime_tier_a_rejects_flagged_tier_b_non_finite_and_unsorted_tables() {
    for type_id in [1_u16, 9, 10, 13, 32, 48, 49, 50, 51, 52] {
        assert!(is_inline_tier_a(runtime_metadata_for_scalar(type_id)));
    }
    for type_id in [18_u16, 19, 34, 56, 57] {
        let metadata = runtime_metadata_for_scalar(type_id);
        assert!(!is_inline_tier_a(metadata));
        let mut table = [RuntimePropertyRecord {
            id: 1,
            value_bits: 0,
            auxiliary: [0; 3],
            metadata,
        }];
        assert_eq!(
            read_runtime_tier_a(&table, 1),
            Err(RuntimeTableStatus::NotInlineTierA)
        );
        assert_eq!(
            patch_runtime_tier_a(&mut table, 1, RuntimeTierAValue::Float(1.0)),
            Err(RuntimeTableStatus::NotInlineTierA)
        );
    }
    for flag in [0x0001_u32, 0x0002, 0x0004, 0x0008, 0x0010, 0x0020, 0x0040] {
        assert!(!is_inline_tier_a(SCALAR_FLOAT_METADATA | flag));
    }
    let mut table = [
        RuntimePropertyRecord {
            id: 1,
            value_bits: 1.0_f32.to_bits(),
            auxiliary: [0; 3],
            metadata: SCALAR_FLOAT_METADATA,
        },
        RuntimePropertyRecord {
            id: 2,
            value_bits: 0,
            auxiliary: [0; 3],
            metadata: RuntimeTierAValue::Vector3([1.0, 2.0, 3.0]).metadata(),
        },
        RuntimePropertyRecord {
            id: 3,
            value_bits: 0,
            auxiliary: [0; 3],
            metadata: RuntimeTierAValue::Int32(0).metadata(),
        },
    ];
    assert_eq!(
        patch_runtime_tier_a(&mut table, 1, RuntimeTierAValue::Float(f32::NAN)),
        Err(RuntimeTableStatus::NonFiniteValue)
    );
    assert_eq!(
        patch_runtime_tier_a(&mut table, 1, RuntimeTierAValue::Float(f32::INFINITY)),
        Err(RuntimeTableStatus::NonFiniteValue)
    );
    assert_eq!(
        patch_runtime_tier_a(
            &mut table,
            2,
            RuntimeTierAValue::Vector3([1.0, f32::NAN, 3.0])
        ),
        Err(RuntimeTableStatus::NonFiniteValue)
    );
    assert_eq!(
        patch_runtime_tier_a(&mut table, 3, RuntimeTierAValue::Int32(7)),
        Ok(())
    );
    assert_eq!(
        patch_runtime_tier_a(&mut table, 3, RuntimeTierAValue::UInt32(7)),
        Err(RuntimeTableStatus::TypeMismatch)
    );
    // Earlier rejected patches did not mutate their records.
    assert_eq!(table[0].value_bits, 1.0_f32.to_bits());
    assert_eq!(table[1].value_bits, 0);

    assert_eq!(
        patch_runtime_tier_a(&mut table, 99, RuntimeTierAValue::Int32(1)),
        Err(RuntimeTableStatus::PropertyMissing)
    );
    assert_eq!(
        read_runtime_tier_a(&table, 99),
        Err(RuntimeTableStatus::PropertyMissing)
    );
    let unsorted = [table[1], table[0], table[2]];
    assert_eq!(
        read_runtime_tier_a(&unsorted, 1),
        Err(RuntimeTableStatus::NotStrictlySorted)
    );
    let mut unsorted_mut = unsorted;
    assert_eq!(
        patch_runtime_tier_a(&mut unsorted_mut, 1, RuntimeTierAValue::Float(2.0)),
        Err(RuntimeTableStatus::NotStrictlySorted)
    );
    let duplicate = [table[0], table[0]];
    assert_eq!(
        validate_runtime_property_table(&duplicate, duplicate.len()),
        RuntimeTableStatus::NotStrictlySorted
    );
    let mut nan_replace = table;
    assert_eq!(
        patch_runtime_float(&mut nan_replace, 3, 1, 1.0, f32::NAN),
        RuntimeFloatPatchStatus::NonFiniteValue
    );
}
