#![forbid(unsafe_code)]

//! Core host-side MCP consent state machine and `pendingConsent` receipt.
//!
//! The host owns the trusted admission decision; the Simoder-Base consent service owns the modal
//! UI and its own copy of the session state (`Simoder-Base/docs/CONSENT.md`). This module is the
//! core half:
//!
//! - the in-memory state machine `pending -> allowed | denied | timeout | revoked -> consumed`
//!   (single pending prompt per host session, single-use consume, deadline, revocation on city /
//!   region / menu / reload, deny-by-default, no persistence);
//! - the exact `pendingConsent` receipt serialized for the MCP host/tool layer;
//! - [`admit_load`], the outside-scope admission gate: an explicit-scope `load-city` whose target
//!   is outside the configured scope either keeps the old immediate denial
//!   (`allowPromptOutsideScope: false` or unarmed), or opens a consent prompt and returns the
//!   `PendingConsent` receipt until the user allows **and** the host consumes the grant. A
//!   sandbox-class scope and an exact in-scope target remain unchanged.
//!
//! Wiring anchors for (`win32_game_operations:host_scoped_game_operation`): resolve the
//! effective scope and [`PromptPolicy`], call [`admit_load`] before `ScopedOperation::router_packet`
//! for `LoadCity`, return the `PendingConsent` JSON as the pending reply (never enqueue a game job
//! while pending/denied), and submit the caller's `consentId` on the resume call. The permitted
//! dispatch target is the consented `SandboxTarget`; the commit-time `authorize` closure must still
//! re-check mode/phase/identity, the permit and `session.mutate`. The host should feed
//! `observe_context` from the UI/city observation and drain [`ConsentStore::take_decision_lines`]
//! into the mod log (`mcp-consent …`).

use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::num::NonZeroU32;

use serde::{Deserialize, Serialize};
use simoder_formats::{
    DEFAULT_PROMPT_TIMEOUT_SECONDS, MAX_PROMPT_TIMEOUT_SECONDS, MIN_PROMPT_TIMEOUT_SECONDS,
};

use crate::automation_scope::{PromptPolicy, Scope};
use crate::game_operations::{ActiveCityIdentity, SandboxTarget};

/// Maximum retained consent records per host session (bounded, in-memory only).
const MAX_RECORDS: usize = 32;
/// Maximum retained decision-log lines per host session.
const MAX_DECISION_LINES: usize = 64;
/// Maximum length of a validated region/city display name.
const NAME_LIMIT: usize = 80;
/// Maximum length of a reason string.
const REASON_LIMIT: usize = 160;
/// Fixed requester labels a consent prompt may show.
const REQUESTER_LABELS: [&str; 3] = ["MCP", "DevTools", "MCP / DevTools"];
/// Fallback bridge timeout (seconds) when a pending record has no deadline (defensive).
///
/// Derived from the single prompt-timeout source of truth [`DEFAULT_PROMPT_TIMEOUT_SECONDS`]
/// (`AutomationConfig::default`), so the fallback cannot drift from the configured default.
const DEFAULT_BRIDGE_SECONDS: u64 = DEFAULT_PROMPT_TIMEOUT_SECONDS as u64;

/// Action a consent prompt authorizes. One consent authorizes one action only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ConsentAction {
    /// Enter a city (`load-city`).
    Load,
    /// Save the active city (`save-city`).
    Save,
    /// Save and exit to the main menu (`return-to-menu` / `close-game`).
    Exit,
}

impl ConsentAction {
    /// Lowercase token used in receipts and decision lines.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Load => "load",
            Self::Save => "save",
            Self::Exit => "exit",
        }
    }

    /// Whether the action is a city-entry action (allowed on the main menu).
    const fn is_load(self) -> bool {
        matches!(self, Self::Load)
    }
}

/// Scope of an allowed grant: one exact city (single use) or the whole region for this session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum ConsentScope {
    /// Not decided yet, denied, timed out or revoked.
    #[default]
    None,
    /// One exact `(regionId, cityId, cityUid)` target, single use.
    City,
    /// `(regionId, action)` for the session; revoked on return-to-menu, region change or reload.
    RegionSession,
}

impl ConsentScope {
    /// Token used in receipts and decision lines.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::City => "city",
            Self::RegionSession => "region-session",
        }
    }
}

/// Lifecycle state of one consent record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ConsentState {
    /// Prompt is open; the caller polls the receipt.
    Pending,
    /// The user allowed it; the grant is waiting for its single consume.
    Allowed,
    /// The user denied it (or the modal was closed).
    Denied,
    /// No decision arrived before the deadline (deny-by-default).
    Timeout,
    /// Revoked by city/region/menu/reload/phase change or a mismatched consume.
    Revoked,
    /// The grant was handed out once.
    Consumed,
}

/// Stable reason a consent request was refused without a record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConsentError {
    /// The spec was incomplete or contained an invalid/unsafe value.
    InvalidSpec,
    /// Another consent prompt is already pending.
    Busy,
    /// The action is not promptable in the current UI phase.
    PhaseNotAllowed,
    /// No record with that consent id exists.
    NotFound,
    /// The record is not pending (already decided, revoked, timed out or consumed).
    NotPending,
    /// The record is not an allowed grant awaiting consume (the current state is reported).
    NotAllowed(ConsentState),
    /// The expected target did not match the grant; all consent was revoked.
    GrantMismatch,
    /// The service was stopped (mod reload/teardown).
    Stopped,
}

impl ConsentError {
    /// Stable machine-readable error token for the host/tool layer.
    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::InvalidSpec => "invalid-spec",
            Self::Busy => "consent-busy",
            Self::PhaseNotAllowed => "phase-not-allowed",
            Self::NotFound => "not-found",
            Self::NotPending => "not-pending",
            Self::NotAllowed(_) => "not-allowed",
            Self::GrantMismatch => "grant-mismatch",
            Self::Stopped => "base-stopped",
        }
    }
}

impl fmt::Display for ConsentError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.code())
    }
}

/// Validated request to open an in-game consent prompt.
///
/// The core host composes every field from validated native catalog reads (`GetRegionDetails` /
/// `PlayingRegions` / active identity); MCP-supplied free text never reaches the prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ConsentSpec {
    /// Action to authorize.
    pub(crate) action: ConsentAction,
    /// Region that contains the exact target city.
    pub(crate) region_id: u32,
    /// Box/city identifier of the exact target city.
    pub(crate) city_id: u32,
    /// Persisted city UID of the exact target city.
    pub(crate) city_uid: u32,
    /// Display name validated by the host.
    pub(crate) region_name: String,
    /// Display name validated by the host.
    pub(crate) city_name: String,
    /// Fixed requester label (`MCP`, `DevTools` or `MCP / DevTools`).
    pub(crate) requester: String,
    /// Optional short reason shown in the prompt (for example `outside configured scope`).
    pub(crate) reason: Option<String>,
    /// Prompt deadline in seconds (`10..=600`, `120` default by policy).
    pub(crate) timeout_seconds: u16,
}

/// User decision applied to a pending prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConsentDecision {
    /// Allow this exact city once.
    Allow,
    /// Allow this action for this region for the session.
    AllowRegion,
    /// Deny; the caller receives the denial reason.
    Deny,
}

/// Exact target the caller expects a grant for; a mismatch revokes all consent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ConsentExpectation {
    /// Expected action.
    pub(crate) action: ConsentAction,
    /// Expected region.
    pub(crate) region_id: u32,
    /// Expected box/city id (required for a city grant; ignored for a region-session grant).
    pub(crate) city_id: u32,
    /// Expected city UID (required for a city grant; ignored for a region-session grant).
    pub(crate) city_uid: u32,
}

/// Host-side grant returned by [`ConsentStore::consume`] (single use).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ConsentGrant {
    /// Consent record id.
    pub(crate) consent_id: String,
    /// Action this grant authorizes.
    pub(crate) action: ConsentAction,
    /// Region of the authorized target.
    pub(crate) region_id: u32,
    /// Box/city identifier of the authorized target.
    pub(crate) city_id: u32,
    /// Persisted city UID of the authorized target.
    pub(crate) city_uid: u32,
    /// Display name of the region.
    pub(crate) region_name: String,
    /// Display name of the city.
    pub(crate) city_name: String,
    /// Requester label shown in the prompt.
    pub(crate) requester: String,
    /// `city` (one-shot) or `region-session`.
    pub(crate) scope: ConsentScope,
}

/// City the MCP admitted under a consent grant.
///
/// A consent-allowed out-of-scope load is not a configured-Sandbox city, so the router's
/// `requireActiveSandbox` would reject `save-city`/`return-to-menu`/`close-game` for it. The
/// admitted identity records the city the host actually dispatched the load for, plus its consent
/// metadata, so exit/save can be authorized for exactly that active city and nothing else. It is
/// cleared on return-to-menu, mod reload, a non-consent load dispatch, or when a finalized in-game
/// observation positively names a different active city/region. An empty or partial observation
/// (the UI drops its region context inside a city and the native readiness sample can lag the
/// load) neither confirms nor contradicts the admission: the host forwards the admitted target and
/// the router revalidates the live active identity before dispatching save/exit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AdmittedCity {
    /// Consent record id that admitted the load (or `none` for a region-session auto-allow).
    pub(crate) consent_id: String,
    /// Region of the admitted city.
    pub(crate) region_id: u32,
    /// Box/city identifier of the admitted city.
    pub(crate) city_id: u32,
    /// Persisted city UID of the admitted city.
    pub(crate) city_uid: u32,
    /// Grant scope (`city` or `region-session`) for the decision log.
    pub(crate) scope: ConsentScope,
}

/// Narrow port to the Simoder-Base consent modal (`4954881`: `mods-ui.requestConsent`,
/// `consentStatus`, `consumeConsent`, `revokeConsents`, `observeConsentContext`).
///
/// The host admission keeps the trusted [`ConsentStore`]; a concrete adapter on the game thread
/// forwards the prompt to Base (through the existing `base_bridge` mods-UI call pattern or a
/// `__simoder_base.consent` binding) and mirrors the user's decision back with
/// [`ConsentStore::resolve`]. Until that adapter is wired, the host state machine can still
/// be driven by a native cancel (`resolve(Deny)`) or tests; the modal is not opened by the host
/// yet. The trait keeps that seam explicit and mockable.
pub(crate) trait BaseConsentPrompt {
    /// Ask Base to open the modal for `spec`; returns the Base-side consent id.
    fn open(&self, spec: &ConsentSpec) -> Result<String, String>;
    /// Poll Base's receipt state for `consent_id` (`pending`, `allowed`, `denied`, `timeout`,
    /// `revoked`, `consumed`).
    fn poll(&self, consent_id: &str) -> Result<BridgeState, String>;
    /// Drop Base-side pending/allowed consent (city change, return-to-menu, mod reload).
    fn revoke(&self, reason: &str) -> Result<(), String>;
}

/// State reported by the Base modal for a bridged prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum BridgeState {
    /// Base still shows the modal; the host keeps polling.
    #[default]
    Pending,
    /// Base reports the user allowed this exact city.
    Allowed,
    /// Base reports the user allowed this region/action for the session.
    AllowedRegion,
    /// Base reports the user denied (or closed) the prompt.
    Denied,
    /// Base reports its prompt deadline passed.
    Timeout,
    /// Base reports the prompt was revoked (city/region/menu/reload).
    Revoked,
    /// Base reports the grant was already consumed.
    Consumed,
    /// Base has no record (fresh/reloaded VM, unknown id); the host keeps its own deadline.
    Unknown,
}

/// One pending core prompt as seen by the Base modal bridge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BridgePending {
    /// Core consent id.
    pub(crate) consent_id: String,
    /// Spec to send to Base when no Base prompt has been opened yet.
    pub(crate) spec: ConsentSpec,
    /// Base-side consent id once opened (`None` → call [`BaseConsentPrompt::open`]).
    pub(crate) base_consent_id: Option<String>,
}

/// `pendingConsent` receipt shape expected by the MCP host/tool layer (`docs/CONSENT.md`).
///
/// Serialized field names match `Simoder-Base/docs/CONSENT.md` exactly: `consentId`, `state`,
/// `action`, `regionId`, `cityId`, `cityUid`, `regionName`, `cityName`, `requester`, `reason`,
/// `scope`, `deadlineUnix`, `remainingMs`, `decisionReason`, `revokedReason`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PendingConsent {
    /// Consent record id (opaque; echoed on resume/consume).
    pub(crate) consent_id: String,
    /// Current lifecycle state.
    pub(crate) state: ConsentState,
    /// Action the prompt asks about.
    pub(crate) action: ConsentAction,
    /// Region of the exact target city.
    pub(crate) region_id: u32,
    /// Box/city identifier of the exact target city.
    pub(crate) city_id: u32,
    /// Persisted city UID of the exact target city.
    pub(crate) city_uid: u32,
    /// Region display name.
    pub(crate) region_name: String,
    /// City display name.
    pub(crate) city_name: String,
    /// Fixed requester label.
    pub(crate) requester: String,
    /// Optional reason shown in the modal (for example `outside configured scope`).
    pub(crate) reason: Option<String>,
    /// `none` while pending/terminal, `city` or `region-session` once allowed/consumed.
    pub(crate) scope: ConsentScope,
    /// Deadline in Unix seconds for a pending city prompt; `null` otherwise.
    pub(crate) deadline_unix: Option<u64>,
    /// Remaining milliseconds until the deadline (`0` when not pending).
    pub(crate) remaining_ms: u64,
    /// Stable decision reason (`user-allow`, `user-allow-region`, `user-deny`, `timeout`,
    /// `region-session`, …).
    pub(crate) decision_reason: Option<String>,
    /// Revocation reason when the state is `revoked`.
    pub(crate) revoked_reason: Option<String>,
}

/// UI/city context reported by the host to revoke stale consent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ConsentContext {
    /// Observed UI phase (`main.menu`, `ingame.hud`, `ingame.options`, `loading`, …).
    pub(crate) phase: Option<String>,
    /// Observed active region id, when known.
    pub(crate) region_id: Option<u32>,
    /// Observed active city UID, when known.
    pub(crate) city_uid: Option<u32>,
}

/// Names shown in the modal for the target city; composed from validated catalog reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ConsentCityNames {
    /// Region display name.
    pub(crate) region_name: String,
    /// City display name.
    pub(crate) city_name: String,
}

/// Validated region/city display names cached from the game-thread catalog read
/// (`PlayingRegions` / `GetRegionDetails` router replies; keyed by `(regionId, cityId)`).
///
/// The cache is populated only from catalog JSON produced by the game/UI bridge and validated by
/// the same name rules as a [`ConsentSpec`]; MCP-supplied names never enter it. The admission path
/// uses a cached pair when present and keeps the deterministic `Region {id}`/`City {id}` fallback
/// only when no catalog read has supplied the pair yet.
#[derive(Debug, Default)]
pub(crate) struct ConsentNameCache {
    names: BTreeMap<(u32, u32), (String, String)>,
}

impl ConsentNameCache {
    /// Read a router reply for `regions` or `region-details` and cache every valid
    /// `(regionId, cityId) -> (regionName, cityName)` pair; returns how many pairs were cached.
    pub(crate) fn remember_router_reply(&mut self, reply: &str) -> usize {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(reply) else {
            return 0;
        };
        if value.get("ok").and_then(serde_json::Value::as_bool) != Some(true) {
            return 0;
        }
        let operation = value
            .get("operation")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let result = value.get("result").unwrap_or(&value);
        let mut inserted = 0;
        match operation {
            "regions" => {
                let regions = result
                    .get("regions")
                    .and_then(serde_json::Value::as_array)
                    .or_else(|| result.as_array());
                if let Some(regions) = regions {
                    for region in regions {
                        inserted += self.remember_region(region);
                    }
                }
            }
            "region-details" => {
                inserted += self.remember_region(result.get("region").unwrap_or(result));
            }
            _ => {}
        }
        inserted
    }

    fn remember_region(&mut self, region: &serde_json::Value) -> usize {
        let region_id = region
            .get("id")
            .and_then(serde_json::Value::as_u64)
            .and_then(|id| u32::try_from(id).ok())
            .filter(|id| *id != 0);
        let region_name = region
            .get("name")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|name| valid_name(name));
        let (Some(region_id), Some(region_name)) = (region_id, region_name) else {
            return 0;
        };
        let Some(boxes) = region.get("boxes").and_then(serde_json::Value::as_array) else {
            return 0;
        };
        let mut inserted = 0;
        for city in boxes {
            let city_id = city
                .get("id")
                .and_then(serde_json::Value::as_u64)
                .and_then(|id| u32::try_from(id).ok())
                .filter(|id| *id != 0);
            let city_name = city
                .get("name")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|name| valid_name(name));
            if let (Some(city_id), Some(city_name)) = (city_id, city_name) {
                self.names.insert(
                    (region_id, city_id),
                    (region_name.to_owned(), city_name.to_owned()),
                );
                inserted += 1;
            }
        }
        inserted
    }

    /// Cached names for one exact target, if the catalog read supplied them.
    pub(crate) fn names(&self, region_id: u32, city_id: u32) -> Option<ConsentCityNames> {
        self.names
            .get(&(region_id, city_id))
            .map(|(region_name, city_name)| ConsentCityNames {
                region_name: region_name.clone(),
                city_name: city_name.clone(),
            })
    }
}

/// Result of the outside-scope `load-city` admission gate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LoadAdmission {
    /// The caller may dispatch the load (in scope, sandbox class, or an allowed+consumed grant).
    Dispatch,
    /// The consent prompt is pending or allowed but unconsumed; return this receipt and do not
    /// dispatch.
    Pending(PendingConsent),
    /// The request is refused with a stable reason; do not dispatch.
    Denied(&'static str),
}

/// Immediate-denial reasons (the pre-consent wording is preserved for `allowPromptOutsideScope:
/// false`).
pub(crate) const OUTSIDE_SCOPE_DENIED: &str = "The requested city is outside the configured automation Sandbox (an exact city scope admits only its configured regionId/cityId/cityUid; use a sandboxClass-only automation scope to load any claimed Sandbox city)";
const NO_SCOPE_DENIED: &str = "No automation Sandbox is configured in Simoder";
const PHASE_DENIED: &str = "The MCP consent prompt is not available in the current UI phase";
const CONSENT_DENIED: &str = "MCP consent was denied for this city";
const CONSENT_TIMEOUT: &str = "MCP consent timed out for this city";
const CONSENT_REVOKED: &str = "MCP consent was revoked for this city";
const CONSENT_CONSUMED: &str = "MCP consent was already consumed";
const CONSENT_MISMATCH: &str = "MCP consent does not match the requested city";
const CONSENT_UNKNOWN: &str = "MCP consent is unknown or no longer available";
const CONSENT_BUSY: &str = "Another MCP consent prompt is pending";
const CONSENT_SPEC_DENIED: &str = "The MCP consent request could not be composed from the target";

#[derive(Debug, Clone)]
struct Record {
    consent_id: String,
    state: ConsentState,
    action: ConsentAction,
    region_id: u32,
    city_id: u32,
    city_uid: u32,
    region_name: String,
    city_name: String,
    requester: String,
    reason: Option<String>,
    scope: ConsentScope,
    deadline_unix: Option<u64>,
    decided_at: Option<u64>,
    decision_reason: Option<String>,
    consumed_at: Option<u64>,
    revoked_reason: Option<String>,
}

/// Bounded host-side consent store for one native session (`(owner, client session)`).
///
/// In-memory only; never persisted. The host feeds [`Self::observe_context`] from its UI/city
/// observation and calls [`admit_load`] before dispatching an outside-scope `load-city`.
#[derive(Debug, Default)]
pub(crate) struct ConsentStore {
    next_id: u64,
    pending_id: Option<String>,
    records: VecDeque<Record>,
    region_grants: Vec<(u32, ConsentAction)>,
    last_phase: Option<String>,
    last_region_id: Option<u32>,
    last_city_uid: Option<u32>,
    /// Core consent id → Base modal consent id for prompts opened through the Base bridge.
    bridge_base_ids: BTreeMap<String, String>,
    decision_lines: VecDeque<String>,
    stopped: bool,
    /// City most recently admitted under a consent grant; see [`AdmittedCity`].
    admitted_city: Option<AdmittedCity>,
    /// Whether the admitted city has been observed as the active in-game city since the load was
    /// admitted. Distinguishes "load dispatched, city not active yet" from "the city was entered
    /// and then left (return-to-menu)"; see [`Self::observe_context`].
    admitted_observed_active: bool,
}

impl ConsentStore {
    /// Create an empty consent store for one host session.
    #[cfg(test)]
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Stop the store (mod reload/teardown): revoke everything and refuse further requests.
    pub(crate) fn stop(&mut self, now: u64) {
        if self.stopped {
            return;
        }
        self.revoke_all("mod-reload", now);
        self.stopped = true;
    }

    /// Take the bounded decision-log lines accumulated since the last drain.
    pub(crate) fn take_decision_lines(&mut self) -> Vec<String> {
        self.decision_lines.drain(..).collect()
    }

    /// Open a prompt (or auto-allow from a region-session grant) and return its receipt.
    ///
    /// Fail-closed: invalid specs, an unknown/disallowed UI phase, or an already pending prompt are
    /// rejected without creating a record.
    pub(crate) fn request(
        &mut self,
        spec: &ConsentSpec,
        now: u64,
    ) -> Result<PendingConsent, ConsentError> {
        if self.stopped {
            return Err(ConsentError::Stopped);
        }
        self.expire(now);
        validate_spec(spec)?;
        let phase = self
            .last_phase
            .clone()
            .ok_or(ConsentError::PhaseNotAllowed)?;
        if !phase_allows(spec.action, &phase) {
            self.log_denied_spec(spec, "phase-not-allowed");
            return Err(ConsentError::PhaseNotAllowed);
        }
        if self.pending_id.is_some() {
            self.log_denied_spec(spec, "consent-busy");
            return Err(ConsentError::Busy);
        }
        let receipt = if self
            .region_grants
            .iter()
            .any(|(region_id, action)| *region_id == spec.region_id && *action == spec.action)
            && self
                .last_region_id
                .is_none_or(|region_id| region_id == spec.region_id)
        {
            let consent_id = self.allocate_id();
            let record = Record {
                consent_id: consent_id.clone(),
                state: ConsentState::Allowed,
                action: spec.action,
                region_id: spec.region_id,
                city_id: spec.city_id,
                city_uid: spec.city_uid,
                region_name: spec.region_name.clone(),
                city_name: spec.city_name.clone(),
                requester: spec.requester.clone(),
                reason: spec.reason.clone(),
                scope: ConsentScope::RegionSession,
                deadline_unix: None,
                decided_at: Some(now),
                decision_reason: Some("region-session".to_owned()),
                consumed_at: None,
                revoked_reason: None,
            };
            self.push_record(record.clone());
            self.log_decision(&record, "allow", "region-session", "region-session");
            self.receipt(&record, now)
        } else {
            let consent_id = self.allocate_id();
            let timeout = u64::from(
                spec.timeout_seconds
                    .clamp(MIN_PROMPT_TIMEOUT_SECONDS, MAX_PROMPT_TIMEOUT_SECONDS),
            );
            let record = Record {
                consent_id: consent_id.clone(),
                state: ConsentState::Pending,
                action: spec.action,
                region_id: spec.region_id,
                city_id: spec.city_id,
                city_uid: spec.city_uid,
                region_name: spec.region_name.clone(),
                city_name: spec.city_name.clone(),
                requester: spec.requester.clone(),
                reason: spec.reason.clone(),
                scope: ConsentScope::None,
                deadline_unix: Some(now.saturating_add(timeout)),
                decided_at: None,
                decision_reason: None,
                consumed_at: None,
                revoked_reason: None,
            };
            self.push_record(record.clone());
            self.pending_id = Some(consent_id);
            self.receipt(&record, now)
        };
        Ok(receipt)
    }

    /// Read-only poll receipt; never blocks. Expires a pending prompt whose deadline passed.
    pub(crate) fn status(
        &mut self,
        consent_id: &str,
        now: u64,
    ) -> Result<PendingConsent, ConsentError> {
        if self.stopped {
            return Err(ConsentError::Stopped);
        }
        self.expire(now);
        let record = self
            .find(consent_id)
            .cloned()
            .ok_or(ConsentError::NotFound)?;
        Ok(self.receipt(&record, now))
    }

    /// Apply a user decision to a pending prompt (or simulate a denial/cancel from the host).
    pub(crate) fn resolve(
        &mut self,
        consent_id: &str,
        decision: ConsentDecision,
        now: u64,
    ) -> Result<PendingConsent, ConsentError> {
        if self.stopped {
            return Err(ConsentError::Stopped);
        }
        self.expire(now);
        let index = self.index_of(consent_id).ok_or(ConsentError::NotFound)?;
        if self.records[index].state != ConsentState::Pending {
            return Err(ConsentError::NotPending);
        }
        let (action, region_id) = {
            let record = &mut self.records[index];
            record.decided_at = Some(now);
            match decision {
                ConsentDecision::Allow => {
                    record.state = ConsentState::Allowed;
                    record.scope = ConsentScope::City;
                    record.decision_reason = Some("user-allow".to_owned());
                    (record.action, record.region_id)
                }
                ConsentDecision::AllowRegion => {
                    record.state = ConsentState::Allowed;
                    record.scope = ConsentScope::RegionSession;
                    record.decision_reason = Some("user-allow-region".to_owned());
                    (record.action, record.region_id)
                }
                ConsentDecision::Deny => {
                    record.state = ConsentState::Denied;
                    record.scope = ConsentScope::None;
                    record.decision_reason = Some("user-deny".to_owned());
                    (record.action, record.region_id)
                }
            }
        };
        self.pending_id = None;
        if decision == ConsentDecision::AllowRegion {
            self.region_grants.push((region_id, action));
        }
        let record = self.records[index].clone();
        match decision {
            ConsentDecision::Allow => {
                self.log_decision(&record, "allow", "user-allow", "city");
            }
            ConsentDecision::AllowRegion => {
                self.log_decision(&record, "allow", "user-allow-region", "region-session");
            }
            ConsentDecision::Deny => {
                self.log_decision(&record, "deny", "user-deny", "none");
            }
        }
        Ok(self.receipt(&record, now))
    }

    /// Consume an allowed grant once, checking the expected exact target.
    ///
    /// A mismatch revokes all consent (fail closed) and returns [`ConsentError::GrantMismatch`].
    pub(crate) fn consume(
        &mut self,
        consent_id: &str,
        expected: &ConsentExpectation,
        now: u64,
    ) -> Result<ConsentGrant, ConsentError> {
        if self.stopped {
            return Err(ConsentError::Stopped);
        }
        self.expire(now);
        let index = self.index_of(consent_id).ok_or(ConsentError::NotFound)?;
        let state = self.records[index].state;
        if state != ConsentState::Allowed {
            return Err(ConsentError::NotAllowed(state));
        }
        let record = self.records[index].clone();
        let matches = expected.action == record.action
            && expected.region_id == record.region_id
            && (record.scope == ConsentScope::RegionSession
                || (expected.city_id == record.city_id && expected.city_uid == record.city_uid));
        if !matches {
            self.records[index].state = ConsentState::Revoked;
            self.records[index].decided_at = Some(now);
            self.records[index].revoked_reason = Some("grant-mismatch".to_owned());
            let revoked = self.records[index].clone();
            self.pending_id = None;
            self.log_decision(&revoked, "deny", "grant-mismatch", revoked.scope.as_str());
            self.revoke_all_internal("grant-mismatch", now);
            return Err(ConsentError::GrantMismatch);
        }
        self.records[index].state = ConsentState::Consumed;
        self.records[index].consumed_at = Some(now);
        Ok(ConsentGrant {
            consent_id: record.consent_id,
            action: record.action,
            region_id: record.region_id,
            city_id: record.city_id,
            city_uid: record.city_uid,
            region_name: record.region_name,
            city_name: record.city_name,
            requester: record.requester,
            scope: record.scope,
        })
    }

    /// Report a UI phase / region / city observation; revokes stale pending and allowed consent.
    ///
    /// A consent admission is cleared only by positive evidence that the city was left: a
    /// finalized in-game observation naming a different active city/region, a return-to-menu after
    /// the admitted city became active, a region change away from the admitted region, mod reload,
    /// or another load dispatch. Observing the admitted region/city itself is the consent load
    /// completing — it is never treated as a "region change" just because the last region tracked
    /// came from the menu, and an empty/partial observation (UI region context absent in a city,
    /// native readiness sample not yet taken) neither confirms nor contradicts the admission.
    pub(crate) fn observe_context(&mut self, context: &ConsentContext, now: u64) {
        if self.stopped {
            return;
        }
        self.expire(now);
        let previous_phase = self.last_phase.clone();
        let next_phase = context.phase.clone().or_else(|| self.last_phase.clone());
        let in_game = next_phase.as_deref().is_some_and(is_ingame_phase);
        if let Some(admitted) = self.admitted_city.clone() {
            let mismatch = context
                .city_uid
                .is_some_and(|city| city != admitted.city_uid)
                || context
                    .region_id
                    .is_some_and(|region| region != admitted.region_id);
            // Only an in-game observation identifies the *active* city; a menu region preview or
            // the loading screen does not. An empty identity is unobserved, not a mismatch.
            if in_game {
                if mismatch {
                    self.admitted_city = None;
                    self.admitted_observed_active = false;
                } else {
                    self.admitted_observed_active = true;
                }
            }
        }
        if let (Some(region), Some(previous)) = (context.region_id, self.last_region_id)
            && region != previous
        {
            let admitted_region = self
                .admitted_city
                .as_ref()
                .map(|admitted| admitted.region_id);
            let admitted_region_matches = admitted_region == Some(region);
            // A consent load admitted from the menu is in flight before any city observation; the
            // menu's region preview (or a revisited region view) is not the active city leaving,
            // so it must not cancel the admission before the load lands.
            let admission_in_flight =
                admitted_region.is_some() && !self.admitted_observed_active && !in_game;
            self.last_phase = next_phase.clone();
            self.last_region_id = Some(region);
            if let Some(city) = context.city_uid {
                self.last_city_uid = Some(city);
            }
            if !admitted_region_matches && !admission_in_flight {
                self.revoke_all("region-changed", now);
                return;
            }
            if admitted_region_matches {
                // The observed region is the admitted city's own region: keep its admission and
                // any region-session grant for this region, and only drop grants for other regions.
                self.region_grants
                    .retain(|(grant_region, _)| *grant_region == region);
            }
        }
        if let (Some(city), Some(previous)) = (context.city_uid, self.last_city_uid)
            && city != previous
        {
            self.revoke_records("city-changed", now);
        }
        if let Some(region) = context.region_id {
            self.last_region_id = Some(region);
        }
        if let Some(city) = context.city_uid {
            self.last_city_uid = Some(city);
        }
        let previous = previous_phase.as_deref();
        let next = next_phase.as_deref();
        if let Some(next) = next {
            self.last_phase = Some(next.to_owned());
        }
        self.apply_phase_rules(previous, next, now);
    }

    /// Revoke every pending/allowed record and every region-session grant.
    pub(crate) fn revoke_all(&mut self, reason: &str, now: u64) {
        self.revoke_all_internal(reason, now);
        self.admitted_city = None;
        self.admitted_observed_active = false;
    }

    /// Authorize an exit/save operation for the active city when the host admitted that city under
    /// a consent grant.
    ///
    /// Feeds the current phase/region/city observation through [`Self::observe_context`] so a
    /// city/region change or return-to-menu has already cleared stale admissions. The admitted
    /// target is returned when the observation does not positively contradict it:
    ///
    /// - all three observed ids (or region + city UID, the UI fallback) match the admission → the
    ///   target is returned and the decision is logged `reason=consented-active-city`;
    /// - the observation is empty/partial (unread, not different) → the target is still returned
    ///   with `reason=consented-active-city-unobserved`; the router's live
    ///   `requireConsentedTarget` check on the game thread remains the authority and rejects the
    ///   packet unless the active `(RegionID, activeBoxId, ActiveCityUID)` really is the admitted
    ///   city (fail-closed on any mismatch or non-finalized city);
    /// - any observed component differs from the admission → the admission is cleared and the
    ///   decision is logged `reason=active-city-mismatch` with the observed triple; `None` falls
    ///   through to the router's configured-Sandbox check.
    ///
    /// Returns `None` for an unconsented/unloaded city (`reason=no-consented-city`), which keeps
    /// the configured-Sandbox rejection.
    pub(crate) fn admit_exit(
        &mut self,
        phase: &str,
        active: ActiveCityIdentity,
        now: u64,
    ) -> Option<SandboxTarget> {
        // Remember whether the observation positively contradicts the admission before
        // `observe_context` clears it, so the deny line reports `active-city-mismatch` rather than
        // `no-consented-city`.
        let contradicted = self.admitted_city.as_ref().is_some_and(|admitted| {
            active
                .region_id
                .is_some_and(|region| region != admitted.region_id)
                || active.city_id.is_some_and(|city| city != admitted.city_id)
                || active.city_uid.is_some_and(|uid| uid != admitted.city_uid)
        });
        self.observe_context(
            &ConsentContext {
                phase: Some(phase.to_owned()),
                region_id: active.region_id,
                city_uid: active.city_uid,
            },
            now,
        );
        if contradicted {
            self.admitted_city = None;
            self.admitted_observed_active = false;
            let record = exit_denial_record(active, now);
            self.log_decision(&record, "deny", "active-city-mismatch", "none");
            return None;
        }
        let Some(admitted) = self.admitted_city.clone() else {
            let record = exit_denial_record(active, now);
            self.log_decision(&record, "deny", "no-consented-city", "none");
            return None;
        };
        // Region + city UID is the minimum complete identity for the host fallback; an observed
        // city/box id must also match (checked above). The router revalidates all three live.
        let observed_complete = active.region_id.is_some() && active.city_uid.is_some();
        if observed_complete {
            self.admitted_observed_active = true;
        }
        let reason = if observed_complete {
            "consented-active-city"
        } else {
            "consented-active-city-unobserved"
        };
        self.log_exit_decision(&admitted, "allow", reason);
        Some(SandboxTarget::new(
            NonZeroU32::new(admitted.region_id)?,
            NonZeroU32::new(admitted.city_id)?,
            NonZeroU32::new(admitted.city_uid)?,
        ))
    }

    fn log_exit_decision(&mut self, admitted: &AdmittedCity, decision: &str, reason: &str) {
        let record = Record {
            consent_id: admitted.consent_id.clone(),
            state: ConsentState::Consumed,
            action: ConsentAction::Exit,
            region_id: admitted.region_id,
            city_id: admitted.city_id,
            city_uid: admitted.city_uid,
            region_name: String::new(),
            city_name: String::new(),
            requester: String::new(),
            reason: None,
            scope: admitted.scope,
            deadline_unix: None,
            decided_at: None,
            decision_reason: None,
            consumed_at: None,
            revoked_reason: None,
        };
        self.log_decision(&record, decision, reason, admitted.scope.as_str());
    }

    /// Expire a pending prompt whose deadline passed (deny-by-default), logging the timeout.
    pub(crate) fn expire(&mut self, now: u64) {
        let Some(pending_id) = self.pending_id.clone() else {
            return;
        };
        let Some(index) = self.index_of(&pending_id) else {
            self.pending_id = None;
            return;
        };
        let deadline = self.records[index].deadline_unix;
        if self.records[index].state == ConsentState::Pending
            && deadline.is_some_and(|deadline| now >= deadline)
        {
            let record = &mut self.records[index];
            record.state = ConsentState::Timeout;
            record.decided_at = Some(now);
            record.decision_reason = Some("timeout".to_owned());
            let record = record.clone();
            self.pending_id = None;
            self.log_decision(&record, "deny", "timeout", "none");
        }
    }

    /// Return the pending prompt in a form the Base modal bridge can open/poll.
    ///
    /// `None` when there is no pending record (or it just expired). The spec's timeout is the
    /// remaining core deadline clamped to the accepted `10..=600` range so Base's own prompt
    /// deadline never outlives the authoritative core deadline by more than a tick.
    pub(crate) fn pending_bridge(&mut self, now: u64) -> Option<BridgePending> {
        self.expire(now);
        let pending_id = self.pending_id.clone()?;
        let record = self.find(&pending_id)?;
        if record.state != ConsentState::Pending {
            return None;
        }
        let remaining = record
            .deadline_unix
            .map_or(DEFAULT_BRIDGE_SECONDS, |deadline| {
                deadline.saturating_sub(now)
            })
            .clamp(
                u64::from(MIN_PROMPT_TIMEOUT_SECONDS),
                u64::from(MAX_PROMPT_TIMEOUT_SECONDS),
            ) as u16;
        let spec = ConsentSpec {
            action: record.action,
            region_id: record.region_id,
            city_id: record.city_id,
            city_uid: record.city_uid,
            region_name: record.region_name.clone(),
            city_name: record.city_name.clone(),
            requester: record.requester.clone(),
            reason: record.reason.clone(),
            timeout_seconds: remaining,
        };
        Some(BridgePending {
            consent_id: pending_id.clone(),
            spec,
            base_consent_id: self.bridge_base_ids.get(&pending_id).cloned(),
        })
    }

    /// Remember the Base-side consent id opened for `consent_id`.
    pub(crate) fn attach_bridge_id(&mut self, consent_id: &str, base_consent_id: &str) {
        if self.index_of(consent_id).is_some() {
            self.bridge_base_ids
                .insert(consent_id.to_owned(), base_consent_id.to_owned());
        }
    }

    /// Apply a state reported by Base to the pending prompt.
    ///
    /// Allowed decisions go through [`Self::resolve`] so the city vs region-session scope and the
    /// decision log stay identical to a native decision; denied/timeout/revoked/consumed fail the
    /// prompt closed. Unknown state leaves it pending for the authoritative core deadline. A
    /// terminal state drops the Base mapping (the modal is already closed).
    pub(crate) fn apply_bridge_state(&mut self, consent_id: &str, state: BridgeState, now: u64) {
        if self.pending_id.as_deref() != Some(consent_id) {
            return;
        }
        match state {
            BridgeState::Pending | BridgeState::Unknown => {}
            BridgeState::Allowed => {
                let _ = self.resolve(consent_id, ConsentDecision::Allow, now);
                self.bridge_base_ids.remove(consent_id);
            }
            BridgeState::AllowedRegion => {
                let _ = self.resolve(consent_id, ConsentDecision::AllowRegion, now);
                self.bridge_base_ids.remove(consent_id);
            }
            BridgeState::Denied | BridgeState::Revoked | BridgeState::Consumed => {
                let _ = self.resolve(consent_id, ConsentDecision::Deny, now);
                self.bridge_base_ids.remove(consent_id);
            }
            BridgeState::Timeout => {
                if let Some(index) = self.index_of(consent_id) {
                    let record = &mut self.records[index];
                    record.state = ConsentState::Timeout;
                    record.decided_at = Some(now);
                    record.decision_reason = Some("timeout".to_owned());
                    let record = record.clone();
                    self.pending_id = None;
                    self.log_decision(&record, "deny", "timeout", "none");
                }
                self.bridge_base_ids.remove(consent_id);
            }
        }
    }

    /// Return Base ids whose core prompt is no longer pending (resolved locally, revoked, or
    /// expired) so the pump can close the Base modal; the mapping is dropped.
    pub(crate) fn orphaned_bridge_ids(&mut self) -> Vec<String> {
        let mut orphaned = Vec::new();
        let pending = self.pending_id.clone();
        let still_pending = !self.stopped
            && pending.as_deref().is_some_and(|core_id| {
                self.find(core_id)
                    .is_some_and(|record| record.state == ConsentState::Pending)
            });
        let mut kept = BTreeMap::new();
        for (core_id, base_id) in std::mem::take(&mut self.bridge_base_ids) {
            if still_pending && pending.as_deref() == Some(core_id.as_str()) {
                kept.insert(core_id, base_id);
            } else {
                orphaned.push(base_id);
            }
        }
        self.bridge_base_ids = kept;
        orphaned
    }

    fn revoke_all_internal(&mut self, reason: &str, now: u64) {
        self.pending_id = None;
        if matches!(reason, "return-to-menu" | "mod-reload") {
            self.admitted_city = None;
            self.admitted_observed_active = false;
        }
        let mut revoked = Vec::new();
        for record in &mut self.records {
            if matches!(record.state, ConsentState::Pending | ConsentState::Allowed) {
                record.state = ConsentState::Revoked;
                record.decided_at = Some(now);
                record.revoked_reason = Some(reason.to_owned());
                revoked.push(record.clone());
            }
        }
        for record in revoked {
            self.log_decision(&record, "deny", reason, record.scope.as_str());
        }
        let grants = std::mem::take(&mut self.region_grants);
        for (region_id, action) in grants {
            let record = Record {
                consent_id: "none".to_owned(),
                state: ConsentState::Revoked,
                action,
                region_id,
                city_id: 0,
                city_uid: 0,
                region_name: String::new(),
                city_name: String::new(),
                requester: String::new(),
                reason: None,
                scope: ConsentScope::RegionSession,
                deadline_unix: None,
                decided_at: Some(now),
                decision_reason: None,
                consumed_at: None,
                revoked_reason: Some(reason.to_owned()),
            };
            self.log_decision(&record, "deny", reason, "region-session");
        }
    }

    fn revoke_records(&mut self, reason: &str, now: u64) {
        self.pending_id = None;
        let mut revoked = Vec::new();
        for record in &mut self.records {
            if matches!(record.state, ConsentState::Pending | ConsentState::Allowed) {
                record.state = ConsentState::Revoked;
                record.decided_at = Some(now);
                record.revoked_reason = Some(reason.to_owned());
                revoked.push(record.clone());
            }
        }
        for record in revoked {
            self.log_decision(&record, "deny", reason, record.scope.as_str());
        }
    }

    fn apply_phase_rules(&mut self, previous: Option<&str>, next: Option<&str>, now: u64) {
        let Some(next) = next else {
            return;
        };
        let in_ingame = previous.is_some_and(is_ingame_phase);
        // A city may return to the menu through a `loading` phase (the loader switches scenes
        // before the menu view is reported); if the admitted city had become active, arriving at
        // the menu means the city was left even when the previous sample was `loading`.
        let returning_to_menu =
            (in_ingame || self.admitted_observed_active) && is_return_phase(next);
        if let Some(pending_id) = self.pending_id.clone() {
            if let Some(index) = self.index_of(&pending_id) {
                let action = self.records[index].action;
                if !phase_allows(action, next) {
                    let reason = if returning_to_menu {
                        "return-to-menu"
                    } else {
                        "phase-changed"
                    };
                    let record = &mut self.records[index];
                    record.state = ConsentState::Revoked;
                    record.decided_at = Some(now);
                    record.revoked_reason = Some(reason.to_owned());
                    let record = record.clone();
                    self.pending_id = None;
                    self.log_decision(&record, "deny", reason, "none");
                }
            } else {
                self.pending_id = None;
            }
        }
        if returning_to_menu {
            self.revoke_all_internal("return-to-menu", now);
        } else if next == "loading" {
            self.revoke_records("phase-changed", now);
        } else if !phase_allows(ConsentAction::Load, next)
            && !phase_allows(ConsentAction::Save, next)
        {
            let reason = format!("phase:{next}");
            self.revoke_all_internal(&reason, now);
        }
    }

    fn receipt(&self, record: &Record, now: u64) -> PendingConsent {
        let remaining_ms = if record.state == ConsentState::Pending {
            record.deadline_unix.map_or(0, |deadline| {
                deadline.saturating_sub(now).saturating_mul(1000)
            })
        } else {
            0
        };
        PendingConsent {
            consent_id: record.consent_id.clone(),
            state: record.state,
            action: record.action,
            region_id: record.region_id,
            city_id: record.city_id,
            city_uid: record.city_uid,
            region_name: record.region_name.clone(),
            city_name: record.city_name.clone(),
            requester: record.requester.clone(),
            reason: record.reason.clone(),
            scope: record.scope,
            deadline_unix: record.deadline_unix,
            remaining_ms,
            decision_reason: record.decision_reason.clone(),
            revoked_reason: record.revoked_reason.clone(),
        }
    }

    fn allocate_id(&mut self) -> String {
        self.next_id = self.next_id.saturating_add(1);
        format!("c{}", self.next_id)
    }

    fn push_record(&mut self, record: Record) {
        self.records.push_back(record);
        while self.records.len() > MAX_RECORDS {
            let Some(index) = self.records.iter().position(|record| {
                !matches!(record.state, ConsentState::Pending | ConsentState::Allowed)
            }) else {
                self.records.pop_front();
                break;
            };
            self.records.remove(index);
        }
    }

    fn index_of(&self, consent_id: &str) -> Option<usize> {
        self.records
            .iter()
            .position(|record| record.consent_id == consent_id)
    }

    fn find(&self, consent_id: &str) -> Option<&Record> {
        self.records
            .iter()
            .find(|record| record.consent_id == consent_id)
    }

    fn log_decision(&mut self, record: &Record, decision: &str, reason: &str, scope: &str) {
        let line = decision_line(record, decision, reason, scope);
        self.decision_lines.push_back(line);
        while self.decision_lines.len() > MAX_DECISION_LINES {
            self.decision_lines.pop_front();
        }
    }

    fn log_denied_spec(&mut self, spec: &ConsentSpec, reason: &str) {
        let record = Record {
            consent_id: "none".to_owned(),
            state: ConsentState::Denied,
            action: spec.action,
            region_id: spec.region_id,
            city_id: spec.city_id,
            city_uid: spec.city_uid,
            region_name: spec.region_name.clone(),
            city_name: spec.city_name.clone(),
            requester: spec.requester.clone(),
            reason: spec.reason.clone(),
            scope: ConsentScope::None,
            deadline_unix: None,
            decided_at: Some(0),
            decision_reason: None,
            consumed_at: None,
            revoked_reason: None,
        };
        self.log_decision(&record, "deny", reason, "none");
    }
}

/// Core outside-scope `load-city` admission gate.
///
/// - In-scope exact targets and the sandbox-class scope dispatch exactly as before.
/// - An out-of-scope target with prompts disabled (`allowPromptOutsideScope: false`, unarmed
///   automation or no scope) keeps the immediate denial (the historical wording).
/// - With prompts enabled, a prompt is opened (`Pending` receipt, no dispatch), or the caller
///   resumes with `existing_consent_id`: pending → poll receipt; allowed → the host consumes the
///   grant once and returns [`LoadAdmission::Dispatch`]; denied/timeout/revoked/consumed → denial.
/// - A region-session grant auto-issues a fresh allowed record and dispatches without a modal.
#[allow(clippy::too_many_arguments)]
pub(crate) fn admit_load(
    store: &mut ConsentStore,
    requested: SandboxTarget,
    names: &ConsentCityNames,
    configured_scope: Option<Scope>,
    policy: PromptPolicy,
    requester: &str,
    phase: &str,
    existing_consent_id: Option<&str>,
    now: u64,
) -> LoadAdmission {
    let expectation = ConsentExpectation {
        action: ConsentAction::Load,
        region_id: requested.region_id(),
        city_id: requested.city_id(),
        city_uid: requested.city_uid(),
    };
    // Feed the phase first so phase rules/return-to-menu revocation are current.
    store.observe_context(
        &ConsentContext {
            phase: Some(phase.to_owned()),
            region_id: None,
            city_uid: None,
        },
        now,
    );
    // A new load request supersedes any earlier consent admission (a load is only requested from
    // the main menu; the admitted city, if any, is no longer the one being entered). The new
    // admission is recorded below only when this request dispatches under consent.
    store.admitted_city = None;
    store.admitted_observed_active = false;
    match configured_scope {
        Some(Scope::SandboxClass) => {
            store.admitted_city = None;
            store.admitted_observed_active = false;
            return LoadAdmission::Dispatch;
        }
        Some(Scope::Exact(approved)) if approved == requested => {
            store.admitted_city = None;
            store.admitted_observed_active = false;
            return LoadAdmission::Dispatch;
        }
        None => return LoadAdmission::Denied(NO_SCOPE_DENIED),
        Some(Scope::Exact(_)) => {}
    }
    if let Some(consent_id) = existing_consent_id {
        let receipt = match store.status(consent_id, now) {
            Ok(receipt) => receipt,
            Err(_) => return LoadAdmission::Denied(CONSENT_UNKNOWN),
        };
        if receipt.action != ConsentAction::Load
            || receipt.region_id != expectation.region_id
            || receipt.city_id != expectation.city_id
            || receipt.city_uid != expectation.city_uid
        {
            return LoadAdmission::Denied(CONSENT_MISMATCH);
        }
        return match receipt.state {
            ConsentState::Pending => LoadAdmission::Pending(receipt),
            ConsentState::Allowed => match store.consume(consent_id, &expectation, now) {
                Ok(grant) => {
                    store.admitted_city = Some(AdmittedCity {
                        consent_id: grant.consent_id,
                        region_id: requested.region_id(),
                        city_id: requested.city_id(),
                        city_uid: requested.city_uid(),
                        scope: grant.scope,
                    });
                    store.admitted_observed_active = false;
                    LoadAdmission::Dispatch
                }
                Err(ConsentError::GrantMismatch) => LoadAdmission::Denied(CONSENT_MISMATCH),
                Err(_) => LoadAdmission::Denied(CONSENT_UNKNOWN),
            },
            ConsentState::Denied => LoadAdmission::Denied(CONSENT_DENIED),
            ConsentState::Timeout => LoadAdmission::Denied(CONSENT_TIMEOUT),
            ConsentState::Revoked => LoadAdmission::Denied(CONSENT_REVOKED),
            ConsentState::Consumed => LoadAdmission::Denied(CONSENT_CONSUMED),
        };
    }
    if !policy.allows_prompt() {
        return LoadAdmission::Denied(OUTSIDE_SCOPE_DENIED);
    }
    // Poll an already-pending prompt for this exact target/action.
    if let Some(pending_id) = store.pending_id.clone() {
        if let Ok(receipt) = store.status(&pending_id, now)
            && receipt.action == ConsentAction::Load
            && receipt.region_id == expectation.region_id
            && receipt.city_id == expectation.city_id
            && receipt.city_uid == expectation.city_uid
        {
            return LoadAdmission::Pending(receipt);
        }
        return LoadAdmission::Denied(CONSENT_BUSY);
    }
    let spec = ConsentSpec {
        action: ConsentAction::Load,
        region_id: expectation.region_id,
        city_id: expectation.city_id,
        city_uid: expectation.city_uid,
        region_name: names.region_name.clone(),
        city_name: names.city_name.clone(),
        requester: requester.to_owned(),
        reason: Some("outside configured scope".to_owned()),
        timeout_seconds: policy.prompt_timeout_seconds,
    };
    match store.request(&spec, now) {
        Ok(receipt) if receipt.state == ConsentState::Allowed => {
            // Region-session auto-allow: consume now and dispatch.
            match store.consume(&receipt.consent_id, &expectation, now) {
                Ok(grant) => {
                    store.admitted_city = Some(AdmittedCity {
                        consent_id: grant.consent_id,
                        region_id: requested.region_id(),
                        city_id: requested.city_id(),
                        city_uid: requested.city_uid(),
                        scope: grant.scope,
                    });
                    store.admitted_observed_active = false;
                    LoadAdmission::Dispatch
                }
                Err(ConsentError::GrantMismatch) => LoadAdmission::Denied(CONSENT_MISMATCH),
                Err(_) => LoadAdmission::Denied(CONSENT_UNKNOWN),
            }
        }
        Ok(receipt) => LoadAdmission::Pending(receipt),
        Err(ConsentError::Busy) => LoadAdmission::Denied(CONSENT_BUSY),
        Err(ConsentError::PhaseNotAllowed) => LoadAdmission::Denied(PHASE_DENIED),
        Err(_) => LoadAdmission::Denied(CONSENT_SPEC_DENIED),
    }
}

/// Stop and drop every session store whose owner fails `is_active`, leaving active sessions
/// untouched.
///
/// Each stopped store is finalized with [`ConsentStore::stop`] (revoking pending/allowed records
/// and refusing further requests) before `on_stopped` drains its bounded decision lines. The native
/// module teardown path and the UI-sync observation prune call this so a mod unload or owner
/// generation end revokes consent instead of silently dropping the store.
pub(crate) fn stop_inactive_sessions<K: Ord + Copy>(
    sessions: &mut BTreeMap<(K, u64), ConsentStore>,
    now: u64,
    is_active: impl Fn(K) -> bool,
    mut on_stopped: impl FnMut(&mut ConsentStore),
) {
    sessions.retain(|(owner, _), store| {
        if is_active(*owner) {
            return true;
        }
        store.stop(now);
        on_stopped(store);
        false
    });
}

/// Advance one store's pending prompt through the Base modal port.
///
/// Opens a Base prompt once (`open`), polls its state each tick (`poll`), feeds the decision into
/// the authoritative [`ConsentStore`] (`apply_bridge_state`), and closes a Base prompt whose core
/// record was resolved/revoked/expired locally (`orphaned_bridge_ids` → `revoke`). A failed
/// `open`/`poll` leaves the core prompt pending; the core deadline remains the authoritative
/// denial and the next tick retries opening if no Base id was attached.
pub(crate) fn pump_store_bridge<P: BaseConsentPrompt>(
    store: &mut ConsentStore,
    port: &P,
    now: u64,
) {
    if store.stopped {
        return;
    }
    if let Some(pending) = store.pending_bridge(now) {
        match pending.base_consent_id.clone() {
            Some(base_id) => {
                if let Ok(state) = port.poll(&base_id) {
                    store.apply_bridge_state(&pending.consent_id, state, now);
                }
            }
            None => {
                if let Ok(base_id) = port.open(&pending.spec)
                    && !base_id.is_empty()
                {
                    store.attach_bridge_id(&pending.consent_id, &base_id);
                }
            }
        }
    }
    if !store.orphaned_bridge_ids().is_empty() {
        let _ = port.revoke("prompt-closed");
    }
}

/// Validate an [`ConsentSpec`] fail-closed before any record is created.
fn validate_spec(spec: &ConsentSpec) -> Result<(), ConsentError> {
    if spec.region_id == 0 || spec.city_id == 0 || spec.city_uid == 0 {
        return Err(ConsentError::InvalidSpec);
    }
    if !valid_name(&spec.region_name) || !valid_name(&spec.city_name) {
        return Err(ConsentError::InvalidSpec);
    }
    if !REQUESTER_LABELS.contains(&spec.requester.as_str()) {
        return Err(ConsentError::InvalidSpec);
    }
    if let Some(reason) = &spec.reason
        && (reason.len() > REASON_LIMIT || reason.chars().any(char::is_control))
    {
        return Err(ConsentError::InvalidSpec);
    }
    if !(MIN_PROMPT_TIMEOUT_SECONDS..=MAX_PROMPT_TIMEOUT_SECONDS).contains(&spec.timeout_seconds) {
        return Err(ConsentError::InvalidSpec);
    }
    Ok(())
}

/// Display names are plain text (no control characters or HTML delimiters) and bounded.
fn valid_name(name: &str) -> bool {
    let trimmed = name.trim();
    !trimmed.is_empty()
        && trimmed.len() <= NAME_LIMIT
        && !name.chars().any(char::is_control)
        && !name.contains('<')
        && !name.contains('>')
}

/// UI phases in which a prompt may be shown (`load` on the main menu, `save`/`exit` in a city).
fn phase_allows(action: ConsentAction, phase: &str) -> bool {
    if action.is_load() {
        matches!(phase, "main.menu" | "main_menu")
    } else {
        matches!(phase, "ingame.hud" | "ingame.options" | "city")
    }
}

fn is_ingame_phase(phase: &str) -> bool {
    matches!(phase, "ingame.hud" | "ingame.options" | "city")
}

fn is_return_phase(phase: &str) -> bool {
    matches!(phase, "main.menu" | "main_menu")
}

/// Deny-line record for a save/exit decision that does not authorize a consent admission.
///
/// Carries every observed component (region, box/city id, city UID) so the decision line reports
/// the complete live triple, with `-` only for genuinely unread components.
fn exit_denial_record(active: ActiveCityIdentity, now: u64) -> Record {
    Record {
        consent_id: "none".to_owned(),
        state: ConsentState::Denied,
        action: ConsentAction::Exit,
        region_id: active.region_id.unwrap_or(0),
        city_id: active.city_id.unwrap_or(0),
        city_uid: active.city_uid.unwrap_or(0),
        region_name: String::new(),
        city_name: String::new(),
        requester: String::new(),
        reason: None,
        scope: ConsentScope::None,
        deadline_unix: None,
        decided_at: Some(now),
        decision_reason: None,
        consumed_at: None,
        revoked_reason: None,
    }
}

/// Build the human/machine decision line for one record.
///
/// Format: `mcp-consent id=<id> action=<load|save|exit> city=<region>/<city>/<uid>
/// decision=<allow|deny> reason=<token> scope=<city|region-session|none>`.
fn decision_line(record: &Record, decision: &str, reason: &str, scope: &str) -> String {
    fn token(value: &str) -> String {
        let clean: String = value
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.' | ':') {
                    ch
                } else {
                    '_'
                }
            })
            .take(80)
            .collect();
        if clean.is_empty() {
            "none".to_owned()
        } else {
            clean
        }
    }
    let city = format!(
        "{}/{}/{}",
        if record.region_id > 0 {
            record.region_id.to_string()
        } else {
            "-".to_owned()
        },
        if record.city_id > 0 {
            record.city_id.to_string()
        } else {
            "-".to_owned()
        },
        if record.city_uid > 0 {
            record.city_uid.to_string()
        } else {
            "-".to_owned()
        },
    );
    format!(
        "mcp-consent id={} action={} city={} decision={} reason={} scope={}",
        token(&record.consent_id),
        token(record.action.as_str()),
        city,
        token(decision),
        token(reason),
        token(scope),
    )
}

#[cfg(test)]
mod tests;
