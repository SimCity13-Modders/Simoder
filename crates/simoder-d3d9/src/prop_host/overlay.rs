#![forbid(unsafe_code)]

//! Synthesizes the in-memory `0x00B1B104` PROP DBPF overlay from the active `PatchRegistry`
//! snapshot and vanilla `PropertyFile` definitions, cached by `(generation, base fingerprint)`.

use simoder_core::{Digest, Sha256, Tgi, tgi_key};
use simoder_formats::PropApplyStatus;
use simoder_mods::{ActiveRawResource, PACKAGE_INFO_GROUP_ID, PROP_TYPE_ID, RawResourceOperation};

use super::{GlobalPropHost, effective_file_locked, load_flattened_locked, now_unix_ms};

/// Owner label attached to synthesized PROP overlay resources.
const PROP_OVERLAY_OWNER: &str = "simoder.prop-host";

/// Last synthesized overlay resource list keyed by registry generation and base fingerprint.
#[derive(Debug, Clone)]
pub(super) struct OverlayCacheEntry {
    /// Patch registry generation used for synthesis.
    pub generation: u64,
    /// Base-root/synthetic fingerprint used for synthesis.
    pub fingerprint: u64,
    /// Synthesized `(target, ActiveRawResource)` pairs.
    pub resources: Vec<(Tgi, ActiveRawResource)>,
}

impl GlobalPropHost {
    /// Synthesize every active `0x00B1B104` PROP target into an in-memory raw-resource overlay.
    ///
    /// Returns `(registry_generation, resources)` ordered by canonical target TGI. Repeated calls
    /// for the same `(generation, base_root_fingerprint)` return the cached clone in O(1), keeping
    /// `sync_raw_resources_on_game_thread()` cheap on every UI tick. Individual synthesis failures
    /// record [`PropApplyStatus::LiveFailed`] for that target and never abort unrelated targets.
    pub fn build_patched_prop_raw_resources(&self) -> (u64, Vec<(Tgi, ActiveRawResource)>) {
        let snapshot = self.patch_registry.current();
        let generation = snapshot.generation();
        let mut state = self.state.lock();
        let fingerprint = state.base_root_fingerprint;
        if let Some(cache) = &state.overlay_cache
            && cache.generation == generation
            && cache.fingerprint == fingerprint
        {
            return (generation, cache.resources.clone());
        }

        let observed_at_unix_ms = now_unix_ms();
        let mut resources = Vec::new();
        let mut failures = Vec::new();
        for target in snapshot.active_targets() {
            if target.type_id != PROP_TYPE_ID || target.group == PACKAGE_INFO_GROUP_ID {
                continue;
            }
            if snapshot.find(target).is_none() {
                continue;
            }
            let vanilla = load_flattened_locked(&mut state, target);
            let synthesized = (|| -> Result<ActiveRawResource, String> {
                let patched = effective_file_locked(&snapshot, target, vanilla)?
                    .ok_or_else(|| format!("PROP overlay has no source file for {target}"))?;
                patched
                    .validate_declared_strides()
                    .map_err(|error| error.to_string())?;
                let bytes = patched
                    .encode_canonical()
                    .map_err(|error| error.to_string())?;
                let sha256 = simoder_core::hex::encode(Sha256::digest(&bytes));
                Ok(ActiveRawResource {
                    owner: PROP_OVERLAY_OWNER.to_string(),
                    id: canonical_prop_resource_id(target),
                    operation: RawResourceOperation::Replace,
                    sha256,
                    bytes,
                })
            })();
            match synthesized {
                Ok(resource) => {
                    resources.push((target, resource));
                    let key = tgi_key(target);
                    let needs_pending = state.target_status.get(&key).is_none_or(|status| {
                        status.generation != generation
                            || status.status == PropApplyStatus::LiveFailed
                    });
                    if needs_pending {
                        state.target_status.insert(
                            key,
                            super::TargetLiveStatus {
                                generation,
                                status: PropApplyStatus::LivePending,
                                dispatched_generation: None,
                                observed_at_unix_ms,
                            },
                        );
                    }
                }
                Err(error) => {
                    state.target_status.insert(
                        tgi_key(target),
                        super::TargetLiveStatus {
                            generation,
                            status: PropApplyStatus::LiveFailed,
                            dispatched_generation: None,
                            observed_at_unix_ms,
                        },
                    );
                    failures.push(format!("{target}: {error}"));
                }
            }
        }
        state.overlay_cache = Some(OverlayCacheEntry {
            generation,
            fingerprint,
            resources: resources.clone(),
        });
        drop(state);
        for failure in failures {
            log_prop_failure(&failure);
        }
        (generation, resources)
    }
}

/// Format the canonical uppercase `TYPE:GROUP:16-HEX-INSTANCE` DBPF resource identifier.
pub(super) fn canonical_prop_resource_id(target: Tgi) -> String {
    format!(
        "{:08X}:{:08X}:{:016X}",
        target.type_id, target.group, target.instance
    )
}

/// Log one PROP overlay synthesis failure when the Windows loader logger is available.
fn log_prop_failure(message: &str) {
    #[cfg(all(windows, not(test)))]
    crate::win32_loader::emit_log(
        simoder_core::LogLevel::Warning,
        simoder_core::LogSourceType::Loader,
        "simoder.props",
        &format!("PROP overlay synthesis failed: {message}"),
    );
    #[cfg(any(not(windows), test))]
    let _ = message;
}
