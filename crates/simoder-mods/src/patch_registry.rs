//! Thread-safe generationed patch registry, deterministic TGI conflict reporting,
//! typed `PropertyFile` patching, and verified runtime Tier A PROP sequence application.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use parking_lot::{RwLock, RwLockReadGuard, RwLockWriteGuard};

use simoder_core::{Tgi, tgi_key};

use crate::types::*;

mod apply;

pub use apply::{apply_float_operation, apply_patch_sequence, apply_patches_to_property_file};

/// One active resource patch entry bound to its owning mod and activation order sequence.
#[derive(Debug, Clone, PartialEq)]
pub struct RegisteredPatch {
    /// Owning mod identifier.
    pub owner: String,
    /// Target resource TGI and property mutations contributed by `owner`.
    pub patch: ResourcePatchDefinition,
    /// Monotonic per-owner activation order counter (`0` = enabled earliest).
    pub sequence: u64,
}

/// Property-level override conflict observed when multiple distinct mods patch the same `(Tgi, property_id)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchConflict {
    /// Contended DBPF resource TGI.
    pub target: Tgi,
    /// Contended property hash inside `target`.
    pub property_id: u32,
    /// Earlier owner whose mutation is executed before or overwritten by `winning_owner`.
    pub previous_owner: String,
    /// Later owner executing after `previous_owner`.
    pub winning_owner: String,
}

/// Immutable point-in-time snapshot of all registered resource patches and detected conflicts.
#[derive(Debug, Clone)]
pub struct PatchRegistrySnapshot {
    generation: u64,
    patches_by_target: HashMap<Tgi, Vec<RegisteredPatch>>,
    conflicts: Vec<PatchConflict>,
}

impl PatchRegistrySnapshot {
    /// Return the monotonically increasing registry mutation generation for this snapshot.
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// Look up ordered [`RegisteredPatch`] entries targeting `target`, sorted by `(sequence, owner)`.
    pub fn find(&self, target: Tgi) -> Option<&[RegisteredPatch]> {
        self.patches_by_target.get(&target).map(Vec::as_slice)
    }

    /// Return all detected property-level conflicts sorted deterministically by `(tgi_key(target), property_id)`.
    pub fn conflicts(&self) -> &[PatchConflict] {
        &self.conflicts
    }

    /// Return all active patched resource TGIs sorted canonically via [`tgi_key`].
    pub fn active_targets(&self) -> Vec<Tgi> {
        let mut targets: Vec<Tgi> = self.patches_by_target.keys().copied().collect();
        targets.sort_by_key(|&t| tgi_key(t));
        targets
    }
}

#[derive(Debug, Clone)]
struct OwnedPatchSet {
    sequence: u64,
    patches: Vec<ResourcePatchDefinition>,
    script_overrides: Vec<ResourcePatchDefinition>,
}

#[derive(Debug)]
struct RegistryInner {
    active: HashMap<String, OwnedPatchSet>,
    next_sequence: u64,
    generation: u64,
    snapshot: Arc<PatchRegistrySnapshot>,
}

/// Thread-safe ordered registry tracking active declarative and scripted patches per mod owner and
/// publishing immutable [`PatchRegistrySnapshot`] views across mutations.
#[derive(Debug)]
pub struct PatchRegistry {
    inner: RwLock<RegistryInner>,
}

impl Default for PatchRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl PatchRegistry {
    /// Create an empty [`PatchRegistry`] at generation `0`.
    pub fn new() -> Self {
        let initial = Arc::new(PatchRegistrySnapshot {
            generation: 0,
            patches_by_target: HashMap::new(),
            conflicts: Vec::new(),
        });
        Self {
            inner: RwLock::new(RegistryInner {
                active: HashMap::new(),
                next_sequence: 0,
                generation: 0,
                snapshot: initial,
            }),
        }
    }

    fn read_inner(&self) -> RwLockReadGuard<'_, RegistryInner> {
        self.inner.read()
    }

    fn write_inner(&self) -> RwLockWriteGuard<'_, RegistryInner> {
        self.inner.write()
    }

    /// Activate `owner` with `patches` using a fresh monotonic sequence, returning sorted affected TGIs.
    pub fn activate(
        &self,
        owner: &str,
        patches: &[ResourcePatchDefinition],
    ) -> Result<Vec<Tgi>, ModError> {
        validate_owner(owner)?;
        let mut guard = self.write_inner();
        if guard.active.contains_key(owner) {
            return Err(ModError::PatchValidation(format!(
                "patch owner '{owner}' is already active"
            )));
        }
        let sequence = guard.next_sequence;
        let next_gen = next_generation(guard.generation)?;
        let next_seq = next_sequence_number(guard.next_sequence)?;

        let affected = collect_sorted_targets([patches]);
        guard.active.insert(
            owner.to_string(),
            OwnedPatchSet {
                sequence,
                patches: patches.to_vec(),
                script_overrides: Vec::new(),
            },
        );
        guard.next_sequence = next_seq;
        guard.generation = next_gen;
        guard.snapshot = Arc::new(build_snapshot(&guard.active, next_gen));
        Ok(affected)
    }

    /// Deactivate `owner`, removing both declarative and scripted patches and returning sorted affected TGIs.
    pub fn deactivate(&self, owner: &str) -> Result<Vec<Tgi>, ModError> {
        validate_owner(owner)?;
        let mut guard = self.write_inner();
        let Some(removed) = guard.active.remove(owner) else {
            return Err(ModError::PatchValidation(format!(
                "patch owner '{owner}' is not active"
            )));
        };
        let next_gen = next_generation(guard.generation)?;
        let affected = collect_sorted_targets([
            removed.patches.as_slice(),
            removed.script_overrides.as_slice(),
        ]);
        guard.generation = next_gen;
        guard.snapshot = Arc::new(build_snapshot(&guard.active, next_gen));
        Ok(affected)
    }

    /// Replace all declarative patches owned by an active `owner` while preserving its activation sequence
    /// and any script override layer.
    ///
    /// Returns the deduplicated sorted union of previous and replacement declarative target TGIs.
    pub fn replace(
        &self,
        owner: &str,
        patches: &[ResourcePatchDefinition],
    ) -> Result<Vec<Tgi>, ModError> {
        validate_owner(owner)?;
        let mut guard = self.write_inner();
        let next_gen = next_generation(guard.generation)?;
        let affected = {
            let existing = guard.active.get_mut(owner).ok_or_else(|| {
                ModError::PatchValidation(format!("patch owner '{owner}' is not active"))
            })?;
            let union = collect_sorted_targets([existing.patches.as_slice(), patches]);
            existing.patches = patches.to_vec();
            union
        };
        guard.generation = next_gen;
        guard.snapshot = Arc::new(build_snapshot(&guard.active, next_gen));
        Ok(affected)
    }

    /// Replace the script override layer for an active `owner` while preserving its declarative patches
    /// and activation sequence.
    pub fn replace_script_overrides(
        &self,
        owner: &str,
        patches: &[ResourcePatchDefinition],
    ) -> Result<Vec<Tgi>, ModError> {
        validate_owner(owner)?;
        let mut guard = self.write_inner();
        let next_gen = next_generation(guard.generation)?;
        let affected = {
            let existing = guard.active.get_mut(owner).ok_or_else(|| {
                ModError::PatchValidation(format!("patch owner '{owner}' is not active"))
            })?;
            let union = collect_sorted_targets([existing.script_overrides.as_slice(), patches]);
            existing.script_overrides = patches.to_vec();
            union
        };
        guard.generation = next_gen;
        guard.snapshot = Arc::new(build_snapshot(&guard.active, next_gen));
        Ok(affected)
    }

    /// Publish `owner`'s script override layer even when `owner` was never activated with declarative
    /// patches (a script-only mod), or replace it when `owner` is already active.
    pub fn set_script_overrides(
        &self,
        owner: &str,
        patches: &[ResourcePatchDefinition],
    ) -> Result<Vec<Tgi>, ModError> {
        validate_owner(owner)?;
        {
            let guard = self.read_inner();
            if guard.active.contains_key(owner) {
                drop(guard);
                return self.replace_script_overrides(owner, patches);
            }
        }
        let mut guard = self.write_inner();
        if guard.active.contains_key(owner) {
            let next_gen = next_generation(guard.generation)?;
            let affected = {
                let existing = guard.active.get_mut(owner).expect("checked above");
                let union = collect_sorted_targets([existing.script_overrides.as_slice(), patches]);
                existing.script_overrides = patches.to_vec();
                union
            };
            guard.generation = next_gen;
            guard.snapshot = Arc::new(build_snapshot(&guard.active, next_gen));
            return Ok(affected);
        }
        let sequence = guard.next_sequence;
        let next_gen = next_generation(guard.generation)?;
        let next_seq = next_sequence_number(guard.next_sequence)?;
        let affected = collect_sorted_targets([patches]);
        guard.active.insert(
            owner.to_string(),
            OwnedPatchSet {
                sequence,
                patches: Vec::new(),
                script_overrides: patches.to_vec(),
            },
        );
        guard.next_sequence = next_seq;
        guard.generation = next_gen;
        guard.snapshot = Arc::new(build_snapshot(&guard.active, next_gen));
        Ok(affected)
    }

    /// Clear only `owner`'s script override layer, preserving its declarative patches.
    pub fn clear_script_overrides(&self, owner: &str) -> Result<Vec<Tgi>, ModError> {
        validate_owner(owner)?;
        let mut guard = self.write_inner();
        let next_gen = next_generation(guard.generation)?;
        let affected = {
            let existing = guard.active.get_mut(owner).ok_or_else(|| {
                ModError::PatchValidation(format!("patch owner '{owner}' is not active"))
            })?;
            let affected = collect_sorted_targets([existing.script_overrides.as_slice()]);
            existing.script_overrides.clear();
            affected
        };
        guard.generation = next_gen;
        guard.snapshot = Arc::new(build_snapshot(&guard.active, next_gen));
        Ok(affected)
    }

    /// Borrow a copy of `owner`'s current script override layer.
    pub fn script_overrides_for_owner(&self, owner: &str) -> Vec<ResourcePatchDefinition> {
        self.read_inner()
            .active
            .get(owner)
            .map_or_else(Vec::new, |owned| owned.script_overrides.clone())
    }

    /// Obtain a shared handle to the latest committed [`PatchRegistrySnapshot`].
    pub fn current(&self) -> Arc<PatchRegistrySnapshot> {
        Arc::clone(&self.read_inner().snapshot)
    }

    /// Return `true` when `owner` is currently registered.
    pub fn is_active(&self, owner: &str) -> bool {
        self.read_inner().active.contains_key(owner)
    }

    /// Return the monotonic activation sequence assigned to an active `owner`, if registered.
    ///
    /// Snapshot patch lists sort by `(sequence, owner)`, so later-enabled owners always win
    /// conflicts; callers resolving parallel per-owner state use the same ordering key.
    pub fn owner_sequence(&self, owner: &str) -> Option<u64> {
        self.read_inner()
            .active
            .get(owner)
            .map(|owned| owned.sequence)
    }

    /// Return the current committed registry generation.
    pub fn generation(&self) -> u64 {
        self.read_inner().generation
    }
}

/// Reject empty patch owner identifiers.
fn validate_owner(owner: &str) -> Result<(), ModError> {
    if owner.is_empty() {
        Err(ModError::PatchValidation(
            "patch owner must not be empty".into(),
        ))
    } else {
        Ok(())
    }
}

/// Advance a registry/generation counter with overflow detection.
fn next_generation(generation: u64) -> Result<u64, ModError> {
    generation
        .checked_add(1)
        .ok_or_else(|| ModError::PatchValidation("patch generation exhausted".into()))
}

/// Advance an activation sequence counter with overflow detection.
fn next_sequence_number(sequence: u64) -> Result<u64, ModError> {
    sequence
        .checked_add(1)
        .ok_or_else(|| ModError::PatchValidation("patch sequence exhausted".into()))
}

/// Collect canonical sorted target TGIs from one or more patch slice groups.
fn collect_sorted_targets<'a>(
    slices: impl IntoIterator<Item = &'a [ResourcePatchDefinition]>,
) -> Vec<Tgi> {
    let mut set = HashSet::new();
    for slice in slices {
        for patch in slice {
            set.insert(patch.target);
        }
    }
    let mut out: Vec<Tgi> = set.into_iter().collect();
    out.sort_by_key(|&t| tgi_key(t));
    out
}

/// Build an immutable snapshot merging each owner's declarative layer followed by its script layer.
fn build_snapshot(
    active: &HashMap<String, OwnedPatchSet>,
    generation: u64,
) -> PatchRegistrySnapshot {
    let mut owners: Vec<(&String, &OwnedPatchSet)> = active.iter().collect();
    owners.sort_by(|left, right| {
        left.1
            .sequence
            .cmp(&right.1.sequence)
            .then_with(|| left.0.cmp(right.0))
    });

    let mut grouped: BTreeMap<(u32, u32, u32), (Tgi, Vec<RegisteredPatch>)> = BTreeMap::new();
    for (owner, owned) in owners {
        for patch in owned.patches.iter().chain(owned.script_overrides.iter()) {
            grouped
                .entry(tgi_key(patch.target))
                .or_insert_with(|| (patch.target, Vec::new()))
                .1
                .push(RegisteredPatch {
                    owner: owner.clone(),
                    patch: patch.clone(),
                    sequence: owned.sequence,
                });
        }
    }

    let mut patches_by_target = HashMap::with_capacity(grouped.len());
    let mut conflicts = Vec::new();
    for (_, (target, mut list)) in grouped {
        // Stable sort preserves declarative-before-script order for entries of the same owner.
        list.sort_by(|a, b| {
            a.sequence
                .cmp(&b.sequence)
                .then_with(|| a.owner.cmp(&b.owner))
        });
        let mut previous_owners: HashMap<u32, String> = HashMap::new();
        for reg in &list {
            for prop in &reg.patch.properties {
                if let Some(prev) = previous_owners.get(&prop.property_id)
                    && prev != &reg.owner
                {
                    conflicts.push(PatchConflict {
                        target,
                        property_id: prop.property_id,
                        previous_owner: prev.clone(),
                        winning_owner: reg.owner.clone(),
                    });
                }
                previous_owners.insert(prop.property_id, reg.owner.clone());
            }
        }
        patches_by_target.insert(target, list);
    }
    conflicts.sort_by_key(|c| (tgi_key(c.target), c.property_id));

    PatchRegistrySnapshot {
        generation,
        patches_by_target,
        conflicts,
    }
}
