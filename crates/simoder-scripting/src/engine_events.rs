//! Host-owned, versioned engine-event subscription API for mods.
//!
//! Mods subscribe to *semantic* engine event identifiers (never raw addresses) and receive
//! strongly typed payloads. The host owns registration, deterministic subscriber ordering,
//! generation-retired fanout (mirroring the [`crate::scheduler::ScriptScheduler`]), and cleanup
//! on mod reload. Unknown builds or ambiguous native resolutions are reported as unsupported and
//! fail closed in the companion [`crate::engine_catalog`], which binds each [`EngineEventId`] to a
//! verified resolution profile and payload schema.

use std::num::NonZeroU32;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use slotmap::new_key_type;
use strum::{EnumString, IntoStaticStr, VariantArray};

use crate::hooks::rank_in_load_order;
use crate::types::{ModIdentity, ScriptError};
mod subscriptions;
use subscriptions::SubscriptionTable;
pub use subscriptions::{DeferredEngineDelivery, DeferredEngineEvents};

/// Version of the engine-event subscription API surface (`simoder.engineEvents.apiVersion`).
pub const ENGINE_EVENT_API_VERSION: u32 = 1;

/// Synchronous listener invoked when a host-owned engine event is published.
///
/// Engine events are fire-and-forget notifications; a handler may fail with a [`ScriptError`],
/// which [`EngineEventBus::publish`] isolates as a diagnostic rather than propagating onto the
/// publishing (game) thread.
pub type EngineEventHandler =
    Arc<dyn Fn(&EngineEventPayload) -> Result<(), ScriptError> + Send + Sync>;

new_key_type! {
    /// Generational token returned by [`EngineEventBus::subscribe`] for owner-checked unsubscription.
    pub struct EngineEventSubscriptionId;
}

/// Semantic identifier for a host-owned engine event selected by a mod.
///
/// The variant string form is the stable subscription key exposed to mods (for example
/// `"engine.loading.progress"`); it never encodes a native address, so it remains valid across
/// builds that re-verify the underlying resolution profile in [`crate::engine_catalog`].
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    EnumString,
    IntoStaticStr,
    VariantArray,
)]
#[strum(ascii_case_insensitive)]
#[serde(rename_all = "kebab-case")]
pub enum EngineEventId {
    /// Loading stage transition (`"engine.loading.stage"`).
    #[strum(serialize = "engine.loading.stage")]
    #[serde(rename = "engine.loading.stage")]
    LoadingStage,
    /// Loading work-progress update (`"engine.loading.progress"`).
    #[strum(serialize = "engine.loading.progress")]
    #[serde(rename = "engine.loading.progress")]
    LoadingProgress,
    /// Simoder's overlay was registered by the native resource manager.
    #[strum(serialize = "engine.resources.overlay-mounted")]
    #[serde(rename = "engine.resources.overlay-mounted")]
    ResourceOverlayMounted,
    /// The native resource manager detached Simoder's tracked overlay.
    #[strum(serialize = "engine.resources.overlay-unmounted")]
    #[serde(rename = "engine.resources.overlay-unmounted")]
    ResourceOverlayUnmounted,
    /// The resource manager did not confirm an overlay ownership transition.
    #[strum(serialize = "engine.resources.overlay-uncertain")]
    #[serde(rename = "engine.resources.overlay-uncertain")]
    ResourceOverlayUncertain,
    /// The engine notified the game UI that loading completed.
    #[strum(serialize = "engine.game.loaded")]
    #[serde(rename = "engine.game.loaded")]
    GameLoaded,
    /// The host observed a finalized city with a complete identity.
    #[strum(serialize = "engine.city.ready")]
    #[serde(rename = "engine.city.ready")]
    CityReady,
    /// The engine notified the game UI about a region update.
    #[strum(serialize = "engine.region.updated")]
    #[serde(rename = "engine.region.updated")]
    RegionUpdated,
    /// One or more simulation beat notifications observed by the game UI.
    #[strum(serialize = "engine.simulation.beats")]
    #[serde(rename = "engine.simulation.beats")]
    SimulationBeats,
}

impl EngineEventId {
    /// Return the canonical dot-delimited semantic identifier.
    pub fn as_str(self) -> &'static str {
        self.into()
    }
}

/// Discrete stage of the game loading screen exposed by the [`EngineEventId::LoadingStage`] event.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    EnumString,
    IntoStaticStr,
    VariantArray,
)]
#[strum(serialize_all = "kebab-case", ascii_case_insensitive)]
#[serde(rename_all = "kebab-case")]
pub enum LoadingStage {
    /// Loading screen initialized and presented.
    Init,
    /// Waiting for the launcher controllers that gate the startup data batch.
    LauncherPanels,
    /// Settling the launcher startup data requests.
    LauncherData,
    /// Waiting for a long-running dependency (for example region or network readiness).
    Waiting,
    /// The loading screen reports that the engine is preparing terrain for a new region.
    RegionTerrain,
    /// Finalization work still in progress after the primary payload completed.
    Finalizing,
    /// Loading finished and the screen is being dismissed.
    Complete,
    /// Loading aborted or failed.
    Error,
}

/// Work-progress measurement exposed by the [`EngineEventId::LoadingProgress`] event.
///
/// A [`Self::Determinate`] ratio is only ever produced when a reliable completed/total work
/// measurement has been verified on the exact build; otherwise [`Self::Indeterminate`] is published
/// and callers must not fabricate a percentage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum LoadingProgress {
    /// Reliable completed/total work ratio.
    Determinate {
        /// Completed work units.
        completed: u64,
        /// Total work units (`> 0`; `completed <= total`).
        total: u64,
    },
    /// No reliable total exists on this build; progress must be rendered as indeterminate.
    Indeterminate,
}

/// Native operation that left ownership of the resource overlay unconfirmed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ResourceOverlayOperation {
    /// The resource manager rejected registration.
    Register,
    /// The resource manager did not confirm detachment.
    Unregister,
}

/// Typed, serializable payload carried by a host-owned engine event.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "kebab-case")]
pub enum EngineEventPayload {
    /// The game UI received the engine's load-completion notification.
    GameLoaded,
    /// A city is ready according to the engine's finalization and identity queries.
    CityReady {
        /// Identity of the finalized city.
        #[serde(flatten)]
        city: ReadyCity,
    },
    /// The game UI received an update notification without verified changed fields.
    RegionUpdated,
    /// Consecutive beat notifications batched by the UI bridge.
    SimulationBeats {
        /// Number of notifications observed, independent of simulation time.
        count: u32,
    },
    /// Successful native registration of Simoder's overlay.
    ResourceOverlayMounted,
    /// Successful native detachment of Simoder's overlay during resource synchronization.
    ResourceOverlayUnmounted,
    /// The resource bridge blocked further synchronization after an uncertain transition.
    ResourceOverlayUncertain {
        /// Operation whose result could not establish ownership.
        operation: ResourceOverlayOperation,
    },
    /// [`EngineEventId::LoadingStage`] payload.
    LoadingStage {
        /// Observed loading stage.
        stage: LoadingStage,
    },
    /// [`EngineEventId::LoadingProgress`] payload.
    LoadingProgress {
        /// Observed progress measurement.
        progress: LoadingProgress,
        /// Remaining work-item count when a source can verify its meaning.
        /// Without a verified total, subscribers render indeterminate progress.
        #[serde(
            rename = "remaining-items",
            skip_serializing_if = "Option::is_none",
            default
        )]
        remaining_items: Option<u32>,
    },
}

impl EngineEventPayload {
    /// Construct a [`EngineEventId::LoadingStage`] payload.
    pub const fn loading_stage(stage: LoadingStage) -> Self {
        Self::LoadingStage { stage }
    }

    /// Construct a [`EngineEventId::LoadingProgress`] payload without raw remaining-work data.
    pub const fn loading_progress(progress: LoadingProgress) -> Self {
        Self::LoadingProgress {
            progress,
            remaining_items: None,
        }
    }

    /// Construct a [`EngineEventId::LoadingProgress`] payload carrying the raw observed
    /// remaining-item count (never a derived percentage).
    pub const fn loading_progress_with_remaining(
        progress: LoadingProgress,
        remaining_items: Option<u32>,
    ) -> Self {
        Self::LoadingProgress {
            progress,
            remaining_items,
        }
    }

    /// Return the [`EngineEventId`] this payload belongs to.
    pub const fn event_id(&self) -> EngineEventId {
        match self {
            Self::LoadingStage { .. } => EngineEventId::LoadingStage,
            Self::LoadingProgress { .. } => EngineEventId::LoadingProgress,
            Self::ResourceOverlayMounted => EngineEventId::ResourceOverlayMounted,
            Self::ResourceOverlayUnmounted => EngineEventId::ResourceOverlayUnmounted,
            Self::ResourceOverlayUncertain { .. } => EngineEventId::ResourceOverlayUncertain,
            Self::GameLoaded => EngineEventId::GameLoaded,
            Self::CityReady { .. } => EngineEventId::CityReady,
            Self::RegionUpdated => EngineEventId::RegionUpdated,
            Self::SimulationBeats { .. } => EngineEventId::SimulationBeats,
        }
    }
}

/// Identity read from a finalized city in the selected game view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadyCity {
    /// Active city box identifier.
    pub city_id: NonZeroU32,
    /// Active city's persistent UID.
    pub city_uid: NonZeroU32,
    /// Active region identifier.
    pub region_id: NonZeroU32,
}

/// Outcome summary returned by [`EngineEventBus::publish`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct EngineEventPublishOutcome {
    /// Count of subscriber callbacks executed (or attempted before isolating a fault).
    pub delivered: usize,
    /// Diagnostics captured when individual subscribers failed; engine-event faults are always
    /// isolated and never propagated onto the publishing thread.
    pub diagnostics: Vec<String>,
}

/// Host-owned engine-event bus with typed payloads, deterministic fanout, and generation retirement.
///
/// Unlike the mod-owned [`crate::events::EventBus`], the engine bus has no emitter ownership or
/// return-value collection: only the host publishes, and subscribers receive typed notifications.
#[derive(Default)]
pub struct EngineEventBus {
    subscribers: SubscriptionTable<ModIdentity, EngineEventHandler>,
}

impl EngineEventBus {
    /// Create an empty [`EngineEventBus`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Subscribe `subscriber` to `event`, receiving a typed payload on every [`Self::publish`].
    pub fn subscribe(
        &mut self,
        subscriber: ModIdentity,
        event: EngineEventId,
        handler: EngineEventHandler,
    ) -> Result<EngineEventSubscriptionId, ScriptError> {
        self.subscribers.subscribe(subscriber, event, handler)
    }

    /// Unsubscribe `subscription_id` only when requested by the owning `subscriber`.
    pub fn unsubscribe(
        &mut self,
        subscriber: &ModIdentity,
        subscription_id: EngineEventSubscriptionId,
    ) -> Result<(), ScriptError> {
        self.subscribers.unsubscribe(subscriber, subscription_id)
    }

    /// Publish `payload` to every subscriber of its event in deterministic load order.
    ///
    /// Engine events are host-driven notifications, so a failing subscriber is always isolated and
    /// recorded as a diagnostic rather than propagated back onto the publishing (game) thread.
    pub fn publish(
        &self,
        payload: &EngineEventPayload,
        load_order: &[String],
    ) -> EngineEventPublishOutcome {
        let event = payload.event_id();
        let mut ordered: Vec<_> = self
            .subscribers
            .listeners(event)
            .map(|(_, entry)| entry)
            .collect();
        ordered.sort_by(|a, b| {
            rank_in_load_order(load_order, &a.owner.mod_id)
                .cmp(&rank_in_load_order(load_order, &b.owner.mod_id))
                .then_with(|| a.owner.mod_id.cmp(&b.owner.mod_id))
                .then_with(|| a.sequence.cmp(&b.sequence))
        });

        let mut outcome = EngineEventPublishOutcome::default();
        for sub in ordered {
            outcome.delivered += 1;
            if let Err(err) = (sub.callback)(payload) {
                outcome.diagnostics.push(format!(
                    "{} (gen {}): {err}",
                    sub.owner.mod_id, sub.owner.generation
                ));
            }
        }
        outcome
    }

    /// Retire all subscriptions owned by `identity` (invoked on mod reload or shutdown).
    pub fn retire_generation(&mut self, identity: &ModIdentity) {
        self.subscribers.retain(|owner| owner != identity);
    }

    /// Count active subscriptions for `event`.
    pub fn subscriber_count(&self, event: EngineEventId) -> usize {
        self.subscribers.listeners(event).count()
    }

    /// Return the number of retained subscriptions across all events.
    pub fn total_subscriptions(&self) -> usize {
        self.subscribers.len()
    }
}

/// Deterministic map from [`EngineEventId`] to its published payload variant, used by tests and
/// host tooling to enumerate the closed catalog of engine events.
pub fn all_engine_event_ids() -> &'static [EngineEventId] {
    EngineEventId::VARIANTS
}

/// Resolve one mod-facing event name against the current host capability.
pub fn supported_engine_event(
    name: &str,
    supports: impl FnOnce(EngineEventId) -> bool,
) -> Result<EngineEventId, ScriptError> {
    let id = name
        .parse()
        .map_err(|_| ScriptError::EventError(format!("unknown engine event '{name}'")))?;
    if supports(id) {
        Ok(id)
    } else {
        Err(ScriptError::EventError(format!(
            "engine event '{name}' is unavailable"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::VmGeneration;

    fn id(mod_id: &str, generation: u64) -> ModIdentity {
        ModIdentity::new(mod_id, VmGeneration::new(generation).unwrap()).unwrap()
    }

    #[test]
    fn semantic_ids_round_trip() {
        assert_eq!(EngineEventId::LoadingStage.as_str(), "engine.loading.stage");
        assert_eq!(
            EngineEventId::LoadingProgress.as_str(),
            "engine.loading.progress"
        );
        assert_eq!(
            "engine.loading.progress".parse::<EngineEventId>().unwrap(),
            EngineEventId::LoadingProgress
        );
    }

    #[test]
    fn payloads_serialize_with_stable_semantic_tags() {
        let stage = EngineEventPayload::loading_stage(LoadingStage::Waiting);
        assert_eq!(
            serde_json::to_value(stage).unwrap(),
            serde_json::json!({ "event": "loading-stage", "stage": "waiting" })
        );
        let progress = EngineEventPayload::loading_progress(LoadingProgress::Indeterminate);
        assert_eq!(
            serde_json::to_value(progress).unwrap(),
            serde_json::json!({ "event": "loading-progress", "progress": { "kind": "indeterminate" } })
        );
        let determinate = EngineEventPayload::loading_progress(LoadingProgress::Determinate {
            completed: 2,
            total: 5,
        });
        assert_eq!(
            serde_json::to_value(determinate).unwrap(),
            serde_json::json!({
                "event": "loading-progress",
                "progress": { "kind": "determinate", "completed": 2, "total": 5 }
            })
        );
        // The raw remaining-item count is observed data, present only when the seam exposes it.
        let with_remaining = EngineEventPayload::loading_progress_with_remaining(
            LoadingProgress::Indeterminate,
            Some(7),
        );
        assert_eq!(
            serde_json::to_value(with_remaining).unwrap(),
            serde_json::json!({
                "event": "loading-progress",
                "progress": { "kind": "indeterminate" },
                "remaining-items": 7
            })
        );
    }

    #[test]
    fn subscribe_publish_and_deterministic_fanout() {
        let mut bus = EngineEventBus::new();
        let a = id("author.a", 1);
        let b = id("author.b", 2);
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));

        let sa = {
            let seen = Arc::clone(&seen);
            bus.subscribe(
                a.clone(),
                EngineEventId::LoadingStage,
                Arc::new(move |p| {
                    seen.lock().unwrap().push(("a", *p));
                    Ok(())
                }),
            )
            .unwrap()
        };
        let sb = {
            let seen = Arc::clone(&seen);
            bus.subscribe(
                b.clone(),
                EngineEventId::LoadingStage,
                Arc::new(move |p| {
                    seen.lock().unwrap().push(("b", *p));
                    Ok(())
                }),
            )
            .unwrap()
        };

        let payload = EngineEventPayload::loading_stage(LoadingStage::Complete);
        let outcome = bus.publish(&payload, &["author.b".to_string(), "author.a".to_string()]);
        assert_eq!(outcome.delivered, 2);
        assert!(outcome.diagnostics.is_empty());

        // Load order ranks `author.b` first, then `author.a`.
        let observed = seen.lock().unwrap().clone();
        assert_eq!(observed[0].0, "b");
        assert_eq!(observed[1].0, "a");
        assert!(matches!(
            observed[0].1,
            EngineEventPayload::LoadingStage {
                stage: LoadingStage::Complete
            }
        ));

        bus.unsubscribe(&a, sa).unwrap();
        bus.unsubscribe(&b, sb).unwrap();
        assert_eq!(bus.total_subscriptions(), 0);
    }

    #[test]
    fn retire_generation_removes_only_that_mod() {
        let mut bus = EngineEventBus::new();
        let a = id("author.a", 1);
        let b = id("author.b", 2);
        let _sa = bus
            .subscribe(a.clone(), EngineEventId::LoadingStage, Arc::new(|_| Ok(())))
            .unwrap();
        let _sb = bus
            .subscribe(b.clone(), EngineEventId::LoadingStage, Arc::new(|_| Ok(())))
            .unwrap();
        assert_eq!(bus.total_subscriptions(), 2);

        bus.retire_generation(&a);
        assert_eq!(bus.total_subscriptions(), 1);
        assert_eq!(bus.subscriber_count(EngineEventId::LoadingStage), 1);
    }

    #[test]
    fn unsubscribe_requires_owner() {
        let mut bus = EngineEventBus::new();
        let a = id("author.a", 1);
        let b = id("author.b", 2);
        let sid = bus
            .subscribe(
                a.clone(),
                EngineEventId::LoadingProgress,
                Arc::new(|_| Ok(())),
            )
            .unwrap();
        assert!(matches!(
            bus.unsubscribe(&b, sid),
            Err(ScriptError::PermissionDenied(_))
        ));
    }
}
