#![forbid(unsafe_code)]

//! Process-owned retail terrain-page layout constants of `SimCity.exe 10.3.6.0`.
//!
//! The terrain page system is a **fixed retail layout**, not a city dimension:
//!
//! - The `cTerrainSVT` page lattice is hard-coded at `2048 m`: the `1 / 2048` float at RVA
//!   `0x00DA495C` normalises the page-cache lookup (`0x007F_2220`), and every authored
//!   `0x03E421F0` F0 tile is `256 × 256` L16 words at `8 m` (`131,092` bytes, row stride 256) in
//!   the retail region packages *and* in the authored city packages.
//! - The profile-scaled SVT frame (`+0x252E4` / `+0x252E8`, `T = 2H`) is carried separately by the
//!   SVT object, so the frame already follows the city without touching the lattice.
//! - The retail environment cells `[0x00D23738] = 2048.0f`, `[0x00D037FC] = 1024.0f` and
//!   `[0x00D229EC] = -1024.0f` are the page unit, the half extent and the page-frame minimum of
//!   that lattice. They stay at their retail values: the page frame builder (`0x00803070`), the
//!   page vertex builder (`0x0080BCC0`) and the per-page corner tests
//!   (`0x008031A7/31C4/3202/3240 -> 0x008030D3`) derive every page AABB and quad from them, so a
//!   city-scaled write would make every page `side_meters / 2048` times too large and reject the
//!   pages the close-zoom frustum selects. The region engine no longer owns or writes those cells;
//!   the only city-width readers it redirects are [`super::RegionSeam::ControlExtentX`] /
//!   [`super::RegionSeam::ControlExtentY`] (control-map ortho) and the `StampTheMaps` write-back
//!   stubs, all of which read the profile scalars instead.
//!
//! The one word this module owns is the fixed F0 tile extent the `cTerrainGfx` height-cell sampler
//! multiplies a cached tile coordinate by. It is process-owned so the sampler persists the layout
//! constant even if the retail cell itself were to move; it is the retail value in every context.

/// World-space width of one retail terrain page (`2048.0f`).
///
/// This is the fixed lattice spacing of the `cTerrainSVT` page system: the page unit cell
/// `[0x00D23738]` the `StampTheMaps` write-back multiplies `1 << mip` by, the `1 / 2048` page-cache
/// normaliser and the authored F0 tile geometry all agree on it. It is a **layout constant, not a
/// city dimension**; the [`super::RegionSeam::StampWidth`] stub divides the city map width by this
/// value to express the source-overlap bound in page units, which the untouched retail
/// `1 / (1 << mip)` divide then normalises to the actual page size.
pub const PAGE_LATTICE_METERS: f32 = 2048.0;

/// Bit pattern of [`PAGE_LATTICE_METERS`] (`2048.0f` = `0x45000000`).
pub const PAGE_LATTICE_BITS: u32 = PAGE_LATTICE_METERS.to_bits();

/// World-space extent of one `cTerrainGfx` terrain height cell (`2048.0f`).
///
/// This is a **layout constant, not a city dimension**: the height-cell sampler at `0x007E_F410`
/// normalises a world position with the hard-coded `1 / 2048` lattice unit at `0x007F_2220` and
/// then walks a `256 × 256` L16 tile at `8 m` spacing, so the cell origin must stay `2048 m` wide
/// for every authored tile. The sampler's load at `0x007E_F41C` is redirected to
/// [`TERRAIN_HEIGHT_CELL_EXTENT`] ([`super::RegionSeam::TerrainHeightCellUnit`]).
pub const TERRAIN_HEIGHT_CELL_EXTENT_METERS: f32 = 2048.0;

/// Bit pattern of [`TERRAIN_HEIGHT_CELL_EXTENT_METERS`] (`2048.0f` = `0x45000000`).
pub const TERRAIN_HEIGHT_CELL_EXTENT_BITS: u32 = TERRAIN_HEIGHT_CELL_EXTENT_METERS.to_bits();

/// The `2048.0f` word the redirected terrain height-cell sampler load reads.
///
/// The value is process-owned and immutable: a vanilla or region-map context reads exactly the
/// retail cell value (`2048.0f`), and a custom city keeps the fixed F0 tile extent instead of the
/// environment `side_meters`, which the sampler's retail `1 / 2048` lattice cannot address.
pub static TERRAIN_HEIGHT_CELL_EXTENT: f32 = TERRAIN_HEIGHT_CELL_EXTENT_METERS;

/// Address of [`TERRAIN_HEIGHT_CELL_EXTENT`] as it is written into the redirected `.text` operand.
///
/// The loader installs this absolute address at `0x007E_F420` (the `disp32` of
/// `movss xmm3, ds:[00D23738h]` at `0x007E_F41C`), so the sampler reads the fixed retail F0 tile
/// extent instead of the environment-scoped control extent.
pub fn terrain_height_cell_extent_va() -> u32 {
    (&raw const TERRAIN_HEIGHT_CELL_EXTENT) as usize as u32
}

/// Retail world-space density of the engine's road-stamp control-map mip chain (`8 m/px`).
///
/// The render script's stock `controlMapRT_Mip1` record is `256 x 256` over the `2048 m`
/// retail city (`8 m/px`); `Mip2..Mip5` halve the side and quarter the resolution at each step.
/// The mips are separate render-target records from the four base control-family targets, so
/// [`super::ActiveRegionScalars::control_map_rt_side`] does not reach them. On a city wider
/// than `2048 m` the stock mip sides therefore cover the whole city and the road height is
/// stamped as `8 m * (side / 2048)` cells (`32 m` at `8 km`, the measured geometric stepping);
/// the stock `controlMapRT_Mip1..5` and `controlMapDepth_Mip1..3` records must grow
/// by the same city-width factor to keep Vanilla's `8 m/px` stamp density.
pub const CONTROL_MIP_METERS_PER_PIXEL: u32 = 8;

/// Retail side of the stock `controlMapRT_Mip1` record (`256 px` over the `2048 m` retail city).
pub const CONTROL_MIP_RETAIL_MIP1_SIDE: u32 = 256;

/// Mip-chain side factor for a city of `side_meters`: `1` for the retail `2048 m` city, `2` for
/// `4 km`, `4` for the `8 km` profile, and so on up to the `32 km` profile ceiling (`16`).
///
/// The factor is a power of two because a city's `side_meters` is validated as one by the
/// profile; the emitters shift each stock `512 >> level` mip side by `log2(factor)` (or leave
/// it untouched for `1`).
pub const fn control_mip_scale_for_side(side_meters: u32) -> u32 {
    let factor = side_meters / simoder_formats::VANILLA_CITY_SIDE_METERS;
    if factor <= 1 {
        1
    } else if factor >= 16 {
        16
    } else {
        factor
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The page lattice unit is the retail `2048.0f` and matches both the F0 tile extent and the
    /// page-unit environment cell the write-back reads.
    #[test]
    fn the_page_lattice_unit_is_the_retail_2048_m_page() {
        assert_eq!(PAGE_LATTICE_METERS, 2048.0);
        assert_eq!(PAGE_LATTICE_BITS, 0x4500_0000);
        assert_eq!(PAGE_LATTICE_METERS, TERRAIN_HEIGHT_CELL_EXTENT_METERS);
    }

    /// The process-owned word must be exactly the retail F0 tile extent, both as a value and as
    /// the bits the redirected operand addresses.
    #[test]
    fn the_owned_height_cell_extent_is_the_retail_f0_tile() {
        assert_eq!(TERRAIN_HEIGHT_CELL_EXTENT_METERS, 2048.0);
        assert_eq!(TERRAIN_HEIGHT_CELL_EXTENT_BITS, 0x4500_0000);
        assert_eq!(
            TERRAIN_HEIGHT_CELL_EXTENT.to_bits(),
            TERRAIN_HEIGHT_CELL_EXTENT_BITS
        );
        // 256 samples at 8 m, the retail authored tile geometry.
        assert_eq!(TERRAIN_HEIGHT_CELL_EXTENT_METERS, 256.0 * 8.0);
    }

    /// The redirect target is the address of the static, so patching the operand makes the sampler
    /// read the process-owned word rather than the retail cell.
    #[test]
    fn the_redirect_target_is_the_process_owned_word() {
        assert_eq!(
            terrain_height_cell_extent_va(),
            (&raw const TERRAIN_HEIGHT_CELL_EXTENT) as usize as u32
        );
        assert_ne!(terrain_height_cell_extent_va(), 0);
    }

    /// The road-stamp mip chain keeps Vanilla's `8 m/px` world density at every supported city
    /// side: `1` at the retail `2048 m`, `4` at the `8 km` profile and `16` at the `32 km` ceiling.
    #[test]
    fn control_mip_scale_keeps_the_retail_eight_metre_stamp_density() {
        assert_eq!(control_mip_scale_for_side(2048), 1);
        assert_eq!(control_mip_scale_for_side(4096), 2);
        assert_eq!(control_mip_scale_for_side(8192), 4);
        assert_eq!(control_mip_scale_for_side(16_384), 8);
        assert_eq!(control_mip_scale_for_side(32_768), 16);
        assert_eq!(CONTROL_MIP_METERS_PER_PIXEL, 8);
        assert_eq!(CONTROL_MIP_RETAIL_MIP1_SIDE, 256);
        // `Mip1` is `256 px` over `2048 m` in the retail chain; scaled by the factor it keeps
        // `256 * factor` texels over `side_meters` at `8 m/px`.
        for side in [2048u32, 4096, 8192, 16_384, 32_768] {
            let mip1 = CONTROL_MIP_RETAIL_MIP1_SIDE * control_mip_scale_for_side(side);
            assert_eq!(side / mip1, CONTROL_MIP_METERS_PER_PIXEL, "side={side}");
        }
    }
}
