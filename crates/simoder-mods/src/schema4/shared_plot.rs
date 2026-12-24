#![forbid(unsafe_code)]

//! Shared-plot region-unit declarations (`regions/<name>/shared-plot.toml`; EGB removal).
//!
//! A shared-plot region (retail Confluence shape: 157 records in 158 slots) is synthesized from
//! explicit declarations instead of an authored `region.egb`. The document names every city and
//! Great Work, the per-city anchor/controller state, the local road-marker placements, the ordered
//! pair approach markers and the two road-aux tail positions. The plan hook
//! ([`super::synthesis::shared_plot_descriptor`]) turns this document into a
//! [`SharedPlotDescriptor`](super::synthesis::SharedPlotDescriptor) and replaces the region unit
//! table with [`shared_plot_region_unit_table`](super::synthesis::shared_plot_region_unit_table).
//!
//! The document contains only coordinates, rotations, ratings and control words; no EA
//! unit-record bytes and no raw unit-family ids are authored. The retail-extract-to-TOML
//! converter is authoring/test tooling and lives outside the shipped crate
//! (`crates/simoder-mods/tests/common/shared_plot_extract.rs`), never in `simoder-mods`.
//!
//! # Validation
//!
//! The strict TOML parse (`deny_unknown_fields`) and self-consistency checks live in
//! [`parse_shared_plot_document`]; `load_shared_plot` additionally binds the document to the
//! validated region (`[map]` positions, one Great Work id, every ordered city pair exactly once).
//! Unknown fields, non-finite numbers, missing/duplicate pairs, unknown cities and a Great Work id
//! that does not match `[[map.greatWorks]]` fail closed with [`RuleId::InvalidSharedPlot`].

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use serde::Deserialize;

use crate::config;

use super::support::{
    is_safe_identifier, parse_toml, read_strict_text, region_folder_label, relocate,
};
use super::{CitySource, RegionMap, RuleId, Schema4Error};

/// Largest accepted `ctrl16` word 1 control value for pair approach markers and the partner
/// shadow (`0x70`, the retail-observed maximum).
const MAX_PAIR_CONTROL_WORD1: u32 = 0x70;

/// Default pair-marker Z in region metres (the common `230.0` m retail Confluence height) for
/// declarations that omit `pairZ`.
fn default_pair_z() -> f32 {
    230.0
}

/// One 3D region-space position `[x, y, z]` in metres and its row-major 3x3 rotation.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SharedPlotMarker {
    /// Absolute region position `[x, y, z]` in metres.
    pub position: [f32; 3],
    /// Row-major 3x3 rotation.
    pub rotation: [f32; 9],
}

/// One shared-plot city's declaration.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SharedPlotCityDeclaration {
    /// City folder name (must name a city of the region).
    pub city: String,
    /// Terrain height at the city origin (anchor Z).
    pub anchor_z: f32,
    /// Z of the `0x7C69400A` route controller at `(x/16, y/16, routeControllerZ)`.
    pub route_controller_z: f32,
    /// Whether the city is active/claimed: sets the anchor `EAFB3FE5` bin (`1`/`0`) and the pair
    /// markers that target this city (`0x0AF64287`/`0x2222D091`).
    pub active: bool,
    /// `0x0F20FF22` approach markers of this city.
    pub approaches: Vec<SharedPlotMarker>,
    /// `0x363A4DA9` junction markers of this city.
    pub junctions: Vec<SharedPlotMarker>,
    /// Optional `0x30360939` interchange marker.
    #[serde(default)]
    pub interchange: Option<SharedPlotMarker>,
}

/// One shared-plot Great Work declaration (exactly one per shared-plot region).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SharedPlotGreatWorkDeclaration {
    /// Authoring id; must equal the single `[[map.greatWorks]].id`.
    pub id: String,
    /// Great-Work centre Z in region metres (road surface).
    pub z_meters: f32,
    /// Row-major 3x3 site rotation (road tangent).
    pub rotation: [f32; 9],
    /// Shared GW-access road vertex position for every `0xDA9FC2BA` support.
    pub access_position: [f32; 3],
    /// Row-major 3x3 rotation for every `0xDA9FC2BA` support (road tangent).
    pub access_rotation: [f32; 9],
    /// City names in the Great Work's road component (one `0xDA9FC2BA` each).
    pub component_cities: Vec<String>,
}

/// One pair approach marker placement with its `ctrl16` word 1 value.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SharedPlotPairMarkerDeclaration {
    /// Absolute region position `[x, y, z]` in metres.
    pub position: [f32; 3],
    /// Row-major 3x3 rotation.
    pub rotation: [f32; 9],
    /// `ctrl16` word 1 value (`0x00..=0x70` in retail 69).
    pub control_word1: u32,
}

/// One ordered pair `from -> to` with its trade family and approach markers.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SharedPlotPairDeclaration {
    /// Source city name.
    pub from: String,
    /// Destination city name.
    pub to: String,
    /// Trade-link family index `0..=7` (`0x4109A3C8 + tradeFamily`); the pair-marker family is
    /// derived as `0x98222E38 + (tradeFamily ^ 1)`.
    pub trade_family: u8,
    /// Z of the `0x98222E38..3F` pair marker in region metres. Retail 69 uses `230.0` for pairs
    /// between equal-elevation anchors (the default when omitted), `231.5` for pairs whose
    /// destination is the `-855` m anchor, and `243.5` for pairs that start at it; the elevation
    /// rule is open, so the declaration carries the value instead of the builder assuming 230.
    #[serde(default = "default_pair_z")]
    pub pair_z: f32,
    /// `0x788D6BB9` approach marker 1.
    pub marker_1: SharedPlotPairMarkerDeclaration,
    /// `0x8C7E80A3` approach marker 2.
    pub marker_2: SharedPlotPairMarkerDeclaration,
    /// `0xCAC06CD9` approach marker 3.
    pub marker_3: SharedPlotPairMarkerDeclaration,
    /// `0xEBC3754D` partner-shadow `ctrl16` word 1 value.
    pub shadow_control_word1: u32,
}

/// Validated `regions/<name>/shared-plot.toml` declaration for one shared-plot region.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SharedPlotDeclaration {
    /// Positions of the two `0x53EC1697` markers: slot `N+2` first, then the post-DA9 slot.
    pub road_aux_tail: Vec<[f32; 3]>,
    /// One entry per region city.
    pub cities: Vec<SharedPlotCityDeclaration>,
    /// Exactly one Great Work for the current shared-plot increment.
    pub great_works: Vec<SharedPlotGreatWorkDeclaration>,
    /// Every ordered pair `(from, to)` with `from != to`, exactly once.
    #[serde(default)]
    pub pairs: Vec<SharedPlotPairDeclaration>,
}

fn marker_finite(marker: &SharedPlotMarker) -> bool {
    marker.position.iter().all(|value| value.is_finite())
        && marker.rotation.iter().all(|value| value.is_finite())
}

fn pair_marker_finite(marker: &SharedPlotPairMarkerDeclaration) -> bool {
    marker.position.iter().all(|value| value.is_finite())
        && marker.rotation.iter().all(|value| value.is_finite())
}

fn placement_error(location: &str, field: String, detail: String) -> Schema4Error {
    Schema4Error::new(
        RuleId::InvalidSharedPlot,
        format!("{location}:{field}"),
        detail,
    )
}

/// Parse and self-validate one `shared-plot.toml` document (syntax + internal consistency).
///
/// Does not bind the document to a region; `load_shared_plot` performs the region cross-checks
/// when loading a mod.
///
/// # Errors
///
/// Returns [`RuleId::InvalidManifest`] for TOML syntax/unknown fields and
/// [`RuleId::InvalidSharedPlot`] for non-finite coordinates, a wrong Great-Work count, duplicate
/// city/pair/component entries, a self pair, a trade family `>= 8`, or a road-aux tail that is not
/// exactly two positions.
pub fn parse_shared_plot_document(
    text: &str,
    location: &str,
) -> Result<SharedPlotDeclaration, Schema4Error> {
    let declaration: SharedPlotDeclaration = parse_toml(text, location)?;
    validate_shared_plot_self(&declaration, location)?;
    Ok(declaration)
}

fn validate_shared_plot_self(
    declaration: &SharedPlotDeclaration,
    location: &str,
) -> Result<(), Schema4Error> {
    if declaration.road_aux_tail.len() != 2 {
        return Err(placement_error(
            location,
            "roadAuxTail".to_string(),
            format!(
                "shared-plot roadAuxTail must list exactly two [x, y, z] positions (got {})",
                declaration.road_aux_tail.len()
            ),
        ));
    }
    if declaration
        .road_aux_tail
        .iter()
        .any(|point| !point.iter().all(|value| value.is_finite()))
    {
        return Err(placement_error(
            location,
            "roadAuxTail".to_string(),
            "shared-plot roadAuxTail positions must be finite".to_string(),
        ));
    }
    if declaration.cities.is_empty() {
        return Err(placement_error(
            location,
            "cities".to_string(),
            "shared-plot declaration lists no cities".to_string(),
        ));
    }
    let mut city_names = BTreeSet::new();
    for (index, city) in declaration.cities.iter().enumerate() {
        let city_location = format!("cities[{index}]");
        if city.city.trim().is_empty() || !is_safe_identifier(city.city.trim()) {
            return Err(placement_error(
                location,
                format!("{city_location}.city"),
                format!("city name '{}' is not a safe identifier", city.city),
            ));
        }
        if !city_names.insert(city.city.as_str()) {
            return Err(placement_error(
                location,
                format!("{city_location}.city"),
                format!("city '{}' is declared more than once", city.city),
            ));
        }
        for (field, value) in [
            ("anchorZ", city.anchor_z),
            ("routeControllerZ", city.route_controller_z),
        ] {
            if !value.is_finite() {
                return Err(placement_error(
                    location,
                    format!("{city_location}.{field}"),
                    format!("city '{}' {field} must be finite", city.city),
                ));
            }
        }
        let markers = city
            .approaches
            .iter()
            .chain(city.junctions.iter())
            .chain(city.interchange.iter());
        for marker in markers {
            if !marker_finite(marker) {
                return Err(placement_error(
                    location,
                    format!("{city_location}.approaches"),
                    format!("city '{}' has a non-finite road marker", city.city),
                ));
            }
        }
    }
    if declaration.great_works.len() != 1 {
        return Err(placement_error(
            location,
            "greatWorks".to_string(),
            format!(
                "shared-plot synthesis supports exactly one Great Work (got {})",
                declaration.great_works.len()
            ),
        ));
    }
    let work = &declaration.great_works[0];
    if work.id.trim().is_empty() || !is_safe_identifier(work.id.trim()) {
        return Err(placement_error(
            location,
            "greatWorks[0].id".to_string(),
            format!("Great Work id '{}' is not a safe identifier", work.id),
        ));
    }
    if ![work.z_meters]
        .iter()
        .chain(work.rotation.iter())
        .chain(work.access_position.iter())
        .chain(work.access_rotation.iter())
        .all(|value| value.is_finite())
    {
        return Err(placement_error(
            location,
            "greatWorks[0]".to_string(),
            "shared-plot Great Work placement has a non-finite value".to_string(),
        ));
    }
    let mut components = BTreeSet::new();
    for (index, city) in work.component_cities.iter().enumerate() {
        if !city_names.contains(city.as_str()) {
            return Err(placement_error(
                location,
                format!("greatWorks[0].componentCities[{index}]"),
                format!("component city '{city}' is not declared in [[cities]]"),
            ));
        }
        if !components.insert(city.as_str()) {
            return Err(placement_error(
                location,
                format!("greatWorks[0].componentCities[{index}]"),
                format!("component city '{city}' is listed more than once"),
            ));
        }
    }
    let mut pairs = BTreeSet::new();
    for (index, pair) in declaration.pairs.iter().enumerate() {
        let pair_location = format!("pairs[{index}]");
        for (field, city) in [("from", &pair.from), ("to", &pair.to)] {
            if !city_names.contains(city.as_str()) {
                return Err(placement_error(
                    location,
                    format!("{pair_location}.{field}"),
                    format!("pair references city '{city}' not declared in [[cities]]"),
                ));
            }
        }
        if pair.from == pair.to {
            return Err(placement_error(
                location,
                format!("{pair_location}.to"),
                format!("pair connects city '{}' to itself", pair.from),
            ));
        }
        if pair.trade_family >= 8 {
            return Err(placement_error(
                location,
                format!("{pair_location}.tradeFamily"),
                format!(
                    "tradeFamily {} is outside 0..=7 (no pair-marker family)",
                    pair.trade_family
                ),
            ));
        }
        if !pair.pair_z.is_finite() {
            return Err(placement_error(
                location,
                format!("{pair_location}.pairZ"),
                format!("pair {} -> {} pairZ must be finite", pair.from, pair.to),
            ));
        }
        if pair.shadow_control_word1 > MAX_PAIR_CONTROL_WORD1 {
            return Err(placement_error(
                location,
                format!("{pair_location}.shadowControlWord1"),
                format!(
                    "shadowControlWord1 0x{:X} is outside 0x00..=0x{MAX_PAIR_CONTROL_WORD1:X}",
                    pair.shadow_control_word1
                ),
            ));
        }
        let markers = [pair.marker_1, pair.marker_2, pair.marker_3];
        for (marker_index, marker) in markers.iter().enumerate() {
            if !pair_marker_finite(marker) {
                return Err(placement_error(
                    location,
                    format!("{pair_location}.marker{}", marker_index + 1),
                    "pair approach marker has a non-finite value".to_string(),
                ));
            }
            if marker.control_word1 > MAX_PAIR_CONTROL_WORD1 {
                return Err(placement_error(
                    location,
                    format!("{pair_location}.marker{}.controlWord1", marker_index + 1),
                    format!(
                        "controlWord1 0x{:X} is outside 0x00..=0x{MAX_PAIR_CONTROL_WORD1:X}",
                        marker.control_word1
                    ),
                ));
            }
        }
        if !pairs.insert((pair.from.as_str(), pair.to.as_str())) {
            return Err(placement_error(
                location,
                pair_location.clone(),
                format!(
                    "ordered pair {} -> {} is declared more than once",
                    pair.from, pair.to
                ),
            ));
        }
    }
    Ok(())
}

fn validate_against_region(
    declaration: &SharedPlotDeclaration,
    location: &str,
    cities: &[CitySource],
    map: Option<&RegionMap>,
    has_routes: bool,
) -> Result<(), Schema4Error> {
    let Some(map) = map else {
        return Err(placement_error(
            location,
            "map".to_string(),
            "shared-plot.toml requires [map] with city and Great Work positions in region.toml"
                .to_string(),
        ));
    };
    if !has_routes {
        return Err(placement_error(
            location,
            "routes".to_string(),
            "shared-plot region units require authored routes.toml (a regional road network) in regions/<name>/".to_string(),
        ));
    }
    let region_cities: BTreeSet<&str> = cities.iter().map(|city| city.name.as_str()).collect();
    let mut declared = BTreeSet::new();
    for (index, city) in declaration.cities.iter().enumerate() {
        if !region_cities.contains(city.city.as_str()) {
            return Err(placement_error(
                location,
                format!("cities[{index}].city"),
                format!(
                    "shared-plot declaration names '{}' which is not a city of this region",
                    city.city
                ),
            ));
        }
        if !declared.insert(city.city.as_str()) {
            return Err(placement_error(
                location,
                format!("cities[{index}].city"),
                format!("city '{}' is declared more than once", city.city),
            ));
        }
    }
    for city in cities {
        if !declared.contains(city.name.as_str()) {
            return Err(placement_error(
                location,
                "cities".to_string(),
                format!(
                    "city '{}' has no shared-plot entry; a shared-plot region declares every city",
                    city.name
                ),
            ));
        }
    }
    if map.great_works.len() != 1 {
        return Err(placement_error(
            location,
            "greatWorks".to_string(),
            format!(
                "shared-plot synthesis supports exactly one [[map.greatWorks]] slot (got {})",
                map.great_works.len()
            ),
        ));
    }
    let declared_work = &declaration.great_works[0];
    let map_work = &map.great_works[0];
    if declared_work.id != map_work.id {
        return Err(placement_error(
            location,
            "greatWorks[0].id".to_string(),
            format!(
                "Great Work id '{}' does not match [[map.greatWorks]] id '{}'",
                declared_work.id, map_work.id
            ),
        ));
    }
    for (index, city) in declared_work.component_cities.iter().enumerate() {
        if !region_cities.contains(city.as_str()) {
            return Err(placement_error(
                location,
                format!("greatWorks[0].componentCities[{index}]"),
                format!("component city '{city}' is not a city of this region"),
            ));
        }
    }
    let mut pairs = BTreeSet::new();
    for (index, pair) in declaration.pairs.iter().enumerate() {
        if !pairs.insert((pair.from.as_str(), pair.to.as_str())) {
            return Err(placement_error(
                location,
                format!("pairs[{index}]"),
                format!(
                    "ordered pair {} -> {} is declared more than once",
                    pair.from, pair.to
                ),
            ));
        }
    }
    for from in &region_cities {
        for to in &region_cities {
            if from != to && !pairs.contains(&(*from, *to)) {
                return Err(placement_error(
                    location,
                    "pairs".to_string(),
                    format!(
                        "missing ordered pair {from} -> {to}; shared-plot regions declare every ordered pair"
                    ),
                ));
            }
        }
    }
    Ok(())
}

/// Load and validate the optional `regions/<name>/shared-plot.toml` declaration.
///
/// Presence is decided by `symlink_metadata` (never following links); a dangling symlink is
/// rejected as a non-regular file. Returns `None` when the file is absent (the region keeps the
/// legacy region-unit path).
///
/// # Errors
///
/// Returns [`RuleId::Io`] for an unreadable file, [`RuleId::InvalidManifest`] for TOML
/// syntax/unknown fields, [`RuleId::UnsafePath`] for a symlink/reparse file, and
/// [`RuleId::InvalidSharedPlot`] for a document that does not match the region, including a
/// region without authored `routes.toml` (the shared-plot builder needs the regional road graph).
pub(super) fn load_shared_plot(
    mod_directory: &Path,
    region: &str,
    cities: &[CitySource],
    map: Option<&RegionMap>,
    has_routes: bool,
) -> Result<Option<SharedPlotDeclaration>, Schema4Error> {
    let region_dir = mod_directory
        .join(config::REGION_FORMAT_REGIONS_DIR_NAME)
        .join(region);
    let path = region_dir.join(config::REGION_FORMAT_SHARED_PLOT_FILE_NAME);
    match fs::symlink_metadata(&path) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(Schema4Error::new(
                RuleId::Io,
                config::REGION_FORMAT_SHARED_PLOT_FILE_NAME,
                error.to_string(),
            ));
        }
    }
    let location = format!(
        "{}/{}",
        region_folder_label(region),
        config::REGION_FORMAT_SHARED_PLOT_FILE_NAME
    );
    let text = read_strict_text(&region_dir, config::REGION_FORMAT_SHARED_PLOT_FILE_NAME)
        .map_err(|error| relocate(error, &location))?;
    let declaration = parse_shared_plot_document(&text, &location)?;
    validate_against_region(&declaration, &location, cities, map, has_routes)?;
    Ok(Some(declaration))
}
