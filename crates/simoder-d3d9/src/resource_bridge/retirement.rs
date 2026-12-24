#![forbid(unsafe_code)]

//! Bounded deferred-retirement quarantine for unregistered in-memory `DatabasePackedFile` mounts.
//!
//! `OnDatabaseRecordChanged` enqueues asynchronous `0xF62ADF` messages that retain the raw
//! `DatabasePackedFile*` pointer on SimCity's message server. Unregistering the database from
//! `IResourceManager` stops new resource lookups immediately, but closing and releasing the object
//! while such a message or an asynchronous resource open is still in flight dereferences a freed
//! database (`0xC0000005 @ 0x00000000`). This module owns the pure, bounded quarantine bookkeeping
//! so retirement is released only after both the wall-clock delay and the game-thread tick floor
//! have elapsed.

use std::collections::VecDeque;

/// Default minimum wall-clock delay before an unregistered database may be closed and released.
pub const DEFAULT_MIN_QUARANTINE_MS: u64 = 5_000;
/// Default minimum game-thread ticks before an unregistered database may be closed and released.
pub const DEFAULT_MIN_QUARANTINE_TICKS: u64 = 60;
/// Hard cap on quarantined databases so deferred retention stays strictly bounded.
pub const MAX_QUARANTINED_DATABASES: usize = 64;

/// One unregistered database waiting for deferred close and release.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct QuarantinedDatabase {
    /// Raw `DatabasePackedFile` address retained until release.
    db_ptr: usize,
    /// Wall-clock timestamp (`unix_time_ms`) at retirement.
    retired_at_ms: u64,
    /// Monotonic game-thread quarantine tick at retirement.
    retired_tick: u64,
}

/// Bounded FIFO quarantine of unregistered in-memory databases awaiting release.
#[derive(Debug, Default)]
pub struct DeferredDatabaseQuarantine {
    /// Pending entries in retirement order.
    entries: VecDeque<QuarantinedDatabase>,
}

impl DeferredDatabaseQuarantine {
    /// Construct an empty quarantine.
    pub const fn new() -> Self {
        Self {
            entries: VecDeque::new(),
        }
    }

    /// Enqueue `db_ptr` for deferred release at `now_ms`/`now_tick`.
    ///
    /// A `0` pointer and duplicate pointers already quarantined are ignored. When the queue is at
    /// [`MAX_QUARANTINED_DATABASES`], the oldest entry is evicted and returned so the caller can
    /// close and release it immediately, keeping retained memory strictly bounded.
    pub fn enqueue(&mut self, db_ptr: usize, now_ms: u64, now_tick: u64) -> Option<usize> {
        if db_ptr == 0 || self.entries.iter().any(|entry| entry.db_ptr == db_ptr) {
            return None;
        }
        let evicted = if self.entries.len() >= MAX_QUARANTINED_DATABASES {
            self.entries.pop_front().map(|entry| entry.db_ptr)
        } else {
            None
        };
        self.entries.push_back(QuarantinedDatabase {
            db_ptr,
            retired_at_ms: now_ms,
            retired_tick: now_tick,
        });
        evicted
    }

    /// Drain entries whose wall-clock age and game-thread tick age both meet their floors.
    ///
    /// An entry is released only when `now_ms - retired_at_ms >= DEFAULT_MIN_QUARANTINE_MS` AND
    /// `now_tick - retired_tick >= DEFAULT_MIN_QUARANTINE_TICKS`; entries failing either check
    /// stay queued in original retirement order.
    pub fn drain_expired(&mut self, now_ms: u64, now_tick: u64) -> Vec<usize> {
        let mut released = Vec::new();
        self.entries.retain(|entry| {
            let expired = now_ms.saturating_sub(entry.retired_at_ms) >= DEFAULT_MIN_QUARANTINE_MS
                && now_tick.saturating_sub(entry.retired_tick) >= DEFAULT_MIN_QUARANTINE_TICKS;
            if expired {
                released.push(entry.db_ptr);
            }
            !expired
        });
        released
    }

    /// Drain every remaining entry for clean DLL shutdown.
    pub fn drain_all(&mut self) -> Vec<usize> {
        self.entries.drain(..).map(|entry| entry.db_ptr).collect()
    }

    /// Return the number of databases currently quarantined.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Return `true` when no databases are quarantined.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RETIRED_MS: u64 = 10_000;
    const RETIRED_TICK: u64 = 7;

    /// Neither elapsed wall-clock time nor tick count alone may release a quarantined database.
    #[test]
    fn neither_time_alone_nor_ticks_alone_releases_entry() {
        let mut quarantine = DeferredDatabaseQuarantine::new();
        let ptr = 0x1234_5678;
        assert_eq!(quarantine.enqueue(ptr, RETIRED_MS, RETIRED_TICK), None);

        let time_short = quarantine.drain_expired(
            RETIRED_MS + DEFAULT_MIN_QUARANTINE_MS - 1,
            RETIRED_TICK + DEFAULT_MIN_QUARANTINE_TICKS + 100,
        );
        assert!(
            time_short.is_empty(),
            "tick floor passed but wall-clock floor was short"
        );
        assert_eq!(quarantine.len(), 1);

        let tick_short = quarantine.drain_expired(
            RETIRED_MS + DEFAULT_MIN_QUARANTINE_MS + 100,
            RETIRED_TICK + DEFAULT_MIN_QUARANTINE_TICKS - 1,
        );
        assert!(
            tick_short.is_empty(),
            "time elapsed but tick floor not reached"
        );
        assert_eq!(quarantine.len(), 1);
        assert!(!quarantine.is_empty());
    }

    /// Once both thresholds pass, `drain_expired` returns each exact pointer once and only once.
    #[test]
    fn releases_exact_pointers_once_after_both_thresholds_pass() {
        let mut quarantine = DeferredDatabaseQuarantine::new();
        quarantine.enqueue(0xAAA, RETIRED_MS, RETIRED_TICK);
        quarantine.enqueue(0xBBB, RETIRED_MS, RETIRED_TICK);

        let released = quarantine.drain_expired(
            RETIRED_MS + DEFAULT_MIN_QUARANTINE_MS,
            RETIRED_TICK + DEFAULT_MIN_QUARANTINE_TICKS,
        );
        assert_eq!(released, vec![0xAAA, 0xBBB]);
        assert!(quarantine.is_empty());
        assert!(
            quarantine
                .drain_expired(
                    RETIRED_MS + DEFAULT_MIN_QUARANTINE_MS + 10_000,
                    RETIRED_TICK + DEFAULT_MIN_QUARANTINE_TICKS + 10_000,
                )
                .is_empty()
        );

        quarantine.enqueue(0xCCC, 2_000, 9);
        assert_eq!(
            quarantine.drain_expired(
                2_000 + DEFAULT_MIN_QUARANTINE_MS,
                9 + DEFAULT_MIN_QUARANTINE_TICKS,
            ),
            vec![0xCCC]
        );
    }

    /// Zero and duplicate pointers are ignored without resetting an existing entry's age.
    #[test]
    fn ignores_zero_and_duplicate_pointers() {
        let mut quarantine = DeferredDatabaseQuarantine::new();
        assert_eq!(quarantine.enqueue(0, RETIRED_MS, RETIRED_TICK), None);
        assert!(quarantine.is_empty());

        let ptr = 0xCAFE;
        assert_eq!(quarantine.enqueue(ptr, RETIRED_MS, RETIRED_TICK), None);
        assert_eq!(
            quarantine.enqueue(ptr, RETIRED_MS + 1_000, RETIRED_TICK + 5),
            None
        );
        assert_eq!(quarantine.len(), 1);

        // The duplicate did not refresh the retirement timestamp/tick.
        assert_eq!(
            quarantine.drain_expired(
                RETIRED_MS + DEFAULT_MIN_QUARANTINE_MS,
                RETIRED_TICK + DEFAULT_MIN_QUARANTINE_TICKS,
            ),
            vec![ptr]
        );
    }

    /// The cap evicts the oldest database and `drain_all` empties everything on shutdown.
    #[test]
    fn cap_evicts_oldest_and_drain_all_empties_everything() {
        let mut quarantine = DeferredDatabaseQuarantine::new();
        for ptr in 1..=MAX_QUARANTINED_DATABASES {
            assert_eq!(quarantine.enqueue(ptr, RETIRED_MS, RETIRED_TICK), None);
        }
        assert_eq!(quarantine.len(), MAX_QUARANTINED_DATABASES);

        let overflow_ptr = MAX_QUARANTINED_DATABASES + 1;
        assert_eq!(
            quarantine.enqueue(overflow_ptr, RETIRED_MS + 1, RETIRED_TICK + 1),
            Some(1),
            "oldest quarantined pointer must be evicted"
        );
        assert_eq!(quarantine.len(), MAX_QUARANTINED_DATABASES);

        let remaining = quarantine.drain_all();
        assert_eq!(remaining.len(), MAX_QUARANTINED_DATABASES);
        assert_eq!(remaining.first(), Some(&2));
        assert_eq!(remaining.last(), Some(&overflow_ptr));
        assert!(!remaining.contains(&1));
        assert!(quarantine.is_empty());
        assert!(quarantine.drain_all().is_empty());
    }
}
