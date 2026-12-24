#![forbid(unsafe_code)]

//! Adopt the environment a city actually reports.
//!
//! [`RegionEnvironmentRegistry::activate_environment`] activates a **registered** environment and
//! otherwise returns `None`, leaving whatever was active before in place. That is wrong for a city
//! transition: a city whose environment nobody declared must run on the vanilla fast path, not on the
//! previous city's dimensions. [`adopt_city_environment`] makes that rule explicit and reports which
//! case applied, so the loader can log it instead of guessing.
//!
//! A registered environment that happens to be the vanilla profile is a legal selection (a mod may
//! declare it deliberately), so it activates like any other profile.
//!
//! # Two environment sources
//!
//! The city's own saved state is the authoritative source once it exists, but a **fresh** city has
//! no readable save yet. The declaring mod's region template bakes the same environment group, so
//! [`decide_city_environment`] combines both sources:
//!
//! - a saved environment wins;
//! - with no saved environment, the declared template environment is used
//!   ([`EnvironmentSource::TemplateDeclaration`]) so the profile is active at first load;
//! - when both exist and disagree nothing is activated, because the loader cannot tell which one
//!   belongs to the city it is entering; and
//! - when neither exists the registry is left untouched (absence of data is not evidence of a
//!   vanilla city).

use super::profile::{CityDimensionProfile, RasterResolutions, RegionEnvironmentRegistry};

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

    /// Data-raster table of the adopted profile, or `None` when the vanilla path stayed active.
    ///
    /// The loader logs this line next to the environment decision, so an authored region's expected
    /// heights/water/pollution/deposits sizes are stated once, by the policy owner, at activation
    /// time.
    pub fn raster_resolutions(&self) -> Option<RasterResolutions> {
        match self {
            Self::Activated(profile) => Some(profile.raster_resolutions()),
            Self::VanillaUnregistered => None,
        }
    }
}

/// Where the environment of a city being loaded came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvironmentSource {
    /// The city's own saved state (`<regionId>/<cityUid>/state_file_*.egb`).
    SavedCityState,
    /// The declaring mod's region template, used when the city has no readable saved state yet.
    TemplateDeclaration,
}

impl EnvironmentSource {
    /// Stable source text for the loader's `region-profile:` decision line.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SavedCityState => "city-state",
            Self::TemplateDeclaration => "template-declaration",
        }
    }
}

/// Which lifecycle point published the active city scope.
///
/// The load-time scope has two publishers: the native host resolves the target city **before** it
/// dispatches `loadGame` ([`Self::LoadDispatch`], the earliest reliable point), and the periodic UI
/// observation re-adopts it as an idempotent confirmation/fallback ([`Self::CityObservation`] and
/// [`Self::TemplateDeclaration`]). Both end in [`RegionEnvironmentRegistry::set_city_scope`], and the
/// `city-scope` loader line names the publisher so the ordering is provable from the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CityScopeSource {
    /// The native host resolved the configured target city before dispatching `loadGame`.
    LoadDispatch,
    /// The UI/main-thread tick observed the active city and its saved/declared environment.
    CityObservation,
    /// The declaring mod's region template, adopted while the player is still in the region view.
    TemplateDeclaration,
    /// The `cEcoGame::InitGame` instance gate adopted the state header's provisioned environment.
    ///
    /// This is the only publisher that runs on the UI-click load path before the engine reads the
    /// city's state: the emitted gate publishes `[cEcoGame+0x3D4]` and calls the adopter, which
    /// activates the provisioned profile **and** republishes the load-time scope so the state read
    /// sees the city being loaded instead of the previously loaded city's scope.
    InstanceGate,
}

impl CityScopeSource {
    /// Stable source text for the loader's `city-scope` line.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LoadDispatch => "load-dispatch",
            Self::CityObservation => "city-observation",
            Self::TemplateDeclaration => "template-declaration",
            Self::InstanceGate => "instance-gate",
        }
    }
}

/// A city environment the decision selected, and the source it came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CityEnvironment {
    /// Environment group the city being entered reports.
    pub environment: u32,
    /// Source that named the environment.
    pub source: EnvironmentSource,
}

/// The single decision that turns the two environment sources into one activation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CityEnvironmentDecision {
    /// Activate the registered profile of this environment.
    Adopt(CityEnvironment),
    /// The saved state and the declared template disagree, so neither is trusted.
    Mismatch {
        /// Environment the city's saved state reports.
        saved: u32,
        /// Environment the declared region template bakes.
        declared: u32,
    },
    /// Neither source names an environment; the registry keeps its previous selection.
    Unknown,
}

impl CityEnvironmentDecision {
    /// Stable reason text for the loader's `region-profile:` decision line.
    pub const fn reason(self) -> &'static str {
        match self {
            Self::Adopt(CityEnvironment {
                source: EnvironmentSource::SavedCityState,
                ..
            }) => "saved-city-state",
            Self::Adopt(CityEnvironment {
                source: EnvironmentSource::TemplateDeclaration,
                ..
            }) => "fresh-city-template-declaration",
            Self::Mismatch { .. } => "saved-declared-environment-mismatch",
            Self::Unknown => "no-city-environment",
        }
    }

    /// The environment to adopt, if this decision adopts one.
    pub const fn environment(self) -> Option<u32> {
        match self {
            Self::Adopt(city) => Some(city.environment),
            Self::Mismatch { .. } | Self::Unknown => None,
        }
    }

    /// The winning source, if this decision adopts one.
    pub const fn source(self) -> Option<EnvironmentSource> {
        match self {
            Self::Adopt(city) => Some(city.source),
            Self::Mismatch { .. } | Self::Unknown => None,
        }
    }
}

/// Decide which environment the city being entered must run on.
///
/// `saved` is the environment the city's own saved state reports (when one was readable) and
/// `declared` is the environment the declaring mod's region template bakes for that city. The
/// decision is fail-closed: a disagreement between the two sources is [`CityEnvironmentDecision::Mismatch`]
/// and never selects either one, and an absent pair leaves the registry untouched.
pub fn decide_city_environment(
    saved: Option<u32>,
    declared: Option<u32>,
) -> CityEnvironmentDecision {
    match (saved, declared) {
        (Some(saved), Some(declared)) if saved != declared => {
            CityEnvironmentDecision::Mismatch { saved, declared }
        }
        (Some(environment), _) => CityEnvironmentDecision::Adopt(CityEnvironment {
            environment,
            source: EnvironmentSource::SavedCityState,
        }),
        (None, Some(environment)) => CityEnvironmentDecision::Adopt(CityEnvironment {
            environment,
            source: EnvironmentSource::TemplateDeclaration,
        }),
        (None, None) => CityEnvironmentDecision::Unknown,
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
    adopt_city_environment_at(registry, environment, CityScopeSource::CityObservation)
}

/// Activate the profile registered for `environment` and attribute the publication to `source`.
///
/// This is the one adoption body: [`adopt_city_environment`] is the UI-observation entry point and
/// [`adopt_load_dispatch_decision`] is the pre-creation entry point. Both publish the same registry
/// state, so a later UI observation of the same city is an idempotent confirmation (no scope change,
/// no re-mount, no second log line).
pub fn adopt_city_environment_at(
    registry: &RegionEnvironmentRegistry,
    environment: u64,
    source: CityScopeSource,
) -> EnvironmentAdoption {
    let custom_before = registry.is_city_scope_custom();
    let mut adoption = match registry.activate_environment(environment) {
        Some(profile) => EnvironmentAdoption::Activated(profile),
        None => {
            registry.clear_active_environment();
            EnvironmentAdoption::VanillaUnregistered
        }
    };
    // Control-map VRAM budget: a profile whose control-map
    // family exceeds the explicit budget falls back to the vanilla path with a WARN instead of
    // letting the game allocate the enlarged render targets. The registry keeps the declaration
    // for a later city with a smaller control map (or a raised budget).
    let mut vram_fallback: Option<super::vram_budget::VramBudgetExceeded> = None;
    if let EnvironmentAdoption::Activated(profile) = adoption
        && let Err(exceeded) = super::vram_budget::check_vram_budget(&profile)
    {
        log_vram_budget(&exceeded);
        registry.clear_active_environment();
        adoption = EnvironmentAdoption::VanillaUnregistered;
        vram_fallback = Some(exceeded);
    }
    // The load-time scope is what makes the custom transforms apply to **this** city only. It is
    // published even for an unregistered (vanilla) environment so a city switch away from a custom
    // city cannot leave the previous city's scope open.
    let scope_changed = registry.set_city_scope(u32::try_from(environment).ok(), source);
    let custom = registry.is_city_scope_custom();
    let resolved_variant = match adoption {
        EnvironmentAdoption::Activated(profile) => Some((
            profile.side_meters(),
            profile.layer_variant().as_str(),
            profile.layer_variant_source().as_str(),
        )),
        EnvironmentAdoption::VanillaUnregistered => None,
    };
    if scope_changed || custom != custom_before {
        let (reason, side) = if vram_fallback.is_some() {
            ("vram-budget", super::profile::VANILLA_CITY_SIDE_METERS)
        } else {
            match adoption {
                EnvironmentAdoption::Activated(profile) => {
                    ("environment-adopted", profile.side_meters())
                }
                EnvironmentAdoption::VanillaUnregistered => ("environment-unregistered", 2048),
            }
        };
        log_city_scope(&format!(
            "city-scope custom={custom} env=0x{environment:08X} side={side} \
             source={} reason={reason}",
            source.as_str()
        ));
        if let Some((side, variant, variant_source)) = resolved_variant {
            log_layer_variant(&layer_variant_log_line(side, variant, variant_source));
        }
    }
    // Publish the uploader value for this scope even when the registry did not change: the device
    // may have been recreated (or the UI observation re-adopts the same city), and the upload ledger
    // is what makes that idempotent. This runs before the city's first draw because the scope is
    // published before the engine creates the city's shaders/resources.
    let (side, adopted_profile) = match adoption {
        EnvironmentAdoption::Activated(profile) => (profile.side_meters(), Some(profile)),
        EnvironmentAdoption::VanillaUnregistered => {
            (super::profile::VANILLA_CITY_SIDE_METERS, None)
        }
    };
    publish_spare_uniform_scope(custom, side);
    // The shadow-frustum override compensates for custom city sizes only: a declared `2 km`
    // custom city is dimensionally retail, so it keeps the retail shadow path (the same guard the
    // `city-scope` spare-uniform scale applies).
    publish_shadow_capture_scope(custom && side > super::profile::VANILLA_CITY_SIDE_METERS);
    publish_chunk_renderer_city(
        u32::try_from(environment).unwrap_or(0),
        side,
        adopted_profile.as_ref(),
        source,
    );
    adoption
}

/// Publish the city scope from a resolved load-dispatch decision, before the engine creates the
/// city's shaders, render targets or mounted resources.
///
/// This is the earliest reliable publication point: the native host knows the exact target city
/// before it evaluates `loadGame`, so the first `CreateVertexShaderCache`/`D3dxCompileShader*` call
/// and the first resource mount already see the profile of the city being entered.
///
/// Fail-safe: a decision that cannot be made ([`CityEnvironmentDecision::Mismatch`] or
/// [`CityEnvironmentDecision::Unknown`]) never leaves a previous city's scope open. It is cleared
/// with a `city-scope pending` line, the load stays retail, and the UI-observation fallback
/// re-adopts and re-mounts as soon as the identity arrives.
pub fn adopt_load_dispatch_decision(
    registry: &RegionEnvironmentRegistry,
    decision: CityEnvironmentDecision,
) -> Option<EnvironmentAdoption> {
    match decision {
        CityEnvironmentDecision::Adopt(city) => Some(adopt_city_environment_at(
            registry,
            u64::from(city.environment),
            CityScopeSource::LoadDispatch,
        )),
        CityEnvironmentDecision::Mismatch { saved, declared } => {
            log_city_scope(&format!(
                "city-scope pending reason=saved-declared-environment-mismatch \
                 source={} env=none saved=0x{saved:08X} declared=0x{declared:08X}",
                CityScopeSource::LoadDispatch.as_str()
            ));
            clear_city_scope(
                registry,
                "load-dispatch-pending",
                CityScopeSource::LoadDispatch,
            );
            None
        }
        CityEnvironmentDecision::Unknown => {
            log_city_scope(&format!(
                "city-scope pending reason=no-city-environment source={} env=none",
                CityScopeSource::LoadDispatch.as_str()
            ));
            clear_city_scope(
                registry,
                "load-dispatch-pending",
                CityScopeSource::LoadDispatch,
            );
            None
        }
    }
}

/// Clear the load-time city scope and active profile scalars when no city is active (menu, region view).
///
/// Every custom transform — including the ungated/profile-gated `cGraphicsGame::StartGame` seams
/// (`TerrainPhysicsFace`, `CollisionAddTerrain`, `ControlExtentX/Y`, `FlatteningSlot730`) — returns
/// to the retail `2048 m` path until the next custom city's environment is adopted. Profiles stay
/// registered in [`RegionEnvironmentRegistry`], so entering a declared custom city re-activates its
/// profile automatically without any carryover into vanilla `2048 m` cities.
pub fn clear_city_scope(
    registry: &RegionEnvironmentRegistry,
    reason: &str,
    source: CityScopeSource,
) {
    let scope_changed = registry.set_city_scope(None, source);
    let had_active = registry.active_environment_id().is_some();
    if had_active {
        registry.clear_active_environment();
    }
    if !scope_changed && !had_active {
        return;
    }
    log_city_scope(&format!("city-scope custom=false env=none reason={reason}"));
    // Menu/region view: restore the retail control-map scale so a pixel cache that stays patched in
    // memory renders exactly like retail until the next city's scope is adopted.
    publish_spare_uniform_scope(false, super::profile::VANILLA_CITY_SIDE_METERS);
    publish_shadow_capture_scope(false);
    publish_chunk_renderer_region_view(source);
}

/// Switch the unified 100% chunk-based renderer to the active city space (Vanilla 2 km or Custom).
fn publish_chunk_renderer_city(
    environment: u32,
    side_meters: u32,
    profile: Option<&CityDimensionProfile>,
    source: CityScopeSource,
) {
    #[cfg(all(windows, not(test)))]
    crate::chunk_renderer::runtime::switch_world_space(
        crate::chunk_renderer::ChunkWorldSpace::City {
            environment,
            side_meters,
        },
        profile,
        source.as_str(),
    );
    #[cfg(not(all(windows, not(test))))]
    let _ = (environment, side_meters, profile, source);
}

/// Switch the unified 100% chunk-based renderer cleanly back to Region View when leaving a city.
fn publish_chunk_renderer_region_view(source: CityScopeSource) {
    #[cfg(all(windows, not(test)))]
    crate::chunk_renderer::runtime::switch_world_space(
        crate::chunk_renderer::ChunkWorldSpace::RegionView {
            side_meters: crate::chunk_renderer::DEFAULT_REGION_VIEW_SIDE_METERS,
        },
        None,
        source.as_str(),
    );
    #[cfg(not(all(windows, not(test))))]
    let _ = source;
}

/// World space and profile described by the currently published city scope, if any.
///
/// This is the single decision the UI sync uses to restore `ChunkWorldSpace::City` when the
/// player returns from Region View to the city. A custom city scope uses its profile's side and
/// physics contract; a published non-custom/vanilla scope restores the retail `2048 m` city space.
/// No published city scope returns `None` so a region/menu phase cannot accidentally open a city.
pub(crate) fn city_view_space_decision(
    registry: &RegionEnvironmentRegistry,
) -> Option<(
    crate::chunk_renderer::ChunkWorldSpace,
    Option<CityDimensionProfile>,
)> {
    let environment = registry.city_scope()?;
    let profile = registry.active_city_scope_profile();
    let side_meters = profile.map_or(super::profile::VANILLA_CITY_SIDE_METERS, |profile| {
        profile.side_meters()
    });
    Some((
        crate::chunk_renderer::ChunkWorldSpace::City {
            environment,
            side_meters,
        },
        profile,
    ))
}

/// Environment key for a [`crate::chunk_renderer::ChunkWorldSpace::City`] switch driven by the
/// instance-gate adopter.
///
/// An accepted custom state header may carry the profile's declared-region alias as its
/// `environment` while the adopter publishes the owning profile's environment to the city scope and
/// the other world-space publishers (`city-observation`, load dispatch, `restore_city_view_space`)
/// key City space by that profile environment. Because `ChunkWorldSpace::City` equality includes
/// `environment`, passing the raw state-header alias makes an alias→profile Play reset the chunk
/// renderer twice. Normalize to the owning profile environment whenever one owns the state header;
/// vanilla/unregistered headers (`None`) and an owning environment outside the published `u32`
/// scope keep the state-header environment. The caller keeps the existing accepted/bootstrap
/// control flow unchanged; only the City space key is normalized.
#[cfg_attr(not(all(windows, target_arch = "x86", not(test))), allow(dead_code))]
pub(crate) fn city_world_environment(
    environment: u32,
    owner_profile_environment: Option<u64>,
) -> u32 {
    owner_profile_environment
        .and_then(|profile_environment| u32::try_from(profile_environment).ok())
        .unwrap_or(environment)
}

#[cfg_attr(not(all(windows, not(test))), allow(dead_code))]
/// Restore the active city's [`crate::chunk_renderer::ChunkWorldSpace::City`] and reserved
/// uniform scope after a Region View UI phase.
///
/// Calls the chunk renderer's single space switcher (which marks the constant banks dirty) and
/// defers the matching spare-uniform City scope; the render thread re-uploads the bank before the
/// next draw.
pub(crate) fn restore_city_view_space(registry: &RegionEnvironmentRegistry, source: &str) {
    #[cfg(all(windows, not(test)))]
    {
        let Some((space, profile)) = city_view_space_decision(registry) else {
            return;
        };
        if let crate::chunk_renderer::ChunkWorldSpace::City { side_meters, .. } = space {
            #[cfg(all(windows, target_arch = "x86", not(test)))]
            crate::region_engine::region_uv::defer_city_scope(
                registry.is_city_scope_custom(),
                side_meters,
            );
            let _ = side_meters;
        }
        crate::chunk_renderer::runtime::switch_world_space(space, profile.as_ref(), source);
    }
    #[cfg(not(all(windows, not(test))))]
    let _ = (registry, source);
}

/// Publish the terrain spare-uniform value for one city scope.
///
/// The uploader is a no-op outside the Windows x86 release build, so the decision stays host
/// testable and the shipped artifact keeps the only observable `REGION_UV` line.
fn publish_spare_uniform_scope(custom: bool, side_meters: u32) {
    #[cfg(all(windows, target_arch = "x86", not(test)))]
    crate::region_engine::region_uv::on_city_scope(
        custom,
        side_meters,
        crate::region_engine::region_uv::UploadSource::CityScope,
    );
    #[cfg(not(all(windows, target_arch = "x86", not(test))))]
    let _ = (custom, side_meters);
}

/// Arm the shadow constant-bank capture and the VS `shadowFrustumInfo` override for one city scope.
///
/// A custom city arms both the value-only capture (forwards the matched `worldToLight` /
/// `shadowFrustumInfo` banks once per load) and the override (restores the VS `shadowFrustumInfo`
/// bank to the retail `(1,1,1,1)` identity); leaving the city (or entering a vanilla one) disarms
/// both and emits the one summary line. Vanilla / menu / region-view never override: the retail
/// identity is already uploaded there and the C gate only fires on a custom city whose bound vertex
/// shader is the `shadowFrustumInfo` VS.
fn publish_shadow_capture_scope(custom: bool) {
    crate::region_engine::shadow_capture::set_active(custom);
}

/// Emit the one `city-scope` decision line on the shipped loader target.
///
/// The loader log owner is Windows-only and absent from the host test build, so the decision is
/// testable on every target while the shipped artifact keeps the observable line.
fn log_city_scope(line: &str) {
    #[cfg(all(windows, not(test)))]
    crate::win32_loader::emit_log(
        simoder_core::LogLevel::Info,
        simoder_core::LogSourceType::Loader,
        "simoder.region",
        line,
    );
    #[cfg(not(all(windows, not(test))))]
    let _ = line;
}

/// Render the resolved-variant record: `layer-variant side=<m> variant=<v> source=default|config`.
///
/// `source=default` is the maintainer-approved side-based resolver; `source=config` is an
/// explicit per-city `layerVariant` declaration that won over it. Emitted only for a final custom
/// adoption (a budget fallback to vanilla logs `vram-budget` instead).
pub(crate) fn layer_variant_log_line(side: u32, variant: &str, source: &str) -> String {
    format!("layer-variant side={side} variant={variant} source={source}")
}

/// Emit the resolved-variant record on the same `simoder.region` loader source as `city-scope`.
fn log_layer_variant(line: &str) {
    #[cfg(all(windows, not(test)))]
    crate::win32_loader::emit_log(
        simoder_core::LogLevel::Info,
        simoder_core::LogSourceType::Loader,
        "simoder.region",
        line,
    );
    #[cfg(not(all(windows, not(test))))]
    let _ = line;
}

/// Emit the explicit WARN for a control-map VRAM budget fallback.
fn log_vram_budget(exceeded: &super::vram_budget::VramBudgetExceeded) {
    #[cfg(all(windows, not(test)))]
    crate::win32_loader::emit_log(
        simoder_core::LogLevel::Warning,
        simoder_core::LogSourceType::Loader,
        "simoder.region",
        &exceeded.warn_line(),
    );
    #[cfg(not(all(windows, not(test))))]
    let _ = exceeded;
}

/// Apply a [`CityEnvironmentDecision`] to the registry.
///
/// Only [`CityEnvironmentDecision::Adopt`] touches the registry. A mismatch keeps the previous
/// selection (it is not evidence about this city either) and reports it so the loader can log the
/// concrete source values; the two-level custom-dimension gate keeps the previous profile closed
/// for this city's `cEcoGame` instance because the instance publishes a different environment.
pub fn adopt_decided_environment(
    registry: &RegionEnvironmentRegistry,
    decision: CityEnvironmentDecision,
) -> Option<EnvironmentAdoption> {
    decision
        .environment()
        .map(|environment| adopt_city_environment(registry, u64::from(environment)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use simoder_formats::{LayerVariant, LayerVariantSource};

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
        registry
            .register_profile(OWNER, 4096, profile(4096))
            .unwrap();
        let adoption = adopt_city_environment(&registry, 4096);
        assert!(adoption.is_custom());
        assert_eq!(registry.active_environment_id(), Some(4096));
    }

    /// The default 32 km profile is `minimal` (133.3 MiB) and stays custom; an **explicit**
    /// `quality` variant at 32 km (2041.2 MiB) exceeds the default 1024 MiB budget and falls back
    /// to the vanilla path; the registry keeps the declaration but publishes no custom scope.
    #[test]
    fn a_32_km_profile_falls_back_to_vanilla_over_budget() {
        let registry = RegionEnvironmentRegistry::new();
        let profile = CityDimensionProfile::new(32768, 2048, 4096, 2048, 4096)
            .unwrap()
            .with_layer_variant(LayerVariant::Quality);
        registry
            .register_profile(OWNER, 0xC0DE_4096, profile)
            .unwrap();
        let adoption = adopt_city_environment(&registry, 0xC0DE_4096);
        assert_eq!(adoption, EnvironmentAdoption::VanillaUnregistered);
        assert_eq!(registry.active_environment_id(), None);
        assert!(!registry.is_custom_active());
    }

    /// A `4 km` / `8 km` profile stays custom inside the default budget with the resolved default
    /// variants (`quality` 186.8 MiB at 4 km, `balanced` 507.3 MiB at 8 km).
    #[test]
    fn a_2048_control_map_profile_stays_custom_within_budget() {
        let registry = RegionEnvironmentRegistry::new();
        let profile = CityDimensionProfile::new(8192, 512, 1024, 512, 4096).unwrap();
        registry
            .register_profile(OWNER, 0xC0DE_2048, profile)
            .unwrap();
        let adoption = adopt_city_environment(&registry, 0xC0DE_2048);
        assert_eq!(
            adoption,
            EnvironmentAdoption::Activated(profile.resolve_layer_variant().unwrap())
        );
        assert_eq!(registry.active_environment_id(), Some(0xC0DE_2048));
        assert!(registry.is_custom_active());
        // 4 km stays custom too.
        let p4 = CityDimensionProfile::new(4096, 256, 512, 512, 2048).unwrap();
        registry.register_profile(OWNER, 0x0000_00A4, p4).unwrap();
        assert_eq!(
            adopt_city_environment(&registry, 0x0000_00A4),
            EnvironmentAdoption::Activated(p4.resolve_layer_variant().unwrap())
        );
    }

    fn profile_for_side(side: u32, control: u32) -> CityDimensionProfile {
        let eco = (side / 16).clamp(128, 2048);
        let f0 = (side / 8).clamp(256, 4096);
        let physics = eco.clamp(512, 2048);
        CityDimensionProfile::new(side, eco, f0, physics, control).expect("valid test profile")
    }

    /// The approved default resolver keeps every supported side custom under the 1024 MiB budget:
    /// 4 km quality (186.8), 8 km balanced (507.3), 16 km balanced (558.3), 32 km minimal (133.3).
    #[test]
    fn default_variants_keep_every_supported_side_custom_under_the_default_budget() {
        let registry = RegionEnvironmentRegistry::new();
        for (index, (side, expected, control)) in [
            (4096, LayerVariant::Quality, 2048),
            (8192, LayerVariant::Balanced, 4096),
            (16384, LayerVariant::Balanced, 4096),
            (32768, LayerVariant::Minimal, 4096),
        ]
        .into_iter()
        .enumerate()
        {
            let environment = 0xD000 + index as u64;
            registry
                .register_profile(OWNER, environment, profile_for_side(side, control))
                .unwrap();
            let adoption = adopt_city_environment(&registry, environment);
            let EnvironmentAdoption::Activated(profile) = adoption else {
                panic!("side {side} must stay custom with its default variant");
            };
            assert_eq!(profile.side_meters(), side);
            assert_eq!(profile.layer_variant(), expected, "side {side}");
            assert_eq!(profile.layer_variant_source(), LayerVariantSource::Default);
            assert_eq!(
                registry
                    .active_city_scope_profile()
                    .unwrap()
                    .layer_variant(),
                expected,
                "published profile uses the resolved variant at side {side}"
            );
            assert!(
                crate::region_engine::vram_budget::check_vram_budget(&profile).is_ok(),
                "default variant at side {side} must fit the 1024 MiB budget"
            );
            assert!(registry.is_custom_active());
        }
    }

    /// An explicit declaration wins over the side default with `source=config`: 8 km explicit
    /// `quality` stays custom (747.3 MiB), while 32 km explicit `quality` (2041.2 MiB) exceeds the
    /// budget and falls back to vanilla.
    #[test]
    fn explicit_layer_variant_wins_over_the_side_default() {
        let registry = RegionEnvironmentRegistry::new();
        let p8 = profile_for_side(8192, 4096).with_layer_variant(LayerVariant::Quality);
        registry.register_profile(OWNER, 0xD101, p8).unwrap();
        let EnvironmentAdoption::Activated(adopted) = adopt_city_environment(&registry, 0xD101)
        else {
            panic!("explicit 8 km quality must stay custom");
        };
        assert_eq!(adopted.layer_variant(), LayerVariant::Quality);
        assert_eq!(adopted.layer_variant_source(), LayerVariantSource::Config);

        let p32 = profile_for_side(32768, 4096).with_layer_variant(LayerVariant::Quality);
        registry.register_profile(OWNER, 0xD102, p32).unwrap();
        assert_eq!(
            adopt_city_environment(&registry, 0xD102),
            EnvironmentAdoption::VanillaUnregistered
        );
        assert!(!registry.is_custom_active());
    }

    #[test]
    fn layer_variant_log_line_names_side_variant_and_source() {
        assert_eq!(
            layer_variant_log_line(8192, LayerVariant::Balanced.as_str(), "default"),
            "layer-variant side=8192 variant=balanced source=default"
        );
        assert_eq!(
            layer_variant_log_line(32768, LayerVariant::Quality.as_str(), "config"),
            "layer-variant side=32768 variant=quality source=config"
        );
    }

    /// The static control-map render-target side follows the largest declared custom city side at
    /// the configured density; a vanilla profile never raises it and an empty registry keeps the
    /// retail Vanilla `1024 px` side (`2 m/px` over `2048 m`).
    #[test]
    fn control_map_rt_side_follows_the_largest_declared_city_and_density() {
        let registry = RegionEnvironmentRegistry::new();
        let side = || {
            registry
                .active_scalars()
                .control_map_rt_side
                .load(std::sync::atomic::Ordering::Acquire)
        };
        assert_eq!(
            side(),
            1024,
            "Vanilla-only session at the retail Vanilla 2 m/px"
        );
        registry
            .register_profile(OWNER, 4096, profile(4096))
            .unwrap();
        assert_eq!(side(), 2048, "4 km city at 2 m/px");
        registry
            .register_profile(OWNER, 8192, profile(8192))
            .unwrap();
        assert_eq!(
            side(),
            4096,
            "8 km city at 2 m/px = the retail Vanilla texel density"
        );
        registry
            .register_profile("mod::vanilla", 0x1234, CityDimensionProfile::vanilla())
            .unwrap();
        assert_eq!(side(), 4096, "a vanilla profile never raises the reference");
        registry.unregister_owner_profiles(OWNER);
        assert_eq!(
            side(),
            1024,
            "unregistering the custom mod restores the Vanilla side"
        );
    }

    #[test]
    fn an_unregistered_environment_clears_a_stale_selection() {
        let registry = RegionEnvironmentRegistry::new();
        registry
            .register_profile(OWNER, 4096, profile(4096))
            .unwrap();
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
        assert!(
            !adoption.is_custom(),
            "vanilla dimensions are not a custom city"
        );
        assert_eq!(registry.active_environment_id(), Some(7));
    }

    #[test]
    fn a_fresh_city_without_saved_state_uses_the_declared_template_environment() {
        let decision = decide_city_environment(None, Some(0xE11F_2425));
        assert_eq!(
            decision,
            CityEnvironmentDecision::Adopt(CityEnvironment {
                environment: 0xE11F_2425,
                source: EnvironmentSource::TemplateDeclaration,
            })
        );
        assert_eq!(decision.reason(), "fresh-city-template-declaration");

        // The fallback activates the registered 8192 m profile even though nothing was saved.
        let registry = RegionEnvironmentRegistry::new();
        registry
            .register_profile(OWNER, 0xE11F_2425, profile(8192))
            .unwrap();
        let adoption = adopt_decided_environment(&registry, decision).unwrap();
        assert_eq!(
            adoption,
            EnvironmentAdoption::Activated(profile(8192).resolve_layer_variant().unwrap())
        );
        assert_eq!(registry.active_environment_id(), Some(0xE11F_2425));
        assert!(registry.is_custom_active());
    }

    #[test]
    fn an_unknown_template_leaves_the_vanilla_path_in_place() {
        let registry = RegionEnvironmentRegistry::new();
        // A previously selected profile must not be cleared on absent data.
        registry
            .register_profile(OWNER, 4096, profile(4096))
            .unwrap();
        registry.activate_environment(4096).unwrap();

        let decision = decide_city_environment(None, None);
        assert_eq!(decision, CityEnvironmentDecision::Unknown);
        assert_eq!(decision.reason(), "no-city-environment");
        assert_eq!(adopt_decided_environment(&registry, decision), None);
        assert_eq!(
            registry.active_environment_id(),
            Some(4096),
            "absent data is not evidence that the city is vanilla"
        );
    }

    #[test]
    fn a_saved_state_wins_when_both_sources_agree() {
        let decision = decide_city_environment(Some(0xE11F_2425), Some(0xE11F_2425));
        assert_eq!(
            decision.source(),
            Some(EnvironmentSource::SavedCityState),
            "the authoritative saved byte is reported as its own source"
        );
        assert_eq!(decision.reason(), "saved-city-state");
    }

    #[test]
    fn a_mismatched_saved_and_declared_environment_fails_closed() {
        let registry = RegionEnvironmentRegistry::new();
        registry
            .register_profile(OWNER, 0xE11F_2425, profile(8192))
            .unwrap();

        let decision = decide_city_environment(Some(0x1111_2222), Some(0xE11F_2425));
        assert_eq!(
            decision,
            CityEnvironmentDecision::Mismatch {
                saved: 0x1111_2222,
                declared: 0xE11F_2425,
            }
        );
        assert_eq!(decision.reason(), "saved-declared-environment-mismatch");
        assert_eq!(decision.environment(), None);
        assert_eq!(adopt_decided_environment(&registry, decision), None);
        assert_eq!(
            registry.active_environment_id(),
            None,
            "neither conflicting source may select a profile"
        );
    }

    #[test]
    fn city_view_space_decision_restores_the_active_city_scope() {
        let registry = RegionEnvironmentRegistry::new();
        assert!(city_view_space_decision(&registry).is_none());
        let custom = profile(4096);
        registry
            .register_profile(OWNER, 0x534D_0003, custom)
            .unwrap();
        assert!(adopt_city_environment(&registry, 0x534D_0003).is_custom());
        let (space, selected) = city_view_space_decision(&registry).expect("city scope restores");
        assert_eq!(
            space,
            crate::chunk_renderer::ChunkWorldSpace::City {
                environment: 0x534D_0003,
                side_meters: 4096,
            }
        );
        assert_eq!(
            selected,
            Some(custom.resolve_layer_variant().unwrap()),
            "a custom city restores its own profile and physics contract"
        );

        clear_city_scope(
            &registry,
            "ui-region-view",
            CityScopeSource::CityObservation,
        );
        assert!(city_view_space_decision(&registry).is_none());

        let vanilla = CityDimensionProfile::vanilla();
        registry
            .register_profile(OWNER, 0x1111_2222, vanilla)
            .unwrap();
        assert!(!adopt_city_environment(&registry, 0x1111_2222).is_custom());
        let (space, selected) = city_view_space_decision(&registry)
            .expect("a published vanilla city scope also restores");
        assert_eq!(
            space,
            crate::chunk_renderer::ChunkWorldSpace::City {
                environment: 0x1111_2222,
                side_meters: 2048,
            }
        );
        assert!(
            selected.is_none(),
            "vanilla city uses the retail physics contract"
        );
    }

    const PROFILE_ENVIRONMENT: u64 = 0x534D_0000;
    const ALIAS_ENVIRONMENT: u32 = 0x9930_5B2D;
    const CITY_SIDE_METERS: u32 = 8192;

    #[test]
    fn state_header_alias_normalizes_to_the_owning_profile_environment() {
        assert_eq!(
            city_world_environment(ALIAS_ENVIRONMENT, Some(PROFILE_ENVIRONMENT)),
            0x534D_0000,
        );
        // Bootstrap and accepted loads both have an owning profile; the City space key is the
        // profile environment in either case.
        assert_eq!(
            city_world_environment(ALIAS_ENVIRONMENT, Some(PROFILE_ENVIRONMENT)),
            city_world_environment(0x534D_0000, Some(PROFILE_ENVIRONMENT)),
        );
    }

    #[test]
    fn own_profile_vanilla_and_out_of_range_owner_keep_their_expected_environment() {
        assert_eq!(
            city_world_environment(0x534D_0000, Some(PROFILE_ENVIRONMENT)),
            0x534D_0000,
            "an own-profile state header already names the profile environment",
        );
        assert_eq!(
            city_world_environment(0x1111_2222, None),
            0x1111_2222,
            "a vanilla/unregistered state header has no owning profile and keeps its own id",
        );
        assert_eq!(
            city_world_environment(ALIAS_ENVIRONMENT, Some(u64::from(u32::MAX) + 1)),
            ALIAS_ENVIRONMENT,
            "an owning environment outside the published u32 scope keeps the state-header id",
        );
    }

    #[test]
    fn alias_then_profile_accepts_produce_equal_city_world_space() {
        let alias_accept = crate::chunk_renderer::ChunkWorldSpace::City {
            environment: city_world_environment(ALIAS_ENVIRONMENT, Some(PROFILE_ENVIRONMENT)),
            side_meters: CITY_SIDE_METERS,
        };
        let profile_accept = crate::chunk_renderer::ChunkWorldSpace::City {
            environment: city_world_environment(0x534D_0000, Some(PROFILE_ENVIRONMENT)),
            side_meters: CITY_SIDE_METERS,
        };
        assert_eq!(
            alias_accept, profile_accept,
            "alias→profile accepts in one scope must compare equal so the chunk renderer does not reset twice",
        );
    }
}
