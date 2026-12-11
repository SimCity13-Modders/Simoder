#![forbid(unsafe_code)]

//! Strict mod-root region declaration document (`region.toon`, `MiamiCenter/Simoder#50` item 1).
//!
//! A mod ships at most one region declaration, as `region.toon` in its root directory. The extension
//! and loader follow the workspace rule for documents that authorize loader behavior: the strict
//! `.toon` family (`state.toon`, `native_trust.toon`, `keybinds.toon`) loaded through
//! [`simoder_formats::load_strict_toon`], not the TOML manifest. That single loader owns the size
//! bound, the UTF-8 check, and the symbolic-link/reparse-point rejection, so this module adds only
//! the schema.
//!
//! # Document schema
//!
//! ```text
//! region:
//!   id: superflat
//!   resources[1]: assets/terrain.package
//!   city[2]{box,environment,sideMeters}:
//!     box-a,4096,4096
//!     box-b,8192,8192
//! preferredSlot: 7
//! ```
//!
//! `region` is the [`RegionDeclaration`] parser and validator, so an unknown field, an empty id, a
//! reserved environment `0`, a duplicate environment, an invalid raster combination, or a retail
//! package name fails here before the loader sees a declaration. `preferredSlot` is a suggestion the
//! loader may remap; it cannot force a slot. Retail owns the region-list positions `0..=14` and the
//! city box slots `1026..=1041`, so a preference inside either range is remapped to the lowest free
//! position with a logged reason (and a legacy stored retail position is migrated on the next
//! startup). Two coexisting region mods also need distinct region ids and distinct city
//! environments, because the engine keys one dimension profile per environment.

use std::path::Path;

use serde::Deserialize;
use simoder_formats::load_strict_toon;

use crate::config;
use crate::region_manifest::RegionDeclaration;
use crate::types::ModError;

/// Strict TOON schema of a mod's `region.toon` document.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RegionDeclarationDocument {
    /// Declared region, already validated by [`RegionDeclaration`].
    region: RegionDeclaration,
    /// Slot the mod would like for its region, when the document suggests one.
    #[serde(default)]
    preferred_slot: Option<u32>,
}

impl RegionDeclarationDocument {
    /// The validated region declaration.
    pub const fn declaration(&self) -> &RegionDeclaration {
        &self.region
    }

    /// The slot the document suggests, if any.
    ///
    /// The loader grants a suggestion only when it is free and outside the reserved retail ranges
    /// (region-list positions `0..=14` and city box slots `1026..=1041`); a reserved or taken
    /// suggestion is remapped with a reported reason and never displaces a retail region.
    pub const fn preferred_slot(&self) -> Option<u32> {
        self.preferred_slot
    }

    /// Declared region identifier.
    pub fn region_id(&self) -> &str {
        self.region.region_id()
    }
}

/// Load the region declaration document from a mod's root directory.
///
/// Returns `Ok(None)` when the mod ships no `region.toon`, which is the common case: a mod without a
/// declaration is not a mod error. A present document is decoded by the shared strict TOON loader, so
/// a symbolic link, a reparse point, an oversized file, invalid UTF-8, an unknown field, or a
/// declaration rejected by [`RegionDeclaration`] is returned as a [`ModError`].
///
/// # Errors
///
/// Returns [`ModError::Format`] for every parse, validation, and file-safety failure.
pub fn load_region_declaration(
    mod_directory: &Path,
) -> Result<Option<RegionDeclarationDocument>, ModError> {
    let path = mod_directory.join(config::REGION_DECLARATION_FILE_NAME);
    Ok(load_strict_toon::<RegionDeclarationDocument>(&path)?)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    const TABULAR_DOCUMENT: &str = "region:\n  id: superflat\n  resources[1]: assets/terrain.package\n  city[2]{box,environment,sideMeters}:\n    box-a,4096,4096\n    box-b,8192,8192\npreferredSlot: 7\n";

    fn write_document(directory: &Path, text: &str) {
        fs::write(
            directory.join(config::REGION_DECLARATION_FILE_NAME),
            text,
        )
        .expect("region.toon fixture is writable");
    }

    #[test]
    fn a_document_parses_into_a_validated_region_and_its_preference() {
        let dir = tempfile::tempdir().expect("temporary mod directory");
        write_document(dir.path(), TABULAR_DOCUMENT);

        let document = load_region_declaration(dir.path())
            .expect("declaration loads")
            .expect("declaration is present");

        assert_eq!(document.region_id(), "superflat");
        assert_eq!(document.preferred_slot(), Some(7));
        assert_eq!(
            document.declaration().resources(),
            ["assets/terrain.package".to_string()]
        );
        assert_eq!(document.declaration().cities().len(), 2);
        assert_eq!(document.declaration().cities()[1].environment(), 8192);
        assert_eq!(document.declaration().cities()[1].profile().side_meters(), 8192);
    }

    #[test]
    fn a_mod_without_a_document_is_not_an_error() {
        let dir = tempfile::tempdir().expect("temporary mod directory");
        assert_eq!(
            load_region_declaration(dir.path()).expect("absence is not an error"),
            None
        );
    }

    #[test]
    fn the_preference_is_optional() {
        let dir = tempfile::tempdir().expect("temporary mod directory");
        write_document(dir.path(), "region:\n  id: superflat\n");
        let document = load_region_declaration(dir.path())
            .expect("declaration loads")
            .expect("declaration is present");
        assert_eq!(document.preferred_slot(), None);
        assert!(document.declaration().cities().is_empty());
    }

    #[test]
    fn unknown_fields_are_rejected() {
        let dir = tempfile::tempdir().expect("temporary mod directory");
        write_document(dir.path(), "region:\n  id: superflat\nmystery: 1\n");
        let error = load_region_declaration(dir.path()).expect_err("unknown field is rejected");
        assert!(error.to_string().contains("unknown"), "{error}");
    }

    #[test]
    fn an_invalid_declaration_is_rejected_before_the_loader_sees_it() {
        let dir = tempfile::tempdir().expect("temporary mod directory");
        write_document(
            dir.path(),
            "region:\n  id: superflat\n  city[1]{box,environment,sideMeters}:\n    box-a,0,4096\n",
        );
        let error = load_region_declaration(dir.path()).expect_err("reserved environment is refused");
        assert!(
            error.to_string().contains("reserved for vanilla cities"),
            "{error}"
        );

        write_document(
            dir.path(),
            "region:\n  id: superflat\n  resources[1]: SimCityData.package\n",
        );
        let error =
            load_region_declaration(dir.path()).expect_err("retail package is refused");
        assert!(
            error.to_string().contains("cannot be redistributed"),
            "{error}"
        );
    }
}
