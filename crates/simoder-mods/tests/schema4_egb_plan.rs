#![forbid(unsafe_code)]

//! Plan-level EGB wiring tests:
//! a 4 km synthesized city plus roads ending at the city's own border plans successfully; an
//! 8 km synthesized city with roads carries the region/city EGB tails, places its edge marker at
//! the 8 km border and binds its isolated hub to its own uid; a mod shipping a `city.egb` is
//! rejected by the validator with `disallowed-egb` before synthesis; a synthesized city with a
//! short road fails closed with a clear message; the 1.0000005 m portal boundary passes
//! validation and synthesis while 100 m is rejected as `invalid-road-network`.

mod common;

use common::game_data::ensure_game_data;
use common::schema4::*;
use simoder_mods::schema4::{
    CITY_ZONES_BYTES, NORTH_PLOT_AUX_ID, PathSet, REGION_VIEW_BOX_UID_BASE, REGION_ZONES_BYTES,
    RegionOutcome, SHARED_PLOT_ANCHOR_ID, SOUTH_PLOT_AUX_ID, UnitTable, decode_pathset,
    decode_state_prefix, gunzip_state, load_region_mod, plan_region,
};

const REGION: &str = "egbplan";
const Z: f32 = -846.0;

/// Build a 32 km region.toml with one `[map]` city at the given position.
fn region_32km(region: &str, city: &str) -> String {
    let mut text = region_toml(region)
        .replace("widthMeters = 8192", "widthMeters = 32768")
        .replace("heightMeters = 8192", "heightMeters = 32768");
    text.push_str(&format!(
        "\n[map]\n[[map.cities]]\ncity = \"{city}\"\nxMeters = 0.0\nyMeters = 0.0\n"
    ));
    text
}

/// Write a complete synthesizable single-city mod; `city.egb` is written only when supplied.
fn write_mod(side_meters: u32, routes: &str, city_egb: Option<&[u8]>) -> tempfile::TempDir {
    ensure_game_data();
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    let city = format!("{REGION}-city");
    write(root, "mod.toml", manifest(&[REGION]).as_bytes());
    write(
        root,
        &format!("regions/{REGION}/region.toml"),
        region_32km(REGION, &city).as_bytes(),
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
    let city_text = city_toml(&city)
        .replace(
            "widthMeters = 8192",
            &format!("widthMeters = {side_meters}"),
        )
        .replace(
            "heightMeters = 8192",
            &format!("heightMeters = {side_meters}"),
        );
    write(
        root,
        &format!("regions/{REGION}/cities/{city}/city.toml"),
        city_text.as_bytes(),
    );
    write_region_terrain(root, REGION);
    if let Some(bytes) = city_egb {
        write(
            root,
            &format!("regions/{REGION}/cities/{city}/city.egb"),
            bytes,
        );
    }
    write(
        root,
        &format!("regions/{REGION}/routes.toml"),
        routes.as_bytes(),
    );
    dir
}

/// Length in bytes of the unit table at the start of `tail` (`[count, max_slots, 13]` + records).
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

/// Decode the unit table and EcoPathSet tail of a full region/city state (`side` = map side).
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
    let path_bytes = &tail[table_len..tail.len() - zones];
    let path_set = decode_pathset(path_bytes).expect("EcoPathSet v6 tail");
    (table, path_set)
}

/// Verify a unit table and every record's map x/y consistency with its position and `half`.
fn assert_marker_at(table: &UnitTable, position: [f32; 3], rotation: [f32; 9], half: f32) {
    let marker = table
        .units
        .iter()
        .find(|unit| unit.id == 0x22DD_0345)
        .expect("edge-marker unit");
    assert_eq!(marker.position, position);
    assert_eq!(marker.rotation, rotation);
    assert_eq!(marker.map_x, (position[0] + half) / (2.0 * half));
    assert_eq!(marker.map_y, (position[1] + half) / (2.0 * half));
}

#[test]
fn plan_region_accepts_four_km_synthesized_city_with_road_to_its_own_border() {
    // Probe: region 32 km, synthesized 4 km city (no authored state), road ending at
    // the city's own border (y = +-2048). The edge-marker walk must use the city box half 2048,
    // not the 8 km donor 4096, and must not require a road to the region border.
    let dir = write_mod(
        4096,
        "[[roads]]\npoints = [[0.0, -2048.0], [0.0, 2048.0]]\n",
        None,
    );
    let region = only_region(dir.path());
    let plan = plan_region(dir.path(), &region).expect("4 km synthesized city + roads plans");
    let region_state = plan
        .entries
        .iter()
        .find(|entry| entry.role() == "region.state")
        .expect("region.state entry");
    let region_raw = gunzip_state(&region_state.data).expect("region state gzip");
    let (region_units, region_path) = state_tails(&region_raw, 128);
    // One plot anchor + two plot auxiliaries (the zero region terrain centres at -1024).
    assert_eq!(region_units.units.len(), 3);
    assert_eq!(
        region_units
            .units
            .iter()
            .map(|unit| unit.id)
            .collect::<Vec<_>>(),
        vec![SHARED_PLOT_ANCHOR_ID, SOUTH_PLOT_AUX_ID, NORTH_PLOT_AUX_ID]
    );
    let anchor = &region_units.units[0];
    assert_eq!(anchor.uid, REGION_VIEW_BOX_UID_BASE);
    assert_eq!(anchor.position, [0.0, 0.0, -1024.0]);
    assert_eq!(anchor.flags, 14);
    assert_eq!(anchor.connections, vec![1, 2]);
    assert_eq!(region_units.units[1].position, [0.0, -4000.0, -224.0]);
    assert_eq!(region_units.units[2].position, [0.0, 4000.0, -224.0]);
    assert_eq!(region_units.units[1].connections, vec![0]);
    assert_eq!(region_units.units[2].connections, vec![0]);
    assert_eq!(
        region_path.points,
        vec![[0.0, -2048.0, Z], [0.0, 2048.0, Z]],
        "region state carries the planned two-point road"
    );
    let city_state = plan
        .entries
        .iter()
        .find(|entry| entry.role() == "city.egb")
        .expect("city.egb entry");
    assert_eq!(city_state.city(), Some("egbplan-city"));
    assert_eq!(
        &city_state.data[..2],
        &[0x1F, 0x8B],
        "4 km city state is synthesized as gzip"
    );
    let city_raw = gunzip_state(&city_state.data).expect("synthesized city state gzip");
    assert!(
        decode_state_prefix(&city_raw).is_ok(),
        "synthesized 4 km city state has a valid state prefix"
    );
}

#[test]
fn plan_region_carries_authored_region_and_city_tails_for_eight_km_city() {
    // An 8 km synthesized city (no city.egb) with a road ending at its own 4096 m border: the EGB
    // walk uses the 8 km box (no false MissingEdgeMarker for 8 km), the city state carries the
    // translated authored network and the 80 m-inside marker, and the isolated hub binds the
    // city's own uid (no unconnected partner).
    let dir = write_mod(
        8192,
        "[[roads]]\npoints = [[0.0, -4096.0], [0.0, 4096.0]]\n",
        None,
    );
    let region = only_region(dir.path());
    let plan = plan_region(dir.path(), &region).expect("8 km city + roads plans");
    let region_state = plan
        .entries
        .iter()
        .find(|entry| entry.role() == "region.state")
        .expect("region.state entry");
    let region_raw = gunzip_state(&region_state.data).expect("region state gzip");
    let (region_units, region_path) = state_tails(&region_raw, 128);
    assert_eq!(region_units.units.len(), 3);
    assert_eq!(region_units.units[0].id, SHARED_PLOT_ANCHOR_ID);
    assert_eq!(region_units.units[0].uid, REGION_VIEW_BOX_UID_BASE);
    assert_eq!(region_units.units[0].position, [0.0, 0.0, -1024.0]);
    assert_eq!(
        region_path.points,
        vec![[0.0, -4096.0, Z], [0.0, 4096.0, Z]],
    );
    let city_state = plan
        .entries
        .iter()
        .find(|entry| entry.role() == "city.egb")
        .expect("city.egb entry");
    let city_raw = gunzip_state(&city_state.data).expect("city state gzip");
    let (city_units, city_path) = state_tails(&city_raw, 512);
    assert_eq!(
        city_path.points, region_path.points,
        "city path set is the region network translated by -origin (origin 0,0)"
    );
    assert_marker_at(
        &city_units,
        [0.0, -4016.0, Z],
        [-1.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 1.0],
        4096.0,
    );
    let hub = city_units
        .units
        .iter()
        .find(|unit| unit.id == 0x4109_A3CD)
        .expect("trading hub");
    assert_eq!(
        hub.site_uid(),
        Some(REGION_VIEW_BOX_UID_BASE),
        "isolated single-city hub binds its own city uid"
    );
    let (header, _, _) = decode_state_prefix(&city_raw).expect("city prefix");
    assert_eq!(header.next_uid, city_units.next_uid());
}

#[test]
fn mod_with_city_egb_is_rejected_by_the_validator() {
    // Schema 4 mods never ship authored EcoGame state: any `*.egb` file fails validation with
    // `disallowed-egb` before the plan can read it, so there is no authored-state fallback.
    let dir = write_mod(
        4096,
        "[[roads]]\npoints = [[0.0, -2048.0], [0.0, 2048.0]]\n",
        Some(b"authored-city-egb-bytes"),
    );
    let error = load_region_mod(dir.path()).expect_err("authored city.egb must be rejected");
    assert_eq!(error.rule().as_str(), "disallowed-egb");
    assert!(
        error.location().ends_with("egbplan-city/city.egb"),
        "location names the rejected state file: {}",
        error.location()
    );
    assert!(
        error.message().contains("synthesized from the declared"),
        "message explains the declaration-only input contract: {}",
        error.message()
    );
}

#[test]
fn synthesized_short_road_passes_validation_but_fails_plan_with_clear_error() {
    // `short-8k` probe: 8 km synthesized city with road stub [[0,-1000],[0,1000]] inside its
    // 4096 m box. Format validation accepts it (border reach is a fail-closed synthesis check, not
    // a validation rule); plan_region rejects it with the MissingEdgeMarker message and no state is
    // emitted.
    let dir = write_mod(
        8192,
        "[[roads]]\npoints = [[0.0, -1000.0], [0.0, 1000.0]]\n",
        None,
    );
    let loaded = load_region_mod(dir.path()).expect("mod loads");
    let outcomes: Vec<_> = loaded.outcomes().to_vec();
    assert!(
        outcomes
            .iter()
            .all(|outcome| matches!(outcome, RegionOutcome::Valid(_))),
        "short synthesized road validates: {outcomes:?}"
    );
    let region = only_region(dir.path());
    let error = plan_region(dir.path(), &region).expect_err("short synthesized road fails closed");
    let message = error.to_string();
    assert!(
        message.contains("city 0 has no road edge-marker placement"),
        "message names the city and rule: {message}"
    );
    assert!(
        message.contains("does not reach the city box border"),
        "message explains the border-reach rule: {message}"
    );
}

#[test]
fn portal_boundary_tolerance_agrees_between_validation_and_egb() {
    // Format validation accepts an authored portal up to 1.0 m + 1e-6 (f64); EGB's f32
    // tolerance is 1.001 m so f32 rounding can never reject a portal validation accepted. A portal
    // 1.0000005 m beside the road passes validation and plans; 100 m is rejected.
    let boundary = write_mod(
        8192,
        "[[roads]]\npoints = [[0.0, -4096.0], [0.0, 4096.0]]\n\n[[portals]]\ncity = \"egbplan-city\"\nxMeters = 1.0000005\nyMeters = 0.0\n",
        None,
    );
    let region = only_region(boundary.path());
    let plan = plan_region(boundary.path(), &region).expect("1.0000005 m portal validates + plans");
    let city_state = plan
        .entries
        .iter()
        .find(|entry| entry.role() == "city.egb")
        .expect("city.egb entry");
    let city_raw = gunzip_state(&city_state.data).expect("city state gzip");
    let (city_units, _) = state_tails(&city_raw, 512);
    assert_marker_at(
        &city_units,
        [0.0, -4016.0, Z],
        [-1.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 1.0],
        4096.0,
    );
    // 100 m off the road: validation rejects with the typed invalid-road-network rule.
    let off_road = write_mod(
        8192,
        "[[roads]]\npoints = [[0.0, -4096.0], [0.0, 4096.0]]\n\n[[portals]]\ncity = \"egbplan-city\"\nxMeters = 100.0\nyMeters = 0.0\n",
        None,
    );
    let loaded = load_region_mod(off_road.path()).expect("mod loads");
    let outcomes: Vec<_> = loaded.outcomes().to_vec();
    let rejection = outcomes
        .iter()
        .find_map(|outcome| match outcome {
            RegionOutcome::Valid(_) => None,
            RegionOutcome::Rejected(rejection) => Some(rejection),
        })
        .expect("100 m portal is rejected");
    assert_eq!(rejection.rule().as_str(), "invalid-road-network");
    assert!(
        rejection.message().contains("100.00 m") && rejection.message().contains("within 1 m"),
        "message: {}",
        rejection.message()
    );
}
