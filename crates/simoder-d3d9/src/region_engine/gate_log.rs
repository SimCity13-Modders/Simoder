#![forbid(unsafe_code)]

//! Production gate-decision diagnostics for the emitted custom-dimension gates.
//!
//! A load that ends in `SC_CITY_LOAD_FAILED_ERROR 102` needs the gate branch that replayed retail.
//! The emitted production stubs call the small [`log_instance_gate_reject`] /
//! [`log_city_gate_reject`] functions
//! from their **vanilla (retail-replay) branch only**, and the `cEcoGame::InitGame` state-environment
//! adopter calls [`log_instance_gate_accept`] once per load.
//!
//! # Why the reason is derived instead of passed
//!
//! The emitted gate is the machine-code copy of [`super::RegionEnvironmentRegistry`]'s predicate:
//! every condition it tests is one of the live atomic words, and a reject branch leaves those words
//! untouched. The logger therefore re-runs the same decision in Rust from those words (one
//! implementation of the precedence, [`classify`]) instead of widening every stub with a reason
//! immediate. The environment the gate compared is the [`super::ActiveRegionScalars::city_environment`]
//! word the instance gate published immediately before its checks, so it is present in the snapshot
//! too. The cost on the open path is zero: the emitted stubs only call this module on the replay
//! branch (and the adopter once per load).
//!
//! # Rate limiting
//!
//! A city load calls the process-wide city gate dozens of times (every gated terrain/map site), so a
//! line per invocation would flood the console. The [`GateLogLedger`] records one
//! `(load epoch, gate kind, reason)` key and drops repeats: at most one line per gate identity and
//! reason per load, and at most one acceptance line per load. The load epoch is bumped by the
//! instance gate's state-environment adopter, which `cEcoGame::InitGame` calls once per load before
//! any profile comparison. The ledger is bounded by [`MAX_LEDGER_ENTRIES`].
//!
//! The record vocabulary is the production counterpart of the probe `REGION_GATE` line
//! the `reason=` token is
//! [`super::stubs::GateRejectReason::as_str`], so the shipped line and the probe line spell a branch
//! the same way.

use parking_lot::Mutex;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};

use super::profile::InstanceEnvironmentMatch;
use super::stubs::GateRejectReason;

/// Which emitted gate produced a decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GateLogKind {
    /// The shared `cEcoGame::InitGame` instance gate.
    Instance,
    /// The process-wide two-level custom-dimension gate.
    City,
}

impl GateLogKind {
    /// The bounded `kind=` token of the log line.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Instance => "instance",
            Self::City => "city",
        }
    }

    /// The stable ledger discriminator.
    const fn key(self) -> u8 {
        match self {
            Self::Instance => 0,
            Self::City => 1,
        }
    }
}

/// The live gate words a decision is derived from.
///
/// A field-by-field copy of the atomics the emitted gate compares, taken once per emitted
/// rejection or once per adopter acceptance. Values are copied so the classification cannot observe
/// a torn decision between two reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct GateLogSnapshot {
    /// Whether a non-vanilla `CityDimensionProfile` is selected.
    pub custom_active: bool,
    /// Whether a `cEcoGame::InitGame` published [`Self::city_environment`].
    pub city_environment_known: bool,
    /// The active profile's `environment_id` (only its low half can match the EGB environment).
    pub profile_environment: u64,
    /// The active profile's provisioned declared-region alias (`0` when none).
    pub alternate_environment: u64,
    /// The EGB environment the gate compares.
    pub city_environment: u32,
    /// The active profile's `eco_side` (its expected `MapBounds` dimension), if a profile is
    /// selected.
    pub expected_dim: Option<u32>,
}

/// The decision the emitted gate takes for a [`GateLogSnapshot`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GateLogDecision {
    /// The gate opens; `match` names which accepted environment matched.
    Open(InstanceEnvironmentMatch),
    /// The gate replays retail; the reason names the first failed condition.
    Retail(GateRejectReason),
}

/// Classify the gate decision from the same words the emitted gate compares.
///
/// The precedence is the emitted gate's: profile flag → (city-only context flag) → profile-id high
/// half → profile-id match → alias high half → alias match. Returning the first failed condition is
/// what makes the production `reason=` token name the branch the stub actually took. The instance
/// gate publishes the city environment before it compares, so it never reports
/// [`GateRejectReason::CityContextUnknown`]; only [`GateLogKind::City`] consults that flag.
pub(crate) fn classify(kind: GateLogKind, snapshot: &GateLogSnapshot) -> GateLogDecision {
    if !snapshot.custom_active {
        return GateLogDecision::Retail(GateRejectReason::ProfileInactive);
    }
    if kind == GateLogKind::City && !snapshot.city_environment_known {
        return GateLogDecision::Retail(GateRejectReason::CityContextUnknown);
    }
    if snapshot.profile_environment >> 32 != 0 {
        return GateLogDecision::Retail(GateRejectReason::NonU32ProfileEnvironment);
    }
    let environment = snapshot.city_environment;
    if u32::try_from(snapshot.profile_environment).ok() == Some(environment) {
        return GateLogDecision::Open(InstanceEnvironmentMatch::Profile);
    }
    if snapshot.alternate_environment >> 32 != 0 {
        return GateLogDecision::Retail(GateRejectReason::NonU32AlternateEnvironment);
    }
    if u32::try_from(snapshot.alternate_environment).ok() == Some(environment) {
        GateLogDecision::Open(InstanceEnvironmentMatch::Alias)
    } else {
        GateLogDecision::Retail(GateRejectReason::EnvironmentMismatch)
    }
}

impl GateLogSnapshot {
    /// Render the bounded environment/decision fields shared by the rejection and acceptance lines.
    fn record(&self) -> String {
        let expected_dim = self
            .expected_dim
            .map_or_else(|| "none".to_string(), |side| format!("{side}x{side}"));
        format!(
            "env=0x{:08X} env_hi=0x{:08X} profile=0x{:08X} alias=0x{:08X} expected_dim={expected_dim} \
             observed_count=unobserved",
            self.city_environment,
            (self.profile_environment >> 32) as u32,
            self.profile_environment as u32,
            self.alternate_environment as u32,
        )
    }

    /// Render the bounded rejection line, or `None` when the snapshot expresses an open decision.
    ///
    /// The `observed_count=` field is always `unobserved`: the production build carries no per-map
    /// serialized-count observation. The field stays in the format so a future generic observation
    /// does not change the line shape.
    pub(crate) fn reject_line(&self, kind: GateLogKind) -> Option<String> {
        match classify(kind, self) {
            GateLogDecision::Open(_) => None,
            GateLogDecision::Retail(reason) => Some(format!(
                "region-gate kind={} decision=retail reason={} {}",
                kind.as_str(),
                reason.as_str(),
                self.record(),
            )),
        }
    }

    /// Render the bounded acceptance line for the instance gate, or `None` when it did not accept.
    pub(crate) fn accept_line(&self) -> Option<String> {
        match classify(GateLogKind::Instance, self) {
            GateLogDecision::Open(matched) => Some(format!(
                "region-gate kind=instance decision=open match={} {}",
                match matched {
                    InstanceEnvironmentMatch::Profile => "profile",
                    InstanceEnvironmentMatch::Alias => "alias",
                    InstanceEnvironmentMatch::None => "none",
                },
                self.record(),
            )),
            GateLogDecision::Retail(_) => None,
        }
    }
}

/// Upper bound of the deduplication set.
///
/// A load normally records at most the two gate kinds times their distinct reasons (a handful of
/// entries); the cap only bounds the set if a mod churns the profile words across many loads in one
/// process.
pub(crate) const MAX_LEDGER_ENTRIES: usize = 32;

/// One line per `(load epoch, gate kind, reason)` key.
///
/// The process-wide [`LEDGER`] is what the emitted stubs call. Tests instantiate their own ledger so
/// the rate-limit assertions never race the production state.
#[derive(Debug)]
pub(crate) struct GateLogLedger {
    entries: Mutex<BTreeSet<(u64, u8, u8)>>,
}

impl GateLogLedger {
    /// An empty ledger.
    pub(crate) const fn new() -> Self {
        Self {
            entries: Mutex::new(BTreeSet::new()),
        }
    }

    /// Reserve the single rejection line for `kind` at `epoch`, or `None` when it is a repeat or the
    /// snapshot expresses an open decision.
    pub(crate) fn take_reject(
        &self,
        kind: GateLogKind,
        snapshot: &GateLogSnapshot,
        epoch: u64,
    ) -> Option<String> {
        let GateLogDecision::Retail(reason) = classify(kind, snapshot) else {
            return None;
        };
        let line = snapshot.reject_line(kind)?;
        let key = (epoch, kind.key(), reason.code() as u8);
        self.take(key).then_some(line)
    }

    /// Reserve the single instance-gate acceptance line for `epoch`, or `None` when the gate did not
    /// accept or the line was already taken this load.
    pub(crate) fn take_accept(&self, snapshot: &GateLogSnapshot, epoch: u64) -> Option<String> {
        let line = snapshot.accept_line()?;
        let key = (epoch, GateLogKind::Instance.key(), 0);
        self.take(key).then_some(line)
    }

    /// Insert `key`, dropping the oldest entry first when the cap is reached.
    fn take(&self, key: (u64, u8, u8)) -> bool {
        let mut entries = self.entries.lock();
        if entries.contains(&key) {
            return false;
        }
        if entries.len() >= MAX_LEDGER_ENTRIES
            && let Some(oldest) = entries.iter().next().copied()
        {
            entries.remove(&oldest);
        }
        entries.insert(key)
    }
}

/// The process-lifetime deduplication ledger the shipped stubs feed.
static LEDGER: GateLogLedger = GateLogLedger::new();

/// Monotonic load epoch, bumped by the instance gate's state-environment adopter.
static LOAD_EPOCH: AtomicU64 = AtomicU64::new(0);

/// Start a new load epoch and return it.
///
/// `cEcoGame::InitGame` calls the state-environment adopter once per load, before the instance gate
/// compares anything, so this is the single cheap "one `cEcoGame::Read`" boundary available in the
/// production build.
#[cfg_attr(not(all(windows, target_arch = "x86", not(test))), allow(dead_code))]
pub(crate) fn begin_load() -> u64 {
    LOAD_EPOCH.fetch_add(1, Ordering::AcqRel) + 1
}

/// The current load epoch.
pub(crate) fn current_load_epoch() -> u64 {
    LOAD_EPOCH.load(Ordering::Acquire)
}

/// Take the live gate words from the global registry and scalars.
pub(crate) fn snapshot() -> GateLogSnapshot {
    let registry = super::global_region_registry();
    let scalars = registry.active_scalars();
    GateLogSnapshot {
        custom_active: registry.is_custom_active(),
        city_environment_known: scalars.city_environment_known.load(Ordering::Acquire),
        profile_environment: scalars.environment_id.load(Ordering::Acquire),
        alternate_environment: scalars.alternate_environment_id.load(Ordering::Acquire),
        city_environment: scalars.city_environment.load(Ordering::Acquire),
        expected_dim: registry
            .active_profile()
            .as_ref()
            .map(|profile| profile.eco_side()),
    }
}

/// Emit one bounded `Info` line through the loader log sink.
fn emit(line: &str) {
    // The loader log sink exists in the shipped proxy build only; host unit tests exercise the
    // classification and the ledger, they just have nowhere to emit to.
    #[cfg(all(windows, not(test)))]
    crate::win32_loader::emit_log(
        simoder_core::LogLevel::Info,
        simoder_core::LogSourceType::Loader,
        "simoder.region",
        line,
    );
    #[cfg(any(not(windows), test))]
    let _ = line;
}

/// Log one instance-gate rejection line.
///
/// Called from the emitted `cEcoGame::InitGame` gate's vanilla branch through a published function
/// slot; every general-purpose register and `EFLAGS` are saved by the emitted prologue.
#[cfg_attr(not(all(windows, target_arch = "x86", not(test))), allow(dead_code))]
pub(crate) extern "C" fn log_instance_gate_reject() {
    log_reject(GateLogKind::Instance);
}

/// Log one process-wide city-gate rejection line.
///
/// Called from every emitted city-gated stub's vanilla branch through a published function slot;
/// every general-purpose register and `EFLAGS` are saved by the emitted prologue.
#[cfg_attr(not(all(windows, target_arch = "x86", not(test))), allow(dead_code))]
pub(crate) extern "C" fn log_city_gate_reject() {
    log_reject(GateLogKind::City);
}

/// Log one acceptance line for the instance gate, at most once per load.
///
/// The state-environment adopter calls this after it adopted the just-published environment and
/// before the emitted gate compares: the registry words it reads are exactly the ones the emitted
/// gate tests, so this names the branch a successful load takes. It is not called from emitted
/// code, so it needs no slot.
#[cfg_attr(not(all(windows, target_arch = "x86", not(test))), allow(dead_code))]
pub(crate) fn log_instance_gate_accept() {
    let snapshot = snapshot();
    if let Some(line) = LEDGER.take_accept(&snapshot, current_load_epoch()) {
        emit(&line);
    }
}

/// Take and emit the one rejection line for `kind` at the current load epoch.
fn log_reject(kind: GateLogKind) {
    let snapshot = snapshot();
    if let Some(line) = LEDGER.take_reject(kind, &snapshot, current_load_epoch()) {
        emit(&line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A snapshot with a custom profile selected and the given profile/alias comparison words.
    fn snapshot(
        custom_active: bool,
        known: bool,
        profile: u64,
        alias: u64,
        city: u32,
    ) -> GateLogSnapshot {
        GateLogSnapshot {
            custom_active,
            city_environment_known: known,
            profile_environment: profile,
            alternate_environment: alias,
            city_environment: city,
            expected_dim: Some(512),
        }
    }

    #[test]
    fn every_rejection_reason_is_reachable_from_the_live_words() {
        // Profile inactive: no non-vanilla profile is selected.
        let inactive = snapshot(false, true, 0xE11F_2425, 0, 0xE11F_2425);
        assert_eq!(
            classify(GateLogKind::Instance, &inactive),
            GateLogDecision::Retail(GateRejectReason::ProfileInactive)
        );
        // The instance gate publishes the city environment before comparing, so it never reports an
        // unknown context; the process-wide city gate does.
        let uncomparable = snapshot(true, false, 0xE11F_2425, 0, 0x1234_5678);
        assert_eq!(
            classify(GateLogKind::Instance, &uncomparable),
            GateLogDecision::Retail(GateRejectReason::EnvironmentMismatch)
        );
        assert_eq!(
            classify(GateLogKind::City, &uncomparable),
            GateLogDecision::Retail(GateRejectReason::CityContextUnknown)
        );
        // A 64-bit profile id cannot match the 32-bit EGB environment.
        let high = snapshot(true, true, 0x1_E11F_2425, 0, 0xE11F_2425);
        assert_eq!(
            classify(GateLogKind::Instance, &high),
            GateLogDecision::Retail(GateRejectReason::NonU32ProfileEnvironment)
        );
        // A 64-bit alias cannot match either.
        let alias_high = snapshot(true, true, 0xE11F_2425, 0x1_6BEC_5DFF, 0x6BEC_5DFF);
        assert_eq!(
            classify(GateLogKind::City, &alias_high),
            GateLogDecision::Retail(GateRejectReason::NonU32AlternateEnvironment)
        );
        // Neither the profile id nor its alias equals the published environment.
        let mismatch = snapshot(true, true, 0xE11F_2425, 0x6BEC_5DFF, 0x1234_5678);
        assert_eq!(
            classify(GateLogKind::Instance, &mismatch),
            GateLogDecision::Retail(GateRejectReason::EnvironmentMismatch)
        );
        assert_eq!(
            mismatch.reject_line(GateLogKind::Instance),
            Some(
                "region-gate kind=instance decision=retail reason=env-mismatch \
                 env=0x12345678 env_hi=0x00000000 profile=0xE11F2425 alias=0x6BEC5DFF \
                 expected_dim=512x512 observed_count=unobserved"
                    .to_string()
            )
        );
    }

    #[test]
    fn open_decisions_emit_no_rejection_line() {
        let profile = snapshot(true, true, 0xE11F_2425, 0x6BEC_5DFF, 0xE11F_2425);
        assert_eq!(profile.reject_line(GateLogKind::Instance), None);
        assert_eq!(profile.reject_line(GateLogKind::City), None);
        let alias = snapshot(true, true, 0xE11F_2425, 0x6BEC_5DFF, 0x6BEC_5DFF);
        assert_eq!(alias.reject_line(GateLogKind::City), None);
        assert_eq!(
            alias.accept_line(),
            Some(
                "region-gate kind=instance decision=open match=alias env=0x6BEC5DFF \
                 env_hi=0x00000000 profile=0xE11F2425 alias=0x6BEC5DFF expected_dim=512x512 \
                 observed_count=unobserved"
                    .to_string()
            )
        );
        // A rejection never produces an acceptance line.
        let mismatch = snapshot(true, true, 0xE11F_2425, 0x6BEC_5DFF, 0x1234_5678);
        assert_eq!(mismatch.accept_line(), None);
    }

    #[test]
    fn rejection_is_logged_once_per_gate_identity_and_reason_per_load() {
        let ledger = GateLogLedger::new();
        let mismatch = snapshot(true, true, 0xE11F_2425, 0x6BEC_5DFF, 0x1234_5678);
        // The emitted city gate runs on dozens of terrain/map sites; only the first line survives.
        for _ in 0..64 {
            ledger.take_reject(GateLogKind::City, &mismatch, 7);
        }
        let first: Vec<_> = (0..64)
            .map(|_| ledger.take_reject(GateLogKind::City, &mismatch, 8))
            .collect();
        assert_eq!(
            first.iter().filter(|line| line.is_some()).count(),
            1,
            "one line per (load, gate kind, reason)"
        );
        // A new load gets its own line.
        assert!(
            ledger
                .take_reject(GateLogKind::City, &mismatch, 9)
                .is_some()
        );
        // A different gate kind or a different reason is a different identity.
        assert!(
            ledger
                .take_reject(GateLogKind::Instance, &mismatch, 9)
                .is_some()
        );
        let inactive = snapshot(false, true, 0, 0, 0x1234_5678);
        assert!(
            ledger
                .take_reject(GateLogKind::City, &inactive, 9)
                .is_some()
        );
    }

    #[test]
    fn acceptance_is_logged_once_per_load() {
        let ledger = GateLogLedger::new();
        let accepted = snapshot(true, true, 0xE11F_2425, 0x6BEC_5DFF, 0x6BEC_5DFF);
        let first = ledger.take_accept(&accepted, 3);
        assert!(first.is_some());
        for _ in 0..16 {
            assert_eq!(ledger.take_accept(&accepted, 3), None);
        }
        assert!(
            ledger.take_accept(&accepted, 4).is_some(),
            "a new load logs one acceptance line again"
        );
    }

    #[test]
    fn ledger_is_bounded() {
        let ledger = GateLogLedger::new();
        let mismatch = snapshot(true, true, 0xE11F_2425, 0x6BEC_5DFF, 0x1234_5678);
        for epoch in 0..(MAX_LEDGER_ENTRIES as u64 * 2) {
            ledger.take_reject(GateLogKind::City, &mismatch, epoch);
        }
        let entries = ledger.entries.lock();
        assert!(entries.len() <= MAX_LEDGER_ENTRIES);
    }
}
