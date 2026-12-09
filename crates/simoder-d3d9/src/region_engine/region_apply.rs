#![forbid(unsafe_code)]

//! Apply a declared region to the loader in one step (`MiamiCenter/Simoder#50` items 3-4).
//!
//! Parsing and dimension validation live in `simoder-mods`, so a [`RegionDeclaration`] already
//! carries buildable profiles. This is the loader entry point that turns that declaration into live
//! state: reserve a slot per city through [`RegionSlotMap`], then register the profiles under the
//! declaring owner.
//!
//! Slot reservation happens before registration and is undone when registration fails, so a failed
//! declaration leaves neither a slot nor a profile behind. A profile this call *replaced* for the
//! same owner is left in place on failure: it existed before the call.

use simoder_mods::region_manifest::RegionDeclaration;
use thiserror::Error;

use super::profile::{CityDimensionProfile, RegionEnvironmentRegistry};
use super::region_slots::{RegionSlotError, RegionSlotMap};

/// Region declaration that is now registered and holds a slot per city.
#[derive(Debug, Clone, PartialEq)]
pub struct AppliedRegion {
    region_id: String,
    resources: Vec<String>,
    cities: Vec<AppliedCity>,
}

/// One applied city: its region `box`, host `environment`, reserved slot and live profile.
#[derive(Debug, Clone, PartialEq)]
pub struct AppliedCity {
    box_id: String,
    environment: u64,
    slot: u32,
    profile: CityDimensionProfile,
}

/// Why a declaration could not be applied to the loader.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RegionApplyError {
    /// A city's slot could not be reserved.
    #[error("region.city[{index}].slot: {source}")]
    Slot {
        /// Position of the offending city entry.
        index: usize,
        /// Underlying slot failure.
        source: RegionSlotError,
    },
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

    /// Slot reserved for this city.
    pub const fn slot(&self) -> u32 {
        self.slot
    }

    /// Registered dimension profile for this city.
    pub const fn profile(&self) -> CityDimensionProfile {
        self.profile
    }
}

/// Reserve slots for and register every city of `declaration` under `owner`.
///
/// # Errors
///
/// Returns [`RegionApplyError::Slot`] when a slot cannot be reserved (all earlier reservations are
/// released) and [`RegionApplyError::Register`] when the registry refuses a profile (every slot
/// reserved by this call is released and every profile it added is unregistered).
pub fn apply_region(
    registry: &RegionEnvironmentRegistry,
    slots: &mut RegionSlotMap,
    owner: &str,
    declaration: &RegionDeclaration,
) -> Result<AppliedRegion, RegionApplyError> {
    let mut reserved: Vec<u64> = Vec::with_capacity(declaration.cities().len());
    let mut cities: Vec<AppliedCity> = Vec::with_capacity(declaration.cities().len());
    for (index, city) in declaration.cities().iter().enumerate() {
        let slot = match slots.assign(city.environment(), None) {
            Ok(slot) => slot,
            Err(source) => {
                rollback(registry, slots, owner, &[], &reserved);
                return Err(RegionApplyError::Slot { index, source });
            }
        };
        reserved.push(city.environment());
        cities.push(AppliedCity {
            box_id: city.box_id().to_string(),
            environment: city.environment(),
            slot,
            profile: city.profile(),
        });
    }
    let mut registered: Vec<u64> = Vec::with_capacity(cities.len());
    for (index, city) in cities.iter().enumerate() {
        let existed = registry.get_profile(city.environment).is_some();
        if let Err(reason) = registry.register_profile(owner, city.environment, city.profile) {
            rollback(registry, slots, owner, &registered, &reserved);
            return Err(RegionApplyError::Register { index, reason });
        }
        if !existed {
            registered.push(city.environment);
        }
    }
    Ok(AppliedRegion {
        region_id: declaration.region_id().to_string(),
        resources: declaration.resources().to_vec(),
        cities,
    })
}

fn rollback(
    registry: &RegionEnvironmentRegistry,
    slots: &mut RegionSlotMap,
    owner: &str,
    registered: &[u64],
    reserved: &[u64],
) {
    for environment in registered {
        registry.unregister_profile(owner, *environment);
    }
    for environment in reserved {
        slots.release(*environment);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::region_engine::{RegionEnvironmentRegistry, RegionSlotMap};

    const OWNER: &str = "mod::superflat";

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
    fn applying_registers_profiles_and_reserves_distinct_slots() {
        let registry = RegionEnvironmentRegistry::new();
        let mut slots = RegionSlotMap::new([0]);
        let applied = apply_region(&registry, &mut slots, OWNER, &declaration(TWO_CITIES)).unwrap();

        assert_eq!(applied.region_id(), "superflat");
        assert_eq!(applied.cities().len(), 2);
        assert_eq!(applied.cities()[0].slot(), 1, "slot 0 belongs to vanilla");
        assert_eq!(applied.cities()[1].slot(), 2);
        assert_ne!(applied.cities()[0].slot(), applied.cities()[1].slot());

        assert_eq!(
            registry.get_profile(4096).map(|p| p.side_meters()),
            Some(4096),
            "the profile is live after applying"
        );
        assert_eq!(registry.owner_profiles(OWNER).len(), 2);
    }

    #[test]
    fn a_registry_rejection_releases_every_reserved_slot() {
        let registry = RegionEnvironmentRegistry::new();
        registry
            .register_profile(
                "mod::other",
                8192,
                CityDimensionProfile::new(8192, 512, 1024, 512, 2048).unwrap(),
            )
            .unwrap();
        let mut slots = RegionSlotMap::new([]);

        let error = apply_region(&registry, &mut slots, OWNER, &declaration(TWO_CITIES)).unwrap_err();
        assert!(
            matches!(error, RegionApplyError::Register { index: 1, .. }),
            "the second city is the one the registry refuses: {error}"
        );
        assert_eq!(slots.assignments().count(), 0, "the first city's slot was released");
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
    fn applying_the_same_region_twice_keeps_the_slots() {
        let registry = RegionEnvironmentRegistry::new();
        let mut slots = RegionSlotMap::new([]);
        let first = apply_region(&registry, &mut slots, OWNER, &declaration(TWO_CITIES)).unwrap();
        let second = apply_region(&registry, &mut slots, OWNER, &declaration(TWO_CITIES)).unwrap();
        let slots_of = |region: &AppliedRegion| -> Vec<u32> {
            region.cities().iter().map(|city| city.slot()).collect()
        };
        assert_eq!(slots_of(&first), slots_of(&second), "a reload keeps the reserved slots");
    }
}
