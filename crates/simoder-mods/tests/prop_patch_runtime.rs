//! Script/declarative registry layering, conflicts, and runtime Tier A patch sequence tests.

mod common;

use simoder_core::{RuntimePropertyRecord, RuntimeTierAValue, read_runtime_tier_a};
use simoder_formats::{Key, PropType, PropValue, Value};
use simoder_mods::{
    ModError, PatchOperation, PatchRegistry, PropertyPatch, PropertyValueType, apply_patch_sequence,
};

use common::prop_fixtures::*;

#[test]
fn script_override_layer_merges_preserves_declarative_and_allows_script_only_owners() {
    let target = sanitizer_tgi();
    let registry = PatchRegistry::new();
    let decl_a = resource_patch(target, 1, 10.0);
    let decl_b = resource_patch(target, 1, 20.0);

    registry
        .activate("mod-a", std::slice::from_ref(&decl_a))
        .unwrap();
    registry
        .activate("mod-b", std::slice::from_ref(&decl_b))
        .unwrap();
    let script_a1 = resource_patch(target, 1, 11.0);
    let script_a2 = resource_patch(target, 2, 12.0);

    assert_eq!(
        registry
            .replace_script_overrides("mod-a", &[script_a1.clone(), script_a2.clone()])
            .unwrap(),
        vec![target]
    );
    assert_eq!(
        registry.script_overrides_for_owner("mod-a"),
        vec![script_a1.clone(), script_a2.clone()]
    );
    let snap = registry.current();
    let entries = snap.find(target).unwrap();
    assert_eq!(entries.len(), 4);
    assert_eq!(entries[0].owner, "mod-a");
    assert_eq!(
        entries[0].patch.properties[0].value,
        PropValue::Scalar(Value::Float(10.0))
    );
    assert_eq!(entries[1].owner, "mod-a");
    assert_eq!(
        entries[1].patch.properties[0].value,
        PropValue::Scalar(Value::Float(11.0))
    );
    assert_eq!(entries[2].owner, "mod-a");
    assert_eq!(entries[2].patch.properties[0].property_id, 2);
    assert_eq!(entries[3].owner, "mod-b");
    // mod-b (later activation sequence) wins over mod-a's script override.
    let conflicts = snap.conflicts();
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].previous_owner, "mod-a");
    assert_eq!(conflicts[0].winning_owner, "mod-b");
    assert_eq!(conflicts[0].property_id, 1);

    // Clearing script overrides preserves declarative patches and activation order.
    registry.clear_script_overrides("mod-a").unwrap();
    assert!(registry.script_overrides_for_owner("mod-a").is_empty());
    let entries = registry.current().find(target).unwrap().to_vec();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].owner, "mod-a");
    assert_eq!(
        entries[0].patch.properties[0].value,
        PropValue::Scalar(Value::Float(10.0))
    );
    assert_eq!(entries[1].owner, "mod-b");

    // A script-only mod can publish overrides without an explicit declarative activate().
    let script_only = resource_patch(target, 3, 30.0);
    assert_eq!(
        registry
            .set_script_overrides("mod-script", std::slice::from_ref(&script_only))
            .unwrap(),
        vec![target]
    );
    assert!(registry.is_active("mod-script"));
    let entries = registry.current().find(target).unwrap().to_vec();
    assert_eq!(entries.last().unwrap().owner, "mod-script");
    assert_eq!(entries.last().unwrap().patch.properties[0].property_id, 3);
    assert_eq!(
        registry.script_overrides_for_owner("mod-script"),
        vec![script_only]
    );

    // Replacing active script overrides preserves its sequence and declarative layer.
    let replacement = resource_patch(target, 4, 40.0);
    registry
        .set_script_overrides("mod-script", std::slice::from_ref(&replacement))
        .unwrap();
    let entries = registry.current().find(target).unwrap().to_vec();
    assert_eq!(entries.len(), 3);
    assert_eq!(entries.last().unwrap().patch.properties[0].property_id, 4);
    assert!(
        !registry
            .current()
            .find(target)
            .unwrap()
            .iter()
            .any(|entry| entry.patch.properties[0].property_id == 3)
    );

    // Deactivate removes both declarative and script layers.
    registry
        .set_script_overrides("mod-a", std::slice::from_ref(&script_a2))
        .unwrap();
    let affected = registry.deactivate("mod-a").unwrap();
    assert_eq!(affected, vec![target]);
    assert!(!registry.is_active("mod-a"));
    assert!(registry.script_overrides_for_owner("mod-a").is_empty());
    assert!(
        registry
            .current()
            .find(target)
            .unwrap()
            .iter()
            .all(|entry| entry.owner != "mod-a")
    );
    // Script-only owner deactivation also cleans its entry.
    registry.deactivate("mod-script").unwrap();
    assert_eq!(registry.current().find(target).unwrap().len(), 1);
    assert_eq!(registry.current().find(target).unwrap()[0].owner, "mod-b");
}

#[test]
fn runtime_patch_sequence_supports_all_ten_tier_a_types_and_rejects_tier_b_and_arrays() {
    let target = sanitizer_tgi();
    let samples = [
        (1_u32, RuntimeTierAValue::Bool(true)),
        (2, RuntimeTierAValue::Int32(-5)),
        (3, RuntimeTierAValue::UInt32(5)),
        (4, RuntimeTierAValue::Float(1.5)),
        (
            5,
            RuntimeTierAValue::Key {
                instance: 1,
                type_id: 2,
                group: 3,
            },
        ),
        (6, RuntimeTierAValue::Vector2([1.0, 2.0])),
        (7, RuntimeTierAValue::Vector3([1.0, 2.0, 3.0])),
        (
            8,
            RuntimeTierAValue::ColorRgb {
                r: 0.25,
                g: 0.5,
                b: 0.75,
            },
        ),
        (9, RuntimeTierAValue::Vector4([1.0, 2.0, 3.0, 4.0])),
        (
            10,
            RuntimeTierAValue::ColorRgba {
                r: 0.25,
                g: 0.5,
                b: 0.75,
                a: 1.0,
            },
        ),
    ];
    let mut vanilla: Vec<RuntimePropertyRecord> = samples
        .iter()
        .map(|(id, value)| RuntimePropertyRecord {
            id: *id,
            value_bits: 0,
            auxiliary: [0; 3],
            metadata: value.metadata(),
        })
        .collect();
    for (id, value) in &samples {
        simoder_core::patch_runtime_tier_a(&mut vanilla, *id, *value).unwrap();
    }
    let updated = [
        RuntimeTierAValue::Bool(false),
        RuntimeTierAValue::Int32(-6),
        RuntimeTierAValue::UInt32(6),
        RuntimeTierAValue::Float(2.5),
        RuntimeTierAValue::Key {
            instance: 4,
            type_id: 5,
            group: 6,
        },
        RuntimeTierAValue::Vector2([3.0, 4.0]),
        RuntimeTierAValue::Vector3([4.0, 5.0, 6.0]),
        RuntimeTierAValue::ColorRgb {
            r: 1.0,
            g: 0.0,
            b: 0.0,
        },
        RuntimeTierAValue::Vector4([5.0, 6.0, 7.0, 8.0]),
        RuntimeTierAValue::ColorRgba {
            r: 1.0,
            g: 1.0,
            b: 0.0,
            a: 0.5,
        },
    ];
    let properties: Vec<PropertyPatch> = samples
        .iter()
        .zip(updated.iter())
        .map(|((id, value), next)| {
            let prop_type = match value {
                RuntimeTierAValue::Bool(_) => PropType::Bool,
                RuntimeTierAValue::Int32(_) => PropType::Int32,
                RuntimeTierAValue::UInt32(_) => PropType::UInt32,
                RuntimeTierAValue::Float(_) => PropType::Float,
                RuntimeTierAValue::Key { .. } => PropType::Key,
                RuntimeTierAValue::Vector2(_) => PropType::Vector2,
                RuntimeTierAValue::Vector3(_) => PropType::Vector3,
                RuntimeTierAValue::ColorRgb { .. } => PropType::ColorRgb,
                RuntimeTierAValue::Vector4(_) => PropType::Vector4,
                RuntimeTierAValue::ColorRgba { .. } => PropType::ColorRgba,
            };
            let value = match next {
                RuntimeTierAValue::Bool(value) => PropValue::Scalar(Value::Bool(*value)),
                RuntimeTierAValue::Int32(value) => PropValue::Scalar(Value::Int32(*value)),
                RuntimeTierAValue::UInt32(value) => PropValue::Scalar(Value::UInt32(*value)),
                RuntimeTierAValue::Float(value) => PropValue::Scalar(Value::Float(*value)),
                RuntimeTierAValue::Key {
                    instance,
                    type_id,
                    group,
                } => PropValue::Scalar(Value::Key(Key {
                    instance: *instance,
                    type_id: *type_id,
                    group: *group,
                })),
                RuntimeTierAValue::Vector2(values) => PropValue::Scalar(Value::Vector2(*values)),
                RuntimeTierAValue::Vector3(values) => PropValue::Scalar(Value::Vector3(*values)),
                RuntimeTierAValue::ColorRgb { r, g, b } => PropValue::Scalar(Value::ColorRgb {
                    r: *r,
                    g: *g,
                    b: *b,
                }),
                RuntimeTierAValue::Vector4(values) => PropValue::Scalar(Value::Vector4(*values)),
                RuntimeTierAValue::ColorRgba { r, g, b, a } => {
                    PropValue::Scalar(Value::ColorRgba {
                        r: *r,
                        g: *g,
                        b: *b,
                        a: *a,
                    })
                }
            };
            property_patch(*id, prop_type, value)
        })
        .collect();
    let out = apply_patch_sequence(
        target,
        &vanilla,
        &[registered(target, "mod-a", 0, properties)],
    )
    .unwrap();
    for ((id, _), expected) in samples.iter().zip(updated.iter()) {
        assert_eq!(read_runtime_tier_a(&out, *id).unwrap(), *expected);
    }
    // Arithmetic over Tier A numeric records.
    let arithmetic = vec![
        PropertyPatch {
            property_id: 2,
            value_type: PropertyValueType::Int32,
            operation: PatchOperation::Multiply,
            value: PropValue::Scalar(Value::Int32(2)),
            symbol_origin: None,
        },
        PropertyPatch {
            property_id: 3,
            value_type: PropertyValueType::UInt32,
            operation: PatchOperation::Subtract,
            value: PropValue::Scalar(Value::UInt32(1)),
            symbol_origin: None,
        },
        PropertyPatch {
            property_id: 4,
            value_type: PropertyValueType::Float,
            operation: PatchOperation::Divide,
            value: PropValue::Scalar(Value::Float(2.0)),
            symbol_origin: None,
        },
    ];
    let out =
        apply_patch_sequence(target, &out, &[registered(target, "mod-a", 0, arithmetic)]).unwrap();
    assert_eq!(
        read_runtime_tier_a(&out, 2).unwrap(),
        RuntimeTierAValue::Int32(-12)
    );
    assert_eq!(
        read_runtime_tier_a(&out, 3).unwrap(),
        RuntimeTierAValue::UInt32(5)
    );
    assert_eq!(
        read_runtime_tier_a(&out, 4).unwrap(),
        RuntimeTierAValue::Float(1.25)
    );

    // Tier B and array patches fail cleanly with PatchValidation on the runtime table path.
    let tier_b = property_patch(
        1,
        PropType::String8,
        PropValue::Scalar(Value::String8("x".into())),
    );
    assert!(matches!(
        apply_patch_sequence(
            target,
            &vanilla,
            &[registered(target, "mod-a", 0, vec![tier_b])]
        ),
        Err(ModError::PatchValidation(_))
    ));
    let array_patch = property_patch(
        4,
        PropType::Float,
        PropValue::Array {
            prop_type: PropType::Float,
            items: vec![Value::Float(1.0)],
        },
    );
    assert!(matches!(
        apply_patch_sequence(
            target,
            &vanilla,
            &[registered(target, "mod-a", 0, vec![array_patch])]
        ),
        Err(ModError::PatchValidation(_))
    ));
}
