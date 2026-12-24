//! Deterministic Luau and TypeScript declaration generation for the canonical symbol API.
//!
//! Both renderers derive every union type, category, and nested constant namespace from the
//! static canonical tables in `super::catalog` and [`super::namespaces`], so there is no second
//! hand-maintained name or hex table. An optional [`LocalGameCatalog`] contributes only a bounded
//! header summary (scanned package and indexed PROP counts); local package contents are never
//! serialized into generated declarations.

use std::fmt::Write as _;

use super::SYMBOL_DICTIONARY_VERSION;
use super::catalog::{
    DEPOSIT_SYMBOLS, FILE_TYPE_SYMBOLS, PROPERTY_SYMBOLS, RESOURCE_SYMBOLS, SCHEMA4_ROLES,
};
use super::local_catalog::LocalGameCatalog;
use super::namespaces::{SymbolNamespaceEntry, SymbolNamespaceMap, symbol_namespaces};

/// Render deterministic Luau declarations for the canonical symbol dictionary.
///
/// The emitted text contains the `CanonicalResourceSymbol`, `CanonicalPropertySymbol`,
/// `CanonicalDepositSymbol`, `CanonicalFileTypeSymbol`, and `Schema4RoleSymbol` literal unions,
/// the `SimoderSymbolDescriptor` and `SimoderSymbolsApi` types, and nested constant namespace
/// types generated from the canonical tables. When `local` is `Some`, a bounded header comment
/// records the number of scanned local packages and indexed PROP definitions.
pub fn render_luau_declarations(local: Option<&LocalGameCatalog>) -> String {
    let namespaces = symbol_namespaces();
    let mut out = String::new();
    writeln!(
        out,
        "-- Simoder canonical symbol dictionary v{SYMBOL_DICTIONARY_VERSION} declarations \
         (generated from simoder_formats::symbol_dictionary; do not edit)."
    )
    .expect("writing to String cannot fail");
    if let Some(local) = local {
        writeln!(out, "-- {}", local_summary(local)).expect("writing to String cannot fail");
    }
    out.push('\n');
    write_union(
        &mut out,
        "export type CanonicalResourceSymbol = ",
        RESOURCE_SYMBOLS.iter().map(|entry| entry.symbol),
        "",
    );
    write_union(
        &mut out,
        "export type CanonicalPropertySymbol = ",
        PROPERTY_SYMBOLS.iter().map(|entry| entry.symbol),
        "",
    );
    write_union(
        &mut out,
        "export type CanonicalDepositSymbol = ",
        DEPOSIT_SYMBOLS.iter().map(|entry| entry.symbol),
        "",
    );
    write_union(
        &mut out,
        "export type CanonicalFileTypeSymbol = ",
        FILE_TYPE_SYMBOLS.iter().map(|entry| entry.symbol),
        "",
    );
    write_union(
        &mut out,
        "export type Schema4RoleSymbol = ",
        SCHEMA4_ROLES.iter().map(|entry| entry.symbol),
        "",
    );
    writeln!(
        out,
        "export type CanonicalSymbolName = CanonicalResourceSymbol | \
         CanonicalPropertySymbol | CanonicalDepositSymbol | CanonicalFileTypeSymbol | \
         Schema4RoleSymbol"
    )
    .expect("writing to String cannot fail");
    writeln!(
        out,
        "export type SimoderSymbolCategory = \"resource\" | \"property\" | \"file_type\" | \
         \"deposit\" | \"schema4_role\""
    )
    .expect("writing to String cannot fail");
    out.push_str(
        "\nexport type SimoderSymbolDescriptor = {\n\
             \x20\x20\x20\x20symbol: CanonicalSymbolName,\n\
             \x20\x20\x20\x20category: SimoderSymbolCategory,\n\
             \x20\x20\x20\x20tgi: string?,\n\
             \x20\x20\x20\x20propertyId: number?,\n\
             \x20\x20\x20\x20typeId: number?,\n\
             \x20\x20\x20\x20instance: number?,\n\
             \x20\x20\x20\x20propType: string?,\n\
             \x20\x20\x20\x20provenance: string,\n\
             \x20\x20\x20\x20description: string,\n\
         }\n",
    );
    out.push_str(
        "\nexport type SimoderSymbolsApi = {\n\
             \x20\x20\x20\x20version: number,\n\
             \x20\x20\x20\x20resolve: (name: string) -> SimoderSymbolDescriptor?,\n\
             \x20\x20\x20\x20describeTgi: (tgi: string) -> SimoderSymbolDescriptor?,\n\
             \x20\x20\x20\x20describeProperty: (id: string | number) -> SimoderSymbolDescriptor?,\n\
             \x20\x20\x20\x20list: (category: SimoderSymbolCategory?) -> { CanonicalSymbolName },\n",
    );
    for (name, map) in [
        ("buildings", &namespaces.buildings),
        ("resources", &namespaces.resources),
        ("props", &namespaces.props),
        ("deposits", &namespaces.deposits),
        ("types", &namespaces.types),
        ("schema4", &namespaces.schema4),
    ] {
        writeln!(out, "    {name}: {},", luau_namespace(map))
            .expect("writing to String cannot fail");
    }
    out.push_str("}\n");
    out
}

/// Render deterministic TypeScript declarations for the canonical symbol dictionary.
///
/// The emitted text contains the five canonical literal union types, the
/// `SimoderSymbolDescriptor` and `SimoderSymbolsApi` interfaces, and nested constant namespace
/// types generated from the canonical tables. When `local` is `Some`, a bounded header comment
/// records the number of scanned local packages and indexed PROP definitions.
pub fn render_typescript_declarations(local: Option<&LocalGameCatalog>) -> String {
    let namespaces = symbol_namespaces();
    let mut out = String::new();
    writeln!(
        out,
        "// Simoder canonical symbol dictionary v{SYMBOL_DICTIONARY_VERSION} declarations \
         (generated from simoder_formats::symbol_dictionary; do not edit)."
    )
    .expect("writing to String cannot fail");
    if let Some(local) = local {
        writeln!(out, "// {}", local_summary(local)).expect("writing to String cannot fail");
    }
    out.push('\n');
    write_union(
        &mut out,
        "export type CanonicalResourceSymbol = ",
        RESOURCE_SYMBOLS.iter().map(|entry| entry.symbol),
        ";",
    );
    write_union(
        &mut out,
        "export type CanonicalPropertySymbol = ",
        PROPERTY_SYMBOLS.iter().map(|entry| entry.symbol),
        ";",
    );
    write_union(
        &mut out,
        "export type CanonicalDepositSymbol = ",
        DEPOSIT_SYMBOLS.iter().map(|entry| entry.symbol),
        ";",
    );
    write_union(
        &mut out,
        "export type CanonicalFileTypeSymbol = ",
        FILE_TYPE_SYMBOLS.iter().map(|entry| entry.symbol),
        ";",
    );
    write_union(
        &mut out,
        "export type Schema4RoleSymbol = ",
        SCHEMA4_ROLES.iter().map(|entry| entry.symbol),
        ";",
    );
    writeln!(
        out,
        "export type CanonicalSymbolName = CanonicalResourceSymbol | \
         CanonicalPropertySymbol | CanonicalDepositSymbol | CanonicalFileTypeSymbol | \
         Schema4RoleSymbol;"
    )
    .expect("writing to String cannot fail");
    writeln!(
        out,
        "export type SimoderSymbolCategory = \"resource\" | \"property\" | \"file_type\" | \
         \"deposit\" | \"schema4_role\";"
    )
    .expect("writing to String cannot fail");
    out.push_str(
        "\nexport interface SimoderSymbolDescriptor {\n\
             \x20\x20\x20\x20readonly symbol: CanonicalSymbolName;\n\
             \x20\x20\x20\x20readonly category: SimoderSymbolCategory;\n\
             \x20\x20\x20\x20readonly tgi?: string;\n\
             \x20\x20\x20\x20readonly propertyId?: number;\n\
             \x20\x20\x20\x20readonly typeId?: number;\n\
             \x20\x20\x20\x20readonly instance?: number;\n\
             \x20\x20\x20\x20readonly propType?: string;\n\
             \x20\x20\x20\x20readonly provenance: string;\n\
             \x20\x20\x20\x20readonly description: string;\n\
         }\n",
    );
    out.push_str(
        "\nexport interface SimoderSymbolsApi {\n\
             \x20\x20\x20\x20readonly version: number;\n\
             \x20\x20\x20\x20resolve(name: string): SimoderSymbolDescriptor | null;\n\
             \x20\x20\x20\x20describeTgi(tgi: string): SimoderSymbolDescriptor | null;\n\
             \x20\x20\x20\x20describeProperty(id: string | number): SimoderSymbolDescriptor | null;\n\
             \x20\x20\x20\x20list(category?: SimoderSymbolCategory): readonly CanonicalSymbolName[];\n",
    );
    for (name, map) in [
        ("buildings", &namespaces.buildings),
        ("resources", &namespaces.resources),
        ("props", &namespaces.props),
        ("deposits", &namespaces.deposits),
        ("types", &namespaces.types),
        ("schema4", &namespaces.schema4),
    ] {
        writeln!(out, "    readonly {name}: {};", typescript_namespace(map))
            .expect("writing to String cannot fail");
    }
    out.push_str("}\n");
    out
}

/// Bounded local-catalog header summary shared by both declaration renderers.
fn local_summary(local: &LocalGameCatalog) -> String {
    format!(
        "Local game catalog: {} package(s) scanned, {} PROP definition(s) indexed, {} skipped.",
        local.package_count,
        local.entries.len(),
        local.skipped_entries
    )
}

/// Write one quoted literal union line (or `never`/`nil` when a future table were empty).
fn write_union(
    out: &mut String,
    prefix: &str,
    symbols: impl Iterator<Item = &'static str>,
    suffix: &str,
) {
    let members: Vec<String> = symbols.map(|symbol| format!("\"{symbol}\"")).collect();
    let body = if members.is_empty() {
        "never".to_string()
    } else {
        members.join(" | ")
    };
    writeln!(out, "{prefix}{body}{suffix}").expect("writing to String cannot fail");
}

/// Render one nested Luau table type from a namespace tree.
fn luau_namespace(map: &SymbolNamespaceMap) -> String {
    if map.is_empty() {
        return "{}".to_string();
    }
    let fields: Vec<String> = map
        .iter()
        .map(|(key, entry)| {
            let value = match entry {
                SymbolNamespaceEntry::Symbol(symbol) => format!("\"{symbol}\""),
                SymbolNamespaceEntry::Namespace(child) => luau_namespace(child),
            };
            format!("{}: {value}", luau_member_key(key))
        })
        .collect();
    format!("{{ {} }}", fields.join(", "))
}

/// Render one nested TypeScript object type from a namespace tree.
fn typescript_namespace(map: &SymbolNamespaceMap) -> String {
    if map.is_empty() {
        return "{}".to_string();
    }
    let fields: Vec<String> = map
        .iter()
        .map(|(key, entry)| {
            let value = match entry {
                SymbolNamespaceEntry::Symbol(symbol) => format!("\"{symbol}\""),
                SymbolNamespaceEntry::Namespace(child) => typescript_namespace(child),
            };
            format!("readonly {}: {value};", typescript_member_key(key))
        })
        .collect();
    format!("{{ {} }}", fields.join(" "))
}

/// Whether a dotted symbol segment is a valid unquoted Luau/TypeScript identifier.
fn is_identifier(segment: &str) -> bool {
    let mut chars = segment.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first == '_' || first.is_ascii_alphabetic())
        && chars.all(|ch| ch == '_' || ch.is_ascii_alphanumeric())
}

/// Format a namespace segment as a Luau table type key.
fn luau_member_key(segment: &str) -> String {
    if is_identifier(segment) {
        segment.to_string()
    } else {
        format!("[\"{}\"]", segment.replace('"', "\\\""))
    }
}

/// Format a namespace segment as a TypeScript object type key.
fn typescript_member_key(segment: &str) -> String {
    if is_identifier(segment) {
        segment.to_string()
    } else {
        format!("\"{}\"", segment.replace('"', "\\\""))
    }
}
