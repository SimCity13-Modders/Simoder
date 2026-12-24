#![forbid(unsafe_code)]

//! Hook registry: owner model, multi-owner target chains, deterministic ordering, generation
//! takeover/staging, bootstrap base nodes, and native target lifecycle delegation.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use parking_lot::Mutex;

use crate::hooks::chain::{
    self, BaseBody, BaseInvoker, ChainSnapshot, DispatchOutcome, FaultRecord, HookCallback,
    HookNode, TargetCell,
};
use crate::hooks::frame::HookFrame;
use crate::hooks::targets::{
    TARGETS, TargetAvailability, TargetDescriptor, TargetId, target_descriptor, target_for_seam,
};
use crate::hooks::types::{
    BASE_OWNER_ID, EngineSeam, HookDescriptor, HookError, HookId, HookKind, HookOwner, HookRecord,
    HookState, MAX_HOOK_KEY_LEN, OwnerOrigin,
};
use crate::hooks::value::HookFault;

/// Legacy per-seam installer contract retained for the unwired region Pre/Post prototype.
///
/// New hook targets and the shipped runtime use [`TargetInstaller`]. This trait is kept so the
/// prototype in `hooks::handlers` continues to compile until its consumers are migrated.
pub trait HookInstaller: Send + Sync {
    /// Install one seam detour as the given kind.
    fn install(&self, seam: EngineSeam, kind: HookKind) -> Result<(), String>;

    /// Remove one seam detour installed as the given kind.
    fn uninstall(&self, seam: EngineSeam, kind: HookKind) -> Result<(), String>;
}

/// Native side of the target registry: arms one target dispatcher when its first mod node is
/// installed, disarms it when the last active mod node is removed, and re-validates live slots.
///
/// Implementations must leave process memory unchanged when returning an error; the registry
/// rolls back its bookkeeping and never reports an uninstalled node as live.
pub trait TargetInstaller: Send + Sync {
    /// Ensure the native dispatcher/slot for the target is installed and live.
    fn install_target(&self, target: &'static TargetDescriptor) -> Result<(), String>;

    /// Restore or disarm the target when no mod nodes remain.
    fn uninstall_target(&self, target: &'static TargetDescriptor) -> Result<(), String>;

    /// Re-verify/re-apply a live slot target; returns whether a change was made.
    fn ensure_target(&self, target: &'static TargetDescriptor) -> Result<bool, String>;
}

/// Receives lifecycle events so installs and refusals reach the diagnostic log.
///
/// The registry calls an observer after releasing its lock, so an observer may read the registry
/// without deadlocking.
pub trait HookObserver: Send + Sync {
    /// One registration became live (Installed) or was recorded (Declared/Bootstrap).
    fn installed(&self, record: &HookRecord);

    /// One registration was removed.
    fn uninstalled(&self, record: &HookRecord);

    /// One registration was rejected.
    fn refused(&self, error: &HookError);

    /// One adopted registration was handed back to its previous generation.
    fn restored(&self, _record: &HookRecord) {}

    /// A non-fatal callback fault was isolated during dispatch.
    fn fault(&self, _message: &str) {}
}

#[derive(Clone)]
struct AdoptionSaved {
    generation: u64,
    kind: HookKind,
    priority: i32,
    callback: Option<Arc<dyn HookCallback>>,
}

#[derive(Clone)]
struct StoredHook {
    record: HookRecord,
    callback: Option<Arc<dyn HookCallback>>,
    active: Arc<std::sync::atomic::AtomicBool>,
    adoptions: Vec<AdoptionSaved>,
}

#[derive(Clone, Default)]
struct RegistryState {
    by_id: BTreeMap<HookId, StoredHook>,
    generation_by_mod: BTreeMap<(String, OwnerOrigin), u64>,
    load_order: Vec<String>,
    next_id: u64,
    next_order: u64,
}

struct RegistryChains {
    cells: BTreeMap<TargetId, Arc<TargetCell>>,
}

impl RegistryChains {
    /// Build one empty target cell per compiled target descriptor.
    fn new() -> Self {
        let cells = TARGETS
            .iter()
            .map(|descriptor| (descriptor.id, Arc::new(TargetCell::new(descriptor))))
            .collect();
        Self { cells }
    }

    /// Look up the cell for one compiled target.
    fn cell(&self, target: TargetId) -> Option<Arc<TargetCell>> {
        self.cells.get(&target).cloned()
    }
}

/// Projection of one target's live chain, ordered as the runtime executes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetInspection {
    /// Inspected target.
    pub target: TargetId,
    /// Pre hooks in execution order.
    pub pre: Vec<HookRecord>,
    /// Post hooks in execution order.
    pub post: Vec<HookRecord>,
    /// Override candidates in ascending order; the last active entry is the winner.
    pub overrides: Vec<HookRecord>,
    /// Active override winner, if any.
    pub winner: Option<HookId>,
    /// Data slot leases.
    pub data: Vec<HookRecord>,
    /// Fixed base node, when the loader owns the target body.
    pub base: Option<HookRecord>,
}

/// Selected body captured by a checked GetFunction handle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FunctionBody {
    /// The original/base body (or fixed loader base body).
    Base,
    /// A specific override node in the snapshot at retrieval time.
    Override {
        /// Index into the snapshot override list.
        index: usize,
        /// Owner of the selected override.
        owner: HookOwner,
        /// Key of the selected override.
        key: String,
    },
}

/// Generation- and revision-pinned checked handle to a target body bypassing pre/post hooks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionHandle {
    /// Target the body belongs to.
    pub target: TargetId,
    /// Caller that requested the handle.
    pub caller: HookOwner,
    /// Target publication version at retrieval.
    pub version: u64,
    /// Selected body.
    pub body: FunctionBody,
}

/// Validated, thread-safe registry of mod hooks and target chains.
pub struct HookRegistry {
    /// Serializes registration mutations so native install/uninstall can run outside the state
    /// lock without another mutation interleaving, while readers/dispatch stay lock-free.
    mutation: Mutex<()>,
    state: Mutex<RegistryState>,
    installer: Option<Arc<dyn TargetInstaller>>,
    observer: Option<Arc<dyn HookObserver>>,
    chains: Arc<RegistryChains>,
    base_invokers: Mutex<BTreeMap<TargetId, BaseInvoker>>,
}

impl HookRegistry {
    /// Build a registry with an optional native target installer and observer.
    pub fn new(
        installer: Option<Arc<dyn TargetInstaller>>,
        observer: Option<Arc<dyn HookObserver>>,
    ) -> Self {
        Self {
            mutation: Mutex::new(()),
            state: Mutex::new(RegistryState::default()),
            installer,
            observer,
            chains: Arc::new(RegistryChains::new()),
            base_invokers: Mutex::new(BTreeMap::new()),
        }
    }

    /// Build a registry that only records declarations (staging and host tests).
    pub fn without_installer() -> Self {
        Self::new(None, None)
    }

    /// Build a registry that arms accepted targets through the native installer.
    pub fn with_installer(installer: Arc<dyn TargetInstaller>) -> Self {
        Self::new(Some(installer), None)
    }

    /// Configure deterministic mod load order used to break priority ties.
    pub fn set_mod_load_order(&self, order: Vec<String>) {
        let _mutation = self.mutation.lock();
        let mut state = self.state.lock();
        state.load_order = order;
        self.refresh_all_locked(&mut state);
    }

    /// Register a hook, publish its target snapshot and arm the native target when needed.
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

    /// Validate, reserve, arm and publish one registration; observer notifications happen in [`Self::install`].
    fn install_checked(&self, descriptor: HookDescriptor) -> Result<HookRecord, HookError> {
        let HookDescriptor {
            seam,
            kind,
            owner,
            key,
            priority,
            callback,
        } = descriptor;
        if owner.generation == 0 {
            return Err(HookError::InvalidOwner(
                "generation must be at least 1".into(),
            ));
        }
        if owner.mod_id.trim().is_empty() {
            return Err(HookError::InvalidOwner("mod id must not be empty".into()));
        }
        if owner.is_loader() || owner.mod_id == BASE_OWNER_ID {
            return Err(HookError::ReservedOwner {
                mod_id: owner.mod_id,
            });
        }
        if crate::hooks::chain::in_dispatch() {
            return Err(HookError::ReentrantMutation);
        }
        if !kind.is_mod_kind() {
            return Err(HookError::UnsupportedKind { seam, kind });
        }
        let Some(target) = target_for_seam(seam) else {
            return Err(HookError::NotInstallable { seam });
        };
        if !target.allows(kind) {
            if kind == HookKind::Override && target.is_fixed_base() {
                return Err(HookError::BaseSeamFixed { seam, kind });
            }
            if target.availability == TargetAvailability::LoaderOnly {
                return Err(HookError::NotInstallable { seam });
            }
            return Err(HookError::UnsupportedKind { seam, kind });
        }
        let raw_key = key.as_deref().unwrap_or(kind.default_key());
        let key = raw_key.trim();
        if key.is_empty() || key.len() > MAX_HOOK_KEY_LEN || key.chars().any(char::is_control) {
            return Err(HookError::InvalidKey {
                reason: format!("key must be 1..={MAX_HOOK_KEY_LEN} non-control characters"),
            });
        }
        let key = key.to_owned();

        let _mutation = self.mutation.lock();
        let generation_key = (owner.mod_id.clone(), owner.origin);
        // Validate against the current state and collect both the replace target and the target's
        // mod count in one scan, then release the state lock before calling the native installer.
        let (watermark, existing_id, first_mod) = {
            let state = self.state.lock();
            let watermark = state
                .generation_by_mod
                .get(&generation_key)
                .copied()
                .unwrap_or(0);
            if owner.generation < watermark {
                return Err(HookError::StaleGeneration {
                    mod_id: owner.mod_id.clone(),
                    registered: watermark,
                    requested: owner.generation,
                });
            }
            let mut existing_id = None;
            let mut target_mods = 0usize;
            for (id, stored) in &state.by_id {
                let record = &stored.record;
                if record.target != Some(target.id) {
                    continue;
                }
                if record.kind.is_mod_kind() {
                    target_mods += 1;
                }
                if existing_id.is_none()
                    && record.kind == kind
                    && record.key == key
                    && record.owner.mod_id == owner.mod_id
                    && record.owner.origin == owner.origin
                {
                    existing_id = Some(*id);
                }
            }
            if let Some(id) = existing_id
                && let Some(existing) = state.by_id.get(&id)
                && existing.record.owner.generation > owner.generation
            {
                return Err(HookError::StaleGeneration {
                    mod_id: owner.mod_id.clone(),
                    registered: existing.record.owner.generation,
                    requested: owner.generation,
                });
            }
            (watermark, existing_id, target_mods == 0)
        };

        // Arm the native target outside the registry state lock; the mutation lock still excludes
        // concurrent installs/uninstalls, and a failed arm leaves the registry untouched.
        if first_mod
            && let Some(installer) = self.installer.clone()
            && let Err(reason) = installer.install_target(target)
        {
            return Err(HookError::InstallerFailed { seam, reason });
        }

        let mut state = self.state.lock();
        let next_id = if let Some(id) = existing_id {
            let previous = state
                .by_id
                .get(&id)
                .map(|stored| stored.record.owner.generation)
                .unwrap_or(owner.generation);
            if let Some(stored) = state.by_id.get_mut(&id) {
                if previous < owner.generation {
                    stored.adoptions.push(AdoptionSaved {
                        generation: previous,
                        kind: stored.record.kind,
                        priority: stored.record.priority,
                        callback: stored.callback.clone(),
                    });
                    stored.record.adopted_from = Some(crate::hooks::types::HookAdoption {
                        generation: previous,
                        kind: stored.record.kind,
                    });
                }
                stored.record.owner = owner.clone();
                stored.record.priority = priority;
                stored.record.state = if self.installer.is_some() {
                    HookState::Installed
                } else {
                    HookState::Declared
                };
                stored.callback = callback;
                id
            } else {
                drop(state);
                if first_mod && let Some(installer) = self.installer.clone() {
                    let _ = installer.uninstall_target(target);
                }
                return Err(HookError::UnknownHook { id });
            }
        } else {
            state.next_id = state.next_id.saturating_add(1);
            state.next_order = state.next_order.saturating_add(1);
            let id = HookId::from_raw(state.next_id);
            let order = state.next_order;
            let record = HookRecord {
                id,
                seam,
                target: Some(target.id),
                kind,
                key: key.clone(),
                priority,
                order,
                owner: owner.clone(),
                state: if self.installer.is_some() {
                    HookState::Installed
                } else {
                    HookState::Declared
                },
                active: true,
                adopted_from: None,
            };
            let stored = StoredHook {
                record: record.clone(),
                callback,
                active: Arc::new(std::sync::atomic::AtomicBool::new(true)),
                adoptions: Vec::new(),
            };
            state.by_id.insert(id, stored);
            id
        };
        state
            .generation_by_mod
            .insert(generation_key, watermark.max(owner.generation));

        let snapshot = self.rebuild_target_locked(&mut state, target);
        if let Some(cell) = self.chains.cell(target.id) {
            cell.publish(snapshot);
        }
        let record = match state
            .by_id
            .get(&next_id)
            .map(|stored| stored.record.clone())
        {
            Some(record) => record,
            None => {
                drop(state);
                if first_mod && let Some(installer) = self.installer.clone() {
                    let _ = installer.uninstall_target(target);
                }
                return Err(HookError::UnknownHook { id: next_id });
            }
        };
        drop(state);
        Ok(record)
    }

    /// Record the loader's own bootstrap patches as fixed base and patch nodes.
    ///
    /// Entry seams in the loader batch become [`HookKind::Base`] fixed nodes; non-entry seams
    /// become [`HookKind::Patch`] records. Neither is installable or detachable by mods, and
    /// neither consumes a target's mod-node count. Returns how many new records were created.
    #[cfg_attr(not(all(windows, target_arch = "x86")), allow(dead_code))]
    pub(crate) fn register_bootstrap(
        &self,
        seams: &[crate::hooks::domains::region::RegionSeam],
    ) -> usize {
        let _mutation = self.mutation.lock();
        let owner = HookOwner::loader();
        let mut created = Vec::new();
        {
            let mut state = self.state.lock();
            for &region_seam in seams {
                let seam = EngineSeam::Region(region_seam);
                let already = state.by_id.values().any(|stored| {
                    stored.record.seam == seam
                        && matches!(stored.record.kind, HookKind::Base | HookKind::Patch)
                });
                if already {
                    continue;
                }
                let target = target_for_seam(seam);
                let (kind, record_target) = match target {
                    Some(descriptor)
                        if descriptor.availability == TargetAvailability::Hookable
                            && descriptor.is_fixed_base() =>
                    {
                        (HookKind::Base, Some(descriptor.id))
                    }
                    _ => (HookKind::Patch, None),
                };
                state.next_id = state.next_id.saturating_add(1);
                state.next_order = state.next_order.saturating_add(1);
                let id = HookId::from_raw(state.next_id);
                let record = HookRecord {
                    id,
                    seam,
                    target: record_target,
                    kind,
                    key: kind.default_key().to_owned(),
                    priority: 0,
                    order: state.next_order,
                    owner: owner.clone(),
                    state: HookState::Bootstrap,
                    active: true,
                    adopted_from: None,
                };
                state.by_id.insert(
                    id,
                    StoredHook {
                        record: record.clone(),
                        callback: None,
                        active: Arc::new(std::sync::atomic::AtomicBool::new(true)),
                        adoptions: Vec::new(),
                    },
                );
                created.push(record);
            }
            if !created.is_empty() {
                state
                    .generation_by_mod
                    .insert((owner.mod_id.clone(), owner.origin), owner.generation);
            }
        }
        if let Some(observer) = &self.observer {
            for record in &created {
                observer.installed(record);
            }
        }
        created.len()
    }

    /// Remove one registration owned by owner, restoring the target when it was the last mod node.
    pub fn uninstall(&self, id: HookId, owner: &HookOwner) -> Result<(), HookError> {
        let removed = self.uninstall_checked(id, owner);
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

    /// Validate ownership, disarm when last, remove and publish one registration.
    fn uninstall_checked(&self, id: HookId, owner: &HookOwner) -> Result<HookRecord, HookError> {
        if crate::hooks::chain::in_dispatch() {
            return Err(HookError::ReentrantMutation);
        }
        let _mutation = self.mutation.lock();
        let mut state = self.state.lock();
        let stored = state
            .by_id
            .get(&id)
            .cloned()
            .ok_or(HookError::UnknownHook { id })?;
        let record = stored.record.clone();
        if record.owner.is_loader() || matches!(record.kind, HookKind::Base | HookKind::Patch) {
            return Err(HookError::BootstrapHook { seam: record.seam });
        }
        if &record.owner != owner {
            return Err(HookError::ForeignHook {
                id,
                actual: record.owner.clone(),
                requested: owner.clone(),
            });
        }
        let Some(target) = target_for_seam(record.seam) else {
            return Err(HookError::NotInstallable { seam: record.seam });
        };
        let last_mod = target_mod_count(&state, target.id) == 1;
        if last_mod
            && let Some(installer) = self.installer.clone()
            && let Err(reason) = installer.uninstall_target(target)
        {
            return Err(HookError::InstallerFailed {
                seam: record.seam,
                reason,
            });
        }
        if let Some(removed) = state.by_id.remove(&id) {
            removed.active.store(false, Ordering::Release);
        }
        recompute_generation_for(&mut state, &record.owner.mod_id, record.owner.origin, false);
        let snapshot = self.rebuild_target_locked(&mut state, target);
        if let Some(cell) = self.chains.cell(target.id) {
            cell.publish(snapshot);
        }
        Ok(record)
    }

    /// Remove every registration of one mod id, across origins and generations.
    ///
    /// This is the unload path: disabling a mod removes every detour it installed. A target whose
    /// native disarm fails keeps the affected records and reports the refusal.
    pub fn uninstall_owner(&self, mod_id: &str) -> usize {
        if crate::hooks::chain::in_dispatch() {
            return 0;
        }
        let _mutation = self.mutation.lock();
        let mut removed = Vec::new();
        let mut refused = Vec::new();
        let mut count = 0usize;
        {
            let mut state = self.state.lock();
            let candidates: Vec<HookId> = state
                .by_id
                .iter()
                .filter(|(_, stored)| {
                    stored.record.owner.mod_id == mod_id
                        && !stored.record.owner.is_loader()
                        && stored.record.kind.is_mod_kind()
                })
                .map(|(id, _)| *id)
                .collect();
            let mut by_target: BTreeMap<Option<TargetId>, Vec<HookId>> = BTreeMap::new();
            for id in candidates {
                let target = state.by_id.get(&id).and_then(|stored| stored.record.target);
                by_target.entry(target).or_default().push(id);
            }
            let mut affected = BTreeSet::new();
            for (target_id, ids) in by_target {
                let Some(target) = target_id.and_then(target_descriptor) else {
                    for id in ids {
                        if let Some(stored) = state.by_id.remove(&id) {
                            stored.active.store(false, Ordering::Release);
                            removed.push(stored.record);
                            count += 1;
                        }
                    }
                    continue;
                };
                let remaining_other = state
                    .by_id
                    .values()
                    .filter(|stored| {
                        stored.record.target == Some(target.id)
                            && stored.record.kind.is_mod_kind()
                            && stored.record.owner.mod_id != mod_id
                    })
                    .count();
                if remaining_other == 0
                    && let Some(installer) = self.installer.clone()
                    && let Err(reason) = installer.uninstall_target(target)
                {
                    refused.push(HookError::InstallerFailed {
                        seam: target.seam,
                        reason,
                    });
                    continue;
                }
                for id in ids {
                    if let Some(stored) = state.by_id.remove(&id) {
                        stored.active.store(false, Ordering::Release);
                        removed.push(stored.record);
                        count += 1;
                    }
                }
                affected.insert(target.id);
            }
            for target_id in affected {
                if let Some(target) = target_descriptor(target_id) {
                    let snapshot = self.rebuild_target_locked(&mut state, target);
                    if let Some(cell) = self.chains.cell(target.id) {
                        cell.publish(snapshot);
                    }
                }
            }
            for origin in [OwnerOrigin::Script, OwnerOrigin::Native, OwnerOrigin::Base] {
                // Disabling/unloading an owner resets its generation watermark; refused native
                // uninstalls keep only the generations that still own remaining records.
                recompute_generation_for(&mut state, mod_id, origin, true);
            }
        }
        if let Some(observer) = &self.observer {
            for record in &removed {
                observer.uninstalled(record);
            }
            for error in &refused {
                observer.refused(error);
            }
        }
        count
    }

    /// Remove or hand back every registration of one (mod_id, generation) pair.
    ///
    /// A record adopted from an older generation is restored to that generation unchanged; a
    /// failed initializer therefore never removes a hook the still-running generation owns.
    pub fn uninstall_generation(&self, mod_id: &str, generation: u64) -> usize {
        if crate::hooks::chain::in_dispatch() {
            return 0;
        }
        let _mutation = self.mutation.lock();
        let mut removed = Vec::new();
        let mut restored = Vec::new();
        let mut refused = Vec::new();
        let mut resolved = 0usize;
        {
            let mut state = self.state.lock();
            let matching: Vec<HookId> = state
                .by_id
                .iter()
                .filter(|(_, stored)| {
                    let record = &stored.record;
                    record.owner.mod_id == mod_id
                        && record.owner.generation == generation
                        && record.kind.is_mod_kind()
                        && !record.owner.is_loader()
                })
                .map(|(id, _)| *id)
                .collect();
            let mut adopted_ids = Vec::new();
            let mut doomed_ids = Vec::new();
            for id in matching {
                if state
                    .by_id
                    .get(&id)
                    .is_some_and(|stored| stored.record.adopted_from.is_some())
                {
                    adopted_ids.push(id);
                } else {
                    doomed_ids.push(id);
                }
            }
            let mut affected = BTreeSet::new();
            for id in adopted_ids {
                let Some(stored) = state.by_id.get_mut(&id) else {
                    continue;
                };
                let Some(adoption) = stored.adoptions.pop() else {
                    continue;
                };
                stored.record.owner.generation = adoption.generation;
                stored.record.kind = adoption.kind;
                stored.record.priority = adoption.priority;
                stored.callback = adoption.callback;
                stored.record.adopted_from =
                    stored
                        .adoptions
                        .last()
                        .map(|saved| crate::hooks::types::HookAdoption {
                            generation: saved.generation,
                            kind: saved.kind,
                        });
                stored.record.state = if self.installer.is_some() {
                    HookState::Installed
                } else {
                    HookState::Declared
                };
                let record = stored.record.clone();
                if let Some(target) = record.target {
                    affected.insert(target);
                }
                restored.push(record);
                resolved += 1;
            }
            let mut by_target: BTreeMap<Option<TargetId>, Vec<HookId>> = BTreeMap::new();
            for id in doomed_ids {
                let target = state.by_id.get(&id).and_then(|stored| stored.record.target);
                by_target.entry(target).or_default().push(id);
            }
            for (target_id, ids) in by_target {
                let Some(target) = target_id.and_then(target_descriptor) else {
                    for id in ids {
                        if let Some(stored) = state.by_id.remove(&id) {
                            stored.active.store(false, Ordering::Release);
                            removed.push(stored.record);
                            resolved += 1;
                        }
                    }
                    continue;
                };
                let remaining_other = state
                    .by_id
                    .values()
                    .filter(|stored| {
                        stored.record.target == Some(target.id)
                            && stored.record.kind.is_mod_kind()
                            && !ids.contains(&stored.record.id)
                    })
                    .count();
                if remaining_other == 0
                    && let Some(installer) = self.installer.clone()
                    && let Err(reason) = installer.uninstall_target(target)
                {
                    refused.push(HookError::InstallerFailed {
                        seam: target.seam,
                        reason,
                    });
                    continue;
                }
                for id in ids {
                    if let Some(stored) = state.by_id.remove(&id) {
                        stored.active.store(false, Ordering::Release);
                        removed.push(stored.record);
                        resolved += 1;
                    }
                }
                affected.insert(target.id);
            }
            for target_id in affected {
                if let Some(target) = target_descriptor(target_id) {
                    let snapshot = self.rebuild_target_locked(&mut state, target);
                    if let Some(cell) = self.chains.cell(target.id) {
                        cell.publish(snapshot);
                    }
                }
            }
            let handback = !restored.is_empty();
            for origin in [OwnerOrigin::Script, OwnerOrigin::Native, OwnerOrigin::Base] {
                // A failed-generation handback must let the restored generation act again;
                // retiring a generation without handback keeps the watermark monotonic.
                recompute_generation_for(&mut state, mod_id, origin, handback);
            }
        }
        if let Some(observer) = &self.observer {
            for record in &restored {
                observer.restored(record);
            }
            for record in &removed {
                observer.uninstalled(record);
            }
            for error in &refused {
                observer.refused(error);
            }
        }
        resolved
    }

    /// Return every registration ordered by seam, then registration order.
    pub fn list(&self) -> Vec<HookRecord> {
        let state = self.state.lock();
        let mut records: Vec<HookRecord> = state
            .by_id
            .values()
            .map(|stored| stored.record.clone())
            .collect();
        records.sort_by(|left, right| {
            left.seam
                .cmp(&right.seam)
                .then_with(|| left.order.cmp(&right.order))
                .then_with(|| left.owner.cmp(&right.owner))
        });
        records
    }

    /// Return every registration for one target in execution-relevant order.
    pub fn hooks_for_target(&self, target: TargetId) -> Vec<HookRecord> {
        let state = self.state.lock();
        let load_order = state.load_order.clone();
        let mut records: Vec<HookRecord> = state
            .by_id
            .values()
            .filter(|stored| stored.record.target == Some(target))
            .map(|stored| stored.record.clone())
            .collect();
        records.sort_by(|left, right| {
            order_key(left, &load_order)
                .cmp(&order_key(right, &load_order))
                .then_with(|| left.id.cmp(&right.id))
        });
        records
    }

    /// Return the first registration for seam (fixed base or earliest mod hook).
    pub fn hook_for(&self, seam: impl Into<EngineSeam>) -> Option<HookRecord> {
        let seam = seam.into();
        let state = self.state.lock();
        let mut records: Vec<HookRecord> = state
            .by_id
            .values()
            .filter(|stored| stored.record.seam == seam)
            .map(|stored| stored.record.clone())
            .collect();
        records.sort_by_key(|record| record.order);
        records.into_iter().next()
    }

    /// Return every registration for one seam ordered by registration order.
    pub fn hooks_for(&self, seam: impl Into<EngineSeam>) -> Vec<HookRecord> {
        let seam = seam.into();
        let state = self.state.lock();
        let mut records: Vec<HookRecord> = state
            .by_id
            .values()
            .filter(|stored| stored.record.seam == seam)
            .map(|stored| stored.record.clone())
            .collect();
        records.sort_by_key(|record| record.order);
        records
    }

    /// Return the registration with identifier id.
    pub fn get(&self, id: HookId) -> Option<HookRecord> {
        self.state
            .lock()
            .by_id
            .get(&id)
            .map(|stored| stored.record.clone())
    }

    /// Inspect one target's ordered pre/post/override/data/base records.
    pub fn inspect_target(&self, target: TargetId) -> TargetInspection {
        let state = self.state.lock();
        let load_order = state.load_order.clone();
        let mut records: Vec<HookRecord> = state
            .by_id
            .values()
            .filter(|stored| stored.record.target == Some(target))
            .map(|stored| stored.record.clone())
            .collect();
        let mut base = None;
        let mut pre = Vec::new();
        let mut post = Vec::new();
        let mut overrides = Vec::new();
        let mut data = Vec::new();
        for record in records.drain(..) {
            match record.kind {
                HookKind::Base => base = Some(record),
                HookKind::Pre => pre.push(record),
                HookKind::Post => post.push(record),
                HookKind::Override => overrides.push(record),
                HookKind::Data => data.push(record),
                HookKind::Patch => {}
            }
        }
        let by_chain_order = |left: &HookRecord, right: &HookRecord| {
            order_key(left, &load_order).cmp(&order_key(right, &load_order))
        };
        pre.sort_by(by_chain_order);
        post.sort_by(by_chain_order);
        overrides.sort_by(by_chain_order);
        data.sort_by_key(|record| record.order);
        let winner = overrides
            .iter()
            .rev()
            .find(|record| record.active)
            .map(|record| record.id);
        TargetInspection {
            target,
            pre,
            post,
            overrides,
            winner,
            data,
            base,
        }
    }

    /// Number of records in the registry (including loader bootstrap records).
    pub fn len(&self) -> usize {
        self.state.lock().by_id.len()
    }

    /// Whether the registry holds no records.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether the target currently publishes at least one callable mod node.
    ///
    /// Entry adapters use this lock-free check to fast-path the loader/stock body when no mod hook
    /// is registered, matching [`Self::dispatch_with`]'s own no-mods path.
    pub fn target_has_mods(&self, target: TargetId) -> bool {
        self.chains.cell(target).is_some_and(|cell| cell.has_mods())
    }

    /// Register the original-body invoker used by GetFunction handles and override next() calls.
    pub fn set_base_invoker(&self, target: TargetId, invoker: BaseInvoker) {
        self.base_invokers.lock().insert(target, invoker);
    }

    /// Dispatch a target invocation through the live chain snapshot.
    ///
    /// When no mod callable nodes are published, the base invoker runs directly on the fast path.
    /// Non-fatal faults are reported to the observer; a fatal override/depth/base fault returns a
    /// neutral frame and sets [`DispatchOutcome::fatal`].
    pub fn dispatch_with<F>(&self, target: TargetId, frame: HookFrame, base: F) -> DispatchOutcome
    where
        F: Fn(&mut HookFrame) -> Result<(), HookFault> + Send + Sync + 'static,
    {
        let (descriptor, cell) = match self.resolve_dispatch_cell(target, &frame) {
            Ok(resolved) => resolved,
            Err(fault) => return self.unavailable_outcome(frame, target, fault),
        };
        let outcome = if !cell.has_mods() {
            // No-mods fast path: run the closure without allocating an `Arc` for it.
            chain::invoke_base_only_with(frame, &base)
        } else {
            // Clone the active snapshot under the admin lock; callbacks run with no lock held and
            // retirement waits for every cloned Arc to drop.
            let (_, snapshot) = cell.snapshot_and_version();
            match snapshot {
                Some(snapshot) if !snapshot.is_empty() => chain::dispatch_base(
                    snapshot,
                    descriptor,
                    frame,
                    BaseBody::Shared(Arc::new(base)),
                ),
                _ => chain::invoke_base_only_with(frame, &base),
            }
        };
        self.notify_outcome(&outcome);
        outcome
    }

    /// Dispatch with an allocation-free [`BaseBody`] (used by the typed x86 adapters).
    ///
    /// The no-mods fast path runs the base body directly; the modded path reuses a thread-local
    /// invocation and never allocates an `Arc` for the adapter's function-pointer base.
    #[cfg_attr(not(all(windows, target_arch = "x86", not(test))), allow(dead_code))]
    pub(crate) fn dispatch_with_body(
        &self,
        target: TargetId,
        frame: HookFrame,
        base: BaseBody,
    ) -> DispatchOutcome {
        let (descriptor, cell) = match self.resolve_dispatch_cell(target, &frame) {
            Ok(resolved) => resolved,
            Err(fault) => return self.unavailable_outcome(frame, target, fault),
        };
        let outcome = if !cell.has_mods() {
            chain::invoke_base_only_body(frame, &base)
        } else {
            let (_, snapshot) = cell.snapshot_and_version();
            match snapshot {
                Some(snapshot) if !snapshot.is_empty() => {
                    chain::dispatch_base(snapshot, descriptor, frame, base)
                }
                _ => chain::invoke_base_only_body(frame, &base),
            }
        };
        self.notify_outcome(&outcome);
        outcome
    }

    /// Validate the target/frame pair and return the descriptor plus its published target cell.
    fn resolve_dispatch_cell(
        &self,
        target: TargetId,
        frame: &HookFrame,
    ) -> Result<(&'static TargetDescriptor, Arc<TargetCell>), HookFault> {
        let frame_target = frame.target.id;
        let Some(descriptor) = target_descriptor(target) else {
            return Err(HookFault::TargetUnavailable(target.as_str().to_owned()));
        };
        if frame_target != target {
            return Err(HookFault::TargetUnavailable(format!(
                "frame targets '{}' but dispatch requested '{target}'",
                frame_target
            )));
        }
        self.chains
            .cell(target)
            .ok_or_else(|| HookFault::TargetUnavailable(target.as_str().to_owned()))
            .map(|cell| (descriptor, cell))
    }

    /// Resolve the current body of target as a checked, revision-pinned handle.
    pub fn get_function(
        &self,
        target: TargetId,
        caller: &HookOwner,
    ) -> Result<FunctionHandle, HookError> {
        let Some(descriptor) = target_descriptor(target) else {
            return Err(HookError::TargetUnavailable {
                target: target.as_str().to_owned(),
                reason: "target is not in the compiled catalogue".into(),
            });
        };
        if !descriptor.is_callable() || descriptor.availability != TargetAvailability::Hookable {
            return Err(HookError::TargetUnavailable {
                target: target.as_str().to_owned(),
                reason: "target has no callable hookable body".into(),
            });
        }
        let Some(cell) = self.chains.cell(target) else {
            return Err(HookError::TargetUnavailable {
                target: target.as_str().to_owned(),
                reason: "target cell is unavailable".into(),
            });
        };
        let (version, snapshot) = cell.snapshot_and_version();
        let body = match snapshot {
            Some(snapshot) => match snapshot
                .overrides
                .iter()
                .enumerate()
                .rev()
                .find(|(_, node)| node.active.load(Ordering::Acquire) && node.callback.is_some())
            {
                Some((index, node)) => FunctionBody::Override {
                    index,
                    owner: node.owner.clone(),
                    key: node.key.clone(),
                },
                None => FunctionBody::Base,
            },
            None => FunctionBody::Base,
        };
        Ok(FunctionHandle {
            target,
            caller: caller.clone(),
            version,
            body,
        })
    }

    /// Invoke a checked GetFunction handle, bypassing pre/post hooks.
    ///
    /// The handle expires when the target's publication version changed (any hook add/remove on
    /// that target), when the selected override is no longer active, or when the caller has been
    /// superseded by a newer generation.
    pub fn invoke_function(&self, handle: &FunctionHandle, frame: HookFrame) -> DispatchOutcome {
        let fail = |frame: HookFrame, fault: HookFault| -> DispatchOutcome {
            let mut frame = frame;
            if frame.returns_value() {
                frame.apply_neutral_return();
            }
            let record = FaultRecord {
                hook_id: None,
                owner: Some(handle.caller.clone()),
                kind: None,
                fault: fault.clone(),
            };
            let outcome = DispatchOutcome {
                frame,
                faults: vec![record],
                fatal: Some(fault),
            };
            self.notify_outcome(&outcome);
            outcome
        };
        let Some(descriptor) = target_descriptor(handle.target) else {
            return fail(
                frame,
                HookFault::TargetUnavailable(handle.target.as_str().to_owned()),
            );
        };
        let frame_target = frame.target.id;
        if frame_target != descriptor.id {
            return fail(
                frame,
                HookFault::TargetUnavailable(format!(
                    "frame targets '{}' but handle targets '{}'",
                    frame_target, handle.target
                )),
            );
        }
        if !self.caller_is_current(&handle.caller) {
            return fail(frame, HookFault::StaleHandle);
        }
        let Some(cell) = self.chains.cell(handle.target) else {
            return fail(
                frame,
                HookFault::TargetUnavailable(handle.target.as_str().to_owned()),
            );
        };
        let (version, snapshot) = cell.snapshot_and_version();
        if version != handle.version {
            return fail(frame, HookFault::StaleHandle);
        }
        let snapshot = snapshot.unwrap_or_else(chain::empty_snapshot);
        let level = match &handle.body {
            FunctionBody::Base => -1,
            FunctionBody::Override { index, owner, key } => {
                let Some(node) = snapshot.overrides.get(*index) else {
                    return fail(frame, HookFault::StaleHandle);
                };
                if !node.active.load(Ordering::Acquire) || &node.owner != owner || &node.key != key
                {
                    return fail(frame, HookFault::StaleHandle);
                }
                *index as isize
            }
        };
        let Some(base) = self.base_invokers.lock().get(&handle.target).cloned() else {
            return fail(
                frame,
                HookFault::NoBaseInvoker(handle.target.as_str().to_owned()),
            );
        };
        let outcome = chain::dispatch_body_only(snapshot, level, frame, base);
        self.notify_outcome(&outcome);
        outcome
    }

    /// Build a fail-closed outcome for a dispatch that cannot reach a target cell.
    fn unavailable_outcome(
        &self,
        mut frame: HookFrame,
        target: TargetId,
        fault: HookFault,
    ) -> DispatchOutcome {
        if frame.returns_value() {
            frame.apply_neutral_return();
        }
        let outcome = DispatchOutcome {
            frame,
            faults: vec![FaultRecord {
                hook_id: None,
                owner: None,
                kind: None,
                fault: fault.clone(),
            }],
            fatal: Some(fault),
        };
        let _ = target;
        self.notify_outcome(&outcome);
        outcome
    }

    /// Whether caller generation is not older than the highest registered generation.
    fn caller_is_current(&self, caller: &HookOwner) -> bool {
        let state = self.state.lock();
        let registered = state
            .generation_by_mod
            .get(&(caller.mod_id.clone(), caller.origin))
            .copied()
            .unwrap_or(0);
        caller.generation >= registered
    }

    /// Report dispatch faults to the diagnostic observer.
    fn notify_outcome(&self, outcome: &DispatchOutcome) {
        let Some(observer) = &self.observer else {
            return;
        };
        for fault in &outcome.faults {
            observer.fault(&fault.message());
        }
        if let Some(fatal) = &outcome.fatal
            && !outcome.faults.iter().any(|fault| &fault.fault == fatal)
        {
            observer.fault(&format!("fatal hook dispatch fault: {fatal}"));
        }
    }

    /// Rebuild all target snapshots after a load-order change.
    fn refresh_all_locked(&self, state: &mut RegistryState) {
        for target in TARGETS {
            let snapshot = self.rebuild_target_locked(state, target);
            if let Some(cell) = self.chains.cell(target.id) {
                cell.publish(snapshot);
            }
        }
    }

    /// Recompute active flags and construct the immutable snapshot for one target.
    fn rebuild_target_locked(
        &self,
        state: &mut RegistryState,
        target: &'static TargetDescriptor,
    ) -> Option<Arc<ChainSnapshot>> {
        let load_order = &state.load_order;
        let entries: Vec<(HookId, HookKind)> = state
            .by_id
            .iter()
            .filter(|(_, stored)| stored.record.target == Some(target.id))
            .map(|(id, stored)| (*id, stored.record.kind))
            .collect();
        let mut override_ids: Vec<HookId> = entries
            .iter()
            .filter(|(_, kind)| *kind == HookKind::Override)
            .map(|(id, _)| *id)
            .collect();
        override_ids.sort_by(|left, right| {
            let left_record = &state.by_id[left].record;
            let right_record = &state.by_id[right].record;
            order_key(left_record, load_order)
                .cmp(&order_key(right_record, load_order))
                .then_with(|| left.cmp(right))
        });
        let winner = override_ids.last().copied();
        for (id, kind) in &entries {
            if let Some(stored) = state.by_id.get_mut(id) {
                // `record.active` marks the visible override winner; `stored.active` is node
                // liveness and stays true for every live node so next() can reach lower overrides.
                let winner_active = match kind {
                    HookKind::Override => Some(*id) == winner,
                    _ => true,
                };
                stored.record.active = winner_active;
                stored.active.store(true, Ordering::Release);
            }
        }
        let collect = |kind: HookKind| -> Vec<HookId> {
            let mut ids: Vec<HookId> = entries
                .iter()
                .filter(|(_, entry_kind)| *entry_kind == kind)
                .map(|(id, _)| *id)
                .collect();
            ids.sort_by(|left, right| {
                let left_record = &state.by_id[left].record;
                let right_record = &state.by_id[right].record;
                order_key(left_record, load_order)
                    .cmp(&order_key(right_record, load_order))
                    .then_with(|| left.cmp(right))
            });
            ids
        };
        let to_node = |id: &HookId| -> Option<HookNode> {
            let stored = state.by_id.get(id)?;
            Some(HookNode {
                id: stored.record.id,
                owner: stored.record.owner.clone(),
                kind: stored.record.kind,
                key: stored.record.key.clone(),
                priority: stored.record.priority,
                order: stored.record.order,
                callback: stored.callback.clone(),
                active: Arc::clone(&stored.active),
            })
        };
        let pre: Vec<HookNode> = collect(HookKind::Pre).iter().filter_map(to_node).collect();
        let overrides: Vec<HookNode> = collect(HookKind::Override)
            .iter()
            .filter_map(to_node)
            .collect();
        let post: Vec<HookNode> = collect(HookKind::Post).iter().filter_map(to_node).collect();
        if pre.is_empty() && overrides.is_empty() && post.is_empty() {
            return None;
        }
        Some(Arc::new(ChainSnapshot {
            pre: pre.into_boxed_slice(),
            overrides: overrides.into_boxed_slice(),
            post: post.into_boxed_slice(),
        }))
    }
}

/// Sort key for deterministic chain order: priority, configured load order rank, mod id, then
/// monotonic registration order.
fn order_key<'a>(record: &'a HookRecord, load_order: &[String]) -> (i32, usize, &'a str, u64) {
    let rank = load_order
        .iter()
        .position(|id| id == &record.owner.mod_id)
        .unwrap_or(usize::MAX);
    (
        record.priority,
        rank,
        record.owner.mod_id.as_str(),
        record.order,
    )
}

/// Count active mod nodes (pre/post/override/data) published for one target, excluding loader
/// base and patch records.
fn target_mod_count(state: &RegistryState, target: TargetId) -> usize {
    state
        .by_id
        .values()
        .filter(|stored| stored.record.target == Some(target) && stored.record.kind.is_mod_kind())
        .count()
}

/// Recompute the generation watermark for `(mod_id, origin)` from its remaining records.
///
/// Without `allow_lower`, the watermark is monotonic: removing the newest generation's records
/// never lets a superseded generation install again. `allow_lower` is used only when an owner is
/// disabled (records gone) or a failed newer generation hands adopted records back to the
/// previous generation, so that restored capability can act again.
fn recompute_generation_for(
    state: &mut RegistryState,
    mod_id: &str,
    origin: OwnerOrigin,
    allow_lower: bool,
) {
    let key = (mod_id.to_owned(), origin);
    let highest = state
        .by_id
        .values()
        .filter(|stored| {
            stored.record.owner.mod_id == mod_id && stored.record.owner.origin == origin
        })
        .map(|stored| stored.record.owner.generation)
        .max();
    match highest {
        Some(generation) => {
            let watermark = if allow_lower {
                generation
            } else {
                state
                    .generation_by_mod
                    .get(&key)
                    .copied()
                    .unwrap_or(0)
                    .max(generation)
            };
            state.generation_by_mod.insert(key, watermark);
        }
        None => {
            if allow_lower {
                state.generation_by_mod.remove(&key);
            }
        }
    }
}

impl std::fmt::Debug for HookRegistry {
    /// Format a compact registry summary for diagnostics.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HookRegistry")
            .field("hooks", &self.len())
            .field("installer", &self.installer.is_some())
            .field("observer", &self.observer.is_some())
            .finish()
    }
}
