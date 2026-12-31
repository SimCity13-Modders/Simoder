#![forbid(unsafe_code)]

//! Schema 4 mount-preparation pipeline.
//!
//! This is the one-call bridge between the schema-4 model and the d3d9 loader:
//! load + validate a mod, allocate Simoder-owned identities over its valid regions, synthesize each
//! accepted region in memory, and return a deterministic [`Schema4MountPlan`] with mounted regions,
//! failed regions/reasons and machine-readable log lines.
//!
//! # Pipeline
//!
//! 1. [`load_region_mod`] loads `mod.toml` and every declared region; region-level validation
//!    failures become [`RegionOutcome::Rejected`] and never abort valid siblings.
//! 2. Valid regions become [`RegionAllocationRequest`]s in `(activation order, manifest id, region
//!    name)` order and run through [`allocate_regions`] against the persisted [`AllocationState`]:
//!    first-wins conflicts leave the winner active and mark the loser `Failed` (with winner, contested
//!    id and both resolutions); validation-rejected regions never enter allocation and never claim a
//!    slot, environment, uid or box slot.
//! 3. Each active region is synthesized with [`synthesize_region`] (in-memory DBPF bytes, package
//!    digest/size, cache key, [`DerivedManifest`]). The derived-cache directory
//!    `mods/cache/regions/<mod-id>/<cache-key-digest>/` is **planned only**
//!    ([`MountedRegion::cache_directory`]); nothing is written to disk.
//! 4. [`AllocationState::apply`] over the effective report yields the next persisted state (active
//!    mounted regions only; a region that failed synthesis is cleared from the report first so it
//!    never pins a slot/uid).
//!
//! # Determinism and logging
//!
//! Everything is ordered by `(activation_order, mod_id, region name)`; cities are name-ordered by the
//! allocator. No clock, RNG or filesystem iteration order enters the plan. [`Schema4MountPlan::logs`]
//! is a stable sequence of `key=value` lines:
//!
//! - `schema4-mount mods=… regions=… mounted=… failed=… failed_mods=… conflicts=… slots=…` (summary);
//! - `schema4-mod-failed mod=… rule=… location=…` per mod-level load failure (batch only);
//! - `schema4-conflict rule=<conflict-id> winner=<mod:region|-> loser=<mod:region> resolution="…"`;
//! - `schema4-region-failed region=<mod:region> reason=<validation|allocation|synthesis> rule=<id> …`
//!   (validation uses the stable [`RuleId`] kebab name; allocation uses
//!   [`AllocationConflict::id`] plus the winner; synthesis uses `synthesis`);
//! - `schema4-region-mounted region=<mod:region> slot=… cities=<env/uid/box;…> package=<digest>
//!   bytes=<size> cache=<cache-key> numbers=<name|local>`.
//!
//! A mod whose regions are all rejected yields a clean empty plan (no mounted regions, empty
//! allocation report, unchanged state) with the rejection lines as reasons.

use std::path::{Path, PathBuf};

use super::*;

/// One mod input for a batch mount preparation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Schema4MountInput<'a> {
    /// Mod root directory; its folder name is the mod id.
    pub mod_root: &'a Path,
    /// Activation order rank; a lower value is activated earlier and wins first-wins conflicts.
    pub activation_order: u32,
}

/// One allocated city identity carried by a mounted region.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountedCity {
    /// City name.
    pub city: String,
    /// Simoder-owned environment group.
    pub environment: u32,
    /// Simoder-owned city uid.
    pub city_uid: u32,
    /// Per-region city box slot.
    pub box_slot: u32,
}

/// One accepted, allocated and synthesized region.
#[derive(Debug, Clone)]
pub struct MountedRegion {
    /// Mod id (the mod root directory name).
    pub mod_id: String,
    /// Region name (the region identity).
    pub region_id: String,
    /// Activation order rank of the declaring mod.
    pub activation_order: u32,
    /// Allocated region-list slot (`region_slots.toon` value).
    pub slot: u32,
    /// Allocated cities in name order.
    pub cities: Vec<MountedCity>,
    /// Allocated Great Work site uids in slot declaration order (empty for a region without
    /// `[[map.greatWorks]]`); the same values are emitted in `mapGeometry.greatWorks[].siteUid`,
    /// trade rows and EGB site units.
    pub great_work_uids: Vec<u32>,
    /// Planned derived-cache directory (`mods/cache/regions/<mod-id>/<cache-key-digest>/`); not
    /// written.
    pub cache_directory: PathBuf,
    /// In-memory DBPF v3 package bytes.
    pub package: Vec<u8>,
    /// Synthesized EcoGame states delivered by the host state overlay instead of
    /// [`Self::package`] (cache/overlay split): the regional site-0 state first, then city
    /// states by state-pool instance. Never serialized into the derived package.
    pub states: Vec<GeneratedState>,
    /// Lowercase SHA-256 hex of [`Self::package`].
    pub package_digest: String,
    /// Size of [`Self::package`] in bytes.
    pub package_size: u64,
    /// Derived-cache key (source digest + policy/dictionary/synthesizer revisions).
    pub cache_key: CacheKey,
    /// Derived-cache receipt for the synthesized region.
    pub manifest: DerivedManifest,
    /// One machine-readable mounted line included in [`Schema4MountPlan::logs`].
    pub log_line: String,
}

/// Why a region is not mounted.
#[derive(Debug, Clone, PartialEq)]
pub enum RegionFailure {
    /// Validation rejected the region (stable [`RuleId`]).
    Validation(RegionRejection),
    /// The allocator refused the region (duplicate/retail name or id collision).
    Allocation(AllocationConflict),
    /// In-memory synthesis failed after allocation.
    Synthesis(SynthesisError),
}

impl RegionFailure {
    /// Stable machine-readable rule id for this failure.
    pub fn rule(&self) -> String {
        match self {
            Self::Validation(rejection) => rejection.rule().as_str().to_string(),
            Self::Allocation(conflict) => conflict.id().to_string(),
            Self::Synthesis(_) => "synthesis".to_string(),
        }
    }
}

/// One region that failed validation, allocation or synthesis.
#[derive(Debug, Clone, PartialEq)]
pub struct FailedRegion {
    /// Mod id (the mod root directory name).
    pub mod_id: String,
    /// Region name (folder identity).
    pub region_id: String,
    /// Activation order rank of the declaring mod.
    pub activation_order: u32,
    /// Typed failure: validation rejection, allocation conflict or synthesis error.
    pub failure: RegionFailure,
    /// One machine-readable failure line included in [`Schema4MountPlan::logs`].
    pub log_line: String,
}

/// One mod that could not be loaded at mod level in a batch preparation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedMod {
    /// Mod id (the mod root directory name).
    pub mod_id: String,
    /// Stable rule id of the mod-level failure.
    pub rule: RuleId,
    /// Failure location (`mod.toml`, `mod`, …).
    pub location: String,
    /// Human-readable failure detail.
    pub message: String,
    /// One machine-readable failure line included in [`Schema4MountPlan::logs`].
    pub log_line: String,
}

/// Deterministic result of mount preparation: mounted regions, failed regions/mods, allocation
/// report, next persisted state and machine-readable log lines.
#[derive(Debug, Clone)]
pub struct Schema4MountPlan {
    /// Mounted regions in `(activation order, manifest id, region name)` order.
    pub mounted: Vec<MountedRegion>,
    /// Failed regions: validation rejections (mod/region lexical order), then allocation conflicts
    /// and synthesis failures (allocation order).
    pub failed: Vec<FailedRegion>,
    /// Mods refused at mod level (batch preparation only; a single-mod preparation returns the
    /// load error instead).
    pub failed_mods: Vec<FailedMod>,
    /// Effective allocation report: active regions are exactly [`Self::mounted`]; a region that
    /// failed synthesis is cleared first so it never pins a slot/uid.
    pub allocation: RegionFrameworkReport,
    /// Next persisted allocation state (`state.apply(&effective_report)`).
    pub state: AllocationState,
    /// Ordered machine-readable lines: summary, mod failures, conflicts, region failures, mounted.
    pub logs: Vec<String>,
}

impl Schema4MountPlan {
    /// Summary line (`schema4-mount mods=… regions=… mounted=… failed=… …`), or an empty marker.
    pub fn log_line(&self) -> String {
        self.logs
            .first()
            .cloned()
            .unwrap_or_else(|| "schema4-mount mods=0 regions=0 mounted=0 failed=0".to_string())
    }

    /// All machine-readable lines in deterministic order.
    pub fn log_lines(&self) -> &[String] {
        &self.logs
    }

    /// `true` when no region mounted (all regions rejected/failed or no regions).
    pub fn is_empty(&self) -> bool {
        self.mounted.is_empty()
    }
}

/// Loaded mod data used by the shared preparation core.
struct LoadedMod {
    mod_id: String,
    mod_root: PathBuf,
    activation_order: u32,
    loaded: RegionMod,
}

/// Compute the mod id from the mod directory name (the loader convention).
fn mod_id_for(mod_root: &Path) -> String {
    mod_root
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_string()
}

/// Prepare one mod: load + validate, allocate its valid regions, synthesize each accepted region.
///
/// `mod_root` is the mod directory; its folder name is the mod id. `activation_order` is the mod's
/// activation rank (used for allocation ordering and carried into the plan). `state` is the
/// persisted allocation state to respect (region slots and pinned city identities); the returned
/// plan's [`Schema4MountPlan::state`] is the next state with this mod's accepted regions applied.
///
/// # Errors
///
/// Returns the mod-level [`Schema4Error`] from [`load_region_mod`] (invalid `mod.toml`, legacy
/// layout, forbidden container, unreadable mod). Region-level validation failures, allocation
/// conflicts and synthesis failures are returned in `failed`.
pub fn prepare_schema4_mod(
    mod_root: &Path,
    activation_order: u32,
    state: &AllocationState,
) -> Result<Schema4MountPlan, Schema4Error> {
    let mod_id = mod_id_for(mod_root);
    let loaded = load_region_mod(mod_root)?;
    Ok(prepare_loaded(
        &[LoadedMod {
            mod_id,
            mod_root: mod_root.to_path_buf(),
            activation_order,
            loaded,
        }],
        state,
    ))
}

/// Prepare a batch of mods in activation order (first-wins conflicts across mods).
///
/// Mods are ordered by `(activation_order, mod_id)`. A mod-level load failure is recorded in
/// [`Schema4MountPlan::failed_mods`] and never aborts the remaining mods. Valid regions of all
/// loaded mods become one allocation request slice, so duplicate region names and cross-mod
/// environment/uid/box-slot collisions are resolved by the same first-wins allocator.
pub fn prepare_schema4_mods(
    inputs: &[Schema4MountInput<'_>],
    state: &AllocationState,
) -> Schema4MountPlan {
    let mut ordered: Vec<Schema4MountInput<'_>> = inputs.to_vec();
    ordered.sort_by(|left, right| {
        left.activation_order
            .cmp(&right.activation_order)
            .then_with(|| mod_id_for(left.mod_root).cmp(&mod_id_for(right.mod_root)))
    });
    let mut loaded = Vec::new();
    let mut failed_mods = Vec::new();
    for input in ordered {
        let mod_id = mod_id_for(input.mod_root);
        match load_region_mod(input.mod_root) {
            Ok(region_mod) => loaded.push(LoadedMod {
                mod_id,
                mod_root: input.mod_root.to_path_buf(),
                activation_order: input.activation_order,
                loaded: region_mod,
            }),
            Err(error) => {
                let log_line = format!(
                    "schema4-mod-failed mod={mod_id} rule={} location={} detail={:?}",
                    error.rule().as_str(),
                    error.location(),
                    error.message()
                );
                failed_mods.push(FailedMod {
                    mod_id,
                    rule: error.rule(),
                    location: error.location().to_string(),
                    message: error.message().to_string(),
                    log_line,
                });
            }
        }
    }
    let mut plan = prepare_loaded(&loaded, state);
    plan.failed_mods = failed_mods;
    rebuild_logs(&mut plan, loaded.len());
    plan
}

/// Shared preparation core for already-loaded mods (ordered by activation, mod id).
fn prepare_loaded(mods: &[LoadedMod], state: &AllocationState) -> Schema4MountPlan {
    // 1. Requests for valid regions in (activation, mod id, region name) order.
    let mut requests: Vec<RegionAllocationRequest> = Vec::new();
    let mut valid_sources: BTreeMap<(String, String), &RegionSource> = BTreeMap::new();
    let mut lookup: BTreeMap<(String, String), (PathBuf, u32)> = BTreeMap::new();
    for loaded in mods {
        for region in loaded.loaded.valid_regions() {
            valid_sources.insert((loaded.mod_id.clone(), region.name.clone()), region);
            lookup.insert(
                (loaded.mod_id.clone(), region.name.clone()),
                (loaded.mod_root.clone(), loaded.activation_order),
            );
            requests.push(RegionAllocationRequest {
                mod_id: loaded.mod_id.clone(),
                region: region.name.clone(),
                cities: region
                    .cities
                    .iter()
                    .map(|city| CityAllocationRequest {
                        city: city.name.clone(),
                        width_meters: city.width_meters,
                        height_meters: city.height_meters,
                    })
                    .collect(),
                great_work_count: region.map.as_ref().map_or(0, |map| map.great_works.len()),
                shared_plot: region.shared_plot.is_some(),
            });
        }
    }

    // 2. Allocation over valid regions only (rejected regions never claim anything).
    let mut report = allocate_regions(&requests, state);

    // 3. Validation rejections (mod order, lexical region order).
    let mut failed: Vec<FailedRegion> = Vec::new();
    for loaded in mods {
        for rejection in loaded.loaded.rejections() {
            let region_id = rejection.region().to_string();
            failed.push(FailedRegion {
                mod_id: loaded.mod_id.clone(),
                region_id: region_id.clone(),
                activation_order: loaded.activation_order,
                failure: RegionFailure::Validation(rejection.clone()),
                log_line: failure_log_line(
                    &loaded.mod_id,
                    &region_id,
                    &RegionFailure::Validation(rejection.clone()),
                ),
            });
        }
    }

    // 4. Allocation failures (report order), then synthesize accepted regions (report order).
    let mut synthesis_failures: BTreeMap<(String, String), FailedRegion> = BTreeMap::new();
    let mut mounted: Vec<MountedRegion> = Vec::new();
    for allocated in &report.regions {
        let key = (allocated.mod_id.clone(), allocated.region.clone());
        let Some((mod_root, activation_order)) = lookup.get(&key) else {
            continue;
        };
        if !allocated.active {
            let Some(conflict) = report.conflict_for(allocated) else {
                continue;
            };
            failed.push(FailedRegion {
                mod_id: allocated.mod_id.clone(),
                region_id: allocated.region.clone(),
                activation_order: *activation_order,
                failure: RegionFailure::Allocation(conflict.clone()),
                log_line: failure_log_line(
                    &allocated.mod_id,
                    &allocated.region,
                    &RegionFailure::Allocation(conflict.clone()),
                ),
            });
            continue;
        }
        let Some(source) = valid_sources.get(&key) else {
            continue;
        };
        // Thread the allocated per-city environment/uid into synthesis (state header env,
        // city-list env/uid, binding uid, city F0 TGI group, city environment prop).
        let binding = crate::schema4::SynthesisBinding {
            cities: allocated
                .cities
                .iter()
                .map(|city| crate::schema4::CityBinding {
                    city: city.city.clone(),
                    environment: city.environment,
                    city_uid: city.city_uid,
                })
                .collect(),
            great_work_uids: allocated.great_work_uids.clone(),
            region_slot: allocated.region_slot,
        };
        match synthesize_region_with_binding(mod_root, &allocated.mod_id, source, &binding) {
            Ok(synthesized) => {
                let mods_directory = mod_root.parent().unwrap_or_else(|| Path::new("."));
                let cache_directory = match derived_cache_directory(
                    mods_directory,
                    &allocated.mod_id,
                    &synthesized.cache_key,
                ) {
                    Ok(directory) => directory,
                    Err(error) => {
                        let failure = RegionFailure::Synthesis(error);
                        let failed_region = FailedRegion {
                            mod_id: allocated.mod_id.clone(),
                            region_id: allocated.region.clone(),
                            activation_order: *activation_order,
                            log_line: failure_log_line(
                                &allocated.mod_id,
                                &allocated.region,
                                &failure,
                            ),
                            failure,
                        };
                        synthesis_failures.insert(key, failed_region);
                        continue;
                    }
                };
                let Some(slot) = allocated.region_slot else {
                    continue;
                };
                let cities: Vec<MountedCity> = allocated
                    .cities
                    .iter()
                    .map(|city| MountedCity {
                        city: city.city.clone(),
                        environment: city.environment,
                        city_uid: city.city_uid,
                        box_slot: city.box_slot,
                    })
                    .collect();
                let mut log_line = mounted_log_line(
                    &allocated.mod_id,
                    &allocated.region,
                    slot,
                    &cities,
                    &synthesized.package_digest,
                    synthesized.package_size,
                    &synthesized.cache_key.digest_hex(),
                );
                log_line.push_str(if allocated.numbered_by_name {
                    " numbers=name"
                } else {
                    " numbers=local"
                });
                mounted.push(MountedRegion {
                    mod_id: allocated.mod_id.clone(),
                    region_id: allocated.region.clone(),
                    activation_order: *activation_order,
                    slot,
                    cities,
                    great_work_uids: allocated.great_work_uids.clone(),
                    cache_directory,
                    package: synthesized.package,
                    states: synthesized.states,
                    package_digest: synthesized.package_digest,
                    package_size: synthesized.package_size,
                    cache_key: synthesized.cache_key,
                    manifest: synthesized.manifest,
                    log_line,
                });
            }
            Err(error) => {
                let failure = RegionFailure::Synthesis(error);
                let failed_region = FailedRegion {
                    mod_id: allocated.mod_id.clone(),
                    region_id: allocated.region.clone(),
                    activation_order: *activation_order,
                    log_line: failure_log_line(&allocated.mod_id, &allocated.region, &failure),
                    failure,
                };
                synthesis_failures.insert(key, failed_region);
            }
        }
    }

    // 5. Clear synthesis-failed regions from the effective report so they never pin ids; apply the
    // remaining active regions to the persisted state.
    if !synthesis_failures.is_empty() {
        for region in &mut report.regions {
            if synthesis_failures.contains_key(&(region.mod_id.clone(), region.region.clone())) {
                region.active = false;
                region.region_slot = None;
                region.cities.clear();
                region.great_work_uids.clear();
            }
        }
    }
    failed.extend(synthesis_failures.values().cloned());
    let next_state = state.apply(&report);

    let mut plan = Schema4MountPlan {
        mounted,
        failed,
        failed_mods: Vec::new(),
        allocation: report,
        state: next_state,
        logs: Vec::new(),
    };
    rebuild_logs(&mut plan, mods.len());
    plan
}

/// Rebuild the ordered log lines from the plan fields (summary, mod failures, conflicts, region
/// failures, mounted).
fn rebuild_logs(plan: &mut Schema4MountPlan, mod_count: usize) {
    let mut logs = Vec::new();
    let mods_total = mod_count + plan.failed_mods.len();
    let summary = format!(
        "schema4-mount mods={mods_total} regions={} mounted={} failed={} failed_mods={} conflicts={} slots={}",
        plan.allocation.regions.len(),
        plan.mounted.len(),
        plan.failed.len(),
        plan.failed_mods.len(),
        plan.allocation.conflicts.len(),
        plan.mounted.len(),
    );
    logs.push(summary);
    for failed_mod in &plan.failed_mods {
        logs.push(failed_mod.log_line.clone());
    }
    for conflict in &plan.allocation.conflicts {
        let winner = conflict
            .winner
            .as_ref()
            .map(Claimant::describe)
            .unwrap_or_else(|| "-".to_string());
        logs.push(format!(
            "schema4-conflict rule={} winner={winner} loser={} resolution={:?}",
            conflict.id(),
            conflict.loser.describe(),
            conflict.resolution
        ));
    }
    for failed in &plan.failed {
        logs.push(failed.log_line.clone());
    }
    for mounted in &plan.mounted {
        logs.push(mounted.log_line.clone());
    }
    plan.logs = logs;
}

/// Render one failed-region line with its stable rule id and details.
fn failure_log_line(mod_id: &str, region_id: &str, failure: &RegionFailure) -> String {
    match failure {
        RegionFailure::Validation(rejection) => format!(
            "schema4-region-failed region={mod_id}:{region_id} reason=validation rule={} location={} detail={:?}",
            rejection.rule().as_str(),
            rejection.location(),
            rejection.message()
        ),
        RegionFailure::Allocation(conflict) => {
            let winner = conflict
                .winner
                .as_ref()
                .map(Claimant::describe)
                .unwrap_or_else(|| "-".to_string());
            format!(
                "schema4-region-failed region={mod_id}:{region_id} reason=allocation rule={} winner={winner} resolution={:?}",
                conflict.id(),
                conflict.resolution
            )
        }
        RegionFailure::Synthesis(error) => format!(
            "schema4-region-failed region={mod_id}:{region_id} reason=synthesis rule=synthesis detail={:?}",
            error.to_string()
        ),
    }
}

/// Render one mounted-region line.
fn mounted_log_line(
    mod_id: &str,
    region_id: &str,
    slot: u32,
    cities: &[MountedCity],
    package_digest: &str,
    package_size: u64,
    cache_key: &str,
) -> String {
    let city_list = cities
        .iter()
        .map(|city| {
            format!(
                "{}:{:08X}:{:08X}:{}",
                city.city, city.environment, city.city_uid, city.box_slot
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "schema4-region-mounted region={mod_id}:{region_id} slot={slot} cities=[{city_list}] package={package_digest} bytes={package_size} cache={cache_key}"
    )
}
