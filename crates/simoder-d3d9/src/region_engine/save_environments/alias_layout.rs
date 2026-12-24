//! Which map layout a custom region's saved site-0 state has.
//!
//! A custom region's site-0 state has two shapes, and the instance gate must know which one is
//! about to be read:
//!
//! - **Retail bootstrap**: a region created by a build *before* the resource-lane upscale copies the
//!   declared package's regional site-0 state unchanged, which is the retail `128 x 128` layout
//!   (`v17`, 33 maps, no addons). That region game is a retail `128 x 128` instance; only the city
//!   game takes the profile dimensions.
//! - **Profile-side state**: a region created by this build copies the profile-side overlay the
//!   declaration pass prepares (`crate::resource_bridge::region_bootstrap`), and a region the game
//!   has saved carries the engine's own rewrite; both have the active profile's `eco_side` maps
//!   (`512 x 512` for the 8 km profile) and are read by the custom-dimension instance gate under
//!   the provisioned region alias.
//!
//! The runtime cannot see the serialized map side at `cEcoGame::InitGame` (the state header has
//! only version/addons/environment and the map count is read after `InitGame`). It therefore
//! resolves the layout from the region directories on disk before the instance gate opens:
//! the region site-0 state files are the exact input the game is about to read.
//!
//! # Resolution order
//!
//! 1. A **recently written** `128 x 128` alias region state is an earlier-build region being
//!    created or entered for the first time; the adopter keeps the region instance retail even if
//!    the UI's cached active region id still names an older saved region.
//! 2. Otherwise the **UI/load-dispatch active region id** selects that region's site-0 state.
//!    A region with no readable site-0 file falls back to the template's `128 x 128` bootstrap.
//! 3. With no active region identity, the newest alias region state decides; no state at all is
//!    the template bootstrap.
//!
//! A save root that cannot be resolved or listed leaves the current alias behavior in place
//! ([`AliasStateLayout::Profile`]) instead of guessing.

use std::path::Path;
use std::time::{Duration, SystemTime};

use super::scan::{
    DirectoryState, classify_directory, describe_io, list_city_saves, numeric_name, read_directory,
    read_state_layout,
};
use super::{
    MAX_CITY_DIRECTORIES, MAX_DIRECTORY_ENTRIES, MAX_SAVE_FILES, SaveScanError,
    SaveScanError::UnreadableSaveRoot,
};

/// Maximum number of region directories inspected while resolving a region site-0 layout.
pub const MAX_REGION_DIRECTORIES: usize = 256;

/// Age within which a written `128 x 128` alias region state is treated as a create/entry bootstrap
/// rather than a stale file from an older region.
pub const FRESH_REGION_STATE_WINDOW: Duration = Duration::from_secs(15);

/// City slot id of the regional site-0 state directory.
const REGION_SITE_UID: u32 = 0;

/// Side of a genuine retail (`2 km`) city state's first serialized EcoMap.
///
/// A retail city stores `128 x 128` maps (`grid=(128,128)`). Any other readable side is a
/// custom-size state that must never be loaded under retail dimensions.
pub const RETAIL_CITY_STATE_MAP_SIDE: u32 = 128;

/// One saved city state matching an environment, with its serialized first-map side.
///
/// The state-header adopter cannot read the map side from the `cEcoGame::InitGame` header (the
/// header carries only version/addons/environment; the maps are read later); it resolves this
/// evidence from the saves on disk, the same bounded walk [`alias_state_layout`] uses for the
/// region site-0 state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SavedCityStateLayout {
    /// Numeric region directory id.
    pub region: u32,
    /// Numeric city slot uid.
    pub city: u32,
    /// `environment` group the state declares.
    pub environment: u32,
    /// Side length of the state's first serialized EcoMap (`None` when map-less).
    pub first_map_side: Option<u32>,
}

/// Scan every region/city save below `save_root` for states whose environment matches
/// `environment`, bounded by the same directory/save limits as the environment scans.
///
/// A save root that cannot be listed, or an unreadable save, contributes nothing (fail closed: no
/// evidence, no guess). Results are in deterministic `(region, city, path)` order.
pub fn saved_city_states_for_environment(
    save_root: &Path,
    environment: u32,
) -> Vec<SavedCityStateLayout> {
    let Ok(entries) = read_directory(save_root, MAX_DIRECTORY_ENTRIES) else {
        return Vec::new();
    };
    let mut regions: Vec<u32> = entries
        .entries
        .iter()
        .filter_map(|entry| numeric_name(&entry.file_name()))
        .collect();
    regions.sort_unstable();
    regions.dedup();
    regions.truncate(MAX_REGION_DIRECTORIES);
    let mut found = Vec::new();
    let mut inspected_saves = 0usize;
    for region in regions {
        let region_dir = save_root.join(region.to_string());
        if !matches!(classify_directory(&region_dir), Ok(DirectoryState::Plain)) {
            continue;
        }
        let Ok(city_entries) = read_directory(&region_dir, MAX_DIRECTORY_ENTRIES) else {
            continue;
        };
        let mut cities: Vec<(u32, std::path::PathBuf)> = city_entries
            .entries
            .iter()
            .filter_map(|entry| numeric_name(&entry.file_name()).map(|city| (city, entry.path())))
            .collect();
        cities.sort_by_key(|(city, _)| *city);
        cities.truncate(MAX_CITY_DIRECTORIES);
        for (city, city_dir) in cities {
            if inspected_saves >= MAX_SAVE_FILES {
                return found;
            }
            if !matches!(classify_directory(&city_dir), Ok(DirectoryState::Plain)) {
                continue;
            }
            let Ok((saves, _)) = list_city_saves(&city_dir) else {
                continue;
            };
            for path in saves {
                if inspected_saves >= MAX_SAVE_FILES {
                    return found;
                }
                inspected_saves += 1;
                let Ok((layout, _)) = read_state_layout(&path) else {
                    continue;
                };
                if layout.environment == environment {
                    found.push(SavedCityStateLayout {
                        region,
                        city,
                        environment: layout.environment,
                        first_map_side: layout.first_map_side,
                    });
                }
            }
        }
    }
    found
}

/// One region's site-0 state layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegionSiteState {
    /// Numeric region directory id.
    pub region: u32,
    /// `environment` group the state declares.
    pub environment: u32,
    /// Side length of the state's first serialized EcoMap.
    pub first_map_side: Option<u32>,
    /// Last modification time of the state file the layout was read from.
    pub modified: Option<SystemTime>,
}

/// Which instance dimensions a provisioned region alias state read must use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AliasStateLayout {
    /// An earlier-build region's `128 x 128` retail bootstrap: the region instance must stay retail
    /// so its per-map cell-count check matches the serialized maps.
    Bootstrap,
    /// A saved custom region state carrying the profile's `eco_side` maps: the alias gate may
    /// open with the profile dimensions.
    Profile,
    /// The alias is claimed by more than one profile (the shared donor site-0 region group in a
    /// multi-region/Schema-4 session). It cannot identify one region's profile, so the state read
    /// stays on the retail layout and never adopts another region's scope.
    SharedRetail,
}

impl AliasStateLayout {
    /// Stable token for the production `region-alias` log line.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bootstrap => "bootstrap",
            Self::Profile => "profile",
            Self::SharedRetail => "shared-retail",
        }
    }
}

/// Why [`alias_state_layout`] chose its layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AliasStateSource {
    /// A written `128 x 128` alias region state is the earlier-build create/entry bootstrap.
    FreshRegionState,
    /// The active region's own site-0 state decided.
    ActiveRegionState,
    /// The active region has no readable site-0 state, so the template bootstrap applies.
    ActiveRegionNoState,
    /// No active region identity; the newest alias region site-0 state decided.
    NewestRegionState,
    /// No alias region site-0 state was readable; the template bootstrap applies.
    NoRegionState,
    /// The save root could not be resolved or listed; the current alias behavior is kept.
    Unresolved,
}

impl AliasStateSource {
    /// Stable token for the production `region-alias` log line.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::FreshRegionState => "fresh-region-state",
            Self::ActiveRegionState => "active-region-state",
            Self::ActiveRegionNoState => "active-region-no-state",
            Self::NewestRegionState => "newest-region-state",
            Self::NoRegionState => "no-region-state",
            Self::Unresolved => "unresolved",
        }
    }
}

/// The resolved layout plus the evidence the `region-alias` log line names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AliasStateDecision {
    /// Layout the region instance must use.
    pub layout: AliasStateLayout,
    /// Side of the state evidence that decided, when one was readable.
    pub observed_side: Option<u32>,
    /// Which source decided.
    pub source: AliasStateSource,
    /// Active region id supplied by the caller, echoed in the log.
    pub active_region: Option<u32>,
}

/// Read every region's site-0 state layout below `save_root`.
///
/// Only `<region>/0/state_file_*.egb` files are read, with the same link/reparse/size/prefix
/// bounds as the environment scans. Unreadable regions or saves are skipped so one bad region
/// cannot hide a readable fresh bootstrap, but a save root that cannot be listed is an explicit
/// error.
///
/// # Errors
///
/// Returns [`SaveScanError::UnreadableSaveRoot`] when `save_root` cannot be listed.
pub fn scan_region_site_states(save_root: &Path) -> Result<Vec<RegionSiteState>, SaveScanError> {
    let entries =
        read_directory(save_root, MAX_DIRECTORY_ENTRIES).map_err(|error| UnreadableSaveRoot {
            reason: describe_io(&error),
        })?;
    let mut regions: Vec<u32> = entries
        .entries
        .iter()
        .filter_map(|entry| numeric_name(&entry.file_name()))
        .collect();
    regions.sort_unstable();
    regions.dedup();
    regions.truncate(MAX_REGION_DIRECTORIES);

    let mut states = Vec::new();
    for region in regions {
        let region_dir = save_root.join(region.to_string());
        match classify_directory(&region_dir) {
            Ok(DirectoryState::Plain) => {}
            // A non-region entry, a reparse point or an unreadable directory contributes nothing.
            _ => continue,
        }
        let site_dir = region_dir.join(REGION_SITE_UID.to_string());
        match classify_directory(&site_dir) {
            Ok(DirectoryState::Plain) => {}
            _ => continue,
        }
        let Ok((saves, _)) = list_city_saves(&site_dir) else {
            continue;
        };
        let mut newest: Option<(u32, Option<u32>, Option<SystemTime>)> = None;
        for path in saves {
            let Ok((layout, modified)) = read_state_layout(&path) else {
                continue;
            };
            let newer = match &newest {
                Some((_, _, current)) => is_newer(modified, *current),
                None => true,
            };
            if newer {
                newest = Some((layout.environment, layout.first_map_side, modified));
            }
        }
        if let Some((environment, first_map_side, modified)) = newest {
            states.push(RegionSiteState {
                region,
                environment,
                first_map_side,
                modified,
            });
        }
    }
    Ok(states)
}

/// Resolve the layout of the region alias state the instance gate is about to read.
///
/// `save_root` is the per-account save root; `None` keeps [`AliasStateLayout::Profile`] because
/// the existing saved-region path must not regress when the root is unavailable.
/// `active_region` is the UI/load-dispatch region id when known. `now` is injectable for tests.
pub fn alias_state_layout(
    save_root: Option<&Path>,
    alias_environment: u32,
    active_region: Option<u32>,
    now: SystemTime,
) -> AliasStateDecision {
    alias_state_layout_for_alias_sharing(save_root, alias_environment, active_region, false, now)
}

/// Resolve the layout of a region alias state with knowledge of whether the alias is shared.
///
/// A shared declared-region alias (claimed by more than one profile, see
/// [`crate::region_engine::RegionEnvironmentRegistry::state_environment_is_shared_alias`]) cannot identify one region's
/// profile: the instance gate replays retail dimensions for its site-0 state, so the decision
/// reports [`AliasStateLayout::SharedRetail`] while preserving the observed on-disk side and source
/// evidence for the `region-alias` diagnostic. The filesystem walk is identical to
/// [`alias_state_layout`], which delegates here with `shared_alias = false`.
pub fn alias_state_layout_for_alias_sharing(
    save_root: Option<&Path>,
    alias_environment: u32,
    active_region: Option<u32>,
    shared_alias: bool,
    now: SystemTime,
) -> AliasStateDecision {
    let mut decision = alias_state_layout_inner(save_root, alias_environment, active_region, now);
    if shared_alias {
        decision.layout = AliasStateLayout::SharedRetail;
    }
    decision
}

/// Shared filesystem resolver behind [`alias_state_layout`] and
/// [`alias_state_layout_for_alias_sharing`].
fn alias_state_layout_inner(
    save_root: Option<&Path>,
    alias_environment: u32,
    active_region: Option<u32>,
    now: SystemTime,
) -> AliasStateDecision {
    let Some(save_root) = save_root else {
        return AliasStateDecision {
            layout: AliasStateLayout::Profile,
            observed_side: None,
            source: AliasStateSource::Unresolved,
            active_region,
        };
    };
    let states = match scan_region_site_states(save_root) {
        Ok(states) => states,
        Err(_) => {
            return AliasStateDecision {
                layout: AliasStateLayout::Profile,
                observed_side: None,
                source: AliasStateSource::Unresolved,
                active_region,
            };
        }
    };
    let alias_states: Vec<&RegionSiteState> = states
        .iter()
        .filter(|state| state.environment == alias_environment)
        .collect();
    let newest = alias_states
        .iter()
        .copied()
        .fold(None::<&RegionSiteState>, |best, state| match best {
            Some(current) if !is_newer(state.modified, current.modified) => Some(current),
            _ => Some(state),
        });

    // A fresh alias bootstrap written moments ago is the region being created/entered for the
    // first time, even if the UI's cached active region id still names an older saved region.
    if let Some(state) = newest
        && state.first_map_side == Some(128)
        && is_fresh(state.modified, now)
    {
        return AliasStateDecision {
            layout: AliasStateLayout::Bootstrap,
            observed_side: Some(128),
            source: AliasStateSource::FreshRegionState,
            active_region,
        };
    }

    if let Some(active) = active_region {
        if let Some(state) = alias_states.iter().find(|state| state.region == active) {
            return AliasStateDecision {
                layout: layout_for_side(state.first_map_side),
                observed_side: state.first_map_side,
                source: AliasStateSource::ActiveRegionState,
                active_region,
            };
        }
        return AliasStateDecision {
            layout: AliasStateLayout::Bootstrap,
            observed_side: None,
            source: AliasStateSource::ActiveRegionNoState,
            active_region,
        };
    }

    if let Some(state) = newest {
        return AliasStateDecision {
            layout: layout_for_side(state.first_map_side),
            observed_side: state.first_map_side,
            source: AliasStateSource::NewestRegionState,
            active_region,
        };
    }

    AliasStateDecision {
        layout: AliasStateLayout::Bootstrap,
        observed_side: None,
        source: AliasStateSource::NoRegionState,
        active_region,
    }
}

/// The retail `128` bootstrap (and a map-less state) stay retail; any custom side uses the
/// profile dimensions.
fn layout_for_side(side: Option<u32>) -> AliasStateLayout {
    match side {
        Some(128) | None => AliasStateLayout::Bootstrap,
        Some(_) => AliasStateLayout::Profile,
    }
}

/// Whether `candidate` is newer than `current`; a missing timestamp is the oldest.
fn is_newer(candidate: Option<SystemTime>, current: Option<SystemTime>) -> bool {
    match (candidate, current) {
        (Some(candidate), Some(current)) => candidate > current,
        (Some(_), None) => true,
        (None, _) => false,
    }
}

/// Whether `modified` is within [`FRESH_REGION_STATE_WINDOW`] of `now`.
fn is_fresh(modified: Option<SystemTime>, now: SystemTime) -> bool {
    let Some(modified) = modified else {
        return false;
    };
    now.duration_since(modified)
        .map_or(true, |age| age <= FRESH_REGION_STATE_WINDOW)
}
