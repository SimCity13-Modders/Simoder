//! The region-wide fallback: what every saved city of one region agrees on.

use std::fs;

use super::support::{
    ENVIRONMENT_A, ENVIRONMENT_B, REGION, gzip, state_payload, state_payload_with_skills,
    write_save,
};
use crate::region_engine::save_environments::{
    MAX_SAVE_FILES, SaveEnvironmentOutcome, SaveFileError, ScanLimit, scan_region_environments,
};
use simoder_formats::region_city_state::CityStateError;
use tempfile::TempDir;

#[test]
fn one_save_yields_its_environment() {
    let root = TempDir::new().expect("temporary save root");
    write_save(
        root.path(),
        1026,
        "state_file_1534_1730000000000.egb",
        &gzip(&state_payload(ENVIRONMENT_A, 0)),
    );

    let scan = scan_region_environments(root.path(), REGION).expect("scan succeeds");
    assert_eq!(scan.outcome, SaveEnvironmentOutcome::Single(ENVIRONMENT_A));
    assert!(scan.failures.is_empty());
    assert_eq!(scan.limit_reached, None);
}

#[test]
fn several_saves_that_agree_are_single() {
    let root = TempDir::new().expect("temporary save root");
    write_save(
        root.path(),
        1026,
        "state_file_1534_1730000000000.egb",
        &gzip(&state_payload(ENVIRONMENT_A, 17)),
    );
    write_save(
        root.path(),
        1027,
        "state_file_1590_1730000900000.egb",
        &gzip(&state_payload(ENVIRONMENT_A, 0)),
    );

    let scan = scan_region_environments(root.path(), REGION).expect("scan succeeds");
    assert_eq!(scan.outcome, SaveEnvironmentOutcome::Single(ENVIRONMENT_A));
    assert!(scan.failures.is_empty());
}

#[test]
fn saves_that_disagree_are_ambiguous() {
    let root = TempDir::new().expect("temporary save root");
    write_save(
        root.path(),
        1026,
        "state_file_1534_1730000000000.egb",
        &gzip(&state_payload(ENVIRONMENT_A, 0)),
    );
    write_save(
        root.path(),
        1027,
        "state_file_1534_1730000000000.egb",
        &gzip(&state_payload(ENVIRONMENT_B, 0)),
    );

    let scan = scan_region_environments(root.path(), REGION).expect("scan succeeds");
    assert_eq!(
        scan.outcome,
        SaveEnvironmentOutcome::Ambiguous {
            environments: vec![ENVIRONMENT_A, ENVIRONMENT_B],
        }
    );
    assert!(scan.failures.is_empty());
}

#[test]
fn a_truncated_gzip_is_a_reported_failure() {
    let root = TempDir::new().expect("temporary save root");
    let mut bytes = gzip(&state_payload(ENVIRONMENT_A, 0));
    bytes.truncate(bytes.len() - 8);
    write_save(
        root.path(),
        1026,
        "state_file_1534_1730000000000.egb",
        &bytes,
    );

    let scan = scan_region_environments(root.path(), REGION).expect("scan succeeds");
    assert_eq!(scan.outcome, SaveEnvironmentOutcome::None);
    assert_eq!(scan.failures.len(), 1);
    assert!(matches!(
        scan.failures[0].error,
        SaveFileError::Decompression(_) | SaveFileError::State(_)
    ));
}

#[test]
fn a_save_without_the_skill_anchor_is_rejected() {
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

    let scan = scan_region_environments(root.path(), REGION).expect("scan succeeds");
    assert_eq!(scan.outcome, SaveEnvironmentOutcome::None);
    assert_eq!(scan.failures.len(), 1);
    assert!(matches!(
        scan.failures[0].error,
        SaveFileError::State(CityStateError::MissingAnchor { .. })
    ));
}

#[test]
fn a_directory_above_the_file_cap_is_reported_not_read() {
    let root = TempDir::new().expect("temporary save root");
    for index in 0..=MAX_SAVE_FILES {
        write_save(
            root.path(),
            1026,
            &format!("state_file_{index}_1730000000000.egb"),
            &gzip(&state_payload(ENVIRONMENT_A, 0)),
        );
    }

    let scan = scan_region_environments(root.path(), REGION).expect("scan succeeds");
    assert_eq!(scan.outcome, SaveEnvironmentOutcome::Single(ENVIRONMENT_A));
    assert!(scan.failures.is_empty());
    assert_eq!(
        scan.limit_reached,
        Some(ScanLimit::SaveFiles {
            limit: MAX_SAVE_FILES,
        })
    );
}

#[test]
fn a_region_without_saves_has_no_outcome() {
    let root = TempDir::new().expect("temporary save root");
    let scan = scan_region_environments(root.path(), REGION).expect("scan succeeds");
    assert_eq!(scan.outcome, SaveEnvironmentOutcome::None);
    assert!(scan.failures.is_empty());
}

#[test]
fn only_state_file_names_are_read() {
    let root = TempDir::new().expect("temporary save root");
    let city_dir = root.path().join(REGION.to_string()).join("1026");
    fs::create_dir_all(&city_dir).expect("create city directory");
    for name in [
        "state_file_1_2.egb",
        "state_file_3_4.egb.bak",
        "state_file_5.egb",
        "state_file_a_2.egb",
        "other_file_1_2.egb",
    ] {
        fs::write(city_dir.join(name), b"not a save").expect("write unrelated file");
    }
    fs::write(
        city_dir.join("state_file_1_2.egb"),
        gzip(&state_payload(ENVIRONMENT_A, 0)),
    )
    .expect("write save");

    let scan = scan_region_environments(root.path(), REGION).expect("scan succeeds");
    assert_eq!(scan.outcome, SaveEnvironmentOutcome::Single(ENVIRONMENT_A));
    assert!(scan.failures.is_empty());
}
