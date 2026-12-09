#![forbid(unsafe_code)]

//! Value types and closed error set for the mod-facing hook registry.

use std::fmt;

use strum::{Display, EnumString, IntoStaticStr, VariantArray};

use crate::hooks::seams::RegionSeam;

/// Maximum hooks one mod may hold at once, across every live generation.
pub const MAX_HOOKS_PER_OWNER: usize = 8;

/// Registry owner key reserved for `Simoder-Base`, which owns no manifest identifier.
pub const BASE_OWNER_ID: &str = "__base";

/// How a mod participates in one native seam.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Display, EnumString, IntoStaticStr,
    VariantArray,
)]
#[strum(serialize_all = "camelCase")]
pub enum HookKind {
    /// Observe the call and optionally deny it; the stock body still decides the result.
    Pre,
    /// Observe the call after the stock body and replace its result.
    Post,
    /// Replace the body entirely, including running the original body on a substituted `this`.
    Override,
    /// Loader-installed operand or detour patch: recorded so the registry is the single source of
    /// truth for what is live, never installable or detachable by a mod.
    Patch,
}

impl HookKind {
    /// Whether this build can honour a mod request for the kind.
    ///
    /// `Override` needs the method-body relocation primitive tracked in [#48], and `Patch` is
    /// reserved for the loader's own bootstrap set, so neither is installable from a mod.
    ///
    /// [#48]: https://gitea.local/MiamiCenter/Simoder/issues/48
    pub const fn is_supported(self) -> bool {
        matches!(self, Self::Pre | Self::Post)
    }
}

/// Stable identity of one registered hook.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct HookId(u64);

impl HookId {
    /// Build an identifier from its raw counter value.
    pub const fn from_raw(raw: u64) -> Self {
        Self(raw)
    }

    /// Return the identifier as a `u64`, suitable for crossing into a script host.
    pub const fn as_u64(self) -> u64 {
        self.0
    }
}

impl fmt::Display for HookId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "hook#{}", self.0)
    }
}

/// Mod identity that owns a hook, including the load generation it was registered under.
///
/// A hot reload replaces the generation. Hooks are frozen while a reload draft is open, and
/// disabling or unloading a mod removes every generation it registered.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct HookOwner {
    /// Manifest identifier of the owning mod.
    pub mod_id: String,
    /// Load generation of the owning mod, starting at `1`.
    pub generation: u64,
}

impl HookOwner {
    /// Build an owner, rejecting empty identifiers and generation `0`.
    pub fn new(mod_id: impl Into<String>, generation: u64) -> Result<Self, HookError> {
        let mod_id = mod_id.into();
        if mod_id.trim().is_empty() {
            return Err(HookError::InvalidOwner("mod id must not be empty".into()));
        }
        if generation == 0 {
            return Err(HookError::InvalidOwner(
                "generation must be at least 1".into(),
            ));
        }
        Ok(Self { mod_id, generation })
    }
}

impl fmt::Display for HookOwner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}@gen{}", self.mod_id, self.generation)
    }
}

/// What a mod asked to hook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookDescriptor {
    /// Native seam from the qualified `10.3.6.0` set.
    pub seam: RegionSeam,
    /// Participation kind.
    pub kind: HookKind,
    /// Owning mod generation.
    pub owner: HookOwner,
}

impl HookDescriptor {
    /// Build a descriptor.
    pub fn new(seam: RegionSeam, kind: HookKind, owner: HookOwner) -> Self {
        Self { seam, kind, owner }
    }
}

/// Lifecycle state of one registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Display)]
#[strum(serialize_all = "camelCase")]
pub enum HookState {
    /// Validated and recorded, but no native installer is attached to this registry.
    Declared,
    /// The attached installer accepted the seam, so the detour is live.
    Installed,
    /// Installed by the loader before any mod capability existed; not detachable per seam.
    Bootstrap,
}

/// How a newer generation adopted an existing record, so a failed initializer can hand it back
/// unchanged instead of deleting a hook the previous generation still owns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HookAdoption {
    /// Generation that owned the record before the takeover.
    pub generation: u64,
    /// Kind that generation had registered.
    pub kind: HookKind,
}

/// Read-only projection of one registration, returned by
/// [`crate::hooks::HookRegistry::list`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookRecord {
    /// Registration identity.
    pub id: HookId,
    /// Native seam.
    pub seam: RegionSeam,
    /// Participation kind.
    pub kind: HookKind,
    /// Owning mod generation.
    pub owner: HookOwner,
    /// Current lifecycle state.
    pub state: HookState,
    /// Pre-takeover owner of this record, when a newer generation re-declared the seam.
    ///
    /// Internal rollback detail: it is not projected into the mod-facing Lua record.
    pub(crate) adopted_from: Option<HookAdoption>,
}

/// Closed set of registry failures; every message names the seam, owner, or limit involved.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HookError {
    /// The owner identity is unusable.
    #[error("invalid hook owner: {0}")]
    InvalidOwner(String),
    /// The owner identifier is reserved for the loader's bootstrap batch.
    #[error("owner '{mod_id}' is reserved for the loader bootstrap batch")]
    ReservedOwner {
        /// Reserved identifier.
        mod_id: String,
    },
    /// The seam is qualified but not installable in this build.
    #[error("seam {seam} is not installable by mods in this build")]
    NotInstallable {
        /// Rejected seam.
        seam: RegionSeam,
    },
    /// The kind needs a capability this build does not have yet.
    #[error("hook kind {kind} is not supported yet for seam {seam}")]
    UnsupportedKind {
        /// Rejected seam.
        seam: RegionSeam,
        /// Rejected kind.
        kind: HookKind,
    },
    /// Another mod already owns this seam.
    #[error("seam {seam} is already hooked by {existing} ({existing_kind})")]
    Conflict {
        /// Contested seam.
        seam: RegionSeam,
        /// Current owner.
        existing: HookOwner,
        /// Current kind.
        existing_kind: HookKind,
    },
    /// The owner reached [`MAX_HOOKS_PER_OWNER`].
    #[error("owner {owner} already holds {limit} hooks")]
    OwnerLimit {
        /// Offending owner.
        owner: HookOwner,
        /// Applied limit.
        limit: usize,
    },
    /// The owner generation is older than one already registered for the same mod.
    #[error("{mod_id} is already registered at generation {registered}, not {requested}")]
    StaleGeneration {
        /// Mod identifier.
        mod_id: String,
        /// Newest registered generation.
        registered: u64,
        /// Requested generation.
        requested: u64,
    },
    /// The registration does not exist.
    #[error("unknown {id}")]
    UnknownHook {
        /// Missing registration.
        id: HookId,
    },
    /// The caller does not own the registration.
    #[error("{id} is owned by {actual}, not {requested}")]
    ForeignHook {
        /// Registration identity.
        id: HookId,
        /// Registered owner.
        actual: HookOwner,
        /// Caller's owner.
        requested: HookOwner,
    },
    /// The native installer refused or failed the seam.
    #[error("native installer refused seam {seam}: {reason}")]
    InstallerFailed {
        /// Seam being installed.
        seam: RegionSeam,
        /// Installer-provided reason.
        reason: String,
    },
    /// The seam belongs to the loader's bootstrap set and cannot be detached per seam.
    #[error("seam {seam} was installed by the loader at bootstrap and cannot be detached")]
    BootstrapHook {
        /// Bootstrap seam.
        seam: RegionSeam,
    },
}
