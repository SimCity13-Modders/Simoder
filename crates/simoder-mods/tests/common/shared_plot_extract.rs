#![forbid(unsafe_code)]

//! Retail-extract-to-`shared-plot.toml` converter (test/authoring support; EGB removal).
//!
//! The converter is authoring tooling: it turns a local Confluence retail extract into the
//! strict `shared-plot.toml` declaration that the shipped `simoder-mods` validator/plan hook
//! consumes. It deliberately lives in test support rather than in the shipped crate: the host
//! artifact carries only the declaration schema, validation and synthesis, while retail-extract
//! authoring belongs to DevTools/conversion tooling.
//!
//! The emitted document contains coordinates, rotations, ratings and control words only; no EA
//! unit-record bytes and no raw unit-family ids are authored.

use std::collections::BTreeMap;

use serde_json::Value as JsonValue;
use simoder_mods::schema4::{
    ClaimRatings, SharedPlotCityContext, SharedPlotGreatWorkContext, SharedPlotMarker,
    SharedPlotPairDeclaration, SharedPlotPairMarkerDeclaration,
};
use thiserror::Error;

/// Conversion failure for the retail-extract-to-declaration converter.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SharedPlotConversionError {
    /// A required extract field is missing or malformed.
    #[error("missing or malformed '{0}' in the retail extract")]
    Extract(&'static str),
    /// An anchor/city uid has no declared city folder name.
    #[error("city uid {0} has no declared city folder name")]
    UnknownCity(u32),
}

fn json_number(value: &JsonValue, what: &'static str) -> Result<f64, SharedPlotConversionError> {
    value
        .as_f64()
        .ok_or(SharedPlotConversionError::Extract(what))
}

fn json_vec3(value: &JsonValue, what: &'static str) -> Result<[f32; 3], SharedPlotConversionError> {
    let items = value
        .as_array()
        .ok_or(SharedPlotConversionError::Extract(what))?;
    if items.len() != 3 {
        return Err(SharedPlotConversionError::Extract(what));
    }
    Ok([
        json_number(&items[0], what)? as f32,
        json_number(&items[1], what)? as f32,
        json_number(&items[2], what)? as f32,
    ])
}

fn json_vec9(value: &JsonValue, what: &'static str) -> Result<[f32; 9], SharedPlotConversionError> {
    let items = value
        .as_array()
        .ok_or(SharedPlotConversionError::Extract(what))?;
    if items.len() != 9 {
        return Err(SharedPlotConversionError::Extract(what));
    }
    let mut rotation = [0.0_f32; 9];
    for (index, item) in items.iter().enumerate() {
        rotation[index] = json_number(item, what)? as f32;
    }
    Ok(rotation)
}

fn json_u32(value: &JsonValue, what: &'static str) -> Result<u32, SharedPlotConversionError> {
    value
        .as_u64()
        .and_then(|value| u32::try_from(value).ok())
        .ok_or(SharedPlotConversionError::Extract(what))
}

fn json_hex_u32(value: &JsonValue, what: &'static str) -> Result<u32, SharedPlotConversionError> {
    let text = value
        .as_str()
        .ok_or(SharedPlotConversionError::Extract(what))?;
    let digits = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("0X"))
        .unwrap_or(text);
    u32::from_str_radix(digits, 16).map_err(|_| SharedPlotConversionError::Extract(what))
}

fn json_marker(
    value: &JsonValue,
    what: &'static str,
) -> Result<SharedPlotMarker, SharedPlotConversionError> {
    Ok(SharedPlotMarker {
        position: json_vec3(
            value
                .get("position")
                .ok_or(SharedPlotConversionError::Extract(what))?,
            what,
        )?,
        rotation: json_vec9(
            value
                .get("rotation")
                .ok_or(SharedPlotConversionError::Extract(what))?,
            what,
        )?,
    })
}

fn json_pair_marker(
    value: &JsonValue,
    what: &'static str,
) -> Result<SharedPlotPairMarkerDeclaration, SharedPlotConversionError> {
    let marker = json_marker(value, what)?;
    let control = value
        .get("control16")
        .and_then(JsonValue::as_array)
        .ok_or(SharedPlotConversionError::Extract(what))?;
    let control_word1 = control
        .get(1)
        .ok_or(SharedPlotConversionError::Extract(what))
        .and_then(|value| json_hex_u32(value, what))?;
    Ok(SharedPlotPairMarkerDeclaration {
        position: marker.position,
        rotation: marker.rotation,
        control_word1,
    })
}

fn json_trade_family(value: &JsonValue) -> Result<u8, SharedPlotConversionError> {
    let label = value
        .as_str()
        .ok_or(SharedPlotConversionError::Extract("trade_link_family"))?;
    let suffix = label
        .strip_prefix("trade_link_")
        .ok_or(SharedPlotConversionError::Extract("trade_link_family"))?;
    let code = u8::from_str_radix(suffix, 16)
        .map_err(|_| SharedPlotConversionError::Extract("trade_link_family"))?;
    code.checked_sub(0xC8)
        .filter(|family| *family < 8)
        .ok_or(SharedPlotConversionError::Extract("trade_link_family"))
}

fn fmt_f32(value: f32) -> String {
    if value == 0.0 && value.is_sign_negative() {
        "0.0".to_string()
    } else {
        format!("{value:?}")
    }
}

fn fmt_vec(values: &[f32]) -> String {
    let parts: Vec<String> = values.iter().map(|value| fmt_f32(*value)).collect();
    format!("[{}]", parts.join(", "))
}

fn fmt_marker(marker: &SharedPlotMarker) -> String {
    format!(
        "{{ position = {}, rotation = {} }}",
        fmt_vec(&marker.position),
        fmt_vec(&marker.rotation)
    )
}

fn fmt_pair_marker(marker: &SharedPlotPairMarkerDeclaration) -> String {
    format!(
        "{{ position = {}, rotation = {}, controlWord1 = {} }}",
        fmt_vec(&marker.position),
        fmt_vec(&marker.rotation),
        marker.control_word1
    )
}

/// Convert one Confluence retail extract (`confluence-retail69-extracted.json`) into the
/// `shared-plot.toml` declaration text for a custom region.
///
/// `city_names` maps each retail city uid (anchor uid) to the custom region's city folder name;
/// `great_work_id` must equal the region's `[[map.greatWorks]].id` (the extract's Great Work
/// metadata does not carry the authored id). The mapping is:
///
/// - anchors (`[ANCHORS-CONTRACT.md]` §4): position Z → `anchorZ`, `EAFB3FE5 != 0` → `active`;
/// - `0x7C69400A` route controller connected to the anchor → `routeControllerZ`;
/// - `0x0F20FF22`/`0x363A4DA9`/`0x30360939` units grouped by their anchor connection;
/// - Great Work site placement, `road_access_vertex`, DA9 support anchor connections → component;
/// - ordered pairs + `0x788D6BB9`/`0x8C7E80A3`/`0xCAC06CD9` auxiliaries + `0xEBC3754D` shadow
///   control word; `trade_link_C*` suffix maps to family `code - 0xC8`;
/// - the two `0x53EC1697` units (slot order) → `roadAuxTail`.
///
/// # Errors
///
/// Returns [`SharedPlotConversionError::Extract`] when a required extract field is absent or
/// malformed, or [`SharedPlotConversionError::UnknownCity`] when an anchor uid has no city name.
pub fn shared_plot_toml_from_retail_extract(
    extract: &JsonValue,
    city_names: &BTreeMap<u32, String>,
    great_work_id: &str,
) -> Result<String, SharedPlotConversionError> {
    let units = extract
        .get("region_state")
        .and_then(|state| state.get("units"))
        .and_then(JsonValue::as_array)
        .ok_or(SharedPlotConversionError::Extract("region_state.units"))?;
    let anchors = extract
        .get("anchors")
        .and_then(JsonValue::as_array)
        .ok_or(SharedPlotConversionError::Extract("anchors"))?;
    let approaches = extract
        .get("approaches")
        .ok_or(SharedPlotConversionError::Extract("approaches"))?;

    // Anchor slot -> uid, uid -> anchor z and EAFB3FE5 active flag.
    let mut slot_to_uid: BTreeMap<u32, u32> = BTreeMap::new();
    let mut anchor_z: BTreeMap<u32, f32> = BTreeMap::new();
    let mut active: BTreeMap<u32, bool> = BTreeMap::new();
    for anchor in anchors {
        let slot = json_u32(
            anchor
                .get("slot")
                .ok_or(SharedPlotConversionError::Extract("anchors.slot"))?,
            "anchors.slot",
        )?;
        let uid = json_u32(
            anchor
                .get("uid")
                .ok_or(SharedPlotConversionError::Extract("anchors.uid"))?,
            "anchors.uid",
        )?;
        let position = json_vec3(
            anchor
                .get("position")
                .ok_or(SharedPlotConversionError::Extract("anchors.position"))?,
            "anchors.position",
        )?;
        let eafb = anchor
            .get("bins")
            .and_then(JsonValue::as_array)
            .and_then(|bins| {
                bins.iter().find(|bin| {
                    bin.get(0)
                        .and_then(JsonValue::as_str)
                        .is_some_and(|key| key.eq_ignore_ascii_case("0xEAFB3FE5"))
                })
            })
            .and_then(|bin| bin.get(1))
            .and_then(JsonValue::as_i64)
            .unwrap_or(0);
        slot_to_uid.insert(slot, uid);
        anchor_z.insert(uid, position[2]);
        active.insert(uid, eafb != 0);
    }
    if slot_to_uid.is_empty() {
        return Err(SharedPlotConversionError::Extract("anchors"));
    }

    // Route controller Z per anchor: the 7C69400A unit connected to that anchor slot.
    let mut route_controller_z: BTreeMap<u32, f32> = BTreeMap::new();
    for unit in units {
        if unit.get("id").and_then(JsonValue::as_str) != Some("0x7C69400A") {
            continue;
        }
        let position = json_vec3(
            unit.get("position")
                .ok_or(SharedPlotConversionError::Extract(
                    "route controller position",
                ))?,
            "route controller position",
        )?;
        if let Some(connections) = unit.get("connections").and_then(JsonValue::as_array) {
            for connection in connections {
                if let Some(slot) = connection
                    .as_u64()
                    .and_then(|slot| u32::try_from(slot).ok())
                    && let Some(uid) = slot_to_uid.get(&slot)
                {
                    route_controller_z.entry(*uid).or_insert(position[2]);
                }
            }
        }
    }

    // Road markers grouped by their anchor uid.
    let mut approaches_by_uid: BTreeMap<u32, Vec<SharedPlotMarker>> = BTreeMap::new();
    let mut junctions_by_uid: BTreeMap<u32, Vec<SharedPlotMarker>> = BTreeMap::new();
    let mut interchange_by_uid: BTreeMap<u32, SharedPlotMarker> = BTreeMap::new();
    for (key, target) in [
        ("approach_markers_0F20FF22", &mut approaches_by_uid),
        ("junction_markers_363A4DA9", &mut junctions_by_uid),
    ] {
        let records = approaches
            .get(key)
            .and_then(JsonValue::as_array)
            .ok_or(SharedPlotConversionError::Extract("approach markers"))?;
        for record in records {
            let anchor_slot = record
                .get("connections")
                .and_then(JsonValue::as_array)
                .and_then(|connections| connections.first())
                .and_then(JsonValue::as_u64)
                .and_then(|slot| u32::try_from(slot).ok())
                .ok_or(SharedPlotConversionError::Extract(
                    "marker anchor connection",
                ))?;
            let uid = *slot_to_uid
                .get(&anchor_slot)
                .ok_or(SharedPlotConversionError::Extract(
                    "marker anchor connection",
                ))?;
            target
                .entry(uid)
                .or_default()
                .push(json_marker(record, "approach marker")?);
        }
    }
    if let Some(records) = approaches
        .get("interchange_markers_30360939")
        .and_then(JsonValue::as_array)
    {
        for record in records {
            let anchor_slot = record
                .get("connections")
                .and_then(JsonValue::as_array)
                .and_then(|connections| connections.first())
                .and_then(JsonValue::as_u64)
                .and_then(|slot| u32::try_from(slot).ok())
                .ok_or(SharedPlotConversionError::Extract(
                    "interchange anchor connection",
                ))?;
            let uid = *slot_to_uid
                .get(&anchor_slot)
                .ok_or(SharedPlotConversionError::Extract(
                    "interchange anchor connection",
                ))?;
            interchange_by_uid.insert(uid, json_marker(record, "interchange marker")?);
        }
    }

    // Great Work: site placement, access vertex, component cities from the site connections.
    let great_works = extract
        .get("great_works")
        .ok_or(SharedPlotConversionError::Extract("great_works"))?;
    let site = great_works
        .get("site_units_0EAA3965")
        .and_then(JsonValue::as_array)
        .and_then(|sites| sites.first())
        .ok_or(SharedPlotConversionError::Extract(
            "great_works.site_units_0EAA3965",
        ))?;
    let site_rotation = json_vec9(
        site.get("rotation")
            .ok_or(SharedPlotConversionError::Extract("great work rotation"))?,
        "great work rotation",
    )?;
    let access_position = json_vec3(
        great_works
            .get("road_access_vertex")
            .ok_or(SharedPlotConversionError::Extract(
                "great_works.road_access_vertex",
            ))?,
        "great_works.road_access_vertex",
    )?;
    let supports = great_works
        .get("support_units_DA9FC2BA")
        .and_then(JsonValue::as_array)
        .and_then(|supports| supports.first())
        .ok_or(SharedPlotConversionError::Extract(
            "great_works.support_units_DA9FC2BA",
        ))?;
    let access_rotation = json_vec9(
        supports
            .get("rotation")
            .ok_or(SharedPlotConversionError::Extract(
                "great work access rotation",
            ))?,
        "great work access rotation",
    )?;
    let mut component_uids: Vec<u32> = Vec::new();
    if let Some(connections) = site.get("connections").and_then(JsonValue::as_array) {
        for connection in connections {
            if let Some(slot) = connection
                .as_u64()
                .and_then(|slot| u32::try_from(slot).ok())
                && let Some(uid) = slot_to_uid.get(&slot)
                && !component_uids.contains(uid)
            {
                component_uids.push(*uid);
            }
        }
    }
    component_uids.sort_unstable();

    // 53EC1697 road-aux tail positions in slot order.
    let mut tail: Vec<(u32, [f32; 3])> = Vec::new();
    for unit in units {
        if unit.get("id").and_then(JsonValue::as_str) != Some("0x53EC1697") {
            continue;
        }
        let slot = json_u32(
            unit.get("slot")
                .ok_or(SharedPlotConversionError::Extract("53EC1697 slot"))?,
            "53EC1697 slot",
        )?;
        let position = json_vec3(
            unit.get("position")
                .ok_or(SharedPlotConversionError::Extract("53EC1697 position"))?,
            "53EC1697 position",
        )?;
        tail.push((slot, position));
    }
    tail.sort_by_key(|(slot, _)| *slot);
    if tail.len() != 2 {
        return Err(SharedPlotConversionError::Extract("53EC1697 tail"));
    }

    // Ordered pairs with their aux markers and shadow control word.
    let ordered = extract
        .get("pairs")
        .and_then(|pairs| pairs.get("ordered_pairs"))
        .and_then(JsonValue::as_array)
        .ok_or(SharedPlotConversionError::Extract("pairs.ordered_pairs"))?;
    let mut pairs = Vec::with_capacity(ordered.len());
    for pair in ordered {
        let from_uid = json_u32(
            pair.get("from_city_uid")
                .ok_or(SharedPlotConversionError::Extract("pair from_city_uid"))?,
            "pair from_city_uid",
        )?;
        let to_uid = json_u32(
            pair.get("to_city_uid")
                .ok_or(SharedPlotConversionError::Extract("pair to_city_uid"))?,
            "pair to_city_uid",
        )?;
        let from = city_names
            .get(&from_uid)
            .ok_or(SharedPlotConversionError::UnknownCity(from_uid))?
            .clone();
        let to = city_names
            .get(&to_uid)
            .ok_or(SharedPlotConversionError::UnknownCity(to_uid))?
            .clone();
        let trade_family = json_trade_family(
            pair.get("trade_link_family")
                .ok_or(SharedPlotConversionError::Extract("pair trade_link_family"))?,
        )?;
        let pair_z = json_vec3(
            pair.get("pair_marker")
                .and_then(|marker| marker.get("position"))
                .ok_or(SharedPlotConversionError::Extract("pair marker position"))?,
            "pair marker position",
        )?[2];
        let aux = pair
            .get("aux")
            .and_then(JsonValue::as_array)
            .ok_or(SharedPlotConversionError::Extract("pair aux"))?;
        let find_aux = |id: &str| -> Result<&JsonValue, SharedPlotConversionError> {
            aux.iter()
                .find(|marker| marker.get("id").and_then(JsonValue::as_str) == Some(id))
                .ok_or(SharedPlotConversionError::Extract("pair aux marker"))
        };
        let marker_1 = json_pair_marker(find_aux("0x788D6BB9")?, "aux 0x788D6BB9")?;
        let marker_2 = json_pair_marker(find_aux("0x8C7E80A3")?, "aux 0x8C7E80A3")?;
        let marker_3 = json_pair_marker(find_aux("0xCAC06CD9")?, "aux 0xCAC06CD9")?;
        let shadow = pair
            .get("partner_shadow")
            .and_then(JsonValue::as_array)
            .and_then(|shadows| {
                shadows.iter().find(|marker| {
                    marker.get("id").and_then(JsonValue::as_str) == Some("0xEBC3754D")
                })
            })
            .ok_or(SharedPlotConversionError::Extract("pair partner_shadow"))?;
        let shadow_control_word1 = shadow
            .get("control16")
            .and_then(JsonValue::as_array)
            .and_then(|control| control.get(1))
            .ok_or(SharedPlotConversionError::Extract(
                "pair partner_shadow control16",
            ))
            .and_then(|value| json_hex_u32(value, "pair partner_shadow control16"))?;
        pairs.push(SharedPlotPairDeclaration {
            from,
            to,
            trade_family,
            pair_z,
            marker_1,
            marker_2,
            marker_3,
            shadow_control_word1,
        });
    }

    // Emit the document in city-name order (binding lexical order).
    let mut ordered_cities: Vec<(&String, u32)> =
        city_names.iter().map(|(uid, name)| (name, *uid)).collect();
    ordered_cities.sort_by(|left, right| left.0.cmp(right.0));
    let mut lines: Vec<String> = vec![
        "# Shared-plot region-unit declaration (EGB removal WP1/WP2), generated by the retail-extract converter.".to_string(),
        "# Coordinates are region-space metres (origin at the region centre); rotations are row-major 3x3.".to_string(),
        "# No .egb artifact is required: plan.rs turns this document into the shared-plot region unit table.".to_string(),
        format!(
            "roadAuxTail = [{}, {}]",
            fmt_vec(&tail[0].1),
            fmt_vec(&tail[1].1)
        ),
        String::new(),
    ];
    for (name, uid) in &ordered_cities {
        let z = *anchor_z
            .get(uid)
            .ok_or(SharedPlotConversionError::Extract("anchor z"))?;
        let route_z = *route_controller_z
            .get(uid)
            .ok_or(SharedPlotConversionError::Extract("route controller"))?;
        let city_active = *active
            .get(uid)
            .ok_or(SharedPlotConversionError::Extract("anchor active flag"))?;
        let city_approaches = approaches_by_uid.get(uid).map(Vec::as_slice).unwrap_or(&[]);
        let city_junctions = junctions_by_uid.get(uid).map(Vec::as_slice).unwrap_or(&[]);
        lines.push("[[cities]]".to_string());
        lines.push(format!("city = \"{name}\""));
        lines.push(format!("anchorZ = {}", fmt_f32(z)));
        lines.push(format!("routeControllerZ = {}", fmt_f32(route_z)));
        lines.push(format!("active = {city_active}"));
        lines.push(format!(
            "approaches = [{}]",
            city_approaches
                .iter()
                .map(fmt_marker)
                .collect::<Vec<_>>()
                .join(", ")
        ));
        lines.push(format!(
            "junctions = [{}]",
            city_junctions
                .iter()
                .map(fmt_marker)
                .collect::<Vec<_>>()
                .join(", ")
        ));
        if let Some(interchange) = interchange_by_uid.get(uid) {
            lines.push(format!("interchange = {}", fmt_marker(interchange)));
        }
        lines.push(String::new());
    }
    let site_position = json_vec3(
        site.get("position")
            .ok_or(SharedPlotConversionError::Extract("great work position"))?,
        "great work position",
    )?;
    lines.push("[[greatWorks]]".to_string());
    lines.push(format!("id = \"{great_work_id}\""));
    lines.push(format!("zMeters = {}", fmt_f32(site_position[2])));
    lines.push(format!("rotation = {}", fmt_vec(&site_rotation)));
    lines.push(format!("accessPosition = {}", fmt_vec(&access_position)));
    lines.push(format!("accessRotation = {}", fmt_vec(&access_rotation)));
    let component_names: Vec<String> = component_uids
        .iter()
        .filter_map(|uid| city_names.get(uid).cloned())
        .collect();
    lines.push(format!(
        "componentCities = [{}]",
        component_names
            .iter()
            .map(|name| format!("\"{name}\""))
            .collect::<Vec<_>>()
            .join(", ")
    ));
    lines.push(String::new());
    for pair in &pairs {
        lines.push("[[pairs]]".to_string());
        lines.push(format!("from = \"{}\"", pair.from));
        lines.push(format!("to = \"{}\"", pair.to));
        lines.push(format!("tradeFamily = {}", pair.trade_family));
        lines.push(format!("pairZ = {}", fmt_f32(pair.pair_z)));
        lines.push(format!("marker1 = {}", fmt_pair_marker(&pair.marker_1)));
        lines.push(format!("marker2 = {}", fmt_pair_marker(&pair.marker_2)));
        lines.push(format!("marker3 = {}", fmt_pair_marker(&pair.marker_3)));
        lines.push(format!(
            "shadowControlWord1 = {}",
            pair.shadow_control_word1
        ));
        lines.push(String::new());
    }
    Ok(lines.join("\n"))
}

/// Retail 69 city uids in binding (folder) order.
pub const CITY_UIDS: [u32; 5] = [1026, 1027, 1028, 1029, 1030];

/// Retail 69 city centres `(x, y)` in region metres (`[[map.cities]]`).
pub const CITY_XY: [(f32, f32); 5] = [
    (-1536.0, 2560.0),
    (1024.0, 760.0),
    (2550.0, -1856.0),
    (0.0, -2584.0),
    (-2560.0, -1656.0),
];

/// Retail 69 anchor deposit ratings in binding order: `(coal, ore, oil, water)`.
pub const CITY_RATINGS: [(u8, u8, u8, u8); 5] = [
    (2, 3, 1, 2),
    (3, 2, 0, 2),
    (0, 0, 0, 3),
    (3, 1, 3, 2),
    (2, 3, 2, 3),
];

/// Plan-hook city contexts for the tracked Confluence-5 declaration (retail 69 binding facts).
pub fn canonical_city_contexts() -> Vec<SharedPlotCityContext> {
    CITY_UIDS
        .iter()
        .enumerate()
        .map(|(index, uid)| {
            let (x_meters, y_meters) = CITY_XY[index];
            let (coal, ore, oil, water) = CITY_RATINGS[index];
            SharedPlotCityContext {
                city: format!("city-{uid}"),
                uid: *uid,
                x_meters,
                y_meters,
                deposit_ratings: ClaimRatings {
                    coal,
                    ore,
                    oil,
                    water,
                },
            }
        })
        .collect()
}

/// Plan-hook Great Work context for the tracked Confluence-5 declaration.
pub fn canonical_great_work() -> SharedPlotGreatWorkContext {
    SharedPlotGreatWorkContext {
        id: "gw1".to_string(),
        site_uid: 1032,
        x_meters: 2684.0,
        y_meters: 2773.0,
    }
}
