//! Phase 2 per-instance PROP override, building feed, stale-context, and scale-math tests.

use std::sync::Arc;

use parking_lot::Mutex;
use simoder_core::Tgi;
use simoder_formats::{
    BuildingInstanceSnapshot, BuildingRef, PropApplyStatus, PropScope, PropValue, PropertyFile,
    Value as ScValue,
};
use simoder_mods::PatchRegistry;
use simoder_scripting::{PropCommandAction, ScriptPatchCommand};

use super::*;

/// Serializes tests that share the fixed global hook scale/observation tables.
static TEST_LOCK: Mutex<()> = Mutex::new(());

const WATER_GROUP: u32 = 0x40E0_C000;
const WATER_INSTANCE: u32 = 0xBBF2_40B9;
pub(super) const CITY_GEN: u64 = 7;
pub(super) const INSTANCE_REF_1: &str = "7:0:1:100";
const INSTANCE_REF_2: &str = "7:1:1:101";

pub(super) fn water_target() -> Tgi {
    Tgi {
        type_id: 0x00B1_B104,
        group: WATER_GROUP,
        instance: WATER_INSTANCE,
    }
}

fn water_base_file() -> PropertyFile {
    let values = [
        (PROP_WATER_PRODUCER_AMOUNT_PER_STEP, 2.0_f32),
        (PROP_WATER_PRODUCER_AMOUNT_MINIMUM, 80.0_f32),
        (PROP_SC_UNIT_MAINTENANCE_COST, 100.0_f32),
    ]
    .into_iter()
    .map(|(hash, value)| {
        PropValue::Scalar(ScValue::Float(value))
            .to_sc_property(hash, None)
            .expect("valid float property")
    })
    .collect::<Vec<_>>();
    PropertyFile {
        claimed_count: values.len() as u32,
        values,
    }
}

pub(super) fn tower_snapshot(
    city_gen: u64,
    slot: u32,
    stamp: u32,
    uid: u32,
    unit_id: u32,
) -> BuildingInstanceSnapshot {
    BuildingInstanceSnapshot {
        building_ref: BuildingRef::new(city_gen, slot, stamp, uid)
            .expect("nonzero city generation")
            .canonical(),
        unit_id,
        uid,
        entry_index: 7,
        target: water_target(),
        target_symbol: None,
        position: [10.0 + f32::from(slot as u16), 20.0, 30.0],
        map_uv: [0.25, 0.5],
    }
}

fn host_with_towers(city_gen: u64) -> (Arc<PatchRegistry>, GlobalPropHost) {
    let registry = Arc::new(PatchRegistry::new());
    let host = GlobalPropHost::new(Arc::clone(&registry));
    host.set_synthetic_base(water_target(), water_base_file());
    host.set_synthetic_instances(
        city_gen,
        vec![
            tower_snapshot(city_gen, 0, 1, 100, 500),
            tower_snapshot(city_gen, 1, 1, 101, 501),
        ],
    );
    (registry, host)
}

fn set_instance_command(building_ref: &str, property_id: u32, value: f32) -> ScriptPatchCommand {
    ScriptPatchCommand {
        target: water_target(),
        property_id,
        action: PropCommandAction::Set {
            value: PropValue::Scalar(ScValue::Float(value)),
            scope: PropScope::instance(building_ref).expect("valid scope syntax"),
        },
        symbol_origin: None,
        default_source: "Luau host API",
    }
}

fn clear_instance_command(building_ref: &str, property_id: u32) -> ScriptPatchCommand {
    ScriptPatchCommand {
        target: water_target(),
        property_id,
        action: PropCommandAction::Clear {
            scope: PropScope::instance(building_ref).expect("valid scope syntax"),
        },
        symbol_origin: None,
        default_source: "Luau host API",
    }
}

fn set_definition_command(property_id: u32, value: f32) -> ScriptPatchCommand {
    ScriptPatchCommand {
        target: water_target(),
        property_id,
        action: PropCommandAction::Set {
            value: PropValue::Scalar(ScValue::Float(value)),
            scope: PropScope::Definition,
        },
        symbol_origin: None,
        default_source: "Luau host API",
    }
}

fn read_value(host: &GlobalPropHost, scope: &PropScope, property_id: u32) -> f32 {
    let observation = host
        .read_observation(water_target(), property_id, scope, false)
        .expect("observation query succeeds")
        .expect("observation present");
    match observation.value {
        PropValue::Scalar(ScValue::Float(value)) => value,
        other => panic!("unexpected value {other:?}"),
    }
}

#[test]
fn two_water_tower_instances_isolate_overrides_definition_and_hot_reload() {
    let _guard = TEST_LOCK.lock();
    let (registry, host) = host_with_towers(CITY_GEN);
    let owner = "author.water";
    let commands = vec![
        set_instance_command(INSTANCE_REF_1, PROP_WATER_PRODUCER_AMOUNT_PER_STEP, 2.2),
        set_instance_command(INSTANCE_REF_1, PROP_WATER_PRODUCER_AMOUNT_MINIMUM, 88.0),
        set_instance_command(INSTANCE_REF_1, PROP_SC_UNIT_MAINTENANCE_COST, 115.0),
    ];
    host.commit_script_commands(owner, &commands).unwrap();
    // Definition layer carries no instance overrides; only the owner map holds them.
    assert!(
        registry
            .script_overrides_for_owner(owner)
            .iter()
            .all(|def| { def.properties.is_empty() })
    );

    let scope_1 = PropScope::instance(INSTANCE_REF_1).unwrap();
    let scope_2 = PropScope::instance(INSTANCE_REF_2).unwrap();
    // Tower #1 reads its overridden values with honest pending status.
    for (property_id, expected) in [
        (PROP_WATER_PRODUCER_AMOUNT_PER_STEP, 2.2),
        (PROP_WATER_PRODUCER_AMOUNT_MINIMUM, 88.0),
        (PROP_SC_UNIT_MAINTENANCE_COST, 115.0),
    ] {
        let observation = host
            .read_observation(water_target(), property_id, &scope_1, false)
            .unwrap()
            .unwrap();
        assert_eq!(
            observation.value,
            PropValue::Scalar(ScValue::Float(expected))
        );
        assert_eq!(
            observation.vanilla,
            Some(PropValue::Scalar(ScValue::Float(match property_id {
                PROP_WATER_PRODUCER_AMOUNT_PER_STEP => 2.0,
                PROP_WATER_PRODUCER_AMOUNT_MINIMUM => 80.0,
                _ => 100.0,
            },)))
        );
        assert_eq!(observation.status, PropApplyStatus::LivePending);
        assert_eq!(observation.scope, scope_1);
        // Tower #2 and the shared definition read vanilla values.
        assert_eq!(
            read_value(&host, &scope_2, property_id),
            match property_id {
                PROP_WATER_PRODUCER_AMOUNT_PER_STEP => 2.0,
                PROP_WATER_PRODUCER_AMOUNT_MINIMUM => 80.0,
                _ => 100.0,
            }
        );
        assert_eq!(
            read_value(&host, &PropScope::Definition, property_id),
            match property_id {
                PROP_WATER_PRODUCER_AMOUNT_PER_STEP => 2.0,
                PROP_WATER_PRODUCER_AMOUNT_MINIMUM => 80.0,
                _ => 100.0,
            }
        );
    }

    // Compiled hook scales contain exactly the three tower #1 entries with exact ratios.
    let scales = host.active_instance_scales();
    assert_eq!(scales.len(), 3);
    assert!(
        scales
            .iter()
            .all(|scale| scale.uid == 100 && scale.unit_id == 500 && scale.slot == 0)
    );
    assert!(scales.iter().any(|scale| {
        scale.property_id == PROP_WATER_PRODUCER_AMOUNT_PER_STEP
            && scale.bin_id == RESOURCE_ID_WATER_PRODUCTION
            && (scale.ratio - 1.1).abs() < 1e-6
    }));
    assert!(scales.iter().any(|scale| {
        scale.property_id == PROP_WATER_PRODUCER_AMOUNT_MINIMUM
            && scale.bin_id == RESOURCE_ID_WATER_MIN
            && (scale.ratio - 1.1).abs() < 1e-6
    }));
    assert!(scales.iter().any(|scale| {
        scale.property_id == PROP_SC_UNIT_MAINTENANCE_COST
            && scale.bin_id == RESOURCE_ID_EXPENSES_FROM_MAINTENANCE
            && (scale.ratio - 1.15).abs() < 1e-6
    }));

    // A verified detour observation promotes the matching instance property to LiveApplied.
    let reference_1 = BuildingRef::new(CITY_GEN, 0, 1, 100).unwrap();
    record_synthetic_apply_observation(reference_1, PROP_SC_UNIT_MAINTENANCE_COST);
    record_synthetic_apply_observation(reference_1, PROP_WATER_PRODUCER_AMOUNT_MINIMUM);
    record_synthetic_apply_observation(reference_1, PROP_WATER_PRODUCER_AMOUNT_PER_STEP);
    host.poll_building_feed_on_game_thread();
    for property_id in [
        PROP_WATER_PRODUCER_AMOUNT_PER_STEP,
        PROP_WATER_PRODUCER_AMOUNT_MINIMUM,
        PROP_SC_UNIT_MAINTENANCE_COST,
    ] {
        let observation = host
            .read_observation(water_target(), property_id, &scope_1, false)
            .unwrap()
            .unwrap();
        assert_eq!(observation.status, PropApplyStatus::LiveApplied);
        assert!(observation.live);
        assert_eq!(
            host.instance_live_status(INSTANCE_REF_1, property_id),
            Some(PropApplyStatus::LiveApplied)
        );
    }

    // HotReload failure keeps tower #1 overrides and applied status intact.
    let snapshot = host.snapshot_owner_overrides(owner);
    let invalid = set_instance_command(INSTANCE_REF_1, PROP_SC_UNIT_MAINTENANCE_COST, f32::NAN);
    assert!(
        host.replace_owner_script_commands(owner, &[invalid])
            .is_err()
    );
    assert_eq!(
        read_value(&host, &scope_1, PROP_SC_UNIT_MAINTENANCE_COST),
        115.0
    );
    assert_eq!(
        read_value(&host, &scope_2, PROP_SC_UNIT_MAINTENANCE_COST),
        100.0
    );
    assert_eq!(
        host.instance_live_status(INSTANCE_REF_1, PROP_SC_UNIT_MAINTENANCE_COST),
        Some(PropApplyStatus::LiveApplied)
    );
    host.restore_owner_overrides(owner, snapshot).unwrap();
    assert_eq!(
        read_value(&host, &scope_1, PROP_SC_UNIT_MAINTENANCE_COST),
        115.0
    );

    // Clearing owner overrides restores tower #1 to vanilla and empties hook scales.
    host.clear_owner_script_overrides(owner);
    assert_eq!(
        read_value(&host, &scope_1, PROP_SC_UNIT_MAINTENANCE_COST),
        100.0
    );
    assert_eq!(
        read_value(&host, &scope_1, PROP_WATER_PRODUCER_AMOUNT_PER_STEP),
        2.0
    );
    assert_eq!(
        read_value(&host, &scope_2, PROP_SC_UNIT_MAINTENANCE_COST),
        100.0
    );
    assert_eq!(
        read_value(&host, &PropScope::Definition, PROP_SC_UNIT_MAINTENANCE_COST),
        100.0
    );
    assert!(host.active_instance_scales().is_empty());
    assert_eq!(
        host.instance_live_status(INSTANCE_REF_1, PROP_SC_UNIT_MAINTENANCE_COST),
        None
    );
}

#[test]
fn stale_context_not_found_and_auto_purge_semantics() {
    let _guard = TEST_LOCK.lock();
    let (_registry, host) = host_with_towers(CITY_GEN);
    // Malformed and zero-generation references are InstanceNotFound.
    for malformed in ["not-a-ref", "0:0:1:100", "7:0:1"] {
        let error = host
            .read_observation(
                water_target(),
                0x09AE_19D7,
                &PropScope::instance(malformed).unwrap(),
                false,
            )
            .unwrap_err();
        assert!(
            matches!(&error, ScriptError::PropApiError(message) if message.contains("InstanceNotFound")),
            "unexpected error for {malformed}: {error:?}"
        );
    }
    // Different city generation and demolished/unknown live slot are StaleContext.
    for stale in ["8:0:1:100", "7:9:9:999"] {
        let error = host
            .read_observation(
                water_target(),
                0x09AE_19D7,
                &PropScope::instance(stale).unwrap(),
                false,
            )
            .unwrap_err();
        assert!(
            matches!(&error, ScriptError::PropApiError(message) if message.contains("StaleContext")),
            "unexpected error for {stale}: {error:?}"
        );
    }
    // A live ref whose target TGI differs from the requested definition is InstanceNotFound.
    let other_target = Tgi {
        type_id: 0x00B1_B104,
        group: 0x1234_5678,
        instance: 0x9ABC_DEF0,
    };
    let error = host
        .read_observation(
            other_target,
            0x09AE_19D7,
            &PropScope::instance(INSTANCE_REF_1).unwrap(),
            false,
        )
        .unwrap_err();
    assert!(
        matches!(&error, ScriptError::PropApiError(message) if message.contains("InstanceNotFound") && message.contains("target TGI does not match")),
        "unexpected error: {error:?}"
    );
    let mut mismatched = set_instance_command(INSTANCE_REF_1, 0x09AE_19D7, 115.0);
    mismatched.target = other_target;
    let error = host
        .commit_script_commands("author.mismatch", &[mismatched])
        .unwrap_err();
    assert!(error.to_string().contains("InstanceNotFound"));

    // Install a valid tower #1 override.
    let owner = "author.purge";
    host.commit_script_commands(
        owner,
        &[set_instance_command(INSTANCE_REF_1, 0x09AE_19D7, 115.0)],
    )
    .unwrap();
    let scope_1 = PropScope::instance(INSTANCE_REF_1).unwrap();
    assert_eq!(read_value(&host, &scope_1, 0x09AE_19D7), 115.0);
    assert_eq!(host.active_instance_scales().len(), 1);

    // Same city generation but slot reused with a new stamp purges the stale override.
    host.set_synthetic_instances(
        CITY_GEN,
        vec![
            tower_snapshot(CITY_GEN, 0, 2, 102, 502),
            tower_snapshot(CITY_GEN, 1, 1, 101, 501),
        ],
    );
    assert!(host.active_instance_scales().is_empty());
    let error = host
        .read_observation(water_target(), 0x09AE_19D7, &scope_1, false)
        .unwrap_err();
    assert!(
        matches!(&error, ScriptError::PropApiError(message) if message.contains("StaleContext"))
    );
    assert!(
        host.snapshot_owner_overrides(owner)
            .entries
            .values()
            .all(|entry| entry.scope.is_definition())
    );
    let scope_reused = PropScope::instance("7:0:2:102").unwrap();
    assert_eq!(read_value(&host, &scope_reused, 0x09AE_19D7), 100.0);

    // City generation bump purges all instance overrides too.
    host.commit_script_commands(
        owner,
        &[set_instance_command("7:0:2:102", 0x09AE_19D7, 115.0)],
    )
    .unwrap();
    assert_eq!(host.active_instance_scales().len(), 1);
    host.set_synthetic_instances(
        CITY_GEN + 1,
        vec![tower_snapshot(CITY_GEN + 1, 0, 1, 200, 600)],
    );
    assert!(host.active_instance_scales().is_empty());
    assert!(
        host.snapshot_owner_overrides(owner)
            .entries
            .values()
            .all(|entry| entry.scope.is_definition())
    );
    let scope_new_city = PropScope::instance("8:0:1:200").unwrap();
    assert_eq!(read_value(&host, &scope_new_city, 0x09AE_19D7), 100.0);

    // City exit marks the feed inactive; every instance ref is StaleContext.
    host.set_synthetic_instances(0, Vec::new());
    let error = host
        .read_observation(water_target(), 0x09AE_19D7, &scope_new_city, false)
        .unwrap_err();
    assert!(
        matches!(&error, ScriptError::PropApiError(message) if message.contains("StaleContext"))
    );
}

#[test]
fn instance_keys_clear_independently_from_definition_and_other_instances() {
    let _guard = TEST_LOCK.lock();
    let (_registry, host) = host_with_towers(CITY_GEN);
    let owner = "author.keys";
    let property_id = PROP_SC_UNIT_MAINTENANCE_COST;
    host.commit_script_commands(
        owner,
        &[
            set_definition_command(property_id, 120.0),
            set_instance_command(INSTANCE_REF_1, property_id, 115.0),
            set_instance_command(INSTANCE_REF_2, property_id, 118.0),
        ],
    )
    .unwrap();
    let scope_1 = PropScope::instance(INSTANCE_REF_1).unwrap();
    let scope_2 = PropScope::instance(INSTANCE_REF_2).unwrap();
    assert_eq!(
        read_value(&host, &PropScope::Definition, property_id),
        120.0
    );
    assert_eq!(read_value(&host, &scope_1, property_id), 115.0);
    assert_eq!(read_value(&host, &scope_2, property_id), 118.0);
    assert_eq!(host.active_instance_scales().len(), 2);

    // Clearing instance #1 leaves definition and instance #2 untouched.
    host.commit_script_commands(
        owner,
        &[clear_instance_command(INSTANCE_REF_1, property_id)],
    )
    .unwrap();
    assert_eq!(
        read_value(&host, &PropScope::Definition, property_id),
        120.0
    );
    assert_eq!(read_value(&host, &scope_2, property_id), 118.0);
    assert_eq!(read_value(&host, &scope_1, property_id), 120.0);
    assert_eq!(host.active_instance_scales().len(), 1);
    assert_eq!(host.active_instance_scales()[0].uid, 101);

    // Clearing instance #2 leaves definition untouched.
    host.commit_script_commands(
        owner,
        &[clear_instance_command(INSTANCE_REF_2, property_id)],
    )
    .unwrap();
    assert_eq!(
        read_value(&host, &PropScope::Definition, property_id),
        120.0
    );
    assert_eq!(read_value(&host, &scope_2, property_id), 120.0);
    assert!(host.active_instance_scales().is_empty());
}

#[test]
fn later_activated_owner_wins_instance_conflicts() {
    let _guard = TEST_LOCK.lock();
    let (_registry, host) = host_with_towers(CITY_GEN);
    let scope_1 = PropScope::instance(INSTANCE_REF_1).unwrap();
    let property_id = PROP_SC_UNIT_MAINTENANCE_COST;
    host.commit_script_commands(
        "author.first",
        &[set_instance_command(INSTANCE_REF_1, property_id, 115.0)],
    )
    .unwrap();
    host.commit_script_commands(
        "author.second",
        &[set_instance_command(INSTANCE_REF_1, property_id, 125.0)],
    )
    .unwrap();
    assert_eq!(read_value(&host, &scope_1, property_id), 125.0);
    let scales = host.active_instance_scales();
    assert_eq!(scales.len(), 1);
    assert!((scales[0].ratio - 1.25).abs() < 1e-6);

    // Disabling the winning later owner restores the earlier owner's value.
    host.clear_owner_script_overrides("author.second");
    assert_eq!(read_value(&host, &scope_1, property_id), 115.0);
    let scales = host.active_instance_scales();
    assert_eq!(scales.len(), 1);
    assert!((scales[0].ratio - 1.15).abs() < 1e-6);

    host.clear_owner_script_overrides("author.first");
    assert_eq!(read_value(&host, &scope_1, property_id), 100.0);
    assert!(host.active_instance_scales().is_empty());
}
