//! Comprehensive tests for the shared PROP host, overlay synthesis across all 15 types,
//! transactional HotReload semantics, and capability gating.

use std::collections::BTreeMap;
use std::sync::Arc;

use simoder_core::{Digest, Sha256, Tgi};
use simoder_formats::sc_properties::{PropertyEncoding, Transform};
use simoder_formats::{
    Key, Kind, PropApplyStatus, PropScope, PropType, PropValue, Property, PropertyFile, Text,
    Value as ScValue,
};
use simoder_mods::{
    PatchOperation, PatchRegistry, PropertyPatch, PropertyValueType, ResourcePatchDefinition,
};
use simoder_scripting::{PropCommandAction, ScriptError, ScriptPatchCommand};

use super::*;

const GROUP: u32 = 0x61EF_C000;
const PROP_TYPE: u32 = 0x00B1_B104;

fn target(instance: u32) -> Tgi {
    Tgi {
        type_id: PROP_TYPE,
        group: GROUP,
        instance,
    }
}

fn property_file(values: Vec<Property>) -> PropertyFile {
    PropertyFile {
        claimed_count: values.len() as u32,
        values,
    }
}

fn scalar_property(hash: u32, value: ScValue) -> Property {
    let prop_type = PropValue::Scalar(value.clone()).prop_type();
    Property {
        hash,
        prop_type,
        kind: Kind::Scalar(value),
        encoding: PropertyEncoding::default(),
    }
}

fn set_command(target: Tgi, property_id: u32, value: PropValue) -> ScriptPatchCommand {
    ScriptPatchCommand {
        target,
        property_id,
        action: PropCommandAction::Set {
            value,
            scope: PropScope::Definition,
        },
        symbol_origin: None,
        default_source: "Luau host API",
    }
}

fn float_command(target: Tgi, property_id: u32, value: f32) -> ScriptPatchCommand {
    set_command(
        target,
        property_id,
        PropValue::Scalar(ScValue::Float(value)),
    )
}

fn clear_command(target: Tgi, property_id: u32) -> ScriptPatchCommand {
    ScriptPatchCommand {
        target,
        property_id,
        action: PropCommandAction::Clear {
            scope: PropScope::Definition,
        },
        symbol_origin: None,
        default_source: "Luau host API",
    }
}

fn patch_for(_target: Tgi, property_id: u32, value: PropValue) -> PropertyPatch {
    PropertyPatch {
        property_id,
        value_type: PropertyValueType::from_prop_type(value.prop_type()),
        operation: PatchOperation::Set,
        value,
        symbol_origin: None,
    }
}

fn fixture_host() -> (Arc<PatchRegistry>, GlobalPropHost, Tgi) {
    let tgi = target(0x7194_36BD);
    let registry = Arc::new(PatchRegistry::new());
    let host = GlobalPropHost::new(Arc::clone(&registry));
    host.set_synthetic_base(
        tgi,
        property_file(vec![
            scalar_property(0x0000_0100, ScValue::Float(1.0)),
            scalar_property(0x0000_0101, ScValue::Int32(7)),
        ]),
    );
    (registry, host, tgi)
}

#[test]
fn instance_scope_requires_canonical_ref_and_live_feed() {
    let (registry, host, tgi) = fixture_host();
    let malformed = PropScope::instance("tower-1").unwrap();
    let error = host
        .read_observation(tgi, 0x100, &malformed, false)
        .expect_err("malformed instance scope must fail");
    assert!(
        matches!(&error, ScriptError::PropApiError(message) if message.contains("InstanceNotFound")),
        "unexpected error: {error:?}"
    );
    let stale = PropScope::instance("7:0:1:100").unwrap();
    let error = host
        .read_observation(tgi, 0x100, &stale, false)
        .expect_err("instance scope without active city must fail stale");
    assert!(
        matches!(&error, ScriptError::PropApiError(message) if message.contains("StaleContext")),
        "unexpected error: {error:?}"
    );
    let mut command = float_command(tgi, 0x100, 2.0);
    command.action = PropCommandAction::Set {
        value: PropValue::Scalar(ScValue::Float(2.0)),
        scope: malformed,
    };
    let error = host
        .commit_script_commands("author.scope", &[command])
        .expect_err("malformed instance write must fail");
    assert!(error.to_string().contains("InstanceNotFound"));
    assert_eq!(registry.generation(), 0);
    assert!(
        registry
            .script_overrides_for_owner("author.scope")
            .is_empty()
    );
}

#[test]
fn read_and_inspect_layer_active_patches_over_vanilla() {
    let (registry, host, tgi) = fixture_host();
    registry
        .activate(
            "author.declarative",
            &[ResourcePatchDefinition {
                target: tgi,
                symbol: None,
                properties: vec![patch_for(
                    tgi,
                    0x100,
                    PropValue::Scalar(ScValue::Float(25.0)),
                )],
            }],
        )
        .unwrap();
    let observation = host
        .read_observation(tgi, 0x100, &PropScope::Definition, false)
        .unwrap()
        .expect("observed float");
    assert_eq!(observation.value, PropValue::Scalar(ScValue::Float(25.0)));
    assert_eq!(
        observation.vanilla,
        Some(PropValue::Scalar(ScValue::Float(1.0)))
    );
    assert_eq!(observation.status, PropApplyStatus::LivePending);
    assert!(!observation.live);
    assert_eq!(observation.generation, registry.generation());
    assert_eq!(observation.instances, 1);
    assert_eq!(observation.scope, PropScope::Definition);
    assert!(
        host.read_observation(tgi, 0x999, &PropScope::Definition, false)
            .unwrap()
            .is_none()
    );
    let inspection = host.inspect_target(tgi).unwrap().expect("inspection");
    assert_eq!(inspection.entries.len(), 2);
    assert!(inspection.entries[0].hash < inspection.entries[1].hash);
    assert_eq!(inspection.entries[0].prop_type, "float");
    assert!(!inspection.entries[0].is_array);
    assert!(host.inspect_target(target(0xDEAD_BEEF)).unwrap().is_none());
}

#[test]
fn parent_inheritance_flattens_and_missing_parent_is_safe() {
    let (_, host, child) = fixture_host();
    let parent = target(child.instance + 1);
    host.set_synthetic_base(
        parent,
        property_file(vec![scalar_property(0x0000_0200, ScValue::Float(9.5))]),
    );
    host.set_synthetic_base(
        child,
        property_file(vec![
            scalar_property(0x0000_0100, ScValue::Float(1.0)),
            scalar_property(
                simoder_formats::sc_properties::PARENT_HASH,
                ScValue::Key(Key {
                    instance: parent.instance,
                    type_id: PROP_TYPE,
                    group: GROUP,
                }),
            ),
        ]),
    );
    let inherited = host
        .read_observation(child, 0x200, &PropScope::Definition, false)
        .unwrap()
        .expect("inherited property");
    assert_eq!(
        inherited.vanilla,
        Some(PropValue::Scalar(ScValue::Float(9.5)))
    );
    let orphan = target(0xAAAA_BBBB);
    host.set_synthetic_base(
        orphan,
        property_file(vec![
            scalar_property(0x0000_0100, ScValue::Float(3.0)),
            scalar_property(
                simoder_formats::sc_properties::PARENT_HASH,
                ScValue::Key(Key {
                    instance: 0xCCCC_CCCC,
                    type_id: PROP_TYPE,
                    group: GROUP,
                }),
            ),
        ]),
    );
    assert_eq!(
        host.read_observation(orphan, 0x100, &PropScope::Definition, false)
            .unwrap()
            .unwrap()
            .value,
        PropValue::Scalar(ScValue::Float(3.0))
    );
}

#[test]
fn game_root_loads_highest_ecogame_scripts_and_flattens_parent_across_packages() {
    use std::fs;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let simcity_data = root.join("SimCityData");
    let ecogame = root.join("SimCityUserData").join("EcoGame");
    fs::create_dir_all(&simcity_data).unwrap();
    fs::create_dir_all(&ecogame).unwrap();

    let child = Tgi {
        type_id: PROP_TYPE,
        group: 0x40E0_C000,
        instance: 0xBBF2_40B9,
    };
    let parent = Tgi {
        type_id: PROP_TYPE,
        group: 0x48E0_C000,
        instance: 0x1234_5678,
    };
    let write_package = |path: &std::path::Path, target: Tgi, file: &PropertyFile| {
        let bytes = file.encode_canonical().expect("encode PROP");
        let package = simoder_formats::build_resource_overlay(&[(target, bytes)])
            .expect("build DBPF package");
        fs::write(path, package).expect("write package");
    };
    write_package(
        &simcity_data.join("SimCity_App.package"),
        child,
        &property_file(vec![
            scalar_property(0x0000_0100, ScValue::Float(5.0)),
            scalar_property(
                simoder_formats::sc_properties::PARENT_HASH,
                ScValue::Key(Key {
                    instance: parent.instance,
                    type_id: parent.type_id,
                    group: parent.group,
                }),
            ),
        ]),
    );
    write_package(
        &ecogame.join("SimCity-Scripts_257365692.package"),
        parent,
        &property_file(vec![scalar_property(
            PROP_SC_UNIT_MAINTENANCE_COST,
            ScValue::Float(90.0),
        )]),
    );
    write_package(
        &ecogame.join("SimCity-Scripts_287520926.package"),
        parent,
        &property_file(vec![scalar_property(
            PROP_SC_UNIT_MAINTENANCE_COST,
            ScValue::Float(100.0),
        )]),
    );

    let registry = Arc::new(PatchRegistry::new());
    let host = GlobalPropHost::new(registry);
    host.set_game_root(Some(root.to_path_buf()));

    let observation = host
        .read_observation(
            child,
            PROP_SC_UNIT_MAINTENANCE_COST,
            &PropScope::Definition,
            false,
        )
        .unwrap()
        .expect("upkeep inherited from highest-version EcoGame package");
    assert_eq!(observation.value, PropValue::Scalar(ScValue::Float(100.0)));
    assert_eq!(
        observation.vanilla,
        Some(PropValue::Scalar(ScValue::Float(100.0)))
    );
    let inspection = host
        .inspect_target(child)
        .unwrap()
        .expect("child inspection");
    assert!(!inspection.entries.is_empty());
    assert!(inspection.entries.iter().any(|entry| {
        entry.hash == PROP_SC_UNIT_MAINTENANCE_COST
            && entry.value == PropValue::Scalar(ScValue::Float(100.0))
    }));
    let local = host
        .read_observation(child, 0x0000_0100, &PropScope::Definition, false)
        .unwrap()
        .expect("SimCityData child property");
    assert_eq!(local.value, PropValue::Scalar(ScValue::Float(5.0)));
}

#[test]
fn commit_reduction_preserves_noop_semantics_and_clears() {
    let (registry, host, tgi) = fixture_host();
    let generation0 = registry.generation();
    host.commit_script_commands("author.a", &[float_command(tgi, 0x100, 2.5)])
        .unwrap();
    let generation1 = registry.generation();
    assert_eq!(generation1, generation0 + 1);
    assert_eq!(
        host.read_observation(tgi, 0x100, &PropScope::Definition, false)
            .unwrap()
            .unwrap()
            .value,
        PropValue::Scalar(ScValue::Float(2.5))
    );
    // Identical bits are a PROP-B07 no-op with no registry bump.
    host.commit_script_commands("author.a", &[float_command(tgi, 0x100, 2.5)])
        .unwrap();
    assert_eq!(registry.generation(), generation1);
    // A signed-zero change is a real bit change and bumps the generation.
    host.commit_script_commands("author.a", &[float_command(tgi, 0x100, -0.0)])
        .unwrap();
    let generation2 = registry.generation();
    assert_eq!(generation2, generation1 + 1);
    let status = host.target_live_status(tgi).unwrap();
    assert_eq!(status.status, PropApplyStatus::LivePending);
    assert_eq!(status.generation, generation2);
    // Clear removes only the script layer and restores the vanilla value.
    host.commit_script_commands("author.a", &[clear_command(tgi, 0x100)])
        .unwrap();
    assert!(registry.script_overrides_for_owner("author.a").is_empty());
    assert_eq!(
        host.read_observation(tgi, 0x100, &PropScope::Definition, false)
            .unwrap()
            .unwrap()
            .value,
        PropValue::Scalar(ScValue::Float(1.0))
    );
    let generation3 = registry.generation();
    // Clearing an owner with no script overrides does not churn generation.
    assert!(
        host.clear_owner_script_overrides("author.a")
            .iter()
            .all(|t| *t == tgi)
    );
    assert_eq!(registry.generation(), generation3);
    assert!(
        host.clear_owner_script_overrides("author.unknown")
            .is_empty()
    );
}

#[test]
fn replace_is_atomic_on_validation_failure_and_swaps_on_success() {
    let (registry, host, tgi) = fixture_host();
    host.commit_script_commands("author.reload", &[float_command(tgi, 0x100, 3.0)])
        .unwrap();
    let before = registry.generation();
    let invalid = set_command(tgi, 0x100, PropValue::Scalar(ScValue::Float(f32::NAN)));
    assert!(
        host.replace_owner_script_commands("author.reload", &[invalid])
            .is_err()
    );
    assert_eq!(registry.generation(), before);
    assert_eq!(
        host.read_observation(tgi, 0x100, &PropScope::Definition, false)
            .unwrap()
            .unwrap()
            .value,
        PropValue::Scalar(ScValue::Float(3.0))
    );
    host.replace_owner_script_commands(
        "author.reload",
        &[
            float_command(tgi, 0x100, 4.0),
            set_command(tgi, 0x101, PropValue::Scalar(ScValue::Int32(11))),
        ],
    )
    .unwrap();
    assert_eq!(
        host.read_observation(tgi, 0x100, &PropScope::Definition, false)
            .unwrap()
            .unwrap()
            .value,
        PropValue::Scalar(ScValue::Float(4.0))
    );
    assert_eq!(
        host.read_observation(tgi, 0x101, &PropScope::Definition, false)
            .unwrap()
            .unwrap()
            .value,
        PropValue::Scalar(ScValue::Int32(11))
    );
    host.replace_owner_script_commands("author.reload", &[])
        .unwrap();
    assert!(
        registry
            .script_overrides_for_owner("author.reload")
            .is_empty()
    );
    assert_eq!(
        host.read_observation(tgi, 0x100, &PropScope::Definition, false)
            .unwrap()
            .unwrap()
            .value,
        PropValue::Scalar(ScValue::Float(1.0))
    );
}

#[test]
fn snapshot_restore_rolls_back_owner_state_and_registry() {
    let (registry, host, tgi) = fixture_host();
    host.commit_script_commands("author.rollback", &[float_command(tgi, 0x100, 2.0)])
        .unwrap();
    let snapshot = host.snapshot_owner_overrides("author.rollback");
    host.replace_owner_script_commands("author.rollback", &[float_command(tgi, 0x100, 5.0)])
        .unwrap();
    assert_eq!(
        host.read_observation(tgi, 0x100, &PropScope::Definition, false)
            .unwrap()
            .unwrap()
            .value,
        PropValue::Scalar(ScValue::Float(5.0))
    );
    host.restore_owner_overrides("author.rollback", snapshot)
        .unwrap();
    assert_eq!(
        host.read_observation(tgi, 0x100, &PropScope::Definition, false)
            .unwrap()
            .unwrap()
            .value,
        PropValue::Scalar(ScValue::Float(2.0))
    );
    assert!(
        !registry
            .script_overrides_for_owner("author.rollback")
            .is_empty()
    );
    let wrong = OwnerOverrideSnapshot {
        owner: "other".into(),
        entries: BTreeMap::new(),
    };
    assert!(
        host.restore_owner_overrides("author.rollback", wrong)
            .is_err()
    );
}

#[allow(clippy::useless_vec)]
fn all_type_properties() -> (Vec<Property>, Vec<PropValue>, Vec<PropValue>) {
    let base_values = vec![
        ScValue::Bool(true),
        ScValue::Int32(10),
        ScValue::UInt32(20),
        ScValue::Float(1.0),
        ScValue::String8("base".into()),
        ScValue::String16("wide".into()),
        ScValue::Key(Key {
            instance: 1,
            type_id: 2,
            group: 3,
        }),
        ScValue::Text(Text {
            table_id: 4,
            instance_id: 5,
        }),
        ScValue::Vector2([1.0, 2.0]),
        ScValue::Vector3([1.0, 2.0, 3.0]),
        ScValue::ColorRgb {
            r: 0.1,
            g: 0.2,
            b: 0.3,
        },
        ScValue::Vector4([1.0, 2.0, 3.0, 4.0]),
        ScValue::ColorRgba {
            r: 0.1,
            g: 0.2,
            b: 0.3,
            a: 0.4,
        },
        ScValue::Transform(Transform {
            flags: 0,
            unknown: None,
            matrix: vec![0.0; 12],
        }),
        ScValue::BoundingBox {
            min: [1.0, 2.0, 3.0],
            max: [4.0, 5.0, 6.0],
        },
    ];
    let patched_values = vec![
        ScValue::Bool(false),
        ScValue::Int32(99),
        ScValue::UInt32(199),
        ScValue::Float(9.5),
        ScValue::String8("patched".into()),
        ScValue::String16("patched-wide".into()),
        ScValue::Key(Key {
            instance: 9,
            type_id: 8,
            group: 7,
        }),
        ScValue::Text(Text {
            table_id: 6,
            instance_id: 7,
        }),
        ScValue::Vector2([9.0, 8.0]),
        ScValue::Vector3([9.0, 8.0, 7.0]),
        ScValue::ColorRgb {
            r: 0.9,
            g: 0.8,
            b: 0.7,
        },
        ScValue::Vector4([9.0, 8.0, 7.0, 6.0]),
        ScValue::ColorRgba {
            r: 0.9,
            g: 0.8,
            b: 0.7,
            a: 0.6,
        },
        ScValue::Transform(Transform {
            flags: 0,
            unknown: None,
            matrix: vec![1.0; 12],
        }),
        ScValue::BoundingBox {
            min: [7.0, 8.0, 9.0],
            max: [10.0, 11.0, 12.0],
        },
    ];
    let mut properties = Vec::new();
    let mut base_prop_values = Vec::new();
    let mut patched_prop_values = Vec::new();
    for (index, (base, patched)) in base_values
        .into_iter()
        .zip(patched_values.iter().cloned())
        .enumerate()
    {
        let hash = 0x100 + index as u32;
        let base_value = PropValue::Scalar(base);
        let base_prop = base_value
            .to_sc_property(hash, None)
            .expect("base property");
        properties.push(base_prop);
        base_prop_values.push(base_value);
        patched_prop_values.push(PropValue::Scalar(patched));
    }
    let base_array = PropValue::Array {
        prop_type: PropType::Float,
        items: vec![ScValue::Float(1.0), ScValue::Float(2.0)],
    };
    let patched_array = PropValue::Array {
        prop_type: PropType::Float,
        items: vec![ScValue::Float(3.5), ScValue::Float(4.5)],
    };
    properties.push(base_array.to_sc_property(0x200, None).unwrap());
    base_prop_values.push(base_array);
    patched_prop_values.push(patched_array);
    (properties, base_prop_values, patched_prop_values)
}

#[test]
fn overlay_synthesizes_all_fifteen_types_and_arrays_into_valid_dbpf() {
    let (registry, host, tgi) = fixture_host();
    let (properties, base_values, patched_values) = all_type_properties();
    host.set_synthetic_base(tgi, property_file(properties));
    let patches: Vec<PropertyPatch> = (0..patched_values.len())
        .map(|index| patch_for(tgi, 0x100 + index as u32, patched_values[index].clone()))
        .collect();
    registry
        .activate(
            "author.all-types",
            &[ResourcePatchDefinition {
                target: tgi,
                symbol: None,
                properties: patches,
            }],
        )
        .unwrap();
    let (generation, resources) = host.build_patched_prop_raw_resources();
    assert_eq!(generation, registry.generation());
    assert_eq!(resources.len(), 1);
    let (resource_tgi, resource) = &resources[0];
    assert_eq!(*resource_tgi, tgi);
    assert_eq!(resource.id, "00B1B104:61EFC000:00000000719436BD");
    assert_eq!(
        resource.sha256,
        simoder_core::hex::encode(Sha256::digest(&resource.bytes))
    );
    let reparsed = PropertyFile::parse(&resource.bytes).expect("valid PROP bytes");
    reparsed.validate_declared_strides().expect("valid strides");
    for (index, expected) in patched_values.iter().enumerate() {
        let property = reparsed.get(0x100 + index as u32).expect("patched entry");
        assert_eq!(
            PropValue::from_sc_property(property).as_ref(),
            Some(expected),
            "patched value {index} (base was {:?})",
            base_values[index]
        );
    }
    let array_prop = reparsed.get(0x200).expect("array entry");
    assert!(matches!(array_prop.kind, Kind::Array(_)));
    // Build a real in-memory DBPF and read the PROP payload back by TGI.
    let dbpf_bytes = crate::resource_bridge::build_in_memory_dbpf_bytes_for_profile(
        std::slice::from_ref(resource),
        None,
    )
    .expect("valid DBPF overlay");
    let package = dbpf::MemoryPackage::parse(&dbpf_bytes).expect("parse DBPF");
    let entry = package
        .entries()
        .iter()
        .find(|entry| {
            entry.id.type_id == PROP_TYPE
                && entry.id.group == GROUP
                && entry.id.instance == tgi.instance
        })
        .expect("PROP entry present");
    assert_eq!(package.read_raw(entry).unwrap(), resource.bytes.as_slice());
    // Second call is served from cache with the same generation.
    let (cached_generation, cached) = host.build_patched_prop_raw_resources();
    assert_eq!(cached_generation, generation);
    assert_eq!(cached, resources);
}

#[test]
fn overlay_isolates_failures_and_records_live_failed() {
    let (registry, host, bad) = fixture_host();
    let good = target(0x2222_3333);
    host.set_synthetic_base(
        good,
        property_file(vec![scalar_property(0x100, ScValue::Float(1.0))]),
    );
    registry
        .activate(
            "author.mixed",
            &[
                ResourcePatchDefinition {
                    target: bad,
                    symbol: None,
                    properties: vec![patch_for(bad, 0x100, PropValue::Scalar(ScValue::Int32(5)))],
                },
                ResourcePatchDefinition {
                    target: good,
                    symbol: None,
                    properties: vec![patch_for(
                        good,
                        0x100,
                        PropValue::Scalar(ScValue::Float(2.0)),
                    )],
                },
            ],
        )
        .unwrap();
    let (generation, resources) = host.build_patched_prop_raw_resources();
    assert_eq!(resources.len(), 1);
    assert_eq!(resources[0].0, good);
    assert_eq!(
        host.target_live_status(bad).unwrap().status,
        PropApplyStatus::LiveFailed
    );
    assert_eq!(host.target_live_status(bad).unwrap().generation, generation);
    assert_eq!(
        host.target_live_status(good).unwrap().status,
        PropApplyStatus::LivePending
    );
    // Changing the synthetic base fingerprint invalidates the overlay cache.
    let fingerprint = host.base_root_fingerprint();
    host.set_synthetic_base(
        good,
        property_file(vec![scalar_property(0x100, ScValue::Float(3.0))]),
    );
    assert_ne!(host.base_root_fingerprint(), fingerprint);
    let (_, refreshed) = host.build_patched_prop_raw_resources();
    let event = PropertyFile::parse(&refreshed[0].1.bytes).unwrap();
    assert_eq!(
        PropValue::from_sc_property(event.get(0x100).unwrap()),
        Some(PropValue::Scalar(ScValue::Float(2.0)))
    );
}

#[test]
fn refresh_stays_pending_off_x86_and_live_flag_tracks_applied_status() {
    let (registry, host, tgi) = fixture_host();
    host.commit_script_commands("author.refresh", &[float_command(tgi, 0x100, 2.0)])
        .unwrap();
    host.build_patched_prop_raw_resources();
    let summary = host.refresh_pending_props_on_game_thread();
    assert_eq!(summary.generation, registry.generation());
    assert_eq!(summary.applied, 0);
    assert!(summary.pending >= 1);
    let observation = host
        .read_observation(tgi, 0x100, &PropScope::Definition, false)
        .unwrap()
        .unwrap();
    assert_eq!(observation.status, PropApplyStatus::LivePending);
    assert!(!observation.live);
    host.record_status(tgi, registry.generation(), PropApplyStatus::LiveApplied);
    let observation = host
        .read_observation(tgi, 0x100, &PropScope::Definition, false)
        .unwrap()
        .unwrap();
    assert_eq!(observation.status, PropApplyStatus::LiveApplied);
    assert!(observation.live);
}

#[test]
fn refresh_dispatches_once_per_generation_until_new_mutation_advances() {
    let (registry, host, tgi) = fixture_host();
    host.commit_script_commands("author.dispatch", &[float_command(tgi, 0x100, 2.0)])
        .unwrap();
    host.build_patched_prop_raw_resources();
    let generation = registry.generation();
    let before = host.target_live_status(tgi).expect("pending target");
    assert_eq!(before.status, PropApplyStatus::LivePending);
    assert_eq!(before.generation, generation);
    assert_eq!(before.dispatched_generation, None);

    let first = host.refresh_pending_props_on_game_thread();
    assert_eq!(first.generation, generation);
    let after_first = host.target_live_status(tgi).expect("status after dispatch");
    assert_eq!(after_first.status, PropApplyStatus::LivePending);
    assert_eq!(after_first.dispatched_generation, Some(generation));
    let observed_first = after_first.observed_at_unix_ms;

    std::thread::sleep(std::time::Duration::from_millis(5));
    let second = host.refresh_pending_props_on_game_thread();
    assert_eq!(second.generation, generation);
    let after_second = host
        .target_live_status(tgi)
        .expect("status after second refresh");
    assert_eq!(after_second.dispatched_generation, Some(generation));
    assert_eq!(
        after_second.observed_at_unix_ms, observed_first,
        "already-dispatched generation must not invoke OnDatabaseRecordChanged again"
    );

    host.commit_script_commands("author.dispatch", &[float_command(tgi, 0x100, 4.0)])
        .unwrap();
    let next_generation = registry.generation();
    assert!(next_generation > generation);
    let reset = host
        .target_live_status(tgi)
        .expect("status after new mutation");
    assert_eq!(reset.generation, next_generation);
    assert_eq!(reset.status, PropApplyStatus::LivePending);
    assert_eq!(reset.dispatched_generation, None);

    let third = host.refresh_pending_props_on_game_thread();
    assert_eq!(third.generation, next_generation);
    let after_third = host
        .target_live_status(tgi)
        .expect("status after new generation dispatch");
    assert_eq!(after_third.dispatched_generation, Some(next_generation));
}

#[test]
fn later_owner_wins_conflicts_and_hot_reload_draft_roundtrip() {
    let (registry, host, tgi) = fixture_host();
    host.commit_script_commands("author.first", &[float_command(tgi, 0x100, 2.0)])
        .unwrap();
    host.commit_script_commands("author.second", &[float_command(tgi, 0x100, 5.0)])
        .unwrap();
    assert!(
        registry
            .current()
            .conflicts()
            .iter()
            .any(|conflict| conflict.winning_owner == "author.second")
    );
    assert_eq!(
        host.read_observation(tgi, 0x100, &PropScope::Definition, false)
            .unwrap()
            .unwrap()
            .value,
        PropValue::Scalar(ScValue::Float(5.0))
    );
    let snapshot = host.snapshot_owner_overrides("author.second");
    host.replace_owner_script_commands("author.second", &[float_command(tgi, 0x100, 8.0)])
        .unwrap();
    assert_eq!(
        host.read_observation(tgi, 0x100, &PropScope::Definition, false)
            .unwrap()
            .unwrap()
            .value,
        PropValue::Scalar(ScValue::Float(8.0))
    );
    host.restore_owner_overrides("author.second", snapshot)
        .unwrap();
    assert_eq!(
        host.read_observation(tgi, 0x100, &PropScope::Definition, false)
            .unwrap()
            .unwrap()
            .value,
        PropValue::Scalar(ScValue::Float(5.0))
    );
}

#[test]
fn runtime_capability_gating_reads_mod_manifest_flags() {
    use std::fs;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir_all(root.join("SimCity")).unwrap();
    fs::create_dir_all(root.join("System32")).unwrap();
    let runtime = crate::runtime::IntegratedSimoderRuntime::new();
    runtime
        .boot(
            &root.join("SimCity").join("d3d9.dll"),
            &root.join("SimCity").join("SimCity.exe"),
            &root.join("System32"),
            1000,
        )
        .expect("boot temporary runtime");
    runtime
        .with_mod_manager_mut(|maybe| maybe.expect("ModManager").initialize())
        .expect("initialize ModManager");
    let mods_root = root.join("mods");
    let write_mod = |name: &str, caps: &str| {
        let dir = mods_root.join(name);
        fs::create_dir_all(dir.join("scripts")).unwrap();
        fs::write(dir.join("scripts/main.js"), "module.exports = {};").unwrap();
        fs::write(
            dir.join("mod.toml"),
            format!(
                "schemaVersion = 2\nformat = \"simoder.authoring\"\nrequiredCapabilities = {caps}\n\n[metadata]\nid = \"{name}\"\nname = \"{name}\"\nversion = \"1.0.0\"\n\n[scripts]\nlanguage = \"js\"\nentry = \"scripts/main.js\"\n"
            ),
        )
        .unwrap();
    };
    write_mod("author.reader", "[\"props.read\"]");
    write_mod("author.writer", "[\"props.read\", \"props.write\"]");
    write_mod("author.none", "[\"renderer.shader\"]");
    runtime.with_mod_manager_mut(|maybe| {
        let manager = maybe.expect("ModManager");
        manager.refresh().unwrap();
    });
    let reader = runtime.prop_access_policy_for_mod("author.reader");
    assert!(reader.can_read && !reader.can_write);
    let writer = runtime.prop_access_policy_for_mod("author.writer");
    assert!(writer.can_read && writer.can_write);
    let none = runtime.prop_access_policy_for_mod("author.none");
    assert!(!none.can_read && !none.can_write);
    assert!(
        runtime
            .prop_host()
            .patch_registry()
            .current()
            .active_targets()
            .is_empty()
    );
}
