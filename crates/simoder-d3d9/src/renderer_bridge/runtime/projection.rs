#![forbid(unsafe_code)]

//! Host-tool JSON projections for the renderer bridge.
//!
//! Override status is derived at projection time from the currently active generation and the
//! failed-target set, so clearing/switching/reloading packs can never leave stale `active` or
//! `failed` override entries in `status` or `programs`.

use std::path::PathBuf;

use serde_json::{Value, json};

use super::super::catalogue::{OverrideStatus, ProgramEntry};
use super::super::pack::PackState;
use super::super::program::{MatchMode, ProgramKey};
use super::authorization::pack_root_authorized;
use super::core::BridgeCore;

impl BridgeCore {
    /// Derive the override status for one catalogue entry from current bridge state.
    fn effective_override_status(
        &self,
        key: &ProgramKey,
        entry: &ProgramEntry,
    ) -> Option<OverrideStatus> {
        let input_failed = self.failed.iter().any(|failed| {
            failed.stage == entry.stage
                && failed.bytes == entry.input_bytes
                && failed.sha256_hex() == entry.input_sha256
        });
        if self.failed.contains(key) || input_failed {
            let previous = entry
                .override_status
                .as_ref()
                .filter(|status| status.status == "failed");
            return Some(OverrideStatus {
                pack_id: previous.map_or_else(String::new, |status| status.pack_id.clone()),
                target_sha256: previous
                    .map_or_else(String::new, |status| status.target_sha256.clone()),
                match_mode: previous.map_or("baseline", |status| status.match_mode),
                kind: "hlsl",
                status: "failed",
                error: previous.and_then(|status| status.error.clone()),
            });
        }
        if let Some(active) = &self.active {
            for target in &active.compiled.targets {
                let (matches, observed_id) = match target.target.match_mode {
                    MatchMode::Baseline => (
                        target.target.stage == entry.stage
                            && target.target.sha256 == entry.sha256
                            && target.target.bytes == entry.bytes,
                        entry.id.as_str(),
                    ),
                    MatchMode::Input => (
                        target.target.stage == entry.stage
                            && target.target.sha256 == entry.input_sha256
                            && target.target.bytes == entry.input_bytes,
                        entry.input_id.as_str(),
                    ),
                };
                // Report `active` only when the tracked current handle actually represents this
                // target's compiled override; a target skipped by the ledger/baseline budget or
                // not yet created must not appear active.
                if matches
                    && target
                        .target
                        .id
                        .as_deref()
                        .is_none_or(|id| id == observed_id)
                    && self
                        .ledger
                        .current_is_override(key, &target.bytecode_sha256)
                {
                    return Some(OverrideStatus {
                        pack_id: active.id.clone(),
                        target_sha256: target.target.sha256.clone(),
                        match_mode: target.target.match_mode.label(),
                        kind: "hlsl",
                        status: "active",
                        error: None,
                    });
                }
            }
        }
        None
    }

    /// Status projection for the host tools and diagnostics.
    pub(crate) fn status_json(&self) -> Value {
        let loaded = self
            .packs
            .values()
            .filter(|record| record.loaded().is_some())
            .count();
        let rejected = self.packs.len().saturating_sub(loaded);
        let (active_overrides, failed_overrides) = self
            .catalogue
            .override_counts(|key, entry| self.effective_override_status(key, entry));
        let pending_action = self.pending.as_ref().map(|pending| pending.action);
        let pending_pack = self
            .pending
            .as_ref()
            .and_then(|pending| match &pending.target {
                super::core::PendingTarget::Active(pack) => Some(pack.id.as_str()),
                super::core::PendingTarget::Clear => None,
            });
        let pending_generation = self
            .pending
            .as_ref()
            .and_then(|pending| match &pending.target {
                super::core::PendingTarget::Active(pack) => Some(pack.generation),
                super::core::PendingTarget::Clear => None,
            });
        let pending_hot = self
            .pending
            .as_ref()
            .is_some_and(|pending| pending.origin == super::core::PendingOrigin::Hot);
        json!({
            "schema": 1,
            "bootstrapped": self.is_bootstrapped(),
            "activePack": self.active.as_ref().map(|active| active.id.as_str()),
            "activeOwner": self.active.as_ref().and_then(|active| active.owner.as_deref()),
            "generation": self.active.as_ref().map_or(0, |active| active.generation),
            "manifestSha256": self.active.as_ref().map(|active| active.manifest_sha256.as_str()),
            "overridesCompiled": self.active.as_ref().map_or(0, |active| active.compiled.targets.len()),
            "counters": {
                "creations": self.counters.creations,
                "overrides": self.counters.overrides,
                "targetMisses": self.counters.target_misses,
                "createFallbacks": self.counters.create_fallbacks,
                "reloads": self.counters.reloads,
                "refreshes": self.counters.refreshes,
                "swaps": self.counters.swaps,
                "hotReloads": self.counters.hot_reloads,
                "overrideSkips": self.counters.override_skips,
            },
            "packs": { "total": self.packs.len(), "loaded": loaded, "rejected": rejected },
            "programs": {
                "total": self.catalogue.len(),
                "activeOverrides": active_overrides,
                "failedOverrides": failed_overrides,
                "failedTargets": self.failed.len(),
            },
            "handles": self.ledger.len(),
            "handleDetails": self.ledger.to_json(),
            "pendingAction": pending_action,
            "pendingPack": pending_pack,
            "pendingGeneration": pending_generation,
            "pendingHot": pending_hot,
            "presentOrdinal": self.present_ordinal,
            "lastError": self.errors.back().cloned(),
        })
    }

    /// Pack list projection (no filesystem paths exposed).
    pub(crate) fn packs_json(&self) -> Value {
        let selected = self.active.as_ref().map(|active| active.id.as_str());
        let packs: Vec<Value> = self
            .packs
            .values()
            .map(|record| match &record.state {
                PackState::Loaded(pack) => json!({
                    "id": record.id,
                    "owner": record.owner,
                    "status": "loaded",
                    "selected": selected == Some(record.id.as_str()),
                    "name": pack.manifest.name,
                    "version": pack.manifest.version,
                    "manifestSha256": pack.manifest_sha256,
                    "overrides": pack.manifest.overrides.len(),
                    "bytes": pack.total_bytes,
                }),
                PackState::Rejected { reason } => json!({
                    "id": record.id,
                    "owner": record.owner,
                    "status": "rejected",
                    "selected": false,
                    "reason": reason,
                }),
            })
            .collect();
        json!({ "packs": packs })
    }

    /// Bounded program catalogue projection with derived override status.
    pub(crate) fn programs_json(&self, offset: usize, limit: usize) -> Value {
        let mut page = self.catalogue.page_json_with(offset, limit, |key, entry| {
            self.effective_override_status(key, entry)
        });
        page["activePack"] = json!(self.active.as_ref().map(|active| active.id.as_str()));
        page
    }

    /// Bounded recent-error projection.
    pub(crate) fn errors_json(&self) -> Value {
        json!({ "errors": self.errors.iter().cloned().collect::<Vec<_>>() })
    }

    /// Inspect one discovered pack without compiling or activating it.
    ///
    /// A mod scope (`owner = Some(mod_id)`) may inspect only its own authorized pack; the host
    /// scope (`None`) may inspect any discovered pack. Rejected packs return their status and
    /// sanitized reason instead of an error so callers can diagnose them.
    pub(crate) fn inspect_json(
        &self,
        owner: Option<&str>,
        pack_id: &str,
        live_mod_roots: &[(String, PathBuf)],
    ) -> Result<Value, String> {
        if self.paths.is_none() {
            return Err("renderer bridge is not bootstrapped".into());
        }
        let Some(record) = self.packs.get(pack_id) else {
            return Err(format!("unknown shader pack '{pack_id}'"));
        };
        if let Some(owner) = owner {
            if record.owner.as_deref() != Some(owner) {
                return Err(format!("pack '{pack_id}' is not owned by mod '{owner}'"));
            }
            if !pack_root_authorized(record.owner.as_deref(), &record.root, live_mod_roots) {
                return Err(format!(
                    "pack '{pack_id}' is not authorized: owning mod is not enabled with renderer.shader"
                ));
            }
        }
        let selected = self
            .active
            .as_ref()
            .is_some_and(|active| active.id == pack_id);
        match &record.state {
            PackState::Loaded(pack) => {
                let targets: Vec<Value> = pack
                    .manifest
                    .overrides
                    .iter()
                    .map(|entry| {
                        json!({
                            "stage": entry.target.stage.label(),
                            "match": entry.target.match_mode.label(),
                            "sha256": entry.target.sha256,
                            "bytes": entry.target.bytes,
                            "role": entry.target.role,
                            "id": entry.target.id,
                            "source": entry.payload.source,
                            "entry": entry.payload.entry,
                            "payloadSha256": entry.payload.sha256,
                        })
                    })
                    .collect();
                Ok(json!({
                    "pack": pack.id,
                    "owner": record.owner,
                    "status": "loaded",
                    "selected": selected,
                    "name": pack.manifest.name,
                    "version": pack.manifest.version,
                    "manifestSha256": pack.manifest_sha256,
                    "bytes": pack.total_bytes,
                    "payloadBytes": pack.payload_bytes,
                    "targets": targets,
                }))
            }
            PackState::Rejected { reason } => Ok(json!({
                "pack": record.id,
                "owner": record.owner,
                "status": "rejected",
                "selected": false,
                "reason": reason,
            })),
        }
    }
}
