#![forbid(unsafe_code)]

//! Mod-facing target catalogue: class/method descriptors, verified call signatures, base policy
//! and field-layout metadata over the build-pinned seam enums.
//!
//! The seam enums in [`crate::hooks::domains`] remain the resolution identity used by
//! [`crate::hooks::spec`] and [`crate::hooks::PATCHED_SEAMS`]. A target descriptor adds the
//! mod-facing name, calling convention, argument and return shapes, and whether the loader owns
//! the body. Only targets listed here can be reached through the hooks API; call-site and
//! operand seams stay loader-only.

use std::fmt;
use std::str::FromStr;

use crate::hooks::domains::clock::ClockSeam;
use crate::hooks::domains::region::RegionSeam;
use crate::hooks::domains::traffic::TrafficSeam;
use crate::hooks::layout::ZONING_GRID_LAYOUT;
use crate::hooks::spec::InstallKind;
use crate::hooks::types::{EngineSeam, HookKind};

mod catalogue;
use crate::hooks::value::ValueType;
pub use catalogue::TARGETS;

/// Stable mod-facing target identity (the canonical dotted name).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TargetId(&'static str);

impl TargetId {
    /// Build a target identity from its canonical static name.
    pub const fn new(name: &'static str) -> Self {
        Self(name)
    }

    /// Return the canonical dotted name.
    pub const fn as_str(self) -> &'static str {
        self.0
    }
}

impl fmt::Display for TargetId {
    /// Show the canonical dotted target name.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl FromStr for TargetId {
    type Err = ();

    /// Resolve a canonical name or alias to a compiled target identity.
    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        resolve_target_name(raw)
            .map(|descriptor| descriptor.id)
            .ok_or(())
    }
}

/// Canonical target identities for the hook target catalogue.
pub mod ids {
    use super::TargetId;

    /// cZoningGrid::Init (fixed loader base seam).
    pub const ZONING_GRID_INIT: TargetId = TargetId::new("cZoningGrid.Init");
    /// cZoningGrid::Shutdown (fixed loader base seam).
    pub const ZONING_GRID_SHUTDOWN: TargetId = TargetId::new("cZoningGrid.Shutdown");
    /// cZoningGrid::RemoveParcel (fixed loader base seam).
    pub const ZONING_GRID_REMOVE_PARCEL: TargetId = TargetId::new("cZoningGrid.RemoveParcel");
    /// cZoningGrid::AddOrUpdateParcel (fixed loader base seam).
    pub const ZONING_GRID_ADD_OR_UPDATE_PARCEL: TargetId =
        TargetId::new("cZoningGrid.AddOrUpdateParcel");
    /// cZoningGrid::PointQuery (fixed loader base seam).
    pub const ZONING_GRID_POINT_QUERY: TargetId = TargetId::new("cZoningGrid.PointQuery");
    /// cZoningGrid::PolyQuery (fixed loader base seam).
    pub const ZONING_GRID_POLY_QUERY: TargetId = TargetId::new("cZoningGrid.PolyQuery");
    /// cZoningGrid::ParcelQuery (fixed loader base seam).
    pub const ZONING_GRID_PARCEL_QUERY: TargetId = TargetId::new("cZoningGrid.ParcelQuery");
    /// cTerrainGfx scale setter (fixed loader base seam).
    pub const TERRAIN_SCALE_SETTER: TargetId = TargetId::new("cTerrainGfx.TerrainScaleSetter");
    /// cGameAppMode::SendRegionLoadResult (fixed loader base seam).
    pub const SEND_REGION_LOAD_RESULT: TargetId =
        TargetId::new("cGameAppMode.SendRegionLoadResult");
    /// cGameAppMode::EndRegionLoad (fixed loader base seam).
    pub const END_REGION_LOAD: TargetId = TargetId::new("cGameAppMode.EndRegionLoad");
    /// UpdatePhysicsMap (free entry seam).
    pub const UPDATE_PHYSICS_MAP: TargetId = TargetId::new("region.UpdatePhysicsMap");
    /// cTerrainGfx vertical max-scale setter (verified anchor, loader-only).
    pub const TERRAIN_MAX_SCALE_SETTER: TargetId = TargetId::new("region.TerrainMaxScaleSetter");
    /// cTransportVehicle::DtUpdate (vtable slot 8).
    pub const TRAFFIC_DT_UPDATE: TargetId = TargetId::new("cTransportVehicle.DtUpdate");
    /// cTransportVehicle entry-lane selector (free entry seam).
    pub const TRAFFIC_ENTRY_LANE_CHOICE: TargetId =
        TargetId::new("cTransportVehicle.EntryLaneChoice");
    /// EAWebKit WTF::currentTime (free entry seam).
    pub const CLOCK_CURRENT_TIME: TargetId = TargetId::new("clock.WTF.currentTime");
    /// EAWebKit appTimeCallback pointer slot.
    pub const CLOCK_TIME_CALLBACK_SLOT: TargetId =
        TargetId::new("clock.EAWebKit.appTimeCallbackSlot");
    /// SimCity.exe appTimeCallback entry (free entry seam).
    pub const CLOCK_SIMCITY_TIME_CALLBACK: TargetId =
        TargetId::new("clock.SimCity.appTimeCallback");
    /// EAWebKit monotonic lastTime data slot.
    pub const CLOCK_LAST_TIME: TargetId = TargetId::new("clock.EAWebKit.lastTime");
}

/// Calling convention of a qualified target entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallConv {
    /// this pointer in ECX, remaining arguments on the stack.
    Thiscall,
    /// Arguments on the stack, callee pops them with ret imm16.
    Stdcall,
    /// Arguments on the stack, caller pops them after return.
    Cdecl,
}

impl CallConv {
    /// Stable lower-case name used in SDK metadata and diagnostics.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Thiscall => "thiscall",
            Self::Stdcall => "stdcall",
            Self::Cdecl => "cdecl",
        }
    }
}

/// Argument mutation policy for one declared parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArgAccess {
    /// Callback can observe the value only.
    ReadOnly,
    /// Callback can replace the value before the body runs.
    ReadWrite,
}

impl ArgAccess {
    /// Stable lower-case name used in SDK metadata.
    pub const fn name(self) -> &'static str {
        match self {
            Self::ReadOnly => "ro",
            Self::ReadWrite => "rw",
        }
    }
}

/// One declared target argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArgSpec {
    /// Stable argument name; positional names are used while RE is pending.
    pub name: &'static str,
    /// Value shape.
    pub ty: ValueType,
    /// Whether the callback may replace it.
    pub access: ArgAccess,
    /// True when the name/type is a documented placeholder awaiting RE confirmation.
    pub re_pending: bool,
}

/// Declared return shape of a callable target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReturnSpec {
    /// No return value.
    Void,
    /// 32-bit value in EAX.
    Eax(ValueType),
    /// 64-bit value in EDX:EAX.
    EdxEax,
    /// f32 returned in ST0.
    St0F32,
    /// f64 returned in ST0.
    St0F64,
}

impl ReturnSpec {
    /// Stable descriptor name used in SDK metadata.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Void => "void",
            Self::Eax(ValueType::I32) => "eax:i32",
            Self::Eax(ValueType::U32) => "eax:u32",
            Self::Eax(ValueType::Ptr) => "eax:ptr",
            Self::Eax(ValueType::F32) => "eax:f32",
            Self::Eax(ValueType::F64) => "eax:f64",
            Self::Eax(ValueType::U64) => "eax:u64",
            Self::EdxEax => "edx:eax",
            Self::St0F32 => "st0:f32",
            Self::St0F64 => "st0:f64",
        }
    }
}

/// Verified call signature of a callable target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CallSignature {
    /// Verified calling convention.
    pub convention: CallConv,
    /// Whether ECX carries the implicit this pointer.
    pub has_implicit_this: bool,
    /// Declared arguments in stack order.
    pub args: &'static [ArgSpec],
    /// Declared return shape.
    pub ret: ReturnSpec,
    /// Verified callee stack-pop byte count (ret imm16) for thiscall/stdcall.
    pub stack_pop: u16,
}

impl CallSignature {
    /// Compute the stack argument bytes implied by the declared argument types.
    pub fn declared_stack_bytes(&self) -> u16 {
        self.args.iter().fold(0u16, |total, arg| {
            total.saturating_add(arg.ty.stack_bytes())
        })
    }

    /// Validate the declared stack pop against the argument list.
    ///
    /// For thiscall/stdcall the verified callee pop must equal the declared stack argument bytes;
    /// for cdecl the callee pops nothing.
    pub fn validate(&self) -> Result<(), &'static str> {
        let bytes = self.declared_stack_bytes();
        match self.convention {
            CallConv::Cdecl => {
                if self.stack_pop != 0 {
                    return Err("cdecl target must not declare a callee stack pop");
                }
            }
            CallConv::Thiscall | CallConv::Stdcall => {
                if self.stack_pop != bytes {
                    return Err("callee stack pop disagrees with declared argument bytes");
                }
            }
        }
        if self.has_implicit_this != matches!(self.convention, CallConv::Thiscall) {
            return Err("implicit this must match the calling convention");
        }
        Ok(())
    }
}

/// Whether the loader owns and fixes the target body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BasePolicy {
    /// The loader has installed a fixed base body (10 region entry seams); pre/post compose
    /// around it, while override and block are refused.
    FixedBase,
    /// The target body is the original or an overridable callable (free entry seams, pointer and
    /// vtable slots).
    Overridable,
}

/// Whether a target is exposed to mods at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetAvailability {
    /// Mods may register supported hook kinds.
    Hookable,
    /// Verified catalogue anchor that must keep executing retail/loader code; hooks are refused.
    LoaderOnly,
}

/// Threading requirement recorded for a target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadPolicy {
    /// Callback may observe/invoke the target from any game thread.
    Any,
    /// Callback must run on the game/owner thread; script bindings fail closed otherwise.
    GameThread,
}

/// One compiled mod-facing target descriptor.
#[derive(Debug, Clone, Copy)]
pub struct TargetDescriptor {
    /// Canonical target identity.
    pub id: TargetId,
    /// Accepted legacy seam and alternative names.
    pub aliases: &'static [&'static str],
    /// Stable domain name.
    pub domain: &'static str,
    /// Verified class name when known.
    pub class_name: Option<&'static str>,
    /// Method name.
    pub method_name: &'static str,
    /// Build-pinned seam identity.
    pub seam: EngineSeam,
    /// Native installation shape.
    pub install_kind: InstallKind,
    /// Whether mods may register hooks at all.
    pub availability: TargetAvailability,
    /// Verified call signature (data targets carry a non-callable placeholder).
    pub signature: CallSignature,
    /// Fixed-base versus overridable body policy.
    pub base_policy: BasePolicy,
    /// Hook kinds accepted on this target.
    pub allowed_kinds: &'static [HookKind],
    /// Whether a pre hook may request blocking the body.
    pub allow_block: bool,
    /// Declared self/pointee layout when recovered.
    pub layout: Option<&'static crate::hooks::layout::ClassLayout>,
    /// Threading requirement.
    pub thread_policy: ThreadPolicy,
    /// Short engineering note shown when describing the target.
    pub note: &'static str,
}

impl TargetDescriptor {
    /// Whether a mod may register a hook of this kind on the target.
    pub fn allows(&self, kind: HookKind) -> bool {
        self.availability == TargetAvailability::Hookable && self.allowed_kinds.contains(&kind)
    }

    /// Whether the target is a callable method/function (not a data slot).
    pub fn is_callable(&self) -> bool {
        self.install_kind != InstallKind::DataSlot
    }

    /// Return the declared return value type, or None for void/data targets.
    pub fn return_type(&self) -> Option<ValueType> {
        crate::hooks::value::return_value_type(self.signature.ret)
    }

    /// Return the fail-closed neutral return value for this target.
    pub fn neutral_value(&self) -> Option<crate::hooks::value::NativeValue> {
        crate::hooks::value::neutral_value(self.signature.ret)
    }

    /// Whether this target has a fixed loader-owned base body.
    pub const fn is_fixed_base(&self) -> bool {
        matches!(self.base_policy, BasePolicy::FixedBase)
    }
}

/// Build a mutable, verified argument spec.
const fn arg(name: &'static str, ty: ValueType) -> ArgSpec {
    ArgSpec {
        name,
        ty,
        access: ArgAccess::ReadWrite,
        re_pending: false,
    }
}

/// Build a positional argument spec whose semantic name is RE-pending; pointer placeholders stay
/// read-only so a script cannot fabricate an address from a test number.
const fn arg_pending(name: &'static str, ty: ValueType) -> ArgSpec {
    ArgSpec {
        name,
        ty,
        access: match ty {
            ValueType::Ptr => ArgAccess::ReadOnly,
            _ => ArgAccess::ReadWrite,
        },
        re_pending: true,
    }
}

const FIXED_KINDS: &[HookKind] = &[HookKind::Pre, HookKind::Post];
const FREE_CALLABLE_KINDS: &[HookKind] = &[HookKind::Pre, HookKind::Post, HookKind::Override];
const DATA_KINDS: &[HookKind] = &[HookKind::Data];

/// Look up a target by its canonical identity.
pub fn target_descriptor(id: TargetId) -> Option<&'static TargetDescriptor> {
    TARGETS.iter().find(|descriptor| descriptor.id == id)
}

/// Resolve a canonical target name or alias (case-insensitive) to its descriptor.
pub fn resolve_target_name(name: &str) -> Option<&'static TargetDescriptor> {
    let trimmed = name.trim();
    TARGETS.iter().find(|descriptor| {
        descriptor.id.as_str().eq_ignore_ascii_case(trimmed)
            || descriptor
                .aliases
                .iter()
                .any(|alias| alias.eq_ignore_ascii_case(trimmed))
    })
}

/// Resolve the target descriptor for a build-pinned engine seam, if one exists.
pub fn target_for_seam(seam: EngineSeam) -> Option<&'static TargetDescriptor> {
    TARGETS.iter().find(|descriptor| descriptor.seam == seam)
}

/// Return the target descriptor for a legacy seam name or a canonical/alias target name.
pub fn resolve_target_or_seam(name: &str) -> Result<&'static TargetDescriptor, String> {
    if let Some(descriptor) = resolve_target_name(name) {
        return Ok(descriptor);
    }
    match EngineSeam::from_str(name.trim()) {
        Ok(seam) => target_for_seam(seam)
            .ok_or_else(|| format!("seam '{name}' is not installable by mods in this build")),
        Err(()) => Err(format!("unknown seam or target '{name}'")),
    }
}

/// Return the canonical target identities that mods may hook, in catalogue order.
pub fn hookable_target_ids() -> Vec<TargetId> {
    TARGETS
        .iter()
        .filter(|descriptor| descriptor.availability == TargetAvailability::Hookable)
        .map(|descriptor| descriptor.id)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_descriptor_signature_is_internally_consistent() {
        for descriptor in TARGETS {
            assert_eq!(
                descriptor.signature.validate(),
                Ok(()),
                "{} signature is inconsistent",
                descriptor.id
            );
            if descriptor.availability == TargetAvailability::LoaderOnly {
                assert!(descriptor.allowed_kinds.is_empty(), "{}", descriptor.id);
                assert!(descriptor.is_fixed_base(), "{}", descriptor.id);
            }
            if descriptor.is_fixed_base() && descriptor.availability == TargetAvailability::Hookable
            {
                assert!(!descriptor.allows(HookKind::Override), "{}", descriptor.id);
                assert!(!descriptor.allow_block, "{}", descriptor.id);
                assert!(descriptor.allows(HookKind::Pre), "{}", descriptor.id);
                assert!(descriptor.allows(HookKind::Post), "{}", descriptor.id);
            }
            if descriptor.install_kind == InstallKind::DataSlot {
                assert!(!descriptor.is_callable());
                assert!(descriptor.allows(HookKind::Data), "{}", descriptor.id);
                assert!(!descriptor.allows(HookKind::Pre), "{}", descriptor.id);
            }
            for arg in descriptor.signature.args {
                if arg.re_pending {
                    assert!(arg.name.starts_with("arg"), "{}", descriptor.id);
                }
            }
        }
    }

    #[test]
    fn legacy_seam_names_resolve_to_targets() {
        for (name, id) in [
            ("zoningGridInit", ids::ZONING_GRID_INIT),
            ("sendRegionLoadResult", ids::SEND_REGION_LOAD_RESULT),
            ("endRegionLoad", ids::END_REGION_LOAD),
            ("updatePhysicsMap", ids::UPDATE_PHYSICS_MAP),
            ("trafficEntryLaneChoice", ids::TRAFFIC_ENTRY_LANE_CHOICE),
            ("trafficDtUpdate", ids::TRAFFIC_DT_UPDATE),
            (
                "clockEaWebKitTimeCallbackSlot",
                ids::CLOCK_TIME_CALLBACK_SLOT,
            ),
            ("clockSimCityTimeCallback", ids::CLOCK_SIMCITY_TIME_CALLBACK),
            ("clockEaWebKitLastTime", ids::CLOCK_LAST_TIME),
        ] {
            let descriptor = resolve_target_name(name).unwrap_or_else(|| panic!("{name}"));
            assert_eq!(descriptor.id, id, "{name}");
            assert_eq!(resolve_target_or_seam(name).unwrap().id, id, "{name}");
        }
        assert!(resolve_target_name("stampHalf").is_none());
        assert!(
            resolve_target_or_seam("stampHalf")
                .unwrap_err()
                .contains("not installable")
        );
        assert!(
            resolve_target_or_seam("notASeam")
                .unwrap_err()
                .contains("unknown seam")
        );
    }

    #[test]
    fn fixed_base_targets_are_exactly_the_ten_region_entry_seams() {
        let fixed: Vec<&str> = TARGETS
            .iter()
            .filter(|descriptor| {
                descriptor.is_fixed_base()
                    && descriptor.availability == TargetAvailability::Hookable
            })
            .map(|descriptor| descriptor.id.as_str())
            .collect();
        assert_eq!(fixed.len(), 10, "{fixed:?}");
        assert!(fixed.contains(&"cZoningGrid.Init"));
        assert!(fixed.contains(&"cZoningGrid.Shutdown"));
        assert!(fixed.contains(&"cGameAppMode.SendRegionLoadResult"));
        assert!(fixed.contains(&"cGameAppMode.EndRegionLoad"));
        assert!(!fixed.contains(&"region.UpdatePhysicsMap"));
        assert!(!fixed.contains(&"region.TerrainMaxScaleSetter"));
    }
}
