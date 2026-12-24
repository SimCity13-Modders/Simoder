#![forbid(unsafe_code)]

//! Plan-level regression tests:
//! the minimal live-hang shapes (`dbgspur`: two 8 km cities, a spine plus a spur at an interior
//! junction, no Great Works; and `dbggwnone`: the same road network plus a Great Work slot) now
//! plan end-to-end with every split path filling all declared native road curves, and a MixedSizes-
//! shaped 8 km region (three 4 km + two 2 km cities) with an authored regional road network plans
//! and walks the same way with side-generic synthesized city states (mods never ship authored
//! `city.egb`; the validator rejects any `*.egb` file with `disallowed-egb`).

mod common;

use common::egb_assert::{assert_native_path_walk, native_path_curves_filled};
use common::game_data::ensure_game_data;
use common::schema4::*;
use simoder_mods::schema4::{
    CITY_ZONES_BYTES, EntryOrigin, PathSet, REGION_ZONES_BYTES, UnitTable, decode_pathset,
    decode_pathset_prefix, decode_state_prefix, gunzip_state, plan_region,
};

/// One authored city in a multi-city plan fixture.
struct TestCity<'a> {
    name: &'a str,
    side_meters: u32,
    x_meters: f64,
    y_meters: f64,
}

/// Build a complete multi-city Schema 4 mod: region/city TOMLs, shared images, zero region
/// `terrain.png`, optional Great Works and `routes.toml` (never a `city.egb`).
fn write_region_mod<'a>(
    region: &str,
    extent_meters: u32,
    cities: &[TestCity<'a>],
    great_works: &[(&str, f64, f64, f64, f64)],
    routes: &str,
) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(root, "mod.toml", manifest(&[region]).as_bytes());
    let mut region_text = region_toml(region)
        .replace(
            "widthMeters = 8192",
            &format!("widthMeters = {extent_meters}"),
        )
        .replace(
            "heightMeters = 8192",
            &format!("heightMeters = {extent_meters}"),
        );
    region_text.push_str("\n[map]\n");
    for city in cities {
        region_text.push_str(&format!(
            "[[map.cities]]\ncity = \"{}\"\nxMeters = {:.1}\nyMeters = {:.1}\n",
            city.name, city.x_meters, city.y_meters
        ));
    }
    for (id, x, y, width, height) in great_works {
        region_text.push_str(&format!(
            "[[map.greatWorks]]\nid = \"{id}\"\nxMeters = {x:.1}\nyMeters = {y:.1}\nwidthMeters = {width:.1}\nheightMeters = {height:.1}\n"
        ));
    }
    write(
        root,
        &format!("regions/{region}/region.toml"),
        region_text.as_bytes(),
    );
    let png = grayscale16_png(1, 1);
    for image in [
        "images/icon.png",
        "images/thumb.png",
        "images/map.png",
        "images/city.png",
    ] {
        write(root, image, &png);
    }
    for city in cities {
        let city_text = city_toml(city.name)
            .replace(
                "widthMeters = 8192",
                &format!("widthMeters = {}", city.side_meters),
            )
            .replace(
                "heightMeters = 8192",
                &format!("heightMeters = {}", city.side_meters),
            );
        // The 1024-px authored class is valid for 2/4/8 km; the plan downsamples to `side / 8`.
        let city_dir = format!("regions/{region}/cities/{}", city.name);
        write(root, &format!("{city_dir}/city.toml"), city_text.as_bytes());
    }
    write_region_terrain(root, region);
    write(
        root,
        &format!("regions/{region}/routes.toml"),
        routes.as_bytes(),
    );
    dir
}

/// Length in bytes of the unit table at the start of a state tail (`[count, max_slots, 13]` + records).
fn unit_table_len(tail: &[u8]) -> usize {
    let count = u32::from_be_bytes(tail[0..4].try_into().unwrap()) as usize;
    let mut position = 12;
    for _ in 0..count {
        position += 5 * 4 + 8; // slot, id, uid, graphics group/state, map x/y
        let flags = u16::from_be_bytes(tail[position..position + 2].try_into().unwrap());
        position += 2;
        if flags & 1 != 0 {
            position += 4;
        }
        if flags & 2 != 0 {
            position += 36;
        }
        if flags & 4 != 0 {
            position += 12;
        }
        position += 16; // control16
        let bins = u32::from_be_bytes(tail[position..position + 4].try_into().unwrap()) as usize;
        position += 4 + bins * 8;
        let connections =
            u32::from_be_bytes(tail[position..position + 4].try_into().unwrap()) as usize;
        position += 4 + connections * 4;
    }
    position
}

/// Decode the unit table and EcoPathSet tail of a full region (128) or 8 km city (512) state.
fn state_tails(raw: &[u8], side: u32) -> (UnitTable, PathSet) {
    let (_, _, offset) = decode_state_prefix(raw).expect("state prefix");
    let tail = &raw[offset..];
    let table_len = unit_table_len(tail);
    let table = UnitTable::parse(&tail[..table_len]).expect("unit table");
    let zones = match side {
        128 => REGION_ZONES_BYTES,
        512 => CITY_ZONES_BYTES,
        other => panic!("unexpected map side {other}"),
    };
    let path_set = decode_pathset(&tail[table_len..tail.len() - zones]).expect("EcoPathSet v6");
    (table, path_set)
}

fn entry<'a>(
    plan: &'a simoder_mods::schema4::SynthesisPlan,
    role: &str,
) -> &'a simoder_mods::schema4::PlannedEntry {
    plan.entries
        .iter()
        .find(|entry| entry.role() == role)
        .unwrap_or_else(|| panic!("missing plan entry '{role}'"))
}

const SPINE_AND_SPUR: &str = "[[roads]]\n\
id = \"a-spine\"\n\
points = [[-10240.0, -16384.0], [-10240.0, 4096.0], [-10240.0, 12288.0], [-10240.0, 16384.0]]\n\
\n\
[[roads]]\n\
id = \"gw1-spur\"\n\
points = [[-10240.0, 4096.0], [-4096.0, 4096.0]]\n\
\n\
[[portals]]\n\
city = \"a1\"\n\
xMeters = -10240.0\n\
yMeters = 12288.0\n\
\n\
[[portals]]\n\
city = \"a2\"\n\
xMeters = -10240.0\n\
yMeters = 4096.0\n\
\n\
[trade]\n\
mode = \"none\"\n";

fn two_cities() -> [TestCity<'static>; 2] {
    [
        TestCity {
            name: "a1",
            side_meters: 8192,
            x_meters: -12288.0,
            y_meters: 12288.0,
        },
        TestCity {
            name: "a2",
            side_meters: 8192,
            x_meters: -12288.0,
            y_meters: 4096.0,
        },
    ]
}

/// `dbgspur` minimal hang shape: two 8 km cities, a spine passing through a T-junction with a spur,
/// no Great Works, trade none. The old unsplit encoder hung native `loadGame` on the 3-curve path;
/// the split encoder emits 3 paths over the same 4 segments and every path fills all curves.
#[test]
fn dbgspur_two_city_spine_plus_spur_plans_and_splits_junction_paths() {
    ensure_game_data();
    let cities = two_cities();
    let dir = write_region_mod("spurplan", 32768, &cities, &[], SPINE_AND_SPUR);
    let region = only_region(dir.path());
    let plan = plan_region(dir.path(), &region).expect("dbgspur-shaped region plans");

    let region_raw = gunzip_state(&entry(&plan, "region.state").data).expect("region gzip");
    let (region_units, region_path) = state_tails(&region_raw, 128);
    assert_eq!(region_path.points.len(), 5);
    assert_eq!(region_path.tangents.len(), 7);
    assert_eq!(region_path.segments.len(), 4);
    assert_eq!(region_path.paths.len(), 3);
    let paths: Vec<_> = region_path
        .paths
        .iter()
        .map(|path| (path.start_segment, path.end_segment, path.segment_count))
        .collect();
    assert_eq!(paths, vec![(0, 0, 1), (1, 2, 2), (3, 3, 1)]);
    assert_native_path_walk(&region_path);
    for (slot, path) in region_path.paths.iter().enumerate() {
        assert_eq!(
            native_path_curves_filled(&region_path, slot),
            path.segment_count,
            "path {slot} fills its declared curves"
        );
    }
    assert_eq!(
        region_units.units.len(),
        6,
        "two plot anchors + four plot auxiliaries, no GW units"
    );
    assert!(
        region_units
            .units
            .iter()
            .all(|unit| matches!(unit.id, 0x8C9C_3F0F | 0x752D_7FDD | 0x133D_5E11)),
        "road-authored region emits plot anchors and plot aux only (no cluster markers)"
    );
    // Each region plot anchor reuses the city uid in the record's `uid` field (it is not a
    // `0x29BFE583` CityBox); the city-state CityBox records below carry the same uids in that bin.
    let mut city_uids: Vec<u32> = region_units
        .units
        .iter()
        .filter(|unit| unit.id == 0x8C9C_3F0F)
        .map(|unit| unit.uid)
        .collect();
    city_uids.sort_unstable();

    let city_entries: Vec<_> = plan
        .entries
        .iter()
        .filter(|entry| entry.role() == "city.egb")
        .collect();
    assert_eq!(city_entries.len(), 2);
    let origins = [[-12288.0_f32, 12288.0], [-12288.0, 4096.0]];
    let names = ["a1", "a2"];
    for (index, city_entry) in city_entries.iter().enumerate() {
        let origin = origins[index];
        assert_eq!(city_entry.city(), Some(names[index]));
        let city_raw = gunzip_state(&city_entry.data).expect("city gzip");
        let (city_units, city_path) = state_tails(&city_raw, 512);
        assert_eq!(city_path.segments.len(), 4);
        assert_eq!(city_path.paths.len(), 3);
        assert_native_path_walk(&city_path);
        for (city_point, region_point) in city_path.points.iter().zip(&region_path.points) {
            assert_eq!(city_point[0], region_point[0] - origin[0]);
            assert_eq!(city_point[1], region_point[1] - origin[1]);
            assert_eq!(city_point[2], region_point[2]);
        }
        assert!(
            city_units.units.iter().any(|unit| unit.id == 0x22DD_0345),
            "edge marker"
        );
        // Region-view city items are built from CityBox units (`0xEAD38A03`) carrying the
        // allocated site uid in the `0x29BFE583` bin: one per region city, not the donor's lone
        // bin-1026 box.
        let mut box_uids: Vec<u32> = city_units
            .units
            .iter()
            .filter(|unit| unit.id == 0xEAD3_8A03)
            .map(|unit| unit.site_uid().expect("CityBox carries its site uid"))
            .collect();
        box_uids.sort_unstable();
        assert_eq!(
            box_uids, city_uids,
            "one CityBox per region city with allocated uids"
        );
    }
}

/// `dbggwnone` hang shape: the same spine+spur network plus a Great Work slot (the corrected root
/// cause is the junction path, not GW units). Region units carry the GW site + two supports; city
/// units carry the GW proxy/link; all path sets still walk fully.
#[test]
fn dbggwnone_two_city_great_work_plus_spur_plans_with_gw_units_and_split_paths() {
    ensure_game_data();
    let cities = two_cities();
    let dir = write_region_mod(
        "spurgwplan",
        32768,
        &cities,
        &[("gw1", -4096.0, 4096.0, 2048.0, 2048.0)],
        SPINE_AND_SPUR,
    );
    let region = only_region(dir.path());
    let plan = plan_region(dir.path(), &region).expect("dbggwnone-shaped region plans");
    let region_raw = gunzip_state(&entry(&plan, "region.state").data).expect("region gzip");
    let (region_units, region_path) = state_tails(&region_raw, 128);
    assert_eq!(region_path.segments.len(), 4);
    assert_eq!(region_path.paths.len(), 3);
    assert_native_path_walk(&region_path);
    let count = |id: u32| {
        region_units
            .units
            .iter()
            .filter(|unit| unit.id == id)
            .count()
    };
    // 2 anchors + 1 GW site + 2 GW aux + 4 plot aux = 9 units.
    assert_eq!(region_units.units.len(), 9);
    assert_eq!(
        count(0x8C9C_3F0F),
        2,
        "two plot anchors in the single road component"
    );
    assert_eq!(
        count(0xCF25_1A6B) + count(0xD804_F93F) + count(0xDD4F_A6FA),
        0,
        "no legacy cluster marker families remain"
    );
    assert_eq!(count(0x752D_7FDD), 2, "two south plot auxiliaries");
    assert_eq!(count(0x133D_5E11), 2, "two north plot auxiliaries");
    assert_eq!(count(0x0EAA_3965), 1, "one Great Work site unit");
    assert_eq!(count(0xDA9F_C2BA), 2, "two Great Work support units");
    let mut city_uids: Vec<u32> = region_units
        .units
        .iter()
        .filter(|unit| unit.id == 0x8C9C_3F0F)
        .map(|unit| unit.uid)
        .collect();
    city_uids.sort_unstable();

    for city_entry in plan
        .entries
        .iter()
        .filter(|entry| entry.role() == "city.egb")
    {
        let city_raw = gunzip_state(&city_entry.data).expect("city gzip");
        let (city_units, city_path) = state_tails(&city_raw, 512);
        assert_native_path_walk(&city_path);
        assert!(
            city_units.units.iter().any(|unit| unit.id == 0x3232_4E80),
            "GW proxy"
        );
        assert!(
            city_units.units.iter().any(|unit| unit.id == 0x8C21_4A11),
            "GW link"
        );
        assert!(
            city_units.units.iter().any(|unit| unit.id == 0x22DD_0345),
            "edge marker"
        );
        let mut box_uids: Vec<u32> = city_units
            .units
            .iter()
            .filter(|unit| unit.id == 0xEAD3_8A03)
            .map(|unit| unit.site_uid().expect("CityBox carries its site uid"))
            .collect();
        box_uids.sort_unstable();
        assert_eq!(
            box_uids, city_uids,
            "one CityBox per region city with allocated uids"
        );
    }
}

const MIXED_SIZES_ROUTES: &str = "[[roads]]\n\
id = \"north-highway\"\n\
points = [[4096.0, 3072.0], [3072.0, 3072.0], [2048.0, 3072.0], [1024.0, 3072.0], [512.0, 3072.0], [512.0, 4096.0]]\n\
\n\
[[roads]]\n\
id = \"small-a-ramp\"\n\
points = [[1024.0, 3072.0], [1024.0, 2048.0], [1024.0, 1024.0], [1024.0, 0.0]]\n\
\n\
[[roads]]\n\
id = \"small-b-ramp\"\n\
points = [[3072.0, 3072.0], [3072.0, 2048.0], [3072.0, 1024.0], [3072.0, 0.0]]\n\
\n\
[[roads]]\n\
id = \"mid-b-approach\"\n\
points = [[2048.0, 3072.0], [2048.0, 2048.0], [2048.0, 0.0], [2048.0, -2048.0], [2048.0, -4096.0]]\n\
\n\
[[roads]]\n\
id = \"mid-c-approach\"\n\
points = [[512.0, 3072.0], [0.0, 3072.0], [-1024.0, 3072.0], [-2048.0, 3072.0], [-4096.0, 3072.0]]\n\
\n\
[[roads]]\n\
id = \"mid-a-approach\"\n\
points = [[-2048.0, 3072.0], [-2048.0, 2048.0], [-2048.0, 0.0], [-2048.0, -2048.0], [-2048.0, -4096.0]]\n\
\n\
[[portals]]\n\
city = \"small-a\"\n\
xMeters = 1024.0\n\
yMeters = 1024.0\n\
\n\
[[portals]]\n\
city = \"small-b\"\n\
xMeters = 3072.0\n\
yMeters = 1024.0\n\
\n\
[[portals]]\n\
city = \"mid-a\"\n\
xMeters = -2048.0\n\
yMeters = -2048.0\n\
\n\
[[portals]]\n\
city = \"mid-b\"\n\
xMeters = 2048.0\n\
yMeters = -2048.0\n\
\n\
[[portals]]\n\
city = \"mid-c\"\n\
xMeters = -2048.0\n\
yMeters = 3072.0\n\
\n\
[trade]\n\
mode = \"auto\"\n\
pairScope = \"connected\"\n\
regionGroup = \"all\"\n";

fn mixed_sizes_cities() -> [TestCity<'static>; 5] {
    [
        TestCity {
            name: "mid-a",
            side_meters: 4096,
            x_meters: -2048.0,
            y_meters: -2048.0,
        },
        TestCity {
            name: "mid-b",
            side_meters: 4096,
            x_meters: 2048.0,
            y_meters: -2048.0,
        },
        TestCity {
            name: "mid-c",
            side_meters: 4096,
            x_meters: -2048.0,
            y_meters: 2048.0,
        },
        TestCity {
            name: "small-a",
            side_meters: 2048,
            x_meters: 1024.0,
            y_meters: 1024.0,
        },
        TestCity {
            name: "small-b",
            side_meters: 2048,
            x_meters: 3072.0,
            y_meters: 1024.0,
        },
    ]
}

/// MixedSizes source trees without authored `city.egb` synthesize every non-8 km city state from
/// the side-generic road-authored tail: the plan succeeds, each city state has its own EcoMap/zone
/// side (`256`/`128` for 4/2 km), one CityBox per region city, and the translated road path set.
#[test]
fn mixed_size_region_without_authored_city_egb_synthesizes_states() {
    ensure_game_data();
    let cities = mixed_sizes_cities();
    let dir = write_region_mod("mixedsizesnocity", 8192, &cities, &[], MIXED_SIZES_ROUTES);
    let region = only_region(dir.path());
    let plan = plan_region(dir.path(), &region)
        .expect("MixedSizes region synthesizes without authored city.egb");
    let states: Vec<_> = plan
        .entries
        .iter()
        .filter(|entry| entry.role() == "city.egb")
        .collect();
    assert_eq!(states.len(), 5);
    for (entry, city) in states.iter().zip(cities.iter()) {
        assert_eq!(
            entry.origin,
            EntryOrigin::Synthesized,
            "{} state is synthesized",
            city.name
        );
        let raw = gunzip_state(&entry.data).expect("city state gzip");
        let (header, maps, offset) = decode_state_prefix(&raw).expect("city state prefix");
        let eco_side = city.side_meters / 16;
        assert_eq!(maps.len(), 33);
        assert!(
            maps.iter().all(|map| map.side == eco_side),
            "{} EcoMap side {eco_side}",
            city.name
        );
        let (table, table_len) = UnitTable::parse_prefix(&raw[offset..]).expect("city unit table");
        assert_eq!(header.next_uid, table.next_uid(), "allocated uid counter");
        assert_eq!(
            table
                .units
                .iter()
                .filter(|unit| unit.id == 0xEAD3_8A03)
                .count(),
            5,
            "{}: one CityBox per region city",
            city.name
        );
        assert!(
            table.units.iter().any(|unit| unit.id == 0xA70F_D2CA),
            "{}: translated road portal unit",
            city.name
        );
        let (path_set, path_len) =
            decode_pathset_prefix(&raw[offset + table_len..]).expect("translated city path set");
        assert!(!path_set.paths.is_empty(), "{}: city roads", city.name);
        let zones_at = offset + table_len + path_len;
        let zone_side = u32::from_be_bytes(
            raw[zones_at + 20..zones_at + 24]
                .try_into()
                .expect("zone side word"),
        );
        assert_eq!(zone_side, eco_side, "{} zone rows", city.name);
    }
}
