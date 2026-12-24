#![forbid(unsafe_code)]

//! Derive synthesized city-state forest/soil EcoMaps from the authored region `eco.png` crop.
//!
//! `regions/<region>/eco.png` decodes to the fixed [`ED_FIELD_SIDE`]² A8R8G8B8 field whose rows
//! are **south-first** (row 0 = south edge; columns west→east; `R=soil`, `G=forest/tree density`,
//! `B=groundwater`; see [`super::tiles::eco_word`] and
//! `crate::schema4::raster::decode_eco_png`). Synthesized city-state EcoMaps are native
//! **south-first** (row 0 = south edge) at 16 m/px (`side = extent / 16`), the same row order
//! as the authored `eco.png` and the city F0 field.
//!
//! For a city centred at `(x, y)` with extent `E` in a region of extent `R`, the city's box
//! `[x − E/2, x + E/2] × [y − E/2, y + E/2]` (metres, origin at the region centre, `+y` north)
//! maps to a `C × C` eco crop with `C = 2048 × E / R` pixels. The crop origin is the nearest eco
//! pixel boundary to the city's west/north edge, so 16 m-aligned map positions (the normal case)
//! crop exactly. State rows keep the on-disk south-first order (row 0 = south edge); columns
//! stay west→east.
//!
//! Eco pixels are `16 / k` metres wide for `k = 32768 / R` (`k` = 1 at 32 km, 4 at 8 km, 8 at
//! 4 km, 16 at 2 km), so each state cell covers a `k × k` eco block. The crop is downsampled by
//! `k` with the pinned 2×2 `sum / 4` rule ([`super::tiles::downsample2`], matching the other
//! raster resampling in the synthesizer) before each byte lane is converted to the state scale.
//!
//! The state-value mapping is `min(lane × 257, 65534)`: `0 → 0`, `255 → 65534`, matching the
//! shipped stock soil default (`65534`) / forest default (`0`) and OpenSCP's forest-authoring
//! scale (`density * 257`, clamped to `65534`). A flat donor eco `(255, 0, 255)` therefore keeps
//! the stock `soil = 65534` / `forest = 0` values unchanged.

use super::state::CityEcoLayers;
use super::tiles::{ED_FIELD_SIDE, ED_FIELD_WORDS, downsample2};
use crate::schema4::{MAX_RASTER_WORD, SUPPORTED_EXTENT_CLASSES_METERS};

/// State EcoMap cell size in metres (`16 m/px`; city EcoMap side = extent / 16).
pub const CITY_ECO_CELL_METERS: u32 = 16;

/// Why a city-state forest/soil crop could not be derived from the region eco field.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum CityEcoError {
    /// The decoded region eco field does not have the fixed 2048² word count.
    #[error(
        "region eco field has {actual} words; expected the {ED_FIELD_SIDE}² field ({ED_FIELD_WORDS} words)"
    )]
    FieldLength {
        /// Supplied word count.
        actual: usize,
    },
    /// The region extent is outside the supported square extent classes.
    #[error(
        "region extent {0} m is not one of the supported extent classes {SUPPORTED_EXTENT_CLASSES_METERS:?}"
    )]
    UnsupportedRegionExtent(u32),
    /// The city extent is outside the supported square extent classes.
    #[error(
        "city extent {0} m is not one of the supported extent classes {SUPPORTED_EXTENT_CLASSES_METERS:?}"
    )]
    UnsupportedCityExtent(u32),
    /// The city extent is larger than the region extent.
    #[error("city extent {city_extent} m exceeds region extent {region_extent} m")]
    CityLargerThanRegion {
        /// City extent in metres.
        city_extent: u32,
        /// Region extent in metres.
        region_extent: u32,
    },
    /// The city centre is not finite.
    #[error("city centre ({x}, {y}) m is not finite")]
    NonFiniteCenter {
        /// Centre X in region-space metres.
        x: f64,
        /// Centre Y in region-space metres.
        y: f64,
    },
    /// The crop derived from the city box falls outside the eco field.
    #[error(
        "city eco crop columns [{col0}..{col1}) / rows [{row0}..{row1}) lie outside the {ED_FIELD_SIDE}² field"
    )]
    CropOutOfBounds {
        /// First crop column (west edge).
        col0: i64,
        /// One past the last crop column (east edge).
        col1: i64,
        /// First crop row measured from the north edge (the north boundary).
        row0: i64,
        /// One past the last crop row measured from the north edge (the south boundary).
        row1: i64,
    },
    /// The crop side does not downsample by a power of two to the state side.
    #[error("city eco crop side {crop_side} px cannot downsample to state side {state_side} px")]
    InvalidCropRatio {
        /// Crop side in eco pixels.
        crop_side: u32,
        /// State EcoMap side in cells.
        state_side: u32,
    },
}

/// Convert one eco byte lane (`0..=255`) to the synthesized state EcoMap scale (`0..=65534`).
///
/// The mapping is `min(lane × 257, 65534)`: `0 → 0` and `255 → 65534`, the same `0..=65534` scale
/// as the stock city maps and OpenSCP's forest authoring. A flat donor eco `(255, 0, 255)`
/// therefore yields `soil = 65534` and `forest = 0`, byte-identical to the stock defaults.
pub const fn eco_lane_to_state(lane: u8) -> u16 {
    let scaled = (lane as u32) * 257;
    if scaled > MAX_RASTER_WORD as u32 {
        MAX_RASTER_WORD
    } else {
        scaled as u16
    }
}

/// Derive one city's south-first state forest/soil layers from the authored region eco field.
///
/// `region_eco` is the row-major `2048²` A8R8G8B8 field decoded by
/// `crate::schema4::raster::decode_eco_png` (south-first rows, west→east columns).
/// `region_extent_meters` and `city_extent_meters` are the square region/city extents;
/// `city_center_meters` is the city box centre in region-space metres (origin at the region
/// centre, `+x` east, `+y` north). Returns the forest (`G` lane) and soil (`R` lane) word maps at
/// side `city_extent_meters / 16`, in native south-first order and already scaled to
/// `0..=65534` ([`eco_lane_to_state`]).
///
/// # Errors
///
/// - [`CityEcoError::FieldLength`] when `region_eco` is not `2048²` words;
/// - [`CityEcoError::UnsupportedRegionExtent`] / [`CityEcoError::UnsupportedCityExtent`] for an
///   extent outside [`SUPPORTED_EXTENT_CLASSES_METERS`];
/// - [`CityEcoError::CityLargerThanRegion`] when the city extent exceeds the region extent;
/// - [`CityEcoError::NonFiniteCenter`] for a non-finite centre;
/// - [`CityEcoError::CropOutOfBounds`] when the rounded city box lies outside the eco field;
/// - [`CityEcoError::InvalidCropRatio`] when the crop cannot power-of-two downsample to the state
///   side.
pub fn city_eco_layers(
    region_eco: &[u32],
    region_extent_meters: u32,
    city_center_meters: (f64, f64),
    city_extent_meters: u32,
) -> Result<CityEcoLayers, CityEcoError> {
    if region_eco.len() != ED_FIELD_WORDS {
        return Err(CityEcoError::FieldLength {
            actual: region_eco.len(),
        });
    }
    if !SUPPORTED_EXTENT_CLASSES_METERS.contains(&region_extent_meters) {
        return Err(CityEcoError::UnsupportedRegionExtent(region_extent_meters));
    }
    if !SUPPORTED_EXTENT_CLASSES_METERS.contains(&city_extent_meters) {
        return Err(CityEcoError::UnsupportedCityExtent(city_extent_meters));
    }
    if city_extent_meters > region_extent_meters {
        return Err(CityEcoError::CityLargerThanRegion {
            city_extent: city_extent_meters,
            region_extent: region_extent_meters,
        });
    }
    let (center_x, center_y) = city_center_meters;
    if !center_x.is_finite() || !center_y.is_finite() {
        return Err(CityEcoError::NonFiniteCenter {
            x: center_x,
            y: center_y,
        });
    }
    // Supported extents are powers of two, so the eco-to-state ratio is a power of two as well:
    // 1 at 32 km, 4 at 8 km, 8 at 4 km and 16 at 2 km.
    let downsample = 32_768 / region_extent_meters;
    let state_side = city_extent_meters / CITY_ECO_CELL_METERS;
    let crop_side = state_side
        .checked_mul(downsample)
        .filter(|side| *side <= ED_FIELD_SIDE)
        .ok_or(CityEcoError::InvalidCropRatio {
            crop_side: state_side.saturating_mul(downsample),
            state_side,
        })?;
    let field_side = f64::from(ED_FIELD_SIDE);
    let eco_scale = field_side / f64::from(region_extent_meters);
    let inset = f64::from(region_extent_meters - city_extent_meters) / 2.0;
    // City west/north edges mapped to eco pixel boundaries: west is `center_x + inset` from the
    // region west edge; north is `inset - center_y` rows down from the region north edge.
    let col0 = ((center_x + inset) * eco_scale).round() as i64;
    // The crop spans north rows `north_row0..north_row0 + crop_side`; its first on-disk
    // (south-first) row is the southernmost row, `field - (north_row0 + crop_side)`.
    let north_row0 = ((inset - center_y) * eco_scale).round() as i64;
    let side_i64 = i64::from(crop_side);
    let col1 = col0 + side_i64;
    let row1 = north_row0 + side_i64;
    let field_i64 = i64::from(ED_FIELD_SIDE);
    if col0 < 0 || north_row0 < 0 || col1 > field_i64 || row1 > field_i64 {
        return Err(CityEcoError::CropOutOfBounds {
            col0,
            col1,
            row0: north_row0,
            row1,
        });
    }
    let crop_side_usize = crop_side as usize;
    let field_side_usize = ED_FIELD_SIDE as usize;
    let mut soil = Vec::with_capacity(crop_side_usize * crop_side_usize);
    let mut forest = Vec::with_capacity(crop_side_usize * crop_side_usize);
    // eco.png rows and the native city EcoMap are both south-first: keep the crop rows in
    // on-disk order so the forest/soil layers align with the region ED field.
    for disk_row in (field_i64 - row1)..(field_i64 - north_row0) {
        let row_start = disk_row as usize * field_side_usize;
        for col in col0..col1 {
            let word = region_eco[row_start + col as usize];
            soil.push(((word >> 16) & 0xFF) as u16);
            forest.push(((word >> 8) & 0xFF) as u16);
        }
    }
    let passes = downsample.trailing_zeros() as usize;
    let mut width = crop_side_usize;
    for _ in 0..passes {
        soil = downsample2(&soil, width);
        forest = downsample2(&forest, width);
        width /= 2;
    }
    if width != state_side as usize {
        return Err(CityEcoError::InvalidCropRatio {
            crop_side,
            state_side,
        });
    }
    let to_state = |lanes: Vec<u16>| -> Vec<u16> {
        lanes
            .into_iter()
            .map(|lane| eco_lane_to_state(lane.min(u16::from(u8::MAX)) as u8))
            .collect()
    };
    Ok(CityEcoLayers {
        forest: to_state(forest),
        soil: to_state(soil),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema4::synthesis::tiles::eco_word;

    #[test]
    fn lanes_scale_to_the_state_range() {
        assert_eq!(eco_lane_to_state(0), 0);
        assert_eq!(eco_lane_to_state(1), 257);
        assert_eq!(eco_lane_to_state(127), 32_639);
        assert_eq!(eco_lane_to_state(128), 32_896);
        assert_eq!(eco_lane_to_state(254), 65_278);
        assert_eq!(eco_lane_to_state(255), 65_534);
    }

    /// Fill the fixed field in south-first disk order from a north-first pixel function.
    fn north_up_field(pixel: impl Fn(usize, usize) -> [u8; 3]) -> Vec<u32> {
        let side = ED_FIELD_SIDE as usize;
        let mut field = Vec::with_capacity(ED_FIELD_WORDS);
        for disk_row in 0..side {
            let north_row = side - 1 - disk_row;
            for col in 0..side {
                let [soil, forest, groundwater] = pixel(north_row, col);
                field.push(eco_word(soil, forest, groundwater));
            }
        }
        field
    }

    #[test]
    fn city_crop_is_south_first_and_keeps_columns_west_to_east() {
        // 32 km region, 4 km city at (6144, 0): north-up crop rows 896..1152, cols 1280..1536.
        const ROW0: usize = 896;
        const COL0: usize = 1280;
        let field = north_up_field(|north_row, col| {
            if (ROW0..ROW0 + 256).contains(&north_row) && (COL0..COL0 + 256).contains(&col) {
                [(north_row - ROW0) as u8, (col - COL0) as u8, 0]
            } else {
                [255, 255, 255]
            }
        });
        let layers = city_eco_layers(&field, 32_768, (6144.0, 0.0), 4096).expect("crop");
        assert_eq!(layers.soil.len(), 256 * 256);
        assert_eq!(layers.forest.len(), 256 * 256);
        for disk_row in 0..256usize {
            for col in 0..256usize {
                let index = disk_row * 256 + col;
                let north_row = 255 - disk_row;
                assert_eq!(
                    layers.soil[index],
                    eco_lane_to_state(north_row as u8),
                    "soil disk row {disk_row} col {col}"
                );
                assert_eq!(
                    layers.forest[index],
                    eco_lane_to_state(col as u8),
                    "forest disk row {disk_row} col {col}"
                );
            }
        }
        // Row 0 is the south edge (on-disk row 1151 of the crop, north row 255): soil 65534;
        // row 255 is the north edge: soil 0. Columns stay west→east: forest 0 at the west edge.
        assert_eq!(layers.soil[0], 65_534);
        assert_eq!(layers.soil[255 * 256], 0);
        assert_eq!(layers.forest[0], 0);
        assert_eq!(layers.forest[255], 65_534);
        assert_eq!(layers.soil[256], eco_lane_to_state(254));
        assert_eq!(layers.forest[128], 32_896);
    }

    #[test]
    fn city_crop_downsamples_finer_eco_fields_with_sum_over_four() {
        // 8 km region, 8 km city at the origin: the 2048² field (4 m/px) covers the 512² state map
        // (16 m/px) at 4×4 pixels per cell; state row 0 is the south edge.
        let field = north_up_field(|north_row, col| {
            let soil = if col < 1024 { 64 } else { 255 };
            let forest = if north_row < 1024 { 255 } else { 0 };
            [soil, forest, 0]
        });
        let layers = city_eco_layers(&field, 8192, (0.0, 0.0), 8192).expect("crop");
        assert_eq!(layers.soil.len(), 512 * 512);
        for south_row in [0usize, 255, 256, 511] {
            for col in [0usize, 255, 256, 511] {
                let index = south_row * 512 + col;
                let north_row = 511 - south_row;
                let expected_soil = if col < 256 {
                    eco_lane_to_state(64)
                } else {
                    eco_lane_to_state(255)
                };
                let expected_forest = if north_row < 256 {
                    eco_lane_to_state(255)
                } else {
                    eco_lane_to_state(0)
                };
                assert_eq!(
                    layers.soil[index], expected_soil,
                    "soil (south_row {south_row},{col})"
                );
                assert_eq!(
                    layers.forest[index], expected_forest,
                    "forest (south_row {south_row},{col})"
                );
            }
        }
    }

    #[test]
    fn invalid_crops_fail_closed() {
        let field = vec![eco_word(255, 0, 255); ED_FIELD_WORDS];
        assert_eq!(
            city_eco_layers(&field[..10], 8192, (0.0, 0.0), 8192),
            Err(CityEcoError::FieldLength { actual: 10 })
        );
        assert_eq!(
            city_eco_layers(&field, 16384, (0.0, 0.0), 8192),
            Err(CityEcoError::UnsupportedRegionExtent(16_384))
        );
        assert_eq!(
            city_eco_layers(&field, 8192, (0.0, 0.0), 16_384),
            Err(CityEcoError::UnsupportedCityExtent(16_384))
        );
        assert_eq!(
            city_eco_layers(&field, 8192, (0.0, 0.0), 32_768),
            Err(CityEcoError::CityLargerThanRegion {
                city_extent: 32_768,
                region_extent: 8192,
            })
        );
        assert!(matches!(
            city_eco_layers(&field, 8192, (f64::NAN, 0.0), 8192),
            Err(CityEcoError::NonFiniteCenter { .. })
        ));
        assert!(matches!(
            city_eco_layers(&field, 32_768, (16_000.0, 0.0), 4096),
            Err(CityEcoError::CropOutOfBounds { .. })
        ));
    }
}
