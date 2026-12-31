//! Unit and 3-surface parity tests for `mcp_introspection`.

use super::*;

/// The one owner of the test game data (installed `SimCityData` or the authored stand-in).
#[path = "../../../simoder-mods/tests/common/game_data.rs"]
#[allow(dead_code)]
mod game_data;

#[test]
fn region_runtime_snapshot_reports_defaults_and_f0_sample_index() {
    let snapshot = region_runtime_snapshot(Some(0.0), Some(0.0));
    assert_eq!(snapshot["available"], json!(true));
    assert_eq!(snapshot["heightBuffers"]["available"], json!(false));
    assert_eq!(
        snapshot["heightBuffers"]["reason"],
        json!("game-thread-probe-unavailable")
    );
    assert_eq!(
        snapshot["heightBuffers"]["waterLevel"]["planeModel"],
        json!("per-city-scalar")
    );
    assert_eq!(
        snapshot["heightBuffers"]["physicsBuffer"]["available"],
        json!(false)
    );
    assert_eq!(
        snapshot["heightBuffers"]["f0OriginalBuffer"]["available"],
        json!(false)
    );
    assert!(snapshot["profile"]["sideMeters"].is_number());
    assert!(snapshot["physicsGrid"]["ecoSide"].is_number());
    assert!(snapshot["zoningGrid"]["expectedGridSide"].is_number());
    assert!(snapshot["shaderIsolation0469A3F7"]["patchEnabled"].is_boolean());
    let sample = &snapshot["elevationSample"];
    assert_eq!(sample["x"], json!(0.0));
    assert_eq!(sample["y"], json!(0.0));
    assert!(sample["f0Index"]["column"].is_number());
    assert!(sample["f0Index"]["row"].is_number());
    assert!(sample["f0Index"]["f0Side"].is_number());
    assert_eq!(sample["heightBuffers"]["available"], json!(false));
    assert!(sample["physicsHeightMeters"].is_null());

    // Without a finite sample pair the elevation block is omitted.
    let no_sample = region_runtime_snapshot(None, None);
    assert!(no_sample.get("elevationSample").is_none());
    let non_finite = region_runtime_snapshot(Some(f32::NAN), Some(0.0));
    assert!(non_finite.get("elevationSample").is_none());
}

#[test]
fn validate_region_mod_rejects_traversal_and_matches_schema4_rule_ids() {
    assert_eq!(
        validate_region_mod_snapshot(None, "../escape"),
        Err(INVALID_MOD_ID)
    );
    assert_eq!(
        validate_region_mod_snapshot(None, "a/b"),
        Err(INVALID_MOD_ID)
    );
    assert_eq!(
        validate_region_mod_snapshot(None, ".hidden"),
        Err(INVALID_MOD_ID)
    );
    assert_eq!(
        validate_region_mod_snapshot(None, "trailing."),
        Err(INVALID_MOD_ID)
    );
    assert_eq!(validate_region_mod_snapshot(None, ""), Err(INVALID_MOD_ID));
    assert_eq!(
        validate_region_mod_snapshot(None, &"a".repeat(MAX_MOD_ID_BYTES + 1)),
        Err(INVALID_MOD_ID)
    );
    assert_eq!(
        validate_region_mod_snapshot(None, "safe_mod-1.0"),
        Err(MISSING_GAME_ROOT)
    );

    // A missing mod directory is reported as a Schema 4 finding, not a host error.
    let root = tempfile::tempdir().expect("temp dir");
    std::fs::create_dir_all(root.path().join("mods")).expect("mods dir");
    let snapshot = validate_region_mod_snapshot(Some(root.path()), "absent_mod")
        .expect("missing mod dir is a finding, not an error");
    assert_eq!(snapshot["available"], json!(true));
    assert_eq!(snapshot["valid"], json!(false));
    assert_eq!(snapshot["modId"], json!("absent_mod"));
    let findings = snapshot["findings"].as_array().expect("findings array");
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0]["scope"], json!("mod"));
    assert!(findings[0]["rule"].is_string());
}

/// Write a 16-bit grayscale PNG of `width` x `height` filled with `value`.
fn grayscale16_png(width: u32, height: u32, value: u16) -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, width, height);
        encoder.set_color(png::ColorType::Grayscale);
        encoder.set_depth(png::BitDepth::Sixteen);
        let mut writer = encoder.write_header().expect("png header");
        let mut data = Vec::with_capacity((width * height * 2) as usize);
        for _ in 0..(width * height) {
            data.extend_from_slice(&value.to_be_bytes());
        }
        writer.write_image_data(&data).expect("png data");
    }
    bytes
}

/// Write `contents` to `root/relative`, creating parent directories.
fn write_file(root: &Path, relative: &str, contents: &[u8]) {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("mkdir parent");
    }
    std::fs::write(&path, contents).expect("write file");
}

/// Schema 4 `mod.toml` declaring `regions` in order.
fn manifest(regions: &[&str]) -> String {
    let mut text = String::from("schemaVersion = 4\ncontract = \"simoder.region\"\n");
    for region in regions {
        text.push_str(&format!("\n[[regions]]\nname = \"{region}\"\n"));
    }
    text
}

/// Valid `region.toml` for a region whose identity equals its folder name.
fn region_toml(name: &str) -> String {
    format!(
        "name = \"{name}\"\n\
         levelNameKey = \"region.{name}.name\"\n\
         levelDescriptionKey = \"region.{name}.description\"\n\
         icon = \"images/icon.png\"\n\
         widthMeters = 8192\n\
         heightMeters = 8192\n\
         \n\
         [imageSlots]\n\
         \"ui.thumb\" = \"images/thumb.png\"\n\
         \"ui.isometricMap\" = \"images/map.png\"\n"
    )
}

/// Valid `city.toml` for an 8 km square city with the 1024 px raster class.
fn city_toml(name: &str) -> String {
    format!(
        "name = \"{name}\"\n\
         nameKey = \"city.{name}.name\"\n\
         descriptionKey = \"city.{name}.description\"\n\
         icon = \"images/city.png\"\n\
         widthMeters = 8192\n\
         heightMeters = 8192\n\
         rasterWidth = 1024\n\
         rasterHeight = 1024\n\
         deposits = [\"city.deposits.coal\", \"city.deposits.ore\"]\n\
         \n\
         [rasters]\n\
         \"deposits.ore\" = 1024\n"
    )
}

/// Write `regions/<region>/region.toml` and `regions/<region>/cities/<city>/city.toml`.
fn write_region(root: &Path, region: &str, region_text: &str, city: &str, city_text: &str) {
    write_file(
        root,
        &format!("regions/{region}/region.toml"),
        region_text.as_bytes(),
    );
    write_file(
        root,
        &format!("regions/{region}/cities/{city}/city.toml"),
        city_text.as_bytes(),
    );
}

/// Write one complete Schema 4 mod directory under `root/mods/<mod_dir_name>` with one 8 km city
/// per region: manifest, region/city TOML, shared images, region `terrain.png` and coal/ore masks.
fn write_complete_mod(root: &Path, mod_dir_name: &str, regions: &[&str]) -> std::path::PathBuf {
    let mod_root = root.join("mods").join(mod_dir_name);
    write_file(&mod_root, "mod.toml", manifest(regions).as_bytes());
    let png_1 = grayscale16_png(1, 1, 0);
    for image in [
        "images/icon.png",
        "images/thumb.png",
        "images/map.png",
        "images/city.png",
    ] {
        write_file(&mod_root, image, &png_1);
    }
    for region in regions {
        let city = format!("{region}-city");
        write_region(
            &mod_root,
            region,
            &region_toml(region),
            &city,
            &city_toml(&city),
        );
        let city_dir = format!("regions/{region}/cities/{city}");
        write_file(
            &mod_root,
            &format!("regions/{region}/terrain.png"),
            &grayscale16_png(4096, 4096, 0),
        );
        let raster = grayscale16_png(1024, 1024, 0);
        write_file(&mod_root, &format!("{city_dir}/masks/coal.png"), &raster);
        write_file(&mod_root, &format!("{city_dir}/masks/ore.png"), &raster);
    }
    mod_root
}

/// Assert the MCP host snapshot, the single validator and the d3d9 loader bridge report
/// identical findings and valid regions for `root/mods/mod_id`.
fn assert_three_surface_parity(root: &Path, mod_id: &str) {
    let mod_dir = root.join("mods").join(mod_id);
    let validator = simoder_mods::schema4::load_region_mod(&mod_dir);
    let plan = simoder_mods::schema4::prepare_schema4_mods(
        &[simoder_mods::schema4::Schema4MountInput {
            mod_root: &mod_dir,
            activation_order: 0,
        }],
        &simoder_mods::schema4::AllocationState::default(),
    );
    let snapshot = validate_region_mod_snapshot(Some(root), mod_id).expect("host snapshot");
    assert_eq!(snapshot["available"], json!(true));
    assert_eq!(snapshot["modId"], json!(mod_id));

    match validator {
        Err(err) => {
            assert_eq!(
                plan.failed_mods.len(),
                1,
                "one FailedMod for a mod-level error"
            );
            let failed = &plan.failed_mods[0];
            assert_eq!(failed.mod_id, mod_id);
            assert_eq!(failed.rule, err.rule(), "mod-level rule parity");
            assert_eq!(failed.location, err.location(), "mod-level location parity");
            assert_eq!(failed.message, err.message(), "mod-level message parity");

            assert_eq!(snapshot["valid"], json!(false));
            assert_eq!(snapshot["validRegions"], json!([]));
            let findings = snapshot["findings"].as_array().expect("findings array");
            assert_eq!(findings.len(), 1);
            assert_eq!(findings[0]["scope"], json!("mod"));
            assert_eq!(findings[0]["region"], Value::Null);
            assert_eq!(findings[0]["rule"], json!(err.rule().as_str()));
            assert_eq!(findings[0]["location"], json!(err.location()));
            assert_eq!(findings[0]["message"], json!(err.message()));
        }
        Ok(loaded) => {
            if format!("{:?}", plan.failed).contains("GameDataUnavailable") {
                eprintln!(
                    "skipping region-parity assertion: SimCityData is not configured in this environment"
                );
                return;
            }
            assert!(
                plan.failed_mods.is_empty(),
                "unexpected mod failures: {:?}",
                plan.failed_mods
            );
            let valid: Vec<String> = loaded
                .valid_regions()
                .map(|region| region.name.clone())
                .collect();
            let mounted: Vec<String> = plan
                .mounted
                .iter()
                .map(|region| region.region_id.clone())
                .collect();
            assert_eq!(
                mounted, valid,
                "valid region set/order parity; failed regions: {:?}",
                plan.failed
            );
            let snapshot_valid: Vec<String> = snapshot["validRegions"]
                .as_array()
                .expect("validRegions array")
                .iter()
                .map(|value| value.as_str().expect("region name").to_string())
                .collect();
            assert_eq!(snapshot_valid, valid, "snapshot validRegions parity");

            let validator_rejected: Vec<(String, String, String, String)> = loaded
                .rejections()
                .map(|rejection| {
                    (
                        rejection.region().to_string(),
                        rejection.rule().as_str().to_string(),
                        rejection.location().to_string(),
                        rejection.message().to_string(),
                    )
                })
                .collect();
            let loader_rejected: Vec<(String, String, String, String)> = plan
                .failed
                .iter()
                .filter_map(|failed| match &failed.failure {
                    simoder_mods::schema4::RegionFailure::Validation(rejection) => Some((
                        failed.region_id.clone(),
                        rejection.rule().as_str().to_string(),
                        rejection.location().to_string(),
                        rejection.message().to_string(),
                    )),
                    _ => None,
                })
                .collect();
            assert_eq!(
                loader_rejected, validator_rejected,
                "region validation findings parity"
            );
            assert_eq!(
                plan.failed.len(),
                validator_rejected.len(),
                "fixtures must not produce allocation/synthesis failures: {:?}",
                plan.failed
            );

            let snapshot_findings: Vec<(String, String, String, String)> = snapshot["findings"]
                .as_array()
                .expect("findings array")
                .iter()
                .map(|finding| {
                    assert_eq!(finding["scope"], json!("region"));
                    (
                        finding["region"].as_str().expect("region").to_string(),
                        finding["rule"].as_str().expect("rule").to_string(),
                        finding["location"].as_str().expect("location").to_string(),
                        finding["message"].as_str().expect("message").to_string(),
                    )
                })
                .collect();
            assert_eq!(
                snapshot_findings, validator_rejected,
                "snapshot findings parity"
            );
            assert_eq!(snapshot["valid"], json!(snapshot_findings.is_empty()));
        }
    }
}

#[test]
fn validate_region_mod_snapshot_matches_validator_and_loader_bridge_on_shared_fixtures() {
    // A new one-city map is numbered by its name, so its states are generated from game data.
    game_data::ensure_game_data();
    // 1) Valid complete Schema 4 mod.
    let root = tempfile::tempdir().expect("temp dir");
    write_complete_mod(root.path(), "simoder.parity.valid", &["superflat"]);
    assert_three_surface_parity(root.path(), "simoder.parity.valid");
    let snapshot = validate_region_mod_snapshot(Some(root.path()), "simoder.parity.valid")
        .expect("host snapshot");
    assert_eq!(snapshot["valid"], json!(true));
    assert_eq!(snapshot["validRegions"], json!(["superflat"]));
    assert_eq!(snapshot["findings"], json!([]));

    // 2) Mod-level malformed mod.toml.
    let root = tempfile::tempdir().expect("temp dir");
    let malformed = root.path().join("mods/simoder.parity.malformed");
    write_file(
        &malformed,
        "mod.toml",
        b"schemaVersion = 4\ncontract = [broken\n",
    );
    assert_three_surface_parity(root.path(), "simoder.parity.malformed");
    assert_eq!(
        simoder_mods::schema4::load_region_mod(&malformed)
            .unwrap_err()
            .rule(),
        simoder_mods::schema4::RuleId::InvalidManifest
    );

    // 3) Mod-level disallowed .package container.
    let root = tempfile::tempdir().expect("temp dir");
    let container = write_complete_mod(root.path(), "simoder.parity.container", &["superflat"]);
    write_file(&container, "assets/extra.package", b"DBPF\x00\x00\x00\x00");
    assert_three_surface_parity(root.path(), "simoder.parity.container");
    assert_eq!(
        simoder_mods::schema4::load_region_mod(&container)
            .unwrap_err()
            .rule(),
        simoder_mods::schema4::RuleId::DisallowedContainer
    );

    // 4) Region-level BadRasterClass (1000x1000).
    let root = tempfile::tempdir().expect("temp dir");
    let bad_class = write_complete_mod(root.path(), "simoder.parity.badclass", &["superflat"]);
    let city = bad_class.join("regions/superflat/cities/superflat-city/city.toml");
    let text = std::fs::read_to_string(&city).expect("city toml");
    std::fs::write(
        &city,
        text.replace("rasterWidth = 1024", "rasterWidth = 1000")
            .replace("rasterHeight = 1024", "rasterHeight = 1000"),
    )
    .expect("write city toml");
    assert_three_surface_parity(root.path(), "simoder.parity.badclass");
    assert_eq!(
        simoder_mods::schema4::load_region_mod(&bad_class)
            .unwrap()
            .rejections()
            .next()
            .unwrap()
            .rule(),
        simoder_mods::schema4::RuleId::BadRasterClass
    );

    // 5) Region-level RetailNameCollision (granite-lake).
    let root = tempfile::tempdir().expect("temp dir");
    let retail = root.path().join("mods/simoder.parity.retail");
    write_file(&retail, "mod.toml", manifest(&["granite-lake"]).as_bytes());
    let png_1 = grayscale16_png(1, 1, 0);
    for image in [
        "images/icon.png",
        "images/thumb.png",
        "images/map.png",
        "images/city.png",
    ] {
        write_file(&retail, image, &png_1);
    }
    write_region(
        &retail,
        "granite-lake",
        &region_toml("granite-lake"),
        "c1",
        &city_toml("c1"),
    );
    write_file(
        &retail,
        "regions/granite-lake/terrain.png",
        &grayscale16_png(4096, 4096, 0),
    );
    let raster = grayscale16_png(1024, 1024, 0);
    write_file(
        &retail,
        "regions/granite-lake/cities/c1/masks/coal.png",
        &raster,
    );
    write_file(
        &retail,
        "regions/granite-lake/cities/c1/masks/ore.png",
        &raster,
    );
    assert_three_surface_parity(root.path(), "simoder.parity.retail");
    assert_eq!(
        simoder_mods::schema4::load_region_mod(&retail)
            .unwrap()
            .rejections()
            .next()
            .unwrap()
            .rule(),
        simoder_mods::schema4::RuleId::RetailNameCollision
    );

    // 6) Mixed mod: alpha valid + beta invalid (BadRasterClass).
    let root = tempfile::tempdir().expect("temp dir");
    let mixed = write_complete_mod(root.path(), "simoder.parity.mixed", &["alpha", "beta"]);
    let beta_city = mixed.join("regions/beta/cities/beta-city/city.toml");
    let text = std::fs::read_to_string(&beta_city).expect("beta city toml");
    std::fs::write(
        &beta_city,
        text.replace("rasterWidth = 1024", "rasterWidth = 1000")
            .replace("rasterHeight = 1024", "rasterHeight = 1000"),
    )
    .expect("write beta city toml");
    assert_three_surface_parity(root.path(), "simoder.parity.mixed");
    let snapshot = validate_region_mod_snapshot(Some(root.path()), "simoder.parity.mixed")
        .expect("host snapshot");
    assert_eq!(snapshot["valid"], json!(false));
    assert_eq!(snapshot["validRegions"], json!(["alpha"]));
    let findings = snapshot["findings"].as_array().expect("findings array");
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0]["region"], json!("beta"));
    assert_eq!(findings[0]["rule"], json!("bad-raster-class"));
}

#[test]
fn region_metadata_snapshot_reports_registered_envs_and_mod_settings() {
    let snapshot = region_metadata_snapshot(None);
    assert_eq!(snapshot["available"], json!(true));
    assert!(snapshot["registeredEnvironments"].is_array());
    assert!(snapshot["claimTemplates"].is_array());
    assert_eq!(snapshot["modSettings"]["available"], json!(true));
    assert_eq!(
        snapshot["modSettings"]["storageDir"],
        json!("simoder/mod-settings")
    );
    assert_eq!(snapshot["modSettings"]["format"], json!("toon"));
    assert_eq!(
        snapshot["modSettings"]["maxBytes"],
        json!(simoder_formats::MOD_SETTINGS_MAX_BYTES)
    );

    // A filter that matches no recorded template yields an empty list.
    let filtered = region_metadata_snapshot(Some("__no_such_template__"));
    assert_eq!(filtered["claimTemplates"], json!([]));
}

#[test]
fn mod_settings_snapshots_roundtrip_replace_merge_and_reset() {
    let root = tempfile::tempdir().expect("temp dir");
    let game_root = Some(root.path());

    // Missing file reports exists=false with empty values.
    let initial =
        get_mod_settings_snapshot(game_root, "simoder.demo").expect("get missing settings");
    assert_eq!(initial["available"], json!(true));
    assert_eq!(initial["modId"], json!("simoder.demo"));
    assert_eq!(initial["exists"], json!(false));
    assert_eq!(initial["format"], json!("toon"));

    // Replace write.
    let mut values = simoder_formats::ModSettingsObject::new();
    values.insert("volume".to_string(), json!(0.5));
    values.insert("theme".to_string(), json!("dark"));
    let saved = set_mod_settings_snapshot(game_root, "simoder.demo", &values, false)
        .expect("save settings");
    assert_eq!(saved["available"], json!(true));
    assert_eq!(saved["merged"], json!(false));
    assert_eq!(saved["values"]["volume"], json!(0.5));
    assert_eq!(saved["values"]["theme"], json!("dark"));

    let after_save = get_mod_settings_snapshot(game_root, "simoder.demo").expect("get saved");
    assert_eq!(after_save["exists"], json!(true));
    assert_eq!(after_save["values"]["theme"], json!("dark"));

    // Merge patch keeps existing keys and adds new ones.
    let mut patch = simoder_formats::ModSettingsObject::new();
    patch.insert("volume".to_string(), json!(0.75));
    patch.insert("language".to_string(), json!("en"));
    let merged =
        set_mod_settings_snapshot(game_root, "simoder.demo", &patch, true).expect("merge settings");
    assert_eq!(merged["merged"], json!(true));
    assert_eq!(merged["values"]["volume"], json!(0.75));
    assert_eq!(merged["values"]["theme"], json!("dark"));
    assert_eq!(merged["values"]["language"], json!("en"));

    // Reset removes the file.
    let reset = reset_mod_settings_snapshot(game_root, "simoder.demo").expect("reset settings");
    assert_eq!(reset["available"], json!(true));
    assert_eq!(reset["modId"], json!("simoder.demo"));
    assert_eq!(reset["reset"], json!(true));
    let after_reset = get_mod_settings_snapshot(game_root, "simoder.demo").expect("get reset");
    assert_eq!(after_reset["exists"], json!(false));
}

#[test]
fn mod_settings_snapshots_reject_traversal_and_missing_root() {
    let root = tempfile::tempdir().expect("temp dir");
    let game_root = Some(root.path());
    let values = simoder_formats::ModSettingsObject::new();

    for bad in ["../escape", "a/b", ".hidden", "trailing.", "", "a\\b"] {
        assert!(
            get_mod_settings_snapshot(game_root, bad).is_err(),
            "get {bad}"
        );
        assert!(
            set_mod_settings_snapshot(game_root, bad, &values, false).is_err(),
            "set {bad}"
        );
        assert!(
            reset_mod_settings_snapshot(game_root, bad).is_err(),
            "reset {bad}"
        );
    }
    assert!(get_mod_settings_snapshot(None, "safe_mod-1.0").is_err());
    assert!(set_mod_settings_snapshot(None, "safe_mod-1.0", &values, false).is_err());
    assert!(reset_mod_settings_snapshot(None, "safe_mod-1.0").is_err());
}
