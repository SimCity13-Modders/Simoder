#![forbid(unsafe_code)]

//! Lazy vanilla base loader for [`GlobalPropHost`](super::GlobalPropHost).
//!
//! Opens the highest-version EcoGame script package for each script prefix under
//! `SimCityUserData/EcoGame` (where building, unit and parent PROP definitions live) and keeps
//! `SimCityData`'s `GameDataProvider` as the fallback for non-EcoGame layers.

use std::path::Path;

use simoder_core::Tgi;
use simoder_formats::symbol_dictionary::select_ecogame_script_packages;
use simoder_formats::{
    CachedPackage, GameDataProvider, MAX_PACKAGE_INDEX_ENTRIES, MAX_RESOURCE_DECOMPRESSED_BYTES,
    Package, ResourceId,
};

/// Per-package LRU capacity for decompressed EcoGame script resources.
const ECOGAME_PACKAGE_CACHE_CAPACITY: usize = 64;
/// One opened EcoGame script package plus its per-package resource cache.
struct EcoGameScriptPackage {
    package: CachedPackage,
}

impl EcoGameScriptPackage {
    /// Read `id` without exceeding [`MAX_RESOURCE_DECOMPRESSED_BYTES`] in stored or decoded form.
    fn read_resource(&self, id: ResourceId) -> Option<Vec<u8>> {
        let entry = self.package.package().entry(id)?;
        if entry.stored_len() > MAX_RESOURCE_DECOMPRESSED_BYTES
            || u64::from(entry.decompressed_size) > MAX_RESOURCE_DECOMPRESSED_BYTES
        {
            return None;
        }
        self.package.read(entry).ok().map(|bytes| bytes.to_vec())
    }
}

/// Lazily opened vanilla package set for one validated game root.
pub(crate) struct BaseLoader {
    ecogame_scripts: Vec<EcoGameScriptPackage>,
    simcity_data: Option<GameDataProvider>,
}

impl BaseLoader {
    /// Open the selected EcoGame script packages and the `SimCityData` fallback provider.
    ///
    /// Missing or unreadable packages are skipped; opening fails only when neither source yields a
    /// readable package. The ordering of `ecogame_scripts` is deterministic and places override
    /// prefixes ahead of the base `SimCity-Scripts` package.
    pub(crate) fn open(game_root: &Path) -> Result<Self, String> {
        let ecogame_dir = game_root.join("SimCityUserData").join("EcoGame");
        let mut ecogame_scripts = Vec::new();
        for (_, path) in select_ecogame_script_packages(&ecogame_dir) {
            if let Ok(package) = open_ecogame_package(&path) {
                ecogame_scripts.push(EcoGameScriptPackage { package });
            }
        }
        let simcity_data = GameDataProvider::open_data_dir(&game_root.join("SimCityData")).ok();
        if ecogame_scripts.is_empty() && simcity_data.is_none() {
            return Err(format!(
                "no readable EcoGame script packages or SimCityData packages under '{}'",
                game_root.display()
            ));
        }
        Ok(Self {
            ecogame_scripts,
            simcity_data,
        })
    }

    /// Read the raw bytes for `target`, preferring EcoGame scripts over `SimCityData`.
    pub(crate) fn read_resource_bytes(&self, target: Tgi) -> Option<Vec<u8>> {
        let id = ResourceId {
            type_id: target.type_id,
            group: target.group,
            instance: target.instance,
        };
        for package in &self.ecogame_scripts {
            if let Some(bytes) = package.read_resource(id) {
                return Some(bytes);
            }
        }
        self.simcity_data.as_ref()?.read_resource(id)
    }
}

/// Open one EcoGame package with its index bounded before admitting it to the cache.
fn open_ecogame_package(path: &Path) -> Result<CachedPackage, String> {
    let package =
        Package::open(path).map_err(|error| format!("open '{}': {error}", path.display()))?;
    if package.entries().len() > MAX_PACKAGE_INDEX_ENTRIES as usize {
        return Err(format!(
            "package '{}' index exceeds {MAX_PACKAGE_INDEX_ENTRIES} entries",
            path.display()
        ));
    }
    Ok(CachedPackage::new(package, ECOGAME_PACKAGE_CACHE_CAPACITY))
}
