#![forbid(unsafe_code)]

//! Clock-domain seam catalogue: fail-closed `SimCity.exe 10.3.6.0` + `EAWebKit.dll 12.4.2.2` seams.
//!
//! SimCity's `appTimeCallback` (`SimCity.exe + 0x0064_19A0`) raises x87 precision via `_controlfp_s`,
//! reads `GetSystemTimeAsFileTime`, restores the caller's x87 precision too early, and only then
//! computes `ft * 1e-7 - 11644473600.0`. Because Direct3D9 runs the main thread at 24-bit x87
//! precision, Unix epoch seconds quantize to 1024-second steps and `WTF::currentTime`
//! (`EAWebKit.dll + 0x0067_E680`) monotonically latches `lastTime` (`EAWebKit.dll + 0x008B_4328`)
//! up to 512 seconds into the future, stalling all EAWebKit UI timers (including city load).
//!
//! Every seam in [`ClockSeam`] is fail-closed against exact SHA-256 digests and verified byte
//! templates before any pointer-slot swap or `lastTime` unlatch occurs.

use simoder_crash::RETAIL_EAWEBKIT_DLL_SHA256;
use simoder_scripting::RETAIL_SIMCITY_EXE_SHA256;
use strum::{Display, EnumString, IntoStaticStr, VariantArray};

use crate::hooks::handlers::SeamAbi;
use crate::hooks::spec::{InstallKind, TargetProfile, TargetSpec};
use crate::hooks::types::DataSlotType;

/// Preferred retail `SimCity.exe 10.3.6.0` image base (`0x0040_0000`).
pub const RETAIL_SIMCITY_IMAGE_BASE: u32 = 0x0040_0000;

/// Retail `SimCity.exe 10.3.6.0` RVA (`0x0064_19A0`, VA `0x00A4_19A0`) of the stock EAWebKit
/// `appTimeCallback` implementation.
pub const SIMCITY_TIME_CALLBACK_RVA: u32 = 0x0064_19A0;

/// Preferred retail `EAWebKit.dll 12.4.2.2` image base (`0x1000_0000`).
pub const EAWEBKIT_PREFERRED_BASE: u32 = 0x1000_0000;

/// Retail `EAWebKit.dll 12.4.2.2` RVA (`0x0067_E680`) of `WTF::currentTime`.
pub const EAWEBKIT_CURRENT_TIME_RVA: u32 = 0x0067_E680;

/// Retail `EAWebKit.dll 12.4.2.2` RVA (`0x008B_2F44`) of the `appTimeCallback` function pointer slot.
pub const EAWEBKIT_TIME_CALLBACK_SLOT_RVA: u32 = 0x008B_2F44;

/// Retail `EAWebKit.dll 12.4.2.2` RVA (`0x008B_4328`) of the monotonic `double lastTime` latch.
pub const EAWEBKIT_LAST_TIME_RVA: u32 = 0x008B_4328;

/// Verified 100-byte machine-code template of `SimCity.exe + 0x0064_19A0` (`CB_ORIG`).
pub const SIMCITY_TIME_CALLBACK_ORIG: [u8; 100] = [
    0x83, 0xEC, 0x14, 0x56, 0x8B, 0x35, 0xA8, 0xE4, 0xCE, 0x00, 0x6A, 0x00, 0x8D, 0x44, 0x24, 0x08,
    0x6A, 0x00, 0x50, 0xFF, 0xD6, 0x68, 0x00, 0x00, 0x03, 0x00, 0x6A, 0x00, 0x6A, 0x00, 0xFF, 0xD6,
    0x83, 0xC4, 0x18, 0x8D, 0x4C, 0x24, 0x08, 0x51, 0xFF, 0x15, 0x5C, 0xE1, 0xCE, 0x00, 0x8B, 0x4C,
    0x24, 0x04, 0x8B, 0x54, 0x24, 0x08, 0x8B, 0x44, 0x24, 0x0C, 0x68, 0x00, 0x00, 0x03, 0x00, 0x51,
    0x6A, 0x00, 0x89, 0x54, 0x24, 0x1C, 0x89, 0x44, 0x24, 0x20, 0xFF, 0xD6, 0xDF, 0x6C, 0x24, 0x1C,
    0x83, 0xC4, 0x0C, 0x5E, 0xDC, 0x0D, 0x38, 0x57, 0xD6, 0x00, 0xDC, 0x25, 0x30, 0x57, 0xD6, 0x00,
    0x83, 0xC4, 0x14, 0xC3,
];

/// Verified 76-byte machine-code template of `EAWebKit.dll + 0x0067_E680` (`WTF::currentTime`,
/// preferred base `0x1000_0000`).
pub const EAWEBKIT_CURRENT_TIME_ORIG: [u8; 76] = [
    0x83, 0xEC, 0x08, 0x83, 0x3D, 0x44, 0x2F, 0x8B, 0x10, 0x00, 0x74, 0x08, 0xFF, 0x15, 0x44, 0x2F,
    0x8B, 0x10, 0xEB, 0x17, 0x6A, 0x00, 0xFF, 0x15, 0x24, 0x52, 0x77, 0x10, 0x89, 0x44, 0x24, 0x04,
    0x89, 0x54, 0x24, 0x08, 0xDF, 0x6C, 0x24, 0x04, 0x83, 0xC4, 0x04, 0xDD, 0x05, 0x28, 0x43, 0x8B,
    0x10, 0xD8, 0xD1, 0xDF, 0xE0, 0xF6, 0xC4, 0x41, 0x75, 0x06, 0xDD, 0xD9, 0x83, 0xC4, 0x08, 0xC3,
    0xDD, 0xD8, 0xDD, 0x15, 0x28, 0x43, 0x8B, 0x10, 0x83, 0xC4, 0x08, 0xC3,
];

/// Qualified native seams in `SimCity.exe 10.3.6.0` and `EAWebKit.dll 12.4.2.2`.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Display,
    EnumString,
    IntoStaticStr,
    VariantArray,
)]
#[strum(serialize_all = "camelCase")]
pub enum ClockSeam {
    /// `EAWebKit.dll + 0x0067_E680`: `WTF::currentTime` verified read-only anchor.
    ClockEaWebKitCurrentTime,
    /// `EAWebKit.dll + 0x008B_2F44`: `appTimeCallback` pointer slot patched via atomic CAS.
    ClockEaWebKitTimeCallbackSlot,
    /// `EAWebKit.dll + 0x008B_4328`: monotonic `double lastTime` cell unlatched when skewed ahead.
    ClockEaWebKitLastTime,
    /// `SimCity.exe + 0x0064_19A0`: stock `appTimeCallback` verified read-only anchor.
    ClockSimCityTimeCallback,
}

impl ClockSeam {
    /// Whether this seam is a procedure entry suitable for a `Pre`/`Post` hook.
    pub const fn is_procedure_entry(self) -> bool {
        matches!(
            self,
            Self::ClockEaWebKitCurrentTime | Self::ClockSimCityTimeCallback
        )
    }

    /// Verified calling convention for callable [`InstallKind::PointerSlot`] seams; [`SeamAbi::Unknown`]
    /// otherwise.
    pub const fn abi(self) -> SeamAbi {
        match self {
            Self::ClockEaWebKitTimeCallbackSlot
            | Self::ClockEaWebKitCurrentTime
            | Self::ClockSimCityTimeCallback => SeamAbi::CdeclF64,
            Self::ClockEaWebKitLastTime => SeamAbi::Unknown,
        }
    }

    /// Typed value shape for [`InstallKind::DataSlot`] seams; `None` otherwise.
    pub const fn data_slot_type(self) -> Option<DataSlotType> {
        match self {
            Self::ClockEaWebKitLastTime => Some(DataSlotType::F64),
            Self::ClockEaWebKitCurrentTime
            | Self::ClockEaWebKitTimeCallbackSlot
            | Self::ClockSimCityTimeCallback => None,
        }
    }

    /// How this seam is installed or observed by the native layer.
    pub const fn install_kind(self) -> InstallKind {
        match self {
            Self::ClockEaWebKitCurrentTime | Self::ClockSimCityTimeCallback => {
                InstallKind::EntryDetour
            }
            Self::ClockEaWebKitTimeCallbackSlot => InstallKind::PointerSlot,
            Self::ClockEaWebKitLastTime => InstallKind::DataSlot,
        }
    }

    /// Retail RVA within the owning module (`EAWebKit.dll` or `SimCity.exe`).
    pub const fn retail_rva(self) -> u32 {
        match self {
            Self::ClockEaWebKitCurrentTime => EAWEBKIT_CURRENT_TIME_RVA,
            Self::ClockEaWebKitTimeCallbackSlot => EAWEBKIT_TIME_CALLBACK_SLOT_RVA,
            Self::ClockEaWebKitLastTime => EAWEBKIT_LAST_TIME_RVA,
            Self::ClockSimCityTimeCallback => SIMCITY_TIME_CALLBACK_RVA,
        }
    }

    /// Build-pinned target specification evaluated by [`crate::hooks::spec::resolve_target`].
    pub fn target_spec(self) -> TargetSpec {
        match self {
            Self::ClockEaWebKitCurrentTime => TargetSpec::new(
                InstallKind::EntryDetour,
                vec![TargetProfile::pinned_hint_for(
                    RETAIL_EAWEBKIT_DLL_SHA256,
                    EAWEBKIT_CURRENT_TIME_RVA,
                    &EAWEBKIT_CURRENT_TIME_ORIG[..10],
                )],
            ),
            Self::ClockEaWebKitTimeCallbackSlot => TargetSpec::slot(
                InstallKind::PointerSlot,
                EAWEBKIT_TIME_CALLBACK_SLOT_RVA,
                vec![TargetProfile::pinned_hint(
                    SIMCITY_TIME_CALLBACK_RVA,
                    &SIMCITY_TIME_CALLBACK_ORIG[..10],
                )],
            ),
            Self::ClockEaWebKitLastTime => TargetSpec::new(
                InstallKind::DataSlot,
                vec![TargetProfile::pinned_hint_for(
                    RETAIL_EAWEBKIT_DLL_SHA256,
                    EAWEBKIT_LAST_TIME_RVA,
                    &[],
                )],
            ),
            Self::ClockSimCityTimeCallback => TargetSpec::new(
                InstallKind::EntryDetour,
                vec![TargetProfile::pinned_hint(
                    SIMCITY_TIME_CALLBACK_RVA,
                    &SIMCITY_TIME_CALLBACK_ORIG[..10],
                )],
            ),
        }
    }
}

/// Verify that `bytes` is the retail `SimCity.exe + 0x0064_19A0` callback site (`CB_ORIG`) or the
/// loader's dormant free-entry `E9` adapter at that site.
///
/// Simoder's loader installs one `E9 rel32` + five NOPs over the first ten callback bytes at
/// bootstrap, leaving bytes 10..100 of `CB_ORIG` intact. The clock pointer/data-slot seams must
/// stay usable while that adapter is armed, so both shapes pass here; the adapter target is
/// verified as the loader-owned hooks-v2 adapter separately in `probe_and_verify_clock_seams`.
pub fn verify_simcity_time_callback(bytes: &[u8]) -> bool {
    if bytes.len() < SIMCITY_TIME_CALLBACK_ORIG.len() {
        return false;
    }
    let site = &bytes[..SIMCITY_TIME_CALLBACK_ORIG.len()];
    if site == SIMCITY_TIME_CALLBACK_ORIG {
        return true;
    }
    site[0] == 0xE9 && site[5..10] == [0x90; 5] && site[10..] == SIMCITY_TIME_CALLBACK_ORIG[10..]
}

/// Decode the `E9 rel32` target of the loader's free-entry adapter at `site_va`.
///
/// Returns `None` when `bytes` is the stock callback or any other shape, so callers can keep
/// fail-closed behavior for foreign hooks.
pub fn simcity_time_callback_adapter_target(bytes: &[u8], site_va: u32) -> Option<u32> {
    if bytes.len() < SIMCITY_TIME_CALLBACK_ORIG.len() {
        return None;
    }
    let site = &bytes[..SIMCITY_TIME_CALLBACK_ORIG.len()];
    if site != SIMCITY_TIME_CALLBACK_ORIG && verify_simcity_time_callback(bytes) {
        let rel = i32::from_le_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]);
        // x86 `E9 rel32` target arithmetic wraps at 32 bits; a wrapped/foreign target must still
        // be reported as `Some` so the loader-ownership check rejects it instead of skipping it.
        return Some(site_va.wrapping_add(5).wrapping_add(rel as u32));
    }
    None
}

/// Verify that `bytes` matches `EAWebKit.dll + 0x0067_E680` (`WTF::currentTime`) with ASLR
/// relocations applied for `image_base` and validated against `image_size`.
pub fn verify_eawebkit_current_time(bytes: &[u8], image_base: u32, image_size: u32) -> bool {
    if bytes.len() < EAWEBKIT_CURRENT_TIME_ORIG.len() || image_size == 0 {
        return false;
    }
    let delta = image_base.wrapping_sub(EAWEBKIT_PREFERRED_BASE);
    let mut i = 0usize;
    while i < EAWEBKIT_CURRENT_TIME_ORIG.len() {
        if i + 4 <= EAWEBKIT_CURRENT_TIME_ORIG.len() {
            let expected_pref = u32::from_le_bytes([
                EAWEBKIT_CURRENT_TIME_ORIG[i],
                EAWEBKIT_CURRENT_TIME_ORIG[i + 1],
                EAWEBKIT_CURRENT_TIME_ORIG[i + 2],
                EAWEBKIT_CURRENT_TIME_ORIG[i + 3],
            ]);
            if expected_pref >= EAWEBKIT_PREFERRED_BASE
                && expected_pref - EAWEBKIT_PREFERRED_BASE < image_size
            {
                let actual =
                    u32::from_le_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]);
                if actual != expected_pref.wrapping_add(delta) {
                    return false;
                }
                i += 4;
                continue;
            }
        }
        if bytes[i] != EAWEBKIT_CURRENT_TIME_ORIG[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// Fail-closed resolved virtual addresses for the `clock` domain across `SimCity.exe` and `EAWebKit.dll`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedClockSeams {
    /// Virtual address of `SimCity.exe + 0x0064_19A0` (`0x00A4_19A0`).
    pub simcity_callback_va: u32,
    /// Virtual address of `EAWebKit.dll + 0x0067_E680` (`WTF::currentTime`).
    pub eawebkit_current_time_va: u32,
    /// Virtual address of `EAWebKit.dll + 0x008B_2F44` (`appTimeCallback` slot).
    pub eawebkit_callback_slot_va: u32,
    /// Virtual address of `EAWebKit.dll + 0x008B_4328` (`double lastTime`).
    pub eawebkit_last_time_va: u32,
}

impl ResolvedClockSeams {
    /// Verify module SHA-256 digests, image layout, and exact machine-code templates before
    /// returning live virtual addresses.
    pub fn resolve_retail(
        simcity_sha256: &str,
        simcity_base: u32,
        simcity_callback_bytes: &[u8],
        eawebkit_sha256: &str,
        eawebkit_base: u32,
        eawebkit_image_size: u32,
        eawebkit_current_time_bytes: &[u8],
    ) -> Result<Self, String> {
        if !RETAIL_SIMCITY_EXE_SHA256.eq_ignore_ascii_case(simcity_sha256) {
            return Err(format!(
                "unsupported SimCity.exe build '{simcity_sha256}' for clock engine (expected {RETAIL_SIMCITY_EXE_SHA256})"
            ));
        }
        if simcity_base != RETAIL_SIMCITY_IMAGE_BASE {
            return Err(format!(
                "unexpected SimCity.exe image base 0x{simcity_base:08X} (expected 0x{RETAIL_SIMCITY_IMAGE_BASE:08X})"
            ));
        }
        if !RETAIL_EAWEBKIT_DLL_SHA256.eq_ignore_ascii_case(eawebkit_sha256) {
            return Err(format!(
                "unsupported EAWebKit.dll build '{eawebkit_sha256}' for clock engine (expected {RETAIL_EAWEBKIT_DLL_SHA256})"
            ));
        }
        if eawebkit_image_size < EAWEBKIT_LAST_TIME_RVA + 8 {
            return Err(format!(
                "EAWebKit.dll SizeOfImage 0x{eawebkit_image_size:08X} is smaller than lastTime RVA"
            ));
        }
        if !verify_simcity_time_callback(simcity_callback_bytes) {
            return Err("SimCity.exe appTimeCallback bytes failed retail verification".into());
        }
        if !verify_eawebkit_current_time(
            eawebkit_current_time_bytes,
            eawebkit_base,
            eawebkit_image_size,
        ) {
            return Err("EAWebKit.dll WTF::currentTime bytes failed retail verification".into());
        }

        let simcity_callback_va = simcity_base
            .checked_add(SIMCITY_TIME_CALLBACK_RVA)
            .ok_or_else(|| "SimCity callback VA overflow".to_string())?;
        let eawebkit_current_time_va = eawebkit_base
            .checked_add(EAWEBKIT_CURRENT_TIME_RVA)
            .ok_or_else(|| "EAWebKit currentTime VA overflow".to_string())?;
        let eawebkit_callback_slot_va = eawebkit_base
            .checked_add(EAWEBKIT_TIME_CALLBACK_SLOT_RVA)
            .ok_or_else(|| "EAWebKit callback slot VA overflow".to_string())?;
        let eawebkit_last_time_va = eawebkit_base
            .checked_add(EAWEBKIT_LAST_TIME_RVA)
            .ok_or_else(|| "EAWebKit lastTime VA overflow".to_string())?;

        if !eawebkit_last_time_va.is_multiple_of(8) {
            return Err(format!(
                "EAWebKit.dll lastTime VA 0x{eawebkit_last_time_va:08X} is not 8-byte aligned"
            ));
        }

        Ok(Self {
            simcity_callback_va,
            eawebkit_current_time_va,
            eawebkit_callback_slot_va,
            eawebkit_last_time_va,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_EAWEBKIT_IMAGE_SIZE: u32 = 0x00A0_0000;

    /// Build a synthetic `WTF::currentTime` byte image relocated from `0x1000_0000` to `image_base`.
    fn relocate_current_time(image_base: u32) -> [u8; 76] {
        let mut buf = EAWEBKIT_CURRENT_TIME_ORIG;
        let delta = image_base.wrapping_sub(EAWEBKIT_PREFERRED_BASE);
        for offset in [5usize, 14, 24, 45, 68] {
            let val = u32::from_le_bytes([
                buf[offset],
                buf[offset + 1],
                buf[offset + 2],
                buf[offset + 3],
            ]);
            buf[offset..offset + 4].copy_from_slice(&val.wrapping_add(delta).to_le_bytes());
        }
        buf
    }

    #[test]
    fn eawebkit_current_time_verifies_preferred_and_aslr_bases() {
        assert!(verify_eawebkit_current_time(
            &EAWEBKIT_CURRENT_TIME_ORIG,
            EAWEBKIT_PREFERRED_BASE,
            TEST_EAWEBKIT_IMAGE_SIZE,
        ));
        let rebased = relocate_current_time(0x5A30_0000);
        assert!(verify_eawebkit_current_time(
            &rebased,
            0x5A30_0000,
            TEST_EAWEBKIT_IMAGE_SIZE,
        ));

        let mut bad_opcode = rebased;
        bad_opcode[0] ^= 0x01;
        assert!(!verify_eawebkit_current_time(
            &bad_opcode,
            0x5A30_0000,
            TEST_EAWEBKIT_IMAGE_SIZE,
        ));

        // Passing the wrong base must fail relocation verification.
        assert!(!verify_eawebkit_current_time(
            &rebased,
            0x5B00_0000,
            TEST_EAWEBKIT_IMAGE_SIZE,
        ));
        assert!(!verify_eawebkit_current_time(
            &EAWEBKIT_CURRENT_TIME_ORIG[..20],
            EAWEBKIT_PREFERRED_BASE,
            TEST_EAWEBKIT_IMAGE_SIZE,
        ));
    }

    #[test]
    fn simcity_callback_matches_stock_or_loader_adapter_template() {
        assert!(verify_simcity_time_callback(&SIMCITY_TIME_CALLBACK_ORIG));
        assert_eq!(
            simcity_time_callback_adapter_target(&SIMCITY_TIME_CALLBACK_ORIG, 0x00A4_19A0),
            None
        );

        // Live shape observed with Simoder's dormant clock free-entry adapter armed:
        // `E9 rel32` + five NOPs, followed by the original bytes 10..100.
        let mut adapter = SIMCITY_TIME_CALLBACK_ORIG;
        adapter[..10]
            .copy_from_slice(&[0xE9, 0x4B, 0xF5, 0x43, 0x6A, 0x90, 0x90, 0x90, 0x90, 0x90]);
        assert!(verify_simcity_time_callback(&adapter));
        assert_eq!(
            simcity_time_callback_adapter_target(&adapter, 0x00A4_19A0),
            Some(0x6AE8_0EF0)
        );

        let mut flipped = SIMCITY_TIME_CALLBACK_ORIG;
        flipped[42] ^= 0x80;
        assert!(!verify_simcity_time_callback(&flipped));
        assert!(!verify_simcity_time_callback(
            &SIMCITY_TIME_CALLBACK_ORIG[..99]
        ));

        let mut foreign_tail = adapter;
        foreign_tail[42] ^= 0x80;
        assert!(!verify_simcity_time_callback(&foreign_tail));
        assert_eq!(
            simcity_time_callback_adapter_target(&foreign_tail, 0x00A4_19A0),
            None
        );

        // A negative rel32 that wraps below zero must decode to the wrapped x86 target rather than
        // `None`; the ownership check then rejects it (fail-closed, never treated as "not armed").
        let mut wrapped = SIMCITY_TIME_CALLBACK_ORIG;
        wrapped[..10]
            .copy_from_slice(&[0xE9, 0x00, 0x00, 0x00, 0x80, 0x90, 0x90, 0x90, 0x90, 0x90]);
        assert!(verify_simcity_time_callback(&wrapped));
        assert_eq!(
            simcity_time_callback_adapter_target(&wrapped, 0x00A4_19A0),
            Some(0x80A4_19A5)
        );

        let mut foreign_head = SIMCITY_TIME_CALLBACK_ORIG;
        foreign_head[0] = 0xCC;
        assert!(!verify_simcity_time_callback(&foreign_head));
    }

    #[test]
    fn resolve_retail_fails_closed_on_mismatches() {
        let rebased = relocate_current_time(0x5A30_0000);
        let ok = ResolvedClockSeams::resolve_retail(
            RETAIL_SIMCITY_EXE_SHA256,
            RETAIL_SIMCITY_IMAGE_BASE,
            &SIMCITY_TIME_CALLBACK_ORIG,
            RETAIL_EAWEBKIT_DLL_SHA256,
            0x5A30_0000,
            TEST_EAWEBKIT_IMAGE_SIZE,
            &rebased,
        )
        .expect("retail resolution should succeed");
        assert_eq!(ok.simcity_callback_va, 0x00A4_19A0);
        assert_eq!(
            ok.eawebkit_callback_slot_va,
            0x5A30_0000 + EAWEBKIT_TIME_CALLBACK_SLOT_RVA
        );
        assert_eq!(
            ok.eawebkit_last_time_va,
            0x5A30_0000 + EAWEBKIT_LAST_TIME_RVA
        );

        // The same resolution must succeed while the loader's free-entry adapter is armed.
        let mut adapter = SIMCITY_TIME_CALLBACK_ORIG;
        adapter[..10]
            .copy_from_slice(&[0xE9, 0x4B, 0xF5, 0x43, 0x6A, 0x90, 0x90, 0x90, 0x90, 0x90]);
        let adapted = ResolvedClockSeams::resolve_retail(
            RETAIL_SIMCITY_EXE_SHA256,
            RETAIL_SIMCITY_IMAGE_BASE,
            &adapter,
            RETAIL_EAWEBKIT_DLL_SHA256,
            0x5A30_0000,
            TEST_EAWEBKIT_IMAGE_SIZE,
            &rebased,
        )
        .expect("retail resolution should accept the loader adapter site");
        assert_eq!(adapted.simcity_callback_va, 0x00A4_19A0);

        assert!(
            ResolvedClockSeams::resolve_retail(
                "0000",
                RETAIL_SIMCITY_IMAGE_BASE,
                &SIMCITY_TIME_CALLBACK_ORIG,
                RETAIL_EAWEBKIT_DLL_SHA256,
                0x5A30_0000,
                TEST_EAWEBKIT_IMAGE_SIZE,
                &rebased,
            )
            .is_err()
        );
        assert!(
            ResolvedClockSeams::resolve_retail(
                RETAIL_SIMCITY_EXE_SHA256,
                0x0050_0000,
                &SIMCITY_TIME_CALLBACK_ORIG,
                RETAIL_EAWEBKIT_DLL_SHA256,
                0x5A30_0000,
                TEST_EAWEBKIT_IMAGE_SIZE,
                &rebased,
            )
            .is_err()
        );
        assert!(
            ResolvedClockSeams::resolve_retail(
                RETAIL_SIMCITY_EXE_SHA256,
                RETAIL_SIMCITY_IMAGE_BASE,
                &SIMCITY_TIME_CALLBACK_ORIG,
                "bad_sha",
                0x5A30_0000,
                TEST_EAWEBKIT_IMAGE_SIZE,
                &rebased,
            )
            .is_err()
        );
        assert!(
            ResolvedClockSeams::resolve_retail(
                RETAIL_SIMCITY_EXE_SHA256,
                RETAIL_SIMCITY_IMAGE_BASE,
                &SIMCITY_TIME_CALLBACK_ORIG,
                RETAIL_EAWEBKIT_DLL_SHA256,
                0x5A30_0004,
                TEST_EAWEBKIT_IMAGE_SIZE,
                &relocate_current_time(0x5A30_0004),
            )
            .is_err()
        );
    }
}
