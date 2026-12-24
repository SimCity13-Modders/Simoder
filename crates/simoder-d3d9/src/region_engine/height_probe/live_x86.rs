//! Retail x86 live memory probe for CPU physics height, F0 original height, and water level.

use std::ffi::c_void;
use std::sync::OnceLock;

use super::{
    BilinearTap, F0HeightSample, LiveHeightProbeSnapshot, PhysicsHeightSample, WaterLevelSample,
    interpolate_physics_height_meters,
};
use crate::win32_hook_util::{main_module_base, read_struct};

const IMAGE_PREFIXES: &[(u32, &[u8])] = &[
    (0x0023_82A0, &[0xA1, 0xF0, 0x13, 0xFE, 0x00, 0xC3]),
    (0x0023_82B0, &[0xA1, 0xF4, 0x13, 0xFE, 0x00, 0xC3]),
    (
        0x007E_F320,
        &[
            0x83, 0xC1, 0x48, 0xE8, 0xA8, 0xD8, 0xFF, 0xFF, 0x85, 0xC0, 0x75, 0x0F,
        ],
    ),
    (
        0x007E_FDD0,
        &[
            0x64, 0xA1, 0x00, 0x00, 0x00, 0x00, 0x6A, 0xFF, 0x68, 0xA8, 0x21, 0xC5, 0x00,
        ],
    ),
    (
        0x0024_0450,
        &[
            0x51, 0x80, 0xB9, 0x90, 0x79, 0x02, 0x00, 0x00, 0x74, 0x12, 0xF3, 0x0F, 0x10, 0x81,
            0xC4, 0x52,
        ],
    ),
    (
        0x007F_A6FC,
        &[
            0xF3, 0x0F, 0x10, 0x05, 0xD4, 0x50, 0xDA, 0x00, 0x83, 0xC4, 0x18,
        ],
    ),
];

static IMAGE_MATCH: OnceLock<bool> = OnceLock::new();

fn image_matches(base: u32) -> bool {
    *IMAGE_MATCH.get_or_init(|| {
        IMAGE_PREFIXES.iter().all(|(rva, expected)| {
            let start = base.wrapping_add(*rva) as usize;
            expected
                .iter()
                .enumerate()
                .all(|(i, &byte)| read_struct::<u8>(start.wrapping_add(i)) == Some(byte))
        })
    })
}

fn probe_physics(
    base: u32,
    terrain_gfx: u32,
    sample: Option<(f32, f32)>,
    flat_scale: Option<f32>,
    max_scale: Option<f32>,
    height_bias: Option<f32>,
) -> PhysicsHeightSample {
    let unavailable = |reason: &'static str| PhysicsHeightSample {
        available: false,
        side: None,
        height_meters: None,
        reason: Some(reason),
    };

    let maps_list = terrain_gfx.wrapping_add(0x48);
    let (Some(begin), Some(end)) = (
        read_struct::<u32>(maps_list.wrapping_add(0x20) as usize),
        read_struct::<u32>(maps_list.wrapping_add(0x24) as usize),
    ) else {
        return unavailable("maps-list-unavailable");
    };
    if begin == 0 || end <= begin {
        return unavailable("maps-list-empty");
    }
    let span = end - begin;
    if span % 4 != 0 || span / 4 > 64 {
        return unavailable("maps-list-invalid");
    }

    let layer_vtable = base.wrapping_add(0x009A_47AC);
    let map_set_vtable = base.wrapping_add(0x009A_49E0);
    let raster_vtable = base.wrapping_add(0x009A_48CC);

    let mut layer = 0u32;
    for i in 0..(span / 4) {
        let entry = begin.wrapping_add(i * 4);
        let Some(candidate) = read_struct::<u32>(entry as usize) else {
            continue;
        };
        if candidate == 0 {
            continue;
        }
        if read_struct::<u32>(candidate as usize) != Some(layer_vtable) {
            continue;
        }
        if read_struct::<u8>(candidate.wrapping_add(0x40) as usize).unwrap_or(0) == 0 {
            continue;
        }
        layer = candidate;
        break;
    }
    if layer == 0 {
        return unavailable("physics-layer-unavailable");
    }

    let Some(map_set) = read_struct::<u32>(layer.wrapping_add(0x44) as usize) else {
        return unavailable("map-set-unavailable");
    };
    if map_set == 0 || read_struct::<u32>(map_set as usize) != Some(map_set_vtable) {
        return unavailable("map-set-unavailable");
    }

    let Some(raster) = read_struct::<u32>(map_set.wrapping_add(0x14) as usize) else {
        return unavailable("raster-unavailable");
    };
    if raster == 0 || read_struct::<u32>(raster as usize) != Some(raster_vtable) {
        return unavailable("raster-unavailable");
    }

    let Some(side) = read_struct::<i32>(raster.wrapping_add(0x0C) as usize) else {
        return unavailable("raster-side-unavailable");
    };
    if !(64..=4096).contains(&side) || !(side as u32).is_power_of_two() {
        return unavailable("raster-side-invalid");
    }
    let side_u32 = side as u32;

    let (Some(data_begin), Some(data_end)) = (
        read_struct::<u32>(raster.wrapping_add(0x14) as usize),
        read_struct::<u32>(raster.wrapping_add(0x18) as usize),
    ) else {
        return unavailable("raster-data-unavailable");
    };
    let required = side_u32.saturating_mul(side_u32).saturating_mul(2);
    if data_begin == 0 || data_end < data_begin || (data_end - data_begin) < required {
        return unavailable("raster-data-invalid");
    }

    let Some((x, y)) = sample else {
        return PhysicsHeightSample {
            available: true,
            side: Some(side_u32),
            height_meters: None,
            reason: None,
        };
    };

    let (Some(flat_scale), Some(max_scale), Some(height_bias)) =
        (flat_scale, max_scale, height_bias)
    else {
        return PhysicsHeightSample {
            available: false,
            side: Some(side_u32),
            height_meters: None,
            reason: Some("scale-unavailable"),
        };
    };

    let Some(tap) = BilinearTap::compute(x, y, side as usize, flat_scale) else {
        return PhysicsHeightSample {
            available: false,
            side: Some(side_u32),
            height_meters: None,
            reason: Some("out-of-bounds"),
        };
    };

    let read_corner = |(col, row): (usize, usize)| -> Option<u16> {
        let offset = (row * side as usize + col) * 2;
        read_struct::<u16>(data_begin.wrapping_add(offset as u32) as usize)
    };
    let (Some(w00), Some(w10), Some(w01), Some(w11)) = (
        read_corner(tap.corners[0]),
        read_corner(tap.corners[1]),
        read_corner(tap.corners[2]),
        read_corner(tap.corners[3]),
    ) else {
        return PhysicsHeightSample {
            available: false,
            side: Some(side_u32),
            height_meters: None,
            reason: Some("raster-read-failed"),
        };
    };

    let height = interpolate_physics_height_meters(
        [w00, w10, w01, w11],
        tap.fx,
        tap.fy,
        max_scale,
        height_bias,
    );
    PhysicsHeightSample {
        available: true,
        side: Some(side_u32),
        height_meters: Some(height),
        reason: None,
    }
}

fn probe_f0(
    base: u32,
    terrain_gfx: u32,
    sample: Option<(f32, f32)>,
    m_regional: Option<bool>,
    flat_scale: Option<f32>,
) -> F0HeightSample {
    let unavailable = |reason: &'static str| F0HeightSample {
        available: false,
        height_meters: None,
        reason: Some(reason),
    };

    let Some((x, y)) = sample else {
        return unavailable("no-sample-coordinates");
    };
    if m_regional != Some(false) {
        return unavailable("regional-terrain-view");
    }
    let Some(flat_scale) = flat_scale else {
        return unavailable("scale-unavailable");
    };
    if !x.is_finite() || !y.is_finite() || x.abs() > flat_scale || y.abs() > flat_scale {
        return unavailable("out-of-bounds");
    }
    let tile_ok =
        read_struct::<i32>(terrain_gfx.wrapping_add(0x27988) as usize).is_some_and(|v| v >= 0);
    let tile_ptr =
        read_struct::<u32>(terrain_gfx.wrapping_add(0x25218) as usize).is_some_and(|v| v != 0);
    if !tile_ok || !tile_ptr {
        return unavailable("f0-tile-unavailable");
    }

    let point_sample: unsafe extern "thiscall" fn(*mut c_void, *const [f32; 3], *mut f32) -> u8 =
        // SAFETY: `base` is the verified loaded module base for this build and `0x007E_FDD0` is the validated `point_sample` offset; the `thiscall` signature matches the call below.
        unsafe { std::mem::transmute(base.wrapping_add(0x007E_FDD0) as usize) };
    let pos = [x, y, 0.0f32];
    let mut out = 0.0f32;
    // SAFETY: `terrain_gfx` is the live terrain object and `pos`/`out` are valid stack locals.
    let ok = unsafe { point_sample(terrain_gfx as *mut c_void, &pos, &mut out) };
    if ok != 0 && out.is_finite() {
        F0HeightSample {
            available: true,
            height_meters: Some(out),
            reason: None,
        }
    } else {
        unavailable("f0-sample-failed")
    }
}

pub(super) fn execute_probe(sample: Option<(f32, f32)>) -> LiveHeightProbeSnapshot {
    let Some(base) = main_module_base() else {
        return LiveHeightProbeSnapshot::unavailable("no-main-module");
    };
    if !image_matches(base) {
        return LiveHeightProbeSnapshot::unavailable("image-mismatch");
    }

    let gfx_game = read_struct::<u32>(base.wrapping_add(0x00BE_13F0) as usize).unwrap_or(0);
    let terrain_sys = read_struct::<u32>(base.wrapping_add(0x00BE_13F4) as usize).unwrap_or(0);
    if gfx_game == 0 || terrain_sys == 0 {
        return LiveHeightProbeSnapshot::unavailable("singleton-unavailable");
    }
    let terrain_gfx = read_struct::<u32>(terrain_sys.wrapping_add(0x18) as usize).unwrap_or(0);
    if terrain_gfx == 0 {
        return LiveHeightProbeSnapshot::unavailable("terrain-gfx-unavailable");
    }

    let m_loaded = read_struct::<u8>(terrain_gfx.wrapping_add(0x27990) as usize).unwrap_or(0) != 0;
    let m_regional = read_struct::<u8>(terrain_gfx.wrapping_add(0x27995) as usize).map(|v| v != 0);
    let flat_scale = read_struct::<f32>(base.wrapping_add(0x00C3_E87C) as usize)
        .filter(|v| v.is_finite() && *v > 0.0);
    let max_scale = read_struct::<f32>(base.wrapping_add(0x00C3_E884) as usize)
        .filter(|v| v.is_finite() && *v > 0.0);
    let height_bias =
        read_struct::<f32>(base.wrapping_add(0x00C3_E888) as usize).filter(|v| v.is_finite());

    if !m_loaded {
        return LiveHeightProbeSnapshot {
            available: false,
            terrain_loaded: false,
            regional_terrain_view: m_regional,
            flat_scale,
            max_scale,
            height_bias,
            physics: PhysicsHeightSample {
                available: false,
                side: None,
                height_meters: None,
                reason: Some("terrain-not-loaded"),
            },
            f0_original: F0HeightSample {
                available: false,
                height_meters: None,
                reason: Some("terrain-not-loaded"),
            },
            water_level: WaterLevelSample {
                available: false,
                water_level_meters: None,
                is_underwater_physics: None,
                is_underwater_f0: None,
                reason: Some("terrain-not-loaded"),
            },
            reason: Some("terrain-not-loaded"),
        };
    }

    let water_level_meters =
        read_struct::<f32>(terrain_gfx.wrapping_add(0x252C4) as usize).filter(|v| v.is_finite());

    let physics = probe_physics(
        base,
        terrain_gfx,
        sample,
        flat_scale,
        max_scale,
        height_bias,
    );
    let f0_original = probe_f0(base, terrain_gfx, sample, m_regional, flat_scale);

    let is_underwater_physics = match (physics.height_meters, water_level_meters) {
        (Some(h), Some(w)) => Some(h < w),
        _ => None,
    };
    let is_underwater_f0 = match (f0_original.height_meters, water_level_meters) {
        (Some(h), Some(w)) => Some(h < w),
        _ => None,
    };

    let water_level = match water_level_meters {
        Some(level) => WaterLevelSample {
            available: true,
            water_level_meters: Some(level),
            is_underwater_physics,
            is_underwater_f0,
            reason: None,
        },
        None => WaterLevelSample {
            available: false,
            water_level_meters: None,
            is_underwater_physics,
            is_underwater_f0,
            reason: Some("water-level-unavailable"),
        },
    };

    let available = physics.available || f0_original.available || water_level.available;
    LiveHeightProbeSnapshot {
        available,
        terrain_loaded: true,
        regional_terrain_view: m_regional,
        flat_scale,
        max_scale,
        height_bias,
        physics,
        f0_original,
        water_level,
        reason: if available {
            None
        } else {
            Some("probe-unavailable")
        },
    }
}
