//! Integration tests for standalone api.renderer / api.uiActions parity across Luau and JS VMs.
#![forbid(unsafe_code)]

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde_json::{Value, json};
use simoder_scripting::{
    FaultPolicy, ModIdentity, PropHostAccess, ScriptError, ScriptScheduler, SimulationClockSample,
};
use simoder_scripting::{RendererHost, UiActionsHost};

use common::{RecordingTickSink, js_def, luau_def};

#[derive(Default)]
struct MockRenderer {
    capable: BTreeSet<String>,
    requests: Mutex<Vec<(String, String, Value)>>,
}

impl MockRenderer {
    fn new(capable: &[&str]) -> Self {
        Self {
            capable: capable.iter().map(|id| (*id).to_string()).collect(),
            requests: Mutex::new(Vec::new()),
        }
    }
}

impl RendererHost for MockRenderer {
    fn has_renderer_capability(&self, mod_id: &str) -> bool {
        self.capable.contains(mod_id)
    }

    fn renderer_request(
        &self,
        identity: &ModIdentity,
        method: &str,
        args: &Value,
    ) -> Result<Value, String> {
        self.requests.lock().unwrap().push((
            identity.mod_id.clone(),
            method.to_string(),
            args.clone(),
        ));
        Ok(json!({"ok": true, "method": method, "args": args}))
    }
}

#[derive(Default)]
struct MockUiActions {
    owners: Mutex<BTreeMap<String, BTreeSet<String>>>,
    calls: Mutex<Vec<(String, String, bool)>>,
}

fn owner_key(identity: &ModIdentity) -> String {
    format!("{}#{}", identity.mod_id, identity.generation.get())
}

impl UiActionsHost for MockUiActions {
    fn set_ui_action(
        &self,
        identity: &ModIdentity,
        action_id: &str,
        enabled: bool,
    ) -> Result<(), ScriptError> {
        self.calls
            .lock()
            .unwrap()
            .push((identity.mod_id.clone(), action_id.to_string(), enabled));
        let mut owners = self.owners.lock().unwrap();
        let actions = owners.entry(owner_key(identity)).or_default();
        if enabled {
            actions.insert(action_id.to_string());
        } else {
            actions.remove(action_id);
        }
        Ok(())
    }

    fn get_ui_action(&self, action_id: &str) -> bool {
        self.owners
            .lock()
            .unwrap()
            .values()
            .any(|actions| actions.contains(action_id))
    }

    fn revoke_ui_actions(&self, identity: &ModIdentity) {
        self.owners.lock().unwrap().remove(&owner_key(identity));
    }
}

fn luau(code: &str) -> simoder_scripting::ScriptDefinition {
    let mut def = luau_def("mod.api.luau", code, vec![]);
    def.limits.budget_ms = 20;
    def
}

fn js(code: &str) -> simoder_scripting::ScriptDefinition {
    let mut def = js_def("mod.api.js", code, vec![]);
    def.limits.budget_ms = 20;
    def
}

#[test]
fn luau_standalone_api_extensions_route_and_gate() {
    let scheduler = ScriptScheduler::new(FaultPolicy::Regular);
    let renderer = Arc::new(MockRenderer::new(&["mod.api.luau"]));
    let ui_actions = Arc::new(MockUiActions::default());
    scheduler.set_renderer_host(Some(renderer.clone()));
    scheduler.set_ui_actions_host(Some(ui_actions.clone()));

    let def = luau(
        r#"
        return {
            onEnable = function()
                if api.renderer.version ~= 1 then error("renderer version") end
                if api.uiActions.version ~= 1 then error("uiActions version") end
                if simoder.renderer ~= api.renderer then error("renderer alias") end
                if simoder.uiActions ~= api.uiActions then error("uiActions alias") end
                if not simoder.hasCapability("renderer.shader") then error("capability missing") end
                local status, err = api.renderer.status()
                if err ~= nil or status.ok ~= true or status.method ~= "status" then error("status: " .. tostring(err)) end
                local programs, perr = api.renderer.programs({ offset = 4, limit = 7 })
                if perr ~= nil or programs.args.offset ~= 4 or programs.args.limit ~= 7 then error("programs: " .. tostring(perr)) end
                local inspected = api.renderer.inspect("pack.one")
                if inspected.method ~= "inspect" or inspected.args.packId ~= "pack.one" then error("inspect") end
                local selected = api.renderer.select("pack.one")
                if selected.method ~= "select" or selected.args.packId ~= "pack.one" then error("select") end
                local cleared = api.renderer.select(nil)
                if cleared.method ~= "select" or cleared.args.packId ~= nil then error("select nil") end
                api.uiActions.set("panel.open", true)
                if api.uiActions.get("panel.open") then error("staged action visible before commit") end
            end,
            onTick = function(_)
                if not api.uiActions.get("panel.open") then error("committed action missing") end
                api.uiActions.set("panel.open", false)
                if api.uiActions.get("panel.open") then error("withdrawn action still visible") end
            end,
        }
    "#,
    );
    let identity = scheduler
        .stage_script(&def, PropHostAccess::Detached)
        .unwrap();
    assert!(
        !renderer.requests.lock().unwrap().is_empty(),
        "onEnable renderer calls should run while staging"
    );
    assert!(
        !ui_actions.get_ui_action("panel.open"),
        "staged UI action must not be applied before commit"
    );
    scheduler.commit_staged(&identity).unwrap();
    assert!(
        ui_actions.get_ui_action("panel.open"),
        "commit must flush staged UI actions"
    );
    let mut sink = RecordingTickSink::new();
    let report = scheduler.tick_cycle(Instant::now(), SimulationClockSample::NoCity, &mut sink);
    assert!(
        report.faulted_mods.is_empty(),
        "unexpected faults: {:?}",
        report.faulted_mods
    );
    assert!(
        !ui_actions.get_ui_action("panel.open"),
        "withdraw should clear the action"
    );

    let requests = renderer.requests.lock().unwrap();
    let methods: Vec<&str> = requests.iter().map(|(_, m, _)| m.as_str()).collect();
    assert_eq!(
        methods,
        vec!["status", "programs", "inspect", "select", "select"]
    );
    assert!(
        requests
            .iter()
            .all(|(mod_id, _, _)| mod_id == "mod.api.luau")
    );
    assert_eq!(requests[1].2, json!({"offset": 4, "limit": 7}));
}

#[test]
fn js_standalone_api_extensions_route_and_gate() {
    let scheduler = ScriptScheduler::new(FaultPolicy::Regular);
    let renderer = Arc::new(MockRenderer::new(&["mod.api.js"]));
    let ui_actions = Arc::new(MockUiActions::default());
    scheduler.set_renderer_host(Some(renderer.clone()));
    scheduler.set_ui_actions_host(Some(ui_actions.clone()));

    let def = js(r#"
        module.exports = {
            onEnable() {
                if (api.renderer.version !== 1) throw new Error("renderer version");
                if (api.uiActions.version !== 1) throw new Error("uiActions version");
                if (simoder.renderer !== api.renderer) throw new Error("renderer alias");
                if (simoder.uiActions !== api.uiActions) throw new Error("uiActions alias");
                if (!simoder.hasCapability("renderer.shader")) throw new Error("capability missing");
                const status = api.renderer.status();
                if (status.ok !== true || status.method !== "status") throw new Error("status");
                const programs = api.renderer.programs({ offset: 2, limit: 5 });
                if (programs.args.offset !== 2 || programs.args.limit !== 5) throw new Error("programs");
                const inspected = api.renderer.inspect("pack.js");
                if (inspected.args.packId !== "pack.js") throw new Error("inspect");
                const selected = api.renderer.select("pack.js");
                if (selected.args.packId !== "pack.js") throw new Error("select");
                api.uiActions.set("js.panel", true);
                if (api.uiActions.get("js.panel")) throw new Error("staged action visible before commit");
            },
            onTick() {
                if (!api.uiActions.get("js.panel")) throw new Error("committed action missing");
                api.uiActions.set("js.panel", false);
            },
        };
    "#);
    let identity = scheduler
        .stage_script(&def, PropHostAccess::Detached)
        .unwrap();
    assert!(
        !ui_actions.get_ui_action("js.panel"),
        "staged UI action must not be applied before commit"
    );
    scheduler.commit_staged(&identity).unwrap();
    assert!(
        ui_actions.get_ui_action("js.panel"),
        "commit must flush staged UI actions"
    );
    let mut sink = RecordingTickSink::new();
    let report = scheduler.tick_cycle(Instant::now(), SimulationClockSample::NoCity, &mut sink);
    assert!(
        report.faulted_mods.is_empty(),
        "unexpected faults: {:?}",
        report.faulted_mods
    );
    assert!(
        !ui_actions.get_ui_action("js.panel"),
        "withdraw should clear the action"
    );

    let requests = renderer.requests.lock().unwrap();
    let methods: Vec<&str> = requests.iter().map(|(_, m, _)| m.as_str()).collect();
    assert_eq!(methods, vec!["status", "programs", "inspect", "select"]);
    assert_eq!(requests[1].2, json!({"offset": 2, "limit": 5}));
}

#[test]
fn renderer_capability_is_required_and_fails_closed() {
    let scheduler = ScriptScheduler::new(FaultPolicy::Regular);
    let renderer = Arc::new(MockRenderer::new(&[]));
    scheduler.set_renderer_host(Some(renderer.clone()));
    scheduler.set_ui_actions_host(Some(Arc::new(MockUiActions::default())));

    let def = luau(
        r#"
        return {
            onEnable = function()
                if simoder.hasCapability("renderer.shader") then error("unexpected capability") end
                local value, reason = api.renderer.status()
                if value ~= nil then error("renderer call should fail closed") end
                if type(reason) ~= "string" or not string.find(reason, "renderer.shader", 1, true) then
                    error("missing capability reason: " .. tostring(reason))
                end
            end,
        }
    "#,
    );
    let identity = scheduler
        .stage_script(&def, PropHostAccess::Detached)
        .unwrap();
    scheduler.commit_staged(&identity).unwrap();
    assert!(
        renderer.requests.lock().unwrap().is_empty(),
        "no host renderer request may run without capability"
    );
}

#[test]
fn staged_ui_actions_are_discarded_and_removed_generation_actions_are_revoked() {
    let scheduler = ScriptScheduler::new(FaultPolicy::Regular);
    let ui_actions = Arc::new(MockUiActions::default());
    scheduler.set_ui_actions_host(Some(ui_actions.clone()));
    scheduler.set_renderer_host(Some(Arc::new(MockRenderer::new(&[]))));

    let staged_def = luau(
        r#"
        return { onEnable = function() api.uiActions.set("staged.action", true) end }
    "#,
    );
    let staged = scheduler
        .stage_script(&staged_def, PropHostAccess::Detached)
        .unwrap();
    assert!(
        !ui_actions.get_ui_action("staged.action"),
        "staged action must stay pending"
    );
    scheduler.discard_staged(&staged).unwrap();
    assert!(
        !ui_actions.get_ui_action("staged.action"),
        "discarded action must never apply"
    );

    let active_def = luau(
        r#"
        return { onEnable = function() api.uiActions.set("active.action", true) end }
    "#,
    );
    let active = scheduler
        .stage_script(&active_def, PropHostAccess::Detached)
        .unwrap();
    scheduler.commit_staged(&active).unwrap();
    assert!(ui_actions.get_ui_action("active.action"));
    let removed = scheduler.remove_mod("mod.api.luau");
    assert!(removed.is_some());
    assert!(
        !ui_actions.get_ui_action("active.action"),
        "removed mod actions must be revoked"
    );
}

#[test]
fn invalid_ui_action_ids_are_rejected_without_staging_side_effects() {
    let scheduler = ScriptScheduler::new(FaultPolicy::Regular);
    let ui_actions = Arc::new(MockUiActions::default());
    scheduler.set_ui_actions_host(Some(ui_actions.clone()));
    scheduler.set_renderer_host(Some(Arc::new(MockRenderer::new(&[]))));

    let lua = luau(
        r#"
        return {
            onEnable = function()
                local ok, err = pcall(function() api.uiActions.set("bad id!", true) end)
                if ok then error("invalid id accepted") end
                if not string.find(tostring(err), "invalid", 1, true) then error("unexpected error: " .. tostring(err)) end
                local ok2 = pcall(function() api.uiActions.set(string.rep("a", 65), true) end)
                if ok2 then error("oversized id accepted") end
            end,
        }
    "#,
    );
    let lua_id = scheduler
        .stage_script(&lua, PropHostAccess::Detached)
        .unwrap();
    scheduler.commit_staged(&lua_id).unwrap();

    let js = js(r#"
        module.exports = {
            onEnable() {
                let threw = false;
                try { api.uiActions.set("bad id!", true); } catch (e) { threw = true; }
                if (!threw) throw new Error("invalid id accepted");
                let threwLong = false;
                try { api.uiActions.set("a".repeat(65), true); } catch (e) { threwLong = true; }
                if (!threwLong) throw new Error("oversized id accepted");
            },
        };
    "#);
    let js_id = scheduler
        .stage_script(&js, PropHostAccess::Detached)
        .unwrap();
    scheduler.commit_staged(&js_id).unwrap();
    assert!(ui_actions.calls.lock().unwrap().is_empty());
}

#[test]
fn js_renderer_capability_denial_throws_the_capability_reason() {
    let scheduler = ScriptScheduler::new(FaultPolicy::Regular);
    let renderer = Arc::new(MockRenderer::new(&[]));
    scheduler.set_renderer_host(Some(renderer.clone()));
    scheduler.set_ui_actions_host(Some(Arc::new(MockUiActions::default())));

    let def = js(r#"
        module.exports = {
            onEnable() {
                if (simoder.hasCapability("renderer.shader")) throw new Error("unexpected capability");
                let threw = false;
                let message = "";
                try { api.renderer.status(); } catch (e) { threw = true; message = String(e); }
                if (!threw) throw new Error("renderer call should fail closed");
                if (message.indexOf("renderer.shader") < 0) throw new Error("missing capability reason: " + message);
            },
        };
    "#);
    let id = scheduler
        .stage_script(&def, PropHostAccess::Detached)
        .unwrap();
    scheduler.commit_staged(&id).unwrap();
    assert!(
        renderer.requests.lock().unwrap().is_empty(),
        "no host renderer request may run without capability"
    );
}

#[test]
fn replacement_generation_and_shutdown_revoke_owned_actions() {
    let scheduler = ScriptScheduler::new(FaultPolicy::Regular);
    let ui_actions = Arc::new(MockUiActions::default());
    scheduler.set_ui_actions_host(Some(ui_actions.clone()));
    scheduler.set_renderer_host(Some(Arc::new(MockRenderer::new(&[]))));

    let gen1 = luau(r#"return { onEnable = function() api.uiActions.set("gen.one", true) end }"#);
    let first = scheduler
        .stage_script(&gen1, PropHostAccess::Detached)
        .unwrap();
    scheduler.commit_staged(&first).unwrap();
    assert!(ui_actions.get_ui_action("gen.one"));

    let gen2 = luau(r#"return { onEnable = function() api.uiActions.set("gen.two", true) end }"#);
    let second = scheduler
        .stage_script(&gen2, PropHostAccess::Detached)
        .unwrap();
    scheduler.commit_staged(&second).unwrap();
    assert!(
        !ui_actions.get_ui_action("gen.one"),
        "replacement must revoke the previous generation's actions"
    );
    assert!(ui_actions.get_ui_action("gen.two"));

    scheduler.shutdown();
    assert!(
        !ui_actions.get_ui_action("gen.two"),
        "shutdown must revoke active generation actions"
    );
}
