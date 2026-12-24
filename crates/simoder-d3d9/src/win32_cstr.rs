//! Win32 string-boundary helpers: C-string termination for bounded process reads and NUL-terminated
//! UTF-16 encoding for `*W` API calls.
//!
//! Lives in its own module because `win32_hook_util` and `win32_loader` are compiled only for the
//! shipped binary (`cfg(all(windows, not(test)))`); both string rules need to be unit-testable on
//! the test target and shared with test-compiled modules such as `net` and `typescript_worker`.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt as _;

/// Error returned by [`to_wide_null`] when the input cannot be encoded as a Win32 wide string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum WideStringError {
    /// The input contains an embedded NUL, which Windows APIs would silently treat as the end.
    #[error(
        "string contains an interior NUL and cannot be passed as a NUL-terminated UTF-16 string"
    )]
    InteriorNul,
}

impl From<WideStringError> for String {
    fn from(error: WideStringError) -> Self {
        error.to_string()
    }
}

/// Encode `text` as a NUL-terminated UTF-16 buffer for Win32 `*W` APIs, rejecting interior NULs.
///
/// This is the single wide-string conversion owner for the crate. Interior NULs (including a
/// trailing NUL before the appended terminator) are refused instead of being passed through,
/// because a Win32 call would silently see a truncated string.
pub(crate) fn to_wide_null(text: impl AsRef<OsStr>) -> Result<Vec<u16>, WideStringError> {
    let os: &OsStr = text.as_ref();
    let mut wide: Vec<u16> = os.encode_wide().collect();
    if wide.contains(&0) {
        return Err(WideStringError::InteriorNul);
    }
    wide.push(0);
    Ok(wide)
}

/// Truncate `buf` at the first NUL, keeping at most `read_len` valid bytes.
///
/// Returns `false` when a completely read buffer has no terminator, which means the string is not safely
/// bounded by `read_len` and the caller must reject it. A partially read buffer without a terminator is
/// accepted: `ReadProcessMemory` stops at the first unmapped page, so the bytes before the failure are
/// still the string the caller asked for.
pub(crate) fn terminate_cstr(buf: &mut Vec<u8>, read_len: usize, complete: bool) -> bool {
    let Some(len) = terminated_len(buf, read_len, complete) else {
        return false;
    };
    buf.truncate(len);
    true
}

/// Resolve the valid byte length of a bounded remote C-string read without allocating.
///
/// `buf` holds the bytes written by `ReadProcessMemory` up to `read_len` (clamped to `buf.len()`),
/// and `complete` is true when the whole requested window was read. Returns the byte count before
/// the first NUL, or `read_len` when a partial read ended at a page boundary without a terminator;
/// a complete window without a NUL is rejected as unbounded.
pub(crate) fn terminated_len(buf: &[u8], read_len: usize, complete: bool) -> Option<usize> {
    let written = read_len.min(buf.len());
    if written == 0 {
        return None;
    }
    if let Some(nul) = buf[..written].iter().position(|byte| *byte == 0) {
        return Some(nul);
    }
    (!complete).then_some(written)
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

    use super::{WideStringError, terminate_cstr, terminated_len, to_wide_null};

    #[test]
    fn wide_null_appends_one_terminator_and_preserves_unicode() {
        let expected: Vec<u16> = "CONOUT$\0".encode_utf16().collect();
        assert_eq!(
            to_wide_null("CONOUT$").expect("valid wide string"),
            expected
        );
        let unicode = to_wide_null("Zażółć").expect("valid wide string");
        assert_eq!(unicode.last(), Some(&0));
        assert_eq!(
            &unicode[..unicode.len() - 1],
            "Zażółć".encode_utf16().collect::<Vec<_>>()
        );
    }

    #[test]
    fn wide_null_rejects_interior_nul_in_str_and_os_str() {
        assert_eq!(to_wide_null("a\0b"), Err(WideStringError::InteriorNul));
        assert_eq!(
            to_wide_null(OsStr::new("a\0b")),
            Err(WideStringError::InteriorNul)
        );
        // A trailing NUL would also terminate the string before the appended terminator.
        assert_eq!(to_wide_null("open\0"), Err(WideStringError::InteriorNul));
    }

    #[test]
    fn terminates_at_the_first_nul() {
        let mut buf = b"kernel32.dll\0junk".to_vec();
        let len = buf.len();
        assert!(terminate_cstr(&mut buf, len, true));
        assert_eq!(buf, b"kernel32.dll");
    }

    #[test]
    fn rejects_a_complete_buffer_without_terminator() {
        let mut buf = b"unterminated".to_vec();
        let len = buf.len();
        assert!(!terminate_cstr(&mut buf, len, true));
    }

    #[test]
    fn accepts_a_partial_read_because_the_page_ended_mid_string() {
        let mut buf = b"partial\0".to_vec();
        let len = buf.len();
        assert!(terminate_cstr(&mut buf, len, false));
        assert_eq!(buf, b"partial");
    }

    #[test]
    fn ignores_bytes_past_the_read_length() {
        // Five validated bytes, the last of which is the terminator; `stale` is not part of the read.
        let mut buf = b"name\0stale".to_vec();
        assert!(terminate_cstr(&mut buf, 5, true));
        assert_eq!(buf, b"name");
    }

    #[test]
    fn terminated_len_matches_the_vec_helper_without_mutating() {
        let buf = *b"name\0stale";
        assert_eq!(terminated_len(&buf, 5, true), Some(4));
        assert_eq!(terminated_len(&buf, 0, true), None);
        assert_eq!(terminated_len(b"partial", 7, false), Some(7));
        assert_eq!(terminated_len(b"unbounded", 9, true), None);
        // The slice form never mutates the caller's buffer.
        assert_eq!(&buf[..], b"name\0stale");
    }
}
