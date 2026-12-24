#![forbid(unsafe_code)]
// The probe helpers are consumed by the x86-only runtime selector; the host test target compiles
// them so the rate-limit, cap and classification logic is covered without D3D.
#![cfg_attr(not(all(windows, target_arch = "x86", not(test))), allow(dead_code))]

//! Bounded visibility for the runtime `D3DXCompileShader` seam (seam 28).
//!
//! The seam forwards a decision from [`super::d3dx_compile`]; this module owns only what the probe
//! emits and the process-lifetime budget that bounds it. A live shader library compiles thousands of
//! programs, so one line per distinct program is capped by [`MAX_PROBE_PROGRAMS`] and a hard
//! [`MAX_PROBE_LINES`] line cap; once either bound is reached the seam emits exactly one
//! `REGION_D3DXCOMPILE probe-summary` line and stays silent afterwards.
//!
//! Every intercepted attempt is classified by [`classify_decision`], including the case where the
//! custom region profile is not armed yet (the seam then reports `decision=no-profile`). The
//! classification never changes a rewrite decision: the runtime selector still forwards or
//! retargets exactly as before; only the log line differs.

use std::collections::BTreeSet;

/// Maximum number of distinct compiled programs the seam reports.
pub(crate) const MAX_PROBE_PROGRAMS: usize = 128;

/// Hard cap on emitted `REGION_D3DXCOMPILE seen` lines.
pub(crate) const MAX_PROBE_LINES: usize = 256;

/// Number of distinct programs whose leading buffer bytes are echoed.
pub(crate) const MAX_HEAD_SAMPLES: usize = 16;

/// Number of leading program bytes echoed as a head sample.
pub(crate) const HEAD_SAMPLE_BYTES: usize = 8;

/// Shader stage decoded from the D3D9 program version token's high word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShaderKind {
    /// A vertex-shader program (`vs_*`, version high word `0xFFFE`).
    Vertex,
    /// A pixel-shader program (`ps_*`, version high word `0xFFFF`).
    Pixel,
    /// A buffer that is not a recognised D3D9 shader-model stream.
    Unknown,
}

impl ShaderKind {
    /// Decode the stage from the first DWORD of a compiled program.
    pub(crate) fn from_version(token: u32) -> Self {
        match token >> 16 {
            0xFFFE => Self::Vertex,
            0xFFFF => Self::Pixel,
            _ => Self::Unknown,
        }
    }

    /// Stable `kind=` label: `vs`, `ps` or `unknown`.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Vertex => "vs",
            Self::Pixel => "ps",
            Self::Unknown => "unknown",
        }
    }
}

/// Decode `(major, minor)` from a D3D9 program version token.
pub(crate) fn shader_model(version: u32) -> (u8, u8) {
    (((version >> 8) & 0xFF) as u8, (version & 0xFF) as u8)
}

/// Probe classification of one intercepted compile attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProbeDecision {
    /// The seam retargeted the program and published it.
    Retargeted,
    /// The seam forwarded the retail program unchanged.
    Forwarded,
    /// The custom region profile was not armed when the program was compiled.
    NoProfile,
}

impl ProbeDecision {
    /// Stable `decision=` label.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Retargeted => "retargeted",
            Self::Forwarded => "forwarded",
            Self::NoProfile => "no-profile",
        }
    }
}

/// Classify one intercepted compile attempt.
///
/// A not-yet-armed profile wins over the rewrite outcome: the seam cannot have retargeted a program
/// while no custom profile was active, and the probe must say so instead of implying a forward
/// decision.
pub(crate) fn classify_decision(profile_armed: bool, retargeted: bool) -> ProbeDecision {
    if !profile_armed {
        return ProbeDecision::NoProfile;
    }
    if retargeted {
        ProbeDecision::Retargeted
    } else {
        ProbeDecision::Forwarded
    }
}

/// Admission of one attempt keyed by its program FNV-1a 64.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProbeAdmit {
    /// Emit the `seen` line; `head_sample` says whether to echo the leading bytes.
    Emit {
        /// Whether this attempt is among the first [`MAX_HEAD_SAMPLES`] distinct programs.
        head_sample: bool,
    },
    /// Do not emit; the attempt is a repeat or a bound is exhausted.
    Suppressed,
}

/// Which probe bound stopped the lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProbeLimit {
    /// [`MAX_PROBE_PROGRAMS`] distinct programs were already reported.
    CacheFull,
    /// [`MAX_PROBE_LINES`] lines were already emitted.
    LineCap,
}

impl ProbeLimit {
    /// Stable `reason=` label for the summary line.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::CacheFull => "cache-full",
            Self::LineCap => "line-cap",
        }
    }
}

/// One-time summary reported when a probe bound is reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProbeSummary {
    /// Which bound stopped further lines.
    pub(crate) limit: ProbeLimit,
    /// `seen` lines emitted before the bound was reached.
    pub(crate) lines: usize,
    /// Distinct programs reported before the bound was reached.
    pub(crate) programs: usize,
}

/// Process-lifetime probe budget: distinct-program cache plus a hard line cap.
#[derive(Debug)]
pub(crate) struct ProbeBudget {
    cache_limit: usize,
    line_cap: usize,
    programs: BTreeSet<u64>,
    lines: usize,
    head_samples: usize,
    limit: Option<ProbeLimit>,
}

impl ProbeBudget {
    /// A budget with the shipped bounds ([`MAX_PROBE_PROGRAMS`], [`MAX_PROBE_LINES`]).
    pub(crate) fn new() -> Self {
        Self::with_limits(MAX_PROBE_PROGRAMS, MAX_PROBE_LINES)
    }

    /// A budget with explicit bounds, for tests.
    pub(crate) fn with_limits(cache_limit: usize, line_cap: usize) -> Self {
        Self {
            cache_limit,
            line_cap,
            programs: BTreeSet::new(),
            lines: 0,
            head_samples: 0,
            limit: None,
        }
    }

    /// Decide whether the attempt for `program_hash` is logged.
    ///
    /// The first attempt per distinct hash is admitted until the line cap or the distinct-program
    /// cache bound is reached; every later attempt is suppressed. The bound that stopped the lines
    /// is retained for [`Self::take_summary`].
    pub(crate) fn admit(&mut self, program_hash: u64) -> ProbeAdmit {
        if self.lines >= self.line_cap {
            self.limit.get_or_insert(ProbeLimit::LineCap);
            return ProbeAdmit::Suppressed;
        }
        if !self.programs.contains(&program_hash) {
            if self.programs.len() >= self.cache_limit {
                self.limit.get_or_insert(ProbeLimit::CacheFull);
                return ProbeAdmit::Suppressed;
            }
            self.programs.insert(program_hash);
        } else {
            return ProbeAdmit::Suppressed;
        }
        self.lines += 1;
        let head_sample = self.head_samples < MAX_HEAD_SAMPLES;
        if head_sample {
            self.head_samples += 1;
        }
        ProbeAdmit::Emit { head_sample }
    }

    /// Take the one-time bound summary, if a bound has been reached.
    pub(crate) fn take_summary(&mut self) -> Option<ProbeSummary> {
        self.limit.take().map(|limit| ProbeSummary {
            limit,
            lines: self.lines,
            programs: self.programs.len(),
        })
    }
}

/// Format one `REGION_D3DXCOMPILE seen` line.
///
/// `version` is the program's first DWORD (zero when no buffer was readable); `head` is the leading
/// [`HEAD_SAMPLE_BYTES`] bytes, echoed only for the first [`MAX_HEAD_SAMPLES`] distinct programs.
pub(crate) fn attempt_line(
    kind: ShaderKind,
    size: usize,
    program_hash: u64,
    version: u32,
    head: Option<&[u8]>,
    decision: ProbeDecision,
    reason: &str,
) -> String {
    let (major, minor) = shader_model(version);
    let head = match head {
        Some(bytes) if bytes.len() >= HEAD_SAMPLE_BYTES => {
            format!(" head={}", hex_lower(&bytes[..HEAD_SAMPLE_BYTES]))
        }
        _ => String::new(),
    };
    format!(
        "REGION_D3DXCOMPILE seen kind={} size={size} fnv={program_hash:016X} major={major} \
         minor={minor}{head} decision={} reason={reason}",
        kind.label(),
        decision.label(),
    )
}

/// Format the one-time `REGION_D3DXCOMPILE probe-summary` line.
pub(crate) fn summary_line(summary: ProbeSummary) -> String {
    format!(
        "REGION_D3DXCOMPILE probe-summary reason={} lines={} programs={}",
        summary.limit.label(),
        summary.lines,
        summary.programs,
    )
}

// ---------------------------------------------------------------------------------------------
// IAT-slot probe (seam 29): pure classification, key and line formatting.
//
// The seam forwards every call untouched; these helpers only describe it. Keeping them here (and
// not in the x86 runtime module) makes the bounds and the exact log shape host-testable.
// ---------------------------------------------------------------------------------------------

/// Maximum profile characters echoed from the compile argument (the retail `"vs_3_0"`/`"ps_3_0"`).
pub(crate) const IAT_PROBE_PROFILE_MAX: usize = 32;

/// Maximum entry-point characters echoed from the compile argument (the retail `"main"`).
pub(crate) const IAT_PROBE_ENTRY_MAX: usize = 24;

/// Maximum source bytes hashed for `src_fnv` (the retail staged HLSL is a few KiB).
pub(crate) const IAT_PROBE_SRC_MAX: usize = 64 * 1024;

/// Maximum compiled-program bytes hashed for `blob_fnv`.
pub(crate) const IAT_PROBE_BLOB_HASH_BYTES: usize = 4096;

/// Stable `profile=` label for the IAT probe line.
///
/// Only the two runtime profiles the wrappers hard-code are named; anything else is `?`, so a
/// drifted wrapper is visible instead of being silently echoed.
pub(crate) fn iat_profile_label(profile: &str) -> &'static str {
    match profile {
        "vs_3_0" => "vs_3_0",
        "ps_3_0" => "ps_3_0",
        _ => "?",
    }
}

/// Truncate `text` to `max` chars and map anything non-printable to `_`, so one log line stays one
/// line and a hostile/bad pointer cannot inject separators.
pub(crate) fn iat_text_field(text: &str, max: usize) -> String {
    let mut field: String = text
        .chars()
        .take(max)
        .map(|character| {
            if character.is_ascii_graphic() {
                character
            } else {
                '_'
            }
        })
        .collect();
    if field.is_empty() {
        field.push('-');
    }
    field
}

/// Distinct-program key for the IAT probe budget.
///
/// The compiled buffer hash identifies a program; the source hash keeps two compilations of the same
/// program shape distinct when the buffer itself is unreadable (`blob_fnv == 0`).
pub(crate) fn iat_probe_key(source_fnv: u64, blob_fnv: u64) -> u64 {
    const PRIME: u64 = 0x0000_0100_0000_01B3;

    source_fnv
        .wrapping_mul(PRIME)
        .wrapping_add(blob_fnv.rotate_left(31))
}

/// Format one `REGION_D3DXCOMPILE iat seen` probe line (logged after a successful forward).
pub(crate) fn iat_attempt_line(
    profile: &str,
    entry: &str,
    source_len: usize,
    source_fnv: u64,
    hr: i32,
    blob_size: usize,
    blob_fnv: u64,
) -> String {
    format!(
        "REGION_D3DXCOMPILE iat seen profile={} entry={} src_len={source_len} \
         src_fnv={source_fnv:016X} hr={:08X} blob_size={blob_size} blob_fnv={blob_fnv:016X} \
         decision=observed",
        iat_profile_label(profile),
        iat_text_field(entry, IAT_PROBE_ENTRY_MAX),
        hr as u32,
    )
}

/// Uppercase two-digit hex of `bytes`.
fn hex_lower(bytes: &[u8]) -> String {
    use std::fmt::Write as _;

    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(text, "{byte:02X}");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::{
        HEAD_SAMPLE_BYTES, MAX_HEAD_SAMPLES, ProbeAdmit, ProbeBudget, ProbeDecision, ProbeLimit,
        ShaderKind, attempt_line, classify_decision, shader_model, summary_line,
    };

    const VS_3_0: u32 = 0xFFFE_0300;
    const PS_3_0: u32 = 0xFFFF_0300;

    #[test]
    fn shader_kind_and_model_decode_the_version_token() {
        assert_eq!(ShaderKind::from_version(VS_3_0), ShaderKind::Vertex);
        assert_eq!(ShaderKind::from_version(PS_3_0), ShaderKind::Pixel);
        assert_eq!(ShaderKind::from_version(0x0000_FFFF), ShaderKind::Unknown);
        assert_eq!(shader_model(VS_3_0), (3, 0));
        assert_eq!(shader_model(0xFFFE_0201), (2, 1));
    }

    #[test]
    fn no_profile_wins_the_decision_classification() {
        assert_eq!(classify_decision(false, false), ProbeDecision::NoProfile);
        assert_eq!(
            classify_decision(false, true),
            ProbeDecision::NoProfile,
            "an unarmed profile can never be reported as retargeted"
        );
        assert_eq!(classify_decision(true, true), ProbeDecision::Retargeted);
        assert_eq!(classify_decision(true, false), ProbeDecision::Forwarded);
    }

    #[test]
    fn budget_reports_each_distinct_program_once() {
        let mut budget = ProbeBudget::new();
        assert_eq!(budget.admit(7), ProbeAdmit::Emit { head_sample: true });
        assert_eq!(
            budget.admit(7),
            ProbeAdmit::Suppressed,
            "repeat is suppressed"
        );
        assert_eq!(budget.admit(8), ProbeAdmit::Emit { head_sample: true });
    }

    #[test]
    fn budget_caps_the_head_samples_at_sixteen_programs() {
        let mut budget = ProbeBudget::new();
        for index in 0..MAX_HEAD_SAMPLES as u64 {
            assert_eq!(budget.admit(index), ProbeAdmit::Emit { head_sample: true });
        }
        assert_eq!(
            budget.admit(u64::MAX - 1),
            ProbeAdmit::Emit { head_sample: false },
            "the seventeenth distinct program stops echoing its head"
        );
    }

    #[test]
    fn budget_reports_the_program_cache_bound_once() {
        let mut budget = ProbeBudget::with_limits(2, 256);
        assert!(matches!(budget.admit(1), ProbeAdmit::Emit { .. }));
        assert!(matches!(budget.admit(2), ProbeAdmit::Emit { .. }));
        assert_eq!(budget.admit(3), ProbeAdmit::Suppressed);
        assert_eq!(
            budget.take_summary(),
            Some(super::ProbeSummary {
                limit: ProbeLimit::CacheFull,
                lines: 2,
                programs: 2,
            })
        );
        assert_eq!(budget.take_summary(), None, "the summary is emitted once");
        assert_eq!(budget.admit(4), ProbeAdmit::Suppressed);
    }

    #[test]
    fn budget_reports_the_line_cap_once() {
        let mut budget = ProbeBudget::with_limits(128, 1);
        assert!(matches!(budget.admit(1), ProbeAdmit::Emit { .. }));
        assert_eq!(budget.admit(2), ProbeAdmit::Suppressed);
        assert_eq!(
            budget.take_summary(),
            Some(super::ProbeSummary {
                limit: ProbeLimit::LineCap,
                lines: 1,
                programs: 1,
            })
        );
        assert_eq!(budget.take_summary(), None);
    }

    #[test]
    fn attempt_line_carries_the_requested_fields_and_the_head_sample() {
        let head = [0x00u8, 0x03, 0xFE, 0xFF, 0x01, 0x02, 0x03, 0x04];
        let line = attempt_line(
            ShaderKind::Vertex,
            1234,
            0xABCD_EF01_2345_6789,
            VS_3_0,
            Some(&head),
            ProbeDecision::Forwarded,
            "not-matched",
        );
        assert_eq!(
            line,
            "REGION_D3DXCOMPILE seen kind=vs size=1234 fnv=ABCDEF0123456789 major=3 minor=0 \
             head=0003FEFF01020304 decision=forwarded reason=not-matched"
        );
        assert!(line.contains("head="));
    }

    #[test]
    fn attempt_line_omits_the_head_for_later_programs_and_unreadable_buffers() {
        let late = attempt_line(
            ShaderKind::Pixel,
            64,
            1,
            PS_3_0,
            None,
            ProbeDecision::Forwarded,
            "ps-not-matched",
        );
        assert!(!late.contains("head="));
        assert!(late.contains("kind=ps"));
        let unreadable = attempt_line(
            ShaderKind::Unknown,
            0,
            0,
            0,
            None,
            ProbeDecision::Forwarded,
            "compile-failed",
        );
        assert!(unreadable.contains("major=0 minor=0"));
        assert!(unreadable.contains("reason=compile-failed"));
        assert_eq!(HEAD_SAMPLE_BYTES, 8);
    }

    #[test]
    fn summary_line_names_the_bound_and_the_counts() {
        assert_eq!(
            summary_line(super::ProbeSummary {
                limit: ProbeLimit::CacheFull,
                lines: 128,
                programs: 128,
            }),
            "REGION_D3DXCOMPILE probe-summary reason=cache-full lines=128 programs=128"
        );
    }

    #[test]
    fn iat_profile_label_names_only_the_two_runtime_profiles() {
        assert_eq!(super::iat_profile_label("vs_3_0"), "vs_3_0");
        assert_eq!(super::iat_profile_label("ps_3_0"), "ps_3_0");
        assert_eq!(super::iat_profile_label("vs_2_0"), "?");
        assert_eq!(super::iat_profile_label(""), "?");
    }

    #[test]
    fn iat_text_field_bounds_and_sanitises_the_argument_strings() {
        assert_eq!(super::iat_text_field("main", 24), "main");
        assert_eq!(
            super::iat_text_field("", 24),
            "-",
            "an unreadable pointer is visible"
        );
        assert_eq!(
            super::iat_text_field("a\nb c", 24),
            "a_b_c",
            "whitespace never splits the line"
        );
        assert_eq!(super::iat_text_field("0123456789", 4), "0123");
        assert_eq!(super::IAT_PROBE_ENTRY_MAX, 24);
        assert_eq!(super::IAT_PROBE_PROFILE_MAX, 32);
        assert_eq!(super::IAT_PROBE_BLOB_HASH_BYTES, 4096);
    }

    #[test]
    fn iat_attempt_line_carries_the_documented_fields() {
        let line = super::iat_attempt_line(
            "ps_3_0",
            "main",
            4096,
            0x0123_4567_89AB_CDEF,
            0x8876_0810u32 as i32,
            512,
            0x0FED_CBA9_8765_4321,
        );
        assert_eq!(
            line,
            "REGION_D3DXCOMPILE iat seen profile=ps_3_0 entry=main src_len=4096 \
             src_fnv=0123456789ABCDEF hr=88760810 blob_size=512 blob_fnv=0FEDCBA987654321 \
             decision=observed"
        );
        assert!(super::iat_attempt_line("vs_2_0", "main", 0, 0, 0, 0, 0).contains("profile=?"));
    }

    #[test]
    fn iat_probe_key_dedupes_distinct_programs_and_caps_the_budget() {
        use super::{ProbeAdmit, ProbeLimit};

        assert_ne!(super::iat_probe_key(1, 2), super::iat_probe_key(1, 3));
        assert_ne!(super::iat_probe_key(1, 0), super::iat_probe_key(2, 0));

        let mut budget = ProbeBudget::with_limits(2, 256);
        let first = super::iat_probe_key(1, 0);
        assert!(matches!(budget.admit(first), ProbeAdmit::Emit { .. }));
        assert_eq!(
            budget.admit(first),
            ProbeAdmit::Suppressed,
            "one line per program"
        );
        let second = super::iat_probe_key(2, 0);
        assert!(matches!(budget.admit(second), ProbeAdmit::Emit { .. }));
        assert_eq!(
            budget.admit(super::iat_probe_key(3, 0)),
            ProbeAdmit::Suppressed
        );
        assert_eq!(
            budget.take_summary(),
            Some(super::ProbeSummary {
                limit: ProbeLimit::CacheFull,
                lines: 2,
                programs: 2,
            })
        );
        assert_eq!(budget.take_summary(), None);

        let mut line_limited = ProbeBudget::with_limits(128, 1);
        assert!(matches!(
            line_limited.admit(super::iat_probe_key(4, 0)),
            ProbeAdmit::Emit { .. }
        ));
        assert_eq!(
            line_limited.admit(super::iat_probe_key(5, 0)),
            ProbeAdmit::Suppressed
        );
        assert_eq!(
            line_limited.take_summary().map(|summary| summary.limit),
            Some(ProbeLimit::LineCap)
        );
    }
}
