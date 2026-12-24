#![forbid(unsafe_code)]

//! Bounded render-thread shader-handle ledger and per-program history.
//!
//! Phase C extends the A+B handle map with per-program tracking: the current handle, every
//! historical handle (for old-to-new aliases), the retained baseline bytecode needed to recreate a
//! baseline handle on Clear/rollback, and the actual bytecode digest of the current handle so an
//! unchanged generation does not churn handles. The ledger never releases COM handles directly;
//! D3D9 `Reset` preserves shader objects, so the ledger (including `bridge_owned` handles) stays
//! intact across Reset and is cleared only when a new device is created.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::{Value, json};

use super::program::{ProgramKey, ProgramRef, Stage};
use super::{MAX_HANDLES, MAX_RETAINED_BASELINE_BYTES};

/// Origin of a created shader handle reported by the C proxy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HandleOrigin {
    /// Original/retail (or mount-patched) bytecode from the game.
    Function,
    /// Built-in transformed baseline bytecode.
    Baseline,
    /// Bridge override bytecode.
    Override,
}

impl HandleOrigin {
    /// Decode the C origin word (`0` function, `1` baseline, `2` override).
    pub(crate) const fn from_c_code(code: u32) -> Option<Self> {
        match code {
            0 => Some(Self::Function),
            1 => Some(Self::Baseline),
            2 => Some(Self::Override),
            _ => None,
        }
    }

    /// Stable diagnostic label.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Function => "function",
            Self::Baseline => "baseline",
            Self::Override => "override",
        }
    }
}

/// Actual bytecode currently represented by one tracked program's current handle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CurrentKind {
    /// Original/function stream (baseline may differ if a built-in transform changed it).
    Function,
    /// Built-in baseline stream.
    Baseline,
    /// Bridge override stream; digest is absent only when the creation decision did not carry one.
    Override {
        /// SHA-256 of the compiled override bytecode when known.
        sha256: Option<String>,
    },
}

/// One recorded shader handle.
#[derive(Debug, Clone)]
pub(crate) struct HandleRecord {
    /// Opaque COM handle value (never dereferenced on the Rust side).
    pub(crate) handle: usize,
    /// Shader stage.
    pub(crate) stage: Stage,
    /// Baseline program key when known.
    pub(crate) program: Option<ProgramKey>,
    /// Baseline program display id when known.
    pub(crate) program_id: Option<String>,
    /// Which bytecode the handle was created from.
    pub(crate) origin: HandleOrigin,
    /// Whether the handle was created from the shadow-frustum VS input.
    pub(crate) is_shadow: bool,
    /// Override-create HRESULT when a bridge override was attempted and failed; `None` otherwise.
    pub(crate) override_hr: Option<i32>,
    /// Whether the bridge created this handle for a live swap (and must release it on Reset).
    pub(crate) bridge_owned: bool,
    /// SHA-256 of the handle's actual bytecode when known (compiled override for `Override`,
    /// baseline digest for `Baseline`, input digest for `Function`).
    pub(crate) bytecode_sha256: Option<String>,
}

impl HandleRecord {
    /// Project one handle into the status snapshot (no raw pointer values).
    pub(crate) fn to_json(&self) -> Value {
        json!({
            "stage": self.stage.label(),
            "programId": self.program_id,
            "origin": self.origin.label(),
            "isShadow": self.is_shadow,
            "overrideHr": self.override_hr,
            "bridgeOwned": self.bridge_owned,
        })
    }
}

/// One observed program with at least one recorded handle and its handle/alias history.
#[derive(Debug, Clone)]
pub(crate) struct TrackedProgram {
    /// Baseline identity.
    pub(crate) key: ProgramKey,
    /// Shader stage.
    pub(crate) stage: Stage,
    /// Baseline display id.
    pub(crate) baseline_id: String,
    /// Input identity used for `match = "input"` targets.
    pub(crate) input_key: ProgramKey,
    /// Input display id.
    pub(crate) input_id: String,
    /// Retained baseline bytes, absent only when the retention budget was exhausted.
    pub(crate) baseline_bytes: Option<Arc<[u8]>>,
    /// Whether the program is the shadow-frustum VS.
    pub(crate) is_shadow: bool,
    /// Every created handle for this program in chronological order.
    pub(crate) handles: Vec<usize>,
    /// The most recently created handle (current game-visible target).
    pub(crate) current: usize,
}

/// Bounded map of created shader handles and per-program histories.
#[derive(Debug, Default)]
pub(crate) struct HandleLedger {
    entries: BTreeMap<usize, HandleRecord>,
    programs: BTreeMap<ProgramKey, TrackedProgram>,
    retained_baseline_bytes: usize,
}

impl HandleLedger {
    /// Create an empty ledger.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Whether the current handle of `tracked` needs a baseline replacement on Clear.
    fn current_needs_clear(&self, tracked: &TrackedProgram) -> bool {
        self.entries.get(&tracked.current).is_none_or(|record| {
            Self::origin_needs_clear(record.origin, tracked.key, tracked.input_key)
        })
    }

    /// Whether a handle with `origin` needs a baseline replacement on Clear for one program.
    fn origin_needs_clear(origin: HandleOrigin, key: ProgramKey, input_key: ProgramKey) -> bool {
        match origin {
            HandleOrigin::Override => true,
            HandleOrigin::Baseline => false,
            // A function-fallback handle can differ from the transformed baseline.
            HandleOrigin::Function => key != input_key,
        }
    }

    /// Number of tracked programs whose current handle would need a new baseline handle on Clear.
    fn clear_handles_needed(&self) -> usize {
        self.programs
            .values()
            .filter(|tracked| self.current_needs_clear(tracked))
            .count()
    }

    /// Whether a new handle may be admitted without exhausting the reserved Clear headroom.
    fn fits_with_clear_headroom(&self, entries_after: usize, needs_after: usize) -> bool {
        entries_after <= MAX_HANDLES && entries_after.saturating_add(needs_after) <= MAX_HANDLES
    }

    /// Remove `handle` from every tracked program because its address was reused.
    ///
    /// A promoted historical handle becomes current; a program that loses its last handle is
    /// dropped and its retained baseline bytes are released. When `keep_key` names the program
    /// being recorded, that program is left transiently current-less (`current == 0`) so the same
    /// record call can repopulate it without losing its retained baseline.
    fn detach_handle(&mut self, handle: usize, keep_key: Option<ProgramKey>) {
        let mut dropped: Vec<ProgramKey> = Vec::new();
        for (key, tracked) in self.programs.iter_mut() {
            let position = tracked
                .handles
                .iter()
                .position(|&tracked_handle| tracked_handle == handle);
            if position.is_none() && tracked.current != handle {
                continue;
            }
            if let Some(position) = position {
                tracked.handles.remove(position);
            }
            if tracked.current == handle {
                if let Some(&promoted) = tracked.handles.last() {
                    tracked.current = promoted;
                } else if keep_key == Some(*key) {
                    tracked.current = 0;
                } else {
                    dropped.push(*key);
                }
            }
        }
        for key in dropped {
            self.drop_program(&key);
        }
    }

    /// Remove one tracked program and release its retained baseline bytes.
    fn drop_program(&mut self, key: &ProgramKey) {
        if let Some(tracked) = self.programs.remove(key) {
            self.retained_baseline_bytes = self.retained_baseline_bytes.saturating_sub(
                tracked
                    .baseline_bytes
                    .as_ref()
                    .map_or(0, |bytes| bytes.len()),
            );
        }
    }

    /// Drop a transient current-less target program left by a failed record after address reuse.
    fn cleanup_transient(&mut self, key: Option<ProgramKey>) {
        if let Some(key) = key
            && self
                .programs
                .get(&key)
                .is_some_and(|tracked| tracked.handles.is_empty() && tracked.current == 0)
        {
            self.drop_program(&key);
        }
    }

    /// Number of Clear replacements projected after recording `record` for `key`.
    fn projected_needs_clear(
        &self,
        key: Option<ProgramKey>,
        record: &HandleRecord,
        program: Option<&ProgramRef>,
    ) -> usize {
        let mut needs = 0usize;
        for (tracked_key, tracked) in &self.programs {
            if key == Some(*tracked_key) {
                needs += usize::from(Self::origin_needs_clear(
                    record.origin,
                    *tracked_key,
                    tracked.input_key,
                ));
            } else {
                needs += usize::from(self.current_needs_clear(tracked));
            }
        }
        if let (Some(key), Some(program)) = (key, program)
            && !self.programs.contains_key(&key)
        {
            needs += usize::from(Self::origin_needs_clear(
                record.origin,
                key,
                program.input_key,
            ));
        }
        needs
    }

    /// Whether a creation-time override for `key` can be tracked, aliased and later cleared.
    ///
    /// Creation-time overrides are applied only when the handle fits the ledger and its Clear
    /// baseline fits the retention budget. Otherwise the caller must keep retail rather than
    /// create an untracked override handle.
    pub(crate) fn can_apply_override(
        &self,
        key: &ProgramKey,
        baseline_len: usize,
    ) -> Result<(), &'static str> {
        if self.entries.len() >= MAX_HANDLES {
            return Err("ledger-full");
        }
        let needs_after = if let Some(tracked) = self.programs.get(key) {
            if tracked.baseline_bytes.is_none() {
                return Err("baseline-retention-exhausted");
            }
            let mut needs = 1usize;
            for (tracked_key, other) in &self.programs {
                if tracked_key != key {
                    needs += usize::from(self.current_needs_clear(other));
                }
            }
            needs
        } else {
            if self.retained_baseline_bytes.saturating_add(baseline_len)
                > MAX_RETAINED_BASELINE_BYTES
            {
                return Err("baseline-retention-exhausted");
            }
            self.clear_handles_needed().saturating_add(1)
        };
        if !self.fits_with_clear_headroom(self.entries.len().saturating_add(1), needs_after) {
            return Err("ledger-clear-headroom");
        }
        Ok(())
    }

    /// Record one created handle; returns `false` when the handle budget (including the Clear
    /// headroom reserved for programs that need baseline restoration) is full.
    ///
    /// A reused COM address is first detached from every tracked program (promoting a previous
    /// handle or dropping the program and releasing its retained baseline) so stale programs and
    /// cross-program aliases cannot survive address reuse. When `program` is supplied the handle
    /// joins that program's history and may retain the baseline bytes for a later swap within
    /// [`MAX_RETAINED_BASELINE_BYTES`].
    pub(crate) fn record(
        &mut self,
        mut record: HandleRecord,
        program: Option<&ProgramRef>,
    ) -> bool {
        if record.handle == 0 {
            return false;
        }
        if record.program.is_none() {
            record.program = program.map(|program| program.key);
        }
        if record.program_id.is_none() {
            record.program_id = program.map(|program| program.id.clone());
        }
        let key = record.program;
        let handle = record.handle;
        // Address reuse: forget the old owner(s) before admitting the new record. Even a rejected
        // new record must not leave the reused address mapped to a stale program.
        self.entries.remove(&handle);
        self.detach_handle(handle, key);
        let entries_after = self.entries.len().saturating_add(1);
        let needs_after = self.projected_needs_clear(key, &record, program);
        if !self.fits_with_clear_headroom(entries_after, needs_after) {
            self.cleanup_transient(key);
            return false;
        }
        self.entries.insert(handle, record.clone());
        if let Some(key) = key {
            if let Some(tracked) = self.programs.get_mut(&key) {
                tracked.is_shadow |= record.is_shadow;
                if !tracked.handles.contains(&handle) {
                    tracked.handles.push(handle);
                }
                tracked.current = handle;
            } else if let Some(program) = program {
                let baseline_bytes = if self
                    .retained_baseline_bytes
                    .saturating_add(program.baseline_bytes.len())
                    <= MAX_RETAINED_BASELINE_BYTES
                {
                    self.retained_baseline_bytes += program.baseline_bytes.len();
                    Some(Arc::clone(&program.baseline_bytes))
                } else {
                    None
                };
                self.programs.insert(
                    key,
                    TrackedProgram {
                        key,
                        stage: record.stage,
                        baseline_id: program.id.clone(),
                        input_key: program.input_key,
                        input_id: program.input_id.clone(),
                        baseline_bytes,
                        is_shadow: record.is_shadow,
                        handles: vec![handle],
                        current: handle,
                    },
                );
            }
        }
        true
    }

    /// Record a bridge-owned handle created by a live swap for an already tracked program.
    pub(crate) fn record_bridge_owned(
        &mut self,
        key: ProgramKey,
        handle: usize,
        origin: HandleOrigin,
        bytecode_sha256: String,
    ) -> bool {
        let Some(tracked) = self.programs.get(&key).cloned() else {
            return false;
        };
        let record = HandleRecord {
            handle,
            stage: tracked.stage,
            program: Some(key),
            program_id: Some(tracked.baseline_id),
            origin,
            is_shadow: tracked.is_shadow,
            override_hr: None,
            bridge_owned: true,
            bytecode_sha256: Some(bytecode_sha256),
        };
        self.record(record, None)
    }

    /// Current bytecode kind of `key`'s latest handle.
    pub(crate) fn current_kind(&self, key: &ProgramKey) -> Option<CurrentKind> {
        let tracked = self.programs.get(key)?;
        let record = self.entries.get(&tracked.current)?;
        Some(match record.origin {
            HandleOrigin::Function => CurrentKind::Function,
            HandleOrigin::Baseline => CurrentKind::Baseline,
            HandleOrigin::Override => CurrentKind::Override {
                sha256: record.bytecode_sha256.clone(),
            },
        })
    }

    /// Whether `key`'s current handle is an override with exactly `sha256`.
    pub(crate) fn current_is_override(&self, key: &ProgramKey, sha256: &str) -> bool {
        let Some(tracked) = self.programs.get(key) else {
            return false;
        };
        self.entries.get(&tracked.current).is_some_and(|record| {
            record.origin == HandleOrigin::Override
                && record.bytecode_sha256.as_deref() == Some(sha256)
        })
    }

    /// Look up one tracked program.
    #[cfg(test)]
    pub(crate) fn tracked(&self, key: &ProgramKey) -> Option<&TrackedProgram> {
        self.programs.get(key)
    }

    /// Iterate tracked programs in deterministic key order.
    pub(crate) fn tracked_programs(&self) -> impl Iterator<Item = &TrackedProgram> {
        self.programs.values()
    }

    /// Drop every handle and tracked program (called on a new device); the active generation is kept.
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.programs.clear();
        self.retained_baseline_bytes = 0;
    }

    /// Number of tracked handles.
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    /// Number of tracked programs with at least one handle.
    pub(crate) fn tracked_count(&self) -> usize {
        self.programs.len()
    }

    /// Retained baseline byte budget currently in use.
    #[cfg(test)]
    pub(crate) fn retained_baseline_bytes(&self) -> usize {
        self.retained_baseline_bytes
    }

    /// Bounded JSON view of tracked handles (no raw COM pointer values).
    pub(crate) fn to_json(&self) -> Value {
        let items: Vec<Value> = self
            .entries
            .values()
            .take(64)
            .map(HandleRecord::to_json)
            .collect();
        json!({
            "count": self.entries.len(),
            "trackedPrograms": self.programs.len(),
            "retainedBaselineBytes": self.retained_baseline_bytes,
            "handles": items,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::renderer_bridge::program::ProgramSnapshot;

    fn program_ref(baseline: &[u8]) -> ProgramRef {
        let snapshot = ProgramSnapshot::observe(Stage::Ps, baseline, baseline);
        ProgramRef {
            key: snapshot.baseline,
            id: snapshot.baseline_id,
            input_key: snapshot.input,
            input_id: snapshot.input_id,
            baseline_bytes: snapshot.baseline_bytes,
            override_sha256: None,
        }
    }

    fn record(handle: usize, origin: HandleOrigin, bridge_owned: bool) -> HandleRecord {
        HandleRecord {
            handle,
            stage: Stage::Ps,
            program: None,
            program_id: None,
            origin,
            is_shadow: false,
            override_hr: None,
            bridge_owned,
            bytecode_sha256: Some(format!("{handle:064x}")),
        }
    }

    #[test]
    fn ledger_is_bounded_and_clears() {
        let mut ledger = HandleLedger::new();
        for index in 1..=(MAX_HANDLES + 8) {
            let inserted = ledger.record(record(index, HandleOrigin::Override, false), None);
            assert_eq!(inserted, index <= MAX_HANDLES);
        }
        assert_eq!(ledger.len(), MAX_HANDLES);
        assert!(ledger.to_json()["handles"].as_array().unwrap().len() <= 64);
        ledger.clear();
        assert_eq!(ledger.len(), 0);
        assert_eq!(ledger.retained_baseline_bytes(), 0);
    }

    #[test]
    fn origin_codes_are_pinned() {
        assert_eq!(HandleOrigin::from_c_code(0), Some(HandleOrigin::Function));
        assert_eq!(HandleOrigin::from_c_code(1), Some(HandleOrigin::Baseline));
        assert_eq!(HandleOrigin::from_c_code(2), Some(HandleOrigin::Override));
        assert_eq!(HandleOrigin::from_c_code(3), None);
    }

    #[test]
    fn program_history_tracks_current_handle() {
        let bytes = [0xFF, 0xFF, 0x03, 0x00, 0xFF, 0xFF, 0x00, 0x00];
        let program = program_ref(&bytes);
        let mut ledger = HandleLedger::new();
        let mut first = record(0x10, HandleOrigin::Baseline, false);
        first.stage = Stage::Ps;
        assert!(ledger.record(first, Some(&program)));
        assert_eq!(ledger.tracked_count(), 1);
        assert_eq!(
            ledger.current_kind(&program.key),
            Some(CurrentKind::Baseline)
        );
        assert!(ledger.record_bridge_owned(program.key, 0x20, HandleOrigin::Override, "aa".into()));
        let tracked = ledger.tracked(&program.key).unwrap();
        assert_eq!(tracked.handles, vec![0x10, 0x20]);
        assert_eq!(tracked.current, 0x20);
        assert_eq!(
            ledger.current_kind(&program.key),
            Some(CurrentKind::Override {
                sha256: Some("aa".into())
            })
        );
        assert_eq!(ledger.retained_baseline_bytes(), bytes.len());
    }
}
