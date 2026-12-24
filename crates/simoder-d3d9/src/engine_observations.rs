//! Deferred observations from native engine sources.
//!
//! Producers only copy typed data into a bounded queue. Neither native engine calls
//! nor their hooks execute mod callbacks. The game thread drains observations later.

use std::collections::VecDeque;

use crate::ui_patch_host::CityReadinessObservation;
#[cfg(all(windows, not(test)))]
use crate::ui_patch_host::LoadingWorkObservation;
use parking_lot::Mutex;
#[cfg(all(windows, not(test)))]
use simoder_scripting::EngineEventId;
use simoder_scripting::EngineEventPayload;
use simoder_scripting::engine_events::ReadyCity;
#[cfg(all(windows, not(test)))]
use std::sync::atomic::{AtomicU8, Ordering};

/// Maximum observations retained between game thread turns.
const CAPACITY: usize = 64;

#[derive(Default)]
struct Pending {
    events: VecDeque<EngineEventPayload>,
    dropped: usize,
}

impl Pending {
    /// Coalesce adjacent progress samples and count the observations evicted under load.
    fn push(&mut self, payload: EngineEventPayload) {
        if matches!(payload, EngineEventPayload::LoadingProgress { .. })
            && let Some(last @ EngineEventPayload::LoadingProgress { .. }) = self.events.back_mut()
        {
            *last = payload;
            return;
        }
        if self.events.len() == CAPACITY {
            self.events.pop_front();
            self.dropped = self.dropped.saturating_add(1);
        }
        self.events.push_back(payload);
    }
}

static PENDING: Mutex<Pending> = Mutex::new(Pending {
    events: VecDeque::new(),
    dropped: 0,
});

#[cfg(all(windows, not(test)))]
static UI_BRIDGE_EVENTS_V1: AtomicU8 = AtomicU8::new(0);

/// Availability bit for the phase observation included in compatible UI bundles.
#[cfg(all(windows, not(test)))]
const UI_STAGE: u8 = 8;

/// Availability bit for the city readiness packet.
#[cfg(all(windows, not(test)))]
const UI_CITY_READY: u8 = 16;

/// Availability bit for launcher stage work counts.
#[cfg(all(windows, not(test)))]
const UI_LOADING_WORK: u8 = 32;

#[cfg(all(windows, not(test)))]
static LAST_LOADING_STATUS: Mutex<Option<LoadingStatus>> = Mutex::new(None);

/// A checked stage and any measurement that still belongs to it.
#[cfg(all(windows, not(test)))]
#[derive(Clone, Copy, PartialEq, Eq)]
struct LoadingStatus {
    stage: simoder_scripting::LoadingStage,
    work: Option<LoadingWorkObservation>,
}

/// Publish status changes and explicitly invalidate a measurement when its source is lost.
#[cfg(all(windows, not(test)))]
pub(crate) fn observe_loading_status(
    stage: Option<simoder_scripting::LoadingStage>,
    work: Option<LoadingWorkObservation>,
) {
    use simoder_scripting::{LoadingProgress, LoadingStage};
    let status = stage.map(|stage| {
        let stage = if stage == LoadingStage::Complete {
            LoadingStage::Waiting
        } else {
            stage
        };
        let work = work.filter(|work| work.stage == stage && work.is_valid());
        LoadingStatus { stage, work }
    });
    let previous = {
        let mut last = LAST_LOADING_STATUS.lock();
        if *last == status {
            return;
        }
        std::mem::replace(&mut *last, status)
    };
    if let Some(status) = status {
        let mut queue = PENDING.lock();
        if previous.is_none_or(|old| old.stage != status.stage) {
            queue.push(EngineEventPayload::loading_stage(status.stage));
        }
        let progress = status.work.map_or(LoadingProgress::Indeterminate, |work| {
            LoadingProgress::Determinate {
                completed: u64::from(work.completed),
                total: u64::from(work.total),
            }
        });
        queue.push(EngineEventPayload::loading_progress(progress));
    }
}

/// Track the last confirmed city independently of temporary view or query failures.
#[derive(Default)]
struct CityReadiness {
    last_ready: Option<ReadyCity>,
}

impl CityReadiness {
    /// Return a city only on the first confirmed ready sample after a meaningful change.
    fn observe(&mut self, observation: CityReadinessObservation) -> Option<ReadyCity> {
        match observation {
            CityReadinessObservation::NotReady => self.last_ready = None,
            CityReadinessObservation::Ready { city } if self.last_ready != Some(city) => {
                self.last_ready = Some(city);
                return Some(city);
            }
            CityReadinessObservation::Ready { .. } | CityReadinessObservation::Unknown => {}
        }
        None
    }
}

#[cfg(all(windows, not(test)))]
static CITY_READINESS: Mutex<CityReadiness> = Mutex::new(CityReadiness { last_ready: None });

/// Publish city readiness, and complete the loading stage using the same evidence.
#[cfg(all(windows, not(test)))]
pub(crate) fn observe_city(observation: CityReadinessObservation) {
    let city = CITY_READINESS.lock().observe(observation);
    if let Some(city) = city {
        let mut pending = PENDING.lock();
        pending.push(EngineEventPayload::CityReady { city });
        pending.push(EngineEventPayload::loading_stage(
            simoder_scripting::LoadingStage::Complete,
        ));
    }
}

/// Return the latest native `city_readiness_v1` identity `(regionId, cityId, cityUid)`, if a city
/// is currently finalized and ready.
///
/// The box/city id (`activeBoxId`, the city's position in its region) is part of the native
/// observation; it is not derived from the UI region/city strings. The UI-reported
/// `active_region_id`/`active_city_uid` strings can be empty for a loaded city (the Base UI drops
/// its region context outside the main menu), so exit authorization reads the native observation
/// first. `None` before any ready city or after `NotReady`.
#[cfg(all(windows, not(test)))]
pub(crate) fn observed_city_identity() -> Option<(u32, u32, u32)> {
    CITY_READINESS.lock().last_ready.map(|city| {
        (
            city.region_id.get(),
            city.city_id.get(),
            city.city_uid.get(),
        )
    })
}

/// Wire tokens present in compatible Base bundles and their availability bits.
#[cfg(all(windows, not(test)))]
const UI_EVENTS: &[(EngineEventId, &str, u8)] = &[
    (EngineEventId::GameLoaded, "\"game-loaded\"", 1),
    (EngineEventId::SimulationBeats, "\"simulation-beats\"", 2),
    (EngineEventId::RegionUpdated, "\"region-updated\"", 4),
];

/// Record whether the accepted Base bundle can send the typed engine observation packet.
#[cfg(all(windows, not(test)))]
pub(crate) fn set_ui_bundle(applicator: &str) {
    let mut bits = 0;
    if crate::ui_patch_host::applicator_body(applicator).is_some() {
        bits |= UI_STAGE;
        if applicator.contains("cityReadinessV1") {
            bits |= UI_CITY_READY;
        }
        if applicator.contains("loadingWorkV1") {
            bits |= UI_LOADING_WORK;
        }
        if applicator.contains("engineEventsV1") {
            bits = UI_EVENTS
                .iter()
                .filter(|(_, token, _)| applicator.contains(token))
                .fold(bits, |bits, (_, _, event_bit)| bits | event_bit);
        }
    }
    UI_BRIDGE_EVENTS_V1.store(bits, Ordering::Release);
}

/// Report the native sources available through the running host's dispatcher.
#[cfg(all(windows, not(test)))]
pub(crate) fn supports_event(event: EngineEventId) -> bool {
    if !crate::eawebkit_bridge::is_eawebkit_bridge_ready() {
        return false;
    }
    match event {
        EngineEventId::LoadingStage => {
            (UI_BRIDGE_EVENTS_V1.load(Ordering::Acquire) & UI_STAGE) != 0
        }
        EngineEventId::CityReady => {
            (UI_BRIDGE_EVENTS_V1.load(Ordering::Acquire) & UI_CITY_READY) != 0
        }
        EngineEventId::LoadingProgress => {
            (UI_BRIDGE_EVENTS_V1.load(Ordering::Acquire) & UI_LOADING_WORK) != 0
        }
        EngineEventId::ResourceOverlayMounted
        | EngineEventId::ResourceOverlayUnmounted
        | EngineEventId::ResourceOverlayUncertain => {
            crate::resource_bridge::is_resource_bridge_ready()
        }
        EngineEventId::GameLoaded
        | EngineEventId::SimulationBeats
        | EngineEventId::RegionUpdated => {
            let bits = UI_BRIDGE_EVENTS_V1.load(Ordering::Acquire);
            UI_EVENTS
                .iter()
                .any(|(id, _, event_bit)| *id == event && (bits & event_bit) != 0)
        }
    }
}

/// Queue one native observation without entering a VM or a scheduler.
pub(crate) fn push(payload: EngineEventPayload) {
    PENDING.lock().push(payload);
}

/// Take all pending observations and the number evicted since the previous drain.
pub(crate) fn take() -> (VecDeque<EngineEventPayload>, usize) {
    let batch = std::mem::take(&mut *PENDING.lock());
    (batch.events, batch.dropped)
}

#[cfg(test)]
mod tests {
    use super::*;
    use simoder_scripting::LoadingProgress;

    #[test]
    fn city_ready_deduplicates_views_and_rearms_after_confirmed_departure() {
        let mut state = CityReadiness::default();
        let city = |region_id| ReadyCity {
            city_id: 34.try_into().unwrap(),
            city_uid: 1026.try_into().unwrap(),
            region_id: std::num::NonZeroU32::new(region_id).unwrap(),
        };
        let ready = |region_id| CityReadinessObservation::Ready {
            city: city(region_id),
        };
        assert_eq!(state.observe(ready(6)), Some(city(6)));
        assert_eq!(state.observe(CityReadinessObservation::Unknown), None);
        assert_eq!(state.observe(ready(6)), None);
        assert_eq!(state.observe(ready(7)), Some(city(7)));
        assert_eq!(state.observe(CityReadinessObservation::NotReady), None);
        assert_eq!(state.observe(ready(7)), Some(city(7)));
    }

    #[test]
    fn resource_transitions_keep_their_order_between_progress_samples() {
        let mut pending = Pending::default();
        let sample = EngineEventPayload::loading_progress(LoadingProgress::Indeterminate);
        pending.push(sample);
        pending.push(sample);
        pending.push(EngineEventPayload::ResourceOverlayUnmounted);
        pending.push(EngineEventPayload::ResourceOverlayMounted);
        pending.push(sample);
        assert_eq!(
            pending.events,
            [
                sample,
                EngineEventPayload::ResourceOverlayUnmounted,
                EngineEventPayload::ResourceOverlayMounted,
                sample,
            ]
        );
        assert_eq!(pending.dropped, 0);
    }

    #[test]
    fn queue_reports_evicted_observations() {
        let mut pending = Pending::default();
        pending.push(EngineEventPayload::ResourceOverlayUnmounted);
        for _ in 0..CAPACITY {
            pending.push(EngineEventPayload::ResourceOverlayMounted);
        }
        assert_eq!(pending.events.len(), CAPACITY);
        assert_eq!(
            pending.events.front(),
            Some(&EngineEventPayload::ResourceOverlayMounted)
        );
        assert_eq!(pending.dropped, 1);
    }
}
