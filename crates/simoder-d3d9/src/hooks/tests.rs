#![forbid(unsafe_code)]

//! Registry policy tests: validation, ownership, limits, and rollback on the host target, so no
//! game process and no patched code are required.
//!
//! Reload/generation scenarios live in `tests/hooks.rs`; this module keeps the single-call
//! registry contract.

use std::sync::Arc;

use parking_lot::Mutex;

use crate::hooks::{
    BASE_OWNER_ID, HookDescriptor, HookError, HookId, HookInstaller, HookKind, HookObserver,
    HookOwner, HookRecord, HookRegistry, HookState, MAX_HOOKS_PER_OWNER, PATCHED_SEAMS,
};
use crate::hooks::seams::RegionSeam;

/// Installer double that records calls and can refuse them on demand.
#[derive(Default)]
struct Recorder {
    installs: Mutex<Vec<RegionSeam>>,
    uninstalls: Mutex<Vec<RegionSeam>>,
    fail_install: bool,
    fail_uninstall: bool,
}

impl Recorder {
    fn failing_install() -> Self {
        Self {
            fail_install: true,
            ..Self::default()
        }
    }

    fn failing_uninstall() -> Self {
        Self {
            fail_uninstall: true,
            ..Self::default()
        }
    }
}

impl HookInstaller for Recorder {
    fn install(&self, seam: RegionSeam, _kind: HookKind) -> Result<(), String> {
        if self.fail_install {
            return Err("layout mismatch".into());
        }
        self.installs.lock().push(seam);
        Ok(())
    }

    fn uninstall(&self, seam: RegionSeam, _kind: HookKind) -> Result<(), String> {
        if self.fail_uninstall {
            return Err("seam busy".into());
        }
        self.uninstalls.lock().push(seam);
        Ok(())
    }
}

/// Observer double that records lifecycle events.
#[derive(Default)]
struct EventLog {
    installed: Mutex<Vec<HookId>>,
    uninstalled: Mutex<Vec<HookId>>,
    refused: Mutex<Vec<String>>,
}

impl HookObserver for EventLog {
    fn installed(&self, record: &HookRecord) {
        self.installed.lock().push(record.id);
    }

    fn uninstalled(&self, record: &HookRecord) {
        self.uninstalled.lock().push(record.id);
    }

    fn refused(&self, error: &HookError) {
        self.refused.lock().push(error.to_string());
    }
}

fn owner(mod_id: &str, generation: u64) -> HookOwner {
    HookOwner::new(mod_id, generation).expect("owner")
}

fn describe(seam: RegionSeam, kind: HookKind, mod_id: &str, generation: u64) -> HookDescriptor {
    HookDescriptor::new(seam, kind, owner(mod_id, generation))
}

#[test]
fn declared_without_installer_is_never_reported_live() {
    let registry = HookRegistry::without_installer();
    let record = registry
        .install(describe(
            RegionSeam::ZoningGridPointQuery,
            HookKind::Post,
            "probe.mod",
            1,
        ))
        .expect("declare");

    assert_eq!(record.state, HookState::Declared);
    assert_eq!(registry.len(), 1);
    assert_eq!(
        registry
            .hook_for(RegionSeam::ZoningGridPointQuery)
            .map(|record| record.id),
        Some(record.id)
    );
}

#[test]
fn installer_sees_install_and_uninstall() {
    let recorder = Arc::new(Recorder::default());
    let registry = HookRegistry::with_installer(recorder.clone());
    let registered = registry
        .install(describe(
            RegionSeam::ZoningGridInit,
            HookKind::Pre,
            "probe.mod",
            1,
        ))
        .expect("install");

    assert_eq!(registered.state, HookState::Installed);
    assert_eq!(*recorder.installs.lock(), vec![RegionSeam::ZoningGridInit]);

    registry
        .uninstall(registered.id, &owner("probe.mod", 1))
        .expect("uninstall");
    assert!(registry.is_empty());
    assert_eq!(
        *recorder.uninstalls.lock(),
        vec![RegionSeam::ZoningGridInit]
    );
}

#[test]
fn override_is_refused_until_relocation_lands() {
    let registry = HookRegistry::without_installer();
    let error = registry
        .install(describe(
            RegionSeam::ZoningGridInit,
            HookKind::Override,
            "probe.mod",
            1,
        ))
        .expect_err("override must be refused");

    assert!(matches!(
        error,
        HookError::UnsupportedKind {
            seam: RegionSeam::ZoningGridInit,
            kind: HookKind::Override,
        }
    ));
    assert!(registry.is_empty());
}

#[test]
fn call_site_seam_is_not_hookable() {
    let registry = HookRegistry::without_installer();
    let error = registry
        .install(describe(
            RegionSeam::StampHalf,
            HookKind::Post,
            "probe.mod",
            1,
        ))
        .expect_err("data seam must be refused");

    assert!(matches!(
        error,
        HookError::NotInstallable {
            seam: RegionSeam::StampHalf,
        }
    ));
}

#[test]
fn second_owner_on_same_seam_conflicts() {
    let registry = HookRegistry::without_installer();
    registry
        .install(describe(
            RegionSeam::ZoningGridParcelQuery,
            HookKind::Post,
            "first.mod",
            1,
        ))
        .expect("first");

    let error = registry
        .install(describe(
            RegionSeam::ZoningGridParcelQuery,
            HookKind::Pre,
            "second.mod",
            1,
        ))
        .expect_err("conflict");

    match error {
        HookError::Conflict {
            seam,
            existing,
            existing_kind,
        } => {
            assert_eq!(seam, RegionSeam::ZoningGridParcelQuery);
            assert_eq!(existing.mod_id, "first.mod");
            assert_eq!(existing_kind, HookKind::Post);
        }
        other => panic!("expected conflict, got {other:?}"),
    }
    assert_eq!(registry.len(), 1);
}

#[test]
fn stale_generation_is_refused() {
    let registry = HookRegistry::without_installer();
    registry
        .install(describe(
            RegionSeam::ZoningGridPointQuery,
            HookKind::Pre,
            "probe.mod",
            2,
        ))
        .expect("generation 2");

    let error = registry
        .install(describe(
            RegionSeam::ZoningGridShutdown,
            HookKind::Pre,
            "probe.mod",
            1,
        ))
        .expect_err("stale generation");

    assert!(matches!(
        error,
        HookError::StaleGeneration {
            registered: 2,
            requested: 1,
            ..
        }
    ));
}

#[test]
fn owner_limit_is_enforced() {
    let registry = HookRegistry::without_installer();
    let seams = [
        RegionSeam::UpdatePhysicsMap,
        RegionSeam::TerrainScaleSetter,
        RegionSeam::TerrainMaxScaleSetter,
        RegionSeam::ZoningGridRemoveParcel,
        RegionSeam::ZoningGridPointQuery,
        RegionSeam::ZoningGridInit,
        RegionSeam::ZoningGridShutdown,
        RegionSeam::ZoningGridPolyQuery,
    ];
    assert_eq!(seams.len(), MAX_HOOKS_PER_OWNER);
    for seam in seams {
        registry
            .install(describe(seam, HookKind::Post, "busy.mod", 1))
            .expect("within limit");
    }

    let error = registry
        .install(describe(
            RegionSeam::ZoningGridAddOrUpdateParcel,
            HookKind::Post,
            "busy.mod",
            1,
        ))
        .expect_err("owner limit");

    assert!(matches!(
        error,
        HookError::OwnerLimit {
            limit: MAX_HOOKS_PER_OWNER,
            ..
        }
    ));
}

#[test]
fn failed_native_install_leaves_no_record() {
    let recorder = Arc::new(Recorder::failing_install());
    let registry = HookRegistry::with_installer(recorder);
    let error = registry
        .install(describe(
            RegionSeam::ZoningGridInit,
            HookKind::Post,
            "probe.mod",
            1,
        ))
        .expect_err("installer refuses");

    assert!(matches!(
        error,
        HookError::InstallerFailed {
            seam: RegionSeam::ZoningGridInit,
            ..
        }
    ));
    assert!(registry.is_empty());
    assert!(registry.hook_for(RegionSeam::ZoningGridInit).is_none());
}

#[test]
fn failed_native_uninstall_keeps_ownership() {
    let recorder = Arc::new(Recorder::failing_uninstall());
    let registry = HookRegistry::with_installer(recorder);
    let registered = registry
        .install(describe(
            RegionSeam::ZoningGridInit,
            HookKind::Post,
            "probe.mod",
            1,
        ))
        .expect("install");

    let error = registry
        .uninstall(registered.id, &owner("probe.mod", 1))
        .expect_err("uninstall refused");

    assert!(matches!(error, HookError::InstallerFailed { .. }));
    assert_eq!(registry.len(), 1);
    assert_eq!(registry.uninstall_owner("probe.mod"), 0);
    assert_eq!(registry.len(), 1);
}

#[test]
fn uninstall_owner_clears_every_generation() {
    let registry = HookRegistry::without_installer();
    registry
        .install(describe(
            RegionSeam::ZoningGridInit,
            HookKind::Post,
            "reload.mod",
            1,
        ))
        .expect("generation 1");
    registry
        .install(describe(
            RegionSeam::ZoningGridPointQuery,
            HookKind::Post,
            "reload.mod",
            2,
        ))
        .expect("generation 2");

    assert_eq!(registry.uninstall_owner("reload.mod"), 2);
    assert!(registry.is_empty());

    // A fresh generation can register again after the cleanup.
    registry
        .install(describe(
            RegionSeam::ZoningGridInit,
            HookKind::Post,
            "reload.mod",
            3,
        ))
        .expect("generation 3");
}

#[test]
fn foreign_uninstall_is_refused() {
    let registry = HookRegistry::without_installer();
    let registered = registry
        .install(describe(
            RegionSeam::ZoningGridInit,
            HookKind::Post,
            "owner.mod",
            1,
        ))
        .expect("install");

    let error = registry
        .uninstall(registered.id, &owner("intruder.mod", 1))
        .expect_err("foreign");

    assert!(matches!(error, HookError::ForeignHook { .. }));
    assert_eq!(registry.len(), 1);
}

#[test]
fn list_is_ordered_by_seam() {
    let registry = HookRegistry::without_installer();
    for seam in [
        RegionSeam::ZoningGridShutdown,
        RegionSeam::ZoningGridInit,
        RegionSeam::ZoningGridPointQuery,
    ] {
        registry
            .install(describe(seam, HookKind::Post, "list.mod", 1))
            .expect("install");
    }

    let seams: Vec<RegionSeam> = registry
        .list()
        .into_iter()
        .map(|record| record.seam)
        .collect();
    let mut sorted = seams.clone();
    sorted.sort();
    assert_eq!(seams, sorted);
}

#[test]
fn observer_sees_install_uninstall_and_refusal() {
    let events = Arc::new(EventLog::default());
    let registry = HookRegistry::new(None, Some(events.clone()));
    let installed = registry
        .install(describe(
            RegionSeam::ZoningGridInit,
            HookKind::Post,
            "obs.mod",
            1,
        ))
        .expect("install");
    registry
        .install(describe(
            RegionSeam::ZoningGridInit,
            HookKind::Pre,
            "other.mod",
            1,
        ))
        .expect_err("conflict");
    registry
        .uninstall(installed.id, &owner("obs.mod", 1))
        .expect("uninstall");

    assert_eq!(*events.installed.lock(), vec![installed.id]);
    assert_eq!(*events.uninstalled.lock(), vec![installed.id]);
    let refused = events.refused.lock();
    assert_eq!(refused.len(), 1);
    assert!(
        refused[0].contains("already hooked"),
        "unexpected refusal: {refused:?}"
    );
}

#[test]
fn takeover_records_and_clears_the_adoption() {
    let registry = HookRegistry::without_installer();
    let original = registry
        .install(describe(
            RegionSeam::ZoningGridInit,
            HookKind::Post,
            "adopt.mod",
            5,
        ))
        .expect("generation 5");
    assert_eq!(
        registry
            .hook_for(RegionSeam::ZoningGridInit)
            .and_then(|record| record.adopted_from),
        None,
        "a first registration adopts nothing"
    );

    registry
        .install(describe(
            RegionSeam::ZoningGridInit,
            HookKind::Pre,
            "adopt.mod",
            9,
        ))
        .expect("takeover");
    assert_eq!(
        registry
            .hook_for(RegionSeam::ZoningGridInit)
            .and_then(|record| record.adopted_from),
        Some(crate::hooks::types::HookAdoption {
            generation: 5,
            kind: HookKind::Post,
        })
    );

    // A failed generation hands the record back and clears the adoption marker.
    assert_eq!(registry.uninstall_generation("adopt.mod", 9), 1);
    let record = registry
        .hook_for(RegionSeam::ZoningGridInit)
        .expect("handed back");
    assert_eq!(record.id, original.id);
    assert_eq!(record.adopted_from, None);
}

#[test]
fn uninstall_owner_reports_each_removed_hook() {
    let events = Arc::new(EventLog::default());
    let registry = HookRegistry::new(None, Some(events.clone()));
    let record = registry
        .install(describe(
            RegionSeam::ZoningGridInit,
            HookKind::Post,
            "unload.mod",
            1,
        ))
        .expect("install");
    assert_eq!(registry.uninstall_owner("unload.mod"), 1);
    assert_eq!(*events.uninstalled.lock(), vec![record.id]);
    assert!(registry.is_empty());
}

#[test]
fn the_bootstrap_catalogue_matches_the_installed_batch() {
    assert_eq!(PATCHED_SEAMS.len(), 26, "region engine installs 26 patches");
    let mut unique = PATCHED_SEAMS.to_vec();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), PATCHED_SEAMS.len(), "duplicate seam in the list");
    for seam in PATCHED_SEAMS {
        let (rva, prefix) = seam.retail_spec();
        assert!(rva != 0, "{seam} has no RVA");
        assert!(prefix.len() >= 5, "{seam} prefix is too short");
    }
    // The destination page rect is the fixed `2048 m` terrain-page lattice: its page-unit site must
    // stay an unpatched retail anchor, and the city dimension reaches only the source-side sites.
    assert!(
        !PATCHED_SEAMS.contains(&RegionSeam::StampPageUnit),
        "the stamp page-unit multiply must always execute retail"
    );
    assert!(
        PATCHED_SEAMS.contains(&RegionSeam::StampWidth),
        "the gated source-width bound must be installed"
    );
    // The retail environment cells are never patched: they stay at their verified `2048.0f` /
    // `1024.0f` / `-1024.0f` page-lattice values, so no installed seam may target one of them.
    for cell_rva in [0x0092_3738u32, 0x0090_37FC, 0x0092_29EC] {
        assert!(
            PATCHED_SEAMS
                .iter()
                .all(|seam| seam.retail_spec().0 != cell_rva),
            "an environment data cell (RVA 0x{cell_rva:08X}) is still in the installed set"
        );
    }

    // Once recorded, no mod can claim or detach a bootstrap seam.
    let registry = HookRegistry::without_installer();
    assert_eq!(registry.register_bootstrap(PATCHED_SEAMS), PATCHED_SEAMS.len());
    for seam in PATCHED_SEAMS {
        let record = registry.hook_for(*seam).expect("bootstrap record");
        assert_eq!(record.state, HookState::Bootstrap);
        let claim = registry
            .install(describe(*seam, HookKind::Post, "probe.mod", 1))
            .expect_err("bootstrap seam is taken");
        if seam.is_procedure_entry() {
            assert!(matches!(claim, HookError::Conflict { .. }), "{seam}: {claim:?}");
        } else {
            // Data and call-site seams are refused on shape before ownership is even considered.
            assert!(
                matches!(claim, HookError::NotInstallable { .. }),
                "{seam}: {claim:?}"
            );
        }
        let detach = registry
            .uninstall(record.id, &record.owner)
            .expect_err("bootstrap seam is permanent");
        assert!(
            matches!(detach, HookError::BootstrapHook { .. }),
            "{detach:?}"
        );
    }
}

#[test]
fn bootstrap_set_survives_owner_and_generation_teardown() {
    let registry = HookRegistry::with_installer(Arc::new(Recorder::default()));
    let recorded = registry.register_bootstrap(&[RegionSeam::ZoningGridInit]);
    assert_eq!(recorded, 1);
    assert!(
        registry.hook_for(RegionSeam::ZoningGridInit).is_some(),
        "register_bootstrap mints the record itself"
    );

    // Neither unload path may remove or detach a bootstrap record.
    assert_eq!(registry.uninstall_owner(BASE_OWNER_ID), 0);
    assert_eq!(registry.uninstall_generation(BASE_OWNER_ID, 1), 0);
    assert_eq!(registry.len(), 1);
    assert_eq!(
        registry.hook_for(RegionSeam::ZoningGridInit).map(|r| r.state),
        Some(HookState::Bootstrap)
    );
}

#[test]
fn patch_kind_is_refused_for_mods() {
    let registry = HookRegistry::without_installer();
    let error = registry
        .install(describe(
            RegionSeam::ZoningGridInit,
            HookKind::Patch,
            "probe.mod",
            1,
        ))
        .expect_err("patch is loader-only");
    assert!(
        matches!(error, HookError::UnsupportedKind { .. }),
        "{error:?}"
    );
}

#[test]
fn the_base_owner_is_reserved_for_the_loader() {
    let registry = HookRegistry::without_installer();
    let forged = HookDescriptor::new(
        RegionSeam::ZoningGridInit,
        HookKind::Post,
        owner(BASE_OWNER_ID, 1),
    );
    let error = registry
        .install(forged)
        .expect_err("a descriptor may not mint Base records");
    assert!(
        matches!(error, HookError::ReservedOwner { .. }),
        "{error:?}"
    );
    assert!(registry.is_empty());
}

#[test]
fn bootstrap_seams_are_recorded_but_never_detached_or_claimed() {
    let registry = HookRegistry::without_installer();
    assert_eq!(registry.register_bootstrap(&[RegionSeam::ZoningGridInit]), 1);
    assert_eq!(registry.register_bootstrap(&[RegionSeam::ZoningGridInit]), 0);

    let record = registry
        .hook_for(RegionSeam::ZoningGridInit)
        .expect("bootstrap record");
    assert_eq!(record.state, HookState::Bootstrap);
    assert_eq!(record.kind, HookKind::Patch);
    assert_eq!(record.owner.mod_id, BASE_OWNER_ID);

    let error = registry
        .uninstall(record.id, &record.owner)
        .expect_err("bootstrap hooks are process-lifetime");
    assert!(matches!(error, HookError::BootstrapHook { .. }));
    assert_eq!(registry.len(), 1);

    // A mod cannot claim a seam the loader already patched.
    let error = registry
        .install(describe(
            RegionSeam::ZoningGridInit,
            HookKind::Post,
            "probe.mod",
            1,
        ))
        .expect_err("seam is owned by the bootstrap set");
    assert!(matches!(error, HookError::Conflict { .. }));
}

#[test]
fn bootstrap_set_does_not_count_against_a_mod_budget() {
    let registry = HookRegistry::without_installer();
    assert_eq!(
        registry.register_bootstrap(&[RegionSeam::ZoningGridInit, RegionSeam::ZoningGridShutdown]),
        2
    );

    // Eight mod hooks, on the eight remaining entry seams, still fit: the limit is per owner and
    // the loader's two records do not consume it.
    let mod_seams = [
        RegionSeam::UpdatePhysicsMap,
        RegionSeam::TerrainScaleSetter,
        RegionSeam::TerrainMaxScaleSetter,
        RegionSeam::ZoningGridRemoveParcel,
        RegionSeam::ZoningGridPointQuery,
        RegionSeam::ZoningGridPolyQuery,
        RegionSeam::ZoningGridAddOrUpdateParcel,
        RegionSeam::ZoningGridParcelQuery,
    ];
    assert_eq!(mod_seams.len(), MAX_HOOKS_PER_OWNER);
    for seam in mod_seams {
        registry
            .install(describe(seam, HookKind::Post, "probe.mod", 1))
            .expect("the loader's set does not consume the mod budget");
    }
    assert_eq!(registry.len(), MAX_HOOKS_PER_OWNER + 2);
}
