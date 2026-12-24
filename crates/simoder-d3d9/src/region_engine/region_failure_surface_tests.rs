#![forbid(unsafe_code)]

//! Region-failure attribution in the loader report and the Mods UI
//! snapshot. Unit tests for the failure-state contract; no game/session required.

use std::fs;

use crate::region_engine::{
    EnrolledModDirectory, RegionDeclarationFailure, load_and_apply_region_declarations,
};

fn write(root: &std::path::Path, relative: &str, bytes: &[u8]) {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, bytes).unwrap();
}

#[test]
fn loader_report_attributes_legacy_and_schema4_region_failures_without_breaking_the_pass() {
    let root = tempfile::tempdir().unwrap();
    let state_dir = root.path().join("simoder");
    fs::create_dir_all(&state_dir).unwrap();

    // Legacy mod with a corrupt region.toon: rejected with a named record.
    let legacy = root.path().join("legacy-broken");
    write(
        &legacy,
        "mod.toml",
        b"schemaVersion = 2\ncontract = \"simoder.authoring\"\n",
    );
    write(
        &legacy,
        "region.toon",
        b"this is not a region declaration\n",
    );

    // Schema-4 mod with a malformed region manifest: the mod parses, its region is rejected with
    // the validator's stable rule id and the region name.
    let schema4 = root.path().join("schema4-broken");
    write(
        &schema4,
        "mod.toml",
        b"schemaVersion = 4\ncontract = \"simoder.region\"\n\n[[regions]]\nname = \"bad\"\n",
    );
    write(
        &schema4,
        "regions/bad/region.toml",
        b"name = \"bad\"\nwidthMeters = 8192\n",
    );

    let mods = vec![
        EnrolledModDirectory::new("legacy-broken", legacy),
        EnrolledModDirectory::new("schema4-broken", schema4),
    ];
    let logs = simoder_core::DiagnosticLogPipeline::new();
    let report = load_and_apply_region_declarations(
        &mods,
        &state_dir,
        crate::region_engine::global_region_registry(),
        &logs,
        1_700_000_000_000,
    );
    assert!(report.applied().is_empty());
    let failures = report.failures();
    let legacy_failure = failures
        .iter()
        .find(|failure| failure.mod_id() == "legacy-broken")
        .unwrap_or_else(|| panic!("legacy failure missing: {failures:?}"));
    assert_eq!(legacy_failure.rule(), "region-declaration");
    assert!(legacy_failure.region().is_none());
    assert!(legacy_failure.reason().contains("[region-declaration]"));
    let schema4_failure = failures
        .iter()
        .find(|failure| failure.mod_id() == "schema4-broken")
        .unwrap_or_else(|| panic!("schema-4 failure missing: {failures:?}"));
    assert_eq!(schema4_failure.region(), Some("bad"));
    assert_eq!(schema4_failure.rule(), "invalid-manifest");
    assert!(!schema4_failure.message().is_empty());
    assert!(schema4_failure.reason().contains("bad"));
    // One record per failing mod; nothing else is attributed.
    assert_eq!(failures.len(), 2);
}

#[test]
fn ui_failure_records_are_bounded_and_attach_only_to_the_failing_mod() {
    use crate::runtime::{
        AuthoringModUiRecord, MAX_REGION_FAILURE_REASON_CHARS, attach_region_failures,
        bound_region_failure_reason, region_ui_failures,
    };
    let long = "ą".repeat(MAX_REGION_FAILURE_REASON_CHARS * 2);
    let failures = vec![
        RegionDeclarationFailure::new("mod-a", Some("region-a"), "bad-raster-class", &long),
        RegionDeclarationFailure::new("mod-c", None, "region-declaration", "not applied"),
    ];
    let ui = region_ui_failures(&failures);
    assert_eq!(ui.len(), 2);
    assert_eq!(ui[0].mod_id, "mod-a");
    assert_eq!(ui[0].region.as_deref(), Some("region-a"));
    assert_eq!(ui[0].rule, "bad-raster-class");
    assert!(ui[0].reason.chars().count() <= MAX_REGION_FAILURE_REASON_CHARS);
    assert!(
        ui[0]
            .reason
            .contains("[bad-raster-class] region 'region-a':")
    );
    assert_eq!(ui[1].reason, "[region-declaration] not applied");
    assert_eq!(
        bound_region_failure_reason("short reason"),
        "short reason",
        "short reasons are kept verbatim"
    );

    let record = |id: &str, state: &str| AuthoringModUiRecord {
        id: id.to_string(),
        name: id.to_string(),
        version: "1.0.0".to_string(),
        author: "test".to_string(),
        state: state.to_string(),
        can_enable: false,
        can_disable: true,
        diagnostic: None,
        region_failure: None,
    };
    let mut mods = vec![record("mod-a", "active"), record("mod-b", "active")];
    attach_region_failures(&mut mods, &ui);
    assert!(
        mods[0]
            .region_failure
            .as_deref()
            .unwrap()
            .starts_with("[bad-raster-class]")
    );
    assert_eq!(
        mods[1].region_failure, None,
        "an unrelated mod stays unaffected"
    );
    // Serialization contract consumed by `Simoder-Base` (`mods-ui.luau`).
    let json = serde_json::to_value(&ui).unwrap();
    assert_eq!(json[0]["modId"], "mod-a");
    assert_eq!(json[0]["region"], "region-a");
    assert_eq!(json[0]["rule"], "bad-raster-class");
    assert!(json[0]["reason"].is_string());
}

#[test]
fn mods_ui_snapshot_publishes_region_failures_for_authoring_and_non_authoring_mods() {
    let runtime = crate::runtime::IntegratedSimoderRuntime::new();
    // No ModManager in this unit runtime: authoringMods is empty, so the top-level list is what
    // the Mods UI renders for schema-4-only region mods (which have no authoring script record).
    let failures = vec![
        RegionDeclarationFailure::new(
            "schema4-only",
            Some("region-a"),
            "invalid-manifest",
            "regions/region-a/region.toml: missing field `widthMeters`",
        ),
        RegionDeclarationFailure::new(
            "legacy-only",
            Some("region-b"),
            "environment",
            "city environment 3776914469 (0xE11F2425) is already driven by region 'other' of mod 'other-mod'",
        ),
    ];
    runtime.record_region_declaration_failures(&failures);
    let snapshot = runtime.mods_ui_snapshot();
    assert_eq!(snapshot.region_failures.len(), 2);
    assert_eq!(snapshot.region_failures[0].mod_id, "schema4-only");
    assert_eq!(
        snapshot.region_failures[0].region.as_deref(),
        Some("region-a")
    );
    assert_eq!(snapshot.region_failures[0].rule, "invalid-manifest");
    assert!(
        snapshot.region_failures[0]
            .reason
            .contains("[invalid-manifest] region 'region-a':")
    );
    assert_eq!(snapshot.region_failures[1].rule, "environment");

    let json = serde_json::to_value(&snapshot).unwrap();
    assert_eq!(json["regionFailures"][0]["modId"], "schema4-only");
    assert_eq!(json["regionFailures"][1]["rule"], "environment");
    assert!(json["authoringMods"].is_array());

    // A later clean pass clears the failures (a fixed mod no longer shows Failed).
    runtime.record_region_declaration_failures(&[]);
    let snapshot = runtime.mods_ui_snapshot();
    assert!(snapshot.region_failures.is_empty());
    assert_eq!(
        serde_json::to_value(&snapshot).unwrap()["regionFailures"],
        serde_json::json!([])
    );
}
