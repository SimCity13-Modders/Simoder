#![forbid(unsafe_code)]

//! Raw, validated custom-template claim data provider.
//!
//! The retail **Claim City** card reads `simcity.kRegionalDefaultCityInfo`
//! (`67771F5C:40464200:{696447EA,7CCC548C}`), keyed by template name and city box uid. Custom
//! Schema 4 templates have no retail registry row. Presentation of that card (locale references,
//! row shape, loading-image name, merge into the retail registry and the `mCityDefaultData`
//! repair) belongs to Simoder-Base UI:
//! `Simoder-Base/ui/src/applicator/anchors/claim-overlay.ts`.
//!
//! This module owns only the host-side raw data boundary:
//!
//! 1. At the Schema 4 mount, every applied region's declared template row is built from the
//!    validated region/city source (allocated city uid, locale keys, documented deposit-rating
//!    projection, region-derived transport access and ADR-0004 icon footprint) and recorded in
//!    the process-wide [`ClaimRatingRegistry`].
//! 2. The UI sync packet carries that raw data as `claimOverlay` ([`ClaimOverlayPayload`]); Base
//!    composes the retail row and applies it. A retail/Vanilla run has an empty registry, so the
//!    field is omitted and nothing changes.
//!
//! The host keeps bounds and fail-closed validation ([`ClaimOverlayRejection`]); anything over a
//! cap is rejected and the overlay is not published. Map-icon footprint/art scaling remains an
//! adjacent host-owned residual documented in `super::map_icon_scale`.

use std::collections::BTreeMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use parking_lot::Mutex;
use serde::ser::SerializeStruct;
use serde::{Serialize, Serializer};
use simoder_mods::schema4::{ClaimRatings, RegionSource};

/// Default maximum custom templates accepted into the claim data registry.
///
/// The live template cap is configurable through [`CLAIM_OVERLAY_MAX_TEMPLATES_ENV`]
/// (`1..=MAX_CLAIM_OVERLAY_CITIES`). It is a capability count, not the memory bound: the real
/// memory bound is [`MAX_CLAIM_OVERLAY_CITIES`] city rows plus the bounded template names.
pub const MAX_CLAIM_OVERLAY_TEMPLATES: usize = 256;

/// Environment override for [`ClaimRatingRegistry`]'s maximum template count.
pub const CLAIM_OVERLAY_MAX_TEMPLATES_ENV: &str = "SIMODER_CLAIM_OVERLAY_MAX_TEMPLATES";

/// Smallest accepted template cap (one template must remain representable).
pub const MIN_CLAIM_OVERLAY_TEMPLATES: usize = 1;

/// Maximum total city boxes accepted into the claim data registry.
pub const MAX_CLAIM_OVERLAY_CITIES: usize = 4096;

/// Maximum characters of a template display name accepted into the registry.
const MAX_TEMPLATE_NAME_BYTES: usize = 128;

/// One city box row of raw custom-template claim data.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaimCityRecord {
    /// Allocated city uid (the registry `cities` key and the launcher box `uid`).
    pub city_uid: u32,
    /// Raw locale key for the city name (Base formats the locale reference).
    pub name_key: String,
    /// Raw locale key for the city description.
    pub description_key: String,
    /// Deposit ratings (`0..=3`) projected from the city's authored masks.
    #[serde(serialize_with = "serialize_ratings")]
    pub ratings: ClaimRatings,
    /// Region-data-derived transport access shown by the claim card's Rail/Shipping icons.
    pub access: CityClaimAccess,
    /// City width divided by region width (ADR-0004 icon footprint, `0..=1`).
    pub icon_width_fraction: f64,
    /// City height divided by region height (ADR-0004 icon footprint, `0..=1`).
    pub icon_height_fraction: f64,
    /// Larger city extent in metres (`max(width_meters, height_meters)`).
    pub city_extent_meters: u32,
}

/// Serialize the deposit ratings with the retail field names.
fn serialize_ratings<S: Serializer>(
    ratings: &ClaimRatings,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let mut state = serializer.serialize_struct("ClaimRatings", 4)?;
    state.serialize_field("coal", &ratings.coal)?;
    state.serialize_field("ore", &ratings.ore)?;
    state.serialize_field("oil", &ratings.oil)?;
    state.serialize_field("water", &ratings.water)?;
    state.end()
}

/// Rail and shipping access derived from the region's authored transport paths.
///
/// The claim card shows `rail`/`shipping` as ON/OFF icons, not free-form ratings. Access is
/// derived from region data: a city has rail when an authored `[[rail]]` path intersects its plot
/// box, and shipping when an authored `[[waterways]]` path does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct CityClaimAccess {
    /// The city's plot has mapped rail or a planned rail spur.
    pub rail: bool,
    /// The city's plot has a mapped waterway (e.g. the Warta).
    pub shipping: bool,
}

impl CityClaimAccess {
    /// Construct access flags for one city.
    pub const fn new(rail: bool, shipping: bool) -> Self {
        Self { rail, shipping }
    }
}

/// One custom-template row of raw claim data.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaimTemplateRecord {
    /// Region template name (the registry key the Base UI row is keyed by).
    pub template: String,
    /// Raw locale key for the region display name.
    pub region_name_key: String,
    /// Raw locale key for the region description.
    pub region_description_key: String,
    /// City rows keyed by allocated uid, in mount order.
    pub cities: Vec<ClaimCityRecord>,
}

impl ClaimTemplateRecord {
    /// Total number of city rows across the template.
    pub fn city_count(&self) -> usize {
        self.cities.len()
    }
}

/// Raw claim data published to Simoder-Base UI in the UI sync packet's `claimOverlay` field.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ClaimOverlayPayload {
    /// Template rows in mount order.
    pub templates: Vec<ClaimTemplateRecord>,
}

impl ClaimOverlayPayload {
    /// Whether the payload carries no template rows (quiet/omitted on the wire).
    pub fn is_empty(&self) -> bool {
        self.templates.is_empty()
    }
}

/// Why a raw claim row was rejected; nothing is published on a rejection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaimOverlayRejection {
    /// The template name is empty or longer than `MAX_TEMPLATE_NAME_BYTES`.
    EmptyTemplate,
    /// A template with the same name is already in the registry (first wins, like the declared
    /// template table).
    DuplicateTemplate,
    /// The registry already holds its configured maximum number of templates.
    TemplateLimit,
    /// The registry would hold more than `MAX_CLAIM_OVERLAY_CITIES` city rows.
    CityLimit,
}

impl ClaimOverlayRejection {
    /// Stable bounded explanation for a log line.
    pub fn describe(self) -> String {
        match self {
            Self::EmptyTemplate => "empty or overlong template name".to_string(),
            Self::DuplicateTemplate => "duplicate template name".to_string(),
            Self::TemplateLimit => {
                format!(
                    "template count limit reached (configure {CLAIM_OVERLAY_MAX_TEMPLATES_ENV} or reduce templates)"
                )
            }
            Self::CityLimit => format!("city limit ({MAX_CLAIM_OVERLAY_CITIES}) reached"),
        }
    }
}

/// Allowed tuple for one raw city row of [`build_template_record`].
pub type ClaimCityRowInput<'a> = (
    u32,
    &'a str,
    &'a str,
    ClaimRatings,
    f64,
    f64,
    u32,
    CityClaimAccess,
);

/// Build the raw claim record for one mounted Schema 4 region.
///
/// `cities` yields `(city_uid, name_key, description_key, ratings, icon_width_fraction,
/// icon_height_fraction, city_extent_meters, access)` per mounted city; the caller joins the
/// allocated `MountedCity` rows with the validated `CitySource` rows and the region-derived
/// [`CityClaimAccess`]. Returns `None` when the template name is empty/overlong or no city joined
/// (fail-closed: the claim popup then keeps the retail "no stub" behaviour).
pub fn build_template_record<'a>(
    template: &str,
    region_name_key: &str,
    region_description_key: &str,
    cities: impl IntoIterator<Item = ClaimCityRowInput<'a>>,
) -> Option<ClaimTemplateRecord> {
    if template.is_empty() || template.len() > MAX_TEMPLATE_NAME_BYTES {
        return None;
    }
    let mut rows = Vec::new();
    for (
        city_uid,
        name_key,
        description_key,
        ratings,
        icon_width_fraction,
        icon_height_fraction,
        city_extent_meters,
        access,
    ) in cities
    {
        if rows.len() >= MAX_CLAIM_OVERLAY_CITIES {
            return None;
        }
        rows.push(ClaimCityRecord {
            city_uid,
            name_key: name_key.to_string(),
            description_key: description_key.to_string(),
            ratings,
            access,
            icon_width_fraction,
            icon_height_fraction,
            city_extent_meters,
        });
    }
    if rows.is_empty() {
        return None;
    }
    Some(ClaimTemplateRecord {
        template: template.to_string(),
        region_name_key: region_name_key.to_string(),
        region_description_key: region_description_key.to_string(),
        cities: rows,
    })
}

/// Derive rail and shipping claim access for every city of a region from its authored transport
/// paths and plot boxes.
///
/// A city plot is its region-map centre (`region.toml` `[[map.cities]]`) expanded by the city's
/// declared width/height; an authored `[[rail]]` path intersecting that closed box gives `rail`,
/// and an authored `[[waterways]]` path intersecting it gives `shipping`. Both are false when the
/// region has no authored roads/rail/waterways or no map entry for the city. The box always uses
/// the city's terrain extent, not an enlarged authored map box.
pub fn city_transport_access(region: &RegionSource) -> BTreeMap<String, CityClaimAccess> {
    let Some(roads) = region.roads.as_ref() else {
        return BTreeMap::new();
    };
    let rail: Vec<&[[f64; 2]]> = roads
        .rail
        .iter()
        .map(|path| path.points.as_slice())
        .collect();
    let waterways: Vec<&[[f64; 2]]> = roads
        .waterways
        .iter()
        .map(|path| path.points.as_slice())
        .collect();
    let mut access = BTreeMap::new();
    for city in &region.cities {
        let Some(map_city) = region
            .map
            .as_ref()
            .and_then(|map| map.cities.iter().find(|entry| entry.city == city.name))
        else {
            continue;
        };
        access.insert(
            city.name.clone(),
            transport_access_for_plot(
                &rail,
                &waterways,
                [map_city.x_meters, map_city.y_meters],
                [
                    f64::from(city.width_meters) / 2.0,
                    f64::from(city.height_meters) / 2.0,
                ],
            ),
        );
    }
    access
}

/// Whether any rail/waterway polyline intersects a city plot box.
fn transport_access_for_plot(
    rail: &[&[[f64; 2]]],
    waterways: &[&[[f64; 2]]],
    centre: [f64; 2],
    half_extent: [f64; 2],
) -> CityClaimAccess {
    let bounds = [
        centre[0] - half_extent[0],
        centre[1] - half_extent[1],
        centre[0] + half_extent[0],
        centre[1] + half_extent[1],
    ];
    CityClaimAccess {
        rail: rail
            .iter()
            .any(|points| polyline_intersects_box(points, bounds)),
        shipping: waterways
            .iter()
            .any(|points| polyline_intersects_box(points, bounds)),
    }
}

/// Whether a closed polyline intersects an axis-aligned box `[west, south, east, north]`.
///
/// Handles vertices inside the box and segments crossing it with both endpoints outside
/// (Liang-Barsky); a segment touching the boundary counts as intersecting.
fn polyline_intersects_box(points: &[[f64; 2]], bounds: [f64; 4]) -> bool {
    let [west, south, east, north] = bounds;
    let inside = |[x, y]: [f64; 2]| x >= west && x <= east && y >= south && y <= north;
    if points.iter().any(|&point| inside(point)) {
        return true;
    }
    for segment in points.windows(2) {
        let [ax, ay] = segment[0];
        let [bx, by] = segment[1];
        let dx = bx - ax;
        let dy = by - ay;
        let mut low: f64 = 0.0;
        let mut high: f64 = 1.0;
        let mut clipped = true;
        for (p, q) in [
            (-dx, ax - west),
            (dx, east - ax),
            (-dy, ay - south),
            (dy, north - ay),
        ] {
            if p == 0.0 {
                if q < 0.0 {
                    clipped = false;
                    break;
                }
                continue;
            }
            let fraction = q / p;
            if p < 0.0 {
                low = low.max(fraction);
            } else {
                high = high.min(fraction);
            }
        }
        if clipped && low <= high {
            return true;
        }
    }
    false
}

/// Process-wide raw claim rows recorded by the Schema 4 mount.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ClaimRatingRegistry {
    templates: Vec<ClaimTemplateRecord>,
    max_templates: usize,
}

/// Resolve the maximum template count from an explicit override string.
///
/// Absent or invalid values use [`MAX_CLAIM_OVERLAY_TEMPLATES`]; accepted values clamp to
/// `MIN_CLAIM_OVERLAY_TEMPLATES..=MAX_CLAIM_OVERLAY_CITIES`.
pub fn claim_overlay_max_templates_from(value: Option<&str>) -> usize {
    value
        .and_then(|raw| raw.trim().parse::<usize>().ok())
        .map_or(MAX_CLAIM_OVERLAY_TEMPLATES, |templates| {
            templates.clamp(MIN_CLAIM_OVERLAY_TEMPLATES, MAX_CLAIM_OVERLAY_CITIES)
        })
}

impl ClaimRatingRegistry {
    /// Empty registry (no custom template declared).
    pub const fn new() -> Self {
        Self {
            templates: Vec::new(),
            max_templates: MAX_CLAIM_OVERLAY_TEMPLATES,
        }
    }

    /// Empty registry with an explicit template count cap clamped to the safety range.
    pub fn with_max_templates(max_templates: usize) -> Self {
        Self {
            templates: Vec::new(),
            max_templates: max_templates
                .clamp(MIN_CLAIM_OVERLAY_TEMPLATES, MAX_CLAIM_OVERLAY_CITIES),
        }
    }

    /// Empty registry configured from the process environment (read once by the global owner).
    pub fn from_env() -> Self {
        let configured = std::env::var(CLAIM_OVERLAY_MAX_TEMPLATES_ENV).ok();
        Self::with_max_templates(claim_overlay_max_templates_from(configured.as_deref()))
    }

    /// Effective maximum template count for this registry.
    pub fn max_templates(&self) -> usize {
        self.max_templates
    }

    /// Drop every row (a new mount pass replaces the previous rows).
    pub fn clear(&mut self) {
        self.templates.clear();
    }

    /// Number of template rows.
    pub fn len(&self) -> usize {
        self.templates.len()
    }

    /// Whether no custom template row was recorded.
    pub fn is_empty(&self) -> bool {
        self.templates.is_empty()
    }

    /// Recorded raw template rows in mount order.
    pub fn templates(&self) -> &[ClaimTemplateRecord] {
        &self.templates
    }

    /// Total city rows across all templates.
    pub fn city_count(&self) -> usize {
        self.templates
            .iter()
            .map(ClaimTemplateRecord::city_count)
            .sum()
    }

    /// Add one raw template row; first declaration of a template name wins like the declared
    /// template table. Total city rows across all templates are capped.
    ///
    /// # Errors
    ///
    /// Returns [`ClaimOverlayRejection`] without mutating the registry when the template name is
    /// empty/overlong, the name is already recorded, or the configured template/city cap would be
    /// exceeded.
    pub fn insert(&mut self, template: ClaimTemplateRecord) -> Result<(), ClaimOverlayRejection> {
        if template.template.is_empty() || template.template.len() > MAX_TEMPLATE_NAME_BYTES {
            return Err(ClaimOverlayRejection::EmptyTemplate);
        }
        if self
            .templates
            .iter()
            .any(|existing| existing.template == template.template)
        {
            return Err(ClaimOverlayRejection::DuplicateTemplate);
        }
        if self.templates.len() >= self.max_templates {
            return Err(ClaimOverlayRejection::TemplateLimit);
        }
        if self.city_count().saturating_add(template.cities.len()) > MAX_CLAIM_OVERLAY_CITIES {
            return Err(ClaimOverlayRejection::CityLimit);
        }
        self.templates.push(template);
        Ok(())
    }

    /// Stable fingerprint of the recorded rows used to cache the serialized payload.
    ///
    /// Covers template names and locale keys plus every city row's uid, locale keys, ratings,
    /// footprint fractions, extent and access, so a changed registry always rebuilds the payload.
    pub fn content_fingerprint(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        for template in &self.templates {
            template.template.hash(&mut hasher);
            template.region_name_key.hash(&mut hasher);
            template.region_description_key.hash(&mut hasher);
            for city in &template.cities {
                city.city_uid.hash(&mut hasher);
                city.name_key.hash(&mut hasher);
                city.description_key.hash(&mut hasher);
                city.ratings.coal.hash(&mut hasher);
                city.ratings.ore.hash(&mut hasher);
                city.ratings.oil.hash(&mut hasher);
                city.ratings.water.hash(&mut hasher);
                city.icon_width_fraction.to_bits().hash(&mut hasher);
                city.icon_height_fraction.to_bits().hash(&mut hasher);
                city.city_extent_meters.hash(&mut hasher);
                city.access.rail.hash(&mut hasher);
                city.access.shipping.hash(&mut hasher);
            }
        }
        hasher.finish()
    }

    /// Raw claim payload for the UI sync packet, or `None` when empty (retail/Vanilla run).
    pub fn overlay_payload(&self) -> Option<ClaimOverlayPayload> {
        if self.templates.is_empty() {
            return None;
        }
        Some(ClaimOverlayPayload {
            templates: self.templates.clone(),
        })
    }
}

/// Process-wide registry populated by the Schema 4 mount (`apply_schema4_batch`).
static GLOBAL_CLAIM_RATINGS: std::sync::OnceLock<Mutex<ClaimRatingRegistry>> =
    std::sync::OnceLock::new();

/// Shared process-wide raw claim-data registry.
pub fn global_claim_ratings() -> &'static Mutex<ClaimRatingRegistry> {
    GLOBAL_CLAIM_RATINGS.get_or_init(|| Mutex::new(ClaimRatingRegistry::from_env()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use simoder_mods::schema4::DepositKind;

    fn ratings(coal: u8, ore: u8, oil: u8, water: u8) -> ClaimRatings {
        ClaimRatings {
            coal,
            ore,
            oil,
            water,
        }
    }

    fn record(template: &str, cities: &[(u32, ClaimRatings)]) -> ClaimTemplateRecord {
        build_template_record(
            template,
            "region.test.name",
            "region.test.description",
            cities.iter().map(|(uid, values)| {
                (
                    *uid,
                    "city.test.name",
                    "city.test.description",
                    *values,
                    0.125,
                    0.125,
                    8192,
                    CityClaimAccess::default(),
                )
            }),
        )
        .expect("claim record is valid")
    }

    fn record_with_access(
        template: &str,
        cities: &[(u32, ClaimRatings, CityClaimAccess)],
    ) -> ClaimTemplateRecord {
        build_template_record(
            template,
            "region.test.name",
            "region.test.description",
            cities.iter().map(|(uid, values, access)| {
                (
                    *uid,
                    "city.test.name",
                    "city.test.description",
                    *values,
                    0.125,
                    0.125,
                    8192,
                    *access,
                )
            }),
        )
        .expect("claim record is valid")
    }

    #[test]
    fn registry_publishes_raw_keys_and_never_composes_a_ui_row() {
        let mut registry = ClaimRatingRegistry::new();
        registry
            .insert(record("mixedsizes", &[(42, ratings(1, 2, 3, 0))]))
            .expect("template accepted");
        let payload = registry.overlay_payload().expect("non-empty payload");
        let value = serde_json::to_value(&payload).expect("payload JSON");
        let template = &value["templates"][0];
        assert_eq!(template["template"], "mixedsizes");
        assert_eq!(template["regionNameKey"], "region.test.name");
        assert_eq!(template["regionDescriptionKey"], "region.test.description");
        let city = &template["cities"][0];
        assert_eq!(city["cityUid"], 42);
        assert_eq!(city["nameKey"], "city.test.name");
        assert_eq!(city["descriptionKey"], "city.test.description");
        assert_eq!(city["ratings"]["coal"], 1);
        assert_eq!(city["ratings"]["ore"], 2);
        assert_eq!(city["ratings"]["oil"], 3);
        assert_eq!(city["ratings"]["water"], 0);
        assert_eq!(
            city["access"],
            serde_json::json!({"rail": false, "shipping": false})
        );
        assert_eq!(city["iconWidthFraction"], 0.125);
        assert_eq!(city["cityExtentMeters"], 8192);
        // Presentation fields are Base-owned: the raw payload must not pre-compose a row.
        assert!(template.get("regionLoadingImage").is_none());
        assert!(template.get("regionName").is_none());
        assert!(city.get("cityName").is_none());
        assert!(city.get("coal").is_none());
    }

    #[test]
    fn empty_registry_emits_no_payload() {
        let empty = ClaimRatingRegistry::new();
        assert!(empty.overlay_payload().is_none());
        assert!(empty.is_empty());
        assert_eq!(empty.city_count(), 0);
    }

    #[test]
    fn payload_carries_region_derived_rail_and_shipping_access() {
        let mut registry = ClaimRatingRegistry::new();
        registry
            .insert(record_with_access(
                "poznan-metropolitan-area",
                &[
                    (101, ratings(1, 1, 2, 3), CityClaimAccess::new(true, true)),
                    (102, ratings(2, 1, 0, 2), CityClaimAccess::new(true, false)),
                    (103, ratings(1, 2, 2, 1), CityClaimAccess::new(false, true)),
                ],
            ))
            .expect("template accepted");
        let value = serde_json::to_value(registry.overlay_payload().expect("payload"))
            .expect("payload JSON");
        let cities = &value["templates"][0]["cities"];
        assert_eq!(
            cities[0]["access"],
            serde_json::json!({"rail": true, "shipping": true})
        );
        assert_eq!(
            cities[1]["access"],
            serde_json::json!({"rail": true, "shipping": false})
        );
        assert_eq!(
            cities[2]["access"],
            serde_json::json!({"rail": false, "shipping": true})
        );
    }

    #[test]
    fn transport_access_uses_plot_intersections_not_city_names() {
        // Endpoints outside the plot, segment crossing it: mapped rail counts.
        let rail = [vec![[-500.0, 0.0], [500.0, 0.0]]];
        let rail_refs: Vec<&[[f64; 2]]> = rail.iter().map(Vec::as_slice).collect();
        // Waterway entirely west of the plot: no shipping access.
        let water = [vec![[-500.0, -500.0], [-500.0, 500.0]]];
        let water_refs: Vec<&[[f64; 2]]> = water.iter().map(Vec::as_slice).collect();
        assert_eq!(
            transport_access_for_plot(&rail_refs, &water_refs, [0.0, 0.0], [100.0, 100.0]),
            CityClaimAccess::new(true, false)
        );
        // A waterway crossing the plot with both vertices outside gives shipping access;
        // touching the plot boundary counts as access.
        let water_crossing = [vec![[100.0, -300.0], [100.0, 300.0]]];
        let water_crossing_refs: Vec<&[[f64; 2]]> =
            water_crossing.iter().map(Vec::as_slice).collect();
        assert_eq!(
            transport_access_for_plot(&[], &water_crossing_refs, [0.0, 0.0], [100.0, 100.0]),
            CityClaimAccess::new(false, true)
        );
        // Routes near a different city plot give that city no access; names are irrelevant.
        assert_eq!(
            transport_access_for_plot(&rail_refs, &water_refs, [1000.0, 0.0], [100.0, 100.0]),
            CityClaimAccess::default()
        );
        // Rail and water both crossing the plot give both indicators.
        let water_same_plot = [vec![[0.0, -300.0], [0.0, 300.0]]];
        let water_same_refs: Vec<&[[f64; 2]]> = water_same_plot.iter().map(Vec::as_slice).collect();
        assert_eq!(
            transport_access_for_plot(&rail_refs, &water_same_refs, [0.0, 0.0], [100.0, 100.0]),
            CityClaimAccess::new(true, true)
        );
    }

    #[test]
    fn content_fingerprint_tracks_registry_rows() {
        let empty = ClaimRatingRegistry::new();
        let mut first = ClaimRatingRegistry::new();
        first
            .insert(record("superflat", &[(7, ratings(1, 0, 2, 0))]))
            .expect("template accepted");
        let mut same = ClaimRatingRegistry::new();
        same.insert(record("superflat", &[(7, ratings(1, 0, 2, 0))]))
            .expect("template accepted");
        let mut changed_rating = ClaimRatingRegistry::new();
        changed_rating
            .insert(record("superflat", &[(7, ratings(3, 0, 2, 0))]))
            .expect("template accepted");
        let mut changed_footprint = ClaimRatingRegistry::new();
        let mut row = record("superflat", &[(7, ratings(1, 0, 2, 0))]);
        row.cities[0].icon_width_fraction = 1.0;
        changed_footprint.insert(row).expect("template accepted");
        let mut changed_access = ClaimRatingRegistry::new();
        let mut row = record("superflat", &[(7, ratings(1, 0, 2, 0))]);
        row.cities[0].access = CityClaimAccess::new(true, false);
        changed_access.insert(row).expect("template accepted");
        let mut changed_key = ClaimRatingRegistry::new();
        let mut row = record("superflat", &[(7, ratings(1, 0, 2, 0))]);
        row.cities[0].name_key = "city.other.name".to_string();
        changed_key.insert(row).expect("template accepted");
        assert_ne!(empty.content_fingerprint(), first.content_fingerprint());
        assert_eq!(first.content_fingerprint(), same.content_fingerprint());
        assert_ne!(
            first.content_fingerprint(),
            changed_rating.content_fingerprint()
        );
        assert_ne!(
            first.content_fingerprint(),
            changed_footprint.content_fingerprint()
        );
        assert_ne!(
            first.content_fingerprint(),
            changed_access.content_fingerprint()
        );
        assert_ne!(
            first.content_fingerprint(),
            changed_key.content_fingerprint()
        );
    }

    #[test]
    fn limits_reject_fail_closed() {
        let mut registry = ClaimRatingRegistry::new();
        assert_eq!(
            registry.insert(record("dup", &[(1, ratings(1, 0, 0, 0))])),
            Ok(())
        );
        assert_eq!(
            registry.insert(record("dup", &[(2, ratings(1, 0, 0, 0))])),
            Err(ClaimOverlayRejection::DuplicateTemplate)
        );
        // First-wins: the row and its city remain the first insertion.
        assert_eq!(registry.templates()[0].cities[0].city_uid, 1);

        let too_many_cities: Vec<(u32, ClaimRatings)> = (0..=MAX_CLAIM_OVERLAY_CITIES as u32)
            .map(|uid| (uid, ratings(1, 0, 0, 0)))
            .collect();
        let big = build_template_record(
            "big",
            "region.test.name",
            "region.test.description",
            too_many_cities.iter().map(|(uid, values)| {
                (
                    *uid,
                    "city.test.name",
                    "city.test.desc",
                    *values,
                    0.125,
                    0.125,
                    8192,
                    CityClaimAccess::default(),
                )
            }),
        );
        assert!(big.is_none(), "over city cap must fail closed");

        let mut full = ClaimRatingRegistry::new();
        for index in 0..MAX_CLAIM_OVERLAY_TEMPLATES {
            full.insert(record(
                &format!("t{index}"),
                &[(index as u32, ratings(0, 0, 0, 0))],
            ))
            .expect("under cap");
        }
        assert_eq!(
            full.insert(record("overflow", &[(1, ratings(0, 0, 0, 0))])),
            Err(ClaimOverlayRejection::TemplateLimit)
        );
    }

    #[test]
    fn registry_accepts_more_than_64_templates_and_honors_configured_cap() {
        let mut registry = ClaimRatingRegistry::new();
        assert!(registry.max_templates() > 64);
        for index in 0..128u32 {
            registry
                .insert(record(
                    &format!("t{index}"),
                    &[(index, ratings(1, 2, 3, 4))],
                ))
                .expect("more than the old 64-template cap must fit");
        }
        assert_eq!(registry.len(), 128);
        let payload = registry.overlay_payload().expect("non-empty payload");
        assert_eq!(payload.templates.len(), 128);
        assert_eq!(payload.templates[127].template, "t127");

        let mut capped = ClaimRatingRegistry::with_max_templates(2);
        assert_eq!(capped.max_templates(), 2);
        assert!(
            capped
                .insert(record("a", &[(1, ratings(0, 0, 0, 0))]))
                .is_ok()
        );
        assert!(
            capped
                .insert(record("b", &[(2, ratings(0, 0, 0, 0))]))
                .is_ok()
        );
        assert_eq!(
            capped.insert(record("c", &[(3, ratings(0, 0, 0, 0))])),
            Err(ClaimOverlayRejection::TemplateLimit)
        );

        assert_eq!(
            claim_overlay_max_templates_from(None),
            MAX_CLAIM_OVERLAY_TEMPLATES
        );
        assert_eq!(
            claim_overlay_max_templates_from(Some("invalid")),
            MAX_CLAIM_OVERLAY_TEMPLATES
        );
        assert_eq!(claim_overlay_max_templates_from(Some("512")), 512);
        assert_eq!(
            claim_overlay_max_templates_from(Some("0")),
            MIN_CLAIM_OVERLAY_TEMPLATES
        );
        assert_eq!(
            claim_overlay_max_templates_from(Some("999999")),
            MAX_CLAIM_OVERLAY_CITIES
        );
    }

    #[test]
    fn build_template_record_requires_a_template_and_at_least_one_city() {
        assert!(
            build_template_record(
                "",
                "r",
                "d",
                [(
                    1,
                    "c",
                    "d",
                    ratings(1, 0, 0, 0),
                    0.125,
                    0.125,
                    2048,
                    CityClaimAccess::default()
                )]
            )
            .is_none()
        );
        assert!(
            build_template_record(
                &"t".repeat(MAX_TEMPLATE_NAME_BYTES + 1),
                "r",
                "d",
                [(
                    1,
                    "c",
                    "d",
                    ratings(1, 0, 0, 0),
                    0.125,
                    0.125,
                    2048,
                    CityClaimAccess::default()
                )]
            )
            .is_none()
        );
        assert!(
            build_template_record(
                "empty",
                "r",
                "d",
                std::iter::empty::<ClaimCityRowInput<'_>>()
            )
            .is_none()
        );
        let row = build_template_record(
            "ok",
            "r",
            "d",
            [(
                5,
                "c",
                "d",
                ratings(1, 2, 3, 0),
                0.25,
                0.5,
                4096,
                CityClaimAccess::default(),
            )],
        )
        .expect("valid row");
        assert_eq!(row.template, "ok");
        assert_eq!(row.city_count(), 1);
        assert_eq!(row.cities[0].ratings.rating(DepositKind::Oil), 3);
        assert_eq!(row.cities[0].icon_width_fraction, 0.25);
        assert_eq!(row.cities[0].icon_height_fraction, 0.5);
        assert_eq!(row.cities[0].city_extent_meters, 4096);
    }
}
