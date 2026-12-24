//! Loader ↔ validator findings parity.
//!
//! The loader bridge (`prepare_schema4_mods`, the same call the d3d9 startup loader uses) and the
//! single validator (`load_region_mod`) must report identical findings — rule id, location,
//! message and ordering — for the shared fixture shapes. The CLI surface (`simoder-convert
//! inspect`) is asserted against the same validator in `Simoder-DevTools`' `inspect_schema4`
//! tests; MCP `region_validate` parity is asserted against the same single validator and loader
//! bridge in `simoder-d3d9::region_engine::mcp_introspection::tests`.

mod common;

use std::path::Path;

use common::schema4::*;
use simoder_mods::schema4::{
    AllocationState, RegionFailure, RuleId, Schema4MountInput, load_region_mod,
    prepare_schema4_mods,
};

/// Assert loader-bridge findings equal validator findings for one fixture directory.
fn assert_loader_parity(mod_root: &Path) {
    let _ = common::game_data::ensure_game_data();
    let mod_id = mod_root
        .file_name()
        .expect("fixture dir name")
        .to_string_lossy()
        .to_string();
    let validator = load_region_mod(mod_root);
    let plan = prepare_schema4_mods(
        &[Schema4MountInput {
            mod_root,
            activation_order: 0,
        }],
        &AllocationState::default(),
    );
    match validator {
        Err(error) => {
            assert!(
                plan.mounted.is_empty() && plan.failed.is_empty(),
                "mod-level failure must not mount/allocate regions: {:?}",
                plan.failed
            );
            assert_eq!(
                plan.failed_mods.len(),
                1,
                "one FailedMod for a mod-level error"
            );
            let failed = &plan.failed_mods[0];
            assert_eq!(failed.mod_id, mod_id);
            assert_eq!(failed.rule, error.rule(), "mod-level rule parity");
            assert_eq!(
                failed.location,
                error.location(),
                "mod-level location parity"
            );
            assert_eq!(failed.message, error.message(), "mod-level message parity");
            let expected = format!(
                "schema4-mod-failed mod={mod_id} rule={} location={}",
                error.rule().as_str(),
                error.location()
            );
            assert!(
                plan.logs.iter().any(|line| line.starts_with(&expected)),
                "expected `{expected}…` in loader logs: {:?}",
                plan.logs
            );
        }
        Ok(loaded) => {
            assert!(
                plan.failed_mods.is_empty(),
                "unexpected mod failures: {:?}",
                plan.failed_mods
            );
            // Valid regions: the validator's lexical outcome order is the loader's mounted order for
            // one mod (allocation order = activation order, mod id, region name).
            let valid: Vec<&str> = loaded
                .valid_regions()
                .map(|region| region.name.as_str())
                .collect();
            let mounted: Vec<&str> = plan
                .mounted
                .iter()
                .map(|region| region.region_id.as_str())
                .collect();
            assert_eq!(mounted, valid, "valid region set/order parity");
            // Rejected regions: validation findings must match rule id, location, message and order.
            let validator_rejected: Vec<(String, RuleId, String, String)> = loaded
                .rejections()
                .map(|rejection| {
                    (
                        rejection.region().to_string(),
                        rejection.rule(),
                        rejection.location().to_string(),
                        rejection.message().to_string(),
                    )
                })
                .collect();
            let loader_rejected: Vec<(String, RuleId, String, String)> = plan
                .failed
                .iter()
                .filter_map(|failed| match &failed.failure {
                    RegionFailure::Validation(rejection) => Some((
                        failed.region_id.clone(),
                        rejection.rule(),
                        rejection.location().to_string(),
                        rejection.message().to_string(),
                    )),
                    _ => None,
                })
                .collect();
            assert_eq!(
                loader_rejected, validator_rejected,
                "region validation findings parity"
            );
            assert_eq!(
                plan.failed.len(),
                validator_rejected.len(),
                "fixtures must not produce allocation/synthesis failures: {:?}",
                plan.failed
            );
            for (region, rule, _location, _message) in &validator_rejected {
                let prefix = format!("schema4-region-failed region={mod_id}:{region} ");
                assert!(
                    plan.logs.iter().any(|line| line.starts_with(&prefix)
                        && line.contains(&format!("rule={}", rule.as_str()))),
                    "expected `{prefix}… rule={}…` in loader logs: {:?}",
                    rule.as_str(),
                    plan.logs
                );
            }
        }
    }
}

#[test]
fn a_valid_complete_mod_has_no_findings_on_either_surface() {
    let _ = common::game_data::ensure_game_data();
    let root = tempfile::tempdir().expect("temp dir");
    let mod_root = write_complete_mod(root.path(), "simoder.parity.valid", &["superflat"]);
    let loaded = load_region_mod(&mod_root).expect("valid mod loads");
    assert_eq!(loaded.rejections().count(), 0);
    assert_eq!(loaded.valid_regions().count(), 1);
    let plan = prepare_schema4_mods(
        &[Schema4MountInput {
            mod_root: &mod_root,
            activation_order: 0,
        }],
        &AllocationState::default(),
    );
    assert_eq!(plan.mounted.len(), 1);
    assert!(plan.failed.is_empty());
    assert!(plan.failed_mods.is_empty());
    assert!(
        !plan
            .logs
            .iter()
            .any(|line| line.contains("schema4-mod-failed")
                || line.contains("schema4-region-failed")),
        "valid mod must not log failures: {:?}",
        plan.logs
    );
    assert_loader_parity(&mod_root);
}

#[test]
fn shared_rejection_fixtures_report_identical_findings_on_loader_and_validator() {
    // Bad raster class: city declares 1000 px instead of a supported class.
    let root = tempfile::tempdir().expect("temp dir");
    let bad_class = write_complete_mod(root.path(), "simoder.parity.badclass", &["superflat"]);
    let city = bad_class.join("regions/superflat/cities/superflat-city/city.toml");
    let text = std::fs::read_to_string(&city).expect("city toml");
    std::fs::write(
        &city,
        text.replace("rasterWidth = 1024", "rasterWidth = 1000")
            .replace("rasterHeight = 1024", "rasterHeight = 1000"),
    )
    .expect("write city toml");
    assert_loader_parity(&bad_class);
    assert_eq!(
        load_region_mod(&bad_class)
            .unwrap()
            .rejections()
            .next()
            .unwrap()
            .rule(),
        RuleId::BadRasterClass
    );

    // Retail name collision: region name reserved by the retail catalogue.
    let root = tempfile::tempdir().expect("temp dir");
    let retail = root.path().join("simoder.parity.retail");
    write(&retail, "mod.toml", manifest(&["granite-lake"]).as_bytes());
    write_region(
        &retail,
        "granite-lake",
        &region_toml("granite-lake"),
        "c1",
        &city_toml("c1"),
    );
    assert_loader_parity(&retail);
    assert_eq!(
        load_region_mod(&retail)
            .unwrap()
            .rejections()
            .next()
            .unwrap()
            .rule(),
        RuleId::RetailNameCollision
    );

    // Undeclared deposit mask: city declares coal only but ships an ore mask.
    let root = tempfile::tempdir().expect("temp dir");
    let undeclared = valid_mod();
    let mod_root = root.path().join("simoder.parity.mask");
    copy_dir(undeclared.path(), &mod_root);
    let city = mod_root.join("regions/superflat/cities/superflat-city/city.toml");
    let text = std::fs::read_to_string(&city).expect("city toml");
    std::fs::write(
        &city,
        text.replace(
            "deposits = [\"city.deposits.coal\", \"city.deposits.ore\"]",
            "deposits = [\"city.deposits.coal\"]",
        ),
    )
    .expect("write city toml");
    write(
        &mod_root,
        "regions/superflat/cities/superflat-city/masks/ore.png",
        &grayscale16_png(1024, 1024),
    );
    assert_loader_parity(&mod_root);
    assert_eq!(
        load_region_mod(&mod_root)
            .unwrap()
            .rejections()
            .next()
            .unwrap()
            .rule(),
        RuleId::DepositMaskUndeclared
    );

    // Mixed: one valid region + one invalid region keep their relative findings/order.
    let root = tempfile::tempdir().expect("temp dir");
    let mixed = write_complete_mod(root.path(), "simoder.parity.mixed", &["alpha", "beta"]);
    let beta_city = mixed.join("regions/beta/cities/beta-city/city.toml");
    let text = std::fs::read_to_string(&beta_city).expect("beta city toml");
    std::fs::write(
        &beta_city,
        text.replace("rasterWidth = 1024", "rasterWidth = 1000")
            .replace("rasterHeight = 1024", "rasterHeight = 1000"),
    )
    .expect("write beta city toml");
    let loaded = load_region_mod(&mixed).expect("mod loads");
    assert_eq!(
        loaded
            .valid_regions()
            .map(|region| region.name.clone())
            .collect::<Vec<_>>(),
        ["alpha"]
    );
    assert_eq!(
        loaded
            .rejections()
            .map(|rejection| rejection.region().to_string())
            .collect::<Vec<_>>(),
        ["beta"]
    );
    assert_loader_parity(&mixed);
}

#[test]
fn shared_mod_level_fixtures_report_identical_findings_on_loader_and_validator() {
    // Malformed manifest.
    let root = tempfile::tempdir().expect("temp dir");
    let malformed = root.path().join("simoder.parity.malformed");
    write(
        &malformed,
        "mod.toml",
        b"schemaVersion = 4\ncontract = [broken\n",
    );
    assert_loader_parity(&malformed);
    assert_eq!(
        load_region_mod(&malformed).unwrap_err().rule(),
        RuleId::InvalidManifest
    );

    // Disallowed container anywhere in the mod.
    let root = tempfile::tempdir().expect("temp dir");
    let container = valid_mod();
    let mod_root = root.path().join("simoder.parity.container");
    copy_dir(container.path(), &mod_root);
    write(&mod_root, "assets/extra.package", b"DBPF\x00\x00\x00\x00");
    assert_loader_parity(&mod_root);
    assert_eq!(
        load_region_mod(&mod_root).unwrap_err().rule(),
        RuleId::DisallowedContainer
    );

    // Legacy schema-2 region.toon layout.
    let root = tempfile::tempdir().expect("temp dir");
    let legacy = root.path().join("simoder.parity.legacy");
    write(&legacy, "region.toon", b"name = \"superflat\"\n");
    assert_loader_parity(&legacy);
    assert_eq!(
        load_region_mod(&legacy).unwrap_err().rule(),
        RuleId::LegacySchema
    );
}

/// Recursively copy a small fixture tree (no symlinks expected).
fn copy_dir(source: &Path, destination: &Path) {
    for entry in std::fs::read_dir(source).expect("read fixture dir") {
        let entry = entry.expect("entry");
        let target = destination.join(entry.file_name());
        if entry.file_type().expect("file type").is_dir() {
            std::fs::create_dir_all(&target).expect("mkdir");
            copy_dir(&entry.path(), &target);
        } else {
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).expect("mkdir parent");
            }
            std::fs::write(&target, std::fs::read(entry.path()).expect("read file"))
                .expect("write file");
        }
    }
}
