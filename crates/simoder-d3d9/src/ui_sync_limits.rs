//! Configurable UI sync timer period for the Win32 window dispatch loop (`win32_window_dispatch`).
//!
//! The timer period is a timing policy, not a safety bound: it defaults to [`UI_SYNC_INTERVAL_MS`]
//! and is overridable through [`UI_SYNC_INTERVAL_MS_ENV`] within explicit safety clamps. The
//! dispatch health check derives its threshold from the effective period so a slow configured
//! timer is not re-armed erroneously while a dead timer still recovers promptly. This module has
//! no Win32 dependency so the resolution policy is unit-tested in host test builds.

use std::sync::OnceLock;

/// Default UI sync timer period in milliseconds.
pub(crate) const UI_SYNC_INTERVAL_MS: u32 = 250;
/// Environment override for the UI sync timer period (`16..=10000` ms).
pub(crate) const UI_SYNC_INTERVAL_MS_ENV: &str = "SIMODER_UI_SYNC_INTERVAL_MS";
/// Fastest accepted timer period (`16 ms`, roughly one 60 Hz frame).
pub(crate) const MIN_UI_SYNC_INTERVAL_MS: u32 = 16;
/// Slowest accepted timer period (`10 s`); the health check re-arms stalled timers.
pub(crate) const MAX_UI_SYNC_INTERVAL_MS: u32 = 10_000;

/// Resolve the UI sync timer period from an explicit override string; absent/invalid values use
/// [`UI_SYNC_INTERVAL_MS`] and accepted values clamp to
/// `MIN_UI_SYNC_INTERVAL_MS..=MAX_UI_SYNC_INTERVAL_MS`.
pub(crate) fn ui_sync_interval_ms_from(value: Option<&str>) -> u32 {
    value
        .and_then(|raw| raw.trim().parse::<u32>().ok())
        .map_or(UI_SYNC_INTERVAL_MS, |ms| {
            ms.clamp(MIN_UI_SYNC_INTERVAL_MS, MAX_UI_SYNC_INTERVAL_MS)
        })
}

/// Effective process-lifetime UI sync timer period (environment read once).
#[cfg_attr(test, allow(dead_code))]
pub(crate) fn ui_sync_interval_ms() -> u32 {
    static INTERVAL: OnceLock<u32> = OnceLock::new();
    *INTERVAL.get_or_init(|| {
        let configured = std::env::var(UI_SYNC_INTERVAL_MS_ENV).ok();
        ui_sync_interval_ms_from(configured.as_deref())
    })
}

/// Health-check threshold: four timer periods, at least 3 seconds, so a healthy slow timer is
/// never re-armed while a dead timer still recovers promptly.
pub(crate) fn ui_sync_health_timeout_ms_for(interval_ms: u32) -> u32 {
    interval_ms.saturating_mul(4).max(3_000)
}

/// Health-check threshold for the effective configured timer period.
#[cfg_attr(test, allow(dead_code))]
pub(crate) fn ui_sync_health_timeout_ms() -> u32 {
    ui_sync_health_timeout_ms_for(ui_sync_interval_ms())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_sync_interval_override_is_validated_and_clamped() {
        assert_eq!(ui_sync_interval_ms_from(None), UI_SYNC_INTERVAL_MS);
        assert_eq!(
            ui_sync_interval_ms_from(Some("invalid")),
            UI_SYNC_INTERVAL_MS
        );
        assert_eq!(ui_sync_interval_ms_from(Some("500")), 500);
        assert_eq!(ui_sync_interval_ms_from(Some("0")), MIN_UI_SYNC_INTERVAL_MS);
        assert_eq!(
            ui_sync_interval_ms_from(Some("999999")),
            MAX_UI_SYNC_INTERVAL_MS
        );
    }

    #[test]
    fn health_timeout_scales_with_interval_and_keeps_three_second_floor() {
        assert_eq!(ui_sync_health_timeout_ms_for(UI_SYNC_INTERVAL_MS), 3_000);
        assert_eq!(ui_sync_health_timeout_ms_for(2_000), 8_000);
        assert_eq!(ui_sync_health_timeout_ms_for(16), 3_000);
    }
}
