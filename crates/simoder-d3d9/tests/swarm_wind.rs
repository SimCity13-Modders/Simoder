#![forbid(unsafe_code)]

//! Offline proof of the Swarm wind-arrow bounds expansion.
//!
//! The synthetic collection reproduces the retail `0xEA5118B0` framing the cursor walk expects:
//! a version-4 Swarm collection with one `DistributeComponent` section (`type_code = 13`,
//! `version = 5`, `3` records with `source_size = 1024.0f` at `+18` bytes) and one
//! `Swarm::cMapResource` section (`type_code = 0`, `version = 0`, `6` `135`-byte records with
//! `[-1024, -1024, +1024, +1024]` at `+21` bytes). Retail collections carry extra non-matching
//! records, which the extra-record test reproduces. No game installation is required except for
//! `retail_simcity_app_package_swarm_wind_expands_cleanly`, which returns early when the retail
//! package is absent.

use std::path::Path;

use dbpf::{OverlayEntry, ResourceId, write_uncompressed_overlay};
use sc_properties::swarm::SwarmCollection;
use simoder_core::{Digest, Sha256};
use simoder_d3d9::resource_bridge::swarm_wind::{
    SWARM_EFFECT_COLLECTION_TYPE_ID, SWARM_WIND_GROUPS, SWARM_WIND_INSTANCE_ID,
    build_swarm_wind_raw_resources, expand_swarm_wind_bounds,
};
use simoder_mods::RawResourceOperation;

/// Byte width of one synthetic `DistributeComponent` record.
const DISTRIBUTE_RECORD_BYTES: usize = 231;
/// Byte width of one `Swarm::cMapResource` record.
const MAP_RECORD_BYTES: usize = 135;

/// Synthetic collection bytes plus offsets used by the fail-closed mutation tests.
struct SwarmFixture {
    bytes: Vec<u8>,
    distribute_version_at: usize,
    distribute_count_at: usize,
    distribute_payload_offset: usize,
    map_version_at: usize,
    map_count_at: usize,
    map_payload_offset: usize,
}

fn push_section_header(
    bytes: &mut Vec<u8>,
    type_code: u16,
    version: u16,
    count: u32,
    payload_len: usize,
) -> (usize, usize, usize, usize) {
    let version_at = bytes.len() + 2;
    bytes.extend_from_slice(&type_code.to_be_bytes());
    bytes.extend_from_slice(&version.to_be_bytes());
    let size_at = bytes.len();
    bytes.extend_from_slice(&((4 + payload_len) as u32).to_be_bytes());
    let count_at = bytes.len();
    bytes.extend_from_slice(&count.to_be_bytes());
    let payload_offset = bytes.len();
    (version_at, size_at, count_at, payload_offset)
}

/// Build one valid synthetic Swarm collection with the retail distribute/map layout.
fn synthetic_swarm_collection() -> SwarmFixture {
    synthetic_swarm_collection_with(
        &[1024.0_f32; 3],
        &[[-1024.0_f32, -1024.0, 1024.0, 1024.0]; 6],
    )
}

/// Build one synthetic Swarm collection with the given per-record distribute sizes and map bounds.
fn synthetic_swarm_collection_with(
    distribute_sizes: &[f32],
    map_bounds: &[[f32; 4]],
) -> SwarmFixture {
    let mut bytes = Vec::new();
    // Collection version 4 (`SwarmCollection::parse`).
    bytes.extend_from_slice(&4u16.to_be_bytes());

    let distribute_payload_len = distribute_sizes.len() * DISTRIBUTE_RECORD_BYTES;
    let (distribute_version_at, distribute_size_at, distribute_count_at, distribute_payload_offset) =
        push_section_header(
            &mut bytes,
            13,
            5,
            distribute_sizes.len() as u32,
            distribute_payload_len,
        );
    for source_size in distribute_sizes {
        bytes.extend_from_slice(&[0u8; 18]);
        bytes.extend_from_slice(&source_size.to_be_bytes());
        bytes.extend_from_slice(&[0u8; 54]);
        // `array(4, 4)`: count 0 + 4-byte tail.
        bytes.extend_from_slice(&0u32.to_be_bytes());
        bytes.extend_from_slice(&[0u8; 4]);
        // 3 × `array(4, 0)`: count 0.
        for _ in 0..3 {
            bytes.extend_from_slice(&0u32.to_be_bytes());
        }
        bytes.extend_from_slice(&[0u8; 24]);
        // `array(12, 12)`: count 0 + 12-byte tail.
        bytes.extend_from_slice(&0u32.to_be_bytes());
        bytes.extend_from_slice(&[0u8; 12]);
        // `array(4, 4)`: count 0 + 4-byte tail.
        bytes.extend_from_slice(&0u32.to_be_bytes());
        bytes.extend_from_slice(&[0u8; 4]);
        // `surfaces` count 0, then the trailing 83 bytes of the record.
        bytes.extend_from_slice(&0u32.to_be_bytes());
        bytes.extend_from_slice(&[0u8; 83]);
    }
    assert_eq!(
        bytes.len() - distribute_payload_offset,
        distribute_payload_len
    );
    bytes[distribute_size_at..distribute_size_at + 4]
        .copy_from_slice(&((4 + distribute_payload_len) as u32).to_be_bytes());
    bytes.extend_from_slice(&u16::MAX.to_be_bytes());

    let map_payload_len = map_bounds.len() * MAP_RECORD_BYTES;
    let (map_version_at, map_size_at, map_count_at, map_payload_offset) =
        push_section_header(&mut bytes, 0, 0, map_bounds.len() as u32, map_payload_len);
    for bounds in map_bounds {
        let record_start = bytes.len();
        bytes.resize(record_start + MAP_RECORD_BYTES, 0);
        let bounds_at = record_start + 21;
        for (component, value) in bounds.iter().enumerate() {
            bytes[bounds_at + component * 4..bounds_at + component * 4 + 4]
                .copy_from_slice(&value.to_be_bytes());
        }
    }
    assert_eq!(bytes.len() - map_payload_offset, map_payload_len);
    bytes[map_size_at..map_size_at + 4]
        .copy_from_slice(&((4 + map_payload_len) as u32).to_be_bytes());
    bytes.extend_from_slice(&u16::MAX.to_be_bytes());

    // One visual effect version, zero visual effects, empty exports/imports.
    bytes.extend_from_slice(&1u16.to_be_bytes());
    bytes.extend_from_slice(&0u32.to_be_bytes());
    bytes.extend_from_slice(&u32::MAX.to_be_bytes());
    bytes.extend_from_slice(&0u32.to_be_bytes());
    bytes.extend_from_slice(&0u32.to_be_bytes());

    SwarmFixture {
        bytes,
        distribute_version_at,
        distribute_count_at,
        distribute_payload_offset,
        map_version_at,
        map_count_at,
        map_payload_offset,
    }
}

/// Read the big-endian `f32` at `at`.
fn read_be_f32(bytes: &[u8], at: usize) -> f32 {
    f32::from_be_bytes(bytes[at..at + 4].try_into().expect("four bytes"))
}

/// Assert every distribute source size and map bound carries `half_extent`.
fn assert_expanded_bounds(bytes: &[u8], fixture: &SwarmFixture, half_extent: f32) {
    for index in 0..3 {
        let at = fixture.distribute_payload_offset + index * DISTRIBUTE_RECORD_BYTES + 18;
        assert_eq!(read_be_f32(bytes, at), half_extent, "distribute {index}");
    }
    for index in 0..6 {
        let at = fixture.map_payload_offset + index * MAP_RECORD_BYTES + 21;
        for (component, expected) in [-half_extent, -half_extent, half_extent, half_extent]
            .into_iter()
            .enumerate()
        {
            assert_eq!(
                read_be_f32(bytes, at + component * 4),
                expected,
                "map {index} component {component}"
            );
        }
    }
}

/// Whether one source size matches the retail `1024.0` value within the `1e-3` tolerance.
fn matches_retail_source_size(value: f32) -> bool {
    (value - 1024.0).abs() < 1e-3
}

/// Whether one map bounds quad matches the retail `[-1024, -1024, 1024, 1024]` values.
fn matches_retail_map_bounds(bounds: &[f32; 4]) -> bool {
    bounds
        .iter()
        .zip([-1024.0_f32, -1024.0, 1024.0, 1024.0])
        .all(|(value, expected)| (value - expected).abs() < 1e-3)
}

#[test]
fn valid_collection_expands_1024_to_4096_and_round_trips() {
    let fixture = synthetic_swarm_collection();
    let before =
        SwarmCollection::parse(&fixture.bytes).expect("synthetic retail collection parses");
    assert_eq!(before.components.len(), 1);
    assert_eq!(before.resources.len(), 1);
    assert_expanded_bounds(&fixture.bytes, &fixture, 1024.0);

    let expanded = expand_swarm_wind_bounds(&fixture.bytes, 4096.0).expect("expansion succeeds");
    assert_eq!(expanded.len(), fixture.bytes.len(), "length-preserving");
    let after = SwarmCollection::parse(&expanded)
        .expect("expanded collection re-parses with SwarmCollection");
    assert_eq!(after.components, before.components);
    assert_eq!(after.resources, before.resources);
    assert_eq!(after.visual_effects, before.visual_effects);
    assert_eq!(after.exports, before.exports);
    assert_eq!(after.imports, before.imports);
    assert_expanded_bounds(&expanded, &fixture, 4096.0);

    // Every byte outside the 3 source sizes and 6 × 4 map bounds is untouched.
    let mut allowed = vec![false; fixture.bytes.len()];
    for index in 0..3 {
        let at = fixture.distribute_payload_offset + index * DISTRIBUTE_RECORD_BYTES + 18;
        allowed[at..at + 4].fill(true);
    }
    for index in 0..6 {
        let at = fixture.map_payload_offset + index * MAP_RECORD_BYTES + 21;
        allowed[at..at + 16].fill(true);
    }
    for (index, (old, new)) in fixture.bytes.iter().zip(&expanded).enumerate() {
        if !allowed[index] {
            assert_eq!(old, new, "unexpected change at byte {index}");
        }
    }
}

#[test]
fn extra_non_matching_records_stay_byte_identical_while_three_and_six_expand() {
    let distribute_sizes = [512.0_f32, 1024.0, 1024.002, 1024.0, -1024.0, 1024.0, 0.0];
    let map_bounds = [
        [-512.0_f32, -512.0, 512.0, 512.0],
        [-1024.0, -1024.0, 1024.0, 1024.0],
        [-1024.0, -1024.0, 1024.0, 1024.0],
        [-1024.0, -1024.0, 1024.0, 1024.0],
        [-1024.0, -1024.0, 1024.0, 1024.01],
        [-1024.0, -1024.0, 1024.0, 1024.0],
        [-1024.0, -1024.0, 1024.0, 1024.0],
        [-1024.0, -1024.0, 1024.0, 1024.0],
    ];
    let fixture = synthetic_swarm_collection_with(&distribute_sizes, &map_bounds);
    assert_eq!(
        distribute_sizes
            .iter()
            .filter(|v| matches_retail_source_size(**v))
            .count(),
        3
    );
    assert_eq!(
        map_bounds
            .iter()
            .filter(|b| matches_retail_map_bounds(b))
            .count(),
        6
    );

    let expanded = expand_swarm_wind_bounds(&fixture.bytes, 4096.0)
        .expect("collection with extra non-matching records expands");
    assert_eq!(expanded.len(), fixture.bytes.len(), "length-preserving");
    SwarmCollection::parse(&expanded).expect("expanded collection re-parses");

    let mut allowed = vec![false; fixture.bytes.len()];
    for (index, original) in distribute_sizes.iter().enumerate() {
        let at = fixture.distribute_payload_offset + index * DISTRIBUTE_RECORD_BYTES + 18;
        let expected = if matches_retail_source_size(*original) {
            allowed[at..at + 4].fill(true);
            4096.0
        } else {
            *original
        };
        assert_eq!(read_be_f32(&expanded, at), expected, "distribute {index}");
    }
    for (index, original) in map_bounds.iter().enumerate() {
        let at = fixture.map_payload_offset + index * MAP_RECORD_BYTES + 21;
        let expected = if matches_retail_map_bounds(original) {
            allowed[at..at + 16].fill(true);
            [-4096.0_f32, -4096.0, 4096.0, 4096.0]
        } else {
            *original
        };
        for (component, expected) in expected.into_iter().enumerate() {
            assert_eq!(
                read_be_f32(&expanded, at + component * 4),
                expected,
                "map {index} component {component}"
            );
        }
    }
    for (index, (old, new)) in fixture.bytes.iter().zip(&expanded).enumerate() {
        if !allowed[index] {
            assert_eq!(old, new, "unexpected change at byte {index}");
        }
    }
}

#[test]
fn invalid_half_extents_versions_and_counts_fail_closed() {
    let fixture = synthetic_swarm_collection();
    for half in [1024.0_f32, 1023.5, 0.0, -4096.0, f32::NAN, f32::INFINITY] {
        let error = expand_swarm_wind_bounds(&fixture.bytes, half).unwrap_err();
        assert!(
            error.contains("finite half extent above 1024"),
            "half={half}: {error}"
        );
    }

    // Unsupported distribute version.
    let mut bad_version = fixture.bytes.clone();
    bad_version[fixture.distribute_version_at..fixture.distribute_version_at + 2]
        .copy_from_slice(&4u16.to_be_bytes());
    let error = expand_swarm_wind_bounds(&bad_version, 4096.0).unwrap_err();
    assert!(error.contains("distribute version"), "{error}");

    // Mismatched distribute count (2 records declared while 3 are in the payload).
    let mut bad_distribute_count = fixture.bytes.clone();
    bad_distribute_count[fixture.distribute_count_at..fixture.distribute_count_at + 4]
        .copy_from_slice(&2u32.to_be_bytes());
    let error = expand_swarm_wind_bounds(&bad_distribute_count, 4096.0).unwrap_err();
    assert!(
        error.contains("distribute bounds contract mismatch"),
        "{error}"
    );

    // Unsupported map resource version.
    let mut bad_map_version = fixture.bytes.clone();
    bad_map_version[fixture.map_version_at..fixture.map_version_at + 2]
        .copy_from_slice(&1u16.to_be_bytes());
    let error = expand_swarm_wind_bounds(&bad_map_version, 4096.0).unwrap_err();
    assert!(error.contains("map resource version"), "{error}");

    // Mismatched map resource count (5 records declared against a 6-record payload).
    let mut bad_map_count = fixture.bytes.clone();
    bad_map_count[fixture.map_count_at..fixture.map_count_at + 4]
        .copy_from_slice(&5u32.to_be_bytes());
    let error = expand_swarm_wind_bounds(&bad_map_count, 4096.0).unwrap_err();
    assert!(
        error.contains("map resource payload size must be 675"),
        "{error}"
    );

    // One retail source size drifted from 1024.0, leaving only 2 matching records.
    let mut bad_source_size = fixture.bytes.clone();
    let source_at = fixture.distribute_payload_offset + 18;
    bad_source_size[source_at..source_at + 4].copy_from_slice(&512.0_f32.to_be_bytes());
    let error = expand_swarm_wind_bounds(&bad_source_size, 4096.0).unwrap_err();
    assert!(
        error.contains("distribute bounds contract mismatch: matched 2"),
        "{error}"
    );

    // One retail map bounds quad drifted from ±1024, leaving only 5 matching records.
    let mut bad_bounds = fixture.bytes.clone();
    let bounds_at = fixture.map_payload_offset + 21;
    bad_bounds[bounds_at..bounds_at + 4].copy_from_slice(&(-512.0_f32).to_be_bytes());
    let error = expand_swarm_wind_bounds(&bad_bounds, 4096.0).unwrap_err();
    assert!(
        error.contains("map resource bounds contract mismatch: matched 5"),
        "{error}"
    );

    // Truncated / non-Swarm input fails the structural parse.
    assert!(expand_swarm_wind_bounds(&fixture.bytes[..fixture.bytes.len() - 1], 4096.0).is_err());
    assert!(expand_swarm_wind_bounds(b"", 4096.0).is_err());
}

#[test]
fn build_returns_nothing_for_retail_city_sides() {
    let missing = Path::new("simoder-swarm-wind-missing-root");
    assert!(
        build_swarm_wind_raw_resources(missing, 2048)
            .unwrap()
            .is_empty()
    );
    assert!(
        build_swarm_wind_raw_resources(missing, 1024)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn build_caches_expanded_resources_per_root_and_side() {
    let standard = synthetic_swarm_collection();
    let with_extra = synthetic_swarm_collection_with(
        &[512.0, 1024.0, 1024.0, 1024.0],
        &[
            [-1024.0; 4],
            [-1024.0, -1024.0, 1024.0, 1024.0],
            [-1024.0, -1024.0, 1024.0, 1024.0],
            [-1024.0, -1024.0, 1024.0, 1024.0],
            [-1024.0, -1024.0, 1024.0, 1024.0],
            [-1024.0, -1024.0, 1024.0, 1024.0],
            [-1024.0, -1024.0, 1024.0, 1024.0],
        ],
    );
    let root_a = write_synthetic_package(&standard.bytes);
    let root_b = write_synthetic_package(&with_extra.bytes);

    let first_a = build_swarm_wind_raw_resources(root_a.path(), 8192).expect("root A expands");
    let first_b = build_swarm_wind_raw_resources(root_b.path(), 8192).expect("root B expands");
    assert_eq!(first_a[0].bytes.len(), standard.bytes.len());
    assert_eq!(first_b[0].bytes.len(), with_extra.bytes.len());
    assert_ne!(first_a[0].bytes, first_b[0].bytes, "roots do not collide");

    let second_a = build_swarm_wind_raw_resources(root_a.path(), 8192).expect("root A cached");
    assert_eq!(second_a.len(), first_a.len());
    for (cached, original) in second_a.iter().zip(&first_a) {
        assert_eq!(cached.id, original.id);
        assert_eq!(cached.sha256, original.sha256);
        assert_eq!(cached.bytes, original.bytes);
    }
    let resized_a = build_swarm_wind_raw_resources(root_a.path(), 6144).expect("root A new side");
    assert_ne!(
        resized_a[0].bytes, first_a[0].bytes,
        "side_meters is part of the cache key"
    );
}

#[test]
fn build_reads_the_stock_package_and_returns_canonical_expanded_resources() {
    let fixture = synthetic_swarm_collection();
    let temp = write_synthetic_package(&fixture.bytes);

    let resources = build_swarm_wind_raw_resources(temp.path(), 8192)
        .expect("stock package expands for an 8 km city");
    assert_eq!(resources.len(), 3);
    for (resource, &group) in resources.iter().zip(&SWARM_WIND_GROUPS) {
        assert_eq!(
            resource.id,
            format!(
                "{SWARM_EFFECT_COLLECTION_TYPE_ID:08X}:{group:08X}:{SWARM_WIND_INSTANCE_ID:016X}"
            )
        );
        assert_eq!(resource.operation, RawResourceOperation::Replace);
        assert_eq!(
            resource.sha256,
            simoder_core::hex::encode(Sha256::digest(&resource.bytes))
        );
        SwarmCollection::parse(&resource.bytes).expect("expanded resource parses");
        assert_expanded_bounds(&resource.bytes, &fixture, 4096.0);
    }
}

#[test]
fn retail_simcity_app_package_swarm_wind_expands_cleanly() {
    let Some(data_dir) = std::env::var_os("SIMODER_SIMCITY_DATA_DIR") else {
        eprintln!(
            "SKIP retail_simcity_app_package_swarm_wind_expands_cleanly: set SIMODER_SIMCITY_DATA_DIR to the SimCityData directory"
        );
        return;
    };
    let data_dir = std::path::PathBuf::from(data_dir);
    let package_path = data_dir.join("SimCity_App.package");
    assert!(
        package_path.is_file(),
        "SIMODER_SIMCITY_DATA_DIR does not contain SimCity_App.package: {}",
        package_path.display()
    );
    let game_root = data_dir
        .parent()
        .expect("SIMODER_SIMCITY_DATA_DIR must be a SimCityData directory inside the game root");
    let resources = build_swarm_wind_raw_resources(game_root, 8192)
        .expect("retail SimCity_App.package Swarm wind resources expand");
    assert_eq!(resources.len(), 3);
    for (resource, &group) in resources.iter().zip(&SWARM_WIND_GROUPS) {
        assert_eq!(
            resource.id,
            format!(
                "{SWARM_EFFECT_COLLECTION_TYPE_ID:08X}:{group:08X}:{SWARM_WIND_INSTANCE_ID:016X}"
            )
        );
        SwarmCollection::parse(&resource.bytes).expect("expanded retail payload parses");
    }
}

/// Write a synthetic `SimCityData/SimCity_App.package` with the three Swarm wind TGIs.
fn write_synthetic_package(raw_collection: &[u8]) -> tempfile::TempDir {
    let entries: Vec<OverlayEntry> = SWARM_WIND_GROUPS
        .iter()
        .map(|&group| {
            OverlayEntry::new(
                ResourceId {
                    type_id: SWARM_EFFECT_COLLECTION_TYPE_ID,
                    group,
                    instance: SWARM_WIND_INSTANCE_ID,
                },
                raw_collection.to_vec(),
            )
        })
        .collect();
    let package_bytes = write_uncompressed_overlay(&entries).expect("synthetic package writes");
    let temp = tempfile::tempdir().expect("tempdir");
    let data_dir = temp.path().join("SimCityData");
    std::fs::create_dir_all(&data_dir).expect("SimCityData tempdir");
    std::fs::write(data_dir.join("SimCity_App.package"), package_bytes)
        .expect("synthetic retail package writes");
    temp
}
