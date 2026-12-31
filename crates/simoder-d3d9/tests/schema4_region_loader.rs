//! Schema 4 end-to-end region-loader tests.
//!
//! Real mod directories, the real strict TOON sidecar/allocation-state owners, the real slot
//! assigner, registry, mount preparation, derived-cache writer and declaration adapter. No game
//! process, no retail packages.

mod common;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use flate2::Compression;
use flate2::write::{GzEncoder, ZlibEncoder};
use simoder_core::DiagnosticLogPipeline;
use simoder_d3d9::region_engine::{
    DeclaredEnvironment, DeclaredRegionPackageSource, EnrolledModDirectory,
    RegionDeclarationReport, RegionEnvironmentRegistry, SlotOutcome,
    load_and_apply_region_declarations,
};
use simoder_formats::MemoryPackage;
use simoder_formats::config::DeveloperConsoleConfig;
use simoder_formats::symbol_dictionary::{
    lookup_property_symbol, lookup_resource_symbol, lookup_type_symbol,
};
use simoder_mods::schema4::{
    ALLOCATION_STATE_FILE_NAME, ED_TILE_HEADER, NORTH_PLOT_AUX_ID, REGION_STATE_ENVIRONMENT,
    RETAIL_REGION_STATE_INSTANCE, RetailTemplate, SHARED_PLOT_ANCHOR_ID, SOUTH_PLOT_AUX_ID,
    binding_payload, city_environment_payload, city_list_payload_for_cities, decode_state_prefix,
    gunzip_state, load_allocation_state, sha256_hex, source_tree_digest,
};

/// Numbers that follow from the region name `superflat` and the city name `c1`.
const SUPERFLAT_SLOT: u32 = 380_656;
const SUPERFLAT_UID: u32 = 458_572;
const SUPERFLAT_ENVIRONMENT: u32 = 0x5350_0000 + SUPERFLAT_UID;

const SIDECAR: &str = "region_slots.toon";

/// Canonical type id for `symbol` from the single-owner symbol dictionary.
fn type_id(symbol: &str) -> u32 {
    lookup_type_symbol(symbol)
        .unwrap_or_else(|_| panic!("dictionary type '{symbol}' exists"))
        .type_id
}

/// Canonical property hash for `symbol` from the single-owner symbol dictionary.
fn property_id(symbol: &str) -> u32 {
    lookup_property_symbol(symbol)
        .unwrap_or_else(|_| panic!("dictionary property '{symbol}' exists"))
        .property_id
}

/// Canonical resource TGI for `symbol` from the single-owner symbol dictionary.
fn resource_tgi(symbol: &str) -> simoder_core::Tgi {
    lookup_resource_symbol(symbol)
        .unwrap_or_else(|_| panic!("dictionary resource '{symbol}' exists"))
        .tgi
}

// --- synthetic fixture helpers -----------------------------------------------------------------

fn write_file(root: &Path, relative: &str, bytes: &[u8]) {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("fixture dir");
    }
    fs::write(path, bytes).expect("fixture file");
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFF_u32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc = crc32(kind);
    // Continue the CRC across the payload without allocating a second buffer.
    let mut state = !crc;
    for &byte in data {
        state ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (state & 1).wrapping_neg();
            state = (state >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    crc = !state;
    out.extend_from_slice(&crc.to_be_bytes());
}

/// Minimal lossless 16-bit greyscale PNG (all-zero field) accepted by the raster validator.
fn grayscale16_zeros(width: u32, height: u32) -> Vec<u8> {
    let row = 1 + (width as usize) * 2;
    let raw = vec![0_u8; row * height as usize];
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&raw).expect("zlib");
    let compressed = encoder.finish().expect("zlib finish");
    let mut out = Vec::new();
    out.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[16, 0, 0, 0, 0]); // 16-bit greyscale, deflate, no filter/interlace
    png_chunk(&mut out, b"IHDR", &ihdr);
    png_chunk(&mut out, b"IDAT", &compressed);
    png_chunk(&mut out, b"IEND", &[]);
    out
}

fn tiny_png() -> Vec<u8> {
    grayscale16_zeros(1, 1)
}

/// Minimal lossless 8-bit RGB PNG (solid colour): `R=soil`, `G=forest`, `B=groundwater`.
fn rgb8_solid_png(width: u32, height: u32, rgb: [u8; 3]) -> Vec<u8> {
    let row = 1 + (width as usize) * 3;
    let mut raw = vec![0_u8; row * height as usize];
    for y in 0..height as usize {
        let base = y * row;
        for x in 0..width as usize {
            raw[base + 1 + x * 3..base + 4 + x * 3].copy_from_slice(&rgb);
        }
    }
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&raw).expect("zlib");
    let compressed = encoder.finish().expect("zlib finish");
    let mut out = Vec::new();
    out.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]); // 8-bit RGB, deflate, no filter/interlace
    png_chunk(&mut out, b"IHDR", &ihdr);
    png_chunk(&mut out, b"IDAT", &compressed);
    png_chunk(&mut out, b"IEND", &[]);
    out
}

/// One valid 8 km Schema 4 mod under `root/mods/<mod_dir>/` with region `superflat`, city `c1`.
fn write_schema4_mod(root: &Path, mod_dir: &str, region: &str, city: &str) -> PathBuf {
    write_schema4_mod_sized(root, mod_dir, region, city, 8192)
}

/// One valid Schema 4 mod with a `city_side` city extent. Every city state (including non-8 km
/// extents) is synthesized from the declarations; no `city.egb` is shipped.
fn write_schema4_mod_sized(
    root: &Path,
    mod_dir: &str,
    region: &str,
    city: &str,
    city_side: u32,
) -> PathBuf {
    let mod_root = root.join("mods").join(mod_dir);
    write_file(
        &mod_root,
        "mod.toml",
        format!(
            "schemaVersion = 4\ncontract = \"simoder.region\"\n\n[[regions]]\nname = \"{region}\"\n"
        )
        .as_bytes(),
    );
    write_file(
        &mod_root,
        &format!("regions/{region}/region.toml"),
        format!(
            "name = \"{region}\"\nlevelNameKey = \"region.{region}.name\"\n\
             levelDescriptionKey = \"region.{region}.description\"\nicon = \"images/icon.png\"\n\
             widthMeters = 8192\nheightMeters = 8192\n\n[imageSlots]\n\
             \"ui.thumb\" = \"images/thumb.png\"\n\"ui.isometricMap\" = \"images/map.png\"\n"
        )
        .as_bytes(),
    );
    write_file(
        &mod_root,
        &format!("regions/{region}/cities/{city}/city.toml"),
        format!(
            "name = \"{city}\"\nnameKey = \"city.{city}.name\"\n\
             descriptionKey = \"city.{city}.description\"\nicon = \"images/city.png\"\n\
             widthMeters = {city_side}\nheightMeters = {city_side}\nrasterWidth = 1024\nrasterHeight = 1024\n\
             deposits = []\n"
        )
        .as_bytes(),
    );
    let png = tiny_png();
    for image in [
        "images/icon.png",
        "images/thumb.png",
        "images/map.png",
        "images/city.png",
    ] {
        write_file(&mod_root, image, &png);
    }
    write_file(
        &mod_root,
        &format!("regions/{region}/terrain.png"),
        &grayscale16_zeros(4096, 4096),
    );
    // Authored flat-forest eco.png (R=0, G=255, B=0) → ED words 0x0000FF00 (G=255 tree density;
    // not a grass colour).
    write_file(
        &mod_root,
        &format!("regions/{region}/eco.png"),
        &rgb8_solid_png(2048, 2048, [0, 255, 0]),
    );
    mod_root
}

/// One legacy `region.toon` mod under `root/mods/<mod_dir>/`.
/// One valid Schema 4 mod with a 32 km region and three mixed-size cities (`a-small` 2 km,
/// `b-medium` 4 km, `c-large` 8 km), no routes: the declaration pass still resizes the 128-side
/// synthesized site-0 state to the site-0 profile side.
fn write_schema4_mixed_mod(root: &Path, mod_dir: &str, region: &str) -> PathBuf {
    let mod_root = root.join("mods").join(mod_dir);
    write_file(
        &mod_root,
        "mod.toml",
        format!(
            "schemaVersion = 4\ncontract = \"simoder.region\"\n\n[[regions]]\nname = \"{region}\"\n"
        )
        .as_bytes(),
    );
    write_file(
        &mod_root,
        &format!("regions/{region}/region.toml"),
        format!(
            "name = \"{region}\"\nlevelNameKey = \"region.{region}.name\"\n\
             levelDescriptionKey = \"region.{region}.description\"\nicon = \"images/icon.png\"\n\
             widthMeters = 32768\nheightMeters = 32768\n\n[map]\n\n\
             [[map.cities]]\ncity = \"a-small\"\nxMeters = -12000.0\nyMeters = 0.0\n\n\
             [[map.cities]]\ncity = \"b-medium\"\nxMeters = 0.0\nyMeters = 0.0\n\n\
             [[map.cities]]\ncity = \"c-large\"\nxMeters = 12000.0\nyMeters = 0.0\n\n\
             [imageSlots]\n\"ui.thumb\" = \"images/thumb.png\"\n\"ui.isometricMap\" = \"images/map.png\"\n"
        )
        .as_bytes(),
    );
    let png = tiny_png();
    for image in [
        "images/icon.png",
        "images/thumb.png",
        "images/map.png",
        "images/city.png",
    ] {
        write_file(&mod_root, image, &png);
    }
    write_file(
        &mod_root,
        &format!("regions/{region}/terrain.png"),
        &grayscale16_zeros(4096, 4096),
    );
    write_file(
        &mod_root,
        &format!("regions/{region}/eco.png"),
        &rgb8_solid_png(2048, 2048, [0, 255, 0]),
    );
    write_file(
        &mod_root,
        &format!("regions/{region}/routes.toml"),
        "[[roads]]\nid = \"spine\"\nclass = \"highway\"\n\
         points = [[-16384.0, 0.0], [-12000.0, 0.0], [0.0, 0.0], [12000.0, 0.0], [16384.0, 0.0]]\n\n\
         [[portals]]\ncity = \"a-small\"\nxMeters = -12000.0\nyMeters = 0.0\n\n\
         [[portals]]\ncity = \"b-medium\"\nxMeters = 0.0\nyMeters = 0.0\n\n\
         [[portals]]\ncity = \"c-large\"\nxMeters = 12000.0\nyMeters = 0.0\n"
            .as_bytes(),
    );
    for (city, side) in [("a-small", 2048), ("b-medium", 4096), ("c-large", 8192)] {
        write_file(
            &mod_root,
            &format!("regions/{region}/cities/{city}/city.toml"),
            format!(
                "name = \"{city}\"\nnameKey = \"city.{city}.name\"\n\
                 descriptionKey = \"city.{city}.description\"\nicon = \"images/city.png\"\n\
                 widthMeters = {side}\nheightMeters = {side}\nrasterWidth = 1024\nrasterHeight = 1024\n\
                 deposits = []\n"
            )
            .as_bytes(),
        );
    }
    mod_root
}

fn write_legacy_mod(
    root: &Path,
    mod_dir: &str,
    region: &str,
    slot: u32,
    environment: u64,
) -> PathBuf {
    let mod_root = root.join("mods").join(mod_dir);
    write_file(
        &mod_root,
        "region.toon",
        format!(
            "region:\n  id: {region}\n  city[1]{{box,environment,sideMeters}}:\n    \
             box-a,{environment},4096\npreferredSlot: {slot}\n"
        )
        .as_bytes(),
    );
    mod_root
}

fn run(
    mods: &[EnrolledModDirectory],
    state_dir: &Path,
    registry: &RegionEnvironmentRegistry,
    logs: &DiagnosticLogPipeline,
) -> RegionDeclarationReport {
    // Schema 4 synthesis extracts its state templates and region props from configured game data.
    common::ensure_game_data();
    load_and_apply_region_declarations(mods, state_dir, registry, logs, 1_000)
}

fn log_lines(logs: &DiagnosticLogPipeline) -> Vec<String> {
    logs.drain_batch(1_000, DeveloperConsoleConfig::default())
        .file_records
        .into_iter()
        .map(|record| {
            format!(
                "[{}] [{}] [{}] {}",
                record.source_type.as_str(),
                record.source_name,
                record.level.as_str(),
                record.message
            )
        })
        .collect()
}

fn read(path: &Path) -> Option<Vec<u8>> {
    fs::read(path).ok()
}

/// Packed bytes of one EcoGame state resource carried by a declaration's state overlay.
fn overlay_state(
    overlay: &simoder_d3d9::resource_bridge::region_bootstrap::RegionBootstrapOverlay,
    resource: simoder_core::Tgi,
) -> Vec<u8> {
    let memory = MemoryPackage::parse(overlay.overlay_bytes()).expect("overlay parses");
    let entry = memory
        .entry(simoder_formats::ResourceId {
            type_id: resource.type_id,
            group: resource.group,
            instance: resource.instance,
        })
        .unwrap_or_else(|| panic!("overlay state resource {resource}"));
    memory
        .read_raw(entry)
        .expect("overlay state payload")
        .to_vec()
}

fn cache_dir(mods_root: &Path, mod_dir: &str) -> Option<PathBuf> {
    let mod_cache = mods_root.join("cache").join("regions").join(mod_dir);
    let entry = fs::read_dir(&mod_cache).ok()?.next()?.ok()?;
    Some(entry.path())
}

/// Every derived-cache directory currently present for `mod_dir`, sorted by path.
fn schema4_cache_dirs(mods_root: &Path, mod_dir: &str) -> Vec<PathBuf> {
    let mod_cache = mods_root.join("cache").join("regions").join(mod_dir);
    let mut dirs: Vec<PathBuf> = fs::read_dir(mod_cache)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok().map(|entry| entry.path()))
                .collect()
        })
        .unwrap_or_default();
    dirs.sort();
    dirs
}

// --- tests -------------------------------------------------------------------------------------

#[test]
fn a_schema4_mod_is_applied_synthesized_cached_and_persisted() {
    let root = tempfile::tempdir().expect("temp dir");
    let state_dir = root.path().join("simoder");
    let mod_root = write_schema4_mod(root.path(), "mod.schema4", "superflat", "c1");
    let mods = [EnrolledModDirectory::new("mod.schema4", &mod_root)];
    let registry = RegionEnvironmentRegistry::new();
    let logs = DiagnosticLogPipeline::new();
    let report = run(&mods, &state_dir, &registry, &logs);

    // Applied through the existing registry/slot path with the allocated identities.
    assert_eq!(report.applied().len(), 1, "one applied schema-4 region");
    let applied = &report.applied()[0];
    assert_eq!(applied.mod_id, "mod.schema4");
    assert_eq!(applied.region.region_id(), "superflat");
    assert_eq!(
        applied.region.slot(),
        SUPERFLAT_SLOT,
        "allocated region-list slot"
    );
    assert_eq!(applied.region.cities().len(), 1);
    let city = &applied.region.cities()[0];
    assert_eq!(city.box_id(), "c1");
    assert_eq!(city.environment(), u64::from(SUPERFLAT_ENVIRONMENT));
    let profile = city.profile();
    assert_eq!(profile.side_meters(), 8192);
    assert_eq!(profile.eco_side(), 512);
    assert_eq!(profile.f0_side(), 1024);
    assert_eq!(profile.physics_face(), 1024);
    assert_eq!(profile.control_rt_side(), 4096);
    assert_eq!(
        registry
            .get_profile(u64::from(SUPERFLAT_ENVIRONMENT))
            .map(|p| p.side_meters()),
        Some(8192)
    );
    assert_eq!(registry.owner_profiles("mod.schema4").len(), 1);
    // Fresh-city template fallback: template display name = region name, city site = allocated
    // city uid, city environment = allocated environment; region alias = the region's derived
    // environment (fnv1_lower(region_numeric_id), 0x99305B2D for superflat) mapped to the city
    // profile — the same group its F0/ED tiles and region props use.
    let region_group = RetailTemplate::for_region("superflat").region_group();
    assert_eq!(region_group, 0x9930_5B2D);
    let templates = report.declared_templates();
    assert_eq!(templates.len(), 1, "one schema-4 template row");
    assert_eq!(
        templates.single_environment("superflat"),
        DeclaredEnvironment::Resolved(SUPERFLAT_ENVIRONMENT),
        "single-city template resolves from its name alone"
    );
    assert_eq!(
        templates.resolve("superflat", Some(SUPERFLAT_UID)),
        DeclaredEnvironment::Resolved(SUPERFLAT_ENVIRONMENT),
        "city site id == allocated city uid"
    );
    assert_eq!(
        templates.resolve("superflat", Some(99)),
        DeclaredEnvironment::UnknownSite
    );
    assert_eq!(
        templates.resolve("RetailCapeTrinity", None),
        DeclaredEnvironment::UnknownTemplate
    );
    assert_eq!(
        registry
            .state_environment_owner(region_group)
            .map(|(environment, profile)| (environment, profile.side_meters())),
        Some((u64::from(SUPERFLAT_ENVIRONMENT), 8192)),
        "region alias resolves to the schema-4 city profile"
    );
    assert!(
        registry
            .registered_environment_ids()
            .contains(&u64::from(region_group)),
        "registered environments include the region alias"
    );
    assert!(
        !registry.registered_environment_ids().contains(&u64::from(
            resource_tgi("prop.resource.region_environment").group,
        )),
        "the fixed shared donor group is not registered by a single Schema 4 region"
    );
    assert_eq!(report.rejected_declarations(), 0);
    assert!(report.slot_map_written());
    assert!(!report.slot_map_unreadable());

    // Slot sidecar + allocation-state pins persisted (region slots stay in the sidecar).
    assert_eq!(
        fs::read_to_string(state_dir.join(SIDECAR)).expect("sidecar"),
        format!("superflat,{SUPERFLAT_SLOT}\n")
    );
    let pins = load_allocation_state(&state_dir.join(ALLOCATION_STATE_FILE_NAME))
        .expect("pins read")
        .expect("pins present");
    assert!(
        pins.region_slots.is_empty(),
        "region slots stay with the sidecar"
    );
    assert_eq!(
        pins.environments.get("superflat/c1"),
        Some(&SUPERFLAT_ENVIRONMENT)
    );
    assert_eq!(
        pins.city_uids.get("superflat/c1"),
        Some(&SUPERFLAT_UID),
        "city uid follows from the names"
    );
    assert_eq!(pins.box_slots.get("superflat/c1"), Some(&SUPERFLAT_UID));

    // Derived cache: receipt-only manifest under the planned directory; no DBPF package is
    // persisted. The derived package bytes are carried in memory by the declared record.
    let cache = cache_dir(&root.path().join("mods"), "mod.schema4").expect("cache dir");
    let manifest_path = cache.join("manifest.json");
    assert!(
        !cache.join("region.package").exists(),
        "the derived cache holds no .package file"
    );
    assert_eq!(
        fs::read_dir(&cache).expect("cache dir").count(),
        1,
        "the derived cache holds only manifest.json"
    );
    assert_eq!(report.declared_packages().len(), 1);
    let declared = &report.declared_packages()[0];
    let package_bytes = match &declared.source {
        DeclaredRegionPackageSource::Memory(bytes) => bytes.clone(),
        other => panic!("schema4 must mount in-memory derived package bytes, got {other:?}"),
    };
    let parsed = simoder_formats::MemoryPackage::parse(&package_bytes).expect("package parses");
    assert!(!parsed.entries().is_empty(), "cached package has entries");
    let manifest_json: serde_json::Value =
        serde_json::from_slice(&read(&manifest_path).expect("receipt")).expect("receipt json");
    assert_eq!(manifest_json["schema"], "simoder.region-cache.v4");
    assert!(
        manifest_json["state_digest"]
            .as_str()
            .is_some_and(|digest| digest.len() == 64),
        "manifest pins the overlay-delivered state bundle"
    );
    let digest = manifest_json["package_digest"].as_str().expect("digest");
    assert_eq!(digest.len(), 64);
    assert_eq!(digest, sha256_hex(&package_bytes));
    assert_eq!(
        manifest_json["package_size"].as_u64(),
        Some(package_bytes.len() as u64)
    );
    // Cache key/receipt include the allocated binding; the synthesized identity threads the
    // allocated env/uid (fresh-city saved state env == registered profile env) and
    // the region slot (its reserved internal-unit uid block; moving slots must re-synthesize).
    assert_eq!(
        manifest_json["allocation_binding"],
        "cities=c1:0x5356ff4c:0x0006ff4c;region_slot=380656"
    );
    let retail = RetailTemplate::for_region("superflat");
    let env = SUPERFLAT_ENVIRONMENT;
    let uid = SUPERFLAT_UID;
    let find = |type_id: u32, group: u32, instance: u32| {
        let entry = parsed
            .entries()
            .iter()
            .find(|resource| {
                resource.id.type_id == type_id
                    && resource.id.group == group
                    && resource.id.instance == instance
            })
            .unwrap_or_else(|| {
                panic!("missing package TGI {type_id:08X}:{group:08X}:{instance:08X}")
            });
        parsed.read(entry, 16 << 20).expect("entry reads")
    };
    // Cache/overlay split: region.package carries no 08068AED state resources; the generated
    // region and city states are mounted by the region-bootstrap overlay instead.
    assert!(
        parsed
            .entries()
            .iter()
            .all(|entry| entry.id.type_id != type_id("type.egb_state")),
        "cached region.package carries no 08068AED state entry"
    );
    let overlay = report.declared_packages()[0]
        .bootstrap_overlay
        .as_ref()
        .expect("T2: the generated states are carried by the bootstrap overlay");
    assert_eq!(
        overlay.states().len(),
        2,
        "the generated region state and city state are both mounted"
    );
    assert!(
        overlay.states().iter().all(|state| state.delivery
            == simoder_d3d9::resource_bridge::region_bootstrap::StateDelivery::Generated),
        "both T2 overlay entries are generated states"
    );
    // City state (EGB) header env = allocated env = the registered city profile env, not the
    // shipped donor constant 0xE11F2425.
    let city_state = retail.city_state();
    let egb = overlay_state(overlay, city_state);
    let egb_raw = gunzip_state(&egb).expect("gunzip city state");
    let (header, city_maps, _) = decode_state_prefix(&egb_raw).expect("state header");
    assert_eq!(
        u64::from(header.environment),
        city.environment(),
        "fresh-city saved state env matches the registered profile env"
    );
    assert_eq!(header.environment, env);
    assert_ne!(
        header.environment,
        simoder_mods::schema4::CITY_STATE_ENVIRONMENT
    );
    // Terrain EcoMap layer 0x6F9F6AB3 carries the city's region-terrain crop; this fixture's 4096²
    // region terrain.png is all zero, so the layer is zero rather than the flat 5695 stock default.
    let terrain_layer = city_maps
        .iter()
        .find(|map| map.id == 0x6F9F_6AB3)
        .expect("terrain EcoMap layer 0x6F9F6AB3");
    assert_eq!(terrain_layer.side, 512);
    assert!(terrain_layer.values.iter().all(|value| *value == 0));
    // City F0 TGI group and city environment prop (`494F8678`) group = allocated env.
    let _city_f0 = find(type_id("type.raster16"), env, 0x8238_C400);
    let env_resource = resource_tgi("prop.resource.region_environment");
    let env_prop = find(env_resource.type_id, env, env_resource.instance);
    assert_eq!(env_prop, city_environment_payload(&retail, 0));
    // Binding uid, city-list uid/env and declaration map.cities[].uid = allocated identity.
    let bindings = retail.bindings();
    assert_eq!(
        find(bindings.type_id, bindings.group, bindings.instance),
        binding_payload(&retail, uid)
    );
    let city_list = retail.city_list();
    assert_eq!(
        find(city_list.type_id, city_list.group, city_list.instance),
        city_list_payload_for_cities(&retail, &[(uid, env, [0.0, 0.0])])
    );
    let declaration_tgi = retail.template_metadata();
    let declaration_bytes = find(
        declaration_tgi.type_id,
        declaration_tgi.group,
        declaration_tgi.instance,
    );
    let declaration: serde_json::Value =
        serde_json::from_slice(&declaration_bytes).expect("declaration JSON");
    assert_eq!(declaration["map"]["cities"][0]["uid"], uid.to_string());
    // Engine region-scope lookups: region F0/ED tiles and region props are keyed by the region's
    // derived environment (`fnv1_lower(region_numeric_id)`), never by the fixed donor group.
    let count = |type_id: u32, group: u32| {
        parsed
            .entries()
            .iter()
            .filter(|resource| resource.id.type_id == type_id && resource.id.group == group)
            .count()
    };
    assert_eq!(
        count(type_id("type.raster16"), region_group),
        341,
        "region F0 tiles under the derived region group"
    );
    assert_eq!(
        count(type_id("type.raster32"), region_group),
        341,
        "region ED tiles under the derived region group"
    );
    assert_eq!(
        count(type_id("type.prop"), region_group),
        16,
        "region props under the derived region group"
    );
    let donor_group = resource_tgi("prop.resource.region_environment").group;
    assert!(
        parsed
            .entries()
            .iter()
            .all(|resource| resource.id.group != donor_group)
    );
    assert_eq!(count(type_id("type.raster16"), donor_group), 0);
    // Authored eco.png (flat forest) drives the ED tiles: 341 entries under the derived region
    // group with forest words 0x0000FF00 (G=255), not the donor soil word 0x00FF00FF.
    let ed_entries: Vec<_> = parsed
        .entries()
        .iter()
        .filter(|resource| {
            resource.id.type_id == type_id("type.raster32") && resource.id.group == region_group
        })
        .collect();
    assert_eq!(
        ed_entries.len(),
        341,
        "341 ED tiles under the derived region group"
    );
    for entry in &ed_entries {
        let data = parsed.read(entry, 16 << 20).expect("ED tile reads");
        assert_eq!(data.len(), 20 + 128 * 128 * 4);
        assert_eq!(&data[..20], &ED_TILE_HEADER);
        assert!(
            data[20..]
                .as_chunks::<4>()
                .0
                .iter()
                .all(|word| u32::from_le_bytes(*word) == 0x0000_FF00),
            "forest ED word 0x0000FF00 in tile {:08X}",
            entry.id.instance
        );
    }
    // Region state header env = the derived region group (not the fixed donor group).
    let region_state = retail.region_state();
    let region_raw =
        gunzip_state(&overlay_state(overlay, region_state)).expect("gunzip region state");
    assert_eq!(
        decode_state_prefix(&region_raw)
            .expect("region header")
            .0
            .environment,
        region_group
    );
    assert_ne!(
        region_group,
        simoder_mods::schema4::REGION_STATE_ENVIRONMENT
    );

    // Declared package record carries the derived label and the in-memory package source.
    assert_eq!(declared.mod_id, "mod.schema4");
    assert_eq!(declared.region_id, "superflat");
    assert_eq!(
        declared.resource,
        format!(
            "cache/regions/mod.schema4/{}/manifest.json",
            manifest_json["cache_key"].as_str().expect("cache key")
        )
    );

    // Logs carry the machine-readable plan lines and the applied-region line.
    let lines = log_lines(&logs);
    assert!(
        lines.iter().any(
            |line| line.contains("schema4-mount mods=1 regions=1 mounted=1 failed=0")
                && line.contains("[INFO]")
        ),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|line| line.contains("[MOD] [mod.schema4] [INFO]")
                && line
                    .contains("schema4-region-mounted region=mod.schema4:superflat slot=380656")),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|line| line.contains("[MOD] [mod.schema4] [INFO]")
                && line.contains("applied schema-4 region 'superflat' on slot 380656")),
        "{lines:?}"
    );

    // Second pass with a fresh registry reuses slot/pins, rewrites nothing, and stays byte-stable.
    let sidecar_before = read(&state_dir.join(SIDECAR)).unwrap();
    let pins_before = read(&state_dir.join(ALLOCATION_STATE_FILE_NAME)).unwrap();
    let manifest_before = read(&manifest_path).unwrap();
    let package_before = package_bytes.clone();
    let second_registry = RegionEnvironmentRegistry::new();
    let second_logs = DiagnosticLogPipeline::new();
    let second = run(&mods, &state_dir, &second_registry, &second_logs);
    assert_eq!(second.applied().len(), 1);
    assert_eq!(second.applied()[0].region.slot(), SUPERFLAT_SLOT);
    assert_eq!(second.applied()[0].outcome, SlotOutcome::Existing);
    assert!(
        !second.slot_map_written(),
        "unchanged sidecar is not rewritten"
    );
    assert_eq!(read(&state_dir.join(SIDECAR)).unwrap(), sidecar_before);
    assert_eq!(
        read(&state_dir.join(ALLOCATION_STATE_FILE_NAME)).unwrap(),
        pins_before
    );
    assert_eq!(read(&manifest_path).unwrap(), manifest_before);
    match &second.declared_packages()[0].source {
        DeclaredRegionPackageSource::Memory(bytes) => assert_eq!(bytes, &package_before),
        other => panic!("second pass must mount in-memory derived bytes, got {other:?}"),
    }
    let second_lines = log_lines(&second_logs);
    assert!(
        second_lines
            .iter()
            .any(|line| line
                .contains("schema4-region-mounted region=mod.schema4:superflat slot=380656")),
        "{second_lines:?}"
    );
}

/// Regression for the boot-order race and the multi-region
/// Mixed-size multi-city region regression (Poznań shape): with a 2 km city present the regional
/// site-0 state keeps the retail 128-side layout (so the native 3D region view renders the
/// authored roads/ramps/rail from the EcoPathSet) and the region alias is shared across every city
/// profile so the shared-alias read can open the 128 state for any active city size.
#[test]
fn a_mixed_size_region_with_a_two_km_city_keeps_the_retail_site0_layout() {
    // Environments that follow from the region name and each city name.
    const SMALL: u32 = 0x5350_0000 + 650_500;
    const MEDIUM: u32 = 0x5350_0000 + 519_452;
    const LARGE: u32 = 0x5350_0000 + 367_334;
    let root = tempfile::tempdir().expect("temp dir");
    let state_dir = root.path().join("simoder");
    let mod_root = write_schema4_mixed_mod(root.path(), "mod.schema4", "poznan-shape");
    let mods = [EnrolledModDirectory::new("mod.schema4", &mod_root)];
    let registry = RegionEnvironmentRegistry::new();
    let logs = DiagnosticLogPipeline::new();
    let report = run(&mods, &state_dir, &registry, &logs);

    assert_eq!(
        report.applied().len(),
        1,
        "one applied schema-4 region: {:?}",
        log_lines(&logs)
    );
    let applied = &report.applied()[0];
    let envs: Vec<(String, u64, u32)> = applied
        .region
        .cities()
        .iter()
        .map(|city| {
            (
                city.box_id().to_string(),
                city.environment(),
                city.profile().eco_side(),
            )
        })
        .collect();
    assert_eq!(
        envs,
        vec![
            ("a-small".to_string(), u64::from(SMALL), 128),
            ("b-medium".to_string(), u64::from(MEDIUM), 256),
            ("c-large".to_string(), u64::from(LARGE), 512),
        ],
        "alphabetical city order: first city is the 2 km one, last is the 8 km one"
    );
    let region_group = RetailTemplate::for_region("poznan-shape").region_group();
    // The region alias is shared across every city profile so the shared-alias site-0 read can
    // open the retail 128 layout through the 2 km profile for a larger active city.
    assert_eq!(
        registry.state_environment_alias_profile_count(region_group),
        3,
        "all three city profiles share the region alias"
    );
    assert_eq!(
        registry.state_environment_owner(region_group),
        None,
        "the shared region alias does not resolve to a single owning profile"
    );
    assert!(registry.state_environment_is_shared_alias(region_group));
    for environment in [SMALL, MEDIUM, LARGE] {
        assert_eq!(
            registry
                .state_environment_owner(environment)
                .map(|(owner, _)| owner),
            Some(u64::from(environment)),
            "city environment {environment:#X} keeps its own profile; the alias is additive"
        );
    }
    let templates = report.declared_templates();
    assert_eq!(
        templates.resolve("poznan-shape", Some(650_500)),
        DeclaredEnvironment::Resolved(SMALL),
        "fresh-city template still resolves each city site"
    );

    let declared = &report.declared_packages()[0];
    let overlay = declared
        .bootstrap_overlay
        .as_ref()
        .expect("generated states are carried by the bootstrap overlay");
    assert_eq!(
        overlay.states().len(),
        4,
        "one region state + three city states"
    );
    let retail = RetailTemplate::for_region("poznan-shape");
    let region_state = overlay
        .states()
        .iter()
        .find(|state| state.resource == retail.region_state())
        .expect("regional site-0 state in the overlay");
    assert_eq!(
        (
            region_state.environment,
            region_state.source_side,
            region_state.target_side
        ),
        (region_group, Some(128), 128),
        "the site-0 state keeps the retail 128 region layout instead of upscaling to 512"
    );
    let region_raw = gunzip_state(&overlay_state(overlay, retail.region_state()))
        .expect("gunzip regional site-0 state");
    let (header, maps, tail) = decode_state_prefix(&region_raw).expect("region state header");
    assert_eq!(header.environment, region_group);
    assert!(
        maps.iter().all(|map| map.side == 128),
        "every region map stays at the retail 128 region layout side"
    );
    // The authored route network makes the synthesized site-0 state carry its region unit table
    // (three plot anchors, six plot auxiliaries and two markers for each of the three city pairs, no
    // Great Works) and EcoPathSet; the 128 -> 512 resize must preserve both verbatim.
    let (units, consumed) =
        simoder_mods::schema4::SparseUnitTable::parse_prefix(&region_raw[tail..])
            .expect("region unit table");
    assert_eq!(
        units.table.units.len(),
        15,
        "three plot anchors + six plot auxiliaries + six pair markers survive the resize"
    );
    assert_eq!(
        units
            .table
            .units
            .iter()
            .filter(|unit| unit.id == SHARED_PLOT_ANCHOR_ID)
            .count(),
        3,
        "one plot anchor per city"
    );
    assert_eq!(
        units
            .table
            .units
            .iter()
            .filter(|unit| unit.id == SOUTH_PLOT_AUX_ID || unit.id == NORTH_PLOT_AUX_ID)
            .count(),
        6,
        "two plot auxiliaries per city"
    );
    assert!(
        region_raw.len() > tail + consumed,
        "the regional EcoPathSet tail survives the resize"
    );
    let lines = log_lines(&logs);
    assert!(
        !lines
            .iter()
            .any(|line| line.contains("region-bootstrap") && line.contains("side=128->512")),
        "the 128-side site-0 state is not upscaled to the 8 km profile: {lines:?}"
    );
}

/// collision fix: every Schema-4 region profile and its **own** region environment must be
/// registered before any `region-bootstrap` overlay is prepared. Each region now provisions a
/// distinct region environment (superflat `0x99305B2D`, mixedsizes `0x18B2C5DA`), so neither
/// alias is shared and each region's 128-side site-0 state receives its own profile-side upscale
/// (128 -> 512 for the 8 km profile, 128 -> 256 for the 4 km profile).
#[test]
fn schema4_batch_registers_every_region_before_preparing_bootstrap_overlays() {
    let root = tempfile::tempdir().expect("temp dir");
    let state_dir = root.path().join("simoder");
    let superflat = write_schema4_mod_sized(
        root.path(),
        "simoder.schema4-superflat",
        "superflat",
        "superflat-city",
        8192,
    );
    let mixed = write_schema4_mod_sized(
        root.path(),
        "simoder.schema4-mixedsizes",
        "mixedsizes",
        "mid-c",
        4096,
    );
    let mods = [
        EnrolledModDirectory::new("simoder.schema4-superflat", &superflat),
        EnrolledModDirectory::new("simoder.schema4-mixedsizes", &mixed),
    ];
    let registry = RegionEnvironmentRegistry::new();
    let logs = DiagnosticLogPipeline::new();
    let report = run(&mods, &state_dir, &registry, &logs);
    let lines = log_lines(&logs);

    assert_eq!(report.applied().len(), 2, "{lines:?}");
    let superflat_env = RetailTemplate::for_region("superflat").region_group();
    let mixed_env = RetailTemplate::for_region("mixedsizes").region_group();
    assert_eq!(superflat_env, 0x9930_5B2D);
    assert_eq!(mixed_env, 0x18B2_C5DA);
    assert_ne!(superflat_env, mixed_env);
    assert_ne!(superflat_env, REGION_STATE_ENVIRONMENT);
    assert_ne!(mixed_env, REGION_STATE_ENVIRONMENT);
    for alias in [superflat_env, mixed_env] {
        assert_eq!(
            registry.state_environment_alias_profile_count(alias),
            1,
            "each Schema-4 region owns its own environment alias: {lines:?}"
        );
        assert!(
            !registry.state_environment_is_shared_alias(alias),
            "a per-region environment is never shared: {lines:?}"
        );
    }
    assert_eq!(
        registry.state_environment_alias_profile_count(REGION_STATE_ENVIRONMENT),
        0,
        "no Schema-4 region provisions the fixed donor group: {lines:?}"
    );
    let packages = report.declared_packages();
    assert_eq!(packages.len(), 2, "{lines:?}");
    for (package, expected_env, expected_target, city_source_side) in [
        (&packages[0], superflat_env, 512, Some(512)),
        // The 4 km city state is synthesized (not authored/opaque), so its source side is
        // readable as 256 and equals the 4 km target side.
        (&packages[1], mixed_env, 256, Some(256)),
    ] {
        let overlay = package.bootstrap_overlay.as_ref().unwrap_or_else(|| {
            panic!(
                "region {} receives its generated-state overlay: {lines:?}",
                package.region_id
            )
        });
        let states = overlay.states();
        assert_eq!(
            states.len(),
            2,
            "the generated regional and city states are both mounted"
        );
        let region_state = states
            .iter()
            .find(|state| state.resource.instance == RETAIL_REGION_STATE_INSTANCE)
            .expect("generated regional state");
        assert_eq!(region_state.environment, expected_env);
        assert_eq!(region_state.source_side, Some(128));
        assert_eq!(region_state.target_side, expected_target);
        let city_state = states
            .iter()
            .find(|state| state.resource.instance != RETAIL_REGION_STATE_INSTANCE)
            .expect("generated city state");
        assert_eq!(city_state.source_side, city_source_side);
        assert_eq!(city_state.target_side, expected_target);
        assert!(
            states.iter().all(|state| state.delivery
                == simoder_d3d9::resource_bridge::region_bootstrap::StateDelivery::Generated),
            "T2: every overlay entry is a generated state"
        );
    }
    assert_eq!(
        lines
            .iter()
            .filter(|line| line.contains("prepares a region-bootstrap overlay"))
            .count(),
        2,
        "both regions prepare an overlay (no shared-alias suppression): {lines:?}"
    );
    assert!(
        !lines
            .iter()
            .any(|line| line.contains("keeps its package states")),
        "no region keeps the 128-side state: {lines:?}"
    );
    assert_eq!(
        registry
            .get_profile(0x5350_0000 + 176_069)
            .map(|profile| profile.side_meters()),
        Some(8192),
        "the 8 km SuperFlat profile is registered"
    );
    let mixed_environment = registry
        .registered_environment_ids()
        .into_iter()
        .find(|environment| {
            *environment != u64::from(REGION_STATE_ENVIRONMENT)
                && *environment != u64::from(superflat_env)
                && *environment != u64::from(mixed_env)
                && registry
                    .get_profile(*environment)
                    .is_some_and(|profile| profile.side_meters() == 4096)
        })
        .expect("the 4 km MixedSizes profile is registered");
    assert_eq!(
        registry
            .get_profile(mixed_environment)
            .map(|profile| profile.eco_side()),
        Some(256)
    );
}

#[test]
fn a_schema4_failure_logs_and_leaves_siblings_and_legacy_intact() {
    let root = tempfile::tempdir().expect("temp dir");
    let state_dir = root.path().join("simoder");
    let first = write_schema4_mod(root.path(), "mod.schema4", "superflat", "c1");
    let duplicate = write_schema4_mod(root.path(), "mod.schema4b", "superflat", "c1");
    let legacy = write_legacy_mod(root.path(), "mod.legacy", "legacy", 16, 4096);
    let broken = root.path().join("mods").join("mod.broken4");
    write_file(
        &broken,
        "mod.toml",
        b"schemaVersion = 4 # Schema 4 manifest with broken syntax below\n[[regions]\nname = \"x\"\n",
    );
    let mods = [
        EnrolledModDirectory::new("mod.schema4", &first),
        EnrolledModDirectory::new("mod.schema4b", &duplicate),
        EnrolledModDirectory::new("mod.legacy", &legacy),
        EnrolledModDirectory::new("mod.broken4", &broken),
    ];
    let registry = RegionEnvironmentRegistry::new();
    let logs = DiagnosticLogPipeline::new();
    let report = run(&mods, &state_dir, &registry, &logs);

    // Legacy region + first schema-4 region apply; the duplicate and the broken manifest do not.
    let applied_ids: Vec<&str> = report
        .applied()
        .iter()
        .map(|applied| applied.region.region_id())
        .collect();
    assert_eq!(applied_ids, ["legacy", "superflat"]);
    assert_eq!(report.skipped_duplicate_regions(), 1);
    assert_eq!(
        report.rejected_declarations(),
        1,
        "broken schema-4 manifest"
    );
    assert_eq!(report.skipped_colliding_environments(), 0);
    assert_eq!(report.declared_packages().len(), 1);

    // Legacy keeps its preferred slot; the schema-4 region takes the one that follows from its name.
    let sidecar = fs::read_to_string(state_dir.join(SIDECAR)).expect("sidecar");
    assert_eq!(sidecar, format!("legacy,16\nsuperflat,{SUPERFLAT_SLOT}\n"));
    let pins = load_allocation_state(&state_dir.join(ALLOCATION_STATE_FILE_NAME))
        .expect("pins")
        .expect("present");
    assert_eq!(
        pins.environments.len(),
        1,
        "only the applied schema-4 region is pinned"
    );
    assert_eq!(
        pins.environments.get("superflat/c1"),
        Some(&SUPERFLAT_ENVIRONMENT)
    );
    assert!(
        registry.get_profile(4096).is_some(),
        "legacy profile registered"
    );
    assert!(
        registry
            .get_profile(u64::from(SUPERFLAT_ENVIRONMENT))
            .is_some(),
        "schema4 profile registered"
    );

    let lines = log_lines(&logs);
    assert!(
        lines
            .iter()
            .any(|line| line.contains("schema4-conflict rule=region-name")
                && line.contains("winner=mod.schema4:superflat")
                && line.contains("loser=mod.schema4b:superflat")),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|line| line.contains("[MOD] [mod.schema4b] [WARN]")
                && line.contains(
                    "schema4-region-failed region=mod.schema4b:superflat reason=allocation"
                )),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|line| line.contains("[MOD] [mod.broken4] [WARN]")
                && line.contains("schema4-mod-failed mod=mod.broken4 rule=invalid-manifest")),
        "{lines:?}"
    );
    // Nothing was cached for the duplicate or the broken mod.
    assert!(cache_dir(&root.path().join("mods"), "mod.schema4b").is_none());
    assert!(cache_dir(&root.path().join("mods"), "mod.broken4").is_none());
}

#[test]
fn an_unreadable_allocation_state_fails_closed_only_for_schema4() {
    let root = tempfile::tempdir().expect("temp dir");
    let state_dir = root.path().join("simoder");
    fs::create_dir_all(&state_dir).expect("state dir");
    let bad_pins = b"schema: [unterminated\n";
    fs::write(state_dir.join(ALLOCATION_STATE_FILE_NAME), bad_pins).expect("bad pins");
    let schema4 = write_schema4_mod(root.path(), "mod.schema4", "superflat", "c1");
    let legacy = write_legacy_mod(root.path(), "mod.legacy", "legacy", 16, 4096);
    let mods = [
        EnrolledModDirectory::new("mod.schema4", &schema4),
        EnrolledModDirectory::new("mod.legacy", &legacy),
    ];
    let registry = RegionEnvironmentRegistry::new();
    let logs = DiagnosticLogPipeline::new();
    let report = run(&mods, &state_dir, &registry, &logs);

    // Legacy still applies; schema-4 gets no assignment and logs an error.
    let applied_ids: Vec<&str> = report
        .applied()
        .iter()
        .map(|applied| applied.region.region_id())
        .collect();
    assert_eq!(applied_ids, ["legacy"]);
    assert_eq!(report.rejected_declarations(), 1);
    assert!(report.declared_packages().is_empty());
    assert_eq!(
        fs::read_to_string(state_dir.join(SIDECAR)).expect("sidecar"),
        "legacy,16\n"
    );
    assert_eq!(
        fs::read(state_dir.join(ALLOCATION_STATE_FILE_NAME)).unwrap(),
        bad_pins,
        "the unreadable pins file is never overwritten"
    );
    assert!(cache_dir(&root.path().join("mods"), "mod.schema4").is_none());
    assert!(
        registry
            .get_profile(u64::from(SUPERFLAT_ENVIRONMENT))
            .is_none()
    );
    let lines = log_lines(&logs);
    assert!(
        lines.iter().any(|line| line.contains("[ERROR]")
            && line.contains("failed reading allocation-state.toon")
            && line.contains("no schema-4 region is applied")),
        "{lines:?}"
    );
}

#[test]
fn a_legacy_region_toon_mod_still_loads_without_schema4_artifacts() {
    let root = tempfile::tempdir().expect("temp dir");
    let state_dir = root.path().join("simoder");
    let legacy = write_legacy_mod(root.path(), "mod.legacy", "legacy", 16, 4096);
    let mods = [EnrolledModDirectory::new("mod.legacy", &legacy)];
    let registry = RegionEnvironmentRegistry::new();
    let logs = DiagnosticLogPipeline::new();
    let report = run(&mods, &state_dir, &registry, &logs);
    assert_eq!(report.applied().len(), 1);
    assert_eq!(report.applied()[0].region.slot(), 16);
    assert_eq!(report.applied()[0].outcome, SlotOutcome::Preferred);
    assert_eq!(
        fs::read_to_string(state_dir.join(SIDECAR)).expect("sidecar"),
        "legacy,16\n"
    );
    assert!(!state_dir.join(ALLOCATION_STATE_FILE_NAME).exists());
    assert!(!root.path().join("mods").join("cache").exists());
    let lines = log_lines(&logs);
    assert!(
        lines
            .iter()
            .any(|line| line.contains("[MOD] [mod.legacy] [INFO]")
                && line.contains("applied region 'legacy' on slot 16")),
        "{lines:?}"
    );
    assert!(
        !lines.iter().any(|line| line.contains("schema4-")),
        "{lines:?}"
    );
}

/// Write a synthetic legacy region package carrying the `OpenSCPHalfCoast` template (same shape as
/// the `region_declarations` fixture): catalog binding, regional site-0 state (0x6BEC5DFF), city
/// site state (0xE11F2425) and `{"name":"OpenSCPHalfCoast"}` metadata.
fn write_synthetic_legacy_package(directory: &Path) {
    use simoder_formats::sc_properties::PropertyEncoding;
    use simoder_formats::{Key, Kind, PropType, Property, PropertyFile, ResourceId, Value};

    let assets = directory.join("assets");
    fs::create_dir_all(&assets).expect("asset dir");
    let state_type = type_id("type.egb_state");
    let property_type = type_id("type.prop");
    let site_zero = Key {
        type_id: state_type,
        group: 0x95F4_AEF0,
        instance: 1,
    };
    let city = Key {
        type_id: state_type,
        group: 0x95F4_AEF0,
        instance: 2,
    };
    let metadata = Key {
        type_id: property_type,
        group: 0x0BAD_0001,
        instance: 3,
    };
    let array = |hash: u32, prop_type: PropType, item_size: i32, values: Vec<Value>| Property {
        hash,
        prop_type,
        kind: Kind::Array(values),
        encoding: PropertyEncoding {
            flags: 0,
            array_item_size: Some(item_size),
        },
    };
    let properties = PropertyFile {
        values: vec![
            array(
                property_id("prop.binding.state_keys"),
                PropType::Key,
                12,
                vec![Value::Key(site_zero), Value::Key(city)],
            ),
            array(
                property_id("prop.binding.city_uids"),
                PropType::Int32,
                4,
                vec![Value::Int32(0), Value::Int32(1026)],
            ),
            Property {
                hash: property_id("prop.binding.template_metadata"),
                prop_type: PropType::Key,
                kind: Kind::Scalar(Value::Key(metadata)),
                encoding: PropertyEncoding::default(),
            },
        ],
        claimed_count: 3,
    }
    .encode_canonical()
    .expect("properties encode");
    let state = |environment: u32| {
        let mut payload = Vec::new();
        payload.extend_from_slice(&17_u32.to_be_bytes());
        payload.extend_from_slice(&0x622B_9CD7_u32.to_be_bytes());
        payload.extend_from_slice(&0x0F57_16BC_u32.to_be_bytes());
        payload.extend_from_slice(&0_u32.to_be_bytes());
        payload.extend_from_slice(&environment.to_be_bytes());
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(&payload).expect("state");
        encoder.finish().expect("state finish")
    };
    let resource = |key: Key| ResourceId {
        type_id: key.type_id,
        group: key.group,
        instance: key.instance,
    };
    let entries = vec![
        (
            ResourceId {
                type_id: property_type,
                group: 0x95F4_AEF0,
                instance: 0x10,
            },
            properties,
        ),
        (resource(site_zero), state(0x6BEC_5DFF)),
        (resource(city), state(0xE11F_2425)),
        (
            resource(metadata),
            br#"{"name":"OpenSCPHalfCoast"}"#.to_vec(),
        ),
    ];
    let bytes = simoder_formats::build_resource_overlay(&entries).expect("package builds");
    fs::write(assets.join("region.package"), bytes).expect("package write");
}

#[test]
fn a_schema4_template_name_already_declared_by_legacy_keeps_the_first_mod() {
    let root = tempfile::tempdir().expect("temp dir");
    let state_dir = root.path().join("simoder");
    // Legacy mod declares template "OpenSCPHalfCoast" (city site 1026 -> 0xE11F2425) first.
    let legacy_root = root.path().join("mods").join("simoder.legacy");
    write_synthetic_legacy_package(&legacy_root);
    write_file(
        &legacy_root,
        "region.toon",
        b"region:\n  id: legacy\n  resources[1]: assets/region.package\n  city[1]{box,environment,sideMeters}:\n    legacy-city,3776914469,8192\npreferredSlot: 16\n",
    );
    // Schema 4 region named "OpenSCPHalfCoast": its template display name (region-name policy)
    // collides with the legacy template name; first-wins keeps the legacy rows.
    let schema_root = write_schema4_mod(root.path(), "mod.schema4", "OpenSCPHalfCoast", "c1");
    let mods = [
        EnrolledModDirectory::new("simoder.legacy", &legacy_root),
        EnrolledModDirectory::new("mod.schema4", &schema_root),
    ];
    let registry = RegionEnvironmentRegistry::new();
    let logs = DiagnosticLogPipeline::new();
    let report = run(&mods, &state_dir, &registry, &logs);
    let lines = log_lines(&logs);

    assert_eq!(
        report.applied().len(),
        2,
        "both regions still apply: {lines:?}"
    );
    let templates = report.declared_templates();
    assert_eq!(templates.len(), 1, "{lines:?}");
    assert_eq!(
        templates.resolve("OpenSCPHalfCoast", Some(1026)),
        DeclaredEnvironment::Resolved(0xE11F_2425),
        "the legacy declaration keeps the template name and its rows: {lines:?}"
    );
    assert_eq!(
        templates.resolve("OpenSCPHalfCoast", Some(814_652)),
        DeclaredEnvironment::UnknownSite,
        "the schema-4 city uid row was not adopted"
    );
    assert_eq!(
        registry
            .state_environment_owner(0x6BEC_5DFF)
            .map(|(environment, _)| environment),
        Some(0xE11F_2425),
        "the region alias stays on the first declaration's city environment"
    );
    assert!(
        lines
            .iter()
            .any(|line| line.contains("[MOD] [mod.schema4] [WARN]")
                && line.contains(
                    "region template 'OpenSCPHalfCoast' is not used for fresh-city activation"
                )
                && line.contains("already declared by mod 'simoder.legacy'")
                && line.contains("the first declaration wins")),
        "{lines:?}"
    );
}

/// Regression for the 2026-12-15 live finding: a cache written by an earlier synthesis contract
/// (old source-digest directory / stale receipt) must not block the region, while a foreign or
/// corrupt payload stays fail-closed.
#[test]
fn old_layout_and_stale_own_caches_heal_while_foreign_conflicts_stay_fail_closed() {
    let root = tempfile::tempdir().expect("temp dir");
    let state_dir = root.path().join("simoder");
    let mod_root = write_schema4_mod(root.path(), "mod.schema4", "superflat", "c1");
    let mods_root = root.path().join("mods");
    let source_digest = source_tree_digest(&mod_root).expect("source digest");

    // Cache written by the previous contract (old layout leaf = source digest, v1 receipt, stale
    // package). The new key directory must be used and this directory left untouched.
    let old_dir = mods_root
        .join("cache")
        .join("regions")
        .join("mod.schema4")
        .join(&source_digest);
    write_file(
        &old_dir,
        "manifest.json",
        br#"{"schema":"simoder.region-cache.v1","stale":true}"#,
    );
    write_file(
        &old_dir,
        "region.package",
        b"stale package from the previous contract",
    );
    let old_manifest = fs::read(old_dir.join("manifest.json")).unwrap();
    let old_package = fs::read(old_dir.join("region.package")).unwrap();

    let mods = [EnrolledModDirectory::new("mod.schema4", &mod_root)];
    let registry = RegionEnvironmentRegistry::new();
    let logs = DiagnosticLogPipeline::new();
    let report = run(&mods, &state_dir, &registry, &logs);
    assert_eq!(
        report.applied().len(),
        1,
        "an old-layout cache does not block the region: {:?}",
        report.failures()
    );
    assert_eq!(report.rejected_declarations(), 0);
    let new_dir = schema4_cache_dirs(&mods_root, "mod.schema4")
        .into_iter()
        .find(|dir| dir.file_name().and_then(|name| name.to_str()) != Some(source_digest.as_str()))
        .expect("new cache-key directory");
    let manifest_path = new_dir.join("manifest.json");
    let expected_manifest = fs::read(&manifest_path).expect("new receipt");
    let manifest: serde_json::Value = serde_json::from_slice(&expected_manifest).unwrap();
    assert_eq!(manifest["schema"], "simoder.region-cache.v4");
    assert!(
        !new_dir.join("region.package").exists(),
        "the active cache directory holds no .package file"
    );
    assert_eq!(
        manifest["source_digest"].as_str(),
        Some(source_digest.as_str())
    );
    assert_eq!(
        fs::read(old_dir.join("manifest.json")).unwrap(),
        old_manifest
    );
    assert_eq!(
        fs::read(old_dir.join("region.package")).unwrap(),
        old_package
    );

    // A stale receipt of our own under the current key (same schema/source/key, current package)
    // is replaced cleanly and the region still applies — no manual cache delete.
    let mut stale: serde_json::Value = serde_json::from_slice(&expected_manifest).unwrap();
    stale["derived"][0]["derived_digest"] = serde_json::Value::String("f".repeat(64));
    let stale_bytes = serde_json::to_vec(&stale).unwrap();
    assert_ne!(stale_bytes, expected_manifest);
    fs::write(&manifest_path, &stale_bytes).expect("stale own receipt");
    let registry = RegionEnvironmentRegistry::new();
    let logs = DiagnosticLogPipeline::new();
    let healed = run(&mods, &state_dir, &registry, &logs);
    assert_eq!(
        healed.applied().len(),
        1,
        "a stale own receipt heals and the region applies: {:?}",
        healed.failures()
    );
    assert_eq!(healed.rejected_declarations(), 0);
    assert_eq!(
        fs::read(&manifest_path).unwrap(),
        expected_manifest,
        "the stale receipt is replaced with the expected receipt"
    );
    let healed_logs = log_lines(&logs).join("\n");
    assert!(
        !healed_logs.contains("derived-cache conflict"),
        "{healed_logs}"
    );
    assert!(!healed_logs.contains("was not applied"), "{healed_logs}");

    // A foreign receipt under the same key stays fail-closed: the region is not applied and the
    // conflicting payload is left untouched.
    let stored = || [SIDECAR, ALLOCATION_STATE_FILE_NAME].map(|name| read(&state_dir.join(name)));
    let numbers = stored();
    assert!(numbers.iter().all(Option::is_some));
    let foreign = br#"{"schema":"foreign"}"#.to_vec();
    fs::write(&manifest_path, &foreign).expect("foreign receipt");
    let registry = RegionEnvironmentRegistry::new();
    let logs = DiagnosticLogPipeline::new();
    let rejected = run(&mods, &state_dir, &registry, &logs);
    assert!(
        rejected.applied().is_empty(),
        "a foreign conflict must not apply the region"
    );
    assert_eq!(rejected.rejected_declarations(), 1);
    assert_eq!(
        fs::read(&manifest_path).unwrap(),
        foreign,
        "foreign receipt is untouched"
    );
    assert_eq!(
        stored(),
        numbers,
        "a region that can't be applied keeps its slot and pins"
    );
    let rejected_logs = log_lines(&logs).join("\n");
    assert!(
        rejected_logs.contains("derived-cache conflict"),
        "{rejected_logs}"
    );
    assert!(rejected_logs.contains("was not applied"), "{rejected_logs}");

    // Removing the foreign receipt lets the writer complete the pair again and the region applies.
    fs::remove_file(&manifest_path).expect("remove foreign receipt");
    let registry = RegionEnvironmentRegistry::new();
    let logs = DiagnosticLogPipeline::new();
    let recovered = run(&mods, &state_dir, &registry, &logs);
    assert_eq!(
        recovered.applied().len(),
        1,
        "a clean cache path applies the region: {:?}",
        recovered.failures()
    );
    assert_eq!(fs::read(&manifest_path).unwrap(), expected_manifest);
}

/// Live-bug regression: the region loader must be fed schema-4 mods through the real
/// `ModManager` discovery/enrolment path (`state.toon` restore + `enabled_mod_directories()`),
/// not only through manually constructed `EnrolledModDirectory` values.
#[test]
fn manager_discovery_enrols_schema4_mods_for_the_region_loader() {
    let root = tempfile::tempdir().expect("temp dir");
    let mods_root = root.path().join("mods");
    let valid_dir = write_schema4_mod(
        root.path(),
        "simoder.schema4-superflat",
        "superflat",
        "superflat-city",
    );
    // Malformed schema-4 manifest: discovered for attribution, the loader reports invalid-manifest.
    let broken_dir = mods_root.join("simoder.schema4-broken");
    write_file(
        &broken_dir,
        "mod.toml",
        b"schemaVersion = 4\ncontract = [broken\n",
    );

    let state_path = root.path().join("simoder").join("state.toon");
    let registry_patches = std::sync::Arc::new(simoder_mods::PatchRegistry::new());
    let manager = simoder_mods::ModManager::new(&mods_root, &state_path, registry_patches);
    manager.initialize().expect("ModManager initializes");
    manager
        .set_enabled("simoder.schema4-superflat", true)
        .expect("valid schema-4 mod enables");
    manager
        .set_enabled("simoder.schema4-broken", true)
        .expect("malformed schema-4 mod is enrolled for the loader");
    let enrolled: Vec<EnrolledModDirectory> = manager
        .enabled_mod_directories()
        .into_iter()
        .map(|(id, directory)| EnrolledModDirectory::new(id, directory))
        .collect();
    assert_eq!(
        enrolled
            .iter()
            .map(|m| m.mod_id.as_str())
            .collect::<Vec<_>>(),
        vec!["simoder.schema4-superflat", "simoder.schema4-broken"]
    );

    let state_dir = root.path().join("simoder");
    fs::create_dir_all(&state_dir).expect("state dir");
    let registry = RegionEnvironmentRegistry::default();
    let logs = DiagnosticLogPipeline::new();
    let report = run(&enrolled, &state_dir, &registry, &logs);
    assert_eq!(
        report
            .applied()
            .iter()
            .map(|region| region.mod_id.as_str())
            .collect::<Vec<_>>(),
        vec!["simoder.schema4-superflat"],
        "the valid schema-4 mod mounts through the real manager path"
    );
    assert!(
        report.failures().iter().any(|failure| {
            failure.mod_id() == "simoder.schema4-broken" && failure.rule() == "invalid-manifest"
        }),
        "malformed schema-4 mod is attributed: {:?}",
        report.failures()
    );
    assert!(
        !report
            .failures()
            .iter()
            .any(|failure| failure.mod_id() == "simoder.schema4-superflat")
    );
    let logs = log_lines(&logs).join("\n");
    assert!(
        !logs.contains("Skipped mod directory"),
        "no generic discovery skip: {logs}"
    );
    let _ = valid_dir;
    let _ = broken_dir;
}

/// Regression for C-01: an unchanged UI tick must not copy or SHA-256-hash in-memory region
/// package bytes. It takes a shared runtime snapshot and compares cached per-package fingerprints;
/// only registration derives the package digest once.
#[test]
fn unchanged_region_package_tick_uses_cached_fingerprint_without_copying_or_hashing_bytes() {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use simoder_d3d9::{
        DeclaredRegionPackage, DeclaredRegionPackageSource, IntegratedSimoderRuntime,
        declared_packages_fingerprint,
    };

    let payload: Arc<[u8]> = vec![0x5A_u8; 8 * 1024 * 1024].into();
    let package = DeclaredRegionPackage::new(
        "mod.cache",
        "region",
        "cache/regions/mod.cache/region/manifest.json",
        DeclaredRegionPackageSource::Memory(Arc::clone(&payload)),
        None,
    );
    let runtime = IntegratedSimoderRuntime::new();
    runtime.set_declared_region_packages(vec![package]);
    assert_eq!(
        Arc::strong_count(&payload),
        2,
        "runtime holds the single shared package buffer"
    );

    // Two UI ticks take the same shared snapshot: no package-list or byte copy.
    let first = runtime.declared_region_packages();
    let second = runtime.declared_region_packages();
    assert!(
        Arc::ptr_eq(&first, &second),
        "snapshot is shared, not deep-cloned per tick"
    );
    assert_eq!(
        Arc::strong_count(&payload),
        2,
        "declared_region_packages cloned no package bytes"
    );

    // The sync fingerprint reads the cached per-package digest (and the process-cached icon
    // overlay digest), never the 8 MiB payload: 200 unchanged ticks stay far below one SHA-256 pass
    // over the payload, and forging the cached digest changes the result without touching bytes.
    let started = Instant::now();
    let mut fingerprint = [0_u8; 32];
    for _ in 0..200 {
        fingerprint = declared_packages_fingerprint(&first);
    }
    let elapsed = started.elapsed();
    assert_eq!(
        Arc::strong_count(&payload),
        2,
        "fingerprint calculation cloned no package bytes"
    );
    assert_eq!(fingerprint, declared_packages_fingerprint(&second));
    assert!(
        elapsed < Duration::from_secs(1),
        "200 unchanged ticks took {elapsed:?}; package bytes are being hashed per tick"
    );
    let mut forged = first[0].clone();
    forged.fingerprint[0] ^= 0xFF;
    assert_ne!(
        declared_packages_fingerprint(&[forged]),
        fingerprint,
        "the combined fingerprint is derived from the cached per-package digest"
    );
    assert_eq!(Arc::strong_count(&payload), 2);
}

// --- 128-side regional site-0 save/reload recovery ---------------------------------------------

fn push_be_word(bytes: &mut Vec<u8>, value: u32) {
    bytes.extend_from_slice(&value.to_be_bytes());
}

/// A 512-side EcoGame state with an empty unit table and an empty EcoPathSet: the shape the
/// engine's own save writes over a mixed-size region's retail 128-side regional site-0 state.
fn stale_site0_state(environment: u32, side: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    push_be_word(&mut bytes, 20); // version
    push_be_word(&mut bytes, 0x622B_9CD7); // game id
    push_be_word(&mut bytes, 0x1123_389E); // scripts v20
    push_be_word(&mut bytes, 0); // addons
    push_be_word(&mut bytes, environment);
    for anchor in [1, 0xFD8D_1022, 0x0F57_16BC] {
        push_be_word(&mut bytes, anchor);
    }
    push_be_word(&mut bytes, 0); // ticks
    push_be_word(&mut bytes, 0); // next UID
    push_be_word(&mut bytes, 1); // map count
    push_be_word(&mut bytes, 4); // map version
    push_be_word(&mut bytes, 0xD779_C976);
    push_be_word(&mut bytes, side * side);
    for _ in 0..side * side {
        push_be_word(&mut bytes, 0);
    }
    bytes.extend_from_slice(&0u64.to_be_bytes()); // map checksum (all cells zero)
    push_be_word(&mut bytes, 0); // unit count
    push_be_word(&mut bytes, 0); // max slots
    push_be_word(&mut bytes, 13); // unit table version
    push_be_word(&mut bytes, 6); // path-set version, empty slot tables, no groups
    for _ in 0..11 {
        push_be_word(&mut bytes, 0);
    }
    bytes
}

fn gzip_bytes(raw: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(raw).expect("gzip");
    encoder.finish().expect("gzip finish")
}

/// Save/reload round trip for the 128-side regional site-0 layout: a fresh mixed-size region keeps
/// its generated 128-side state across the engine's first save, which rewrites the region state at
/// the 8 km profile with no units and no paths. The repair pass restores the generated 128-side
/// state before the next load, so the shared-alias read still opens it through the 2 km profile;
/// a 512-side save that still carries transport is kept untouched instead.
#[test]
fn a_stale_512_side_site0_rewrite_is_restored_from_the_generated_128_side_state() {
    use std::time::{Duration, SystemTime};

    use simoder_d3d9::region_engine::SharedAliasSiteLayout;
    use simoder_d3d9::region_engine::repair_stale_region_site0_states;
    use simoder_d3d9::region_engine::save_environments::{
        AliasStateSource, alias_state_layout_for_alias_sharing,
    };
    use simoder_formats::region_city_state::{resize_state_maps, state_map_sides, state_transport};

    let root = tempfile::tempdir().expect("temp dir");
    let state_dir = root.path().join("simoder");
    let mod_root = write_schema4_mixed_mod(root.path(), "mod.schema4", "poznan-shape");
    let mods = [EnrolledModDirectory::new("mod.schema4", &mod_root)];
    let registry = RegionEnvironmentRegistry::new();
    let logs = DiagnosticLogPipeline::new();
    let report = run(&mods, &state_dir, &registry, &logs);
    assert_eq!(report.applied().len(), 1, "one applied mixed-size region");

    let retail = RetailTemplate::for_region("poznan-shape");
    let alias = retail.region_group();
    let overlay = report.declared_packages()[0]
        .bootstrap_overlay
        .as_ref()
        .expect("generated states are carried by the bootstrap overlay");
    let generated_packed = overlay_state(overlay, retail.region_state());
    let generated_raw = gunzip_state(&generated_packed).expect("generated state gunzips");
    // The generated regional state is the retail 128-side layout and carries the transport.
    let generated_transport = state_transport(&generated_raw).expect("generated transport");
    let generated_sides = state_map_sides(&generated_raw).expect("generated sides");
    assert!(
        generated_sides.iter().all(|&side| side == 128),
        "the generated regional state keeps the retail 128-side layout: {generated_sides:?}"
    );
    assert_eq!(
        generated_transport.units, 15,
        "three plot anchors + six plot auxiliaries + six pair markers"
    );
    assert!(
        generated_transport.paths > 0,
        "the generated regional state carries the authored EcoPathSet"
    );

    // The save the engine reads/writes is <save_root>/<region>/0/state_file_*.egb.
    let save_root = root.path().join("save");
    let site = save_root.join("115").join("0");
    fs::create_dir_all(&site).expect("site-0 save dir");
    let name = "state_file_87_1798155347945.egb";
    let path = site.join(name);

    // Fresh region: the create flow copies the generated 128-side state into the save directory.
    fs::write(&path, &generated_packed).expect("fresh site-0 save");
    // A later "now" keeps the resolution on the active region instead of the 15 s fresh window.
    let later = SystemTime::now() + Duration::from_secs(3600);
    let fresh =
        alias_state_layout_for_alias_sharing(Some(&save_root), alias, Some(115), true, later);
    assert_eq!(fresh.observed_side, Some(128));
    assert_eq!(fresh.source, AliasStateSource::ActiveRegionState);

    // Engine save under the active 8 km city: the region state is rewritten at 512 with no units
    // and no paths. Decoded from the real PO region 115 rewrite (`units=0, paths=0, 36 x 512`).
    let stale = gzip_bytes(&stale_site0_state(alias, 512));
    fs::write(&path, &stale).expect("engine 512-side rewrite");
    let broken =
        alias_state_layout_for_alias_sharing(Some(&save_root), alias, Some(115), true, later);
    assert_eq!(
        broken.observed_side,
        Some(512),
        "the engine rewrite is a 512-side state"
    );
    let broken_raw = gunzip_state(&stale).expect("stale gunzips");
    assert!(
        state_transport(&broken_raw)
            .expect("stale transport")
            .is_empty(),
        "the rewrite lost its units and paths"
    );

    // Startup repair (what `apply_region_declarations` runs after the declaration pass): only the
    // stale transport-less rewrite is replaced with the generated 128-side state.
    let repair = repair_stale_region_site0_states(Some(&save_root), report.declared_packages());
    assert_eq!(repair.issues, Vec::new(), "no repair issue");
    assert_eq!(repair.repaired.len(), 1, "one stale site-0 state restored");
    assert_eq!(repair.repaired[0].region, 115);
    assert_eq!(repair.repaired[0].environment, alias);
    assert_eq!(repair.repaired[0].state_file, name);
    let backup_file = repair.repaired[0].backup_file.clone();
    assert_eq!(
        fs::read(site.join(&backup_file)).expect("stale backup"),
        stale,
        "the replaced stale bytes are kept as a backup"
    );
    assert_eq!(
        fs::read(&path).expect("repaired site-0 save"),
        generated_packed,
        "the generated 128-side state replaces the stale rewrite"
    );
    let repaired =
        alias_state_layout_for_alias_sharing(Some(&save_root), alias, Some(115), true, later);
    assert_eq!(
        repaired.observed_side,
        Some(128),
        "the next load resolves the retail 128-side layout again"
    );
    let restored_raw = gunzip_state(&fs::read(&path).expect("restored state")).expect("gunzip");
    assert_eq!(
        state_transport(&restored_raw).expect("restored transport"),
        generated_transport,
        "transport survives the save/repair/reload round trip"
    );

    // Reload with the 8 km city active: the 128-side state opens through the shared 2 km profile,
    // exactly like a fresh 128-side region, and the next city environment restores 8 km.
    let large_environment = report.applied()[0]
        .region
        .cities()
        .iter()
        .find(|city| city.profile().eco_side() == 512)
        .expect("8 km city")
        .environment();
    assert_eq!(
        registry
            .activate_environment(large_environment)
            .map(|profile| profile.eco_side()),
        Some(512)
    );
    let layout =
        registry.prepare_shared_alias_site_state(alias, repaired.observed_side, repaired.source);
    assert_eq!(layout, SharedAliasSiteLayout::ProvisionedProfile);
    assert_eq!(
        registry.active_profile().map(|profile| profile.eco_side()),
        Some(128),
        "the site-0 read previews the 2 km profile"
    );
    assert_eq!(
        registry
            .activate_environment(large_environment)
            .map(|profile| profile.eco_side()),
        Some(512),
        "the next accepted city environment restores the 8 km profile"
    );

    // Counter-case (older 512-side mixed-region save that still carries transport, e.g. a region
    // created before this fix): a 512-side profile rewrite with the generated tail is NOT stale.
    let older_512 = gzip_bytes(&resize_state_maps(&generated_raw, 512).expect("resize to 512"));
    fs::write(&path, &older_512).expect("older 512-side save");
    let kept =
        alias_state_layout_for_alias_sharing(Some(&save_root), alias, Some(115), true, later);
    assert_eq!(kept.observed_side, Some(512));
    let second = repair_stale_region_site0_states(Some(&save_root), report.declared_packages());
    assert!(
        second.repaired.is_empty(),
        "a 512-side state that still carries transport is left alone"
    );
    assert!(second.issues.is_empty());
    assert_eq!(
        fs::read(&path).expect("older save"),
        older_512,
        "the older transport-carrying save is untouched"
    );
    let older_raw = gunzip_state(&older_512).expect("older gunzips");
    assert_eq!(
        state_transport(&older_raw).expect("older transport"),
        generated_transport
    );
    assert_eq!(state_map_sides(&older_raw).expect("older sides")[0], 512);
    // The backup from the first repair is still there and was not rewritten by the second pass.
    assert_eq!(
        fs::read(site.join(&backup_file)).expect("earlier backup"),
        stale
    );
}
