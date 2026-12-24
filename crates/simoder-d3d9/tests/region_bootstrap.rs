//! Fresh custom region bootstrap upscale.
//!
//! A custom region package authors its regional site-`0` EcoGame state at the retail `128 x 128`
//! layout while the city state already carries the profile's `eco_side` maps. The declaration pass
//! turns the region state into a profile-side overlay that the resource bridge mounts above the
//! package, so the create-region flow copies a state the custom region instance accepts.
//!
//! Every fixture here is synthetic: the EcoGame states are written by the same framing the engine
//! serializes, and the package is built by the real DBPF writer and parsed back by the real readers.
//! No retail or player bytes are involved.

use std::fs;
use std::io::{Read, Write};
use std::path::Path;

use flate2::Compression;
use flate2::write::GzEncoder;
use simoder_core::DiagnosticLogPipeline;
use simoder_core::Tgi;
use simoder_d3d9::region_engine::{
    CityDimensionProfile, EnrolledModDirectory, RegionEnvironmentRegistry,
    load_and_apply_region_declarations,
};
use simoder_d3d9::resource_bridge::region_bootstrap::{
    BootstrapIntent, STATE_RESOURCE_TYPE_ID, StateDelivery, prepare_region_bootstrap_overlay,
};
use simoder_formats::Package;
use simoder_formats::region_city_state::state_map_sides;
use simoder_formats::region_state::environment_from_state_bytes;
use simoder_mods::schema4::GeneratedState;

/// City environment the 8 km profile is registered under; the package's city state carries it.
const PROFILE_ENVIRONMENT: u32 = 0xE11F_2425;

/// Region environment the declaration provisions as the profile's alias; the region state carries
/// it and it is the state the bootstrap upscale rewrites.
const REGION_ENVIRONMENT: u32 = 0x6BEC_5DFF;

const GAME_ID: u32 = 0x622B_9CD7;
const SCRIPTS_V17: u32 = 0x0F57_16BC;
const ENVIRONMENT_ANCHOR: [u32; 3] = [1, 0xFD8D_1022, 0x0F57_16BC];
const UNIT_TABLE_VERSION: u32 = 13;
const PATH_SET_VERSION: u32 = 6;

fn push_word(bytes: &mut Vec<u8>, word: u32) {
    bytes.extend_from_slice(&word.to_be_bytes());
}

/// Header and map table of one decompressed `v17` EcoGame state with `maps` square maps of `side`.
fn state_maps(environment: u32, side: u32, maps: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    push_word(&mut bytes, 17);
    push_word(&mut bytes, GAME_ID);
    push_word(&mut bytes, SCRIPTS_V17);
    push_word(&mut bytes, 0); // no addons
    push_word(&mut bytes, environment);
    for word in ENVIRONMENT_ANCHOR {
        push_word(&mut bytes, word);
    }
    push_word(&mut bytes, 0); // ticks
    push_word(&mut bytes, 0); // next UID
    push_word(&mut bytes, 0); // empty skill-state extension
    push_word(&mut bytes, maps);
    push_word(&mut bytes, 4); // map table version
    let count = side * side;
    for map in 0..maps {
        push_word(&mut bytes, 0xD779_C976 + map);
        push_word(&mut bytes, count);
        let value = (map + 1) as i32;
        for _ in 0..count {
            bytes.extend_from_slice(&value.to_be_bytes());
        }
        bytes.extend_from_slice(&(i64::from(value) * i64::from(count)).to_be_bytes());
    }
    bytes
}

/// Append the empty path set that ends every state in this fixture.
fn empty_path_set(bytes: &mut Vec<u8>) {
    push_word(bytes, PATH_SET_VERSION);
    for _ in 0..3 {
        push_word(bytes, 0);
        push_word(bytes, 0);
    }
    push_word(bytes, 0);
    for _ in 0..2 {
        push_word(bytes, 0);
        push_word(bytes, 0);
    }
}

/// One decompressed `v17` EcoGame state with `maps` square maps of `side` and an empty
/// unit/path-set tail.
fn state(environment: u32, side: u32, maps: u32) -> Vec<u8> {
    let mut bytes = state_maps(environment, side, maps);
    // Empty unit table.
    push_word(&mut bytes, 0);
    push_word(&mut bytes, 0);
    push_word(&mut bytes, UNIT_TABLE_VERSION);
    empty_path_set(&mut bytes);
    bytes
}

/// Append a real-shaped region unit table: `units` records with `flags = 0x000e` (rotation +
/// position, 12 floats), a 22-entry non-zero bin payload, one connection and the observed control
/// block. This is the layout the saved region state carries; the earlier walker assumed an extra
/// fixed two-float prefix and rejected it.
fn append_region_units(bytes: &mut Vec<u8>, units: u32) {
    push_word(bytes, units); // unit count
    push_word(bytes, units); // max slots
    push_word(bytes, UNIT_TABLE_VERSION);
    for slot in 0..units {
        push_word(bytes, slot);
        push_word(bytes, 0xCF25_1A6B + slot); // id
        push_word(bytes, 0x534D_0011 + slot); // UID
        push_word(bytes, 0); // graphics group
        push_word(bytes, 0); // graphics state
        push_word(bytes, 0); // map X
        push_word(bytes, 0); // map Y
        bytes.extend_from_slice(&0x000Eu16.to_be_bytes());
        for value in [1.0f32, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0] {
            bytes.extend_from_slice(&value.to_bits().to_be_bytes());
        }
        for value in [-3.0f32, 3.0, -211.0] {
            bytes.extend_from_slice(&value.to_bits().to_be_bytes());
        }
        for word in [0u32, 0, u32::MAX, 0] {
            push_word(bytes, word); // observed control block
        }
        push_word(bytes, 22); // bins
        for bin in 0..22u32 {
            push_word(bytes, 0x1000_0000 + slot * 32 + bin);
            push_word(bytes, (bin as i32 - 11) as u32);
        }
        push_word(bytes, 1); // connected units
        push_word(bytes, (slot + 1) % units);
    }
}

/// One decompressed `v17` region state with 12 real-shaped units (`flags = 0x000e`).
fn state_with_region_units(environment: u32, side: u32, maps: u32) -> Vec<u8> {
    let mut bytes = state_maps(environment, side, maps);
    append_region_units(&mut bytes, 12);
    empty_path_set(&mut bytes);
    bytes
}

/// Gzip one state the way the engine serializes its state resources.
fn pack(state: &[u8]) -> Vec<u8> {
    let mut packed = Vec::new();
    let mut encoder = GzEncoder::new(&mut packed, Compression::default());
    encoder.write_all(state).expect("state gzip");
    encoder.finish().expect("state gzip finish");
    packed
}

/// A registry holding the 8 km city profile with the region group provisioned as its alias.
fn registry() -> RegionEnvironmentRegistry {
    let registry = RegionEnvironmentRegistry::new();
    let profile = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).expect("8 km profile");
    registry
        .register_profile("mod.test", u64::from(PROFILE_ENVIRONMENT), profile)
        .expect("city profile registers");
    registry
        .provision_environment_alias(
            "mod.test",
            u64::from(PROFILE_ENVIRONMENT),
            u64::from(REGION_ENVIRONMENT),
        )
        .expect("region alias provisions");
    registry
}

/// Write a synthetic package from `(tgi, payload)` entries and open it through the real reader.
fn package(entries: &[(Tgi, Vec<u8>)]) -> (tempfile::TempDir, Package) {
    let bytes = simoder_formats::build_resource_overlay(entries).expect("overlay builds");
    let directory = tempfile::tempdir().expect("temp dir");
    let path = directory.path().join("region.package");
    fs::write(&path, bytes).expect("write package");
    let package = Package::open(&path).expect("open package");
    (directory, package)
}

fn state_resource(instance: u32) -> Tgi {
    Tgi {
        type_id: STATE_RESOURCE_TYPE_ID,
        group: 0x77FA_899E,
        instance,
    }
}

/// Read one replaced resource out of the prepared overlay and decompress it.
fn replaced_state(
    overlay: &simoder_d3d9::resource_bridge::region_bootstrap::RegionBootstrapOverlay,
    resource: Tgi,
) -> Vec<u8> {
    let memory = simoder_formats::MemoryPackage::parse(overlay.overlay_bytes())
        .expect("overlay is a readable package");
    let entry = memory
        .entry(resource)
        .expect("overlay replaces the resource");
    let packed = memory.read_raw(entry).expect("overlay payload");
    let mut state = Vec::new();
    flate2::read::GzDecoder::new(packed)
        .read_to_end(&mut state)
        .expect("overlay state gzip");
    state
}

#[test]
fn a_fresh_region_state_is_upscaled_to_the_profile_side() {
    let region = state_resource(0x7439_CB9C);
    let city = state_resource(0x031B_DB87);
    let (_directory, package) = package(&[
        (region, pack(&state(REGION_ENVIRONMENT, 128, 3))),
        (city, pack(&state(PROFILE_ENVIRONMENT, 512, 3))),
    ]);
    let overlay = prepare_region_bootstrap_overlay(Some(&package), &registry(), &[], None)
        .expect("planner succeeds")
        .expect("region state is replaced");
    assert_eq!(
        overlay.states().len(),
        1,
        "only the region alias state changes"
    );
    let replaced = &overlay.states()[0];
    assert_eq!(replaced.resource, region);
    assert_eq!(replaced.environment, REGION_ENVIRONMENT);
    assert_eq!(replaced.source_side, Some(128));
    assert_eq!(replaced.target_side, 512);
    assert_eq!(replaced.maps, 3);
    assert_ne!(replaced.source_sha256, replaced.resized_sha256);
    assert!(replaced.describe().contains("side=128->512"));

    let resized = replaced_state(&overlay, region);
    assert_eq!(
        environment_from_state_bytes(&pack(&resized)),
        Ok(REGION_ENVIRONMENT),
        "the environment identity is preserved"
    );
    assert_eq!(
        state_map_sides(&resized),
        Ok(vec![512, 512, 512]),
        "every map now matches the profile's expected cell count"
    );
}

/// LMT-16: the bootstrap scans a dynamic number of state resources, not a fixed 256; the
/// packed-byte budgets remain the actual exhaustion bound.
#[test]
fn more_than_256_state_resources_are_scanned_without_a_count_cap() {
    let entries: Vec<(Tgi, Vec<u8>)> = (0..300_u32)
        .map(|index| {
            let resource = state_resource(0x7000_0000 + index);
            // A valid state with an unregistered environment is inspected and skipped, so every
            // entry exercises the scanner without needing a 300-profile registry.
            let packed = pack(&state(0xDEAD_0001, 128, 1));
            (resource, packed)
        })
        .collect();
    let (_directory, package) = package(&entries);
    let overlay = prepare_region_bootstrap_overlay(Some(&package), &registry(), &[], None)
        .expect("scanning 300 state resources succeeds");
    assert!(
        overlay.is_none(),
        "no registered environment means no overlay entry"
    );
}

#[test]
fn a_fresh_region_state_with_real_units_is_upscaled_and_keeps_its_units() {
    const ROTATION: [f32; 9] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
    const POSITION: [f32; 3] = [-3.0, 3.0, -211.0];
    let region = state_resource(0x7439_CB9C);
    let fixture = state_with_region_units(REGION_ENVIRONMENT, 128, 33);
    let reference = simoder_formats::sc_properties::region_state::read_state(&fixture)
        .expect("fixture is a real-shaped 128 region state");
    assert_eq!(reference.units.len(), 12);
    assert_eq!(reference.units[0].rotation, ROTATION);
    assert_eq!(reference.units[0].position, POSITION);

    let (_directory, package) = package(&[(region, pack(&fixture))]);
    let overlay = prepare_region_bootstrap_overlay(Some(&package), &registry(), &[], None)
        .expect("planner succeeds")
        .expect("a 128 region state with flags 0x000e units is replaced");
    assert_eq!(overlay.states().len(), 1);
    let replaced = &overlay.states()[0];
    assert_eq!(replaced.resource, region);
    assert_eq!(replaced.environment, REGION_ENVIRONMENT);
    assert_eq!(replaced.source_side, Some(128));
    assert_eq!(replaced.target_side, 512);
    assert_eq!(replaced.maps, 33);
    assert!(replaced.describe().contains("side=128->512"));

    let resized = replaced_state(&overlay, region);
    assert_eq!(state_map_sides(&resized), Ok(vec![512; 33]));
    let after = simoder_formats::sc_properties::region_state::read_state(&resized)
        .expect("resized real-shaped state reads");
    assert_eq!(after.units.len(), 12);
    assert_eq!(after.units[0].rotation, ROTATION);
    assert_eq!(after.units[0].position, POSITION);
}

#[test]
fn an_already_profile_side_state_produces_no_overlay() {
    let region = state_resource(0x7439_CB9C);
    let (_directory, package) = package(&[(region, pack(&state(REGION_ENVIRONMENT, 512, 2)))]);
    assert_eq!(
        prepare_region_bootstrap_overlay(Some(&package), &registry(), &[], None),
        Ok(None),
        "a state that already matches the profile must stay byte-identical"
    );
}

#[test]
fn a_shared_region_alias_never_upscales_to_another_regions_profile() {
    const OTHER_PROFILE_ENVIRONMENT: u32 = 0x534D_0003;
    let region = state_resource(0x7439_CB9C);
    let (_directory, package) = package(&[(region, pack(&state(REGION_ENVIRONMENT, 128, 3)))]);
    let registry = RegionEnvironmentRegistry::new();
    let superflat = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).expect("8 km profile");
    let mid_c = CityDimensionProfile::new(4096, 256, 512, 512, 2048).expect("4 km profile");
    registry
        .register_profile("mod.superflat", u64::from(PROFILE_ENVIRONMENT), superflat)
        .expect("8 km profile registers");
    registry
        .provision_environment_alias(
            "mod.superflat",
            u64::from(PROFILE_ENVIRONMENT),
            u64::from(REGION_ENVIRONMENT),
        )
        .expect("shared alias provisions for the 8 km region");
    registry
        .register_profile(
            "mod.mixedsizes",
            u64::from(OTHER_PROFILE_ENVIRONMENT),
            mid_c,
        )
        .expect("4 km profile registers");
    registry
        .provision_environment_alias(
            "mod.mixedsizes",
            u64::from(OTHER_PROFILE_ENVIRONMENT),
            u64::from(REGION_ENVIRONMENT),
        )
        .expect("shared alias provisions for the 4 km region");

    assert_eq!(
        prepare_region_bootstrap_overlay(Some(&package), &registry, &[], None),
        Ok(None),
        "a shared donor alias keeps the authored retail site-0 state instead of resizing it to another region's side"
    );
}

#[test]
fn a_vanilla_registry_never_upscales() {
    let region = state_resource(0x7439_CB9C);
    let (_directory, package) = package(&[(region, pack(&state(REGION_ENVIRONMENT, 128, 2)))]);
    assert_eq!(
        prepare_region_bootstrap_overlay(
            Some(&package),
            &RegionEnvironmentRegistry::new(),
            &[],
            None
        ),
        Ok(None),
        "no registered profile means no transform"
    );
}

#[test]
fn an_environment_without_a_profile_is_left_alone() {
    let resource = state_resource(0x0000_0001);
    let (_directory, package) = package(&[(resource, pack(&state(0x1234_5678, 128, 1)))]);
    assert_eq!(
        prepare_region_bootstrap_overlay(Some(&package), &registry(), &[], None),
        Ok(None)
    );
}

#[test]
fn a_city_state_is_never_resized() {
    let city = state_resource(0x031B_DB87);
    let (_directory, package) = package(&[(city, pack(&state(PROFILE_ENVIRONMENT, 128, 1)))]);
    assert_eq!(
        prepare_region_bootstrap_overlay(Some(&package), &registry(), &[], None),
        Ok(None),
        "the profile's own city environment is not the provisioned region alias"
    );
}

#[test]
fn a_malformed_state_resource_fails_closed() {
    let region = state_resource(0x7439_CB9C);
    let (_directory, package) = package(&[(region, b"not a gzip state".to_vec())]);
    let error = prepare_region_bootstrap_overlay(Some(&package), &registry(), &[], None)
        .expect_err("an unreadable state resource is a diagnostic, not a guess");
    assert!(
        error.contains("EcoGame environment"),
        "diagnostic names the state resource: {error}"
    );
}

#[test]
fn a_truncated_state_frame_fails_closed() {
    let region = state_resource(0x7439_CB9C);
    let mut truncated = state(REGION_ENVIRONMENT, 128, 1);
    truncated.truncate(truncated.len() - 16);
    let (_directory, package) = package(&[(region, pack(&truncated))]);
    let error = prepare_region_bootstrap_overlay(Some(&package), &registry(), &[], None)
        .expect_err("an unprovable frame is refused");
    assert!(
        error.contains("cannot be walked"),
        "diagnostic names the walk failure: {error}"
    );
}

// ---------------------------------------------------------------------------------------------
// Declaration-pass wiring: the overlay is prepared while the package is open and the region alias
// is provisioned, then carried to the resource bridge by `DeclaredRegionPackage`.
// ---------------------------------------------------------------------------------------------

/// Write a synthetic mod region package carrying one `OpenSCPHalfCoast` template.
///
/// The package is built with the real DBPF writer and parsed back by the real region catalog. Its
/// regional site state is the retail-side `128` state this change rewrites; its city state already
/// carries the profile side.
fn write_synthetic_region_mod(directory: &Path) {
    use simoder_formats::sc_properties::PropertyEncoding;
    use simoder_formats::{Key, Kind, PropType, Property, PropertyFile, ResourceId, Value};

    let assets = directory.join("assets");
    fs::create_dir_all(&assets).expect("asset directory is creatable");
    let state_type = STATE_RESOURCE_TYPE_ID;
    let property_type = 0x00B1_B104;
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
                0x4606_6280,
                PropType::Key,
                12,
                vec![Value::Key(site_zero), Value::Key(city)],
            ),
            array(
                0x4606_6281,
                PropType::Int32,
                4,
                vec![Value::Int32(0), Value::Int32(1026)],
            ),
            Property {
                hash: 0xF240_A8CA,
                prop_type: PropType::Key,
                kind: Kind::Scalar(Value::Key(metadata)),
                encoding: PropertyEncoding::default(),
            },
        ],
        claimed_count: 3,
    }
    .encode_canonical()
    .expect("synthetic properties encode");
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
        (
            resource(site_zero),
            pack(&state(REGION_ENVIRONMENT, 128, 1)),
        ),
        (resource(city), pack(&state(PROFILE_ENVIRONMENT, 512, 1))),
        (
            resource(metadata),
            br#"{"name":"OpenSCPHalfCoast"}"#.to_vec(),
        ),
    ];
    let bytes = simoder_formats::build_resource_overlay(&entries).expect("package builds");
    fs::write(assets.join("region.package"), bytes).expect("package is writable");
}

fn load_report(
    directory: &Path,
    state_dir: &Path,
) -> (
    simoder_d3d9::region_engine::RegionDeclarationReport,
    Vec<String>,
) {
    let registry = RegionEnvironmentRegistry::new();
    let logs = DiagnosticLogPipeline::new();
    let mods = [EnrolledModDirectory::new(
        "simoder.superflat-region",
        directory,
    )];
    let report = load_and_apply_region_declarations(&mods, state_dir, &registry, &logs, 1_000);
    let lines = logs
        .drain_batch(
            1_000,
            simoder_formats::config::DeveloperConsoleConfig::default(),
        )
        .file_records
        .into_iter()
        .map(|record| format!("[{}] {}", record.level.as_str(), record.message))
        .collect();
    (report, lines)
}

#[test]
fn the_declaration_pass_carries_a_profile_side_bootstrap_overlay() {
    let root = tempfile::tempdir().expect("temporary workspace");
    let state_dir = root.path().join("simoder");
    let directory = root.path().join("mods").join("simoder.superflat-region");
    fs::create_dir_all(&directory).expect("mod directory");
    write_synthetic_region_mod(&directory);
    fs::write(
        directory.join("region.toon"),
        format!(
            "region:\n  id: superflat\n  resources[1]: assets/region.package\n  \
             city[1]{{box,environment,sideMeters}}:\n    superflat-city,{PROFILE_ENVIRONMENT},8192\n"
        ),
    )
    .expect("region.toon is writable");

    let (report, lines) = load_report(&directory, &state_dir);
    assert_eq!(report.applied().len(), 1);
    let packages = report.declared_packages();
    assert_eq!(packages.len(), 1);
    let overlay = packages[0]
        .bootstrap_overlay
        .as_ref()
        .expect("the declaration pass prepares the profile-side regional state");
    assert_eq!(overlay.states().len(), 1);
    let replaced = &overlay.states()[0];
    assert_eq!(replaced.environment, REGION_ENVIRONMENT);
    assert_eq!(replaced.source_side, Some(128));
    assert_eq!(replaced.target_side, 512);
    assert!(
        lines.iter().any(|line| line.contains("[INFO]")
            && line.contains("prepares a region-bootstrap overlay")
            && line.contains("side=128->512")),
        "the loader line records the transform: {lines:?}"
    );
}

#[test]
fn a_declaration_without_a_profile_keeps_the_authored_package() {
    let root = tempfile::tempdir().expect("temporary workspace");
    let state_dir = root.path().join("simoder");
    let directory = root.path().join("mods").join("simoder.superflat-region");
    fs::create_dir_all(&directory).expect("mod directory");
    write_synthetic_region_mod(&directory);
    // The declaration names a city environment no profile exists for, so nothing is registered and
    // the package must be mounted exactly as authored.
    fs::write(
        directory.join("region.toon"),
        "region:\n  id: superflat\n  resources[1]: assets/region.package\n  \
         city[1]{box,environment,sideMeters}:\n    superflat-city,1234567890,8192\n",
    )
    .expect("region.toon is writable");

    let (report, _lines) = load_report(&directory, &state_dir);
    let packages = report.declared_packages();
    assert_eq!(packages.len(), 1);
    assert!(
        packages[0].bootstrap_overlay.is_none(),
        "no registered profile means no overlay, so the authored bytes are mounted"
    );
}

fn generated_state(
    resource: Tgi,
    city: Option<&str>,
    environment: u32,
    side: Option<u32>,
    maps: usize,
    packed: Vec<u8>,
) -> GeneratedState {
    GeneratedState {
        tgi: resource,
        city: city.map(str::to_string),
        environment,
        side,
        maps,
        packed,
    }
}

#[test]
fn generated_states_are_mounted_from_a_package_without_08068aed() {
    let region = state_resource(0x7439_CB9C);
    let city = state_resource(0x031B_DB87);
    let package_entry = Tgi {
        type_id: 0x00B1_B104,
        group: 0x1234_5678,
        instance: 1,
    };
    let (_directory, package) = package(&[(package_entry, vec![1, 2, 3])]);
    assert!(
        package
            .entries()
            .iter()
            .all(|entry| entry.id.type_id != STATE_RESOURCE_TYPE_ID),
        "the T2 package carries no state resource"
    );
    let region_state = generated_state(
        region,
        None,
        REGION_ENVIRONMENT,
        Some(128),
        3,
        pack(&state(REGION_ENVIRONMENT, 128, 3)),
    );
    let city_state = generated_state(
        city,
        Some("c1"),
        PROFILE_ENVIRONMENT,
        Some(512),
        2,
        pack(&state(PROFILE_ENVIRONMENT, 512, 2)),
    );
    let intent = BootstrapIntent::new(REGION_ENVIRONMENT, 512, [(PROFILE_ENVIRONMENT, 512)]);
    let overlay = prepare_region_bootstrap_overlay(
        Some(&package),
        &registry(),
        &[region_state, city_state],
        Some(&intent),
    )
    .expect("generated overlay plans")
    .expect("generated states produce an overlay even when the package has none");
    assert_eq!(overlay.states().len(), 2);
    let region_record = overlay
        .states()
        .iter()
        .find(|state| state.resource == region)
        .expect("region state record");
    assert_eq!(region_record.delivery, StateDelivery::Generated);
    assert_eq!(region_record.source_side, Some(128));
    assert_eq!(region_record.target_side, 512);
    assert_eq!(region_record.maps, 3);
    assert_ne!(region_record.source_sha256, region_record.resized_sha256);
    assert!(region_record.describe().contains("delivery=generated"));
    assert_eq!(
        state_map_sides(&replaced_state(&overlay, region)),
        Ok(vec![512; 3]),
        "the generated region state is resized to the profile side"
    );
    let city_record = overlay
        .states()
        .iter()
        .find(|state| state.resource == city)
        .expect("city state record");
    assert_eq!(city_record.delivery, StateDelivery::Generated);
    assert_eq!(city_record.source_side, Some(512));
    assert_eq!(city_record.target_side, 512);
    assert_eq!(city_record.maps, 2);
    assert_eq!(
        city_record.source_sha256, city_record.resized_sha256,
        "a same-side generated state is mounted unchanged"
    );
    assert_eq!(
        replaced_state(&overlay, city),
        state(PROFILE_ENVIRONMENT, 512, 2),
        "same-side generated bytes are served byte-identically"
    );
}

#[test]
fn generated_states_mount_at_their_intent_side_for_a_shared_alias() {
    const OTHER_PROFILE_ENVIRONMENT: u32 = 0x534D_0003;
    let region = state_resource(0x7439_CB9C);
    let (_directory, package) = package(&[(
        Tgi {
            type_id: 0x00B1_B104,
            group: 0x1234_5678,
            instance: 1,
        },
        vec![1, 2, 3],
    )]);
    let registry = RegionEnvironmentRegistry::new();
    let superflat = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).expect("8 km");
    let mid_c = CityDimensionProfile::new(4096, 256, 512, 512, 2048).expect("4 km");
    registry
        .register_profile("mod.superflat", u64::from(PROFILE_ENVIRONMENT), superflat)
        .expect("8 km profile");
    registry
        .provision_environment_alias(
            "mod.superflat",
            u64::from(PROFILE_ENVIRONMENT),
            u64::from(REGION_ENVIRONMENT),
        )
        .expect("8 km alias");
    registry
        .register_profile(
            "mod.mixedsizes",
            u64::from(OTHER_PROFILE_ENVIRONMENT),
            mid_c,
        )
        .expect("4 km profile");
    registry
        .provision_environment_alias(
            "mod.mixedsizes",
            u64::from(OTHER_PROFILE_ENVIRONMENT),
            u64::from(REGION_ENVIRONMENT),
        )
        .expect("4 km alias");
    assert!(registry.state_environment_is_shared_alias(REGION_ENVIRONMENT));
    let region_state = generated_state(
        region,
        None,
        REGION_ENVIRONMENT,
        Some(128),
        2,
        pack(&state(REGION_ENVIRONMENT, 128, 2)),
    );
    let intent = BootstrapIntent::new(REGION_ENVIRONMENT, 512, []);
    let overlay =
        prepare_region_bootstrap_overlay(Some(&package), &registry, &[region_state], Some(&intent))
            .expect("intent resolves a shared alias")
            .expect("the generated region state is mounted");
    assert_eq!(overlay.states().len(), 1);
    assert_eq!(overlay.states()[0].target_side, 512);
    assert_eq!(
        state_map_sides(&replaced_state(&overlay, region)),
        Ok(vec![512, 512])
    );
}

#[test]
fn a_generated_state_replaces_a_same_tgi_package_state() {
    let region = state_resource(0x7439_CB9C);
    let (_directory, package) = package(&[(region, pack(&state(REGION_ENVIRONMENT, 128, 2)))]);
    // A generated state with different bytes (a third map) wins over the package state.
    let region_state = generated_state(
        region,
        None,
        REGION_ENVIRONMENT,
        Some(128),
        3,
        pack(&state(REGION_ENVIRONMENT, 128, 3)),
    );
    let intent = BootstrapIntent::new(REGION_ENVIRONMENT, 512, []);
    let overlay = prepare_region_bootstrap_overlay(
        Some(&package),
        &registry(),
        &[region_state],
        Some(&intent),
    )
    .expect("generated wins")
    .expect("one overlay state");
    assert_eq!(overlay.states().len(), 1);
    assert_eq!(overlay.states()[0].maps, 3);
    assert_eq!(
        state_map_sides(&replaced_state(&overlay, region)),
        Ok(vec![512; 3]),
        "the mounted state is the generated one, not the package one"
    );
}

#[test]
fn an_opaque_generated_city_state_is_mounted_unchanged() {
    let city = state_resource(0x031B_DB87);
    let (_directory, package) = package(&[(
        Tgi {
            type_id: 0x00B1_B104,
            group: 0x1234_5678,
            instance: 1,
        },
        vec![1, 2, 3],
    )]);
    let opaque = b"opaque authored city bytes".to_vec();
    let city_state = generated_state(
        city,
        Some("c1"),
        PROFILE_ENVIRONMENT,
        None,
        0,
        opaque.clone(),
    );
    let intent = BootstrapIntent::new(REGION_ENVIRONMENT, 512, [(PROFILE_ENVIRONMENT, 512)]);
    let overlay =
        prepare_region_bootstrap_overlay(Some(&package), &registry(), &[city_state], Some(&intent))
            .expect("opaque generated city state plans")
            .expect("opaque bytes are carried by the overlay");
    assert_eq!(overlay.states().len(), 1);
    let record = &overlay.states()[0];
    assert_eq!(record.source_side, None);
    assert_eq!(record.target_side, 512);
    let memory =
        simoder_formats::MemoryPackage::parse(overlay.overlay_bytes()).expect("overlay parses");
    let entry = memory.entry(city).expect("opaque state entry");
    assert_eq!(
        memory.read_raw(entry).expect("raw payload"),
        opaque.as_slice()
    );
}

/// End-to-end check against the installed custom region package.
///
/// Ignored by default because it needs the mod package; run with
/// `SIMODER_REGION_PACKAGE=<path> cargo test -p simoder-d3d9 --test region_bootstrap -- --ignored`.
/// The registry is built from the package's own catalog, so the assertion is structural: the
/// regional site-0 state becomes the profile side while the city state stays untouched.
#[test]
#[ignore = "needs an installed custom region package in SIMODER_REGION_PACKAGE"]
fn a_real_region_package_upscales_its_regional_state() {
    let Ok(path) = std::env::var("SIMODER_REGION_PACKAGE") else {
        return;
    };
    let package = Package::open(Path::new(&path)).expect("open region package");
    let templates =
        simoder_formats::region_environment::template_environments(&package).expect("catalog");
    let template = templates.first().expect("a template");
    let city = template.cities.first().expect("a city site");
    let registry = RegionEnvironmentRegistry::new();
    let profile = CityDimensionProfile::new(8192, 512, 1024, 512, 2048).expect("8 km profile");
    registry
        .register_profile("mod.test", u64::from(city.environment), profile)
        .expect("register");
    registry
        .provision_environment_alias(
            "mod.test",
            u64::from(city.environment),
            u64::from(template.region),
        )
        .expect("alias");
    let overlay = prepare_region_bootstrap_overlay(Some(&package), &registry, &[], None)
        .expect("planner succeeds")
        .expect("the regional site-0 state is upscaled");
    for replaced in overlay.states() {
        println!("{}", replaced.describe());
        assert_eq!(replaced.environment, template.region);
        assert_eq!(replaced.target_side, 512);
        let resized = replaced_state(&overlay, replaced.resource);
        assert!(
            state_map_sides(&resized)
                .expect("resized state walks")
                .iter()
                .all(|side| *side == 512)
        );
    }
}
