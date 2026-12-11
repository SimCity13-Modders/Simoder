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
//! # Oversized / unplaced parcel counters
//!
//! A parcel whose AABB exceeds the `cZoningGrid` cell size is inserted into the off-grid store —
//! the external mirror of retail `mUnplacedParcels` at `[cZoningGrid + 0x6E4]`, verified by
//! [`super::zoning_grid_probe_sites`]. A coordinate outside the finite external grid is **not**
//! unplaced: both the retail write and the external store saturate it into the edge chunk. The
//! summary reports how
//! many such insertions happened (`unplaced_calls`), the current element count of the off-grid stores
//! (`unplaced_now`, `none` when no external grid is owned), and the largest parcel span seen in grid
//! cells (`unplaced_max_span`, `none` before the first unplaced insertion). The retail sites that
//! define the oversized decision and the list are verified anchors, never patches.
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
/// Parcel insertions into the external off-grid (oversized / unplaced) store.
static UNPLACED_INSERTS: AtomicU64 = AtomicU64::new(0);
/// Largest off-grid parcel span in grid cells, stored as `cells + 1` so `0` is the unset sentinel and
/// a measured `0`-cell span survives [`AtomicU32::fetch_max`] (`u32::MAX` would not).
static UNPLACED_MAX_SPAN_CELLS: AtomicU32 = AtomicU32::new(0);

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

/// Express a parcel AABB span maximum in grid cells, rounded up.
///
/// The retail oversized test (`0x0046_1751`..`0x0046_176D`) compares each span against the cell size
/// `[cZoningGrid + 0x718]` and takes the unplaced branch only when a span is **larger** than one
/// cell, i.e. when the rounded-up cell count is at least `2`. `None` means the values are not a
/// finite positive measurement, so no span can be claimed.
pub fn span_in_cells(span_x: f32, span_z: f32, cell_size: f32) -> Option<u32> {
    if !span_x.is_finite() || !span_z.is_finite() || !cell_size.is_finite() || cell_size <= 0.0 {
        return None;
    }
    let span = span_x.max(span_z).max(0.0);
    Some((span / cell_size).ceil().min((u32::MAX - 1) as f32) as u32)
}

/// Record one parcel inserted into the external off-grid (oversized / unplaced) store.
///
/// `span_cells` is the queried AABB span from [`span_in_cells`]; it feeds only the reported maximum,
/// so an unmeasurable span still counts the insertion.
pub fn record_unplaced_insert(span_cells: Option<u32>) {
    UNPLACED_INSERTS.fetch_add(1, Ordering::Relaxed);
    if let Some(cells) = span_cells {
        // `cells + 1` keeps `0` free as the unset sentinel while preserving a measured 0-cell span.
        UNPLACED_MAX_SPAN_CELLS.fetch_max(cells.saturating_add(1), Ordering::Relaxed);
    }
}

/// Element count of every live external grid's off-grid (unplaced) store.
///
/// This is the mirror of the retail `mUnplacedParcels` element count at `[cZoningGrid + 0x6F4]`
/// (verified by [`super::zoning_grid_probe_sites`]): `None` while no external grid is owned.
fn unplaced_now() -> Option<u32> {
    super::global_zoning_grid_manager()
        .unplaced_element_count()
        .map(|count| count.min(u32::MAX as usize) as u32)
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
    /// Parcels inserted into the external off-grid (oversized / unplaced) store.
    pub unplaced_calls: u64,
    /// Current element count of the external off-grid stores, `None` while no external grid is owned.
    pub unplaced_now: Option<u32>,
    /// Largest off-grid parcel span observed, in grid cells, `None` before the first insertion.
    pub unplaced_max_span: Option<u32>,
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
    let unplaced_max_span = UNPLACED_MAX_SPAN_CELLS.load(Ordering::Relaxed);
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
        unplaced_calls: UNPLACED_INSERTS.load(Ordering::Relaxed),
        unplaced_now: unplaced_now(),
        unplaced_max_span: (unplaced_max_span > 0).then(|| unplaced_max_span - 1),
    }
}

/// Render one loader-log line with every counter.
pub fn format_summary(summary: &Summary) -> String {
    let chunk_span = match (summary.chunk_min, summary.chunk_max) {
        (Some(min), Some(max)) => format!("{min}..{max}"),
        _ => "none".to_string(),
    };
    let unplaced_now = summary
        .unplaced_now
        .map_or_else(|| "none".to_string(), |count| count.to_string());
    let unplaced_max_span = summary
        .unplaced_max_span
        .map_or_else(|| "none".to_string(), |cells| cells.to_string());
    format!(
        "ZONING_GRID_PROBE remove={}/{} point={}/{} poly={}/{} update={}/{} parcel={}/{} inserts={} removals={} chunkSpan={chunk_span} unplaced_calls={} unplaced_now={unplaced_now} unplaced_max_span={unplaced_max_span} (calls/dispatched)",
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
        summary.unplaced_calls,
    )
}

#[cfg(test)]
mod tests {
    use super::{
        Consumer, Summary, format_summary, record_call, record_chunk, record_insert,
        record_removal, record_unplaced_insert, snapshot, span_in_cells,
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
        record_unplaced_insert(Some(3));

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
        assert!(summary.unplaced_calls >= 1);
        assert!(summary.unplaced_max_span.is_some_and(|cells| cells >= 3));

        let line = format_summary(&summary);
        assert!(line.starts_with("ZONING_GRID_PROBE "));
        assert!(line.contains("chunkSpan=3..7"));
        assert!(line.contains("inserts="));
        assert!(line.contains("removals="));
        assert!(line.contains("unplaced_calls="));
        assert!(line.contains("unplaced_now="));
        assert!(line.contains("unplaced_max_span="));
        assert!(line.ends_with(" (calls/dispatched)"));
    }

    /// The formatter keeps every existing field in place and appends the three unplaced fields
    /// before the stable `(calls/dispatched)` suffix. This exact string is the documented format.
    #[test]
    fn formatter_renders_the_exact_extended_line() {
        let summary = Summary {
            remove_calls: 63,
            remove_dispatched: 63,
            point_calls: 7683,
            point_dispatched: 7683,
            poly_calls: 0,
            poly_dispatched: 0,
            update_calls: 126,
            update_dispatched: 126,
            parcel_calls: 126,
            parcel_dispatched: 126,
            chunk_min: Some(23),
            chunk_max: Some(953),
            inserts: 126,
            removals: 63,
            unplaced_calls: 2,
            unplaced_now: Some(2),
            unplaced_max_span: Some(9),
        };
        assert_eq!(
            format_summary(&summary),
            "ZONING_GRID_PROBE remove=63/63 point=7683/7683 poly=0/0 update=126/126 \
             parcel=126/126 inserts=126 removals=63 chunkSpan=23..953 unplaced_calls=2 \
             unplaced_now=2 unplaced_max_span=9 (calls/dispatched)"
        );
    }

    /// An absent external grid reports `unplaced_now=none`, and no unplaced insertion reports
    /// `unplaced_max_span=none`, exactly like `chunkSpan=none`.
    #[test]
    fn formatter_renders_absent_observations_as_none() {
        let summary = Summary {
            remove_calls: 0,
            remove_dispatched: 0,
            point_calls: 0,
            point_dispatched: 0,
            poly_calls: 0,
            poly_dispatched: 0,
            update_calls: 1,
            update_dispatched: 0,
            parcel_calls: 0,
            parcel_dispatched: 0,
            chunk_min: None,
            chunk_max: None,
            inserts: 0,
            removals: 0,
            unplaced_calls: 0,
            unplaced_now: None,
            unplaced_max_span: None,
        };
        assert_eq!(
            format_summary(&summary),
            "ZONING_GRID_PROBE remove=0/0 point=0/0 poly=0/0 update=1/0 parcel=0/0 inserts=0 \
             removals=0 chunkSpan=none unplaced_calls=0 unplaced_now=none unplaced_max_span=none \
             (calls/dispatched)"
        );
    }

    /// The span is rounded up in whole cells, so any span above the cell size reports at least two
    /// cells (the retail unplaced condition), and a non-measurable input reports nothing.
    #[test]
    fn span_in_cells_rounds_up_and_rejects_non_finite_measurements() {
        assert_eq!(span_in_cells(0.0, 0.0, 256.0), Some(0));
        assert_eq!(span_in_cells(1.0, 1.0, 256.0), Some(1));
        assert_eq!(span_in_cells(256.0, 10.0, 256.0), Some(1));
        assert_eq!(span_in_cells(256.5, 10.0, 256.0), Some(2));
        assert_eq!(span_in_cells(10.0, 512.0, 256.0), Some(2));
        assert_eq!(span_in_cells(1.0, 1.0, f32::NAN), None);
        assert_eq!(span_in_cells(1.0, 1.0, 0.0), None);
        assert_eq!(span_in_cells(f32::INFINITY, 1.0, 256.0), None);
        assert_eq!(span_in_cells(1.0, f32::NEG_INFINITY, 256.0), None);
    }

    /// Recording an unplaced insertion without a measurable span still counts it, and the reported
    /// maximum keeps the largest measured span.
    #[test]
    fn unplaced_counter_tracks_calls_and_the_largest_span() {
        let before = snapshot().unplaced_calls;
        record_unplaced_insert(Some(4));
        record_unplaced_insert(None);
        record_unplaced_insert(Some(2));
        let summary = snapshot();
        // The statics are process-wide and the test binary runs tests in parallel, so the delta is
        // a lower bound rather than an exact count.
        assert!(summary.unplaced_calls >= before + 3);
        assert!(summary.unplaced_max_span.is_some_and(|cells| cells >= 4));
    }
}
