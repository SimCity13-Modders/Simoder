#![forbid(unsafe_code)]

//! Startup loader that turns mods' region declarations into live engine state (`MiamiCenter/Simoder#50`,
//! `MiamiCenter/Simoder#75`).
//!
//! This is the production call site the region engine was missing: it discovers each enabled mod's
//! `region.toon` through [`simoder_mods::region_document`], assigns one persistent slot per declared
//! region, persists the slot map, and registers every declared city through [`apply_region`].
//!
//! # One pass, deterministic, non-interfering
//!
//! 1. Every enabled mod directory is inspected. A mod without a document logs `Debug` and is not an
//!    error; a mod whose document is malformed or invalid logs one attributed `Warning` naming the
//!    mod and the concrete reason, and the other mods still load.
//! 2. A duplicate region id is reported and the later declaration is skipped, so the first enabled
//!    mod keeps the region. An id the slot sidecar cannot represent is skipped the same way instead
//!    of failing the whole batch.
//! 3. A declaration whose city `environment` is already declared by an earlier mod is **rejected**
//!    with one attributed, actionable `Warning` (which mod owns the environment and how to resolve
//!    it). The registry allows one dimension profile per environment, so applying both would be a
//!    silent partial load; the first enabled mod keeps it instead.
//! 4. The sidecar is read before anything is assigned. If it cannot be read or parsed, one `Error`
//!    is logged and the pass returns without assigning, registering, or overwriting the document.
//! 5. Slots are assigned for the whole run at once by [`assign_region_slots`], so a collision
//!    between two mods cannot depend on directory enumeration order. The map is written back only
//!    when it changed. A declared region whose stored slot is a retail region-list position is
//!    migrated to a free slot and reported (`MiamiCenter/Simoder#75`).
//! 6. Each declaration is applied with `owner = mod id`, so the registry's ownership rules and
//!    rollback apply exactly as they do for the scripted path.

use std::path::{Path, PathBuf};

use simoder_core::{DiagnosticLogPipeline, LogLevel, LogSourceType};
use simoder_formats::{load_strict_text, write_atomic};
use simoder_mods::region_document::{RegionDeclarationDocument, load_region_declaration};

use super::profile::RegionEnvironmentRegistry;
use super::region_apply::{AppliedRegion, apply_region};
use super::region_slot_assignment::{RegionSlotRequest, assign_region_slots};
use super::region_slots::{RegionSlotMap, Reassignment, SlotOutcome};

pub use simoder_mods::REGION_DECLARATION_FILE_NAME;

/// Runtime-state file holding the persistent `region,slot` assignments.
///
/// It lives beside `state.toon`, `native_trust.toon`, and `keybinds.toon` in the loader's runtime
/// state directory. The body is the `region,slot` text owned by [`RegionSlotMap::to_text`] /
/// [`RegionSlotMap::parse_text`]; the strict text loader supplies the symlink/reparse rejection and
/// the size bound, not a second format.
pub const REGION_SLOTS_FILE_NAME: &str = "region_slots.toon";

/// One enabled mod directory to read a region declaration from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnrolledModDirectory {
    /// Canonical mod identifier; also the registry owner and the log attribution.
    pub mod_id: String,
    /// Mod root directory containing `mod.toml` and an optional `region.toon`.
    pub directory: PathBuf,
}

impl EnrolledModDirectory {
    /// Pair an enabled mod's identifier with its root directory.
    pub fn new(mod_id: impl Into<String>, directory: impl Into<PathBuf>) -> Self {
        Self {
            mod_id: mod_id.into(),
            directory: directory.into(),
        }
    }
}

/// A region applied for one mod during this pass.
#[derive(Debug, Clone, PartialEq)]
pub struct AppliedModRegion {
    /// Owning mod identifier.
    pub mod_id: String,
    /// Region registered under that owner, with its slot and cities.
    pub region: AppliedRegion,
    /// How this run decided the region's slot (`Preferred`, `Reassigned` or `Existing`).
    pub outcome: SlotOutcome,
}

/// What one startup pass did with the enabled mods' region declarations.
///
/// The counters make the pass observable without re-reading the diagnostic log, which is what the
/// loader's call site and its regression tests assert on.
#[derive(Debug, Default, PartialEq)]
pub struct RegionDeclarationReport {
    applied: Vec<AppliedModRegion>,
    rejected_declarations: usize,
    skipped_duplicate_regions: usize,
    skipped_colliding_environments: usize,
    slot_map_written: bool,
    slot_map_unreadable: bool,
}

impl RegionDeclarationReport {
    /// Regions that are registered for this run, in enabled-mod order.
    pub fn applied(&self) -> &[AppliedModRegion] {
        &self.applied
    }

    /// Declarations refused because the document or its region id was invalid.
    pub fn rejected_declarations(&self) -> usize {
        self.rejected_declarations
    }

    /// Declarations skipped because an earlier mod already declared the same region id.
    pub fn skipped_duplicate_regions(&self) -> usize {
        self.skipped_duplicate_regions
    }

    /// Declarations rejected because an earlier mod already drives one of their city environments.
    ///
    /// The registry keys one dimension profile per `environment`, so two mods cannot both own it.
    /// The first enabled mod keeps the environment; every later declaration that names it is
    /// reported and skipped rather than silently half-loaded.
    pub fn skipped_colliding_environments(&self) -> usize {
        self.skipped_colliding_environments
    }

    /// Whether this pass replaced the slot sidecar on disk.
    pub fn slot_map_written(&self) -> bool {
        self.slot_map_written
    }

    /// Whether the slot sidecar existed but could not be trusted, so nothing was applied.
    pub fn slot_map_unreadable(&self) -> bool {
        self.slot_map_unreadable
    }
}

/// Discover every enabled mod's region declaration, assign its slot, and apply it to `registry`.
///
/// `runtime_state_dir` is the loader's runtime state directory (`simoder/`), which receives
/// [`REGION_SLOTS_FILE_NAME`]. The pass is idempotent: a second call for the same mods reports
/// [`SlotOutcome::Existing`] and does not rewrite the sidecar.
///
/// A game with no declarations and no sidecar performs no write and returns an empty report, so a
/// vanilla installation is unaffected.
///
/// # Failure handling
///
/// This function never returns a `Result`: every failure is attributed in `logs` and summarised in
/// the report, because one mod's region must not abort loader startup.
pub fn load_and_apply_region_declarations(
    mods: &[EnrolledModDirectory],
    runtime_state_dir: &Path,
    registry: &RegionEnvironmentRegistry,
    logs: &DiagnosticLogPipeline,
    timestamp_ms: u64,
) -> RegionDeclarationReport {
    let mut report = RegionDeclarationReport::default();
    let mut declared: Vec<(&EnrolledModDirectory, RegionDeclarationDocument)> = Vec::new();
    let mut owners_by_region: Vec<(String, String)> = Vec::new();
    let mut owners_by_environment: Vec<(u64, String, String)> = Vec::new();

    for enrolled in mods {
        let document = match load_region_declaration(&enrolled.directory) {
            Ok(Some(document)) => document,
            Ok(None) => {
                log_mod(
                    logs,
                    timestamp_ms,
                    &enrolled.mod_id,
                    LogLevel::Debug,
                    &format!(
                        "ships no {REGION_DECLARATION_FILE_NAME}; no region is declared"
                    ),
                );
                continue;
            }
            Err(error) => {
                report.rejected_declarations += 1;
                log_mod(
                    logs,
                    timestamp_ms,
                    &enrolled.mod_id,
                    LogLevel::Warning,
                    &format!("rejected {REGION_DECLARATION_FILE_NAME}: {error}"),
                );
                continue;
            }
        };

        let region_id = document.region_id().to_string();
        if !is_persistable_region_id(&region_id) {
            report.rejected_declarations += 1;
            log_mod(
                logs,
                timestamp_ms,
                &enrolled.mod_id,
                LogLevel::Warning,
                &format!(
                    "region id '{region_id}' cannot be stored in {REGION_SLOTS_FILE_NAME}; \
                     declaration skipped"
                ),
            );
            continue;
        }
        if let Some((_, first_mod)) = owners_by_region
            .iter()
            .find(|(owner_region, _)| owner_region == &region_id)
        {
            report.skipped_duplicate_regions += 1;
            log_mod(
                logs,
                timestamp_ms,
                &enrolled.mod_id,
                LogLevel::Warning,
                &format!(
                    "region '{region_id}' is already declared by mod '{first_mod}'; \
                     declaration skipped"
                ),
            );
            continue;
        }

        let mut colliding_environment = None;
        for city in document.declaration().cities() {
            if let Some((_, owner_mod, owner_region)) = owners_by_environment
                .iter()
                .find(|(environment, _, _)| *environment == city.environment())
            {
                colliding_environment = Some((
                    city.environment(),
                    owner_mod.clone(),
                    owner_region.clone(),
                ));
                break;
            }
        }
        if let Some((environment, owner_mod, owner_region)) = colliding_environment {
            report.skipped_colliding_environments += 1;
            log_mod(
                logs,
                timestamp_ms,
                &enrolled.mod_id,
                LogLevel::Warning,
                &format!(
                    "region '{}' is rejected: city environment {environment} (0x{environment:08X}) \
                     is already driven by region '{owner_region}' of mod '{owner_mod}'. One city \
                     environment can only have one dimension profile, so both size mods cannot be \
                     active at once. Disable all but one of them, or rebuild this mod's package so \
                     it bakes a distinct city environment id, then restart.",
                    document.region_id()
                ),
            );
            continue;
        }
        for city in document.declaration().cities() {
            owners_by_environment.push((
                city.environment(),
                enrolled.mod_id.clone(),
                document.region_id().to_string(),
            ));
        }
        owners_by_region.push((region_id, enrolled.mod_id.clone()));
        declared.push((enrolled, document));
    }

    let sidecar_path = runtime_state_dir.join(REGION_SLOTS_FILE_NAME);
    let mut slots = match load_slot_map(&sidecar_path, logs, timestamp_ms) {
        Ok(slots) => slots,
        Err(()) => {
            report.slot_map_unreadable = true;
            return report;
        }
    };
    if declared.is_empty() {
        return report;
    }

    let requests: Vec<RegionSlotRequest<'_>> = declared
        .iter()
        .map(|(_, document)| {
            RegionSlotRequest::new(document.region_id(), document.preferred_slot())
        })
        .collect();
    let before = slots.to_text();
    let assignments = match assign_region_slots(&mut slots, &requests) {
        Ok(assignments) => assignments,
        Err(error) => {
            log_loader(
                logs,
                timestamp_ms,
                LogLevel::Error,
                &format!(
                    "failed assigning region slots: {error}; no region declaration is applied"
                ),
            );
            return report;
        }
    };

    let after = slots.to_text();
    if after != before {
        match write_atomic(&sidecar_path, after.as_bytes()) {
            Ok(()) => report.slot_map_written = true,
            Err(error) => log_loader(
                logs,
                timestamp_ms,
                LogLevel::Error,
                &format!("failed writing {REGION_SLOTS_FILE_NAME}: {error}"),
            ),
        }
    }

    for ((enrolled, document), assignment) in declared.iter().zip(&assignments) {
        match assignment.outcome() {
            SlotOutcome::Reassigned(Reassignment::VanillaStoredSlot { stored }) => {
                log_mod(
                    logs,
                    timestamp_ms,
                    &enrolled.mod_id,
                    LogLevel::Warning,
                    &format!(
                        "region '{}' was stored on slot {stored}, a region-list position owned by a \
                         retail region; it is re-assigned to slot {} so it no longer displaces a \
                         retail region",
                        document.region_id(),
                        assignment.slot()
                    ),
                );
            }
            SlotOutcome::Reassigned(reason) => {
                log_mod(
                    logs,
                    timestamp_ms,
                    &enrolled.mod_id,
                    LogLevel::Info,
                    &format!(
                        "region '{}' was assigned slot {} instead of the suggested one ({reason})",
                        document.region_id(),
                        assignment.slot()
                    ),
                );
            }
            SlotOutcome::Preferred | SlotOutcome::Existing => {}
        }
    }

    for ((enrolled, document), assignment) in declared.iter().zip(&assignments) {
        match apply_region(registry, &mut slots, &enrolled.mod_id, document.declaration()) {
            Ok(region) => {
                log_mod(
                    logs,
                    timestamp_ms,
                    &enrolled.mod_id,
                    LogLevel::Info,
                    &format!(
                        "applied region '{}' on slot {} with {} cities",
                        region.region_id(),
                        region.slot(),
                        region.cities().len()
                    ),
                );
                report.applied.push(AppliedModRegion {
                    mod_id: enrolled.mod_id.clone(),
                    region,
                    outcome: assignment.outcome(),
                });
            }
            Err(error) => {
                report.rejected_declarations += 1;
                log_mod(
                    logs,
                    timestamp_ms,
                    &enrolled.mod_id,
                    LogLevel::Warning,
                    &format!(
                        "failed applying region '{}': {error}",
                        document.region_id()
                    ),
                );
            }
        }
    }

    report
}

/// Load the sidecar, reporting a single attributed failure and refusing to guess.
fn load_slot_map(
    path: &Path,
    logs: &DiagnosticLogPipeline,
    timestamp_ms: u64,
) -> Result<RegionSlotMap, ()> {
    let text = match load_strict_text(path) {
        Ok(Some(text)) => text,
        Ok(None) => return Ok(RegionSlotMap::new()),
        Err(error) => {
            log_loader(
                logs,
                timestamp_ms,
                LogLevel::Error,
                &format!(
                    "failed reading {REGION_SLOTS_FILE_NAME}: {error}; \
                     no region declaration is applied"
                ),
            );
            return Err(());
        }
    };
    RegionSlotMap::parse_text(&text).map_err(|error| {
        log_loader(
            logs,
            timestamp_ms,
            LogLevel::Error,
            &format!(
                "failed parsing {REGION_SLOTS_FILE_NAME}: {error}; \
                 no region declaration is applied"
            ),
        );
    })
}

/// Whether [`RegionSlotMap`] can represent `region_id` (its own grammar is the single owner).
///
/// The probe assigns to an empty map, so it can only fail on the id itself; a declaration with an
/// unrepresentable id is skipped before the batch, where it would otherwise reject every region.
fn is_persistable_region_id(region_id: &str) -> bool {
    RegionSlotMap::new().assign(region_id, None).is_ok()
}

fn log_mod(
    logs: &DiagnosticLogPipeline,
    timestamp_ms: u64,
    mod_id: &str,
    level: LogLevel,
    message: &str,
) {
    push_record(
        logs,
        timestamp_ms,
        LogSourceType::Mod,
        mod_id,
        level,
        &format!("Mod '{mod_id}': {message}"),
    );
}

fn log_loader(
    logs: &DiagnosticLogPipeline,
    timestamp_ms: u64,
    level: LogLevel,
    message: &str,
) {
    push_record(
        logs,
        timestamp_ms,
        LogSourceType::Loader,
        "simoder.region",
        level,
        message,
    );
}

fn push_record(
    logs: &DiagnosticLogPipeline,
    timestamp_ms: u64,
    source_type: LogSourceType,
    source_name: &str,
    level: LogLevel,
    message: &str,
) {
    let _ = logs.push(timestamp_ms, source_type, source_name, level, 1, message);
}
