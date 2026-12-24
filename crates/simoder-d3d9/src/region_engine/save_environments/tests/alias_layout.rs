//! Layout resolution for a custom region's site-0 state.
//!
//! A freshly created region carries the package's retail `128 x 128` site-0 state while a saved
//! region state carries the active profile's `eco_side` maps. The adopter uses these decisions to
//! keep the fresh region instance retail (so the per-map cell-count check matches) and let the
//! city instance open the custom profile.

use std::time::{Duration, SystemTime};

use super::support::{
    ENVIRONMENT_B, REGION, gzip, set_modified, state_payload_with_map_side, write_state_file,
};
use crate::region_engine::load_diagnostics::{
    load_diagnostics_snapshot, unknown_saved_environment_warning, warn_unknown_saved_environment,
};
use crate::region_engine::save_environments::{
    AliasStateLayout, AliasStateSource, FRESH_REGION_STATE_WINDOW, SaveEnvironmentOutcome,
    SaveScope, alias_state_layout, alias_state_layout_for_alias_sharing,
    saved_city_states_for_environment,
};
use crate::region_engine::{CityDimensionProfile, RegionEnvironmentRegistry};
use tempfile::TempDir;

const ALIAS: u32 = 0x6BEC_5DFF;
const OTHER: u32 = ENVIRONMENT_B;

/// Write one region's site-0 state and return its path.
fn write_site_zero(
    root: &std::path::Path,
    region: u32,
    environment: u32,
    version: u32,
    addons: u32,
    map_side: Option<u32>,
    modified: SystemTime,
) -> std::path::PathBuf {
    let payload = state_payload_with_map_side(version, environment, addons, map_side);
    let path = write_state_file(
        root,
        region,
        0,
        "state_file_0_1797239804915.egb",
        &gzip(&payload),
    );
    set_modified(&path, modified);
    path
}

/// The crash-guard scan finds a custom-size city state (`512 x 512`, 8 km) for the exact live
/// unregistered environment `0xE11F2425` while keeping retail `128 x 128` states distinguishable,
/// and returns no evidence for a different environment.
#[test]
fn saved_city_state_scan_finds_custom_size_states_for_the_unknown_environment() {
    const LIVE_UNKNOWN: u32 = 0xE11F_2425;
    let temp = TempDir::new().expect("tempdir");
    write_state_file(
        temp.path(),
        REGION,
        1030,
        "state_file_0_1797239804915.egb",
        &gzip(&state_payload_with_map_side(
            20,
            LIVE_UNKNOWN,
            18,
            Some(512),
        )),
    );
    write_state_file(
        temp.path(),
        REGION,
        1031,
        "state_file_0_1797239804916.egb",
        &gzip(&state_payload_with_map_side(17, LIVE_UNKNOWN, 0, Some(128))),
    );
    let found = saved_city_states_for_environment(temp.path(), LIVE_UNKNOWN);
    assert_eq!(found.len(), 2, "{found:?}");
    let custom = found
        .iter()
        .find(|state| state.city == 1030)
        .expect("8 km state");
    assert_eq!(custom.region, REGION);
    assert_eq!(custom.environment, LIVE_UNKNOWN);
    assert_eq!(custom.first_map_side, Some(512));
    let retail = found
        .iter()
        .find(|state| state.city == 1031)
        .expect("2 km state");
    assert_eq!(retail.first_map_side, Some(128));
    assert!(
        saved_city_states_for_environment(temp.path(), 0x534D_0000).is_empty(),
        "no evidence for an unrelated environment"
    );
}

fn ring_save_scan_entries(environment_hex: &str) -> usize {
    load_diagnostics_snapshot()["entries"]
        .as_array()
        .expect("ring entries")
        .iter()
        .filter(|entry| entry["environment"] == environment_hex && entry["kind"] == "save-scan")
        .count()
}

fn registry_with_unrelated_profile() -> RegionEnvironmentRegistry {
    let registry = RegionEnvironmentRegistry::new();
    let profile = CityDimensionProfile::new(4096, 256, 512, 512, 2048).expect("valid profile");
    registry
        .register_profile("mod::warn-gating-test", 0x534D_0000, profile)
        .expect("register unrelated profile");
    registry
}

fn warn_scan(root: &std::path::Path, registry: &RegionEnvironmentRegistry, env: u32, city: u32) {
    warn_unknown_saved_environment(
        SaveScope::City {
            region_id: REGION,
            city_uid: city,
        },
        &SaveEnvironmentOutcome::Single(env),
        registry,
        root,
    );
}

/// False-positive WARN fix: a normal retail-size (`128`) state with an unregistered
/// environment falls back quietly (no save-scan WARN/ring entry); a map-less state is quiet too.
#[test]
fn retail_and_mapless_unknown_environments_are_quiet_in_save_scans() {
    const RETAIL_UNKNOWN: u32 = 0xB1AF_B935;
    const MAPLESS_UNKNOWN: u32 = 0xA1A1_0001;
    let registry = registry_with_unrelated_profile();
    assert!(
        unknown_saved_environment_warning(
            &SaveScope::City {
                region_id: REGION,
                city_uid: 1026,
            },
            RETAIL_UNKNOWN,
            &registry.registered_environment_ids(),
        )
        .is_some(),
        "the raw warning builder still exists for custom-size states"
    );
    let temp = TempDir::new().expect("tempdir");
    write_state_file(
        temp.path(),
        REGION,
        1026,
        "state_file_0_1797239804915.egb",
        &gzip(&state_payload_with_map_side(
            20,
            RETAIL_UNKNOWN,
            18,
            Some(128),
        )),
    );
    write_state_file(
        temp.path(),
        REGION,
        1027,
        "state_file_0_1797239804916.egb",
        &gzip(&state_payload_with_map_side(20, MAPLESS_UNKNOWN, 18, None)),
    );
    warn_scan(temp.path(), &registry, RETAIL_UNKNOWN, 1026);
    warn_scan(temp.path(), &registry, MAPLESS_UNKNOWN, 1027);
    assert_eq!(
        ring_save_scan_entries("0xB1AFB935"),
        0,
        "retail-size unknown environment must not WARN or enter the ring"
    );
    assert_eq!(
        ring_save_scan_entries("0xA1A10001"),
        0,
        "map-less unknown environment must not WARN or enter the ring"
    );
}

/// A custom-size (`512`, 8 km) state with an unregistered environment keeps the WARN + ring
/// diagnostic (the refusal path uses the dedicated `outcome=refuse` state-header record); a
/// registered environment never warns.
#[test]
fn custom_size_unknown_environment_warns_and_registered_environment_is_unaffected() {
    const CUSTOM_UNKNOWN: u32 = 0xE11F_2425;
    const REGISTERED: u32 = 0x0BAD_F00D;
    let registry = registry_with_unrelated_profile();
    let profile = CityDimensionProfile::new(8192, 512, 1024, 512, 4096).expect("valid profile");
    registry
        .register_profile(
            "mod::warn-gating-registered",
            u64::from(REGISTERED),
            profile,
        )
        .expect("register environment");
    let temp = TempDir::new().expect("tempdir");
    write_state_file(
        temp.path(),
        REGION,
        1030,
        "state_file_0_1797239804915.egb",
        &gzip(&state_payload_with_map_side(
            20,
            CUSTOM_UNKNOWN,
            18,
            Some(512),
        )),
    );
    write_state_file(
        temp.path(),
        REGION,
        1031,
        "state_file_0_1797239804916.egb",
        &gzip(&state_payload_with_map_side(20, REGISTERED, 18, Some(512))),
    );
    warn_scan(temp.path(), &registry, CUSTOM_UNKNOWN, 1030);
    warn_scan(temp.path(), &registry, REGISTERED, 1031);
    assert!(
        ring_save_scan_entries("0xE11F2425") >= 1,
        "custom-size unknown environment must WARN and enter the ring"
    );
    let snapshot = load_diagnostics_snapshot();
    let recorded = snapshot["entries"]
        .as_array()
        .expect("ring entries")
        .iter()
        .find(|entry| entry["environment"] == "0xE11F2425" && entry["kind"] == "save-scan")
        .expect("save-scan refusal entry");
    assert_eq!(recorded["reason"], "unknown-save-environment");
    assert_eq!(recorded["code"], "102");
    assert_eq!(recorded["regionId"], REGION);
    assert_eq!(recorded["cityUid"], 1030);
    assert!(
        recorded["line"]
            .as_str()
            .is_some_and(|line| line.contains("stage=save-scan outcome=warn code=102")),
        "{recorded}"
    );
    assert_eq!(
        ring_save_scan_entries("0x0BADF00D"),
        0,
        "registered environment must not warn"
    );
    assert!(
        unknown_saved_environment_warning(
            &SaveScope::City {
                region_id: REGION,
                city_uid: 1031,
            },
            REGISTERED,
            &registry.registered_environment_ids(),
        )
        .is_none()
    );
}

#[test]
fn a_fresh_custom_region_state_keeps_the_region_instance_retail() {
    let root = TempDir::new().expect("temporary save root");
    let now = SystemTime::now();
    // A stale UI active-region id names the older saved region while the new region's bootstrap
    // file was just written; the fresh bootstrap must win.
    write_site_zero(
        root.path(),
        25,
        ALIAS,
        20,
        18,
        Some(512),
        now - Duration::from_secs(120),
    );
    write_site_zero(
        root.path(),
        39,
        ALIAS,
        17,
        0,
        Some(128),
        now - Duration::from_secs(2),
    );

    let decision = alias_state_layout(Some(root.path()), ALIAS, Some(25), now);
    assert_eq!(decision.layout, AliasStateLayout::Bootstrap);
    assert_eq!(decision.observed_side, Some(128));
    assert_eq!(decision.source, AliasStateSource::FreshRegionState);
    assert_eq!(decision.active_region, Some(25));

    let without_active = alias_state_layout(Some(root.path()), ALIAS, None, now);
    assert_eq!(without_active.layout, AliasStateLayout::Bootstrap);
    assert_eq!(without_active.source, AliasStateSource::FreshRegionState);
}

#[test]
fn a_saved_region_state_uses_the_profile_dimensions() {
    let root = TempDir::new().expect("temporary save root");
    let now = SystemTime::now();
    write_site_zero(
        root.path(),
        25,
        ALIAS,
        20,
        18,
        Some(512),
        now - Duration::from_secs(120),
    );

    let active = alias_state_layout(Some(root.path()), ALIAS, Some(25), now);
    assert_eq!(active.layout, AliasStateLayout::Profile);
    assert_eq!(active.observed_side, Some(512));
    assert_eq!(active.source, AliasStateSource::ActiveRegionState);

    let fallback = alias_state_layout(Some(root.path()), ALIAS, None, now);
    assert_eq!(fallback.layout, AliasStateLayout::Profile);
    assert_eq!(fallback.source, AliasStateSource::NewestRegionState);
    assert_eq!(fallback.observed_side, Some(512));
}

#[test]
fn a_shared_alias_state_keeps_the_retail_layout_but_reports_its_observed_side() {
    let root = TempDir::new().expect("temporary save root");
    let now = SystemTime::now();
    write_site_zero(
        root.path(),
        25,
        ALIAS,
        20,
        18,
        Some(512),
        now - Duration::from_secs(120),
    );
    let decision =
        alias_state_layout_for_alias_sharing(Some(root.path()), ALIAS, Some(25), true, now);
    assert_eq!(decision.layout, AliasStateLayout::SharedRetail);
    assert_eq!(decision.layout.as_str(), "shared-retail");
    assert_eq!(decision.observed_side, Some(512));
    assert_eq!(decision.source, AliasStateSource::ActiveRegionState);
    assert_eq!(
        alias_state_layout(Some(root.path()), ALIAS, Some(25), now).layout,
        AliasStateLayout::Profile,
        "a unique legacy alias keeps the profile layout"
    );
}

#[test]
fn an_old_fresh_region_state_does_not_override_the_active_saved_region() {
    let root = TempDir::new().expect("temporary save root");
    let now = SystemTime::now();
    let saved = now - Duration::from_secs(120);
    let old_fresh = now - FRESH_REGION_STATE_WINDOW - Duration::from_secs(5);
    write_site_zero(root.path(), 25, ALIAS, 20, 18, Some(512), saved);
    write_site_zero(root.path(), 39, ALIAS, 17, 0, Some(128), old_fresh);

    let decision = alias_state_layout(Some(root.path()), ALIAS, Some(25), now);
    assert_eq!(
        decision.layout,
        AliasStateLayout::Profile,
        "a fresh create that failed long ago must not keep region 25 retail"
    );
    assert_eq!(decision.source, AliasStateSource::ActiveRegionState);
    assert_eq!(decision.observed_side, Some(512));
}

#[test]
fn the_freshness_window_boundary_is_bounded() {
    let root = TempDir::new().expect("temporary save root");
    let now = SystemTime::now();
    write_site_zero(
        root.path(),
        39,
        ALIAS,
        17,
        0,
        Some(128),
        now - FRESH_REGION_STATE_WINDOW + Duration::from_secs(1),
    );
    assert_eq!(
        alias_state_layout(Some(root.path()), ALIAS, None, now).source,
        AliasStateSource::FreshRegionState
    );

    write_site_zero(
        root.path(),
        39,
        ALIAS,
        17,
        0,
        Some(128),
        now - FRESH_REGION_STATE_WINDOW - Duration::from_secs(1),
    );
    assert_eq!(
        alias_state_layout(Some(root.path()), ALIAS, None, now).source,
        AliasStateSource::NewestRegionState
    );
}

#[test]
fn an_active_region_without_a_saved_site_state_uses_the_template_bootstrap() {
    let root = TempDir::new().expect("temporary save root");
    let now = SystemTime::now();
    write_site_zero(
        root.path(),
        25,
        ALIAS,
        20,
        18,
        Some(512),
        now - Duration::from_secs(120),
    );
    // Region 35 has no `<region>/0` state at all: the game reads the package bootstrap.
    let decision = alias_state_layout(Some(root.path()), ALIAS, Some(35), now);
    assert_eq!(decision.layout, AliasStateLayout::Bootstrap);
    assert_eq!(decision.observed_side, None);
    assert_eq!(decision.source, AliasStateSource::ActiveRegionNoState);
}

#[test]
fn a_map_less_or_missing_alias_state_stays_retail() {
    let root = TempDir::new().expect("temporary save root");
    let now = SystemTime::now();
    write_site_zero(
        root.path(),
        25,
        ALIAS,
        20,
        18,
        None,
        now - Duration::from_secs(120),
    );
    let active = alias_state_layout(Some(root.path()), ALIAS, Some(25), now);
    assert_eq!(active.layout, AliasStateLayout::Bootstrap);
    assert_eq!(active.source, AliasStateSource::ActiveRegionState);
    assert_eq!(active.observed_side, None);

    let empty = TempDir::new().expect("empty save root");
    let none = alias_state_layout(Some(empty.path()), ALIAS, Some(39), now);
    assert_eq!(none.layout, AliasStateLayout::Bootstrap);
    assert_eq!(none.source, AliasStateSource::ActiveRegionNoState);
}

#[test]
fn another_environment_state_does_not_stand_in_for_the_alias_state() {
    let root = TempDir::new().expect("temporary save root");
    let now = SystemTime::now();
    write_site_zero(
        root.path(),
        25,
        OTHER,
        20,
        18,
        Some(512),
        now - Duration::from_secs(120),
    );
    let active = alias_state_layout(Some(root.path()), ALIAS, Some(25), now);
    assert_eq!(active.layout, AliasStateLayout::Bootstrap);
    assert_eq!(active.source, AliasStateSource::ActiveRegionNoState);

    let no_active = alias_state_layout(Some(root.path()), ALIAS, None, now);
    assert_eq!(no_active.layout, AliasStateLayout::Bootstrap);
    assert_eq!(no_active.source, AliasStateSource::NoRegionState);
}

#[test]
fn an_unresolved_save_root_keeps_the_existing_alias_behavior() {
    let now = SystemTime::now();
    let missing = alias_state_layout(None, ALIAS, Some(25), now);
    assert_eq!(missing.layout, AliasStateLayout::Profile);
    assert_eq!(missing.source, AliasStateSource::Unresolved);

    let absent = TempDir::new().expect("temporary directory");
    let nonexistent = absent.path().join("not-a-save-root");
    let unresolved = alias_state_layout(Some(&nonexistent), ALIAS, None, now);
    assert_eq!(unresolved.layout, AliasStateLayout::Profile);
    assert_eq!(unresolved.source, AliasStateSource::Unresolved);
}

#[test]
fn the_newest_save_of_one_region_site_decides_its_layout() {
    let root = TempDir::new().expect("temporary save root");
    let now = SystemTime::now();
    let dir = root.path().join("25").join("0");
    std::fs::create_dir_all(&dir).expect("create site directory");
    let old_fresh = write_state_file(
        root.path(),
        25,
        0,
        "state_file_0_1797000000000.egb",
        &gzip(&state_payload_with_map_side(17, ALIAS, 0, Some(128))),
    );
    set_modified(&old_fresh, now - Duration::from_secs(300));
    let saved = write_state_file(
        root.path(),
        25,
        0,
        "state_file_1470_1797239780806.egb",
        &gzip(&state_payload_with_map_side(20, ALIAS, 18, Some(512))),
    );
    set_modified(&saved, now - Duration::from_secs(30));

    let decision = alias_state_layout(Some(root.path()), ALIAS, Some(25), now);
    assert_eq!(decision.layout, AliasStateLayout::Profile);
    assert_eq!(decision.observed_side, Some(512));
}
