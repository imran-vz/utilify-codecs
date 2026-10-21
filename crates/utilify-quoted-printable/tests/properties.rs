//! Property tests: round trips, invariants of encoder output, no panics.
#![allow(clippy::panic, clippy::unwrap_used, missing_docs)]
#![cfg(feature = "std")]

use proptest::prelude::*;
use utilify_quoted_printable::{
    DecodeOptions, EncodeOptions, LineEnding, Mode, Strictness, decode, decode_q, decode_with,
    encode, encode_q, encode_with,
};

/// Bytes biased towards characters that matter to Quoted-Printable.
fn qp_bytes() -> impl Strategy<Value = Vec<u8>> {
    let byte = prop_oneof![
        4 => any::<u8>(),
        4 => prop::sample::select(b"aZ09 \t\r\n=._?\"!,".to_vec()),
        1 => prop::sample::select(vec![0x80u8, 0xBF, 0xC3, 0xE9, 0xF0]),
    ];
    prop::collection::vec(byte, 0..600)
}

/// Text mode writes CRLF for CRLF and bare LF.
fn canonical(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for (i, &b) in input.iter().enumerate() {
        if b == b'\n' && (i == 0 || input[i - 1] != b'\r') {
            out.push(b'\r');
        }
        out.push(b);
    }
    out
}

fn check_lines(encoded: &str, max: usize) {
    for line in encoded.split("\r\n") {
        assert!(line.len() <= max, "line too long: {line:?}");
        assert!(
            !line.ends_with([' ', '\t']),
            "trailing white space: {line:?}"
        );
        assert!(line.bytes().all(|b| b == b'\t' || (32..=126).contains(&b)));
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    #[test]
    fn binary_round_trip(input in qp_bytes(), len in 4usize..100) {
        let options = EncodeOptions::RFC2045.mode(Mode::Binary).line_length(len);
        let encoded = encode_with(&input, &options);
        check_lines(&encoded, len);
        // Binary mode only has soft line breaks.
        let lines: Vec<&str> = encoded.split("\r\n").collect();
        prop_assert!(lines[..lines.len() - 1].iter().all(|l| l.ends_with('=')));
        let options = if len <= 76 { DecodeOptions::STRICT } else { DecodeOptions::LENIENT };
        prop_assert_eq!(decode_with(encoded.as_bytes(), &options).unwrap(), input);
    }

    #[test]
    fn text_round_trip(input in qp_bytes()) {
        let encoded = encode(&input);
        check_lines(&encoded, 76);
        prop_assert_eq!(decode(encoded.as_bytes()).unwrap(), canonical(&input));
        prop_assert_eq!(decode_with(encoded.as_bytes(), &DecodeOptions::LENIENT).unwrap(), canonical(&input));
    }

    #[test]
    fn lf_round_trip(input in qp_bytes()) {
        let encoded = encode_with(&input, &EncodeOptions::RFC2045.line_ending(LineEnding::Lf));
        let options = DecodeOptions::LENIENT.line_ending(LineEnding::Lf);
        let expected: Vec<u8> = canonical(&input);
        let expected = String::from_utf8_lossy(&expected).replace("\r\n", "\n");
        let got = decode_with(encoded.as_bytes(), &options).unwrap();
        prop_assert_eq!(String::from_utf8_lossy(&got), expected);
    }

    #[test]
    fn q_round_trip(input in qp_bytes()) {
        let encoded = encode_q(&input);
        prop_assert!(encoded.bytes().all(|b| b.is_ascii_alphanumeric() || b"!*+-/=_".contains(&b)));
        prop_assert_eq!(decode_q(encoded.as_bytes(), Strictness::Strict).unwrap(), input.clone());
        // RFC 2047 §4.2 rule 1: lowercase hex digits are valid too.
        let lowered = lowercase_q_escapes(encoded.as_bytes());
        prop_assert_eq!(decode_q(&lowered, Strictness::Strict).unwrap(), input);
    }

    #[test]
    fn decoders_never_panic(input in prop::collection::vec(any::<u8>(), 0..400)) {
        let _ = decode(&input);
        prop_assert!(decode_with(&input, &DecodeOptions::LENIENT).is_ok());
        let _ = decode_q(&input, Strictness::Strict);
        prop_assert!(decode_q(&input, Strictness::Lenient).is_ok());
    }

    #[test]
    fn decoders_never_panic_qp_like(input in qp_bytes()) {
        // Whatever strict accepts, lenient decodes identically.
        if let Ok(strict) = decode(&input) {
            prop_assert_eq!(decode_with(&input, &DecodeOptions::LENIENT).unwrap(), strict);
        }
    }
}

/// Lowercases the two hex digits after every `=` in "Q" `encoded-text`.
fn lowercase_q_escapes(encoded: &[u8]) -> Vec<u8> {
    let mut out = encoded.to_vec();
    let mut i = 0;
    while i < out.len() {
        if out[i] == b'=' {
            out[i + 1].make_ascii_lowercase();
            out[i + 2].make_ascii_lowercase();
            i += 3;
        } else {
            i += 1;
        }
    }
    out
}
