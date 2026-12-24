#![forbid(unsafe_code)]

//! Pure region-grid cell scaling and derived-count helpers for the visible city terrain.
//!
//! The visible near terrain is the `SC::cTerrainRegion` LOD grid, not the stratum mesh: the region
//! object holds two cell counts — `[esi+0x25110]` X cells (retail `60`, props key `0x6BA258BE`) and
//! `[esi+0x25114]` Z cells (retail `40`, props key `0x4FF14B81`) — written by
//! `cTerrainRegion::FillFromProps` defaults at RVA `0x007F_A504` / `0x007F_A53C` and read at the
//! region-grid clamp block RVA `0x007F_BB66`. `cTerrainGrid::Init` turns them into the retail
//! `61 × 61` / `31 × 31` and `41 × 41` / `21 × 21` vertex grids (`61 × 2` / `31 × 2` strips); the
//! same clamp site runs for every region-grid initialization of a load.
//!
//! On a custom city the retail counts stay `60 × 40` over a wider side, so the visible cells grow
//! with the side. [`crate::region_engine::stubs::emit_terrain_region_grid_scale_stub`] scales both
//! fields by the renderer preset's terrain-mesh scale at
//! the clamp site while a custom profile is active. This module is the single source for the
//! retail base counts, the 16-bit index-range invariant of the derived grids and the guard rule, so
//! the stub emitter, the profile log and the host tests cannot disagree.
//!
//! # Scale guard
//!
//! The clamp site runs for multiple region/grid initializations per load, and the region object's
//! fields are the live cell counts. The stub scales a field only when it equals its retail base
//! count ([`TERRAIN_REGION_BASE_X_CELLS`] = `60` or [`TERRAIN_REGION_BASE_Z_CELLS`] = `40`):
//! `60 → 240` and `40 → 160` at `4×`; an already-scaled count (`120`, `240`, …), an unexpected
//! larger count or a smaller non-base count is left untouched. Equality is a deliberately stricter
//! form of an "at or below the base" rule: it is idempotent for every input value, while a `<=`
//! rule would re-scale an unexpected small count (for example `2 → 8 → 32 …` at `4×`) on the
//! repeated clamp calls. [`region_cells_scalable`] is the pure form of that rule.

/// Retail `SC::cTerrainRegion` X cell count (`60`) read at RVA `0x007F_BB66`.
///
/// `cTerrainRegion::FillFromProps` writes the retail default at RVA `0x007F_A504` (props key
/// `0x6BA258BE`) and the clamp block compares it with `6`; `cTerrainGrid::Init` derives the
/// `61 × 61` LOD0 and `31 × 31` LOD1 vertex grids (`61 × 2` / `31 × 2` strips) from it.
pub const TERRAIN_REGION_BASE_X_CELLS: u32 = 60;

/// Retail `SC::cTerrainRegion` Z cell count (`40`) read at RVA `0x007F_BB81`.
///
/// Written by `cTerrainRegion::FillFromProps` at RVA `0x007F_A53C` (props key `0x4FF14B81`); the
/// engine derives the `41 × 41` LOD0 and `21 × 21` LOD1 vertex grids from it.
pub const TERRAIN_REGION_BASE_Z_CELLS: u32 = 40;

/// Maximum region-grid scale factor, single-sourced from the profile policy.
///
/// At this `4×` cap (`8 km` density) the X grid is `241 × 241` vertices and the Z grid
/// `161 × 161`.
pub const TERRAIN_REGION_MAX_SCALE: u32 = 4;

/// Largest region-grid edge in vertices the scaled path admits (`255`).
///
/// The retail 16-bit terrain index buffer addresses `65 536` vertices, so the hard ceiling is the
/// total vertex count ([`TERRAIN_REGION_INDEX16_MAX_VERTICES`]), not the edge. At the `4×` cap the
/// largest derived grid is `241 × 241` (`58 081` vertices); this conservative edge budget keeps
/// that grid in range and is the invariant the scale policy and tests pin.
pub const TERRAIN_REGION_GRID_EDGE_MAX_VERTICES: u32 = 255;

/// Vertices addressable by the retail 16-bit terrain index buffer (`0..=65 535`).
pub const TERRAIN_REGION_INDEX16_MAX_VERTICES: u32 = 1 << 16;

/// Whether a `cTerrainRegion` cell count is one the stub scales: exactly its retail base count.
///
/// `60` (X) and `40` (Z) return `true`; every other count (`0`, a smaller authored count, an
/// already-scaled `120`/`240`, or a larger unexpected count) returns `false` so the clamp site's
/// repeated calls are idempotent and cannot multiply a field out of the 16-bit grid range.
pub const fn region_cells_scalable(cells: u32, base_cells: u32) -> bool {
    cells == base_cells
}

/// Derived vertex count of one region-grid edge for `base_cells` cells at `scale`.
///
/// `cTerrainGrid::Init` receives `cells` and creates `cells + 1` vertices per edge; `saturating`
/// arithmetic keeps an out-of-policy `scale` from wrapping in the const/log helpers.
pub const fn region_grid_edge(base_cells: u32, scale: u32) -> u32 {
    base_cells.saturating_mul(scale).saturating_add(1)
}

/// Derived square LOD0 grid edges `(x, z)` for `scale`: `(60 × scale + 1, 40 × scale + 1)`.
///
/// The engine forms the X grid and the Z grid as separate square grids (`61 × 61` and `41 × 41` at
/// `1×`; `241 × 241` and `161 × 161` at `4×`), plus the `x`-derived `× 2` strips.
pub const fn region_grid_edges(scale: u32) -> (u32, u32) {
    (
        region_grid_edge(TERRAIN_REGION_BASE_X_CELLS, scale),
        region_grid_edge(TERRAIN_REGION_BASE_Z_CELLS, scale),
    )
}

/// Whether the derived region grids at `scale` keep the retail 16-bit index path valid.
///
/// True when both derived edges are at most [`TERRAIN_REGION_GRID_EDGE_MAX_VERTICES`] and each
/// square grid's vertex count fits [`TERRAIN_REGION_INDEX16_MAX_VERTICES`]. At the `4×` cap the
/// largest grid is `241 × 241 = 58 081` vertices; the next power-of-two factor (`8×`, `481 × 481`)
/// is the first that exceeds both limits.
pub const fn region_grid_fits_index16(scale: u32) -> bool {
    let (x, z) = region_grid_edges(scale);
    x <= TERRAIN_REGION_GRID_EDGE_MAX_VERTICES
        && z <= TERRAIN_REGION_GRID_EDGE_MAX_VERTICES
        && x.saturating_mul(x) <= TERRAIN_REGION_INDEX16_MAX_VERTICES
        && z.saturating_mul(z) <= TERRAIN_REGION_INDEX16_MAX_VERTICES
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The derived edges match the live-observed 10.3.6.0 fills: Vanilla `61 × 61`/`31 × 31` and
    /// `41 × 41`/`21 × 21`; `4 km` `121 × 121`/`81 × 81`; `8 km` `241 × 241`/`121 × 121` and
    /// `161 × 161`/`81 × 81`.
    #[test]
    fn derived_region_grids_match_the_live_retail_and_scaled_fills() {
        assert_eq!(region_grid_edges(1), (61, 41));
        assert_eq!(region_grid_edges(2), (121, 81));
        assert_eq!(region_grid_edges(4), (241, 161));
        for (scale, expected) in [(1u32, (61u32, 41u32)), (2, (121, 81)), (4, (241, 161))] {
            let (x, z) = region_grid_edges(scale);
            assert_eq!((x, z), expected, "scale {scale}");
            // LOD1 halves the cell count: cells 60 -> 30 gives 31 vertices; 240 -> 120 gives 121.
            let lod1_x = (x - 1) / 2 + 1;
            let lod1_z = (z - 1) / 2 + 1;
            assert_eq!((lod1_x, lod1_z), (x.div_ceil(2), z.div_ceil(2)));
        }
    }

    /// Every scaled grid up to the `4×` cap stays at or below the conservative `255`-vertex edge
    /// budget and inside the `65 536`-vertex 16-bit index ceiling; `8×` is the first factor that
    /// breaks the invariant, which is why the cap is `4`.
    #[test]
    fn scaled_region_grids_stay_within_the_16_bit_index_path_and_cap_at_8km() {
        assert_eq!(TERRAIN_REGION_MAX_SCALE, 4);
        assert_eq!(TERRAIN_REGION_GRID_EDGE_MAX_VERTICES, 255);
        for scale in 1..=TERRAIN_REGION_MAX_SCALE {
            let (x, z) = region_grid_edges(scale);
            assert!(
                x <= TERRAIN_REGION_GRID_EDGE_MAX_VERTICES,
                "scale {scale}: x edge {x} exceeds the edge budget"
            );
            assert!(
                z <= TERRAIN_REGION_GRID_EDGE_MAX_VERTICES,
                "scale {scale}: z edge {z} exceeds the edge budget"
            );
            assert!(x * x <= TERRAIN_REGION_INDEX16_MAX_VERTICES);
            assert!(z * z <= TERRAIN_REGION_INDEX16_MAX_VERTICES);
            assert!(region_grid_fits_index16(scale));
        }
        assert_eq!(region_grid_edges(TERRAIN_REGION_MAX_SCALE), (241, 161));
        assert_eq!(241 * 241, 58_081);
        assert_eq!(161 * 161, 25_921);
        assert_eq!(region_grid_edges(8), (481, 321));
        #[allow(clippy::assertions_on_constants)]
        {
            assert!(481 * 481 > TERRAIN_REGION_INDEX16_MAX_VERTICES);
        }
        assert!(!region_grid_fits_index16(8));
    }

    /// The guard scales only the retail base cell counts; already-scaled, unexpected larger and
    /// smaller counts are untouched, so repeated clamp calls are idempotent.
    #[test]
    fn scale_guard_scales_only_the_retail_base_counts() {
        assert!(region_cells_scalable(60, TERRAIN_REGION_BASE_X_CELLS));
        assert!(region_cells_scalable(40, TERRAIN_REGION_BASE_Z_CELLS));
        for untouched in [0, 1, 5, 6, 59, 61, 120, 240, u32::MAX] {
            assert!(
                !region_cells_scalable(untouched, TERRAIN_REGION_BASE_X_CELLS),
                "count {untouched} must not be scaled"
            );
        }
        for untouched in [0, 1, 5, 6, 39, 41, 80, 160, u32::MAX] {
            assert!(
                !region_cells_scalable(untouched, TERRAIN_REGION_BASE_Z_CELLS),
                "count {untouched} must not be scaled"
            );
        }
        let x = TERRAIN_REGION_BASE_X_CELLS * TERRAIN_REGION_MAX_SCALE;
        let z = TERRAIN_REGION_BASE_Z_CELLS * TERRAIN_REGION_MAX_SCALE;
        assert_eq!((x, z), (240, 160));
        assert!(!region_cells_scalable(x, TERRAIN_REGION_BASE_X_CELLS));
        assert!(!region_cells_scalable(z, TERRAIN_REGION_BASE_Z_CELLS));
        assert!(x < TERRAIN_REGION_GRID_EDGE_MAX_VERTICES);
        assert!(z < TERRAIN_REGION_GRID_EDGE_MAX_VERTICES);
    }
}
