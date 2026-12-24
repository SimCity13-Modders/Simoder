//! Shared symbol-dictionary data types, closed enums, and typed lookup errors.
//!
//! Every canonical Simoder symbol is a static [`str`] entry in one of the five catalog tables in
//! `catalog.rs`. The structs here carry the immutable identity, property type or Schema 4
//! native identity, and the repository provenance needed to audit where each hex value came from.

use std::fmt;

use simoder_core::Tgi;
use strum::{EnumString, IntoStaticStr, VariantArray};
use thiserror::Error;

use crate::sc_properties::PropType;

/// Broad class of a canonical symbol table entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, VariantArray, IntoStaticStr, EnumString)]
#[strum(serialize_all = "snake_case")]
pub enum SymbolCategory {
    /// A PROP resource TGI definition (`building.*` / `prop.resource.*`).
    Resource,
    /// A `0x00B1B104` PROP property hash (`prop.*`).
    Property,
    /// A DBPF file type ID (`type.*`).
    FileType,
    /// A native deposit state-map instance ID (`deposit.*`).
    Deposit,
    /// A preserved Schema 4 resource role (`terrain.*`, `city.deposits.*`, `ui.*`).
    Schema4Role,
}

impl SymbolCategory {
    /// Stable lowercase category name used in diagnostics.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Resource => "resource",
            Self::Property => "property",
            Self::FileType => "file type",
            Self::Deposit => "deposit",
            Self::Schema4Role => "Schema 4 role",
        }
    }

    /// Stable snake_case category name used by the script symbol API and generated declarations.
    pub const fn script_name(self) -> &'static str {
        match self {
            Self::Resource => "resource",
            Self::Property => "property",
            Self::FileType => "file_type",
            Self::Deposit => "deposit",
            Self::Schema4Role => "schema4_role",
        }
    }
}

impl fmt::Display for SymbolCategory {
    /// Format the category name used in lookup errors.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Repository evidence that pinned one canonical identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, VariantArray, IntoStaticStr, EnumString)]
#[strum(serialize_all = "snake_case")]
pub enum SymbolProvenance {
    /// Verified WaterTower/Sanitizer and Schema 2 PROP fixtures under `crates/simoder-d3d9`,
    /// `crates/simoder-scripting/tests`, and the maintained PROP documentation.
    PropHostTests,
    /// Existing Schema 4 resource-role dictionary v1 (`schema4/dictionary.rs` before delegation).
    Schema4Dictionary,
    /// Pinned Schema 4 synthesis retail table and structural payload builders.
    Schema4Synthesis,
    /// Runtime extraction inputs: the CapeTrinity neutral region-prop group/instances and the
    /// verified inner fields read from installed game data, pinned by the committed catalog,
    /// tests, synthesis module, and maintained docs listed in [`Self::source`].
    T3RuntimeExtraction,
    /// DBPF file type identifiers documented in the region format reference and changelog.
    RegionFormatReference,
}

impl SymbolProvenance {
    /// Repository location(s) that pin the symbol identity.
    pub const fn source(self) -> &'static str {
        match self {
            Self::PropHostTests => {
                "crates/simoder-d3d9/src/prop_host; crates/simoder-d3d9/src/base_bridge; \
                 crates/simoder-scripting/tests; docs/script-prop-api.md"
            }
            Self::Schema4Dictionary => {
                "crates/simoder-mods/src/schema4/dictionary.rs; \
                 crates/simoder-mods/tests/schema4_region_format.rs; \
                 docs/formats/region-mods.md"
            }
            Self::Schema4Synthesis => {
                "crates/simoder-mods/src/schema4/synthesis/retail.rs; \
                 crates/simoder-mods/src/schema4/synthesis/structural.rs; \
                 crates/simoder-mods/src/schema4/synthesis/region_props.rs; \
                 crates/simoder-mods/tests/schema4_retail_parity.rs; \
                 crates/simoder-mods/tests/schema4_structural.rs"
            }
            Self::T3RuntimeExtraction => {
                "crates/simoder-formats/src/symbol_dictionary/catalog.rs; \
                 crates/simoder-formats/tests/symbol_dictionary_tests.rs; \
                 crates/simoder-mods/src/schema4/synthesis/region_props.rs; \
                 crates/simoder-mods/tests/schema4_t3_symbols.rs; \
                 docs/formats/region-mods.md; \
                 docs/architecture/decisions/0010-canonical-symbol-dictionary.md"
            }
            Self::RegionFormatReference => {
                "docs/formats/region-mods.md (Hex->name reference); docs/changelog.md (#113)"
            }
        }
    }

    /// Stable snake_case provenance label exposed through the read-only script symbol API.
    pub const fn script_name(self) -> &'static str {
        match self {
            Self::PropHostTests => "prop_host_tests",
            Self::Schema4Dictionary => "schema4_dictionary",
            Self::Schema4Synthesis => "schema4_synthesis",
            Self::T3RuntimeExtraction => "t3_runtime_extraction",
            Self::RegionFormatReference => "region_format_reference",
        }
    }
}

impl fmt::Display for SymbolProvenance {
    /// Format the repository evidence source.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.source())
    }
}

/// Closed broad kind of a preserved Schema 4 resource role.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, VariantArray, IntoStaticStr, EnumString)]
#[strum(serialize_all = "kebab-case")]
pub enum Schema4RoleKind {
    /// Region/city terrain raster slot (`terrain.*`).
    TerrainRaster,
    /// Per-city deposit mask slot (`city.deposits.*`).
    DepositMap,
    /// Region/city UI artwork slot (`ui.*`).
    UiImage,
}

impl Schema4RoleKind {
    /// Stable human-readable kind name used in Schema 4 diagnostics.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TerrainRaster => "terrain raster",
            Self::DepositMap => "deposit map",
            Self::UiImage => "ui image",
        }
    }
}

impl fmt::Display for Schema4RoleKind {
    /// Format the kind name used in Schema 4 diagnostics.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Native identity the Schema 4 loader resolves for one role.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Schema4NativeIdentity {
    /// Per-city deposit-map state instance ID (`sc-map` `EcologyLayer`).
    DepositMap {
        /// Native deposit-map instance ID, for example `0xD779C976` for coal.
        instance: u32,
    },
    /// Identity owned by the in-memory DBPF synthesis stage (terrain rasters, UI artwork).
    SynthesisOwned,
}

/// One canonical PROP resource TGI definition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResourceSymbol {
    /// Canonical dotted symbol name.
    pub symbol: &'static str,
    /// Exact retail PROP resource TGI.
    pub tgi: Tgi,
    /// Short description of the verified resource.
    pub description: &'static str,
    /// Repository evidence pinning this identity.
    pub provenance: SymbolProvenance,
}

/// One canonical `0x00B1B104` PROP property hash.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PropertySymbol {
    /// Canonical dotted symbol name.
    pub symbol: &'static str,
    /// Exact 32-bit FNV-1 property hash.
    pub property_id: u32,
    /// Verified PROP value type of the property.
    pub prop_type: PropType,
    /// Short description of the verified property semantics.
    pub description: &'static str,
    /// Repository evidence pinning this identity.
    pub provenance: SymbolProvenance,
}

/// One canonical DBPF resource file type identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileTypeSymbol {
    /// Canonical dotted symbol name.
    pub symbol: &'static str,
    /// Exact DBPF type ID.
    pub type_id: u32,
    /// Short description of the file type.
    pub description: &'static str,
    /// Repository evidence pinning this identity.
    pub provenance: SymbolProvenance,
}

/// One canonical native deposit state-map instance ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DepositSymbol {
    /// Canonical dotted symbol name.
    pub symbol: &'static str,
    /// Native deposit-map state instance ID.
    pub instance: u32,
    /// Short description of the deposit resource.
    pub description: &'static str,
    /// Repository evidence pinning this identity.
    pub provenance: SymbolProvenance,
}

/// One preserved Schema 4 resource role entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Schema4RoleEntry {
    /// Stable dotted role name a Schema 4 mod writes.
    pub symbol: &'static str,
    /// Broad resource kind used for slot validation.
    pub kind: Schema4RoleKind,
    /// Native identity the loader resolves for this role.
    pub identity: Schema4NativeIdentity,
    /// Short description of the role slot.
    pub description: &'static str,
    /// Repository evidence pinning this role.
    pub provenance: SymbolProvenance,
}

impl Schema4RoleEntry {
    /// Stable dotted role name (`terrain.height`, `city.deposits.coal`, `ui.thumb`).
    pub const fn role(&self) -> &'static str {
        self.symbol
    }

    /// Broad resource kind used for slot validation.
    pub const fn kind(&self) -> Schema4RoleKind {
        self.kind
    }

    /// Native identity the loader resolves for this role.
    pub const fn identity(&self) -> Schema4NativeIdentity {
        self.identity
    }

    /// Deposit-map instance ID, when this role is a pinned deposit map.
    pub const fn deposit_map_instance(&self) -> Option<u32> {
        match self.identity {
            Schema4NativeIdentity::DepositMap { instance } => Some(instance),
            Schema4NativeIdentity::SynthesisOwned => None,
        }
    }
}

impl fmt::Display for Schema4RoleEntry {
    /// Format the stable role name.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.symbol)
    }
}

/// Typed canonical-symbol lookup failure that always names the dictionary version.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SymbolLookupError {
    /// A symbolic name was not present in the requested category table.
    #[error(
        "unknown {category} symbol '{symbol}' in canonical symbol dictionary v{dictionary_version}"
    )]
    UnknownSymbol {
        /// Table category that was searched.
        category: SymbolCategory,
        /// Unrecognized symbol text.
        symbol: String,
        /// Canonical symbol dictionary version consulted.
        dictionary_version: u32,
    },
    /// A numeric property ID was not present in the canonical property table.
    #[error(
        "unknown PROP property ID 0x{property_id:08X} in canonical symbol dictionary v{dictionary_version}"
    )]
    UnknownPropertyId {
        /// Unrecognized 32-bit property hash.
        property_id: u32,
        /// Canonical symbol dictionary version consulted.
        dictionary_version: u32,
    },
    /// A TGI was not present in the canonical resource table.
    #[error("unknown PROP resource TGI {tgi} in canonical symbol dictionary v{dictionary_version}")]
    UnknownResourceTgi {
        /// Unrecognized resource identity.
        tgi: Tgi,
        /// Canonical symbol dictionary version consulted.
        dictionary_version: u32,
    },
    /// A numeric file type ID was not present in the canonical file type table.
    #[error(
        "unknown DBPF file type 0x{type_id:08X} in canonical symbol dictionary v{dictionary_version}"
    )]
    UnknownFileTypeId {
        /// Unrecognized DBPF type ID.
        type_id: u32,
        /// Canonical symbol dictionary version consulted.
        dictionary_version: u32,
    },
    /// A deposit instance ID was not present in the canonical deposit table.
    #[error(
        "unknown deposit instance 0x{instance:08X} in canonical symbol dictionary v{dictionary_version}"
    )]
    UnknownDepositInstance {
        /// Unrecognized deposit state-map instance ID.
        instance: u32,
        /// Canonical symbol dictionary version consulted.
        dictionary_version: u32,
    },
}

impl SymbolLookupError {
    /// Canonical symbol dictionary version consulted for this failure.
    pub const fn dictionary_version(&self) -> u32 {
        match self {
            Self::UnknownSymbol {
                dictionary_version, ..
            }
            | Self::UnknownPropertyId {
                dictionary_version, ..
            }
            | Self::UnknownResourceTgi {
                dictionary_version, ..
            }
            | Self::UnknownFileTypeId {
                dictionary_version, ..
            }
            | Self::UnknownDepositInstance {
                dictionary_version, ..
            } => *dictionary_version,
        }
    }
}
