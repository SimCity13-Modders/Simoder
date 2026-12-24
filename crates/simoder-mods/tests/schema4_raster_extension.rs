//! Authored raster extension contract (maintainer decision 2026-12-15):
//! canonical `.png` files (`terrain.png`, `control.png`, `masks/<kind>.png`); the legacy `.raster`
//! extension is accepted as a deprecated alias for every active role; both present fails closed
//! with `ambiguous-raster`; non-L16 content at a raster role is `raster-format`; the retired
//! per-city height stem (`height.png` / `height.raster` / `[rasters] terrain.height`) fails closed
//! with `retired-city-height`.

mod common;

use common::schema4::*;
use simoder_formats::MemoryPackage;
use simoder_mods::schema4::{Delivery, RuleId, plan_region};

const REGION: &str = "superflat";
const CITY: &str = "superflat-city";

/// Write a fixture with optional region `terrain`, city `control` and coal mask raster files.
fn write_raster_fixture(
    root: &std::path::Path,
    terrain: Option<&str>,
    control: Option<&str>,
    coal: Option<&str>,
) {
    write(root, "mod.toml", manifest(&[REGION]).as_bytes());
    write_region(root, REGION, &region_toml(REGION), CITY, &city_toml(CITY));
    let png = grayscale16_png(1, 1);
    for image in [
        "images/icon.png",
        "images/thumb.png",
        "images/map.png",
        "images/city.png",
    ] {
        write(root, image, &png);
    }
    let base = format!("regions/{REGION}/cities/{CITY}");
    if let Some(terrain) = terrain {
        write(
            root,
            &format!("regions/{REGION}/{terrain}"),
            zero_region_terrain_png(),
        );
    }
    if let Some(control) = control {
        write(
            root,
            &format!("{base}/{control}"),
            &grayscale16_png(1024, 1024),
        );
    }
    if let Some(coal) = coal {
        write(
            root,
            &format!("{base}/masks/{coal}"),
            &grayscale16_png(1024, 1024),
        );
    }
}

/// Decode the city F0 entry (`terrain.height`) L16 LE words.
fn city_f0_words(plan: &simoder_mods::schema4::SynthesisPlan, city: &str) -> Vec<u16> {
    let entry = plan
        .entries
        .iter()
        .find(|entry| entry.role() == "terrain.height" && entry.city() == Some(city))
        .unwrap_or_else(|| panic!("missing city F0 entry for {city}"));
    entry.data[20..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|bytes| u16::from_le_bytes(*bytes))
        .collect()
}

#[test]
fn canonical_png_rasters_load_and_plan_with_png_names() {
    let _ = common::game_data::ensure_game_data();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_raster_fixture(
        root,
        Some("terrain.png"),
        Some("control.png"),
        Some("coal.png"),
    );
    let region = only_region(root);
    let plan = plan_region(root, &region).expect("canonical .png rasters plan");
    let roles: Vec<String> = plan.entries.iter().map(|entry| entry.role()).collect();
    assert!(roles.contains(&"terrain.height".to_string()));
    assert!(
        roles.contains(&"terrain.control".to_string()),
        "supplied control.png is emitted"
    );
    assert!(
        roles.iter().any(|role| role.starts_with("region.terrain.")),
        "terrain.png feeds F0 tiles"
    );
    // DBPF round-trip + determinism unchanged.
    let plan_again = plan_region(root, &region).expect("second plan");
    assert_eq!(plan.entries.len(), plan_again.entries.len());
    for (left, right) in plan.entries.iter().zip(&plan_again.entries) {
        assert_eq!(left.role(), right.role());
        assert_eq!(left.data, right.data);
    }
    let package = plan.package_bytes().expect("package bytes");
    let parsed = MemoryPackage::parse(&package).expect("DBPF round-trip");
    // Cache/overlay split: EcoGame state entries are overlay-delivered and never serialized
    // into the derived package, so the package holds only the plan's Package-delivery entries.
    assert_eq!(
        parsed.entries().len(),
        plan.entries
            .iter()
            .filter(|entry| entry.delivery == Delivery::Package)
            .count()
    );

    // A city with neither per-city height nor region terrain plans the shipped flat 5696 field
    // and the -846 m plot anchor (MetaData z is the per-city anchor).
    let missing = tempfile::tempdir().unwrap();
    write_raster_fixture(missing.path(), None, None, None);
    let missing_region = only_region(missing.path());
    let flat_plan = plan_region(missing.path(), &missing_region).expect("flat fallback plans");
    assert!(
        city_f0_words(&flat_plan, CITY)
            .iter()
            .all(|word| *word == 5696),
        "flat fallback F0 is the shipped 5696 field"
    );
    let declaration: serde_json::Value = serde_json::from_slice(
        flat_plan
            .entries
            .iter()
            .find(|entry| entry.role() == "region.declaration")
            .expect("region declaration")
            .data
            .as_slice(),
    )
    .expect("declaration JSON");
    assert_eq!(declaration["map"]["cities"][0]["z"], -846.0);
}

#[test]
fn legacy_raster_alias_is_accepted_for_every_active_role() {
    let _ = common::game_data::ensure_game_data();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_raster_fixture(
        root,
        Some("terrain.raster"),
        Some("control.raster"),
        Some("coal.raster"),
    );
    let region = only_region(root);
    let plan = plan_region(root, &region).expect("legacy .raster alias rasters plan");
    let roles: Vec<String> = plan.entries.iter().map(|entry| entry.role()).collect();
    assert!(roles.contains(&"terrain.height".to_string()));
    assert!(roles.contains(&"terrain.control".to_string()));
    assert!(roles.iter().any(|role| role.starts_with("region.terrain.")));
    assert!(
        region.cities[0]
            .deposit_amounts
            .layers
            .iter()
            .any(|layer| layer.kind == simoder_mods::schema4::DepositKind::Coal)
    );

    // The retired height stem is rejected under its legacy alias too.
    let retired = tempfile::tempdir().unwrap();
    write_raster_fixture(retired.path(), None, None, None);
    write(
        retired.path(),
        &format!("regions/{REGION}/cities/{CITY}/height.raster"),
        &grayscale16_png(1024, 1024),
    );
    let rejected = rejection(retired.path());
    assert_eq!(rejected.rule(), RuleId::RetiredCityHeight, "{rejected}");
    assert_eq!(
        rejected.location(),
        format!("regions/{REGION}/cities/{CITY}/height.raster")
    );
}

#[test]
fn both_png_and_legacy_alias_fail_closed_with_ambiguous_raster() {
    // height: the retired stem never reaches `ambiguous-raster`; both files are refused as
    // `retired-city-height` naming the canonical file.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_raster_fixture(root, None, None, None);
    write(
        root,
        &format!("regions/{REGION}/cities/{CITY}/height.png"),
        &grayscale16_png(1024, 1024),
    );
    write(
        root,
        &format!("regions/{REGION}/cities/{CITY}/height.raster"),
        &grayscale16_png(1024, 1024),
    );
    let rej = rejection(root);
    assert_eq!(rej.rule(), RuleId::RetiredCityHeight);
    assert!(rej.message().contains("height.png") && rej.message().contains("height.raster"));
    assert_eq!(
        rej.location(),
        format!("regions/{REGION}/cities/{CITY}/height.png")
    );

    // terrain
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_raster_fixture(root, Some("terrain.png"), None, None);
    write(
        root,
        &format!("regions/{REGION}/terrain.raster"),
        zero_region_terrain_png(),
    );
    let rej = rejection(root);
    assert_eq!(rej.rule(), RuleId::AmbiguousRaster);
    assert_eq!(rej.location(), format!("regions/{REGION}/terrain.png"));

    // mask (canonical `masks/coal.png` + legacy `masks/coal.raster`)
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_raster_fixture(root, None, None, Some("coal.png"));
    write(
        root,
        &format!("regions/{REGION}/cities/{CITY}/masks/coal.raster"),
        &grayscale16_png(1024, 1024),
    );
    let rej = rejection(root);
    assert_eq!(rej.rule(), RuleId::AmbiguousRaster);
    assert_eq!(
        rej.location(),
        format!("regions/{REGION}/cities/{CITY}/masks/coal.png")
    );
}

#[test]
fn non_l16_content_at_png_raster_roles_is_raster_format() {
    // 8-bit greyscale control.png
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_raster_fixture(root, None, Some("control.png"), None);
    write(
        root,
        &format!("regions/{REGION}/cities/{CITY}/control.png"),
        &grayscale8_png(1024, 1024),
    );
    assert_eq!(rejection(root).rule(), RuleId::RasterFormat);

    // 16-bit RGB control.png
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_raster_fixture(root, None, Some("control.png"), None);
    write(
        root,
        &format!("regions/{REGION}/cities/{CITY}/control.png"),
        &rgb16_png(1024, 1024),
    );
    assert_eq!(rejection(root).rule(), RuleId::RasterFormat);

    // 8-bit greyscale mask coal.png
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_raster_fixture(root, None, None, Some("coal.png"));
    write(
        root,
        &format!("regions/{REGION}/cities/{CITY}/masks/coal.png"),
        &grayscale8_png(1024, 1024),
    );
    assert_eq!(rejection(root).rule(), RuleId::RasterFormat);

    // 8-bit greyscale region terrain.png
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_raster_fixture(root, None, None, None);
    write(
        root,
        &format!("regions/{REGION}/terrain.png"),
        &grayscale8_png(4096, 4096),
    );
    assert_eq!(rejection(root).rule(), RuleId::RasterFormat);
}

#[test]
fn masks_png_and_alias_resolve_roles_and_declaration_rules() {
    // Unknown role at masks/gold.png and masks/gold.raster -> unknown-role.
    for name in ["gold.png", "gold.raster"] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write_raster_fixture(root, None, None, Some(name));
        assert_eq!(rejection(root).rule(), RuleId::UnknownRole);
    }
    // Declared-missing mask: oil.png is not in the city's deposits list -> deposit-mask-undeclared.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_raster_fixture(root, None, None, Some("oil.png"));
    assert_eq!(rejection(root).rule(), RuleId::DepositMaskUndeclared);
    // Legacy alias for the same role works (coal declared).
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_raster_fixture(root, None, None, Some("coal.raster"));
    let region = only_region(root);
    assert!(
        region.cities[0]
            .deposit_amounts
            .layers
            .iter()
            .any(|layer| layer.kind == simoder_mods::schema4::DepositKind::Coal)
    );
}

#[test]
fn retired_city_height_files_and_declaration_are_rejected() {
    let _ = common::game_data::ensure_game_data();
    // `height.png` file.
    let dir = tempfile::tempdir().unwrap();
    write_raster_fixture(dir.path(), Some("terrain.png"), None, None);
    write(
        dir.path(),
        &format!("regions/{REGION}/cities/{CITY}/height.png"),
        &grayscale16_png(1024, 1024),
    );
    let rej = rejection(dir.path());
    assert_eq!(rej.rule(), RuleId::RetiredCityHeight, "{rej}");
    assert_eq!(
        rej.location(),
        format!("regions/{REGION}/cities/{CITY}/height.png")
    );
    assert!(
        rej.message().contains("retired") && rej.message().contains("terrain.png"),
        "{rej}"
    );

    // `[rasters] terrain.height` declaration without any file.
    let dir = valid_mod();
    write_region(
        dir.path(),
        REGION,
        &region_toml(REGION),
        CITY,
        &city_toml(CITY).replace(
            "\"deposits.ore\" = 1024",
            "\"terrain.height\" = 1024\n\"deposits.ore\" = 1024",
        ),
    );
    let rej = rejection(dir.path());
    assert_eq!(rej.rule(), RuleId::RetiredCityHeight, "{rej}");
    assert_eq!(
        rej.location(),
        format!("regions/{REGION}/cities/{CITY}/city.toml:rasters.terrain.height")
    );
    assert!(rej.message().contains("terrain.height"), "{rej}");

    // Positive: a city with no height file and a region terrain.png loads and plans its F0
    // from the region crop at the city's `[map.cities]` position.
    let dir = tempfile::tempdir().unwrap();
    write_raster_fixture(dir.path(), Some("terrain.png"), None, None);
    assert!(
        !dir.path()
            .join(format!("regions/{REGION}/cities/{CITY}/height.png"))
            .exists()
    );
    let region = only_region(dir.path());
    let plan = plan_region(dir.path(), &region).expect("region-terrain-only city plans");
    assert_eq!(city_f0_words(&plan, CITY).len(), 1024 * 1024);
}
