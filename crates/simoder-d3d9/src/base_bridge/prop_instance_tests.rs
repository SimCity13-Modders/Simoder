//! D20a WaterTower per-instance isolation across `Simoder-Base` Luau `api.props`, QuickJS
//! JavaScript, and compiled TypeScript/TSX `simoder.props`.

use std::collections::BTreeMap;
use std::sync::Arc;

use mlua::Lua;
use parking_lot::Mutex;
use simoder_core::Tgi;
use simoder_formats::{
    BuildingInstanceSnapshot, BuildingRef, PropApplyStatus, PropScope, PropValue, PropertyFile,
    Value as ScValue,
};
use simoder_scripting::{PropCommandAction, PropertyAlias, ScriptPatchCommand};

use super::UiStateHost;
use super::bindings::EngineEventLuauRegistry;
use super::prop_bindings::{build_props_api, set_test_capability};
use crate::prop_host::aliases::ScriptSymbolAliases;
use crate::prop_host::{
    GlobalPropHost, PROP_SC_UNIT_MAINTENANCE_COST, PROP_WATER_PRODUCER_AMOUNT_MINIMUM,
    PROP_WATER_PRODUCER_AMOUNT_PER_STEP, RESOURCE_ID_EXPENSES_FROM_MAINTENANCE,
    RESOURCE_ID_WATER_MIN, RESOURCE_ID_WATER_PRODUCTION, compute_bin_scale_delta,
};
use crate::runtime::IntegratedSimoderRuntime;

pub(super) const WATER_GROUP: u32 = 0x40E0_C000;
pub(super) const WATER_INSTANCE: u32 = 0xBBF2_40B9;
pub(super) const CITY_GEN: u64 = 7;
pub(super) const REF_1: &str = "7:0:1:100";
pub(super) const REF_2: &str = "7:1:1:101";

pub(super) fn water_target() -> Tgi {
    Tgi {
        type_id: 0x00B1_B104,
        group: WATER_GROUP,
        instance: WATER_INSTANCE,
    }
}

pub(super) fn water_base_file() -> PropertyFile {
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

pub(super) fn tower_snapshot(slot: u32, uid: u32, unit_id: u32) -> BuildingInstanceSnapshot {
    BuildingInstanceSnapshot {
        building_ref: BuildingRef::new(CITY_GEN, slot, 1, uid)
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

pub(super) fn host_with_water_towers() -> (Arc<IntegratedSimoderRuntime>, Arc<GlobalPropHost>) {
    let runtime = Arc::new(IntegratedSimoderRuntime::new());
    let host = runtime.prop_host();
    host.set_synthetic_base(water_target(), water_base_file());
    host.set_synthetic_instances(
        CITY_GEN,
        vec![tower_snapshot(0, 100, 500), tower_snapshot(1, 101, 501)],
    );
    (runtime, host)
}

pub(super) fn water_aliases() -> ScriptSymbolAliases {
    let mut properties = BTreeMap::new();
    for (name, property_id) in [
        ("perStep", PROP_WATER_PRODUCER_AMOUNT_PER_STEP),
        ("waterMin", PROP_WATER_PRODUCER_AMOUNT_MINIMUM),
        ("operatingCost", PROP_SC_UNIT_MAINTENANCE_COST),
    ] {
        properties.insert(
            name.to_string(),
            PropertyAlias {
                name: name.to_string(),
                property_id,
                source: "test-fixture".into(),
                declared_type: Some("float".into()),
            },
        );
    }
    ScriptSymbolAliases {
        resources: BTreeMap::from([("water".to_string(), water_target())]),
        properties,
    }
}

pub(super) fn read_float(host: &GlobalPropHost, scope: &PropScope, property_id: u32) -> f32 {
    let observation = host
        .read_observation(water_target(), property_id, scope, false)
        .expect("observation query succeeds")
        .expect("observation present");
    match observation.value {
        PropValue::Scalar(ScValue::Float(value)) => value,
        other => panic!("unexpected value {other:?}"),
    }
}

pub(super) fn assert_host_isolation_and_scales(host: &GlobalPropHost, owner: &str) {
    let scope_1 = PropScope::instance(REF_1).unwrap();
    let scope_2 = PropScope::instance(REF_2).unwrap();
    for (property_id, overridden, vanilla, ratio) in [
        (PROP_WATER_PRODUCER_AMOUNT_PER_STEP, 2.2, 2.0, 1.1),
        (PROP_WATER_PRODUCER_AMOUNT_MINIMUM, 88.0, 80.0, 1.1),
        (PROP_SC_UNIT_MAINTENANCE_COST, 115.0, 100.0, 1.15),
    ] {
        assert_eq!(read_float(host, &scope_1, property_id), overridden);
        assert_eq!(read_float(host, &scope_2, property_id), vanilla);
        assert_eq!(
            read_float(host, &PropScope::Definition, property_id),
            vanilla
        );
        let observation = host
            .read_observation(water_target(), property_id, &scope_1, false)
            .unwrap()
            .unwrap();
        assert_eq!(observation.status, PropApplyStatus::LivePending);
        let _ = ratio;
    }
    let scales = host.active_instance_scales();
    assert_eq!(scales.len(), 3);
    assert!(
        scales
            .iter()
            .all(|scale| scale.uid == 100 && scale.unit_id == 500)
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

    // Exact delta math for the D20a WaterTower overrides.
    assert_eq!(compute_bin_scale_delta(0, 100, 1_000, 1.15), Some(15));
    assert_eq!(compute_bin_scale_delta(0, 80, 1_000, 1.10), Some(8));
    assert_eq!(compute_bin_scale_delta(0, 20, 1_000, 1.10), Some(2));

    // HotReload failure preserves the committed overrides.
    let snapshot = host.snapshot_owner_overrides(owner);
    let invalid = ScriptPatchCommand {
        target: water_target(),
        property_id: PROP_SC_UNIT_MAINTENANCE_COST,
        action: PropCommandAction::Set {
            value: PropValue::Scalar(ScValue::Float(f32::NAN)),
            scope: scope_1.clone(),
        },
        symbol_origin: None,
        default_source: "JS simoder.props API",
    };
    assert!(
        host.replace_owner_script_commands(owner, &[invalid])
            .is_err()
    );
    assert_eq!(
        read_float(host, &scope_1, PROP_SC_UNIT_MAINTENANCE_COST),
        115.0
    );
    assert_eq!(
        read_float(host, &scope_2, PROP_SC_UNIT_MAINTENANCE_COST),
        100.0
    );
    host.restore_owner_overrides(owner, snapshot).unwrap();
    assert_eq!(
        read_float(host, &scope_1, PROP_SC_UNIT_MAINTENANCE_COST),
        115.0
    );
    assert_eq!(host.active_instance_scales().len(), 3);

    // Disable clears this owner's overrides and restores tower #1 to vanilla.
    host.clear_owner_script_overrides(owner);
    assert_eq!(
        read_float(host, &scope_1, PROP_WATER_PRODUCER_AMOUNT_PER_STEP),
        2.0
    );
    assert_eq!(
        read_float(host, &scope_1, PROP_WATER_PRODUCER_AMOUNT_MINIMUM),
        80.0
    );
    assert_eq!(
        read_float(host, &scope_1, PROP_SC_UNIT_MAINTENANCE_COST),
        100.0
    );
    assert_eq!(
        read_float(host, &scope_2, PROP_SC_UNIT_MAINTENANCE_COST),
        100.0
    );
    assert!(host.active_instance_scales().is_empty());
}

#[test]
fn luau_base_api_water_tower_two_instance_isolation_hot_reload_and_disable() {
    let (runtime, host) = host_with_water_towers();
    let mod_id = "author.water-luau";
    set_test_capability(mod_id, true, true);
    let lua = Lua::new();
    let admission = Arc::new(EngineEventLuauRegistry::new());
    admission.begin(mod_id, 1).unwrap();
    let table = build_props_api(
        &lua,
        &super::EngineOwner::Mod(mod_id.to_string(), 1),
        Arc::clone(&admission),
        Arc::clone(&host),
        runtime.clone() as Arc<dyn UiStateHost>,
        &water_aliases(),
        Arc::new(Mutex::new(None)),
    )
    .unwrap();
    lua.globals().set("props", table).unwrap();
    let applied: bool = lua
        .load(
            r#"
            local list = props.instances()
            assert(#list == 2, "count")
            assert(list[1].buildingRef == "7:0:1:100" and list[2].buildingRef == "7:1:1:101", "refs")
            assert(list[1].unitId == 500 and list[1].uid == 100 and list[1].entryIndex == 7, "ids")
            assert(list[1].target == "00B1B104:40E0C000:BBF240B9", "target")
            assert(list[1].position.x == 10.0 and list[1].mapUv.y == 0.5, "pos")
            assert(table.isfrozen(list) and table.isfrozen(list[1]), "frozen")
            local caps = props.capabilities()
            assert(caps.read and caps.write and caps.scope.definition and caps.scope.instance, "caps")
            local ref1, ref2 = list[1].buildingRef, list[2].buildingRef
            local ok, err = props.setFloat("water", "perStep", 2.2, { scope = "instance", instance = ref1 })
            assert(ok == true and err == nil, "set perStep: " .. tostring(err))
            local ok2, err2 = props.setFloat("water", "waterMin", 88.0, { scope = "instance", instance = ref1 })
            assert(ok2 == true and err2 == nil, "set waterMin: " .. tostring(err2))
            local ok3, err3 = props.setFloat("water", "operatingCost", 115.0, { scope = "instance", instance = ref1 })
            assert(ok3 == true and err3 == nil, "set cost: " .. tostring(err3))
            local r1_per_step = props.getFloat("water", "perStep", { scope = "instance", instance = ref1 }).value
            assert(math.abs(r1_per_step - 2.2) < 1e-6, "r1 perStep: " .. tostring(r1_per_step))
            assert(props.getFloat("water", "waterMin", { scope = "instance", instance = ref1 }).value == 88.0, "r1 waterMin")
            assert(props.getFloat("water", "operatingCost", { scope = "instance", instance = ref1 }).value == 115.0, "r1 cost")
            assert(props.getFloat("water", "perStep", { instance = ref2 }).value == 2.0, "r2 perStep")
            assert(props.getFloat("water", "waterMin", { instance = ref2 }).value == 80.0, "r2 waterMin")
            assert(props.getFloat("water", "operatingCost", { instance = ref2 }).value == 100.0, "r2 cost")
            assert(props.getFloat("water", "perStep").value == 2.0, "def perStep")
            assert(props.getFloat("water", "waterMin").value == 80.0, "def waterMin")
            assert(props.getFloat("water", "operatingCost").value == 100.0, "def cost")
            local stale_val, stale_err = props.getFloat("water", "perStep", { scope = "instance", instance = "8:0:1:100" })
            assert(stale_val == nil and type(stale_err) == "string" and stale_err:find("StaleContext", 1, true) ~= nil, tostring(stale_err))
            local missing_val, missing_err = props.getFloat("water", "perStep", { scope = "instance", instance = "not-a-ref" })
            assert(missing_val == nil and type(missing_err) == "string" and missing_err:find("InstanceNotFound", 1, true) ~= nil, tostring(missing_err))
            return true
            "#,
        )
        .eval()
        .unwrap();
    assert!(applied);
    assert_host_isolation_and_scales(&host, mod_id);

    let vanilla_after_disable: bool = lua
        .load(
            r#"
            local list = props.instances()
            local ref1, ref2 = list[1].buildingRef, list[2].buildingRef
            return props.getFloat("water", "perStep", { instance = ref1 }).value == 2.0
                and props.getFloat("water", "waterMin", { instance = ref1 }).value == 80.0
                and props.getFloat("water", "operatingCost", { instance = ref1 }).value == 100.0
                and props.getFloat("water", "perStep", { instance = ref2 }).value == 2.0
                and props.getFloat("water", "operatingCost").value == 100.0
            "#,
        )
        .eval()
        .unwrap();
    assert!(vanilla_after_disable);
}

#[test]
fn base_props_draft_stages_publishes_and_rolls_back_instance_commands() {
    use super::ModReloadDraft;
    let (runtime, draft_host) = host_with_water_towers();
    let mod_id = "author.water-draft";
    set_test_capability(mod_id, true, true);
    let draft = Arc::new(Mutex::new(Some(ModReloadDraft::new(mod_id, 1))));
    let lua = Lua::new();
    let admission = Arc::new(EngineEventLuauRegistry::new());
    admission.begin(mod_id, 1).unwrap();
    let table = build_props_api(
        &lua,
        &super::EngineOwner::Mod(mod_id.to_string(), 1),
        Arc::clone(&admission),
        Arc::clone(&draft_host),
        runtime.clone() as Arc<dyn UiStateHost>,
        &water_aliases(),
        Arc::clone(&draft),
    )
    .unwrap();
    lua.globals().set("props", table).unwrap();
    let staged: bool = lua
            .load(
                r#"
                local ref = props.instances()[1].buildingRef
                local ok, err = props.setFloat("water", "operatingCost", 115.0, { scope = "instance", instance = ref })
                return ok == true and err == nil
                "#,
            )
            .eval()
            .unwrap();
    assert!(staged);
    assert_eq!(draft.lock().as_ref().unwrap().prop_commands.len(), 1);
    let scope_1 = PropScope::instance(REF_1).unwrap();
    assert_eq!(
        read_float(&draft_host, &scope_1, PROP_SC_UNIT_MAINTENANCE_COST),
        100.0
    );
    let published = draft.lock().take().unwrap();
    runtime.publish_mod_reload(published).unwrap();
    assert_eq!(
        read_float(&draft_host, &scope_1, PROP_SC_UNIT_MAINTENANCE_COST),
        115.0
    );
    assert_eq!(draft_host.active_instance_scales().len(), 1);

    // A failing reload draft keeps the committed instance override atomic.
    let mut failing = ModReloadDraft::new(mod_id, 0);
    failing.prop_commands.push(ScriptPatchCommand {
        target: water_target(),
        property_id: PROP_SC_UNIT_MAINTENANCE_COST,
        action: PropCommandAction::Set {
            value: PropValue::Scalar(ScValue::Float(99.0)),
            scope: scope_1.clone(),
        },
        symbol_origin: None,
        default_source: "Luau host API",
    });
    assert!(
        <IntegratedSimoderRuntime as UiStateHost>::publish_mod_reload(runtime.as_ref(), failing)
            .is_err()
    );
    assert_eq!(
        read_float(&draft_host, &scope_1, PROP_SC_UNIT_MAINTENANCE_COST),
        115.0
    );
    // Empty successful replacement disables the instance override.
    runtime
        .publish_mod_reload(ModReloadDraft::new(mod_id, 1))
        .unwrap();
    assert_eq!(
        read_float(&draft_host, &scope_1, PROP_SC_UNIT_MAINTENANCE_COST),
        100.0
    );
    assert!(draft_host.active_instance_scales().is_empty());
}
