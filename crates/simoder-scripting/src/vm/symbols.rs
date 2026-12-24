//! Shared canonical symbol lookup, descriptor, and namespace-tree logic for Luau and QuickJS.
//!
//! Both `simoder.symbols` (standalone Luau/JavaScript VMs) and `api.symbols` (`Simoder-Base`
//! Luau mods) expose the exact same frozen, read-only metadata surface. Descriptor construction,
//! TGI/property parsing, category validation, and the nested constant namespace tree live here
//! once; the tiny `luau` and `js` submodules only translate the shared JSON descriptors and tree
//! into engine-owned frozen values.

mod js;
mod luau;

use serde_json::{Map, Value as JsonValue};
use simoder_core::{Tgi, parse_tgi};
use simoder_formats::prop_type_kind_name;
use simoder_formats::symbol_dictionary::{
    DepositSymbol, FileTypeSymbol, PropertySymbol, ResourceSymbol, SYMBOL_DICTIONARY_VERSION,
    Schema4RoleEntry, all_symbols, find_property_by_id, find_resource_by_tgi,
    lookup_deposit_symbol, lookup_property_symbol, lookup_resource_symbol, lookup_schema4_role,
    lookup_type_symbol,
};

use crate::types::ScriptError;

pub use js::build_js_symbols_object;
pub use luau::build_luau_symbols_table;

/// Dictionary version exposed as `version` by every symbol API table (aliases
/// [`SYMBOL_DICTIONARY_VERSION`]).
pub const SYMBOLS_API_VERSION: u32 = SYMBOL_DICTIONARY_VERSION;

/// Validated `describeProperty` input shape before shared hex/integer parsing.
#[derive(Debug, Clone, PartialEq)]
pub enum SymbolPropertyArgument {
    /// Hexadecimal string (`"0x09AE19D7"` or `"09AE19D7"`).
    Text(String),
    /// Exact integral number (Luau integer literal or JavaScript number).
    Integer(i64),
    /// Floating-point number from an engine that does not distinguish integers.
    Float(f64),
}

/// Resolve one canonical symbol name to its shared JSON descriptor, or `None` when unknown.
pub fn resolve_symbol_json(name: &str) -> Option<JsonValue> {
    if let Ok(entry) = lookup_resource_symbol(name) {
        return Some(resource_descriptor(entry));
    }
    if let Ok(entry) = lookup_property_symbol(name) {
        return Some(property_descriptor(entry));
    }
    if let Ok(entry) = lookup_type_symbol(name) {
        return Some(file_type_descriptor(entry));
    }
    if let Ok(entry) = lookup_deposit_symbol(name) {
        return Some(deposit_descriptor(entry));
    }
    lookup_schema4_role(name).ok().map(schema4_descriptor)
}

/// Resolve a TGI string to its canonical resource descriptor.
///
/// # Errors
///
/// Returns [`ScriptError::SymbolApiError`] when `raw` is not a valid `TYPE:GROUP:INSTANCE`
/// TGI string. A valid but unmapped TGI returns `Ok(None)`.
pub fn describe_tgi_json(raw: &str) -> Result<Option<JsonValue>, ScriptError> {
    let tgi = parse_described_tgi(raw)?;
    Ok(find_resource_by_tgi(tgi).map(resource_descriptor))
}

/// Resolve a hexadecimal string or integer property ID to its canonical property descriptor.
///
/// # Errors
///
/// Returns [`ScriptError::SymbolApiError`] for a malformed hexadecimal string or an integer
/// outside `0..=0xFFFFFFFF`. A valid but unmapped ID returns `Ok(None)`.
pub fn describe_property_json(
    argument: SymbolPropertyArgument,
) -> Result<Option<JsonValue>, ScriptError> {
    let property_id = parse_property_id(argument)?;
    Ok(find_property_by_id(property_id).map(property_descriptor))
}

/// List canonical symbol names in table order, optionally restricted to one closed category.
///
/// # Errors
///
/// Returns [`ScriptError::SymbolApiError`] naming the dictionary version when `category` is not
/// one of `resource`, `property`, `file_type`, `deposit`, or `schema4_role`.
pub fn list_symbols(category: Option<&str>) -> Result<Vec<&'static str>, ScriptError> {
    let Some(category) = category else {
        return Ok(all_symbols().map(|(name, _)| name).collect());
    };
    match category {
        "resource" => Ok(simoder_formats::symbol_dictionary::resource_symbols()
            .map(|entry| entry.symbol)
            .collect()),
        "property" => Ok(simoder_formats::symbol_dictionary::property_symbols()
            .map(|entry| entry.symbol)
            .collect()),
        "file_type" => Ok(simoder_formats::symbol_dictionary::file_type_symbols()
            .map(|entry| entry.symbol)
            .collect()),
        "deposit" => Ok(simoder_formats::symbol_dictionary::deposit_symbols()
            .map(|entry| entry.symbol)
            .collect()),
        "schema4_role" => Ok(simoder_formats::symbol_dictionary::schema4_roles()
            .map(|entry| entry.symbol)
            .collect()),
        other => Err(ScriptError::SymbolApiError(format!(
            "unknown symbol category '{other}'; expected resource, property, file_type, \
             deposit, or schema4_role (canonical symbol dictionary v{SYMBOL_DICTIONARY_VERSION})"
        ))),
    }
}

/// Build the base descriptor fields shared by every symbol category.
fn base_descriptor(
    symbol: &'static str,
    category: &'static str,
    provenance: &'static str,
    description: &'static str,
) -> Map<String, JsonValue> {
    let mut map = Map::new();
    map.insert("symbol".into(), JsonValue::String(symbol.to_owned()));
    map.insert("category".into(), JsonValue::String(category.to_owned()));
    map.insert(
        "provenance".into(),
        JsonValue::String(provenance.to_owned()),
    );
    map.insert(
        "description".into(),
        JsonValue::String(description.to_owned()),
    );
    map
}

/// Build the frozen descriptor for one canonical PROP resource symbol.
fn resource_descriptor(entry: &'static ResourceSymbol) -> JsonValue {
    let mut map = base_descriptor(
        entry.symbol,
        "resource",
        entry.provenance.script_name(),
        entry.description,
    );
    map.insert("tgi".into(), JsonValue::String(entry.tgi.to_string()));
    JsonValue::Object(map)
}

/// Build the frozen descriptor for one canonical PROP property symbol.
fn property_descriptor(entry: &'static PropertySymbol) -> JsonValue {
    let mut map = base_descriptor(
        entry.symbol,
        "property",
        entry.provenance.script_name(),
        entry.description,
    );
    map.insert("propertyId".into(), JsonValue::from(entry.property_id));
    map.insert(
        "propType".into(),
        JsonValue::String(prop_type_kind_name(entry.prop_type).to_owned()),
    );
    JsonValue::Object(map)
}

/// Build the frozen descriptor for one canonical DBPF file type symbol.
fn file_type_descriptor(entry: &'static FileTypeSymbol) -> JsonValue {
    let mut map = base_descriptor(
        entry.symbol,
        "file_type",
        entry.provenance.script_name(),
        entry.description,
    );
    map.insert("typeId".into(), JsonValue::from(entry.type_id));
    JsonValue::Object(map)
}

/// Build the frozen descriptor for one canonical deposit symbol.
fn deposit_descriptor(entry: &'static DepositSymbol) -> JsonValue {
    let mut map = base_descriptor(
        entry.symbol,
        "deposit",
        entry.provenance.script_name(),
        entry.description,
    );
    map.insert("instance".into(), JsonValue::from(entry.instance));
    JsonValue::Object(map)
}

/// Build the frozen descriptor for one preserved Schema 4 role.
fn schema4_descriptor(entry: &'static Schema4RoleEntry) -> JsonValue {
    let mut map = base_descriptor(
        entry.symbol,
        "schema4_role",
        entry.provenance.script_name(),
        entry.description,
    );
    if let Some(instance) = entry.deposit_map_instance() {
        map.insert("instance".into(), JsonValue::from(instance));
    }
    JsonValue::Object(map)
}

/// Parse a `describeTgi` argument with the shared optional-prefix/16-digit authoring spelling.
fn parse_described_tgi(raw: &str) -> Result<Tgi, ScriptError> {
    match parse_tgi(raw) {
        Ok(tgi) => Ok(tgi),
        Err(error) => {
            let authoring =
                super::prop_codec::parse_prop_tgi(raw).map_err(|prop_error| match prop_error {
                    ScriptError::PropApiError(message) => ScriptError::SymbolApiError(format!(
                        "{message}; canonical symbol dictionary v{SYMBOL_DICTIONARY_VERSION}"
                    )),
                    other => other,
                });
            authoring.map_err(|_| {
                ScriptError::SymbolApiError(format!(
                    "{error}; expected TYPE:GROUP:INSTANCE for describeTgi \
                     (canonical symbol dictionary v{SYMBOL_DICTIONARY_VERSION})"
                ))
            })
        }
    }
}

/// Parse a hexadecimal string or integral number into an exact 32-bit property ID.
fn parse_property_id(argument: SymbolPropertyArgument) -> Result<u32, ScriptError> {
    match argument {
        SymbolPropertyArgument::Text(raw) => {
            let trimmed = raw.trim();
            let digits = trimmed
                .strip_prefix("0x")
                .or_else(|| trimmed.strip_prefix("0X"))
                .unwrap_or(trimmed);
            if digits.is_empty()
                || digits.len() > 8
                || !digits.bytes().all(|byte| byte.is_ascii_hexdigit())
            {
                return Err(ScriptError::SymbolApiError(format!(
                    "malformed hexadecimal property ID '{raw}'; expected 1..=8 hex digits with \
                     optional 0x prefix (canonical symbol dictionary v{SYMBOL_DICTIONARY_VERSION})"
                )));
            }
            u32::from_str_radix(digits, 16).map_err(|_| {
                ScriptError::SymbolApiError(format!(
                    "malformed hexadecimal property ID '{raw}' \
                     (canonical symbol dictionary v{SYMBOL_DICTIONARY_VERSION})"
                ))
            })
        }
        SymbolPropertyArgument::Integer(value) => {
            u32::try_from(value).map_err(|_| out_of_range_property_id(value.to_string()))
        }
        SymbolPropertyArgument::Float(value) => {
            if !value.is_finite()
                || value.fract() != 0.0
                || value < 0.0
                || value > f64::from(u32::MAX)
            {
                return Err(out_of_range_property_id(value.to_string()));
            }
            Ok(value as u32)
        }
    }
}

/// Build the closed out-of-range property ID diagnostic.
fn out_of_range_property_id(value: String) -> ScriptError {
    ScriptError::SymbolApiError(format!(
        "property ID {value} is outside the unsigned 32-bit range \
         (canonical symbol dictionary v{SYMBOL_DICTIONARY_VERSION})"
    ))
}
