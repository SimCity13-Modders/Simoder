#![forbid(unsafe_code)]

//! `RegionDeclaration` adapter for mounted Schema 4 regions.
//!
//! The d3d9 loader registers regions through
//! [`simoder_mods::region_manifest::RegionDeclaration`]. This adapter maps one validated
//! [`RegionSource`] plus its allocated/synthesized [`MountedRegion`] onto that declaration so the
//! later loader wiring can reuse the existing region/environment registration path.
//!
//! # Mapping
//!
//! | declaration field | Schema 4 source |
//! | --- | --- |
//! | `region.id` | region name (`region.name` == `mounted.region_id`) |
//! | `resources[]` | one derived cache label: `cache/regions/<mod-id>/<cache-key-digest>/manifest.json` (relative to the mods directory) |
//! | `city[].box` | city name |
//! | `city[].environment` | allocated environment id (`MountedCity.environment`) |
//! | `city[].sideMeters` | city extent (`widthMeters`; must equal `heightMeters`, v1 square rule) |
//! | `city[].eco/f0/physics/control` | the city's validated [`CityDimensionProfile`](simoder_formats::region_profile::CityDimensionProfile) values |
//! | `city[].rasters` | the authored `[rasters]` class table translated to the policy-derived sides (`side_meters / 8`); the authored class stays the file contract |
//! | `city[].layerVariant` | absent in Schema 4 v1; the profile's side-based default resolver applies |
//!
//! The adapter fails closed instead of guessing: a mismatched region id, city set, non-square
//! extent, profile disagreement, or non-identifier mod id is a typed
//! [`DeclarationAdapterError`]. [`RegionDeclaration::new`] then re-runs the loader's own validation
//! (reserved/duplicate environments, raster policy, resource path rules).
//!
//! # Mapping gaps (documented)
//!
//! - **`resources` are not mod-dir assets.** Legacy declarations resolve `resources[]` inside the
//!   mod directory; Schema 4 derived artifacts live under `<mods>/cache/regions/...`, outside the
//!   mod directory. The emitted label is therefore relative to the **mods directory** and is a
//!   stable identifier only; the loader mounts the package from the in-memory
//!   [`MountedRegion::package`], never through the legacy resource resolver, and the derived cache
//!   holds only `manifest.json` (no `.package` file).
//! - **Numeric box slots are not representable.** `DeclaredCity.box_id` is a string; Schema 4 has
//!   both the city name and the allocated numeric `box_slot` (1042+). `box_id = city name` is
//!   stable and human-readable; the loader reads `MountedCity.box_slot` for the box/uid step.
//! - **Region-list slot** is allocated in `MountedRegion.slot` and is not part of
//!   `RegionDeclaration` (the loader's `RegionSlotMap` sidecar owns it).
//! - **`preferredSlot` / `declared_templates`** have no Schema 4 equivalent; the loader's
//!   fresh-city fallback consumes the in-memory synthesized package directly.

use simoder_formats::region_profile::RasterFamily;
use thiserror::Error;

use crate::config;
use crate::region_manifest::{DeclaredCitySpec, RegionDeclaration, RegionDeclarationError};

use super::cache_writer::DERIVED_MANIFEST_FILE_NAME;
use super::{MountedRegion, RegionSource};

/// Leaf of the derived-cache label: the cache receipt inside the derived-cache directory (shared
/// with the cache writer). The derived cache holds no DBPF `.package`/`.scmod` file.
pub const DERIVED_CACHE_LABEL_FILE_NAME: &str = DERIVED_MANIFEST_FILE_NAME;

/// Why a mounted region could not be adapted into a loader [`RegionDeclaration`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DeclarationAdapterError {
    /// The mounted region id differs from the validated region name.
    #[error("mounted region '{mounted}' does not match region source '{region}'")]
    RegionMismatch {
        /// Validated region name.
        region: String,
        /// Mounted region id.
        mounted: String,
    },
    /// The mounted cities do not match the validated city set.
    #[error("mounted cities for region '{region}' do not match the validated city set: {detail}")]
    CitySetMismatch {
        /// Region name.
        region: String,
        /// What disagreed.
        detail: String,
    },
    /// The city shape is not representable in a [`RegionDeclaration`].
    #[error("city '{city}' has an unsupported shape for RegionDeclaration: {detail}")]
    UnsupportedShape {
        /// City name.
        city: String,
        /// Why it cannot be mapped.
        detail: String,
    },
    /// The derived cache label cannot be formed from the mounted region identity.
    #[error("cannot form the derived cache label: {detail}")]
    InvalidLabel {
        /// Why the label is invalid.
        detail: String,
    },
    /// The loader's declaration validation rejected the mapped declaration.
    #[error("region declaration rejected: {0}")]
    Declaration(#[from] RegionDeclarationError),
}

/// The stable derived cache label for a mounted region, relative to the mods directory:
/// `cache/regions/<mod-id>/<cache-key-digest>/manifest.json`.
///
/// The leaf is [`super::CacheKey::digest_hex`] (the same value as
/// [`derived_cache_directory`](super::derived_cache_directory)'s leaf), so the label always names
/// the receipt the cache writer publishes; it never names a `.package` file.
///
/// # Errors
///
/// Returns [`DeclarationAdapterError::InvalidLabel`] when the mod id is not a safe identifier or
/// the cache key digest is not 64 lowercase hex characters.
pub fn derived_cache_label(mounted: &MountedRegion) -> Result<String, DeclarationAdapterError> {
    let mod_id = &mounted.mod_id;
    if mod_id.is_empty()
        || !mod_id.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_')
        })
    {
        return Err(DeclarationAdapterError::InvalidLabel {
            detail: format!("mod id '{mod_id}' is not a safe identifier"),
        });
    }
    let digest = mounted.cache_key.digest_hex();
    if digest.len() != 64
        || !digest
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(DeclarationAdapterError::InvalidLabel {
            detail: format!("cache key digest '{digest}' is not 64 lowercase hex characters"),
        });
    }
    Ok(format!(
        "{}/regions/{mod_id}/{digest}/{DERIVED_CACHE_LABEL_FILE_NAME}",
        config::SHARED_CACHE_DIR_NAME
    ))
}

/// Adapt one mounted region into the loader's [`RegionDeclaration`].
///
/// The validated [`RegionSource`] supplies the authored city extents/rasters/profiles and the
/// allocated [`MountedRegion`] supplies identity (region id, environment ids, cities). The result
/// is validated by [`RegionDeclaration::new`] (the loader's own parser semantics).
///
/// # Errors
///
/// Returns [`DeclarationAdapterError`] for a region/city mismatch, a non-square or otherwise
/// unsupported city shape, a non-safe mod id/source digest, or a declaration rejected by the
/// loader validation.
pub fn region_declaration(
    region: &RegionSource,
    mounted: &MountedRegion,
) -> Result<RegionDeclaration, DeclarationAdapterError> {
    if region.name != mounted.region_id {
        return Err(DeclarationAdapterError::RegionMismatch {
            region: region.name.clone(),
            mounted: mounted.region_id.clone(),
        });
    }
    if region.cities.len() != mounted.cities.len() {
        return Err(DeclarationAdapterError::CitySetMismatch {
            region: region.name.clone(),
            detail: format!(
                "region has {} cities, mounted region has {}",
                region.cities.len(),
                mounted.cities.len()
            ),
        });
    }
    let mut specs = Vec::with_capacity(region.cities.len());
    for city in &region.cities {
        let Some(allocated) = mounted
            .cities
            .iter()
            .find(|mounted_city| mounted_city.city == city.name)
        else {
            return Err(DeclarationAdapterError::CitySetMismatch {
                region: region.name.clone(),
                detail: format!("mounted region has no city '{}'", city.name),
            });
        };
        if city.width_meters != city.height_meters {
            return Err(DeclarationAdapterError::UnsupportedShape {
                city: city.name.clone(),
                detail: format!(
                    "extent {}×{} m is not square; RegionDeclaration accepts a single side",
                    city.width_meters, city.height_meters
                ),
            });
        }
        let profile = city.profile();
        if profile.side_meters() != city.width_meters {
            return Err(DeclarationAdapterError::UnsupportedShape {
                city: city.name.clone(),
                detail: format!(
                    "profile side {} m does not match the city extent {} m",
                    profile.side_meters(),
                    city.width_meters
                ),
            });
        }
        // Schema 4 authors the data-raster **class** (`[rasters]` role -> authored class, e.g.
        // `1024` for 2/4/8 km cities); the declaration carries the **policy-derived** sides
        // (`side_meters / 8`), which is what `RegionDeclaration::new` validates through
        // `RasterResolutions::validate_role`. The authored class stays the on-disk file contract.
        let raster_sides = profile.raster_resolutions();
        let mut rasters = std::collections::BTreeMap::new();
        for role in city.rasters.keys() {
            let family = RasterFamily::from_role(role).ok_or_else(|| {
                DeclarationAdapterError::UnsupportedShape {
                    city: city.name.clone(),
                    detail: format!("raster role '{role}' is not a data-raster family"),
                }
            })?;
            rasters.insert(role.clone(), raster_sides.side_px(family));
        }
        specs.push(DeclaredCitySpec {
            box_id: city.name.clone(),
            environment: u64::from(allocated.environment),
            side_meters: city.width_meters,
            eco_side: Some(profile.eco_side()),
            f0_side: Some(profile.f0_side()),
            physics_face: Some(profile.physics_face()),
            control_rt_side: Some(profile.control_rt_side()),
            rasters,
            // Schema 4 v1 declares no explicit `layerVariant`: leave the resolver (`source=default`)
            // in effect so the approved default by city side applies at activation.
            layer_variant: None,
        });
    }
    let resources = vec![derived_cache_label(mounted)?];
    Ok(RegionDeclaration::new(
        region.name.clone(),
        resources,
        specs,
    )?)
}
