#![forbid(unsafe_code)]

//! Deposit-mask resampling to the eco-side state map.
//!
//! Lead decision: authored deposit masks are class rasters (`1024²` at 8 km, `4096²`
//! 32 km) while the EcoGame state maps are eco side (`512²` at 8 km, `256²` at 4 km, `2048²` at
//! 32 km). The conversion is the same deterministic **2×2 box `sum / 4` truncation** used for the
//! F0 pyramid ([`super::tiles::downsample2`]), repeated `class / eco` times; ratios are powers of
//! two and the `0..=65534` word range is preserved (a box average of values in `0..=65534` stays in
//! range).
//!
//! For an 8 km city: `1024² → 512²` (one pass). For a 4 km city: `1024² → 256²` (two passes).
//! The same rule is used for every deposit layer; non-overridden layers keep the stock FULL
//! (`65534`) state map.

use thiserror::Error;

use super::tiles::downsample2;

/// Why a deposit mask could not be resampled to the eco side.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ResampleError {
    /// The mask word count does not fill the declared class.
    #[error("deposit mask has {actual} words; the class {class_px} px square needs {expected}")]
    InvalidLength {
        /// Declared raster class in pixels.
        class_px: u32,
        /// Expected word count (`class²`).
        expected: usize,
        /// Supplied word count.
        actual: usize,
    },
    /// The class does not divide by the eco side by a power of two.
    #[error(
        "deposit mask class {class_px} px does not map to eco side {eco_side} px by a power-of-two \
         ratio"
    )]
    InvalidRatio {
        /// Declared raster class in pixels.
        class_px: u32,
        /// Eco-side state map side in words.
        eco_side: u32,
    },
}

/// Resample a deposit mask (`class_px²` words) to the eco-side state map (`eco_side²`).
///
/// Applies `downsample2` `class_px / eco_side` times: every 2×2 box contributes
/// `(a + b + c + d) / 4` with truncation, row-major. `class_px` and `eco_side` must be non-zero
/// powers of two with `class_px >= eco_side`, and `mask.len()` must be exactly `class_px²`.
///
/// # Errors
///
/// Returns [`ResampleError::InvalidLength`] for a mask that does not fill the class and
/// [`ResampleError::InvalidRatio`] when the class/eco ratio is not a power of two.
pub fn masks_downsample(
    mask: &[u16],
    class_px: u32,
    eco_side: u32,
) -> Result<Vec<u16>, ResampleError> {
    let expected = (class_px as usize) * (class_px as usize);
    if mask.len() != expected {
        return Err(ResampleError::InvalidLength {
            class_px,
            expected,
            actual: mask.len(),
        });
    }
    let ratio = class_px
        .checked_div(eco_side)
        .filter(|ratio| {
            eco_side != 0
                && class_px.is_multiple_of(eco_side)
                && *ratio >= 1
                && ratio.is_power_of_two()
        })
        .ok_or(ResampleError::InvalidRatio { class_px, eco_side })?;
    let passes = ratio.trailing_zeros() as usize;
    let mut current = mask.to_vec();
    let mut width = class_px as usize;
    for _ in 0..passes {
        current = downsample2(&current, width);
        width /= 2;
    }
    Ok(current)
}
