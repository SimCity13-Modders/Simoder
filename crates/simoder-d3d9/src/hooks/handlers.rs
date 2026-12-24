#![forbid(unsafe_code)]

//! Per-seam `Pre`/`Post` handler contract — the dispatch side of one mod hook.
//!
//! Legacy prototype retained for the unwired region `Pre`/`Post` entry-detour experiment. The
//! v2 registry/chain in `hooks::registry` and `hooks::chain` replaces the one-handler-per-seam
//! model with multi-owner snapshots; this module is kept compiling until its remaining callers
//! and tests are migrated.

use std::collections::BTreeMap;
use std::sync::Arc;

use parking_lot::RwLock;

use crate::hooks::registry::HookInstaller;
use crate::hooks::types::{EngineSeam, HookKind};

/// The verified calling convention of a seam entry.
///
/// `thiscall` passes `this` in `ECX`; the remaining arguments are `stack_args` bytes on the stack. A
/// seam whose retail signature has not been verified is [`SeamAbi::Unknown`], and a `Pre`/`Post`
/// hook must fail closed on it rather than guess how the result is returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeamAbi {
    /// `thiscall` with `stack_args` stack bytes, returning `void`.
    ThiscallVoid {
        /// Bytes of stack arguments after `this`.
        stack_args: u16,
    },
    /// `thiscall` with `stack_args` stack bytes, returning a 32-bit value in `EAX`.
    ThiscallEax {
        /// Bytes of stack arguments after `this`.
        stack_args: u16,
    },
    /// `thiscall` with `stack_args` stack bytes, returning `EDX:EAX`.
    ThiscallEdxEax {
        /// Bytes of stack arguments after `this`.
        stack_args: u16,
    },
    /// `thiscall` with `stack_args` stack bytes, returning an `f32` in `ST0`.
    ThiscallSt0 {
        /// Bytes of stack arguments after `this`.
        stack_args: u16,
    },
    /// `stdcall` with `stack_args` stack bytes, returning a 32-bit value in `EAX`.
    StdcallEax {
        /// Bytes of stack arguments (popped by the callee).
        stack_args: u16,
    },
    /// `cdecl` with zero stack arguments, returning an IEEE-754 `f64` in `ST0`.
    CdeclF64,
    /// `cdecl` with `stack_args` stack bytes, returning `void` (caller cleans the stack).
    CdeclVoid {
        /// Bytes of stack arguments (cleaned by the caller).
        stack_args: u16,
    },
    /// The retail signature is not verified; a hook must refuse this seam.
    Unknown,
}

impl SeamAbi {
    /// Whether the convention is verified (anything but [`Self::Unknown`]).
    pub const fn is_known(self) -> bool {
        !matches!(self, Self::Unknown)
    }
}

/// What a `Pre` handler decides before the stock body runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreVerdict {
    /// Run the stock body.
    Allow,
    /// Skip the stock body and return a refused result.
    Deny,
}

/// The verified native return value of a seam, tagged by the seam's calling convention.
///
/// The 32-bit build returns 64-bit integers through `EDX:EAX` and floats through `ST0`; a `Post`
/// handler replaces one or the other, never a mixture the seam does not use.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum NativeReturn {
    /// A `thiscall` 64-bit `EDX:EAX` result (`low` = EAX, `high` = EDX).
    ThiscallEdxEax {
        /// EAX (low 32 bits).
        low: u32,
        /// EDX (high 32 bits).
        high: u32,
    },
    /// A float `ST0` result, kept as raw IEEE-754 bits.
    Float32St0 {
        /// The raw `f32` bits returned in `ST0`.
        bits: u32,
    },
}

impl NativeReturn {
    /// The `thiscall` `EDX:EAX` view of the value, or `None` for a float result.
    pub fn as_thiscall(self) -> Option<(u32, u32)> {
        match self {
            Self::ThiscallEdxEax { low, high } => Some((low, high)),
            Self::Float32St0 { .. } => None,
        }
    }

    /// The `f32` view of the value, or `None` for a `thiscall` result.
    pub fn as_f32(self) -> Option<f32> {
        match self {
            Self::Float32St0 { bits } => Some(f32::from_bits(bits)),
            Self::ThiscallEdxEax { .. } => None,
        }
    }
}

/// What a `Post` handler decides about the stock result.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PostVerdict {
    /// Keep the stock result.
    Keep,
    /// Replace the stock result with `value`.
    Replace(NativeReturn),
}

/// One seam's `Pre`/`Post` logic.
pub trait SeamHandler: Send + Sync {
    /// Decide whether the stock body runs; the default allows it.
    fn pre(&self, _seam: EngineSeam) -> PreVerdict {
        PreVerdict::Allow
    }

    /// Decide the returned value after the stock body; the default keeps it.
    fn post(&self, _seam: EngineSeam, _result: NativeReturn) -> PostVerdict {
        PostVerdict::Keep
    }
}

/// One handler per seam, registered by the script bridge and read by [`PrePostInstaller`].
#[derive(Default)]
pub struct SeamHandlerRegistry {
    handlers: RwLock<BTreeMap<EngineSeam, Arc<dyn SeamHandler>>>,
}

impl SeamHandlerRegistry {
    /// Build an empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Register `handler` for `seam`; a second registration for the same seam is a conflict.
    pub fn register(
        &self,
        seam: impl Into<EngineSeam>,
        handler: Arc<dyn SeamHandler>,
    ) -> Result<(), String> {
        let seam = seam.into();
        let mut handlers = self.handlers.write();
        if handlers.contains_key(&seam) {
            return Err(format!("seam '{seam}' already has a Pre/Post handler"));
        }
        handlers.insert(seam, handler);
        Ok(())
    }

    /// Remove and return the handler for `seam`, if one is registered.
    pub fn unregister(&self, seam: impl Into<EngineSeam>) -> Option<Arc<dyn SeamHandler>> {
        self.handlers.write().remove(&seam.into())
    }

    /// Return the handler for `seam`, if one is registered.
    pub fn get(&self, seam: impl Into<EngineSeam>) -> Option<Arc<dyn SeamHandler>> {
        self.handlers.read().get(&seam.into()).cloned()
    }

    /// Number of registered handlers.
    pub fn len(&self) -> usize {
        self.handlers.read().len()
    }

    /// Whether no handler is registered.
    pub fn is_empty(&self) -> bool {
        self.handlers.read().is_empty()
    }
}

/// The registry's `Pre`/`Post` installer: checks the seam's handler and verified ABI before patching.
///
/// The native entry detour is the game-verified step; until it is wired, [`HookInstaller::install`]
/// refuses instead of reporting a live hook that patches nothing.
pub struct PrePostInstaller {
    handlers: Arc<SeamHandlerRegistry>,
}

impl PrePostInstaller {
    /// Build an installer that reads handlers from `handlers`.
    pub fn new(handlers: Arc<SeamHandlerRegistry>) -> Self {
        Self { handlers }
    }
}

impl PrePostInstaller {
    /// Reject a seam that has no handler or no verified calling convention.
    fn validate(&self, seam: EngineSeam) -> Result<(), String> {
        if self.handlers.get(seam).is_none() {
            return Err(format!("no Pre/Post handler registered for seam '{seam}'"));
        }
        let abi = match seam {
            EngineSeam::Region(s) => s.abi(),
            EngineSeam::Traffic(s) => s.abi(),
            EngineSeam::Clock(s) => s.abi(),
        };
        if !abi.is_known() {
            return Err(format!(
                "seam '{seam}' has an unverified calling convention; refusing a blind hook"
            ));
        }
        Ok(())
    }
}

impl HookInstaller for PrePostInstaller {
    #[cfg(all(windows, target_arch = "x86", not(test)))]
    fn install(&self, seam: EngineSeam, kind: HookKind) -> Result<(), String> {
        self.validate(seam)?;
        let EngineSeam::Region(region_seam) = seam else {
            return Err(format!(
                "traffic seam '{seam}' is managed through api.traffic rather than raw Pre/Post detours"
            ));
        };
        match kind {
            HookKind::Pre => crate::win32_detour_install::install_pre_hook(
                region_seam,
                Arc::clone(&self.handlers),
            ),
            HookKind::Post => crate::win32_detour_install::install_post_hook(
                region_seam,
                Arc::clone(&self.handlers),
            ),
            _ => Err(format!("'{kind}' is not a Pre/Post install")),
        }
    }

    #[cfg(not(all(windows, target_arch = "x86", not(test))))]
    fn install(&self, seam: EngineSeam, kind: HookKind) -> Result<(), String> {
        self.validate(seam)?;
        Err(format!(
            "native {kind} hook for seam '{seam}' is only available on the x86 release build"
        ))
    }

    #[cfg(all(windows, target_arch = "x86", not(test)))]
    fn uninstall(&self, seam: EngineSeam, _kind: HookKind) -> Result<(), String> {
        match seam {
            EngineSeam::Region(region_seam) => {
                crate::win32_detour_install::uninstall_hook(region_seam)
            }
            EngineSeam::Traffic(_) | EngineSeam::Clock(_) => Ok(()),
        }
    }

    #[cfg(not(all(windows, target_arch = "x86", not(test))))]
    fn uninstall(&self, _seam: EngineSeam, _kind: HookKind) -> Result<(), String> {
        // Nothing is installed on a non-x86 build, so removal is a no-op.
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::domains::region::RegionSeam;

    struct AlwaysAllow;

    impl SeamHandler for AlwaysAllow {
        fn post(&self, _seam: EngineSeam, result: NativeReturn) -> PostVerdict {
            PostVerdict::Replace(result)
        }
    }

    struct AlwaysDeny;

    impl SeamHandler for AlwaysDeny {
        fn pre(&self, _seam: EngineSeam) -> PreVerdict {
            PreVerdict::Deny
        }
    }

    fn installer_with(seam: RegionSeam) -> PrePostInstaller {
        let handlers = Arc::new(SeamHandlerRegistry::new());
        handlers.register(seam, Arc::new(AlwaysAllow)).unwrap();
        PrePostInstaller::new(handlers)
    }

    #[test]
    fn registers_one_handler_per_seam_and_rejects_a_second() {
        let registry = SeamHandlerRegistry::new();
        registry
            .register(RegionSeam::ZoningGridInit, Arc::new(AlwaysAllow))
            .unwrap();
        assert_eq!(registry.len(), 1);
        assert!(
            registry
                .register(RegionSeam::ZoningGridInit, Arc::new(AlwaysDeny))
                .is_err()
        );
        assert_eq!(registry.len(), 1);
    }

    #[test]
    fn unregister_removes_only_the_named_seam() {
        let registry = SeamHandlerRegistry::new();
        registry
            .register(RegionSeam::ZoningGridInit, Arc::new(AlwaysAllow))
            .unwrap();
        registry
            .register(RegionSeam::ZoningGridShutdown, Arc::new(AlwaysDeny))
            .unwrap();
        assert!(registry.unregister(RegionSeam::ZoningGridInit).is_some());
        assert!(registry.get(RegionSeam::ZoningGridInit).is_none());
        assert!(registry.get(RegionSeam::ZoningGridShutdown).is_some());
        assert_eq!(registry.len(), 1);
    }

    #[test]
    fn handler_verdicts_round_trip() {
        let allow = AlwaysAllow;
        assert_eq!(
            allow.pre(RegionSeam::ZoningGridInit.into()),
            PreVerdict::Allow
        );
        assert_eq!(
            allow.post(
                RegionSeam::ZoningGridInit.into(),
                NativeReturn::ThiscallEdxEax { low: 7, high: 0 }
            ),
            PostVerdict::Replace(NativeReturn::ThiscallEdxEax { low: 7, high: 0 })
        );

        let deny = AlwaysDeny;
        assert_eq!(
            deny.pre(RegionSeam::ZoningGridInit.into()),
            PreVerdict::Deny
        );
    }

    #[test]
    fn native_return_views_match_the_tag() {
        let pair = NativeReturn::ThiscallEdxEax { low: 1, high: 2 };
        assert_eq!(pair.as_thiscall(), Some((1, 2)));
        assert!(pair.as_f32().is_none());

        let float = NativeReturn::Float32St0 {
            bits: 1.5f32.to_bits(),
        };
        assert!(float.as_thiscall().is_none());
        assert_eq!(float.as_f32(), Some(1.5));
    }

    #[test]
    fn verified_seams_expose_their_abi_and_the_rest_fail_closed() {
        // Four detour seams verified in `region_engine::hooks`.
        assert_eq!(
            RegionSeam::ZoningGridInit.abi(),
            SeamAbi::ThiscallEax { stack_args: 20 }
        );
        assert_eq!(
            RegionSeam::ZoningGridShutdown.abi(),
            SeamAbi::ThiscallVoid { stack_args: 0 }
        );
        assert_eq!(
            RegionSeam::TerrainScaleSetter.abi(),
            SeamAbi::ThiscallVoid { stack_args: 4 }
        );
        assert_eq!(
            RegionSeam::TerrainMaxScaleSetter.abi(),
            SeamAbi::ThiscallVoid { stack_args: 4 }
        );
        // Three more verified from the live retail image (`ret imm16` + `mov eax, ...`).
        assert_eq!(
            RegionSeam::ZoningGridPointQuery.abi(),
            SeamAbi::ThiscallEax { stack_args: 12 }
        );
        assert_eq!(
            RegionSeam::ZoningGridPolyQuery.abi(),
            SeamAbi::ThiscallEax { stack_args: 16 }
        );
        assert_eq!(
            RegionSeam::ZoningGridParcelQuery.abi(),
            SeamAbi::ThiscallEax { stack_args: 12 }
        );
        // The remaining entry seams return void (pure stack teardown, no value materialised).
        assert_eq!(
            RegionSeam::ZoningGridRemoveParcel.abi(),
            SeamAbi::ThiscallVoid { stack_args: 4 }
        );
        assert_eq!(
            RegionSeam::ZoningGridAddOrUpdateParcel.abi(),
            SeamAbi::ThiscallVoid { stack_args: 4 }
        );
        assert_eq!(
            RegionSeam::UpdatePhysicsMap.abi(),
            SeamAbi::CdeclVoid { stack_args: 24 }
        );
        // A non-entry seam has no verified convention and fails closed.
        assert_eq!(RegionSeam::EcoGameGrid.abi(), SeamAbi::Unknown);
        assert!(!RegionSeam::EcoGameGrid.abi().is_known());
    }

    #[test]
    fn installer_refuses_a_seam_without_a_handler() {
        let installer = PrePostInstaller::new(Arc::new(SeamHandlerRegistry::new()));
        let error = installer
            .install(RegionSeam::ZoningGridInit.into(), HookKind::Pre)
            .expect_err("no handler registered");
        assert!(error.contains("no Pre/Post handler"));
    }

    #[test]
    fn installer_refuses_an_unverified_abi_before_the_native_step() {
        // `EcoGameGrid` is not a procedure entry, so its calling convention stays Unknown.
        let error = installer_with(RegionSeam::EcoGameGrid)
            .install(RegionSeam::EcoGameGrid.into(), HookKind::Pre)
            .expect_err("unverified ABI");
        assert!(error.contains("unverified calling convention"));
    }

    #[test]
    fn installer_refuses_the_native_step_off_the_x86_release_build() {
        let installer = installer_with(RegionSeam::ZoningGridInit);
        let error = installer
            .install(RegionSeam::ZoningGridInit.into(), HookKind::Pre)
            .expect_err("host build has no native detour");
        assert!(error.contains("x86 release build"));
        assert!(
            installer
                .uninstall(RegionSeam::ZoningGridInit.into(), HookKind::Pre)
                .is_ok()
        );
    }
}
