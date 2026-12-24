#![forbid(unsafe_code)]

//! Built-in high-resolution region-map icon artwork for custom templates.
//!
//! The launcher loads map markers from `Graphics/RegionMaps/<name>.png`; the game's asset
//! service resolves that path by basename to `2F7D0004:0:fnv1_lower(<name>)` (the retail
//! `map-icon-city-claimed` resource lives at `2F7D0004:0:78968BEF`). For upscaled custom
//! markers ([`super::map_icon_scale`]) the claim overlay points the hidden marker image at the
//! following host-owned resources instead of stretching the 140x90 retail rasters:
//!
//! - [`CLAIMED_8K_RESOURCE`] — 8 km / large claimed city (dense 45-block artwork);
//! - [`CLAIMED_4X4_RESOURCE`] — 4 km city (compact 21-block artwork);
//! - [`NEW_UPSCALED_RESOURCE`] — unclaimed city (high-resolution vanilla-style empty plate).
//!
//! [`overlay_bytes`] builds one deterministic DBPF v3 overlay with those three PNG resources.
//! The resource bridge mounts it in RAM together with the custom region packages, so no file is
//! written to `SimCityData` and retail/Vanilla sessions never mount it.

use std::sync::OnceLock;

use simoder_core::{Digest, Sha256, Tgi, fnv1_name_hash};

/// Retail PNG artwork resource type (`0x2F7D0004`).
const UI_PNG_TYPE_ID: u32 = simoder_formats::symbol_dictionary::PNG_TYPE_ID;

/// Resource basename and `Graphics/RegionMaps` file stem for the upscaled 8 km claimed icon.
pub const CLAIMED_8K_RESOURCE: &str = "simoder-map-icon-city-claimed-8k";

/// Resource basename and `Graphics/RegionMaps` file stem for the compact 4x4 claimed icon.
pub const CLAIMED_4X4_RESOURCE: &str = "simoder-map-icon-city-claimed-4x4";

/// Resource basename and `Graphics/RegionMaps` file stem for the unclaimed empty plate.
pub const NEW_UPSCALED_RESOURCE: &str = "simoder-map-icon-city-new-upscaled";

const CLAIMED_8K_PNG: &[u8] =
    include_bytes!("../../assets/region_map_icon_city_claimed_upscaled.png");
const CLAIMED_4X4_PNG: &[u8] = include_bytes!("../../assets/region_map_icon_city_claimed_4x4.png");
const NEW_UPSCALED_PNG: &[u8] =
    include_bytes!("../../assets/region_map_icon_city_new_upscaled.png");

/// The `2F7D0004:0` TGI the game resolves for `Graphics/RegionMaps/<resource>.png`.
pub fn icon_tgi(resource: &str) -> Tgi {
    Tgi {
        type_id: UI_PNG_TYPE_ID,
        group: 0,
        instance: fnv1_name_hash(resource),
    }
}

/// The three built-in icon PNGs with their resource TGIs, in deterministic order.
pub fn icon_entries() -> Vec<(Tgi, Vec<u8>)> {
    vec![
        (icon_tgi(CLAIMED_8K_RESOURCE), CLAIMED_8K_PNG.to_vec()),
        (icon_tgi(CLAIMED_4X4_RESOURCE), CLAIMED_4X4_PNG.to_vec()),
        (icon_tgi(NEW_UPSCALED_RESOURCE), NEW_UPSCALED_PNG.to_vec()),
    ]
}

/// Deterministic uncompressed DBPF v3 overlay bytes containing the three icon PNG resources.
///
/// Cached for the process lifetime; callers receive a copy to hand to the mount stream.
pub fn overlay_bytes() -> Vec<u8> {
    static OVERLAY: OnceLock<Vec<u8>> = OnceLock::new();
    OVERLAY
        .get_or_init(|| {
            simoder_formats::build_resource_overlay(&icon_entries())
                .expect("built-in map icon overlay must build")
        })
        .clone()
}

/// SHA-256 digest of [`overlay_bytes`], cached for the region-package mount fingerprint.
pub fn overlay_digest() -> [u8; 32] {
    static DIGEST: OnceLock<[u8; 32]> = OnceLock::new();
    *DIGEST.get_or_init(|| {
        let bytes = overlay_bytes();
        let mut hasher = Sha256::new();
        hasher.update(&bytes);
        hasher.finalize().into()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_dimensions(bytes: &[u8]) -> (u32, u32) {
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
        (
            u32::from_be_bytes(bytes[16..20].try_into().unwrap()),
            u32::from_be_bytes(bytes[20..24].try_into().unwrap()),
        )
    }

    #[test]
    fn builtin_icons_are_distinct_1000x562_pngs() {
        assert_eq!(png_dimensions(CLAIMED_8K_PNG), (1000, 562));
        assert_eq!(png_dimensions(CLAIMED_4X4_PNG), (1000, 562));
        assert_eq!(png_dimensions(NEW_UPSCALED_PNG), (1000, 562));
        let names = [
            CLAIMED_8K_RESOURCE,
            CLAIMED_4X4_RESOURCE,
            NEW_UPSCALED_RESOURCE,
        ];
        for (index, name) in names.iter().enumerate() {
            for other in &names[index + 1..] {
                assert_ne!(
                    icon_tgi(name),
                    icon_tgi(other),
                    "TGI collision for {name}/{other}"
                );
            }
            assert!(name.starts_with("simoder-map-icon-city-"));
        }
    }

    #[test]
    fn retail_claimed_anchor_uses_the_same_basename_hash_convention() {
        // Retail `map-icon-city-claimed` lives at `2F7D0004:0:78968BEF` in SimCity_App.package;
        // the host resource names follow the same `fnv1_lower(basename)` convention.
        assert_eq!(icon_tgi("map-icon-city-claimed").instance, 0x7896_8BEF);
        assert_ne!(icon_tgi(CLAIMED_8K_RESOURCE).instance, 0x7896_8BEF);
    }

    #[test]
    fn overlay_contains_the_three_mounted_png_resources() {
        let bytes = overlay_bytes();
        let package = simoder_formats::dbpf::MemoryPackage::parse(&bytes).expect("valid overlay");
        assert_eq!(package.entries().len(), 3);
        for (tgi, expected) in icon_entries() {
            let entry = package
                .entries()
                .iter()
                .find(|entry| {
                    entry.id.type_id == tgi.type_id
                        && entry.id.group == tgi.group
                        && entry.id.instance == tgi.instance
                })
                .unwrap_or_else(|| {
                    panic!(
                        "missing TGI {:08X}:{:08X}:{:08X}",
                        tgi.type_id, tgi.group, tgi.instance
                    )
                });
            let data = package.read_raw(entry).expect("read mounted PNG");
            assert_eq!(data, expected.as_slice());
            assert_eq!(png_dimensions(data), (1000, 562));
        }
    }
}
