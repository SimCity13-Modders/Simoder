#![forbid(unsafe_code)]

//! Compilation/generation planning and off-lock execution for the renderer bridge.
//!
//! A plan captures only the data needed by an off-lock job; [`execute_plan`] performs pack reads,
//! discovery, cache I/O and HLSL compilation without holding the bridge core lock. The resulting
//! [`ExecutedPlan`] is staged by the core and applied at the next Present boundary.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};
use simoder_core::LogLevel;

use super::super::cache::ShaderCache;
use super::super::emit_bridge_log;
use super::super::hlsl::HlslCompiler;
use super::super::manifest::{BuildPin, OverrideManifest, TargetManifest};
use super::super::pack::{LoadedPack, PackRecord, PackState, discover_packs, load_pack};
use super::super::program::{
    MatchMode, ProgramKey, ProgramSnapshot, Stage, sha256_hex, validate_program_bytes,
};
use super::authorization::{BridgePaths, pack_root_authorized};
use super::core::BridgeCore;

/// Key of one compiled pack target.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct MatchKey {
    stage: Stage,
    mode: MatchMode,
    sha256: String,
    bytes: u32,
}

/// One compiled override target in an immutable generation.
#[derive(Debug, Clone)]
pub(crate) struct CompiledTarget {
    /// Validated target manifest.
    pub(crate) target: TargetManifest,
    /// Validated SM3 bytecode ready for `Create*Shader`.
    pub(crate) bytecode: Vec<u8>,
    /// SHA-256 of the compiled override bytecode (not the target baseline digest).
    pub(crate) bytecode_sha256: String,
}

/// Immutable compiled generation for one selected pack.
#[derive(Debug, Clone, Default)]
pub(crate) struct Generation {
    /// Monotonic generation number assigned at commit.
    pub(crate) number: u64,
    /// Compiled targets.
    pub(crate) targets: Vec<CompiledTarget>,
    lookup: BTreeMap<MatchKey, usize>,
}

impl Generation {
    /// Find the matching target for an observed creation (baseline first, then input).
    pub(super) fn find(&self, snapshot: &ProgramSnapshot) -> Option<(&CompiledTarget, MatchMode)> {
        self.find_identity(
            snapshot.stage,
            snapshot.baseline,
            snapshot.input,
            &snapshot.baseline_id,
            &snapshot.input_id,
        )
    }

    /// Find the matching target for one tracked identity (used by live swap planning).
    pub(crate) fn find_identity(
        &self,
        stage: Stage,
        baseline: ProgramKey,
        input: ProgramKey,
        baseline_id: &str,
        input_id: &str,
    ) -> Option<(&CompiledTarget, MatchMode)> {
        for mode in [MatchMode::Baseline, MatchMode::Input] {
            let (key, observed_id) = match mode {
                MatchMode::Baseline => (baseline, baseline_id),
                MatchMode::Input => (input, input_id),
            };
            let lookup_key = MatchKey {
                stage,
                mode,
                sha256: key.sha256_hex(),
                bytes: key.bytes,
            };
            if let Some(&index) = self.lookup.get(&lookup_key) {
                let target = &self.targets[index];
                if target
                    .target
                    .id
                    .as_deref()
                    .is_none_or(|id| id == observed_id)
                {
                    return Some((target, mode));
                }
            }
        }
        None
    }
}

/// Selection plan built under the core lock and executed outside it.
#[derive(Debug, Clone)]
pub(crate) enum SelectionPlan {
    /// Clear the active pack (retail for new creations).
    Clear,
    /// Compile and activate an already-loaded pack.
    Select {
        pack: Arc<LoadedPack>,
        paths: BridgePaths,
    },
    /// Re-read and recompile the active pack from disk.
    Reload {
        id: String,
        owner: Option<String>,
        root: PathBuf,
        paths: BridgePaths,
        build: BuildPin,
    },
    /// Rediscover packs and rebuild the active pack (cache invalidated).
    Refresh {
        active: Option<(String, Option<String>, PathBuf)>,
        paths: BridgePaths,
        build: BuildPin,
    },
}

/// Result of executing a selection plan outside the core lock.
#[derive(Debug)]
pub(crate) enum ExecutedPlan {
    /// Clear the active pack.
    Clear,
    /// Activate a compiled pack (optionally replacing the discovered pack table and roots).
    Active {
        action: &'static str,
        pack: Arc<LoadedPack>,
        generation: Generation,
        packs: Option<Vec<PackRecord>>,
        mod_roots: Option<Vec<(String, PathBuf)>>,
    },
    /// Refresh completed without an active pack, or the active pack disappeared.
    PacksOnly {
        action: &'static str,
        packs: Vec<PackRecord>,
        clear_active: bool,
        mod_roots: Option<Vec<(String, PathBuf)>>,
    },
}

/// Snapshot needed to load, compile and validate one pack outside the core lock.
#[derive(Debug, Clone)]
pub(crate) struct ValidateJob {
    /// Requested pack id.
    pub(crate) pack_id: String,
    /// Pack root captured under the lock.
    pub(crate) root: PathBuf,
    /// Owning mod id, if mod-owned.
    pub(crate) owner: Option<String>,
    /// Paths/cache bundle.
    pub(crate) paths: BridgePaths,
    /// Build pin for manifest validation.
    pub(crate) build: BuildPin,
}

impl BridgeCore {
    /// Prepare a validation job under the lock; resolves live authorization itself for test
    /// callers. Production entry points resolve roots outside the lock and call
    /// [`Self::prepare_validate_with_roots`].
    #[cfg(test)]
    pub(crate) fn prepare_validate(&self, pack_id: &str) -> Result<ValidateJob, String> {
        let roots = self
            .paths
            .as_ref()
            .map(BridgePaths::live_mod_roots)
            .unwrap_or_default();
        self.prepare_validate_with_roots(pack_id, &roots)
    }

    /// Prepare a validation job under the lock using previously resolved live mod roots.
    pub(crate) fn prepare_validate_with_roots(
        &self,
        pack_id: &str,
        live_mod_roots: &[(String, PathBuf)],
    ) -> Result<ValidateJob, String> {
        let Some(record) = self.packs.get(pack_id) else {
            return Err(format!("unknown shader pack '{pack_id}'"));
        };
        if !pack_root_authorized(record.owner.as_deref(), &record.root, live_mod_roots) {
            return Err(format!(
                "pack '{pack_id}' is not authorized: owning mod is not enabled with renderer.shader"
            ));
        }
        let Some(paths) = self.paths.clone() else {
            return Err("renderer bridge is not bootstrapped".into());
        };
        Ok(ValidateJob {
            pack_id: pack_id.to_string(),
            root: record.root.clone(),
            owner: record.owner.clone(),
            paths,
            build: self.build.clone(),
        })
    }

    /// Record a validation outcome/error under the lock and return the report on success.
    pub(crate) fn commit_validate(
        &mut self,
        job: &ValidateJob,
        outcome: Result<Value, String>,
    ) -> Result<Value, String> {
        match outcome {
            Ok(report) => Ok(report),
            Err(error) => {
                self.record_error(&format!("validate-failed pack={}: {error}", job.pack_id));
                Err(error)
            }
        }
    }

    /// Test helper: validate one pack with an injected compiler without the global lock.
    #[cfg(test)]
    pub(crate) fn validate_json(
        &mut self,
        pack_id: &str,
        compiler: &dyn HlslCompiler,
    ) -> Result<Value, String> {
        let job = self.prepare_validate(pack_id)?;
        let outcome = run_validate(&job, compiler);
        self.commit_validate(&job, outcome)
    }
}

/// Load, compile and format a validation report without holding the core lock.
pub(crate) fn run_validate(
    job: &ValidateJob,
    compiler: &dyn HlslCompiler,
) -> Result<Value, String> {
    let loaded = load_pack(&job.root, &job.pack_id, job.owner.as_deref(), &job.build)?;
    let generation = build_generation(&loaded, compiler, &job.paths.cache, false)?;
    let targets: Vec<Value> = generation
        .targets
        .iter()
        .map(|target| {
            json!({
                "stage": target.target.stage.label(),
                "match": target.target.match_mode.label(),
                "sha256": target.target.sha256,
                "bytes": target.target.bytes,
                "compiledBytes": target.bytecode.len(),
            })
        })
        .collect();
    Ok(json!({
        "ok": true,
        "pack": job.pack_id,
        "owner": job.owner,
        "manifestSha256": loaded.manifest_sha256,
        "overrides": targets.len(),
        "targets": targets,
    }))
}

/// Build one compiled generation from a loaded pack, using the cache unless `refresh` is set.
pub(crate) fn build_generation(
    pack: &LoadedPack,
    compiler: &dyn HlslCompiler,
    cache: &ShaderCache,
    refresh: bool,
) -> Result<Generation, String> {
    if refresh && let Err(error) = cache.invalidate_pack(&pack.id) {
        emit_bridge_log(
            LogLevel::Warning,
            &format!(
                "BRIDGE cache-invalidate-failed pack={} reason={error}",
                pack.id
            ),
        );
    }
    let mut targets = Vec::with_capacity(pack.manifest.overrides.len());
    let mut lookup = BTreeMap::new();
    for (index, entry) in pack.manifest.overrides.iter().enumerate() {
        let OverrideManifest { target, payload } = entry;
        let source = pack
            .payload_sources
            .get(index)
            .ok_or_else(|| format!("overrides[{index}] has no loaded source"))?;
        let fingerprint = cache.fingerprint(
            &pack.id,
            &payload.sha256,
            &payload.entry,
            target.stage,
            compiler.identity(),
        );
        let mut cached_hit = false;
        let mut bytecode = None;
        if !refresh {
            match cache.read(
                &pack.id,
                &fingerprint,
                target.stage,
                &payload.sha256,
                &payload.entry,
            ) {
                Ok(Some(bytes)) => {
                    cached_hit = true;
                    bytecode = Some(bytes);
                }
                Ok(None) => {}
                Err(error) => emit_bridge_log(
                    LogLevel::Warning,
                    &format!(
                        "BRIDGE cache-read-failed pack={} override={index}: {error}",
                        pack.id
                    ),
                ),
            }
        }
        let bytecode = match bytecode {
            Some(bytes) => bytes,
            None => {
                let compiled = compiler
                    .compile(source, &payload.entry, target.stage)
                    .map_err(|error| {
                        format!(
                            "overrides[{index}] ({}) compile failed: {error}",
                            payload.source
                        )
                    })?;
                validate_program_bytes(&compiled, target.stage).map_err(|error| {
                    format!(
                        "overrides[{index}] ({}) produced an invalid program: {error}",
                        payload.source
                    )
                })?;
                if let Err(error) = cache.write(
                    &pack.id,
                    &fingerprint,
                    target.stage,
                    &payload.sha256,
                    &payload.entry,
                    &compiled,
                ) {
                    emit_bridge_log(
                        LogLevel::Warning,
                        &format!(
                            "BRIDGE cache-write-failed pack={} override={index}: {error}",
                            pack.id
                        ),
                    );
                }
                compiled
            }
        };
        let key = MatchKey {
            stage: target.stage,
            mode: target.match_mode,
            sha256: target.sha256.clone(),
            bytes: target.bytes,
        };
        if lookup.insert(key, targets.len()).is_some() {
            return Err(format!(
                "overrides[{index}] duplicates an earlier target key"
            ));
        }
        let bytecode_sha256 = sha256_hex(&bytecode);
        targets.push(CompiledTarget {
            target: target.clone(),
            bytecode,
            bytecode_sha256,
        });
        emit_bridge_log(
            LogLevel::Debug,
            &format!(
                "BRIDGE compile pack={} override={index} stage={} match={} cached={} bytes={}",
                pack.id,
                target.stage.label(),
                target.match_mode.label(),
                cached_hit,
                targets.last().map_or(0, |target| target.bytecode.len())
            ),
        );
    }
    Ok(Generation {
        number: 0,
        targets,
        lookup,
    })
}

/// Execute a selection plan outside the core lock (file I/O + HLSL compilation).
pub(crate) fn execute_plan(
    plan: SelectionPlan,
    compiler: &dyn HlslCompiler,
) -> Result<ExecutedPlan, String> {
    match plan {
        SelectionPlan::Clear => Ok(ExecutedPlan::Clear),
        SelectionPlan::Select { pack, paths } => {
            let generation = build_generation(&pack, compiler, &paths.cache, false)?;
            Ok(ExecutedPlan::Active {
                action: "select",
                pack,
                generation,
                packs: None,
                mod_roots: None,
            })
        }
        SelectionPlan::Reload {
            id,
            owner,
            root,
            paths,
            build,
        } => {
            let loaded = load_pack(&root, &id, owner.as_deref(), &build)?;
            let generation = build_generation(&loaded, compiler, &paths.cache, false)?;
            Ok(ExecutedPlan::Active {
                action: "reload",
                pack: Arc::new(loaded),
                generation,
                packs: None,
                mod_roots: None,
            })
        }
        SelectionPlan::Refresh {
            active,
            paths,
            build,
        } => {
            // Resolve live mod authorization outside the core lock; refresh also updates roots.
            let live_roots = paths.live_mod_roots();
            let discovery = discover_packs(Some(&paths.standalone_root), &live_roots, &build);
            for warning in &discovery.warnings {
                emit_bridge_log(LogLevel::Warning, &format!("BRIDGE warning {warning}"));
            }
            let Some((active_id, active_owner, active_root)) = active else {
                return Ok(ExecutedPlan::PacksOnly {
                    action: "refresh",
                    packs: discovery.packs,
                    clear_active: false,
                    mod_roots: Some(live_roots),
                });
            };
            // Bind refresh to the active pack's owner and root; a same-id pack from another
            // root does not silently replace the active selection.
            let Some(record) = discovery.packs.iter().find(|record| {
                record.id == active_id && record.owner == active_owner && record.root == active_root
            }) else {
                return Ok(ExecutedPlan::PacksOnly {
                    action: "refresh",
                    packs: discovery.packs,
                    clear_active: true,
                    mod_roots: Some(live_roots),
                });
            };
            let loaded = match &record.state {
                PackState::Loaded(pack) => Arc::clone(pack),
                PackState::Rejected { reason } => {
                    return Err(format!(
                        "refresh rejected active pack '{active_id}': {reason}"
                    ));
                }
            };
            let generation = build_generation(&loaded, compiler, &paths.cache, true)?;
            Ok(ExecutedPlan::Active {
                action: "refresh",
                pack: loaded,
                generation,
                packs: Some(discovery.packs),
                mod_roots: Some(live_roots),
            })
        }
    }
}
