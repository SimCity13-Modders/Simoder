//! Typed PROP alias, command, observer, access-policy, and host-binding script types.

use std::fmt;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use simoder_core::Tgi;
use simoder_formats::{BuildingInstanceSnapshot, PropObservation, PropScope, PropValue};

use super::ScriptError;

/// Validated manifest property symbol alias exposed to `simoder.props`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PropertyAlias {
    /// Alias key declared in `mod.toml` `[symbols.properties]`.
    pub name: String,
    /// Resolved 32-bit FNV-1 PROP property hash.
    pub property_id: u32,
    /// Author-declared provenance source tag.
    pub source: String,
    /// Optional author-declared PROP type name from `[symbols.properties]` (`type = "float"`, ...).
    #[serde(default)]
    pub declared_type: Option<String>,
}

/// Discriminated typed PROP mutation action queued by `simoder.props.set`, `clear`, or typed helpers.
#[derive(Debug, Clone, PartialEq)]
pub enum PropCommandAction {
    /// Queue an absolute validated typed override for the addressed scope.
    Set {
        /// Validated scalar or array PROP value.
        value: PropValue,
        /// Target scope (`Definition` by default).
        scope: PropScope,
    },
    /// Queue removal of this script's previous dynamic override for the addressed scope.
    Clear {
        /// Target scope (`Definition` by default).
        scope: PropScope,
    },
}

impl PropCommandAction {
    /// Convenience constructor for a finite scalar float definition override.
    pub fn set_float(value: f32) -> Self {
        Self::Set {
            value: PropValue::Scalar(simoder_formats::Value::Float(value)),
            scope: PropScope::Definition,
        }
    }

    /// Convenience constructor for clearing this script's definition override.
    pub const fn clear_definition() -> Self {
        Self::Clear {
            scope: PropScope::Definition,
        }
    }
}

/// Buffered PROP mutation emitted by one successful script callback before transaction commit.
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptPatchCommand {
    /// Target `0x00B1B104` PROP resource TGI.
    pub target: Tgi,
    /// Target 32-bit FNV-1 property identifier.
    pub property_id: u32,
    /// Queued typed mutation action.
    pub action: PropCommandAction,
    /// Resolved symbol alias metadata when addressed through `[symbols.properties]`.
    pub symbol_origin: Option<PropertyAlias>,
    /// Default provenance source when no explicit alias source is bound.
    pub default_source: &'static str,
}

/// Thread-safe host observation bridge supplying retained/live typed `PROP` values.
pub trait PropObserver: Send + Sync {
    /// Read one typed observation for `(target, property_id, scope, live)`, or `None` if unobserved.
    fn read_prop(
        &self,
        target: Tgi,
        property_id: u32,
        scope: &PropScope,
        live: bool,
    ) -> Result<Option<PropObservation>, ScriptError>;

    /// Inspect a PROP resource's typed property entries, or `None` when unavailable.
    fn inspect_resource(
        &self,
        target: Tgi,
    ) -> Result<Option<simoder_formats::PropResourceInspection>, ScriptError> {
        let _ = target;
        Ok(None)
    }

    /// Return the latest read-only snapshot of live placed building instances.
    ///
    /// Hosts without a building feed return an empty list.
    fn list_instances(&self) -> Result<Vec<BuildingInstanceSnapshot>, ScriptError> {
        Ok(Vec::new())
    }
}

/// Read/write access policy enforced for an attached [`PropHostAccess::Attached`] host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct PropAccessPolicy {
    /// Whether `simoder.props` read/inspect calls are permitted.
    pub can_read: bool,
    /// Whether `simoder.props` set/clear/apply calls are permitted.
    pub can_write: bool,
}

impl PropAccessPolicy {
    /// Convenience constructor granting both read and write access.
    pub const fn read_write() -> Self {
        Self {
            can_read: true,
            can_write: true,
        }
    }

    /// Convenience constructor granting read access only.
    pub const fn read_only() -> Self {
        Self {
            can_read: true,
            can_write: false,
        }
    }

    /// Convenience constructor granting write access only.
    pub const fn write_only() -> Self {
        Self {
            can_read: false,
            can_write: true,
        }
    }
}

/// Strongly typed host binding determining which `simoder.props` operations are admitted.
#[derive(Clone, Default)]
pub enum PropHostAccess {
    /// Standalone mode with no game PROP host; `hasCapability("game.props.*")` is `false`.
    #[default]
    Detached,
    /// Preparation staging mode; writes validate aliases/limits offline, reads are rejected.
    Preparation,
    /// Full attached runtime host backed by an authoritative [`PropObserver`].
    Attached {
        /// Authoritative observation/inspection host.
        observer: Arc<dyn PropObserver>,
        /// Read/write policy enforced on every script call.
        policy: PropAccessPolicy,
    },
}

impl PropHostAccess {
    /// Attach `observer` with default read/write policy (convenience for tests and standalone hosts).
    pub fn attached(observer: Arc<dyn PropObserver>) -> Self {
        Self::Attached {
            observer,
            policy: PropAccessPolicy::read_write(),
        }
    }

    /// Attach `observer` with an explicit [`PropAccessPolicy`].
    pub fn attached_with_policy(observer: Arc<dyn PropObserver>, policy: PropAccessPolicy) -> Self {
        Self::Attached { observer, policy }
    }
}

impl fmt::Debug for PropHostAccess {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Detached => f.write_str("Detached"),
            Self::Preparation => f.write_str("Preparation"),
            Self::Attached { .. } => f.write_str("Attached(<PropObserver>)"),
        }
    }
}
