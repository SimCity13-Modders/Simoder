#![deny(unsafe_code)]

//! Generic per-`environment` region-dimension, `cZoningGrid`, RenderScript, and `ps_3_0` shader
//! foundation for `simoder-d3d9`.
//!
//! `Simoder` provides only the low-level runtime mechanism and resource/memory isolation;
//! concrete map layouts and terrain generators live exclusively in mods.
//!
//! # `cZoningGrid` dispatch
//!
//! [`ZONING_GRID_INNER_DISPATCH`] is `true`: all five inner consumers (`RemoveParcel`,
//! `PointQuery`, `PolyQuery`, `AddOrUpdateParcel`, `ParcelQuery`) are detoured and dispatch to
//! [`ExternalZoningGrid`] whenever [`global_zoning_grid_manager`] owns a buffer for the instance
//! (`MiamiCenter/Simoder#41`). `cZoningGrid::Init` / `cZoningGrid::Shutdown` provision and release
//! those RAII buffers. A `2048 m` city never allocates one, so the retail inline `7 × 7` chunk array
//! at `[cZoningGrid + 0x00]` (`49 × 36 = 0x6E4`; `+0x14` inside a chunk is its element-vector
//! `begin`) keeps the untouched fast path. Stage coverage is reported to the loader as
//! `hooks::RegionEngineHooks`; the architecture is described in
//! `docs/architecture/region-engine.md`.
//!
//! # Two-level custom-dimension gate
//!
//! Every site that substitutes a custom dimension consults one predicate,
//! [`RegionEnvironmentRegistry::is_city_custom_active`]: a non-vanilla profile is selected **and**
//! its `environment_id` matches the EGB environment of the most recently initialized `cEcoGame`
//! instance (published by the shared `cEcoGame::InitGame` instance gate). The region map view runs
//! the same terrain stages without a custom city, so a profile applies to the loaded city only;
//! `docs/architecture/region-engine.md` lists which sites are per-instance, which are process-wide
//! with the city guard, and which are deliberately ungated process-wide scalar values.

#[cfg(all(windows, target_arch = "x86", not(test)))]
#[allow(unsafe_code)]
pub mod hooks;
#[cfg(all(windows, target_arch = "x86", not(test)))]
pub mod zoning_override;
pub mod activation;
pub mod profile;
pub mod region_apply;
pub mod region_declaration_loader;
pub mod region_slot_assignment;
pub mod region_slots;
pub mod renderscript;
pub mod save_environments;
pub mod save_root;
pub mod shader_constants;
pub mod shader_ps30;
pub mod stubs;
pub mod terrain_page;
pub mod zoning_grid;
// Same gate as `hooks`, which is the only caller: x86 release uses the record, and the test target
// still compiles it so the format stays covered.
#[cfg(all(feature = "engine-hook-probe", any(target_arch = "x86", test)))]
#[cfg_attr(test, allow(dead_code))]
mod bounds_probe;
#[cfg(all(feature = "engine-hook-probe", any(target_arch = "x86", test)))]
mod zoning_probe;
// Same caller gate as `hooks`: live x86 uses the counters, and the test target still compiles them
// so the summary format stays covered.
#[cfg(all(feature = "zoning-grid-probe", any(target_arch = "x86", test)))]
#[cfg_attr(test, allow(dead_code))]
pub(crate) mod zoning_grid_probe;

use std::sync::OnceLock;

pub use {
    activation::{EnvironmentAdoption, adopt_city_environment},
    // The catalogue's canonical home is `crate::hooks::domains::region` (`crate::hooks::seams` is a
    // legacy re-export alias). Region-engine docs/tests address it through this module.
    crate::hooks::domains::region::{RegionSeam, ResolvedRegionSeams},
    profile::{
        ActiveRegionScalars, CityDimensionProfile, MAX_CUSTOM_CITY_SIDE_METERS,
        MAX_PROFILES_PER_OWNER, MAX_TOTAL_PROFILES, OwnerProfileSnapshot, PLAY_AREA_HALF_EXTENT,
        RegionEnvironmentRegistry, RegionProfileError, VANILLA_CITY_SIDE_METERS,
        ZONING_CHUNK_WIDTH_METERS, play_area_bounds,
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
        VANILLA_REGION_SLOT_COUNT, VANILLA_SLOT_COUNT, VANILLA_SLOT_FIRST, VANILLA_SLOT_LAST,
        is_reserved_slot, is_vanilla_region_slot, is_vanilla_slot,
    },
    shader_constants::{
        CONTROL_DECAL_NAME_PREFIXES, DATA_VIEW_OVERLAY_NAME_PREFIXES, DefConstant, FamilyRule,
        MAX_COMPILED_PROGRAM_BYTES, MAX_PROGRAM_NAME_BYTES, NameEncoding,
        PIXEL_TERRAIN_CONTROL_MAP_NAME_PREFIXES, PS30_END_TOKEN, PS30_VERSION_TOKEN, ProgramFamily,
        ProgramRewrite, RETAIL_CLIP_HALF_EXTENT, RETAIL_UV_SCALE, RewriteError,
        ShaderConstantPlan, VERTEX_TERRAIN_CONTROL_MAP_NAME_PREFIXES, VS30_VERSION_TOKEN,
        compiled_program_len, decode_program_name, def_constants, is_program_version_token,
        program_family, ps30_token_len, rewrite_program_constants, vertex_program_family,
    },
    shader_ps30::{
        COPY_CONTROL_MAP_FLOAT32_PS30, COPY_CONTROL_MAP_SHADER_NAME,
        copy_control_map_float32_ps30_bytes, is_copy_control_map_shader, validate_ps30_token_stream,
    },
    terrain_page::{
        PAGE_LATTICE_BITS, PAGE_LATTICE_METERS, TERRAIN_HEIGHT_CELL_EXTENT,
        TERRAIN_HEIGHT_CELL_EXTENT_BITS, TERRAIN_HEIGHT_CELL_EXTENT_METERS,
        terrain_height_cell_extent_va,
    },
    zoning_grid::{ExternalZoningGrid, ZoningChunkSlot, ZoningGridManager},
};

/// Whether the five `cZoningGrid` inner consumers dispatch to [`ExternalZoningGrid`].
///
/// `true` since `MiamiCenter/Simoder#41`: every consumer detour consults
/// [`global_zoning_grid_manager`] and runs the Rust body when an external buffer exists for the
/// instance, forwarding to the verified `10.3.6.0` trampoline otherwise so a vanilla `2048 m` city
/// keeps the retail path. The flag is reported to the loader by `hooks::RegionEngineHooks` and
/// pinned by a compile-time assertion in `tests/region_engine.rs`, so it stays the single source of
/// truth the documentation quotes.
pub const ZONING_GRID_INNER_DISPATCH: bool = true;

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
