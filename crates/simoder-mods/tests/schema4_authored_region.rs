#![forbid(unsafe_code)]

//! Authored `region.egb`/`city.egb` rejection and dead-input coverage.
//!
//! Schema 4 mods never ship authored EcoGame state: the validator rejects every `*.egb` file
//! anywhere in the mod with `disallowed-egb`, and the planner synthesizes region/city states from
//! the declarations only. These tests pin the validator refusal and that stray state files in an
//! unvalidated directory are never read by the planner.

mod common;

use std::path::Path;

use common::game_data::ensure_game_data;
use common::schema4::{write, write_complete_mod};
use simoder_mods::schema4::{EntryOrigin, RegionSource, load_region_mod, plan_region};

const REGION: &str = "egbauthored";

/// Build a complete 8 km mod plus the supplied `region.egb` (and optional `city.egb`).
fn authored_mod(region_egb: &[u8], with_city_egb: bool) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    let mod_root = write_complete_mod(dir.path(), "example.region", &[REGION]);
    write(
        &mod_root,
        &format!("regions/{REGION}/region.egb"),
        region_egb,
    );
    if with_city_egb {
        write(
            &mod_root,
            &format!("regions/{REGION}/cities/{REGION}-city/city.egb"),
            b"EGB\x01authored-city",
        );
    }
    dir
}

fn only_region(root: &Path) -> RegionSource {
    let loaded = load_region_mod(root).expect("clean mod loads");
    loaded
        .valid_regions()
        .next()
        .expect("one valid region")
        .clone()
}

#[test]
fn authored_region_and_city_egb_files_are_rejected_by_the_validator() {
    ensure_game_data();
    // Schema 4 mods never ship authored EcoGame state: any `*.egb` file is rejected mod-wide
    // with `disallowed-egb` before synthesis, so there is no authored-state accept path or
    // fallback.
    let dir = authored_mod(b"not an EcoGame state", false);
    let mod_root = dir.path().join("example.region");
    let error = load_region_mod(&mod_root).expect_err("authored region.egb must be rejected");
    assert_eq!(error.rule().as_str(), "disallowed-egb");
    assert!(
        error.location().ends_with("regions/egbauthored/region.egb"),
        "location names the rejected region state: {}",
        error.location()
    );
    assert!(
        error.message().contains("synthesized from the declared"),
        "message explains the declaration-only input contract: {}",
        error.message()
    );

    let dir = authored_mod(b"ignored", true);
    let mod_root = dir.path().join("example.region");
    let error = load_region_mod(&mod_root).expect_err("authored city.egb must be rejected");
    assert_eq!(error.rule().as_str(), "disallowed-egb");
    assert!(
        error.location().ends_with("egbauthored-city/city.egb"),
        "location names the rejected city state: {}",
        error.location()
    );
}

#[test]
fn stray_egb_files_are_never_read_by_the_planner() {
    ensure_game_data();
    let dir = tempfile::tempdir().expect("temp dir");
    let mod_root = write_complete_mod(dir.path(), "example.region", &[REGION]);
    let region = only_region(&mod_root);
    let clean = plan_region(&mod_root, &region).expect("clean mod plans");

    // The planner is only reachable for validated mods, but a stray state file must not become an
    // authored input even when it is placed beside the declarations afterwards.
    write(
        &mod_root,
        &format!("regions/{REGION}/region.egb"),
        b"EGB\x01authored-region",
    );
    write(
        &mod_root,
        &format!("regions/{REGION}/cities/{REGION}-city/city.egb"),
        b"EGB\x01authored-city",
    );
    let stray = plan_region(&mod_root, &region).expect("stray .egb files do not fail planning");
    assert_eq!(
        clean.entries, stray.entries,
        "stray .egb files never alter the planned entries"
    );
    for role in ["region.state", "city.egb"] {
        let entry = stray
            .entries
            .iter()
            .find(|entry| entry.role() == role)
            .unwrap_or_else(|| panic!("{role} entry"));
        assert_eq!(
            entry.origin,
            EntryOrigin::Synthesized,
            "{role} is synthesized, never supplied from a state file"
        );
        assert!(
            !entry.data.starts_with(b"EGB\x01"),
            "{role} does not carry the stray bytes"
        );
    }
}
