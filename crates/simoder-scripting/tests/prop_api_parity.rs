//! Luau and QuickJS `simoder.props` typed contract parity, write queueing, atomic apply,
//! inspection, policy enforcement, and alias/scope validation tests.

mod common;

use std::sync::Arc;

use simoder_formats::{
    Key, PropApplyStatus, PropEntryInspection, PropObservation, PropResourceInspection, PropScope,
    PropType, PropValue, Value,
};
use simoder_scripting::{
    AggregateMemoryPool, PropAccessPolicy, PropCommandAction, PropHostAccess, PropertyAlias,
    ScriptDefinition, ScriptError, ScriptVm,
};

use common::{MockPropHost, luau_def, mod_id, sample_tgi};

fn observation(value: PropValue) -> PropObservation {
    PropObservation {
        value,
        vanilla: None,
        live: false,
        observed_at_unix_ms: 1_700_000_000_000,
        generation: 4,
        instances: 1,
        status: PropApplyStatus::Active,
        scope: PropScope::Definition,
    }
}

fn populate_host() -> Arc<MockPropHost> {
    let host = MockPropHost::new();
    let target = sample_tgi();
    host.insert(
        target,
        0x100,
        PropObservation {
            value: PropValue::Scalar(Value::Float(1.25)),
            vanilla: Some(PropValue::Scalar(Value::Float(1.0))),
            live: false,
            observed_at_unix_ms: 1_700_000_000_000,
            generation: 4,
            instances: 1,
            status: PropApplyStatus::Active,
            scope: PropScope::Definition,
        },
    );
    host.insert(
        target,
        0x101,
        observation(PropValue::Scalar(Value::Int32(-7))),
    );
    host.insert(
        target,
        0x102,
        observation(PropValue::Scalar(Value::UInt32(42))),
    );
    host.insert(
        target,
        0x103,
        observation(PropValue::Scalar(Value::Bool(true))),
    );
    host.insert(
        target,
        0x104,
        observation(PropValue::Scalar(Value::String8("hello".into()))),
    );
    host.insert(
        target,
        0x105,
        observation(PropValue::Scalar(Value::Key(Key {
            instance: 1,
            type_id: 2,
            group: 3,
        }))),
    );
    host.insert(
        target,
        0x106,
        observation(PropValue::Scalar(Value::Vector2([1.0, 2.0]))),
    );
    host.insert(
        target,
        0x107,
        observation(PropValue::Scalar(Value::Vector3([1.0, 2.0, 3.0]))),
    );
    host.insert(
        target,
        0x108,
        observation(PropValue::Scalar(Value::Vector4([1.0, 2.0, 3.0, 4.0]))),
    );
    host.insert(
        target,
        0x109,
        observation(PropValue::Scalar(Value::ColorRgb {
            r: 0.25,
            g: 0.5,
            b: 0.75,
        })),
    );
    host.insert(
        target,
        0x10A,
        observation(PropValue::Scalar(Value::ColorRgba {
            r: 0.25,
            g: 0.5,
            b: 0.75,
            a: 1.0,
        })),
    );
    host.insert_inspection(
        target,
        PropResourceInspection {
            target,
            entries: vec![
                PropEntryInspection {
                    hash: 0x100,
                    symbol: None,
                    prop_type: "float".into(),
                    is_array: false,
                    value: PropValue::Scalar(Value::Float(1.25)),
                },
                PropEntryInspection {
                    hash: 0x102,
                    symbol: None,
                    prop_type: "float".into(),
                    is_array: true,
                    value: PropValue::Array {
                        prop_type: PropType::Float,
                        items: vec![Value::Float(1.0), Value::Float(2.0)],
                    },
                },
            ],
        },
    );
    host
}

fn paired_definitions(luau_code: &str, js_code: &str) -> (ScriptDefinition, ScriptDefinition) {
    let mut luau = luau_def("author.prop-parity", luau_code, vec![]);
    luau.property_aliases.insert(
        "count".into(),
        PropertyAlias {
            name: "count".into(),
            property_id: 0x101,
            source: "Test".into(),
            declared_type: Some("int32".into()),
        },
    );
    let mut js = luau.clone();
    js.language = simoder_scripting::ScriptLanguage::JavaScript;
    js.entry = "scripts/main.js".into();
    js.entry_code = js_code.into();
    (luau, js)
}

fn spawn_committed(definition: &ScriptDefinition, host_access: PropHostAccess) -> ScriptVm {
    let pool = AggregateMemoryPool::new();
    let vm = ScriptVm::spawn(
        mod_id(&definition.mod_id, 1),
        definition,
        host_access,
        &pool,
    )
    .unwrap_or_else(|err| panic!("spawn failed: {err:?}"));
    vm.commit().unwrap();
    vm
}

#[test]
fn both_vms_read_all_typed_getters_inspect_and_reject_instance_scope() {
    let luau_code = r#"
        return {
            onEnable = function()
                assert(simoder.hasCapability("game.props.read"))
                assert(simoder.hasCapability("game.props.write"))
                assert(simoder.hasCapability("game.props.float"))
                assert(simoder.hasCapability("game.props.instance"))
                local obs = simoder.props.get("sanitizer", "0x00000100")
                assert(obs.value.kind == "float" and obs.value.value == 1.25)
                assert(obs.vanilla.kind == "float" and obs.vanilla.value == 1.0)
                assert(obs.status == "active" and obs.live == false and obs.historical == true and obs.scope == "definition")
                local f = simoder.props.getFloat("sanitizer", "0x00000100")
                assert(f.value == 1.25 and f.vanilla == 1.0 and f.kind == "float")
                assert(simoder.props.getInt32("sanitizer", "0x00000101").value == -7)
                assert(simoder.props.getUInt32("sanitizer", "0x00000102").value == 42)
                assert(simoder.props.getBool("sanitizer", "0x00000103").value == true)
                assert(simoder.props.getString("sanitizer", "0x00000104").value == "hello")
                local k = simoder.props.getKey("sanitizer", "0x00000105").value
                assert(k.instance == 1 and k.typeId == 2 and k.group == 3)
                local v2 = simoder.props.getVector2("sanitizer", "0x00000106").value
                assert(v2.x == 1 and v2.y == 2)
                local v3 = simoder.props.getVector3("sanitizer", "0x00000107").value
                assert(v3.x == 1 and v3.y == 2 and v3.z == 3)
                local v4 = simoder.props.getVector4("sanitizer", "0x00000108").value
                assert(v4.x == 1 and v4.y == 2 and v4.z == 3 and v4.w == 4)
                local c = simoder.props.getColorRgb("sanitizer", "0x00000109").value
                assert(c.r == 0.25 and c.g == 0.5 and c.b == 0.75)
                local ca = simoder.props.getColorRgba("sanitizer", "0x0000010a").value
                assert(ca.r == 0.25 and ca.g == 0.5 and ca.b == 0.75 and ca.a == 1.0)
                local insp = simoder.props.inspect("sanitizer")
                assert(insp.target == "00B1B104:61EFC000:719436BD")
                assert(#insp.entries == 2)
                assert(insp.entries[1].hash == 0x100 and insp.entries[1].propType == "float" and insp.entries[1].isArray == false)
                assert(insp.entries[2].hash == 0x102 and insp.entries[2].isArray == true and insp.entries[2].value.array == true)
                local ok, err = pcall(function()
                    simoder.props.get("sanitizer", "0x00000100", { scope = "instance", instance = "b1" })
                end)
                assert(not ok)
                assert(tostring(err):find("InstanceNotFound", 1, true) ~= nil, tostring(err))
            end,
        }
    "#;
    let js_code = r#"
        module.exports = {
            onEnable() {
                if (!simoder.hasCapability("game.props.read")) throw new Error("missing read cap");
                if (!simoder.hasCapability("game.props.write")) throw new Error("missing write cap");
                if (!simoder.hasCapability("game.props.float")) throw new Error("missing float cap");
                if (!simoder.hasCapability("game.props.instance")) throw new Error("missing instance cap");
                const obs = simoder.props.get("sanitizer", "0x00000100");
                if (!obs || obs.value.kind !== "float" || obs.value.value !== 1.25) throw new Error("bad get");
                if (!obs.vanilla || obs.vanilla.kind !== "float" || obs.vanilla.value !== 1.0) throw new Error("bad vanilla");
                if (obs.status !== "active" || obs.live !== false || obs.historical !== true || obs.scope !== "definition" || !Object.isFrozen(obs)) throw new Error("bad observation metadata");
                const f = simoder.props.getFloat("sanitizer", "0x00000100");
                if (!f || f.value !== 1.25 || f.vanilla !== 1.0 || f.kind !== "float") throw new Error("bad getFloat");
                if (simoder.props.getInt32("sanitizer", "0x00000101").value !== -7) throw new Error("bad int32");
                if (simoder.props.getUInt32("sanitizer", "0x00000102").value !== 42) throw new Error("bad uint32");
                if (simoder.props.getBool("sanitizer", "0x00000103").value !== true) throw new Error("bad bool");
                if (simoder.props.getString("sanitizer", "0x00000104").value !== "hello") throw new Error("bad string");
                const k = simoder.props.getKey("sanitizer", "0x00000105").value;
                if (k.instance !== 1 || k.typeId !== 2 || k.group !== 3) throw new Error("bad key");
                const v2 = simoder.props.getVector2("sanitizer", "0x00000106").value;
                if (v2.x !== 1 || v2.y !== 2) throw new Error("bad v2");
                const v3 = simoder.props.getVector3("sanitizer", "0x00000107").value;
                if (v3.x !== 1 || v3.y !== 2 || v3.z !== 3) throw new Error("bad v3");
                const v4 = simoder.props.getVector4("sanitizer", "0x00000108").value;
                if (v4.x !== 1 || v4.y !== 2 || v4.z !== 3 || v4.w !== 4) throw new Error("bad v4");
                const c = simoder.props.getColorRgb("sanitizer", "0x00000109").value;
                if (c.r !== 0.25 || c.g !== 0.5 || c.b !== 0.75) throw new Error("bad rgb");
                const ca = simoder.props.getColorRgba("sanitizer", "0x0000010a").value;
                if (ca.r !== 0.25 || ca.g !== 0.5 || ca.b !== 0.75 || ca.a !== 1.0) throw new Error("bad rgba");
                const insp = simoder.props.inspect("sanitizer");
                if (!insp || insp.target !== "00B1B104:61EFC000:719436BD" || insp.entries.length !== 2) throw new Error("bad inspect");
                if (insp.entries[0].hash !== 0x100 || insp.entries[0].propType !== "float" || insp.entries[0].isArray !== false) throw new Error("bad inspection entry 0");
                if (insp.entries[1].hash !== 0x102 || insp.entries[1].isArray !== true || insp.entries[1].value.array !== true) throw new Error("bad inspection entry 1");
                let threw = false;
                try {
                    simoder.props.get("sanitizer", "0x00000100", { scope: "instance", instance: "b1" });
                } catch (e) {
                    threw = String(e).includes("InstanceNotFound");
                }
                if (!threw) throw new Error("malformed instance reference must be rejected");
            },
        };
    "#;
    let (luau_def, js_def) = paired_definitions(luau_code, js_code);
    let luau_vm = spawn_committed(&luau_def, PropHostAccess::attached(populate_host()));
    let js_vm = spawn_committed(&js_def, PropHostAccess::attached(populate_host()));
    assert!(luau_vm.take_patch_commands().is_empty());
    assert!(js_vm.take_patch_commands().is_empty());
}

#[test]
fn both_vms_queue_tagged_and_typed_writes_clear_apply_and_enforce_alias_rules() {
    let luau_code = r#"
        local function expect_error(fn)
            local ok = pcall(fn)
            assert(not ok, "expected error")
        end
        return {
            onEnable = function()
                simoder.props.set("sanitizer", "0x00000100", { kind = "float", value = 2.5 })
                simoder.props.set("sanitizer", "0x00000102", { kind = "float", value = { 1.0, 2.0 }, array = true })
                simoder.props.setFloat("sanitizer", "0x00000100", 3.5)
                simoder.props.setInt32("sanitizer", "0x00000101", 10)
                simoder.props.setUInt32("sanitizer", "0x00000102", 11)
                simoder.props.setBool("sanitizer", "0x00000103", true)
                simoder.props.setString("sanitizer", "0x00000104", "abc")
                simoder.props.setKey("sanitizer", "0x00000105", { instance = 1, typeId = 2, group = 3 })
                simoder.props.setVector2("sanitizer", "0x00000106", { x = 1.0, y = 2.0 })
                simoder.props.setVector3("sanitizer", "0x00000107", { 1.0, 2.0, 3.0 })
                simoder.props.setVector4("sanitizer", "0x00000108", { x = 1.0, y = 2.0, z = 3.0, w = 4.0 })
                simoder.props.setColorRgb("sanitizer", "0x00000109", { r = 0.25, g = 0.5, b = 0.75 })
                simoder.props.setColorRgba("sanitizer", "0x0000010a", { r = 0.25, g = 0.5, b = 0.75, a = 1.0 })
                simoder.props.clearFloat("sanitizer", "0x00000100")
                simoder.props.clear("sanitizer", "0x00000101")
                simoder.props.apply({
                    { op = "set", target = "sanitizer", property = "0x00000101", value = { kind = "int32", value = 5 } },
                    { op = "set", target = "sanitizer", property = "0x00000102", value = { kind = "float", value = { 3.0 }, array = true } },
                    { op = "clear", target = "sanitizer", property = "0x00000103" },
                })
                simoder.props.setInt32("sanitizer", "count", 7)
                expect_error(function() simoder.props.setInt32("sanitizer", "operatingCost", 5) end)
                expect_error(function()
                    simoder.props.apply({
                        { op = "set", target = "sanitizer", property = "0x00000100", value = { kind = "float", value = 1.0 } },
                        { op = "set", target = "sanitizer", property = "0x00000101", value = { kind = "int32", value = "bad" } },
                    })
                end)
            end,
        }
    "#;
    let js_code = r#"
        const mustFail = (fn) => {
            let threw = false;
            try { fn(); } catch (e) { threw = true; }
            if (!threw) throw new Error("expected failure");
        };
        module.exports = {
            onEnable() {
                simoder.props.set("sanitizer", "0x00000100", { kind: "float", value: 2.5 });
                simoder.props.set("sanitizer", "0x00000102", { kind: "float", value: [1.0, 2.0], array: true });
                simoder.props.setFloat("sanitizer", "0x00000100", 3.5);
                simoder.props.setInt32("sanitizer", "0x00000101", 10);
                simoder.props.setUInt32("sanitizer", "0x00000102", 11);
                simoder.props.setBool("sanitizer", "0x00000103", true);
                simoder.props.setString("sanitizer", "0x00000104", "abc");
                simoder.props.setKey("sanitizer", "0x00000105", { instance: 1, typeId: 2, group: 3 });
                simoder.props.setVector2("sanitizer", "0x00000106", { x: 1.0, y: 2.0 });
                simoder.props.setVector3("sanitizer", "0x00000107", [1.0, 2.0, 3.0]);
                simoder.props.setVector4("sanitizer", "0x00000108", { x: 1.0, y: 2.0, z: 3.0, w: 4.0 });
                simoder.props.setColorRgb("sanitizer", "0x00000109", { r: 0.25, g: 0.5, b: 0.75 });
                simoder.props.setColorRgba("sanitizer", "0x0000010a", { r: 0.25, g: 0.5, b: 0.75, a: 1.0 });
                simoder.props.clearFloat("sanitizer", "0x00000100");
                simoder.props.clear("sanitizer", "0x00000101");
                simoder.props.apply([
                    { op: "set", target: "sanitizer", property: "0x00000101", value: { kind: "int32", value: 5 } },
                    { op: "set", target: "sanitizer", property: "0x00000102", value: { kind: "float", value: [3.0], array: true } },
                    { op: "clear", target: "sanitizer", property: "0x00000103" },
                ]);
                simoder.props.setInt32("sanitizer", "count", 7);
                mustFail(() => simoder.props.setInt32("sanitizer", "operatingCost", 5));
                mustFail(() => simoder.props.apply([
                    { op: "set", target: "sanitizer", property: "0x00000100", value: { kind: "float", value: 1.0 } },
                    { op: "set", target: "sanitizer", property: "0x00000101", value: { kind: "int32", value: "bad" } },
                ]));
            },
        };
    "#;
    let (luau_def, js_def) = paired_definitions(luau_code, js_code);
    for definition in [&luau_def, &js_def] {
        let vm = spawn_committed(definition, PropHostAccess::attached(populate_host()));
        let commands = vm.take_patch_commands();
        assert_eq!(commands.len(), 19, "{} command count", definition.mod_id);
        let target = sample_tgi();
        assert!(commands.iter().all(|command| command.target == target));
        let expected_ids = [
            0x100, 0x102, 0x100, 0x101, 0x102, 0x103, 0x104, 0x105, 0x106, 0x107, 0x108, 0x109,
            0x10A, 0x100, 0x101, 0x101, 0x102, 0x103, 0x101,
        ];
        for (command, expected_id) in commands.iter().zip(expected_ids) {
            assert_eq!(command.property_id, expected_id);
        }
        for (index, expected) in [
            (0, PropValue::Scalar(Value::Float(2.5))),
            (
                1,
                PropValue::Array {
                    prop_type: PropType::Float,
                    items: vec![Value::Float(1.0), Value::Float(2.0)],
                },
            ),
            (2, PropValue::Scalar(Value::Float(3.5))),
            (3, PropValue::Scalar(Value::Int32(10))),
            (4, PropValue::Scalar(Value::UInt32(11))),
            (5, PropValue::Scalar(Value::Bool(true))),
            (6, PropValue::Scalar(Value::String8("abc".into()))),
            (
                7,
                PropValue::Scalar(Value::Key(Key {
                    instance: 1,
                    type_id: 2,
                    group: 3,
                })),
            ),
            (8, PropValue::Scalar(Value::Vector2([1.0, 2.0]))),
            (9, PropValue::Scalar(Value::Vector3([1.0, 2.0, 3.0]))),
            (10, PropValue::Scalar(Value::Vector4([1.0, 2.0, 3.0, 4.0]))),
            (
                11,
                PropValue::Scalar(Value::ColorRgb {
                    r: 0.25,
                    g: 0.5,
                    b: 0.75,
                }),
            ),
            (
                12,
                PropValue::Scalar(Value::ColorRgba {
                    r: 0.25,
                    g: 0.5,
                    b: 0.75,
                    a: 1.0,
                }),
            ),
            (15, PropValue::Scalar(Value::Int32(5))),
            (
                16,
                PropValue::Array {
                    prop_type: PropType::Float,
                    items: vec![Value::Float(3.0)],
                },
            ),
            (18, PropValue::Scalar(Value::Int32(7))),
        ] {
            match &commands[index].action {
                PropCommandAction::Set { value, scope } => {
                    assert_eq!(scope, &PropScope::Definition);
                    assert!(
                        value.same_bits(&expected),
                        "{} command {index} value mismatch: {value:?}",
                        definition.mod_id
                    );
                }
                other => panic!("expected Set at {index}, got {other:?}"),
            }
        }
        for index in [13, 14, 17] {
            assert_eq!(
                commands[index].action,
                PropCommandAction::Clear {
                    scope: PropScope::Definition
                }
            );
        }
    }
}

#[test]
fn both_vms_enforce_read_write_policy_and_permission_denied() {
    let luau_code = r#"
        return {
            onEnable = function()
                local can_read = simoder.hasCapability("game.props.read")
                local can_write = simoder.hasCapability("game.props.write")
                if can_read then
                    assert(simoder.props.getFloat("sanitizer", "0x00000100").value == 1.25)
                else
                    local ok, err = pcall(function()
                        simoder.props.getFloat("sanitizer", "0x00000100")
                    end)
                    assert(not ok and tostring(err):find("PermissionDenied", 1, true) ~= nil, tostring(err))
                    local ok_i, err_i = pcall(function() simoder.props.inspect("sanitizer") end)
                    assert(not ok_i and tostring(err_i):find("PermissionDenied", 1, true) ~= nil, tostring(err_i))
                end
                if can_write then
                    simoder.props.setFloat("sanitizer", "0x00000100", 4.5)
                else
                    local ok, err = pcall(function()
                        simoder.props.setFloat("sanitizer", "0x00000100", 4.5)
                    end)
                    assert(not ok and tostring(err):find("PermissionDenied", 1, true) ~= nil, tostring(err))
                end
            end,
        }
    "#;
    let js_code = r#"
        module.exports = {
            onEnable() {
                if (simoder.hasCapability("game.props.read")) {
                    if (simoder.props.getFloat("sanitizer", "0x00000100").value !== 1.25) throw new Error("bad read");
                } else {
                    let threw = false;
                    try { simoder.props.getFloat("sanitizer", "0x00000100"); } catch (e) { threw = String(e).includes("PermissionDenied"); }
                    if (!threw) throw new Error("expected read PermissionDenied");
                    let threwInspect = false;
                    try { simoder.props.inspect("sanitizer"); } catch (e) { threwInspect = String(e).includes("PermissionDenied"); }
                    if (!threwInspect) throw new Error("expected inspect PermissionDenied");
                }
                if (simoder.hasCapability("game.props.write")) {
                    simoder.props.setFloat("sanitizer", "0x00000100", 4.5);
                } else {
                    let threw = false;
                    try { simoder.props.setFloat("sanitizer", "0x00000100", 4.5); } catch (e) { threw = String(e).includes("PermissionDenied"); }
                    if (!threw) throw new Error("expected write PermissionDenied");
                }
            },
        };
    "#;
    let (luau_def, js_def) = paired_definitions(luau_code, js_code);
    for definition in [&luau_def, &js_def] {
        let read_only = spawn_committed(
            definition,
            PropHostAccess::attached_with_policy(populate_host(), PropAccessPolicy::read_only()),
        );
        assert!(read_only.take_patch_commands().is_empty());
        assert!(!read_only.identity().mod_id.is_empty());
        let write_only = spawn_committed(
            definition,
            PropHostAccess::attached_with_policy(populate_host(), PropAccessPolicy::write_only()),
        );
        let commands = write_only.take_patch_commands();
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].action, PropCommandAction::set_float(4.5));
    }
}

#[test]
fn reducer_preserves_signed_zero_and_keeps_scopes_separate() {
    let target = sample_tgi();
    let prior = vec![simoder_scripting::ScriptOverrideEntry {
        target,
        property_id: 1,
        value: PropValue::Scalar(Value::Float(-0.0)),
        scope: PropScope::Definition,
        source: "Luau host API".into(),
        symbol_origin: None,
    }];
    let to_positive_zero = vec![simoder_scripting::ScriptPatchCommand {
        target,
        property_id: 1,
        action: PropCommandAction::set_float(0.0),
        symbol_origin: None,
        default_source: "Luau host API",
    }];
    let reduced = simoder_scripting::reduce_script_patches(&prior, &to_positive_zero).unwrap();
    assert_eq!(reduced.len(), 1);
    match &reduced[0].value {
        PropValue::Scalar(Value::Float(value)) => {
            assert_eq!(value.to_bits(), 0.0_f32.to_bits());
        }
        other => panic!("unexpected {other:?}"),
    }
    let instance_scope = PropScope::instance("7:0:1:100").unwrap();
    let second_scope = PropScope::instance("7:1:1:101").unwrap();
    let scoped = vec![
        simoder_scripting::ScriptPatchCommand {
            target,
            property_id: 1,
            action: PropCommandAction::Set {
                value: PropValue::Scalar(Value::Float(3.0)),
                scope: instance_scope.clone(),
            },
            symbol_origin: None,
            default_source: "Luau host API",
        },
        simoder_scripting::ScriptPatchCommand {
            target,
            property_id: 1,
            action: PropCommandAction::Set {
                value: PropValue::Scalar(Value::Float(4.0)),
                scope: second_scope.clone(),
            },
            symbol_origin: None,
            default_source: "Luau host API",
        },
    ];
    let reduced = simoder_scripting::reduce_script_patches(&prior, &scoped).unwrap();
    assert_eq!(reduced.len(), 3);
    assert!(
        reduced
            .iter()
            .any(|entry| entry.scope == PropScope::Definition)
    );
    assert!(reduced.iter().any(|entry| entry.scope == instance_scope));
    assert!(reduced.iter().any(|entry| entry.scope == second_scope));
    // Clearing instance #1 leaves instance #2 and the definition entry untouched.
    let clear_first = vec![simoder_scripting::ScriptPatchCommand {
        target,
        property_id: 1,
        action: PropCommandAction::Clear {
            scope: instance_scope.clone(),
        },
        symbol_origin: None,
        default_source: "Luau host API",
    }];
    let reduced = simoder_scripting::reduce_script_patches(&reduced, &clear_first).unwrap();
    assert_eq!(reduced.len(), 2);
    assert!(
        reduced
            .iter()
            .any(|entry| entry.scope == PropScope::Definition)
    );
    assert!(reduced.iter().any(|entry| entry.scope == second_scope));
    assert!(!reduced.iter().any(|entry| entry.scope == instance_scope));
    // Malformed instance refs are rejected with InstanceNotFound.
    let malformed = vec![simoder_scripting::ScriptPatchCommand {
        target,
        property_id: 1,
        action: PropCommandAction::Set {
            value: PropValue::Scalar(Value::Float(3.0)),
            scope: PropScope::instance("not-a-building-ref").unwrap(),
        },
        symbol_origin: None,
        default_source: "Luau host API",
    }];
    assert!(matches!(
        simoder_scripting::reduce_script_patches(&prior, &malformed),
        Err(ScriptError::PropApiError(message)) if message.contains("InstanceNotFound")
    ));
    // Non-finite values still fail validation before being stored.
    let nan_cmd = vec![simoder_scripting::ScriptPatchCommand {
        target,
        property_id: 1,
        action: PropCommandAction::set_float(f32::NAN),
        symbol_origin: None,
        default_source: "Luau host API",
    }];
    assert!(matches!(
        simoder_scripting::reduce_script_patches(&prior, &nan_cmd),
        Err(ScriptError::PropApiError(_))
    ));
}
