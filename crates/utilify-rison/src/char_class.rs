//! Character classes. Every syntax character is ASCII, so the decoder can
//! classify UTF-8 bytes: any byte >= 0x80 belongs to a non-ASCII character,
//! which is an idchar.

/// Spec idchar: ASCII alphanumerics, `-_./~`, any non-ASCII character.
pub(crate) const fn is_idchar(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/' | b'~') || b >= 0x80
}

/// Spec idstart: an idchar other than `-` and the digits.
pub(crate) const fn is_idstart(b: u8) -> bool {
    is_idchar(b) && !matches!(b, b'-' | b'0'..=b'9')
}

/// Whether `s` is a Rison *id* (grammar: `id = idstart idchar*`), so that
/// the encoder writes it without quotes.
///
/// *idchar* is an ASCII letter or digit, one of `-_./~`, or any non-ASCII
/// character; *idstart* is an idchar other than `-` or a digit.
///
/// ```
/// use utilify_rison::is_id;
///
/// assert!(is_id("/common/document"));
/// assert!(is_id("é"));
/// assert!(!is_id("0a"));
/// assert!(!is_id("a b"));
/// assert!(!is_id(""));
/// ```
#[must_use]
pub const fn is_id(s: &str) -> bool {
    let b = s.as_bytes();
    if b.is_empty() || !is_idstart(b[0]) {
        return false;
    }
    let mut i = 1;
    while i < b.len() {
        if !is_idchar(b[i]) {
            return false;
        }
        i += 1;
    }
    true
}
