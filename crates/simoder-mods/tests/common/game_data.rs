//! Test-only game-data provider for the runtime unit-template extraction.
//!
//! Integration tests never ship EA bytes in the repository. [ensure_game_data] configures the
//! runtime extractor with the first usable real source:
//!
//! 1. `SIMODER_SIMCITY_DATA_DIR` (when set);
//! 2. the local installed `C:\Games\SimCity\SimCityData` package directory;
//! 3. otherwise a synthesized package with authored (non-EA) records.
//!
//! When none is usable it synthesizes a small DBPF package with three synthetic EGB states that
//! carry authored (non-EA) unit records at the required family ids, source instances and slots, and
//! configures the runtime extractor to read that package. Tests therefore exercise the real
//! extraction code path without requiring EA bytes on disk; only the pinned EA-parity assertions
//! consult [using_real_game_data] and skip when the synthetic source is active.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::OnceLock;

use simoder_core::Tgi;
use simoder_formats::build_resource_overlay;
use simoder_formats::sc_properties::PropertyEncoding;
use simoder_formats::symbol_dictionary;
use simoder_formats::{Kind, PROPERTY_RESOURCE_TYPE, PropType, Property, PropertyFile, Value};
use simoder_mods::schema4::{
    AIR_PORTAL_ID, BOAT_PORTAL_ID, CASPIAR_TEMPLATE_CATALOG_GROUP, CITY_BOX_ID,
    CITY_ZONES_STOCK_INSTANCE, CITY_ZONES_STOCK_RAW_BYTES, CONFLUENCE_CITY_STATE_INSTANCES,
    CONFLUENCE_SHAPE_TEMPLATE_GROUP, CONFLUENCE_SHAPE_TEMPLATE_SLOTS, CONTROLLER_ID, DATA_VIEW_ID,
    DepositBinTiers, EGB_STATE_RESOURCE_TYPE, EP1_APPROACH_MARKER_ID, EP1_INTERCHANGE_FOREIGN_ID,
    EP1_INTERCHANGE_MARKER_ID, EP1_JUNCTION_MARKER_ID, EP1_TRADE_HUB_FAMILY_BASE,
    FOREST_STATE_LAYER_ID, GREAT_WORK_CITY_LINK_ID, GREAT_WORK_CITY_PROXY_ID, HAS_COAL_BIN_ID,
    HAS_OIL_BIN_ID, HAS_ORE_BIN_ID, HAS_WATER_BIN_ID, HIGHWAY_ENTRY_ID, HIGHWAY_Z,
    IDENTITY_ROTATION, MAP_HANDLER_ID, RAIL_PORTAL_ID, REGION_AUX_NORTH_ID, REGION_AUX_SOUTH_ID,
    REGION_PROP_GAME_DATA_INSTANCES, REGION_PROP_GROUP, REGION_UNIT_MAP_HALF,
    REGION_ZONES_STOCK_INSTANCE, ROAD_AUX_TAIL_ID, ROAD_PORTAL_ID, ROUTE_CONTROLLER_ID,
    SHAPE_TEMPLATE_STATES, SHARED_PLOT_ANCHOR_ID, SIMCITY_DATA_DIR_ENV,
    SIMCITY_DATA_PACKAGE_FILE_NAME, SITE_UID_BIN_KEY, SOIL_STATE_LAYER_ID, STATE_LAYER_ORDER,
    STATE_MAP_VERSION, SharedPlotDeclaration, SparseUnitTable, StateHeader, StateMap, TELEMETRY_ID,
    TEMPLATE_RECORDS, TRADING_CITY_CONNECTION_ID, UnitRecord, UnitTable, WIND_STATE_LAYER_ID,
    ZONES_STOCK_CATALOG_GROUP, configure_game_data_dir, donor_city_units_raw,
    donor_city_zones_stock, donor_region_zones_stock, encode_highway_path_set, encode_state_prefix,
    encode_zones, gzip_state, map_xy, parse_shared_plot_document,
    patch_city_zones_stock_deposit_bins, stock_layer_default, template,
};

/// Local convenience default for the installed game data directory; `SIMODER_SIMCITY_DATA_DIR`
/// takes precedence and CI/clean checkouts fall back to the synthetic package.
const DEFAULT_GAME_DATA_DIR: &str = r"C:\Games\SimCity\SimCityData";
/// Role of this module in tests: configure the game-data source once per test process.
static REAL_GAME_DATA: OnceLock<bool> = OnceLock::new();
/// Keep the synthesized package directory alive for the process lifetime.
static SYNTHETIC_DIR: OnceLock<tempfile::TempDir> = OnceLock::new();

/// Configure the runtime template source once and return whether real game data is in use.
///
/// Returns `true` when one of the real sources above supplied the Caspiar states; `false` when
/// the synthetic DBPF package was configured. Every EGB/unit-template test calls this (directly or
/// through `fixture_a`/`fixture_b`) before the first `template()`/`plan_region()` call.
pub fn ensure_game_data() -> bool {
    *REAL_GAME_DATA.get_or_init(|| {
        for dir in candidate_real_dirs() {
            configure_game_data_dir(&dir);
            if template(0x0EAA_3965, 0).is_ok()
                && donor_city_units_raw().is_ok()
                && donor_city_zones_stock().is_ok()
                && donor_region_zones_stock().is_ok()
            {
                return true;
            }
        }
        let temporary = build_synthetic_package();
        let dir = temporary.path().to_path_buf();
        let _ = SYNTHETIC_DIR.set(temporary);
        configure_game_data_dir(&dir);
        assert!(
            template(0x0EAA_3965, 0).is_ok(),
            "synthetic SimCityData package must satisfy the runtime template extraction"
        );
        assert!(
            donor_city_units_raw().is_ok(),
            "synthetic SimCityData package must supply the state-template unit base records"
        );
        assert!(
            donor_city_zones_stock().is_ok() && donor_region_zones_stock().is_ok(),
            "synthetic SimCityData package must supply the city/region zones stock tails"
        );
        false
    })
}

/// Whether [ensure_game_data] found real installed/fixture game data instead of the synthetic package.
#[allow(dead_code)] // Shared via #[path] into simoder-d3d9 tests, which do not call every helper.
pub fn using_real_game_data() -> bool {
    ensure_game_data()
}

/// Real source directories in priority order.
fn candidate_real_dirs() -> Vec<PathBuf> {
    // Test-only switch used to exercise the clean-checkout synthetic path on a machine that has
    // the retail game installed: SIMODER_TEST_FORCE_SYNTHETIC=1 cargo test ...
    if std::env::var_os("SIMODER_TEST_FORCE_SYNTHETIC").is_some() {
        return Vec::new();
    }
    let mut dirs = Vec::new();
    if let Some(value) = std::env::var_os(SIMCITY_DATA_DIR_ENV)
        && !value.is_empty()
    {
        dirs.push(PathBuf::from(value));
    }
    let installed = PathBuf::from(DEFAULT_GAME_DATA_DIR);
    if installed.join(SIMCITY_DATA_PACKAGE_FILE_NAME).is_file() {
        dirs.push(installed);
    }
    dirs
}

/// Build a temporary `SimCityData` directory containing a synthetic DBPF package with the three
/// required Caspiar state TGIs and authored template records at the required slots.
fn build_synthetic_package() -> tempfile::TempDir {
    build_synthetic_package_omitting(None)
}

/// Build a synthetic package with one EP1 bootstrap city-state TGI omitted (missing-state tests).
#[allow(dead_code)] // Shared via #[path] into simoder-d3d9 tests, which do not call every helper.
pub fn synthetic_game_data_dir_omitting_city_state(instance: u32) -> tempfile::TempDir {
    build_synthetic_package_omitting(Some(instance))
}

/// Build a synthetic package, optionally omitting one Confluence city-state instance.
fn build_synthetic_package_omitting(omit_city_instance: Option<u32>) -> tempfile::TempDir {
    let directory = tempfile::tempdir().expect("create synthetic SimCityData directory");
    let mut required: BTreeMap<u32, Vec<(usize, u32, u32)>> = BTreeMap::new();
    for &(family, variant, instance, slot) in &TEMPLATE_RECORDS {
        required
            .entry(instance)
            .or_default()
            .push((slot, family, variant));
    }
    let mut entries: Vec<(Tgi, Vec<u8>)> = Vec::new();
    for (instance, records) in required {
        let max_slot = records
            .iter()
            .map(|&(slot, _, _)| slot)
            .max()
            .expect("at least one template per source state");
        let mut units: Vec<UnitRecord> = (0..=max_slot).map(placeholder_record).collect();
        for (slot, family, variant) in records {
            units[slot] = synthetic_template(family, variant, slot as u32);
        }
        let table = UnitTable::from_units(units).expect("synthetic unit table");
        // The extraction path only needs a valid header + map-table prefix; no maps keep the
        // fixture small while still exercising decode_state_prefix + UnitTable::parse_prefix.
        let mut raw =
            encode_state_prefix(&StateHeader::shipped_region(), &[]).expect("synthetic EGB prefix");
        raw.extend_from_slice(&table.encode());
        entries.push((
            Tgi {
                type_id: EGB_STATE_RESOURCE_TYPE,
                group: CASPIAR_TEMPLATE_CATALOG_GROUP,
                instance,
            },
            gzip_state(&raw),
        ));
    }
    append_shape_states(&mut entries);
    append_city_states(&mut entries, omit_city_instance);
    append_donor_state_states(&mut entries);
    append_region_props(&mut entries);
    let package = build_resource_overlay(&entries).expect("synthetic DBPF overlay");
    fs::write(
        directory.path().join(SIMCITY_DATA_PACKAGE_FILE_NAME),
        package,
    )
    .expect("write synthetic package");
    directory
}

/// Build the synthetic region-shape state tables (Confluence 150/150, Gallia 421/435 with sparse
/// slots, singleton telemetry 288/288) and append their gzip EGB states to `entries`.
///
/// Only the Confluence template slots the shared-plot builder reads carry their real family ids;
/// every other slot is an authored placeholder, so the synthetic package exercises the real
/// extraction and synthesis code without shipping EA bytes.
fn append_shape_states(entries: &mut Vec<(Tgi, Vec<u8>)>) {
    let mut confluence: Vec<UnitRecord> = (0..150).map(placeholder_record).collect();
    for &(family, slot) in &CONFLUENCE_SHAPE_TEMPLATE_SLOTS {
        confluence[slot] = synthetic_template(family, 0, slot as u32);
    }
    // Region anchors at slots 2..=6 carry the retail deposit ratings (including the anchor-only
    // water rating) that the EP1 city bootstrap reads for the shared-plot city contexts.
    let declaration = tracked_confluence_declaration();
    for (index, (x, y)) in SYNTHETIC_CONFLUENCE_CITY_CENTERS.iter().enumerate() {
        let (coal, ore, oil, water) = SYNTHETIC_CONFLUENCE_CITY_TIERS[index];
        let name = format!("city-{}", 1026 + index);
        let declared = declaration
            .cities
            .iter()
            .find(|city| city.city == name)
            .expect("tracked Confluence city declaration");
        let mut anchor = placeholder_record(2 + index);
        anchor.id = SHARED_PLOT_ANCHOR_ID;
        anchor.uid = 1026 + index as u32;
        anchor.flags = 14;
        anchor.position = [*x, *y, declared.anchor_z];
        let [map_x, map_y] = map_xy(anchor.position, REGION_UNIT_MAP_HALF);
        anchor.map_x = map_x;
        anchor.map_y = map_y;
        anchor.bins = vec![
            (HAS_COAL_BIN_ID, i32::from(coal)),
            (HAS_ORE_BIN_ID, i32::from(ore)),
            (HAS_OIL_BIN_ID, i32::from(oil)),
            (HAS_WATER_BIN_ID, i32::from(water)),
        ];
        confluence[2 + index] = anchor;
    }
    // Per-city route controllers at the retail slots (x/16, y/16, routeControllerZ).
    for (index, slot) in [9_usize, 17, 23, 30, 37].into_iter().enumerate() {
        let (x, y) = SYNTHETIC_CONFLUENCE_CITY_CENTERS[index];
        let name = format!("city-{}", 1026 + index);
        let declared = declaration
            .cities
            .iter()
            .find(|city| city.city == name)
            .expect("tracked Confluence city declaration");
        let mut record = if slot == 9 {
            confluence[slot].clone()
        } else {
            placeholder_record(slot)
        };
        record.id = ROUTE_CONTROLLER_ID;
        record.position = [x / 16.0, y / 16.0, declared.route_controller_z];
        record.flags = 14;
        confluence[slot] = record;
    }
    // Road-aux tail markers and the Great-Works site template position.
    for (index, slot) in [7_usize, 149].into_iter().enumerate() {
        let mut record = placeholder_record(slot);
        record.id = ROAD_AUX_TAIL_ID;
        record.position = declaration.road_aux_tail[index];
        record.flags = 12;
        confluence[slot] = record;
    }
    let mut great_work_site = confluence[8].clone();
    great_work_site.position = [
        SYNTHETIC_CONFLUENCE_GREAT_WORK.0,
        SYNTHETIC_CONFLUENCE_GREAT_WORK.1,
        -646.96,
    ];
    great_work_site.flags = 14;
    confluence[8] = great_work_site;
    let confluence = UnitTable::from_units(confluence).expect("synthetic Confluence table");
    let mut gallia: Vec<UnitRecord> = (0..421).map(placeholder_record).collect();
    for (index, record) in gallia.iter_mut().enumerate() {
        record.id = 0x7F10_0000 | index as u32;
    }
    let gallia = UnitTable::from_units(gallia).expect("synthetic Gallia table");
    let gallia = SparseUnitTable {
        table: gallia,
        slots: (0..421).collect(),
        max_slots: 435,
    };
    let singletons: Vec<UnitRecord> = (0..288)
        .map(|index| {
            let mut record = placeholder_record(index);
            record.id = 0x7F20_0000 | index as u32;
            record
        })
        .collect();
    let singletons = UnitTable::from_units(singletons).expect("synthetic singleton table");
    let encoded = [confluence.encode(), gallia.encode(), singletons.encode()];
    let header = encode_state_prefix(&StateHeader::shipped_region(), &[])
        .expect("synthetic shape state prefix");
    for (index, &(group, instance)) in SHAPE_TEMPLATE_STATES.iter().enumerate() {
        let mut raw = header.clone();
        raw.extend_from_slice(&encoded[index]);
        entries.push((
            Tgi {
                type_id: EGB_STATE_RESOURCE_TYPE,
                group,
                instance,
            },
            gzip_state(&raw),
        ));
    }
}

/// Canonical Confluence city centres (region metres) for the synthetic EP1 bootstrap states and
/// test mods. These are derived declaration coordinates, not EA record bytes.
pub const SYNTHETIC_CONFLUENCE_CITY_CENTERS: [(f32, f32); 5] = [
    (-1536.0, 2560.0),
    (1024.0, 760.0),
    (2550.0, -1856.0),
    (0.0, -2584.0),
    (-2560.0, -1656.0),
];
/// Retail anchor/city deposit tiers `(coal, ore, oil, water)` in city order 1026..=1030 for the
/// synthetic EP1 bootstrap states (retail bootstrap facts, no EA record bytes).
pub const SYNTHETIC_CONFLUENCE_CITY_TIERS: [(u8, u8, u8, u8); 5] = [
    (2, 3, 1, 2),
    (3, 2, 0, 2),
    (0, 0, 0, 3),
    (3, 1, 3, 2),
    (2, 3, 2, 3),
];

/// Canonical Confluence Great Work centre (region metres): city 1026 anchor + EP1 GW proxy offset.
pub const SYNTHETIC_CONFLUENCE_GREAT_WORK: (f32, f32) = (2684.0, 2773.0);

/// Parse the tracked Confluence shared-plot declaration for synthetic fixture geometry.
fn tracked_confluence_declaration() -> SharedPlotDeclaration {
    parse_shared_plot_document(
        include_str!("../fixtures/shared_plot/confluence-shared-plot.toml"),
        "tests/fixtures/shared_plot/confluence-shared-plot.toml",
    )
    .expect("tracked Confluence shared-plot declaration")
}

/// Append one authored (non-EA) unit record, assigning uids consecutively from `next_uid`.
#[allow(clippy::too_many_arguments)]
fn push_synthetic_unit(
    units: &mut Vec<UnitRecord>,
    next_uid: &mut u32,
    id: u32,
    position: [f32; 3],
    rotation: [f32; 9],
    bins: Vec<(u32, i32)>,
    connections: Vec<u32>,
) {
    let uid = *next_uid;
    *next_uid += 1;
    let [map_x, map_y] = map_xy(position, 1024.0);
    units.push(UnitRecord {
        id,
        uid,
        graphics_group: 0,
        graphics_state: 0,
        map_x,
        map_y,
        flags: 14,
        scale: 1.0,
        rotation,
        position,
        control16: [0; 4],
        bins,
        connections,
    });
}

/// Build five synthetic EP1 Confluence bootstrap city states and append them to `entries`.
///
/// Each state mirrors the runtime contract from the tracked shared-plot declaration: 33 128²
/// EcoMaps (non-flat forest/soil/wind, distinct deposit/water maps), 37/38 unit records (controller,
/// telemetry, five CityBoxes, Great-Work proxy/link, map handler, junctions, approaches, the
/// intermixed road/rail/boat/air portal blocks per trade hub, aux nodes, interchange marker and a
/// region-spaced data view), a valid EcoPathSet and 21,404-byte zones with the retail deposit
/// tiers. No EA record bytes are used.
fn append_city_states(entries: &mut Vec<(Tgi, Vec<u8>)>, omit_city_instance: Option<u32>) {
    let declaration = tracked_confluence_declaration();
    for (index, instance) in CONFLUENCE_CITY_STATE_INSTANCES.iter().enumerate() {
        if omit_city_instance == Some(*instance) {
            continue;
        }
        let state = synthetic_city_state(index, &declaration);
        entries.push((
            Tgi {
                type_id: EGB_STATE_RESOURCE_TYPE,
                group: CONFLUENCE_SHAPE_TEMPLATE_GROUP,
                instance: *instance,
            },
            gzip_state(&state),
        ));
    }
}

/// Append the synthetic `DACB5A49` states that carry the city/region zones stock tails.
fn append_donor_state_states(entries: &mut Vec<(Tgi, Vec<u8>)>) {
    let prefix = encode_state_prefix(&StateHeader::shipped_region(), &[])
        .expect("synthetic zones-stock state prefix");
    let mut city_raw = prefix.clone();
    city_raw.extend_from_slice(&synthetic_city_zones_stock());
    entries.push((
        Tgi {
            type_id: EGB_STATE_RESOURCE_TYPE,
            group: ZONES_STOCK_CATALOG_GROUP,
            instance: CITY_ZONES_STOCK_INSTANCE,
        },
        gzip_state(&city_raw),
    ));
    let mut region_raw = prefix;
    region_raw.extend_from_slice(&synthetic_region_zones_stock());
    entries.push((
        Tgi {
            type_id: EGB_STATE_RESOURCE_TYPE,
            group: ZONES_STOCK_CATALOG_GROUP,
            instance: REGION_ZONES_STOCK_INSTANCE,
        },
        gzip_state(&region_raw),
    ));
}

/// Append the fourteen synthetic `00B1B104:0xC2A9C48F` region properties.
fn append_region_props(entries: &mut Vec<(Tgi, Vec<u8>)>) {
    for instance in REGION_PROP_GAME_DATA_INSTANCES {
        entries.push((
            Tgi {
                type_id: PROPERTY_RESOURCE_TYPE,
                group: REGION_PROP_GROUP,
                instance,
            },
            synthetic_region_prop_payload(instance),
        ));
    }
}

/// Authored region-property payload: the four array hashes cleared by the region-prop builder as
/// small Int32 arrays, a neutral scalar, and the descriptor identity fields when `instance` is
/// `51E7A18D`.
fn synthetic_region_prop_payload(instance: u32) -> Vec<u8> {
    let array = |hash: u32| Property {
        hash,
        prop_type: PropType::Int32,
        kind: Kind::Array(vec![Value::Int32(0)]),
        encoding: PropertyEncoding {
            flags: 0,
            array_item_size: Some(4),
        },
    };
    let mut values = vec![
        array(symbol_dictionary::REGION_BRUSH_EFFECT_KEYS_PROPERTY_ID),
        array(symbol_dictionary::REGION_BRUSH_EFFECT_TRANSFORMS_PROPERTY_ID),
        array(symbol_dictionary::REGION_BRUSH_EFFECT_TIME_PROPERTY_ID),
        array(symbol_dictionary::REGION_BRUSH_EFFECT_INTENSITY_PROPERTY_ID),
        Property {
            hash: 0x7E00_0000 | (instance & 0xFFFF),
            prop_type: PropType::Int32,
            kind: Kind::Scalar(Value::Int32(0)),
            encoding: PropertyEncoding::default(),
        },
    ];
    if instance == symbol_dictionary::REGION_DESCRIPTOR_PROP_INSTANCE {
        values.push(Property {
            hash: symbol_dictionary::REGION_NUMERIC_ID_PROPERTY_ID,
            prop_type: PropType::String8,
            kind: Kind::Scalar(Value::String8("synthetic".to_string())),
            encoding: PropertyEncoding {
                flags: 0x800D,
                array_item_size: None,
            },
        });
        values.push(Property {
            hash: symbol_dictionary::REGION_VISIBLE_SIZE_PROPERTY_ID,
            prop_type: PropType::Int32,
            kind: Kind::Scalar(Value::Int32(8192)),
            encoding: PropertyEncoding::default(),
        });
    }
    let claimed_count = values.len() as u32;
    PropertyFile {
        values,
        claimed_count,
    }
    .encode_canonical()
    .expect("synthetic region prop encodes canonically")
}

/// Authored 19,844-byte city zones stock tail for synthetic `DACB5A49:031BDB87`.
///
/// Structurally valid four-zone framing: empty zone bin tables/rows, a three-entry Global
/// Resource Bin Table with zero `HasCoal`/`HasOre`/`HasOil` tiers, then deterministic non-EA
/// filler to the pinned 19,844-byte length.
fn synthetic_city_zones_stock() -> Vec<u8> {
    let mut stock = Vec::with_capacity(CITY_ZONES_STOCK_RAW_BYTES);
    push_be_u32(&mut stock, 0);
    stock.extend_from_slice(&[0_u8; 24]);
    for slot in 1..=3_u32 {
        push_be_u32(&mut stock, slot);
        push_be_u32(&mut stock, 0);
        push_be_u32(&mut stock, 0);
        push_be_u32(&mut stock, 0);
        stock.extend_from_slice(&[0_u8; 24]);
    }
    assert_eq!(stock.len(), 148, "synthetic zone framing length");
    push_be_u32(&mut stock, 3);
    for id in [HAS_COAL_BIN_ID, HAS_ORE_BIN_ID, HAS_OIL_BIN_ID] {
        push_be_u32(&mut stock, id);
        push_be_u32(&mut stock, 0);
    }
    fill_synthetic_tail(&mut stock, 0x1357_9BDF);
    stock
}

/// Authored 19,844-byte region zones stock tail for synthetic `DACB5A49:7439CB9C`.
fn synthetic_region_zones_stock() -> Vec<u8> {
    let mut stock = Vec::with_capacity(CITY_ZONES_STOCK_RAW_BYTES);
    fill_synthetic_tail(&mut stock, 0x2468_ACE0);
    stock
}

/// Extend `out` with a deterministic non-EA byte pattern up to the pinned zones-stock length.
fn fill_synthetic_tail(out: &mut Vec<u8>, seed: u32) {
    while out.len() < CITY_ZONES_STOCK_RAW_BYTES {
        let word = seed ^ (out.len() as u32).wrapping_mul(0x9E37_79B9);
        out.extend_from_slice(&word.to_be_bytes());
    }
    out.truncate(CITY_ZONES_STOCK_RAW_BYTES);
}

/// Append one big-endian `u32`.
fn push_be_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_be_bytes());
}

/// Synthesize one raw bootstrap city state for city `index` (see [`append_city_states`]).
fn synthetic_city_state(index: usize, declaration: &SharedPlotDeclaration) -> Vec<u8> {
    let own = SYNTHETIC_CONFLUENCE_CITY_CENTERS[index];
    let own_name = format!("city-{}", 1026 + index);
    let own_decl = declaration
        .cities
        .iter()
        .find(|city| city.city == own_name)
        .expect("tracked Confluence city declaration");
    let anchor_z = |city_index: usize| -> f32 {
        let name = format!("city-{}", 1026 + city_index);
        declaration
            .cities
            .iter()
            .find(|city| city.city == name)
            .expect("tracked Confluence city declaration")
            .anchor_z
    };
    let (coal, ore, oil, _water) = SYNTHETIC_CONFLUENCE_CITY_TIERS[index];
    let mut maps = Vec::with_capacity(STATE_LAYER_ORDER.len());
    for &id in &STATE_LAYER_ORDER {
        let value = match id {
            0x6F9F_6AB3 => 5695,
            0xAB4A_0EA0 => 0,
            symbol_dictionary::DEPOSIT_COAL_INSTANCE => 60_000,
            symbol_dictionary::DEPOSIT_ORE_INSTANCE => 50_000,
            symbol_dictionary::DEPOSIT_OIL_INSTANCE => 40_000,
            symbol_dictionary::DEPOSIT_WATER_INSTANCE => 30_000,
            0xF99E_6CEA => 30_000,
            0x138E_B1EF => 40_000,
            FOREST_STATE_LAYER_ID => 100 + index as i32,
            SOIL_STATE_LAYER_ID => 200 + index as i32,
            WIND_STATE_LAYER_ID => 1,
            other => stock_layer_default(other),
        };
        maps.push(StateMap {
            id,
            side: 128,
            values: vec![value; 128 * 128],
        });
    }
    let great_work = SYNTHETIC_CONFLUENCE_GREAT_WORK;
    let gw_local = [great_work.0 - own.0, great_work.1 - own.1];
    let interchange_city = declaration
        .cities
        .iter()
        .find(|city| city.interchange.is_some())
        .expect("one interchange city");
    let interchange_owner = declaration
        .cities
        .iter()
        .position(|city| city.city == interchange_city.city)
        .expect("interchange city index");
    let interchange = interchange_city
        .interchange
        .as_ref()
        .expect("interchange marker");
    let mut units: Vec<UnitRecord> = Vec::new();
    let mut next_uid = 1024_u32;
    push_synthetic_unit(
        &mut units,
        &mut next_uid,
        CONTROLLER_ID,
        [0.0; 3],
        IDENTITY_ROTATION,
        Vec::new(),
        Vec::new(),
    );
    push_synthetic_unit(
        &mut units,
        &mut next_uid,
        TELEMETRY_ID,
        [0.0; 3],
        IDENTITY_ROTATION,
        Vec::new(),
        Vec::new(),
    );
    for (other, &(x, y)) in SYNTHETIC_CONFLUENCE_CITY_CENTERS.iter().enumerate() {
        let retail_uid = 1026 + other as u32;
        push_synthetic_unit(
            &mut units,
            &mut next_uid,
            CITY_BOX_ID,
            [x - own.0, y - own.1, anchor_z(other)],
            IDENTITY_ROTATION,
            vec![(SITE_UID_BIN_KEY, retail_uid as i32)],
            Vec::new(),
        );
    }
    let proxy_slot = units.len() as u32;
    push_synthetic_unit(
        &mut units,
        &mut next_uid,
        GREAT_WORK_CITY_PROXY_ID,
        [gw_local[0], gw_local[1], -646.96],
        IDENTITY_ROTATION,
        vec![(SITE_UID_BIN_KEY, 1032)],
        Vec::new(),
    );
    // Internal uid deliberately equals the Great-Work retail site uid (1032), as in retail: the
    // rewriter must classify site-bound units by their site bin, never by uid range.
    push_synthetic_unit(
        &mut units,
        &mut next_uid,
        if index == interchange_owner {
            EP1_INTERCHANGE_MARKER_ID
        } else {
            EP1_INTERCHANGE_FOREIGN_ID
        },
        [
            interchange.position[0] - own.0,
            interchange.position[1] - own.1,
            interchange.position[2],
        ],
        interchange.rotation,
        Vec::new(),
        Vec::new(),
    );
    push_synthetic_unit(
        &mut units,
        &mut next_uid,
        MAP_HANDLER_ID,
        [0.0, 0.0, -200.0],
        IDENTITY_ROTATION,
        Vec::new(),
        Vec::new(),
    );
    for marker in &own_decl.junctions {
        push_synthetic_unit(
            &mut units,
            &mut next_uid,
            EP1_JUNCTION_MARKER_ID,
            [
                marker.position[0] - own.0,
                marker.position[1] - own.1,
                marker.position[2],
            ],
            marker.rotation,
            Vec::new(),
            Vec::new(),
        );
    }
    push_synthetic_unit(
        &mut units,
        &mut next_uid,
        REGION_AUX_SOUTH_ID,
        [0.0, -4000.0, -70.0],
        IDENTITY_ROTATION,
        Vec::new(),
        Vec::new(),
    );
    push_synthetic_unit(
        &mut units,
        &mut next_uid,
        REGION_AUX_NORTH_ID,
        [0.0, 4000.0, -70.0],
        IDENTITY_ROTATION,
        Vec::new(),
        Vec::new(),
    );
    for marker in &own_decl.approaches {
        push_synthetic_unit(
            &mut units,
            &mut next_uid,
            EP1_APPROACH_MARKER_ID,
            [
                marker.position[0] - own.0,
                marker.position[1] - own.1,
                marker.position[2],
            ],
            marker.rotation,
            Vec::new(),
            Vec::new(),
        );
    }
    let local = |absolute: [f32; 3]| -> [f32; 3] {
        [absolute[0] - own.0, absolute[1] - own.1, absolute[2]]
    };
    for pair in declaration
        .pairs
        .iter()
        .filter(|pair| pair.from == own_name)
    {
        let destination = (0..SYNTHETIC_CONFLUENCE_CITY_CENTERS.len())
            .find(|city_index| format!("city-{}", 1026 + city_index) == pair.to)
            .expect("pair destination city");
        let (destination_x, destination_y) = SYNTHETIC_CONFLUENCE_CITY_CENTERS[destination];
        let destination_uid = 1026 + destination as u32;
        let hub_slot = units.len() as u32;
        push_synthetic_unit(
            &mut units,
            &mut next_uid,
            EP1_TRADE_HUB_FAMILY_BASE + u32::from(pair.trade_family),
            [
                0.1 * (destination_x - own.0),
                0.1 * (destination_y - own.1),
                pair.pair_z,
            ],
            IDENTITY_ROTATION,
            vec![(SITE_UID_BIN_KEY, destination_uid as i32)],
            Vec::new(),
        );
        let road_slot = units.len() as u32;
        push_synthetic_unit(
            &mut units,
            &mut next_uid,
            ROAD_PORTAL_ID,
            local(pair.marker_1.position),
            pair.marker_1.rotation,
            vec![(SITE_UID_BIN_KEY, 0)],
            Vec::new(),
        );
        let rail_slot = units.len() as u32;
        push_synthetic_unit(
            &mut units,
            &mut next_uid,
            RAIL_PORTAL_ID,
            local(pair.marker_2.position),
            pair.marker_2.rotation,
            vec![(SITE_UID_BIN_KEY, 0)],
            Vec::new(),
        );
        let boat_slot = units.len() as u32;
        push_synthetic_unit(
            &mut units,
            &mut next_uid,
            BOAT_PORTAL_ID,
            local(pair.marker_3.position),
            pair.marker_3.rotation,
            vec![(SITE_UID_BIN_KEY, 0)],
            Vec::new(),
        );
        let air_slot = units.len() as u32;
        push_synthetic_unit(
            &mut units,
            &mut next_uid,
            AIR_PORTAL_ID,
            [
                destination_x - own.0,
                destination_y - own.1,
                anchor_z(destination) + 700.0,
            ],
            IDENTITY_ROTATION,
            vec![(SITE_UID_BIN_KEY, 0)],
            Vec::new(),
        );
        units[hub_slot as usize].connections = vec![road_slot, rail_slot, boat_slot, air_slot];
    }
    let link_slot = units.len() as u32;
    push_synthetic_unit(
        &mut units,
        &mut next_uid,
        GREAT_WORK_CITY_LINK_ID,
        [gw_local[0], gw_local[1], -643.59],
        IDENTITY_ROTATION,
        vec![(SITE_UID_BIN_KEY, 1032)],
        vec![proxy_slot],
    );
    units[proxy_slot as usize].connections = vec![link_slot];
    push_synthetic_unit(
        &mut units,
        &mut next_uid,
        DATA_VIEW_ID,
        [own.0, own.1, anchor_z(index)],
        IDENTITY_ROTATION,
        Vec::new(),
        Vec::new(),
    );
    // `EE6D27AF:031BDB89` (index 2) is also the donor-base state for the runtime city unit table;
    // shape its records at the pinned base slots so the extracted table has the shipped 14-record
    // structural layout (bin counts) while remaining authored non-EA data.
    if index == 2 {
        shape_donor_base_records(&mut units);
    }
    let expected_units = if index == 1 { 37 } else { 38 };
    assert_eq!(
        units.len(),
        expected_units,
        "synthetic city {index} unit count"
    );
    let table = UnitTable::from_units(units).expect("synthetic city unit table");
    let mut header = StateHeader::shipped(0xD41A_C555, 0);
    header.map_version = STATE_MAP_VERSION - 1;
    header.next_uid = table.next_uid();
    let mut raw = encode_state_prefix(&header, &maps).expect("synthetic city state prefix");
    raw.extend_from_slice(&table.encode());
    raw.extend_from_slice(
        &encode_highway_path_set(2048, HIGHWAY_ENTRY_ID, 512.0, -1024.0, HIGHWAY_Z, true)
            .expect("synthetic city path set"),
    );
    let mut zones_stock = synthetic_city_zones_stock();
    patch_city_zones_stock_deposit_bins(&mut zones_stock, DepositBinTiers { coal, ore, oil })
        .expect("synthetic city zone deposit bins");
    raw.extend_from_slice(&encode_zones(128, &zones_stock));
    raw
}

/// Shape the synthetic `EE6D27AF:031BDB89` base records at the donor base slots with the shipped
/// bin counts so the generated 14-record city table keeps the pinned 16,220-byte layout.
fn shape_donor_base_records(units: &mut [UnitRecord]) {
    fn pad(units: &mut [UnitRecord], slot: usize, family: u32, expected_bins: usize) {
        let unit = &mut units[slot];
        assert_eq!(unit.id, family, "synthetic donor base slot {slot} family");
        assert!(
            unit.bins.len() <= expected_bins,
            "synthetic donor base slot {slot} has {} bins, expected at most {expected_bins}",
            unit.bins.len()
        );
        let base = 0x7E00_0000 | ((slot as u32) << 8);
        while unit.bins.len() < expected_bins {
            let fill = unit.bins.len() as u32;
            unit.bins.push((base | fill, 0));
        }
    }
    pad(units, 2, CITY_BOX_ID, 2);
    pad(units, 9, MAP_HANDLER_ID, 118);
    pad(units, 13, REGION_AUX_NORTH_ID, 3);
    pad(units, 26, TRADING_CITY_CONNECTION_ID, 937);
    pad(units, 27, ROAD_PORTAL_ID, 452);
    pad(units, 28, RAIL_PORTAL_ID, 151);
    pad(units, 29, BOAT_PORTAL_ID, 189);
    pad(units, 30, AIR_PORTAL_ID, 2);
}

/// Filler record for a non-template slot; unique uid and valid flags keep the table valid.
fn placeholder_record(slot: usize) -> UnitRecord {
    UnitRecord {
        id: 0x7F00_0000 | slot as u32,
        uid: 0x7000 + slot as u32,
        graphics_group: 0,
        graphics_state: 0,
        map_x: 0.5,
        map_y: 0.5,
        flags: 0,
        scale: 1.0,
        rotation: IDENTITY_ROTATION,
        position: [0.0; 3],
        control16: [0; 4],
        bins: Vec::new(),
        connections: Vec::new(),
    }
}

/// Authored template record with the structural family/variant and site bins the planners expect.
fn synthetic_template(family: u32, variant: u32, slot: u32) -> UnitRecord {
    let site_uid = match family {
        0x3232_4E80 | 0x8C21_4A11 => Some(1032),
        0x4109_A3C8 => Some(1030),
        _ => None,
    };
    let mut bins = vec![(0xA5A5_0001, family as i32)];
    if matches!(family, 0xCF25_1A6B | 0xD804_F93F | 0xDD4F_A6FA) {
        bins.extend([
            (HAS_COAL_BIN_ID, 0),
            (HAS_OIL_BIN_ID, 0),
            (HAS_ORE_BIN_ID, 0),
            (HAS_WATER_BIN_ID, 0),
        ]);
    }
    if let Some(site_uid) = site_uid {
        bins.push((SITE_UID_BIN_KEY, site_uid));
    }
    UnitRecord {
        id: family,
        uid: 0x7000 + slot,
        graphics_group: 0x7A00_0000 | variant,
        graphics_state: 0x100 + slot,
        map_x: 0.5,
        map_y: 0.5,
        flags: 14,
        scale: 1.0,
        rotation: IDENTITY_ROTATION,
        position: [0.0; 3],
        control16: [0x1111_0000 + slot, 0, 0, 0],
        bins,
        connections: Vec::new(),
    }
}
