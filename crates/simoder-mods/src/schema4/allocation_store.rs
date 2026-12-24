#![forbid(unsafe_code)]

//! Persistent allocation-state codec.
//!
//! [`AllocationState`] carries persisted pins for city identities (`"<region>/<city>"` →
//! environment group, city uid, box slot). Region-list slots remain owned by the
//! `region_slots.toon` sidecar (`AllocationState::region_slots` is **not** persisted here; the
//! document drops it and a loaded document yields an empty `region_slots` map for the sidecar
//! owner to fill).
//!
//! The document is strict TOON (`schema = "simoder.schema4.allocation-state.v1"`):
//! - `#[serde(deny_unknown_fields)]` DTO — unknown top-level/field names are rejected;
//! - bounded by the strict document byte ceiling ([`simoder_formats::toon::TOON_MAX_FILE_BYTES`]) and
//!   each key is `"<region>/<city>"` with two safe identifiers (`[A-Za-z0-9._-]`, at most the
//!   shared field-length bound each); there is no fixed pin-count cap;
//! - deterministic order — `BTreeMap` maps serialize in sorted key order (byte-stable):
//! - persisted through the single owners [`simoder_formats::load_strict_toon`] (bounded read +
//!   symlink/reparse rejection + strict TOON) and [`simoder_formats::write_atomic`].

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use simoder_formats::{load_strict_toon, parse_toon_typed, toon_to_string, write_atomic};
use thiserror::Error;

use super::AllocationState;
use super::support::is_safe_identifier;

/// Schema identifier written into every allocation-state document.
pub const ALLOCATION_STATE_SCHEMA: &str = "simoder.schema4.allocation-state.v1";
/// Conventional file name for the persisted document.
pub const ALLOCATION_STATE_FILE_NAME: &str = "allocation-state.toon";
/// Strict persisted document for allocation pins.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AllocationStateDocument {
    /// Must equal [`ALLOCATION_STATE_SCHEMA`].
    pub schema: String,
    /// `"<region>/<city>"` → pinned environment group.
    #[serde(default)]
    pub environments: BTreeMap<String, u32>,
    /// `"<region>/<city>"` → pinned city uid.
    #[serde(default)]
    pub city_uids: BTreeMap<String, u32>,
    /// `"<region>/<city>"` → pinned box slot.
    #[serde(default)]
    pub box_slots: BTreeMap<String, u32>,
}

impl AllocationStateDocument {
    /// Build the persisted document from an allocation state (region slots are dropped; the
    /// `region_slots.toon` sidecar owns them).
    pub fn from_state(state: &AllocationState) -> Self {
        Self {
            schema: ALLOCATION_STATE_SCHEMA.to_string(),
            environments: state.environments.clone(),
            city_uids: state.city_uids.clone(),
            box_slots: state.box_slots.clone(),
        }
    }

    /// Validate the document and convert it into an [`AllocationState`] (empty `region_slots`).
    ///
    /// # Errors
    ///
    /// Returns [`AllocationStateError::Schema`] for a foreign schema id,
    /// [`AllocationStateError::InvalidPinKey`] for a key that is not `"<region>/<city>"` with safe
    /// identifiers. Pin count is bounded only by the strict TOON document byte ceiling, which
    /// [`parse_toon_typed`] enforces before this conversion.
    pub fn into_state(self) -> Result<AllocationState, AllocationStateError> {
        if self.schema != ALLOCATION_STATE_SCHEMA {
            return Err(AllocationStateError::Schema { found: self.schema });
        }
        for key in self
            .environments
            .keys()
            .chain(self.city_uids.keys())
            .chain(self.box_slots.keys())
        {
            validate_pin_key(key)?;
        }
        Ok(AllocationState {
            region_slots: BTreeMap::new(),
            environments: self.environments,
            city_uids: self.city_uids,
            box_slots: self.box_slots,
        })
    }
}

/// Why an allocation-state document was rejected (or could not be read/written).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AllocationStateError {
    /// Filesystem failure while reading or writing the document.
    #[error("allocation state i/o error: {0}")]
    Io(String),
    /// Strict TOON parse/serialize failure (including unknown fields and oversize documents).
    #[error("allocation state format error: {0}")]
    Format(String),
    /// The document names an unknown schema id.
    #[error("allocation state schema '{found}' is not '{ALLOCATION_STATE_SCHEMA}'")]
    Schema {
        /// Schema id found in the document.
        found: String,
    },
    /// A pin key is not `"<region>/<city>"` with safe identifiers.
    #[error("allocation pin key '{key}' must be '<region>/<city>' with safe identifiers")]
    InvalidPinKey {
        /// Offending key.
        key: String,
    },
}

/// Validate one `"<region>/<city>"` pin key.
fn validate_pin_key(key: &str) -> Result<(), AllocationStateError> {
    let invalid = || AllocationStateError::InvalidPinKey {
        key: key.to_string(),
    };
    let Some((region, city)) = key.split_once('/') else {
        return Err(invalid());
    };
    if city.contains('/') || !is_safe_identifier(region) || !is_safe_identifier(city) {
        return Err(invalid());
    }
    Ok(())
}

/// Encode an allocation state deterministically as strict TOON text (no region slots).
///
/// # Errors
///
/// Returns [`AllocationStateError`] when a pin key violates the document bounds, the serialized
/// document exceeds the strict TOON byte ceiling, or TOON serialization fails.
pub fn encode_allocation_state(state: &AllocationState) -> Result<String, AllocationStateError> {
    let document = AllocationStateDocument::from_state(state);
    document.clone().into_state()?;
    toon_to_string(&document).map_err(|error| AllocationStateError::Format(error.to_string()))
}

/// Decode strict TOON allocation-state text into an [`AllocationState`] (no region slots).
///
/// # Errors
///
/// Returns [`AllocationStateError`] for invalid or oversize TOON, unknown fields, a foreign
/// schema or an invalid pin key.
pub fn decode_allocation_state(text: &str) -> Result<AllocationState, AllocationStateError> {
    let document: AllocationStateDocument =
        parse_toon_typed(text).map_err(|error| AllocationStateError::Format(error.to_string()))?;
    document.into_state()
}

/// Load the persisted allocation state strictly (`None` when the file does not exist).
///
/// Symbolic links and reparse points are rejected, the read is bounded by the shared TOON limit,
/// and unknown fields are rejected by the DTO.
///
/// # Errors
///
/// Returns [`AllocationStateError`] for a refused read/parse or an invalid document.
pub fn load_allocation_state(path: &Path) -> Result<Option<AllocationState>, AllocationStateError> {
    let document: Option<AllocationStateDocument> =
        load_strict_toon(path).map_err(|error| AllocationStateError::Format(error.to_string()))?;
    match document {
        Some(document) => Ok(Some(document.into_state()?)),
        None => Ok(None),
    }
}

/// Persist an allocation state atomically as strict TOON (creates missing parent directories).
///
/// # Errors
///
/// Returns [`AllocationStateError`] when the document cannot be encoded or written.
pub fn write_allocation_state(
    path: &Path,
    state: &AllocationState,
) -> Result<(), AllocationStateError> {
    let text = encode_allocation_state(state)?;
    write_atomic(path, text.as_bytes()).map_err(|error| AllocationStateError::Io(error.to_string()))
}
