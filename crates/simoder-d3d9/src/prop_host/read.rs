#![forbid(unsafe_code)]

//! Definition-scope PROP observation reads and resource inspection over vanilla files and the
//! active [`simoder_mods::PatchRegistry`] snapshot.

use simoder_core::{Tgi, tgi_key};
use simoder_formats::{
    PropApplyStatus, PropEntryInspection, PropObservation, PropResourceInspection, PropScope,
    PropValue, prop_type_kind_name, symbol_dictionary::find_property_by_id,
};
use simoder_scripting::ScriptError;

use super::{
    GlobalPropHost, TargetLiveStatus, effective_file_locked, load_flattened_locked, now_unix_ms,
    tgi_from_key,
};

impl GlobalPropHost {
    /// Return the cached per-target live status for `target`, if one was recorded.
    pub fn target_live_status(&self, target: Tgi) -> Option<TargetLiveStatus> {
        self.state
            .lock()
            .target_status
            .get(&tgi_key(target))
            .copied()
    }

    /// Return all recorded per-target live statuses ordered by canonical TGI key.
    pub fn status_snapshot(&self) -> Vec<(Tgi, TargetLiveStatus)> {
        self.state
            .lock()
            .target_status
            .iter()
            .map(|(&key, &status)| (tgi_from_key(key), status))
            .collect()
    }

    /// Read one typed observation for `target`/`property_id` layering active patches over vanilla.
    pub fn read_observation(
        &self,
        target: Tgi,
        property_id: u32,
        scope: &PropScope,
        _live: bool,
    ) -> Result<Option<PropObservation>, ScriptError> {
        if let PropScope::Instance { building_ref } = scope {
            return self.read_instance_observation(target, property_id, building_ref);
        }
        scope.validate().map_err(|err| {
            ScriptError::PropApiError(format!("UnsupportedScope: invalid PROP scope: {err}"))
        })?;
        let snapshot = self.patch_registry.current();
        let mut state = self.state.lock();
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
        if vanilla.is_none() && effective.is_none() {
            return Ok(None);
        }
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
        let observed_at_unix_ms = now_unix_ms();
        Ok(Some(PropObservation {
            value,
            vanilla,
            live: status == PropApplyStatus::LiveApplied,
            observed_at_unix_ms,
            generation: snapshot.generation(),
            instances: 1,
            status,
            scope: PropScope::Definition,
        }))
    }

    /// Inspect every sorted property entry of `target` after active patches are applied.
    pub fn inspect_target(
        &self,
        target: Tgi,
    ) -> Result<Option<PropResourceInspection>, ScriptError> {
        let snapshot = self.patch_registry.current();
        let mut state = self.state.lock();
        let vanilla_file = load_flattened_locked(&mut state, target);
        let effective_file = effective_file_locked(&snapshot, target, vanilla_file.clone())
            .map_err(ScriptError::PropApiError)?;
        let Some(file) = effective_file.or(vanilla_file) else {
            return Ok(None);
        };
        let mut properties: Vec<_> = file.values.iter().collect();
        properties.sort_by_key(|property| property.hash);
        let mut entries = Vec::with_capacity(properties.len());
        for property in properties {
            let Some(value) = PropValue::from_sc_property(property) else {
                continue;
            };
            entries.push(PropEntryInspection {
                hash: property.hash,
                symbol: find_property_by_id(property.hash).map(|entry| entry.symbol.to_string()),
                prop_type: prop_type_kind_name(property.prop_type).to_string(),
                is_array: value.is_array(),
                value,
            });
        }
        Ok(Some(PropResourceInspection { target, entries }))
    }
}
