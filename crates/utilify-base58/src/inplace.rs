//! Allocation-free conversion inside the caller's output buffer (used by
//! `_to_slice` up to `IN_PLACE_MAX` input bytes, and always without `alloc`).
//!
//! Both directions are the schoolbook digit-by-digit algorithm of
//! draft-msporny-base58-03 §3 / §4, so they cost O(n²) for n input symbols;
//! the allocating APIs switch to the sub-quadratic `convert` module for long
//! inputs.

use crate::alphabet::Alphabet;
use crate::error::{DecodeError, DecodeErrorKind};

/// Checks that `input` is UTF-8 made only of alphabet symbols, and returns
/// it as text. The first invalid character wins over a later UTF-8 error.
pub(crate) fn validate<'a>(alphabet: &Alphabet, input: &'a [u8]) -> Result<&'a str, DecodeError> {
    let (text, utf8_error) = match core::str::from_utf8(input) {
        Ok(text) => (text, None),
        Err(e) => (
            core::str::from_utf8(&input[..e.valid_up_to()]).unwrap_or_default(),
            Some(e.valid_up_to()),
        ),
    };
    let chars = if alphabet.is_ascii() {
        for (i, &b) in text.as_bytes().iter().enumerate() {
            if alphabet.digit_of(u32::from(b)).is_none() {
                // Every earlier byte is an ASCII symbol, so `i` is both the
                // character index and a character boundary.
                let character = text[i..].chars().next().unwrap_or('\u{FFFD}');
                return Err(DecodeError::at(
                    DecodeErrorKind::InvalidCharacter { character },
                    i,
                    i,
                ));
            }
        }
        text.len()
    } else {
        let mut count = 0;
        for (index, (byte_offset, character)) in text.char_indices().enumerate() {
            if alphabet.digit(character).is_none() {
                return Err(DecodeError::at(
                    DecodeErrorKind::InvalidCharacter { character },
                    index,
                    byte_offset,
                ));
            }
            count = index + 1;
        }
        count
    };
    match utf8_error {
        Some(byte_offset) => Err(DecodeError::at(
            DecodeErrorKind::InvalidUtf8,
            chars,
            byte_offset,
        )),
        None => Ok(text),
    }
}

/// Digit values of validated text.
pub(crate) fn digits<'a>(alphabet: &'a Alphabet, text: &'a str) -> impl Iterator<Item = u8> + 'a {
    text.chars().map(move |c| alphabet.digit(c).unwrap_or(0))
}

/// Decodes digit values into `out`: leading zero digits become zero bytes,
/// the rest is the big-endian integer. Returns the decoded length, or `None`
/// if `out` is too small.
pub(crate) fn decode_in_place(digits: impl Iterator<Item = u8>, out: &mut [u8]) -> Option<usize> {
    let mut digits = digits.peekable();
    let mut zeros = 0;
    while digits.next_if_eq(&0).is_some() {
        zeros += 1;
    }
    let n = out.len();
    if zeros > n {
        return None;
    }
    // The significant bytes accumulate big-endian in out[n - len..].
    let mut len = 0;
    for d in digits {
        let mut carry = u32::from(d);
        for b in out[n - len..].iter_mut().rev() {
            carry += u32::from(*b) * 58;
            *b = carry as u8;
            carry >>= 8;
        }
        while carry > 0 {
            if zeros + len >= n {
                return None;
            }
            len += 1;
            out[n - len] = carry as u8;
            carry >>= 8;
        }
    }
    out.copy_within(n - len..n, zeros);
    out[..zeros].fill(0);
    Some(zeros + len)
}

/// Encodes the concatenation of `parts` into `out` as UTF-8 text. Returns
/// the number of bytes written, or `None` if `out` is too small.
pub(crate) fn encode_in_place(
    alphabet: &Alphabet,
    parts: &[&[u8]],
    out: &mut [u8],
) -> Option<usize> {
    let bytes = || parts.iter().flat_map(|p| p.iter().copied());
    let zeros = bytes().take_while(|&b| b == 0).count();
    let n = out.len();
    let zero_symbol = alphabet.symbols()[0];
    let prefix = zeros.checked_mul(zero_symbol.len_utf8())?;
    // Every digit symbol takes at least one byte after the prefix.
    let cap = n.checked_sub(prefix)?;

    // Base-58 digits accumulate big-endian in out[n - len..].
    let mut len = 0;
    for b in bytes().skip(zeros) {
        let mut carry = u32::from(b);
        for d in out[n - len..].iter_mut().rev() {
            carry += u32::from(*d) << 8;
            *d = (carry % 58) as u8;
            carry /= 58;
        }
        while carry > 0 {
            if len >= cap {
                return None;
            }
            len += 1;
            out[n - len] = (carry % 58) as u8;
            carry /= 58;
        }
    }

    let symbol = |d: u8| alphabet.symbols()[usize::from(d % 58)];
    let total = out[n - len..]
        .iter()
        .try_fold(prefix, |acc, &d| acc.checked_add(symbol(d).len_utf8()))?;
    if total > n {
        return None;
    }
    // Write left to right. Before digit i is read, at most
    // prefix + width(digits < i) <= total - (len - i) <= n - len + i bytes
    // are written, so no unread digit (at n - len + i and later) is
    // overwritten.
    let mut pos = 0;
    for _ in 0..zeros {
        pos += zero_symbol.encode_utf8(&mut out[pos..]).len();
    }
    for i in 0..len {
        let c = symbol(out[n - len + i]);
        pos += c.encode_utf8(&mut out[pos..]).len();
    }
    Some(pos)
}

#[cfg(all(test, feature = "alloc"))]
mod tests {
    use super::*;
    use alloc::vec;
    use alloc::vec::Vec;

    fn data(len: usize, seed: u32) -> Vec<u8> {
        let mut x = seed | 1;
        (0..len)
            .map(|i| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                if i % 13 == 0 { 0 } else { (x >> 24) as u8 }
            })
            .collect()
    }

    /// The in-place path agrees with the sub-quadratic one beyond the
    /// public dispatch threshold, for ASCII and wide alphabets.
    #[test]
    fn in_place_matches_convert() {
        let wide: alloc::string::String = ('α'..='ω')
            .chain('a'..='z')
            .chain('😀'..)
            .take(58)
            .collect();
        let wide = Alphabet::new(&wide).expect("valid");
        for a in [Alphabet::BITCOIN, wide] {
            for (len, seed) in [(0, 1), (1, 2), (300, 3), (700, 4), (1200, 5)] {
                let mut bytes = data(len, seed);
                if len > 2 {
                    bytes[0] = 0;
                    bytes[1] = 0;
                }
                let text = a.encode(&bytes);
                let mut buf = vec![0u8; a.max_encoded_len(len)];
                let n = encode_in_place(&a, &[&bytes], &mut buf).expect("fits");
                assert_eq!(&buf[..n], text.as_bytes(), "encode len {len}");
                let validated = validate(&a, text.as_bytes()).expect("valid");
                let mut out = vec![0u8; text.len()];
                let m = decode_in_place(digits(&a, validated), &mut out).expect("fits");
                assert_eq!(&out[..m], &bytes[..], "decode len {len}");
            }
        }
    }
}
