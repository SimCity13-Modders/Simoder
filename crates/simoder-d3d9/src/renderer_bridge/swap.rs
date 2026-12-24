#![forbid(unsafe_code)]

//! Live shader swap planning/execution for Phase C.
//!
//! A swap is planned from the handle ledger and the pending generation, executed outside the core
//! lock with the C helpers (create new handles, atomically replace the alias table), and then
//! committed by `runtime::BridgeCore`. Failure before the alias commit releases every newly created
//! handle and leaves the previous generation, ledger and alias table untouched (fail-closed).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use simoder_core::LogLevel;

use super::emit_bridge_log;
use super::ledger::{CurrentKind, HandleLedger, HandleOrigin};
use super::program::{ProgramKey, Stage};
use super::runtime::Generation;
use super::{MAX_HANDLES, MAX_SHADER_ALIASES};

/// One `(stage, from, to)` alias entry shared with `simoder_shader_alias` in `d3d9_frame.c`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RawShaderAlias {
    /// `0` vertex, `1` pixel (`Stage::c_code`).
    pub(crate) stage: u32,
    /// Old/game-held handle value.
    pub(crate) from: usize,
    /// Current replacement handle value.
    pub(crate) to: usize,
}

const _: () = assert!(
    core::mem::size_of::<RawShaderAlias>()
        == if core::mem::size_of::<usize>() == 8 {
            24
        } else {
            12
        },
    "RawShaderAlias layout must match simoder_shader_alias in d3d9_frame.c"
);

impl RawShaderAlias {
    /// Build one entry from typed stage and opaque handles.
    pub(crate) fn new(stage: Stage, from: usize, to: usize) -> Self {
        Self {
            stage: stage.c_code(),
            from,
            to,
        }
    }
}

/// Native operations a swap needs; production uses the C helpers through `device_proxy/native.rs`
/// and host tests inject an in-memory implementation.
pub(crate) trait ShaderHandleOps {
    /// Create one shader handle from validated bytes on the current device.
    fn create_shader(
        &mut self,
        device: usize,
        stage: Stage,
        bytes: &[u8],
        is_shadow: bool,
    ) -> Result<usize, String>;

    /// Atomically replace the live alias table with `aliases`.
    fn replace_aliases(&mut self, aliases: &[RawShaderAlias]) -> Result<(), String>;

    /// Release one bridge-owned handle (Reset rollback or failed swap cleanup).
    fn release_shader(&mut self, stage: Stage, handle: usize) -> bool;
}

/// One planned program change.
#[derive(Debug, Clone)]
pub(crate) struct SwapChange {
    /// Baseline program key.
    pub(crate) key: ProgramKey,
    /// Shader stage.
    pub(crate) stage: Stage,
    /// Baseline display id for logs/diagnostics.
    pub(crate) display_id: String,
    /// Bytecode the replacement handle must be created from.
    pub(crate) bytes: Arc<[u8]>,
    /// Whether the replacement is a baseline or override handle.
    pub(crate) origin: HandleOrigin,
    /// SHA-256 of `bytes`.
    pub(crate) bytecode_sha256: String,
    /// Shadow-frustum VS flag forwarded to the C helper.
    pub(crate) is_shadow: bool,
}

/// A fully validated swap plan (empty when no tracked program changes).
#[derive(Debug, Default)]
pub(crate) struct SwapPlan {
    /// Replacement handles to create. All are released if any step fails.
    pub(crate) changes: Vec<SwapChange>,
}

/// One replacement handle that was created and is about to be committed to the ledger.
#[derive(Debug, Clone)]
pub(crate) struct AppliedChange {
    /// Baseline program key.
    pub(crate) key: ProgramKey,
    /// Newly created handle.
    pub(crate) handle: usize,
    /// Baseline or override origin.
    pub(crate) origin: HandleOrigin,
    /// SHA-256 of the created bytecode.
    pub(crate) bytecode_sha256: String,
}

/// Plan the replacement handles for a pending generation (or Clear when `target` is `None`).
///
/// Programs whose current handle already represents the desired bytecode are left untouched; a
/// program whose current handle is an override is switched back to its retained baseline when the
/// pending generation has no target for it. A program whose baseline bytes were not retained
/// (baseline-retention budget exhausted) is left unchanged with a warning rather than blocking the
/// swap, so Clear stays fail-closed; the ledger additionally reserves one free slot for every
/// program whose Clear would need a baseline handle.
pub(crate) fn plan_swap(
    ledger: &HandleLedger,
    target: Option<&Generation>,
    clear: bool,
) -> Result<SwapPlan, String> {
    if !clear && target.is_none() {
        return Err("pending active generation is missing".into());
    }
    let mut changes = Vec::new();
    for tracked in ledger.tracked_programs() {
        let current = ledger
            .current_kind(&tracked.key)
            .ok_or_else(|| format!("program {} has no current handle", tracked.baseline_id))?;
        let baseline_sha = tracked.key.sha256_hex();
        let matched = if clear {
            None
        } else {
            let generation =
                target.ok_or_else(|| "pending active generation is missing".to_string())?;
            generation.find_identity(
                tracked.stage,
                tracked.key,
                tracked.input_key,
                &tracked.baseline_id,
                &tracked.input_id,
            )
        };
        let want_override = matched
            .as_ref()
            .map(|(target, _)| target.bytecode_sha256 != baseline_sha)
            .unwrap_or(false);
        if want_override {
            let (target, _mode) = matched.expect("matched target");
            if matches!(&current, CurrentKind::Override { sha256: Some(sha) } if *sha == target.bytecode_sha256)
            {
                continue;
            }
            if tracked.baseline_bytes.is_none() {
                emit_bridge_log(
                    LogLevel::Warning,
                    &format!(
                        "BRIDGE swap-skip program={} reason=baseline-retention-exhausted",
                        tracked.baseline_id
                    ),
                );
                continue;
            }
            changes.push(SwapChange {
                key: tracked.key,
                stage: tracked.stage,
                display_id: tracked.baseline_id.clone(),
                bytes: Arc::from(target.bytecode.as_slice()),
                origin: HandleOrigin::Override,
                bytecode_sha256: target.bytecode_sha256.clone(),
                is_shadow: tracked.is_shadow,
            });
            continue;
        }
        // Desired state is baseline. A current baseline handle always satisfies it; a function
        // handle satisfies it only when the built-in baseline is byte-identical to the input.
        let needs_baseline = match current {
            CurrentKind::Override { .. } => true,
            CurrentKind::Function => tracked.key != tracked.input_key,
            CurrentKind::Baseline => false,
        };
        if needs_baseline {
            let Some(bytes) = tracked.baseline_bytes.as_ref() else {
                emit_bridge_log(
                    LogLevel::Warning,
                    &format!(
                        "BRIDGE swap-skip program={} reason=baseline-retention-exhausted",
                        tracked.baseline_id
                    ),
                );
                continue;
            };
            changes.push(SwapChange {
                key: tracked.key,
                stage: tracked.stage,
                display_id: tracked.baseline_id.clone(),
                bytes: Arc::clone(bytes),
                origin: HandleOrigin::Baseline,
                bytecode_sha256: baseline_sha,
                is_shadow: tracked.is_shadow,
            });
        }
    }
    let entries_after = ledger.len().saturating_add(changes.len());
    let mut clear_after = 0usize;
    let changes_by_key: HashMap<&ProgramKey, &SwapChange> =
        changes.iter().map(|change| (&change.key, change)).collect();
    for tracked in ledger.tracked_programs() {
        let changed = changes_by_key.get(&tracked.key).copied();
        let needs_clear = match changed {
            Some(change) => matches!(change.origin, HandleOrigin::Override),
            None => match ledger.current_kind(&tracked.key) {
                Some(CurrentKind::Override { .. }) => true,
                Some(CurrentKind::Function) => tracked.key != tracked.input_key,
                Some(CurrentKind::Baseline) => false,
                None => true,
            },
        };
        clear_after += usize::from(needs_clear);
    }
    if entries_after.saturating_add(clear_after) > MAX_HANDLES {
        return Err(format!(
            "swap needs {} handles and {} Clear replacements on top of {} tracked; ledger/clear-reserve limit is {MAX_HANDLES}",
            changes.len(),
            clear_after,
            ledger.len()
        ));
    }
    let projected_aliases = entries_after.saturating_sub(ledger.tracked_count());
    if projected_aliases > MAX_SHADER_ALIASES {
        return Err(format!(
            "swap needs {projected_aliases} aliases; alias limit is {MAX_SHADER_ALIASES}"
        ));
    }
    Ok(SwapPlan { changes })
}

/// Build the complete alias table from the ledger plus `created` replacement handles.
///
/// Every historical handle of a program aliases directly to that program's current handle; the
/// newest handle is never an alias source. Replacing the whole table keeps repeated swaps bounded
/// and avoids chains. Created handles are projected as address-reuse detachments before the table
/// is built: a handle created for one program is removed from every other program's history (and,
/// if that address was another program's current handle, its previous handle is promoted), so the
/// table matches the post-Record ledger and cannot reintroduce a cross-program alias.
pub(crate) fn build_alias_entries(
    ledger: &HandleLedger,
    created: &[AppliedChange],
) -> Vec<RawShaderAlias> {
    let created_by_key: BTreeMap<ProgramKey, usize> = created
        .iter()
        .map(|change| (change.key, change.handle))
        .collect();
    let mut aliases = Vec::new();
    for tracked in ledger.tracked_programs() {
        let created_for_other: BTreeSet<usize> = created
            .iter()
            .filter(|change| change.key != tracked.key)
            .map(|change| change.handle)
            .collect();
        let own_created = created_by_key.get(&tracked.key).copied();
        let remaining: Vec<usize> = tracked
            .handles
            .iter()
            .copied()
            .filter(|handle| !created_for_other.contains(handle))
            .collect();
        let current = if let Some(handle) = own_created {
            handle
        } else if created_for_other.contains(&tracked.current) {
            // The reused address was this program's current handle: the ledger promotes the last
            // remaining historical handle (or drops the program if none remains).
            let Some(&promoted) = remaining.last() else {
                continue;
            };
            promoted
        } else {
            tracked.current
        };
        for &handle in &remaining {
            if handle != current {
                aliases.push(RawShaderAlias::new(tracked.stage, handle, current));
            }
        }
    }
    aliases
}

/// Create every replacement handle and atomically publish the new alias table.
///
/// On any failure the already-created handles are released and `Err` is returned; the alias table
/// and ledger are unchanged (the C batch replace validates before committing).
pub(crate) fn execute_swap(
    device: usize,
    ops: &mut dyn ShaderHandleOps,
    ledger: &HandleLedger,
    plan: &SwapPlan,
) -> Result<(Vec<AppliedChange>, Vec<RawShaderAlias>), String> {
    let mut created: Vec<(Stage, usize)> = Vec::new();
    let mut applied = Vec::with_capacity(plan.changes.len());
    for change in &plan.changes {
        match ops.create_shader(device, change.stage, &change.bytes, change.is_shadow) {
            Ok(handle) if handle != 0 => {
                created.push((change.stage, handle));
                applied.push(AppliedChange {
                    key: change.key,
                    handle,
                    origin: change.origin,
                    bytecode_sha256: change.bytecode_sha256.clone(),
                });
            }
            Ok(_) => {
                release_created(ops, &created);
                return Err(format!(
                    "create shader returned a null handle for {}",
                    change.display_id
                ));
            }
            Err(error) => {
                release_created(ops, &created);
                return Err(format!(
                    "create shader failed for {}: {error}",
                    change.display_id
                ));
            }
        }
    }
    let aliases = build_alias_entries(ledger, &applied);
    if aliases.len() > MAX_SHADER_ALIASES {
        release_created(ops, &created);
        return Err(format!(
            "swap produced {} aliases; alias limit is {MAX_SHADER_ALIASES}",
            aliases.len()
        ));
    }
    if let Err(error) = ops.replace_aliases(&aliases) {
        release_created(ops, &created);
        return Err(format!("alias commit failed: {error}"));
    }
    Ok((applied, aliases))
}

/// Release every handle created for a failed swap in reverse creation order.
pub(crate) fn release_created(ops: &mut dyn ShaderHandleOps, created: &[(Stage, usize)]) {
    for &(stage, handle) in created.iter().rev() {
        if handle != 0 && !ops.release_shader(stage, handle) {
            emit_bridge_log(
                LogLevel::Warning,
                &format!(
                    "BRIDGE warning rollback-release-failed stage={} handle=0x{handle:X}",
                    stage.label()
                ),
            );
        }
    }
}

#[cfg(all(windows, not(test)))]
pub(crate) use native_ops::NativeHandleOps;

/// Fail-closed operations for non-Windows hosts and unit-test builds where C helpers are absent.
#[cfg(not(all(windows, not(test))))]
pub(crate) struct UnavailableHandleOps;

#[cfg(not(all(windows, not(test))))]
impl ShaderHandleOps for UnavailableHandleOps {
    fn create_shader(
        &mut self,
        _device: usize,
        _stage: Stage,
        _bytes: &[u8],
        _is_shadow: bool,
    ) -> Result<usize, String> {
        Err("native shader swap helpers are unavailable on this build".into())
    }

    fn replace_aliases(&mut self, aliases: &[RawShaderAlias]) -> Result<(), String> {
        // An empty table is a no-op on every build; only non-empty alias commits need the C helper.
        if aliases.is_empty() {
            Ok(())
        } else {
            Err("native shader swap helpers are unavailable on this build".into())
        }
    }

    fn release_shader(&mut self, _stage: Stage, _handle: usize) -> bool {
        false
    }
}

#[cfg(all(windows, not(test)))]
mod native_ops {
    //! Production [`ShaderHandleOps`] backed by the C swap helpers in `d3d9_frame.c`.

    use super::{RawShaderAlias, ShaderHandleOps};
    use crate::renderer_bridge::program::Stage;

    /// Native D3D9 swap operations executed on the render thread.
    pub(crate) struct NativeHandleOps;

    impl ShaderHandleOps for NativeHandleOps {
        fn create_shader(
            &mut self,
            device: usize,
            stage: Stage,
            bytes: &[u8],
            is_shadow: bool,
        ) -> Result<usize, String> {
            crate::device_proxy::native::bridge_create_shader(device, stage, bytes, is_shadow)
        }

        fn replace_aliases(&mut self, aliases: &[RawShaderAlias]) -> Result<(), String> {
            if crate::device_proxy::native::bridge_replace_shader_aliases(aliases) {
                Ok(())
            } else {
                Err("native alias table rejected the batch".into())
            }
        }

        fn release_shader(&mut self, stage: Stage, handle: usize) -> bool {
            crate::device_proxy::native::bridge_release_shader(stage, handle)
        }
    }
}
