#![forbid(unsafe_code)]

//! Stateful capture: bounded per-class ledgers, pending load-cause slots and ring/alert publication.

use super::*;

/// Upper bound of the load-result deduplication set.
pub(crate) const MAX_LOAD_RESULT_RECORDS: usize = 16;

/// One `region-load stage=load-result` line per `(load epoch, region, result)`.
///
/// `SendRegionLoadResult` is called from `EndRegionLoad` (which forwards the same result code), and
/// both sites are installed as release seams, so the outer boundary would otherwise emit a second
/// identical line. The ledger keeps the result line to one per load and result, and is bounded so a
/// mod churning loads cannot grow it without limit.
#[derive(Debug)]
pub(crate) struct LoadResultLedger {
    pub(crate) entries: Mutex<BTreeSet<(u64, Option<u32>, u32)>>,
}

impl LoadResultLedger {
    /// An empty ledger.
    pub(crate) const fn new() -> Self {
        Self {
            entries: Mutex::new(BTreeSet::new()),
        }
    }

    /// Reserve the result line for `(epoch, region, result)`; `false` when already emitted.
    pub(crate) fn take(&self, epoch: u64, region_id: Option<u32>, result: u32) -> bool {
        let key = (epoch, region_id, result);
        let mut entries = self.entries.lock();
        if entries.contains(&key) {
            return false;
        }
        if entries.len() >= MAX_LOAD_RESULT_RECORDS
            && let Some(oldest) = entries.iter().next().copied()
        {
            entries.remove(&oldest);
        }
        entries.insert(key)
    }
}

/// Process-lifetime load-result deduplication ledger.
pub(crate) static LOAD_RESULT_LEDGER: LoadResultLedger = LoadResultLedger::new();

/// Emit the shipped release-path `region-load stage=load-result` record.
///
/// Called by both release load-result observers (`SendRegionLoadResult` and `EndRegionLoad`); the
/// ledger admits one line per `(load epoch, region, result)`. `0` logs at `Info`; `3` and every
/// other result log at `Warning` and map through [`load_result_line_with_cause`] to
/// `100142`/`10014`+`102`. A failed result consumes the load epoch's [`PendingLoadCause`] (if
/// any) into `reason=`/`env=`/`detail=` and the MCP ring entry, and the pending causes are cleared
/// once a result was recorded so the next load starts clean.
#[cfg_attr(not(all(windows, target_arch = "x86", not(test))), allow(dead_code))]
pub(crate) fn emit_load_result_line(
    result: u32,
    region_id: Option<u32>,
    city_uid: Option<u32>,
) -> bool {
    let epoch = crate::region_engine::gate_log::current_load_epoch();
    if !LOAD_RESULT_LEDGER.take(epoch, region_id, result) {
        return false;
    }
    let kind = LoadResultKind::from_result(result);
    let failure = matches!(kind, LoadResultKind::Failure(_));
    let cause = failure.then(pending_load_cause).flatten();
    let line = load_result_line_with_cause(result, region_id, city_uid, cause.as_ref());
    let level = match kind {
        LoadResultKind::Success => simoder_core::LogLevel::Info,
        LoadResultKind::AddFailed | LoadResultKind::Failure(_) => simoder_core::LogLevel::Warning,
    };
    let (reason, environment, detail) = match &cause {
        Some(cause) => (
            cause.reason.as_str(),
            cause.environment.map(|env| format!("0x{env:08X}")),
            Some(cause.detail.to_string()),
        ),
        None if failure => (UNATTRIBUTED_FAILURE_REASON, None, None),
        None => (kind.as_str(), None, None),
    };
    record_load_diagnostic(LoadDiagnosticEntry {
        kind: "load-result",
        reason,
        stage: "load-result",
        region_id,
        city_uid,
        environment,
        code: kind
            .telemetry_code()
            .map_or_else(|| format!("result={result}"), |code| code.to_string()),
        resource: None,
        detail,
        line: line.clone(),
        sequence: 0,
    });
    emit(level, &line);
    publish_load_failure_alert(result, region_id, city_uid, cause.as_ref());
    clear_pending_load_causes();
    true
}

/// Upper bound of the saved/declared environment-mismatch deduplication set.
pub(crate) const MAX_ENVIRONMENT_MISMATCH_RECORDS: usize = 16;

/// One `region-load stage=environment-decision` record per `(saved, declared, region, city)`.
///
/// The UI observation tick and the load dispatch can both observe the same disagreement; the
/// bounded ledger keeps the diagnostics record to one per identity for the process lifetime.
#[derive(Debug)]
pub(crate) struct EnvironmentMismatchLedger {
    pub(crate) entries: Mutex<BTreeSet<(u32, u32, u32, u32)>>,
}

impl EnvironmentMismatchLedger {
    /// An empty ledger.
    pub(crate) const fn new() -> Self {
        Self {
            entries: Mutex::new(BTreeSet::new()),
        }
    }

    /// Reserve the record for this mismatch identity; `false` when it was already emitted.
    pub(crate) fn take(
        &self,
        saved: u32,
        declared: u32,
        region_id: Option<u32>,
        city_uid: Option<u32>,
    ) -> bool {
        let key = (
            saved,
            declared,
            region_id.unwrap_or(0),
            city_uid.unwrap_or(0),
        );
        let mut entries = self.entries.lock();
        if entries.contains(&key) {
            return false;
        }
        if entries.len() >= MAX_ENVIRONMENT_MISMATCH_RECORDS
            && let Some(oldest) = entries.iter().next().copied()
        {
            entries.remove(&oldest);
        }
        entries.insert(key)
    }
}

/// Process-lifetime saved/declared mismatch deduplication ledger.
pub(crate) static MISMATCH_LEDGER: EnvironmentMismatchLedger = EnvironmentMismatchLedger::new();

/// Emit the bounded `region-load stage=environment-decision` WARN for a saved/declared mismatch and
/// record it in the diagnostics ring.
///
/// Returns `true` when this identity emitted the record; the bounded [`EnvironmentMismatchLedger`]
/// keeps it to one line per `(saved, declared, region, city)` for the process lifetime. A
/// vanilla/retail save has no declared template environment, so this record never fires for the
/// quiet retail fallback.
pub(crate) fn emit_environment_mismatch(
    saved: u32,
    declared: u32,
    region_id: Option<u32>,
    city_uid: Option<u32>,
) -> bool {
    if !MISMATCH_LEDGER.take(saved, declared, region_id, city_uid) {
        return false;
    }
    let reason = LoadFailureReason::SavedDeclaredMismatch;
    let line = environment_mismatch_line(saved, declared, region_id, city_uid);
    record_load_diagnostic(LoadDiagnosticEntry {
        kind: "environment-decision",
        reason: reason.as_str(),
        stage: reason.stage(),
        region_id,
        city_uid,
        environment: None,
        code: reason.telemetry_code().to_string(),
        resource: None,
        detail: Some(reason.hint().to_string()),
        line: line.clone(),
        sequence: 0,
    });
    emit(simoder_core::LogLevel::Warning, &line);
    true
}

/// Upper bound of the DX-failure deduplication set.
pub(crate) const MAX_DX_FAILURE_RECORDS: usize = 16;

/// One `region-load stage=dx` line per `(load epoch, stage, hresult, resource arguments)`.
///
/// Present fires every frame, so a device-lost failure would otherwise emit one Warning per
/// present. The ledger admits one line per key and is bounded so a broken device cannot grow it
/// without limit.
#[derive(Debug)]
pub(crate) struct DxFailureLedger {
    pub(crate) entries: Mutex<BTreeSet<DxFailureKey>>,
}

/// `(load epoch, stage, hresult, resource arguments)` deduplication key.
pub(crate) type DxFailureKey = (u64, u8, u32, u32, u32, u32, u32);

impl DxFailureLedger {
    /// An empty ledger.
    pub(crate) const fn new() -> Self {
        Self {
            entries: Mutex::new(BTreeSet::new()),
        }
    }

    /// Reserve the DX-failure line for this key; `false` when it was already emitted.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn take(
        &self,
        epoch: u64,
        stage: DxStage,
        hresult: u32,
        width: u32,
        height: u32,
        format: u32,
        pool: u32,
    ) -> bool {
        let key = (epoch, stage.code(), hresult, width, height, format, pool);
        let mut entries = self.entries.lock();
        if entries.contains(&key) {
            return false;
        }
        if entries.len() >= MAX_DX_FAILURE_RECORDS
            && let Some(oldest) = entries.iter().next().copied()
        {
            entries.remove(&oldest);
        }
        entries.insert(key)
    }
}

/// Process-lifetime DX-failure deduplication ledger.
pub(crate) static DX_FAILURE_LEDGER: DxFailureLedger = DxFailureLedger::new();

/// Emit the bounded `region-load stage=dx` Warning for one failed D3D9 COM call.
///
/// Called by the device-lane observer for `Present`, `Reset`, `CreateTexture`,
/// `CreateRenderTarget`, `CreateVertexShader` and `CreatePixelShader`. Only `hresult < 0` emits;
/// the ledger keeps it to one line per `(load epoch, stage, hresult, resource)` at `Warning`.
/// Accepted (non-failed) calls and loads stay silent.
#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_dx_failure(
    hresult: i32,
    stage: DxStage,
    width: u32,
    height: u32,
    format: u32,
    pool: u32,
) -> bool {
    if hresult >= 0 {
        return false;
    }
    let hresult = hresult as u32;
    let epoch = crate::region_engine::gate_log::current_load_epoch();
    if !DX_FAILURE_LEDGER.take(epoch, stage, hresult, width, height, format, pool) {
        return false;
    }
    let line = dx_failure_line(hresult, stage, width, height, format, pool);
    record_load_diagnostic(LoadDiagnosticEntry {
        kind: "dx-failure",
        reason: LoadFailureReason::DxResourceFailure.as_str(),
        stage: stage.as_str(),
        region_id: None,
        city_uid: None,
        environment: None,
        code: format!("0x{hresult:08X}"),
        resource: Some(dx_resource_label(stage, width, height, format, pool)),
        detail: Some(dx_hresult_name(hresult)),
        line: line.clone(),
        sequence: 0,
    });
    emit(simoder_core::LogLevel::Warning, &line);
    true
}

/// Upper bound of the save-scan WARN deduplication set.
pub(crate) const MAX_UNKNOWN_ENVIRONMENT_WARNINGS: usize = 32;

/// One warning per `(region, city, environment)` for the process lifetime.
///
/// The UI observation tick and the load dispatch can both scan the same city; without the ledger
/// the same unknown save environment would warn twice and on every tick. Tests instantiate their
/// own ledger so the assertions never race the production state.
#[derive(Debug)]
pub(crate) struct UnknownEnvironmentLedger {
    pub(crate) entries: Mutex<BTreeSet<(u32, u32, u32)>>,
}

impl UnknownEnvironmentLedger {
    /// An empty ledger.
    pub(crate) const fn new() -> Self {
        Self {
            entries: Mutex::new(BTreeSet::new()),
        }
    }

    /// Reserve the warning for `scope`/`environment`; `false` when it was already emitted.
    pub(crate) fn take(&self, scope: &SaveScope, environment: u32) -> bool {
        let (region, city) = match *scope {
            SaveScope::City {
                region_id,
                city_uid,
            } => (region_id, city_uid),
            SaveScope::Region { region_id } => (region_id, 0),
        };
        let key = (region, city, environment);
        let mut entries = self.entries.lock();
        if entries.contains(&key) {
            return false;
        }
        if entries.len() >= MAX_UNKNOWN_ENVIRONMENT_WARNINGS
            && let Some(oldest) = entries.iter().next().copied()
        {
            entries.remove(&oldest);
        }
        entries.insert(key)
    }
}

/// Process-lifetime save-scan WARN deduplication ledger.
pub(crate) static WARN_LEDGER: UnknownEnvironmentLedger = UnknownEnvironmentLedger::new();

/// Emit one loader log line at `level` through the shipped loader sink.
pub(crate) fn emit(level: simoder_core::LogLevel, line: &str) {
    #[cfg(all(windows, not(test)))]
    crate::win32_loader::emit_log(
        level,
        simoder_core::LogSourceType::Loader,
        "simoder.region",
        line,
    );
    #[cfg(not(all(windows, not(test))))]
    let _ = (level, line);
}

/// Emit the bounded startup WARN for every unknown environment in a save scan.
///
/// Called by both save scan entry points; the ledger keeps it to one WARN per `(region, city,
/// environment)`. The registered list is read from `registry`, which includes provisioned region
/// aliases.
///
/// Only a **non-retail** saved state (`first_map_side != 128`, a custom-size stale save) warns: a
/// normal vanilla/retail save with an unregistered environment is a quiet retail fallback, and the
/// `city-scope custom=false … reason=environment-unregistered` INFO already explains it
/// Map-less saves are quiet for the same reason.
pub(crate) fn warn_unknown_saved_environment(
    scope: SaveScope,
    outcome: &SaveEnvironmentOutcome,
    registry: &RegionEnvironmentRegistry,
    save_root: &Path,
) {
    let registered = registry.registered_environment_ids();
    let environments: Vec<u32> = match outcome {
        SaveEnvironmentOutcome::None => return,
        SaveEnvironmentOutcome::Single(environment) => vec![*environment],
        SaveEnvironmentOutcome::Ambiguous { environments } => environments.clone(),
    };
    for environment in environments {
        let Some(line) = unknown_saved_environment_warning(&scope, environment, &registered) else {
            continue;
        };
        if !saved_state_is_custom(save_root, scope, environment) {
            // Retail-size or map-less state: the fallback is expected; stay quiet.
            continue;
        }
        if WARN_LEDGER.take(&scope, environment) {
            let reason = if environment == 0 {
                LoadFailureReason::NoEnvironmentSource
            } else {
                LoadFailureReason::UnknownSaveEnvironment
            };
            let (region_id, city_uid) = match scope {
                SaveScope::City {
                    region_id,
                    city_uid,
                } => (Some(region_id), Some(city_uid)),
                SaveScope::Region { region_id } => (Some(region_id), None),
            };
            record_load_diagnostic(LoadDiagnosticEntry {
                kind: "save-scan",
                reason: reason.as_str(),
                stage: "save-scan",
                region_id,
                city_uid,
                environment: Some(format!("0x{environment:08X}")),
                code: reason.telemetry_code().to_string(),
                resource: None,
                detail: Some(reason.hint().to_string()),
                line: line.clone(),
                sequence: 0,
            });
            emit(simoder_core::LogLevel::Warning, &line);
        }
    }
}

/// Whether the saves in `scope` for `environment` include a non-retail (custom-size) city state.
///
/// Reuses the bounded `saved_city_states_for_environment` walk; a retail `128 x 128` or map-less
/// state is not custom. Registered environments never reach this check (`unknown_saved_environment_warning`
/// returns `None` for them first).
pub(crate) fn saved_state_is_custom(save_root: &Path, scope: SaveScope, environment: u32) -> bool {
    saved_city_states_for_environment(save_root, environment)
        .into_iter()
        .any(|saved| {
            let in_scope = match scope {
                SaveScope::City {
                    region_id,
                    city_uid,
                } => saved.region == region_id && saved.city == city_uid,
                SaveScope::Region { region_id } => saved.region == region_id,
            };
            in_scope
                && unknown_custom_state_side(environment, false, saved.first_map_side).is_some()
        })
}

/// Emit the release-path `region-load` record for a rejected state-header environment.
///
/// Called once per `cEcoGame::InitGame` from the shipped state-environment adopter, so no ledger is
/// needed; the adopter runs before any per-map read and names the concrete condition mapped to the
/// generic `102`.
#[allow(dead_code)] // Reject vocabulary; custom-size refusal uses the dedicated `outcome=refuse` record, retail/map-less fallbacks stay quiet.
pub(crate) fn warn_rejected_state_environment(
    state_environment: u32,
    accepted: bool,
    registry: &RegionEnvironmentRegistry,
    region_id: Option<u32>,
) {
    let registered = registry.registered_environment_ids();
    if let Some(line) =
        rejected_state_environment_line(state_environment, accepted, &registered, region_id)
    {
        if let Some(reason) = diagnose_state_environment(state_environment, accepted, &registered) {
            record_load_diagnostic(LoadDiagnosticEntry {
                kind: "state-header",
                reason: reason.as_str(),
                stage: "state-header",
                region_id,
                city_uid: None,
                environment: (state_environment != 0).then(|| format!("0x{state_environment:08X}")),
                code: reason.telemetry_code().to_string(),
                resource: None,
                detail: Some(reason.hint().to_string()),
                line: line.clone(),
                sequence: 0,
            });
        }
        emit(simoder_core::LogLevel::Warning, &line);
    }
}

/// Pending refusal for the current load epoch, consumed by the load-result seams.
#[cfg_attr(not(all(windows, target_arch = "x86", not(test))), allow(dead_code))] // x86 adopter/seams only.
pub(crate) static PENDING_LOAD_REFUSAL: Mutex<Option<RefusedUnknownCustomState>> = Mutex::new(None);

/// Pending `load-result` attribution for the current load epoch (see [`PendingLoadCause`]).
#[cfg_attr(not(all(windows, target_arch = "x86", not(test))), allow(dead_code))] // x86 adopter/seams only.
pub(crate) static PENDING_LOAD_CAUSE: Mutex<Option<PendingLoadCause>> = Mutex::new(None);

/// Clear a previous load's pending refusal and failure attribution; called at the start of every
/// `cEcoGame::InitGame` adopter run and after a load result was recorded.
#[cfg_attr(not(all(windows, target_arch = "x86", not(test))), allow(dead_code))] // x86 adopter/seams only.
pub(crate) fn clear_pending_load_causes() {
    let mut refusal = PENDING_LOAD_REFUSAL.lock();
    *refusal = None;
    let mut cause = PENDING_LOAD_CAUSE.lock();
    *cause = None;
}

/// Store the concrete cause the state-header adopter observed for this load epoch.
///
/// Stored only, never logged here: the load-result seam emits it if and only if the retail result
/// is a failure, so a successful retail fallback stays quiet.
#[cfg_attr(not(all(windows, target_arch = "x86", not(test))), allow(dead_code))] // x86 adopter/seams only.
pub(crate) fn set_pending_load_cause(cause: PendingLoadCause) {
    let mut pending = PENDING_LOAD_CAUSE.lock();
    *pending = Some(cause);
}

/// Read the current load's pending cause without consuming it.
#[cfg_attr(not(all(windows, target_arch = "x86", not(test))), allow(dead_code))] // x86 adopter/seams only.
pub(crate) fn pending_load_cause() -> Option<PendingLoadCause> {
    PENDING_LOAD_CAUSE.lock().clone()
}

/// Read the current load's pending refusal without consuming it (both load-result seams may see it).
#[cfg_attr(not(all(windows, target_arch = "x86", not(test))), allow(dead_code))] // x86 adopter/seams only.
pub(crate) fn pending_load_refusal() -> Option<RefusedUnknownCustomState> {
    *PENDING_LOAD_REFUSAL.lock()
}

/// Record and publish the refusal: dedicated WARN record + bounded ring entry + pending override.
///
/// Stores both the pending refusal (which forces the forwarded result to
/// [`LOAD_REFUSED_RESULT_CODE`]) and the pending [`PendingLoadCause`] (so the forced failed
/// `load-result` record names `reason=unknown-state-environment`, the environment and the
/// `state_side`/`retail_side` dimensions instead of a generic `outcome=failed`).
#[cfg_attr(not(all(windows, target_arch = "x86", not(test))), allow(dead_code))] // x86 adopter/seams only.
pub(crate) fn refuse_unknown_custom_state(
    environment: u32,
    state_side: u32,
    region_id: Option<u32>,
    city_uid: Option<u32>,
    registered: &[u64],
) -> RefusedUnknownCustomState {
    let refusal = RefusedUnknownCustomState {
        environment,
        state_side,
        retail_side: RETAIL_CITY_STATE_MAP_SIDE,
        region_id,
        city_uid,
    };
    let line = refusal.line();
    record_load_diagnostic(LoadDiagnosticEntry {
        kind: "state-header",
        reason: LoadFailureReason::UnknownStateEnvironment.as_str(),
        stage: "state-header",
        region_id,
        city_uid,
        environment: Some(format!("0x{environment:08X}")),
        code: LoadFailureReason::UnknownStateEnvironment
            .telemetry_code()
            .to_string(),
        resource: None,
        detail: Some(format!(
            "state_side={state_side} retail_side={} custom-size state refused; retail fallback \
             unsafe",
            RETAIL_CITY_STATE_MAP_SIDE
        )),
        line: line.clone(),
        sequence: 0,
    });
    emit(simoder_core::LogLevel::Warning, &line);
    set_pending_load_cause(PendingLoadCause {
        reason: LoadFailureReason::UnknownStateEnvironment,
        environment: Some(environment),
        registered: registered.to_vec(),
        state_side: Some(state_side),
        retail_side: Some(RETAIL_CITY_STATE_MAP_SIDE),
        detail: REFUSED_CUSTOM_STATE_DETAIL,
    });
    let mut pending = PENDING_LOAD_REFUSAL.lock();
    *pending = Some(refusal);
    refusal
}

/// Latest failed-load alert read by `ModsUiSnapshot.loadFailure`.
pub(crate) static LATEST_LOAD_FAILURE: Mutex<Option<LoadFailureAlert>> = Mutex::new(None);

/// Monotonic alert sequence; `0` means no alert was published yet.
pub(crate) static LOAD_FAILURE_ALERT_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Publish the alert (or clear it on success) after a `load-result` was recorded.
///
/// Called only by [`emit_load_result_line`], which is deduplicated per `(epoch, region, result)`, so
/// one failed load publishes one alert.
pub(crate) fn publish_load_failure_alert(
    result: u32,
    region_id: Option<u32>,
    city_uid: Option<u32>,
    cause: Option<&PendingLoadCause>,
) {
    let mut latest = LATEST_LOAD_FAILURE.lock();
    match load_failure_alert(result, region_id, city_uid, cause) {
        Some(mut alert) => {
            alert.sequence = LOAD_FAILURE_ALERT_SEQUENCE.fetch_add(1, Ordering::Relaxed) + 1;
            *latest = Some(alert);
        }
        None => *latest = None,
    }
}

/// Latest failed city-load alert for the Base UI (`ModsUiSnapshot.loadFailure`), or `None` when the
/// most recent `load-result` succeeded or no load result was observed yet.
///
/// A successful load clears a previous alert (quiet retail fallback): the UI returns to its
/// normal state without showing a load-failure modal.
pub fn latest_load_failure() -> Option<LoadFailureAlert> {
    LATEST_LOAD_FAILURE.lock().clone()
}

/// Process-lifetime region-load diagnostics ring (`MAX_LOAD_DIAGNOSTICS` newest entries).
pub(crate) static LOAD_DIAGNOSTIC_RING: Mutex<LoadDiagnosticRing> =
    Mutex::new(LoadDiagnosticRing::new(MAX_LOAD_DIAGNOSTICS));

/// Record one diagnostic in the process-lifetime ring.
pub(crate) fn record_load_diagnostic(entry: LoadDiagnosticEntry) {
    let mut ring = LOAD_DIAGNOSTIC_RING.lock();
    ring.record(entry);
}

/// Read-only snapshot of the recent region-load diagnostics for the MCP `region-diagnostics` route
/// (`simcity_get_diagnostics.regionLoadDiagnostics`).
pub fn load_diagnostics_snapshot() -> serde_json::Value {
    LOAD_DIAGNOSTIC_RING.lock().snapshot_json()
}
