//! Safe game-thread live terrain height & water-level probe for MCP.
//!
//! The render thread publishes a snapshot on demand: callers set a pending
//! request, `on_present_before` executes it on the render thread, and the
//! caller receives an owned [`LiveHeightProbeSnapshot`].

use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(all(windows, target_arch = "x86", not(test)))]
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};

#[cfg(all(windows, target_arch = "x86", not(test)))]
#[allow(unsafe_code)]
mod live_x86;

/// Water plane model identifier reported to MCP clients.
pub const WATER_PLANE_MODEL: &str = "per-city-scalar";

/// Decode a raw L16 height word into meters.
pub fn decode_l16_height_meters(word: u16, max_scale: f32, height_bias: f32) -> f32 {
    ((f64::from(word) / 65535.0) as f32) * max_scale + height_bias
}

/// Bilinear tap over a square height grid.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BilinearTap {
    /// Clamped corner indices in `[c00, c10, c01, c11]` order.
    ///
    /// Each tuple is `(col, row)` — i.e. `(x, y)` — so the flat grid offset is
    /// `(row * side + col) * 2` bytes for an L16 word.
    pub corners: [(usize, usize); 4],
    /// Fractional weight along X in `0.0..=1.0`.
    pub fx: f64,
    /// Fractional weight along Y in `0.0..=1.0`.
    pub fy: f64,
}

impl BilinearTap {
    /// Compute a bilinear tap for a world position, or `None` if invalid/out of bounds.
    pub fn compute(world_x: f32, world_y: f32, side: usize, flat_scale: f32) -> Option<Self> {
        if !world_x.is_finite() || !world_y.is_finite() || !flat_scale.is_finite() {
            return None;
        }
        if flat_scale <= 0.0 || !(64..=4096).contains(&side) || !side.is_power_of_two() {
            return None;
        }
        let u = (world_x / flat_scale + 1.0) * 0.5;
        let v = (world_y / flat_scale + 1.0) * 0.5;
        let side_f = side as f32;
        let tx = u * side_f - 0.5;
        let ty = v * side_f - 0.5;
        let x0 = tx.floor() as i32;
        let y0 = ty.floor() as i32;
        let x1 = x0 + 1;
        let y1 = y0 + 1;
        let max = side as i32 - 1;
        let inside = |x: i32, y: i32| x >= 0 && y >= 0 && x <= max && y <= max;
        if !inside(x0, y0) && !inside(x1, y0) && !inside(x0, y1) && !inside(x1, y1) {
            return None;
        }
        let clamp = |x: i32, y: i32| (x.clamp(0, max) as usize, y.clamp(0, max) as usize);
        let corners = [clamp(x0, y0), clamp(x1, y0), clamp(x0, y1), clamp(x1, y1)];
        let fx = (f64::from(tx) - f64::from(x0)).clamp(0.0, 1.0);
        let fy = (f64::from(ty) - f64::from(y0)).clamp(0.0, 1.0);
        Some(Self { corners, fx, fy })
    }
}

/// Bilinearly interpolate four L16 words into physics height meters.
pub fn interpolate_physics_height_meters(
    words: [u16; 4],
    fx: f64,
    fy: f64,
    max_scale: f32,
    height_bias: f32,
) -> f32 {
    let h00 = f64::from(words[0]);
    let h10 = f64::from(words[1]);
    let h01 = f64::from(words[2]);
    let h11 = f64::from(words[3]);
    let top = h00 + (h10 - h00) * fx;
    let bottom = h01 + (h11 - h01) * fx;
    let value = top + (bottom - top) * fy;
    ((value / 65535.0) as f32) * max_scale + height_bias
}

/// Physics height sample result.
#[derive(Debug, Clone, PartialEq)]
pub struct PhysicsHeightSample {
    /// Whether a physics-height sample was obtained.
    pub available: bool,
    /// Grid side length used for the sample, when available.
    pub side: Option<u32>,
    /// Interpolated physics height in meters, when available.
    pub height_meters: Option<f32>,
    /// Why the sample is unavailable.
    pub reason: Option<&'static str>,
}

/// F0 original height sample result.
#[derive(Debug, Clone, PartialEq)]
pub struct F0HeightSample {
    /// Whether an F0 height sample was obtained.
    pub available: bool,
    /// F0 height in meters, when available.
    pub height_meters: Option<f32>,
    /// Why the sample is unavailable.
    pub reason: Option<&'static str>,
}

/// Water level sample result.
#[derive(Debug, Clone, PartialEq)]
pub struct WaterLevelSample {
    /// Whether a water-level sample was obtained.
    pub available: bool,
    /// Water surface level in meters, when available.
    pub water_level_meters: Option<f32>,
    /// Whether the physics path reports the probe point underwater.
    pub is_underwater_physics: Option<bool>,
    /// Whether the F0 path reports the probe point underwater.
    pub is_underwater_f0: Option<bool>,
    /// Why the sample is unavailable.
    pub reason: Option<&'static str>,
}

/// Owned snapshot returned to MCP callers.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveHeightProbeSnapshot {
    /// Whether live height probing succeeded.
    pub available: bool,
    /// Why the snapshot is unavailable.
    pub reason: Option<&'static str>,
    /// Whether terrain is loaded for the active probe.
    pub terrain_loaded: bool,
    /// Whether the regional terrain view is active, when observed.
    pub regional_terrain_view: Option<bool>,
    /// Terrain flat scale used by the probe, when observed.
    pub flat_scale: Option<f32>,
    /// Terrain maximum scale used by the probe, when observed.
    pub max_scale: Option<f32>,
    /// Terrain height bias used by the probe, when observed.
    pub height_bias: Option<f32>,
    /// Physics height sample.
    pub physics: PhysicsHeightSample,
    /// F0 original height sample.
    pub f0_original: F0HeightSample,
    /// Water level sample.
    pub water_level: WaterLevelSample,
}

impl LiveHeightProbeSnapshot {
    /// Build an unavailable snapshot with the given reason.
    pub fn unavailable(reason: &'static str) -> Self {
        Self {
            available: false,
            reason: Some(reason),
            terrain_loaded: false,
            regional_terrain_view: None,
            flat_scale: None,
            max_scale: None,
            height_bias: None,
            physics: PhysicsHeightSample {
                available: false,
                side: None,
                height_meters: None,
                reason: Some(reason),
            },
            f0_original: F0HeightSample {
                available: false,
                height_meters: None,
                reason: Some(reason),
            },
            water_level: WaterLevelSample {
                available: false,
                water_level_meters: None,
                is_underwater_physics: None,
                is_underwater_f0: None,
                reason: Some(reason),
            },
        }
    }
}

static PROBE_PENDING: AtomicBool = AtomicBool::new(false);
static RENDERER_PRESENTED: AtomicBool = AtomicBool::new(false);

struct ProbeSlot {
    request: Option<Option<(f32, f32)>>,
    response: Option<LiveHeightProbeSnapshot>,
}

static PROBE_SLOT: Mutex<ProbeSlot> = Mutex::new(ProbeSlot {
    request: None,
    response: None,
});
static PROBE_READY: Condvar = Condvar::new();
#[cfg(all(windows, target_arch = "x86", not(test)))]
static REQUEST_SERIAL: Mutex<()> = Mutex::new(());

thread_local! {
    static ON_RENDER_THREAD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

struct RenderThreadGuard;

impl RenderThreadGuard {
    fn enter() -> Self {
        ON_RENDER_THREAD.with(|flag| flag.set(true));
        Self
    }
}

impl Drop for RenderThreadGuard {
    fn drop(&mut self) {
        ON_RENDER_THREAD.with(|flag| flag.set(false));
    }
}

/// Called on the render thread before present; executes a pending probe if any.
pub(crate) fn on_present_before() {
    RENDERER_PRESENTED.store(true, Ordering::Release);
    if !PROBE_PENDING.load(Ordering::Acquire) {
        return;
    }
    let _guard = RenderThreadGuard::enter();
    let sample = {
        let mut slot = PROBE_SLOT.lock();
        slot.request.take()
    };
    let Some(sample) = sample else {
        PROBE_PENDING.store(false, Ordering::Release);
        return;
    };
    let snapshot = execute_on_render_thread(sample);
    {
        let mut slot = PROBE_SLOT.lock();
        slot.response = Some(snapshot);
    }
    PROBE_PENDING.store(false, Ordering::Release);
    PROBE_READY.notify_all();
}

#[cfg(all(windows, target_arch = "x86", not(test)))]
fn execute_on_render_thread(sample: Option<(f32, f32)>) -> LiveHeightProbeSnapshot {
    live_x86::execute_probe(sample)
}

#[cfg(not(all(windows, target_arch = "x86", not(test))))]
fn execute_on_render_thread(_sample: Option<(f32, f32)>) -> LiveHeightProbeSnapshot {
    LiveHeightProbeSnapshot::unavailable("game-thread-probe-unavailable")
}

/// Request a live height probe snapshot from the render thread.
pub fn probe_live_height_buffers(sample: Option<(f32, f32)>) -> LiveHeightProbeSnapshot {
    #[cfg(all(windows, target_arch = "x86", not(test)))]
    {
        if ON_RENDER_THREAD.with(|flag| flag.get()) {
            return live_x86::execute_probe(sample);
        }
        if !RENDERER_PRESENTED.load(Ordering::Acquire) {
            return LiveHeightProbeSnapshot::unavailable("renderer-not-active");
        }
        let _serial = REQUEST_SERIAL.lock();
        {
            let mut slot = PROBE_SLOT.lock();
            slot.request = Some(sample);
            slot.response = None;
        }
        PROBE_PENDING.store(true, Ordering::Release);
        let mut slot = PROBE_SLOT.lock();
        let deadline = Instant::now() + Duration::from_millis(250);
        while slot.response.is_none() {
            if PROBE_READY.wait_until(&mut slot, deadline).timed_out() {
                break;
            }
        }
        if let Some(response) = slot.response.take() {
            return response;
        }
        slot.request = None;
        PROBE_PENDING.store(false, Ordering::Release);
        LiveHeightProbeSnapshot::unavailable("probe-timeout")
    }
    #[cfg(not(all(windows, target_arch = "x86", not(test))))]
    {
        let _ = sample;
        LiveHeightProbeSnapshot::unavailable("game-thread-probe-unavailable")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_l16_endpoints() {
        assert_eq!(decode_l16_height_meters(0, 100.0, -5.0), -5.0);
        assert!((decode_l16_height_meters(65535, 100.0, -5.0) - 95.0).abs() < 1e-4);
    }

    #[test]
    fn bilinear_center_and_clamp() {
        let tap = BilinearTap::compute(0.0, 0.0, 64, 1.0).unwrap();
        assert_eq!(tap.corners, [(31, 31), (32, 31), (31, 32), (32, 32)]);
        assert!((tap.fx - 0.5).abs() < 1e-6);
        assert!((tap.fy - 0.5).abs() < 1e-6);
        let edge = BilinearTap::compute(-1.0, -1.0, 64, 1.0).unwrap();
        assert_eq!(edge.corners, [(0, 0), (0, 0), (0, 0), (0, 0)]);
        assert!((edge.fx - 0.5).abs() < 1e-6);
        assert!((edge.fy - 0.5).abs() < 1e-6);
    }

    #[test]
    fn bilinear_rejects_invalid() {
        assert!(BilinearTap::compute(2.0, 0.0, 64, 1.0).is_none());
        assert!(BilinearTap::compute(f32::NAN, 0.0, 64, 1.0).is_none());
        assert!(BilinearTap::compute(0.0, 0.0, 63, 1.0).is_none());
        assert!(BilinearTap::compute(0.0, 0.0, 64, 0.0).is_none());
        assert!(BilinearTap::compute(0.0, 0.0, 64, -1.0).is_none());
    }

    #[test]
    fn interpolate_midpoint() {
        let h = interpolate_physics_height_meters([0, 65535, 0, 65535], 0.5, 0.5, 10.0, 1.0);
        assert!((h - 6.0).abs() < 1e-3);
    }

    #[test]
    fn present_idle_is_noop() {
        PROBE_PENDING.store(false, Ordering::Release);
        on_present_before();
        assert!(RENDERER_PRESENTED.load(Ordering::Acquire));
        assert!(!PROBE_PENDING.load(Ordering::Acquire));
    }
}
