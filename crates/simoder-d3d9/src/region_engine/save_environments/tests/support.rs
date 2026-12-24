//! Fixtures shared by the save-environment scan tests: a valid gzip city state and a save writer.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use flate2::Compression;
use flate2::write::GzEncoder;

pub(super) const REGION: u32 = 42;
pub(super) const ENVIRONMENT_A: u32 = 0x81CE_D36F;
pub(super) const ENVIRONMENT_B: u32 = 0xC2A9_C48F;

/// One decompressed city state whose environment is followed by the observed skill anchor.
pub(super) fn state_payload(environment: u32, addons: u32) -> Vec<u8> {
    state_payload_with_skills(environment, addons, &[1, 0xFD8D_1022, 0x0F57_16BC])
}

/// A city state with a caller-chosen skill table, so the anchor can be made invalid.
pub(super) fn state_payload_with_skills(environment: u32, addons: u32, skills: &[u32]) -> Vec<u8> {
    let mut payload = Vec::new();
    payload.extend_from_slice(&17_u32.to_be_bytes());
    payload.extend_from_slice(&0x622B_9CD7_u32.to_be_bytes());
    payload.extend_from_slice(&0x0F57_16BC_u32.to_be_bytes());
    payload.extend_from_slice(&addons.to_be_bytes());
    for _ in 0..addons {
        payload.extend_from_slice(&[0_u8; 8]);
    }
    payload.extend_from_slice(&environment.to_be_bytes());
    for skill in skills {
        payload.extend_from_slice(&skill.to_be_bytes());
    }
    payload.extend_from_slice(&7_u32.to_be_bytes());
    payload
}

/// Pack a decompressed state as one gzip member.
pub(super) fn gzip(payload: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(payload).expect("write payload");
    encoder.finish().expect("finish gzip")
}

/// Build a decompressed city/region-site state whose first EcoMap has `map_side` cells per side.
///
/// `map_side == None` writes an empty map table, so `city_state_layout` reports no map side.
pub(super) fn state_payload_with_map_side(
    version: u32,
    environment: u32,
    addons: u32,
    map_side: Option<u32>,
) -> Vec<u8> {
    let scripts = if version >= 20 {
        0x1123_389E_u32
    } else {
        0x0F57_16BC_u32
    };
    let mut payload = Vec::new();
    for word in [version, 0x622B_9CD7, scripts, addons] {
        payload.extend_from_slice(&word.to_be_bytes());
    }
    for _ in 0..addons {
        payload.extend_from_slice(&[0_u8; 8]);
    }
    for word in [environment, 1, 0xFD8D_1022, 0x0F57_16BC, 7, 0x2A] {
        payload.extend_from_slice(&word.to_be_bytes());
    }
    if version <= 18 {
        payload.extend_from_slice(&0_u32.to_be_bytes());
    }
    match map_side {
        Some(side) => {
            payload.extend_from_slice(&1_u32.to_be_bytes());
            payload.extend_from_slice(&4_u32.to_be_bytes());
            payload.extend_from_slice(&0xD779_C976_u32.to_be_bytes());
            payload.extend_from_slice(&(side * side).to_be_bytes());
            payload.extend_from_slice(&[0_u8; 8]);
        }
        None => {
            payload.extend_from_slice(&0_u32.to_be_bytes());
            payload.extend_from_slice(&4_u32.to_be_bytes());
        }
    }
    payload
}

/// Write `bytes` as `<root>/<region>/<city>/<file>` and return its path.
pub(super) fn write_save(root: &Path, city_uid: u32, file_name: &str, bytes: &[u8]) -> PathBuf {
    write_state_file(root, REGION, city_uid, file_name, bytes)
}

/// Write `bytes` as `<root>/<region>/<city>/<file>` and return its path.
pub(super) fn write_state_file(
    root: &Path,
    region: u32,
    city_uid: u32,
    file_name: &str,
    bytes: &[u8],
) -> PathBuf {
    let city_dir = root.join(region.to_string()).join(city_uid.to_string());
    fs::create_dir_all(&city_dir).expect("create city directory");
    let path = city_dir.join(file_name);
    fs::write(&path, bytes).expect("write save");
    path
}

/// Set a save file's modification time, so the layout resolver's freshness rule is deterministic.
pub(super) fn set_modified(path: &Path, modified: std::time::SystemTime) {
    let file = fs::OpenOptions::new()
        .write(true)
        .open(path)
        .expect("open save for timestamp");
    file.set_modified(modified).expect("set save timestamp");
}
