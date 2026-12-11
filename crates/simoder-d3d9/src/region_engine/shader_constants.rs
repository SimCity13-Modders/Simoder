#![forbid(unsafe_code)]

//! Compiled `ps_3_0` / `vs_3_0` constant-buffer rewriting for the city-width control-map and
//! data-view shader programs.
//!
//! Two already-installed mid-function stubs forward a game-owned program-name record and the
//! compiled program pointer here:
//!
//! - [`crate::region_engine::RegionSeam::CreatePixelShaderCache`] intercepts
//!   `SC::cGraphicsDataView::CreatePixelShaderCache` (`RVA 0x0014_8EBB`), whose bytecode is created
//!   through the pixel-shader device wrapper (`0x0042_24E0` → device vtable `+0x1A8`);
//! - [`crate::region_engine::RegionSeam::CreateVertexShaderCache`] is its vertex sibling
//!   (`RVA 0x0014_B8FB`, compiled-cache loader `RVA 0x0014_B7E0`), whose bytecode is created
//!   through the vertex-shader wrapper (`0x0042_24B0` → device vtable `+0x16C`). The `grassVS2`
//!   program (matched by the `grassVS` prefix) is the one that computes
//!   `controlMapUV = worldPosition.xy / 2048.0 + 0.5`, so this seam carries the roadbed
//!   control-map scale the pixel path cannot reach.
//!
//! Both call sites have the same verified three-instruction shape: the game-owned 32-character
//! program-name record is in `EBX`, the compiled bytecode pointer is the last pushed argument
//! (`[esp]` at the five-byte `call`), and the output shader slot is `[esp+4]`. The stubs forward
//! the bounded name record and the program pointer; this module decides what the device creates.
//!
//! # Why a value-located rewrite
//!
//! The retail payload bytes are the only stable anchor. The compiled programs hard-code the
//! retail `2048 m` city box:
//!
//! - the single `def` immediate `1024.0f` is the square clip half extent (source
//!   `clip(float2(1024,1024) - abs(worldPos.xy))` and `abs(worldPos.x) < 1024`), which must become
//!   `side / 2` for the control-decal and data-view overlay families;
//! - the single `def` immediate `1 / 2048` is the compiled reciprocal of the source
//!   `worldPos.xy / 2048.0` (the `terrainDataViewBlendOverlayPS` source divides by `1024` and then
//!   multiplies by `0.5`, which the HLSL compiler folds to the same `1 / 2048` constant). It must
//!   become `1 / side` for all families that consume it as a world-to-control-map scale. The
//!   terrain/grass programs also multiply by `2048.0f` and subtract `1024.0f` to decode the height
//!   texel; those positive constants are deliberately **not** touched, because the reciprocal is
//!   the control-map world-to-UV scale.
//!
//! The verified retail control-decal `def` trio is
//! `c1 = (1/2048, 0.5, 1/6, 0)`, `c2 = (0.5, 1, 1/255, 1.53787e-05)` and
//! `c3 = (2, -1, 1024, -2048)`; exactly one immediate of each targeted value exists, so the
//! rewrite is located by value and every other byte is copied verbatim.
//!
//! The rewrite **fails closed**: a matching name whose bytecode does not contain each expected
//! retail constant exactly once is returned unchanged (and the `engine-hook-probe` build logs the
//! reason), so an unknown program revision is never guessed at. A program whose constants are
//! already the custom values reports [`ProgramRewrite::Unchanged`], which makes the rewrite
//! idempotent.
//!
//! # Vertex-shader rule
//!
//! The vertex seam matches only the terrain-control-map family
//! ([`VERTEX_TERRAIN_CONTROL_MAP_NAME_PREFIXES`]) and rewrites only its single `1 / 2048` `def`
//! immediate. No vertex program carries an unambiguous control-map clip `1024.0f`:
//! `grassSliceVS`'s `(position + 1024.0f) / 2048.0f` is an offset-then-scale expression whose
//! literal folds into the reciprocal and `0.5` bias, and the `1024.0f` that does appear (in
//! `quadVS` and `grassVS2`) is the `height -= 1024.0f` height decode, which must stay retail
//! exactly like the positive `2048.0f`. Rewriting it would corrupt the terrain surface, so the
//! vertex rule has the same clip-free shape as the pixel terrain rule
//! ([`ProgramFamily::retail_rule`]) and only the reciprocal is substituted.
//!
//! # Lifecycle
//!
//! The two target values come from [`super::ActiveRegionScalars`] (`shader_clip_half_extent_bits`
//! and `shader_uv_scale_bits`), which [`super::RegionEnvironmentRegistry`] re-publishes from the
//! active [`super::CityDimensionProfile`] on every registry mutation and restores to the retail
//! values when the custom environment is cleared. Both selectors therefore read process-owned
//! words, never a retail data cell.
//!
//! # Which programs are reachable from each seam
//!
//! The pixel seam sees only programs created from the pixel cache and the vertex seam only
//! programs created from the vertex cache, so each has its own name list: the pixel terrain family
//! keeps the grass/terrain **pixel** names and the vertex family carries the `*VS` members that
//! compute the control-map UV ([`VERTEX_TERRAIN_CONTROL_MAP_NAME_PREFIXES`]). The two device
//! wrappers have further, non-name-keyed call sites (see the module consumers in
//! `region_engine::hooks`): a compiled-shader-bundle loader that creates from already-loaded
//! bytecode tables and a data-view table loader. Those sites have no program-name record to match,
//! so no name-keyed rewrite can be installed there; the probe run names what the two cache paths
//! actually carry.

use std::fmt;

/// Maximum length of a decoded program name, in bytes.
///
/// The native call site zeroes a 32-wide-character program-name record before the pixel-shader
/// creation callback, so the widest supported name is 32 characters. A byte-oriented name is
/// decoded up to the first NUL.
pub const MAX_PROGRAM_NAME_BYTES: usize = 32;

/// Maximum size read from, and copied into, one compiled-program rewrite buffer.
///
/// The verified retail control-decal program is 705 bytes and the data-view programs are a few
/// kilobytes; the cap bounds a malformed token stream in the detour without ever truncating a
/// verified program.
pub const MAX_COMPILED_PROGRAM_BYTES: usize = 32 * 1024;

/// Retail clip half extent compiled into the control-decal and data-view overlay programs.
pub const RETAIL_CLIP_HALF_EXTENT: f32 = 1024.0;

/// Retail world-to-UV scale compiled into the control-decal and data-view overlay programs.
///
/// This is the reciprocal of the retail `2048 m` city width. The data-view overlay source divides
/// by `1024` and multiplies by `0.5`, which the HLSL compiler folds to the same constant.
pub const RETAIL_UV_SCALE: f32 = 1.0 / 2048.0;

/// NUL-terminated `ps_3_0` version token that starts every compiled pixel program.
pub const PS30_VERSION_TOKEN: u32 = 0xFFFF_0300;

/// NUL-terminated `vs_3_0` version token that starts every compiled vertex program.
///
/// The vertex-shader cache entries share their instruction encoding with the pixel programs
/// (`END`, `def` and the comment/`operand words` length field are stage-independent in shader
/// model 3.0), so the same token walker rewrites both. Only the four-byte version token differs.
pub const VS30_VERSION_TOKEN: u32 = 0xFFFE_0300;

/// Whether `word` is one of the shader-model 3.0 program version tokens this module parses.
///
/// Used by the streaming detour reader so a compiled/program pointer that is neither `ps_3_0` nor
/// `vs_3_0` fails closed before any byte is copied.
pub fn is_program_version_token(word: u32) -> bool {
    word == PS30_VERSION_TOKEN || word == VS30_VERSION_TOKEN
}

/// D3D9 `END` instruction token that terminates every compiled program.
pub const PS30_END_TOKEN: u32 = 0x0000_FFFF;

/// D3D9 `def` opcode (four immediate float components in five dwords).
pub const PS30_DEF_OPCODE: u16 = 0x0051;

/// D3D9 comment opcode low half (`CTAB` / `DBUG` / source comments).
pub const PS30_COMMENT_OPCODE: u16 = 0xFFFE;

/// Native program-name prefixes of the control-decal family.
///
/// The authored render-script name recorded in the diagnostic (`controlDecalPS`) and the compiled
/// pixel-cache name that the shipped payload carries (`decalShader`) both select
/// [`ProgramFamily::ControlDecal`]; a quality/variant suffix still matches.
/// Every entry is a strict prefix, so `decalShader2` matches and `decal` does not.
pub const CONTROL_DECAL_NAME_PREFIXES: &[&[u8]] = &[b"controlDecalPS", b"decalShader"];

/// Native program-name prefixes of the data-view "Water Levels" overlay family.
///
/// The authored name is `terrainDataViewBlendOverlayPS`; the compiled pixel cache carries the
/// sibling contour/color names, which the same uniform clip and world-to-UV scale feed. A
/// quality/variant suffix still matches.
pub const DATA_VIEW_OVERLAY_NAME_PREFIXES: &[&[u8]] = &[
    b"terrainDataViewBlendOverlayPS",
    b"terrainDataViewBlendColorsShader",
    b"terrainDataViewBlendContoursShader",
];

/// Native program-name prefixes of the pixel-cache terrain control-map family.
///
/// These are the compiled **pixel** programs whose render-script source hard-codes the retail
/// `worldPosition.xy / 2048.0 + 0.5` control-map UV (and, in some variants, the
/// `1.0 / 2048.0` `uvScale` constant), as carried by the compiled pixel cache `0x40212004`. Only
/// the reciprocal `1 / 2048` immediate is rewritten; the same programs'
/// `height *= 2048.0f` / `height -= 1024.0f` decode constants are never touched (see
/// [`ProgramFamily::retail_rule`]).
///
/// The `*VS` members of the same family reach the vertex-shader seam instead and are listed in
/// [`VERTEX_TERRAIN_CONTROL_MAP_NAME_PREFIXES`].
pub const PIXEL_TERRAIN_CONTROL_MAP_NAME_PREFIXES: &[&[u8]] = &[
    b"grassShader",
    b"grassVolumeShader",
    b"grassSliceShader",
    b"terrainRegionShader",
    b"terrainRegionSkirtShader",
    b"solidSelectionPS",
];

/// Native program-name prefixes of the vertex-cache terrain control-map family.
///
/// These are the compiled **vertex** programs whose render-script source turns a world position
/// into the control-map UV with the retail `1 / 2048` scale, carried by the compiled vertex cache
/// the `CreateVertexShaderCache` loader mounts. A prefix matches the source spelling and any
/// quality suffix (`grassVS` → `grassVS2`).
///
/// The list is restricted to names whose render-script source is present in the captured
/// RenderScript (`0x40212002` quality 0) and shows the constant in the control-map/terrain-frame
/// expression:
///
/// - `grassVS2` — `worldPosition.xy / 2048.0 + 0.5`;
/// - `grassSliceVS` — `(Current.position.xy + 1024.0f) / 2048.0f` top-down control-map UV;
/// - `quadVS` — `const float uvScale = 1.0 / 2048.0` for the terrain height-map/`controMapUV`;
/// - `terrainWorldTableVS` — the same `uvScale`;
/// - `hdWaterVS` — the same `uvScale` for its terrain height-map UV;
/// - `terrainRegionVS` — the terrain-region vertex program already catalogued by the pixel rule.
///
/// Only the `1 / 2048` reciprocal is rewritten ([`ProgramFamily::TerrainControlMap`]); these
/// programs' `2048.0f` / `1024.0f` height decode stays retail.
pub const VERTEX_TERRAIN_CONTROL_MAP_NAME_PREFIXES: &[&[u8]] = &[
    b"grassVS",
    b"grassSliceVS",
    b"quadVS",
    b"terrainWorldTableVS",
    b"terrainRegionVS",
    b"hdWaterVS",
];

/// The compiled program family whose `def` constants the selector rewrites.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgramFamily {
    /// `controlDecalPS` / `decalShader`: the road-validity decal world-space projection.
    ControlDecal,
    /// `terrainDataViewBlendOverlayPS` (the "Water Levels" overlay): its city-box clip and UV.
    DataViewBlendOverlay,
    /// Terrain/grass control-map consumers: only their world-to-UV scale.
    TerrainControlMap,
}

/// The retail `def` constants one [`ProgramFamily`] carries and their custom replacements.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FamilyRule {
    /// Retail clip half extent, or [`None`] when the family has no clip constant.
    pub clip_half_extent: Option<f32>,
    /// Retail world-to-UV scale.
    pub uv_scale: f32,
}

impl ProgramFamily {
    /// Stable short label used by the probe log and diagnostics.
    pub const fn label(self) -> &'static str {
        match self {
            Self::ControlDecal => "control-decal",
            Self::DataViewBlendOverlay => "dataview-overlay",
            Self::TerrainControlMap => "terrain-control-map",
        }
    }

    /// The retail constants this family's compiled `def` entries carry.
    ///
    /// The control-decal and data-view overlay programs carry both the retail `2048 m` clip half
    /// extent (`1024.0f`) and the compiled world-to-UV reciprocal (`1 / 2048`). The terrain
    /// control-map family carries only the reciprocal: the same programs also multiply by
    /// `2048.0f` and subtract `1024.0f` to decode the height value, so rewriting those positive
    /// constants would corrupt the terrain surface instead of the control-map UV.
    pub const fn retail_rule(self) -> FamilyRule {
        match self {
            Self::ControlDecal | Self::DataViewBlendOverlay => FamilyRule {
                clip_half_extent: Some(RETAIL_CLIP_HALF_EXTENT),
                uv_scale: RETAIL_UV_SCALE,
            },
            Self::TerrainControlMap => FamilyRule {
                clip_half_extent: None,
                uv_scale: RETAIL_UV_SCALE,
            },
        }
    }
}


/// Encoding of the game-owned program-name record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameEncoding {
    /// One byte per character, NUL terminated.
    Bytes,
    /// Little-endian UTF-16 code units (one character per two bytes), NUL terminated.
    Utf16Le,
}

/// Decode the native program-name record into a plain byte string.
///
/// The record is the game-owned buffer that the `CreatePixelShaderCache` stub forwards in `EBX`.
/// The retail call site zeroes a 32-character record, and the name is stored either as a
/// NUL-terminated narrow byte string or as a NUL-terminated little-endian UTF-16 string depending
/// on the loader path; both are accepted so the selector matches the same names the render-script
/// source defines. The decoded bytes are copied into `out` and the used length is returned.
///
/// Returns [`None`] for an empty record, a unterminated record, a UTF-16 record with a non-zero
/// high byte inside the string, or a name longer than [`MAX_PROGRAM_NAME_BYTES`].
pub fn decode_program_name(
    raw: &[u8],
    out: &mut [u8; MAX_PROGRAM_NAME_BYTES],
) -> Option<(NameEncoding, usize)> {
    // A UTF-16LE record has a zero high byte for its first character; a narrow record does not
    // start with `0x00` (an empty name is rejected below). Prefer the wide interpretation when
    // the second byte is zero and the terminator pattern holds.
    if raw.len() >= 4 && raw[1] == 0 && raw[0] != 0 {
        let mut len = 0usize;
        let mut index = 0usize;
        while index + 1 < raw.len() {
            let pair = [raw[index], raw[index + 1]];
            if pair == [0, 0] {
                if len == 0 {
                    return None;
                }
                return Some((NameEncoding::Utf16Le, len));
            }
            if pair[1] != 0 || len == MAX_PROGRAM_NAME_BYTES {
                return None;
            }
            // The wide record stores one character per pair; the matching code compares the
            // low byte of every character, so collect those bytes.
            *out.get_mut(len)? = pair[0];
            len += 1;
            index += 2;
        }
        return None;
    }

    let nul = raw.iter().position(|&byte| byte == 0)?;
    if nul == 0 || nul > MAX_PROGRAM_NAME_BYTES {
        return None;
    }
    out.get_mut(..nul)?.copy_from_slice(&raw[..nul]);
    Some((NameEncoding::Bytes, nul))
}

/// Match a decoded **pixel**-shader program name against the compiled families.
///
/// This is the `CreatePixelShaderCache` selector's matcher. The comparison is a strict prefix
/// test, so a quality/variant suffix (`grassShader2`, ...) still matches while a shorter,
/// longer-with-a-different-stem, or unrelated name never does. Vertex programs use
/// [`vertex_program_family`], which is a deliberately narrower rule.
pub fn program_family(name: &[u8]) -> Option<ProgramFamily> {
    /// Every family with its accepted native name prefixes, in match order.
    const FAMILIES: &[(ProgramFamily, &[&[u8]])] = &[
        (ProgramFamily::ControlDecal, CONTROL_DECAL_NAME_PREFIXES),
        (
            ProgramFamily::DataViewBlendOverlay,
            DATA_VIEW_OVERLAY_NAME_PREFIXES,
        ),
        (
            ProgramFamily::TerrainControlMap,
            PIXEL_TERRAIN_CONTROL_MAP_NAME_PREFIXES,
        ),
    ];
    FAMILIES.iter().find_map(|(family, prefixes)| {
        prefixes
            .iter()
            .any(|prefix| name.starts_with(prefix))
            .then_some(*family)
    })
}

/// Match a decoded **vertex**-shader program name against the terrain control-map family.
///
/// The `CreateVertexShaderCache` selector's matcher. The vertex cache only carries vertex
/// programs, and none of them has a verified control-map clip `1024.0f` constant, so this rule
/// never selects the two clip families and always returns
/// [`ProgramFamily::TerrainControlMap`] (whose [`ProgramFamily::retail_rule`] rewrites only the
/// `1 / 2048` reciprocal). Prefix matching keeps quality suffixes (`grassVS2`) working.
pub fn vertex_program_family(name: &[u8]) -> Option<ProgramFamily> {
    VERTEX_TERRAIN_CONTROL_MAP_NAME_PREFIXES
        .iter()
        .any(|prefix| name.starts_with(prefix))
        .then_some(ProgramFamily::TerrainControlMap)
}

/// Read a little-endian `u32` at `offset`, or [`None`] on truncation.
fn read_u32(program: &[u8], offset: usize) -> Option<u32> {
    program
        .get(offset..offset.checked_add(4)?)
        .and_then(|slice| <[u8; 4]>::try_from(slice).ok())
        .map(u32::from_le_bytes)
}

/// Total byte length of one shader-model 3.0 token, including the token word.
///
/// Shared by `ps_3_0` and `vs_3_0`: both use the same comment/`operand words` length encoding for
/// `END`, `def` and comment tokens. Comments (`CTAB`, `DBUG`, source text) encode their length in
/// the upper half of the token and every other instruction encodes the number of operand words in
/// bits `[27:24]`. Returns [`None`] for a zero-length instruction or an unrepresentable length,
/// which is how a malformed stream fails closed.
pub fn ps30_token_len(token: u32) -> Option<usize> {
    if token == PS30_END_TOKEN {
        return Some(4);
    }
    if (token & 0xFFFF) as u16 == PS30_COMMENT_OPCODE {
        let words = (token >> 16) as usize;
        return words.checked_add(1)?.checked_mul(4);
    }
    let words = ((token >> 24) & 0x0F) as usize;
    if words == 0 {
        return None;
    }
    Some(4 * (1 + words))
}

/// One `def` immediate float component of a compiled program.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DefConstant {
    /// Byte offset of the component's little-endian `f32` immediate inside the program.
    pub offset: usize,
    /// Raw IEEE-754 bits, so callers can compare exact retail revisions without rounding.
    pub bits: u32,
}

impl DefConstant {
    /// The component value decoded from [`Self::bits`].
    pub fn value(self) -> f32 {
        f32::from_bits(self.bits)
    }
}

/// Why a program was not rewritten.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RewriteError {
    /// The program does not start with a supported `ps_3_0` / `vs_3_0` version token.
    MissingVersionToken,
    /// A token length is zero (not a valid D3D9 instruction) or overruns the program.
    MalformedToken(usize),
    /// The program has no `END` token before [`MAX_COMPILED_PROGRAM_BYTES`] bytes.
    MissingEndToken,
    /// A bounded `ReadProcessMemory` copy of the game-owned program bytes failed.
    UnreadableProgram,
    /// The single retail clip half-extent `def` immediate was not found exactly once.
    ClipConstantCount(usize),
    /// The single retail world-to-UV scale `def` immediate was not found exactly once.
    UvScaleConstantCount(usize),
    /// A caller-supplied replacement is not a positive finite value.
    InvalidReplacement,
}

impl fmt::Display for RewriteError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingVersionToken => {
                formatter.write_str("missing shader-model 3.0 version token (ps_3_0/vs_3_0)")
            }
            Self::MalformedToken(offset) => {
                write!(formatter, "malformed shader-model 3.0 token at byte {offset}")
            }
            Self::MissingEndToken => formatter.write_str("missing shader-model 3.0 END token"),
            Self::UnreadableProgram => formatter.write_str("game-owned program bytes are unreadable"),
            Self::ClipConstantCount(count) => write!(
                formatter,
                "expected exactly one retail clip immediate {RETAIL_CLIP_HALF_EXTENT:?}, found {count}"
            ),
            Self::UvScaleConstantCount(count) => write!(
                formatter,
                "expected exactly one retail UV-scale immediate {RETAIL_UV_SCALE:?}, found {count}"
            ),
            Self::InvalidReplacement => formatter.write_str("replacement is not a positive finite value"),
        }
    }
}

/// Result of a successful [`rewrite_program_constants`] pass.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ProgramRewrite {
    /// The program already carries the active replacement (or a retail no-op): no byte changed.
    Unchanged,
    /// The family's constant words were rewritten in place.
    Rewritten {
        /// Byte offset of the rewritten clip half-extent immediate, or [`None`] for a family
        /// without a clip constant.
        clip_offset: Option<usize>,
        /// Byte offset of the rewritten world-to-UV scale immediate.
        uv_offset: usize,
        /// The applied clip half extent (meters).
        clip_half_extent: f32,
        /// The applied world-to-UV scale.
        uv_scale: f32,
    },
}

/// Walk the compiled `ps_3_0` / `vs_3_0` program and collect every `def` immediate component.
///
/// Both shader-model 3.0 stages use the same token framing, so one walker serves the pixel- and
/// vertex-shader selectors. Comments (`CTAB`, `DBUG`, source text) are skipped with their own
/// length encoding. Returns [`RewriteError::MissingVersionToken`] for a program that starts with
/// neither version token (a `ps_2_0` / `vs_2_0` or corrupt buffer fails closed), and
/// [`RewriteError::MissingEndToken`] when no `END` token terminates the stream.
pub fn def_constants(program: &[u8]) -> Result<(Vec<DefConstant>, usize), RewriteError> {
    if !read_u32(program, 0).is_some_and(is_program_version_token) {
        return Err(RewriteError::MissingVersionToken);
    }
    let mut constants = Vec::new();
    let mut offset = 4usize;
    loop {
        let token = read_u32(program, offset).ok_or(RewriteError::MissingEndToken)?;
        if token == PS30_END_TOKEN {
            return Ok((constants, offset + 4));
        }
        let step = ps30_token_len(token).ok_or(RewriteError::MalformedToken(offset))?;
        if offset + step > program.len() {
            return Err(RewriteError::MalformedToken(offset));
        }
        let operand_words = ((token >> 24) & 0x0F) as usize;
        if (token & 0xFFFF) as u16 == PS30_DEF_OPCODE && operand_words == 5 {
            for component in 0..4 {
                let at = offset + 8 + component * 4;
                let bits = read_u32(program, at).ok_or(RewriteError::MalformedToken(offset))?;
                constants.push(DefConstant { offset: at, bits });
            }
        }
        offset += step;
        if offset > MAX_COMPILED_PROGRAM_BYTES {
            return Err(RewriteError::MissingEndToken);
        }
    }
}

/// Length of the compiled program from its version token through its `END` token.
///
/// The detours use this to know how many bytes to copy out of the game-owned buffer (both the
/// pixel and vertex cache loaders forward raw `ps_3_0` / `vs_3_0` token streams); offline callers
/// use it to prove the framing of a fixture.
pub fn compiled_program_len(program: &[u8]) -> Result<usize, RewriteError> {
    def_constants(program).map(|(_, end)| end)
}

/// Rewrite the retail clip half extent and world-to-UV scale `def` immediates of `program`.
///
/// The caller selects the family: the pixel seam passes
/// [`ProgramFamily::ControlDecal`]/[`ProgramFamily::DataViewBlendOverlay`]/
/// [`ProgramFamily::TerrainControlMap`] and the vertex seam only
/// [`ProgramFamily::TerrainControlMap`] (see [`vertex_program_family`]). Each required retail
/// constant must appear as exactly one `def` immediate component (the family rule is
/// [`ProgramFamily::retail_rule`]; the terrain family has no clip constant); otherwise the program
/// is rejected unchanged with the observed count, so a newer or different shader revision is
/// never guessed at. The function is idempotent: a program that already carries
/// `clip_half_extent` / `uv_scale` reports [`ProgramRewrite::Unchanged`] and no byte is written.
///
/// # Errors
///
/// Returns a [`RewriteError`] for an unparseable program, for a retail constant whose occurrence
/// count is not exactly one, and for a non-positive or non-finite replacement. No byte is written
/// on any error path.
pub fn rewrite_program_constants(
    program: &mut [u8],
    family: ProgramFamily,
    clip_half_extent: f32,
    uv_scale: f32,
) -> Result<ProgramRewrite, RewriteError> {
    if !clip_half_extent.is_finite()
        || clip_half_extent <= 0.0
        || !uv_scale.is_finite()
        || uv_scale <= 0.0
    {
        return Err(RewriteError::InvalidReplacement);
    }
    let rule = family.retail_rule();
    let (constants, _) = def_constants(program)?;

    let retail_clip_hits: Vec<&DefConstant> = match rule.clip_half_extent {
        Some(retail_clip) => constants
            .iter()
            .filter(|constant| constant.bits == retail_clip.to_bits())
            .collect(),
        None => Vec::new(),
    };
    let retail_uv_hits: Vec<&DefConstant> = constants
        .iter()
        .filter(|constant| constant.bits == rule.uv_scale.to_bits())
        .collect();
    let target_clip_present = rule.clip_half_extent.is_none()
        || constants
            .iter()
            .any(|constant| constant.bits == clip_half_extent.to_bits());
    let target_uv_present = constants
        .iter()
        .any(|constant| constant.bits == uv_scale.to_bits());

    // A program that already carries the target pair has no retail value left; report it as
    // unchanged so a second pass over the same buffer never rewrites twice.
    if retail_clip_hits.is_empty() && retail_uv_hits.is_empty() {
        let clip_settled = rule.clip_half_extent.is_none() || target_clip_present;
        return if clip_settled && target_uv_present {
            Ok(ProgramRewrite::Unchanged)
        } else if rule.clip_half_extent.is_some() && !target_clip_present {
            Err(RewriteError::ClipConstantCount(0))
        } else {
            Err(RewriteError::UvScaleConstantCount(0))
        };
    }
    if rule.clip_half_extent.is_some() && retail_clip_hits.len() != 1 {
        return Err(RewriteError::ClipConstantCount(retail_clip_hits.len()));
    }
    if retail_uv_hits.len() != 1 {
        return Err(RewriteError::UvScaleConstantCount(retail_uv_hits.len()));
    }
    // A retail profile is a legitimate no-op: the caller's active scalars are still the retail
    // pair, so the vanilla/region path stays byte-identical.
    if rule
        .clip_half_extent
        .is_none_or(|retail_clip| clip_half_extent.to_bits() == retail_clip.to_bits())
        && uv_scale.to_bits() == rule.uv_scale.to_bits()
    {
        return Ok(ProgramRewrite::Unchanged);
    }

    let clip_offset = retail_clip_hits.first().map(|constant| constant.offset);
    let uv_offset = retail_uv_hits[0].offset;
    if let Some(clip_offset) = clip_offset {
        program[clip_offset..clip_offset + 4].copy_from_slice(&clip_half_extent.to_le_bytes());
    }
    program[uv_offset..uv_offset + 4].copy_from_slice(&uv_scale.to_le_bytes());
    Ok(ProgramRewrite::Rewritten {
        clip_offset,
        uv_offset,
        clip_half_extent,
        uv_scale,
    })
}

/// The active profile constants the compiled-program selector substitutes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShaderConstantPlan {
    /// Clip half extent in meters (`side / 2`; retail `1024.0`).
    pub clip_half_extent: f32,
    /// World-to-UV scale (`1 / side`; retail `1 / 2048`).
    pub uv_scale: f32,
}

impl ShaderConstantPlan {
    /// Build the plan from a city width in meters.
    ///
    /// # Errors
    ///
    /// Returns [`RewriteError::InvalidReplacement`] for a zero side.
    pub fn from_side_meters(side_meters: u32) -> Result<Self, RewriteError> {
        if side_meters == 0 {
            return Err(RewriteError::InvalidReplacement);
        }
        let side = side_meters as f32;
        Ok(Self {
            clip_half_extent: side * 0.5,
            uv_scale: 1.0 / side,
        })
    }
}

