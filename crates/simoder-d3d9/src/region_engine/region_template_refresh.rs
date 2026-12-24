#![forbid(unsafe_code)]

//! Launcher region-template cache refresh.
//!
//! The retail launcher builds its Play/Create Game lists from two in-memory caches that its offline
//! preload fills once (`696447EA.js`, `cLauncher3D.DoPreload`): `cLauncher3D.mDataCache.
//! mRegionTemplateMap` (from `RegionTemplates`) and `cLauncher3D.mDataCache.mUserRegions` (from
//! `PlayingRegions`). The Create Game carousel, Join filters and region-name lookups read only
//! `mRegionTemplateMap`; the launcher never re-queries it while the page stays open.
//!
//! Region declarations are now re-applied when the enabled region-declaring mod set changes (see
//! `IntegratedSimoderRuntime::refresh_region_declarations_after_mod_change`), and the declared
//! packages are re-mounted through the resource bridge. That makes the native `RegionTemplates`
//! query see the enabled/disabled region, but the already-loaded launcher page would keep showing
//! its preload snapshot until the game restarts. This module owns the bounded, fail-closed refresh:
//! it re-queries `RegionTemplates` and `PlayingRegions` through the game's own `Client.
//! RequestGameData` binding, hands the results to the game's own `cMyGamesController.
//! SetRegionTemplates` / `SetUserRegions`, and re-renders the Create Game carousel when its tab
//! controls are mounted. It never copies or rebuilds retail controls and never throws into the page:
//! any missing binding or query failure reports a typed outcome and the caller retries (bounded).
//!
//! The Play/Resume grid is not force-re-rendered while another panel may be open; its data cache is
//! updated so the next render (or tab switch) uses the live region list. Existing saves are never
//! deleted by disabling a region mod.

/// Reply prefix returned by [`REGION_TEMPLATE_REFRESH_SCRIPT`].
pub const REFRESH_REPLY_PREFIX: &str = "simoder:region-templates:";

/// Reply returned when the launcher caches were refreshed: `...:ok:<templates>:<regions>` where
/// `<regions>` is `-1` when the `PlayingRegions` refresh was skipped or failed.
pub const REFRESH_OK_PREFIX: &str = "simoder:region-templates:ok:";

/// Interval between retries while the launcher page is not ready to answer the refresh.
pub const REFRESH_RETRY_INTERVAL_MS: u64 = 500;

/// Maximum attempts per declaration epoch before the refresh gives up until the page changes.
pub const MAX_REFRESH_ATTEMPTS: u32 = 40;

/// Strict-ES5 renderer function evaluated by `eval_active_view_script` in the active EAWebKit
/// view to refresh the launcher caches. It must stay a function expression taking the packet
/// argument (`p`): the host applicator installs it as `renderer` and calls `renderer(p)`, so an
/// eagerly invoked IIFE would make that call fail with "script invocation failed".
///
/// The script only uses the game's published bindings (`window.Client.RequestGameData` and the
/// `cMyGamesController` methods the launcher preload itself calls). Every step is guarded; a missing
/// binding or failed query returns a typed status string instead of throwing, and the launcher's
/// existing selection is dropped only when its template no longer exists.
pub const REGION_TEMPLATE_REFRESH_SCRIPT: &str = r#"(function (p) {
    "use strict";
    try {
        var client = window.Client;
        var game = window.simcity;
        var launcher = game && game.cLauncher3D;
        var panel = launcher && launcher.mPanels && launcher.mPanels.MY_GAMES_PANEL;
        var controller = panel && panel.controller ? panel.controller : (game && game.cMyGamesController);
        if (!client || typeof client.RequestGameData !== "function") {
            return "simoder:region-templates:no-client";
        }
        if (!launcher || !launcher.mDataCache || !controller ||
            typeof controller.SetRegionTemplates !== "function" ||
            typeof controller.SetUserRegions !== "function") {
            return "simoder:region-templates:no-launcher";
        }
        var unwrap = function (raw) {
            if (typeof raw === "string") { raw = JSON.parse(raw); }
            if (Object.prototype.toString.call(raw) === "[object Array]" && raw.length === 1 &&
                raw[0] && raw[0].json !== undefined) { raw = raw[0]; }
            if (raw && raw.json !== undefined) { raw = raw.json; }
            return raw;
        };
        var templatesReply = unwrap(client.RequestGameData("RegionTemplates"));
        var templates = templatesReply && templatesReply.regionTemplates;
        if (!templates || typeof templates !== "object") {
            return "simoder:region-templates:no-templates";
        }
        controller.SetRegionTemplates(templates);
        var templateCount = 0;
        for (var key in templates) {
            if (Object.prototype.hasOwnProperty.call(templates, key)) { templateCount += 1; }
        }
        var regionCount = -1;
        try {
            var regionsReply = unwrap(client.RequestGameData("PlayingRegions"));
            var regions = regionsReply && regionsReply.regions;
            if (regions && typeof regions === "object") {
                controller.SetUserRegions(regions);
                regionCount = 0;
                for (var regionKey in regions) {
                    if (Object.prototype.hasOwnProperty.call(regions, regionKey)) { regionCount += 1; }
                }
            }
        } catch (_regions) { regionCount = -1; }
        var handler = panel && panel.uiHandler;
        if (handler && handler.mCreateTab) {
            try {
                var map = launcher.mDataCache.mRegionTemplateMap;
                var createTab = handler.mCreateTab;
                if (createTab.mCurrentTemplate &&
                    (!map || !map[String(createTab.mCurrentTemplate.key)])) {
                    createTab.mCurrentTemplate = null;
                }
                if (typeof createTab.ShowRegionTemplates === "function") {
                    createTab.ShowRegionTemplates();
                }
            } catch (_createTab) {}
        }
        return "simoder:region-templates:ok:" + templateCount + ":" + regionCount;
    } catch (error) {
        return "simoder:region-templates:error:" + String((error && error.message) || error);
    }
})"#;

/// Typed result parsed from a [`REGION_TEMPLATE_REFRESH_SCRIPT`] reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegionTemplateRefreshOutcome {
    /// The launcher caches were refreshed (`templates` entries; `regions` when `PlayingRegions`
    /// answered, `None` when that secondary query was skipped or failed).
    Applied {
        /// Number of template entries the refreshed map now holds.
        templates: usize,
        /// Number of user-region entries handed to `SetUserRegions`, when that succeeded.
        regions: Option<usize>,
    },
    /// The active view has no `window.Client` / `RequestGameData` binding (not the launcher).
    NoClient,
    /// The launcher controller / data cache is not mounted in the active view.
    NoLauncher,
    /// The native `RegionTemplates` reply carried no usable template table.
    NoTemplates,
    /// The script reported an in-page exception.
    Error(String),
    /// The reply did not carry the module's prefix or a known status.
    Unexpected(String),
}

impl RegionTemplateRefreshOutcome {
    /// Whether the launcher caches were refreshed and no further attempt is needed.
    pub const fn is_applied(&self) -> bool {
        matches!(self, Self::Applied { .. })
    }

    /// Whether the active view is simply not the launcher (a retry is expected later).
    pub const fn is_not_launcher(&self) -> bool {
        matches!(self, Self::NoClient | Self::NoLauncher)
    }
}

/// Parse one script reply into a typed outcome.
///
/// Accepts only this module's prefix; anything else is [`RegionTemplateRefreshOutcome::Unexpected`]
/// so a transport or page error can never be mistaken for a successful refresh.
pub fn parse_region_template_refresh_reply(reply: &str) -> RegionTemplateRefreshOutcome {
    let trimmed = reply.trim();
    let Some(rest) = trimmed.strip_prefix(REFRESH_REPLY_PREFIX) else {
        return RegionTemplateRefreshOutcome::Unexpected(trimmed.to_string());
    };
    if let Some(counts) = rest.strip_prefix("ok:") {
        let mut parts = counts.split(':');
        let templates = parts.next().and_then(|value| value.parse::<usize>().ok());
        let regions = parts.next().and_then(|value| value.parse::<i64>().ok());
        if let (Some(templates), Some(regions), None) = (templates, regions, parts.next()) {
            return RegionTemplateRefreshOutcome::Applied {
                templates,
                regions: usize::try_from(regions).ok(),
            };
        }
        return RegionTemplateRefreshOutcome::Unexpected(trimmed.to_string());
    }
    match rest {
        "no-client" => RegionTemplateRefreshOutcome::NoClient,
        "no-launcher" => RegionTemplateRefreshOutcome::NoLauncher,
        "no-templates" => RegionTemplateRefreshOutcome::NoTemplates,
        _ => match rest.strip_prefix("error:") {
            Some(message) => RegionTemplateRefreshOutcome::Error(message.to_string()),
            None => RegionTemplateRefreshOutcome::Unexpected(trimmed.to_string()),
        },
    }
}

/// Retry/episode state for the launcher cache refresh.
///
/// The first observed non-zero declaration epoch is the baseline (the startup pass is already
/// reflected by the launcher preload), so no refresh runs at boot. A later epoch (a live mod
/// enable/disable/refresh) triggers bounded attempts spaced by [`REFRESH_RETRY_INTERVAL_MS`] until
/// one succeeds; a page change resets the attempt budget.
#[derive(Debug, Clone, Default)]
pub struct RegionTemplateRefreshState {
    baseline_set: bool,
    applied_epoch: Option<u64>,
    attempt_epoch: Option<u64>,
    attempts: u32,
    last_attempt_ms: u64,
}

impl RegionTemplateRefreshState {
    /// Create a fresh state.
    pub const fn new() -> Self {
        Self {
            baseline_set: false,
            applied_epoch: None,
            attempt_epoch: None,
            attempts: 0,
            last_attempt_ms: 0,
        }
    }

    /// Whether the refresh script should be evaluated for `epoch` at `now_ms`.
    ///
    /// Returns `false` before the first pass (`epoch == 0`), on the baseline epoch, once the current
    /// epoch is applied, inside the retry interval, and after [`MAX_REFRESH_ATTEMPTS`] failures.
    pub fn should_attempt(&mut self, epoch: u64, now_ms: u64) -> bool {
        if epoch == 0 {
            return false;
        }
        if !self.baseline_set {
            self.baseline_set = true;
            self.applied_epoch = Some(epoch);
            return false;
        }
        if self.applied_epoch == Some(epoch) {
            return false;
        }
        if self.attempt_epoch != Some(epoch) {
            self.attempt_epoch = Some(epoch);
            self.attempts = 0;
            self.last_attempt_ms = 0;
        }
        if self.attempts >= MAX_REFRESH_ATTEMPTS {
            return false;
        }
        if self.attempts > 0
            && now_ms.saturating_sub(self.last_attempt_ms) < REFRESH_RETRY_INTERVAL_MS
        {
            return false;
        }
        self.last_attempt_ms = now_ms;
        self.attempts = self.attempts.saturating_add(1);
        true
    }

    /// Record one evaluated reply; returns `true` when the epoch is settled.
    ///
    /// Only [`RegionTemplateRefreshOutcome::Applied`] settles the epoch; every other outcome keeps
    /// the refresh pending for a bounded retry. The epoch is marked applied only by a reply that
    /// reports the refresh it was asked for, so a stale reply cannot settle a newer epoch.
    pub fn record(&mut self, epoch: u64, outcome: &RegionTemplateRefreshOutcome) -> bool {
        if outcome.is_applied() && self.attempt_epoch == Some(epoch) {
            self.applied_epoch = Some(epoch);
            self.attempts = 0;
            true
        } else {
            outcome.is_applied()
        }
    }

    /// Reset the attempt budget after a view/page change so the new page gets fresh attempts.
    pub fn reset_attempts(&mut self) {
        self.attempts = 0;
        self.last_attempt_ms = 0;
        self.attempt_epoch = None;
    }

    /// Number of attempts already spent on the current pending epoch.
    pub const fn attempts(&self) -> u32 {
        self.attempts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reply_parser_handles_every_typed_status_and_rejects_unknown_text() {
        assert_eq!(
            parse_region_template_refresh_reply("simoder:region-templates:ok:17:5"),
            RegionTemplateRefreshOutcome::Applied {
                templates: 17,
                regions: Some(5)
            }
        );
        assert_eq!(
            parse_region_template_refresh_reply("simoder:region-templates:ok:17:-1"),
            RegionTemplateRefreshOutcome::Applied {
                templates: 17,
                regions: None
            }
        );
        assert_eq!(
            parse_region_template_refresh_reply("simoder:region-templates:no-client"),
            RegionTemplateRefreshOutcome::NoClient
        );
        assert_eq!(
            parse_region_template_refresh_reply("simoder:region-templates:no-launcher"),
            RegionTemplateRefreshOutcome::NoLauncher
        );
        assert_eq!(
            parse_region_template_refresh_reply("simoder:region-templates:no-templates"),
            RegionTemplateRefreshOutcome::NoTemplates
        );
        assert_eq!(
            parse_region_template_refresh_reply("simoder:region-templates:error:boom"),
            RegionTemplateRefreshOutcome::Error("boom".to_string())
        );
        assert_eq!(
            parse_region_template_refresh_reply("ok:1:2"),
            RegionTemplateRefreshOutcome::Unexpected("ok:1:2".to_string())
        );
        assert_eq!(
            parse_region_template_refresh_reply("simoder:region-templates:ok:many:1"),
            RegionTemplateRefreshOutcome::Unexpected(
                "simoder:region-templates:ok:many:1".to_string()
            )
        );
    }

    #[test]
    fn state_skips_the_startup_baseline_then_retries_a_live_epoch_until_applied() {
        let mut state = RegionTemplateRefreshState::new();
        assert!(!state.should_attempt(0, 0), "no pass yet");
        assert!(
            !state.should_attempt(1, 1),
            "startup pass is reflected by preload"
        );
        assert!(!state.should_attempt(1, 2), "same epoch never refreshes");
        assert!(
            state.should_attempt(2, 100),
            "live re-apply requests a refresh"
        );
        assert!(!state.should_attempt(2, 200), "retry is throttled");
        assert!(
            !state.record(2, &RegionTemplateRefreshOutcome::NoLauncher),
            "a non-launcher view is not settled"
        );
        assert!(state.should_attempt(2, 700), "retry after the interval");
        assert!(state.record(
            2,
            &RegionTemplateRefreshOutcome::Applied {
                templates: 16,
                regions: Some(5)
            }
        ));
        assert!(!state.should_attempt(2, 5_000), "settled epoch stays quiet");
        assert!(
            state.should_attempt(3, 6_000),
            "a newer epoch refreshes again"
        );
    }

    #[test]
    fn failed_epochs_are_bounded_and_a_view_change_resets_the_attempt_budget() {
        let mut state = RegionTemplateRefreshState::new();
        assert!(!state.should_attempt(1, 0));
        let mut now = 1_000;
        for _ in 0..MAX_REFRESH_ATTEMPTS {
            assert!(state.should_attempt(2, now), "attempt at {now}");
            assert!(!state.record(2, &RegionTemplateRefreshOutcome::NoTemplates));
            now += REFRESH_RETRY_INTERVAL_MS;
        }
        assert!(!state.should_attempt(2, now + 10_000), "budget exhausted");
        state.reset_attempts();
        assert!(state.should_attempt(2, now + 10_000), "new view retries");
        assert_eq!(state.attempts(), 1);
    }

    #[test]
    fn script_uses_only_published_bindings_and_es5_syntax() {
        let script = REGION_TEMPLATE_REFRESH_SCRIPT;
        assert!(
            script.starts_with("(function (p) {"),
            "script is a renderer function"
        );
        assert!(
            script.ends_with("})"),
            "script returns a function expression"
        );
        assert!(
            !script.ends_with("})()"),
            "script must not invoke itself eagerly"
        );
        for needle in [
            "client.RequestGameData(\"RegionTemplates\")",
            "client.RequestGameData(\"PlayingRegions\")",
            "SetRegionTemplates(templates)",
            "SetUserRegions(regions)",
            "ShowRegionTemplates()",
            "simoder:region-templates:ok:",
        ] {
            assert!(script.contains(needle), "script missing {needle}");
        }
        for forbidden in ["=>", "const ", "let ", "`"] {
            assert!(
                !script.contains(forbidden),
                "script must stay strict ES5: {forbidden}"
            );
        }
    }
}
