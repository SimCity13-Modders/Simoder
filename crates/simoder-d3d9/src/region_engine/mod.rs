#![deny(unsafe_code)]

//! Generic per-`environment` region-dimension, `cZoningGrid`, RenderScript, and `ps_3_0` shader
//! foundation for `simoder-d3d9`.
//!
//! `Simoder` provides only the low-level runtime mechanism and resource/memory isolation;
//! concrete map layouts and terrain generators live exclusively in mods.
//!
//! # `cZoningGrid` stage boundary
//!
//! [`ZONING_GRID_INNER_DISPATCH`] is `false` in this stage. `cZoningGrid::Init` /
//! `cZoningGrid::Shutdown` are detoured so the RAII external chunk buffer in
//! [`global_zoning_grid_manager`] is provisioned on `Init` and released on `Shutdown`, but the
//! five inner consumers (`RemoveParcel`, `PointQuery`, `PolyQuery`, `AddOrUpdateParcel`,
//! `ParcelQuery`) still execute their retail bodies over the stock inline `7 × 7` chunk array at
//! `[cZoningGrid + 0x00]` (`49 × 36 = 0x6E4`, the constructor's walk terminator; `+0x14` inside a
//! slot is its element-vector `begin`). Faithfully redirecting them requires the retail chunk slot /
//! free-list ABI, the six insert/query raster tables, and the `mUnplacedParcels` owner-destructor
//! lifetime, none of which are recovered for `10.3.6.0` yet; the deferred inventory is tracked in
//! `docs/architecture/region-engine.md`. Stage coverage is reported to the loader as
//! `hooks::RegionEngineHooks`.

#[cfg(all(windows, target_arch = "x86", not(test)))]
#[allow(unsafe_code)]
pub mod hooks;
pub mod activation;
pub mod profile;
pub mod region_apply;
pub mod region_declaration_loader;
pub mod region_slot_assignment;
pub mod region_slots;
pub mod renderscript;
pub mod save_environments;
pub mod save_root;
pub mod shader_ps30;
pub mod stubs;
pub mod zoning_grid;
// Same gate as `hooks`, which is the only caller: x86 release uses the record, and the test target
// still compiles it so the format stays covered.
#[cfg(all(feature = "engine-hook-probe", any(target_arch = "x86", test)))]
mod zoning_probe;

use std::sync::OnceLock;

pub use {
    activation::{EnvironmentAdoption, adopt_city_environment},
    // The catalogue's canonical home is `crate::hooks::domains::region` (`crate::hooks::seams` is a
    // legacy re-export alias). Region-engine docs/tests address it through this module.
    crate::hooks::domains::region::{RegionSeam, ResolvedRegionSeams},
    profile::{
        ActiveRegionScalars, CityDimensionProfile, MAX_CUSTOM_CITY_SIDE_METERS,
        MAX_PROFILES_PER_OWNER, MAX_TOTAL_PROFILES, OwnerProfileSnapshot, RegionEnvironmentRegistry,
        RegionProfileError, VANILLA_CITY_SIDE_METERS, ZONING_CHUNK_WIDTH_METERS,
    },
    renderscript::{
        RenderScriptPatchResult, TERRAIN_RENDERSCRIPT_INSTANCE_ID, patch_control_map_renderscript,
    },
    region_apply::{AppliedCity, AppliedRegion, RegionApplyError, apply_region},
    region_declaration_loader::{
        AppliedModRegion, EnrolledModDirectory, REGION_DECLARATION_FILE_NAME,
        REGION_SLOTS_FILE_NAME, RegionDeclarationReport, load_and_apply_region_declarations,
    },
    region_slot_assignment::{RegionSlotAssignment, RegionSlotRequest, assign_region_slots},
    region_slots::{
        RegionSlotError, RegionSlotMap, RegionSlotParseError, Reassignment, SlotOutcome,
        VANILLA_SLOT_COUNT, VANILLA_SLOT_FIRST, VANILLA_SLOT_LAST, is_vanilla_slot,
    },
    shader_ps30::{
        COPY_CONTROL_MAP_FLOAT32_PS30, COPY_CONTROL_MAP_SHADER_NAME,
        copy_control_map_float32_ps30_bytes, is_copy_control_map_shader, validate_ps30_token_stream,
    },
    zoning_grid::{ExternalZoningGrid, ZoningChunkSlot, ZoningGridManager},
};

/// Whether the five `cZoningGrid` inner consumers dispatch to [`ExternalZoningGrid`].
///
/// `false` while the retail chunk slot / free-list ABI, raster tables, and `mUnplacedParcels`
/// owner-destructor lifetime are unrecovered for `10.3.6.0`. In this stage the flag is reported
/// to the loader by `hooks::RegionEngineHooks` and pinned by a compile-time assertion in
/// `tests/region_engine.rs`; the five consumers will encode it once their dispatch is installed,
/// so this constant stays the single source of truth the documentation quotes.
pub const ZONING_GRID_INNER_DISPATCH: bool = false;

static GLOBAL_REGION_REGISTRY: OnceLock<RegionEnvironmentRegistry> = OnceLock::new();
static GLOBAL_ZONING_GRID_MANAGER: OnceLock<ZoningGridManager> = OnceLock::new();

/// Shared process-wide [`RegionEnvironmentRegistry`] for active city dimension profiles.
pub fn global_region_registry() -> &'static RegionEnvironmentRegistry {
    GLOBAL_REGION_REGISTRY.get_or_init(RegionEnvironmentRegistry::new)
}

/// Shared process-wide [`ZoningGridManager`] owning RAII external `cZoningGrid` chunk buffers.
pub fn global_zoning_grid_manager() -> &'static ZoningGridManager {
    GLOBAL_ZONING_GRID_MANAGER.get_or_init(ZoningGridManager::new)
}
