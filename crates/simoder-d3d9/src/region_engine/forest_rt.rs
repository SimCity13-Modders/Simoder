#![forbid(unsafe_code)]
#![cfg_attr(not(all(windows, target_arch = "x86", not(test))), allow(dead_code))]

//! Forest top-down render-target invalidation state for custom terrain contexts.
//!
//! `cTerrainForest2::RenderTopDownTreeTextures` (`RVA 0x007F_FEF0`) bakes each active
//! `cTerrainPage`'s `s0 forestColorMap` from that page's EcoMap (`G` = tree density). The engine
//! only enters `RenderTopDownTextureForCreate` (`0x007F_E8A0`) while the page is in load stage `7`
//! and `RenderTopDownTextureForEcoMapUpdate` (`0x007F_F680`) while it is in stage `8`; the
//! `Create` path does not clear the slot, while the `EcoMapUpdate` path clears it through
//! `cTerrainForest2::Clear` (`0x007F_E440`) before drawing. A page recycled onto a slot that still
//! holds a canopy target, a missed one-frame `Create`/`EcoMapUpdate` window, or a terrain-context
//! switch (`cEcoGame::InitGame` city ↔ region state) can therefore leave a stale canopy tile.
//!
//! The engine already owns the invalidation primitive: `cTerrainPage::Update` (`0x0080_C0C0`)
//! case `9` tests the dirty byte at `page + 0x54`; when non-zero it clears the byte, sets load stage
//! `5` and returns, so the next `cTerrainPage::DrawLayer` (`0x0080_ABF0`) runs `StampTheMaps`
//! (`0x0080_A5E0`) and on success reaches stage `8`, which the forest pass routes to the clearing
//! `EcoMapUpdate` path. This module owns the lock-free context generation requested by the
//! instance-gate adopter and the single pure per-page decision the entry hooks apply:
//!
//! - a context generation marks every active page stale (all stages except `0`), and
//! - a page entering load stage `7` (`Create`) is marked so its `Create` is always followed by one
//!   clearing `EcoMapUpdate` with the current EcoMap.
//!
//! Every offset below is taken from the live `10.3.6.0` code image decompositions; the macOS
//! recompilation has different `cTerrainPage` offsets (`+0x58` load stage, `+0x6c` dirty byte) and
//! is not used as an authority here.

use std::sync::atomic::{AtomicU32, Ordering};

/// `cTerrainPage::mnLoadStage` value whose forest branch calls `RenderTopDownTextureForCreate`.
pub const PAGE_LOAD_STAGE_CREATE: u32 = 7;

/// Windows `cTerrainPage::mnLoadStage` offset (`[page + 0x44]`).
///
/// Proven by the live decompilation of `cTerrainForest2::RenderTopDownTreeTextures` (`RVA
/// 0x007F_FEF0`: `*(int *)(page + 0x44) == 7/8`), `cTerrainPage::Update` (`RVA 0x0080_C0C0`:
/// switch on `[this + 0x44]`) and `cTerrainPage::DrawLayer` (`RVA 0x0080_ABF0`).
pub const PAGE_LOAD_STAGE_OFFSET: usize = 0x44;

/// Windows `cTerrainPage` dirty byte offset (`[page + 0x54]`).
///
/// Proven by the live decompilation of `cTerrainPage::Update` (`RVA 0x0080_C0C0`, case `9`):
/// `cmp byte ptr [esi+0x54], cl ; jz done ; mov byte ptr [esi+0x54], cl ; mov dword ptr
/// [esi+0x44], 5`. That is the Windows twin of the macOS `cTerrainPage+0x6c` byte written by
/// `cTerrainRegion::StampHeightAndEcoMaps`.
pub const PAGE_DIRTY_OFFSET: usize = 0x54;

/// Windows `cTerrainForest2` terrain-region pointer offset (`[this + 0xf4]`).
///
/// Proven by the live decompilation of `cTerrainForest2::RenderTopDownTreeTextures` (`RVA
/// 0x007F_FEF0`): `*(int *)(this + 0xf4)` is the region whose page list is walked next.
pub const TERRAIN_REGION_POINTER_OFFSET: usize = 0xF4;

/// Windows `cTerrainRegion` active-page list sentinel offset (`region + 0x23440`).
///
/// Proven by the live decompilation of `0x007F_FEF0`: the loop is
/// `for (node = *(region + 0x23440); node != region + 0x23440; node = *node) page = node[2]`.
pub const PAGE_LIST_OFFSET: usize = 0x23440;

/// EastL page-list node next-pointer offset (live `0x007F_FEF0`: `node = *node`).
pub const PAGE_LIST_NEXT_OFFSET: usize = 0x0;
/// EastL page-list node page-pointer offset (live `0x007F_FEF0`: `page = node[2]`).
pub const PAGE_LIST_PAGE_OFFSET: usize = 0x8;

/// Upper bound for the native page-list walk; a corrupted or looping list is abandoned fail-closed
/// instead of writing through an unbounded chain. The live `cTerrainSVT` pool holds 24 fixed
/// `cTerrainPage` slots, so this budget is far above any valid active list.
pub const PAGE_LIST_WALK_GUARD: usize = 64;

/// Lock-free request/applied generation pair for terrain-context forest invalidation.
#[derive(Debug)]
struct RebakeGeneration {
    /// Requested terrain-context generation, bumped by the instance-gate adopter on every
    /// `cEcoGame::InitGame`.
    requested: AtomicU32,
    /// Last generation the forest pass actually applied.
    applied: AtomicU32,
}

impl RebakeGeneration {
    /// Create a zeroed generation pair.
    const fn new() -> Self {
        Self {
            requested: AtomicU32::new(0),
            applied: AtomicU32::new(0),
        }
    }

    /// Bump the requested generation.
    fn request(&self) {
        self.requested.fetch_add(1, Ordering::Release);
    }

    /// Consume the latest requested generation if it has not been applied yet.
    fn take(&self) -> Option<u32> {
        let requested = self.requested.load(Ordering::Acquire);
        let applied = self.applied.load(Ordering::Acquire);
        if requested == applied {
            None
        } else {
            self.applied.store(requested, Ordering::Release);
            Some(requested)
        }
    }
}

/// Process-wide terrain-context generation pair.
static FOREST_REBAKE: RebakeGeneration = RebakeGeneration::new();

/// Bump the terrain-context generation so the next forest top-down pass marks every active page
/// stale.
///
/// Called from `adopt_state_environment_from_state_header` on every `cEcoGame::InitGame`, which is
/// the engine's city ↔ region terrain-context transition. The hook applies the generation once on
/// the render thread; repeated `InitGame` calls before the next pass collapse into one mark.
pub fn request_forest_rebake() {
    FOREST_REBAKE.request();
}

/// Consume the latest requested context generation if it has not been applied yet.
///
/// Returns the new generation on the first render pass after [`request_forest_rebake`] and `None`
/// for every later pass until another request. The generation is considered applied at this point
/// because the same pass immediately walks and marks the active page list.
pub fn take_forest_rebake_generation() -> Option<u32> {
    FOREST_REBAKE.take()
}

/// The single dirty-marking decision for one active `cTerrainPage`.
///
/// `context_changed` marks every active page (any non-zero load stage) so the next
/// `cTerrainPage::Update` consumes the dirty byte and drives stage `9` → `5` → `StampTheMaps` →
/// `8` → clearing `EcoMapUpdate` with the new context's EcoMap. Independently, a page in load
/// stage `7` (`Create`) is always marked: the `Create` path does not clear a recycled render-target
/// slot, while the following `EcoMapUpdate` does, so a page recycled from density `1` to `0` can
/// never keep the previous occupant's canopy. Stage `0` is not an active page and is never marked.
pub const fn forest_page_needs_dirty(stage: u32, context_changed: bool) -> bool {
    (context_changed && stage != 0) || stage == PAGE_LOAD_STAGE_CREATE
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `cTerrainPage::mnLoadStage` value whose `cTerrainPage::DrawLayer` branch runs the initial
    /// `StampTheMaps`.
    const STAGE_INITIAL_STAMP: u32 = 6;
    /// `cTerrainPage::mnLoadStage` value whose `cTerrainPage::DrawLayer` branch runs `StampTheMaps`
    /// after the dirty byte was consumed.
    const STAGE_RESTAMP: u32 = 5;
    /// `cTerrainPage::mnLoadStage` value whose forest branch calls `RenderTopDownTextureForEcoMapUpdate`.
    const STAGE_ECOMAP_UPDATE: u32 = 8;
    /// `cTerrainPage::mnLoadStage` value of a fully loaded page.
    const STAGE_READY: u32 = 9;

    /// Minimal model of the live `cTerrainPage` stage machine and the forest passes, using the
    /// shipped [`forest_page_needs_dirty`] decision and the verified load-stage constants.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct PageModel {
        stage: u32,
        dirty: bool,
        density: u8,
        /// The render-target slot's current baked canopy: `Some(density)` after a clear/clear+draw,
        /// `None` when never baked; the `Create` path does not clear a recycled slot.
        baked_density: Option<u8>,
    }

    impl PageModel {
        /// Simulate `cTerrainPage::Update` (`0x0080C0C0`) with the loader's stage-7 dirty mark.
        fn update(&mut self, custom_active: bool) {
            if custom_active && forest_page_needs_dirty(self.stage, false) {
                self.dirty = true;
            }
            match self.stage {
                PAGE_LOAD_STAGE_CREATE | STAGE_ECOMAP_UPDATE => {
                    self.stage = STAGE_READY;
                }
                STAGE_READY if self.dirty => {
                    self.dirty = false;
                    self.stage = STAGE_RESTAMP;
                }
                _ => {}
            }
        }

        /// Simulate `cTerrainPage::DrawLayer` (`0x0080ABF0`) stage 5: `StampTheMaps` succeeds and
        /// advances to stage 8 (`EcoMapUpdate`).
        fn stamp_ok(&mut self) {
            if self.stage == STAGE_RESTAMP {
                self.stage = STAGE_ECOMAP_UPDATE;
            }
        }

        /// Simulate `cTerrainForest2::RenderTopDownTreeTextures` (`0x007FFEF0`): `Create` does not
        /// clear a recycled slot, while `EcoMapUpdate` clears and draws from the current density.
        fn forest_pass(&mut self) {
            match self.stage {
                PAGE_LOAD_STAGE_CREATE => {
                    if self.density > 0 {
                        self.baked_density = Some(self.density);
                    }
                }
                STAGE_ECOMAP_UPDATE => {
                    self.baked_density = Some(self.density);
                }
                _ => {}
            }
        }
    }

    #[test]
    fn context_switch_marks_every_active_page_stale() {
        for stage in 1..=STAGE_READY {
            assert!(
                forest_page_needs_dirty(stage, true),
                "context switch marks active stage {stage}"
            );
        }
        assert!(
            !forest_page_needs_dirty(0, true),
            "stage 0 is not an active page"
        );
        assert!(
            !forest_page_needs_dirty(STAGE_INITIAL_STAMP, false),
            "the initial StampTheMaps stage is not a Create stage"
        );
        for stage in [1u32, 2, 3, 4, 5, 6, 8, 9] {
            assert!(
                !forest_page_needs_dirty(stage, false),
                "without a context switch only the create stage is marked (stage {stage})"
            );
        }
        assert!(forest_page_needs_dirty(PAGE_LOAD_STAGE_CREATE, false));
    }

    #[test]
    fn rebake_generation_requests_collapse_until_applied() {
        let generation = RebakeGeneration::new();
        assert_eq!(generation.take(), None, "no request yet");
        generation.request();
        assert_eq!(generation.take(), Some(1), "first request applies once");
        assert_eq!(
            generation.take(),
            None,
            "applied generation is not replayed"
        );
        generation.request();
        generation.request();
        assert_eq!(
            generation.take(),
            Some(3),
            "requests before the next pass collapse into the latest generation"
        );
        assert_eq!(generation.take(), None);
    }

    #[test]
    fn hot_path_dirty_decision_stays_within_a_frame_budget() {
        use std::hint::black_box;
        use std::time::{Duration, Instant};

        // Representative active pool: 24 pages, one entering Create per frame.
        let stages: [u32; 24] = std::array::from_fn(|index| {
            if index == 0 {
                PAGE_LOAD_STAGE_CREATE
            } else {
                STAGE_READY
            }
        });
        const FRAMES: usize = 10_000;
        let started = Instant::now();
        let mut marked = 0usize;
        for _ in 0..FRAMES {
            for &stage in &stages {
                if forest_page_needs_dirty(black_box(stage), false) {
                    marked += 1;
                }
            }
        }
        let elapsed = started.elapsed();
        assert_eq!(marked, FRAMES, "only the stage-7 page is marked each frame");
        assert!(
            elapsed < Duration::from_secs(1),
            "{FRAMES} frames × 24 pages took {elapsed:?}, exceeds the no-regression budget"
        );
        eprintln!(
            "forest hot-path decision: {FRAMES} frames × 24 pages in {elapsed:?} ({:.1} ns/frame)",
            elapsed.as_nanos() as f64 / FRAMES as f64
        );
    }

    #[test]
    fn recycled_slot_between_density_one_and_zero_never_keeps_stale_canopy() {
        // The previous occupant baked canopy density 1 into the slot.
        let mut page = PageModel {
            stage: PAGE_LOAD_STAGE_CREATE,
            dirty: false,
            density: 0,
            baked_density: Some(1),
        };
        // The new page's Create pass does not clear the recycled slot.
        page.forest_pass();
        assert_eq!(
            page.baked_density,
            Some(1),
            "Create alone leaves the previous occupant's canopy in the recycled slot"
        );
        // Update sees stage 7 and marks the page dirty; stage progresses 7 -> 9.
        page.update(true);
        assert!(page.dirty);
        assert_eq!(page.stage, STAGE_READY);
        // The next Update consumes the dirty byte and enters StampTheMaps.
        page.update(true);
        assert!(!page.dirty);
        assert_eq!(page.stage, STAGE_RESTAMP);
        // StampTheMaps succeeds -> EcoMapUpdate -> clears and draws density 0.
        page.stamp_ok();
        page.forest_pass();
        assert_eq!(
            page.baked_density,
            Some(0),
            "density-0 page must not keep the old canopy after the forced EcoMapUpdate"
        );
        // Stage 8 settles to ready with no dirty flag and no further restamp cycle.
        page.update(true);
        assert_eq!(page.stage, STAGE_READY);
        assert!(!page.dirty);
        assert_eq!(page.baked_density, Some(0));

        // Density 1 on the next recycled page bakes and clears through the same forced update.
        let mut canopy = PageModel {
            stage: PAGE_LOAD_STAGE_CREATE,
            dirty: false,
            density: 1,
            baked_density: Some(0),
        };
        canopy.forest_pass();
        canopy.update(true);
        canopy.update(true);
        canopy.stamp_ok();
        canopy.forest_pass();
        assert_eq!(canopy.baked_density, Some(1));
        canopy.update(true);
        assert_eq!(canopy.stage, STAGE_READY);
        assert!(!canopy.dirty);
    }
}
