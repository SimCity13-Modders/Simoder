#![forbid(unsafe_code)]

//! Pure x86 machine-code stub emitters for `10.3.6.0` mid-function detours.
//!
//! Kept `#![forbid(unsafe_code)]` and compiled on all targets under `#[cfg(test)]` so every
//! emitted opcode, `EFLAGS` save/restore, and `rel8` jump target is regression-tested on
//! both `x86_64` and `i686-pc-windows-msvc`.

use std::sync::atomic::AtomicU32;
mod control_map;
#[cfg(test)]
mod d3dx_compile_tests;
mod encoder;
mod gates;
mod shader;
mod slots;
#[cfg(test)]
mod stub_tests;
mod terrain;

#[cfg(test)]
pub(crate) use control_map::*;
pub use control_map::{
    CONTROL_MAP_CPU_TAG, CONTROL_MAP_DEPTH_TAG, CONTROL_MAP_RT_SIDE_STOLEN_LEN, CONTROL_MAP_RT_TAG,
    CONTROL_MAP_RT2_TAG, CONTROL_MAP_SIDE_TAGS, emit_control_map_rt_side_stub,
};
pub(crate) use encoder::*;
pub use encoder::{FP_PRESERVING_THUNK_LEN, emit_fp_preserving_thunk};
pub(crate) use gates::*;
pub use gates::{
    emit_ecogame_bounds_stub, emit_ecogame_grid_stub, emit_f0_shift_stub, emit_physics_face_stub,
    emit_stamp_align_stub, emit_stamp_half_stub, emit_stamp_width_stub,
};
#[cfg(test)]
pub(crate) use shader::*;
pub use shader::{
    D3DX_COMPILE_PPSHADER_SLOT, D3DX_COMPILE_STACK_BYTES, D3DX_COMPILE_THUNK_RVA,
    D3DX_COMPILE_WINDOW_LEAD, D3DX_COMPILE_WINDOW_LEN, ORIGINAL_HEIGHT_SAMPLER_STOLEN_LEN,
    SHADER_CACHE_LENGTH_READER_RVA, SHADER_CACHE_LENGTH_STACK_OFFSET,
    SHADER_CACHE_LENGTH_WINDOW_LEN, SHADER_CACHE_WINDOW_LEAD, VERTEX_CREATE_WRAPPER_RVA,
    d3dx_compile_window, emit_create_pixel_shader_stub, emit_create_vertex_shader_stub,
    emit_d3dx_compile_stub, emit_original_height_sampler_stub, shader_cache_length_window,
};
pub use slots::{
    CITY_GATE_REJECT_LOG_SLOT, CONTROL_MAP_RT_CREATED_SIDE, ECO_GAME_ENVIRONMENT_OFFSET,
    GateAddresses, GateRejectReason, INSTANCE_GATE_REJECT_LOG_SLOT, STATE_ENVIRONMENT_ADOPTER_SLOT,
    city_gate_reject_log_slot, control_map_rt_created_side_slot, instance_gate_reject_log_slot,
    state_environment_adopter_slot,
};
pub use terrain::{
    COLLISION_TERRAIN_BOUNDS_STOLEN_LEN, MAP_BOUNDS_TERRAIN_BOUNDS_PAIR_OFFSET,
    MAP_BOUNDS_TERRAIN_BOUNDS_STOLEN_LEN, MAP_BOUNDS_TERRAIN_MIP_PAIR_OFFSET,
    MAP_BOUNDS_TERRAIN_MIP_STOLEN_LEN, TERRAIN_HEIGHT_RT_SIDE_STOLEN_LEN,
    TERRAIN_REGION_GRID_SCALE_STOLEN_LEN, TERRAIN_RT_SIDE_PAIR_DELTA,
    emit_collision_terrain_bounds_stub, emit_map_bounds_terrain_bounds_stub,
    emit_map_bounds_terrain_mip_stub, emit_terrain_region_grid_scale_stub,
    emit_terrain_rt_side_stub,
};
