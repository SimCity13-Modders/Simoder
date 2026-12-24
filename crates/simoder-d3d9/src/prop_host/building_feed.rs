#![forbid(unsafe_code)]

//! Pure-Rust read-only building feed state: active city generation, last observed `cEcoGame*`,
//! indexed snapshot list, and per-instance validation for `scope = "instance"`.

use std::collections::HashMap;

use simoder_core::Tgi;
use simoder_formats::{
    BuildingInstanceSnapshot, BuildingRef, symbol_dictionary::find_resource_by_tgi,
};

/// Maximum placed units accepted from one `cEcoGame::mUnits` snapshot.
pub const MAX_BUILDING_INSTANCES: usize = 65_536;

/// One raw alive unit read from the retail game thread before city-generation naming.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RawBuildingInstance {
    /// Slot index in `cEcoGame::mUnits`.
    pub slot: u32,
    /// Public slot stamp from `cEcoGame::mUnitStamps[slot]`.
    pub stamp: u32,
    /// Placed unit UID (`cEcoUnit::mUID`).
    pub uid: u32,
    /// Placed unit runtime ID (`cEcoUnit::mID`).
    pub unit_id: u32,
    /// Unit definition entry index (`cEcoUnit::mEntryIndex`).
    pub entry_index: u32,
    /// Building definition `0x00B1B104` TGI.
    pub target: Tgi,
    /// World transform translation `[x, y, z]`.
    pub position: [f32; 3],
    /// Normalized PlayArea map UV `[u, v]`.
    pub map_uv: [f32; 2],
}

/// Raw observation of the active game's building feed from the game thread.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LiveBuildingObservation {
    /// Live `cEcoGame*` pointer (`0` when no city is active).
    pub game_ptr: usize,
    /// Alive placed units in `mUnits` slot order.
    pub instances: Vec<RawBuildingInstance>,
}

impl LiveBuildingObservation {
    /// Observation representing no active city.
    #[cfg_attr(
        not(all(windows, target_pointer_width = "32", not(test))),
        allow(dead_code)
    )]
    pub(crate) fn inactive() -> Self {
        Self {
            game_ptr: 0,
            instances: Vec::new(),
        }
    }
}

/// Summary of one feed update.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct FeedUpdate {
    /// `true` when the active city generation changed (or the city became inactive).
    pub generation_changed: bool,
    /// `true` when the live snapshot list changed.
    pub changed: bool,
}

/// Pure-Rust latest building snapshot indexed by canonical [`BuildingRef`].
#[derive(Debug)]
pub(crate) struct BuildingFeedState {
    city_generation: u64,
    last_game_ptr: usize,
    next_city_generation: u64,
    latest: Vec<BuildingInstanceSnapshot>,
    by_ref: HashMap<BuildingRef, usize>,
}

impl Default for BuildingFeedState {
    fn default() -> Self {
        Self {
            city_generation: 0,
            last_game_ptr: 0,
            next_city_generation: 1,
            latest: Vec::new(),
            by_ref: HashMap::new(),
        }
    }
}

impl BuildingFeedState {
    /// Construct an empty feed with no active city.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Active city generation (`0` when no city is active).
    pub(crate) fn city_generation(&self) -> u64 {
        self.city_generation
    }

    /// Latest alive snapshots in unit-slot order.
    pub(crate) fn instances(&self) -> &[BuildingInstanceSnapshot] {
        &self.latest
    }

    /// Look up one snapshot by its parsed canonical reference.
    pub(crate) fn snapshot_for(
        &self,
        reference: &BuildingRef,
    ) -> Option<&BuildingInstanceSnapshot> {
        if !reference.belongs_to_city(self.city_generation) {
            return None;
        }
        self.by_ref
            .get(reference)
            .and_then(|&index| self.latest.get(index))
    }

    /// Return `true` when `reference` belongs to the active generation and is present live.
    pub(crate) fn contains_ref(&self, reference: &BuildingRef) -> bool {
        self.snapshot_for(reference).is_some()
    }

    /// Validate one script-addressed building reference against the live feed and expected TGI.
    ///
    /// Returns `(parsed_ref, snapshot)` on success, or a code-prefixed error string:
    /// `InstanceNotFound:` for malformed references or mismatched definition TGIs, and
    /// `StaleContext:` for city-generation mismatch, no active city, or a demolished/retired slot.
    pub(crate) fn validate_instance(
        &self,
        building_ref: &str,
        expected_target: Tgi,
    ) -> Result<(BuildingRef, &BuildingInstanceSnapshot), String> {
        let parsed = BuildingRef::parse(building_ref).map_err(|err| {
            format!("InstanceNotFound: invalid building reference '{building_ref}': {err}")
        })?;
        if self.city_generation == 0 {
            return Err(format!(
                "StaleContext: building reference '{building_ref}' has no active city context"
            ));
        }
        if parsed.city_gen != self.city_generation {
            return Err(format!(
                "StaleContext: building reference '{building_ref}' belongs to city generation {} but the active city generation is {}",
                parsed.city_gen, self.city_generation
            ));
        }
        let Some(snapshot) = self.snapshot_for(&parsed) else {
            return Err("StaleContext: building instance was demolished or retired".into());
        };
        if snapshot.target != expected_target {
            return Err(format!(
                "InstanceNotFound: target TGI does not match building definition (expected {expected_target}, live {})",
                snapshot.target
            ));
        }
        Ok((parsed, snapshot))
    }

    /// Replace the feed with synthetic snapshots for `city_gen` (tests/offline hosts).
    ///
    /// Snapshots with malformed, mismatched-generation, or inconsistent UID references are
    /// dropped. `city_gen == 0` marks the feed inactive.
    pub(crate) fn set_synthetic_instances(
        &mut self,
        city_gen: u64,
        instances: Vec<BuildingInstanceSnapshot>,
    ) -> FeedUpdate {
        if city_gen == 0 {
            let changed = self.city_generation != 0 || !self.latest.is_empty();
            self.city_generation = 0;
            self.last_game_ptr = 0;
            self.latest.clear();
            self.by_ref.clear();
            return FeedUpdate {
                generation_changed: changed,
                changed,
            };
        }
        let mut latest = Vec::with_capacity(instances.len().min(MAX_BUILDING_INSTANCES));
        let mut by_ref = HashMap::new();
        for mut snapshot in instances.into_iter().take(MAX_BUILDING_INSTANCES) {
            let Ok(parsed) = BuildingRef::parse(&snapshot.building_ref) else {
                continue;
            };
            if parsed.city_gen != city_gen || parsed.uid != snapshot.uid {
                continue;
            }
            snapshot.building_ref = parsed.canonical();
            snapshot.target_symbol =
                find_resource_by_tgi(snapshot.target).map(|entry| entry.symbol.to_string());
            let index = latest.len();
            latest.push(snapshot);
            by_ref.insert(parsed, index);
        }
        let generation_changed = self.city_generation != city_gen;
        let changed = generation_changed || !snapshots_equal(&self.latest, &latest);
        if city_gen >= self.next_city_generation {
            self.next_city_generation = city_gen.wrapping_add(1);
            if self.next_city_generation == 0 {
                self.next_city_generation = 1;
            }
        }
        self.city_generation = city_gen;
        self.last_game_ptr = 0;
        self.latest = latest;
        self.by_ref = by_ref;
        FeedUpdate {
            generation_changed,
            changed,
        }
    }

    /// Apply one game-thread live observation, bumping the city generation on pointer change or
    /// city exit (`game_ptr == 0`).
    pub(crate) fn apply_live_observation(
        &mut self,
        observation: LiveBuildingObservation,
    ) -> FeedUpdate {
        if observation.game_ptr == 0 {
            let changed = self.city_generation != 0 || !self.latest.is_empty();
            self.city_generation = 0;
            self.last_game_ptr = 0;
            self.latest.clear();
            self.by_ref.clear();
            return FeedUpdate {
                generation_changed: changed,
                changed,
            };
        }
        let generation_changed =
            self.city_generation == 0 || self.last_game_ptr != observation.game_ptr;
        if generation_changed {
            let generation = self.allocate_generation();
            self.city_generation = generation;
            self.last_game_ptr = observation.game_ptr;
            let (latest, by_ref) = build_snapshots(generation, observation.instances);
            self.latest = latest;
            self.by_ref = by_ref;
            return FeedUpdate {
                generation_changed: true,
                changed: true,
            };
        }
        let (latest, by_ref) = build_snapshots(self.city_generation, observation.instances);
        let changed = !snapshots_equal(&self.latest, &latest);
        self.latest = latest;
        self.by_ref = by_ref;
        FeedUpdate {
            generation_changed: false,
            changed,
        }
    }

    /// Allocate the next non-zero monotonic city generation.
    fn allocate_generation(&mut self) -> u64 {
        let generation = self.next_city_generation;
        self.next_city_generation = generation.wrapping_add(1);
        if self.next_city_generation == 0 {
            self.next_city_generation = 1;
        }
        generation
    }
}

/// Build snapshots and their index map for one active city generation.
fn build_snapshots(
    city_generation: u64,
    raw: Vec<RawBuildingInstance>,
) -> (Vec<BuildingInstanceSnapshot>, HashMap<BuildingRef, usize>) {
    let mut latest = Vec::with_capacity(raw.len().min(MAX_BUILDING_INSTANCES));
    let mut by_ref = HashMap::new();
    for instance in raw.into_iter().take(MAX_BUILDING_INSTANCES) {
        let Some(reference) =
            BuildingRef::new(city_generation, instance.slot, instance.stamp, instance.uid)
        else {
            continue;
        };
        let snapshot = BuildingInstanceSnapshot {
            building_ref: reference.canonical(),
            unit_id: instance.unit_id,
            uid: instance.uid,
            entry_index: instance.entry_index,
            target: instance.target,
            target_symbol: find_resource_by_tgi(instance.target)
                .map(|entry| entry.symbol.to_string()),
            position: instance.position,
            map_uv: instance.map_uv,
        };
        let index = latest.len();
        latest.push(snapshot);
        by_ref.insert(reference, index);
    }
    (latest, by_ref)
}

/// Compare snapshots by exact bit patterns for every float coordinate.
fn snapshots_equal(left: &[BuildingInstanceSnapshot], right: &[BuildingInstanceSnapshot]) -> bool {
    left.len() == right.len()
        && left.iter().zip(right).all(|(left, right)| {
            left.building_ref == right.building_ref
                && left.unit_id == right.unit_id
                && left.uid == right.uid
                && left.entry_index == right.entry_index
                && left.target == right.target
                && left.target_symbol == right.target_symbol
                && left.position[0].to_bits() == right.position[0].to_bits()
                && left.position[1].to_bits() == right.position[1].to_bits()
                && left.position[2].to_bits() == right.position[2].to_bits()
                && left.map_uv[0].to_bits() == right.map_uv[0].to_bits()
                && left.map_uv[1].to_bits() == right.map_uv[1].to_bits()
        })
}

/// Initialize the retail x86 read-only building feed collector.
///
/// On verified x86 `SimCity.exe 10.3.6.0` this enforces `verified_retail_file`, checks the
/// compile-time SHA-256 pin, and resolves the `SC::RegionGame` getter (`RVA 0x0023_82A0`) once,
/// failing closed when any check fails. On x64, non-Windows, and test builds it is a safe no-op
/// returning `Ok(())`.
#[cfg(all(windows, target_pointer_width = "32", not(test)))]
pub fn initialize_building_feed(verified_retail_file: bool) -> Result<(), String> {
    crate::prop_building_feed_native::initialize(verified_retail_file)
}

/// Safe no-op stub on x64, non-Windows, and test builds.
#[cfg(not(all(windows, target_pointer_width = "32", not(test))))]
pub fn initialize_building_feed(_verified_retail_file: bool) -> Result<(), String> {
    Ok(())
}

/// Read the live building feed on the game thread from verified retail `SimCity.exe` memory.
///
/// Returns an inactive observation without reading game memory unless
/// [`initialize_building_feed`] succeeded for the verified retail executable.
#[cfg(all(windows, target_pointer_width = "32", not(test)))]
pub(crate) fn collect_live_building_observation() -> Result<LiveBuildingObservation, String> {
    crate::prop_building_feed_native::collect_live_building_observation()
}

/// Safe non-x86/test stub: no live retail feed is read, so synthetic feed state stays authoritative.
#[cfg(not(all(windows, target_pointer_width = "32", not(test))))]
pub(crate) fn collect_live_building_observation() -> Result<LiveBuildingObservation, String> {
    Err("retail x86 building feed collector is unavailable on this target".into())
}
