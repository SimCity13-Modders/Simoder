#![forbid(unsafe_code)]

//! Bounded run catalogue of observed SM3 programs and their advisory metadata.
//!
//! The catalogue records facts of the current process run (never persisted): both input and
//! baseline content identities, embedded marker hints, advisory roles, creation count and the
//! active/failed override state. It is the authoritative source for pack authoring (SHA-256, stage
//! and bytes) and is exposed through the host renderer tools and status snapshot.

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::{Value, json};

use super::limits::limits;
use super::program::{ProgramKey, ProgramSnapshot, Stage};

/// Active or failed override recorded against one observed program.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OverrideStatus {
    /// Pack that supplied the override.
    pub(crate) pack_id: String,
    /// Target SHA-256 that matched this program.
    pub(crate) target_sha256: String,
    /// Match mode (`baseline` or `input`).
    pub(crate) match_mode: &'static str,
    /// Payload kind (`hlsl`).
    pub(crate) kind: &'static str,
    /// `active` or `failed`.
    pub(crate) status: &'static str,
    /// Failure reason when `status = failed`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) error: Option<String>,
}

/// One observed program in the run catalogue.
#[derive(Debug, Clone)]
pub(crate) struct ProgramEntry {
    /// Baseline display id.
    pub(crate) id: String,
    /// Shader stage.
    pub(crate) stage: Stage,
    /// Baseline byte length.
    pub(crate) bytes: u32,
    /// Baseline SHA-256 lowercase hex.
    pub(crate) sha256: String,
    /// Baseline FNV-1a64 display digest.
    pub(crate) fnv1a64: u64,
    /// Input display id.
    pub(crate) input_id: String,
    /// Input SHA-256 lowercase hex.
    pub(crate) input_sha256: String,
    /// Input byte length.
    pub(crate) input_bytes: u32,
    /// Input FNV-1a64 display digest.
    pub(crate) input_fnv1a64: u64,
    /// Embedded DBUG/CTAB marker hints.
    pub(crate) markers: Vec<String>,
    /// Advisory role hints.
    pub(crate) roles: Vec<&'static str>,
    /// Number of times this baseline was created in the run.
    pub(crate) creation_count: u32,
    /// Present ordinal at first observation.
    pub(crate) first_present: u64,
    /// Whether the input stream was classified as the retail shadow-frustum VS.
    pub(crate) is_shadow: bool,
    /// Current or last override state.
    pub(crate) override_status: Option<OverrideStatus>,
}

impl ProgramEntry {
    /// Serialize one entry with an explicitly derived override status.
    pub(crate) fn to_json_with(&self, override_status: Option<OverrideStatus>) -> Value {
        json!({
            "id": self.id,
            "stage": self.stage.label(),
            "bytes": self.bytes,
            "sha256": self.sha256,
            "fnv1a64": format!("{:016x}", self.fnv1a64),
            "input": {
                "id": self.input_id,
                "bytes": self.input_bytes,
                "sha256": self.input_sha256,
                "fnv1a64": format!("{:016x}", self.input_fnv1a64),
            },
            "markers": self.markers,
            "roles": self.roles,
            "creationCount": self.creation_count,
            "firstPresent": self.first_present,
            "isShadow": self.is_shadow,
            "override": override_status,
        })
    }
}

/// Bounded insertion-ordered program catalogue.
#[derive(Debug, Default)]
pub(crate) struct Catalogue {
    entries: BTreeMap<ProgramKey, ProgramEntry>,
    order: Vec<ProgramKey>,
}

impl Catalogue {
    /// Create an empty catalogue.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Number of retained programs.
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the catalogue already holds an entry for `key`.
    pub(crate) fn contains(&self, key: &ProgramKey) -> bool {
        self.entries.contains_key(key)
    }

    /// Observe one creation, merging repeat creations of the same baseline identity.
    pub(crate) fn observe(
        &mut self,
        snapshot: &ProgramSnapshot,
        present_ordinal: u64,
        is_shadow: bool,
    ) -> bool {
        let key = snapshot.baseline;
        if let Some(entry) = self.entries.get_mut(&key) {
            entry.creation_count = entry.creation_count.saturating_add(1);
            entry.is_shadow |= is_shadow;
            return true;
        }
        if self.entries.len() >= limits().max_programs {
            return false;
        }
        let entry = ProgramEntry {
            id: snapshot.baseline_id.clone(),
            stage: snapshot.stage,
            bytes: snapshot.baseline.bytes,
            sha256: snapshot.baseline.sha256_hex(),
            fnv1a64: snapshot.baseline_fnv1a64,
            input_id: snapshot.input_id.clone(),
            input_sha256: snapshot.input.sha256_hex(),
            input_bytes: snapshot.input.bytes,
            input_fnv1a64: snapshot.input_fnv1a64,
            markers: snapshot.markers.clone(),
            roles: snapshot.roles.clone(),
            creation_count: 1,
            first_present: present_ordinal,
            is_shadow,
            override_status: None,
        };
        self.order.push(key);
        self.entries.insert(key, entry);
        true
    }

    /// Access one entry by baseline key.
    pub(crate) fn entry_mut(&mut self, key: &ProgramKey) -> Option<&mut ProgramEntry> {
        self.entries.get_mut(key)
    }

    /// Serialize a bounded page with an external derivation of each override status.
    pub(crate) fn page_json_with(
        &self,
        offset: usize,
        limit: usize,
        status: impl Fn(&ProgramKey, &ProgramEntry) -> Option<OverrideStatus>,
    ) -> Value {
        let total = self.order.len();
        let limit = limit.min(limits().max_catalogue_page);
        let items: Vec<Value> = self
            .order
            .iter()
            .skip(offset)
            .take(limit)
            .filter_map(|key| self.entries.get(key).map(|entry| (key, entry)))
            .map(|(key, entry)| entry.to_json_with(status(key, entry)))
            .collect();
        json!({ "total": total, "offset": offset, "limit": limit, "programs": items })
    }

    /// Count active and failed overrides using an external derivation.
    pub(crate) fn override_counts(
        &self,
        status: impl Fn(&ProgramKey, &ProgramEntry) -> Option<OverrideStatus>,
    ) -> (usize, usize) {
        let mut active = 0usize;
        let mut failed = 0usize;
        for (key, entry) in &self.entries {
            match status(key, entry).as_ref().map(|status| status.status) {
                Some("active") => active += 1,
                Some("failed") => failed += 1,
                _ => {}
            }
        }
        (active, failed)
    }
}
