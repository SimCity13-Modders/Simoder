//! The city-scoped join: only the saves of the city the player enters.
//!
//! Real multi-city regions store one environment per city, so the region-wide scan reports
//! [`SaveEnvironmentOutcome::Ambiguous`] there. The city slot the UI reports is what makes the join
//! unambiguous (`MiamiCenter/Simoder#52`).

use std::fs;

use super::support::{
    ENVIRONMENT_A, ENVIRONMENT_B, REGION, gzip, state_payload, state_payload_with_skills,
    write_save,
};
use crate::region_engine::save_environments::{
    MAX_SAVE_FILES, SaveEnvironmentOutcome, SaveScanError, ScanLimit, scan_city_environments,
    scan_region_environments,
};
use tempfile::TempDir;

/// The region 8 shape: several saved cities whose environments differ.
fn two_cities_that_disagree(root: &std::path::Path) {
    write_save(
        root,
        1026,
        "state_file_1534_1730000000000.egb",
        &gzip(&state_payload(ENVIRONMENT_A, 0)),
    );
    write_save(
        root,
        1027,
        "state_file_1590_1730000900000.egb",
        &gzip(&state_payload(ENVIRONMENT_B, 0)),
    );
}

#[test]
fn a_city_is_read_even_when_other_cities_disagree() {
    let root = TempDir::new().expect("temporary save root");
    two_cities_that_disagree(root.path());

    // The region-wide fallback cannot choose between the two saved cities.
    let region = scan_region_environments(root.path(), REGION).expect("region scan succeeds");
    assert_eq!(
        region.outcome,
        SaveEnvironmentOutcome::Ambiguous {
            environments: vec![ENVIRONMENT_A, ENVIRONMENT_B],
        }
    );

    // The reported city slot selects exactly one of them.
    let first = scan_city_environments(root.path(), REGION, 1026).expect("city scan succeeds");
    assert_eq!(first.outcome, SaveEnvironmentOutcome::Single(ENVIRONMENT_A));
    assert!(first.failures.is_empty());
    let second = scan_city_environments(root.path(), REGION, 1027).expect("city scan succeeds");
    assert_eq!(second.outcome, SaveEnvironmentOutcome::Single(ENVIRONMENT_B));
    assert!(second.failures.is_empty());
}

#[test]
fn several_saves_of_one_city_that_agree_are_single() {
    let root = TempDir::new().expect("temporary save root");
    write_save(
        root.path(),
        1026,
        "state_file_1534_1730000000000.egb",
        &gzip(&state_payload(ENVIRONMENT_A, 0)),
    );
    write_save(
        root.path(),
        1026,
        "state_file_1700_1730005000000.egb",
        &gzip(&state_payload(ENVIRONMENT_A, 18)),
    );

    let scan = scan_city_environments(root.path(), REGION, 1026).expect("city scan succeeds");
    assert_eq!(scan.outcome, SaveEnvironmentOutcome::Single(ENVIRONMENT_A));
    assert!(scan.failures.is_empty());
    assert_eq!(scan.limit_reached, None);
}

#[test]
fn several_saves_of_one_city_that_disagree_are_ambiguous() {
    let root = TempDir::new().expect("temporary save root");
    write_save(
        root.path(),
        1026,
        "state_file_1534_1730000000000.egb",
        &gzip(&state_payload(ENVIRONMENT_A, 0)),
    );
    write_save(
        root.path(),
        1026,
        "state_file_1700_1730005000000.egb",
        &gzip(&state_payload(ENVIRONMENT_B, 0)),
    );

    let scan = scan_city_environments(root.path(), REGION, 1026).expect("city scan succeeds");
    assert_eq!(
        scan.outcome,
        SaveEnvironmentOutcome::Ambiguous {
            environments: vec![ENVIRONMENT_A, ENVIRONMENT_B],
        }
    );
    assert!(scan.failures.is_empty());
}

#[test]
fn only_the_reported_city_is_read() {
    let root = TempDir::new().expect("temporary save root");
    write_save(
        root.path(),
        1026,
        "state_file_1534_1730000000000.egb",
        &gzip(&state_payload_with_skills(
            ENVIRONMENT_A,
            0,
            &[1, 0xDEAD_BEEF, 0x0F57_16BC],
        )),
    );
    write_save(
        root.path(),
        1027,
        "state_file_1590_1730000900000.egb",
        &gzip(&state_payload(ENVIRONMENT_B, 0)),
    );

    let scan = scan_city_environments(root.path(), REGION, 1026).expect("city scan succeeds");
    assert_eq!(scan.outcome, SaveEnvironmentOutcome::None);
    assert_eq!(scan.failures.len(), 1);
    assert_eq!(
        scan.failures[0].save,
        "1026/state_file_1534_1730000000000.egb"
    );
}

#[test]
fn a_city_without_saves_has_no_outcome() {
    let root = TempDir::new().expect("temporary save root");
    two_cities_that_disagree(root.path());

    // A claimed city that has not produced a save yet is absent, not ambiguous.
    let scan = scan_city_environments(root.path(), REGION, 1029).expect("city scan succeeds");
    assert_eq!(scan.outcome, SaveEnvironmentOutcome::None);
    assert!(scan.failures.is_empty());
    assert_eq!(scan.limit_reached, None);
}

#[test]
fn a_missing_region_has_no_outcome() {
    let root = TempDir::new().expect("temporary save root");
    let scan = scan_city_environments(root.path(), REGION, 1026).expect("city scan succeeds");
    assert_eq!(scan.outcome, SaveEnvironmentOutcome::None);
    assert!(scan.failures.is_empty());
}

#[test]
fn a_city_path_that_is_not_a_directory_is_an_error() {
    let root = TempDir::new().expect("temporary save root");
    let region_dir = root.path().join(REGION.to_string());
    fs::create_dir_all(&region_dir).expect("create region directory");
    fs::write(region_dir.join("1026"), b"not a directory").expect("write file");

    let error = scan_city_environments(root.path(), REGION, 1026).expect_err("not a directory");
    assert_eq!(
        error,
        SaveScanError::UnreadableCity {
            region: REGION,
            city_uid: 1026,
            reason: "not a directory".to_string(),
        }
    );
}

#[test]
fn a_city_above_the_file_cap_is_reported_not_read() {
    let root = TempDir::new().expect("temporary save root");
    for index in 0..=MAX_SAVE_FILES {
        write_save(
            root.path(),
            1026,
            &format!("state_file_{index}_1730000000000.egb"),
            &gzip(&state_payload(ENVIRONMENT_A, 0)),
        );
    }

    let scan = scan_city_environments(root.path(), REGION, 1026).expect("city scan succeeds");
    assert_eq!(scan.outcome, SaveEnvironmentOutcome::Single(ENVIRONMENT_A));
    assert!(scan.failures.is_empty());
    assert_eq!(
        scan.limit_reached,
        Some(ScanLimit::SaveFiles {
            limit: MAX_SAVE_FILES,
        })
    );
}
