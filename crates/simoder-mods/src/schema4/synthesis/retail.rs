#![forbid(unsafe_code)]

//! Retail TGI identity table for Schema 4 synthesis.
//!
//! The shipped SuperFlat package (713 entries) and the OpenSCP authoring pipeline that
//! built it (`Simoder-OpenSCP/crates/sc-properties/src/region_authoring/retail.rs`) pin the retail
//! identities below. Each formula cites its evidence:
//!
//! | role | retail TGI | anchor |
//! | --- | --- | --- |
//! | `region.declaration` | `0A98EAF0 : catalog : 4529F96F` | package `0A98EAF0:77FA899E:4529F96F`; `retail.rs:423` |
//! | `terrain.height` (derived city F0) | `03E421F0 : city_env : 8238C400` | package `03E421F0:E11F2425:8238C400`; `retail.rs:315-330` |
//! | `city.egb` (city state) | `08068AED : catalog : 031BDB87` | package `08068AED:77FA899E:031BDB87` (34.6 MB state); `retail.rs:454-472` |
//! | region state (no plan role yet) | `08068AED : catalog : 7439CB9C` | package `08068AED:77FA899E:7439CB9C` (2.18 MB state) |
//! | `ui.isometricMap` | `2F7D0004 : 0 : fnv1("{template}_IsometricMap")` | package `473C0D98`; `retail.rs:592-604` |
//! | `ui.loadingBackdrop` | `2F7D0004 : 0 : fnv1("{template}_LoadingBackDrop")` | package `F7011803`; `retail.rs:594-604` |
//! | `ui.browseSellSheet` | `2F7D0004 : 0 : fnv1("BrowseSellSheet_{template}")` | package `5803C18E`; `retail.rs:597-604` |
//! | `ui.thumb` | `2F7D0004 : 0 : fnv1("thumb-{template}")` | package `21F2F3A5`; `retail.rs:598-604` |
//! | `city.icon` / `city.zoom` (claim-card city image) | `2F7D0004 : 0 : fnv1("{template}_{uid}_Zoom")` | package `CapeTrinity_1026_Zoom` (`0x6C4E0B2B`); launcher `DrawZoomSlice` (`696447EA.js:457,467,207644`) |
//! | locale table (merged) | `0A98EAF0 : 02FABF01 : fnv1("{template}")` | package `0A98EAF0:02FABF01:477A301C`; `retail.rs:559-590` |
//! | bindings | `00B1B104 : 95F4AEF0 : fnv1("{slug}_template_binding")` | package `00B1B104:95F4AEF0:C10F5D9E`; `retail.rs:500-508` |
//! | city list | `00B1B104 : fnv1("00000000_citylist_{region_id}")\|0x80000000 : 2B9C480C` | package `00B1B104:A53A3CF6:2B9C480C`; `retail.rs:103-111` |
//! | city environment prop | `00B1B104 : fnv1("{slug}_city_environment") : 494F8678` | package `00B1B104:E11F2425:494F8678`; `retail.rs:95-97,260` |
//! | region environment prop | `00B1B104 : fnv1("{region_id}") : 494F8678` | package `00B1B104:6BEC5DFF:494F8678`; `retail.rs:91-93,252` |
//! | region descriptor | `00B1B104 : fnv1("{region_id}") : 51E7A18D` | package `00B1B104:6BEC5DFF:51E7A18D`; `retail.rs:234,252` |
//! | routes | `08068AEE : catalog : F9B19BD3` | package `08068AEE:77FA899E:F9B19BD3`; `retail.rs:29,451` |
//!
//! The shipped template is `OpenSCPHalfCoast` (group slug `openscp_halfcoast`) with region numeric
//! id `1840525230`: its groups hash to the package groups `6BEC5DFF` (region), `E11F2425` (city
//! environment), `77FA899E` (template resources / catalog) and `A53A3CF6` (city list). The shipped
//! region group is `0x6BEC5DFF` because `fnv1_lower("1840525230") == 0x6BEC5DFF`; the fixed
//! `REGION_STATE_ENVIRONMENT` donor constant (`0x6BEC5DFF`) is only the shipped/donor identity.
//! Schema 4 derives each region's own environment group from its numeric id
//! (`fnv1_lower(region_numeric_id)`), matching the
//! retail invariant that a region's site-0 EGB state header environment equals the unique region
//! group of its F0/ED tiles and region props (15/15 retail EP1 regions). A fixed donor group made
//! every installed Schema 4 region share the same region-scope TGIs, so the first mounted flat
//! region's F0/ED/props shadowed the active region's terrain (multi-region collision).
//!
//! # Roles that keep the SMRW/SMOD placeholder
//!
//! - `city.declaration`: embedded in region metadata JSON (`map.cities`/`boxes`), no standalone TGI;
//! - `city.deposits.*`: per-city state maps **inside** the city state resource (`0x08068AED`), ids
//!   `0xD779C976`/`0xD74AF22B`/`0x76D10FF2`/`0x0F92DC56`; no standalone TGI and no standalone plan
//!   entry (the state map is the native carrier; authored mask PNGs are source assets);
//! - `locale.*`: the retail locale table is one merged table per template (`retail.locale_table()`);
//!   per-file entries stay placeholders until a later merge;
//! - `terrain.control`/`terrain.normal`: render-time/derived, no retail package entry;
//! - `region.terrain`: retail region terrain is 341 `03E421F0` + 341 `03E421ED` tile entries in the
//!   region group, not one entry (tile instances from OpenSCP `region_write.rs`/`region_map.rs`);
//! - `region.icon`: no artwork slot in the shipped package (only the four UI slots and the
//!   per-city Zoom slice); `city.icon` (and the region-artwork `city.zoom` fallback) map to the
//!   retail city claim image `2F7D0004:0:fnv1_lower("{template}_{uid}_Zoom")`;
//! - multi-city regions: the city F0 instance is the constant `8238C400` under each allocated
//!   city environment; the city state uses the pinned per-city pool
//!   [`RETAIL_CITY_STATE_INSTANCES`] in binding/city-list order (single-city = `031BDB87`);
//!   the plan overrides the state instance for multi-city.
//!
//! `simoder_core::fnv1_name_hash` (FNV-1 over lowercased bytes) is the shared hash helper cited by
//! OpenSCP `region_3d::fnv1_lower`; no second FNV implementation lives here.

use simoder_core::{Tgi, fnv1_name_hash};
use thiserror::Error;

use super::EntryRole;

/// Retail property/record resource type (`type.prop`).
pub const RETAIL_PROP_TYPE: u32 = simoder_formats::symbol_dictionary::PROP_TYPE_ID;
/// Retail city/region height-field (`F0`) resource type (`type.raster16`).
pub const RETAIL_F0_TYPE: u32 = simoder_formats::symbol_dictionary::RASTER16_TYPE_ID;
/// Retail ED ground-field tile resource type (`type.raster32`, 128² u32 lanes).
pub const RETAIL_ED_TYPE: u32 = simoder_formats::symbol_dictionary::RASTER32_TYPE_ID;
/// Retail EcoGame bootstrap/state resource type (`type.egb_state`).
pub const RETAIL_STATE_TYPE: u32 = simoder_formats::symbol_dictionary::EGB_STATE_TYPE_ID;
/// Retail routes / EcoPathSet entry type (`type.routes`).
pub const RETAIL_ROUTES_TYPE: u32 = simoder_formats::symbol_dictionary::ROUTES_TYPE_ID;
/// Retail JSON/metadata + locale table resource type (`type.json`).
pub const RETAIL_TEXT_TYPE: u32 = simoder_formats::symbol_dictionary::JSON_TYPE_ID;
/// Retail PNG artwork resource type (`type.png`).
pub const RETAIL_UI_TYPE: u32 = simoder_formats::symbol_dictionary::PNG_TYPE_ID;
/// Template metadata instance (`0x4529F96F`) in the catalog group.
pub const RETAIL_TEMPLATE_METADATA_INSTANCE: u32 = 0x4529_F96F;
/// City state (EGB) instance (`0x031BDB87`, 34.6 MB raw) in the catalog group.
pub const RETAIL_CITY_STATE_INSTANCE: u32 = 0x031B_DB87;
/// Regional site-0 state instance (`0x7439CB9C`, 2.18 MB raw) in the catalog group.
pub const RETAIL_REGION_STATE_INSTANCE: u32 = 0x7439_CB9C;

/// Multi-city per-city state instance pool (`08068AED:<catalog>:<instance>`), pinned from the
/// retail expansion region packages (`SimCityDataEP1.package`).
///
/// City `i` in city-list/binding order (uid `1026 + i` in retail) owns
/// `RETAIL_CITY_STATE_INSTANCES[i]`; the region state is always [`RETAIL_REGION_STATE_INSTANCE`]
/// (`0x7439CB9C`). Evidence: binding key arrays (`0x46066280`) of three EP1 regions list
/// `[region state, pool[0..N]]` in this exact order for N = 2, 8 and 16 cities, and the shipped
/// single-city SuperFlat binding uses `pool[0] = 0x031BDB87`. The prefix is identical across
/// regions (indices 0..N-1); retail regions have at most 16 cities. The pool is **not yet wired**
/// into the synthesis plan (the plan uses it for multi-city binding/state entries). `None` outside
/// `1..=16`.
pub const RETAIL_CITY_STATE_INSTANCES: [u32; 16] = [
    0x031B_DB87,
    0x031B_DB86,
    0x031B_DB89,
    0x031B_DB88,
    0x021B_DA2E,
    0x021B_DA2F,
    0x021B_DA2C,
    0x021B_DA2D,
    0x021B_DA2A,
    0x021B_DA2B,
    0x021B_DA28,
    0x021B_DA29,
    0x021B_DA26,
    0x021B_DA27,
    0x051B_DEE7,
    0x051B_DEE6,
];

/// First `city_count` per-city state instances in binding/city-list order (pinned pool).
///
/// Returns `None` for `0` or more than 16 cities (no retail multi-city region exceeds 16 cities).
pub fn city_state_instances(city_count: usize) -> Option<&'static [u32]> {
    if (1..=RETAIL_CITY_STATE_INSTANCES.len()).contains(&city_count) {
        Some(&RETAIL_CITY_STATE_INSTANCES[..city_count])
    } else {
        None
    }
}
/// Routes instance (`0xF9B19BD3`) in the catalog group; 12 zero bytes when empty.
pub const RETAIL_ROUTES_INSTANCE: u32 = 0xF9B1_9BD3;
/// Single-city height F0 instance (`0x8238C400`) in the city environment group.
pub const RETAIL_CITY_F0_INSTANCE: u32 = 0x8238_C400;
/// City-list property instance (`0x2B9C480C`).
pub const RETAIL_CITY_LIST_INSTANCE: u32 = 0x2B9C_480C;
/// Environment property instance (`prop.resource.region_environment`) on both the region and city
/// records.
pub const RETAIL_ENVIRONMENT_INSTANCE: u32 =
    simoder_formats::symbol_dictionary::ENVIRONMENT_PROP_INSTANCE;
/// Region descriptor property instance (`prop.resource.region_descriptor`; carries
/// `prop.region.visible_size`).
pub const RETAIL_REGION_DESCRIPTOR_INSTANCE: u32 =
    simoder_formats::symbol_dictionary::REGION_DESCRIPTOR_PROP_INSTANCE;
/// Bindings property group (`0x95F4AEF0`).
pub const RETAIL_BINDINGS_GROUP: u32 = 0x95F4_AEF0;
/// Region-template locale table group (`0x02FABF01`).
pub const RETAIL_LOCALE_GROUP: u32 = 0x02FA_BF01;

/// Template identity parameters needed to derive the retail groups and TGIs.
///
/// `template` is the region template display name (`OpenSCPHalfCoast` in the shipped package,
/// the region name as authored for a Schema 4 mod); `slug` is the group namespace name; and
/// `region_numeric_id` is the region identity string hashed into the region group and city-list
/// group (`1840525230` for the shipped OpenSCP package; OpenSCP `retail.rs:103-111` hashes the
/// region identity string).
///
/// Policy (lead decision): [`Self::for_region`] keeps `template = region name as authored`,
/// derives `slug = sanitize_slug(region_name)` (lowercase, non-alphanumerics collapsed to `_`), and
/// `region_numeric_id = FNV-1a-32(slug)` formatted as decimal. [`region_identities`] collision-checks
/// a batch of region names on slug, numeric id and catalog group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetailTemplate<'a> {
    template: &'a str,
    slug: String,
    region_numeric_id: String,
}

impl<'a> RetailTemplate<'a> {
    /// Build the table for explicit template parameters (used by parity tests and callers that
    /// carry a region numeric id).
    pub fn new(template: &'a str, slug: &str, region_numeric_id: &str) -> Self {
        Self {
            template,
            slug: slug.to_string(),
            region_numeric_id: region_numeric_id.to_string(),
        }
    }

    /// Deterministic schema-4 policy parameters for a region name (lead decision):
    /// `template` = the region name as authored, `slug` = [`sanitize_slug`] of the name, and
    /// `region_numeric_id` = decimal FNV-1a-32 of the slug.
    pub fn for_region(region_name: &'a str) -> Self {
        let slug = sanitize_slug(region_name);
        let region_numeric_id = fnv1a_32(slug.as_bytes()).to_string();
        Self::new(region_name, &slug, &region_numeric_id)
    }

    /// Template display name.
    pub const fn template(&self) -> &'a str {
        self.template
    }

    /// Region numeric id string.
    pub fn region_numeric_id(&self) -> &str {
        &self.region_numeric_id
    }

    /// Group slug (`openscp_halfcoast` for the shipped template).
    pub fn slug(&self) -> &str {
        &self.slug
    }

    /// Template catalog group: `fnv1_lower("{template_lower}_template_resources")`.
    ///
    /// Shipped: `0x77FA899E` (`openscp_halfcoast`), equal to the metadata `key` `2012907934`.
    pub fn catalog_group(&self) -> u32 {
        fnv1_name_hash(&format!("{}_template_resources", self.slug))
    }

    /// City environment group: `fnv1_lower("{template_lower}_city_environment")`.
    ///
    /// Shipped: `0xE11F2425`.
    pub fn city_environment_group(&self) -> u32 {
        fnv1_name_hash(&format!("{}_city_environment", self.slug))
    }

    /// Region-scope group: `fnv1_lower(region_numeric_id)` — the per-region environment the
    /// regional site-0 EGB state header declares.
    ///
    /// The engine resolves region-scope entries (region F0/ED tiles, region props, region
    /// environment/descriptor props) and the region state's `InitGame` environment through the
    /// region environment group read from the regional site-0 state. Retail installs one unique
    /// group per region: across the 15 EP1 region states every header environment equals its own
    /// F0/ED tile group and all 15 groups are distinct. Deriving the group from the region numeric
    /// id keeps that invariant and makes concurrently mounted Schema 4 regions collision-free; a
    /// single shared donor group (`0x6BEC5DFF`) let the first mounted flat package shadow every
    /// other region's terrain. The fixed group fixes the state/terrain mismatch at the cost of a
    /// multi-region collision, observed live as flat region terrain and missing water.
    /// The shipped OpenSCPHalfCoast identity (`1840525230`) hashes to `0x6BEC5DFF`, so
    /// shipped-identity parity stays byte-exact; the numeric id stays the region descriptor
    /// `String8` (`0x4EE97F5B`) and catalog/city-list/binding derivations are unchanged.
    pub fn region_group(&self) -> u32 {
        fnv1_name_hash(&self.region_numeric_id)
    }

    /// City-list group: `fnv1_lower("00000000_citylist_{region_numeric_id}") | 0x80000000`.
    ///
    /// Shipped: `0xA53A3CF6`; matches `retail.rs:103-111` (`MakeCityListGroupID`).
    pub fn city_list_group(&self) -> u32 {
        fnv1_name_hash(&format!("00000000_citylist_{}", self.region_numeric_id)) | 0x8000_0000
    }

    /// Template binding instance: `fnv1_lower("{template_lower}_template_binding")`.
    ///
    /// Shipped: `0xC10F5D9E` in group `0x95F4AEF0`; matches `retail.rs:500-508`.
    pub fn binding_instance(&self) -> u32 {
        fnv1_name_hash(&format!("{}_template_binding", self.slug))
    }

    /// Region/template metadata JSON entry (`0A98EAF0 : catalog : 4529F96F`).
    pub fn template_metadata(&self) -> Tgi {
        Tgi {
            type_id: RETAIL_TEXT_TYPE,
            group: self.catalog_group(),
            instance: RETAIL_TEMPLATE_METADATA_INSTANCE,
        }
    }

    /// City state / EGB entry (`08068AED : catalog : 031BDB87`).
    pub fn city_state(&self) -> Tgi {
        Tgi {
            type_id: RETAIL_STATE_TYPE,
            group: self.catalog_group(),
            instance: RETAIL_CITY_STATE_INSTANCE,
        }
    }

    /// Regional site-0 state entry (`08068AED : catalog : 7439CB9C`).
    pub fn region_state(&self) -> Tgi {
        Tgi {
            type_id: RETAIL_STATE_TYPE,
            group: self.catalog_group(),
            instance: RETAIL_REGION_STATE_INSTANCE,
        }
    }

    /// Routes entry (`08068AEE : catalog : F9B19BD3`).
    pub fn routes(&self) -> Tgi {
        Tgi {
            type_id: RETAIL_ROUTES_TYPE,
            group: self.catalog_group(),
            instance: RETAIL_ROUTES_INSTANCE,
        }
    }

    /// City height F0 entry (`03E421F0 : city_environment : 8238C400`; single-city donor instance).
    pub fn city_height(&self) -> Tgi {
        Tgi {
            type_id: RETAIL_F0_TYPE,
            group: self.city_environment_group(),
            instance: RETAIL_CITY_F0_INSTANCE,
        }
    }

    /// Template binding property (`00B1B104 : 95F4AEF0 : binding_instance`).
    pub fn bindings(&self) -> Tgi {
        Tgi {
            type_id: RETAIL_PROP_TYPE,
            group: RETAIL_BINDINGS_GROUP,
            instance: self.binding_instance(),
        }
    }

    /// City-list property (`00B1B104 : city_list_group : 2B9C480C`).
    pub fn city_list(&self) -> Tgi {
        Tgi {
            type_id: RETAIL_PROP_TYPE,
            group: self.city_list_group(),
            instance: RETAIL_CITY_LIST_INSTANCE,
        }
    }

    /// City environment property (`00B1B104 : city_environment : 494F8678`).
    pub fn city_environment(&self) -> Tgi {
        Tgi {
            type_id: RETAIL_PROP_TYPE,
            group: self.city_environment_group(),
            instance: RETAIL_ENVIRONMENT_INSTANCE,
        }
    }

    /// Region environment property (`00B1B104 : region_group : 494F8678`).
    pub fn region_environment(&self) -> Tgi {
        Tgi {
            type_id: RETAIL_PROP_TYPE,
            group: self.region_group(),
            instance: RETAIL_ENVIRONMENT_INSTANCE,
        }
    }

    /// Region descriptor property (`00B1B104 : region_group : 51E7A18D`; visible size property).
    pub fn region_descriptor(&self) -> Tgi {
        Tgi {
            type_id: RETAIL_PROP_TYPE,
            group: self.region_group(),
            instance: RETAIL_REGION_DESCRIPTOR_INSTANCE,
        }
    }

    /// Merged region-template locale table (`0A98EAF0 : 02FABF01 : fnv1_lower(template)`).
    ///
    /// Shipped: `0A98EAF0:02FABF01:477A301C` for `OpenSCPHalfCoast`; matches `retail.rs:559-590`.
    pub fn locale_table(&self) -> Tgi {
        Tgi {
            type_id: RETAIL_TEXT_TYPE,
            group: RETAIL_LOCALE_GROUP,
            instance: fnv1_name_hash(self.template),
        }
    }

    /// Retail UI artwork TGI for one `ui.*` slot, when the slot has a retail artwork name.
    ///
    /// Slot names from `retail.rs:594-604`: `{template}_IsometricMap`,
    /// `{template}_LoadingBackDrop`, `BrowseSellSheet_{template}`, `thumb-{template}`; type
    /// `0x2F7D0004`, group `0`, instance `fnv1_lower(name)`.
    pub fn ui_artwork(&self, role: &str) -> Option<Tgi> {
        let name = match role {
            "ui.isometricMap" => format!("{}_IsometricMap", self.template),
            "ui.loadingBackdrop" => format!("{}_LoadingBackDrop", self.template),
            "ui.browseSellSheet" => format!("BrowseSellSheet_{}", self.template),
            "ui.thumb" => format!("thumb-{}", self.template),
            _ => return None,
        };
        Some(Tgi {
            type_id: RETAIL_UI_TYPE,
            group: 0,
            instance: fnv1_name_hash(&name),
        })
    }

    /// Retail claim-card city image TGI for one allocated city uid.
    ///
    /// The launcher region map draws `<template>_<uid>_Zoom.png` as the city picture behind the
    /// Claim City popup (`IsometricMapController.GetZoomSliceID` / `DrawZoomSlice` in
    /// `67771F5C:40464200:696447EA`, preloaded from `mRestServerURL` and resolved by the game's
    /// asset service): retail packs carry it as `2F7D0004:0:fnv1_lower("{template}_{uid}_Zoom")`
    /// (`CapeTrinity_1026_Zoom` = `0x6C4E0B2B`, 350×245 PNG). Without the resource the SVG image
    /// falls back to the blue "?" placeholder, which is what custom templates showed. Synthesis
    /// fills this TGI per city: an authored `city.icon`, else a 350×245 `ui.isometricMap` crop
    /// (see `city_image::derive_city_zoom`), else a resized `ui.thumb`/`ui.browseSellSheet`.
    pub fn city_zoom(&self, city_uid: u32) -> Tgi {
        let name = format!("{}_{}_Zoom", self.template, city_uid);
        Tgi {
            type_id: RETAIL_UI_TYPE,
            group: 0,
            instance: fnv1_name_hash(&name),
        }
    }

    /// Retail TGI for a planned entry role, when the retail identity is pinned and unambiguous.
    ///
    /// City-scoped roles are emitted per city: the derived `terrain.height` (city F0 from region terrain) uses the constant `8238C400`
    /// instance under the allocated city environment group, `city.egb` uses the pinned per-city
    /// state pool (the plan overrides the instance via `native_instance` for multi-city), the
    /// city environment property is emitted once per city, and the template binding / city list
    /// carry every city. `single_city` is retained for API compatibility; no role is gated on it.
    pub fn retail_identity(&self, role: &EntryRole, single_city: bool) -> Option<Tgi> {
        let _ = single_city;
        match role {
            EntryRole::RegionDeclaration => Some(self.template_metadata()),
            EntryRole::RegionState => Some(self.region_state()),
            EntryRole::TerrainHeight { .. } => Some(self.city_height()),
            EntryRole::OpaqueEgb { .. } => Some(self.city_state()),
            EntryRole::UiImage { role, .. } => self.ui_artwork(role),
            EntryRole::LocaleTable { .. } => Some(self.locale_table()),
            EntryRole::RegionTerrain { instance, .. } => Some(Tgi {
                type_id: RETAIL_F0_TYPE,
                group: self.region_group(),
                instance: *instance,
            }),
            EntryRole::RegionEd { instance, .. } => Some(Tgi {
                type_id: RETAIL_ED_TYPE,
                group: self.region_group(),
                instance: *instance,
            }),
            EntryRole::RegionProp { instance } => Some(Tgi {
                type_id: RETAIL_PROP_TYPE,
                group: self.region_group(),
                instance: *instance,
            }),
            EntryRole::CityEnvironment { .. } => Some(self.city_environment()),
            EntryRole::RegionRoutes => Some(self.routes()),
            EntryRole::TemplateBinding => Some(self.bindings()),
            EntryRole::CityList => Some(self.city_list()),
            EntryRole::CityDeclaration { .. } | EntryRole::TerrainControl { .. } => None,
        }
    }
}

/// Deterministic sanitized lowercase group slug for a region name.
///
/// ASCII alphanumerics are lowercased; every other character (`.`, `-`, `_`, spaces, …) becomes
/// `_`; runs of `_` collapse and leading/trailing `_` are trimmed. An empty result becomes
/// `"region"`. This is the policy for group namespaces; it is not a retail rule (the shipped
/// OpenSCP slug `openscp_halfcoast` was authored separately from `OpenSCPHalfCoast`).
pub fn sanitize_slug(region_name: &str) -> String {
    let mut slug = String::with_capacity(region_name.len());
    let mut last_underscore = false;
    for character in region_name.chars() {
        if character.is_ascii_alphanumeric() {
            slug.push(character.to_ascii_lowercase());
            last_underscore = false;
        } else if !last_underscore && !slug.is_empty() {
            slug.push('_');
            last_underscore = true;
        }
    }
    let trimmed = slug.trim_end_matches('_');
    if trimmed.is_empty() {
        "region".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Stable 32-bit FNV-1a over `bytes` (offset basis `0x811C9DC5`, prime `0x01000193`).
pub fn fnv1a_32(bytes: &[u8]) -> u32 {
    let mut hash: u32 = 0x811C_9DC5;
    for byte in bytes {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

/// One region's deterministic retail identity triple.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegionIdentity {
    /// Region name as authored (the retail template display name).
    pub template: String,
    /// Sanitized lowercase group slug.
    pub slug: String,
    /// Decimal FNV-1a-32 of the slug (used as the region identity string).
    pub region_numeric_id: String,
}

impl RegionIdentity {
    /// Borrow this identity as a [`RetailTemplate`].
    pub fn template(&self) -> RetailTemplate<'_> {
        RetailTemplate::new(&self.template, &self.slug, &self.region_numeric_id)
    }

    /// Catalog group derived from the slug.
    pub fn catalog_group(&self) -> u32 {
        self.template().catalog_group()
    }

    /// Region group derived from the region numeric id.
    pub fn region_group(&self) -> u32 {
        self.template().region_group()
    }
}

/// Collision found while allocating a batch of region identities.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RegionIdentityError {
    /// Two regions sanitize to the same slug.
    #[error("region identity collision: '{first}' and '{second}' both map to slug '{slug}'")]
    SlugCollision {
        /// Earlier region name in the batch.
        first: String,
        /// Later region name in the batch.
        second: String,
        /// Shared slug.
        slug: String,
    },
    /// Two regions produce the same numeric id (only possible through a hash collision).
    #[error(
        "region identity collision: '{first}' and '{second}' both map to region numeric id \
         '{region_numeric_id}'"
    )]
    NumericIdCollision {
        /// Earlier region name in the batch.
        first: String,
        /// Later region name in the batch.
        second: String,
        /// Shared numeric id.
        region_numeric_id: String,
    },
    /// Two regions produce the same catalog group (only possible through an FNV-1 collision).
    #[error(
        "region identity collision: '{first}' and '{second}' both map to catalog group 0x{group:08X}"
    )]
    CatalogGroupCollision {
        /// Earlier region name in the batch.
        first: String,
        /// Later region name in the batch.
        second: String,
        /// Shared catalog group.
        group: u32,
    },
    /// Two regions produce the same region environment group (only possible through an FNV-1
    /// collision). Region-scope F0/ED/props and the region state header environment would
    /// collide, exactly like the fixed-group defect this derivation replaces.
    #[error(
        "region identity collision: '{first}' and '{second}' both map to region environment group 0x{group:08X}"
    )]
    RegionGroupCollision {
        /// Earlier region name in the batch.
        first: String,
        /// Later region name in the batch.
        second: String,
        /// Shared region environment group.
        group: u32,
    },
}

/// Allocate deterministic retail identities for a batch of region names, collision-checked.
///
/// Order is the input order; the first colliding pair fails closed with a typed
/// [`RegionIdentityError`] naming both regions. Collisions are checked on slug, region numeric id
/// region environment group and catalog group before any identity is returned.
///
/// # Errors
///
/// Returns [`RegionIdentityError`] for the first slug, numeric-id, region-environment-group or
/// catalog-group collision.
pub fn region_identities(regions: &[&str]) -> Result<Vec<RegionIdentity>, RegionIdentityError> {
    let identities: Vec<RegionIdentity> = regions
        .iter()
        .map(|region| {
            let template = RetailTemplate::for_region(region);
            RegionIdentity {
                template: region.to_string(),
                slug: template.slug().to_string(),
                region_numeric_id: template.region_numeric_id().to_string(),
            }
        })
        .collect();
    for (index, identity) in identities.iter().enumerate() {
        for other in &identities[..index] {
            if other.slug == identity.slug {
                return Err(RegionIdentityError::SlugCollision {
                    first: other.template.clone(),
                    second: identity.template.clone(),
                    slug: identity.slug.clone(),
                });
            }
            if other.region_numeric_id == identity.region_numeric_id {
                return Err(RegionIdentityError::NumericIdCollision {
                    first: other.template.clone(),
                    second: identity.template.clone(),
                    region_numeric_id: identity.region_numeric_id.clone(),
                });
            }
            if other.region_group() == identity.region_group() {
                return Err(RegionIdentityError::RegionGroupCollision {
                    first: other.template.clone(),
                    second: identity.template.clone(),
                    group: identity.region_group(),
                });
            }
            if other.catalog_group() == identity.catalog_group() {
                return Err(RegionIdentityError::CatalogGroupCollision {
                    first: other.template.clone(),
                    second: identity.template.clone(),
                    group: identity.catalog_group(),
                });
            }
        }
    }
    Ok(identities)
}
