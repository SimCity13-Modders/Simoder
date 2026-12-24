#![forbid(unsafe_code)]

//! Effective in-process automation-sandbox scope for the native-host game operations.
//!
//! A declaration authorizes either one exact city ([`Scope::Exact`]) or any game-side Sandbox city
//! ([`Scope::SandboxClass`]) plus the origin that granted it. Two declarations can grant it, and the
//! environment always wins:
//!
//! 1. [`SANDBOX_ENVIRONMENT_VARIABLE`] on the game process: a JSON object with positive
//!    `regionId`, `cityId` and `cityUid` fields, set by whatever launched the game. It always names
//!    one exact city.
//! 2. `automation` in `simoder/config.toon`: `sandbox: true` with the same three identifiers, or
//!    `sandbox: true` with `sandboxClass: true` and no identifiers, published once by the one-shot
//!    loader.
//!
//! Explicit identifiers win over the sandbox-class allowance: a table that names a complete city
//! stays exact even when `sandboxClass` is set. A sandbox-class scope is resolved to a concrete
//! city by the router on the game thread, which validates the requested or active target against
//! native Sandbox region data before dispatch and before commit.
//!
//! A present but malformed environment value grants nothing and does **not** fall back to the
//! file: the environment is the operator's explicit override, so its failure must stay visible
//! instead of silently arming a city the file declared.

use simoder_formats::AutomationConfig;

use crate::game_operations::SandboxTarget;

#[cfg(all(windows, not(test)))]
use std::sync::OnceLock;

/// Environment variable overriding the `automation` table with a JSON sandbox target.
pub(crate) const SANDBOX_ENVIRONMENT_VARIABLE: &str = "SIMODER_AUTOMATION_SANDBOX";

/// Defensive byte ceiling for the environment value; a valid target needs well under 100 bytes.
const MAX_ENVIRONMENT_BYTES: usize = 256;

/// Origin of the effective automation scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScopeSource {
    /// The launcher set [`SANDBOX_ENVIRONMENT_VARIABLE`] on the game process.
    Environment,
    /// `automation.sandbox` in `simoder/config.toon`.
    Config,
}

impl ScopeSource {
    /// Name the origin in the `simoder.mcp.probe` line.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Environment => "env",
            Self::Config => "config",
        }
    }
}

/// What an effective automation declaration authorizes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope {
    /// One exact game-side Sandbox city named by the declaration.
    Exact(SandboxTarget),
    /// Any game-side Sandbox city; the router validates the concrete target at dispatch.
    SandboxClass,
}

impl Scope {
    /// Name the scope kind in the `simoder.mcp.probe` line.
    pub(crate) const fn describe(self) -> &'static str {
        match self {
            Self::Exact(_) => "configured",
            Self::SandboxClass => "class",
        }
    }
}

/// One effective scope together with the declaration that granted it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AutomationScope {
    /// What the declaration authorizes.
    pub(crate) scope: Scope,
    /// Granting declaration, reported by the startup probe.
    pub(crate) source: ScopeSource,
}

/// Prompt policy from the same strict `automation` table.
///
/// The environment override only replaces the *target* scope; the prompt switch and timeout come
/// from the file table, and a prompt is possible only while the file table itself is armed
/// (`sandbox: true` + a valid exact/class scope). `sandbox: false` or
/// `allowPromptOutsideScope: false` keeps the immediate scope denial.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PromptPolicy {
    /// `automation.allowPromptOutsideScope` (default `true`).
    pub(crate) allow_prompt_outside_scope: bool,
    /// `automation.promptTimeoutSeconds` (`10..=600`, default `120`).
    pub(crate) prompt_timeout_seconds: u16,
    /// Whether the file `automation` table is armed (`sandbox: true` + valid scope).
    pub(crate) armed: bool,
}

impl PromptPolicy {
    /// Map a validated [`AutomationConfig`] to its prompt policy.
    pub(crate) fn from_automation(automation: &AutomationConfig) -> Self {
        Self {
            allow_prompt_outside_scope: automation.allow_prompt_outside_scope,
            prompt_timeout_seconds: automation.prompt_timeout_seconds,
            armed: automation.is_armed(),
        }
    }

    /// Whether an out-of-scope target may open an in-game prompt instead of the immediate denial.
    pub(crate) const fn allows_prompt(self) -> bool {
        self.armed && self.allow_prompt_outside_scope
    }
}

/// Scope published by the one-shot loader from `simoder/config.toon`.
#[cfg(all(windows, not(test)))]
static CONFIG_SCOPE: OnceLock<Option<Scope>> = OnceLock::new();

/// Prompt policy published by the one-shot loader from `simoder/config.toon`.
#[cfg(all(windows, not(test)))]
static CONFIG_PROMPT_POLICY: OnceLock<PromptPolicy> = OnceLock::new();

/// Map a validated [`AutomationConfig`] to the scope it authorizes.
///
/// Returns `None` while `sandbox` is `false`. Explicit identifiers take precedence over
/// [`AutomationConfig::sandbox_class`], so a table that names a complete city stays exact even when
/// the allowance is set. Loader validation already rejects partial identifiers and a class
/// allowance without `sandbox`, so such a table can only come from a caller-built value; it grants
/// nothing instead of guessing at the missing identifier or widening into the class scope.
pub(crate) fn config_scope(automation: &AutomationConfig) -> Option<Scope> {
    if !automation.sandbox {
        return None;
    }
    match (
        automation.region_id,
        automation.city_id,
        automation.city_uid,
    ) {
        (Some(region_id), Some(city_id), Some(city_uid)) => Some(Scope::Exact(SandboxTarget::new(
            region_id, city_id, city_uid,
        ))),
        (None, None, None) if automation.sandbox_class => Some(Scope::SandboxClass),
        _ => None,
    }
}

/// Resolve the effective scope from both declarations without touching process state.
///
/// Presence of `environment` is authoritative: when it is `Some`, `configured` is never consulted,
/// even if the environment value is malformed. This is the env-over-config precedence the probe
/// reports.
pub(crate) fn resolve_scope(
    environment: Option<&str>,
    configured: Option<Scope>,
) -> Option<AutomationScope> {
    match environment {
        Some(value) => parse_environment_scope(value).map(|target| AutomationScope {
            scope: Scope::Exact(target),
            source: ScopeSource::Environment,
        }),
        None => configured.map(|scope| AutomationScope {
            scope,
            source: ScopeSource::Config,
        }),
    }
}

/// Decode the launcher-provided JSON sandbox target. Oversized or malformed input grants nothing.
fn parse_environment_scope(value: &str) -> Option<SandboxTarget> {
    (value.len() <= MAX_ENVIRONMENT_BYTES).then_some(())?;
    serde_json::from_str(value).ok()
}

/// Publish the scope `config.toon` declared.
///
/// The bootstrap coordinator claims this exactly once per process; a second call keeps the first
/// published value so a late or repeated boot cannot change the armed city.
#[cfg(all(windows, not(test)))]
pub(crate) fn publish_config_scope(automation: &AutomationConfig) {
    let _ = CONFIG_SCOPE.set(config_scope(automation));
    let _ = CONFIG_PROMPT_POLICY.set(PromptPolicy::from_automation(automation));
}

/// Resolve the live scope from the process environment and the published file scope.
#[cfg(all(windows, not(test)))]
pub(crate) fn effective() -> Option<AutomationScope> {
    let environment = std::env::var(SANDBOX_ENVIRONMENT_VARIABLE).ok();
    resolve_scope(
        environment.as_deref(),
        CONFIG_SCOPE.get().copied().flatten(),
    )
}

/// Resolve the live prompt policy from the published file table (default policy when unpublished).
#[cfg(all(windows, not(test)))]
pub(crate) fn effective_prompt_policy() -> PromptPolicy {
    CONFIG_PROMPT_POLICY
        .get()
        .copied()
        .unwrap_or_else(|| PromptPolicy::from_automation(&AutomationConfig::default()))
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use super::*;

    const ENVIRONMENT_SCOPE: &str = r#"{"regionId":6,"cityId":34,"cityUid":1026}"#;

    fn target(region_id: u32, city_id: u32, city_uid: u32) -> SandboxTarget {
        serde_json::from_str(&format!(
            r#"{{"regionId":{region_id},"cityId":{city_id},"cityUid":{city_uid}}}"#
        ))
        .expect("test sandbox target decodes")
    }

    fn nonzero(value: u32) -> NonZeroU32 {
        NonZeroU32::new(value).expect("test identifier is positive")
    }

    fn automation(
        sandbox: bool,
        sandbox_class: bool,
        ids: Option<(u32, u32, u32)>,
    ) -> AutomationConfig {
        AutomationConfig {
            sandbox,
            sandbox_class,
            region_id: ids.map(|(region_id, _, _)| nonzero(region_id)),
            city_id: ids.map(|(_, city_id, _)| nonzero(city_id)),
            city_uid: ids.map(|(_, _, city_uid)| nonzero(city_uid)),
            ..AutomationConfig::default()
        }
    }

    /// The variable name is the contract the MCP documentation and launchers use.
    #[test]
    fn environment_variable_name_is_pinned() {
        assert_eq!(SANDBOX_ENVIRONMENT_VARIABLE, "SIMODER_AUTOMATION_SANDBOX");
    }

    /// Config path: an enabled table arms either the complete exact city or the Sandbox class.
    #[test]
    fn config_scope_requires_an_enabled_complete_city_or_class_allowance() {
        assert_eq!(
            config_scope(&automation(true, false, Some((6, 34, 1026)))),
            Some(Scope::Exact(target(6, 34, 1026)))
        );
        assert_eq!(
            config_scope(&automation(true, true, None)),
            Some(Scope::SandboxClass)
        );
        assert_eq!(config_scope(&automation(false, true, None)), None);
        assert_eq!(
            config_scope(&automation(false, false, Some((6, 34, 1026)))),
            None
        );
        assert_eq!(config_scope(&automation(false, false, None)), None);
        assert_eq!(
            config_scope(&automation(true, false, None)),
            None,
            "an armed table without identifiers or the class allowance grants nothing"
        );
        let mut partial = automation(true, false, Some((6, 34, 1026)));
        partial.city_uid = None;
        assert_eq!(config_scope(&partial), None);
        partial.sandbox_class = true;
        assert_eq!(
            config_scope(&partial),
            None,
            "partial identifiers never widen into the class scope"
        );
    }

    /// Explicit identifiers win over the class allowance and the environment stays exact-city.
    #[test]
    fn sandbox_class_never_widens_explicit_identifiers_or_the_environment() {
        let pinned = target(6, 34, 1026);
        let exact = config_scope(&automation(true, true, Some((6, 34, 1026))))
            .expect("explicit identifiers arm the exact scope");
        assert_eq!(exact, Scope::Exact(pinned));
        assert_eq!(exact.describe(), "configured");

        let class = config_scope(&automation(true, true, None)).expect("class scope arms");
        assert_eq!(class, Scope::SandboxClass);
        assert_eq!(class.describe(), "class");

        let resolved = resolve_scope(Some(ENVIRONMENT_SCOPE), Some(Scope::SandboxClass))
            .expect("the environment overrides the class declaration");
        assert_eq!(resolved.source, ScopeSource::Environment);
        assert_eq!(resolved.scope, Scope::Exact(pinned));

        let configured_class =
            resolve_scope(None, Some(Scope::SandboxClass)).expect("class scope resolves");
        assert_eq!(configured_class.source, ScopeSource::Config);
        assert_eq!(configured_class.scope, Scope::SandboxClass);
    }

    /// Precedence: the environment value replaces the file scope when both are present.
    #[test]
    fn environment_wins_over_config() {
        let from_config = target(6, 34, 1026);
        let resolved = resolve_scope(Some(ENVIRONMENT_SCOPE), Some(Scope::Exact(from_config)))
            .expect("environment scope resolves");
        assert_eq!(resolved.source, ScopeSource::Environment);
        assert_eq!(
            resolved.scope,
            Scope::Exact(from_config),
            "the environment target wins"
        );
        assert_eq!(ScopeSource::Environment.as_str(), "env");

        let only_config =
            resolve_scope(None, Some(Scope::Exact(from_config))).expect("config scope resolves");
        assert_eq!(only_config.source, ScopeSource::Config);
        assert_eq!(only_config.scope, Scope::Exact(from_config));
        assert_eq!(ScopeSource::Config.as_str(), "config");

        assert_eq!(resolve_scope(None, None), None);
    }

    /// A present environment value wins even when malformed: it grants nothing and does not fall
    /// back to the file, so a broken launcher override stays visible instead of arming another city.
    #[test]
    fn malformed_environment_grants_nothing_instead_of_falling_back() {
        for value in [
            "",
            "1",
            "garbage",
            r#"{"regionId":0,"cityId":34,"cityUid":1026}"#,
            r#"{"regionId":6,"cityId":34}"#,
            r#"{"regionId":6,"cityId":34,"cityUid":1026,"extra":true}"#,
        ] {
            assert_eq!(
                resolve_scope(Some(value), Some(Scope::Exact(target(6, 34, 1026)))),
                None,
                "{value} must not grant a scope"
            );
            assert_eq!(
                resolve_scope(Some(value), Some(Scope::SandboxClass)),
                None,
                "{value} must not fall back to the class declaration"
            );
        }
        let oversized = format!(r#"{{"padding":"{}"}}"#, "x".repeat(MAX_ENVIRONMENT_BYTES));
        assert_eq!(resolve_scope(Some(&oversized), None), None);
    }

    /// The environment form the MCP server documents resolves to the exact configured city.
    #[test]
    fn environment_target_decodes_the_documented_shape() {
        let resolved = resolve_scope(Some(ENVIRONMENT_SCOPE), None).expect("scope");
        assert_eq!(resolved.scope, Scope::Exact(target(6, 34, 1026)));
    }
}
