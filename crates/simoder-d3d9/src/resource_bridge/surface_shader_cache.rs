#![forbid(unsafe_code)]

//! Compiled `0x40212004` pixel-cache transform and the pinned `ps_3_0` byte image it injects.
//!
//! The pixel cache is the D3D9 program library the game loads for terrain surface work. A custom
//! city needs the `copyControlMapToHeightMap` 740-byte slot replaced with a 4-tap `float32`
//! RG-decoding body plus world-space `controlDecalPS` and lot/overlay UV constants scaled to the
//! city side; [`patch_surface_shader_library`] performs exactly that on a digest-pinned retail
//! payload and fails closed when the verified retail layout or patch counts do not match.
//!
//! The same lane also retargets the **vertex** shader stream that samples the control map: the
//! terrain `vs_3_0` revisions marked `heightMapUV` compute `controlMapUV = worldPosition.xy /
//! 2048.0 + 0.5`, while the control map itself is written at `1 / city_meters` (the
//! `flatteningExpansion` slot). A 2 km-era `1 / 2048` constant therefore paints the roadbed of the
//! wrong world position (the custom-city "ghost" roadbed).
//!
//! The compiled terrain revisions fold that one source literal into a single `DEF` shared with the
//! page-local `gridUV`/`heightMapUV`/`heightMapUVPS` muls (4–26 instruction uses per revision), so
//! the transform must not rewrite the `DEF`: it parks `1 / city_meters` in a spare component **of
//! the register the anchored `mad` already reads** and retargets only that `mad`'s multiplier (the
//! one that writes `TEXCOORD.zw`). A `vs_3_0` instruction may read at most one constant register, so
//! a spare in a different register is not usable here. The pass fails closed unless the payload
//! carries the verified 21 marked revisions, 18 control-map `mad`s and 6 in-place retargets; the
//! other twelve revisions are left retail because this pass is length-preserving. The
//! compiled-shader vertex-cache seam (`RegionSeam::CreateVertexShaderCache`) owns a fresh bytecode
//! buffer and completes them with an inserted `def` carrying both the scale and the `0.5` offset at
//! vertex-shader creation; it is idempotent for the six programs this lane already retargeted.
//!
//! The token walker, the anchored `mad` matcher and the spare-component election are shared with
//! that seam in [`crate::shader_bytecode`], so there is one implementation of the terrain
//! control-map layout.
//!
//! Provenance: ported from `Simoder-OpenSCP` (`crates/sc-map/src/runtime_targets.rs`,
//! `STOCK_COPY_CONTROL_INSNS`, `PATCHED_COPY_CONTROL_INSNS`, and `patch_shader_library`, merged at
//! local commit `ee140d46`); the evidence is in
//! `docs/re/map-road-crash-and-controlmap-rg-wrap-20261202.md`. The vertex pass is Simoder-local:
//! its evidence is recorded with the `simoder-d3d9` surface lane (see
//! `docs/architecture/region-engine.md`, "Compiled surface resources").
//!
//! This pass covers the control-map height readback, the decal, the lot/overlay UV programs and the
//! terrain control-map vertex-shader UV scale. The r7 far-LOD region stamp and contour programs are
//! a separate, later pass applied by the surface lane (`surface_terrain_lod`); this module never
//! touches those programs.
//!
//! The mount transform also retargets the compiled **ground-decal** vertex family: the nine cached
//! lot/bridge ground revisions whose `topDownUV = worldPosition.xy / 2048 + 0.5` feeds the ground
//! decal and lot/overlay pixel programs sampling the combined surface family. Their anchored `mad`
//! is pointed at the reserved `c254` register (`c254.x` scale, `c254.y` `0.5`) and the host uploads
//! `1 / city_meters` there in the same `SetVertexShaderConstantF` call that fills `c255`
//! The length-preserving rule, the fail-closed counts
//! the one-constant-register legality check are shared with the terrain pass.

use super::surface_targets::{contains, read_be_u32, read_u32_le};
use crate::shader_bytecode::{
    SpareUniformPatch, comment_chain_end, control_map_mads, ground_uv_anchors, ground_uv_mads,
    ground_uv_retargeted, instructions_from, patch_control_map_to_spare_uniform,
    patch_ground_uv_to_spare_uniform, spare_uniform_retargeted,
};
// Re-exported for the module's own unit tests, which pin the verified `vs_3_0` header and the
// retail control-map scale without duplicating the shared module's constants.
use crate::region_engine::shader_ps30::copy_control_map_instruction_bytes;
pub(crate) use crate::shader_bytecode::{INV_2048_BITS, VS_3_0_PROGRAM_HEADER};

/// Retail `copyControlMapToHeightMap` instruction body (`def c0 .. end`, 120 bytes).
///
/// Ported byte-for-byte from `Simoder-OpenSCP`
/// (`crates/sc-map/src/runtime_targets.rs::STOCK_COPY_CONTROL_INSNS`); the 740-byte retail
/// pixel-cache slot is located by this unique body before it is replaced. Exposed so offline
/// fixtures and audits can construct or recognize the verified retail revision; the substitution
/// payload itself stays private to [`patch_surface_shader_library`].
#[rustfmt::skip]
pub const RETAIL_COPY_CONTROL_INSTRUCTIONS: [u8; 120] = [
    0x51, 0x00, 0x00, 0x05, 0x00, 0x00, 0x0F, 0xA0, 0x81, 0x80, 0x80, 0x3B, 0x00, 0x00, 0x80, 0x39,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x02, 0x05, 0x00, 0x00, 0x80,
    0x00, 0x00, 0x23, 0x90, 0x1F, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x90, 0x0E, 0x08, 0x0F, 0xA0,
    0x42, 0x00, 0x00, 0x03, 0x00, 0x00, 0x2F, 0x80, 0x00, 0x00, 0xE4, 0x90, 0x0E, 0x08, 0xE4, 0xA0,
    0x04, 0x00, 0x00, 0x04, 0x00, 0x00, 0x21, 0x80, 0x00, 0x00, 0x55, 0x80, 0x00, 0x00, 0x00, 0xA0,
    0x00, 0x00, 0x00, 0x80, 0x04, 0x00, 0x00, 0x04, 0x00, 0x08, 0x21, 0x80, 0x00, 0x00, 0xAA, 0x80,
    0x00, 0x00, 0x55, 0xA1, 0x00, 0x00, 0x00, 0x80, 0x01, 0x00, 0x00, 0x02, 0x00, 0x08, 0x2E, 0x80,
    0x00, 0x00, 0xAA, 0xA0, 0xFF, 0xFF, 0x00, 0x00,
];

const SHADER_LIBRARY_SLOT_SIZE: usize = 740;
const SHADER_LIBRARY_CTAB_SIZE: usize = 148;

/// Number of `heightMapUV` `vs_3_0` revisions a verified retail pixel cache must carry.
///
/// Measured on all four retail `0x40212004` quality instances of SimCity `10.3.6.0`: each payload
/// frames 1693–1700 `vs_3_0` programs and 21 of them carry the terrain `heightMapUV` debug marker.
/// Any other count rejects the payload instead of shipping a partial read side.
const TERRAIN_VERTEX_REVISION_COUNT: usize = 21;

/// Number of world-position control-map `mad` instructions across the 21 marked revisions.
///
/// The compiled terrain family shares one `DEF 1 / 2048` between the page-local
/// `gridUV`/`heightMapUV`/`heightMapUVPS` muls and the world-space `controlMapUV`; only the
/// instruction that feeds the worldPosition register (and writes the `TEXCOORD.zw` output) may be
/// retargeted. Three of the 21 marked revisions only compute page-local UVs and carry no such
/// instruction, so every verified payload frames exactly 18.
const TERRAIN_CONTROL_MAP_MAD_COUNT: usize = 18;

/// Number of control-map `mad` instructions retargeted at the reserved spare-uniform register.
///
/// Every one of the eighteen world-position multipliers is retargeted to the single reserved
/// constant register (`c255.x` scale, `c255.y` offset on the host upload side), so the mount pass no
/// longer depends on an unread component of the anchored `mad`'s own register: a `vs_3_0`
/// instruction may read at most one constant register (D3D9 `D3DERR_INVALIDCALL`, D3DX `X5752`),
/// and both operands now read [`crate::shader_bytecode::SPARE_UNIFORM_REGISTER`].
const TERRAIN_CONTROL_MAP_RETARGET_COUNT: usize = 18;

/// Number of compiled ground/lot vertex programs that carry a retail world→UV anchor.
///
/// Measured over the four retail `0x40212004` quality payloads: each frames exactly nine
/// `vs_3_0` programs whose single anchored instruction is
/// `mad oT#.xy, <world>.xyxy, cInv, cHalf` with the retail `1 / 2048` multiplier and its `0.5`
/// partner in one constant register. They are the three lot/bridge ground vertex revisions
/// (`lotInstanceInfo`, `flatteningExpansion`, `HeightMapVS` markers) cached three times each for
/// the pass variants; their `topDownUV` feeds the ground decal and lot/overlay pixel family that
/// samples `combinedEcoMapRT`/`combinedContourMapRT`.
const GROUND_DECAL_PROGRAM_COUNT: usize = 9;

/// Number of world→UV multipliers the compiled ground-decal family carries (one per program).
const GROUND_DECAL_ANCHOR_COUNT: usize = 9;

// The neutral 4-tap `float32` RG-decode `copyControlMapToHeightMap` body is owned by
// `region_engine::shader_ps30` (`copy_control_map_instruction_bytes`) so the pixel-cache lane and
// the runtime-compiled `CreatePixelShaderCache`/`d3dxCompileShader` detour ship the same body,
// parameterised for the active control side (4096 at 8 km, 8192 at 16 km) with `def c2.z = 0.0`
// (neutral road weight; no `1 + 7*B` fill bleed at bridge-ramp junctions) and the `s14` RG decode.
/// Patch a compiled `0x40212004` pixel-cache for a `city_meters` wide city.
///
/// This is the mount-independent transform: it always applies the terrain spare-uniform retarget
/// and exists for offline tests and for callers that have already guaranteed the host upload. The
/// live mount path uses `patch_surface_shader_library_for_mount`, which fails soft on the terrain
/// retarget when the host cannot upload the spare uniform for the active city.
///
/// Replaces the 740-byte `copyControlMapToHeightMap` `ps_3_0` slot with the 4-tap `float32`
/// variant (preserving the retail `CTAB` comment), rewrites the single `controlDecalPS`
/// world-to-UV scale from `1 / 2048` to `1 / city_meters` (and its clip half-extent from `1024` to
/// `city_meters / 2`), rewrites the twelve lot/overlay `heightMapUV`/`topDownUV` `1 / 2048`
/// constants, and retargets **every** terrain `vs_3_0` revision's world-position control-map
/// multiplier (21 `heightMapUV` revisions, 18 anchored `mad`s) at the reserved spare-uniform
/// register `c255`: `mad oT#.zw, r#.xyxy, c255.x, c255.y`. The host uploads `c255.x = 1 /
/// city_meters` and `c255.y = 0.5` once per city scope; the shared `1 / 2048` `DEF` that the
/// page-local UVs also read stays untouched and no `def` is inserted.
///
/// The result is length-preserving and the input is never mutated; the caller mounts the returned
/// buffer only when every pass and every verified count succeeded.
///
/// # Errors
///
/// Rejects the vanilla `2048 m` side, a pixel cache without exactly one stock
/// `copyControlMapToHeightMap` slot, a malformed comment chain, an unexpected `controlDecalPS`
/// layout, any decal/lot-UV patch count other than upstream's verified `1`/`12`, and a vertex pass
/// that does not carry exactly 21 marked revisions and 18 world-position control-map multipliers
/// (so an already-patched payload is rejected instead of being transformed twice).
pub fn patch_surface_shader_library(source: &[u8], city_meters: u32) -> Result<Vec<u8>, String> {
    patch_surface_shader_library_inner(source, city_meters, 2048, true).map(|(data, _)| data)
}

/// Mount-independent pixel-cache transform with an explicit `controlMapRT` texel side (`2048`,
/// `4096`, `8192`) for the neutral 4-tap RG-decode `copyControlMapToHeightMap` body.
pub fn patch_surface_shader_library_with_control_side(
    source: &[u8],
    city_meters: u32,
    control_rt_side: u32,
) -> Result<Vec<u8>, String> {
    patch_surface_shader_library_inner(source, city_meters, control_rt_side, true)
        .map(|(data, _)| data)
}

/// Patch a compiled pixel cache for a live mount, gated on the spare-uniform upload being ready.
///
/// Sizes the neutral 4-tap RG-decode `copyControlMapToHeightMap` texel step (`c0.x`, `c0.w`, `c2.x`) to the active
/// `control_rt_side` (`2048`, `4096`, `8192`) so `4096²` `controlMapRT` targets are sampled at
/// exact 1-texel precision rather than 2-texel stride.
///
/// The terrain retarget is applied only when the host has uploaded the reserved constant for the
/// city being mounted: a patched program that reads `c255` while the device still holds the
/// retail/zero value would collapse every control-map UV, which is strictly worse than the
/// unpatched "ghost". When the upload is unavailable the decal/lot/copy passes still run and the
/// terrain multipliers stay retail; the decision is logged as `REGION_UV skipped`.
///
/// Returns the patched pixel cache together with the terrain pass
/// [`SpareUniformOutcome`], which the surface gateway turns into the matching
/// [`super::surface_terrain_lod::ContourUvMode`] (`Patched` → `RegionUvScaled`,
/// `Skipped` → `RetailVertexUv`).
pub(crate) fn patch_surface_shader_library_for_mount(
    source: &[u8],
    city_meters: u32,
    control_rt_side: u32,
) -> Result<(Vec<u8>, SpareUniformOutcome), String> {
    patch_surface_shader_library_inner(
        source,
        city_meters,
        control_rt_side,
        mount_spare_upload_ready(city_meters),
    )
}

/// Whether the live host may retarget terrain programs at the reserved register.
///
/// The x86 release build consults the uploader's ledger; host builds default to `true` so the
/// offline transform tests exercise the shipped retarget (the upload ledger is Windows-only).
fn mount_spare_upload_ready(city_meters: u32) -> bool {
    #[cfg(all(windows, target_arch = "x86", not(test)))]
    {
        crate::region_engine::region_uv::spare_uniform_ready(city_meters)
    }
    #[cfg(not(all(windows, target_arch = "x86", not(test))))]
    {
        let _ = city_meters;
        true
    }
}

/// The shared pixel-cache transform behind the public and mount-gated entry points.
fn patch_surface_shader_library_inner(
    source: &[u8],
    city_meters: u32,
    control_rt_side: u32,
    spare_upload_ready: bool,
) -> Result<(Vec<u8>, SpareUniformOutcome), String> {
    if city_meters <= 2048 {
        return Err(format!(
            "compiled shader-library substitution requires a custom city side above 2048 m; got \
             {city_meters} m"
        ));
    }
    let mut data = source.to_vec();

    let copy_hits: Vec<usize> = data
        .windows(RETAIL_COPY_CONTROL_INSTRUCTIONS.len())
        .enumerate()
        .filter_map(|(index, window)| (window == RETAIL_COPY_CONTROL_INSTRUCTIONS).then_some(index))
        .collect();
    if copy_hits.len() != 1 {
        return Err(format!(
            "expected exactly one stock copyControlMapToHeightMap body, found {}",
            copy_hits.len()
        ));
    }
    let insn_at = copy_hits[0];
    let slot_end = insn_at + RETAIL_COPY_CONTROL_INSTRUCTIONS.len();
    let slot_start = slot_end
        .checked_sub(SHADER_LIBRARY_SLOT_SIZE)
        .filter(|start| *start >= 4)
        .ok_or("truncated copyControlMapToHeightMap shader record")?;
    if read_be_u32(&data, slot_start - 4)? as usize != SHADER_LIBRARY_SLOT_SIZE
        || data.get(slot_start..slot_start + 4) != Some(&[0x00, 0x03, 0xFF, 0xFF])
    {
        return Err("unexpected copyControlMapToHeightMap container header".into());
    }

    let mut cursor = slot_start + 4;
    let mut ctab_range = None;
    while cursor < insn_at {
        let token = read_u32_le(&data, cursor).ok_or("truncated comment block in pixel cache")?;
        if (token & 0xFFFF) != 0xFFFE {
            return Err("malformed comment block in copyControlMapToHeightMap".into());
        }
        let step = 4 * (1 + (token >> 16) as usize);
        let end = cursor
            .checked_add(step)
            .filter(|end| *end <= data.len())
            .ok_or("comment block in copyControlMapToHeightMap overruns the pixel cache")?;
        if end <= insn_at && data.get(cursor + 4..cursor + 8) == Some(b"CTAB") {
            ctab_range = Some(cursor..end);
        }
        cursor = end;
    }
    let ctab = data
        .get(ctab_range.ok_or("missing CTAB in copyControlMapToHeightMap")?)
        .ok_or("CTAB range in copyControlMapToHeightMap is invalid")?;
    if ctab.len() != SHADER_LIBRARY_CTAB_SIZE {
        return Err("unexpected copyControlMapToHeightMap CTAB size".into());
    }

    // One body owner (`region_engine::shader_ps30`): `def c0 = control_rt_side, -0.5, 0.5,
    // 1/control_rt_side`, `def c1` = RG decode, `def c2 = 1/control_rt_side, 0.0, 0.0, 1.0` with
    // the neutral `c2.z = 0.0` road weight (`1 + 0*B`); exact texel step for 4096/8192.
    let copy_insns = copy_control_map_instruction_bytes(control_rt_side);

    let mut replacement = Vec::with_capacity(SHADER_LIBRARY_SLOT_SIZE);
    replacement.extend_from_slice(&[0x00, 0x03, 0xFF, 0xFF]);
    replacement.extend_from_slice(&0x0003_FFFE_u32.to_le_bytes());
    replacement.extend_from_slice(b"CCM4\0\0\0\0\0\0\0\0");
    replacement.extend_from_slice(ctab);
    replacement.extend_from_slice(&copy_insns);
    if replacement.len() != SHADER_LIBRARY_SLOT_SIZE {
        return Err("copyControlMapToHeightMap replacement size mismatch".into());
    }
    data[slot_start..slot_end].copy_from_slice(&replacement);

    // Developer-only probe: a disabled family keeps its retail `1 / 2048` literals.
    let decal_enabled = !crate::region_engine::layer_probe::disabled(
        crate::region_engine::layer_probe::LayerFamily::DecalUv,
    );
    let lot_enabled = !crate::region_engine::layer_probe::disabled(
        crate::region_engine::layer_probe::LayerFamily::LotUv,
    );
    let (decal_patched, lot_uv_patched) =
        patch_compiled_uv_literals(&mut data, city_meters, decal_enabled, lot_enabled)?;
    let terrain = patch_terrain_control_map_uvs(&mut data, spare_upload_ready, city_meters)?;
    let ground = patch_ground_decal_uvs(&mut data, spare_upload_ready, city_meters)?;
    log_mount_families(city_meters, terrain, ground, decal_patched, lot_uv_patched);
    Ok((data, terrain))
}

/// Rewrite the compiled `controlDecalPS` world→UV/clip literals and the twelve lot/overlay
/// `1 / 2048` constants, honoring the `decal-uv`/`lot-uv` switches.
///
/// Returns `(decal_patched, lot_uv_patched)` after the verified upstream counts (`1`/`12`, or
/// `0` for a disabled family). Split from [`patch_surface_shader_library_inner`] so the disabled
/// branches are unit-testable without a full compiled vertex cache.
fn patch_compiled_uv_literals(
    data: &mut [u8],
    city_meters: u32,
    decal_enabled: bool,
    lot_enabled: bool,
) -> Result<(usize, usize), String> {
    let inv_2048 = (1.0_f32 / 2048.0).to_le_bytes();
    let inv_city = (1.0_f32 / city_meters as f32).to_le_bytes();
    let half_city = ((city_meters / 2) as f32).to_le_bytes();
    let mut decal_patched = 0usize;
    let mut lot_uv_patched = 0usize;

    let mut pos = 0usize;
    while pos + 12 <= data.len() {
        let Some(relative) = data[pos..]
            .windows(6)
            .position(|window| window == [0x00, 0x03, 0xFF, 0xFF, 0xFE, 0xFF])
        else {
            break;
        };
        let program = pos + relative;
        pos = program + 4;
        if program + 12 > data.len() || data.get(program + 8..program + 12) != Some(b"DBUG") {
            continue;
        }
        let Some(instruction) = comment_chain_end(data, program + 4) else {
            continue;
        };
        if instruction + 24 > data.len() {
            continue;
        }
        let comments = &data[program + 4..instruction];

        let has_control_decal =
            contains(comments, b"controlMapTex") && contains(comments, b"cameraToWorld");
        if has_control_decal {
            if !decal_enabled {
                continue;
            }
            let layout_ok = instruction + 0x150 <= data.len()
                && read_u32_le(data, instruction) == Some(0x0500_0051)
                && read_u32_le(data, instruction + 4) == Some(0xA00F_0001)
                && data.get(instruction + 8..instruction + 12) == Some(inv_2048.as_slice())
                && read_u32_le(data, instruction + 0x0C) == Some(0.5_f32.to_bits())
                && read_u32_le(data, instruction + 0x20) == Some(0.5_f32.to_bits())
                && read_u32_le(data, instruction + 0x98) == Some(0xA000_0002)
                && read_u32_le(data, instruction + 0x14C) == Some(0xA0AA_0003);
            if !layout_ok {
                return Err("unexpected controlDecalPS layout".into());
            }
            data[instruction + 0x98..instruction + 0x9C]
                .copy_from_slice(&0xA055_0001_u32.to_le_bytes());
            data[instruction + 0x20..instruction + 0x24].copy_from_slice(&half_city);
            data[instruction + 0x14C..instruction + 0x150]
                .copy_from_slice(&0xA000_0002_u32.to_le_bytes());
            data[instruction + 8..instruction + 12].copy_from_slice(&inv_city);
            decal_patched += 1;
            continue;
        }

        let has_uv_symbol = contains(comments, b"heightMapUV") || contains(comments, b"topDownUV");
        if has_uv_symbol && lot_enabled {
            let mut def = instruction;
            while def + 24 <= data.len() && read_u32_le(data, def) == Some(0x0500_0051) {
                for component in 0..4 {
                    let at = def + 8 + component * 4;
                    if data.get(at..at + 4) == Some(inv_2048.as_slice()) {
                        data[at..at + 4].copy_from_slice(&inv_city);
                        lot_uv_patched += 1;
                    }
                }
                def += 24;
            }
        }
    }

    let expected_decal = usize::from(decal_enabled);
    let expected_lot = if lot_enabled { 12 } else { 0 };
    if decal_patched != expected_decal || lot_uv_patched != expected_lot {
        return Err(format!(
            "unexpected shader UV patch counts (decal={decal_patched}/{expected_decal}, lot_uv={lot_uv_patched}/{expected_lot})"
        ));
    }
    Ok((decal_patched, lot_uv_patched))
}

/// Emit the one bounded mount line naming every family the lane mounted and its register/component.
///
/// The probe build consumes `REGION_UV mounted` to prove the lane actually ran: `terrain` is the
/// count of retargeted world-position control-map `mad`s (or `0/<anchors>-retail` when the upload
/// was unavailable), `billboard:runtime` names the D3DX-authored program that reads `c255.z`/`c255.w`
/// at draw time, and `decal`/`lot-uv` are the rewritten literal counts.
fn log_mount_families(
    city_meters: u32,
    terrain: SpareUniformOutcome,
    ground: SpareUniformOutcome,
    decal: usize,
    lot_uv: usize,
) {
    let terrain_text = match terrain {
        SpareUniformOutcome::Patched(count) => format!("terrain:{count}"),
        SpareUniformOutcome::Skipped { anchors, .. } => {
            format!("terrain:0/{anchors}-retail")
        }
    };
    let ground_text = match ground {
        SpareUniformOutcome::Patched(count) => format!("ground-decal:{count}"),
        SpareUniformOutcome::Skipped { anchors, .. } => {
            format!("ground-decal:0/{anchors}-retail")
        }
    };
    let families = mount_families_text(&terrain_text, &ground_text, decal, lot_uv);
    #[cfg(all(windows, not(test)))]
    {
        crate::win32_loader::emit_log(
            simoder_core::LogLevel::Info,
            simoder_core::LogSourceType::Loader,
            "simoder.region",
            &format!(
                "REGION_UV mounted side={city_meters} families={families} registers=c255.x/y/z/w"
            ),
        );
        crate::win32_loader::emit_log(
            simoder_core::LogLevel::Info,
            simoder_core::LogSourceType::Loader,
            "simoder.region",
            &region_paths_unavailable_line(city_meters),
        );
    }
    #[cfg(not(all(windows, not(test))))]
    let _ = (city_meters, families);
}

/// Family label of the `regionCityRoads` consumer lane in the mount and `REGION_UV` lines.
pub(crate) const REGION_PATHS_FAMILY: &str = "region-paths";

/// Fail-closed reason the `region-paths` family reports while no consumer program is anchored.
///
/// The layer name `regionCityRoads` occurs only inside the runtime RenderScript graphs
/// (`0x40212005`, `0x40212015`), which bind the mask by resource id (`0x9AB28805`) to whole passes
/// (`RenderGlobalShadows`, `regionCityTopDownTexture`, `regionDecals`). No `vs_3_0` or `ps_3_0`
/// program of the digest-pinned `0x40212004` library names it, and the framed `1 / 2048`
/// `DEF`/literal inventory is explained by the terrain, decal and lot/overlay families. Patching a
/// guessed program would corrupt an unrelated family, so the lane reports the family unavailable
/// and leaves every program retail until an approved inventory names the consumer instruction.
pub(crate) const REGION_PATHS_UNAVAILABLE_REASON: &str = "no-shader-def-anchor";

/// One mount-line families list, including the fail-closed `region-paths` status.
///
/// Pure so the offline tests can pin the shipped text without a Windows logger target.
fn mount_families_text(
    terrain_text: &str,
    ground_text: &str,
    decal: usize,
    lot_uv: usize,
) -> String {
    format!(
        "{terrain_text},{ground_text},billboard:runtime,decal:{decal},lot-uv:{lot_uv},\
         {REGION_PATHS_FAMILY}:unavailable"
    )
}

/// The one targeted `REGION_UV region-paths=…` decision line for the mounted custom city.
fn region_paths_unavailable_line(city_meters: u32) -> String {
    format!(
        "REGION_UV {REGION_PATHS_FAMILY}=unavailable side={city_meters} reason={REGION_PATHS_UNAVAILABLE_REASON}"
    )
}

/// One framed `vs_3_0` revision carrying the terrain `heightMapUV` debug marker.
struct TerrainVertexRevision {
    /// Offset of the `vs_3_0` version token (`00 03 FE FF`).
    program: usize,
    /// Offset of the first instruction token after the comment chain.
    instruction: usize,
}

/// Walk every `vs_3_0` program and keep the revisions whose comment chain names `heightMapUV`.
///
/// The walk mirrors the `ps_3_0` scan in [`patch_surface_shader_library`]: the version-token
/// anchor must be followed by a `DBUG` comment chain that parses cleanly to an instruction stream.
/// A malformed or truncated program is skipped, and the fail-closed revision count in
/// [`patch_terrain_control_map_uvs`] then rejects the payload if a terrain revision could not be
/// framed.
fn terrain_vertex_revisions(data: &[u8]) -> Vec<TerrainVertexRevision> {
    let mut revisions = Vec::new();
    let mut pos = 0usize;
    while pos + VS_3_0_PROGRAM_HEADER.len() <= data.len() {
        let Some(relative) = data[pos..]
            .windows(VS_3_0_PROGRAM_HEADER.len())
            .position(|window| window == VS_3_0_PROGRAM_HEADER)
        else {
            break;
        };
        let program = pos + relative;
        pos = program + 4;
        if program + 12 > data.len() || data.get(program + 8..program + 12) != Some(b"DBUG") {
            continue;
        }
        let Some(instruction) = comment_chain_end(data, program + 4) else {
            continue;
        };
        if instruction + 12 > data.len() {
            continue;
        }
        if !contains(&data[program + 4..instruction], b"heightMapUV") {
            continue;
        }
        revisions.push(TerrainVertexRevision {
            program,
            instruction,
        });
    }
    revisions
}

/// One framed compiled `vs_3_0` ground/lot revision carrying a world→UV anchor.
struct GroundVertexRevision {
    /// Offset of the `vs_3_0` version token (`00 03 FE FF`).
    program: usize,
    /// Declared program length (big-endian word before the version token).
    length: usize,
    /// Retail (`1 / 2048` + `0.5`) world→UV multipliers in this revision.
    retail_anchors: usize,
    /// Multipliers that already read the reserved ground register.
    patched_anchors: usize,
}

/// Walk every `vs_3_0` program and keep the revisions that carry a ground/lot world→UV anchor.
///
/// The walk mirrors [`terrain_vertex_revisions`] but keys on the anchor content instead of the
/// `heightMapUV` marker: the compiled ground/lot family (`lotInstanceInfo`, `flatteningExpansion`,
/// `HeightMapVS` revisions) has no terrain marker, and the anchor shape
/// (`mad oT#.xy, <world>.xyxy, cInv, cHalf`, `1 / 2048` + `0.5`) is what selects it. A revision
/// whose declared length does not frame exactly one `END` token is rejected instead of guessed.
fn ground_decal_revisions(data: &[u8]) -> Result<Vec<GroundVertexRevision>, String> {
    let mut revisions = Vec::new();
    let mut pos = 0usize;
    while pos + VS_3_0_PROGRAM_HEADER.len() <= data.len() {
        let Some(relative) = data[pos..]
            .windows(VS_3_0_PROGRAM_HEADER.len())
            .position(|window| window == VS_3_0_PROGRAM_HEADER)
        else {
            break;
        };
        let program = pos + relative;
        pos = program + 4;
        if program + 12 > data.len() || data.get(program + 8..program + 12) != Some(b"DBUG") {
            continue;
        }
        let Some(instruction) = comment_chain_end(data, program + 4) else {
            continue;
        };
        let Some(length) = program
            .checked_sub(4)
            .and_then(|at| read_be_u32(data, at).ok())
            .map(|length| length as usize)
        else {
            continue;
        };
        let Some(end) = program.checked_add(length).filter(|end| *end <= data.len()) else {
            continue;
        };
        let framed = &data[program..end];
        // The payload also contains vertex programs with control-flow tokens this analyser does
        // not need; a candidate that cannot be framed is not part of the ground-decal family. The
        // pinned anchor count is the fail-closed gate, so a corrupted ground revision either loses
        // its anchor (count drift -> error) or still parses and is retargeted.
        let Ok((instructions, instruction_end)) =
            instructions_from(framed, instruction.saturating_sub(program))
        else {
            continue;
        };
        if instruction_end + 4 != length {
            continue;
        }
        let retail_anchors = ground_uv_mads(framed, &instructions).len();
        let patched_anchors = ground_uv_anchors(&instructions).len();
        if retail_anchors + patched_anchors == 0 {
            continue;
        }
        revisions.push(GroundVertexRevision {
            program,
            length,
            retail_anchors,
            patched_anchors,
        });
    }
    Ok(revisions)
}

/// What one mount-time spare-uniform pass did with its compiled vertex programs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SpareUniformOutcome {
    /// Every anchored world-position multiplier now reads the reserved register.
    Patched(usize),
    /// The upload is unavailable for this city, so every multiplier stays retail.
    Skipped {
        /// Number of retail anchors the payload carries (the count the patch would have retargeted).
        anchors: usize,
        /// Stable diagnostic for the `REGION_UV skipped` line.
        reason: &'static str,
    },
}

/// Backwards-compatible alias the terrain tests pin.
#[cfg(test)]
pub(crate) type TerrainSpareUniformOutcome = SpareUniformOutcome;

/// Retarget the terrain control-map UV scale in every verified `heightMapUV` vertex-shader revision.
///
/// Each retarget points the revision's world-position `mad` at the reserved spare-uniform register
/// (`c255.x` scale, `c255.y` offset) and leaves the shared `1 / 2048` `DEF`, the page-local UVs and
/// every program length untouched. The plan is validated in full — revision and anchor counts,
/// per-program retrofits and `vs_3_0` legality — before the first write, so a rejected payload is
/// left untouched.
///
/// # Errors
///
/// Fails closed unless the payload carries exactly [`TERRAIN_VERTEX_REVISION_COUNT`] marked
/// revisions and exactly [`TERRAIN_CONTROL_MAP_MAD_COUNT`] retail world-position multipliers, and
/// rejects an already-spare-uniform payload instead of applying the transform twice. A malformed
/// revision, a reserved-register collision inside a program, or an illegal retarget also fails.
///
/// # Idempotency
///
/// A second application is detected per program (the anchored `mad` already reads `c255`) and
/// rejected before any byte is written; the mount lane never mounts a doubly-patched payload.
fn patch_terrain_control_map_uvs(
    data: &mut [u8],
    spare_upload_ready: bool,
    city_meters: u32,
) -> Result<SpareUniformOutcome, String> {
    let revisions = terrain_vertex_revisions(data);
    if revisions.len() != TERRAIN_VERTEX_REVISION_COUNT {
        return Err(format!(
            "expected exactly {TERRAIN_VERTEX_REVISION_COUNT} heightMapUV vs_3_0 revisions, found {}",
            revisions.len()
        ));
    }
    let mut ranges = Vec::with_capacity(TERRAIN_VERTEX_REVISION_COUNT);
    let mut control_mads = 0usize;
    for revision in &revisions {
        let length = revision
            .program
            .checked_sub(4)
            .and_then(|at| read_be_u32(data, at).ok())
            .map(|length| length as usize)
            .ok_or_else(|| {
                format!(
                    "vs_3_0 program 0x{:08X} has no framed declared length",
                    revision.program
                )
            })?;
        let end = revision
            .program
            .checked_add(length)
            .filter(|end| *end <= data.len())
            .ok_or_else(|| {
                format!(
                    "vs_3_0 program 0x{:08X} with declared length {length} overruns the pixel cache",
                    revision.program
                )
            })?;
        let program = &data[revision.program..end];
        if spare_uniform_retargeted(program)? {
            return Err(format!(
                "compiled pixel cache already carries the spare-uniform retarget (vs_3_0 program \
                 0x{:08X}); refusing to apply the terrain scale twice",
                revision.program
            ));
        }
        let (instructions, instruction_end) = instructions_from(
            program,
            revision.instruction.saturating_sub(revision.program),
        )
        .map_err(|error| format!("{error} (vs_3_0 program 0x{:08X})", revision.program))?;
        if instruction_end + 4 != length {
            return Err(format!(
                "vs_3_0 program 0x{:08X} END token does not terminate its {length}-byte declared \
                 program",
                revision.program
            ));
        }
        let anchors: Vec<_> = control_map_mads(program, &instructions)?
            .into_iter()
            .filter(|mad| mad.multiplier_value == Some(INV_2048_BITS))
            .collect();
        if anchors.len() > 1 {
            return Err(format!(
                "expected at most one world-position control-map multiplier in vs_3_0 program \
                 0x{:08X}, found {}",
                revision.program,
                anchors.len()
            ));
        }
        control_mads += anchors.len();
        // Only the eighteen anchored revisions are retargeted; the three page-local-only terrain
        // revisions stay retail and are not part of the apply plan.
        if anchors.len() == 1 {
            ranges.push((revision.program, length));
        }
    }
    if control_mads != TERRAIN_CONTROL_MAP_MAD_COUNT {
        return Err(format!(
            "expected exactly {TERRAIN_CONTROL_MAP_MAD_COUNT} world-position control-map \
             multipliers in the heightMapUV vs_3_0 revisions, found {control_mads}"
        ));
    }
    if !spare_upload_ready {
        log_spare_uniform_skipped(city_meters, "spare-uniform-upload-unavailable");
        return Ok(SpareUniformOutcome::Skipped {
            anchors: control_mads,
            reason: "spare-uniform-upload-unavailable",
        });
    }
    let mut patched = 0usize;
    for (program, length) in ranges {
        let retarget = patch_control_map_to_spare_uniform(&mut data[program..program + length])
            .map_err(|error| format!("{error} (vs_3_0 program 0x{program:08X})"))?;
        match retarget {
            SpareUniformPatch::Patched => patched += 1,
            SpareUniformPatch::NotApplicable => {
                return Err(format!(
                    "vs_3_0 program 0x{program:08X} lost its retail control-map anchor during the \
                     spare-uniform retarget"
                ));
            }
            SpareUniformPatch::AlreadyPatched => {
                return Err(format!(
                    "vs_3_0 program 0x{program:08X} is already spare-uniform retargeted; refusing \
                     to apply the terrain scale twice"
                ));
            }
        }
    }
    if patched != TERRAIN_CONTROL_MAP_RETARGET_COUNT {
        return Err(format!(
            "expected exactly {TERRAIN_CONTROL_MAP_RETARGET_COUNT} spare-uniform retargets, found \
             {patched}"
        ));
    }
    Ok(SpareUniformOutcome::Patched(patched))
}

/// Retarget the compiled ground/lot world→UV scale at the reserved ground register.
///
/// The compiled ground-decal family is the lot/bridge ground vertex revisions that write
/// `topDownUV = worldPosition.xy * (1 / 2048) + 0.5` for the ground decal and lot/overlay pixel
/// programs sampling `combinedEcoMapRT`/`combinedContourMapRT` and the lot overlay/detail maps. On a
/// `side_meters` city the retail `1 / 2048` magnifies that content by `side / 2048`; the retarget
/// points the anchored `mad`'s two constant operands at `c254.x` (scale) and `c254.y` (`0.5`), the
/// host uploads `1 / city_meters` there once per city scope, and the program length and the retail
/// `1 / 2048` `DEF` are untouched.
///
/// # Errors
///
/// Fails closed unless the payload carries exactly [`GROUND_DECAL_PROGRAM_COUNT`] anchored programs
/// with exactly one retail multiplier each ([`GROUND_DECAL_ANCHOR_COUNT`] total), and rejects an
/// already-retargeted payload instead of applying the transform twice. A malformed revision, a
/// reserved-register collision or an illegal retarget also fails.
///
/// # Idempotency
///
/// A second application is detected per program (the anchored `mad` already reads `c254`) before any
/// byte is written, so the mount lane never mounts a doubly-patched payload.
fn patch_ground_decal_uvs(
    data: &mut [u8],
    spare_upload_ready: bool,
    city_meters: u32,
) -> Result<SpareUniformOutcome, String> {
    let revisions = ground_decal_revisions(data)?;
    if revisions.len() != GROUND_DECAL_PROGRAM_COUNT {
        return Err(format!(
            "expected exactly {GROUND_DECAL_PROGRAM_COUNT} ground-decal vs_3_0 revisions, found {}",
            revisions.len()
        ));
    }
    let mut anchors = 0usize;
    for revision in &revisions {
        if revision.patched_anchors > 0 {
            return Err(format!(
                "compiled pixel cache already carries the ground-decal retarget (vs_3_0 program \
                 0x{:08X}); refusing to apply the ground UV scale twice",
                revision.program
            ));
        }
        if revision.retail_anchors != 1 {
            return Err(format!(
                "expected exactly one ground-decal world-to-UV multiplier in vs_3_0 program \
                 0x{:08X}, found {}",
                revision.program, revision.retail_anchors
            ));
        }
        anchors += revision.retail_anchors;
    }
    if anchors != GROUND_DECAL_ANCHOR_COUNT {
        return Err(format!(
            "expected exactly {GROUND_DECAL_ANCHOR_COUNT} ground-decal world-to-UV multipliers, \
             found {anchors}"
        ));
    }
    if !spare_upload_ready {
        log_spare_uniform_skipped(city_meters, "ground-decal-upload-unavailable");
        return Ok(SpareUniformOutcome::Skipped {
            anchors,
            reason: "ground-decal-upload-unavailable",
        });
    }
    let mut patched = 0usize;
    for revision in &revisions {
        let range = revision.program..revision.program + revision.length;
        match patch_ground_uv_to_spare_uniform(&mut data[range.clone()])
            .map_err(|error| format!("{error} (vs_3_0 program 0x{:08X})", revision.program))?
        {
            SpareUniformPatch::Patched => patched += 1,
            SpareUniformPatch::NotApplicable => {
                return Err(format!(
                    "vs_3_0 program 0x{:08X} lost its ground-decal anchor during the retarget",
                    revision.program
                ));
            }
            SpareUniformPatch::AlreadyPatched => {
                return Err(format!(
                    "vs_3_0 program 0x{:08X} is already ground-decal retargeted; refusing to \
                     apply the scale twice",
                    revision.program
                ));
            }
        }
        if !ground_uv_retargeted(&data[range])? {
            return Err(format!(
                "vs_3_0 program 0x{:08X} did not gain a reserved ground-decal anchor",
                revision.program
            ));
        }
    }
    if patched != GROUND_DECAL_ANCHOR_COUNT {
        return Err(format!(
            "expected exactly {GROUND_DECAL_ANCHOR_COUNT} ground-decal retargets, found {patched}"
        ));
    }
    Ok(SpareUniformOutcome::Patched(patched))
}

/// Emit the one `REGION_UV skipped` decision line on the shipped loader target.
fn log_spare_uniform_skipped(city_meters: u32, reason: &str) {
    #[cfg(all(windows, not(test)))]
    crate::win32_loader::emit_log(
        simoder_core::LogLevel::Warning,
        simoder_core::LogSourceType::Loader,
        "simoder.region",
        &format!("REGION_UV skipped side={city_meters} reason={reason}"),
    );
    #[cfg(not(all(windows, not(test))))]
    let _ = (city_meters, reason);
}

#[cfg(test)]
mod tests;
