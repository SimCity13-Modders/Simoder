//! Integration tests for Schema 4 region naming, deterministic discovery/layout, extent, duplicate
//! and unsafe-path rules (ADR-0004).

mod common;

use common::schema4::*;
use simoder_mods::schema4::{RegionOutcome, RuleId, load_region_mod};

// --- retail-name-collision --------------------------------------------------------------------

#[test]
fn names_colliding_with_a_retail_region_are_rejected() {
    let dir = tempfile::tempdir().expect("temp dir");
    write(
        dir.path(),
        "mod.toml",
        manifest(&["granite-lake"]).as_bytes(),
    );
    write_region(
        dir.path(),
        "granite-lake",
        &region_toml("granite-lake"),
        "my-city",
        &city_toml("my-city"),
    );
    let rejected = rejection(dir.path());
    assert_eq!(rejected.rule(), RuleId::RetailNameCollision, "{rejected}");
    assert!(
        rejected.location().ends_with("region.toml:name"),
        "{rejected}"
    );
    assert!(rejected.message().contains("granite-lake"), "{rejected}");

    let dir = tempfile::tempdir().expect("temp dir");
    write(dir.path(), "mod.toml", manifest(&["superflat"]).as_bytes());
    write_region(
        dir.path(),
        "superflat",
        &region_toml("superflat"),
        "titan-gorge",
        &city_toml("titan-gorge"),
    );
    let rejected = rejection(dir.path());
    assert_eq!(rejected.rule(), RuleId::RetailNameCollision, "{rejected}");
    assert!(
        rejected.location().ends_with("city.toml:name"),
        "{rejected}"
    );
}

// --- region-layout / independent validation / ordering ----------------------------------------

#[test]
fn discovery_is_lexical_and_one_invalid_region_does_not_hide_the_others() {
    let dir = tempfile::tempdir().expect("temp dir");
    write(
        dir.path(),
        "mod.toml",
        manifest(&["zeta", "alpha", "beta", "gamma"]).as_bytes(),
    );
    write_region(
        dir.path(),
        "alpha",
        &region_toml("alpha"),
        "city-a",
        &city_toml("city-a"),
    );
    write_region(
        dir.path(),
        "zeta",
        &region_toml("zeta"),
        "city-z",
        &city_toml("city-z"),
    );
    write_region(
        dir.path(),
        "beta",
        &region_toml("beta"),
        "city-b",
        &city_toml("city-b")
            .replace("rasterWidth = 1024", "rasterWidth = 1000")
            .replace("rasterHeight = 1024", "rasterHeight = 1000"),
    );
    write_region(
        dir.path(),
        "gamma",
        &region_toml("gamma"),
        "city-g",
        &city_toml("city-g").replace(
            "deposits = [\"city.deposits.coal\", \"city.deposits.ore\"]",
            "deposits = [\"city.deposits.gold\"]",
        ),
    );

    let loaded = load_region_mod(dir.path()).expect("mod-level load succeeds");
    let outcomes = loaded.outcomes();
    assert_eq!(outcomes.len(), 4);
    let names: Vec<String> = outcomes
        .iter()
        .map(|outcome| match outcome {
            RegionOutcome::Valid(region) => region.name.clone(),
            RegionOutcome::Rejected(rejection) => rejection.region().to_string(),
        })
        .collect();
    assert_eq!(names, ["alpha", "beta", "gamma", "zeta"], "lexical order");
    let valid: Vec<&str> = loaded
        .valid_regions()
        .map(|region| region.name.as_str())
        .collect();
    assert_eq!(valid, ["alpha", "zeta"]);
    let rejected: Vec<(&str, RuleId)> = loaded
        .rejections()
        .map(|rejection| (rejection.region(), rejection.rule()))
        .collect();
    assert_eq!(
        rejected,
        [
            ("beta", RuleId::BadRasterClass),
            ("gamma", RuleId::UnknownRole),
        ]
    );
}

#[test]
fn declared_missing_and_undeclared_region_folders_are_named_layout_rejections() {
    let dir = tempfile::tempdir().expect("temp dir");
    write(
        dir.path(),
        "mod.toml",
        manifest(&["alpha", "missing"]).as_bytes(),
    );
    write_region(
        dir.path(),
        "alpha",
        &region_toml("alpha"),
        "city-a",
        &city_toml("city-a"),
    );
    write_region(
        dir.path(),
        "stray",
        &region_toml("stray"),
        "city-s",
        &city_toml("city-s"),
    );

    let loaded = load_region_mod(dir.path()).expect("mod-level load succeeds");
    assert_eq!(loaded.valid_regions().count(), 1, "alpha stays playable");
    let rejections: Vec<_> = loaded.rejections().collect();
    assert_eq!(rejections.len(), 2);
    assert_eq!(rejections[0].region(), "missing");
    assert_eq!(rejections[0].rule(), RuleId::RegionLayout);
    assert!(
        rejections[0].message().contains("missing"),
        "{:?}",
        rejections[0]
    );
    assert_eq!(rejections[1].region(), "stray");
    assert_eq!(rejections[1].rule(), RuleId::RegionLayout);
    assert!(
        rejections[1].message().contains("not declared"),
        "{:?}",
        rejections[1]
    );
}

#[test]
fn a_region_or_city_folder_must_match_its_declared_name() {
    let dir = valid_mod();
    write_region(
        dir.path(),
        "superflat",
        &region_toml("other"),
        "superflat-city",
        &city_toml("superflat-city"),
    );
    let rejected = rejection(dir.path());
    assert_eq!(rejected.rule(), RuleId::RegionLayout, "{rejected}");
    assert!(
        rejected.location().ends_with("region.toml:name"),
        "{rejected}"
    );

    let dir = valid_mod();
    write_region(
        dir.path(),
        "superflat",
        &region_toml("superflat"),
        "superflat-city",
        &city_toml("other-city"),
    );
    let rejected = rejection(dir.path());
    assert_eq!(rejected.rule(), RuleId::RegionLayout, "{rejected}");
    assert!(
        rejected.location().ends_with("city.toml:name"),
        "{rejected}"
    );
}

// --- invalid-extent / duplicate roles / unsafe paths ------------------------------------------

#[test]
fn invalid_extents_are_rejected_per_axis_with_the_v1_square_rule() {
    let dir = valid_mod();
    write_region(
        dir.path(),
        "superflat",
        &region_toml("superflat").replace("heightMeters = 8192", "heightMeters = 4096"),
        "superflat-city",
        &city_toml("superflat-city"),
    );
    let rejected = rejection(dir.path());
    assert_eq!(rejected.rule(), RuleId::InvalidExtent, "{rejected}");
    assert!(rejected.message().contains("square extent"), "{rejected}");

    let dir = valid_mod();
    write_region(
        dir.path(),
        "superflat",
        &region_toml("superflat"),
        "superflat-city",
        &city_toml("superflat-city")
            .replace("widthMeters = 8192", "widthMeters = 16384")
            .replace("heightMeters = 8192", "heightMeters = 16384"),
    );
    let rejected = rejection(dir.path());
    assert_eq!(rejected.rule(), RuleId::InvalidExtent, "{rejected}");
    assert!(rejected.message().contains("16384"), "{rejected}");
}

#[test]
fn duplicate_deposit_roles_and_unsafe_asset_paths_are_named_rejections() {
    let dir = valid_mod();
    write_region(
        dir.path(),
        "superflat",
        &region_toml("superflat"),
        "superflat-city",
        &city_toml("superflat-city").replace(
            "deposits = [\"city.deposits.coal\", \"city.deposits.ore\"]",
            "deposits = [\"city.deposits.coal\", \"city.deposits.coal\"]",
        ),
    );
    let rejected = rejection(dir.path());
    assert_eq!(rejected.rule(), RuleId::DuplicateRole, "{rejected}");

    // `images\\x.png` is valid TOML that decodes to a path containing a backslash; the parser
    // must still refuse the separator.
    for path in ["../outside.png", "/absolute.png", "images\\\\x.png"] {
        let dir = valid_mod();
        write_region(
            dir.path(),
            "superflat",
            &region_toml("superflat").replace("images/icon.png", path),
            "superflat-city",
            &city_toml("superflat-city"),
        );
        let rejected = rejection(dir.path());
        assert_eq!(rejected.rule(), RuleId::UnsafePath, "{path}: {rejected}");
    }
}

#[test]
fn a_city_can_be_4km_with_the_square_raster_class_and_no_rasters_table() {
    let dir = valid_mod();
    write_region(
        dir.path(),
        "superflat",
        &region_toml("superflat"),
        "superflat-city",
        &city_toml("superflat-city")
            .replace("widthMeters = 8192", "widthMeters = 4096")
            .replace("heightMeters = 8192", "heightMeters = 4096")
            .replace("[rasters]\n\"deposits.ore\" = 1024\n", ""),
    );
    let region = only_region(dir.path());
    assert_eq!(region.cities[0].profile().side_meters(), 4096);
    assert_eq!(region.cities[0].raster_width, 1024);
    assert!(region.cities[0].rasters.is_empty());
}
