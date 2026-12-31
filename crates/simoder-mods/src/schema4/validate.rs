#![forbid(unsafe_code)]

//! Stateless Schema 4 validation rules: strict DTOs, manifest/region/city validators, resource-role
//! and raster-policy checks, legacy-layout detection, and the no-container scan.
//!
//! Kept separate from [`super`] so the public API and types stay readable beside the rules.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use serde::Deserialize;
use simoder_formats::region_profile::{
    AUTHORED_RASTER_METERS_PER_PIXEL, CityDimensionProfile, RASTER_POLICY_VERSION, RasterFamily,
};

use crate::{assets, config, region_manifest::derive_secondary_sides};

use super::allocation::name_numbers::GREAT_WORK_PIN_PREFIX;
use super::great_works::{CityFootprint, RawGreatWork, validate_great_works};
use super::network::{
    RawEdgeMarker, RawPortal, RegionRoads, RoadNetworkFrame, validate_road_network,
};
use super::raster::{
    authored_raster_class_for_profile, validate_supplied_city_rasters,
    validate_supplied_region_rasters,
};
use super::support::*;
use super::trade_routes::{RawTrade, RegionTradeRoutes, validate_trade_spec};
use super::transport::RawTransportPath;
use super::*;
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RawRegionModManifest {
    schema_version: i64,
    contract: String,
    regions: Vec<RawDeclaredRegion>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDeclaredRegion {
    name: String,
}

/// Projection used only to recognise retired schema-2/3 manifests before strict parsing.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManifestProbe {
    #[serde(default)]
    schema_version: Option<i64>,
    #[serde(default)]
    contract: Option<String>,
    #[serde(default)]
    format: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RawRegion {
    name: String,
    level_name_key: String,
    level_description_key: String,
    #[serde(default)]
    icon: Option<String>,
    #[serde(default)]
    image_slots: BTreeMap<String, String>,
    width_meters: u32,
    height_meters: u32,
    /// Optional authored region-map geometry.
    #[serde(default)]
    map: Option<RawMap>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RawMap {
    cities: Vec<RawMapCity>,
    /// Optional authored Great Works slots (`[[map.greatWorks]]`).
    #[serde(default)]
    great_works: Vec<RawGreatWork>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RawMapCity {
    city: String,
    x_meters: f64,
    y_meters: f64,
    #[serde(default)]
    width_meters: Option<f64>,
    #[serde(default)]
    height_meters: Option<f64>,
    /// Optional authoring anchor point for `(xMeters, yMeters)`; default is Vanilla plot centre.
    #[serde(default)]
    anchor: MapAnchor,
}

/// Strict `routes.toml` document (`regions/<name>/routes.toml`): regional road network,
/// rail/waterway paths, portals, edge markers and the `[trade]` routing table.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RawRoutes {
    #[serde(default)]
    roads: Vec<RawTransportPath>,
    #[serde(default)]
    rail: Vec<RawTransportPath>,
    #[serde(default)]
    waterways: Vec<RawTransportPath>,
    #[serde(default)]
    portals: Vec<RawPortal>,
    #[serde(default)]
    edge_markers: Vec<RawEdgeMarker>,
    #[serde(default)]
    trade: Option<RawTrade>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RawCity {
    name: String,
    name_key: String,
    description_key: String,
    #[serde(default)]
    icon: Option<String>,
    width_meters: u32,
    height_meters: u32,
    raster_width: u32,
    raster_height: u32,
    #[serde(default)]
    deposits: Vec<String>,
    #[serde(default)]
    rasters: BTreeMap<String, u32>,
}

/// Reject the retired schema-2/3 layouts before any schema-4 parse.
///
/// The installed SuperFlat mod ships `region.toon` (`region: { id, resources, city, preferredSlot }`)
/// plus a schema-2 `mod.toml`; schema-3 `simoder.raw-resources` manifests are also retired here.
/// Both are refused with a migration message and no fallback: the compatibility path is the
/// authoring migration, not a runtime accept path.
pub(super) fn reject_legacy_layout(mod_directory: &Path) -> Result<(), Schema4Error> {
    let legacy_document = mod_directory.join(config::REGION_DECLARATION_FILE_NAME);
    if legacy_document.try_exists().map_err(|error| {
        Schema4Error::new(
            RuleId::Io,
            config::REGION_DECLARATION_FILE_NAME,
            error.to_string(),
        )
    })? {
        return Err(legacy_error(
            config::REGION_DECLARATION_FILE_NAME,
            "found the schema-2 `region.toon` document (`region: { id, resources, city, \
             preferredSlot }`)",
        ));
    }
    let manifest_path = mod_directory.join(config::MOD_MANIFEST_FILE_NAME);
    let Ok(text) = fs::read_to_string(&manifest_path) else {
        return Ok(());
    };
    let Ok(probe) = toml::from_str::<ManifestProbe>(&text) else {
        return Ok(());
    };
    let retired_schema = matches!(probe.schema_version, Some(2 | 3));
    let retired_contract = probe.contract.as_deref() == Some(config::RAW_RESOURCES_CONTRACT);
    let retired_format = matches!(
        probe.format.as_deref(),
        Some(config::AUTHORING_FORMAT | config::RAW_RESOURCES_CONTRACT)
    );
    if retired_schema || retired_contract || retired_format {
        return Err(legacy_error(
            config::MOD_MANIFEST_FILE_NAME,
            "found a schema-2/3 manifest (`format = \"simoder.authoring\"` or \
             `contract = \"simoder.raw-resources\"`)",
        ));
    }
    Ok(())
}

fn legacy_error(location: &str, detail: &str) -> Schema4Error {
    Schema4Error::new(
        RuleId::LegacySchema,
        location,
        format!(
            "legacy schema-2/3 region mod: {detail}; schema 4 uses `mod.toml` schemaVersion = 4 \
             with `contract = \"simoder.region\"`, `regions/<name>/region.toml` and \
             `cities/<name>/city.toml`; migration is required and the \
             schema-4 loader performs no schema-2/3 fallback"
        ),
    )
}

/// Parse and strictly validate the Schema 4 `mod.toml` text.
pub(super) fn parse_and_validate_manifest(
    text: &str,
    location: &str,
) -> Result<RegionModManifest, Schema4Error> {
    let raw: RawRegionModManifest = parse_toml(text, location)?;
    validate_manifest(raw)
}

fn validate_manifest(raw: RawRegionModManifest) -> Result<RegionModManifest, Schema4Error> {
    if raw.schema_version != config::REGION_FORMAT_SCHEMA_VERSION {
        return Err(Schema4Error::new(
            RuleId::InvalidManifest,
            "mod.toml:schemaVersion",
            format!(
                "unsupported schemaVersion {}; Schema 4 requires {}",
                raw.schema_version,
                config::REGION_FORMAT_SCHEMA_VERSION
            ),
        ));
    }
    if raw.contract != config::REGION_FORMAT_CONTRACT {
        return Err(Schema4Error::new(
            RuleId::InvalidManifest,
            "mod.toml:contract",
            format!(
                "unsupported contract '{}'; Schema 4 requires '{}'",
                raw.contract,
                config::REGION_FORMAT_CONTRACT
            ),
        ));
    }
    if raw.regions.is_empty() {
        return Err(Schema4Error::new(
            RuleId::InvalidManifest,
            "mod.toml:regions",
            "`[[regions]]` must declare at least one region",
        ));
    }
    let mut seen = BTreeSet::new();
    let mut regions = Vec::with_capacity(raw.regions.len());
    for (index, entry) in raw.regions.iter().enumerate() {
        let name = entry.name.trim();
        let location = format!("mod.toml:regions[{index}].name");
        if !is_safe_identifier(name) {
            return Err(Schema4Error::new(
                RuleId::InvalidManifest,
                location,
                format!("region name '{name}' must be a non-empty identifier of [A-Za-z0-9._-]"),
            ));
        }
        if !seen.insert(name.to_string()) {
            return Err(Schema4Error::new(
                RuleId::DuplicateName,
                location,
                format!("region name '{name}' is declared more than once"),
            ));
        }
        regions.push(name.to_string());
    }
    Ok(RegionModManifest {
        schema_version: raw.schema_version,
        contract: raw.contract,
        regions,
    })
}

pub(super) fn validate_region(
    mod_directory: &Path,
    folder: &str,
) -> Result<RegionSource, Schema4Error> {
    let region_dir = mod_directory
        .join(config::REGION_FORMAT_REGIONS_DIR_NAME)
        .join(folder);
    let location = region_file_label(folder);
    let text = read_strict_text(&region_dir, config::REGION_FORMAT_REGION_FILE_NAME)
        .map_err(|error| relocate(error, &location))?;
    let raw: RawRegion = parse_toml(&text, &location)?;

    let name = raw.name.trim().to_string();
    if name != folder {
        return Err(Schema4Error::new(
            RuleId::RegionLayout,
            format!("{location}:name"),
            format!("region name '{name}' must equal its folder name '{folder}'"),
        ));
    }
    validate_name(&location, "name", &name)?;
    validate_locale_key(&location, "levelNameKey", &raw.level_name_key)?;
    validate_locale_key(&location, "levelDescriptionKey", &raw.level_description_key)?;
    validate_extent(&location, raw.width_meters, raw.height_meters)?;
    validate_supplied_region_rasters(&region_dir, &region_folder_label(folder))?;
    let icon = raw
        .icon
        .as_deref()
        .map(|path| validate_asset_path(&location, "icon", path))
        .transpose()?;
    let mut image_slots = BTreeMap::new();
    for (role, path) in &raw.image_slots {
        let slot_location = format!("{location}:imageSlots.{role}");
        resolve_role_kind(role, RoleKind::UiImage)
            .map_err(|error| role_error(&slot_location, error))?;
        image_slots.insert(
            role.clone(),
            validate_asset_path(&slot_location, "path", path)?,
        );
    }

    let cities = discover_cities(mod_directory, folder)?;
    let mut map = validate_region_map(
        &location,
        raw.map.as_ref(),
        raw.width_meters,
        raw.height_meters,
        &cities,
    )?;
    let (roads, trade_routes) = validate_region_routes(
        mod_directory,
        folder,
        raw.width_meters,
        raw.height_meters,
        &cities,
        map.as_ref(),
    )?;
    let shared_plot = super::shared_plot::load_shared_plot(
        mod_directory,
        folder,
        &cities,
        map.as_ref(),
        roads.is_some(),
    )?;
    // A shared-plot table hard-wires its Great Work at retail region-unit slot uid `1024 + N + 3`;
    // store that as the validated placeholder so it matches `SynthesisBinding::defaults_for` and
    // the low-uid allocation path instead of the generic contiguous formula (`1024` for N=5).
    if shared_plot.is_some()
        && let Some(map) = map.as_mut()
        && let Some(work) = map.great_works.first_mut()
    {
        work.site_uid =
            super::shared_plot_great_work_slot_uid(cities.len(), 0).unwrap_or(work.site_uid);
    }
    Ok(RegionSource {
        name,
        width_meters: raw.width_meters,
        height_meters: raw.height_meters,
        level_name_key: raw.level_name_key,
        level_description_key: raw.level_description_key,
        icon,
        image_slots,
        map,
        roads,
        trade_routes,
        shared_plot,
        cities,
    })
}

/// Validate the optional authored `[map]` geometry against the region and its cities.
///
/// Units are meters in region space with the origin at the region center; `(xMeters, yMeters)` is
/// the authored anchor point of the box — the box **center** by default (`anchor = "mid-mid"`,
/// Vanilla) or the selected corner/edge point when `anchor` is set — and `widthMeters`/
/// `heightMeters` default to the city extents. The anchor is converted to the box center before
/// any validation or synthesis, so `anchor` only changes how coordinates are authored. A city's box
/// footprint is its real terrain extent: an authored `widthMeters`/`heightMeters` smaller than
/// `city.widthMeters`/`city.heightMeters` is rejected (a fake small footprint must never hide an
/// overlap or an out-of-bounds placement), and the effective footprint used by the bounds and
/// pairwise overlap checks is the authored box or the city extents, whichever is larger. Fail-
/// closed: unknown/missing/duplicate city names and non-finite coordinates are
/// [`RuleId::InvalidMapPosition`]; non-positive/non-finite/undersized/oversized boxes are
/// [`RuleId::InvalidMapBox`]; footprints extending outside the region are
/// [`RuleId::MapPositionOutOfBounds`]; overlapping footprints are [`RuleId::OverlappingMapBoxes`]
/// (touching edges are allowed). `None` (no `[map]`) keeps the legacy behaviour.
fn validate_region_map(
    location: &str,
    raw: Option<&RawMap>,
    region_width: u32,
    region_height: u32,
    cities: &[CitySource],
) -> Result<Option<RegionMap>, Schema4Error> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let map_location = format!("{location}:map");
    let region_w = f64::from(region_width);
    let region_h = f64::from(region_height);
    const EPSILON: f64 = 1e-6;

    let mut by_city: BTreeMap<&str, &CitySource> = BTreeMap::new();
    for city in cities {
        by_city.insert(city.name.as_str(), city);
    }
    let mut entries: BTreeMap<&str, (f64, f64, f64, f64)> = BTreeMap::new();
    let mut boxes: Vec<(&str, f64, f64, f64, f64)> = Vec::new();
    for (index, entry) in raw.cities.iter().enumerate() {
        let entry_location = format!("{map_location}.cities[{index}]");
        let city_name = entry.city.trim();
        if city_name.is_empty() || !by_city.contains_key(city_name) {
            return Err(Schema4Error::new(
                RuleId::InvalidMapPosition,
                format!("{entry_location}.city"),
                format!(
                    "map entry names '{}' which is not a city of this region (cities: {})",
                    entry.city,
                    cities
                        .iter()
                        .map(|c| c.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            ));
        }
        if entries.contains_key(city_name) {
            return Err(Schema4Error::new(
                RuleId::InvalidMapPosition,
                format!("{entry_location}.city"),
                format!("city '{city_name}' has more than one map entry"),
            ));
        }
        if !entry.x_meters.is_finite() || !entry.y_meters.is_finite() {
            return Err(Schema4Error::new(
                RuleId::InvalidMapPosition,
                format!("{entry_location}.xMeters"),
                format!(
                    "map position for city '{city_name}' must be finite meters (got xMeters={}, yMeters={})",
                    entry.x_meters, entry.y_meters
                ),
            ));
        }
        let city = by_city[city_name];
        let real_width = f64::from(city.width_meters);
        let real_height = f64::from(city.height_meters);
        let width = entry.width_meters.unwrap_or(real_width);
        let height = entry.height_meters.unwrap_or(real_height);
        if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
            return Err(Schema4Error::new(
                RuleId::InvalidMapBox,
                format!("{entry_location}.widthMeters"),
                format!(
                    "map box for city '{city_name}' must have positive finite width/height (got {width} x {height})"
                ),
            ));
        }
        // Authored anchor point -> box center; all downstream checks and synthesis use the center.
        let (offset_x, offset_y) = entry.anchor.center_offset(width, height);
        let x = entry.x_meters + offset_x;
        let y = entry.y_meters + offset_y;
        if !x.is_finite() || !y.is_finite() {
            return Err(Schema4Error::new(
                RuleId::InvalidMapPosition,
                format!("{entry_location}.anchor"),
                format!(
                    "map position for city '{city_name}' with anchor {:?} must be finite meters (got xMeters={}, yMeters={}, center=({x}, {y}))",
                    entry.anchor, entry.x_meters, entry.y_meters
                ),
            ));
        }
        // The region-map box is the city's terrain footprint on the map: it can be enlarged
        // (reserved space) but never shrunk below the city's real extent, otherwise a fake small
        // box would hide an overlap or an out-of-bounds placement.
        if width < real_width - EPSILON || height < real_height - EPSILON {
            let field = if width < real_width - EPSILON {
                "widthMeters"
            } else {
                "heightMeters"
            };
            return Err(Schema4Error::new(
                RuleId::InvalidMapBox,
                format!("{entry_location}.{field}"),
                format!(
                    "map box for city '{city_name}' ({width} x {height} m) is smaller than the city's extent ({real_width} x {real_height} m); a city's box footprint is its real terrain extent and cannot be shrunk (omit widthMeters/heightMeters to use the city extent)"
                ),
            ));
        }
        if width > region_w + EPSILON || height > region_h + EPSILON {
            return Err(Schema4Error::new(
                RuleId::InvalidMapBox,
                format!("{entry_location}.widthMeters"),
                format!(
                    "map box for city '{city_name}' ({width} x {height} m) is larger than the region ({region_w} x {region_h} m)"
                ),
            ));
        }
        // Effective footprint: the authored box may only enlarge the city extent, so this is
        // always at least the real terrain footprint. Bounds and overlap checks both use it.
        let footprint_w = width.max(real_width);
        let footprint_h = height.max(real_height);
        let half_w = footprint_w / 2.0;
        let half_h = footprint_h / 2.0;
        if x.abs() + half_w > region_w / 2.0 + EPSILON
            || y.abs() + half_h > region_h / 2.0 + EPSILON
        {
            return Err(Schema4Error::new(
                RuleId::MapPositionOutOfBounds,
                format!("{entry_location}.xMeters"),
                format!(
                    "map box for city '{city_name}' at ({}, {}) is {footprint_w} x {footprint_h} m and extends outside the region ({} x {} m, origin at region center)",
                    x, y, region_w, region_h
                ),
            ));
        }
        for (other_name, ox, oy, ow, oh) in &boxes {
            let overlaps_x = (x - ox).abs() < half_w + ow / 2.0 - EPSILON;
            let overlaps_y = (y - oy).abs() < half_h + oh / 2.0 - EPSILON;
            if overlaps_x && overlaps_y {
                return Err(Schema4Error::new(
                    RuleId::OverlappingMapBoxes,
                    format!("{entry_location}.xMeters"),
                    format!(
                        "map box for city '{city_name}' overlaps the map box of city '{other_name}' (boxes must be non-overlapping; touching edges are allowed)"
                    ),
                ));
            }
        }
        boxes.push((city_name, x, y, footprint_w, footprint_h));
        entries.insert(city_name, (x, y, footprint_w, footprint_h));
    }
    let mut mapped = Vec::with_capacity(cities.len());
    for city in cities {
        let Some((x, y, width, height)) = entries.get(city.name.as_str()) else {
            return Err(Schema4Error::new(
                RuleId::InvalidMapPosition,
                format!("{map_location}.cities"),
                format!(
                    "city '{}' has no map entry; when `[map]` is present every city needs one `[[map.cities]]` entry",
                    city.name
                ),
            ));
        };
        mapped.push(RegionMapCity {
            city: city.name.clone(),
            x_meters: *x,
            y_meters: *y,
            width_meters: *width,
            height_meters: *height,
            icon_width_fraction: f64::from(city.width_meters) / region_w,
            icon_height_fraction: f64::from(city.height_meters) / region_h,
        });
    }
    let footprints: Vec<CityFootprint> = boxes
        .iter()
        .map(|(city, x, y, width, height)| ((*city).to_string(), *x, *y, *width, *height))
        .collect();
    let great_works = validate_great_works(
        location,
        &raw.great_works,
        cities.len(),
        region_width,
        region_height,
        &footprints,
    )?;
    Ok(Some(RegionMap {
        cities: mapped,
        great_works,
    }))
}

/// Load and validate the optional `regions/<name>/routes.toml`: road network, portals,
/// rail/waterway paths, portals, edge markers, derived connectivity and the trade routing spec.
///
/// A mod without `routes.toml` keeps `None` for both (empty 12-byte route table, no portals/edges).
/// Every failure carries a field-specific location in `regions/<name>/routes.toml`.
fn validate_region_routes(
    mod_directory: &Path,
    folder: &str,
    region_width: u32,
    region_height: u32,
    cities: &[CitySource],
    map: Option<&RegionMap>,
) -> Result<(Option<RegionRoads>, Option<RegionTradeRoutes>), Schema4Error> {
    let region_dir = mod_directory
        .join(config::REGION_FORMAT_REGIONS_DIR_NAME)
        .join(folder);
    let routes_path = region_dir.join(config::REGION_FORMAT_ROUTES_FILE_NAME);
    // Presence is decided by `symlink_metadata` (never following links): a dangling symlink is
    // present and then rejected by `read_strict_text` as a non-regular file, matching every other
    // strict manifest read. `try_exists` would follow the link and silently treat it as absent.
    match fs::symlink_metadata(&routes_path) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok((None, None)),
        Err(error) => {
            return Err(Schema4Error::new(
                RuleId::Io,
                config::REGION_FORMAT_ROUTES_FILE_NAME,
                error.to_string(),
            ));
        }
    }
    let location = format!(
        "{}/{}",
        region_folder_label(folder),
        config::REGION_FORMAT_ROUTES_FILE_NAME
    );
    let text = read_strict_text(&region_dir, config::REGION_FORMAT_ROUTES_FILE_NAME)
        .map_err(|error| relocate(error, &location))?;
    let raw: RawRoutes = parse_toml(&text, &location)?;
    let city_names: Vec<String> = cities.iter().map(|city| city.name.clone()).collect();
    let (city_centres, great_works): (Vec<(String, f64, f64)>, &[RegionMapGreatWork]) = match map {
        Some(map) => (
            map.cities
                .iter()
                .map(|city| (city.city.clone(), city.x_meters, city.y_meters))
                .collect(),
            map.great_works.as_slice(),
        ),
        None => (Vec::new(), &[]),
    };
    let transport_section = if !raw.roads.is_empty() {
        Some("roads")
    } else if !raw.rail.is_empty() {
        Some("rail")
    } else if !raw.waterways.is_empty() {
        Some("waterways")
    } else {
        None
    };
    if map.is_none()
        && let Some(section) = transport_section
    {
        return Err(Schema4Error::new(
            RuleId::InvalidRoadNetwork,
            format!("{location}:{section}"),
            "routes.toml transport paths (roads, rail, waterways) use region-page metres (origin at the region centre) and require [map] with city positions in region.toml; add [map]/[[map.cities]] first",
        ));
    }
    let roads = validate_road_network(
        &location,
        &raw.roads,
        &raw.rail,
        &raw.waterways,
        &raw.portals,
        &raw.edge_markers,
        RoadNetworkFrame {
            region_width,
            region_height,
            city_centres: &city_centres,
            great_works,
        },
    )?;
    let trade_routes = validate_trade_spec(
        &location,
        raw.trade.as_ref(),
        roads.as_ref(),
        &city_names,
        great_works,
    )?;
    Ok((roads, trade_routes))
}

fn discover_cities(mod_directory: &Path, region: &str) -> Result<Vec<CitySource>, Schema4Error> {
    let cities_dir = mod_directory
        .join(config::REGION_FORMAT_REGIONS_DIR_NAME)
        .join(region)
        .join(config::REGION_FORMAT_CITIES_DIR_NAME);
    let region_label = region_folder_label(region);
    if !cities_dir.is_dir() {
        return Err(Schema4Error::new(
            RuleId::RegionLayout,
            region_label,
            "region has no `cities/` directory or declares no city",
        ));
    }
    let entries = fs::read_dir(&cities_dir).map_err(|error| {
        Schema4Error::new(
            RuleId::Io,
            format!("{region_label}/cities"),
            error.to_string(),
        )
    })?;
    let mut folders: Vec<String> = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| {
            Schema4Error::new(
                RuleId::Io,
                format!("{region_label}/cities"),
                error.to_string(),
            )
        })?;
        let metadata = assets::reject_reparse_or_symlink(&entry.path()).map_err(|error| {
            Schema4Error::new(
                RuleId::UnsafePath,
                format!(
                    "{region_label}/cities/{}",
                    entry.file_name().to_string_lossy()
                ),
                error.to_string(),
            )
        })?;
        if metadata.is_dir() {
            folders.push(entry.file_name().to_string_lossy().into_owned());
        }
    }
    folders.sort();
    if folders.is_empty() {
        return Err(Schema4Error::new(
            RuleId::RegionLayout,
            region_label,
            "region declares no city under `cities/<city>/city.toml`",
        ));
    }
    let mut cities = Vec::with_capacity(folders.len());
    for folder in folders {
        cities.push(validate_city(mod_directory, region, &folder)?);
    }
    Ok(cities)
}

fn validate_city(
    mod_directory: &Path,
    region: &str,
    folder: &str,
) -> Result<CitySource, Schema4Error> {
    let city_dir = mod_directory
        .join(config::REGION_FORMAT_REGIONS_DIR_NAME)
        .join(region)
        .join(config::REGION_FORMAT_CITIES_DIR_NAME)
        .join(folder);
    let city_label = format!(
        "{}/{}/{folder}",
        region_folder_label(region),
        config::REGION_FORMAT_CITIES_DIR_NAME
    );
    let location = format!("{city_label}/{}", config::REGION_FORMAT_CITY_FILE_NAME);
    let text = read_strict_text(&city_dir, config::REGION_FORMAT_CITY_FILE_NAME)
        .map_err(|error| relocate(error, &location))?;
    let raw: RawCity = parse_toml(&text, &location)?;

    let name = raw.name.trim().to_string();
    if name != folder {
        return Err(Schema4Error::new(
            RuleId::RegionLayout,
            format!("{location}:name"),
            format!("city name '{name}' must equal its folder name '{folder}'"),
        ));
    }
    validate_name(&location, "name", &name)?;
    if name.starts_with(GREAT_WORK_PIN_PREFIX) {
        return Err(Schema4Error::new(
            RuleId::InvalidManifest,
            format!("{location}:name"),
            format!("city name '{name}' can't start with '{GREAT_WORK_PIN_PREFIX}'"),
        ));
    }
    validate_locale_key(&location, "nameKey", &raw.name_key)?;
    validate_locale_key(&location, "descriptionKey", &raw.description_key)?;
    validate_extent(&location, raw.width_meters, raw.height_meters)?;

    let (eco, f0, physics, control) = derive_secondary_sides(raw.width_meters);
    let profile = CityDimensionProfile::new(raw.width_meters, eco, f0, physics, control).map_err(
        |error| {
            Schema4Error::new(
                RuleId::InvalidExtent,
                format!("{location}:widthMeters"),
                error.to_string(),
            )
        },
    )?;
    let expected = profile.raster_resolutions();
    let derived_raster_side = expected.side_px(RasterFamily::TerrainHeight);
    let required_class = authored_raster_class_for_profile(&profile);
    validate_raster_class(
        &location,
        raw.raster_width,
        raw.raster_height,
        required_class,
        raw.width_meters,
        derived_raster_side,
    )?;

    let icon = raw
        .icon
        .as_deref()
        .map(|path| validate_asset_path(&location, "icon", path))
        .transpose()?;

    let mut deposits = Vec::with_capacity(raw.deposits.len());
    let mut seen_deposits = BTreeSet::new();
    for role in &raw.deposits {
        let role_location = format!("{location}:deposits.{role}");
        let entry = resolve_role_kind(role, RoleKind::DepositMap)
            .map_err(|error| role_error(&role_location, error))?;
        if !seen_deposits.insert(entry.role()) {
            return Err(Schema4Error::new(
                RuleId::DuplicateRole,
                role_location,
                format!("deposit role '{}' is listed more than once", entry.role()),
            ));
        }
        let Some(instance) = entry.deposit_map_instance() else {
            return Err(Schema4Error::new(
                RuleId::RoleKindMismatch,
                role_location,
                format!("role '{}' has no pinned deposit-map identity", entry.role()),
            ));
        };
        deposits.push(DepositLayer {
            role: entry.role(),
            instance,
        });
    }

    let mut rasters = BTreeMap::new();
    for (role, side) in &raw.rasters {
        let role_location = format!("{location}:rasters.{role}");
        if role == "terrain.height" {
            return Err(Schema4Error::new(
                RuleId::RetiredCityHeight,
                role_location,
                "city `[rasters] terrain.height` is retired: city F0 is derived from the region \
                 terrain.png at the city's [map.cities] position; remove the declaration and any \
                 height.png file"
                    .to_string(),
            ));
        }
        let Some(family) = RasterFamily::from_role(role) else {
            return Err(Schema4Error::new(
                RuleId::UnknownRole,
                role_location,
                format!(
                    "region raster '{role}' is not a data-raster family of policy \
                     v{RASTER_POLICY_VERSION} (expected terrain.water, terrain.pollution, \
                     deposits.ore or deposits.oil)"
                ),
            ));
        };
        if *side != required_class {
            return Err(Schema4Error::new(
                RuleId::BadRasterClass,
                role_location,
                format!(
                    "region raster '{role}' declares {side}px but raster policy \
                     v{RASTER_POLICY_VERSION} requires {required_class}px authored class for \
                     side_meters={} at {AUTHORED_RASTER_METERS_PER_PIXEL} m/px (policy-derived \
                     {} side {derived_raster_side}px)",
                    raw.width_meters,
                    family.role()
                ),
            ));
        }
        rasters.insert(role.clone(), *side);
    }

    validate_supplied_city_rasters(&city_dir, &city_label, required_class)?;
    let deposit_amounts = load_city_deposits(
        &city_dir,
        &city_label,
        folder,
        required_class,
        &raw.deposits,
    )?;

    Ok(CitySource {
        name,
        width_meters: raw.width_meters,
        height_meters: raw.height_meters,
        raster_width: raw.raster_width,
        raster_height: raw.raster_height,
        deposits,
        icon,
        name_key: raw.name_key,
        description_key: raw.description_key,
        rasters,
        deposit_amounts,
        profile,
    })
}

fn validate_name(location: &str, field: &str, name: &str) -> Result<(), Schema4Error> {
    let field_location = format!("{location}:{field}");
    if !is_safe_identifier(name) {
        return Err(Schema4Error::new(
            RuleId::InvalidManifest,
            field_location,
            format!("name '{name}' must be a non-empty identifier of [A-Za-z0-9._-]"),
        ));
    }
    if let Some(retail) = retail_name_collision(name) {
        return Err(Schema4Error::new(
            RuleId::RetailNameCollision,
            field_location,
            format!(
                "name '{name}' collides with retail region name '{retail}'; custom regions may \
                 not shadow retail templates"
            ),
        ));
    }
    Ok(())
}

fn validate_locale_key(location: &str, field: &str, value: &str) -> Result<(), Schema4Error> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.len() > config::MAX_FIELD_LEN {
        return Err(Schema4Error::new(
            RuleId::InvalidManifest,
            format!("{location}:{field}"),
            format!(
                "locale key must be a non-empty string of at most {} bytes",
                config::MAX_FIELD_LEN
            ),
        ));
    }
    Ok(())
}

fn validate_extent(location: &str, width: u32, height: u32) -> Result<(), Schema4Error> {
    for (field, value) in [("widthMeters", width), ("heightMeters", height)] {
        if !SUPPORTED_EXTENT_CLASSES_METERS.contains(&value) {
            return Err(Schema4Error::new(
                RuleId::InvalidExtent,
                format!("{location}:{field}"),
                format!(
                    "extent {value} m is not one of the supported classes {:?}",
                    SUPPORTED_EXTENT_CLASSES_METERS
                ),
            ));
        }
    }
    if width != height {
        return Err(Schema4Error::new(
            RuleId::InvalidExtent,
            format!("{location}:heightMeters"),
            format!(
                "v1 requires a square extent, got {width} m × {height} m; the axes stay separate \
                 so a future rectangular extent needs no schema change"
            ),
        ));
    }
    Ok(())
}

fn validate_raster_class(
    location: &str,
    width: u32,
    height: u32,
    required: u32,
    side_meters: u32,
    derived_side: u32,
) -> Result<(), Schema4Error> {
    for (field, value) in [("rasterWidth", width), ("rasterHeight", height)] {
        if !SUPPORTED_RASTER_CLASSES_PX.contains(&value) {
            return Err(Schema4Error::new(
                RuleId::BadRasterClass,
                format!("{location}:{field}"),
                format!(
                    "raster class {value} px is not one of {:?}; rasters are never rescaled",
                    SUPPORTED_RASTER_CLASSES_PX
                ),
            ));
        }
    }
    if width != height {
        return Err(Schema4Error::new(
            RuleId::BadRasterClass,
            format!("{location}:rasterHeight"),
            format!("v1 requires equal raster classes on both axes, got {width} px × {height} px"),
        ));
    }
    if width != required {
        return Err(Schema4Error::new(
            RuleId::RasterClassMismatch,
            format!("{location}:rasterWidth"),
            format!(
                "declared raster class {width} px does not match the {required} px class required \
                 for side_meters={side_meters} m by raster policy v{RASTER_POLICY_VERSION} \
                 (policy-derived height side {derived_side} px; v1 ladder = smallest class in {:?} \
                 at or above the derived side)",
                SUPPORTED_RASTER_CLASSES_PX
            ),
        ));
    }
    Ok(())
}
