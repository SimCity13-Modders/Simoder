//! Versioned cross-mod interface registry with owner-scoped registration, minimum-version
//! resolution, and automatic generation retirement on HotReload or disable.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::types::{ModIdentity, ScriptError};

/// Verified owner-namespaced interface identifier (`"<owner_mod_id>:<interface_name>"`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct InterfaceKey {
    /// Verified mod ID owning this interface.
    pub owner_mod_id: String,
    /// Interface name unique within `owner_mod_id`.
    pub name: String,
}

impl InterfaceKey {
    /// Construct and validate an owner-namespaced [`InterfaceKey`].
    pub fn new(
        owner_mod_id: impl Into<String>,
        name: impl Into<String>,
    ) -> Result<Self, ScriptError> {
        let owner_mod_id = owner_mod_id.into();
        let name = name.into();
        if owner_mod_id.is_empty() || name.is_empty() {
            return Err(ScriptError::EventError(
                "interface owner mod ID and name must not be empty".into(),
            ));
        }
        if name.contains(':')
            || name.contains('/')
            || name.chars().any(char::is_whitespace)
        {
            return Err(ScriptError::EventError(format!(
                "invalid interface name '{name}': must not contain ':', '/', or whitespace"
            )));
        }
        Ok(Self { owner_mod_id, name })
    }
}

/// Published metadata for a registered cross-mod interface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceDescriptor {
    /// Active mod identity owning this interface generation.
    pub owner: ModIdentity,
    /// Interface name within `owner.mod_id`.
    pub name: String,
    /// Author-declared interface version (`>= 1`).
    pub version: u32,
    /// Callable method names exported by this interface.
    pub methods: BTreeSet<String>,
}

/// Authoritative registry of live cross-mod interfaces bound to active mod generations.
#[derive(Default)]
pub struct InterfaceRegistry {
    entries: BTreeMap<InterfaceKey, InterfaceDescriptor>,
}

impl InterfaceRegistry {
    /// Create an empty [`InterfaceRegistry`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Register or replace an interface owned by `owner`.
    pub fn register(
        &mut self,
        owner: ModIdentity,
        name: &str,
        version: u32,
        methods: Vec<String>,
    ) -> Result<InterfaceDescriptor, ScriptError> {
        if version == 0 {
            return Err(ScriptError::EventError(
                "interface version must be >= 1".into(),
            ));
        }
        if methods.is_empty() || methods.iter().any(|m| m.trim().is_empty()) {
            return Err(ScriptError::EventError(
                "interface must declare at least one non-empty method".into(),
            ));
        }
        let key = InterfaceKey::new(owner.mod_id.clone(), name)?;
        if let Some(existing) = self.entries.get(&key)
            && existing.owner.generation == owner.generation
        {
            return Err(ScriptError::EventError(format!(
                "interface '{}:{}' is already registered in generation {}",
                owner.mod_id, name, owner.generation
            )));
        }
        let desc = InterfaceDescriptor {
            owner,
            name: name.to_owned(),
            version,
            methods: methods.into_iter().collect(),
        };
        self.entries.insert(key, desc.clone());
        Ok(desc)
    }

    /// Resolve a live interface by `(target_mod_id, name)` with optional minimum version check.
    pub fn resolve(
        &self,
        target_mod_id: &str,
        name: &str,
        min_version: Option<u32>,
    ) -> Result<InterfaceDescriptor, ScriptError> {
        let key = InterfaceKey::new(target_mod_id, name)?;
        let desc = self.entries.get(&key).ok_or_else(|| {
            ScriptError::StaleHandle(format!(
                "interface '{target_mod_id}:{name}' is not registered"
            ))
        })?;
        if let Some(min) = min_version
            && desc.version < min
        {
            return Err(ScriptError::EventError(format!(
                "interface '{target_mod_id}:{name}' version {} is below required {min}",
                desc.version
            )));
        }
        Ok(desc.clone())
    }

    /// Check whether an interface exists and satisfies `min_version`.
    pub fn has(&self, target_mod_id: &str, name: &str, min_version: Option<u32>) -> bool {
        self.resolve(target_mod_id, name, min_version).is_ok()
    }

    /// Retire all interfaces registered by `owner` when its generation is unloaded or replaced.
    pub fn retire_generation(&mut self, owner: &ModIdentity) {
        self.entries.retain(|_, desc| &desc.owner != owner);
    }
}
