#![forbid(unsafe_code)]

//! Great Works slot authoring, validation and site-uid allocation.
//!
//! Optional `[[map.greatWorks]]` entries in `region.toml` declare reserved regional Great Works
//! sites alongside `[[map.cities]]`; they are **not** cities (no city-list, binding, environment or
//! state entry). Each entry carries a display placeholder `name` (default
//! [`DEFAULT_GREAT_WORK_NAME`], the vanilla placeholder every EP1 template uses), a unique
//! authoring `id` (default `gw1`, `gw2`, …; used by `routes.toml` trade rows and diagnostics), a
//! region-page centre and a reserved footprint ([[DEFAULT_GREAT_WORK_FOOTPRINT_METERS]] square by
//! default).
//!
//! Real Great Work site uids are owned by the allocator ([`super::allocation`]): every region
//! reserves its slot uids after its city uids in the global `CityUid` space, so a batch never
//! reuses a city or slot uid across regions (the default binding reproduces Vanilla Caspiar:
//! cities `1026..=1031`, slots `1032`, `1033`). Validation cannot know the allocated binding, so
//! [`RegionMapGreatWork::site_uid`] carries the **default-binding** value
//! (`REGION_VIEW_BOX_UID_BASE + city count + index`, via [`super::allocation::great_work_site_uid`])
//! and only checks that this default range is representable in the EGB site bin; synthesis, trade
//! rows and EGB units use the allocated uids threaded through
//! [`super::SynthesisBinding::great_work_uids`].
//!
//! # Validation (fail-closed, [`RuleId::InvalidGreatWork`])
//!
//! * coordinates and footprint must be finite; the footprint must be positive and no larger than
//!   the region;
//! * the footprint must lie inside the region (origin at the region centre, `+x` east, `+y`
//!   north), may not overlap any city map box (the city's effective footprint, see
//!   [`super::RegionMapCity`]) and may not overlap another Great Work (touching edges are allowed);
//! * the `id` must be a safe identifier, unique among Great Works and disjoint from city names;
//!   the `name` must be non-empty and within the shared field-length bound;
//! * at most one Great Work slot per city (`count <= city count`);
//! * the default-binding site uids (`REGION_VIEW_BOX_UID_BASE + city count + index`) must fit the
//!   EGB site bin (`1..=i32::MAX`); global collision-freedom with city and slot uids of every
//!   region is enforced by the allocator and validated again by `SynthesisBinding`.

use std::collections::BTreeSet;

use serde::Deserialize;

use super::allocation::MAX_SITE_UID;
use super::*;

/// Default display name of an authored Great Work slot (the vanilla placeholder every EP1 template
/// uses; the actual project type is chosen in-game).
pub const DEFAULT_GREAT_WORK_NAME: &str = "Region_GreatWorks_Empty";

/// Default reserved footprint of one Great Work slot, in region-page metres (square). The retail
/// template metadata carries no footprint; this is the Schema 4 reservation used for overlap
/// validation.
pub const DEFAULT_GREAT_WORK_FOOTPRINT_METERS: f64 = 2048.0;

/// Strict `[[map.greatWorks]]` authoring entry (`region.toml`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct RawGreatWork {
    /// Optional unique authoring id (default `gw1`, `gw2`, …); referenced by trade rows.
    #[serde(default)]
    pub(super) id: Option<String>,
    /// Optional display placeholder (default [`DEFAULT_GREAT_WORK_NAME`]).
    #[serde(default)]
    pub(super) name: Option<String>,
    /// Slot centre X in region-page metres (origin = region centre, `+x` east).
    pub(super) x_meters: f64,
    /// Slot centre Y in region-page metres (origin = region centre, `+y` north).
    pub(super) y_meters: f64,
    /// Optional reserved footprint width in metres (default [`DEFAULT_GREAT_WORK_FOOTPRINT_METERS`]).
    #[serde(default)]
    pub(super) width_meters: Option<f64>,
    /// Optional reserved footprint height in metres (default [`DEFAULT_GREAT_WORK_FOOTPRINT_METERS`]).
    #[serde(default)]
    pub(super) height_meters: Option<f64>,
}

/// One validated Great Works slot on the region map (`region.toml` `[[map.greatWorks]]`).
///
/// A Great Work is **not** a city: it has no city folder, city-list/binding/state entry and no
/// `[map.cities]` row. It participates in the region site namespace (its `id` is referenced by
/// `routes.toml` trade rows) and owns a reserved map footprint plus the site uid
/// [`super::allocation::great_work_site_uid`] used by Great Works trade rows and EGB site units.
#[derive(Debug, Clone, PartialEq)]
pub struct RegionMapGreatWork {
    /// Unique authoring id (default `gw1`, `gw2`, …); shared site namespace with city names.
    pub id: String,
    /// Display placeholder name (default [`DEFAULT_GREAT_WORK_NAME`]).
    pub name: String,
    /// Slot centre X in region-page metres (origin at the region centre, `+x` east).
    pub x_meters: f64,
    /// Slot centre Y in region-page metres (origin at the region centre, `+y` north).
    pub y_meters: f64,
    /// Reserved footprint width in metres (default [`DEFAULT_GREAT_WORK_FOOTPRINT_METERS`]).
    pub width_meters: f64,
    /// Reserved footprint height in metres (default [`DEFAULT_GREAT_WORK_FOOTPRINT_METERS`]).
    pub height_meters: f64,
    /// Default-binding site uid (`REGION_VIEW_BOX_UID_BASE + city count + slot index`, low
    /// region-view box range; shared-plot uses its retail slot uid).
    ///
    /// Allocation is not known at validation, so this is the default-binding placeholder (checked
    /// representable in the EGB site bin). Synthesis, trade rows and EGB units use the allocated
    /// `SynthesisBinding::great_work_uids` (allocation-owned and globally unique across the batch).
    pub site_uid: u32,
}

/// One validated city map footprint `(name, x, y, effective_width, effective_height)` used by the
/// Great Work overlap check. The effective footprint is the city's real terrain extent or its
/// authored map box, whichever is larger.
pub(super) type CityFootprint = (String, f64, f64, f64, f64);

/// Validate `[[map.greatWorks]]` entries against the region, its city footprints and each other.
///
/// `location` is the `region.toml` label (`regions/<name>/region.toml`), `city_count` the
/// region's city count and `city_boxes` the validated effective city footprints in city order.
/// Every failure is [`RuleId::InvalidGreatWork`] with a field-specific location.
///
/// # Errors
///
/// Returns [`Schema4Error`] for a malformed entry (non-finite coordinate or footprint, empty or
/// unsafe id/name), an oversized or out-of-region footprint, a footprint overlapping a city or
/// another Great Work, a duplicate/colliding id, more slots than cities, or default-binding site
/// uids that do not fit the EGB site bin.
pub(super) fn validate_great_works(
    location: &str,
    raw: &[RawGreatWork],
    city_count: usize,
    region_width: u32,
    region_height: u32,
    city_boxes: &[CityFootprint],
) -> Result<Vec<RegionMapGreatWork>, Schema4Error> {
    const EPSILON: f64 = 1e-6;
    if raw.len() > city_count {
        return Err(Schema4Error::new(
            RuleId::InvalidGreatWork,
            format!("{location}:map.greatWorks"),
            format!(
                "a region may declare at most one Great Work slot per city ({} slots for {} cities)",
                raw.len(),
                city_count
            ),
        ));
    }
    let region_w = f64::from(region_width);
    let region_h = f64::from(region_height);
    let city_names: BTreeSet<&str> = city_boxes.iter().map(|(name, ..)| name.as_str()).collect();
    let mut used_ids: BTreeSet<String> =
        city_names.iter().map(|name| (*name).to_string()).collect();
    let mut placed: Vec<(String, f64, f64, f64, f64)> = Vec::new();
    let mut slots = Vec::with_capacity(raw.len());
    // Default-binding slot uids (allocation owns the real ones); they must fit the EGB i32 site
    // bin, otherwise no allocation could represent them. Real collision-freedom against city and
    // slot uids across the batch is enforced by `allocation::allocate_regions` and re-checked by
    // `SynthesisBinding`.
    let default_site_uids = super::allocation::great_work_site_uids(
        REGION_VIEW_BOX_UID_BASE,
        city_count,
        raw.len(),
    )
    .ok_or_else(|| {
        Schema4Error::new(
            RuleId::InvalidGreatWork,
            format!("{location}:map.greatWorks"),
            format!(
                "the default-binding Great Work site uids (first city uid + city count + slot index) for {} slot(s) in a {}-city region do not fit the EGB site bin (1..={}); allocation cannot represent them",
                raw.len(),
                city_count,
                MAX_SITE_UID
            ),
        )
    })?;

    for (index, entry) in raw.iter().enumerate() {
        let entry_location = format!("{location}:map.greatWorks[{index}]");
        let id = match entry.id.as_deref() {
            Some(value) => {
                let trimmed = value.trim();
                if !super::support::is_safe_identifier(trimmed) {
                    return Err(Schema4Error::new(
                        RuleId::InvalidGreatWork,
                        format!("{entry_location}.id"),
                        format!(
                            "Great Work id '{value}' must be a non-empty identifier of [A-Za-z0-9._-] (defaults to 'gw{}' when omitted)",
                            index + 1
                        ),
                    ));
                }
                trimmed.to_string()
            }
            None => format!("gw{}", index + 1),
        };
        if city_names.contains(id.as_str()) {
            return Err(Schema4Error::new(
                RuleId::InvalidGreatWork,
                format!("{entry_location}.id"),
                format!(
                    "Great Work id '{id}' collides with a city name; Great Work ids and city names share the region site namespace"
                ),
            ));
        }
        if !used_ids.insert(id.clone()) {
            return Err(Schema4Error::new(
                RuleId::InvalidGreatWork,
                format!("{entry_location}.id"),
                format!(
                    "Great Work id '{id}' is used more than once; every slot needs a unique id (defaults are gw1, gw2, …)"
                ),
            ));
        }
        let name = match entry.name.as_deref() {
            Some(value) => {
                let trimmed = value.trim();
                if trimmed.is_empty() || trimmed.len() > config::MAX_FIELD_LEN {
                    return Err(Schema4Error::new(
                        RuleId::InvalidGreatWork,
                        format!("{entry_location}.name"),
                        format!(
                            "Great Work name must be a non-empty string of at most {} bytes",
                            config::MAX_FIELD_LEN
                        ),
                    ));
                }
                trimmed.to_string()
            }
            None => DEFAULT_GREAT_WORK_NAME.to_string(),
        };
        if !entry.x_meters.is_finite() || !entry.y_meters.is_finite() {
            return Err(Schema4Error::new(
                RuleId::InvalidGreatWork,
                format!("{entry_location}.xMeters"),
                format!(
                    "Great Work '{id}' position must be finite region-page metres (got xMeters={}, yMeters={})",
                    entry.x_meters, entry.y_meters
                ),
            ));
        }
        let width = entry
            .width_meters
            .unwrap_or(DEFAULT_GREAT_WORK_FOOTPRINT_METERS);
        let height = entry
            .height_meters
            .unwrap_or(DEFAULT_GREAT_WORK_FOOTPRINT_METERS);
        if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
            return Err(Schema4Error::new(
                RuleId::InvalidGreatWork,
                format!("{entry_location}.widthMeters"),
                format!(
                    "Great Work '{id}' reserved footprint must have positive finite width/height (got {width} x {height} m)"
                ),
            ));
        }
        if width > region_w + EPSILON || height > region_h + EPSILON {
            return Err(Schema4Error::new(
                RuleId::InvalidGreatWork,
                format!("{entry_location}.widthMeters"),
                format!(
                    "Great Work '{id}' reserved footprint ({width} x {height} m) is larger than the region ({region_w} x {region_h} m)"
                ),
            ));
        }
        let half_w = width / 2.0;
        let half_h = height / 2.0;
        if entry.x_meters.abs() + half_w > region_w / 2.0 + EPSILON
            || entry.y_meters.abs() + half_h > region_h / 2.0 + EPSILON
        {
            return Err(Schema4Error::new(
                RuleId::InvalidGreatWork,
                format!("{entry_location}.xMeters"),
                format!(
                    "Great Work '{id}' at ({}, {}) with a {width} x {height} m footprint extends outside the region ({region_w} x {region_h} m, origin at region center)",
                    entry.x_meters, entry.y_meters
                ),
            ));
        }
        for (city_name, city_x, city_y, city_w, city_h) in city_boxes {
            let overlaps_x = (entry.x_meters - city_x).abs() < half_w + city_w / 2.0 - EPSILON;
            let overlaps_y = (entry.y_meters - city_y).abs() < half_h + city_h / 2.0 - EPSILON;
            if overlaps_x && overlaps_y {
                return Err(Schema4Error::new(
                    RuleId::InvalidGreatWork,
                    format!("{entry_location}.xMeters"),
                    format!(
                        "Great Work '{id}' footprint at ({}, {}) overlaps the map box of city '{city_name}' (Great Works need their own reserved footprint; touching edges are allowed)",
                        entry.x_meters, entry.y_meters
                    ),
                ));
            }
        }
        for (other_id, ox, oy, ow, oh) in &placed {
            let overlaps_x = (entry.x_meters - ox).abs() < half_w + ow / 2.0 - EPSILON;
            let overlaps_y = (entry.y_meters - oy).abs() < half_h + oh / 2.0 - EPSILON;
            if overlaps_x && overlaps_y {
                return Err(Schema4Error::new(
                    RuleId::InvalidGreatWork,
                    format!("{entry_location}.xMeters"),
                    format!(
                        "Great Work '{id}' footprint at ({}, {}) overlaps Great Work '{other_id}' (slot footprints must be non-overlapping; touching edges are allowed)",
                        entry.x_meters, entry.y_meters
                    ),
                ));
            }
        }
        let site_uid = default_site_uids[index];
        placed.push((id.clone(), entry.x_meters, entry.y_meters, width, height));
        slots.push(RegionMapGreatWork {
            id,
            name,
            x_meters: entry.x_meters,
            y_meters: entry.y_meters,
            width_meters: width,
            height_meters: height,
            site_uid,
        });
    }
    Ok(slots)
}
