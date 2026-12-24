//! Integration tests for language-independent cross-mod collaboration (`simoder.events`,
//! `simoder.interfaces`, and `simoder.proxy`) across Luau and QuickJS-NG VMs.

mod common;

use std::time::Instant;

use simoder_scripting::{FaultPolicy, PropHostAccess, ScriptScheduler, SimulationClockSample};

use common::{RecordingTickSink, js_def, luau_def};

#[test]
fn cross_mod_interfaces_events_and_mutable_proxies_work_across_luau_and_js() {
    let scheduler = ScriptScheduler::new(FaultPolicy::Regular);

    // Mod A (Luau): library exposing `math` interface + `taxUpdated` event
    let mod_a = luau_def(
        "author.economy-lib",
        r#"
            return {
                onEnable = function()
                    simoder.interfaces.register("economy", 1, {
                        add = function(a, b)
                            return a + b
                        end,
                        applyDamage = function(stateProxy, amount)
                            stateProxy.hp = stateProxy.hp - amount
                            return stateProxy.hp
                        end,
                    })
                    simoder.events.register("taxUpdated", {
                        version = 1,
                        description = "Emitted when tax changes",
                        expectsReturn = true,
                    })
                end,
                onTick = function(_)
                    local res = simoder.events.emit("taxUpdated", { rate = 9 })
                    if res.delivered == 1 and res.responses[1].value == "ack-9" then
                        simoder.log("luau-event-ok")
                    end
                end,
            }
        "#,
        vec![],
    );

    // Mod B (JS): consumer calling Luau library, mutating proxy, and subscribing to Luau event
    let mod_b = js_def(
        "author.city-ui",
        r#"
        let econ;
        let state;
        module.exports = {
            onEnable() {
                if (!simoder.interfaces.has("author.economy-lib", "economy", 1)) {
                    throw new Error("expected economy interface");
                }
                econ = simoder.interfaces.get("author.economy-lib", "economy", 1);
                const sum = econ.add(20, 22);
                if (sum !== 42) throw new Error("unexpected sum: " + sum);

                state = simoder.proxy({ hp: 100 });
                const remaining = econ.applyDamage(state, 35);
                if (remaining !== 65 || state.hp !== 65) {
                    throw new Error("proxy mutation failed: " + remaining + " / " + state.hp);
                }

                simoder.events.subscribe("author.economy-lib", "taxUpdated", (payload) => {
                    simoder.log("js-got-tax:" + payload.rate);
                    return "ack-" + payload.rate;
                });
                simoder.log("js-collab-ok");
            }
        };
        "#,
        vec![],
    );

    let gen_a = scheduler
        .stage_script(&mod_a, PropHostAccess::Detached)
        .unwrap();
    scheduler.commit_staged(&gen_a).unwrap();

    let gen_b = scheduler
        .stage_script(&mod_b, PropHostAccess::Detached)
        .unwrap();
    scheduler.commit_staged(&gen_b).unwrap();

    let mut sink = RecordingTickSink::new();
    let report = scheduler.tick_cycle(Instant::now(), SimulationClockSample::NoCity, &mut sink);
    assert!(
        report.faulted_mods.is_empty(),
        "unexpected faults: {:?}",
        report.faulted_mods
    );
    assert!(
        sink.logs.iter().any(|(_, line)| line == "js-got-tax:9"),
        "expected JS subscriber log, got: {:?}",
        sink.logs
    );
    assert!(
        sink.logs.iter().any(|(_, line)| line == "luau-event-ok"),
        "expected Luau emitter ack log, got: {:?}",
        sink.logs
    );
}

#[test]
fn hot_reload_retires_old_interface_generation_and_prevents_cycles() {
    let scheduler = ScriptScheduler::new(FaultPolicy::Regular);

    let lib_v1 = js_def(
        "author.lib",
        r#"
        module.exports = {
            onEnable() {
                simoder.interfaces.register("calc", 1, {
                    value() { return 1; },
                    pingBack(targetId) {
                        const other = simoder.interfaces.get(targetId, "consumer", 1);
                        return other.pong();
                    }
                });
            }
        };
        "#,
        vec![],
    );
    let gen1 = scheduler
        .stage_script(&lib_v1, PropHostAccess::Detached)
        .unwrap();
    scheduler.commit_staged(&gen1).unwrap();

    let consumer = js_def(
        "author.consumer",
        r#"
        let calc = simoder.interfaces.get("author.lib", "calc", 1);
        module.exports = {
            onEnable() {
                simoder.interfaces.register("consumer", 1, {
                    pong() { return "pong"; }
                });
            },
            onTick() {
                try {
                    const v = calc.value();
                    simoder.log("val:" + v);
                } catch (e) {
                    simoder.log("stale:" + e);
                    calc = simoder.interfaces.get("author.lib", "calc", 2);
                    simoder.log("rebound:" + calc.value());
                }
            }
        };
        "#,
        vec![],
    );
    let gen_c = scheduler
        .stage_script(&consumer, PropHostAccess::Detached)
        .unwrap();
    scheduler.commit_staged(&gen_c).unwrap();

    // Hot-reload author.lib to version 2
    let lib_v2 = js_def(
        "author.lib",
        r#"
        module.exports = {
            onEnable() {
                simoder.interfaces.register("calc", 2, {
                    value() { return 2; }
                });
            }
        };
        "#,
        vec![],
    );
    let gen2 = scheduler
        .stage_script(&lib_v2, PropHostAccess::Detached)
        .unwrap();
    scheduler.commit_staged(&gen2).unwrap();

    let mut sink = RecordingTickSink::new();
    let report = scheduler.tick_cycle(Instant::now(), SimulationClockSample::NoCity, &mut sink);
    assert!(
        report.faulted_mods.is_empty(),
        "unexpected faults: {:?}",
        report.faulted_mods
    );
    assert!(
        sink.logs.iter().any(|(_, line)| line.starts_with("stale:")),
        "expected stale handle error on old generation, got: {:?}",
        sink.logs
    );
    assert!(
        sink.logs.iter().any(|(_, line)| line == "rebound:2"),
        "expected rebound v2 value, got: {:?}",
        sink.logs
    );
}
