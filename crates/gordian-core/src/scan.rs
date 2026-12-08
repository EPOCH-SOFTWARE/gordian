//! Byte-level scanning primitives shared by the indexer and the lazy reader.
//!
//! Everything here works on raw bytes and never allocates. Functions that
//! read *already validated* input (the lazy reader) still use checked access
//! so that a file modified on disk after indexing degrades into "garbage
//! shown" rather than a panic.

/// JSON insignificant whitespace (RFC 8259 §2).
#[inline(always)]
pub fn is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\n' | b'\r' | b'\t')
}

/// Return the index of the first non-whitespace byte at or after `i`.
///
/// Pretty-printed files are dominated by indentation, so runs of eight
/// spaces are skipped with one comparison before falling back to bytes.
#[inline]
pub fn skip_ws(buf: &[u8], mut i: usize) -> usize {
    const EIGHT_SPACES: u64 = u64::from_ne_bytes(*b"        ");
    while i + 8 <= buf.len() {
        let word = u64::from_ne_bytes(buf[i..i + 8].try_into().expect("slice of 8"));
        if word != EIGHT_SPACES {
            break;
        }
        i += 8;
    }
    while i < buf.len() && is_ws(buf[i]) {
        i += 1;
    }
    i
}

/// Given `i` pointing at an opening quote, return the index one past the
/// closing quote, or `None` if the string is unterminated.
///
/// `memchr2` jumps straight to the next quote or backslash, so long string
/// payloads (base64 blobs, embedded documents) cost almost nothing.
#[inline]
pub fn string_end(buf: &[u8], i: usize) -> Option<usize> {
    let mut j = i + 1;
    loop {
        let rel = memchr::memchr2(b'"', b'\\', buf.get(j..)?)?;
        j += rel;
        if buf[j] == b'\\' {
            // The escaped byte can never terminate the string, whatever it is.
            j += 2;
        } else {
            return Some(j + 1);
        }
    }
}

/// Return the index one past a number or literal (`true`, `false`, `null`)
/// starting at `i`. Validation happens separately; this only finds the end.
#[inline]
pub fn scalar_end(buf: &[u8], i: usize) -> usize {
    let mut j = i;
    while j < buf.len()
        && matches!(buf[j], b'0'..=b'9' | b'a'..=b'z' | b'A'..=b'Z' | b'+' | b'-' | b'.')
    {
        j += 1;
    }
    j
}

/// Given `i` pointing at `{` or `[`, return the index one past the matching
/// close bracket. Linear in the container's size, so it is only used for
/// containers the index deliberately left out because they are small.
pub fn container_end(buf: &[u8], i: usize) -> Option<usize> {
    let mut depth: u32 = 0;
    let mut j = i;
    while j < buf.len() {
        match buf[j] {
            b'"' => {
                j = string_end(buf, j)?;
                continue;
            }
            b'{' | b'[' => depth += 1,
            b'}' | b']' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(j + 1);
                }
            }
            _ => {}
        }
        j += 1;
    }
    None
}

/// Strict check of the JSON number grammar:
/// `-? (0 | [1-9][0-9]*) (\.[0-9]+)? ([eE][+-]?[0-9]+)?`
pub fn is_valid_number(s: &[u8]) -> bool {
    let mut i = 0;
    let n = s.len();
    if i < n && s[i] == b'-' {
        i += 1;
    }
    match s.get(i) {
        Some(b'0') => i += 1,
        Some(b'1'..=b'9') => {
            while i < n && s[i].is_ascii_digit() {
                i += 1;
            }
        }
        _ => return false,
    }
    if i < n && s[i] == b'.' {
        i += 1;
        let digits = i;
        while i < n && s[i].is_ascii_digit() {
            i += 1;
        }
        if i == digits {
            return false;
        }
    }
    if i < n && (s[i] == b'e' || s[i] == b'E') {
        i += 1;
        if i < n && (s[i] == b'+' || s[i] == b'-') {
            i += 1;
        }
        let digits = i;
        while i < n && s[i].is_ascii_digit() {
            i += 1;
        }
        if i == digits {
            return false;
        }
    }
    i == n
}

/// 1-based line and column (in bytes) of `offset`, for error messages.
/// Counting newlines is a single SIMD pass, so this is cheap even for GB files.
pub fn line_col(buf: &[u8], offset: usize) -> (u64, u64) {
    let offset = offset.min(buf.len());
    let head = &buf[..offset];
    let line = memchr::memchr_iter(b'\n', head).count() as u64 + 1;
    let line_start = memchr::memrchr(b'\n', head).map_or(0, |p| p + 1);
    (line, (offset - line_start) as u64 + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skip_ws_handles_long_indentation_and_mixed_whitespace() {
        let buf = b"                    \t\r\n  x";
        assert_eq!(skip_ws(buf, 0), buf.len() - 1);
        assert_eq!(skip_ws(b"   ", 0), 3);
        assert_eq!(skip_ws(b"", 0), 0);
    }

    #[test]
    fn string_end_respects_escapes() {
        assert_eq!(string_end(br#""abc""#, 0), Some(5));
        assert_eq!(string_end(br#""a\"b""#, 0), Some(6));
        assert_eq!(string_end(br#""a\\""#, 0), Some(5));
        assert_eq!(string_end(br#""a\\\"""#, 0), Some(7));
        assert_eq!(string_end(br#""unterminated"#, 0), None);
        assert_eq!(string_end(br#""ends in backslash\"#, 0), None);
    }

    #[test]
    fn container_end_skips_brackets_inside_strings() {
        let buf = br#"{"a":"}]","b":[1,{"c":"["}]} tail"#;
        assert_eq!(container_end(buf, 0), Some(buf.len() - 5));
        assert_eq!(container_end(b"[[]", 0), None);
    }

    #[test]
    fn number_grammar() {
        for ok in ["0", "-0", "12", "-3.5", "1e9", "1E+9", "2.5e-3", "0.0"] {
            assert!(is_valid_number(ok.as_bytes()), "{ok} should be valid");
        }
        for bad in [
            "", "-", "01", "1.", ".5", "1e", "1e+", "+1", "1.2.3", "0x10", "NaN",
        ] {
            assert!(!is_valid_number(bad.as_bytes()), "{bad} should be invalid");
        }
    }

    #[test]
    fn line_col_is_one_based() {
        let buf = b"ab\ncd\nef";
        assert_eq!(line_col(buf, 0), (1, 1));
        assert_eq!(line_col(buf, 4), (2, 2));
        assert_eq!(line_col(buf, 6), (3, 1));
    }
}
