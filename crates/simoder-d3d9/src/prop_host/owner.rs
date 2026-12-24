#![forbid(unsafe_code)]

//! Owner-scoped script override state, deterministic conversion into declarative PROP patch
//! definitions, transactional HotReload replace/rollback, and registry synchronization.

use std::collections::BTreeMap;

use simoder_core::{Tgi, tgi_key};
use simoder_formats::{PropApplyStatus, PropScope};
use simoder_mods::{
    PatchOperation, PatchRegistry, PropertyPatch, PropertySymbolOrigin, PropertyValueType,
    ResourcePatchDefinition,
};
use simoder_scripting::{
    PropCommandAction, ScriptError, ScriptOverrideEntry, ScriptPatchCommand, reduce_script_patches,
};

use super::instance::refresh_instance_state_locked;
use super::{GlobalPropHost, HostState, TargetLiveStatus, now_unix_ms};

/// Deterministic map key `(target TGI key, property_id, scope)` for one owner's overrides.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct PropOverrideKey {
    /// Canonical `(type_id, group, instance)` target sort key.
    pub target_key: (u32, u32, u32),
    /// 32-bit FNV-1 property identifier hash.
    pub property_id: u32,
    /// Addressed property scope (`Definition` or canonical `Instance` building reference).
    pub scope: PropScope,
}

impl PropOverrideKey {
    /// Build the deterministic override key for one reduced script override entry.
    fn for_entry(entry: &ScriptOverrideEntry) -> Self {
        Self {
            target_key: tgi_key(entry.target),
            property_id: entry.property_id,
            scope: entry.scope.clone(),
        }
    }
}

/// Rollback snapshot of one owner's reduced script override map.
#[derive(Debug, Clone, PartialEq)]
pub struct OwnerOverrideSnapshot {
    /// Mod owner captured by the snapshot.
    pub owner: String,
    /// Reduced override map at snapshot time.
    pub entries: BTreeMap<PropOverrideKey, ScriptOverrideEntry>,
}

impl GlobalPropHost {
    /// Reduce `commands` against `owner`'s current overrides and commit the result.
    ///
    /// The registry generation advances only when the reduced owner layer actually changes; a
    /// repeated write with identical bits is a no-op preserving `PROP-B07` semantics.
    pub fn commit_script_commands(
        &self,
        owner: &str,
        commands: &[ScriptPatchCommand],
    ) -> Result<Vec<Tgi>, ScriptError> {
        validate_owner(owner)?;
        let mut state = self.state.lock();
        validate_instance_commands_locked(&state, commands)?;
        let previous: Vec<ScriptOverrideEntry> = state
            .owner_overrides
            .get(owner)
            .map(|entries| entries.values().cloned().collect())
            .unwrap_or_default();
        let reduced = reduce_script_patches(&previous, commands)?;
        let new_map = map_from_reduced(reduced);
        commit_map_locked(self, &mut state, owner, new_map)
    }

    /// Atomically replace `owner`'s script overrides from an empty base (HotReload commit).
    ///
    /// Validation/reduction failures return `Err` without touching the owner's existing overrides
    /// or [`PatchRegistry`] state.
    pub fn replace_owner_script_commands(
        &self,
        owner: &str,
        commands: &[ScriptPatchCommand],
    ) -> Result<Vec<Tgi>, ScriptError> {
        validate_owner(owner)?;
        let mut state = self.state.lock();
        validate_instance_commands_locked(&state, commands)?;
        let reduced = reduce_script_patches(&[], commands)?;
        let new_map = map_from_reduced(reduced);
        commit_map_locked(self, &mut state, owner, new_map)
    }

    /// Remove all script overrides owned by `owner`, ignoring an inactive registry owner cleanly.
    pub fn clear_owner_script_overrides(&self, owner: &str) -> Vec<Tgi> {
        if owner.is_empty() {
            return Vec::new();
        }
        let mut state = self.state.lock();
        let previous = state.owner_overrides.remove(owner);
        let previous_targets = previous
            .as_ref()
            .map(sorted_targets_from_map)
            .unwrap_or_default();
        let sync = sync_registry_owner(&self.patch_registry, owner, &[]);
        state.instance_dirty = true;
        refresh_instance_state_locked(self, &mut state);
        match sync {
            Ok(Some(affected)) => {
                let generation = self.patch_registry.generation();
                mark_targets_pending_locked(&mut state, &affected, generation);
                affected
            }
            Ok(None) => previous_targets,
            Err(_) => previous_targets,
        }
    }

    /// Snapshot `owner`'s current reduced script override map for transactional rollback.
    pub fn snapshot_owner_overrides(&self, owner: &str) -> OwnerOverrideSnapshot {
        let entries = self
            .state
            .lock()
            .owner_overrides
            .get(owner)
            .cloned()
            .unwrap_or_default();
        OwnerOverrideSnapshot {
            owner: owner.to_string(),
            entries,
        }
    }

    /// Restore a previously captured owner override snapshot into both state and registry.
    pub fn restore_owner_overrides(
        &self,
        owner: &str,
        snapshot: OwnerOverrideSnapshot,
    ) -> Result<Vec<Tgi>, String> {
        validate_owner(owner).map_err(|error| error.to_string())?;
        if snapshot.owner != owner {
            return Err(format!(
                "PROP override snapshot owner '{}' does not match '{owner}'",
                snapshot.owner
            ));
        }
        let mut state = self.state.lock();
        commit_map_locked(self, &mut state, owner, snapshot.entries)
            .map_err(|error| error.to_string())
    }
}

/// Reject empty owner identifiers with the shared scripting configuration error.
fn validate_owner(owner: &str) -> Result<(), ScriptError> {
    if owner.is_empty() {
        Err(ScriptError::InvalidConfig(
            "PROP patch owner must not be empty".into(),
        ))
    } else {
        Ok(())
    }
}

/// Validate every instance-scoped `Set` command against the live building feed before mutation.
fn validate_instance_commands_locked(
    state: &HostState,
    commands: &[ScriptPatchCommand],
) -> Result<(), ScriptError> {
    for command in commands {
        let PropCommandAction::Set {
            scope: PropScope::Instance { building_ref },
            ..
        } = &command.action
        else {
            continue;
        };
        state
            .building_feed
            .validate_instance(building_ref, command.target)
            .map_err(ScriptError::PropApiError)?;
    }
    Ok(())
}

/// Convert reduced script entries into a deterministically keyed override map.
fn map_from_reduced(
    reduced: Vec<ScriptOverrideEntry>,
) -> BTreeMap<PropOverrideKey, ScriptOverrideEntry> {
    reduced
        .into_iter()
        .map(|entry| (PropOverrideKey::for_entry(&entry), entry))
        .collect()
}

/// Convert one owner's reduced definition-scope script overrides into patch definitions.
fn definitions_from_map(
    entries: &BTreeMap<PropOverrideKey, ScriptOverrideEntry>,
) -> Vec<ResourcePatchDefinition> {
    let mut grouped: BTreeMap<(u32, u32, u32), (Tgi, Vec<PropertyPatch>)> = BTreeMap::new();
    for entry in entries.values() {
        if !entry.scope.is_definition() {
            continue;
        }
        let patch = PropertyPatch {
            property_id: entry.property_id,
            value_type: PropertyValueType::from_prop_type(entry.value.prop_type()),
            operation: PatchOperation::Set,
            value: entry.value.clone(),
            symbol_origin: entry
                .symbol_origin
                .as_ref()
                .map(|alias| PropertySymbolOrigin {
                    name: alias.name.clone(),
                    source: alias.source.clone(),
                    description: None,
                    unit: None,
                    origin: None,
                }),
        };
        grouped
            .entry(tgi_key(entry.target))
            .or_insert_with(|| (entry.target, Vec::new()))
            .1
            .push(patch);
    }
    grouped
        .into_values()
        .map(|(target, properties)| ResourcePatchDefinition {
            target,
            symbol: None,
            properties,
        })
        .collect()
}

/// Synchronize one owner's script override layer with [`PatchRegistry`] without needless bumps.
///
/// Returns `Some(affected_targets)` only when the registry generation advanced.
fn sync_registry_owner(
    registry: &PatchRegistry,
    owner: &str,
    defs: &[ResourcePatchDefinition],
) -> Result<Option<Vec<Tgi>>, ScriptError> {
    let current = registry.script_overrides_for_owner(owner);
    if defs.is_empty() {
        if current.is_empty() {
            return Ok(None);
        }
        let affected = registry
            .clear_script_overrides(owner)
            .map_err(|error| ScriptError::PropApiError(error.to_string()))?;
        return Ok(Some(affected));
    }
    if registry.is_active(owner) && current == defs {
        return Ok(None);
    }
    let affected = registry
        .set_script_overrides(owner, defs)
        .map_err(|error| ScriptError::PropApiError(error.to_string()))?;
    Ok(Some(affected))
}

/// Commit one reduced owner map into state and registry, marking affected targets pending.
///
/// Both definition and ephemeral instance entries are replaced atomically; an instance-only
/// owner is reserved in [`PatchRegistry`] so its activation sequence matches definition owners.
fn commit_map_locked(
    host: &GlobalPropHost,
    state: &mut HostState,
    owner: &str,
    new_map: BTreeMap<PropOverrideKey, ScriptOverrideEntry>,
) -> Result<Vec<Tgi>, ScriptError> {
    let defs = definitions_from_map(&new_map);
    let has_instance = new_map
        .values()
        .any(|entry| matches!(entry.scope, PropScope::Instance { .. }));
    let mut sync = sync_registry_owner(&host.patch_registry, owner, &defs)?;
    if sync.is_none() && has_instance && !host.patch_registry.is_active(owner) {
        let affected = host
            .patch_registry
            .set_script_overrides(owner, &[])
            .map_err(|error| ScriptError::PropApiError(error.to_string()))?;
        sync = Some(affected);
    }
    if new_map.is_empty() {
        state.owner_overrides.remove(owner);
    } else {
        state
            .owner_overrides
            .insert(owner.to_string(), new_map.clone());
    }
    state.instance_dirty = true;
    refresh_instance_state_locked(host, state);
    match sync {
        Some(affected) => {
            let generation = host.patch_registry.generation();
            mark_targets_pending_locked(state, &affected, generation);
            if affected.is_empty() {
                Ok(sorted_targets_from_map(&new_map))
            } else {
                Ok(affected)
            }
        }
        None => Ok(sorted_targets_from_map(&new_map)),
    }
}

/// Mark every affected target [`PropApplyStatus::LivePending`] at `generation`.
fn mark_targets_pending_locked(state: &mut HostState, targets: &[Tgi], generation: u64) {
    let observed_at_unix_ms = now_unix_ms();
    for &target in targets {
        state.target_status.insert(
            tgi_key(target),
            TargetLiveStatus {
                generation,
                status: PropApplyStatus::LivePending,
                dispatched_generation: None,
                observed_at_unix_ms,
            },
        );
    }
}

/// Return the deduplicated target TGIs referenced by `map`, ordered by canonical TGI key.
fn sorted_targets_from_map(map: &BTreeMap<PropOverrideKey, ScriptOverrideEntry>) -> Vec<Tgi> {
    let mut targets: BTreeMap<(u32, u32, u32), Tgi> = BTreeMap::new();
    for entry in map.values() {
        targets.entry(tgi_key(entry.target)).or_insert(entry.target);
    }
    targets.into_values().collect()
}
