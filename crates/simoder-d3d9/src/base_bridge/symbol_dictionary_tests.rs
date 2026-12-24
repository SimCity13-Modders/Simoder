//! Canonical symbol dictionary parity tests for Luau `api.props` and QuickJS `simoder.props`.

use std::fs;
use std::path::Path;
use std::sync::Arc;

use mlua::Lua;
use parking_lot::Mutex;
use simoder_core::Tgi;
use simoder_formats::symbol_dictionary::{
    find_property_by_id, find_resource_by_tgi, lookup_property_symbol, lookup_resource_symbol,
};
use simoder_formats::{
    BuildingInstanceSnapshot, BuildingRef, PropScope, PropValue, PropertyFile, Value as ScValue,
};
use simoder_mods::ModError;
use simoder_scripting::{
    AggregateMemoryPool, ModIdentity, PropAccessPolicy, PropHostAccess, ScriptVm, VmGeneration,
};

use super::bindings::EngineEventLuauRegistry;
use super::prop_bindings::{build_props_api, set_test_capability};
use super::symbol_bindings::build_symbols_api;
use super::{EngineOwner, UiStateHost};
use crate::prop_host::GlobalPropHost;
use crate::prop_host::aliases::ScriptSymbolAliases;
use crate::runtime::IntegratedSimoderRuntime;

const CITY_GEN: u64 = 7;

fn water_tower_target() -> Tgi {
    lookup_resource_symbol("building.water_tower").unwrap().tgi
}

fn property_id(symbol: &str) -> u32 {
    lookup_property_symbol(symbol).unwrap().property_id
}

fn water_base_file() -> PropertyFile {
    let values = [
        ("prop.water.production", 2.0_f32),
        ("prop.water.min_output", 80.0_f32),
        ("prop.upkeep_cost", 100.0_f32),
    ]
    .into_iter()
    .map(|(symbol, value)| {
        PropValue::Scalar(ScValue::Float(value))
            .to_sc_property(property_id(symbol), None)
            .expect("valid float property")
    })
    .collect::<Vec<_>>();
    PropertyFile {
        claimed_count: values.len() as u32,
        values,
    }
}

fn tower_snapshot(slot: u32, uid: u32, unit_id: u32) -> BuildingInstanceSnapshot {
    BuildingInstanceSnapshot {
        building_ref: BuildingRef::new(CITY_GEN, slot, 1, uid)
            .expect("nonzero city generation")
            .canonical(),
        unit_id,
        uid,
        entry_index: 7,
        target: water_tower_target(),
        target_symbol: None,
        position: [10.0 + f32::from(slot as u16), 20.0, 30.0],
        map_uv: [0.25, 0.5],
    }
}

fn host_with_canonical_water_tower() -> (Arc<IntegratedSimoderRuntime>, Arc<GlobalPropHost>) {
    let runtime = Arc::new(IntegratedSimoderRuntime::new());
    let host = runtime.prop_host();
    host.set_synthetic_base(water_tower_target(), water_base_file());
    host.set_synthetic_instances(
        CITY_GEN,
        vec![tower_snapshot(0, 100, 500), tower_snapshot(1, 101, 501)],
    );
    (runtime, host)
}

fn write_canonical_js_mod(dir: &Path, id: &str, source: &str) {
    fs::create_dir_all(dir.join("scripts")).unwrap();
    fs::write(dir.join("scripts/main.js"), source).unwrap();
    fs::write(
        dir.join("mod.toml"),
        format!(
            r#"schemaVersion = 2
format = "simoder.authoring"
requiredCapabilities = ["props.read", "props.write"]

[metadata]
id = "{id}"
name = "{id}"
version = "1.0.0"

[scripts]
language = "js"
entry = "scripts/main.js"
budgetMs = 20
"#
        ),
    )
    .unwrap();
}

#[test]
fn luau_api_props_resolves_canonical_symbols_without_manifest_aliases() {
    let (runtime, host) = host_with_canonical_water_tower();
    let mod_id = "test.symbols.luau";
    set_test_capability(mod_id, true, true);
    let lua = Lua::new();
    let admission = Arc::new(EngineEventLuauRegistry::new());
    admission.begin(mod_id, 1).unwrap();
    let table = build_props_api(
        &lua,
        &EngineOwner::Mod(mod_id.to_string(), 1),
        Arc::clone(&admission),
        Arc::clone(&host),
        runtime.clone() as Arc<dyn UiStateHost>,
        &ScriptSymbolAliases::default(),
        Arc::new(Mutex::new(None)),
    )
    .unwrap();
    lua.globals().set("props", table).unwrap();
    let ok: bool = lua
        .load(
            r#"
            local function assert_eq(actual, expected, label)
                assert(actual == expected, label .. ": " .. tostring(actual))
            end
            assert_eq(props.getFloat("building.water_tower", "prop.upkeep_cost").value, 100.0, "upkeep")
            assert_eq(props.getFloat("building.water_tower", "prop.water.production").value, 2.0, "production")
            assert_eq(props.getFloat("building.water_tower", "prop.water.min_output").value, 80.0, "min_output")
            local insp, ie = props.inspect("building.water_tower")
            assert(ie == nil and insp.target == "00B1B104:40E0C000:BBF240B9", tostring(ie))
            local by_symbol = {}
            for _, entry in ipairs(insp.entries) do by_symbol[entry.symbol] = entry end
            assert_eq(by_symbol["prop.upkeep_cost"].hash, 0x09AE19D7, "inspect upkeep hash")
            assert_eq(by_symbol["prop.water.production"].propType, "float", "inspect production type")
            assert_eq(by_symbol["prop.water.min_output"].hash, 0x0CD9C693, "inspect min_output hash")
            local list = props.instances()
            assert(#list == 2 and list[1].targetSymbol == "building.water_tower", "targetSymbol")
            local set_ok, set_err = props.setFloat("building.water_tower", "prop.upkeep_cost", 115.0)
            assert(set_ok == true and set_err == nil, tostring(set_err))
            local inst_ok, inst_err = props.setFloat(
                "building.water_tower",
                "prop.water.min_output",
                88.0,
                { scope = "instance", instance = list[1].buildingRef }
            )
            assert(inst_ok == true and inst_err == nil, tostring(inst_err))
            local _, mismatch = props.setFloat("building.water_tower", "prop.region.visible_size", 1.5)
            assert(type(mismatch) == "string" and mismatch:find("PropTypeMismatch", 1, true) ~= nil, tostring(mismatch))
            return true
            "#,
        )
        .eval()
        .unwrap();
    assert!(ok);
    assert_eq!(
        host.read_observation(
            water_tower_target(),
            property_id("prop.upkeep_cost"),
            &PropScope::Definition,
            false,
        )
        .unwrap()
        .unwrap()
        .value,
        PropValue::Scalar(ScValue::Float(115.0))
    );
    let instance_scope = PropScope::instance("7:0:1:100").unwrap();
    assert_eq!(
        host.read_observation(
            water_tower_target(),
            property_id("prop.water.min_output"),
            &instance_scope,
            false,
        )
        .unwrap()
        .unwrap()
        .value,
        PropValue::Scalar(ScValue::Float(88.0))
    );
}

#[test]
fn quickjs_props_resolves_canonical_symbols_without_manifest_aliases() {
    let (_runtime, host) = host_with_canonical_water_tower();
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("canonical-js");
    write_canonical_js_mod(
        &dir,
        "test.symbols.js",
        r#"
module.exports = {
    onEnable() {
        const upkeep = simoder.props.getFloat("building.water_tower", "prop.upkeep_cost");
        if (!upkeep || upkeep.value !== 100.0) throw new Error("upkeep read");
        if (simoder.props.getFloat("building.water_tower", "prop.water.production").value !== 2.0) throw new Error("production read");
        if (simoder.props.getFloat("building.water_tower", "prop.water.min_output").value !== 80.0) throw new Error("min_output read");
        const insp = simoder.props.inspect("building.water_tower");
        if (!insp || insp.target !== "00B1B104:40E0C000:BBF240B9") throw new Error("inspect target");
        const upkeepEntry = insp.entries.find((entry) => entry.hash === 0x09AE19D7);
        if (!upkeepEntry || upkeepEntry.symbol !== "prop.upkeep_cost") throw new Error("inspect symbol");
        const list = simoder.props.instances();
        if (list.length !== 2 || list[0].targetSymbol !== "building.water_tower") throw new Error("targetSymbol");
        simoder.props.setFloat("building.water_tower", "prop.upkeep_cost", 115.0);
        simoder.props.setFloat("building.water_tower", "prop.water.min_output", 88.0, {
            scope: "instance",
            instance: list[0].buildingRef,
        });
        let mismatch = false;
        try {
            simoder.props.setFloat("building.water_tower", "prop.region.visible_size", 1.5);
        } catch (error) {
            mismatch = String(error).includes("PropTypeMismatch");
        }
        if (!mismatch) throw new Error("canonical type validation missing");
    },
};
"#,
    );
    let package = simoder_mods::load_mod_definition(&dir).unwrap();
    let script = package.scripts().unwrap();
    let definition =
        crate::base_hot_reload::read_javascript_definition(&dir, "test.symbols.js", script)
            .unwrap();
    assert!(definition.resource_aliases.is_empty());
    assert!(definition.property_aliases.is_empty());
    let pool = AggregateMemoryPool::new();
    let identity = ModIdentity::new("test.symbols.js", VmGeneration::new(1).unwrap()).unwrap();
    let access = PropHostAccess::attached_with_policy(
        Arc::clone(&host) as Arc<dyn simoder_scripting::PropObserver>,
        PropAccessPolicy::read_write(),
    );
    let vm = ScriptVm::spawn(identity, &definition, access, &pool).unwrap();
    vm.commit().unwrap();
    let commands = vm.take_patch_commands();
    assert_eq!(commands.len(), 2);
    host.replace_owner_script_commands("test.symbols.js", &commands)
        .unwrap();
    assert_eq!(
        host.read_observation(
            water_tower_target(),
            property_id("prop.upkeep_cost"),
            &PropScope::Definition,
            false,
        )
        .unwrap()
        .unwrap()
        .value,
        PropValue::Scalar(ScValue::Float(115.0))
    );
    let instance_scope = PropScope::instance("7:0:1:100").unwrap();
    assert_eq!(
        host.read_observation(
            water_tower_target(),
            property_id("prop.water.min_output"),
            &instance_scope,
            false,
        )
        .unwrap()
        .unwrap()
        .value,
        PropValue::Scalar(ScValue::Float(88.0))
    );
    assert_eq!(
        host.read_observation(
            water_tower_target(),
            property_id("prop.water.production"),
            &PropScope::Definition,
            false,
        )
        .unwrap()
        .unwrap()
        .value,
        PropValue::Scalar(ScValue::Float(2.0))
    );
    assert!(find_property_by_id(0x09AE_19D7).is_some());
    assert!(find_resource_by_tgi(water_tower_target()).is_some());
}

#[test]
fn luau_api_symbols_and_props_use_nested_constants_without_hex_or_manifest_aliases() {
    let (runtime, host) = host_with_canonical_water_tower();
    let mod_id = "test.symbols.luau.nested";
    set_test_capability(mod_id, true, true);
    let lua = Lua::new();
    let admission = Arc::new(EngineEventLuauRegistry::new());
    admission.begin(mod_id, 1).unwrap();
    let props = build_props_api(
        &lua,
        &EngineOwner::Mod(mod_id.to_string(), 1),
        Arc::clone(&admission),
        Arc::clone(&host),
        runtime.clone() as Arc<dyn UiStateHost>,
        &ScriptSymbolAliases::default(),
        Arc::new(Mutex::new(None)),
    )
    .unwrap();
    let symbols = build_symbols_api(&lua).unwrap();
    let api = lua.create_table().unwrap();
    api.set("props", props).unwrap();
    api.set("symbols", symbols).unwrap();
    lua.globals().set("api", api).unwrap();
    let ok: bool = lua
        .load(
            r#"
            assert(api.symbols.buildings.water_tower == "building.water_tower")
            assert(api.symbols.props.upkeep_cost == "prop.upkeep_cost")
            assert(api.symbols.props.water.production == "prop.water.production")
            assert(api.symbols.props.water.min_output == "prop.water.min_output")
            local obs = api.props.getFloat(
                api.symbols.buildings.water_tower,
                api.symbols.props.upkeep_cost
            )
            assert(obs ~= nil and obs.value == 100.0, tostring(obs))
            local written, write_err = api.props.setFloat(
                api.symbols.buildings.water_tower,
                api.symbols.props.upkeep_cost,
                120.0
            )
            assert(written == true and write_err == nil, tostring(write_err))
            return true
            "#,
        )
        .eval()
        .unwrap();
    assert!(ok);
    assert_eq!(
        host.read_observation(
            water_tower_target(),
            property_id("prop.upkeep_cost"),
            &PropScope::Definition,
            false,
        )
        .unwrap()
        .unwrap()
        .value,
        PropValue::Scalar(ScValue::Float(120.0))
    );
}

#[test]
fn quickjs_symbols_and_props_use_nested_constants_without_hex_or_manifest_aliases() {
    let (_runtime, host) = host_with_canonical_water_tower();
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("nested-js");
    write_canonical_js_mod(
        &dir,
        "test.symbols.js.nested",
        r#"
module.exports = {
    onEnable() {
        if (simoder.symbols.buildings.water_tower !== "building.water_tower") throw new Error("building");
        if (simoder.symbols.props.upkeep_cost !== "prop.upkeep_cost") throw new Error("upkeep");
        if (simoder.symbols.props.water.production !== "prop.water.production") throw new Error("production");
        if (simoder.symbols.props.water.min_output !== "prop.water.min_output") throw new Error("min");
        const obs = simoder.props.getFloat(
            simoder.symbols.buildings.water_tower,
            simoder.symbols.props.upkeep_cost
        );
        if (!obs || obs.value !== 100.0) throw new Error("upkeep read");
        simoder.props.setFloat(
            simoder.symbols.buildings.water_tower,
            simoder.symbols.props.upkeep_cost,
            125.0
        );
    },
};
"#,
    );
    let package = simoder_mods::load_mod_definition(&dir).unwrap();
    let script = package.scripts().unwrap();
    let definition =
        crate::base_hot_reload::read_javascript_definition(&dir, "test.symbols.js.nested", script)
            .unwrap();
    assert!(definition.resource_aliases.is_empty());
    assert!(definition.property_aliases.is_empty());
    let pool = AggregateMemoryPool::new();
    let identity =
        ModIdentity::new("test.symbols.js.nested", VmGeneration::new(1).unwrap()).unwrap();
    let access = PropHostAccess::attached_with_policy(
        Arc::clone(&host) as Arc<dyn simoder_scripting::PropObserver>,
        PropAccessPolicy::read_write(),
    );
    let vm = ScriptVm::spawn(identity, &definition, access, &pool).unwrap();
    vm.commit().unwrap();
    let commands = vm.take_patch_commands();
    assert_eq!(commands.len(), 1);
    host.replace_owner_script_commands("test.symbols.js.nested", &commands)
        .unwrap();
    assert_eq!(
        host.read_observation(
            water_tower_target(),
            property_id("prop.upkeep_cost"),
            &PropScope::Definition,
            false,
        )
        .unwrap()
        .unwrap()
        .value,
        PropValue::Scalar(ScValue::Float(125.0))
    );
}

fn write_symbol_manifest(dir: &Path, symbols: &str) {
    fs::create_dir_all(dir).unwrap();
    fs::write(
        dir.join("mod.toml"),
        format!(
            r#"schemaVersion = 2
format = "simoder.authoring"

[metadata]
id = "test.symbols.manifest"
name = "Symbol manifest"
version = "1.0.0"

{symbols}
"#
        ),
    )
    .unwrap();
}

#[test]
fn manifest_aliases_fail_closed_on_reserved_canonical_namespaces() {
    let temp = tempfile::tempdir().unwrap();
    for (case, symbols) in [
        (
            "canonical-resource",
            r#"[[symbols.resources]]
name = "building.water_tower"
source = "test"
type = "0x00B1B104"
group = "0x40E0C000"
instance = "0xBBF240B9"

[scripts]
language = "js"
entry = "scripts/main.js"
"#,
        ),
        (
            "canonical-property",
            r#"[[symbols.properties]]
name = "prop.upkeep_cost"
id = "0x09AE19D7"
source = "test"
type = "float"

[scripts]
language = "js"
entry = "scripts/main.js"
"#,
        ),
        (
            "reserved-prefix",
            r#"[[symbols.properties]]
name = "prop.mymod_cost"
id = "0x09AE19D7"
source = "test"
type = "float"

[scripts]
language = "js"
entry = "scripts/main.js"
"#,
        ),
    ] {
        let dir = temp.path().join(case);
        write_symbol_manifest(&dir, symbols);
        fs::create_dir_all(dir.join("scripts")).unwrap();
        fs::write(dir.join("scripts/main.js"), "module.exports = {};").unwrap();
        let error = simoder_mods::load_mod_definition(&dir).unwrap_err();
        assert!(
            matches!(error, ModError::ManifestValidation(_)),
            "{case}: unexpected error {error:?}"
        );
        let text = error.to_string();
        assert!(
            text.contains("canonical symbol dictionary v2"),
            "{case}: {text}"
        );
        assert!(text.contains("reserved"), "{case}: {text}");
    }

    let allowed = temp.path().join("mod-local-aliases");
    write_symbol_manifest(
        &allowed,
        r#"[[symbols.resources]]
name = "mymod.custom_tower"
source = "mod-local"
type = "0x00B1B104"
group = "0x40E0C000"
instance = "0xBBF240B9"

[[symbols.properties]]
name = "operatingCost"
id = "0x09AE19D7"
source = "mod-local"
type = "float"

[scripts]
language = "js"
entry = "scripts/main.js"
"#,
    );
    fs::create_dir_all(allowed.join("scripts")).unwrap();
    fs::write(allowed.join("scripts/main.js"), "module.exports = {};").unwrap();
    let definition = simoder_mods::load_mod_definition(&allowed).unwrap();
    assert!(
        definition
            .symbols()
            .resources
            .contains_key("mymod.custom_tower")
    );
    assert!(
        definition
            .symbols()
            .properties
            .contains_key("operatingCost")
    );
}
