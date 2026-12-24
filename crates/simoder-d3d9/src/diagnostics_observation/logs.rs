//! `logs` observation: bounded, host-owned tail/search of the loader diagnostic log.
//!
//! The scan is bounded to the last [`MAX_SCAN_BYTES`] bytes of `<owner logs dir>/sc13modloader.log`,
//! keeps at most [`MAX_RETURNED_LINES`] newest matches, and clips each returned line to
//! [`MAX_LINE_CHARS`] Unicode scalar values. It never accepts a caller path and never reads
//! `config.toon`/`native_trust.toon` or any other file.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use serde::Deserialize;
use serde_json::{Value, json};

use super::ObservationError;

/// Log file name owned by the loader's always-on file sink.
const LOG_FILE_NAME: &str = "sc13modloader.log";
/// Bytes scanned from the end of the log file.
pub(crate) const MAX_SCAN_BYTES: u64 = 1024 * 1024;
/// Maximum number of returned lines.
pub(crate) const MAX_RETURNED_LINES: usize = 200;
/// Default number of returned lines.
pub(crate) const DEFAULT_RETURNED_LINES: usize = 100;
/// Maximum characters kept from one returned line.
pub(crate) const MAX_LINE_CHARS: usize = 1024;
/// Raw UTF-8 byte pre-budget across selected lines, applied before serialization.
///
/// Raw bytes are not a safe JSON-size bound because control characters, quotes, backslashes and
/// multi-byte text expand under escaping; [`MAX_SERIALIZED_RESPONSE_BYTES`] is the authoritative
/// response bound.
const MAX_RETURNED_LINE_BYTES: usize = 96 * 1024;
/// Maximum serialized JSON response size for the `logs` observation (240 KiB).
///
/// Oldest selected lines are dropped until the complete serialized response fits this budget,
/// leaving headroom below the 256 KiB observation envelope cap even when every line is heavily
/// escaped (for example U+0001 or quotes and backslashes).
const MAX_SERIALIZED_RESPONSE_BYTES: usize = 240 * 1024;
/// Maximum bytes accepted for the `contains` filter.
const MAX_CONTAINS_BYTES: usize = 256;
/// Maximum bytes accepted for a source/mod-id token.
const MAX_TOKEN_BYTES: usize = 64;

/// Strict request DTO for the `logs` observation.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct LogsRequest {
    #[serde(default)]
    limit: Option<u32>,
    #[serde(default)]
    contains: Option<String>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    level: Option<String>,
    #[serde(default)]
    mod_id: Option<String>,
}

/// Validated filters and limits for one log query.
struct ValidatedRequest {
    limit: usize,
    contains: Option<String>,
    source: Option<String>,
    level: Option<&'static str>,
    mod_id: Option<String>,
}

/// Parse and validate one `logs` request object.
fn parse_request(request: &Value) -> Result<ValidatedRequest, ObservationError> {
    let dto: LogsRequest = serde_json::from_value(request.clone())
        .map_err(|error| ObservationError::invalid(format!("invalid logs request: {error}")))?;
    let limit = dto.limit.unwrap_or(DEFAULT_RETURNED_LINES as u32) as usize;
    if !(1..=MAX_RETURNED_LINES).contains(&limit) {
        return Err(ObservationError::invalid(format!(
            "logs.limit must be 1..={MAX_RETURNED_LINES}"
        )));
    }
    let contains = match dto.contains {
        Some(value) => {
            if value.is_empty() || value.len() > MAX_CONTAINS_BYTES {
                return Err(ObservationError::invalid(format!(
                    "logs.contains must be 1..={MAX_CONTAINS_BYTES} bytes"
                )));
            }
            Some(value)
        }
        None => None,
    };
    let source = match dto.source {
        Some(value) => {
            validate_token(&value, "logs.source")?;
            Some(value)
        }
        None => None,
    };
    let mod_id = match dto.mod_id {
        Some(value) => {
            validate_token(&value, "logs.modId")?;
            Some(value)
        }
        None => None,
    };
    let level = match dto.level {
        Some(value) => Some(parse_level(&value)?),
        None => None,
    };
    Ok(ValidatedRequest {
        limit,
        contains,
        source,
        level,
        mod_id,
    })
}

/// Validate an ASCII token used for exact bracket-tag matching.
fn validate_token(value: &str, field: &str) -> Result<(), ObservationError> {
    if value.is_empty()
        || value.len() > MAX_TOKEN_BYTES
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    {
        return Err(ObservationError::invalid(format!(
            "{field} must be 1..={MAX_TOKEN_BYTES} ASCII token characters"
        )));
    }
    Ok(())
}

/// Map a requested level name to the uppercase token written in the log line.
fn parse_level(value: &str) -> Result<&'static str, ObservationError> {
    match value {
        "trace" => Ok("TRACE"),
        "debug" => Ok("DEBUG"),
        "info" => Ok("INFO"),
        "warn" | "warning" => Ok("WARN"),
        "error" => Ok("ERROR"),
        "patch" => Ok("PATCH"),
        other => Err(ObservationError::invalid(format!(
            "logs.level '{other}' is not trace|debug|info|warn|warning|error|patch"
        ))),
    }
}

/// Clip `line` to at most [`MAX_LINE_CHARS`] Unicode scalar values, appending `…` when shortened.
fn clip_line(line: &str) -> (String, bool) {
    if line.chars().count() <= MAX_LINE_CHARS {
        return (line.to_owned(), false);
    }
    let mut clipped: String = line.chars().take(MAX_LINE_CHARS - 1).collect();
    clipped.push('…');
    (clipped, true)
}

/// Whether `line` passes every active filter.
fn line_matches(line: &str, filters: &ValidatedRequest) -> bool {
    if let Some(contains) = &filters.contains
        && !line.contains(contains.as_str())
    {
        return false;
    }
    if let Some(source) = &filters.source
        && !line.contains(&format!("[{source}]"))
    {
        return false;
    }
    if let Some(level) = filters.level
        && !line.contains(&format!("[{level}]"))
    {
        return false;
    }
    if let Some(mod_id) = &filters.mod_id
        && !line.contains(&format!("[{mod_id}]"))
    {
        return false;
    }
    true
}

/// Build the `available:false` response for a missing log file.
fn missing_response(observed_at_unix_ms: u64, limit: usize) -> Value {
    json!({
        "available": false,
        "schemaVersion": 1,
        "observedAtUnixMs": observed_at_unix_ms,
        "source": LOG_FILE_NAME,
        "reason": "log-missing",
        "limit": limit,
        "matched": 0,
        "returned": 0,
        "scannedBytes": 0,
        "truncated": false,
        "lines": [],
    })
}

/// Read the bounded log tail and evaluate one `logs` request.
///
/// `logs_dir` is supplied by the host from the active owner's verified path record; it is never
/// taken from the caller's request.
pub(crate) fn snapshot(
    request: &Value,
    logs_dir: &Path,
    observed_at_unix_ms: u64,
) -> Result<Value, ObservationError> {
    let filters = parse_request(request)?;
    let path = logs_dir.join(LOG_FILE_NAME);
    let metadata = match std::fs::metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(missing_response(observed_at_unix_ms, filters.limit));
        }
        Err(error) => {
            return Err(ObservationError::operation(format!(
                "failed reading log metadata: {error}"
            )));
        }
    };
    let file_len = metadata.len();
    let scan_start = file_len.saturating_sub(MAX_SCAN_BYTES);
    let scan_truncated = scan_start > 0;
    let mut file = File::open(&path).map_err(|error| {
        ObservationError::operation(format!("failed opening loader log: {error}"))
    })?;
    file.seek(SeekFrom::Start(scan_start)).map_err(|error| {
        ObservationError::operation(format!("failed seeking loader log: {error}"))
    })?;
    let mut raw =
        Vec::with_capacity(file_len.saturating_sub(scan_start).min(MAX_SCAN_BYTES) as usize);
    (&mut file)
        .take(MAX_SCAN_BYTES)
        .read_to_end(&mut raw)
        .map_err(|error| {
            ObservationError::operation(format!("failed reading loader log: {error}"))
        })?;
    let scanned_bytes = raw.len();
    if scan_start > 0 {
        // Drop the partial first line clipped by the scan window; no complete line is split.
        match raw.iter().position(|byte| *byte == b'\n') {
            Some(newline) => {
                raw.drain(..=newline);
            }
            None => raw.clear(),
        }
    }
    let text = String::from_utf8_lossy(&raw);
    let mut matched = 0usize;
    let mut returned: VecDeque<String> = VecDeque::with_capacity(filters.limit);
    let mut returned_bytes = 0usize;
    let mut any_line_truncated = false;
    for line in text.lines() {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if !line_matches(line, &filters) {
            continue;
        }
        matched += 1;
        let (clipped, was_clipped) = clip_line(line);
        any_line_truncated |= was_clipped;
        if returned.len() == filters.limit
            && let Some(removed) = returned.pop_front()
        {
            returned_bytes = returned_bytes.saturating_sub(removed.len());
        }
        returned_bytes = returned_bytes.saturating_add(clipped.len());
        returned.push_back(clipped);
    }
    while returned_bytes > MAX_RETURNED_LINE_BYTES {
        let Some(removed) = returned.pop_front() else {
            break;
        };
        returned_bytes = returned_bytes.saturating_sub(removed.len());
    }
    let mut lines: Vec<String> = returned.into_iter().collect();
    let mut truncated = scan_truncated || matched > lines.len() || any_line_truncated;
    loop {
        let value = json!({
            "available": true,
            "schemaVersion": 1,
            "observedAtUnixMs": observed_at_unix_ms,
            "source": LOG_FILE_NAME,
            "limit": filters.limit,
            "matched": matched,
            "returned": lines.len(),
            "scannedBytes": scanned_bytes,
            "truncated": truncated,
            "lines": &lines,
        });
        let serialized_len = serde_json::to_vec(&value)
            .map_err(|error| {
                ObservationError::operation(format!("failed serializing logs response: {error}"))
            })?
            .len();
        if serialized_len <= MAX_SERIALIZED_RESPONSE_BYTES {
            return Ok(value);
        }
        if lines.is_empty() {
            return Err(ObservationError::operation(
                "logs response envelope exceeds serialized budget".to_string(),
            ));
        }
        // Drop the oldest selected line and retry; `truncated` and `returned` follow the trim.
        lines.remove(0);
        truncated = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn write_log(dir: &Path, lines: &[&str]) {
        let logs = dir.join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(logs.join(LOG_FILE_NAME), lines.join("\n") + "\n").unwrap();
        // `snapshot` receives the logs directory directly.
        let _ = dir;
    }

    fn log_dir(root: &Path) -> std::path::PathBuf {
        root.join("logs")
    }

    #[test]
    fn missing_log_reports_unavailable_without_error() {
        let root = tempdir().unwrap();
        let value = snapshot(&json!({}), &log_dir(root.path()), 11).unwrap();
        assert_eq!(value["available"], false);
        assert_eq!(value["reason"], "log-missing");
        assert_eq!(value["source"], "sc13modloader.log");
        assert_eq!(value["observedAtUnixMs"], 11);
        assert_eq!(value["lines"], json!([]));
    }

    #[test]
    fn filters_source_level_mod_and_substring_and_keeps_newest_limit() {
        let root = tempdir().unwrap();
        write_log(
            root.path(),
            &[
                "[LOADER] [simoder.region] [INFO] region-load load-result ok",
                "[LOADER] [simoder.region] [WARN] region-load stage=load-result reason=unknown",
                "[MOD] [simoder.diagnostics] [INFO] hello from diagnostics",
                "[LOADER] [simoder.region] [WARN] region-load stage=save-scan reason=unknown",
            ],
        );
        let dir = log_dir(root.path());
        let by_source = snapshot(&json!({"source": "simoder.region"}), &dir, 1).unwrap();
        assert_eq!(by_source["matched"], 3);
        assert_eq!(by_source["returned"], 3);
        let by_level = snapshot(&json!({"level": "warn"}), &dir, 1).unwrap();
        assert_eq!(by_level["matched"], 2);
        let by_mod = snapshot(&json!({"modId": "simoder.diagnostics"}), &dir, 1).unwrap();
        assert_eq!(by_mod["matched"], 1);
        assert_eq!(
            by_mod["lines"][0],
            "[MOD] [simoder.diagnostics] [INFO] hello from diagnostics"
        );
        let by_text = snapshot(&json!({"contains": "save-scan"}), &dir, 1).unwrap();
        assert_eq!(by_text["matched"], 1);
        let limited = snapshot(&json!({"source": "simoder.region", "limit": 2}), &dir, 1).unwrap();
        assert_eq!(limited["matched"], 3);
        assert_eq!(limited["returned"], 2);
        assert_eq!(limited["truncated"], true);
        assert!(
            limited["lines"][0]
                .as_str()
                .unwrap()
                .contains("reason=unknown")
        );
        assert!(limited["lines"][1].as_str().unwrap().contains("save-scan"));
    }

    #[test]
    fn long_lines_are_clipped_and_flagged() {
        let root = tempdir().unwrap();
        let long = "x".repeat(MAX_LINE_CHARS + 20);
        write_log(
            root.path(),
            &[&format!("[LOADER] [simoder.region] [INFO] {long}")],
        );
        let value = snapshot(&json!({}), &log_dir(root.path()), 1).unwrap();
        assert_eq!(value["returned"], 1);
        assert_eq!(value["truncated"], true);
        let line = value["lines"][0].as_str().unwrap();
        assert_eq!(line.chars().count(), MAX_LINE_CHARS);
        assert!(line.ends_with('…'));
    }

    #[test]
    fn invalid_requests_and_unknown_fields_are_rejected() {
        let root = tempdir().unwrap();
        let dir = log_dir(root.path());
        for request in [
            json!({"unknown": 1}),
            json!({"limit": 0}),
            json!({"limit": 201}),
            json!({"contains": ""}),
            json!({"source": "bad source"}),
            json!({"modId": "a/b"}),
            json!({"level": "verbose"}),
        ] {
            assert!(
                matches!(
                    snapshot(&request, &dir, 1),
                    Err(ObservationError::Invalid(_))
                ),
                "{request}"
            );
        }
    }

    #[test]
    fn scan_is_bounded_to_the_last_megabyte_and_drops_a_partial_first_line() {
        let root = tempdir().unwrap();
        let logs = log_dir(root.path());
        std::fs::create_dir_all(&logs).unwrap();
        let filler = "z".repeat(1024);
        let mut content = String::new();
        // A first line that will be cut by the 1 MiB window, then a complete line at the end.
        content.push_str("[LOADER] [simoder.region] [INFO] old\n");
        while content.len() < (MAX_SCAN_BYTES as usize) + 32 {
            content.push_str(&filler);
            content.push('\n');
        }
        content.push_str("[LOADER] [simoder.region] [INFO] recent-marker\n");
        std::fs::write(logs.join(LOG_FILE_NAME), content).unwrap();
        let value = snapshot(&json!({"contains": "recent-marker"}), &logs, 1).unwrap();
        assert_eq!(value["matched"], 1);
        assert_eq!(value["returned"], 1);
        assert_eq!(value["truncated"], true);
        assert_eq!(
            value["lines"][0],
            "[LOADER] [simoder.region] [INFO] recent-marker"
        );
    }

    #[test]
    fn returned_lines_respect_the_response_byte_budget() {
        let root = tempdir().unwrap();
        let filler = "x".repeat(800);
        let lines: Vec<String> = (0..150)
            .map(|index| format!("[LOADER] [simoder.region] [INFO] line-{index} {filler}"))
            .collect();
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        write_log(root.path(), &refs);
        let value = snapshot(&json!({"limit": 200}), &log_dir(root.path()), 1).unwrap();
        assert_eq!(value["matched"], 150);
        let returned = value["returned"].as_u64().unwrap() as usize;
        assert!(returned > 0 && returned < 150, "returned {returned}");
        assert_eq!(value["truncated"], true);
        // The full JSON response stays under the documented 256 KiB observation bound.
        let encoded = serde_json::to_vec(&value).unwrap();
        assert!(
            encoded.len() < super::super::MAX_OBSERVATION_RESPONSE_BYTES,
            "{} bytes",
            encoded.len()
        );
        // Newest matches are kept and oldest selected lines are dropped.
        assert!(
            value["lines"]
                .as_array()
                .unwrap()
                .last()
                .unwrap()
                .as_str()
                .unwrap()
                .contains("line-149")
        );
    }

    #[test]
    fn escaped_control_quotes_backslashes_and_emoji_stay_within_the_serialized_response_budget() {
        let root = tempdir().unwrap();
        // 1024 Unicode scalar values per line: U+0001, a quote, a backslash and an emoji.
        // Raw bytes are small, but JSON escaping expands U+0001 to six bytes and quotes/backslashes
        // to two each; 200 such lines would be far over 256 KiB without escaped-size budgeting.
        let body = "\u{0001}\"\\😀".repeat(MAX_LINE_CHARS / 4);
        assert_eq!(body.chars().count(), MAX_LINE_CHARS);
        let lines: Vec<String> = (0..200)
            .map(|index| format!("[LOADER] [simoder.region] [INFO] escaped-{index} {body}"))
            .collect();
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        write_log(root.path(), &refs);
        let value = snapshot(&json!({"limit": 200}), &log_dir(root.path()), 1).unwrap();
        assert_eq!(value["matched"], 200);
        let returned = value["returned"].as_u64().unwrap() as usize;
        assert!(returned > 0 && returned < 200, "returned {returned}");
        assert_eq!(value["truncated"], true);
        assert_eq!(value["lines"].as_array().unwrap().len(), returned);
        let encoded = serde_json::to_vec(&value).unwrap();
        assert!(
            encoded.len() <= MAX_SERIALIZED_RESPONSE_BYTES,
            "{} bytes exceeds the serialized budget",
            encoded.len()
        );
        assert!(
            encoded.len() < super::super::MAX_OBSERVATION_RESPONSE_BYTES,
            "{} bytes exceeds the observation bound",
            encoded.len()
        );
        // The wire form must not contain a raw U+0001 byte; the escaped JSON round-trips intact.
        assert!(!encoded.contains(&0x01));
        let decoded: Value = serde_json::from_slice(&encoded).unwrap();
        assert_eq!(decoded, value);
        // Newest matches are kept and oldest selected lines are dropped.
        assert!(
            value["lines"]
                .as_array()
                .unwrap()
                .last()
                .unwrap()
                .as_str()
                .unwrap()
                .contains("escaped-199")
        );
    }
}
