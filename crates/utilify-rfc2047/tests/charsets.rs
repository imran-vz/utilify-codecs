//! The IANA charset table: every mapped code page exists, names resolve.
#![cfg(feature = "codepages")]
#![allow(clippy::unwrap_used, clippy::panic, missing_docs)]

use utilify_codepages::CodePage;
use utilify_rfc2047::{Charset, CharsetError};

#[test]
fn every_charset_has_a_code_page() {
    assert_eq!(Charset::all().len(), 112);
    for cs in Charset::all() {
        assert!(CodePage::new(cs.code_page()).is_some(), "{cs:?}");
        assert_eq!(Charset::from_name(cs.mime_name()), Some(cs));
        assert_eq!(
            Charset::from_name(&cs.name().to_ascii_uppercase()),
            Some(cs)
        );
        // A simple ASCII letter round-trips everywhere except EBCDIC-free
        // checks: decoding what we encode gives the text back.
        let bytes = cs.encode("A").unwrap();
        assert_eq!(cs.decode(&bytes).unwrap(), "A", "{cs:?}");
    }
}

#[test]
fn registry_names_and_aliases() {
    for (name, cp) in [
        ("US-ASCII", 20127),
        ("ANSI_X3.4-1968", 20127),
        ("iso-ir-100", 28591),
        ("l2", 28592),
        ("ISO_8859-15", 28605),
        ("latin10", 28606),
        ("csISOLatinHebrew", 28598),
        ("ISO-8859-8-I", 38598),
        ("ISO-8859-11", 28601),
        ("utf-8", 65001),
        ("UTF-7", 65000),
        ("UTF-16LE", 1200),
        ("UTF-16", 1201),
        ("UTF-32LE", 12000),
        ("shift_jis", 932),
        ("MS_Kanji", 932),
        ("Windows-31J", 932),
        ("EUC-JP", 51932),
        ("ISO-2022-JP", 50220),
        ("euc-kr", 949),
        ("ks_c_5601-1987", 949),
        ("Shift_JIS", 932),
        ("ISO-2022-KR", 50225),
        ("gb2312", 936),
        ("GBK", 936),
        ("CP936", 936),
        ("GB18030", 54936),
        ("HZ-GB-2312", 52936),
        ("Big5", 950),
        ("koi8-r", 20866),
        ("KOI8-U", 21866),
        ("windows-1252", 1252),
        ("windows-874", 874),
        ("macintosh", 10000),
        ("cp037", 37),
        ("IBM437", 437),
        ("cp850", 850),
        ("866", 866),
        ("IBM01140", 1140),
        ("ebcdic-cp-us", 37),
    ] {
        assert_eq!(
            Charset::from_name(name).map(Charset::code_page),
            Some(cp),
            "{name}"
        );
    }
    for unknown in [
        "",
        "x-unknown",
        "utf8",
        "latin-1",
        "UTF-8 ",
        "Big5-HKSCS",
        "ISO-2022-JP-2",
        "unicode-1-1",
    ] {
        assert!(Charset::from_name(unknown).is_none(), "{unknown}");
    }
    assert_eq!(
        Charset::from_name("ISO_646.irv:1991").unwrap().mime_name(),
        "US-ASCII"
    );
    assert_eq!(
        Charset::from_name("T.61-8bit").unwrap().mime_name(),
        "iso-ir-103"
    );
}

#[test]
fn utf16_and_utf32_byte_order_marks() {
    let u16 = Charset::from_name("UTF-16").unwrap();
    assert_eq!(u16.decode(b"\x00a").unwrap(), "a");
    assert_eq!(u16.decode(b"\xFE\xFF\x00a").unwrap(), "a");
    assert_eq!(u16.decode(b"\xFF\xFEa\x00").unwrap(), "a");
    assert_eq!(u16.encode("\u{FEFF}a").unwrap(), b"\xFE\xFF\xFE\xFF\x00a");
    let u32 = Charset::from_name("UTF-32").unwrap();
    assert_eq!(u32.decode(b"\xFF\xFE\x00\x00a\x00\x00\x00").unwrap(), "a");
    assert_eq!(u32.decode(b"\x00\x00\x00a").unwrap(), "a");
}

#[test]
fn cjk_samples() {
    let decode =
        |name: &str, bytes: &[u8]| Charset::from_name(name).unwrap().decode(bytes).unwrap();
    assert_eq!(decode("Shift_JIS", b"\x83\x65\x83\x58\x83\x67"), "テスト");
    assert_eq!(decode("EUC-JP", b"\xA5\xC6\xA5\xB9\xA5\xC8"), "テスト");
    assert_eq!(decode("ISO-2022-JP", b"\x1B$B%F%9%H\x1B(B"), "テスト");
    assert_eq!(decode("GB2312", b"\xC4\xE3\xBA\xC3"), "你好");
    assert_eq!(decode("EUC-KR", b"\xC7\xD1\xB1\xDB"), "한글");
    assert_eq!(decode("Big5", b"\xA4\xA4\xA4\xE5"), "中文");
}

/// Shift_JIS, EUC-JP, GB2312 and EUC-KR are exactly their registered
/// repertoires: the number of two-byte characters is that of the coded
/// character sets (GB 2312: 7445; KS X 1001:1998: 8224 + the euro and
/// registered signs; JIS X 0208:1997: 6879, plus 63 JIS X 0201 katakana
/// after SS2 in EUC-JP).
#[test]
fn registered_repertoire_sizes() {
    for (name, expected) in [
        ("GB2312", 7445),
        ("EUC-KR", 8226),
        ("KS_C_5601-1987", 8226),
        ("Big5", 408 + 5401 + 7652),
        ("Shift_JIS", 6879),
        ("EUC-JP", 6879 + 63),
    ] {
        let cs = Charset::from_name(name).unwrap();
        let mut count = 0;
        for lead in 0x80..=0xFF_u8 {
            for trail in 0x40..=0xFF_u8 {
                if cs
                    .decode(&[lead, trail])
                    .is_ok_and(|s| s.chars().count() == 1)
                {
                    count += 1;
                }
            }
        }
        assert_eq!(count, expected, "{name}");
    }
}

/// Characters only the Windows pages define are not written under the
/// registered names (they would be falsely labelled), and are rejected
/// when decoding strictly; lenient decoding accepts them.
#[test]
fn windows_extension_sequences() {
    let cs = |name: &str| Charset::from_name(name).unwrap();
    for (name, page, character, bytes) in [
        ("GB2312", 936, '丂', &b"\x81\x40"[..]),
        ("GB2312", 936, '€', b"\x80"),
        ("GB2312", 936, 'ⅰ', b"\xA2\xA1"),
        ("EUC-KR", 949, '갂', b"\x81\x41"),
        ("KS_C_5601-1987", 949, '갂', b"\x81\x41"),
        ("Big5", 950, '碁', b"\xF9\xD6"),
        ("Big5", 950, '€', b"\xA3\xE1"),
        ("Shift_JIS", 932, '①', b"\x87\x40"),
        ("Shift_JIS", 932, 'ⅰ', b"\xFA\x40"),
        ("EUC-JP", 51932, '①', b"\xAD\xA1"),
    ] {
        let text = character.to_string();
        assert!(
            matches!(
                cs(name).encode(&text),
                Err(CharsetError::Unencodable { .. })
            ),
            "{name} {character}"
        );
        let windows =
            utilify_codepages::encode(page, &text, &utilify_codepages::Options::STRICT).unwrap();
        assert_eq!(windows, bytes, "{page}");
        assert!(cs(name).decode(bytes).is_err(), "{name}");
        // An ASCII trail byte is not part of the rejected sequence.
        let replaced = cs(name).decode_replacing(bytes).unwrap();
        assert!(replaced.starts_with('\u{FFFD}'), "{name}");
        assert_eq!(
            replaced.len(),
            3 + bytes[1..].iter().filter(|b| b.is_ascii()).count(),
            "{name}"
        );
        assert_eq!(cs(name).decode_lenient(bytes).unwrap(), text, "{name}");
    }
    // The Windows labels are the Windows pages in both modes.
    assert_eq!(cs("Windows-31J").encode("①").unwrap(), b"\x87\x40");
    assert_eq!(cs("GBK").encode("丂").unwrap(), b"\x81\x40");
    assert_eq!(cs("CP51932").encode("①").unwrap(), b"\xAD\xA1");
    assert_eq!(cs("GB2312").encode("中").unwrap(), b"\xD6\xD0");
    assert_eq!(cs("Big5").encode("中").unwrap(), b"\xA4\xA4");
    assert_eq!(cs("Shift_JIS").encode("ｱ").unwrap(), b"\xB1");
    assert_eq!(cs("EUC-JP").encode("ｱ").unwrap(), b"\x8E\xB1");
}

/// Strict Japanese charsets use the JIS mappings (unicode.org JIS0208.TXT,
/// JIS0212.TXT); lenient decoding uses the Windows code pages'. The cells
/// where they differ are exactly the known Microsoft-vs-JIS ones.
#[test]
fn jis_mappings() {
    let cs = |name: &str| Charset::from_name(name).unwrap();
    let sjis = cs("Shift_JIS");
    let mut differ = Vec::new();
    for lead in (0x81..=0x9F_u8).chain(0xE0..=0xEF) {
        for trail in (0x40..=0x7E_u8).chain(0x80..=0xFC) {
            let bytes = [lead, trail];
            if let Ok(strict) = sjis.decode(&bytes) {
                let lenient = sjis.decode_lenient(&bytes).unwrap();
                if strict != lenient {
                    differ.push((
                        u16::from_be_bytes(bytes),
                        strict.chars().next().unwrap(),
                        lenient.chars().next().unwrap(),
                    ));
                }
            }
        }
    }
    assert_eq!(
        differ,
        [
            (0x815F, '\u{5C}', '\u{FF3C}'),   // 1-32 REVERSE SOLIDUS
            (0x8160, '\u{301C}', '\u{FF5E}'), // 1-33 WAVE DASH
            (0x8161, '\u{2016}', '\u{2225}'), // 1-34 DOUBLE VERTICAL LINE
            (0x817C, '\u{2212}', '\u{FF0D}'), // 1-61 MINUS SIGN
            (0x8191, '\u{A2}', '\u{FFE0}'),   // 1-81 CENT SIGN
            (0x8192, '\u{A3}', '\u{FFE1}'),   // 1-82 POUND SIGN
            (0x81CA, '\u{AC}', '\u{FFE2}'),   // 2-44 NOT SIGN
        ]
    );
    // The same cells in EUC-JP and ISO-2022-JP.
    assert_eq!(cs("EUC-JP").decode(b"\xA1\xC1").unwrap(), "\u{301C}");
    assert_eq!(
        cs("EUC-JP").decode_lenient(b"\xA1\xC1").unwrap(),
        "\u{FF5E}"
    );
    let jis = cs("ISO-2022-JP");
    assert_eq!(jis.decode(b"\x1B$B!A\x1B(B").unwrap(), "\u{301C}");
    assert_eq!(jis.decode_lenient(b"\x1B$B!A\x1B(B").unwrap(), "\u{FF5E}");
    // Encoders: the JIS characters, not Windows'.
    for name in ["Shift_JIS", "EUC-JP", "ISO-2022-JP"] {
        cs(name)
            .encode("\u{301C}\u{2016}\u{2212}\u{A2}\u{A3}\u{AC}")
            .unwrap();
        for c in [
            '\u{FF5E}', '\u{2225}', '\u{FF0D}', '\u{FFE0}', '\u{FFE1}', '\u{FFE2}',
        ] {
            assert!(cs(name).encode(&c.to_string()).is_err(), "{name} {c}");
        }
    }
    assert_eq!(cs("Shift_JIS").encode("\u{301C}").unwrap(), b"\x81\x60");
    assert_eq!(cs("Windows-31J").encode("\u{FF5E}").unwrap(), b"\x81\x60");
    assert_eq!(
        cs("ISO-2022-JP").encode("a\u{301C}¥b").unwrap(),
        b"a\x1B$B!A\x1B(J\x5C\x1B(Bb"
    );
    assert_eq!(
        cs("ISO-2022-JP").decode(b"\x1B(J\x5C\x7E\x1B(B").unwrap(),
        "¥\u{203E}"
    );
    // JIS X 0212 (EUC-JP SS3): 0x2237 is TILDE in JIS0212.TXT.
    assert_eq!(cs("EUC-JP").decode(b"\x8F\xA2\xB7").unwrap(), "~");
    assert_eq!(cs("EUC-JP").encode("丂").unwrap(), b"\x8F\xB0\xA1");
    // Halfwidth katakana are not part of ISO-2022-JP (RFC 1468).
    assert!(cs("ISO-2022-JP").encode("ｱ").is_err());
}

/// Error recovery: a byte that cannot start a character is rejected
/// alone, so the next character survives.
#[test]
fn error_recovery() {
    let cs = |name: &str| Charset::from_name(name).unwrap();
    for (name, bytes, expected) in [
        ("GB2312", &b"\xFF\xD6\xD0"[..], "\u{FFFD}中"),
        ("EUC-KR", b"\xFF\xB0\xA1", "\u{FFFD}가"),
        ("Big5", b"\xFF\xA4\xA4", "\u{FFFD}中"),
        ("Shift_JIS", b"\xFD\x82\xA0", "\u{FFFD}あ"),
        ("EUC-JP", b"\xFF\xA4\xA2", "\u{FFFD}あ"),
    ] {
        assert_eq!(
            cs(name).decode_replacing(bytes).unwrap(),
            expected,
            "{name}"
        );
        // Lenient: the Windows page's own recovery (51932 maps 0xFF to a
        // private-use character).
        let lenient = cs(name).decode_lenient(bytes).unwrap();
        assert!(lenient.ends_with(&expected[3..]), "{name} {lenient:?}");
    }
    // A valid lead byte with an ASCII trail: only the lead is rejected
    // (in GBK, lenient, the pair is a character).
    assert_eq!(
        cs("GB2312").decode_replacing(b"\xD6A").unwrap(),
        "\u{FFFD}A"
    );
    assert_eq!(cs("GB2312").decode_lenient(b"\xD6A").unwrap(), "諥");
    assert!(matches!(
        cs("GB2312").decode(b"\xFF\xD6\xD0"),
        Err(CharsetError::Undecodable {
            position: 0,
            length: 1,
            ..
        })
    ));
}

/// ISO-10646-UCS-2 has no surrogates: nothing above U+FFFF.
#[test]
fn ucs2() {
    let ucs2 = Charset::from_name("ISO-10646-UCS-2").unwrap();
    assert_eq!(ucs2.encode("é€").unwrap(), b"\x00\xE9\x20\xAC");
    assert!(matches!(
        ucs2.encode("a😀"),
        Err(CharsetError::Unencodable {
            character: '😀',
            position: 1,
            ..
        })
    ));
    assert_eq!(ucs2.decode(b"\x00a").unwrap(), "a");
    assert!(matches!(
        ucs2.decode(b"\x00a\xD8\x3D\xDE\x00"),
        Err(CharsetError::Undecodable {
            position: 2,
            length: 2,
            ..
        })
    ));
    assert!(ucs2.decode(b"\x00").is_err());
    assert_eq!(
        ucs2.decode_replacing(b"\xD8\x3D\xDE\x00").unwrap(),
        "\u{FFFD}\u{FFFD}"
    );
    // Lenient decoding reads mislabelled UTF-16.
    assert_eq!(ucs2.decode_lenient(b"\xD8\x3D\xDE\x00").unwrap(), "😀");
    let utf16 = Charset::from_name("UTF-16BE").unwrap();
    assert_eq!(utf16.encode("😀").unwrap(), b"\xD8\x3D\xDE\x00");
}

/// Every sequence a restricted charset accepts decodes to text that
/// encodes back to a sequence decoding to the same text (decode → encode →
/// decode), exhaustively.
#[test]
fn every_accepted_cell_round_trips() {
    let mut sequences: Vec<Vec<u8>> = Vec::new();
    for a in 0..=0xFF_u8 {
        sequences.push(vec![a]);
        for b in 0..=0xFF_u8 {
            sequences.push(vec![a, b]);
        }
    }
    for b in 0xA1..=0xFE_u8 {
        for c in 0xA1..=0xFE_u8 {
            sequences.push(vec![0x8F, b, c]);
        }
    }
    let mut iso_2022_jp: Vec<Vec<u8>> = Vec::new();
    for a in 0x21..=0x7E_u8 {
        for b in 0x21..=0x7E_u8 {
            iso_2022_jp.push(vec![0x1B, b'$', b'B', a, b, 0x1B, b'(', b'B']);
        }
    }
    for a in 0x20..0x7F_u8 {
        iso_2022_jp.push(vec![a]);
        iso_2022_jp.push(vec![0x1B, b'(', b'J', a, 0x1B, b'(', b'B']);
    }
    for (name, expected) in [
        ("GB2312", 7445 + 128),
        ("EUC-KR", 8226 + 128),
        ("KS_C_5601-1987", 8226 + 128),
        ("Big5", 13461 + 128),
        ("Shift_JIS", 6879 + 63 + 128),
        ("EUC-JP", 6879 + 63 + 6067 + 128),
        ("ISO-2022-JP", 6879 + 95 + 95),
    ] {
        let cs = Charset::from_name(name).unwrap();
        let inputs = if name == "ISO-2022-JP" {
            &iso_2022_jp
        } else {
            &sequences
        };
        let mut accepted = 0;
        let mut failures = Vec::new();
        for bytes in inputs {
            let Ok(text) = cs.decode(bytes) else {
                continue;
            };
            if text.chars().count() != 1 {
                continue; // a pair of single-byte characters
            }
            accepted += 1;
            let again = cs.encode(&text).ok().and_then(|enc| cs.decode(&enc).ok());
            if again.as_deref() != Some(text.as_str()) {
                failures.push((bytes.clone(), text));
            }
        }
        assert_eq!(failures, [], "{name}");
        assert_eq!(accepted, expected, "{name}");
    }
}

/// Strict Shift_JIS single bytes are JIS X 0201 Roman (IANA registration;
/// unicode.org SHIFTJIS.TXT: 0x5C YEN SIGN, 0x7E OVERLINE, 0x815F REVERSE
/// SOLIDUS, no TILDE); lenient and Windows-31J read ASCII.
#[test]
fn shift_jis_roman() {
    let sjis = Charset::from_name("Shift_JIS").unwrap();
    assert_eq!(sjis.decode(b"a\x5C\x7E").unwrap(), "a¥‾");
    assert_eq!(sjis.encode("a¥‾").unwrap(), b"a\x5C\x7E");
    assert_eq!(sjis.encode("\\").unwrap(), b"\x81\x5F");
    assert_eq!(sjis.decode(b"\x81\x5F").unwrap(), "\\");
    assert!(matches!(
        sjis.encode("a~"),
        Err(CharsetError::Unencodable {
            character: '~',
            position: 1,
            ..
        })
    ));
    assert_eq!(sjis.decode_lenient(b"\x5C\x7E").unwrap(), "\\~");
    let windows = Charset::from_name("Windows-31J").unwrap();
    assert_eq!(windows.decode(b"\x5C\x7E").unwrap(), "\\~");
    assert_eq!(windows.encode("\\~").unwrap(), b"\x5C\x7E");
    // EUC-JP and ISO-2022-JP (after ESC ( B) are ASCII.
    let euc = Charset::from_name("EUC-JP").unwrap();
    assert_eq!(euc.decode(b"\x5C\x7E").unwrap(), "\\~");
    // Big5 box drawings A2A4-A2A7 are written with their original cells,
    // not 950's extension duplicates F9F9, F9E9-F9EB.
    let big5 = Charset::from_name("Big5").unwrap();
    assert_eq!(
        big5.encode("═╞╪╡").unwrap(),
        b"\xA2\xA4\xA2\xA5\xA2\xA6\xA2\xA7"
    );
    assert_eq!(big5.encode("兀").unwrap(), b"\xA4\x61");
}

/// RFC 1468 "Formal Syntax", production by production (strict).
#[test]
fn iso_2022_jp_formal_syntax() {
    let jis = Charset::from_name("ISO-2022-JP").unwrap();
    let ok: [(&[u8], &str); 9] = [
        // *single-byte-char: plain ASCII, starting in ASCII.
        (b"abc", "abc"),
        (b"", ""),
        // single-byte-segment / double-byte-segment, final single-byte-seq.
        (b"a\x1B$B$\"\x1B(Bb", "aあb"),
        (b"\x1B$@$\"\x1B(B", "あ"),
        // Redundant designations, each with characters.
        (b"\x1B(Ba\x1B(Bb", "ab"),
        (b"\x1B$B$\"\x1B$B$$\x1B(B", "あい"),
        // ESC ( J: JIS X 0201 Roman, then back to ASCII.
        (b"\x1B(J\x5C\x7E\x1B(B", "¥‾"),
        // A final single-byte-seq may be empty.
        (b"a\x1B(B", "a"),
        // Bare CR and LF are single-byte-chars.
        (b"a\rb\nc", "a\rb\nc"),
    ];
    for (bytes, text) in ok {
        assert_eq!(jis.decode(bytes).unwrap(), text, "{bytes:02X?}");
    }
    let bad: [(&[u8], usize); 9] = [
        // Empty double-byte segments.
        (b"\x1B$@\x1B(B", 0),
        (b"a\x1B$B\x1B(B", 1),
        (b"\x1B$B", 0),
        // Empty single-byte segment before another escape sequence.
        (b"\x1B(J\x1B$B$\"\x1B(B", 0),
        (b"\x1B(B\x1B(B", 0),
        // Not one-of-94 in a double-byte segment (line breaks, SPACE, odd).
        (b"\x1B$B$\"\r\n\x1B(B", 5),
        (b"\x1B$B \x1B(B", 3),
        // SO, SI, 8-bit bytes, unknown escape sequences.
        (b"a\x0Eb", 1),
        (b"\x1B$(Da", 0),
    ];
    for (bytes, position) in bad {
        assert!(
            matches!(
                jis.decode(bytes),
                Err(CharsetError::Undecodable { position: p, .. }) if p == position
            ),
            "{bytes:02X?}: {:?}",
            jis.decode(bytes)
        );
        // Lenient (code page 50220) recovers.
        jis.decode_lenient(bytes).unwrap();
    }
    // The encoder never writes an empty segment or a redundant switch.
    let enc = jis.encode("aあ¥b‾いc").unwrap();
    assert_eq!(enc, b"a\x1B$B$\"\x1B(J\x5C\x1B(Bb\x1B(J\x7E\x1B$B$$\x1B(Bc");
    assert!(!enc.windows(4).any(|w| w[0] == 0x1B && w[3] == 0x1B));
}

/// Strict `Charset::decode` itself requires code-switching charsets to end
/// in ASCII (RFC 1468, RFC 1557, RFC 1843, RFC 2152; RFC 2047 §3), and
/// rejects from where the unterminated shift starts.
#[test]
fn stateful_charsets_end_in_ascii() {
    let cs = |name: &str| Charset::from_name(name).unwrap();
    for (name, bytes, position) in [
        ("ISO-2022-JP", &b"\x1B(J"[..], 0),
        ("ISO-2022-JP", b"\x1B(J\\", 0),
        ("ISO-2022-JP", b"\x1B$B$\"", 0),
        ("ISO-2022-JP", b"a\x1B$B$\"\x1B(Jb", 1),
        ("CP50220", b"a\x1B$B$\"", 1),
        ("ISO-2022-KR", b"\x1B$)C\x0E0!", 4),
        ("HZ-GB-2312", b"a~{VP", 1),
        ("UTF-7", b"a+AOk", 1),
        ("UNICODE-1-1-UTF-7", b"+AOk", 0),
    ] {
        let got = cs(name).decode(bytes);
        assert!(
            matches!(
                got,
                Err(CharsetError::Undecodable { position: p, length, .. })
                    if p == position && length == bytes.len() - position
            ),
            "{name} {bytes:02X?}: {got:?}"
        );
        let replaced = cs(name).decode_replacing(bytes).unwrap();
        assert!(replaced.ends_with('\u{FFFD}'), "{name}: {replaced:?}");
        // Lenient decoding does not check.
        cs(name).decode_lenient(bytes).unwrap();
    }
    for (name, bytes, text) in [
        ("ISO-2022-JP", &b"\x1B(J\\\x1B(B"[..], "¥"),
        ("ISO-2022-JP", b"\x1B$B$\"\x1B(B", "あ"),
        ("ISO-2022-KR", b"\x1B$)C\x0E0!\x0F", "가"),
        ("HZ-GB-2312", b"a~{VP~}", "a中"),
        ("HZ-GB-2312", b"a~~{", "a~{"),
        ("UTF-7", b"a+AOk-", "aé"),
        ("UTF-7", b"a+AOk.", "aé."),
        ("UTF-7", b"1 +- 1", "1 + 1"),
    ] {
        assert_eq!(cs(name).decode(bytes).unwrap(), text, "{name}");
    }
    // The encoders always end in ASCII.
    let samples = [
        "", "a", "あ", "aあ", "あa", "¥", "a¥", "가", "中", "é", "éa", "a+b", "~{",
    ];
    for name in [
        "ISO-2022-JP",
        "CP50220",
        "ISO-2022-KR",
        "HZ-GB-2312",
        "UTF-7",
        "UNICODE-1-1-UTF-7",
    ] {
        for text in samples {
            if let Ok(bytes) = cs(name).encode(text) {
                assert_eq!(
                    cs(name).decode(&bytes).as_deref(),
                    Ok(text),
                    "{name} {text:?} {bytes:02X?}"
                );
            }
        }
    }
}

/// Code page 51932 (lenient EUC-JP) has no JIS X 0212: SS3 sequences are
/// replaced, while strict decoding maps them.
#[test]
fn lenient_euc_jp_lacks_jis_x_0212() {
    let cs = Charset::from_name("EUC-JP").unwrap();
    assert_eq!(cs.decode(b"\x8F\xA2\xB7").unwrap(), "~");
    assert_eq!(
        cs.decode_lenient(b"\x8F\xA2\xB7").unwrap(),
        "\u{FFFD}\u{FFFD}"
    );
    assert_eq!(cs.decode(b"\x8F\xB0\xA1").unwrap(), "丂");
    assert_eq!(cs.decode_lenient(b"\x8F\xB0\xA1").unwrap(), "\u{FFFD}亜");
}
