//! Focused regression tests for the bounded `handle-ledger-full` warning.
//!
//! Launcher/startup shader churn can create more handles than `MAX_HANDLES` on one device. The
//! ledger must stay bounded and reject every excess handle (preserving Clear headroom and alias
//! semantics), while the warning must fire once per saturation episode instead of once per
//! rejected creation.

use simoder_core::LogLevel;

use super::*;
use crate::renderer_bridge::MAX_HANDLES;
use crate::renderer_bridge::test_log;

const LEDGER_FULL_MESSAGE: &str = "BRIDGE warning handle-ledger-full";

/// Count captured `handle-ledger-full` warnings for one test episode.
fn count_ledger_full_warnings(lines: &[(LogLevel, String)]) -> usize {
    lines
        .iter()
        .filter(|(level, message)| *level == LogLevel::Warning && message == LEDGER_FULL_MESSAGE)
        .count()
}

/// Fill the ledger to `MAX_HANDLES` handles for one observed program using distinct addresses.
fn fill_ledger(core: &mut BridgeCore, baseline: &[u8], base_handle: usize) -> ProgramRef {
    let (_, program) = observe(core, baseline);
    for index in 0..MAX_HANDLES {
        core.on_shader_created(
            base_handle + index,
            Stage::Ps,
            HandleOrigin::Function,
            0,
            false,
            Some(program.clone()),
        );
    }
    program
}

#[test]
fn repeated_ledger_full_events_emit_one_warning() {
    let fx = Fixture::new();
    let mut core = fx.core();
    test_log::clear();

    let program = fill_ledger(&mut core, &ps_comment(0), 0x1_0000);
    assert_eq!(core.status_json()["handles"], MAX_HANDLES);
    // Launcher-like excess churn: every additional creation is rejected by the bounded ledger.
    for index in 0..128 {
        core.on_shader_created(
            0x9_0000 + index,
            Stage::Ps,
            HandleOrigin::Function,
            0,
            false,
            Some(program.clone()),
        );
    }
    // An unrelated warning must still be emitted during the suppressed saturation episode.
    core.record_error("unrelated-condition");

    let lines = test_log::take();
    assert_eq!(
        count_ledger_full_warnings(&lines),
        1,
        "repeated ledger-full rejections must warn once: {lines:?}"
    );
    assert!(
        lines.iter().any(|(level, message)| {
            *level == LogLevel::Warning && message == "BRIDGE error unrelated-condition"
        }),
        "unrelated warnings must not be suppressed: {lines:?}"
    );
    let status = core.status_json();
    assert_eq!(status["handles"], MAX_HANDLES);
    assert_eq!(status["handleDetails"]["trackedPrograms"], 1);
}

#[test]
fn ledger_full_warning_rearms_at_reset_and_new_device() {
    let fx = Fixture::new();
    let mut core = fx.core();
    test_log::clear();

    let program = fill_ledger(&mut core, &ps_comment(0), 0x1_0000);
    let mut ops = FakeHandleOps::new();
    // A successful Reset retains the saturated ledger but starts a new warning episode.
    core.on_reset_before_with(&mut ops);
    core.on_shader_created(
        0x8_0000,
        Stage::Ps,
        HandleOrigin::Function,
        0,
        false,
        Some(program.clone()),
    );
    core.on_shader_created(
        0x8_0001,
        Stage::Ps,
        HandleOrigin::Function,
        0,
        false,
        Some(program.clone()),
    );
    let lines = test_log::take();
    assert_eq!(
        count_ledger_full_warnings(&lines),
        1,
        "post-Reset rejections must warn once: {lines:?}"
    );
    assert_eq!(core.status_json()["handles"], MAX_HANDLES);

    // A new device clears the ledger and re-arms the warning for a later saturation episode.
    core.on_device_created();
    assert_eq!(core.status_json()["handles"], 0);
    let program = fill_ledger(&mut core, &ps_comment(0), 0x2_0000);
    core.on_shader_created(
        0x8_0002,
        Stage::Ps,
        HandleOrigin::Function,
        0,
        false,
        Some(program.clone()),
    );
    core.on_shader_created(
        0x8_0003,
        Stage::Ps,
        HandleOrigin::Function,
        0,
        false,
        Some(program),
    );
    let lines = test_log::take();
    assert_eq!(
        count_ledger_full_warnings(&lines),
        1,
        "a new device must arm one fresh warning: {lines:?}"
    );
    assert_eq!(core.status_json()["handles"], MAX_HANDLES);
}

#[test]
fn address_reuse_during_saturation_does_not_rearm_warning() {
    let fx = Fixture::new();
    let mut core = fx.core();
    test_log::clear();

    let program = fill_ledger(&mut core, &ps_comment(0), 0x1_0000);
    // First rejected creation opens the episode with its single warning.
    core.on_shader_created(
        0x9_0000,
        Stage::Ps,
        HandleOrigin::Function,
        0,
        false,
        Some(program.clone()),
    );
    // Reusing a tracked handle address is admitted via detach+reinsert while the ledger stays full.
    core.on_shader_created(
        0x1_0005,
        Stage::Ps,
        HandleOrigin::Function,
        0,
        false,
        Some(program.clone()),
    );
    assert_eq!(core.status_json()["handles"], MAX_HANDLES);
    // A later rejection is still the same episode and must not warn again.
    core.on_shader_created(
        0x9_0001,
        Stage::Ps,
        HandleOrigin::Function,
        0,
        false,
        Some(program),
    );

    let lines = test_log::take();
    assert_eq!(
        count_ledger_full_warnings(&lines),
        1,
        "address reuse must not re-arm the episode warning: {lines:?}"
    );
    assert_eq!(core.status_json()["handles"], MAX_HANDLES);
}
