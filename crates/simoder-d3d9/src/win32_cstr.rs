//! Pure C-string termination for bounded process reads.
//!
//! Lives in its own module because `win32_hook_util` is compiled only for the shipped binary
//! (`cfg(all(windows, not(test)))`); the truncation rule needs to be unit-testable on the test target.

/// Truncate `buf` at the first NUL, keeping at most `read_len` valid bytes.
///
/// Returns `false` when a completely read buffer has no terminator, which means the string is not safely
/// bounded by `read_len` and the caller must reject it. A partially read buffer without a terminator is
/// accepted: `ReadProcessMemory` stops at the first unmapped page, so the bytes before the failure are
/// still the string the caller asked for.
pub(crate) fn terminate_cstr(buf: &mut Vec<u8>, read_len: usize, complete: bool) -> bool {
    buf.truncate(read_len.min(buf.len()));
    if let Some(nul) = buf.iter().position(|byte| *byte == 0) {
        buf.truncate(nul);
        return true;
    }
    !complete
}

#[cfg(test)]
mod tests {
    use super::terminate_cstr;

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
}
