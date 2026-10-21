//! RFC 2047 §4.2 "Q" encoding; vectors from §8 (encoded-text parts).
#![allow(clippy::panic, clippy::unwrap_used, missing_docs)]
#![cfg(feature = "alloc")]

use utilify_quoted_printable::{Error, Strictness, decode_q, encode_q};

const EXAMPLES: &[(&[u8], &str)] = &[
    (b"Keith Moore", "Keith_Moore"),
    (b"Keld J\xF8rn Simonsen", "Keld_J=F8rn_Simonsen"),
    (b"Andr\xE9", "Andr=E9"),
    (b"Olle J\xE4rnefors", "Olle_J=E4rnefors"),
    (b"Patrik F\xE4ltstr\xF6m", "Patrik_F=E4ltstr=F6m"),
    (b"a", "a"),
    (b"b", "b"),
];

#[test]
fn section8_examples() {
    for &(raw, encoded) in EXAMPLES {
        assert_eq!(encode_q(raw), encoded);
        assert_eq!(
            decode_q(encoded.as_bytes(), Strictness::Strict).unwrap(),
            raw
        );
        assert_eq!(
            decode_q(encoded.as_bytes(), Strictness::Lenient).unwrap(),
            raw
        );
    }
}

/// §4.2 rule 1 examples ("=" is "=3D", SPACE may be "=20") and rule 2.
#[test]
fn rules() {
    assert_eq!(encode_q(b"="), "=3D");
    assert_eq!(decode_q(b"=20", Strictness::Strict).unwrap(), b" ");
    assert_eq!(decode_q(b"_", Strictness::Strict).unwrap(), b" ");
    assert_eq!(encode_q(b" _?\t"), "_=5F=3F=09");
    // §5 (3): only letters, digits, ! * + - / literal.
    assert_eq!(encode_q(b"a!*+-/z()\"<>.,"), "a!*+-/z=28=29=22=3C=3E=2E=2C");
    // Rule 3: SPACE, TAB, "?" never literal.
    assert_eq!(
        decode_q(b"a b", Strictness::Strict),
        Err(Error::InvalidCharacter {
            position: 1,
            byte: b' '
        })
    );
    assert_eq!(
        decode_q(b"a?", Strictness::Strict),
        Err(Error::InvalidCharacter {
            position: 1,
            byte: b'?'
        })
    );
    assert_eq!(
        decode_q(b"\xE9", Strictness::Strict),
        Err(Error::InvalidCharacter {
            position: 0,
            byte: 0xE9
        })
    );
    // Rule 1 only says uppercase "should be used" for hex digits, so strict
    // Q decoding accepts lowercase (unlike RFC 2045's `hex-octet`).
    assert_eq!(decode_q(b"=e9", Strictness::Strict).unwrap(), b"\xE9");
    assert_eq!(decode_q(b"=E9", Strictness::Strict).unwrap(), b"\xE9");
    assert_eq!(
        decode_q(b"Andr=e9_=aB=Cd", Strictness::Strict).unwrap(),
        b"Andr\xE9 \xAB\xCD"
    );
    assert_eq!(
        decode_q(b"=g9", Strictness::Strict),
        Err(Error::InvalidEscape { position: 0 })
    );
    assert_eq!(
        decode_q(b"a=e", Strictness::Strict),
        Err(Error::InvalidEscape { position: 1 })
    );
    assert_eq!(
        decode_q(b"=", Strictness::Strict),
        Err(Error::InvalidEscape { position: 0 })
    );
    assert_eq!(
        decode_q(b"=e9 =x?", Strictness::Lenient).unwrap(),
        b"\xE9 =x?"
    );
}

/// §5: the literal set depends on where the encoded-word appears; §4.2
/// rule 3 excludes "=", "?" and "_" everywhere.
#[test]
fn section5_placements() {
    use utilify_quoted_printable::{QPlacement, encode_q_into, encode_q_with};
    let printable: Vec<u8> = (33u8..=126).collect();
    for placement in [QPlacement::Text, QPlacement::Comment, QPlacement::Phrase] {
        let encoded = encode_q_with(&printable, placement);
        assert_eq!(
            decode_q(encoded.as_bytes(), Strictness::Strict).unwrap(),
            printable
        );
        for forbidden in ["?", "_", " "] {
            assert!(!encoded.contains(forbidden), "{placement:?}: {encoded}");
        }
    }
    let literal = |placement, byte: u8| encode_q_with(&[byte], placement).len() == 1;
    for byte in 33u8..=126 {
        let rule3 = !matches!(byte, b'=' | b'?' | b'_');
        assert_eq!(literal(QPlacement::Text, byte), rule3, "{byte}");
        assert_eq!(
            literal(QPlacement::Comment, byte),
            rule3 && !matches!(byte, b'(' | b')' | b'\\'),
            "{byte}"
        );
        assert_eq!(
            literal(QPlacement::Phrase, byte),
            byte.is_ascii_alphanumeric() || b"!*+-/".contains(&byte),
            "{byte}"
        );
    }
    assert_eq!(QPlacement::default(), QPlacement::Phrase);
    assert_eq!(encode_q_with(b"a b", QPlacement::Text), "a_b");
    let mut out = String::from("=?UTF-8?Q?");
    encode_q_into("¿Qué?".as_bytes(), QPlacement::Text, &mut out);
    out.push_str("?=");
    assert_eq!(out, "=?UTF-8?Q?=C2=BFQu=C3=A9=3F?=");
}

#[test]
fn decode_q_into_appends() {
    use utilify_quoted_printable::decode_q_into;
    let mut out = b"x".to_vec();
    decode_q_into(b"a_=41", Strictness::Strict, &mut out).unwrap();
    assert_eq!(out, b"xa A");
    assert_eq!(
        decode_q_into(b"=4", Strictness::Strict, &mut out),
        Err(Error::InvalidEscape { position: 0 })
    );
}
