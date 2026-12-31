#![forbid(unsafe_code)]

//! Region-view site-uid prerequisites for synthesized (non-shared, road-authored) regions: a fresh
//! five-city, three-Great-Work 32 km region must emit CityBox and Great Work proxy `0x29BFE583`
//! bins (and region plot-anchor/GW-site unit uids) below the native `1_000_000` clamp, while legacy
//! high-pinned regions keep their high uids and stay clamped (no silent remap).

mod common;

use std::path::{Path, PathBuf};

use common::game_data::ensure_game_data;
use common::schema4::{
    REGION_TERRAIN_FIELD_PX, grayscale16_png, manifest, region_toml, stamp_region_city_f0, write,
    write_region_terrain_words,
};
use simoder_mods::schema4::{
    AllocationState, CITY_BOX_ID, GREAT_WORK_AUX_ID, GREAT_WORK_CITY_PROXY_ID, GREAT_WORK_SITE_ID,
    GeneratedState, NAME_UID_BASE, NORTH_PLOT_AUX_ID, REGION_PLOT_BASE_HALF_METERS,
    REGION_VIEW_BOX_UID_LIMIT, SHARED_PLOT_ANCHOR_ID, SIMODER_CITY_UID_BASE, SITE_UID_BIN_KEY,
    SOUTH_PLOT_AUX_ID, SparseUnitTable, UNIT_FLAG_SCALE, decode_state_prefix, gunzip_state,
    prepare_schema4_mod,
};

const REGION: &str = "poznan-shape";
/// Five differently sized cities (8/4/4/2/2 km) along the x axis, non-overlapping; mirrors the
/// Poznań mod city sizes with a simple road spine so the road-authored regional EGB path runs.
const CITIES: [(&str, f64, f64, u32); 5] = [
    ("komorniki", -14000.0, 0.0, 2048),
    ("suchy-las", -9000.0, 0.0, 2048),
    ("poznan", 0.0, 0.0, 8192),
    ("swarzedz", 7000.0, 0.0, 4096),
    ("lubon", 12000.0, 0.0, 4096),
];
const GREAT_WORKS: [(&str, f64, f64); 3] = [
    ("gw-north-west", -14000.0, 11000.0),
    ("gw-north-east", 0.0, 11000.0),
    ("gw-south-east", 12000.0, 11000.0),
];
/// City region-terrain plot-anchor words (the F0 centre sampled from the region `terrain.png`):
/// `word / 32 - 1024` gives `-858` (komorniki), `-835` (suchy-las), `-858` (poznan), `-861`
/// (swarzedz), `-864` (lubon).
const HEIGHT_CENTRE_WORDS: [u16; 5] = [5312, 6048, 5312, 5216, 5120];
/// Expected plot-anchor Z values for [`CITIES`] / [`HEIGHT_CENTRE_WORDS`] in binding order.
const EXPECTED_ANCHOR_Z: [f32; 5] = [-858.0, -835.0, -858.0, -861.0, -864.0];
const ROUTES: &str = r#"
[[roads]]
id = "spine"
class = "highway"
points = [[-16000.0, 0.0], [-14000.0, 0.0], [-9000.0, 0.0], [0.0, 0.0], [7000.0, 0.0], [12000.0, 0.0], [16000.0, 0.0]]

[[portals]]
city = "komorniki"
xMeters = -14000.0
yMeters = 0.0

[[portals]]
city = "suchy-las"
xMeters = -9000.0
yMeters = 0.0

[[portals]]
city = "poznan"
xMeters = 0.0
yMeters = 0.0

[[portals]]
city = "swarzedz"
xMeters = 7000.0
yMeters = 0.0

[[portals]]
city = "lubon"
xMeters = 12000.0
yMeters = 0.0
"#;

fn sized_city_toml(name: &str, size: u32) -> String {
    format!(
        "name = \"{name}\"\nnameKey = \"city.{REGION}-{name}.name\"\ndescriptionKey = \"city.{REGION}-{name}.description\"\nicon = \"images/city.png\"\nwidthMeters = {size}\nheightMeters = {size}\nrasterWidth = 1024\nrasterHeight = 1024\n"
    )
}

fn poznan_shape_mod(root: &Path) -> PathBuf {
    let mod_root = root.join("simoder.poznan-shape");
    write(&mod_root, "mod.toml", manifest(&[REGION]).as_bytes());
    let mut region = region_toml(REGION)
        .replace("widthMeters = 8192", "widthMeters = 32768")
        .replace("heightMeters = 8192", "heightMeters = 32768");
    region.push_str("\n[map]\n");
    for (name, x, y, _) in CITIES {
        region.push_str(&format!(
            "[[map.cities]]\ncity = \"{name}\"\nxMeters = {x}\nyMeters = {y}\n"
        ));
    }
    for (id, x, y) in GREAT_WORKS {
        region.push_str(&format!(
            "[[map.greatWorks]]\nid = \"{id}\"\nxMeters = {x}\nyMeters = {y}\nwidthMeters = 2048.0\nheightMeters = 2048.0\n"
        ));
    }
    write(
        &mod_root,
        &format!("regions/{REGION}/region.toml"),
        region.as_bytes(),
    );
    write(
        &mod_root,
        &format!("regions/{REGION}/routes.toml"),
        ROUTES.as_bytes(),
    );
    let png = grayscale16_png(1, 1);
    for image in [
        "images/icon.png",
        "images/thumb.png",
        "images/map.png",
        "images/city.png",
    ] {
        write(&mod_root, image, &png);
    }
    let region_side = REGION_TERRAIN_FIELD_PX as usize;
    let mut terrain = vec![0_u16; region_side * region_side];
    for (index, &(name, x, y, size)) in CITIES.iter().enumerate() {
        let dir = format!("regions/{REGION}/cities/{name}");
        write(
            &mod_root,
            &format!("{dir}/city.toml"),
            sized_city_toml(name, size).as_bytes(),
        );
        let word = HEIGHT_CENTRE_WORDS[index];
        stamp_region_city_f0(&mut terrain, x, y, size, |_, _| word);
    }
    write_region_terrain_words(&mod_root, REGION, &terrain);
    mod_root
}

fn state_units(state: &GeneratedState) -> SparseUnitTable {
    let raw = gunzip_state(&state.packed).expect("state gzip");
    let (_, _, tail) = decode_state_prefix(&raw).expect("state prefix");
    let (table, _) = SparseUnitTable::parse_prefix(&raw[tail..]).expect("unit table");
    table
}

fn site_bin(unit: &simoder_mods::schema4::UnitRecord, key: u32) -> Option<i32> {
    unit.bins
        .iter()
        .find(|(bin_key, _)| *bin_key == key)
        .map(|(_, value)| *value)
}

fn pinned_state(uids: impl IntoIterator<Item = u32>) -> AllocationState {
    AllocationState {
        city_uids: CITIES
            .iter()
            .zip(uids)
            .map(|((name, _, _, _), uid)| (format!("{REGION}/{name}"), uid))
            .collect(),
        ..AllocationState::default()
    }
}

#[test]
fn fresh_poznan_shape_mount_keeps_every_region_view_uid_below_the_clamp() {
    ensure_game_data();
    let temp = tempfile::tempdir().expect("temp dir");
    let mod_root = poznan_shape_mod(temp.path());
    let mount = prepare_schema4_mod(&mod_root, 0, &AllocationState::default()).expect("prepares");
    assert!(
        mount.failed.is_empty(),
        "mount failures: {:?}",
        mount
            .failed
            .iter()
            .map(|failure| failure.log_line.clone())
            .collect::<Vec<_>>()
    );
    assert_eq!(mount.mounted.len(), 1);
    let mounted = &mount.mounted[0];
    assert_eq!(mounted.cities.len(), 5);
    let mut great_work_uids = mounted.great_work_uids.clone();
    great_work_uids.sort_unstable();
    assert_eq!(great_work_uids.len(), 3);
    let mut city_uids: Vec<u32> = mounted.cities.iter().map(|city| city.city_uid).collect();
    city_uids.sort_unstable();
    let bins = |uids: &[u32]| -> Vec<i32> { uids.iter().map(|&uid| uid as i32).collect() };
    let (city_bins, great_work_bins) = (bins(&city_uids), bins(&great_work_uids));
    assert!(
        city_uids
            .iter()
            .chain(mounted.great_work_uids.iter())
            .all(|uid| (NAME_UID_BASE..REGION_VIEW_BOX_UID_LIMIT).contains(uid)),
        "fresh city and Great Work uids stay inside the native region-view box range"
    );

    // Every city state carries one CityBox per region city and one Great Work proxy per slot,
    // with 0x29BFE583 bins equal to the low allocated uids (the region-view key source).
    let mut city_states = 0;
    for state in &mounted.states {
        let Some(city) = &state.city else { continue };
        city_states += 1;
        let table = state_units(state);
        let boxes: Vec<_> = table
            .table
            .units
            .iter()
            .filter(|unit| unit.id == CITY_BOX_ID)
            .collect();
        assert_eq!(boxes.len(), 5, "{city}: CityBox units");
        let mut box_bins: Vec<i32> = boxes
            .iter()
            .map(|unit| site_bin(unit, SITE_UID_BIN_KEY).expect("CityBox site bin"))
            .collect();
        box_bins.sort_unstable();
        assert_eq!(box_bins, city_bins, "{city}: CityBox bins");
        let works: Vec<_> = table
            .table
            .units
            .iter()
            .filter(|unit| unit.id == GREAT_WORK_CITY_PROXY_ID)
            .collect();
        assert_eq!(works.len(), 3, "{city}: Great Work proxy units");
        let mut work_bins: Vec<i32> = works
            .iter()
            .map(|unit| site_bin(unit, SITE_UID_BIN_KEY).expect("GW proxy site bin"))
            .collect();
        work_bins.sort_unstable();
        assert_eq!(work_bins, great_work_bins, "{city}: Great Work proxy bins");
        assert!(
            table
                .table
                .units
                .iter()
                .filter_map(|unit| site_bin(unit, SITE_UID_BIN_KEY))
                .all(|amount| amount >= 0 && (amount as u32) < REGION_VIEW_BOX_UID_LIMIT),
            "{city}: every 0x29BFE583 site bin is a region-view box uid below 1_000_000"
        );
    }
    assert_eq!(city_states, 5, "one synthesized state per region city");

    // Region site-0 plot anchors and Great Work site units use the same low uids; the road-
    // authored region carries the plot-anchor landing (anchors + 2 plot aux/city + GW units) and
    // no legacy cluster markers.
    let region_state = mounted
        .states
        .iter()
        .find(|state| state.is_region())
        .expect("regional site-0 state");
    let region_table = state_units(region_state);
    assert_eq!(
        region_table.table.units.len(),
        44,
        "5 anchors + 3 GW sites + 6 GW aux + 10 plot aux + 20 pair markers"
    );
    // Plot anchors carry the city uid, the 22 retail anchor bins and the city's region-view plot
    // scale (a 2 km anchor keeps retail flags 14 / no scale); no cluster marker family
    // (0xCF251A6B / 0xD804F93F / 0xDD4FA6FA) is emitted for a road-authored region.
    assert!(
        region_table
            .table
            .units
            .iter()
            .all(|unit| !matches!(unit.id, 0xCF25_1A6B | 0xD804_F93F | 0xDD4F_A6FA)),
        "road-authored region must not emit legacy cluster markers"
    );
    let mut anchor_uids: Vec<u32> = region_table
        .table
        .units
        .iter()
        .filter(|unit| unit.id == SHARED_PLOT_ANCHOR_ID)
        .map(|unit| unit.uid)
        .collect();
    anchor_uids.sort_unstable();
    assert_eq!(anchor_uids, city_uids);
    for anchor in region_table
        .table
        .units
        .iter()
        .filter(|unit| unit.id == SHARED_PLOT_ANCHOR_ID)
    {
        assert_eq!(anchor.bins.len(), 22, "anchor 22-bin table");
        assert_eq!(
            anchor.flags & !UNIT_FLAG_SCALE,
            14,
            "anchor keeps the retail rotation/position/reserved flags"
        );
        assert_eq!(anchor.control16, [0, 0, 0xFFFF_FFFF, 0]);
        assert_eq!(
            anchor.bins.iter().find(|(key, _)| *key == 0xEAFB_3FE5),
            Some(&(0xEAFB_3FE5, 0)),
            "fresh generic anchor writes EAFB3FE5 = 0"
        );
    }
    // Anchor positions/z come from each city's region-terrain F0 centre; plot aux sit at y -/+
    // 4000, z = anchor z + 800, and each anchor lists its south/north plot aux and then its own pair markers.
    // Anchors are emitted in binding order (lexical city-folder order), so locate each city's
    // anchor by uid and derive its plot-aux slots from its anchor slot.
    assert_eq!(mounted.cities.len(), CITIES.len());
    for city in &mounted.cities {
        let source_index = CITIES
            .iter()
            .position(|(name, _, _, _)| *name == city.city.as_str())
            .unwrap_or_else(|| panic!("unknown mounted city {}", city.city));
        let (name, x, y, size) = CITIES[source_index];
        let expected_z = EXPECTED_ANCHOR_Z[source_index];
        let anchor_slot = region_table
            .table
            .units
            .iter()
            .position(|unit| unit.id == SHARED_PLOT_ANCHOR_ID && unit.uid == city.city_uid)
            .unwrap_or_else(|| panic!("{name}: missing plot anchor with city uid"));
        let anchor = &region_table.table.units[anchor_slot];
        // The native region-view plot border/pick box is sized from the region EcoGame's retail
        // 2 km PlayArea transformed by the anchor; larger cities carry their footprint factor on
        // the anchor scale (4 km -> 2.0, 8 km -> 4.0). 2 km anchors keep the retail record.
        if size > 2048 {
            assert_eq!(
                anchor.flags,
                14 | UNIT_FLAG_SCALE,
                "{name}: larger footprint sets the anchor scale flag"
            );
            assert_eq!(
                anchor.scale,
                size as f32 / (2.0 * REGION_PLOT_BASE_HALF_METERS),
                "{name}: region-view plot scale = extent / 2048"
            );
        } else {
            assert_eq!(
                anchor.flags, 14,
                "{name}: 2 km anchor keeps the retail flags (no scale field)"
            );
            assert_eq!(anchor.scale, 1.0, "{name}: 2 km anchor scale stays 1.0");
        }
        assert_eq!(
            anchor.position,
            [x as f32, y as f32, expected_z],
            "{name}: anchor z is the region-terrain plot-anchor cell"
        );
        let south_slot = 14 + 2 * anchor_slot;
        let north_slot = south_slot + 1;
        assert_eq!(region_table.table.units[south_slot].id, SOUTH_PLOT_AUX_ID);
        assert_eq!(region_table.table.units[north_slot].id, NORTH_PLOT_AUX_ID);
        assert_eq!(
            region_table.table.units[south_slot].position,
            [x as f32, y as f32 - 4000.0, expected_z + 800.0]
        );
        assert_eq!(
            region_table.table.units[north_slot].position,
            [x as f32, y as f32 + 4000.0, expected_z + 800.0]
        );
        assert_eq!(
            region_table.table.units[south_slot].connections,
            vec![anchor_slot as u32]
        );
        assert_eq!(
            region_table.table.units[north_slot].connections,
            vec![anchor_slot as u32]
        );
        assert_eq!(
            anchor.connections[anchor.connections.len() - 6..][..2],
            [south_slot as u32, north_slot as u32],
            "{name}: anchor links its plot auxiliaries, then its four pair markers"
        );
    }
    let plot_aux = region_table
        .table
        .units
        .iter()
        .filter(|unit| unit.id == SOUTH_PLOT_AUX_ID || unit.id == NORTH_PLOT_AUX_ID)
        .count();
    assert_eq!(plot_aux, 10, "two plot aux per city");
    let mut work_site_uids: Vec<u32> = region_table
        .table
        .units
        .iter()
        .filter(|unit| unit.id == GREAT_WORK_SITE_ID)
        .map(|unit| unit.uid)
        .collect();
    work_site_uids.sort_unstable();
    assert_eq!(work_site_uids, great_work_uids);
    assert_eq!(
        region_table
            .table
            .units
            .iter()
            .filter(|unit| unit.id == GREAT_WORK_AUX_ID)
            .count(),
        6,
        "two GW aux per Great Work"
    );
}

#[test]
fn legacy_high_pinned_poznan_shape_keeps_high_bins_and_remains_clamped() {
    // Behaviour compatibility: an existing region with high (Simoder-namespace) city pins keeps
    // them (and its Great Work uids stay high); its region-view bins remain at/above the native
    // clamp (no silent remap). Only a fresh region gets the low box uids.
    ensure_game_data();
    let temp = tempfile::tempdir().expect("temp dir");
    let mod_root = poznan_shape_mod(temp.path());
    let high = (0..5).map(|index| SIMODER_CITY_UID_BASE + 9 + index);
    let state = pinned_state(high);
    let mount = prepare_schema4_mod(&mod_root, 0, &state).expect("prepares");
    assert!(
        mount.failed.is_empty(),
        "mount failures: {:?}",
        mount
            .failed
            .iter()
            .map(|failure| failure.log_line.clone())
            .collect::<Vec<_>>()
    );
    let mounted = &mount.mounted[0];
    let mut city_uids: Vec<u32> = mounted.cities.iter().map(|city| city.city_uid).collect();
    city_uids.sort_unstable();
    assert_eq!(
        city_uids,
        vec![
            SIMODER_CITY_UID_BASE + 9,
            SIMODER_CITY_UID_BASE + 10,
            SIMODER_CITY_UID_BASE + 11,
            SIMODER_CITY_UID_BASE + 12,
            SIMODER_CITY_UID_BASE + 13,
        ]
    );
    // The legacy high namespace is scanned from its base upward, so the free high gap below the
    // pinned cities hosts the Great Work slots; nothing moves into the low box range.
    assert_eq!(
        mounted.great_work_uids,
        vec![
            SIMODER_CITY_UID_BASE,
            SIMODER_CITY_UID_BASE + 1,
            SIMODER_CITY_UID_BASE + 2,
        ],
        "legacy high-pinned region keeps high Great Work uids"
    );
    assert!(
        mounted
            .great_work_uids
            .iter()
            .all(|&uid| uid >= REGION_VIEW_BOX_UID_LIMIT),
        "legacy high pins stay in the clamped high namespace (no silent remap)"
    );
    let city_state = mounted
        .states
        .iter()
        .find(|state| state.city.is_some())
        .expect("city state");
    let table = state_units(city_state);
    let box_bin = table
        .table
        .units
        .iter()
        .find(|unit| unit.id == CITY_BOX_ID)
        .and_then(|unit| site_bin(unit, SITE_UID_BIN_KEY))
        .expect("CityBox site bin");
    assert!(
        box_bin >= REGION_VIEW_BOX_UID_LIMIT as i32,
        "legacy high CityBox bin {box_bin} stays at/above the native clamp (region view clamped; no remap)"
    );
}
