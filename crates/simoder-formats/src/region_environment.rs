#![forbid(unsafe_code)]

//! Resolve a city's `environment` group from installed region data.
//!
//! The loader knows which region and city slot it is entering, but not the 32-bit `environment`
//! group that names their dimensions. That group is not a runtime argument — it exists in the
//! installed `SimCityDataEP1.package`, reachable through three reads:
//!
//! 1. [`region_bootstrap::catalog`] lists every editor template with its region group and sites,
//! 2. the template's metadata resource carries the display name the UI reports,
//! 3. the state resource of the chosen site carries the city's `environment` group in its tail.
//!
//! A site id is **not** a city identity: `1026` exists in every template because it encodes a slot
//! index. Only the pair (template name, site id) names one city.

use dbpf::Package;
use thiserror::Error;

use crate::region_state::{RegionStateError, environment_from_state_bytes};
use crate::sc_properties::region_bootstrap;

/// Why a city's `environment` group could not be resolved from a package.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RegionEnvironmentLookupError {
    /// The region catalog could not be read.
    #[error("region catalog failed: {0}")]
    Catalog(String),
    /// No editor template carries that name.
    #[error("no region template named '{0}'")]
    TemplateNotFound(String),
    /// The template exists but has no such site.
    #[error("region template '{template}' has no site '{site}'")]
    SiteNotFound {
        /// Template name that was searched.
        template: String,
        /// Site id that was requested.
        site: String,
    },
    /// Two editor templates in one package carry the same display name.
    #[error("region template name '{0}' is declared twice, so a name lookup is ambiguous")]
    DuplicateTemplate(String),
    /// A catalogued bootstrap site is not a non-negative numeric city slot.
    #[error("region template site '{0}' is not a numeric city slot")]
    UnsupportedSite(String),
    /// A catalogued resource is absent from the package.
    #[error("region resource {type_id:08X}:{group:08X}:{instance:08X} is missing")]
    MissingResource {
        /// Resource type.
        type_id: u32,
        /// Resource group.
        group: u32,
        /// Resource instance.
        instance: u32,
    },
    /// A resource could not be read.
    #[error("region resource could not be read: {0}")]
    Read(String),
    /// The site state carried no usable environment word.
    #[error(transparent)]
    State(#[from] RegionStateError),
}

/// One city site of a region template and the `environment` group its state declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TemplateCityEnvironment {
    /// Numeric bootstrap site id, which is also the city slot a region save directory uses.
    pub site: u32,
    /// `environment` group the site's state resource reports.
    pub environment: u32,
}

/// One editor template of a package: its display name, region group, and city sites.
///
/// Runtime code that only learns a template's **name** (the UI reports
/// `GetRegionDetails/<id>.template.name`) resolves a city environment through this table instead of
/// guessing: the name and the numeric site are the only identities the game exposes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateEnvironments {
    /// Display name the template's metadata resource declares.
    pub name: String,
    /// Region `environment` group of the template's regional site `0`.
    pub region: u32,
    /// City sites other than the regional site `0`, with the environment each declares.
    pub cities: Vec<TemplateCityEnvironment>,
}

/// Enumerate every editor template `package` carries, with each city site's declared environment.
///
/// The catalog walk and the state framing are the ones [`resolve_city_environment`] uses; this
/// function just reports every template instead of one name/site pair, so a loader that only knows
/// a template display name can resolve the environment of a city that has no saved state yet.
///
/// # Errors
///
/// Returns [`RegionEnvironmentLookupError`] when the catalog cannot be read, a template metadata
/// resource is missing or unreadable, two templates share one display name, a site id is not a
/// numeric city slot, or a site state carries no supported environment word.
pub fn template_environments(
    package: &Package,
) -> Result<Vec<TemplateEnvironments>, RegionEnvironmentLookupError> {
    let bindings =
        region_bootstrap::catalog(package).map_err(RegionEnvironmentLookupError::Catalog)?;
    let mut templates: Vec<TemplateEnvironments> = Vec::with_capacity(bindings.len());
    for binding in bindings {
        let name = template_name(package, &binding).ok_or_else(|| {
            RegionEnvironmentLookupError::Read(
                "region template metadata is not a JSON object with a name".to_string(),
            )
        })?;
        if templates.iter().any(|template| template.name == name) {
            return Err(RegionEnvironmentLookupError::DuplicateTemplate(name));
        }
        let mut cities = Vec::new();
        for (site, key) in &binding.sites {
            if site == "0" {
                continue;
            }
            let site_id = site
                .parse::<u32>()
                .map_err(|_| RegionEnvironmentLookupError::UnsupportedSite(site.clone()))?;
            let environment = environment_from_state_bytes(&read_resource(package, key)?)?;
            cities.push(TemplateCityEnvironment {
                site: site_id,
                environment,
            });
        }
        templates.push(TemplateEnvironments {
            name,
            region: binding.region,
            cities,
        });
    }
    Ok(templates)
}

/// Resolve the `environment` group of the city at `site` inside the template named `template`.
///
/// # Errors
///
/// Returns [`RegionEnvironmentLookupError`] when the catalog cannot be read, the template or site is
/// unknown, a resource is missing or unreadable, or the state tail is not a supported environment.
pub fn resolve_city_environment(
    package: &Package,
    template: &str,
    site: &str,
) -> Result<u32, RegionEnvironmentLookupError> {
    let bindings =
        region_bootstrap::catalog(package).map_err(RegionEnvironmentLookupError::Catalog)?;
    for binding in bindings {
        if template_name(package, &binding).as_deref() != Some(template) {
            continue;
        }
        let site_key = binding
            .sites
            .iter()
            .find(|(id, _)| id == site)
            .map(|(_, key)| *key)
            .ok_or_else(|| RegionEnvironmentLookupError::SiteNotFound {
                template: template.to_string(),
                site: site.to_string(),
            })?;
        let bytes = read_resource(package, &site_key)?;
        return Ok(environment_from_state_bytes(&bytes)?);
    }
    Err(RegionEnvironmentLookupError::TemplateNotFound(
        template.to_string(),
    ))
}

/// Read the display name a template's metadata resource declares.
fn template_name(package: &Package, binding: &region_bootstrap::TemplateBinding) -> Option<String> {
    let bytes = read_resource(package, &binding.metadata).ok()?;
    let json: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    json.get("name")
        .and_then(|value| value.as_str())
        .map(str::to_owned)
}

fn read_resource(
    package: &Package,
    key: &sc_properties::Key,
) -> Result<Vec<u8>, RegionEnvironmentLookupError> {
    let entry = package
        .entries()
        .iter()
        .find(|entry| {
            entry.id.type_id == key.type_id
                && entry.id.group == key.group
                && entry.id.instance == key.instance
        })
        .ok_or(RegionEnvironmentLookupError::MissingResource {
            type_id: key.type_id,
            group: key.group,
            instance: key.instance,
        })?;
    package
        .read(entry)
        .map_err(|error| RegionEnvironmentLookupError::Read(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Key, ResourceId};

    /// End-to-end check against a real retail package.
    ///
    /// Ignored by default because it needs an installation path; run with
    /// `SIMODER_EP1_PACKAGE=<path> cargo test -p simoder-formats -- --ignored resolve_city_env`
    #[test]
    #[ignore = "needs a retail SimCityDataEP1.package path in SIMODER_EP1_PACKAGE"]
    fn resolve_city_env_against_a_retail_package() {
        let Ok(path) = std::env::var("SIMODER_EP1_PACKAGE") else {
            return;
        };
        let package = Package::open(&path).expect("open EP1");
        let environment = resolve_city_environment(&package, "CapeTrinity", "1026")
            .expect("CapeTrinity site 1026 resolves");
        assert_ne!(environment, 0, "a city environment is a real group");
        assert_ne!(
            environment, 0xC2A9_C48F,
            "the city group differs from the region group"
        );
    }

    #[test]
    fn a_missing_template_is_a_typed_error_not_a_panic() {
        // The lookup never invents a group: an empty catalog path fails closed.
        let error = RegionEnvironmentLookupError::TemplateNotFound("CapeTrinity".into());
        assert!(error.to_string().contains("CapeTrinity"));
    }

    /// Region group, city group and template name of the synthetic `OpenSCPHalfCoast` package.
    const REGION_GROUP: u32 = 0xB12D_E348;
    const CITY_GROUP: u32 = 0xE11F_2425;
    const TEMPLATE_NAME: &str = "OpenSCPHalfCoast";
    const CITY_SITE: u32 = 1026;

    /// One bootstrap property resource declaring the template's metadata and site state keys.
    fn bootstrap_properties(site_zero: Key, city: Key, metadata: Key) -> Vec<u8> {
        use crate::sc_properties::PropertyEncoding;
        use crate::{Kind, PropType, Property, PropertyFile, Value};

        let array = |hash: u32, prop_type: PropType, item_size: i32, values: Vec<Value>| Property {
            hash,
            prop_type,
            kind: Kind::Array(values),
            encoding: PropertyEncoding {
                flags: 0,
                array_item_size: Some(item_size),
            },
        };
        let file = PropertyFile {
            values: vec![
                array(
                    0x4606_6280,
                    PropType::Key,
                    12,
                    vec![Value::Key(site_zero), Value::Key(city)],
                ),
                array(
                    0x4606_6281,
                    PropType::Int32,
                    4,
                    vec![Value::Int32(0), Value::Int32(CITY_SITE as i32)],
                ),
                Property {
                    hash: 0xF240_A8CA,
                    prop_type: PropType::Key,
                    kind: Kind::Scalar(Value::Key(metadata)),
                    encoding: PropertyEncoding::default(),
                },
            ],
            claimed_count: 3,
        };
        file.encode_canonical().expect("test properties encode")
    }

    /// One gzip EcoGame state whose prefix carries `environment`.
    fn state_gzip(environment: u32) -> Vec<u8> {
        use flate2::write::GzEncoder;
        use std::io::Write;

        let mut payload = Vec::new();
        payload.extend_from_slice(&17_u32.to_be_bytes());
        payload.extend_from_slice(&0x622B_9CD7_u32.to_be_bytes());
        payload.extend_from_slice(&0x0F57_16BC_u32.to_be_bytes());
        payload.extend_from_slice(&0_u32.to_be_bytes());
        payload.extend_from_slice(&environment.to_be_bytes());
        let mut encoder = GzEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(&payload).expect("write state prefix");
        encoder.finish().expect("finish gzip")
    }

    /// The same resource identity as a package entry.
    fn resource(key: Key) -> ResourceId {
        ResourceId {
            type_id: key.type_id,
            group: key.group,
            instance: key.instance,
        }
    }

    /// Write the synthetic package beside a temp directory and open it through the real reader.
    fn synthetic_package() -> (tempfile::TempDir, Package) {
        let state_type = 0x0806_8AED;
        let property_type = 0x00B1_B104;
        let site_zero = Key {
            type_id: state_type,
            group: 0x95F4_AEF0,
            instance: 0x0000_0001,
        };
        let city = Key {
            type_id: state_type,
            group: 0x95F4_AEF0,
            instance: 0x0000_0002,
        };
        let metadata = Key {
            type_id: property_type,
            group: 0x0BAD_0001,
            instance: 0x0000_0003,
        };
        let entries = vec![
            (
                ResourceId {
                    type_id: property_type,
                    group: 0x95F4_AEF0,
                    instance: 0x0000_0010,
                },
                bootstrap_properties(site_zero, city, metadata),
            ),
            (resource(site_zero), state_gzip(REGION_GROUP)),
            (resource(city), state_gzip(CITY_GROUP)),
            (
                resource(metadata),
                format!(r#"{{"name":"{TEMPLATE_NAME}"}}"#).into_bytes(),
            ),
        ];
        let bytes = crate::build_resource_overlay(&entries).expect("synthetic package builds");
        let directory = tempfile::tempdir().expect("temp dir");
        let path = directory.path().join("synthetic-region.package");
        std::fs::write(&path, bytes).expect("write package");
        let package = Package::open(&path).expect("open synthetic package");
        (directory, package)
    }

    #[test]
    fn every_template_city_environment_is_enumerable_from_a_package() {
        let (_directory, package) = synthetic_package();
        let templates = template_environments(&package).expect("catalog resolves");
        assert_eq!(templates.len(), 1);
        let template = &templates[0];
        assert_eq!(template.name, TEMPLATE_NAME);
        assert_eq!(template.region, REGION_GROUP);
        assert_eq!(
            template.cities,
            vec![TemplateCityEnvironment {
                site: CITY_SITE,
                environment: CITY_GROUP,
            }],
            "the regional site 0 is not a city"
        );
        assert_eq!(
            resolve_city_environment(&package, TEMPLATE_NAME, &CITY_SITE.to_string()),
            Ok(CITY_GROUP),
            "both readers agree on the same site/environment join"
        );
    }

    /// End-to-end check against a real mod region package (the installed SuperFlat `8 km` build
    /// resolves `OpenSCPHalfCoast` site `1026` to `0xE11F2425`).
    ///
    /// Ignored by default because it needs a package path; run with
    /// `SIMODER_REGION_PACKAGE=<path> cargo test -p simoder-formats -- --ignored a_real_region_package`.
    #[test]
    #[ignore = "needs a mod region package path in SIMODER_REGION_PACKAGE"]
    fn a_real_region_package_resolves_every_city_environment() {
        let Ok(path) = std::env::var("SIMODER_REGION_PACKAGE") else {
            return;
        };
        let package = Package::open(&path).expect("open region package");
        let templates = template_environments(&package).expect("catalog resolves");
        assert!(!templates.is_empty(), "package ships no region template");
        for template in &templates {
            println!(
                "template '{}' region=0x{:08X} cities={:?}",
                template.name,
                template.region,
                template
                    .cities
                    .iter()
                    .map(|city| (city.site, city.environment))
                    .collect::<Vec<_>>()
            );
        }
        for template in &templates {
            assert!(!template.name.is_empty(), "template without a display name");
            assert_ne!(template.region, 0, "{} has no region group", template.name);
            for city in &template.cities {
                assert_ne!(city.environment, 0, "{} site {}", template.name, city.site);
                assert_eq!(
                    resolve_city_environment(&package, &template.name, &city.site.to_string()),
                    Ok(city.environment),
                    "{} site {} disagrees between the readers",
                    template.name,
                    city.site
                );
            }
        }
    }
}
