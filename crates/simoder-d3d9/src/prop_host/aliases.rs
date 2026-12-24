#![forbid(unsafe_code)]

//! Shared conversion of validated manifest `[symbols.resources]` / `[symbols.properties]`
//! catalogs into the scripting `ScriptDefinition` alias maps used by QuickJS and Luau.

use std::collections::BTreeMap;
use std::path::Path;

use simoder_core::Tgi;
use simoder_mods::ModDefinition;
use simoder_scripting::{PropertyAlias, ScriptDefinition};

/// Script-facing resource and property aliases loaded from one mod's validated manifest.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ScriptSymbolAliases {
    /// Named resource target aliases mapping alias key to [`Tgi`].
    pub resources: BTreeMap<String, Tgi>,
    /// Named property aliases including optional declared types.
    pub properties: BTreeMap<String, PropertyAlias>,
}

impl ScriptSymbolAliases {
    /// Convert aliases from a validated [`ModDefinition`].
    pub(crate) fn from_definition(definition: &ModDefinition) -> Self {
        let catalog = definition.symbols();
        let resources = catalog
            .resources
            .into_iter()
            .map(|(name, symbol)| (name, symbol.target))
            .collect();
        let properties = catalog
            .properties
            .into_iter()
            .map(|(name, symbol)| {
                (
                    name,
                    PropertyAlias {
                        name: symbol.name,
                        property_id: symbol.property_id,
                        source: symbol.source,
                        declared_type: symbol.declared_type,
                    },
                )
            })
            .collect();
        Self {
            resources,
            properties,
        }
    }
}

/// Load a mod directory's validated manifest and convert its symbol aliases for scripts.
pub(crate) fn load_script_symbol_aliases(root: &Path) -> Result<ScriptSymbolAliases, String> {
    let definition = simoder_mods::load_mod_definition(root)
        .map_err(|error| format!("invalid mod manifest while loading PROP symbols: {error}"))?;
    Ok(ScriptSymbolAliases::from_definition(&definition))
}

/// Load symbol aliases for Base-hosted Luau directories, falling back to an empty catalog when a
/// bare script directory has no validated manifest (preserving standalone/staging behavior).
pub(crate) fn load_optional_script_symbol_aliases(root: &Path) -> ScriptSymbolAliases {
    load_script_symbol_aliases(root).unwrap_or_default()
}

/// Populate a JavaScript/TypeScript [`ScriptDefinition`] with manifest symbol aliases.
pub(crate) fn populate_script_definition_aliases(
    definition: &mut ScriptDefinition,
    root: &Path,
) -> Result<(), String> {
    let aliases = load_script_symbol_aliases(root)?;
    definition.resource_aliases = aliases.resources;
    definition.property_aliases = aliases.properties;
    Ok(())
}
