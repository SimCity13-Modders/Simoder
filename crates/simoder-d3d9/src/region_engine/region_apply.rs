#![forbid(unsafe_code)]

//! Apply a declared region to the loader in one step.
//!
//! Parsing and dimension validation live in `simoder-mods`, so a [`RegionDeclaration`] already
//! carries buildable profiles. This is the loader entry point that turns that declaration into live
//! state: reserve the region's one persistent slot through [`RegionSlotMap`], then register the city
//! profiles under the declaring owner.
//!
//! Slot reservation is idempotent — a region that already holds a slot keeps it — and a newly
//! reserved slot is released again when registration fails, so a failed declaration leaves neither a
//! slot nor a profile behind. A profile this call *replaced* for the same owner is left in place on
//! failure: it existed before the call.

use simoder_mods::region_manifest::RegionDeclaration;
use thiserror::Error;

use super::profile::{CityDimensionProfile, RasterResolutions, RegionEnvironmentRegistry};
use super::region_slots::{RegionSlotError, RegionSlotMap, SlotOutcome};

/// Region declaration that is now registered and holds its persistent slot.
#[derive(Debug, Clone, PartialEq)]
pub struct AppliedRegion {
    region_id: String,
    resources: Vec<String>,
    slot: u32,
    cities: Vec<AppliedCity>,
}

/// One applied city: its region `box`, host `environment` and live profile.
#[derive(Debug, Clone, PartialEq)]
pub struct AppliedCity {
    box_id: String,
    environment: u64,
    profile: CityDimensionProfile,
    rasters: RasterResolutions,
}

/// Why a declaration could not be applied to the loader.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RegionApplyError {
    /// The region's slot could not be reserved.
    #[error("region.slot: {0}")]
    Slot(RegionSlotError),
    /// The registry refused the profile.
    #[error("region.city[{index}].environment: {reason}")]
    Register {
        /// Position of the offending city entry.
        index: usize,
        /// Registry rejection text.
        reason: String,
    },
}

impl AppliedRegion {
    /// Declared region identifier.
    pub fn region_id(&self) -> &str {
        &self.region_id
    }

    /// Resource paths the region needs, in declaration order.
    pub fn resources(&self) -> &[String] {
        &self.resources
    }

    /// Persistent slot reserved for this region.
    pub const fn slot(&self) -> u32 {
        self.slot
    }

    /// Applied cities, in declaration order.
    pub fn cities(&self) -> &[AppliedCity] {
        &self.cities
    }
}

impl AppliedCity {
    /// Region `box` this city occupies.
    pub fn box_id(&self) -> &str {
        &self.box_id
    }

    /// Host `environment` id that selects this city.
    pub const fn environment(&self) -> u64 {
        self.environment
    }

    /// Registered dimension profile for this city.
    pub const fn profile(&self) -> CityDimensionProfile {
        self.profile
    }

    /// Data-raster table the policy requires of this city's authored package.
    pub const fn raster_resolutions(&self) -> RasterResolutions {
        self.rasters
    }
}

/// Reserve the region's slot for and register every city of `declaration` under `owner`.
///
/// # Errors
///
/// Returns [`RegionApplyError::Slot`] when the slot cannot be reserved and
/// [`RegionApplyError::Register`] when the registry refuses a profile. On registration failure every
/// slot this call newly reserved is released and every profile it added is unregistered.
pub fn apply_region(
    registry: &RegionEnvironmentRegistry,
    slots: &mut RegionSlotMap,
    owner: &str,
    declaration: &RegionDeclaration,
) -> Result<AppliedRegion, RegionApplyError> {
    let (slot, outcome) = slots
        .assign(declaration.region_id(), None)
        .map_err(RegionApplyError::Slot)?;
    let newly_assigned = outcome != SlotOutcome::Existing;

    let mut registered: Vec<u64> = Vec::with_capacity(declaration.cities().len());
    let mut cities: Vec<AppliedCity> = Vec::with_capacity(declaration.cities().len());
    for (index, city) in declaration.cities().iter().enumerate() {
        let existed = registry.get_profile(city.environment()).is_some();
        // Every city a region declaration names is a **declared custom** city, including the
        // Schema 4 `2 km` class whose derived dimensions equal retail: the instance gate must
        // accept its environment and the city scope must publish it, or the authored state is read
        // under the retail replay path and the load fails (`SC_CITY_LOAD_FAILED_ERROR 102`).
        if let Err(reason) =
            registry.register_declared_city_profile(owner, city.environment(), city.profile())
        {
            rollback(
                registry,
                slots,
                owner,
                &registered,
                declaration.region_id(),
                newly_assigned,
            );
            return Err(RegionApplyError::Register { index, reason });
        }
        if !existed {
            registered.push(city.environment());
        }
        cities.push(AppliedCity {
            box_id: city.box_id().to_string(),
            environment: city.environment(),
            profile: city.profile(),
            rasters: city.raster_resolutions(),
        });
    }
    Ok(AppliedRegion {
        region_id: declaration.region_id().to_string(),
        resources: declaration.resources().to_vec(),
        slot,
        cities,
    })
}

fn rollback(
    registry: &RegionEnvironmentRegistry,
    slots: &mut RegionSlotMap,
    owner: &str,
    registered: &[u64],
    region_id: &str,
    newly_assigned: bool,
) {
    for environment in registered {
        registry.unregister_profile(owner, *environment);
    }
    if newly_assigned {
        slots.release(region_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::region_engine::{
        RegionEnvironmentRegistry, RegionSlotMap, VANILLA_REGION_SLOT_COUNT,
    };

    const OWNER: &str = "mod::superflat";
    /// First region-list position a custom region may take.
    const FREE: u32 = VANILLA_REGION_SLOT_COUNT;

    fn declaration(text: &str) -> RegionDeclaration {
        serde_json::from_str(text).expect("declaration parses and validates")
    }

    const TWO_CITIES: &str = r#"{
        "id": "superflat",
        "resources": ["assets/terrain.package"],
        "city": [
            {"box": "box-a", "environment": 4096, "sideMeters": 4096},
            {"box": "box-b", "environment": 8192, "sideMeters": 8192}
        ]
    }"#;

    #[test]
    fn applying_registers_profiles_and_reserves_one_region_slot() {
        let registry = RegionEnvironmentRegistry::new();
        let mut slots = RegionSlotMap::new();
        let applied = apply_region(&registry, &mut slots, OWNER, &declaration(TWO_CITIES)).unwrap();

        assert_eq!(applied.region_id(), "superflat");
        assert_eq!(
            applied.slot(),
            FREE,
            "the first custom region takes the lowest free region-list position"
        );
        assert_eq!(slots.assigned("superflat"), Some(FREE));
        assert_eq!(applied.cities().len(), 2);
        assert_eq!(
            registry.get_profile(4096).map(|p| p.side_meters()),
            Some(4096),
            "the profile is live after applying"
        );
        assert_eq!(registry.owner_profiles(OWNER).len(), 2);
    }

    #[test]
    fn a_registry_rejection_releases_the_newly_reserved_slot() {
        let registry = RegionEnvironmentRegistry::new();
        registry
            .register_profile(
                "mod::other",
                8192,
                CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap(),
            )
            .unwrap();
        let mut slots = RegionSlotMap::new();

        let error =
            apply_region(&registry, &mut slots, OWNER, &declaration(TWO_CITIES)).unwrap_err();
        assert!(
            matches!(error, RegionApplyError::Register { index: 1, .. }),
            "the second city is the one the registry refuses: {error}"
        );
        assert_eq!(
            slots.assignments().count(),
            0,
            "the region slot was released"
        );
        assert!(
            registry.get_profile(4096).is_none(),
            "the first city's profile registration is rolled back"
        );
        assert_eq!(
            registry.get_profile(8192).map(|p| p.side_meters()),
            Some(8192),
            "the foreign profile is untouched"
        );
    }

    #[test]
    fn applying_the_same_region_twice_keeps_its_slot() {
        let registry = RegionEnvironmentRegistry::new();
        let mut slots = RegionSlotMap::new();
        let first = apply_region(&registry, &mut slots, OWNER, &declaration(TWO_CITIES)).unwrap();
        let second = apply_region(&registry, &mut slots, OWNER, &declaration(TWO_CITIES)).unwrap();
        assert_eq!(
            second.slot(),
            first.slot(),
            "a reload keeps the reserved slot"
        );
        assert_eq!(slots.assignments().count(), 1, "one region, one slot");
    }

    #[test]
    fn a_slot_reserved_before_a_failed_apply_is_not_released() {
        let registry = RegionEnvironmentRegistry::new();
        registry
            .register_profile(
                "mod::other",
                8192,
                CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap(),
            )
            .unwrap();
        let mut slots = RegionSlotMap::new();
        slots.assign("superflat", Some(20)).unwrap();

        apply_region(&registry, &mut slots, OWNER, &declaration(TWO_CITIES)).unwrap_err();
        assert_eq!(
            slots.assigned("superflat"),
            Some(20),
            "a stored slot belongs to the region, not to the failed call"
        );
    }
}
