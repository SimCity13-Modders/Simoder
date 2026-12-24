//! Typed loader and developer-console configuration codecs for `config.toon` and TOML.

use std::fs;
use std::num::NonZeroU32;
use std::path::Path;

use serde::{Deserialize, Serialize};
use simoder_core::{LogConsoleFilter, LogLevel, LogMuteRule};

use crate::FormatError;
use crate::persist::write_atomic;
use crate::renderer_config::{CONFIG_RENDERER_KEYS, RendererConfig};
use crate::toon::{ToonValue, load_toon_file_typed, parse_toon, parse_toon_typed, toon_to_string};

/// Canonical bootstrap configuration filename created inside the `simoder/` directory.
pub const CONFIG_TOON_FILE_NAME: &str = "config.toon";

/// Default relative mods folder inside the active Simoder profile directory.
pub const DEFAULT_MODS_DIR: &str = "mods";

/// Default BCP-47 fallback locale tag when no game locale override is specified.
pub const DEFAULT_LOCALE_TAG: &str = "en-US";

/// Maximum number of `developerConsole.mute` rules accepted by the strict config parser.
pub const MAX_CONSOLE_MUTE_RULES: usize = 32;

/// Maximum byte length of one `developerConsole.mute` field (`module` or `textPrefix`).
pub const MAX_CONSOLE_MUTE_FIELD_BYTES: usize = 64;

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
    /// Repetitive console records suppressed by source/module/message-prefix rules.
    ///
    /// The rules affect the console sink only; the diagnostic file keeps every record unless
    /// [`Self::mute_in_file`] is enabled. See `docs/logging.md` "Muting noisy logs".
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mute: Vec<LogMuteRule>,
    /// Whether [`Self::mute`] rules also suppress matching records in `simoder/logs/sc13modloader.log`.
    ///
    /// Defaults to `false`, so the diagnostic file remains the complete record set.
    #[serde(
        default,
        alias = "mute_in_file",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub mute_in_file: bool,
}

impl Default for DeveloperConsoleConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            capture_game_logs: true,
            capture_loader_logs: true,
            capture_mod_logs: true,
            level: LogLevel::Info,
            mute: Vec::new(),
            mute_in_file: false,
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

/// Explicit in-process automation scope stored under `automation` in `config.toon`.
///
/// The native-host game-operation callback grants city mutations (`load-city`, `save-city`,
/// `return-to-menu`, `close-game`, `select-tool` and `move-camera`) only while this table arms a
/// scope. The default scope names one exact city with `regionId`, `cityId` and `cityUid`. With
/// `sandboxClass: true` and no identifiers, the scope instead admits any game-side Sandbox city,
/// which the router validates against native region data before dispatch. Explicit identifiers
/// always narrow the scope to that exact city, even when `sandboxClass` is also set.
///
/// Unlike the preference tables beside it, the table authorizes behaviour, so it rejects every
/// unknown field: a misspelled key must fail the load instead of silently arming a route set the
/// operator did not write. An absent table means `sandbox: false`.
///
/// `SIMODER_AUTOMATION_SANDBOX` on the game process overrides this table when present and always
/// names one exact city. See `docs/architecture/mcp-devtool.md` for precedence and the mutation
/// scope it authorizes.
/// Default deadline for an in-game MCP consent prompt (`automation.promptTimeoutSeconds`).
pub const DEFAULT_PROMPT_TIMEOUT_SECONDS: u16 = 120;
/// Lower bound accepted for `automation.promptTimeoutSeconds`.
pub const MIN_PROMPT_TIMEOUT_SECONDS: u16 = 10;
/// Upper bound accepted for `automation.promptTimeoutSeconds`.
pub const MAX_PROMPT_TIMEOUT_SECONDS: u16 = 600;

/// Whether `automation.allowPromptOutsideScope` defaults to a prompt (`true` once armed).
const fn default_allow_prompt_outside_scope() -> bool {
    true
}

/// Whether the prompt timeout is still at its default (omitted from the seeded file).
const fn is_default_prompt_timeout(value: &u16) -> bool {
    *value == DEFAULT_PROMPT_TIMEOUT_SECONDS
}

/// Whether the prompt-outside-scope flag is still at its default (`true`, omitted from the seed).
const fn is_true(value: &bool) -> bool {
    *value
}

/// In-process MCP automation scope and prompt/consent policy table (`automation`).
///
/// The host and the native MCP module treat this table as the single source of truth for the
/// authorized city scope and the one-shot out-of-scope prompt policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct AutomationConfig {
    /// Whether the MCP native host may use the in-process automation scope declared below.
    ///
    /// Defaults to `false`; enabling it requires either all three identifiers of the authorized
    /// city or `sandboxClass: true` with no identifiers.
    pub sandbox: bool,
    /// Whether an armed scope with no identifiers admits any game-side Sandbox city.
    ///
    /// Defaults to `false` and is only valid next to `sandbox: true`. Explicit identifiers take
    /// precedence over this allowance, so a table that names a city stays exact even when this is
    /// set. The router still validates the concrete target or active city against native Sandbox
    /// region data. See `docs/architecture/mcp-devtool.md`.
    #[serde(alias = "sandbox_class", skip_serializing_if = "std::ops::Not::not")]
    pub sandbox_class: bool,
    /// Region that contains the single authorized city.
    #[serde(alias = "region_id", skip_serializing_if = "Option::is_none")]
    pub region_id: Option<NonZeroU32>,
    /// Box/city identifier of the single authorized city inside [`Self::region_id`].
    #[serde(alias = "city_id", skip_serializing_if = "Option::is_none")]
    pub city_id: Option<NonZeroU32>,
    /// Persisted city UID that identifies the authorized city inside the region.
    #[serde(alias = "city_uid", skip_serializing_if = "Option::is_none")]
    pub city_uid: Option<NonZeroU32>,
    /// Whether an MCP target outside the explicit scope (or not covered by the sandbox class) may
    /// ask the user in-game for one-shot consent instead of receiving the immediate scope denial.
    ///
    /// Defaults to `true` once the table is armed; it has no effect while `sandbox: false` (no
    /// automation route is advertised and no modal can be opened). Setting it to `false` keeps
    /// the pre-consent behaviour: an out-of-scope target is denied immediately. Explicit ids stay
    /// exact; a sandbox-class scope already covers any game-side Sandbox city without a prompt.
    #[serde(
        alias = "allow_prompt_outside_scope",
        alias = "promptOutsideScope",
        alias = "prompt_outside_scope",
        default = "default_allow_prompt_outside_scope",
        skip_serializing_if = "is_true"
    )]
    pub allow_prompt_outside_scope: bool,
    /// Deadline in seconds for an in-game MCP consent prompt; a prompt with no decision by the
    /// deadline is a denial.
    ///
    /// Defaults to [`DEFAULT_PROMPT_TIMEOUT_SECONDS`] (`120`); accepted range
    /// [`MIN_PROMPT_TIMEOUT_SECONDS`]..=[`MAX_PROMPT_TIMEOUT_SECONDS`] (`10..=600`). Out of range
    /// fails the strict load.
    #[serde(
        alias = "prompt_timeout_seconds",
        default = "default_prompt_timeout_seconds",
        skip_serializing_if = "is_default_prompt_timeout"
    )]
    pub prompt_timeout_seconds: u16,
}

const fn default_prompt_timeout_seconds() -> u16 {
    DEFAULT_PROMPT_TIMEOUT_SECONDS
}

impl Default for AutomationConfig {
    fn default() -> Self {
        Self {
            sandbox: false,
            sandbox_class: false,
            region_id: None,
            city_id: None,
            city_uid: None,
            allow_prompt_outside_scope: true,
            prompt_timeout_seconds: DEFAULT_PROMPT_TIMEOUT_SECONDS,
        }
    }
}

impl AutomationConfig {
    /// Whether this table arms a complete automation scope, and therefore the MCP
    /// `session.mutate` grant.
    ///
    /// True only when [`Self::sandbox`] is set and the table passes the same validation as the
    /// loader: either all three exact-city identifiers (`regionId`, `cityId`, `cityUid`) or
    /// `sandboxClass: true` with no identifiers. A `sandbox: false` table, even with staged
    /// identifiers, is not armed. [`AutomationConfig`] is the single source of truth for both the
    /// host's in-process city scope and the native MCP module's `session.mutate` grant; the MCP
    /// module mirrors this predicate in `Simoder-DevTools-MCP`
    /// `crates/simoder-mcp/src/grants.rs`. The retired `mcp.allowGameActions` table and
    /// `SIMODER_MCP_ALLOW_GAME_ACTIONS` override no longer influence either decision.
    pub fn is_armed(&self) -> bool {
        self.sandbox && validate_automation(self).is_ok()
    }

    /// Whether an out-of-scope target may open an in-game consent prompt.
    ///
    /// The prompt is possible only when this table is armed (`sandbox: true` and a valid scope)
    /// **and** [`Self::allow_prompt_outside_scope`] is set; a `sandbox: false` table or
    /// `allowPromptOutsideScope: false` keeps the immediate denial. The timeout is
    /// [`Self::prompt_timeout_seconds`].
    pub fn allows_prompt_outside_scope(&self) -> bool {
        self.allow_prompt_outside_scope && self.is_armed()
    }
}

/// Optional override for automatic script-mod reload at startup.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HotReloadConfig {
    /// Legacy setting accepted for configuration compatibility and ignored by the compiler.
    #[serde(
        rename = "typescriptToolchain",
        alias = "typescript_toolchain",
        skip_serializing
    )]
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
    /// Explicit in-process automation scope for the native-host game operations.
    #[serde(rename = "automation")]
    pub automation: AutomationConfig,
    /// Unified 100% chunk-based D3D9 renderer quality preset and `custom` overrides.
    #[serde(default, rename = "renderer")]
    pub renderer: RendererConfig,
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
            automation: AutomationConfig::default(),
            renderer: RendererConfig::default(),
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
    #[serde(default, rename = "automation")]
    automation: AutomationConfig,
    #[serde(
        default,
        rename = "renderer",
        skip_serializing_if = "RendererConfig::is_default"
    )]
    renderer: RendererConfig,
}

/// Generate the canonical default `config.toon` text from [`DeveloperConsoleConfig::default`] via [`serde_toon`].
///
/// # Errors
///
/// Returns [`FormatError::Toon`] when the default bootstrap document cannot be encoded.
pub fn default_config_text() -> Result<String, FormatError> {
    let mut text = toon_to_string(&ToonBootstrapConfig::default())?;
    text.push('\n');
    Ok(text)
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
        validate_console_mute(&cfg.developer_console)?;
        validate_automation(&cfg.automation)?;
        let _ = cfg.renderer.resolve()?;
        Ok(cfg)
    }

    /// Parse and validate `config.toon` bootstrap settings from strict TOON source text.
    ///
    /// Requires a `developerConsole` object, validates [`DeveloperConsoleConfig::level`], and
    /// requires an armed [`AutomationConfig`] to be either one complete exact city or a sandbox-class
    /// allowance.
    pub fn from_toon(source: &str) -> Result<Self, FormatError> {
        let root: ToonBootstrapConfig = parse_toon_typed(source)?;
        Self::from_toon_bootstrap(root)
    }

    fn from_toon_bootstrap(root: ToonBootstrapConfig) -> Result<Self, FormatError> {
        Self::validate_threshold(root.developer_console.level)?;
        validate_console_mute(&root.developer_console)?;
        validate_automation(&root.automation)?;
        let _ = root.renderer.resolve()?;
        let config = Self {
            auto_approve_native_updates: root.auto_approve_native_updates,
            dev_mode: root.dev_mode,
            hot_reload: root.hot_reload.unwrap_or_default(),
            developer_console: root.developer_console,
            automation: root.automation,
            renderer: root.renderer,
            ..Self::default()
        };
        Ok(config)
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

/// Reject malformed `developerConsole.mute` rules with an error naming the offending field.
///
/// The rule list is a preference, not an authorization table, so it is validated here instead of by
/// `deny_unknown_fields` on the console table: an unknown key beside `mute` still degrades to the
/// loader warning, while a malformed rule (unknown rule field, all three match fields absent, an empty
/// or oversized field, more than [`MAX_CONSOLE_MUTE_RULES`] rules, or a level other than `debug`/`info`)
/// fails the parse. Refusing an invalid rule is safer than silently muting nothing or muting too much.
fn validate_console_mute(console: &DeveloperConsoleConfig) -> Result<(), FormatError> {
    if console.mute.len() > MAX_CONSOLE_MUTE_RULES {
        return Err(FormatError::ConfigValidation(format!(
            "developerConsole.mute supports at most {MAX_CONSOLE_MUTE_RULES} rules (found {})",
            console.mute.len()
        )));
    }
    for (index, rule) in console.mute.iter().enumerate() {
        if rule.source.is_none() && rule.module.is_none() && rule.text_prefix.is_none() {
            return Err(FormatError::ConfigValidation(format!(
                "developerConsole.mute[{index}] must define at least one of source, module or textPrefix"
            )));
        }
        for (field, value) in [
            ("module", rule.module.as_deref()),
            ("textPrefix", rule.text_prefix.as_deref()),
        ] {
            let Some(value) = value else {
                continue;
            };
            if value.is_empty() {
                return Err(FormatError::ConfigValidation(format!(
                    "developerConsole.mute[{index}].{field} must not be empty"
                )));
            }
            if value.len() > MAX_CONSOLE_MUTE_FIELD_BYTES {
                return Err(FormatError::ConfigValidation(format!(
                    "developerConsole.mute[{index}].{field} must be at most {MAX_CONSOLE_MUTE_FIELD_BYTES} bytes (found {})",
                    value.len()
                )));
            }
        }
        if let Some(levels) = &rule.levels {
            if levels.is_empty() {
                return Err(FormatError::ConfigValidation(format!(
                    "developerConsole.mute[{index}].levels must not be empty; omit it to mute debug only"
                )));
            }
            if let Some(level) = levels
                .iter()
                .find(|level| !matches!(level, LogLevel::Debug | LogLevel::Info))
            {
                return Err(FormatError::ConfigValidation(format!(
                    "developerConsole.mute[{index}].levels may only contain debug and info, found '{}'",
                    level.as_str().to_lowercase()
                )));
            }
        }
    }
    Ok(())
}

/// Reject an [`AutomationConfig`] whose armed scope is incomplete or inconsistent.
///
/// `sandboxClass: true` is meaningful only next to `sandbox: true`. With `sandbox: true` the table
/// must either name the complete exact city (`regionId`, `cityId` and `cityUid`) or declare
/// `sandboxClass: true` with no identifiers at all; partial identifiers are always an error, because
/// a table that pins some fields must not silently widen into the class scope. Staged identifiers
/// next to `sandbox: false` stay valid, so an operator can prepare the target and enable it later;
/// only an armed scope without a usable city or class allowance is an error.
fn validate_automation(automation: &AutomationConfig) -> Result<(), FormatError> {
    if !(MIN_PROMPT_TIMEOUT_SECONDS..=MAX_PROMPT_TIMEOUT_SECONDS)
        .contains(&automation.prompt_timeout_seconds)
    {
        return Err(FormatError::ConfigValidation(format!(
            "automation.promptTimeoutSeconds must be between {MIN_PROMPT_TIMEOUT_SECONDS} and {MAX_PROMPT_TIMEOUT_SECONDS} seconds (found {})",
            automation.prompt_timeout_seconds
        )));
    }
    if automation.sandbox_class && !automation.sandbox {
        return Err(FormatError::ConfigValidation(
            "automation.sandboxClass requires automation.sandbox: true".to_string(),
        ));
    }
    if !automation.sandbox {
        return Ok(());
    }
    let identifiers = [
        automation.region_id.is_some(),
        automation.city_id.is_some(),
        automation.city_uid.is_some(),
    ];
    match identifiers.iter().filter(|present| **present).count() {
        3 => Ok(()),
        0 if automation.sandbox_class => Ok(()),
        0 => Err(FormatError::ConfigValidation(
            "automation.sandbox requires automation.regionId, automation.cityId and automation.cityUid, or automation.sandboxClass: true"
                .to_string(),
        )),
        _ => Err(FormatError::ConfigValidation(
            "automation.sandbox requires all three of automation.regionId, automation.cityId and automation.cityUid when any identifier is set"
                .to_string(),
        )),
    }
}

/// Key names accepted at each level of `config.toon`, camelCase and snake_case alike.
const CONFIG_ROOT_KEYS: &[&str] = &[
    "autoApproveNativeUpdates",
    "auto_approve_native_updates",
    "automation",
    "developerConsole",
    "developer_console",
    "devMode",
    "dev_mode",
    "hotReload",
    "hot_reload",
    "renderer",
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
    "mute",
    "muteInFile",
    "mute_in_file",
];
const CONFIG_HOT_RELOAD_KEYS: &[&str] = &["enabled", "typescriptToolchain", "typescript_toolchain"];

/// Collect the dotted paths of keys `config.toon` does not define.
///
/// The parser tolerates them, so this is how the loader can say "you wrote `developerConsole.devMode`
/// instead of a root-level `devMode`" instead of either failing silently or starting with the setting
/// dropped and no explanation. `automation` is deliberately absent from the nested walk: its own
/// strict schema rejects unknown fields, so a typo there fails the load before this report runs.
/// The retired `mcp` table is no longer a root key (and no longer functional), so an old config
/// that still carries it is reported as an unknown root key and ignored. A legacy `diagnostics`
/// table (from the retired `rt-dump` diagnostic build) is likewise an unknown root key and is
/// reported like any other.
fn collect_unknown_config_keys(raw: &str) -> Vec<String> {
    let Ok(ToonValue::Object(root)) = parse_toon(raw) else {
        return Vec::new();
    };
    let mut unknown = Vec::new();
    for (key, value) in root.iter() {
        let nested = match key.as_str() {
            "developerConsole" | "developer_console" => {
                Some(("developerConsole.", CONFIG_CONSOLE_KEYS))
            }
            "hotReload" | "hot_reload" => Some(("hotReload.", CONFIG_HOT_RELOAD_KEYS)),
            "renderer" => Some(("renderer.", CONFIG_RENDERER_KEYS)),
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
/// the parse. `devMode`, `hotReload` and `automation` are root-level siblings of that table, never
/// children of it. Unknown keys never fail the load; they are collected in
/// [`LoaderConfig::unknown_config_keys`] so the loader can warn about them after the console exists.
/// The `automation` table is strict: it authorizes game mutations, so an unknown key inside it
/// fails [`LoaderConfig::from_toon`] instead of being reported. The retired `mcp` table is a
/// non-functional unknown root key and is reported/ignored like any other.
pub fn load_or_create_config(simoder_directory: &Path) -> Result<LoaderConfig, FormatError> {
    fs::create_dir_all(simoder_directory)?;
    let path = simoder_directory.join(CONFIG_TOON_FILE_NAME);
    if !path.try_exists()? {
        write_atomic(&path, default_config_text()?.as_bytes())?;
    }
    let root: ToonBootstrapConfig = load_toon_file_typed(&path)?;
    let mut config = LoaderConfig::from_toon_bootstrap(root)?;
    if let Ok(raw) = fs::read_to_string(&path) {
        config.unknown_config_keys = collect_unknown_config_keys(&raw);
    }
    Ok(config)
}
