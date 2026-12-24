//! Shared helpers for the retail-package surface verification tests.
//!
//! The tests in this directory validate the digest-pinned compiled `0x0469A3F7` surface lane
//! against a real local SimCity installation. They are gated by
//! [`APP_PACKAGE_ENV`]; when that variable is unset they return early, so the normal offline CI
//! workspace keeps running without a game installation.
//!
//! Point the variable at `SimCity_App.package` (the only retail package that owns the
//! `0x40212004`/`0x40212005`/`0x40212015` resources).

// Each integration-test binary compiles this module separately and only uses the helpers of its
// own scenario, so cross-binary dead code is expected here.
#![allow(dead_code)]

use std::ops::Range;
use std::path::Path;

use dbpf::{Package, ResourceId};
use simoder_core::{Digest, Sha256};
use simoder_d3d9::{
    CityDimensionProfile, SURFACE_RENDERSCRIPT_TYPE_ID, SURFACE_RESOURCE_ENTRIES,
    SurfaceResourceEntry,
};

/// Environment variable holding the absolute path of the retail `SimCity_App.package`.
pub const APP_PACKAGE_ENV: &str = "SIMODER_RETAIL_APP_PACKAGE";

/// Locally observed payload sizes of the twelve compiled surface resources, in
/// [`SURFACE_RESOURCE_ENTRIES`] order.
///
/// Derived from `C:\Games\SimCity\SimCityData\SimCity_App.package`
/// (SHA-256 `95b21473b9692c48a879366af226c0768150dbbfd762274b3e01addea7216de0`, build
/// `16.04.11_18.23.25`): runtime RenderScript `33804 / 34434 / 34434 / 34434`, authored
/// RenderScript `34429 / 35059 / 35059 / 35059`, pixel cache `6391667 / 6491366 / 6642242 /
/// 6651761`, all RefPack-compressed. The digest pin is the security boundary; the sizes only
/// prove the local revision is the one this lane was verified against.
pub const RETAIL_PAYLOAD_SIZES: [usize; 12] = [
    33804, 34434, 34434, 34434, 34429, 35059, 35059, 35059, 6391667, 6491366, 6642242, 6651761,
];

/// Open the retail package named by [`APP_PACKAGE_ENV`], or `None` when the tests must skip.
pub fn retail_package() -> Option<Package> {
    let path = std::env::var_os(APP_PACKAGE_ENV)?;
    let path = Path::new(&path);
    match Package::open(path) {
        Ok(package) => {
            eprintln!(
                "retail surface verification: {} ({} resources)",
                path.display(),
                package.entries().len()
            );
            Some(package)
        }
        Err(error) => {
            eprintln!(
                "retail surface verification: cannot open {}: {error}; skipping",
                path.display()
            );
            None
        }
    }
}

/// Lowercase SHA-256 hex of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    simoder_core::hex::encode(Sha256::digest(bytes))
}

/// Read the decompressed payload of one compiled surface identity.
pub fn retail_payload(package: &Package, entry: &SurfaceResourceEntry) -> Vec<u8> {
    let id = ResourceId {
        type_id: SURFACE_RENDERSCRIPT_TYPE_ID,
        group: entry.group,
        instance: entry.instance,
    };
    let record = package
        .entry(id)
        .unwrap_or_else(|| panic!("retail package has no resource {id}"));
    package
        .read(record)
        .unwrap_or_else(|error| panic!("retail resource {id} is unreadable: {error}"))
}

/// The twelve pinned table rows, in table order.
pub fn surface_entries() -> &'static [SurfaceResourceEntry; 12] {
    &SURFACE_RESOURCE_ENTRIES
}

/// The three custom profiles the lane must support: `4096 m`, `8192 m`, and `32 768 m`.
pub fn custom_profiles() -> [(CityDimensionProfile, &'static str); 3] {
    [
        (
            CityDimensionProfile::new(4096, 256, 512, 512, 2048).expect("4096 m profile"),
            "4096 m",
        ),
        (
            CityDimensionProfile::new(8192, 512, 1024, 512, 2048).expect("8192 m profile"),
            "8192 m",
        ),
        (
            CityDimensionProfile::new(32_768, 512, 4096, 1024, 4096).expect("32 768 m profile"),
            "32 768 m",
        ),
    ]
}

/// Render-target dimension selector, mirroring the lane's private table.
#[derive(Debug, Clone, Copy)]
pub enum TargetSpan {
    /// Surface/Eco map side.
    Eco,
    /// Data-view contour map side (`ecoSide`, 16 m/cell).
    Contour,
    /// Control-map side.
    Control,
    /// Control-map mip side (`control / divisor`).
    Mip(u32),
    /// Grass/mask side from the profile's layer-resolution policy.
    Grass,
    /// Roadbed side from the profile's layer-resolution policy.
    Road,
}

/// The seventeen render-target records, byte-for-byte identical to
/// `surface_targets::RENDERSCRIPT_RENDER_TARGETS`.
pub const RENDER_TARGETS: [(&[u8], TargetSpan); 17] = [
    (b"combinedEcoMapRT", TargetSpan::Eco),
    (b"combinedContourMapRT", TargetSpan::Contour),
    (b"controlMapRT", TargetSpan::Control),
    (b"controlMapRT2", TargetSpan::Control),
    (b"controlMapDepth", TargetSpan::Control),
    (b"controlMap4Cpu", TargetSpan::Control),
    (b"controlMapRT_Mip1", TargetSpan::Mip(2)),
    (b"controlMapRT_Mip2", TargetSpan::Mip(4)),
    (b"controlMapRT_Mip3", TargetSpan::Mip(8)),
    (b"controlMapRT_Mip4", TargetSpan::Mip(16)),
    (b"controlMapRT_Mip5", TargetSpan::Mip(32)),
    (b"controlMapDepth_Mip1", TargetSpan::Mip(2)),
    (b"controlMapDepth_Mip2", TargetSpan::Mip(4)),
    (b"controlMapDepth_Mip3", TargetSpan::Mip(8)),
    (b"grassXYNormalRT", TargetSpan::Grass),
    (b"grassXYColorRT", TargetSpan::Grass),
    (b"regionCityRoads", TargetSpan::Road),
];

/// Expected side of one render target for `profile` (the layer policy owns the derived sides).
pub fn expected_side(span: TargetSpan, profile: &CityDimensionProfile) -> u32 {
    let layers = profile.layer_resolutions();
    match span {
        TargetSpan::Eco => layers.eco_rt_side,
        TargetSpan::Contour => layers.contour_rt_side,
        TargetSpan::Control => layers.control_rt_side,
        TargetSpan::Mip(divisor) => layers.control_rt_side / divisor,
        TargetSpan::Grass => layers.grass_rt_side,
        TargetSpan::Road => layers.road_rt_side,
    }
}

/// The unique big-endian-length-prefixed occurrence of `name` in `data`.
pub fn prefixed_offset(data: &[u8], name: &[u8]) -> usize {
    let prefix = (name.len() as u32).to_be_bytes();
    let matches: Vec<usize> = data
        .windows(name.len())
        .enumerate()
        .filter(|(index, window)| {
            *window == name && *index >= 4 && data[*index - 4..*index] == prefix
        })
        .map(|(index, _)| index)
        .collect();
    assert_eq!(
        matches.len(),
        1,
        "expected exactly one prefixed '{}' in the payload, found {} at {matches:?}",
        String::from_utf8_lossy(name),
        matches.len()
    );
    matches[0]
}

/// Byte ranges the RenderScript ladder may rewrite: the seventeen width/height pairs, the twelve
/// `s14` filter bytes and the `regionCityPaths` producer `1/2048` world→UV scale word.
pub fn renderscript_allowed_ranges(data: &[u8]) -> Vec<Range<usize>> {
    let mut ranges = Vec::with_capacity(19);
    for (name, _) in RENDER_TARGETS {
        let width_at = prefixed_offset(data, name) + name.len() + 16;
        ranges.push(width_at..width_at + 8);
    }
    let sampler = sampler_state_offset(data);
    ranges.push(sampler + 8..sampler + 20);
    if let Some(uv) = region_city_paths_uv_word_offset(data) {
        ranges.push(uv..uv + 4);
    }
    ranges
}

/// Offset of the in-block `1/2048` word of the `regionCityPaths` producer pair (`1/2048`, `0.5`),
/// bounded by the `RenderGlobalShadows` node record that follows the `regionCityPaths` block.
pub fn region_city_paths_uv_word_offset(data: &[u8]) -> Option<usize> {
    const NODE: &[u8] = b"regionCityPaths";
    const END: &[u8] = b"RenderGlobalShadows";
    const PAIR: [u8; 8] = [0x00, 0x00, 0x00, 0x3A, 0x00, 0x00, 0x00, 0x3F];
    let node_name = prefixed_offset(data, NODE);
    let block_start = node_name + NODE.len() + 4;
    let end_prefix = (END.len() as u32).to_be_bytes();
    let block_end = data
        .get(block_start..)?
        .windows(4 + END.len())
        .position(|window| window[0..4] == end_prefix && &window[4..] == END)?
        + block_start;
    let hits: Vec<usize> = data[block_start..block_end]
        .windows(PAIR.len())
        .enumerate()
        .filter_map(|(index, window)| (window == PAIR).then_some(block_start + index))
        .collect();
    assert_eq!(
        hits.len(),
        1,
        "retail regionCityPaths pair count = {}",
        hits.len()
    );
    Some(hits[0])
}

/// Offset of the retail `s14` sampler state before `bindCurrentHeightMapAsTarget`.
pub fn sampler_state_offset(data: &[u8]) -> usize {
    let pass = prefixed_offset(data, b"bindCurrentHeightMapAsTarget");
    assert!(pass >= 42, "retail sampler block is truncated");
    pass - 4 - 38
}

/// Result of comparing two payloads against an allowlist of byte ranges.
#[derive(Debug)]
pub struct DiffReport {
    /// Total number of differing bytes.
    pub changed: usize,
    /// Differing byte offsets outside every allowed range (empty means byte-exact elsewhere).
    pub outside: Vec<usize>,
}

/// Count differing bytes and report the first few that fall outside `allowed`.
pub fn diff_within(source: &[u8], patched: &[u8], allowed: &[Range<usize>]) -> DiffReport {
    assert_eq!(
        source.len(),
        patched.len(),
        "the transform must not resize the payload"
    );
    let mut report = DiffReport {
        changed: 0,
        outside: Vec::new(),
    };
    for (index, (left, right)) in source.iter().zip(patched).enumerate() {
        if left == right {
            continue;
        }
        report.changed += 1;
        if report.outside.len() < 8 && !allowed.iter().any(|range| range.contains(&index)) {
            report.outside.push(index);
        }
    }
    report
}

/// Read a little-endian `u32` (returns `None` on truncation).
pub fn le_u32(data: &[u8], at: usize) -> Option<u32> {
    data.get(at..at + 4)
        .and_then(|slice| <[u8; 4]>::try_from(slice).ok())
        .map(u32::from_le_bytes)
}

/// Read a big-endian `u32` (returns `None` on truncation).
pub fn be_u32(data: &[u8], at: usize) -> Option<u32> {
    data.get(at..at + 4)
        .and_then(|slice| <[u8; 4]>::try_from(slice).ok())
        .map(u32::from_be_bytes)
}

/// One parsed D3D9 program (magic + `DBUG` comment chain + instructions).
pub struct DbugProgram {
    /// Offset of the `[00 03 FF FF]` program header.
    pub program: usize,
    /// Offset of the first instruction after the comment chain.
    pub instruction: usize,
    /// Range of the comment chain (token included).
    pub comments: Range<usize>,
}

/// Parse every well-formed `DBUG` program in `data`, mirroring the transform's own scan.
pub fn dbug_programs(data: &[u8]) -> Vec<DbugProgram> {
    let mut programs = Vec::new();
    let mut pos = 0usize;
    while pos + 12 <= data.len() {
        let Some(relative) = data[pos..]
            .windows(4)
            .position(|window| window == [0x00, 0x03, 0xFF, 0xFF])
        else {
            break;
        };
        let program = pos + relative;
        pos = program + 4;
        if data.get(program + 4..program + 6) != Some(&[0xFE, 0xFF]) {
            continue;
        }
        if data.get(program + 8..program + 12) != Some(b"DBUG") {
            continue;
        }
        let mut instruction = program + 4;
        let mut valid = true;
        while instruction + 4 <= data.len() {
            let token = le_u32(data, instruction).expect("checked length");
            if token & 0xFFFF != 0xFFFE {
                break;
            }
            let step = 4 * (1 + (token >> 16) as usize);
            if step <= 4 || instruction + step > data.len() {
                valid = false;
                break;
            }
            instruction += step;
        }
        if valid && instruction + 24 <= data.len() {
            programs.push(DbugProgram {
                program,
                instruction,
                comments: program + 4..instruction,
            });
        }
    }
    programs
}

/// Non-empty byte-sequence containment.
pub fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty()
        && haystack.len() >= needle.len()
        && haystack
            .windows(needle.len())
            .any(|window| window == needle)
}

/// Offset of the `controlDecalPS` instruction stream in a pixel cache.
pub fn decal_instruction_offset(data: &[u8]) -> usize {
    let hits: Vec<DbugProgram> = dbug_programs(data)
        .into_iter()
        .filter(|program| {
            let comments = &data[program.comments.clone()];
            contains(comments, b"controlMapTex") && contains(comments, b"cameraToWorld")
        })
        .collect();
    assert_eq!(hits.len(), 1, "expected exactly one controlDecalPS program");
    hits[0].instruction
}

/// Byte ranges of every lot/overlay `heightMapUV`/`topDownUV` constant definition the pass rewrites.
///
/// Mirrors the transform's own scan: the `controlDecalPS` program is handled by its own branch and
/// excluded here, and only the sixteen constant bytes of each `def` are returned (the `def`
/// opcode words themselves are never rewritten).
pub fn lot_uv_definition_ranges(data: &[u8]) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    for program in dbug_programs(data) {
        let comments = &data[program.comments.clone()];
        let is_control_decal =
            contains(comments, b"controlMapTex") && contains(comments, b"cameraToWorld");
        if is_control_decal {
            continue;
        }
        if !(contains(comments, b"heightMapUV") || contains(comments, b"topDownUV")) {
            continue;
        }
        let mut def = program.instruction;
        while def + 24 <= data.len() && le_u32(data, def) == Some(0x0500_0051) {
            ranges.push(def + 8..def + 24);
            def += 24;
        }
    }
    ranges
}

/// One world-position control-map `mad` in a `vs_3_0` terrain revision.
#[derive(Debug, Clone)]
pub struct VertexControlMad {
    /// Offset of the program's `vs_3_0` version token.
    pub program: usize,
    /// Offset of the multiplier (`src1`) source token.
    pub src1: usize,
    /// Multiplier token before the transform.
    pub original_src1: u32,
    /// Spare `DEF` component that receives `1 / city_meters`, when the revision allows a retarget.
    pub spare_constant: Option<usize>,
}

fn vs_register_type(token: u32) -> u32 {
    (token >> 28) & 0x7
}

fn vs_register(token: u32) -> u16 {
    (token & 0x7FF) as u16
}

fn vs_swizzle(token: u32) -> [u8; 4] {
    [0, 1, 2, 3].map(|component| ((token >> (16 + 2 * component)) & 0x3) as u8)
}

/// Parse every well-formed `vs_3_0` program (`00 03 FE FF` + `DBUG` chain) in `data`.
pub fn vs_programs(data: &[u8]) -> Vec<DbugProgram> {
    let mut programs = Vec::new();
    let mut pos = 0usize;
    while pos + 6 <= data.len() {
        let Some(relative) = data[pos..]
            .windows(6)
            .position(|window| window == [0x00, 0x03, 0xFE, 0xFF, 0xFE, 0xFF])
        else {
            break;
        };
        let program = pos + relative;
        pos = program + 4;
        if data.get(program + 8..program + 12) != Some(b"DBUG") {
            continue;
        }
        let mut instruction = program + 4;
        let mut valid = true;
        while instruction + 4 <= data.len() {
            let token = le_u32(data, instruction).expect("checked length");
            if token & 0xFFFF != 0xFFFE {
                break;
            }
            let step = 4 * (1 + (token >> 16) as usize);
            if step <= 4 || instruction + step > data.len() {
                valid = false;
                break;
            }
            instruction += step;
        }
        if valid && instruction + 12 <= data.len() {
            programs.push(DbugProgram {
                program,
                instruction,
                comments: program + 4..instruction,
            });
        }
    }
    programs
}

/// Locate every world-position control-map `mad` across the `heightMapUV` `vs_3_0` revisions.
///
/// Mirrors `surface_shader_cache::terrain_control_map_mads`: it decodes the program-local `DEF`
/// components, records every constant component the program reads, then matches
/// `mad oT#.zw, <world>.xyxy, cInv.<x>, cHalf.<y>` whose two constant sources read the same
/// register (a `vs_3_0` instruction may read only one constant register). The in-place spare is
/// only searched in that same register; a spare elsewhere cannot be used by the length-preserving
/// pass.
pub fn terrain_vertex_control_mads(data: &[u8]) -> Vec<VertexControlMad> {
    let mut mads = Vec::new();
    for program in vs_programs(data) {
        if !contains(&data[program.comments.clone()], b"heightMapUV") {
            continue;
        }
        let mut definitions: Vec<((u16, u8), u32, usize)> = Vec::new();
        let mut reads: Vec<(u16, u8)> = Vec::new();
        let mut instructions: Vec<(usize, u32, Vec<u32>)> = Vec::new();
        let mut cursor = program.instruction;
        while cursor + 4 <= data.len() {
            let token = le_u32(data, cursor).expect("checked length");
            if token == 0x0000_FFFF || (token & 0xFFFF) == 0xFFFE {
                break;
            }
            let words = (token >> 24) & 0xF;
            if words == 0 {
                break;
            }
            let parameters: Vec<u32> = (1..=words)
                .map(|word| le_u32(data, cursor + 4 * word as usize).expect("instruction word"))
                .collect();
            instructions.push((cursor, token, parameters.clone()));
            if token & 0xFFFF == 0x0051 && parameters.len() == 5 {
                let register = vs_register(parameters[0]);
                for component in 0..4 {
                    let at = cursor + 8 + component * 4;
                    definitions.push((
                        (register, component as u8),
                        le_u32(data, at).expect("def component"),
                        at,
                    ));
                }
            } else if token & 0xFFFF != 0x001F {
                for parameter in &parameters[1..] {
                    if vs_register_type(*parameter) != 2 {
                        continue;
                    }
                    let register = vs_register(*parameter);
                    for component in vs_swizzle(*parameter) {
                        reads.push((register, component));
                    }
                }
            }
            cursor += 4 * (1 + words as usize);
        }
        let value = |key: (u16, u8)| {
            definitions
                .iter()
                .find(|(candidate, _, _)| *candidate == key)
                .map(|(_, bits, _)| *bits)
        };
        let offset = |key: (u16, u8)| {
            definitions
                .iter()
                .find(|(candidate, _, _)| *candidate == key)
                .map(|(_, _, at)| *at)
        };
        for (instruction, token, parameters) in &instructions {
            if token & 0xFFFF != 0x0004 || ((token >> 24) & 0xF) != 4 || parameters.len() != 4 {
                continue;
            }
            let (dst, src0, src1, src2) =
                (parameters[0], parameters[1], parameters[2], parameters[3]);
            if vs_register_type(dst) != 6 || (dst >> 16) & 0xC != 0xC {
                continue;
            }
            if vs_register_type(src0) != 0 || vs_swizzle(src0) != [0, 1, 0, 1] {
                continue;
            }
            if vs_register_type(src1) != 2 || vs_register_type(src2) != 2 {
                continue;
            }
            let inv_swizzle = vs_swizzle(src1);
            let half_swizzle = vs_swizzle(src2);
            if inv_swizzle[2] != inv_swizzle[3] || half_swizzle[2] != half_swizzle[3] {
                continue;
            }
            let inv = (vs_register(src1), inv_swizzle[2]);
            let half = (vs_register(src2), half_swizzle[2]);
            if inv.0 != half.0
                || value(inv) != Some(0x3A00_0000)
                || value(half) != Some(0.5_f32.to_bits())
            {
                continue;
            }
            let mut spare = None;
            for component in 0..4u8 {
                if reads.contains(&(inv.0, component)) {
                    continue;
                }
                if let Some(at) = offset((inv.0, component)) {
                    spare = Some(at);
                    break;
                }
            }
            mads.push(VertexControlMad {
                program: program.program,
                src1: instruction + 12,
                original_src1: src1,
                spare_constant: spare,
            });
        }
    }
    mads
}
