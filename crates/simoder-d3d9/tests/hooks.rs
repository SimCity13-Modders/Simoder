#![forbid(unsafe_code)]

//! Reload, generation and seam-classification contracts of the mod-facing hook registry.
//!
//! These tests use only the crate's public surface, so they also prove that a mod-visible API can
//! express every lifecycle transition the registry documents.

use std::sync::Arc;

use parking_lot::Mutex;
use simoder_d3d9::{
    HookDescriptor, HookError, HookId, HookInstaller, HookKind, HookObserver, HookOwner,
    HookRecord, HookRegistry, HookState, RegionSeam,
};
use strum::VariantArray;

/// Installer double that records calls and can refuse the next N installs.
#[derive(Default)]
struct Recorder {
    installs: Mutex<Vec<RegionSeam>>,
    uninstalls: Mutex<Vec<RegionSeam>>,
    fail_remaining: Mutex<usize>,
}

impl Recorder {
    fn failing_once() -> Self {
        Self {
            fail_remaining: Mutex::new(1),
            ..Self::default()
        }
    }
}

impl HookInstaller for Recorder {
    fn install(&self, seam: RegionSeam, _kind: HookKind) -> Result<(), String> {
        let mut remaining = self.fail_remaining.lock();
        if *remaining > 0 {
            *remaining -= 1;
            return Err("layout mismatch".into());
        }
        drop(remaining);
        self.installs.lock().push(seam);
        Ok(())
    }

    fn uninstall(&self, seam: RegionSeam, _kind: HookKind) -> Result<(), String> {
        self.uninstalls.lock().push(seam);
        Ok(())
    }
}

/// Observer double that records restores and removals.
#[derive(Default)]
struct EventLog {
    uninstalled: Mutex<Vec<HookId>>,
    restored: Mutex<Vec<HookId>>,
}

impl HookObserver for EventLog {
    fn installed(&self, _record: &HookRecord) {}

    fn uninstalled(&self, record: &HookRecord) {
        self.uninstalled.lock().push(record.id);
    }

    fn refused(&self, _error: &HookError) {}

    fn restored(&self, record: &HookRecord) {
        self.restored.lock().push(record.id);
    }
}

fn owner(mod_id: &str, generation: u64) -> HookOwner {
    HookOwner::new(mod_id, generation).expect("owner")
}

fn describe(seam: RegionSeam, kind: HookKind, mod_id: &str, generation: u64) -> HookDescriptor {
    HookDescriptor::new(seam, kind, owner(mod_id, generation))
}

#[test]
fn reloaded_generation_takes_over_its_own_seam() {
    let registry = HookRegistry::without_installer();
    let first = registry
        .install(describe(
            RegionSeam::ZoningGridInit,
            HookKind::Post,
            "reload.mod",
            1,
        ))
        .expect("generation 1");
    let second = registry
        .install(describe(
            RegionSeam::ZoningGridInit,
            HookKind::Pre,
            "reload.mod",
            2,
        ))
        .expect("generation 2 takeover");

    assert_eq!(first.id, second.id, "takeover keeps the live detour");
    assert_eq!(second.owner.generation, 2);
    assert_eq!(second.kind, HookKind::Pre);
    assert_eq!(registry.len(), 1);
}

#[test]
fn takeover_never_reinstalls_or_releases_the_detour() {
    let recorder = Arc::new(Recorder::default());
    let registry = HookRegistry::with_installer(recorder.clone());
    let first = registry
        .install(describe(
            RegionSeam::ZoningGridInit,
            HookKind::Post,
            "takeover.mod",
            1,
        ))
        .expect("generation 1");
    assert_eq!(first.state, HookState::Installed);
    let installs_before = recorder.installs.lock().len();

    let second = registry
        .install(describe(
            RegionSeam::ZoningGridInit,
            HookKind::Post,
            "takeover.mod",
            2,
        ))
        .expect("generation 2 takeover");

    assert_eq!(second.id, first.id);
    assert_eq!(
        second.state,
        HookState::Installed,
        "takeover keeps the detour"
    );
    assert_eq!(
        recorder.installs.lock().len(),
        installs_before,
        "takeover must not reinstall an already live seam"
    );
    assert!(recorder.uninstalls.lock().is_empty());
}

#[test]
fn failed_install_restores_generation_bookkeeping() {
    let registry = HookRegistry::with_installer(Arc::new(Recorder::failing_once()));
    registry
        .install(describe(
            RegionSeam::ZoningGridInit,
            HookKind::Post,
            "gen.mod",
            2,
        ))
        .expect_err("installer refuses once");
    assert!(registry.is_empty());

    // The failed generation-2 attempt must not reserve the mod at generation 2.
    registry
        .install(describe(
            RegionSeam::ZoningGridInit,
            HookKind::Post,
            "gen.mod",
            1,
        ))
        .expect("generation 1 is not stale");
}

#[test]
fn uninstall_generation_removes_only_that_generation() {
    let registry = HookRegistry::without_installer();
    registry
        .install(describe(
            RegionSeam::ZoningGridInit,
            HookKind::Post,
            "gen.mod",
            1,
        ))
        .expect("generation 1");
    registry
        .install(describe(
            RegionSeam::ZoningGridPointQuery,
            HookKind::Post,
            "gen.mod",
            2,
        ))
        .expect("generation 2");

    assert_eq!(registry.uninstall_generation("gen.mod", 2), 1);
    assert_eq!(registry.len(), 1);
    assert_eq!(
        registry
            .hook_for(RegionSeam::ZoningGridInit)
            .map(|record| record.owner.generation),
        Some(1)
    );
}

#[test]
fn failed_generation_rollback_lowers_the_watermark() {
    let registry = HookRegistry::without_installer();
    registry
        .install(describe(
            RegionSeam::ZoningGridInit,
            HookKind::Post,
            "wm.mod",
            5,
        ))
        .expect("generation 5");
    registry
        .install(describe(
            RegionSeam::ZoningGridPolyQuery,
            HookKind::Post,
            "wm.mod",
            9,
        ))
        .expect("generation 9");

    // Generation 9 fails: only its own record is removed and the watermark follows the survivors.
    assert_eq!(registry.uninstall_generation("wm.mod", 9), 1);
    registry
        .install(describe(
            RegionSeam::ZoningGridShutdown,
            HookKind::Post,
            "wm.mod",
            5,
        ))
        .expect("the still-running generation 5 can install again");
}

#[test]
fn failed_generation_returns_adopted_hooks_to_the_previous_generation() {
    let registry = HookRegistry::without_installer();
    let original = registry
        .install(describe(
            RegionSeam::ZoningGridInit,
            HookKind::Post,
            "adopt.mod",
            5,
        ))
        .expect("generation 5");
    let adopted = registry
        .install(describe(
            RegionSeam::ZoningGridInit,
            HookKind::Pre,
            "adopt.mod",
            9,
        ))
        .expect("takeover");
    assert_eq!(adopted.id, original.id);

    // Generation 9 fails: the record is handed back to generation 5, unchanged.
    assert_eq!(registry.uninstall_generation("adopt.mod", 9), 1);
    let record = registry
        .hook_for(RegionSeam::ZoningGridInit)
        .expect("record survives");
    assert_eq!(record.id, original.id);
    assert_eq!(record.owner.generation, 5);
    assert_eq!(record.kind, HookKind::Post);
}

#[test]
fn restore_keeps_the_live_detour_and_reports_it() {
    let recorder = Arc::new(Recorder::default());
    let events = Arc::new(EventLog::default());
    let registry = HookRegistry::new(Some(recorder.clone()), Some(events.clone()));
    let original = registry
        .install(describe(
            RegionSeam::ZoningGridInit,
            HookKind::Post,
            "restore.mod",
            5,
        ))
        .expect("generation 5");
    registry
        .install(describe(
            RegionSeam::ZoningGridInit,
            HookKind::Pre,
            "restore.mod",
            9,
        ))
        .expect("takeover");
    let installs_before = recorder.installs.lock().len();

    assert_eq!(registry.uninstall_generation("restore.mod", 9), 1);

    let record = registry
        .hook_for(RegionSeam::ZoningGridInit)
        .expect("record handed back");
    assert_eq!(record.id, original.id);
    assert_eq!(record.owner.generation, 5);
    assert_eq!(record.state, HookState::Installed);
    assert!(
        recorder.uninstalls.lock().is_empty(),
        "handing a hook back must not tear down its detour"
    );
    assert_eq!(
        recorder.installs.lock().len(),
        installs_before,
        "neither takeover nor restore reinstalls the detour"
    );
    assert_eq!(*events.restored.lock(), vec![original.id]);
    assert!(events.uninstalled.lock().is_empty());
}

/// Every hookable seam must start a procedure body, not a call or jump, so an entry detour never
/// splices into the middle of an unrelated function.
#[test]
fn every_hookable_seam_starts_a_procedure_body() {
    let mut hookable = 0;
    for seam in RegionSeam::VARIANTS.iter().copied() {
        let (rva, prefix) = seam.retail_spec();
        assert!(rva != 0, "{seam} has no RVA");
        if !seam.is_procedure_entry() {
            continue;
        }
        hookable += 1;
        assert!(prefix.len() >= 5, "{seam} prefix is too short");
        assert!(
            !matches!(prefix[0], 0xE8 | 0xE9),
            "{seam} starts a call/jump, not a body"
        );
    }
    assert!(hookable > 0);
    // Call-site seams stay excluded: they have no return boundary of their own.
    assert!(!RegionSeam::CreatePixelShaderCache.is_procedure_entry());
    assert!(!RegionSeam::CreateVertexShaderCache.is_procedure_entry());
    assert!(!RegionSeam::ZoningGameInitCall.is_procedure_entry());
}

#[test]
fn owner_identity_is_validated() {
    assert!(matches!(
        HookOwner::new("", 1),
        Err(HookError::InvalidOwner(_))
    ));
    assert!(matches!(
        HookOwner::new("   ", 1),
        Err(HookError::InvalidOwner(_))
    ));
    assert!(matches!(
        HookOwner::new("probe.mod", 0),
        Err(HookError::InvalidOwner(_))
    ));
}
