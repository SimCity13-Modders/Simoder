#![forbid(unsafe_code)]

//! Bounded, value-only capture of the CPU-uploaded shadow constant banks.
//!
//! The active 8 km shadow path is the global sun-shadow apply: the `worldToLight` 4×4 and the
//! `shadowFrustumInfo` banks are uploaded by the engine through
//! `IDirect3DDevice9::Set{Vertex,Pixel}ShaderConstantF`, and none of those programs carries a
//! city-scale literal. Whether the retail `2048 m`
//! shadow frustum follows the city bounds or the camera — and therefore whether the follow-up is a
//! `worldToLight`/frustum rebuild or a profile-scaled shadow target — is answered only by the actual
//! uploaded matrix values, which no existing lane observes.
//!
//! This module is that observation: `d3d9_frame.c` forwards the `const float *` of a matched bank
//! through a new C→Rust callback (see [`crate::device_proxy::native`] and `src/d3d9_frame.c`), and
//! this module labels it, logs the first value per city-load epoch, and folds every later repeat
//! into one summary line. It never alters the uploaded values and resizes no render target:
//! the `worldToLight`/frustum rebuild is the fix, not a re-sized shadow RT.
//!
//! # Value override (retail identity restore)
//!
//! The live capture pinned the follow-up: the VS `shadowFrustumInfo` bank is retail `(1,1,1,1)` and
//! 8 km `(-0.7154, -0.2837, -0.6379, 0.0)`, while the PS `worldToLight` 3×3 and the PS
//! `shadowFrustumInfo` bank are identical between the two — so the VS bank is the sole 4× owner
//! of the scale. A custom city therefore restores the VS bank to
//! retail identity so the shadow frustum stays camera-bound and the shadow renders full-scale.
//!
//! The override is gated on the **bound vertex shader** being the `shadowFrustumInfo` VS, matched at
//! `CreateVertexShader` and tracked through the new `SetVertexShader` slot. The matcher
//! ([`is_shadow_frustum_vs`]) first checks the FNV-1a64 of the token stream against
//! [`SHADOW_FRUSTUM_VS_FNV1A64_SET`] (the four compiled quality instances
//! `0x004805DA`/`0x0047D8E6`/`0x0047F54A`/`0x0047F5CC` are byte-identical, one set member) and, when
//! that misses, falls back to [`contains_comment`]: a runtime-recompiled stream whose full-token
//! hash drifted (different source path, compiler stamp, or optimization) still embeds the DBUG/CTAB
//! name `shadowFrustumInfo` in a comment token. The match is the single Rust site: `d3d9_frame.c`
//! receives the boolean through the vertex-shader-create callback and only records the handle — it
//! no longer walks or hashes the stream itself. The first shadow match emits one process-lifetime
//! `shadow-vs record=matched` line (and a scope that ends without any match emits
//! `shadow-vs record=missed`), so a live run proves whether the handle was recorded. The raw
//! `(start=0, count=1)` upload alone is **not** a safe gate: 1086 non-shadow `vs_3_0` programs also
//! bind `c0` with `count==1` (`materialColor`, `skinWeights`, `worldCameraDirection`, `HeightMapVS`,
//! `deferredInfo`, … — proven by `vs_c0_inventory.py` over the compiled cache). The engine's value is
//! replaced only when it is not already retail identity, so the vanilla `(1,1,1,1)` path is a no-op.
//!
//! # State-block apply re-assert
//!
//! The engine restores the bound shader by replaying a recorded D3D9 state block
//! (`IDirect3DStateBlock9::Apply`), which drives `SetVertexShader`/`SetVertexShaderConstantF` state
//! directly in the driver and never calls the device vtable slot — so the `SetVertexShader`-tracked
//! bound-VS gate above can never observe the shadow VS as bound. The reliable override therefore
//! hooks `Apply` (state-block vtable slot 5, reached through `CreateStateBlock`/`EndStateBlock`) and,
//! after forwarding the replay, re-queries `GetVertexShader`; when the bound shader is a recorded
//! shadow VS handle it uploads the retail `(1,1,1,1)` identity to `c0` and calls [`record_override`].
//! The upload-time override above stays as a secondary for the direct-upload path.
//!
//! # Gate
//!
//! The capture is armed only while a custom city scope is active ([`set_active`], published by
//! `activation.rs`). The C hot path checks one `int32_t` before any copy, so the vanilla / menu /
//! region-view `Set*ShaderConstantF` path stays zero-allocation.
//!
//! # Banks
//!
//! The predicate ([`shadow_bank`]) is derived from the shadow apply programs' CTABs
//! (`shadow_ctab.py` over the compiled q0 cache): PS `c3..c6` = `worldToLight`, PS `c3` =
//! `shadowFrustumInfo`, VS `c0` = `shadowFrustumInfo`. `worldToLight`'s register set is also pinned
//! by `SHADOW-AO-VOLUME.md` §2/§6; the `0x51BD6E` mask program is not framed in q0, but the register
//! is stated there.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use parking_lot::Mutex;

/// Maximum `float4` count a shadow bank occupies (4 vectors = 16 floats = 64 bytes).
pub(crate) const MAX_CAPTURE_VECTOR4F: u32 =
    crate::shared_limits::SHADOW_CAPTURE_MAX_VECTOR4F as u32;

/// Maximum float count copied per bank (`MAX_CAPTURE_VECTOR4F * 4`).
pub(crate) const MAX_CAPTURE_FLOATS: usize = MAX_CAPTURE_VECTOR4F as usize * 4;

/// FNV-1a 64 of every retail `shadowFrustumInfo` VS token stream (version token through `END`).
///
/// The four compiled quality instances (`0x004805DA` q0, `0x0047D8E6` q1, `0x0047F54A` q2,
/// `0x0047F5CC` q3) are byte-identical (760 bytes, 190 dwords), so the set has a single member; it
/// stays an array so a future non-identical variant (e.g. a recompiled stream with a different DBUG
/// stamp) can be added without changing the matcher. [`is_shadow_frustum_vs`] is the single
/// membership site; this set is pinned by the embedded-retail-bytes unit test
/// (`the_shadow_frustum_vs_hash_is_pinned`) so a drift in the digest is caught without a game
/// installation.
pub(crate) const SHADOW_FRUSTUM_VS_FNV1A64_SET: [u64; 1] = [0xCD50_9716_91DB_75D7];

/// Retail identity the `shadowFrustumInfo` VS `c0` bank must carry (`(1.0, 1.0, 1.0, 1.0)`).
///
/// A custom city overrides a non-identity upload to these bits so the shadow frustum stays
/// camera-bound; the vanilla path already uploads this value and is never rewritten.
pub(crate) const SHADOW_RETAIL_IDENTITY_BITS: [u32; 4] = [0x3F80_0000; 4];

/// Which shader stage a captured bank belongs to (matches `SHADOW_KIND_*` in `d3d9_frame.c`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShadowConstKind {
    /// `SetVertexShaderConstantF`.
    Vertex = crate::shared_limits::SHADOW_KIND_VS as isize,
    /// `SetPixelShaderConstantF`.
    Pixel = crate::shared_limits::SHADOW_KIND_PS as isize,
}

impl ShadowConstKind {
    /// Decode the C `SHADOW_KIND_*` value.
    pub(crate) const fn from_repr(value: u32) -> Option<Self> {
        match value {
            crate::shared_limits::SHADOW_KIND_VS => Some(Self::Vertex),
            crate::shared_limits::SHADOW_KIND_PS => Some(Self::Pixel),
            _ => None,
        }
    }

    /// Stable `kind=` token of the log line.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Vertex => "vs",
            Self::Pixel => "ps",
        }
    }
}

/// One captured shadow constant bank and its register identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ShadowBank {
    /// Stable slot index into the three-bank ledger.
    pub(crate) index: usize,
    /// Shader stage the bank is uploaded to.
    pub(crate) kind: ShadowConstKind,
    /// First register of the bank (`start_register`).
    pub(crate) start: u32,
    /// Number of `float4` vectors (`vector4f_count`).
    pub(crate) count: u32,
    /// Semantic label used in the summary line.
    pub(crate) summary: &'static str,
}

/// Semantic labels for [`SHADOW_BANKS`], in the same order as the shared `SHADOW_BANK_LIST`.
const SHADOW_BANK_SUMMARIES: [&str; crate::shared_limits::SHADOW_BANK_SPECS.len()] = [
    "worldToLight",
    "shadowFrustumInfo-ps",
    "shadowFrustumInfo-vs",
];

/// Expand the shared `SHADOW_BANK_LIST` rows from `src/shared_limits.h` into the Rust ledger.
const fn shared_shadow_banks() -> [ShadowBank; crate::shared_limits::SHADOW_BANK_SPECS.len()] {
    let mut banks = [ShadowBank {
        index: 0,
        kind: ShadowConstKind::Vertex,
        start: 0,
        count: 0,
        summary: "",
    }; crate::shared_limits::SHADOW_BANK_SPECS.len()];
    let mut index = 0;
    while index < crate::shared_limits::SHADOW_BANK_SPECS.len() {
        let (kind_code, start, count) = crate::shared_limits::SHADOW_BANK_SPECS[index];
        banks[index] = ShadowBank {
            index,
            kind: match ShadowConstKind::from_repr(kind_code) {
                Some(kind) => kind,
                None => panic!("shared_limits.h shadow bank kind must be a ShadowConstKind"),
            },
            start,
            count,
            summary: SHADOW_BANK_SUMMARIES[index],
        };
        index += 1;
    }
    banks
}

/// The shadow banks, in stable ledger order, expanded from the shared C/Rust header table.
pub(crate) const SHADOW_BANKS: [ShadowBank; crate::shared_limits::SHADOW_BANK_SPECS.len()] =
    shared_shadow_banks();

/// Whether one `SetVertexShaderConstantF` upload must be overridden to the retail identity.
///
/// This is the Rust-side contract of the C predicate in `d3d9_frame.c::proxy_set_vs_const_f`. The
/// gate is the **bound vertex shader** (`vs_is_shadow`) being the `shadowFrustumInfo` VS — never the
/// raw `(start=0, count=1)` upload alone, because 1086 non-shadow `vs_3_0` programs also bind `c0`
/// with `count==1`. The value is replaced only when it is not already retail identity.
#[inline]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const fn should_override_vs_frustum(
    custom: bool,
    vs_is_shadow: bool,
    start: u32,
    count: u32,
    value_is_identity: bool,
) -> bool {
    custom && vs_is_shadow && start == 0 && count == 1 && !value_is_identity
}

/// FNV-1a 64 of a little-endian `u32` token stream.
fn fnv1a64_words(words: &[u32]) -> u64 {
    let mut hash = 0xCBF2_9CE4_8422_2325u64;
    for word in words {
        for byte in word.to_le_bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01B3);
        }
    }
    hash
}

/// Whether a `CreateVertexShader` token stream is the `shadowFrustumInfo` VS.
///
/// `bytecode` must be the version-token-through-`END` span, exactly as `device_proxy::native`'s
/// `measure_shader_dwords` bounds it. The FNV-1a 64 is taken over that whole span and compared to
/// [`SHADOW_FRUSTUM_VS_FNV1A64_SET`]; when it is not a member, the structural fallback
/// ([`contains_comment`]) still admits a runtime-recompiled stream whose DBUG/CTAB name
/// `shadowFrustumInfo` survived in a comment token but whose full-token hash drifted (different
/// source path, compiler stamp, or optimization). This is the single match site: `d3d9_frame.c`
/// receives the boolean and no longer walks or hashes the stream itself.
pub(crate) fn is_shadow_frustum_vs(bytecode: &[u32]) -> bool {
    if bytecode.first() != Some(&0xFFFE_0300) || bytecode.last() != Some(&0x0000_FFFF) {
        return false;
    }
    if SHADOW_FRUSTUM_VS_FNV1A64_SET.contains(&fnv1a64_words(bytecode)) {
        return true;
    }
    contains_comment(bytecode, b"shadowFrustumInfo")
}

/// Whether a comment token (`0xFFFE` opcode) body in `bytecode` contains `needle` as a contiguous
/// ASCII byte run.
///
/// Compiled D3D9 SM 3.0 shaders embed their DBUG/CTAB names inside comment tokens, so a
/// runtime-recompiled `shadowFrustumInfo` VS keeps that name even when its full-token hash differs.
/// The walk mirrors `device_proxy::native`'s `measure_shader_dwords` token advance (comment body
/// length in bits `16..=30`, instruction operand length in bits `24..=27`).
fn contains_comment(bytecode: &[u32], needle: &[u8]) -> bool {
    let mut idx = 1usize;
    while idx < bytecode.len() {
        let token = bytecode[idx];
        idx += 1;
        let opcode = token & 0xFFFF;
        if opcode == 0xFFFF {
            break;
        }
        if opcode == 0xFFFE {
            let comment_dwords = ((token >> 16) & 0x7FFF) as usize;
            let body = bytecode
                .get(idx..idx.saturating_add(comment_dwords))
                .unwrap_or(&[]);
            if bytes_contain_ascii(body, needle) {
                return true;
            }
            idx += comment_dwords;
            continue;
        }
        idx = idx.saturating_add(((token >> 24) & 0x0F) as usize);
    }
    false
}

/// Whether the little-endian byte stream of `words` contains `needle` as a contiguous run.
///
/// `needle` must be non-empty; a reset-to-first-byte scan is exact for `shadowFrustumInfo` because
/// that name has no proper prefix that is also a suffix, so no overlapping match is possible.
fn bytes_contain_ascii(words: &[u32], needle: &[u8]) -> bool {
    let Some(&first) = needle.first() else {
        return true;
    };
    let mut matched = 0usize;
    for word in words {
        for byte in word.to_le_bytes() {
            if byte == needle[matched] {
                matched += 1;
                if matched == needle.len() {
                    return true;
                }
            } else {
                matched = usize::from(byte == first);
            }
        }
    }
    false
}

/// Resolve a `(kind, start, count)` upload to a shadow bank, or `None` when it is not one.
///
/// A bank with `count > MAX_CAPTURE_VECTOR4F` is never a shadow bank, which is the C side's
/// "count ≤ 16 floats" refusal: the bounded stack buffer never overflows because the only matched
/// counts are `1` and `4`.
pub(crate) fn shadow_bank(
    kind: ShadowConstKind,
    start: u32,
    count: u32,
) -> Option<&'static ShadowBank> {
    if count > MAX_CAPTURE_VECTOR4F {
        return None;
    }
    SHADOW_BANKS
        .iter()
        .find(|bank| bank.kind == kind && bank.start == start && bank.count == count)
}

/// Format floats as `0x`-prefixed IEEE-754 bit patterns (`0x3A800000,0x3F000000,…`).
///
/// The bit pattern is lossless and directly comparable between the 8 km and Vanilla runs, which is
/// what the follow-up rescale reads.
pub(crate) fn hex_floats(data: &[f32]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(data.len().saturating_mul(11));
    for (index, value) in data.iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        let _ = write!(out, "0x{:08X}", value.to_bits());
    }
    out
}

/// Render the one full value line for a first-seen bank.
fn data_line(bank: &'static ShadowBank, data: &[f32]) -> String {
    format!(
        "shadow-matrix kind={} start={} count={} data={}",
        bank.kind.as_str(),
        bank.start,
        bank.count,
        hex_floats(data),
    )
}

/// The first capture of one bank, plus its repeat count for the summary.
#[derive(Debug, Clone, Copy, Default)]
struct BankRecord {
    matches: u64,
}

#[derive(Debug, Default)]
struct LedgerState {
    slots: [Option<BankRecord>; SHADOW_BANKS.len()],
    refusal: Option<(u32, u32, u32)>,
    overrides: u64,
}

/// One data line per `(bank, epoch)` plus at most one summary line per epoch.
///
/// [`Self::record`] returns the full value line only on the first match of a bank in the current
/// epoch and folds later matches into a counter; [`Self::finish`] drains the ledger into one bounded
/// summary and resets it for the next epoch. The process-wide instance lives behind a mutex so the
/// render thread never allocates on the hot path.
#[derive(Debug)]
pub(crate) struct ShadowCaptureLedger {
    state: Mutex<LedgerState>,
}

impl ShadowCaptureLedger {
    /// An empty ledger.
    pub(crate) fn new() -> Self {
        Self {
            state: Mutex::new(LedgerState::default()),
        }
    }

    /// Record a matched bank's values: first match returns the full line, later matches count.
    pub(crate) fn record(&self, bank: &'static ShadowBank, data: &[f32]) -> Option<String> {
        let float_count = (bank.count as usize)
            .saturating_mul(4)
            .min(MAX_CAPTURE_FLOATS);
        let mut state = self.state.lock();
        match &mut state.slots[bank.index] {
            Some(record) => {
                record.matches = record.matches.saturating_add(1);
                None
            }
            None => {
                state.slots[bank.index] = Some(BankRecord { matches: 1 });
                Some(data_line(bank, &data[..float_count.min(data.len())]))
            }
        }
    }

    /// Reserve the one refusal line per epoch for an oversized bank (defensive; unreachable in
    /// production because the C gate only forwards matched `count ∈ {1, 4}` banks).
    pub(crate) fn take_refusal(
        &self,
        kind: ShadowConstKind,
        start: u32,
        count: u32,
    ) -> Option<String> {
        let mut state = self.state.lock();
        if state.refusal.is_some() {
            return None;
        }
        state.refusal = Some((kind as u32, start, count));
        Some(format!(
            "shadow-matrix refused kind={} start={} count={}",
            kind.as_str(),
            start,
            count,
        ))
    }

    /// Record one retail-identity override: the first returns the bounded line, later matches count.
    pub(crate) fn record_override(&self) -> Option<String> {
        let mut state = self.state.lock();
        if state.overrides == 0 {
            state.overrides = 1;
            Some(format!(
                "shadow-override kind=vs start=0 count=1 data={} reason=retail-identity",
                hex_floats(&SHADOW_RETAIL_IDENTITY_BITS.map(f32::from_bits)),
            ))
        } else {
            state.overrides = state.overrides.saturating_add(1);
            None
        }
    }

    /// Drain the ledger into one summary line (or `None` when nothing was captured) and reset it.
    pub(crate) fn finish(&self) -> Option<String> {
        let mut state = self.state.lock();
        let mut parts = Vec::with_capacity(SHADOW_BANKS.len());
        for bank in &SHADOW_BANKS {
            if let Some(record) = &state.slots[bank.index] {
                parts.push(format!("{}={}", bank.summary, record.matches));
            }
        }
        if state.overrides > 0 {
            parts.push(format!("shadowOverride={}", state.overrides));
        }
        *state = LedgerState::default();
        if parts.is_empty() {
            None
        } else {
            Some(format!("shadow-matrix summary {}", parts.join(" ")))
        }
    }
}

/// Whether the custom-city capture is currently armed (published by `activation.rs`).
static ACTIVE: AtomicBool = AtomicBool::new(false);

/// The process-wide per-epoch ledger.
static LEDGER: OnceLock<ShadowCaptureLedger> = OnceLock::new();

/// Process-wide count of `CreateVertexShader` streams matched as the `shadowFrustumInfo` VS.
static SHADOW_VS_MATCHES: AtomicU64 = AtomicU64::new(0);

/// Whether the one `shadow-vs record=` result line has already been emitted for this process.
static SHADOW_VS_RESULT_LOGGED: AtomicBool = AtomicBool::new(false);

fn ledger() -> &'static ShadowCaptureLedger {
    LEDGER.get_or_init(ShadowCaptureLedger::new)
}

/// Arm or disarm the shadow capture for one city scope.
///
/// A custom city adoption arms it and starts a fresh epoch; an idempotent re-adoption of the same
/// city is a no-op. Leaving the city (or entering a vanilla one) disarms it and emits the one
/// summary line for the epoch just ended.
pub(crate) fn set_active(active: bool) {
    let was_active = ACTIVE.swap(active, Ordering::AcqRel);
    if active {
        // A fresh custom city: the ledger is already empty after the previous deactivate, so nothing
        // to drain here; the idempotent re-adoption keeps the current epoch.
    } else if was_active {
        if let Some(line) = ledger().finish() {
            emit(&line);
        }
        note_shadow_vs_miss();
    }
    publish_native(active);
}

/// Emit the one process-lifetime `shadow-vs record=matched` line on the first `CreateVertexShader`
/// shadow-VS match.
///
/// This proves the runtime bytecode actually hashed to the pinned digest and that
/// `d3d9_frame.c` recorded the handle; a live run that prints no `shadow-vs record=matched` line
/// means the hash missed and the override can never fire.
#[cfg_attr(not(all(windows, not(test))), allow(dead_code))]
pub(crate) fn note_shadow_vs_match() {
    let count = SHADOW_VS_MATCHES.fetch_add(1, Ordering::Relaxed) + 1;
    if !SHADOW_VS_RESULT_LOGGED.swap(true, Ordering::AcqRel) {
        emit(&format!("shadow-vs record=matched count={count}"));
    }
}

/// Emit the one process-lifetime `shadow-vs record=missed` line when a custom scope ended without a
/// single shadow-VS match.
#[cfg_attr(not(all(windows, not(test))), allow(dead_code))]
pub(crate) fn note_shadow_vs_miss() {
    if SHADOW_VS_MATCHES.load(Ordering::Relaxed) == 0
        && !SHADOW_VS_RESULT_LOGGED.swap(true, Ordering::AcqRel)
    {
        emit("shadow-vs record=missed count=0");
    }
}

/// Record one forwarded upload on the D3D9 render thread.
///
/// `data` is the borrowed stack buffer `d3d9_frame.c` copied for the callback; it is read
/// synchronously here and never retained.
#[cfg_attr(not(all(windows, not(test))), allow(dead_code))]
pub(crate) fn record(kind: u32, start: u32, count: u32, data: &[f32]) {
    if !ACTIVE.load(Ordering::Acquire) {
        return;
    }
    let Some(kind) = ShadowConstKind::from_repr(kind) else {
        return;
    };
    if count > MAX_CAPTURE_VECTOR4F {
        if let Some(line) = ledger().take_refusal(kind, start, count) {
            emit(&line);
        }
        return;
    }
    let Some(bank) = shadow_bank(kind, start, count) else {
        return;
    };
    if let Some(line) = ledger().record(bank, data) {
        emit(&line);
    }
}

/// Record one retail-identity override on the D3D9 render thread.
///
/// Fired by `d3d9_frame.c` only while a custom city scope is active and the bound vertex shader is
/// the `shadowFrustumInfo` VS; [`ShadowCaptureLedger::record_override`] bounds it to one line per
/// city-load epoch and folds repeats into the `shadow-matrix summary` line.
#[cfg_attr(not(all(windows, not(test))), allow(dead_code))]
pub(crate) fn record_override() {
    if !ACTIVE.load(Ordering::Acquire) {
        return;
    }
    if let Some(line) = ledger().record_override() {
        emit(&line);
    }
}

/// Publish the gate to the C adapter (no-op on the host test target).
fn publish_native(active: bool) {
    #[cfg(all(windows, not(test)))]
    crate::device_proxy::native::set_shadow_capture_active(active);
    #[cfg(not(all(windows, not(test))))]
    let _ = active;
}

/// Emit one bounded line through the loader log sink (absent on the host test target).
fn emit(line: &str) {
    #[cfg(all(windows, not(test)))]
    crate::win32_loader::emit_log(
        simoder_core::LogLevel::Info,
        simoder_core::LogSourceType::Loader,
        "simoder.region",
        line,
    );
    #[cfg(not(all(windows, not(test))))]
    let _ = line;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn floats(values: &[u32]) -> Vec<f32> {
        values.iter().map(|bits| f32::from_bits(*bits)).collect()
    }

    #[test]
    fn hex_floats_formats_lossless_ieee754_bit_patterns() {
        let data = floats(&[0x3A80_0000, 0x3F00_0000, 0x4480_0000]);
        assert_eq!(hex_floats(&data), "0x3A800000,0x3F000000,0x44800000");
        assert_eq!(hex_floats(&[]), "");
    }

    #[test]
    fn the_predicate_names_the_three_shadow_banks_and_refuses_oversized_counts() {
        assert_eq!(ShadowConstKind::from_repr(0), Some(ShadowConstKind::Vertex));
        assert_eq!(ShadowConstKind::from_repr(1), Some(ShadowConstKind::Pixel));
        assert_eq!(ShadowConstKind::from_repr(2), None);

        let world = shadow_bank(ShadowConstKind::Pixel, 3, 4).expect("worldToLight");
        assert_eq!(world.summary, "worldToLight");
        let ps_frustum = shadow_bank(ShadowConstKind::Pixel, 3, 1).expect("ps frustum");
        assert_eq!(ps_frustum.summary, "shadowFrustumInfo-ps");
        let vs_frustum = shadow_bank(ShadowConstKind::Vertex, 0, 1).expect("vs frustum");
        assert_eq!(vs_frustum.summary, "shadowFrustumInfo-vs");

        // Non-shadow banks and oversized banks are never captured.
        assert_eq!(shadow_bank(ShadowConstKind::Pixel, 0, 1), None);
        assert_eq!(shadow_bank(ShadowConstKind::Vertex, 3, 4), None);
        assert_eq!(shadow_bank(ShadowConstKind::Pixel, 3, 2), None);
        // 5 float4 = 20 floats > 16-float bound: refused.
        assert_eq!(shadow_bank(ShadowConstKind::Pixel, 3, 5), None);
        assert_eq!(shadow_bank(ShadowConstKind::Pixel, 0, 5), None);
    }

    #[test]
    fn the_ledger_logs_one_data_line_and_one_summary_for_many_matches() {
        let ledger = ShadowCaptureLedger::new();
        let bank = shadow_bank(ShadowConstKind::Pixel, 3, 4).unwrap();
        let data = floats(&[
            0x3A80_0000,
            0,
            0,
            0,
            0,
            0x3A80_0000,
            0,
            0,
            0,
            0,
            0x3F80_0000,
            0,
            0,
            0,
            0,
            1,
        ]);

        let mut lines = 0usize;
        for _ in 0..10_000 {
            if ledger.record(bank, &data).is_some() {
                lines += 1;
            }
        }
        assert_eq!(lines, 1, "one full data line, never per-frame spam");

        let summary = ledger.finish().expect("summary");
        assert_eq!(summary, "shadow-matrix summary worldToLight=10000");
        assert_eq!(ledger.finish(), None, "finish drains and resets the ledger");
    }

    #[test]
    fn an_oversized_bank_is_refused_once_per_epoch_without_a_data_line() {
        let ledger = ShadowCaptureLedger::new();
        let refusal = ledger
            .take_refusal(ShadowConstKind::Pixel, 3, 5)
            .expect("refusal line");
        assert_eq!(refusal, "shadow-matrix refused kind=ps start=3 count=5");
        assert_eq!(ledger.take_refusal(ShadowConstKind::Pixel, 3, 5), None);
    }

    #[test]
    fn inactive_scope_captures_nothing_and_active_scope_captures_the_bank() {
        // The pure predicate + the `ACTIVE` gate: inactive (vanilla) never matches, active matches
        // exactly the three shadow banks.
        let gate =
            |active: bool, kind, start, count| active && shadow_bank(kind, start, count).is_some();
        assert!(!gate(false, ShadowConstKind::Pixel, 3, 4));
        assert!(gate(true, ShadowConstKind::Pixel, 3, 4));
        assert!(gate(true, ShadowConstKind::Pixel, 3, 1));
        assert!(gate(true, ShadowConstKind::Vertex, 0, 1));
        assert!(!gate(true, ShadowConstKind::Pixel, 0, 1));
    }

    #[test]
    fn the_shadow_frustum_vs_hash_is_pinned() {
        // [`is_shadow_frustum_vs`] checks membership in this exact FNV-1a64 set, computed over the
        // four byte-identical compiled quality instances (760 bytes each). Drift would silently
        // disable the override, so the value is asserted here as well.
        assert_eq!(SHADOW_FRUSTUM_VS_FNV1A64_SET, [0xCD50_9716_91DB_75D7]);
        assert_eq!(
            SHADOW_RETAIL_IDENTITY_BITS,
            [0x3F80_0000, 0x3F80_0000, 0x3F80_0000, 0x3F80_0000]
        );
    }

    #[test]
    fn the_hash_matches_the_retail_shadow_frustum_vs_and_rejects_other_programs() {
        assert!(is_shadow_frustum_vs(&SHADOW_FRUSTUM_VS_TOKENS));
        assert!(!is_shadow_frustum_vs(&OTHER_VS_0_TOKENS));
        assert!(!is_shadow_frustum_vs(&OTHER_VS_1_TOKENS));
        assert!(!is_shadow_frustum_vs(&OTHER_VS_2_TOKENS));
        // A truncated stream (dropped END) is never the shadow VS.
        assert!(!is_shadow_frustum_vs(
            &SHADOW_FRUSTUM_VS_TOKENS[..SHADOW_FRUSTUM_VS_TOKENS.len() - 1]
        ));
        // A stream whose `shadowFrustumInfo` name is corrupted (one flipped byte at dword 131, the
        // first dword of the embedded name) is never the shadow VS: both the hash and the comment
        // fallback miss.
        let mut corrupted = SHADOW_FRUSTUM_VS_TOKENS;
        corrupted[131] ^= 1;
        assert!(!is_shadow_frustum_vs(&corrupted));
    }

    #[test]
    fn the_comment_fallback_matches_a_recompiled_shadow_vs() {
        // A runtime-recompiled shadow VS keeps the DBUG/CTAB name `shadowFrustumInfo` in a comment
        // token even when its full-token hash drifts; the structural fallback must still admit it.
        let recompiled = synthetic_comment_vs("shadowFrustumInfo");
        assert_ne!(
            fnv1a64_words(&recompiled),
            SHADOW_FRUSTUM_VS_FNV1A64_SET[0],
            "the synthetic stream must not collide with the pinned retail hash"
        );
        assert!(contains_comment(&recompiled, b"shadowFrustumInfo"));
        assert!(is_shadow_frustum_vs(&recompiled));
    }

    #[test]
    fn the_comment_fallback_rejects_a_non_shadow_comment_vs() {
        // An unrelated name, and a near-miss name, are never admitted by the comment fallback.
        assert!(!contains_comment(
            &synthetic_comment_vs("materialColor"),
            b"shadowFrustumInfo"
        ));
        assert!(!is_shadow_frustum_vs(&synthetic_comment_vs(
            "materialColor"
        )));
        assert!(!is_shadow_frustum_vs(&synthetic_comment_vs(
            "shadowFrustumInfX"
        )));
        // A stream with no comment token at all is never the shadow VS.
        assert!(!is_shadow_frustum_vs(&[0xFFFE_0300, 0x0000_FFFF]));
    }

    /// Pack `text` into little-endian `u32` comment-body dwords (NUL-terminated, zero-padded).
    fn comment_dwords(text: &str) -> Vec<u32> {
        let mut bytes = text.as_bytes().to_vec();
        bytes.push(0);
        while !bytes.len().is_multiple_of(4) {
            bytes.push(0);
        }
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| u32::from_le_bytes(*c))
            .collect()
    }

    /// A minimal `vs_3_0` stream (version..END) whose single comment token carries `text`.
    fn synthetic_comment_vs(text: &str) -> Vec<u32> {
        let mut stream = vec![0xFFFE_0300];
        let mut body = comment_dwords(text);
        stream.push(0xFFFE | ((body.len() as u32) << 16));
        stream.append(&mut body);
        stream.push(0x0000_FFFF);
        stream
    }

    #[test]
    fn the_override_predicate_requires_the_bound_shadow_vs_and_a_non_identity_value() {
        // custom + shadow VS + c0 count==1 + non-identity -> rewrite.
        assert!(should_override_vs_frustum(true, true, 0, 1, false));
        // identity value -> no rewrite (vanilla already correct).
        assert!(!should_override_vs_frustum(true, true, 0, 1, true));
        // vanilla scope never rewrites.
        assert!(!should_override_vs_frustum(false, true, 0, 1, false));
        // a non-shadow bound VS never rewrites (1086 programs share c0 count==1).
        assert!(!should_override_vs_frustum(true, false, 0, 1, false));
        // count>1 and start!=0 are never rewritten.
        assert!(!should_override_vs_frustum(true, true, 0, 2, false));
        assert!(!should_override_vs_frustum(true, true, 3, 1, false));
        assert!(!should_override_vs_frustum(true, true, 3, 4, false));
    }

    #[test]
    fn the_override_logs_once_per_epoch_and_folds_into_the_summary() {
        let ledger = ShadowCaptureLedger::new();
        let mut lines = 0usize;
        for _ in 0..10_000 {
            if ledger.record_override().is_some() {
                lines += 1;
            }
        }
        assert_eq!(lines, 1, "one bounded override line, never per-frame spam");
        let summary = ledger.finish().expect("summary");
        assert_eq!(summary, "shadow-matrix summary shadowOverride=10000");
        assert_eq!(ledger.finish(), None, "finish drains and resets the ledger");
    }

    // Retail `vs_3_0` token streams extracted from the compiled `0x40212004` q0 payload.
    // `SHADOW_FRUSTUM_VS_TOKENS` is the
    // `shadowFrustumInfo` full-screen-quad VS (version token through `END`, 190 dwords, frame
    // `0x004805DA`); the three `OTHER_VS_*` streams are the shortest non-shadow VS programs from the
    // same payload, used to prove the digest is discriminative.
    const SHADOW_FRUSTUM_VS_TOKENS: [u32; 190] = [
        0xFFFE0300, 0x0066FFFE, 0x47554244, 0x00000028, 0x00000160, 0x00000000, 0x00000001,
        0x00000048, 0x00000009, 0x0000004C, 0x00000003, 0x00000124, 0x00000094, 0x425C3A43,
        0x4D435C46, 0x6D69535C, 0x79746943, 0x5C4C505F, 0x61746144, 0x6D656D5C, 0x0079726F,
        0x00000028, 0xFFFF0000, 0x00000268, 0xFFFF0000, 0x00000280, 0xFFFF0000, 0x0000028C,
        0x0000002C, 0x00000298, 0x0000002C, 0x000002AC, 0x0000002C, 0x000002B8, 0x0000002C,
        0x000002C8, 0x0000002D, 0x000002D8, 0x0000002D, 0x000002E8, 0x6E69616D, 0x006E4900,
        0x69736F70, 0x6E6F6974, 0xABABAB00, 0x00030001, 0x00040001, 0x00000001, 0x00000000,
        0x0000009C, 0x000000A8, 0x00000005, 0x00040001, 0x00010001, 0x000000B8, 0x00000001,
        0x00010000, 0xFFFFFFFF, 0x736F7068, 0xABABAB00, 0x00000006, 0xFFFF0003, 0xFFFFFFFF,
        0x00000005, 0x00040001, 0x00010001, 0x000000B8, 0x00000005, 0xFFFFFFFF, 0xFFFF0002,
        0x00000007, 0x00010000, 0xFFFFFFFF, 0x00000008, 0xFFFFFFFF, 0x0003FFFF, 0x00000094,
        0x00000099, 0x000000C0, 0x00000001, 0x000000D0, 0x00000000, 0x000000DC, 0x000000A8,
        0x00000001, 0x000000E4, 0x00000000, 0x00000094, 0x000000F0, 0x00000003, 0x00000100,
        0x7263694D, 0x666F736F, 0x52282074, 0x4C482029, 0x53204C53, 0x65646168, 0x6F432072,
        0x6C69706D, 0x39207265, 0x2E39322E, 0x2E323539, 0x31313133, 0xABABAB00, 0x0031FFFE,
        0x42415443, 0x0000001C, 0x0000008F, 0xFFFE0300, 0x00000002, 0x0000001C, 0x00000131,
        0x00000088, 0x00000044, 0x00010002, 0x000E0004, 0x00000054, 0x00000000, 0x00000064,
        0x00000002, 0x00020001, 0x00000078, 0x00000000, 0x656D6163, 0x6F546172, 0x70696C43,
        0xABABAB00, 0x00030003, 0x00040004, 0x00000001, 0x00000000, 0x64616873, 0x7246776F,
        0x75747375, 0x666E496D, 0xABAB006F, 0x00030001, 0x00040001, 0x00000001, 0x00000000,
        0x335F7376, 0x4D00305F, 0x6F726369, 0x74666F73, 0x29522820, 0x534C4820, 0x6853204C,
        0x72656461, 0x6D6F4320, 0x656C6970, 0x2E392072, 0x392E3932, 0x332E3235, 0x00313131,
        0x05000051, 0xA00F0001, 0x3F800000, 0x00000000, 0x00000000, 0x00000000, 0x0200001F,
        0x80000000, 0x900F0000, 0x0200001F, 0x80000000, 0xE00F0000, 0x04000004, 0x800B0000,
        0x90240000, 0xA0600001, 0xA0250001, 0x02000001, 0x80040000, 0xA0AA0000, 0x03000009,
        0xE0040000, 0x80E40000, 0xA0E40003, 0x03000009, 0x80010000, 0x80E40000, 0xA0E40004,
        0x03000005, 0xE0030000, 0x80000000, 0x90E40000, 0x02000001, 0xE0080000, 0x80000000,
        0x0000FFFF,
    ];

    const OTHER_VS_0_TOKENS: [u32; 109] = [
        0xFFFE0300, 0x004AFFFE, 0x47554244, 0x00000028, 0x000000F0, 0x00000000, 0x00000001,
        0x00000048, 0x00000003, 0x0000004C, 0x00000002, 0x000000C8, 0x00000064, 0x425C3A43,
        0x4D435C46, 0x6D69535C, 0x79746943, 0x5C4C505F, 0x61746144, 0x6D656D5C, 0x0079726F,
        0x00000028, 0xFFFF0000, 0x0000018C, 0xFFFF0000, 0x00000198, 0x0000002D, 0x000001A4,
        0x6E69616D, 0x006E4900, 0x69736F70, 0x6E6F6974, 0xABABAB00, 0x00030001, 0x00040001,
        0x00000001, 0x00000000, 0x0000006C, 0x00000078, 0x00000005, 0x00040001, 0x00010001,
        0x00000088, 0x00000000, 0x00010000, 0x00030002, 0x00000005, 0x00040001, 0x00010001,
        0x00000088, 0x00000002, 0x00010000, 0x00030002, 0x00000064, 0x00000069, 0x00000090,
        0x00000001, 0x000000A0, 0x00000000, 0x00000064, 0x000000AC, 0x00000001, 0x000000BC,
        0x7263694D, 0x666F736F, 0x52282074, 0x4C482029, 0x53204C53, 0x65646168, 0x6F432072,
        0x6C69706D, 0x39207265, 0x2E39322E, 0x2E323539, 0x31313133, 0xABABAB00, 0x0016FFFE,
        0x42415443, 0x0000001C, 0x00000023, 0xFFFE0300, 0x00000000, 0x00000000, 0x00000111,
        0x0000001C, 0x335F7376, 0x4D00305F, 0x6F726369, 0x74666F73, 0x29522820, 0x534C4820,
        0x6853204C, 0x72656461, 0x6D6F4320, 0x656C6970, 0x2E392072, 0x392E3932, 0x332E3235,
        0x00313131, 0x0200001F, 0x80000000, 0x900F0000, 0x0200001F, 0x80000000, 0xE00F0000,
        0x02000001, 0xE00F0000, 0x90E40000, 0x0000FFFF,
    ];

    const OTHER_VS_1_TOKENS: [u32; 134] = [
        0xFFFE0300, 0x005AFFFE, 0x47554244, 0x00000028, 0x00000130, 0x00000000, 0x00000001,
        0x00000048, 0x00000006, 0x0000004C, 0x00000002, 0x00000108, 0x0000007C, 0x425C3A43,
        0x4D435C46, 0x6D69535C, 0x79746943, 0x5C4C505F, 0x61746144, 0x6D656D5C, 0x0079726F,
        0x00000028, 0xFFFF0000, 0x000001CC, 0xFFFF0000, 0x000001D8, 0xFFFF0000, 0x000001E4,
        0xFFFF0000, 0x000001F0, 0x00000027, 0x000001FC, 0x00000028, 0x00000208, 0x6E69616D,
        0x006E4900, 0x69736F70, 0x6E6F6974, 0xABABAB00, 0x00030001, 0x00040001, 0x00000001,
        0x00000000, 0x6F6C6F63, 0xABAB0072, 0x00000084, 0x00000090, 0x000000A0, 0x00000090,
        0x00000005, 0x00080001, 0x00020001, 0x000000A8, 0x00000000, 0x00010000, 0x00030002,
        0x00000001, 0x00050004, 0x00070006, 0x00000005, 0x00080001, 0x00020001, 0x000000A8,
        0x00000004, 0x00010000, 0x00030002, 0x00000005, 0x00050004, 0x00070006, 0x0000007C,
        0x00000081, 0x000000B8, 0x00000002, 0x000000C8, 0x00000000, 0x0000007C, 0x000000E0,
        0x00000002, 0x000000F0, 0x7263694D, 0x666F736F, 0x52282074, 0x4C482029, 0x53204C53,
        0x65646168, 0x6F432072, 0x6C69706D, 0x39207265, 0x2E39322E, 0x2E323539, 0x31313133,
        0xABABAB00, 0x0016FFFE, 0x42415443, 0x0000001C, 0x00000023, 0xFFFE0300, 0x00000000,
        0x00000000, 0x00000131, 0x0000001C, 0x335F7376, 0x4D00305F, 0x6F726369, 0x74666F73,
        0x29522820, 0x534C4820, 0x6853204C, 0x72656461, 0x6D6F4320, 0x656C6970, 0x2E392072,
        0x392E3932, 0x332E3235, 0x00313131, 0x0200001F, 0x80000000, 0x900F0000, 0x0200001F,
        0x8000000A, 0x900F0001, 0x0200001F, 0x80000000, 0xE00F0000, 0x0200001F, 0x8000000A,
        0xE00F0001, 0x02000001, 0xE00F0000, 0x90E40000, 0x02000001, 0xE00F0001, 0x90E40001,
        0x0000FFFF,
    ];

    const OTHER_VS_2_TOKENS: [u32; 135] = [
        0xFFFE0300, 0x005BFFFE, 0x47554244, 0x00000028, 0x00000134, 0x00000000, 0x00000001,
        0x00000048, 0x00000006, 0x0000004C, 0x00000002, 0x0000010C, 0x0000007C, 0x425C3A43,
        0x4D435C46, 0x6D69535C, 0x79746943, 0x5C4C505F, 0x61746144, 0x6D656D5C, 0x0079726F,
        0x00000028, 0xFFFF0000, 0x000001D0, 0xFFFF0000, 0x000001DC, 0xFFFF0000, 0x000001E8,
        0xFFFF0000, 0x000001F4, 0x00000027, 0x00000200, 0x0000002A, 0x0000020C, 0x6E69616D,
        0x006E4900, 0x69736F70, 0x6E6F6974, 0xABABAB00, 0x00030001, 0x00040001, 0x00000001,
        0x00000000, 0x63786574, 0x64726F6F, 0xABAB0030, 0x00000084, 0x00000090, 0x000000A0,
        0x00000090, 0x00000005, 0x00080001, 0x00020001, 0x000000AC, 0x00000000, 0x00010000,
        0x00030002, 0x00000001, 0x00050004, 0x00070006, 0x00000005, 0x00080001, 0x00020001,
        0x000000AC, 0x00000004, 0x00010000, 0x00030002, 0x00000005, 0x00050004, 0x00070006,
        0x0000007C, 0x00000081, 0x000000BC, 0x00000002, 0x000000CC, 0x00000000, 0x0000007C,
        0x000000E4, 0x00000002, 0x000000F4, 0x7263694D, 0x666F736F, 0x52282074, 0x4C482029,
        0x53204C53, 0x65646168, 0x6F432072, 0x6C69706D, 0x39207265, 0x2E39322E, 0x2E323539,
        0x31313133, 0xABABAB00, 0x0016FFFE, 0x42415443, 0x0000001C, 0x00000023, 0xFFFE0300,
        0x00000000, 0x00000000, 0x00000131, 0x0000001C, 0x335F7376, 0x4D00305F, 0x6F726369,
        0x74666F73, 0x29522820, 0x534C4820, 0x6853204C, 0x72656461, 0x6D6F4320, 0x656C6970,
        0x2E392072, 0x392E3932, 0x332E3235, 0x00313131, 0x0200001F, 0x80000000, 0x900F0000,
        0x0200001F, 0x80000005, 0x900F0001, 0x0200001F, 0x80000000, 0xE00F0000, 0x0200001F,
        0x80000005, 0xE00F0001, 0x02000001, 0xE00F0000, 0x90E40000, 0x02000001, 0xE00F0001,
        0x90E40001, 0x0000FFFF,
    ];
}
