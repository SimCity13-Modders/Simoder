#![forbid(unsafe_code)]

//! Pure entry-dispatch helpers shared by the x86 typed adapters and host tests.
//!
//! The typed adapters in `adapters.rs` compile only for 32-bit Windows; this module holds the
//! platform-independent core they rely on: the declared adapter ABI table (checked against the
//! target descriptors), frame construction and dispatch through the process registry, fail-closed
//! return conversion, and the `E9` target decoder used to verify loader-owned entry detours.
//!
//! Test-only helpers (the declared ABI table, `adapter_abi`, `run_entry` and `encode_e9_target`)
//! are compiled under `#[cfg(test)]`; the shipped x86 adapters use `run_entry_fn`, the target
//! tables and the return/E9 decoders. The module itself is enabled only for x86 release builds and
//! tests in `x86/mod.rs`.

use crate::hooks::chain::{BaseBody, DispatchOutcome};
use crate::hooks::frame::HookFrame;
use crate::hooks::registry::HookRegistry;
#[cfg(test)]
use crate::hooks::targets::{CallConv, ReturnSpec};
use crate::hooks::targets::{TargetId, ids, target_descriptor};
#[cfg(test)]
use crate::hooks::value::ValueType;
use crate::hooks::value::{HookFault, NativeValue};

/// Calling convention and stack shape an x86 entry adapter exposes to the game.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AdapterAbi {
    /// Target whose adapter is described.
    pub target: TargetId,
    /// Verified x86 calling convention.
    pub convention: CallConv,
    /// Whether `ECX` carries the receiver.
    pub has_this: bool,
    /// Positional arguments in stack order.
    pub args: &'static [ValueType],
    /// Return shape.
    pub ret: ReturnSpec,
    /// Callee stack pop in bytes.
    pub stack_pop: u16,
}

#[cfg(test)]
const NO_ARGS: &[ValueType] = &[];
#[cfg(test)]
const ONE_F32: &[ValueType] = &[ValueType::F32];
#[cfg(test)]
const ONE_PTR: &[ValueType] = &[ValueType::Ptr];
#[cfg(test)]
const ONE_U32: &[ValueType] = &[ValueType::U32];
#[cfg(test)]
const TWO_U32: &[ValueType] = &[ValueType::U32, ValueType::U32];
#[cfg(test)]
const THREE_U32: &[ValueType] = &[ValueType::U32, ValueType::U32, ValueType::U32];
#[cfg(test)]
const SIX_PTR: &[ValueType] = &[
    ValueType::Ptr,
    ValueType::Ptr,
    ValueType::Ptr,
    ValueType::Ptr,
    ValueType::Ptr,
    ValueType::Ptr,
];
#[cfg(test)]
const PTR_U32_PTR: &[ValueType] = &[ValueType::Ptr, ValueType::U32, ValueType::Ptr];
#[cfg(test)]
const PTR_U32_U32_PTR: &[ValueType] = &[
    ValueType::Ptr,
    ValueType::U32,
    ValueType::U32,
    ValueType::Ptr,
];
#[cfg(test)]
const FIVE_F32: &[ValueType] = &[
    ValueType::F32,
    ValueType::F32,
    ValueType::F32,
    ValueType::F32,
    ValueType::F32,
];

#[cfg(test)]
const REGION_QUERY_RET: ReturnSpec = ReturnSpec::Eax(ValueType::U32);
#[cfg(test)]
const VOID_RET: ReturnSpec = ReturnSpec::Void;

/// The ten loader-owned region entry seams exposed to mod pre/post hooks.
pub(crate) const FIXED_BASE_TARGETS: &[TargetId] = &[
    ids::ZONING_GRID_INIT,
    ids::ZONING_GRID_SHUTDOWN,
    ids::ZONING_GRID_REMOVE_PARCEL,
    ids::ZONING_GRID_ADD_OR_UPDATE_PARCEL,
    ids::ZONING_GRID_POINT_QUERY,
    ids::ZONING_GRID_POLY_QUERY,
    ids::ZONING_GRID_PARCEL_QUERY,
    ids::TERRAIN_SCALE_SETTER,
    ids::SEND_REGION_LOAD_RESULT,
    ids::END_REGION_LOAD,
];

/// Free entry seams installed by this layer when their first mod hook is registered.
pub(crate) const FREE_ENTRY_TARGETS: &[TargetId] = &[
    ids::UPDATE_PHYSICS_MAP,
    ids::TRAFFIC_ENTRY_LANE_CHOICE,
    ids::CLOCK_SIMCITY_TIME_CALLBACK,
];

/// Declared x86 adapter signatures for every callable target owned by this layer.
///
/// The live `extern "thiscall"`/`extern "stdcall"`/`extern "C"` adapters in `adapters.rs` mirror
/// these rows; `host_tests.rs` compares every row against its target descriptor so a descriptor or
/// adapter drift fails the host build.
#[cfg(test)]
pub(crate) const ENTRY_ADAPTER_ABIS: &[AdapterAbi] = &[
    AdapterAbi {
        target: ids::ZONING_GRID_INIT,
        convention: CallConv::Thiscall,
        has_this: true,
        args: FIVE_F32,
        ret: REGION_QUERY_RET,
        stack_pop: 20,
    },
    AdapterAbi {
        target: ids::ZONING_GRID_SHUTDOWN,
        convention: CallConv::Thiscall,
        has_this: true,
        args: NO_ARGS,
        ret: VOID_RET,
        stack_pop: 0,
    },
    AdapterAbi {
        target: ids::ZONING_GRID_REMOVE_PARCEL,
        convention: CallConv::Thiscall,
        has_this: true,
        args: ONE_PTR,
        ret: VOID_RET,
        stack_pop: 4,
    },
    AdapterAbi {
        target: ids::ZONING_GRID_ADD_OR_UPDATE_PARCEL,
        convention: CallConv::Thiscall,
        has_this: true,
        args: ONE_PTR,
        ret: VOID_RET,
        stack_pop: 4,
    },
    AdapterAbi {
        target: ids::ZONING_GRID_POINT_QUERY,
        convention: CallConv::Thiscall,
        has_this: true,
        args: PTR_U32_PTR,
        ret: REGION_QUERY_RET,
        stack_pop: 12,
    },
    AdapterAbi {
        target: ids::ZONING_GRID_POLY_QUERY,
        convention: CallConv::Thiscall,
        has_this: true,
        args: PTR_U32_U32_PTR,
        ret: REGION_QUERY_RET,
        stack_pop: 16,
    },
    AdapterAbi {
        target: ids::ZONING_GRID_PARCEL_QUERY,
        convention: CallConv::Thiscall,
        has_this: true,
        args: PTR_U32_PTR,
        ret: REGION_QUERY_RET,
        stack_pop: 12,
    },
    AdapterAbi {
        target: ids::TERRAIN_SCALE_SETTER,
        convention: CallConv::Thiscall,
        has_this: true,
        args: ONE_F32,
        ret: VOID_RET,
        stack_pop: 4,
    },
    AdapterAbi {
        target: ids::SEND_REGION_LOAD_RESULT,
        convention: CallConv::Stdcall,
        has_this: false,
        args: ONE_U32,
        ret: REGION_QUERY_RET,
        stack_pop: 4,
    },
    AdapterAbi {
        target: ids::END_REGION_LOAD,
        convention: CallConv::Thiscall,
        has_this: true,
        args: TWO_U32,
        ret: REGION_QUERY_RET,
        stack_pop: 8,
    },
    AdapterAbi {
        target: ids::UPDATE_PHYSICS_MAP,
        convention: CallConv::Cdecl,
        has_this: false,
        args: SIX_PTR,
        ret: VOID_RET,
        stack_pop: 0,
    },
    AdapterAbi {
        target: ids::TRAFFIC_ENTRY_LANE_CHOICE,
        convention: CallConv::Thiscall,
        has_this: true,
        args: THREE_U32,
        ret: REGION_QUERY_RET,
        stack_pop: 12,
    },
    AdapterAbi {
        target: ids::CLOCK_SIMCITY_TIME_CALLBACK,
        convention: CallConv::Cdecl,
        has_this: false,
        args: NO_ARGS,
        ret: ReturnSpec::St0F64,
        stack_pop: 0,
    },
    AdapterAbi {
        target: ids::TRAFFIC_DT_UPDATE,
        convention: CallConv::Thiscall,
        has_this: true,
        args: ONE_F32,
        ret: VOID_RET,
        stack_pop: 4,
    },
];

/// Return the declared adapter row for `target`, when the layer owns one.
#[cfg(test)]
pub(crate) fn adapter_abi(target: TargetId) -> Option<&'static AdapterAbi> {
    ENTRY_ADAPTER_ABIS
        .iter()
        .find(|entry| entry.target == target)
}

/// Build the invocation frame for a typed entry adapter and dispatch it through `registry`.
///
/// The caller supplies the target, the native receiver and the positional arguments in declared
/// order. Frame construction fails closed when an adapter disagrees with the descriptor's argument
/// count or types; adapters then return the target's neutral value without calling the game body.
#[cfg(test)]
pub(crate) fn run_entry<F>(
    registry: &HookRegistry,
    target: TargetId,
    this: usize,
    args: Vec<NativeValue>,
    base: F,
) -> Result<DispatchOutcome, HookFault>
where
    F: Fn(&mut HookFrame) -> Result<(), HookFault> + Send + Sync + 'static,
{
    let descriptor = target_descriptor(target).ok_or_else(|| {
        HookFault::TargetUnavailable(format!(
            "target '{}' is missing from the catalogue",
            target.as_str()
        ))
    })?;
    let frame = HookFrame::new(descriptor, this, args)?;
    Ok(registry.dispatch_with(target, frame, base))
}

/// Build the invocation frame for a typed entry adapter from a borrowed argument slice and
/// dispatch it with an allocation-free function-pointer base body.
///
/// The hot adapter path passes a stack array; when the target has no published mod nodes the base
/// runs directly, and when mods exist the chain borrows a pooled invocation instead of allocating
/// argument/frame/base objects.
pub(crate) fn run_entry_fn(
    registry: &HookRegistry,
    target: TargetId,
    this: usize,
    args: &[NativeValue],
    base: fn(&mut HookFrame) -> Result<(), HookFault>,
) -> Result<DispatchOutcome, HookFault> {
    let descriptor = target_descriptor(target).ok_or_else(|| {
        HookFault::TargetUnavailable(format!(
            "target '{}' is missing from the catalogue",
            target.as_str()
        ))
    })?;
    let frame = HookFrame::from_slice(descriptor, this, args)?;
    Ok(registry.dispatch_with_body(target, frame, BaseBody::Fn(base)))
}

/// Read an `EAX:u32` return from a dispatch outcome, failing closed to zero.
pub(crate) fn entry_return_u32(outcome: &DispatchOutcome) -> u32 {
    if outcome.fatal.is_some() {
        return 0;
    }
    match outcome.frame.get_return() {
        Some(NativeValue::U32(value)) => value,
        Some(NativeValue::I32(value)) => value as u32,
        Some(NativeValue::Ptr(value)) => value as u32,
        _ => 0,
    }
}

/// Read an `ST0:f64` return from a dispatch outcome, failing closed to finite zero.
pub(crate) fn entry_return_f64(outcome: &DispatchOutcome) -> f64 {
    if outcome.fatal.is_some() {
        return 0.0;
    }
    match outcome.frame.get_return() {
        Some(NativeValue::F64(value)) if value.is_finite() => value,
        _ => 0.0,
    }
}

/// Decode the absolute target of a five-byte `E9 rel32` at `site_va`.
///
/// Returns `None` when the first byte is not `E9`; the caller treats that as an ownership mismatch
/// and never overwrites the site.
pub(crate) fn decode_e9_target(site_va: u32, bytes: &[u8; 5]) -> Option<u32> {
    crate::hooks::detour::decode_entry_jump(site_va, bytes)
}

/// Encode the five-byte `E9 rel32` from `site_va` to `target_va`, rejecting overflow.
#[cfg(test)]
pub(crate) fn encode_e9_target(site_va: u32, target_va: u32) -> Option<[u8; 5]> {
    let displacement = i64::from(target_va) - (i64::from(site_va) + 5);
    let value = i32::try_from(displacement).ok()?;
    let mut bytes = [0xE9, 0, 0, 0, 0];
    bytes[1..].copy_from_slice(&value.to_le_bytes());
    Some(bytes)
}
