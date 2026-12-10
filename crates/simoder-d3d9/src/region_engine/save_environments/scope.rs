//! Which save scope the loader reads an environment from (`MiamiCenter/Simoder#52`).
//!
//! The runtime learns the city the player entered from its own native observation: `Simoder-Base`
//! probes the game's `ActiveCityUID` and `RegionID` and reports the finalized identity as
//! [`crate::ui_patch_host::UiSyncReply::city_readiness_v1`]. The UI-side region context is a
//! fallback only, because the region panel that fills
//! [`crate::ui_patch_host::UiSyncReply::active_city_uid`] is gone by the time a city is loading.
//! [`adoption_scope`] applies that order and answers with the scope one of the
//! [`super::scan_city_environments`] / [`super::scan_region_environments`] pair reads.

/// Identity of one city, as the pair of ids that name its save directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ObservedCity {
    /// Region id the city belongs to.
    pub region_id: u32,
    /// City slot (`uid`) below that region's save directory.
    pub city_uid: u32,
}

impl ObservedCity {
    /// Build an identity, or report `None` when either id cannot name a save directory.
    ///
    /// Save directories are numbered from `1`, so a zero id is an absent identity and never a
    /// slot. Callers keep that distinction instead of treating `0` as a city the loader could read.
    pub const fn new(region_id: u32, city_uid: u32) -> Option<Self> {
        if region_id == 0 || city_uid == 0 {
            return None;
        }
        Some(Self {
            region_id,
            city_uid,
        })
    }
}

/// The saved scope whose environment the loader may adopt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveScope {
    /// Only one city's saves: `<region_id>/<city_uid>/`.
    City {
        /// Region id of the city.
        region_id: u32,
        /// City slot (`uid`) of the city.
        city_uid: u32,
    },
    /// Every saved city of one region: `<region_id>/*/`.
    Region {
        /// Region id whose cities are read.
        region_id: u32,
    },
}

/// Choose the save scope for the identity the runtime observed when it entered a city.
///
/// The order is the one the real UI flow requires:
///
/// 1. the observed city, which is the identity from the game's own `ActiveCityUID` / `RegionID`,
/// 2. the UI-reported city slot ([`crate::ui_patch_host::UiSyncReply::active_city_uid`]), a
///    fallback for bundles or frames where the observation is not available yet,
/// 3. the region-wide scan when only a region is known.
///
/// Returns `None` when no region is available at all. That answer means "no data": the caller must
/// leave the active environment untouched, because an absent city is not evidence that the city is
/// vanilla.
pub fn adoption_scope(
    observed: Option<ObservedCity>,
    reported_region_id: Option<&str>,
    reported_city_uid: Option<&str>,
) -> Option<SaveScope> {
    if let Some(city) = observed {
        return Some(SaveScope::City {
            region_id: city.region_id,
            city_uid: city.city_uid,
        });
    }
    let region_id = parse_id(reported_region_id)?;
    Some(match parse_id(reported_city_uid) {
        Some(city_uid) => SaveScope::City {
            region_id,
            city_uid,
        },
        None => SaveScope::Region { region_id },
    })
}

/// Parse a numeric game identity, treating zero and malformed text as absent.
fn parse_id(value: Option<&str>) -> Option<u32> {
    value?
        .trim()
        .parse::<u32>()
        .ok()
        .filter(|identity| *identity != 0)
}
