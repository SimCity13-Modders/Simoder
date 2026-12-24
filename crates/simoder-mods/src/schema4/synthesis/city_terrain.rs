#![forbid(unsafe_code)]

//! City terrain derived from the authored region `terrain.png` field (`R6c` heightmap removal).
//!
//! The region `terrain.png` is the fixed `4096²` L16 field at `8 m/px` with **south-first** rows
//! (row 0 = south edge), matching the engine city F0 sampler. A city's F0 payload is therefore a
//! direct crop of that field at its `[map.cities]` position, sampled at the policy F0 cell centres
//! (`F0 side = extent / 8`, `8 m/px`): an aligned 8 km or 4 km city is a bit-identical region
//! crop, while off-grid 2 km boxes (for example Suchy Las at `-3300, 7500`) are bilinearly
//! interpolated at cell centres. Without an authored region terrain the city keeps the shipped
//! flat `5696` (`-846 m`, the retail ground/highway level; `-870 m` is the water plane `4928`).
//!
//! The per-city `height.png` and `[rasters] terrain.height` are retired: the region field is the
//! single source, so a city's relief cannot disagree with the region terrain it sits in.

use thiserror::Error;

use super::tiles::REGION_FIELD_PX;
use crate::region_manifest::derive_secondary_sides;

/// Region `terrain.png` resolution in metres per pixel (`32 km / 4096 px`).
pub const REGION_FIELD_METERS_PER_PIXEL: f64 = 8.0;
/// Half the region field extent in metres (`4096 px × 8 m / 2`).
const REGION_FIELD_HALF_METERS: f64 = 16_384.0;
/// Continuous region pixel-centre index of world `(0, 0)`: `0 / 8 + 2048 - 0.5`.
const REGION_PIXEL_ORIGIN: f64 = REGION_FIELD_HALF_METERS / REGION_FIELD_METERS_PER_PIXEL - 0.5;
/// Shipped flat city height word (`5696` = `-846 m`, `(z + 1024) × 32`; the water plane is `4928`).
pub const FLAT_CITY_HEIGHT_WORD: u16 = 5696;
/// Largest valid authored raster word (`0..=65534`).
const MAX_WORD: u16 = 65_534;

/// Why a city terrain field could not be derived from the region field.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CityTerrainError {
    /// The supplied region field does not fill the fixed `4096²` region field.
    #[error(
        "region terrain field has {actual} words; the fixed {REGION_FIELD_PX}² field needs {expected}"
    )]
    InvalidRegionField {
        /// Supplied word count.
        actual: usize,
        /// Required word count (`4096²`).
        expected: usize,
    },
}

/// Derived city terrain: its F0 height words and plot-anchor elevation.
#[derive(Debug, Clone, PartialEq)]
pub struct CityTerrain {
    /// F0 side in pixels (`extent / 8`: `256` for 2 km, `512` for 4 km, `1024` for 8 km).
    pub f0_side: u32,
    /// Row-major F0 height field at `f0_side × f0_side`, **south-first** (row 0 = south edge).
    pub f0_words: Vec<u16>,
    /// Plot-anchor terrain height in metres, from the F0 centre word (`word / 32 - 1024`).
    pub anchor_z: f32,
}

/// Derive one city's F0 field and anchor height from the region terrain field.
///
/// `region_south` is the decoded `4096²` `terrain.png` field (south-first, `8 m/px`); `None`
/// yields the shipped flat `5696` field and `-846 m` anchor. `center_x`/`center_y` are the city's
/// region-space plot-centre metres (`[map.cities]` after anchor conversion); `width_meters` and
/// `height_meters` are the city extents.
///
/// # Errors
///
/// Returns [`CityTerrainError::InvalidRegionField`] when a supplied region field is not `4096²`.
pub fn derive_city_terrain(
    region_south: Option<&[u16]>,
    center_x: f64,
    center_y: f64,
    width_meters: u32,
    height_meters: u32,
) -> Result<CityTerrain, CityTerrainError> {
    let (_, f0_side, _, _) = derive_secondary_sides(width_meters);
    let side = f0_side as usize;
    let words = match region_south {
        Some(region) => {
            let expected = REGION_FIELD_PX * REGION_FIELD_PX;
            if region.len() != expected {
                return Err(CityTerrainError::InvalidRegionField {
                    actual: region.len(),
                    expected,
                });
            }
            sample_city_field(
                region,
                center_x,
                center_y,
                f64::from(width_meters),
                f64::from(height_meters),
                side,
            )
        }
        None => vec![FLAT_CITY_HEIGHT_WORD; side * side],
    };
    let centre = (side / 2) * side + side / 2;
    let anchor_word = words.get(centre).copied().unwrap_or(FLAT_CITY_HEIGHT_WORD);
    Ok(CityTerrain {
        f0_side,
        anchor_z: f32::from(anchor_word) / 32.0 - 1024.0,
        f0_words: words,
    })
}

/// Sample a `side × side` city field from the south-first region field at cell centres.
///
/// Cell `(row, col)` centre maps to world metres and then to a continuous region pixel-centre
/// index; bilinear interpolation is exact when that index is integral (aligned 4/8 km boxes), and
/// averages the surrounding region pixels at half-pixel offsets (off-grid 2 km boxes).
fn sample_city_field(
    region: &[u16],
    center_x: f64,
    center_y: f64,
    width_meters: f64,
    height_meters: f64,
    side: usize,
) -> Vec<u16> {
    let region_px = REGION_FIELD_PX;
    let cell_w = width_meters / side as f64;
    let cell_h = height_meters / side as f64;
    let mut out = Vec::with_capacity(side * side);
    for row in 0..side {
        let world_y = center_y - height_meters / 2.0 + (row as f64 + 0.5) * cell_h;
        let fy = world_y / REGION_FIELD_METERS_PER_PIXEL + REGION_PIXEL_ORIGIN;
        let y0 = fy.floor() as isize;
        let ty = fy - fy.floor();
        let row0 = y0.clamp(0, region_px as isize - 1) as usize;
        let row1 = (row0 + 1).min(region_px - 1);
        for col in 0..side {
            let world_x = center_x - width_meters / 2.0 + (col as f64 + 0.5) * cell_w;
            let fx = world_x / REGION_FIELD_METERS_PER_PIXEL + REGION_PIXEL_ORIGIN;
            let x0 = fx.floor() as isize;
            let tx = fx - fx.floor();
            let col0 = x0.clamp(0, region_px as isize - 1) as usize;
            let col1 = (col0 + 1).min(region_px - 1);
            let top = f64::from(region[row1 * region_px + col0]) * (1.0 - tx)
                + f64::from(region[row1 * region_px + col1]) * tx;
            let bottom = f64::from(region[row0 * region_px + col0]) * (1.0 - tx)
                + f64::from(region[row0 * region_px + col1]) * tx;
            let value = bottom * (1.0 - ty) + top * ty;
            // Round half up; exact integral samples are unchanged.
            let word = (value + 0.5).floor().clamp(0.0, f64::from(MAX_WORD)) as u16;
            out.push(word);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn region_with(f: impl Fn(usize, usize) -> u16) -> Vec<u16> {
        let side = REGION_FIELD_PX;
        let mut field = vec![0_u16; side * side];
        for row in 0..side {
            for col in 0..side {
                field[row * side + col] = f(row, col);
            }
        }
        field
    }

    #[test]
    fn aligned_8km_and_4km_cities_are_bit_identical_region_crops() {
        let region = region_with(|row, col| ((row * 7 + col * 3) % 60_000) as u16);
        // Poznań 8 km at (0, 0): F0 1024² = region rows 1536..2560, cols 1536..2560.
        let poznan = derive_city_terrain(Some(&region), 0.0, 0.0, 8192, 8192).expect("8 km");
        assert_eq!(poznan.f0_side, 1024);
        for row in 0..1024 {
            for col in 0..1024 {
                assert_eq!(
                    poznan.f0_words[row * 1024 + col],
                    region[(1536 + row) * 4096 + 1536 + col],
                    "poznan ({row},{col})"
                );
            }
        }
        // Swarzedz 4 km at (6144, 0): F0 512² = region rows 1792..2304, cols 2560..3072.
        let swarzedz = derive_city_terrain(Some(&region), 6144.0, 0.0, 4096, 4096).expect("4 km");
        assert_eq!(swarzedz.f0_side, 512);
        for row in 0..512 {
            for col in 0..512 {
                assert_eq!(
                    swarzedz.f0_words[row * 512 + col],
                    region[(1792 + row) * 4096 + 2560 + col],
                    "swarzedz ({row},{col})"
                );
            }
        }
    }

    #[test]
    fn off_grid_2km_city_bilinearly_averages_half_pixel_centres() {
        // Region field: value = (row % 64)*64 + (col % 64) so the bilinear average is observable
        // without exceeding the authored word range.
        let region = region_with(|row, col| ((row % 64) * 64 + (col % 64)) as u16);
        // Suchy Las 2 km at (-3300, 7500): F0 256²; first cell center maps to region
        // (row 2857.5, col 1507.5) => half-pixel average of 4 neighbours rounded half up.
        let suchy = derive_city_terrain(Some(&region), -3300.0, 7500.0, 2048, 2048).expect("2 km");
        assert_eq!(suchy.f0_side, 256);
        let a = (2857 % 64) * 64 + (1507 % 64);
        let b = (2857 % 64) * 64 + (1508 % 64);
        let c = (2858 % 64) * 64 + (1507 % 64);
        let d = (2858 % 64) * 64 + (1508 % 64);
        let avg = (a + b + c + d + 2) / 4;
        assert_eq!(u32::from(suchy.f0_words[0]), avg);
        assert_eq!(
            suchy.anchor_z,
            f32::from(suchy.f0_words[128 * 256 + 128]) / 32.0 - 1024.0
        );
    }

    #[test]
    fn absent_region_terrain_falls_back_to_flat_5696_and_highway_z() {
        let terrain = derive_city_terrain(None, 6144.0, 0.0, 4096, 4096).expect("flat");
        assert_eq!(terrain.f0_side, 512);
        assert!(terrain.f0_words.iter().all(|word| *word == 5696));
        assert_eq!(terrain.anchor_z, -846.0);
    }

    #[test]
    fn wrong_region_field_length_is_a_typed_error() {
        let short = vec![5696_u16; 100];
        assert_eq!(
            derive_city_terrain(Some(&short), 0.0, 0.0, 8192, 8192),
            Err(CityTerrainError::InvalidRegionField {
                actual: 100,
                expected: 4096 * 4096,
            })
        );
    }
}
