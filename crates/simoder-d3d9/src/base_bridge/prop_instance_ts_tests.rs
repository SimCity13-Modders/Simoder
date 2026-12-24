//! QuickJS JavaScript and compiled TypeScript/TSX D20a WaterTower isolation tests.

use std::fs;
use std::path::Path;
use std::sync::Arc;

use simoder_scripting::{
    AggregateMemoryPool, ModIdentity, PropAccessPolicy, PropHostAccess, PropObserver,
    ScriptDefinition, ScriptLimits, ScriptPatchCommand, ScriptVm, VmGeneration,
};

use super::prop_instance_tests::{assert_host_isolation_and_scales, host_with_water_towers};
use crate::prop_host::GlobalPropHost;

pub(super) fn write_water_mod(dir: &Path, id: &str, language: &str, entry: &str, source: &str) {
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
name = "water"
source = "test-fixture"
type = "0x00B1B104"
group = "0x40E0C000"
instance = "0xBBF240B9"

[[symbols.properties]]
name = "perStep"
id = "0x0CD9C695"
source = "test-fixture"
type = "float"

[[symbols.properties]]
name = "waterMin"
id = "0x0CD9C693"
source = "test-fixture"
type = "float"

[[symbols.properties]]
name = "operatingCost"
id = "0x09AE19D7"
source = "test-fixture"
type = "float"

[scripts]
language = "{language}"
entry = "scripts/{entry}"
budgetMs = 20
"#
        ),
    )
    .unwrap();
}

const WATER_MUTATE_BODY: &str = r#"
    if (!simoder.hasCapability("game.props.instance")) throw new Error("missing instance capability");
    const list = simoder.props.instances();
    if (list.length !== 2) throw new Error("expected two water towers");
    if (list[0].buildingRef !== "7:0:1:100" || list[1].buildingRef !== "7:1:1:101") throw new Error("bad refs");
    if (list[0].unitId !== 500 || list[0].uid !== 100 || list[0].entryIndex !== 7) throw new Error("bad ids");
    if (list[0].target !== "00B1B104:40E0C000:BBF240B9") throw new Error("bad target");
    if (list[0].position.x !== 10.0 || list[0].mapUv.y !== 0.5) throw new Error("bad position");
    if (!Object.isFrozen(list) || !Object.isFrozen(list[0]) || !Object.isFrozen(list[0].position) || !Object.isFrozen(list[0].mapUv)) {
        throw new Error("instances result is not deeply frozen");
    }
    const ref1 = list[0].buildingRef;
    simoder.props.setFloat("water", "perStep", 2.2, { scope: "instance", instance: ref1 });
    simoder.props.setFloat("water", "waterMin", 88.0, { scope: "instance", instance: ref1 });
    simoder.props.setFloat("water", "operatingCost", 115.0, { scope: "instance", instance: ref1 });
"#;

const WATER_READ_BODY: &str = r#"
    const list = simoder.props.instances();
    if (list.length !== 2) throw new Error("expected two towers");
    const ref1 = list[0].buildingRef;
    const ref2 = list[1].buildingRef;
    const read = (property, opts) => {
        const observation = simoder.props.getFloat("water", property, opts);
        if (!observation) throw new Error("missing observation " + property);
        return observation.value;
    };
    const scope1 = { scope: "instance", instance: ref1 };
    const scope2 = { scope: "instance", instance: ref2 };
    if (read("perStep", scope1) !== 2.0) throw new Error("tower #1 not restored");
    if (read("waterMin", scope1) !== 80.0) throw new Error("tower #1 waterMin not restored");
    if (read("operatingCost", scope1) !== 100.0) throw new Error("tower #1 maintenance not restored");
    if (read("perStep", scope2) !== 2.0) throw new Error("tower #2 changed");
    if (read("operatingCost") !== 100.0) throw new Error("definition changed");
"#;

const WATER_READ_OVERRIDDEN_BODY_JS: &str = r#"
    const list = simoder.props.instances();
    if (list.length !== 2) throw new Error("expected two towers");
    const ref1 = list[0].buildingRef;
    const ref2 = list[1].buildingRef;
    const scope1 = { scope: "instance", instance: ref1 };
    const scope2 = { scope: "instance", instance: ref2 };
    const p1 = simoder.props.getFloat("water", "perStep", scope1);
    if (!p1 || Math.abs(p1.value - 2.2) > 1e-6 || p1.status !== "livePending") throw new Error("tower #1 perStep not overridden");
    if (simoder.props.getFloat("water", "waterMin", scope1).value !== 88.0) throw new Error("tower #1 waterMin not overridden");
    if (simoder.props.getFloat("water", "operatingCost", scope1).value !== 115.0) throw new Error("tower #1 maintenance not overridden");
    if (simoder.props.getFloat("water", "perStep", scope2).value !== 2.0) throw new Error("tower #2 perStep changed");
    if (simoder.props.getFloat("water", "waterMin", scope2).value !== 80.0) throw new Error("tower #2 waterMin changed");
    if (simoder.props.getFloat("water", "operatingCost", scope2).value !== 100.0) throw new Error("tower #2 maintenance changed");
    if (simoder.props.getFloat("water", "perStep").value !== 2.0) throw new Error("definition perStep changed");
    if (simoder.props.getFloat("water", "waterMin").value !== 80.0) throw new Error("definition waterMin changed");
    if (simoder.props.getFloat("water", "operatingCost").value !== 100.0) throw new Error("definition maintenance changed");
"#;

const WATER_READ_OVERRIDDEN_BODY_TS: &str = r#"
    const list = simoder.props.instances();
    if (list.length !== 2) throw new Error("expected two towers");
    const ref1 = list[0].buildingRef;
    const ref2 = list[1].buildingRef;
    const scope1 = { scope: "instance", instance: ref1 };
    const scope2 = { scope: "instance", instance: ref2 };
    const p1 = simoder.props.getFloat("water", "perStep", scope1);
    if (!p1 || Math.abs((p1.value as number) - 2.2) > 1e-6 || p1.status !== "livePending") throw new Error("tower #1 perStep not overridden");
    if (simoder.props.getFloat("water", "waterMin", scope1).value !== 88.0) throw new Error("tower #1 waterMin not overridden");
    if (simoder.props.getFloat("water", "operatingCost", scope1).value !== 115.0) throw new Error("tower #1 maintenance not overridden");
    if (simoder.props.getFloat("water", "perStep", scope2).value !== 2.0) throw new Error("tower #2 perStep changed");
    if (simoder.props.getFloat("water", "waterMin", scope2).value !== 80.0) throw new Error("tower #2 waterMin changed");
    if (simoder.props.getFloat("water", "operatingCost", scope2).value !== 100.0) throw new Error("tower #2 maintenance changed");
    if (simoder.props.getFloat("water", "perStep").value !== 2.0) throw new Error("definition perStep changed");
    if (simoder.props.getFloat("water", "waterMin").value !== 80.0) throw new Error("definition waterMin changed");
    if (simoder.props.getFloat("water", "operatingCost").value !== 100.0) throw new Error("definition maintenance changed");
"#;

const WATER_DENIED_BODY: &str = r#"
    let threw = false;
    try {
        simoder.props.instances();
    } catch (error) {
        threw = String(error).includes("PermissionDenied");
    }
    if (!threw) throw new Error("expected PermissionDenied for instances()");
"#;

fn water_mutate_js() -> String {
    format!("module.exports = {{ onEnable() {{{WATER_MUTATE_BODY}}} }};")
}

fn water_read_js() -> String {
    format!("module.exports = {{ onEnable() {{{WATER_READ_BODY}}} }};")
}

fn water_read_overridden_js() -> String {
    format!("module.exports = {{ onEnable() {{{WATER_READ_OVERRIDDEN_BODY_JS}}} }};")
}

fn water_denied_js() -> String {
    format!("module.exports = {{ onEnable() {{{WATER_DENIED_BODY}}} }};")
}

fn water_mutate_tsx() -> String {
    format!(
        "export function onEnable(): void {{{WATER_MUTATE_BODY}\n    const node = <panel title=\"water\" />;\n    if (node.props.title !== \"water\") throw new Error(\"bad TSX runtime\");\n}}\n"
    )
}

fn water_read_ts() -> String {
    format!("export function onEnable(): void {{{WATER_READ_BODY}}}\n")
}

fn water_read_overridden_tsx() -> String {
    format!("export function onEnable(): void {{{WATER_READ_OVERRIDDEN_BODY_TS}}}\n")
}

fn water_denied_ts() -> String {
    format!("export function onEnable(): void {{{WATER_DENIED_BODY}}}\n")
}

fn spawn_water_vm(
    definition: &ScriptDefinition,
    owner: &str,
    host: &Arc<GlobalPropHost>,
    policy: PropAccessPolicy,
) -> Vec<ScriptPatchCommand> {
    let pool = AggregateMemoryPool::new();
    let identity = ModIdentity::new(owner, VmGeneration::new(1).unwrap()).unwrap();
    let observer: Arc<dyn PropObserver> = Arc::clone(host) as Arc<dyn PropObserver>;
    let access = PropHostAccess::attached_with_policy(observer, policy);
    let vm = ScriptVm::spawn(identity, definition, access, &pool).unwrap();
    vm.commit().unwrap();
    vm.take_patch_commands()
}

#[test]
fn quickjs_js_and_compiled_tsx_water_tower_isolation_and_permission_gate() {
    let temp = tempfile::tempdir().unwrap();
    let mods_root = temp.path().join("mods");
    let ui_dir = mods_root.join("simoder.base").join("ui");
    fs::create_dir_all(&ui_dir).unwrap();
    fs::write(
        ui_dir.join("jsx-runtime.js"),
        "export function jsx(type, props) { return {type, props}; } export const jsxs = jsx;",
    )
    .unwrap();
    let js_dir = mods_root.join("water.js");
    let tsx_dir = mods_root.join("water.tsx");
    write_water_mod(
        &js_dir,
        "author.water-js",
        "js",
        "main.js",
        &water_mutate_js(),
    );
    write_water_mod(
        &tsx_dir,
        "author.water-tsx",
        "typescript",
        "main.tsx",
        &water_mutate_tsx(),
    );
    write_water_mod(
        &mods_root.join("water-read.tsx"),
        "author.water-read-tsx",
        "typescript",
        "main.tsx",
        &water_read_ts(),
    );
    write_water_mod(
        &mods_root.join("water-read-overridden.tsx"),
        "author.water-read-overridden-tsx",
        "typescript",
        "main.tsx",
        &water_read_overridden_tsx(),
    );
    write_water_mod(
        &mods_root.join("water-denied.tsx"),
        "author.water-denied-tsx",
        "typescript",
        "main.tsx",
        &water_denied_ts(),
    );
    write_water_mod(
        &mods_root.join("water-read-overridden.js"),
        "author.water-read-overridden-js",
        "js",
        "main.js",
        &water_read_overridden_js(),
    );

    // Plain QuickJS JavaScript through the manifest alias resolver.
    let js_package = simoder_mods::load_mod_definition(&js_dir).unwrap();
    let js_script = js_package.scripts().unwrap();
    let js_definition =
        crate::base_hot_reload::read_javascript_definition(&js_dir, "author.water-js", js_script)
            .unwrap();
    let (_runtime_js, js_prop_host) = host_with_water_towers();
    let js_commands = spawn_water_vm(
        &js_definition,
        "author.water-js",
        &js_prop_host,
        PropAccessPolicy::read_write(),
    );
    js_prop_host
        .replace_owner_script_commands("author.water-js", &js_commands)
        .unwrap();
    // Script-level read parity through QuickJS: #1 overridden, #2 and definition vanilla.
    let overridden_dir = mods_root.join("water-read-overridden.js");
    let overridden_package = simoder_mods::load_mod_definition(&overridden_dir).unwrap();
    let overridden_script = overridden_package.scripts().unwrap();
    let overridden_definition = crate::base_hot_reload::read_javascript_definition(
        &overridden_dir,
        "author.water-read-overridden-js",
        overridden_script,
    )
    .unwrap();
    assert!(
        spawn_water_vm(
            &overridden_definition,
            "author.water-read-overridden-js",
            &js_prop_host,
            PropAccessPolicy::read_only(),
        )
        .is_empty()
    );
    assert_host_isolation_and_scales(&js_prop_host, "author.water-js");
    // Read-back after disable through a fresh QuickJS VM.
    write_water_mod(
        &mods_root.join("water-read.js"),
        "author.water-read-js",
        "js",
        "main.js",
        &water_read_js(),
    );
    let read_dir = mods_root.join("water-read.js");
    let read_package = simoder_mods::load_mod_definition(&read_dir).unwrap();
    let read_script = read_package.scripts().unwrap();
    let read_definition = crate::base_hot_reload::read_javascript_definition(
        &read_dir,
        "author.water-read-js",
        read_script,
    )
    .unwrap();
    assert!(
        spawn_water_vm(
            &read_definition,
            "author.water-read-js",
            &js_prop_host,
            PropAccessPolicy::read_only(),
        )
        .is_empty()
    );
    // Without props.read, instances() throws PermissionDenied.
    write_water_mod(
        &mods_root.join("water-denied.js"),
        "author.water-denied-js",
        "js",
        "main.js",
        &water_denied_js(),
    );
    let denied_dir = mods_root.join("water-denied.js");
    let denied_package = simoder_mods::load_mod_definition(&denied_dir).unwrap();
    let denied_script = denied_package.scripts().unwrap();
    let denied_definition = crate::base_hot_reload::read_javascript_definition(
        &denied_dir,
        "author.water-denied-js",
        denied_script,
    )
    .unwrap();
    assert!(
        spawn_water_vm(
            &denied_definition,
            "author.water-denied-js",
            &js_prop_host,
            PropAccessPolicy::write_only(),
        )
        .is_empty()
    );

    // Compiled TypeScript/TSX through `simoder_typescript::compile`.
    let compiled = simoder_typescript::compile(&tsx_dir, "scripts/main.tsx").unwrap();
    let mut tsx_definition = crate::base_hot_reload::javascript_definition(
        "author.water-tsx",
        "scripts/__compiled.js".into(),
        compiled.javascript,
        Vec::new(),
        ScriptLimits {
            budget_ms: 20,
            ..Default::default()
        },
    );
    crate::prop_host::aliases::populate_script_definition_aliases(&mut tsx_definition, &tsx_dir)
        .unwrap();
    let (_runtime_tsx, tsx_host) = host_with_water_towers();
    let tsx_commands = spawn_water_vm(
        &tsx_definition,
        "author.water-tsx",
        &tsx_host,
        PropAccessPolicy::read_write(),
    );
    tsx_host
        .replace_owner_script_commands("author.water-tsx", &tsx_commands)
        .unwrap();
    // Script-level read parity through compiled TSX: #1 overridden, #2 and definition vanilla.
    let overridden_tsx_dir = mods_root.join("water-read-overridden.tsx");
    let compiled_overridden =
        simoder_typescript::compile(&overridden_tsx_dir, "scripts/main.tsx").unwrap();
    let mut overridden_tsx = crate::base_hot_reload::javascript_definition(
        "author.water-read-overridden-tsx",
        "scripts/__compiled.js".into(),
        compiled_overridden.javascript,
        Vec::new(),
        ScriptLimits {
            budget_ms: 20,
            ..Default::default()
        },
    );
    crate::prop_host::aliases::populate_script_definition_aliases(
        &mut overridden_tsx,
        &overridden_tsx_dir,
    )
    .unwrap();
    assert!(
        spawn_water_vm(
            &overridden_tsx,
            "author.water-read-overridden-tsx",
            &tsx_host,
            PropAccessPolicy::read_only(),
        )
        .is_empty()
    );
    assert_host_isolation_and_scales(&tsx_host, "author.water-tsx");

    let read_dir = mods_root.join("water-read.tsx");
    let compiled_read = simoder_typescript::compile(&read_dir, "scripts/main.tsx").unwrap();
    let mut read_tsx = crate::base_hot_reload::javascript_definition(
        "author.water-read-tsx",
        "scripts/__compiled.js".into(),
        compiled_read.javascript,
        Vec::new(),
        ScriptLimits {
            budget_ms: 20,
            ..Default::default()
        },
    );
    crate::prop_host::aliases::populate_script_definition_aliases(&mut read_tsx, &read_dir)
        .unwrap();
    assert!(
        spawn_water_vm(
            &read_tsx,
            "author.water-read-tsx",
            &tsx_host,
            PropAccessPolicy::read_only(),
        )
        .is_empty()
    );
    let denied_tsx_dir = mods_root.join("water-denied.tsx");
    let compiled_denied = simoder_typescript::compile(&denied_tsx_dir, "scripts/main.tsx").unwrap();
    let mut denied_tsx = crate::base_hot_reload::javascript_definition(
        "author.water-denied-tsx",
        "scripts/__compiled.js".into(),
        compiled_denied.javascript,
        Vec::new(),
        ScriptLimits {
            budget_ms: 20,
            ..Default::default()
        },
    );
    crate::prop_host::aliases::populate_script_definition_aliases(&mut denied_tsx, &denied_tsx_dir)
        .unwrap();
    assert!(
        spawn_water_vm(
            &denied_tsx,
            "author.water-denied-tsx",
            &tsx_host,
            PropAccessPolicy::write_only(),
        )
        .is_empty()
    );
}
