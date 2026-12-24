//! Unit tests for the bounded game-operation dispatcher and its request contract.

use super::*;
use crate::automation_scope::ScopeSource;

/// `load-city` accepts an optional `consentId` (camelCase) for the resume call
/// still rejects unknown members; the in-scope router packet ignores it.
#[test]
fn load_city_accepts_optional_consent_id_for_resume() {
    for packet in [
        r#"{"op":"load-city","regionId":6,"cityId":35,"cityUid":1027,"consentId":"c1"}"#,
        r#"{"op":"load-city","regionId":6,"cityId":35,"cityUid":1027}"#,
    ] {
        let request = serde_json::from_str::<ScopedOperation>(packet).unwrap();
        assert!(matches!(request, ScopedOperation::LoadCity { .. }));
    }
    assert!(
        serde_json::from_str::<ScopedOperation>(
            r#"{"op":"load-city","regionId":6,"cityId":35,"cityUid":1027,"consent_id":"c1"}"#,
        )
        .is_err()
    );
    let request = serde_json::from_str::<ScopedOperation>(
        r#"{"op":"load-city","regionId":6,"cityId":35,"cityUid":1027,"consentId":"c1"}"#,
    )
    .unwrap();
    assert_eq!(
        request
            .router_packet(Some(Scope::Exact(SandboxTarget::new(
                NonZeroU32::new(6).unwrap(),
                NonZeroU32::new(35).unwrap(),
                NonZeroU32::new(1027).unwrap(),
            ))))
            .unwrap()
            .as_deref(),
        Some(r#"{"op":"load-city","target":{"cityId":35,"cityUid":1027,"regionId":6}}"#)
    );
}

#[test]
fn scoped_schema_allows_only_named_front_end_work_and_status() {
    for (packet, expected) in [
        (r#"{"op":"enter-menu"}"#, Some(r#"{"op":"enter-menu"}"#)),
        (
            r#"{"op":"ui-action","action":"intro.skip","enabled":true}"#,
            Some(r#"{"action":"intro.skip","enabled":true,"op":"ui-action"}"#),
        ),
        (
            r#"{"op":"operation-status","operationId":"0000000100000001"}"#,
            None,
        ),
    ] {
        let request = serde_json::from_str::<ScopedOperation>(packet).unwrap();
        if let ScopedOperation::OperationStatus { operation_id } = request {
            assert_eq!(operation_id.wire(), "0000000100000001");
        }
        assert_eq!(request.router_packet(None).unwrap().as_deref(), expected);
    }
    for invalid in [
        r#"{"op":"enter-menu","extra":true}"#,
        r#"{"op":"operation-status","operationId":"1"}"#,
        r#"{"op":"operation-status","operationId":"0000000000000001"}"#,
        r#"{"op":"load-city","regionId":0,"cityId":2}"#,
        r#"{"op":"save-before-exit"}"#,
    ] {
        assert!(serde_json::from_str::<ScopedOperation>(invalid).is_err());
    }
}

/// A capture receipt is only ever addressed by the renderer's own canonical identifier.
#[test]
fn capture_status_reads_only_a_canonical_capture_identifier() {
    let request = serde_json::from_str::<ScopedOperation>(
        r#"{"op":"capture-status","captureId":"0000000100000002"}"#,
    )
    .unwrap();
    match request {
        ScopedOperation::CaptureStatus { capture_id } => {
            assert_eq!(capture_id, 0x0000_0001_0000_0002);
        }
        _ => panic!("capture-status must decode into its own operation"),
    }
    for invalid in [
        r#"{"op":"capture-status","captureId":"1"}"#,
        r#"{"op":"capture-status","captureId":"0000000000000000"}"#,
        r#"{"op":"capture-status","captureId":"not-a-capture"}"#,
        r#"{"op":"capture-status"}"#,
    ] {
        assert!(serde_json::from_str::<ScopedOperation>(invalid).is_err());
    }
}

#[test]
fn load_uses_only_the_configured_region_box_and_uid() {
    let sandbox =
        serde_json::from_str::<SandboxTarget>(r#"{"regionId":6,"cityId":34,"cityUid":1026}"#)
            .unwrap();
    let correct =
        serde_json::from_str::<ScopedOperation>(r#"{"op":"load-city","regionId":6,"cityId":34}"#)
            .unwrap();
    assert!(correct.requires_sandbox());
    assert!(correct.router_packet(None).is_err());
    let approved = correct
        .router_packet(Some(Scope::Exact(sandbox)))
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&approved).unwrap()["target"]["cityUid"],
        1026
    );
    for request in [
        r#"{"op":"load-city","regionId":7,"cityId":34}"#,
        r#"{"op":"load-city","regionId":6,"cityId":35}"#,
        r#"{"op":"load-city","regionId":6,"cityId":34,"cityUid":1027}"#,
    ] {
        let requested = serde_json::from_str::<ScopedOperation>(request).unwrap();
        assert!(
            requested
                .router_packet(Some(Scope::Exact(sandbox)))
                .is_err()
        );
    }
    let no_authority = dispatch(
        br#"{"op":"load-city"}"#,
        100,
        true,
        |_, _, _| unreachable!(),
    );
    assert!(matches!(no_authority, Err(DispatchError::Unavailable(_))));
}

/// A sandbox-class scope admits any complete requested target; an exact scope stays pinned.
///
/// The host has no game-side region data at admission, so the class case defers the
/// `region.sandbox`/claimed/unique/UID checks to the router on the game thread. A non-Sandbox target
/// is therefore denied in both modes by the router's unchanged `verifySandboxCity` check, while the
/// exact scope still refuses a non-configured target at admission with the established message.
#[test]
fn sandbox_class_load_admission_allows_any_complete_target_while_exact_scope_stays_pinned() {
    let configured =
        serde_json::from_str::<SandboxTarget>(r#"{"regionId":6,"cityId":34,"cityUid":1026}"#)
            .unwrap();
    let requested: ScopedOperation =
        serde_json::from_str(r#"{"op":"load-city","regionId":7,"cityId":35,"cityUid":1030}"#)
            .unwrap();
    assert!(requested.requires_sandbox());

    // class off (exact scope): a non-configured target is still refused with the established text.
    assert_eq!(
        requested.router_packet(Some(Scope::Exact(configured))),
        Err(PacketRefusal::Denied(
            "The requested city is outside the configured automation Sandbox (an exact city scope admits only its configured regionId/cityId/cityUid; use a sandboxClass-only automation scope to load any claimed Sandbox city)"
        ))
    );
    // class on: the same target is admitted with its own identity; the router validates it.
    let admitted = requested
        .router_packet(Some(Scope::SandboxClass))
        .expect("a sandbox-class scope admits a non-configured target")
        .expect("load-city carries a packet");
    assert_eq!(
        serde_json::from_str::<Value>(&admitted).unwrap(),
        json!({"op":"load-city", "target":{"regionId":7,"cityId":35,"cityUid":1030}})
    );

    // A sandbox-class load must name the complete target: no configured UID can fill a missing one.
    let incomplete: ScopedOperation =
        serde_json::from_str(r#"{"op":"load-city","regionId":7,"cityId":35}"#).unwrap();
    assert_eq!(
        incomplete.router_packet(Some(Scope::SandboxClass)),
        Err(PacketRefusal::Denied(
            "A sandbox-class load requires regionId, cityId and cityUid"
        ))
    );
    // No scope at all is denied in either mode.
    assert_eq!(
        requested.router_packet(None),
        Err(PacketRefusal::Denied(
            "No automation Sandbox is configured in Simoder"
        ))
    );

    // The configured exact target remains admitted in exact scope, including a request that omits
    // the configured city UID.
    let pinned: ScopedOperation =
        serde_json::from_str(r#"{"op":"load-city","regionId":6,"cityId":34}"#).unwrap();
    let pinned_packet = pinned
        .router_packet(Some(Scope::Exact(configured)))
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&pinned_packet).unwrap(),
        json!({"op":"load-city", "target":configured})
    );

    // The city-scope publish target follows the admitted identity.
    assert_eq!(
        requested.load_dispatch_target(Some(Scope::SandboxClass)),
        Some(
            serde_json::from_str::<SandboxTarget>(r#"{"regionId":7,"cityId":35,"cityUid":1030}"#)
                .unwrap()
        )
    );
    assert_eq!(
        pinned.load_dispatch_target(Some(Scope::Exact(configured))),
        Some(configured)
    );
    assert_eq!(
        ScopedOperation::SaveCity {}.load_dispatch_target(Some(Scope::Exact(configured))),
        None
    );
}

/// Fixed actions in a sandbox-class scope carry the class marker instead of a fixed city.
///
/// The router resolves the finalized active city on the game thread, then runs the same
/// `requireActiveSandbox`/`verifySandboxCity` validation. Exact packets keep their configured
/// target and bytes.
#[test]
fn sandbox_class_fixed_actions_delegate_the_active_city_check_to_the_router() {
    let configured =
        serde_json::from_str::<SandboxTarget>(r#"{"regionId":6,"cityId":34,"cityUid":1026}"#)
            .unwrap();
    for (request, op) in [
        (r#"{"op":"save-city"}"#, "save-city"),
        (r#"{"op":"return-to-menu"}"#, "return-to-menu"),
        (r#"{"op":"close-game"}"#, "close-game"),
    ] {
        let operation: ScopedOperation = serde_json::from_str(request).unwrap();
        let exact = operation
            .router_packet(Some(Scope::Exact(configured)))
            .unwrap()
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&exact).unwrap(),
            json!({"op": op, "target": configured})
        );
        let class = operation
            .router_packet(Some(Scope::SandboxClass))
            .unwrap()
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&class).unwrap(),
            json!({"op": op, "sandboxClass": true})
        );
        assert_eq!(
            operation.router_packet(None),
            Err(PacketRefusal::Denied(
                "No automation Sandbox is configured in Simoder"
            ))
        );
    }

    let exit = ScopedOperation::ReturnToMenu {};
    assert_eq!(
        serde_json::from_str::<Value>(&exit.prepare_exit_save(Some(Scope::SandboxClass)).unwrap())
            .unwrap(),
        json!({"op":"save-before-exit", "sandboxClass": true})
    );
    assert_eq!(
        serde_json::from_str::<Value>(
            &exit
                .prepare_exit_save(Some(Scope::Exact(configured)))
                .unwrap()
        )
        .unwrap(),
        json!({"op":"save-before-exit", "target": configured})
    );

    let select: ScopedOperation = serde_json::from_str(
        r#"{"op":"select-tool","toolId":7,"deselect":false,"roadDrawType":null}"#,
    )
    .unwrap();
    let select_class = serde_json::from_str::<Value>(
        &select
            .router_packet(Some(Scope::SandboxClass))
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(select_class["sandboxClass"], true);
    assert!(select_class.get("target").is_none());
    let select_exact = serde_json::from_str::<Value>(
        &select
            .router_packet(Some(Scope::Exact(configured)))
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(select_exact["target"]["cityUid"], 1026);

    let camera: ScopedOperation =
        serde_json::from_str(r#"{"op":"move-camera","x":10,"y":50,"z":-12,"rotate":90}"#).unwrap();
    let camera_class = serde_json::from_str::<Value>(
        &camera
            .router_packet(Some(Scope::SandboxClass))
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(camera_class["sandboxClass"], true);
    assert!(camera_class.get("target").is_none());
    let camera_exact = serde_json::from_str::<Value>(
        &camera
            .router_packet(Some(Scope::Exact(configured)))
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(camera_exact["target"]["cityUid"], 1026);
}

#[test]
fn camera_move_requires_a_local_scope_and_finite_engine_coordinates() {
    let sandbox =
        serde_json::from_str::<SandboxTarget>(r#"{"regionId":6,"cityId":34,"cityUid":1026}"#)
            .unwrap();
    let camera = serde_json::from_str::<ScopedOperation>(
        r#"{"op":"move-camera","x":10,"y":50,"z":-12,"rotate":90}"#,
    )
    .unwrap();
    assert!(camera.requires_sandbox());
    assert!(camera.router_packet(None).is_err());
    let packet = camera
        .router_packet(Some(Scope::Exact(sandbox)))
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&packet).unwrap()["target"]["cityUid"],
        1026
    );

    let overflow =
        serde_json::from_str::<ScopedOperation>(r#"{"op":"move-camera","x":1e60,"y":50,"z":-12}"#);
    assert!(
        overflow.is_err()
            || overflow
                .unwrap()
                .router_packet(Some(Scope::Exact(sandbox)))
                .is_err()
    );
    assert!(matches!(
        dispatch(
            br#"{"op":"move-camera"}"#,
            100,
            true,
            |_, _, _| unreachable!()
        ),
        Err(DispatchError::Unavailable(_))
    ));
}

#[test]
fn menu_return_requires_a_confirmed_save_and_a_fresh_permit() {
    let sandbox =
        serde_json::from_str::<SandboxTarget>(r#"{"regionId":6,"cityId":34,"cityUid":1026}"#)
            .unwrap();
    let request = ScopedOperation::ReturnToMenu {};
    assert!(request.requires_sandbox());
    assert!(request.router_packet(None).is_err());
    let prepare = request
        .prepare_exit_save(Some(Scope::Exact(sandbox)))
        .unwrap();
    assert_eq!(
        ScopedOperation::CloseGame {}.prepare_exit_save(Some(Scope::Exact(sandbox))),
        Some(prepare.clone())
    );
    assert_eq!(
        serde_json::from_str::<Value>(&prepare).unwrap(),
        json!({"op":"save-before-exit", "target":sandbox})
    );

    let failed_save = r#"{"ok":false,"dispatched":true,"error":"save unconfirmed"}"#;
    let reply = exit_after_save(
        "save",
        "exit",
        || panic!("checked exit authority after a failed save"),
        |packet| {
            assert_eq!(packet, "save");
            Ok(failed_save.into())
        },
    )
    .unwrap();
    assert_eq!(reply, failed_save);

    let confirm = r#"{"ok":true,"result":{"saved":true,"cityUid":"1026"}}"#;
    let reply = exit_after_save(
        "save",
        "exit",
        || false,
        |packet| {
            assert_eq!(packet, "save");
            Ok(confirm.into())
        },
    )
    .unwrap();
    let result = &serde_json::from_str::<Value>(&reply).unwrap()["result"];
    assert_eq!(result["saved"], true);
    assert_eq!(result["queued"], false);
    assert_eq!(result["exitDispatchState"], "cancelled");

    let mut calls = Vec::new();
    let reply = exit_after_save(
        "save",
        "exit",
        || true,
        |packet| {
            calls.push(packet.to_owned());
            Ok(if packet == "save" {
                confirm.into()
            } else {
                r#"{"ok":true,"result":{"queued":true}}"#.into()
            })
        },
    )
    .unwrap();
    assert_eq!(calls, ["save", "exit"]);
    assert_eq!(
        serde_json::from_str::<Value>(&reply).unwrap()["result"]["queued"],
        true
    );
}

/// Unknown fields, unrestricted commands and unavailable seams never call the game.
#[test]
fn refuses_unsupported_requests_before_dispatch() {
    for request in [
        br#"{"op":"observe","script":"dangerous"}"#.as_slice(),
        br#"{"op":"eval-ui-bridge","method":"PostGameCommand","verb":"anything"}"#,
        br#"{"op":"eval-ui-bridge","method":"RequestGameData","verb":"CreateRegion/example"}"#,
        br#"{"op":"capture-frame","target":"console"}"#,
        br#"{"op":"drag","captureId":"stale"}"#,
        br#"{"op":"load-city","regionId":1,"cityId":2,"argument":"3"}"#,
        br#"{"op":"enter-menu"}"#,
        br#"{"op":"ui-action","action":"intro.skip","enabled":true}"#,
    ] {
        assert!(
            dispatch(request, 100, false, |_, _, _| panic!(
                "packet reached evaluator"
            ))
            .is_err()
        );
    }
}

/// Accepted calls use the embedded function and a bounded deadline.
#[test]
fn executor_errors_and_unavailable_reasons_are_preserved() {
    let captured = dispatch(
        br#"{"op":"capture-frame","target":"auto"}"#,
        100,
        false,
        |_, _, _| unreachable!(),
    );
    assert!(matches!(
        captured,
        Err(DispatchError::Unavailable("no_frame"))
    ));

    let failed = dispatch(br#"{"op":"observe"}"#, 100, false, |_, _, _| {
        Err("executor fault".into())
    });
    assert!(matches!(failed, Err(DispatchError::Executor(message)) if message == "executor fault"));
}

/// World postconditions are read-only observations of the active city, so they need no permit.
#[test]
fn world_postcondition_observations_reach_the_router() {
    for request in [
        br#"{"op":"zone-lots"}"#.as_slice(),
        br#"{"op":"unit-snapshot"}"#,
    ] {
        let reply = dispatch(request, 100, false, |script, args, _| {
            assert_eq!(script, ROUTER);
            assert!(args.contains("\"zone-lots\"") || args.contains("\"unit-snapshot\""));
            Ok(r#"{"ok":true,"result":{}}"#.into())
        });
        assert!(reply.is_ok());
    }
    for request in [
        br#"{"op":"zone-lots","argument":"residential"}"#.as_slice(),
        br#"{"op":"unit-snapshot","limit":1}"#,
    ] {
        assert!(matches!(
            dispatch(request, 100, false, |_, _, _| panic!(
                "unknown field reached the router"
            )),
            Err(DispatchError::Invalid)
        ));
    }
}

#[test]
fn unit_definition_tgi_json_gains_optional_target_symbol() {
    let reply = dispatch(
        br#"{"op":"world-unit","regionId":6,"cityId":34,"argument":"0,1"}"#,
        100,
        false,
        |_, _, _| {
            Ok(r#"{"ok":true,"result":{"unitRef":"0,1","target":"00B1B104:40E0C000:BBF240B9","nested":[{"definitionTgi":"00B1B104:61EFC000:719436BD"},{"definitionTgi":"00B1B104:12345678:9ABCDEF0"}]}}"#.into())
        },
    )
    .expect("enriched reply");
    let value: Value = serde_json::from_str(&reply).expect("reply json");
    assert_eq!(value["result"]["targetSymbol"], "building.water_tower");
    assert_eq!(
        value["result"]["nested"][0]["targetSymbol"],
        "building.sanitizer"
    );
    assert!(value["result"]["nested"][1].get("targetSymbol").is_none());
    assert!(value["result"]["nested"][1].get("definitionTgi").is_some());

    let unchanged = r#"{"ok":true,"result":{"unitRef":"0,1","propKey":"synthetic"}}"#;
    assert_eq!(enrich_symbol_fields(unchanged), unchanged);
    assert_eq!(enrich_symbol_fields("not json"), "not json");
}

/// The caller can supply request data only.
#[test]
fn dispatch_owns_the_script_and_deadline() {
    let response = dispatch(
        br#"{"op":"observe"}"#,
        u32::MAX,
        false,
        |script, args, timeout| {
            assert_eq!(script, ROUTER);
            assert_eq!(args, r#"{"op":"observe"}"#);
            assert_eq!(timeout, MAX_TIMEOUT_MS);
            Ok(r#"{"ok":true,"result":{}}"#.into())
        },
    );
    assert!(response.is_ok());
}

#[test]
fn game_operation_limits_are_configurable_and_report_effective_caps() {
    let bounds = GameOperationLimits::from_values(Some("128000"), Some("60000"));
    assert_eq!(bounds.max_request_bytes, 128_000);
    assert_eq!(bounds.max_timeout_ms, 60_000);
    let clamped = GameOperationLimits::from_values(Some("0"), Some("999999"));
    assert_eq!(clamped.max_request_bytes, MIN_REQUEST_BYTES);
    assert_eq!(clamped.max_timeout_ms, MAX_TIMEOUT_SAFETY_MS);
    let defaults = GameOperationLimits::from_values(None, None);
    assert_eq!(defaults.max_request_bytes, MAX_REQUEST_BYTES);
    assert_eq!(defaults.max_timeout_ms, MAX_TIMEOUT_MS);

    // A caller-requested timeout above the configurable cap is clamped and reported.
    let reply = dispatch_with_limits(
        br#"{"op":"observe"}"#,
        u32::MAX,
        false,
        |_, _, timeout| {
            assert_eq!(timeout, 60_000);
            Ok(r#"{"ok":true,"result":{}}"#.into())
        },
        bounds,
    );
    assert!(reply.is_ok());

    // An oversized request names the effective cap instead of a generic invalid error.
    let oversized = vec![b' '; 128_001];
    assert!(matches!(
        dispatch_with_limits(
            &oversized,
            100,
            false,
            |_, _, _| panic!("must not reach router"),
            bounds
        ),
        Err(DispatchError::RequestTooLarge {
            max_request_bytes: 128_000
        })
    ));

    // Capabilities advertises the effective request/timeout policy.
    let caps = dispatch_with_limits(
        br#"{"op":"capabilities"}"#,
        100,
        false,
        |_, _, _| panic!("capabilities must not reach router"),
        bounds,
    )
    .expect("capabilities reply");
    let value: Value = serde_json::from_str(&caps).unwrap();
    assert_eq!(value["result"]["limits"]["maxRequestBytes"], 128_000);
    assert_eq!(value["result"]["limits"]["maxTimeoutMs"], 60_000);
}

/// Build a probe scope from one declaration origin and a placeholder exact target.
fn probe_scope(source: ScopeSource) -> AutomationScope {
    AutomationScope {
        scope: Scope::Exact(
            serde_json::from_str::<SandboxTarget>(r#"{"regionId":6,"cityId":34,"cityUid":1026}"#)
                .unwrap(),
        ),
        source,
    }
}

/// The startup probe names every route the MCP catalog filters its tools against.
#[test]
fn route_catalogue_probe_names_the_advertised_and_blocked_routes() {
    let configured = probe_scope(ScopeSource::Config);
    let ready = route_catalogue_probe(Some(&configured), true);
    for route in [
        "observe",
        "regions",
        "world-units",
        "eval-ui-bridge",
        "enter-menu",
        "ui-action",
        "operation-status",
        "load-city",
        "save-city",
        "capture-frame",
    ] {
        assert!(ready.contains(route), "{route} missing from {ready}");
    }
    for advertised in ["claim-city", "create-sandbox-region"] {
        assert!(
            ready.contains(advertised),
            "{advertised} missing from {ready}"
        );
    }
    let cold = route_catalogue_probe(None, false);
    let cold_advertised = cold.split(" sandbox=").next().unwrap_or_default();
    assert!(!cold_advertised.contains("load-city"));
    assert!(!cold_advertised.contains("capture-frame"));
    assert!(cold_advertised.contains("enter-menu"));
    assert!(cold.contains("sandbox=unconfigured"));
    assert!(cold.contains("capture-frame=after-renderer"));
}

/// The probe names the declaration that armed the mutation routes, environment first.
#[test]
fn route_catalogue_probe_reports_the_scope_origin() {
    let configured = probe_scope(ScopeSource::Config);
    let config = route_catalogue_probe(Some(&configured), false);
    assert!(config.contains("sandbox=configured(config)"), "{config}");
    let environment_scope = probe_scope(ScopeSource::Environment);
    let environment = route_catalogue_probe(Some(&environment_scope), false);
    assert!(
        environment.contains("sandbox=configured(env)"),
        "{environment}"
    );
    let unconfigured = route_catalogue_probe(None, false);
    assert!(unconfigured.contains("sandbox=unconfigured"));
    assert!(!unconfigured.contains("configured("), "{unconfigured}");

    let class = AutomationScope {
        scope: Scope::SandboxClass,
        source: ScopeSource::Config,
    };
    let class_probe = route_catalogue_probe(Some(&class), false);
    assert!(
        class_probe.contains("sandbox=class(config)"),
        "{class_probe}"
    );
    assert!(class_probe.contains("load-city"), "{class_probe}");
}

/// The `capabilities` reply is the contract the MCP catalog filters its tools against.
#[test]
fn capabilities_advertise_the_catalogued_routes() {
    let reply = dispatch(br#"{"op":"capabilities"}"#, 1, true, |_, _, _| {
        Ok(String::new())
    })
    .expect("capabilities reply");
    let value: Value = serde_json::from_str(&reply).expect("capabilities JSON");
    let result = &value["result"];
    let listed = |name: &str| {
        result[name]
            .as_array()
            .expect("route array")
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
    };
    let routes = listed("routes");
    for route in ROUTED {
        assert!(routes.contains(route), "missing route {route}");
    }
    let authorized = listed("authorizedRoutes");
    for route in AUTHORIZED_ROUTES
        .iter()
        .copied()
        .chain(SANDBOX_ROUTES.iter().copied())
    {
        assert!(
            authorized.contains(&route),
            "missing authorized route {route}"
        );
    }
    assert_eq!(result["ownedCaptureReceipts"], true);
    assert_eq!(result["captureFrame"], "no_frame");

    let unconfigured = dispatch(br#"{"op":"capabilities"}"#, 1, false, |_, _, _| {
        Ok(String::new())
    })
    .expect("capabilities reply");
    let unconfigured: Value = serde_json::from_str(&unconfigured).expect("capabilities JSON");
    let blocked = unconfigured["result"]["blockedMissingScope"]
        .as_array()
        .expect("blocked scope array");
    assert!(blocked.iter().any(|operation| operation == "load-city"));
}

/// The exact native-session envelope the MCP client submits for one observation route.
///
/// The client sends only the members its named operation declares. The host still tolerates an
/// explicit `null` for an unused member (see
/// [`unused_envelope_members_are_tolerated_only_as_absent`]), but the normalized client envelope
/// never carries one.
fn mcp_native_session_packet(operation: &str) -> Value {
    match operation {
        "region-details" => json!({ "op": "region-details", "regionId": 6 }),
        "world-units" => {
            json!({ "op": "world-units", "regionId": 6, "cityId": 34, "argument": "0,32" })
        }
        "world-unit" => {
            json!({ "op": "world-unit", "regionId": 6, "cityId": 34, "argument": "0,1" })
        }
        _ => json!({ "op": operation }),
    }
}

/// The packet the MCP client submits for one advertised route name.
fn mcp_route_packet(route: &str) -> Option<Value> {
    Some(match route {
        "observe" | "regions" | "region-templates" | "region-details" | "world-units"
        | "world-unit" => mcp_native_session_packet(route),
        "region-diagnostics" => json!({ "op": "region-diagnostics" }),
        "region-runtime" => json!({ "op": "region-runtime" }),
        "region-validate" => json!({ "op": "region-validate", "modId": "example.region" }),
        "region-metadata" => json!({ "op": "region-metadata" }),
        "mod-settings-get" => json!({ "op": "mod-settings-get", "modId": "simoder.example" }),
        "mod-settings-set" => json!({
            "op": "mod-settings-set", "modId": "simoder.example",
            "values": { "k": 1 }, "merge": false
        }),
        "mod-settings-reset" => json!({ "op": "mod-settings-reset", "modId": "simoder.example" }),
        "zone-lots" => json!({ "op": "zone-lots" }),
        "unit-snapshot" => json!({ "op": "unit-snapshot" }),
        "capture-frame" => json!({ "op": "capture-frame", "target": "auto" }),
        "get-build-tools" => json!({ "op": "get-build-tools", "category": null }),
        "inspect-ui-tree" => json!({
            "op": "inspect-ui-tree", "controlId": null, "maxDepth": 3,
            "visibleOnly": true, "maxNodes": 120
        }),
        "query-ui-dom" => json!({
            "op": "query-ui-dom", "selector": "body", "limit": 32,
            "includeComputedStyle": true
        }),
        "simoder-ui-state" => json!({ "op": "simoder-ui-state" }),
        "bridge-telemetry" => json!({ "op": "bridge-telemetry", "channel": null }),
        "eval-ui-bridge" => json!({
            "op": "eval-ui-bridge", "method": "RequestGameData", "verb": "LatestBox"
        }),
        "enter-menu" => json!({ "op": route }),
        "ui-action" => json!({"op":"ui-action", "action":"intro.skip", "enabled":true}),
        "operation-status" => json!({
            "op": "operation-status", "operationId": "0000000100000001"
        }),
        "load-city" => json!({ "op": "load-city", "regionId": 6, "cityId": 34 }),
        "create-sandbox-region" => {
            json!({ "op": "create-sandbox-region", "templateId": 4096, "regionName": "Test Region" })
        }
        "claim-city" => {
            json!({ "op": "claim-city", "regionId": 6, "cityId": 34, "cityName": "Test City" })
        }
        "save-city" | "return-to-menu" | "close-game" => json!({ "op": route }),
        "move-camera" => json!({
            "op": "move-camera", "x": 10, "y": 50, "z": -12, "rotate": null
        }),
        "select-tool" => json!({
            "op": "select-tool", "toolId": null, "deselect": true, "roadDrawType": null
        }),
        _ => return None,
    })
}

/// Every name the host advertises has a dispatch entry and reaches that handler.
///
/// The catalog filters MCP tools against `advertised=[…]`, so a name that the probe lists but
/// the dispatcher does not recognize would hide a tool that always fails. The advertised set
/// is therefore compared against the dispatch table and each name is submitted with the exact
/// packet shape the MCP client uses; only `Invalid` ("Unrecognized or invalid game
/// operation") proves a missing handler.
#[test]
fn advertised_route_names_match_the_dispatch_table() {
    let mut dispatchable: Vec<&str> = ROUTED.to_vec();
    dispatchable.extend_from_slice(AUTHORIZED_ROUTES);
    dispatchable.extend_from_slice(SANDBOX_ROUTES);
    dispatchable.push(CAPTURE_FRAME);
    for (scope, capture_ready) in [
        (Some(probe_scope(ScopeSource::Config)), false),
        (Some(probe_scope(ScopeSource::Environment)), true),
        (None, false),
    ] {
        let probe = route_catalogue_probe(scope.as_ref(), capture_ready);
        let advertised = probe
            .split_once("advertised=[")
            .and_then(|(_, rest)| rest.split_once(']'))
            .map(|(list, _)| list)
            .unwrap_or_else(|| panic!("probe has no advertised list: {probe}"));
        for route in advertised.split(',').filter(|route| !route.is_empty()) {
            assert!(
                dispatchable.contains(&route),
                "advertised route {route} has no dispatch entry"
            );
            let packet = mcp_route_packet(route)
                .unwrap_or_else(|| panic!("advertised route {route} has no request shape"));
            let sandbox = scope.is_some() && SANDBOX_ROUTES.contains(&route);
            let reply = dispatch(packet.to_string().as_bytes(), 100, sandbox, |_, _, _| {
                Ok(r#"{"ok":true,"result":{}}"#.into())
            });
            assert!(
                !matches!(reply, Err(DispatchError::Invalid)),
                "advertised route {route} is rejected as unrecognized: {reply:?}"
            );
        }
    }
}

/// `region-diagnostics` is a read-only Simoder-side route: it needs no sandbox/permit, never reaches
/// the game evaluator, and returns the bounded ring snapshot envelope.
#[test]
fn region_diagnostics_route_is_read_only_bounded_and_never_uses_the_game_router() {
    assert!(ROUTED.contains(&REGION_DIAGNOSTICS));
    for sandbox_configured in [false, true] {
        let reply = dispatch(
            br#"{"op":"region-diagnostics"}"#,
            100,
            sandbox_configured,
            |_, _, _| panic!("region-diagnostics must not call the game router"),
        )
        .expect("region-diagnostics reply");
        let parsed: Value = serde_json::from_str(&reply).expect("diagnostics JSON envelope");
        assert_eq!(parsed["ok"], true);
        let result = &parsed["result"];
        assert_eq!(result["available"], true);
        assert!(
            result["capacity"]
                .as_u64()
                .is_some_and(|capacity| capacity >= 1)
        );
        let capacity = result["capacity"].as_u64().unwrap_or(0);
        let count = result["count"].as_u64().unwrap_or(u64::MAX);
        assert!(
            count <= capacity,
            "count {count} must not exceed capacity {capacity}"
        );
        assert!(result["entries"].is_array(), "entries array: {result}");
        assert!(
            reply.len() < 64 * 1024,
            "bounded diagnostics reply must stay below 64 KiB, got {} bytes",
            reply.len()
        );
    }
}

/// `region-runtime` and `region-metadata` are read-only Simoder-side routes: they need no
/// sandbox/permit, never reach the game evaluator, and reject malformed sampling/filter inputs.
#[test]
fn region_runtime_and_metadata_routes_are_read_only_and_never_call_game_router() {
    assert!(ROUTED.contains(&REGION_RUNTIME));
    assert!(ROUTED.contains(&REGION_METADATA));
    for sandbox_configured in [false, true] {
        for request in [
            br#"{"op":"region-runtime"}"#.as_slice(),
            br#"{"op":"region-runtime","sampleX":1.5,"sampleY":-2.5}"#,
        ] {
            let reply = dispatch(request, 100, sandbox_configured, |_, _, _| {
                panic!("region-runtime must not call the game router")
            })
            .expect("region-runtime reply");
            let parsed: Value = serde_json::from_str(&reply).expect("runtime JSON envelope");
            assert_eq!(parsed["ok"], true);
            let result = &parsed["result"];
            assert_eq!(result["heightBuffers"]["available"], false);
        }
        for request in [
            br#"{"op":"region-metadata"}"#.as_slice(),
            br#"{"op":"region-metadata","template":"example"}"#,
        ] {
            let reply = dispatch(request, 100, sandbox_configured, |_, _, _| {
                panic!("region-metadata must not call the game router")
            })
            .expect("region-metadata reply");
            let parsed: Value = serde_json::from_str(&reply).expect("metadata JSON envelope");
            assert_eq!(parsed["ok"], true);
            assert!(parsed["result"].is_object(), "metadata result: {parsed}");
            assert_eq!(parsed["result"]["modSettings"]["available"], true);
        }
    }
    for invalid in [
        br#"{"op":"region-runtime","sampleX":1.5}"#.as_slice(),
        br#"{"op":"region-runtime","sampleY":1.5}"#,
        br#"{"op":"region-runtime","sampleX":1e400,"sampleY":1.0}"#,
        br#"{"op":"region-metadata","template":""}"#,
    ] {
        assert!(
            matches!(
                dispatch(invalid, 100, false, |_, _, _| panic!(
                    "invalid region request reached the game router"
                )),
                Err(DispatchError::Invalid)
            ),
            "{invalid:?} must be rejected as invalid"
        );
    }
}

/// `region-validate` fails closed on traversal and never reaches the game router.
#[test]
fn region_validate_route_rejects_traversal_and_never_calls_game_router() {
    assert!(ROUTED.contains(&REGION_VALIDATE));
    for sandbox_configured in [false, true] {
        let reply = dispatch(
            br#"{"op":"region-validate","modId":"../escape"}"#,
            100,
            sandbox_configured,
            |_, _, _| panic!("region-validate must not call the game router"),
        );
        assert!(
            matches!(reply, Err(DispatchError::Unavailable(_))),
            "traversal modId must fail closed: {reply:?}"
        );
    }
}

/// The native-session envelope must dispatch the operation it names, with its unused members
/// removed before the per-operation `deny_unknown_fields` decode.
#[test]
fn native_session_envelope_dispatches_the_named_observation() {
    for (operation, expected) in [
        ("observe", json!({ "op": "observe" })),
        ("regions", json!({ "op": "regions" })),
        ("region-templates", json!({ "op": "region-templates" })),
        (
            "region-details",
            json!({ "op": "region-details", "regionId": 6 }),
        ),
        (
            "world-units",
            json!({ "op": "world-units", "regionId": 6, "cityId": 34, "argument": "0,32" }),
        ),
        (
            "world-unit",
            json!({ "op": "world-unit", "regionId": 6, "cityId": 34, "argument": "0,1" }),
        ),
    ] {
        let envelope = mcp_native_session_packet(operation);
        let reply = dispatch(
            envelope.to_string().as_bytes(),
            100,
            false,
            |script, args, _| {
                assert_eq!(script, ROUTER);
                let packet: Value = serde_json::from_str(args).expect("router packet");
                assert_eq!(packet, expected);
                Ok(r#"{"ok":true,"result":{}}"#.into())
            },
        );
        assert!(
            reply.is_ok(),
            "{operation} envelope must dispatch: {reply:?}"
        );
    }
}

/// A field the named operation does not declare is still refused unless it is absent (`null`).
#[test]
fn unused_envelope_members_are_tolerated_only_as_absent() {
    for request in [
        br#"{"op":"regions","regionId":6}"#.as_slice(),
        br#"{"op":"observe","regionId":null,"script":"dangerous"}"#,
        br#"{"op":"region-details","regionId":null}"#,
    ] {
        assert!(matches!(
            dispatch(request, 100, false, |_, _, _| panic!(
                "packet reached evaluator"
            )),
            Err(DispatchError::Invalid)
        ));
    }
}

/// The scoped packets the MCP client submits decode to the named host operations.
#[test]
fn mcp_scoped_packets_decode_to_their_operations() {
    for (packet, sandbox) in [
        (r#"{"op":"capture-frame","target":"auto"}"#, false),
        (r#"{"op":"capture-frame","target":"game"}"#, false),
        (
            r#"{"op":"capture-status","captureId":"0000000000000004"}"#,
            false,
        ),
        (r#"{"op":"enter-menu"}"#, false),
        (
            r#"{"op":"ui-action","action":"intro.skip","enabled":true}"#,
            false,
        ),
        (
            r#"{"op":"operation-status","operationId":"0000000100000001"}"#,
            false,
        ),
        (
            r#"{"op":"load-city","regionId":6,"cityId":34,"cityUid":1026}"#,
            true,
        ),
        (
            r#"{"op":"load-city","regionId":6,"cityId":34,"cityUid":null}"#,
            true,
        ),
        (r#"{"op":"save-city"}"#, true),
        (r#"{"op":"return-to-menu"}"#, true),
        (r#"{"op":"close-game"}"#, true),
        (
            r#"{"op":"move-camera","x":10,"y":50,"z":-12,"rotate":null}"#,
            true,
        ),
        (
            r#"{"op":"select-tool","toolId":null,"deselect":true,"roadDrawType":null}"#,
            true,
        ),
    ] {
        let request: ScopedOperation =
            serde_json::from_str(packet).unwrap_or_else(|error| panic!("{packet}: {error}"));
        assert_eq!(request.requires_sandbox(), sandbox, "{packet}");
    }
}

/// The negotiated contract and the per-operation readiness catalogue are the client's gate.
#[test]
fn capabilities_publish_the_negotiated_contract_and_readiness() {
    let reply = dispatch(br#"{"op":"capabilities"}"#, 1, true, |_, _, _| {
        Ok(String::new())
    })
    .expect("capabilities reply");
    let value: Value = serde_json::from_str(&reply).expect("capabilities JSON");
    let result = &value["result"];
    assert_eq!(result["contractVersion"], CONTRACT_VERSION);
    assert_eq!(result["moduleLifecycleAbi"], 2);

    let operations = result["operations"].as_array().expect("readiness array");
    let entry = |name: &str| {
        operations
            .iter()
            .find(|entry| entry["operation"] == name)
            .unwrap_or_else(|| panic!("{name} missing from readiness catalogue"))
    };
    // Ready operations carry no reason; the sandbox mutations are ready on this host instance and
    // unreachable operations point at their concrete blocker. The renderer route is not ready in a
    // unit-test build because no render callback ever runs there.
    for ready in [
        "observe",
        "regions",
        "load-city",
        "create-sandbox-region",
        "claim-city",
    ] {
        assert_eq!(entry(ready)["ready"], true, "{ready} must be ready");
        assert!(
            entry(ready)["reason"].is_null(),
            "{ready} must not name a reason"
        );
    }
    assert_eq!(entry("capture-frame")["ready"], false);
    assert_eq!(entry("capture-frame")["reason"], RENDERER_NOT_OBSERVED);

    // Every catalogued operation appears exactly once, so the client can report a reason per tool.
    let mut names: Vec<&str> = operations
        .iter()
        .filter_map(|entry| entry["operation"].as_str())
        .collect();
    let total = names.len();
    names.sort_unstable();
    names.dedup();
    assert_eq!(
        names.len(),
        total,
        "readiness catalogue repeats an operation"
    );

    let unconfigured = dispatch(br#"{"op":"capabilities"}"#, 1, false, |_, _, _| {
        Ok(String::new())
    })
    .expect("capabilities reply");
    let unconfigured: Value = serde_json::from_str(&unconfigured).expect("capabilities JSON");
    let unconfigured_operations = unconfigured["result"]["operations"]
        .as_array()
        .expect("readiness array");
    for name in ["load-city", "create-sandbox-region", "claim-city"] {
        let entry = unconfigured_operations
            .iter()
            .find(|entry| entry["operation"] == name)
            .unwrap_or_else(|| panic!("{name} readiness"));
        assert_eq!(
            entry["ready"], false,
            "{name} must not be ready unconfigured"
        );
        assert_eq!(entry["reason"], SANDBOX_UNCONFIGURED, "{name} reason");
    }
}

/// `create-sandbox-region` requires sandbox-class scope and a strict allowlist name.
#[test]
fn create_sandbox_region_requires_sandbox_class_and_validates_name_allowlist() {
    let request: ScopedOperation = serde_json::from_str(
        r#"{"op":"create-sandbox-region","templateId":3,"regionName":"  My Region-1_a.b  "}"#,
    )
    .unwrap();
    assert!(request.requires_sandbox());
    assert_eq!(
        request.router_packet(None),
        Err(PacketRefusal::Denied(
            "No automation Sandbox is configured in Simoder"
        ))
    );
    let configured =
        serde_json::from_str::<SandboxTarget>(r#"{"regionId":6,"cityId":34,"cityUid":1026}"#)
            .unwrap();
    assert_eq!(
        request.router_packet(Some(Scope::Exact(configured))),
        Err(PacketRefusal::Denied(
            "Creating a Sandbox region requires a sandboxClass-only automation scope (automation.sandbox: true and automation.sandboxClass: true with no regionId/cityId/cityUid; explicit identifiers or SIMODER_AUTOMATION_SANDBOX stay exact-city)"
        ))
    );
    let packet = request
        .router_packet(Some(Scope::SandboxClass))
        .expect("sandbox-class create is admitted")
        .expect("create-sandbox-region carries a packet");
    assert_eq!(
        serde_json::from_str::<Value>(&packet).unwrap(),
        json!({"op":"create-sandbox-region","templateId":3,"regionName":"My Region-1_a.b"})
    );

    let long_name = "a".repeat(65);
    for bad in [
        "",
        "   ",
        "...",
        "---",
        "bad/name",
        "bad\\name",
        "bad\nname",
        "bad\u{0007}name",
        "caf\u{e9}",
        long_name.as_str(),
    ] {
        let operation = ScopedOperation::CreateSandboxRegion {
            template_id: NonZeroU32::new(3).unwrap(),
            region_name: bad.to_owned(),
        };
        assert_eq!(
            operation.router_packet(Some(Scope::SandboxClass)),
            Err(PacketRefusal::Denied(
                "Region and city names must be 1..=64 ASCII letters, digits, spaces, hyphens, underscores or dots"
            )),
            "{bad:?} must be refused"
        );
    }
}

/// `claim-city` accepts sandbox-class or a matching exact scope and validates the name allowlist.
#[test]
fn claim_city_accepts_sandbox_class_or_matching_exact_and_validates_name_allowlist() {
    let request: ScopedOperation = serde_json::from_str(
        r#"{"op":"claim-city","regionId":6,"cityId":34,"cityName":"New City"}"#,
    )
    .unwrap();
    assert!(request.requires_sandbox());
    assert_eq!(
        request.router_packet(None),
        Err(PacketRefusal::Denied(
            "No automation Sandbox is configured in Simoder"
        ))
    );
    let configured =
        serde_json::from_str::<SandboxTarget>(r#"{"regionId":6,"cityId":34,"cityUid":1026}"#)
            .unwrap();
    let exact = request
        .router_packet(Some(Scope::Exact(configured)))
        .expect("matching exact scope is admitted")
        .expect("claim-city carries a packet");
    assert_eq!(
        serde_json::from_str::<Value>(&exact).unwrap(),
        json!({"op":"claim-city","regionId":6,"cityId":34,"cityName":"New City"})
    );
    let class = request
        .router_packet(Some(Scope::SandboxClass))
        .expect("sandbox-class scope is admitted")
        .expect("claim-city carries a packet");
    assert_eq!(
        serde_json::from_str::<Value>(&class).unwrap(),
        json!({"op":"claim-city","regionId":6,"cityId":34,"cityName":"New City"})
    );

    for mismatched in [
        r#"{"op":"claim-city","regionId":7,"cityId":34,"cityName":"New City"}"#,
        r#"{"op":"claim-city","regionId":6,"cityId":35,"cityName":"New City"}"#,
    ] {
        let operation: ScopedOperation = serde_json::from_str(mismatched).unwrap();
        assert_eq!(
            operation.router_packet(Some(Scope::Exact(configured))),
            Err(PacketRefusal::Denied(
                "The requested city is outside the configured automation Sandbox (an exact city scope admits only its configured region/city; use a sandboxClass-only automation scope to claim a box in any game-created Sandbox region)"
            )),
            "{mismatched} must be refused in exact scope"
        );
    }

    let long_name = "b".repeat(65);
    for bad in ["", "  ", "...", "bad/name", "bad\nname", long_name.as_str()] {
        let operation = ScopedOperation::ClaimCity {
            region_id: NonZeroU32::new(6).unwrap(),
            city_id: NonZeroU32::new(34).unwrap(),
            city_name: bad.to_owned(),
        };
        assert_eq!(
            operation.router_packet(Some(Scope::SandboxClass)),
            Err(PacketRefusal::Denied(
                "Region and city names must be 1..=64 ASCII letters, digits, spaces, hyphens, underscores or dots"
            )),
            "{bad:?} must be refused"
        );
    }
}

/// Removed interaction operations are no longer part of the parsed wire contract.
#[test]
fn removed_interaction_operations_are_rejected_at_decode() {
    // The host no longer parses operations for which no background interaction seam exists;
    // the MCP catalog reports them as unavailable without reaching the host.
    for request in [
        r#"{"op":"build-road","toolId":7,"drawType":"straight","start":{"x":10,"y":20},"end":{"x":30,"y":20},"steps":8}"#,
        r#"{"op":"assign-zone","zoneType":"residential","start":{"x":10,"y":20},"end":{"x":30,"y":20}}"#,
        r#"{"op":"place-building","toolId":9,"position":{"x":10,"y":20},"rotateSteps":2}"#,
        r#"{"op":"click","captureId":"0000000000000004","x":0.5,"y":0.25}"#,
        r#"{"op":"drag","captureId":"0000000000000004","startX":0.1,"startY":0.1,"endX":0.9,"endY":0.9,"steps":16}"#,
    ] {
        assert!(
            serde_json::from_str::<ScopedOperation>(request).is_err(),
            "{request} must not decode without a qualified interaction seam"
        );
    }
}

/// A consent-admitted active city outside the configured Sandbox gets exit/save packets
/// carrying `consentedTarget` (and a `save-before-exit` first stage for return/close); ordinary
/// configured-Sandbox packets are unchanged.
#[test]
fn consented_exit_packets_carry_the_admitted_target() {
    let admitted = SandboxTarget::new(
        NonZeroU32::new(46).unwrap(),
        NonZeroU32::new(70).unwrap(),
        NonZeroU32::new(1026).unwrap(),
    );
    let return_to_menu = ScopedOperation::ReturnToMenu {};
    assert!(return_to_menu.is_exit_operation());
    let packet: Value = serde_json::from_str(
        return_to_menu
            .consented_router_packet(admitted)
            .expect("return-to-menu packet")
            .as_ref(),
    )
    .unwrap();
    assert_eq!(packet["op"], "return-to-menu");
    assert_eq!(packet["consentedTarget"]["regionId"], 46);
    assert_eq!(packet["consentedTarget"]["cityId"], 70);
    assert_eq!(packet["consentedTarget"]["cityUid"], 1026);
    let save: Value = serde_json::from_str(
        &return_to_menu
            .consented_exit_save(admitted)
            .expect("save-before-exit packet"),
    )
    .unwrap();
    assert_eq!(save["op"], "save-before-exit");
    assert_eq!(save["consentedTarget"]["cityUid"], 1026);
    assert_eq!(
        ScopedOperation::CloseGame {}
            .consented_exit_save(admitted)
            .expect("close-game saves first"),
        save.to_string()
    );
    let save_city: Value = serde_json::from_str(
        ScopedOperation::SaveCity {}
            .consented_router_packet(admitted)
            .expect("save-city packet")
            .as_ref(),
    )
    .unwrap();
    assert_eq!(save_city["op"], "save-city");
    assert_eq!(save_city["consentedTarget"]["regionId"], 46);
    assert!(
        ScopedOperation::SaveCity {}
            .consented_exit_save(admitted)
            .is_none()
    );
    let camera =
        serde_json::from_str::<ScopedOperation>(r#"{"op":"move-camera","x":1,"y":2,"z":3}"#)
            .unwrap();
    assert!(!camera.is_exit_operation());
    assert!(camera.consented_router_packet(admitted).is_none());
    // The non-consented path is untouched: exit packets still name the configured target or class.
    let configured = Scope::Exact(SandboxTarget::new(
        NonZeroU32::new(44).unwrap(),
        NonZeroU32::new(66).unwrap(),
        NonZeroU32::new(1_397_555_200).unwrap(),
    ));
    let configured_packet: Value = serde_json::from_str(
        return_to_menu
            .router_packet(Some(configured))
            .unwrap()
            .unwrap()
            .as_ref(),
    )
    .unwrap();
    assert_eq!(configured_packet["target"]["regionId"], 44);
    assert!(configured_packet.get("consentedTarget").is_none());
}

/// Inside a loaded city the UI-reported active-region/active-city strings can be
/// empty (`city=-/-/-` in `admit_exit`), while the native `city_readiness_v1` observation reports
/// the complete `(regionId, cityId, cityUid)` identity (box id included). The native identity
/// wins; the UI strings are only a region+UID fallback (they never supply the box id).
#[test]
fn exit_active_identity_prefers_the_native_observed_city() {
    let native = ActiveCityIdentity {
        region_id: Some(46),
        city_id: Some(70),
        city_uid: Some(1026),
    };
    assert_eq!(
        exit_active_identity(Some((46, 70, 1026)), None, None),
        native,
        "loaded city: native RegionID/activeBoxId/ActiveCityUID feeds admit_exit when UI strings are empty"
    );
    assert_eq!(
        exit_active_identity(Some((46, 70, 1026)), Some("44"), Some("1397555200")),
        native,
        "native identity is authoritative over stale UI strings"
    );
    assert_eq!(
        exit_active_identity(None, Some("46"), Some("1026")),
        ActiveCityIdentity {
            region_id: Some(46),
            city_id: None,
            city_uid: Some(1026),
        },
        "UI-reported identity is a region+UID fallback when no native city is ready"
    );
    assert_eq!(
        exit_active_identity(None, None, None),
        ActiveCityIdentity::default()
    );
    assert_eq!(
        exit_active_identity(None, Some(""), Some("not-a-uid")),
        ActiveCityIdentity::default()
    );
    assert_eq!(
        exit_active_identity(Some((0, 0, 0)), Some("46"), Some("1026")),
        ActiveCityIdentity {
            region_id: Some(46),
            city_id: None,
            city_uid: Some(1026),
        },
        "zero/partial native ids are unread, not a valid active city"
    );
}
