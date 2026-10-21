//! Percent-encoding Rison text for a URI query component, and decoding it.

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::{self, Write};

use crate::{Error, ErrorKind};

/// Bytes kept as they are: RFC 3986 unreserved characters, `!*'()` (which
/// `encodeURIComponent` keeps too), and the Rison syntax characters `,:@$/`
/// that the specification's "Interaction with URI %-encoding" section asks
/// to keep readable. All are allowed in a query (RFC 3986 §3.4).
const fn keep(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'-' | b'_'
                | b'.'
                | b'~'
                | b'!'
                | b'*'
                | b'\''
                | b'('
                | b')'
                | b','
                | b':'
                | b'@'
                | b'$'
                | b'/'
        )
}

const HEX: &[u8; 16] = b"0123456789ABCDEF";

pub(crate) fn write_uri<W: Write + ?Sized>(w: &mut W, text: &str) -> fmt::Result {
    let bytes = text.as_bytes();
    let mut run = 0;
    for (i, &b) in bytes.iter().enumerate() {
        if keep(b) {
            continue;
        }
        // A non-empty run is ASCII, so both ends are character boundaries.
        if run < i {
            w.write_str(&text[run..i])?;
        }
        if b == b' ' {
            w.write_char('+')?;
        } else {
            w.write_char('%')?;
            w.write_char(char::from(HEX[usize::from(b >> 4)]))?;
            w.write_char(char::from(HEX[usize::from(b & 15)]))?;
        }
        run = i + 1;
    }
    if run < bytes.len() {
        w.write_str(&text[run..])?;
    }
    Ok(())
}

/// A `fmt::Write` adapter that percent-encodes everything written through
/// it ([`uri_encode`]).
pub(crate) struct UriWriter<'a, W: ?Sized>(pub(crate) &'a mut W);

impl<W: Write + ?Sized> Write for UriWriter<'_, W> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        write_uri(self.0, s)
    }
}

/// Percent-encodes `text` (normally Rison output) for use as a URI query
/// value, as the specification's "Interaction with URI %-encoding" section
/// recommends: the Rison syntax stays readable.
///
/// ASCII letters and digits, `-_.~!*'()` and the Rison syntax characters
/// `,:@$/` stay as they are (all are allowed in a query, RFC 3986 §3.4), a
/// space becomes `+`, and every other byte of the UTF-8 text is
/// percent-encoded (uppercase hex, RFC 3986 §2.1), including `+` and `%`.
/// [`uri_decode`] reverses it.
///
/// ```
/// use utilify_rison::uri_encode;
///
/// assert_eq!(uri_encode("(a:'x y',b:c)"), "(a:'x+y',b:c)");
/// assert_eq!(uri_encode("é?"), "%C3%A9%3F");
/// ```
#[must_use]
pub fn uri_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    uri_encode_into(text, &mut out);
    out
}

/// [`uri_encode`], appending to `out`.
pub fn uri_encode_into(text: &str, out: &mut String) {
    // Writing to a String cannot fail.
    let _ = write_uri(out, text);
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Decodes a percent-encoded query value: `%XX` becomes the byte `XX`
/// (RFC 3986 §2.1) and `+` a space (the `application/x-www-form-urlencoded`
/// convention [`uri_encode`] follows). Other characters stay as they are.
/// Borrows when there is nothing to decode.
///
/// Fails with [`ErrorKind::InvalidPercentEncoding`] for a `%` without two
/// hex digits or bytes that are not UTF-8, at the offset of the offending
/// `%`.
///
/// ```
/// use utilify_rison::{uri_decode, decode};
///
/// let text = uri_decode("(q:'a+b%3F',x:%C3%A9)")?;
/// assert_eq!(text, "(q:'a b?',x:é)");
/// assert_eq!(decode(&text)?["x"].as_str(), Some("é"));
/// # Ok::<(), utilify_rison::Error>(())
/// ```
pub fn uri_decode(text: &str) -> Result<Cow<'_, str>, Error> {
    let b = text.as_bytes();
    if !b.iter().any(|&c| c == b'%' || c == b'+') {
        return Ok(Cow::Borrowed(text));
    }
    // Grow with the decoded output; never reserve from the input length.
    let mut out = Vec::with_capacity(b.len().min(4096));
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' => {
                let hi = b.get(i + 1).copied().and_then(hex_val);
                let lo = b.get(i + 2).copied().and_then(hex_val);
                match (hi, lo) {
                    (Some(h), Some(l)) => out.push(h << 4 | l),
                    _ => {
                        return Err(Error::at(ErrorKind::InvalidPercentEncoding, i).locate(text));
                    }
                }
                i += 3;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    match String::from_utf8(out) {
        Ok(s) => Ok(Cow::Owned(s)),
        Err(e) => {
            let bad = e.utf8_error().valid_up_to();
            Err(Error::at(ErrorKind::InvalidPercentEncoding, input_offset(b, bad)).locate(text))
        }
    }
}

/// The input offset that produced output byte `target` (backed up to the
/// start of the `%XX` escape).
fn input_offset(b: &[u8], target: usize) -> usize {
    let mut i = 0;
    let mut o = 0;
    while i < b.len() {
        if o == target {
            return i;
        }
        i += if b[i] == b'%' { 3 } else { 1 };
        o += 1;
    }
    b.len()
}
