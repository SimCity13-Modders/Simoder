//! Exhaustive Schema 4 rule matrix: every `RuleId` variant has a
//! negative fixture that produces that exact rule and a positive fixture that passes validation.
//!
//! The matrix is checked against `RuleId::VARIANTS` (strum `VariantArray`) so adding a rule without
//! a negative + positive fixture fails this test. The loader/CLI parity suites reuse the same
//! fixture shapes against the single validator (`load_region_mod`).

mod common;

use std::path::Path;

use common::schema4::*;
use simoder_mods::schema4::{RuleId, load_region_mod};
use strum::VariantArray;

/// Findings of the validator for one fixture: `(rule, location, message)`.
fn finding(dir: &Path) -> (RuleId, String, String) {
    match load_region_mod(dir) {
        Err(error) => (
            error.rule(),
            error.location().to_string(),
            error.message().to_string(),
        ),
        Ok(loaded) => {
            let rejected: Vec<_> = loaded.rejections().collect();
            assert_eq!(
                rejected.len(),
                1,
                "expected exactly one rejection: {rejected:?}"
            );
            let rejection = rejected[0];
            (
                rejection.rule(),
                rejection.location().to_string(),
                rejection.message().to_string(),
            )
        }
    }
}

/// Positive fixture: the mod loads and at least one region is valid with no rejections.
fn assert_valid(dir: &Path) {
    let loaded = load_region_mod(dir).expect("positive fixture must load");
    let rejected: Vec<_> = loaded.rejections().collect();
    assert!(
        rejected.is_empty(),
        "positive fixture rejected: {rejected:?}"
    );
    assert!(
        loaded.valid_regions().next().is_some(),
        "no valid region in positive fixture"
    );
}

fn write_text(dir: &Path, relative: &str, text: &str) {
    write(dir, relative, text.as_bytes());
}

/// Run one negative + one positive fixture for `rule` and record coverage.
fn check(
    rule: RuleId,
    covered: &mut Vec<RuleId>,
    negative: impl FnOnce() -> tempfile::TempDir,
    positive: impl FnOnce() -> tempfile::TempDir,
) {
    let negative_dir = negative();
    let (actual, location, message) = finding(negative_dir.path());
    assert_eq!(
        actual,
        rule,
        "negative fixture for {} produced [{actual}] {location}: {message}",
        rule.as_str()
    );
    assert!(!location.is_empty(), "{}: empty location", rule.as_str());
    assert!(!message.is_empty(), "{}: empty message", rule.as_str());
    let positive_dir = positive();
    assert_valid(positive_dir.path());
    covered.push(rule);
}

fn valid_positive() -> tempfile::TempDir {
    valid_mod()
}

/// Positive map-geometry fixture: one 8192 m city filling an 8192 m region (valid box + position).
fn map_positive() -> tempfile::TempDir {
    let dir = valid_mod();
    let text = format!(
        "{}\n[map]\n[[map.cities]]\ncity = \"superflat-city\"\nxMeters = 0.0\nyMeters = 0.0\n",
        region_toml("superflat")
    );
    write_region(
        dir.path(),
        "superflat",
        &text,
        "superflat-city",
        &city_toml("superflat-city"),
    );
    dir
}

/// Set a city/region raster file (control.png / masks / retired height.png) on top of a valid mod.
fn valid_with_file(relative: &str, bytes: &[u8]) -> tempfile::TempDir {
    let dir = valid_mod();
    write(dir.path(), relative, bytes);
    dir
}

fn single_region_mod(region: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    write_text(dir.path(), "mod.toml", &manifest(&[region]));
    write_region(
        dir.path(),
        region,
        &region_toml(region),
        "c1",
        &city_toml("c1"),
    );
    dir
}

/// 32 km region with one 8 km city at the centre plus optional `[map]` extra rows (Great Works).
fn map32_mod(map_extra: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    write_text(dir.path(), "mod.toml", &manifest(&["superflat"]));
    let region = format!(
        "{}\n[map]\n[[map.cities]]\ncity = \"superflat-city\"\nxMeters = 0.0\nyMeters = 0.0\n{map_extra}",
        region_toml("superflat")
            .replace("widthMeters = 8192", "widthMeters = 32768")
            .replace("heightMeters = 8192", "heightMeters = 32768")
    );
    write_region(
        dir.path(),
        "superflat",
        &region,
        "superflat-city",
        &city_toml("superflat-city"),
    );
    dir
}

/// 32 km region with one centred 8 km city plus a `routes.toml` written verbatim.
fn routed_mod(routes: &str) -> tempfile::TempDir {
    let dir = map32_mod("");
    write(
        dir.path(),
        "regions/superflat/routes.toml",
        routes.as_bytes(),
    );
    dir
}

#[test]
fn every_rule_id_has_a_negative_and_a_positive_fixture() {
    let mut covered = Vec::new();

    // unknown-field: TOML key outside the schema.
    check(
        RuleId::UnknownField,
        &mut covered,
        || {
            let dir = valid_mod();
            let text = manifest(&["superflat"])
                .replace("\n[[regions]]", "\nunknownKey = 1\n\n[[regions]]");
            write_text(dir.path(), "mod.toml", &text);
            dir
        },
        valid_positive,
    );

    // unknown-role: role not in dictionary v1.
    check(
        RuleId::UnknownRole,
        &mut covered,
        || {
            let dir = valid_mod();
            write_region(
                dir.path(),
                "superflat",
                &region_toml("superflat"),
                "superflat-city",
                &city_toml("superflat-city").replace(
                    "deposits = [\"city.deposits.coal\", \"city.deposits.ore\"]",
                    "deposits = [\"city.deposits.gold\"]",
                ),
            );
            dir
        },
        valid_positive,
    );

    // bad-raster-class: class outside {1024, 2048, 4096, 8192}.
    check(
        RuleId::BadRasterClass,
        &mut covered,
        || {
            let dir = valid_mod();
            write_region(
                dir.path(),
                "superflat",
                &region_toml("superflat"),
                "superflat-city",
                &city_toml("superflat-city")
                    .replace("rasterWidth = 1024", "rasterWidth = 1000")
                    .replace("rasterHeight = 1024", "rasterHeight = 1000"),
            );
            dir
        },
        valid_positive,
    );

    // raster-class-mismatch: valid class that is not the extent ladder's required class.
    check(
        RuleId::RasterClassMismatch,
        &mut covered,
        || {
            let dir = valid_mod();
            write_region(
                dir.path(),
                "superflat",
                &region_toml("superflat"),
                "superflat-city",
                &city_toml("superflat-city")
                    .replace("rasterWidth = 1024", "rasterWidth = 2048")
                    .replace("rasterHeight = 1024", "rasterHeight = 2048")
                    .replace("\"deposits.ore\" = 1024", "\"deposits.ore\" = 2048"),
            );
            dir
        },
        || {
            let dir = valid_mod();
            write_region(
                dir.path(),
                "superflat",
                &region_toml("superflat"),
                "superflat-city",
                &city_toml("superflat-city")
                    .replace("widthMeters = 8192", "widthMeters = 4096")
                    .replace("heightMeters = 8192", "heightMeters = 4096"),
            );
            dir
        },
    );

    // raster-extent-mismatch: supplied file size differs from the declared class.
    check(
        RuleId::RasterExtentMismatch,
        &mut covered,
        || {
            valid_with_file(
                "regions/superflat/cities/superflat-city/control.png",
                &grayscale16_png(512, 512),
            )
        },
        || {
            valid_with_file(
                "regions/superflat/cities/superflat-city/control.png",
                &grayscale16_png(1024, 1024),
            )
        },
    );

    // raster-format: not a lossless 16-bit greyscale single-channel PNG.
    check(
        RuleId::RasterFormat,
        &mut covered,
        || {
            valid_with_file(
                "regions/superflat/cities/superflat-city/control.png",
                &grayscale8_png(1024, 1024),
            )
        },
        || {
            valid_with_file(
                "regions/superflat/cities/superflat-city/control.png",
                &grayscale16_png(1024, 1024),
            )
        },
    );

    // raster-word-range: decoded word outside 0..=65534. Height words are validated when decoded
    // (synthesis); deposit masks are decoded during load, so the load-time fixture uses a mask.
    check(
        RuleId::RasterWordRange,
        &mut covered,
        || {
            let mut words = vec![1000_u16; 1024 * 1024];
            words[0] = 65535;
            valid_with_file(
                "regions/superflat/cities/superflat-city/masks/coal.png",
                &grayscale16_png_words(1024, 1024, &words),
            )
        },
        || {
            let mut words = vec![1000_u16; 1024 * 1024];
            words[0] = 65534;
            valid_with_file(
                "regions/superflat/cities/superflat-city/masks/coal.png",
                &grayscale16_png_words(1024, 1024, &words),
            )
        },
    );

    // disallowed-container: *.package / *.scmod / DBPF magic anywhere in the mod.
    check(
        RuleId::DisallowedContainer,
        &mut covered,
        || {
            let dir = valid_mod();
            write(dir.path(), "assets/extra.package", b"DBPF\x00\x00\x00\x00");
            dir
        },
        valid_positive,
    );

    // retail-name-collision: region/city name reserved by the retail catalogue.
    check(
        RuleId::RetailNameCollision,
        &mut covered,
        || single_region_mod("granite-lake"),
        valid_positive,
    );

    // legacy-schema: schema-2 region.toon layout / schema-2/3 manifest, no fallback.
    check(
        RuleId::LegacySchema,
        &mut covered,
        || {
            let dir = tempfile::tempdir().expect("temp dir");
            write_text(dir.path(), "region.toon", "name = \"superflat\"\n");
            dir
        },
        valid_positive,
    );

    // role-kind-mismatch: known role used in a slot of another kind.
    check(
        RuleId::RoleKindMismatch,
        &mut covered,
        || {
            let dir = valid_mod();
            write_region(
                dir.path(),
                "superflat",
                &region_toml("superflat").replace(
                    "\"ui.thumb\" = \"images/thumb.png\"",
                    "\"terrain.height\" = \"images/thumb.png\"",
                ),
                "superflat-city",
                &city_toml("superflat-city"),
            );
            dir
        },
        valid_positive,
    );

    // invalid-extent: unsupported class or non-square v1 extent.
    check(
        RuleId::InvalidExtent,
        &mut covered,
        || {
            let dir = valid_mod();
            write_region(
                dir.path(),
                "superflat",
                &region_toml("superflat").replace("heightMeters = 8192", "heightMeters = 4096"),
                "superflat-city",
                &city_toml("superflat-city"),
            );
            dir
        },
        valid_positive,
    );

    // invalid-manifest: TOML syntax / missing field / bad identifier.
    check(
        RuleId::InvalidManifest,
        &mut covered,
        || {
            let dir = tempfile::tempdir().expect("temp dir");
            write_text(
                dir.path(),
                "mod.toml",
                "schemaVersion = 4\ncontract = [broken\n",
            );
            dir
        },
        valid_positive,
    );

    // invalid-manifest: a city named like the stored uid of a Great Work.
    check(
        RuleId::InvalidManifest,
        &mut Vec::new(),
        || {
            let dir = valid_mod();
            let cities = dir.path().join("regions/superflat/cities");
            std::fs::rename(cities.join("superflat-city"), cities.join("great-work.0"))
                .expect("rename");
            write_text(
                &cities,
                "great-work.0/city.toml",
                &city_toml("great-work.0"),
            );
            dir
        },
        valid_positive,
    );

    // region-layout: declared/discovered region mismatch or missing declaration.
    check(
        RuleId::RegionLayout,
        &mut covered,
        || {
            let dir = valid_mod();
            write_text(dir.path(), "mod.toml", &manifest(&["superflat", "missing"]));
            dir
        },
        valid_positive,
    );

    // duplicate-name: two declared regions share a name.
    check(
        RuleId::DuplicateName,
        &mut covered,
        || {
            let dir = valid_mod();
            write_text(
                dir.path(),
                "mod.toml",
                &manifest(&["superflat", "superflat"]),
            );
            dir
        },
        valid_positive,
    );

    // duplicate-role: deposit role listed twice.
    check(
        RuleId::DuplicateRole,
        &mut covered,
        || {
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
            dir
        },
        valid_positive,
    );

    // deposit-mask-undeclared: masks/<kind>.png not declared in `deposits`.
    check(
        RuleId::DepositMaskUndeclared,
        &mut covered,
        || {
            let dir = valid_mod();
            write_region(
                dir.path(),
                "superflat",
                &region_toml("superflat"),
                "superflat-city",
                &city_toml("superflat-city").replace(
                    "deposits = [\"city.deposits.coal\", \"city.deposits.ore\"]",
                    "deposits = [\"city.deposits.coal\"]",
                ),
            );
            write(
                dir.path(),
                "regions/superflat/cities/superflat-city/masks/ore.png",
                &grayscale16_png(1024, 1024),
            );
            dir
        },
        || {
            let dir = valid_mod();
            let mask = grayscale16_png(1024, 1024);
            write(
                dir.path(),
                "regions/superflat/cities/superflat-city/masks/coal.png",
                &mask,
            );
            write(
                dir.path(),
                "regions/superflat/cities/superflat-city/masks/ore.png",
                &mask,
            );
            dir
        },
    );

    // unsafe-path: absolute path, separator, .., or symlink/reparse entry.
    check(
        RuleId::UnsafePath,
        &mut covered,
        || {
            let dir = single_region_mod("superflat");
            write_region(
                dir.path(),
                "superflat",
                &region_toml("superflat").replace("images/icon.png", "../outside.png"),
                "c1",
                &city_toml("c1"),
            );
            dir
        },
        valid_positive,
    );

    // io: filesystem read failure (missing manifest file is an I/O error at mod.toml).
    check(
        RuleId::Io,
        &mut covered,
        || tempfile::tempdir().expect("empty mod dir"),
        valid_positive,
    );

    // invalid-map-position: [map].cities entry names an unknown city.
    check(
        RuleId::InvalidMapPosition,
        &mut covered,
        || {
            let dir = valid_mod();
            let text = format!(
                "{}\n[map]\n[[map.cities]]\ncity = \"ghost\"\nxMeters = 0.0\nyMeters = 0.0\n",
                region_toml("superflat")
            );
            write_region(
                dir.path(),
                "superflat",
                &text,
                "superflat-city",
                &city_toml("superflat-city"),
            );
            dir
        },
        map_positive,
    );

    // invalid-map-box: zero/negative or oversized box dimensions.
    check(
        RuleId::InvalidMapBox,
        &mut covered,
        || {
            let dir = valid_mod();
            let text = format!(
                "{}\n[map]\n[[map.cities]]\ncity = \"superflat-city\"\nxMeters = 0.0\nyMeters = 0.0\nwidthMeters = 0.0\n",
                region_toml("superflat")
            );
            write_region(
                dir.path(),
                "superflat",
                &text,
                "superflat-city",
                &city_toml("superflat-city"),
            );
            dir
        },
        map_positive,
    );

    // map-position-out-of-bounds: an 8192 m box centered at 5000 m extends outside the 8192 m region.
    check(
        RuleId::MapPositionOutOfBounds,
        &mut covered,
        || {
            let dir = valid_mod();
            let text = format!(
                "{}\n[map]\n[[map.cities]]\ncity = \"superflat-city\"\nxMeters = 5000.0\nyMeters = 0.0\n",
                region_toml("superflat")
            );
            write_region(
                dir.path(),
                "superflat",
                &text,
                "superflat-city",
                &city_toml("superflat-city"),
            );
            dir
        },
        map_positive,
    );

    // overlapping-map-boxes: two 2048 m cities whose boxes overlap in both axes.
    check(
        RuleId::OverlappingMapBoxes,
        &mut covered,
        || {
            let dir = valid_mod();
            let small_city = city_toml("superflat-city")
                .replace("widthMeters = 8192", "widthMeters = 2048")
                .replace("heightMeters = 8192", "heightMeters = 2048");
            let second = small_city.replace("superflat-city", "second-city");
            let text = format!(
                "{}\n[map]\n[[map.cities]]\ncity = \"superflat-city\"\nxMeters = -512.0\nyMeters = 0.0\n\n[[map.cities]]\ncity = \"second-city\"\nxMeters = 0.0\nyMeters = 0.0\n",
                region_toml("superflat")
            );
            write_region(
                dir.path(),
                "superflat",
                &text,
                "superflat-city",
                &small_city,
            );
            write(
                dir.path(),
                "regions/superflat/cities/second-city/city.toml",
                second.as_bytes(),
            );
            dir
        },
        map_positive,
    );

    // ambiguous-raster: both canonical `<stem>.png` and deprecated `<stem>.raster` exist for an
    // active role (the region terrain field); positive: a terrain-only mod.
    check(
        RuleId::AmbiguousRaster,
        &mut covered,
        || {
            let dir = valid_mod();
            write(
                dir.path(),
                "regions/superflat/terrain.png",
                zero_region_terrain_png(),
            );
            write(
                dir.path(),
                "regions/superflat/terrain.raster",
                zero_region_terrain_png(),
            );
            dir
        },
        valid_positive,
    );

    // retired-city-height: the per-city `height.png` (or legacy `height.raster`) is retired; city F0
    // derives from the region `terrain.png` at the city's `[map.cities]` position. Positive: the
    // same city with neither file nor declaration.
    check(
        RuleId::RetiredCityHeight,
        &mut covered,
        || {
            valid_with_file(
                "regions/superflat/cities/superflat-city/height.png",
                &grayscale16_png(1024, 1024),
            )
        },
        valid_positive,
    );
    // The legacy `height.raster` alias and `[rasters] terrain.height` are the same rule, with the
    // file or declaration-role location respectively.
    let alias = valid_with_file(
        "regions/superflat/cities/superflat-city/height.raster",
        &grayscale16_png(1024, 1024),
    );
    let (rule, location, _) = finding(alias.path());
    assert_eq!(rule, RuleId::RetiredCityHeight);
    assert_eq!(
        location,
        "regions/superflat/cities/superflat-city/height.raster"
    );
    let declared = valid_mod();
    write_region(
        declared.path(),
        "superflat",
        &region_toml("superflat"),
        "superflat-city",
        &city_toml("superflat-city").replace(
            "\"deposits.ore\" = 1024",
            "\"terrain.height\" = 1024\n\"deposits.ore\" = 1024",
        ),
    );
    let (rule, location, _) = finding(declared.path());
    assert_eq!(rule, RuleId::RetiredCityHeight);
    assert_eq!(
        location,
        "regions/superflat/cities/superflat-city/city.toml:rasters.terrain.height"
    );

    // invalid-great-work: a Great Works slot overlapping the city box (or out of bounds/duplicate/
    // oversized/too many); positive: a slot in the free part of the 32 km region.
    check(
        RuleId::InvalidGreatWork,
        &mut covered,
        || map32_mod("\n[[map.greatWorks]]\nxMeters = 0.0\nyMeters = 0.0\n"),
        || map32_mod("\n[[map.greatWorks]]\nxMeters = 12288.0\nyMeters = 12288.0\n"),
    );

    // invalid-road-network: a road point outside the region extents; positive: a road through
    // the city centre inside the 32 km region (derived portal + auto route table).
    check(
        RuleId::InvalidRoadNetwork,
        &mut covered,
        || routed_mod("[[roads]]\npoints = [[-2048.0, 0.0], [20000.0, 0.0]]\n"),
        || routed_mod("[[roads]]\npoints = [[-2048.0, 0.0], [2048.0, 0.0]]\n"),
    );

    // invalid-trade-routes: an unknown trade mode; positive: explicit mode with one city.
    check(
        RuleId::InvalidTradeRoutes,
        &mut covered,
        || {
            routed_mod(
                "[[roads]]\npoints = [[-2048.0, 0.0], [2048.0, 0.0]]\n\n[trade]\nmode = \"bogus\"\n",
            )
        },
        || {
            routed_mod(
                "[[roads]]\npoints = [[-2048.0, 0.0], [2048.0, 0.0]]\n\n[trade]\nmode = \"explicit\"\n",
            )
        },
    );

    // disallowed-egb: an authored EcoGame state anywhere in the mod is refused; positive: the
    // same mod without the `.egb` file loads (the state is synthesized from declarations).
    check(
        RuleId::DisallowedEgb,
        &mut covered,
        || {
            let dir = valid_mod();
            write(
                dir.path(),
                "regions/superflat/region.egb",
                b"EGB\x01authored",
            );
            dir
        },
        valid_positive,
    );

    // invalid-shared-plot: a shared-plot declaration that cannot bind to the region (a valid mod
    // with no [map] cannot host the declaration); positive: the same mod without the declaration.
    check(
        RuleId::InvalidSharedPlot,
        &mut covered,
        || {
            let dir = valid_mod();
            let declaration = [
                "roadAuxTail = [[0.0, 0.0, 0.0], [10.0, 0.0, 0.0]]",
                "",
                "[[cities]]",
                "city = \"superflat-city\"",
                "anchorZ = -870.0",
                "routeControllerZ = -66.875",
                "active = true",
                "approaches = []",
                "junctions = []",
                "",
                "[[greatWorks]]",
                "id = \"gw1\"",
                "zMeters = -646.0",
                "rotation = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]",
                "accessPosition = [0.0, 0.0, -646.0]",
                "accessRotation = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]",
                "componentCities = [\"superflat-city\"]",
                "",
            ]
            .join("\n");
            write(
                dir.path(),
                "regions/superflat/shared-plot.toml",
                declaration.as_bytes(),
            );
            dir
        },
        valid_positive,
    );

    // Matrix closure: every RuleId variant must be covered exactly once.
    covered.sort_by_key(|rule| rule.as_str());
    let mut expected: Vec<RuleId> = RuleId::VARIANTS.to_vec();
    expected.sort_by_key(|rule| rule.as_str());
    assert_eq!(expected.len(), 30, "RuleId variant count");
    assert_eq!(
        covered, expected,
        "rule test matrix must cover every RuleId with a negative + positive fixture"
    );
}
