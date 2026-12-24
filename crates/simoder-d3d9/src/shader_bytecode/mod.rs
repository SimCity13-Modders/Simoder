#![forbid(unsafe_code)]
// The native `CreateVertexShaderCache` seam that consumes the rewrite items is compiled only for
// the x86 release target; the host test target compiles the shared parser without that installer,
// so its seam-only items (and the re-exports below) are intentionally unused there.
#![cfg_attr(
    not(all(windows, target_arch = "x86", not(test))),
    allow(dead_code, unused_imports)
)]

//! Shared D3D9 shader-model 3.0 bytecode analysis for the region lane.
//!
//! One implementation serves the two shader-read lanes:
//!
//! - the in-memory compiled pixel-cache transform
//!   ([`crate::resource_bridge::surface_shader_cache`]) rewrites the mounted
//!   `0x40212004` payload in place, so it is **length-preserving** and can only retarget a spare
//!   program-local `DEF` component **of the anchored instruction's own constant register**;
//! - the `CreateVertexShaderCache` native seam ([`crate::region_engine::hooks`]) owns the bytecode
//!   buffer it hands to D3D9, so for the revisions without such a spare it inserts the `def` those
//!   revisions need.
//!
//! # The anchored instruction
//!
//! The compiled terrain revisions (the `heightMapUV`-marked `vs_3_0` programs) fold the source
//! literal `1.0 / 2048.0` into a single `DEF` that the page-local `gridUV` / `heightMapUV` /
//! `heightMapUVPS` muls also read 4–26 times, and use it for
//! `controlMapUV = worldPosition.xy / 2048.0 + 0.5`:
//!
//! ```text
//! mad oT#.zw, rWorld.xyxy, cInv.<c>, cHalf.<c+1>
//! ```
//!
//! The destination is a `vs_3_0` output register with the `.zw` write mask, the first source is the
//! world-position temp (`x,y,x,y` swizzle), and the two constant sources select the shared
//! `1 / 2048` component and its `0.5` offset from the same constant register. Rewriting that shared
//! `DEF` would scale every page-local UV, which is the documented ¼-scale height/terrain banding;
//! only this one instruction's multiplier is retargeted, either at a spare component of that same
//! register or at a newly inserted `def` that carries both the scale and the offset.
//!
//! The compiled ground/lot revisions write the same retail world→UV pair into a `TEXCOORD.xy`
//! output (`mad oT#.xy, <world>.xyxy, cInv, cHalf`) and are retargeted at the second reserved
//! register [`SPARE_GROUND_UNIFORM_REGISTER`] (`c254`), which the host fills in the same
//! `SetVertexShaderConstantF` call as the terrain/billboard register `c255`. The runtime-authored
//! grass billboard (`oT#.xy`) and the compiled `.xyzw` billboard keep their own components of
//! `c255`. Compiled height-map lookups (lot/bridge height matching, grass slices and the
//! grass-mask blur) use a temporary-destination `mad r#.xyzw, <world>, cInv.xxyy, cHalf.zzyy` and
//! are retargeted to `c255.x/.y`; the grass-mask blur's companion `mul` moves to the `1.0`
//! component of the same program-local `DEF`.
//!
//! # `vs_3_0` legality
//!
//! `CreateVertexShader` rejects an instruction that reads two different constant registers
//! (`D3DERR_INVALIDCALL`; D3DX assembler error `X5752`) and rejects a `def`/`dcl` that follows an
//! executable instruction (`X5731`). [`vs30_legality_error`] encodes those rules so a rewrite is
//! never published unless the whole stream is legal; the seam forwards the retail program on any
//! reported reason.
//!
//! The parser fails closed on any malformed token stream: the seam receives a declared program
//! length from the shader-cache loader, so an `END` token that does not terminate the declared
//! bytes, an instruction whose operand length leaves the buffer, or a truncated comment block
//! forwards the retail bytecode instead of a guessed rewrite.

mod ps30;
mod vs30;

#[cfg(test)]
mod tests;

/// Resolve the retail compiled-shader corpus directory for the opt-in byte-pin tests.
///
/// The corpus is retail game data and is never committed. Tests that need it read
/// `SIMODER_SHADER_CORPUS_DIR`; when the variable is unset they print an explicit
/// `SKIP:` note and return instead of silently passing as if the corpus had been
/// verified. When the variable is set but the directory is missing, the test fails.
#[cfg(test)]
pub(crate) fn retail_shader_corpus_dir(test: &str) -> Option<std::path::PathBuf> {
    let Some(value) = std::env::var_os("SIMODER_SHADER_CORPUS_DIR") else {
        eprintln!(
            "SKIP {test}: set SIMODER_SHADER_CORPUS_DIR to the extracted retail shader surface cache directory"
        );
        return None;
    };
    let dir = std::path::PathBuf::from(value);
    assert!(
        dir.is_dir(),
        "SIMODER_SHADER_CORPUS_DIR is not a directory: {}",
        dir.display()
    );
    Some(dir)
}

pub(crate) use ps30::{
    PS_3_0_VERSION_TOKEN, bytes_to_dwords, dwords_to_bytes, ps30_legality_error,
    retarget_ps30_for_chunk_renderer, retarget_vs30_for_chunk_renderer,
};

pub(crate) use vs30::{
    BillboardRewrite, HEIGHT_MAP_UV_MARKER, INV_2048_BITS, RewriteMechanism,
    SPARE_GROUND_UNIFORM_REGISTER, SPARE_UNIFORM_REGISTER, SpareUniformPatch,
    TerrainControlMapRewrite, VS_3_0_PROGRAM_HEADER, VS_3_0_VERSION_TOKEN,
    billboard_multiplier_is_uniform, comment_chain_end, control_map_mads, ground_uv_anchors,
    ground_uv_mads, ground_uv_retargeted, instructions_from, patch_control_map_to_spare_uniform,
    patch_ground_uv_to_spare_uniform, rewrite_grass_billboard_uv, rewrite_terrain_control_map_uv,
    spare_uniform_retargeted, vs30_legality_error,
};
// Test-only re-exports: the host tests pin the reserved register's components, while the x86
// release build only reads [`SPARE_UNIFORM_REGISTER`] (the uploader never names a component).
#[cfg(test)]
pub(crate) use vs30::{
    Instruction, SPARE_GROUND_HALF_COMPONENT, SPARE_GROUND_SCALE_COMPONENT,
    SPARE_UNIFORM_BILLBOARD_HALF_COMPONENT, SPARE_UNIFORM_BILLBOARD_SCALE_COMPONENT,
    SPARE_UNIFORM_HALF_COMPONENT, SPARE_UNIFORM_SCALE_COMPONENT,
};
