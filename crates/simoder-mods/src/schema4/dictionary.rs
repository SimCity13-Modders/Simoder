#![forbid(unsafe_code)]

//! Schema 4 adapter over the single-owner canonical symbol dictionary.
//!
//! A Schema 4 mod names **roles** (`terrain.height`, `city.deposits.coal`, `ui.thumb`, …), never
//! `TYPE:GROUP:INSTANCE` identities. The canonical role table and deposit state-map instance IDs
//! live once in [`simoder_formats::symbol_dictionary`]; this module keeps the Schema 4 public
//! surface ([`RESOURCE_DICTIONARY_VERSION`], [`RESOURCE_ROLES`], [`resolve_role`],
//! [`resolve_role_kind`], and the typed error messages naming "dictionary v1") delegating directly
//! to that table so there is zero duplicate hex data.
//!
//! The dictionary is versioned independently of the mod format. Only the per-city deposit-map
//! instance ids are pinned (the retail `sc-map` `EcologyLayer` state ids); terrain rasters and UI
//! artwork are assigned by the in-memory DBPF synthesis stage, which owns their native TGIs.
//!
//! The role table stays at resource dictionary v1 when the canonical symbol dictionary grows
//! additively (for example the region-prop resources/properties in canonical v2): Schema 4
//! derived-cache keys and existing "dictionary v1" diagnostics depend on the role table, not on
//! the broader symbol catalog.

use thiserror::Error;

pub use simoder_formats::symbol_dictionary::{
    Schema4NativeIdentity as NativeIdentity, Schema4RoleEntry as ResourceRole,
    Schema4RoleKind as RoleKind,
};

/// Version of the Schema 4 resource-role dictionary.
///
/// Pinned to 1: the eleven-role table and its derived-cache/diagnostic surface are independent of
/// additive canonical-symbol verification (the canonical symbol dictionary is v2). Every
/// [`UnknownRoleError`] and [`RoleLookupError`] names this version so an author can tell a loader
/// mismatch from a typo.
pub const RESOURCE_DICTIONARY_VERSION: u32 = 1;

/// Every role in resource dictionary v1, in table order.
///
/// Delegates to [`simoder_formats::symbol_dictionary::SCHEMA4_ROLES`]; terrain roles cover the
/// three authored terrain data rasters, deposit roles pin the retail per-city state instance ids
/// from ADR-0004, and UI roles name the region-map artwork slots.
pub const RESOURCE_ROLES: [ResourceRole; 11] = simoder_formats::symbol_dictionary::SCHEMA4_ROLES;

/// Resolve one role name through resource dictionary [`RESOURCE_DICTIONARY_VERSION`].
///
/// # Errors
///
/// Returns [`UnknownRoleError`] naming the role and the dictionary version when the role is not in
/// the v1 table. There is no fallback resolution.
pub fn resolve_role(role: &str) -> Result<&'static ResourceRole, UnknownRoleError> {
    simoder_formats::symbol_dictionary::lookup_schema4_role(role).map_err(|_| UnknownRoleError {
        role: role.to_string(),
        dictionary_version: RESOURCE_DICTIONARY_VERSION,
    })
}

/// Resolve one role name and require it to have the expected [`RoleKind`].
///
/// # Errors
///
/// Returns [`RoleLookupError::Unknown`] for an unknown role and
/// [`RoleLookupError::WrongKind`] when the role exists but belongs to another slot.
pub fn resolve_role_kind(
    role: &str,
    expected: RoleKind,
) -> Result<&'static ResourceRole, RoleLookupError> {
    let entry = resolve_role(role)?;
    if entry.kind() != expected {
        return Err(RoleLookupError::WrongKind {
            role: role.to_string(),
            expected,
            actual: entry.kind(),
            dictionary_version: RESOURCE_DICTIONARY_VERSION,
        });
    }
    Ok(entry)
}

/// Unknown role name rejected by the resource-role dictionary.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error(
    "unknown resource role '{role}' in resource dictionary v{dictionary_version} \
     (known roles: terrain.height, terrain.water, terrain.pollution, city.deposits.coal, \
     city.deposits.ore, city.deposits.oil, city.deposits.water, ui.thumb, ui.isometricMap, \
     ui.loadingBackdrop, ui.browseSellSheet)"
)]
pub struct UnknownRoleError {
    /// The unrecognized role text.
    role: String,
    /// Dictionary version that was consulted.
    dictionary_version: u32,
}

impl UnknownRoleError {
    /// The unrecognized role text.
    pub fn role(&self) -> &str {
        &self.role
    }

    /// Dictionary version that was consulted.
    pub const fn dictionary_version(&self) -> u32 {
        self.dictionary_version
    }
}

/// Role resolution failure that also checks the resource kind expected by a slot.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RoleLookupError {
    /// The role is not in the dictionary.
    #[error(transparent)]
    Unknown(#[from] UnknownRoleError),
    /// The role exists but cannot fill this slot.
    #[error(
        "resource role '{role}' is a {actual} role in resource dictionary v{dictionary_version}, \
         not a {expected} role"
    )]
    WrongKind {
        /// The role used in the wrong slot.
        role: String,
        /// Kind the slot requires.
        expected: RoleKind,
        /// Kind the dictionary records for the role.
        actual: RoleKind,
        /// Dictionary version that was consulted.
        dictionary_version: u32,
    },
}
