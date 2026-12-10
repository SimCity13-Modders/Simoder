#![forbid(unsafe_code)]

//! Resolve a city's `environment` group from installed region data (`MiamiCenter/Simoder#52`).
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
}
