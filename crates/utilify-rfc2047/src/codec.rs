//! The two encodings of RFC 2047 §4: "B" (§4.1, base64 as in RFC 2045
//! §6.8) and "Q" (§4.2).

use alloc::string::String;
use alloc::vec::Vec;

use utilify_quoted_printable::{
    QPlacement, Strictness as QStrictness, decode_q_into, encode_q_into,
};

use crate::Placement;

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn value(c: u8) -> Option<u8> {
    match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// Number of characters `n` octets take (with padding).
pub(crate) fn b_len(n: usize) -> usize {
    n.div_ceil(3) * 4
}

/// Encodes with padding (RFC 2045 §6.8).
pub(crate) fn encode_b(input: &[u8], out: &mut String) {
    for chunk in input.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = u32::from(b[0]) << 16 | u32::from(b[1]) << 8 | u32::from(b[2]);
        let sextet = |shift: u32| char::from(ALPHABET[(n >> shift & 63) as usize]);
        out.push(sextet(18));
        out.push(sextet(12));
        out.push(if chunk.len() > 1 { sextet(6) } else { '=' });
        out.push(if chunk.len() > 2 { sextet(0) } else { '=' });
    }
}

/// Decodes base64 `encoded-text`. On error returns the offset of the
/// offending character (or of the end, for truncated input).
///
/// Strict: the length is a multiple of 4, `=` only as one or two final
/// padding characters, and the unused bits of the last group are zero
/// (RFC 4648 §3.5 allows rejecting them; RFC 2045 §6.8 output never sets
/// them). Lenient: padding may be missing and unused bits are ignored.
pub(crate) fn decode_b(input: &[u8], strict: bool, out: &mut Vec<u8>) -> Result<(), usize> {
    // Reserve up to a cap; the rest grows with validated output.
    out.reserve((input.len() / 4 * 3 + 2).min(16 * 1024));
    let data_len = input.iter().rposition(|&c| c != b'=').map_or(0, |p| p + 1);
    let pad = input.len() - data_len;
    if pad > 2 {
        return Err(data_len + 2);
    }
    if strict && input.len() % 4 != 0 {
        return Err(input.len());
    }
    if pad > 0 && (data_len + pad) % 4 != 0 {
        // "QQ=" (one "=" missing) is accepted leniently, "QQQ==" never.
        if strict || (data_len % 4) + pad > 4 {
            return Err(data_len);
        }
    }
    let mut acc: u32 = 0;
    let mut bits = 0u32;
    for (i, &c) in input[..data_len].iter().enumerate() {
        let v = value(c).ok_or(i)?;
        acc = (acc << 6 | u32::from(v)) & 0xFFFF;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    match data_len % 4 {
        1 => return Err(data_len - 1),
        2 | 3 if strict && acc & ((1 << bits) - 1) != 0 => return Err(data_len - 1),
        _ => {}
    }
    Ok(())
}

/// RFC 2047 §5 (3): the characters "Q" writes literally, valid in every
/// placement (`utilify_quoted_printable::QPlacement::Phrase`).
fn q_literal(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'!' | b'*' | b'+' | b'-' | b'/')
}

/// Number of characters octet `b` takes in [`encode_q`]'s output.
pub(crate) fn q_len(b: u8) -> usize {
    if b == b' ' || q_literal(b) { 1 } else { 3 }
}

/// Encodes "Q" text (RFC 2047 §4.2) with the phrase repertoire of §5 (3),
/// valid in every placement: SPACE as `_` (rule 2), letters, digits and
/// `! * + - /` literally, everything else as `=XX` (rule 1).
pub(crate) fn encode_q(input: &[u8], out: &mut String) {
    encode_q_into(input, QPlacement::Phrase, out);
}

/// Decodes "Q" text (RFC 2047 §4.2). On error returns the offset of the
/// offending character.
///
/// Strict: only the characters `placement` allows (§5 (2), (3), erratum
/// 504), then `utilify-quoted-printable`'s strict rules: `=` followed by
/// two hex digits (either case: rule 1 says uppercase "should" be used),
/// no SPACE, `?`, controls or 8-bit octets (§2, rule 3). Lenient: an `=`
/// not starting an escape and every other octet are kept as they are.
pub(crate) fn decode_q(
    input: &[u8],
    strict: bool,
    placement: Placement,
    out: &mut Vec<u8>,
) -> Result<(), usize> {
    if strict {
        if let Some(p) = input.iter().position(|&c| !placement.allows(c)) {
            return Err(p);
        }
    }
    let strictness = if strict {
        QStrictness::Strict
    } else {
        QStrictness::Lenient
    };
    decode_q_into(input, strictness, out).map_err(|e| e.position())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn decode(input: &[u8], strict: bool) -> Result<Vec<u8>, usize> {
        let mut out = Vec::new();
        decode_b(input, strict, &mut out).map(|()| out)
    }

    fn q(input: &[u8], strict: bool, placement: Placement) -> Result<Vec<u8>, usize> {
        let mut out = Vec::new();
        decode_q(input, strict, placement, &mut out).map(|()| out)
    }

    #[test]
    fn rfc4648_vectors() {
        // RFC 4648 §10.
        for (plain, enc) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            let mut s = String::new();
            encode_b(plain.as_bytes(), &mut s);
            assert_eq!(s, enc);
            assert_eq!(b_len(plain.len()), enc.len());
            assert_eq!(decode(enc.as_bytes(), true).unwrap(), plain.as_bytes());
            assert_eq!(
                decode(enc.trim_end_matches('=').as_bytes(), false).unwrap(),
                plain.as_bytes()
            );
        }
    }

    #[test]
    fn rejects() {
        assert_eq!(decode(b"Zg", true), Err(2));
        assert_eq!(decode(b"Zh==", true), Err(1));
        assert_eq!(decode(b"Zh==", false).unwrap(), b"f");
        assert_eq!(decode(b"Z===", false), Err(3));
        assert_eq!(decode(b"Zg=a", true), Err(2));
        assert_eq!(decode(b"Zm9v!", false), Err(4));
        assert_eq!(decode(b"Z", false), Err(0));
        assert_eq!(decode(b"Zm8==", false), Err(3));
        assert_eq!(decode(b"Zg=", false).unwrap(), b"f");
        assert_eq!(decode(b"Zg=", true), Err(3));
    }

    /// `q_len` agrees with the encoder for every octet.
    #[test]
    fn q_len_matches() {
        for b in 0..=255u8 {
            let mut s = String::new();
            encode_q(&[b], &mut s);
            assert_eq!(s.len(), q_len(b), "{b:#04x}");
        }
    }

    #[test]
    fn q_codec() {
        // RFC 2047 §8.
        let mut s = String::new();
        encode_q(b"Keld J\xF8rn Simonsen", &mut s);
        assert_eq!(s, "Keld_J=F8rn_Simonsen");
        assert_eq!(
            s.len(),
            b"Keld J\xF8rn Simonsen"
                .iter()
                .map(|&b| q_len(b))
                .sum::<usize>()
        );
        let text = Placement::Text;
        assert_eq!(q(b"Andr=E9", true, text).unwrap(), b"Andr\xE9");
        assert_eq!(q(b"Andr=e9", true, text).unwrap(), b"Andr\xE9");
        assert_eq!(q(b"a_b", true, text).unwrap(), b"a b");
        assert_eq!(q(b"a b", true, text), Err(1));
        assert_eq!(q(b"a=4", true, text), Err(1));
        assert_eq!(q(b"a=4", false, text).unwrap(), b"a=4");
        assert_eq!(q(b"a b=e9", false, text).unwrap(), b"a b\xE9");
        assert_eq!(q(b"(a)", true, text).unwrap(), b"(a)");
        assert_eq!(q(b"=ZZ(", true, Placement::Comment), Err(3));
        assert_eq!(q(b"a.b", true, Placement::Phrase), Err(1));
        assert_eq!(q(b"a.b", false, Placement::Phrase).unwrap(), b"a.b");
    }
}
