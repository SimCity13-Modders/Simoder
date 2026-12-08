#![forbid(unsafe_code)]

//! Dynamic per-`environment_id` city dimension profiles and lock-free vanilla fast-path gating.
//!
//! Mods register [`CityDimensionProfile`] entries keyed by a host `environment_id` (`u64`)
//! with strict owner-scoping and bounded capacity, without embedding any map definitions
//! or terrain generators inside `simoder-d3d9`.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Vanilla SimCity city edge length in meters (`2048 m`).
pub const VANILLA_CITY_SIDE_METERS: u32 = 2048;

/// Fixed world-space width in meters of a single `cZoningGrid` chunk (`256 m`).
pub const ZONING_CHUNK_WIDTH_METERS: u32 = 256;

/// Maximum supported custom city edge length in meters (`32 768 m`).
pub const MAX_CUSTOM_CITY_SIDE_METERS: u32 = 32_768;

/// Maximum profiles a single mod owner may register.
pub const MAX_PROFILES_PER_OWNER: usize = 64;

/// Maximum total profiles retained in [`RegionEnvironmentRegistry`].
pub const MAX_TOTAL_PROFILES: usize = 512;

/// Retail `SC::cCameraControllerGlide` target constraint scale (`0.996f`) at
/// [`super::RegionSeam::CameraConstrainTarget`].
///
/// The retail `10.3.6.0` value does not depend on the active city dimension, so it is written
/// once through [`ActiveRegionScalars::camera_constrain_scale_bits`] and the patched `imm32`
/// operand always addresses that atomic word. A dimension-dependent constraint can replace the
/// stored value without moving the patch target.
pub const CAMERA_CONSTRAIN_SCALE: f32 = 0.996;

/// Validation errors returned when constructing a [`CityDimensionProfile`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RegionProfileError {
    /// `side_meters` must be a power of two in `2048..=32768`.
    #[error("side_meters ({0}) must be a power of two between 2048 and 32768")]
    InvalidSideMeters(u32),
    /// `eco_side` must be a non-zero power of two not exceeding `2048`.
    #[error("eco_side ({0}) must be a non-zero power of two <= 2048")]
    InvalidEcoSide(u32),
    /// `f0_side` must be a power of two in `256..=4096`.
    #[error("f0_side ({0}) must be a power of two between 256 and 4096")]
    InvalidF0Side(u32),
    /// `control_rt_side` must be a power of two in `1024..=4096`.
    #[error("control_rt_side ({0}) must be a power of two between 1024 and 4096")]
    InvalidControlRtSide(u32),
    /// `physics_face` must be non-zero, divisible by `eco_side`, and divide `control_rt_side`.
    #[error(
        "physics_face ({physics_face}) must be > 0, divisible by eco_side ({eco_side}), and divide control_rt_side ({control_rt_side})"
    )]
    IncompatiblePhysicsFace {
        /// Requested terrain physics face resolution.
        physics_face: u32,
        /// Requested `cEcoGame` grid side.
        eco_side: u32,
        /// Requested `controlMap*` render target side.
        control_rt_side: u32,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawCityDimensionProfile {
    side_meters: u32,
    eco_side: u32,
    f0_side: u32,
    physics_face: u32,
    control_rt_side: u32,
}

/// Dimension parameters describing one custom or vanilla city `environment`.
///
/// Fields are private and validated on both [`Self::new`] and [`Deserialize`] so
/// invariants (`side_meters >= 2048`, power-of-two bounds, `UpdatePhysicsMap` divisibility)
/// cannot be bypassed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawCityDimensionProfile", rename_all = "camelCase")]
pub struct CityDimensionProfile {
    side_meters: u32,
    eco_side: u32,
    f0_side: u32,
    physics_face: u32,
    control_rt_side: u32,
}

impl TryFrom<RawCityDimensionProfile> for CityDimensionProfile {
    type Error = RegionProfileError;

    fn try_from(raw: RawCityDimensionProfile) -> Result<Self, Self::Error> {
        Self::new(
            raw.side_meters,
            raw.eco_side,
            raw.f0_side,
            raw.physics_face,
            raw.control_rt_side,
        )
    }
}

impl CityDimensionProfile {
    /// Construct and validate a [`CityDimensionProfile`].
    ///
    /// Enforces power-of-two bounds and the integer divisibility invariants required by
    /// `UpdatePhysicsMap` (`physics_face % eco_side == 0` and `control_rt_side % physics_face == 0`).
    pub fn new(
        side_meters: u32,
        eco_side: u32,
        f0_side: u32,
        physics_face: u32,
        control_rt_side: u32,
    ) -> Result<Self, RegionProfileError> {
        if !(VANILLA_CITY_SIDE_METERS..=MAX_CUSTOM_CITY_SIDE_METERS).contains(&side_meters)
            || !side_meters.is_power_of_two()
        {
            return Err(RegionProfileError::InvalidSideMeters(side_meters));
        }
        if eco_side == 0 || eco_side > 2048 || !eco_side.is_power_of_two() {
            return Err(RegionProfileError::InvalidEcoSide(eco_side));
        }
        if !(256..=4096).contains(&f0_side) || !f0_side.is_power_of_two() {
            return Err(RegionProfileError::InvalidF0Side(f0_side));
        }
        if !(1024..=4096).contains(&control_rt_side) || !control_rt_side.is_power_of_two() {
            return Err(RegionProfileError::InvalidControlRtSide(control_rt_side));
        }
        if physics_face == 0
            || !physics_face.is_multiple_of(eco_side)
            || !control_rt_side.is_multiple_of(physics_face)
        {
            return Err(RegionProfileError::IncompatiblePhysicsFace {
                physics_face,
                eco_side,
                control_rt_side,
            });
        }
        Ok(Self {
            side_meters,
            eco_side,
            f0_side,
            physics_face,
            control_rt_side,
        })
    }

    /// Standard retail `2048 m` city profile.
    pub const fn vanilla() -> Self {
        Self {
            side_meters: VANILLA_CITY_SIDE_METERS,
            eco_side: 128,
            f0_side: 256,
            physics_face: 256,
            control_rt_side: 1024,
        }
    }

    /// World-space city side length in meters (`2048`..`32768`).
    pub const fn side_meters(&self) -> u32 {
        self.side_meters
    }

    /// `cEcoGame` simulation grid cells per edge.
    pub const fn eco_side(&self) -> u32 {
        self.eco_side
    }

    /// `BuildMapBlockingGeometry` (`0x03E421F0`) pixel dimension per edge.
    pub const fn f0_side(&self) -> u32 {
        self.f0_side
    }

    /// Terrain physics face resolution.
    pub const fn physics_face(&self) -> u32 {
        self.physics_face
    }

    /// `controlMap*` render-target resolution (`1024`, `2048`, or `4096`).
    pub const fn control_rt_side(&self) -> u32 {
        self.control_rt_side
    }

    /// Return `true` when this profile matches stock `2048 m` dimensions.
    pub const fn is_vanilla(&self) -> bool {
        self.side_meters == VANILLA_CITY_SIDE_METERS
            && self.eco_side == 128
            && self.f0_side == 256
            && self.physics_face == 256
            && self.control_rt_side == 1024
    }

    /// Half-extent in meters (`side_meters / 2`), matching `terrainScale` / `stampHalf`.
    pub fn half_extent_meters(&self) -> f32 {
        self.side_meters as f32 * 0.5
    }

    /// Number of `256 m` `cZoningGrid` chunks along one edge: `(side_meters / 256) - 1`.
    pub const fn chunk_grid_side(&self) -> u32 {
        (self.side_meters / ZONING_CHUNK_WIDTH_METERS) - 1
    }

    /// Total `cZoningGrid` chunk slots (`chunk_grid_side²`, e.g. `16_129` for `32 768 m`).
    pub const fn chunk_count(&self) -> usize {
        let side = self.chunk_grid_side() as usize;
        side * side
    }

    /// Bit shift (`log2(f0_side)`) used by `BuildMapBlockingGeometry` (`0x03E421F0`).
    pub const fn f0_shift(&self) -> u8 {
        self.f0_side.trailing_zeros() as u8
    }

    /// Constant vector loaded into shader slot `730` (`flatteningExpansion`).
    pub fn flattening_slot_730(&self) -> [f32; 4] {
        [1.0, 0.0, 1.0 / (self.side_meters as f32), 0.5]
    }
}

/// Lock-free runtime scalars read directly by x86 mid-function detours (`10.3.6.0`).
///
/// Initialized to stock `2048 m` values and updated atomically on environment transitions.
#[repr(C)]
pub struct ActiveRegionScalars {
    /// Active `flatScale` / `stampHalf` (`1024.0f` for vanilla).
    pub half_extent_bits: AtomicU32,
    /// Active `side_meters` as `f32` bits (`2048.0f` for vanilla).
    pub side_meters_f32_bits: AtomicU32,
    /// Active `physics_face` (`256` for vanilla).
    pub physics_face: AtomicU32,
    /// Active `f0_shift` (`8` for vanilla `256×256`).
    pub f0_shift: AtomicU8,
    /// Active `[eco_side, eco_side]` pair (`[128, 128]` for vanilla).
    pub eco_side_pair: [AtomicU32; 2],
    /// Active `cCameraControllerGlide` target constraint scale (`0.996f` for vanilla).
    pub camera_constrain_scale_bits: AtomicU32,
    /// Active shader slot `730` (`flatteningExpansion`) `[1.0, 0.0, 1/side, 0.5]` vector.
    pub flattening_slot_730_bits: [AtomicU32; 4],
}

impl ActiveRegionScalars {
    const fn vanilla() -> Self {
        Self {
            half_extent_bits: AtomicU32::new(1024.0f32.to_bits()),
            side_meters_f32_bits: AtomicU32::new(2048.0f32.to_bits()),
            physics_face: AtomicU32::new(256),
            f0_shift: AtomicU8::new(8),
            eco_side_pair: [AtomicU32::new(128), AtomicU32::new(128)],
            camera_constrain_scale_bits: AtomicU32::new(CAMERA_CONSTRAIN_SCALE.to_bits()),
            flattening_slot_730_bits: [
                AtomicU32::new(1.0f32.to_bits()),
                AtomicU32::new(0.0f32.to_bits()),
                AtomicU32::new((1.0f32 / 2048.0f32).to_bits()),
                AtomicU32::new(0.5f32.to_bits()),
            ],
        }
    }

    fn apply(&self, profile: &CityDimensionProfile) {
        let flat = profile.flattening_slot_730();
        self.half_extent_bits
            .store(profile.half_extent_meters().to_bits(), Ordering::Release);
        self.side_meters_f32_bits
            .store((profile.side_meters as f32).to_bits(), Ordering::Release);
        self.physics_face
            .store(profile.physics_face, Ordering::Release);
        self.f0_shift.store(profile.f0_shift(), Ordering::Release);
        self.eco_side_pair[0].store(profile.eco_side, Ordering::Release);
        self.eco_side_pair[1].store(profile.eco_side, Ordering::Release);
        self.camera_constrain_scale_bits
            .store(CAMERA_CONSTRAIN_SCALE.to_bits(), Ordering::Release);
        for (slot, val) in self.flattening_slot_730_bits.iter().zip(flat) {
            slot.store(val.to_bits(), Ordering::Release);
        }
    }
}

#[derive(Debug, Clone)]
struct RegisteredProfile {
    owner: String,
    profile: CityDimensionProfile,
}

#[derive(Default)]
struct RegistryState {
    profiles: BTreeMap<u64, RegisteredProfile>,
    active_env: Option<u64>,
}

/// Opaque reversible snapshot of one owner's profiles plus the registry selection.
///
/// Produced by [`RegionEnvironmentRegistry::snapshot_owner`] and consumed by the reload
/// transaction, so a rejected publication restores both the profile set and the selected
/// `environment_id`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OwnerProfileSnapshot {
    profiles: Vec<(u64, CityDimensionProfile)>,
    active_env: Option<u64>,
}

/// Thread-safe, owner-scoped registry of per-`environment_id` custom city dimension profiles.
///
/// Tracks whether a non-vanilla profile is currently active in an [`AtomicBool`] so
/// vanilla `2048 m` hook fast-paths avoid taking the mutex.
pub struct RegionEnvironmentRegistry {
    custom_active: AtomicBool,
    scalars: ActiveRegionScalars,
    state: Mutex<RegistryState>,
}

impl Default for RegionEnvironmentRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl RegionEnvironmentRegistry {
    /// Create an empty registry with no active custom environment.
    pub const fn new() -> Self {
        Self {
            custom_active: AtomicBool::new(false),
            scalars: ActiveRegionScalars::vanilla(),
            state: Mutex::new(RegistryState {
                profiles: BTreeMap::new(),
                active_env: None,
            }),
        }
    }

    /// Borrow the lock-free [`ActiveRegionScalars`] block read by x86 detours.
    #[inline]
    pub fn active_scalars(&self) -> &ActiveRegionScalars {
        &self.scalars
    }

    /// Borrow the lock-free custom-active [`AtomicBool`] flag read by x86 detours.
    #[inline]
    pub fn custom_active_flag(&self) -> &AtomicBool {
        &self.custom_active
    }

    /// Fast lock-free check used by native hooks to bypass custom paths for vanilla `2048 m`.
    #[inline]
    pub fn is_custom_active(&self) -> bool {
        self.custom_active.load(Ordering::Acquire)
    }

    /// Currently selected `environment_id` (`None` when no environment is activated).
    ///
    /// An activated [`CityDimensionProfile::vanilla`] profile is a legal selection, so this
    /// accessor may return `Some` while [`Self::is_custom_active`] is `false` and
    /// [`Self::active_profile`] is `None`.
    #[inline]
    pub fn active_environment_id(&self) -> Option<u64> {
        self.state.lock().active_env
    }

    /// Re-derive the lock-free scalars and custom-active flag from the stored state.
    ///
    /// Every registry mutation funnels through this helper so the native fast-path flag can
    /// never disagree with the active `environment_id` after a profile is replaced, pruned,
    /// or removed while active.
    fn refresh_active(&self, state: &mut RegistryState) {
        let active = state
            .active_env
            .and_then(|id| state.profiles.get(&id))
            .map(|entry| entry.profile);
        match active {
            Some(profile) => {
                self.scalars.apply(&profile);
                self.custom_active
                    .store(!profile.is_vanilla(), Ordering::Release);
            }
            None => {
                state.active_env = None;
                self.scalars.apply(&CityDimensionProfile::vanilla());
                self.custom_active.store(false, Ordering::Release);
            }
        }
    }

    /// Register or replace the [`CityDimensionProfile`] for `environment_id` under `owner`.
    ///
    /// Enforces per-owner and global capacity limits and rejects cross-owner overwrites.
    pub fn register_profile(
        &self,
        owner: &str,
        environment_id: u64,
        profile: CityDimensionProfile,
    ) -> Result<(), String> {
        let mut state = self.state.lock();
        if let Some(existing) = state.profiles.get(&environment_id) {
            if existing.owner != owner {
                return Err(format!(
                    "region environment {environment_id} is already owned by '{}'",
                    existing.owner
                ));
            }
        } else {
            if state.profiles.len() >= MAX_TOTAL_PROFILES {
                return Err(format!(
                    "global region environment limit ({MAX_TOTAL_PROFILES}) reached"
                ));
            }
            let owner_count = state.profiles.values().filter(|p| p.owner == owner).count();
            if owner_count >= MAX_PROFILES_PER_OWNER {
                return Err(format!(
                    "owner '{owner}' reached region environment limit ({MAX_PROFILES_PER_OWNER})"
                ));
            }
        }

        state.profiles.insert(
            environment_id,
            RegisteredProfile {
                owner: owner.to_string(),
                profile,
            },
        );
        self.refresh_active(&mut state);
        Ok(())
    }

    /// Atomically replace the complete profile set owned by `owner`.
    ///
    /// Validates the post-replacement set under a single lock before any mutation: duplicate
    /// `environment_id` entries collapse to the last value (matching [`Self::register_profile`]
    /// update semantics), the deduplicated set must fit [`MAX_PROFILES_PER_OWNER`], no entry may
    /// collide with another owner, and the resulting total must fit [`MAX_TOTAL_PROFILES`].
    ///
    /// On success the profiles a hot-reloaded generation no longer registers are pruned, so an
    /// obsolete `environment_id` can never stay registered forever, and the active scalars are
    /// re-derived: a replaced active profile re-applies its new dimensions and a pruned active
    /// profile restores the vanilla `2048 m` fast-path.
    ///
    /// # Errors
    ///
    /// Returns the validation error without mutating any state, so a caller that commits other
    /// authoring effects afterwards can still fail atomically.
    pub fn replace_owner_profiles(
        &self,
        owner: &str,
        entries: &[(u64, CityDimensionProfile)],
    ) -> Result<(), String> {
        let deduplicated: BTreeMap<u64, CityDimensionProfile> =
            entries.iter().copied().collect();
        if deduplicated.len() > MAX_PROFILES_PER_OWNER {
            return Err(format!(
                "owner '{owner}' reached region environment limit ({MAX_PROFILES_PER_OWNER})"
            ));
        }

        let mut state = self.state.lock();
        for &environment_id in deduplicated.keys() {
            if let Some(existing) = state.profiles.get(&environment_id)
                && existing.owner != owner
            {
                return Err(format!(
                    "region environment {environment_id} is already owned by '{}'",
                    existing.owner
                ));
            }
        }
        let retained = state
            .profiles
            .values()
            .filter(|entry| entry.owner != owner)
            .count();
        let total = retained.saturating_add(deduplicated.len());
        if total > MAX_TOTAL_PROFILES {
            return Err(format!(
                "global region environment limit ({MAX_TOTAL_PROFILES}) reached"
            ));
        }

        state.profiles.retain(|_, entry| entry.owner != owner);
        for (environment_id, profile) in deduplicated {
            state.profiles.insert(
                environment_id,
                RegisteredProfile {
                    owner: owner.to_string(),
                    profile,
                },
            );
        }
        self.refresh_active(&mut state);
        Ok(())
    }

    /// Return every `(environment_id, profile)` owned by `owner` for read-only introspection.
    ///
    /// The reload transaction uses [`Self::snapshot_owner`] instead, because restoring the
    /// profiles alone would not restore the selected `environment_id`.
    pub fn owner_profiles(&self, owner: &str) -> Vec<(u64, CityDimensionProfile)> {
        self.state
            .lock()
            .profiles
            .iter()
            .filter(|(_, entry)| entry.owner == owner)
            .map(|(&environment_id, entry)| (environment_id, entry.profile))
            .collect()
    }

    /// Capture the complete reversible state a failed publication must restore.
    ///
    /// The snapshot carries the owner's profiles **and** the registry's selected
    /// `environment_id`, because
    /// [`Self::replace_owner_profiles`] prunes an owner's dropped environments and a dropped
    /// environment that happened to be selected falls back to vanilla. Restoring the profiles
    /// alone would leave the city on `2048 m` scalars for the rest of the session.
    pub fn snapshot_owner(&self, owner: &str) -> OwnerProfileSnapshot {
        let state = self.state.lock();
        OwnerProfileSnapshot {
            profiles: state
                .profiles
                .iter()
                .filter(|(_, entry)| entry.owner == owner)
                .map(|(&environment_id, entry)| (environment_id, entry.profile))
                .collect(),
            active_env: state.active_env,
        }
    }

    /// Restore a [`Self::snapshot_owner`] snapshot after a failed publication.
    ///
    /// Capacity is not re-validated: restoring a previously accepted set can only return the
    /// registry to a size it already held, and the caller holds no partially applied entries
    /// for `owner` at this point.
    ///
    /// The snapshot selection is reinstated only when the aborted commit left no selection: a
    /// concurrent activation of another owner's environment must not be overwritten. A concurrent
    /// [`Self::clear_active_environment`] in the same window would be undone; the host lane
    /// serializes reload publication against activation and clearing, so this is not reachable
    /// through the exposed API today.
    pub(crate) fn restore_owner(&self, owner: &str, snapshot: &OwnerProfileSnapshot) {
        let mut state = self.state.lock();
        state.profiles.retain(|_, entry| entry.owner != owner);
        for &(environment_id, profile) in &snapshot.profiles {
            state.profiles.insert(
                environment_id,
                RegisteredProfile {
                    owner: owner.to_string(),
                    profile,
                },
            );
        }
        if state.active_env.is_none()
            && let Some(previous) = snapshot.active_env
            && state.profiles.contains_key(&previous)
        {
            state.active_env = Some(previous);
        }
        self.refresh_active(&mut state);
    }

    /// Remove `environment_id` if owned by `owner`; clears active state if it was active.
    pub fn unregister_profile(&self, owner: &str, environment_id: u64) -> bool {
        let mut state = self.state.lock();
        if state
            .profiles
            .get(&environment_id)
            .is_none_or(|entry| entry.owner != owner)
        {
            return false;
        }
        state.profiles.remove(&environment_id);
        self.refresh_active(&mut state);
        true
    }

    /// Remove all profiles owned by `owner` (called on mod revocation/unload).
    pub fn unregister_owner_profiles(&self, owner: &str) -> usize {
        let mut state = self.state.lock();
        let before = state.profiles.len();
        state.profiles.retain(|_, entry| entry.owner != owner);
        self.refresh_active(&mut state);
        before - state.profiles.len()
    }

    /// Activate `environment_id` if registered, returning its [`CityDimensionProfile`].
    pub fn activate_environment(&self, environment_id: u64) -> Option<CityDimensionProfile> {
        let mut state = self.state.lock();
        let profile = state.profiles.get(&environment_id)?.profile;
        state.active_env = Some(environment_id);
        self.refresh_active(&mut state);
        Some(profile)
    }

    /// Deactivate the current custom environment and restore the vanilla `2048 m` fast-path.
    pub fn clear_active_environment(&self) {
        let mut state = self.state.lock();
        state.active_env = None;
        self.refresh_active(&mut state);
    }

    /// Return the currently active [`CityDimensionProfile`], or `None` for vanilla `2048 m`.
    pub fn active_profile(&self) -> Option<CityDimensionProfile> {
        if !self.is_custom_active() {
            return None;
        }
        let state = self.state.lock();
        let id = state.active_env?;
        state
            .profiles
            .get(&id)
            .map(|e| e.profile)
            .filter(|p| !p.is_vanilla())
    }

    /// Look up any registered profile by `environment_id`.
    pub fn get_profile(&self, environment_id: u64) -> Option<CityDimensionProfile> {
        self.state.lock().profiles.get(&environment_id).map(|e| e.profile)
    }
}
