#![forbid(unsafe_code)]

//! Schema 4 locale merge and the retail locale-table serializer.
//!
//! A region mod may ship locale files at three scopes, merged deterministically:
//!
//! 1. mod-wide `locale/<locale>.toml`;
//! 2. region-local `regions/<region>/locale/<locale>.toml`;
//! 3. city-local `regions/<region>/cities/<city>/locale/<locale>.toml` (cities in name order).
//!
//! Later scopes override earlier ones for the same locale key. A locale file is a flat TOML
//! `locale key = "text"` map (`"region.superflat.name" = "Super Flat"`); non-string values and
//! nested tables are rejected. Keys are the dotted keys referenced by `region.toml`/`city.toml`
//! (`levelNameKey`, `nameKey`, …).
//!
//! # Payload format (pinned)
//!
//! The retail template locale table (`0A98EAF0 : 02FABF01 : fnv1_lower(template)`) is a UTF-8
//! JSON object with a BOM and CRLF line endings, keys `"0x{fnv1_lower(locale_key)}"`:
//!
//! ```text
//! \u{feff}{\r\n
//!     "0x384614f4": "Half Coast",\r\n
//!     "0x2d9fdcc1": "An eight-kilometre coast with one city.",\r\n
//!     "0x944da9f3": "East Shore",\r\n
//!     "0xffed1a1c": "A highway crosses the eastern half."\r\n
//! }\r\n
//! ```
//!
//! This is the exact 194-byte shipped payload (`0A98EAF0:02FABF01:477A301C`, OpenSCP
//! `region_authoring/retail.rs:30-35, 576-590`); [`serialize_locale_table`] reproduces it
//! byte-for-byte when given the same keys/values in the same order. [`merge_locale_layers`] emits
//! keys sorted by locale key for determinism.
//!
//! v1 emits **one** locale table per template (the retail TGI has no locale dimension). If a mod
//! ships several locale tags, synthesis fails with [`SynthesisError::LocaleSet`] instead of
//! silently dropping one; per-locale packaging is deferred.

use std::collections::BTreeMap;

use simoder_core::fnv1_name_hash;

use super::SynthesisError;

/// UTF-8 byte-order mark every retail locale table starts with.
pub const LOCALE_BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];

/// Scope of one locale layer; lower rank overrides higher rank during the merge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LocaleScope {
    /// `locale/<locale>.toml` at the mod root.
    Mod,
    /// `regions/<region>/locale/<locale>.toml`.
    Region,
    /// `regions/<region>/cities/<city>/locale/<locale>.toml`.
    City,
}

impl LocaleScope {
    /// Stable lowercase scope name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Mod => "mod",
            Self::Region => "region",
            Self::City => "city",
        }
    }
}

/// One loaded locale file to merge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocaleLayer {
    /// Scope precedence (mod < region < city).
    pub scope: LocaleScope,
    /// City name for [`LocaleScope::City`] layers.
    pub city: Option<String>,
    /// Locale tag (file stem, e.g. `en`).
    pub locale: String,
    /// Flat `locale key → text` map from the TOML file.
    pub entries: BTreeMap<String, String>,
}

/// Parse one locale TOML file into its flat `key → text` map.
///
/// The file must be a top-level TOML table of string values; nested tables and non-string values
/// are rejected (`SynthesisError::Locale`).
///
/// # Errors
///
/// Returns [`SynthesisError::Locale`] naming the file path and the parse failure.
pub fn parse_locale_file(
    text: &str,
    path: &str,
) -> Result<BTreeMap<String, String>, SynthesisError> {
    match toml::from_str::<BTreeMap<String, String>>(text) {
        Ok(entries) => Ok(entries),
        Err(error) => Err(SynthesisError::Locale {
            path: path.to_string(),
            message: format!("expected a flat TOML table of locale keys to strings: {error}"),
        }),
    }
}

/// Serialize a locale table exactly as the retail/OpenSCP format, preserving the given order.
///
/// BOM + `{\r\n` + `    "0x{fnv1_lower(key)}": {json string}` joined by `,\r\n` + `}\r\n`. Given
/// the four shipped keys in OpenSCP order this reproduces the 194-byte shipped payload
/// (`0A98EAF0:02FABF01:477A301C`).
pub fn serialize_locale_table(entries: &[(&str, &str)]) -> Vec<u8> {
    let mut text = String::from("\u{feff}{\r\n");
    for (index, (key, value)) in entries.iter().enumerate() {
        let quoted = serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_string());
        let comma = if index + 1 == entries.len() { "" } else { "," };
        text.push_str(&format!(
            "    \"0x{:08x}\": {quoted}{comma}\r\n",
            fnv1_name_hash(key)
        ));
    }
    text.push_str("}\r\n");
    text.into_bytes()
}

/// Merge the layers for one locale into the retail locale-table payload.
///
/// Precedence is [`LocaleScope::Mod`] < [`LocaleScope::Region`] < [`LocaleScope::City`]; city
/// layers are ordered by city name. Later entries override earlier ones for the same locale key.
/// Output entries are sorted by locale key (deterministic), then serialized with
/// [`serialize_locale_table`].
pub fn merge_locale_layers(layers: &[LocaleLayer], locale: &str) -> Vec<u8> {
    merge_locale_layers_with_aliases(layers, locale, &[])
}

/// Merge the layers for one locale into a key→text map (precedence mod < region < city).
pub fn merged_locale_map(layers: &[LocaleLayer], locale: &str) -> BTreeMap<String, String> {
    let mut ordered: Vec<&LocaleLayer> = layers
        .iter()
        .filter(|layer| layer.locale == locale)
        .collect();
    ordered.sort_by(|left, right| {
        left.scope
            .cmp(&right.scope)
            .then_with(|| left.city.cmp(&right.city))
    });
    let mut merged: BTreeMap<String, String> = BTreeMap::new();
    for layer in ordered {
        for (key, value) in &layer.entries {
            merged.insert(key.clone(), value.clone());
        }
    }
    merged
}

/// Merge the layers for one locale and append retail-compatible alias keys before serialization.
///
/// Aliases are additive keys (`{slug}_region_name`, `{slug}_region_description`,
/// `{slug}_city_name`, `{slug}_city_description`, and the region name itself) carrying the resolved
/// display text of the canonical `levelNameKey`/`levelDescriptionKey`/city keys. The legacy merged
/// table keyed region/city names by `fnv1_lower("{slug}_region_name")` etc. (shipped
/// `0x384614f4`/`0x2d9fdcc1`/`0x944da9f3`/`0xffed1a1c`); the Create Game tile label resolves from
/// this table, so both the canonical keys and the legacy alias keys are emitted. Aliases override
/// an authored key of the same name.
pub fn merge_locale_layers_with_aliases(
    layers: &[LocaleLayer],
    locale: &str,
    aliases: &[(String, String)],
) -> Vec<u8> {
    let mut merged = merged_locale_map(layers, locale);
    for (key, value) in aliases {
        merged.insert(key.clone(), value.clone());
    }
    let pairs: Vec<(&str, &str)> = merged
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    serialize_locale_table(&pairs)
}

/// Sorted unique locale tags present across the layers.
pub fn locale_tags(layers: &[LocaleLayer]) -> Vec<String> {
    let mut tags: Vec<String> = layers
        .iter()
        .map(|layer| layer.locale.clone())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    tags.sort();
    tags
}
