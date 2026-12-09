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

/// RAII external chunk grid bound to one native `cZoningGrid` instance.
#[derive(Debug)]
pub struct ExternalZoningGrid {
    grid_side: u32,
    origin_x: f32,
    origin_z: f32,
    chunk_width: f32,
    chunks: Box<[ZoningChunkSlot]>,
    unplaced_parcels: ZoningChunkSlot,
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
