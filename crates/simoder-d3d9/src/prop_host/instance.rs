#![forbid(unsafe_code)]

//! Ephemeral per-instance PROP override store, data-driven bin-scale rules, and pure delta math.
//!
//! Instance overrides are never written into [`simoder_mods::PatchRegistry`] or DBPF overlays;
//! they live only for the current active city generation and are applied at runtime by the
//! verified `cEcoUnit::ApplyRule` detour in [`crate::prop_instance_hook`].

use std::collections::{BTreeMap, HashMap};

use simoder_core::{Tgi, tgi_key};
use simoder_formats::{
    BuildingRef, PropApplyStatus, PropObservation, PropScope, PropValue, PropertyFile,
};
use simoder_mods::{PatchRegistry, PatchRegistrySnapshot};
use simoder_scripting::{ScriptError, ScriptOverrideEntry};

use super::building_feed::BuildingFeedState;
use super::owner::PropOverrideKey;
use super::{GlobalPropHost, HostState, effective_file_locked, load_flattened_locked, now_unix_ms};

/// Property `kPropSCUnitMaintenanceCost` (`0x09AE19D7`).
pub const PROP_SC_UNIT_MAINTENANCE_COST: u32 = 0x09AE_19D7;
/// Property `kPropWaterProducer_Amount_Minimum` (`0x0CD9C693`).
pub const PROP_WATER_PRODUCER_AMOUNT_MINIMUM: u32 = 0x0CD9_C693;
/// Property `kPropWaterProducer_Amount_PerStep` (`0x0CD9C695`).
pub const PROP_WATER_PRODUCER_AMOUNT_PER_STEP: u32 = 0x0CD9_C695;
/// Local resource bin `kResourceIDExpensesFromMaintenance` (`0xFBF3E9D3`).
pub const RESOURCE_ID_EXPENSES_FROM_MAINTENANCE: u32 = 0xFBF3_E9D3;
/// Local resource bin `kResourceIDWaterMin` (`0x2B6A5AFE`).
pub const RESOURCE_ID_WATER_MIN: u32 = 0x2B6A_5AFE;
/// Local resource bin `kResourceIDWaterProduction` (`0xAB0FC75F`).
pub const RESOURCE_ID_WATER_PRODUCTION: u32 = 0xAB0F_C75F;

/// One data-driven mapping from a numeric PROP property ID to its local `unit+0x210` bin ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BinScaleRule {
    /// Verified numeric PROP property ID.
    pub property_id: u32,
    /// Local `cEcoResourceBins` resource bin ID.
    pub bin_id: u32,
}

/// Verified PROP-to-local-bin mapping table for per-instance runtime scaling.
pub const BIN_SCALE_RULES: [BinScaleRule; 3] = [
    BinScaleRule {
        property_id: PROP_SC_UNIT_MAINTENANCE_COST,
        bin_id: RESOURCE_ID_EXPENSES_FROM_MAINTENANCE,
    },
    BinScaleRule {
        property_id: PROP_WATER_PRODUCER_AMOUNT_MINIMUM,
        bin_id: RESOURCE_ID_WATER_MIN,
    },
    BinScaleRule {
        property_id: PROP_WATER_PRODUCER_AMOUNT_PER_STEP,
        bin_id: RESOURCE_ID_WATER_PRODUCTION,
    },
];

/// Return the bin-scale rule for `property_id`, if the property has a verified local bin seam.
pub fn bin_scale_rule(property_id: u32) -> Option<BinScaleRule> {
    BIN_SCALE_RULES
        .iter()
        .copied()
        .find(|rule| rule.property_id == property_id)
}

/// Compute the clamped `override_f32 / definition_f32` ratio, skipping invalid or zero denominators.
pub fn compute_scale_ratio(override_value: f32, definition_value: f32) -> Option<f64> {
    if !override_value.is_finite() || !definition_value.is_finite() || definition_value == 0.0 {
        return None;
    }
    let ratio = f64::from(override_value) / f64::from(definition_value);
    if !ratio.is_finite() {
        return None;
    }
    Some(ratio.clamp(0.0, 100.0))
}

/// Compute the in-place amount adjustment for one rule-produced positive bin delta.
///
/// `pre` is the bin amount before the original `ApplyRule` call, `post` is the amount after it,
/// `capacity` is the bin capacity (clamps the final amount when `> 0`), and `ratio` is
/// `override_f32 / definition_f32`. Returns `Some(adjustment)` added to `mAmount`, or `None` when
/// the rule produced no positive delta or the adjustment rounds to zero.
pub fn compute_bin_scale_delta(pre: i32, post: i32, capacity: i32, ratio: f64) -> Option<i32> {
    if !ratio.is_finite() || capacity < 0 {
        return None;
    }
    let ratio = ratio.clamp(0.0, 100.0);
    let rule_delta = i64::from(post) - i64::from(pre);
    if rule_delta <= 0 {
        return None;
    }
    let scaled_delta = (rule_delta as f64 * ratio).round();
    if !scaled_delta.is_finite() {
        return None;
    }
    let mut final_amount = i64::from(pre) + scaled_delta as i64;
    if capacity > 0 {
        final_amount = final_amount.min(i64::from(capacity));
    }
    let adjustment = final_amount - i64::from(post);
    if adjustment == 0 {
        return None;
    }
    i32::try_from(adjustment).ok()
}

/// One active instance bin-scale entry synced into the fixed-size `ApplyRule` detour table.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ActiveInstanceBinScale {
    /// Placed unit UID (`cEcoUnit::mUID`).
    pub uid: u32,
    /// Placed unit runtime ID (`cEcoUnit::mID`).
    pub unit_id: u32,
    /// Placed unit slot index.
    pub slot: u32,
    /// Target local `unit+0x210` resource bin ID.
    pub bin_id: u32,
    /// Clamped `override_f32 / definition_f32` ratio.
    pub ratio: f64,
    /// Source PROP property ID.
    pub property_id: u32,
    /// Canonical building reference identity.
    pub building_ref: BuildingRef,
}

/// Winning instance override resolved for one `(BuildingRef, property_id)` key.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ResolvedInstanceOverride {
    /// Later-enabled owner selected by `(PatchRegistry owner sequence, owner)`.
    pub owner: String,
    /// Building definition PROP TGI.
    pub target: Tgi,
    /// Overridden property ID.
    pub property_id: u32,
    /// Canonical building reference.
    pub building_ref: BuildingRef,
    /// Overridden validated value.
    pub value: PropValue,
}

/// Ephemeral per-instance override store with honest live-apply status and compiled hook scales.
#[derive(Debug, Default)]
pub(crate) struct InstanceOverrideStore {
    city_generation: u64,
    active: BTreeMap<(BuildingRef, u32), ResolvedInstanceOverride>,
    status: BTreeMap<(BuildingRef, u32), PropApplyStatus>,
    scales: Vec<ActiveInstanceBinScale>,
}

impl InstanceOverrideStore {
    /// Winning active override for `(building_ref, property_id)`, if any.
    pub(crate) fn active_override(
        &self,
        building_ref: &BuildingRef,
        property_id: u32,
    ) -> Option<&ResolvedInstanceOverride> {
        self.active.get(&(*building_ref, property_id))
    }

    /// Honest live status for `(building_ref, property_id)`.
    pub(crate) fn status_for(
        &self,
        building_ref: &BuildingRef,
        property_id: u32,
    ) -> Option<PropApplyStatus> {
        self.status.get(&(*building_ref, property_id)).copied()
    }

    /// Compiled active hook scale list.
    pub(crate) fn scales(&self) -> &[ActiveInstanceBinScale] {
        &self.scales
    }

    /// Replace resolved winners and compiled scales, preserving status for unchanged values.
    pub(crate) fn replace_resolved(
        &mut self,
        city_generation: u64,
        active: BTreeMap<(BuildingRef, u32), ResolvedInstanceOverride>,
        scales: Vec<ActiveInstanceBinScale>,
    ) {
        let mut status = BTreeMap::new();
        for (key, entry) in &active {
            let preserved = self.active.get(key).and_then(|previous| {
                (previous.value.same_bits(&entry.value) && previous.target == entry.target)
                    .then(|| self.status.get(key).copied())
                    .flatten()
            });
            status.insert(*key, preserved.unwrap_or(PropApplyStatus::LivePending));
        }
        self.city_generation = city_generation;
        self.active = active;
        self.status = status;
        self.scales = scales;
    }

    /// Promote active `(BuildingRef, property_id)` keys observed by the native detour.
    pub(crate) fn promote_observations(
        &mut self,
        observations: impl IntoIterator<Item = (BuildingRef, u32)>,
    ) -> bool {
        let mut changed = false;
        for (building_ref, property_id) in observations {
            let key = (building_ref, property_id);
            if self.active.contains_key(&key)
                && self.status.get(&key) != Some(&PropApplyStatus::LiveApplied)
            {
                self.status.insert(key, PropApplyStatus::LiveApplied);
                changed = true;
            }
        }
        changed
    }
}

/// Resolve winning instance overrides from every owner's reduced override map.
///
/// Entries whose building reference is no longer present in `feed` or whose target mismatches the
/// live building definition are excluded. Later-enabled owners (by `PatchRegistry` activation
/// sequence, then owner name) win conflicts deterministically.
pub(crate) fn resolve_instance_winners(
    owners: &BTreeMap<String, BTreeMap<PropOverrideKey, ScriptOverrideEntry>>,
    feed: &BuildingFeedState,
    registry: &PatchRegistry,
) -> BTreeMap<(BuildingRef, u32), ResolvedInstanceOverride> {
    let mut ordered: Vec<(&String, u64)> = owners
        .keys()
        .map(|owner| (owner, registry.owner_sequence(owner).unwrap_or(u64::MAX)))
        .collect();
    ordered.sort_by(|left, right| left.1.cmp(&right.1).then_with(|| left.0.cmp(right.0)));
    let mut active: BTreeMap<(BuildingRef, u32), ResolvedInstanceOverride> = BTreeMap::new();
    for (owner, _) in ordered {
        let Some(entries) = owners.get(owner) else {
            continue;
        };
        for entry in entries.values() {
            let simoder_formats::PropScope::Instance { building_ref } = &entry.scope else {
                continue;
            };
            let Ok((parsed, snapshot)) = feed.validate_instance(building_ref, entry.target) else {
                continue;
            };
            if snapshot.uid != parsed.uid {
                continue;
            }
            active.insert(
                (parsed, entry.property_id),
                ResolvedInstanceOverride {
                    owner: owner.clone(),
                    target: entry.target,
                    property_id: entry.property_id,
                    building_ref: parsed,
                    value: entry.value.clone(),
                },
            );
        }
    }
    active
}

/// Compile active instance overrides into the bin-scale list for the detour table.
/// The list is unbounded by count; the detour iterates the published dynamic table.
pub(crate) fn compile_active_scales(
    active: &BTreeMap<(BuildingRef, u32), ResolvedInstanceOverride>,
    feed: &BuildingFeedState,
    mut definition_float: impl FnMut(Tgi, u32) -> Option<f32>,
) -> Vec<ActiveInstanceBinScale> {
    let mut scales = Vec::new();
    for ((building_ref, property_id), entry) in active {
        let Some(rule) = bin_scale_rule(*property_id) else {
            continue;
        };
        let Some(snapshot) = feed.snapshot_for(building_ref) else {
            continue;
        };
        let Some(override_float) = override_float(&entry.value) else {
            continue;
        };
        let Some(definition_value) = definition_float(entry.target, *property_id) else {
            continue;
        };
        let Some(ratio) = compute_scale_ratio(override_float, definition_value) else {
            continue;
        };
        scales.push(ActiveInstanceBinScale {
            uid: building_ref.uid,
            unit_id: snapshot.unit_id,
            slot: building_ref.slot,
            bin_id: rule.bin_id,
            ratio,
            property_id: *property_id,
            building_ref: *building_ref,
        });
    }
    scales
}

/// Extract a scalar finite float value from one override.
fn override_float(value: &PropValue) -> Option<f32> {
    match value {
        PropValue::Scalar(simoder_formats::Value::Float(value)) if value.is_finite() => {
            Some(*value)
        }
        _ => None,
    }
}

impl GlobalPropHost {
    /// Resolve one `scope = "instance"` observation from the ephemeral instance store layered
    /// over the effective definition value.
    pub(crate) fn read_instance_observation(
        &self,
        target: Tgi,
        property_id: u32,
        building_ref: &str,
    ) -> Result<Option<PropObservation>, ScriptError> {
        let snapshot = self.patch_registry.current();
        let mut state = self.state.lock();
        let parsed = {
            let (parsed, _) = state
                .building_feed
                .validate_instance(building_ref, target)
                .map_err(ScriptError::PropApiError)?;
            parsed
        };
        let vanilla_file = load_flattened_locked(&mut state, target);
        let effective_file = effective_file_locked(&snapshot, target, vanilla_file.clone())
            .map_err(ScriptError::PropApiError)?;
        let vanilla = vanilla_file
            .as_ref()
            .and_then(|file| file.get(property_id))
            .and_then(PropValue::from_sc_property);
        let effective = effective_file
            .as_ref()
            .and_then(|file| file.get(property_id))
            .and_then(PropValue::from_sc_property);
        let override_entry = state
            .instance_store
            .active_override(&parsed, property_id)
            .cloned();
        if override_entry.is_none() && vanilla.is_none() && effective.is_none() {
            return Ok(None);
        }
        let (value, status) = if let Some(entry) = override_entry {
            let status = state
                .instance_store
                .status_for(&parsed, property_id)
                .unwrap_or(PropApplyStatus::LivePending);
            (entry.value, status)
        } else {
            let value = effective
                .clone()
                .or_else(|| vanilla.clone())
                .ok_or_else(|| {
                    ScriptError::PropApiError("PROP property value is unavailable".into())
                })?;
            let status = state.target_status.get(&tgi_key(target)).map_or_else(
                || {
                    if snapshot.find(target).is_some() {
                        PropApplyStatus::LivePending
                    } else {
                        PropApplyStatus::Active
                    }
                },
                |entry| entry.status,
            );
            (value, status)
        };
        let observed_at_unix_ms = now_unix_ms();
        Ok(Some(PropObservation {
            value,
            vanilla,
            live: status == PropApplyStatus::LiveApplied,
            observed_at_unix_ms,
            generation: snapshot.generation(),
            instances: 1,
            status,
            scope: PropScope::Instance {
                building_ref: parsed.canonical(),
            },
        }))
    }
}

/// Purge stale instance entries, resolve winners, compile hook scales, and promote observations.
pub(crate) fn refresh_instance_state_locked(host: &GlobalPropHost, state: &mut HostState) {
    {
        let HostState {
            owner_overrides,
            building_feed,
            ..
        } = state;
        for entries in owner_overrides.values_mut() {
            entries.retain(|_, entry| {
                let PropScope::Instance { building_ref } = &entry.scope else {
                    return true;
                };
                let Ok(parsed) = BuildingRef::parse(building_ref) else {
                    return false;
                };
                building_feed.contains_ref(&parsed)
                    && building_feed
                        .snapshot_for(&parsed)
                        .is_some_and(|snapshot| snapshot.target == entry.target)
            });
        }
        owner_overrides.retain(|_, entries| !entries.is_empty());
    }
    let snapshot = host.patch_registry.current();
    let active = resolve_instance_winners(
        &state.owner_overrides,
        &state.building_feed,
        &host.patch_registry,
    );
    let mut definition_values: HashMap<(Tgi, u32), f32> = HashMap::new();
    for ((_, property_id), entry) in &active {
        if bin_scale_rule(*property_id).is_none() {
            continue;
        }
        let key = (entry.target, *property_id);
        if definition_values.contains_key(&key) {
            continue;
        }
        if let Some(value) = definition_float_locked(state, &snapshot, entry.target, *property_id) {
            definition_values.insert(key, value);
        }
    }
    let scales = {
        let feed = &state.building_feed;
        compile_active_scales(&active, feed, |target, property_id| {
            definition_values.get(&(target, property_id)).copied()
        })
    };
    let generation = state.building_feed.city_generation();
    let previous_scales = state.instance_store.scales().to_vec();
    state
        .instance_store
        .replace_resolved(generation, active, scales.clone());
    if previous_scales != scales {
        crate::prop_instance_hook::sync_active_instance_scales(&scales);
    }
    state.instance_dirty = false;
    state.instance_registry_generation = snapshot.generation();
}

/// Read the effective definition float for `(target, property_id)` for scale-ratio computation.
fn definition_float_locked(
    state: &mut HostState,
    snapshot: &PatchRegistrySnapshot,
    target: Tgi,
    property_id: u32,
) -> Option<f32> {
    let vanilla = load_flattened_locked(state, target);
    let effective = effective_file_locked(snapshot, target, vanilla)
        .ok()
        .flatten()?;
    scalar_float(&effective, property_id)
}

/// Extract one scalar finite float from `file` at `property_id`.
fn scalar_float(file: &PropertyFile, property_id: u32) -> Option<f32> {
    match PropValue::from_sc_property(file.get(property_id)?)? {
        PropValue::Scalar(simoder_formats::Value::Float(value)) if value.is_finite() => Some(value),
        _ => None,
    }
}
