//! Spec vectors and strict-decoding behaviour.
//!
//! "README" below is the base92 README by thenoviceoof, at commit 3eba905:
//! <https://github.com/thenoviceoof/base92/blob/3eba90508d19a166070db0605c4adaa46cbe904e/README.md>.
//! "DD ¶n" is paragraph n of its DESIGN DECISIONS section.

#![cfg(feature = "std")]
#![allow(clippy::unwrap_used, clippy::panic)]

use utilify_base92::{
    ALPHABET, EMPTY_MARKER, ErrorKind, Options, encode, encode_with, encoded_len,
};

type R = Result<Vec<u8>, (ErrorKind, u64)>;

/// `utilify_base92::decode`, with the error as `(kind, position)`.
fn decode(input: impl AsRef<[u8]>) -> R {
    utilify_base92::decode(input).map_err(|e| (e.kind(), e.position()))
}

fn decode_with(input: impl AsRef<[u8]>, options: Options) -> R {
    utilify_base92::decode_with(input, options).map_err(|e| (e.kind(), e.position()))
}

/// The error for a strict decode of `len` characters with a bad length.
fn len_err(len: usize) -> (ErrorKind, u64) {
    (ErrorKind::InvalidLength { length: len as u64 }, len as u64)
}

/// README, USAGE, C: `base92encode("hello world", 11)` is
/// `"Fc_$aOTdKnsM*k"` and decodes back to 11 bytes.
#[test]
fn readme_usage_c_hello_world() {
    assert_eq!(encode(b"hello world"), "Fc_$aOTdKnsM*k");
    assert_eq!(decode("Fc_$aOTdKnsM*k").unwrap(), b"hello world");
}

/// README, USAGE, Python: `b92encode('\x61\xf2\x05\x99\x42')` is
/// `'DJ8gER!'`, and `decode(encode('hello world'))` round-trips.
#[test]
fn readme_usage_python() {
    let bytes = [0x61, 0xf2, 0x05, 0x99, 0x42];
    assert_eq!(encode(&bytes), "DJ8gER!");
    assert_eq!(decode("DJ8gER!").unwrap(), bytes);
    assert_eq!(decode(encode(b"hello world")).unwrap(), b"hello world");
}

/// README, DD ¶1 and ¶3: the alphabet is the 94 printable ASCII
/// characters without `~`, `` ` `` and `"`, 91 in all.
#[test]
fn readme_alphabet() {
    let expected: Vec<u8> = (0x21..=0x7e).filter(|c| !b"~`\"".contains(c)).collect();
    assert_eq!(ALPHABET.as_slice(), expected.as_slice());
    assert_eq!(ALPHABET.len(), 91);
    assert_eq!(EMPTY_MARKER, b'~');
}

/// README, DD ¶3: `~` denotes the empty string, and DD ¶6: "passing an
/// empty string to decode will not cause it to barf".
#[test]
fn readme_empty_string() {
    assert_eq!(encode(b""), "~");
    assert_eq!(decode("~").unwrap(), b"");
    assert_eq!(decode("").unwrap(), b"");
}

/// README, DD ¶5: 13 bits make two characters by division and modulo; DD
/// ¶9: high part first.
#[test]
fn readme_division_modulo() {
    // 13 bytes = 104 bits = 8 groups. All-ones groups are 8191 = 90*91+1.
    assert_eq!(encode(&[0xff; 13]), "}#".repeat(8));
    assert_eq!(encode(&[0; 13]), "!".repeat(16));
    // One byte: 8 bits, zero-padded to 13: 0x61 << 5 = 3104 = 34*91+10.
    assert_eq!(
        encode(b"a"),
        format!("{}{}", ALPHABET[34] as char, ALPHABET[10] as char)
    );
}

/// README, DD ¶7: output length grows monotonically with input length; DD
/// ¶8: 13 bytes map to 16 characters.
#[test]
fn readme_length_monotonic() {
    let mut last = 0;
    for n in 1..2000 {
        let len = encoded_len(n, Options::SPEC).unwrap();
        assert!(len > last, "n={n}");
        assert_eq!(len, encode(&vec![0xa5; n]).len(), "n={n}");
        last = len;
    }
    assert_eq!(encoded_len(13, Options::SPEC), Some(16));
    assert_eq!(encoded_len(usize::MAX, Options::SPEC), None);
}

#[test]
fn every_one_and_two_byte_input_round_trips() {
    for a in 0..=255u8 {
        assert_eq!(decode(encode(&[a])).unwrap(), [a]);
        for b in 0..=255u8 {
            assert_eq!(decode(encode(&[a, b])).unwrap(), [a, b]);
        }
    }
}

/// Strict decoding is a bijection: of all 91^3 three-character strings,
/// exactly the 2^16 encodings of two-byte inputs are accepted.
#[test]
fn strict_three_char_strings_are_canonical() {
    let mut accepted = 0;
    for &a in ALPHABET {
        for &b in ALPHABET {
            for &c in ALPHABET {
                let s = [a, b, c];
                if let Ok(bytes) = decode(s) {
                    accepted += 1;
                    assert_eq!(encode(&bytes).as_bytes(), s);
                }
            }
        }
    }
    assert_eq!(accepted, 1 << 16);
}

#[test]
fn errors_carry_positions() {
    assert_eq!(
        decode("Fc_$ aO"),
        Err((ErrorKind::InvalidCharacter { byte: b' ' }, 4))
    );
    assert_eq!(
        decode("Fc\"_"),
        Err((ErrorKind::InvalidCharacter { byte: b'"' }, 2))
    );
    assert_eq!(
        decode("`"),
        Err((ErrorKind::InvalidCharacter { byte: b'`' }, 0))
    );
    assert_eq!(
        decode([b'F', 0xe9]),
        Err((ErrorKind::InvalidCharacter { byte: 0xe9 }, 1))
    );
    assert_eq!(decode("Fc~"), Err((ErrorKind::MisplacedEmptyMarker, 2)));
    assert_eq!(decode("~~"), Err((ErrorKind::MisplacedEmptyMarker, 0)));
    // Character errors win over length errors.
    assert_eq!(
        decode("F c"),
        Err((ErrorKind::InvalidCharacter { byte: b' ' }, 1))
    );
}

#[test]
fn invalid_lengths() {
    // Lengths 1 and 6 (mod 16) and 9 and 14 ... no byte count produces them.
    let valid: Vec<usize> = (0..300)
        .map(|n| encoded_len(n, Options::SPEC.empty_marker(false)).unwrap())
        .collect();
    for len in 0..300 {
        let s = "!".repeat(len);
        let r = decode(&s);
        if valid.contains(&len) {
            assert!(r.is_ok(), "len={len}");
        } else {
            assert_eq!(r, Err(len_err(len)), "len={len}");
        }
    }
    assert_eq!(decode("F"), Err(len_err(1)));
}

#[test]
fn out_of_range_groups() {
    // "}}" = 90*91+90 = 8280 >= 8192.
    assert_eq!(
        decode("}}"),
        Err((ErrorKind::GroupOutOfRange { value: 8280 }, 0))
    );
    assert_eq!(
        decode("!!}$"),
        Err((ErrorKind::GroupOutOfRange { value: 8192 }, 2))
    );
    // Final single character carries at most 6 bits: 'b' is 63, 'c' is 64.
    assert_eq!(
        decode("!!c"),
        Err((ErrorKind::GroupOutOfRange { value: 64 }, 2))
    );
}

#[test]
fn non_zero_padding() {
    // "a" encodes to "D,"; "D-" sets a padding bit.
    assert_eq!(encode(b"a"), "D,");
    assert_eq!(decode("D-"), Err((ErrorKind::NonZeroPadding, 0)));
    // Two bytes: 16 bits = 13 + 3, the single carries 3 bits and 3 padding.
    assert_eq!(decode("!!#"), Err((ErrorKind::NonZeroPadding, 2)));
    assert_eq!(decode("!!*").unwrap(), [0, 1]); // '*' = 8 = 0b001000
    assert_eq!(
        decode("Fc_$aOTdKnsM*l"),
        Err((ErrorKind::NonZeroPadding, 12))
    );
}

#[test]
fn empty_marker_option() {
    let no_marker = Options::SPEC.empty_marker(false);
    assert_eq!(encode_with(b"", no_marker), "");
    assert_eq!(
        decode_with("~", no_marker),
        Err((ErrorKind::InvalidCharacter { byte: b'~' }, 0))
    );
    assert_eq!(decode_with("", no_marker).unwrap(), b"");
    assert!(Options::default().uses_empty_marker() && Options::default().is_strict());
    assert_eq!(Options::new(), Options::SPEC);
}

/// Lenient decoding relaxes the length and padding checks, and nothing
/// else.
#[test]
fn lenient_option() {
    let lenient = Options::SPEC.strict(false);
    assert!(!lenient.is_strict() && lenient.uses_empty_marker());
    // Non-zero padding bits are dropped.
    assert_eq!(decode_with("D-", lenient).unwrap(), b"a");
    assert_eq!(decode_with("!!#", lenient).unwrap(), [0, 0]);
    assert_eq!(
        decode_with("Fc_$aOTdKnsM*l", lenient).unwrap(),
        b"hello world"
    );
    // Lengths no encoding has: the bits that fill whole bytes are kept.
    assert_eq!(decode_with("F", lenient).unwrap(), b""); // 6 bits
    assert_eq!(decode_with("!!!!!!!!!", lenient).unwrap(), [0; 7]); // 58 bits
    assert_eq!(decode_with("!!!!!!", lenient).unwrap(), [0; 4]); // 39 bits
    // Everything else is still an error.
    assert_eq!(
        decode_with("}}", lenient),
        Err((ErrorKind::GroupOutOfRange { value: 8280 }, 0))
    );
    assert_eq!(
        decode_with("!!c", lenient),
        Err((ErrorKind::GroupOutOfRange { value: 64 }, 2))
    );
    assert_eq!(
        decode_with("F c", lenient),
        Err((ErrorKind::InvalidCharacter { byte: b' ' }, 1))
    );
    assert_eq!(decode_with("~", lenient).unwrap(), b"");
    assert_eq!(
        decode_with("D,~", lenient),
        Err((ErrorKind::MisplacedEmptyMarker, 2))
    );
    assert_eq!(
        decode_with("~", lenient.empty_marker(false)),
        Err((ErrorKind::InvalidCharacter { byte: b'~' }, 0))
    );
}

#[test]
fn display_messages() {
    let msg = |s: &str| utilify_base92::decode(s).unwrap_err().to_string();
    assert_eq!(msg("Fc_`"), "invalid base92 character '`' at position 3");
    assert_eq!(msg("Fc_ "), "invalid base92 byte 0x20 at position 3");
    assert_eq!(
        msg("D~"),
        "'~' at position 1: it may only appear alone, as the encoding of empty input"
    );
    assert_eq!(
        msg("F"),
        "invalid base92 length 1: no input encodes to that many characters"
    );
    assert_eq!(
        msg("}}"),
        "base92 group at position 0 has out-of-range value 8280"
    );
    assert_eq!(
        msg("D-"),
        "base92 group at position 0 has non-zero padding bits"
    );
    let e = utilify_base92::encode_to_slice(b"a", &mut [], Options::SPEC).unwrap_err();
    assert_eq!(e.to_string(), "output buffer too small: 2 bytes needed");
    let _: &dyn std::error::Error = &e;
}

/// The canonicality claim in the crate README, exhaustively over every
/// string of up to two characters drawn from the alphabet plus `~`
/// (including the empty string): a non-empty decoding re-encodes to the
/// input, and only `""` and `"~"` decode to empty.
#[test]
fn canonical_except_empty_short_strings() {
    let mut chars = ALPHABET.to_vec();
    chars.push(EMPTY_MARKER);
    let mut inputs = vec![Vec::new()];
    for &a in &chars {
        inputs.push(vec![a]);
        for &b in &chars {
            inputs.push(vec![a, b]);
        }
    }
    let mut empties = Vec::new();
    for s in inputs {
        if let Ok(bytes) = decode(&s) {
            if bytes.is_empty() {
                empties.push(s);
            } else {
                assert_eq!(encode(&bytes).as_bytes(), s.as_slice());
            }
        }
    }
    assert_eq!(empties, [b"".to_vec(), b"~".to_vec()]);
}

/// Options::ignore_whitespace skips ASCII whitespace; positions still count
/// every byte.
#[test]
fn ignore_whitespace_option() {
    let ws = Options::SPEC.ignore_whitespace(true);
    assert!(ws.ignores_whitespace() && !Options::SPEC.ignores_whitespace());
    assert_eq!(
        decode_with("Fc_$aO\nTdKn sM*k\r\n", ws).unwrap(),
        b"hello world"
    );
    assert_eq!(decode_with(" \t~\n", ws).unwrap(), b"");
    assert_eq!(decode_with(" \n", ws).unwrap(), b"");
    // Vertical tab is not skipped (it is not `u8::is_ascii_whitespace`).
    assert_eq!(
        decode_with("D,\x0b", ws),
        Err((ErrorKind::InvalidCharacter { byte: 0x0b }, 2))
    );
    // Positions are byte offsets in the raw input.
    assert_eq!(decode_with(" D-", ws), Err((ErrorKind::NonZeroPadding, 1)));
    assert_eq!(decode_with("D,\n\n", ws.empty_marker(true)).unwrap(), b"a");
    assert_eq!(
        decode_with("! \n", ws),
        Err((ErrorKind::InvalidLength { length: 1 }, 3))
    );
    assert_eq!(
        decode_with("~ D,", ws),
        Err((ErrorKind::MisplacedEmptyMarker, 0))
    );
    // Whitespace is still invalid by default.
    assert_eq!(
        decode("D,\n"),
        Err((ErrorKind::InvalidCharacter { byte: b'\n' }, 2))
    );
}

#[test]
fn lenient_preset() {
    let l = Options::LENIENT;
    assert!(!l.is_strict() && l.ignores_whitespace() && l.uses_empty_marker());
    assert_eq!(decode_with("D-\n", l).unwrap(), b"a");
    assert_eq!(encode_with(b"hello world", l), "Fc_$aOTdKnsM*k");
}

/// Errors come in input order; the length and padding checks run at the
/// end.
#[test]
fn errors_in_input_order() {
    assert_eq!(
        decode("}} "),
        Err((ErrorKind::GroupOutOfRange { value: 8280 }, 0))
    );
    assert_eq!(
        decode("!!!!}}"),
        Err((ErrorKind::GroupOutOfRange { value: 8280 }, 4))
    );
    // A bad length is found at the end, after any range error.
    assert_eq!(
        decode("}}!!!!"),
        Err((ErrorKind::GroupOutOfRange { value: 8280 }, 0))
    );
    assert_eq!(decode("!!!!!!"), Err(len_err(6)));
    // Length before the final single character's range.
    assert_eq!(decode("}"), Err(len_err(1)));
    assert_eq!(decode("~ "), Err((ErrorKind::MisplacedEmptyMarker, 0)));
}

#[test]
fn into_and_slice_variants() {
    use utilify_base92::{
        Base92Display, decode_into, decode_to_slice, encode_into, encode_to_slice, max_decoded_len,
    };
    let mut s = String::from("x");
    encode_into(b"hello world", &mut s, Options::SPEC);
    assert_eq!(s, "xFc_$aOTdKnsM*k");

    let mut buf = [0u8; 14];
    assert_eq!(
        encode_to_slice(b"hello world", &mut buf, Options::SPEC),
        Ok(14)
    );
    assert_eq!(&buf, b"Fc_$aOTdKnsM*k");
    let e = encode_to_slice(b"hello world", &mut buf[..13], Options::SPEC).unwrap_err();
    assert_eq!(
        (e.kind(), e.position()),
        (ErrorKind::OutputTooSmall { needed: 14 }, 0)
    );
    assert_eq!(
        encode_to_slice(b"", &mut [], Options::SPEC.empty_marker(false)),
        Ok(0)
    );
    assert!(encode_to_slice(b"", &mut [], Options::SPEC).is_err());

    let mut v = b"y".to_vec();
    assert_eq!(decode_into("Fc_$aOTdKnsM*k", &mut v, Options::SPEC), Ok(11));
    assert_eq!(v, b"yhello world");
    assert!(decode_into("Fc_$aOTdKnsM*l", &mut v, Options::SPEC).is_err());
    assert_eq!(v, b"yhello world", "unchanged on error");

    let mut out = [0u8; 11];
    assert_eq!(
        decode_to_slice("Fc_$aOTdKnsM*k", &mut out, Options::SPEC),
        Ok(11)
    );
    assert_eq!(&out, b"hello world");
    let e = decode_to_slice("Fc_$aOTdKnsM*k", &mut out[..10], Options::SPEC).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::OutputTooSmall { needed: 11 });
    // Decoding errors take precedence.
    let e = decode_to_slice("Fc_$aOTdKnsM*l", &mut [], Options::SPEC).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::NonZeroPadding);
    // max_decoded_len is enough, and exact without whitespace.
    assert_eq!(max_decoded_len(14), 11);
    let mut out = [0u8; 2];
    assert_eq!(
        decode_to_slice("D,\n", &mut out[..1], Options::LENIENT),
        Ok(1)
    );

    assert_eq!(
        Base92Display::new(b"hello world").to_string(),
        "Fc_$aOTdKnsM*k"
    );
    assert_eq!(Base92Display::new(b"").to_string(), "~");
    let long: Vec<u8> = (0..=255).cycle().take(5000).collect();
    assert_eq!(Base92Display::new(&long).to_string(), encode(&long));
}
