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
//! `cZoningGrid::Init` / `cZoningGrid::Shutdown` provision and release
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
//!
//! # Profile-level exceptions
//!
//! Two seams cannot use the strict city guard, because they run before `cEcoGame::InitGame`
//! publishes the city environment:
//!
//! - [`RegionSeam::CollisionAddTerrain`] runs in `cGraphicsGame::StartGame`, before the publication,
//!   so it consults the profile-level [`RegionEnvironmentRegistry::is_custom_active`] only. The
//!   Bullet height field would otherwise keep the retail `±1024 m` extents (the invisible wall and
//!   the piecewise gizmo offset).
//! - [`RegionSeam::CreateVertexShaderCache`] runs while the game creates its compiled shader items,
//!   also before the publication. Its emitted gate opens on the armed profile and applies the
//!   published-city comparison only once a city environment is known, so a later-created shader for
//!   a mismatched city still keeps the retail bytecode while the cold load can transform.
//!
//! Trade-off: a custom profile still selected while a vanilla `2048 m` city starts also widens that
//! city's collision box and (for the cold shader load, before the city is distinguishable) its
//! terrain vertex-shader control-map scale; the emitted stubs and their rationale are documented in
//! [`stubs`], and the gates are covered by
//! `collision_terrain_profile_gate_opens_before_the_city_environment_is_published` in
//! `tests/region_engine.rs`.

#[cfg(all(windows, target_arch = "x86", not(test)))]
#[allow(unsafe_code)]
pub mod hooks;
// Pure decision and its tests for the runtime `D3DXCompileShader` seam (seam 28). It is host
// testable on every target; only the emitted x86 stub and the `ID3DXBuffer` publish live in the
// x86-only runtime module.
mod d3dx_compile;
// Bounded probe state for the seam-28 selector: pure rate-limit/cap and decision classification, so
// the host test target covers the log budget without D3D.
mod d3dx_compile_probe;
#[cfg(all(windows, target_arch = "x86", not(test)))]
#[allow(unsafe_code)]
mod d3dx_compile_runtime;
// Fail-closed `d3dx9_43!D3DXCompileShader` IAT-slot seam (seam 29): the one import slot both compile
// wrappers call. The pure slot/ABI helpers are host testable; export resolution, the slot exchange
// through the shared pointer-slot writer and the probe stub live in the x86-only runtime.
#[cfg(any(test, all(windows, target_arch = "x86", not(test))))]
#[allow(unsafe_code)]
mod d3dx_iat;
// The terrain spare-uniform upload ledger: pure scheduling on every target, and the hook-free
// device-global read/`SetVertexShaderConstantF` call on the x86 release target.
pub mod activation;
pub mod control_map_boot;
pub(crate) mod forest_rt;
/// Developer-only per-layer UV/map scaling switches.
pub(crate) mod layer_probe;
pub mod profile;
pub mod region_apply;
pub mod region_declaration_loader;
#[cfg(any(test, all(windows, target_arch = "x86", not(test))))]
#[allow(unsafe_code)]
pub(crate) mod region_uv;
#[cfg(all(windows, target_arch = "x86", not(test)))]
pub mod zoning_override;
// Fail-closed `pathsTopDown` veto of the terrain RenderScript graph (seam 30). The pure target
// selection, emitter and log budget are host testable; the bounded pointer walk and the retail
// vtable calls are compiled for the x86 target only.
#[allow(unsafe_code)]
pub mod region_paths;
// Production gate-decision diagnostics: the reason a shipped gate replayed retail,
// rate-limited to one line per gate identity and reason per city load.
pub(crate) mod gate_log;
// Release-path city-load diagnostics: the `102` error-code map, the unknown-save-environment WARN
// and the state-header load observer.
pub mod load_diagnostics;
// Read-only host-side introspection snapshots for the MCP `region-runtime`, `region-validate`
// and `region-metadata` routes.
pub mod mcp_introspection;
// Zero-hook game-thread live terrain height & water-level probe for MCP.
#[allow(unsafe_code)]
pub mod height_probe;
// Custom-template claim-card rating overlay: the deposit-mask
// `0..=3` projection recorded at the Schema 4 mount and merged into the retail launcher/game UI
// registry at runtime (retail rows untouched, quiet when no custom template is declared).
pub mod claim_ratings;
// Launcher region-template cache refresh after a live region-mod enable/disable: re-queries
// the native template list through the game's own bindings and updates the launcher's preload cache.
pub mod map_icon_art;
pub mod map_icon_scale;
pub mod region_slot_assignment;
pub mod region_slots;
pub mod region_template_refresh;
pub mod renderscript;
pub mod save_environments;
pub mod save_root;
pub mod vram_budget;
// Read-only stale static `000_*.package` detection in SimCityData.
#[cfg(test)]
mod region_failure_surface_tests;
pub mod stale_static_packages;
pub use stale_static_packages::{
    scan_stale_static_packages, stale_static_package_warning, warn_stale_static_packages,
};
// Bounded value-only capture of the engine-uploaded `worldToLight` / `shadowFrustumInfo` constant
// banks, armed only while a custom city scope is active.
pub mod shader_ps30;
pub(crate) mod shadow_capture;
pub mod stubs;
pub mod template_environments;
pub mod terrain_mesh;
pub mod terrain_page;
pub mod zoning_grid;

use std::sync::OnceLock;

pub use {
    // The catalogue's canonical home is `crate::hooks::domains::region` (`crate::hooks::seams` is a
    // legacy re-export alias). Region-engine docs/tests address it through this module.
    crate::hooks::domains::region::{RegionSeam, ResolvedRegionSeams},
    activation::{
        CityEnvironment, CityEnvironmentDecision, EnvironmentAdoption, EnvironmentSource,
        adopt_city_environment, adopt_decided_environment, clear_city_scope,
        decide_city_environment,
    },
    control_map_boot::{
        DECLARED_CONTROL_MAP_SIDE_WAIT, await_control_map_rt_side_before_device,
        control_map_rt_created_line, report_control_map_rt_created,
    },
    load_diagnostics::{
        ADD_FAILED_HINT, LoadFailureAlert, LoadFailureReason, LoadResultKind,
        MESSAGE_CITY_LOAD_ADD_FAILED, MESSAGE_CITY_LOAD_FAILED, MESSAGE_CITY_LOAD_OK,
        PendingLoadCause, REFUSED_CUSTOM_STATE_DETAIL, SC_CITY_LOAD_FAILED_TELEMETRY_CODE,
        UNATTRIBUTED_FAILURE_HINT, UNATTRIBUTED_FAILURE_REASON, diagnose_state_environment,
        environment_mismatch_line, is_unknown_save_environment, latest_load_failure,
        load_failure_alert, load_result_line, load_result_line_with_cause,
        state_header_failure_cause, unknown_saved_environment_warning,
    },
    profile::{
        AUTHORED_RASTER_METERS_PER_PIXEL, ActiveRegionScalars, CityDimensionProfile,
        HEIGHT_SPAN_BITS, HEIGHT_SPAN_METERS, InstanceEnvironmentMatch, LayerResolutions,
        LayerVariant, MAX_CUSTOM_CITY_SIDE_METERS, MAX_LAYER_RT_SIDE, OwnerProfileSnapshot,
        PLAY_AREA_HALF_EXTENT, RASTER_POLICY_VERSION, RasterFamily, RasterResolution,
        RasterResolutionError, RasterResolutions, RegionEnvironmentRegistry, RegionProfileError,
        SharedAliasSiteLayout, StateEnvironmentLayout, VANILLA_CITY_SIDE_METERS,
        ZONING_CHUNK_WIDTH_METERS, original_height_sample_index, play_area_bounds,
    },
    region_apply::{AppliedCity, AppliedRegion, RegionApplyError, apply_region},
    region_declaration_loader::{
        AppliedModRegion, DeclaredRegionPackage, DeclaredRegionPackageSource, EnrolledModDirectory,
        MAX_DECLARED_PACKAGE_BYTES, MAX_FAILURE_MESSAGE_CHARS, REGION_DECLARATION_FILE_NAME,
        REGION_SLOTS_FILE_NAME, RegionDeclarationFailure, RegionDeclarationReport,
        bound_failure_message, declared_packages_fingerprint, load_and_apply_region_declarations,
        parse_declared_city_side, schema4_declared_city_sides,
    },
    region_slot_assignment::{RegionSlotAssignment, RegionSlotRequest, assign_region_slots},
    region_slots::{
        Reassignment, RegionSlotError, RegionSlotMap, RegionSlotParseError, SlotOutcome,
        VANILLA_REGION_SLOT_COUNT, VANILLA_SLOT_COUNT, VANILLA_SLOT_FIRST, VANILLA_SLOT_LAST,
        is_reserved_slot, is_vanilla_region_slot, is_vanilla_slot,
    },
    renderscript::{
        RenderScriptPatchResult, TERRAIN_RENDERSCRIPT_INSTANCE_ID, patch_control_map_renderscript,
    },
    shader_ps30::{
        COPY_CONTROL_MAP_BODY_WORDS, COPY_CONTROL_MAP_DEFAULT_CONTROL_RT_SIDE,
        COPY_CONTROL_MAP_PROGRAM_SLOT_LEN, COPY_CONTROL_MAP_PS30_WORDS,
        COPY_CONTROL_MAP_RECORD_SAMPLE_LEN, COPY_CONTROL_MAP_SHADER_NAME,
        COPY_CONTROL_MAP_STOCK_BODY, SHADER_PATCH_DISABLE_ENV,
        copy_control_map_control_side_for_runtime, copy_control_map_float32_ps30_bytes,
        copy_control_map_instruction_bytes, copy_control_map_name_offset,
        copy_control_map_program_kind, copy_control_map_ps30_words, is_copy_control_map_shader,
        shader_patch_enabled, shader_patch_enabled_from, validate_ps30_program,
        validate_ps30_token_stream, validated_copy_control_map_ptr, validated_ps30_bytes,
    },
    template_environments::{
        DeclaredEnvironment, DeclaredRegionTemplates, DeclaredTemplate, TemplateDeclareRejection,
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
/// `true`: every consumer detour consults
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
