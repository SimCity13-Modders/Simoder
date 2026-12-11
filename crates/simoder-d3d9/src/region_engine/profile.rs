#![forbid(unsafe_code)]

//! Dynamic per-`environment_id` city dimension profiles and lock-free vanilla fast-path gating.
//!
//! Mods register [`CityDimensionProfile`] entries keyed by a host `environment_id` (`u64`)
//! with strict owner-scoping and bounded capacity, without embedding any map definitions
//! or terrain generators inside `simoder-d3d9`.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};

use parking_lot::Mutex;

pub use simoder_formats::region_profile::{
    CityDimensionProfile, MAX_CUSTOM_CITY_SIDE_METERS, RegionProfileError,
    VANILLA_CITY_SIDE_METERS, ZONING_CHUNK_WIDTH_METERS,
};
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

/// Retail `PlayArea` half extent on the vertical axis (`1024.0f`) and for the vanilla `2048 m`
/// horizontal box.
///
/// `cEcoGame::InitGame` keeps the retail vertical `[-1024, 1024]` span for a custom profile: the
/// authored height field must stay inside it and only the horizontal play plane is widened.
pub const PLAY_AREA_HALF_EXTENT: f32 = 1024.0;

/// Derive the `cEcoGame` `PlayArea` bounding box from `profile`.
///
/// The returned array is `[min_x, min_y, min_z, max_x, max_y, max_z]` in meters, the same shape as
/// the retail `PlayArea` property (`0x07E0AC05`). X/Y span `±side_meters / 2` so the derived play
/// cell stays `side_meters / eco_side`; Z keeps the retail `±`[`PLAY_AREA_HALF_EXTENT`]. The
/// vanilla `2048 m` profile reproduces the stock `±1024` box exactly, which is what the vanilla
/// fast-path replays byte-for-byte.
pub fn play_area_bounds(profile: &CityDimensionProfile) -> [f32; 6] {
    let half = profile.half_extent_meters();
    [
        -half,
        -half,
        -PLAY_AREA_HALF_EXTENT,
        half,
        half,
        PLAY_AREA_HALF_EXTENT,
    ]
}


/// Lock-free runtime scalars read directly by x86 mid-function detours (`10.3.6.0`).
///
/// Initialized to stock `2048 m` values and updated atomically on environment transitions.
#[repr(C)]
pub struct ActiveRegionScalars {
    /// Active `flatScale` / `stampHalf` (`1024.0f` for vanilla).
    pub half_extent_bits: AtomicU32,
    /// Active `side_meters` as `f32` bits (`2048.0f` for vanilla).
    ///
    /// This is the process-owned city width. The `cTerrainPage::StampTheMaps` half-extent and
    /// ortho-align stubs and the two control-map ortho readers
    /// ([`super::RegionSeam::ControlExtentX`] / [`super::RegionSeam::ControlExtentY`]) address this
    /// word directly, so every profile mutation re-publishes it in one atomic store and no retail
    /// `.text`/data cell is ever written with a city dimension. The retail environment cells
    /// themselves stay untouched at their `2048 m` page-lattice values (see
    /// [`super::terrain_page`]).
    pub side_meters_f32_bits: AtomicU32,
    /// Active city map width expressed in retail page units (`side_meters / 2048`).
    ///
    /// `1.0` for vanilla and `4.0` for the `8 km` profile. The
    /// [`super::RegionSeam::StampWidth`] stub loads this word and then executes the untouched retail
    /// `divss xmm0, [esp+50h]` (`1 / (1 << mip)`), so the resulting source-overlap bound is the
    /// city map width divided by the actual `2048 << mip` page size. It is the width of the source
    /// patch the write-back stamps, never the page-lattice unit itself (which stays `2048`).
    pub stamp_cull_width_bits: AtomicU32,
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
    /// Active clip half extent the compiled control-decal / data-view overlay `ps_3_0` programs
    /// receive in their `def` constant buffer (`1024.0f` retail, `side_meters / 2` custom).
    ///
    /// [`super::RegionSeam::CreatePixelShaderCache`]'s selector reads this word (and
    /// [`Self::shader_uv_scale_bits`]) instead of deriving a dimension inside the detour, so a
    /// profile mutation re-targets the same rewrite rule and the retail bytes stay untouched. The
    /// vertex seam ([`super::RegionSeam::CreateVertexShaderCache`]) reads only
    /// [`Self::shader_uv_scale_bits`]; the clip word stays published with the profile so both
    /// selectors snapshot one coherent plan.
    pub shader_clip_half_extent_bits: AtomicU32,
    /// Active world-to-UV scale the compiled control-decal / data-view overlay `ps_3_0` and the
    /// terrain control-map `vs_3_0` programs receive in their `def` constant buffer
    /// (`1 / 2048` retail, `1 / side_meters` custom).
    ///
    /// Read by both compiled-shader-cache selectors; see [`Self::shader_clip_half_extent_bits`].
    pub shader_uv_scale_bits: AtomicU32,
    /// Active `cEcoGame` `PlayArea` bounding box
    /// `[min_x, min_y, min_z, max_x, max_y, max_z]` in meters (`±1024` on every axis for vanilla).
    ///
    /// Written by the [`super::RegionSeam::EcoGameBounds`] stub into the `cEcoGame` `PlayArea`
    /// mirror, from which retail `InitGame` derives the six play-cell fields at `+0x434`.
    pub play_area_bounds: [AtomicU32; 6],
    /// Active profile `environment_id` (`0` when no environment is active), read by the
    /// `cEcoGame::InitGame` instance gate.
    ///
    /// `cEcoGame::Read` stores the EGB environment in `[cEcoGame+0x3D4]` before `InitGame`, so the
    /// gate compares that field with this value and keeps the retail bytes for any other instance
    /// (notably the region game, whose state environment differs from the city profile). The high
    /// half is compared to zero in the stub because the EGB field is only 32 bits, so an id that
    /// does not fit a `u32` fails closed to the vanilla path.
    pub environment_id: AtomicU64,
    /// EGB environment of the most recently initialized `cEcoGame` instance (`[cEcoGame+0x3D4]`).
    ///
    /// The shared instance gate writes this field on **every** `cEcoGame::InitGame` (city and
    /// region game alike), which is what makes the city context observable to the process-wide
    /// terrain sites: they have no `cEcoGame` instance to read. The city instance publishes the
    /// profile's city environment and the region game publishes its own authored environment, so
    /// comparing this value with [`Self::environment_id`] is the second level of the two-level
    /// custom-dimension gate described on [`RegionEnvironmentRegistry::is_city_custom_active`].
    pub city_environment: AtomicU32,
    /// Whether [`Self::city_environment`] was published by at least one `cEcoGame::InitGame`.
    ///
    /// Guards the two-level gate against a profile whose `environment_id` is `0`: before any
    /// `cEcoGame` initialized, `city_environment` is `0` too, and that must not count as a match.
    pub city_environment_known: AtomicBool,
}

impl ActiveRegionScalars {
    const fn vanilla() -> Self {
        Self {
            half_extent_bits: AtomicU32::new(1024.0f32.to_bits()),
            side_meters_f32_bits: AtomicU32::new(2048.0f32.to_bits()),
            // The vanilla city map is exactly one retail page wide, so `side / page unit` is `1.0`.
            stamp_cull_width_bits: AtomicU32::new(1.0f32.to_bits()),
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
            shader_clip_half_extent_bits: AtomicU32::new(
                super::shader_constants::RETAIL_CLIP_HALF_EXTENT.to_bits(),
            ),
            shader_uv_scale_bits: AtomicU32::new(
                super::shader_constants::RETAIL_UV_SCALE.to_bits(),
            ),
            play_area_bounds: [
                AtomicU32::new((-PLAY_AREA_HALF_EXTENT).to_bits()),
                AtomicU32::new((-PLAY_AREA_HALF_EXTENT).to_bits()),
                AtomicU32::new((-PLAY_AREA_HALF_EXTENT).to_bits()),
                AtomicU32::new(PLAY_AREA_HALF_EXTENT.to_bits()),
                AtomicU32::new(PLAY_AREA_HALF_EXTENT.to_bits()),
                AtomicU32::new(PLAY_AREA_HALF_EXTENT.to_bits()),
            ],
            environment_id: AtomicU64::new(0),
            city_environment: AtomicU32::new(0),
            city_environment_known: AtomicBool::new(false),
        }
    }

    fn apply(&self, profile: &CityDimensionProfile) {
        let flat = profile.flattening_slot_730();
        self.half_extent_bits
            .store(profile.half_extent_meters().to_bits(), Ordering::Release);
        self.side_meters_f32_bits
            .store((profile.side_meters() as f32).to_bits(), Ordering::Release);
        self.stamp_cull_width_bits.store(
            (profile.side_meters() as f32 / super::terrain_page::PAGE_LATTICE_METERS).to_bits(),
            Ordering::Release,
        );
        self.physics_face
            .store(profile.physics_face(), Ordering::Release);
        self.f0_shift.store(profile.f0_shift(), Ordering::Release);
        self.eco_side_pair[0].store(profile.eco_side(), Ordering::Release);
        self.eco_side_pair[1].store(profile.eco_side(), Ordering::Release);
        self.camera_constrain_scale_bits
            .store(CAMERA_CONSTRAIN_SCALE.to_bits(), Ordering::Release);
        for (slot, val) in self.flattening_slot_730_bits.iter().zip(flat) {
            slot.store(val.to_bits(), Ordering::Release);
        }
        self.shader_clip_half_extent_bits
            .store(profile.half_extent_meters().to_bits(), Ordering::Release);
        self.shader_uv_scale_bits.store(
            (1.0f32 / profile.side_meters() as f32).to_bits(),
            Ordering::Release,
        );
        for (slot, val) in self.play_area_bounds.iter().zip(play_area_bounds(profile)) {
            slot.store(val.to_bits(), Ordering::Release);
        }
    }

    /// Snapshot the six `PlayArea` floats the [`super::RegionSeam::EcoGameBounds`] stub writes.
    pub fn play_area_bounds(&self) -> [f32; 6] {
        std::array::from_fn(|index| {
            f32::from_bits(self.play_area_bounds[index].load(Ordering::Acquire))
        })
    }

    /// Snapshot the two compiled-program constants both shader-cache selectors rewrite.
    ///
    /// The selectors run on the game's shader-cache mount thread and read the words through this
    /// accessor, so a profile activation (or a clear back to vanilla) is observed without taking
    /// the registry mutex inside the detour.
    pub fn shader_constant_plan(&self) -> super::shader_constants::ShaderConstantPlan {
        super::shader_constants::ShaderConstantPlan {
            clip_half_extent: f32::from_bits(
                self.shader_clip_half_extent_bits.load(Ordering::Acquire),
            ),
            uv_scale: f32::from_bits(self.shader_uv_scale_bits.load(Ordering::Acquire)),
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
///
/// Every registry mutation re-derives the lock-free [`ActiveRegionScalars`] block, which is the
/// single publisher of the process-owned city width the native operand redirects read.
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

/// Rejection text for a cross-owner environment collision.
///
/// One `environment_id` can only carry one dimension profile, so two mods cannot both drive the
/// same city environment. The message names the owning mod and states both resolutions: enable only
/// one of the declaring mods, or author the colliding package with a distinct city environment id.
fn environment_already_owned(environment_id: u64, owner: &str) -> String {
    format!(
        "region environment {environment_id} (0x{environment_id:08X}) is already owned by '{owner}'; \
         a city environment can only have one dimension profile, so enable only one of the mods \
         that declare it, or rebuild the other package with a distinct city environment id"
    )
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

    /// The single two-level custom-dimension decision every gated site consults.
    ///
    /// A custom `CityDimensionProfile` may only scale the **city** it was authored for. The first
    /// level is [`Self::is_custom_active`] (a non-vanilla profile is selected); the second is the
    /// `cEcoGame` context: the profile's `environment_id` must equal the EGB environment of the
    /// most recently initialized `cEcoGame` instance ([`ActiveRegionScalars::city_environment`]).
    ///
    /// `cEcoGame::Read` stores the loaded state's EGB environment in `[cEcoGame+0x3D4]` and then
    /// calls `cEcoGame::InitGame`, which the shared instance gate observes: the city instance
    /// publishes the city environment (`0xE11F2425` for the measured custom city) and the region
    /// game publishes its own authored environment (`0x6BEC5DFF`, measured). Consequently a custom
    /// profile is active for the city and inactive for the region map view, whose terrain paths
    /// run through the same process-wide sites without ever seeing a `cEcoGame` instance.
    ///
    /// The high half of the profile id must be zero because the EGB field is `u32`, and a profile
    /// whose id is `0` never matches before the first `InitGame` publishes a real environment
    /// ([`ActiveRegionScalars::city_environment_known`]). This is the exact decision the emitted
    /// x86 gate in [`super::stubs`] reproduces, so no site carries its own variant.
    #[inline]
    pub fn is_city_custom_active(&self) -> bool {
        if !self.is_custom_active() {
            return false;
        }
        if !self.scalars.city_environment_known.load(Ordering::Acquire) {
            return false;
        }
        let environment_id = self.scalars.environment_id.load(Ordering::Acquire);
        u32::try_from(environment_id)
            .is_ok_and(|id| self.scalars.city_environment.load(Ordering::Acquire) == id)
    }

    /// The active custom profile, but only while [`Self::is_city_custom_active`] holds.
    ///
    /// Native sites that substitute a dimension value (the two terrain setter detours) use this
    /// accessor instead of [`Self::active_profile`], so they fall back to the retail argument in
    /// the region map view and every other non-city context.
    pub fn active_city_profile(&self) -> Option<CityDimensionProfile> {
        if !self.is_city_custom_active() {
            return None;
        }
        self.active_profile()
    }

    /// `flatScale` value the `TerrainScaleSetter` detour forwards to the retail setter.
    ///
    /// The profile half extent applies only when the two-level gate holds; every other context
    /// (no profile, vanilla profile, region map view) forwards the retail argument unchanged so
    /// the retail terrain scale is what the game already asked for.
    pub fn terrain_scale_override(&self, retail: f32) -> f32 {
        self.active_city_profile()
            .map_or(retail, |profile| profile.half_extent_meters())
    }

    /// `maxScale` value the `TerrainMaxScaleSetter` detour forwards to the retail setter.
    ///
    /// Mirrors [`Self::terrain_scale_override`] with the profile's full side length.
    pub fn terrain_max_scale_override(&self, retail: f32) -> f32 {
        self.active_city_profile()
            .map_or(retail, |profile| profile.side_meters() as f32)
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
        // Publish the selected environment for the `InitGame` instance gate; `0` when no
        // environment is selected. Stored after the profile scalars so a concurrent reader that
        // sees a non-zero id also sees the matching dimension values.
        self.scalars
            .environment_id
            .store(state.active_env.unwrap_or(0), Ordering::Release);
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
                return Err(environment_already_owned(environment_id, &existing.owner));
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
                return Err(environment_already_owned(environment_id, &existing.owner));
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
