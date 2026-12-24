//! Integration tests for the Schema 4 raster contract: class ladder
//! against the policy-derived side, exact-extent PNG 16-bit greyscale file validation, and decoded
//! word-range checks.

mod common;

use common::schema4::*;
use simoder_mods::schema4::{
    MAX_RASTER_WORD, RuleId, authored_raster_class_for_extent, validate_raster_file,
    validate_raster_words,
};

#[test]
fn the_authored_class_ladder_maps_policy_sides_onto_the_adr_classes() {
    // Policy-derived terrain-height side is `side / 8`; the class is the smallest ADR class at or
    // above it (`2/4/8 km → 1024`, `16 km → 2048`, `32 km → 4096`).
    for (extent, expected) in [
        (2048, 1024),
        (4096, 1024),
        (8192, 1024),
        (16_384, 2048),
        (32_768, 4096),
    ] {
        assert_eq!(
            authored_raster_class_for_extent(extent),
            Some(expected),
            "extent {extent}"
        );
    }
    assert_eq!(authored_raster_class_for_extent(3000), None);
}

#[test]
fn a_valid_set_of_supplied_rasters_loads_at_the_declared_class() {
    let dir = valid_mod();
    let png = grayscale16_png(1024, 1024);
    // Region terrain is the fixed 4096² field (city rasters use the class ladder).
    write(
        dir.path(),
        "regions/superflat/terrain.png",
        &grayscale16_png(4096, 4096),
    );
    write(
        dir.path(),
        "regions/superflat/cities/superflat-city/control.png",
        &png,
    );
    write(
        dir.path(),
        "regions/superflat/cities/superflat-city/masks/coal.png",
        &png,
    );
    let region = only_region(dir.path());
    assert_eq!(region.cities[0].raster_width, 1024);
    let info = validate_raster_file(
        &dir.path()
            .join("regions/superflat/cities/superflat-city/control.png"),
        1024,
        1024,
        "control.png",
    )
    .expect("valid 1024² L16 PNG");
    assert_eq!((info.width, info.height), (1024, 1024));
}

#[test]
fn a_valid_city_without_a_control_or_mask_raster_still_loads() {
    // `control.png` and the normal map are derived when absent; masks are optional.
    let dir = valid_mod();
    let region = only_region(dir.path());
    assert_eq!(region.cities[0].profile().side_meters(), 8192);
}

#[test]
fn a_raster_class_that_does_not_match_the_extent_ladder_is_refused() {
    // 8 km requires 1024 px; 2048 px is a valid class but the wrong rung for this extent.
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
    let rejected = rejection(dir.path());
    assert_eq!(rejected.rule(), RuleId::RasterClassMismatch, "{rejected}");
    assert!(
        rejected.location().ends_with("city.toml:rasterWidth"),
        "{rejected}"
    );
    for needle in [
        "2048",
        "1024",
        "side_meters=8192",
        "policy v1",
        "policy-derived height side 1024 px",
    ] {
        assert!(rejected.message().contains(needle), "{needle}: {rejected}");
    }

    // 32 km requires the 4096 px class.
    let dir = valid_mod();
    write_region(
        dir.path(),
        "superflat",
        &region_toml("superflat"),
        "superflat-city",
        &city_toml("superflat-city")
            .replace("widthMeters = 8192", "widthMeters = 32768")
            .replace("heightMeters = 8192", "heightMeters = 32768"),
    );
    let rejected = rejection(dir.path());
    assert_eq!(rejected.rule(), RuleId::RasterClassMismatch, "{rejected}");
    for needle in ["1024", "4096", "side_meters=32768"] {
        assert!(rejected.message().contains(needle), "{needle}: {rejected}");
    }

    // 8192 px is the future 64 km rung, not accepted at 8 km.
    let dir = valid_mod();
    write_region(
        dir.path(),
        "superflat",
        &region_toml("superflat"),
        "superflat-city",
        &city_toml("superflat-city")
            .replace("rasterWidth = 1024", "rasterWidth = 8192")
            .replace("rasterHeight = 1024", "rasterHeight = 8192"),
    );
    let rejected = rejection(dir.path());
    assert_eq!(rejected.rule(), RuleId::RasterClassMismatch, "{rejected}");
}

#[test]
fn a_32km_city_accepts_the_4096px_class_and_its_policy_matched_rasters_table() {
    let dir = valid_mod();
    write_region(
        dir.path(),
        "superflat",
        &region_toml("superflat"),
        "superflat-city",
        &city_toml("superflat-city")
            .replace("widthMeters = 8192", "widthMeters = 32768")
            .replace("heightMeters = 8192", "heightMeters = 32768")
            .replace("rasterWidth = 1024", "rasterWidth = 4096")
            .replace("rasterHeight = 1024", "rasterHeight = 4096")
            .replace("\"deposits.ore\" = 1024", "\"deposits.ore\" = 4096"),
    );
    let region = only_region(dir.path());
    assert_eq!(region.cities[0].raster_width, 4096);
    assert_eq!(region.cities[0].profile().side_meters(), 32_768);
    assert!(
        !region.cities[0].rasters.contains_key("terrain.height"),
        "per-city terrain.height is retired"
    );
    assert_eq!(region.cities[0].rasters["deposits.ore"], 4096);
}

#[test]
fn supplied_rasters_with_mismatched_extents_name_file_class_and_observed_size() {
    let dir = valid_mod();
    write(
        dir.path(),
        "regions/superflat/cities/superflat-city/control.png",
        &grayscale16_png(512, 512),
    );
    let rejected = rejection(dir.path());
    assert_eq!(rejected.rule(), RuleId::RasterExtentMismatch, "{rejected}");
    assert_eq!(
        rejected.location(),
        "regions/superflat/cities/superflat-city/control.png"
    );
    for needle in [
        "control.png",
        "1024×1024 px",
        "512×512 px",
        "never rescaled",
    ] {
        assert!(rejected.message().contains(needle), "{needle}: {rejected}");
    }

    // Region-scale terrain.png is checked against the region's derived class too.
    let dir = valid_mod();
    write(
        dir.path(),
        "regions/superflat/terrain.png",
        &grayscale16_png(512, 512),
    );
    let rejected = rejection(dir.path());
    assert_eq!(rejected.rule(), RuleId::RasterExtentMismatch, "{rejected}");
    assert_eq!(rejected.location(), "regions/superflat/terrain.png");

    // Deposit masks follow the city's declared class exactly.
    let dir = valid_mod();
    write(
        dir.path(),
        "regions/superflat/cities/superflat-city/masks/coal.png",
        &grayscale16_png(256, 256),
    );
    let rejected = rejection(dir.path());
    assert_eq!(rejected.rule(), RuleId::RasterExtentMismatch, "{rejected}");
    assert_eq!(
        rejected.location(),
        "regions/superflat/cities/superflat-city/masks/coal.png"
    );
}

#[test]
fn supplied_rasters_must_be_lossless_16_bit_greyscale_png() {
    // 8-bit greyscale is not L16.
    let dir = valid_mod();
    write(
        dir.path(),
        "regions/superflat/cities/superflat-city/control.png",
        &grayscale8_png(1024, 1024),
    );
    let rejected = rejection(dir.path());
    assert_eq!(rejected.rule(), RuleId::RasterFormat, "{rejected}");
    assert!(
        rejected.message().contains("8-bit greyscale") || rejected.message().contains("Grayscale"),
        "{rejected}"
    );

    // 16-bit RGB is not single-channel.
    let dir = valid_mod();
    write(
        dir.path(),
        "regions/superflat/cities/superflat-city/control.png",
        &rgb16_png(1024, 1024),
    );
    let rejected = rejection(dir.path());
    assert_eq!(rejected.rule(), RuleId::RasterFormat, "{rejected}");
    assert!(rejected.message().contains("single-channel"), "{rejected}");

    // A non-PNG payload is refused as a format error, not decoded or rescaled.
    let dir = valid_mod();
    write(
        dir.path(),
        "regions/superflat/cities/superflat-city/control.png",
        b"not a png",
    );
    let rejected = rejection(dir.path());
    assert_eq!(rejected.rule(), RuleId::RasterFormat, "{rejected}");
    assert!(rejected.message().contains("not a valid PNG"), "{rejected}");
}

#[test]
fn decoded_blocks_are_checked_for_exact_word_count_and_the_65534_range() {
    assert_eq!(MAX_RASTER_WORD, 65_534);
    validate_raster_words(2, 2, &[0, 65_534, 7, 9], "control.png").expect("valid block");
    let range = validate_raster_words(2, 2, &[0, 65_535, 7, 9], "control.png")
        .expect_err("65535 is not an authored word");
    assert_eq!(range.rule(), RuleId::RasterWordRange, "{range}");
    assert!(range.message().contains("word[1] = 65535"), "{range}");
    let size = validate_raster_words(2, 2, &[0, 1, 2], "control.png")
        .expect_err("short block is refused, never rescaled");
    assert_eq!(size.rule(), RuleId::RasterExtentMismatch, "{size}");
    assert!(size.message().contains("3 words"), "{size}");
    assert!(size.message().contains("4 words"), "{size}");
}
