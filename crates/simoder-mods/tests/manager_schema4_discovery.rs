//! Schema 4 region-mod discovery in `ModManager`.
//!
//! Regression for the live bug where a schema-4 `mod.toml` was fed to the generic schema-2/3
//! manifest parser, failed discovery, never entered `enabled_mod_directories()`, and therefore was
//! never handed to the region declaration loader.

mod common;

use std::sync::Arc;

use common::write_authoring_patch_mod;
use simoder_mods::{ModManager, ModState, PatchRegistry, StateLogLevel, load_enabled_state};

fn write_text(root: &std::path::Path, relative: &str, text: &str) {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, text).unwrap();
}

fn write_schema4_mod(mod_dir: &std::path::Path, region: &str, city: &str) {
    write_text(
        mod_dir,
        "mod.toml",
        &format!(
            "schemaVersion = 4\ncontract = \"simoder.region\"\n\n[[regions]]\nname = \"{region}\"\n"
        ),
    );
    write_text(
        mod_dir,
        &format!("regions/{region}/region.toml"),
        &format!(
            "name = \"{region}\"\nlevelNameKey = \"region.{region}.name\"\n\
             levelDescriptionKey = \"region.{region}.description\"\n\
             widthMeters = 8192\nheightMeters = 8192\n"
        ),
    );
    write_text(
        mod_dir,
        &format!("regions/{region}/cities/{city}/city.toml"),
        &format!(
            "name = \"{city}\"\nnameKey = \"city.{city}.name\"\n\
             descriptionKey = \"city.{city}.description\"\n\
             widthMeters = 8192\nheightMeters = 8192\n\
             rasterWidth = 1024\nrasterHeight = 1024\n"
        ),
    );
}

#[test]
fn schema4_mod_is_discovered_enabled_active_and_restored_alongside_generic_mods() {
    let dir = tempfile::tempdir().unwrap();
    let mods_dir = dir.path().join("mods");
    let state_path = dir.path().join("simoder").join("state.toon");

    // Schema 4 region mod: id = directory name; no generic [metadata]/patches required.
    let schema4_dir = mods_dir.join("simoder.schema4-superflat");
    write_schema4_mod(&schema4_dir, "superflat", "superflat-city");
    // Generic schema-2 mod keeps working unchanged.
    write_authoring_patch_mod(
        &mods_dir.join("BetterSanitizer"),
        "example.better-sanitizer",
        "Better Sanitizer",
        345.0,
    );

    let warnings = Arc::new(parking_lot::Mutex::new(Vec::<String>::new()));
    let warnings_sink = Arc::clone(&warnings);
    let registry = Arc::new(PatchRegistry::new());
    let manager = ModManager::new(&mods_dir, &state_path, Arc::clone(&registry)).with_state_log(
        Box::new(move |level, message| {
            if level == StateLogLevel::Warning {
                warnings_sink.lock().push(message.to_string());
            }
        }),
    );
    manager.initialize().expect("manager initializes");

    let snap = manager.snapshot();
    assert_eq!(snap.len(), 2, "both mods discovered: {snap:?}");
    let schema4_entry = snap
        .iter()
        .find(|entry| entry.id == "simoder.schema4-superflat")
        .unwrap_or_else(|| panic!("schema-4 mod missing from discovery: {snap:?}"));
    assert_eq!(schema4_entry.name, "simoder.schema4-superflat");
    assert_eq!(schema4_entry.state, ModState::Inactive);
    assert!(schema4_entry.can_enable);
    assert!(schema4_entry.diagnostic.is_none());
    assert!(manager.enabled_mod_directories().is_empty());

    manager
        .set_enabled("simoder.schema4-superflat", true)
        .expect("schema-4 mod enables as a region mod");
    manager
        .set_enabled("example.better-sanitizer", true)
        .expect("generic mod enables");
    let enabled = manager.enabled_mod_directories();
    assert_eq!(
        enabled,
        vec![
            ("simoder.schema4-superflat".to_string(), schema4_dir.clone()),
            (
                "example.better-sanitizer".to_string(),
                mods_dir.join("BetterSanitizer")
            ),
        ],
        "enabled_mod_directories hands the schema-4 mod directory to the region loader"
    );
    let snap = manager.snapshot();
    let schema4_entry = snap
        .iter()
        .find(|entry| entry.id == "simoder.schema4-superflat")
        .unwrap();
    assert_eq!(schema4_entry.state, ModState::Active);
    assert!(schema4_entry.can_disable);
    assert!(!schema4_entry.can_enable);
    assert_eq!(
        load_enabled_state(&state_path).unwrap(),
        vec!["simoder.schema4-superflat", "example.better-sanitizer"]
    );

    // Restart: state.toon restores the schema-4 mod; no regression warning and no init error.
    let restarted_registry = Arc::new(PatchRegistry::new());
    let restarted = ModManager::new(&mods_dir, &state_path, Arc::clone(&restarted_registry));
    restarted
        .initialize()
        .expect("schema-4 mod restores from state.toon");
    let restored = restarted.snapshot();
    assert_eq!(
        restored
            .iter()
            .find(|entry| entry.id == "simoder.schema4-superflat")
            .map(|entry| entry.state),
        Some(ModState::Active)
    );
    assert_eq!(
        restarted
            .enabled_mod_directories()
            .into_iter()
            .find(|(id, _)| id == "simoder.schema4-superflat"),
        Some(("simoder.schema4-superflat".to_string(), schema4_dir))
    );
    assert_eq!(
        restarted.enabled_order(),
        vec!["simoder.schema4-superflat", "example.better-sanitizer"]
    );
    assert!(
        warnings.lock().is_empty(),
        "no state.toon regression warning: {:?}",
        *warnings.lock()
    );
}

#[test]
fn malformed_schema4_manifest_is_enrolled_for_the_loader_and_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    let mods_dir = dir.path().join("mods");
    let state_path = dir.path().join("simoder").join("state.toon");
    let broken_dir = mods_dir.join("simoder.schema4-broken");
    // Tolerant route detection still sees schemaVersion = 4; the loader reports invalid-manifest.
    write_text(
        &broken_dir,
        "mod.toml",
        "schemaVersion = 4\ncontract = [broken\n",
    );

    let registry = Arc::new(PatchRegistry::new());
    let manager = ModManager::new(&mods_dir, &state_path, Arc::clone(&registry));
    manager
        .initialize()
        .expect("malformed schema-4 manifest does not abort discovery");
    let snap = manager.snapshot();
    let entry = snap
        .iter()
        .find(|entry| entry.id == "simoder.schema4-broken")
        .unwrap_or_else(|| {
            panic!("broken schema-4 mod must still be discovered for attribution: {snap:?}")
        });
    assert_eq!(entry.state, ModState::Inactive);
    assert!(
        entry.diagnostic.is_none(),
        "no generic manifest parse diagnostic is produced for schema-4 mods: {:?}",
        entry.diagnostic
    );
    manager
        .set_enabled("simoder.schema4-broken", true)
        .expect("malformed schema-4 mod is enrolled; region loader reports the typed failure");
    assert_eq!(
        manager
            .enabled_mod_directories()
            .into_iter()
            .map(|(id, _)| id)
            .collect::<Vec<_>>(),
        vec!["simoder.schema4-broken".to_string()]
    );
}
