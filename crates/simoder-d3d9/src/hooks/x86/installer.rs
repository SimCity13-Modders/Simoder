#![allow(unsafe_code)]

//! Live x86 target lifecycle: loader-entry handshake, free entry adapters, vtable slot 8 and the
//! `TargetInstaller` that arms them on first mod node / disarms on last node.
//!
//! Ownership:
//! - Fixed-base region entries stay owned by `region_engine`: its `E9` detour targets our typed
//!   adapter (the dormant dispatcher) and never gets re-pointed or restored here. The adapter
//!   fast-paths the loader base when no mod node is published.
//! - Free entry seams (`UpdatePhysicsMap`, `TrafficEntryLaneChoice`, `SimCity` clock callback) are
//!   also dormant adapter targets: the loader bootstrap installs each `E9` once through
//!   `win32_detour_install::install_entry_detour_notifying` (the single free-entry E9/trampoline
//!   writer) after the fixed-base batch is written and before the bootstrap is marked ready. No
//!   mod install, uninstall, reload or shutdown patches or restores these code bytes; the adapter
//!   fast-paths its stock trampoline while no mod node exists and dispatches through the registry
//!   when mods exist. Each free target keeps one process-lifetime 4 KiB trampoline page allocated
//!   at bootstrap (bounded: at most [`FREE_ENTRY_TARGETS`] pages, never reallocated on reinstall).
//! - `cTransportVehicle::DtUpdate` stays owned by `native_vehicle_hook` (vtable slot 8); this layer
//!   only requests its shared dispatcher and routes through the chain.
//! - Clock pointer/data slots continue to be owned by `slot_hooks::SlotHookInstaller`.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

use parking_lot::Mutex;

use crate::hooks::chain::BaseInvoker;
use crate::hooks::detour::verify_entry_jump;
use crate::hooks::detour::verify_stolen_window;
use crate::hooks::domains::clock::ClockSeam;
use crate::hooks::domains::region::RegionSeam;
use crate::hooks::domains::traffic::TrafficSeam;
use crate::hooks::frame::HookFrame;
use crate::hooks::registry::{HookRegistry, TargetInstaller};
use crate::hooks::slot_hooks::{self, SlotHookInstaller};
use crate::hooks::targets::target_for_seam;
use crate::hooks::targets::{TargetDescriptor, TargetId, ids, target_descriptor};
use crate::hooks::types::EngineSeam;
use crate::hooks::x86::adapters::{
    adapter_va, base_from_frame_fixed, base_from_frame_free, base_from_frame_traffic_dt_update,
    dispatch_traffic_dt_update_frame,
};
use crate::hooks::x86::entry::decode_e9_target;
use crate::hooks::x86::entry::{FIXED_BASE_TARGETS, FREE_ENTRY_TARGETS};
use crate::win32_detour_install::install_entry_detour_notifying;
use crate::win32_hook_util::{read_bytes_exact, snapshot_loaded_module};

/// Per-target native state for fixed-base and free entry targets.
struct EntryState {
    /// Patch site (loader-fixed `E9` or bootstrap-installed free-entry `E9`).
    site_va: AtomicU32,
    /// Loader-owned base body address for fixed-base entries.
    loader_hook_va: AtomicUsize,
    /// True after bootstrap verified the site's `E9` targets this layer's adapter.
    loader_active: AtomicBool,
    /// Process-lifetime stock trampoline for a free entry adapter (allocated once at bootstrap).
    stock_trampoline_va: AtomicUsize,
    /// Bootstrap free-entry detour record. Kept for process lifetime; never restored at runtime.
    detour: Mutex<Option<crate::win32_detour_install::InstalledDetour>>,
}

impl EntryState {
    /// Build an empty state for one entry target.
    fn new() -> Self {
        Self {
            site_va: AtomicU32::new(0),
            loader_hook_va: AtomicUsize::new(0),
            loader_active: AtomicBool::new(false),
            stock_trampoline_va: AtomicUsize::new(0),
            detour: Mutex::new(None),
        }
    }
}

/// Outcome of the loader-bootstrap attempt to install the dormant free-entry adapters.
///
/// Each target is independent and fail-closed: a target with an unreadable/foreign site or a
/// failed patch is reported in `failures` and remains unavailable to mods (runtime never patches
/// it); the other targets and the fixed-base batch are unaffected.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct FreeEntryBootstrap {
    /// Number of free-entry adapters verified active after bootstrap.
    pub(crate) installed: usize,
    /// Per-target bootstrap errors, formatted for the loader log.
    pub(crate) failures: Vec<String>,
}

/// All entry targets that need per-target state, in the order of the two catalogues.
fn entry_targets() -> impl Iterator<Item = TargetId> {
    FIXED_BASE_TARGETS
        .iter()
        .chain(FREE_ENTRY_TARGETS.iter())
        .copied()
}

static ENTRY_STATES: OnceLock<Vec<EntryState>> = OnceLock::new();

/// Return the initialized state vector in catalogue order.
fn states() -> &'static Vec<EntryState> {
    ENTRY_STATES.get_or_init(|| entry_targets().map(|_| EntryState::new()).collect())
}

/// Return the state slot for `target`, when the target is a fixed-base or free entry target.
fn entry_state(target: TargetId) -> Option<&'static EntryState> {
    let index = entry_targets().position(|candidate| candidate == target)?;
    states().get(index)
}

/// Read the loader-owned base body address recorded for a fixed-base target.
pub(super) fn loader_hook_va(target: TargetId) -> u32 {
    entry_state(target)
        .map(|state| state.loader_hook_va.load(Ordering::Acquire) as u32)
        .unwrap_or(0)
}

/// Read the stock trampoline address recorded for a hooks-owned free entry target.
pub(super) fn stock_trampoline_va(target: TargetId) -> u32 {
    entry_state(target)
        .map(|state| state.stock_trampoline_va.load(Ordering::Acquire) as u32)
        .unwrap_or(0)
}

/// Resolve a verified region or traffic entry seam to its live `SimCity.exe` address.
fn resolve_simcity_entry(seam: EngineSeam) -> Result<u32, String> {
    let snapshot = snapshot_loaded_module(None)
        .map_err(|error| format!("cannot snapshot SimCity.exe for '{seam}': {error}"))?;
    let spec = match seam {
        EngineSeam::Region(region) => region.target_spec(),
        EngineSeam::Traffic(traffic) => traffic.target_spec(),
        EngineSeam::Clock(clock) => clock.target_spec(),
    };
    let resolved = crate::hooks::spec::resolve_target(
        &snapshot.as_view(),
        simoder_scripting::RETAIL_SIMCITY_EXE_SHA256,
        &spec,
    )
    .map_err(|error| format!("cannot resolve entry seam '{seam}': {error:?}"))?;
    resolved
        .location
        .as_address()
        .ok_or_else(|| format!("entry seam '{seam}' resolved to a slot"))
}

/// Resolve the retail site and verified prefix for a free entry target.
fn free_entry_site(target: TargetId) -> Result<(u32, &'static [u8]), String> {
    match target {
        ids::UPDATE_PHYSICS_MAP => {
            let seam = RegionSeam::UpdatePhysicsMap;
            let site = resolve_simcity_entry(EngineSeam::Region(seam))?;
            let (_rva, prefix) = seam.retail_spec();
            Ok((site, prefix))
        }
        ids::TRAFFIC_ENTRY_LANE_CHOICE => {
            let seam = TrafficSeam::TrafficEntryLaneChoice;
            let site = resolve_simcity_entry(EngineSeam::Traffic(seam))?;
            let (_rva, prefix) = seam.retail_spec();
            Ok((site, prefix))
        }
        ids::CLOCK_SIMCITY_TIME_CALLBACK => {
            let seam = ClockSeam::ClockSimCityTimeCallback;
            let site = resolve_simcity_entry(EngineSeam::Clock(seam))?;
            Ok((
                site,
                &crate::hooks::domains::clock::SIMCITY_TIME_CALLBACK_ORIG[..10],
            ))
        }
        other => Err(format!("target '{other}' is not a free entry target")),
    }
}

/// Record the loader-owned entry metadata and return the typed adapter address the loader must
/// install in its `E9` detour.
///
/// Called by `region_engine` before it writes the entry jump. The loader remains the only writer of
/// the retail site; this layer never patches or restores a fixed-base `E9`.
pub(crate) fn loader_entry_destination(
    seam: RegionSeam,
    site_va: u32,
    stolen_len: usize,
    loader_hook_va: usize,
) -> Result<u32, String> {
    let target = target_for_seam(EngineSeam::Region(seam))
        .ok_or_else(|| format!("seam '{seam}' has no compiled hook target"))?;
    if !FIXED_BASE_TARGETS.contains(&target.id) {
        return Err(format!(
            "seam '{seam}' (target '{}') is not a fixed-base entry target",
            target.id
        ));
    }
    if loader_hook_va == 0 {
        return Err(format!("loader base body for '{seam}' is null"));
    }
    let _ = stolen_len;
    let state = entry_state(target.id)
        .ok_or_else(|| format!("missing entry state for target '{}'", target.id))?;
    let previous_site = state.site_va.load(Ordering::Acquire);
    if previous_site != 0 && previous_site != site_va {
        return Err(format!(
            "loader entry '{seam}' was already registered at 0x{previous_site:08X}, not 0x{site_va:08X}"
        ));
    }
    state.site_va.store(site_va, Ordering::Release);
    state
        .loader_hook_va
        .store(loader_hook_va, Ordering::Release);
    adapter_va(target.id).ok_or_else(|| format!("missing typed adapter for '{seam}'"))
}

/// Mark a fixed-base loader entry active after the loader successfully wrote the `E9` detour.
///
/// Verifies the written target is the adapter before publishing readiness, so a failed or foreign
/// patch can never be reported as an active hooks dispatcher.
pub(crate) fn loader_entry_installed(seam: RegionSeam) -> Result<(), String> {
    let target = target_for_seam(EngineSeam::Region(seam))
        .ok_or_else(|| format!("seam '{seam}' has no compiled hook target"))?;
    let state = entry_state(target.id)
        .ok_or_else(|| format!("missing entry state for target '{}'", target.id))?;
    verify_fixed_entry(target)?;
    state.loader_active.store(true, Ordering::Release);
    Ok(())
}

/// Verify that a fixed-base loader `E9` still targets this layer's adapter.
fn verify_fixed_entry(target: &'static TargetDescriptor) -> Result<(), String> {
    let state = entry_state(target.id)
        .ok_or_else(|| format!("missing entry state for target '{}'", target.id))?;
    let site = state.site_va.load(Ordering::Acquire);
    if site == 0 {
        return Err(format!(
            "loader-owned entry '{}' has no recorded site; region-engine bootstrap is not active",
            target.id
        ));
    }
    let expected = adapter_va(target.id)
        .ok_or_else(|| format!("missing typed adapter for '{}'", target.id))?;
    let mut bytes = [0u8; 5];
    if !read_bytes_exact(site as usize, &mut bytes) {
        return Err(format!(
            "cannot read loader-owned entry '{}' at 0x{site:08X}",
            target.id
        ));
    }
    verify_entry_jump(site, &bytes, expected).map_err(|error| {
        format!(
            "loader-owned entry '{}' at 0x{site:08X} is not owned by hooks v2 (adapter 0x{expected:08X}): {error}; refusing to overwrite it",
            target.id
        )
    })
}

/// Verify an installed free-entry site starts with an `E9` targeting this layer's adapter.
fn verify_free_entry_at(target: &'static TargetDescriptor) -> Result<(), String> {
    let state = entry_state(target.id)
        .ok_or_else(|| format!("missing entry state for target '{}'", target.id))?;
    let site = state.site_va.load(Ordering::Acquire);
    if site == 0 {
        return Err(format!(
            "free-entry target '{}' has no recorded site; loader bootstrap did not install its adapter",
            target.id
        ));
    }
    let expected = adapter_va(target.id)
        .ok_or_else(|| format!("missing typed adapter for '{}'", target.id))?;
    let mut bytes = [0u8; 5];
    if !read_bytes_exact(site as usize, &mut bytes) {
        return Err(format!(
            "cannot read free-entry target '{}' at 0x{site:08X}",
            target.id
        ));
    }
    verify_entry_jump(site, &bytes, expected).map_err(|error| {
        format!(
            "free-entry target '{}' is no longer owned by the loader bootstrap: {error}; refusing to overwrite it",
            target.id
        )
    })
}

/// Verify that a free-entry adapter was installed and verified at loader bootstrap and its `E9`
/// still targets this layer's adapter.
fn verify_free_entry(target: &'static TargetDescriptor) -> Result<(), String> {
    let state = entry_state(target.id)
        .ok_or_else(|| format!("missing entry state for target '{}'", target.id))?;
    if !state.loader_active.load(Ordering::Acquire) {
        return Err(format!(
            "free-entry adapter for '{}' was not installed at loader bootstrap; runtime code patching is disabled, so this target is unavailable",
            target.id
        ));
    }
    verify_free_entry_at(target)
}

/// Verify that the loader bootstrapped the `clock.SimCity.appTimeCallback` free-entry adapter and
/// its `E9` still targets this layer's typed adapter.
pub(crate) fn verify_clock_free_entry() -> Result<(), String> {
    let target = target_descriptor(ids::CLOCK_SIMCITY_TIME_CALLBACK)
        .ok_or_else(|| "missing clock.SimCity.appTimeCallback target descriptor".to_string())?;
    verify_free_entry(target)
}

/// Preflight one free entry before the bootstrap writes its single `E9`.
///
/// Verifies the recorded site, the retail prologue prefix, and the absence of any pre-existing
/// `E9` (foreign or reverted detour), failing closed before any code byte is written.
fn preflight_free_entry(target: &'static TargetDescriptor) -> Result<(u32, &'static [u8]), String> {
    let state = entry_state(target.id)
        .ok_or_else(|| format!("missing entry state for target '{}'", target.id))?;
    let (site, prefix) = free_entry_site(target.id)?;
    let recorded = state.site_va.load(Ordering::Acquire);
    if recorded != 0 && recorded != site {
        return Err(format!(
            "free-entry target '{}' was resolved at 0x{site:08X}, not the recorded bootstrap site 0x{recorded:08X}",
            target.id
        ));
    }
    let mut window = [0u8; 32];
    if !read_bytes_exact(site as usize, &mut window) {
        return Err(format!(
            "cannot read free-entry target '{}' at 0x{site:08X}",
            target.id
        ));
    }
    verify_stolen_window(prefix, &window).map_err(|error| {
        format!(
            "free-entry target '{}' at 0x{site:08X} does not match the verified retail prologue: {error}",
            target.id
        )
    })?;
    let mut current = [0u8; 5];
    current.copy_from_slice(&window[..5]);
    if current[0] == 0xE9 {
        return Err(format!(
            "free-entry target '{}' at 0x{site:08X} already starts with an E9 detour (target 0x{:08X}); refusing to overwrite it",
            target.id,
            decode_e9_target(site, &current).unwrap_or(0)
        ));
    }
    Ok((site, prefix))
}

/// Install and verify one dormant free-entry adapter at loader bootstrap.
fn bootstrap_free_entry(target: &'static TargetDescriptor) -> Result<(), String> {
    let state = entry_state(target.id)
        .ok_or_else(|| format!("missing entry state for target '{}'", target.id))?;
    if state.loader_active.load(Ordering::Acquire) {
        return verify_free_entry(target);
    }
    let adapter = adapter_va(target.id)
        .ok_or_else(|| format!("missing typed adapter for '{}'", target.id))?;
    let (site, prefix) = preflight_free_entry(target)?;
    state.stock_trampoline_va.store(0, Ordering::Release);
    let trampoline_state = state;
    let detour = match install_entry_detour_notifying(site, adapter, prefix, 5, move |trampoline| {
        trampoline_state
            .stock_trampoline_va
            .store(trampoline as usize, Ordering::Release);
    }) {
        Ok(detour) => detour,
        Err(error) => {
            state.stock_trampoline_va.store(0, Ordering::Release);
            return Err(error);
        }
    };
    state.site_va.store(site, Ordering::Release);
    *state.detour.lock() = Some(detour);
    if let Err(error) = verify_free_entry_at(target) {
        return Err(format!(
            "{error}; the adapter remains dormant and unavailable to mods"
        ));
    }
    state.loader_active.store(true, Ordering::Release);
    Ok(())
}

/// Install the dormant free-entry adapters from the loader bootstrap worker.
///
/// Called once by `region_engine::hooks::install_region_engine_hooks` after the fixed-base batch is
/// written and before the bootstrap is marked ready. Each target is independent: a failure is
/// reported for the loader log and leaves that target unavailable (fail-closed), without touching
/// other targets or any already-written fixed-base patch. Runtime mod install/uninstall never calls
/// this function.
pub(crate) fn bootstrap_free_entry_adapters() -> FreeEntryBootstrap {
    let mut report = FreeEntryBootstrap::default();
    for &id in FREE_ENTRY_TARGETS {
        let Some(target) = target_descriptor(id) else {
            report
                .failures
                .push(format!("{id}: missing target descriptor"));
            continue;
        };
        match bootstrap_free_entry(target) {
            Ok(()) => report.installed += 1,
            Err(error) => report.failures.push(format!("{id}: {error}")),
        }
    }
    report
}

/// Arm a free entry target by verifying its bootstrap-installed dormant adapter.
///
/// This performs no code-byte write and no allocation: the `E9`, adapter and stock trampoline are
/// all loader-bootstrap state. A target whose bootstrap failed (or whose site was re-pointed
/// afterwards) fails closed here.
fn install_free_entry(target: &'static TargetDescriptor) -> Result<(), String> {
    verify_free_entry(target)
}

/// Disarm a free entry target while leaving the loader-bootstrap adapter dormant.
///
/// The `E9` and its stock trampoline stay live for process lifetime, so no in-flight call can lose
/// its trampoline and no runtime code byte is rewritten. The site's ownership is re-verified first:
/// a re-pointed or reverted entry returns an error (the registry record stays, nothing is
/// overwritten). A target that was never bootstrapped is a no-op.
fn uninstall_free_entry(target: &'static TargetDescriptor) -> Result<(), String> {
    let Some(state) = entry_state(target.id) else {
        return Ok(());
    };
    if !state.loader_active.load(Ordering::Acquire) {
        return Ok(());
    }
    verify_free_entry_at(target).map_err(|error| {
        format!(
            "refusing to disarm free-entry target '{}': {error}; loader-owned dormant adapter left in place",
            target.id
        )
    })?;
    Ok(())
}

/// Require the loader's verified bootstrap batch before arming any SimCity entry adapter.
///
/// Region-engine bootstrap verifies the loaded SimCity.exe build hash and installs the loader
/// entries; a free/traffic target must not arm on an unverified or partially initialized build.
fn require_bootstrap(target: &TargetDescriptor) -> Result<(), String> {
    if crate::hooks::bootstrap_ready() {
        Ok(())
    } else {
        Err(format!(
            "target '{}' requires the verified loader bootstrap batch; region-engine hooks are not ready",
            target.id
        ))
    }
}

/// Live `TargetInstaller` for all catalogue targets this layer owns.
pub(crate) struct LiveInstaller;

impl TargetInstaller for LiveInstaller {
    /// Arm one target's native dispatcher. Fixed-base targets require the loader-owned detour to
    /// be active and targeting our adapter; free entries verify their bootstrap-installed dormant
    /// adapter (no runtime code write); clock pointer/data and `TrafficDtUpdate` delegate to their
    /// existing mechanism owners.
    fn install_target(&self, target: &'static TargetDescriptor) -> Result<(), String> {
        if matches!(
            target.id,
            ids::CLOCK_TIME_CALLBACK_SLOT | ids::CLOCK_LAST_TIME
        ) {
            return SlotHookInstaller.install_target(target);
        }
        {
            require_bootstrap(target)?;
            match target.id {
            ids::TRAFFIC_DT_UPDATE => crate::native_vehicle_hook::ensure_chain_slot(),
            id if FIXED_BASE_TARGETS.contains(&id) => verify_fixed_entry(target),
            id if FREE_ENTRY_TARGETS.contains(&id) => install_free_entry(target),
            ids::CLOCK_CURRENT_TIME => Err(
                "target 'WTF.currentTime' is fail-closed: its EAWebKit prologue contains ASLR-relocated absolute operands that the shared prologue relocator does not rewrite; use clockEaWebKitTimeCallbackSlot or clockSimCityTimeCallback"
                    .into(),
            ),
            ids::TERRAIN_MAX_SCALE_SETTER => {
                Err("target 'cTerrainGfx.TerrainMaxScaleSetter' is loader-only".into())
            }
            other => Err(format!(
                "native dispatcher for target '{other}' is not implemented in this build"
            )),
            }
        }
    }

    /// Disarm one target when its last mod node is removed. Fixed-base and free-entry adapters stay
    /// dormant and fast-path their loader/stock base; only the clock slots and the `DtUpdate` slot
    /// are restored by their mechanism owners.
    fn uninstall_target(&self, target: &'static TargetDescriptor) -> Result<(), String> {
        match target.id {
            ids::CLOCK_TIME_CALLBACK_SLOT | ids::CLOCK_LAST_TIME => {
                SlotHookInstaller.uninstall_target(target)
            }
            ids::TRAFFIC_DT_UPDATE => crate::native_vehicle_hook::release_chain_slot(),
            id if FIXED_BASE_TARGETS.contains(&id) => Ok(()),
            id if FREE_ENTRY_TARGETS.contains(&id) => uninstall_free_entry(target),
            _ => Ok(()),
        }
    }

    /// Re-verify a live target; returns whether bytes were changed (never, for this layer).
    fn ensure_target(&self, target: &'static TargetDescriptor) -> Result<bool, String> {
        match target.id {
            ids::CLOCK_TIME_CALLBACK_SLOT | ids::CLOCK_LAST_TIME => {
                SlotHookInstaller.ensure_target(target)
            }
            ids::TRAFFIC_DT_UPDATE => {
                crate::native_vehicle_hook::ensure_chain_slot()?;
                Ok(false)
            }
            id if FIXED_BASE_TARGETS.contains(&id) => {
                verify_fixed_entry(target)?;
                Ok(false)
            }
            id if FREE_ENTRY_TARGETS.contains(&id) => {
                verify_free_entry(target)?;
                Ok(false)
            }
            other => Err(format!(
                "target '{other}' is not owned by the live installer"
            )),
        }
    }
}

/// Return the live `TargetInstaller` for the process-wide registry.
pub(crate) fn live_installer() -> LiveInstaller {
    LiveInstaller
}

/// Register the original/loader base invokers used by `GetFunction` and override `next()`.
pub(crate) fn register_base_invokers(registry: &HookRegistry) {
    for &target in FIXED_BASE_TARGETS {
        registry.set_base_invoker(
            target,
            Arc::new(move |frame: &mut HookFrame| base_from_frame_fixed(target, frame))
                as BaseInvoker,
        );
    }
    for &target in FREE_ENTRY_TARGETS {
        registry.set_base_invoker(
            target,
            Arc::new(move |frame: &mut HookFrame| base_from_frame_free(target, frame))
                as BaseInvoker,
        );
    }
    registry.set_base_invoker(
        ids::TRAFFIC_DT_UPDATE,
        Arc::new(base_from_frame_traffic_dt_update) as BaseInvoker,
    );
}

/// Whether a target entry's adapter is armed and ready for mod hooks.
pub(crate) fn is_seam_ready(seam: EngineSeam) -> bool {
    match seam {
        EngineSeam::Region(_region) => {
            if let Some(target) = target_for_seam(seam) {
                if FIXED_BASE_TARGETS.contains(&target.id) {
                    return crate::hooks::bootstrap_ready()
                        && entry_state(target.id)
                            .is_some_and(|state| state.loader_active.load(Ordering::Acquire));
                }
                if FREE_ENTRY_TARGETS.contains(&target.id) {
                    return crate::hooks::bootstrap_ready() && verify_free_entry(target).is_ok();
                }
            }
            crate::hooks::bootstrap_ready()
        }
        EngineSeam::Traffic(TrafficSeam::TrafficEntryLaneChoice) => {
            crate::hooks::bootstrap_ready()
                && target_for_seam(seam).is_some_and(|target| verify_free_entry(target).is_ok())
        }
        EngineSeam::Traffic(TrafficSeam::TrafficDtUpdate) => {
            crate::hooks::bootstrap_ready() && crate::native_vehicle_hook::dt_update_slot_ready()
        }
        EngineSeam::Traffic(_) => false,
        EngineSeam::Clock(ClockSeam::ClockEaWebKitCurrentTime) => false,
        EngineSeam::Clock(ClockSeam::ClockSimCityTimeCallback) => {
            crate::hooks::bootstrap_ready()
                && target_for_seam(seam).is_some_and(|target| verify_free_entry(target).is_ok())
        }
        EngineSeam::Clock(_) => slot_hooks::probe_clock_seams().is_ok(),
    }
}

/// Whether the traffic `DtUpdate` chain has any published callable mod node.
pub(crate) fn traffic_dt_update_has_mods() -> bool {
    crate::hooks::global_hook_registry().target_has_mods(ids::TRAFFIC_DT_UPDATE)
}

/// Dispatch one `cTransportVehicle::DtUpdate` call through the hooks chain.
pub(crate) fn dispatch_traffic_dt_update(this: u32, dt: f32) {
    dispatch_traffic_dt_update_frame(this, dt);
}

/// Release the `DtUpdate` chain slot and restore clock slots.
///
/// No entry `E9` is restored here. The fixed-base entries are loader-owned and the free-entry
/// adapters are bootstrap-installed and loader-owned; both stay dormant for process lifetime (the
/// loader DLL is pinned and the process is detaching). Restoring them on shutdown would be another
/// runtime code-byte write and could race in-flight calls, so uninstall/last-mod paths never touch
/// the `E9` bytes. Called by `slot_hooks::shutdown` during loader shutdown.
pub(crate) fn shutdown() {
    let _ = crate::native_vehicle_hook::release_chain_slot();
    if let Some(target) = target_descriptor(ids::CLOCK_TIME_CALLBACK_SLOT) {
        let _ = SlotHookInstaller.uninstall_target(target);
    }
    if let Some(target) = target_descriptor(ids::CLOCK_LAST_TIME) {
        let _ = SlotHookInstaller.uninstall_target(target);
    }
}
