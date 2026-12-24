#![forbid(unsafe_code)]

//! Legacy re-export of the region-domain seam catalogue.
//!
//! The canonical home of [`RegionSeam`], [`PATCHED_SEAMS`] and [`ResolvedRegionSeams`] is
//! [`crate::hooks::domains::region`]; this module keeps the historical `hooks::seams` path working
//! for the call sites that still reference it.

pub use crate::hooks::domains::region::{
    PATCHED_SEAMS, RegionDecalExtentWord, RegionSeam, ResolvedRegionSeams,
};
