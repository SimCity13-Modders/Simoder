//! Integration tests for the Schema 4 in-memory synthesis first slice and derived cache
//! (ADR-0004 "Supplied vs derived").

#[path = "../common/mod.rs"]
mod common;

use std::fs;

use std::path::Path;

use common::schema4::*;
use common::symbols::{deposit_instance, type_id};

use simoder_formats::MemoryPackage;

use simoder_mods::config::{MOD_ASSET_GROUP_ID, RAW_ASSET_TYPE_ID};

use simoder_mods::schema4::{
    CITY_STATE_RAW_BYTES, CacheKey, CityBinding, Delivery, DepositLayerMasks, DerivedComparison,
    DerivedManifest, ED_TILE_BYTES, ED_TILE_DONOR_SHA256, EntryOrigin, F0_TILE_BYTES,
    F0_TILE_HEADER, ROUTES_PAYLOAD_BYTES, RetailTemplate, STRUCTURAL_CITY_ENVIRONMENT,
    STRUCTURAL_CITY_UID, StateHeader, SynthesisBinding, SynthesisError, UnitTable, binding_payload,
    city_list_payload, city_list_payload_for_cities, city_state_maps, city_state_maps_with_terrain,
    compare_derived_artifacts, compare_supplied_with_derived, decode_pathset_prefix,
    decode_state_prefix, derived_cache_directory, ed_instances, ed_tile_bytes,
    encode_donor_city_state, encode_region_state_with_environment, f0_instances, gunzip_state,
    gzip_state, masks_downsample, plan_region, plan_region_with_binding, region_state_maps,
    routes_payload, sha256_hex, source_tree_digest, synthesize_region,
    synthesize_region_with_binding,
};

const COAL_TOTAL: u64 = 600;

const ORE_TOTAL: u64 = 10;

/// Build a synthetic but complete Schema 4 mod: images, control/terrain rasters, coal+ore masks
/// and locale tables. No `.egb` is shipped: mods never carry authored state.
fn synthesis_fixture(with_control_and_terrain: bool) -> tempfile::TempDir {
    let dir = valid_mod();
    let root = dir.path();
    let png_1x1 = grayscale16_png(1, 1);
    for image in [
        "images/icon.png",
        "images/thumb.png",
        "images/map.png",
        "images/city.png",
    ] {
        write(root, image, &png_1x1);
    }
    if with_control_and_terrain {
        write(
            root,
            "regions/superflat/cities/superflat-city/control.png",
            &grayscale16_png(1024, 1024),
        );
        // Region terrain is the fixed 4096² L16 field (policy); city F0 is derived from it
        // and the city rasters keep the class ladder.
        write_region_terrain(root, "superflat");
    }
    let mut coal = vec![0_u16; 1024 * 1024];
    coal[0] = 100;
    coal[1] = 200;
    coal[2] = 300;
    write(
        root,
        "regions/superflat/cities/superflat-city/masks/coal.png",
        &grayscale16_png_words(1024, 1024, &coal),
    );
    let mut ore = vec![0_u16; 1024 * 1024];
    ore[0] = 10;
    write(
        root,
        "regions/superflat/cities/superflat-city/masks/ore.png",
        &grayscale16_png_words(1024, 1024, &ore),
    );
    write(root, "locale/en.toml", b"title = \"Mod\"\n");
    write(
        root,
        "regions/superflat/locale/en.toml",
        b"title = \"Region\"\n",
    );
    dir
}

fn load_region(dir: &Path) -> simoder_mods::schema4::RegionSource {
    only_region(dir)
}

mod synthesis_cache;
mod synthesis_city_state;
mod synthesis_identity;
mod synthesis_plan;
