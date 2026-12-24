#![forbid(unsafe_code)]

//! Strict v1 shader-pack manifest (`pack.toml`) parsing and validation.
//!
//! Every table is `deny_unknown_fields`; digests are lowercase 64-character SHA-256 hex values;
//! game build/file/text pins must equal the verified retail build (file digest plus the canonical
//! **loaded** `.text` digest); payloads are HLSL sources only in v1.

use serde::Deserialize;
use strum::{EnumString, IntoStaticStr, VariantArray};

use crate::config::{
    SUPPORTED_GAME_FILE_SHA256, SUPPORTED_GAME_TEXT_SHA256, SUPPORTED_GAME_VERSION,
};
use crate::pe::BuildAssessment;

use super::limits::limits;
use super::program::{MatchMode, Stage, decode_sha256_hex};
use super::{MAX_ENTRY_LEN, MAX_MANIFEST_BYTES, MAX_PACK_ID_LEN, MAX_PROGRAM_BYTES, MAX_ROLE_LEN};

/// Verified retail build the pack targets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BuildPin {
    /// Supported game version string (`10.3.6.0`).
    pub(crate) game_build: String,
    /// Lowercase SHA-256 of the verified `SimCity.exe` file on disk.
    pub(crate) game_file_sha256: String,
    /// Lowercase SHA-256 of the verified retail **loaded** `.text` section
    /// ([`SUPPORTED_GAME_TEXT_SHA256`]); never the packed on-disk raw `.text` digest.
    pub(crate) game_text_sha256: String,
}

impl BuildPin {
    /// Build the canonical pin from the verified retail constants.
    pub(crate) fn from_config() -> Self {
        Self {
            game_build: SUPPORTED_GAME_VERSION.to_string(),
            game_file_sha256: SUPPORTED_GAME_FILE_SHA256.to_string(),
            game_text_sha256: SUPPORTED_GAME_TEXT_SHA256.to_string(),
        }
    }

    /// Resolve the canonical pack pin for a loader build assessment, or `None` when the bridge
    /// must stay disabled.
    ///
    /// Admission requires an enabled runtime and a verified retail executable
    /// ([`BuildAssessment::verified_retail_file`] with the canonical file digest). The admitted
    /// pin is always [`Self::from_config`]: `game_text_sha256` is the canonical **loaded** `.text`
    /// digest ([`SUPPORTED_GAME_TEXT_SHA256`]), not the packed on-disk raw `.text` digest reported
    /// for diagnostics in [`BuildAssessment::text_sha256`]. The retail image is packed on disk, so
    /// those two digests differ; comparing the raw diagnostic digest with a pack's
    /// `game_text_sha256` would falsely disable the bridge.
    pub(crate) fn for_bootstrap(
        assessment: Option<&BuildAssessment>,
        enabled: bool,
    ) -> Option<Self> {
        if !enabled {
            return None;
        }
        let assessment = assessment?;
        let pin = Self::from_config();
        (assessment.verified_retail_file
            && assessment
                .file_sha256
                .eq_ignore_ascii_case(SUPPORTED_GAME_FILE_SHA256)
            && pin.is_verified_retail())
        .then_some(pin)
    }

    /// Whether this pin matches the verified retail constants (file plus loaded `.text`).
    pub(crate) fn is_verified_retail(&self) -> bool {
        self.game_file_sha256
            .eq_ignore_ascii_case(SUPPORTED_GAME_FILE_SHA256)
            && self
                .game_text_sha256
                .eq_ignore_ascii_case(SUPPORTED_GAME_TEXT_SHA256)
    }
}

/// Closed v1 payload kinds; v1 accepts only HLSL source compiled to the cache.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, EnumString, IntoStaticStr, VariantArray, Deserialize,
)]
#[serde(rename_all = "lowercase")]
#[strum(serialize_all = "lowercase", ascii_case_insensitive)]
pub(crate) enum PayloadKind {
    /// HLSL source compiled through `d3dx9_43!D3DXCompileShader` and cached.
    Hlsl,
}

/// One validated override target in a pack manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TargetManifest {
    /// Shader stage the target program belongs to.
    pub(crate) stage: Stage,
    /// Which program identity is matched.
    pub(crate) match_mode: MatchMode,
    /// Lowercase SHA-256 of the selected full program stream.
    pub(crate) sha256: String,
    /// Exact byte length of the selected full program stream.
    pub(crate) bytes: u32,
    /// Optional advisory role token (never used for matching).
    pub(crate) role: Option<String>,
    /// Optional display id consistency check (`ps3:<fnv>:<bytes>`).
    pub(crate) id: Option<String>,
}

/// One validated override payload in a pack manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PayloadManifest {
    /// Payload kind (`hlsl` in v1).
    pub(crate) kind: PayloadKind,
    /// Safe path relative to the pack root (`shaders/<name>.hlsl`).
    pub(crate) source: String,
    /// HLSL entry point (validated identifier).
    pub(crate) entry: String,
    /// Lowercase SHA-256 of the HLSL source file bytes.
    pub(crate) sha256: String,
}

/// One validated override entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OverrideManifest {
    /// Target selection.
    pub(crate) target: TargetManifest,
    /// Replacement payload.
    pub(crate) payload: PayloadManifest,
}

/// Validated pack manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PackManifest {
    /// Schema version (`1`).
    pub(crate) schema: i64,
    /// Pack id (must equal the pack directory name).
    pub(crate) id: String,
    /// Human-readable pack name.
    pub(crate) name: String,
    /// Pack version.
    pub(crate) version: String,
    /// Target game build pin.
    pub(crate) game_build: String,
    /// Target game file SHA-256 pin.
    pub(crate) game_file_sha256: String,
    /// Target game `.text` SHA-256 pin.
    pub(crate) game_text_sha256: String,
    /// Overrides in manifest order.
    pub(crate) overrides: Vec<OverrideManifest>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PackManifestDto {
    schema: i64,
    pack: PackInfoDto,
    overrides: Vec<OverrideDto>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PackInfoDto {
    id: String,
    name: String,
    version: String,
    game_build: String,
    game_file_sha256: String,
    game_text_sha256: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct OverrideDto {
    target: TargetDto,
    payload: PayloadDto,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TargetDto {
    stage: Stage,
    #[serde(default, rename = "match")]
    match_mode: MatchMode,
    sha256: String,
    bytes: u32,
    #[serde(default)]
    role: Option<String>,
    #[serde(default)]
    id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PayloadDto {
    kind: PayloadKind,
    source: String,
    entry: String,
    sha256: String,
}

/// Whether `id` is a valid pack identifier (`[a-z0-9][a-z0-9._-]{0,63}`).
pub(crate) fn is_valid_pack_id(id: &str) -> bool {
    if id.is_empty() || id.len() > MAX_PACK_ID_LEN {
        return false;
    }
    let bytes = id.as_bytes();
    if !bytes[0].is_ascii_lowercase() && !bytes[0].is_ascii_digit() {
        return false;
    }
    bytes[1..].iter().all(|byte| {
        byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_' | b'-')
    })
}

/// Whether `entry` is a valid HLSL entry-point identifier.
pub(crate) fn is_valid_entry(entry: &str) -> bool {
    if entry.is_empty() || entry.len() > MAX_ENTRY_LEN {
        return false;
    }
    let mut bytes = entry.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

/// Whether `source` is a normalized safe relative path under `shaders/` ending in `.hlsl`.
pub(crate) fn is_valid_source_path(source: &str) -> bool {
    if source.is_empty() || source.len() > 256 || source.contains('\\') || source.contains(':') {
        return false;
    }
    if !source.starts_with("shaders/") || !source.to_ascii_lowercase().ends_with(".hlsl") {
        return false;
    }
    source.split('/').all(|component| {
        !component.is_empty()
            && component != "."
            && component != ".."
            && !component.ends_with('.')
            && !component.ends_with(' ')
            && component
                .bytes()
                .all(|byte| byte >= 32 && !matches!(byte, b'*' | b'?' | b'"' | b'<' | b'>' | b'|'))
    })
}

/// Whether `role` is an advisory token (ASCII graphic without whitespace).
fn is_valid_role(role: &str) -> bool {
    !role.is_empty()
        && role.len() <= MAX_ROLE_LEN
        && role.bytes().all(|byte| byte.is_ascii_graphic())
}

/// Validate an optional target display id against the target stage and byte length.
fn validate_target_id(id: &str, stage: Stage, bytes: u32) -> Result<(), String> {
    let mut parts = id.split(':');
    let Some(prefix) = parts.next() else {
        return Err("empty target id".into());
    };
    let Some(fnv) = parts.next() else {
        return Err("target id must be <stage>:<fnv>:<bytes>".into());
    };
    let Some(size) = parts.next() else {
        return Err("target id must be <stage>:<fnv>:<bytes>".into());
    };
    if parts.next().is_some() {
        return Err("target id must be <stage>:<fnv>:<bytes>".into());
    }
    if prefix != stage.id_prefix() {
        return Err(format!(
            "target id prefix '{prefix}' does not match stage {}",
            stage.label()
        ));
    }
    if fnv.len() != 16
        || !fnv
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err("target id FNV field must be 16 lowercase hex characters".into());
    }
    let parsed: u32 = size
        .parse()
        .map_err(|_| "target id byte field must be decimal".to_string())?;
    if parsed != bytes {
        return Err(format!(
            "target id byte field {parsed} does not match target bytes {bytes}"
        ));
    }
    Ok(())
}

/// Parse and validate a `pack.toml` document against the verified build pin.
pub(crate) fn parse_manifest(text: &str, build: &BuildPin) -> Result<PackManifest, String> {
    if text.len() > MAX_MANIFEST_BYTES {
        return Err(format!(
            "pack manifest exceeds the {MAX_MANIFEST_BYTES} byte limit"
        ));
    }
    let dto: PackManifestDto =
        toml::from_str(text).map_err(|error| format!("invalid pack manifest: {error}"))?;
    if dto.schema != 1 {
        return Err(format!(
            "unsupported pack schema {}; expected 1",
            dto.schema
        ));
    }
    let id = dto.pack.id;
    if !is_valid_pack_id(&id) {
        return Err(format!(
            "invalid pack id '{id}'; expected [a-z0-9][a-z0-9._-]{{0,63}}"
        ));
    }
    for (label, value) in [
        ("pack.name", &dto.pack.name),
        ("pack.version", &dto.pack.version),
    ] {
        if value.is_empty() || value.len() > 128 {
            return Err(format!("{label} must be 1..=128 bytes"));
        }
    }
    if dto.pack.game_build != build.game_build {
        return Err(format!(
            "pack targets game build '{}' but this build is '{}'",
            dto.pack.game_build, build.game_build
        ));
    }
    if dto.pack.game_file_sha256 != build.game_file_sha256
        || decode_sha256_hex(&dto.pack.game_file_sha256).is_none()
    {
        return Err("pack game_file_sha256 does not match the verified game executable".into());
    }
    if dto.pack.game_text_sha256 != build.game_text_sha256
        || decode_sha256_hex(&dto.pack.game_text_sha256).is_none()
    {
        return Err("pack game_text_sha256 does not match the verified game .text section".into());
    }
    let max_overrides = limits().max_overrides_per_pack;
    if dto.overrides.is_empty() || dto.overrides.len() > max_overrides {
        return Err(format!(
            "overrides count must be within 1..={max_overrides} (set {} to raise)",
            super::limits::MAX_OVERRIDES_PER_PACK_ENV
        ));
    }
    let mut overrides = Vec::with_capacity(dto.overrides.len());
    let mut seen_targets = std::collections::BTreeSet::new();
    let mut seen_ids = std::collections::BTreeSet::new();
    for (index, raw) in dto.overrides.into_iter().enumerate() {
        let target = raw.target;
        let payload = raw.payload;
        if decode_sha256_hex(&target.sha256).is_none() {
            return Err(format!(
                "overrides[{index}].target.sha256 must be 64 lowercase hex characters"
            ));
        }
        if target.bytes < 8 || target.bytes as usize > MAX_PROGRAM_BYTES || target.bytes % 4 != 0 {
            return Err(format!(
                "overrides[{index}].target.bytes must be a 4-byte-aligned length within 8..={MAX_PROGRAM_BYTES}"
            ));
        }
        if let Some(role) = &target.role
            && !is_valid_role(role)
        {
            return Err(format!(
                "overrides[{index}].target.role must be 1..={MAX_ROLE_LEN} printable ASCII characters"
            ));
        }
        if let Some(id) = &target.id {
            validate_target_id(id, target.stage, target.bytes)
                .map_err(|error| format!("overrides[{index}].target.id: {error}"))?;
            if !seen_ids.insert((target.stage, id.clone())) {
                return Err(format!("duplicate target id '{id}'"));
            }
        }
        let key = (
            target.stage,
            target.match_mode,
            target.sha256.clone(),
            target.bytes,
        );
        if !seen_targets.insert(key) {
            return Err(format!(
                "duplicate target (stage={}, match={}, sha256={}, bytes={})",
                target.stage.label(),
                target.match_mode.label(),
                target.sha256,
                target.bytes
            ));
        }
        if payload.kind != PayloadKind::Hlsl {
            return Err(format!("overrides[{index}].payload.kind is not supported"));
        }
        if !is_valid_source_path(&payload.source) {
            return Err(format!(
                "overrides[{index}].payload.source must be a safe relative path under shaders/ ending in .hlsl"
            ));
        }
        if !is_valid_entry(&payload.entry) {
            return Err(format!(
                "overrides[{index}].payload.entry must be an HLSL identifier within 1..={MAX_ENTRY_LEN} characters"
            ));
        }
        if decode_sha256_hex(&payload.sha256).is_none() {
            return Err(format!(
                "overrides[{index}].payload.sha256 must be 64 lowercase hex characters"
            ));
        }
        if payload.source.len() > 256 {
            return Err(format!(
                "overrides[{index}].payload.source exceeds 256 bytes"
            ));
        }
        overrides.push(OverrideManifest {
            target: TargetManifest {
                stage: target.stage,
                match_mode: target.match_mode,
                sha256: target.sha256,
                bytes: target.bytes,
                role: target.role,
                id: target.id,
            },
            payload: PayloadManifest {
                kind: payload.kind,
                source: payload.source,
                entry: payload.entry,
                sha256: payload.sha256,
            },
        });
    }
    Ok(PackManifest {
        schema: 1,
        id,
        name: dto.pack.name,
        version: dto.pack.version,
        game_build: dto.pack.game_build,
        game_file_sha256: dto.pack.game_file_sha256,
        game_text_sha256: dto.pack.game_text_sha256,
        overrides,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pin() -> BuildPin {
        BuildPin::from_config()
    }

    fn digest(ch: char) -> String {
        std::iter::repeat_n(ch, 64).collect()
    }

    fn valid_manifest() -> String {
        format!(
            r#"schema = 1
[pack]
id = "terrain-tint"
name = "Terrain Tint"
version = "0.1.0"
game_build = "{game}"
game_file_sha256 = "{file}"
game_text_sha256 = "{text}"

[[overrides]]
[overrides.target]
stage = "ps"
match = "baseline"
sha256 = "{target}"
bytes = 576
role = "terrain-ps"
[overrides.payload]
kind = "hlsl"
source = "shaders/tint.hlsl"
entry = "main"
sha256 = "{payload}"
"#,
            game = SUPPORTED_GAME_VERSION,
            file = SUPPORTED_GAME_FILE_SHA256,
            text = SUPPORTED_GAME_TEXT_SHA256,
            target = digest('a'),
            payload = digest('b'),
        )
    }

    #[test]
    fn valid_manifest_round_trips_typed_fields() {
        let manifest = parse_manifest(&valid_manifest(), &pin()).expect("valid manifest");
        assert_eq!(manifest.id, "terrain-tint");
        assert_eq!(manifest.overrides.len(), 1);
        let target = &manifest.overrides[0].target;
        assert_eq!(target.stage, Stage::Ps);
        assert_eq!(target.match_mode, MatchMode::Baseline);
        assert_eq!(target.bytes, 576);
        assert_eq!(target.role.as_deref(), Some("terrain-ps"));
        let payload = &manifest.overrides[0].payload;
        assert_eq!(payload.kind, PayloadKind::Hlsl);
        assert_eq!(payload.source, "shaders/tint.hlsl");
        assert_eq!(payload.entry, "main");
    }

    #[test]
    fn unknown_fields_and_bad_schema_are_rejected() {
        let mut text = valid_manifest();
        text = text.replace("version = \"0.1.0\"", "version = \"0.1.0\"\nunknown = 1");
        assert!(
            parse_manifest(&text, &pin())
                .unwrap_err()
                .contains("unknown field")
        );
        let text = valid_manifest().replace("schema = 1", "schema = 2");
        assert!(
            parse_manifest(&text, &pin())
                .unwrap_err()
                .contains("schema")
        );
    }

    #[test]
    fn game_pins_and_digests_are_enforced() {
        let text = valid_manifest().replace(SUPPORTED_GAME_FILE_SHA256, &digest('c'));
        assert!(
            parse_manifest(&text, &pin())
                .unwrap_err()
                .contains("game_file_sha256")
        );
        let text = valid_manifest().replace(&digest('a'), "not-a-digest");
        assert!(
            parse_manifest(&text, &pin())
                .unwrap_err()
                .contains("target.sha256")
        );
        let text = valid_manifest().replace("entry = \"main\"", "entry = \"1main\"");
        assert!(parse_manifest(&text, &pin()).unwrap_err().contains("entry"));
    }

    fn assessment(
        verified_file: bool,
        file_sha256: &str,
        raw_text_sha256: &str,
    ) -> BuildAssessment {
        BuildAssessment {
            file_sha256: file_sha256.to_string(),
            text_sha256: Some(raw_text_sha256.to_string()),
            machine: crate::pe::COFF_MACHINE_X86,
            image_base: 0x0040_0000,
            image_size: 4 * 1024 * 1024,
            verified_retail_file: verified_file,
            verified_retail_text: false,
        }
    }

    #[test]
    fn verified_retail_bootstrap_pins_loaded_text_not_raw_disk_digest() {
        // The live retail executable is packed on disk: `pe::BuildAssessment::text_sha256` reports
        // the raw on-disk digest (observed prefix `21f990de…`), while packs pin the canonical
        // loaded `.text` digest (`SUPPORTED_GAME_TEXT_SHA256`, `d187c192…`). Old code built the
        // pin from the raw digest, so `is_verified_retail()` turned false and the bridge disabled.
        let raw_disk_text = format!("21f990de{}", "0".repeat(56));
        assert_ne!(raw_disk_text, SUPPORTED_GAME_TEXT_SHA256);
        let assessment = assessment(true, SUPPORTED_GAME_FILE_SHA256, &raw_disk_text);

        let pin = BuildPin::for_bootstrap(Some(&assessment), true).expect("verified build admits");
        assert!(pin.is_verified_retail());
        assert_eq!(pin.game_file_sha256, SUPPORTED_GAME_FILE_SHA256);
        assert_eq!(pin.game_text_sha256, SUPPORTED_GAME_TEXT_SHA256);
        assert_ne!(pin.game_text_sha256, raw_disk_text);
        // The canonical PoC pack pin (loaded `.text`) validates; a pack pinned to the raw disk
        // digest is rejected.
        assert!(parse_manifest(&valid_manifest(), &pin).is_ok());
        let raw_pin_pack = valid_manifest().replace(SUPPORTED_GAME_TEXT_SHA256, &raw_disk_text);
        assert!(
            parse_manifest(&raw_pin_pack, &pin)
                .unwrap_err()
                .contains("game_text_sha256")
        );
    }

    #[test]
    fn disabled_or_unverified_build_is_not_admitted() {
        let raw_disk_text = format!("21f990de{}", "0".repeat(56));
        let verified = assessment(true, SUPPORTED_GAME_FILE_SHA256, &raw_disk_text);
        assert!(BuildPin::for_bootstrap(Some(&verified), false).is_none());
        assert!(BuildPin::for_bootstrap(None, true).is_none());

        let mut unverified = verified.clone();
        unverified.verified_retail_file = false;
        unverified.file_sha256 = digest('d');
        assert!(BuildPin::for_bootstrap(Some(&unverified), true).is_none());

        let mut inconsistent = verified;
        inconsistent.file_sha256 = digest('e');
        assert!(BuildPin::for_bootstrap(Some(&inconsistent), true).is_none());
    }

    #[test]
    fn unsafe_source_paths_and_duplicate_targets_are_rejected() {
        let text = valid_manifest().replace("shaders/tint.hlsl", "../escape.hlsl");
        assert!(
            parse_manifest(&text, &pin())
                .unwrap_err()
                .contains("source")
        );
        let text = valid_manifest().replace("shaders/tint.hlsl", "shaders/../x.hlsl");
        assert!(
            parse_manifest(&text, &pin())
                .unwrap_err()
                .contains("source")
        );
        let mut duplicate = valid_manifest();
        let block = duplicate
            .split("[[overrides]]")
            .nth(1)
            .expect("override block")
            .to_string();
        duplicate.push_str("\n[[overrides]]");
        duplicate.push_str(&block);
        assert!(
            parse_manifest(&duplicate, &pin())
                .unwrap_err()
                .contains("duplicate target")
        );
    }

    #[test]
    fn pack_ids_entries_and_source_paths_are_pinned() {
        assert!(is_valid_pack_id("terrain-tint"));
        assert!(is_valid_pack_id("a.b_c-9"));
        assert!(!is_valid_pack_id("Terrain"));
        assert!(!is_valid_pack_id("../bad"));
        assert!(is_valid_entry("main"));
        assert!(!is_valid_entry(""));
        assert!(is_valid_source_path("shaders/tint.hlsl"));
        assert!(!is_valid_source_path("shaders/a\\b.hlsl"));
        assert!(!is_valid_source_path("other/tint.hlsl"));
        assert!(!is_valid_source_path("shaders/tint.txt"));
    }
}
