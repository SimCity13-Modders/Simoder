//! Atomic persistent storage for ordered enabled mod IDs in `state.toon`.

use std::collections::HashSet;
use std::path::Path;

use serde::{Deserialize, Serialize};
use simoder_formats::{load_strict_toon, toon_to_string, write_atomic};

use crate::{config, types::*};

/// Strict TOON schema for `state.toon`, recording active mod IDs in activation order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PersistedEnabledState {
    /// Ordered list of active mod IDs (`enabled[N]: a,b`).
    pub enabled: Vec<String>,
}

/// Load and validate ordered enabled mod IDs from `state.toon`.
///
/// Returns an empty vector when `path` does not exist. Rejects symbolic links and reparse points via
/// [`simoder_formats::load_strict_toon`], malformed TOON syntax, unknown keys, invalid mod IDs via
/// [`is_valid_mod_id`], and duplicate entries.
pub fn load_enabled_state(path: &Path) -> Result<Vec<String>, ModError> {
    let Some(state) = load_strict_toon::<PersistedEnabledState>(path)? else {
        return Ok(Vec::new());
    };
    validate_enabled_list(&state.enabled)?;
    Ok(state.enabled)
}

/// Validate and atomically persist `enabled` mod IDs to `state.toon`.
///
/// Enforces [`config::MAX_ENABLED_STATE_IDS`], rejects invalid or duplicate IDs, and publishes through
/// [`simoder_formats::write_atomic`] (parent directories created, temp file fsynced, then persisted).
///
/// This is a whole-document replace; callers that mutate a single mod must use
/// [`merge_enabled_order`] first so entries written by another component are never dropped.
pub fn save_enabled_state(path: &Path, enabled: &[String]) -> Result<(), ModError> {
    if enabled.len() > config::MAX_ENABLED_STATE_IDS {
        return Err(ModError::ManifestValidation(format!(
            "enabled state exceeds maximum entry count ({})",
            config::MAX_ENABLED_STATE_IDS
        )));
    }
    validate_enabled_list(enabled)?;
    let mut encoded = toon_to_string(&PersistedEnabledState {
        enabled: enabled.to_vec(),
    })
    .map_err(|err| ModError::Format(err.into()))?;
    encoded.push('\n');
    write_atomic(path, encoded.as_bytes())?;
    Ok(())
}

/// Merge the persisted enabled list with in-memory intent and the candidate active order.
///
/// Ordering preserves `current` (the on-disk list, including entries written outside the manager),
/// then appends `enabled` and `retained` entries that are not already present, and finally drops
/// every entry named in `removed`. Duplicates are removed defensively; the result still goes through
/// [`save_enabled_state`] validation before it is written.
pub fn merge_enabled_order(
    current: &[String],
    enabled: &[String],
    retained: &[String],
    removed: &[String],
) -> Vec<String> {
    let mut merged = Vec::with_capacity(current.len() + enabled.len() + retained.len());
    for id in current.iter().chain(enabled).chain(retained) {
        if !merged.contains(id) {
            merged.push(id.clone());
        }
    }
    merged.retain(|id| !removed.contains(id));
    merged
}

fn validate_enabled_list(enabled: &[String]) -> Result<(), ModError> {
    let mut seen = HashSet::with_capacity(enabled.len());
    for id in enabled {
        if !is_valid_mod_id(id) {
            return Err(ModError::InvalidModId(id.clone()));
        }
        if !seen.insert(id.as_str()) {
            return Err(ModError::ManifestValidation(format!(
                "state.toon contains duplicate mod ID '{id}'"
            )));
        }
    }
    Ok(())
}
