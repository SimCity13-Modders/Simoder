//! Canonical symbol-dictionary lookups for `simoder-mods` integration tests.
//!
//! Tests and fixtures resolve verified retail identities through the single-owner dictionary
//! instead of repeating raw hex. Genuinely unmapped or synthetic ids stay literal and are
//! documented at their use site.

use simoder_core::Tgi;
use simoder_formats::symbol_dictionary::{
    lookup_deposit_symbol, lookup_property_symbol, lookup_resource_symbol, lookup_type_symbol,
};

/// Canonical DBPF file type id for `symbol` (for example `"type.prop"`).
pub fn type_id(symbol: &str) -> u32 {
    lookup_type_symbol(symbol)
        .unwrap_or_else(|_| panic!("dictionary type symbol '{symbol}' exists"))
        .type_id
}

/// Canonical PROP property hash for `symbol` (for example `"prop.upkeep_cost"`).
pub fn property_id(symbol: &str) -> u32 {
    lookup_property_symbol(symbol)
        .unwrap_or_else(|_| panic!("dictionary property symbol '{symbol}' exists"))
        .property_id
}

/// Canonical PROP resource TGI for `symbol` (for example `"building.sanitizer"`).
pub fn resource_tgi(symbol: &str) -> Tgi {
    lookup_resource_symbol(symbol)
        .unwrap_or_else(|_| panic!("dictionary resource symbol '{symbol}' exists"))
        .tgi
}

/// Canonical native deposit state-map instance for `symbol` (for example `"deposit.coal"`).
pub fn deposit_instance(symbol: &str) -> u32 {
    lookup_deposit_symbol(symbol)
        .unwrap_or_else(|_| panic!("dictionary deposit symbol '{symbol}' exists"))
        .instance
}
