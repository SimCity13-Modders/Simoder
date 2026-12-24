//! `state.toon` merge-persistence regression tests: single-mod toggles never shrink the list,
//! hand-added entries survive restarts, and startup shrink is reported as one warning.

mod common;

use std::fs;
use std::sync::{Arc, Mutex};

use simoder_mods::{
    ModManager, PatchRegistry, StateLogCallback, StateLogLevel, load_enabled_state,
    save_enabled_state,
};

use common::write_authoring_patch_mod;

type LogSink = Arc<Mutex<Vec<(StateLogLevel, String)>>>;

fn new_log() -> LogSink {
    Arc::new(Mutex::new(Vec::new()))
}

fn sink(log: &LogSink) -> StateLogCallback {
    let log = Arc::clone(log);
    Box::new(move |level, message| {
        log.lock().unwrap().push((level, message.to_string()));
    })
}

fn messages(log: &LogSink, wanted: StateLogLevel) -> Vec<String> {
    log.lock()
        .unwrap()
        .iter()
        .filter(|(level, _)| *level == wanted)
        .map(|(_, message)| message.clone())
        .collect()
}

fn ids(items: &[&str]) -> Vec<String> {
    items.iter().map(|id| (*id).to_string()).collect()
}

fn install_mods(mods_dir: &std::path::Path, ids_and_costs: &[(&str, &str, f32)]) {
    for (folder, id, cost) in ids_and_costs {
        write_authoring_patch_mod(&mods_dir.join(folder), id, id, *cost);
    }
}

#[test]
fn toggling_one_mod_keeps_the_others_and_logs_each_write() {
    let dir = tempfile::tempdir().unwrap();
    let mods_dir = dir.path().join("mods");
    let state_path = dir.path().join("simoder").join("state.toon");
    install_mods(
        &mods_dir,
        &[
            ("Alpha", "test.alpha", 1.0),
            ("Beta", "test.beta", 2.0),
            ("Gamma", "test.gamma", 3.0),
        ],
    );
    let log = new_log();
    let manager = ModManager::new(&mods_dir, &state_path, Arc::new(PatchRegistry::new()))
        .with_state_log(sink(&log));

    manager.initialize().unwrap();
    manager.set_enabled("test.alpha", true).unwrap();
    manager.set_enabled("test.beta", true).unwrap();
    manager.set_enabled("test.gamma", true).unwrap();
    assert_eq!(
        load_enabled_state(&state_path).unwrap(),
        ids(&["test.alpha", "test.beta", "test.gamma"])
    );

    // Disabling one mod removes only that ID; the other two keep their order.
    manager.set_enabled("test.beta", false).unwrap();
    assert_eq!(
        load_enabled_state(&state_path).unwrap(),
        ids(&["test.alpha", "test.gamma"])
    );
    assert_eq!(manager.enabled_order(), ids(&["test.alpha", "test.gamma"]));

    // Re-enabling appends only the toggled ID after the remaining ones.
    manager.set_enabled("test.beta", true).unwrap();
    assert_eq!(
        load_enabled_state(&state_path).unwrap(),
        ids(&["test.alpha", "test.gamma", "test.beta"])
    );
    assert_eq!(
        manager.enabled_order(),
        ids(&["test.alpha", "test.gamma", "test.beta"])
    );

    // An entry added to state.toon out-of-band survives the next toggle write (merge, not replace).
    save_enabled_state(
        &state_path,
        &ids(&["test.alpha", "test.gamma", "test.beta", "test.manual"]),
    )
    .unwrap();
    manager.set_enabled("test.alpha", false).unwrap();
    assert_eq!(
        load_enabled_state(&state_path).unwrap(),
        ids(&["test.gamma", "test.beta", "test.manual"])
    );

    assert_eq!(
        messages(&log, StateLogLevel::Info),
        vec![
            "state.toon saved by ModManager::initialize (0 entries)",
            "state.toon saved by ModManager::enable (1 entries)",
            "state.toon saved by ModManager::enable (2 entries)",
            "state.toon saved by ModManager::enable (3 entries)",
            "state.toon saved by ModManager::disable (2 entries)",
            "state.toon saved by ModManager::enable (3 entries)",
            "state.toon saved by ModManager::disable (3 entries)",
        ]
    );
    assert!(messages(&log, StateLogLevel::Warning).is_empty());
}

#[test]
fn manually_added_entries_survive_restart_and_are_restored() {
    let dir = tempfile::tempdir().unwrap();
    let mods_dir = dir.path().join("mods");
    let state_path = dir.path().join("simoder").join("state.toon");
    install_mods(
        &mods_dir,
        &[
            ("Alpha", "test.alpha", 1.0),
            ("Beta", "test.beta", 2.0),
            ("Gamma", "test.gamma", 3.0),
        ],
    );
    // The user writes both IDs into state.toon by hand before launch.
    save_enabled_state(&state_path, &ids(&["test.alpha", "test.beta"])).unwrap();

    let first_registry = Arc::new(PatchRegistry::new());
    let first = ModManager::new(&mods_dir, &state_path, Arc::clone(&first_registry));
    first.initialize().unwrap();
    assert_eq!(first.enabled_order(), ids(&["test.alpha", "test.beta"]));
    assert!(first_registry.is_active("test.alpha"));
    assert!(first_registry.is_active("test.beta"));
    assert_eq!(
        load_enabled_state(&state_path).unwrap(),
        ids(&["test.alpha", "test.beta"])
    );
    drop(first);

    // A hand-added ID for an installed mod is active after the next restart and stays in state.
    save_enabled_state(
        &state_path,
        &ids(&["test.alpha", "test.beta", "test.gamma"]),
    )
    .unwrap();
    let second_registry = Arc::new(PatchRegistry::new());
    let log = new_log();
    let second = ModManager::new(&mods_dir, &state_path, Arc::clone(&second_registry))
        .with_state_log(sink(&log));
    second.initialize().unwrap();
    assert_eq!(
        second.enabled_order(),
        ids(&["test.alpha", "test.beta", "test.gamma"])
    );
    assert!(second_registry.is_active("test.gamma"));
    assert_eq!(
        load_enabled_state(&state_path).unwrap(),
        ids(&["test.alpha", "test.beta", "test.gamma"])
    );
    assert!(messages(&log, StateLogLevel::Warning).is_empty());
    drop(second);

    // A hand-added ID whose mod directory is absent survives restart instead of being dropped,
    // triggers one regression warning, and activates once the mod is installed.
    save_enabled_state(
        &state_path,
        &ids(&["test.alpha", "test.beta", "test.gamma", "test.future"]),
    )
    .unwrap();
    let third_registry = Arc::new(PatchRegistry::new());
    let third_log = new_log();
    let third = ModManager::new(&mods_dir, &state_path, Arc::clone(&third_registry))
        .with_state_log(sink(&third_log));
    let err = third.initialize().unwrap_err();
    assert!(err.to_string().contains("test.future"));
    assert_eq!(
        third.enabled_order(),
        ids(&["test.alpha", "test.beta", "test.gamma"])
    );
    assert_eq!(
        load_enabled_state(&state_path).unwrap(),
        ids(&["test.alpha", "test.beta", "test.gamma", "test.future"])
    );
    let warnings = messages(&third_log, StateLogLevel::Warning);
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("test.future"));
    drop(third);

    install_mods(&mods_dir, &[("Future", "test.future", 4.0)]);
    let fourth_registry = Arc::new(PatchRegistry::new());
    let fourth_log = new_log();
    let fourth = ModManager::new(&mods_dir, &state_path, Arc::clone(&fourth_registry))
        .with_state_log(sink(&fourth_log));
    fourth.initialize().unwrap();
    assert_eq!(
        fourth.enabled_order(),
        ids(&["test.alpha", "test.beta", "test.gamma", "test.future"])
    );
    assert!(fourth_registry.is_active("test.future"));
    assert!(messages(&fourth_log, StateLogLevel::Warning).is_empty());
}

#[test]
fn startup_shrink_warns_with_removed_entries_and_keeps_the_state_file() {
    let dir = tempfile::tempdir().unwrap();
    let mods_dir = dir.path().join("mods");
    let state_path = dir.path().join("simoder").join("state.toon");
    install_mods(
        &mods_dir,
        &[("Alpha", "test.alpha", 1.0), ("Beta", "test.beta", 2.0)],
    );
    save_enabled_state(
        &state_path,
        &ids(&["test.alpha", "test.offline", "test.beta"]),
    )
    .unwrap();

    let registry = Arc::new(PatchRegistry::new());
    let log = new_log();
    let manager =
        ModManager::new(&mods_dir, &state_path, Arc::clone(&registry)).with_state_log(sink(&log));
    let err = manager.initialize().unwrap_err();
    assert!(err.to_string().contains("test.offline"));
    assert_eq!(manager.enabled_order(), ids(&["test.alpha", "test.beta"]));
    assert!(registry.is_active("test.alpha"));
    assert!(registry.is_active("test.beta"));
    assert_eq!(
        load_enabled_state(&state_path).unwrap(),
        ids(&["test.alpha", "test.offline", "test.beta"])
    );

    let warnings = messages(&log, StateLogLevel::Warning);
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("previous state had 3 enabled mod(s)"));
    assert!(warnings[0].contains("current session restored 2"));
    assert!(warnings[0].contains("test.offline"));
    assert_eq!(
        messages(&log, StateLogLevel::Info),
        vec!["state.toon saved by ModManager::initialize (3 entries)"]
    );
}

#[test]
fn unreadable_state_is_not_overwritten_at_startup() {
    let dir = tempfile::tempdir().unwrap();
    let mods_dir = dir.path().join("mods");
    let state_path = dir.path().join("simoder").join("state.toon");
    install_mods(&mods_dir, &[("Alpha", "test.alpha", 1.0)]);
    fs::create_dir_all(state_path.parent().unwrap()).unwrap();
    fs::write(&state_path, "unexpected_key: 123\n").unwrap();

    let log = new_log();
    let manager = ModManager::new(&mods_dir, &state_path, Arc::new(PatchRegistry::new()))
        .with_state_log(sink(&log));
    assert!(manager.initialize().is_err());
    assert_eq!(
        fs::read_to_string(&state_path).unwrap(),
        "unexpected_key: 123\n"
    );
    assert!(messages(&log, StateLogLevel::Info).is_empty());
}
