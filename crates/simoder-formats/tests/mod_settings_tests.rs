//! Integration tests for per-mod settings persistence, schema validation, isolation, and path safety.
#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde_json::{Map, Value, json};
use tempfile::tempdir;

use simoder_formats::mod_settings::{
    MOD_SETTINGS_DIR_NAME, MOD_SETTINGS_FILE_NAME, MOD_SETTINGS_MAX_BYTES, MOD_SETTINGS_MAX_DEPTH,
    MOD_SETTINGS_MAX_KEYS, MOD_SETTINGS_MAX_MOD_ID_BYTES, ModSettingsError, ModSettingsFieldKind,
    ModSettingsFieldSpec, ModSettingsObject, ModSettingsSchema, load_mod_settings,
    mod_settings_file_path, patch_mod_settings, reset_mod_settings, save_mod_settings,
    validate_mod_settings_id,
};

fn obj(pairs: &[(&str, Value)]) -> ModSettingsObject {
    let mut map = Map::new();
    for (k, v) in pairs {
        map.insert((*k).to_owned(), v.clone());
    }
    map
}

fn field(kind: ModSettingsFieldKind) -> ModSettingsFieldSpec {
    ModSettingsFieldSpec {
        kind,
        required: false,
        default: None,
        min: None,
        max: None,
        max_length: None,
        allowed_values: None,
    }
}

fn schema(fields: &[(&str, ModSettingsFieldSpec)]) -> ModSettingsSchema {
    let mut map = BTreeMap::new();
    for (k, v) in fields {
        map.insert((*k).to_owned(), v.clone());
    }
    ModSettingsSchema {
        deny_unknown_fields: true,
        fields: map,
    }
}

fn settings_path(root: &Path, mod_id: &str) -> std::path::PathBuf {
    root.join(MOD_SETTINGS_DIR_NAME)
        .join(mod_id)
        .join(MOD_SETTINGS_FILE_NAME)
}

#[test]
fn round_trip_save_load_patch_reset_toon_nested_shape() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let mod_id = "mcp.mod";
    let nested = json!({
        "transport": "http",
        "http": { "bind": "127.0.0.1:47391" }
    });
    let initial = obj(&[("mcp", nested.clone()), ("enabled", json!(true))]);

    let written = save_mod_settings(root, mod_id, &initial, None).unwrap();
    assert!(written > 0);
    let path = settings_path(root, mod_id);
    assert_eq!(path, mod_settings_file_path(root, mod_id).unwrap());
    assert!(path.is_file());
    let raw = fs::read_to_string(&path).unwrap();
    assert!(
        raw.contains("mcp"),
        "TOON document should contain mcp key: {raw}"
    );

    let loaded = load_mod_settings(root, mod_id, None).unwrap();
    assert!(loaded.exists);
    assert_eq!(loaded.mod_id, mod_id);
    assert_eq!(loaded.values, initial);

    let patched = patch_mod_settings(
        root,
        mod_id,
        &obj(&[("enabled", Value::Null), ("extra", json!(7))]),
        None,
    )
    .unwrap();
    assert!(!patched.contains_key("enabled"));
    assert_eq!(patched.get("extra"), Some(&json!(7)));
    assert_eq!(patched.get("mcp"), Some(&nested));

    let reloaded = load_mod_settings(root, mod_id, None).unwrap();
    assert_eq!(reloaded.values, patched);

    assert!(reset_mod_settings(root, mod_id).unwrap());
    assert!(!path.exists());
    assert!(!reset_mod_settings(root, mod_id).unwrap());
}

#[test]
fn missing_file_returns_defaults_without_creating_paths() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    let empty = load_mod_settings(root, "mod.alpha", None).unwrap();
    assert!(!empty.exists);
    assert!(empty.values.is_empty());

    let mut spec = field(ModSettingsFieldKind::Integer);
    spec.default = Some(json!(42));
    let schema = schema(&[("port", spec)]);
    let with_defaults = load_mod_settings(root, "mod.alpha", Some(&schema)).unwrap();
    assert!(!with_defaults.exists);
    assert_eq!(with_defaults.values.get("port"), Some(&json!(42)));

    assert!(!root.join(MOD_SETTINGS_DIR_NAME).exists());
    assert!(!settings_path(root, "mod.alpha").exists());
}

#[test]
fn strict_isolation_between_mods() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    save_mod_settings(root, "mod.alpha", &obj(&[("a", json!(1))]), None).unwrap();
    save_mod_settings(root, "mod.beta", &obj(&[("b", json!(2))]), None).unwrap();

    patch_mod_settings(root, "mod.alpha", &obj(&[("a", json!(10))]), None).unwrap();
    let beta = load_mod_settings(root, "mod.beta", None).unwrap();
    assert_eq!(beta.values, obj(&[("b", json!(2))]));

    reset_mod_settings(root, "mod.alpha").unwrap();
    let beta_after = load_mod_settings(root, "mod.beta", None).unwrap();
    assert!(beta_after.exists);
    assert_eq!(beta_after.values, obj(&[("b", json!(2))]));
    let alpha_after = load_mod_settings(root, "mod.alpha", None).unwrap();
    assert!(!alpha_after.exists);
}

#[test]
fn mod_id_allowlist_rejects_unsafe_ids() {
    let long = "a".repeat(MOD_SETTINGS_MAX_MOD_ID_BYTES + 1);
    let bad = [
        "",
        "../escape",
        "a/b",
        "a\\b",
        ".hidden",
        "trailing.",
        "a..b",
        "CON",
        "nul.txt",
        "COM1",
        long.as_str(),
    ];
    for id in bad {
        assert!(
            matches!(
                validate_mod_settings_id(id),
                Err(ModSettingsError::InvalidModId(_))
            ),
            "expected InvalidModId for {id:?}"
        );
    }
    assert!(validate_mod_settings_id("mod.alpha").is_ok());
    assert!(validate_mod_settings_id("mod_beta-1").is_ok());
}

#[test]
fn schema_validation_rejects_bad_values_without_clobbering() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let mod_id = "mod.schema";

    let mut port = field(ModSettingsFieldKind::Integer);
    port.min = Some(1.0);
    port.max = Some(65535.0);
    port.default = Some(json!(8080));

    let mut name = field(ModSettingsFieldKind::String);
    name.max_length = Some(8);
    name.default = Some(json!("ok"));

    let mut mode = field(ModSettingsFieldKind::String);
    mode.allowed_values = Some(vec![json!("fast"), json!("safe")]);
    mode.default = Some(json!("safe"));

    let mut required = field(ModSettingsFieldKind::Bool);
    required.required = true;

    let schema = schema(&[
        ("port", port),
        ("name", name),
        ("mode", mode),
        ("required", required),
    ]);

    let valid = obj(&[
        ("port", json!(8080)),
        ("name", json!("ok")),
        ("mode", json!("safe")),
        ("required", json!(true)),
    ]);
    save_mod_settings(root, mod_id, &valid, Some(&schema)).unwrap();
    let path = settings_path(root, mod_id);
    let before = fs::read(&path).unwrap();

    let cases: Vec<ModSettingsObject> = vec![
        obj(&[("unknown", json!(1))]),
        obj(&[("port", json!("not-int"))]),
        obj(&[("port", json!(0))]),
        obj(&[("port", json!(70000))]),
        obj(&[("name", json!("too-long-name"))]),
        obj(&[("mode", json!("turbo"))]),
        obj(&[
            ("port", json!(8080)),
            ("name", json!("ok")),
            ("mode", json!("safe")),
        ]),
    ];
    for bad in cases {
        let err = save_mod_settings(root, mod_id, &bad, Some(&schema)).unwrap_err();
        assert!(
            matches!(err, ModSettingsError::SchemaViolation(_)),
            "unexpected error: {err:?}"
        );
        assert_eq!(
            fs::read(&path).unwrap(),
            before,
            "existing settings.toon must not be clobbered"
        );
    }

    let loaded = load_mod_settings(root, mod_id, Some(&schema)).unwrap();
    assert_eq!(loaded.values, valid);
}

#[test]
fn schema_dto_rejects_unknown_fields() {
    let json = json!({
        "denyUnknownFields": true,
        "fields": {},
        "unexpected": 1
    });
    let result: Result<ModSettingsSchema, _> = serde_json::from_value(json);
    assert!(result.is_err());
}

#[test]
fn size_depth_and_key_limits_rejected_without_corruption() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let mod_id = "mod.limits";

    save_mod_settings(root, mod_id, &obj(&[("keep", json!(true))]), None).unwrap();
    let path = settings_path(root, mod_id);
    let before = fs::read(&path).unwrap();

    let big = obj(&[("blob", json!("x".repeat(MOD_SETTINGS_MAX_BYTES + 1)))]);
    let err = save_mod_settings(root, mod_id, &big, None).unwrap_err();
    assert!(
        matches!(err, ModSettingsError::SizeLimitExceeded { .. }),
        "unexpected: {err:?}"
    );

    let mut deep = json!(1);
    for _ in 0..=MOD_SETTINGS_MAX_DEPTH {
        deep = json!({ "n": deep });
    }
    let err = save_mod_settings(root, mod_id, &obj(&[("deep", deep)]), None).unwrap_err();
    assert!(
        matches!(err, ModSettingsError::SchemaViolation(_)),
        "unexpected: {err:?}"
    );

    let mut many = Map::new();
    for i in 0..=MOD_SETTINGS_MAX_KEYS {
        many.insert(format!("k{i}"), json!(i));
    }
    let err = save_mod_settings(root, mod_id, &many, None).unwrap_err();
    assert!(
        matches!(err, ModSettingsError::SchemaViolation(_)),
        "unexpected: {err:?}"
    );

    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn rejects_symlink_or_non_directory_components() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    // A regular file where the mod-settings directory should be.
    fs::write(root.join(MOD_SETTINGS_DIR_NAME), b"not a dir").unwrap();
    let err = load_mod_settings(root, "mod.alpha", None).unwrap_err();
    assert!(
        matches!(err, ModSettingsError::PathSafety(_)),
        "unexpected: {err:?}"
    );

    // A regular file where the per-mod directory should be.
    let dir2 = tempdir().unwrap();
    let root2 = dir2.path();
    fs::create_dir_all(root2.join(MOD_SETTINGS_DIR_NAME)).unwrap();
    fs::write(
        root2.join(MOD_SETTINGS_DIR_NAME).join("mod.alpha"),
        b"not a dir",
    )
    .unwrap();
    let err = load_mod_settings(root2, "mod.alpha", None).unwrap_err();
    assert!(
        matches!(err, ModSettingsError::PathSafety(_)),
        "unexpected: {err:?}"
    );

    // Symlinked settings file, when the OS permits creating symlinks.
    let dir3 = tempdir().unwrap();
    let root3 = dir3.path();
    let mod_dir = root3.join(MOD_SETTINGS_DIR_NAME).join("mod.alpha");
    fs::create_dir_all(&mod_dir).unwrap();
    let target = root3.join("target.toon");
    fs::write(&target, b"a: 1\n").unwrap();
    #[cfg(windows)]
    let symlink_created =
        std::os::windows::fs::symlink_file(&target, mod_dir.join(MOD_SETTINGS_FILE_NAME)).is_ok();
    #[cfg(unix)]
    let symlink_created =
        std::os::unix::fs::symlink(&target, mod_dir.join(MOD_SETTINGS_FILE_NAME)).is_ok();
    if symlink_created {
        let err = load_mod_settings(root3, "mod.alpha", None).unwrap_err();
        assert!(
            matches!(err, ModSettingsError::PathSafety(_)),
            "unexpected: {err:?}"
        );
    }
}

#[test]
fn configurable_key_limit_allows_larger_settings_objects() {
    use simoder_formats::mod_settings::{
        ModSettingsLimits, validate_settings_object, validate_settings_object_with_limits,
    };
    let mut many = Map::new();
    for i in 0..=MOD_SETTINGS_MAX_KEYS {
        many.insert(format!("k{i}"), json!(i));
    }
    assert!(validate_settings_object(&many).is_err());
    validate_settings_object_with_limits(&many, ModSettingsLimits::from_values(Some("1024")))
        .unwrap();
    assert_eq!(ModSettingsLimits::from_values(Some("0")).max_keys, 1);
    assert_eq!(
        ModSettingsLimits::from_values(Some("999999999")).max_keys,
        65_536
    );
    assert_eq!(
        ModSettingsLimits::from_values(None).max_keys,
        MOD_SETTINGS_MAX_KEYS
    );
}
