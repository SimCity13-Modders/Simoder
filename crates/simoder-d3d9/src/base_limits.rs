#![forbid(unsafe_code)]

//! Host-owned optional Base budget overrides (`SIMODER_BASE_LIMITS`) forwarded to Simoder-Base.
//!
//! The host never interprets individual budget values: it parses a bounded JSON object with the
//! `ui`, `dag`, `registry`, `consent` and `events` areas, exposes it to Base as
//! `__simoder_base.config.base.limits`, and forwards the `events` area in the UI sync packet as
//! `limits.events`. Base validates, clamps and defaults every field and reports invalid values;
//! when the variable is absent or unreadable the documented Base defaults apply unchanged.
//!
//! `SIMODER_BASE_LIMITS` accepts either an inline JSON object or a path to a JSON file (at most
//! 64 KiB); the configuration is read once per process.

use std::fs::File;
use std::io::Read as _;
use std::path::Path;
use std::sync::OnceLock;

use serde_json::{Value, json};

/// Environment variable selecting the optional Base budget override configuration.
pub(crate) const ENV_VAR: &str = "SIMODER_BASE_LIMITS";
/// Maximum accepted configuration size (inline or file).
const MAX_CONFIG_BYTES: usize = 64 * 1024;

static CONFIG: OnceLock<Option<Value>> = OnceLock::new();

/// Parse a bounded JSON object; returns `None` for oversized, malformed or non-object input.
pub(crate) fn parse_config(text: &str) -> Option<Value> {
    if text.len() > MAX_CONFIG_BYTES {
        return None;
    }
    let value: Value = serde_json::from_str(text).ok()?;
    value.is_object().then_some(value)
}

/// Read the configured JSON text from an inline object or a bounded regular file.
fn read_config_source(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('{') {
        return (trimmed.len() <= MAX_CONFIG_BYTES).then(|| trimmed.to_owned());
    }
    let path = Path::new(trimmed);
    let metadata = std::fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_CONFIG_BYTES as u64 {
        return None;
    }
    let file = File::open(path).ok()?;
    let mut text = String::new();
    file.take((MAX_CONFIG_BYTES + 1) as u64)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() <= MAX_CONFIG_BYTES).then_some(text)
}

/// Resolve the optional host configuration once from [`ENV_VAR`].
pub(crate) fn config() -> Option<Value> {
    CONFIG
        .get_or_init(|| {
            std::env::var(ENV_VAR)
                .ok()
                .and_then(|raw| read_config_source(&raw))
                .and_then(|text| parse_config(&text))
        })
        .clone()
}

/// Build the private Base host table fragment `{ base: { limits: <config> } }`.
pub(crate) fn host_config_table() -> Option<Value> {
    config().map(|limits| json!({"base": {"limits": limits}}))
}

/// Build the UI sync packet `limits` object `{ events: <events area> }`, when configured.
pub(crate) fn ui_packet_limits() -> Option<Value> {
    let config = config()?;
    let events = config.get("events")?;
    events.is_object().then(|| json!({"events": events}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bounded_json_objects_only() {
        assert!(parse_config(r#"{"events":{"queue":128}}"#).is_some());
        assert!(parse_config("[]").is_none());
        assert!(parse_config("not json").is_none());
        assert!(parse_config(&"x".repeat(MAX_CONFIG_BYTES + 1)).is_none());
    }

    #[test]
    fn inline_source_is_trimmed_and_preserved() {
        let text = read_config_source("  {\"ui\":{\"nodeDepth\":16}}  ").unwrap();
        assert_eq!(text, "{\"ui\":{\"nodeDepth\":16}}");
        assert!(read_config_source("   ").is_none());
    }
}
