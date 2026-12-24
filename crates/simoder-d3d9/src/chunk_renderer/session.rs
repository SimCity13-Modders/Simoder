#![forbid(unsafe_code)]

//! Unified chunk-renderer session state machine and atomic zero-restart space switcher.
//!
//! [`ChunkRendererSession`] owns the active [`ChunkWorldSpace`], all four [`DualRingLayerAtlas`]
//! families (`Control`, `DecalGround`, `Grass`, `Road`), the shared [`PageTableImage`], the
//! [`ToroidalWindow`] fallback, the [`FogCurve`], and the exact VS/PS uniform banks ready for
//! D3D9 upload.

use simoder_formats::{CityDimensionProfile, ResolvedRendererConfig};

use super::atlas::{
    CHUNK_LAYER_COUNT, ChunkLayerKind, DirtyChunkJob, DualRingLayerAtlas, PageTableImage,
    PhysicsSurfaceContract, ToroidalWindow,
};
use super::grid::{
    CHUNK_SIZE_METERS, ChunkCoord, ChunkGrid, ChunkGridError, ChunkRing, ChunkWorldSpace, FogCurve,
};
use super::{DEFAULT_REGION_VIEW_SIDE_METERS, PS_CHUNK_CONST_COUNT, VS_CHUNK_CONST_COUNT};

/// Retail `2048 m` world→UV divisor (`1 / 2048`).
const RETAIL_INV_SIDE: f32 = 1.0 / 2048.0;
/// Retail `2048 m` half-extent (`1024`).
const RETAIL_HALF_SIDE: f32 = 1024.0;

/// Packed VS (`c250..=c255`, 6×`float4`) and PS (`c218..=c222`, 5×`float4`) constant banks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChunkUniformBanks {
    /// 6 contiguous `float4` registers for `c250..=c255` (`24` floats).
    pub vs_c250_to_c255: [f32; (VS_CHUNK_CONST_COUNT as usize) * 4],
    /// 5 contiguous `float4` registers for `c218..=c222` (`20` floats).
    pub ps_c218_to_c222: [f32; (PS_CHUNK_CONST_COUNT as usize) * 4],
}

/// Outcome of an atomic [`ChunkRendererSession::switch_space`] transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpaceSwitchOutcome {
    /// Previous space before the switch.
    pub previous: ChunkWorldSpace,
    /// Active space after the switch.
    pub current: ChunkWorldSpace,
    /// Monotonic generation counter incremented on every real space change.
    pub generation: u64,
    /// Whether the active space actually changed (`false` for an idempotent re-switch).
    pub changed: bool,
}

/// Summary of one camera residency update.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CameraUpdateSummary {
    /// Camera's discrete `256 m` chunk coordinate.
    pub camera_chunk: ChunkCoord,
    /// Number of newly allocated slots across all layers (now queued dirty).
    pub newly_allocated_slots: usize,
    /// Whether the GPU `PageTable` texture needs re-upload.
    pub page_table_dirty: bool,
}

/// Complete CPU-side state of the unified 100% chunk-based D3D9 renderer.
#[derive(Debug, Clone)]
pub struct ChunkRendererSession {
    config: ResolvedRendererConfig,
    space: ChunkWorldSpace,
    grid: ChunkGrid,
    generation: u64,
    camera_chunk: ChunkCoord,
    atlases: [DualRingLayerAtlas; CHUNK_LAYER_COUNT],
    page_tables: [PageTableImage; CHUNK_LAYER_COUNT],
    toroidal: ToroidalWindow,
    fog: FogCurve,
    physics: PhysicsSurfaceContract,
    constants_dirty: bool,
}

impl ChunkRendererSession {
    /// Construct a new session starting in [`ChunkWorldSpace::Menu`] with fixed $O(1)$ atlases
    /// sized strictly inside `config.vram_budget_bytes()`.
    pub fn new(config: ResolvedRendererConfig) -> Self {
        let initial_grid =
            ChunkGrid::new(DEFAULT_REGION_VIEW_SIDE_METERS).expect("8192 is a valid grid");
        let per_layer_budget = config.vram_budget_bytes() / (CHUNK_LAYER_COUNT as u64);
        let atlases = [
            DualRingLayerAtlas::new(ChunkLayerKind::Control, config, per_layer_budget),
            DualRingLayerAtlas::new(ChunkLayerKind::DecalGround, config, per_layer_budget),
            DualRingLayerAtlas::new(ChunkLayerKind::Grass, config, per_layer_budget),
            DualRingLayerAtlas::new(ChunkLayerKind::Road, config, per_layer_budget),
        ];
        let mid_slots = atlases[ChunkLayerKind::Control.index()]
            .mid_geometry()
            .slots_per_side;
        let near_slots = atlases[ChunkLayerKind::DecalGround.index()]
            .near_geometry()
            .map_or(mid_slots, |g| g.slots_per_side);
        let center = ChunkCoord::new(
            initial_grid.chunks_per_side() / 2,
            initial_grid.chunks_per_side() / 2,
        );
        let toroidal = ToroidalWindow::around(initial_grid, center, mid_slots, near_slots);
        let pt_side = initial_grid.chunks_per_side();
        Self {
            config,
            space: ChunkWorldSpace::Menu,
            grid: initial_grid,
            generation: 0,
            camera_chunk: center,
            atlases,
            page_tables: [
                PageTableImage::new(pt_side),
                PageTableImage::new(pt_side),
                PageTableImage::new(pt_side),
                PageTableImage::new(pt_side),
            ],
            toroidal,
            fog: FogCurve::from_config(config),
            physics: PhysicsSurfaceContract::vanilla(),
            constants_dirty: true,
        }
    }

    /// Active resolved renderer configuration.
    pub const fn config(&self) -> ResolvedRendererConfig {
        self.config
    }

    /// Currently active world space (`Menu`, `RegionView`, or `City`).
    pub const fn space(&self) -> ChunkWorldSpace {
        self.space
    }

    /// Active `256 m` chunk grid.
    pub const fn grid(&self) -> ChunkGrid {
        self.grid
    }

    /// Monotonic generation counter bumped on every space switch.
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// Active decoupled `controlMap4Cpu` physics contract.
    pub const fn physics_contract(&self) -> PhysicsSurfaceContract {
        self.physics
    }

    /// Active Fog curve.
    pub const fn fog_curve(&self) -> FogCurve {
        self.fog
    }

    /// Access one layer's GPU-ready `PageTableImage`.
    pub fn page_table(&self, layer: ChunkLayerKind) -> &PageTableImage {
        &self.page_tables[layer.index()]
    }

    /// Access a mutable reference to one layer's `PageTableImage` (e.g. to clear its dirty flag after upload).
    pub fn page_table_mut(&mut self, layer: ChunkLayerKind) -> &mut PageTableImage {
        &mut self.page_tables[layer.index()]
    }

    /// Access one layer's dual-ring atlas.
    pub fn atlas(&self, layer: ChunkLayerKind) -> &DualRingLayerAtlas {
        &self.atlases[layer.index()]
    }

    /// Whether VS/PS constant banks need re-upload on the next draw/present.
    pub const fn constants_dirty(&self) -> bool {
        self.constants_dirty
    }

    /// Mark VS/PS constant banks clean after a successful D3D9 upload.
    pub fn clear_constants_dirty(&mut self) {
        self.constants_dirty = false;
    }

    /// Force re-upload of constant banks and page tables (e.g. after `IDirect3DDevice9::Reset`).
    pub fn mark_device_reset(&mut self) {
        self.constants_dirty = true;
        let pt_side = self.grid.chunks_per_side();
        for pt in &mut self.page_tables {
            pt.reset(pt_side);
        }
        for atlas in &mut self.atlases {
            atlas.reset();
        }
    }

    /// Total GPU VRAM bytes reserved across all four chunked layer atlases + fallbacks + page tables.
    ///
    /// Strictly $O(1)$ for atlases regardless of city size; only the tiny per-layer `PageTable`
    /// scales (`256 B` @ 2 km, `4 KiB` @ 8 km, `64 KiB` @ 32 km per layer).
    pub fn total_vram_bytes(&self) -> u64 {
        let atlases_bytes: u64 = self
            .atlases
            .iter()
            .map(DualRingLayerAtlas::total_vram_bytes)
            .sum();
        let page_table_bytes: u64 = self
            .page_tables
            .iter()
            .map(|pt| pt.bgra_bytes().len() as u64)
            .sum();
        atlases_bytes + page_table_bytes
    }

    /// Atomically switch between `Menu`, `RegionView`, and any `City` size (`2k..32k`) with zero
    /// leaked residency state, zero shader recompilation, and zero RenderScript reload.
    pub fn switch_space(
        &mut self,
        new_space: ChunkWorldSpace,
        profile: Option<&CityDimensionProfile>,
    ) -> Result<SpaceSwitchOutcome, ChunkGridError> {
        let previous = self.space;
        if previous == new_space {
            return Ok(SpaceSwitchOutcome {
                previous,
                current: new_space,
                generation: self.generation,
                changed: false,
            });
        }

        let target_side = new_space
            .side_meters()
            .unwrap_or(DEFAULT_REGION_VIEW_SIDE_METERS);
        let new_grid = ChunkGrid::new(target_side)?;

        self.space = new_space;
        self.grid = new_grid;
        self.generation = self.generation.saturating_add(1);
        self.physics = match (new_space, profile) {
            (ChunkWorldSpace::City { .. }, Some(prof)) => {
                PhysicsSurfaceContract::from_profile(prof)
            }
            _ => PhysicsSurfaceContract::vanilla(),
        };

        for atlas in &mut self.atlases {
            atlas.reset();
        }
        let pt_side = new_grid.chunks_per_side();
        for pt in &mut self.page_tables {
            pt.reset(pt_side);
        }
        self.camera_chunk = ChunkCoord::new(
            new_grid.chunks_per_side() / 2,
            new_grid.chunks_per_side() / 2,
        );
        self.refresh_toroidal_window();
        self.constants_dirty = true;

        // Seed initial camera residency immediately so frame 0 already has valid chunk slots queued.
        if new_space.is_active() {
            let _ = self.update_camera(0.0, 0.0);
        }

        Ok(SpaceSwitchOutcome {
            previous,
            current: new_space,
            generation: self.generation,
            changed: true,
        })
    }

    /// Update camera world position `(cam_x, cam_y)`, refreshing Near/Mid residency rings and
    /// enqueueing newly visible chunks into each layer's dirty queue.
    pub fn update_camera(&mut self, cam_x: f32, cam_y: f32) -> CameraUpdateSummary {
        let center = self.grid.world_to_chunk_clamped(cam_x, cam_y);
        self.camera_chunk = center;
        self.refresh_toroidal_window();

        let rd = self.config.render_distance_chunks;
        let near_r = self.config.near_ring_chunks;
        let visible = self.grid.chunks_around_sorted(center, rd);
        let mut newly_allocated = 0usize;

        for (atlas, page_table) in self.atlases.iter_mut().zip(self.page_tables.iter_mut()) {
            let near_cap = atlas.near_geometry().map_or(0, |g| g.capacity_slots());
            let mid_cap = atlas.mid_geometry().capacity_slots();
            let mut near_used = 0usize;
            let mut mid_used = 0usize;
            // Select the nearest chunks that fit each ring's slot capacity, then touch them
            // farthest-first so the camera center always ends up Most-Recently-Used in the LRU.
            let mut selected: Vec<(ChunkCoord, ChunkRing)> = Vec::new();
            for &coord in &visible {
                let dist = coord.chebyshev_distance(center);
                if dist <= near_r && near_used < near_cap {
                    selected.push((coord, ChunkRing::Near));
                    near_used += 1;
                } else if mid_used < mid_cap {
                    selected.push((coord, ChunkRing::Mid));
                    mid_used += 1;
                }
            }
            for (coord, ring) in selected.into_iter().rev() {
                if atlas.ensure_resident(coord, ring, page_table) {
                    newly_allocated += 1;
                }
            }
        }
        self.constants_dirty = true;

        CameraUpdateSummary {
            camera_chunk: center,
            newly_allocated_slots: newly_allocated,
            page_table_dirty: self.page_tables.iter().any(PageTableImage::is_dirty),
        }
    }

    /// Invalidate all resident `256 m` chunks overlapping a world rectangle (e.g. when a road,
    /// bridge, or lot producer pass stamps terrain).
    pub fn invalidate_world_rect(
        &mut self,
        layer: ChunkLayerKind,
        min_x: f32,
        min_y: f32,
        max_x: f32,
        max_y: f32,
    ) -> usize {
        let coords = self.grid.chunks_in_world_rect(min_x, min_y, max_x, max_y);
        let atlas = &mut self.atlases[layer.index()];
        let mut dirtied = 0usize;
        for coord in coords {
            if atlas.mark_dirty_if_resident(coord) {
                dirtied += 1;
            }
        }
        dirtied
    }

    /// Drain up to `config.chunks_per_frame_budget` nearest dirty chunks for `layer`.
    pub fn drain_dirty_for_frame(&mut self, layer: ChunkLayerKind) -> Vec<DirtyChunkJob> {
        let budget = self.config.chunks_per_frame_budget as usize;
        self.atlases[layer.index()].drain_dirty(self.grid, self.camera_chunk, budget)
    }

    /// Build the exact VS (`c250..=c255`) and PS (`c218..=c222`) float4 constant banks for the
    /// active [`ChunkWorldSpace`].
    ///
    /// City-plot shader uniforms (`c253..=c255`, `c218`, `c222`) scale **only** for an active
    /// [`ChunkWorldSpace::City`]; in `Menu` and `RegionView` they stay at retail `2048 m` so
    /// retail city-plot shaders and Vanilla 2 km loads never see a widened `1/8192` divisor.
    pub fn uniform_banks(&self) -> ChunkUniformBanks {
        let (side, inv_side, half_side, inv_half_side) = match self.space {
            ChunkWorldSpace::City { side_meters, .. } => {
                let sf = side_meters as f32;
                let half = sf * 0.5;
                (sf, 1.0 / sf, half, 1.0 / half)
            }
            ChunkWorldSpace::Menu | ChunkWorldSpace::RegionView { .. } => (
                2048.0,
                RETAIL_INV_SIDE,
                RETAIL_HALF_SIDE,
                1.0 / RETAIL_HALF_SIDE,
            ),
        };
        let inv_chunk = 1.0 / (CHUNK_SIZE_METERS as f32);
        let inv_grid = 1.0 / f32::from(self.grid.chunks_per_side().max(1));
        let mid_geom = self.atlases[ChunkLayerKind::Control.index()].mid_geometry();
        let inv_atlas_slots = 1.0 / f32::from(mid_geom.slots_per_side.max(1));
        let active_flag = if self.config.chunked_rendering && self.space.is_active() {
            1.0
        } else {
            0.0
        };

        let vs_c250_to_c255 = [
            // c250: Fog + Near Ring + active flag
            self.fog.start_meters,
            self.fog.inv_span_meters,
            self.fog.near_ring_meters,
            active_flag,
            // c251: Toroidal window + Render Distance
            self.toroidal.origin_x,
            self.toroidal.origin_y,
            self.toroidal.inv_size(),
            self.fog.render_distance_meters,
            // c252: Chunk grid & atlas scale
            inv_chunk,
            half_side,
            inv_grid,
            inv_atlas_slots,
            // c253: Terrain skirt/table world→UV + clip bounds
            inv_side,
            0.5,
            half_side,
            -side,
            // c254: Ground-decal world→UV (B2 compatible)
            inv_side,
            0.5,
            0.0,
            0.0,
            // c255: Terrain control-map + grass billboard world→UV (B2 compatible)
            inv_side,
            0.5,
            inv_side,
            0.5,
        ];

        let ps_c218_to_c222 = [
            // c218: Region decal projection (1/half_side, 0.5, half_side, 1.0)
            inv_half_side,
            0.5,
            half_side,
            1.0,
            // c219: Fog + Near Ring + active flag
            self.fog.start_meters,
            self.fog.inv_span_meters,
            self.fog.near_ring_meters,
            active_flag,
            // c220: Toroidal window fallback + Near Ring inverse size
            self.toroidal.origin_x,
            self.toroidal.origin_y,
            self.toroidal.inv_size(),
            self.toroidal.inv_near_size(),
            // c221: Chunk page-table lookup parameters
            inv_chunk,
            half_side,
            inv_grid,
            inv_atlas_slots,
            // c222: Universal PS world→UV & clip (controlDecalPS, lot-uv, dataview overlay)
            world_ps_uv_scale(inv_side, crate::region_engine::layer_probe::disabled),
            0.5,
            half_side,
            -side,
        ];

        ChunkUniformBanks {
            vs_c250_to_c255,
            ps_c218_to_c222,
        }
    }

    fn refresh_toroidal_window(&mut self) {
        let mid_slots = self.atlases[ChunkLayerKind::Control.index()]
            .mid_geometry()
            .slots_per_side;
        let near_slots = self.atlases[ChunkLayerKind::DecalGround.index()]
            .near_geometry()
            .map_or(mid_slots, |g| g.slots_per_side);
        self.toroidal = ToroidalWindow::around(self.grid, self.camera_chunk, mid_slots, near_slots);
    }
}

/// `c222.x` (universal PS world→UV) upload: the city `1 / side` unless the `world-ps-uv`
/// layer is disabled, in which case the retail `1 / 2048` scale is uploaded so world-UV `mad`s
/// that still read `c222.x` fall back to retail density.
fn world_ps_uv_scale(
    inv_side: f32,
    disabled: impl Fn(crate::region_engine::layer_probe::LayerFamily) -> bool,
) -> f32 {
    if disabled(crate::region_engine::layer_probe::LayerFamily::WorldPsUv) {
        crate::region_engine::profile::RETAIL_CONTROL_MAP_SCALE
    } else {
        inv_side
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use simoder_formats::{FogMode, RendererConfig, RendererPreset};
    use strum::VariantArray;

    fn balanced_config() -> ResolvedRendererConfig {
        RendererConfig::default().resolve().unwrap()
    }

    #[test]
    fn grid_covers_vanilla_2km_to_32km_with_exact_256m_chunks() {
        for (side, expected_chunks) in [
            (2048u32, 8u16),
            (4096, 16),
            (8192, 32),
            (16384, 64),
            (32768, 128),
        ] {
            let grid = ChunkGrid::new(side).unwrap();
            assert_eq!(grid.chunks_per_side(), expected_chunks);
            let half = (side / 2) as f32;
            assert_eq!(
                grid.world_to_chunk(-half, -half),
                Some(ChunkCoord::new(0, 0))
            );
            assert_eq!(
                grid.world_to_chunk(half - 1.0, half - 1.0),
                Some(ChunkCoord::new(expected_chunks - 1, expected_chunks - 1))
            );
            assert_eq!(grid.world_to_chunk(half, 0.0), None);
        }
        assert!(ChunkGrid::new(1024).is_err());
        assert!(ChunkGrid::new(3000).is_err());
    }

    #[test]
    fn switching_between_region_view_vanilla_8km_4km_resets_state_deterministically() {
        let mut session = ChunkRendererSession::new(balanced_config());
        let p8 = CityDimensionProfile::new(8192, 512, 1024, 1024, 4096).unwrap();
        let p4 = CityDimensionProfile::new(4096, 256, 512, 512, 2048).unwrap();

        // Menu -> RegionView -> City 8km -> City 2km Vanilla -> City 4km -> RegionView
        let s1 = session
            .switch_space(ChunkWorldSpace::RegionView { side_meters: 8192 }, None)
            .unwrap();
        assert!(s1.changed);
        assert_eq!(session.grid().chunks_per_side(), 32);

        let s2 = session
            .switch_space(
                ChunkWorldSpace::City {
                    environment: 0xE11F_2425,
                    side_meters: 8192,
                },
                Some(&p8),
            )
            .unwrap();
        assert!(s2.changed);
        assert_eq!(s2.generation, 2);
        let banks_8k = session.uniform_banks();
        assert_eq!(banks_8k.ps_c218_to_c222[16], 1.0 / 8192.0); // c222.x
        assert_eq!(banks_8k.ps_c218_to_c222[18], 4096.0); // c222.z (clip half_side)
        assert_eq!(banks_8k.ps_c218_to_c222[0], 1.0 / 4096.0); // c218.x (regionDecal 1/half)
        assert!(session.physics_contract().invariants_hold());

        // Direct switch 8km -> 2km Vanilla without menu or restart
        let s3 = session
            .switch_space(
                ChunkWorldSpace::City {
                    environment: 0x1111_2222,
                    side_meters: 2048,
                },
                None,
            )
            .unwrap();
        assert!(s3.changed);
        assert_eq!(session.grid().chunks_per_side(), 8);
        assert_eq!(session.page_table(ChunkLayerKind::Control).side(), 8);
        assert_eq!(session.page_table(ChunkLayerKind::DecalGround).side(), 8);
        let banks_2k = session.uniform_banks();
        assert_eq!(banks_2k.ps_c218_to_c222[16], 1.0 / 2048.0);
        assert_eq!(banks_2k.ps_c218_to_c222[18], 1024.0);
        assert_eq!(banks_2k.vs_c250_to_c255[20], 1.0 / 2048.0); // c255.x
        assert!(session.physics_contract().invariants_hold());

        // Direct switch 2km -> 4km
        let s4 = session
            .switch_space(
                ChunkWorldSpace::City {
                    environment: 0x3333_4444,
                    side_meters: 4096,
                },
                Some(&p4),
            )
            .unwrap();
        assert!(s4.changed);
        assert_eq!(session.grid().chunks_per_side(), 16);
        assert_eq!(session.uniform_banks().ps_c218_to_c222[18], 2048.0);

        // Idempotent switch keeps generation unchanged
        let s4_again = session
            .switch_space(
                ChunkWorldSpace::City {
                    environment: 0x3333_4444,
                    side_meters: 4096,
                },
                Some(&p4),
            )
            .unwrap();
        assert!(!s4_again.changed);
        assert_eq!(s4_again.generation, s4.generation);
    }

    #[test]
    fn layer_probe_world_ps_uv_off_uploads_retail_c222_scale() {
        use crate::region_engine::layer_probe::{self, LayerFamily};

        let inv_side = 1.0 / 8192.0;
        assert_eq!(world_ps_uv_scale(inv_side, |_| false), inv_side);

        let disabled = layer_probe::mask_of(&[LayerFamily::WorldPsUv]);
        assert_eq!(
            world_ps_uv_scale(inv_side, |family| layer_probe::disabled_in(
                disabled, family
            )),
            crate::region_engine::profile::RETAIL_CONTROL_MAP_SCALE,
            "world-ps-uv off keeps c222.x at the retail 1/2048 scale"
        );

        let other = layer_probe::mask_of(&[LayerFamily::RoadmaskUv, LayerFamily::DecalUv]);
        assert_eq!(
            world_ps_uv_scale(inv_side, |family| layer_probe::disabled_in(other, family)),
            inv_side,
            "unrelated disabled families leave c222.x city-scaled"
        );
        assert!(layer_probe::disabled_in(other, LayerFamily::RoadmaskUv));
    }

    #[test]
    fn vram_stays_within_budget_across_all_presets_and_city_sizes() {
        for preset in [
            RendererPreset::Low,
            RendererPreset::Balanced,
            RendererPreset::High,
            RendererPreset::Ultra,
        ] {
            let cfg = RendererConfig {
                preset,
                ..RendererConfig::default()
            }
            .resolve()
            .unwrap();
            let mut session = ChunkRendererSession::new(cfg);
            let mut prev_atlas_bytes = None;
            for side in [2048u32, 4096, 8192, 16384, 32768] {
                session
                    .switch_space(
                        ChunkWorldSpace::City {
                            environment: side,
                            side_meters: side,
                        },
                        None,
                    )
                    .unwrap();
                let atlas_bytes: u64 = ChunkLayerKind::VARIANTS
                    .iter()
                    .map(|&k| session.atlas(k).total_vram_bytes())
                    .sum();
                if let Some(prev) = prev_atlas_bytes {
                    assert_eq!(
                        atlas_bytes, prev,
                        "atlas VRAM must be O(1) across city sizes"
                    );
                }
                prev_atlas_bytes = Some(atlas_bytes);
                // Allow the tiny page table + 4×1 MiB fallbacks on top of strict atlas split.
                assert!(
                    session.total_vram_bytes() <= cfg.vram_budget_bytes() + 5 * 1024 * 1024,
                    "preset {:?} side {side} exceeded VRAM ceiling",
                    preset
                );
            }
        }
    }

    #[test]
    fn dirty_queue_drains_nearest_first_respecting_per_frame_budget() {
        let cfg = RendererConfig {
            preset: RendererPreset::Custom,
            render_distance_chunks: Some(6),
            near_ring_chunks: Some(2),
            fog_mode: Some(FogMode::Auto),
            chunks_per_frame_budget: Some(4),
            ..RendererConfig::default()
        }
        .resolve()
        .unwrap();
        let mut session = ChunkRendererSession::new(cfg);
        session
            .switch_space(
                ChunkWorldSpace::City {
                    environment: 1,
                    side_meters: 8192,
                },
                None,
            )
            .unwrap();
        let jobs = session.drain_dirty_for_frame(ChunkLayerKind::DecalGround);
        assert_eq!(jobs.len(), 4);
        // Nearest chunk (camera center = (16,16)) must be first and in Near ring!
        assert_eq!(jobs[0].coord, ChunkCoord::new(16, 16));
        assert_eq!(jobs[0].ring, ChunkRing::Near);
        assert_eq!(jobs[0].atlas_rect.inner_side_px, 256);

        // World rect invalidation marks overlapping chunks dirty again
        let dirtied =
            session.invalidate_world_rect(ChunkLayerKind::Control, 0.0, 0.0, 300.0, 300.0);
        assert!(dirtied >= 1);
    }

    #[test]
    fn fog_curve_matches_render_distance_and_vanilla_mode_is_zero() {
        let auto_cfg = balanced_config();
        let fog = FogCurve::from_config(auto_cfg);
        assert_eq!(fog.opacity_at(0.0), 0.0);
        assert_eq!(fog.opacity_at(fog.start_meters), 0.0);
        assert!((fog.opacity_at(fog.render_distance_meters) - 1.0).abs() < 1e-4);

        let vanilla_fog_cfg = RendererConfig {
            preset: RendererPreset::Custom,
            fog_mode: Some(FogMode::Vanilla),
            ..RendererConfig::default()
        }
        .resolve()
        .unwrap();
        assert_eq!(
            FogCurve::from_config(vanilla_fog_cfg).opacity_at(10_000.0),
            0.0
        );
    }
}
