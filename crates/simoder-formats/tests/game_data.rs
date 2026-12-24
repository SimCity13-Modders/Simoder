#![forbid(unsafe_code)]

//! Shared SimCityData package index and resource reader contract: ranking, lookups, bounded
//! file-backed reads, scan policy and open/read errors.

use std::fs;

use simoder_formats::dbpf::{OverlayEntry, write_uncompressed_overlay_to_path};
use simoder_formats::{
    GameDataError, GameDataProvider, MAX_PACKAGE_INDEX_ENTRIES, MAX_RESOURCE_DECOMPRESSED_BYTES,
    ResourceId, package_rank, package_sort_key,
};

fn tgi(type_id: u32, group: u32, instance: u32) -> ResourceId {
    ResourceId {
        type_id,
        group,
        instance,
    }
}

fn write_package(path: &std::path::Path, entries: &[(ResourceId, &[u8])]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let overlay: Vec<OverlayEntry> = entries
        .iter()
        .map(|&(id, bytes)| OverlayEntry::new(id, bytes.to_vec()))
        .collect();
    write_uncompressed_overlay_to_path(path, &overlay).unwrap();
}

#[test]
fn package_ranking_matches_ep1_dlc_graphics_game_other_precedence() {
    assert_eq!(
        package_rank(std::path::Path::new("SimCityDataEP1.package")),
        4
    );
    assert_eq!(package_rank(std::path::Path::new("SimCity_DLC.package")), 3);
    assert_eq!(
        package_rank(std::path::Path::new("SimCity_Graphics.package")),
        2
    );
    assert_eq!(
        package_rank(std::path::Path::new("SimCity_Game.package")),
        1
    );
    assert_eq!(package_rank(std::path::Path::new("SimCity_App.package")), 0);
    assert_eq!(
        package_sort_key(std::path::Path::new("A/SimCityDataEP1.package")),
        (4, "a/simcitydataep1.package".to_string())
    );
}

#[test]
fn index_serves_highest_ranked_package_and_distinguishes_exact_tgi_from_type_instance() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let t1 = tgi(0x2F7D_0004, 1, 10);
    let t2 = tgi(0x2F7D_0004, 1, 11);
    let t3 = tgi(0x2F7D_0004, 1, 12);
    let t4 = tgi(0x2F7D_0004, 1, 13);
    let t5 = tgi(0x2F7D_0004, 1, 14);
    let ep1_only = tgi(0x2F7D_0004, 0x1111, 15);
    let other_only = tgi(0x2F7D_0004, 0x2222, 15);
    write_package(
        &root.join("SimCity_Game.package"),
        &[
            (t1, b"game-1"),
            (t2, b"game-2"),
            (t3, b"game-3"),
            (t4, b"game-4"),
        ],
    );
    write_package(
        &root.join("SimCity_Graphics.package"),
        &[
            (t1, b"graphics-1"),
            (t2, b"graphics-2"),
            (t3, b"graphics-3"),
        ],
    );
    write_package(
        &root.join("DLC_Addon.package"),
        &[(t1, b"dlc-1"), (t2, b"dlc-2")],
    );
    write_package(
        &root.join("SimCityDataEP1.package"),
        &[(t1, b"ep1-1"), (ep1_only, b"ep1-exact")],
    );
    write_package(
        &root.join("aa_other.package"),
        &[(t5, b"aa"), (other_only, b"other-exact")],
    );
    write_package(&root.join("zz_other.package"), &[(t5, b"zz")]);

    let provider = GameDataProvider::open_data_dir(root).unwrap();
    assert_eq!(provider.package_count(), 6);
    assert!(provider.failed_packages().is_empty());
    assert!(!provider.is_empty());

    assert_eq!(provider.read_resource(t1).unwrap(), b"ep1-1");
    assert_eq!(provider.read_resource(t2).unwrap(), b"dlc-2");
    assert_eq!(provider.read_resource(t3).unwrap(), b"graphics-3");
    assert_eq!(provider.read_resource(t4).unwrap(), b"game-4");
    assert_eq!(provider.read_resource(t5).unwrap(), b"zz");

    let (found_id, bytes) = provider
        .read_type_instance(t1.type_id, t1.instance)
        .unwrap();
    assert_eq!(found_id, t1);
    assert_eq!(bytes, b"ep1-1");
    assert_eq!(provider.resource_size(t1), Some(5));
    assert!(provider.contains(t1));
    assert_eq!(provider.lookup(t1), Some(t1));
    assert_eq!(provider.lookup(t2), Some(t2));

    // Exact TGI lookup reads the group-specific resource; type+instance prefers the higher-ranked
    // EP1 package even though its group differs.
    assert_eq!(provider.read_resource(other_only).unwrap(), b"other-exact");
    assert_eq!(provider.read_resource(ep1_only).unwrap(), b"ep1-exact");
    assert_eq!(
        provider.lookup_type_instance(ep1_only.type_id, ep1_only.instance),
        Some(ep1_only)
    );
    assert_eq!(
        provider
            .read_type_instance(ep1_only.type_id, ep1_only.instance)
            .unwrap()
            .1,
        b"ep1-exact"
    );
    assert_eq!(provider.read_instance(10).unwrap().0, t1);
    assert_eq!(provider.lookup_instance(unique_instance()), None);

    // The provider keeps no package mapping: after the EP1 file is removed its indexed entry fails
    // closed through the checked reader and convenience readers map it to None.
    fs::remove_file(root.join("SimCityDataEP1.package")).unwrap();
    assert!(matches!(
        provider.try_read_resource(t1),
        Err(GameDataError::ReadFailed { .. })
    ));
    assert!(provider.read_resource(t1).is_none());
}

fn unique_instance() -> u32 {
    0xDEAD_BEEF
}

#[test]
fn scan_policy_skips_ignored_directories_and_records_unreadable_packages() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let skipped = tgi(0x2F7D_0004, 3, 20);
    let nested = tgi(0x2F7D_0004, 3, 21);
    let direct = tgi(0x2F7D_0004, 3, 22);
    write_package(&root.join("mods/Skip.package"), &[(skipped, b"skip")]);
    write_package(&root.join("cache/Skip.package"), &[(skipped, b"skip")]);
    write_package(
        &root.join("sub/deep/SimCity_Graphics.package"),
        &[(nested, b"nested")],
    );
    write_package(&root.join("SimCity_Game.package"), &[(direct, b"direct")]);
    fs::write(root.join("broken.package"), b"not a dbpf").unwrap();

    let provider = GameDataProvider::open_data_dir(root).unwrap();
    assert_eq!(provider.package_count(), 2);
    assert_eq!(provider.failed_packages().len(), 1);
    assert!(provider.failed_packages()[0].contains("broken.package"));
    assert!(provider.read_resource(skipped).is_none());
    assert_eq!(provider.read_resource(nested).unwrap(), b"nested");
    assert_eq!(provider.read_resource(direct).unwrap(), b"direct");
}

#[test]
fn open_errors_distinguish_missing_directory_no_packages_and_unreadable_packages() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("absent");
    assert!(matches!(
        GameDataProvider::open_data_dir(&missing),
        Err(GameDataError::MissingDirectory { .. })
    ));

    let empty = tempfile::tempdir().unwrap();
    assert!(matches!(
        GameDataProvider::open_data_dir(empty.path()),
        Err(GameDataError::NoPackages { .. })
    ));

    let broken = tempfile::tempdir().unwrap();
    fs::write(broken.path().join("SimCityDataEP1.package"), b"not a dbpf").unwrap();
    match GameDataProvider::open_data_dir(broken.path()) {
        Err(GameDataError::NoReadablePackages { details, .. }) => {
            assert!(details.contains("SimCityDataEP1.package"), "{details}");
        }
        other => panic!("expected NoReadablePackages, got {other:?}"),
    }
}

/// One crafted index entry for `crafted_dbpfs` (all entries share one TGI, values=7).
struct CraftEntry {
    instance: u32,
    offset: u32,
    compressed_size: u32,
    decompressed_size: u32,
    compressed: bool,
}

/// Build a minimal DBPF package with shared-TGI index entries and the given payload at byte 96.
fn crafted_dbpfs(payload: &[u8], entries: &[CraftEntry]) -> Vec<u8> {
    let index_offset = 96 + payload.len();
    let index_size = 16 + entries.len() * 20;
    let mut bytes = vec![0u8; index_offset + index_size];
    bytes[0..4].copy_from_slice(b"DBPF");
    bytes[4..8].copy_from_slice(&3i32.to_le_bytes());
    bytes[8..12].copy_from_slice(&0i32.to_le_bytes());
    bytes[0x24..0x28].copy_from_slice(&(entries.len() as u32).to_le_bytes());
    bytes[0x2C..0x30].copy_from_slice(&(index_size as u32).to_le_bytes());
    bytes[0x3C..0x40].copy_from_slice(&3u32.to_le_bytes());
    bytes[0x40..0x44].copy_from_slice(&(index_offset as u32).to_le_bytes());
    bytes[96..index_offset].copy_from_slice(payload);
    let mut p = index_offset;
    for word in [7i32, 0x2F7D_0004u32 as i32, 0x1111i32, 8i32] {
        bytes[p..p + 4].copy_from_slice(&word.to_le_bytes());
        p += 4;
    }
    for entry in entries {
        bytes[p..p + 4].copy_from_slice(&entry.instance.to_le_bytes());
        p += 4;
        bytes[p..p + 4].copy_from_slice(&(entry.offset as i32).to_le_bytes());
        p += 4;
        bytes[p..p + 4].copy_from_slice(&entry.compressed_size.to_le_bytes());
        p += 4;
        bytes[p..p + 4].copy_from_slice(&entry.decompressed_size.to_le_bytes());
        p += 4;
        let flags: i16 = if entry.compressed { -1 } else { 0 };
        bytes[p..p + 2].copy_from_slice(&flags.to_le_bytes());
        p += 2;
        bytes[p..p + 2].copy_from_slice(&0u16.to_le_bytes());
        p += 2;
    }
    bytes
}

fn patch_u32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn single_file_dir(name: &str, bytes: &[u8]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(name), bytes).unwrap();
    dir
}

#[test]
fn corrupt_package_index_counts_and_ranges_fail_closed_before_allocation() {
    // A valid crafted baseline (one compressed entry, 4 stored bytes) opens and exposes read-cap
    // failures only when the declared decompressed size exceeds the cap.
    let payload = [0u8; 4];
    let entry = |offset: u32, csize: u32, dsize: u32| CraftEntry {
        instance: 0x0102_0304,
        offset,
        compressed_size: csize,
        decompressed_size: dsize,
        compressed: true,
    };
    let huge_decompressed = u32::try_from(MAX_RESOURCE_DECOMPRESSED_BYTES + 1).unwrap();
    let decompressed_bomb = crafted_dbpfs(&payload, &[entry(96, 4, huge_decompressed)]);
    let dir = single_file_dir("SimCityDataEP1.package", &decompressed_bomb);
    let provider = GameDataProvider::open_data_dir(dir.path()).expect("range-valid package opens");
    assert_eq!(provider.package_count(), 1);
    let resource = tgi(0x2F7D_0004, 0x1111, 0x0102_0304);
    match provider.try_read_resource(resource) {
        Err(GameDataError::ReadFailed { detail, .. }) => {
            assert!(detail.contains("decompressed size"), "{detail}");
            assert!(
                detail.contains(&MAX_RESOURCE_DECOMPRESSED_BYTES.to_string()),
                "{detail}"
            );
        }
        other => panic!("expected ReadFailed for decompressed cap, got {other:?}"),
    }
    assert!(provider.read_resource(resource).is_none());

    // Absurd index count: refused by preflight before `dbpf::Package::open` allocates its index.
    let valid = crafted_dbpfs(&payload, &[entry(96, 4, 4)]);
    let mut huge_count = valid.clone();
    patch_u32(&mut huge_count, 0x24, MAX_PACKAGE_INDEX_ENTRIES + 1);
    let dir = single_file_dir("SimCityDataEP1.package", &huge_count);
    match GameDataProvider::open_data_dir(dir.path()) {
        Err(GameDataError::NoReadablePackages { details, .. }) => {
            assert!(details.contains("index declares"), "{details}");
            assert!(
                details.contains(&MAX_PACKAGE_INDEX_ENTRIES.to_string()),
                "{details}"
            );
        }
        other => panic!("expected NoReadablePackages for huge index count, got {other:?}"),
    }

    // Index range beyond the file.
    let mut beyond_file = valid.clone();
    patch_u32(&mut beyond_file, 0x2C, 0xFFFF);
    let dir = single_file_dir("SimCityDataEP1.package", &beyond_file);
    match GameDataProvider::open_data_dir(dir.path()) {
        Err(GameDataError::NoReadablePackages { details, .. }) => {
            assert!(details.contains("index range"), "{details}");
        }
        other => panic!("expected NoReadablePackages for out-of-file index, got {other:?}"),
    }

    // Entry range beyond the file (stored length 4096 in a tiny file): refused before admission.
    let entry_bomb = crafted_dbpfs(&payload, &[entry(96, 4096, 4096)]);
    let dir = single_file_dir("SimCityDataEP1.package", &entry_bomb);
    match GameDataProvider::open_data_dir(dir.path()) {
        Err(GameDataError::NoReadablePackages { details, .. }) => {
            assert!(details.contains("index entry"), "{details}");
            assert!(details.contains("outside the file"), "{details}");
        }
        other => panic!("expected NoReadablePackages for out-of-file entry, got {other:?}"),
    }
}

#[test]
fn ignored_directory_names_apply_only_below_the_scanned_root() {
    // The SimCityData root itself lives under `mods/cache`; only components relative to the root
    // are ignored, so the package at the root is found while `mods/` and `cache/` below it skip.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("mods").join("cache").join("SimCityData");
    let found = tgi(0x2F7D_0004, 5, 30);
    let skipped_mods = tgi(0x2F7D_0004, 5, 31);
    let skipped_cache = tgi(0x2F7D_0004, 5, 32);
    write_package(&root.join("SimCityDataEP1.package"), &[(found, b"root")]);
    write_package(&root.join("mods/Skip.package"), &[(skipped_mods, b"skip")]);
    write_package(
        &root.join("cache/Skip.package"),
        &[(skipped_cache, b"skip")],
    );
    let provider = GameDataProvider::open_data_dir(&root).expect("ancestor names are ignored");
    assert_eq!(provider.package_count(), 1);
    assert_eq!(provider.read_resource(found).unwrap(), b"root");
    assert!(provider.read_resource(skipped_mods).is_none());
    assert!(provider.read_resource(skipped_cache).is_none());
}
