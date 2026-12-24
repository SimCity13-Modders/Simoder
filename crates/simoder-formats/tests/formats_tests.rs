//! Integration tests for `simoder-formats`: DBPF/RefPack, PROP, ERZ, `serde_toon` and config codecs.

use std::fs;
use std::num::NonZeroU32;

use simoder_core::{LogLevel, LogSourceType, Tgi};
use simoder_formats::{
    CityDimensionProfile, Format, FormatError, Kind, LoaderConfig, MAX_CONSOLE_MUTE_RULES,
    PropType, PropertyFile, RETAIL_TERRAIN_HEIGHT_RT_SIDE, TERRAIN_HEIGHT_RT_METERS_PER_PIXEL,
    Value, build_resource_overlay, default_config_text, erz_parse_summary, load_or_create_config,
    mod_locale_table_id, parse_toon, probe, refpack_decompress,
};

#[test]
fn builds_valid_dbpf_overlay_and_probes_signature() {
    let target = Tgi {
        type_id: 0x00B1_B104,
        group: 0x0987_8A01,
        instance: 0x1234_5678,
    };
    let bytes = build_resource_overlay(&[(target, vec![0, 0, 0, 0])]).unwrap();
    assert_eq!(probe(&bytes).unwrap(), Format::Dbpf);
}

/// Near height/normal RTT side table: retail stays the `256²` (`8 m/px`) anchor; custom cities use
/// the same Vanilla `8 m/px` density (`side / 8`), so `8 km` is `1024²`, equal to `f0_side` and to
/// the measured Vanilla `256²` over `2048 m` density. `f0_side` (the authored F0 raster and row
/// stride) keeps the same `8 m/px` density at every side.
#[test]
fn profile_height_rt_side_table_matches_the_vanilla_density_and_keeps_the_f0_anchor() {
    let retail = CityDimensionProfile::vanilla();
    assert_eq!(retail.height_rt_side(), 256);
    assert_eq!(retail.height_rt_side(), RETAIL_TERRAIN_HEIGHT_RT_SIDE);
    assert_eq!(retail.f0_side(), 256);
    assert_eq!(retail.f0_shift(), 8);

    // (city side m, f0 side, expected height/normal RTT side, f0_shift)
    let table = [
        (4096u32, 512u32, 512u32, 9u8),
        (8192, 1024, 1024, 10),
        (16_384, 2048, 2048, 11),
        (32_768, 4096, 4096, 12),
    ];
    for (side, f0_side, expected_height_rt_side, f0_shift) in table {
        let profile = CityDimensionProfile::new(side, 512, f0_side, 1024, 4096).unwrap();
        assert_eq!(
            profile.height_rt_side(),
            expected_height_rt_side,
            "{side} m height/normal RTT side"
        );
        assert_eq!(
            expected_height_rt_side * TERRAIN_HEIGHT_RT_METERS_PER_PIXEL,
            side,
            "{side} m: derived side is the Vanilla 8 m/px density"
        );
        assert_eq!(profile.f0_side(), f0_side, "{side} m F0 side stays side/8");
        assert_eq!(
            profile.f0_shift(),
            f0_shift,
            "{side} m F0 stride stays log2(f0_side)"
        );
        assert_eq!(
            profile.height_rt_side(),
            profile.f0_side(),
            "{side} m: near height RT matches the F0 8 m/px density"
        );
    }
}

#[test]
fn refpack_decodes_literal_stream_and_rejects_truncated_input() {
    let compressed: [u8; 11] = [
        0x10, 0xFB, 0x00, 0x00, 0x04, // Header: decompressed size = 4
        0xE0, 0x11, 0x22, 0x33, 0x44, // 4 literal bytes (0xE0 -> ((0xE0 & 0x1F) + 1) * 4 = 4)
        0xFC, // Stop opcode with 0 trailing literals
    ];
    let decoded = refpack_decompress(&compressed, 4).unwrap();
    assert_eq!(decoded, vec![0x11, 0x22, 0x33, 0x44]);

    assert!(refpack_decompress(&compressed[..7], 4).is_err());
}

#[test]
fn prop_file_parses_modifies_and_reencodes_canonically() {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&2_u32.to_be_bytes());
    // Property 1: float 0x09AE19D7 = 300.0
    bytes.extend_from_slice(&0x09AE_19D7_u32.to_be_bytes());
    bytes.extend_from_slice(&PropType::Float.file_type().to_be_bytes());
    bytes.extend_from_slice(&0_u16.to_be_bytes());
    bytes.extend_from_slice(&300.0_f32.to_be_bytes());
    // Property 2: uint32 0xDEADBEEF = 0x12345678
    bytes.extend_from_slice(&0xDEAD_BEEF_u32.to_be_bytes());
    bytes.extend_from_slice(&PropType::UInt32.file_type().to_be_bytes());
    bytes.extend_from_slice(&0_u16.to_be_bytes());
    bytes.extend_from_slice(&0x1234_5678_u32.to_be_bytes());

    let mut prop = PropertyFile::parse(&bytes).unwrap();
    assert_eq!(prop.claimed_count, 2);
    assert_eq!(
        prop.get(0x09AE_19D7).map(|p| &p.kind),
        Some(&Kind::Scalar(Value::Float(300.0)))
    );

    if let Some(entry) = prop.values.iter_mut().find(|p| p.hash == 0x09AE_19D7) {
        entry.kind = Kind::Scalar(Value::Float(345.0));
    }
    let encoded = prop.encode_canonical().unwrap();
    let reparsed = PropertyFile::parse(&encoded).unwrap();
    assert_eq!(
        reparsed.get(0x09AE_19D7).map(|p| &p.kind),
        Some(&Kind::Scalar(Value::Float(345.0)))
    );
}

#[test]
fn erz_parses_minimal_layout_14_fixture() {
    let mut data = Vec::new();
    let push_u32 = |buf: &mut Vec<u8>, v: u32| buf.extend_from_slice(&v.to_be_bytes());
    push_u32(&mut data, 5); // major
    push_u32(&mut data, 2); // minor
    push_u32(&mut data, 14); // layout 14
    data.push(0); // flag
    push_u32(&mut data, 0); // rule_count
    push_u32(&mut data, 5);
    push_u32(&mut data, 0); // section A
    push_u32(&mut data, 8);
    push_u32(&mut data, 0); // section B
    push_u32(&mut data, 2);
    push_u32(&mut data, 0); // section C
    push_u32(&mut data, 1); // 1 constant
    push_u32(&mut data, 0xDEAD_BEEF);
    push_u32(&mut data, 100_000);
    push_u32(&mut data, 0); // D section
    push_u32(&mut data, 0); // E section
    let pool = b"SC_RULE_TEST\0";
    push_u32(&mut data, pool.len() as u32);
    data.extend_from_slice(pool);

    let summary = erz_parse_summary(&data).unwrap();
    assert_eq!((summary.major, summary.minor, summary.layout), (5, 2, 14));
    assert!(summary.exact);
    assert_eq!(summary.constants, vec![(0xDEAD_BEEF, 100_000)]);
    assert_eq!(summary.strings, vec!["SC_RULE_TEST"]);
}

#[test]
fn toon_parses_mod_manifest_and_rejects_malformed_inputs_via_serde_toon() {
    let source = "\
id: example.better-sanitizer
name: Better Sanitizer
version: 1.0.0
developerConsole:
  enabled: false
patches[1]:
  - target:
      type: 0x00B1B104
      group: 0x61EFC000
      instance: 0x719436BD
    properties[1]{id,type,operation,value}:
      0x09AE19D7,float,set,345
";
    let doc = parse_toon(source).unwrap();
    let root = doc.as_object().unwrap();
    assert_eq!(
        root.get("id").and_then(|v| v.as_str()),
        Some("example.better-sanitizer")
    );
    assert_eq!(
        root.get("developerConsole")
            .and_then(|v| v.as_object())
            .and_then(|c| c.get("enabled"))
            .and_then(|v| v.as_bool()),
        Some(false)
    );
    let patches = root.get("patches").and_then(|v| v.as_array()).unwrap();
    assert_eq!(patches.len(), 1);
    let patch_obj = patches[0].as_object().unwrap();
    assert_eq!(
        patch_obj
            .get("target")
            .and_then(|t| t.as_object())
            .and_then(|t| t.get("type"))
            .and_then(|v| v.as_str()),
        Some("0x00B1B104")
    );
    let props = patch_obj
        .get("properties")
        .and_then(|v| v.as_array())
        .unwrap();
    assert_eq!(
        props[0]
            .as_object()
            .and_then(|p| p.get("value"))
            .and_then(|v| v.as_i64()),
        Some(345)
    );

    let err_len = parse_toon("items[2]: one\n").unwrap_err();
    assert!(err_len.to_string().contains("line 1"));

    let err_indent = parse_toon("root:\n   child: bad-indent\n").unwrap_err();
    assert!(err_indent.to_string().contains("line 2"));

    let err_dup = parse_toon("key: one\nkey: two\n").unwrap_err();
    assert!(err_dup.to_string().contains("line 2"));
}

#[test]
fn derives_deterministic_mod_locale_table_id() {
    assert_eq!(mod_locale_table_id("openscp"), 0xBF82_F7CE);
    assert_ne!(mod_locale_table_id("road-builder"), 0x6C96_9DEE);
}

#[test]
fn creates_loads_and_validates_config_toon_and_toml() {
    assert!(
        LoaderConfig::from_toon(&default_config_text().expect("default config serializes")).is_ok()
    );

    let dir = tempfile::tempdir().unwrap();
    let cfg = load_or_create_config(dir.path()).unwrap();
    assert!(!cfg.auto_approve_native_updates);
    assert!(!cfg.developer_console.enabled);
    assert!(cfg.developer_console.capture_game_logs);
    assert_eq!(cfg.developer_console.level, LogLevel::Info);
    assert!(dir.path().join("config.toon").is_file());

    fs::write(
        dir.path().join("config.toon"),
        "developerConsole:\n  enabled: true\n  captureGameLogs: false\n  captureLoaderLogs: true\n  captureModLogs: true\n  level: debug\n",
    )
    .unwrap();
    let updated = load_or_create_config(dir.path()).unwrap();
    assert!(updated.developer_console.enabled);
    assert!(!updated.auto_approve_native_updates);
    assert!(!updated.developer_console.capture_game_logs);
    assert!(!updated.dev_mode);
    assert_eq!(updated.developer_console.level, LogLevel::Debug);

    let dev_mode_cfg = LoaderConfig::from_toon(
        "devMode: true\ndeveloperConsole:\n  enabled: true\n  level: trace\n",
    )
    .unwrap();
    assert!(dev_mode_cfg.dev_mode);
    assert!(dev_mode_cfg.hot_reload_enabled());
    let disabled = LoaderConfig::from_toon(
        "devMode: true\nhotReload:\n  enabled: false\ndeveloperConsole:\n  enabled: false\n",
    )
    .unwrap();
    assert!(!disabled.hot_reload_enabled());
    let enabled =
        LoaderConfig::from_toml("dev_mode = false\n[hot_reload]\nenabled = true\n").unwrap();
    assert!(enabled.hot_reload_enabled());
    assert!(
        LoaderConfig::from_toon(
            "autoApproveNativeUpdates: true\ndeveloperConsole:\n  enabled: false\n"
        )
        .unwrap()
        .auto_approve_native_updates
    );
    assert!(
        LoaderConfig::from_toml("auto_approve_native_updates = true\n")
            .unwrap()
            .auto_approve_native_updates
    );
    assert!(dev_mode_cfg.developer_console.enabled);
    assert_eq!(dev_mode_cfg.developer_console.level, LogLevel::Trace);

    fs::write(
        dir.path().join("config.toon"),
        "developerConsole:\n  enabled: yes\n",
    )
    .unwrap();
    assert!(matches!(
        load_or_create_config(dir.path()),
        Err(FormatError::Toon(_))
    ));

    fs::write(
        dir.path().join("config.toon"),
        "developerConsole:\n  level: verbose\n",
    )
    .unwrap();
    assert!(matches!(
        load_or_create_config(dir.path()),
        Err(FormatError::Toon(_))
    ));

    fs::write(
        dir.path().join("config.toon"),
        "developerConsole:\n  level: patch\n",
    )
    .unwrap();
    assert!(matches!(
        load_or_create_config(dir.path()),
        Err(FormatError::ConfigValidation(_))
    ));

    let toml_cfg =
        LoaderConfig::from_toml("default_locale = \"pl-PL\"\ndev_mode = true\n").unwrap();
    assert!(toml_cfg.enabled);
    assert_eq!(toml_cfg.default_locale, "pl-PL");
    assert!(toml_cfg.dev_mode);
    assert_eq!(toml_cfg.mods_dir, "mods");

    assert!(matches!(
        LoaderConfig::from_toml("unknown_typo_field = true\n"),
        Err(FormatError::ConfigParse(_))
    ));
}

/// `config.toon` is hand-edited while the rest of the workspace spells keys in snake_case, so both
/// spellings must parse. A single rejected line used to abort the whole loader, which meant no console
/// and no Base — the exact reported symptom.
#[test]
fn config_toon_accepts_snake_case_keys_for_dev_mode_and_hot_reload() {
    let dir = tempfile::tempdir().unwrap();

    // `developerConsole` is a mandatory table; `devMode` is its root-level sibling, not a child.
    std::fs::write(
        dir.path().join("config.toon"),
        "developerConsole:\n  enabled: false\ndev_mode: true\n",
    )
    .unwrap();
    let cfg = load_or_create_config(dir.path()).unwrap();
    assert!(cfg.dev_mode, "snake_case dev_mode must enable dev mode");
    // Documented behaviour: an absent `hotReload.enabled` follows `dev_mode`.
    assert!(cfg.hot_reload_enabled());

    std::fs::write(
        dir.path().join("config.toon"),
        "developerConsole:\n  enabled: false\ndevMode: true\n",
    )
    .unwrap();
    assert!(load_or_create_config(dir.path()).unwrap().dev_mode);
}

/// Nesting `devMode` under `developerConsole` is the reported mistake: it must load, and it must be
/// reported, because the setting silently does nothing otherwise.
#[test]
fn config_toon_reports_dev_mode_nested_under_developer_console_as_unknown() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("config.toon"),
        "developerConsole:\n  enabled: false\n  devMode: true\n",
    )
    .unwrap();
    let cfg = load_or_create_config(dir.path()).expect("unknown keys must not fail the load");
    assert!(!cfg.dev_mode, "a nested devMode does not enable dev mode");
    assert!(
        cfg.unknown_config_keys
            .contains(&"developerConsole.devMode".to_string()),
        "expected the nested key to be reported, got {:?}",
        cfg.unknown_config_keys
    );
}

/// A root-level typo loads with defaults and is reported, instead of aborting the loader before the
/// console exists.
#[test]
fn config_toon_reports_unknown_root_keys_without_failing() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("config.toon"),
        "developerConsole:\n  enabled: false\ndevModeTypo: true\n",
    )
    .unwrap();
    let cfg = load_or_create_config(dir.path()).unwrap();
    assert_eq!(cfg.unknown_config_keys, vec!["devModeTypo".to_string()]);
}

/// The seeded file declares the automation scope explicitly so the security switch is discoverable,
/// and an absent table keeps it off.
#[test]
fn config_toon_parses_the_automation_sandbox_scope() {
    let seeded = default_config_text().expect("default config serializes");
    assert!(
        seeded.contains("automation:"),
        "the seeded config.toon must declare the opt-in automation scope: {seeded}"
    );
    let seeded_cfg = LoaderConfig::from_toon(&seeded).unwrap();
    assert!(!seeded_cfg.automation.sandbox);
    assert_eq!(seeded_cfg.automation.region_id, None);

    let absent = LoaderConfig::from_toon("developerConsole:\n  enabled: false\n").unwrap();
    assert!(!absent.automation.sandbox);
    assert_eq!(absent.automation.city_uid, None);

    let enabled = LoaderConfig::from_toon(
        "developerConsole:\n  enabled: false\nautomation:\n  sandbox: true\n  regionId: 6\n  cityId: 34\n  cityUid: 1026\n",
    )
    .unwrap();
    assert!(enabled.automation.sandbox);
    assert_eq!(enabled.automation.region_id, NonZeroU32::new(6));
    assert_eq!(enabled.automation.city_id, NonZeroU32::new(34));
    assert_eq!(enabled.automation.city_uid, NonZeroU32::new(1026));

    let snake_case = LoaderConfig::from_toon(
        "developerConsole:\n  enabled: false\nautomation:\n  sandbox: true\n  region_id: 6\n  city_id: 34\n  city_uid: 1026\n",
    )
    .unwrap();
    assert_eq!(snake_case.automation, enabled.automation);

    // A staged target next to an explicit `sandbox: false` stays valid; only an armed, incomplete
    // scope is an error.
    let staged = LoaderConfig::from_toon(
        "developerConsole:\n  enabled: false\nautomation:\n  sandbox: false\n  regionId: 6\n  cityId: 34\n  cityUid: 1026\n",
    )
    .unwrap();
    assert!(!staged.automation.sandbox);
    assert_eq!(staged.automation.city_uid, NonZeroU32::new(1026));

    let toml = LoaderConfig::from_toml(
        "[automation]\nsandbox = true\nregionId = 6\ncityId = 34\ncityUid = 1026\n",
    )
    .unwrap();
    assert_eq!(toml.automation, enabled.automation);
}

/// The automation table authorizes game mutations, so it is strict: an unknown field fails the load,
/// an armed scope must name a complete city, and zero is not an identifier.
#[test]
fn config_toon_rejects_unknown_or_incomplete_automation_scope() {
    let unknown_field =
        "developerConsole:\n  enabled: false\nautomation:\n  sandbox: true\n  region: 6\n";
    assert!(matches!(
        LoaderConfig::from_toon(unknown_field),
        Err(FormatError::Toon(_))
    ));

    let incomplete = "developerConsole:\n  enabled: false\nautomation:\n  sandbox: true\n";
    let error = LoaderConfig::from_toon(incomplete).unwrap_err();
    assert!(
        matches!(&error, FormatError::ConfigValidation(message) if message.contains("automation.sandbox")),
        "expected an automation validation error, got {error:?}"
    );

    let zero_identifier = "developerConsole:\n  enabled: false\nautomation:\n  sandbox: true\n  regionId: 6\n  cityId: 0\n  cityUid: 1026\n";
    assert!(matches!(
        LoaderConfig::from_toon(zero_identifier),
        Err(FormatError::Toon(_))
    ));

    assert!(matches!(
        LoaderConfig::from_toml("[automation]\nsandbox = true\nregion = 6\n"),
        Err(FormatError::ConfigParse(_))
    ));
    assert!(matches!(
        LoaderConfig::from_toml("[automation]\nsandbox = true\n"),
        Err(FormatError::ConfigValidation(_))
    ));
}

/// `sandboxClass` admits the Sandbox class only when armed with `sandbox: true` and no identifiers.
#[test]
fn config_toon_supports_the_sandbox_class_allowance() {
    assert!(
        !LoaderConfig::from_toon(&default_config_text().expect("default config serializes"))
            .unwrap()
            .automation
            .sandbox_class
    );
    assert!(
        !default_config_text()
            .expect("default config serializes")
            .contains("sandboxClass"),
        "the seeded file stays unchanged while the new key is at its default"
    );

    let class = LoaderConfig::from_toon(
        "developerConsole:\n  enabled: false\nautomation:\n  sandbox: true\n  sandboxClass: true\n",
    )
    .unwrap();
    assert!(class.automation.sandbox);
    assert!(class.automation.sandbox_class);
    assert_eq!(class.automation.region_id, None);

    let snake = LoaderConfig::from_toon(
        "developerConsole:\n  enabled: false\nautomation:\n  sandbox: true\n  sandbox_class: true\n",
    )
    .unwrap();
    assert_eq!(snake.automation, class.automation);

    let toml =
        LoaderConfig::from_toml("[automation]\nsandbox = true\nsandboxClass = true\n").unwrap();
    assert_eq!(toml.automation, class.automation);

    // Explicit identifiers still narrow the scope even when the class allowance is set.
    let narrowed = LoaderConfig::from_toon(
        "developerConsole:\n  enabled: false\nautomation:\n  sandbox: true\n  sandboxClass: true\n  regionId: 6\n  cityId: 34\n  cityUid: 1026\n",
    )
    .unwrap();
    assert!(narrowed.automation.sandbox_class);
    assert_eq!(narrowed.automation.region_id, NonZeroU32::new(6));
    assert_eq!(narrowed.automation.city_id, NonZeroU32::new(34));
    assert_eq!(narrowed.automation.city_uid, NonZeroU32::new(1026));

    // `sandboxClass` without an armed scope is a strict load error, including with staged ids.
    for invalid in [
        "developerConsole:\n  enabled: false\nautomation:\n  sandbox: false\n  sandboxClass: true\n",
        "developerConsole:\n  enabled: false\nautomation:\n  sandbox: false\n  sandboxClass: true\n  regionId: 6\n  cityId: 34\n  cityUid: 1026\n",
        "developerConsole:\n  enabled: false\nautomation:\n  sandboxClass: true\n",
        "developerConsole:\n  enabled: false\nautomation:\n  sandboxClass: true\n  regionId: 6\n  cityId: 34\n  cityUid: 1026\n",
    ] {
        let error = LoaderConfig::from_toon(invalid).unwrap_err();
        assert!(
            matches!(&error, FormatError::ConfigValidation(message) if message.contains("sandboxClass")),
            "expected a sandboxClass validation error for {invalid:?}, got {error:?}"
        );
    }
    assert!(matches!(
        LoaderConfig::from_toml("[automation]\nsandbox = false\nsandboxClass = true\n"),
        Err(FormatError::ConfigValidation(_))
    ));

    // Partial identifiers never combine with the class allowance into a wider scope.
    for invalid in [
        "developerConsole:\n  enabled: false\nautomation:\n  sandbox: true\n  sandboxClass: true\n  regionId: 6\n",
        "developerConsole:\n  enabled: false\nautomation:\n  sandbox: true\n  sandboxClass: true\n  cityId: 34\n  cityUid: 1026\n",
    ] {
        let error = LoaderConfig::from_toon(invalid).unwrap_err();
        assert!(
            matches!(&error, FormatError::ConfigValidation(message) if message.contains("automation.sandbox")),
            "expected an automation validation error for {invalid:?}, got {error:?}"
        );
    }

    // Unknown fields inside the table remain strict.
    assert!(matches!(
        LoaderConfig::from_toon(
            "developerConsole:\n  enabled: false\nautomation:\n  sandbox: true\n  sandboxClasses: true\n",
        ),
        Err(FormatError::Toon(_))
    ));
}

/// A valid automation table is a known root key, not an "ignored key" warning.
#[test]
fn config_toon_loads_a_valid_automation_table_without_unknown_key_warnings() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("config.toon"),
        "developerConsole:\n  enabled: false\nautomation:\n  sandbox: true\n  regionId: 6\n  cityId: 34\n  cityUid: 1026\n",
    )
    .unwrap();
    let cfg = load_or_create_config(dir.path()).unwrap();
    assert!(cfg.automation.sandbox);
    assert!(
        cfg.unknown_config_keys.is_empty(),
        "{:?}",
        cfg.unknown_config_keys
    );
}

/// `mcp` is retired: an old config that still carries it loads, the
/// table is reported as an unknown root key and ignored, and the armed `automation` scope is the
/// single source of truth for the `session.mutate` grant.
#[test]
fn config_toon_retires_mcp_table_and_derives_the_grant_from_automation() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("config.toon"),
        "developerConsole:\n  enabled: false\nautomation:\n  sandbox: true\n  regionId: 6\n  cityId: 34\n  cityUid: 1026\nmcp:\n  allowGameActions: true\n",
    )
    .unwrap();
    let legacy = load_or_create_config(dir.path()).unwrap();
    assert!(legacy.automation.is_armed());
    assert_eq!(legacy.automation.city_uid, NonZeroU32::new(1026));
    assert_eq!(
        legacy.unknown_config_keys,
        vec!["mcp".to_string()],
        "the retired mcp table is an ignored unknown root key, not a functional grant"
    );

    // The documented config (automation only) loads clean and arms the same grant.
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("config.toon"),
        "developerConsole:\n  enabled: false\nautomation:\n  sandbox: true\n  regionId: 6\n  cityId: 34\n  cityUid: 1026\n",
    )
    .unwrap();
    let clean = load_or_create_config(dir.path()).unwrap();
    assert!(clean.automation.is_armed());
    assert!(
        clean.unknown_config_keys.is_empty(),
        "{:?}",
        clean.unknown_config_keys
    );

    // The retired table has no schema of its own anymore: even a malformed/odd value is ignored
    // as part of the unknown root key, and the strict `automation` table still fails on typos.
    assert!(LoaderConfig::from_toon("developerConsole:\n  enabled: false\nmcp: true\n").is_ok());
    assert!(matches!(
        LoaderConfig::from_toon(
            "developerConsole:\n  enabled: false\nautomation:\n  sandbox: true\n  region: 6\n",
        ),
        Err(FormatError::Toon(_))
    ));
    assert!(matches!(
        LoaderConfig::from_toml("[mcp]\nallowGameActions = true\n"),
        Err(FormatError::ConfigParse(_))
    ));

    // The seeded file does not advertise the retired table.
    assert!(
        !default_config_text()
            .expect("default config serializes")
            .contains("mcp:")
    );
}

/// The public predicate the MCP module mirrors: only a valid, armed `automation` scope grants
/// `session.mutate`; `sandbox: false` (even with staged ids) and the absent table do not.
#[test]
fn automation_is_armed_predicate_matches_the_scope_validation() {
    let exact = LoaderConfig::from_toon(
        "developerConsole:\n  enabled: false\nautomation:\n  sandbox: true\n  regionId: 6\n  cityId: 34\n  cityUid: 1026\n",
    )
    .unwrap();
    assert!(exact.automation.is_armed());

    let class = LoaderConfig::from_toon(
        "developerConsole:\n  enabled: false\nautomation:\n  sandbox: true\n  sandboxClass: true\n",
    )
    .unwrap();
    assert!(class.automation.is_armed());

    let absent = LoaderConfig::from_toon("developerConsole:\n  enabled: false\n").unwrap();
    assert!(!absent.automation.is_armed());
    assert!(
        !LoaderConfig::from_toon(&default_config_text().expect("default config serializes"))
            .unwrap()
            .automation
            .is_armed()
    );

    let staged = LoaderConfig::from_toon(
        "developerConsole:\n  enabled: false\nautomation:\n  sandbox: false\n  regionId: 6\n  cityId: 34\n  cityUid: 1026\n",
    )
    .unwrap();
    assert!(!staged.automation.is_armed());
}

/// The strict `automation` table adds the consent-prompt switch (default on once
/// armed) and timeout (10..=600, default 120); the seeded file keeps the defaults implicit.
#[test]
fn config_toon_automation_prompt_keys_default_and_validate_strictly() {
    let seeded = default_config_text().expect("default config serializes");
    assert!(!seeded.contains("allowPromptOutsideScope"), "{seeded}");
    assert!(!seeded.contains("promptTimeoutSeconds"), "{seeded}");
    let defaults = LoaderConfig::from_toon(&seeded).unwrap();
    assert!(defaults.automation.allow_prompt_outside_scope);
    assert_eq!(defaults.automation.prompt_timeout_seconds, 120);
    assert!(
        !defaults.automation.allows_prompt_outside_scope(),
        "an unarmed table never prompts"
    );

    let armed = LoaderConfig::from_toon(
        "developerConsole:\n  enabled: false\nautomation:\n  sandbox: true\n  regionId: 6\n  cityId: 34\n  cityUid: 1026\n  promptTimeoutSeconds: 30\n",
    )
    .unwrap();
    assert!(armed.automation.allows_prompt_outside_scope());
    assert_eq!(armed.automation.prompt_timeout_seconds, 30);
    assert!(armed.automation.allow_prompt_outside_scope);

    let disabled = LoaderConfig::from_toon(
        "developerConsole:\n  enabled: false\nautomation:\n  sandbox: true\n  sandboxClass: true\n  allowPromptOutsideScope: false\n",
    )
    .unwrap();
    assert!(disabled.automation.is_armed());
    assert!(!disabled.automation.allow_prompt_outside_scope);
    assert!(!disabled.automation.allows_prompt_outside_scope());

    // snake_case and the design's `promptOutsideScope` spelling are accepted aliases.
    let snake = LoaderConfig::from_toon(
        "developerConsole:\n  enabled: false\nautomation:\n  sandbox: true\n  sandbox_class: true\n  allow_prompt_outside_scope: false\n  prompt_timeout_seconds: 600\n",
    )
    .unwrap();
    assert!(!snake.automation.allow_prompt_outside_scope);
    assert_eq!(snake.automation.prompt_timeout_seconds, 600);
    let alias = LoaderConfig::from_toon(
        "developerConsole:\n  enabled: false\nautomation:\n  sandbox: true\n  sandboxClass: true\n  promptOutsideScope: false\n  promptTimeoutSeconds: 10\n",
    )
    .unwrap();
    assert!(!alias.automation.allow_prompt_outside_scope);
    assert_eq!(alias.automation.prompt_timeout_seconds, 10);

    let toml = LoaderConfig::from_toml(
        "[automation]\nsandbox = true\nsandboxClass = true\nallowPromptOutsideScope = false\npromptTimeoutSeconds = 60\n",
    )
    .unwrap();
    assert!(!toml.automation.allow_prompt_outside_scope);
    assert_eq!(toml.automation.prompt_timeout_seconds, 60);

    // Strictness: unknown fields and wrong types still fail the TOON load; out-of-range timeouts
    // fail validation on both paths.
    for invalid in [
        "developerConsole:\n  enabled: false\nautomation:\n  sandbox: true\n  sandboxClass: true\n  promptTimeouts: 30\n",
        "developerConsole:\n  enabled: false\nautomation:\n  sandbox: true\n  sandboxClass: true\n  promptTimeoutSeconds: \"120\"\n",
        "developerConsole:\n  enabled: false\nautomation:\n  sandbox: true\n  sandboxClass: true\n  allowPromptOutsideScope: 1\n",
    ] {
        assert!(
            matches!(LoaderConfig::from_toon(invalid), Err(FormatError::Toon(_))),
            "expected strict TOON rejection for {invalid:?}"
        );
    }
    for invalid in [
        "developerConsole:\n  enabled: false\nautomation:\n  sandbox: true\n  sandboxClass: true\n  promptTimeoutSeconds: 9\n",
        "developerConsole:\n  enabled: false\nautomation:\n  sandbox: true\n  sandboxClass: true\n  promptTimeoutSeconds: 601\n",
    ] {
        let error = LoaderConfig::from_toon(invalid).unwrap_err();
        assert!(
            matches!(&error, FormatError::ConfigValidation(message) if message.contains("promptTimeoutSeconds")),
            "expected a timeout validation error for {invalid:?}, got {error:?}"
        );
    }
    assert!(matches!(
        LoaderConfig::from_toml(
            "[automation]\nsandbox = true\nsandboxClass = true\npromptTimeoutSeconds = 9\n"
        ),
        Err(FormatError::ConfigValidation(_))
    ));
    assert!(matches!(
        LoaderConfig::from_toml(
            "[automation]\nsandbox = true\nsandboxClass = true\npromptTimeoutSeconds = 601\n"
        ),
        Err(FormatError::ConfigValidation(_))
    ));
}

#[test]
fn parses_console_mute_rules_in_camel_and_snake_case_and_rejects_malformed_rules() {
    let tabular = LoaderConfig::from_toon(
        "developerConsole:\n  enabled: true\n  mute[1]{source,module,textPrefix}:\n    GAME,EAWebKit::GameEvent,ReceiveGameEventFromClient(\n",
    )
    .expect("camelCase tabular mute rule parses");
    let rule = &tabular.developer_console.mute[0];
    assert_eq!(rule.source, Some(LogSourceType::Game));
    assert_eq!(rule.module.as_deref(), Some("EAWebKit::GameEvent"));
    assert_eq!(
        rule.text_prefix.as_deref(),
        Some("ReceiveGameEventFromClient(")
    );
    assert_eq!(rule.levels, None);
    assert!(!tabular.developer_console.mute_in_file);

    let snake = LoaderConfig::from_toon(
        "developerConsole:\n  enabled: true\n  mute_in_file: true\n  mute[1]:\n    - source: GAME\n      module: EAWebKit::GameEvent\n      text_prefix: ReceiveGameEventFromClient(\n      levels[2]: debug,info\n",
    )
    .expect("snake_case list mute rule parses");
    let rule = &snake.developer_console.mute[0];
    assert_eq!(rule.source, Some(LogSourceType::Game));
    assert_eq!(
        rule.text_prefix.as_deref(),
        Some("ReceiveGameEventFromClient(")
    );
    assert_eq!(rule.levels, Some(vec![LogLevel::Debug, LogLevel::Info]));
    assert!(snake.developer_console.mute_in_file);

    // Unknown fields directly under `developerConsole` still warn instead of failing the load.
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("config.toon"),
        "developerConsole:\n  enabled: true\n  muteTypo: 1\n",
    )
    .unwrap();
    let warned = load_or_create_config(dir.path()).unwrap();
    assert!(
        warned
            .unknown_config_keys
            .contains(&"developerConsole.muteTypo".to_string())
    );

    // A malformed rule fails the parse, naming the offending field.
    let unknown_field = LoaderConfig::from_toon(
        "developerConsole:\n  enabled: true\n  mute[1]{source,modul}:\n    GAME,EAWebKit::GameEvent\n",
    )
    .unwrap_err()
    .to_string();
    assert!(unknown_field.contains("modul"), "{unknown_field}");

    let empty_rule = LoaderConfig::from_toon(
        "developerConsole:\n  enabled: true\n  mute[1]:\n    - levels[1]: debug\n",
    )
    .unwrap_err()
    .to_string();
    assert!(empty_rule.contains("at least one of"), "{empty_rule}");

    let empty_prefix = LoaderConfig::from_toon(
        "developerConsole:\n  enabled: true\n  mute[1]:\n    - textPrefix: \"\"\n",
    )
    .unwrap_err()
    .to_string();
    assert!(
        empty_prefix.contains("textPrefix") && empty_prefix.contains("must not be empty"),
        "{empty_prefix}"
    );

    let mut oversized =
        String::from("developerConsole:\n  enabled: true\n  mute[1]{textPrefix}:\n    ");
    oversized.push_str(&"x".repeat(65));
    oversized.push('\n');
    let oversized_error = LoaderConfig::from_toon(&oversized).unwrap_err().to_string();
    assert!(
        oversized_error.contains("at most 64 bytes"),
        "{oversized_error}"
    );

    let mut too_many = String::from("developerConsole:\n  enabled: true\n");
    too_many.push_str(&format!(
        "  mute[{}]{{textPrefix}}:\n",
        MAX_CONSOLE_MUTE_RULES + 1
    ));
    for index in 0..=MAX_CONSOLE_MUTE_RULES {
        too_many.push_str(&format!("    prefix{index}\n"));
    }
    let too_many_error = LoaderConfig::from_toon(&too_many).unwrap_err().to_string();
    assert!(
        too_many_error.contains("at most 32 rules"),
        "{too_many_error}"
    );

    let bad_level = LoaderConfig::from_toon(
        "developerConsole:\n  enabled: true\n  mute[1]:\n    - textPrefix: spam\n      levels[1]: warn\n",
    )
    .unwrap_err()
    .to_string();
    assert!(bad_level.contains("debug and info"), "{bad_level}");
}
