#![forbid(unsafe_code)]

//! Startup-order regression: the installed
//! `<game_root>/SimCityData` directory must be configured for the shared `GameDataProvider` before
//! `initialize_mods_and_base` synchronously applies Schema 4 region declarations (road/Great-Work
//! regions request runtime unit templates there), and it must not wait for `is_base_ready()`.
//!
//! `win32_loader` is compiled only for the production DLL (`not(test)`), so this regression reads
//! the production source text to pin the call ordering and the preflight-free startup behavior.

const LOADER_SOURCE: &str = include_str!("../src/win32_loader.rs");

#[test]
fn game_data_dir_is_configured_before_mods_and_base_and_not_gated_on_base_ready() {
    let call = "configure_game_data_before_region_declarations(&paths.game_root, config.enabled)";
    let configure = LOADER_SOURCE
        .find(call)
        .expect("startup game-data configuration call present");
    assert_eq!(
        LOADER_SOURCE.matches(call).count(),
        1,
        "the startup configuration call appears exactly once"
    );
    let initialize = LOADER_SOURCE
        .find("global_simoder_runtime().initialize_mods_and_base(")
        .expect("initialize_mods_and_base call present");
    let base_ready = LOADER_SOURCE
        .find("global_simoder_runtime().is_base_ready()")
        .expect("is_base_ready gate present");
    assert!(
        configure < initialize,
        "game-data directory must be configured before initialize_mods_and_base"
    );
    assert!(
        configure < base_ready,
        "game-data configuration must not be gated on is_base_ready()"
    );
    // The helper records `<game_root>/SimCityData` inside the existing `config.enabled` guard and
    // only records a path (no I/O or panic if the directory is absent).
    assert!(LOADER_SOURCE.contains(
        "fn configure_game_data_before_region_declarations(game_root: &Path, enabled: bool)"
    ));
    assert!(LOADER_SOURCE.contains("&game_root.join(\"SimCityData\")"));
    assert!(
        LOADER_SOURCE
            .matches("simoder_mods::schema4::configure_game_data_dir(")
            .count()
            == 1,
        "game data is configured at one startup point only"
    );
}
