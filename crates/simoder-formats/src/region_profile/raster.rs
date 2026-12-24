//! Authored data-raster families and their resolution policy table.

use thiserror::Error;

use super::*;

/// One data raster family a region package can carry.
///
/// The policy deliberately covers the **data** rasters (height, water, pollution, deposits) and not
/// the RenderScript render targets, which [`CityDimensionProfile::layer_resolutions`] owns. Every
/// family shares [`AUTHORED_RASTER_METERS_PER_PIXEL`]; the per-family difference is the pixel
/// format:
///
/// | family | role | pixel | bytes/px | why |
/// | --- | --- | --- | --- | --- |
/// | [`Self::TerrainHeight`] | `terrain.height` | `u16` | `2` | the retail F0 field is `L16` |
/// | [`Self::TerrainWater`] | `terrain.water` | `u16` | `2` | a scaled water depth/level field |
/// | [`Self::TerrainPollution`] | `terrain.pollution` | `u16` | `2` | a scaled simulation field |
/// | [`Self::DepositsOre`] | `deposits.ore` | `u8` | `1` | an authored resource amount per cell |
/// | [`Self::DepositsOil`] | `deposits.oil` | `u8` | `1` | an authored resource amount per cell |
///
/// The `water`, `pollution` and deposit rasters are authored by the OpenSCP region-authoring side;
/// the authored data-raster contract only defines what they must meet and records the external
/// change as a follow-up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RasterFamily {
    /// Authored terrain height field (`terrain.height`), `u16`.
    TerrainHeight,
    /// Authored water depth/level field (`terrain.water`), `u16`.
    TerrainWater,
    /// Authored pollution field (`terrain.pollution`), `u16`.
    TerrainPollution,
    /// Authored ore deposit amount (`deposits.ore`), `u8`.
    DepositsOre,
    /// Authored oil deposit amount (`deposits.oil`), `u8`.
    DepositsOil,
}

impl RasterFamily {
    /// Every family the policy defines, in table/log order.
    pub const ALL: [Self; 5] = [
        Self::TerrainHeight,
        Self::TerrainWater,
        Self::TerrainPollution,
        Self::DepositsOre,
        Self::DepositsOil,
    ];

    /// Stable dotted role name used by manifests, logs and declarations.
    pub const fn role(self) -> &'static str {
        match self {
            Self::TerrainHeight => "terrain.height",
            Self::TerrainWater => "terrain.water",
            Self::TerrainPollution => "terrain.pollution",
            Self::DepositsOre => "deposits.ore",
            Self::DepositsOil => "deposits.oil",
        }
    }

    /// Bytes one pixel of this family occupies in the authored package.
    pub const fn bytes_per_pixel(self) -> u32 {
        match self {
            Self::TerrainHeight | Self::TerrainWater | Self::TerrainPollution => 2,
            Self::DepositsOre | Self::DepositsOil => 1,
        }
    }

    /// Resolve a declared role name (`"terrain.height"` …) back to its family.
    pub fn from_role(role: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|family| family.role() == role)
    }
}

/// Why a declared data-raster size was rejected.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RasterResolutionError {
    /// The declaration names a role the policy does not define.
    #[error(
        "region raster '{role}' is not a data-raster family of policy v{RASTER_POLICY_VERSION} \
         (expected terrain.height, terrain.water, terrain.pollution, deposits.ore or deposits.oil)"
    )]
    UnknownFamily {
        /// The unrecognised role text.
        role: String,
    },
    /// The declared side differs from the size the policy derives for this profile.
    #[error(
        "region raster '{role}' declares {declared_side}px but raster policy v{policy_version} \
         requires {expected_side}px for side_meters={side_meters} at {meters_per_pixel} m/px"
    )]
    SizeMismatch {
        /// Stable family role that failed.
        role: String,
        /// Side length the package declares.
        declared_side: u32,
        /// Side length the policy derives for this profile.
        expected_side: u32,
        /// [`RASTER_POLICY_VERSION`] that produced `expected_side`.
        policy_version: u32,
        /// City side length of the declaration.
        side_meters: u32,
        /// [`AUTHORED_RASTER_METERS_PER_PIXEL`] of the derived density.
        meters_per_pixel: u32,
    },
}

/// Derive the authored data-raster side from `side_meters`, reporting whether the ceiling applied.
///
/// `side_meters` is a validated power of two and [`AUTHORED_RASTER_METERS_PER_PIXEL`] is a power of
/// two, so the quotient is a power of two and needs no rounding. The clamp exists so a future
/// larger side cannot accidentally ask for an unbounded raster; for the supported sides
/// (`4096..=32768`) it never applies because `32768 / 8 = 4096 = MAX_LAYER_RT_SIDE`.
pub(super) const fn derived_raster_side(side_meters: u32) -> (u32, bool) {
    let side = side_meters / AUTHORED_RASTER_METERS_PER_PIXEL;
    if side > MAX_LAYER_RT_SIDE {
        (MAX_LAYER_RT_SIDE, true)
    } else {
        (side, false)
    }
}

impl CityDimensionProfile {
    /// Resolve the side of every authored data raster this profile expects.
    ///
    /// This is the **single owner** of the data-raster resolution policy.
    /// The authored height, water, pollution and deposit rasters are not render targets and had
    /// no size owner before: the mod declaration, the loader validation and the future authoring
    /// side all read [`RasterResolutions`] instead of carrying a literal.
    ///
    /// # Rule
    ///
    /// `side_px = side_meters / 8` (one pixel per [`AUTHORED_RASTER_METERS_PER_PIXEL`]), clamped to
    /// [`MAX_LAYER_RT_SIDE`]; the clamp is reported per family and never resizes authored data
    /// silently. `side_meters` is a validated power of two and the density is `8 = 2³`, so every
    /// derived side is a power of two.
    ///
    /// | city side | `terrain.height` | `terrain.water` | `terrain.pollution` | `deposits.ore` | `deposits.oil` |
    /// | --- | --- | --- | --- | --- | --- |
    /// | `2048 m` (retail) | `256²` u16 | `256²` u16 | `256²` u16 | `256²` u8 | `256²` u8 |
    /// | `4096 m` | `512²` | `512²` | `512²` | `512²` | `512²` |
    /// | `8192 m` | `1024²` | `1024²` | `1024²` | `1024²` | `1024²` |
    /// | `16384 m` | `2048²` | `2048²` | `2048²` | `2048²` | `2048²` |
    /// | `32768 m` | `4096²` | `4096²` | `4096²` | `4096²` | `4096²` |
    ///
    /// At retail `2048 m` the density reproduces the retail F0 `256²` tile exactly
    /// ([`RETAIL_F0_RASTER_SIDE`]), so the vanilla profile needs no special case and the retail
    /// mount is untouched: this table is consulted only for an **authored** region package.
    ///
    /// # Memory table (`side² × bytes_per_pixel`, summed over the five families = `8 B/px`)
    ///
    /// | city side | side px | per family | 5-family total |
    /// | --- | --- | --- | --- |
    /// | `4096 m` | `512` | `0.5 MiB` u16 / `0.25 MiB` u8 | `2.0 MiB` |
    /// | `8192 m` | `1024` | `2.0 MiB` u16 / `1.0 MiB` u8 | `8.0 MiB` |
    /// | `16384 m` | `2048` | `8.0 MiB` u16 / `4.0 MiB` u8 | `32.0 MiB` |
    /// | `32768 m` | `4096` | `32.0 MiB` u16 / `16.0 MiB` u8 | `128.0 MiB` |
    ///
    /// That is well below the render-target layer set ([`Self::layer_resolutions`]), so the data
    /// rasters are not the memory constraint; the table exists so the loader can refuse a package
    /// that would not fit the policy instead of trusting its declared size.
    ///
    /// # Schema 4
    ///
    /// Schema 4 owns the manifest shape; this method is the function it will call to validate a
    /// declared raster side. Nothing here is deserialized, so the schema-4 change can reuse it
    /// without a second policy copy.
    pub const fn raster_resolutions(&self) -> RasterResolutions {
        let (side_px, clamped) = derived_raster_side(self.side_meters);
        RasterResolutions::new(self.side_meters, side_px, clamped)
    }
}

/// Resolved size and pixel format of one authored data raster.
///
/// Produced by [`RasterResolutions::get`]; the declared side a package ships must equal
/// [`RasterResolution::side_px`] or the declaration is refused with [`RasterResolutionError`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RasterResolution {
    /// Which data raster this resolves.
    pub family: RasterFamily,
    /// Required pixels per edge.
    pub side_px: u32,
    /// Bytes per pixel of the authored format ([`RasterFamily::bytes_per_pixel`]).
    pub bytes_per_pixel: u32,
    /// Whether [`MAX_LAYER_RT_SIDE`] reduced the derived side.
    pub clamped: bool,
}

impl RasterResolution {
    /// Stable dotted role name (`"terrain.height"` …).
    pub const fn role(&self) -> &'static str {
        self.family.role()
    }

    /// Bytes this raster occupies at the resolved side: `side² × bytes_per_pixel`.
    pub const fn bytes(&self) -> u64 {
        let side = self.side_px as u64;
        side * side * self.bytes_per_pixel as u64
    }
}

/// The authored data-raster table of one [`CityDimensionProfile`].
///
/// Produced by [`CityDimensionProfile::raster_resolutions`]. Every family shares one derived side
/// and differs only in pixel format, so the table is an array over [`RasterFamily::ALL`] rather than
/// five independent fields — a caller cannot forget a family or invent a sixth size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RasterResolutions {
    side_meters: u32,
    resolutions: [RasterResolution; 5],
}

impl RasterResolutions {
    /// Build the table from one derived side; every family shares it.
    const fn new(side_meters: u32, side_px: u32, clamped: bool) -> Self {
        let mut resolutions = [RasterResolution {
            family: RasterFamily::TerrainHeight,
            side_px,
            bytes_per_pixel: 0,
            clamped,
        }; RasterFamily::ALL.len()];
        let mut index = 0;
        while index < RasterFamily::ALL.len() {
            let family = RasterFamily::ALL[index];
            resolutions[index] = RasterResolution {
                family,
                side_px,
                bytes_per_pixel: family.bytes_per_pixel(),
                clamped,
            };
            index += 1;
        }
        Self {
            side_meters,
            resolutions,
        }
    }

    /// City side length that produced this table.
    pub const fn side_meters(&self) -> u32 {
        self.side_meters
    }

    /// Policy version that produced this table ([`RASTER_POLICY_VERSION`]).
    pub const fn policy_version(&self) -> u32 {
        RASTER_POLICY_VERSION
    }

    /// Every family, in [`RasterFamily::ALL`] order.
    pub const fn all(&self) -> [RasterResolution; 5] {
        self.resolutions
    }

    /// Resolve one family, which is total because `resolutions` mirrors [`RasterFamily::ALL`].
    pub const fn get(&self, family: RasterFamily) -> RasterResolution {
        match family {
            RasterFamily::TerrainHeight => self.resolutions[0],
            RasterFamily::TerrainWater => self.resolutions[1],
            RasterFamily::TerrainPollution => self.resolutions[2],
            RasterFamily::DepositsOre => self.resolutions[3],
            RasterFamily::DepositsOil => self.resolutions[4],
        }
    }

    /// Required side for one family.
    pub const fn side_px(&self, family: RasterFamily) -> u32 {
        self.get(family).side_px
    }

    /// Total bytes of all five rasters (`side² × 8 B/px` for the supported set).
    pub const fn total_bytes(&self) -> u64 {
        let mut total = 0u64;
        let mut index = 0;
        while index < self.resolutions.len() {
            total += self.resolutions[index].bytes();
            index += 1;
        }
        total
    }

    /// Summed bytes per pixel of every family (`8` for the current five).
    pub const fn bytes_per_pixel_total(&self) -> u32 {
        let mut total = 0u32;
        let mut index = 0;
        while index < self.resolutions.len() {
            total += self.resolutions[index].bytes_per_pixel;
            index += 1;
        }
        total
    }

    /// Names of the families [`MAX_LAYER_RT_SIDE`] reduced, or `"none"`.
    pub const fn clamp_label(&self) -> &'static str {
        if self.resolutions[0].clamped {
            "all"
        } else {
            "none"
        }
    }

    /// Reject a declared side that differs from the policy.
    ///
    /// Never resizes or rounds the declared value: an authored package either matches the policy or
    /// fails the declaration with [`RasterResolutionError::SizeMismatch`] naming role, declared
    /// size, expected size and policy version.
    pub fn validate(
        &self,
        family: RasterFamily,
        declared_side: u32,
    ) -> Result<RasterResolution, RasterResolutionError> {
        let resolution = self.get(family);
        if declared_side != resolution.side_px {
            return Err(RasterResolutionError::SizeMismatch {
                role: family.role().to_string(),
                declared_side,
                expected_side: resolution.side_px,
                policy_version: RASTER_POLICY_VERSION,
                side_meters: self.side_meters,
                meters_per_pixel: AUTHORED_RASTER_METERS_PER_PIXEL,
            });
        }
        Ok(resolution)
    }

    /// Reject a declared `role → side` pair, resolving the role first.
    ///
    /// # Errors
    ///
    /// [`RasterResolutionError::UnknownFamily`] when `role` is not a policy family and
    /// [`RasterResolutionError::SizeMismatch`] when the side differs.
    pub fn validate_role(
        &self,
        role: &str,
        declared_side: u32,
    ) -> Result<RasterResolution, RasterResolutionError> {
        let Some(family) = RasterFamily::from_role(role) else {
            return Err(RasterResolutionError::UnknownFamily {
                role: role.to_string(),
            });
        };
        self.validate(family, declared_side)
    }

    /// The one bounded `raster-resolutions …` line the loader logs for an authored profile.
    ///
    /// Format: `raster-resolutions side=8192 policy=1 height=1024 water=1024 pollution=1024
    /// ore=1024 oil=1024 memory=8.0MiB clamp=none`.
    pub fn log_line(&self) -> String {
        format!(
            "raster-resolutions side={} policy={} height={} water={} pollution={} ore={} \
             oil={} memory={:.1}MiB clamp={}",
            self.side_meters,
            RASTER_POLICY_VERSION,
            self.side_px(RasterFamily::TerrainHeight),
            self.side_px(RasterFamily::TerrainWater),
            self.side_px(RasterFamily::TerrainPollution),
            self.side_px(RasterFamily::DepositsOre),
            self.side_px(RasterFamily::DepositsOil),
            self.total_bytes() as f64 / (1024.0 * 1024.0),
            self.clamp_label(),
        )
    }
}
