#![forbid(unsafe_code)]

//! Temporary live call counters for the five `cZoningGrid` inner consumers.
//!
//! Compiled only with the `zoning-grid-probe` feature, which is off in every release profile. The
//! module records how often each consumer detour in [`super::hooks`] ran and how often it dispatched
//! to the external [`super::ExternalZoningGrid`] instead of the retail inline array, plus the chunk
//! indices and parcel counts the external storage actually touched. [`super::hooks`] emits
//! [`format_summary`] to the loader log while the feature is enabled, so live routing is observable
//! without a debugger.
//!
//! The counters are process-wide atomics because the detours run on arbitrary game threads; the
//! summary is a read-only snapshot and never claims that an unobserved consumer ran.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// One of the five detoured `cZoningGrid` consumers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Consumer {
    /// `cZoningGrid::RemoveParcel`.
    RemoveParcel,
    /// `cZoningGrid::PointQuery`.
    PointQuery,
    /// `cZoningGrid::PolyQuery`.
    PolyQuery,
    /// `cZoningGrid::AddOrUpdateParcel`.
    AddOrUpdateParcel,
    /// `cZoningGrid::ParcelQuery`.
    ParcelQuery,
}

impl Consumer {
    /// All five consumers in detour order.
    #[cfg(test)]
    const ALL: [Self; 5] = [
        Self::RemoveParcel,
        Self::PointQuery,
        Self::PolyQuery,
        Self::AddOrUpdateParcel,
        Self::ParcelQuery,
    ];

    /// Short stable label used in the loader summary line.
    #[cfg(test)]
    pub const fn label(self) -> &'static str {
        match self {
            Self::RemoveParcel => "remove",
            Self::PointQuery => "point",
            Self::PolyQuery => "poly",
            Self::AddOrUpdateParcel => "update",
            Self::ParcelQuery => "parcel",
        }
    }
}

/// Call/dispatch pair for one consumer.
struct Counter {
    /// Every detour entry, including entries that forwarded to the retail body.
    calls: AtomicU64,
    /// Entries that found an external grid and ran the Rust body instead.
    dispatched: AtomicU64,
}

impl Counter {
    /// Zeroed counter.
    const fn new() -> Self {
        Self {
            calls: AtomicU64::new(0),
            dispatched: AtomicU64::new(0),
        }
    }

    /// Record one detour entry.
    fn record(&self, dispatched: bool) {
        self.calls.fetch_add(1, Ordering::Relaxed);
        if dispatched {
            self.dispatched.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Read `(calls, dispatched)`.
    fn read(&self) -> (u64, u64) {
        (
            self.calls.load(Ordering::Relaxed),
            self.dispatched.load(Ordering::Relaxed),
        )
    }
}

static REMOVE_PARCEL: Counter = Counter::new();
static POINT_QUERY: Counter = Counter::new();
static POLY_QUERY: Counter = Counter::new();
static ADD_OR_UPDATE: Counter = Counter::new();
static PARCEL_QUERY: Counter = Counter::new();

static CHUNK_MIN: AtomicU32 = AtomicU32::new(u32::MAX);
static CHUNK_MAX: AtomicU32 = AtomicU32::new(0);
static INSERTS: AtomicU64 = AtomicU64::new(0);
static REMOVALS: AtomicU64 = AtomicU64::new(0);

/// The counter for `consumer`.
fn counter(consumer: Consumer) -> &'static Counter {
    match consumer {
        Consumer::RemoveParcel => &REMOVE_PARCEL,
        Consumer::PointQuery => &POINT_QUERY,
        Consumer::PolyQuery => &POLY_QUERY,
        Consumer::AddOrUpdateParcel => &ADD_OR_UPDATE,
        Consumer::ParcelQuery => &PARCEL_QUERY,
    }
}

/// Record one consumer detour entry and whether it dispatched to the external grid.
pub fn record_call(consumer: Consumer, dispatched: bool) {
    counter(consumer).record(dispatched);
}

/// Record the chunk index the external storage placed or freed a parcel in.
pub fn record_chunk(chunk_index: u32) {
    CHUNK_MIN.fetch_min(chunk_index, Ordering::Relaxed);
    CHUNK_MAX.fetch_max(chunk_index, Ordering::Relaxed);
}

/// Record one parcel inserted into the external storage (placed or off-grid).
pub fn record_insert() {
    INSERTS.fetch_add(1, Ordering::Relaxed);
}

/// Record one parcel freed from the external storage (placed or off-grid).
pub fn record_removal() {
    REMOVALS.fetch_add(1, Ordering::Relaxed);
}

/// Snapshot of every counter at read time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Summary {
    /// `RemoveParcel` detour entries.
    pub remove_calls: u64,
    /// `RemoveParcel` entries that dispatched to the external grid.
    pub remove_dispatched: u64,
    /// `PointQuery` detour entries.
    pub point_calls: u64,
    /// `PointQuery` entries that dispatched to the external grid.
    pub point_dispatched: u64,
    /// `PolyQuery` detour entries.
    pub poly_calls: u64,
    /// `PolyQuery` entries that dispatched to the external grid.
    pub poly_dispatched: u64,
    /// `AddOrUpdateParcel` detour entries.
    pub update_calls: u64,
    /// `AddOrUpdateParcel` entries that dispatched to the external grid.
    pub update_dispatched: u64,
    /// `ParcelQuery` detour entries.
    pub parcel_calls: u64,
    /// `ParcelQuery` entries that dispatched to the external grid.
    pub parcel_dispatched: u64,
    /// Lowest chunk index touched by an external insert or removal, if any.
    pub chunk_min: Option<u32>,
    /// Highest chunk index touched by an external insert or removal, if any.
    pub chunk_max: Option<u32>,
    /// Parcels inserted into the external storage.
    pub inserts: u64,
    /// Parcels freed from the external storage.
    pub removals: u64,
}

/// Read every counter.
pub fn snapshot() -> Summary {
    let (remove_calls, remove_dispatched) = REMOVE_PARCEL.read();
    let (point_calls, point_dispatched) = POINT_QUERY.read();
    let (poly_calls, poly_dispatched) = POLY_QUERY.read();
    let (update_calls, update_dispatched) = ADD_OR_UPDATE.read();
    let (parcel_calls, parcel_dispatched) = PARCEL_QUERY.read();
    let chunk_max = CHUNK_MAX.load(Ordering::Relaxed);
    let chunk_min = CHUNK_MIN.load(Ordering::Relaxed);
    Summary {
        remove_calls,
        remove_dispatched,
        point_calls,
        point_dispatched,
        poly_calls,
        poly_dispatched,
        update_calls,
        update_dispatched,
        parcel_calls,
        parcel_dispatched,
        chunk_min: (chunk_max >= chunk_min).then_some(chunk_min),
        chunk_max: (chunk_max >= chunk_min).then_some(chunk_max),
        inserts: INSERTS.load(Ordering::Relaxed),
        removals: REMOVALS.load(Ordering::Relaxed),
    }
}

/// Render one loader-log line with every counter.
pub fn format_summary(summary: &Summary) -> String {
    let chunk_span = match (summary.chunk_min, summary.chunk_max) {
        (Some(min), Some(max)) => format!("{min}..{max}"),
        _ => "none".to_string(),
    };
    format!(
        "ZONING_GRID_PROBE remove={}/{} point={}/{} poly={}/{} update={}/{} parcel={}/{} inserts={} removals={} chunkSpan={chunk_span} (calls/dispatched)",
        summary.remove_calls,
        summary.remove_dispatched,
        summary.point_calls,
        summary.point_dispatched,
        summary.poly_calls,
        summary.poly_dispatched,
        summary.update_calls,
        summary.update_dispatched,
        summary.parcel_calls,
        summary.parcel_dispatched,
        summary.inserts,
        summary.removals,
    )
}

#[cfg(test)]
mod tests {
    use super::{
        Consumer, format_summary, record_call, record_chunk, record_insert, record_removal,
        snapshot,
    };

    /// @summary Every consumer records both counters and the summary reports the external span.
    #[test]
    fn records_every_consumer_and_formats_the_summary() {
        for consumer in Consumer::ALL {
            record_call(consumer, true);
        }
        record_chunk(7);
        record_chunk(3);
        record_chunk(5);
        record_insert();
        record_removal();

        let summary = snapshot();
        assert!(summary.remove_calls >= 1);
        assert!(summary.remove_dispatched >= 1);
        assert!(summary.point_dispatched >= 1);
        assert!(summary.poly_dispatched >= 1);
        assert!(summary.update_dispatched >= 1);
        assert!(summary.parcel_dispatched >= 1);
        assert_eq!(summary.chunk_min, Some(3));
        assert_eq!(summary.chunk_max, Some(7));
        assert!(summary.inserts >= 1);
        assert!(summary.removals >= 1);

        let line = format_summary(&summary);
        assert!(line.starts_with("ZONING_GRID_PROBE "));
        assert!(line.contains("chunkSpan=3..7"));
        assert!(line.contains("inserts="));
        assert!(line.contains("removals="));
    }
}
