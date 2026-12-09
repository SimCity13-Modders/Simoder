//! End-to-end localization contract: a real Base Luau host, a real mod, and real `locs/*.toon`
//! dictionaries, resolved through the same binding a shipped mod uses.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use simoder_d3d9::{BaseRuntimeHost, IntegratedSimoderRuntime, RuntimeOnlyModsBackend};
use simoder_mods::UiViewObservation;

/// Mod identifier shared by the fixture directory, the manifest and the script.
const MOD_ID: &str = "test.locale-e2e";

/// Exercises every lookup stage: exact locale, primary language, declared fallback, its primary
/// language, the missing-key marker, and a catalog rebuild after the game locale changes.
#[test]
fn mod_localization_resolves_fallback_chain_and_marks_missing_keys() {
    let runtime = Arc::new(IntegratedSimoderRuntime::new());
    runtime.set_ui_observation(observation("pl-PL"));
    let backend = Arc::new(RuntimeOnlyModsBackend::new(runtime.clone()));
    let host =
        BaseRuntimeHost::start_from_base_dir(&simoder_base_dir(), runtime.clone(), backend).unwrap();

    let package = tempfile::tempdir().unwrap();
    let root = package.path();
    write_mod(root);
    host.run_sandboxed_mod_from_dir(MOD_ID, MOD_ID, 1, root, "init", "onEnable")
        .unwrap();

    // Polish player: `locs/pl.toon` serves `greeting`, and `only_fallback` comes from English.
    let windows = runtime.app_windows_snapshot();
    assert_eq!(windows.len(), 2);
    assert_eq!(windows[0].title, "Czesc");
    assert_eq!(windows[0].node["text"], "Fallback text");
    assert_eq!(windows[1].title, "MISSING_TRANSLATION: missing_key");

    // German player: no `de` dictionary, so `defaultFallback` (`en-US` -> `en`) serves every key.
    runtime.set_ui_observation(observation("de-DE"));
    assert!(host.dispatch_keybind(MOD_ID, "open"));
    let windows = runtime.app_windows_snapshot();
    assert_eq!(windows[0].title, "Hello");
    assert_eq!(windows[0].node["text"], "Fallback text");
    assert_eq!(windows[1].title, "MISSING_TRANSLATION: missing_key");

    // Back to Polish: the cached catalog must be rebuilt, not kept from the German lookup.
    runtime.set_ui_observation(observation("pl-PL"));
    assert!(host.dispatch_keybind(MOD_ID, "open"));
    assert_eq!(runtime.app_windows_snapshot()[0].title, "Czesc");
}

fn observation(locale: &str) -> UiViewObservation {
    UiViewObservation {
        phase: "ingame.options".into(),
        active_views: Vec::new(),
        locale: locale.into(),
    }
}

fn simoder_base_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("SIMODER_BASE_DIR") {
        return PathBuf::from(dir);
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    for rel in ["Simoder-Base", ".analysis/base-button-work"] {
        let candidate = root.join(rel);
        if candidate.join("mod.toml").is_file() {
            return candidate;
        }
    }
    root.join("Simoder-Base")
}

fn write_mod(root: &Path) {
    std::fs::create_dir_all(root.join("scripts")).unwrap();
    std::fs::create_dir_all(root.join("locs")).unwrap();
    std::fs::write(
        root.join("mod.toml"),
        format!(
            "schemaVersion = 2\nformat = \"simoder.authoring\"\n\n\
             [metadata]\nid = \"{MOD_ID}\"\nname = \"Locale E2E\"\nversion = \"1.0.0\"\n\n\
             [localization]\ndefaultFallback = \"en-US\"\n"
        ),
    )
    .unwrap();
    // `greeting` exists in both dictionaries; `only_fallback` only in the declared fallback.
    std::fs::write(root.join("locs/pl.toon"), "greeting: \"Czesc\"\n").unwrap();
    std::fs::write(
        root.join("locs/en.toon"),
        "greeting: \"Hello\"\nonly_fallback: \"Fallback text\"\n",
    )
    .unwrap();
    std::fs::write(
        root.join("scripts/init.luau"),
        r#"
return { onEnable = function(api)
    local function open()
        api.windows.open({
            id = "main",
            title = api.i18n.t("greeting"),
            node = { kind = "text", text = api.i18n.t("only_fallback") },
        })
        api.windows.open({
            id = "missing",
            title = api.i18n.t("missing_key"),
            node = { kind = "text", text = "" },
        })
    end
    api.keybinds.register({ id = "open", title = "open" }, open)
    open()
end }
"#,
    )
    .unwrap();
}
