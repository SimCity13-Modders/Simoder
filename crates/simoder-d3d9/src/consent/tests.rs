//! Unit tests for the core MCP consent state machine, receipt and outside-scope admission gate.

use std::cell::{Cell, RefCell};
use std::num::NonZeroU32;

use simoder_formats::{AutomationConfig, DEFAULT_PROMPT_TIMEOUT_SECONDS};

use super::*;

const NOW: u64 = 1_765_800_000;

fn target(region_id: u32, city_id: u32, city_uid: u32) -> SandboxTarget {
    SandboxTarget::new(
        NonZeroU32::new(region_id).expect("region"),
        NonZeroU32::new(city_id).expect("city"),
        NonZeroU32::new(city_uid).expect("city uid"),
    )
}

fn active(region_id: u32, city_id: u32, city_uid: u32) -> ActiveCityIdentity {
    ActiveCityIdentity {
        region_id: Some(region_id),
        city_id: Some(city_id),
        city_uid: Some(city_uid),
    }
}

/// Native region + city UID without the box/city id (the UI fallback when the native readiness
/// sample has not supplied `activeBoxId` yet).
fn active_without_city_id(region_id: u32, city_uid: u32) -> ActiveCityIdentity {
    ActiveCityIdentity {
        region_id: Some(region_id),
        city_id: None,
        city_uid: Some(city_uid),
    }
}

fn names() -> ConsentCityNames {
    ConsentCityNames {
        region_name: "Riverbend".to_owned(),
        city_name: "East Shore".to_owned(),
    }
}

fn policy() -> PromptPolicy {
    PromptPolicy {
        allow_prompt_outside_scope: true,
        prompt_timeout_seconds: 120,
        armed: true,
    }
}

fn load_spec(region_id: u32, city_id: u32, city_uid: u32) -> ConsentSpec {
    ConsentSpec {
        action: ConsentAction::Load,
        region_id,
        city_id,
        city_uid,
        region_name: "Riverbend".to_owned(),
        city_name: "East Shore".to_owned(),
        requester: "MCP".to_owned(),
        reason: Some("outside configured scope".to_owned()),
        timeout_seconds: 120,
    }
}

fn store_in_main_menu() -> ConsentStore {
    let mut store = ConsentStore::new();
    store.observe_context(
        &ConsentContext {
            phase: Some("main.menu".to_owned()),
            region_id: None,
            city_uid: None,
        },
        NOW,
    );
    store
}

fn store_in_game(region_id: u32, city_uid: u32) -> ConsentStore {
    let mut store = ConsentStore::new();
    store.observe_context(
        &ConsentContext {
            phase: Some("ingame.hud".to_owned()),
            region_id: Some(region_id),
            city_uid: Some(city_uid),
        },
        NOW,
    );
    store
}

/// The receipt serializes exactly the / `pendingConsent` field set (`docs/CONSENT.md`).
#[test]
fn pending_consent_serializes_the_documented_receipt_shape() {
    let mut store = store_in_main_menu();
    let receipt = store
        .request(&load_spec(6, 34, 1026), NOW)
        .expect("prompt opens");
    assert_eq!(receipt.state, ConsentState::Pending);
    assert_eq!(receipt.scope, ConsentScope::None);
    assert_eq!(receipt.deadline_unix, Some(NOW + 120));
    assert_eq!(receipt.remaining_ms, 120_000);
    let value = serde_json::to_value(&receipt).expect("receipt serializes");
    let object = value.as_object().expect("receipt is an object");
    let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        vec![
            "action",
            "cityId",
            "cityName",
            "cityUid",
            "consentId",
            "deadlineUnix",
            "decisionReason",
            "reason",
            "regionId",
            "regionName",
            "remainingMs",
            "requester",
            "revokedReason",
            "scope",
            "state",
        ]
    );
    assert_eq!(value["consentId"], "c1");
    assert_eq!(value["state"], "pending");
    assert_eq!(value["action"], "load");
    assert_eq!(value["cityId"], 34);
    assert_eq!(value["cityUid"], 1026);
    assert_eq!(value["regionId"], 6);
    assert_eq!(value["regionName"], "Riverbend");
    assert_eq!(value["cityName"], "East Shore");
    assert_eq!(value["requester"], "MCP");
    assert_eq!(value["scope"], "none");
    assert_eq!(value["deadlineUnix"], NOW + 120);
    assert_eq!(value["remainingMs"], 120_000);
    assert!(value["decisionReason"].is_null());
    assert!(value["revokedReason"].is_null());
}

/// Sandbox-class and exact in-scope loads dispatch exactly as before, with no consent record.
#[test]
fn sandbox_class_and_in_scope_loads_are_unchanged() {
    let mut store = store_in_main_menu();
    let requested = target(6, 34, 1026);
    let sandbox_class = admit_load(
        &mut store,
        requested,
        &names(),
        Some(Scope::SandboxClass),
        policy(),
        "MCP",
        "main.menu",
        None,
        NOW,
    );
    assert_eq!(sandbox_class, LoadAdmission::Dispatch);
    assert!(store.take_decision_lines().is_empty());

    let exact = admit_load(
        &mut store,
        requested,
        &names(),
        Some(Scope::Exact(requested)),
        policy(),
        "MCP",
        "main.menu",
        None,
        NOW,
    );
    assert_eq!(exact, LoadAdmission::Dispatch);
    assert!(store.take_decision_lines().is_empty());

    let no_scope = admit_load(
        &mut store,
        requested,
        &names(),
        None,
        policy(),
        "MCP",
        "main.menu",
        None,
        NOW,
    );
    assert_eq!(no_scope, LoadAdmission::Denied(NO_SCOPE_DENIED));
}

/// `allowPromptOutsideScope: false` (or an unarmed policy) keeps the historical immediate denial.
#[test]
fn prompt_disabled_keeps_the_immediate_outside_scope_denial() {
    let requested = target(6, 34, 1026);
    let exact_scope = Some(Scope::Exact(requested));
    let other = target(6, 35, 1027);
    let mut store = store_in_main_menu();
    for policy in [
        PromptPolicy {
            allow_prompt_outside_scope: false,
            prompt_timeout_seconds: 120,
            armed: true,
        },
        PromptPolicy {
            allow_prompt_outside_scope: true,
            prompt_timeout_seconds: 120,
            armed: false,
        },
    ] {
        let admission = admit_load(
            &mut store,
            other,
            &names(),
            exact_scope,
            policy,
            "MCP",
            "main.menu",
            None,
            NOW,
        );
        assert_eq!(admission, LoadAdmission::Denied(OUTSIDE_SCOPE_DENIED));
    }
    assert!(store.take_decision_lines().is_empty());
    assert!(store.status("c1", NOW).is_err());
}

/// Outside-scope flow: pending receipt (no dispatch), idempotent poll, allow + consume + dispatch,
/// single use, and no dispatch before consume.
#[test]
fn outside_scope_pending_allow_consume_and_single_use() {
    let mut store = store_in_main_menu();
    let approved = target(6, 34, 1026);
    let scope = Some(Scope::Exact(approved));
    let requested = target(6, 35, 1027); // outside the configured exact city

    let first = admit_load(
        &mut store,
        requested,
        &names(),
        scope,
        policy(),
        "MCP",
        "main.menu",
        None,
        NOW,
    );
    let LoadAdmission::Pending(receipt) = first else {
        panic!("outside-scope load must return a pending receipt, got {first:?}");
    };
    assert_eq!(receipt.state, ConsentState::Pending);
    assert_eq!(receipt.consent_id, "c1");
    // Polling the same target returns the same receipt; nothing dispatches.
    let poll = admit_load(
        &mut store,
        requested,
        &names(),
        scope,
        policy(),
        "MCP",
        "main.menu",
        None,
        NOW + 1,
    );
    let LoadAdmission::Pending(polled) = poll else {
        panic!("poll must stay pending");
    };
    assert_eq!(polled.consent_id, "c1");
    assert_eq!(polled.remaining_ms, 119_000);
    // A different target while pending is busy.
    let other = admit_load(
        &mut store,
        target(6, 36, 1028),
        &names(),
        scope,
        policy(),
        "MCP",
        "main.menu",
        None,
        NOW,
    );
    assert_eq!(other, LoadAdmission::Denied(CONSENT_BUSY));

    // User allows the exact target; resuming with the consent id consumes once and dispatches.
    store
        .resolve("c1", ConsentDecision::Allow, NOW + 2)
        .expect("allow");
    let resume = admit_load(
        &mut store,
        requested,
        &names(),
        scope,
        policy(),
        "MCP",
        "main.menu",
        Some("c1"),
        NOW + 3,
    );
    assert_eq!(
        resume,
        LoadAdmission::Dispatch,
        "allowed + consumed dispatches"
    );
    assert_eq!(
        store.status("c1", NOW + 3).expect("status").state,
        ConsentState::Consumed
    );
    // The same consent id cannot dispatch a second time.
    let replay = admit_load(
        &mut store,
        requested,
        &names(),
        scope,
        policy(),
        "MCP",
        "main.menu",
        Some("c1"),
        NOW + 4,
    );
    assert_eq!(replay, LoadAdmission::Denied(CONSENT_CONSUMED));
    let lines = store.take_decision_lines();
    assert!(
        lines
            .iter()
            .any(|line| line.contains("decision=allow reason=user-allow scope=city")),
        "{lines:?}"
    );
}

/// A pending prompt resumed before the user decides stays pending; denied/timeout deny.
#[test]
fn denied_and_timed_out_consents_return_the_denial_reason() {
    let approved = target(6, 34, 1026);
    let scope = Some(Scope::Exact(approved));
    let requested = target(6, 35, 1027);

    // Deny path.
    let mut store = store_in_main_menu();
    let LoadAdmission::Pending(_) = admit_load(
        &mut store,
        requested,
        &names(),
        scope,
        policy(),
        "MCP",
        "main.menu",
        None,
        NOW,
    ) else {
        panic!("pending");
    };
    let pending = admit_load(
        &mut store,
        requested,
        &names(),
        scope,
        policy(),
        "MCP",
        "main.menu",
        Some("c1"),
        NOW + 1,
    );
    assert!(matches!(pending, LoadAdmission::Pending(_)));
    store
        .resolve("c1", ConsentDecision::Deny, NOW + 2)
        .expect("deny");
    let denied = admit_load(
        &mut store,
        requested,
        &names(),
        scope,
        policy(),
        "MCP",
        "main.menu",
        Some("c1"),
        NOW + 3,
    );
    assert_eq!(denied, LoadAdmission::Denied(CONSENT_DENIED));
    assert!(
        store
            .take_decision_lines()
            .iter()
            .any(|line| line.contains("decision=deny reason=user-deny"))
    );

    // Timeout path: no decision by the 120 s deadline is a denial.
    let mut store = store_in_main_menu();
    let LoadAdmission::Pending(_) = admit_load(
        &mut store,
        requested,
        &names(),
        scope,
        policy(),
        "MCP",
        "main.menu",
        None,
        NOW,
    ) else {
        panic!("pending");
    };
    let timeout = admit_load(
        &mut store,
        requested,
        &names(),
        scope,
        policy(),
        "MCP",
        "main.menu",
        Some("c1"),
        NOW + 120,
    );
    assert_eq!(timeout, LoadAdmission::Denied(CONSENT_TIMEOUT));
    let receipt = store.status("c1", NOW + 120).expect("receipt");
    assert_eq!(receipt.state, ConsentState::Timeout);
    assert_eq!(receipt.decision_reason.as_deref(), Some("timeout"));
    assert!(
        store
            .take_decision_lines()
            .iter()
            .any(|line| line.contains("decision=deny reason=timeout"))
    );
}

/// City change, region change and return-to-menu revoke pending/allowed consent; region-session
/// grants survive a same-region city change and auto-allow the same action in that region.
#[test]
fn revocation_on_city_region_and_menu_and_region_session_auto_allow() {
    // City change revokes a one-shot allowed grant.
    let mut store = store_in_main_menu();
    let approved = target(6, 34, 1026);
    let scope = Some(Scope::Exact(approved));
    let requested = target(6, 35, 1027);
    let LoadAdmission::Pending(_) = admit_load(
        &mut store,
        requested,
        &names(),
        scope,
        policy(),
        "MCP",
        "main.menu",
        None,
        NOW,
    ) else {
        panic!("pending");
    };
    store
        .resolve("c1", ConsentDecision::Allow, NOW + 1)
        .expect("allow");
    store.observe_context(
        &ConsentContext {
            phase: Some("main.menu".to_owned()),
            region_id: Some(6),
            city_uid: Some(2000),
        },
        NOW + 2,
    );
    store.observe_context(
        &ConsentContext {
            phase: Some("main.menu".to_owned()),
            region_id: Some(6),
            city_uid: Some(2001),
        },
        NOW + 3,
    );
    let revoked = admit_load(
        &mut store,
        requested,
        &names(),
        scope,
        policy(),
        "MCP",
        "main.menu",
        Some("c1"),
        NOW + 4,
    );
    assert_eq!(revoked, LoadAdmission::Denied(CONSENT_REVOKED));
    assert!(
        store
            .take_decision_lines()
            .iter()
            .any(|line| line.contains("reason=city-changed"))
    );

    // Region change revokes the region-session grant; the same region keeps it.
    let mut store = store_in_main_menu();
    let LoadAdmission::Pending(_) = admit_load(
        &mut store,
        requested,
        &names(),
        scope,
        policy(),
        "MCP",
        "main.menu",
        None,
        NOW,
    ) else {
        panic!("pending");
    };
    store
        .resolve("c1", ConsentDecision::AllowRegion, NOW + 1)
        .expect("allow-region");
    assert_eq!(
        admit_load(
            &mut store,
            requested,
            &names(),
            scope,
            policy(),
            "MCP",
            "main.menu",
            Some("c1"),
            NOW + 2,
        ),
        LoadAdmission::Dispatch
    );
    store.observe_context(
        &ConsentContext {
            phase: Some("main.menu".to_owned()),
            region_id: Some(6),
            city_uid: Some(2000),
        },
        NOW + 3,
    );
    store.observe_context(
        &ConsentContext {
            phase: Some("main.menu".to_owned()),
            region_id: Some(6),
            city_uid: Some(2001),
        },
        NOW + 4,
    );
    // Same region + same action auto-allows a different city without a modal.
    let auto = admit_load(
        &mut store,
        target(6, 36, 1028),
        &names(),
        scope,
        policy(),
        "MCP",
        "main.menu",
        None,
        NOW + 5,
    );
    assert_eq!(auto, LoadAdmission::Dispatch);
    assert!(
        store
            .take_decision_lines()
            .iter()
            .any(|line| line.contains("reason=region-session"))
    );
    // A different region still prompts.
    let other_region = admit_load(
        &mut store,
        target(7, 40, 2000),
        &names(),
        scope,
        policy(),
        "MCP",
        "main.menu",
        None,
        NOW + 6,
    );
    let LoadAdmission::Pending(receipt) = other_region else {
        panic!("other region must prompt, got {other_region:?}");
    };
    assert_eq!(receipt.region_id, 7);
    // Different region observation revokes the region-session grant.
    store.observe_context(
        &ConsentContext {
            phase: Some("main.menu".to_owned()),
            region_id: Some(7),
            city_uid: Some(2000),
        },
        NOW + 7,
    );
    assert!(
        store
            .take_decision_lines()
            .iter()
            .any(|line| line.contains("reason=region-changed"))
    );

    // Return-to-menu from a city revokes pending/allowed and region-session grants.
    let mut store = store_in_game(6, 1026);
    let save = ConsentSpec {
        action: ConsentAction::Save,
        region_id: 6,
        city_id: 34,
        city_uid: 1026,
        region_name: "Riverbend".to_owned(),
        city_name: "East Shore".to_owned(),
        requester: "MCP".to_owned(),
        reason: None,
        timeout_seconds: 120,
    };
    let receipt = store.request(&save, NOW + 1).expect("save prompt");
    store
        .resolve(&receipt.consent_id, ConsentDecision::AllowRegion, NOW + 2)
        .expect("allow-region");
    store.observe_context(
        &ConsentContext {
            phase: Some("main.menu".to_owned()),
            region_id: None,
            city_uid: None,
        },
        NOW + 3,
    );
    let lines = store.take_decision_lines();
    assert!(
        lines
            .iter()
            .any(|line| line.contains("reason=return-to-menu")
                && line.contains("scope=region-session")),
        "{lines:?}"
    );
    // The grant is gone: a save in the same region now prompts again instead of dispatching.
    let after = admit_load(
        &mut store,
        target(6, 35, 1027),
        &names(),
        Some(Scope::Exact(target(6, 34, 1026))),
        policy(),
        "MCP",
        "main.menu",
        None,
        NOW + 4,
    );
    assert!(matches!(after, LoadAdmission::Pending(_)), "{after:?}");
}

/// Mismatched consume revokes everything; a wrong city cannot reuse a city grant.
#[test]
fn mismatched_consume_revokes_and_there_is_no_dispatch() {
    let mut store = store_in_game(6, 1026);
    let save = ConsentSpec {
        action: ConsentAction::Save,
        region_id: 6,
        city_id: 34,
        city_uid: 1026,
        region_name: "Riverbend".to_owned(),
        city_name: "East Shore".to_owned(),
        requester: "MCP".to_owned(),
        reason: None,
        timeout_seconds: 120,
    };
    let receipt = store.request(&save, NOW + 1).expect("save prompt");
    store
        .resolve(&receipt.consent_id, ConsentDecision::Allow, NOW + 2)
        .expect("allow");
    let mismatch = store.consume(
        &receipt.consent_id,
        &ConsentExpectation {
            action: ConsentAction::Save,
            region_id: 6,
            city_id: 34,
            city_uid: 1027,
        },
        NOW + 3,
    );
    assert!(matches!(mismatch, Err(ConsentError::GrantMismatch)));
    assert_eq!(
        store
            .status(&receipt.consent_id, NOW + 3)
            .expect("status")
            .state,
        ConsentState::Revoked
    );
    assert!(
        store
            .take_decision_lines()
            .iter()
            .any(|line| line.contains("reason=grant-mismatch"))
    );
    assert!(matches!(
        store.consume(
            &receipt.consent_id,
            &ConsentExpectation {
                action: ConsentAction::Save,
                region_id: 6,
                city_id: 34,
                city_uid: 1026,
            },
            NOW + 4,
        ),
        Err(ConsentError::NotAllowed(ConsentState::Revoked))
    ));
}

/// Direct single-use consume and phase gating.
#[test]
fn consume_is_single_use_and_prompts_require_the_right_phase() {
    let mut store = store_in_main_menu();
    let receipt = store.request(&load_spec(6, 34, 1026), NOW).expect("prompt");
    store
        .resolve(&receipt.consent_id, ConsentDecision::Allow, NOW + 1)
        .expect("allow");
    let expected = ConsentExpectation {
        action: ConsentAction::Load,
        region_id: 6,
        city_id: 34,
        city_uid: 1026,
    };
    let grant = store
        .consume(&receipt.consent_id, &expected, NOW + 2)
        .expect("first consume");
    assert_eq!(grant.consent_id, receipt.consent_id);
    assert_eq!(grant.scope, ConsentScope::City);
    assert!(matches!(
        store.consume(&receipt.consent_id, &expected, NOW + 3),
        Err(ConsentError::NotAllowed(ConsentState::Consumed))
    ));

    // A load prompt is refused in a city/loading phase; a save prompt is refused on the menu.
    let mut loading = ConsentStore::new();
    loading.observe_context(
        &ConsentContext {
            phase: Some("loading".to_owned()),
            region_id: None,
            city_uid: None,
        },
        NOW,
    );
    assert_eq!(
        loading.request(&load_spec(6, 34, 1026), NOW),
        Err(ConsentError::PhaseNotAllowed)
    );
    let mut menu = store_in_main_menu();
    let save = ConsentSpec {
        action: ConsentAction::Save,
        region_id: 6,
        city_id: 34,
        city_uid: 1026,
        region_name: "Riverbend".to_owned(),
        city_name: "East Shore".to_owned(),
        requester: "MCP".to_owned(),
        reason: None,
        timeout_seconds: 120,
    };
    assert_eq!(menu.request(&save, NOW), Err(ConsentError::PhaseNotAllowed));
}

/// Invalid specs and malformed names/requesters/timeouts are rejected fail-closed.
#[test]
fn invalid_specs_are_rejected_without_a_record() {
    let mut store = store_in_main_menu();
    let base = load_spec(6, 34, 1026);
    let cases = [
        ConsentSpec {
            region_id: 0,
            ..base.clone()
        },
        ConsentSpec {
            city_id: 0,
            ..base.clone()
        },
        ConsentSpec {
            city_uid: 0,
            ..base.clone()
        },
        ConsentSpec {
            region_name: String::new(),
            ..base.clone()
        },
        ConsentSpec {
            region_name: "<b>R</b>".to_owned(),
            ..base.clone()
        },
        ConsentSpec {
            city_name: "bad\u{7}name".to_owned(),
            ..base.clone()
        },
        ConsentSpec {
            requester: "MCP-Evil".to_owned(),
            ..base.clone()
        },
        ConsentSpec {
            reason: Some("x".repeat(REASON_LIMIT + 1)),
            ..base.clone()
        },
        ConsentSpec {
            timeout_seconds: 5,
            ..base.clone()
        },
        ConsentSpec {
            timeout_seconds: 601,
            ..base.clone()
        },
    ];
    for case in cases {
        assert_eq!(
            store.request(&case, NOW),
            Err(ConsentError::InvalidSpec),
            "{case:?}"
        );
    }
    assert!(store.status("c1", NOW).is_err());
    assert!(store.take_decision_lines().is_empty());
}

/// A stopped store revokes everything and refuses further use (mod reload/teardown).
#[test]
fn stop_revokes_pending_and_refuses_new_requests() {
    let mut store = store_in_main_menu();
    let receipt = store.request(&load_spec(6, 34, 1026), NOW).expect("prompt");
    store.stop(NOW + 1);
    assert_eq!(
        store.status(&receipt.consent_id, NOW + 1),
        Err(ConsentError::Stopped)
    );
    assert_eq!(
        store.request(&load_spec(6, 34, 1026), NOW + 2),
        Err(ConsentError::Stopped)
    );
    assert!(
        store
            .take_decision_lines()
            .iter()
            .any(|line| line.contains("reason=mod-reload"))
    );
}

/// Native module teardown stops only the unloaded owner's sessions: its pending prompt is
/// revoked with the mod-reload reason and its decision lines are flushed, while another owner's
/// session keeps its pending prompt and stays usable.
#[test]
fn teardown_stops_only_the_unloaded_owners_sessions() {
    let mut gone = store_in_main_menu();
    let gone_receipt = gone.request(&load_spec(6, 34, 1026), NOW).expect("prompt");
    let mut kept = store_in_main_menu();
    let kept_receipt = kept.request(&load_spec(6, 34, 1026), NOW).expect("prompt");
    let mut sessions: BTreeMap<(u32, u64), ConsentStore> = BTreeMap::new();
    sessions.insert((7, 1), gone);
    sessions.insert((8, 1), kept);
    let mut flushed: Vec<String> = Vec::new();
    stop_inactive_sessions(
        &mut sessions,
        NOW + 1,
        |owner| owner != 7,
        |store| flushed.extend(store.take_decision_lines()),
    );
    assert!(!sessions.contains_key(&(7, 1)), "unloaded owner is dropped");
    assert!(sessions.contains_key(&(8, 1)), "active owner is retained");
    assert!(
        flushed.iter().any(|line| {
            line.contains(&format!("id={}", gone_receipt.consent_id))
                && line.contains("reason=mod-reload")
        }),
        "teardown revokes the pending prompt and flushes its decision line: {flushed:?}"
    );
    let live = sessions.get_mut(&(8, 1)).expect("active session");
    assert_eq!(
        live.status(&kept_receipt.consent_id, NOW + 1)
            .expect("active session still resolves its pending prompt")
            .state,
        ConsentState::Pending
    );
}

/// The prompt policy derives from the same strict `automation` table; the seeded default is on.
#[test]
fn prompt_policy_derives_from_the_automation_table() {
    let default_policy = PromptPolicy::from_automation(&AutomationConfig::default());
    assert!(
        !default_policy.allows_prompt(),
        "unarmed automation never prompts"
    );
    assert!(default_policy.allow_prompt_outside_scope);
    assert_eq!(
        default_policy.prompt_timeout_seconds,
        DEFAULT_PROMPT_TIMEOUT_SECONDS
    );

    let mut armed = AutomationConfig {
        sandbox: true,
        sandbox_class: true,
        ..AutomationConfig::default()
    };
    assert!(PromptPolicy::from_automation(&armed).allows_prompt());
    armed.allow_prompt_outside_scope = false;
    assert!(!PromptPolicy::from_automation(&armed).allows_prompt());
    armed.sandbox = false;
    armed.allow_prompt_outside_scope = true;
    assert!(!PromptPolicy::from_automation(&armed).allows_prompt());
}

#[derive(Default)]
struct FakeBasePort {
    opens: RefCell<Vec<ConsentSpec>>,
    polls: RefCell<Vec<String>>,
    revokes: RefCell<Vec<String>>,
    state: Cell<BridgeState>,
    base_id: Cell<Option<&'static str>>,
}

impl FakeBasePort {
    fn new(state: BridgeState) -> Self {
        Self {
            state: Cell::new(state),
            base_id: Cell::new(Some("base-1")),
            ..Self::default()
        }
    }
    fn fail_open(&self) {
        self.base_id.set(None);
    }
    fn succeed_open(&self) {
        self.base_id.set(Some("base-1"));
    }
}

impl BaseConsentPrompt for FakeBasePort {
    fn open(&self, spec: &ConsentSpec) -> Result<String, String> {
        self.opens.borrow_mut().push(spec.clone());
        self.base_id
            .get()
            .map(str::to_owned)
            .ok_or_else(|| "modal unavailable".to_owned())
    }
    fn poll(&self, base_consent_id: &str) -> Result<BridgeState, String> {
        self.polls.borrow_mut().push(base_consent_id.to_owned());
        Ok(self.state.get())
    }
    fn revoke(&self, reason: &str) -> Result<(), String> {
        self.revokes.borrow_mut().push(reason.to_owned());
        Ok(())
    }
}

fn pending_store_for(region_id: u32, city_id: u32, city_uid: u32) -> ConsentStore {
    let mut store = store_in_main_menu();
    let scope = Some(Scope::Exact(target(6, 34, 1026)));
    let _ = admit_load(
        &mut store,
        target(region_id, city_id, city_uid),
        &names(),
        scope,
        policy(),
        "MCP",
        "main.menu",
        None,
        NOW,
    );
    store
}

/// The Base modal bridge opens a prompt once, polls it, feeds allow into the same `ConsentStore`,
/// and the normal `admit_load` resume then consumes the grant and dispatches exactly once.
#[test]
fn bridge_pump_opens_polls_and_applies_allowed_city_then_dispatch() {
    let mut store = pending_store_for(6, 35, 1027);
    let port = FakeBasePort::new(BridgeState::Pending);
    pump_store_bridge(&mut store, &port, NOW + 1);
    assert_eq!(port.opens.borrow().len(), 1);
    assert_eq!(port.opens.borrow()[0].region_name, "Riverbend");
    assert_eq!(port.opens.borrow()[0].city_name, "East Shore");
    assert_eq!(port.opens.borrow()[0].requester, "MCP");
    assert_eq!(port.opens.borrow()[0].action, ConsentAction::Load);
    assert_eq!(port.opens.borrow()[0].timeout_seconds, 119);
    assert_eq!(
        store.status("c1", NOW + 1).expect("pending").state,
        ConsentState::Pending
    );
    // Second tick polls the attached Base id; still pending → no resolve.
    pump_store_bridge(&mut store, &port, NOW + 2);
    assert_eq!(port.polls.borrow().as_slice(), ["base-1"]);
    assert_eq!(
        store.status("c1", NOW + 2).expect("pending").state,
        ConsentState::Pending
    );
    // Base reports allow; the next tick resolves the core record as a city grant.
    port.state.set(BridgeState::Allowed);
    pump_store_bridge(&mut store, &port, NOW + 3);
    let receipt = store.status("c1", NOW + 3).expect("allowed");
    assert_eq!(receipt.state, ConsentState::Allowed);
    assert_eq!(receipt.scope, ConsentScope::City);
    // The usual resume consumes once and dispatches; a second resume is denied.
    let scope = Some(Scope::Exact(target(6, 34, 1026)));
    assert_eq!(
        admit_load(
            &mut store,
            target(6, 35, 1027),
            &names(),
            scope,
            policy(),
            "MCP",
            "main.menu",
            Some("c1"),
            NOW + 4,
        ),
        LoadAdmission::Dispatch
    );
    assert_eq!(
        admit_load(
            &mut store,
            target(6, 35, 1027),
            &names(),
            scope,
            policy(),
            "MCP",
            "main.menu",
            Some("c1"),
            NOW + 5,
        ),
        LoadAdmission::Denied(CONSENT_CONSUMED)
    );
    // The mapping was dropped when the allow resolved: no orphan revoke is sent.
    pump_store_bridge(&mut store, &port, NOW + 6);
    assert!(port.revokes.borrow().is_empty());
    assert!(
        store
            .take_decision_lines()
            .iter()
            .any(|line| line.contains("decision=allow reason=user-allow scope=city"))
    );
}

/// Base `allow-region` becomes a region-session grant; Base deny/timeout fail closed with the
/// matching admission reason; allow-region auto-allows the next city in the same region.
#[test]
fn bridge_pump_applies_region_deny_and_timeout_decisions() {
    // Region-session.
    let mut store = pending_store_for(6, 35, 1027);
    let port = FakeBasePort::new(BridgeState::AllowedRegion);
    pump_store_bridge(&mut store, &port, NOW + 1); // open
    pump_store_bridge(&mut store, &port, NOW + 2); // poll → allowed-region
    let receipt = store.status("c1", NOW + 2).expect("allowed-region");
    assert_eq!(receipt.state, ConsentState::Allowed);
    assert_eq!(receipt.scope, ConsentScope::RegionSession);
    assert_eq!(
        receipt.decision_reason.as_deref(),
        Some("user-allow-region")
    );
    // Resume with the id consumes and dispatches; another city in the same region is auto-allowed.
    let scope = Some(Scope::Exact(target(6, 34, 1026)));
    assert_eq!(
        admit_load(
            &mut store,
            target(6, 35, 1027),
            &names(),
            scope,
            policy(),
            "MCP",
            "main.menu",
            Some("c1"),
            NOW + 3,
        ),
        LoadAdmission::Dispatch
    );
    assert_eq!(
        admit_load(
            &mut store,
            target(6, 36, 1028),
            &names(),
            scope,
            policy(),
            "MCP",
            "main.menu",
            None,
            NOW + 4,
        ),
        LoadAdmission::Dispatch
    );

    // Denied.
    let mut store = pending_store_for(6, 35, 1027);
    let port = FakeBasePort::new(BridgeState::Denied);
    pump_store_bridge(&mut store, &port, NOW + 1);
    pump_store_bridge(&mut store, &port, NOW + 2);
    assert_eq!(
        store.status("c1", NOW + 2).expect("denied").state,
        ConsentState::Denied
    );
    assert_eq!(
        admit_load(
            &mut store,
            target(6, 35, 1027),
            &names(),
            scope,
            policy(),
            "MCP",
            "main.menu",
            Some("c1"),
            NOW + 3,
        ),
        LoadAdmission::Denied(CONSENT_DENIED)
    );

    // Timeout from Base becomes the core timeout state and the timeout denial reason.
    let mut store = pending_store_for(6, 35, 1027);
    let port = FakeBasePort::new(BridgeState::Timeout);
    pump_store_bridge(&mut store, &port, NOW + 1);
    pump_store_bridge(&mut store, &port, NOW + 2);
    let receipt = store.status("c1", NOW + 2).expect("timeout");
    assert_eq!(receipt.state, ConsentState::Timeout);
    assert_eq!(receipt.decision_reason.as_deref(), Some("timeout"));
    assert_eq!(
        admit_load(
            &mut store,
            target(6, 35, 1027),
            &names(),
            scope,
            policy(),
            "MCP",
            "main.menu",
            Some("c1"),
            NOW + 3,
        ),
        LoadAdmission::Denied(CONSENT_TIMEOUT)
    );
    assert!(
        store
            .take_decision_lines()
            .iter()
            .any(|line| line.contains("reason=timeout"))
    );
}

/// A prompt revoked in core (city change) closes the Base modal via `revoke`; a failed `open` is
/// retried on the next tick without failing the core prompt.
#[test]
fn bridge_pump_revokes_orphans_and_retries_failed_open() {
    let mut store = pending_store_for(6, 35, 1027);
    let port = FakeBasePort::new(BridgeState::Pending);
    pump_store_bridge(&mut store, &port, NOW + 1); // open + attach
    assert_eq!(port.opens.borrow().len(), 1);
    store.observe_context(
        &ConsentContext {
            phase: Some("main.menu".to_owned()),
            region_id: Some(6),
            city_uid: Some(2000),
        },
        NOW + 2,
    );
    store.observe_context(
        &ConsentContext {
            phase: Some("main.menu".to_owned()),
            region_id: Some(6),
            city_uid: Some(2001),
        },
        NOW + 3,
    );
    assert_eq!(
        store.status("c1", NOW + 3).expect("revoked").state,
        ConsentState::Revoked
    );
    pump_store_bridge(&mut store, &port, NOW + 4);
    assert_eq!(port.revokes.borrow().as_slice(), ["prompt-closed"]);
    assert!(
        port.polls.borrow().is_empty(),
        "never poll a revoked prompt"
    );

    // Failed open: the next tick retries; once open succeeds the prompt proceeds normally.
    let mut store = pending_store_for(6, 35, 1027);
    let port = FakeBasePort::new(BridgeState::Pending);
    port.fail_open();
    pump_store_bridge(&mut store, &port, NOW + 1);
    pump_store_bridge(&mut store, &port, NOW + 2);
    assert_eq!(port.opens.borrow().len(), 2);
    assert!(port.polls.borrow().is_empty());
    assert_eq!(
        store.status("c1", NOW + 2).expect("pending").state,
        ConsentState::Pending
    );
    port.succeed_open();
    pump_store_bridge(&mut store, &port, NOW + 3);
    pump_store_bridge(&mut store, &port, NOW + 4);
    assert_eq!(port.opens.borrow().len(), 3);
    assert_eq!(port.polls.borrow().as_slice(), ["base-1"]);
}

/// Catalog names come only from validated `regions`/`region-details` router replies;
/// malformed/unsafe names are skipped and an uncached pair falls back to the caller's default.
#[test]
fn catalog_name_cache_remembers_only_validated_names() {
    let mut cache = ConsentNameCache::default();
    let regions = serde_json::json!({
        "ok": true, "operation": "regions",
        "result": {"regions": [{
            "id": 6, "name": "Riverbend",
            "boxes": [
                {"id": 34, "name": "East Shore"},
                {"id": 35, "name": "<b>bad</b>"},
                {"id": 36, "name": "bad\u{7}name"},
                {"id": 0, "name": "Zero"}
            ]
        }]}
    });
    assert_eq!(cache.remember_router_reply(&regions.to_string()), 1);
    assert_eq!(
        cache.names(6, 34),
        Some(ConsentCityNames {
            region_name: "Riverbend".to_owned(),
            city_name: "East Shore".to_owned(),
        })
    );
    assert!(cache.names(6, 35).is_none());
    assert!(cache.names(6, 36).is_none());
    assert!(cache.names(6, 0).is_none());

    let details = serde_json::json!({
        "ok": true, "operation": "region-details",
        "result": {"id": 7, "name": "North", "boxes": [{"id": 40, "name": "Harbor"}]}
    });
    assert_eq!(cache.remember_router_reply(&details.to_string()), 1);
    let names = cache.names(7, 40).expect("region-details cached");
    assert_eq!(names.region_name, "North");
    assert_eq!(names.city_name, "Harbor");

    // Failed, unrelated or malformed replies never populate the cache.
    for reply in [
        r#"{"ok":false,"error":"nope"}"#,
        r#"{"ok":true,"operation":"observe","result":{"regions":[]}}"#,
        r#"{"ok":true,"operation":"regions","result":{"regions":"bad"}}"#,
        "not json",
    ] {
        assert_eq!(cache.remember_router_reply(reply), 0, "{reply}");
    }
    assert!(cache.names(6, 99).is_none());
}

/// A city admitted under a consent grant (outside the configured Sandbox) may be saved
/// and exited while it is the active city; the admission is revoked on return-to-menu or when a
/// different city becomes active, and an unconsented city stays rejected.
#[test]
fn consent_loaded_city_allows_exit_and_revokes_on_return_or_change() {
    let configured = Some(Scope::Exact(target(44, 66, 1_397_555_200)));
    let admitted = target(46, 70, 1026);
    let mut store = store_in_main_menu();
    let LoadAdmission::Pending(_) = admit_load(
        &mut store,
        admitted,
        &names(),
        configured,
        policy(),
        "MCP",
        "main.menu",
        None,
        NOW,
    ) else {
        panic!("out-of-scope load must open a consent prompt");
    };
    store
        .resolve("c1", ConsentDecision::AllowRegion, NOW + 1)
        .expect("allow-region");
    assert_eq!(
        admit_load(
            &mut store,
            admitted,
            &names(),
            configured,
            policy(),
            "MCP",
            "main.menu",
            Some("c1"),
            NOW + 2,
        ),
        LoadAdmission::Dispatch,
        "the allowed consent must dispatch the load"
    );
    let _ = store.take_decision_lines();
    // Load transition: loading may report the admitted region with no city yet; the admission
    // survives until the admitted city is observed in gameplay.
    store.observe_context(
        &ConsentContext {
            phase: Some("loading".to_owned()),
            region_id: Some(46),
            city_uid: None,
        },
        NOW + 3,
    );
    store.observe_context(
        &ConsentContext {
            phase: Some("ingame.hud".to_owned()),
            region_id: Some(46),
            city_uid: Some(1026),
        },
        NOW + 4,
    );
    // save-city / return-to-menu / close-game all use this consent-aware exit decision.
    assert_eq!(
        store.admit_exit("ingame.hud", active(46, 70, 1026), NOW + 5),
        Some(admitted)
    );
    let lines = store.take_decision_lines();
    assert!(
        lines.iter().any(|line| {
            line.contains("action=exit")
                && line.contains("decision=allow")
                && line.contains("reason=consented-active-city")
                && line.contains("city=46/70/1026")
        }),
        "exit allow must be logged: {lines:?}"
    );
    // A different active city in the same region never inherits the admission (and clears it).
    assert_eq!(
        store.admit_exit("ingame.hud", active(46, 70, 9999), NOW + 6),
        None
    );
    assert_eq!(
        store.admit_exit("ingame.hud", active(46, 70, 1026), NOW + 7),
        None,
        "the admission was cleared by the city change"
    );
    // Fresh consent load, then return-to-menu revokes the admission.
    let mut store = store_in_main_menu();
    let LoadAdmission::Pending(_) = admit_load(
        &mut store,
        admitted,
        &names(),
        configured,
        policy(),
        "MCP",
        "main.menu",
        None,
        NOW + 10,
    ) else {
        panic!("prompt expected");
    };
    store
        .resolve("c1", ConsentDecision::AllowRegion, NOW + 11)
        .expect("allow-region");
    assert_eq!(
        admit_load(
            &mut store,
            admitted,
            &names(),
            configured,
            policy(),
            "MCP",
            "main.menu",
            Some("c1"),
            NOW + 12,
        ),
        LoadAdmission::Dispatch
    );
    store.observe_context(
        &ConsentContext {
            phase: Some("ingame.hud".to_owned()),
            region_id: Some(46),
            city_uid: Some(1026),
        },
        NOW + 13,
    );
    assert_eq!(
        store.admit_exit("ingame.hud", active(46, 70, 1026), NOW + 14),
        Some(admitted)
    );
    store.observe_context(
        &ConsentContext {
            phase: Some("main.menu".to_owned()),
            region_id: Some(46),
            city_uid: Some(1026),
        },
        NOW + 15,
    );
    assert_eq!(
        store.admit_exit("ingame.hud", active(46, 70, 1026), NOW + 16),
        None,
        "return-to-menu revokes the consent admission"
    );
    let lines = store.take_decision_lines();
    assert!(
        lines
            .iter()
            .any(|line| line.contains("reason=return-to-menu")),
        "return-to-menu revocation must be logged: {lines:?}"
    );
    // A city the MCP never admitted under consent stays rejected, and admit_exit never authorizes
    // the configured exact-sandbox city (that path keeps the router's configured-target check).
    let mut plain = store_in_game(46, 1026);
    assert_eq!(
        plain.admit_exit("ingame.hud", active(46, 70, 1026), NOW + 20),
        None
    );
    assert!(
        plain
            .take_decision_lines()
            .iter()
            .any(|line| line.contains("decision=deny") && line.contains("reason=no-consented-city"))
    );
    let mut sandbox = store_in_game(44, 1_397_555_200);
    assert_eq!(
        sandbox.admit_exit("ingame.hud", active(44, 66, 1_397_555_200), NOW + 21),
        None
    );
}

/// The live repro used the **city** grant (`Allow`, `scope=city`) and the exit read saw
/// `(None, None)` inside the loaded retail city (`city=-/-/-`). The native observed identity
/// `(46, 1026)` feeds `admit_exit` and matches the admitted city; the city grant is recorded and
/// the allow line names `scope=city`.
#[test]
fn city_grant_exit_resolves_the_native_active_city_and_allows() {
    let configured = Some(Scope::Exact(target(44, 66, 1_397_555_200)));
    let admitted = target(46, 70, 1026);
    let mut store = store_in_main_menu();
    let LoadAdmission::Pending(_) = admit_load(
        &mut store,
        admitted,
        &names(),
        configured,
        policy(),
        "MCP",
        "main.menu",
        None,
        NOW,
    ) else {
        panic!("out-of-scope load must prompt");
    };
    // The modal's Allow grants this exact city once (`scope=city`).
    store
        .resolve("c1", ConsentDecision::Allow, NOW + 1)
        .expect("allow city");
    assert_eq!(
        admit_load(
            &mut store,
            admitted,
            &names(),
            configured,
            policy(),
            "MCP",
            "main.menu",
            Some("c1"),
            NOW + 2,
        ),
        LoadAdmission::Dispatch
    );
    store.observe_context(
        &ConsentContext {
            phase: Some("loading".to_owned()),
            region_id: Some(46),
            city_uid: None,
        },
        NOW + 3,
    );
    store.observe_context(
        &ConsentContext {
            phase: Some("city".to_owned()),
            region_id: Some(46),
            city_uid: Some(1026),
        },
        NOW + 4,
    );
    let _ = store.take_decision_lines();
    // The UI reports no region/UID in a city and the native readiness sample can lag the
    // load by a UI sync tick. An empty observation neither confirms nor contradicts the admission:
    // the host forwards the admitted target (logged `consented-active-city-unobserved`) and the
    // router revalidates the live identity on the game thread.
    let unobserved = crate::game_operations::exit_active_identity(None, None, None);
    assert_eq!(
        store.admit_exit("city", unobserved, NOW + 5),
        Some(admitted)
    );
    let lines = store.take_decision_lines();
    assert!(
        lines.iter().any(|line| {
            line.contains("id=c1")
                && line.contains("action=exit")
                && line.contains("city=46/70/1026")
                && line.contains("decision=allow")
                && line.contains("reason=consented-active-city-unobserved")
                && line.contains("scope=city")
        }),
        "an unobserved active identity must forward the admitted target: {lines:?}"
    );
    // Native `city_readiness_v1` supplies the complete triple (region, box/city id, city UID); the
    // city grant allows the exit and the line names all three ids.
    let native = crate::game_operations::exit_active_identity(Some((46, 70, 1026)), None, None);
    assert_eq!(store.admit_exit("city", native, NOW + 6), Some(admitted));
    let lines = store.take_decision_lines();
    assert!(
        lines.iter().any(|line| {
            line.contains("id=c1")
                && line.contains("action=exit")
                && line.contains("city=46/70/1026")
                && line.contains("decision=allow")
                && line.contains("reason=consented-active-city")
                && line.contains("scope=city")
        }),
        "city-grant exit allow must be logged with scope=city: {lines:?}"
    );
    // A positively observed different active city (same region, different UID) is denied with
    // `active-city-mismatch` and clears the admission.
    assert_eq!(
        store.admit_exit("city", active_without_city_id(46, 9999), NOW + 7),
        None
    );
    let lines = store.take_decision_lines();
    assert!(
        lines.iter().any(|line| {
            line.contains("action=exit")
                && line.contains("city=46/-/9999")
                && line.contains("decision=deny")
                && line.contains("reason=active-city-mismatch")
        }),
        "a different active city must be logged as active-city-mismatch: {lines:?}"
    );
    assert_eq!(
        store.admit_exit("city", native, NOW + 8),
        None,
        "a different active city clears the admission"
    );
}

/// Live repro (regions 48/49): a consented out-of-scope city is loaded from a menu whose
/// tracked region is stale. Observing the admitted region for the first time must not be treated
/// as a region change that revokes the admission (`no-consented-city`); an unread box/city id
/// still matches the unique admitted `(region, uid)`; a contradictory box id is denied.
#[test]
fn stale_menu_region_and_unread_city_id_keep_the_consented_exit_allowed() {
    let configured = Some(Scope::Exact(target(44, 66, 1_397_555_200)));
    let admitted = target(48, 80, 1_397_555_206);
    let mut store = store_in_main_menu();
    // The menu still reports the previously viewed region/box.
    store.observe_context(
        &ConsentContext {
            phase: Some("main.menu".to_owned()),
            region_id: Some(47),
            city_uid: Some(1_397_555_201),
        },
        NOW,
    );
    let LoadAdmission::Pending(_) = admit_load(
        &mut store,
        admitted,
        &names(),
        configured,
        policy(),
        "MCP",
        "main.menu",
        None,
        NOW + 1,
    ) else {
        panic!("out-of-scope load must prompt");
    };
    store
        .resolve("c1", ConsentDecision::Allow, NOW + 2)
        .expect("allow city");
    assert_eq!(
        admit_load(
            &mut store,
            admitted,
            &names(),
            configured,
            policy(),
            "MCP",
            "main.menu",
            Some("c1"),
            NOW + 3,
        ),
        LoadAdmission::Dispatch
    );
    let _ = store.take_decision_lines();
    // A menu preview of a different region while the admitted load is in flight must not cancel
    // the admission before the load lands.
    store.observe_context(
        &ConsentContext {
            phase: Some("main.menu".to_owned()),
            region_id: Some(46),
            city_uid: Some(1_397_555_200),
        },
        NOW + 4,
    );
    // `loading` tick with the UI identity absent (Base drops its region context outside the menu).
    store.observe_context(
        &ConsentContext {
            phase: Some("loading".to_owned()),
            region_id: None,
            city_uid: None,
        },
        NOW + 5,
    );
    // The first observation of the admitted region (48) must not look like a region change away
    // from the stale menu region (47); the live failure logged `no-consented-city` here.
    assert_eq!(
        store.admit_exit("loading", active(48, 80, 1_397_555_206), NOW + 6),
        Some(admitted),
        "observing the admitted region/uid for the first time must keep the admission"
    );
    let lines = store.take_decision_lines();
    assert!(
        lines.iter().any(|line| {
            line.contains("action=exit")
                && line.contains("city=48/80/1397555206")
                && line.contains("decision=allow")
                && line.contains("reason=consented-active-city")
        }),
        "allow line must carry the complete observed region/box/uid triple: {lines:?}"
    );
    // Region+UID fallback when the box/city id is unread still matches the admitted record.
    assert_eq!(
        store.admit_exit(
            "ingame.hud",
            active_without_city_id(48, 1_397_555_206),
            NOW + 7
        ),
        Some(admitted),
        "region+UID fallback must allow when the box city id is unread"
    );
    let lines = store.take_decision_lines();
    assert!(lines.iter().any(|line| {
        line.contains("action=exit")
            && line.contains("city=48/80/1397555206")
            && line.contains("decision=allow")
            && line.contains("reason=consented-active-city")
    }));
    // A different box/city id in the same region with the same UID is positively contradictory.
    assert_eq!(
        store.admit_exit("ingame.hud", active(48, 81, 1_397_555_206), NOW + 8),
        None
    );
    let lines = store.take_decision_lines();
    assert!(
        lines.iter().any(|line| {
            line.contains("action=exit")
                && line.contains("city=48/81/1397555206")
                && line.contains("decision=deny")
                && line.contains("reason=active-city-mismatch")
        }),
        "a contradictory box id must be logged as active-city-mismatch: {lines:?}"
    );
    assert_eq!(
        store.admit_exit("ingame.hud", active(48, 80, 1_397_555_206), NOW + 9),
        None,
        "the box-id mismatch clears the admission"
    );
}

/// After the admitted city became active, returning to the menu through a `loading`
/// sample (the real `QuitToMainMenu` transition) clears the admission; a configured-Sandbox city
/// is never admitted and keeps its `no-consented-city` fall-through; an unconsented city is
/// rejected.
#[test]
fn admitted_city_return_through_loading_revokes_and_sandbox_stays_unconsented() {
    let configured = Some(Scope::Exact(target(44, 66, 1_397_555_200)));
    let admitted = target(49, 87, 1_397_555_204);
    let mut store = store_in_main_menu();
    let LoadAdmission::Pending(_) = admit_load(
        &mut store,
        admitted,
        &names(),
        configured,
        policy(),
        "MCP",
        "main.menu",
        None,
        NOW,
    ) else {
        panic!("out-of-scope load must prompt");
    };
    store
        .resolve("c1", ConsentDecision::Allow, NOW + 1)
        .expect("allow city");
    assert_eq!(
        admit_load(
            &mut store,
            admitted,
            &names(),
            configured,
            policy(),
            "MCP",
            "main.menu",
            Some("c1"),
            NOW + 2,
        ),
        LoadAdmission::Dispatch
    );
    store.observe_context(
        &ConsentContext {
            phase: Some("ingame.hud".to_owned()),
            region_id: Some(49),
            city_uid: Some(1_397_555_204),
        },
        NOW + 3,
    );
    assert_eq!(
        store.admit_exit("ingame.hud", active(49, 87, 1_397_555_204), NOW + 4),
        Some(admitted)
    );
    let _ = store.take_decision_lines();
    // QuitToMainMenu: ingame.hud -> loading -> main.menu (the admitted city was active).
    store.observe_context(
        &ConsentContext {
            phase: Some("loading".to_owned()),
            region_id: None,
            city_uid: None,
        },
        NOW + 5,
    );
    store.observe_context(
        &ConsentContext {
            phase: Some("main.menu".to_owned()),
            region_id: None,
            city_uid: None,
        },
        NOW + 6,
    );
    assert_eq!(
        store.admit_exit("main.menu", ActiveCityIdentity::default(), NOW + 7),
        None,
        "returning to the menu after the admitted city was active revokes the admission"
    );
    let lines = store.take_decision_lines();
    assert!(
        lines.iter().any(|line| {
            line.contains("action=exit")
                && line.contains("decision=deny")
                && line.contains("reason=no-consented-city")
        }),
        "{lines:?}"
    );
    // Configured-Sandbox city: never admitted by `admit_exit` (falls through to the sandbox
    // router check), and the deny line now carries the complete observed triple.
    let mut sandbox = store_in_game(44, 1_397_555_200);
    assert_eq!(
        sandbox.admit_exit("ingame.hud", active(44, 66, 1_397_555_200), NOW + 8),
        None
    );
    let lines = sandbox.take_decision_lines();
    assert!(
        lines.iter().any(|line| {
            line.contains("action=exit")
                && line.contains("city=44/66/1397555200")
                && line.contains("decision=deny")
                && line.contains("reason=no-consented-city")
        }),
        "configured-Sandbox exit keeps the deny line and the sandbox fall-through: {lines:?}"
    );
    // An unconsented out-of-scope city is rejected with the complete observed triple.
    let mut plain = store_in_game(49, 1_397_555_204);
    assert_eq!(
        plain.admit_exit("ingame.hud", active(49, 87, 1_397_555_204), NOW + 9),
        None
    );
    let lines = plain.take_decision_lines();
    assert!(lines.iter().any(|line| {
        line.contains("action=exit")
            && line.contains("city=49/87/1397555204")
            && line.contains("decision=deny")
            && line.contains("reason=no-consented-city")
    }));
}
