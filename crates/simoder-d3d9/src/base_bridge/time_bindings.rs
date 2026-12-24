#![forbid(unsafe_code)]

//! `api.time` capability: generic, read-only wall-clock and monotonic host time for Luau mods.

use std::sync::OnceLock;
use std::time::Instant;

use mlua::{Lua, Table};

static PROCESS_START: OnceLock<Instant> = OnceLock::new();

/// Convert a Win32 `FILETIME` split into `(low, high)` 100-ns ticks since `1601-01-01` into
/// Unix epoch seconds using exact `u64` integer subtraction and `u32`-widened SSE2 arithmetic.
///
/// Avoiding 64-bit x87 `fild` / `fmul` keeps the result immune to Direct3D9's 24-bit x87 FPU
/// precision-control mode.
pub(crate) fn filetime_to_unix_seconds(ft_low: u32, ft_high: u32) -> f64 {
    const WINDOWS_TO_UNIX_EPOCH_TICKS: u64 = 116_444_736_000_000_000;
    const TICKS_PER_SECOND: u64 = 10_000_000;
    let ticks = (u64::from(ft_high) << 32) | u64::from(ft_low);
    let unix_ticks = ticks.saturating_sub(WINDOWS_TO_UNIX_EPOCH_TICKS);
    let whole_secs = unix_ticks / TICKS_PER_SECOND;
    let subsec_ticks = (unix_ticks % TICKS_PER_SECOND) as u32;
    let secs_hi = (whole_secs >> 32) as u32;
    let secs_lo = whole_secs as u32;
    f64::from(secs_hi) * 4_294_967_296.0 + f64::from(secs_lo) + f64::from(subsec_ticks) * 1e-7
}

/// Read current UTC Unix epoch seconds at full IEEE-754 double precision.
pub(crate) fn current_unix_seconds() -> f64 {
    #[cfg(windows)]
    {
        let (low, high) = crate::hooks::slot_hooks::system_time_as_filetime();
        filetime_to_unix_seconds(low, high)
    }
    #[cfg(not(windows))]
    {
        use std::time::{SystemTime, UNIX_EPOCH};
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0.0, |d| d.as_secs_f64())
    }
}

/// Read monotonic elapsed seconds since the first host time query.
pub(crate) fn current_monotonic_seconds() -> f64 {
    PROCESS_START
        .get_or_init(Instant::now)
        .elapsed()
        .as_secs_f64()
}

/// Build the frozen `api.time` capability exposed to `Simoder-Base` Luau mods.
pub(crate) fn build_time_api(lua: &Lua) -> mlua::Result<Table> {
    let _ = PROCESS_START.get_or_init(Instant::now);
    let time = lua.create_table()?;
    time.set("version", 1)?;
    time.set(
        "unixSeconds",
        lua.create_function(|_, ()| Ok(current_unix_seconds()))?,
    )?;
    time.set(
        "monotonicSeconds",
        lua.create_function(|_, ()| Ok(current_monotonic_seconds()))?,
    )?;
    time.set_readonly(true);
    Ok(time)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filetime_to_unix_seconds_matches_exact_subsecond_epoch() {
        const UNIX_SECS: u64 = 1_797_120_000;
        const SUBSEC_TICKS: u64 = 1_234_567;
        const WINDOWS_TO_UNIX_EPOCH_TICKS: u64 = 116_444_736_000_000_000;
        let filetime_ticks = WINDOWS_TO_UNIX_EPOCH_TICKS + UNIX_SECS * 10_000_000 + SUBSEC_TICKS;
        let got = filetime_to_unix_seconds(filetime_ticks as u32, (filetime_ticks >> 32) as u32);
        let expected = 1_797_120_000.123_456_7_f64;
        assert!(
            (got - expected).abs() < 1e-6,
            "got {got}, expected {expected}"
        );
    }

    #[test]
    fn luau_time_api_exposes_unix_and_monotonic_seconds() {
        let lua = Lua::new();
        let tbl = build_time_api(&lua).expect("build_time_api");
        lua.globals().set("time", tbl).expect("set time");
        lua.load(
            r#"
            assert(time.version == 1)
            local u = time.unixSeconds()
            local m1 = time.monotonicSeconds()
            local m2 = time.monotonicSeconds()
            assert(type(u) == "number" and u > 1700000000)
            assert(type(m1) == "number" and m1 >= 0)
            assert(m2 >= m1)
            "#,
        )
        .exec()
        .expect("time api");
    }
}
