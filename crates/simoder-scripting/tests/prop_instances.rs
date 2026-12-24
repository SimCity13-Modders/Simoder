//! Luau and QuickJS `simoder.props.instances()` parity, frozen copies, and read-policy gating.

mod common;

use std::sync::Arc;

use simoder_core::Tgi;
use simoder_formats::BuildingInstanceSnapshot;
use simoder_scripting::{
    AggregateMemoryPool, PropAccessPolicy, PropHostAccess, ScriptDefinition, ScriptVm,
};

use common::{MockPropHost, js_def, luau_def, mod_id};

fn target() -> Tgi {
    Tgi {
        type_id: 0x00B1_B104,
        group: 0x40E0_C000,
        instance: 0xBBF2_40B9,
    }
}

fn snapshots() -> Vec<BuildingInstanceSnapshot> {
    vec![
        BuildingInstanceSnapshot {
            building_ref: "7:0:1:100".into(),
            unit_id: 11,
            uid: 100,
            entry_index: 3,
            target: target(),
            target_symbol: None,
            position: [1.5, 2.5, 3.5],
            map_uv: [0.25, 0.75],
        },
        BuildingInstanceSnapshot {
            building_ref: "7:1:1:101".into(),
            unit_id: 12,
            uid: 101,
            entry_index: 3,
            target: target(),
            target_symbol: None,
            position: [4.0, 5.0, 6.0],
            map_uv: [0.5, 0.5],
        },
    ]
}

fn spawn(definition: &ScriptDefinition, access: PropHostAccess) -> ScriptVm {
    let pool = AggregateMemoryPool::new();
    let vm = ScriptVm::spawn(mod_id(&definition.mod_id, 1), definition, access, &pool).unwrap();
    vm.commit().unwrap();
    vm
}

#[test]
fn both_vms_list_frozen_instance_snapshots_with_parity_shape() {
    let luau_code = r#"
        return {
            onEnable = function()
                assert(simoder.hasCapability("game.props.instance"))
                local list = simoder.props.instances()
                assert(#list == 2)
                local first = list[1]
                assert(first.buildingRef == "7:0:1:100")
                assert(first.unitId == 11 and first.uid == 100 and first.entryIndex == 3)
                assert(first.target == "00B1B104:40E0C000:BBF240B9")
                assert(first.position.x == 1.5 and first.position.y == 2.5 and first.position.z == 3.5)
                assert(first.mapUv.x == 0.25 and first.mapUv.y == 0.75)
                assert(list[2].buildingRef == "7:1:1:101" and list[2].position.z == 6.0)
                assert(table.isfrozen(list))
                assert(table.isfrozen(first))
                local ok, err = pcall(function() list[1] = nil end)
                assert(not ok)
                local ok_ui, err_ui = pcall(function()
                    simoder.props.instances = function() return {} end
                end)
                assert(not ok_ui or #simoder.props.instances() == 2)
            end,
        }
    "#;
    let js_code = r#"
        module.exports = {
            onEnable() {
                if (!simoder.hasCapability("game.props.instance")) throw new Error("missing instance cap");
                const list = simoder.props.instances();
                if (list.length !== 2) throw new Error("bad length");
                const first = list[0];
                if (first.buildingRef !== "7:0:1:100") throw new Error("bad ref");
                if (first.unitId !== 11 || first.uid !== 100 || first.entryIndex !== 3) throw new Error("bad ids");
                if (first.target !== "00B1B104:40E0C000:BBF240B9") throw new Error("bad target");
                if (first.position.x !== 1.5 || first.position.y !== 2.5 || first.position.z !== 3.5) throw new Error("bad position");
                if (first.mapUv.x !== 0.25 || first.mapUv.y !== 0.75) throw new Error("bad mapUv");
                if (list[1].buildingRef !== "7:1:1:101" || list[1].position.z !== 6.0) throw new Error("bad second");
                if (!Object.isFrozen(list)) throw new Error("list not frozen");
                if (!Object.isFrozen(first)) throw new Error("first not frozen");
                if (!Object.isFrozen(first.position)) throw new Error("position not frozen");
                if (!Object.isFrozen(first.mapUv)) throw new Error("mapUv not frozen");
                if (list.length !== 2) throw new Error("not a copied array");
            },
        };
    "#;
    let luau = luau_def("author.instances-luau", luau_code, vec![]);
    let js = js_def("author.instances-js", js_code, vec![]);
    for definition in [&luau, &js] {
        let host = MockPropHost::new();
        host.set_instances(snapshots());
        let vm = spawn(definition, PropHostAccess::attached(host));
        assert!(vm.take_patch_commands().is_empty());
    }
}

#[test]
fn instances_require_props_read_and_reject_detached_or_preparation_hosts() {
    let luau_code = r#"
        return {
            onEnable = function()
                if simoder.hasCapability("game.props.read") then
                    local list = simoder.props.instances()
                    assert(#list == 2)
                else
                    local ok, err = pcall(function() return simoder.props.instances() end)
                    assert(not ok and tostring(err):find("PermissionDenied", 1, true) ~= nil, tostring(err))
                end
            end,
        }
    "#;
    let js_code = r#"
        module.exports = {
            onEnable() {
                if (simoder.hasCapability("game.props.read")) {
                    if (simoder.props.instances().length !== 2) throw new Error("bad instances");
                } else {
                    let threw = false;
                    try { simoder.props.instances(); } catch (e) { threw = String(e).includes("PermissionDenied"); }
                    if (!threw) throw new Error("expected PermissionDenied");
                }
            },
        };
    "#;
    let luau = luau_def("author.instances-policy-luau", luau_code, vec![]);
    let js = js_def("author.instances-policy-js", js_code, vec![]);
    for definition in [&luau, &js] {
        let host: Arc<MockPropHost> = MockPropHost::new();
        host.set_instances(snapshots());
        let observer: Arc<dyn simoder_scripting::PropObserver> = host;
        let write_only = spawn(
            definition,
            PropHostAccess::attached_with_policy(observer, PropAccessPolicy::write_only()),
        );
        assert!(write_only.take_patch_commands().is_empty());
    }

    let probe = r#"
        return {
            onEnable = function()
                assert(not simoder.hasCapability("game.props.instance"))
                local ok, err = pcall(function() return simoder.props.instances() end)
                assert(not ok and tostring(err):find("PropUnavailable", 1, true) ~= nil, tostring(err))
            end,
        }
    "#;
    let definition = luau_def("author.instances-detached", probe, vec![]);
    let vm = spawn(&definition, PropHostAccess::Preparation);
    assert!(vm.take_patch_commands().is_empty());
    let definition = luau_def("author.instances-detached-2", probe, vec![]);
    let vm = spawn(&definition, PropHostAccess::Detached);
    assert!(vm.take_patch_commands().is_empty());
}
