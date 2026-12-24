//! Integration tests for Schema 4 deposit masks and per-city claim amounts
//! (ADR-0004 "Rasters" / ADR-0005 §4).

mod common;

use common::schema4::*;
use common::symbols::deposit_instance;
use simoder_mods::schema4::{
    CityDeposits, ClaimRatings, DepositKind, RETAIL_MAX_CLAIM_RATING, RuleId, resolve_role,
    summarize_deposit_words,
};

const CLASS: u32 = 1024;

/// A `1024 × 1024` mask whose words are all zero except the given `(index, value)` cells.
fn mask_with(values: &[(usize, u16)]) -> Vec<u16> {
    let mut words = vec![0_u16; (CLASS * CLASS) as usize];
    for (index, value) in values {
        words[*index] = *value;
    }
    words
}

fn write_mask(dir: &std::path::Path, name: &str, words: &[u16]) {
    write(
        dir,
        &format!("regions/superflat/cities/superflat-city/masks/{name}"),
        &grayscale16_png_words(CLASS, CLASS, words),
    );
}

#[test]
fn synthetic_blocks_produce_sums_coverage_and_rating_inputs() {
    // 2×2 block: total = 0 + 65534 + 100 + 200 = 65834; 3 of 4 cells are non-zero.
    let block = summarize_deposit_words(DepositKind::Coal, 2, 2, &[0, 65_534, 100, 200], "block")
        .expect("valid synthetic block");
    assert_eq!(block.kind, DepositKind::Coal);
    assert_eq!(block.role, "city.deposits.coal");
    assert_eq!(block.native_instance, deposit_instance("deposit.coal"));
    assert_eq!(block.cells, 4);
    assert_eq!(block.total, 65_834);
    assert_eq!(block.nonzero, 3);
    assert_eq!(block.min, 0);
    assert_eq!(block.max, 65_534);
    assert_eq!(block.mean(), 65_834.0 / 4.0);
    assert_eq!(block.coverage_percent(), 75.0);
    assert!(block.has_amount());

    let rating = block.rating_input();
    assert_eq!(rating.kind, DepositKind::Coal);
    assert_eq!(rating.role, "city.deposits.coal");
    assert_eq!(rating.total, 65_834);
    assert_eq!(rating.nonzero, 3);
    assert_eq!(rating.cells, 4);
    assert_eq!(rating.max, 65_534);
    assert_eq!(rating.mean, 65_834.0 / 4.0);
    assert_eq!(rating.coverage_percent, 75.0);
    assert!(rating.has_amount());

    // The dictionary stays the single owner of the native deposit ids.
    for (kind, symbol) in [
        (DepositKind::Coal, "deposit.coal"),
        (DepositKind::Ore, "deposit.ore"),
        (DepositKind::Oil, "deposit.oil"),
        (DepositKind::Water, "deposit.water"),
    ] {
        let instance = deposit_instance(symbol);
        assert_eq!(kind.native_instance(), Some(instance), "{kind:?}");
        assert_eq!(
            resolve_role(kind.role())
                .expect("dictionary role")
                .deposit_map_instance(),
            Some(instance),
            "{}",
            kind.role()
        );
    }

    // An all-zero layer has no amount and no claim entry, but keeps its raw rating input.
    let empty = summarize_deposit_words(DepositKind::Ore, 2, 2, &[0, 0, 0, 0], "zero")
        .expect("zero block is valid");
    assert_eq!(empty.total, 0);
    assert_eq!(empty.nonzero, 0);
    assert_eq!(empty.max, 0);
    assert!(!empty.has_amount());
    assert_eq!(empty.coverage_percent(), 0.0);
    assert!(!empty.rating_input().has_amount());

    let summary = CityDeposits {
        city: "synthetic".to_string(),
        layers: vec![block, empty],
    };
    assert_eq!(summary.layers.len(), 2);
    assert_eq!(summary.total(), 65_834);
    assert_eq!(summary.nonzero(), 3);
    assert_eq!(summary.cells(), 8);
    assert_eq!(summary.coverage_percent(), 37.5);
    assert!(summary.layer(DepositKind::Coal).is_some());
    assert!(summary.layer(DepositKind::Oil).is_none());
    assert_eq!(
        summary.rating_inputs().len(),
        2,
        "raw inputs include zero layers"
    );
    assert_eq!(
        summary.claim_amounts().len(),
        1,
        "zero layers show no claim amount"
    );
    assert_eq!(summary.claim_amounts()[0].kind, DepositKind::Coal);
}

#[test]
fn authored_masks_compute_per_kind_amounts_on_the_city_summary() {
    let dir = valid_mod();
    let coal_words = mask_with(&[(0, 100), (1, 200), (2, 300)]);
    let ore_words = mask_with(&[(0, 65_534)]);
    write_mask(dir.path(), "coal.png", &coal_words);
    write_mask(dir.path(), "ore.png", &ore_words);

    let region = only_region(dir.path());
    let city = &region.cities[0];
    // Declared roles are unchanged; amounts come from the present masks in canonical order.
    assert_eq!(
        city.deposits
            .iter()
            .map(|layer| layer.role)
            .collect::<Vec<_>>(),
        ["city.deposits.coal", "city.deposits.ore"]
    );
    let amounts = &city.deposit_amounts;
    assert_eq!(amounts.city, "superflat-city");
    assert_eq!(
        amounts
            .layers
            .iter()
            .map(|layer| layer.kind)
            .collect::<Vec<_>>(),
        [DepositKind::Coal, DepositKind::Ore]
    );

    let coal = amounts.layer(DepositKind::Coal).expect("coal mask");
    assert_eq!(coal.native_instance, deposit_instance("deposit.coal"));
    assert_eq!(coal.cells, u64::from(CLASS) * u64::from(CLASS));
    assert_eq!(coal.total, 600);
    assert_eq!(coal.nonzero, 3);
    assert_eq!(coal.min, 0);
    assert_eq!(coal.max, 300);
    assert_eq!(
        coal.mean(),
        600.0 / (u64::from(CLASS) * u64::from(CLASS)) as f64
    );
    assert_eq!(
        coal.coverage_percent(),
        3.0 / (u64::from(CLASS) * u64::from(CLASS)) as f64 * 100.0
    );

    let ore = amounts.layer(DepositKind::Ore).expect("ore mask");
    assert_eq!(ore.native_instance, deposit_instance("deposit.ore"));
    assert_eq!(ore.total, 65_534);
    assert_eq!(ore.nonzero, 1);
    assert_eq!(ore.min, 0);
    assert_eq!(ore.max, 65_534);

    let cells = u64::from(CLASS) * u64::from(CLASS);
    assert_eq!(amounts.total(), 600 + 65_534);
    assert_eq!(amounts.nonzero(), 4);
    assert_eq!(amounts.cells(), cells * 2);
    assert_eq!(amounts.coverage_percent(), 4.0 / (cells * 2) as f64 * 100.0);
    let claims = amounts.claim_amounts();
    assert_eq!(claims.len(), 2);
    assert_eq!(claims[0].kind, DepositKind::Coal);
    assert_eq!(claims[0].total, 600);
    assert_eq!(claims[1].kind, DepositKind::Ore);
    assert_eq!(claims[1].total, 65_534);

    // A maskless city reports no layers and no claim amounts.
    let maskless = valid_mod();
    let region = only_region(maskless.path());
    let amounts = &region.cities[0].deposit_amounts;
    assert!(amounts.is_empty());
    assert_eq!(amounts.total(), 0);
    assert_eq!(amounts.cells(), 0);
    assert_eq!(amounts.coverage_percent(), 0.0);
    assert!(amounts.rating_inputs().is_empty());
    assert!(amounts.claim_amounts().is_empty());
}

#[test]
fn mask_extent_mismatch_word_range_and_format_are_rejected() {
    // Wrong extent: 512² mask on an 8 km city whose declared class is 1024 px.
    let dir = valid_mod();
    write(
        dir.path(),
        "regions/superflat/cities/superflat-city/masks/coal.png",
        &grayscale16_png(512, 512),
    );
    let rejected = rejection(dir.path());
    assert_eq!(rejected.rule(), RuleId::RasterExtentMismatch, "{rejected}");
    assert_eq!(
        rejected.location(),
        "regions/superflat/cities/superflat-city/masks/coal.png"
    );
    for needle in ["coal.png", "1024×1024 px", "512×512 px", "never rescaled"] {
        assert!(rejected.message().contains(needle), "{needle}: {rejected}");
    }

    // Word 65535 is outside the authored 0..=65534 range.
    let dir = valid_mod();
    let mut words = mask_with(&[(5, 65_535)]);
    words[0] = 0;
    write_mask(dir.path(), "coal.png", &words);
    let rejected = rejection(dir.path());
    assert_eq!(rejected.rule(), RuleId::RasterWordRange, "{rejected}");
    assert_eq!(
        rejected.location(),
        "regions/superflat/cities/superflat-city/masks/coal.png"
    );
    assert!(rejected.message().contains("word[5] = 65535"), "{rejected}");
    assert!(rejected.message().contains("0..=65534"), "{rejected}");

    // An 8-bit greyscale mask is not L16.
    let dir = valid_mod();
    write(
        dir.path(),
        "regions/superflat/cities/superflat-city/masks/coal.png",
        &grayscale8_png(CLASS, CLASS),
    );
    let rejected = rejection(dir.path());
    assert_eq!(rejected.rule(), RuleId::RasterFormat, "{rejected}");
}

#[test]
fn unknown_deposit_role_and_undeclared_masks_are_rejected() {
    // `masks/gold.png` names `city.deposits.gold`, which dictionary v1 does not define.
    let dir = valid_mod();
    write_mask(dir.path(), "gold.png", &mask_with(&[]));
    let rejected = rejection(dir.path());
    assert_eq!(rejected.rule(), RuleId::UnknownRole, "{rejected}");
    assert_eq!(
        rejected.location(),
        "regions/superflat/cities/superflat-city/masks/gold.png"
    );
    assert!(
        rejected.message().contains("city.deposits.gold"),
        "{rejected}"
    );
    assert!(rejected.message().contains("dictionary v1"), "{rejected}");

    // Declared only coal, but the city ships an ore mask.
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
    write_mask(dir.path(), "ore.png", &mask_with(&[(0, 1)]));
    let rejected = rejection(dir.path());
    assert_eq!(rejected.rule(), RuleId::DepositMaskUndeclared, "{rejected}");
    for needle in ["ore.png", "city.deposits.ore", "not declared"] {
        assert!(rejected.message().contains(needle), "{needle}: {rejected}");
    }

    // No `deposits` declared at all: the mask has nowhere to be claimed from.
    let dir = valid_mod();
    write_region(
        dir.path(),
        "superflat",
        &region_toml("superflat"),
        "superflat-city",
        &city_toml("superflat-city").replace(
            "deposits = [\"city.deposits.coal\", \"city.deposits.ore\"]",
            "deposits = []",
        ),
    );
    write_mask(dir.path(), "coal.png", &mask_with(&[(0, 1)]));
    let rejected = rejection(dir.path());
    assert_eq!(rejected.rule(), RuleId::DepositMaskUndeclared, "{rejected}");
}

#[test]
fn a_declared_deposit_without_a_mask_contributes_no_layer() {
    // Default fixture declares coal + ore but ships no masks: valid, no amounts.
    let dir = valid_mod();
    let region = only_region(dir.path());
    assert!(region.cities[0].deposit_amounts.is_empty());
    assert!(region.cities[0].deposit_amounts.claim_amounts().is_empty());

    // Only the water mask is present: one layer, canonical water identity.
    let dir = valid_mod();
    write_region(
        dir.path(),
        "superflat",
        &region_toml("superflat"),
        "superflat-city",
        &city_toml("superflat-city").replace(
            "deposits = [\"city.deposits.coal\", \"city.deposits.ore\"]",
            "deposits = [\"city.deposits.coal\", \"city.deposits.water\"]",
        ),
    );
    write_mask(dir.path(), "water.png", &mask_with(&[(0, 42)]));
    let region = only_region(dir.path());
    let amounts = &region.cities[0].deposit_amounts;
    assert_eq!(amounts.layers.len(), 1);
    let water = amounts.layer(DepositKind::Water).expect("water mask");
    assert_eq!(water.native_instance, deposit_instance("deposit.water"));
    assert_eq!(water.total, 42);
    assert_eq!(water.nonzero, 1);
    assert_eq!(water.max, 42);
}

fn layer(kind: DepositKind, words: &[u16]) -> simoder_mods::schema4::DepositAmounts {
    summarize_deposit_words(kind, 4, 4, words, "test/mask").expect("valid 4x4 mask")
}

#[test]
fn claim_card_ratings_project_mask_means_onto_the_retail_0_to_3_scale() {
    assert_eq!(RETAIL_MAX_CLAIM_RATING, 3);

    // Flat full mask (every word 65534, as in the shipped SuperFlat masks) → maximum rating.
    let full = layer(DepositKind::Coal, &[65_534; 16]);
    assert_eq!(full.claim_rating(), 3);

    // An all-zero mask carries no amount → rating 0 (the retail "no deposit" convention).
    let zero = layer(DepositKind::Ore, &[0; 16]);
    assert!(!zero.has_amount());
    assert_eq!(zero.claim_rating(), 0);

    // Mean 1/3 of the word ceiling → 1; mean 2/3 → 2; mean 1/2 rounds to 2.
    let mut one_third = vec![0_u16; 16];
    for word in one_third.iter_mut().take(5) {
        *word = 65_534;
    }
    // 5/16 = 0.3125 → 3×0.3125 = 0.9375, rounds to 1 and is clamped to at least 1.
    assert_eq!(layer(DepositKind::Coal, &one_third).claim_rating(), 1);

    let mut two_thirds = vec![65_534_u16; 16];
    for word in two_thirds.iter_mut().skip(11) {
        *word = 0;
    }
    // 11/16 = 0.6875 → 3×0.6875 = 2.0625 → 2.
    assert_eq!(layer(DepositKind::Oil, &two_thirds).claim_rating(), 2);

    let half = layer(
        DepositKind::Water,
        &[
            65_534, 65_534, 65_534, 65_534, 65_534, 65_534, 65_534, 65_534, 0, 0, 0, 0, 0, 0, 0, 0,
        ],
    );
    assert_eq!(half.claim_rating(), 2);

    // A sparse/varied mask (one small word) still shows presence as one bar, never 0.
    let sparse = layer(
        DepositKind::Ore,
        &[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 100],
    );
    assert!(sparse.has_amount());
    assert_eq!(sparse.claim_rating(), 1);
}

#[test]
fn city_claim_ratings_cover_all_four_resources_and_zero_absent_or_empty_layers() {
    // Coal flat full, ore all-zero, oil 2/3, water absent → (3, 0, 2, 0).
    let mut oil = vec![65_534_u16; 16];
    for word in oil.iter_mut().skip(11) {
        *word = 0;
    }
    let deposits = CityDeposits {
        city: "superflat-city".to_string(),
        layers: vec![
            layer(DepositKind::Coal, &[65_534; 16]),
            layer(DepositKind::Ore, &[0; 16]),
            layer(DepositKind::Oil, &oil),
        ],
    };
    let ratings = deposits.claim_ratings();
    assert_eq!(
        ratings,
        ClaimRatings {
            coal: 3,
            ore: 0,
            oil: 2,
            water: 0,
        }
    );
    assert_eq!(ratings.rating(DepositKind::Coal), 3);
    assert_eq!(ratings.rating(DepositKind::Ore), 0);
    assert_eq!(ratings.rating(DepositKind::Oil), 2);
    assert_eq!(ratings.rating(DepositKind::Water), 0);
    assert!(!ratings.is_zero());
    // Only non-zero layers carry a claim amount; the zero ore layer is excluded.
    assert_eq!(deposits.claim_amounts().len(), 2);

    // No masks at all: every resource is 0-rated.
    let empty = CityDeposits::empty("maskless");
    assert_eq!(empty.claim_ratings(), ClaimRatings::ZERO);
    assert!(empty.claim_ratings().is_zero());
}

#[test]
fn authored_masks_feed_the_claim_ratings_end_to_end() {
    // Full flat coal mask → 3; ore mask with one third of the words set → 1; absent oil/water → 0.
    let mut ore_words = vec![0_u16; (CLASS * CLASS) as usize];
    let active = ore_words.len() / 3;
    for word in ore_words.iter_mut().take(active) {
        *word = 65_534;
    }
    let dir = valid_mod();
    write_mask(
        dir.path(),
        "coal.png",
        &vec![65_534_u16; (CLASS * CLASS) as usize],
    );
    write_mask(dir.path(), "ore.png", &ore_words);
    let region = only_region(dir.path());
    let amounts = &region.cities[0].deposit_amounts;
    assert_eq!(
        amounts.claim_ratings(),
        ClaimRatings {
            coal: 3,
            ore: 1,
            oil: 0,
            water: 0,
        }
    );
    assert_eq!(amounts.claim_amounts().len(), 2);
}
