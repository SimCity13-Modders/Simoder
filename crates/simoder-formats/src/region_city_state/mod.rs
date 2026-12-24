#![forbid(unsafe_code)]

//! Read (and resize) the frame of an EcoGame state: a city save or a region site state.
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
//!
//! [`resize_state_maps`] is the write side of the same frame: it rewrites only the serialized
//! EcoMap records to a requested square side while preserving every other state byte, which is how
//! a mounted custom region's retail `128 x 128` bootstrap becomes the profile-side state the
//! engine's per-map cell-count check accepts. The transform and its
//! provenance live in [`resize_state_maps`].

use thiserror::Error;

use crate::region_state::{RegionStateError, environment_word_offset, read_be_u32};

mod resize;

pub use resize::{
    MAX_RESIZED_STATE_BYTES, MAX_STATE_MAP_COUNT, resize_state_maps, state_map_sides,
};

/// The three words that follow a city save's environment group: the skill count (`1`) and the
/// single 8-byte skill record.
const ENVIRONMENT_ANCHOR: [u32; 3] = [1, 0xFD8D_1022, 0x0F57_16BC];

/// Largest `v17`/`v18` post-header extension record count accepted while locating the map table.
pub(super) const MAX_EXTENSION_RECORDS: u32 = 4096;

/// Largest supported first-EcoMap cell count (`2048 x 2048`).
pub(super) const MAX_FIRST_MAP_CELLS: u32 = 4_194_304;

/// Smallest square EcoMap side accepted as a map layout (`64 x 64`).
pub(super) const MIN_FIRST_MAP_SIDE: u32 = 64;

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
    /// The buffer ends inside the map table or names an unreasonable extension/map count.
    #[error("city state map table is truncated or invalid at byte {offset}")]
    TruncatedMapTable {
        /// Byte offset at which the map-table walk stopped.
        offset: usize,
    },
    /// The state's map sub-version is not one of `3..=4`.
    #[error("city state map sub-version {version} is unsupported")]
    UnsupportedMapVersion {
        /// Observed map sub-version.
        version: u32,
    },
    /// The first EcoMap's serialized cell count is not a supported power-of-two square.
    #[error("city state first map cell count {count} is not a supported square map side")]
    InvalidMapCellCount {
        /// Observed serialized cell count of the first map.
        count: u32,
    },
    /// The buffer ends before a record the state header declares.
    #[error("state ends before the record at byte {offset}")]
    TruncatedState {
        /// Byte offset at which the walk ran out of bytes.
        offset: usize,
    },
    /// The state names a count or sub-version outside the bounds this module understands.
    #[error("state table at byte {offset} is outside the supported bounds")]
    InvalidStateTable {
        /// Byte offset of the rejected count or version word.
        offset: usize,
    },
    /// A map's serialized checksum disagrees with the sum of its values.
    #[error("state map {map:08X} checksum does not match the sum of its values")]
    MapSumMismatch {
        /// Map property id whose checksum disagreed.
        map: u32,
    },
    /// A resized map checksum does not fit the state's serialized checksum width.
    #[error("state map {map:08X} checksum {sum} does not fit the serialized width")]
    MapSumOverflow {
        /// Map property id whose resized checksum overflowed.
        map: u32,
        /// Computed checksum.
        sum: i64,
    },
    /// The serialized unit-table version is not the one this module understands.
    #[error("state unit table version {version} is unsupported")]
    UnsupportedUnitTable {
        /// Observed unit-table version.
        version: u32,
    },
    /// The serialized path-set version is not the one this module understands.
    #[error("state path-set version {version} is unsupported")]
    UnsupportedPathSet {
        /// Observed path-set version.
        version: u32,
    },
    /// The requested resize target is not a supported square map side.
    #[error("target map side {side} is not a supported square EcoMap side")]
    UnsupportedTargetMapSide {
        /// Requested target side.
        side: u32,
    },
    /// The state, or its resized form, exceeds the decompressed state size bound.
    #[error("state is {bytes} bytes, above the {limit} byte limit")]
    StateTooLarge {
        /// Observed or predicted state size.
        bytes: usize,
        /// Applied bound.
        limit: usize,
    },
    /// The resize could not prove its own output structurally valid.
    #[error("resized state failed its structural re-validation")]
    ResizeVerification,
}

/// Environment group and first serialized EcoMap side of a decompressed state blob.
///
/// Both a city save and a region site `0` state share the same framing. The engine reads the map
/// table of a freshly created custom region from the region package's vanilla `128 x 128`
/// bootstrap while saved region states carry the active profile's `eco_side` maps; identifying
/// which layout a state file uses is what lets the loader choose the matching instance dimensions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CityStateLayout {
    /// The state's `environment` group.
    pub environment: u32,
    /// Side length of the first serialized EcoMap, or `None` when the state stores no maps.
    pub first_map_side: Option<u32>,
}

/// Read the anchored `environment` word and its byte offset.
pub(super) fn anchored_environment(bytes: &[u8]) -> Result<(u32, usize), CityStateError> {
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
    Ok((environment, offset))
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
    anchored_environment(bytes).map(|(environment, _)| environment)
}

/// Read the `environment` group and the first serialized EcoMap side from decompressed state bytes.
///
/// The framing and anchor are the same ones [`environment_from_city_state`] validates; this
/// function continues to the map table to report whether the state was serialized with the
/// retail region bootstrap (`128 x 128`) or with a custom profile's `eco_side` maps. Only the
/// first map's cell count is read: every map of one state shares that side, and the map table is
/// bounded by `MAX_FIRST_MAP_CELLS` and `MAX_EXTENSION_RECORDS`, so a multi-megabyte state is
/// never scanned.
///
/// # Errors
///
/// Returns [`CityStateError`] when the environment framing fails, the map table is truncated or
/// has an invalid extension/map count, the map sub-version is unsupported, or the first map's
/// cell count is not a power-of-two square map side in range.
pub fn city_state_layout(bytes: &[u8]) -> Result<CityStateLayout, CityStateError> {
    let (environment, offset) = anchored_environment(bytes)?;
    let Some(version) = read_be_u32(bytes, 0) else {
        return Err(CityStateError::TruncatedMapTable { offset: 0 });
    };
    let truncated = |cursor: usize| CityStateError::TruncatedMapTable { offset: cursor };
    // Ticks and next-UID follow the environment anchor.
    let mut cursor = offset + 16 + 8;
    if bytes.len() < cursor {
        return Err(truncated(offset + 16));
    }
    if version <= 18 {
        let Some(extension_records) = read_be_u32(bytes, cursor) else {
            return Err(truncated(cursor));
        };
        if extension_records > MAX_EXTENSION_RECORDS {
            return Err(truncated(cursor));
        }
        let skip = 4usize
            .checked_add(extension_records as usize * 8)
            .ok_or_else(|| truncated(cursor))?;
        cursor = cursor.checked_add(skip).ok_or_else(|| truncated(cursor))?;
        if bytes.len() < cursor {
            return Err(truncated(offset + 16));
        }
    }
    let Some(map_count) = read_be_u32(bytes, cursor) else {
        return Err(truncated(cursor));
    };
    let Some(map_version) = read_be_u32(bytes, cursor + 4) else {
        return Err(truncated(cursor + 4));
    };
    if !matches!(map_version, 3 | 4) {
        return Err(CityStateError::UnsupportedMapVersion {
            version: map_version,
        });
    }
    if map_count == 0 {
        return Ok(CityStateLayout {
            environment,
            first_map_side: None,
        });
    }
    // First map record: map id, then its serialized cell count.
    let count_offset = cursor + 12;
    let Some(cells) = read_be_u32(bytes, count_offset) else {
        return Err(truncated(count_offset));
    };
    if cells == 0 || cells > MAX_FIRST_MAP_CELLS {
        return Err(CityStateError::InvalidMapCellCount { count: cells });
    }
    let side = (cells as f64).sqrt().round() as u32;
    if side < MIN_FIRST_MAP_SIDE || !side.is_power_of_two() || side * side != cells {
        return Err(CityStateError::InvalidMapCellCount { count: cells });
    }
    Ok(CityStateLayout {
        environment,
        first_map_side: Some(side),
    })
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
        push_word(
            &mut bytes,
            if version >= 20 {
                SCRIPTS_V20
            } else {
                SCRIPTS_V17
            },
        );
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

    /// Build a decompressed state with a map table whose records carry only `(id, cells)`; the
    /// layout reader never needs the cell payload, while the ignored real-save cross-check below
    /// exercises full payloads.
    fn city_state_with_maps(
        version: u32,
        addons: u32,
        environment: u32,
        map_version: u32,
        maps: &[(u32, u32)],
    ) -> Vec<u8> {
        let mut bytes = city_state(version, addons, environment, 0);
        // Drop the helper's trailing placeholder: it is the `v17`/`v18` empty extension for
        // older states and the `v20` empty map-count slot for newer ones.
        bytes.truncate(bytes.len() - 4);
        if version <= 18 {
            push_word(&mut bytes, 0);
        }
        push_word(&mut bytes, maps.len() as u32);
        push_word(&mut bytes, map_version);
        for &(id, cells) in maps {
            push_word(&mut bytes, id);
            push_word(&mut bytes, cells);
        }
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
            Err(CityStateError::Framing(
                RegionStateError::UnsupportedVersion(19)
            ))
        );
        assert_eq!(
            environment_from_city_state(&city_state(20, 257, 1, 0)),
            Err(CityStateError::Framing(RegionStateError::TooManyAddons(
                257
            )))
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

    #[test]
    fn layout_reads_the_first_map_side_for_fresh_and_saved_states() {
        // Fresh `v17` custom city/region bootstrap: 128x128 region maps or 512x512 city maps.
        let fresh_region = city_state_with_maps(17, 0, 0x6BEC_5DFF, 4, &[(0xD779_C976, 128 * 128)]);
        assert_eq!(
            city_state_layout(&fresh_region),
            Ok(CityStateLayout {
                environment: 0x6BEC_5DFF,
                first_map_side: Some(128),
            })
        );
        // Saved `v20` state: profile-side maps with 18 addon records before the environment.
        let saved_region =
            city_state_with_maps(20, 18, 0x6BEC_5DFF, 4, &[(0xD779_C976, 512 * 512)]);
        assert_eq!(
            city_state_layout(&saved_region),
            Ok(CityStateLayout {
                environment: 0x6BEC_5DFF,
                first_map_side: Some(512),
            })
        );
        // Map sub-version 3 carries 32-bit sums and is still a legal layout.
        let v18 = city_state_with_maps(18, 2, 0x81CE_D36F, 3, &[(0x1234_5678, 256 * 256)]);
        assert_eq!(
            city_state_layout(&v18),
            Ok(CityStateLayout {
                environment: 0x81CE_D36F,
                first_map_side: Some(256),
            })
        );
        let no_maps = city_state_with_maps(20, 0, 0xE018_3D94, 4, &[]);
        assert_eq!(
            city_state_layout(&no_maps),
            Ok(CityStateLayout {
                environment: 0xE018_3D94,
                first_map_side: None,
            })
        );
    }

    #[test]
    fn layout_rejects_an_unsupported_or_truncated_map_table() {
        let unsupported = city_state_with_maps(20, 0, 0xE018_3D94, 5, &[(1, 128 * 128)]);
        assert_eq!(
            city_state_layout(&unsupported),
            Err(CityStateError::UnsupportedMapVersion { version: 5 })
        );
        let non_square = city_state_with_maps(20, 0, 0xE018_3D94, 4, &[(1, 100)]);
        assert_eq!(
            city_state_layout(&non_square),
            Err(CityStateError::InvalidMapCellCount { count: 100 })
        );
        let too_large = city_state_with_maps(20, 0, 0xE018_3D94, 4, &[(1, 2048 * 2048 * 2)]);
        assert_eq!(
            city_state_layout(&too_large),
            Err(CityStateError::InvalidMapCellCount {
                count: 2048 * 2048 * 2
            })
        );
        let full = city_state_with_maps(20, 0, 0xE018_3D94, 4, &[(1, 128 * 128)]);
        assert!(matches!(
            city_state_layout(&full[..full.len() - 6]),
            Err(CityStateError::TruncatedMapTable { .. })
        ));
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
            if let Ok(state) = sc_properties::region_state::read_state(&decoded) {
                let expected_side = state.maps.first().map(|map| map.size as u32);
                match city_state_layout(&decoded) {
                    Ok(layout)
                        if layout.environment == state.environment
                            && layout.first_map_side == expected_side => {}
                    Ok(layout) => failures.push(format!(
                        "{}: layout returned env={:08X} side={:?}, full reader env={:08X} side={:?}",
                        path.display(),
                        layout.environment,
                        layout.first_map_side,
                        state.environment,
                        expected_side
                    )),
                    Err(error) => {
                        failures.push(format!("{}: layout reader: {error}", path.display()));
                    }
                }
                let expected_sides = state
                    .maps
                    .iter()
                    .map(|map| map.size as u32)
                    .collect::<Vec<_>>();
                match state_map_sides(&decoded) {
                    Ok(sides) if sides == expected_sides => {}
                    Ok(sides) => failures.push(format!(
                        "{}: state_map_sides {sides:?}, full reader {expected_sides:?}",
                        path.display()
                    )),
                    Err(error) => failures.push(format!(
                        "{}: state_map_sides walker: {error}",
                        path.display()
                    )),
                }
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
