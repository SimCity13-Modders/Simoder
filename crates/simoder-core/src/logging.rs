//! Centralized log severities, ANSI terminal color styles, source origins, and the non-blocking
//! bounded semantic logging pipeline (`docs/logging.md`) shared across Simoder.

use std::cell::Cell;
use std::collections::VecDeque;
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};

pub use anstyle::{AnsiColor, Color, Effects, Style};
use parking_lot::Mutex;
use serde::{Deserialize, Deserializer, Serialize, de};
use strum::{EnumString, IntoStaticStr};

use crate::redaction::redact_sensitive_text;

/// Default number of log events buffered in the central non-blocking queue (`docs/logging.md`).
/// Overridable with `SIMODER_LOG_QUEUE_CAPACITY`; safety range `64..=1_048_576`.
pub const MAX_LOG_QUEUE_CAPACITY: usize = 8192;

/// Default number of queued log events drained per worker flush batch (`docs/logging.md`).
/// Overridable with `SIMODER_LOG_DRAIN_BATCH_SIZE`; safety range `1..=65_536`.
pub const LOG_DRAIN_BATCH_SIZE: usize = 256;

/// Default byte length copied from a single `OutputDebugStringA/W` or engine log message
/// (`docs/logging.md`). Overridable with `SIMODER_LOG_MAX_CAPTURED_BYTES`; safety range
/// `256..=1_048_576`.
pub const MAX_CAPTURED_LOG_BYTES: usize = 16 * 1024;

/// Environment override for the log queue capacity.
pub const LOG_QUEUE_CAPACITY_ENV: &str = "SIMODER_LOG_QUEUE_CAPACITY";
/// Environment override for the drain batch size.
pub const LOG_DRAIN_BATCH_SIZE_ENV: &str = "SIMODER_LOG_DRAIN_BATCH_SIZE";
/// Environment override for the captured-log byte bound.
pub const LOG_MAX_CAPTURED_BYTES_ENV: &str = "SIMODER_LOG_MAX_CAPTURED_BYTES";
/// Smallest accepted queue capacity (safety floor).
pub const MIN_LOG_QUEUE_CAPACITY: usize = 64;
/// Largest accepted queue capacity (memory safety ceiling).
pub const MAX_LOG_QUEUE_CAPACITY_SAFETY: usize = 1_048_576;
/// Smallest accepted drain batch size.
pub const MIN_LOG_DRAIN_BATCH_SIZE: usize = 1;
/// Largest accepted drain batch size.
pub const MAX_LOG_DRAIN_BATCH_SIZE_SAFETY: usize = 65_536;
/// Smallest accepted captured-message byte bound.
pub const MIN_CAPTURED_LOG_BYTES: usize = 256;
/// Largest accepted captured-message byte bound (`1 MiB` per record).
pub const MAX_CAPTURED_LOG_BYTES_SAFETY: usize = 1024 * 1024;

/// Effective logging-pipeline safety policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogPipelineLimits {
    /// Maximum queued records before overflow drops the newest event.
    pub queue_capacity: usize,
    /// Records drained per flush batch.
    pub drain_batch_size: usize,
    /// Bytes copied from one message before truncation and redaction.
    pub max_captured_bytes: usize,
}

impl Default for LogPipelineLimits {
    fn default() -> Self {
        Self {
            queue_capacity: MAX_LOG_QUEUE_CAPACITY,
            drain_batch_size: LOG_DRAIN_BATCH_SIZE,
            max_captured_bytes: MAX_CAPTURED_LOG_BYTES,
        }
    }
}

impl LogPipelineLimits {
    /// Resolve limits from explicit override strings; absent/invalid values use the defaults and
    /// accepted values clamp to the documented safety ranges.
    pub fn from_values(queue: Option<&str>, batch: Option<&str>, captured: Option<&str>) -> Self {
        let queue_capacity = queue
            .and_then(|raw| raw.trim().parse::<usize>().ok())
            .map_or(MAX_LOG_QUEUE_CAPACITY, |value| {
                value.clamp(MIN_LOG_QUEUE_CAPACITY, MAX_LOG_QUEUE_CAPACITY_SAFETY)
            });
        let drain_batch_size = batch
            .and_then(|raw| raw.trim().parse::<usize>().ok())
            .map_or(LOG_DRAIN_BATCH_SIZE, |value| {
                value.clamp(MIN_LOG_DRAIN_BATCH_SIZE, MAX_LOG_DRAIN_BATCH_SIZE_SAFETY)
            });
        let max_captured_bytes = captured
            .and_then(|raw| raw.trim().parse::<usize>().ok())
            .map_or(MAX_CAPTURED_LOG_BYTES, |value| {
                value.clamp(MIN_CAPTURED_LOG_BYTES, MAX_CAPTURED_LOG_BYTES_SAFETY)
            });
        Self {
            queue_capacity,
            drain_batch_size,
            max_captured_bytes,
        }
    }

    /// Resolve limits from the process environment.
    pub fn from_env() -> Self {
        let queue = std::env::var(LOG_QUEUE_CAPACITY_ENV).ok();
        let batch = std::env::var(LOG_DRAIN_BATCH_SIZE_ENV).ok();
        let captured = std::env::var(LOG_MAX_CAPTURED_BYTES_ENV).ok();
        Self::from_values(queue.as_deref(), batch.as_deref(), captured.as_deref())
    }
}

/// Console mute matches recorded before one bounded `console-mute` summary line is written (`docs/logging.md`).
pub const CONSOLE_MUTE_SUMMARY_EVERY: u64 = 1000;

/// Byte bound of one `console-mute` summary line so a long rule list can never flood the console.
pub const MAX_CONSOLE_MUTE_SUMMARY_BYTES: usize = 512;

/// Recent redacted tail lines retained for crash capture (memory bound).
const MAX_RECENT_TAIL_LINES: usize = 256;

thread_local! {
    static ODS_RECURSION_GUARD: Cell<bool> = const { Cell::new(false) };
}

/// Stable log severities shared by loader, mods, scripting, and developer console sinks.
#[derive(
    Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, EnumString, IntoStaticStr,
)]
#[strum(serialize_all = "UPPERCASE", ascii_case_insensitive)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    /// Fine-grained diagnostic tracing (rendered in light gray / standard white `\x1b[37m` for dark consoles).
    Trace,
    /// Developer debugging details (rendered in cyan).
    Debug,
    /// Standard operational information (rendered in green).
    #[default]
    Info,
    /// Recoverable anomalies and configuration caveats (rendered in bold yellow).
    #[strum(to_string = "WARN", serialize = "warning")]
    #[serde(rename = "warn")]
    Warning,
    /// Failure conditions impacting mod or hook execution (rendered in bold red).
    Error,
    /// Memory/resource patch audit records (rendered in magenta; shares filtering rank with [`LogLevel::Info`]).
    Patch,
}

impl<'de> Deserialize<'de> for LogLevel {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::from_str(&raw).map_err(|_| de::Error::custom(format!("unknown log level '{raw}'")))
    }
}

/// Semantic producer classification for centralized log events (`docs/logging.md`).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, EnumString, IntoStaticStr,
)]
#[strum(serialize_all = "UPPERCASE", ascii_case_insensitive)]
#[serde(rename_all = "UPPERCASE")]
pub enum LogSourceType {
    /// Game engine (`EAWebKit` / `OutputDebugString` / simulation logs).
    Game,
    /// Simoder core proxy and bootstrap loader.
    Loader,
    /// Third-party Lua/Luau/JS or asset mods.
    Mod,
}

impl LogLevel {
    /// Return the canonical uppercase severity label emitted across sinks
    /// (`"TRACE"`, `"DEBUG"`, `"INFO"`, `"WARN"`, `"ERROR"`, `"PATCH"`).
    pub fn as_str(self) -> &'static str {
        self.into()
    }

    /// Return `true` when this level is valid as a configured minimum verbosity threshold
    /// (every variant except internal [`LogLevel::Patch`] event markers).
    pub const fn is_threshold_level(self) -> bool {
        !matches!(self, Self::Patch)
    }

    /// Parse a configured minimum severity string case-insensitively
    /// (`"trace"`, `"debug"`, `"info"`, `"warn"` / `"warning"`, `"error"`).
    ///
    /// Rejects unrecognized labels and non-threshold variants such as `"patch"`.
    pub fn parse(text: &str) -> Option<Self> {
        Self::from_str(text)
            .ok()
            .filter(|level| level.is_threshold_level())
    }

    /// Report whether `self` passes a configured `minimum` threshold (`Patch` shares rank `2` with `Info`).
    pub const fn passes_minimum(self, minimum: Self) -> bool {
        self.rank() >= minimum.rank()
    }

    /// Return the [`anstyle::Style`] associated with this log level for ANSI terminal rendering.
    pub const fn style(self) -> Style {
        let color = match self {
            Self::Trace => AnsiColor::White,
            Self::Debug => AnsiColor::Cyan,
            Self::Info => AnsiColor::Green,
            Self::Patch => AnsiColor::Magenta,
            Self::Warning => AnsiColor::Yellow,
            Self::Error => AnsiColor::Red,
        };
        let styled = Style::new().fg_color(Some(Color::Ansi(color)));
        match self {
            Self::Warning | Self::Error => styled.bold(),
            _ => styled,
        }
    }

    /// Render [`Self::as_str`] wrapped in its ANSI color escape sequence and trailing reset.
    pub fn colored_label(self) -> String {
        let style = self.style();
        format!(
            "{}{}{}",
            style.render(),
            self.as_str(),
            style.render_reset()
        )
    }

    /// Format a centralized log line as `[{source}][{level}] {message}`, optionally coloring the level tag.
    pub fn format_event(self, source: LogSourceType, message: &str, colorize: bool) -> String {
        if colorize {
            format!("[{}][{}] {message}", source.as_str(), self.colored_label())
        } else {
            format!("[{}][{}] {message}", source.as_str(), self.as_str())
        }
    }

    const fn rank(self) -> u8 {
        match self {
            Self::Trace => 0,
            Self::Debug => 1,
            Self::Info | Self::Patch => 2,
            Self::Warning => 3,
            Self::Error => 4,
        }
    }
}

impl LogSourceType {
    /// Return the canonical uppercase source label emitted across sinks (`"GAME"`, `"LOADER"`, `"MOD"`).
    pub fn as_str(self) -> &'static str {
        self.into()
    }
}

/// Sink filter parameters controlling which queued log records are mirrored to the external DeveloperConsole (`docs/logging.md`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogConsoleFilter {
    /// Whether the external DeveloperConsole sink is enabled.
    pub enabled: bool,
    /// Whether `GAME` records are shown in the console.
    pub capture_game_logs: bool,
    /// Whether `LOADER` records are shown in the console.
    pub capture_loader_logs: bool,
    /// Whether `MOD` records are shown in the console.
    pub capture_mod_logs: bool,
    /// Minimum severity threshold rendered to the console.
    pub level: LogLevel,
}

impl Default for LogConsoleFilter {
    fn default() -> Self {
        Self {
            enabled: false,
            capture_game_logs: true,
            capture_loader_logs: true,
            capture_mod_logs: true,
            level: LogLevel::Info,
        }
    }
}

/// One semantic log event in the central bounded logging pipeline (`docs/logging.md`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogRecord {
    /// Monotonic or wall-clock millisecond timestamp.
    pub timestamp_ms: u64,
    /// Producer category (`GAME`, `LOADER`, `MOD`).
    pub source_type: LogSourceType,
    /// Specific producer identifier (for example `"OutputDebugStringA"`, `"EAWebKit::DebugLog"`, or mod ID).
    pub source_name: String,
    /// Log severity.
    pub level: LogLevel,
    /// OS thread identifier of the emitting thread.
    pub thread_id: u32,
    /// Redacted and length-bounded message text (`<= 4096` bytes).
    pub message: String,
}

impl LogRecord {
    /// Format according to the canonical `docs/logging.md` pipeline schema:
    /// `timestamp | source type | source name | level | thread | message`.
    pub fn format_pipeline_line(&self) -> String {
        format!(
            "{} | {} | {} | {} | {} | {}",
            self.timestamp_ms,
            self.source_type.as_str(),
            self.source_name,
            self.level.as_str(),
            self.thread_id,
            self.message
        )
    }

    /// Check whether this record passes the configured external console filter.
    ///
    /// The diagnostic log file sink (`sc13modloader.log`) always receives every record regardless of console filters.
    pub fn passes_console_filter(&self, filter: impl Into<LogConsoleFilter>) -> bool {
        let cfg = filter.into();
        if !cfg.enabled {
            return false;
        }
        let source_allowed = match self.source_type {
            LogSourceType::Game => cfg.capture_game_logs,
            LogSourceType::Loader => cfg.capture_loader_logs,
            LogSourceType::Mod => cfg.capture_mod_logs,
        };
        source_allowed && self.level.passes_minimum(cfg.level)
    }
}

/// One `developerConsole.mute` rule that suppresses repetitive records from the console sink.
///
/// A record is muted only when every configured field matches: [`source`](Self::source) is the exact
/// [`LogSourceType`], [`module`](Self::module) is the exact [`LogRecord::source_name`], and
/// [`text_prefix`](Self::text_prefix) is a literal prefix of [`LogRecord::message`]. The loader
/// validation requires at least one of those three fields, bounds every configured field to 64 bytes
/// and the rule list to 32 entries, so no rule can match every record and matching stays a short
/// bounded loop of exact comparisons and one `starts_with`.
///
/// [`levels`](Self::levels) defaults to `debug`; only `debug` and `info` are accepted, so `WARN` and
/// `ERROR` are never muted even if a rule would otherwise match. The rule is a plain preference: an
/// unknown field inside a rule fails the `config.toon` parse, while an unknown key directly under
/// `developerConsole` is reported as a warning like every other console preference.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct LogMuteRule {
    /// Exact producing source (`GAME`, `LOADER`, or `MOD`); unset matches every source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<LogSourceType>,
    /// Exact log module/source name (`LogRecord::source_name`); unset matches every module.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub module: Option<String>,
    /// Literal message prefix the record message must start with; unset matches every message.
    #[serde(
        default,
        alias = "text_prefix",
        skip_serializing_if = "Option::is_none"
    )]
    pub text_prefix: Option<String>,
    /// Levels this rule may mute; unset means `debug` only. Only `debug` and `info` are accepted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub levels: Option<Vec<LogLevel>>,
}

impl LogMuteRule {
    /// Check whether this rule mutes `record` without recording a match.
    ///
    /// Source and module are exact comparisons, the text check is one [`str::starts_with`], and the
    /// level guard runs before any text work so a `WARN`/`ERROR` record is rejected cheaply.
    pub fn matches(&self, record: &LogRecord) -> bool {
        let level_matches = match &self.levels {
            None => record.level == LogLevel::Debug,
            Some(levels) => levels.contains(&record.level),
        };
        if !level_matches || !matches!(record.level, LogLevel::Debug | LogLevel::Info) {
            return false;
        }
        if self
            .source
            .is_some_and(|source| source != record.source_type)
        {
            return false;
        }
        if self
            .module
            .as_deref()
            .is_some_and(|module| module != record.source_name)
        {
            return false;
        }
        self.text_prefix
            .as_deref()
            .is_none_or(|prefix| record.message.starts_with(prefix))
    }

    /// Render the configured rule identity for one bounded `console-mute` summary line.
    fn summary_fields(&self) -> String {
        let mut fields = String::new();
        if let Some(source) = self.source {
            fields.push_str(" source=");
            fields.push_str(source.as_str());
        }
        if let Some(module) = &self.module {
            fields.push_str(" module=");
            fields.push_str(module);
        }
        if let Some(prefix) = &self.text_prefix {
            fields.push_str(" textPrefix=");
            fields.push_str(prefix);
        }
        fields
    }
}

/// Console-only mute matcher with per-rule counters and one bounded summary line (`docs/logging.md`).
///
/// The diagnostic file sink keeps every record unless `muteInFile` is enabled. With the default
/// empty rule list [`Self::is_active`] is `false`, which lets the drain path skip mute work entirely.
/// A summary line is offered after every [`CONSOLE_MUTE_SUMMARY_EVERY`] muted record and once more at
/// shutdown, so repetitive spam produces one `console-mute ...` line instead of one line per record.
#[derive(Debug, Clone)]
pub struct ConsoleMuteSink {
    rules: Vec<LogMuteRule>,
    counts: Vec<u64>,
    total_matched: u64,
    last_summary_total: u64,
    mute_in_file: bool,
}

impl ConsoleMuteSink {
    /// Create a matcher from validated rules and the `developerConsole.muteInFile` preference.
    pub fn new(rules: Vec<LogMuteRule>, mute_in_file: bool) -> Self {
        let counts = vec![0; rules.len()];
        Self {
            rules,
            counts,
            total_matched: 0,
            last_summary_total: 0,
            mute_in_file,
        }
    }

    /// Return `true` when at least one mute rule is configured.
    pub fn is_active(&self) -> bool {
        !self.rules.is_empty()
    }

    /// Return the configured `muteInFile` preference.
    pub fn mute_in_file(&self) -> bool {
        self.mute_in_file
    }

    /// Check whether any rule mutes `record` without recording a match (used for the file sink).
    pub fn matches(&self, record: &LogRecord) -> bool {
        self.rules.iter().any(|rule| rule.matches(record))
    }

    /// Check whether any rule mutes `record`, incrementing that rule's counter when it does.
    pub fn mutes(&mut self, record: &LogRecord) -> bool {
        let Some(index) = self.rules.iter().position(|rule| rule.matches(record)) else {
            return false;
        };
        self.counts[index] = self.counts[index].saturating_add(1);
        self.total_matched = self.total_matched.saturating_add(1);
        true
    }

    /// Return the number of records muted by the rule at `index` since [`Self::new`].
    pub fn matched(&self, index: usize) -> u64 {
        self.counts.get(index).copied().unwrap_or(0)
    }

    /// Return the total number of muted records since [`Self::new`].
    pub fn total_matched(&self) -> u64 {
        self.total_matched
    }

    /// Return `true` when one summary line has become due since the last [`Self::take_summary`].
    pub fn summary_due(&self) -> bool {
        self.total_matched > 0
            && self.total_matched / CONSOLE_MUTE_SUMMARY_EVERY
                > self.last_summary_total / CONSOLE_MUTE_SUMMARY_EVERY
    }

    /// Take the next bounded `console-mute` summary line, or `None` when nothing new was muted.
    ///
    /// The line reports accumulated per-rule counters as `rule=<index> matched=<count>` tokens plus
    /// the rule's configured `source`/`module`/`textPrefix`, truncated to
    /// [`MAX_CONSOLE_MUTE_SUMMARY_BYTES`] so at most 32 rules can never grow it without bound.
    pub fn take_summary(&mut self) -> Option<String> {
        if self.total_matched == 0 || self.total_matched == self.last_summary_total {
            return None;
        }
        let mut line = String::from("console-mute");
        let mut truncated = false;
        for (index, count) in self.counts.iter().enumerate() {
            if *count == 0 {
                continue;
            }
            let rule = &self.rules[index];
            let token = format!("rule={index} matched={count}{}", rule.summary_fields());
            if line.len() + 1 + token.len() > MAX_CONSOLE_MUTE_SUMMARY_BYTES {
                truncated = true;
                break;
            }
            line.push(' ');
            line.push_str(&token);
        }
        if truncated {
            line.push_str(" ...");
        }
        self.last_summary_total = self.total_matched;
        Some(line)
    }
}

struct PipelineInner {
    queue: VecDeque<LogRecord>,
    recent_tail: VecDeque<String>,
    dropped_since_last_drain: u64,
    total_dropped: u64,
}

/// Batch drained from [`DiagnosticLogPipeline::drain_batch`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DrainedLogBatch {
    /// Complete records for the always-on diagnostic file sink (`sc13modloader.log`).
    pub file_records: Vec<LogRecord>,
    /// Subset of `file_records` passing the active [`LogConsoleFilter`] for console output.
    pub console_records: Vec<LogRecord>,
    /// Number of overflow events dropped prior to this batch drain.
    pub dropped_before_batch: u64,
}

/// Central non-blocking `2048`-event bounded logging queue draining up to `64` records per batch (`docs/logging.md`).
pub struct DiagnosticLogPipeline {
    capacity: usize,
    batch_size: usize,
    max_captured_bytes: usize,
    full: AtomicBool,
    inner: Mutex<PipelineInner>,
}

impl Default for DiagnosticLogPipeline {
    fn default() -> Self {
        Self::new()
    }
}

impl DiagnosticLogPipeline {
    /// Create a pipeline with the environment-configured (or default) limits.
    pub fn new() -> Self {
        Self::with_policy(LogPipelineLimits::from_env())
    }

    /// Create a pipeline with custom capacity and batch size (clamped to `>= 1`).
    pub fn with_limits(capacity: usize, batch_size: usize) -> Self {
        Self::with_policy(LogPipelineLimits {
            queue_capacity: capacity.max(1),
            drain_batch_size: batch_size.max(1),
            max_captured_bytes: MAX_CAPTURED_LOG_BYTES,
        })
    }

    /// Create a pipeline with an explicit safety policy.
    pub fn with_policy(limits: LogPipelineLimits) -> Self {
        let cap = limits.queue_capacity.max(1);
        Self {
            capacity: cap,
            batch_size: limits.drain_batch_size.max(1),
            max_captured_bytes: limits.max_captured_bytes.max(1),
            full: AtomicBool::new(false),
            inner: Mutex::new(PipelineInner {
                queue: VecDeque::with_capacity(cap.min(8192)),
                recent_tail: VecDeque::with_capacity(MAX_RECENT_TAIL_LINES),
                dropped_since_last_drain: 0,
                total_dropped: 0,
            }),
        }
    }

    /// Enqueue a bounded, redacted [`LogRecord`] without blocking; drops new events when full (`docs/logging.md`).
    pub fn push(
        &self,
        timestamp_ms: u64,
        source_type: LogSourceType,
        source_name: impl Into<String>,
        level: LogLevel,
        thread_id: u32,
        raw_message: &str,
    ) -> bool {
        // Fast drop when the bounded queue is already full: avoid truncation, redaction,
        // formatting and allocation for a message that cannot be retained.
        {
            let mut inner = self.inner.lock();
            if inner.queue.len() >= self.capacity {
                self.full.store(true, Ordering::Release);
                inner.dropped_since_last_drain = inner.dropped_since_last_drain.saturating_add(1);
                inner.total_dropped = inner.total_dropped.saturating_add(1);
                return false;
            }
        }
        let truncated = truncate_utf8_str(raw_message, self.max_captured_bytes);
        let clean_message = redact_sensitive_text(truncated);
        let record = LogRecord {
            timestamp_ms,
            source_type,
            source_name: source_name.into(),
            level,
            thread_id,
            message: clean_message,
        };

        let tail_line = format!(
            "[{}] [{}] [{}] {}",
            record.source_type.as_str(),
            record.source_name,
            record.level.as_str(),
            record.message
        );

        let mut inner = self.inner.lock();
        if inner.recent_tail.len() >= MAX_RECENT_TAIL_LINES {
            inner.recent_tail.pop_front();
        }
        inner.recent_tail.push_back(tail_line);

        if inner.queue.len() >= self.capacity {
            self.full.store(true, Ordering::Release);
            inner.dropped_since_last_drain = inner.dropped_since_last_drain.saturating_add(1);
            inner.total_dropped = inner.total_dropped.saturating_add(1);
            return false;
        }
        inner.queue.push_back(record);
        if inner.queue.len() >= self.capacity {
            self.full.store(true, Ordering::Release);
        }
        true
    }

    /// Non-blocking snapshot of up to `max_lines` recent redacted log lines for crash capture.
    ///
    /// Returns `None` if the pipeline mutex is currently held (preventing deadlocks inside a crash handler).
    pub fn try_recent_tail(&self, max_lines: usize) -> Option<Vec<String>> {
        let inner = self.inner.try_lock()?;
        let take_count = max_lines.min(inner.recent_tail.len());
        let start = inner.recent_tail.len().saturating_sub(take_count);
        Some(inner.recent_tail.iter().skip(start).cloned().collect())
    }

    /// Lock-free fast-path hint: whether the bounded queue is currently at capacity.
    ///
    /// Producers that would otherwise gather or format a message first can consult this before
    /// calling [`Self::push`]. The hint is approximate under concurrent drains/pushes: `true` may
    /// briefly lag a drain, and `false` never overrides `push`'s authoritative capacity check.
    pub fn is_full(&self) -> bool {
        self.full.load(Ordering::Acquire)
    }

    /// Capture an `OutputDebugStringA` or `OutputDebugStringW` message with a thread-local recursion guard
    /// and `4096`-byte bound (`docs/logging.md`).
    pub fn capture_output_debug_string(
        &self,
        timestamp_ms: u64,
        is_wide: bool,
        thread_id: u32,
        raw_text: &str,
    ) -> bool {
        let already_in_hook = ODS_RECURSION_GUARD.with(|cell| {
            if cell.get() {
                true
            } else {
                cell.set(true);
                false
            }
        });
        if already_in_hook {
            return false;
        }
        struct OdsReset;
        impl Drop for OdsReset {
            fn drop(&mut self) {
                ODS_RECURSION_GUARD.with(|cell| cell.set(false));
            }
        }
        let _reset = OdsReset;

        let api_name = if is_wide {
            "OutputDebugStringW"
        } else {
            "OutputDebugStringA"
        };
        let trimmed = raw_text.trim_end_matches(['\r', '\n']);
        self.push(
            timestamp_ms,
            LogSourceType::Game,
            api_name,
            LogLevel::Debug,
            thread_id,
            trimmed,
        )
    }

    /// Drain up to `64` (`batch_size`) records in one flush batch, prepending a dropped-count warning
    /// if overflow occurred since the last drain (`docs/logging.md`).
    pub fn drain_batch(
        &self,
        now_ms: u64,
        console_filter: impl Into<LogConsoleFilter>,
    ) -> DrainedLogBatch {
        self.drain_batch_inner(now_ms, console_filter.into(), None)
    }

    /// Drain one batch exactly like [`Self::drain_batch`], but apply console mute rules.
    ///
    /// Records muted by `mute` are removed from [`DrainedLogBatch::console_records`] and counted in the
    /// sink; [`DrainedLogBatch::file_records`] stays complete unless `mute` was created with
    /// `mute_in_file`. The method performs no mute work and allocates nothing extra when the sink has
    /// no rules, so the console sink keeps its current cost profile.
    pub fn drain_batch_muted(
        &self,
        now_ms: u64,
        console_filter: impl Into<LogConsoleFilter>,
        mute: &mut ConsoleMuteSink,
    ) -> DrainedLogBatch {
        self.drain_batch_inner(now_ms, console_filter.into(), Some(mute))
    }

    fn drain_batch_inner(
        &self,
        now_ms: u64,
        filter: LogConsoleFilter,
        mut mute: Option<&mut ConsoleMuteSink>,
    ) -> DrainedLogBatch {
        let mut inner = self.inner.lock();
        let dropped = inner.dropped_since_last_drain;
        inner.dropped_since_last_drain = 0;

        let mut file_records = Vec::with_capacity(self.batch_size + usize::from(dropped > 0));
        if dropped > 0 {
            file_records.push(LogRecord {
                timestamp_ms: now_ms,
                source_type: LogSourceType::Loader,
                source_name: "simoder.logger".to_string(),
                level: LogLevel::Warning,
                thread_id: 0,
                message: format!(
                    "Log queue overflow: dropped {dropped} event(s) (capacity={})",
                    self.capacity
                ),
            });
        }

        for _ in 0..self.batch_size {
            let Some(rec) = inner.queue.pop_front() else {
                break;
            };
            file_records.push(rec);
        }
        self.full
            .store(inner.queue.len() >= self.capacity, Ordering::Release);
        drop(inner);

        // With no rules configured the mute sink is inert: skip every per-record mute check and the
        // `muteInFile` filter so an absent `mute` list keeps the unmuted cost profile exactly.
        let mute_active = mute.as_ref().is_some_and(|sink| sink.is_active());
        let mut console_records = Vec::with_capacity(file_records.len());
        for record in &file_records {
            if !record.passes_console_filter(filter) {
                continue;
            }
            if mute_active
                && let Some(sink) = mute.as_mut()
                && sink.mutes(record)
            {
                continue;
            }
            console_records.push(record.clone());
        }
        let Some(sink) = mute else {
            return DrainedLogBatch {
                file_records,
                console_records,
                dropped_before_batch: dropped,
            };
        };
        if mute_active && sink.mute_in_file() {
            file_records.retain(|record| !sink.matches(record));
        }

        DrainedLogBatch {
            file_records,
            console_records,
            dropped_before_batch: dropped,
        }
    }

    /// Return the total number of dropped events since pipeline creation.
    pub fn total_dropped(&self) -> u64 {
        self.inner.lock().total_dropped
    }

    /// Return the current number of buffered records waiting to be drained.
    pub fn len(&self) -> usize {
        self.inner.lock().queue.len()
    }

    /// Return `true` when no records are currently queued.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Truncate a UTF-8 string slice to at most `max_bytes` on a character boundary.
pub fn truncate_utf8_str(input: &str, max_bytes: usize) -> &str {
    if input.len() <= max_bytes {
        return input;
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    &input[..end]
}
