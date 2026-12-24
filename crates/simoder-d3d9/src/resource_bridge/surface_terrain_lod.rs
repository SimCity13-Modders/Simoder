#![forbid(unsafe_code)]

//! r7 far-LOD terrain programs inside the compiled `0x40212004` pixel cache.
//!
//! Retail builds build far-LOD terrain from the `controlMapRT_Mip1..5` `A8R8G8B8` mip chain. A
//! coarse mip texel's `RG` height is forced to the **minimum** of its four children as soon as any
//! child carries a building/road flattening mask, so half-slopes and terrace edges collapse
//! `20–50 m` into craters once the terrain SVT switches to a coarse tile. The region `F0` pyramid
//! has a sibling defect (a plain `sum / 4` downsample erodes narrow ridges over four levels); that
//! half of the fix is authored map data, not a compiled pixel-cache program, and is documented in
//! `docs/architecture/region-engine.md`.
//!
//! This module owns the **program** half of the `r7` fix in the digest-pinned lane. It rewrites the
//! single `regionStampHeightFromControlPS` program to a 17-tap, 4-axis ridge-preserving footprint
//! filter over the exact `1024² L16` strata height target (instead of the `minHeight`-polluted
//! `controlMap` mips), keeping the retail 1-pixel `min` skirt that makes neighbouring `TileCache`
//! edges match, and rewrites the four contour data-view programs to the
//! `texel = world / 16 + textureSize / 2 − 0.5` mapping with the clip taken from the active city
//! half-extent `-c222.z` (`±side / 2`). The UV-projection
//! half follows [`ContourUvMode`]: when Simoder's `REGION_UV` vertex transform is mounted
//! (`RegionUvScaled`), the vertex stage already emits `world / side + 0.5`, so the retail
//! `mad r0.xy, v0.zw, c10.xy, c0.yy` instruction is preserved verbatim and only the clip is widened;
//! otherwise (`RetailVertexUv`) the r7 [`R7_CONTOUR_UV`] re-projection is emitted to compensate for
//! the retail `world / 2048 + 0.5` vertex UV. Both rewritten contour variants are recognized as
//! [`TerrainLodProgramRevision::R7`] so an already-patched payload never receives a second transform.
//!
//! # Provenance
//!
//! Ported byte-for-byte from the merged `Simoder-OpenSCP` commit `844461a6` (branch commit
//! `63c4f989`, contract `openscp.native-8k/2026-12-11-r7`): the payload tables and the rewrite
//! algorithm are `crates/sc-map/src/native_8k/dataview.rs` (`STAMP_BODY`, `DEF`, `UV`, `CLIP`,
//! `patch`) mirrored by `probes/runtime/native_map_runtime/contour_shader.h` (`STAMP_PS`,
//! `rewrite`). The fixture values were not recompiled here; the retail instruction fingerprints
//! below were re-verified against the local install's `SimCity_App.package` (four quality
//! instances).
//!
//! # Contract
//!
//! [`patch_terrain_lod_programs`] accepts only a **verified retail** pixel cache: the one region
//! stamp program must fingerprint to [`RETAIL_STAMP_FNV1A64`], and exactly four contour programs
//! must carry the retail `contourInfo`/`mTextureSize` bindings and the retail UV/clip instruction
//! shapes. The rewrite preserves the payload length and the `CTAB` bindings of every rewritten
//! program, strips only those programs' debugging comments to make room for code, and changes no
//! byte outside the five rewritten programs.
//!
//! A payload that already carries the r7 stamp program is rejected with a distinct diagnostic
//! instead of being transformed twice, so an OpenSCP r7 package must declare the retail payloads
//! and let this lane stay the single owner of the transformation.

use std::ops::Range;

use super::surface_targets::{contains, read_u32_le};

/// FNV-1a 64 offset basis (`hash = (hash ^ byte) * FNV_PRIME`).
const FNV_OFFSET_BASIS: u64 = 14_695_981_039_346_656_037;
/// FNV-1a 64 prime.
const FNV_PRIME: u64 = 1_099_511_628_211;

/// FNV-1a 64 fingerprint of the verified retail `regionStampHeightFromControlPS` instruction stream.
///
/// This is the retail stream the r7 rewrite replaces; upstream rejects any other fingerprint
/// (`Simoder-OpenSCP` `dataview.rs::STAMP_RETAIL_HASH`). The local install's four quality
/// instances all serve this exact stream.
pub const RETAIL_STAMP_FNV1A64: u64 = 0xCD70_9736_38F5_F396;

/// FNV-1a 64 fingerprints of the eight distinct retail contour instruction streams.
///
/// Four quality instances share four variants each: quality 0 carries the first four rows and
/// qualities 1–3 the second four (`probes/runtime/native_map_runtime/contour_shader.h::rewrite`).
/// The rewrite is structural rather than fingerprint-gated because the digest pin already closes
/// the payload set; these values pin the retail variants for offline and retail regression tests.
pub const RETAIL_CONTOUR_FNV1A64: [u64; 8] = [
    0xF18F_C733_FEF7_5A01,
    0xDE50_C474_67DE_A56A,
    0xAD0F_E062_C260_33F9,
    0xD1AD_1864_4586_8B6A,
    0x1D03_4FD1_3FAF_E307,
    0x9827_B482_83B2_B438,
    0xBC9D_B923_18CC_764E,
    0x1239_B38D_BB5E_D28B,
];

/// Number of contour data-view programs each retail pixel cache contains.
pub const CONTOUR_PROGRAMS_PER_QUALITY: usize = 4;

/// Diagnostic fragment for a payload that was already converted to the r7 contract.
///
/// Returned by [`patch_terrain_lod_programs`] and [`super::surface_targets::substitute_surface_resource`]
/// so an r7-patched package is detected instead of being transformed twice.
pub(crate) const ALREADY_PATCHED_DIAGNOSTIC: &str = "already carries the r7 terrain-LOD programs (OpenSCP native-8k 2026-12-11-r7); declare the \
     retail pixel cache instead, Simoder's digest-pinned lane owns that transform";

/// Revision of the terrain-LOD programs inside one compiled pixel cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerrainLodProgramRevision {
    /// Verified retail streams: the region stamp still samples the `minHeight` control-map mips.
    Retail,
    /// Already rewritten r7 streams: the region stamp samples the `1024² L16` strata target.
    R7,
}

/// How the contour data-view programs compute their texture UV from the vertex UV.
///
/// The four `terrainDataView*` programs consume `contourInfo.mTextureSize` (`c10.xy`) and map the
/// world-space vertex UV into the contour map. The retail vertex stream emits
/// `v0.zw = world / 2048 + 0.5`; Simoder's `REGION_UV` retarget rewrites that vertex multiply to
/// `world / side + 0.5` (`[0, 1]` over `[-side/2, +side/2]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContourUvMode {
    /// `REGION_UV` is mounted: the vertex UV is already `world / side + 0.5`.
    ///
    /// The retail UV instruction `mad r0.xy, v0.zw, c10.xy, c0.yy` (`c0.yy = -0.5`) evaluates to
    /// `(world / side + 0.5) * (side / 16) - 0.5 = world / 16 + mTextureSize / 2 - 0.5`, the exact
    /// retail `16 m/cell` density across the full city, so it is preserved verbatim. Only the
    /// [`R7_CONTOUR_CLIP`] replacement is needed to lift the retail `±1024` clip to
    /// `±mTextureSize * 8`. Applying [`R7_CONTOUR_UV`] on top of the already-scaled vertex UV would
    /// double-scale to `world / 64 + 255.5` and sample only the central `128 × 128` texels.
    RegionUvScaled,
    /// `REGION_UV` upload is not ready: the vertex stage still emits retail `world / 2048 + 0.5`.
    ///
    /// The r7 [`R7_CONTOUR_UV`] instruction re-projects that retail UV to the same
    /// `world / 16 + mTextureSize / 2 - 0.5` mapping and [`R7_CONTOUR_CLIP`] widens the clip.
    RetailVertexUv,
}

/// Which UV/clip contract an existing contour instruction stream implements.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ContourProgramRevision {
    /// Unmodified retail contour stream.
    Retail,
    /// r7 contour stream with the registered [`ContourUvMode`].
    R7(ContourUvMode),
}

/// Pinned r7 `regionStampHeightFromControlPS` instruction body (363 `DWORD`s, no version token).
///
/// Ported byte-for-byte from `Simoder-OpenSCP` `844461a6`
/// `crates/sc-map/src/native_8k/dataview.rs::STAMP_BODY` (mirror of `contour_shader.h::STAMP_PS`).
/// The first dword of a rewritten program is the `ps_3_0` version token `0xFFFF0300`; this array
/// starts at its first instruction. Exposed so offline fixtures and audits can build the expected
/// payload without re-reading the game installation.
#[rustfmt::skip]
pub const R7_STAMP_BODY: [u32; 363] = [
    0x05000051, 0xa00f0000, 0x40000000, 0x3f800000, 0x44800000, 0xbf933333, 0x05000051, 0xa00f0003,
    0x3f59999a, 0x3e99999a, 0x3f800000, 0x00000000, 0x05000051, 0xa00f0004, 0x00000000, 0x4e6e6b28,
    0x3e800000, 0x3f000000, 0x05000051, 0xa00f0005, 0xbf800000, 0xc0400000, 0xc0000000, 0x3f800000,
    0x05000051, 0xa00f0006, 0x3d800000, 0x3e000000, 0xbac00000, 0x432aaaab, 0x05000030, 0xf00f0000,
    0x00000004, 0x00000000, 0x00000000, 0x00000000, 0x0200001f, 0x80000005, 0x90030000, 0x0200001f,
    0x80000000, 0x90031000, 0x0200001f, 0x90000000, 0xa00f0800, 0x03000002, 0x80030000, 0xa0000000,
    0x90e41000, 0x03000002, 0x80130000, 0x80e40000, 0xa1e40002, 0x03000002, 0x801c0000, 0xa0550000,
    0x91441000, 0x03000002, 0x80030000, 0x81ee0000, 0x80e40000, 0x0200005b, 0x800c0000, 0x90440000,
    0x0300000b, 0x80010001, 0x8baa0000, 0x8bff0000, 0x0200005c, 0x80060001, 0x90d00000, 0x0300000b,
    0x80010002, 0x8b550001, 0x8baa0001, 0x0300000b, 0x80010003, 0x80000001, 0x80000002, 0x04000004,
    0x80010001, 0x80000003, 0xa0aa0000, 0xa0ff0000, 0x03000005, 0x80110001, 0x80000001, 0xa0000003,
    0x03000005, 0x80010001, 0x80000001, 0xa0550003, 0x03000002, 0x80080001, 0x8b550000, 0x8b000000,
    0x04000058, 0x80080001, 0x81ff0001, 0xa0aa0003, 0xa0ff0003, 0x03000005, 0x80030002, 0x80000001,
    0x80e90001, 0x04000004, 0x800c0002, 0x80e40000, 0x80000001, 0x81440002, 0x03000005, 0x80030003,
    0x80ee0000, 0x80000001, 0x04000004, 0x800c0003, 0x80e40000, 0x80000001, 0x80440002, 0x02000001,
    0x800c0004, 0xa0ff0003, 0x02000001, 0x800c0005, 0xa0ff0003, 0x02000001, 0x800c0006, 0xa0ff0003,
    0x02000001, 0x800c0007, 0xa0ff0003, 0x02000001, 0x800c0008, 0xa0ff0003, 0x02000001, 0x80010001,
    0xa0550004, 0x02000001, 0x80010009, 0xa0ff0003, 0x01000026, 0xf0e40000, 0x04000058, 0x80020009,
    0x81000009, 0xa0ff0003, 0x80ff0001, 0x02050029, 0x80550009, 0x81550009, 0x0205002d, 0xa0550000,
    0xa1550000, 0x0000002b, 0x03000002, 0x800e0009, 0x80000009, 0xa0900005, 0x04000058, 0x80080009,
    0x80ff0009, 0x80550000, 0xa0ff0003, 0x04000058, 0x80020009, 0x8c550009, 0xa0aa0003, 0xa0ff0003,
    0x04000058, 0x80040009, 0x80aa0009, 0xa0aa0003, 0xa0ff0003, 0x03000002, 0x80020009, 0x80aa0009,
    0x80550009, 0x04000058, 0x80020009, 0x81550009, 0xa0ff0003, 0x80000000, 0x04000004, 0x80060009,
    0x80f80000, 0x80550009, 0x90d00000, 0x04000004, 0x80030004, 0x80e90001, 0x80ff0009, 0x80e90009,
    0x0300005f, 0x800f000a, 0x80e40004, 0xa0e40800, 0x03000005, 0x80020009, 0x8000000a, 0xa0aa0004,
    0x02000001, 0x8001000b, 0x80550009, 0x02000001, 0x8002000b, 0x8000000a, 0x02000001, 0x8004000b,
    0xa0ff0003, 0x02000001, 0x80040009, 0xa0ff0003, 0x01000026, 0xf0e40000, 0x03000002, 0x800e000a,
    0x80aa0009, 0xa0e00005, 0x04000058, 0x8003000c, 0x8caa000a, 0x80ee0003, 0x80ee0002, 0x04000058,
    0x8003000c, 0x8c55000a, 0x80e40002, 0x80e4000c, 0x04000058, 0x8003000c, 0x81aa0009, 0x80e40003,
    0x80e4000c, 0x03000002, 0x80030006, 0x80e40004, 0x80e4000c, 0x03000002, 0x80030008, 0x80e4000c,
    0x80e40006, 0x0300005f, 0x800f000d, 0x80e40008, 0xa0e40800, 0x0300005f, 0x800f000e, 0x80e40006,
    0xa0e40800, 0x03000002, 0x80030005, 0x80e40004, 0x81e4000c, 0x03000002, 0x80030007, 0x81e4000c,
    0x80e40005, 0x0300005f, 0x800f000c, 0x80e40007, 0xa0e40800, 0x0300005f, 0x800f000f, 0x80e40005,
    0xa0e40800, 0x03000002, 0x80010005, 0x8000000a, 0x8000000d, 0x04000004, 0x80010005, 0x80000005,
    0xa1ff0004, 0x8000000e, 0x03000002, 0x80020005, 0x8000000a, 0x8000000c, 0x04000004, 0x80020005,
    0x80550005, 0xa1ff0004, 0x8000000f, 0x0300000b, 0x80010006, 0x80550005, 0x80000005, 0x04000058,
    0x80010005, 0x80aa000a, 0xa0000006, 0xa0550006, 0x03000002, 0x80020005, 0x8000000e, 0x8000000f,
    0x04000004, 0x8001000c, 0x80000005, 0x80550005, 0x8000000b, 0x04000004, 0x80010005, 0x80550005,
    0xa1ff0004, 0x8000000a, 0x0300000b, 0x80010007, 0x80000005, 0x80000006, 0x0300000b, 0x8004000c,
    0x80aa000b, 0x80000007, 0x0300000b, 0x80010005, 0x8000000f, 0x8000000e, 0x0300000b, 0x8002000c,
    0x8055000b, 0x80000005, 0x02000001, 0x8007000b, 0x80e4000c, 0x02000001, 0x80040009, 0x80ff000a,
    0x00000027, 0x03000002, 0x80010004, 0x80aa000b, 0xa0aa0006, 0x03000005, 0x80110004, 0x80000004,
    0xa0ff0006, 0x04000012, 0x80010005, 0x80000004, 0x8055000b, 0x8000000b, 0x0300000a, 0x80010004,
    0x80000005, 0x80000001, 0x02000001, 0x80010001, 0x80000004, 0x03000002, 0x80010009, 0x80000009,
    0xa0550000, 0x00000027, 0x04000004, 0x80010800, 0x80000001, 0xa0000001, 0xa0550001, 0x02000001,
    0x800e0800, 0xa0ff0003, 0x0000ffff,
];

/// r7 contour constant `c223 = (128.0, 0.5, -64.5, 8.0)` prepended to every rewritten contour body.
///
/// `c10.xy` is the runtime `mTextureSize` (`128`/`512` cells per quality), so
/// `texel = world / 16 + textureSize / 2 − 0.5`. The clip half-extent comes from the chunk
/// renderer's reserved PS bank `c222.z` (`side / 2`), so an overlay cannot bleed past the active
/// city border even when another session profile sized the contour target.
/// Ported from `dataview.rs::DEF`; `c223`/`r31` must be unused by the retail stream.
pub const R7_CONTOUR_DEF: [u32; 6] = [
    0x0500_0051,
    0xA00F_00DF,
    0x4300_0000,
    0x3F00_0000,
    0xC281_0000,
    0x4100_0000,
];

/// r7 contour UV-projection replacement for the retail `mad r0.xy, v0, c10, c0` instruction.
///
/// Ported from `dataview.rs::UV`; reads the runtime `c10.xy` grid size and biases by `c223`.
pub const R7_CONTOUR_UV: [u32; 13] = [
    0x0200_0001,
    0x8003_001F,
    0xA0E4_000A,
    0x0400_0004,
    0x8003_001F,
    0x80E4_001F,
    0xA055_00DF,
    0xA0AA_00DF,
    0x0400_0004,
    0x8023_0000,
    0x90EE_0000,
    0xA000_00DF,
    0x80E4_001F,
];

/// Retail contour UV-projection instruction (`mad r0.xy, v0.zw, c10.xy, c0.yy`).
///
/// [`ContourUvMode::RetailVertexUv`] replaces this with [`R7_CONTOUR_UV`];
/// [`ContourUvMode::RegionUvScaled`] preserves it verbatim. Exposed so the offline and retail
/// tests can assert the exact preserved instruction.
pub const RETAIL_CONTOUR_UV: [u32; 5] = [
    0x0400_0004,
    0x8023_0000,
    0x90EE_0000,
    0xA0E4_000A,
    0x8055_0000,
];

/// r7 contour clip replacement for the retail `add r0.xy, -c0, v1` (retail `-1024.0f`) instruction.
///
/// `add r0.xy, -c222.zzzz, v1.xyzw` clips every `terrainDataView*` overlay to the active city's
/// half-extent (`c222.z = side_meters / 2`, uploaded by the chunk renderer for `2 km`, `4 km` and
/// `8 km` cities). The contour target size `c10.xy` (`combinedContourMapRT`) no longer decides the
/// clip, so a stale mounted RenderScript cannot widen an overlay past the active city border.
pub const R7_CONTOUR_CLIP: [u32; 4] = [0x0300_0002, 0x8023_0000, 0xA1AA_00DE, 0x9BE4_0001];

/// Legacy r7 contour clip emitted by the earlier transform (`±c10.xy * 8`), recognized only so
/// an already-converted payload is still rejected before a second transform.
const R7_CONTOUR_CLIP_LEGACY: [u32; 8] = [
    0x0200_0001,
    0x8003_001F,
    0xA0E4_000A,
    0x0400_0004,
    0x8023_0000,
    0x80E4_001F,
    0xA1FF_00DF,
    0x9BE4_0001,
];

/// FNV-1a 64 of the emitted r7 region stamp body (`f0_side = 1024`), used as the "already patched" fingerprint.
pub const R7_STAMP_FNV1A64: u64 = fnv1a64_words(&R7_STAMP_BODY);

/// Const-evaluate the FNV-1a 64 of [`R7_STAMP_BODY`] with `c0.z` (`word[4]`) set to `f0_side`.
const fn r7_stamp_fnv1a64_for_f0(f0_side: u32) -> u64 {
    let mut body = R7_STAMP_BODY;
    body[4] = (f0_side as f32).to_bits();
    fnv1a64_words(&body)
}

/// FNV-1a 64 fingerprints of every profile-sized r7 stamp body (`f0_side` in `256..=4096`).
const R7_STAMP_FNV1A64_VARIANTS: [u64; 5] = [
    r7_stamp_fnv1a64_for_f0(256),
    r7_stamp_fnv1a64_for_f0(512),
    r7_stamp_fnv1a64_for_f0(1024),
    r7_stamp_fnv1a64_for_f0(2048),
    r7_stamp_fnv1a64_for_f0(4096),
];

/// FNV-1a 64 of `bytes` (the fingerprint the r7 contract pins).
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = FNV_OFFSET_BASIS;
    for byte in bytes {
        hash = (hash ^ u64::from(*byte)).wrapping_mul(FNV_PRIME);
    }
    hash
}

/// Const-evaluate the little-endian FNV-1a 64 of a `u32` payload table.
const fn fnv1a64_words(words: &[u32]) -> u64 {
    let mut hash = FNV_OFFSET_BASIS;
    let mut index = 0;
    while index < words.len() {
        let word = words[index];
        let mut byte = 0;
        while byte < 4 {
            hash = (hash ^ ((word >> (byte * 8)) & 0xFF) as u64).wrapping_mul(FNV_PRIME);
            byte += 1;
        }
        index += 1;
    }
    hash
}

/// Classify one compiled `0x40212004` pixel cache by its unique region stamp and contour programs.
///
/// # Errors
///
/// Returns a diagnostic when no region stamp program is present (not a retail surface pixel cache),
/// when more than one carries the stamp `CTAB` bindings, or when its instruction fingerprint is
/// neither the verified retail stream nor the emitted r7 stream, and when a region-stamp-r7 cache
/// does not expose the four r7 contour programs (either [`ContourUvMode::RegionUvScaled`] or
/// [`ContourUvMode::RetailVertexUv`]). Both r7 contour UV modes therefore classify as
/// [`TerrainLodProgramRevision::R7`] and are rejected before a second transform.
pub fn terrain_lod_program_revision(
    pixel_cache: &[u8],
) -> Result<TerrainLodProgramRevision, String> {
    let mut cursor = 0usize;
    let mut stamp_fingerprint = None;
    let mut contour_programs = 0usize;
    let mut r7_contour_programs = 0usize;
    while let Some(relative) = find_version_marker(&pixel_cache[cursor..]) {
        let start = cursor + relative;
        cursor = start + 4;
        let frame = program_frame(pixel_cache, start)?;
        if is_stamp_program(pixel_cache, &frame) {
            let end = end_of_instructions(pixel_cache, frame.instructions)?;
            let fingerprint = fnv1a64(&pixel_cache[frame.instructions..end]);
            if stamp_fingerprint.replace(fingerprint).is_some() {
                return Err("ambiguous region stamp programs in the pixel cache".into());
            }
            continue;
        }
        if !is_contour_program(pixel_cache, &frame) {
            continue;
        }
        contour_programs += 1;
        if matches!(
            classify_contour_program(pixel_cache, &frame)?,
            ContourProgramRevision::R7(_)
        ) {
            r7_contour_programs += 1;
        }
    }
    match stamp_fingerprint {
        Some(RETAIL_STAMP_FNV1A64) => Ok(TerrainLodProgramRevision::Retail),
        Some(fp) if R7_STAMP_FNV1A64_VARIANTS.contains(&fp) => {
            if contour_programs == CONTOUR_PROGRAMS_PER_QUALITY
                && r7_contour_programs == CONTOUR_PROGRAMS_PER_QUALITY
            {
                Ok(TerrainLodProgramRevision::R7)
            } else {
                Err(format!(
                    "region stamp is r7 but the pixel cache carries {r7_contour_programs} r7 \
                     contour program(s) out of {contour_programs} (expected \
                     {CONTOUR_PROGRAMS_PER_QUALITY})"
                ))
            }
        }
        Some(fingerprint) => Err(format!(
            "unverified region stamp instruction stream (fnv-1a64 {fingerprint:#018X}); expected \
             the retail {RETAIL_STAMP_FNV1A64:#018X} stream"
        )),
        None => Err(
            "pixel cache carries no region stamp program (no CTAB with blitInfo/controlMap/srcMap/\
             renderTargetInfo0)"
                .into(),
        ),
    }
}

/// Rewrite the four contour programs and the single region stamp program to the r7 contract.
///
/// Preserves the payload length and each rewritten program's `CTAB` bindings, and changes no byte
/// outside the five rewritten programs. Callers reach this through
/// [`super::surface_targets::substitute_surface_resource`] for an active custom-dimension profile;
/// the emitted programs are profile-independent (the contour mapping reads the runtime
/// `mTextureSize` constant), so the same payload serves every custom city side.
///
/// # Errors
///
/// Fails closed with the already-patched diagnostic for an already-r7 payload, for a region stamp
/// fingerprint other than the verified retail stream, for a pixel cache without exactly one stamp
/// and four structurally verified contour programs, and for a program whose comment padding cannot
/// hold the replacement code.
pub fn patch_terrain_lod_programs(pixel_cache: &mut [u8]) -> Result<(), String> {
    patch_terrain_lod_programs_for_f0_with_contour_mode(
        pixel_cache,
        1024,
        ContourUvMode::RetailVertexUv,
    )
}

/// Rewrite the four contour programs and the single region stamp program for a city whose
/// authored F0 original-height strata field (`0x03E421F0`, `profile.f0_side()`) is
/// `f0_side × f0_side`; the near `cTerrainHeightMap::Init` height RTT follows
/// `profile.height_rt_side()` instead and does not size this program.
///
/// For `f0_side == 1024` (`8 km` cities), the emitted stamp stream is byte-identical to
/// [`R7_STAMP_BODY`]. For other city sizes (`4 km → 512`, `16 km → 2048`, `32 km → 4096`), `c0.z`
/// (`R7_STAMP_BODY[4]`) is set to `f0_side as f32` so the footprint threshold matches the F0
/// strata resolution.
pub fn patch_terrain_lod_programs_for_f0(
    pixel_cache: &mut [u8],
    f0_side: u32,
) -> Result<(), String> {
    patch_terrain_lod_programs_for_f0_with_contour_mode(
        pixel_cache,
        f0_side,
        ContourUvMode::RetailVertexUv,
    )
}

/// Rewrite the four contour programs and the single region stamp program for `f0_side` and
/// `uv_mode`.
///
/// This is the shared implementation of [`patch_terrain_lod_programs`] and
/// [`patch_terrain_lod_programs_for_f0`]. The live surface gateway selects
/// [`ContourUvMode::RegionUvScaled`] when the `REGION_UV` vertex retarget was mounted and
/// [`ContourUvMode::RetailVertexUv`] when the upload was skipped, so the contour UV projection
/// always matches the vertex UV the device holds.
///
/// # Errors
///
/// Fails closed with the already-patched diagnostic for an already-r7 payload (either contour UV
/// mode), for a region stamp fingerprint other than the verified retail stream, for a pixel cache
/// without exactly one stamp and four structurally verified contour programs, and for a program
/// whose comment padding cannot hold the replacement code.
pub fn patch_terrain_lod_programs_for_f0_with_contour_mode(
    pixel_cache: &mut [u8],
    f0_side: u32,
    uv_mode: ContourUvMode,
) -> Result<(), String> {
    // Detect an already-converted payload before any program is inspected: the rewritten contour
    // programs own the reserved `c223` slot, so a second pass would otherwise fail with the
    // contour-layout diagnostic instead of naming the r7 conversion.
    if matches!(
        terrain_lod_program_revision(pixel_cache),
        Ok(TerrainLodProgramRevision::R7)
    ) {
        return Err(format!("compiled pixel cache {ALREADY_PATCHED_DIAGNOSTIC}"));
    }
    let mut cursor = 0usize;
    let mut edits: Vec<(Range<usize>, Vec<u8>)> = Vec::new();
    let mut contour_count = 0usize;
    let mut stamp_count = 0usize;
    while let Some(relative) = find_version_marker(&pixel_cache[cursor..]) {
        let start = cursor + relative;
        cursor = start + 4;
        let frame = program_frame(pixel_cache, start)?;
        if is_stamp_program(pixel_cache, &frame) {
            let ctab = frame
                .ctab
                .clone()
                .ok_or("region stamp program without a CTAB binding table")?;
            let end = end_of_instructions(pixel_cache, frame.instructions)?;
            let fingerprint = fnv1a64(&pixel_cache[frame.instructions..end]);
            if R7_STAMP_FNV1A64_VARIANTS.contains(&fingerprint) {
                return Err(format!("compiled pixel cache {ALREADY_PATCHED_DIAGNOSTIC}"));
            }
            if fingerprint != RETAIL_STAMP_FNV1A64 {
                return Err(format!(
                    "unverified region stamp instruction stream (fnv-1a64 {fingerprint:#018X}); \
                     expected the retail {RETAIL_STAMP_FNV1A64:#018X} stream"
                ));
            }
            let mut stamp_body = R7_STAMP_BODY;
            stamp_body[4] = (f0_side.max(256) as f32).to_bits();
            let record = rebuild_record(start, end, &pixel_cache[ctab], &stamp_body)?;
            edits.push((start..end, record));
            stamp_count += 1;
            cursor = end;
            continue;
        }
        if !contains(&pixel_cache[start..frame.instructions], b"contourMap\0") {
            continue;
        }
        let ctab = frame
            .ctab
            .clone()
            .ok_or("contour program without a CTAB binding table")?;
        let ctab = pixel_cache[ctab].to_vec();
        if !contains(&ctab, b"contourInfo\0") || !contains(&ctab, b"mTextureSize\0") {
            return Err("unsupported contour program bindings in the pixel cache".into());
        }
        let (end, body) = rewrite_contour(pixel_cache, frame.instructions, uv_mode)?;
        let record = rebuild_record(start, end, &ctab, &body)?;
        edits.push((start..end, record));
        contour_count += 1;
        cursor = end;
    }
    if contour_count != CONTOUR_PROGRAMS_PER_QUALITY {
        return Err(format!(
            "expected {CONTOUR_PROGRAMS_PER_QUALITY} contour data-view programs, found \
             {contour_count}"
        ));
    }
    if stamp_count != 1 {
        return Err(format!(
            "expected one region stamp height program, found {stamp_count}"
        ));
    }
    for (range, record) in edits {
        pixel_cache[range].copy_from_slice(&record);
    }
    Ok(())
}

/// Container framing of one compiled program inside a pixel cache.
struct ProgramFrame {
    /// Comment block carrying the program's `CTAB` binding table, when it has one.
    ctab: Option<Range<usize>>,
    /// Offset of the first instruction after the comment chain.
    instructions: usize,
}

/// Locate the next `ps_3_0` program version token plus its first comment token.
fn find_version_marker(data: &[u8]) -> Option<usize> {
    data.windows(6)
        .position(|window| window == [0x00, 0x03, 0xFF, 0xFF, 0xFE, 0xFF])
}

/// Parse the comment chain of one program and capture its `CTAB` block.
fn program_frame(data: &[u8], start: usize) -> Result<ProgramFrame, String> {
    let mut cursor = start + 4;
    let mut ctab = None;
    loop {
        let Some(token) = read_u32_le(data, cursor) else {
            return Err("truncated shader comment chain in the pixel cache".into());
        };
        if token & 0xFFFF != 0xFFFE {
            break;
        }
        let step = 4 * (1 + (token >> 16) as usize);
        let end = cursor
            .checked_add(step)
            .filter(|end| *end <= data.len())
            .ok_or("shader comment block overruns the pixel cache")?;
        if data.get(cursor + 4..cursor + 8) == Some(b"CTAB") {
            ctab = Some(cursor..end);
        }
        cursor = end;
    }
    Ok(ProgramFrame {
        ctab,
        instructions: cursor,
    })
}

/// Whether the program's `CTAB` binds the retail region stamp height shader.
///
/// The four binding names are the retail `regionStampHeightFromControlPS` interface upstream keys
/// on (`dataview.rs::patch`); no other program in the pixel cache binds `blitInfo` + `renderTargetInfo0`.
fn is_stamp_program(data: &[u8], frame: &ProgramFrame) -> bool {
    let Some(ctab) = frame.ctab.as_ref().map(|range| &data[range.clone()]) else {
        return false;
    };
    contains(ctab, b"blitInfo\0")
        && contains(ctab, b"controlMap\0")
        && contains(ctab, b"srcMap\0")
        && contains(ctab, b"renderTargetInfo0\0")
}

/// Whether the program's `CTAB` marks it as a contour data-view program.
///
/// The rewritten r7 record strips the `DBUG` comment chain (including its `contourMap` marker)
/// and keeps only the `CTAB` block, so revision classification keys on the two contour binding
/// names (`contourInfo`, `mTextureSize`) that survive the rewrite.
fn is_contour_program(data: &[u8], frame: &ProgramFrame) -> bool {
    let Some(ctab) = frame.ctab.as_ref().map(|range| &data[range.clone()]) else {
        return false;
    };
    contains(ctab, b"contourInfo\0") && contains(ctab, b"mTextureSize\0")
}

/// End offset (exclusive) of one instruction stream, including its `0x0000FFFF` terminator.
///
/// Mirrors the stamp walk upstream uses: opcodes 0, `0x1c`, `0x1d`, `0x27`, `0x2a`, `0x2b`, `0x2c`
/// carry no operand dwords.
fn end_of_instructions(data: &[u8], instructions: usize) -> Result<usize, String> {
    let mut cursor = instructions;
    loop {
        let op = read_u32_le(data, cursor).ok_or("truncated shader instruction stream")?;
        if op == 0xFFFF {
            return Ok(cursor + 4);
        }
        let opcode = op & 0xFFFF;
        let length = ((op >> 24) & 15) as usize;
        let zero_operand = matches!(opcode, 0 | 0x1C | 0x1D | 0x27 | 0x2A | 0x2B | 0x2C);
        if length == 0 && !zero_operand {
            return Err("invalid shader instruction in the pixel cache".into());
        }
        cursor = cursor
            .checked_add((1 + length) * 4)
            .filter(|end| *end <= data.len())
            .ok_or("shader instruction stream overruns the pixel cache")?;
    }
}

/// Rebuild one program in place: version token, original `CTAB`, a zero padding comment, and `body`.
fn rebuild_record(start: usize, end: usize, ctab: &[u8], body: &[u32]) -> Result<Vec<u8>, String> {
    let mut record = Vec::with_capacity(end - start);
    record.extend_from_slice(&0xFFFF_0300_u32.to_le_bytes());
    record.extend_from_slice(ctab);
    let remaining = (end - start)
        .checked_sub(record.len() + body.len() * 4)
        .ok_or("replacement program does not fit its retail slot")?;
    if remaining < 4 || remaining % 4 != 0 || remaining / 4 > 65536 {
        return Err("replacement program does not fit its retail slot".into());
    }
    record.extend_from_slice(&((((remaining / 4 - 1) as u32) << 16) | 0xFFFE).to_le_bytes());
    record.resize(record.len() + remaining - 4, 0);
    for word in body {
        record.extend_from_slice(&word.to_le_bytes());
    }
    if record.len() != end - start {
        return Err("replacement program size mismatch".into());
    }
    Ok(record)
}

/// Parse one contour instruction stream into its individual instruction words.
///
/// Returns the end offset of the stream (terminator included) and the parsed instructions. A
/// truncated stream or a non-control instruction with a zero length fails closed.
fn parse_contour_instructions(
    data: &[u8],
    instructions: usize,
) -> Result<(usize, Vec<Vec<u32>>), String> {
    let mut cursor = instructions;
    let mut parsed: Vec<Vec<u32>> = Vec::new();
    loop {
        let op = read_u32_le(data, cursor).ok_or("truncated contour instruction stream")?;
        if op == 0xFFFF {
            cursor += 4;
            break;
        }
        let length = 1 + ((op >> 24) & 15) as usize;
        if length < 2 {
            return Err("invalid contour instruction in the pixel cache".into());
        }
        let end = cursor
            .checked_add(length * 4)
            .filter(|end| *end <= data.len())
            .ok_or("contour instruction stream overruns the pixel cache")?;
        let mut instruction = Vec::with_capacity(length);
        for at in (cursor..end).step_by(4) {
            instruction.push(
                read_u32_le(data, at).ok_or("truncated contour instruction in the pixel cache")?,
            );
        }
        parsed.push(instruction);
        cursor = end;
    }
    Ok((cursor, parsed))
}

/// Classify one parsed contour instruction stream as retail or rewritten r7 with its UV mode.
///
/// A rewritten stream starts with [`R7_CONTOUR_DEF`], carries exactly one clip (the current
/// [`R7_CONTOUR_CLIP`] or the legacy `±c10.xy * 8` form) and
/// exactly one UV projection: either the preserved [`RETAIL_CONTOUR_UV`]
/// ([`ContourUvMode::RegionUvScaled`]) or the r7 [`R7_CONTOUR_UV`] replacement
/// ([`ContourUvMode::RetailVertexUv`]). Anything else fails closed.
fn classify_contour_program(
    data: &[u8],
    frame: &ProgramFrame,
) -> Result<ContourProgramRevision, String> {
    let (_, instructions) = parse_contour_instructions(data, frame.instructions)?;
    if instructions
        .first()
        .is_none_or(|first| first.as_slice() != R7_CONTOUR_DEF)
    {
        return Ok(ContourProgramRevision::Retail);
    }
    let current_clips = instructions
        .iter()
        .filter(|instruction| instruction.as_slice() == R7_CONTOUR_CLIP)
        .count();
    let legacy_clips = instructions
        .windows(2)
        .filter(|pair| {
            pair[0].as_slice() == &R7_CONTOUR_CLIP_LEGACY[..3]
                && pair[1].as_slice() == &R7_CONTOUR_CLIP_LEGACY[3..]
        })
        .count();
    let clips = current_clips + legacy_clips;
    let region_uv = instructions
        .iter()
        .filter(|instruction| instruction.as_slice() == RETAIL_CONTOUR_UV)
        .count();
    let retail_uv = instructions
        .windows(3)
        .filter(|triple| {
            triple[0].as_slice() == &R7_CONTOUR_UV[..3]
                && triple[1].as_slice() == &R7_CONTOUR_UV[3..8]
                && triple[2].as_slice() == &R7_CONTOUR_UV[8..]
        })
        .count();
    match (clips, region_uv, retail_uv) {
        (1, 1, 0) => Ok(ContourProgramRevision::R7(ContourUvMode::RegionUvScaled)),
        (1, 0, 1) => Ok(ContourProgramRevision::R7(ContourUvMode::RetailVertexUv)),
        _ => Err(format!(
            "unsupported r7 contour instruction contract (clip={clips}, retail_uv={region_uv}, \
             r7_uv={retail_uv})"
        )),
    }
}

/// Rewrite one retail contour instruction stream to the r7 body.
///
/// Returns the end offset of the retail instruction stream and the replacement body words
/// (`DEF` + rewritten instructions + terminator). Mirrors `dataview.rs::patch`'s contour branch:
/// exactly one UV-projection and one clip instruction are replaced, and any use of the reserved
/// `r31` register or the `c218..=c223` constant bank is rejected. Under
/// [`ContourUvMode::RegionUvScaled`] the retail UV-projection instruction is preserved verbatim
/// (still requiring exactly one projection) and only [`R7_CONTOUR_DEF`]/[`R7_CONTOUR_CLIP`] are
/// emitted; under [`ContourUvMode::RetailVertexUv`] it is replaced with [`R7_CONTOUR_UV`].
fn rewrite_contour(
    data: &[u8],
    instructions: usize,
    uv_mode: ContourUvMode,
) -> Result<(usize, Vec<u32>), String> {
    let (cursor, parsed) = parse_contour_instructions(data, instructions)?;
    let mut negative_extent: Vec<u32> = Vec::new();
    for instruction in &parsed {
        if instruction[0] == 0x0500_0051 {
            if (218..=223).contains(&(instruction[1] & 2047)) {
                return Err("reserved contour constant bank c218..=c223 is occupied".into());
            }
            for (component, value) in instruction[2..].iter().enumerate() {
                if *value == (-1024.0_f32).to_bits() {
                    let swizzle = (component as u32) * 0x55;
                    negative_extent.push(0xA000_0000 | (swizzle << 16) | (instruction[1] & 2047));
                }
            }
        } else {
            for token in &instruction[1..] {
                let register_type = ((token >> 28) & 7) | ((token >> 8) & 24);
                if (register_type == 0 && token & 2047 == 31)
                    || (register_type == 2 && (218..=223).contains(&(token & 2047)))
                {
                    return Err("reserved contour register is occupied".into());
                }
            }
        }
    }

    let mut body = Vec::with_capacity(R7_CONTOUR_DEF.len() + parsed.len() + 19);
    body.extend_from_slice(&R7_CONTOUR_DEF);
    let mut projected = 0usize;
    let mut clipped = 0usize;
    for instruction in parsed {
        if instruction.as_slice() == RETAIL_CONTOUR_UV {
            match uv_mode {
                ContourUvMode::RegionUvScaled => body.extend_from_slice(&instruction),
                ContourUvMode::RetailVertexUv => body.extend_from_slice(&R7_CONTOUR_UV),
            }
            projected += 1;
        } else if instruction.len() == 4
            && instruction[0] == 0x0300_0002
            && instruction[1] == 0x8023_0000
            && negative_extent.contains(&instruction[2])
            && instruction[3] == 0x9BE4_0001
        {
            body.extend_from_slice(&R7_CONTOUR_CLIP);
            clipped += 1;
        } else {
            body.extend_from_slice(&instruction);
        }
    }
    if projected != 1 || clipped != 1 {
        return Err(format!(
            "unsupported contour instructions in the pixel cache (uv={projected}, clip={clipped})"
        ));
    }
    body.push(0xFFFF);
    Ok((cursor, body))
}
