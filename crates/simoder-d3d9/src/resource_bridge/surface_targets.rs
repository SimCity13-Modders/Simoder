#![forbid(unsafe_code)]

//! Digest-pinned binary lane for the compiled `0x0469A3F7` surface resources.
//!
//! Retail expanded cities (`4096 m`, `8192 m`) need the **compiled** runtime RenderScript
//! (`0x40212005`), authored RenderScript (`0x40212015`), and the compiled D3D9 pixel-shader cache
//! (`0x40212004`) rewritten, not only the UTF-8 `0x40212002`/`0x40212012` source text that
//! [`crate::resource_bridge`] already patches. Leaving them stock keeps `controlMap*` at
//! `1024²` (or `512²`), so `UpdatePhysicsMap` (`0x00BEC1B0`) divides `controlMap / physicsFace`
//! to stride `1` instead of the retail stride `2` and road footprints stair-step every `16 m`.
//!
//! # Contract
//!
//! A Schema 3 `simoder.raw-resources` mod may deliver a **retail** compiled payload for one of
//! the twelve [`SURFACE_RESOURCE_ENTRIES`]. The lane only accepts a payload whose SHA-256 is in
//! that entry's pinned digest set (the retail revisions upstream verified), transforms it in
//! memory for the active [`CityDimensionProfile`], and hands the bytes back to the existing
//! in-memory DBPF build. Unknown game builds therefore fail closed instead of shipping a partially
//! patched surface.
//!
//! The mod always ships the **decompressed retail** bytes, never the transformed ones: the
//! substitution is profile-dependent (`1 / city_meters`, `city_meters / 2`, the render-target
//! sides) and happens at mount for whichever custom profile is active, so a pre-patched payload
//! cannot satisfy the digest pin and is rejected. [`SurfaceLaneReport`] records what the lane did
//! with every declared compiled payload so the mount can report it instead of only a resource
//! count.
//!
//! The pixel-cache group (`0x40212004`) is transformed by two passes: the control-map / lot-UV /
//! terrain-vertex-control-map pass in [`super::surface_shader_cache::patch_surface_shader_library`], then the r7 far-LOD terrain
//! programs in [`super::surface_terrain_lod::patch_terrain_lod_programs`] (the region stamp height shader plus the four
//! contour data-view programs; see the `surface_terrain_lod` module for the payload provenance). The
//! gateway selects [`super::surface_terrain_lod::ContourUvMode::RegionUvScaled`] when the mount
//! pass actually retargeted the terrain `REGION_UV` vertex programs and
//! [`super::surface_terrain_lod::ContourUvMode::RetailVertexUv`] when that upload was skipped, so
//! the contour UV projection always matches the vertex UV on the device. A payload that already
//! carries the r7 programs (either contour UV mode) is detected and rejected instead of being
//! transformed twice, so the lane stays the single owner of the conversion.
//!
//! Without an active custom profile nothing here runs: the vanilla `2048 m` mount stays
//! byte-identical to the declared payloads.
//!
//! # Provenance
//!
//! The data tables and the transform order are ported from `Simoder-OpenSCP`
//! (`crates/sc-map/src/runtime_targets.rs`, merged at local commit `ee140d46`), whose evidence is
//! recorded in `docs/re/map-runtime-contract-20261203.md`,
//! `docs/re/map-road-crash-and-controlmap-rg-wrap-20261202.md` (`UpdatePhysicsMap` stride and the
//! `A8R8G8B8` R/G coarse-byte wrap), and
//! `docs/re/map-engine-audit-v2-integration-20261129.md` (RenderScript record offsets and the
//! `0x40212004` pixel-cache size/digest). The target sizes are taken from
//! [`CityDimensionProfile::layer_resolutions`] instead of upstream's hard-coded `eco = city / 16`,
//! `control = 2048`, `grass = 1024` and `roadbed = 2048`, so every layer of the compiled family is
//! sized by the one documented policy and the lane covers every dimension
//! [`CityDimensionProfile`] accepts. `combinedEcoMapRT` carries the **decal / ground-detail**
//! family and is set
//! [`crate::region_engine::LayerResolutions::eco_rt_side`] (derived from the city side and the
//! per-city [`crate::region_engine::LayerVariant`] instead of staying at the declared `ecoSide`, so
//! ground decals around bridge supports are no coarser than the terrain control mask at `8 km`).
//! `combinedContourMapRT` is the separate data-view contour family
//! follows [`crate::region_engine::LayerResolutions::contour_rt_side`] (the declared `ecoSide`,
//! `16 m/cell`) so the r7 `mTextureSize` formula and clip stay full-city.

use simoder_core::{Digest, Sha256};

use super::surface_shader_cache::{SpareUniformOutcome, patch_surface_shader_library_for_mount};
use super::surface_terrain_lod::{
    ALREADY_PATCHED_DIAGNOSTIC, ContourUvMode, TerrainLodProgramRevision,
    patch_terrain_lod_programs_for_f0_with_contour_mode, terrain_lod_program_revision,
};
use crate::region_engine::{CityDimensionProfile, RenderScriptPatchResult};

/// DBPF type ID of the SimCity RenderScript / shader container family (`0x0469A3F7`).
pub const SURFACE_RENDERSCRIPT_TYPE_ID: u32 = 0x0469_A3F7;

/// Retail group of the compiled **runtime** RenderScript (four quality instances `0..=3`).
pub const RUNTIME_RENDERSCRIPT_GROUP_ID: u32 = 0x4021_2005;

/// Retail group of the compiled **authored** RenderScript (four quality instances `0..=3`).
pub const AUTHORED_RENDERSCRIPT_GROUP_ID: u32 = 0x4021_2015;

/// Retail group of the compiled D3D9 pixel-shader cache (four quality instances `0..=3`).
pub const SHADER_LIBRARY_GROUP_ID: u32 = 0x4021_2004;

/// Number of retail quality instances per compiled surface group (`0..=3`).
pub const SURFACE_QUALITY_INSTANCES: u32 = 4;

/// Kind of compiled `0x0469A3F7` resource selected by a [`SurfaceResourceEntry`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceResourceKind {
    /// Compiled runtime RenderScript (`0x40212005`); patched by
    /// [`patch_surface_renderscript`].
    RuntimeRenderScript,
    /// Compiled authored RenderScript (`0x40212015`); patched by
    /// [`patch_surface_renderscript`].
    AuthoredRenderScript,
    /// Compiled D3D9 pixel-shader cache (`0x40212004`); patched by
    /// [`super::surface_shader_cache::patch_surface_shader_library`].
    ShaderLibrary,
}

impl SurfaceResourceKind {
    /// Group ID of this family.
    pub const fn group(self) -> u32 {
        match self {
            Self::RuntimeRenderScript => RUNTIME_RENDERSCRIPT_GROUP_ID,
            Self::AuthoredRenderScript => AUTHORED_RENDERSCRIPT_GROUP_ID,
            Self::ShaderLibrary => SHADER_LIBRARY_GROUP_ID,
        }
    }
}

/// One accepted retail resource identity plus its pinned SHA-256 revision set.
///
/// The digest list is closed: a payload for this TGI that is not one of the retail revisions the
/// transform was verified against is rejected by [`verify_surface_source_digest`], so an unknown
/// game build can never be silently half-patched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SurfaceResourceEntry {
    /// DBPF group ID (`0x40212004`, `0x40212005`, or `0x40212015`).
    pub group: u32,
    /// DBPF instance ID (`0..=3`).
    pub instance: u32,
    /// Compiled family of the resource.
    pub kind: SurfaceResourceKind,
    /// Accepted lowercase SHA-256 hex digests of the **retail** payload bytes.
    pub accepted_source_sha256: &'static [&'static str],
}

// Retail RenderScript revisions accepted by upstream `runtime_targets::surface_entries`
// (`Simoder-OpenSCP` @ `ee140d46`), quality 0 and quality 1..=3 respectively.
const RUNTIME_RENDERSCRIPT_Q0: &[&str] =
    &["5fa00d7cb68eb74f2050363960b093b384a4638ad4bf0f074965a25f9fd2d6ae"];
const RUNTIME_RENDERSCRIPT_Q123: &[&str] =
    &["a86d923ac6e41762cd7b49924fe4a680ad6679c006b1e4ae1071a80056813c6a"];
const AUTHORED_RENDERSCRIPT_Q0: &[&str] =
    &["ea6b9c63784c78d14afc3973ab2aa0c2e3a097d8954f503ee2b47132a52539cc"];
const AUTHORED_RENDERSCRIPT_Q123: &[&str] =
    &["0775f180d8b0d83e3b5861f6c68b58c4719e712e3e4fce9acd815dfa0b82d9a9"];

// Retail `0x40212004` pixel-cache revisions accepted by upstream `runtime_targets.rs`
// (`SHADER_TABLE_SHA256`, one row per quality). Each row lists the two retail builds upstream
// accepts for that quality; `docs/re/map-engine-audit-v2-integration-20261129.md` cross-checks the
// quality-2 row (`03580913…`) against the 6 642 242-byte retail payload.
const SHADER_LIBRARY_Q0: &[&str] = &[
    "eaab68aac08119bb9855024a81970e8899b3f4dd812e6ab6bf602fdbace01657",
    "0a1cf385ec92c330403d32d839f827f77c354dc93136ea9cfb68cfcf710929bf",
];
const SHADER_LIBRARY_Q1: &[&str] = &[
    "bb13caf3f9689f8aa233bab86fd5781b0bb9ca42ac3a727a1edbcc0862290f72",
    "502c766e96d6a76830dbc746c33c1cba5ca1f88bccecce872eae21cba04f6a54",
];
const SHADER_LIBRARY_Q2: &[&str] = &[
    "035809139022ad4ce9b023e7179c1e6659ab12dabd6de217546b5b9442c636cb",
    "3d565acad079919876f3cd13ca94c6aac2d800fa23f6297b1595e0b6eebb3ead",
];
const SHADER_LIBRARY_Q3: &[&str] = &[
    "a2ae3db91b1a52320b76458eb975aeb46c430e5b7975711204d0fc1d451aab4c",
    "d92f85f4904609e63acd4b3d190e1096a84f7ae9539c0de801b0f1a5505f2ebe",
];

/// The twelve accepted compiled surface resources: three groups times four quality instances.
///
/// Group `0x40212005` (runtime) and `0x40212015` (authored) are patched by
/// [`patch_surface_renderscript`]; group `0x40212004` (pixel cache) is patched by
/// [`super::surface_shader_cache::patch_surface_shader_library`]. See [`SurfaceResourceEntry`] for the digest contract.
pub const SURFACE_RESOURCE_ENTRIES: [SurfaceResourceEntry; 12] = [
    SurfaceResourceEntry {
        group: RUNTIME_RENDERSCRIPT_GROUP_ID,
        instance: 0,
        kind: SurfaceResourceKind::RuntimeRenderScript,
        accepted_source_sha256: RUNTIME_RENDERSCRIPT_Q0,
    },
    SurfaceResourceEntry {
        group: RUNTIME_RENDERSCRIPT_GROUP_ID,
        instance: 1,
        kind: SurfaceResourceKind::RuntimeRenderScript,
        accepted_source_sha256: RUNTIME_RENDERSCRIPT_Q123,
    },
    SurfaceResourceEntry {
        group: RUNTIME_RENDERSCRIPT_GROUP_ID,
        instance: 2,
        kind: SurfaceResourceKind::RuntimeRenderScript,
        accepted_source_sha256: RUNTIME_RENDERSCRIPT_Q123,
    },
    SurfaceResourceEntry {
        group: RUNTIME_RENDERSCRIPT_GROUP_ID,
        instance: 3,
        kind: SurfaceResourceKind::RuntimeRenderScript,
        accepted_source_sha256: RUNTIME_RENDERSCRIPT_Q123,
    },
    SurfaceResourceEntry {
        group: AUTHORED_RENDERSCRIPT_GROUP_ID,
        instance: 0,
        kind: SurfaceResourceKind::AuthoredRenderScript,
        accepted_source_sha256: AUTHORED_RENDERSCRIPT_Q0,
    },
    SurfaceResourceEntry {
        group: AUTHORED_RENDERSCRIPT_GROUP_ID,
        instance: 1,
        kind: SurfaceResourceKind::AuthoredRenderScript,
        accepted_source_sha256: AUTHORED_RENDERSCRIPT_Q123,
    },
    SurfaceResourceEntry {
        group: AUTHORED_RENDERSCRIPT_GROUP_ID,
        instance: 2,
        kind: SurfaceResourceKind::AuthoredRenderScript,
        accepted_source_sha256: AUTHORED_RENDERSCRIPT_Q123,
    },
    SurfaceResourceEntry {
        group: AUTHORED_RENDERSCRIPT_GROUP_ID,
        instance: 3,
        kind: SurfaceResourceKind::AuthoredRenderScript,
        accepted_source_sha256: AUTHORED_RENDERSCRIPT_Q123,
    },
    SurfaceResourceEntry {
        group: SHADER_LIBRARY_GROUP_ID,
        instance: 0,
        kind: SurfaceResourceKind::ShaderLibrary,
        accepted_source_sha256: SHADER_LIBRARY_Q0,
    },
    SurfaceResourceEntry {
        group: SHADER_LIBRARY_GROUP_ID,
        instance: 1,
        kind: SurfaceResourceKind::ShaderLibrary,
        accepted_source_sha256: SHADER_LIBRARY_Q1,
    },
    SurfaceResourceEntry {
        group: SHADER_LIBRARY_GROUP_ID,
        instance: 2,
        kind: SurfaceResourceKind::ShaderLibrary,
        accepted_source_sha256: SHADER_LIBRARY_Q2,
    },
    SurfaceResourceEntry {
        group: SHADER_LIBRARY_GROUP_ID,
        instance: 3,
        kind: SurfaceResourceKind::ShaderLibrary,
        accepted_source_sha256: SHADER_LIBRARY_Q3,
    },
];

/// Resolve a DBPF identity to its compiled surface entry.
///
/// Returns `None` for every resource outside the three retail groups (including the UTF-8
/// RenderScript source groups `0x40212002`/`0x40212012`, which keep their text lane), for
/// unknown instances, and for a non-`0x0469A3F7` type.
pub fn surface_resource_entry(
    type_id: u32,
    group: u32,
    instance: u32,
) -> Option<&'static SurfaceResourceEntry> {
    if type_id != SURFACE_RENDERSCRIPT_TYPE_ID {
        return None;
    }
    SURFACE_RESOURCE_ENTRIES
        .iter()
        .find(|entry| entry.group == group && entry.instance == instance)
}

/// Verify that `source` is one of the retail revisions pinned for `entry`.
///
/// # Errors
///
/// Returns a diagnostic naming the TGI and the observed digest when the payload is not pinned,
/// which is how an unknown game build fails closed before any byte is transformed.
pub fn verify_surface_source_digest(
    entry: &SurfaceResourceEntry,
    source: &[u8],
) -> Result<(), String> {
    let digest = simoder_core::hex::encode(Sha256::digest(source));
    if entry.accepted_source_sha256.contains(&digest.as_str()) {
        return Ok(());
    }
    Err(format!(
        "unsupported retail payload for {SURFACE_RENDERSCRIPT_TYPE_ID:08X}:{:08X}:{:08X} \
         (sha256 {digest}); expected one of {:?}",
        entry.group, entry.instance, entry.accepted_source_sha256
    ))
}

/// Render-target dimension selector inside a compiled RenderScript.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RenderTargetSpan {
    /// Combined surface / decal map side
    /// ([`crate::region_engine::LayerResolutions::eco_rt_side`], the derived decal /
    /// ground-detail family the decal and lot/overlay-UV programs sample).
    Surface,
    /// Data-view contour map side
    /// ([`crate::region_engine::LayerResolutions::contour_rt_side`], the declared `ecoSide` at
    /// `16 m/cell`; kept separate so the `terrainDataView*` r7 formula/clip stay full-city).
    Contour,
    /// Control-map side ([`crate::region_engine::LayerResolutions::control_rt_side`]).
    Control,
    /// Control-map mip side (`control / divisor`).
    ControlMip(u32),
    /// Grass/mask side ([`crate::region_engine::LayerResolutions::grass_rt_side`]).
    Grass,
    /// Roadbed side ([`crate::region_engine::LayerResolutions::road_rt_side`]).
    Road,
}

/// The seventeen named render-target records of a compiled `0x40212005`/`0x40212015` resource.
///
/// Ported from the `targets` table in `Simoder-OpenSCP`
/// (`crates/sc-map/src/runtime_targets.rs::patch_renderscript_family`); the names are the records
/// upstream rewrites. The fixed retail `grassXYNormalRT`/`grassXYColorRT` (`1024²`) and
/// `regionCityRoads` (`2048²`) sides are the only entries that used to bypass the profile; they now
/// resolve through [`CityDimensionProfile::layer_resolutions`] like every other layer.
const RENDERSCRIPT_RENDER_TARGETS: [(&[u8], RenderTargetSpan); 17] = [
    (b"combinedEcoMapRT", RenderTargetSpan::Surface),
    (b"combinedContourMapRT", RenderTargetSpan::Contour),
    (b"controlMapRT", RenderTargetSpan::Control),
    (b"controlMapRT2", RenderTargetSpan::Control),
    (b"controlMapDepth", RenderTargetSpan::Control),
    (b"controlMap4Cpu", RenderTargetSpan::Control),
    (b"controlMapRT_Mip1", RenderTargetSpan::ControlMip(2)),
    (b"controlMapRT_Mip2", RenderTargetSpan::ControlMip(4)),
    (b"controlMapRT_Mip3", RenderTargetSpan::ControlMip(8)),
    (b"controlMapRT_Mip4", RenderTargetSpan::ControlMip(16)),
    (b"controlMapRT_Mip5", RenderTargetSpan::ControlMip(32)),
    (b"controlMapDepth_Mip1", RenderTargetSpan::ControlMip(2)),
    (b"controlMapDepth_Mip2", RenderTargetSpan::ControlMip(4)),
    (b"controlMapDepth_Mip3", RenderTargetSpan::ControlMip(8)),
    (b"grassXYNormalRT", RenderTargetSpan::Grass),
    (b"grassXYColorRT", RenderTargetSpan::Grass),
    (b"regionCityRoads", RenderTargetSpan::Road),
];

/// The four plain control-map records checked for `UpdatePhysicsMap` stride divisibility.
const STRIDE_CHECKED_RENDER_TARGETS: [&[u8]; 3] =
    [b"controlMapRT", b"controlMapRT2", b"controlMap4Cpu"];

const CONTROL_MAP_SAMPLER_PASS: &[u8] = b"bindCurrentHeightMapAsTarget";
/// Top-down region path producer node whose command stream carries the world→UV constant pair.
///
/// The graph node `regionCityPaths` (`0x5825_640C` = FNV-1 32 of the lowercase name) invokes the
/// `bindCurrentHeightMap`/`pathsTopDown` programs that draw the region path network into the
/// `regionCityRoads` mask; its command stream maps world metres to mask UV with
/// `world * (1 / 2048) + 0.5`. The node name and id occur once in every compiled runtime
/// (`0x40212005`) and authored (`0x40212015`) RenderScript payload.
const REGION_CITY_PATHS_NODE: &[u8] = b"regionCityPaths";
/// FNV-1 32-bit of the lowercase node name, stored big-endian after the name record.
const REGION_CITY_PATHS_NODE_ID: u32 = 0x5825_640C;
/// First top-level node after `regionCityPaths`; its name record bounds the producer command block.
const REGION_CITY_PATHS_BLOCK_END: &[u8] = b"RenderGlobalShadows";
/// Retail world→UV pair embedded in the `regionCityPaths` command stream: `1/2048`, `0.5` (BE f32).
const REGION_CITY_PATHS_RETAIL_UV_PAIR: [u8; 8] = [0x00, 0x00, 0x00, 0x3A, 0x00, 0x00, 0x00, 0x3F];
/// `s14` sampler state before the retail `bindCurrentHeightMapAsTarget` block name:
/// `s14`, address mode `1`, and `minFilter`/`magFilter`/`mipFilter` = `D3DTEXF_LINEAR` (`2`).
const RETAIL_LINEAR_S14: [u8; 20] = [
    0x00, 0x00, 0x00, 0x0E, 0x01, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00,
    0x02, 0x00, 0x00, 0x00,
];

/// Patch a compiled `0x40212005`/`0x40212015` RenderScript for `profile`.
///
/// Sets the seventeen named render targets to the [`CityDimensionProfile::layer_resolutions`] sides
/// (`control` for every `controlMap*` record, the derived decal/ground-detail side for
/// `combinedEcoMapRT`, the declared `ecoSide` for `combinedContourMapRT`, halved mips, `grass` for
/// `grassXYNormalRT`/`grassXYColorRT`, and `road` for `regionCityRoads`), switches
/// sampler `s14` in `bindCurrentHeightMapAsTarget` from `D3DTEXF_LINEAR` to `D3DTEXF_POINT` so
/// hardware does not interpolate the packed RG height bytes independently across `8.031 m` wrap
/// boundaries, rewrites the `regionCityPaths` producer world→UV pair from `1/2048` to
/// `1/profile.side_meters()` so the road mask is world-mapped across the resized `regionCityRoads`
/// target, and then validates the `UpdatePhysicsMap` stride for `profile.physics_face()`.
///
/// # Errors
///
/// Rejects a vanilla profile (the retail `2048 m` mount must stay byte-identical), an ambiguous or
/// missing render-target name, an unexpected sampler state, a missing/duplicated/out-of-block
/// `regionCityPaths` world→UV pair, and a stride that is not an integer.
pub fn patch_surface_renderscript(
    source: &[u8],
    profile: &CityDimensionProfile,
) -> Result<Vec<u8>, String> {
    if profile.is_vanilla() {
        return Err(
            "compiled RenderScript substitution requires a custom city profile; the vanilla 2048 m \
             path keeps the retail resource"
                .into(),
        );
    }
    let layers = profile.layer_resolutions();
    let control = layers.control_rt_side;
    let mut data = source.to_vec();

    for (name, span) in RENDERSCRIPT_RENDER_TARGETS {
        let side = match span {
            RenderTargetSpan::Surface => layers.eco_rt_side,
            RenderTargetSpan::Contour => layers.contour_rt_side,
            RenderTargetSpan::Control => layers.control_rt_side,
            RenderTargetSpan::ControlMip(divisor) => control / divisor,
            RenderTargetSpan::Grass => layers.grass_rt_side,
            RenderTargetSpan::Road => layers.road_rt_side,
        };
        let name_at = find_unique_prefixed(&data, name)?;
        let at = name_at + name.len() + 16;
        let record = data
            .get_mut(at..at + 8)
            .ok_or_else(|| format!("truncated RenderScript render target '{}'", lossy(name)))?;
        record[0..4].copy_from_slice(&side.to_be_bytes());
        record[4..8].copy_from_slice(&side.to_be_bytes());
    }

    let pass_at = find_unique_prefixed(&data, CONTROL_MAP_SAMPLER_PASS)?;
    let name_header = pass_at
        .checked_sub(4)
        .ok_or("retail bindCurrentHeightMapAsTarget record is truncated")?;
    if name_header < 40 {
        return Err("unexpected bindCurrentHeightMapAsTarget offset".into());
    }
    let s14_at = name_header - 38;
    let s14 = data
        .get(s14_at..s14_at + RETAIL_LINEAR_S14.len())
        .ok_or("truncated controlMapSampler s14 state")?;
    if s14 != RETAIL_LINEAR_S14 {
        return Err(
            "unexpected controlMapSampler filter state before bindCurrentHeightMapAsTarget".into(),
        );
    }
    for filter in 0..3 {
        let at = s14_at + 8 + filter * 4;
        data[at..at + 4].copy_from_slice(&1u32.to_le_bytes());
    }

    validate_render_target_strides(&data, profile.physics_face())?;
    rewrite_region_city_paths_uv(&mut data, profile.side_meters())?;
    Ok(data)
}

/// Retarget the `regionCityPaths` producer world→UV pair (`1/2048`, `0.5`) to `(1/side, 0.5)`.
///
/// The `regionCityPaths` node's command stream maps world metres into the `regionCityRoads` mask
/// with `world * (1 / 2048) + 0.5`. The compiled graph sizes that mask to the `Road` policy side
/// (`side` metres, 8192 px at 8 km), so leaving the producer at retail writes the region path
/// mask into the central `2048 m` of the resized target and every consumer sees it 4× magnified.
///
/// The edit is a single big-endian `f32` word: the pair is data inside the count-framed command
/// stream, so replacing the `1/2048` word with `1 / side_meters` keeps the payload length and every
/// count/offset intact. The block is derived from the payload: the unique
/// `[len]"regionCityPaths"[id]` record, bounded by the next `[len]"RenderGlobalShadows"` record.
/// Exactly one retail pair must fall inside that block; a missing node/terminator, a missing pair,
/// a duplicated pair, or a pair outside the block is refused instead of guessing.
fn rewrite_region_city_paths_uv(data: &mut [u8], side_meters: u32) -> Result<(), String> {
    if side_meters <= 2048 {
        return Err(format!(
            "regionCityPaths UV rewrite requires a custom city side above 2048 m; got {side_meters} m"
        ));
    }
    let node = find_unique_node_record(data, REGION_CITY_PATHS_NODE, REGION_CITY_PATHS_NODE_ID)?;
    let block_start = node + 4 + REGION_CITY_PATHS_NODE.len() + 4;
    let block_end = find_prefixed_after(data, REGION_CITY_PATHS_BLOCK_END, block_start)
        .ok_or_else(|| {
            format!(
                "regionCityPaths block terminator '{}' is missing after the node record",
                lossy(REGION_CITY_PATHS_BLOCK_END)
            )
        })?;
    let block = data
        .get(block_start..block_end)
        .ok_or("regionCityPaths block range is invalid")?;
    let matches: Vec<usize> = block
        .windows(REGION_CITY_PATHS_RETAIL_UV_PAIR.len())
        .enumerate()
        .filter_map(|(index, window)| (window == REGION_CITY_PATHS_RETAIL_UV_PAIR).then_some(index))
        .collect();
    if matches.len() != 1 {
        return Err(format!(
            "regionCityPaths command stream must carry exactly one retail 1/2048+0.5 UV pair, \
             found {} between the node record and '{}'",
            matches.len(),
            lossy(REGION_CITY_PATHS_BLOCK_END)
        ));
    }
    let pair_at = block_start + matches[0];
    let replacement = (1.0_f32 / side_meters as f32).to_be_bytes();
    let word = data
        .get_mut(pair_at..pair_at + 4)
        .ok_or("truncated regionCityPaths UV word")?;
    if word[..] != REGION_CITY_PATHS_RETAIL_UV_PAIR[..4] {
        return Err("regionCityPaths UV pair prefix changed before rewrite".into());
    }
    word.copy_from_slice(&replacement);
    Ok(())
}

/// Find the unique `[BE u32 len][name][BE u32 id]` node record in `data`.
fn find_unique_node_record(data: &[u8], name: &[u8], id: u32) -> Result<usize, String> {
    if name.is_empty() || data.len() < name.len() + 8 {
        return Err(format!("node '{}' is absent", lossy(name)));
    }
    let mut record = Vec::with_capacity(name.len() + 8);
    record.extend_from_slice(&(name.len() as u32).to_be_bytes());
    record.extend_from_slice(name);
    record.extend_from_slice(&id.to_be_bytes());
    let matches: Vec<usize> = data
        .windows(record.len())
        .enumerate()
        .filter_map(|(index, window)| (window == record.as_slice()).then_some(index))
        .collect();
    if matches.len() != 1 {
        return Err(format!(
            "node '{}' record is ambiguous or missing ({} matches)",
            lossy(name),
            matches.len()
        ));
    }
    Ok(matches[0])
}

/// First offset at or after `from` where `[BE u32 len][name]` occurs, or `None`.
fn find_prefixed_after(data: &[u8], name: &[u8], from: usize) -> Option<usize> {
    if name.is_empty() || from >= data.len() {
        return None;
    }
    let prefix = (name.len() as u32).to_be_bytes();
    let tail = data.get(from..)?;
    tail.windows(4 + name.len())
        .enumerate()
        .find_map(|(index, window)| {
            (window[0..4] == prefix && &window[4..] == name).then_some(from + index)
        })
}

/// Validate `controlMap*` width/height against the `physicsFace` stride divisor.
///
/// Retail `UpdatePhysicsMap` (`0x00BEC1B0`) reads `controlMap / physicsFace`; a width below
/// `physics_side`, a non-square record, or a remainder makes the CPU height readback stride
/// invalid (upstream `runtime_targets::validate`).
pub fn validate_render_target_strides(data: &[u8], physics_side: u32) -> Result<(), String> {
    if physics_side == 0 {
        return Err("physicsFace 0 cannot divide a control-map side".into());
    }
    for name in STRIDE_CHECKED_RENDER_TARGETS {
        let at = find_unique_prefixed(data, name)? + name.len() + 16;
        let width = read_be_u32(data, at)?;
        let height = read_be_u32(data, at + 4)?;
        if width < physics_side || width != height || !width.is_multiple_of(physics_side) {
            return Err(format!(
                "control-map '{}' stride is invalid: {width}x{height} for physicsFace {physics_side}",
                lossy(name)
            ));
        }
    }
    Ok(())
}

/// Verify the retail digest then transform `source` for the compiled family of `entry`.
///
/// This is the single entry point the in-memory DBPF build uses for the compiled
/// `0x0469A3F7` groups; it never writes to disk and never mutates the declared payload.
///
/// For [`SurfaceResourceKind::ShaderLibrary`] the transform runs both pixel-cache passes: the
/// control-map/lot-UV substitution, then [`super::surface_terrain_lod::patch_terrain_lod_programs`]. An already-r7 payload is
/// rejected with a distinct diagnostic before the digest gate, so a package that OpenSCP already
/// converted cannot be transformed a second time.
///
/// # Errors
///
/// Returns the distinct already-patched diagnostic for an r7 pixel cache, the digest gate's error
/// for an unknown retail revision, or the transform error when the pinned payload does not match
/// the verified retail layout.
pub fn substitute_surface_resource(
    entry: &SurfaceResourceEntry,
    source: &[u8],
    profile: &CityDimensionProfile,
) -> Result<Vec<u8>, String> {
    substitute_surface_resource_with_control_side(
        entry,
        source,
        profile,
        profile.layer_resolutions().control_rt_side,
    )
}

/// [`substitute_surface_resource`] with an explicit session-published control-map RT side.
///
/// The live in-memory mount resolves the session's published side (the largest declared custom
/// city side) once and passes it here, so the compiled pixel-cache body and the RenderScript
/// text lane match the control-map RT family the city actually samples (a `4 km` city in a
/// `4 km + 8 km` session needs the `4096` body, not its own `2048` profile side). A published side
/// of `1024` or below fails closed: the mount treats Vanilla and dimensionally-vanilla `2 km`
/// profiles as retail-copied, and a direct caller gets an error instead of a retail-side body.
///
/// # Errors
///
/// Returns the same diagnostics as [`substitute_surface_resource`], plus the custom-side error
/// when a compiled shader library is requested with `control_rt_side <= 1024`.
pub fn substitute_surface_resource_with_control_side(
    entry: &SurfaceResourceEntry,
    source: &[u8],
    profile: &CityDimensionProfile,
    control_rt_side: u32,
) -> Result<Vec<u8>, String> {
    if entry.kind == SurfaceResourceKind::ShaderLibrary
        && matches!(
            terrain_lod_program_revision(source),
            Ok(TerrainLodProgramRevision::R7)
        )
    {
        return Err(format!(
            "compiled pixel cache for {SURFACE_RENDERSCRIPT_TYPE_ID:08X}:{:08X}:{:08X} \
             {ALREADY_PATCHED_DIAGNOSTIC}",
            entry.group, entry.instance
        ));
    }
    verify_surface_source_digest(entry, source)?;
    match entry.kind {
        SurfaceResourceKind::RuntimeRenderScript | SurfaceResourceKind::AuthoredRenderScript => {
            patch_surface_renderscript(source, profile)
        }
        SurfaceResourceKind::ShaderLibrary => {
            if control_rt_side <= 1024 {
                return Err(format!(
                    "compiled shader-library substitution requires a custom control-map side above \
                     1024 px; got {control_rt_side} px (Vanilla and 2 km cities keep retail bytes)"
                ));
            }
            let (mut patched, terrain) = patch_surface_shader_library_for_mount(
                source,
                profile.side_meters(),
                control_rt_side,
            )?;
            let uv_mode = match terrain {
                SpareUniformOutcome::Patched(_) => ContourUvMode::RegionUvScaled,
                SpareUniformOutcome::Skipped { .. } => ContourUvMode::RetailVertexUv,
            };
            patch_terrain_lod_programs_for_f0_with_contour_mode(
                &mut patched,
                profile.f0_side(),
                uv_mode,
            )?;
            Ok(patched)
        }
    }
}

/// What the compiled-surface lane did with one declared `0x0469A3F7` payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SurfaceLaneOutcome {
    /// A custom profile passed the digest gate and transformed the declared retail payload.
    ///
    /// `mounted_len` is the byte length the lane handed to the in-memory DBPF overlay; the
    /// current transforms preserve the retail length, so a differing value would be a regression
    /// signal rather than a supported resize.
    Substituted {
        /// Byte length of the transformed payload that is mounted.
        mounted_len: usize,
    },
    /// The vanilla `2048 m` mount copied the declared payload verbatim; the lane is inert.
    RetailCopied,
    /// The payload was rejected and the whole mount failed closed with this reason.
    Rejected {
        /// Diagnostic returned for the rejected payload.
        reason: String,
    },
}

/// One declared compiled `0x0469A3F7` identity and the lane outcome recorded for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SurfaceLaneDecision {
    /// DBPF group ID of the declared resource (`0x40212004`, `0x40212005`, or `0x40212015`).
    pub group: u32,
    /// DBPF instance ID (`0..=3`).
    pub instance: u32,
    /// Compiled family selected by the identity.
    pub kind: SurfaceResourceKind,
    /// What the lane did with the payload.
    pub outcome: SurfaceLaneOutcome,
}

/// Compiled-surface lane decisions for one raw-resource mount attempt.
///
/// The in-memory DBPF builder records one decision for every declared payload whose TGI belongs to
/// [`SURFACE_RESOURCE_ENTRIES`]; every other declared resource (including the UTF-8 RenderScript
/// source groups) is outside the compiled lane and leaves no entry there. When the mount also
/// patches the UTF-8 `0x0469A3F7` source under a `2048+` control-map profile, the builder records
/// the text lane's [`RenderScriptPatchResult`] here so the probe line carries the
/// grass-billboard/blade rewrite counts. The probe build renders this report as one
/// `simoder.surfaces` log line per mount, and tests assert the counts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SurfaceLaneReport {
    decisions: Vec<SurfaceLaneDecision>,
    render_script: Option<RenderScriptPatchResult>,
}

impl SurfaceLaneReport {
    /// Record one lane decision for `entry`.
    pub(crate) fn record(&mut self, entry: &SurfaceResourceEntry, outcome: SurfaceLaneOutcome) {
        self.decisions.push(SurfaceLaneDecision {
            group: entry.group,
            instance: entry.instance,
            kind: entry.kind,
            outcome,
        });
    }

    /// Record the UTF-8 RenderScript text-lane summary for this mount attempt.
    pub(crate) fn record_render_script(&mut self, result: RenderScriptPatchResult) {
        self.render_script = Some(result);
    }

    /// The UTF-8 RenderScript text-lane summary when a `2048+` control-map payload was patched.
    pub fn render_script(&self) -> Option<RenderScriptPatchResult> {
        self.render_script
    }

    /// Every recorded decision, in declaration order.
    pub fn decisions(&self) -> &[SurfaceLaneDecision] {
        &self.decisions
    }

    /// Number of declared payloads whose identity is one of the twelve compiled entries.
    pub fn compiled_declared(&self) -> usize {
        self.decisions.len()
    }

    /// Number of payloads the lane transformed for the active custom profile.
    pub fn substituted(&self) -> usize {
        self.decisions
            .iter()
            .filter(|decision| matches!(decision.outcome, SurfaceLaneOutcome::Substituted { .. }))
            .count()
    }

    /// Number of payloads mounted byte-identically because the mount was vanilla `2048 m`.
    pub fn retail_copied(&self) -> usize {
        self.decisions
            .iter()
            .filter(|decision| matches!(decision.outcome, SurfaceLaneOutcome::RetailCopied))
            .count()
    }

    /// Number of payloads the lane rejected; a non-zero value means the mount failed closed.
    pub fn rejected(&self) -> usize {
        self.decisions
            .iter()
            .filter(|decision| matches!(decision.outcome, SurfaceLaneOutcome::Rejected { .. }))
            .count()
    }

    /// Render the single-line `surface-lane` diagnostic used by the probe build and the tests.
    ///
    /// `declared_resources` is the total number of raw resources in the mount attempt (not only
    /// the compiled ones), so the line distinguishes "no compiled resource declared" from "declared
    /// but rejected". Every compiled identity is listed with its verdict; a rejection carries its
    /// reason truncated to at most 160 characters including the ellipsis. When the mount also ran the UTF-8 RenderScript text
    /// lane, a `renderScript=...` segment reports the world→UV rewrite counters (the grass
    /// billboard vertex, blade pixel shaders, and second-order consumers). A custom profile whose
    /// mount declares no UTF-8 `0x0469A3F7` RenderScript source (only the compiled payloads, as
    /// the live 8 km raw-resource mount does) has no text-lane result; the line then carries
    /// `renderScript=none` so an absent segment is distinguishable from a missing probe wiring.
    pub fn render(
        &self,
        declared_resources: usize,
        profile: Option<&CityDimensionProfile>,
    ) -> String {
        let profile_text = match profile {
            None => "vanilla".to_string(),
            Some(profile) => format!(
                "custom side={} m variant={} control={} px eco={} px",
                profile.side_meters(),
                profile.layer_variant(),
                profile.layer_resolutions().control_rt_side,
                profile.eco_side()
            ),
        };
        let render_script = match self.render_script {
            None if profile.is_some() => "; renderScript=none".to_string(),
            None => String::new(),
            Some(patch) => format!(
                "; renderScript=side={} m variant={} control={} px billboard={} blade={} \
                 secondOrder={} flattening={} dimension={} format={}",
                patch.side_meters,
                patch.variant,
                patch.control_rt_side,
                patch.billboard_rewrites,
                patch.blade_rewrites,
                patch.second_order_rewrites,
                patch.flattening_rewrites,
                patch.dimension_rewrites,
                patch.format_rewrites
            ),
        };
        let details = if self.decisions.is_empty() {
            "no 0x0469A3F7 compiled payload declared -> digest-pinned lane inactive".to_string()
        } else {
            self.decisions
                .iter()
                .map(|decision| {
                    let verdict = match &decision.outcome {
                        SurfaceLaneOutcome::Substituted { mounted_len } => {
                            format!("substituted({mounted_len}B)")
                        }
                        SurfaceLaneOutcome::RetailCopied => "retail-copied".to_string(),
                        SurfaceLaneOutcome::Rejected { reason } => {
                            format!("rejected({})", truncate(reason, 160))
                        }
                    };
                    format!("{:08X}:{:08X}={verdict}", decision.group, decision.instance)
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        format!(
            "surface-lane: profile={profile_text}; declared={declared_resources} compiled={} \
             substituted={} copied={} rejected={}{render_script}; [{details}]",
            self.compiled_declared(),
            self.substituted(),
            self.retail_copied(),
            self.rejected()
        )
    }
}

/// Truncate `text` to at most `max` characters, appending `…` when it was shortened.
///
/// The ellipsis counts toward `max`, so callers always get a string of at most `max` Unicode
/// scalar values.
pub(crate) fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    if max == 0 {
        return String::new();
    }
    let mut truncated: String = text.chars().take(max - 1).collect();
    truncated.push('…');
    truncated
}

/// Find the unique occurrence of `name` preceded by its big-endian `u32` length prefix.
fn find_unique_prefixed(data: &[u8], name: &[u8]) -> Result<usize, String> {
    if name.is_empty() || data.len() < name.len() {
        return Err(format!("render target '{}' is absent", lossy(name)));
    }
    let prefix = (name.len() as u32).to_be_bytes();
    let matches: Vec<usize> = data
        .windows(name.len())
        .enumerate()
        .filter(|(index, window)| {
            *window == name && *index >= 4 && data[*index - 4..*index] == prefix
        })
        .map(|(index, _)| index)
        .collect();
    if matches.len() != 1 {
        return Err(format!(
            "ambiguous or missing render target '{}' ({} matches)",
            lossy(name),
            matches.len()
        ));
    }
    Ok(matches[0])
}

/// Read a big-endian `u32` at `at`, failing with the offset on truncation.
pub(crate) fn read_be_u32(data: &[u8], at: usize) -> Result<u32, String> {
    data.get(at..at + 4)
        .and_then(|slice| <[u8; 4]>::try_from(slice).ok())
        .map(u32::from_be_bytes)
        .ok_or_else(|| format!("truncated big-endian u32 at offset {at}"))
}

/// Read a little-endian `u32` at `at`, returning `None` on truncation.
pub(crate) fn read_u32_le(data: &[u8], at: usize) -> Option<u32> {
    data.get(at..at + 4)
        .and_then(|slice| <[u8; 4]>::try_from(slice).ok())
        .map(u32::from_le_bytes)
}

/// Whether `haystack` contains the non-empty byte sequence `needle`.
pub(crate) fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty()
        && haystack.len() >= needle.len()
        && haystack
            .windows(needle.len())
            .any(|window| window == needle)
}

fn lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}
