#![forbid(unsafe_code)]

//! Hook registry: validation, ownership, limits, and native lifecycle delegation.

use std::collections::BTreeMap;
use std::sync::Arc;

use parking_lot::Mutex;

use crate::hooks::seams::RegionSeam;

use super::types::{
    HookDescriptor, HookError, HookId, HookKind, HookOwner, HookRecord, HookState,
    MAX_HOOKS_PER_OWNER,
};

/// Native side of the registry: installs and removes one seam detour.
///
/// Implementations must be idempotent-safe against a seam they already installed and must leave
/// the process unchanged when they return an error. The registry never records a hook whose
/// install failed, so a refusal cannot leave a half-patched seam.
pub trait HookInstaller: Send + Sync {
    /// Install the detour for `seam` as `kind`, or explain why it cannot be installed.
    fn install(&self, seam: RegionSeam, kind: HookKind) -> Result<(), String>;

    /// Remove the detour for `seam` that was installed as `kind`.
    fn uninstall(&self, seam: RegionSeam, kind: HookKind) -> Result<(), String>;
}

/// Receives lifecycle events so installs and refusals reach the diagnostic log.
///
/// The registry calls an observer after releasing its lock, so an observer may read the registry
/// without deadlocking.
pub trait HookObserver: Send + Sync {
    /// One registration became live (`Installed`) or was recorded (`Declared`).
    fn installed(&self, record: &HookRecord);

    /// One registration was removed.
    fn uninstalled(&self, record: &HookRecord);

    /// One registration was rejected.
    fn refused(&self, error: &HookError);

    /// One adopted registration was handed back to its previous generation.
    ///
    /// A failed initializer must not delete a hook the still-running generation owns, so the
    /// record is restored instead of removed; this is the one lifecycle transition a restore makes
    /// visible.
    fn restored(&self, _record: &HookRecord) {}
}

/// State shared by every registration; guarded by one lock so a registration is reserved, updated,
/// and released without another caller observing an intermediate owner.
#[derive(Default)]
struct RegistryState {
    by_id: BTreeMap<HookId, HookRecord>,
    by_seam: BTreeMap<RegionSeam, HookId>,
    generation_by_mod: BTreeMap<String, u64>,
    next_id: u64,
}

/// Validated, thread-safe registry of mod hooks.
///
/// A registry owns policy only: it decides whether a descriptor is acceptable, tracks who owns
/// what, and delegates the mechanical patching to an optional [`HookInstaller`]. Without an
/// installer, registrations stay in [`HookState::Declared`] — never reported as live.
pub struct HookRegistry {
    state: Mutex<RegistryState>,
    installer: Option<Arc<dyn HookInstaller>>,
    observer: Option<Arc<dyn HookObserver>>,
}

impl HookRegistry {
    /// Build a registry with an optional installer and observer.
    pub fn new(
        installer: Option<Arc<dyn HookInstaller>>,
        observer: Option<Arc<dyn HookObserver>>,
    ) -> Self {
        Self {
            state: Mutex::new(RegistryState::default()),
            installer,
            observer,
        }
    }

    /// Build a registry that only records declarations.
    pub fn without_installer() -> Self {
        Self::new(None, None)
    }

    /// Build a registry that installs accepted registrations through `installer`.
    pub fn with_installer(installer: Arc<dyn HookInstaller>) -> Self {
        Self::new(Some(installer), None)
    }

    /// Register a hook and, when an installer is attached, install it.
    ///
    /// Rejects unsupported kinds, non-entry seams, conflicts, stale generations, and exhausted
    /// limits before touching the native side.
    pub fn install(&self, descriptor: HookDescriptor) -> Result<HookRecord, HookError> {
        let result = self.install_checked(descriptor);
        if let Some(observer) = &self.observer {
            match &result {
                Ok(record) => observer.installed(record),
                Err(error) => observer.refused(error),
            }
        }
        result
    }

    /// Validate, reserve, and install one descriptor.
    fn install_checked(&self, descriptor: HookDescriptor) -> Result<HookRecord, HookError> {
        let HookDescriptor { seam, kind, owner } = descriptor;
        if owner.generation == 0 {
            return Err(HookError::InvalidOwner(
                "generation must be at least 1".into(),
            ));
        }
        // The Base owner is reserved for the loader's bootstrap batch: only `register_bootstrap`
        // may mint those records, so a descriptor can never rewrite one.
        if owner.mod_id == crate::hooks::BASE_OWNER_ID {
            return Err(HookError::ReservedOwner {
                mod_id: owner.mod_id,
            });
        }
        if !kind.is_supported() {
            return Err(HookError::UnsupportedKind { seam, kind });
        }
        if !seam.is_procedure_entry() {
            return Err(HookError::NotInstallable { seam });
        }

        // Validate and reserve the identity under the lock, then install. A failed install
        // restores the previous bookkeeping, so no caller observes a phantom owner.
        let (reserved, previous_generation, takeover) = {
            let mut state = self.state.lock();
            let existing = state
                .by_seam
                .get(&seam)
                .copied()
                .and_then(|id| state.by_id.get(&id).cloned());
            // Re-declaring a seam this mod already owns is a generation takeover, not a conflict:
            // a reloaded generation keeps the same live detour instead of failing or stacking.
            let takeover_id = match existing {
                Some(record) if record.owner.mod_id == owner.mod_id => Some(record.id),
                Some(record) => {
                    return Err(HookError::Conflict {
                        seam,
                        existing: record.owner,
                        existing_kind: record.kind,
                    });
                }
                None => None,
            };
            if let Some(registered) = state.generation_by_mod.get(&owner.mod_id)
                && *registered > owner.generation
            {
                return Err(HookError::StaleGeneration {
                    mod_id: owner.mod_id.clone(),
                    registered: *registered,
                    requested: owner.generation,
                });
            }
            let previous_generation = state
                .generation_by_mod
                .insert(owner.mod_id.clone(), owner.generation);
            let record = match takeover_id {
                Some(id) => {
                    let Some(record) = state.by_id.get_mut(&id) else {
                        restore_generation(&mut state, &owner.mod_id, previous_generation);
                        return Err(HookError::UnknownHook { id });
                    };
                    if record.owner.generation != owner.generation {
                        record.adopted_from = Some(super::types::HookAdoption {
                            generation: record.owner.generation,
                            kind: record.kind,
                        });
                    }
                    record.owner = owner.clone();
                    record.kind = kind;
                    record.clone()
                }
                None => {
            let owned = state
                .by_id
                .values()
                .filter(|record| record.owner.mod_id == owner.mod_id)
                .count();
            // The loader's bootstrap set is a fixed, build-qualified group; only mods are capped.
            if owner.mod_id != crate::hooks::BASE_OWNER_ID && owned >= MAX_HOOKS_PER_OWNER {
                restore_generation(&mut state, &owner.mod_id, previous_generation);
                return Err(HookError::OwnerLimit {
                    owner,
                    limit: MAX_HOOKS_PER_OWNER,
                });
            }
                    state.next_id = state.next_id.saturating_add(1);
                    let id = HookId::from_raw(state.next_id);
                    state.by_seam.insert(seam, id);
                    let record = HookRecord {
                        id,
                        seam,
                        kind,
                        owner: owner.clone(),
                        state: HookState::Declared,
                        adopted_from: None,
                    };
                    state.by_id.insert(id, record.clone());
                    record
                }
            };
            (record, previous_generation, takeover_id.is_some())
        };

        if takeover {
            return Ok(reserved);
        }
        let Some(installer) = self.installer.clone() else {
            return Ok(reserved);
        };
        if let Err(reason) = installer.install(seam, kind) {
            let mut state = self.state.lock();
            state.by_id.remove(&reserved.id);
            if state.by_seam.get(&seam) == Some(&reserved.id) {
                state.by_seam.remove(&seam);
            }
            restore_generation(&mut state, &reserved.owner.mod_id, previous_generation);
            return Err(HookError::InstallerFailed { seam, reason });
        }
        let mut state = self.state.lock();
        if let Some(record) = state.by_id.get_mut(&reserved.id) {
            record.state = HookState::Installed;
            return Ok(record.clone());
        }
        drop(state);
        // The record vanished under us; never leave an unowned detour behind.
        if let Some(installer) = self.installer.clone() {
            let _ = installer.uninstall(seam, kind);
        }
        Err(HookError::UnknownHook { id: reserved.id })
    }

    /// Record the loader's own bootstrap patches so the registry is the single source of truth.
    ///
    /// Bootstrap records belong to the reserved Base owner, carry [`HookKind::Patch`], and are
    /// reported as [`HookState::Bootstrap`]. They are never installed, detached, or counted against
    /// a mod's budget: the loader installed them before any capability existed, and their physical
    /// lifetime is the process.
    ///
    /// Returns how many new seams were recorded; a seam already recorded is left untouched.
    ///
    /// The only production caller is the x86 loader path, so the method is dead code on hosts
    /// where that path is compiled out; the registry tests exercise it on every target.
    #[cfg_attr(
        not(all(windows, target_arch = "x86", not(test))),
        allow(dead_code)
    )]
    pub(crate) fn register_bootstrap(&self, seams: &[RegionSeam]) -> usize {
        let owner = match HookOwner::new(crate::hooks::BASE_OWNER_ID, 1) {
            Ok(owner) => owner,
            Err(_) => return 0,
        };
        let mut recorded = 0;
        for &seam in seams {
            let record = {
                let mut state = self.state.lock();
                if state.by_seam.contains_key(&seam) {
                    continue;
                }
                state.next_id = state.next_id.saturating_add(1);
                let id = HookId::from_raw(state.next_id);
                state.by_seam.insert(seam, id);
                let record = HookRecord {
                    id,
                    seam,
                    kind: HookKind::Patch,
                    owner: owner.clone(),
                    state: HookState::Bootstrap,
                    adopted_from: None,
                };
                state.by_id.insert(id, record.clone());
                record
            };
            recorded += 1;
            if let Some(observer) = &self.observer {
                observer.installed(&record);
            }
        }
        if recorded > 0 {
            let mut state = self.state.lock();
            state.generation_by_mod.insert(owner.mod_id, owner.generation);
        }
        recorded
    }

    /// Remove one registration owned by `owner`.
    ///
    /// A native uninstall failure keeps the registration, so ownership and the seam stay
    /// consistent with the process state.
    pub fn uninstall(&self, id: HookId, owner: &HookOwner) -> Result<(), HookError> {
        let removed = self.uninstall_checked(id, owner).map(|(_, record)| record);
        match &removed {
            Ok(record) => {
                if let Some(observer) = &self.observer {
                    observer.uninstalled(record);
                }
                Ok(())
            }
            Err(error) => {
                if let Some(observer) = &self.observer {
                    observer.refused(error);
                }
                Err(error.clone())
            }
        }
    }

    /// Validate ownership, detach the native detour, and drop the record.
    fn uninstall_checked(
        &self,
        id: HookId,
        owner: &HookOwner,
    ) -> Result<(HookId, HookRecord), HookError> {
        let record = {
            let state = self.state.lock();
            let record = state.by_id.get(&id).ok_or(HookError::UnknownHook { id })?;
            if record.owner.mod_id == crate::hooks::BASE_OWNER_ID {
                return Err(HookError::BootstrapHook { seam: record.seam });
            }
            if &record.owner != owner {
                return Err(HookError::ForeignHook {
                    id,
                    actual: record.owner.clone(),
                    requested: owner.clone(),
                });
            }
            record.clone()
        };
        if record.state == HookState::Installed
            && let Some(installer) = self.installer.clone()
            && let Err(reason) = installer.uninstall(record.seam, record.kind)
        {
            return Err(HookError::InstallerFailed {
                seam: record.seam,
                reason,
            });
        }
        let mut state = self.state.lock();
        state.by_id.remove(&id);
        if state.by_seam.get(&record.seam) == Some(&id) {
            state.by_seam.remove(&record.seam);
        }
        recompute_generation(&mut state, &record.owner.mod_id);
        Ok((id, record))
    }

    /// Remove or hand back every registration of one `(mod_id, generation)` pair.
    ///
    /// This is the failed-initializer path: a generation that never became active must not leave
    /// live detours behind, and its records must not consume the mod's hook budget. A record the
    /// generation *adopted* from an older one is handed back instead of deleted, so a failed
    /// reload never takes away a hook the still-running previous generation owns.
    ///
    /// Returns how many records were resolved — detached plus handed back.
    pub fn uninstall_generation(&self, mod_id: &str, generation: u64) -> usize {
        let (adopted, doomed): (Vec<HookRecord>, Vec<HookRecord>) = {
            let state = self.state.lock();
            let (mut adopted, mut doomed) = (Vec::new(), Vec::new());
            for record in state.by_id.values().filter(|record| {
                record.owner.mod_id == mod_id && record.owner.generation == generation
            }) {
                if record.adopted_from.is_some() {
                    adopted.push(record.clone());
                } else {
                    doomed.push(record.clone());
                }
            }
            (adopted, doomed)
        };
        let mut restored = 0;
        for record in adopted {
            let mut state = self.state.lock();
            let mut handed_back = None;
            if let Some(existing) = state.by_id.get_mut(&record.id) {
                if let Some(adoption) = record.adopted_from {
                    existing.owner.generation = adoption.generation;
                    existing.kind = adoption.kind;
                }
                existing.adopted_from = None;
                handed_back = Some(existing.clone());
                restored += 1;
            }
            recompute_generation(&mut state, mod_id);
            drop(state);
            if let Some(restored_record) = handed_back
                && let Some(observer) = &self.observer
            {
                observer.restored(&restored_record);
            }
        }
        restored + self.remove_records(&doomed, mod_id)
    }

    /// Remove every registration of `mod_id`, regardless of generation.
    ///
    /// This is the unload path: disabling a mod removes every detour it installed.
    pub fn uninstall_owner(&self, mod_id: &str) -> usize {
        let candidates: Vec<HookRecord> = {
            let state = self.state.lock();
            state
                .by_id
                .values()
                .filter(|record| record.owner.mod_id == mod_id)
                .cloned()
                .collect()
        };
        self.remove_records(&candidates, mod_id)
    }

    /// Detach and forget `candidates`, reporting every outcome.
    ///
    /// A seam whose native uninstall fails keeps its record, so ownership never diverges from the
    /// process state, and the failure reaches the observer instead of disappearing.
    fn remove_records(&self, candidates: &[HookRecord], mod_id: &str) -> usize {
        let installer = self.installer.clone();
        let mut removed = 0;
        for record in candidates {
            if record.state == HookState::Bootstrap {
                continue;
            }
            if record.state == HookState::Installed
                && let Some(installer) = installer.as_ref()
                && let Err(reason) = installer.uninstall(record.seam, record.kind)
            {
                if let Some(observer) = &self.observer {
                    observer.refused(&HookError::InstallerFailed {
                        seam: record.seam,
                        reason,
                    });
                }
                continue;
            }
            {
                let mut state = self.state.lock();
                state.by_id.remove(&record.id);
                if state.by_seam.get(&record.seam) == Some(&record.id) {
                    state.by_seam.remove(&record.seam);
                }
            }
            removed += 1;
            if let Some(observer) = &self.observer {
                observer.uninstalled(record);
            }
        }
        let mut state = self.state.lock();
        recompute_generation(&mut state, mod_id);
        removed
    }

    /// Return every registration ordered by seam.
    pub fn list(&self) -> Vec<HookRecord> {
        let state = self.state.lock();
        let mut records: Vec<HookRecord> = state.by_id.values().cloned().collect();
        records.sort_by(|left, right| {
            left.seam
                .cmp(&right.seam)
                .then_with(|| left.owner.cmp(&right.owner))
        });
        records
    }

    /// Return the registration currently holding `seam`.
    pub fn hook_for(&self, seam: RegionSeam) -> Option<HookRecord> {
        let state = self.state.lock();
        state
            .by_seam
            .get(&seam)
            .and_then(|id| state.by_id.get(id))
            .cloned()
    }

    /// Number of registrations.
    pub fn len(&self) -> usize {
        self.state.lock().by_id.len()
    }

    /// Whether the registry holds no registrations.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Recompute the generation watermark of `mod_id` from its remaining records.
///
/// Every path that removes or restores records must re-derive the watermark, otherwise a failed or
/// reloaded generation keeps rejecting the still-running one as stale.
fn recompute_generation(state: &mut RegistryState, mod_id: &str) {
    let highest = state
        .by_id
        .values()
        .filter(|record| record.owner.mod_id == mod_id)
        .map(|record| record.owner.generation)
        .max();
    match highest {
        Some(generation) => {
            state.generation_by_mod.insert(mod_id.to_owned(), generation);
        }
        None => {
            state.generation_by_mod.remove(mod_id);
        }
    }
}

/// Restore the generation bookkeeping recorded before one registration attempt.
fn restore_generation(state: &mut RegistryState, mod_id: &str, previous: Option<u64>) {
    match previous {
        Some(generation) => {
            state.generation_by_mod.insert(mod_id.to_owned(), generation);
        }
        None => {
            state.generation_by_mod.remove(mod_id);
        }
    }
}

impl std::fmt::Debug for HookRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HookRegistry")
            .field("hooks", &self.len())
            .field("installer", &self.installer.is_some())
            .field("observer", &self.observer.is_some())
            .finish()
    }
}
