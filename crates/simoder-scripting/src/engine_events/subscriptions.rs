//! Shared storage and deferred delivery for engine-event subscriptions.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};

use slotmap::SlotMap;

use super::{EngineEventId, EngineEventPayload, EngineEventSubscriptionId};
use crate::config::MAX_EVENT_SUBSCRIBERS;
use crate::types::ScriptError;

/// Bound the number of admitted observations when the script lane cannot keep up.
const MAX_PENDING_ENGINE_EVENTS: usize = 64;

/// Largest integer that both Lua numbers and JavaScript numbers can carry exactly.
const MAX_SCRIPT_TOKEN: u64 = (1 << 53) - 1;

/// VM-local slot maps may reuse the same numeric keys in different generations.
/// Script tokens therefore draw from one process-wide namespace.
static NEXT_SCRIPT_TOKEN: AtomicU64 = AtomicU64::new(1);

pub(super) struct Subscriber<O, C> {
    pub(super) owner: O,
    pub(super) callback: C,
    pub(super) sequence: u64,
    event: EngineEventId,
}

pub(super) struct SubscriptionTable<O, C> {
    slots: SlotMap<EngineEventSubscriptionId, Subscriber<O, C>>,
    sequence: u64,
}

impl<O, C> Default for SubscriptionTable<O, C> {
    fn default() -> Self {
        Self {
            slots: SlotMap::with_key(),
            sequence: 0,
        }
    }
}

impl<O: PartialEq, C> SubscriptionTable<O, C> {
    pub(super) fn subscribe(
        &mut self,
        owner: O,
        event: EngineEventId,
        callback: C,
    ) -> Result<EngineEventSubscriptionId, ScriptError> {
        if self.listeners(event).count() >= MAX_EVENT_SUBSCRIBERS {
            return Err(ScriptError::EventError(format!(
                "engine event '{}' reached maximum {MAX_EVENT_SUBSCRIBERS} subscribers",
                event.as_str()
            )));
        }
        self.sequence = self.sequence.wrapping_add(1);
        Ok(self.slots.insert(Subscriber {
            owner,
            event,
            callback,
            sequence: self.sequence,
        }))
    }

    pub(super) fn unsubscribe(
        &mut self,
        owner: &O,
        id: EngineEventSubscriptionId,
    ) -> Result<(), ScriptError> {
        let subscription = self.slots.get(id).ok_or_else(|| {
            ScriptError::StaleHandle("engine event subscription not found or retired".into())
        })?;
        if &subscription.owner != owner {
            return Err(ScriptError::PermissionDenied(
                "engine subscription belongs to a different mod generation".into(),
            ));
        }
        self.slots.remove(id);
        Ok(())
    }

    pub(super) fn retain(&mut self, live: impl Fn(&O) -> bool) {
        self.slots.retain(|_, entry| live(&entry.owner));
    }

    pub(super) fn listeners(
        &self,
        event: EngineEventId,
    ) -> impl Iterator<Item = (EngineEventSubscriptionId, &Subscriber<O, C>)> {
        self.slots
            .iter()
            .filter(move |(_, entry)| entry.event == event)
    }

    pub(super) fn len(&self) -> usize {
        self.slots.len()
    }
}

/// Bounded host-owned queue that admits an observation to its current subscribers.
///
/// The callback representation is supplied by the VM adapter. Ownership, arrival order,
/// limits, and retirement are enforced here for every adapter.
pub struct DeferredEngineEvents<O, C> {
    subscriptions: SubscriptionTable<O, (u64, C)>,
    tokens: BTreeMap<u64, EngineEventSubscriptionId>,
    pending: VecDeque<(EngineEventPayload, VecDeque<EngineEventSubscriptionId>)>,
}

impl<O, C> Default for DeferredEngineEvents<O, C> {
    fn default() -> Self {
        Self {
            subscriptions: SubscriptionTable::default(),
            tokens: BTreeMap::new(),
            pending: VecDeque::new(),
        }
    }
}

/// One live subscription delivery. The host can invoke it outside its queue lock.
pub struct DeferredEngineDelivery<O, C> {
    /// The published typed observation.
    pub payload: EngineEventPayload,
    /// The subscription selected when the observation was admitted.
    pub token: u64,
    /// The generation that currently owns the subscription.
    pub owner: O,
    /// VM-local callback.
    pub callback: C,
}

impl<O: PartialEq, C> DeferredEngineEvents<O, C> {
    /// Register a callback and issue a token compatible with Lua and JavaScript.
    pub fn subscribe_script(
        &mut self,
        owner: O,
        event: EngineEventId,
        callback: C,
    ) -> Result<u64, ScriptError> {
        let token = NEXT_SCRIPT_TOKEN
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |token| {
                (token <= MAX_SCRIPT_TOKEN).then_some(token + 1)
            })
            .map_err(|_| {
                ScriptError::EventError(
                    "engine subscription token exceeds the script integer range".into(),
                )
            })?;
        let id = self
            .subscriptions
            .subscribe(owner, event, (token, callback))?;
        self.tokens.insert(token, id);
        Ok(token)
    }

    /// Remove an owned script token and report whether it was live.
    pub fn unsubscribe_script(&mut self, owner: &O, token: u64) -> bool {
        let Some(&id) = self.tokens.get(&token) else {
            return false;
        };
        if self.subscriptions.unsubscribe(owner, id).is_err() {
            return false;
        }
        self.tokens.remove(&token);
        true
    }

    /// Keep subscriptions of owners still admitted by the host.
    pub fn retain(&mut self, live: impl Fn(&O) -> bool) {
        self.subscriptions.retain(live);
        self.tokens
            .retain(|_, id| self.subscriptions.slots.contains_key(*id));
    }

    /// Queue the observation in registration order. Return false on queue saturation.
    pub fn enqueue(&mut self, payload: EngineEventPayload) -> bool {
        let mut entries: Vec<_> = self.subscriptions.listeners(payload.event_id()).collect();
        if entries.is_empty() {
            return true;
        }
        if self.pending.len() >= MAX_PENDING_ENGINE_EVENTS {
            return false;
        }
        entries.sort_by_key(|(_, entry)| entry.sequence);
        self.pending
            .push_back((payload, entries.into_iter().map(|(id, _)| id).collect()));
        true
    }

    /// Take the next live delivery. Retired slots cannot redirect an earlier observation.
    pub fn next_delivery(&mut self) -> Option<DeferredEngineDelivery<O, C>>
    where
        O: Clone,
        C: Clone,
    {
        loop {
            let (payload, subscriptions) = self.pending.front_mut()?;
            let payload = *payload;
            let id = subscriptions.pop_front()?;
            if subscriptions.is_empty() {
                self.pending.pop_front();
            }
            if let Some(entry) = self.subscriptions.slots.get(id) {
                return Some(DeferredEngineDelivery {
                    payload,
                    token: entry.callback.0,
                    owner: entry.owner.clone(),
                    callback: entry.callback.1.clone(),
                });
            }
        }
    }

    /// Count callbacks still registered by admitted owners.
    pub fn subscription_count(&self) -> usize {
        self.subscriptions.len()
    }
}
