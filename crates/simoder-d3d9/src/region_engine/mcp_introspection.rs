#![forbid(unsafe_code)]

//! Read-only host-side introspection snapshots for MCP routes `region-runtime`, `region-validate`,
//! and `region-metadata`.
//!
//! Every function here is a pure read of process-wide state: the region environment registry, the
//! external zoning-grid manager, the `ps_3_0` shader patch switch, the claim-rating overlay and the
//! Schema 4 region-mod loader. Nothing mutates engine state. `region-runtime` queries the
//! zero-hook game-thread `height_probe` for live CPU physics height, F0 original height and the
//! per-city water level; outside the live x86 render loop the probe fails closed and the snapshot
//! reports `heightBuffers.available = false` with a concrete reason.

use std::path::Path;

use serde_json::{Value, json};

use crate::chunk_renderer::atlas::PhysicsSurfaceContract;

use super::claim_ratings::global_claim_ratings;
use super::{
    CityDimensionProfile, global_region_registry, global_zoning_grid_manager,
    original_height_sample_index, play_area_bounds, shader_ps30,
};

/// Error returned when a `modId` fails the strict identifier allowlist.
const INVALID_MOD_ID: &str =
    "Invalid modId: must be 1..=128 safe mod identifier characters without path separators";

/// Error returned when the host session has no game root to resolve `mods/` against.
const MISSING_GAME_ROOT: &str = "Game root is unavailable in this host session";

/// Error returned when a region-mod path is a reparse point or symlink.
const REPARSE_REFUSED: &str = "Refused reparse point or symlink for region mod path";

/// Maximum accepted `modId` length in bytes.
const MAX_MOD_ID_BYTES: usize = 128;

/// Whether `mod_id` is a safe single path component: `1..=128` ASCII alphanumeric, `.`, `_` or
/// `-`, with no `..` sequence and no leading or trailing `.`.
fn is_safe_mod_id(mod_id: &str) -> bool {
    if mod_id.is_empty() || mod_id.len() > MAX_MOD_ID_BYTES {
        return false;
    }
    if mod_id.starts_with('.') || mod_id.ends_with('.') || mod_id.contains("..") {
        return false;
    }
    mod_id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Read-only snapshot of the live region runtime for the MCP `region-runtime` route.
///
/// Reports the active environment, the effective city dimension profile (the active city-scope
/// profile when one is selected, otherwise the retail `2048 m` default), the derived physics-grid
/// contract, the play-area bounds, the live external zoning grids, the `ps_3_0` shader isolation
/// switch and — when both `sample_x` and `sample_y` are finite — the `f0` height-sample index for
/// that world position. The live terrain height buffers are queried through the zero-hook
/// game-thread `height_probe`; outside the live x86 render loop the probe fails closed and the
/// snapshot reports `heightBuffers.available = false` with a concrete reason.
///
/// # Arguments
///
/// * `sample_x`, `sample_y` — optional world-space sample position; both must be `Some` and finite
///   for the `elevationSample` block to be emitted.
///
/// # Returns
///
/// A JSON object describing the runtime state; never fails.
pub fn region_runtime_snapshot(sample_x: Option<f32>, sample_y: Option<f32>) -> Value {
    let registry = global_region_registry();
    let active_profile = registry
        .active_city_scope_profile()
        .or_else(|| registry.active_city_profile());
    let profile = active_profile.unwrap_or_else(CityDimensionProfile::vanilla);
    let profile_source = if active_profile.is_some() {
        "active"
    } else {
        "retailDefault"
    };

    let contract = PhysicsSurfaceContract::from_profile(&profile);
    let eco_side = profile.eco_side();
    let eco_cell_meters = if eco_side == 0 {
        0.0
    } else {
        profile.side_meters() as f32 / eco_side as f32
    };
    let play_area = play_area_bounds(&profile);

    let manager = global_zoning_grid_manager();
    let dimensions = manager.active_grid_dimensions();
    let external_dimensions: Vec<Value> = dimensions
        .iter()
        .map(|(grid_side, chunk_count)| json!({ "gridSide": grid_side, "chunkCount": chunk_count }))
        .collect();

    let env_id = registry.active_environment_id();
    let city_scope = registry.city_scope();
    let city_scope_source = registry.city_scope_source().map(|source| source.as_str());

    let sample_pair: Option<(f32, f32)> = match (sample_x, sample_y) {
        (Some(x), Some(y)) if x.is_finite() && y.is_finite() => Some((x, y)),
        _ => None,
    };
    let probe = super::height_probe::probe_live_height_buffers(sample_pair);
    let height_buffers = json!({
        "available": probe.available,
        "reason": probe.reason,
        "terrainLoaded": probe.terrain_loaded,
        "regionalTerrainView": probe.regional_terrain_view,
        "flatScale": probe.flat_scale,
        "maxScale": probe.max_scale,
        "heightBias": probe.height_bias,
        "physicsBuffer": {
            "available": probe.physics.available,
            "side": probe.physics.side,
            "heightMeters": probe.physics.height_meters,
            "reason": probe.physics.reason,
        },
        "f0OriginalBuffer": {
            "available": probe.f0_original.available,
            "heightMeters": probe.f0_original.height_meters,
            "reason": probe.f0_original.reason,
        },
        "waterLevel": {
            "available": probe.water_level.available,
            "planeModel": super::height_probe::WATER_PLANE_MODEL,
            "waterLevelMeters": probe.water_level.water_level_meters,
            "isUnderwaterPhysics": probe.water_level.is_underwater_physics,
            "isUnderwaterF0": probe.water_level.is_underwater_f0,
            "reason": probe.water_level.reason,
        },
    });

    let mut snapshot = json!({
        "available": true,
        "customActive": registry.is_custom_active(),
        "cityCustomActive": registry.is_city_custom_active(),
        "environmentId": env_id,
        "environmentHex": env_id.map(|id| format!("0x{id:08X}")),
        "cityScope": {
            "scope": city_scope,
            "source": city_scope_source,
            "custom": registry.is_city_scope_custom(),
        },
        "profileSource": profile_source,
        "profile": {
            "sideMeters": profile.side_meters(),
            "ecoSide": eco_side,
            "f0Side": profile.f0_side(),
            "physicsFace": profile.physics_face(),
            "chunkGridSide": profile.chunk_grid_side(),
            "chunkCount": profile.chunk_count(),
            "ecoCellMeters": eco_cell_meters,
        },
        "physicsGrid": {
            "ecoSide": contract.eco_side,
            "physicsFace": contract.physics_face,
            "controlMap4CpuSide": contract.control_cpu_side,
            "controlMap4CpuPerPhysicsFace": contract.physics_stride,
        },
        "playArea": {
            "bounds": play_area,
            "minX": play_area[0],
            "minY": play_area[1],
            "minZ": play_area[2],
            "maxX": play_area[3],
            "maxY": play_area[4],
            "maxZ": play_area[5],
            "halfExtent": (profile.side_meters() as f32) * 0.5,
        },
        "zoningGrid": {
            "activeExternalGrids": dimensions.len(),
            "externalDimensions": external_dimensions,
            "expectedGridSide": profile.chunk_grid_side(),
            "expectedChunkCount": profile.chunk_count(),
        },
        "shaderIsolation0469A3F7": {
            "patchEnabled": shader_ps30::shader_patch_enabled(),
            "controlMapRtSidePublished": registry.published_control_map_rt_side(),
            "controlMapRtSideExpected": registry.expected_control_map_rt_side(),
        },
        "heightBuffers": height_buffers,
    });

    if let Some((x, y)) = sample_pair {
        let half_extent = (profile.side_meters() as f32) * 0.5;
        let f0_side = profile.f0_side();
        let elevation = json!({
            "x": x,
            "y": y,
            "f0Index": {
                "column": original_height_sample_index(x, half_extent, f0_side),
                "row": original_height_sample_index(y, half_extent, f0_side),
                "f0Side": f0_side,
            },
            "physicsHeightMeters": probe.physics.height_meters,
            "f0OriginalHeightMeters": probe.f0_original.height_meters,
            "waterLevelMeters": probe.water_level.water_level_meters,
            "isUnderwaterPhysics": probe.water_level.is_underwater_physics,
            "isUnderwaterF0": probe.water_level.is_underwater_f0,
            "heightBuffers": height_buffers,
        });
        if let Some(object) = snapshot.as_object_mut() {
            object.insert("elevationSample".to_string(), elevation);
        }
    }

    snapshot
}

/// Validate one region mod directory against the Schema 4 contract for the MCP `region-validate`
/// route.
///
/// `mod_id` is checked against a strict identifier allowlist before any path is built, so a
/// traversal or separator can never reach the filesystem. The resolved `mods/<modId>` directory is
/// then handed to [`simoder_mods::schema4::load_region_mod`], which refuses reparse points and
/// symlinks itself; the `mods/` parent is checked the same way first.
///
/// # Errors
///
/// Returns a static message when `mod_id` is not a safe identifier, when the host session has no
/// game root, or when a reparse point / symlink is found on the resolved path. A Schema 4
/// validation failure is **not** an error: it is reported as `valid: false` with the finding.
pub fn validate_region_mod_snapshot(
    game_root: Option<&Path>,
    mod_id: &str,
) -> Result<Value, &'static str> {
    if !is_safe_mod_id(mod_id) {
        return Err(INVALID_MOD_ID);
    }
    let root = game_root.ok_or(MISSING_GAME_ROOT)?;
    let mods_dir = root.join("mods");
    let mod_dir = mods_dir.join(mod_id);

    if mods_dir.exists() && simoder_mods::assets::reject_reparse_or_symlink(&mods_dir).is_err() {
        return Err(REPARSE_REFUSED);
    }
    if mod_dir.exists() && simoder_mods::assets::reject_reparse_or_symlink(&mod_dir).is_err() {
        return Err(REPARSE_REFUSED);
    }

    match simoder_mods::schema4::load_region_mod(&mod_dir) {
        Err(err) => Ok(json!({
            "available": true,
            "valid": false,
            "modId": mod_id,
            "validRegions": [],
            "findings": [{
                "scope": "mod",
                "region": Value::Null,
                "rule": err.rule().as_str(),
                "location": err.location(),
                "message": err.message(),
            }],
        })),
        Ok(region_mod) => {
            let valid_regions: Vec<String> = region_mod
                .valid_regions()
                .map(|region| region.name.clone())
                .collect();
            let findings: Vec<Value> = region_mod
                .rejections()
                .map(|rejection| {
                    json!({
                        "scope": "region",
                        "region": rejection.region(),
                        "rule": rejection.rule().as_str(),
                        "location": rejection.location(),
                        "message": rejection.message(),
                    })
                })
                .collect();
            let manifest = region_mod.manifest();
            Ok(json!({
                "available": true,
                "valid": findings.is_empty(),
                "modId": mod_id,
                "schemaVersion": manifest.schema_version,
                "contract": manifest.contract,
                "declaredRegions": manifest.regions,
                "validRegions": valid_regions,
                "findings": findings,
            }))
        }
    }
}

/// Read-only snapshot of the registered region environments and claim-card templates for the MCP
/// `region-metadata` route.
///
/// Lists every registered environment id (decimal and `0x` hex) and every custom-template claim
/// overlay row recorded by the Schema 4 mount, optionally filtered to one exact template name.
/// The mod-settings surface is reported as unavailable.
///
/// # Arguments
///
/// * `template_filter` — when `Some(name)`, only the claim template whose `template` equals `name`
///   (case-sensitive) is included.
///
/// # Returns
///
/// A JSON object describing the metadata; never fails.
pub fn region_metadata_snapshot(template_filter: Option<&str>) -> Value {
    let registry = global_region_registry();
    let active_env = registry.active_environment_id();
    let registered: Vec<Value> = registry
        .registered_environment_ids()
        .into_iter()
        .map(|id| {
            json!({
                "environmentId": id,
                "environmentHex": format!("0x{id:08X}"),
            })
        })
        .collect();

    let claim_templates: Vec<Value> = {
        let guard = global_claim_ratings().lock();
        guard
            .templates()
            .iter()
            .filter(|template| template_filter.is_none_or(|name| template.template == name))
            .map(|template| {
                let cities: Vec<Value> = template
                    .cities
                    .iter()
                    .map(|city| {
                        json!({
                            "cityUid": city.city_uid,
                            "nameKey": city.name_key,
                            "descriptionKey": city.description_key,
                            "rail": city.access.rail,
                            "shipping": city.access.shipping,
                            "deposits": {
                                "coal": city.ratings.coal,
                                "ore": city.ratings.ore,
                                "oil": city.ratings.oil,
                                "water": city.ratings.water,
                            },
                        })
                    })
                    .collect();
                json!({
                    "template": template.template,
                    "regionNameKey": template.region_name_key,
                    "regionDescriptionKey": template.region_description_key,
                    "cities": cities,
                })
            })
            .collect()
    };

    json!({
        "available": true,
        "activeEnvironmentHex": active_env.map(|id| format!("0x{id:08X}")),
        "registeredEnvironments": registered,
        "claimTemplates": claim_templates,
        "modSettings": {
            "available": true,
            "storageDir": "simoder/mod-settings",
            "format": "toon",
            "maxBytes": simoder_formats::MOD_SETTINGS_MAX_BYTES,
        },
    })
}

/// Serializes all mod-settings host file operations so concurrent MCP requests cannot interleave
/// read-modify-write cycles on the same `mod-settings/<modId>.toon` file.
static MOD_SETTINGS_LOCK: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

/// Resolve the `simoder` data root for `game_root`, or fail when the host session has no game root.
fn mod_settings_data_root(game_root: Option<&Path>) -> Result<std::path::PathBuf, String> {
    let root = game_root.ok_or_else(|| MISSING_GAME_ROOT.to_string())?;
    Ok(root.join(crate::SIMODER_DATA_DIR_NAME))
}

/// Read the persisted per-mod settings snapshot for `mod_id` (`mod-settings-get`).
///
/// Delegates entirely to [`simoder_formats::mod_settings`]; the `modId` allowlist is enforced
/// before any path is built so a traversal or separator can never reach the filesystem.
///
/// # Errors
///
/// Returns a message when `mod_id` is not a safe identifier, when the host session has no game
/// root, or when the settings file cannot be read.
pub fn get_mod_settings_snapshot(game_root: Option<&Path>, mod_id: &str) -> Result<Value, String> {
    if !is_safe_mod_id(mod_id) {
        return Err(INVALID_MOD_ID.to_string());
    }
    let data_root = mod_settings_data_root(game_root)?;
    let _guard = MOD_SETTINGS_LOCK.lock();
    let res = simoder_formats::mod_settings::load_mod_settings(&data_root, mod_id, None)
        .map_err(|err| err.to_string())?;
    Ok(json!({
        "available": true,
        "modId": mod_id,
        "exists": res.exists,
        "format": "toon",
        "values": res.values,
    }))
}

/// Persist per-mod settings for `mod_id` (`mod-settings-set`).
///
/// When `merge` is `true` the supplied values are patched over the existing file; otherwise the
/// file is replaced. Delegates entirely to [`simoder_formats::mod_settings`].
///
/// # Errors
///
/// Returns a message when `mod_id` is not a safe identifier, when the host session has no game
/// root, or when the settings file cannot be written.
pub fn set_mod_settings_snapshot(
    game_root: Option<&Path>,
    mod_id: &str,
    values: &simoder_formats::ModSettingsObject,
    merge: bool,
) -> Result<Value, String> {
    if !is_safe_mod_id(mod_id) {
        return Err(INVALID_MOD_ID.to_string());
    }
    let data_root = mod_settings_data_root(game_root)?;
    let _guard = MOD_SETTINGS_LOCK.lock();
    let committed = if merge {
        simoder_formats::mod_settings::patch_mod_settings(&data_root, mod_id, values, None)
    } else {
        simoder_formats::mod_settings::save_mod_settings(&data_root, mod_id, values, None)
            .map(|_| values.clone())
    }
    .map_err(|err| err.to_string())?;
    Ok(json!({
        "available": true,
        "modId": mod_id,
        "merged": merge,
        "values": committed,
    }))
}

/// Delete the persisted per-mod settings file for `mod_id` (`mod-settings-reset`).
///
/// Delegates entirely to [`simoder_formats::mod_settings`].
///
/// # Errors
///
/// Returns a message when `mod_id` is not a safe identifier, when the host session has no game
/// root, or when the settings file cannot be removed.
pub fn reset_mod_settings_snapshot(
    game_root: Option<&Path>,
    mod_id: &str,
) -> Result<Value, String> {
    if !is_safe_mod_id(mod_id) {
        return Err(INVALID_MOD_ID.to_string());
    }
    let data_root = mod_settings_data_root(game_root)?;
    let _guard = MOD_SETTINGS_LOCK.lock();
    let removed = simoder_formats::mod_settings::reset_mod_settings(&data_root, mod_id)
        .map_err(|err| err.to_string())?;
    Ok(json!({
        "available": true,
        "modId": mod_id,
        "reset": removed,
    }))
}

#[cfg(test)]
#[path = "mcp_introspection_tests.rs"]
mod tests;
