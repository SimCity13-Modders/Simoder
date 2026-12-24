//! Region declarations becoming live without a restart.
//!
//! A region-declaring mod that is enabled after startup must be applied by the Mods backend in the
//! same call (profiles, declared templates and declared packages), and disabling it must remove
//! those live rows again. Ordinary mod toggles must not re-run the declaration pass, and a removed
//! region mod retired by Refresh is unloaded. Uses real mod directories, the real strict TOON
//! loader, the real slot sidecar and the real region registry; no game process is involved.

use std::fs;
use std::path::Path;
use std::sync::Arc;

use simoder_d3d9::region_engine::{DeclaredEnvironment, global_region_registry};
use simoder_d3d9::{IntegratedSimoderRuntime, ModsActionBackend, RuntimeOnlyModsBackend};

const MOD_ID: &str = "simoder.superflat-region";
const SYNTHETIC_CITY_ENVIRONMENT: u32 = 0xE11F_2425;
const TEMPLATE: &str = "OpenSCPHalfCoast";
const SIDECAR: &str = "region_slots.toon";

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

fn write_region_mod(game_root: &Path) {
    let directory = game_root.join("mods").join(MOD_ID);
    fs::create_dir_all(&directory).expect("mod directory");
    // A legacy region mod is a schema-2 authoring mod (scripts/UI/props) that also ships a
    // region.toon declaration; ModManager only enrols directories with a valid mod.toml.
    fs::write(
        directory.join("mod.toml"),
        format!(
            "schemaVersion = 2\nformat = \"simoder.authoring\"\n\n\
             [metadata]\nid = \"{MOD_ID}\"\nname = \"Superflat Region\"\nauthor = \"tester\"\n\
             version = \"1.0.0\"\ndescription = \"declares a region via region.toon\"\n\n\
             [scripts]\nlanguage = \"luau\"\nentry = \"scripts/init.luau\"\nmemoryMiB = 8\nbudgetMs = 2\n"
        ),
    )
    .expect("mod.toml is writable");
    fs::create_dir_all(directory.join("scripts")).expect("scripts directory");
    fs::write(
        directory.join("scripts/init.luau"),
        "return { onEnable = function() end }\n",
    )
    .expect("script is writable");
    write_synthetic_region_package(&directory);
    fs::write(
        directory.join("region.toon"),
        format!(
            "region:\n  id: superflat\n  resources[1]: assets/region.package\n  \
             city[1]{{box,environment,sideMeters}}:\n    superflat-city,{SYNTHETIC_CITY_ENVIRONMENT},8192\n\
             preferredSlot: 15\n"
        ),
    )
    .expect("region.toon is writable");
}

fn boot_runtime(game_root: &Path) -> Arc<IntegratedSimoderRuntime> {
    let game_dir = game_root.join("SimCity");
    let sys_dir = game_root.join("System32");
    fs::create_dir_all(&game_dir).unwrap();
    fs::create_dir_all(&sys_dir).unwrap();
    let runtime = Arc::new(IntegratedSimoderRuntime::new());
    runtime
        .boot(
            &game_dir.join("d3d9.dll"),
            &game_dir.join("SimCity.exe"),
            &sys_dir,
            1_000,
        )
        .expect("boot runtime with temporary game root");
    runtime
        .with_mod_manager_mut(|maybe| maybe.expect("boot must create ModManager").initialize())
        .expect("initialize ModManager");
    runtime
}

#[test]
fn toggling_a_region_mod_through_the_mods_backend_applies_and_unloads_its_region() {
    let temp = tempfile::tempdir().expect("tempdir");
    let game_root = temp.path();
    let state_dir = game_root.join("simoder");
    fs::create_dir_all(&state_dir).unwrap();
    write_region_mod(game_root);
    // A non-region authoring mod whose toggle must never re-run the declaration pass.
    let plain = game_root.join("mods").join("plain.tweaks");
    fs::create_dir_all(&plain).unwrap();
    fs::write(
        plain.join("mod.toml"),
        "schemaVersion = 2\nformat = \"simoder.authoring\"\n\n\
         [metadata]\nid = \"plain.tweaks\"\nname = \"Plain Tweaks\"\nversion = \"1.0.0\"\nauthor = \"tester\"\n\n\
         [[patches]]\ntarget = { type = \"0x00B1B104\", group = \"0x61EFC000\", instance = \"0x719436BD\" }\n\
         [[patches.properties]]\nid = \"0x09AE19D7\"\ntype = \"float\"\noperation = \"set\"\nvalue = 345.0\n",
    )
    .unwrap();
    // Boot after the mods exist on disk so the startup scan discovers both of them.
    let runtime = boot_runtime(game_root);

    // Startup pass with the region mod still disabled: nothing is declared.
    let startup = runtime.apply_region_declarations(&state_dir, 1_000);
    assert!(startup.applied().is_empty());
    assert_eq!(runtime.region_declaration_epoch(), 1);
    assert!(runtime.declared_region_packages().is_empty());
    assert_eq!(
        runtime.resolve_declared_city_environment(TEMPLATE, Some(1026)),
        DeclaredEnvironment::UnknownTemplate
    );
    let registry = global_region_registry();
    assert!(registry.owner_profiles(MOD_ID).is_empty());

    let backend: Arc<dyn ModsActionBackend> =
        Arc::new(RuntimeOnlyModsBackend::new(runtime.clone()));

    // Enabling in the Mods menu applies the declaration immediately: profile, template and package.
    backend
        .set_enabled(MOD_ID, true)
        .expect("enable region mod");
    assert_eq!(runtime.region_declaration_epoch(), 2);
    assert_eq!(
        runtime.resolve_declared_city_environment(TEMPLATE, Some(1026)),
        DeclaredEnvironment::Resolved(SYNTHETIC_CITY_ENVIRONMENT)
    );
    let packages = runtime.declared_region_packages();
    assert_eq!(
        packages.len(),
        1,
        "the declared package is published for mounting"
    );
    assert_eq!(packages[0].mod_id, MOD_ID);
    assert_eq!(packages[0].region_id, "superflat");
    let profiles = registry.owner_profiles(MOD_ID);
    assert_eq!(profiles.len(), 1);
    assert_eq!(profiles[0].0, u64::from(SYNTHETIC_CITY_ENVIRONMENT));
    assert_eq!(profiles[0].1.side_meters(), 8192);
    assert!(
        runtime.mods_ui_snapshot().region_failures.is_empty(),
        "a clean enable publishes no region failure"
    );
    let sidecar_after_enable = fs::read_to_string(state_dir.join(SIDECAR)).unwrap();
    assert_eq!(sidecar_after_enable, "superflat,15\n");

    // Toggling a non-region mod leaves the declaration pass and its live rows untouched.
    backend
        .set_enabled("plain.tweaks", true)
        .expect("enable plain mod");
    assert_eq!(
        runtime.region_declaration_epoch(),
        2,
        "plain toggle must not re-apply regions"
    );
    assert!(
        runtime.declared_region_packages().len() == 1 && registry.owner_profiles(MOD_ID).len() == 1,
        "plain toggle must not disturb region state"
    );

    // Disabling unregisters the owner profiles and clears templates/packages; the slot sidecar and
    // allocation pins stay so a re-enable restores the same identity.
    backend
        .set_enabled(MOD_ID, false)
        .expect("disable region mod");
    assert_eq!(runtime.region_declaration_epoch(), 3);
    assert!(
        registry.owner_profiles(MOD_ID).is_empty(),
        "disabling must unregister the declaration-owned profiles"
    );
    assert!(runtime.declared_region_packages().is_empty());
    assert_eq!(
        runtime.resolve_declared_city_environment(TEMPLATE, Some(1026)),
        DeclaredEnvironment::UnknownTemplate
    );
    assert_eq!(
        fs::read_to_string(state_dir.join(SIDECAR)).unwrap(),
        sidecar_after_enable,
        "disable keeps the persisted slot for a later re-enable"
    );

    // Re-enabling re-applies the declaration with the same slot and template.
    backend
        .set_enabled(MOD_ID, true)
        .expect("re-enable region mod");
    assert_eq!(runtime.region_declaration_epoch(), 4);
    assert_eq!(
        runtime.resolve_declared_city_environment(TEMPLATE, Some(1026)),
        DeclaredEnvironment::Resolved(SYNTHETIC_CITY_ENVIRONMENT)
    );
    assert_eq!(runtime.declared_region_packages().len(), 1);
    assert_eq!(registry.owner_profiles(MOD_ID).len(), 1);
    assert_eq!(
        fs::read_to_string(state_dir.join(SIDECAR)).unwrap(),
        sidecar_after_enable
    );

    // Refresh retiring a removed active region mod unloads its live declaration the same way.
    fs::remove_dir_all(game_root.join("mods").join(MOD_ID)).unwrap();
    backend
        .refresh_mods()
        .expect("refresh after removing the region mod");
    assert_eq!(runtime.region_declaration_epoch(), 5);
    assert!(registry.owner_profiles(MOD_ID).is_empty());
    assert!(runtime.declared_region_packages().is_empty());
    assert_eq!(
        runtime.resolve_declared_city_environment(TEMPLATE, Some(1026)),
        DeclaredEnvironment::UnknownTemplate
    );
}
