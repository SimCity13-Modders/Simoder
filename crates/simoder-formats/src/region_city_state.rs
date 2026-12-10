#![forbid(unsafe_code)]

//! Read a city's `environment` group from the decompressed bytes of its saved state.
//!
//! A city save (`state_file_<ticks>_<epoch-ms>.egb`) is one gzip member. Decompression stays the
//! caller's job; this module reads only the fixed prefix of the decompressed EcoGame state, so a
//! multi-megabyte payload is never scanned. All words are big-endian `u32`s:
//!
//! | Offset | Content |
//! | --- | --- |
//! | `0` | state version: `17` or `20` observed, `18` accepted |
//! | `4` | game id (`0x622B9CD7` in every observed save) |
//! | `8` | scripts version: `0x1123389E` on version 20, `0x0F5716BC` on version 17 |
//! | `12` | addon count `N`: `0`, `17` or `18` observed |
//! | `16` | `N` addon records of 8 bytes each |
//! | `16 + 8 * N` | **environment group** |
//! | `+4` | skill count (`1` in every observed save) |
//! | `+8` | the single skill record: `0xFD8D1022`, `0x0F5716BC` |
//! | `+16` | saved tick counter |
//!
//! The environment word therefore sits eight bytes before `0xFD8D1022` and twelve bytes before
//! `0x0F5716BC`. Those three words (the skill count and the one skill record) are the state's
//! skill table, and they are the anchor [`environment_from_city_state`] requires: a buffer whose
//! environment word is not followed by them is rejected instead of returning a guessed group.
//!
//! Both observed versions share the same prefix framing. In particular the word at offset `12` is
//! the addon count, not the state version, so an empty city (`N = 0`) has its environment at
//! offset `16` while a populated city with `17` addons has it at `152`. This one rule covers every
//! observed save; no per-version offset table is needed.
//!
//! The header framing itself is shared with [`crate::region_state`], which reads the same words
//! from a gzip region-state resource; this module adds the city-save anchor check and its typed
//! errors rather than a second copy of the offset rule.

use thiserror::Error;

use crate::region_state::{RegionStateError, environment_word_offset, read_be_u32};

/// The three words that follow a city save's environment group: the skill count (`1`) and the
/// single 8-byte skill record.
const ENVIRONMENT_ANCHOR: [u32; 3] = [1, 0xFD8D_1022, 0x0F57_16BC];

/// Why a city save's `environment` group could not be read.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CityStateError {
    /// The shared EcoGame header framing rejected the state.
    #[error(transparent)]
    Framing(#[from] RegionStateError),
    /// The buffer ends before the environment word named by the header.
    #[error("city state ends before the environment word at byte {offset}")]
    TruncatedEnvironment {
        /// Byte offset of the missing environment word.
        offset: usize,
    },
    /// The buffer ends inside the three-word anchor that follows the environment word.
    #[error("city state ends before the environment anchor at byte {offset}")]
    TruncatedAnchor {
        /// Byte offset of the environment word.
        offset: usize,
    },
    /// The words after the environment word are not the observed skill table.
    #[error(
        "city state environment at byte {offset} is not followed by the 00000001 FD8D1022 0F5716BC anchor"
    )]
    MissingAnchor {
        /// Byte offset of the environment word.
        offset: usize,
    },
}

/// Read the `environment` group from the decompressed bytes of a city save.
///
/// The header names the addon count, and the environment word follows the addon table; the full
/// layout is in the [module documentation](self).
///
/// # Errors
///
/// Returns [`CityStateError`] when the buffer is shorter than the header or the environment word,
/// when the version or addon count is outside the supported bounds, when the buffer ends inside
/// the anchor, or when the anchor is absent. It never returns a value it could not anchor.
pub fn environment_from_city_state(bytes: &[u8]) -> Result<u32, CityStateError> {
    let offset = environment_word_offset(bytes)?;
    let Some(environment) = read_be_u32(bytes, offset) else {
        return Err(CityStateError::TruncatedEnvironment { offset });
    };
    if bytes.len() < offset + 16 {
        return Err(CityStateError::TruncatedAnchor { offset });
    }
    let anchor = [
        read_be_u32(bytes, offset + 4).ok_or(CityStateError::TruncatedAnchor { offset })?,
        read_be_u32(bytes, offset + 8).ok_or(CityStateError::TruncatedAnchor { offset })?,
        read_be_u32(bytes, offset + 12).ok_or(CityStateError::TruncatedAnchor { offset })?,
    ];
    if anchor != ENVIRONMENT_ANCHOR {
        return Err(CityStateError::MissingAnchor { offset });
    }
    Ok(environment)
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::path::{Path, PathBuf};

    use super::*;
    use crate::region_state::{environment_word_offset as framing_offset, read_be_u32 as be_word};

    const GAME_ID: u32 = 0x622B_9CD7;
    const SCRIPTS_V17: u32 = 0x0F57_16BC;
    const SCRIPTS_V20: u32 = 0x1123_389E;

    fn push_word(bytes: &mut Vec<u8>, word: u32) {
        bytes.extend_from_slice(&word.to_be_bytes());
    }

    fn city_state(version: u32, addons: u32, environment: u32, ticks: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        push_word(&mut bytes, version);
        push_word(&mut bytes, GAME_ID);
        push_word(&mut bytes, if version >= 20 { SCRIPTS_V20 } else { SCRIPTS_V17 });
        push_word(&mut bytes, addons);
        for addon in 0..addons {
            push_word(&mut bytes, 0x0100_0000 + addon);
            push_word(&mut bytes, 0x1082_77F6);
        }
        push_word(&mut bytes, environment);
        for word in ENVIRONMENT_ANCHOR {
            push_word(&mut bytes, word);
        }
        push_word(&mut bytes, ticks);
        push_word(&mut bytes, 0x2A);
        push_word(&mut bytes, 0);
        bytes
    }

    #[test]
    fn reads_the_environment_across_versions_and_addon_counts() {
        let cases = [
            (17, 0, 0x8E0D_128C, 16),
            (18, 0, 0x81CE_D36F, 16),
            (20, 0, 0xE018_3D94, 16),
            (20, 17, 0xCE04_AEA0, 152),
            (20, 18, 0xC815_6BE2, 160),
        ];
        for (version, addons, environment, expected_offset) in cases {
            let bytes = city_state(version, addons, environment, 2413);
            assert_eq!(
                environment_from_city_state(&bytes),
                Ok(environment),
                "version {version} with {addons} addons"
            );
            assert_eq!(framing_offset(&bytes), Ok(expected_offset));
            assert_eq!(be_word(&bytes, expected_offset), Some(environment));
        }
    }

    #[test]
    fn a_short_or_unsupported_header_is_a_typed_error() {
        let full = city_state(20, 0, 0xE018_3D94, 0);
        for length in [0, 4, 12, 15] {
            assert_eq!(
                environment_from_city_state(&full[..length]),
                Err(CityStateError::Framing(RegionStateError::TruncatedHeader)),
                "a {length}-byte buffer is shorter than the header"
            );
        }
        assert_eq!(
            environment_from_city_state(&city_state(19, 0, 1, 0)),
            Err(CityStateError::Framing(RegionStateError::UnsupportedVersion(19)))
        );
        assert_eq!(
            environment_from_city_state(&city_state(20, 257, 1, 0)),
            Err(CityStateError::Framing(RegionStateError::TooManyAddons(257)))
        );
    }

    #[test]
    fn a_buffer_that_ends_inside_the_environment_or_its_anchor_is_refused() {
        let full = city_state(20, 17, 0xCE04_AEA0, 0);
        let offset = 16 + 17 * 8;
        assert_eq!(
            environment_from_city_state(&full[..offset + 3]),
            Err(CityStateError::TruncatedEnvironment { offset })
        );
        assert_eq!(
            environment_from_city_state(&full[..offset + 12]),
            Err(CityStateError::TruncatedAnchor { offset })
        );
    }

    #[test]
    fn a_wrong_anchor_is_refused_instead_of_returning_a_guessed_group() {
        let mut bytes = city_state(20, 0, 0xE018_3D94, 0);
        let offset = 16;
        bytes[offset + 8..offset + 12].copy_from_slice(&0_u32.to_be_bytes());
        assert_eq!(
            environment_from_city_state(&bytes),
            Err(CityStateError::MissingAnchor { offset })
        );
    }

    /// Cross-check every real save against the full-state reader in `sc-properties`.
    ///
    /// Ignored by default because it needs a save directory; run with
    /// `SIMODER_CITY_SAVES=<path> cargo test -p simoder-formats -- --ignored every_real_city_save`.
    #[test]
    #[ignore = "needs a SimCity save root in SIMODER_CITY_SAVES"]
    fn every_real_city_save_agrees_with_the_full_state_reader() {
        let Ok(root) = std::env::var("SIMODER_CITY_SAVES") else {
            return;
        };
        let mut paths = Vec::new();
        collect_state_files(Path::new(&root), &mut paths);
        paths.sort();
        assert!(!paths.is_empty(), "no state_file_*.egb under {root}");

        let mut failures = Vec::new();
        for path in &paths {
            let raw = match std::fs::read(path) {
                Ok(raw) => raw,
                Err(error) => {
                    failures.push(format!("{}: unreadable: {error}", path.display()));
                    continue;
                }
            };
            let mut decoded = Vec::new();
            let mut decoder = flate2::read::GzDecoder::new(raw.as_slice());
            if let Err(error) = decoder.read_to_end(&mut decoded) {
                failures.push(format!("{}: gzip: {error}", path.display()));
                continue;
            }
            let environment = match environment_from_city_state(&decoded) {
                Ok(environment) => environment,
                Err(error) => {
                    failures.push(format!("{}: {error}", path.display()));
                    continue;
                }
            };
            match crate::region_state::environment_from_state_bytes(&raw) {
                Ok(prefix) if prefix == environment => {}
                Ok(prefix) => failures.push(format!(
                    "{}: prefix reader returned {prefix:08X}, city reader {environment:08X}",
                    path.display()
                )),
                Err(error) => failures.push(format!("{}: prefix reader: {error}", path.display())),
            }
            match sc_properties::region_state::read_state(&decoded) {
                Ok(state) if state.environment == environment => {}
                Ok(state) => failures.push(format!(
                    "{}: full reader returned {:08X}, city reader {environment:08X}",
                    path.display(),
                    state.environment
                )),
                Err(error) => failures.push(format!("{}: full reader: {error}", path.display())),
            }
        }
        assert!(
            failures.is_empty(),
            "{} of {} saves disagreed:\n{}",
            failures.len(),
            paths.len(),
            failures.join("\n")
        );
    }

    fn collect_state_files(dir: &Path, out: &mut Vec<PathBuf>) {
        let entries = match std::fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(error) => panic!("cannot read {}: {error}", dir.display()),
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => panic!("cannot read an entry under {}: {error}", dir.display()),
            };
            let path = entry.path();
            if path.is_dir() {
                collect_state_files(&path, out);
            } else if path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("state_file_") && name.ends_with(".egb"))
            {
                out.push(path);
            }
        }
    }
}
