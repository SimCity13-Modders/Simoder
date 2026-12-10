#![forbid(unsafe_code)]

//! Rust-managed RAII external chunk storage for `SC::cZoningGrid`.
//!
//! Vanilla `2048 m` cities use the stock inline `7×7 = 49` chunk array (`36` bytes/chunk)
//! at `[cZoningGrid + 0x00]` — `49 × 36 = 0x6E4`, the offset the constructor stores its walk
//! terminator at. Expanded cities (`4096 m`..`32 768 m`) allocate an external
//! `(side_meters / 256 - 1)²` chunk buffer (`15×15`..`127×127 = 16 129` chunks, ~567 KiB)
//! owned by [`ZoningGridManager`] and deterministically freed on `cZoningGrid::Shutdown` /
//! `~cZoningGame`.
//!
//! # Consumption stage
//!
//! The accessor surface below is the deferred-consumer seam mandated by `MiamiCenter/Simoder#32`
//! item 3: the `Init`/`Shutdown` detours really allocate and release these buffers, while the five
//! `cZoningGrid` inner consumers only start reading them once
//! [`super::ZONING_GRID_INNER_DISPATCH`] becomes `true`. Until then the accessors are exercised by
//! [`super`]'s integration tests, not by live game code.

use std::collections::BTreeMap;

use parking_lot::Mutex;

use super::profile::{CityDimensionProfile, ZONING_CHUNK_WIDTH_METERS};

/// Single `cZoningGrid` chunk slot (`36` bytes, `83 C6 24` stride in `0x008608C0`).
///
/// Retail addresses the slot as a pair of guest vectors plus a count, so the fields mirror that
/// layout instead of hiding it behind opaque words. `0x0086_0840` initialises every slot by
/// calling `clear` (`0x0062_3440`: `end = begin`, `count = 0`) and then emptying the second vector,
/// which pins `aux_*` to `+0x00`/`+0x04`/`+0x08` and [`Self::begin`]/[`Self::end`]/[`Self::capacity`]
/// to `+0x14`/`+0x18`/`+0x1C`. The element array the consumers walk is the second vector: each
/// element is `0x28` bytes with the object id at `+0x00` (`-1` when free).
///
/// Two words are never written by either initialiser, so their meaning is unproven: `reserved_0c`
/// at `+0x0C` sits between the two vectors and `reserved_20` at `+0x20` closes the slot. Guest
/// pointers stay `u32` because the target is `i686` and retail code reads this struct.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ZoningChunkSlot {
    /// First guest vector `begin` at `+0x00`.
    pub aux_begin: u32,
    /// First guest vector `end` at `+0x04`; `clear` resets it to [`Self::aux_begin`].
    pub aux_end: u32,
    /// First guest vector `capacity` at `+0x08`.
    pub aux_capacity: u32,
    /// Word at `+0x0C`, never written by the slot reset or by the constructor.
    pub reserved_0c: u32,
    /// Element count at `+0x10`; `clear` zeroes it.
    pub count: u32,
    /// Element vector `begin` at `+0x14`.
    pub begin: u32,
    /// Element vector `end` at `+0x18`.
    pub end: u32,
    /// Element vector `capacity` at `+0x1C`.
    pub capacity: u32,
    /// Word at `+0x20`, never written by the slot reset or by the constructor.
    pub reserved_20: u32,
}

const _: () = assert!(std::mem::size_of::<ZoningChunkSlot>() == 36);

/// One element of a chunk's element vector (`0x28` = 40 bytes).
///
/// `AddOrUpdateParcel` (`0x461854`) writes the parcel key at `+0x00`, a zero word at `+0x04`, and
/// `fill(slot + 8, -1, 8)` over the eight quadrant link words; `RemoveParcel` (`0x460551`) marks a
/// free slot by writing `-1` to `+0x00`. The `0x28` element stride is what the retail walkers use
/// (`mSlots + slot * 0x28`, `AddOrUpdateParcel` @ `0x46183D`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZoningSlotRecord {
    /// Parcel key at `+0x00`; `-1` marks a free slot.
    pub key: u32,
    /// Word at `+0x04`, zeroed on insert.
    pub reserved_04: u32,
    /// Eight quadrant link words at `+0x08`, initialized to `-1`.
    pub links: [i32; 8],
}

const _: () = assert!(std::mem::size_of::<ZoningSlotRecord>() == 40);

/// The six static 64-bit raster mask tables the retail zoning walkers index by quadrants.
///
/// Recovered from the live image (`MiamiCenter/Simoder#41`): four 9-entry tables and two 17-entry
/// shifted tables. `PolyQuery` reads `0xD2BB70` / `0xD2BBC0`; `AddOrUpdateParcel` reads `0xD2BC08`,
/// `0xD2BC90`, `0xD2BD18`, `0xD2BDA0`. Each lookup feeds the bit-set helper at `0x696C60` inside an
/// eight-step loop that accumulates a 64-bit quadrant mask.
pub struct RasterMasks;

impl RasterMasks {
    /// Descending mask table at `0xD2BB70` / `0xD2BC90`.
    pub const DESCENDING: [u64; 9] = [0xFF, 0xFE, 0xFC, 0xF8, 0xF0, 0xE0, 0xC0, 0x80, 0x00];
    /// Ascending mask table at `0xD2BBC0` / `0xD2BDA0`.
    pub const ASCENDING: [u64; 9] = [0x00, 0x01, 0x03, 0x07, 0x0F, 0x1F, 0x3F, 0x7F, 0xFF];
    /// Shifted descending table at `0xD2BC08` (nine leading `FF`, then `FE FC F8 …`).
    pub const DESCENDING_SHIFTED: [u64; 17] = [
        0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFE, 0xFC, 0xF8, 0xF0, 0xE0, 0xC0,
        0x80, 0x00,
    ];
    /// Shifted ascending table at `0xD2BD18` (nine leading zeros, then `01 03 07 …`).
    pub const ASCENDING_SHIFTED: [u64; 17] = [
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x03, 0x07, 0x0F, 0x1F, 0x3F,
        0x7F, 0xFF,
    ];

    /// Quadrant of a cell: `(cell_x % 2) | ((cell_y % 2) << 1)`.
    pub const fn quadrant(cell_x: u32, cell_y: u32) -> u32 {
        (cell_x % 2) | ((cell_y % 2) << 1)
    }

    /// Quadrant bit: `1 << sub_y << (8 * sub_x)`.
    pub const fn bit(sub_x: u32, sub_y: u32) -> u64 {
        1u64 << sub_y << (8 * sub_x)
    }

    /// The retail 64-bit shift helper (`__allshl` at VA `0xA96C60` / RVA `0x696C60`).
    ///
    /// `PointQuery` calls it to build its quadrant masks from `(EDX:EAX) << CL`; a count at or above
    /// 64 yields zero, exactly like the helper's `jae` branch.
    pub const fn allshl(value: u64, count: u32) -> u64 {
        if count >= 64 {
            0
        } else {
            value << count
        }
    }

    /// `PointQuery`'s query mask for a cell and sub-cell: `1 << (cellX * 8 + subCellY)`.
    ///
    /// `PointQuery` (`0x4606DE`..`0x4606F1`) shifts `1` by the clamped sub-cell Y, then by
    /// `cellX * 8`, and splits the 64-bit result into the `(maskA, maskB)` dword pair it tests the
    /// slot rasters against.
    pub const fn point_mask(cell_x: u32, sub_cell_y: u32) -> (u32, u32) {
        let mask = Self::allshl(Self::allshl(1, sub_cell_y), cell_x * 8);
        (mask as u32, (mask >> 32) as u32)
    }
}

/// Rust model of one chunk's element vector plus its free list.
///
/// Retail keeps the element vector at `chunk + 0x14` (`mSlots`, `0x28`-byte [`ZoningSlotRecord`]
/// elements) with the count at `chunk + 0x10`, and allocates/frees through the chunk helpers
/// `0x223280` (alloc → slot index) and `0x223480` (free(chunk, slot)). A freed element keeps its
/// slot with `key = -1` so an index stays stable (`RemoveParcel` @ `0x460551`).
#[derive(Debug, Clone, Default)]
pub struct ChunkSlotStore {
    records: Vec<ZoningSlotRecord>,
    free: Vec<u32>,
}

impl ChunkSlotStore {
    /// Create an empty store.
    pub const fn new() -> Self {
        Self {
            records: Vec::new(),
            free: Vec::new(),
        }
    }

    /// Number of element records, used and freed.
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// Whether the store holds no records.
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// Allocate a slot for `key`: reuse a freed index when available, otherwise append a fresh one.
    ///
    /// A new element is exactly the retail insert shape — key at `+0x00`, zero at `+0x04`, and eight
    /// `-1` link words (`AddOrUpdateParcel` @ `0x461854` / `0x46185D`).
    pub fn alloc(&mut self, key: u32) -> u32 {
        let fresh = ZoningSlotRecord {
            key,
            reserved_04: 0,
            links: [-1; 8],
        };
        if let Some(slot) = self.free.pop() {
            self.records[slot as usize] = fresh;
            slot
        } else {
            let slot = self.records.len() as u32;
            self.records.push(fresh);
            slot
        }
    }

    /// Free `slot`, keeping its index stable and reusable (`RemoveParcel` @ `0x460551`).
    ///
    /// Returns `false` when the slot is absent or already free.
    pub fn free(&mut self, slot: u32) -> bool {
        let Some(record) = self.records.get_mut(slot as usize) else {
            return false;
        };
        if record.key == u32::MAX {
            return false;
        }
        record.key = u32::MAX;
        record.reserved_04 = 0;
        record.links = [-1; 8];
        self.free.push(slot);
        true
    }

    /// Record at `slot`, if present.
    pub fn record(&self, slot: u32) -> Option<&ZoningSlotRecord> {
        self.records.get(slot as usize)
    }

    /// Mutable record at `slot`, if present.
    pub fn record_mut(&mut self, slot: u32) -> Option<&mut ZoningSlotRecord> {
        self.records.get_mut(slot as usize)
    }

    /// Number of reusable free slots.
    pub fn free_len(&self) -> usize {
        self.free.len()
    }
}

/// RAII external chunk grid bound to one native `cZoningGrid` instance.
#[derive(Debug)]
pub struct ExternalZoningGrid {
    grid_side: u32,
    origin_x: f32,
    origin_z: f32,
    chunk_width: f32,
    chunks: Box<[ZoningChunkSlot]>,
    unplaced_parcels: ZoningChunkSlot,
    slot_stores: Box<[ChunkSlotStore]>,
    unplaced_slots: ChunkSlotStore,
}

impl ExternalZoningGrid {
    /// Allocate zero-initialized external chunk storage for `profile` anchored at `(origin_x, origin_z)`.
    pub fn new(origin_x: f32, origin_z: f32, profile: &CityDimensionProfile) -> Self {
        let grid_side = profile.chunk_grid_side();
        let count = profile.chunk_count();
        Self {
            grid_side,
            origin_x: if origin_x.is_finite() { origin_x } else { 0.0 },
            origin_z: if origin_z.is_finite() { origin_z } else { 0.0 },
            chunk_width: ZONING_CHUNK_WIDTH_METERS as f32,
            chunks: vec![ZoningChunkSlot::default(); count].into_boxed_slice(),
            unplaced_parcels: ZoningChunkSlot::default(),
            slot_stores: (0..count)
                .map(|_| ChunkSlotStore::new())
                .collect::<Vec<_>>()
                .into_boxed_slice(),
            unplaced_slots: ChunkSlotStore::new(),
        }
    }

    /// Number of chunks along one grid axis (`(side_meters / 256) - 1`).
    pub const fn grid_side(&self) -> u32 {
        self.grid_side
    }

    /// Total allocated chunk slots (`grid_side²`).
    pub fn chunk_count(&self) -> usize {
        self.chunks.len()
    }

    /// Total heap byte footprint of the chunk buffer.
    pub fn byte_size(&self) -> usize {
        std::mem::size_of_val(&*self.chunks)
    }

    /// Mutable slice of all allocated [`ZoningChunkSlot`] entries.
    pub fn chunks_mut(&mut self) -> &mut [ZoningChunkSlot] {
        &mut self.chunks
    }

    /// Shared slice of all allocated [`ZoningChunkSlot`] entries.
    pub fn chunks(&self) -> &[ZoningChunkSlot] {
        &self.chunks
    }

    /// Fallback slot for parcels outside the finite grid bounds.
    pub fn unplaced_parcels_mut(&mut self) -> &mut ZoningChunkSlot {
        &mut self.unplaced_parcels
    }

    /// Element store of `chunk_index`, if it is inside the grid.
    pub fn slot_store(&self, chunk_index: usize) -> Option<&ChunkSlotStore> {
        self.slot_stores.get(chunk_index)
    }

    /// Mutable element store of `chunk_index`, if it is inside the grid.
    pub fn slot_store_mut(&mut self, chunk_index: usize) -> Option<&mut ChunkSlotStore> {
        self.slot_stores.get_mut(chunk_index)
    }

    /// Element store of the off-grid (oversized) parcels.
    pub fn unplaced_slots(&self) -> &ChunkSlotStore {
        &self.unplaced_slots
    }

    /// Insert `key` into the chunk store at `chunk_index`, returning its slot.
    ///
    /// This is the retail place step: `AddOrUpdateParcel` allocates a slot in the target chunk
    /// (`0x223280`), writes the parcel key and the eight `-1` raster links, and stores the slot in
    /// `cLotParcel::mSlot`. `None` means `chunk_index` is outside the grid.
    pub fn insert_at(&mut self, chunk_index: usize, key: u32) -> Option<u32> {
        self.slot_store_mut(chunk_index)
            .map(|store| store.alloc(key))
    }

    /// Insert `key` into the off-grid store used for parcels larger than one chunk.
    ///
    /// `AddOrUpdateParcel`'s oversized branch (`0x462098`) allocates on `mUnplacedParcels` instead.
    pub fn insert_unplaced(&mut self, key: u32) -> u32 {
        self.unplaced_slots_mut().alloc(key)
    }

    /// Place `key` at world `(x, z)` into its chunk, returning `(chunk index, slot)`.
    ///
    /// The cell comes from the retail `Init` origin and `256 m` chunk width; a point outside the
    /// finite grid returns `None` (the caller uses [`Self::insert_unplaced`] for that case).
    pub fn insert_world(&mut self, key: u32, x: f32, z: f32) -> Option<(usize, u32)> {
        let (cx, cz) = self.world_to_chunk_checked(x, z)?;
        let chunk = self.chunk_index(cx, cz)?;
        let slot = self.insert_at(chunk, key)?;
        Some((chunk, slot))
    }

    /// Collect up to `max` parcel keys in the chunks overlapped by the polygon's AABB.
    ///
    /// Retail `PolyQuery` (`0x460C10`) takes the polygon points (`this`, `const Vec2*`, `count`,
    /// `max_results`, `out`; `ret 16`), derives their AABB, walks the overlapped raster chunks and
    /// tests each slot against the quadrant mask. The raster is a conservative filter — retail
    /// inserts seed the links with `-1` — so this implementation returns every used record of the
    /// overlapped chunks and the caller applies the precise polygon test.
    pub fn poly_query(&self, points: &[(f32, f32)], out: &mut Vec<u32>, max: usize) -> usize {
        out.clear();
        if points.is_empty() || max == 0 || self.grid_side == 0 {
            return 0;
        }
        let (mut min_x, mut min_z, mut max_x, mut max_z) = (
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        );
        for (x, z) in points {
            if !x.is_finite() || !z.is_finite() {
                return 0;
            }
            min_x = min_x.min(*x);
            min_z = min_z.min(*z);
            max_x = max_x.max(*x);
            max_z = max_z.max(*z);
        }
        for chunk in self.query_rect_indices(min_x, min_z, max_x, max_z) {
            let Some(store) = self.slot_store(chunk) else {
                continue;
            };
            for slot in 0..store.len() as u32 {
                let Some(record) = store.record(slot) else {
                    continue;
                };
                if record.key == u32::MAX {
                    continue;
                }
                out.push(record.key);
                if out.len() >= max {
                    return out.len();
                }
            }
        }
        out.len()
    }

    /// Mutable element store of the off-grid (oversized) parcels.
    pub fn unplaced_slots_mut(&mut self) -> &mut ChunkSlotStore {
        &mut self.unplaced_slots
    }

    /// Map world `(x, z)` to `(cx, cz)` if inside `[0, grid_side)`.
    pub fn world_to_chunk_checked(&self, x: f32, z: f32) -> Option<(u32, u32)> {
        if !x.is_finite() || !z.is_finite() || !self.origin_x.is_finite() || !self.origin_z.is_finite() {
            return None;
        }
        let fx = ((x - self.origin_x) / self.chunk_width).floor();
        let fz = ((z - self.origin_z) / self.chunk_width).floor();
        if fx < 0.0 || fz < 0.0 {
            return None;
        }
        let cx = fx as u32;
        let cz = fz as u32;
        if cx < self.grid_side && cz < self.grid_side {
            Some((cx, cz))
        } else {
            None
        }
    }

    /// Compute linear chunk index `cz * grid_side + cx` for `(cx, cz)`.
    pub fn chunk_index(&self, cx: u32, cz: u32) -> Option<usize> {
        if cx < self.grid_side && cz < self.grid_side {
            Some((cz as usize) * (self.grid_side as usize) + (cx as usize))
        } else {
            None
        }
    }

    /// Compute all chunk indices overlapped by a world-space AABB, safely clamping
    /// oversized temporary queries used by `PolyQuery` and `ParcelQuery`.
    pub fn query_rect_indices(
        &self,
        min_x: f32,
        min_z: f32,
        max_x: f32,
        max_z: f32,
    ) -> Vec<usize> {
        if self.grid_side == 0
            || !min_x.is_finite()
            || !min_z.is_finite()
            || !max_x.is_finite()
            || !max_z.is_finite()
        {
            return Vec::new();
        }
        let (lo_x, hi_x) = if min_x <= max_x { (min_x, max_x) } else { (max_x, min_x) };
        let (lo_z, hi_z) = if min_z <= max_z { (min_z, max_z) } else { (max_z, min_z) };

        let max_world_x = self.origin_x + (self.grid_side as f32) * self.chunk_width;
        let max_world_z = self.origin_z + (self.grid_side as f32) * self.chunk_width;
        if hi_x < self.origin_x || lo_x >= max_world_x || hi_z < self.origin_z || lo_z >= max_world_z
        {
            return Vec::new();
        }

        let last = (self.grid_side - 1) as f32;
        let cx0 = (((lo_x - self.origin_x) / self.chunk_width).floor()).clamp(0.0, last) as u32;
        let cx1 = (((hi_x - self.origin_x) / self.chunk_width).floor()).clamp(0.0, last) as u32;
        let cz0 = (((lo_z - self.origin_z) / self.chunk_width).floor()).clamp(0.0, last) as u32;
        let cz1 = (((hi_z - self.origin_z) / self.chunk_width).floor()).clamp(0.0, last) as u32;

        let span_x = (cx1 - cx0 + 1) as usize;
        let span_z = (cz1 - cz0 + 1) as usize;
        let mut out = Vec::with_capacity(span_x.saturating_mul(span_z));
        for cz in cz0..=cz1 {
            let row = (cz as usize) * (self.grid_side as usize);
            for cx in cx0..=cx1 {
                out.push(row + (cx as usize));
            }
        }
        out
    }

    /// The `3 × 3` chunk neighbourhood around `(cx, cz)`, clipped to the grid.
    ///
    /// Retail `PointQuery` walks `cell - 1 ..= cell + 1` on both axes and skips cells outside the
    /// grid (`cmp` guards in `0x460720` / `0x460760` bound the inline `0..=6` array); the external
    /// grid clips to `0..grid_side-1` instead.
    pub fn chunk_neighborhood(&self, cx: u32, cz: u32) -> Vec<usize> {
        let mut out = Vec::with_capacity(9);
        if self.grid_side == 0 || cx >= self.grid_side || cz >= self.grid_side {
            return out;
        }
        let lo_x = cx.saturating_sub(1);
        let hi_x = (cx + 1).min(self.grid_side - 1);
        let lo_z = cz.saturating_sub(1);
        let hi_z = (cz + 1).min(self.grid_side - 1);
        for z in lo_z..=hi_z {
            let row = (z as usize) * (self.grid_side as usize);
            for x in lo_x..=hi_x {
                out.push(row + (x as usize));
            }
        }
        out
    }

    /// Collect up to `max` parcel keys whose quadrant raster intersects the point mask.
    ///
    /// Mirrors retail `PointQuery` (`0x4605A0`): map the point to its cell, derive the quadrant and
    /// the 64-bit query mask, walk the `3 × 3` chunk neighbourhood, and for every used slot record
    /// test `(links[quadrant*2] & maskA) | (links[quadrant*2+1] & maskB)`. A non-zero result appends
    /// the parcel key.
    pub fn point_query(&self, x: f32, z: f32, out: &mut Vec<u32>, max: usize) -> usize {
        out.clear();
        if max == 0 || self.grid_side == 0 {
            return 0;
        }
        let Some((cx, cz)) = self.world_to_chunk_checked(x, z) else {
            return 0;
        };
        let quadrant = RasterMasks::quadrant(cx, cz) as usize;
        let sub_cell_y = sub_cell_index(
            (z - self.origin_z) - (cz as f32) * self.chunk_width,
            self.chunk_width,
        );
        let (mask_a, mask_b) = RasterMasks::point_mask(cx, sub_cell_y);
        for chunk_index in self.chunk_neighborhood(cx, cz) {
            let Some(store) = self.slot_store(chunk_index) else {
                continue;
            };
            for slot in 0..store.len() as u32 {
                let Some(record) = store.record(slot) else {
                    continue;
                };
                if record.key == u32::MAX {
                    continue;
                }
                let low = record.links[quadrant * 2] as u32;
                let high = record.links[quadrant * 2 + 1] as u32;
                if (low & mask_a) | (high & mask_b) != 0 {
                    out.push(record.key);
                    if out.len() >= max {
                        return out.len();
                    }
                }
            }
        }
        out.len()
    }
}

/// The retail sub-cell index inside one chunk: `trunc(offset / (chunk_width / 8))`, clamped `0..=8`.
///
/// `PointQuery` scales the residual offset by `1/32` (`[0xD041F8]`) for a `256 m` chunk, i.e. one of
/// eight `32 m` sub-cells; the clamp mirrors its `cmp eax,8` guard.
fn sub_cell_index(offset: f32, chunk_width: f32) -> u32 {
    if !offset.is_finite() || !chunk_width.is_finite() || chunk_width <= 0.0 {
        return 0;
    }
    (offset / (chunk_width / 8.0))
        .trunc()
        .clamp(0.0, 8.0) as u32
}

/// Thread-safe owner of all active [`ExternalZoningGrid`] buffers keyed by native `cZoningGrid*`.
#[derive(Default)]
pub struct ZoningGridManager {
    grids: Mutex<BTreeMap<usize, ExternalZoningGrid>>,
}

impl ZoningGridManager {
    /// Create an empty manager.
    pub const fn new() -> Self {
        Self {
            grids: Mutex::new(BTreeMap::new()),
        }
    }

    /// Allocate or replace external chunk storage for `grid_ptr` using `profile`.
    ///
    /// Returns `None` without allocating when `profile.is_vanilla()` (`2048 m` uses the
    /// stock inline array).
    pub fn allocate_for_grid(
        &self,
        grid_ptr: usize,
        origin_x: f32,
        origin_z: f32,
        profile: &CityDimensionProfile,
    ) -> Option<usize> {
        if grid_ptr == 0 || profile.is_vanilla() {
            self.release_grid(grid_ptr);
            return None;
        }
        let grid = ExternalZoningGrid::new(origin_x, origin_z, profile);
        let count = grid.chunk_count();
        self.grids.lock().insert(grid_ptr, grid);
        Some(count)
    }

    /// Deterministically drop external chunk storage on `cZoningGrid::Shutdown` or `~cZoningGame`.
    pub fn release_grid(&self, grid_ptr: usize) -> bool {
        if grid_ptr == 0 {
            return false;
        }
        self.grids.lock().remove(&grid_ptr).is_some()
    }

    /// Borrow an external grid by `grid_ptr`.
    pub fn with_grid<R>(&self, grid_ptr: usize, f: impl FnOnce(&ExternalZoningGrid) -> R) -> Option<R> {
        let guard = self.grids.lock();
        guard.get(&grid_ptr).map(f)
    }

    /// Mutably borrow an external grid by `grid_ptr`.
    pub fn with_grid_mut<R>(
        &self,
        grid_ptr: usize,
        f: impl FnOnce(&mut ExternalZoningGrid) -> R,
    ) -> Option<R> {
        let mut guard = self.grids.lock();
        guard.get_mut(&grid_ptr).map(f)
    }

    /// Number of currently live external zoning grids.
    pub fn active_grid_count(&self) -> usize {
        self.grids.lock().len()
    }
}

#[cfg(test)]
mod raster_tests {
    use super::*;

    /// The recovered slot record is exactly the retail `0x28`-byte element layout.
    #[test]
    fn slot_record_matches_the_retail_element_layout() {
        assert_eq!(std::mem::size_of::<ZoningSlotRecord>(), 40);
        assert_eq!(std::mem::offset_of!(ZoningSlotRecord, key), 0);
        assert_eq!(std::mem::offset_of!(ZoningSlotRecord, reserved_04), 4);
        assert_eq!(std::mem::offset_of!(ZoningSlotRecord, links), 8);
        let record = ZoningSlotRecord {
            key: 7,
            reserved_04: 0,
            links: [-1; 8],
        };
        assert_eq!(record.key, 7);
        assert!(record.links.iter().all(|link| *link == -1));
    }

    /// The six raster tables are the recovered monotonic quadrant masks.
    #[test]
    fn raster_masks_are_the_recovered_monotonic_tables() {
        assert_eq!(RasterMasks::DESCENDING[0], 0xFF);
        assert_eq!(RasterMasks::DESCENDING[8], 0x00);
        assert!(RasterMasks::DESCENDING.windows(2).all(|w| w[0] >= w[1]));
        assert_eq!(RasterMasks::ASCENDING[0], 0x00);
        assert_eq!(RasterMasks::ASCENDING[8], 0xFF);
        assert!(RasterMasks::ASCENDING.windows(2).all(|w| w[0] <= w[1]));
        assert!(
            RasterMasks::DESCENDING_SHIFTED[..9]
                .iter()
                .all(|mask| *mask == 0xFF)
        );
        assert_eq!(RasterMasks::DESCENDING_SHIFTED[16], 0x00);
        assert!(
            RasterMasks::ASCENDING_SHIFTED[..9]
                .iter()
                .all(|mask| *mask == 0x00)
        );
        assert_eq!(RasterMasks::ASCENDING_SHIFTED[16], 0xFF);
    }

    /// The quadrant/bit routing is the formula pinned by `PointQuery`.
    #[test]
    fn quadrant_and_bit_routing_match_the_retail_formula() {
        assert_eq!(RasterMasks::quadrant(0, 0), 0);
        assert_eq!(RasterMasks::quadrant(1, 0), 1);
        assert_eq!(RasterMasks::quadrant(0, 1), 2);
        assert_eq!(RasterMasks::quadrant(1, 1), 3);
        assert_eq!(RasterMasks::bit(0, 0), 1);
        assert_eq!(RasterMasks::bit(0, 7), 0x80);
        assert_eq!(RasterMasks::bit(1, 0), 0x100);
        assert_eq!(RasterMasks::bit(3, 7), 1u64 << (8 * 3 + 7));
    }

    /// The recovered `__allshl` helper shifts a 64-bit mask and saturates to zero past 63.
    #[test]
    fn allshl_matches_the_retail_shift_helper() {
        assert_eq!(RasterMasks::allshl(1, 0), 1);
        assert_eq!(RasterMasks::allshl(1, 7), 0x80);
        assert_eq!(RasterMasks::allshl(1, 32), 1u64 << 32);
        assert_eq!(RasterMasks::allshl(1, 63), 1u64 << 63);
        assert_eq!(RasterMasks::allshl(0xFF, 64), 0);
        assert_eq!(RasterMasks::allshl(u64::MAX, 1000), 0);
    }

    /// Slot allocation reuses freed indices and keeps the retail insert shape.
    #[test]
    fn slot_store_reuses_freed_indices() {
        let mut store = ChunkSlotStore::new();
        let first = store.alloc(11);
        let second = store.alloc(22);
        assert_eq!((first, second), (0, 1));
        assert_eq!(store.len(), 2);
        assert_eq!(store.record(first).unwrap().key, 11);
        assert!(
            store
                .record(first)
                .unwrap()
                .links
                .iter()
                .all(|link| *link == -1)
        );
        assert!(store.free(first));
        assert_eq!(store.record(first).unwrap().key, u32::MAX);
        assert_eq!(store.free_len(), 1);
        let third = store.alloc(33);
        assert_eq!(third, first, "a freed index is reused");
        assert_eq!(store.record(third).unwrap().key, 33);
        assert!(store.free(second));
        assert!(!store.free(second), "a double free is rejected");
        assert!(!store.free(9), "an absent slot is rejected");
    }

    /// The point-query neighbourhood is the clipped `3 × 3` of chunks.
    #[test]
    fn point_query_neighbourhood_is_the_clipped_three_by_three() {
        let profile = CityDimensionProfile::new(4096, 256, 512, 512, 2048).unwrap();
        let grid = ExternalZoningGrid::new(-1024.0, -1024.0, &profile);
        assert_eq!(grid.grid_side(), 15);
        assert_eq!(grid.chunk_neighborhood(0, 0), vec![0, 1, 15, 16]);
        assert_eq!(grid.chunk_neighborhood(7, 7).len(), 9);
        let corner = grid.chunk_neighborhood(14, 14);
        assert_eq!(corner.len(), 4);
        assert!(corner.contains(&224));
        assert!(grid.chunk_neighborhood(15, 0).is_empty());
    }

    /// The point query collects records whose quadrant raster intersects the point mask.
    #[test]
    fn point_query_collects_matching_records() {
        let profile = CityDimensionProfile::new(4096, 256, 512, 512, 2048).unwrap();
        let mut grid = ExternalZoningGrid::new(-1024.0, -1024.0, &profile);
        let store = grid.slot_store_mut(0).unwrap();
        let slot = store.alloc(0x1234);
        assert_eq!(store.record(slot).unwrap().links, [-1; 8]);
        let mut out = Vec::new();
        let count = grid.point_query(-1024.0 + 10.0, -1024.0 + 10.0, &mut out, 8);
        assert_eq!(count, 1);
        assert_eq!(out, vec![0x1234]);
        // A freed slot no longer matches.
        grid.slot_store_mut(0).unwrap().free(slot);
        assert_eq!(grid.point_query(-1024.0 + 10.0, -1024.0 + 10.0, &mut out, 8), 0);
        // Outside the grid there is nothing to collect.
        assert_eq!(grid.point_query(1_000_000.0, 1_000_000.0, &mut out, 8), 0);
    }

    /// The insert primitives place records in the target chunk or the off-grid store.
    #[test]
    fn insert_helpers_place_records_in_the_right_store() {
        let profile = CityDimensionProfile::new(4096, 256, 512, 512, 2048).unwrap();
        let mut grid = ExternalZoningGrid::new(-1024.0, -1024.0, &profile);
        let slot = grid.insert_at(5, 0xAB).expect("chunk 5 is inside the grid");
        assert_eq!(grid.slot_store(5).unwrap().record(slot).unwrap().key, 0xAB);
        assert!(grid.insert_at(999, 0xAB).is_none());
        let unplaced = grid.insert_unplaced(0xCD);
        assert_eq!(
            grid.unplaced_slots().record(unplaced).unwrap().key,
            0xCD
        );
    }

    /// Placing by world position lands the key in the chunk that contains it.
    #[test]
    fn insert_world_places_the_key_in_its_chunk() {
        let profile = CityDimensionProfile::new(4096, 256, 512, 512, 2048).unwrap();
        let mut grid = ExternalZoningGrid::new(-1024.0, -1024.0, &profile);
        let x = -1024.0 + 2.0 * 256.0 + 10.0;
        let z = -1024.0 + 3.0 * 256.0 + 10.0;
        let (chunk, slot) = grid.insert_world(0x77, x, z).expect("inside the grid");
        assert_eq!(chunk, 3 * 15 + 2);
        assert_eq!(
            grid.slot_store(chunk).unwrap().record(slot).unwrap().key,
            0x77
        );
        assert!(grid.insert_world(0x77, 1.0e9, 1.0e9).is_none());
    }

    /// The polygon query returns the used records of the overlapped chunks.
    #[test]
    fn poly_query_collects_the_overlapped_chunks() {
        let profile = CityDimensionProfile::new(4096, 256, 512, 512, 2048).unwrap();
        let mut grid = ExternalZoningGrid::new(-1024.0, -1024.0, &profile);
        let first = grid.insert_world(0xA1, -1024.0 + 20.0, -1024.0 + 20.0).unwrap();
        let second = grid.insert_world(0xB2, -1024.0 + 300.0, -1024.0 + 20.0).unwrap();
        assert_eq!(first.0, 0);
        assert_eq!(second.0, 1);
        let mut out = Vec::new();
        // A polygon covering only the first chunk.
        let count = grid.poly_query(
            &[(-1024.0, -1024.0), (-1024.0 + 100.0, -1024.0)],
            &mut out,
            16,
        );
        assert_eq!(count, 1);
        assert_eq!(out, vec![0xA1]);
        // A polygon covering both chunks.
        let count = grid.poly_query(
            &[(-1024.0, -1024.0), (-1024.0 + 600.0, -1024.0 + 100.0)],
            &mut out,
            16,
        );
        assert_eq!(count, 2);
        assert_eq!(out.len(), 2);
        // An empty polygon collects nothing.
        assert_eq!(grid.poly_query(&[], &mut out, 16), 0);
    }
}
