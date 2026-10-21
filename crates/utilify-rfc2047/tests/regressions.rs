//! Inputs found by fuzzing (`fuzz/artifacts/`), kept as regression tests.
#![cfg(feature = "codepages")]
#![allow(clippy::unwrap_used, missing_docs)]

use utilify_rfc2047::{Charset, EncodeMode, EncodeOptions, Encoder, ErrorKind, decode};

/// round_trip crash-2cbbd259: ESC in text for ISO-2022-JP produced a word
/// that did not decode. ESC is unencodable there (RFC 1468; utilify-codepages rejects it).
#[test]
fn iso_2022_jp_rejects_escape() {
    let cs = Charset::from_name("ISO-2022-JP").unwrap();
    let encoder = Encoder::new(cs).with_options(
        EncodeOptions::new()
            .with_folding(true)
            .with_mode(EncodeMode::Always),
    );
    let text = "0\0\0Β\u{1b}$$$$-\0\u{7}";
    let e = encoder.encode(text).unwrap_err();
    assert_eq!(
        (e.kind(), e.offset()),
        (
            ErrorKind::Unencodable {
                character: '\u{1b}'
            },
            5
        )
    );
    let ok = encoder.encode("0\0\0Β$$$$-\0\u{7}").unwrap();
    assert_eq!(decode(&ok).unwrap(), "0\0\0Β$$$$-\0\u{7}");
}

/// Long runs without white space full of `=?` must not make decoding
/// quadratic (each byte is scanned a bounded number of times).
#[test]
fn linear_on_pathological_input() {
    use utilify_rfc2047::{DecodeOptions, decode_with};
    let start = std::time::Instant::now();
    for unit in ["=?", "=?a?", "=?a?b?", "=?a?b?c", "=?a?Q?a?=x", "?=?="] {
        let input = unit.repeat(400_000 / unit.len());
        let _ = decode_with(input.as_bytes(), &DecodeOptions::LENIENT);
        let _ = decode_with(input.as_bytes(), &DecodeOptions::STRICT);
    }
    assert!(start.elapsed().as_secs() < 20, "took {:?}", start.elapsed());
}

/// decode crash-2c660990: `ESC $ @ ESC ( B` is an empty double-byte
/// segment, invalid in RFC 1468 (`double-byte-segment = double-byte-seq
/// 1*( one-of-94 one-of-94 )`): strict decoding rejects it; lenient decoding
/// (code page 50220) writes U+FFFD.
#[test]
fn iso_2022_jp_empty_designation() {
    use utilify_rfc2047::{DecodeOptions, decode_with};
    let input = b"=?ISO-2022-JP?Q?=1B$@=1B(B?=";
    let e = decode(input).unwrap_err();
    assert_eq!((e.kind(), e.offset()), (ErrorKind::Undecodable, 0));
    assert_eq!(
        decode_with(input, &DecodeOptions::LENIENT).unwrap(),
        "\u{FFFD}"
    );
}
