//! Full transactional `ModManager` lifecycle, discovery, `CaChE` filtering, hot-reload revision
//! verification, duplicate/missing recovery, and stop-gate integration tests.

mod common;

use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use simoder_formats::{PropValue, Value};
use simoder_mods::{ModError, ModManager, ModState, PatchRegistry, load_enabled_state};

use common::{sanitizer_tgi, write_authoring_patch_mod};

fn float_value(value: f32) -> PropValue {
    PropValue::Scalar(Value::Float(value))
}

#[test]
fn mod_manager_full_lifecycle_cache_reload_duplicates_missing_and_stop_gate() {
    let dir = tempfile::tempdir().unwrap();
    let mods_dir = dir.path().join("mods");
    let state_path = dir.path().join("simoder").join("state.toon");
    let sanitizer_dir = mods_dir.join("BetterSanitizer");
    write_authoring_patch_mod(
        &sanitizer_dir,
        "example.better-sanitizer",
        "Better Sanitizer",
        345.0,
    );

    let cache_dir = mods_dir.join("CaChE");
    write_authoring_patch_mod(
        &cache_dir,
        "example.better-sanitizer",
        "Cached Sanitizer",
        999.0,
    );
    fs::write(cache_dir.join("BrokenNested").join("mod.toml"), "invalid").ok();

    let refresh_calls = Arc::new(AtomicUsize::new(0));
    let refresh_counter = Arc::clone(&refresh_calls);
    let registry = Arc::new(PatchRegistry::new());
    let manager = ModManager::new(&mods_dir, &state_path, Arc::clone(&registry))
        .with_refresh_callback(Box::new(move |_affected| {
            refresh_counter.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }));

    manager.initialize().unwrap();
    let snap = manager.snapshot();
    assert_eq!(snap.len(), 1);
    assert_eq!(snap[0].id, "example.better-sanitizer");
    assert_eq!(snap[0].state, ModState::Inactive);
    assert!(snap[0].can_enable);
    assert!(!snap[0].can_disable);

    fs::write(cache_dir.join("mod.toml"), "invalid = [").unwrap();
    manager.refresh().unwrap();
    assert_eq!(manager.snapshot().len(), 1);

    manager
        .set_enabled("example.better-sanitizer", true)
        .unwrap();
    assert!(registry.is_active("example.better-sanitizer"));
    assert_eq!(manager.enabled_order(), vec!["example.better-sanitizer"]);
    assert_eq!(refresh_calls.load(Ordering::SeqCst), 1);

    let second_dir = mods_dir.join("SecondMod");
    write_authoring_patch_mod(&second_dir, "example.second-mod", "Second Mod", 500.0);
    manager.set_enabled("example.second-mod", true).unwrap();
    assert_eq!(
        manager.enabled_order(),
        vec!["example.better-sanitizer", "example.second-mod"]
    );

    {
        let restarted_reg = Arc::new(PatchRegistry::new());
        let restarted = ModManager::new(&mods_dir, &state_path, Arc::clone(&restarted_reg));
        restarted.initialize().unwrap();
        assert!(restarted_reg.is_active("example.better-sanitizer"));
        assert!(restarted_reg.is_active("example.second-mod"));
        assert_eq!(
            restarted.enabled_order(),
            vec!["example.better-sanitizer", "example.second-mod"]
        );
    }

    write_authoring_patch_mod(
        &sanitizer_dir,
        "example.better-sanitizer",
        "Better Sanitizer",
        360.0,
    );
    manager.refresh().unwrap();
    let entry_changed = manager
        .snapshot()
        .into_iter()
        .find(|e| e.id == "example.better-sanitizer")
        .unwrap();
    assert_eq!(entry_changed.state, ModState::Changed);
    assert!(entry_changed.has_pending_changes);
    assert!(entry_changed.can_reload);
    let rev_360 = entry_changed.pending_revision.clone().unwrap();
    let target = sanitizer_tgi();
    assert_eq!(
        registry.current().find(target).unwrap()[0].patch.properties[0].value,
        float_value(345.0)
    );

    write_authoring_patch_mod(
        &sanitizer_dir,
        "example.better-sanitizer",
        "Better Sanitizer",
        345.0,
    );
    manager.refresh().unwrap();
    let entry_reverted = manager
        .snapshot()
        .into_iter()
        .find(|e| e.id == "example.better-sanitizer")
        .unwrap();
    assert_eq!(entry_reverted.state, ModState::Active);
    assert!(!entry_reverted.can_reload);

    write_authoring_patch_mod(
        &sanitizer_dir,
        "example.better-sanitizer",
        "Better Sanitizer",
        360.0,
    );
    manager.refresh().unwrap();
    assert!(matches!(
        manager.reload("example.better-sanitizer", Some("deadbeef")),
        Err(ModError::Lifecycle(_))
    ));
    assert_eq!(
        manager
            .snapshot()
            .into_iter()
            .find(|e| e.id == "example.better-sanitizer")
            .unwrap()
            .pending_revision
            .as_deref(),
        Some(rev_360.as_str())
    );
    manager
        .reload("example.better-sanitizer", Some(&rev_360))
        .unwrap();
    assert_eq!(
        manager.enabled_order(),
        vec!["example.better-sanitizer", "example.second-mod"]
    );
    let registered_after_reload = registry.current().find(target).unwrap().to_vec();
    assert_eq!(registered_after_reload[0].owner, "example.better-sanitizer");
    assert_eq!(
        registered_after_reload[0].patch.properties[0].value,
        float_value(360.0)
    );
    assert_eq!(registered_after_reload[1].owner, "example.second-mod");

    manager.set_enabled("example.second-mod", false).unwrap();

    fs::write(sanitizer_dir.join("mod.toml"), "patches = malformed\n").unwrap();
    manager.refresh().unwrap();
    let malformed_changed = manager
        .snapshot()
        .into_iter()
        .find(|e| e.id == "example.better-sanitizer")
        .unwrap();
    assert_eq!(malformed_changed.state, ModState::Changed);
    assert!(!malformed_changed.can_reload);
    assert!(registry.is_active("example.better-sanitizer"));
    assert_eq!(
        registry.current().find(target).unwrap()[0].patch.properties[0].value,
        float_value(360.0)
    );

    manager
        .set_enabled("example.better-sanitizer", false)
        .unwrap();
    let failed_after_disable = manager
        .snapshot()
        .into_iter()
        .find(|e| e.id == "example.better-sanitizer")
        .unwrap();
    assert_eq!(failed_after_disable.state, ModState::Failed);
    assert!(
        manager
            .set_enabled("example.better-sanitizer", true)
            .is_err()
    );

    write_authoring_patch_mod(
        &sanitizer_dir,
        "example.better-sanitizer",
        "Better Sanitizer",
        400.0,
    );
    manager.refresh().unwrap();
    manager
        .set_enabled("example.better-sanitizer", true)
        .unwrap();
    assert_eq!(
        registry.current().find(target).unwrap()[0].patch.properties[0].value,
        float_value(400.0)
    );

    let broken_dir = mods_dir.join("BrokenMod");
    fs::create_dir_all(&broken_dir).unwrap();
    fs::write(broken_dir.join("mod.toml"), "broken = [").unwrap();
    manager.refresh().unwrap();
    assert!(registry.is_active("example.better-sanitizer"));
    assert!(
        manager
            .snapshot()
            .iter()
            .any(|e| e.state == ModState::Failed)
    );

    fs::remove_dir_all(&sanitizer_dir).unwrap();
    manager.refresh().unwrap();
    assert!(!registry.is_active("example.better-sanitizer"));
    assert!(manager.enabled_order().is_empty());
    assert!(load_enabled_state(&state_path).unwrap().is_empty());
    assert!(
        manager
            .snapshot()
            .iter()
            .any(|e| { e.id == "example.better-sanitizer" && e.state == ModState::Missing })
    );

    write_authoring_patch_mod(
        &mods_dir.join("DuplicateOne"),
        "test.duplicate",
        "Duplicate One",
        410.0,
    );
    write_authoring_patch_mod(
        &mods_dir.join("DuplicateTwo"),
        "test.duplicate",
        "Duplicate Two",
        420.0,
    );
    manager.refresh().unwrap();
    let dup_failures: Vec<_> = manager
        .snapshot()
        .into_iter()
        .filter(|e| {
            e.id == "test.duplicate"
                && e.state == ModState::Failed
                && e.diagnostic
                    .as_deref()
                    .is_some_and(|d| d.contains("DuplicateOne") && d.contains("DuplicateTwo"))
        })
        .collect();
    assert_eq!(dup_failures.len(), 2);

    let generation_before_stop = manager.generation();
    manager.set_enabled("example.second-mod", true).unwrap();
    let gen_active = manager.generation();
    assert!(gen_active > generation_before_stop);
    manager.request_stop();
    manager.request_stop();
    assert!(manager.is_stopping());
    assert!(
        manager
            .refresh()
            .unwrap_err()
            .to_string()
            .contains("stopping")
    );
    assert!(
        manager
            .set_enabled("example.second-mod", false)
            .unwrap_err()
            .to_string()
            .contains("stopping")
    );
    assert!(
        manager
            .reload("example.second-mod", None)
            .unwrap_err()
            .to_string()
            .contains("stopping")
    );
    assert_eq!(manager.generation(), gen_active);
    assert!(registry.is_active("example.second-mod"));

    let never_started = ModManager::new(&mods_dir, &state_path, Arc::new(PatchRegistry::new()));
    never_started.request_stop();
    assert!(
        never_started
            .initialize()
            .unwrap_err()
            .to_string()
            .contains("stopping")
    );
}
