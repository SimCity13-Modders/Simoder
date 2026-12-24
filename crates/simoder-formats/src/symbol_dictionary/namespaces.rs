//! Single-owner nested constant namespaces derived from the canonical symbol tables.
//!
//! Both the generated Luau/TypeScript declarations and the runtime `api.symbols` /
//! `simoder.symbols` constant tables walk the same tree, so dotted canonical names are grouped
//! identically everywhere and no namespace mapping is hand-maintained twice.

use std::collections::BTreeMap;

use super::catalog::{
    DEPOSIT_SYMBOLS, FILE_TYPE_SYMBOLS, PROPERTY_SYMBOLS, RESOURCE_SYMBOLS, SCHEMA4_ROLES,
};

/// One node in a constant symbol namespace tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SymbolNamespaceEntry {
    /// Leaf entry whose value is the exact canonical dotted symbol name.
    Symbol(&'static str),
    /// Nested namespace table keyed by the next dotted segment.
    Namespace(SymbolNamespaceMap),
}

/// One namespace level: dotted segment -> leaf symbol or nested namespace.
pub type SymbolNamespaceMap = BTreeMap<String, SymbolNamespaceEntry>;

/// All frozen constant namespaces exposed by the symbol API.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolNamespaces {
    /// `building.*` resources keyed below `buildings`.
    pub buildings: SymbolNamespaceMap,
    /// `prop.resource.*` resources keyed below `resources`.
    pub resources: SymbolNamespaceMap,
    /// `prop.*` properties keyed below `props` and nested by remaining dotted segments.
    pub props: SymbolNamespaceMap,
    /// `deposit.*` symbols keyed below `deposits`.
    pub deposits: SymbolNamespaceMap,
    /// `type.*` file type symbols keyed below `types`.
    pub types: SymbolNamespaceMap,
    /// Preserved Schema 4 roles keyed below `schema4` and nested by every dotted segment.
    pub schema4: SymbolNamespaceMap,
}

/// Build the nested constant namespace tree from the static canonical symbol tables.
pub fn symbol_namespaces() -> SymbolNamespaces {
    let mut buildings = SymbolNamespaceMap::new();
    let mut resources = SymbolNamespaceMap::new();
    let mut props = SymbolNamespaceMap::new();
    let mut deposits = SymbolNamespaceMap::new();
    let mut types = SymbolNamespaceMap::new();
    let mut schema4 = SymbolNamespaceMap::new();
    for entry in &RESOURCE_SYMBOLS {
        if let Some(relative) = entry.symbol.strip_prefix("building.") {
            insert_symbol(&mut buildings, relative, entry.symbol);
        } else if let Some(relative) = entry.symbol.strip_prefix("prop.resource.") {
            insert_symbol(&mut resources, relative, entry.symbol);
        }
    }
    for entry in &PROPERTY_SYMBOLS {
        if let Some(relative) = entry.symbol.strip_prefix("prop.") {
            insert_symbol(&mut props, relative, entry.symbol);
        }
    }
    for entry in &DEPOSIT_SYMBOLS {
        if let Some(relative) = entry.symbol.strip_prefix("deposit.") {
            insert_symbol(&mut deposits, relative, entry.symbol);
        }
    }
    for entry in &FILE_TYPE_SYMBOLS {
        if let Some(relative) = entry.symbol.strip_prefix("type.") {
            insert_symbol(&mut types, relative, entry.symbol);
        }
    }
    for entry in &SCHEMA4_ROLES {
        insert_symbol(&mut schema4, entry.symbol, entry.symbol);
    }
    SymbolNamespaces {
        buildings,
        resources,
        props,
        deposits,
        types,
        schema4,
    }
}

/// Insert one dotted relative path as nested namespace maps with a leaf holding the full symbol.
fn insert_symbol(map: &mut SymbolNamespaceMap, relative: &str, symbol: &'static str) {
    let segments: Vec<&str> = relative
        .split('.')
        .filter(|segment| !segment.is_empty())
        .collect();
    insert_segments(map, &segments, symbol);
}

/// Recursive dotted-segment insertion that keeps the first deterministic definition on collision.
fn insert_segments(map: &mut SymbolNamespaceMap, segments: &[&str], symbol: &'static str) {
    let Some((head, rest)) = segments.split_first() else {
        return;
    };
    if rest.is_empty() {
        map.entry((*head).to_string())
            .or_insert(SymbolNamespaceEntry::Symbol(symbol));
        return;
    }
    let entry = map
        .entry((*head).to_string())
        .or_insert_with(|| SymbolNamespaceEntry::Namespace(SymbolNamespaceMap::new()));
    if let SymbolNamespaceEntry::Namespace(child) = entry {
        insert_segments(child, rest, symbol);
    }
}
