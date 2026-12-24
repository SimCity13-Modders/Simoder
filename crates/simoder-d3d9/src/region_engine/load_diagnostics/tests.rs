#![forbid(unsafe_code)]

//! Focused tests for load-diagnostic line formats, ledgers, refusal flow and the ring snapshot.

use super::*;
use crate::region_engine::CityDimensionProfile;

const CUSTOM_ENV: u32 = 0xE11F_2425;
const OLD_ENV: u32 = 0xBF05_4698;
const REGION_ENV: u32 = 0x6BEC_5DFF;
/// Serializes the tests that touch the process-wide pending refusal/cause statics.
static PENDING_TEST_LOCK: Mutex<()> = Mutex::new(());

fn registry_with(environments: &[(u64, Option<u64>)]) -> RegionEnvironmentRegistry {
    let registry = RegionEnvironmentRegistry::new();
    for (environment, alias) in environments {
        registry
            .register_profile(
                "test-mod",
                *environment,
                CityDimensionProfile::new(8192, 256, 1024, 1024, 4096).unwrap(),
            )
            .unwrap();
        if let Some(alias) = alias {
            registry
                .provision_environment_alias("test-mod", *environment, *alias)
                .unwrap();
        }
    }
    registry
}

#[test]
fn load_result_codes_map_to_the_retail_messages_and_102() {
    assert_eq!(LoadResultKind::from_result(0), LoadResultKind::Success);
    assert_eq!(
        LoadResultKind::from_result(0).message_id(),
        MESSAGE_CITY_LOAD_OK
    );
    assert_eq!(LoadResultKind::from_result(0).telemetry_code(), None);

    assert_eq!(LoadResultKind::from_result(3), LoadResultKind::AddFailed);
    assert_eq!(
        LoadResultKind::from_result(3).message_id(),
        MESSAGE_CITY_LOAD_ADD_FAILED
    );
    assert_eq!(LoadResultKind::from_result(3).telemetry_code(), None);

    // Every other result is the generic 10014 message plus telemetry 102.
    for result in [1, 2, 7, u32::MAX] {
        let kind = LoadResultKind::from_result(result);
        assert_eq!(kind, LoadResultKind::Failure(result));
        assert_eq!(kind.message_id(), MESSAGE_CITY_LOAD_FAILED);
        assert_eq!(kind.telemetry_code(), Some(102));
        assert_eq!(kind.as_str(), "failed");
    }
}

#[test]
fn failure_reasons_name_the_concrete_stage_code_and_hint() {
    for reason in [
        LoadFailureReason::UnknownStateEnvironment,
        LoadFailureReason::UnknownSaveEnvironment,
        LoadFailureReason::NoEnvironmentSource,
        LoadFailureReason::SavedDeclaredMismatch,
        LoadFailureReason::StateReadRejected,
        LoadFailureReason::DxResourceFailure,
    ] {
        assert_eq!(reason.telemetry_code(), 102);
        assert_eq!(reason.message_id(), MESSAGE_CITY_LOAD_FAILED);
        assert!(!reason.hint().is_empty());
        assert!(!reason.as_str().is_empty());
        assert!(!reason.stage().is_empty());
    }
    assert_eq!(
        LoadFailureReason::UnknownStateEnvironment.stage(),
        "state-header"
    );
    assert_eq!(
        LoadFailureReason::UnknownSaveEnvironment.stage(),
        "save-scan"
    );
    assert_eq!(LoadFailureReason::DxResourceFailure.stage(), "dx");
    assert_eq!(
        LoadFailureReason::DxResourceFailure.as_str(),
        "dx-resource-failure"
    );
}

#[test]
fn state_environment_diagnosis_names_unknown_and_missing_sources() {
    let registered = [u64::from(CUSTOM_ENV), u64::from(REGION_ENV)];
    // Accepted load: no failure line.
    assert_eq!(
        diagnose_state_environment(CUSTOM_ENV, true, &registered),
        None
    );
    // Unregistered state environment: the refusal condition.
    assert_eq!(
        diagnose_state_environment(OLD_ENV, false, &registered),
        Some(LoadFailureReason::UnknownStateEnvironment)
    );
    // The state header carries no environment.
    assert_eq!(
        diagnose_state_environment(0, false, &registered),
        Some(LoadFailureReason::NoEnvironmentSource)
    );
    // A registered alias kept retail for the older-build bootstrap is deliberate, not a failure.
    assert_eq!(
        diagnose_state_environment(REGION_ENV, false, &registered),
        None
    );
}

#[test]
fn unknown_save_warning_names_ids_environment_and_registered_list() {
    let registered = [u64::from(CUSTOM_ENV), u64::from(REGION_ENV)];
    let scope = SaveScope::City {
        region_id: 8,
        city_uid: 1026,
    };
    let line = unknown_saved_environment_warning(&scope, OLD_ENV, &registered)
        .expect("unknown save environment warns");
    assert_eq!(
        line,
        format!(
            "region-load stage=save-scan outcome=warn code=102 reason=unknown-save-environment \
                 env=0x{OLD_ENV:08X} registered=0x{CUSTOM_ENV:08X},0x{REGION_ENV:08X} \
                 ids=region=8 city=1026 detail=\"the save's environment is not registered; enable \
                 the region mod that declares it (a disabled or removed region mod is the usual \
                 cause)\""
        )
    );
    // A known environment (profile or alias) never warns.
    assert_eq!(
        unknown_saved_environment_warning(&scope, CUSTOM_ENV, &registered),
        None
    );
    assert_eq!(
        unknown_saved_environment_warning(&scope, REGION_ENV, &registered),
        None
    );
    // Region-wide scans carry the region id only.
    let region_scope = SaveScope::Region { region_id: 8 };
    let region_line = unknown_saved_environment_warning(&region_scope, OLD_ENV, &registered)
        .expect("region scan warns");
    assert!(region_line.contains("ids=region=8 "));
    assert!(!region_line.contains("city="));
}

#[test]
fn unknown_save_warning_is_quiet_without_a_registered_list() {
    let scope = SaveScope::City {
        region_id: 8,
        city_uid: 1026,
    };
    // Pure-vanilla session: every save is unknown, so the WARN is suppressed.
    assert_eq!(
        unknown_saved_environment_warning(&scope, OLD_ENV, &[]),
        None
    );
    // A save carrying the absent environment is notable even with no registry.
    let line = unknown_saved_environment_warning(&scope, 0, &[]).expect("absent env warns");
    assert!(line.contains("reason=no-environment-source"));
    assert!(line.contains("registered=none"));
    assert!(line.contains("env=0x00000000"));
}

#[test]
fn registered_list_is_bounded_in_the_line() {
    let registered: Vec<u64> = (0..12).map(|index| 0x1000_0000 + index).collect();
    let scope = SaveScope::Region { region_id: 1 };
    let line = unknown_saved_environment_warning(&scope, 0xDEAD_BEEF, &registered)
        .expect("unknown env warns");
    assert!(line.contains("registered=0x10000000,0x10000001,"));
    assert!(line.contains("+4"));
    assert!(!line.contains("0x10000008"));
}

#[test]
fn rejected_state_environment_line_names_the_release_path_reason() {
    let registered = [u64::from(CUSTOM_ENV), u64::from(REGION_ENV)];
    let unknown = rejected_state_environment_line(OLD_ENV, false, &registered, Some(8))
        .expect("unknown state env rejected");
    assert!(unknown.starts_with("region-load stage=state-header outcome=reject code=102"));
    assert!(unknown.contains("reason=unknown-state-environment"));
    assert!(unknown.contains(&format!("env=0x{OLD_ENV:08X}")));
    assert!(unknown.contains(&format!("registered=0x{CUSTOM_ENV:08X}")));
    assert!(unknown.contains("ids=region=8"));
    let missing = rejected_state_environment_line(0, false, &registered, None)
        .expect("missing state env rejected");
    assert!(missing.contains("reason=no-environment-source env=none "));
    assert!(missing.contains("ids=region=unknown"));
    // Accepted or deliberate retail replay emits nothing.
    assert_eq!(
        rejected_state_environment_line(CUSTOM_ENV, true, &registered, Some(8)),
        None
    );
    assert_eq!(
        rejected_state_environment_line(REGION_ENV, false, &registered, Some(8)),
        None
    );
}

#[test]
fn load_result_line_maps_each_result_code() {
    let ok = load_result_line(0, Some(8), Some(1026));
    assert_eq!(
        ok,
        "region-load stage=load-result outcome=ok result=0 message_id=10013 code=none \
             ids=region=8 city=1026"
    );
    let generic = load_result_line(2, None, None);
    assert_eq!(
        generic,
        "region-load stage=load-result outcome=failed result=2 message_id=10014 code=102 \
             reason=unattributed ids=region=unknown"
    );
    let add_failed = load_result_line(3, Some(8), None);
    assert_eq!(
        add_failed,
        "region-load stage=load-result outcome=add-failed result=3 message_id=100142 \
             code=none ids=region=8"
    );
    let other = load_result_line(7, None, Some(1026));
    assert_eq!(
        other,
        "region-load stage=load-result outcome=failed result=7 message_id=10014 code=102 \
             reason=unattributed ids=region=unknown city=1026"
    );
}

/// The state-header adopter's deferred attribution: accepted/registered environments never
/// produce a cause, the absent environment names `no-environment-source` and an unregistered
/// environment names `unknown-state-environment` with the registered list.
#[test]
fn state_header_failure_cause_names_absent_and_unregistered_environments() {
    let registered = [u64::from(CUSTOM_ENV), u64::from(REGION_ENV)];
    assert_eq!(
        state_header_failure_cause(CUSTOM_ENV, true, &registered),
        None
    );
    assert_eq!(
        state_header_failure_cause(REGION_ENV, false, &registered),
        None,
        "a registered alias kept retail is deliberate, not a failure cause"
    );
    let absent = state_header_failure_cause(0, false, &registered).expect("absent env cause");
    assert_eq!(absent.reason, LoadFailureReason::NoEnvironmentSource);
    assert_eq!(absent.environment, None);
    assert_eq!(absent.registered, registered);
    assert_eq!(absent.detail, LoadFailureReason::NoEnvironmentSource.hint());
    let unknown =
        state_header_failure_cause(OLD_ENV, false, &registered).expect("unknown env cause");
    assert_eq!(unknown.reason, LoadFailureReason::UnknownStateEnvironment);
    assert_eq!(unknown.environment, Some(OLD_ENV));
    assert_eq!(unknown.state_side, None);
    assert_eq!(unknown.retail_side, None);
    assert_eq!(
        unknown.detail,
        LoadFailureReason::UnknownStateEnvironment.hint()
    );
}

/// A failed `load-result` record names the pending cause instead of a generic `outcome=failed`;
/// a custom-size refusal carries its dimensions, an absent environment `env=none`, and a load
/// with no observed cause stays explicitly `reason=unattributed`. `ok`/`add-failed` never carry
/// a failure reason even when a stale cause is supplied.
#[test]
fn load_result_failure_names_the_pending_cause_or_stays_unattributed() {
    let refusal_cause = PendingLoadCause {
        reason: LoadFailureReason::UnknownStateEnvironment,
        environment: Some(OLD_ENV),
        registered: vec![u64::from(CUSTOM_ENV)],
        state_side: Some(512),
        retail_side: Some(128),
        detail: REFUSED_CUSTOM_STATE_DETAIL,
    };
    assert_eq!(
        load_result_line_with_cause(1, Some(42), Some(1030), Some(&refusal_cause)),
        format!(
            "region-load stage=load-result outcome=failed result=1 message_id=10014 code=102 \
                 reason=unknown-state-environment env=0x{OLD_ENV:08X} state_side=512 \
                 retail_side=128 registered=0x{CUSTOM_ENV:08X} ids=region=42 city=1030 \
                 detail=\"{REFUSED_CUSTOM_STATE_DETAIL}\""
        )
    );
    let fallback_cause = PendingLoadCause {
        reason: LoadFailureReason::UnknownStateEnvironment,
        environment: Some(OLD_ENV),
        registered: vec![u64::from(CUSTOM_ENV)],
        state_side: None,
        retail_side: None,
        detail: LoadFailureReason::UnknownStateEnvironment.hint(),
    };
    let fallback = load_result_line_with_cause(1, Some(25), None, Some(&fallback_cause));
    assert!(
        fallback.contains(&format!(
            "code=102 reason=unknown-state-environment env=0x{OLD_ENV:08X} \
                 registered=0x{CUSTOM_ENV:08X} ids=region=25 detail=\"{}\"",
            LoadFailureReason::UnknownStateEnvironment.hint()
        )),
        "{fallback}"
    );
    let absent_cause = state_header_failure_cause(0, false, &[]).expect("absent cause");
    let absent = load_result_line_with_cause(2, None, None, Some(&absent_cause));
    assert!(
        absent.contains(
            "code=102 reason=no-environment-source env=none registered=none \
                 ids=region=unknown detail=\""
        ),
        "{absent}"
    );
    assert_eq!(
        load_result_line_with_cause(0, Some(8), Some(1026), Some(&fallback_cause)),
        "region-load stage=load-result outcome=ok result=0 message_id=10013 code=none \
             ids=region=8 city=1026",
        "a successful load never carries a failure reason"
    );
    assert_eq!(
        load_result_line_with_cause(3, Some(8), None, Some(&fallback_cause)),
        "region-load stage=load-result outcome=add-failed result=3 message_id=100142 \
             code=none ids=region=8",
        "add-failed keeps its own result map, not a load-failure reason"
    );
    assert_eq!(
        load_result_line_with_cause(2, None, None, None),
        "region-load stage=load-result outcome=failed result=2 message_id=10014 code=102 \
             reason=unattributed ids=region=unknown",
        "no observed cause is reported as unattributed, never as a named reason"
    );
}

/// A failed `load-result` emission consumes the pending state-header cause into the exact log
/// line and the MCP ring entry, then clears it; an `ok` result records its outcome without a
/// failure cause.
#[test]
fn failed_load_result_consumes_the_pending_cause_into_the_ring() {
    let _guard = PENDING_TEST_LOCK.lock();
    clear_pending_load_causes();
    let cause = state_header_failure_cause(OLD_ENV, false, &[u64::from(CUSTOM_ENV)])
        .expect("unknown env cause");
    set_pending_load_cause(cause);
    assert!(emit_load_result_line(1, Some(4242), None));
    let snapshot = load_diagnostics_snapshot();
    let recorded = snapshot["entries"]
        .as_array()
        .expect("ring entries")
        .iter()
        .find(|entry| entry["kind"] == "load-result" && entry["regionId"] == 4242)
        .expect("attributed load-result entry in the ring");
    assert_eq!(recorded["reason"], "unknown-state-environment");
    assert_eq!(recorded["stage"], "load-result");
    assert_eq!(recorded["code"], "102");
    assert_eq!(recorded["environment"], format!("0x{OLD_ENV:08X}"));
    assert_eq!(
        recorded["detail"],
        LoadFailureReason::UnknownStateEnvironment.hint()
    );
    let line = recorded["line"].as_str().expect("line");
    assert!(
        line.contains(&format!(
            "outcome=failed result=1 message_id=10014 code=102 \
                 reason=unknown-state-environment env=0x{OLD_ENV:08X} \
                 registered=0x{CUSTOM_ENV:08X} ids=region=4242 detail=\""
        )),
        "{line}"
    );
    assert_eq!(
        pending_load_cause(),
        None,
        "the pending cause is consumed by the failed result"
    );
    assert!(emit_load_result_line(0, Some(4243), Some(1030)));
    let snapshot = load_diagnostics_snapshot();
    let ok = snapshot["entries"]
        .as_array()
        .expect("ring entries")
        .iter()
        .find(|entry| entry["kind"] == "load-result" && entry["regionId"] == 4243)
        .expect("ok load-result entry in the ring");
    assert_eq!(ok["reason"], "ok");
    assert_eq!(ok["code"], "result=0");
    clear_pending_load_causes();
}

/// A saved/declared environment disagreement reaches the `region-load` contract with the `102`
/// code, both environments, ids and hint, is deduplicated per identity and stays in the ring.
#[test]
fn environment_mismatch_record_names_saved_declared_code_and_hint() {
    let saved = 0x1111_2222;
    let expected = format!(
        "region-load stage=environment-decision outcome=warn code=102 \
             reason=saved-declared-environment-mismatch saved=0x{saved:08X} \
             declared=0x{CUSTOM_ENV:08X} ids=region=4244 city=1030 detail=\"{}\"",
        LoadFailureReason::SavedDeclaredMismatch.hint()
    );
    assert_eq!(
        environment_mismatch_line(saved, CUSTOM_ENV, Some(4244), Some(1030)),
        expected
    );
    let region_only = environment_mismatch_line(saved, CUSTOM_ENV, Some(4244), None);
    assert!(region_only.contains("ids=region=4244 detail="));
    assert!(!region_only.contains("city="));
    assert!(emit_environment_mismatch(
        saved,
        CUSTOM_ENV,
        Some(4244),
        Some(1030)
    ));
    assert!(
        !emit_environment_mismatch(saved, CUSTOM_ENV, Some(4244), Some(1030)),
        "the bounded ledger deduplicates the mismatch identity"
    );
    let snapshot = load_diagnostics_snapshot();
    let recorded = snapshot["entries"]
        .as_array()
        .expect("ring entries")
        .iter()
        .find(|entry| entry["kind"] == "environment-decision" && entry["regionId"] == 4244)
        .expect("mismatch entry in the ring");
    assert_eq!(recorded["reason"], "saved-declared-environment-mismatch");
    assert_eq!(recorded["stage"], "environment-decision");
    assert_eq!(recorded["code"], "102");
    assert_eq!(recorded["regionId"], 4244);
    assert_eq!(recorded["cityUid"], 1030);
    assert_eq!(recorded["environment"], serde_json::Value::Null);
    assert_eq!(recorded["line"], expected);
    assert_eq!(
        recorded["detail"],
        LoadFailureReason::SavedDeclaredMismatch.hint()
    );
    // The ledger is bounded: a modded-session mismatch storm cannot grow it without limit.
    let ledger = EnvironmentMismatchLedger::new();
    for index in 0..(MAX_ENVIRONMENT_MISMATCH_RECORDS as u32 * 2) {
        ledger.take(saved, CUSTOM_ENV + index, Some(1), Some(1));
    }
    assert!(ledger.entries.lock().len() <= MAX_ENVIRONMENT_MISMATCH_RECORDS);
}

#[test]
fn load_result_ledger_emits_once_per_load_region_and_result() {
    let ledger = LoadResultLedger::new();
    // SendRegionLoadResult and EndRegionLoad both observe one load result; the first reserves
    // the line, the second is suppressed.
    assert!(ledger.take(5, Some(8), 2));
    assert!(
        !ledger.take(5, Some(8), 2),
        "the forwarding seam is deduplicated"
    );
    // A different load epoch, region or result is a distinct line.
    assert!(ledger.take(6, Some(8), 2));
    assert!(ledger.take(5, Some(9), 2));
    assert!(ledger.take(5, Some(8), 0));
    // Bounded: the oldest entry is evicted rather than growing without limit.
    for epoch in 100..(100 + MAX_LOAD_RESULT_RECORDS as u64 * 2) {
        ledger.take(epoch, Some(8), 2);
    }
    let entries = ledger.entries.lock();
    assert!(entries.len() <= MAX_LOAD_RESULT_RECORDS);
}

#[test]
fn the_registered_list_includes_region_aliases() {
    let registry = registry_with(&[(u64::from(CUSTOM_ENV), Some(u64::from(REGION_ENV)))]);
    // Sorted ascending by numeric id: `0x6BEC5DFF` < `0xE11F2425`.
    assert_eq!(
        registry.registered_environment_ids(),
        vec![u64::from(REGION_ENV), u64::from(CUSTOM_ENV)]
    );
}

#[test]
fn warning_ledger_is_once_per_city_environment_and_bounded() {
    let ledger = UnknownEnvironmentLedger::new();
    let scope = SaveScope::City {
        region_id: 8,
        city_uid: 1026,
    };
    assert!(ledger.take(&scope, OLD_ENV));
    assert!(!ledger.take(&scope, OLD_ENV), "repeat scan is deduplicated");
    // A different city or environment warns again.
    let other_city = SaveScope::City {
        region_id: 8,
        city_uid: 1027,
    };
    assert!(ledger.take(&other_city, OLD_ENV));
    assert!(ledger.take(&scope, 0xDEAD_BEEF));
    // The region-wide scope has its own key.
    assert!(ledger.take(&SaveScope::Region { region_id: 8 }, OLD_ENV));
    for index in 0..(MAX_UNKNOWN_ENVIRONMENT_WARNINGS as u32 * 2) {
        let scope = SaveScope::City {
            region_id: 1000 + index,
            city_uid: 1,
        };
        ledger.take(&scope, OLD_ENV);
    }
    let entries = ledger.entries.lock();
    assert!(entries.len() <= MAX_UNKNOWN_ENVIRONMENT_WARNINGS);
}

#[test]
fn dx_hresult_names_map_the_d3d9_codes_and_fall_back_to_the_word() {
    for (hresult, name) in [
        (0x8876_017C, "D3DERR_OUTOFVIDEOMEMORY"),
        (0x8876_0868, "D3DERR_DEVICELOST"),
        (0x8876_0869, "D3DERR_DEVICENOTRESET"),
        (0x8876_086A, "D3DERR_NOTAVAILABLE"),
        (0x8876_086C, "D3DERR_INVALIDCALL"),
        (0x8007_000E, "E_OUTOFMEMORY"),
    ] {
        assert_eq!(dx_hresult_name(hresult), name);
    }
    // Unknown failure codes keep the raw word so a new driver error is still diagnosable.
    assert_eq!(dx_hresult_name(0xDEAD_BEEF), "0xDEADBEEF");
}

#[test]
fn dx_stage_codes_round_trip_and_unknown_is_bounded() {
    for (code, stage) in [
        (0, DxStage::Present),
        (1, DxStage::Reset),
        (2, DxStage::CreateTexture),
        (3, DxStage::CreateRenderTarget),
        (4, DxStage::CreateShader),
        (5, DxStage::Upload),
        (6, DxStage::ShaderCompile),
    ] {
        assert_eq!(DxStage::from_code(code), stage);
        assert_eq!(stage.code(), code as u8);
    }
    assert_eq!(DxStage::from_code(99), DxStage::Unknown);
    assert_eq!(DxStage::Unknown.as_str(), "unknown");
}

#[test]
fn dx_failure_line_names_hresult_stage_resource_and_102() {
    // Create stage: dimensions/format/pool identify the resource without a TGI guess.
    assert_eq!(
        dx_failure_line(0x8876_017C, DxStage::CreateRenderTarget, 4096, 4096, 21, 0),
        "region-load stage=dx outcome=fail hresult=0x8876017C reason=dx-resource-failure \
             stage=create-render-target resource=create-render-target:4096x4096:fmt21:pool0 \
             code=102 detail=\"D3DERR_OUTOFVIDEOMEMORY\""
    );
    assert_eq!(
        dx_failure_line(0x8007_000E, DxStage::CreateTexture, 8192, 1024, 22, 1),
        "region-load stage=dx outcome=fail hresult=0x8007000E reason=dx-resource-failure \
             stage=create-texture resource=create-texture:8192x1024:fmt22:pool1 \
             code=102 detail=\"E_OUTOFMEMORY\""
    );
    // Rust-only upload stage: `width` carries `side_meters`; the line names the side.
    assert_eq!(
        dx_failure_line(0x8876_0868, DxStage::Upload, 8192, 0, 0, 0),
        "region-load stage=dx outcome=fail hresult=0x88760868 reason=dx-resource-failure \
             stage=upload resource=upload:side=8192m code=102 detail=\"D3DERR_DEVICELOST\""
    );
    // Rust-only compile stage: `width` carries the source byte length and names the IAT site.
    assert_eq!(
        dx_failure_line(0x8876_086C, DxStage::ShaderCompile, 1548, 0, 0, 0),
        "region-load stage=dx outcome=fail hresult=0x8876086C reason=dx-resource-failure \
             stage=shader-compile resource=shader-compile:site=iat:src=1548B code=102 \
             detail=\"D3DERR_INVALIDCALL\""
    );
    // Missing resource arguments degrade to `n/a` / the site only, never a fake resource.
    assert!(
        dx_failure_line(0x8876_0868, DxStage::Upload, 0, 0, 0, 0)
            .contains("stage=upload resource=n/a code=102")
    );
    assert!(
        dx_failure_line(0x8876_0868, DxStage::ShaderCompile, 0, 0, 0, 0)
            .contains("stage=shader-compile resource=shader-compile:site=iat code=102")
    );
    // Present/reset/shader creates have no resource arguments: `n/a`, never a fabricated TGI.
    for (hresult, stage, detail) in [
        (0x8876_0868_u32, DxStage::Present, "D3DERR_DEVICELOST"),
        (0x8876_0869, DxStage::Reset, "D3DERR_DEVICENOTRESET"),
        (0x8876_086C, DxStage::CreateShader, "D3DERR_INVALIDCALL"),
    ] {
        let line = dx_failure_line(hresult, stage, 0, 0, 0, 0);
        assert!(line.starts_with(&format!(
            "region-load stage=dx outcome=fail hresult=0x{hresult:08X} \
                 reason=dx-resource-failure stage={} resource=n/a code=102 detail=\"{detail}\"",
            stage.as_str()
        )));
    }
    // Unknown HRESULT fallback keeps the word in `detail`.
    let unknown = dx_failure_line(0xDEAD_BEEF, DxStage::Present, 0, 0, 0, 0);
    assert!(unknown.contains("detail=\"0xDEADBEEF\""));
}

#[test]
fn dx_emit_is_failed_only_and_deduplicated_per_key() {
    // S_OK and positive/warning HRESULTs are not failures: never emitted.
    assert!(!emit_dx_failure(0, DxStage::Present, 0, 0, 0, 0));
    assert!(!emit_dx_failure(
        0x0000_0001,
        DxStage::CreateTexture,
        64,
        64,
        21,
        0
    ));
    // First failing HRESULT emits (the log sink is a no-op under cfg(test), the ledger runs).
    let failed = 0x8876_017C_u32 as i32;
    let emitted = emit_dx_failure(failed, DxStage::CreateRenderTarget, 4096, 4096, 21, 0);
    assert!(emitted, "first failure is admitted");
    // The per-frame Present repeat of the same failure is suppressed within the same load.
    assert!(!emit_dx_failure(
        failed,
        DxStage::CreateRenderTarget,
        4096,
        4096,
        21,
        0
    ));
    // A different stage or resource is a distinct key.
    assert!(emit_dx_failure(
        failed,
        DxStage::CreateTexture,
        64,
        64,
        21,
        0
    ));
    // The Rust-only upload/compile stages use the same FAILED-only ledger.
    assert!(emit_dx_failure(failed, DxStage::Upload, 8192, 0, 0, 0));
    assert!(!emit_dx_failure(failed, DxStage::Upload, 8192, 0, 0, 0));
    assert!(emit_dx_failure(
        failed,
        DxStage::ShaderCompile,
        1548,
        0,
        0,
        0
    ));
    assert!(!emit_dx_failure(
        failed,
        DxStage::ShaderCompile,
        1548,
        0,
        0,
        0
    ));
}

#[test]
fn dx_failure_ledger_is_bounded_and_distinguishes_stage_hresult_and_resource() {
    let ledger = DxFailureLedger::new();
    assert!(ledger.take(5, DxStage::Present, 0x8876_0868, 0, 0, 0, 0));
    assert!(!ledger.take(5, DxStage::Present, 0x8876_0868, 0, 0, 0, 0));
    assert!(ledger.take(6, DxStage::Present, 0x8876_0868, 0, 0, 0, 0));
    assert!(ledger.take(5, DxStage::Reset, 0x8876_0868, 0, 0, 0, 0));
    assert!(ledger.take(5, DxStage::Present, 0x8876_0869, 0, 0, 0, 0));
    assert!(ledger.take(5, DxStage::CreateTexture, 0x8876_017C, 4096, 4096, 21, 0));
    assert!(ledger.take(5, DxStage::CreateTexture, 0x8876_017C, 2048, 2048, 21, 0));
    // Upload dedupes by side (`width`) and compile by source length (`width`).
    assert!(ledger.take(5, DxStage::Upload, 0x8876_0868, 8192, 0, 0, 0));
    assert!(!ledger.take(5, DxStage::Upload, 0x8876_0868, 8192, 0, 0, 0));
    assert!(ledger.take(5, DxStage::Upload, 0x8876_0868, 4096, 0, 0, 0));
    assert!(ledger.take(5, DxStage::ShaderCompile, 0x8876_086C, 1548, 0, 0, 0));
    assert!(!ledger.take(5, DxStage::ShaderCompile, 0x8876_086C, 1548, 0, 0, 0));
    assert!(ledger.take(5, DxStage::ShaderCompile, 0x8876_086C, 2048, 0, 0, 0));
    for index in 0..(MAX_DX_FAILURE_RECORDS as u32 * 2) {
        ledger.take(
            100 + u64::from(index),
            DxStage::Present,
            0x8876_0868,
            index,
            0,
            0,
            0,
        );
    }
    let entries = ledger.entries.lock();
    assert!(entries.len() <= MAX_DX_FAILURE_RECORDS);
}

fn diag_entry(
    kind: &'static str,
    reason: &'static str,
    stage: &'static str,
    line: &str,
) -> LoadDiagnosticEntry {
    LoadDiagnosticEntry {
        kind,
        reason,
        stage,
        region_id: Some(22),
        city_uid: Some(1026),
        environment: Some("0xBF054698".to_string()),
        code: "102".to_string(),
        resource: None,
        detail: Some("detail".to_string()),
        line: line.to_string(),
        sequence: 0,
    }
}

/// The bounded ring keeps the newest entries, assigns monotonic sequence ids, and serializes
/// the MCP contract fields with the same kind/reason/stage/code values as the log contract.
#[test]
fn diagnostic_ring_snapshot_is_bounded_and_serializes_contract_fields() {
    let mut ring = LoadDiagnosticRing::new(3);
    for index in 0..5 {
        let line = load_result_line(102, Some(22), Some(1025 + index));
        let city = 1025 + index;
        ring.record(LoadDiagnosticEntry {
            city_uid: Some(city),
            ..diag_entry(
                "load-result",
                UNATTRIBUTED_FAILURE_REASON,
                "load-result",
                &line,
            )
        });
    }
    let snapshot = ring.snapshot_json();
    assert_eq!(snapshot["available"], true);
    assert_eq!(snapshot["capacity"], 3);
    assert_eq!(snapshot["count"], 3, "ring must evict the oldest entries");
    let entries = snapshot["entries"].as_array().expect("entries array");
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[0]["sequence"], 2, "oldest retained entry is #2");
    assert_eq!(entries[2]["sequence"], 4, "newest entry is #4");
    assert_eq!(entries[2]["kind"], "load-result");
    assert_eq!(entries[2]["reason"], UNATTRIBUTED_FAILURE_REASON);
    assert_eq!(entries[2]["stage"], "load-result");
    assert_eq!(entries[2]["regionId"], 22);
    assert_eq!(entries[2]["cityUid"], 1029);
    assert_eq!(entries[2]["environment"], "0xBF054698");
    assert_eq!(entries[2]["code"], "102");
    assert_eq!(
        entries[2]["line"],
        load_result_line(102, Some(22), Some(1029)),
        "snapshot line must be the exact log-contract message"
    );
}

/// The JSON snapshot of a real diagnostic family (`dx-failure`) keeps the same wording and
/// structured tokens as the log line and never emits more than the bounded capacity.
#[test]
fn diagnostic_ring_snapshot_carries_dx_stage_resource_code_and_detail() {
    let mut ring = LoadDiagnosticRing::new(MAX_LOAD_DIAGNOSTICS);
    for _ in 0..(MAX_LOAD_DIAGNOSTICS + 7) {
        ring.record(LoadDiagnosticEntry {
            region_id: None,
            city_uid: None,
            environment: None,
            code: "0x88760868".to_string(),
            resource: Some(dx_resource_label(DxStage::CreateTexture, 4096, 4096, 21, 0)),
            detail: Some(dx_hresult_name(0x8876_0868)),
            ..diag_entry(
                "dx-failure",
                LoadFailureReason::DxResourceFailure.as_str(),
                DxStage::CreateTexture.as_str(),
                &dx_failure_line(0x8876_0868, DxStage::CreateTexture, 4096, 4096, 21, 0),
            )
        });
    }
    let snapshot = ring.snapshot_json();
    assert_eq!(snapshot["capacity"], MAX_LOAD_DIAGNOSTICS);
    assert_eq!(snapshot["count"], MAX_LOAD_DIAGNOSTICS);
    assert!(
        snapshot["entries"]
            .as_array()
            .is_some_and(|entries| entries.len() <= MAX_LOAD_DIAGNOSTICS)
    );
    let newest = snapshot["entries"]
        .as_array()
        .and_then(|entries| entries.last())
        .expect("newest entry");
    assert_eq!(newest["kind"], "dx-failure");
    assert_eq!(
        newest["reason"],
        LoadFailureReason::DxResourceFailure.as_str()
    );
    assert_eq!(newest["stage"], "create-texture");
    assert_eq!(newest["code"], "0x88760868");
    assert!(
        newest["resource"]
            .as_str()
            .unwrap_or_default()
            .contains("create-texture:4096x4096")
    );
    assert_eq!(newest["detail"], dx_hresult_name(0x8876_0868));
    assert!(
        newest["line"]
            .as_str()
            .unwrap_or_default()
            .contains("stage=dx")
    );
    let serialized = snapshot.to_string();
    assert!(
        serialized.len() < 64 * 1024,
        "bounded snapshot stays < 64 KiB: {} bytes",
        serialized.len()
    );
}

/// The crash guard refuses only an unregistered environment whose saved state is custom-sized
/// retail-sized/map-less/registered/absent environments
/// keep the existing retail fallback.
#[test]
fn unknown_custom_state_guard_refuses_only_custom_size_unknown_environments() {
    assert_eq!(
        unknown_custom_state_side(0xE11F_2425, false, Some(512)),
        Some(512),
        "exact live 8 km case: unknown 0xE11F2425 + 512x512 state"
    );
    assert_eq!(
        unknown_custom_state_side(0xE11F_2425, false, Some(1024)),
        Some(1024)
    );
    assert_eq!(
        unknown_custom_state_side(0xE11F_2425, false, Some(128)),
        None
    );
    assert_eq!(unknown_custom_state_side(0xE11F_2425, false, None), None);
    assert_eq!(
        unknown_custom_state_side(0xE11F_2425, true, Some(512)),
        None
    );
    assert_eq!(unknown_custom_state_side(0, false, Some(512)), None);
}

/// The refusal record, ring entry, pending override and forced load-result all agree on the
/// exact live identities and never turn a retail/map-less state into a refusal.
#[test]
fn refused_custom_state_records_ring_pending_and_forced_failure_result() {
    let _guard = PENDING_TEST_LOCK.lock();
    clear_pending_load_causes();
    let refusal = refuse_unknown_custom_state(
        0xE11F_2425,
        512,
        Some(42),
        Some(1030),
        &[u64::from(CUSTOM_ENV)],
    );
    let line = refusal.line();
    for needle in [
        "stage=state-header",
        "outcome=refuse",
        "code=102",
        "reason=unknown-state-environment",
        "env=0xE11F2425",
        "state_side=512",
        "retail_side=128",
        "ids=region=42 city=1030",
        "retail fallback refused",
    ] {
        assert!(line.contains(needle), "missing {needle} in {line}");
    }
    assert_eq!(
        load_result_for_refusal(0, Some(&refusal)),
        LOAD_REFUSED_RESULT_CODE
    );
    assert_eq!(load_result_for_refusal(1, Some(&refusal)), 1);
    assert_eq!(load_result_for_refusal(0, None), 0);
    assert_eq!(pending_load_refusal(), Some(refusal));
    let cause = pending_load_cause().expect("refusal stores a pending failure cause");
    assert_eq!(cause.reason, LoadFailureReason::UnknownStateEnvironment);
    assert_eq!(cause.environment, Some(0xE11F_2425));
    assert_eq!(cause.state_side, Some(512));
    assert_eq!(cause.retail_side, Some(128));
    assert_eq!(cause.registered, vec![u64::from(CUSTOM_ENV)]);
    assert_eq!(cause.detail, REFUSED_CUSTOM_STATE_DETAIL);
    let snapshot = load_diagnostics_snapshot();
    let recorded = snapshot["entries"]
        .as_array()
        .expect("ring entries")
        .iter()
        .find(|entry| entry["line"] == line)
        .expect("refusal recorded in the bounded ring");
    assert_eq!(recorded["kind"], "state-header");
    assert_eq!(recorded["reason"], "unknown-state-environment");
    assert_eq!(recorded["code"], "102");
    assert_eq!(recorded["regionId"], 42);
    assert_eq!(recorded["cityUid"], 1030);
    assert_eq!(recorded["environment"], "0xE11F2425");
    assert!(recorded["detail"].as_str().is_some_and(
        |detail| detail.contains("state_side=512") && detail.contains("retail_side=128")
    ));
    clear_pending_load_causes();
    assert_eq!(pending_load_refusal(), None);
    assert_eq!(pending_load_cause(), None);
}

/// The forced `result=1` emitted for a refused custom-size state names the refusal cause on its
/// `load-result` line and ring entry (references at least what the refusal itself named), and
/// consumes the pending refusal so the next load starts clean.
#[test]
fn refused_custom_state_forced_load_result_names_the_cause() {
    let _guard = PENDING_TEST_LOCK.lock();
    clear_pending_load_causes();
    refuse_unknown_custom_state(
        0xE11F_2425,
        512,
        Some(4245),
        Some(1031),
        &[u64::from(0x534D_0000_u32)],
    );
    let pending = pending_load_refusal().expect("pending refusal");
    let forwarded = load_result_for_refusal(0, Some(&pending));
    assert_eq!(forwarded, LOAD_REFUSED_RESULT_CODE);
    assert!(emit_load_result_line(
        forwarded,
        pending.region_id,
        pending.city_uid
    ));
    let snapshot = load_diagnostics_snapshot();
    let recorded = snapshot["entries"]
        .as_array()
        .expect("ring entries")
        .iter()
        .find(|entry| entry["kind"] == "load-result" && entry["regionId"] == 4245)
        .expect("forced load-result entry in the ring");
    let line = recorded["line"].as_str().expect("line");
    assert!(
        line.starts_with(
            "region-load stage=load-result outcome=failed result=1 message_id=10014 \
                 code=102 reason=unknown-state-environment env=0xE11F2425 state_side=512 \
                 retail_side=128 registered=0x534D0000 ids=region=4245 city=1031 detail=\""
        ),
        "{line}"
    );
    assert_eq!(recorded["reason"], "unknown-state-environment");
    assert_eq!(recorded["environment"], "0xE11F2425");
    assert_eq!(recorded["code"], "102");
    assert_eq!(recorded["detail"], REFUSED_CUSTOM_STATE_DETAIL);
    assert_eq!(
        pending_load_refusal(),
        None,
        "the refusal is consumed by the recorded result"
    );
    assert_eq!(pending_load_cause(), None);
    clear_pending_load_causes();
}

/// A failed `load-result` publishes a bounded, concrete alert (reason,
/// code, hint, optional refusal detail and ids) that reaches `ModsUiSnapshot.loadFailure`; a
/// successful load clears it so Vanilla/retail stays quiet, and add-failed names its own
/// result/message id.
#[test]
fn failed_load_result_publishes_a_concrete_alert_for_the_mods_ui_snapshot() {
    use crate::runtime::IntegratedSimoderRuntime;

    let _guard = PENDING_TEST_LOCK.lock();
    clear_pending_load_causes();

    // Pure builder: success never alerts; add-failed names its result; unattributed names the
    // observed condition; a named cause carries reason/hint/env and the refusal detail.
    assert!(load_failure_alert(0, Some(8), Some(1026), None).is_none());
    let add_failed = load_failure_alert(3, Some(8), None, None).expect("add-failed alert");
    assert_eq!(add_failed.reason, "add-failed");
    assert_eq!(add_failed.code, "result=3");
    assert_eq!(add_failed.message_id, MESSAGE_CITY_LOAD_ADD_FAILED);
    assert_eq!(add_failed.hint, ADD_FAILED_HINT);
    assert_eq!((add_failed.region_id, add_failed.city_uid), (Some(8), None));
    let unattributed = load_failure_alert(2, None, None, None).expect("unattributed alert");
    assert_eq!(unattributed.reason, UNATTRIBUTED_FAILURE_REASON);
    assert_eq!(unattributed.code, "102");
    assert_eq!(unattributed.message_id, MESSAGE_CITY_LOAD_FAILED);
    assert_eq!(unattributed.hint, UNATTRIBUTED_FAILURE_HINT);
    assert_eq!(unattributed.detail, None);
    let refusal_cause = PendingLoadCause {
        reason: LoadFailureReason::UnknownStateEnvironment,
        environment: Some(OLD_ENV),
        registered: vec![u64::from(CUSTOM_ENV)],
        state_side: Some(512),
        retail_side: Some(128),
        detail: REFUSED_CUSTOM_STATE_DETAIL,
    };
    let refusal =
        load_failure_alert(1, Some(42), Some(1030), Some(&refusal_cause)).expect("refusal alert");
    assert_eq!(refusal.reason, "unknown-state-environment");
    assert_eq!(refusal.code, "102");
    assert_eq!(refusal.message_id, MESSAGE_CITY_LOAD_FAILED);
    assert_eq!(
        refusal.hint,
        LoadFailureReason::UnknownStateEnvironment.hint()
    );
    assert_eq!(refusal.detail.as_deref(), Some(REFUSED_CUSTOM_STATE_DETAIL));
    assert_eq!(refusal.environment, Some(format!("0x{OLD_ENV:08X}")));
    assert_eq!(
        (refusal.region_id, refusal.city_uid),
        (Some(42), Some(1030))
    );

    // End-to-end through the shipped emit path into the snapshot consumed by Base.
    let runtime = IntegratedSimoderRuntime::new();
    set_pending_load_cause(
        state_header_failure_cause(OLD_ENV, false, &[u64::from(CUSTOM_ENV)])
            .expect("unknown env cause"),
    );
    assert!(emit_load_result_line(1, Some(4246), Some(1032)));
    let snapshot = runtime.mods_ui_snapshot();
    let alert = snapshot
        .load_failure
        .clone()
        .expect("snapshot carries the failed-load alert");
    assert_eq!(alert.reason, "unknown-state-environment");
    assert_eq!(alert.code, "102");
    assert_eq!(alert.message_id, MESSAGE_CITY_LOAD_FAILED);
    assert_eq!(
        alert.hint,
        LoadFailureReason::UnknownStateEnvironment.hint()
    );
    assert_eq!(
        alert.detail, None,
        "the state-header cause's detail equals its hint"
    );
    assert_eq!(alert.region_id, Some(4246));
    assert_eq!(alert.city_uid, Some(1032));
    assert!(alert.sequence >= 1);
    let json = serde_json::to_value(&snapshot).expect("snapshot json");
    assert_eq!(json["loadFailure"]["reason"], "unknown-state-environment");
    assert_eq!(json["loadFailure"]["code"], "102");
    assert_eq!(json["loadFailure"]["messageId"], MESSAGE_CITY_LOAD_FAILED);
    assert_eq!(
        json["loadFailure"]["hint"],
        LoadFailureReason::UnknownStateEnvironment.hint()
    );
    assert_eq!(json["loadFailure"]["regionId"], 4246);

    // Add-failed result publishes its own concrete alert.
    assert!(emit_load_result_line(3, Some(4247), None));
    let add = runtime
        .mods_ui_snapshot()
        .load_failure
        .expect("add-failed alert");
    assert_eq!(add.reason, "add-failed");
    assert_eq!(add.code, "result=3");
    assert_eq!(add.message_id, MESSAGE_CITY_LOAD_ADD_FAILED);
    assert_eq!(add.region_id, Some(4247));

    // A successful load clears the alert, so Vanilla/retail (and recovery) stay quiet.
    assert!(emit_load_result_line(0, Some(4248), Some(1033)));
    assert_eq!(runtime.mods_ui_snapshot().load_failure, None);
    assert_eq!(
        serde_json::to_value(runtime.mods_ui_snapshot()).unwrap()["loadFailure"],
        serde_json::Value::Null
    );
    clear_pending_load_causes();
}
