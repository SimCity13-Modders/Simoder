#![forbid(unsafe_code)]

//! Traffic-domain seam catalogue: fail-closed `SimCity.exe 10.3.6.0` native seams.
//!
//! Every seam listed here is verified against the retail `10.3.6.0` build (image base
//! `0x0040_0000`, `.text` at RVA `0x1000`, size `0x8EC200`). Unknown builds or mismatched byte
//! prefixes fail closed without guessing addresses. Resolution is delegated to the shared
//! build-policy layer in [`crate::hooks::spec`] (via [`TrafficSeam::target_spec`]).

use std::collections::BTreeMap;

use simoder_core::LoadedModuleView;
use simoder_scripting::RETAIL_SIMCITY_EXE_SHA256;
use strum::{Display, EnumString, IntoStaticStr, VariantArray};

use crate::hooks::handlers::SeamAbi;
use crate::hooks::spec::{InstallKind, TargetProfile, TargetSpec, resolve_target};

/// Qualified native seams in `SimCity.exe 10.3.6.0` for the traffic engine.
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
pub enum TrafficSeam {
    /// `SC::cTransportVehicle::DtUpdate(f32 dt)` vtable slot 8 (`0x00D2_6BA4` -> `0x0083_E5A0`).
    TrafficDtUpdate,
    /// `cTransportVehicle` car pre-pass call #6 (`0x7360b7`: `call 0x735d90`).
    TrafficCarPrepassSerial,
    /// `cTransportVehicle` integrator speed update call (`0x733ada`: `call 0x71db30`).
    TrafficCarMoveFinal,
    /// `cTransportVehicle` integrator link move arc call (`0x73452c`: `call 0x6c6810`).
    TrafficCarMoveArc,
    /// `EnterLink` `call ShiftRefill` (`0x72e670`: `call 0x7295e0`).
    TrafficShiftRefillEnter,
    /// `AdvanceAlongPath` overshoot `call ShiftRefill` (`0x72ae32`: `call 0x7295e0`).
    TrafficShiftRefillOvershoot,
    /// Lane-change rear-follower range (`0x731e78`: `movss xmm0, [0xD22DD0]`).
    TrafficLaneVetoDistance,
    /// `cTransportVehicle` entry-lane selector (`0x720a60`: `int __thiscall(agent, recIdx, idx)`).
    TrafficEntryLaneChoice,
    /// `cTransportVehicle` congestion penalty writer vtable slot 63 (`0x00D2_6C80` -> `0x0072_10B0`).
    TrafficPenaltyWriter,
    /// Per-frame sim-speed clamp (`0x41b4c9`: `movss xmm0, [0xCF850C]`).
    TrafficSpeedClamp,
    /// Cheetah speed button load (`0x76d697`: `movss xmm1, [0xCF850C]`).
    TrafficSpeedCheetah,
    /// `SC::cTransportPipe::DtUpdate(f32 dt)` vtable slot 8 (`0x00D2_7344` -> `0x0076_20A0`).
    TrafficPipeDtUpdate,
}

impl TrafficSeam {
    /// Whether this seam is a procedure entry, the only shape a `Pre`/`Post` hook can wrap.
    pub const fn is_procedure_entry(self) -> bool {
        matches!(
            self,
            Self::TrafficDtUpdate
                | Self::TrafficEntryLaneChoice
                | Self::TrafficPenaltyWriter
                | Self::TrafficPipeDtUpdate
        )
    }

    /// How this seam is installed by the native layer.
    pub const fn install_kind(self) -> InstallKind {
        match self {
            Self::TrafficDtUpdate | Self::TrafficPenaltyWriter | Self::TrafficPipeDtUpdate => {
                InstallKind::VtableSlot
            }
            Self::TrafficEntryLaneChoice => InstallKind::EntryDetour,
            Self::TrafficCarPrepassSerial
            | Self::TrafficCarMoveFinal
            | Self::TrafficCarMoveArc
            | Self::TrafficShiftRefillEnter
            | Self::TrafficShiftRefillOvershoot
            | Self::TrafficLaneVetoDistance
            | Self::TrafficSpeedClamp
            | Self::TrafficSpeedCheetah => InstallKind::OperandPatch,
        }
    }

    /// Verified calling convention when `self` is a procedure entry; [`SeamAbi::Unknown`] otherwise.
    pub const fn abi(self) -> SeamAbi {
        match self {
            Self::TrafficDtUpdate | Self::TrafficPipeDtUpdate => {
                SeamAbi::ThiscallVoid { stack_args: 4 }
            }
            Self::TrafficEntryLaneChoice => SeamAbi::ThiscallEax { stack_args: 12 },
            Self::TrafficPenaltyWriter => SeamAbi::ThiscallVoid { stack_args: 0 },
            _ => SeamAbi::Unknown,
        }
    }

    /// Expected `SimCity.exe 10.3.6.0` `(rva, expected_bytes)` pair.
    ///
    /// For [`InstallKind::VtableSlot`] seams, `rva` is the vtable slot RVA and `expected_bytes` is
    /// empty (slot targets are verified against the live vtable pointer by the traffic engine).
    pub const fn retail_spec(self) -> (u32, &'static [u8]) {
        match self {
            Self::TrafficDtUpdate => (0x0092_6BA4, &[]),
            Self::TrafficCarPrepassSerial => (0x0033_60B7, &[0xE8, 0xD4, 0xFC, 0xFF, 0xFF]),
            Self::TrafficCarMoveFinal => (0x0033_3ADA, &[0xE8, 0x51, 0xA0, 0xFE, 0xFF]),
            Self::TrafficCarMoveArc => (0x0033_452C, &[0xE8, 0xDF, 0x22, 0xF9, 0xFF]),
            Self::TrafficShiftRefillEnter => (0x0032_E670, &[0xE8, 0x6B, 0xAF, 0xFF, 0xFF]),
            Self::TrafficShiftRefillOvershoot => (0x0032_AE32, &[0xE8, 0xA9, 0xE7, 0xFF, 0xFF]),
            Self::TrafficLaneVetoDistance => (
                0x0033_1E78,
                &[0xF3, 0x0F, 0x10, 0x05, 0xD0, 0x2D, 0xD2, 0x00],
            ),
            Self::TrafficEntryLaneChoice => (
                0x0032_0A60,
                &[
                    0x53, 0x55, 0x56, 0x57, 0x8B, 0x7C, 0x24, 0x14, 0x0F, 0xBE, 0x87, 0xD2, 0x01,
                    0x00, 0x00,
                ],
            ),
            Self::TrafficPenaltyWriter => (0x0092_6C80, &[]),
            Self::TrafficSpeedClamp => (
                0x0001_B4C9,
                &[0xF3, 0x0F, 0x10, 0x05, 0x0C, 0x85, 0xCF, 0x00],
            ),
            Self::TrafficSpeedCheetah => (
                0x0036_D697,
                &[0xF3, 0x0F, 0x10, 0x0D, 0x0C, 0x85, 0xCF, 0x00],
            ),
            Self::TrafficPipeDtUpdate => (0x0092_7344, &[]),
        }
    }

    /// Build-pinned target specification evaluated by [`crate::hooks::spec::resolve_target`].
    pub fn target_spec(self) -> TargetSpec {
        let (rva, prefix) = self.retail_spec();
        match self.install_kind() {
            InstallKind::VtableSlot => TargetSpec::slot(InstallKind::VtableSlot, rva, Vec::new()),
            kind => TargetSpec::new(kind, vec![TargetProfile::pinned_hint(rva, prefix)]),
        }
    }
}

/// Fail-closed resolved virtual addresses for all [`TrafficSeam`] entries on `10.3.6.0`.
#[derive(Debug, Clone)]
pub struct ResolvedTrafficSeams {
    addresses: BTreeMap<TrafficSeam, u32>,
}

impl ResolvedTrafficSeams {
    /// Resolve all [`TrafficSeam`] entries against `module`, failing closed on unknown builds or
    /// mismatched byte prefixes.
    pub fn resolve_retail(
        build_sha256: &str,
        module: &LoadedModuleView<'_>,
    ) -> Result<Self, String> {
        if !RETAIL_SIMCITY_EXE_SHA256.eq_ignore_ascii_case(build_sha256) {
            return Err(format!(
                "unsupported SimCity.exe build '{build_sha256}' for traffic engine (expected {RETAIL_SIMCITY_EXE_SHA256})"
            ));
        }

        let mut addresses = BTreeMap::new();
        for &seam in TrafficSeam::VARIANTS {
            let (rva, _prefix) = seam.retail_spec();
            if seam.install_kind().is_slot() {
                let slot_va = module.image_base.checked_add(rva).ok_or_else(|| {
                    format!("traffic seam '{seam}' slot RVA 0x{rva:08X} overflows")
                })?;
                addresses.insert(seam, slot_va);
                continue;
            }
            let resolved =
                resolve_target(module, build_sha256, &seam.target_spec()).map_err(|_| {
                    format!("traffic seam '{seam}' failed prefix verification at RVA 0x{rva:08X}")
                })?;
            let va = resolved
                .location
                .as_address()
                .ok_or_else(|| format!("traffic seam '{seam}' resolved to a slot"))?;
            addresses.insert(seam, va);
        }
        Ok(Self { addresses })
    }

    /// Return the resolved runtime virtual address for `seam`.
    pub fn va(&self, seam: TrafficSeam) -> Option<u32> {
        self.addresses.get(&seam).copied()
    }

    /// Total number of verified seams held by this snapshot.
    pub fn len(&self) -> usize {
        self.addresses.len()
    }

    /// Whether no seams are resolved.
    pub fn is_empty(&self) -> bool {
        self.addresses.is_empty()
    }
}
