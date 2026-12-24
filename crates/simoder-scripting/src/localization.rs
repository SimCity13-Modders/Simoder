//! Bounded mod localization dictionaries, the explicit `H-009` fallback chain, atomic reload, and `0x0A98EAF0` integration.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::Deserialize;
use simoder_formats::{
    LocaleItem, ToonValue, mod_locale_table_id, parse_locale_items, parse_toon,
    serialize_locale_items,
};

pub use simoder_core::is_valid_locale_tag;

use crate::config::{
    MAX_LOCALE_ENTRIES_PER_FILE, MAX_LOCALE_FILE_BYTES, MAX_LOCALE_FILES_PER_MOD,
    VANILLA_LOCALE_TABLE_IDS,
};
use crate::types::ScriptError;

/// Prefix of the player-visible marker rendered when no dictionary in the chain defines a key.
///
/// Stable and greppable on purpose: the marker is diagnostic output a player can report verbatim, the
/// same convention `PAYDAY 2` uses for a missing `localization.txt` entry.
pub const MISSING_TRANSLATION_PREFIX: &str = "MISSING_TRANSLATION: ";

/// Render the marker displayed in place of a key that no dictionary in the chain defines.
pub fn missing_translation_marker(key: &str) -> String {
    format!("{MISSING_TRANSLATION_PREFIX}{key}")
}

/// Outcome of resolving a localization key along the explicit Beta fallback chain (H-009).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedText<'a> {
    /// Key resolved cleanly within one configured locale dictionary.
    Found {
        /// Matched BCP-47/game locale tag.
        locale: &'a str,
        /// Localized text value.
        text: &'a str,
    },
    /// Key was absent across every configured dictionary; contains diagnostic key identifier.
    MissingDiagnostic(String),
}

/// Explicit dictionary lookup implementing the `H-009` chain:
/// `game locale -> primary(game locale) -> mod defaultFallback -> primary(defaultFallback)`.
#[derive(Debug, Default, Clone)]
pub struct LocaleFallbackChain {
    dictionaries: HashMap<String, HashMap<String, String>>,
    fallback_order: Vec<String>,
}

impl LocaleFallbackChain {
    /// Build a deterministic lookup chain from the exact game locale and the mod's declared fallback.
    ///
    /// Each stage is followed by its primary language (`pl-PL` then `pl`), which is a language
    /// reduction, not regional variant guessing: `en-US` still never implies `en-GB` (Beta rule H-009).
    /// The rule itself lives in [`simoder_core::locale_fallback_chain`] so manifest validation and the
    /// VM cannot disagree; duplicates drop case-insensitively.
    pub fn new(game_locale: &str, default_fallback: &str) -> Self {
        Self {
            dictionaries: HashMap::new(),
            fallback_order: simoder_core::locale_fallback_chain(game_locale, default_fallback),
        }
    }

    /// Locale tags in lookup order, for diagnostics and log lines.
    pub fn order(&self) -> &[String] {
        &self.fallback_order
    }

    /// Insert a bounded key-value translation dictionary for one exact `locale` tag.
    pub fn insert_dictionary(
        &mut self,
        locale: impl Into<String>,
        entries: HashMap<String, String>,
    ) {
        self.dictionaries
            .insert(locale.into().to_ascii_lowercase(), entries);
    }

    /// Resolve one translation `key` without implicit cross-region guessing (Beta rule H-009).
    pub fn resolve(&self, key: &str) -> ResolvedText<'_> {
        for locale in &self.fallback_order {
            let lower = locale.to_ascii_lowercase();
            if let Some(text) = self.dictionaries.get(&lower).and_then(|map| map.get(key)) {
                return ResolvedText::Found {
                    locale: locale.as_str(),
                    text: text.as_str(),
                };
            }
        }
        ResolvedText::MissingDiagnostic(key.to_string())
    }
}

/// Single-pass safe parameter interpolation for `{param}` placeholders (`{{` / `}}` escape braces).
pub fn interpolate_template(template: &str, params: &HashMap<String, String>) -> String {
    let mut out = String::with_capacity(template.len());
    let mut chars = template.char_indices().peekable();
    while let Some((idx, ch)) = chars.next() {
        if ch == '{' {
            if let Some(&(_, '{')) = chars.peek() {
                chars.next();
                out.push('{');
                continue;
            }
            let start = idx + 1;
            let mut end = None;
            for (j, c2) in chars.by_ref() {
                if c2 == '}' {
                    end = Some(j);
                    break;
                }
            }
            if let Some(close_idx) = end {
                let name = &template[start..close_idx];
                if let Some(val) = params.get(name) {
                    out.push_str(val);
                } else {
                    out.push('{');
                    out.push_str(name);
                    out.push('}');
                }
            } else {
                out.push_str(&template[idx..]);
                break;
            }
        } else if ch == '}' {
            if let Some(&(_, '}')) = chars.peek() {
                chars.next();
            }
            out.push('}');
        } else {
            out.push(ch);
        }
    }
    out
}

#[derive(Deserialize)]
struct BoundedLocaleMapDto(
    #[serde(with = "serde_with::rust::maps_duplicate_key_is_error")] BTreeMap<String, String>,
);

/// Validate a normalized POSIX translation file path under `"locales/"` or `"locs/"`.
pub fn validate_locale_file_path(relative: &str) -> Result<(), ScriptError> {
    if simoder_core::normalize_contained_posix_path("", relative, "locs/").is_ok()
        || simoder_core::normalize_contained_posix_path("", relative, "locales/").is_ok()
    {
        return Ok(());
    }
    Err(ScriptError::LocalizationError(format!(
        "invalid locale path '{relative}'; expected under 'locs/' or 'locales/'"
    )))
}

/// Decode a bounded `.toon` translation dictionary, flattening nested objects with `.` separators.
pub fn parse_bounded_locale_toon(raw: &[u8]) -> Result<BTreeMap<String, String>, ScriptError> {
    if raw.len() > MAX_LOCALE_FILE_BYTES {
        return Err(ScriptError::LocalizationError(format!(
            "locale dictionary size {} bytes exceeds max {} bytes",
            raw.len(),
            MAX_LOCALE_FILE_BYTES
        )));
    }
    let text = std::str::from_utf8(raw).map_err(|err| {
        ScriptError::LocalizationError(format!("locale file is not valid UTF-8: {err}"))
    })?;
    let val = parse_toon(text).map_err(|err| {
        ScriptError::LocalizationError(format!("invalid TOON translation dictionary: {err}"))
    })?;
    let ToonValue::Object(root) = val else {
        return Err(ScriptError::LocalizationError(
            "TOON translation dictionary root must be an object".into(),
        ));
    };
    let mut entries = BTreeMap::new();
    flatten_toon_locale_object("", &root, &mut entries)?;
    Ok(entries)
}

fn flatten_toon_locale_object(
    prefix: &str,
    obj: &serde_toon::map::ToonMap,
    out: &mut BTreeMap<String, String>,
) -> Result<(), ScriptError> {
    for (k, v) in obj.iter() {
        if k.is_empty() {
            return Err(ScriptError::LocalizationError(
                "locale key must not be empty".into(),
            ));
        }
        let full_key = if prefix.is_empty() {
            k.clone()
        } else {
            format!("{prefix}.{k}")
        };
        match v {
            ToonValue::Object(nested) => flatten_toon_locale_object(&full_key, nested, out)?,
            ToonValue::String(s) => insert_bounded_locale_entry(out, full_key, s.clone())?,
            ToonValue::Bool(b) => insert_bounded_locale_entry(out, full_key, b.to_string())?,
            ToonValue::Number(n) => insert_bounded_locale_entry(out, full_key, n.to_string())?,
            ToonValue::Null => insert_bounded_locale_entry(out, full_key, String::new())?,
            ToonValue::Date(d) => insert_bounded_locale_entry(out, full_key, d.to_string())?,
            ToonValue::BigInt(bi) => insert_bounded_locale_entry(out, full_key, bi.to_string())?,
            ToonValue::Array(_) | ToonValue::Table { .. } => {
                return Err(ScriptError::LocalizationError(format!(
                    "locale key '{full_key}' cannot be an array or table"
                )));
            }
        }
    }
    Ok(())
}

fn insert_bounded_locale_entry(
    out: &mut BTreeMap<String, String>,
    key: String,
    value: String,
) -> Result<(), ScriptError> {
    if out.len() >= MAX_LOCALE_ENTRIES_PER_FILE {
        return Err(ScriptError::LocalizationError(format!(
            "locale entry count exceeds max {MAX_LOCALE_ENTRIES_PER_FILE}"
        )));
    }
    if out.insert(key.clone(), value).is_some() {
        return Err(ScriptError::LocalizationError(format!(
            "duplicate locale key '{key}'"
        )));
    }
    Ok(())
}

/// Validate and decode a bounded JSON translation object rejecting duplicate keys and empty keys.
pub fn parse_bounded_locale_json(raw: &[u8]) -> Result<BTreeMap<String, String>, ScriptError> {
    if raw.len() > MAX_LOCALE_FILE_BYTES {
        return Err(ScriptError::LocalizationError(format!(
            "locale dictionary size {} bytes exceeds max {} bytes",
            raw.len(),
            MAX_LOCALE_FILE_BYTES
        )));
    }
    let BoundedLocaleMapDto(entries) = serde_json::from_slice(raw).map_err(|err| {
        ScriptError::LocalizationError(format!("invalid JSON translation dictionary: {err}"))
    })?;
    if entries.len() > MAX_LOCALE_ENTRIES_PER_FILE {
        return Err(ScriptError::LocalizationError(format!(
            "locale entry count {} exceeds max {}",
            entries.len(),
            MAX_LOCALE_ENTRIES_PER_FILE
        )));
    }
    if entries.contains_key("") {
        return Err(ScriptError::LocalizationError(
            "locale key must not be empty".into(),
        ));
    }
    Ok(entries)
}

/// Configuration specifying one mod's locale chain (`game locale -> primary -> defaultFallback -> primary`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModLocalizationConfig {
    /// Verified mod identifier used to namespace keys cleanly.
    pub mod_id: String,
    /// Exact game locale tag requested for lookup.
    pub game_locale: String,
    /// Mod's declared fallback locale, used when the game locale has no dictionary of its own.
    ///
    /// Absent manifests inherit the loader's `config.toon defaultLocale`, so this is always concrete by
    /// the time a catalog is built.
    pub default_fallback: String,
}

impl ModLocalizationConfig {
    /// Validate the mod identifier and both locale tags.
    pub fn validate(&self) -> Result<(), ScriptError> {
        if self.mod_id.is_empty() {
            return Err(ScriptError::LocalizationError(
                "localization mod_id must not be empty".into(),
            ));
        }
        if !is_valid_locale_tag(&self.game_locale) {
            return Err(ScriptError::LocalizationError(format!(
                "invalid game locale tag '{}'",
                self.game_locale
            )));
        }
        if !is_valid_locale_tag(&self.default_fallback) {
            return Err(ScriptError::LocalizationError(format!(
                "invalid defaultFallback locale tag '{}'",
                self.default_fallback
            )));
        }
        Ok(())
    }
}

/// Input dictionary source staged for atomic [`ModLocalizationCatalog`] validation.
#[derive(Debug, Clone, Copy)]
pub struct StagedLocaleFile<'a> {
    /// Exact locale tag served by this file (for example `"pl-PL"` or `"en-GB"`).
    pub locale: &'a str,
    /// Normalized POSIX path relative to mod root (under `"locales/"`).
    pub relative_path: &'a str,
    /// Raw UTF-8 JSON dictionary bytes.
    pub bytes: &'a [u8],
}

/// Validated multi-file mod localization catalog supporting atomic staged reload and explicit fallbacks.
#[derive(Debug, Clone)]
pub struct ModLocalizationCatalog {
    mod_id: String,
    generation: u64,
    chain: LocaleFallbackChain,
}

impl ModLocalizationCatalog {
    /// Build and validate a fresh catalog from `config` and `files` without modifying prior state.
    pub fn load(
        config: &ModLocalizationConfig,
        files: &[StagedLocaleFile<'_>],
        generation: u64,
    ) -> Result<Self, ScriptError> {
        config.validate()?;
        if files.len() > MAX_LOCALE_FILES_PER_MOD {
            return Err(ScriptError::LocalizationError(format!(
                "mod '{}' locale file count {} exceeds max {}",
                config.mod_id,
                files.len(),
                MAX_LOCALE_FILES_PER_MOD
            )));
        }

        let mut chain = LocaleFallbackChain::new(&config.game_locale, &config.default_fallback);
        let mut seen_locales = BTreeSet::new();

        for file in files {
            if !is_valid_locale_tag(file.locale) {
                return Err(ScriptError::LocalizationError(format!(
                    "invalid dictionary locale tag '{}'",
                    file.locale
                )));
            }
            validate_locale_file_path(file.relative_path)?;
            if !seen_locales.insert(file.locale) {
                return Err(ScriptError::LocalizationError(format!(
                    "overlapping translation files for locale '{}'",
                    file.locale
                )));
            }
            let parsed = if file.relative_path.ends_with(".toon") {
                parse_bounded_locale_toon(file.bytes)?
            } else {
                parse_bounded_locale_json(file.bytes)?
            };
            let hash_entries: HashMap<String, String> = parsed.into_iter().collect();
            chain.insert_dictionary(file.locale.to_string(), hash_entries);
        }

        Ok(Self {
            mod_id: config.mod_id.clone(),
            generation,
            chain,
        })
    }

    /// Atomically validate a replacement generation and publish it into `self` only on full success.
    pub fn stage_and_publish(
        &mut self,
        config: &ModLocalizationConfig,
        files: &[StagedLocaleFile<'_>],
    ) -> Result<u64, ScriptError> {
        let next_gen = self.generation.saturating_add(1);
        *self = Self::load(config, files, next_gen)?;
        Ok(self.generation)
    }

    /// Return the current committed catalog generation counter.
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// Resolve a mod translation key using only exact locale tags and explicit author fallbacks.
    pub fn resolve(&self, key: &str) -> ResolvedText<'_> {
        self.chain.resolve(key)
    }

    /// Format a namespaced translation key identifier (`"<mod_id>:<key>"`).
    pub fn namespaced_key(&self, key: &str) -> String {
        format!("{}:{key}", self.mod_id)
    }
}

/// Serialized DBPF `0x0A98EAF0` mod locale table bound to a collision-free FNV-1 instance ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModLocaleResource {
    /// Collision-free FNV-1 instance ID computed from `"<mod_id>/strings"`.
    pub table_id: u32,
    /// Serialized `0x0A98EAF0` resource payload bytes (`3`-byte prefix + JSON string map).
    pub payload: Vec<u8>,
}

/// Encode `entries` for `mod_id` into a custom `0x0A98EAF0` DBPF locale table payload.
pub fn export_mod_locale_resource(
    mod_id: &str,
    entries: &[LocaleItem],
) -> Result<ModLocaleResource, ScriptError> {
    if mod_id.is_empty() {
        return Err(ScriptError::LocalizationError(
            "mod_id must not be empty when exporting locale resource".into(),
        ));
    }
    let table_id = mod_locale_table_id(mod_id);
    if VANILLA_LOCALE_TABLE_IDS.contains(&table_id) {
        return Err(ScriptError::LocalizationError(format!(
            "mod '{mod_id}' derived table ID {table_id:#010X} collides with base-game locale table"
        )));
    }
    let payload = serialize_locale_items(entries).map_err(ScriptError::LocalizationError)?;
    Ok(ModLocaleResource { table_id, payload })
}

/// Decode a binary `0x0A98EAF0` DBPF string table payload using [`simoder_formats`].
pub fn decode_mod_locale_resource(bytes: &[u8]) -> Result<Vec<LocaleItem>, ScriptError> {
    parse_locale_items(bytes).map_err(ScriptError::LocalizationError)
}
