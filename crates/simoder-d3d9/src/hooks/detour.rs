#![forbid(unsafe_code)]

//! Detour planning: the exact byte images a `Pre`/`Post` installer writes.
//!
//! Planning is pure and testable. The installer supplies the destination page (allocated by the
//! single `crate::win32_memory` owner) and performs the write under
//! `crate::win32_pointer_slot::with_slot_protection`; this module only decides *what* to write:
//! the five-byte `E9 rel32` that replaces the seam entry and the trampoline that continues the
//! original prologue. It is the primitive the registry's `HookInstaller` builds on, not a second
//! dispatch path.

use super::relocate::{RelocateError, relocate_prologue};

/// A planned entry detour and the trampoline it needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetourPlan {
    /// Five-byte `E9 rel32` to overwrite at [`Self::site_va`].
    pub entry_bytes: [u8; 5],
    /// Relocated prologue followed by the `E9 rel32` back to `site_va + stolen_len`.
    pub trampoline: Vec<u8>,
    /// Number of site bytes the detour steals; the trampoline resumes after them.
    pub stolen_len: usize,
    /// Virtual address of the seam site.
    pub site_va: u32,
    /// Virtual address the trampoline must be placed at.
    pub trampoline_va: u32,
}

/// Build the five-byte `E9 rel32` that transfers control from `site_va` to `target_va`.
///
/// Fails closed with [`RelocateError::Overflow`] when the displacement does not fit a signed 32-bit
/// value (only possible across the extreme ends of the 32-bit address space).
pub fn emit_entry_jump(site_va: u32, target_va: u32) -> Result<[u8; 5], RelocateError> {
    let displacement = i64::from(target_va) - (i64::from(site_va) + 5);
    let value = i32::try_from(displacement).map_err(|_| RelocateError::Overflow { offset: 0 })?;
    let mut bytes = [0u8; 5];
    bytes[0] = 0xE9;
    bytes[1..].copy_from_slice(&value.to_le_bytes());
    Ok(bytes)
}

/// Decode the absolute target of a five-byte `E9 rel32` at `site_va`.
///
/// Returns `None` when the bytes do not start with `E9` or the decoded target overflows the
/// 32-bit address space. Callers use this to verify that a live site still targets the detour
/// they installed before overwriting or restoring it.
pub fn decode_entry_jump(site_va: u32, bytes: &[u8; 5]) -> Option<u32> {
    if bytes[0] != 0xE9 {
        return None;
    }
    let displacement = i32::from_le_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]);
    u32::try_from(i64::from(site_va) + 5 + i64::from(displacement)).ok()
}

/// Verify that the live entry at `site_va` still starts with an `E9` jump to `expected_target`.
///
/// Used before restoring or replacing any detour: a site re-pointed by another writer or already
/// reverted to retail bytes fails closed instead of being clobbered.
pub fn verify_entry_jump(
    site_va: u32,
    bytes: &[u8; 5],
    expected_target: u32,
) -> Result<(), String> {
    match decode_entry_jump(site_va, bytes) {
        Some(actual) if actual == expected_target => Ok(()),
        Some(actual) => Err(format!(
            "entry at 0x{site_va:08X} targets 0x{actual:08X}, not the expected 0x{expected_target:08X}"
        )),
        None => Err(format!(
            "entry at 0x{site_va:08X} no longer starts with a valid E9 detour"
        )),
    }
}

/// Plan an entry detour at `site_va` whose hook runs at `hook_va`, with the relocated prologue
/// placed at `trampoline_va`.
///
/// The stolen window covers at least `min_len` bytes and always ends on an instruction boundary; a
/// prologue the decoder cannot measure, or a short branch that cannot reach from the trampoline,
/// fails closed.
pub fn plan_detour(
    source: &[u8],
    site_va: u32,
    hook_va: u32,
    trampoline_va: u32,
    min_len: usize,
) -> Result<DetourPlan, RelocateError> {
    let prologue = relocate_prologue(source, site_va, trampoline_va, min_len)?;
    let trampoline = prologue.with_return_jump()?;
    let entry_bytes = emit_entry_jump(site_va, hook_va)?;
    Ok(DetourPlan {
        entry_bytes,
        trampoline,
        stolen_len: prologue.stolen_len(),
        site_va,
        trampoline_va,
    })
}

/// FNV-1a 32-bit hash of `bytes` — the integrity digest recorded for a relocated window.
///
/// The installer re-hashes the bytes it reads back from the seam site and refuses to patch when the
/// digest differs from the authoring-time value.
pub fn fnv1a32(bytes: &[u8]) -> u32 {
    let mut hash = 0x811c_9dc5u32;
    for &byte in bytes {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

/// Why the bytes read back from a seam site did not match the verified prologue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum WindowMismatch {
    /// The window is shorter than the verified prefix.
    #[error("stolen window is {actual} bytes, shorter than the {expected}-byte prefix")]
    TooShort {
        /// Length of the verified prefix.
        expected: usize,
        /// Length actually available at the site.
        actual: usize,
    },
    /// The window's leading bytes differ from the verified prefix.
    #[error("stolen window does not start with the verified prefix")]
    PrefixMismatch,
}

/// Verify the bytes read back from a seam site still start with the verified prefix.
///
/// The installer runs this immediately before writing, so a site that changed between resolve and
/// install fails closed instead of patching the wrong instruction.
pub fn verify_stolen_window(expected_prefix: &[u8], window: &[u8]) -> Result<(), WindowMismatch> {
    if window.len() < expected_prefix.len() {
        return Err(WindowMismatch::TooShort {
            expected: expected_prefix.len(),
            actual: window.len(),
        });
    }
    if !window.starts_with(expected_prefix) {
        return Err(WindowMismatch::PrefixMismatch);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Read the `E9 rel32` at `bytes[at..at + 5]` (placed at `base_va + at`) and return the
    /// absolute target.
    fn jump_target(bytes: &[u8], at: usize, base_va: u32) -> u32 {
        assert_eq!(bytes[at], 0xE9);
        let displacement =
            i32::from_le_bytes([bytes[at + 1], bytes[at + 2], bytes[at + 3], bytes[at + 4]]);
        (i64::from(base_va) + at as i64 + 5 + i64::from(displacement)) as u32
    }

    #[test]
    fn entry_jump_reaches_the_hook() {
        let bytes = emit_entry_jump(0x0040_1000, 0x2000_0000).unwrap();
        let target = 0x0040_1000i64
            + 5
            + i64::from(i32::from_le_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]));
        assert_eq!(target as u32, 0x2000_0000);
    }

    #[test]
    fn entry_jump_fails_closed_across_the_extreme_address_range() {
        assert!(matches!(
            emit_entry_jump(0x0000_0000, 0xFFFF_FFFF),
            Err(RelocateError::Overflow { .. })
        ));
    }

    #[test]
    fn entry_jump_decode_rejects_foreign_and_reverted_sites() {
        let site = 0x0040_1000;
        let ours = 0x2000_0000;
        let foreign = 0x2000_4000;
        let encoded = emit_entry_jump(site, ours).unwrap();
        assert_eq!(decode_entry_jump(site, &encoded), Some(ours));
        verify_entry_jump(site, &encoded, ours).unwrap();

        let forged = emit_entry_jump(site, foreign).unwrap();
        assert_eq!(decode_entry_jump(site, &forged), Some(foreign));
        assert!(
            verify_entry_jump(site, &forged, ours)
                .unwrap_err()
                .contains("targets 0x20004000")
        );

        let reverted = [0x83, 0xEC, 0x30, 0x53, 0x55];
        assert_eq!(decode_entry_jump(site, &reverted), None);
        assert!(
            verify_entry_jump(site, &reverted, ours)
                .unwrap_err()
                .contains("no longer starts with a valid E9")
        );
    }

    #[test]
    fn plan_places_a_resuming_trampoline() {
        // push ebp; mov ebp, esp — two three-byte-boundary instructions (1 + 2).
        let source = [0x55, 0x8B, 0xEC, 0x90];
        let plan = plan_detour(&source, 0x0040_1000, 0x2000_0000, 0x3000_0000, 3).unwrap();

        assert_eq!(plan.stolen_len, 3);
        assert_eq!(plan.entry_bytes[0], 0xE9);
        // The trampoline is the relocated prologue plus a jump back to site + stolen_len.
        let jump_at = plan.trampoline.len() - 5;
        assert_eq!(
            jump_target(&plan.trampoline, jump_at, plan.trampoline_va),
            0x0040_1000 + plan.stolen_len as u32,
            "trampoline resumes at the first un-stolen site byte"
        );
        // The relocated prologue bytes are preserved for a branch-free window.
        assert_eq!(&plan.trampoline[..3], &source[..3]);
    }

    #[test]
    fn plan_fails_closed_on_a_prologue_the_decoder_cannot_measure() {
        // VEX prefix is outside the prologue decoder surface.
        assert!(
            plan_detour(
                &[0xC5, 0xF8, 0x77],
                0x0040_1000,
                0x2000_0000,
                0x3000_0000,
                3
            )
            .is_err()
        );
    }

    #[test]
    fn fnv1a_matches_the_reference_vector() {
        assert_eq!(fnv1a32(b""), 0x811c_9dc5);
        assert_eq!(fnv1a32(b"a"), 0xe40c_292c);
        assert_eq!(fnv1a32(b"foobar"), 0xbf9c_f968);
    }

    #[test]
    fn fnv1a_is_sensitive_to_a_single_changed_byte() {
        assert_ne!(fnv1a32(&[0x55, 0x8B, 0xEC]), fnv1a32(&[0x55, 0x8B, 0xED]));
    }

    #[test]
    fn verify_accepts_the_verified_prefix() {
        assert!(verify_stolen_window(&[0x55, 0x8B], &[0x55, 0x8B, 0xEC, 0x90]).is_ok());
    }

    #[test]
    fn verify_fails_closed_on_a_shorter_window() {
        assert_eq!(
            verify_stolen_window(&[0x55, 0x8B, 0xEC], &[0x55, 0x8B]),
            Err(WindowMismatch::TooShort {
                expected: 3,
                actual: 2
            })
        );
    }

    #[test]
    fn verify_fails_closed_on_a_mismatched_prefix() {
        assert_eq!(
            verify_stolen_window(&[0x55, 0x8B], &[0x55, 0x8C, 0xEC]),
            Err(WindowMismatch::PrefixMismatch)
        );
    }
}
