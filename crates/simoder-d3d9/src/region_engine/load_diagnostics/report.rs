#![forbid(unsafe_code)]

//! Pure formatting of diagnostic lines, stage names, environment notes and refusal explanations.

use super::*;

/// Maximum number of registered environments named in one log line before `+N` truncation.
pub(crate) const MAX_REGISTERED_IN_LINE: usize = 8;

/// Render the sorted registered environment list, bounded for a log line.
pub(crate) fn registered_field(registered: &[u64]) -> String {
    if registered.is_empty() {
        return "registered=none".to_string();
    }
    let mut shown: Vec<String> = registered
        .iter()
        .take(MAX_REGISTERED_IN_LINE)
        .map(|environment| {
            if let Ok(id) = u32::try_from(*environment) {
                format!("0x{id:08X}")
            } else {
                format!("0x{environment:016X}")
            }
        })
        .collect();
    let hidden = registered.len().saturating_sub(MAX_REGISTERED_IN_LINE);
    if hidden > 0 {
        shown.push(format!("+{hidden}"));
    }
    format!("registered={}", shown.join(","))
}

/// Render the save scope identities (`ids=region=… city=…` for a city scan, region only otherwise).
pub(crate) fn scope_ids(scope: &SaveScope) -> String {
    match scope {
        SaveScope::City {
            region_id,
            city_uid,
        } => {
            format!("ids=region={region_id} city={city_uid}")
        }
        SaveScope::Region { region_id } => format!("ids=region={region_id}"),
    }
}

/// Render an optional region id for a `state-header` record (no city id is known there).
pub(crate) fn region_id_field(region_id: Option<u32>) -> String {
    region_id.map_or_else(
        || "ids=region=unknown".to_string(),
        |id| format!("ids=region={id}"),
    )
}

/// Classify one EGB state-header environment against the adoption decision and registered list.
///
/// Returns `None` when the state environment is accepted, or when it is a registered environment
/// whose retail replay is deliberate (a declared vanilla profile or an older-build alias bootstrap);
/// `Some` names the concrete failure condition the shipped `region-load` observer should report.
pub fn diagnose_state_environment(
    state_environment: u32,
    accepted: bool,
    registered: &[u64],
) -> Option<LoadFailureReason> {
    if accepted {
        return None;
    }
    if state_environment == 0 {
        return Some(LoadFailureReason::NoEnvironmentSource);
    }
    if registered
        .iter()
        .any(|id| *id == u64::from(state_environment))
    {
        return None;
    }
    Some(LoadFailureReason::UnknownStateEnvironment)
}

/// Whether `environment` is missing from a non-empty registered list.
pub fn is_unknown_save_environment(environment: u32, registered: &[u64]) -> bool {
    !registered.is_empty() && !registered.iter().any(|id| *id == u64::from(environment))
}

/// Build the startup WARN for a save from `scope` whose environment is unknown to `registered`.
///
/// Returns `None` for a known environment, for `0` when the registry has entries (handled as
/// [`LoadFailureReason::NoEnvironmentSource`] only for the absent environment), or for an unknown
/// environment while the registry is empty (pure-vanilla session: every save is unknown, so a WARN
/// would fire on every vanilla city and name nothing useful).
pub fn unknown_saved_environment_warning(
    scope: &SaveScope,
    environment: u32,
    registered: &[u64],
) -> Option<String> {
    let reason = if environment == 0 {
        LoadFailureReason::NoEnvironmentSource
    } else if is_unknown_save_environment(environment, registered) {
        LoadFailureReason::UnknownSaveEnvironment
    } else {
        return None;
    };
    Some(format!(
        "region-load stage=save-scan outcome=warn code={} reason={} env=0x{environment:08X} \
         {} {} detail=\"{}\"",
        reason.telemetry_code(),
        reason.as_str(),
        registered_field(registered),
        scope_ids(scope),
        reason.hint(),
    ))
}

/// Build the release-path `region-load` record for a state-header environment that was not adopted.
///
/// Returns `None` when the state environment was accepted or its retail replay is deliberate, so the
/// shipped adopter only emits a line for the concrete `102` refusal conditions.
#[cfg_attr(not(all(windows, target_arch = "x86", not(test))), allow(dead_code))]
pub(crate) fn rejected_state_environment_line(
    state_environment: u32,
    accepted: bool,
    registered: &[u64],
    region_id: Option<u32>,
) -> Option<String> {
    let reason = diagnose_state_environment(state_environment, accepted, registered)?;
    let environment = if state_environment == 0 {
        "none".to_string()
    } else {
        format!("0x{state_environment:08X}")
    };
    Some(format!(
        "region-load stage=state-header outcome=reject code={} reason={} env={environment} \
         {} {} detail=\"{}\"",
        reason.telemetry_code(),
        reason.as_str(),
        registered_field(registered),
        region_id_field(region_id),
        reason.hint(),
    ))
}

/// Classify the state-header condition that explains a failed load, for deferred attribution.
///
/// Mirrors [`diagnose_state_environment`]: an accepted environment or a registered environment
/// whose retail replay is deliberate returns `None` (no failure attribution); the absent environment
/// and an unregistered environment return the named cause. The caller stores it as a pending cause
/// instead of emitting a line, so a retail fallback that loads normally stays quiet.
pub fn state_header_failure_cause(
    environment: u32,
    accepted: bool,
    registered: &[u64],
) -> Option<PendingLoadCause> {
    let reason = diagnose_state_environment(environment, accepted, registered)?;
    Some(PendingLoadCause {
        reason,
        environment: (environment != 0).then_some(environment),
        registered: registered.to_vec(),
        state_side: None,
        retail_side: None,
        detail: reason.hint(),
    })
}

/// Build the `region-load` record for one retail `SendRegionLoadResult` result code without a
/// named cause.
///
/// A failure is tagged `reason=unattributed` so the generic `outcome=failed` is never mistaken for
/// a concrete reason; `ok` and `add-failed` keep their result/message mapping. Unknown ids are
/// written as `unknown`. Use [`load_result_line_with_cause`] when the loader observed a cause.
pub fn load_result_line(result: u32, region_id: Option<u32>, city_uid: Option<u32>) -> String {
    load_result_line_with_cause(result, region_id, city_uid, None)
}

/// Build the `region-load` record for one retail `SendRegionLoadResult` result code, naming a
/// concrete [`PendingLoadCause`] on failure.
///
/// `cause` is honoured only for [`LoadResultKind::Failure`]: `ok` and `add-failed` never carry a
/// failure reason even if a stale cause is passed. A named failure appends `reason=`, `env=`,
/// the refusal dimensions (`state_side=`, `retail_side=`), the registered list (for the
/// state-header reasons) and `detail="…"`; a failure without a cause carries
/// `reason=unattributed`.
pub fn load_result_line_with_cause(
    result: u32,
    region_id: Option<u32>,
    city_uid: Option<u32>,
    cause: Option<&PendingLoadCause>,
) -> String {
    let kind = LoadResultKind::from_result(result);
    let telemetry = kind
        .telemetry_code()
        .map_or_else(|| "none".to_string(), |code| code.to_string());
    let ids = match city_uid {
        Some(city) => format!("{} city={city}", region_id_field(region_id)),
        None => region_id_field(region_id),
    };
    let failure = matches!(kind, LoadResultKind::Failure(_));
    let Some(cause) = cause.filter(|_| failure) else {
        let reason = if failure {
            format!(" reason={UNATTRIBUTED_FAILURE_REASON}")
        } else {
            String::new()
        };
        return format!(
            "region-load stage=load-result outcome={} result={result} message_id={} \
             code={telemetry}{reason} {ids}",
            kind.as_str(),
            kind.message_id(),
        );
    };
    let environment = cause
        .environment
        .map_or_else(|| "none".to_string(), |env| format!("0x{env:08X}"));
    let mut attributes = format!("reason={} env={environment}", cause.reason.as_str());
    if let (Some(state_side), Some(retail_side)) = (cause.state_side, cause.retail_side) {
        attributes.push_str(&format!(
            " state_side={state_side} retail_side={retail_side}"
        ));
    }
    if !cause.registered.is_empty()
        || matches!(
            cause.reason,
            LoadFailureReason::UnknownStateEnvironment | LoadFailureReason::NoEnvironmentSource
        )
    {
        attributes.push(' ');
        attributes.push_str(&registered_field(&cause.registered));
    }
    format!(
        "region-load stage=load-result outcome={} result={result} message_id={} \
         code={telemetry} {attributes} {ids} detail=\"{}\"",
        kind.as_str(),
        kind.message_id(),
        cause.detail,
    )
}

/// Build the `region-load stage=environment-decision` record for a saved/declared disagreement.
///
/// The `city-scope pending reason=saved-declared-environment-mismatch …` (Info) and
/// `region-profile: source=vanilla reason=saved-declared-environment-mismatch …` (WARN) decision
/// lines already name the disagreement, but neither carries the `102`/`10014` mapping, the
/// concrete fix hint or a diagnostics-ring entry. This builder is the `region-load` record that
/// does, naming both environments and the ids the decision ran.
pub fn environment_mismatch_line(
    saved: u32,
    declared: u32,
    region_id: Option<u32>,
    city_uid: Option<u32>,
) -> String {
    let reason = LoadFailureReason::SavedDeclaredMismatch;
    let ids = match city_uid {
        Some(city) => format!("{} city={city}", region_id_field(region_id)),
        None => region_id_field(region_id),
    };
    format!(
        "region-load stage={} outcome=warn code={} reason={} saved=0x{saved:08X} \
         declared=0x{declared:08X} {ids} detail=\"{}\"",
        reason.stage(),
        reason.telemetry_code(),
        reason.as_str(),
        reason.hint(),
    )
}

/// Name one D3D9 failure HRESULT; unknown codes fall back to their `0x%08X` word.
///
/// The mapped names are the `d3d9.h` constants for the load-time resource/present failures the
/// device lane can observe; the `hresult=0x…` token always carries the raw word.
pub fn dx_hresult_name(hresult: u32) -> String {
    let name = match hresult {
        0x8876_017C => "D3DERR_OUTOFVIDEOMEMORY",
        0x8876_0868 => "D3DERR_DEVICELOST",
        0x8876_0869 => "D3DERR_DEVICENOTRESET",
        0x8876_086A => "D3DERR_NOTAVAILABLE",
        0x8876_086C => "D3DERR_INVALIDCALL",
        0x8007_000E => "E_OUTOFMEMORY",
        _ => return format!("0x{hresult:08X}"),
    };
    name.to_string()
}

/// Bounded `resource=` identity for a DX failure, derived from the COM call arguments only.
///
/// Create stages name dimensions/format/pool; the Rust upload stage names the city side (`width`
/// carries `side_meters`); the compile stage names the IAT site and source length (`width` carries
/// `src_data_len`); a failure with no resource arguments (Present, Reset, shader create) reports
/// `n/a`. No game pointer is dereferenced and no TGI is invented.
pub(crate) fn dx_resource_label(
    stage: DxStage,
    width: u32,
    height: u32,
    format: u32,
    pool: u32,
) -> String {
    match stage {
        DxStage::CreateTexture | DxStage::CreateRenderTarget => {
            format!("{}:{width}x{height}:fmt{format}:pool{pool}", stage.as_str())
        }
        DxStage::Upload => {
            if width == 0 {
                "n/a".to_string()
            } else {
                format!("upload:side={width}m")
            }
        }
        DxStage::ShaderCompile => {
            if width == 0 {
                "shader-compile:site=iat".to_string()
            } else {
                format!("shader-compile:site=iat:src={width}B")
            }
        }
        _ => "n/a".to_string(),
    }
}

/// Build the `region-load stage=dx` record for one failed D3D9 COM call.
///
/// The line is emitted only for `hresult < 0` by `emit_dx_failure`; it carries the raw HRESULT,
/// the mapped `d3d9.h` name (or `0x%08X`), the call stage, the bounded resource identity and the
/// `102`/`10014` mapping of [`LoadFailureReason::DxResourceFailure`].
pub fn dx_failure_line(
    hresult: u32,
    stage: DxStage,
    width: u32,
    height: u32,
    format: u32,
    pool: u32,
) -> String {
    let reason = LoadFailureReason::DxResourceFailure;
    format!(
        "region-load stage=dx outcome=fail hresult=0x{hresult:08X} reason={} stage={} \
         resource={} code={} detail=\"{}\"",
        reason.as_str(),
        stage.as_str(),
        dx_resource_label(stage, width, height, format, pool),
        reason.telemetry_code(),
        dx_hresult_name(hresult),
    )
}

/// Fail-closed guard decision: return the saved custom side when the environment is unregistered
/// and the saved state is not retail-sized; `None` keeps the existing retail fallback (retail-size
/// or map-less state, registered environment, or no environment).
pub fn unknown_custom_state_side(
    environment: u32,
    registered_owner: bool,
    saved_state_side: Option<u32>,
) -> Option<u32> {
    if registered_owner || environment == 0 {
        return None;
    }
    saved_state_side.filter(|side| *side != RETAIL_CITY_STATE_MAP_SIDE)
}

/// Force the load result the game's `SendRegionLoadResult`/`EndRegionLoad` seams forward when a
/// custom-size state refusal is pending: a success (`0`) becomes [`LOAD_REFUSED_RESULT_CODE`] so
/// the game takes its load-failure path (dialog + `102` telemetry) instead of entering the city.
#[cfg_attr(not(all(windows, target_arch = "x86", not(test))), allow(dead_code))] // x86 adopter/seams only.
pub(crate) fn load_result_for_refusal(
    result: u32,
    pending: Option<&RefusedUnknownCustomState>,
) -> u32 {
    if pending.is_some() && result == 0 {
        LOAD_REFUSED_RESULT_CODE
    } else {
        result
    }
}

/// Build the alert payload for one `load-result` (pure; `sequence` is assigned by the publisher).
///
/// Returns `None` for [`LoadResultKind::Success`]: a successful load never shows an alert. A named
/// cause carries its `reason`, hint and environment; the custom-size refusal keeps its extra
/// `detail`; an unattributed failure names that it observed no cause; the add-city failure names
/// its own result/message id.
pub fn load_failure_alert(
    result: u32,
    region_id: Option<u32>,
    city_uid: Option<u32>,
    cause: Option<&PendingLoadCause>,
) -> Option<LoadFailureAlert> {
    let kind = LoadResultKind::from_result(result);
    let (reason, code, hint, detail, environment) = match kind {
        LoadResultKind::Success => return None,
        LoadResultKind::AddFailed => (
            "add-failed",
            format!("result={result}"),
            ADD_FAILED_HINT.to_string(),
            None,
            None,
        ),
        LoadResultKind::Failure(_) => match cause {
            Some(cause) => {
                let hint = cause.reason.hint().to_string();
                let detail = (cause.detail != hint).then(|| cause.detail.to_string());
                (
                    cause.reason.as_str(),
                    SC_CITY_LOAD_FAILED_TELEMETRY_CODE.to_string(),
                    hint,
                    detail,
                    cause.environment.map(|env| format!("0x{env:08X}")),
                )
            }
            None => (
                UNATTRIBUTED_FAILURE_REASON,
                SC_CITY_LOAD_FAILED_TELEMETRY_CODE.to_string(),
                UNATTRIBUTED_FAILURE_HINT.to_string(),
                None,
                None,
            ),
        },
    };
    Some(LoadFailureAlert {
        sequence: 0,
        reason: reason.to_string(),
        code,
        message_id: kind.message_id(),
        hint,
        detail,
        region_id,
        city_uid,
        environment,
    })
}
