//! Dev-only observation of the retail `cZoningGrid` layout fields.
//!
//! Stage 2 of `MiamiCenter/Simoder#41` needs three facts that neither the documentation nor the
//! analysis image can settle: the raster `step`, the grid origin, and the two float constants the
//! retail body scales with. The analysis image keeps only executable sections, so the constants live
//! outside it; this module describes the record a probe logs from a live process.
//!
//! Nothing here reads memory: it formats and parses one observation so the probe stays a thin caller
//! and the record shape is covered by tests on every target.

/// One `cZoningGrid` layout observation taken from a live process.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ZoningLayoutSample {
    /// Address of the `cZoningGrid` instance the fields were read from.
    pub this_ptr: usize,
    /// Grid origin on the X axis (`[this+0x708]`).
    pub origin_x: f32,
    /// Grid origin on the Z axis (`[this+0x70C]`).
    pub origin_z: f32,
    /// Raster step the cell index divides by (`[this+0x718]`).
    pub step: f32,
    /// Constant at `image_base + 0xD84CDC`, the numerator of the step scale.
    pub scale_numerator: f32,
    /// Constant at `image_base + 0xD041F8`, the sub-cell scale.
    pub subcell_scale: f32,
}

/// Prefix of the log record, stable and greppable.
pub(crate) const LAYOUT_RECORD_PREFIX: &str = "REGION_GRID_LAYOUT";

impl ZoningLayoutSample {
    /// Render one single-line record for the loader log.
    ///
    /// Field names are stable so `scripts` and humans can grep them; floats use six decimals because
    /// `subcell_scale` is expected near `0.03` and three would hide its exact value.
    pub(crate) fn record(&self) -> String {
        format!(
            "{LAYOUT_RECORD_PREFIX} this=0x{:08X} origin=({:.6},{:.6}) step={:.6} scale={:.6} substep={:.6}",
            self.this_ptr,
            self.origin_x,
            self.origin_z,
            self.step,
            self.scale_numerator,
            self.subcell_scale
        )
    }

    /// Parse a record produced by [`Self::record`].
    ///
    /// Used by the tests that freeze the format; the shipped probe only writes records.
    #[cfg(test)]
    pub(crate) fn parse(line: &str) -> Option<Self> {
        let rest = line.trim().strip_prefix(LAYOUT_RECORD_PREFIX)?;
        let mut this_ptr = None;
        let mut origin_x = None;
        let mut origin_z = None;
        let mut step = None;
        let mut scale_numerator = None;
        let mut subcell_scale = None;
        for token in rest.split_whitespace() {
            let (key, value) = token.split_once('=')?;
            match key {
                "this" => {
                    this_ptr = Some(
                        usize::from_str_radix(value.trim_start_matches("0x"), 16).ok()?,
                    );
                }
                "origin" => {
                    let inner = value.strip_prefix('(')?.strip_suffix(')')?;
                    let (x, z) = inner.split_once(',')?;
                    origin_x = Some(x.parse().ok()?);
                    origin_z = Some(z.parse().ok()?);
                }
                "step" => step = Some(value.parse().ok()?),
                "scale" => scale_numerator = Some(value.parse().ok()?),
                "substep" => subcell_scale = Some(value.parse().ok()?),
                _ => return None,
            }
        }
        Some(Self {
            this_ptr: this_ptr?,
            origin_x: origin_x?,
            origin_z: origin_z?,
            step: step?,
            scale_numerator: scale_numerator?,
            subcell_scale: subcell_scale?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::ZoningLayoutSample;

    fn sample() -> ZoningLayoutSample {
        ZoningLayoutSample {
            this_ptr: 0x1234_ABCD,
            origin_x: -1024.0,
            origin_z: 2048.5,
            step: 256.0,
            scale_numerator: 1.0,
            subcell_scale: 0.03125,
        }
    }

    #[test]
    fn record_round_trips_through_parse() {
        let sample = sample();
        assert_eq!(ZoningLayoutSample::parse(&sample.record()), Some(sample));
    }

    #[test]
    fn record_keeps_six_decimals_for_the_subcell_scale() {
        let line = sample().record();
        assert!(line.contains("substep=0.031250"), "got: {line}");
        assert!(line.contains("this=0x1234ABCD"), "got: {line}");
        assert!(line.contains("origin=(-1024.000000,2048.500000)"), "got: {line}");
    }

    #[test]
    fn parse_rejects_a_foreign_or_truncated_record() {
        assert_eq!(ZoningLayoutSample::parse("REGION_PROBE: something else"), None);
        let line = sample().record();
        let truncated = line.split(" step=").next().unwrap();
        assert_eq!(ZoningLayoutSample::parse(truncated), None);
    }
}
