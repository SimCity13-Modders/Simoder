#![forbid(unsafe_code)]

//! Read the `environment` group out of a region state resource.
//!
//! A region state resource is a gzip stream whose decompressed prefix is a 16-byte header and whose
//! tail carries the group identity: the header's first big-endian word is the state version, its
//! fourth word is an addon count, and the last four bytes after `addon_count * 8` addon words are
//! the region's `environment` group.
//!
//! Only that identity is read here, and only from a bounded prefix, so resolving a city environment
//! never decompresses a whole region.

use std::io::Read;

use thiserror::Error;

/// Region state versions whose header layout this reader understands.
pub const SUPPORTED_STATE_VERSIONS: [u32; 3] = [17, 18, 20];

/// Largest addon count accepted while reading the state tail.
pub const MAX_STATE_ADDONS: u32 = 256;

/// Why a region state resource could not yield an `environment` group.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RegionStateError {
    /// The resource is not a readable gzip stream.
    #[error("region state is not a readable gzip stream: {0}")]
    NotGzip(String),
    /// The stream ended inside the 16-byte header.
    #[error("region state header is truncated")]
    TruncatedHeader,
    /// The header names a version this reader does not understand.
    #[error("unsupported region state version {0}; supported: 17, 18, 20")]
    UnsupportedVersion(u32),
    /// The header names more addons than the reader will accept.
    #[error("region state declares {0} addons, above the {MAX_STATE_ADDONS} limit")]
    TooManyAddons(u32),
    /// The stream ended before the `environment` word.
    #[error("region state tail is truncated")]
    TruncatedTail,
}

/// Read one big-endian `u32` at `offset`, or `None` when fewer than four bytes remain.
pub(crate) fn read_be_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let word = bytes.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_be_bytes([word[0], word[1], word[2], word[3]]))
}

/// Decompressed byte offset of the `environment` word in an EcoGame state header.
///
/// `state` may be the complete state or only its first 16 bytes: the offset follows from the
/// version word and the addon count alone. Validation stops at the header, so a caller holding
/// just a prefix can still use the offset.
///
/// # Errors
///
/// Returns [`RegionStateError::TruncatedHeader`] when `state` is shorter than the 16-byte header,
/// [`RegionStateError::UnsupportedVersion`] for a version outside [`SUPPORTED_STATE_VERSIONS`],
/// and [`RegionStateError::TooManyAddons`] above [`MAX_STATE_ADDONS`].
pub(crate) fn environment_word_offset(state: &[u8]) -> Result<usize, RegionStateError> {
    if state.len() < 16 {
        return Err(RegionStateError::TruncatedHeader);
    }
    let Some(version) = read_be_u32(state, 0) else {
        return Err(RegionStateError::TruncatedHeader);
    };
    if !SUPPORTED_STATE_VERSIONS.contains(&version) {
        return Err(RegionStateError::UnsupportedVersion(version));
    }
    let Some(addons) = read_be_u32(state, 12) else {
        return Err(RegionStateError::TruncatedHeader);
    };
    if addons > MAX_STATE_ADDONS {
        return Err(RegionStateError::TooManyAddons(addons));
    }
    Ok(16 + addons as usize * 8)
}

/// Read the `environment` group from a packed region state resource.
///
/// # Errors
///
/// Returns [`RegionStateError`] when the resource is not gzip, the header is truncated or names an
/// unsupported version, the addon count exceeds [`MAX_STATE_ADDONS`], or the tail ends early.
pub fn environment_from_state_bytes(raw: &[u8]) -> Result<u32, RegionStateError> {
    let mut decoder = flate2::read::GzDecoder::new(raw);
    let mut header = [0_u8; 16];
    decoder
        .read_exact(&mut header)
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::UnexpectedEof => RegionStateError::TruncatedHeader,
            _ => RegionStateError::NotGzip(error.to_string()),
        })?;
    let offset = environment_word_offset(&header)?;
    let tail_len = offset - header.len() + 4;
    let mut tail = vec![0_u8; tail_len];
    decoder
        .read_exact(&mut tail)
        .map_err(|_| RegionStateError::TruncatedTail)?;
    read_be_u32(&tail, tail_len - 4).ok_or(RegionStateError::TruncatedTail)
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    fn packed(version: u32, addons: u32, environment: u32, extra_words: usize) -> Vec<u8> {
        let mut payload = Vec::new();
        payload.extend_from_slice(&version.to_be_bytes());
        payload.extend_from_slice(&0_u32.to_be_bytes());
        payload.extend_from_slice(&0_u32.to_be_bytes());
        payload.extend_from_slice(&addons.to_be_bytes());
        for _ in 0..(addons as usize * 2 + extra_words) {
            payload.extend_from_slice(&0xABCD_u32.to_be_bytes());
        }
        payload.extend_from_slice(&environment.to_be_bytes());
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(&payload).expect("write payload");
        encoder.finish().expect("finish gzip")
    }

    #[test]
    fn reads_the_environment_word_after_the_addon_tail() {
        assert_eq!(
            environment_from_state_bytes(&packed(17, 0, 0x81CE_D36F, 0)),
            Ok(0x81CE_D36F)
        );
        assert_eq!(
            environment_from_state_bytes(&packed(18, 3, 0xC2A9_C48F, 0)),
            Ok(0xC2A9_C48F)
        );
        assert_eq!(
            environment_from_state_bytes(&packed(20, 0, 0xB12D_E348, 0)),
            Ok(0xB12D_E348)
        );
    }

    #[test]
    fn an_unsupported_version_is_refused() {
        assert_eq!(
            environment_from_state_bytes(&packed(19, 0, 1, 0)),
            Err(RegionStateError::UnsupportedVersion(19))
        );
    }

    #[test]
    fn an_absurd_addon_count_is_refused_before_reading() {
        assert_eq!(
            environment_from_state_bytes(&packed(17, MAX_STATE_ADDONS + 1, 1, 0)),
            Err(RegionStateError::TooManyAddons(MAX_STATE_ADDONS + 1))
        );
    }

    #[test]
    fn truncated_or_foreign_bytes_are_refused() {
        assert!(matches!(
            environment_from_state_bytes(b"not gzip at all"),
            Err(RegionStateError::NotGzip(_)) | Err(RegionStateError::TruncatedHeader)
        ));

        // A header that promises addon words but a payload that ends before the environment word.
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut payload = 17_u32.to_be_bytes().to_vec();
        payload.extend_from_slice(&[0_u8; 8]);
        payload.extend_from_slice(&2_u32.to_be_bytes());
        encoder.write_all(&payload).expect("write payload");
        let truncated = encoder.finish().expect("finish gzip");
        assert_eq!(
            environment_from_state_bytes(&truncated),
            Err(RegionStateError::TruncatedTail)
        );
    }
}
