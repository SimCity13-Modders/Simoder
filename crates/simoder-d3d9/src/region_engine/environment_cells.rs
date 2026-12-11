#![forbid(unsafe_code)]

//! Environment-scoped retail dimension cells of `SimCity.exe 10.3.6.0`.
//!
//! Two values in the retail image are *data*, not code, yet they define the world extent of the
//! loaded terrain page and the control-map projection:
//!
//! - `0x00D23738` holds `2048.0f` — the control-map orthographic extent, the region-page tile
//!   width multiplier and the stamp projection width. It is read by the top-down projection
//!   (`0x006824E3` / `0x00682501`), the `cTerrainPage::StampTheMaps` page unit (`0x00C0A64E`) and
//!   its two ortho-align arguments (`0x00C0A7DF` / `0x00C0A814`), plus the terrain-page geometry
//!   readers. This is the "invisible square" beyond which roads cannot be placed.
//! - `0x00D037FC` holds `1024.0f` — the half extent subtracted from the city position in
//!   [`super::RegionSeam::StampHalf`] (`mPosInRegion - 1024`) and the terrain-page base offset.
//!
//! A custom `8192 m` city has to replace both cells with `side_meters` and `side_meters / 2` for
//! as long as the *city* is the active context, and restore the retail values when the region map
//! view (or a vanilla city) takes over. The retail originals are never assumed here: the installer
//! reads them from live memory at install time and [`EnvironmentDataPatch::install`] fails closed
//! unless they are exactly `2048.0f` / `1024.0f`.
//!
//! # Single owner
//!
//! [`EnvironmentDataPatch`] is the only place that decides which words the cells hold. It is a pure
//! state machine: it verifies the retail originals, receives the desired words and performs a write
//! only when the desired words differ from what it last applied. That makes a duplicate apply a
//! no-op ("impossible to run twice") and a vanilla transition an explicit restore, so a custom
//! city's dimensions cannot leak into a later vanilla session. The native read/write of the two
//! cells lives in `region_engine::hooks`, the only module allowed to touch process memory.
//!
//! RVAs are image-relative (`image_base + rva`); the absolute VAs below are the retail addresses
//! baked into the verified `10.3.6.0` instruction operands and are only used as cross-check
//! anchors in tests.

use super::profile::VANILLA_CITY_SIDE_METERS;

/// RVA of the retail control-map extent cell (`2048.0f` at VA `0x00D23738`).
pub const CONTROL_EXTENT_CELL_RVA: u32 = 0x0092_3738;
/// Retail control extent in meters (`VANILLA_CITY_SIDE_METERS`).
pub const RETAIL_CONTROL_EXTENT_METERS: f32 = VANILLA_CITY_SIDE_METERS as f32;

/// RVA of the retail terrain-page half extent cell (`1024.0f` at VA `0x00D037FC`).
pub const HALF_EXTENT_CELL_RVA: u32 = 0x0090_37FC;

/// Retail virtual address of the control-map extent cell.
pub const CONTROL_EXTENT_CELL_VA: u32 = 0x00D2_3738;

/// Retail virtual address of the terrain-page half extent cell.
pub const HALF_EXTENT_CELL_VA: u32 = 0x00D0_37FC;

/// Retail `1024.0f` half extent (`RETAIL_CONTROL_EXTENT_METERS / 2`).
pub const RETAIL_HALF_EXTENT_METERS: f32 = 1024.0;

/// Bit pattern of the retail control-map extent (`2048.0f`).
pub const RETAIL_CONTROL_EXTENT_BITS: u32 = 2048.0f32.to_bits();

/// Bit pattern of the retail half extent (`1024.0f`).
pub const RETAIL_HALF_EXTENT_BITS: u32 = 1024.0f32.to_bits();

/// The two `f32` bits stored in the environment-scoped dimension cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellWords {
    /// `[0x00D23738]` bits: control-map extent / page unit / stamp align width.
    pub control_extent_bits: u32,
    /// `[0x00D037FC]` bits: terrain-page half extent.
    pub half_extent_bits: u32,
}

impl CellWords {
    /// The retail `2048.0f` / `1024.0f` pair a vanilla `2048 m` city expects.
    pub const fn retail() -> Self {
        Self {
            control_extent_bits: RETAIL_CONTROL_EXTENT_BITS,
            half_extent_bits: RETAIL_HALF_EXTENT_BITS,
        }
    }

    /// Interpret real memory read from the two cells.
    pub const fn from_live(control_extent_bits: u32, half_extent_bits: u32) -> Self {
        Self {
            control_extent_bits,
            half_extent_bits,
        }
    }

    /// Whether these are the retail `2048.0f` / `1024.0f` bits.
    pub fn is_retail(self) -> bool {
        self == Self::retail()
    }
}

/// Select the cell words for the current city context.
///
/// `city_custom_active` is [`super::RegionEnvironmentRegistry::is_city_custom_active`]: a
/// non-vanilla profile is selected **and** the recently initialized `cEcoGame` instance is that
/// profile's city. Every other context — no profile, vanilla profile, and the region map view while
/// a custom city is loaded — returns the retail pair, which is what makes the data patch
/// environment-scoped instead of process-scoped.
pub fn desired_cells(
    city_custom_active: bool,
    side_meters_bits: u32,
    half_extent_bits: u32,
) -> CellWords {
    if city_custom_active {
        CellWords::from_live(side_meters_bits, half_extent_bits)
    } else {
        CellWords::retail()
    }
}

/// Single-owner state machine for the two environment-scoped dimension cells.
///
/// Installation verifies the retail originals; afterwards [`Self::sync`] is the only mutation.
/// It records the last written pair so:
///
/// - applying the same pair twice writes once (the loader and the `cEcoGame` instance gate may
///   both request a sync in the same transition);
/// - a return to a vanilla/region context writes the retail pair back even if a custom pair is
///   still applied (no leak across a vanilla session).
#[derive(Debug, Clone)]
pub struct EnvironmentDataPatch {
    retail: CellWords,
    applied: Option<CellWords>,
}

impl EnvironmentDataPatch {
    /// Verify the observed live cell words against the retail contract.
    ///
    /// # Errors
    ///
    /// Returns an error naming the observed bits when either cell is not `2048.0f` / `1024.0f`.
    /// The caller must fail the whole bootstrap install instead of writing over an unknown value;
    /// hardcoding the pair would silently corrupt a build whose cells moved.
    pub fn install(observed: CellWords) -> Result<Self, String> {
        if !observed.is_retail() {
            return Err(format!(
                "environment dimension cells are not retail: [0x00D23738]={:#010X} (expected {:#010X}), \
                 [0x00D037FC]={:#010X} (expected {:#010X})",
                observed.control_extent_bits,
                RETAIL_CONTROL_EXTENT_BITS,
                observed.half_extent_bits,
                RETAIL_HALF_EXTENT_BITS,
            ));
        }
        Ok(Self {
            retail: observed,
            applied: None,
        })
    }

    /// The verified retail pair read at install time.
    pub const fn retail(&self) -> CellWords {
        self.retail
    }

    /// The pair this patch last wrote, or `None` while the cells still hold the retail values.
    pub const fn applied(&self) -> Option<CellWords> {
        self.applied
    }

    /// Move the cells to `desired`, writing only when that is a real transition.
    ///
    /// Returns whether a write happened. A failed write leaves the recorded state unchanged, so a
    /// later sync retries instead of claiming the cells were already correct.
    ///
    /// # Errors
    ///
    /// Propagates the writer's error unchanged.
    pub fn sync(
        &mut self,
        desired: CellWords,
        write: &mut impl FnMut(CellWords) -> Result<(), String>,
    ) -> Result<bool, String> {
        if self.applied == Some(desired) {
            return Ok(false);
        }
        write(desired)?;
        self.applied = Some(desired);
        Ok(true)
    }

    /// Restore the verified retail pair regardless of the current state.
    ///
    /// # Errors
    ///
    /// Propagates the writer's error unchanged.
    pub fn restore(&mut self, write: &mut impl FnMut(CellWords) -> Result<(), String>) -> Result<bool, String> {
        self.sync(self.retail, write)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn writer(log: &mut Vec<CellWords>) -> impl FnMut(CellWords) -> Result<(), String> + '_ {
        move |words| {
            log.push(words);
            Ok(())
        }
    }

    #[test]
    fn retail_bits_match_the_verified_live_values() {
        // Verified from `.analysis/city-load-102/image2.bin` at RVA 0x00923738 / 0x009037FC
        // (file offset = RVA, image base 0x00400000): 2048.0f and 1024.0f.
        assert_eq!(RETAIL_CONTROL_EXTENT_BITS, 0x4500_0000);
        assert_eq!(RETAIL_HALF_EXTENT_BITS, 0x4480_0000);
        assert_eq!(RETAIL_CONTROL_EXTENT_METERS, 2048.0);
        assert_eq!(RETAIL_HALF_EXTENT_METERS, 1024.0);
        assert_eq!(RETAIL_HALF_EXTENT_METERS, RETAIL_CONTROL_EXTENT_METERS / 2.0);
        assert!(CellWords::retail().is_retail());
    }

    #[test]
    fn a_mismatched_anchor_fails_closed_without_any_write() {
        for observed in [
            CellWords::from_live(0x4500_0001, RETAIL_HALF_EXTENT_BITS),
            CellWords::from_live(RETAIL_CONTROL_EXTENT_BITS, 0x4480_0001),
            CellWords::from_live(RETAIL_HALF_EXTENT_BITS, RETAIL_CONTROL_EXTENT_BITS),
        ] {
            let error = EnvironmentDataPatch::install(observed).expect_err("must fail closed");
            assert!(
                error.contains("not retail"),
                "unexpected error text: {error}"
            );
        }
    }

    #[test]
    fn a_custom_city_writes_the_profile_extents_and_restores_them() {
        let mut patch = EnvironmentDataPatch::install(CellWords::retail()).expect("retail cells");
        let mut log = Vec::new();
        let custom = desired_cells(
            true,
            8192.0f32.to_bits(),
            4096.0f32.to_bits(),
        );
        assert_eq!(custom.control_extent_bits, 8192.0f32.to_bits());
        assert_eq!(custom.half_extent_bits, 4096.0f32.to_bits());

        assert!(patch.sync(custom, &mut writer(&mut log)).unwrap());
        assert_eq!(log, vec![custom]);
        assert_eq!(patch.applied(), Some(custom));

        // The loader and the `cEcoGame` instance gate can both request the same transition.
        assert!(!patch.sync(custom, &mut writer(&mut log)).unwrap());
        assert_eq!(log, vec![custom], "a duplicate apply must not write twice");

        // Region map view / vanilla city: restore the retail pair, never the custom one.
        let vanilla = desired_cells(false, 8192.0f32.to_bits(), 4096.0f32.to_bits());
        assert_eq!(vanilla, CellWords::retail());
        assert!(patch.sync(vanilla, &mut writer(&mut log)).unwrap());
        assert_eq!(log, vec![custom, CellWords::retail()]);
        assert_eq!(patch.applied(), Some(CellWords::retail()));
        assert!(!patch.restore(&mut writer(&mut log)).unwrap());
        assert_eq!(log.len(), 2, "an already-restored patch writes nothing");
    }

    #[test]
    fn a_failed_write_is_retried_instead_of_recorded() {
        let mut patch = EnvironmentDataPatch::install(CellWords::retail()).unwrap();
        let custom = CellWords::from_live(8192.0f32.to_bits(), 4096.0f32.to_bits());
        let mut attempts = 0;
        let mut failing = |_: CellWords| -> Result<(), String> {
            attempts += 1;
            Err("protected page".to_string())
        };
        assert!(patch.sync(custom, &mut failing).is_err());
        assert_eq!(patch.applied(), None, "a rejected write must not be recorded");
        assert_eq!(attempts, 1);

        let mut writes = Vec::new();
        assert!(patch.sync(custom, &mut writer(&mut writes)).unwrap());
        assert_eq!(writes, vec![custom]);
    }
}
