//! Verified engine-event catalog binding semantic [`EngineEventId`]s to build-specific resolution
//! profiles and payload capabilities.
//!
//! The catalog is the single source of truth that maps a semantic event ID to a fail-closed native
//! resolution profile for a known build. Unknown builds and events without a verified hook point are
//! reported as [`CatalogLookupError`] and must never fall back to a guessed address. The OpenSC5
//! TSV and research symbols that *informed* these profiles remain local research material and are
//! not part of the shipped catalog.

use serde::{Deserialize, Serialize};
use serde_with::{DeserializeFromStr, SerializeDisplay};
use strum::{Display, EnumString, IntoStaticStr, VariantArray};

use crate::engine_events::EngineEventId;

/// Build-verified retail `SimCity.exe` (`10.3.6.0`) full-file SHA-256 (lowercase hex).
///
/// Mirrors `simoder-d3d9::config::SUPPORTED_GAME_FILE_SHA256` so the catalog and the runtime
/// fingerprint share one identity. Source research: local OpenSC5 map `Win32-2017-PL`.
pub const RETAIL_SIMCITY_EXE_SHA256: &str =
    "4e5f136a7bf58a52c4b97ed9c9a615a118d4a696e13aa8caa6a0a51fd4516d35";

/// Build-verified retail `SimCity.exe` loaded `.text` section SHA-256 (lowercase hex).
pub const RETAIL_SIMCITY_TEXT_SHA256: &str =
    "d187c19201972abebcaa2fa5d8e38263d7a0b0fc3b6803d646636afb14c49d39";

/// Verified `SC::cGameAppMode::RegionLoadUpdate()` RVA on the retail build.
///
/// This update iterates over a list and may deliver an object to each entry. The list length
/// bounds that loop. A count of completed or remaining loading work has not been verified,
/// so the progress capability for this build is [`ProgressCapability::Indeterminate`].
pub const RETAIL_REGION_LOAD_UPDATE_RVA: u32 = 0x0023_2EE0;

/// Verified `RegionLoadUpdate()` entry prefix observed on the exact retail build.
pub const RETAIL_REGION_LOAD_UPDATE_PREFIX: &[u8] = &[
    0x53, 0x56, 0x57, 0x8B, 0xF1, 0x8B, 0xBE, 0x00, 0x02, 0x00, 0x00, 0x2B, 0xBE, 0xFC, 0x01, 0x00,
    0x00, 0x33, 0xDB, 0xC1, 0xFF, 0x02, 0x85, 0xFF, 0x7E, 0x2E,
];

/// Semantic names of native entry points under engine-hook qualification.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    SerializeDisplay,
    DeserializeFromStr,
    Display,
    EnumString,
)]
pub enum NativeHookTarget {
    /// Read a city save through the format dispatcher.
    #[strum(serialize = "engine.city.read-save")]
    ReadCitySave,
    /// Decode the chunked stream of a city save.
    #[strum(serialize = "engine.city.decode-stream")]
    DecodeCityStream,
}

impl NativeHookTarget {
    /// Verify the original slot and code bytes in a snapshot of the exact retail build.
    ///
    /// A match corroborates the candidate's location. It gives no proof of the argument
    /// contract, the owning thread, or the coverage of the normal city loading path.
    pub fn resolve_candidate(
        self,
        build_sha256: &str,
        module: &simoder_core::LoadedModuleView<'_>,
    ) -> Option<simoder_core::ResolvedVirtualSlot> {
        if !RETAIL_SIMCITY_EXE_SHA256.eq_ignore_ascii_case(build_sha256) {
            return None;
        }
        let (slot, rva, prefix): (u32, u32, &[u8]) = match self {
            Self::ReadCitySave => (
                0x0092_08A8,
                0x001C_F490,
                &[
                    0x56, 0x57, 0x8B, 0x7C, 0x24, 0x0C, 0x6A, 0x00, 0x8D, 0x44, 0x24, 0x10, 0x50,
                    0x57, 0x8B,
                ],
            ),
            Self::DecodeCityStream => (
                0x0092_0AD8,
                0x001F_2030,
                &[
                    0x83, 0xEC, 0x4C, 0x53, 0x56, 0x8B, 0x74, 0x24, 0x58, 0x8B, 0x06, 0x8B, 0x50,
                    0x24,
                ],
            ),
        };
        simoder_core::resolve_virtual_slot(
            module,
            slot,
            &simoder_core::ResolutionStrategy::VerifiedHint {
                rva,
                expected_prefix: prefix,
            },
        )
    }
}

/// Native thread affinity for a resolved engine hook point.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    EnumString,
    IntoStaticStr,
    VariantArray,
)]
#[strum(serialize_all = "kebab-case", ascii_case_insensitive)]
#[serde(rename_all = "kebab-case")]
pub enum EngineThread {
    /// Main game/UI thread (`EAWebKit` owns the native thread slot).
    GameThread,
    /// Render thread.
    RenderThread,
}

/// Progress measurement capability advertised by a resolved [`EngineEventProfile`].
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    EnumString,
    IntoStaticStr,
    VariantArray,
)]
#[strum(serialize_all = "kebab-case", ascii_case_insensitive)]
#[serde(rename_all = "kebab-case")]
pub enum ProgressCapability {
    /// A reliable completed/total measurement is verified on this build.
    Determinate,
    /// No reliable total exists; subscribers must render indeterminate progress.
    Indeterminate,
}

/// Verified resolution profile + payload capability for one [`EngineEventId`] on one build.
#[derive(Debug, Clone, Copy)]
pub struct EngineEventProfile {
    /// Semantic event this profile resolves.
    pub event: EngineEventId,
    /// Fail-closed native resolution strategy evaluated against the loaded module view.
    pub resolution: simoder_core::ResolutionStrategy<'static>,
    /// Verified owning-thread affinity for the hook point.
    pub thread: EngineThread,
    /// Payload schema version for this event (`>= 1`).
    pub schema_version: u32,
    /// Progress capability; `Some` only for [`EngineEventId::LoadingProgress`].
    pub progress_capability: Option<ProgressCapability>,
}

/// Verified profile set for one known game build.
#[derive(Debug, Clone, Copy)]
pub struct EngineBuildProfile {
    /// Lowercase full-file SHA-256 of the build's `SimCity.exe`.
    pub build_sha256: &'static str,
    /// Lowercase `.text` section SHA-256 (informational cross-check).
    pub text_sha256: &'static str,
    /// Events verified against this build.
    pub profiles: &'static [EngineEventProfile],
}

/// Reasons an engine-event lookup fails closed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CatalogLookupError {
    /// Build fingerprint is not in the verified catalog.
    #[error("engine-event catalog has no profile for build {0}")]
    UnknownBuild(String),
    /// Event has no verified hook point on the requested build (never guessed).
    #[error("engine event '{}' is unsupported on this build: {reason}", event.as_str())]
    UnsupportedEvent {
        /// Requested semantic event.
        event: EngineEventId,
        /// Human-readable reason recorded during reverse-engineering review.
        reason: &'static str,
    },
}

/// The verified retail `10.3.6.0` build profile.
const RETAIL_BUILD_PROFILE: EngineBuildProfile = EngineBuildProfile {
    build_sha256: RETAIL_SIMCITY_EXE_SHA256,
    text_sha256: RETAIL_SIMCITY_TEXT_SHA256,
    profiles: &[EngineEventProfile {
        event: EngineEventId::LoadingProgress,
        resolution: simoder_core::ResolutionStrategy::VerifiedHint {
            rva: RETAIL_REGION_LOAD_UPDATE_RVA,
            expected_prefix: RETAIL_REGION_LOAD_UPDATE_PREFIX,
        },
        thread: EngineThread::GameThread,
        schema_version: 1,
        // `RegionLoadUpdate` confirms activity without a verified completed/total ratio.
        progress_capability: Some(ProgressCapability::Indeterminate),
    }],
};

/// Shipping catalog: the verified retail build profiles.
static RETAIL_BUILD_PROFILES: [EngineBuildProfile; 1] = [RETAIL_BUILD_PROFILE];

/// Host-owned, build-keyed engine-event catalog.
#[derive(Debug, Clone, Copy, Default)]
pub struct EngineEventCatalog {
    builds: &'static [EngineBuildProfile],
}

impl EngineEventCatalog {
    /// Construct the shipping catalog (currently the retail `10.3.6.0` build only).
    pub fn shipped() -> Self {
        Self {
            builds: &RETAIL_BUILD_PROFILES,
        }
    }

    /// Resolve `event` for `build_sha256`, failing closed on unknown builds or unverified events.
    pub fn resolve(
        &self,
        event: EngineEventId,
        build_sha256: &str,
    ) -> Result<&'static EngineEventProfile, CatalogLookupError> {
        let build = self
            .builds
            .iter()
            .find(|b| b.build_sha256.eq_ignore_ascii_case(build_sha256))
            .ok_or_else(|| CatalogLookupError::UnknownBuild(build_sha256.to_string()))?;
        build.profiles.iter().find(|p| p.event == event).ok_or(
            CatalogLookupError::UnsupportedEvent {
                event,
                reason: match event {
                    // The cGameUI loading-screen lifecycle addresses from the local OpenSC5 map
                    // (StartLoadingScreen / EndLoadingScreen / IsLoadingFinalized) do not match the
                    // exact running build; no stage signal is verified yet.
                    EngineEventId::LoadingStage => {
                        "loading-screen lifecycle addresses unverified on this build"
                    }
                    EngineEventId::LoadingProgress => "no verified progress profile on this build",
                    EngineEventId::ResourceOverlayMounted
                    | EngineEventId::ResourceOverlayUnmounted
                    | EngineEventId::ResourceOverlayUncertain => {
                        "overlay events are observations from the verified resource bridge"
                    }
                    EngineEventId::GameLoaded
                    | EngineEventId::SimulationBeats
                    | EngineEventId::RegionUpdated => {
                        "event is an allowlisted observation from the game-to-EAWebKit bridge"
                    }
                    EngineEventId::CityReady => {
                        "city readiness is verified through the engine query bridge"
                    }
                },
            },
        )
    }

    /// Return `true` when `build_sha256` is present in the catalog.
    pub fn is_build_supported(&self, build_sha256: &str) -> bool {
        self.builds
            .iter()
            .any(|b| b.build_sha256.eq_ignore_ascii_case(build_sha256))
    }

    /// Return the verified progress capability for the loading event on a known build.
    pub fn loading_progress_capability(&self, build_sha256: &str) -> Option<ProgressCapability> {
        self.resolve(EngineEventId::LoadingProgress, build_sha256)
            .ok()
            .and_then(|p| p.progress_capability)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine_events::{LoadingProgress, LoadingStage};
    use simoder_core::{LoadedModuleView, resolve_symbol};

    #[test]
    fn retail_profile_resolves_verified_prefix_and_rejects_shifted_build() {
        let catalog = EngineEventCatalog::shipped();
        let profile = catalog
            .resolve(EngineEventId::LoadingProgress, RETAIL_SIMCITY_EXE_SHA256)
            .unwrap();
        assert_eq!(profile.thread, EngineThread::GameThread);
        assert_eq!(
            profile.progress_capability,
            Some(ProgressCapability::Indeterminate)
        );

        // Place the verified prefix at the exact RVA with 8 bytes of lead padding so the
        // VerifiedHint offset math (`rva - text_rva`) is exercised, not just a zero-offset match.
        let prefix = RETAIL_REGION_LOAD_UPDATE_PREFIX;
        let text_rva = RETAIL_REGION_LOAD_UPDATE_RVA - 8;
        let mut text = vec![0u8; 8 + prefix.len()];
        text[8..].copy_from_slice(prefix);
        let view = LoadedModuleView {
            image_base: 0x0040_0000,
            text_rva,
            text: &text,
            rdata_rva: text_rva,
            rdata: &[],
        };
        let resolved = resolve_symbol(&view, &profile.resolution).unwrap();
        assert_eq!(resolved.va, 0x0040_0000 + RETAIL_REGION_LOAD_UPDATE_RVA);
        assert_eq!(
            resolved.method,
            simoder_core::ResolutionMethod::VerifiedHint
        );

        // A shifted build (different bytes at the hint RVA) must fail closed.
        let shifted = LoadedModuleView {
            image_base: 0x0040_0000,
            text_rva,
            text: &[0x00; 32],
            rdata_rva: text_rva,
            rdata: &[],
        };
        assert!(resolve_symbol(&shifted, &profile.resolution).is_none());
    }

    #[test]
    fn unknown_build_and_unverified_event_fail_closed() {
        let catalog = EngineEventCatalog::shipped();
        assert!(!catalog.is_build_supported(
            "0000000000000000000000000000000000000000000000000000000000000000"
        ));
        assert!(matches!(
            catalog.resolve(
                EngineEventId::LoadingProgress,
                "0000000000000000000000000000000000000000000000000000000000000000"
            ),
            Err(CatalogLookupError::UnknownBuild(_))
        ));
        // LoadingStage is not verified on the retail build yet.
        assert!(matches!(
            catalog.resolve(EngineEventId::LoadingStage, RETAIL_SIMCITY_EXE_SHA256),
            Err(CatalogLookupError::UnsupportedEvent {
                event: EngineEventId::LoadingStage,
                ..
            })
        ));
    }

    #[test]
    fn progress_enums_serialize_stable() {
        assert_eq!(
            serde_json::to_value(ProgressCapability::Indeterminate).unwrap(),
            serde_json::json!("indeterminate")
        );
        assert_eq!(
            serde_json::to_value(LoadingProgress::Determinate {
                completed: 1,
                total: 4
            })
            .unwrap(),
            serde_json::json!({ "kind": "determinate", "completed": 1, "total": 4 })
        );
        assert_eq!(
            serde_json::to_value(LoadingStage::Init).unwrap(),
            serde_json::json!("init")
        );
    }
}
