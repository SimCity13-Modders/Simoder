#![forbid(unsafe_code)]

//! Adopt the environment a city actually reports (`MiamiCenter/Simoder#52` item 2).
//!
//! [`RegionEnvironmentRegistry::activate_environment`] activates a **registered** environment and
//! otherwise returns `None`, leaving whatever was active before in place. That is wrong for a city
//! transition: a city whose environment nobody declared must run on the vanilla fast path, not on the
//! previous city's dimensions. [`adopt_city_environment`] makes that rule explicit and reports which
//! case applied, so the loader can log it instead of guessing.
//!
//! A registered environment that happens to be the vanilla profile is a legal selection (a mod may
//! declare it deliberately), so it activates like any other profile.

use super::profile::{CityDimensionProfile, RegionEnvironmentRegistry};

/// What adopting a city's environment did to the registry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvironmentAdoption {
    /// A registered profile was activated for this environment.
    Activated(CityDimensionProfile),
    /// Nobody registered this environment, so the previous selection was cleared.
    VanillaUnregistered,
}

impl EnvironmentAdoption {
    /// Whether this adoption changed the active dimensions away from vanilla.
    pub const fn is_custom(&self) -> bool {
        match self {
            Self::Activated(profile) => !profile.is_vanilla(),
            Self::VanillaUnregistered => false,
        }
    }
}

/// Activate the profile registered for `environment`, or clear the selection when none is.
///
/// The clear is the important half: without it, entering an undeclared city would keep the previous
/// city's dimensions applied, which is exactly the leak the registry's owner scoping is meant to
/// prevent.
pub fn adopt_city_environment(
    registry: &RegionEnvironmentRegistry,
    environment: u64,
) -> EnvironmentAdoption {
    match registry.activate_environment(environment) {
        Some(profile) => EnvironmentAdoption::Activated(profile),
        None => {
            registry.clear_active_environment();
            EnvironmentAdoption::VanillaUnregistered
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWNER: &str = "mod::superflat";

    fn profile(side: u32) -> CityDimensionProfile {
        let eco = (side / 16).max(128);
        let f0 = (side / 8).max(256);
        CityDimensionProfile::new(side, eco.min(2048), f0.min(4096), 512, 2048)
            .expect("test profile is valid")
    }

    #[test]
    fn a_registered_environment_is_activated() {
        let registry = RegionEnvironmentRegistry::new();
        registry.register_profile(OWNER, 4096, profile(4096)).unwrap();
        let adoption = adopt_city_environment(&registry, 4096);
        assert!(adoption.is_custom());
        assert_eq!(registry.active_environment_id(), Some(4096));
    }

    #[test]
    fn an_unregistered_environment_clears_a_stale_selection() {
        let registry = RegionEnvironmentRegistry::new();
        registry.register_profile(OWNER, 4096, profile(4096)).unwrap();
        assert!(adopt_city_environment(&registry, 4096).is_custom());

        // Entering an undeclared city must not keep the 4096 m dimensions.
        let adoption = adopt_city_environment(&registry, 8192);
        assert_eq!(adoption, EnvironmentAdoption::VanillaUnregistered);
        assert_eq!(registry.active_environment_id(), None);
        assert!(!registry.is_custom_active());
    }

    #[test]
    fn a_declared_vanilla_environment_is_a_legal_selection() {
        let registry = RegionEnvironmentRegistry::new();
        registry
            .register_profile(OWNER, 7, CityDimensionProfile::vanilla())
            .unwrap();
        let adoption = adopt_city_environment(&registry, 7);
        assert_eq!(
            adoption,
            EnvironmentAdoption::Activated(CityDimensionProfile::vanilla())
        );
        assert!(!adoption.is_custom(), "vanilla dimensions are not a custom city");
        assert_eq!(registry.active_environment_id(), Some(7));
    }
}
