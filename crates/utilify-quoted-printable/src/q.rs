//! The "Q" encoding of RFC 2047 §4.2 (the `encoded-text` of an
//! `encoded-word`, without the `=?charset?Q?` … `?=` framing).

use alloc::string::String;
use alloc::vec::Vec;

use crate::error::{Error, Result};
use crate::options::{QPlacement, Strictness};
use crate::{hex_value, push_escape};

/// Encodes `input` with the RFC 2047 §4.2 "Q" encoding, for use in a
/// `phrase` ([`QPlacement::Phrase`]).
///
/// SPACE becomes `_` (rule 2). Only the characters RFC 2047 §5 (3) allows in
/// every position (letters, digits, `!`, `*`, `+`, `-`, `/`) are written
/// literally, so the result is valid in a `phrase`, a `comment` and `*text`
/// alike; every other octet is written as `=XX` with uppercase hex (rule 1).
///
/// ```
/// // RFC 2047 §8.
/// assert_eq!(utilify_quoted_printable::encode_q(b"Keld J\xF8rn Simonsen"), "Keld_J=F8rn_Simonsen");
/// ```
#[must_use]
pub fn encode_q(input: &[u8]) -> String {
    encode_q_with(input, QPlacement::Phrase)
}

/// Encodes `input` with the RFC 2047 §4.2 "Q" encoding, writing literally
/// the characters RFC 2047 §5 allows where the encoded-word will appear.
///
/// ```
/// use utilify_quoted_printable::{encode_q_with, QPlacement};
///
/// assert_eq!(encode_q_with(b"a.b (c)", QPlacement::Text), "a.b_(c)");
/// assert_eq!(encode_q_with(b"a.b (c)", QPlacement::Comment), "a.b_=28c=29");
/// assert_eq!(encode_q_with(b"a.b (c)", QPlacement::Phrase), "a=2Eb_=28c=29");
/// ```
#[must_use]
pub fn encode_q_with(input: &[u8], placement: QPlacement) -> String {
    let mut out = String::new();
    encode_q_into(input, placement, &mut out);
    out
}

/// Like [`encode_q_with`], appending to `out`.
pub fn encode_q_into(input: &[u8], placement: QPlacement, out: &mut String) {
    out.reserve(input.len());
    for &byte in input {
        if byte == b' ' {
            out.push('_');
        } else if q_literal(byte, placement) {
            out.push(char::from(byte));
        } else {
            push_escape(out, byte);
        }
    }
}

/// Whether `byte` may be written as itself in `placement` (RFC 2047 §4.2
/// rule 3, restricted by §5).
fn q_literal(byte: u8, placement: QPlacement) -> bool {
    match placement {
        QPlacement::Phrase => {
            byte.is_ascii_alphanumeric() || matches!(byte, b'!' | b'*' | b'+' | b'-' | b'/')
        }
        QPlacement::Comment => {
            matches!(byte, 33..=126) && !matches!(byte, b'=' | b'?' | b'_' | b'(' | b')' | b'\\')
        }
        QPlacement::Text => matches!(byte, 33..=126) && !matches!(byte, b'=' | b'?' | b'_'),
    }
}

/// Decodes RFC 2047 §4.2 "Q" `encoded-text`.
///
/// `_` decodes to 0x20 (rule 2) and `=XX` to the octet XX (rule 1). Hex
/// digits may be uppercase or lowercase in both modes: rule 1 only says
/// uppercase "should be used" (unlike RFC 2045 §6.7, whose `hex-octet`
/// requires it, so [`decode`](crate::decode) is stricter here).
/// [`Strictness::Strict`] rejects an `=` not followed by two hex digits and
/// any octet rule 3 does not allow literally (SPACE, TAB, `?`, controls and
/// octets above 126). [`Strictness::Lenient`] passes an invalid `=` through
/// unchanged and keeps every other octet as is.
///
/// Strict decoding accepts every [`QPlacement`]'s literal set; checking
/// the narrower §5 sets is up to the caller, which knows the placement.
///
/// ```
/// use utilify_quoted_printable::{decode_q, Strictness};
///
/// assert_eq!(decode_q(b"Andr=E9", Strictness::Strict).unwrap(), b"Andr\xE9");
/// assert_eq!(decode_q(b"Andr=e9", Strictness::Strict).unwrap(), b"Andr\xE9");
/// assert!(decode_q(b"a b", Strictness::Strict).is_err());
/// assert_eq!(decode_q(b"a b=e9", Strictness::Lenient).unwrap(), b"a b\xE9");
/// ```
///
/// # Errors
///
/// In strict mode, [`Error::InvalidEscape`] or [`Error::InvalidCharacter`].
pub fn decode_q(input: &[u8], strictness: Strictness) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    decode_q_into(input, strictness, &mut out)?;
    Ok(out)
}

/// Like [`decode_q`], appending to `out`. Error positions are offsets into
/// `input`; on error, `out` is left unchanged.
///
/// # Errors
///
/// As [`decode_q`].
pub fn decode_q_into(input: &[u8], strictness: Strictness, out: &mut Vec<u8>) -> Result<()> {
    let len = out.len();
    let result = decode_q_append(input, strictness, out);
    if result.is_err() {
        out.truncate(len);
    }
    result
}

fn decode_q_append(input: &[u8], strictness: Strictness, out: &mut Vec<u8>) -> Result<()> {
    let strict = strictness == Strictness::Strict;
    // No up-front reservation: `out` grows only as decoded octets need room.
    let mut i = 0;
    while i < input.len() {
        let byte = input[i];
        match byte {
            b'=' => {
                // Rule 1 only recommends uppercase ("should"), so either case
                // is accepted in both modes.
                let hi = input.get(i + 1).and_then(|&b| hex_value(b, false));
                let lo = input.get(i + 2).and_then(|&b| hex_value(b, false));
                if let (Some(hi), Some(lo)) = (hi, lo) {
                    out.push(hi << 4 | lo);
                    i += 3;
                    continue;
                }
                if strict {
                    return Err(Error::InvalidEscape { position: i });
                }
                out.push(b'=');
            }
            b'_' => out.push(b' '),
            b'?' | 0..=32 | 127..=255 if strict => {
                return Err(Error::InvalidCharacter { position: i, byte });
            }
            _ => out.push(byte),
        }
        i += 1;
    }
    Ok(())
}
