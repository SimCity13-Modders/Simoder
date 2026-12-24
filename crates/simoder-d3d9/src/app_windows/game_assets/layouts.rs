#![forbid(unsafe_code)]

//! Raw declarative `.layout` (`0x67771F5C` / `0x0B074E5A`) index resolution and metadata.
//!
//! The host only resolves asset references and returns raw JSON; recursive `layoutPath` inlining,
//! control-ID selection and module merging are Base UI semantics.

use serde::Serialize;

/// DBPF type identifier for declarative SimCity `.layout` JSON payloads.
pub const TYPE_LAYOUT: u32 = simoder_formats::symbol_dictionary::JAVASCRIPT_TYPE_ID;
/// DBPF group identifier for UI `.layout` resources.
pub const GROUP_LAYOUT: u32 = 0x0B07_4E5A;

/// Summary metadata for a discovered declarative `.layout` resource.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GameLayoutSummary {
    /// Uppercase 8-digit hex instance identifier (e.g. `"154B8B98"`).
    pub instance: String,
    /// Root `comment` string from the layout JSON, if present.
    pub comment: String,
    /// Uncompressed payload size in bytes.
    pub size_bytes: u32,
}

/// Compute SimCity's lowercase FNV-1 filename-stem hash (`0x811c9dc5 * 0x01000193 ^ byte`).
pub fn fnv1_lower(stem: &str) -> u32 {
    stem.to_ascii_lowercase()
        .bytes()
        .fold(0x811c_9dc5u32, |h, b| {
            h.wrapping_mul(0x0100_0193) ^ u32::from(b)
        })
}

/// Resolve a `.layout` reference (`"0x154B8B98"`, `"154B8B98"`, or `"Layouts/Palette/SpeedPanel.js"`)
/// to its verified DBPF instance ID without executing any JavaScript.
pub fn resolve_layout_instance(reference: &str) -> Result<u32, String> {
    let trimmed = reference.trim();
    if trimmed.is_empty()
        || trimmed.len() > 256
        || !trimmed.is_ascii()
        || trimmed.contains("..")
        || trimmed.contains([':', '?', '#', '%', '\0'])
    {
        return Err(format!("invalid layout reference '{reference}'"));
    }
    let hex_part = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"));
    if let Some(hex) = hex_part {
        return u32::from_str_radix(hex, 16)
            .map_err(|_| format!("invalid hex layout id '{reference}'"));
    }
    if trimmed.len() == 8 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return u32::from_str_radix(trimmed, 16)
            .map_err(|_| format!("invalid hex layout id '{reference}'"));
    }

    let name = trimmed.rsplit(['/', '\\']).next().unwrap_or_default();
    let stem = name
        .strip_suffix(".js")
        .or_else(|| name.strip_suffix(".json"))
        .ok_or_else(|| format!("unsupported declarative layout reference '{reference}'"))?;
    if stem.is_empty()
        || !stem
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b' '))
    {
        return Err(format!("invalid layout filename '{reference}'"));
    }
    Ok(match stem.to_ascii_lowercase().as_str() {
        "categorybuttonwithicon2" => 0x33B3_7BAE,
        "budgetbutton" => 0xDE28_6E0E,
        _ => fnv1_lower(stem),
    })
}

/// Extract the root `"comment"` field from a raw layout payload for index summaries.
pub fn extract_layout_comment(bytes: &[u8]) -> String {
    let payload = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let text = String::from_utf8_lossy(payload);
    text.split("\"comment\"")
        .nth(1)
        .and_then(|rest| rest.split('"').nth(1))
        .unwrap_or("")
        .to_string()
}
