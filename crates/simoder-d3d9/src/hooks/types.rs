#![forbid(unsafe_code)]

//! Value types and closed error set for the mod-facing hook registry and target chain.

use std::fmt;
use std::str::FromStr;
use std::sync::Arc;

use strum::{Display, EnumString, IntoStaticStr, VariantArray};

use crate::hooks::chain::HookCallback;
use crate::hooks::domains::{clock::ClockSeam, region::RegionSeam, traffic::TrafficSeam};
use crate::hooks::spec::InstallKind;
use crate::hooks::targets::TargetId;

/// Unified qualified native seam across all engine domains (region, traffic and clock).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EngineSeam {
    /// Region-expansion domain seam.
    Region(RegionSeam),
    /// Traffic-engine domain seam.
    Traffic(TrafficSeam),
    /// EAWebKit / SimCity clock-domain seam.
    Clock(ClockSeam),
}

/// Typed value shape exposed by a verified [`InstallKind::DataSlot`] seam.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Display, IntoStaticStr)]
#[strum(serialize_all = "camelCase")]
pub enum DataSlotType {
    /// 8-byte aligned IEEE-754 f64 cell.
    F64,
}

impl EngineSeam {
    /// Whether this seam is a procedure entry, the only shape a Pre/Post hook can wrap.
    pub const fn is_procedure_entry(self) -> bool {
        match self {
            Self::Region(seam) => seam.is_procedure_entry(),
            Self::Traffic(seam) => seam.is_procedure_entry(),
            Self::Clock(seam) => seam.is_procedure_entry(),
        }
    }

    /// How this seam is installed by the native layer.
    pub const fn install_kind(self) -> InstallKind {
        match self {
            Self::Region(seam) => seam.install_kind(),
            Self::Traffic(seam) => seam.install_kind(),
            Self::Clock(seam) => seam.install_kind(),
        }
    }

    /// Whether this seam is a [`InstallKind::PointerSlot`] that accepts [`HookKind::Override`].
    pub const fn is_pointer_slot_overridable(self) -> bool {
        matches!(self.install_kind(), InstallKind::PointerSlot)
    }

    /// Typed value shape when self is a [`InstallKind::DataSlot`], or None otherwise.
    pub const fn data_slot_type(self) -> Option<DataSlotType> {
        match self {
            Self::Clock(seam) => seam.data_slot_type(),
            Self::Region(_) | Self::Traffic(_) => None,
        }
    }
}

impl From<RegionSeam> for EngineSeam {
    /// Wrap a [`RegionSeam`] into [`EngineSeam`].
    fn from(seam: RegionSeam) -> Self {
        Self::Region(seam)
    }
}

impl From<TrafficSeam> for EngineSeam {
    /// Wrap a [`TrafficSeam`] into [`EngineSeam`].
    fn from(seam: TrafficSeam) -> Self {
        Self::Traffic(seam)
    }
}

impl From<ClockSeam> for EngineSeam {
    /// Wrap a [`ClockSeam`] into [`EngineSeam`].
    fn from(seam: ClockSeam) -> Self {
        Self::Clock(seam)
    }
}

impl fmt::Display for EngineSeam {
    /// Format the underlying domain seam name.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Region(seam) => fmt::Display::fmt(seam, f),
            Self::Traffic(seam) => fmt::Display::fmt(seam, f),
            Self::Clock(seam) => fmt::Display::fmt(seam, f),
        }
    }
}

impl FromStr for EngineSeam {
    type Err = ();

    /// Parse a seam name across region, traffic and clock domains.
    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        if let Ok(seam) = RegionSeam::from_str(raw) {
            return Ok(Self::Region(seam));
        }
        if let Ok(seam) = TrafficSeam::from_str(raw) {
            return Ok(Self::Traffic(seam));
        }
        if let Ok(seam) = ClockSeam::from_str(raw) {
            return Ok(Self::Clock(seam));
        }
        Err(())
    }
}

/// Registry owner key reserved for the loader's bootstrap and fixed base nodes.
pub const BASE_OWNER_ID: &str = "__base";

/// Maximum permitted length of a per-owner hook key.
pub const MAX_HOOK_KEY_LEN: usize = 128;

/// Origin of one hook owner, distinguishing loader/bootstrap, privileged Base and mod runtimes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Display, IntoStaticStr)]
#[strum(serialize_all = "kebab-case")]
pub enum OwnerOrigin {
    /// Loader bootstrap and fixed base nodes; reserved, never mintable by a mod.
    Loader,
    /// Reserved Base-privileged host capability.
    Base,
    /// Script mod generation (Luau or JavaScript/TypeScript).
    Script,
    /// Admitted native module generation.
    Native,
}

impl OwnerOrigin {
    /// Whether this origin belongs to the loader and cannot be minted by mod descriptors.
    pub const fn is_loader(self) -> bool {
        matches!(self, Self::Loader)
    }
}

/// How a mod participates in one target.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Display,
    EnumString,
    IntoStaticStr,
    VariantArray,
)]
#[strum(serialize_all = "camelCase")]
pub enum HookKind {
    /// Observe the call before the body; may mutate arguments/self, set a fallback or block
    /// (where the target policy permits blocking).
    Pre,
    /// Observe/replace the call result after the body; later post hooks see the replacement.
    Post,
    /// Replace the selected body while keeping pre/post hooks. Multiple overrides are ordered
    /// deterministically; the last active one wins and a lower one is reachable through next().
    Override,
    /// Shared typed read/write lease over a verified [`InstallKind::DataSlot`] seam.
    Data,
    /// Loader-installed non-entry patch: recorded for diagnostics, never mod-installable.
    Patch,
    /// Fixed loader-owned base body node for a loader-patched entry seam; never mod-installable
    /// or removable.
    Base,
}

impl HookKind {
    /// Whether a mod may ever request this kind (Base and Patch are loader-only).
    pub const fn is_mod_kind(self) -> bool {
        matches!(self, Self::Pre | Self::Post | Self::Override | Self::Data)
    }

    /// Default uniqueness key for a hook kind when the caller supplies none.
    pub const fn default_key(self) -> &'static str {
        match self {
            Self::Pre => "pre",
            Self::Post => "post",
            Self::Override => "override",
            Self::Data => "data",
            Self::Patch => "patch",
            Self::Base => "base",
        }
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

    /// Return the identifier as a u64, suitable for crossing into a script host.
    pub const fn as_u64(self) -> u64 {
        self.0
    }
}

impl fmt::Display for HookId {
    /// Format the hook identifier.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "hook#{}", self.0)
    }
}

/// Mod identity that owns a hook, including its origin and load generation.
///
/// A hot reload replaces the generation. Hooks are frozen while a reload draft is open, and
/// disabling or unloading a mod removes every generation it registered. The loader uses the
/// reserved [`BASE_OWNER_ID`] with [`OwnerOrigin::Loader`] for fixed base and patch records.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct HookOwner {
    /// Manifest identifier of the owning mod.
    pub mod_id: String,
    /// Load generation of the owning mod, starting at 1.
    pub generation: u64,
    /// Runtime origin that admitted the owner.
    pub origin: OwnerOrigin,
}

impl HookOwner {
    /// Build a script-origin owner, rejecting empty identifiers and generation 0.
    pub fn new(mod_id: impl Into<String>, generation: u64) -> Result<Self, HookError> {
        Self::with_origin(mod_id, generation, OwnerOrigin::Script)
    }

    /// Build an owner with an explicit runtime origin.
    pub fn with_origin(
        mod_id: impl Into<String>,
        generation: u64,
        origin: OwnerOrigin,
    ) -> Result<Self, HookError> {
        let mod_id = mod_id.into();
        if mod_id.trim().is_empty() {
            return Err(HookError::InvalidOwner("mod id must not be empty".into()));
        }
        if generation == 0 {
            return Err(HookError::InvalidOwner(
                "generation must be at least 1".into(),
            ));
        }
        Ok(Self {
            mod_id,
            generation,
            origin,
        })
    }

    /// Return the loader owner used for bootstrap and fixed base nodes.
    pub(crate) fn loader() -> Self {
        Self {
            mod_id: BASE_OWNER_ID.to_owned(),
            generation: 1,
            origin: OwnerOrigin::Loader,
        }
    }

    /// Whether this owner is the reserved loader/bootstrap owner.
    pub fn is_loader(&self) -> bool {
        self.mod_id == BASE_OWNER_ID || self.origin == OwnerOrigin::Loader
    }
}

impl fmt::Display for HookOwner {
    /// Format the owner as mod@generation, appending the origin when it is not Script.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}@gen{}", self.mod_id, self.generation)?;
        if self.origin != OwnerOrigin::Script {
            write!(f, "[{}]", self.origin)?;
        }
        Ok(())
    }
}

/// What a mod asked to hook.
#[derive(Clone)]
pub struct HookDescriptor {
    /// Build-pinned native seam from the qualified catalogue.
    pub seam: EngineSeam,
    /// Participation kind.
    pub kind: HookKind,
    /// Owning mod generation.
    pub owner: HookOwner,
    /// Per-owner uniqueness key; None selects the kind default.
    pub key: Option<String>,
    /// Explicit ordering priority (larger runs later / wins overrides).
    pub priority: i32,
    /// Callback implementation; None declares a no-op node.
    pub callback: Option<Arc<dyn HookCallback>>,
}

impl HookDescriptor {
    /// Build a descriptor with default key, priority 0 and no callback.
    pub fn new(seam: impl Into<EngineSeam>, kind: HookKind, owner: HookOwner) -> Self {
        Self {
            seam: seam.into(),
            kind,
            owner,
            key: None,
            priority: 0,
            callback: None,
        }
    }

    /// Set the per-owner uniqueness key.
    pub fn with_key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// Set the explicit ordering priority.
    pub fn with_priority(mut self, priority: i32) -> Self {
        self.priority = priority;
        self
    }

    /// Attach a callback implementation.
    pub fn with_callback(mut self, callback: Arc<dyn HookCallback>) -> Self {
        self.callback = Some(callback);
        self
    }
}

impl fmt::Debug for HookDescriptor {
    /// Show descriptor identity without formatting the callback payload.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HookDescriptor")
            .field("seam", &self.seam)
            .field("kind", &self.kind)
            .field("owner", &self.owner)
            .field("key", &self.key)
            .field("priority", &self.priority)
            .field("has_callback", &self.callback.is_some())
            .finish()
    }
}

/// Lifecycle state of one registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Display)]
#[strum(serialize_all = "camelCase")]
pub enum HookState {
    /// Validated and recorded, but no native installer is attached to this registry.
    Declared,
    /// The attached native installer accepted the target, so the dispatcher is live.
    Installed,
    /// Installed by the loader before any mod capability existed; not detachable per seam.
    Bootstrap,
}

/// How a newer generation adopted an existing record, so a failed initializer can hand it back
/// unchanged instead of deleting a hook the previous generation still owns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HookAdoption {
    /// Generation that owned the record before the takeover.
    pub generation: u64,
    /// Kind that generation had registered.
    pub kind: HookKind,
}

/// Read-only projection of one registration, returned by [`crate::hooks::HookRegistry::list`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookRecord {
    /// Registration identity.
    pub id: HookId,
    /// Native seam.
    pub seam: EngineSeam,
    /// Mod-facing target identity; None for loader-only non-entry patch records.
    pub target: Option<TargetId>,
    /// Participation kind.
    pub kind: HookKind,
    /// Per-owner uniqueness key.
    pub key: String,
    /// Explicit ordering priority.
    pub priority: i32,
    /// Monotonic registration sequence.
    pub order: u64,
    /// Owning mod generation.
    pub owner: HookOwner,
    /// Current lifecycle state.
    pub state: HookState,
    /// Whether this node is active in its target chain (override winner, pre/post/data/base).
    pub active: bool,
    /// Pre-takeover owner of this record, when a newer generation re-declared the same key.
    ///
    /// Internal rollback detail: it is not projected into the mod-facing record.
    pub(crate) adopted_from: Option<HookAdoption>,
}

/// Closed set of registry failures; every message names the seam, owner or target involved.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HookError {
    /// The owner identity is unusable.
    #[error("invalid hook owner: {0}")]
    InvalidOwner(String),
    /// The owner identifier or origin is reserved for the loader bootstrap batch.
    #[error("owner '{mod_id}' is reserved for the loader bootstrap batch")]
    ReservedOwner {
        /// Reserved identifier.
        mod_id: String,
    },
    /// The seam is qualified but not installable in this build.
    #[error("seam {seam} is not installable by mods in this build")]
    NotInstallable {
        /// Rejected seam.
        seam: EngineSeam,
    },
    /// The kind needs a capability this build does not have yet.
    #[error("hook kind {kind} is not supported yet for seam {seam}")]
    UnsupportedKind {
        /// Rejected seam.
        seam: EngineSeam,
        /// Rejected kind.
        kind: HookKind,
    },
    /// A fixed loader base seam refused override or block.
    #[error("hook kind {kind} is not supported on fixed loader base seam {seam}")]
    BaseSeamFixed {
        /// Fixed base seam.
        seam: EngineSeam,
        /// Refused kind.
        kind: HookKind,
    },
    /// A hook key is empty, too long or contains a control character.
    #[error("invalid hook key: {reason}")]
    InvalidKey {
        /// Why the key was rejected.
        reason: String,
    },
    /// The owner generation is older than one already registered for the same mod origin.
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
    /// The native installer refused or failed the target.
    #[error("native installer refused seam {seam}: {reason}")]
    InstallerFailed {
        /// Seam being installed.
        seam: EngineSeam,
        /// Installer-provided reason.
        reason: String,
    },
    /// The seam belongs to the loader's bootstrap set and cannot be detached per seam.
    #[error("seam {seam} was installed by the loader at bootstrap and cannot be detached")]
    BootstrapHook {
        /// Bootstrap seam.
        seam: EngineSeam,
    },
    /// A hook function handle expired after the target revision changed.
    #[error("hook function handle is stale or detached")]
    StaleHandle,
    /// A hook mutation was attempted from inside an active hook dispatch.
    #[error("hook mutations are not allowed during an active dispatch")]
    ReentrantMutation,
    /// The caller's owner is not active for the requested operation.
    #[error("hook owner {owner} is not active")]
    StaleOwner {
        /// Caller owner.
        owner: HookOwner,
    },
    /// The target is not hookable or not present.
    #[error("hook target '{target}' is not available: {reason}")]
    TargetUnavailable {
        /// Target name.
        target: String,
        /// Why it cannot be used.
        reason: String,
    },
}
