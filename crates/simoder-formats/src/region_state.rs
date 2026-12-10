#![forbid(unsafe_code)]

//! Read the `environment` group out of a region state resource (`MiamiCenter/Simoder#52`).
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
    let version = u32::from_be_bytes([header[0], header[1], header[2], header[3]]);
    if !SUPPORTED_STATE_VERSIONS.contains(&version) {
        return Err(RegionStateError::UnsupportedVersion(version));
    }
    let addons = u32::from_be_bytes([header[12], header[13], header[14], header[15]]);
    if addons > MAX_STATE_ADDONS {
        return Err(RegionStateError::TooManyAddons(addons));
    }
    let tail_len = addons as usize * 8 + 4;
    let mut tail = vec![0_u8; tail_len];
    decoder
        .read_exact(&mut tail)
        .map_err(|_| RegionStateError::TruncatedTail)?;
    let end = tail_len - 4;
    Ok(u32::from_be_bytes([
        tail[end],
        tail[end + 1],
        tail[end + 2],
        tail[end + 3],
    ]))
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
        assert_eq!(environment_from_state_bytes(&packed(17, 0, 0x81CE_D36F, 0)), Ok(0x81CE_D36F));
        assert_eq!(environment_from_state_bytes(&packed(18, 3, 0xC2A9_C48F, 0)), Ok(0xC2A9_C48F));
        assert_eq!(environment_from_state_bytes(&packed(20, 0, 0xB12D_E348, 0)), Ok(0xB12D_E348));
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
