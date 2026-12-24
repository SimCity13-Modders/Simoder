//! Shared fixtures for regional transport (`routes.toml` roads/rail/waterways) tests.

use std::fs;

use simoder_mods::schema4::{
    PathSet, PlannedEntry, RegionRejection, SparseUnitTable, SynthesisPlan, UnitTable,
    decode_pathset_prefix, decode_state_prefix,
};

use super::schema4::*;

/// Build a `region.toml` string with `[map]` cities and optional Great Works.
pub fn region_with_map(
    region: &str,
    extent: u32,
    cities: &[(&str, f64, f64)],
    works: &[(&str, f64, f64, f64, f64)],
) -> String {
    let mut text = region_toml(region)
        .replace("widthMeters = 8192", &format!("widthMeters = {extent}"))
        .replace("heightMeters = 8192", &format!("heightMeters = {extent}"));
    text.push_str("\n[map]\n");
    for (name, x, y) in cities {
        text.push_str(&format!(
            "[[map.cities]]\ncity = \"{name}\"\nxMeters = {x:.1}\nyMeters = {y:.1}\n"
        ));
    }
    for (id, x, y, width, height) in works {
        text.push_str(&format!(
            "[[map.greatWorks]]\nid = \"{id}\"\nxMeters = {x:.1}\nyMeters = {y:.1}\nwidthMeters = {width:.1}\nheightMeters = {height:.1}\n"
        ));
    }
    text
}

/// Write a complete synthesizable mod with one region and a zero region `terrain.png`.
///
/// `cities` are `(name, side_meters, x, y)`; `works` are `(id, x, y, width, height)`; `routes` is
/// the optional `routes.toml` text (no `.egb` is ever written). The zero region terrain yields
/// zero city F0/state fields and the `-1024` plot anchor, matching the old zero `height.png`.
pub fn write_transport_mod(
    region: &str,
    extent: u32,
    cities: &[(&str, u32, f64, f64)],
    works: &[(&str, f64, f64, f64, f64)],
    routes: &str,
) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(root, "mod.toml", manifest(&[region]).as_bytes());
    let map_cities: Vec<(&str, f64, f64)> =
        cities.iter().map(|&(name, _, x, y)| (name, x, y)).collect();
    write(
        root,
        &format!("regions/{region}/region.toml"),
        region_with_map(region, extent, &map_cities, works).as_bytes(),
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
    for &(name, side_meters, _, _) in cities {
        let city_text = city_toml(name)
            .replace(
                "widthMeters = 8192",
                &format!("widthMeters = {side_meters}"),
            )
            .replace(
                "heightMeters = 8192",
                &format!("heightMeters = {side_meters}"),
            );
        let city_dir = format!("regions/{region}/cities/{name}");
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

/// One 32 km single-city mod with a verbatim `routes.toml` and optional `[map]`; returns the
/// region rejection (the caller expects exactly one rejected region).
pub fn single_city_rejection(routes: &str, with_map: bool) -> RegionRejection {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    let region = "transport";
    write(root, "mod.toml", manifest(&[region]).as_bytes());
    let mut region_text = region_toml(region)
        .replace("widthMeters = 8192", "widthMeters = 32768")
        .replace("heightMeters = 8192", "heightMeters = 32768");
    if with_map {
        region_text
            .push_str("\n[map]\n[[map.cities]]\ncity = \"solo\"\nxMeters = 0.0\nyMeters = 0.0\n");
    }
    write(
        root,
        &format!("regions/{region}/region.toml"),
        region_text.as_bytes(),
    );
    write(
        root,
        &format!("regions/{region}/cities/solo/city.toml"),
        city_toml("solo").as_bytes(),
    );
    write(
        root,
        &format!("regions/{region}/routes.toml"),
        routes.as_bytes(),
    );
    rejection(root)
}

/// Decode the unit table and EcoPathSet prefix of a full region or city state through the
/// shared `SparseUnitTable::parse_prefix` parser (no manual unit-table stride walk).
pub fn state_tails(raw: &[u8]) -> (UnitTable, PathSet) {
    let (_, _, offset) = decode_state_prefix(raw).expect("state prefix");
    let tail = &raw[offset..];
    let (table, table_len) = SparseUnitTable::parse_prefix(tail).expect("unit table");
    let (path_set, _) = decode_pathset_prefix(&tail[table_len..]).expect("EcoPathSet prefix");
    (table.table, path_set)
}

/// Find one plan entry by `role` and optional city name.
pub fn plan_entry<'a>(plan: &'a SynthesisPlan, role: &str, city: Option<&str>) -> &'a PlannedEntry {
    plan.entries
        .iter()
        .find(|entry| entry.role() == role && entry.city() == city)
        .unwrap_or_else(|| panic!("missing plan entry '{role}' for city {city:?}"))
}

/// Extract the entry-id word of every emitted EcoPathSet path in path-slot order.
pub fn path_entry_ids(path_set: &PathSet) -> Vec<u32> {
    path_set.paths.iter().map(|path| path.entry_id).collect()
}

/// Decode the EcoPathSet prefix of any synthesized region or city state (zones length varies by
/// city side, so the path-set prefix is the side-generic reader).
pub fn state_path_set_prefix(raw: &[u8]) -> PathSet {
    state_tails(raw).1
}

/// Write a file inside a temp mod root (creating parent directories).
pub fn write_file(root: &std::path::Path, relative: &str, bytes: &[u8]) {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("fixture dir");
    }
    fs::write(path, bytes).expect("fixture file");
}
