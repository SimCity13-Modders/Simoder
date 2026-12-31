#![forbid(unsafe_code)]

//! Startup loader that turns mods' region declarations into live engine state.
//!
//! This is the production call site the region engine was missing: it discovers each enabled mod's
//! `region.toon` through [`simoder_mods::region_document`], assigns one persistent slot per declared
//! region, persists the slot map, and registers every declared city through [`apply_region`].
//!
//! # One pass, deterministic, non-interfering
//!
//! 0. Before any validation or package synthesis, the Schema 4 `city.toml` extents are pre-read
//!    ([`schema4_declared_city_sides`]) and the control-map render-target side is pre-published
//!    ([`RegionEnvironmentRegistry::pre_publish_declared_control_map_rt_side`]). The engine's
//!    first render-target-manager loop runs as soon as the D3D9 device exists; without this early
//!    publish it creates the shared control-map family at the Vanilla default side. The device
//!    creation gate ([`super::control_map_boot::await_control_map_rt_side_before_device`]) waits
//!    (bounded, fail-closed) for this pre-scan; authoritative validation and the profile
//!    registration below re-publish the same side.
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
//!    migrated to a free slot and reported.
//! 6. Each declaration is applied with `owner = mod id`, so the registry's ownership rules and
//!    rollback apply exactly as they do for the scripted path.
//! 7. Schema 4 mods: [`detect_mod_route`] routes each enrolled
//!    directory; `Legacy` keeps the `region.toon` path above, `Neither` is a debug skip, and
//!    `Schema4` mods are collected in enrolled order into one [`prepare_schema4_mods`] batch after
//!    the legacy declarations. The global [`AllocationState`] merges the updated `region_slots.toon`
//!    sidecar with the env/uid/box pins from `allocation-state.toon` (unreadable/malformed pins log
//!    one `Error` and skip the schema-4 batch only). The plan's `schema4-*` log lines are relayed
//!    (info for summary/mounted, warning for conflicts/failures, mod-attributed where the line names
//!    a mod). Each mounted region publishes its receipt-only manifest to the derived cache
//!    ([`write_mounted_region_cache`], no DBPF `.package` file), is adapted with
//!    [`region_declaration`], seeded with its allocated slot (the applied slot must equal the
//!    mounted slot), applied through [`apply_region`], and kept as a pending
//!    [`DeclaredRegionPackage`] input carrying its in-memory derived package bytes. The
//!    profile-side bootstrap overlay is prepared only after every legacy and
//!    Schema-4 declaration in the pass has registered its profiles and provisioned its aliases
//!    (pass 2), so a shared donor alias is resolved as shared for the first region too
//!    Pins are persisted atomically (changed-only); the slot sidecar
//!    keeps its existing policy. Failures never abort sibling regions or the legacy path.
//! 8. Fresh-city template fallback for Schema 4: Schema 4
//!    packages carry the declaration JSON as metadata, not the retail region-template metadata
//!    [`template_environments`] reads, so `declare_schema4_template` builds the template row from
//!    the pinned identity mapping instead: template display name = region name
//!    ([`RetailTemplate::template`]), city sites = allocated city uids (`MountedCity::city_uid`),
//!    city environments = allocated environments, region environment alias =
//!    [`RetailTemplate::region_group`] (the synthesized regional site-0 EGB environment, derived
//!    per region from its numeric id; `0x6BEC5DFF` for the shipped identity).
//!    Declarations go through the same `DeclaredRegionTemplates::declare` +
//!    `provision_environment_alias` path with the legacy duplicate/limit/unregistered handling
//!    (first mod wins); the legacy path still reads package metadata unchanged. In pass 2 the
//!    profile-side bootstrap overlay is attempted on each mounted package after every declaration's
//!    alias is provisioned and attaches when provable (the synthesized region state upscales
//!    128→512 under its unique per-region environment). A shared donor alias claimed by more than
//!    one profile (legacy multi-region sessions) resolves to no single owner, so the authored
//!    retail site-0 state stays unchanged.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use simoder_core::{DiagnosticLogPipeline, Digest as _, LogLevel, LogSourceType, Sha256};
use simoder_formats::region_environment::template_environments;
use simoder_formats::{
    MemoryPackage, Package, ResourceId, load_strict_text, reject_reparse_or_symlink, write_atomic,
};
use simoder_mods::region_document::{RegionDeclarationDocument, load_region_declaration};
use simoder_mods::schema4::{
    ALLOCATION_STATE_FILE_NAME, AllocationState, ConflictKind, GeneratedState, ModRoute,
    MountedRegion, RegionFailure, RegionSource, RetailTemplate, Schema4MountInput,
    detect_mod_route, encode_allocation_state, load_allocation_state, load_region_mod,
    prepare_schema4_mods, region_declaration, write_allocation_state, write_mounted_region_cache,
};

use crate::resource_bridge::region_bootstrap::{
    BootstrapIntent, RegionBootstrapOverlay, prepare_region_bootstrap_overlay,
};

use super::profile::RegionEnvironmentRegistry;
use super::region_apply::{AppliedRegion, apply_region};
use super::region_slot_assignment::{RegionSlotRequest, assign_region_slots};
use super::region_slots::{Reassignment, RegionSlotMap, SlotOutcome};
use super::save_environments::{GeneratedSite0State, Site0RepairReport, repair_stale_site0_states};
use super::template_environments::{DeclaredRegionTemplates, TemplateDeclareRejection};

pub use simoder_mods::REGION_DECLARATION_FILE_NAME;

/// Largest declared region resource package accepted for template resolution.
///
/// The installed SuperFlat package is ~70 MiB; 512 MiB leaves room for authored terrain packages
/// while keeping a malicious `region.toon` resource entry from mapping an arbitrary huge file into
/// the loader for a name lookup. A rejected package only disables the fresh-city fallback, which is
/// fail-closed.
pub const MAX_DECLARED_PACKAGE_BYTES: u64 = 512 * 1024 * 1024;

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

/// Where a declared region's DBPF package bytes come from for `IResourceManager` mounting.
///
/// A legacy declaration names a `.package` file inside the mod directory; a Schema 4 region has no
/// on-disk package at all — its derived package is synthesized and held in memory (the derived
/// cache stores only `manifest.json`), and mounted through an in-memory stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeclaredRegionPackageSource {
    /// Validated `.package` file inside the mod directory (legacy `region.toon` declaration).
    File(PathBuf),
    /// In-memory DBPF bytes of a Schema 4 synthesized region; never persisted as a `.package`.
    /// Shared by `Arc` between the runtime record and the mounted stream (one resident copy).
    Memory(Arc<[u8]>),
}

/// A validated package declared in a mod's `region.toon -> resources[]` or synthesized in memory.
///
/// Mounted directly into `IResourceManager` via a streaming `EA::IO::IStream` so custom regions
/// work without copying any `000_*.package` file into `SimCityData\`.
///
/// `bootstrap_overlay` is the resource lane's state overlay (see
/// [`crate::resource_bridge::region_bootstrap`]): the generated region/city states synthesized in
/// memory (cache/overlay split), plus any resized package-authored regional state from a legacy
/// declaration. It is prepared here, while the package is already open and the declaration's region
/// alias is provisioned, and mounted on the game thread at priority 950 with the package; `None`
/// means there is no state to mount, no profile drives it, or the overlay could not be proven and
/// was logged instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclaredRegionPackage {
    /// Owning mod identifier.
    pub mod_id: String,
    /// Declared region identifier from `region.toon`.
    pub region_id: String,
    /// Relative resource path as written in `region.toon`.
    pub resource: String,
    /// Package byte source: a mod-directory file (legacy) or in-memory derived bytes (Schema 4).
    pub source: DeclaredRegionPackageSource,
    /// Profile-side region state overlay to mount above the package, when one applies.
    pub bootstrap_overlay: Option<Arc<RegionBootstrapOverlay>>,
    /// Cached sync fingerprint of this package's identity, source and bootstrap overlay.
    ///
    /// Computed once when the package is registered (never per UI tick), so an unchanged tick
    /// compares this digest instead of cloning or hashing package bytes.
    pub fingerprint: [u8; 32],
}

impl DeclaredRegionPackage {
    /// Register one declared package and precompute its sync fingerprint once.
    ///
    /// `source` is the package byte source, `bootstrap_overlay` the prepared state overlay, and
    /// the fingerprint covers `mod_id`, `region_id`, the source identity (path + size/mtime for a
    /// legacy file, length + SHA-256 for in-memory bytes) and the overlay bytes. The per-tick
    /// resource sync compares these cached fingerprints and never copies or hashes package bytes.
    pub fn new(
        mod_id: impl Into<String>,
        region_id: impl Into<String>,
        resource: impl Into<String>,
        source: DeclaredRegionPackageSource,
        bootstrap_overlay: Option<Arc<RegionBootstrapOverlay>>,
    ) -> Self {
        let mod_id = mod_id.into();
        let region_id = region_id.into();
        let fingerprint =
            package_sync_fingerprint(&mod_id, &region_id, &source, bootstrap_overlay.as_ref());
        Self {
            mod_id,
            region_id,
            resource: resource.into(),
            source,
            bootstrap_overlay,
            fingerprint,
        }
    }
}

/// Cached fingerprint of one declared package (identity + source identity + overlay bytes).
fn package_sync_fingerprint(
    mod_id: &str,
    region_id: &str,
    source: &DeclaredRegionPackageSource,
    bootstrap_overlay: Option<&Arc<RegionBootstrapOverlay>>,
) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"simoder-region-package-v1\0");
    hasher.update(mod_id.as_bytes());
    hasher.update([0]);
    hasher.update(region_id.as_bytes());
    hasher.update([0]);
    match source {
        DeclaredRegionPackageSource::File(path) => {
            hasher.update([0]);
            hasher.update(path.to_string_lossy().as_bytes());
            hasher.update([0]);
            if let Ok(meta) = std::fs::symlink_metadata(path) {
                hasher.update(meta.len().to_le_bytes());
                let mtime = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or(0u64, |d| d.as_secs());
                hasher.update(mtime.to_le_bytes());
            }
        }
        DeclaredRegionPackageSource::Memory(bytes) => {
            hasher.update([1]);
            hasher.update((bytes.len() as u64).to_le_bytes());
            let digest: [u8; 32] = Sha256::digest(bytes.as_ref()).into();
            hasher.update(digest);
        }
    }
    if let Some(overlay) = bootstrap_overlay {
        hasher.update(overlay.overlay_bytes());
    }
    hasher.finalize().into()
}

/// Combined fingerprint of the declared region-package snapshot for the resource bridge.
///
/// Hashes only the per-package cached [`DeclaredRegionPackage::fingerprint`] values and the
/// process-cached host icon overlay digest: no package bytes are cloned or hashed here, so an
/// unchanged UI tick is O(packages) over fixed-size digests.
pub fn declared_packages_fingerprint(packages: &[DeclaredRegionPackage]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"simoder-region-packages-v1\0");
    for package in packages {
        hasher.update(package.fingerprint);
    }
    hasher.update(b"simoder-region-host-icons-v1\0");
    hasher.update(crate::region_engine::map_icon_art::overlay_digest());
    hasher.finalize().into()
}

/// One declared resource package awaiting its state-overlay decision.
///
/// The overlay decision reads the registry's shared-alias resolution and carries the generated
/// states from the mounted Schema 4 region (empty for legacy packages), so every declaration in the
/// pass must have registered its profiles and provisioned its aliases before any overlay is
/// prepared. Pass 1 keeps the package open in this record; pass 2
/// prepares the overlay and moves the record into [`RegionDeclarationReport::declared_packages`].
struct PendingBootstrapPackage {
    mod_id: String,
    region_id: String,
    resource: String,
    source: DeclaredRegionPackageSource,
    /// Opened package for package-authored state inspection; `None` for a Schema 4 in-memory
    /// derived package (which never carries a `08068AED` state resource).
    package: Option<Package>,
    /// Generated region/city states delivered only by the overlay (empty for legacy packages).
    generated: Vec<GeneratedState>,
    /// Explicit target sides for `generated` (the region's owning profile; `None` for legacy).
    intent: Option<BootstrapIntent>,
}

/// What one startup pass did with the enabled mods' region declarations.
///
/// The counters make the pass observable without re-reading the diagnostic log, which is what the
/// loader's call site and its regression tests assert on.
#[derive(Debug, Default, PartialEq)]
pub struct RegionDeclarationReport {
    applied: Vec<AppliedModRegion>,
    declared_templates: DeclaredRegionTemplates,
    declared_packages: Vec<DeclaredRegionPackage>,
    rejected_declarations: usize,
    skipped_duplicate_regions: usize,
    skipped_colliding_environments: usize,
    slot_map_written: bool,
    slot_map_unreadable: bool,
    failures: Vec<RegionDeclarationFailure>,
    /// Mod ids that ship a region declaration (legacy `region.toon` or schema-4 route), used by
    /// [`Self::finalize_failures`] to attribute every unapplied declaration at least generically.
    candidates: Vec<String>,
}

/// One region declaration that was refused, rejected, skipped or failed to apply.
///
/// This is the failure-state contract behind the Mods-list `Failed` reason:
/// the loader already logs each refusal with the mod id and rule; this record carries the same
/// attribution to the UI snapshot so a mod whose region did not load cannot silently look loaded.
/// `rule` is a stable `RuleId` (`schema4`) or a compact reason id (`region-declaration`,
/// `region-name`, `environment`, `region-slots`, `allocation-state`, `region-failure`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegionDeclarationFailure {
    /// Mod identifier (the Mods-list / `mods/` directory name).
    pub mod_id: String,
    /// Region name when the declaration parsed far enough to name one.
    pub region: Option<String>,
    /// Stable rule / reason id (never a formatted sentence).
    pub rule: String,
    /// Human-readable reason, bounded to [`MAX_FAILURE_MESSAGE_CHARS`] characters.
    pub message: String,
}

/// Maximum characters kept from one failure message in the report/UI reason (bounded, UTF-8 safe).
pub const MAX_FAILURE_MESSAGE_CHARS: usize = 480;

impl RegionDeclarationFailure {
    /// Construct one attributed failure, bounding the message to [`MAX_FAILURE_MESSAGE_CHARS`].
    pub fn new(mod_id: &str, region: Option<&str>, rule: &str, message: &str) -> Self {
        Self {
            mod_id: mod_id.to_string(),
            region: region.map(str::to_string),
            rule: rule.to_string(),
            message: bound_failure_message(message),
        }
    }

    /// Mod identifier that owns the failed declaration.
    pub fn mod_id(&self) -> &str {
        &self.mod_id
    }

    /// Region name, when known.
    pub fn region(&self) -> Option<&str> {
        self.region.as_deref()
    }

    /// Stable rule / reason id.
    pub fn rule(&self) -> &str {
        &self.rule
    }

    /// Bounded human-readable message.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// One-line UI reason: `[rule] region 'x': message` / `[rule] message`.
    pub fn reason(&self) -> String {
        let body = match &self.region {
            Some(region) => format!("[{}] region '{region}': {}", self.rule, self.message),
            None => format!("[{}] {}", self.rule, self.message),
        };
        bound_failure_message(&body)
    }
}

/// Bound a failure message to [`MAX_FAILURE_MESSAGE_CHARS`] characters (UTF-8 safe, `…` suffix).
pub fn bound_failure_message(message: &str) -> String {
    let trimmed = message.trim();
    if trimmed.chars().count() <= MAX_FAILURE_MESSAGE_CHARS {
        return trimmed.to_string();
    }
    let mut out: String = trimmed
        .chars()
        .take(MAX_FAILURE_MESSAGE_CHARS - 1)
        .collect();
    out.push('…');
    out
}

impl RegionDeclarationReport {
    /// Regions that are registered for this run, in enabled-mod order.
    pub fn applied(&self) -> &[AppliedModRegion] {
        &self.applied
    }

    /// Declared region templates resolved from this pass, for the fresh-city fallback.
    ///
    /// The table is empty when no enabled region mod ships a resolvable resource package, so the
    /// loader keeps resolving city environments from saved state only.
    pub fn declared_templates(&self) -> &DeclaredRegionTemplates {
        &self.declared_templates
    }

    /// Validated `.package` archives declared in `region.toon -> resources[]` to mount into
    /// `IResourceManager` directly from each mod directory.
    pub fn declared_packages(&self) -> &[DeclaredRegionPackage] {
        &self.declared_packages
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

    /// Attributed region failures / skipped declarations for the Mods list.
    ///
    /// Ordered by the first refusal; includes explicit per-mod records (rejected `region.toon`,
    /// duplicate region, colliding environment, schema-4 failed mod/region) plus one generic
    /// `region-declaration` entry for any region-declaring mod that was not applied and has no
    /// specific record yet. Never empty for a mod whose region declaration did not load.
    pub fn failures(&self) -> &[RegionDeclarationFailure] {
        &self.failures
    }

    fn record_failure(&mut self, mod_id: &str, region: Option<&str>, rule: &str, message: &str) {
        self.failures
            .push(RegionDeclarationFailure::new(mod_id, region, rule, message));
    }

    /// Attribute every region-declaring mod that did not end up applied and has no record yet to a
    /// generic `region-declaration` failure (bounded; the named reason stays in the mod log).
    fn finalize_failures(&mut self) {
        let applied_mods: Vec<String> = self
            .applied
            .iter()
            .map(|applied| applied.mod_id.clone())
            .collect();
        let recorded: Vec<String> = self.failures.iter().map(|f| f.mod_id.clone()).collect();
        let candidates = self.candidates.clone();
        for mod_id in &candidates {
            if applied_mods.iter().any(|applied| applied == mod_id) {
                continue;
            }
            if recorded.iter().any(|recorded| recorded == mod_id) {
                continue;
            }
            self.record_failure(
                mod_id,
                None,
                "region-declaration",
                "region declaration was not applied; see the mod log for the named reason",
            );
        }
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
/// Discover, assign, mount and apply every enabled mod's region declaration, then attribute every
/// unapplied declaration in [`RegionDeclarationReport::failures`].
///
/// Thin wrapper over the per-pass implementation: the pass keeps its fail-closed early returns;
/// this wrapper finalizes the failure records so callers (loader logs, Mods list) always see a
/// named entry for each region-declaring mod that did not end up applied.
pub fn load_and_apply_region_declarations(
    mods: &[EnrolledModDirectory],
    runtime_state_dir: &Path,
    registry: &RegionEnvironmentRegistry,
    logs: &DiagnosticLogPipeline,
    timestamp_ms: u64,
) -> RegionDeclarationReport {
    let mut report = load_and_apply_region_declarations_inner(
        mods,
        runtime_state_dir,
        registry,
        logs,
        timestamp_ms,
    );
    report.finalize_failures();
    report
}

fn load_and_apply_region_declarations_inner(
    mods: &[EnrolledModDirectory],
    runtime_state_dir: &Path,
    registry: &RegionEnvironmentRegistry,
    logs: &DiagnosticLogPipeline,
    timestamp_ms: u64,
) -> RegionDeclarationReport {
    registry.record_runtime_state_dir(runtime_state_dir);
    let mut report = RegionDeclarationReport::default();

    // Boot ordering for the shared control-map render-target family: the engine's
    // render-target-manager loop runs on the game thread as soon as the D3D9 device exists,
    // concurrently with this worker thread. Publish the declared side from the cheap `city.toml`
    // extent pre-scan before the declaration pass's validation and package synthesis (which is
    // what makes the pass slow), so the first loop creates the control family at the declared side
    // instead of the Vanilla default. The authoritative validation and profile registration below
    // re-publish the same side; a declaration that cannot be pre-read fails closed to the current
    // side (the device-creation gate logs if the side never resolves).
    let declared_city_sides = schema4_declared_city_sides(mods);
    let declared_reference = declared_city_sides
        .iter()
        .copied()
        .max()
        .unwrap_or(0)
        .max(super::profile::VANILLA_CITY_SIDE_METERS);
    registry.pre_publish_declared_control_map_rt_side(declared_reference);
    if declared_city_sides.is_empty()
        && mods
            .iter()
            .any(|enrolled| matches!(detect_mod_route(&enrolled.directory), ModRoute::Schema4))
    {
        log_loader(
            logs,
            timestamp_ms,
            LogLevel::Warning,
            "control-map-rt: no Schema 4 city extent could be pre-read before device creation; \
             keeping the current side (fail closed)",
        );
    }

    let mut declared: Vec<(&EnrolledModDirectory, RegionDeclarationDocument)> = Vec::new();
    let mut owners_by_region: Vec<(String, String)> = Vec::new();
    let mut owners_by_environment: Vec<(u64, String, String)> = Vec::new();
    // Schema 4 mods are collected in enrolled (activation) order and prepared in one batch after
    // the legacy declarations so a failure on either path never aborts the other.
    let mut schema4_mods: Vec<&EnrolledModDirectory> = Vec::new();

    for enrolled in mods {
        match detect_mod_route(&enrolled.directory) {
            ModRoute::Schema4 => {
                report.candidates.push(enrolled.mod_id.clone());
                schema4_mods.push(enrolled);
                continue;
            }
            ModRoute::Neither => {
                log_mod(
                    logs,
                    timestamp_ms,
                    &enrolled.mod_id,
                    LogLevel::Debug,
                    &format!("ships no {REGION_DECLARATION_FILE_NAME}; no region is declared"),
                );
                continue;
            }
            ModRoute::Legacy => {}
        }
        let document = match load_region_declaration(&enrolled.directory) {
            Ok(Some(document)) => {
                report.candidates.push(enrolled.mod_id.clone());
                document
            }
            Ok(None) => {
                log_mod(
                    logs,
                    timestamp_ms,
                    &enrolled.mod_id,
                    LogLevel::Debug,
                    &format!("ships no {REGION_DECLARATION_FILE_NAME}; no region is declared"),
                );
                continue;
            }
            Err(error) => {
                report.candidates.push(enrolled.mod_id.clone());
                report.rejected_declarations += 1;
                let message = format!("rejected {REGION_DECLARATION_FILE_NAME}: {error}");
                report.record_failure(&enrolled.mod_id, None, "region-declaration", &message);
                log_mod(
                    logs,
                    timestamp_ms,
                    &enrolled.mod_id,
                    LogLevel::Warning,
                    &message,
                );
                continue;
            }
        };

        let region_id = document.region_id().to_string();
        if !is_persistable_region_id(&region_id) {
            report.rejected_declarations += 1;
            report.record_failure(
                &enrolled.mod_id,
                Some(&region_id),
                "region-id",
                &format!("region id '{region_id}' cannot be stored in {REGION_SLOTS_FILE_NAME}; declaration skipped"),
            );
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
            report.record_failure(
                &enrolled.mod_id,
                Some(&region_id),
                "region-name",
                &format!("region '{region_id}' is already declared by mod '{first_mod}'; declaration skipped"),
            );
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
                colliding_environment =
                    Some((city.environment(), owner_mod.clone(), owner_region.clone()));
                break;
            }
        }
        if let Some((environment, owner_mod, owner_region)) = colliding_environment {
            report.skipped_colliding_environments += 1;
            report.record_failure(
                &enrolled.mod_id,
                Some(&region_id),
                "environment",
                &format!(
                    "city environment {environment} (0x{environment:08X}) is already driven by region '{owner_region}' of mod '{owner_mod}'"
                ),
            );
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
    if declared.is_empty() && schema4_mods.is_empty() {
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

    // Pass 1 keeps the opened packages in this list; pass 2 prepares their bootstrap overlays only
    // after every declaration in the pass has registered its profile and provisioned its alias, so
    // a shared donor alias is seen as shared by the first region too.
    let mut pending_bootstrap_packages: Vec<PendingBootstrapPackage> = Vec::new();
    for ((enrolled, document), assignment) in declared.iter().zip(&assignments) {
        match apply_region(
            registry,
            &mut slots,
            &enrolled.mod_id,
            document.declaration(),
        ) {
            Ok(region) => {
                registry.clear_pending_reload(&enrolled.mod_id);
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
                // State the data-raster contract the authored package must meet, once per city,
                // from the policy owner. Declared sizes were already
                // validated at parse time; this line is what an author compares a package against.
                for city in region.cities() {
                    log_mod(
                        logs,
                        timestamp_ms,
                        &enrolled.mod_id,
                        LogLevel::Info,
                        &format!(
                            "city '{}' environment {}: {}",
                            city.box_id(),
                            city.environment(),
                            city.raster_resolutions().log_line()
                        ),
                    );
                }
                declare_mod_templates(
                    enrolled,
                    document,
                    registry,
                    &mut report.declared_templates,
                    &mut pending_bootstrap_packages,
                    logs,
                    timestamp_ms,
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
                    &format!("failed applying region '{}': {error}", document.region_id()),
                );
            }
        }
    }

    // A declaration pass replaces the custom-template claim-rating overlay; an empty pass leaves no
    // stale rows behind for the UI bridge to inject.
    crate::region_engine::claim_ratings::global_claim_ratings()
        .lock()
        .clear();
    if !schema4_mods.is_empty() {
        apply_schema4_batch(
            &schema4_mods,
            runtime_state_dir,
            &sidecar_path,
            &mut slots,
            registry,
            logs,
            timestamp_ms,
            &mut report,
            &mut pending_bootstrap_packages,
        );
    }

    // Pass 2: every declaration has registered its profiles and provisioned its region aliases, so
    // `prepare_region_bootstrap_overlay` sees the final shared-alias ownership and never upscales a
    // state to a profile of another region.
    for pending in pending_bootstrap_packages {
        let bootstrap_overlay = prepare_bootstrap_overlay(
            &pending.mod_id,
            &pending.resource,
            pending.package.as_ref(),
            &pending.generated,
            pending.intent.as_ref(),
            registry,
            logs,
            timestamp_ms,
        );
        report.declared_packages.push(DeclaredRegionPackage::new(
            pending.mod_id,
            pending.region_id,
            pending.resource,
            pending.source,
            bootstrap_overlay,
        ));
    }

    report
}

/// Prepare and apply the Schema 4 mod batch.
///
/// The global allocation state merges the `region_slots.toon` sidecar (already updated by the legacy
/// declarations above) with the env/uid/box pins from `allocation-state.toon`. One
/// `prepare_schema4_mods` call allocates + synthesizes every valid schema-4 region in enrolled order;
/// each mounted region is published to its derived cache, adapted to a `RegionDeclaration`, seeded
/// with its allocated slot and applied through the existing `apply_region` path. Failures are logged
/// and counted; they never abort sibling regions or the legacy path. Pins are persisted atomically
/// (changed-only), the slot sidecar per its existing policy.
#[allow(clippy::too_many_arguments)]
fn apply_schema4_batch(
    enrolled_mods: &[&EnrolledModDirectory],
    runtime_state_dir: &Path,
    sidecar_path: &Path,
    slots: &mut RegionSlotMap,
    registry: &RegionEnvironmentRegistry,
    logs: &DiagnosticLogPipeline,
    timestamp_ms: u64,
    report: &mut RegionDeclarationReport,
    pending_bootstrap_packages: &mut Vec<PendingBootstrapPackage>,
) {
    let allocation_path = runtime_state_dir.join(ALLOCATION_STATE_FILE_NAME);
    let loaded_pins = match load_allocation_state(&allocation_path) {
        Ok(Some(state)) => state,
        Ok(None) => AllocationState::default(),
        Err(error) => {
            log_loader(
                logs,
                timestamp_ms,
                LogLevel::Error,
                &format!(
                    "failed reading {ALLOCATION_STATE_FILE_NAME}: {error}; no schema-4 region is applied"
                ),
            );
            report.rejected_declarations += enrolled_mods.len();
            return;
        }
    };
    // Region-list slots are owned by the sidecar; env/uid/box pins come from allocation-state.toon.
    let mut state = loaded_pins.clone();
    state.region_slots = slots
        .assignments()
        .map(|(region, slot)| (region.to_string(), slot))
        .collect();
    let inputs: Vec<Schema4MountInput<'_>> = enrolled_mods
        .iter()
        .enumerate()
        .map(|(index, enrolled)| Schema4MountInput {
            mod_root: &enrolled.directory,
            activation_order: index as u32,
        })
        .collect();
    let plan = prepare_schema4_mods(&inputs, &state);

    // Log the machine-readable plan lines: info for the summary/mounted lines, warning for
    // failures/conflicts; lines naming a mod are attributed to it.
    for line in &plan.logs {
        let info = line.starts_with("schema4-mount ") || line.contains("schema4-region-mounted");
        let level = if info {
            LogLevel::Info
        } else {
            LogLevel::Warning
        };
        match schema4_log_mod(line) {
            Some(mod_id) => log_mod(logs, timestamp_ms, mod_id, level, line),
            None => log_loader(logs, timestamp_ms, level, line),
        }
    }
    for failed_mod in &plan.failed_mods {
        report.rejected_declarations += 1;
        report.record_failure(
            &failed_mod.mod_id,
            None,
            failed_mod.rule.as_str(),
            &format!("{}: {}", failed_mod.location, failed_mod.message),
        );
    }
    for failed in &plan.failed {
        match &failed.failure {
            RegionFailure::Allocation(conflict) => match conflict.kind {
                ConflictKind::Environment { .. } => report.skipped_colliding_environments += 1,
                ConflictKind::RegionName { .. } => report.skipped_duplicate_regions += 1,
                _ => report.rejected_declarations += 1,
            },
            _ => report.rejected_declarations += 1,
        }
        match &failed.failure {
            RegionFailure::Validation(rejection) => report.record_failure(
                &failed.mod_id,
                Some(&failed.region_id),
                rejection.rule().as_str(),
                &format!("{}: {}", rejection.location(), rejection.message()),
            ),
            _ => report.record_failure(
                &failed.mod_id,
                Some(&failed.region_id),
                "region-failure",
                failed.log_line.trim(),
            ),
        }
    }

    let before = slots.to_text();
    let mut applied_regions: Vec<String> = Vec::new();
    for mounted in &plan.mounted {
        super::region_upgrade_host::record_mounted_baseline(mounted);
        let Some(enrolled) = enrolled_mods
            .iter()
            .find(|enrolled| enrolled.mod_id == mounted.mod_id)
        else {
            report.rejected_declarations += 1;
            continue;
        };
        let mods_directory = enrolled
            .directory
            .parent()
            .unwrap_or_else(|| Path::new("."));
        if let Err(error) = write_mounted_region_cache(mods_directory, mounted) {
            log_mod(
                logs,
                timestamp_ms,
                &enrolled.mod_id,
                LogLevel::Warning,
                &format!(
                    "schema4 region '{}' was not applied: derived-cache write failed: {error}",
                    mounted.region_id
                ),
            );
            report.rejected_declarations += 1;
            continue;
        }
        let region_mod = match load_region_mod(&enrolled.directory) {
            Ok(region_mod) => region_mod,
            Err(error) => {
                log_mod(
                    logs,
                    timestamp_ms,
                    &enrolled.mod_id,
                    LogLevel::Warning,
                    &format!(
                        "schema4 region '{}' was not applied: region source reload failed: {error}",
                        mounted.region_id
                    ),
                );
                report.rejected_declarations += 1;
                continue;
            }
        };
        let Some(source) = region_mod
            .valid_regions()
            .find(|region| region.name == mounted.region_id)
        else {
            report.rejected_declarations += 1;
            continue;
        };
        let declaration = match region_declaration(source, mounted) {
            Ok(declaration) => declaration,
            Err(error) => {
                log_mod(
                    logs,
                    timestamp_ms,
                    &enrolled.mod_id,
                    LogLevel::Warning,
                    &format!(
                        "schema4 region '{}' was not applied: declaration adapter failed: {error}",
                        mounted.region_id
                    ),
                );
                report.rejected_declarations += 1;
                continue;
            }
        };
        // Seed the allocated slot; the applied slot MUST equal `MountedRegion.slot`.
        let seeded = match slots.assign(&mounted.region_id, Some(mounted.slot)) {
            Ok((slot, outcome)) if slot == mounted.slot => outcome,
            Ok((slot, _)) => {
                log_mod(
                    logs,
                    timestamp_ms,
                    &enrolled.mod_id,
                    LogLevel::Warning,
                    &format!(
                        "schema4 region '{}' was not applied: allocated slot {} conflicts with                          slot {slot} already held",
                        mounted.region_id, mounted.slot
                    ),
                );
                report.rejected_declarations += 1;
                continue;
            }
            Err(error) => {
                log_mod(
                    logs,
                    timestamp_ms,
                    &enrolled.mod_id,
                    LogLevel::Warning,
                    &format!(
                        "schema4 region '{}' was not applied: slot {} cannot be reserved: {error}",
                        mounted.region_id, mounted.slot
                    ),
                );
                report.rejected_declarations += 1;
                continue;
            }
        };
        match apply_region(registry, slots, &enrolled.mod_id, &declaration) {
            Ok(region) => {
                registry.clear_pending_reload(&enrolled.mod_id);
                for mounted_city in &mounted.cities {
                    if let Some(source_city) = source
                        .cities
                        .iter()
                        .find(|candidate| candidate.name == mounted_city.city)
                    {
                        registry.set_declared_city_raster_class(
                            &enrolled.mod_id,
                            u64::from(mounted_city.environment),
                            (source_city.raster_width, source_city.raster_height),
                        );
                    }
                }
                log_mod(
                    logs,
                    timestamp_ms,
                    &enrolled.mod_id,
                    LogLevel::Info,
                    &format!(
                        "applied schema-4 region '{}' on slot {} with {} cities",
                        region.region_id(),
                        region.slot(),
                        region.cities().len()
                    ),
                );
                let resource = match simoder_mods::schema4::derived_cache_label(mounted) {
                    Ok(label) => label,
                    Err(error) => {
                        log_mod(
                            logs,
                            timestamp_ms,
                            &enrolled.mod_id,
                            LogLevel::Warning,
                            &format!(
                                "schema4 region '{}' derived cache label failed: {error}",
                                mounted.region_id
                            ),
                        );
                        String::new()
                    }
                };
                let intent = bootstrap_intent(mounted, source);
                declare_schema4_template(
                    &enrolled.mod_id,
                    mounted,
                    intent.region_side,
                    registry,
                    &mut report.declared_templates,
                    logs,
                    timestamp_ms,
                );
                publish_claim_ratings(&enrolled.mod_id, mounted, source, logs, timestamp_ms);
                pending_bootstrap_packages.push(PendingBootstrapPackage {
                    mod_id: enrolled.mod_id.clone(),
                    region_id: mounted.region_id.clone(),
                    resource,
                    source: DeclaredRegionPackageSource::Memory(Arc::from(
                        mounted.package.as_slice(),
                    )),
                    // The derived package is mounted from memory and its receipt already proved
                    // that no `08068AED` state resource is present; only generated states overlay.
                    package: None,
                    generated: mounted.states.clone(),
                    intent: Some(intent),
                });
                report.applied.push(AppliedModRegion {
                    mod_id: enrolled.mod_id.clone(),
                    region,
                    outcome: seeded,
                });
                applied_regions.push(mounted.region_id.clone());
            }
            Err(error) => {
                // Only a slot from this pass: a map that was used before keeps its numbers, which
                // its saved cities depend on.
                if !state.region_slots.contains_key(&mounted.region_id) {
                    let _ = slots.release(&mounted.region_id);
                }
                report.rejected_declarations += 1;
                log_mod(
                    logs,
                    timestamp_ms,
                    &enrolled.mod_id,
                    LogLevel::Warning,
                    &format!(
                        "failed applying schema-4 region '{}': {error}",
                        mounted.region_id
                    ),
                );
            }
        }
    }

    // Slot sidecar: write only when the schema-4 seeding changed the map.
    let after = slots.to_text();
    if after != before {
        match write_atomic(sidecar_path, after.as_bytes()) {
            Ok(()) => report.slot_map_written = true,
            Err(error) => log_loader(
                logs,
                timestamp_ms,
                LogLevel::Error,
                &format!("failed writing {REGION_SLOTS_FILE_NAME}: {error}"),
            ),
        }
    }

    // Persist new env/uid/box pins for applied regions only (changed-only, deterministic TOON). A
    // region that could not be applied goes back to the pins it had before this pass.
    let mut persisted = plan.state.clone();
    for region in plan.allocation.active_regions() {
        if !applied_regions.contains(&region.region) {
            let prefix = format!("{}/", region.region);
            for (pins, loaded) in [
                (&mut persisted.environments, &loaded_pins.environments),
                (&mut persisted.city_uids, &loaded_pins.city_uids),
                (&mut persisted.box_slots, &loaded_pins.box_slots),
            ] {
                pins.retain(|key, _| !key.starts_with(&prefix) || loaded.contains_key(key));
            }
        }
    }
    match (
        encode_allocation_state(&persisted),
        encode_allocation_state(&loaded_pins),
    ) {
        (Ok(next_text), Ok(loaded_text)) if next_text != loaded_text => {
            if let Err(error) = write_allocation_state(&allocation_path, &persisted) {
                log_loader(
                    logs,
                    timestamp_ms,
                    LogLevel::Error,
                    &format!("failed writing {ALLOCATION_STATE_FILE_NAME}: {error}"),
                );
            }
        }
        (Ok(_), Ok(_)) => {}
        (Err(error), _) | (_, Err(error)) => log_loader(
            logs,
            timestamp_ms,
            LogLevel::Error,
            &format!("failed encoding {ALLOCATION_STATE_FILE_NAME}: {error}"),
        ),
    }
}

/// Extract the owning mod id from a `schema4-*` line (`mod=<id>` or `region=<mod>:<region>`).
fn schema4_log_mod(line: &str) -> Option<&str> {
    for token in line.split_whitespace() {
        if let Some(mod_id) = token.strip_prefix("mod=") {
            return Some(mod_id);
        }
        if let Some(rest) = token.strip_prefix("region=") {
            return rest.split(':').next().filter(|mod_id| !mod_id.is_empty());
        }
    }
    None
}

/// Resolve one applied declaration's `template name → city site → environment` rows.
///
/// A fresh city has no saved state to read an environment from, so the loader resolves the
/// environment the declaring mod's own region package bakes and keeps it for the city-load
/// decision. Every failure is attributed and fail-closed: the
/// declaration stays applied, it just cannot activate a profile without a readable save.
fn declare_mod_templates(
    enrolled: &EnrolledModDirectory,
    document: &RegionDeclarationDocument,
    registry: &RegionEnvironmentRegistry,
    templates: &mut DeclaredRegionTemplates,
    pending_bootstrap_packages: &mut Vec<PendingBootstrapPackage>,
    logs: &DiagnosticLogPipeline,
    timestamp_ms: u64,
) {
    for resource in document.declaration().resources() {
        if !resource.to_ascii_lowercase().ends_with(".package") {
            continue;
        }
        let path = enrolled.directory.join(resource);
        let package = match open_declared_package(&enrolled.directory, &path) {
            Ok(package) => package,
            Err(reason) => {
                log_mod(
                    logs,
                    timestamp_ms,
                    &enrolled.mod_id,
                    LogLevel::Debug,
                    &format!(
                        "declared region resource '{resource}' cannot provide declared templates \
                         for fresh-city activation: {reason}"
                    ),
                );
                continue;
            }
        };
        declare_package_templates(
            &enrolled.mod_id,
            resource,
            &package,
            registry,
            templates,
            logs,
            timestamp_ms,
        );
        pending_bootstrap_packages.push(PendingBootstrapPackage {
            mod_id: enrolled.mod_id.clone(),
            region_id: document.region_id().to_string(),
            resource: resource.clone(),
            source: DeclaredRegionPackageSource::File(path),
            package: Some(package),
            generated: Vec::new(),
            intent: None,
        });
    }
}

/// Resolve one package's region templates and provision region-environment aliases.
///
/// Legacy `region.toon` packages bake templates in their template metadata; this reads that
/// metadata via [`template_environments`]. A package without readable template metadata only
/// loses the fresh-city fallback (Debug line, fail-closed); Schema 4 regions declare their rows
/// from the mounted allocation state instead (`declare_schema4_template`).
#[allow(clippy::too_many_arguments)]
fn declare_package_templates(
    mod_id: &str,
    resource: &str,
    package: &Package,
    registry: &RegionEnvironmentRegistry,
    templates: &mut DeclaredRegionTemplates,
    logs: &DiagnosticLogPipeline,
    timestamp_ms: u64,
) {
    let resolved = match template_environments(package) {
        Ok(resolved) => resolved,
        Err(error) => {
            log_mod(
                logs,
                timestamp_ms,
                mod_id,
                LogLevel::Debug,
                &format!(
                    "declared region resource '{resource}' cannot provide declared templates \
                     for fresh-city activation: {error}"
                ),
            );
            Vec::new()
        }
    };
    for template in resolved {
        let cities: Vec<(u32, u32)> = template
            .cities
            .iter()
            .map(|city| (city.site, city.environment))
            .collect();
        match templates.declare(mod_id, &template.name, &cities, registry) {
            Ok(()) => {
                // The region group in the template's regional site `0` state is the
                // environment a cold `loadGame` reads for the region state itself; alias it
                // onto the city profile so the instance gate accepts either id and a
                // genuinely foreign state still replays retail.
                for city in &template.cities {
                    if let Err(reason) = registry.provision_environment_alias(
                        mod_id,
                        u64::from(city.environment),
                        u64::from(template.region),
                    ) {
                        log_mod(
                            logs,
                            timestamp_ms,
                            mod_id,
                            LogLevel::Warning,
                            &format!(
                                "declared region template '{}' cannot provision its region \
                                 environment 0x{:08X} for city environment 0x{:08X}: {reason}",
                                template.name, template.region, city.environment
                            ),
                        );
                    }
                }
                log_mod(
                    logs,
                    timestamp_ms,
                    mod_id,
                    LogLevel::Debug,
                    &format!(
                        "declared region template '{}' resolves {} city environment(s) for \
                         fresh-city activation",
                        template.name,
                        cities.len()
                    ),
                );
            }
            Err(rejection @ TemplateDeclareRejection::Duplicate { .. }) => log_mod(
                logs,
                timestamp_ms,
                mod_id,
                LogLevel::Warning,
                &format!(
                    "region template '{}' is not used for fresh-city activation: {}",
                    template.name,
                    rejection.describe()
                ),
            ),
            Err(TemplateDeclareRejection::UnregisteredEnvironment { environment }) => log_mod(
                logs,
                timestamp_ms,
                mod_id,
                LogLevel::Debug,
                &format!(
                    "region template '{}' is not used for fresh-city activation: no registered \
                     profile for city environment {environment} (0x{environment:08X})",
                    template.name
                ),
            ),
        }
    }
}

/// Prepare the profile-side bootstrap overlay for one already-opened region package.
///
/// With the declaration's region alias now provisioned, replace the package's authored regional
/// site-0 state with a profile-side one so the create-region flow copies a state the region
/// instance's `cEcoMap::Read` accepts. The package is mounted unchanged
/// when this cannot be proven, so nothing unverified is ever served.
#[allow(clippy::too_many_arguments)]
fn prepare_bootstrap_overlay(
    mod_id: &str,
    resource: &str,
    package: Option<&Package>,
    generated: &[GeneratedState],
    intent: Option<&BootstrapIntent>,
    registry: &RegionEnvironmentRegistry,
    logs: &DiagnosticLogPipeline,
    timestamp_ms: u64,
) -> Option<Arc<RegionBootstrapOverlay>> {
    // With the declaration's region alias now provisioned, replace the package's authored
    // regional site-0 state with a profile-side one so the create-region flow copies a state
    // the region instance's `cEcoMap::Read` accepts. The package is
    // mounted unchanged when this cannot be proven, so nothing unverified is ever served.
    match prepare_region_bootstrap_overlay(package, registry, generated, intent) {
        Ok(None) => None,
        Ok(Some(overlay)) => {
            log_mod(
                logs,
                timestamp_ms,
                mod_id,
                LogLevel::Info,
                &format!(
                    "declared region resource '{resource}' prepares a region-bootstrap overlay \
                     (priority 950): {}",
                    overlay.describe()
                ),
            );
            Some(Arc::new(overlay))
        }
        Err(error) => {
            log_mod(
                logs,
                timestamp_ms,
                mod_id,
                LogLevel::Warning,
                &format!(
                    "declared region resource '{resource}' keeps its package states: \
                     the region-bootstrap overlay cannot be proven ({error})"
                ),
            );
            None
        }
    }
}

/// Build the explicit target-side intent for a mounted Schema 4 region's generated states.
///
/// The region's owning profile is the city profile whose extent equals the region extent, else the
/// common city profile when every city shares one profile (a uniform single-profile region), else
/// the largest declared city profile (a mixed-size region, see [`region_site0_side`]); each
/// generated city state targets its allocated city's own profile `eco_side`.
fn bootstrap_intent(mounted: &MountedRegion, source: &RegionSource) -> BootstrapIntent {
    let region_environment = RetailTemplate::for_region(&mounted.region_id).region_group();
    let city_sides: Vec<(u32, u32)> = mounted
        .cities
        .iter()
        .filter_map(|city| {
            let source_city = source
                .cities
                .iter()
                .find(|candidate| candidate.name == city.city)?;
            Some((city.environment, source_city.profile().eco_side()))
        })
        .collect();
    let region_side = region_site0_side(source);
    BootstrapIntent::new(region_environment, region_side, city_sides)
}

/// Target `eco_side` of a region's generated regional site-0 state.
///
/// The region alias resolves the regional site-0 state for the region's cities; the region's
/// owning profile is the city profile whose extent equals the region extent (single-city or
/// same-size region), else the common profile when every city shares one profile. For a
/// **mixed-size** region (for example the 32 km Poznań region with 2/4/8 km cities):
///
/// - when a 2 km (128-side) city profile is present, the regional site-0 state keeps the retail
///   **128-side** layout and the region alias is provisioned on every city profile. The native 3D
///   region view renders the authored roads, ramps, rail and bridges from the EcoPathSet only for
///   this retail region layout; upscaling the site-0 state to a city profile side (512) made the
///   region view show terrain and plots but no transport. The shared-alias site-0 read
///   ([`RegionEnvironmentRegistry::prepare_shared_alias_site_state`]) opens the 128 layout through
///   a matching 2 km profile even while a larger city profile is active; the next accepted city
///   environment restores the city profile.
/// - without a 2 km profile, the site-0 state binds to the **largest** declared city profile so
///   the synthesized region unit table and EcoPathSet survive the required profile-side resize
///   (not rebuilt empty by the engine). A mixed region whose largest profile is too large to
///   resize (see [`prepare_region_bootstrap_overlay`]) is refused there.
pub(crate) fn region_site0_side(source: &RegionSource) -> u32 {
    if let Some(city) = source.cities.iter().find(|city| {
        city.width_meters == source.width_meters && city.height_meters == source.height_meters
    }) {
        return city.profile().eco_side();
    }
    let mut sides = source.cities.iter().map(|city| city.profile().eco_side());
    let Some(first) = sides.next() else {
        return 128;
    };
    let mut largest = first;
    let mut uniform = true;
    for side in sides {
        uniform &= side == first;
        largest = largest.max(side);
    }
    if uniform {
        return first;
    }
    // Mixed sizes: keep the retail 128 region layout when a 2 km city supplies the matching
    // profile; the shared-alias read opens it without upscaling and keeps 3D region-view
    // transport rendering intact. Regions without a 2 km city still need the largest profile.
    if source
        .cities
        .iter()
        .any(|city| city.profile().eco_side() == 128)
    {
        128
    } else {
        largest
    }
}

/// Restore stale, transport-less saved regional site-0 states from the generated `128`-side state.
///
/// A mixed-size region whose generated regional site-0 state keeps the retail `128 x 128` layout
/// can be rewritten by the engine's own save at the active larger city profile: the saved
/// `<region>/0/state_file_*.egb` then carries profile-side maps with **no units and no paths**, so
/// the region's transport is lost from the next load on. This pass is called after the declaration
/// pass has prepared every region-bootstrap overlay and before any region is read: it extracts each
/// declared region's generated retail `128`-side regional site-0 state from its overlay and hands
/// it to [`repair_stale_site0_states`], which replaces only a stale, transport-less saved rewrite.
///
/// A `128`-side saved state, a profile-side save that still carries transport (an older build's
/// state), a region without a generated `128`-side state, a package without an overlay, retail and
/// a `None` save root are all left untouched. The returned report's [`Site0RepairReport::log_lines`]
/// are path-free diagnostics for the loader log.
pub fn repair_stale_region_site0_states(
    save_root: Option<&Path>,
    packages: &[DeclaredRegionPackage],
) -> Site0RepairReport {
    let Some(save_root) = save_root else {
        return Site0RepairReport::default();
    };
    let generated: Vec<GeneratedSite0State> =
        packages.iter().filter_map(generated_site0_state).collect();
    repair_stale_site0_states(save_root, &generated)
}

/// The generated retail `128`-side regional site-0 state a declared package's overlay carries.
fn generated_site0_state(package: &DeclaredRegionPackage) -> Option<GeneratedSite0State> {
    let overlay = package.bootstrap_overlay.as_ref()?;
    let retail = RetailTemplate::for_region(&package.region_id);
    let resource = retail.region_state();
    let memory = MemoryPackage::parse(overlay.overlay_bytes()).ok()?;
    let entry = memory.entry(ResourceId {
        type_id: resource.type_id,
        group: resource.group,
        instance: resource.instance,
    })?;
    let packed = memory.read_raw(entry).ok()?.to_vec();
    Some(GeneratedSite0State {
        environment: retail.region_group(),
        packed,
    })
}

/// Record the raw custom-template claim data for one applied Schema 4 region for Base UI.
///
/// The claimed-template row is built from the same mount data the fresh-city template row uses:
/// the region template name ([`RetailTemplate::for_region`], the `kRegionalDefaultCityInfo` key),
/// the allocated city uids ([`MountedRegion::cities`]) and the authored city locale keys plus the
/// documented deposit-mask `0..=3` projection (`simoder_mods::schema4::CityDeposits::claim_ratings`),
/// the ADR-0004 icon footprint and the region-derived rail/shipping access
/// ([`crate::region_engine::claim_ratings::city_transport_access`]).
/// A city whose validated source row cannot be joined is skipped; when no city joins (or the
/// template name is unusable) the row fails closed and the claim popup keeps the retail "no stub"
/// behaviour. The rejection for caps/duplicates is logged and leaves the registry unchanged.
fn publish_claim_ratings(
    mod_id: &str,
    mounted: &MountedRegion,
    source: &RegionSource,
    logs: &DiagnosticLogPipeline,
    timestamp_ms: u64,
) {
    let template = RetailTemplate::for_region(&mounted.region_id);
    let template_name = template.template();
    let access = crate::region_engine::claim_ratings::city_transport_access(source);
    let record = crate::region_engine::claim_ratings::build_template_record(
        template_name,
        &source.level_name_key,
        &source.level_description_key,
        mounted.cities.iter().filter_map(|mounted_city| {
            let city = source
                .cities
                .iter()
                .find(|city| city.name == mounted_city.city)?;
            let (icon_width_fraction, icon_height_fraction) =
                crate::region_engine::map_icon_scale::city_footprint(
                    city.width_meters,
                    city.height_meters,
                    source.width_meters,
                    source.height_meters,
                );
            Some((
                mounted_city.city_uid,
                city.name_key.as_str(),
                city.description_key.as_str(),
                city.deposit_amounts.claim_ratings(),
                icon_width_fraction,
                icon_height_fraction,
                city.width_meters.max(city.height_meters),
                access.get(&city.name).copied().unwrap_or_default(),
            ))
        }),
    );
    let Some(record) = record else {
        log_mod(
            logs,
            timestamp_ms,
            mod_id,
            LogLevel::Debug,
            &format!("claim data for template '{template_name}' skipped: no joinable city rows"),
        );
        return;
    };
    if let Err(rejection) = crate::region_engine::claim_ratings::global_claim_ratings()
        .lock()
        .insert(record)
    {
        log_mod(
            logs,
            timestamp_ms,
            mod_id,
            LogLevel::Warning,
            &format!(
                "claim data for template '{template_name}' skipped: {}",
                rejection.describe()
            ),
        );
    }
}

/// Declare the Schema 4 fresh-city template row for one mounted region.
///
/// Schema 4 packages carry the declaration JSON as their metadata, not the retail region-template
/// metadata [`template_environments`] reads, so the template row is built from the pinned Schema 4
/// identity mapping instead:
/// - **template display name** = [`RetailTemplate::template`] (the region name as authored; T5b-1
///   policy; there is no separate template display-name field in `region.toml` and the localized
///   UI name lives in the locale table);
/// - **city sites** = the allocated [`MountedCity::city_uid`] values (the `<cityUid>` save-directory
///   identity the legacy templates also use, e.g. `1026` in the shipped package);
/// - **city environments** = the allocated [`MountedCity::environment`] values (already registered
///   by [`apply_region`] before this is called, so [`DeclaredRegionTemplates::declare`] can only
///   keep rows whose profile is live);
/// - **region environment alias** = [`RetailTemplate::region_group`]: the environment word the
///   synthesized regional site-0 EGB declares and the same region group the template's F0/ED
///   tiles, region props and region descriptor carry (`0x6BEC5DFF` for the shipped identity; a
///   distinct derived group per Schema 4 region, so concurrently installed regions never share a
///   region-scope TGI or alias).
///
/// The alias is provisioned only on the city profile that owns the regional site-0 state
/// (`region_side`, from [`region_site0_side`]): every city environment of a uniform-profile region,
/// and only the largest-city profile of a mixed-size region. Provisioning it on every city
/// environment of a mixed region would make the alias ambiguous (`state_environment_owner` returns
/// `None`) and the instance gate would fall back to the active city's profile, so a site-0 state
/// sized for one profile would be rejected when another-size city is activated. Other city
/// profiles keep their own environment and no alias.
///
/// Duplicate/limit/unregistered rejections are logged exactly like the legacy path (first mod that
/// declares a template name keeps it). Fail-closed: the region stays applied; only the fresh-city
/// fallback row is skipped.
fn declare_schema4_template(
    mod_id: &str,
    mounted: &MountedRegion,
    region_side: u32,
    registry: &RegionEnvironmentRegistry,
    templates: &mut DeclaredRegionTemplates,
    logs: &DiagnosticLogPipeline,
    timestamp_ms: u64,
) {
    let template = RetailTemplate::for_region(&mounted.region_id);
    let template_name = template.template();
    let region_environment = u64::from(template.region_group());
    let cities: Vec<(u32, u32)> = mounted
        .cities
        .iter()
        .map(|city| (city.city_uid, city.environment))
        .collect();
    match templates.declare(mod_id, template_name, &cities, registry) {
        Ok(()) => {
            let mut aliased = 0usize;
            for city in &mounted.cities {
                // A mixed-size region whose site-0 state keeps the retail 128 layout (because a
                // 2 km city profile exists) provisions the alias on every city profile so the
                // shared-alias read can open the 128 state for any active city size. Other
                // regions keep the alias on the profile that owns the site-0 state only, so
                // `state_environment_owner(region_environment)` resolves uniquely to it.
                let profile_side = registry
                    .get_profile(u64::from(city.environment))
                    .map(|profile| profile.eco_side());
                if region_side != 128 && profile_side != Some(region_side) {
                    continue;
                }
                aliased += 1;
                if let Err(reason) = registry.provision_environment_alias(
                    mod_id,
                    u64::from(city.environment),
                    region_environment,
                ) {
                    log_mod(
                        logs,
                        timestamp_ms,
                        mod_id,
                        LogLevel::Warning,
                        &format!(
                            "declared region template '{template_name}' cannot provision its region \
                             environment 0x{region_environment:08X} for city environment \
                             0x{:08X}: {reason}",
                            city.environment
                        ),
                    );
                }
            }
            log_mod(
                logs,
                timestamp_ms,
                mod_id,
                LogLevel::Debug,
                &format!(
                    "declared region template '{template_name}' resolves {} city environment(s) for \
                     fresh-city activation; region alias 0x{region_environment:08X} provisioned on \
                     {aliased} environment(s) at site-0 side {region_side}",
                    cities.len()
                ),
            );
        }
        Err(rejection @ TemplateDeclareRejection::Duplicate { .. }) => log_mod(
            logs,
            timestamp_ms,
            mod_id,
            LogLevel::Warning,
            &format!(
                "region template '{template_name}' is not used for fresh-city activation: {}",
                rejection.describe()
            ),
        ),
        Err(TemplateDeclareRejection::UnregisteredEnvironment { environment }) => log_mod(
            logs,
            timestamp_ms,
            mod_id,
            LogLevel::Debug,
            &format!(
                "region template '{template_name}' is not used for fresh-city activation: no \
                 registered profile for city environment {environment} (0x{environment:08X})"
            ),
        ),
    }
}

/// Open a declared region resource package, refusing links on any segment under `mod_root`
/// and rejecting oversized files.
fn open_declared_package(mod_root: &Path, path: &Path) -> Result<Package, String> {
    let mut cursor = mod_root.to_path_buf();
    let rel = path
        .strip_prefix(mod_root)
        .map_err(|_| "package path escapes mod root".to_string())?;
    for component in rel.components() {
        cursor.push(component);
        let _ = reject_reparse_or_symlink(&cursor).map_err(|error| error.kind().to_string())?;
    }
    let metadata = reject_reparse_or_symlink(path).map_err(|error| error.kind().to_string())?;
    if !metadata.is_file() {
        return Err("not a regular file".to_string());
    }
    if metadata.len() > MAX_DECLARED_PACKAGE_BYTES {
        return Err(format!(
            "package is {} bytes, above the {MAX_DECLARED_PACKAGE_BYTES} byte limit",
            metadata.len()
        ));
    }
    Package::open(path).map_err(|error| error.to_string())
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
pub(crate) fn is_persistable_region_id(region_id: &str) -> bool {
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

fn log_loader(logs: &DiagnosticLogPipeline, timestamp_ms: u64, level: LogLevel, message: &str) {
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

/// Read the city side declared by one Schema 4 `city.toml` top-level extent pair.
///
/// The pre-scan is a cheap boot hint for the control-map RT sizing only; it never replaces the
/// authoritative Schema 4 validation (`simoder_mods::schema4::load_region_mod`), which still
/// decides whether the city mounts. Only the top-level `widthMeters`/`heightMeters` integer pair
/// is read, before the first TOML table header: a missing value, a non-square pair, a non-integer,
/// or a side outside [`simoder_mods::schema4::SUPPORTED_EXTENT_CLASSES_METERS`] yields `None` so
/// the caller keeps the current (fail-closed) side.
pub fn parse_declared_city_side(text: &str) -> Option<u32> {
    let mut width = None;
    let mut height = None;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // Top-level keys only: stop at the first table header (`[rasters]`, `[[...]]`, ...).
        if line.starts_with('[') {
            break;
        }
        let line = line.split('#').next().unwrap_or("").trim();
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim().trim_matches('"').trim_matches('\'').trim();
        let Ok(parsed) = value.parse::<u32>() else {
            continue;
        };
        match key.trim() {
            "widthMeters" => width = Some(parsed),
            "heightMeters" => height = Some(parsed),
            _ => {}
        }
    }
    let (width, height) = (width?, height?);
    if width != height || !simoder_mods::schema4::SUPPORTED_EXTENT_CLASSES_METERS.contains(&width) {
        return None;
    }
    Some(width)
}

/// Pre-read every city extent declared by the enabled Schema 4 mods.
///
/// Scans `regions/<region>/cities/<city>/city.toml` for Schema 4 mod directories only; a
/// non-Schema-4 directory is ignored and an unreadable/unsafe manifest is skipped (the
/// authoritative declaration pass still reports the concrete failure). Used solely to pre-size the
/// control-map RT family before device creation; the returned sides are unordered.
pub fn schema4_declared_city_sides(mods: &[EnrolledModDirectory]) -> Vec<u32> {
    let mut sides = Vec::new();
    for enrolled in mods {
        if !matches!(detect_mod_route(&enrolled.directory), ModRoute::Schema4) {
            continue;
        }
        let regions_dir = enrolled
            .directory
            .join(simoder_mods::config::REGION_FORMAT_REGIONS_DIR_NAME);
        let Ok(regions) = std::fs::read_dir(&regions_dir) else {
            continue;
        };
        for region in regions.flatten() {
            if !region
                .file_type()
                .map(|kind| kind.is_dir())
                .unwrap_or(false)
            {
                continue;
            }
            let cities_dir = region
                .path()
                .join(simoder_mods::config::REGION_FORMAT_CITIES_DIR_NAME);
            let Ok(cities) = std::fs::read_dir(&cities_dir) else {
                continue;
            };
            for city in cities.flatten() {
                if !city.file_type().map(|kind| kind.is_dir()).unwrap_or(false) {
                    continue;
                }
                let manifest = city
                    .path()
                    .join(simoder_mods::config::REGION_FORMAT_CITY_FILE_NAME);
                let Ok(Some(text)) = load_strict_text(&manifest) else {
                    continue;
                };
                if let Some(side) = parse_declared_city_side(&text) {
                    sides.push(side);
                }
            }
        }
    }
    sides
}

#[cfg(test)]
mod declared_side_tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn declared_city_side_table_covers_2_4_8_km_and_rejects_unsafe_values() {
        for (side, expected) in [(2048, Some(2048)), (4096, Some(4096)), (8192, Some(8192))] {
            let text = format!(
                "name = \"city\"\nwidthMeters = {side}\nheightMeters = {side}\n\
                 rasterWidth = 1024\n"
            );
            assert_eq!(parse_declared_city_side(&text), expected, "side {side}");
        }
        // Non-square city extents are rejected by the v1 square rule.
        assert_eq!(
            parse_declared_city_side("widthMeters = 8192\nheightMeters = 4096\n"),
            None
        );
        // Unsupported extent class.
        assert_eq!(
            parse_declared_city_side("widthMeters = 16384\nheightMeters = 16384\n"),
            None
        );
        // Keys inside a table are not top-level extents.
        assert_eq!(
            parse_declared_city_side("[map]\nwidthMeters = 8192\nheightMeters = 8192\n"),
            None
        );
        assert_eq!(parse_declared_city_side(""), None);
    }

    #[test]
    fn pre_scan_reads_only_schema4_city_manifests() {
        let root = tempfile::tempdir().unwrap();
        let schema4 = root.path().join("mod.schema4");
        write(&schema4.join("mod.toml"), "schemaVersion = 4\n");
        write(
            &schema4.join("regions/threecities/cities/east/city.toml"),
            "widthMeters = 8192\nheightMeters = 8192\n",
        );
        write(
            &schema4.join("regions/threecities/cities/mid/city.toml"),
            "widthMeters = 4096\nheightMeters = 4096\n",
        );
        write(
            &schema4.join("regions/threecities/cities/bad/city.toml"),
            "widthMeters = 8192\nheightMeters = 4096\n",
        );
        // A non-Schema-4 mod's city.toml must not influence the boot pre-scan.
        let legacy = root.path().join("mod.legacy");
        write(
            &legacy.join("regions/r/cities/c/city.toml"),
            "widthMeters = 8192\nheightMeters = 8192\n",
        );
        let mods = [
            EnrolledModDirectory::new("mod.schema4", &schema4),
            EnrolledModDirectory::new("mod.legacy", &legacy),
        ];
        let mut sides = schema4_declared_city_sides(&mods);
        sides.sort_unstable();
        assert_eq!(sides, vec![4096, 8192]);
        assert_eq!(
            schema4_declared_city_sides(&mods[1..]),
            Vec::<u32>::new(),
            "legacy mods publish through their own declaration path"
        );
    }
}
