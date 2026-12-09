//! Typed loader and developer-console configuration codecs for `config.toon` and TOML.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use simoder_core::{LogConsoleFilter, LogLevel};

use crate::FormatError;
use crate::persist::write_atomic;
use crate::toon::{ToonValue, load_toon_file_typed, parse_toon, parse_toon_typed, toon_to_string};

/// Canonical bootstrap configuration filename created inside the `simoder/` directory.
pub const CONFIG_TOON_FILE_NAME: &str = "config.toon";

/// Default relative mods folder inside the active Simoder profile directory.
pub const DEFAULT_MODS_DIR: &str = "mods";

/// Default BCP-47 fallback locale tag when no game locale override is specified.
pub const DEFAULT_LOCALE_TAG: &str = "en-US";

/// Centralized developer-console sink settings stored under `developerConsole` in `config.toon`.
///
/// Unknown keys are tolerated and reported by [`LoaderConfig::unknown_config_keys`]: this is a preference
/// store, not a document that authorizes behaviour, so a misspelled key must degrade to a warning instead
/// of refusing to start the loader.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DeveloperConsoleConfig {
    /// Whether the centralized developer console sink is active at startup.
    pub enabled: bool,
    /// Whether `EAWebKit` and game simulation logs are forwarded to the console sink.
    #[serde(alias = "capture_game_logs")]
    pub capture_game_logs: bool,
    /// Whether Simoder bootstrap and loader diagnostic messages are recorded.
    #[serde(alias = "capture_loader_logs")]
    pub capture_loader_logs: bool,
    /// Whether Lua/Luau/JS mod log messages are captured.
    #[serde(alias = "capture_mod_logs")]
    pub capture_mod_logs: bool,
    /// Minimum log severity threshold (`"trace"`, `"debug"`, `"info"`, `"warn"`, or `"error"`).
    pub level: LogLevel,
}

impl Default for DeveloperConsoleConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            capture_game_logs: true,
            capture_loader_logs: true,
            capture_mod_logs: true,
            level: LogLevel::Info,
        }
    }
}

impl From<&DeveloperConsoleConfig> for LogConsoleFilter {
    fn from(cfg: &DeveloperConsoleConfig) -> Self {
        Self {
            enabled: cfg.enabled,
            capture_game_logs: cfg.capture_game_logs,
            capture_loader_logs: cfg.capture_loader_logs,
            capture_mod_logs: cfg.capture_mod_logs,
            level: cfg.level,
        }
    }
}

impl From<DeveloperConsoleConfig> for LogConsoleFilter {
    fn from(cfg: DeveloperConsoleConfig) -> Self {
        Self::from(&cfg)
    }
}

/// Optional override for automatic script-mod reload at startup.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HotReloadConfig {
    /// Legacy setting accepted for configuration compatibility and ignored by the compiler.
    #[serde(rename = "typescriptToolchain", alias = "typescript_toolchain", skip_serializing)]
    pub typescript_toolchain: Option<std::path::PathBuf>,
    /// When absent, automatic reload follows `dev_mode`.
    pub enabled: Option<bool>,
}

/// Top-level loader configuration supporting both `config.toon` bootstrap settings and TOML overrides.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LoaderConfig {
    /// @summary Automatically approve updated DLLs of previously approved native mods.
    #[serde(alias = "autoApproveNativeUpdates")]
    pub auto_approve_native_updates: bool,
    /// Master switch for activating Simoder runtime hooks.
    pub enabled: bool,
    /// Fallback BCP-47 locale tag used when resolving mod localization tables.
    pub default_locale: String,
    /// Directory path containing installed mods relative to the Simoder root.
    pub mods_dir: String,
    /// Enables additional diagnostic checks and developer overlays when `true`.
    pub dev_mode: bool,
    /// Script-mod hot reload override; absent follows developer mode.
    #[serde(rename = "hot_reload", alias = "hotReload")]
    pub hot_reload: HotReloadConfig,
    /// Developer console routing and verbosity configuration.
    #[serde(rename = "developer_console", alias = "developerConsole")]
    pub developer_console: DeveloperConsoleConfig,
    /// Keys present in `config.toon` that this build does not define, in dotted-path form.
    ///
    /// Populated by [`load_or_create_config`]; the loader warns about them once the console exists. A
    /// misspelled key is a preference mistake, not a reason to refuse to start.
    #[serde(skip)]
    pub unknown_config_keys: Vec<String>,
}

impl Default for LoaderConfig {
    fn default() -> Self {
        Self {
            auto_approve_native_updates: false,
            enabled: true,
            default_locale: DEFAULT_LOCALE_TAG.to_string(),
            mods_dir: DEFAULT_MODS_DIR.to_string(),
            dev_mode: false,
            hot_reload: HotReloadConfig::default(),
            developer_console: DeveloperConsoleConfig::default(),
            unknown_config_keys: Vec::new(),
        }
    }
}

/// Strict TOON wrapper matching the required `developerConsole` root key of `config.toon`.
///
/// Every key accepts its `snake_case` spelling as an alias: `config.toon` is hand-edited, while
/// `LoaderConfig` and the TOML path use snake_case, so `dev_mode` next to `devMode` is a spelling
/// difference rather than an unknown field. Without the aliases a single `dev_mode` line failed the
/// whole parse, the loader never started, and the user lost the console that would have explained why.
#[derive(Debug, Default, Serialize, Deserialize)]
struct ToonBootstrapConfig {
    #[serde(
        default,
        rename = "autoApproveNativeUpdates",
        alias = "auto_approve_native_updates"
    )]
    auto_approve_native_updates: bool,
    #[serde(rename = "developerConsole", alias = "developer_console")]
    developer_console: DeveloperConsoleConfig,
    #[serde(
        default,
        rename = "devMode",
        alias = "dev_mode",
        skip_serializing_if = "std::ops::Not::not"
    )]
    dev_mode: bool,
    #[serde(
        default,
        rename = "hotReload",
        alias = "hot_reload",
        skip_serializing_if = "Option::is_none"
    )]
    hot_reload: Option<HotReloadConfig>,
}

/// Generate the canonical default `config.toon` text from [`DeveloperConsoleConfig::default`] via [`serde_toon`].
pub fn default_config_text() -> String {
    let mut text = toon_to_string(&ToonBootstrapConfig::default())
        .expect("default ToonBootstrapConfig serializes cleanly");
    text.push('\n');
    text
}

impl LoaderConfig {
    /// Resolve the explicit hot reload override against developer mode.
    pub fn hot_reload_enabled(&self) -> bool {
        self.hot_reload.enabled.unwrap_or(self.dev_mode)
    }

    /// Parse and validate loader configuration from a UTF-8 TOML document.
    pub fn from_toml(source: &str) -> Result<Self, FormatError> {
        let cfg: Self = toml::from_str(source)?;
        Self::validate_threshold(cfg.developer_console.level)?;
        Ok(cfg)
    }

    /// Parse and validate `config.toon` bootstrap settings from strict TOON source text.
    ///
    /// Requires a `developerConsole` object and validates [`DeveloperConsoleConfig::level`].
    pub fn from_toon(source: &str) -> Result<Self, FormatError> {
        let root: ToonBootstrapConfig = parse_toon_typed(source)?;
        Self::from_toon_bootstrap(root)
    }

    fn from_toon_bootstrap(root: ToonBootstrapConfig) -> Result<Self, FormatError> {
        Self::validate_threshold(root.developer_console.level)?;
        Ok(Self {
            auto_approve_native_updates: root.auto_approve_native_updates,
            dev_mode: root.dev_mode,
            hot_reload: root.hot_reload.unwrap_or_default(),
            developer_console: root.developer_console,
            ..Self::default()
        })
    }

    fn validate_threshold(level: LogLevel) -> Result<(), FormatError> {
        if level.is_threshold_level() {
            Ok(())
        } else {
            Err(FormatError::ConfigValidation(
                "developerConsole.level must be trace, debug, info, warn, or error".to_string(),
            ))
        }
    }
}

/// Key names accepted at each level of `config.toon`, camelCase and snake_case alike.
const CONFIG_ROOT_KEYS: &[&str] = &[
    "autoApproveNativeUpdates",
    "auto_approve_native_updates",
    "developerConsole",
    "developer_console",
    "devMode",
    "dev_mode",
    "hotReload",
    "hot_reload",
];
const CONFIG_CONSOLE_KEYS: &[&str] = &[
    "enabled",
    "captureGameLogs",
    "capture_game_logs",
    "captureLoaderLogs",
    "capture_loader_logs",
    "captureModLogs",
    "capture_mod_logs",
    "level",
];
const CONFIG_HOT_RELOAD_KEYS: &[&str] = &["enabled", "typescriptToolchain", "typescript_toolchain"];

/// Collect the dotted paths of keys `config.toon` does not define.
///
/// The parser tolerates them, so this is how the loader can say "you wrote `developerConsole.devMode`
/// instead of a root-level `devMode`" instead of either failing silently or starting with the setting
/// dropped and no explanation.
fn collect_unknown_config_keys(raw: &str) -> Vec<String> {
    let Ok(ToonValue::Object(root)) = parse_toon(raw) else {
        return Vec::new();
    };
    let mut unknown = Vec::new();
    for (key, value) in root.iter() {
        let nested = match key.as_str() {
            "developerConsole" | "developer_console" => Some(("developerConsole.", CONFIG_CONSOLE_KEYS)),
            "hotReload" | "hot_reload" => Some(("hotReload.", CONFIG_HOT_RELOAD_KEYS)),
            _ => None,
        };
        match nested {
            Some((prefix, known)) => {
                if let ToonValue::Object(table) = value {
                    for (child, _) in table.iter() {
                        if !known.contains(&child.as_str()) {
                            unknown.push(format!("{prefix}{child}"));
                        }
                    }
                }
            }
            None if !CONFIG_ROOT_KEYS.contains(&key.as_str()) => unknown.push(key.clone()),
            None => {}
        }
    }
    unknown
}

/// Ensure `config.toon` exists inside `simoder_directory` (creating defaults atomically when absent),
/// then deserialize and validate it via [`serde_toon`].
///
/// `developerConsole` is mandatory: the table is not `#[serde(default)]`, so a config that omits it fails
/// the parse. `devMode` and `hotReload` are root-level siblings of that table, never children of it.
/// Unknown keys never fail the load; they are collected in [`LoaderConfig::unknown_config_keys`] so the
/// loader can warn about them after the console exists.
pub fn load_or_create_config(simoder_directory: &Path) -> Result<LoaderConfig, FormatError> {
    fs::create_dir_all(simoder_directory)?;
    let path = simoder_directory.join(CONFIG_TOON_FILE_NAME);
    if !path.try_exists()? {
        write_atomic(&path, default_config_text().as_bytes())?;
    }
    let root: ToonBootstrapConfig = load_toon_file_typed(&path)?;
    let mut config = LoaderConfig::from_toon_bootstrap(root)?;
    if let Ok(raw) = fs::read_to_string(&path) {
        config.unknown_config_keys = collect_unknown_config_keys(&raw);
    }
    Ok(config)
}
