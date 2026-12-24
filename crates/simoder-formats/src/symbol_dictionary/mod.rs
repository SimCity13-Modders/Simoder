//! Single-owner canonical symbol dictionary (`SYMBOL_DICTIONARY_VERSION = 2`).
//!
//! Simoder resolves symbolic names for PROP resources, PROP property hashes, DBPF file types,
//! native deposit IDs, and preserved Schema 4 resource roles through the static tables in
//! `catalog.rs`. The dictionary contains only identities already verified and pinned in this
//! repository (ADR-0010, ADR-0004 / legal provenance): no SimCityPak SQLite data is bundled
//! and no hex identity is guessed.
//!
//! Canonical names use dotted `snake_case` (`building.water_tower`, `prop.upkeep_cost`,
//! `deposit.coal`, `type.prop`) and reserve the [`RESERVED_SYMBOL_PREFIXES`] namespaces so a mod
//! manifest cannot shadow a canonical symbol with a mod-local alias (D3 fail-closed). Existing
//! Schema 4 role names (`terrain.*`, `city.deposits.*`, `ui.*`) are preserved unchanged.
//!
//! Version 2 adds the verified runtime-extraction symbols: the fourteen CapeTrinity
//! region-property TGIs (`prop.resource.cape_trinity.*`) and the inner property hashes read from
//! them (`prop.region_brush.*`, `prop.region.forest_map_min_max`, and the descriptor height/sealevel
//! /extent scalars). The Schema 4 role table and `schema4::RESOURCE_DICTIONARY_VERSION` stay at 1
//! so existing role diagnostics and derived-cache keys are unchanged.

use simoder_core::Tgi;

mod catalog;
pub mod declarations;
mod format;
pub mod local_catalog;
pub mod namespaces;
mod types;

pub use catalog::{
    CAPE_TRINITY_PROP_INSTANCES, CAPE_TRINITY_REGION_GROUP, CITY_ENVIRONMENT_INDEX_PROPERTY_ID,
    DEPOSIT_COAL_INSTANCE, DEPOSIT_OIL_INSTANCE, DEPOSIT_ORE_INSTANCE, DEPOSIT_SYMBOLS,
    DEPOSIT_WATER_INSTANCE, EGB_STATE_TYPE_ID, ENVIRONMENT_DESCRIPTOR_KEY_PROPERTY_ID,
    ENVIRONMENT_PROP_INSTANCE, FILE_TYPE_SYMBOLS, JAVASCRIPT_TYPE_ID, JSON_TYPE_ID, PNG_TYPE_ID,
    PROP_TYPE_ID, PROPERTY_SYMBOLS, RASTER16_TYPE_ID, RASTER32_TYPE_ID,
    REGION_BRUSH_CLEARED_ARRAY_PROPERTY_IDS, REGION_BRUSH_EFFECT_INTENSITY_PROPERTY_ID,
    REGION_BRUSH_EFFECT_KEYS_PROPERTY_ID, REGION_BRUSH_EFFECT_TIME_PROPERTY_ID,
    REGION_BRUSH_EFFECT_TRANSFORMS_PROPERTY_ID, REGION_DESCRIPTOR_PROP_INSTANCE,
    REGION_ENVIRONMENT_NAME_PROPERTY_ID, REGION_ENVIRONMENT_REGION_FLAG_PROPERTY_ID,
    REGION_NUMERIC_ID_PROPERTY_ID, REGION_VISIBLE_SIZE_PROPERTY_ID,
    REGION_WATER_BOUNDS_PROPERTY_ID, RESOURCE_SYMBOLS, ROUTES_TYPE_ID, RW4_TYPE_ID, SCHEMA4_ROLES,
    WATER_BOUNDS_PROP_INSTANCE,
};
pub use declarations::{render_luau_declarations, render_typescript_declarations};
pub use format::{format_property_with_symbol, format_tgi_with_symbol, format_type_with_symbol};
pub use local_catalog::{
    LocalCatalogError, LocalGameCatalog, LocalPropEntry, select_ecogame_script_packages,
};
pub use namespaces::{
    SymbolNamespaceEntry, SymbolNamespaceMap, SymbolNamespaces, symbol_namespaces,
};
pub use types::{
    DepositSymbol, FileTypeSymbol, PropertySymbol, ResourceSymbol, Schema4NativeIdentity,
    Schema4RoleEntry, Schema4RoleKind, SymbolCategory, SymbolLookupError, SymbolProvenance,
};

/// Version of the canonical symbol dictionary.
///
/// Bumped whenever a symbol is added, removed, or remapped. Lookup errors name this version so a
/// failed symbolic reference can be distinguished from a typo or a loader mismatch. The Schema 4
/// resource-role dictionary is versioned separately (`RESOURCE_DICTIONARY_VERSION = 1`).
pub const SYMBOL_DICTIONARY_VERSION: u32 = 2;

/// Namespace prefixes reserved for canonical symbols.
///
/// A mod manifest `[symbols.resources]` / `[symbols.properties]` entry may not start with any of
/// these prefixes or equal a canonical symbol identifier.
pub const RESERVED_SYMBOL_PREFIXES: [&str; 7] = [
    "building.",
    "prop.",
    "deposit.",
    "terrain.",
    "city.",
    "ui.",
    "type.",
];

/// Resolve one canonical PROP resource symbol name.
///
/// # Errors
///
/// Returns [`SymbolLookupError::UnknownSymbol`] naming the symbol and
/// [`SYMBOL_DICTIONARY_VERSION`] when the name is not in [`RESOURCE_SYMBOLS`].
pub fn lookup_resource_symbol(symbol: &str) -> Result<&'static ResourceSymbol, SymbolLookupError> {
    RESOURCE_SYMBOLS
        .iter()
        .find(|entry| entry.symbol == symbol)
        .ok_or_else(|| SymbolLookupError::UnknownSymbol {
            category: SymbolCategory::Resource,
            symbol: symbol.to_string(),
            dictionary_version: SYMBOL_DICTIONARY_VERSION,
        })
}

/// Resolve one canonical PROP property symbol name.
///
/// # Errors
///
/// Returns [`SymbolLookupError::UnknownSymbol`] naming the symbol and
/// [`SYMBOL_DICTIONARY_VERSION`] when the name is not in [`PROPERTY_SYMBOLS`].
pub fn lookup_property_symbol(symbol: &str) -> Result<&'static PropertySymbol, SymbolLookupError> {
    PROPERTY_SYMBOLS
        .iter()
        .find(|entry| entry.symbol == symbol)
        .ok_or_else(|| SymbolLookupError::UnknownSymbol {
            category: SymbolCategory::Property,
            symbol: symbol.to_string(),
            dictionary_version: SYMBOL_DICTIONARY_VERSION,
        })
}

/// Resolve one canonical DBPF file type symbol name.
///
/// # Errors
///
/// Returns [`SymbolLookupError::UnknownSymbol`] naming the symbol and
/// [`SYMBOL_DICTIONARY_VERSION`] when the name is not in [`FILE_TYPE_SYMBOLS`].
pub fn lookup_type_symbol(symbol: &str) -> Result<&'static FileTypeSymbol, SymbolLookupError> {
    FILE_TYPE_SYMBOLS
        .iter()
        .find(|entry| entry.symbol == symbol)
        .ok_or_else(|| SymbolLookupError::UnknownSymbol {
            category: SymbolCategory::FileType,
            symbol: symbol.to_string(),
            dictionary_version: SYMBOL_DICTIONARY_VERSION,
        })
}

/// Resolve one canonical deposit symbol name.
///
/// # Errors
///
/// Returns [`SymbolLookupError::UnknownSymbol`] naming the symbol and
/// [`SYMBOL_DICTIONARY_VERSION`] when the name is not in [`DEPOSIT_SYMBOLS`].
pub fn lookup_deposit_symbol(symbol: &str) -> Result<&'static DepositSymbol, SymbolLookupError> {
    DEPOSIT_SYMBOLS
        .iter()
        .find(|entry| entry.symbol == symbol)
        .ok_or_else(|| SymbolLookupError::UnknownSymbol {
            category: SymbolCategory::Deposit,
            symbol: symbol.to_string(),
            dictionary_version: SYMBOL_DICTIONARY_VERSION,
        })
}

/// Resolve one preserved Schema 4 resource role name.
///
/// # Errors
///
/// Returns [`SymbolLookupError::UnknownSymbol`] naming the role and
/// [`SYMBOL_DICTIONARY_VERSION`] when the role is not in [`SCHEMA4_ROLES`].
pub fn lookup_schema4_role(symbol: &str) -> Result<&'static Schema4RoleEntry, SymbolLookupError> {
    SCHEMA4_ROLES
        .iter()
        .find(|entry| entry.symbol == symbol)
        .ok_or_else(|| SymbolLookupError::UnknownSymbol {
            category: SymbolCategory::Schema4Role,
            symbol: symbol.to_string(),
            dictionary_version: SYMBOL_DICTIONARY_VERSION,
        })
}

/// Find the canonical resource symbol for one PROP resource TGI, when known.
pub fn find_resource_by_tgi(tgi: Tgi) -> Option<&'static ResourceSymbol> {
    RESOURCE_SYMBOLS.iter().find(|entry| entry.tgi == tgi)
}

/// Find the canonical property symbol for one 32-bit property hash, when known.
pub fn find_property_by_id(property_id: u32) -> Option<&'static PropertySymbol> {
    PROPERTY_SYMBOLS
        .iter()
        .find(|entry| entry.property_id == property_id)
}

/// Find the canonical file type symbol for one DBPF type ID, when known.
pub fn find_type_by_id(type_id: u32) -> Option<&'static FileTypeSymbol> {
    FILE_TYPE_SYMBOLS
        .iter()
        .find(|entry| entry.type_id == type_id)
}

/// Find the canonical deposit symbol for one deposit state-map instance ID, when known.
pub fn find_deposit_by_instance(instance: u32) -> Option<&'static DepositSymbol> {
    DEPOSIT_SYMBOLS
        .iter()
        .find(|entry| entry.instance == instance)
}

/// Return `true` when `name` is a canonical symbol or uses a reserved canonical namespace prefix.
///
/// Mod-local aliases such as `sanitizer`, `water_tower`, `operatingCost`, or `mymod.custom_tower`
/// return `false`; names such as `building.water_tower`, `prop.custom`, or `ui.custom` return
/// `true` and must be rejected by manifest validation.
pub fn is_reserved_symbol_name(name: &str) -> bool {
    RESERVED_SYMBOL_PREFIXES
        .iter()
        .any(|prefix| name.starts_with(prefix))
        || RESOURCE_SYMBOLS.iter().any(|entry| entry.symbol == name)
        || PROPERTY_SYMBOLS.iter().any(|entry| entry.symbol == name)
        || FILE_TYPE_SYMBOLS.iter().any(|entry| entry.symbol == name)
        || DEPOSIT_SYMBOLS.iter().any(|entry| entry.symbol == name)
        || SCHEMA4_ROLES.iter().any(|entry| entry.symbol == name)
}

/// Iterate every canonical resource symbol in table order.
pub fn resource_symbols() -> impl Iterator<Item = &'static ResourceSymbol> {
    RESOURCE_SYMBOLS.iter()
}

/// Iterate every canonical property symbol in table order.
pub fn property_symbols() -> impl Iterator<Item = &'static PropertySymbol> {
    PROPERTY_SYMBOLS.iter()
}

/// Iterate every canonical DBPF file type symbol in table order.
pub fn file_type_symbols() -> impl Iterator<Item = &'static FileTypeSymbol> {
    FILE_TYPE_SYMBOLS.iter()
}

/// Iterate every canonical deposit symbol in table order.
pub fn deposit_symbols() -> impl Iterator<Item = &'static DepositSymbol> {
    DEPOSIT_SYMBOLS.iter()
}

/// Iterate every preserved Schema 4 resource role in table order.
pub fn schema4_roles() -> impl Iterator<Item = &'static Schema4RoleEntry> {
    SCHEMA4_ROLES.iter()
}

/// Iterate every canonical symbol name paired with its category across all tables.
pub fn all_symbols() -> impl Iterator<Item = (&'static str, SymbolCategory)> {
    RESOURCE_SYMBOLS
        .iter()
        .map(|entry| (entry.symbol, SymbolCategory::Resource))
        .chain(
            PROPERTY_SYMBOLS
                .iter()
                .map(|entry| (entry.symbol, SymbolCategory::Property)),
        )
        .chain(
            FILE_TYPE_SYMBOLS
                .iter()
                .map(|entry| (entry.symbol, SymbolCategory::FileType)),
        )
        .chain(
            DEPOSIT_SYMBOLS
                .iter()
                .map(|entry| (entry.symbol, SymbolCategory::Deposit)),
        )
        .chain(
            SCHEMA4_ROLES
                .iter()
                .map(|entry| (entry.symbol, SymbolCategory::Schema4Role)),
        )
}
