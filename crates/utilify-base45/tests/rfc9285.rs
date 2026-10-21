//! RFC 9285 vectors and strict-decoding rules, cited by section, checked
//! through every entry point (owned, appending, slice, fmt, Display,
//! streaming).
#![cfg(feature = "std")]
#![allow(clippy::panic, clippy::unwrap_used, missing_docs)]

mod common;

use common::{decode_all, ek, encode_all};
use utilify_base45::{
    Alphabet, ErrorKind, NonAlphabet, Options, decode, decoded_len_estimate, encode, encoded_len,
};

const RFC: Options = Options::RFC9285;

fn d(input: impl AsRef<[u8]>) -> Result<Vec<u8>, utilify_base45::Error> {
    decode_all(input.as_ref(), &RFC)
}

fn e(input: &[u8]) -> String {
    encode_all(input, &RFC)
}

/// Section 4.3, encoding examples 1-3 (Tables 2-4).
#[test]
fn section_4_3_encoding_examples() {
    assert_eq!(e(b"AB"), "BB8");
    assert_eq!(e(b"Hello!!"), "%69 VD92EX0");
    assert_eq!(e(b"base-45"), "UJCLQE7W581");
}

/// Section 4.3 examples decoded back.
#[test]
fn section_4_3_examples_decode() {
    assert_eq!(d("BB8").unwrap(), b"AB");
    assert_eq!(d("%69 VD92EX0").unwrap(), b"Hello!!");
    assert_eq!(d("UJCLQE7W581").unwrap(), b"base-45");
}

/// Section 4.4, decoding example 1 (Table 5).
#[test]
fn section_4_4_decoding_example() {
    assert_eq!(d("QED8WEX0").unwrap(), b"ietf!");
    assert_eq!(e(b"ietf!"), "QED8WEX0");
}

/// Section 4.2, Table 1.
#[test]
fn section_4_2_alphabet() {
    let table = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ $%*+-./:";
    let rfc = Alphabet::RFC9285;
    assert_eq!(rfc.to_string(), table);
    for (i, c) in table.chars().enumerate() {
        assert_eq!(rfc.symbol(i as u8), c);
        assert_eq!(rfc.value_of(c), Some(i as u8));
    }
    assert_eq!(Alphabet::new(table).unwrap(), rfc);
    for c in ['a', 'z', '\n', '#', '\0', 'é', '日'] {
        assert_eq!(rfc.value_of(c), None);
    }
}

/// Section 4: lengths (3 symbols per byte pair, 2 for a trailing byte).
#[test]
fn section_4_lengths() {
    for n in 0..100usize {
        let data: Vec<u8> = (0..n as u8).collect();
        let s = e(&data);
        assert_eq!(Some(s.len()), encoded_len(n));
        assert_eq!(s.len() % 3 == 0, n % 2 == 0);
        assert_eq!(decoded_len_estimate(s.len()), n);
        assert_eq!(d(&s).unwrap(), data);
    }
}

/// Review finding: `encoded_len` used unchecked arithmetic, so
/// `encoded_len(usize::MAX)` panicked in debug builds and wrapped in release.
#[test]
fn encoded_len_overflow() {
    assert_eq!(encoded_len(0), Some(0));
    assert_eq!(encoded_len(1), Some(2));
    assert_eq!(encoded_len(2), Some(3));
    let max_pairs = usize::MAX / 3;
    assert_eq!(encoded_len(max_pairs * 2), Some(max_pairs * 3));
    assert_eq!(encoded_len(max_pairs * 2 + 1), None);
    assert_eq!(encoded_len(max_pairs * 2 + 2), None);
    assert_eq!(encoded_len(usize::MAX - 1), None);
    assert_eq!(encoded_len(usize::MAX), None);
    // Every slice length (at most `isize::MAX`) fits.
    assert!(encoded_len(isize::MAX as usize).is_some());
    // The estimate never overflows.
    assert_eq!(decoded_len_estimate(usize::MAX), usize::MAX / 3 * 2);
}

/// Section 6: "FGW" is 65535, "GGW" is 65536 and MUST be rejected.
#[test]
fn section_6_triplet_range() {
    assert_eq!(d("FGW").unwrap(), [0xFF, 0xFF]);
    assert_eq!(e(&[0xFF, 0xFF]), "FGW");
    assert_eq!(
        ek(d("GGW")),
        (ErrorKind::TripletOutOfRange { value: 65536 }, 0)
    );
    assert_eq!(
        ek(d("BB8:::")),
        (
            ErrorKind::TripletOutOfRange {
                value: 44 * (1 + 45 + 2025)
            },
            3
        )
    );
}

/// Section 6: characters outside Table 1 MUST be rejected.
#[test]
fn section_6_non_alphabet_rejected() {
    let cases: &[(&[u8], usize, Option<char>)] = &[
        (b"bb8", 0, Some('b')),
        (b"BB8\n", 3, Some('\n')),
        (b"BB8 0=", 5, Some('=')),
        (b"\0", 0, Some('\0')),
        ("BB8é".as_bytes(), 3, Some('é')),
        ("BB8😀".as_bytes(), 3, Some('😀')),
        (b"BB8\xff", 3, None),
        (b"BB\xe9", 2, None),
        (b"BB\xe9B", 2, None),
        (b"BB\xf0\x9f\x98", 2, None),
    ];
    for &(input, position, character) in cases {
        assert_eq!(
            ek(d(input)),
            (ErrorKind::InvalidCharacter { character }, position),
            "{input:?}"
        );
    }
}

/// `NonAlphabet::Skip` relaxes only the Section 6 character rule: the
/// remaining symbols are grouped as usual and the group checks still apply.
#[test]
fn skipping_non_alphabet_characters() {
    let skip = Options::rfc9285().with_non_alphabet(NonAlphabet::Skip);
    let d = |s: &[u8]| decode_all(s, &skip);
    assert_eq!(d("%69 VD92\nEX0".as_bytes()).unwrap(), b"Hello!!");
    assert_eq!(d(b"B\r\nB8\xff").unwrap(), b"AB");
    assert_eq!(d(b"BB\xff8").unwrap(), b"AB");
    assert_eq!(d("bb~".as_bytes()).unwrap(), b"");
    assert_eq!(d("B😀B日8".as_bytes()).unwrap(), b"AB");
    // Groups span the skipped characters; positions are input offsets.
    assert_eq!(ek(d(b"BB8\nA")), (ErrorKind::DanglingSymbol, 4));
    assert_eq!(
        ek(d(b"G\tGW")),
        (ErrorKind::TripletOutOfRange { value: 65536 }, 0)
    );
    assert_eq!(
        ek(d(b"x::")),
        (ErrorKind::PairOutOfRange { value: 2024 }, 1)
    );
}

/// Section 4 (a byte is two digits, `a = c + 45 d`) and Section 6 ("care
/// must be taken if the number of characters to decode are not evenly
/// divisible by 3").
#[test]
fn section_4_and_6_trailing_groups() {
    assert_eq!(d("U5").unwrap(), [0xFF]);
    assert_eq!(ek(d("V5")), (ErrorKind::PairOutOfRange { value: 256 }, 0));
    assert_eq!(
        ek(d("BB8::")),
        (ErrorKind::PairOutOfRange { value: 2024 }, 3)
    );
    assert_eq!(ek(d("A")), (ErrorKind::DanglingSymbol, 0));
    assert_eq!(ek(d("BB8A")), (ErrorKind::DanglingSymbol, 3));
    assert_eq!(d("").unwrap(), b"");
}

/// Every pair value: 0..=255 decode, 256.. are rejected.
#[test]
fn every_pair() {
    let a = Alphabet::RFC9285;
    for c in 0..45u8 {
        for dd in 0..45u8 {
            let s: String = [a.symbol(c), a.symbol(dd)].iter().collect();
            let n = u32::from(c) + 45 * u32::from(dd);
            match decode(&s) {
                Ok(v) => {
                    assert!(n <= 255);
                    assert_eq!(v, [n as u8]);
                    assert_eq!(encode(&v), s);
                }
                Err(e) => {
                    assert!(n > 255);
                    assert_eq!(
                        (e.kind(), e.position()),
                        (ErrorKind::PairOutOfRange { value: n }, 0)
                    );
                }
            }
        }
    }
}

/// Every 16-bit value round-trips; every triplet above 65535 is rejected.
#[test]
fn every_triplet() {
    let mut buf = [0u8; 3];
    for n in 0..=0xFFFFu32 {
        let b = (n as u16).to_be_bytes();
        let len = utilify_base45::encode_to_slice(&b, &mut buf).unwrap();
        assert_eq!(len, 3);
        let mut out = [0u8; 2];
        assert_eq!(utilify_base45::decode_to_slice(&buf, &mut out), Ok(2));
        assert_eq!(out, b);
    }
    let a = Alphabet::RFC9285;
    for n in 0x10000..45u32 * 45 * 45 {
        let s: String = [n % 45, n / 45 % 45, n / 2025]
            .iter()
            .map(|&d| a.symbol(d as u8))
            .collect();
        let e = decode(&s).unwrap_err();
        assert_eq!(
            (e.kind(), e.position()),
            (ErrorKind::TripletOutOfRange { value: n }, 0)
        );
    }
}

/// Section 6: "proper handling of any octet value 0-255, including the NUL
/// character".
#[test]
fn section_6_all_octets() {
    let data: Vec<u8> = (0..=255u8).chain((0..=255u8).rev()).collect();
    assert_eq!(d(e(&data)).unwrap(), data);
    assert_eq!(e(&[0]), "00");
    assert_eq!(e(&[0, 0]), "000");
}

#[test]
fn error_display_and_position() {
    let e = decode("BB8GGW").unwrap_err();
    assert_eq!(e.position(), 3);
    assert!(e.to_string().contains("65536"));
    let e: Box<dyn std::error::Error + Send + Sync + 'static> = Box::new(decode("A").unwrap_err());
    assert!(e.to_string().contains("dangling"));
    let io: std::io::Error = decode("A").unwrap_err().into();
    assert_eq!(io.kind(), std::io::ErrorKind::InvalidData);
    let mut small = [0u8; 1];
    let io: std::io::Error = utilify_base45::decode_to_slice(b"BB8", &mut small)
        .unwrap_err()
        .into();
    assert_eq!(io.kind(), std::io::ErrorKind::InvalidInput);
}

/// Regression: reserving the widest-symbol upper bound must not exceed
/// `isize::MAX` (it panicked on 32-bit targets for large inputs with a
/// non-ASCII alphabet even though the real output fit). Appending to a
/// string near that limit is simulated by checking the encoder still works
/// with a multi-byte alphabet and existing contents.
#[test]
fn encode_into_reserve_stays_within_limits() {
    let symbols: String = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ $%*+-./😀".into();
    let alphabet = Alphabet::new(&symbols).expect("45 distinct symbols");
    let options = Options::rfc9285().with_alphabet(alphabet);
    let mut out = String::from("prefix:");
    options.encode_into(&[0u8; 1024], &mut out);
    assert!(out.starts_with("prefix:"));
    assert_eq!(out.len(), "prefix:".len() + 1536);
}

/// Partial output slices: what fits is written, and the error position is
/// the first input byte (encoding) or group (decoding) that did not fit.
#[test]
fn slice_output_too_small_positions() {
    let mut buf = [0u8; 7];
    let err = utilify_base45::encode_to_slice(b"Hello!!", &mut buf).unwrap_err();
    assert_eq!((err.kind(), err.position()), (ErrorKind::OutputTooSmall, 4));
    assert_eq!(&buf[..6], b"%69 VD");
    let mut out = [0u8; 3];
    let err = utilify_base45::decode_to_slice(b"%69 VD92EX0", &mut out).unwrap_err();
    assert_eq!((err.kind(), err.position()), (ErrorKind::OutputTooSmall, 3));
    let mut out = [0u8; 6];
    let err = utilify_base45::decode_to_slice(b"%69 VD92EX0", &mut out).unwrap_err();
    assert_eq!((err.kind(), err.position()), (ErrorKind::OutputTooSmall, 9));
    assert_eq!(utilify_base45::encode_to_slice(b"", &mut []), Ok(0));
    assert_eq!(utilify_base45::decode_to_slice(b"", &mut []), Ok(0));
}
