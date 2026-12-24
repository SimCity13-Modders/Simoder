//! Single-owner per-mod settings persistence under `<data_root>/mod-settings/<modId>/settings.toon`.
//!
//! Each mod owns exactly one strict TOON object document at the document root (for example
//! `mcp: { transport: "http" }`). Writes go through [`crate::persist::write_atomic`] and reads
//! through [`crate::persist::load_strict_toon`], so symbolic links and Windows reparse points are
//! rejected on every path component and a crashed write can never leave a half-written file.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde_json::{Map, Value};

use crate::persist::{load_strict_toon, reject_reparse_or_symlink, write_atomic};
use crate::toon::{TOON_MAX_FILE_BYTES, toon_to_string};

/// Directory under the data root that holds one subdirectory per mod.
pub const MOD_SETTINGS_DIR_NAME: &str = "mod-settings";
/// File name of the per-mod settings document.
pub const MOD_SETTINGS_FILE_NAME: &str = "settings.toon";
/// Maximum encoded byte size of a single per-mod settings document (64 KiB).
pub const MOD_SETTINGS_MAX_BYTES: usize = 64 * 1024;
/// Maximum nesting depth accepted for a settings object.
pub const MOD_SETTINGS_MAX_DEPTH: usize = 16;
/// Default maximum total number of keys accepted across the whole settings tree. Overridable
/// with [`MOD_SETTINGS_MAX_KEYS_ENV`] (safety ceiling [`MOD_SETTINGS_MAX_KEYS_CEILING`]).
pub const MOD_SETTINGS_MAX_KEYS: usize = 256;
/// Maximum byte length of a mod identifier.
pub const MOD_SETTINGS_MAX_MOD_ID_BYTES: usize = 128;
/// Environment override for [`ModSettingsLimits::max_keys`].
pub const MOD_SETTINGS_MAX_KEYS_ENV: &str = "SIMODER_MOD_SETTINGS_MAX_KEYS";
/// Safety ceiling for a configured settings key count (`65 536`).
pub const MOD_SETTINGS_MAX_KEYS_CEILING: usize = 65_536;

/// Effective count limits for mod settings validation in this process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModSettingsLimits {
    /// Maximum total number of keys across the whole settings tree.
    pub max_keys: usize,
}

impl Default for ModSettingsLimits {
    fn default() -> Self {
        Self {
            max_keys: MOD_SETTINGS_MAX_KEYS,
        }
    }
}

impl ModSettingsLimits {
    /// Resolve limits from an explicit override string; absent or invalid values use the
    /// default and accepted values clamp to `1..=MOD_SETTINGS_MAX_KEYS_CEILING`.
    pub fn from_values(max_keys: Option<&str>) -> Self {
        Self {
            max_keys: max_keys
                .and_then(|raw| raw.trim().parse::<usize>().ok())
                .map_or(MOD_SETTINGS_MAX_KEYS, |value| {
                    value.clamp(1, MOD_SETTINGS_MAX_KEYS_CEILING)
                }),
        }
    }

    /// Resolve limits from the process environment.
    pub fn from_env() -> Self {
        let max_keys = std::env::var(MOD_SETTINGS_MAX_KEYS_ENV).ok();
        Self::from_values(max_keys.as_deref())
    }
}

/// Effective process-lifetime mod settings limits (environment read once).
pub fn mod_settings_limits() -> ModSettingsLimits {
    static LIMITS: OnceLock<ModSettingsLimits> = OnceLock::new();
    *LIMITS.get_or_init(ModSettingsLimits::from_env)
}

/// Dynamic settings object stored at the root of a mod's `settings.toon`.
pub type ModSettingsObject = Map<String, Value>;

/// Errors returned by the per-mod settings store.
#[derive(Debug, thiserror::Error)]
pub enum ModSettingsError {
    /// The mod identifier is empty, too long, or contains unsafe characters.
    #[error("invalid mod settings id: {0}")]
    InvalidModId(String),
    /// A path component is a symbolic link, a reparse point, or has the wrong file type.
    #[error("unsafe mod settings path: {0}")]
    PathSafety(String),
    /// The encoded document exceeds the configured byte ceiling.
    #[error("mod settings document is {actual} bytes, exceeding the {max} byte limit")]
    SizeLimitExceeded {
        /// Actual encoded size in bytes.
        actual: usize,
        /// Configured maximum size in bytes.
        max: usize,
    },
    /// The document does not satisfy the structural or author-declared schema rules.
    #[error("mod settings schema violation: {0}")]
    SchemaViolation(String),
    /// Failure decoding the underlying TOON document.
    #[error(transparent)]
    Format(#[from] crate::FormatError),
    /// Filesystem I/O failure.
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// Validate a mod identifier used as a single path component.
///
/// The identifier must be non-empty, at most [`MOD_SETTINGS_MAX_MOD_ID_BYTES`] bytes, ASCII
/// `[A-Za-z0-9._-]`, must not start or end with `.`, must not contain `..`, and must not be a
/// Windows reserved device name (`CON`, `PRN`, `AUX`, `NUL`, `COM1`..=`COM9`, `LPT1`..=`LPT9`).
///
/// # Errors
///
/// Returns [`ModSettingsError::InvalidModId`] when any rule is violated.
pub fn validate_mod_settings_id(mod_id: &str) -> Result<(), ModSettingsError> {
    if mod_id.is_empty() {
        return Err(ModSettingsError::InvalidModId(
            "mod id must not be empty".into(),
        ));
    }
    if mod_id.len() > MOD_SETTINGS_MAX_MOD_ID_BYTES {
        return Err(ModSettingsError::InvalidModId(format!(
            "mod id exceeds {MOD_SETTINGS_MAX_MOD_ID_BYTES} bytes"
        )));
    }
    if !mod_id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(ModSettingsError::InvalidModId(format!(
            "mod id '{mod_id}' contains characters outside [A-Za-z0-9._-]"
        )));
    }
    if mod_id.starts_with('.') || mod_id.ends_with('.') {
        return Err(ModSettingsError::InvalidModId(format!(
            "mod id '{mod_id}' must not start or end with '.'"
        )));
    }
    if mod_id.contains("..") {
        return Err(ModSettingsError::InvalidModId(format!(
            "mod id '{mod_id}' must not contain '..'"
        )));
    }
    let stem = mod_id.split('.').next().unwrap_or(mod_id);
    if is_windows_reserved_device_name(stem) {
        return Err(ModSettingsError::InvalidModId(format!(
            "mod id '{mod_id}' is a reserved Windows device name"
        )));
    }
    Ok(())
}

/// Return `true` when `stem` matches a Windows reserved device name, case-insensitively.
fn is_windows_reserved_device_name(stem: &str) -> bool {
    let upper = stem.to_ascii_uppercase();
    if matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL") {
        return true;
    }
    let bytes = upper.as_bytes();
    if bytes.len() == 4 && (upper.starts_with("COM") || upper.starts_with("LPT")) {
        return matches!(bytes[3], b'1'..=b'9');
    }
    false
}

/// Value kind accepted by an author-declared settings schema field.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    strum::IntoStaticStr,
    strum::EnumString,
)]
#[serde(rename_all = "lowercase")]
#[strum(serialize_all = "lowercase")]
pub enum ModSettingsFieldKind {
    /// JSON boolean.
    Bool,
    /// JSON integer (signed or unsigned 64-bit).
    Integer,
    /// JSON finite floating-point number.
    Number,
    /// JSON string.
    String,
    /// JSON array.
    Array,
    /// JSON object.
    Object,
}

/// Author-declared specification for a single settings field.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModSettingsFieldSpec {
    /// Expected JSON value kind.
    pub kind: ModSettingsFieldKind,
    /// Whether the field must be present after defaults are applied.
    #[serde(default)]
    pub required: bool,
    /// Default value inserted when the field is absent.
    #[serde(default)]
    pub default: Option<Value>,
    /// Inclusive lower bound for numeric fields.
    #[serde(default)]
    pub min: Option<f64>,
    /// Inclusive upper bound for numeric fields.
    #[serde(default)]
    pub max: Option<f64>,
    /// Maximum length (bytes for strings, elements for arrays).
    #[serde(default)]
    pub max_length: Option<usize>,
    /// Closed set of permitted values.
    #[serde(default)]
    pub allowed_values: Option<Vec<Value>>,
}

/// Author-declared schema for a mod's settings object.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModSettingsSchema {
    /// Reject keys that are not declared in [`Self::fields`].
    #[serde(default = "default_true")]
    pub deny_unknown_fields: bool,
    /// Declared fields keyed by their settings key.
    #[serde(default)]
    pub fields: BTreeMap<String, ModSettingsFieldSpec>,
}

/// Default value for [`ModSettingsSchema::deny_unknown_fields`].
fn default_true() -> bool {
    true
}

impl ModSettingsSchema {
    /// Build the settings object containing only declared defaults.
    ///
    /// # Errors
    ///
    /// Returns [`ModSettingsError::SchemaViolation`] when a required field has no default or a
    /// default value does not satisfy its own field specification.
    pub fn defaults(&self) -> Result<ModSettingsObject, ModSettingsError> {
        let mut out = ModSettingsObject::new();
        for (key, spec) in &self.fields {
            match &spec.default {
                Some(value) => {
                    validate_field_value(key, spec, value)?;
                    out.insert(key.clone(), value.clone());
                }
                None if spec.required => {
                    return Err(ModSettingsError::SchemaViolation(format!(
                        "required field '{key}' has no default value"
                    )));
                }
                None => {}
            }
        }
        Ok(out)
    }

    /// Validate `input` against this schema and fill in declared defaults for absent keys.
    ///
    /// # Errors
    ///
    /// Returns [`ModSettingsError::SchemaViolation`] for unknown keys, missing required fields,
    /// type mismatches, out-of-range numbers, over-long strings/arrays, or disallowed values.
    pub fn validate_and_apply_defaults(
        &self,
        input: &ModSettingsObject,
    ) -> Result<ModSettingsObject, ModSettingsError> {
        if self.deny_unknown_fields {
            for key in input.keys() {
                if !self.fields.contains_key(key) {
                    return Err(ModSettingsError::SchemaViolation(format!(
                        "unknown settings key '{key}'"
                    )));
                }
            }
        }
        let mut out = ModSettingsObject::new();
        for (key, spec) in &self.fields {
            match input.get(key) {
                Some(value) => {
                    validate_field_value(key, spec, value)?;
                    out.insert(key.clone(), value.clone());
                }
                None => match &spec.default {
                    Some(value) => {
                        validate_field_value(key, spec, value)?;
                        out.insert(key.clone(), value.clone());
                    }
                    None if spec.required => {
                        return Err(ModSettingsError::SchemaViolation(format!(
                            "missing required settings key '{key}'"
                        )));
                    }
                    None => {}
                },
            }
        }
        if !self.deny_unknown_fields {
            for (key, value) in input {
                if !self.fields.contains_key(key) {
                    out.insert(key.clone(), value.clone());
                }
            }
        }
        Ok(out)
    }
}

/// Validate a single value against its declared field specification.
fn validate_field_value(
    key: &str,
    spec: &ModSettingsFieldSpec,
    value: &Value,
) -> Result<(), ModSettingsError> {
    let kind_ok = match spec.kind {
        ModSettingsFieldKind::Bool => value.is_boolean(),
        ModSettingsFieldKind::Integer => value.is_i64() || value.is_u64(),
        ModSettingsFieldKind::Number => value.as_f64().is_some_and(f64::is_finite),
        ModSettingsFieldKind::String => value.is_string(),
        ModSettingsFieldKind::Array => value.is_array(),
        ModSettingsFieldKind::Object => value.is_object(),
    };
    if !kind_ok {
        let expected: &'static str = spec.kind.into();
        return Err(ModSettingsError::SchemaViolation(format!(
            "settings key '{key}' must be of kind '{expected}'"
        )));
    }
    if let Some(number) = value.as_f64() {
        if let Some(min) = spec.min
            && number < min
        {
            return Err(ModSettingsError::SchemaViolation(format!(
                "settings key '{key}' value {number} is below minimum {min}"
            )));
        }
        if let Some(max) = spec.max
            && number > max
        {
            return Err(ModSettingsError::SchemaViolation(format!(
                "settings key '{key}' value {number} exceeds maximum {max}"
            )));
        }
    }
    if let Some(max_length) = spec.max_length {
        match value {
            Value::String(text) if text.len() > max_length => {
                return Err(ModSettingsError::SchemaViolation(format!(
                    "settings key '{key}' string length {} exceeds {max_length}",
                    text.len()
                )));
            }
            Value::Array(items) if items.len() > max_length => {
                return Err(ModSettingsError::SchemaViolation(format!(
                    "settings key '{key}' array length {} exceeds {max_length}",
                    items.len()
                )));
            }
            _ => {}
        }
    }
    if let Some(allowed) = &spec.allowed_values
        && !allowed.iter().any(|candidate| candidate == value)
    {
        return Err(ModSettingsError::SchemaViolation(format!(
            "settings key '{key}' value is not in the allowed set"
        )));
    }
    Ok(())
}

/// Validate a dynamic settings object: bounded depth, bounded total key count, finite numbers.
///
/// # Errors
///
/// Returns [`ModSettingsError::SchemaViolation`] when the object exceeds
/// [`MOD_SETTINGS_MAX_DEPTH`] or [`MOD_SETTINGS_MAX_KEYS`], or contains a non-finite number.
pub fn validate_settings_object(values: &ModSettingsObject) -> Result<(), ModSettingsError> {
    validate_settings_object_with_limits(values, mod_settings_limits())
}

/// Validate a dynamic settings object against explicit key-count limits.
///
/// # Errors
///
/// Returns [`ModSettingsError::SchemaViolation`] when the object exceeds
/// [`MOD_SETTINGS_MAX_DEPTH`] or `limits.max_keys`, or contains a non-finite number.
pub fn validate_settings_object_with_limits(
    values: &ModSettingsObject,
    limits: ModSettingsLimits,
) -> Result<(), ModSettingsError> {
    let mut keys = values.len();
    if keys > limits.max_keys {
        return Err(ModSettingsError::SchemaViolation(format!(
            "settings object exceeds maximum key count {} (set {MOD_SETTINGS_MAX_KEYS_ENV} to raise)",
            limits.max_keys
        )));
    }
    for (key, value) in values {
        validate_value(key, value, 1, &mut keys, limits)?;
    }
    Ok(())
}

/// Recursively validate a single value at `depth`, accumulating the total key count in `keys`.
fn validate_value(
    key: &str,
    value: &Value,
    depth: usize,
    keys: &mut usize,
    limits: ModSettingsLimits,
) -> Result<(), ModSettingsError> {
    if depth > MOD_SETTINGS_MAX_DEPTH {
        return Err(ModSettingsError::SchemaViolation(format!(
            "settings key '{key}' exceeds maximum nesting depth {MOD_SETTINGS_MAX_DEPTH}"
        )));
    }
    match value {
        Value::Number(number) => {
            if !number.as_f64().is_some_and(f64::is_finite) {
                return Err(ModSettingsError::SchemaViolation(format!(
                    "settings key '{key}' contains a non-finite number"
                )));
            }
        }
        Value::Array(items) => {
            for item in items {
                validate_value(key, item, depth + 1, keys, limits)?;
            }
        }
        Value::Object(map) => {
            for (child_key, child_value) in map {
                *keys += 1;
                if *keys > limits.max_keys {
                    return Err(ModSettingsError::SchemaViolation(format!(
                        "settings object exceeds maximum key count {} (set {MOD_SETTINGS_MAX_KEYS_ENV} to raise)",
                        limits.max_keys
                    )));
                }
                validate_value(child_key, child_value, depth + 1, keys, limits)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// Compute the canonical settings file path for `mod_id` under `data_root`.
///
/// # Errors
///
/// Returns [`ModSettingsError::InvalidModId`] when `mod_id` fails [`validate_mod_settings_id`].
pub fn mod_settings_file_path(data_root: &Path, mod_id: &str) -> Result<PathBuf, ModSettingsError> {
    validate_mod_settings_id(mod_id)?;
    Ok(data_root
        .join(MOD_SETTINGS_DIR_NAME)
        .join(mod_id)
        .join(MOD_SETTINGS_FILE_NAME))
}

/// Verify every existing component of the settings path chain is a real directory or file.
///
/// Returns `(mod_dir, file_path)`. Missing components are permitted so a first save can create
/// them; existing components must not be symbolic links or Windows reparse points.
fn verify_path_chain(
    data_root: &Path,
    mod_id: &str,
) -> Result<(PathBuf, PathBuf), ModSettingsError> {
    validate_mod_settings_id(mod_id)?;
    let settings_dir = data_root.join(MOD_SETTINGS_DIR_NAME);
    let mod_dir = settings_dir.join(mod_id);
    let file_path = mod_dir.join(MOD_SETTINGS_FILE_NAME);
    for dir in [data_root, settings_dir.as_path(), mod_dir.as_path()] {
        match reject_reparse_or_symlink(dir) {
            Ok(meta) => {
                if !meta.is_dir() {
                    return Err(ModSettingsError::PathSafety(format!(
                        "'{}' must be a directory",
                        dir.display()
                    )));
                }
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(ModSettingsError::PathSafety(err.to_string())),
        }
    }
    match reject_reparse_or_symlink(&file_path) {
        Ok(meta) => {
            if !meta.is_file() {
                return Err(ModSettingsError::PathSafety(format!(
                    "'{}' must be a regular file",
                    file_path.display()
                )));
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(ModSettingsError::PathSafety(err.to_string())),
    }
    Ok((mod_dir, file_path))
}

/// Result of loading a mod's settings document.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModSettingsLoadResult {
    /// Identifier of the mod whose settings were loaded.
    pub mod_id: String,
    /// Whether a `settings.toon` document existed on disk.
    pub exists: bool,
    /// Effective settings values (schema defaults applied when a schema was supplied).
    pub values: ModSettingsObject,
}

/// Load a mod's settings document, returning schema defaults when the file is absent.
///
/// # Errors
///
/// Returns [`ModSettingsError::PathSafety`] for unsafe path components,
/// [`ModSettingsError::SizeLimitExceeded`] when the file exceeds [`MOD_SETTINGS_MAX_BYTES`], and
/// [`ModSettingsError::SchemaViolation`] when the document is not a valid settings object.
pub fn load_mod_settings(
    data_root: &Path,
    mod_id: &str,
    schema: Option<&ModSettingsSchema>,
) -> Result<ModSettingsLoadResult, ModSettingsError> {
    let (_mod_dir, file_path) = verify_path_chain(data_root, mod_id)?;
    if let Ok(meta) = fs::metadata(&file_path) {
        let actual = meta.len() as usize;
        if actual > MOD_SETTINGS_MAX_BYTES {
            return Err(ModSettingsError::SizeLimitExceeded {
                actual,
                max: MOD_SETTINGS_MAX_BYTES,
            });
        }
    }
    let loaded = load_strict_toon::<Value>(&file_path)?;
    let Some(value) = loaded else {
        let values = match schema {
            Some(schema) => schema.defaults()?,
            None => ModSettingsObject::new(),
        };
        return Ok(ModSettingsLoadResult {
            mod_id: mod_id.to_owned(),
            exists: false,
            values,
        });
    };
    let Value::Object(map) = value else {
        return Err(ModSettingsError::SchemaViolation(
            "settings document root must be a TOON object".into(),
        ));
    };
    validate_settings_object(&map)?;
    let values = match schema {
        Some(schema) => schema.validate_and_apply_defaults(&map)?,
        None => map,
    };
    Ok(ModSettingsLoadResult {
        mod_id: mod_id.to_owned(),
        exists: true,
        values,
    })
}

/// Atomically save a mod's settings document and return the number of bytes written.
///
/// # Errors
///
/// Returns [`ModSettingsError::PathSafety`] for unsafe path components,
/// [`ModSettingsError::SchemaViolation`] when validation fails, and
/// [`ModSettingsError::SizeLimitExceeded`] when the encoded document exceeds the byte ceiling.
pub fn save_mod_settings(
    data_root: &Path,
    mod_id: &str,
    values: &ModSettingsObject,
    schema: Option<&ModSettingsSchema>,
) -> Result<usize, ModSettingsError> {
    let (mod_dir, file_path) = verify_path_chain(data_root, mod_id)?;
    let validated = match schema {
        Some(schema) => schema.validate_and_apply_defaults(values)?,
        None => values.clone(),
    };
    validate_settings_object(&validated)?;
    let encoded = toon_to_string(&Value::Object(validated)).map_err(crate::FormatError::from)?;
    let bytes = encoded.as_bytes();
    if bytes.len() > MOD_SETTINGS_MAX_BYTES {
        return Err(ModSettingsError::SizeLimitExceeded {
            actual: bytes.len(),
            max: MOD_SETTINGS_MAX_BYTES,
        });
    }
    if bytes.len() > TOON_MAX_FILE_BYTES {
        return Err(ModSettingsError::SizeLimitExceeded {
            actual: bytes.len(),
            max: TOON_MAX_FILE_BYTES,
        });
    }
    fs::create_dir_all(&mod_dir)?;
    reject_reparse_or_symlink(&mod_dir)
        .map_err(|err| ModSettingsError::PathSafety(err.to_string()))?;
    match reject_reparse_or_symlink(&file_path) {
        Ok(meta) if !meta.is_file() => {
            return Err(ModSettingsError::PathSafety(format!(
                "'{}' must be a regular file",
                file_path.display()
            )));
        }
        Ok(_) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(ModSettingsError::PathSafety(err.to_string())),
    }
    write_atomic(&file_path, bytes)?;
    Ok(bytes.len())
}

/// Merge `patch` into the current settings, validate, save atomically, and return the result.
///
/// A `null` value in `patch` removes the key so an optional field or schema default can take
/// effect; any other value inserts or overwrites the key.
///
/// # Errors
///
/// Returns the same errors as [`load_mod_settings`] and [`save_mod_settings`].
pub fn patch_mod_settings(
    data_root: &Path,
    mod_id: &str,
    patch: &ModSettingsObject,
    schema: Option<&ModSettingsSchema>,
) -> Result<ModSettingsObject, ModSettingsError> {
    let current = load_mod_settings(data_root, mod_id, schema)?;
    let mut merged = current.values;
    for (key, value) in patch {
        if value.is_null() {
            merged.remove(key);
        } else {
            merged.insert(key.clone(), value.clone());
        }
    }
    let validated = match schema {
        Some(schema) => schema.validate_and_apply_defaults(&merged)?,
        None => merged,
    };
    validate_settings_object(&validated)?;
    save_mod_settings(data_root, mod_id, &validated, schema)?;
    Ok(validated)
}

/// Remove a mod's settings document, returning `true` when a file was deleted.
///
/// # Errors
///
/// Returns [`ModSettingsError::PathSafety`] for unsafe path components or
/// [`ModSettingsError::Io`] when the file cannot be removed.
pub fn reset_mod_settings(data_root: &Path, mod_id: &str) -> Result<bool, ModSettingsError> {
    let (_mod_dir, file_path) = verify_path_chain(data_root, mod_id)?;
    match fs::remove_file(&file_path) {
        Ok(()) => Ok(true),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(ModSettingsError::Io(err)),
    }
}
