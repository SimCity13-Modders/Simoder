//! End-to-end contract for loading mod region declarations at startup.
//!
//! Every test uses real mod directories under a `tempfile` root and the real strict TOON loader, the
//! real slot sidecar, the real slot assigner, and the real region registry. No game process, no
//! retail package, and no network access is involved.

use std::fs;
use std::path::{Path, PathBuf};

use simoder_core::DiagnosticLogPipeline;
use simoder_d3d9::region_engine::{
    EnrolledModDirectory, Reassignment, RegionDeclarationReport, RegionEnvironmentRegistry,
    SlotOutcome, VANILLA_REGION_SLOT_COUNT, load_and_apply_region_declarations,
};
use simoder_formats::config::DeveloperConsoleConfig;

const SIDECAR: &str = "region_slots.toon";

fn mod_directory(root: &Path, mod_id: &str) -> PathBuf {
    let directory = root.join("mods").join(mod_id);
    fs::create_dir_all(&directory).expect("mod directory is creatable");
    directory
}

fn document(region_id: &str, preferred_slot: Option<u32>, environment: u64) -> String {
    let mut text = format!(
        "region:\n  id: {region_id}\n  city[1]{{box,environment,sideMeters}}:\n    box-a,{environment},4096\n"
    );
    if let Some(slot) = preferred_slot {
        text.push_str(&format!("preferredSlot: {slot}\n"));
    }
    text
}

fn declare(directory: &Path, text: &str) {
    fs::write(directory.join("region.toon"), text).expect("region.toon is writable");
}

fn run(
    mods: &[EnrolledModDirectory],
    state_dir: &Path,
    registry: &RegionEnvironmentRegistry,
    logs: &DiagnosticLogPipeline,
) -> RegionDeclarationReport {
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

fn sidecar(state_dir: &Path) -> Option<String> {
    fs::read_to_string(state_dir.join(SIDECAR)).ok()
}

#[test]
fn a_valid_declaration_is_applied_and_the_sidecar_written() {
    let root = tempfile::tempdir().expect("temporary workspace");
    let state_dir = root.path().join("simoder");
    let directory = mod_directory(root.path(), "mod.alpha");
    declare(&directory, &document("superflat", Some(15), 4096));

    let registry = RegionEnvironmentRegistry::new();
    let logs = DiagnosticLogPipeline::new();
    let mods = [EnrolledModDirectory::new("mod.alpha", &directory)];
    let report = run(&mods, &state_dir, &registry, &logs);

    assert_eq!(report.applied().len(), 1);
    let applied = &report.applied()[0];
    assert_eq!(applied.mod_id, "mod.alpha");
    assert_eq!(applied.region.region_id(), "superflat");
    assert_eq!(
        applied.region.slot(),
        15,
        "a free region-list position is granted"
    );
    assert_eq!(applied.outcome, SlotOutcome::Preferred);
    assert_eq!(applied.region.cities().len(), 1);
    assert!(report.slot_map_written());
    assert!(!report.slot_map_unreadable());
    assert_eq!(report.rejected_declarations(), 0);

    assert_eq!(sidecar(&state_dir).as_deref(), Some("superflat,15\n"));
    assert_eq!(
        registry
            .get_profile(4096)
            .map(|profile| profile.side_meters()),
        Some(4096),
        "the declared city is live"
    );
    assert_eq!(registry.owner_profiles("mod.alpha").len(), 1);

    let lines = log_lines(&logs);
    assert!(
        lines
            .iter()
            .any(|line| line.contains("[MOD] [mod.alpha] [INFO]")
                && line.contains("applied region 'superflat'")
                && line.contains("slot 15")
                && line.contains("1 cities")),
        "one Info names the mod, region, slot and city count: {lines:?}"
    );
}

#[test]
fn a_second_startup_reuses_the_same_slot_without_touching_the_sidecar() {
    let root = tempfile::tempdir().expect("temporary workspace");
    let state_dir = root.path().join("simoder");
    let directory = mod_directory(root.path(), "mod.alpha");
    declare(&directory, &document("superflat", Some(15), 4096));
    let mods = [EnrolledModDirectory::new("mod.alpha", &directory)];

    let first_registry = RegionEnvironmentRegistry::new();
    let first_logs = DiagnosticLogPipeline::new();
    let first = run(&mods, &state_dir, &first_registry, &first_logs);
    assert!(first.slot_map_written());
    assert_eq!(sidecar(&state_dir).as_deref(), Some("superflat,15\n"));

    let second_registry = RegionEnvironmentRegistry::new();
    let second_logs = DiagnosticLogPipeline::new();
    let second = run(&mods, &state_dir, &second_registry, &second_logs);

    assert_eq!(second.applied().len(), 1);
    assert_eq!(second.applied()[0].region.slot(), 15);
    assert_eq!(
        second.applied()[0].outcome,
        SlotOutcome::Existing,
        "the stored slot is reused"
    );
    assert!(
        !second.slot_map_written(),
        "a stored slot is reused, so the map is not rewritten"
    );
    assert_eq!(sidecar(&state_dir).as_deref(), Some("superflat,15\n"));
    assert_eq!(
        second_registry
            .get_profile(4096)
            .map(|profile| profile.side_meters()),
        Some(4096)
    );
}

#[test]
fn two_mods_with_the_same_preferred_slot_diverge_and_both_apply() {
    let root = tempfile::tempdir().expect("temporary workspace");
    let state_dir = root.path().join("simoder");
    let beta = mod_directory(root.path(), "mod.beta");
    let alpha = mod_directory(root.path(), "mod.alpha");
    declare(&beta, &document("beta", Some(15), 8192));
    declare(&alpha, &document("alpha", Some(15), 4096));

    let registry = RegionEnvironmentRegistry::new();
    let logs = DiagnosticLogPipeline::new();
    // Enabled order puts beta first; region-id order still decides the winner.
    let mods = [
        EnrolledModDirectory::new("mod.beta", &beta),
        EnrolledModDirectory::new("mod.alpha", &alpha),
    ];
    let report = run(&mods, &state_dir, &registry, &logs);

    assert_eq!(report.applied().len(), 2, "both mods still apply");
    let by_region = |region_id: &str| {
        report
            .applied()
            .iter()
            .find(|applied| applied.region.region_id() == region_id)
            .map(|applied| {
                (
                    applied.mod_id.clone(),
                    applied.region.slot(),
                    applied.outcome,
                )
            })
            .expect("both regions are applied")
    };
    assert_eq!(
        by_region("alpha"),
        ("mod.alpha".to_string(), 15, SlotOutcome::Preferred)
    );
    assert_eq!(
        by_region("beta"),
        (
            "mod.beta".to_string(),
            16,
            SlotOutcome::Reassigned(Reassignment::SlotTaken { preferred: 15 })
        )
    );
    assert_eq!(sidecar(&state_dir).as_deref(), Some("alpha,15\nbeta,16\n"));

    let lines = log_lines(&logs);
    assert!(
        lines
            .iter()
            .any(|line| line.contains("[MOD] [mod.beta] [INFO]")
                && line.contains("instead of the suggested one")
                && line.contains("slot 15 is already held")),
        "the reassigned slot is reported with its reason: {lines:?}"
    );
    assert!(registry.get_profile(4096).is_some(), "alpha's city is live");
    assert!(registry.get_profile(8192).is_some(), "beta's city is live");
}

#[test]
fn a_malformed_declaration_is_reported_and_does_not_block_the_other_mod() {
    let root = tempfile::tempdir().expect("temporary workspace");
    let state_dir = root.path().join("simoder");
    let broken = mod_directory(root.path(), "mod.alpha");
    let healthy = mod_directory(root.path(), "mod.beta");
    declare(&broken, "region:\n  id: superflat\nmystery: 1\n");
    declare(&healthy, &document("beta", None, 8192));

    let registry = RegionEnvironmentRegistry::new();
    let logs = DiagnosticLogPipeline::new();
    let mods = [
        EnrolledModDirectory::new("mod.alpha", &broken),
        EnrolledModDirectory::new("mod.beta", &healthy),
    ];
    let report = run(&mods, &state_dir, &registry, &logs);

    assert_eq!(report.rejected_declarations(), 1);
    assert_eq!(report.applied().len(), 1);
    assert_eq!(report.applied()[0].mod_id, "mod.beta");
    assert_eq!(
        registry
            .get_profile(8192)
            .map(|profile| profile.side_meters()),
        Some(4096),
        "the healthy mod still applies"
    );
    assert_eq!(sidecar(&state_dir).as_deref(), Some("beta,15\n"));

    let lines = log_lines(&logs);
    assert!(
        lines
            .iter()
            .any(|line| line.contains("[MOD] [mod.alpha] [WARN]")
                && line.contains("rejected region.toon")
                && line.contains("unknown")),
        "one warning names the mod and the concrete reason: {lines:?}"
    );
}

#[test]
fn a_corrupt_sidecar_is_reported_and_nothing_is_applied() {
    let root = tempfile::tempdir().expect("temporary workspace");
    let state_dir = root.path().join("simoder");
    fs::create_dir_all(&state_dir).expect("state directory is creatable");
    let corrupt = "beta,not-a-slot\n";
    fs::write(state_dir.join(SIDECAR), corrupt).expect("fixture sidecar is writable");
    let directory = mod_directory(root.path(), "mod.beta");
    declare(&directory, &document("beta", Some(5), 8192));

    let registry = RegionEnvironmentRegistry::new();
    let logs = DiagnosticLogPipeline::new();
    let mods = [EnrolledModDirectory::new("mod.beta", &directory)];
    let report = run(&mods, &state_dir, &registry, &logs);

    assert!(report.slot_map_unreadable());
    assert!(report.applied().is_empty(), "nothing is applied");
    assert!(!report.slot_map_written());
    assert!(registry.get_profile(8192).is_none());
    assert_eq!(
        sidecar(&state_dir).as_deref(),
        Some(corrupt),
        "a good-but-corrupt file is never overwritten with a partial state"
    );

    let lines = log_lines(&logs);
    assert!(
        lines.iter().any(|line| line.contains("[LOADER]")
            && line.contains("[ERROR]")
            && line.contains("failed parsing region_slots.toon")),
        "the corrupt sidecar is reported once: {lines:?}"
    );
}

#[test]
fn a_region_id_the_sidecar_cannot_store_is_skipped_without_blocking_others() {
    let root = tempfile::tempdir().expect("temporary workspace");
    let state_dir = root.path().join("simoder");
    let broken = mod_directory(root.path(), "mod.alpha");
    let healthy = mod_directory(root.path(), "mod.beta");
    declare(&broken, &document("\"bad,id\"", None, 4096));
    declare(&healthy, &document("beta", None, 8192));

    let registry = RegionEnvironmentRegistry::new();
    let logs = DiagnosticLogPipeline::new();
    let mods = [
        EnrolledModDirectory::new("mod.alpha", &broken),
        EnrolledModDirectory::new("mod.beta", &healthy),
    ];
    let report = run(&mods, &state_dir, &registry, &logs);

    assert_eq!(report.rejected_declarations(), 1);
    assert_eq!(report.applied().len(), 1);
    assert_eq!(sidecar(&state_dir).as_deref(), Some("beta,15\n"));
    let lines = log_lines(&logs);
    assert!(
        lines
            .iter()
            .any(|line| line.contains("[MOD] [mod.alpha] [WARN]")
                && line.contains("cannot be stored in region_slots.toon")),
        "{lines:?}"
    );
}

#[test]
fn a_mod_without_a_declaration_is_not_an_error_and_writes_nothing() {
    let root = tempfile::tempdir().expect("temporary workspace");
    let state_dir = root.path().join("simoder");
    let directory = mod_directory(root.path(), "mod.plain");

    let registry = RegionEnvironmentRegistry::new();
    let logs = DiagnosticLogPipeline::new();
    let mods = [EnrolledModDirectory::new("mod.plain", &directory)];
    let report = run(&mods, &state_dir, &registry, &logs);

    assert_eq!(report, RegionDeclarationReport::default());
    assert!(sidecar(&state_dir).is_none());
    let lines = log_lines(&logs);
    assert!(
        lines
            .iter()
            .any(|line| line.contains("[MOD] [mod.plain] [DEBUG]")
                && line.contains("ships no region.toon")),
        "{lines:?}"
    );
}

#[test]
fn a_preference_owned_by_a_retail_region_is_remapped_logged_and_persisted() {
    let root = tempfile::tempdir().expect("temporary workspace");
    let state_dir = root.path().join("simoder");
    let directory = mod_directory(root.path(), "mod.alpha");
    // `preferredSlot: 9` names a retail region-list position.
    declare(&directory, &document("superflat", Some(9), 4096));

    let registry = RegionEnvironmentRegistry::new();
    let logs = DiagnosticLogPipeline::new();
    let mods = [EnrolledModDirectory::new("mod.alpha", &directory)];
    let report = run(&mods, &state_dir, &registry, &logs);

    assert_eq!(report.applied().len(), 1);
    let applied = &report.applied()[0];
    assert_eq!(applied.region.slot(), VANILLA_REGION_SLOT_COUNT);
    assert_eq!(
        applied.outcome,
        SlotOutcome::Reassigned(Reassignment::ReservedVanillaRegionSlot { preferred: 9 })
    );
    assert_eq!(
        sidecar(&state_dir).as_deref(),
        Some(format!("superflat,{VANILLA_REGION_SLOT_COUNT}\n").as_str()),
        "the remapped assignment is persisted"
    );

    let lines = log_lines(&logs);
    assert!(
        lines
            .iter()
            .any(|line| line.contains("[MOD] [mod.alpha] [INFO]")
                && line.contains("assigned slot 15")
                && line.contains("retail region")),
        "one Info names the mod, the given slot and the reason: {lines:?}"
    );
}

#[test]
fn a_stored_retail_slot_is_migrated_logged_and_persisted() {
    let root = tempfile::tempdir().expect("temporary workspace");
    let state_dir = root.path().join("simoder");
    fs::create_dir_all(&state_dir).expect("state directory is creatable");
    // A sidecar written before the reserved region-list range existed.
    fs::write(state_dir.join(SIDECAR), "superflat,9\n").expect("fixture sidecar is writable");
    let directory = mod_directory(root.path(), "mod.alpha");
    declare(&directory, &document("superflat", Some(9), 4096));

    let registry = RegionEnvironmentRegistry::new();
    let logs = DiagnosticLogPipeline::new();
    let mods = [EnrolledModDirectory::new("mod.alpha", &directory)];
    let report = run(&mods, &state_dir, &registry, &logs);

    assert_eq!(report.applied().len(), 1);
    assert_eq!(report.applied()[0].region.slot(), VANILLA_REGION_SLOT_COUNT);
    assert!(report.slot_map_written(), "the migrated slot is persisted");
    assert_eq!(
        sidecar(&state_dir).as_deref(),
        Some(format!("superflat,{VANILLA_REGION_SLOT_COUNT}\n").as_str())
    );

    let lines = log_lines(&logs);
    assert!(
        lines
            .iter()
            .any(|line| line.contains("[MOD] [mod.alpha] [WARN]")
                && line.contains("stored on slot 9")
                && line.contains("retail region")),
        "one Warning names the stored slot and the retail owner: {lines:?}"
    );
}

#[test]
fn two_size_mods_sharing_a_city_environment_are_rejected_with_an_actionable_diagnostic() {
    let root = tempfile::tempdir().expect("temporary workspace");
    let state_dir = root.path().join("simoder");
    let eight = mod_directory(root.path(), "simoder.superflat-region");
    let four = mod_directory(root.path(), "simoder.superflat-region-4km");
    // The installed SuperFlat packages all bake the same city environment E11F2425.
    declare(&eight, &document("superflat", Some(9), 3_776_914_469));
    declare(&four, &document("superflat-4km", Some(10), 3_776_914_469));

    let registry = RegionEnvironmentRegistry::new();
    let logs = DiagnosticLogPipeline::new();
    let mods = [
        EnrolledModDirectory::new("simoder.superflat-region", &eight),
        EnrolledModDirectory::new("simoder.superflat-region-4km", &four),
    ];
    let report = run(&mods, &state_dir, &registry, &logs);

    assert_eq!(
        report.applied().len(),
        1,
        "only the first enabled mod applies"
    );
    assert_eq!(report.skipped_colliding_environments(), 1);
    assert_eq!(report.applied()[0].mod_id, "simoder.superflat-region");
    assert!(
        registry.get_profile(3_776_914_469).is_some(),
        "the first mod owns the environment"
    );

    let lines = log_lines(&logs);
    let line = lines
        .iter()
        .find(|line| line.contains("[MOD] [simoder.superflat-region-4km] [WARN]"))
        .expect("the colliding mod is reported");
    assert!(line.contains("3776914469"), "decimal id: {line}");
    assert!(line.contains("0xE11F2425"), "hex id: {line}");
    assert!(
        line.contains("already driven by region 'superflat'"),
        "{line}"
    );
    assert!(line.contains("mod 'simoder.superflat-region'"), "{line}");
    assert!(line.contains("Disable all but one"), "{line}");
    assert!(line.contains("distinct city environment id"), "{line}");
}

/// Region `environment` the synthetic SuperFlat-style package bakes for its one city site.
const SYNTHETIC_CITY_ENVIRONMENT: u32 = 0xE11F_2425;

/// Write a synthetic mod region package carrying one `OpenSCPHalfCoast` template.
///
/// The package is built with the real DBPF writer and parsed back by the real region catalog, so
/// the fresh-city fallback is exercised end to end: `region.toon` resource → package → template
/// display name → city site environment.
fn write_synthetic_region_package(directory: &Path) {
    use simoder_formats::sc_properties::PropertyEncoding;
    use simoder_formats::{Key, Kind, PropType, Property, PropertyFile, ResourceId, Value};
    use std::io::Write;

    let assets = directory.join("assets");
    fs::create_dir_all(&assets).expect("asset directory is creatable");
    let state_type = 0x0806_8AED;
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
    let state = |environment: u32| {
        let mut payload = Vec::new();
        payload.extend_from_slice(&17_u32.to_be_bytes());
        payload.extend_from_slice(&0x622B_9CD7_u32.to_be_bytes());
        payload.extend_from_slice(&0x0F57_16BC_u32.to_be_bytes());
        payload.extend_from_slice(&0_u32.to_be_bytes());
        payload.extend_from_slice(&environment.to_be_bytes());
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(&payload).expect("write synthetic state");
        encoder.finish().expect("finish synthetic state")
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
        (resource(city), state(SYNTHETIC_CITY_ENVIRONMENT)),
        (
            resource(metadata),
            br#"{"name":"OpenSCPHalfCoast"}"#.to_vec(),
        ),
    ];
    let bytes = simoder_formats::build_resource_overlay(&entries).expect("package builds");
    fs::write(assets.join("region.package"), bytes).expect("package is writable");
}

#[test]
fn a_declared_region_package_resolves_the_fresh_city_template_environment() {
    use simoder_d3d9::region_engine::DeclaredEnvironment;

    let root = tempfile::tempdir().expect("temporary workspace");
    let state_dir = root.path().join("simoder");
    let directory = mod_directory(root.path(), "simoder.superflat-region");
    write_synthetic_region_package(&directory);
    declare(
        &directory,
        &format!(
            "region:\n  id: superflat\n  resources[1]: assets/region.package\n  city[1]{{box,environment,sideMeters}}:\n    superflat-city,{SYNTHETIC_CITY_ENVIRONMENT},8192\n"
        ),
    );

    let registry = RegionEnvironmentRegistry::new();
    let logs = DiagnosticLogPipeline::new();
    let mods = [EnrolledModDirectory::new(
        "simoder.superflat-region",
        &directory,
    )];
    let report = run(&mods, &state_dir, &registry, &logs);

    assert_eq!(report.applied().len(), 1);
    let templates = report.declared_templates();
    assert_eq!(templates.len(), 1, "one declared template is retained");
    assert_eq!(
        templates.single_environment("OpenSCPHalfCoast"),
        DeclaredEnvironment::Resolved(SYNTHETIC_CITY_ENVIRONMENT),
        "a template with one city environment resolves from its name alone"
    );
    assert_eq!(
        templates.resolve("OpenSCPHalfCoast", Some(1026)),
        DeclaredEnvironment::Resolved(SYNTHETIC_CITY_ENVIRONMENT)
    );
    assert_eq!(
        templates.resolve("OpenSCPHalfCoast", Some(1027)),
        DeclaredEnvironment::UnknownSite,
        "an unknown city slot never guesses"
    );
    assert_eq!(
        templates.resolve("RetailCapeTrinity", None),
        DeclaredEnvironment::UnknownTemplate,
        "a retail template is never in the declared table"
    );
}
