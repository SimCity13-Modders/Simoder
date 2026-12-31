#![forbid(unsafe_code)]

//! Entry-plan construction for the Schema 4 in-memory synthesis first slice.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde_json::{Map as JsonMap, Value as JsonValue};
use simoder_core::{Digest as _, Sha256, Tgi};

use crate::{assets, config};

use crate::region_manifest::derive_secondary_sides;
use crate::schema4::cache::{EntryOrigin, sha256_hex};
use crate::schema4::raster::{
    REGION_TERRAIN_FIELD_PX, decode_eco_png, decode_l16_png, resolve_authored_raster,
};
use crate::schema4::support::validate_asset_path;
use crate::schema4::{ClaimRatings, DepositKind, RETAIL_MAX_CLAIM_RATING};

use super::city_image::{cover_city_zoom, derive_city_zoom};
use super::{CitySource, RegionSource};
use crate::schema4::RegionMap;

use super::*;

/// Domain tag separating Schema 4 planned-entry instance hashes from every other hash.
const ENTRY_INSTANCE_DOMAIN: &[u8] = b"simoder.schema4.entry.v1\0";
/// Build the deterministic entry plan for one region without writing package bytes.
///
/// Exposed so validators and tests can inspect the planned entries and derived artifacts before
/// any DBPF serialization; [`SynthesisPlan::package_bytes`] produces the bytes.
///
/// # Errors
///
/// Returns [`SynthesisError`] for a missing required asset (a referenced image or installed game
/// data), an unsafe path, or a duplicate role/city entry. City height is derived from the region
/// `terrain.png`; there is no per-city height asset.
pub fn plan_region(
    mod_directory: &Path,
    region: &RegionSource,
) -> Result<SynthesisPlan, SynthesisError> {
    plan_region_with_binding(
        mod_directory,
        region,
        &super::SynthesisBinding::defaults_for(region),
    )
}

/// Plan `region` with an explicit allocated environment/uid binding (mount path; see
/// [`super::SynthesisBinding`]). The binding must cover every region city exactly once and carry
/// one allocated Great Work site uid per declared slot (allocation reserves them after the
/// region's city uids); the uids are validated fail-closed before any entry is planned.
pub fn plan_region_with_binding(
    mod_directory: &Path,
    region: &RegionSource,
    binding: &super::SynthesisBinding,
) -> Result<SynthesisPlan, SynthesisError> {
    let retail = &RetailTemplate::for_region(&region.name);
    let single_city = region.cities.len() == 1;
    // Validate the allocated identity binding against the region cities and index it in city
    // order; the single-city plan uses `bound[0]`.
    let bound = binding.bind_for(region)?;
    // Great Work site uids are allocation-owned and threaded through the binding (default
    // binding: first city uid + city count + slot index, reproducing Vanilla Caspiar 1026..=1031
    // cities and 1032/1033 slots).
    let great_work_uids = binding.bind_great_work_uids(region, &bound)?;
    let internal_unit_uid_base = binding.internal_unit_uid_base()?;
    let region_label = format!("{}/{}", config::REGION_FORMAT_REGIONS_DIR_NAME, region.name);
    let region_dir = mod_directory
        .join(config::REGION_FORMAT_REGIONS_DIR_NAME)
        .join(&region.name);
    let mut entries: Vec<PlannedEntry> = Vec::new();
    let mut derived: Vec<DerivedArtifact> = Vec::new();
    // Region-scale terrain field: fixed 4096² L16 field encoded into the 341 F0 tiles.
    // Canonical `terrain.png`; legacy `.raster` alias accepted (both → error; validation already
    // fails closed with `ambiguous-raster`). The authored `terrain.png` is south-first (row 0 =
    // south edge, the engine F0 order) and is encoded row-preserving; the same south-first field
    // derives each city's F0 crop and anchor height (`CityTerrain`).
    let region_terrain = resolve_authored_raster(&region_dir, "terrain").map_err(|ambiguous| {
        SynthesisError::Raster(format!(
            "both '{}' and '{}' exist for the region terrain raster",
            ambiguous.canonical, ambiguous.legacy
        ))
    })?;
    let mut region_terrain_south: Option<Vec<u16>> = None;
    let mut region_field: Option<Vec<u16>> = None;
    let region_supplied = if let Some(terrain) = region_terrain {
        let region_terrain_path = format!("{region_label}/{}", terrain.file_name);
        let region_terrain_file = terrain.path;
        let bytes = read_asset(mod_directory, &region_terrain_path, "region.terrain")?;
        let digest = sha256_hex(&bytes);
        let words = decode_l16_png(
            &region_terrain_file,
            REGION_TERRAIN_FIELD_PX,
            &region_terrain_path,
        )
        .map_err(|error| SynthesisError::Raster(error.to_string()))?;
        let pyramid = f0_pyramid(&words)?;
        for tile in pyramid.tiles {
            entries.push(supplied_entry(
                retail,
                single_city,
                EntryRole::RegionTerrain {
                    instance: tile.instance,
                    level: tile.level,
                    x: tile.x,
                    y: tile.y,
                },
                tile.bytes,
                None,
            ));
        }
        region_terrain_south = Some(words.clone());
        region_field = Some(words);
        Some(digest)
    } else {
        None
    };
    derived.push(DerivedArtifact {
        role: DerivedRole::RegionTerrain,
        algorithm: REGION_TERRAIN_ALGORITHM,
        supplied_digest: region_supplied,
    });
    // City terrain derived from the region field: F0 words (south-first), anchor elevation and
    // state EcoMap source. A region without terrain keeps the flat 5696 / -846 m city terrain.
    let city_terrains: Vec<CityTerrain> = region
        .cities
        .iter()
        .map(|city| {
            let (x, y) = region
                .map
                .as_ref()
                .and_then(|map| map.cities.iter().find(|entry| entry.city == city.name))
                .map(|entry| (entry.x_meters, entry.y_meters))
                .unwrap_or((0.0, 0.0));
            derive_city_terrain(
                region_terrain_south.as_deref(),
                x,
                y,
                city.width_meters,
                city.height_meters,
            )
            .map_err(|error| SynthesisError::Raster(error.to_string()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    // City placements in binding order (region-map metres, box half extents and effective deposit
    // ratings) for region/city EGB synthesis.
    let city_placements = region_city_placements(region, &bound, &city_terrains)?;
    // Confluence-shaped shared-plot regions (five 2 km cities, one Great Work, canonical retail
    // geometry) REQUIRE the runtime EP1 bootstrap city states: extraction, the bijective CityBox
    // match and the EP1 geometry validation all fail closed with `Ep1CityBootstrap`. Only
    // genuinely non-Confluence shapes keep the generic synthesized city tail.
    let (ep1_states, ep1_bootstrap) =
        if is_confluence_shape(region, &city_placements, &great_work_uids) {
            let (templates, states) = super::confluence_templates().map_err(|error| {
                SynthesisError::Ep1CityBootstrap(format!(
                    "cannot load the EP1 Confluence region-shape/city-state templates: {error}"
                ))
            })?;
            let bootstrap = super::match_confluence_city_states(
                &states,
                &templates.confluence,
                &city_placements,
                &bound,
                &great_work_uids,
            )
            .map_err(|error| {
                SynthesisError::Ep1CityBootstrap(format!(
                    "Confluence layout does not match the EP1 bootstrap: {error}"
                ))
            })?;
            super::validate_confluence_geometry(
                region,
                &city_placements,
                &bound,
                &bootstrap,
                &states,
                &templates.confluence,
            )
            .map_err(|error| {
                SynthesisError::Ep1CityBootstrap(format!(
                    "Confluence geometry does not match the EP1 bootstrap: {error}"
                ))
            })?;
            (Some(states), Some(bootstrap))
        } else {
            (None, None)
        };
    let regional_egb = regional_egb_for(
        region,
        &bound,
        &great_work_uids,
        internal_unit_uid_base,
        &city_placements,
        ep1_bootstrap.as_ref(),
    )?;

    // Region declaration metadata entity.
    let mut image_slots = BTreeMap::new();
    for (role, path) in &region.image_slots {
        image_slots.insert(role.clone(), JsonValue::String(path.clone()));
    }
    // Retail template superset: the game's Create Game template table/UI only lists templates whose
    // metadata JSON (`0A98EAF0:<catalog>:4529F96F`) carries the retail template shape (`boxes`,
    // `height`/`width` grid cells, `key`, `localizedName`, `map.cities`/`greatWorks`, `name`,
    // `postcard`, `priority_order`, `status`). The legacy OpenSCPHalfCoast metadata (exact 406 B
    // JSON extracted from the legacy package) is mirrored field-for-field; Simoder fields (`schema`,
    // `levelNameKey`, `levelDescriptionKey`, `widthMeters`, `heightMeters`, `icon`, `imageSlots`)
    // are kept alongside. Identity-derived values (`key`, `name`, `localizedName`, `map.cities[].uid`,
    // `priority_order`) and `mapGeometry` (renamed from `map` to avoid the retail `map` collision)
    // are documented in `docs/formats/region-mods.md` "Region declaration metadata"
    // (Create Game fix).
    let (retail_boxes, retail_cities) =
        retail_map_rows(retail, region, &bound, &great_work_uids, &city_terrains);
    let declaration = json_object([
        (
            "schema",
            JsonValue::String("simoder.region.declaration.v1".to_string()),
        ),
        ("name", JsonValue::String(region.name.clone())),
        ("localizedName", JsonValue::String(region.name.clone())),
        ("key", JsonValue::String(retail.catalog_group().to_string())),
        ("status", JsonValue::String("ACTIVE".to_string())),
        ("width", JsonValue::from(RETAIL_TEMPLATE_GRID_CELLS)),
        ("height", JsonValue::from(RETAIL_TEMPLATE_GRID_CELLS)),
        (
            "postcard",
            JsonValue::String(RETAIL_TEMPLATE_POSTCARD.to_string()),
        ),
        (
            "priority_order",
            JsonValue::from(SCHEMA4_TEMPLATE_PRIORITY_ORDER),
        ),
        ("boxes", retail_boxes),
        ("map", retail_cities),
        ("widthMeters", JsonValue::from(region.width_meters)),
        ("heightMeters", JsonValue::from(region.height_meters)),
        (
            "levelNameKey",
            JsonValue::String(region.level_name_key.clone()),
        ),
        (
            "levelDescriptionKey",
            JsonValue::String(region.level_description_key.clone()),
        ),
        (
            "icon",
            region
                .icon
                .clone()
                .map(JsonValue::String)
                .unwrap_or(JsonValue::Null),
        ),
        (
            "imageSlots",
            JsonValue::Object(image_slots_to_map(image_slots)),
        ),
    ]);
    // Authored region-map geometry (`[map]`) is emitted as `mapGeometry` when present; retail `map`
    // above always carries the retail template shape. An absent `[map]`
    // keeps the canonical zero positions and the zero-vector city list.
    let declaration = match &region.map {
        Some(map) => {
            let mut object = declaration.as_object().cloned().unwrap_or_default();
            object.insert(
                "mapGeometry".to_string(),
                region_map_json(map, &great_work_uids),
            );
            JsonValue::Object(object)
        }
        None => declaration,
    };
    entries.push(metadata_entry(
        retail,
        single_city,
        EntryRole::RegionDeclaration,
        declaration,
    ));

    // Region state (EGB): donor-shape 128² × 33 maps + region tail, gzipped like the shipped
    // record. Without authored roads the tail is the donor highway corridor, so at 8 km this
    // matches the shipped region state byte-for-byte. With roads the tail carries the authored
    // EcoPathSet + regional unit table (`regional_egb`); maps and zones stay donor defaults
    // (terrain lives in the F0 tiles).
    // Schema 4 mods never supply a region state file (`disallowed-egb`): the site-0 state is always
    // synthesized from the declarations and the route synthesis when roads are authored.
    let region_state = match &regional_egb {
        Some(egb) => encode_region_state_with_tail_and_environment(
            region.width_meters,
            &region_state_maps(),
            &egb.region.unit_table,
            &egb.region.path_set,
            retail.region_group(),
        )?,
        None => encode_region_state_with_environment(
            region.width_meters,
            &region_state_maps(),
            retail.region_group(),
        )?,
    };
    entries.push(synthesized_entry(
        retail,
        single_city,
        EntryRole::RegionState,
        gzip_state(&region_state),
    ));

    // Region-local UI artwork: icon and image slots (mod-relative paths).
    if let Some(icon) = &region.icon {
        let bytes = read_asset(mod_directory, icon, "region.icon")?;
        entries.push(supplied_entry(
            retail,
            single_city,
            EntryRole::UiImage {
                role: "region.icon".to_string(),
                city: None,
            },
            bytes,
            None,
        ));
    }
    for (role, path) in &region.image_slots {
        let bytes = read_asset(mod_directory, path, role)?;
        entries.push(supplied_entry(
            retail,
            single_city,
            EntryRole::UiImage {
                role: role.clone(),
                city: None,
            },
            bytes,
            None,
        ));
    }

    // Structural entries derivable from the Schema 4 identity: the `08068AEE`
    // route table (authored/derived from `routes.toml` `[trade]`, or the empty 12-byte table when
    // no routes are authored), one template binding naming every city's state key/uid, and one
    // city list carrying every city's uid/environment/region-map position. Single city keeps the
    // shipped identity (`city_state()` = pool[0]); multi-city uses the pinned per-city state pool
    // in city order.
    let routes_data = match &region.trade_routes {
        Some(spec) => {
            let cities: Vec<(String, u32)> = bound
                .iter()
                .map(|binding| (binding.city.clone(), binding.city_uid))
                .collect();
            let great_works = region
                .map
                .as_ref()
                .map(|map| map.great_works.as_slice())
                .unwrap_or(&[]);
            let connectivity = region.roads.as_ref().map(|roads| &roads.connectivity);
            let route_unit_uids = regional_egb
                .as_ref()
                .map(|egb| {
                    super::regional_egb::route_unit_uids_from_unit_table(&egb.region.unit_table)
                })
                .unwrap_or_default();
            let table = crate::schema4::build_trade_table(
                spec,
                &cities,
                great_works,
                &great_work_uids,
                connectivity,
                &route_unit_uids,
            )
            .map_err(|error| SynthesisError::TradeRoutes(error.to_string()))?;
            crate::schema4::encode_trade_routes(&table)
        }
        None => super::structural::routes_payload(),
    };
    entries.push(synthesized_entry(
        retail,
        single_city,
        EntryRole::RegionRoutes,
        routes_data,
    ));
    let state_instances: Vec<u32> = super::city_state_instances(region.cities.len())
        .map(<[u32]>::to_vec)
        .ok_or_else(|| {
            SynthesisError::Binding(format!(
                "region '{}' has {} cities; multi-city synthesis supports 1..=16 cities \
                 (pinned T8 city-state pool)",
                region.name,
                region.cities.len()
            ))
        })?;
    let state_pairs: Vec<(u32, u32)> = bound
        .iter()
        .zip(&state_instances)
        .map(|(binding, instance)| (binding.city_uid, *instance))
        .collect();
    entries.push(synthesized_entry(
        retail,
        single_city,
        EntryRole::TemplateBinding,
        super::structural::binding_payload_for_cities(retail, &state_pairs),
    ));
    let city_list: Vec<(u32, u32, [f32; 2])> = bound
        .iter()
        .map(|binding| {
            let position = region
                .map
                .as_ref()
                .and_then(|map| map.cities.iter().find(|entry| entry.city == binding.city))
                .map(|entry| [entry.x_meters as f32, entry.y_meters as f32])
                .unwrap_or([0.0, 0.0]);
            (binding.city_uid, binding.environment, position)
        })
        .collect();
    entries.push(synthesized_entry(
        retail,
        single_city,
        EntryRole::CityList,
        super::structural::city_list_payload_for_cities(retail, &city_list),
    ));

    // Region properties + environment props: the fifteen region-group properties
    // (descriptor, water bounds, neutral terrain/EcoMap/brush descriptors, Vector2 maps) patched
    // for this identity from neutral payloads extracted from installed game data, the region
    // environment prop (`494F8678`), and — for a single-city region — the city environment prop.
    // Water bounds are rebuilt from the authored terrain field; without one the generated
    // flat-5696 table is emitted. Missing installed data fails closed with `RegionProps`. The two
    // framework UI registries are not region entries and stay unemitted.
    // Authored `eco.png` (RGB8: R=soil, G=forest/tree density, B=groundwater; exact fixed 2048²
    // ED field = SHARED_ED_GRID 16×16 × 128² words) is decoded once here and feeds both the
    // region forest-map min/max table (`59504252`) and the 341 ED pyramid tiles below.
    let eco_source = resolve_authored_raster(&region_dir, "eco").map_err(|ambiguous| {
        SynthesisError::Raster(format!(
            "both '{}' and '{}' exist for the region eco raster",
            ambiguous.canonical, ambiguous.legacy
        ))
    })?;
    let (ed_tiles, region_eco): (Option<Vec<super::tiles::EdTile>>, Option<Vec<u32>>) =
        match eco_source {
            Some(eco) => {
                let eco_path = format!("{region_label}/{}", eco.file_name);
                let _ = read_asset(mod_directory, &eco_path, "region.eco")?;
                let field = decode_eco_png(&eco.path, &eco_path)
                    .map_err(|error| SynthesisError::Raster(error.to_string()))?;
                let tiles = ed_tiles_from_field(&field)
                    .map_err(|error| SynthesisError::Raster(error.to_string()))?;
                (Some(tiles), Some(field))
            }
            None => (None, None),
        };
    let region_props = super::region_props::try_patched_region_props_with_eco(
        retail,
        region.width_meters,
        region_field.as_deref(),
        ed_tiles.as_deref(),
    )
    .map_err(|error| SynthesisError::RegionProps(error.to_string()))?;
    for (instance, payload) in region_props {
        entries.push(synthesized_entry(
            retail,
            single_city,
            EntryRole::RegionProp { instance },
            payload,
        ));
    }
    entries.push(synthesized_entry(
        retail,
        single_city,
        EntryRole::RegionProp {
            instance: super::region_props::ENV_PROP_INSTANCE,
        },
        super::region_props::region_environment_payload(retail),
    ));
    // City environment props (`00B1B104:<allocated env>:494F8678`), one per city: the TGI group
    // is the allocated city environment, matching that city's state header / registered profile,
    // and `1B53D525` carries the city's 0-based city-list index so native selects its terrain map.
    for (index, city) in region.cities.iter().enumerate() {
        let mut environment_entry = synthesized_entry(
            retail,
            single_city,
            EntryRole::CityEnvironment {
                city: city.name.clone(),
            },
            super::region_props::city_environment_payload(retail, index),
        );
        environment_entry.resource.group = bound[index].environment;
        entries.push(environment_entry);
    }

    // Region ED (ground-field / terrain material) pyramid: the fixed 341-tile family
    // (`0x03E421ED`, group `retail.region_group()`). The authored `eco.png` decoded above is
    // encoded into the 341 tiles (mip pyramid, 2×2 `sum/4` per channel); absent = the shipped
    // donor flat `0x00FF00FF` (soil/dirt fill). A flat donor eco reproduces the shipped ED bytes
    // exactly; flat forest `(0,255,0)` gives `0x0000FF00` words (G=255 tree density, not a grass
    // colour).
    let ed_payloads: BTreeMap<u32, Vec<u8>> = ed_tiles
        .map(|tiles| {
            tiles
                .into_iter()
                .map(|tile| (tile.instance, tile.bytes))
                .collect()
        })
        .unwrap_or_default();
    for (level, x, y, instance) in ed_instances() {
        let bytes = ed_payloads
            .get(&instance)
            .cloned()
            .unwrap_or_else(ed_tile_bytes);
        entries.push(synthesized_entry(
            retail,
            single_city,
            EntryRole::RegionEd {
                instance,
                level,
                x,
                y,
            },
            bytes,
        ));
    }

    let locale_layers = collect_locale_layers(mod_directory, &region_dir, &region.cities)?;
    let tags = locale_tags(&locale_layers);
    if tags.len() > 1 {
        return Err(SynthesisError::LocaleSet { locales: tags });
    }
    if let Some(locale) = tags.into_iter().next() {
        // Retail-compatible locale aliases (Create Game tile name): the
        // legacy merged table keyed the region/city display text by
        // `fnv1_lower("{slug}_region_name")`, `..._region_description`, `..._city_name`,
        // `..._city_description` (shipped `0x384614f4`/`0x2d9fdcc1`/`0x944da9f3`/`0xffed1a1c`), and
        // the UI resolves the tile label from this table (e.g. `localizedName`/legacy key hash).
        // Emit both the canonical keys and the legacy-compatible alias keys carrying the resolved
        // display text so the declared template's tile shows its level name (e.g. "Half Coast").
        let merged = merged_locale_map(&locale_layers, &locale);
        let slug = retail.slug().to_string();
        let mut aliases: Vec<(String, String)> = Vec::new();
        if let Some(name) = merged.get(&region.level_name_key).cloned() {
            aliases.push((format!("{slug}_region_name"), name.clone()));
            // Keyed by the region/template name: declaration `localizedName`/`name` is the region
            // name, so a hash lookup of `localizedName` resolves the same display text.
            aliases.push((region.name.clone(), name));
        }
        if let Some(description) = merged.get(&region.level_description_key).cloned() {
            aliases.push((format!("{slug}_region_description"), description));
        }
        if let Some(city) = region.cities.first() {
            if let Some(name) = merged.get(&city.name_key).cloned() {
                aliases.push((format!("{slug}_city_name"), name));
            }
            if let Some(description) = merged.get(&city.description_key).cloned() {
                aliases.push((format!("{slug}_city_description"), description));
            }
        }
        aliases.sort();
        let payload = merge_locale_layers_with_aliases(&locale_layers, &locale, &aliases);
        entries.push(synthesized_entry(
            retail,
            single_city,
            EntryRole::LocaleTable { locale },
            payload,
        ));
    }

    for (index, city) in region.cities.iter().enumerate() {
        plan_city(
            retail,
            mod_directory,
            region,
            city,
            (
                bound[index],
                state_instances[index],
                regional_egb
                    .as_ref()
                    .and_then(|egb| egb.cities.get(index))
                    .and_then(|tail| tail.as_ref()),
            ),
            &city_placements,
            index,
            &city_terrains[index],
            internal_unit_uid_base,
            ep1_states.as_deref().map(Vec::as_slice),
            ep1_bootstrap.as_ref(),
            region_eco.as_deref(),
            &mut entries,
            &mut derived,
        )?;
    }

    entries.sort_by(|left, right| {
        left.role()
            .cmp(&right.role())
            .then_with(|| left.city().cmp(&right.city()))
    });
    for pair in entries.windows(2) {
        if pair[0].role() == pair[1].role() && pair[0].city() == pair[1].city() {
            return Err(SynthesisError::DuplicateEntry {
                role: pair[0].role(),
                city: pair[0].city().unwrap_or("<region>").to_string(),
            });
        }
    }
    derived.sort_by(|left, right| {
        left.role()
            .cmp(&right.role())
            .then_with(|| left.city().cmp(&right.city()))
    });
    Ok(SynthesisPlan { entries, derived })
}

/// City placements in binding order for EGB synthesis: allocated uid, region coordinates (zero
/// when `[map]` is absent), plot-anchor terrain height, box half extents and effective deposit
/// ratings.
fn region_city_placements(
    region: &RegionSource,
    bound: &[&super::CityBinding],
    city_terrains: &[CityTerrain],
) -> Result<Vec<RegionCityPlacement>, SynthesisError> {
    if bound.len() != region.cities.len() {
        return Err(SynthesisError::Binding(format!(
            "binding has {} cities but the region has {}",
            bound.len(),
            region.cities.len()
        )));
    }
    let map = region.map.as_ref();
    region
        .cities
        .iter()
        .enumerate()
        .map(|(index, city)| {
            let (x, y) = match map {
                Some(map) => map
                    .cities
                    .iter()
                    .find(|entry| entry.city == city.name)
                    .map(|entry| (entry.x_meters, entry.y_meters))
                    .ok_or_else(|| {
                        SynthesisError::RegionalEgb(format!(
                            "city '{}' has no [map.cities] position",
                            city.name
                        ))
                    })?,
                None => (0.0, 0.0),
            };
            Ok(RegionCityPlacement {
                uid: bound[index].city_uid,
                x_meters: x as f32,
                y_meters: y as f32,
                anchor_z: city_terrains[index].anchor_z,
                // The edge-marker walk is bounded by the city's own box: 4 km -> 2048 m,
                // 8 km -> 4096 m, 32 km -> 16384 m.
                box_half_meters: [
                    city.width_meters as f32 / 2.0,
                    city.height_meters as f32 / 2.0,
                ],
                // Cities know their effective deposit tiers (authored mask, or the FULL default
                // map when maskless) for the region plot-anchor deposit bins.
                deposit_ratings: Some(effective_deposit_ratings(city)),
            })
        })
        .collect()
}

/// Effective claim-card ratings of one synthesized city's deposit layers.
///
/// An authored mask keeps its projected `0..=3` rating (an all-zero mask is `0`); an absent mask
/// keeps the synthesized state default FULL (`65534`) deposit map, which projects to the maximum
/// rating. This keeps region plot-anchor bins aligned with the city state's deposit maps.
pub(super) fn effective_deposit_ratings(city: &CitySource) -> ClaimRatings {
    let mut ratings = ClaimRatings {
        coal: RETAIL_MAX_CLAIM_RATING,
        ore: RETAIL_MAX_CLAIM_RATING,
        oil: RETAIL_MAX_CLAIM_RATING,
        water: RETAIL_MAX_CLAIM_RATING,
    };
    for layer in &city.deposit_amounts.layers {
        let value = layer.claim_rating();
        match layer.kind {
            DepositKind::Coal => ratings.coal = value,
            DepositKind::Ore => ratings.ore = value,
            DepositKind::Oil => ratings.oil = value,
            DepositKind::Water => ratings.water = value,
        }
    }
    ratings
}

/// Whether `region` is the Confluence-shaped shared-plot layout that requires EP1 bootstrap states.
///
/// The classification is deliberately structural and independent of whether the declaration
/// positions match: a shared-plot region with five 2 km city boxes, five cities in `[map]`, one
/// Great Work and one allocated Great Work uid is Confluence-shaped, so any layout/geometry
/// mismatch fails closed (`Ep1CityBootstrap`) instead of silently reverting to synthesized tails.
/// A region with a different city count or box extent (or no shared-plot declaration) keeps the
/// generic path; a shared-plot region with a different Great Work count is rejected by shared-plot
/// validation (`invalid-shared-plot`) before this classifier runs.
fn is_confluence_shape(
    region: &RegionSource,
    placements: &[RegionCityPlacement],
    great_work_uids: &[u32],
) -> bool {
    let half = (CONFLUENCE_CITY_EXTENT_METERS / 2) as f32;
    region
        .shared_plot
        .as_ref()
        .is_some_and(|declaration| declaration.cities.len() == CONFLUENCE_CITY_STATE_COUNT)
        && region.cities.len() == CONFLUENCE_CITY_STATE_COUNT
        && placements.len() == CONFLUENCE_CITY_STATE_COUNT
        && placements.iter().all(|placement| {
            (placement.box_half_meters[0] - half).abs() <= 1e-3
                && (placement.box_half_meters[1] - half).abs() <= 1e-3
        })
        && region.map.as_ref().is_some_and(|map| {
            map.cities.len() == CONFLUENCE_CITY_STATE_COUNT && map.great_works.len() == 1
        })
        && great_work_uids.len() == 1
}

fn regional_egb_for(
    region: &RegionSource,
    bound: &[&super::CityBinding],
    great_work_uids: &[u32],
    internal_unit_uid_base: Option<u32>,
    city_placements: &[RegionCityPlacement],
    ep1_bootstrap: Option<&ConfluenceCityBootstrap>,
) -> Result<Option<RegionalEgbOutput>, SynthesisError> {
    let Some(roads) = &region.roads else {
        if region.shared_plot.is_some() {
            return Err(SynthesisError::RegionalEgb(
                "shared-plot region units require authored routes.toml (a regional road network)"
                    .into(),
            ));
        }
        // Preserve 100% byte-identical donor states for the shipped single-city parity shape
        // (1 city, no `[map]`, donor city uid 1026), which only a locally numbered map can have:
        // the donor states hold that uid. Every multi-city, mapped, or non-donor-uid region without
        // `routes.toml` gets Tier R1 plot anchors + N low-UID CityBoxes (#153).
        let is_shipped_single_city = region.cities.len() == 1
            && region.map.is_none()
            && bound
                .first()
                .is_some_and(|city| city.city_uid == crate::schema4::REGION_VIEW_BOX_UID_BASE);
        if is_shipped_single_city {
            return Ok(None);
        }
        let great_works: Vec<GreatWorkPlacement> = region
            .map
            .as_ref()
            .map(|map| {
                map.great_works
                    .iter()
                    .zip(great_work_uids)
                    .map(|(slot, uid)| GreatWorkPlacement {
                        site_uid: *uid,
                        x_meters: slot.x_meters as f32,
                        y_meters: slot.y_meters as f32,
                    })
                    .collect()
            })
            .unwrap_or_default();
        let city_widths: Vec<u32> = region.cities.iter().map(|city| city.width_meters).collect();
        let output = super::regional_egb::build_no_roads_regional_egb(
            region.width_meters,
            &city_widths,
            city_placements,
            &great_works,
            HIGHWAY_Z,
            internal_unit_uid_base,
        )
        .map_err(|error| SynthesisError::RegionalEgb(error.to_string()))?;
        return Ok(Some(output));
    };
    let Some(map) = &region.map else {
        return Err(SynthesisError::RegionalEgb(
            "authored roads require [map] with city and Great Work positions".into(),
        ));
    };
    for city in &region.cities {
        if !map.cities.iter().any(|entry| entry.city == city.name) {
            return Err(SynthesisError::RegionalEgb(format!(
                "city '{}' has no [map.cities] position",
                city.name
            )));
        }
    }
    if map.great_works.len() != great_work_uids.len() {
        return Err(SynthesisError::RegionalEgb(format!(
            "{} Great Work slots but {} allocated site uids",
            map.great_works.len(),
            great_work_uids.len()
        )));
    }
    // Shared-plot declaration context (binding uids, [map] positions, effective deposit ratings)
    // is captured before the placements move into the EGB input.
    let shared_plot_context = match &region.shared_plot {
        Some(_) => Some((
            shared_plot_cities(region, bound, city_placements, ep1_bootstrap)?,
            shared_plot_great_work(region, great_work_uids)?,
        )),
        None => None,
    };
    let great_works = map
        .great_works
        .iter()
        .zip(great_work_uids)
        .map(|(slot, uid)| GreatWorkPlacement {
            site_uid: *uid,
            x_meters: slot.x_meters as f32,
            y_meters: slot.y_meters as f32,
        })
        .collect();
    let road_specs = roads
        .roads
        .iter()
        .map(|road| RoadSpec {
            class: road.class,
            points: road.points.clone(),
            order: road.order,
            z_meters: road.z_meters.map(|z| z as f32),
        })
        .collect();
    let rail_specs = roads
        .rail
        .iter()
        .map(|path| RailSpec {
            class: path.class,
            points: path.points.clone(),
            order: path.order,
            z_meters: path.z_meters.map(|z| z as f32),
        })
        .collect();
    let waterway_specs = roads
        .waterways
        .iter()
        .map(|path| WaterwaySpec {
            class: path.class,
            points: path.points.clone(),
            order: path.order,
            z_meters: path.z_meters.map(|z| z as f32),
        })
        .collect();
    let portals = roads
        .portals
        .iter()
        .map(|portal| {
            let city_index = region
                .cities
                .iter()
                .position(|city| city.name == portal.city)
                .ok_or_else(|| {
                    SynthesisError::RegionalEgb(format!(
                        "portal names unknown city '{}'",
                        portal.city
                    ))
                })?;
            Ok(RegionalPortal {
                city_index,
                x_meters: portal.x_meters,
                y_meters: portal.y_meters,
            })
        })
        .collect::<Result<Vec<_>, SynthesisError>>()?;
    let edge_markers = roads
        .edge_markers
        .iter()
        .map(|marker| EdgeMarkerSpec {
            x_meters: marker.x_meters,
            y_meters: marker.y_meters,
        })
        .collect();
    let city_components = region
        .cities
        .iter()
        .map(|city| {
            roads
                .connectivity
                .city_component(&city.name)
                .ok_or_else(|| {
                    SynthesisError::RegionalEgb(format!(
                        "city '{}' has no road component",
                        city.name
                    ))
                })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let connectivity = ConnectivitySummary {
        city_components,
        great_work_components: (0..map.great_works.len())
            .map(|index| roads.connectivity.great_work_component(index))
            .collect(),
        city_reaches_external: region
            .cities
            .iter()
            .map(|city| roads.connectivity.city_reaches_external(&city.name))
            .collect(),
        great_work_reaches_external: (0..map.great_works.len())
            .map(|index| roads.connectivity.great_work_reaches_external(index))
            .collect(),
    };
    let input = RegionalEgbInput {
        region_extent: [region.width_meters as f64, region.height_meters as f64],
        cities: city_placements.to_vec(),
        great_works,
        roads: road_specs,
        rail: rail_specs,
        waterways: waterway_specs,
        portals,
        edge_markers,
        connectivity,
        // Emit Vanilla-parity trade links (Tier C2 `0x4109A3C8..CF` + remote boat/air proxies)
        // and pair markers (Tier R2 `0x98222E38..3F`) so every road-connected city pair can
        // trade power/water/services instead of binding only the hub partner.
        options: UnitOptions::full(),
        // Default road elevation for paths without `zMeters` and ground units; portal and
        // edge-marker `z` resolve from their attached road paths.
        road_elevation: HIGHWAY_Z,
        internal_unit_uid_base,
    };
    let mut output = if ep1_bootstrap.is_some() {
        build_regional_egb_skipping_city_tails(&input)
    } else {
        build_regional_egb(&input)
    }
    .map_err(|error| SynthesisError::RegionalEgb(error.to_string()))?;
    // Shared-plot hook: a declared shared plot replaces the legacy R1/R2 region unit
    // table with the shared-plot builder (157 records/158 slots for the Confluence shape) while
    // the road path set and city tails stay on the authored route synthesis.
    if let (Some(declaration), Some((cities, work))) = (&region.shared_plot, shared_plot_context) {
        let descriptor = shared_plot_descriptor(declaration, &cities, &work)
            .map_err(|error| SynthesisError::RegionalEgb(error.to_string()))?;
        let table = shared_plot_region_unit_table(&descriptor)
            .map_err(|error| SynthesisError::RegionalEgb(format!("shared plot: {error}")))?;
        output.region.unit_table = table.encode();
        output.region.next_uid = table.table.next_uid();
        output.region.unit_count = table.table.units.len() as u32;
    }
    Ok(Some(output))
}

/// Binding context for the shared-plot descriptor: one entry per region city in binding order.
fn shared_plot_cities(
    region: &RegionSource,
    bound: &[&super::CityBinding],
    placements: &[RegionCityPlacement],
    ep1_bootstrap: Option<&ConfluenceCityBootstrap>,
) -> Result<Vec<SharedPlotCityContext>, SynthesisError> {
    if bound.len() != region.cities.len() || placements.len() != region.cities.len() {
        return Err(SynthesisError::Binding(format!(
            "shared-plot binding has {} cities / {} placements for {} region cities",
            bound.len(),
            placements.len(),
            region.cities.len()
        )));
    }
    if let Some(bootstrap) = ep1_bootstrap
        && bootstrap.cities.len() != region.cities.len()
    {
        return Err(SynthesisError::Ep1CityBootstrap(format!(
            "Confluence bootstrap matched {} city state(s) for {} declared cities",
            bootstrap.cities.len(),
            region.cities.len()
        )));
    }
    Ok(region
        .cities
        .iter()
        .enumerate()
        .map(|(index, city)| SharedPlotCityContext {
            city: city.name.clone(),
            uid: bound[index].city_uid,
            x_meters: placements[index].x_meters,
            y_meters: placements[index].y_meters,
            // A matched Confluence bootstrap supplies the retail anchor ratings (including the
            // anchor-only water rating); other shapes keep the mask-mean projection.
            deposit_ratings: ep1_bootstrap
                .map(|bootstrap| bootstrap.cities[index].deposit_ratings)
                .unwrap_or_else(|| effective_deposit_ratings(city)),
        })
        .collect())
}

/// Binding context for the shared-plot Great Work: its `[map.greatWorks]` id/position and the
/// allocated site uid.
fn shared_plot_great_work(
    region: &RegionSource,
    great_work_uids: &[u32],
) -> Result<SharedPlotGreatWorkContext, SynthesisError> {
    let map = region.map.as_ref().ok_or_else(|| {
        SynthesisError::RegionalEgb(
            "shared-plot declaration requires [map] with city and Great Work positions".into(),
        )
    })?;
    if map.great_works.len() != 1 || great_work_uids.len() != 1 {
        return Err(SynthesisError::RegionalEgb(format!(
            "shared-plot synthesis needs exactly one Great Work (map slots {}, allocated uids {})",
            map.great_works.len(),
            great_work_uids.len()
        )));
    }
    let slot = &map.great_works[0];
    Ok(SharedPlotGreatWorkContext {
        id: slot.id.clone(),
        site_uid: great_work_uids[0],
        x_meters: slot.x_meters as f32,
        y_meters: slot.y_meters as f32,
    })
}

#[allow(clippy::too_many_arguments)]
fn plan_city(
    retail: &RetailTemplate<'_>,
    mod_directory: &Path,
    region: &RegionSource,
    city: &CitySource,
    identity: (&super::CityBinding, u32, Option<&StateEgbTail>),
    city_placements: &[RegionCityPlacement],
    city_index: usize,
    city_terrain: &CityTerrain,
    internal_unit_uid_base: Option<u32>,
    ep1_states: Option<&[Ep1CityState]>,
    ep1_bootstrap: Option<&ConfluenceCityBootstrap>,
    region_eco: Option<&[u32]>,
    entries: &mut Vec<PlannedEntry>,
    derived: &mut Vec<DerivedArtifact>,
) -> Result<(), SynthesisError> {
    let (binding, state_instance, regional_egb) = identity;
    let single_city = region.cities.len() == 1;
    // Per-city state pool overrides only apply to multi-city regions: the single-city identity
    // keeps the shipped `city_state()` / `None` native-instance shape (byte parity).
    let native_instance_override = (!single_city).then_some(state_instance);
    let region_name = &region.name;
    let region_label = format!("{}/{}", config::REGION_FORMAT_REGIONS_DIR_NAME, region_name);
    let city_label = format!(
        "{region_label}/{}/{}",
        config::REGION_FORMAT_CITIES_DIR_NAME,
        city.name
    );
    let city_dir = mod_directory
        .join(config::REGION_FORMAT_REGIONS_DIR_NAME)
        .join(region_name)
        .join(config::REGION_FORMAT_CITIES_DIR_NAME)
        .join(&city.name);

    // City declaration metadata entity (extents, raster class, deposits, claim amounts, keys).
    let mut rasters = BTreeMap::new();
    for (role, side) in &city.rasters {
        rasters.insert(role.clone(), JsonValue::from(*side));
    }
    let mut deposits = Vec::new();
    for layer in &city.deposits {
        deposits.push(JsonValue::String(layer.role.to_string()));
    }
    let claim_amounts: Vec<JsonValue> = city
        .deposit_amounts
        .claim_amounts()
        .into_iter()
        .map(|claim| {
            json_object([
                ("kind", JsonValue::String(claim.kind.stem().to_string())),
                ("role", JsonValue::String(claim.role.to_string())),
                ("total", JsonValue::from(claim.total)),
                ("nonzero", JsonValue::from(claim.nonzero)),
                ("cells", JsonValue::from(claim.cells)),
                ("max", JsonValue::from(claim.max)),
            ])
        })
        .collect();
    entries.push(metadata_entry(
        retail,
        single_city,
        EntryRole::CityDeclaration {
            city: city.name.clone(),
        },
        json_object([
            (
                "schema",
                JsonValue::String("simoder.city.declaration.v1".to_string()),
            ),
            ("name", JsonValue::String(city.name.clone())),
            ("widthMeters", JsonValue::from(city.width_meters)),
            ("heightMeters", JsonValue::from(city.height_meters)),
            ("rasterWidth", JsonValue::from(city.raster_width)),
            ("rasterHeight", JsonValue::from(city.raster_height)),
            ("deposits", JsonValue::Array(deposits)),
            ("claimAmounts", JsonValue::Array(claim_amounts)),
            (
                "icon",
                city.icon
                    .clone()
                    .map(JsonValue::String)
                    .unwrap_or(JsonValue::Null),
            ),
            ("nameKey", JsonValue::String(city.name_key.clone())),
            (
                "descriptionKey",
                JsonValue::String(city.description_key.clone()),
            ),
            ("rasters", JsonValue::Object(image_slots_to_map(rasters))),
        ]),
    ));

    // City F0 is derived from the region terrain field at this city's `[map.cities]` position
    // (`R6c` heightmap removal): `city_terrain.f0_words` is the south-first 8 m/px crop, so no
    // per-city `height.png` is read and the city cannot disagree with its region terrain. The
    // same field supplies the plot-anchor elevation (`anchor_z`) and the state EcoMap terrain.
    let (eco_side, _f0_side, _, _) = derive_secondary_sides(city.width_meters);
    let f0_side = city_terrain.f0_side;
    let city_f0 = city_f0_payload(&city_terrain.f0_words, f0_side)?;
    // City F0 TGI group is the allocated city environment (`03E421F0:<allocated env>:8238C400`),
    // consistent with the city state header / registered profile.
    let mut height_entry = supplied_entry(
        retail,
        single_city,
        EntryRole::TerrainHeight {
            city: city.name.clone(),
        },
        city_f0,
        None,
    );
    height_entry.resource.group = binding.environment;
    entries.push(height_entry);

    // Control map: supplied entry or derived artifact.
    // Canonical `control.png`; legacy `control.png` alias accepted (absent → derived).
    let control_source = resolve_authored_raster(&city_dir, "control").map_err(|ambiguous| {
        SynthesisError::Raster(format!(
            "both '{}' and '{}' exist for the city control raster",
            ambiguous.canonical, ambiguous.legacy
        ))
    })?;
    let control_supplied = if let Some(control) = control_source {
        let control_path = format!("{city_label}/{}", control.file_name);
        let bytes = read_asset(mod_directory, &control_path, "terrain.control")?;
        let digest = sha256_hex(&bytes);
        entries.push(supplied_entry(
            retail,
            single_city,
            EntryRole::TerrainControl {
                city: city.name.clone(),
            },
            bytes,
            None,
        ));
        Some(digest)
    } else {
        None
    };
    derived.push(DerivedArtifact {
        role: DerivedRole::ControlMap {
            city: city.name.clone(),
        },
        algorithm: CONTROL_MAP_ALGORITHM,
        supplied_digest: control_supplied,
    });
    derived.push(DerivedArtifact {
        role: DerivedRole::NormalMap {
            city: city.name.clone(),
        },
        algorithm: NORMAL_MAP_ALGORITHM,
        supplied_digest: None,
    });

    // Per-city claim-card image (`<template>_<uid>_Zoom`, the city picture the region map draws at
    // the selected city): an authored `city.toml icon` is the city picture; without one the
    // region's `ui.isometricMap` artwork is cropped to the city's fractional footprint and resized
    // to the retail 350x245 Zoom slice (`city_image::derive_city_zoom`), so the preview matches the
    // region art and an 8 km city in an 8 km region shows the whole city block. `ui.thumb` (then
    // `ui.browseSellSheet`) remains the fallback when the region map is absent/undecodable, cropped
    // to 350:245 and resized so it is not squashed by the launcher's 250x175 Zoom element.
    let zoom = retail.city_zoom(binding.city_uid);
    let zoom_artwork: Option<(&str, Vec<u8>)> = if let Some(path) = city.icon.as_deref() {
        Some(("city.icon", read_asset(mod_directory, path, "city.icon")?))
    } else {
        let mut derived: Option<(&str, Vec<u8>)> = None;
        if let Some(map_path) = region.image_slots.get("ui.isometricMap") {
            // The region loop already required this asset; an unreadable/undecodable map falls
            // back to the region artwork below instead of failing the city.
            if let Ok(map_bytes) = read_asset(mod_directory, map_path, "ui.isometricMap") {
                let (x_meters, y_meters) = region
                    .map
                    .as_ref()
                    .and_then(|map| map.cities.iter().find(|entry| entry.city == city.name))
                    .map(|entry| (entry.x_meters, entry.y_meters))
                    .unwrap_or((0.0, 0.0));
                if let Ok(bytes) = derive_city_zoom(
                    &map_bytes,
                    (x_meters, y_meters),
                    (f64::from(city.width_meters), f64::from(city.height_meters)),
                    (
                        f64::from(region.width_meters),
                        f64::from(region.height_meters),
                    ),
                ) {
                    derived = Some(("city.zoom", bytes));
                }
            }
        }
        for slot in ["ui.thumb", "ui.browseSellSheet"] {
            if derived.is_some() {
                break;
            }
            if let Some(path) = region.image_slots.get(slot)
                && let Ok(bytes) = read_asset(mod_directory, path, slot)
            {
                let bytes = cover_city_zoom(&bytes).unwrap_or(bytes);
                derived = Some(("city.zoom", bytes));
            }
        }
        derived
    };
    if let Some((role, bytes)) = zoom_artwork {
        entries.push(city_image_entry(
            EntryRole::UiImage {
                role: role.to_string(),
                city: Some(city.name.clone()),
            },
            bytes,
            zoom,
        ));
    }

    // City state (EGB): synthesize the v17 state at the city's own extent (stock maps +
    // side-scaled donor fallback tail, or the road-authored tail) and gzip it like the shipped
    // record. Schema 4 mods never supply a city state file (`disallowed-egb`).
    let egb_role = EntryRole::OpaqueEgb {
        city: city.name.clone(),
    };
    // Authored deposit masks are raster-class maps; resample them to the eco-side state maps
    // with the pinned 2×2 sum/4 rule and feed them to the 33-layer map builder.
    let mut layer_masks: [Option<Vec<u16>>; 4] = [None, None, None, None];
    for layer in &city.deposit_amounts.layers {
        let kind = layer.kind;
        let stem = kind.stem();
        // Canonical `masks/<kind>.png`; legacy `<kind>.raster` alias accepted. The layer list
        // already comes from validation (which resolved `.png`/alias and rejected both-present).
        let masks_dir = city_dir.join("masks");
        let mask_source = resolve_authored_raster(&masks_dir, stem).map_err(|ambiguous| {
            SynthesisError::Raster(format!(
                "both '{}' and '{}' exist for the '{stem}' deposit mask",
                ambiguous.canonical, ambiguous.legacy
            ))
        })?;
        let Some(mask) = mask_source else {
            continue;
        };
        let path = format!("{city_label}/masks/{}", mask.file_name);
        let _ = read_asset(mod_directory, &path, kind.role())?;
        let words = decode_l16_png(&mask.path, city.raster_width, &path)
            .map_err(|error| SynthesisError::Raster(error.to_string()))?;
        let resampled = masks_downsample(&words, city.raster_width, eco_side)?;
        let index = match kind {
            DepositKind::Coal => 0,
            DepositKind::Ore => 1,
            DepositKind::Oil => 2,
            DepositKind::Water => 3,
        };
        layer_masks[index] = Some(resampled);
    }
    let masks = DepositLayerMasks {
        coal: layer_masks[0].as_deref(),
        ore: layer_masks[1].as_deref(),
        oil: layer_masks[2].as_deref(),
        water: layer_masks[3].as_deref(),
    };
    // Terrain EcoMap layer from the derived F0 field at state resolution: the renderer samples
    // this layer for city relief, so a donor-flat 5695 here loads a flat city even though the F0
    // payload carries the real heights. `city_state_maps_with_terrain` keeps the south-first row
    // order, matching the native EcoMap row order observed against the region F0 field.
    let state_terrain = masks_downsample(&city_terrain.f0_words, f0_side, eco_side)?;
    // Authored region `eco.png` also drives the synthesized city's forest (`0x1D52BE3E`, green
    // lane), soil (`0x28F896A4`, red lane) and groundwater/water-table (`0x0F92DC56`, blue lane;
    // mirrored into `0xF99E6CEA`) state maps from the city's box, so in-city tree density and
    // grass material `sqrt(soil × groundwater)` match the region ED field outside the plot;
    // absent eco keeps the stock forest=0/soil=65534 defaults and authored water deposit masks.
    // A flat donor eco (255,0,255) therefore keeps the same values. EP1-matched bootstrap states
    // are handled below and preserve their retail maps.
    let city_eco = match region_eco {
        Some(field) => {
            let (center_x, center_y) = region
                .map
                .as_ref()
                .and_then(|map| map.cities.iter().find(|entry| entry.city == city.name))
                .map(|entry| (entry.x_meters, entry.y_meters))
                .unwrap_or((0.0, 0.0));
            Some(
                city_eco_layers(
                    field,
                    region.width_meters,
                    (center_x, center_y),
                    city.width_meters,
                )
                .map_err(|error| SynthesisError::EcoState(error.to_string()))?,
            )
        }
        None => None,
    };
    let maps = city_state_maps_with_terrain_and_eco(
        eco_side,
        &masks,
        Some(&state_terrain),
        city_eco.as_ref(),
    )?;
    // A Confluence-shape (shared-plot) city matched to one of the five EP1 bootstrap states
    // uses the runtime state as its city base: real terrain/deposits/forest/soil/wind, retail
    // units, EcoPathSet and zones, with identity rebound and declared terrain/deposit/static-base
    // layers overlaid (forest/soil/wind stay the bootstrap's retail maps).
    let ep1_raw = match (ep1_bootstrap, ep1_states) {
        (Some(bootstrap), Some(states)) => {
            let base = bootstrap.cities.get(city_index).ok_or_else(|| {
                SynthesisError::Ep1CityBootstrap(format!(
                    "city '{}' has no matched Confluence bootstrap state",
                    city.name
                ))
            })?;
            let state = states.get(base.state_index).ok_or_else(|| {
                SynthesisError::Ep1CityBootstrap(format!(
                    "matched Confluence bootstrap state index {} is out of range",
                    base.state_index
                ))
            })?;
            let placement = city_placements.get(city_index).ok_or_else(|| {
                SynthesisError::Binding(format!(
                    "city '{}' has no placement for the EP1 bootstrap",
                    city.name
                ))
            })?;
            let internal_base = match internal_unit_uid_base {
                Some(region_base) => region_base + crate::schema4::INTERNAL_UNIT_UID_CITY_OFFSET,
                None => bootstrap
                    .uid_map
                    .values()
                    .copied()
                    .max()
                    .unwrap_or(0)
                    .checked_add(1)
                    .ok_or_else(|| {
                        SynthesisError::Ep1CityBootstrap(format!(
                            "city '{}' has no allocatable internal unit uid",
                            city.name
                        ))
                    })?,
            };
            let identity = super::Ep1CityIdentity {
                environment: binding.environment,
                city_center_meters: [placement.x_meters, placement.y_meters],
                city_half_meters: placement.box_half_meters[0],
                site_uids: &bootstrap.uid_map,
                internal_uid_base: internal_base,
            };
            Some(
                super::rewrite_ep1_city_state(state, &identity, &maps, &masks).map_err(
                    |error| {
                        SynthesisError::Ep1CityBootstrap(format!(
                            "city '{}' bootstrap state could not be rewritten: {error}",
                            city.name
                        ))
                    },
                )?,
            )
        }
        _ => None,
    };
    let raw = match ep1_raw {
        Some(raw) => raw,
        None => match regional_egb {
            Some(tail) => super::state_tail::encode_synthesized_city_state_with_tail_for_side(
                &maps,
                city.width_meters,
                binding.environment,
                &tail.unit_table,
                &tail.path_set,
            )?,
            None => super::state_tail::encode_synthesized_city_state_for_side(
                &maps,
                city.width_meters,
                binding.environment,
            )?,
        },
    };
    entries.push(synthesized_entry_with_instance(
        retail,
        single_city,
        egb_role,
        gzip_state(&raw),
        native_instance_override,
    ));
    Ok(())
}

fn collect_locale_layers(
    mod_directory: &Path,
    region_dir: &Path,
    cities: &[CitySource],
) -> Result<Vec<LocaleLayer>, SynthesisError> {
    let mut layers = Vec::new();
    collect_locale_scope(
        mod_directory,
        &mod_directory.join("locale"),
        LocaleScope::Mod,
        None,
        &mut layers,
    )?;
    collect_locale_scope(
        mod_directory,
        &region_dir.join("locale"),
        LocaleScope::Region,
        None,
        &mut layers,
    )?;
    for city in cities {
        collect_locale_scope(
            mod_directory,
            &region_dir.join("cities").join(&city.name).join("locale"),
            LocaleScope::City,
            Some(city.name.clone()),
            &mut layers,
        )?;
    }
    Ok(layers)
}

fn collect_locale_scope(
    mod_directory: &Path,
    locale_dir: &Path,
    scope: LocaleScope,
    city: Option<String>,
    layers: &mut Vec<LocaleLayer>,
) -> Result<(), SynthesisError> {
    let Ok(metadata) = fs::symlink_metadata(locale_dir) else {
        return Ok(());
    };
    assets::reject_reparse_or_symlink(locale_dir).map_err(|error| SynthesisError::UnsafePath {
        path: locale_dir.display().to_string(),
        reason: error.to_string(),
    })?;
    if !metadata.is_dir() {
        return Ok(());
    }
    let mut names: Vec<String> = fs::read_dir(locale_dir)
        .map_err(|error| SynthesisError::Io(format!("{}: {error}", locale_dir.display())))?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".toml"))
        .collect();
    names.sort();
    for name in names {
        let locale = name.trim_end_matches(".toml").to_string();
        let path = locale_dir.join(&name);
        let relative = path
            .strip_prefix(mod_directory)
            .unwrap_or(&path)
            .components()
            .map(|component| component.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        let bytes = read_asset(mod_directory, &relative, "locale")?;
        let text = std::str::from_utf8(&bytes).map_err(|error| SynthesisError::Locale {
            path: relative.clone(),
            message: format!("not UTF-8: {error}"),
        })?;
        let entries = parse_locale_file(text, &relative)?;
        layers.push(LocaleLayer {
            scope,
            city: city.clone(),
            locale,
            entries,
        });
    }
    Ok(())
}

fn metadata_entry(
    retail: &RetailTemplate<'_>,
    single_city: bool,
    role: EntryRole,
    value: JsonValue,
) -> PlannedEntry {
    let resource = planned_resource(retail, &role, None, single_city);
    let delivery = role.delivery();
    let data = serde_json::to_vec(&value).unwrap_or_default();
    PlannedEntry {
        resource,
        origin: EntryOrigin::Synthesized,
        native_instance: None,
        delivery,
        role,
        data,
    }
}

fn synthesized_entry(
    retail: &RetailTemplate<'_>,
    single_city: bool,
    role: EntryRole,
    data: Vec<u8>,
) -> PlannedEntry {
    synthesized_entry_with_instance(retail, single_city, role, data, None)
}

/// Synthesized entry with an explicit native instance override (the per-city state pool).
fn synthesized_entry_with_instance(
    retail: &RetailTemplate<'_>,
    single_city: bool,
    role: EntryRole,
    data: Vec<u8>,
    native_instance: Option<u32>,
) -> PlannedEntry {
    let resource = planned_resource(retail, &role, native_instance, single_city);
    let delivery = role.delivery();
    PlannedEntry {
        resource,
        origin: EntryOrigin::Synthesized,
        native_instance,
        delivery,
        role,
        data,
    }
}

fn supplied_entry(
    retail: &RetailTemplate<'_>,
    single_city: bool,
    role: EntryRole,
    data: Vec<u8>,
    native_instance: Option<u32>,
) -> PlannedEntry {
    let resource = planned_resource(retail, &role, native_instance, single_city);
    let delivery = role.delivery();
    PlannedEntry {
        resource,
        origin: EntryOrigin::Supplied,
        native_instance,
        delivery,
        role,
        data,
    }
}

/// Supplied per-city claim image entry carrying its explicit retail TGI
/// ([`super::retail::RetailTemplate::city_zoom`]): the instance depends on the allocated city uid,
/// so it cannot come from the role-only [`super::retail::RetailTemplate::retail_identity`] table.
fn city_image_entry(role: EntryRole, data: Vec<u8>, resource: Tgi) -> PlannedEntry {
    let delivery = role.delivery();
    PlannedEntry {
        resource,
        origin: EntryOrigin::Supplied,
        native_instance: None,
        delivery,
        role,
        data,
    }
}

/// Retail TGI when the role is pinned by [`super::retail`], otherwise the SMRW/SMOD placeholder.
fn planned_resource(
    retail: &RetailTemplate<'_>,
    role: &EntryRole,
    native_instance: Option<u32>,
    single_city: bool,
) -> Tgi {
    match retail.retail_identity(role, single_city) {
        Some(mut resource) => {
            if let Some(instance) = native_instance {
                resource.instance = instance;
            }
            resource
        }
        None => placeholder_tgi(&role.role(), role.city(), native_instance),
    }
}

/// Deterministic Simoder-owned placeholder TGI for a role without a pinned retail identity.
///
/// Type/group are the existing `SMRW`/`SMOD` mod-asset namespace; the instance is the first four
/// bytes of `SHA-256(domain + role + city + native_instance)`. No retail TGI is guessed.
fn placeholder_tgi(role: &str, city: Option<&str>, native_instance: Option<u32>) -> Tgi {
    let mut hasher = Sha256::new();
    hasher.update(ENTRY_INSTANCE_DOMAIN);
    hasher.update(role.as_bytes());
    hasher.update(b"\0");
    hasher.update(city.unwrap_or("").as_bytes());
    hasher.update(b"\0");
    match native_instance {
        Some(instance) => hasher.update(instance.to_be_bytes()),
        None => hasher.update([0_u8; 4]),
    }
    let digest: [u8; 32] = hasher.finalize().into();
    Tgi {
        type_id: config::RAW_ASSET_TYPE_ID,
        group: config::MOD_ASSET_GROUP_ID,
        instance: u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]),
    }
}

/// Read one mod-relative source asset with bounds and symlink/reparse rejection.
fn read_asset(mod_directory: &Path, relative: &str, role: &str) -> Result<Vec<u8>, SynthesisError> {
    let safe = validate_asset_path("synthesis", role, relative).map_err(|error| {
        SynthesisError::UnsafePath {
            path: relative.to_string(),
            reason: error.message().to_string(),
        }
    })?;
    let path = mod_directory.join(&safe);
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(SynthesisError::MissingAsset {
                role: role.to_string(),
                path: safe,
            });
        }
        Err(error) => return Err(SynthesisError::Io(format!("{safe}: {error}"))),
    };
    if !metadata.is_file() {
        return Err(SynthesisError::UnsafePath {
            path: safe,
            reason: "source asset is not a regular file".to_string(),
        });
    }
    assets::reject_reparse_or_symlink(&path).map_err(|error| SynthesisError::UnsafePath {
        path: safe.clone(),
        reason: error.to_string(),
    })?;
    if metadata.len() > config::MAX_ASSET_BYTES {
        return Err(SynthesisError::Io(format!(
            "{safe}: exceeds {} byte asset bound",
            config::MAX_ASSET_BYTES
        )));
    }
    fs::read(&path).map_err(|error| SynthesisError::Io(format!("{safe}: {error}")))
}

fn image_slots_to_map(values: BTreeMap<String, JsonValue>) -> JsonMap<String, JsonValue> {
    values.into_iter().collect()
}

/// Retail template grid cells (`width`/`height`): retail/legacy rows are `4` × `4`
/// (Create Game template shape).
const RETAIL_TEMPLATE_GRID_CELLS: u32 = 4;
/// Priority order for the declared template: retail rows occupy `1..=14`; the legacy
/// OpenSCPHalfCoast clone used `1`, Schema 4 places the template after the retail rows (`15`).
const SCHEMA4_TEMPLATE_PRIORITY_ORDER: u32 = 15;
/// Retail default template postcard (exact value from the legacy/retail metadata rows).
const RETAIL_TEMPLATE_POSTCARD: &str = "http://s3.amazonaws.com/sc-euwest1-prod-global/images/region_templates/missing_region_template.png";
/// Retail launcher claim-map extent in template map units: `IsometricMapController` maps template
/// map x/y linearly over a 2048-unit canvas and applies `kScaleDown = 0.125` when any `|x|` or
/// `|y|` exceeds 1024 (`696447EA.js` `IsBigMap`/`GetScreenCoord`). The big-map frame is
/// therefore `±8192` map units = a 16 km region (`±8 km`), the visible region of every retail
/// template; small-map mode is only reached when every city is within 1024 units of the centre.
const RETAIL_MAP_EXTENT_METERS: f64 = 16_384.0;

/// Convert one canonical region-centre metre coordinate into the retail launcher claim-map frame.
///
/// Retail templates store `map.cities`/`boxes`/`map.greatWorks` as canonical region-space metres
/// within the current region extent (retail Confluence is 8 km with city coordinates from `-2560`
/// to `2550`, not doubled into a fixed 16 km frame). Only regions larger than the 16 km UI frame
/// need downscaling (`32 km -> x0.5`); 2/4/8/16 km regions keep their authored metres unchanged.
/// The engine also matches a loaded city to its regional anchor by position, so scaling an 8 km
/// region up by two made every city miss its anchor and fall back to the first region city.
/// Non-finite coordinates or a zero extent map to `0`; validated regions always carry finite
/// positive extents.
fn retail_map_coordinate(meters: f64, region_extent_meters: u32) -> i64 {
    if region_extent_meters == 0 || !meters.is_finite() {
        return 0;
    }
    let extent = f64::from(region_extent_meters);
    let scale = if extent > RETAIL_MAP_EXTENT_METERS {
        RETAIL_MAP_EXTENT_METERS / extent
    } else {
        1.0
    };
    (meters * scale).round() as i64
}

/// Build the retail `boxes` array and `map` object (`{cities:[{uid,x,y,z}], greatWorks:[]}`) for
/// the region declaration metadata.
///
/// Mirrors the legacy metadata JSON field names/types: `boxes` entries are
/// `{isClaimed:"false", isFriend:"false", isTutorial:"false", x, y}` (strings for the flags; the
/// legacy/retail rows have no `width`/`height`/`uid` and use `isFriend`, not `isFriendOnly`), and
/// `map.cities[]` entries are `{uid:"<uid>", x, y, z}` with `greatWorks: []`, where `z` is the
/// city's plot-anchor terrain elevation: the derived F0 centre (`anchor_z`, `word / 32 - 1024`,
/// e.g. `-861`) for generic regions, or the shared-plot declaration's `anchorZ` for a shared-plot
/// region (matching its `0x8C9C3F0F` plot anchor and EP1/declared anchor Z, e.g. `-870`). Positions are
/// the authored `[map]` box centers converted from canonical region-space metres into the retail
/// launcher's claim-map frame (`±8192` units, canonical metres kept for regions up to 16 km and
/// downscaled by `16384 / region extent` above that; see [`retail_map_coordinate`]) and rounded
/// to integers, or `0`/`0` when no `[map]` is authored.
/// The same normalization applies to `map.greatWorks` x/y (`DrawCityPlates` maps them through the
/// same `GetScreenCoord`). `mapGeometry` and the city-list `F01DE4B1` keep canonical
/// region-space metres. City uids use the canonical structural base allocated binding uid per
/// city (single city = `STRUCTURAL_CITY_UID`, matching the fresh-city template/allocation policy).
fn retail_map_rows(
    retail: &RetailTemplate<'_>,
    region: &RegionSource,
    bound: &[&super::CityBinding],
    great_work_uids: &[u32],
    city_terrains: &[CityTerrain],
) -> (JsonValue, JsonValue) {
    let _ = retail;
    let mut boxes = Vec::with_capacity(region.cities.len());
    let mut cities = Vec::with_capacity(region.cities.len());
    for (index, city) in region.cities.iter().enumerate() {
        let (x_meters, y_meters) = region
            .map
            .as_ref()
            .and_then(|map| map.cities.iter().find(|entry| entry.city == city.name))
            .map(|entry| (entry.x_meters, entry.y_meters))
            .unwrap_or((0.0, 0.0));
        let x = retail_map_coordinate(x_meters, region.width_meters);
        let y = retail_map_coordinate(y_meters, region.height_meters);
        boxes.push(json_object([
            ("isClaimed", JsonValue::String("false".to_string())),
            ("isFriend", JsonValue::String("false".to_string())),
            ("isTutorial", JsonValue::String("false".to_string())),
            ("x", JsonValue::from(x)),
            ("y", JsonValue::from(y)),
        ]));
        let uid = bound[index].city_uid;
        // Shared-plot regions use their declared (retail/EP1) plot anchor Z for MetaData so the
        // launch row agrees with the shared-plot `0x8C9C3F0F` anchor; generic regions use the
        // city's region-terrain-derived anchor.
        let anchor_z = region
            .shared_plot
            .as_ref()
            .and_then(|declaration| {
                declaration
                    .cities
                    .iter()
                    .find(|entry| entry.city == city.name)
            })
            .map_or(f64::from(city_terrains[index].anchor_z), |entry| {
                f64::from(entry.anchor_z)
            });
        cities.push(json_object([
            ("uid", JsonValue::String(uid.to_string())),
            ("x", JsonValue::from(x)),
            ("y", JsonValue::from(y)),
            ("z", JsonValue::from(anchor_z)),
        ]));
    }
    let great_works: Vec<JsonValue> = region
        .map
        .as_ref()
        .map(|map| map.great_works.as_slice())
        .unwrap_or(&[])
        .iter()
        .map(|slot| {
            json_object([
                ("name", JsonValue::String(slot.name.clone())),
                (
                    "x",
                    JsonValue::from(retail_map_coordinate(slot.x_meters, region.width_meters)),
                ),
                (
                    "y",
                    JsonValue::from(retail_map_coordinate(slot.y_meters, region.height_meters)),
                ),
            ])
        })
        .collect();
    // `great_work_uids` is threaded for symmetry with the Simoder extension; the retail template
    // `map.greatWorks` rows carry only `{name, x, y}` (EP1 `0A98EAF0` metadata evidence; the
    // slot uid is a Simoder/routes allocation, not a retail template field).
    let _ = great_work_uids;
    let map = json_object([
        ("cities", JsonValue::Array(cities)),
        ("greatWorks", JsonValue::Array(great_works)),
    ]);
    (JsonValue::Array(boxes), map)
}

/// Canonical region-map geometry metadata (`simoder.region.map.v1`, emitted as `mapGeometry`):
/// meters in region space, origin at the region center; each city carries its box center/size
/// (meters) and the ADR-0004 icon footprint fractions
/// (`city.widthMeters/region.widthMeters` × `city.heightMeters/region.heightMeters`).
/// When `[[map.greatWorks]]` slots are authored, the additive `greatWorks` array carries each
/// slot's `id`, display `name`, centre, reserved footprint and allocated `siteUid`; mods without
/// Great Works keep the previous `simoder.region.map.v1` bytes unchanged.
fn region_map_json(map: &RegionMap, great_work_uids: &[u32]) -> JsonValue {
    let cities: Vec<JsonValue> = map
        .cities
        .iter()
        .map(|city| {
            json_object([
                ("city", JsonValue::String(city.city.clone())),
                ("xMeters", JsonValue::from(city.x_meters)),
                ("yMeters", JsonValue::from(city.y_meters)),
                ("widthMeters", JsonValue::from(city.width_meters)),
                ("heightMeters", JsonValue::from(city.height_meters)),
                (
                    "icon",
                    json_object([
                        ("widthFraction", JsonValue::from(city.icon_width_fraction)),
                        ("heightFraction", JsonValue::from(city.icon_height_fraction)),
                    ]),
                ),
            ])
        })
        .collect();
    let mut geometry = json_object([
        (
            "schema",
            JsonValue::String("simoder.region.map.v1".to_string()),
        ),
        ("unit", JsonValue::String("meters".to_string())),
        ("origin", JsonValue::String("region-center".to_string())),
        ("cities", JsonValue::Array(cities)),
    ]);
    if !map.great_works.is_empty() {
        let great_works: Vec<JsonValue> = map
            .great_works
            .iter()
            .enumerate()
            .map(|(index, slot)| {
                let site_uid = great_work_uids.get(index).copied().unwrap_or(slot.site_uid);
                json_object([
                    ("id", JsonValue::String(slot.id.clone())),
                    ("name", JsonValue::String(slot.name.clone())),
                    ("xMeters", JsonValue::from(slot.x_meters)),
                    ("yMeters", JsonValue::from(slot.y_meters)),
                    ("widthMeters", JsonValue::from(slot.width_meters)),
                    ("heightMeters", JsonValue::from(slot.height_meters)),
                    ("siteUid", JsonValue::from(site_uid)),
                ])
            })
            .collect();
        if let Some(object) = geometry.as_object_mut() {
            object.insert("greatWorks".to_string(), JsonValue::Array(great_works));
        }
    }
    geometry
}

/// Canonical JSON object: pairs are inserted in sorted key order and `serde_json` preserves a
/// deterministic key order for every feature set.
fn json_object<const N: usize>(pairs: [(&str, JsonValue); N]) -> JsonValue {
    let sorted: BTreeMap<&str, JsonValue> = pairs.into_iter().collect();
    let mut object = JsonMap::new();
    for (key, value) in sorted {
        object.insert(key.to_string(), value);
    }
    JsonValue::Object(object)
}
