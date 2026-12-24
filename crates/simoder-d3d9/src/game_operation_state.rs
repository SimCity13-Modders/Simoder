#![forbid(unsafe_code)]

//! Bounded, caller-scoped status for game-thread operations, including late replies.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde_json::{Value, json};
use simoder_mods::SdHandle;
use slotmap::{Key, KeyData, SlotMap, new_key_type};

new_key_type! { pub(crate) struct OperationId; }

const RETAINED_OPERATIONS: usize = 64;

/// Native owner and authenticated client-session namespace allocated by the controller.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct OperationScope {
    pub(crate) owner: SdHandle,
    pub(crate) session: u64,
}

/// Keep only a bounded set of recent capture receipts. Pixels remain with the caller.
pub(crate) struct CaptureLedger<Context> {
    records: VecDeque<CaptureRecord<Context>>,
}

struct CaptureRecord<Context> {
    id: u64,
    scope: OperationScope,
    context: Context,
    presented_at: Instant,
}

impl<Context: PartialEq> CaptureLedger<Context> {
    const CAPACITY: usize = 32;
    const MAX_AGE: Duration = Duration::from_secs(30);

    /// Create an empty ledger for a new renderer generation's receipts.
    pub(crate) const fn new() -> Self {
        Self {
            records: VecDeque::new(),
        }
    }

    /// Retain the renderer-issued identity, client namespace and exact presentation context.
    pub(crate) fn issue(
        &mut self,
        id: u64,
        scope: OperationScope,
        context: Context,
        presented_at: Instant,
    ) {
        if self.records.len() == Self::CAPACITY {
            self.records.pop_front();
        }
        self.records.push_back(CaptureRecord {
            id,
            scope,
            context,
            presented_at,
        });
    }

    /// Match a fresh receipt only in its issuing namespace and presentation context.
    pub(crate) fn contains(
        &self,
        id: u64,
        scope: OperationScope,
        context: &Context,
        now: Instant,
    ) -> bool {
        self.records.iter().any(|entry| {
            entry.id == id
                && entry.scope == scope
                && &entry.context == context
                && now.saturating_duration_since(entry.presented_at) < Self::MAX_AGE
        })
    }
}

/// Read a fixed-width lowercase, nonzero native frame identifier.
pub(crate) fn parse_capture_id(text: &str) -> Option<u64> {
    let id = parse_wire_id(text)?;
    (id != 0).then_some(id)
}

/// Read the canonical spelling used by capture and operation identities.
fn parse_wire_id(text: &str) -> Option<u64> {
    if text.len() != 16
        || !text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return None;
    }
    u64::from_str_radix(text, 16).ok()
}

impl OperationId {
    /// Render as text so the generation bits survive JavaScript's integer limits.
    pub(crate) fn wire(self) -> String {
        format!("{:016x}", self.raw())
    }

    /// Opaque ABI identity including the slot generation.
    pub(crate) fn raw(self) -> u64 {
        self.data().as_ffi()
    }

    /// Parse the canonical fixed-width spelling accepted by the status operation.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let raw = parse_wire_id(text)?;
        let id = Self::from(KeyData::from_ffi(raw));
        (id.raw() == raw).then_some(id)
    }
}

enum State {
    Queued,
    Running,
    Returned(Value),
    Rejected(String),
    Cancelled(String),
    Indeterminate(String),
}

/// Progress record shared by the queue and status readers.
pub(crate) struct OperationRecord {
    scope: OperationScope,
    state: Mutex<State>,
}

impl OperationRecord {
    /// Atomically reject stale authority or cross the commit boundary on the owning thread.
    pub(crate) fn run(
        &self,
        deadline: Instant,
        authorize: impl FnOnce() -> bool,
        execute: impl FnOnce() -> Result<String, String>,
    ) {
        {
            let mut state = self.state.lock();
            if !matches!(*state, State::Queued) {
                return;
            }
            if Instant::now() >= deadline {
                *state = State::Cancelled("Game operation expired before execution".into());
                return;
            }
            if !authorize() {
                *state =
                    State::Rejected("Game operation authority was revoked, busy, or stale".into());
                return;
            }
            if Instant::now() >= deadline {
                *state = State::Cancelled("Game operation expired during authorization".into());
                return;
            }
            // The permit check is the linearization point. Later revocation cannot recall
            // work already committed on this thread.
            *state = State::Running;
        }
        let response = execute().and_then(|json| {
            serde_json::from_str::<Value>(&json).map_err(|error| error.to_string())
        });
        *self.state.lock() = match response {
            Ok(reply) if reply["ok"] == true => State::Returned(reply["result"].clone()),
            Ok(reply) if reply["dispatched"] == false => State::Rejected(
                reply["error"]
                    .as_str()
                    .unwrap_or("The game declined the operation")
                    .to_owned(),
            ),
            Ok(reply) => State::Indeterminate(
                reply["error"]
                    .as_str()
                    .unwrap_or("The game returned an ambiguous result")
                    .to_owned(),
            ),
            Err(error) => State::Indeterminate(error),
        };
    }

    /// Cancel only if the caller's deadline or a queue failure occurred before commit.
    pub(crate) fn cancel_if_queued(&self, reason: String) {
        let mut state = self.state.lock();
        if matches!(*state, State::Queued) {
            *state = State::Cancelled(reason);
        }
    }

    fn terminal(&self) -> bool {
        !matches!(*self.state.lock(), State::Queued | State::Running)
    }

    /// A returned engine call and the eventual game postcondition are separate observations.
    pub(crate) fn reply(&self, id: OperationId) -> String {
        let mut result = match &*self.state.lock() {
            State::Queued => json!({"dispatchState":"queued"}),
            State::Running => json!({"dispatchState":"running"}),
            State::Returned(result) => json!({"dispatchState":"returned", "result":result}),
            State::Rejected(reason) => json!({"dispatchState":"rejected", "reason":reason}),
            State::Cancelled(reason) => json!({"dispatchState":"cancelled", "reason":reason}),
            State::Indeterminate(reason) => {
                json!({"dispatchState":"indeterminate", "reason":reason})
            }
        };
        result["operationId"] = json!(id.wire());
        json!({"ok":true, "result":result}).to_string()
    }
}

/// Evict only terminal records. Slots carry a generation, so expired handles cannot alias.
pub(crate) struct OperationRegistry {
    records: SlotMap<OperationId, Arc<OperationRecord>>,
    order: VecDeque<OperationId>,
    capacity: usize,
}

impl Default for OperationRegistry {
    fn default() -> Self {
        Self {
            records: SlotMap::with_key(),
            order: VecDeque::new(),
            capacity: RETAINED_OPERATIONS,
        }
    }
}

impl OperationRegistry {
    /// Allocate a record or refuse before queuing if all retained records are in progress.
    pub(crate) fn reserve(
        &mut self,
        scope: OperationScope,
    ) -> Option<(OperationId, Arc<OperationRecord>)> {
        if self.records.len() >= self.capacity {
            let index = self
                .order
                .iter()
                .position(|key| self.records[*key].terminal())?;
            let evicted = self.order.remove(index)?;
            self.records.remove(evicted);
        }
        let record = Arc::new(OperationRecord {
            scope,
            state: Mutex::new(State::Queued),
        });
        let key = self.records.insert(Arc::clone(&record));
        self.order.push_back(key);
        Some((key, record))
    }

    /// Look up a status for the same authenticated session and native owner only.
    pub(crate) fn find(
        &self,
        scope: OperationScope,
        id: OperationId,
    ) -> Option<Arc<OperationRecord>> {
        self.records
            .get(id)
            .filter(|record| record.scope == scope)
            .cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;
    use std::time::Duration;

    fn scope(slot: u32, session: u64) -> OperationScope {
        OperationScope {
            owner: SdHandle {
                slot,
                generation: 1,
            },
            session,
        }
    }

    fn state(record: &OperationRecord, id: OperationId) -> Value {
        serde_json::from_str::<Value>(&record.reply(id)).unwrap()["result"]["dispatchState"].clone()
    }

    /// Verify that receipts expire and only match their native owner, session and geometry.
    #[test]
    fn capture_receipts_are_scoped_fresh_and_bounded() {
        let now = Instant::now();
        let mut receipts = CaptureLedger::new();
        receipts.issue(1, scope(1, 2), 3, now);
        assert!(receipts.contains(1, scope(1, 2), &3, now));
        assert!(!receipts.contains(1, scope(2, 2), &3, now));
        assert!(!receipts.contains(1, scope(1, 3), &3, now));
        assert!(!receipts.contains(1, scope(1, 2), &4, now));
        assert!(receipts.contains(1, scope(1, 2), &3, now + Duration::from_secs(29)));
        assert!(!receipts.contains(1, scope(1, 2), &3, now + Duration::from_secs(30)));
        for id in 2..=33 {
            receipts.issue(id, scope(1, 2), 3, now);
        }
        assert!(!receipts.contains(1, scope(1, 2), &3, now));
        assert!(receipts.contains(2, scope(1, 2), &3, now));
        assert!(receipts.contains(33, scope(1, 2), &3, now));
    }

    /// Require a nonzero, canonical capture identifier before consulting the ledger.
    #[test]
    fn capture_identity_rejects_noncanonical_spellings() {
        assert_eq!(parse_capture_id("00000000000000ab"), Some(0xab));
        for invalid in [
            "0000000000000000",
            "00000000000000AB",
            "ab",
            "00000000000000ag",
        ] {
            assert_eq!(parse_capture_id(invalid), None);
        }
    }

    #[test]
    fn rejects_revocation_and_cancelled_work_without_execution() {
        let mut registry = OperationRegistry::default();
        let (id, record) = registry.reserve(scope(1, 1)).unwrap();
        record.run(
            Instant::now() + Duration::from_secs(5),
            || false,
            || unreachable!(),
        );
        assert_eq!(state(&record, id), "rejected");
        let (id, record) = registry.reserve(scope(1, 1)).unwrap();
        record.cancel_if_queued("caller expired".into());
        record.run(
            Instant::now() + Duration::from_secs(5),
            || unreachable!(),
            || unreachable!(),
        );
        assert_eq!(state(&record, id), "cancelled");
    }

    #[test]
    fn started_work_can_return_late_and_cache_never_evicts_it() {
        let mut registry = OperationRegistry {
            capacity: 1,
            ..Default::default()
        };
        let owner = scope(1, 2);
        let (id, record) = registry.reserve(owner).unwrap();
        assert_eq!(OperationId::parse(&id.wire()), Some(id));
        assert!(registry.find(scope(1, 3), id).is_none());
        assert!(registry.find(scope(2, 2), id).is_none());
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (finish_tx, finish_rx) = std::sync::mpsc::channel();
        let worker = Arc::clone(&record);
        let worker = thread::spawn(move || {
            worker.run(
                Instant::now() + Duration::from_secs(5),
                || true,
                || {
                    entered_tx.send(()).unwrap();
                    finish_rx.recv().unwrap();
                    Ok(r#"{"ok":true,"result":{"queued":true}}"#.into())
                },
            );
        });
        entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        record.cancel_if_queued("caller expired".into());
        assert_eq!(state(&record, id), "running");
        assert!(registry.reserve(owner).is_none());
        finish_tx.send(()).unwrap();
        worker.join().unwrap();
        assert_eq!(state(&record, id), "returned");
        assert_ne!(registry.reserve(owner).unwrap().0, id);
        assert!(registry.find(owner, id).is_none());
    }
}
