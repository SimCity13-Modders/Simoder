//! Always-on bounded observation of the compiled `0x0469A3F7` surface lane.
//!
//! [`SurfaceLaneReport`] is built on every in-memory raw-resource mount attempt, including mounts
//! that fail closed. This module keeps the most recent [`MAX_SURFACE_LANE_EVENTS`] attempts in a
//! process-local ring so diagnostics can read the lane status without a feature-gated probe build
//! or log scraping. The DTOs are the single structured source for the `surface-lane` host
//! observation; human display formatting stays separate.

use std::collections::VecDeque;

use parking_lot::Mutex;
use serde::Serialize;

use super::surface_targets::{
    SurfaceLaneOutcome, SurfaceLaneReport, SurfaceResourceKind, truncate,
};
use crate::region_engine::CityDimensionProfile;

/// Schema version of the `surface-lane` observation payload.
pub const SURFACE_LANE_OBSERVATION_SCHEMA_VERSION: u32 = 1;

/// Maximum number of recent compiled-surface lane mount attempts retained.
pub const MAX_SURFACE_LANE_EVENTS: usize = 8;

/// Active city dimension profile recorded with one mount attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceLaneProfile {
    /// Active city side in metres.
    pub side_meters: u32,
    /// Active layer variant token (`quality`, `balanced` or `minimal`).
    pub layer_variant: String,
    /// Declared/derived control-map render-target side in pixels from the active city profile.
    ///
    /// This is the profile's own layer side, not necessarily the session-published effective side
    /// the builder uses for substitution (the largest declared custom city side). In a mixed-size
    /// session the effective side can be larger; `renderScript.controlRtSide` records it when the
    /// text lane ran, while shader-library-only mounts report only this declared profile value.
    pub control_rt_side: u32,
    /// Eco map side in pixels.
    pub eco_side: u32,
}

impl SurfaceLaneProfile {
    /// Project the active profile into its stable observation shape.
    fn from_profile(profile: &CityDimensionProfile) -> Self {
        Self {
            side_meters: profile.side_meters(),
            layer_variant: profile.layer_variant().as_str().to_owned(),
            control_rt_side: profile.layer_resolutions().control_rt_side,
            eco_side: profile.eco_side(),
        }
    }
}

/// Structured RenderScript text-lane counters for one mount attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderScriptObservation {
    /// City side in metres the text lane used for world→UV rescaling.
    pub side_meters: u32,
    /// Layer variant token reported by the text lane.
    pub variant: String,
    /// Control-map render-target side in pixels.
    pub control_rt_side: u32,
    /// Rewritten `1024` dimension tokens.
    pub dimension_rewrites: usize,
    /// Rewritten `G8R8`/`A8R8G8B8` format tokens.
    pub format_rewrites: usize,
    /// Rewritten grass-billboard vertex lines.
    pub billboard_rewrites: usize,
    /// Rewritten grass-blade pixel lines.
    pub blade_rewrites: usize,
    /// Rewritten second-order world→UV lines.
    pub second_order_rewrites: usize,
    /// Rewritten `roadMaskPS` height-map UV lines.
    pub flattening_rewrites: usize,
}

/// Verdict the compiled lane produced for one declared `0x0469A3F7` resource.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceLaneDecisionObservation {
    /// DBPF group ID.
    pub group: u32,
    /// DBPF instance ID.
    pub instance: u32,
    /// Compiled family token (`runtime-renderscript`, `authored-renderscript` or `shader-library`).
    pub kind: String,
    /// Outcome token (`substituted`, `retail-copied` or `rejected`).
    pub outcome: String,
    /// Mounted byte length for `substituted` outcomes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mounted_len: Option<usize>,
    /// Bounded rejection reason for `rejected` outcomes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// One recorded compiled-surface lane mount attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceLaneEvent {
    /// Monotonic sequence assigned by the ring (starts at `0`).
    pub sequence: u64,
    /// Wall-clock time the mount attempt was recorded.
    pub recorded_at_unix_ms: u64,
    /// Active city profile, or `None` for a vanilla mount.
    pub profile: Option<SurfaceLaneProfile>,
    /// Total raw resources declared for the mount attempt.
    pub declared_resources: usize,
    /// Number of declared compiled `0x0469A3F7` payloads.
    pub compiled: usize,
    /// Number of payloads substituted for the custom profile.
    pub substituted: usize,
    /// Number of payloads copied byte-identically (vanilla mount).
    pub copied: usize,
    /// Number of payloads rejected; non-zero means the mount failed closed.
    pub rejected: usize,
    /// RenderScript text-lane summary, when the text lane ran.
    pub render_script: Option<RenderScriptObservation>,
    /// Per-resource lane verdicts in declaration order.
    pub decisions: Vec<SurfaceLaneDecisionObservation>,
}

/// Snapshot of the bounded compiled-surface lane ring.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceLaneSnapshot {
    /// Always `true` on an available host observation.
    pub available: bool,
    /// Observation schema version.
    pub schema_version: u32,
    /// Snapshot time.
    pub observed_at_unix_ms: u64,
    /// Ring capacity.
    pub capacity: usize,
    /// Number of retained events.
    pub count: usize,
    /// Sequence that the next recorded event will receive.
    pub next_sequence: u64,
    /// Most recent event, or `None` before the first mount.
    pub latest: Option<SurfaceLaneEvent>,
    /// Retained events, oldest to newest.
    pub events: Vec<SurfaceLaneEvent>,
}

/// Map the internal resource kind to its stable observation token.
fn kind_token(kind: SurfaceResourceKind) -> &'static str {
    match kind {
        SurfaceResourceKind::RuntimeRenderScript => "runtime-renderscript",
        SurfaceResourceKind::AuthoredRenderScript => "authored-renderscript",
        SurfaceResourceKind::ShaderLibrary => "shader-library",
    }
}

/// Convert one completed mount attempt into its observation event.
///
/// `report` is converted before the ring assigns `sequence`. A rejected payload keeps its reason
/// truncated to the same at-most-160-character bound (including the ellipsis) the existing probe
/// line uses.
pub fn event_from_report(
    recorded_at_unix_ms: u64,
    declared_resources: usize,
    report: &SurfaceLaneReport,
    profile: Option<&CityDimensionProfile>,
) -> SurfaceLaneEvent {
    let decisions = report
        .decisions()
        .iter()
        .map(|decision| match &decision.outcome {
            SurfaceLaneOutcome::Substituted { mounted_len } => SurfaceLaneDecisionObservation {
                group: decision.group,
                instance: decision.instance,
                kind: kind_token(decision.kind).to_owned(),
                outcome: "substituted".to_owned(),
                mounted_len: Some(*mounted_len),
                reason: None,
            },
            SurfaceLaneOutcome::RetailCopied => SurfaceLaneDecisionObservation {
                group: decision.group,
                instance: decision.instance,
                kind: kind_token(decision.kind).to_owned(),
                outcome: "retail-copied".to_owned(),
                mounted_len: None,
                reason: None,
            },
            SurfaceLaneOutcome::Rejected { reason } => SurfaceLaneDecisionObservation {
                group: decision.group,
                instance: decision.instance,
                kind: kind_token(decision.kind).to_owned(),
                outcome: "rejected".to_owned(),
                mounted_len: None,
                reason: Some(truncate(reason, 160)),
            },
        })
        .collect();
    let render_script = report.render_script().map(|patch| RenderScriptObservation {
        side_meters: patch.side_meters,
        variant: patch.variant.as_str().to_owned(),
        control_rt_side: patch.control_rt_side,
        dimension_rewrites: patch.dimension_rewrites,
        format_rewrites: patch.format_rewrites,
        billboard_rewrites: patch.billboard_rewrites,
        blade_rewrites: patch.blade_rewrites,
        second_order_rewrites: patch.second_order_rewrites,
        flattening_rewrites: patch.flattening_rewrites,
    });
    SurfaceLaneEvent {
        sequence: 0,
        recorded_at_unix_ms,
        profile: profile.map(SurfaceLaneProfile::from_profile),
        declared_resources,
        compiled: report.compiled_declared(),
        substituted: report.substituted(),
        copied: report.retail_copied(),
        rejected: report.rejected(),
        render_script,
        decisions,
    }
}

/// Bounded ring of recent compiled-surface lane mount attempts.
#[derive(Debug)]
pub struct SurfaceLaneRing {
    capacity: usize,
    next_sequence: u64,
    events: VecDeque<SurfaceLaneEvent>,
}

impl SurfaceLaneRing {
    /// Create a ring retaining at most `capacity` newest events (`0` is treated as `1`).
    pub const fn new(capacity: usize) -> Self {
        Self {
            capacity: if capacity == 0 { 1 } else { capacity },
            next_sequence: 0,
            events: VecDeque::new(),
        }
    }

    /// Record one mount event, assigning its monotonic sequence and evicting the oldest above
    /// `capacity`.
    pub fn record(&mut self, mut event: SurfaceLaneEvent) -> u64 {
        event.sequence = self.next_sequence;
        self.next_sequence = self.next_sequence.saturating_add(1);
        if self.events.len() >= self.capacity {
            self.events.pop_front();
        }
        self.events.push_back(event);
        self.next_sequence.saturating_sub(1)
    }

    /// Serialize the current ring at `observed_at_unix_ms`.
    pub fn snapshot(&self, observed_at_unix_ms: u64) -> SurfaceLaneSnapshot {
        let events: Vec<SurfaceLaneEvent> = self.events.iter().cloned().collect();
        SurfaceLaneSnapshot {
            available: true,
            schema_version: SURFACE_LANE_OBSERVATION_SCHEMA_VERSION,
            observed_at_unix_ms,
            capacity: self.capacity,
            count: events.len(),
            next_sequence: self.next_sequence,
            latest: events.last().cloned(),
            events,
        }
    }
}

/// Process-lifetime ring (`MAX_SURFACE_LANE_EVENTS` newest mount attempts).
static RING: Mutex<SurfaceLaneRing> = Mutex::new(SurfaceLaneRing::new(MAX_SURFACE_LANE_EVENTS));

/// Record one compiled-surface lane mount attempt in the process-lifetime ring.
///
/// Called unconditionally from the in-memory raw-resource mount path, including attempts whose
/// builder rejected a payload and failed closed.
pub fn record_mount(
    recorded_at_unix_ms: u64,
    declared_resources: usize,
    report: &SurfaceLaneReport,
    profile: Option<&CityDimensionProfile>,
) {
    let event = event_from_report(recorded_at_unix_ms, declared_resources, report, profile);
    RING.lock().record(event);
}

/// Read-only snapshot of the bounded compiled-surface lane ring.
pub fn snapshot(observed_at_unix_ms: u64) -> SurfaceLaneSnapshot {
    RING.lock().snapshot(observed_at_unix_ms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::region_engine::CityDimensionProfile;
    use crate::resource_bridge::surface_targets::{SurfaceResourceEntry, SurfaceResourceKind};

    fn entry(group: u32, instance: u32, kind: SurfaceResourceKind) -> SurfaceResourceEntry {
        SurfaceResourceEntry {
            group,
            instance,
            kind,
            accepted_source_sha256: &[],
        }
    }

    fn report_with(outcomes: &[(SurfaceResourceKind, SurfaceLaneOutcome)]) -> SurfaceLaneReport {
        let mut report = SurfaceLaneReport::default();
        for (index, (kind, outcome)) in outcomes.iter().enumerate() {
            let entry = entry(0x4021_2004, index as u32, *kind);
            report.record(&entry, outcome.clone());
        }
        report
    }

    #[test]
    fn ring_assigns_monotonic_sequences_and_evicts_oldest_above_capacity() {
        let mut ring = SurfaceLaneRing::new(2);
        let report = report_with(&[(
            SurfaceResourceKind::ShaderLibrary,
            SurfaceLaneOutcome::Substituted { mounted_len: 10 },
        )]);
        for index in 0..3u64 {
            let mut event = event_from_report(100 + index, 13, &report, None);
            event.recorded_at_unix_ms = 100 + index;
            let seq = ring.record(event);
            assert_eq!(seq, index);
        }
        let snapshot = ring.snapshot(500);
        assert_eq!(snapshot.capacity, 2);
        assert_eq!(snapshot.count, 2);
        assert_eq!(snapshot.next_sequence, 3);
        assert_eq!(snapshot.latest.as_ref().unwrap().sequence, 2);
        assert_eq!(snapshot.events[0].sequence, 1);
        assert_eq!(snapshot.events[1].sequence, 2);
        assert_eq!(snapshot.latest.as_ref().unwrap().recorded_at_unix_ms, 102);
        assert_eq!(snapshot.observed_at_unix_ms, 500);
    }

    #[test]
    fn empty_ring_snapshot_reports_zero_next_sequence_and_no_latest() {
        let snapshot = SurfaceLaneRing::new(0).snapshot(42);
        assert_eq!(snapshot.capacity, 1);
        assert_eq!(snapshot.count, 0);
        assert_eq!(snapshot.next_sequence, 0);
        assert!(snapshot.latest.is_none());
        assert!(snapshot.events.is_empty());
        assert!(snapshot.available);
        assert_eq!(snapshot.schema_version, 1);
    }

    #[test]
    fn rejected_outcome_keeps_bounded_reason_and_counts() {
        let long_reason = "x".repeat(400);
        let report = report_with(&[
            (
                SurfaceResourceKind::RuntimeRenderScript,
                SurfaceLaneOutcome::Rejected {
                    reason: long_reason,
                },
            ),
            (
                SurfaceResourceKind::AuthoredRenderScript,
                SurfaceLaneOutcome::RetailCopied,
            ),
            (
                SurfaceResourceKind::ShaderLibrary,
                SurfaceLaneOutcome::Substituted { mounted_len: 1234 },
            ),
        ]);
        let event = event_from_report(7, 13, &report, None);
        assert_eq!(event.declared_resources, 13);
        assert_eq!(event.compiled, 3);
        assert_eq!(event.rejected, 1);
        assert_eq!(event.copied, 1);
        assert_eq!(event.substituted, 1);
        let rejected = &event.decisions[0];
        assert_eq!(rejected.outcome, "rejected");
        assert_eq!(rejected.kind, "runtime-renderscript");
        assert_eq!(rejected.reason.as_deref().unwrap().chars().count(), 160);
        assert!(rejected.reason.as_deref().unwrap().ends_with('…'));
        assert!(rejected.mounted_len.is_none());
        assert_eq!(event.decisions[1].outcome, "retail-copied");
        assert_eq!(event.decisions[2].mounted_len, Some(1234));
        assert_eq!(event.decisions[2].kind, "shader-library");
    }

    #[test]
    fn profile_and_render_script_are_projected_without_raw_pointers() {
        let profile = CityDimensionProfile::new(8192, 256, 1024, 1024, 4096).unwrap();
        let mut report = report_with(&[(
            SurfaceResourceKind::ShaderLibrary,
            SurfaceLaneOutcome::Substituted { mounted_len: 64 },
        )]);
        report.record_render_script(crate::region_engine::RenderScriptPatchResult {
            variant: profile.layer_variant(),
            control_rt_side: 4096,
            side_meters: 8192,
            dimension_rewrites: 1,
            format_rewrites: 2,
            billboard_rewrites: 3,
            blade_rewrites: 4,
            second_order_rewrites: 5,
            flattening_rewrites: 6,
        });
        let event = event_from_report(9, 13, &report, Some(&profile));
        let projected = event.profile.as_ref().expect("profile projection");
        assert_eq!(projected.side_meters, profile.side_meters());
        assert_eq!(projected.layer_variant, profile.layer_variant().as_str());
        assert_eq!(
            projected.control_rt_side,
            profile.layer_resolutions().control_rt_side
        );
        assert_eq!(projected.eco_side, profile.eco_side());
        let script = event
            .render_script
            .as_ref()
            .expect("render script projection");
        assert_eq!(script.side_meters, profile.side_meters());
        assert_eq!(script.variant, profile.layer_variant().as_str());
        assert_eq!(script.dimension_rewrites, 1);
        assert_eq!(script.format_rewrites, 2);
        assert_eq!(script.billboard_rewrites, 3);
        assert_eq!(script.blade_rewrites, 4);
        assert_eq!(script.second_order_rewrites, 5);
        assert_eq!(script.flattening_rewrites, 6);
        let json = serde_json::to_value(&event).unwrap();
        assert!(json.get("profile").is_some());
        assert!(json.get("renderScript").is_some());
        assert_eq!(
            json["profile"]["layerVariant"],
            profile.layer_variant().as_str()
        );
    }
}
