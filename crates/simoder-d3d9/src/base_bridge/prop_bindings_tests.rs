//! Tests for the `Simoder-Base` `api.props` capability, HotReload drafts/rollback, and
//! end-to-end multi-language parity over the shared `GlobalPropHost`.

use std::collections::BTreeMap;
use std::fs;
use std::sync::Arc;

use mlua::Lua;
use parking_lot::Mutex;
use simoder_core::Tgi;
use simoder_formats::{Kind, PropValue, PropertyFile, Value as ScValue};
use simoder_mods::{PatchRegistry, UiPatchDescriptor, UiPatchEvent, UiViewObservation};
use simoder_scripting::{
    AggregateMemoryPool, ModIdentity, PropAccessPolicy, PropHostAccess, PropertyAlias, ScriptVm,
    VmGeneration,
};

use super::bindings::EngineEventLuauRegistry;
use super::prop_bindings::{begin_mod_disable, build_props_api, set_test_capability};
use super::{BaseRuntimeHost, ModReloadDraft, RuntimeOnlyModsBackend, UiStateHost};
use crate::prop_host::GlobalPropHost;
use crate::prop_host::aliases::ScriptSymbolAliases;
use crate::runtime::IntegratedSimoderRuntime;

const TARGET_INSTANCE: u32 = 0x7194_36BD;
const GROUP: u32 = 0x61EF_C000;

fn target() -> Tgi {
    Tgi {
        type_id: 0x00B1_B104,
        group: GROUP,
        instance: TARGET_INSTANCE,
    }
}

fn base_file() -> PropertyFile {
    let values = vec![
        PropValue::Scalar(ScValue::Float(1.0))
            .to_sc_property(0x100, None)
            .unwrap(),
        PropValue::Scalar(ScValue::Int32(7))
            .to_sc_property(0x101, None)
            .unwrap(),
        PropValue::Scalar(ScValue::Vector3([1.0, 2.0, 3.0]))
            .to_sc_property(0x102, None)
            .unwrap(),
    ];
    PropertyFile {
        claimed_count: values.len() as u32,
        values,
    }
}

fn host_with_base() -> (Arc<IntegratedSimoderRuntime>, Arc<GlobalPropHost>) {
    let runtime = Arc::new(IntegratedSimoderRuntime::new());
    let host = runtime.prop_host();
    host.set_synthetic_base(target(), base_file());
    (runtime, host)
}

fn aliases() -> ScriptSymbolAliases {
    let mut properties = BTreeMap::new();
    for (name, property_id, kind) in [
        ("cost", 0x100, "float"),
        ("count", 0x101, "int32"),
        ("location", 0x102, "vector3"),
    ] {
        properties.insert(
            name.to_string(),
            PropertyAlias {
                name: name.to_string(),
                property_id,
                source: "test-fixture".into(),
                declared_type: Some(kind.into()),
            },
        );
    }
    ScriptSymbolAliases {
        resources: BTreeMap::from([("unit".to_string(), target())]),
        properties,
    }
}

fn expose_api(
    lua: &Lua,
    mod_id: &str,
    generation: u64,
    host: &Arc<GlobalPropHost>,
    runtime: Arc<dyn UiStateHost>,
    draft: super::ReloadDraftSlot,
) -> Arc<EngineEventLuauRegistry> {
    let admission = Arc::new(EngineEventLuauRegistry::new());
    admission.begin(mod_id, generation).unwrap();
    let owner = super::EngineOwner::Mod(mod_id.to_string(), generation);
    let table = build_props_api(
        lua,
        &owner,
        Arc::clone(&admission),
        Arc::clone(host),
        runtime,
        &aliases(),
        draft,
    )
    .unwrap();
    lua.globals().set("props", table).unwrap();
    admission
}

fn base_scripts() -> BTreeMap<String, String> {
    BTreeMap::from([(
        "init".to_string(),
        r#"
local function service()
    return {
        forMod = function()
            return {
                export = function() return true end,
                get = function() return nil end,
            }
        end,
        get = function() return nil end,
        export = function() return true end,
        beginReload = function() return function() end end,
        revokeMod = function() end,
        stageReloadPatches = function() end,
    }
end
return {
    onEnable = function() end,
    onDisable = function() end,
    services = {
        ["ui-manager"] = service(),
        ["window-manager"] = service(),
        ["mod-interfaces"] = service(),
        ["dev-tools"] = service(),
        ["i18n"] = service(),
        ["keybind-dispatcher"] = {
            register = function() end,
            dispatch = function() return false end,
            beginReload = function() return function() end end,
            revokeMod = function() end,
        },
        ["mods-ui"] = {
            tick = function() end,
            refresh = function() end,
            requestConsent = function() return nil, "unavailable" end,
            consentStatus = function() return nil end,
            revokeConsents = function() end,
        },
    },
}
"#
        .to_string(),
    )])
}

fn start_base_host(runtime: &Arc<IntegratedSimoderRuntime>) -> BaseRuntimeHost {
    let runtime_dyn: Arc<dyn UiStateHost> = runtime.clone();
    let backend = Arc::new(RuntimeOnlyModsBackend::new(runtime.clone()));
    BaseRuntimeHost::start_from_script_map(base_scripts(), runtime_dyn, backend).unwrap()
}

#[test]
fn api_props_capabilities_permission_gating_and_frozen_surface() {
    let (runtime, real_host) = host_with_base();
    let mod_id = "test.props.gate";
    let lua = Lua::new();
    let _admission = expose_api(
        &lua,
        mod_id,
        1,
        &real_host,
        runtime.clone() as Arc<dyn UiStateHost>,
        Arc::new(Mutex::new(None)),
    );
    set_test_capability(mod_id, false, false);
    let denied: bool = lua
        .load(
            r#"
            assert(props.version == 1 and table.isfrozen(props))
            local names = {
                "get","inspect","set","clear","apply","capabilities","instances",
                "getFloat","setFloat","clearFloat","getInt32","setInt32","getUInt32","setUInt32",
                "getBool","setBool","getString","setString","getKey","setKey",
                "getVector2","setVector2","getVector3","setVector3","getVector4","setVector4",
                "getColorRgb","setColorRgb","getColorRgba","setColorRgba",
            }
            for _, name in ipairs(names) do assert(type(props[name]) == "function", name) end
            local caps = props.capabilities()
            assert(caps.read == false and caps.write == false)
            assert(caps.scope.definition == true and caps.scope.instance == true)
            local g, ge = props.getFloat("unit", "cost")
            local s, se = props.setFloat("unit", "cost", 2.0)
            local i, ie = props.inspect("unit")
            local a, ae = props.apply({})
            local inst, inste = props.instances()
            assert(g == nil and type(ge) == "string" and ge:find("PermissionDenied", 1, true) ~= nil, "get: " .. tostring(g) .. " / " .. tostring(ge))
            assert(s == nil and type(se) == "string" and se:find("PermissionDenied", 1, true) ~= nil, "set: " .. tostring(s) .. " / " .. tostring(se))
            assert(i == nil and type(ie) == "string" and ie:find("PermissionDenied", 1, true) ~= nil, "inspect: " .. tostring(i) .. " / " .. tostring(ie))
            assert(a == nil and type(ae) == "string" and ae:find("PermissionDenied", 1, true) ~= nil, "apply: " .. tostring(a) .. " / " .. tostring(ae))
            assert(inst == nil and type(inste) == "string" and inste:find("PermissionDenied", 1, true) ~= nil, "instances: " .. tostring(inst) .. " / " .. tostring(inste))
            return true
            "#,
        )
        .eval()
        .unwrap();
    assert!(denied);
    set_test_capability(mod_id, true, false);
    let read_ok_write_denied: bool = lua
        .load(
            r#"
            local obs, err = props.getFloat("unit", "cost")
            assert(obs.value == 1.0 and obs.vanilla == 1.0 and err == nil)
            local s, se = props.setFloat("unit", "cost", 2.0)
            local caps = props.capabilities()
            return caps.read == true and caps.write == false and s == nil
                and type(se) == "string" and se:find("PermissionDenied", 1, true) ~= nil
            "#,
        )
        .eval()
        .unwrap();
    assert!(read_ok_write_denied);
    set_test_capability(mod_id, false, true);
    let write_only: bool = lua
        .load(
            r#"
            local g, ge = props.getFloat("unit", "cost")
            local s, se = props.setFloat("unit", "cost", 2.0)
            local caps = props.capabilities()
            return g == nil and ge:find("PermissionDenied", 1, true) ~= nil
                and s == true and se == nil and caps.read == false and caps.write == true
            "#,
        )
        .eval()
        .unwrap();
    assert!(write_only);
    set_test_capability(mod_id, true, true);
    let applied: bool = lua
        .load(
            r#"
            local s, se = props.setFloat("unit", "cost", 2.5)
            assert(s == true and se == nil)
            local obs = props.getFloat("unit", "cost")
            assert(obs.value == 2.5 and obs.vanilla == 1.0 and obs.status == "livePending")
            local v, ve = props.setInt32("unit", "count", 11)
            assert(v == true and ve == nil)
            local bad, be = props.apply({
                { op = "set", target = "unit", property = "count", value = { kind = "int32", value = 12 } },
                { op = "set", target = "unit", property = "count", value = { kind = "int32", value = "bad" } },
            })
            assert(bad == nil and type(be) == "string")
            local cleared, ce = props.clearFloat("unit", "cost")
            return cleared == true and ce == nil
            "#,
        )
        .eval()
        .unwrap();
    assert!(applied);
    assert_eq!(
        real_host
            .read_observation(
                target(),
                0x100,
                &simoder_formats::PropScope::Definition,
                false
            )
            .unwrap()
            .unwrap()
            .value,
        PropValue::Scalar(ScValue::Float(1.0))
    );
    assert_eq!(
        real_host
            .read_observation(
                target(),
                0x101,
                &simoder_formats::PropScope::Definition,
                false
            )
            .unwrap()
            .unwrap()
            .value,
        PropValue::Scalar(ScValue::Int32(11))
    );
}

#[test]
fn api_props_stale_generation_disable_guard_and_draft_staging() {
    let (runtime, host) = host_with_base();
    let mod_id = "test.props.stale";
    set_test_capability(mod_id, true, true);
    let lua = Lua::new();
    let admission = expose_api(
        &lua,
        mod_id,
        1,
        &host,
        runtime.clone() as Arc<dyn UiStateHost>,
        Arc::new(Mutex::new(None)),
    );
    let ok: bool = lua
        .load(r#"local v, e = props.setFloat("unit", "cost", 2.0); return v == true and e == nil"#)
        .eval()
        .unwrap();
    assert!(ok);
    admission.finish(mod_id, 1, false);
    let stale: bool = lua
        .load(
            r#"local v, e = props.getFloat("unit", "cost"); return v == nil and type(e) == "string" and e:find("StaleContext", 1, true) ~= nil"#,
        )
        .eval()
        .unwrap();
    assert!(stale);

    let disable_id = "test.props.disable";
    set_test_capability(disable_id, true, true);
    let lua = Lua::new();
    let _admission = expose_api(
        &lua,
        disable_id,
        1,
        &host,
        runtime.clone() as Arc<dyn UiStateHost>,
        Arc::new(Mutex::new(None)),
    );
    let guard = begin_mod_disable(disable_id, 1);
    let blocked: bool = lua
        .load(
            r#"
            local v, e = props.setFloat("unit", "cost", 3.0)
            local obs = props.getFloat("unit", "cost")
            return v == nil and type(e) == "string" and e:find("NotReady", 1, true) ~= nil and obs ~= nil
            "#,
        )
        .eval()
        .unwrap();
    assert!(blocked);
    drop(guard);
    let allowed: bool = lua
        .load(r#"local v, e = props.setFloat("unit", "cost", 3.0); return v == true and e == nil"#)
        .eval()
        .unwrap();
    assert!(allowed);

    let draft_id = "test.props.draft";
    set_test_capability(draft_id, true, true);
    let draft_host = Arc::new(GlobalPropHost::new(Arc::new(PatchRegistry::new())));
    draft_host.set_synthetic_base(target(), base_file());
    let draft = Arc::new(Mutex::new(Some(ModReloadDraft::new(draft_id, 2))));
    let lua = Lua::new();
    let _admission = expose_api(
        &lua,
        draft_id,
        2,
        &draft_host,
        runtime.clone() as Arc<dyn UiStateHost>,
        Arc::clone(&draft),
    );
    let staged: bool = lua
        .load(
            r#"
            assert(props.setFloat("unit", "cost", 4.0) == true)
            assert(props.apply({
                { op = "set", target = "unit", property = "count", value = { kind = "int32", value = 9 } },
                { op = "clear", target = "unit", property = "count" },
            }) == true)
            return true
            "#,
        )
        .eval()
        .unwrap();
    assert!(staged);
    assert_eq!(draft.lock().as_ref().unwrap().prop_commands.len(), 3);
    assert_eq!(draft_host.patch_registry().generation(), 0);
    assert_eq!(
        draft_host
            .read_observation(
                target(),
                0x100,
                &simoder_formats::PropScope::Definition,
                false
            )
            .unwrap()
            .unwrap()
            .value,
        PropValue::Scalar(ScValue::Float(1.0))
    );
}

#[test]
fn staged_prop_commands_enforce_2048_batch_limit_across_single_sets() {
    let (runtime, host) = host_with_base();
    let mod_id = "test.props.stage-limit";
    set_test_capability(mod_id, true, true);
    let draft = Arc::new(Mutex::new(Some(ModReloadDraft::new(mod_id, 2))));
    let lua = Lua::new();
    let _admission = expose_api(
        &lua,
        mod_id,
        2,
        &host,
        runtime.clone() as Arc<dyn UiStateHost>,
        Arc::clone(&draft),
    );
    // Simulate 2049 single `api.props.set(...)` calls staged by one `onEnable` callback.
    let overflow: String = lua
        .load(
            r#"
            for i = 1, 2049 do
                local ok, err = props.set("unit", "cost", { kind = "float", value = i })
                if i <= 2048 then
                    assert(ok == true and err == nil, "staging failed early at " .. i .. ": " .. tostring(err))
                else
                    assert(ok == nil and type(err) == "string", "2049th command must fail")
                    return err
                end
            end
            return "missing BatchLimitExceeded failure"
            "#,
        )
        .eval()
        .unwrap();
    assert!(overflow.contains("BatchLimitExceeded"), "{overflow}");
    assert_eq!(draft.lock().as_ref().unwrap().prop_commands.len(), 2048);
    assert_eq!(host.patch_registry().generation(), 0);
}

struct InjectedPolicyHost {
    policy: PropAccessPolicy,
}

impl UiStateHost for InjectedPolicyHost {
    fn get_ui_observation(&self) -> UiViewObservation {
        UiViewObservation::default()
    }

    fn commit_composed_ui_patches(
        &self,
        _revision_hint: u64,
        _patches: Vec<UiPatchDescriptor>,
    ) -> Result<u64, String> {
        Ok(0)
    }

    fn drain_ui_events(&self) -> Vec<UiPatchEvent> {
        Vec::new()
    }

    fn prop_access_policy_for_mod(&self, _mod_id: &str) -> PropAccessPolicy {
        self.policy
    }
}

#[test]
fn injected_ui_state_host_policy_is_honored_without_test_capability_override() {
    let (_runtime, host) = host_with_base();
    let mod_id = "test.props.injected-policy";
    let lua = Lua::new();
    let injected: Arc<dyn UiStateHost> = Arc::new(InjectedPolicyHost {
        policy: PropAccessPolicy {
            can_read: true,
            can_write: false,
        },
    });
    let _admission = expose_api(&lua, mod_id, 1, &host, injected, Arc::new(Mutex::new(None)));
    let honored: bool = lua
        .load(
            r#"
            local caps = props.capabilities()
            local obs, ge = props.getFloat("unit", "cost")
            local s, se = props.setFloat("unit", "cost", 2.0)
            return caps.read == true and caps.write == false
                and obs.value == 1.0 and ge == nil
                and s == nil and type(se) == "string"
                and se:find("PermissionDenied", 1, true) ~= nil
            "#,
        )
        .eval()
        .unwrap();
    assert!(honored);
}

#[test]
fn publish_mod_reload_rolls_back_failed_prop_publish_and_commits_success() {
    let (runtime, host) = host_with_base();
    use simoder_scripting::{PropCommandAction, ScriptPatchCommand};
    let command = |property_id, value: f32| ScriptPatchCommand {
        target: target(),
        property_id,
        action: PropCommandAction::Set {
            value: PropValue::Scalar(ScValue::Float(value)),
            scope: simoder_formats::PropScope::Definition,
        },
        symbol_origin: None,
        default_source: "Luau host API",
    };
    host.commit_script_commands("author.reload", &[command(0x100, 1.5)])
        .unwrap();
    // generation 0 is rejected by replace_mod_authoring_effects -> rollback restores 1.5.
    let mut failing = ModReloadDraft::new("author.reload", 0);
    failing.prop_commands.push(command(0x100, 9.0));
    let error =
        <IntegratedSimoderRuntime as UiStateHost>::publish_mod_reload(runtime.as_ref(), failing)
            .unwrap_err();
    assert!(error.contains("invalid generation"), "{error}");
    assert_eq!(
        host.read_observation(
            target(),
            0x100,
            &simoder_formats::PropScope::Definition,
            false
        )
        .unwrap()
        .unwrap()
        .value,
        PropValue::Scalar(ScValue::Float(1.5))
    );
    let mut success = ModReloadDraft::new("author.reload", 1);
    success.prop_commands.push(command(0x100, 4.0));
    <IntegratedSimoderRuntime as UiStateHost>::publish_mod_reload(runtime.as_ref(), success)
        .unwrap();
    assert_eq!(
        host.read_observation(
            target(),
            0x100,
            &simoder_formats::PropScope::Definition,
            false
        )
        .unwrap()
        .unwrap()
        .value,
        PropValue::Scalar(ScValue::Float(4.0))
    );
    // Reload with an empty draft clears the owner's previous script overrides.
    <IntegratedSimoderRuntime as UiStateHost>::publish_mod_reload(
        runtime.as_ref(),
        ModReloadDraft::new("author.reload", 1),
    )
    .unwrap();
    assert!(
        host.patch_registry()
            .script_overrides_for_owner("author.reload")
            .is_empty()
    );
    assert_eq!(
        host.read_observation(
            target(),
            0x100,
            &simoder_formats::PropScope::Definition,
            false
        )
        .unwrap()
        .unwrap()
        .value,
        PropValue::Scalar(ScValue::Float(1.0))
    );
}

fn write_symbolic_mod(dir: &std::path::Path, id: &str, language: &str, entry: &str, source: &str) {
    fs::create_dir_all(dir.join("scripts")).unwrap();
    fs::write(dir.join("scripts").join(entry), source).unwrap();
    fs::write(
        dir.join("mod.toml"),
        format!(
            r#"schemaVersion = 2
format = "simoder.authoring"

[metadata]
id = "{id}"
name = "{id}"
version = "1.0.0"

[[symbols.resources]]
name = "unit"
source = "test-fixture"
type = "0x00B1B104"
group = "0x61EFC000"
instance = "0x719436BD"

[[symbols.properties]]
name = "cost"
id = "0x00000100"
source = "test-fixture"
type = "float"

[[symbols.properties]]
name = "count"
id = "0x00000101"
source = "test-fixture"
type = "int32"

[scripts]
language = "{language}"
entry = "scripts/{entry}"
budgetMs = 20
"#
        ),
    )
    .unwrap();
}

#[test]
fn typescript_and_luau_parity_mutates_same_host_and_emits_valid_dbpf() {
    let (runtime, host) = host_with_base();
    let temp = tempfile::tempdir().unwrap();
    let mods_root = temp.path().join("mods");
    let ts_dir = mods_root.join("parity.ts");
    let luau_dir = mods_root.join("parity.luau");
    let jsx_dir = mods_root.join("simoder.base").join("ui");
    fs::create_dir_all(&jsx_dir).unwrap();
    fs::write(
        jsx_dir.join("jsx-runtime.js"),
        "export function jsx(type, props) { return {type, props}; } export const jsxs = jsx;",
    )
    .unwrap();
    write_symbolic_mod(
        &ts_dir,
        "parity.ts",
        "typescript",
        "main.tsx",
        r#"
export function onEnable(): void {
    if (!simoder.hasCapability("game.props.read") || !simoder.hasCapability("game.props.write")) {
        throw new Error("missing props capabilities");
    }
    const obs = simoder.props.getFloat("unit", "cost");
    if (!obs || obs.value !== 1.0 || obs.vanilla !== 1.0) throw new Error("unexpected observation");
    const node = <panel title="parity" />;
    if (node.props.title !== "parity") throw new Error("bad TSX runtime");
    simoder.props.setFloat("unit", "cost", 2.5);
    simoder.props.apply([
        { op: "set", target: "unit", property: "count", value: { kind: "int32", value: 21 } },
    ]);
}
"#,
    );
    let compiled = simoder_typescript::compile(&ts_dir, "scripts/main.tsx").unwrap();
    let mut definition = crate::base_hot_reload::javascript_definition(
        "parity.ts",
        "scripts/__compiled.js".into(),
        compiled.javascript,
        Vec::new(),
        simoder_scripting::ScriptLimits {
            budget_ms: 20,
            ..Default::default()
        },
    );
    crate::prop_host::aliases::populate_script_definition_aliases(&mut definition, &ts_dir)
        .unwrap();
    assert!(definition.resource_aliases.contains_key("unit"));
    assert_eq!(
        definition.property_aliases["cost"].declared_type.as_deref(),
        Some("float")
    );
    let pool = AggregateMemoryPool::new();
    let identity = ModIdentity::new("parity.ts", VmGeneration::new(1).unwrap()).unwrap();
    let attached = PropHostAccess::attached_with_policy(
        Arc::clone(&host) as Arc<dyn simoder_scripting::PropObserver>,
        PropAccessPolicy::read_write(),
    );
    let vm = ScriptVm::spawn(identity, &definition, attached, &pool).unwrap();
    vm.commit().unwrap();
    let commands = vm.take_patch_commands();
    assert!(!commands.is_empty());
    host.replace_owner_script_commands("parity.ts", &commands)
        .unwrap();
    let after_ts = host
        .read_observation(
            target(),
            0x100,
            &simoder_formats::PropScope::Definition,
            false,
        )
        .unwrap()
        .unwrap();
    assert_eq!(after_ts.value, PropValue::Scalar(ScValue::Float(2.5)));
    assert_eq!(
        after_ts.vanilla,
        Some(PropValue::Scalar(ScValue::Float(1.0)))
    );
    assert_eq!(
        after_ts.status,
        simoder_formats::PropApplyStatus::LivePending
    );

    write_symbolic_mod(
        &luau_dir,
        "parity.luau",
        "luau",
        "init.luau",
        r#"
return {
    onEnable = function(api)
        local caps = api.props.capabilities()
        assert(caps.read and caps.write and caps.scope.definition and caps.scope.instance)
        local obs = api.props.getFloat("unit", "cost")
        assert(obs.value == 2.5 and obs.vanilla == 1.0, "TS override not visible")
        assert(obs.status == "livePending")
        local v, e = api.props.setFloat("unit", "cost", 3.5)
        assert(v == true and e == nil)
        local i, ie = api.props.inspect("unit")
        assert(ie == nil and #i.entries == 3)
        local a, ae = api.props.apply({
            { op = "set", target = "unit", property = "count", value = { kind = "int32", value = 44 } },
        })
        assert(a == true and ae == nil)
    end,
}
"#,
    );
    set_test_capability("parity.luau", true, true);
    let base = start_base_host(&runtime);
    base.run_sandboxed_mod_from_dir(
        "parity.luau",
        "parity.luau",
        1,
        &luau_dir,
        "init",
        "onEnable",
    )
    .unwrap();
    let after_luau = host
        .read_observation(
            target(),
            0x100,
            &simoder_formats::PropScope::Definition,
            false,
        )
        .unwrap()
        .unwrap();
    assert_eq!(after_luau.value, PropValue::Scalar(ScValue::Float(3.5)));
    let count = host
        .read_observation(
            target(),
            0x101,
            &simoder_formats::PropScope::Definition,
            false,
        )
        .unwrap()
        .unwrap();
    assert_eq!(count.value, PropValue::Scalar(ScValue::Int32(44)));
    let (_, resources) = host.build_patched_prop_raw_resources();
    assert_eq!(resources.len(), 1);
    let entry = PropertyFile::parse(&resources[0].1.bytes).unwrap();
    assert!(matches!(
        entry.get(0x100).unwrap().kind,
        Kind::Scalar(ScValue::Float(3.5))
    ));
    assert_eq!(
        PropValue::from_sc_property(entry.get(0x101).unwrap()),
        Some(PropValue::Scalar(ScValue::Int32(44)))
    );
    let dbpf_bytes = crate::resource_bridge::build_in_memory_dbpf_bytes_for_profile(
        std::slice::from_ref(&resources[0].1),
        None,
    )
    .unwrap();
    let package = dbpf::MemoryPackage::parse(&dbpf_bytes).unwrap();
    assert_eq!(package.entries().len(), 1);
    base.revoke_mod_in_base("parity.luau");
    assert_eq!(
        host.read_observation(
            target(),
            0x100,
            &simoder_formats::PropScope::Definition,
            false
        )
        .unwrap()
        .unwrap()
        .value,
        PropValue::Scalar(ScValue::Float(2.5))
    );
    assert_eq!(
        host.read_observation(
            target(),
            0x101,
            &simoder_formats::PropScope::Definition,
            false
        )
        .unwrap()
        .unwrap()
        .value,
        PropValue::Scalar(ScValue::Int32(21))
    );
}

#[test]
fn javascript_definition_loads_manifest_symbol_aliases() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("symbols.js");
    write_symbolic_mod(
        &dir,
        "symbols.js",
        "js",
        "main.js",
        "module.exports = { onEnable() {} };",
    );
    let package = simoder_mods::load_mod_definition(&dir).unwrap();
    let script = package.scripts().unwrap();
    let definition =
        crate::base_hot_reload::read_javascript_definition(&dir, "symbols.js", script).unwrap();
    assert_eq!(definition.resource_aliases.get("unit"), Some(&target()));
    assert_eq!(
        definition
            .property_aliases
            .get("cost")
            .unwrap()
            .declared_type
            .as_deref(),
        Some("float")
    );
    assert_eq!(
        definition
            .property_aliases
            .get("count")
            .unwrap()
            .property_id,
        0x101
    );
}
