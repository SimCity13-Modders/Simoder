#![forbid(unsafe_code)]

//! `256 m × 256 m` chunk grid geometry, unified [`ChunkWorldSpace`], and Render-Distance Fog curve.
//!
//! One chunk is exactly `256 m × 256 m` — matching SimCity's native `cZoningGrid` chunk width,
//! dividing each `2048 m` `cTerrainSVT` page into an exact `8×8` sub-grid, and containing `32×32`
//! F0 height samples (`8 m` spacing).

use simoder_formats::{FogMode, RENDERER_CHUNK_SIZE_METERS, ResolvedRendererConfig};
use thiserror::Error;

/// World edge of one chunk in meters (`256 m`).
pub const CHUNK_SIZE_METERS: u32 = RENDERER_CHUNK_SIZE_METERS;

/// Minimum supported active world side in meters (`2048 m` Vanilla city = `8×8` chunks).
pub const MIN_WORLD_SIDE_METERS: u32 = 2048;

/// Maximum supported active world side in meters (`65 536 m` = `256×256` chunks, the `u16` chunk
/// coordinate ceiling), shared with the city-profile bound.
pub const MAX_WORLD_SIDE_METERS: u32 = simoder_formats::MAX_CUSTOM_CITY_SIDE_METERS;

/// Compile-time guard that the city-profile bound never exceeds the chunk-grid world bound.
const _: () = assert!(simoder_formats::MAX_CUSTOM_CITY_SIDE_METERS <= 65_536);

/// Unified rendering space active in the chunk renderer (`Menu`, `RegionView`, or any `City`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChunkWorldSpace {
    /// Main menu / splash / unloaded idle state.
    Menu,
    /// 3D Region View (default `8192 m`, or custom big-region extent).
    RegionView {
        /// World side of the region in meters (power-of-two multiple of `256 m`).
        side_meters: u32,
    },
    /// Playable city of any size (`2048 m` Vanilla through `32 768 m` custom).
    City {
        /// City environment group (`u32`, `0` when unknown/vanilla sentinel).
        environment: u32,
        /// City side in meters (`2048`, `4096`, `8192`, `16384`, `32768`, `65536`).
        side_meters: u32,
    },
}

impl ChunkWorldSpace {
    /// Active world side in meters, or `None` when in [`Self::Menu`].
    pub const fn side_meters(self) -> Option<u32> {
        match self {
            Self::Menu => None,
            Self::RegionView { side_meters } | Self::City { side_meters, .. } => Some(side_meters),
        }
    }

    /// Whether chunked world rendering is active (`City` or `RegionView`).
    pub const fn is_active(self) -> bool {
        !matches!(self, Self::Menu)
    }

    /// Stable lowercase kind label for structured lifecycle logs.
    pub const fn kind_str(self) -> &'static str {
        match self {
            Self::Menu => "menu",
            Self::RegionView { .. } => "region-view",
            Self::City { .. } => "city",
        }
    }
}

/// Zero-based discrete coordinate of one `256 m × 256 m` chunk inside a [`ChunkGrid`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ChunkCoord {
    /// Column index (`0..grid_side`).
    pub x: u16,
    /// Row index (`0..grid_side`).
    pub y: u16,
}

impl ChunkCoord {
    /// Construct a chunk coordinate.
    pub const fn new(x: u16, y: u16) -> Self {
        Self { x, y }
    }

    /// Chebyshev distance in chunks to `other` (aligned with square Minecraft-style Render Distance).
    pub const fn chebyshev_distance(self, other: Self) -> u32 {
        let dx = self.x.abs_diff(other.x) as u32;
        let dy = self.y.abs_diff(other.y) as u32;
        if dx > dy { dx } else { dy }
    }

    /// Squared Euclidean distance in chunks (for deterministic nearest-first dirty-queue sorting).
    pub const fn distance_sq(self, other: Self) -> u32 {
        let dx = self.x.abs_diff(other.x) as u32;
        let dy = self.y.abs_diff(other.y) as u32;
        dx * dx + dy * dy
    }
}

/// World-space AABB of one `256 m × 256 m` chunk (`[min_x, max_x) × [min_y, max_y)`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorldBounds {
    /// Minimum world X coordinate in meters.
    pub min_x: f32,
    /// Minimum world Y coordinate in meters.
    pub min_y: f32,
    /// Maximum world X coordinate in meters (`min_x + 256.0`).
    pub max_x: f32,
    /// Maximum world Y coordinate in meters (`min_y + 256.0`).
    pub max_y: f32,
}

impl WorldBounds {
    /// Center X coordinate in meters.
    pub fn center_x(self) -> f32 {
        0.5 * (self.min_x + self.max_x)
    }

    /// Center Y coordinate in meters.
    pub fn center_y(self) -> f32 {
        0.5 * (self.min_y + self.max_y)
    }
}

/// Residency LOD tier assigned to a chunk based on camera distance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChunkRing {
    /// Inside `near_ring_chunks`: optional `1.0 m/px` (`256 px/chunk`) for decals/roads.
    Near,
    /// Between `near_ring_chunks` and `render_distance_chunks`: Vanilla `2.0 m/px` (`128 px/chunk`).
    Mid,
    /// Beyond `render_distance_chunks`: served by the `512×512` coarse fallback (`s8`) + Fog.
    Fallback,
}

/// Shader addressing strategy selected per pixel shader based on free sampler availability.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShaderAddressingMode {
    /// Primary path: GPU Page-Table Texture on verified-free `s9` + fallback `s8` + near atlas `s7`.
    PageTable,
    /// Automatic fallback when a rare shader already occupies all 16 sampler slots `s0..s15`.
    ToroidalWindow,
}

/// Typed validation errors for [`ChunkGrid`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ChunkGridError {
    /// World side is outside supported bounds or not a power-of-two multiple of `256 m`.
    #[error(
        "E_CHUNK_WORLD_SIDE: world side {side_meters} m must be a power of two in {MIN_WORLD_SIDE_METERS}..={MAX_WORLD_SIDE_METERS}"
    )]
    InvalidWorldSide {
        /// Rejected world side in meters.
        side_meters: u32,
    },
}

/// Exact power-of-two `256 m` chunk grid spanning `[-side/2, +side/2)` on both axes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkGrid {
    side_meters: u32,
    chunks_per_side: u16,
}

impl ChunkGrid {
    /// Validate and construct a `256 m` chunk grid for `side_meters`.
    pub fn new(side_meters: u32) -> Result<Self, ChunkGridError> {
        if !(MIN_WORLD_SIDE_METERS..=MAX_WORLD_SIDE_METERS).contains(&side_meters)
            || !side_meters.is_power_of_two()
            || !side_meters.is_multiple_of(CHUNK_SIZE_METERS)
        {
            return Err(ChunkGridError::InvalidWorldSide { side_meters });
        }
        Ok(Self {
            side_meters,
            chunks_per_side: (side_meters / CHUNK_SIZE_METERS) as u16,
        })
    }

    /// World extent in meters (`2048`..=`65536`).
    pub const fn side_meters(self) -> u32 {
        self.side_meters
    }

    /// Half world extent in meters (`side_meters / 2`).
    pub const fn half_side_meters(self) -> f32 {
        (self.side_meters / 2) as f32
    }

    /// Number of `256 m` chunks along one edge (`8` for Vanilla 2 km, `32` for 8 km, `128` for 32 km).
    pub const fn chunks_per_side(self) -> u16 {
        self.chunks_per_side
    }

    /// Total number of chunks in this world (`chunks_per_side²`).
    pub const fn total_chunks(self) -> usize {
        (self.chunks_per_side as usize) * (self.chunks_per_side as usize)
    }

    /// Convert a world coordinate `(wx, wy)` in `[-side/2, +side/2)` into its discrete [`ChunkCoord`].
    pub fn world_to_chunk(self, wx: f32, wy: f32) -> Option<ChunkCoord> {
        if !wx.is_finite() || !wy.is_finite() {
            return None;
        }
        let half = self.half_side_meters();
        if wx < -half || wx >= half || wy < -half || wy >= half {
            return None;
        }
        let cx = ((wx + half) / (CHUNK_SIZE_METERS as f32)).floor() as i32;
        let cy = ((wy + half) / (CHUNK_SIZE_METERS as f32)).floor() as i32;
        let max = i32::from(self.chunks_per_side);
        if cx < 0 || cy < 0 || cx >= max || cy >= max {
            return None;
        }
        Some(ChunkCoord::new(cx as u16, cy as u16))
    }

    /// Clamp an arbitrary world coordinate (such as a camera focus outside bounds) into the nearest
    /// valid [`ChunkCoord`].
    pub fn world_to_chunk_clamped(self, wx: f32, wy: f32) -> ChunkCoord {
        let half = self.half_side_meters();
        let max_idx = i32::from(self.chunks_per_side) - 1;
        let cx = if wx.is_finite() {
            (((wx + half) / (CHUNK_SIZE_METERS as f32)).floor() as i32).clamp(0, max_idx)
        } else {
            max_idx / 2
        };
        let cy = if wy.is_finite() {
            (((wy + half) / (CHUNK_SIZE_METERS as f32)).floor() as i32).clamp(0, max_idx)
        } else {
            max_idx / 2
        };
        ChunkCoord::new(cx as u16, cy as u16)
    }

    /// World-space bounds of `coord`, or `None` if out of grid range.
    pub fn chunk_bounds_world(self, coord: ChunkCoord) -> Option<WorldBounds> {
        if coord.x >= self.chunks_per_side || coord.y >= self.chunks_per_side {
            return None;
        }
        let half = self.half_side_meters();
        let step = CHUNK_SIZE_METERS as f32;
        let min_x = -half + f32::from(coord.x) * step;
        let min_y = -half + f32::from(coord.y) * step;
        Some(WorldBounds {
            min_x,
            min_y,
            max_x: min_x + step,
            max_y: min_y + step,
        })
    }

    /// Local normalized UV `(u, v) ∈ [0, 1)` inside `coord` for a world position.
    pub fn chunk_local_uv(self, coord: ChunkCoord, wx: f32, wy: f32) -> Option<(f32, f32)> {
        let bounds = self.chunk_bounds_world(coord)?;
        let inv = 1.0 / (CHUNK_SIZE_METERS as f32);
        let u = ((wx - bounds.min_x) * inv).clamp(0.0, 1.0);
        let v = ((wy - bounds.min_y) * inv).clamp(0.0, 1.0);
        Some((u, v))
    }

    /// Row-major flat index (`y * chunks_per_side + x`) of `coord`, or `None` if out of bounds.
    #[inline]
    pub const fn flat_index(self, coord: ChunkCoord) -> Option<usize> {
        if coord.x >= self.chunks_per_side || coord.y >= self.chunks_per_side {
            return None;
        }
        Some((coord.y as usize) * (self.chunks_per_side as usize) + (coord.x as usize))
    }

    /// Enumerate every chunk overlapping `[min_x, max_x] × [min_y, max_y]`.
    pub fn chunks_in_world_rect(
        self,
        min_x: f32,
        min_y: f32,
        max_x: f32,
        max_y: f32,
    ) -> Vec<ChunkCoord> {
        if !min_x.is_finite() || !min_y.is_finite() || !max_x.is_finite() || !max_y.is_finite() {
            return Vec::new();
        }
        let half = self.half_side_meters();
        let lo_x = min_x.min(max_x).max(-half);
        let hi_x = min_x.max(max_x).min(half - f32::EPSILON);
        let lo_y = min_y.min(max_y).max(-half);
        let hi_y = min_y.max(max_y).min(half - f32::EPSILON);
        if lo_x > hi_x || lo_y > hi_y {
            return Vec::new();
        }
        let c0 = self.world_to_chunk_clamped(lo_x, lo_y);
        let c1 = self.world_to_chunk_clamped(hi_x, hi_y);
        let mut out =
            Vec::with_capacity((usize::from(c1.x - c0.x) + 1) * (usize::from(c1.y - c0.y) + 1));
        for y in c0.y..=c1.y {
            for x in c0.x..=c1.x {
                out.push(ChunkCoord::new(x, y));
            }
        }
        out
    }

    /// Enumerate all chunks within Chebyshev `radius_chunks` of `center`, sorted deterministically
    /// nearest-first (squared Euclidean distance, then row-major `(y, x)` tie-breaker).
    pub fn chunks_around_sorted(self, center: ChunkCoord, radius_chunks: u32) -> Vec<ChunkCoord> {
        let r = radius_chunks.min(u32::from(self.chunks_per_side)) as u16;
        let x0 = center.x.saturating_sub(r);
        let y0 = center.y.saturating_sub(r);
        let max = self.chunks_per_side.saturating_sub(1);
        let x1 = center.x.saturating_add(r).min(max);
        let y1 = center.y.saturating_add(r).min(max);
        let mut list = Vec::with_capacity((usize::from(x1 - x0) + 1) * (usize::from(y1 - y0) + 1));
        for y in y0..=y1 {
            for x in x0..=x1 {
                list.push(ChunkCoord::new(x, y));
            }
        }
        list.sort_unstable_by_key(|&c| (c.distance_sq(center), c.y, c.x));
        list
    }
}

/// GPU fog curve parameters uploaded to `c250` (VS) / `c219` (PS).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FogCurve {
    /// Distance in meters where Render-Distance fog begins (`0.0` when `FogMode::Vanilla`).
    pub start_meters: f32,
    /// `1.0 / (end_meters - start_meters)` (`0.0` when `FogMode::Vanilla`, disabling custom fog).
    pub inv_span_meters: f32,
    /// Render Distance horizon in meters (`render_distance_chunks * 256`).
    pub render_distance_meters: f32,
    /// Near Ring cutoff in meters (`near_ring_chunks * 256`).
    pub near_ring_meters: f32,
}

impl FogCurve {
    /// Derive the deterministic GPU fog curve from [`ResolvedRendererConfig`].
    pub fn from_config(cfg: ResolvedRendererConfig) -> Self {
        let render_distance_meters = cfg.render_distance_meters() as f32;
        let near_ring_meters = cfg.near_ring_meters() as f32;
        match cfg.fog_mode {
            FogMode::Vanilla => Self {
                start_meters: 0.0,
                inv_span_meters: 0.0,
                render_distance_meters,
                near_ring_meters,
            },
            FogMode::Auto | FogMode::Custom => {
                let start = cfg.fog_start_meters();
                let end = cfg.fog_end_meters();
                let span = (end - start).max(1.0);
                Self {
                    start_meters: start,
                    inv_span_meters: 1.0 / span,
                    render_distance_meters,
                    near_ring_meters,
                }
            }
        }
    }

    /// Evaluate linear fog opacity in `[0.0, 1.0]` at world distance `distance_meters`.
    pub fn opacity_at(self, distance_meters: f32) -> f32 {
        if self.inv_span_meters <= 0.0 {
            return 0.0;
        }
        ((distance_meters - self.start_meters) * self.inv_span_meters).clamp(0.0, 1.0)
    }
}
