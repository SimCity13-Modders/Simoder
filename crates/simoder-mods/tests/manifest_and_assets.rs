//! Schema 2 authoring & Schema 3 raw-resources manifest parsing, PNG/GLB/material validation,
//! and vanilla-copy prevention integration tests.

mod common;

use std::borrow::Cow;
use std::collections::HashSet;
use std::fs;
use std::sync::Arc;

use simoder_core::hex;
use simoder_formats::{PropValue, Value};
use simoder_mods::{
    AssetKind, ModError, ModManager, ModState, PatchOperation, PatchRegistry, RuntimeCapability,
    audit_mod_directory_no_vanilla_copies, load_mod_definition, load_stable_candidate,
    sha256_bytes, validate_asset_format, validate_no_vanilla_copies,
};

use common::symbols::property_id;
use common::{minimal_valid_glb, minimal_valid_png, sanitizer_tgi, write_authoring_patch_mod};

/// Canonical sanitizer TGI in the manifest's `TYPE:GROUP:INSTANCE` string form.
fn sanitizer_tgi_string() -> String {
    let target = sanitizer_tgi();
    format!(
        "{:08X}:{:08X}:{:08X}",
        target.type_id, target.group, target.instance
    )
}

/// Canonical upkeep property id in the manifest's `0x%08X` string form.
fn upkeep_property_string() -> String {
    format!("0x{:08X}", property_id("prop.upkeep_cost"))
}

#[test]
fn manifest_validates_symbol_aliases_hex_forms_and_rejects_invalid_authoring() {
    let dir = tempfile::tempdir().unwrap();
    let mod_dir = dir.path().join("alias_mod");
    fs::create_dir_all(&mod_dir).unwrap();

    let sanitizer = sanitizer_tgi();
    let target = sanitizer_tgi_string();
    let upkeep = upkeep_property_string();
    fs::write(
        mod_dir.join("mod.toml"),
        format!(
            "schemaVersion = 2\nformat = \"simoder.authoring\"\n\n\
             [metadata]\nid = \"example.alias-mod\"\nname = \"Alias Mod\"\nversion = \"1.2.0\"\n\n\
             [[symbols.resources]]\nname = \"sanitizer\"\nsource = \"SimCity_Game.package\"\n\
             type = {}\ngroup = \"0x{:08X}\"\ninstance = \"0x{:08X}\"\n\n\
             [[symbols.properties]]\nname = \"maintenance_cost\"\nid = \"{upkeep}\"\n\
             type = \"FLOAT\"\nsource = \"EcoGame\"\ndescription = \"Hourly cost\"\nunit = \"simoleons\"\norigin = \"verified\"\n\n\
             [[patches]]\n[patches.target]\nname = \"sanitizer\"\n\
             [[patches.properties]]\nname = \"maintenance_cost\"\ntype = \"Float\"\noperation = \"ADD\"\nvalue = 25\n",
            sanitizer.type_id,
            sanitizer.group,
            sanitizer.instance,
        ),
    )
    .unwrap();
    let (def, _fp) = load_stable_candidate(&mod_dir).unwrap();
    let patches = def.patches();
    assert_eq!(patches.len(), 1);
    assert_eq!(patches[0].target, sanitizer_tgi());
    assert_eq!(
        patches[0].symbol.as_ref().map(|s| s.name.as_str()),
        Some("sanitizer")
    );
    assert_eq!(
        patches[0].properties[0].property_id,
        property_id("prop.upkeep_cost")
    );
    assert_eq!(patches[0].properties[0].operation, PatchOperation::Add);
    assert_eq!(
        patches[0].properties[0].value,
        PropValue::Scalar(Value::Float(25.0))
    );
    assert_eq!(
        patches[0].properties[0]
            .symbol_origin
            .as_ref()
            .and_then(|s| s.unit.as_deref()),
        Some("simoleons")
    );

    fs::write(
        mod_dir.join("mod.toml"),
        format!(
            "schemaVersion = 2\nformat = \"simoder.authoring\"\n\n\
             [metadata]\nid = \"example.alias-mod\"\nname = \"Alias Mod\"\nversion = \"1.0.0\"\n\n\
             [[symbols.properties]]\nname = \"cost\"\nid = \"{upkeep}\"\nsource = \"EcoGame\"\n\n\
             [[patches]]\ntarget = \"{target}\"\n\
             [[patches.properties]]\nname = \"cost\"\nid = \"0x11111111\"\ntype = \"float\"\noperation = \"set\"\nvalue = 10.0\n"
        ),
    )
    .unwrap();
    assert!(matches!(
        load_mod_definition(&mod_dir),
        Err(ModError::PatchValidation(_))
    ));

    fs::write(
        mod_dir.join("mod.toml"),
        format!(
            "schemaVersion = 2\nformat = \"simoder.authoring\"\n\n\
             [metadata]\nid = \"example.alias-mod\"\nname = \"Alias Mod\"\nversion = \"1.0.0\"\n\n\
             [[patches]]\n[patches.target]\nname = \"missing_resource\"\n\
             [[patches.properties]]\nid = \"{upkeep}\"\ntype = \"float\"\noperation = \"set\"\nvalue = 10.0\n"
        ),
    )
    .unwrap();
    assert!(matches!(
        load_mod_definition(&mod_dir),
        Err(ModError::PatchValidation(_))
    ));

    fs::write(
        mod_dir.join("mod.toml"),
        format!(
            "schemaVersion = 2\nformat = \"simoder.authoring\"\n\n\
             [metadata]\nid = \"example.alias-mod\"\nname = \"Alias Mod\"\nversion = \"1.0.0\"\n\n\
             [[patches]]\ntarget = \"{target}\"\n\
             [[patches.properties]]\nid = \"{upkeep}\"\ntype = \"float\"\noperation = \"set\"\nvalue = 10.0\n\
             [[patches]]\ntarget = \"{target}\"\n\
             [[patches.properties]]\nid = \"{upkeep}\"\ntype = \"float\"\noperation = \"add\"\nvalue = 5.0\n"
        ),
    )
    .unwrap();
    assert!(matches!(
        load_mod_definition(&mod_dir),
        Err(ModError::PatchValidation(_))
    ));

    fs::write(
        mod_dir.join("mod.toml"),
        format!(
            "schemaVersion = 2\nformat = \"simoder.authoring\"\n\n\
             [metadata]\nid = \"example.alias-mod\"\nname = \"Alias Mod\"\nversion = \"1.0.0\"\n\n\
             [[patches]]\ntarget = \"{target}\"\n\
             [[patches.properties]]\nid = \"{upkeep}\"\ntype = \"float\"\noperation = \"divide\"\nvalue = 0.0\n"
        ),
    )
    .unwrap();
    assert!(matches!(
        load_mod_definition(&mod_dir),
        Err(ModError::PatchValidation(_))
    ));

    fs::write(
        mod_dir.join("mod.toml"),
        format!(
            "schemaVersion = 2\nformat = \"simoder.authoring\"\n\n\
             [metadata]\nid = \"simoder.base\"\nname = \"Base\"\nversion = \"1.0.0\"\n\n\
             [[patches]]\ntarget = \"{target}\"\n\
             [[patches.properties]]\nid = \"{upkeep}\"\ntype = \"float\"\noperation = \"set\"\nvalue = 1.0\n"
        ),
    )
    .unwrap();
    assert!(matches!(
        load_mod_definition(&mod_dir),
        Err(ModError::ManifestValidation(_))
    ));

    fs::write(
        mod_dir.join("mod.toml"),
        "schemaVersion = 2\nformat = \"simoder.authoring\"\n\n\
         [metadata]\nid = \"example.empty-mod\"\nname = \"Empty\"\nversion = \"1.0.0\"\n",
    )
    .unwrap();
    assert!(matches!(
        load_mod_definition(&mod_dir),
        Err(ModError::ManifestValidation(_))
    ));

    write_authoring_patch_mod(&mod_dir, "example.alias-mod", "Alias Mod", 10.0);
    fs::write(mod_dir.join("mod.toon"), "id: legacy\n").unwrap();
    assert!(matches!(
        load_mod_definition(&mod_dir),
        Err(ModError::ManifestValidation(_))
    ));
    fs::remove_file(mod_dir.join("mod.toon")).unwrap();
    fs::write(mod_dir.join("project.toml"), "schemaVersion = 1\n").unwrap();
    assert!(matches!(
        load_mod_definition(&mod_dir),
        Err(ModError::ManifestValidation(_))
    ));
}

#[test]
fn new_png_glb_material_and_vanilla_reference_validation_enforces_no_vanilla_copies() {
    let dir = tempfile::tempdir().unwrap();
    let mod_dir = dir.path().join("custom_clinic");
    let assets_dir = mod_dir.join("assets");
    fs::create_dir_all(&assets_dir).unwrap();

    let png_diffuse = minimal_valid_png(128, 128);
    let png_norm = minimal_valid_png(64, 64);
    let glb_mesh = minimal_valid_glb(true);
    let params_json = br#"{"shader":"StandardBuilding","roughness":0.6}"#.to_vec();

    fs::write(assets_dir.join("diffuse.png"), &png_diffuse).unwrap();
    fs::write(assets_dir.join("normal.png"), &png_norm).unwrap();
    fs::write(assets_dir.join("clinic.glb"), &glb_mesh).unwrap();
    fs::write(assets_dir.join("clinic.mat.json"), &params_json).unwrap();

    let sha_diff = hex::encode(sha256_bytes(&png_diffuse));
    let sha_norm = hex::encode(sha256_bytes(&png_norm));
    let sha_glb = hex::encode(sha256_bytes(&glb_mesh));
    let sha_mat = hex::encode(sha256_bytes(&params_json));
    let vanilla_sha = hex::encode(sha256_bytes(b"vanilla-night-map-texture-bytes"));

    let valid_toml = format!(
        "schemaVersion = 2\nformat = \"simoder.authoring\"\n\n\
         [metadata]\nid = \"example.custom-clinic\"\nname = \"Custom Clinic\"\nversion = \"1.0.0\"\n\n\
         [[assets.references]]\n\
         alias = \"vanilla_night_glow\"\n\
         target = \"2F7D0004:40E00000:AABBCCDD\"\n\
         source = \"SimCity_Graphics.package\"\n\
         expected_sha256 = \"{vanilla_sha}\"\n\n\
         [[assets.new]]\n\
         id = \"clinic_diffuse\"\nkind = \"png\"\npath = \"assets/diffuse.png\"\n\
         sha256 = \"{sha_diff}\"\nsize = {}\n\n\
         [[assets.new]]\n\
         id = \"clinic_normal\"\nkind = \"png\"\npath = \"assets/normal.png\"\n\
         sha256 = \"{sha_norm}\"\nsize = {}\n\n\
         [[assets.new]]\n\
         id = \"clinic_mesh\"\nkind = \"glb\"\npath = \"assets/clinic.glb\"\n\
         sha256 = \"{sha_glb}\"\nsize = {}\n\n\
         [[assets.new]]\n\
         id = \"clinic_mat_params\"\nkind = \"material-params\"\npath = \"assets/clinic.mat.json\"\n\
         sha256 = \"{sha_mat}\"\nsize = {}\n\n\
         [[assets.materials]]\n\
         id = \"clinic_main_mat\"\nparams = \"clinic_mat_params\"\n\
         slots = [\"clinic_diffuse\", \"clinic_normal\", \"clinic_diffuse\", \"vanilla_night_glow\", \"vanilla_night_glow\"]\n\
         uses_tint_texcoord_1 = true\n",
        png_diffuse.len(),
        png_norm.len(),
        glb_mesh.len(),
        params_json.len(),
    );
    fs::write(mod_dir.join("mod.toml"), &valid_toml).unwrap();

    let def = load_mod_definition(&mod_dir).unwrap();
    assert_eq!(def.new_assets().len(), 4);
    assert_eq!(def.vanilla_references().len(), 1);
    assert_eq!(def.materials().len(), 1);
    assert!(def.materials()[0].uses_tint_texcoord_1);

    let known_vanilla: HashSet<String> = [vanilla_sha.clone()].into_iter().collect();
    assert!(validate_no_vanilla_copies(def.new_assets(), &known_vanilla).is_ok());
    assert!(
        audit_mod_directory_no_vanilla_copies(&mod_dir, &known_vanilla)
            .unwrap()
            .is_empty()
    );

    let bad_missing = valid_toml.replace("assets/normal.png", "assets/missing.png");
    fs::write(mod_dir.join("mod.toml"), &bad_missing).unwrap();
    assert!(load_mod_definition(&mod_dir).is_err());

    let bad_sha = valid_toml.replace(&sha_diff, &"0".repeat(64));
    fs::write(mod_dir.join("mod.toml"), &bad_sha).unwrap();
    assert!(matches!(
        load_mod_definition(&mod_dir),
        Err(ModError::AssetValidation(_))
    ));

    let bad_size = valid_toml.replacen(
        &format!("size = {}", png_diffuse.len()),
        &format!("size = {}", png_diffuse.len() + 1),
        1,
    );
    fs::write(mod_dir.join("mod.toml"), &bad_size).unwrap();
    assert!(matches!(
        load_mod_definition(&mod_dir),
        Err(ModError::AssetValidation(_))
    ));

    let mut bad_crc_png = minimal_valid_png(8, 8);
    bad_crc_png[29] ^= 0xFF;
    for bad_png in [b"not-a-valid-png-datastream".to_vec(), bad_crc_png] {
        let bad_png_sha = hex::encode(sha256_bytes(&bad_png));
        fs::write(assets_dir.join("bad.png"), &bad_png).unwrap();
        let bad_png_toml = valid_toml
            .replace("assets/normal.png", "assets/bad.png")
            .replace(&sha_norm, &bad_png_sha)
            .replace(
                &format!("size = {}", png_norm.len()),
                &format!("size = {}", bad_png.len()),
            );
        fs::write(mod_dir.join("mod.toml"), &bad_png_toml).unwrap();
        assert!(matches!(
            load_mod_definition(&mod_dir),
            Err(ModError::AssetValidation(_))
        ));
    }

    for corrupt_glb in [
        b"bad!bad!bad!bad!bad!".to_vec(),
        br#"{"asset":{"version":"2.0"}}"#.to_vec(),
        {
            let mut g = minimal_valid_glb(false);
            g[4..8].copy_from_slice(&1_u32.to_le_bytes());
            g
        },
        {
            let mut g = minimal_valid_glb(true);
            g.pop();
            g
        },
        gltf::binary::Glb {
            header: gltf::binary::Header {
                magic: *b"glTF",
                version: 2,
                length: 0,
            },
            json: Cow::Borrowed(br#"{"not_asset":true}"#),
            bin: None,
        }
        .to_vec()
        .unwrap(),
    ] {
        let sha = hex::encode(sha256_bytes(&corrupt_glb));
        fs::write(assets_dir.join("bad.glb"), &corrupt_glb).unwrap();
        let toml_text = valid_toml
            .replace("assets/clinic.glb", "assets/bad.glb")
            .replace(&sha_glb, &sha)
            .replace(
                &format!("size = {}", glb_mesh.len()),
                &format!("size = {}", corrupt_glb.len()),
            );
        fs::write(mod_dir.join("mod.toml"), &toml_text).unwrap();
        assert!(matches!(
            load_mod_definition(&mod_dir),
            Err(ModError::AssetValidation(_))
        ));
    }

    for unsafe_path in [
        "assets/../mod.toml",
        "assets\\\\diffuse.png",
        "assets/C:diffuse.png",
        "textures/diffuse.png",
    ] {
        let unsafe_toml = valid_toml.replace("assets/diffuse.png", unsafe_path);
        fs::write(mod_dir.join("mod.toml"), &unsafe_toml).unwrap();
        assert!(matches!(
            load_mod_definition(&mod_dir),
            Err(ModError::UnsafePath(_))
        ));
    }

    let ref_with_path = valid_toml.replace(
        "source = \"SimCity_Graphics.package\"",
        "source = \"SimCity_Graphics.package\"\npath = \"assets/diffuse.png\"",
    );
    fs::write(mod_dir.join("mod.toml"), &ref_with_path).unwrap();
    assert!(matches!(
        load_mod_definition(&mod_dir),
        Err(ModError::VanillaCopyViolation(_))
    ));

    let copied_vanilla = minimal_valid_png(16, 16);
    let copied_sha = hex::encode(sha256_bytes(&copied_vanilla));
    fs::write(assets_dir.join("copied_vanilla.png"), &copied_vanilla).unwrap();
    let vanilla_copy_toml = valid_toml
        .replace(&vanilla_sha, &copied_sha)
        .replace("assets/diffuse.png", "assets/copied_vanilla.png")
        .replace(&sha_diff, &copied_sha)
        .replace(
            &format!("size = {}", png_diffuse.len()),
            &format!("size = {}", copied_vanilla.len()),
        );
    fs::write(mod_dir.join("mod.toml"), &vanilla_copy_toml).unwrap();
    assert!(matches!(
        load_mod_definition(&mod_dir),
        Err(ModError::VanillaCopyViolation(_))
    ));

    let disk_vanilla_set: HashSet<String> = [copied_sha].into_iter().collect();
    let flagged = audit_mod_directory_no_vanilla_copies(&mod_dir, &disk_vanilla_set).unwrap();
    assert_eq!(flagged.len(), 1);
    assert!(flagged[0].ends_with("copied_vanilla.png"));
}

#[test]
fn schema3_raw_resources_validates_and_stages_in_memory_without_package_files() {
    let dir = tempfile::tempdir().unwrap();
    let mods_dir = dir.path().join("mods");
    let simcity_data_dir = dir.path().join("SimCityData");
    let raw_mod_dir = mods_dir.join("RawOverlayMod");
    let assets_dir = raw_mod_dir.join("assets");
    fs::create_dir_all(&assets_dir).unwrap();
    fs::create_dir_all(&simcity_data_dir).unwrap();

    let payload = b"raw-binary-resource-bytes";
    let sha = hex::encode(sha256_bytes(payload));
    fs::write(assets_dir.join("custom.bin"), payload).unwrap();

    let valid_raw = format!(
        "schemaVersion = 3\ncontract = \"simoder.raw-resources\"\n\
         requiredCapabilities = [\"resource.register\"]\n\n\
         [metadata]\nid = \"example.raw-mod\"\nname = \"Raw Mod\"\nversion = \"1.0.0\"\n\n\
         [[resources]]\n\
         id = \"00b1b104:09878a01:000000001234abcd\"\n\
         operation = \"add\"\n\
         sha256 = \"{sha}\"\n\
         size = {}\n\
         payload = \"assets/custom.bin\"\n",
        payload.len()
    );
    fs::write(raw_mod_dir.join("mod.toml"), &valid_raw).unwrap();

    let parsed = load_mod_definition(&raw_mod_dir).unwrap();
    let raw_data = parsed.raw_resources().unwrap();
    assert_eq!(raw_data.resources.len(), 1);
    assert_eq!(
        raw_data.resources[0].id,
        "00B1B104:09878A01:000000001234ABCD"
    );
    assert_eq!(
        raw_data.required_capabilities,
        vec![RuntimeCapability::ResourceRegister]
    );

    let registry = Arc::new(PatchRegistry::new());
    let manager = ModManager::new(
        &mods_dir,
        dir.path().join("state.toon"),
        Arc::clone(&registry),
    );
    manager.initialize().unwrap();
    let snap = manager.snapshot();
    assert_eq!(snap.len(), 1);
    assert_eq!(snap[0].id, "example.raw-mod");
    assert_eq!(snap[0].state, ModState::Inactive);
    assert!(snap[0].can_enable);
    assert_eq!(snap[0].new_asset_count, 1);
    assert!(snap[0].diagnostic.is_none());

    manager.set_enabled("example.raw-mod", true).unwrap();
    assert!(registry.is_active("example.raw-mod"));
    let active_snap = manager.snapshot();
    assert_eq!(active_snap[0].state, ModState::Active);
    assert!(fs::read_dir(&simcity_data_dir).unwrap().next().is_none());
    let staged = manager.active_raw_resources();
    assert_eq!(staged.len(), 1);
    assert_eq!(
        manager
            .resolve_raw_resource("00b1b104:09878a01:000000001234abcd")
            .unwrap()
            .bytes,
        payload
    );

    manager.set_enabled("example.raw-mod", false).unwrap();
    assert!(!registry.is_active("example.raw-mod"));
    let inactive_snap = manager.snapshot();
    assert_eq!(inactive_snap[0].state, ModState::Inactive);
    assert!(manager.active_raw_resources().is_empty());
    assert!(
        manager
            .resolve_raw_resource("00B1B104:09878A01:000000001234ABCD")
            .is_none()
    );

    let missing_cap = valid_raw.replace("operation = \"add\"", "operation = \"replace\"");
    fs::write(raw_mod_dir.join("mod.toml"), &missing_cap).unwrap();
    assert!(matches!(
        load_mod_definition(&raw_mod_dir),
        Err(ModError::ManifestValidation(_))
    ));

    let bad_tgi = valid_raw.replace(
        "00b1b104:09878a01:000000001234abcd",
        "00b1b104:09878a01:1234",
    );
    fs::write(raw_mod_dir.join("mod.toml"), &bad_tgi).unwrap();
    assert!(matches!(
        load_mod_definition(&raw_mod_dir),
        Err(ModError::ManifestValidation(_))
    ));

    let bad_size = valid_raw.replace(&format!("size = {}", payload.len()), "size = 999");
    fs::write(raw_mod_dir.join("mod.toml"), &bad_size).unwrap();
    assert!(matches!(
        load_mod_definition(&raw_mod_dir),
        Err(ModError::AssetValidation(_))
    ));
    let bad_sha = valid_raw.replace(&sha, &"a".repeat(64));
    fs::write(raw_mod_dir.join("mod.toml"), &bad_sha).unwrap();
    assert!(matches!(
        load_mod_definition(&raw_mod_dir),
        Err(ModError::AssetValidation(_))
    ));

    // Reject non-regular manifest paths (e.g. a directory named `mod.toml`).
    let dir_manifest_mod = dir.path().join("dir_manifest");
    fs::create_dir_all(dir_manifest_mod.join("mod.toml")).unwrap();
    assert!(matches!(
        load_stable_candidate(&dir_manifest_mod),
        Err(ModError::ManifestValidation(_))
    ));
}

#[test]
fn converted_legacy_package_mod_loads_and_verifies_all_resources() {
    let dir = tempfile::tempdir().unwrap();
    let mods_dir = dir.path().join("mods");
    let mod_dir = mods_dir.join("synthetic.raw-package");
    for sub in ["assets/properties", "assets/scripts", "assets/images"] {
        fs::create_dir_all(mod_dir.join(sub)).unwrap();
    }

    let entries = [
        (
            "00B1B104:09878A01:00000000F1447010",
            "assets/properties/00B1B104_09878A01_00000000F1447010.prop",
            b"prop-payload-1".as_slice(),
        ),
        (
            "00B1B104:09878A01:00000000F1447011",
            "assets/properties/00B1B104_09878A01_00000000F1447011.prop",
            b"prop-payload-2".as_slice(),
        ),
        (
            "0A98EAF0:02FABF01:00000000F1447000",
            "assets/scripts/0A98EAF0_02FABF01_00000000F1447000.json",
            br#"{"0x00000001":"Synthetic"}"#.as_slice(),
        ),
        (
            "2F7D0004:00000000:00000000F1447002",
            "assets/images/2F7D0004_00000000_00000000F1447002.png",
            b"png-1".as_slice(),
        ),
        (
            "2F7D0004:00000000:00000000F1447003",
            "assets/images/2F7D0004_00000000_00000000F1447003.png",
            b"png-2".as_slice(),
        ),
        (
            "3F8662EA:00000000:00000000F1447004",
            "assets/images/3F8662EA_00000000_00000000F1447004.jpg",
            b"jpg-1".as_slice(),
        ),
    ];

    let mut manifest = String::from(
        "schemaVersion = 3\ncontract = \"simoder.raw-resources\"\n\
         requiredCapabilities = [\"resource.register\"]\n\n\
         [metadata]\nid = \"synthetic.raw-package\"\nname = \"Synthetic Raw Package\"\n\
         author = \"Tester\"\nversion = \"1.2.3\"\n",
    );
    for (id, rel_path, bytes) in entries {
        fs::write(mod_dir.join(rel_path), bytes).unwrap();
        let sha = hex::encode(sha256_bytes(bytes));
        manifest.push_str(&format!(
            "\n[[resources]]\nid = \"{id}\"\noperation = \"add\"\n\
             sha256 = \"{sha}\"\nsize = {}\npayload = \"{rel_path}\"\n",
            bytes.len()
        ));
    }
    fs::write(mod_dir.join("mod.toml"), manifest).unwrap();

    let def =
        load_mod_definition(&mod_dir).expect("Synthetic 6-entry raw mod should parse cleanly");
    assert_eq!(def.manifest.id, "synthetic.raw-package");
    assert_eq!(def.manifest.name, "Synthetic Raw Package");
    assert_eq!(def.manifest.version, "1.2.3");
    let raw = def
        .raw_resources()
        .expect("Should be raw-resources definition");
    assert_eq!(raw.resources.len(), 6);
    assert_eq!(
        raw.required_capabilities,
        vec![RuntimeCapability::ResourceRegister]
    );
    assert!(
        raw.resources
            .iter()
            .all(|r| r.operation == simoder_mods::RawResourceOperation::Add)
    );

    let registry = Arc::new(PatchRegistry::new());
    let manager = ModManager::new(&mods_dir, dir.path().join("state.toon"), registry);
    manager.initialize().unwrap();
    manager.set_enabled("synthetic.raw-package", true).unwrap();
    assert_eq!(manager.active_raw_resources().len(), 6);
}

#[test]
fn authoring_manifest_accepts_scripts_and_dev_ui_together() {
    let dir = tempfile::tempdir().unwrap();
    let mod_dir = dir.path().join("dual.mod");
    fs::create_dir_all(mod_dir.join("scripts")).unwrap();
    fs::create_dir_all(mod_dir.join("dev_ui")).unwrap();
    fs::write(mod_dir.join("scripts/init.luau"), "return {}\n").unwrap();
    fs::write(
        mod_dir.join("dev_ui/overlay.js"),
        "(function () { return \"{}\"; })\n",
    )
    .unwrap();

    fs::write(
        mod_dir.join("mod.toml"),
        "schemaVersion = 2\nformat = \"simoder.authoring\"\n\n\
         [metadata]\nid = \"synthetic.dual.mod\"\nname = \"Dual Mod\"\nversion = \"1.0.0\"\n\n\
         [scripts]\nlanguage = \"luau\"\nentry = \"scripts/init.luau\"\n\n\
         [dev_ui]\nentry = \"dev_ui/overlay.js\"\n",
    )
    .unwrap();

    let def = load_mod_definition(&mod_dir).expect("dual-language mod should parse");
    assert_eq!(def.scripts().unwrap().language, "luau");
    assert_eq!(def.scripts().unwrap().entry, "scripts/init.luau");
    let dev_ui = def.dev_ui().expect("dev_ui entry should be present");
    assert_eq!(dev_ui.entry, "dev_ui/overlay.js");
    assert!(dev_ui.resolved_path.ends_with("overlay.js"));

    // A dev_ui entry outside dev_ui/ must be rejected, not silently accepted.
    fs::write(
        mod_dir.join("mod.toml"),
        "schemaVersion = 2\nformat = \"simoder.authoring\"\n\n\
         [metadata]\nid = \"synthetic.dual.mod\"\nname = \"Dual Mod\"\nversion = \"1.0.0\"\n\n\
         [dev_ui]\nentry = \"scripts/init.luau\"\n",
    )
    .unwrap();
    assert!(matches!(
        load_mod_definition(&mod_dir),
        Err(ModError::ManifestValidation(_))
    ));

    // A dev_ui-only mod is a valid authoring payload.
    fs::write(
        mod_dir.join("mod.toml"),
        "schemaVersion = 2\nformat = \"simoder.authoring\"\n\n\
         [metadata]\nid = \"synthetic.dual.mod\"\nname = \"Dual Mod\"\nversion = \"1.0.0\"\n\n\
         [dev_ui]\nentry = \"dev_ui/overlay.js\"\n",
    )
    .unwrap();
    let def = load_mod_definition(&mod_dir).expect("dev_ui-only mod should parse");
    assert!(def.scripts().is_none());
    assert!(def.dev_ui().is_some());
}

/// The manifest authorizes native DLL execution and PROP mutation, so an unknown key must fail
/// loudly at every level instead of loading a mod without its integrity pin.
#[test]
fn manifest_rejects_unknown_fields_at_every_level_and_keeps_devtools_keys() {
    let dir = tempfile::tempdir().unwrap();
    let mod_dir = dir.path().join("strict_mod");
    fs::create_dir_all(&mod_dir).unwrap();

    let target = sanitizer_tgi_string();
    let upkeep = upkeep_property_string();
    let root = format!(
        "schemaVersion = 2\nformat = \"simoder.authoring\"\nkind = \"gameplay\"\n\n\
         [metadata]\nid = \"example.strict-mod\"\nname = \"Strict\"\nversion = \"1.0.0\"\n\n\
         [[patches]]\ntarget = \"{target}\"\n\
         [[patches.properties]]\nid = \"{upkeep}\"\ntype = \"float\"\noperation = \"set\"\nvalue = 10.0\n"
    );

    // Control: the documented manifest shape still loads, and `kind` is accepted.
    fs::write(mod_dir.join("mod.toml"), &root).unwrap();
    load_mod_definition(&mod_dir).expect("documented manifest shape must keep loading");

    // Unknown key inside `[metadata]`.
    fs::write(
        mod_dir.join("mod.toml"),
        root.replace(
            "version = \"1.0.0\"\n",
            "version = \"1.0.0\"\ndescripton = \"typo\"\n",
        ),
    )
    .unwrap();
    assert!(
        matches!(load_mod_definition(&mod_dir), Err(ModError::TomlParse(_))),
        "a typo in [metadata] must be a parse error"
    );

    // Unknown key inside `[native]`: the exact failure the audit found, a misspelled integrity pin.
    fs::write(
        mod_dir.join("mod.toml"),
        format!(
            "{root}\n[native]\nmodule = \"simoder_mcp.dll\"\ncontractVersion = 2\nsha_256 = \"deadbeef\"\n"
        ),
    )
    .unwrap();
    assert!(
        matches!(load_mod_definition(&mod_dir), Err(ModError::TomlParse(_))),
        "a misspelled sha256 in [native] must be a parse error"
    );

    // Unknown top-level key.
    fs::write(
        mod_dir.join("mod.toml"),
        root.replace(
            "kind = \"gameplay\"\n",
            "kind = \"gameplay\"\nunknownTopLevel = true\n",
        ),
    )
    .unwrap();
    assert!(
        matches!(load_mod_definition(&mod_dir), Err(ModError::TomlParse(_))),
        "an unknown top-level key must be a parse error"
    );

    // DevTools-owned keys stay accepted, but their shape is checked.
    let service_manifest = root.replace(
        "kind = \"gameplay\"\n",
        "kind = \"developer-services\"\nserviceApiVersion = 1\n",
    ) + "\n[[services]]\nid = \"broker\"\nexecutable = \"Broker/Simoder.DevBridge.exe\"\n";
    fs::write(mod_dir.join("mod.toml"), &service_manifest).unwrap();
    load_mod_definition(&mod_dir).expect("documented service-mod metadata must stay accepted");

    fs::write(
        mod_dir.join("mod.toml"),
        root.replace(
            "kind = \"gameplay\"\n",
            "kind = \"developer-services\"\nserviceApiVersion = 1\nservices = \"not-an-array\"\n",
        ),
    )
    .unwrap();
    assert!(
        matches!(
            load_mod_definition(&mod_dir),
            Err(ModError::ManifestValidation(_))
        ),
        "'services' must be an array of tables"
    );

    // The ABI key belongs to the native DevTool format only.
    fs::write(
        mod_dir.join("mod.toml"),
        root.replace(
            "kind = \"gameplay\"\n",
            "kind = \"gameplay\"\nhostAbiVersion = 2\n",
        ),
    )
    .unwrap();
    assert!(
        matches!(
            load_mod_definition(&mod_dir),
            Err(ModError::ManifestValidation(_))
        ),
        "hostAbiVersion must be rejected outside the native DevTool format"
    );
}

/// `kind = "raw"` is the "not otherwise typed above" bucket: a payload that is actually one of the
/// typed containers must not be packed under `RAW_ASSET_TYPE_ID`, where the engine cannot use it.
#[test]
fn raw_asset_kind_rejects_recognized_containers_and_accepts_opaque_bytes() {
    let png = minimal_valid_png(2, 2);
    assert!(
        matches!(
            validate_asset_format(AssetKind::Raw, &png, "texture.raw"),
            Err(ModError::AssetValidation(_))
        ),
        "PNG bytes declared as raw must be rejected"
    );
    assert!(
        matches!(
            validate_asset_format(AssetKind::Raw, b"DBPF\x00\x00\x00\x00", "package.raw"),
            Err(ModError::AssetValidation(_))
        ),
        "a DBPF container declared as raw must be rejected"
    );

    // Opaque bytes and text payloads stay valid: the probe reports any leading '<' as XML and cannot
    // tell markup apart from a plain text asset, so rejecting Xml here would reject real payloads.
    assert!(validate_asset_format(AssetKind::Raw, &[0xDE, 0xAD, 0xBE, 0xEF], "blob.raw").is_ok());
    assert!(validate_asset_format(AssetKind::Raw, b"<config/>", "text.raw").is_ok());
    assert!(
        matches!(
            validate_asset_format(AssetKind::Raw, b"", "empty.raw"),
            Err(ModError::AssetValidation(_))
        ),
        "an empty raw payload stays rejected"
    );
}

/// `[localization]` declares the fallback dictionary; a declared fallback must be servable by `locs/`.
#[test]
fn localization_block_requires_valid_and_reachable_default_fallback() {
    let dir = tempfile::tempdir().unwrap();
    let mod_dir = dir.path().join("loc_mod");
    fs::create_dir_all(mod_dir.join("locs")).unwrap();
    fs::write(mod_dir.join("locs/en.toon"), "title: Road\n").unwrap();

    let target = sanitizer_tgi_string();
    let upkeep = upkeep_property_string();
    let root = format!(
        "schemaVersion = 2\nformat = \"simoder.authoring\"\n\n\
         [metadata]\nid = \"example.loc-mod\"\nname = \"Loc\"\nversion = \"1.0.0\"\n\n\
         [localization]\ndefaultFallback = \"en-US\"\n\n\
         [[patches]]\ntarget = \"{target}\"\n\
         [[patches.properties]]\nid = \"{upkeep}\"\ntype = \"float\"\noperation = \"set\"\nvalue = 10.0\n"
    );

    // `en-US` is served by `locs/en.toon` through the primary-language rule.
    fs::write(mod_dir.join("mod.toml"), &root).unwrap();
    let def =
        load_mod_definition(&mod_dir).expect("primary-language dictionary must satisfy en-US");
    assert_eq!(
        def.localization().map(|l| l.default_fallback.as_str()),
        Some("en-US")
    );
    // The cheap runtime reader used on every locale change sees the same declaration.
    assert_eq!(
        simoder_mods::read_localization_fallback(&mod_dir).as_deref(),
        Some("en-US")
    );

    // Without the block there is no constraint and no localization metadata.
    fs::write(
        mod_dir.join("mod.toml"),
        root.replace("[localization]\ndefaultFallback = \"en-US\"\n\n", ""),
    )
    .unwrap();
    assert!(
        load_mod_definition(&mod_dir)
            .unwrap()
            .localization()
            .is_none()
    );

    // A declared fallback with no dictionary is a manifest error, not a silent marker at runtime.
    fs::write(mod_dir.join("mod.toml"), root.replace("en-US", "de-DE")).unwrap();
    assert!(matches!(
        load_mod_definition(&mod_dir),
        Err(ModError::ManifestValidation(_))
    ));

    // A malformed tag is rejected before the file check.
    fs::write(mod_dir.join("mod.toml"), root.replace("en-US", "pl_PL")).unwrap();
    assert!(matches!(
        load_mod_definition(&mod_dir),
        Err(ModError::ManifestValidation(_))
    ));

    // Declaring the block without `defaultFallback` is rejected rather than defaulted silently.
    fs::write(
        mod_dir.join("mod.toml"),
        root.replace("defaultFallback = \"en-US\"\n", ""),
    )
    .unwrap();
    assert!(matches!(
        load_mod_definition(&mod_dir),
        Err(ModError::ManifestValidation(_))
    ));
}
