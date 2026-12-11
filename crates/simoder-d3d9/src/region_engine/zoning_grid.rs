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

    /// Quadrant of a spatial cell: `(cell_x % 2) | ((cell_y % 2) << 1)`.
    pub const fn quadrant(cell_x: u32, cell_y: u32) -> u32 {
        (cell_x % 2) | ((cell_y % 2) << 1)
    }

    /// Quadrant bit: `1 << (8 * sub_x + sub_y)`; a shift at or past bit 64 yields zero.
    ///
    /// `sub_x` is the **high** dimension of the 64-bit mask (one byte per sub-cell column), not a
    /// row-major column; see [`Self::point_mask`]. The shift is routed through [`Self::allshl`] so
    /// the clamped `sub_x = 8` case returns zero instead of overflowing the Rust shift.
    pub const fn bit(sub_x: u32, sub_y: u32) -> u64 {
        Self::allshl(Self::allshl(1, sub_y), 8u32.saturating_mul(sub_x))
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

    /// `PointQuery`'s query mask for the sub-cell containing the point:
    /// `1 << (8 * sub_x + sub_y)`.
    ///
    /// `PointQuery` (`0x0086_06DE`..`0x0086_06F5`) shifts `1` by the clamped sub-cell `Y`, then by
    /// `8 * sub_x` (the `lea ecx,[esi*8]` at `0x0086_06EA` feeds the second `__allshl`), and splits
    /// the 64-bit result into the `(mask_a, mask_b)` dword pair it tests the slot rasters against.
    /// The high shift dimension is the **sub-cell** X inside the point's chunk, never the chunk
    /// column: the chunk column only selects the walked chunks and the quadrant. With both
    /// coordinates clamped to `0..=8`, `sub_x = 8` shifts past bit 63 and retail's `__allshl`
    /// returns zero (the query point lies beyond its chunk, which only happens on the last
    /// saturating cell).
    pub const fn point_mask(sub_cell_x: u32, sub_cell_y: u32) -> (u32, u32) {
        let mask = Self::bit(sub_cell_x, sub_cell_y);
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
    /// The cell comes from the retail `Init` origin and `256 m` chunk width and **saturates** into
    /// `0..=grid_side - 1` like the retail write clamp (`0x0086_1794`, `cmp eax, 6`), so a parcel
    /// on the east/south edge strip lands in the last chunk and one west/north of the origin lands
    /// in chunk 0. `None` only for a degenerate grid; the off-grid store is reserved for the
    /// oversized-AABB branch (`0x0086_2098`).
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

    /// Retail spatial cell of one world axis, before the signed clamp.
    ///
    /// Retail scales by `1 / step` (`0x0086_05D6`/`0x0086_05DD`), converts with `cvttss2si`
    /// (`0x0086_05EB`), and then applies the signed clamp. A non-finite or out-of-`i32` value makes
    /// `cvttss2si` yield `INT_MIN`, which the retail clamp folds to cell `0` — mirrored here. The
    /// result is negative west/north of the origin; the callers clamp it to their own bound.
    fn cell_index(&self, world: f32, origin: f32) -> i32 {
        let scaled = (world - origin) * (1.0 / self.chunk_width);
        if !scaled.is_finite() || scaled >= 2_147_483_648.0 {
            i32::MIN
        } else {
            scaled as i32
        }
    }

    /// Saturate an unclamped spatial cell to `0..=high`, like retail's signed clamp pair.
    fn clamp_cell(cell: i32, high: u32) -> u32 {
        cell.clamp(0, high as i32) as u32
    }

    /// Map world `(x, z)` to the saturating **insert** cell.
    ///
    /// Retail `AddOrUpdateParcel` clamps the write cell to `0..6` (`0x0086_1794`, `cmp eax, 6`)
    /// instead of rejecting a coordinate outside the finite grid; the external grid generalises the
    /// bound to the profile's chunk count. Returns `None` only for a degenerate grid with no chunks.
    pub fn world_to_chunk_checked(&self, x: f32, z: f32) -> Option<(u32, u32)> {
        if self.grid_side == 0 {
            return None;
        }
        let high = self.grid_side - 1;
        Some((
            Self::clamp_cell(self.cell_index(x, self.origin_x), high),
            Self::clamp_cell(self.cell_index(z, self.origin_z), high),
        ))
    }

    /// Map world `(x, z)` to the saturating **query** cell.
    ///
    /// Retail `PointQuery` clamps the query cell to `0..7` (`0x0086_05EF`, `cmp eax, 7`), one more
    /// than the write bound: the last spatial unit belongs to the first quadrant of the last chunk
    /// and the chunk walk skips it. `None` only for a degenerate grid with no chunks.
    fn world_to_query_cell(&self, x: f32, z: f32) -> Option<(u32, u32)> {
        if self.grid_side == 0 {
            return None;
        }
        Some((
            Self::clamp_cell(self.cell_index(x, self.origin_x), self.grid_side),
            Self::clamp_cell(self.cell_index(z, self.origin_z), self.grid_side),
        ))
    }

    /// Compute linear chunk index `cz * grid_side + cx` for `(cx, cz)`.
    pub fn chunk_index(&self, cx: u32, cz: u32) -> Option<usize> {
        if cx < self.grid_side && cz < self.grid_side {
            Some((cz as usize) * (self.grid_side as usize) + (cx as usize))
        } else {
            None
        }
    }

    /// Compute every chunk index the retail raster walk can reach for a world-space AABB.
    ///
    /// Retail `PolyQuery` / `ParcelQuery` rasterise the polygon into spatial cells
    /// (`cell = clamp(trunc((c - origin) / step), 0, 7)`, `0x0086_0FBF`..`0x0086_105D`) and, for
    /// every covered cell, walk the `cell - 1 ..= cell` chunk window on both axes while skipping
    /// indices `>= 7` (`0x0086_14A0`..`0x0086_159B`). This returns the union of those windows for
    /// the AABB's cell span — `max(lo - 1, 0) ..= min(hi, grid_side - 1)` — clipped to the grid.
    /// The coordinates saturate exactly like the retail clamp, so an AABB west/north of the origin
    /// folds into cell 0 and one east/south of the last spatial unit folds into the last chunk.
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
        let (Some((cell_x0, cell_z0)), Some((cell_x1, cell_z1))) = (
            self.world_to_query_cell(lo_x, lo_z),
            self.world_to_query_cell(hi_x, hi_z),
        ) else {
            return Vec::new();
        };
        let last_chunk = self.grid_side - 1;
        let cx0 = cell_x0.saturating_sub(1);
        let cx1 = cell_x1.min(last_chunk);
        let cz0 = cell_z0.saturating_sub(1);
        let cz1 = cell_z1.min(last_chunk);
        if cx0 > cx1 || cz0 > cz1 {
            return Vec::new();
        }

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

    /// The retail `2 × 2` chunk neighbourhood around a query cell, clipped to the grid.
    ///
    /// Retail `PointQuery` (and `PolyQuery`) walks `cell - 1 ..= cell` on both axes — at most four
    /// chunks — and skips every index `>= 7` because the inline array has seven buckets per axis
    /// (`0x0086_0720` / `0x0086_07EA`). The external grid generalises the skip to
    /// `>= grid_side`, so the last spatial unit (`cell == grid_side`) only visits the last chunk
    /// with the odd quadrant. The query cell is clamped to `0..=grid_side` first.
    pub fn chunk_neighborhood(&self, cell_x: u32, cell_z: u32) -> Vec<usize> {
        let mut out = Vec::with_capacity(4);
        if self.grid_side == 0 {
            return out;
        }
        let cell_x = cell_x.min(self.grid_side);
        let cell_z = cell_z.min(self.grid_side);
        let last_chunk = self.grid_side - 1;
        for z in cell_z.saturating_sub(1)..=cell_z {
            if z > last_chunk {
                continue;
            }
            let row = (z as usize) * (self.grid_side as usize);
            for x in cell_x.saturating_sub(1)..=cell_x {
                if x > last_chunk {
                    continue;
                }
                out.push(row + (x as usize));
            }
        }
        out
    }

    /// Collect up to `max` parcel keys whose quadrant raster intersects the point mask.
    ///
    /// Mirrors retail `PointQuery` (`0x0086_05A0`): map the point to its spatial cell, derive the
    /// quadrant and the 64-bit mask from the **sub-cell** offset inside that chunk
    /// (`0x0086_067F`..`0x0086_06F5`), walk the `2 × 2` chunk neighbourhood, and for every used
    /// slot record test `(links[quadrant*2] & mask_a) | (links[quadrant*2+1] & mask_b)`. A non-zero
    /// result appends the parcel key.
    pub fn point_query(&self, x: f32, z: f32, out: &mut Vec<u32>, max: usize) -> usize {
        out.clear();
        if max == 0 || self.grid_side == 0 {
            return 0;
        }
        let Some((cell_x, cell_z)) = self.world_to_query_cell(x, z) else {
            return 0;
        };
        let quadrant = RasterMasks::quadrant(cell_x, cell_z) as usize;
        let sub_x = sub_cell_index(
            (x - self.origin_x) - (cell_x as f32) * self.chunk_width,
            self.chunk_width,
        );
        let sub_y = sub_cell_index(
            (z - self.origin_z) - (cell_z as f32) * self.chunk_width,
            self.chunk_width,
        );
        let (mask_a, mask_b) = RasterMasks::point_mask(sub_x, sub_y);
        for chunk_index in self.chunk_neighborhood(cell_x, cell_z) {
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

/// The retail sub-cell index inside the clamped spatial cell: `trunc(offset / (chunk_width / 8))`,
/// clamped `0..=8`.
///
/// `PointQuery` multiplies the residual offset by the fixed `1/32` scale at `[0xD041F8]`
/// (`0x0086_067F`), i.e. one of eight sub-cells for the `256 m` chunk; `chunk_width / 8` is that
/// same divisor, kept derived from the chunk width so it stays consistent with the retail step.
/// The clamp mirrors the `cmp eax, 8` guard (`0x0086_0695`). Non-finite residuals map to `0`, the
/// cell the retail `cvttss2si` + signed clamp would produce.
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

    /// Total element count of every live external grid's off-grid (unplaced) store.
    ///
    /// `zoning-grid-probe` only: the probe summary reports this as `unplaced_now`, the analogue of
    /// the retail `mUnplacedParcels` element count at `[cZoningGrid + 0x6F4]` (see
    /// [`super::zoning_grid_probe_sites`]). `None` while no external grid is owned, so a vanilla
    /// `2048 m` city never reports an unplaced length it does not have.
    #[cfg(feature = "zoning-grid-probe")]
    pub fn unplaced_element_count(&self) -> Option<usize> {
        let guard = self.grids.lock();
        if guard.is_empty() {
            return None;
        }
        Some(
            guard
                .values()
                .map(|grid| grid.unplaced_slots().len())
                .sum(),
        )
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

    /// The query mask is built from the **sub-cell** X, not the chunk column.
    ///
    /// This is the regression test for the zero-hit bug: with the chunk column as the high shift
    /// dimension, every column `>= 8` shifted past bit 63 and produced a zero mask, so no record in
    /// the eastern three quarters of an `8 km` city could ever match. Every sub-cell column that can
    /// be derived from a `256 m` chunk (`0..7`) must produce a non-zero mask, and only the clamped
    /// far edge (`sub_x = 8`) reproduces retail's `__allshl` zero.
    #[test]
    fn point_mask_is_built_from_the_sub_cell_x() {
        assert_eq!(RasterMasks::point_mask(0, 0), (1, 0));
        assert_eq!(RasterMasks::point_mask(0, 7), (0x80, 0));
        assert_eq!(RasterMasks::point_mask(3, 7), (1 << 31, 0));
        // Sub-cell column 7 is adjacent to the clamped 8: its byte sits in the high dword.
        assert_eq!(RasterMasks::point_mask(7, 0), (0, 1 << 24));
        assert_eq!(RasterMasks::point_mask(7, 7), (0, 1 << 31));
        for sub_x in 0..8 {
            for sub_y in 0..8 {
                assert_ne!(
                    RasterMasks::point_mask(sub_x, sub_y),
                    (0, 0),
                    "sub-cell ({sub_x}, {sub_y}) must produce a non-zero mask"
                );
            }
        }
        // `sub_x = 8` is beyond the last sub-cell: retail clamps it and `__allshl` yields zero.
        assert_eq!(RasterMasks::point_mask(8, 0), (0, 0));
        assert_eq!(RasterMasks::point_mask(8, 8), (0, 0));
    }

    /// The point-query neighbourhood is the retail clipped `2 × 2` of chunks.
    #[test]
    fn point_query_neighbourhood_is_the_clipped_two_by_two() {
        let profile = CityDimensionProfile::new(4096, 256, 512, 512, 2048).unwrap();
        let grid = ExternalZoningGrid::new(-1024.0, -1024.0, &profile);
        assert_eq!(grid.grid_side(), 15);
        // Cell 0 has no `cell - 1` predecessor: only chunk 0 is walked.
        assert_eq!(grid.chunk_neighborhood(0, 0), vec![0]);
        // An interior cell walks `cell - 1 ..= cell` on both axes (4 chunks, including the
        // lower-left diagonal), never `cell + 1`.
        assert_eq!(
            grid.chunk_neighborhood(7, 7),
            vec![6 * 15 + 6, 6 * 15 + 7, 7 * 15 + 6, 7 * 15 + 7]
        );
        // The last spatial unit (cell 15) belongs to the odd quadrant of chunk 14; the walk skips
        // every cell index >= 15.
        assert_eq!(grid.chunk_neighborhood(15, 15), vec![14 * 15 + 14]);
        assert_eq!(grid.chunk_neighborhood(15, 0), vec![14]);
        // Cells beyond the grid saturate to the last spatial unit.
        assert_eq!(grid.chunk_neighborhood(99, 99), vec![14 * 15 + 14]);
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
        // A point beyond the grid saturates to the last spatial cell, where the sub-cell offset is
        // clamped to 8 and the retail mask is zero, so nothing is collected.
        assert_eq!(grid.point_query(1_000_000.0, 1_000_000.0, &mut out, 8), 0);
    }

    /// A query in chunk column `>= 8` still matches: the mask must not use the chunk column.
    ///
    /// With the city origin at `-4096` (`8 km`) every point with `x > -2048` sits in a chunk column
    /// of 8 or more, i.e. most of the city; before the fix those queries returned no hits at all.
    #[test]
    fn point_query_hits_chunk_columns_past_eight() {
        let profile = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap();
        let mut grid = ExternalZoningGrid::new(-4096.0, -4096.0, &profile);
        assert_eq!(grid.grid_side(), 31);
        for column in [8u32, 15, 20, 30] {
            let x = -4096.0 + column as f32 * 256.0 + 100.0;
            let z = -4096.0 + 3.0 * 256.0 + 100.0;
            let key = 0x1000 + column;
            let (chunk, _) = grid.insert_world(key, x, z).expect("inside the grid");
            assert_eq!(chunk, 3 * 31 + column as usize);
            let mut out = Vec::new();
            assert_eq!(grid.point_query(x, z, &mut out, 8), 1, "column {column}");
            assert_eq!(out, vec![key], "column {column}");
        }
    }

    /// The query at a non-zero sub-cell derives the mask from the point's offset inside the chunk.
    #[test]
    fn point_query_hits_at_a_non_zero_sub_cell() {
        let profile = CityDimensionProfile::new(4096, 256, 512, 512, 2048).unwrap();
        let mut grid = ExternalZoningGrid::new(-1024.0, -1024.0, &profile);
        let x = -1024.0 + 2.0 * 256.0 + 100.0;
        let z = -1024.0 + 3.0 * 256.0 + 100.0;
        let (chunk, _) = grid.insert_world(0x55, x, z).expect("inside the grid");
        assert_eq!(chunk, 3 * 15 + 2);
        let mut out = Vec::new();
        assert_eq!(grid.point_query(x, z, &mut out, 8), 1);
        assert_eq!(out, vec![0x55]);
    }

    /// The walk is the retail `2 × 2` (`cell - 1 ..= cell`) window, never `cell + 1`.
    ///
    /// A record in the lower-left diagonal chunk is returned (retail walks it) while records in the
    /// east, south and south-east chunks are not. At cell 0 there is no lower neighbour at all, so a
    /// record in the `(1, 1)` diagonal chunk must not be returned.
    #[test]
    fn point_query_walks_only_the_two_by_two_window() {
        let profile = CityDimensionProfile::new(4096, 256, 512, 512, 2048).unwrap();
        let mut grid = ExternalZoningGrid::new(-1024.0, -1024.0, &profile);
        let point = |cx: f32, cz: f32| (-1024.0 + cx * 256.0 + 10.0, -1024.0 + cz * 256.0 + 10.0);
        let cells = [
            (4.0, 4.0),
            (4.0, 5.0),
            (5.0, 4.0),
            (5.0, 5.0),
            (6.0, 5.0),
            (5.0, 6.0),
            (6.0, 6.0),
        ];
        for (key, (cx, cz)) in (0xA0u32..).zip(cells) {
            let (x, z) = point(cx, cz);
            grid.insert_world(key, x, z).expect("inside the grid");
        }
        let (x, z) = point(5.0, 5.0);
        let mut out = Vec::new();
        assert_eq!(grid.point_query(x, z, &mut out, 16), 4);
        out.sort_unstable();
        assert_eq!(out, vec![0xA0, 0xA1, 0xA2, 0xA3]);

        // Cell 0 has no `cell - 1` chunk: the (1, 1) diagonal is out of the walk.
        let mut corner = ExternalZoningGrid::new(-1024.0, -1024.0, &profile);
        let (x, z) = point(1.0, 1.0);
        corner.insert_world(0x11, x, z).expect("inside the grid");
        let (x, z) = point(0.0, 0.0);
        assert_eq!(corner.point_query(x, z, &mut out, 16), 0);
    }

    /// The insert cell saturates like the retail write clamp instead of leaving the parcel unplaced.
    ///
    /// Retail clamps the write cell to `0..6` (`0x0086_1794`); the external grid generalises that to
    /// `0..=grid_side - 1`, so an AABB minimum on the east/south strip lands in the last chunk and
    /// one west/north of the origin lands in chunk 0.
    #[test]
    fn insert_world_saturates_edge_strip_cells() {
        let profile = CityDimensionProfile::new(4096, 256, 512, 512, 2048).unwrap();
        let mut grid = ExternalZoningGrid::new(-1024.0, -1024.0, &profile);
        let east = -1024.0 + 15.0 * 256.0 + 100.0;
        let (east_chunk, _) = grid
            .insert_world(0xE1, east, east)
            .expect("the edge strip saturates into the last chunk");
        assert_eq!(east_chunk, 14 * 15 + 14);
        let (west_chunk, _) = grid
            .insert_world(0xE2, -1024.0 - 100.0, -1024.0 - 100.0)
            .expect("west of the origin saturates into chunk 0");
        assert_eq!(west_chunk, 0);
        let mut out = Vec::new();
        // A point inside the last chunk still finds the edge-strip parcel.
        let inside = -1024.0 + 14.0 * 256.0 + 100.0;
        assert_eq!(grid.point_query(inside, inside, &mut out, 8), 1);
        assert_eq!(out, vec![0xE1]);
        // A point west of the origin reaches chunk 0 and finds the clamped parcel.
        assert_eq!(grid.point_query(-1024.0 - 100.0, -1024.0 - 100.0, &mut out, 8), 1);
        assert_eq!(out, vec![0xE2]);
    }

    /// The polygon query's chunk rectangle uses the same saturating clamp and the retail
    /// `cell - 1 ..= cell` lower neighbourhood.
    #[test]
    fn poly_query_saturates_and_includes_the_lower_neighbourhood() {
        let profile = CityDimensionProfile::new(4096, 256, 512, 512, 2048).unwrap();
        let grid = ExternalZoningGrid::new(-1024.0, -1024.0, &profile);
        // A point AABB at cell (3, 3): retail walks cells (2, 2)..=(3, 3).
        let x = -1024.0 + 3.0 * 256.0 + 10.0;
        let indices = grid.query_rect_indices(x, x, x, x);
        assert_eq!(indices, vec![2 * 15 + 2, 2 * 15 + 3, 3 * 15 + 2, 3 * 15 + 3]);
        // An AABB entirely west/north of the origin saturates to cell 0 instead of an empty set.
        assert_eq!(grid.query_rect_indices(-1.0e9, -1.0e9, -1.0e9, -1.0e9), vec![0]);
        // An AABB east/south of the last spatial unit saturates to the last chunk.
        let edge = -1024.0 + 15.0 * 256.0 + 100.0;
        assert_eq!(grid.query_rect_indices(edge, edge, edge, edge), vec![14 * 15 + 14]);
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

    /// `zoning-grid-probe`: the manager reports the off-grid store length and `None` when no
    /// external grid is owned, so a vanilla city never claims an unplaced list it does not have.
    #[cfg(feature = "zoning-grid-probe")]
    #[test]
    fn unplaced_element_count_reports_the_off_grid_store() {
        let profile = CityDimensionProfile::new(4096, 256, 512, 512, 2048).unwrap();
        let manager = ZoningGridManager::new();
        assert_eq!(manager.unplaced_element_count(), None);
        assert_eq!(
            manager.allocate_for_grid(0x1234, -1024.0, -1024.0, &profile),
            Some(225)
        );
        assert_eq!(manager.unplaced_element_count(), Some(0));
        let slot = manager
            .with_grid_mut(0x1234, |grid| grid.insert_unplaced(0xAB))
            .unwrap();
        assert_eq!(slot, 0);
        manager
            .with_grid_mut(0x1234, |grid| grid.insert_unplaced(0xCD))
            .unwrap();
        assert_eq!(manager.unplaced_element_count(), Some(2));
        assert!(manager.release_grid(0x1234));
        assert_eq!(manager.unplaced_element_count(), None);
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
        // A far point saturates into the last chunk like the retail write clamp.
        let (clamped, _) = grid
            .insert_world(0x78, 1.0e9, 1.0e9)
            .expect("saturates into the last chunk");
        assert_eq!(clamped, 14 * 15 + 14);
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
