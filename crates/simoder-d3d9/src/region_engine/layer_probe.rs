#![forbid(unsafe_code)]

//! Runtime-armed per-layer renderer scaling switches (inert host seam).
//!
//! Simoder scales selected renderer layers with the active city's world density. A diagnostic mod
//! can force individual [`LayerFamily`] layers back to the retail `1 / 2048` density at runtime
//! through the diagnostic-seam table (`diagnostic_seams`), without rebuilding the host: the mod
//! owns the probe policy, token names, parsing and reporting, while this module owns only the
//! generic family set and the process-wide override mask the renderer transforms read.
//!
//! Every family is enabled by default (`mask = 0`) and no file or environment variable is read in
//! the host. A disabled family keeps the retail literals: families sharing the vertex spare uniform
//! (`c254`/`c255`) receive the retail `1 / 2048` scale from [`super::region_uv`], and literal
//! rewrites (roadMask flattening, grass billboard/blade, lot/decal, world-PS UVs and the height-map
//! lookup rewrite) are skipped. Changing the mask after shaders were created only affects later
//! mounts; shader/program state is created once per process, and live shader swapping is the
//! separate renderer bridge.
//!
//! The mask bits are the stable diagnostic-seam ABI: bit `n` disables `LayerFamily::ALL[n]`.

#[cfg(not(test))]
use std::sync::atomic::{AtomicU32, Ordering};

/// Number of addressable layer families; bits `0..LAYER_FAMILY_COUNT` are meaningful.
pub(crate) const LAYER_FAMILY_COUNT: u32 = 10;
/// Mask of every valid family bit; unknown bits are rejected by [`set_disabled_mask`].
pub(crate) const ALL_LAYER_FAMILIES_MASK: u32 = (1 << LAYER_FAMILY_COUNT) - 1;

/// One renderer scaling family that can be forced back to retail density.
///
/// The discriminants are the stable ABI bit indices of the runtime override mask; append new
/// families at the end and bump [`LAYER_FAMILY_COUNT`] instead of renumbering.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[allow(clippy::enum_variant_names)]
pub(crate) enum LayerFamily {
    /// Terrain control-map world→UV scale (`c255.x/.y`; retargeted terrain VS `mad`s
    /// and the pixel-cache `heightMapUV` revisions). Disabling also makes the shared height-map
    /// lookups retail because they read the same register.
    #[cfg_attr(not(all(windows, target_arch = "x86", not(test))), allow(dead_code))]
    TerrainControlUv = 0,
    /// Compiled height-map world lookup / grass-mask blur UVs (`rewrite_height_map_world_uvs`,
    /// reading `c255.x/.y`). Only isolates this layer while `terrain-control-uv` stays enabled.
    HeightMapUv = 1,
    /// Compiled ground/bridge decal world→UV scale (`c254.x/.y`).
    #[cfg_attr(not(all(windows, target_arch = "x86", not(test))), allow(dead_code))]
    GroundDecalUv = 2,
    /// Grass billboard world→UV scale (`c255.z/.w` and the RenderScript billboard vertex line).
    GrassBillboardUv = 3,
    /// Grass blade `topDownUV` half-texel nudge in the RenderScript blade pixel shader.
    GrassBladeUv = 4,
    /// Lot/overlay `heightMapUV`/`topDownUV` `1 / 2048` literals in the compiled pixel cache.
    LotUv = 5,
    /// Lot/lawn batched-tangent `topDownUV` line in the RenderScript vertex shader.
    BatchedTangentUv = 6,
    /// `controlDecalPS` world→UV scale and clip half-extent in the compiled pixel cache.
    DecalUv = 7,
    /// `roadMaskPSflatteningExpansion.zz.ww` height-map UV rewrite.
    RoadmaskUv = 8,
    /// Universal pixel-shader world→UV `mad` retargeting (`c222.x/.y`). Disabling leaves world
    /// UVs on their retail `1 / 2048` `DEF`s while keeping horizontal world-clip retargeting.
    WorldPsUv = 9,
}

impl LayerFamily {
    /// Every family in stable bit order (`ALL[n]` is disabled by bit `n`).
    #[cfg(test)]
    pub(crate) const ALL: [Self; LAYER_FAMILY_COUNT as usize] = [
        Self::TerrainControlUv,
        Self::HeightMapUv,
        Self::GroundDecalUv,
        Self::GrassBillboardUv,
        Self::GrassBladeUv,
        Self::LotUv,
        Self::BatchedTangentUv,
        Self::DecalUv,
        Self::RoadmaskUv,
        Self::WorldPsUv,
    ];

    /// The single-bit mask that disables this family.
    pub(crate) const fn bit(self) -> u32 {
        1 << (self as u32)
    }
}

/// Whether `mask` disables `family`.
pub(crate) const fn disabled_in(mask: u32, family: LayerFamily) -> bool {
    mask & family.bit() != 0
}

/// Build the override mask for `families` (test helper; production mask arithmetic lives in the
/// diagnostic mod and the host `set_layer_overrides` seam).
#[cfg(test)]
pub(crate) fn mask_of(families: &[LayerFamily]) -> u32 {
    families.iter().fold(0, |mask, family| mask | family.bit())
}

/// Process-wide override mask in production; per-thread in unit tests so parallel tests that call
/// the production transforms with the default predicate stay deterministic.
#[cfg(not(test))]
static DISABLED_MASK: AtomicU32 = AtomicU32::new(0);

#[cfg(test)]
thread_local! {
    static DISABLED_MASK: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Current override mask.
pub(crate) fn disabled_mask() -> u32 {
    #[cfg(not(test))]
    {
        DISABLED_MASK.load(Ordering::Relaxed)
    }
    #[cfg(test)]
    {
        DISABLED_MASK.with(std::cell::Cell::get)
    }
}

/// Replace the override mask, returning the clamped mask that was stored.
///
/// Bits outside [`ALL_LAYER_FAMILIES_MASK`] are ignored, so an unknown future family index can
/// never disable anything. Called by `diagnostic_seams` under its owner gate.
pub(crate) fn set_disabled_mask(mask: u32) -> u32 {
    let clamped = mask & ALL_LAYER_FAMILIES_MASK;
    #[cfg(not(test))]
    {
        DISABLED_MASK.store(clamped, Ordering::Relaxed);
    }
    #[cfg(test)]
    {
        DISABLED_MASK.with(|cell| cell.set(clamped));
    }
    clamped
}

/// Clear every override, returning the previous clamped mask.
pub(crate) fn clear_disabled_mask() -> u32 {
    let previous = disabled_mask();
    let _ = set_disabled_mask(0);
    previous
}

/// Whether `family` is disabled for this process.
///
/// Always `false` (every family enabled) until an admitted diagnostic mod arms the seam.
pub(crate) fn disabled(family: LayerFamily) -> bool {
    disabled_in(disabled_mask(), family)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn family_bits_are_unique_contiguous_and_match_all() {
        let mut seen = 0u32;
        for (index, family) in LayerFamily::ALL.iter().enumerate() {
            let bit = family.bit();
            assert_eq!(bit, 1 << index, "{family:?} bit index");
            assert_eq!(seen & bit, 0, "{family:?} bit collides");
            seen |= bit;
            assert_eq!(*family as u32, index as u32);
        }
        assert_eq!(seen, ALL_LAYER_FAMILIES_MASK);
        assert_eq!(LayerFamily::ALL.len(), LAYER_FAMILY_COUNT as usize);
    }

    #[test]
    fn default_mask_enables_every_family_and_unknown_bits_are_ignored() {
        let _ = clear_disabled_mask();
        assert!(!LayerFamily::ALL.iter().any(|family| disabled(*family)));
        assert_eq!(set_disabled_mask(u32::MAX), ALL_LAYER_FAMILIES_MASK);
        assert!(LayerFamily::ALL.iter().all(|family| disabled(*family)));
        assert_eq!(clear_disabled_mask(), ALL_LAYER_FAMILIES_MASK);
        assert!(!disabled(LayerFamily::WorldPsUv));
    }

    #[test]
    fn mask_of_selects_exactly_the_named_families() {
        let mask = mask_of(&[
            LayerFamily::RoadmaskUv,
            LayerFamily::GrassBillboardUv,
            LayerFamily::WorldPsUv,
        ]);
        for family in LayerFamily::ALL {
            let expected = matches!(
                family,
                LayerFamily::RoadmaskUv | LayerFamily::GrassBillboardUv | LayerFamily::WorldPsUv
            );
            assert_eq!(disabled_in(mask, family), expected, "{family:?}");
        }
        assert_eq!(mask_of(&[]), 0);
    }
}
