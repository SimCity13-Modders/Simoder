#![forbid(unsafe_code)]

//! Program identity, hashing, validation and advisory role hints for the renderer bridge.
//!
//! The authoritative match key is the full program byte stream (version token through `END`)
//! hashed with SHA-256, together with stage and byte length. FNV-1a64 is emitted only as a
//! human-readable display id, and embedded DBUG/CTAB markers only as advisory role hints.

use std::collections::BTreeSet;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use simoder_core::{Digest, Sha256, hex};
use strum::{EnumString, IntoStaticStr, VariantArray};

use crate::resource_bridge::{RETAIL_COPY_CONTROL_INSTRUCTIONS, fnv1a64};
use crate::shader_bytecode::{
    PS_3_0_VERSION_TOKEN, VS_3_0_VERSION_TOKEN, comment_chain_end, ps30_legality_error,
    vs30_legality_error,
};

use super::{MAX_MARKER_LEN, MAX_MARKERS, MAX_PROGRAM_BYTES};

/// Renderer shader stage.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    EnumString,
    IntoStaticStr,
    VariantArray,
)]
#[serde(rename_all = "lowercase")]
#[strum(serialize_all = "lowercase", ascii_case_insensitive)]
pub(crate) enum Stage {
    /// Vertex shader (`vs_3_0`).
    Vs,
    /// Pixel shader (`ps_3_0`).
    Ps,
}

impl Stage {
    /// Stable stage label used in log lines and JSON.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Vs => "vs",
            Self::Ps => "ps",
        }
    }

    /// Stable program-id prefix (`vs3` / `ps3`).
    pub(crate) const fn id_prefix(self) -> &'static str {
        match self {
            Self::Vs => "vs3",
            Self::Ps => "ps3",
        }
    }

    /// D3D9 `*_3_0` version token this bridge accepts for `stage`.
    pub(crate) const fn version_token(self) -> u32 {
        match self {
            Self::Vs => VS_3_0_VERSION_TOKEN,
            Self::Ps => PS_3_0_VERSION_TOKEN,
        }
    }

    /// D3DX9 profile string for `stage`.
    pub(crate) const fn d3dx_profile(self) -> &'static str {
        match self {
            Self::Vs => "vs_3_0",
            Self::Ps => "ps_3_0",
        }
    }

    /// Decode the C callback stage word (`0` = vertex, `1` = pixel).
    pub(crate) const fn from_c_code(code: u32) -> Option<Self> {
        match code {
            0 => Some(Self::Vs),
            1 => Some(Self::Ps),
            _ => None,
        }
    }

    /// Encode the C stage word (`0` = vertex, `1` = pixel) for the swap helpers.
    pub(crate) const fn c_code(self) -> u32 {
        match self {
            Self::Vs => 0,
            Self::Ps => 1,
        }
    }
}

/// How a pack override target is matched against an observed program.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    Serialize,
    Deserialize,
    EnumString,
    IntoStaticStr,
    VariantArray,
)]
#[serde(rename_all = "lowercase")]
#[strum(serialize_all = "lowercase", ascii_case_insensitive)]
pub(crate) enum MatchMode {
    /// Match the post-built-in baseline bytes that reach `Create*Shader` without an override.
    #[default]
    Baseline,
    /// Match the retail/input bytes passed by the game before built-in transforms.
    Input,
}

impl MatchMode {
    /// Stable token for logs, JSON and diagnostics.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Baseline => "baseline",
            Self::Input => "input",
        }
    }
}

/// Content identity of one full D3D9 SM3 program stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct ProgramKey {
    /// Shader stage.
    pub(crate) stage: Stage,
    /// SHA-256 of the full token stream (version token through `END`).
    pub(crate) sha256: [u8; 32],
    /// Exact token-stream length in bytes.
    pub(crate) bytes: u32,
}

impl ProgramKey {
    /// Build a key from already-hashed bytes and their length.
    pub(crate) const fn new(stage: Stage, sha256: [u8; 32], bytes: u32) -> Self {
        Self {
            stage,
            sha256,
            bytes,
        }
    }

    /// Lowercase hexadecimal SHA-256 digest.
    pub(crate) fn sha256_hex(&self) -> String {
        hex::encode(self.sha256)
    }
}

/// Format the display id for a stage, FNV-1a64 and byte length.
pub(crate) fn display_id(stage: Stage, fnv: u64, bytes: u32) -> String {
    format!("{}:{fnv:016x}:{bytes}", stage.id_prefix())
}

/// Compute the SHA-256 of one full program token stream.
pub(crate) fn sha256_bytes(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// Lowercase hexadecimal SHA-256 of `bytes`.
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(sha256_bytes(bytes))
}

/// Decode a strictly lowercase 64-character SHA-256 hex digest.
pub(crate) fn decode_sha256_hex(value: &str) -> Option<[u8; 32]> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return None;
    }
    let mut out = [0u8; 32];
    hex::decode_to_slice(value, &mut out).ok()?;
    Some(out)
}

/// FNV-1a64 display digest of the full program bytes.
pub(crate) fn fnv1a64_bytes(bytes: &[u8]) -> u64 {
    fnv1a64(bytes)
}

/// Validate one complete D3D9 SM3 program stream for `stage`.
///
/// The parser is the shared region-engine SM3 legality checker: framing, `END` last, declaration
/// ordering and the one-constant-register-per-instruction rule. The real `Create*Shader` call
/// remains the final authority when the override is created.
pub(crate) fn validate_program_bytes(bytes: &[u8], stage: Stage) -> Result<(), String> {
    if bytes.len() < 8 || !bytes.len().is_multiple_of(4) {
        return Err("program bytecode must be a 4-byte-aligned stream of at least 8 bytes".into());
    }
    if bytes.len() > MAX_PROGRAM_BYTES {
        return Err(format!(
            "program bytecode length {} exceeds the {} byte limit",
            bytes.len(),
            MAX_PROGRAM_BYTES
        ));
    }
    let version = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    if version != stage.version_token() {
        return Err(format!(
            "program version token 0x{version:08X} does not match stage {} (expected 0x{:08X})",
            stage.label(),
            stage.version_token()
        ));
    }
    let legality = match stage {
        Stage::Ps => ps30_legality_error(bytes),
        Stage::Vs => vs30_legality_error(bytes),
    };
    match legality {
        Some(reason) => Err(format!("{}_3_0 legality error: {reason}", stage.label())),
        None => Ok(()),
    }
}

/// One observed program creation: input (pre-built-in) and baseline (post-built-in) identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProgramSnapshot {
    /// Shader stage.
    pub(crate) stage: Stage,
    /// Baseline key (bytes that reach `Create*Shader` without an override).
    pub(crate) baseline: ProgramKey,
    /// FNV-1a64 display digest of the baseline stream.
    pub(crate) baseline_fnv1a64: u64,
    /// Display id of the baseline stream.
    pub(crate) baseline_id: String,
    /// Input key (bytes passed by the game before built-in transforms).
    pub(crate) input: ProgramKey,
    /// FNV-1a64 display digest of the input stream.
    pub(crate) input_fnv1a64: u64,
    /// Display id of the input stream.
    pub(crate) input_id: String,
    /// Embedded DBUG/CTAB identifiers extracted from the baseline (or input) bytes.
    pub(crate) markers: Vec<String>,
    /// Advisory role hints derived from embedded markers and known program bodies.
    pub(crate) roles: Vec<&'static str>,
    /// Retained baseline bytes used by Phase C live swap/rollback when a handle must be recreated.
    pub(crate) baseline_bytes: Arc<[u8]>,
}

impl ProgramSnapshot {
    /// Compute both identities, markers and advisory roles for one creation event.
    pub(crate) fn observe(stage: Stage, input: &[u8], baseline: &[u8]) -> Self {
        let input_sha = sha256_bytes(input);
        let baseline_sha = sha256_bytes(baseline);
        let input_fnv = fnv1a64_bytes(input);
        let baseline_fnv = fnv1a64_bytes(baseline);
        let input_key = ProgramKey::new(stage, input_sha, input.len() as u32);
        let baseline_key = ProgramKey::new(stage, baseline_sha, baseline.len() as u32);
        let mut markers = extract_markers(baseline);
        if markers.is_empty() {
            markers = extract_markers(input);
        }
        let roles = role_hints(stage, baseline, &markers)
            .into_iter()
            .chain(role_hints(stage, input, &extract_markers(input)))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        Self {
            stage,
            baseline: baseline_key,
            baseline_fnv1a64: baseline_fnv,
            baseline_id: display_id(stage, baseline_fnv, baseline_key.bytes),
            input: input_key,
            input_fnv1a64: input_fnv,
            input_id: display_id(stage, input_fnv, input_key.bytes),
            markers,
            roles,
            baseline_bytes: Arc::from(baseline),
        }
    }
}

/// Bound program reference recorded when a shader handle is created.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProgramRef {
    /// Baseline identity (the catalogue key).
    pub(crate) key: ProgramKey,
    /// Baseline display id.
    pub(crate) id: String,
    /// Input identity (pre-built-in stream).
    pub(crate) input_key: ProgramKey,
    /// Input display id.
    pub(crate) input_id: String,
    /// Baseline bytes retained for live swap/rollback.
    pub(crate) baseline_bytes: Arc<[u8]>,
    /// SHA-256 of the compiled override bytecode selected at creation, when one was selected.
    pub(crate) override_sha256: Option<String>,
}

/// Known advisory role markers embedded in DBUG/CTAB comments.
const ROLE_MARKERS: &[(&str, &str)] = &[
    ("heightMapUV", "terrain-control-uv"),
    ("HeightMapVS", "ground-decal"),
    ("lotInstanceInfo", "ground-decal"),
    ("flatteningExpansion", "ground-decal"),
    ("topDownUV", "ground-decal"),
    ("shadowFrustumInfo", "shadow-frustum"),
    ("controlDecalPS", "decal"),
    ("regionDecal", "decal"),
    ("roadHeight", "road-mask"),
    ("roadMaskPS", "road-mask"),
    ("contourInfo", "contour"),
    ("mTextureSize", "contour"),
    ("blitInfo", "stamp"),
    ("srcMap", "stamp"),
    ("renderTargetInfo0", "stamp"),
    ("terrainInfoPS", "terrain-ps"),
    ("combinedEcoMaps", "terrain-ps"),
    ("getGrassAmount", "grass"),
    ("grassVS", "grass"),
    ("grassPS", "grass"),
    ("sunSky", "sky"),
    ("mPerezA", "sky"),
    ("mGammeAndFogInfo", "sky"),
    ("mSkyColorTuning", "sky"),
    ("GetDeferredLight", "lighting"),
    ("SimCityLighting", "lighting"),
    ("EnvLighting", "lighting"),
    ("ApplyNormalMap", "lighting"),
    ("deferredLightingSampler", "deferred"),
];

/// Whether `needle` occurs in `haystack`.
fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty()
        && haystack
            .windows(needle.len())
            .any(|window| window == needle)
}

/// Extract bounded DBUG/CTAB identifier hints from a program's comment region.
pub(crate) fn extract_markers(bytes: &[u8]) -> Vec<String> {
    let region = comment_chain_end(bytes, 4)
        .map(|end| bytes.get(4..end).unwrap_or(&[]))
        .unwrap_or(bytes);
    let mut identifiers = BTreeSet::new();
    let mut start = None;
    for (index, &byte) in region.iter().enumerate() {
        let is_ident = byte.is_ascii_alphanumeric() || byte == b'_';
        if is_ident {
            if start.is_none() {
                start = Some(index);
            }
        } else if let Some(begin) = start.take() {
            record_identifier(&region[begin..index], &mut identifiers);
        }
    }
    if let Some(begin) = start {
        record_identifier(&region[begin..], &mut identifiers);
    }
    let mut markers: Vec<String> = identifiers.into_iter().collect();
    for &(token, _) in ROLE_MARKERS {
        if markers.len() >= MAX_MARKERS {
            break;
        }
        if contains_bytes(bytes, token.as_bytes()) && !markers.iter().any(|known| known == token) {
            markers.push(token.to_string());
        }
    }
    markers.truncate(MAX_MARKERS);
    markers
}

/// Record one extracted identifier if it is a plausible advisory marker.
fn record_identifier(raw: &[u8], out: &mut BTreeSet<String>) {
    if raw.len() < 4 || raw.len() > MAX_MARKER_LEN {
        return;
    }
    let Some(first) = raw.first() else { return };
    if !(first.is_ascii_alphabetic() || *first == b'_') {
        return;
    }
    if !raw
        .iter()
        .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
    {
        return;
    }
    let Ok(text) = std::str::from_utf8(raw) else {
        return;
    };
    out.insert(text.to_string());
}

/// Compute advisory role hints for one program; never used as a match key.
pub(crate) fn role_hints(stage: Stage, bytes: &[u8], markers: &[String]) -> Vec<&'static str> {
    let mut roles = BTreeSet::new();
    let has = |token: &str| markers.iter().any(|marker| marker == token);
    for &(token, role) in ROLE_MARKERS {
        if has(token) {
            let _ = roles.insert(role);
        }
    }
    if has("blitInfo") && has("controlMap") && has("srcMap") && has("renderTargetInfo0") {
        let _ = roles.insert("stamp");
    }
    if has("contourInfo") && has("mTextureSize") {
        let _ = roles.insert("contour");
    }
    if stage == Stage::Ps && is_copy_control_map_body(bytes) {
        let _ = roles.insert("copy-control-map");
    }
    roles.into_iter().collect()
}

/// Whether `bytes` carries the stock or canonical neutral `copyControlMapToHeightMap` body.
fn is_copy_control_map_body(bytes: &[u8]) -> bool {
    let stock = RETAIL_COPY_CONTROL_INSTRUCTIONS.as_slice();
    if contains_bytes(bytes, stock) {
        return true;
    }
    // The runtime copy-control body is parameterised per control side; the first 120 bytes are
    // shared by the canonical neutral 4-tap body for each supported side.
    [2048u32, 4096, 8192].into_iter().any(|side| {
        let body = crate::region_engine::shader_ps30::copy_control_map_instruction_bytes(side);
        let prefix = &body[..stock.len().min(body.len())];
        contains_bytes(bytes, prefix)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stage_tokens_and_ids_are_pinned() {
        assert_eq!(Stage::Ps.version_token(), 0xFFFF_0300);
        assert_eq!(Stage::Vs.version_token(), 0xFFFE_0300);
        assert_eq!(Stage::Ps.d3dx_profile(), "ps_3_0");
        assert_eq!(Stage::Vs.d3dx_profile(), "vs_3_0");
        assert_eq!(
            display_id(Stage::Ps, 0x0123_4567_89AB_CDEF, 576),
            "ps3:0123456789abcdef:576"
        );
        assert_eq!(display_id(Stage::Vs, 1, 8), "vs3:0000000000000001:8");
        assert_eq!(Stage::from_c_code(0), Some(Stage::Vs));
        assert_eq!(Stage::from_c_code(1), Some(Stage::Ps));
        assert_eq!(Stage::from_c_code(2), None);
    }

    #[test]
    fn minimal_sm3_streams_validate_and_wrong_stage_is_rejected() {
        let ps = [0xFFFF_0300u32, 0x0000_FFFF].map(u32::to_le_bytes);
        let ps: Vec<u8> = ps.into_iter().flatten().collect();
        let vs = [0xFFFE_0300u32, 0x0000_FFFF].map(u32::to_le_bytes);
        let vs: Vec<u8> = vs.into_iter().flatten().collect();
        assert!(validate_program_bytes(&ps, Stage::Ps).is_ok());
        assert!(validate_program_bytes(&vs, Stage::Vs).is_ok());
        assert!(validate_program_bytes(&ps, Stage::Vs).is_err());
        assert!(validate_program_bytes(&ps[..4], Stage::Ps).is_err());
    }

    #[test]
    fn copy_control_body_marks_advisory_role() {
        let body = crate::region_engine::shader_ps30::copy_control_map_instruction_bytes(4096);
        let mut program = 0xFFFF_0300u32.to_le_bytes().to_vec();
        program.extend_from_slice(&body);
        let markers = extract_markers(&program);
        let roles = role_hints(Stage::Ps, &program, &markers);
        assert!(roles.contains(&"copy-control-map"));
    }
}
