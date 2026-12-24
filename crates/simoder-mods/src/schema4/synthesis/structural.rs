#![forbid(unsafe_code)]

//! Deterministic structural entry payloads.
//!
//! Besides the region/city data entries the shipped region package carries a small set of
//! structural retail entries. Three of them are **derivable from the Schema 4 identity** and are
//! emitted by [`super::plan::plan_region`]:
//!
//! - **routes** `08068AEE:<catalog>:F9B19BD3` — the trade routing table: `routes.toml` `[trade]`
//!   authoring builds the big-endian rows (`super::super::trade_routes`), and
//!   [`routes_payload`] keeps the empty 12-byte table (version 0, n = 0, m = 0) for mods without
//!   route authoring;
//! - **template binding** `00B1B104:95F4AEF0:<fnv1("{slug}_template_binding")>` — five property
//!   fields naming the routes TGI, the region/city state TGIs, the region/city uids, the template
//!   metadata TGI and the catalog-group sentinel key;
//! - **city list** `00B1B104:<city_list_group>:2B9C480C` — the city uid string, the city
//!   environment, the pinned donor city-list key, a zero float and a zero vector2.
//!
//! Payloads are built with the shared `simoder-formats` property encoder (the same one OpenSCP
//! authoring uses), so the byte layout is the retail canonical property encoding; the unit tests
//! in `tests/schema4_structural.rs` pin them byte-for-byte against the shipped package for the
//! shipped template identity (`OpenSCPHalfCoast` / `openscp_halfcoast` / `1840525230`, city uid
//! `1026`, city env `0xE11F2425`).
//!
//! The neutral region properties (extracted at runtime from installed game data) and the two
//! environment props (`00B1B104:<region>:*` and `00B1B104:<cityEnv>:494F8678`) are emitted by
//! [`super::region_props`]; the only shipped entries that remain unemitted are the two
//! global UI registry JS overrides (`67771F5C:40464200:*`), which are framework-owned and are
//! never region entries.

use simoder_formats::sc_properties::PropertyEncoding;
use simoder_formats::{Key, Kind, PropType, Property, PropertyFile, Value};

use super::retail::RetailTemplate;
use crate::schema4::{REGION_VIEW_BOX_UID_BASE, SIMODER_ENVIRONMENT_BASE};

/// Payload of the empty route map (`08068AEE:<catalog>:F9B19BD3`): 12 zero bytes.
pub const ROUTES_PAYLOAD_BYTES: usize = 12;

/// Donor-row constant key in the city-list property table (`0x9F2F9B65`): a type-0 key with
/// instance `0x6F9F6AB3` and group `0xD7EF2862`.
///
/// OpenSCP copies this value unchanged from the donor Cape Trinity city-list row (remapping only
/// the city environment group), so it is treated as an identity-independent pinned constant.
const CITY_LIST_CONSTANT_KEY: Key = Key {
    instance: 0x6F9F_6AB3,
    type_id: 0,
    group: 0xD7EF_2862,
};

/// First-city canonical uid used by default binding/city-list payloads
/// ([`REGION_VIEW_BOX_UID_BASE`], `1026`).
///
/// Production synthesis receives the **allocated** per-city uid through
/// [`super::SynthesisBinding`] (mount/allocation feeds the real values); this constant is the
/// default for the first city and for direct payload-builder calls, matching
/// [`super::SynthesisBinding::defaults_for`]. The shipped-identity parity path passes its own
/// explicit uid (`1026`) to [`binding_payload`]/[`city_list_payload`].
pub const STRUCTURAL_CITY_UID: u32 = REGION_VIEW_BOX_UID_BASE;

/// First-city canonical environment group used by default city-list/state synthesis
/// ([`SIMODER_ENVIRONMENT_BASE`], `0x534D0000`).
///
/// This is the **allocated** city environment, not the shipped donor constant
/// `0xE11F2425`: the synthesized city state header, city-list env, binding/city uid and city
/// environment prop (`494F8678`) all reference the allocated env/uid so the fresh city's saved
/// state resolves against the registered city profile. The shipped donor constant remains only in
/// the shipped-identity parity path (`encode_donor_city_state`, shipped `city_list_payload`
/// constants passed explicitly by parity tests). The region state env stays
/// [`crate::schema4::REGION_STATE_ENVIRONMENT`] (`0x6BEC5DFF`).
pub const STRUCTURAL_CITY_ENVIRONMENT: u32 = SIMODER_ENVIRONMENT_BASE;

fn scalar(hash: u32, prop_type: PropType, value: Value) -> Property {
    Property {
        hash,
        prop_type,
        kind: Kind::Scalar(value),
        encoding: PropertyEncoding::default(),
    }
}

fn array(hash: u32, prop_type: PropType, item_size: i32, values: Vec<Value>) -> Property {
    Property {
        hash,
        prop_type,
        kind: Kind::Array(values),
        encoding: PropertyEncoding {
            flags: 0,
            array_item_size: Some(item_size),
        },
    }
}

fn encode(values: Vec<Property>) -> Vec<u8> {
    let count = values.len() as u32;
    PropertyFile {
        values,
        claimed_count: count,
    }
    .encode_canonical()
    .expect("structural property values are canonical")
}

/// Property key of a TGI in the retail property encoding (`instance`, `type`, `group` order).
fn key_of(tgi: crate::schema4::synthesis::Tgi) -> Key {
    Key {
        instance: tgi.instance,
        type_id: tgi.type_id,
        group: tgi.group,
    }
}

/// Payload of the empty route map: 12 zero bytes.
pub fn routes_payload() -> Vec<u8> {
    vec![0_u8; ROUTES_PAYLOAD_BYTES]
}

/// Payload of the template binding entry for `retail` and one city uid.
///
/// Property fields (shipped `00B1B104:95F4AEF0:C10F5D9E`, 128 B):
/// `0x19F5C77C` = routes TGI; `0x46066280` = `[region state, city state]`; `0x46066281` =
/// `[0, city_uid]`; `0xF240A8CA` = template metadata TGI; `0xF9F3E7BE` = `(0xFFFFFFFF, type 0,
/// catalog group)` sentinel.
pub fn binding_payload(retail: &RetailTemplate<'_>, city_uid: u32) -> Vec<u8> {
    binding_payload_for_cities(retail, &[(city_uid, retail.city_state().instance)])
}

/// Payload of the template binding entry for `retail` and an ordered list of cities.
///
/// Each input is `(city uid, per-city state instance)` in binding/city-list order. The
/// `0x46066280` key array is `[region state, city-state pool[0], pool[1], …]` and `0x46066281`
/// is `[0, city_uid[0], city_uid[1], …]` (retail multi-city evidence: region `7439CB9C` followed
/// by `08068AED:<catalog>:pool[i]` in pool order, uids `0, 1026+i`). A single city delegates to
/// [`binding_payload`] and stays byte-identical to the shipped `C10F5D9E` entry.
pub fn binding_payload_for_cities(retail: &RetailTemplate<'_>, cities: &[(u32, u32)]) -> Vec<u8> {
    let metadata = retail.template_metadata();
    let mut state_keys = Vec::with_capacity(1 + cities.len());
    state_keys.push(Value::Key(key_of(retail.region_state())));
    for (_, instance) in cities {
        state_keys.push(Value::Key(key_of(crate::schema4::synthesis::Tgi {
            type_id: super::retail::RETAIL_STATE_TYPE,
            group: retail.catalog_group(),
            instance: *instance,
        })));
    }
    let mut uids = Vec::with_capacity(1 + cities.len());
    uids.push(Value::Int32(0));
    for (city_uid, _) in cities {
        uids.push(Value::Int32(*city_uid as i32));
    }
    encode(vec![
        scalar(
            0x19F5_C77C,
            PropType::Key,
            Value::Key(key_of(retail.routes())),
        ),
        array(0x4606_6280, PropType::Key, 12, state_keys),
        array(0x4606_6281, PropType::Int32, 4, uids),
        scalar(0xF240_A8CA, PropType::Key, Value::Key(key_of(metadata))),
        scalar(
            0xF9F3_E7BE,
            PropType::Key,
            Value::Key(Key {
                instance: 0xFFFF_FFFF,
                type_id: 0,
                group: metadata.group,
            }),
        ),
    ])
}

/// Payload of the city-list entry for `retail`, one city uid and its environment group.
///
/// Property fields (shipped `00B1B104:A53A3CF6:2B9C480C`, 120 B): `0x0543BC96` = uid strings;
/// `0x16B7B1EF` = city environments; `0x9F2F9B65` = pinned donor city-list key;
/// `0xC0B13E7E` = zero float; `0xF01DE4B1` = zero vector2.
pub fn city_list_payload(
    retail: &RetailTemplate<'_>,
    city_uid: u32,
    city_environment: u32,
) -> Vec<u8> {
    city_list_payload_for_cities(retail, &[(city_uid, city_environment, [0.0, 0.0])])
}

/// Payload of the city-list entry for `retail` and an ordered list of cities.
///
/// Each input is `(city uid, city environment, region-map position)`: the position is the city's
/// box center in canonical region-space meters (`[x, y]`, origin at the region center) emitted as
/// the `0xF01DE4B1` `Vector2` array; pass `[0.0, 0.0]` for the legacy canonical zero vector.
/// Arrays are aligned by city index and multi-city safe (one element per city, in the given
/// order); the single-city entry is [`city_list_payload`].
pub fn city_list_payload_for_cities(
    retail: &RetailTemplate<'_>,
    cities: &[(u32, u32, [f32; 2])],
) -> Vec<u8> {
    // The template parameter keeps the signature symmetric with `binding_payload` and documents
    // which template the canonical city-list group (`retail.city_list()`) belongs to.
    let _ = retail;
    encode(vec![
        // String8 array: retail declares a fixed 16-byte item stride (`TEXT_ARRAY_ITEM_SIZE` in
        // `sc-properties`); the item payload itself is a length-prefixed string.
        array(
            0x0543_BC96,
            PropType::String8,
            16,
            cities
                .iter()
                .map(|(city_uid, _, _)| Value::String8(city_uid.to_string()))
                .collect(),
        ),
        array(
            0x16B7_B1EF,
            PropType::UInt32,
            4,
            cities
                .iter()
                .map(|(_, city_environment, _)| Value::UInt32(*city_environment))
                .collect(),
        ),
        array(
            0x9F2F_9B65,
            PropType::Key,
            12,
            cities
                .iter()
                .map(|_| Value::Key(CITY_LIST_CONSTANT_KEY))
                .collect(),
        ),
        array(
            0xC0B1_3E7E,
            PropType::Float,
            4,
            cities.iter().map(|_| Value::Float(0.0)).collect(),
        ),
        array(
            0xF01D_E4B1,
            PropType::Vector2,
            8,
            cities
                .iter()
                .map(|(_, _, position)| Value::Vector2(*position))
                .collect(),
        ),
    ])
}
