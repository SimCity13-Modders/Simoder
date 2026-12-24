#![forbid(unsafe_code)]

//! Present-boundary swap transition, commit gating and live authorization reconciliation.
//!
//! This module owns the transition state machine kept separate from state/observation: a failed
//! Clear fails closed (drops the active generation immediately and remains pending for retry),
//! automatic hot-reload/authorization commits defer to manual pending work and changed active
//! generations, and reconciliation revokes unauthorized packs immediately.

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::Value;
use simoder_core::LogLevel;

use super::super::emit_bridge_log;
use super::super::pack::{PackRecord, PackState};
use super::super::swap;
use super::super::swap::ShaderHandleOps;
use super::core::{
    ActivePack, ActiveToken, BridgeCore, PendingGeneration, PendingOrigin, PendingTarget,
};
use super::plan::ExecutedPlan;

impl BridgeCore {
    /// Apply the pending generation at the Present boundary (increments the present ordinal).
    #[cfg(test)]
    pub(crate) fn on_present_before_with(&mut self, device: usize, ops: &mut dyn ShaderHandleOps) {
        let ordinal = self.present_ordinal.saturating_add(1);
        self.on_present_before_at(ordinal, device, ops);
    }

    /// Apply the pending generation at Present with the lock-free global ordinal.
    pub(crate) fn on_present_before_at(
        &mut self,
        ordinal: u64,
        device: usize,
        ops: &mut dyn ShaderHandleOps,
    ) {
        self.on_present_at(ordinal, device, ops);
    }

    fn on_present_at(&mut self, ordinal: u64, device: usize, ops: &mut dyn ShaderHandleOps) {
        self.present_ordinal = self.present_ordinal.max(ordinal);
        let Some(pending) = self.pending.take() else {
            super::global::set_pending_flag(false);
            return;
        };
        let action = pending.action;
        let origin = pending.origin;
        let (clear, active_pack, target_generation) = match &pending.target {
            PendingTarget::Clear => (true, None, None),
            PendingTarget::Active(pack) => {
                (false, Some(pack.clone()), Some(Arc::clone(&pack.compiled)))
            }
        };
        let plan = match swap::plan_swap(&self.ledger, target_generation.as_deref(), clear) {
            Ok(plan) => plan,
            Err(error) => {
                self.fail_pending_swap(pending, action, &error);
                return;
            }
        };
        let (applied, aliases) = match swap::execute_swap(device, ops, &self.ledger, &plan) {
            Ok(result) => result,
            Err(error) => {
                self.fail_pending_swap(pending, action, &error);
                return;
            }
        };
        for change in &applied {
            if !self.ledger.record_bridge_owned(
                change.key,
                change.handle,
                change.origin,
                change.bytecode_sha256.clone(),
            ) {
                emit_bridge_log(
                    LogLevel::Warning,
                    &format!(
                        "BRIDGE warning swap-ledger-record-failed key={:?}",
                        change.key
                    ),
                );
            }
        }
        self.active = active_pack;
        self.failed.clear();
        self.counters.swaps = self.counters.swaps.saturating_add(1);
        match origin {
            PendingOrigin::Hot => {
                self.counters.hot_reloads = self.counters.hot_reloads.saturating_add(1)
            }
            PendingOrigin::Manual | PendingOrigin::Authorization => match action {
                "reload" => self.counters.reloads = self.counters.reloads.saturating_add(1),
                "refresh" => self.counters.refreshes = self.counters.refreshes.saturating_add(1),
                _ => {}
            },
        }
        let active_label = self
            .active
            .as_ref()
            .map_or("none", |active| active.id.as_str());
        let generation = self.active.as_ref().map_or(0, |active| active.generation);
        emit_bridge_log(
            LogLevel::Info,
            &format!(
                "BRIDGE swap action={action} active={active_label} generation={generation} handles={} aliases={}",
                applied.len(),
                aliases.len()
            ),
        );
        super::global::set_pending_flag(false);
    }

    /// Handle a plan/execute swap failure at Present.
    ///
    /// A failed Clear must fail closed: the active generation is dropped immediately so new
    /// creations receive retail, and the Clear stays pending so the next Present retries it. A
    /// failed activation with no previous active generation likewise keeps a retried Clear; a
    /// failed switch/reload with a previous active generation keeps that generation (rollback).
    fn fail_pending_swap(&mut self, pending: PendingGeneration, action: &str, error: &str) {
        emit_bridge_log(
            LogLevel::Warning,
            &format!("BRIDGE swap-rejected action={action} reason={error}"),
        );
        self.record_error(&format!("swap-rejected action={action}: {error}"));
        if matches!(pending.target, PendingTarget::Clear) {
            self.active = None;
            self.pending = Some(pending);
            super::global::set_pending_flag(true);
            emit_bridge_log(
                LogLevel::Warning,
                &format!("BRIDGE clear-retry action={action} reason=swap-failed active=none"),
            );
        } else if self.active.is_none() {
            self.pending = Some(PendingGeneration {
                action: "clear-retry",
                target: PendingTarget::Clear,
                origin: PendingOrigin::Authorization,
            });
            super::global::set_pending_flag(true);
            emit_bridge_log(
                LogLevel::Warning,
                &format!(
                    "BRIDGE clear-retry action=clear-retry reason=activation-failed active=none previous={action}"
                ),
            );
        } else {
            super::global::set_pending_flag(false);
        }
    }

    /// Whether a generation is staged for the next Present boundary.
    pub(crate) fn has_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// Whether a manual (tool/Base) pending generation exists; automatic actions defer to it.
    pub(crate) fn has_manual_pending(&self) -> bool {
        matches!(
            self.pending,
            Some(PendingGeneration {
                origin: PendingOrigin::Manual,
                ..
            })
        )
    }

    /// Identity of the currently active generation, if any.
    pub(crate) fn active_token(&self) -> Option<ActiveToken> {
        self.active.as_ref().map(|active| ActiveToken {
            id: active.id.clone(),
            owner: active.owner.clone(),
            root: active.root.clone(),
            generation: active.generation,
        })
    }

    /// Drop pack records whose owning mod is no longer authorized and fail closed when the active
    /// pack's owner lost authorization. `live` was resolved outside the lock.
    ///
    /// The active generation is revoked immediately (new creations get retail even before Present),
    /// and a Clear is staged or kept pending so existing override handles are restored at Present
    /// and retried if that swap fails. An authorized manual pending activation is preserved; only
    /// unauthorized pending targets are replaced by the Clear. `paths.mod_roots` is intentionally
    /// not advanced here: a successful refresh commits roots, so a failed authorization refresh is
    /// retried by the next watcher tick even when the live roots are unchanged.
    pub(crate) fn reconcile_authorization(&mut self, live: &[(String, PathBuf)]) {
        let before = self.packs.len();
        let active_unauthorized = self.active.as_ref().is_some_and(|active| {
            !super::authorization::pack_root_authorized(active.owner.as_deref(), &active.root, live)
        });
        let pending_unauthorized = matches!(
            self.pending.as_ref(),
            Some(PendingGeneration { target: PendingTarget::Active(pack), .. })
                if !super::authorization::pack_root_authorized(
                    pack.owner.as_deref(),
                    &pack.root,
                    live
                )
        );
        let previous_action = self.active.as_ref().map(|active| active.id.clone());
        if active_unauthorized {
            self.active = None;
        }
        self.packs.retain(|_, record| {
            super::authorization::pack_root_authorized(record.owner.as_deref(), &record.root, live)
        });
        let stage_clear = pending_unauthorized || (active_unauthorized && self.pending.is_none());
        if pending_unauthorized || stage_clear {
            let already_clearing = matches!(
                self.pending.as_ref(),
                Some(PendingGeneration {
                    action: "authorization",
                    target: PendingTarget::Clear,
                    ..
                })
            );
            self.pending = Some(PendingGeneration {
                action: "authorization",
                target: PendingTarget::Clear,
                origin: PendingOrigin::Authorization,
            });
            if !already_clearing {
                emit_bridge_log(
                    LogLevel::Warning,
                    &format!(
                        "BRIDGE pending action=authorization pack=none active={} reason=mod-authorization-revoked",
                        self.active
                            .as_ref()
                            .map_or("none", |active| active.id.as_str())
                    ),
                );
            }
        }
        if self.packs.len() != before || active_unauthorized {
            emit_bridge_log(
                LogLevel::Info,
                &format!(
                    "BRIDGE authorization packs {}->{} active={} previous={}",
                    before,
                    self.packs.len(),
                    self.active
                        .as_ref()
                        .map_or("none", |active| active.id.as_str()),
                    previous_action.as_deref().unwrap_or("none")
                ),
            );
        }
        super::global::set_pending_flag(self.pending.is_some());
    }

    /// Stage an executed plan as pending; it becomes active at the next Present boundary.
    pub(crate) fn commit_executed(&mut self, executed: ExecutedPlan) -> Result<Value, String> {
        self.commit_executed_with(executed, PendingOrigin::Manual)
    }

    /// Commit a hot-reload plan only if no pending generation appeared and the active generation is
    /// still the one the compile started from. Returns `false` when the automatic commit is
    /// discarded so the watcher can retry after the competing manual action settles.
    pub(crate) fn commit_hot_reload_if(
        &mut self,
        executed: ExecutedPlan,
        expected_active: &Option<ActiveToken>,
    ) -> bool {
        if self.pending.is_some() || &self.active_token() != expected_active {
            return false;
        }
        let _ = self.commit_executed_with(executed, PendingOrigin::Hot);
        true
    }

    /// Commit an automatic authorization refresh only if no manual pending generation exists and
    /// the active generation is still the one the refresh started from. Updates to packs/roots are
    /// deferred together with the plan when a manual pending exists, so the next watcher tick can
    /// retry after that manual action applies. Returns `false` when discarded.
    pub(crate) fn commit_authorization_refresh(
        &mut self,
        executed: ExecutedPlan,
        expected_active: &Option<ActiveToken>,
    ) -> bool {
        if self.has_manual_pending() || &self.active_token() != expected_active {
            return false;
        }
        if matches!(
            self.pending.as_ref().map(|pending| &pending.target),
            Some(PendingTarget::Clear)
        ) && matches!(&executed, ExecutedPlan::Active { .. })
        {
            return false;
        }
        let _ = self.commit_executed_with(executed, PendingOrigin::Authorization);
        true
    }

    fn commit_executed_with(
        &mut self,
        executed: ExecutedPlan,
        origin: PendingOrigin,
    ) -> Result<Value, String> {
        let hot = origin == PendingOrigin::Hot;
        match executed {
            ExecutedPlan::Clear => {
                let action = if hot { "hot-reload" } else { "select" };
                self.pending = Some(PendingGeneration {
                    action,
                    target: PendingTarget::Clear,
                    origin,
                });
                emit_bridge_log(
                    LogLevel::Info,
                    &format!(
                        "BRIDGE pending action={action} pack=none active={} reason=clear",
                        self.active
                            .as_ref()
                            .map_or("none", |active| active.id.as_str())
                    ),
                );
            }
            ExecutedPlan::Active {
                action,
                pack,
                mut generation,
                packs,
                mod_roots,
            } => {
                if let Some(roots) = mod_roots
                    && let Some(paths) = self.paths.as_mut()
                {
                    paths.set_mod_roots(roots);
                }
                if let Some(packs) = packs {
                    self.packs = packs
                        .into_iter()
                        .map(|record| (record.id.clone(), record))
                        .collect();
                }
                self.packs.insert(
                    pack.id.clone(),
                    PackRecord {
                        id: pack.id.clone(),
                        owner: pack.owner.clone(),
                        root: pack.root.clone(),
                        state: PackState::Loaded(Arc::clone(&pack)),
                    },
                );
                self.next_generation = self.next_generation.saturating_add(1);
                generation.number = self.next_generation;
                let overrides = generation.targets.len();
                let pending_pack = ActivePack {
                    id: pack.id.clone(),
                    owner: pack.owner.clone(),
                    root: pack.root.clone(),
                    generation: generation.number,
                    compiled: Arc::new(generation),
                    manifest_sha256: pack.manifest_sha256.clone(),
                };
                let label = if hot { "hot-reload" } else { action };
                emit_bridge_log(
                    LogLevel::Info,
                    &format!(
                        "BRIDGE pending action={label} pack={} owner={} generation={} overrides={overrides} active={}",
                        pending_pack.id,
                        pending_pack.owner.as_deref().unwrap_or("standalone"),
                        pending_pack.generation,
                        self.active
                            .as_ref()
                            .map_or("none", |active| active.id.as_str())
                    ),
                );
                self.pending = Some(PendingGeneration {
                    action: label,
                    target: PendingTarget::Active(pending_pack),
                    origin,
                });
            }
            ExecutedPlan::PacksOnly {
                action,
                packs,
                clear_active,
                mod_roots,
            } => {
                if let Some(roots) = mod_roots
                    && let Some(paths) = self.paths.as_mut()
                {
                    paths.set_mod_roots(roots);
                }
                self.packs = packs
                    .into_iter()
                    .map(|record| (record.id.clone(), record))
                    .collect();
                if clear_active {
                    let label = if hot { "hot-reload" } else { action };
                    self.pending = Some(PendingGeneration {
                        action: label,
                        target: PendingTarget::Clear,
                        origin,
                    });
                    emit_bridge_log(
                        LogLevel::Warning,
                        &format!(
                            "BRIDGE pending action={label} pack=none active={} reason=active-pack-missing",
                            self.active
                                .as_ref()
                                .map_or("none", |active| active.id.as_str())
                        ),
                    );
                } else {
                    emit_bridge_log(
                        LogLevel::Info,
                        &format!(
                            "BRIDGE {action} packs={} active={} pending=none",
                            self.packs.len(),
                            self.active
                                .as_ref()
                                .map_or("none", |active| active.id.as_str())
                        ),
                    );
                }
                if action == "refresh" && !hot {
                    self.counters.refreshes = self.counters.refreshes.saturating_add(1);
                }
            }
        }
        super::global::set_pending_flag(self.pending.is_some());
        Ok(self.status_json())
    }

    /// Stage a hot-reload Clear when the active pack directory disappeared; returns `false` when a
    /// pending swap already exists.
    pub(crate) fn stage_hot_reload_clear(&mut self) -> bool {
        if self.pending.is_some() {
            return false;
        }
        self.pending = Some(PendingGeneration {
            action: "hot-reload",
            target: PendingTarget::Clear,
            origin: PendingOrigin::Hot,
        });
        super::global::set_pending_flag(true);
        emit_bridge_log(
            LogLevel::Warning,
            &format!(
                "BRIDGE pending action=hot-reload pack=none active={} reason=active-pack-missing",
                self.active
                    .as_ref()
                    .map_or("none", |active| active.id.as_str())
            ),
        );
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::renderer_bridge::runtime::plan::Generation;

    #[test]
    fn failed_clear_revocation_drops_active_and_keeps_pending_for_retry() {
        let mut core = BridgeCore::empty();
        core.active = Some(ActivePack {
            id: "tint".into(),
            owner: None,
            root: PathBuf::from("shader-packs/tint"),
            generation: 1,
            compiled: Arc::new(Generation::default()),
            manifest_sha256: "0".repeat(64),
        });
        let pending = PendingGeneration {
            action: "authorization",
            target: PendingTarget::Clear,
            origin: PendingOrigin::Authorization,
        };
        // Plan and execute failures share this handler; a failed Clear must fail closed and retry.
        core.fail_pending_swap(pending, "authorization", "simulated plan failure");
        assert!(core.active.is_none());
        let pending = core.pending.as_ref().expect("Clear retry pending");
        assert_eq!(pending.action, "authorization");
        assert!(matches!(pending.target, PendingTarget::Clear));
        assert!(core.has_pending());
    }
}
