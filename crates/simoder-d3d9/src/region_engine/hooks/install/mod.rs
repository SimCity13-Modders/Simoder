//! Fixed-base region-engine bootstrap installer.
//!
//! [`install_region_engine_hooks`] resolves the build's `10.3.6.0` seams fail-closed, prepares every
//! W^X trampoline, mid-function stub and operand redirect before touching `.text`, seals the
//! trampoline page executable, and only then writes the 44 loader-owned bootstrap patches. The
//! phases live in focused child modules:
//!
//! - [`entry`] — ten hooks-v2 entry detours plus the two forest/page observers;
//! - [`gate`] — the FP-preserving callback thunks and shared instance-gate addresses;
//! - [`terrain`] — the gated EcoGame, terrain, stamp and collision mid-function stubs;
//! - [`shader`] — the pixel/vertex/D3DX compile seams and the `pathsTopDown` veto;
//! - [`redirects`] — the `imm32` operand redirects and the `D3DXCompileShader` IAT slot;
//! - [`apply`] — writes the prepared batch after the trampoline page is sealed.

mod apply;
mod entry;
mod gate;
mod redirects;
mod shader;
mod terrain;

use std::sync::atomic::Ordering;

use simoder_core::{LogLevel, LogSourceType};

use super::{
    FREE_ENTRY_ADAPTER_COUNT, HOOKS_INSTALLED, INSTALL_MUTEX, INSTALLED_HOOK_COUNT, RESOLVED_SEAMS,
    RegionEngineHooks, TrampolinePage,
};
use crate::hooks::seams::ResolvedRegionSeams;
use crate::region_engine::profile::{ActiveRegionScalars, RegionEnvironmentRegistry};
use crate::region_engine::{ZONING_GRID_INNER_DISPATCH, global_region_registry};
use crate::win32_hook_util::{OwnedModuleSnapshot, snapshot_loaded_module};

/// One prepared direct `E9` detour or mid-function stub waiting for the W^X seal.
#[derive(Debug, Clone, Copy)]
pub(super) struct PreparedStub {
    /// Verified `.text` address of the patched instruction or stub body.
    pub(super) site_va: u32,
    /// Number of verified instruction bytes overwritten by the `E9` jump.
    pub(super) stolen_len: usize,
    /// Entry address on the prepared trampoline page (or a Rust callback for an entry detour).
    pub(super) target: usize,
}

/// One prepared loader-owned entry detour routed through the hooks-v2 typed adapter.
#[derive(Debug, Clone, Copy)]
pub(super) struct PreparedEntryDetour {
    /// Region seam whose entry is detoured.
    pub(super) seam: crate::hooks::seams::RegionSeam,
    /// Verified entry address of the retail procedure.
    pub(super) site_va: u32,
    /// Number of prefix-verified instruction bytes replaced by the `E9` detour.
    pub(super) stolen_len: usize,
    /// Rust callback invoked by the hooks-v2 typed adapter.
    pub(super) loader_hook: usize,
}

/// One prepared `imm32` operand redirect in live `.text`.
#[derive(Debug, Clone, Copy)]
pub(super) struct PreparedImm32 {
    /// Verified address of the 4-byte immediate/displacement operand.
    pub(super) site_va: u32,
    /// Process-owned scalar or retail cell address the operand is redirected to.
    pub(super) value: u32,
}

/// One prepared IAT pointer-slot exchange.
#[derive(Debug, Clone, Copy)]
pub(super) struct PreparedIatSeam {
    /// Resolved `D3DXCompileShaderIat` slot address.
    pub(super) slot_va: u32,
    /// Loaded executable image base used to verify the live slot owner.
    pub(super) image_base: u32,
}

/// The complete fixed-base patch batch prepared before the trampoline page is sealed.
#[derive(Default)]
pub(super) struct PreparedBootstrap {
    /// Direct detours and mid-function stubs applied with [`super::write_detour_jump`].
    pub(super) stubs: Vec<PreparedStub>,
    /// Loader-owned entry detours applied through the hooks-v2 typed adapter.
    pub(super) entry_detours: Vec<PreparedEntryDetour>,
    /// `imm32` operand redirects.
    pub(super) imm32: Vec<PreparedImm32>,
    /// The optional `D3DXCompileShader` IAT pointer slot.
    pub(super) iat: Option<PreparedIatSeam>,
}

impl PreparedBootstrap {
    /// Record one prepared direct detour or mid-function stub for `site_va`.
    pub(super) fn push_stub(&mut self, site_va: u32, stolen_len: usize, target: usize) {
        self.stubs.push(PreparedStub {
            site_va,
            stolen_len,
            target,
        });
    }
}

/// Resolve the absolute target of a verified 5-byte `E8 rel32` call instruction at `site_va`.
///
/// # Safety
///
/// `site_va` must be the verified address of a 5-byte `E8 rel32` call instruction in live `.text`.
pub(super) unsafe fn call_rel32_target(site_va: u32) -> u32 {
    // SAFETY: The caller verified `site_va` is a live 5-byte `E8 rel32` instruction in `.text`.
    let rel = unsafe { std::ptr::read_unaligned(site_va.wrapping_add(1) as *const i32) };
    site_va.wrapping_add(5).wrapping_add(rel as u32)
}

/// Read a 32-bit displacement operand at `site_va + offset` from a verified `.text` instruction.
///
/// # Safety
///
/// `site_va + offset` must point to a verified 4-byte displacement operand in live `.text`.
pub(super) unsafe fn read_disp32(site_va: u32, offset: u32) -> u32 {
    // SAFETY: The caller verified `site_va + offset` is a 4-byte displacement in live `.text`.
    unsafe { std::ptr::read_unaligned(site_va.wrapping_add(offset) as *const u32) }
}

/// Resolve all `10.3.6.0` region seams fail-closed and install process-lifetime W^X x86 hooks.
///
/// The returned [`RegionEngineHooks::installed`] count is accumulated from the patches that were
/// actually written, so it cannot drift when another detour or operand patch is added.
///
/// Installation is not a transaction: if patch *k* fails, patches `1..k` remain applied and the
/// call returns `Err`. A later call in the same process then fails closed with the partial count
/// instead of rebuilding trampolines from already redirected `.text`.
pub fn install_region_engine_hooks(build_sha256: &str) -> Result<RegionEngineHooks, String> {
    let _install_guard = INSTALL_MUTEX.lock();
    if let Some(report) = installed_report() {
        return Ok(report);
    }
    let partial = INSTALLED_HOOK_COUNT.load(Ordering::Acquire);
    if partial != 0 {
        return Err(format!(
            "region-engine hooks are partially installed ({partial} patches); refusing to re-patch live .text"
        ));
    }
    let snapshot = snapshot_loaded_module(None)?;
    let seams = ResolvedRegionSeams::resolve_retail(build_sha256, &snapshot.as_view())?;
    let seam_count = seams.len();
    let registry = global_region_registry();
    let scalars = registry.active_scalars();
    let mut page = TrampolinePage::allocate(4096)?;
    // The retail environment cells are not touched: they stay at their verified `2048.0f` /
    // `1024.0f` / `-1024.0f` page-lattice values, so no data-cell ownership step runs before the
    // `.text` patches. The city width reaches the control-map ortho and the stamp write-back
    // through the process-owned `side_meters` scalar and the gated stubs only.
    let prepared = prepare_bootstrap(&mut page, &snapshot, &seams, registry, scalars)?;
    // Seal the trampoline page to PAGE_EXECUTE_READ before redirecting any `.text` code.
    page.seal_executable()?;
    let mut installed = 0usize;
    apply::apply_bootstrap(&mut installed, &prepared)?;
    finish_bootstrap(installed, seams, seam_count)
}

/// Return the already-installed report when this process completed the bootstrap.
fn installed_report() -> Option<RegionEngineHooks> {
    if !HOOKS_INSTALLED.load(Ordering::Acquire) {
        return None;
    }
    let verified = RESOLVED_SEAMS.get().map_or(0, ResolvedRegionSeams::len);
    Some(RegionEngineHooks {
        installed: INSTALLED_HOOK_COUNT.load(Ordering::Acquire),
        verified_seams: verified,
        inner_zoning_grid_dispatch: ZONING_GRID_INNER_DISPATCH,
        free_entry_adapters: FREE_ENTRY_ADAPTER_COUNT.get().copied().unwrap_or(0),
    })
}

/// Prepare every fixed-base trampoline, stub and redirect before any `.text` byte is written.
fn prepare_bootstrap(
    page: &mut TrampolinePage,
    snapshot: &OwnedModuleSnapshot,
    seams: &ResolvedRegionSeams,
    registry: &RegionEnvironmentRegistry,
    scalars: &ActiveRegionScalars,
) -> Result<PreparedBootstrap, String> {
    let mut prepared = PreparedBootstrap::default();
    let gate = gate::prepare_gate_addresses(page, registry, scalars)?;
    entry::prepare_entry_detours(page, seams, &mut prepared)?;
    terrain::prepare_terrain_stubs(page, seams, scalars, gate, &mut prepared)?;
    shader::prepare_shader_stubs(page, snapshot, seams, gate, &mut prepared)?;
    redirects::prepare_redirects(snapshot, seams, scalars, &mut prepared)?;
    Ok(prepared)
}

/// Verify the batch, install the dormant free-entry adapters and publish the bootstrap ready.
fn finish_bootstrap(
    installed: usize,
    seams: ResolvedRegionSeams,
    seam_count: usize,
) -> Result<RegionEngineHooks, String> {
    // The guard is count-based: it catches an added or removed patch, and the hook-engine
    // integration tests pin `PATCHED_SEAMS` itself, so a substitution that keeps the count would
    // need both to drift at once.
    if installed != crate::hooks::PATCHED_SEAMS.len() {
        return Err(format!(
            "bootstrap seam catalogue out of sync: {} patches installed, {} listed",
            installed,
            crate::hooks::PATCHED_SEAMS.len()
        ));
    }
    // Free-entry adapters are installed in the same bootstrap, after the fixed-base batch is
    // verified and before the bootstrap is published ready. Each free entry writes its single `E9`
    // once here; runtime mod install/remove only verifies or disarms these dormant adapters.
    let free_report = crate::hooks::x86::bootstrap_free_entry_adapters();
    for failure in &free_report.failures {
        crate::win32_loader::emit_log(
            LogLevel::Warning,
            LogSourceType::Loader,
            "simoder.hooks",
            &format!("free-entry adapter bootstrap failed: {failure}"),
        );
    }
    if free_report.installed > 0 {
        crate::win32_loader::emit_log(
            LogLevel::Info,
            LogSourceType::Loader,
            "simoder.hooks",
            &format!(
                "Installed {} dormant free-entry adapter(s) at loader bootstrap; runtime hook install/remove performs no code-byte writes",
                free_report.installed
            ),
        );
    }
    let _ = FREE_ENTRY_ADAPTER_COUNT.set(free_report.installed);
    // One source of truth: the loader's own batch is recorded in the same registry mods use, so
    // `api.hooks.list()` and the ownership rules see it. Bootstrap records are never detachable.
    let _ = crate::hooks::global_hook_registry().register_bootstrap(crate::hooks::PATCHED_SEAMS);
    // The registry is authoritative only once the batch is recorded; the mod-facing capability
    // refuses hook operations until then.
    crate::hooks::mark_bootstrap_ready();
    let _ = RESOLVED_SEAMS.set(seams);
    HOOKS_INSTALLED.store(true, Ordering::Release);
    Ok(RegionEngineHooks {
        installed,
        verified_seams: seam_count,
        inner_zoning_grid_dispatch: ZONING_GRID_INNER_DISPATCH,
        free_entry_adapters: free_report.installed,
    })
}
