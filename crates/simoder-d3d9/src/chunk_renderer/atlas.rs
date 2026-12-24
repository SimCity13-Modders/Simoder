#![forbid(unsafe_code)]

//! Fixed-budget dual-ring chunk atlases, GPU `PageTableImage`, toroidal fallback window,
//! nearest-first dirty-chunk queue, and decoupled `controlMap4Cpu` physics contract.

use std::collections::{HashMap, HashSet, VecDeque};

use simoder_formats::{CityDimensionProfile, ResolvedRendererConfig};
use strum::{EnumString, IntoStaticStr, VariantArray};

use super::COARSE_FALLBACK_SIDE_PX;
use super::grid::{CHUNK_SIZE_METERS, ChunkCoord, ChunkGrid, ChunkRing, WorldBounds};

/// Bytes per RGBA8/BGRA8 texel (`D3DFMT_A8R8G8B8`).
pub const ATLAS_BYTES_PER_TEXEL: u64 = 4;

/// Chunked render-layer families unified by the `256 m` chunk renderer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, EnumString, IntoStaticStr, VariantArray)]
#[strum(serialize_all = "kebab-case", ascii_case_insensitive)]
pub enum ChunkLayerKind {
    /// Terrain control/flattening/mask family (`controlMapRT*`, `POINT` filtered, 0 px gutter).
    Control,
    /// Ground/bridge/lot decal & combined eco detail (`combinedEcoMapRT`/ground decals, `LINEAR`, 1 px gutter).
    DecalGround,
    /// Grass normal/color family (`grassXY*RT`, `LINEAR`, 1 px gutter).
    Grass,
    /// Roadbed & regional highway mask (`regionCityRoads`, `LINEAR`, 1 px gutter).
    Road,
}

impl ChunkLayerKind {
    /// Stable lowercase name for logs and telemetry.
    pub fn as_str(self) -> &'static str {
        self.into()
    }

    /// Zero-based index into fixed layer arrays (`0..4`).
    pub const fn index(self) -> usize {
        match self {
            Self::Control => 0,
            Self::DecalGround => 1,
            Self::Grass => 2,
            Self::Road => 3,
        }
    }

    /// Whether this family uses `LINEAR` filtering and therefore requires a 1-texel seam gutter.
    pub const fn needs_bilinear_gutter(self) -> bool {
        !matches!(self, Self::Control)
    }

    /// Whether this family benefits from the high-res `1.0 m/px` (`256 px/chunk`) Near Ring.
    pub const fn supports_near_high_res(self) -> bool {
        matches!(self, Self::DecalGround | Self::Road)
    }
}

/// Number of unified chunked layer families.
pub const CHUNK_LAYER_COUNT: usize = ChunkLayerKind::VARIANTS.len();

/// Pixel rectangle of one chunk slot inside its D3D9 atlas texture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AtlasSlotRect {
    /// Slot grid column (`0..slots_per_side`).
    pub slot_x: u16,
    /// Slot grid row (`0..slots_per_side`).
    pub slot_y: u16,
    /// Usable inner X origin in pixels (past the optional 1 px gutter).
    pub inner_x: u32,
    /// Usable inner Y origin in pixels (past the optional 1 px gutter).
    pub inner_y: u32,
    /// Usable inner edge in pixels (`128` or `256`).
    pub inner_side_px: u32,
    /// Full slot pitch in pixels (`inner_side_px + 2 * gutter_px`).
    pub pitch_px: u32,
}

/// Fixed geometry of one D3D9 chunk atlas texture (constant $O(1)$ regardless of city size).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkAtlasGeometry {
    /// Usable pixels per chunk edge (`128` @ `2.0 m/px` Vanilla, or `256` @ `1.0 m/px` Near High-Res).
    pub chunk_inner_px: u32,
    /// Duplicated edge border in pixels (`0` for `POINT`, `1` for `LINEAR`).
    pub gutter_px: u32,
    /// Number of slots along one atlas edge (power of two, e.g. `8` or `16`).
    pub slots_per_side: u16,
    /// Total D3D9 texture edge in pixels (power of two, `<= 4096` for x86 VRAM safety).
    pub texture_side_px: u32,
}

impl ChunkAtlasGeometry {
    /// Compute the largest power-of-two atlas geometry that fits `budget_bytes` (capped at `4096²`).
    pub fn fit_budget(chunk_inner_px: u32, gutter_px: u32, budget_bytes: u64) -> Self {
        let pitch = chunk_inner_px + 2 * gutter_px;
        // Pick the largest power-of-two texture side in [512, 4096] that fits budget_bytes.
        let mut texture_side_px = 512u32;
        for candidate in [4096u32, 2048, 1024, 512] {
            let bytes = u64::from(candidate) * u64::from(candidate) * ATLAS_BYTES_PER_TEXEL;
            if bytes <= budget_bytes && candidate >= pitch {
                texture_side_px = candidate;
                break;
            }
        }
        let slots_per_side = (texture_side_px / pitch).max(1) as u16;
        Self {
            chunk_inner_px,
            gutter_px,
            slots_per_side,
            texture_side_px,
        }
    }

    /// Total number of resident chunk slots this atlas holds simultaneously.
    pub const fn capacity_slots(self) -> usize {
        (self.slots_per_side as usize) * (self.slots_per_side as usize)
    }

    /// Total RGBA8 GPU bytes occupied by this atlas texture.
    pub const fn vram_bytes(self) -> u64 {
        (self.texture_side_px as u64) * (self.texture_side_px as u64) * ATLAS_BYTES_PER_TEXEL
    }

    /// Pitch of one slot in pixels (`chunk_inner_px + 2 * gutter_px`).
    pub const fn slot_pitch_px(self) -> u32 {
        self.chunk_inner_px + 2 * self.gutter_px
    }

    /// Compute the pixel rectangle for flat slot index `slot_index` (`0..capacity_slots()`).
    pub fn slot_rect(self, slot_index: usize) -> Option<AtlasSlotRect> {
        if slot_index >= self.capacity_slots() {
            return None;
        }
        let pitch = self.slot_pitch_px();
        let cols = usize::from(self.slots_per_side);
        let slot_x = (slot_index % cols) as u16;
        let slot_y = (slot_index / cols) as u16;
        Some(AtlasSlotRect {
            slot_x,
            slot_y,
            inner_x: u32::from(slot_x) * pitch + self.gutter_px,
            inner_y: u32::from(slot_y) * pitch + self.gutter_px,
            inner_side_px: self.chunk_inner_px,
            pitch_px: pitch,
        })
    }
}

/// CPU shadow buffer of the GPU `PageTable` (`D3DFMT_A8R8G8B8`, `POINT` filtered, bound on `s9`).
///
/// One texel represents one `256 m × 256 m` chunk. D3D9 `A8R8G8B8` stores little-endian bytes
/// `[B, G, R, A]`, which HLSL reads as `float4(R/255, G/255, B/255, A/255)`:
/// - `R` = `slot_x` (`0..255`)
/// - `G` = `slot_y` (`0..255`)
/// - `B` = ring tier (`0` = fallback, `128` = Mid Ring `2.0 m/px`, `255` = Near Ring `1.0 m/px`)
/// - `A` = residency flag (`0` = sample `s8` coarse fallback, `255` = resident in atlas)
#[derive(Debug, Clone)]
pub struct PageTableImage {
    side: u16,
    bgra: Vec<u8>,
    dirty: bool,
}

impl PageTableImage {
    /// Allocate an all-fallback (`0, 0, 0, 0`) page table for `chunks_per_side × chunks_per_side`.
    pub fn new(chunks_per_side: u16) -> Self {
        let pixels = usize::from(chunks_per_side) * usize::from(chunks_per_side);
        Self {
            side: chunks_per_side,
            bgra: vec![0u8; pixels * 4],
            dirty: true,
        }
    }

    /// Resize and zero-clear on atomic city/region space switch.
    pub fn reset(&mut self, chunks_per_side: u16) {
        self.side = chunks_per_side;
        let bytes = usize::from(chunks_per_side) * usize::from(chunks_per_side) * 4;
        self.bgra.clear();
        self.bgra.resize(bytes, 0);
        self.dirty = true;
    }

    /// Width and height of the square page-table texture in texels.
    pub const fn side(&self) -> u16 {
        self.side
    }

    /// Raw little-endian `A8R8G8B8` (`[B, G, R, A]`) texel bytes for GPU upload.
    pub fn bgra_bytes(&self) -> &[u8] {
        &self.bgra
    }

    /// Whether the CPU table has changed since the last GPU upload.
    pub const fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Mark the table synchronized with GPU.
    pub fn clear_dirty(&mut self) {
        self.dirty = false;
    }

    /// Map `coord` to resident slot `(slot_x, slot_y)` in `ring`.
    pub fn set_resident(&mut self, coord: ChunkCoord, slot_x: u8, slot_y: u8, ring: ChunkRing) {
        let Some(off) = self.offset(coord) else {
            return;
        };
        let tier_b = match ring {
            ChunkRing::Near => 255u8,
            ChunkRing::Mid => 128u8,
            ChunkRing::Fallback => 0u8,
        };
        let resident_a = if matches!(ring, ChunkRing::Fallback) {
            0u8
        } else {
            255u8
        };
        let entry = [tier_b, slot_y, slot_x, resident_a];
        if self.bgra[off..off + 4] != entry {
            self.bgra[off..off + 4].copy_from_slice(&entry);
            self.dirty = true;
        }
    }

    /// Evict `coord` back to the coarse global fallback (`s8`).
    pub fn set_fallback(&mut self, coord: ChunkCoord) {
        self.set_resident(coord, 0, 0, ChunkRing::Fallback);
    }

    /// Decode one texel `(slot_x, slot_y, ring, resident)` for verification and unit tests.
    pub fn get(&self, coord: ChunkCoord) -> Option<(u8, u8, ChunkRing, bool)> {
        let off = self.offset(coord)?;
        let b = self.bgra[off];
        let g = self.bgra[off + 1];
        let r = self.bgra[off + 2];
        let a = self.bgra[off + 3];
        let ring = if a == 0 {
            ChunkRing::Fallback
        } else if b >= 192 {
            ChunkRing::Near
        } else {
            ChunkRing::Mid
        };
        Some((r, g, ring, a >= 128))
    }

    #[inline]
    fn offset(&self, coord: ChunkCoord) -> Option<usize> {
        if coord.x >= self.side || coord.y >= self.side {
            return None;
        }
        Some((usize::from(coord.y) * usize::from(self.side) + usize::from(coord.x)) * 4)
    }
}

/// Camera-snapped toroidal window parameters uploaded to `c251` (VS) / `c220` (PS) for any rare
/// shader that uses all 16 sampler slots and falls back from Page-Table to Toroidal Window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ToroidalWindow {
    /// Snapped world X origin of the active toroidal window (multiple of `256 m`).
    pub origin_x: f32,
    /// Snapped world Y origin of the active toroidal window (multiple of `256 m`).
    pub origin_y: f32,
    /// Total window width/height in meters (`slots_per_side * 256`).
    pub size_meters: f32,
    /// Near-ring window width/height in meters (`near_slots_per_side * 256`).
    pub near_size_meters: f32,
}

impl ToroidalWindow {
    /// Center the toroidal window around `camera_chunk` inside `grid`.
    pub fn around(
        grid: ChunkGrid,
        camera_chunk: ChunkCoord,
        mid_slots_per_side: u16,
        near_slots_per_side: u16,
    ) -> Self {
        let step = CHUNK_SIZE_METERS as f32;
        let half_world = grid.half_side_meters();
        let mid_half_chunks = f32::from(mid_slots_per_side) * 0.5;
        let cam_cx = -half_world + (f32::from(camera_chunk.x) + 0.5) * step;
        let cam_cy = -half_world + (f32::from(camera_chunk.y) + 0.5) * step;
        // Snap origin to exact 256 m chunk boundaries.
        let origin_x = ((cam_cx - mid_half_chunks * step) / step).floor() * step;
        let origin_y = ((cam_cy - mid_half_chunks * step) / step).floor() * step;
        Self {
            origin_x,
            origin_y,
            size_meters: f32::from(mid_slots_per_side.max(1)) * step,
            near_size_meters: f32::from(near_slots_per_side.max(1)) * step,
        }
    }

    /// `1.0 / size_meters`.
    pub fn inv_size(self) -> f32 {
        1.0 / self.size_meters.max(1.0)
    }

    /// `1.0 / near_size_meters`.
    pub fn inv_near_size(self) -> f32 {
        1.0 / self.near_size_meters.max(1.0)
    }
}

/// One bounded LRU slot pool inside a [`DualRingLayerAtlas`].
#[derive(Debug, Clone)]
pub struct ChunkSlotPool {
    geometry: ChunkAtlasGeometry,
    slot_to_chunk: Vec<Option<ChunkCoord>>,
    chunk_to_slot: HashMap<ChunkCoord, usize>,
    lru: VecDeque<ChunkCoord>,
    free_slots: Vec<usize>,
    evictions: u64,
}

impl ChunkSlotPool {
    /// Construct an empty pool sized to `geometry.capacity_slots()`.
    pub fn new(geometry: ChunkAtlasGeometry) -> Self {
        let cap = geometry.capacity_slots();
        Self {
            geometry,
            slot_to_chunk: vec![None; cap],
            chunk_to_slot: HashMap::with_capacity(cap),
            lru: VecDeque::with_capacity(cap),
            free_slots: (0..cap).rev().collect(),
            evictions: 0,
        }
    }

    /// Clear all resident mappings on space switch without reallocating the atlas texture.
    pub fn clear(&mut self) {
        let cap = self.geometry.capacity_slots();
        self.slot_to_chunk.fill(None);
        self.chunk_to_slot.clear();
        self.lru.clear();
        self.free_slots.clear();
        self.free_slots.extend((0..cap).rev());
    }

    /// Geometry of this slot pool.
    pub const fn geometry(&self) -> ChunkAtlasGeometry {
        self.geometry
    }

    /// Number of currently resident chunks.
    pub fn resident_count(&self) -> usize {
        self.chunk_to_slot.len()
    }

    /// Total evictions recorded since creation.
    pub const fn eviction_count(&self) -> u64 {
        self.evictions
    }

    /// Lookup an already-resident chunk's pixel rect.
    pub fn rect_of(&self, coord: ChunkCoord) -> Option<AtlasSlotRect> {
        let &slot = self.chunk_to_slot.get(&coord)?;
        self.geometry.slot_rect(slot)
    }

    /// Touch `coord` or allocate a slot (evicting the least recently used chunk if full).
    ///
    /// Returns `(slot_rect, newly_allocated, evicted_chunk)`.
    pub fn touch_or_allocate(
        &mut self,
        coord: ChunkCoord,
    ) -> (AtlasSlotRect, bool, Option<ChunkCoord>) {
        if let Some(&slot) = self.chunk_to_slot.get(&coord) {
            if let Some(pos) = self.lru.iter().position(|&c| c == coord) {
                self.lru.remove(pos);
            }
            self.lru.push_back(coord);
            let rect = self
                .geometry
                .slot_rect(slot)
                .expect("resident slot index is always within capacity");
            return (rect, false, None);
        }

        let (slot, evicted) = if let Some(free) = self.free_slots.pop() {
            (free, None)
        } else if let Some(victim) = self.lru.pop_front() {
            let victim_slot = self
                .chunk_to_slot
                .remove(&victim)
                .expect("LRU victim always has a slot");
            self.slot_to_chunk[victim_slot] = None;
            self.evictions = self.evictions.saturating_add(1);
            (victim_slot, Some(victim))
        } else {
            (0, None)
        };

        self.slot_to_chunk[slot] = Some(coord);
        self.chunk_to_slot.insert(coord, slot);
        self.lru.push_back(coord);
        let rect = self
            .geometry
            .slot_rect(slot)
            .expect("allocated slot index is always within capacity");
        (rect, true, evicted)
    }

    /// Explicitly remove `coord` if resident (for example when upgrading Mid → Near).
    pub fn remove(&mut self, coord: ChunkCoord) -> bool {
        let Some(slot) = self.chunk_to_slot.remove(&coord) else {
            return false;
        };
        self.slot_to_chunk[slot] = None;
        self.free_slots.push(slot);
        if let Some(pos) = self.lru.iter().position(|&c| c == coord) {
            self.lru.remove(pos);
        }
        true
    }
}

/// One pending dirty-chunk rasterization job emitted by [`DualRingLayerAtlas::drain_dirty`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DirtyChunkJob {
    /// Layer family being updated.
    pub layer: ChunkLayerKind,
    /// Discrete chunk coordinate.
    pub coord: ChunkCoord,
    /// Target LOD ring (`Near` = `256 px`, `Mid` = `128 px`).
    pub ring: ChunkRing,
    /// World-space AABB of this `256 m × 256 m` chunk.
    pub world_bounds: WorldBounds,
    /// Destination pixel rectangle inside the Near or Mid atlas texture.
    pub atlas_rect: AtlasSlotRect,
}

impl DirtyChunkJob {
    /// Per-chunk world-to-NDC ortho remap vector `[scale_x, scale_y, offset_x, offset_y]`
    /// mapping `world_bounds` directly onto `[-1, +1]²` for producer pass replay.
    pub fn ortho_remap(self) -> [f32; 4] {
        let inv_half = 2.0 / (CHUNK_SIZE_METERS as f32);
        let cx = self.world_bounds.center_x();
        let cy = self.world_bounds.center_y();
        [inv_half, inv_half, -cx * inv_half, -cy * inv_half]
    }
}

/// Dual-ring (Near `1.0 m/px` + Mid `2.0 m/px`) atlas and dirty-chunk scheduler for one layer family.
#[derive(Debug, Clone)]
pub struct DualRingLayerAtlas {
    layer: ChunkLayerKind,
    mid: ChunkSlotPool,
    near: Option<ChunkSlotPool>,
    dirty: HashSet<ChunkCoord>,
}

impl DualRingLayerAtlas {
    /// Build a dual-ring atlas for `layer` bounded by `layer_budget_bytes`.
    pub fn new(
        layer: ChunkLayerKind,
        cfg: ResolvedRendererConfig,
        layer_budget_bytes: u64,
    ) -> Self {
        let gutter = u32::from(layer.needs_bilinear_gutter());
        let use_near = cfg.near_decal_high_res && layer.supports_near_high_res();
        let (mid_budget, near_budget) = if use_near {
            // Split budget: 50% Near (1.0 m/px) + 50% Mid (2.0 m/px), keeping both within budget.
            (layer_budget_bytes / 2, layer_budget_bytes / 2)
        } else {
            (layer_budget_bytes, 0)
        };
        let mid_geom = ChunkAtlasGeometry::fit_budget(128, gutter, mid_budget);
        let near = use_near.then(|| {
            let near_geom = ChunkAtlasGeometry::fit_budget(256, gutter, near_budget);
            ChunkSlotPool::new(near_geom)
        });
        Self {
            layer,
            mid: ChunkSlotPool::new(mid_geom),
            near,
            dirty: HashSet::new(),
        }
    }

    /// Layer family owned by this atlas.
    pub const fn layer(&self) -> ChunkLayerKind {
        self.layer
    }

    /// Mid-ring (`2.0 m/px`, `128 px/chunk`) geometry.
    pub const fn mid_geometry(&self) -> ChunkAtlasGeometry {
        self.mid.geometry()
    }

    /// Optional Near-ring (`1.0 m/px`, `256 px/chunk`) geometry.
    pub fn near_geometry(&self) -> Option<ChunkAtlasGeometry> {
        self.near.as_ref().map(ChunkSlotPool::geometry)
    }

    /// Total VRAM bytes occupied by this family's Mid + Near atlases (plus its `512²` coarse fallback).
    pub fn total_vram_bytes(&self) -> u64 {
        let fallback = u64::from(COARSE_FALLBACK_SIDE_PX)
            * u64::from(COARSE_FALLBACK_SIDE_PX)
            * ATLAS_BYTES_PER_TEXEL;
        self.mid.geometry().vram_bytes()
            + self.near.as_ref().map_or(0, |n| n.geometry().vram_bytes())
            + fallback
    }

    /// Reset residency and dirty queue on city/region space switch.
    pub fn reset(&mut self) {
        self.mid.clear();
        if let Some(near) = &mut self.near {
            near.clear();
        }
        self.dirty.clear();
    }

    /// Ensure `coord` is resident in the appropriate ring (`Near` or `Mid`), updating `page_table`
    /// and enqueueing dirty work when newly allocated.
    pub fn ensure_resident(
        &mut self,
        coord: ChunkCoord,
        desired_ring: ChunkRing,
        page_table: &mut PageTableImage,
    ) -> bool {
        let use_near = matches!(desired_ring, ChunkRing::Near) && self.near.is_some();
        if use_near {
            self.mid.remove(coord);
            let near = self.near.as_mut().expect("checked above");
            let (rect, newly_allocated, evicted) = near.touch_or_allocate(coord);
            if let Some(ev) = evicted
                && self.mid.rect_of(ev).is_none()
            {
                page_table.set_fallback(ev);
                self.dirty.remove(&ev);
            }
            page_table.set_resident(coord, rect.slot_x as u8, rect.slot_y as u8, ChunkRing::Near);
            if newly_allocated {
                self.dirty.insert(coord);
            }
            newly_allocated
        } else {
            if let Some(near) = &mut self.near {
                near.remove(coord);
            }
            let (rect, newly_allocated, evicted) = self.mid.touch_or_allocate(coord);
            if let Some(ev) = evicted
                && self.near.as_ref().is_none_or(|n| n.rect_of(ev).is_none())
            {
                page_table.set_fallback(ev);
                self.dirty.remove(&ev);
            }
            page_table.set_resident(coord, rect.slot_x as u8, rect.slot_y as u8, ChunkRing::Mid);
            if newly_allocated {
                self.dirty.insert(coord);
            }
            newly_allocated
        }
    }

    /// Mark an already-resident chunk dirty so its slot is re-rasterized on the next frame budget.
    pub fn mark_dirty_if_resident(&mut self, coord: ChunkCoord) -> bool {
        let resident = self.mid.rect_of(coord).is_some()
            || self
                .near
                .as_ref()
                .is_some_and(|n| n.rect_of(coord).is_some());
        if resident {
            self.dirty.insert(coord);
        }
        resident
    }

    /// Number of dirty chunks waiting for GPU rasterization.
    pub fn dirty_count(&self) -> usize {
        self.dirty.len()
    }

    /// Drain at most `budget` nearest dirty chunks around `camera_chunk` deterministically.
    pub fn drain_dirty(
        &mut self,
        grid: ChunkGrid,
        camera_chunk: ChunkCoord,
        budget: usize,
    ) -> Vec<DirtyChunkJob> {
        if self.dirty.is_empty() || budget == 0 {
            return Vec::new();
        }
        let mut candidates: Vec<ChunkCoord> = self.dirty.iter().copied().collect();
        candidates.sort_unstable_by_key(|&c| (c.distance_sq(camera_chunk), c.y, c.x));
        let mut jobs = Vec::with_capacity(budget.min(candidates.len()));
        for coord in candidates {
            if jobs.len() >= budget {
                break;
            }
            self.dirty.remove(&coord);
            let Some(world_bounds) = grid.chunk_bounds_world(coord) else {
                continue;
            };
            if let Some(rect) = self.near.as_ref().and_then(|n| n.rect_of(coord)) {
                jobs.push(DirtyChunkJob {
                    layer: self.layer,
                    coord,
                    ring: ChunkRing::Near,
                    world_bounds,
                    atlas_rect: rect,
                });
            } else if let Some(rect) = self.mid.rect_of(coord) {
                jobs.push(DirtyChunkJob {
                    layer: self.layer,
                    coord,
                    ring: ChunkRing::Mid,
                    world_bounds,
                    atlas_rect: rect,
                });
            }
        }
        jobs
    }

    /// Total resident chunks across Near + Mid pools.
    pub fn resident_count(&self) -> usize {
        self.mid.resident_count() + self.near.as_ref().map_or(0, ChunkSlotPool::resident_count)
    }

    /// Total LRU evictions across Near + Mid pools.
    pub fn eviction_count(&self) -> u64 {
        self.mid.eviction_count() + self.near.as_ref().map_or(0, ChunkSlotPool::eviction_count)
    }
}

/// Decoupled flat CPU physics readback contract for `UpdatePhysicsMap` (`0x00BEC1B0`).
///
/// `UpdatePhysicsMap` requires a flat CPU surface satisfying `physics_face % eco_side == 0` and
/// `control_cpu_side % physics_face == 0`. Keeping this contract independent of the visual chunk
/// atlas guarantees zero physics crashes or stair-stepping at any city size (`2k..32k`) while visual
/// VRAM stays strictly $O(1)$.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhysicsSurfaceContract {
    /// City side in meters (`2048..=32768`).
    pub side_meters: u32,
    /// `cEcoGame` grid side (`128..=2048`).
    pub eco_side: u32,
    /// Physics face resolution (`256..=2048`).
    pub physics_face: u32,
    /// Flat `controlMap4Cpu` side (`physics_face * 2`, capped at `4096`, always divisible by `physics_face`).
    pub control_cpu_side: u32,
    /// Stride `control_cpu_side / physics_face` (`2` at retail and up to `8 km`, `1` or `2` at `32 km`).
    pub physics_stride: u32,
}

impl PhysicsSurfaceContract {
    /// Derive the invariant-preserving physics contract from a validated [`CityDimensionProfile`].
    pub const fn from_profile(profile: &CityDimensionProfile) -> Self {
        let physics_face = profile.physics_face();
        let control_cpu_side = if physics_face * 2 <= 4096 {
            physics_face * 2
        } else {
            physics_face
        };
        Self {
            side_meters: profile.side_meters(),
            eco_side: profile.eco_side(),
            physics_face,
            control_cpu_side,
            physics_stride: control_cpu_side / physics_face,
        }
    }

    /// Vanilla `2048 m` retail physics contract (`eco=128`, `physics=256`, `control4Cpu=1024`, stride `4` or `2`).
    pub const fn vanilla() -> Self {
        Self {
            side_meters: 2048,
            eco_side: 128,
            physics_face: 256,
            control_cpu_side: 1024,
            physics_stride: 4,
        }
    }

    /// Verify both retail `UpdatePhysicsMap` `idiv` invariants hold.
    pub const fn invariants_hold(self) -> bool {
        self.eco_side > 0
            && self.physics_face > 0
            && self.physics_face.is_multiple_of(self.eco_side)
            && self.control_cpu_side.is_multiple_of(self.physics_face)
            && self.physics_stride == self.control_cpu_side / self.physics_face
            && self.physics_stride >= 1
    }
}
