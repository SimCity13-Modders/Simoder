#![forbid(unsafe_code)]

//! Runtime unit-template extraction contract: configured game-data directory, Caspiar TGI
//! matching, missing/corrupt game-data errors and cache invalidation when the directory changes.
//!
//! One test function keeps the process-wide `SimCityData` configuration deterministic; error
//! cases operate on explicit directories through `extract_unit_templates(Some(dir))`.

mod common;

use std::fs;

use common::game_data::{ensure_game_data, using_real_game_data};
use common::symbols::type_id;
use simoder_core::Tgi;
use simoder_formats::build_resource_overlay;
use simoder_mods::schema4::{
    CITY_UNITS_RAW_BYTES, CITY_UNITS_RAW_SHA256, CITY_ZONES_STOCK_RAW_BYTES,
    CITY_ZONES_STOCK_RAW_SHA256, REGION_ZONES_STOCK_RAW_BYTES, REGION_ZONES_STOCK_RAW_SHA256,
    TEMPLATE_RECORDS, UnitError, configure_game_data_dir, configured_game_data_dir,
    donor_city_units_raw, donor_city_zones_stock, donor_region_zones_stock,
    extract_state_template_blocks, extract_unit_templates, sha256_hex, template,
};

#[test]
fn runtime_template_extraction_and_game_data_errors() {
    // No explicit directory: resolves the configured/environment directory when one is set;
    // otherwise it reports an actionable configuration error.
    match configured_game_data_dir() {
        Some(configured) => {
            let from_none = extract_unit_templates(None).expect("configured directory resolves");
            let from_some =
                extract_unit_templates(Some(&configured)).expect("explicit directory resolves");
            assert_eq!(from_none, from_some);
        }
        None => match extract_unit_templates(None) {
            Err(UnitError::GameDataUnavailable(message)) => {
                assert!(message.contains("configure SimCityData"), "{message}");
                assert!(message.contains("SIMODER_SIMCITY_DATA_DIR"), "{message}");
            }
            other => panic!("expected GameDataUnavailable, got {other:?}"),
        },
    }

    // Missing directory.
    let missing = tempfile::tempdir().unwrap().path().join("absent");
    match extract_unit_templates(Some(&missing)) {
        Err(UnitError::GameDataUnavailable(message)) => {
            assert!(message.contains("does not exist"), "{message}");
        }
        other => panic!("expected GameDataUnavailable, got {other:?}"),
    }

    // Directory with no packages.
    let empty = tempfile::tempdir().unwrap();
    match extract_unit_templates(Some(empty.path())) {
        Err(UnitError::GameDataUnavailable(message)) => {
            assert!(message.contains("no *.package files"), "{message}");
        }
        other => panic!("expected GameDataUnavailable, got {other:?}"),
    }

    // Unreadable package.
    let corrupt = tempfile::tempdir().unwrap();
    fs::write(corrupt.path().join("SimCityDataEP1.package"), b"not a dbpf").unwrap();
    match extract_unit_templates(Some(corrupt.path())) {
        Err(UnitError::GameDataUnavailable(message)) => {
            assert!(message.contains("no readable *.package"), "{message}");
        }
        other => panic!("expected GameDataUnavailable, got {other:?}"),
    }

    // Valid DBPF package that lacks the Caspiar EGB state TGIs: the error lists every missing TGI.
    let unrelated = tempfile::tempdir().unwrap();
    let package = build_resource_overlay(&[(
        Tgi {
            type_id: type_id("type.prop"),
            group: 0x1111_2222,
            instance: 0x3333_4444,
        },
        vec![1, 2, 3],
    )])
    .unwrap();
    fs::write(unrelated.path().join("SimCityDataEP1.package"), package).unwrap();
    match extract_unit_templates(Some(unrelated.path())) {
        Err(UnitError::GameDataUnavailable(message)) => {
            assert!(
                message.contains("08068AED:C240A090:7439CB9C"),
                "missing TGI list: {message}"
            );
            assert!(
                message.contains("031BDB87") && message.contains("031BDB89"),
                "missing TGI list: {message}"
            );
        }
        other => panic!("expected GameDataUnavailable, got {other:?}"),
    }

    // The state-template sources use the same provider and fail closed naming every missing TGI.
    match extract_state_template_blocks(Some(unrelated.path())) {
        Err(UnitError::GameDataUnavailable(message)) => {
            assert!(
                message.contains("08068AED:EE6D27AF:031BDB89"),
                "missing state-template TGI list: {message}"
            );
            assert!(
                message.contains("08068AED:DACB5A49:031BDB87")
                    && message.contains("08068AED:DACB5A49:7439CB9C"),
                "missing zones-stock TGI list: {message}"
            );
        }
        other => panic!("expected GameDataUnavailable, got {other:?}"),
    }
    match extract_state_template_blocks(Some(empty.path())) {
        Err(UnitError::GameDataUnavailable(message)) => {
            assert!(message.contains("no *.package files"), "{message}");
        }
        other => panic!("expected GameDataUnavailable, got {other:?}"),
    }

    // Real (installed/fixture) or synthetic test package: the extractor returns the twelve records in
    // TEMPLATE_RECORDS order and `template()` serves the same data.
    let _ = ensure_game_data();
    let effective = configured_game_data_dir().expect("test helper configures SimCityData");
    let records = extract_unit_templates(Some(&effective)).expect("extract templates");
    // `None` resolves the configured directory (the runtime path), matching explicit extraction.
    let configured = extract_unit_templates(None).expect("configured directory used for None");
    assert_eq!(configured, records);
    assert_eq!(records.len(), TEMPLATE_RECORDS.len());
    for (record, &(family, variant, _, _)) in records.iter().zip(TEMPLATE_RECORDS.iter()) {
        assert_eq!((record.0, record.1), (family, variant));
        assert_eq!(record.2.id, family);
        let served = template(family, variant).expect("template served");
        assert_eq!(served, record.2, "template() matches direct extraction");
    }
    assert!(matches!(
        template(0x1234_5678, 0),
        Err(UnitError::MissingTemplate { .. })
    ));

    // Runtime state-template blocks: lengths always match the shipped layout; the SHA-256 pins are
    // real-game-data parity assertions (the synthetic package carries authored non-EA bytes).
    let blocks = extract_state_template_blocks(Some(&effective)).expect("extract state templates");
    assert_eq!(blocks.city_units_raw.len(), CITY_UNITS_RAW_BYTES);
    assert_eq!(blocks.city_zones_stock.len(), CITY_ZONES_STOCK_RAW_BYTES);
    assert_eq!(
        blocks.region_zones_stock.len(),
        REGION_ZONES_STOCK_RAW_BYTES
    );
    if using_real_game_data() {
        assert_eq!(sha256_hex(&blocks.city_units_raw), CITY_UNITS_RAW_SHA256);
        assert_eq!(
            sha256_hex(&blocks.city_zones_stock),
            CITY_ZONES_STOCK_RAW_SHA256
        );
        assert_eq!(
            sha256_hex(&blocks.region_zones_stock),
            REGION_ZONES_STOCK_RAW_SHA256
        );
    }
    let from_none = extract_state_template_blocks(None).expect("configured state templates");
    assert_eq!(from_none, blocks);
    assert_eq!(
        donor_city_units_raw().expect("cached units"),
        blocks.city_units_raw
    );
    assert_eq!(
        donor_city_zones_stock().expect("cached city stock"),
        blocks.city_zones_stock
    );
    assert_eq!(
        donor_region_zones_stock().expect("cached region stock"),
        blocks.region_zones_stock
    );

    // Cache key: changing the configured directory invalidates the cached template set and fails
    // closed on a directory without game data; restoring the source recovers templates.
    configure_game_data_dir(empty.path());
    assert!(matches!(
        template(0x0EAA_3965, 0),
        Err(UnitError::GameDataUnavailable(_))
    ));
    assert!(matches!(
        donor_city_units_raw(),
        Err(UnitError::GameDataUnavailable(_))
    ));
    assert!(matches!(
        donor_city_zones_stock(),
        Err(UnitError::GameDataUnavailable(_))
    ));
    assert!(matches!(
        donor_region_zones_stock(),
        Err(UnitError::GameDataUnavailable(_))
    ));
    configure_game_data_dir(&effective);
    assert!(template(0x0EAA_3965, 0).is_ok());
    assert!(donor_city_units_raw().is_ok());
}
