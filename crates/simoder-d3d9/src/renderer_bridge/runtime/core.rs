#![forbid(unsafe_code)]

//! Bridge core state: catalogue/ledger, creation observation and device lifecycle hooks.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;

use simoder_core::LogLevel;

use super::super::catalogue::{Catalogue, OverrideStatus};
use super::super::ledger::{HandleLedger, HandleOrigin, HandleRecord};
use super::super::manifest::{BuildPin, TargetManifest};
use super::super::pack::{PackRecord, PackState};
use super::super::program::{MatchMode, ProgramKey, ProgramSnapshot, Stage};
use super::super::swap::ShaderHandleOps;
use super::super::{
    MAX_ERROR_CHARS, MAX_ERRORS, MAX_PROGRAM_LOG_LINES, MAX_TARGET_MISS_LOG_LINES, emit_bridge_log,
};
use super::ProgramRef;
use super::authorization::{BridgePaths, pack_root_authorized};
use super::plan::{Generation, SelectionPlan};

/// Result of one creation-time override lookup.
#[derive(Debug, Default)]
pub(crate) struct SelectionOutcome {
    /// Replacement SM3 token stream when a pack target matched; `None` keeps baseline/retail.
    pub(crate) override_dwords: Option<Vec<u32>>,
    /// Observed program identity (absent when the bridge is disabled).
    pub(crate) program: Option<ProgramRef>,
}

/// Active selected pack and generation.
#[derive(Debug, Clone)]
pub(super) struct ActivePack {
    pub(super) id: String,
    pub(super) owner: Option<String>,
    pub(super) root: PathBuf,
    pub(super) generation: u64,
    pub(super) compiled: Arc<Generation>,
    pub(super) manifest_sha256: String,
}

/// Desired state of a pending generation at the next Present boundary.
#[derive(Debug, Clone)]
pub(super) enum PendingTarget {
    /// Clear to retail/built-in baseline (select null / active pack removed).
    Clear,
    /// Activate one compiled pack generation.
    Active(ActivePack),
}

/// Who staged a pending generation. Automatic hot-reload and authorization actions must never
/// overwrite a manual select/reload/refresh that is still pending.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PendingOrigin {
    /// Explicit host tool or Base mod call.
    Manual,
    /// Automatic hot-reload poller.
    Hot,
    /// Live mod authorization reconciliation or automatic refresh.
    Authorization,
}

/// Identity of the active generation captured when an off-lock compile starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ActiveToken {
    /// Active pack id.
    pub(super) id: String,
    /// Owning mod id, if mod-owned.
    pub(super) owner: Option<String>,
    /// Active pack source root.
    pub(super) root: PathBuf,
    /// Active generation number.
    pub(super) generation: u64,
}

/// Generation staged by select/reload/refresh/hot-reload and applied on the render thread.
#[derive(Debug, Clone)]
pub(super) struct PendingGeneration {
    /// Action label (`select`, `reload`, `refresh`, `hot-reload`, `hot-reload-clear`).
    pub(super) action: &'static str,
    /// Target state.
    pub(super) target: PendingTarget,
    /// Origin of the stage decision.
    pub(super) origin: PendingOrigin,
}

/// Counters reported in status.
#[derive(Debug, Clone, Default)]
pub(super) struct Counters {
    pub(super) creations: u64,
    pub(super) overrides: u64,
    pub(super) target_misses: u64,
    pub(super) create_fallbacks: u64,
    pub(super) reloads: u64,
    pub(super) refreshes: u64,
    pub(super) swaps: u64,
    pub(super) hot_reloads: u64,
    pub(super) override_skips: u64,
}

/// Complete in-memory bridge state.
pub(crate) struct BridgeCore {
    pub(super) paths: Option<BridgePaths>,
    pub(super) build: BuildPin,
    pub(super) packs: BTreeMap<String, PackRecord>,
    pub(super) active: Option<ActivePack>,
    pub(super) pending: Option<PendingGeneration>,
    pub(super) catalogue: Catalogue,
    pub(super) ledger: HandleLedger,
    /// Whether the current handle-ledger saturation episode already emitted its warning.
    ///
    /// The ledger deliberately rejects handles beyond `MAX_HANDLES` and never applies an
    /// untracked override. Launcher/startup churn can reject thousands of creations in a row,
    /// so the warning is emitted once per episode and re-armed only at a Reset/new-device
    /// lifecycle boundary.
    pub(super) ledger_full_warned: bool,
    pub(super) failed: BTreeSet<ProgramKey>,
    pub(super) counters: Counters,
    pub(super) errors: VecDeque<String>,
    pub(super) program_log_lines: u32,
    pub(super) target_miss_log_lines: u32,
    pub(super) override_skip_log_lines: u32,
    pub(super) next_generation: u64,
    pub(super) present_ordinal: u64,
}

impl BridgeCore {
    /// Empty, disabled bridge core (no packs, no catalogue work).
    pub(crate) fn empty() -> Self {
        Self::disabled(BuildPin::from_config())
    }

    /// Disabled bridge core retaining the build pin for diagnostics.
    pub(crate) fn disabled(build: BuildPin) -> Self {
        Self {
            paths: None,
            build,
            packs: BTreeMap::new(),
            active: None,
            pending: None,
            catalogue: Catalogue::new(),
            ledger: HandleLedger::new(),
            ledger_full_warned: false,
            failed: BTreeSet::new(),
            counters: Counters::default(),
            errors: VecDeque::new(),
            program_log_lines: 0,
            target_miss_log_lines: 0,
            override_skip_log_lines: 0,
            next_generation: 0,
            present_ordinal: 0,
        }
    }

    /// Build a bootstrapped core from one discovery pass and log its outcome.
    pub(crate) fn from_discovery(
        paths: BridgePaths,
        build: BuildPin,
        discovery: super::super::pack::Discovery,
    ) -> Self {
        for warning in &discovery.warnings {
            emit_bridge_log(LogLevel::Warning, &format!("BRIDGE warning {warning}"));
        }
        let mut rejected = 0usize;
        let mut errors = VecDeque::new();
        for record in &discovery.packs {
            if let PackState::Rejected { reason } = &record.state {
                rejected += 1;
                let line = format!(
                    "pack-rejected pack={} owner={} reason={reason}",
                    record.id,
                    record.owner.as_deref().unwrap_or("standalone")
                );
                emit_bridge_log(LogLevel::Warning, &format!("BRIDGE {line}"));
                if errors.len() < MAX_ERRORS {
                    errors.push_back(line);
                }
            }
        }
        let loaded = discovery.packs.len().saturating_sub(rejected);
        emit_bridge_log(
            LogLevel::Info,
            &format!(
                "BRIDGE init packs={loaded} rejected={rejected} active=none standalone={}",
                paths.standalone_root.display()
            ),
        );
        let packs = discovery
            .packs
            .into_iter()
            .map(|record| (record.id.clone(), record))
            .collect();
        Self {
            paths: Some(paths),
            build,
            packs,
            active: None,
            pending: None,
            catalogue: Catalogue::new(),
            ledger: HandleLedger::new(),
            ledger_full_warned: false,
            failed: BTreeSet::new(),
            counters: Counters::default(),
            errors,
            program_log_lines: 0,
            target_miss_log_lines: 0,
            override_skip_log_lines: 0,
            next_generation: 0,
            present_ordinal: 0,
        }
    }

    /// Whether the bridge is bootstrapped (enabled, verified build).
    pub(crate) fn is_bootstrapped(&self) -> bool {
        self.paths.is_some()
    }

    /// Record one bounded error in the ring and emit a `BRIDGE error` warning.
    pub(crate) fn record_error(&mut self, message: &str) {
        let mut text: String = message.chars().take(MAX_ERROR_CHARS).collect();
        if text.is_empty() {
            text = "unknown error".into();
        }
        emit_bridge_log(LogLevel::Warning, &format!("BRIDGE error {text}"));
        if self.errors.len() >= MAX_ERRORS {
            self.errors.pop_front();
        }
        self.errors.push_back(text);
    }

    /// Observe one creation and decide whether an override applies.
    pub(crate) fn observe_and_select(
        &mut self,
        stage: Stage,
        snapshot: ProgramSnapshot,
        is_shadow: bool,
    ) -> SelectionOutcome {
        if !self.is_bootstrapped() {
            return SelectionOutcome::default();
        }
        let present = self.present_ordinal;
        let active_info = self.active.as_ref().map(|active| {
            (
                active.id.clone(),
                Arc::clone(&active.compiled),
                active.generation,
            )
        });
        let mut selected: Option<(String, Vec<u8>, TargetManifest, MatchMode, u64, String)> = None;
        let mut override_skipped = false;
        if let Some((pack_id, compiled, generation)) = &active_info
            && !self.failed.contains(&snapshot.baseline)
            && let Some((target, mode)) = compiled.find(&snapshot)
        {
            // An override is applied only when its handle can be tracked, aliased and later
            // cleared: the ledger must have a slot plus Clear headroom, and the baseline must fit
            // the retention budget (or already be retained). Otherwise keep retail.
            match self
                .ledger
                .can_apply_override(&snapshot.baseline, snapshot.baseline_bytes.len())
            {
                Ok(()) => {
                    selected = Some((
                        pack_id.clone(),
                        target.bytecode.clone(),
                        target.target.clone(),
                        mode,
                        *generation,
                        target.bytecode_sha256.clone(),
                    ));
                }
                Err(reason) => {
                    override_skipped = true;
                    self.counters.override_skips = self.counters.override_skips.saturating_add(1);
                    if self.override_skip_log_lines < MAX_TARGET_MISS_LOG_LINES {
                        self.override_skip_log_lines += 1;
                        emit_bridge_log(
                            LogLevel::Warning,
                            &format!(
                                "BRIDGE override-skipped program={} pack={pack_id} reason={reason}",
                                snapshot.baseline_id
                            ),
                        );
                    }
                }
            }
        }
        let was_new = !self.catalogue.contains(&snapshot.baseline);
        let observed = self.catalogue.observe(&snapshot, present, is_shadow);
        if observed
            && let Some(entry) = self.catalogue.entry_mut(&snapshot.baseline)
            && let Some((pack_id, _bytes, target, mode, _generation, _sha)) = &selected
        {
            entry.override_status = Some(OverrideStatus {
                pack_id: pack_id.clone(),
                target_sha256: target.sha256.clone(),
                match_mode: mode.label(),
                kind: "hlsl",
                status: "active",
                error: None,
            });
        }
        let override_dwords = if let Some((_pack_id, bytes, target, mode, generation, _sha)) =
            &selected
        {
            match crate::shader_bytecode::bytes_to_dwords(bytes) {
                Some(dwords) => {
                    self.counters.overrides = self.counters.overrides.saturating_add(1);
                    emit_bridge_log(
                        LogLevel::Info,
                        &format!(
                            "BRIDGE override program={} pack={} match={} bytes={} generation={generation}",
                            snapshot.baseline_id,
                            active_info.as_ref().map_or("?", |(id, _, _)| id.as_str()),
                            mode.label(),
                            target.bytes
                        ),
                    );
                    Some(dwords)
                }
                None => {
                    self.record_error("override bytecode is not DWORD-aligned");
                    None
                }
            }
        } else {
            None
        };
        if override_dwords.is_none()
            && !override_skipped
            && let Some((pack_id, compiled, _generation)) = &active_info
            && !compiled.targets.is_empty()
        {
            self.counters.target_misses = self.counters.target_misses.saturating_add(1);
            if self.target_miss_log_lines < MAX_TARGET_MISS_LOG_LINES {
                self.target_miss_log_lines += 1;
                emit_bridge_log(
                    LogLevel::Info,
                    &format!(
                        "BRIDGE target-miss pack={pack_id} observed={} input={} stage={} bytes={}",
                        snapshot.baseline_id,
                        snapshot.input_id,
                        stage.label(),
                        snapshot.baseline.bytes
                    ),
                );
            }
        }
        if was_new && self.program_log_lines < MAX_PROGRAM_LOG_LINES {
            self.program_log_lines += 1;
            emit_bridge_log(
                LogLevel::Info,
                &format!(
                    "BRIDGE program id={} stage={} bytes={} sha256={} input_id={} markers=[{}] roles=[{}]",
                    snapshot.baseline_id,
                    stage.label(),
                    snapshot.baseline.bytes,
                    snapshot.baseline.sha256_hex(),
                    snapshot.input_id,
                    snapshot.markers.join(","),
                    snapshot.roles.join(",")
                ),
            );
            if self.program_log_lines == MAX_PROGRAM_LOG_LINES {
                emit_bridge_log(
                    LogLevel::Info,
                    &format!("BRIDGE program-log-capped limit={MAX_PROGRAM_LOG_LINES}"),
                );
            }
        }
        self.counters.creations = self.counters.creations.saturating_add(1);
        let override_sha256 = selected.as_ref().map(|(_, _, _, _, _, sha)| sha.clone());
        let program = ProgramRef {
            key: snapshot.baseline,
            id: snapshot.baseline_id.clone(),
            input_key: snapshot.input,
            input_id: snapshot.input_id.clone(),
            baseline_bytes: Arc::clone(&snapshot.baseline_bytes),
            override_sha256,
        };
        SelectionOutcome {
            override_dwords,
            program: Some(program),
        }
    }

    /// Record one created handle from the C proxy and mark failed overrides.
    pub(crate) fn on_shader_created(
        &mut self,
        handle: usize,
        stage: Stage,
        origin: HandleOrigin,
        override_hr: i32,
        is_shadow: bool,
        program: Option<ProgramRef>,
    ) {
        if handle == 0 {
            return;
        }
        let override_failed = override_hr < 0;
        if override_failed && let Some(program_ref) = &program {
            self.failed.insert(program_ref.key);
            self.counters.create_fallbacks = self.counters.create_fallbacks.saturating_add(1);
            if let Some(entry) = self.catalogue.entry_mut(&program_ref.key)
                && let Some(status) = entry.override_status.as_mut()
            {
                status.status = "failed";
                status.error = Some(format!("d3d-rejected hr=0x{:08X}", override_hr as u32));
            }
            emit_bridge_log(
                LogLevel::Warning,
                &format!(
                    "BRIDGE create-fallback program={} stage={} origin={} hr=0x{:08X}",
                    program_ref.id,
                    stage.label(),
                    origin.label(),
                    override_hr as u32
                ),
            );
        }
        let program_id = program.as_ref().map(|program_ref| program_ref.id.clone());
        let bytecode_sha256 = program.as_ref().and_then(|program_ref| match origin {
            HandleOrigin::Override => program_ref.override_sha256.clone(),
            HandleOrigin::Baseline => Some(program_ref.key.sha256_hex()),
            HandleOrigin::Function => Some(program_ref.input_key.sha256_hex()),
        });
        let record = HandleRecord {
            handle,
            stage,
            program: program.as_ref().map(|program_ref| program_ref.key),
            program_id,
            origin,
            is_shadow,
            override_hr: override_failed.then_some(override_hr),
            bridge_owned: false,
            bytecode_sha256,
        };
        if !self.ledger.record(record, program.as_ref()) {
            self.warn_ledger_full_once();
        }
    }

    /// Emit the bounded `handle-ledger-full` warning once for the current saturation episode.
    ///
    /// The ledger keeps at most `MAX_HANDLES` handles and rejects additional retail or override
    /// creations; a launcher/startup burst can therefore reject thousands of handles in a row.
    /// Logging once per episode preserves the genuine saturation signal without emitting a WARN
    /// line per creation. A D3D9 `Reset` or a new device ends the episode and re-arms the
    /// warning, while the ledger itself is retained across `Reset`.
    fn warn_ledger_full_once(&mut self) {
        if self.ledger_full_warned {
            return;
        }
        self.ledger_full_warned = true;
        emit_bridge_log(LogLevel::Warning, "BRIDGE warning handle-ledger-full");
    }

    /// Clear the handle ledger when a new device is created; keep the active generation.
    ///
    /// Handles belong to the device that created them. A D3D9 `Reset` on the same device keeps
    /// shader objects alive (empirically the game does not call `Create*Shader` again after the
    /// startup Reset), so Reset does not clear this ledger; only a new device does.
    pub(crate) fn on_device_created(&mut self) {
        let cleared = self.ledger.len();
        self.ledger.clear();
        self.ledger_full_warned = false;
        emit_bridge_log(
            LogLevel::Info,
            &format!("BRIDGE device-created handles-cleared={cleared}"),
        );
    }

    /// Observe a `Reset` before the original call. Keep active/pending generations, the ledger and
    /// bridge-owned handles: D3D9 `Reset` preserves shader objects (only `D3DPOOL_DEFAULT`
    /// resources and device state are reset), and live evidence shows the game does not recreate
    /// shaders after its startup Reset. Clearing here left every tracked handle untracked before
    /// the first Present-boundary swap (`handles=0 aliases=0`). A new device clears the ledger in
    /// [`Self::on_device_created`]; a handle address reused by a new creation is detached by
    /// [`HandleLedger::record`].
    pub(crate) fn on_reset_before_with(&mut self, _ops: &mut dyn ShaderHandleOps) {
        // A new Reset boundary starts a new saturation episode for the bounded warning; the
        // ledger itself keeps the surviving shader handles.
        self.ledger_full_warned = false;
        emit_bridge_log(
            LogLevel::Info,
            &format!("BRIDGE reset retained handles={}", self.ledger.len()),
        );
    }

    /// Prepare a selection plan using fixed/test roots (resolves live roots internally).
    #[cfg(test)]
    pub(crate) fn prepare_select(
        &self,
        owner: Option<&str>,
        pack_id: Option<&str>,
    ) -> Result<SelectionPlan, String> {
        let roots = self
            .paths
            .as_ref()
            .map(BridgePaths::live_mod_roots)
            .unwrap_or_default();
        self.prepare_select_with_roots(owner, pack_id, &roots)
    }

    /// Prepare a selection plan under the lock using previously resolved live mod roots.
    pub(crate) fn prepare_select_with_roots(
        &self,
        owner: Option<&str>,
        pack_id: Option<&str>,
        live_mod_roots: &[(String, PathBuf)],
    ) -> Result<SelectionPlan, String> {
        let Some(paths) = self.paths.as_ref() else {
            return Err("renderer bridge is not bootstrapped".into());
        };
        let Some(pack_id) = pack_id else {
            if let (Some(owner), Some(active)) = (owner, self.active.as_ref())
                && active.owner.as_deref() != Some(owner)
            {
                return Err(format!(
                    "pack '{}' is not owned by mod '{owner}'",
                    active.id
                ));
            }
            return Ok(SelectionPlan::Clear);
        };
        let Some(record) = self.packs.get(pack_id) else {
            return Err(format!("unknown shader pack '{pack_id}'"));
        };
        if let Some(owner) = owner
            && record.owner.as_deref() != Some(owner)
        {
            return Err(format!("pack '{pack_id}' is not owned by mod '{owner}'"));
        }
        if !pack_root_authorized(record.owner.as_deref(), &record.root, live_mod_roots) {
            return Err(format!(
                "pack '{pack_id}' is not authorized: owning mod is not enabled with renderer.shader"
            ));
        }
        match &record.state {
            PackState::Loaded(pack) => Ok(SelectionPlan::Select {
                pack: Arc::clone(pack),
                paths: paths.clone(),
            }),
            PackState::Rejected { reason } => {
                Err(format!("pack '{pack_id}' was rejected: {reason}"))
            }
        }
    }

    /// Prepare a reload plan using fixed/test roots (resolves live roots internally).
    #[cfg(test)]
    pub(crate) fn prepare_reload(&self, owner: Option<&str>) -> Result<SelectionPlan, String> {
        let roots = self
            .paths
            .as_ref()
            .map(BridgePaths::live_mod_roots)
            .unwrap_or_default();
        self.prepare_reload_with_roots(owner, &roots)
    }

    /// Prepare a reload plan under the lock using previously resolved live mod roots.
    pub(crate) fn prepare_reload_with_roots(
        &self,
        owner: Option<&str>,
        live_mod_roots: &[(String, PathBuf)],
    ) -> Result<SelectionPlan, String> {
        let Some(paths) = self.paths.as_ref() else {
            return Err("renderer bridge is not bootstrapped".into());
        };
        let Some(active) = self.active.as_ref() else {
            return Err("no active shader pack to reload".into());
        };
        if let Some(owner) = owner
            && active.owner.as_deref() != Some(owner)
        {
            return Err(format!(
                "pack '{}' is not owned by mod '{owner}'",
                active.id
            ));
        }
        if !pack_root_authorized(active.owner.as_deref(), &active.root, live_mod_roots) {
            return Err(format!(
                "pack '{}' is not authorized: owning mod is not enabled with renderer.shader",
                active.id
            ));
        }
        Ok(SelectionPlan::Reload {
            id: active.id.clone(),
            owner: active.owner.clone(),
            root: active.root.clone(),
            paths: paths.clone(),
            build: self.build.clone(),
        })
    }

    /// Prepare a refresh plan (rediscover packs and invalidate/recompile the active pack).
    pub(crate) fn prepare_refresh(&self, owner: Option<&str>) -> Result<SelectionPlan, String> {
        let Some(paths) = self.paths.as_ref() else {
            return Err("renderer bridge is not bootstrapped".into());
        };
        if let (Some(owner), Some(active)) = (owner, self.active.as_ref())
            && active.owner.as_deref() != Some(owner)
        {
            return Err(format!(
                "pack '{}' is not owned by mod '{owner}'",
                active.id
            ));
        }
        Ok(SelectionPlan::Refresh {
            active: self
                .active
                .as_ref()
                .map(|active| (active.id.clone(), active.owner.clone(), active.root.clone())),
            paths: paths.clone(),
            build: self.build.clone(),
        })
    }

    /// Active pack id, if any.
    pub(crate) fn active_id(&self) -> Option<&str> {
        self.active.as_ref().map(|active| active.id.as_str())
    }

    /// Active pack id and source root, if any.
    pub(crate) fn active_identity(&self) -> Option<(String, PathBuf)> {
        self.active
            .as_ref()
            .map(|active| (active.id.clone(), active.root.clone()))
    }

    /// Whether the live mod roots differ from the last discovered roots.
    pub(crate) fn mod_roots_changed(&self, live: &[(String, PathBuf)]) -> bool {
        self.paths
            .as_ref()
            .is_some_and(|paths| paths.mod_roots != live)
    }
}
