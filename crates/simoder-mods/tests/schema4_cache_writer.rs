//! Derived-cache writer tests: atomic publication of the
//! receipt-only manifest, no DBPF container in the derived cache, idempotence, corruption
//! conflicts, containment and reparse/symlink refusal.

mod common;

use std::fs;
use std::path::Path;

use common::schema4::*;
use common::symbols::type_id;
use simoder_core::Tgi;
use simoder_formats::{MemoryPackage, build_resource_overlay, write_atomic};
use simoder_mods::schema4::{
    AllocationState, CacheWriteError, DERIVED_MANIFEST_FILE_NAME, MountedRegion,
    SYNTHESIZER_REVISION, derived_cache_directory, prepare_schema4_mod, sha256_hex,
    write_mounted_region_cache,
};

/// Retired v3 payload file name, used only by migration tests.
const LEGACY_PACKAGE_FILE_NAME: &str = "region.package";

fn mount_one(root: &Path, mod_id: &str) -> MountedRegion {
    let _ = common::game_data::ensure_game_data();
    let mod_root = write_complete_mod(root, mod_id, &["superflat"]);
    let plan = prepare_schema4_mod(&mod_root, 0, &AllocationState::default()).expect("prepares");
    plan.mounted.into_iter().next().expect("one mounted region")
}

/// Assert the cache directory holds the receipt and no DBPF/container file.
fn assert_receipt_only(directory: &Path) {
    let mut names: Vec<String> = fs::read_dir(directory)
        .expect("cache dir")
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, [DERIVED_MANIFEST_FILE_NAME]);
    for name in &names {
        let lowered = name.to_ascii_lowercase();
        assert!(
            !lowered.ends_with(".package"),
            "no .package in cache: {name}"
        );
        assert!(!lowered.ends_with(".scmod"), "no .scmod in cache: {name}");
    }
}

#[test]
fn new_directory_publishes_receipt_only_and_no_dbpf_container() {
    let root = tempfile::tempdir().expect("temp dir");
    let mounted = mount_one(root.path(), "simoder.cache");
    let written = write_mounted_region_cache(root.path(), &mounted).expect("cache write");
    assert!(written.manifest_written);
    assert!(!written.legacy_package_removed);
    assert_eq!(
        written.manifest_path,
        mounted.cache_directory.join(DERIVED_MANIFEST_FILE_NAME)
    );
    assert_eq!(
        written.manifest_path.parent(),
        Some(mounted.cache_directory.as_path())
    );
    // The cache directory is receipt-only: no DBPF package (or any payload) is persisted.
    assert_receipt_only(&mounted.cache_directory);
    assert_eq!(
        sha256_hex(&mounted.package),
        mounted.package_digest,
        "the in-memory derived package matches its digest"
    );
    // Cache/overlay split: the in-memory derived package carries no EcoGame state; the receipt
    // records the overlay-delivered states with a pinned state bundle digest.
    let parsed = MemoryPackage::parse(&mounted.package).expect("package parses");
    assert!(
        parsed
            .entries()
            .iter()
            .all(|entry| entry.id.type_id != type_id("type.egb_state")),
        "the derived package carries no EGB state entry"
    );
    assert_eq!(mounted.manifest.schema, "simoder.region-cache.v4");
    assert!(
        mounted.manifest.state_digest.is_some(),
        "manifest pins the overlay-delivered state bundle"
    );
    assert_eq!(
        mounted.manifest.computed_state_digest(),
        mounted.manifest.state_digest
    );
    assert!(
        mounted.manifest.entries.iter().any(|entry| {
            (entry.role == "region.state" || entry.role == "city.egb")
                && entry.delivery == "overlay"
        }),
        "state entries are recorded as overlay-delivered"
    );
    let manifest_bytes = fs::read(&written.manifest_path).expect("manifest");
    assert_eq!(
        manifest_bytes,
        mounted.manifest.to_json_bytes().expect("manifest json"),
        "published receipt equals the deterministic manifest JSON"
    );
    // Only manifest.json exists (no temp files, no .package left behind).
    let entries = fs::read_dir(&mounted.cache_directory)
        .expect("cache dir")
        .count();
    assert_eq!(entries, 1);
}

#[test]
fn identical_rerun_is_idempotent_and_a_missing_receipt_is_completed() {
    let root = tempfile::tempdir().expect("temp dir");
    let mounted = mount_one(root.path(), "simoder.rerun");
    let first = write_mounted_region_cache(root.path(), &mounted).expect("first");
    assert!(first.manifest_written && !first.legacy_package_removed);
    let manifest_before = fs::read(&first.manifest_path).unwrap();

    // Identical rerun writes nothing and leaves the receipt byte-identical.
    let second = write_mounted_region_cache(root.path(), &mounted).expect("second");
    assert!(
        !second.manifest_written,
        "matching receipt is not rewritten"
    );
    assert_eq!(fs::read(&second.manifest_path).unwrap(), manifest_before);
    assert_receipt_only(&mounted.cache_directory);

    // A missing receipt is completed without touching anything else.
    fs::remove_file(&second.manifest_path).expect("remove receipt");
    let third = write_mounted_region_cache(root.path(), &mounted).expect("third");
    assert!(third.manifest_written);
    assert_eq!(fs::read(&third.manifest_path).unwrap(), manifest_before);
    assert_receipt_only(&mounted.cache_directory);

    // And the completed pair is idempotent again.
    let fourth = write_mounted_region_cache(root.path(), &mounted).expect("fourth");
    assert!(!fourth.manifest_written && !fourth.legacy_package_removed);
}

#[test]
fn a_different_payload_under_the_same_key_fails_closed_without_overwriting() {
    let root = tempfile::tempdir().expect("temp dir");
    let mounted = mount_one(root.path(), "simoder.conflict");
    let written = write_mounted_region_cache(root.path(), &mounted).expect("first");
    let good_manifest = fs::read(&written.manifest_path).unwrap();

    // A corrupt receipt under the same digest-pinned key is a conflict, never overwritten.
    let corrupt = b"not the synthesized receipt".to_vec();
    write_atomic(&written.manifest_path, &corrupt).expect("corrupt receipt");
    let error = write_mounted_region_cache(root.path(), &mounted).expect_err("must conflict");
    match &error {
        CacheWriteError::Conflict {
            path,
            expected,
            actual,
        } => {
            assert!(path.ends_with(DERIVED_MANIFEST_FILE_NAME), "{path}");
            assert_eq!(expected, &sha256_hex(&good_manifest));
            assert_eq!(actual, &sha256_hex(&corrupt));
        }
        other => panic!("expected conflict, got {other:?}"),
    }
    assert_eq!(
        fs::read(&written.manifest_path).unwrap(),
        corrupt,
        "the conflicting payload is left untouched"
    );

    // A valid-shaped receipt with a foreign schema is not "ours": conflict, left untouched.
    let mut foreign = mounted.manifest.clone();
    foreign.schema = "simoder.foreign-cache".to_string();
    let foreign_bytes = foreign.to_json_bytes().expect("foreign json");
    write_atomic(&written.manifest_path, &foreign_bytes).expect("foreign receipt");
    let error = write_mounted_region_cache(root.path(), &mounted).expect_err("must conflict");
    match &error {
        CacheWriteError::Conflict { path, .. } => {
            assert!(path.ends_with(DERIVED_MANIFEST_FILE_NAME), "{path}");
        }
        other => panic!("expected conflict, got {other:?}"),
    }
    assert_eq!(fs::read(&written.manifest_path).unwrap(), foreign_bytes);

    // Restoring the receipt lets the writer accept the directory again.
    write_atomic(&written.manifest_path, &good_manifest).expect("restore receipt");
    let again = write_mounted_region_cache(root.path(), &mounted).expect("clean again");
    assert!(!again.manifest_written);
}

#[test]
fn unsafe_planned_directories_and_links_are_refused() {
    let root = tempfile::tempdir().expect("temp dir");
    let mounted = mount_one(root.path(), "simoder.unsafe");

    // A tampered planned directory that disagrees with the derived path is refused.
    let mut wrong = mounted.clone();
    wrong.cache_directory = root.path().join("elsewhere");
    assert!(matches!(
        write_mounted_region_cache(root.path(), &wrong),
        Err(CacheWriteError::UnsafePath { .. })
    ));
    assert!(
        !root.path().join("elsewhere").exists(),
        "nothing is created"
    );

    let mut outside = mounted.clone();
    outside.cache_directory = root.path().join("..").join("escaped");
    assert!(matches!(
        write_mounted_region_cache(root.path(), &outside),
        Err(CacheWriteError::UnsafePath { .. })
    ));

    // An existing ancestor that is a symlink/junction (reparse point) is refused before any write.
    let linked_root = tempfile::tempdir().expect("temp dir");
    let linked = mount_one(linked_root.path(), "simoder.link");
    let real_cache = linked_root.path().join("real-cache");
    fs::create_dir_all(&real_cache).expect("real dir");
    let junction = linked_root.path().join("cache");
    if make_junction(&junction, &real_cache) {
        let error = write_mounted_region_cache(linked_root.path(), &linked)
            .expect_err("a linked cache ancestor must be refused");
        assert!(
            matches!(error, CacheWriteError::UnsafePath { .. }),
            "expected unsafe path, got {error:?}"
        );
        assert!(
            fs::read_dir(&real_cache)
                .expect("real cache")
                .next()
                .is_none(),
            "nothing is written through the link"
        );
        // Remove the link itself (not the target) before the temp directory is dropped.
        let _ = fs::remove_dir(&junction);
    } else {
        // Creating a junction/symlink is not permitted in this environment; the containment checks
        // above still cover path safety.
        eprintln!("skipping link refusal assertion: cannot create a junction/symlink here");
    }
}

/// Build a syntactically valid retired v3 receipt of ours for `mounted` whose package digest/size
/// differ from the current receipt, i.e. a stale v3 receipt under the same cache key.
fn legacy_v3_manifest_bytes(mounted: &MountedRegion, legacy_package: &[u8]) -> Vec<u8> {
    let mut stale = mounted.manifest.clone();
    stale.schema = "simoder.region-cache.v3".to_string();
    stale.package_digest = sha256_hex(legacy_package);
    stale.package_size = legacy_package.len() as u64;
    if let Some(artifact) = stale.derived.first_mut() {
        artifact.derived_digest = Some(sha256_hex(legacy_package));
    }
    stale.to_json_bytes().expect("stale manifest json")
}

/// Build a receipt of ours differing only in a derived digest (stale current-schema receipt).
fn stale_current_manifest_bytes(mounted: &MountedRegion) -> Vec<u8> {
    let mut stale = mounted.manifest.clone();
    if let Some(artifact) = stale.derived.first_mut() {
        artifact.derived_digest = Some("f".repeat(64));
    }
    stale.to_json_bytes().expect("stale manifest json")
}

#[test]
fn a_stale_receipt_of_our_own_under_the_same_key_is_replaced_and_v3_payloads_removed() {
    let root = tempfile::tempdir().expect("temp dir");
    let mounted = mount_one(root.path(), "simoder.stale");
    let written = write_mounted_region_cache(root.path(), &mounted).expect("first");
    let expected_manifest = fs::read(&written.manifest_path).unwrap();

    // A stale current-schema receipt under the same key is replaced, not conflicted.
    let stale_manifest = stale_current_manifest_bytes(&mounted);
    write_atomic(&written.manifest_path, &stale_manifest).expect("stale receipt");
    let healed = write_mounted_region_cache(root.path(), &mounted).expect("stale receipt heals");
    assert!(healed.manifest_written, "stale receipt is rewritten");
    assert_eq!(fs::read(&healed.manifest_path).unwrap(), expected_manifest);

    // A retired v3 pair of ours under the same key is healed: the old `region.package` is removed
    // only when it matches the v3 receipt's own digest/size, and the v4 receipt replaces it.
    let legacy_package = b"older synthesized package bytes".to_vec();
    let legacy_manifest = legacy_v3_manifest_bytes(&mounted, &legacy_package);
    let legacy_package_path = mounted.cache_directory.join(LEGACY_PACKAGE_FILE_NAME);
    write_atomic(&legacy_package_path, &legacy_package).expect("legacy package");
    write_atomic(&written.manifest_path, &legacy_manifest).expect("legacy receipt");
    let migrated =
        write_mounted_region_cache(root.path(), &mounted).expect("legacy v3 cache heals");
    assert!(
        migrated.legacy_package_removed,
        "retired package is removed"
    );
    assert!(migrated.manifest_written, "v4 receipt is written");
    assert!(
        !legacy_package_path.exists(),
        "no .package remains in cache"
    );
    assert_eq!(
        fs::read(&migrated.manifest_path).unwrap(),
        expected_manifest
    );
    assert_receipt_only(&mounted.cache_directory);

    // A crash after removing the legacy payload while the v3 receipt remains also heals.
    write_atomic(&written.manifest_path, &legacy_manifest).expect("legacy receipt alone");
    let completed =
        write_mounted_region_cache(root.path(), &mounted).expect("legacy receipt alone heals");
    assert!(!completed.legacy_package_removed);
    assert!(completed.manifest_written);
    assert_eq!(
        fs::read(&completed.manifest_path).unwrap(),
        expected_manifest
    );
    assert_receipt_only(&mounted.cache_directory);
}

#[test]
fn foreign_receipts_and_inconsistent_legacy_pairs_stay_fail_closed() {
    let root = tempfile::tempdir().expect("temp dir");
    let mounted = mount_one(root.path(), "simoder.foreign");
    let written = write_mounted_region_cache(root.path(), &mounted).expect("first");
    let expected_manifest = fs::read(&written.manifest_path).unwrap();
    let legacy_package_path = mounted.cache_directory.join(LEGACY_PACKAGE_FILE_NAME);

    // A stale-looking v3 receipt whose payload does not match either the expected package or the
    // receipt's own digest is an inconsistent/tampered pair: conflict on the package, untouched.
    let stale_package = b"stale package".to_vec();
    let legacy_manifest = legacy_v3_manifest_bytes(&mounted, &stale_package);
    let tampered = b"neither the expected nor the stale package".to_vec();
    write_atomic(&legacy_package_path, &tampered).expect("tampered legacy package");
    write_atomic(&written.manifest_path, &legacy_manifest).expect("legacy receipt");
    match write_mounted_region_cache(root.path(), &mounted)
        .expect_err("inconsistent legacy pair conflicts")
    {
        CacheWriteError::Conflict {
            path,
            expected,
            actual,
        } => {
            assert!(path.ends_with(LEGACY_PACKAGE_FILE_NAME), "{path}");
            assert_eq!(expected, sha256_hex(&stale_package));
            assert_eq!(actual, sha256_hex(&tampered));
        }
        other => panic!("expected conflict, got {other:?}"),
    }
    assert_eq!(fs::read(&legacy_package_path).unwrap(), tampered);
    assert_eq!(fs::read(&written.manifest_path).unwrap(), legacy_manifest);

    // A foreign `.package` payload with no receipt at all is never overwritten or deleted.
    fs::remove_file(&written.manifest_path).expect("remove receipt");
    assert!(matches!(
        write_mounted_region_cache(root.path(), &mounted),
        Err(CacheWriteError::Conflict { .. })
    ));
    assert_eq!(fs::read(&legacy_package_path).unwrap(), tampered);
    assert!(!written.manifest_path.exists());

    // A foreign `.package` beside the current expected receipt is also a conflict.
    write_atomic(&written.manifest_path, &expected_manifest).expect("restore receipt");
    match write_mounted_region_cache(root.path(), &mounted)
        .expect_err("stray legacy package conflicts")
    {
        CacheWriteError::Conflict { path, expected, .. } => {
            assert!(path.ends_with(LEGACY_PACKAGE_FILE_NAME), "{path}");
            assert_eq!(expected, "absent");
        }
        other => panic!("expected conflict, got {other:?}"),
    }
    assert_eq!(fs::read(&legacy_package_path).unwrap(), tampered);

    // Removing the stray payload lets the writer accept the directory again.
    fs::remove_file(&legacy_package_path).expect("remove stray package");
    let restored = write_mounted_region_cache(root.path(), &mounted).expect("clean again");
    assert!(!restored.manifest_written);
    assert_receipt_only(&mounted.cache_directory);
}

#[test]
fn a_state_entry_reaching_the_derived_package_fails_closed() {
    let root = tempfile::tempdir().expect("temp dir");
    let mounted = mount_one(root.path(), "simoder.statefail");
    assert!(!mounted.cache_directory.exists());

    // A derived package that contains a `type.egb_state` resource is refused before anything is
    // written, even when the mounted digest fields agree with it.
    let state = Tgi {
        type_id: type_id("type.egb_state"),
        group: 0x77FA_899E,
        instance: 0x7439_CB9C,
    };
    let mut with_state = mounted.clone();
    with_state.package = build_resource_overlay(&[(state, vec![1, 2, 3])]).expect("package builds");
    with_state.package_size = with_state.package.len() as u64;
    with_state.package_digest = sha256_hex(&with_state.package);
    with_state.manifest.package_digest = with_state.package_digest.clone();
    with_state.manifest.package_size = with_state.package_size;
    match write_mounted_region_cache(root.path(), &with_state) {
        Err(CacheWriteError::StateInPackage { entry }) => {
            assert!(entry.contains("08068AED"), "offending entry named: {entry}");
        }
        other => panic!("expected StateInPackage, got {other:?}"),
    }
    assert!(
        !mounted.cache_directory.exists(),
        "nothing is written when a state reaches the derived package"
    );

    // A receipt that declares a state entry as package-delivered is refused even when the
    // in-memory package bytes themselves are clean.
    let mut bad_manifest = mounted.clone();
    let entry = bad_manifest
        .manifest
        .entries
        .iter_mut()
        .find(|entry| entry.delivery == "overlay")
        .expect("overlay state entry");
    entry.delivery = "package".to_string();
    assert!(matches!(
        write_mounted_region_cache(root.path(), &bad_manifest),
        Err(CacheWriteError::StateInPackage { .. })
    ));
    assert!(!mounted.cache_directory.exists());
}

#[test]
fn a_synthesis_contract_change_publishes_into_a_new_directory() {
    let root = tempfile::tempdir().expect("temp dir");
    let mounted = mount_one(root.path(), "simoder.rekey");
    let first = write_mounted_region_cache(root.path(), &mounted).expect("first");
    let old_manifest = fs::read(&first.manifest_path).unwrap();

    // The same source tree under a new synthesis contract is a different cache key and directory.
    let mut bumped = mounted.clone();
    bumped.cache_key.synthesizer_revision = "schema4-synthesis-next";
    bumped.manifest.cache_key = bumped.cache_key.digest_hex();
    bumped.manifest.synthesizer_revision = bumped.cache_key.synthesizer_revision.to_string();
    bumped.cache_directory =
        derived_cache_directory(root.path(), &bumped.mod_id, &bumped.cache_key)
            .expect("bumped cache directory");
    assert_ne!(bumped.cache_directory, mounted.cache_directory);
    let second = write_mounted_region_cache(root.path(), &bumped).expect("new key publishes");
    assert!(second.manifest_written);
    assert_eq!(
        second.manifest_path.parent(),
        Some(bumped.cache_directory.as_path())
    );
    assert_receipt_only(&bumped.cache_directory);
    // The old directory is left untouched (no conflict, no deletion).
    assert_eq!(fs::read(&first.manifest_path).unwrap(), old_manifest);

    // Unchanged mod/key: a second call is a cache hit (nothing rewritten).
    let hit = write_mounted_region_cache(root.path(), &mounted).expect("cache hit");
    assert!(!hit.manifest_written, "matching cache is a hit");
    assert_eq!(hit.manifest_path, first.manifest_path);
}

#[test]
fn synthesizer_revision_v15_covers_south_first_ecomap_layers() {
    assert_eq!(SYNTHESIZER_REVISION, "schema4-synthesis-v15");
    let root = tempfile::tempdir().expect("temp dir");
    let mounted = mount_one(root.path(), "simoder.revision");
    assert_eq!(mounted.cache_key.synthesizer_revision, SYNTHESIZER_REVISION);
    assert_eq!(mounted.manifest.synthesizer_revision, SYNTHESIZER_REVISION);
    // A v11 receipt/key cannot address the v12 payload slot: the revision participates in the
    // cache key, so the derived directory differs for the same source tree.
    let mut old = mounted.clone();
    old.cache_key.synthesizer_revision = "schema4-synthesis-v11";
    old.cache_directory = derived_cache_directory(root.path(), &old.mod_id, &old.cache_key)
        .expect("v11 cache directory");
    assert_ne!(old.cache_directory, mounted.cache_directory);
}

/// Create a directory symlink/junction at `link` pointing to `target`; `false` when unsupported.
#[cfg(windows)]
fn make_junction(link: &Path, target: &Path) -> bool {
    let status = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .status();
    matches!(status, Ok(status) if status.success()) && fs::symlink_metadata(link).is_ok()
}

#[cfg(not(windows))]
fn make_junction(link: &Path, target: &Path) -> bool {
    std::os::unix::fs::symlink(target, link).is_ok()
}
