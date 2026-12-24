#![forbid(unsafe_code)]

//! Declared region templates of the enabled region mods.
//!
//! A city's `environment` group normally comes from the city's own saved state, but a **fresh**
//! city has no readable save yet: the loader then has no byte to key the dimension profile on and
//! the engine would run vanilla dimensions against custom-size city data. The declaring mod's
//! package bakes the answer: its region template metadata carries the display name the UI reports
//! (`GetRegionDetails/<id>.template.name`), and each of the template's city sites bakes the
//! environment group its state declares.
//!
//! [`DeclaredRegionTemplates`] is the startup-resolved table from that installed data:
//! template display name → city site → registered `environment`. It is built once by
//! [`super::region_declaration_loader`] from the declared resource packages of the enabled mods and
//! only retains environments the [`super::profile::RegionEnvironmentRegistry`] actually has a
//! profile for, so the fallback can never select a profile no mod registered.
//!
//! # Fail-closed resolution
//!
//! Resolution never guesses: an unknown template, an unknown site, or a template whose city sites
//! disagree on more than one environment all report [`DeclaredEnvironment`] without a value, and
//! the caller leaves the vanilla fast path in place. That keeps retail regions (which never appear
//! in this table) untouched.

use std::collections::{BTreeMap, BTreeSet};

/// What the declared-table lookup knows about `(template, site)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeclaredEnvironment {
    /// The declared template resolves to exactly this registered environment.
    Resolved(u32),
    /// No enabled mod declares a region template with that display name.
    UnknownTemplate,
    /// The template is declared, but it has no city site with that id.
    UnknownSite,
    /// The template declares several city environments and no site disambiguated them.
    Ambiguous,
}

impl DeclaredEnvironment {
    /// The resolved environment, if the lookup was unambiguous.
    pub const fn environment(self) -> Option<u32> {
        match self {
            Self::Resolved(environment) => Some(environment),
            Self::UnknownTemplate | Self::UnknownSite | Self::Ambiguous => None,
        }
    }

    /// Stable reason text for the loader's `region-profile:` decision line.
    pub const fn reason(self) -> &'static str {
        match self {
            Self::Resolved(_) => "declared-template",
            Self::UnknownTemplate => "template-unknown",
            Self::UnknownSite => "template-site-unknown",
            Self::Ambiguous => "template-ambiguous",
        }
    }
}

/// Why one declared template was not added to the table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemplateDeclareRejection {
    /// A different mod already declared that template display name; the first one wins.
    Duplicate {
        /// Mod id that owns the retained declaration.
        owner: String,
    },
    /// The template's city environments are not registered profiles, so it cannot be adopted.
    UnregisteredEnvironment {
        /// Environment the template declares that no mod registered.
        environment: u32,
    },
}

impl TemplateDeclareRejection {
    /// Explain the rejection for an attributed loader log line.
    pub fn describe(&self) -> String {
        match self {
            Self::Duplicate { owner } => {
                format!("template is already declared by mod '{owner}'; the first declaration wins")
            }
            Self::UnregisteredEnvironment { environment } => format!(
                "city environment {environment} (0x{environment:08X}) has no registered dimension \
                 profile; the template cannot select one"
            ),
        }
    }
}

/// One declared template: the owning mod and its city `site → environment` rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclaredTemplate {
    owner: String,
    cities: BTreeMap<u32, u32>,
}

impl DeclaredTemplate {
    /// Mod id that declared this template.
    pub fn owner(&self) -> &str {
        &self.owner
    }

    /// Declared city sites, in ascending site order.
    pub fn cities(&self) -> impl Iterator<Item = (u32, u32)> + '_ {
        self.cities
            .iter()
            .map(|(&site, &environment)| (site, environment))
    }
}

/// Startup-resolved `template name → city site → registered environment` table.
///
/// A template's display name is the only identity the UI reports, and a city site id equals the
/// `<cityUid>` used by the save directory, so the pair is exactly the join the loader needs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeclaredRegionTemplates {
    templates: BTreeMap<String, DeclaredTemplate>,
}

impl DeclaredRegionTemplates {
    /// Create an empty table.
    pub const fn new() -> Self {
        Self {
            templates: BTreeMap::new(),
        }
    }

    /// Number of declared templates.
    pub fn len(&self) -> usize {
        self.templates.len()
    }

    /// Whether no enabled mod declared a region template.
    pub fn is_empty(&self) -> bool {
        self.templates.is_empty()
    }

    /// Declare one template's city sites for `owner`; only registered environments are accepted.
    ///
    /// `cities` are the `(site, environment)` rows resolved from the mod's package. The first mod
    /// that declares a template name keeps it, so the table cannot depend on package read order.
    /// A template with no city site (a regional-only template) is legal and can never resolve an
    /// environment, which is what keeps it fail-closed.
    ///
    /// # Errors
    ///
    /// Returns [`TemplateDeclareRejection`] without mutating the table when an environment has no
    /// registered profile or another mod owns the name; the table is a dynamic map bounded only by
    /// the declared packages the loader admits, with no fixed template or site count cap.
    pub fn declare(
        &mut self,
        owner: &str,
        template: &str,
        cities: &[(u32, u32)],
        registry: &super::profile::RegionEnvironmentRegistry,
    ) -> Result<(), TemplateDeclareRejection> {
        let retained: BTreeMap<u32, u32> = cities.iter().copied().collect();
        if let Some(existing) = self.templates.get(template) {
            if existing.owner == owner && existing.cities == retained {
                return Ok(());
            }
            return Err(TemplateDeclareRejection::Duplicate {
                owner: existing.owner.clone(),
            });
        }
        for &environment in retained.values() {
            if registry.get_profile(u64::from(environment)).is_none() {
                return Err(TemplateDeclareRejection::UnregisteredEnvironment { environment });
            }
        }
        self.templates.insert(
            template.to_string(),
            DeclaredTemplate {
                owner: owner.to_string(),
                cities: retained,
            },
        );
        Ok(())
    }

    /// Resolve the environment of `template`, optionally disambiguated by one city `site`.
    ///
    /// Without a site the answer is [`DeclaredEnvironment::Ambiguous`] as soon as the template
    /// declares two different environments; a single-city template therefore resolves from its
    /// name alone, which is what lets the loader activate the profile while the player is still in
    /// the region view and before the city load begins.
    pub fn resolve(&self, template: &str, site: Option<u32>) -> DeclaredEnvironment {
        let Some(declared) = self.templates.get(template) else {
            return DeclaredEnvironment::UnknownTemplate;
        };
        if let Some(site) = site {
            return match declared.cities.get(&site) {
                Some(&environment) => DeclaredEnvironment::Resolved(environment),
                None => DeclaredEnvironment::UnknownSite,
            };
        }
        let distinct: BTreeSet<u32> = declared.cities.values().copied().collect();
        match distinct.len() {
            0 => DeclaredEnvironment::UnknownSite,
            1 => distinct.first().copied().map_or(
                DeclaredEnvironment::UnknownSite,
                DeclaredEnvironment::Resolved,
            ),
            _ => DeclaredEnvironment::Ambiguous,
        }
    }

    /// The single registered environment of `template` when it declares exactly one city
    /// environment, without requiring a site id.
    pub fn single_environment(&self, template: &str) -> DeclaredEnvironment {
        self.resolve(template, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::region_engine::profile::CityDimensionProfile;
    use crate::region_engine::profile::RegionEnvironmentRegistry;

    const OWNER: &str = "simoder.superflat-region";
    const E11F2425: u32 = 0xE11F_2425;

    fn registry_with(environments: &[u32]) -> RegionEnvironmentRegistry {
        let registry = RegionEnvironmentRegistry::new();
        for &environment in environments {
            registry
                .register_profile(
                    OWNER,
                    u64::from(environment),
                    CityDimensionProfile::new(8192, 512, 1024, 1024, 2048)
                        .expect("test profile is valid"),
                )
                .expect("test registration succeeds");
        }
        registry
    }

    #[test]
    fn a_declared_template_resolves_from_its_name_when_it_has_one_city_environment() {
        let registry = registry_with(&[E11F2425]);
        let mut templates = DeclaredRegionTemplates::new();
        templates
            .declare(OWNER, "OpenSCPHalfCoast", &[(1026, E11F2425)], &registry)
            .unwrap();

        assert_eq!(
            templates.single_environment("OpenSCPHalfCoast"),
            DeclaredEnvironment::Resolved(E11F2425)
        );
        assert_eq!(
            templates.resolve("OpenSCPHalfCoast", Some(1026)),
            DeclaredEnvironment::Resolved(E11F2425)
        );
    }

    #[test]
    fn an_unknown_template_or_site_never_invents_an_environment() {
        let registry = registry_with(&[0xAAAA_0001, 0xAAAA_0002]);
        let mut templates = DeclaredRegionTemplates::new();
        templates
            .declare(
                OWNER,
                "MultiCity",
                &[(1026, 0xAAAA_0001), (1027, 0xAAAA_0002)],
                &registry,
            )
            .unwrap();

        assert_eq!(
            templates.resolve("RetailCapeTrinity", None),
            DeclaredEnvironment::UnknownTemplate
        );
        assert_eq!(
            templates.resolve("MultiCity", Some(1030)),
            DeclaredEnvironment::UnknownSite
        );
        assert_eq!(
            templates.single_environment("MultiCity"),
            DeclaredEnvironment::Ambiguous,
            "two city environments need the site id"
        );
        assert_eq!(DeclaredEnvironment::Ambiguous.environment(), None);
        assert_eq!(DeclaredEnvironment::UnknownTemplate.environment(), None);
    }

    #[test]
    fn an_unregistered_environment_is_rejected_so_the_table_cannot_select_it() {
        let registry = registry_with(&[E11F2425]);
        let mut templates = DeclaredRegionTemplates::new();
        let error = templates
            .declare(OWNER, "OpenSCPHalfCoast", &[(1026, 0xDEAD_BEEF)], &registry)
            .unwrap_err();
        assert_eq!(
            error,
            TemplateDeclareRejection::UnregisteredEnvironment {
                environment: 0xDEAD_BEEF
            }
        );
        assert!(
            templates.resolve("OpenSCPHalfCoast", None) == DeclaredEnvironment::UnknownTemplate
        );
    }

    #[test]
    fn the_first_mod_that_declares_a_template_name_keeps_it() {
        let registry = registry_with(&[E11F2425]);
        let mut templates = DeclaredRegionTemplates::new();
        templates
            .declare(OWNER, "OpenSCPHalfCoast", &[(1026, E11F2425)], &registry)
            .unwrap();
        let error = templates
            .declare(
                "other.mod",
                "OpenSCPHalfCoast",
                &[(1026, E11F2425)],
                &registry,
            )
            .unwrap_err();
        assert_eq!(
            error,
            TemplateDeclareRejection::Duplicate {
                owner: OWNER.to_string()
            }
        );
        assert_eq!(
            templates.resolve("OpenSCPHalfCoast", Some(1026)),
            DeclaredEnvironment::Resolved(E11F2425)
        );
    }

    #[test]
    fn redeclaring_the_same_rows_for_the_same_mod_is_idempotent() {
        let registry = registry_with(&[E11F2425]);
        let mut templates = DeclaredRegionTemplates::new();
        templates
            .declare(OWNER, "OpenSCPHalfCoast", &[(1026, E11F2425)], &registry)
            .unwrap();
        templates
            .declare(OWNER, "OpenSCPHalfCoast", &[(1026, E11F2425)], &registry)
            .expect("a second identical pass keeps the declaration");
        assert_eq!(templates.len(), 1);
    }

    /// LMT-16: template and city-site declarations are dynamic, not capped at 64.
    #[test]
    fn more_than_sixty_four_templates_and_sites_resolve() {
        const TEMPLATES: u32 = 80;
        const SITES: u32 = 80;
        let environments: Vec<u32> = (0..TEMPLATES * SITES)
            .map(|index| 0xE000_0000 + index)
            .collect();
        let registry = registry_with(&environments);
        let mut templates = DeclaredRegionTemplates::new();
        for template_index in 0..TEMPLATES {
            let name = format!("MultiCity{template_index}");
            let cities: Vec<(u32, u32)> = (0..SITES)
                .map(|site| {
                    let environment = 0xE000_0000 + template_index * SITES + site;
                    (2048 + site, environment)
                })
                .collect();
            templates
                .declare(OWNER, &name, &cities, &registry)
                .unwrap_or_else(|error| panic!("{name}: {error:?}"));
        }
        assert_eq!(templates.len(), TEMPLATES as usize);
        let last = format!("MultiCity{}", TEMPLATES - 1);
        let (last_site, last_environment) = (2048 + SITES - 1, 0xE000_0000 + TEMPLATES * SITES - 1);
        assert_eq!(
            templates.resolve(&last, Some(last_site)),
            DeclaredEnvironment::Resolved(last_environment)
        );
        assert_eq!(
            templates.resolve(&last, Some(2048)),
            DeclaredEnvironment::Resolved(0xE000_0000 + (TEMPLATES - 1) * SITES)
        );
    }
}
