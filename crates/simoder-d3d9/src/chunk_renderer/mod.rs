#![forbid(unsafe_code)]

//! Unified 100% chunk-based D3D9 renderer core (`256 m × 256 m` lattice).
//!
//! Every city size — including Vanilla `2048 m` (`8×8` chunks), custom `4096 m`..`32 768 m`
//! (`16×16`..`128×128` chunks) and `RegionView` — flows through one unified [`ChunkRendererSession`]:
//!
//! - **Fixed world-space density**: `256 m` chunks keep Vanilla `2.0 m/px` (`128 px/chunk`) in the
//!   Mid Ring and optional `1.0 m/px` (`256 px/chunk`) in the Near Ring for crisp bridge/road ground
//!   decals, eliminating 4× magnification on `8 km` maps and central `2 km` clip traps forever.
//! - **Constant $O(1)$ VRAM**: fixed-budget atlases allocated once per device, with a `512×512`
//!   coarse global fallback (`s8`) smoothly blended into Render-Distance-aligned Fog.
//! - **Zero-restart space switching**: [`ChunkRendererSession::switch_space`] atomically resets
//!   residency, `PageTableImage`, and the reserved VS/PS uniform banks (`c250..=c255`, `c218..=c222`)
//!   on every `Menu ↔ RegionView ↔ City(2k) ↔ City(8k)` transition without reloading RenderScripts
//!   or recompiling shaders.
//! - **Dual addressing**: GPU Page-Table Texture on verified-free `s9` (0 retail uses across all
//!   2 376 `q0..q3` pixel shaders), with automatic toroidal window fallback (`c220`) for any shader
//!   occupying all 16 sampler slots.
//! - **Decoupled physics contract**: [`PhysicsSurfaceContract`] keeps `controlMap4Cpu` synchronized
//!   to `UpdatePhysicsMap`'s divisibility invariants independently of the visual chunk atlas.

pub mod atlas;
pub mod grid;
pub(crate) mod present_gate;
#[cfg(all(windows, not(test)))]
pub(crate) mod runtime;
pub mod session;

pub use {atlas::*, grid::*, session::*};

/// First reserved vertex-shader constant register for the unified chunk renderer (`c250..=c255`).
///
/// Verified 0 reads / 0 defs across all 4 retail `0x40212004` quality instances (`q0..q3`).
/// `c254` and `c255` preserve exact layout
/// compatibility with the B2 ground-decal and terrain/billboard lanes.
pub const VS_CHUNK_CONST_START: u32 = 250;
/// Last reserved vertex-shader constant register (inclusive).
pub const VS_CHUNK_CONST_END: u32 = 255;
/// Number of contiguous `float4` registers in the VS chunk bank (`6` registers = `24` floats).
pub const VS_CHUNK_CONST_COUNT: u32 = VS_CHUNK_CONST_END - VS_CHUNK_CONST_START + 1;

/// First reserved pixel-shader constant register for the unified chunk renderer (`c218..=c222`).
///
/// Offline audit across all 2 376 retail `ps_3_0` programs in `q0..q3` measured `highest_used_c = 35`.
/// `c223` is intentionally left untouched for the `r7` contour data-view `DEF`.
pub const PS_CHUNK_CONST_START: u32 = 218;
/// Last reserved pixel-shader constant register (inclusive; `c223` remains reserved for r7).
pub const PS_CHUNK_CONST_END: u32 = 222;
/// Number of contiguous `float4` registers in the PS chunk bank (`5` registers = `20` floats).
pub const PS_CHUNK_CONST_COUNT: u32 = PS_CHUNK_CONST_END - PS_CHUNK_CONST_START + 1;

/// Reserved `ps_3_0` sampler slot for the high-resolution Near Ring (`1.0 m/px`) decal/road atlas.
///
/// Verified `0` uses across all 2 376 retail pixel shaders in `0x40212004` `q0..q3`.
pub const PS_SAMPLER_NEAR_ATLAS: u32 = 7;

/// Reserved `ps_3_0` sampler slot for the `512×512` coarse global fallback beyond Render Distance.
///
/// Verified `0` uses across all 2 376 retail pixel shaders in `0x40212004` `q0..q3`.
pub const PS_SAMPLER_COARSE_FALLBACK: u32 = 8;

/// Reserved `ps_3_0` sampler slot for the `A8R8G8B8` `POINT` GPU Page-Table Texture.
///
/// Verified `0` uses across all 2 376 retail pixel shaders in `0x40212004` `q0..q3`.
pub const PS_SAMPLER_PAGE_TABLE: u32 = 9;

/// Side of the coarse global fallback texture (`512×512`, `1 MiB` RGBA8) covering out-of-range chunks.
pub const COARSE_FALLBACK_SIDE_PX: u32 = 512;

/// Default world extent of a retail 3D Region View (`4 × 2048 m = 8192 m`).
pub const DEFAULT_REGION_VIEW_SIDE_METERS: u32 = 8192;
