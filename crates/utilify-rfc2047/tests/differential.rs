//! Lenient decoding with `CodePages` against encoding_rs (an independent
//! implementation of the WHATWG Encoding Standard, used black-box), on the
//! charsets whose MIME and WHATWG definitions agree, for random octets
//! inside encoded-words.
//!
//! Left out because the definitions differ: US-ASCII and ISO-8859-1
//! (windows-1252 in WHATWG), KOI8-U (KOI8-RU in WHATWG), Big5 (Big5-HKSCS
//! in WHATWG), GB2312 (GBK in WHATWG), the windows-125x and windows-874
//! pages (WHATWG maps their unassigned bytes to C1 controls, the Windows
//! code pages leave them unmapped: U+FFFD here), and the error recovery of
//! Shift_JIS, EUC-JP, GBK and UTF-16 (`utilify-codepages`' choice).
#![cfg(feature = "codepages")]
#![allow(clippy::unwrap_used, missing_docs)]

use utilify_rfc2047::{DecodeOptions, EncodeMode, EncodeOptions, Encoder, Encoding, decode_with};

const AGREEING: [&str; 21] = [
    "UTF-8",
    "KOI8-R",
    "ISO-8859-2",
    "ISO-8859-3",
    "ISO-8859-4",
    "ISO-8859-5",
    "ISO-8859-6",
    "ISO-8859-7",
    "ISO-8859-8",
    "ISO-8859-10",
    "ISO-8859-13",
    "ISO-8859-14",
    "ISO-8859-15",
    "ISO-8859-16",
    "windows-1256",
    "macintosh",
    "IBM866",
    "ISO-2022-JP",
    "GB18030",
    "EUC-KR",
    "UTF-16BE",
];

#[test]
fn lenient_matches_encoding_rs() {
    let mut seed = 0x2047_u64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let opts = DecodeOptions::LENIENT.with_join_adjacent(false);
    let mut cases = 0;
    for label in AGREEING {
        let whatwg = encoding_rs::Encoding::for_label(label.as_bytes()).unwrap();
        for _ in 0..2000 {
            // Even lengths, so that UTF-16 has no dangling byte (where the
            // two recover differently).
            let n = 2 * (next() % 6) as usize;
            let octets: Vec<u8> = (0..n).map(|_| next() as u8).collect();
            let mut word = format!("=?{label}?Q?");
            for b in &octets {
                word.push_str(&format!("={b:02X}"));
            }
            word.push_str("?=");
            let expected = whatwg.decode_without_bom_handling(&octets).0;
            let got = decode_with(&word, &opts).unwrap();
            if n == 0 {
                // Empty encoded-text is not a word; lenient keeps it.
                continue;
            }
            assert_eq!(got, expected, "{label} {octets:02X?}");
            cases += 1;
        }
    }
    assert!(cases > 30_000);
}

/// Words this crate encodes decode with encoding_rs to the same text.
#[test]
fn encoded_words_decode_with_encoding_rs() {
    let samples = [
        "Grüße",
        "Привет мир",
        "Καλημέρα",
        "日本語のテキスト",
        "한국어",
        "شكرا",
    ];
    for label in [
        "UTF-8",
        "ISO-8859-5",
        "ISO-8859-7",
        "KOI8-R",
        "ISO-2022-JP",
        "EUC-KR",
        "windows-1256",
        "GB18030",
    ] {
        let charset = utilify_rfc2047::Charset::from_name(label).unwrap();
        let whatwg = encoding_rs::Encoding::for_label(label.as_bytes()).unwrap();
        for text in samples {
            for encoding in [Encoding::B, Encoding::Q] {
                let encoder = Encoder::new(charset).with_options(
                    EncodeOptions::new()
                        .with_mode(EncodeMode::Always)
                        .with_encoding(encoding)
                        .with_folding(false),
                );
                let Ok(encoded) = encoder.encode(text) else {
                    continue;
                };
                let mut decoded = String::new();
                for word in encoded.split(' ') {
                    let w = utilify_rfc2047::EncodedWord::parse(word).unwrap();
                    decoded.push_str(
                        &whatwg
                            .decode_without_bom_handling(&w.decode_octets().unwrap())
                            .0,
                    );
                }
                assert_eq!(decoded, text, "{label} {encoding:?}");
            }
        }
    }
}
