#![forbid(unsafe_code)]

//! Parsing and validation of a declared region/city manifest.
//!
//! A mod ships one declaration: a region `id`, its resource list, and the cities it declares. Each
//! city names the region `box` it occupies, the host `environment` id that selects it, the city side
//! length, and optionally the four secondary raster sizes.
//!
//! # Why validation lives here
//!
//! [`CityDimensionProfile`] moved below this crate, so a declaration can be validated by the crate
//! that parses it. That makes an invalid declaration unrepresentable: [`DeclaredCity`] only ever
//! holds a profile the engine can build, and an author learns about an impossible raster combination
//! from the parse error, not from a partially applied mod.
//!
//! The scripted path (`registerRegionEnvironment`) validates through the same
//! `CityDimensionProfile` constructor in the loader, so a TOON declaration and a Luau/TS/JS one
//! cannot disagree about what is legal.

use std::collections::BTreeMap;

use serde::Deserialize;
use simoder_formats::region_profile::{
    CityDimensionProfile, LayerVariant, RasterResolutionError, RasterResolutions,
    RegionProfileError, VANILLA_CITY_SIDE_METERS,
};
use thiserror::Error;

/// Validated region declaration.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(try_from = "RawRegionDeclaration")]
pub struct RegionDeclaration {
    region_id: String,
    resources: Vec<String>,
    cities: Vec<DeclaredCity>,
}

/// One declared city: its region `box`, host `environment`, and validated dimensions.
#[derive(Debug, Clone, PartialEq)]
pub struct DeclaredCity {
    box_id: String,
    environment: u64,
    profile: CityDimensionProfile,
    declared_rasters: BTreeMap<String, u32>,
}

/// Why a region declaration was rejected.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RegionDeclarationError {
    /// The region has no `id`.
    #[error("region.id: must not be empty")]
    EmptyRegionId,
    /// A city entry names no `box`.
    #[error("region.city[{index}].box: must not be empty")]
    EmptyBox {
        /// Position of the offending city entry.
        index: usize,
    },
    /// A city entry declares the reserved host id `0`.
    #[error("region.city[{index}].environment: 0 is reserved for vanilla cities")]
    ReservedEnvironment {
        /// Position of the offending city entry.
        index: usize,
    },
    /// Two city entries claim the same host `environment`, so only one could ever be selected.
    #[error("region.city[{index}].environment: {environment} is already declared by another city")]
    DuplicateEnvironment {
        /// Position of the duplicate entry.
        index: usize,
        /// The environment id declared twice.
        environment: u64,
    },
    /// A city entry produced an invalid [`CityDimensionProfile`].
    #[error("region.city[{index}]: {source}")]
    Profile {
        /// Position of the offending city entry.
        index: usize,
        /// Underlying validation failure.
        source: RegionProfileError,
    },
    /// A declared data-raster side does not match the [`RasterResolutions`] policy.
    #[error("region.city[{index}].rasters: {source}")]
    DeclaredRaster {
        /// Position of the offending city entry.
        index: usize,
        /// Typed policy rejection naming role, declared size, expected size and policy version.
        source: RasterResolutionError,
    },
    /// A `resources` entry is empty.
    #[error("region.resources[{index}]: must not be empty")]
    EmptyResource {
        /// Position of the offending entry.
        index: usize,
    },
    /// A `resources` entry is not a relative asset path.
    #[error("region.resources[{index}]: '{entry}' must be relative and use '/' separators")]
    NonRelativeResource {
        /// Position of the offending entry.
        index: usize,
        /// The rejected entry.
        entry: String,
    },
    /// A `resources` entry climbs out of the region directory.
    #[error("region.resources[{index}]: '{entry}' must not contain a '..' segment")]
    ParentSegmentResource {
        /// Position of the offending entry.
        index: usize,
        /// The rejected entry.
        entry: String,
    },
    /// A `resources` entry uses a character outside the accepted asset-path set.
    #[error("region.resources[{index}]: '{entry}' contains a disallowed character")]
    InvalidResourceCharacter {
        /// Position of the offending entry.
        index: usize,
        /// The rejected entry.
        entry: String,
    },
    /// A `resources` entry names a retail package, which a mod may not redistribute.
    #[error("region.resources[{index}]: '{entry}' is a retail package and cannot be redistributed")]
    VanillaCopyViolation {
        /// Position of the offending entry.
        index: usize,
        /// The rejected entry.
        entry: String,
    },
}

impl RegionDeclaration {
    /// Build a validated declaration from programmatic inputs (used by the Schema 4 adapter).
    ///
    /// Runs the exact same validation as the deserialized path (`TryFrom<RawRegionDeclaration>`):
    /// non-empty region id, non-empty city boxes, reserved/duplicate environment checks,
    /// [`CityDimensionProfile`] validation, `[rasters]` policy checks, and resource path checks
    /// (relative, no `..`, no retail package copies). Resource and city counts are bounded only
    /// by the strict `.toon` document byte ceiling ([`simoder_formats::toon::TOON_MAX_FILE_BYTES`])
    /// for a file declaration, not by a fixed list count.
    ///
    /// # Errors
    ///
    /// Returns the same typed [`RegionDeclarationError`] as the deserialized declaration.
    pub fn new(
        region_id: impl Into<String>,
        resources: Vec<String>,
        cities: Vec<DeclaredCitySpec>,
    ) -> Result<Self, RegionDeclarationError> {
        let raw = RawRegionDeclaration {
            id: region_id.into(),
            resources,
            city: cities
                .into_iter()
                .map(|spec| RawCityDeclaration {
                    box_id: spec.box_id,
                    environment: spec.environment,
                    side_meters: spec.side_meters,
                    eco_side: spec.eco_side,
                    f0_side: spec.f0_side,
                    physics_face: spec.physics_face,
                    control_rt_side: spec.control_rt_side,
                    rasters: if spec.rasters.is_empty() {
                        None
                    } else {
                        Some(spec.rasters)
                    },
                    layer_variant: spec.layer_variant,
                })
                .collect(),
        };
        Self::try_from(raw)
    }

    /// Declared region identifier.
    pub fn region_id(&self) -> &str {
        &self.region_id
    }

    /// Resource paths the region needs, in declaration order.
    pub fn resources(&self) -> &[String] {
        &self.resources
    }

    /// Declared cities, in declaration order.
    pub fn cities(&self) -> &[DeclaredCity] {
        &self.cities
    }
}

impl DeclaredCity {
    /// Region `box` this city occupies.
    pub fn box_id(&self) -> &str {
        &self.box_id
    }

    /// Host `environment` id that selects this city.
    pub const fn environment(&self) -> u64 {
        self.environment
    }

    /// Validated dimension profile for this city.
    pub const fn profile(&self) -> CityDimensionProfile {
        self.profile
    }

    /// Data-raster table the profile's dimension policy expects.
    pub const fn raster_resolutions(&self) -> RasterResolutions {
        self.profile.raster_resolutions()
    }

    /// Declared `role → side px` pairs, in declaration order.
    ///
    /// Every entry was already checked against [`Self::raster_resolutions`], so this is the
    /// author's accepted declaration and not a second size source.
    pub fn declared_rasters(&self) -> &BTreeMap<String, u32> {
        &self.declared_rasters
    }
}

/// Programmatic city input for [`RegionDeclaration::new`].
///
/// Mirrors the raw declaration fields one-to-one; `eco_side`/`f0_side`/`physics_face`/
/// `control_rt_side` are optional overrides (omitted = derived by [`derive_secondary_sides`]).
#[derive(Debug, Clone, PartialEq)]
pub struct DeclaredCitySpec {
    /// Region `box` identifier the city occupies.
    pub box_id: String,
    /// Host `environment` id that selects the city (must be non-zero and unique).
    pub environment: u64,
    /// City side length in metres.
    pub side_meters: u32,
    /// Optional explicit eco (secondary simulation) side.
    pub eco_side: Option<u32>,
    /// Optional explicit F0 height-field side.
    pub f0_side: Option<u32>,
    /// Optional explicit physics face side.
    pub physics_face: Option<u32>,
    /// Optional explicit control-RT side.
    pub control_rt_side: Option<u32>,
    /// Optional declared `role → side px` data-raster table.
    pub rasters: BTreeMap<String, u32>,
    /// Optional explicit per-city layer-density variant; `None` uses the side-based default
    /// resolver ([`simoder_formats::region_profile::default_layer_variant_for_side`]).
    pub layer_variant: Option<LayerVariant>,
}

/// Largest `physics_face` the derived profile may use (`2 048`).
///
/// This is Simoder policy derived from live evidence, not a retail rule. Scaling the vanilla
/// `256` linearly would reach `4 096` at `32 768 m`, and a city declared with that value crashes
/// deterministically inside retail `cEcoGame::Read`/`InitGame`: access violation at
/// `SimCity.exe+0x6129E3` (`mov ecx,[edx+8]` with `edx = 0xF4F4F4C0`, so the read targets
/// `0xF4F4F4C8`), reproduced twice with identical `EIP`/`ESP`/`EBP` and no loader probe
/// initialisation. The same `32 768 m` city with `physics_face = 2 048` loads, provisions the
/// external zoning grid (`127 × 127`, 16 129 chunks) and restores 248 parcels on save + reload.
///
/// The limit changes nothing at `2 048`/`4 096`/`8 192 m`, whose linear value is already at or
/// below `2 048`; it only caps the `32 768 m` derivation at the largest measured-working value.
pub const MAX_DERIVED_PHYSICS_FACE: u32 = 2048;

/// Derive the four secondary raster sides from `side_meters` by scaling the vanilla profile.
///
/// Each field is multiplied by `side_meters / 2048` and clamped to that field's maximum, so the
/// result always satisfies the field bounds and the divisibility invariants of
/// [`CityDimensionProfile`]. `physics_face` is clamped to [`MAX_DERIVED_PHYSICS_FACE`] rather than
/// the field maximum because the linear `32 768 m` value (`4 096`) is the measured-crashing one;
/// every other field keeps its own maximum. It is Simoder policy, not a retail rule: retail does
/// not scale these sizes by any single formula.
pub fn derive_secondary_sides(side_meters: u32) -> (u32, u32, u32, u32) {
    const VANILLA: CityDimensionProfile = CityDimensionProfile::vanilla();
    let factor = (side_meters / VANILLA_CITY_SIDE_METERS).max(1);
    (
        scale(VANILLA.eco_side(), factor, 2048),
        scale(VANILLA.f0_side(), factor, 4096),
        scale(VANILLA.physics_face(), factor, MAX_DERIVED_PHYSICS_FACE),
        scale(VANILLA.control_rt_side(), factor, 4096),
    )
}

fn scale(base: u32, factor: u32, max: u32) -> u32 {
    base.saturating_mul(factor).min(max)
}

/// Characters accepted in a declared asset path (no separators beyond `/`, no spaces).
fn is_asset_path_character(character: char) -> bool {
    character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_' | '/')
}

/// Reject the retail packages a mod is not allowed to redistribute.
///
/// A declaration may name its own assets; shipping an EA package unchanged or repackaged is not a
/// region mod but a copy, so the check is deliberately by retail package name rather than by content
/// hash: it fails closed at parse time, before anything reaches the loader.
fn is_retail_package(entry: &str) -> bool {
    let file_name = entry.rsplit('/').next().unwrap_or(entry);
    let lowered = file_name.to_ascii_lowercase();
    lowered.ends_with(".package")
        && (lowered.starts_with("simcitydata") || lowered.starts_with("simcity_"))
}

/// Validate one declared `resources` entry and return its normalized text.
fn validate_resource(index: usize, raw: &str) -> Result<String, RegionDeclarationError> {
    let entry = raw.trim();
    if entry.is_empty() {
        return Err(RegionDeclarationError::EmptyResource { index });
    }
    // A leading separator, a Windows separator, or any colon (drive letter, alternate stream) means
    // the entry is not a path inside the region directory.
    let absolute = entry.starts_with('/') || entry.contains('\\') || entry.contains(':');
    if absolute {
        return Err(RegionDeclarationError::NonRelativeResource {
            index,
            entry: entry.to_string(),
        });
    }
    if entry.split('/').any(|segment| segment == "..") {
        return Err(RegionDeclarationError::ParentSegmentResource {
            index,
            entry: entry.to_string(),
        });
    }
    if !entry.chars().all(is_asset_path_character) {
        return Err(RegionDeclarationError::InvalidResourceCharacter {
            index,
            entry: entry.to_string(),
        });
    }
    if is_retail_package(entry) {
        return Err(RegionDeclarationError::VanillaCopyViolation {
            index,
            entry: entry.to_string(),
        });
    }
    Ok(entry.to_string())
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RawRegionDeclaration {
    id: String,
    #[serde(default)]
    resources: Vec<String>,
    #[serde(default)]
    city: Vec<RawCityDeclaration>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RawCityDeclaration {
    #[serde(rename = "box")]
    box_id: String,
    environment: u64,
    side_meters: u32,
    #[serde(default)]
    eco_side: Option<u32>,
    #[serde(default)]
    f0_side: Option<u32>,
    #[serde(default)]
    physics_face: Option<u32>,
    #[serde(default)]
    control_rt_side: Option<u32>,
    #[serde(default)]
    rasters: Option<BTreeMap<String, u32>>,
    /// Optional per-city layer-density variant; omitted means the side-based default resolver.
    #[serde(default)]
    layer_variant: Option<LayerVariant>,
}

impl TryFrom<RawRegionDeclaration> for RegionDeclaration {
    type Error = RegionDeclarationError;

    fn try_from(raw: RawRegionDeclaration) -> Result<Self, Self::Error> {
        let region_id = raw.id.trim().to_string();
        if region_id.is_empty() {
            return Err(RegionDeclarationError::EmptyRegionId);
        }
        let mut cities: Vec<DeclaredCity> = Vec::with_capacity(raw.city.len());
        for (index, entry) in raw.city.into_iter().enumerate() {
            let box_id = entry.box_id.trim();
            if box_id.is_empty() {
                return Err(RegionDeclarationError::EmptyBox { index });
            }
            if entry.environment == 0 {
                return Err(RegionDeclarationError::ReservedEnvironment { index });
            }
            if cities
                .iter()
                .any(|city| city.environment == entry.environment)
            {
                return Err(RegionDeclarationError::DuplicateEnvironment {
                    index,
                    environment: entry.environment,
                });
            }
            let (eco, f0, physics, control) = derive_secondary_sides(entry.side_meters);
            let profile = CityDimensionProfile::new(
                entry.side_meters,
                entry.eco_side.unwrap_or(eco),
                entry.f0_side.unwrap_or(f0),
                entry.physics_face.unwrap_or(physics),
                entry.control_rt_side.unwrap_or(control),
            )
            .map(|profile| match entry.layer_variant {
                Some(variant) => profile.with_layer_variant(variant),
                None => profile,
            })
            .map_err(|source| RegionDeclarationError::Profile { index, source })?;
            let expected = profile.raster_resolutions();
            let declared_rasters = entry.rasters.unwrap_or_default();
            for (role, declared_side) in &declared_rasters {
                expected
                    .validate_role(role, *declared_side)
                    .map_err(|source| RegionDeclarationError::DeclaredRaster { index, source })?;
            }
            cities.push(DeclaredCity {
                box_id: box_id.to_string(),
                environment: entry.environment,
                profile,
                declared_rasters,
            });
        }
        let mut resources = Vec::with_capacity(raw.resources.len());
        for (index, raw_entry) in raw.resources.iter().enumerate() {
            resources.push(validate_resource(index, raw_entry)?);
        }
        Ok(Self {
            region_id,
            resources,
            cities,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use simoder_formats::region_profile::MAX_CUSTOM_CITY_SIDE_METERS;

    const REGION: &str = r#"{
        "id": "superflat",
        "resources": ["assets/terrain.package"],
        "city": [
            {"box": "box-a", "environment": 4096, "sideMeters": 4096},
            {"box": "box-b", "environment": 8192, "sideMeters": 8192,
             "physicsFace": 512, "controlRtSide": 2048}
        ]
    }"#;

    #[test]
    fn a_full_declaration_parses_into_validated_profiles() {
        let region: RegionDeclaration = serde_json::from_str(REGION).unwrap();
        assert_eq!(region.region_id(), "superflat");
        assert_eq!(region.resources(), ["assets/terrain.package".to_string()]);
        assert_eq!(region.cities().len(), 2);
        let first = &region.cities()[0];
        assert_eq!(first.box_id(), "box-a");
        assert_eq!(first.environment(), 4096);
        assert_eq!(first.profile().side_meters(), 4096);
        assert_eq!(first.profile().eco_side(), 256, "derived");
        assert_eq!(first.profile().f0_side(), 512, "derived");
        assert_eq!(first.profile().physics_face(), 512, "derived");
        assert_eq!(first.profile().control_rt_side(), 2048, "derived");
    }

    #[test]
    fn declared_overrides_win_over_the_derived_defaults() {
        let region: RegionDeclaration = serde_json::from_str(REGION).unwrap();
        let second = &region.cities()[1];
        assert_eq!(second.profile().side_meters(), 8192);
        assert_eq!(second.profile().eco_side(), 512, "derived");
        assert_eq!(second.profile().physics_face(), 512, "declared");
        assert_eq!(second.profile().control_rt_side(), 2048, "declared");
    }

    #[test]
    fn resources_and_cities_default_to_empty() {
        let region: RegionDeclaration = serde_json::from_str(r#"{"id":"r"}"#).unwrap();
        assert!(region.resources().is_empty());
        assert!(region.cities().is_empty());
    }

    #[test]
    fn structural_violations_are_refused_with_their_path() {
        let zero = r#"{"id":"r","city":[{"box":"b","environment":0,"sideMeters":4096}]}"#;
        assert!(serde_json::from_str::<RegionDeclaration>(zero).is_err());
        let empty_box = r#"{"id":"r","city":[{"box":" ","environment":7,"sideMeters":4096}]}"#;
        assert!(serde_json::from_str::<RegionDeclaration>(empty_box).is_err());
        let no_id = r#"{"id":"  ","city":[]}"#;
        assert!(serde_json::from_str::<RegionDeclaration>(no_id).is_err());
        let duplicate = r#"{"id":"r","city":[
            {"box":"b","environment":7,"sideMeters":4096},
            {"box":"c","environment":7,"sideMeters":4096}]}"#;
        let error = serde_json::from_str::<RegionDeclaration>(duplicate).unwrap_err();
        assert!(error.to_string().contains("already declared"), "{error}");
    }

    #[test]
    fn unknown_fields_are_rejected() {
        assert!(serde_json::from_str::<RegionDeclaration>(r#"{"id":"r","mystery":1}"#).is_err());
        assert!(
            serde_json::from_str::<RegionDeclaration>(
                r#"{"id":"r","city":[{"box":"b","environment":1,"sideMeters":4096,"extra":2}]}"#
            )
            .is_err()
        );
    }

    /// A city may choose a cheaper layer variant; the declaration is validated by the same typed
    /// enum and reflected in the parsed profile.
    #[test]
    fn a_city_layer_variant_is_declared_validated_and_reflected() {
        let defaulted: RegionDeclaration = serde_json::from_str(REGION).unwrap();
        assert_eq!(
            defaulted.cities()[0].profile().layer_variant(),
            LayerVariant::Quality,
            "an omitted layerVariant keeps the documented quality default"
        );

        for (name, variant) in [
            ("balanced", LayerVariant::Balanced),
            ("minimal", LayerVariant::Minimal),
            ("quality", LayerVariant::Quality),
        ] {
            let text = format!(
                r#"{{"id":"r","city":[{{"box":"b","environment":7,"sideMeters":8192,
                    "layerVariant":"{name}"}}]}}"#
            );
            let region: RegionDeclaration = serde_json::from_str(&text).expect(name);
            let profile = region.cities()[0].profile();
            assert_eq!(profile.layer_variant(), variant, "{name}");
            assert_eq!(profile.layer_resolutions().variant(), variant, "{name}");
        }

        let unknown = r#"{"id":"r","city":[{"box":"b","environment":7,"sideMeters":8192,
            "layerVariant":"ultra"}]}"#;
        let error = serde_json::from_str::<RegionDeclaration>(unknown).unwrap_err();
        let text = error.to_string();
        for needle in ["layerVariant", "ultra", "quality", "balanced", "minimal"] {
            assert!(text.contains(needle), "{needle} missing from {text}");
        }
    }

    #[test]
    fn unbundable_dimensions_fail_at_parse_with_their_path() {
        let bad_side = r#"{"id":"r","city":[{"box":"b","environment":7,"sideMeters":3000}]}"#;
        let error = serde_json::from_str::<RegionDeclaration>(bad_side).unwrap_err();
        assert!(error.to_string().contains("region.city[0]"), "{error}");
        assert!(error.to_string().contains("side_meters"), "{error}");

        let bad_override = r#"{"id":"r","city":[
            {"box":"b","environment":7,"sideMeters":4096,"physicsFace":300}]}"#;
        let error = serde_json::from_str::<RegionDeclaration>(bad_override).unwrap_err();
        assert!(error.to_string().contains("physics_face"), "{error}");
    }

    #[test]
    fn declared_resources_are_validated_as_region_relative_assets() {
        let ok = r#"{"id":"r","resources":["assets/terrain.package","assets/roads.bin"]}"#;
        let region: RegionDeclaration = serde_json::from_str(ok).unwrap();
        assert_eq!(
            region.resources(),
            [
                "assets/terrain.package".to_string(),
                "assets/roads.bin".to_string()
            ]
        );

        for (text, needle) in [
            (r#"{"id":"r","resources":[""]}"#, "must not be empty"),
            (
                r#"{"id":"r","resources":["/etc/passwd"]}"#,
                "must be relative",
            ),
            (
                r#"{"id":"r","resources":["C:/game/x.package"]}"#,
                "must be relative",
            ),
            (
                r#"{"id":"r","resources":["assets\\x.package"]}"#,
                "must be relative",
            ),
            (
                r#"{"id":"r","resources":["../outside/x.bin"]}"#,
                "must not contain",
            ),
            (
                r#"{"id":"r","resources":["assets/x y.bin"]}"#,
                "disallowed character",
            ),
            (
                r#"{"id":"r","resources":["assets/x;rm.bin"]}"#,
                "disallowed character",
            ),
        ] {
            let error = serde_json::from_str::<RegionDeclaration>(text).unwrap_err();
            assert!(error.to_string().contains(needle), "{text}: {error}");
        }
    }

    #[test]
    fn redistributing_a_retail_package_is_refused() {
        for entry in [
            "SimCityDataEP1.package",
            "assets/SimCity_Game.package",
            "copy/simcitydata.package",
        ] {
            let text = format!(r#"{{"id":"r","resources":["{entry}"]}}"#);
            let error = serde_json::from_str::<RegionDeclaration>(&text).unwrap_err();
            assert!(
                error.to_string().contains("cannot be redistributed"),
                "{entry}: {error}"
            );
        }
        // A mod-authored package next to a retail one is fine.
        let ok = r#"{"id":"r","resources":["assets/superflat.package"]}"#;
        assert!(serde_json::from_str::<RegionDeclaration>(ok).is_ok());
    }

    #[test]
    fn more_than_sixty_four_resources_and_cities_are_accepted() {
        // LMT-16: no fixed 64-resource cap; the strict TOON document byte ceiling owns memory.
        let entries: Vec<String> = (0..96).map(|i| format!("\"a/{i}.bin\"")).collect();
        let cities: Vec<String> = (0..80)
            .map(|i| {
                format!(
                    "{{\"box\":\"b{i}\",\"environment\":{},\"sideMeters\":4096}}",
                    4096 + i
                )
            })
            .collect();
        let text = format!(
            r#"{{"id":"r","resources":[{}],"city":[{}]}}"#,
            entries.join(","),
            cities.join(",")
        );
        let region: RegionDeclaration = serde_json::from_str(&text).expect("large lists parse");
        assert_eq!(region.resources().len(), 96);
        assert_eq!(region.cities().len(), 80);
    }

    #[test]
    fn derived_sides_stay_inside_every_field_bound() {
        for side in [2048_u32, 4096, 8192, 16_384, 32_768] {
            let (eco, f0, physics, control) = derive_secondary_sides(side);
            assert!(
                CityDimensionProfile::new(side, eco, f0, physics, control).is_ok(),
                "side {side}"
            );
        }
        assert_eq!(derive_secondary_sides(2048), (128, 256, 256, 1024));
        assert_eq!(derive_secondary_sides(4096), (256, 512, 512, 2048));
    }

    #[test]
    fn the_32_km_derivation_stops_physics_face_at_the_measured_working_limit() {
        let (eco, f0, physics, control) = derive_secondary_sides(MAX_CUSTOM_CITY_SIDE_METERS);
        assert_eq!(
            physics, 2048,
            "measured-working physics_face, not the linear 4096"
        );
        assert_eq!(physics, MAX_DERIVED_PHYSICS_FACE);
        assert_eq!(control, 4096, "control_rt_side keeps its field maximum");
        assert_eq!((eco, f0), (2048, 4096));
        assert!(
            CityDimensionProfile::new(MAX_CUSTOM_CITY_SIDE_METERS, eco, f0, physics, control)
                .is_ok()
        );
    }

    #[test]
    fn a_side_only_32_km_declaration_derives_the_loadable_profile() {
        let text = r#"{"id":"r","city":[{"box":"b","environment":3776914469,"sideMeters":32768}]}"#;
        let region: RegionDeclaration = serde_json::from_str(text).unwrap();
        let profile = region.cities()[0].profile();
        assert_eq!(profile.side_meters(), 32_768);
        assert_eq!(profile.physics_face(), 2048, "no manual override needed");
        assert_eq!(profile.control_rt_side(), 4096);
    }

    /// A data-raster declaration is accepted only at the size the profile policy derives; the
    /// expected value in this test comes from [`DeclaredCity::raster_resolutions`] itself, so no
    /// per-side literal lives here.
    #[test]
    fn declared_data_rasters_are_validated_against_the_policy() {
        let region: RegionDeclaration = serde_json::from_str(
            r#"{"id":"r","city":[{"box":"b","environment":7,"sideMeters":8192}]}"#,
        )
        .unwrap();
        let city = &region.cities()[0];
        let expected = city.raster_resolutions();
        let height = expected.side_px(simoder_formats::region_profile::RasterFamily::TerrainHeight);

        let matching = format!(
            r#"{{"id":"r","city":[{{"box":"b","environment":7,"sideMeters":8192,
                "rasters":{{"terrain.height":{height},"deposits.oil":{oil}}}}}]}}"#,
            oil = expected.side_px(simoder_formats::region_profile::RasterFamily::DepositsOil),
        );
        let parsed: RegionDeclaration = serde_json::from_str(&matching).expect("matching sizes");
        assert_eq!(parsed.cities()[0].declared_rasters().len(), 2);

        let mismatched = format!(
            r#"{{"id":"r","city":[{{"box":"b","environment":7,"sideMeters":8192,
                "rasters":{{"terrain.height":{wrong}}}}}]}}"#,
            wrong = height + 1,
        );
        let error = serde_json::from_str::<RegionDeclaration>(&mismatched).unwrap_err();
        let text = error.to_string();
        for needle in [
            "terrain.height",
            "policy v1",
            "side_meters=8192",
            "requires",
        ] {
            assert!(text.contains(needle), "{needle} missing from {text}");
        }

        let unknown = r#"{"id":"r","city":[{"box":"b","environment":7,"sideMeters":8192,
            "rasters":{"terrain.fog":1024}}]}"#;
        let error = serde_json::from_str::<RegionDeclaration>(unknown).unwrap_err();
        assert!(error.to_string().contains("terrain.fog"), "{error}");

        // A side-only declaration still parses: `rasters` is optional and `deny_unknown_fields`
        // stayed strict for everything else.
        let side_only = r#"{"id":"r","city":[{"box":"b","environment":7,"sideMeters":8192}]}"#;
        let parsed: RegionDeclaration = serde_json::from_str(side_only).unwrap();
        assert!(parsed.cities()[0].declared_rasters().is_empty());
    }
}
