//! Examples from the specifications, cited by section.
#![allow(clippy::panic, clippy::unwrap_used, missing_docs)]
#![cfg(feature = "std")]
// Needs every code page (the default features).
#![cfg(all(
    feature = "windows",
    feature = "oem",
    feature = "iso8859",
    feature = "ebcdic",
    feature = "mac",
    feature = "cjk",
    feature = "iscii",
    feature = "misc"
))]

use utilify_codepages::{CodePage, Error, OnError, Options, decode, encode};

const S: Options = Options::STRICT;

fn lossy() -> Options {
    Options::STRICT.with_on_error(OnError::Replace)
}

// ------------------------------------------------------------- RFC 2152

#[test]
fn rfc2152_utf7_examples() {
    // RFC 2152, "Rules for encoding" examples and "Use of Character Set UTF-7 Within MIME".
    let cases = [
        ("A\u{2262}\u{391}.", "A+ImIDkQ."),
        ("Hi Mom -\u{263A}-!", "Hi Mom -+Jjo--!"),
        ("\u{65E5}\u{672C}\u{8A9E}", "+ZeVnLIqe-"),
        ("Hi Mom \u{263A}!", "Hi Mom +Jjo-!"),
        ("Item 3 is \u{A3}1.", "Item 3 is +AKM-1."),
    ];
    for (text, utf7) in cases {
        assert_eq!(
            encode(65000, text, &S).unwrap(),
            utf7.as_bytes(),
            "{text:?}"
        );
        assert_eq!(decode(65000, utf7.as_bytes(), &S).unwrap(), text);
    }
    // Rule 2: "+-" is "+".
    assert_eq!(decode(65000, b"1 +- 1", &S).unwrap(), "1 + 1");
    assert_eq!(encode(65000, "a+b", &S).unwrap(), b"a+-b");
    // Characters outside Set D/O and rule 3 ("\" and "~") are shifted.
    assert_eq!(encode(65000, "~\\", &S).unwrap(), b"+AH4AXA-");
    // Supplementary characters are a surrogate pair inside one sequence.
    assert_eq!(encode(65000, "\u{1F600}", &S).unwrap(), b"+2D3eAA-");
    // Ill-formed: non-zero leftover bits, a lone surrogate, 8-bit bytes.
    assert!(decode(65000, b"+AOl-", &S).is_err());
    assert!(decode(65000, b"+2D0-", &S).is_err());
    assert!(decode(65000, b"\xE9", &S).is_err());
}

/// RFC 2152 Rule 2: "Surrogate pairs (UTF-16) are converted by treating
/// each half of the pair as a separate 16 bit quantity (i.e., no special
/// treatment)". The text is the sequence of 16-bit units of all shifted
/// sequences, so a pair whose halves are in two shifted sequences with
/// nothing between them (the first closed by the absorbed "-") is the
/// supplementary character.
#[test]
fn rfc2152_utf7_surrogate_pair_split_between_sequences() {
    // U+1F600 is D83D DE00: "+2D3eAA-" in one sequence; "2D0" and "3gA"
    // are the two units each with zero padding bits.
    assert_eq!(decode(65000, b"+2D0-+3gA-", &S).unwrap(), "\u{1F600}");
    assert_eq!(decode(65000, b"a+2D0-+3gA-b", &S).unwrap(), "a\u{1F600}b");
    // More units around the split: "\u{263A}" + high, low + "\u{263A}".
    assert_eq!(
        decode(65000, b"+JjrYPQ-+3gAmOg-", &S).unwrap(),
        "\u{263A}\u{1F600}\u{263A}"
    );
    // The encoder keeps a pair in one sequence.
    assert_eq!(encode(65000, "\u{1F600}", &S).unwrap(), b"+2D3eAA-");

    // Anything in between leaves the high surrogate ("2D0", offsets 1-3)
    // unpaired: a direct character, "+-", the end of the text, or a
    // sequence ended by a character other than "-".
    for bad in [
        &b"+2D0-x+3gA-"[..],
        b"+2D0-+-+3gA-",
        b"+2D0-",
        b"+2D0 +3gA-",
        b"+2D0-+AEE-",
    ] {
        assert_eq!(
            decode(65000, bad, &S),
            Err(Error::Undecodable {
                code_page: 65000,
                position: 1,
                length: 3
            }),
            "{bad:?}"
        );
    }
    assert_eq!(
        decode(65000, b"+2D0-x+3gA-", &lossy()).unwrap(),
        "\u{FFFD}x\u{FFFD}"
    );
    assert_eq!(decode(65000, b"+2D0-+-", &lossy()).unwrap(), "\u{FFFD}+");
    assert_eq!(decode(65000, b"+2D0-+AEE-", &lossy()).unwrap(), "\u{FFFD}A");
    // "+" followed by no base64 character: the surrogate, then the "+".
    assert_eq!(
        decode(65000, b"+2D0-+!", &lossy()).unwrap(),
        "\u{FFFD}\u{FFFD}!"
    );

    // "+2D3-" is ill-formed on its own (Rule 2: "If such discarded bits are
    // non-zero the sequence is ill-formed"): "3" carries D83D's last 4 bits
    // and the non-zero bits "11". Such a sequence does not pair either.
    assert_eq!(
        decode(65000, b"+2D3-+3gA-", &S),
        Err(Error::Undecodable {
            code_page: 65000,
            position: 1,
            length: 3
        })
    );
    assert_eq!(
        decode(65000, b"+2D3-+3gA-", &lossy()).unwrap(),
        "\u{FFFD}\u{FFFD}\u{FFFD}"
    );
    // A low surrogate first is not a pair.
    assert!(decode(65000, b"+3gA-+2D0-", &S).is_err());
}

// --------------------------------------------- Unicode §3.9 / RFC 3629

#[test]
fn utf8_maximal_subparts() {
    // The Unicode Standard, §3.9, "U+FFFD Substitution of Maximal Subparts" (Table 3-8).
    let bytes = [
        0x61, 0xF1, 0x80, 0x80, 0xE1, 0x80, 0xC2, 0x62, 0x80, 0x63, 0x80, 0xBF, 0x64,
    ];
    assert_eq!(
        decode(65001, &bytes, &lossy()).unwrap(),
        "a\u{FFFD}\u{FFFD}\u{FFFD}b\u{FFFD}c\u{FFFD}\u{FFFD}d"
    );
    assert_eq!(
        decode(65001, &bytes, &S),
        Err(Error::Undecodable {
            code_page: 65001,
            position: 1,
            length: 3
        })
    );
    // RFC 3629 §3: surrogates and overlong forms are invalid.
    assert!(decode(65001, b"\xED\xA0\x80", &S).is_err());
    assert!(decode(65001, b"\xC0\xAF", &S).is_err());
    assert_eq!(decode(65001, b"\xEF\xBB\xBFA", &S).unwrap(), "\u{FEFF}A");
}

#[test]
fn utf16_utf32() {
    assert_eq!(
        encode(1200, "A\u{1F600}", &S).unwrap(),
        [0x41, 0, 0x3D, 0xD8, 0x00, 0xDE]
    );
    assert_eq!(
        encode(1201, "A\u{1F600}", &S).unwrap(),
        [0, 0x41, 0xD8, 0x3D, 0xDE, 0x00]
    );
    assert_eq!(
        encode(12000, "\u{1F600}", &S).unwrap(),
        [0x00, 0xF6, 0x01, 0x00]
    );
    assert_eq!(
        encode(12001, "\u{1F600}", &S).unwrap(),
        [0x00, 0x01, 0xF6, 0x00]
    );
    assert!(decode(1200, &[0x3D, 0xD8], &S).is_err()); // lone high surrogate
    assert!(decode(1200, &[0x41], &S).is_err()); // odd length
    assert!(decode(12000, &[0, 0, 0x11, 0], &S).is_err()); // above U+10FFFF
    assert!(decode(12001, &[0, 0, 0xD8, 0], &S).is_err()); // surrogate
}

#[test]
fn us_ascii() {
    assert_eq!(decode(20127, b"Hi\x7F", &S).unwrap(), "Hi\u{7F}");
    assert!(decode(20127, b"\x80", &S).is_err());
    assert_eq!(encode(20127, "caf\u{E9}", &lossy()).unwrap(), b"caf?");
}

// ------------------------------------------------- WHATWG Encoding §10.2

#[test]
fn whatwg_gb18030() {
    // §10.2.1: 0x80 decodes to U+20AC; four-byte sequences use the ranges index.
    assert_eq!(decode(54936, &[0x80], &S).unwrap(), "\u{20AC}");
    assert_eq!(
        decode(54936, &[0x81, 0x30, 0x81, 0x30], &S).unwrap(),
        "\u{80}"
    );
    assert_eq!(
        decode(54936, &[0x90, 0x30, 0x81, 0x30], &S).unwrap(),
        "\u{10000}"
    );
    assert_eq!(
        decode(54936, &[0xE3, 0x32, 0x9A, 0x35], &S).unwrap(),
        "\u{10FFFF}"
    );
    assert_eq!(
        decode(54936, &[0x84, 0x31, 0xA4, 0x39], &S).unwrap(),
        "\u{FFFF}"
    );
    assert!(decode(54936, &[0x84, 0x31, 0xA5, 0x30], &S).is_err()); // pointer 39420: null
    // §10.2.2: U+E5E5 is an error; the side table; € through its index pointer.
    assert!(encode(54936, "\u{E5E5}", &S).is_err());
    assert_eq!(encode(54936, "\u{E78D}", &S).unwrap(), [0xA6, 0xD9]);
    assert_eq!(encode(54936, "\u{20AC}", &S).unwrap(), [0xA2, 0xE3]);
    assert_eq!(
        encode(54936, "\u{10000}", &S).unwrap(),
        [0x90, 0x30, 0x81, 0x30]
    );
    assert_eq!(
        encode(54936, "\u{E7C7}", &S).unwrap(),
        [0x81, 0x35, 0xF4, 0x37]
    );
    assert_eq!(encode(54936, "\u{3000}", &S).unwrap(), [0xA1, 0xA1]);
    assert_eq!(decode(54936, &[0xA3, 0xA0], &S).unwrap(), "\u{3000}");
    // An ASCII byte after a lead byte is not consumed.
    assert_eq!(
        decode(54936, &[0x81, 0x41 - 0x20, 0x42], &lossy()).unwrap(),
        "\u{FFFD}!B"
    );
}

// ------------------------------------- WHATWG §12.2 / RFC 1468 ISO-2022-JP

#[test]
fn iso_2022_jp() {
    // §12.2.2 note: U+00A5 encodes as ESC ( J 5C ESC ( B.
    assert_eq!(encode(50220, "\u{A5}", &S).unwrap(), b"\x1b(J\x5c\x1b(B");
    // ... and decoding that output twice concatenated gives U+00A5 U+FFFD U+00A5.
    assert_eq!(
        decode(50220, b"\x1b(J\x5c\x1b(B\x1b(J\x5c\x1b(B", &lossy()).unwrap(),
        "\u{A5}\u{FFFD}\u{A5}"
    );
    // RFC 1468: JIS X 0208 after ESC $ B, back to ASCII at the end.
    let jp = "\u{65E5}\u{672C}\u{8A9E}";
    let bytes = b"\x1b$BF|K\\8l\x1b(B";
    assert_eq!(encode(50220, jp, &S).unwrap(), bytes);
    assert_eq!(decode(50220, bytes, &S).unwrap(), jp);
    // RFC 1468: "the text must end in ASCII". The bytes from the last switch
    // away from ASCII to the end are rejected, unless explicitly accepted.
    let open = b"\x1b$@F|K\\8l";
    assert_eq!(
        decode(50220, open, &S),
        Err(Error::Undecodable {
            code_page: 50220,
            position: 0,
            length: 9
        })
    );
    assert_eq!(decode(50220, open, &lossy()).unwrap(), jp);
    let accept = S.with_accept_unterminated(true);
    assert_eq!(decode(50220, open, &accept).unwrap(), jp);
    assert_eq!(
        decode(50220, b"ok\x1b(J\x5c", &S),
        Err(Error::Undecodable {
            code_page: 50220,
            position: 2,
            length: 4
        })
    );
    assert_eq!(
        decode(50222, b"\x0e1", &S),
        Err(Error::Undecodable {
            code_page: 50222,
            position: 0,
            length: 2
        })
    );
    assert_eq!(decode(50222, b"\x0e1\x0f", &S).unwrap(), "\u{FF71}");
    // Halfwidth katakana: fullwidth (50220), ESC ( I (50221), SO/SI (50222).
    assert_eq!(encode(50220, "\u{FF71}", &S).unwrap(), b"\x1b$B%\x22\x1b(B");
    assert_eq!(encode(50221, "\u{FF71}", &S).unwrap(), b"\x1b(I1\x1b(B");
    assert_eq!(encode(50222, "\u{FF71}A", &S).unwrap(), b"\x0e1\x0fA");
    assert_eq!(decode(50221, b"\x1b(I1\x1b(B", &S).unwrap(), "\u{FF71}");
    assert_eq!(decode(50222, b"\x0e1\x0fA", &S).unwrap(), "\u{FF71}A");
    // §12.2.1: two escapes in a row with nothing between them are an error.
    assert!(decode(50220, b"\x1b$B\x1b(BA", &S).is_err());
    assert_eq!(decode(50220, b"\x1b(BA", &S).unwrap(), "A");
    // U+2212 MINUS SIGN has no code (JIS X 0208 1-29 is U+FF0D as CP932
    // maps it); it is not silently written as U+FF0D.
    assert!(encode(50220, "\u{2212}", &S).is_err());
    assert_eq!(encode(50220, "\u{FF0D}", &S).unwrap(), b"\x1b$B!]\x1b(B");
    assert!(encode(50220, "\u{1B}", &S).is_err());
}

// --------------------------------------------- RFC 1557 / RFC 1922 / RFC 1843

#[test]
fn iso_2022_kr() {
    // RFC 1557: designator, SO, KS C 5601 pairs (high bits cleared), SI.
    let text = "\u{D55C}\u{AE00} ok";
    let bytes = b"\x1b$)C\x0e\x47\x51\x31\x5b\x0f ok";
    assert_eq!(encode(50225, text, &S).unwrap(), bytes);
    assert_eq!(decode(50225, bytes, &S).unwrap(), text);
    assert_eq!(encode(50225, "plain", &S).unwrap(), b"plain");
    assert!(decode(50225, b"\x0e\x47\x51", &S).is_err()); // SO before the designator
}

#[test]
fn iso_2022_cn() {
    // RFC 1922 §1.2 example: "jiao huan" in GB 2312 then CNS 11643 plane 1.
    let bytes = b"\x1b$)A\x0e\x3d\x3b\x3b\x3b\x1b$)G\x47\x28\x5f\x50\x0f";
    assert_eq!(
        decode(50227, bytes, &lossy()).unwrap(),
        "\u{4EA4}\u{6362}\u{FFFD}\u{FFFD}"
    );
    assert_eq!(
        encode(50227, "\u{4EA4}\u{6362}", &S).unwrap(),
        b"\x1b$)A\x0e\x3d\x3b\x3b\x3b\x0f"
    );
    // The designation is repeated on every line.
    assert_eq!(
        encode(50227, "\u{4EA4}\n\u{4EA4}", &S).unwrap(),
        b"\x1b$)A\x0e\x3d\x3b\x0f\n\x1b$)A\x0e\x3d\x3b\x0f"
    );
}

#[test]
fn hz() {
    // RFC 1843 §4, examples 1 and 2.
    let text = "This sentence is in ASCII.\nThe next sentence is in GB.\u{5DF1}\u{6240}\u{4E0D}\u{6B32}\u{FF0C}\u{52FF}\u{65BD}\u{65BC}\u{4EBA}\u{3002}Bye.";
    let ex1 =
        b"This sentence is in ASCII.\nThe next sentence is in GB.~{<:Ky2;S{#,NpJ)l6HK!#~}Bye.";
    let ex2 = b"This sentence is in ASCII.\nThe next sentence is in GB.~{<:Ky2;S{#,~}~\n~{NpJ)l6HK!#~}Bye.";
    assert_eq!(decode(52936, ex1, &S).unwrap(), text);
    assert_eq!(decode(52936, ex2, &S).unwrap(), text);
    assert_eq!(encode(52936, text, &S).unwrap(), ex1);
    assert_eq!(encode(52936, "~", &S).unwrap(), b"~~");
    assert!(decode(52936, b"~x", &S).is_err());
}

// ------------------------------------------------------ IS 13194:1991

#[test]
fn iscii() {
    // §6.3: KA HALANT TA forms a conjunct; double halant is an explicit halant
    // (virama + ZWNJ), halant + nukta a soft halant (virama + ZWJ).
    assert_eq!(
        decode(57002, &[0xB3, 0xE8, 0xC2], &S).unwrap(),
        "\u{915}\u{94D}\u{924}"
    );
    assert_eq!(
        decode(57002, &[0xB3, 0xE8, 0xE8], &S).unwrap(),
        "\u{915}\u{94D}\u{200C}"
    );
    assert_eq!(
        decode(57002, &[0xB3, 0xE8, 0xE9], &S).unwrap(),
        "\u{915}\u{94D}\u{200D}"
    );
    assert_eq!(
        encode(57002, "\u{915}\u{94D}\u{200C}", &S).unwrap(),
        [0xB3, 0xE8, 0xE8]
    );
    // §6.5 Table 4: candrabindu + nukta is OM.
    assert_eq!(decode(57002, &[0xA1, 0xE9], &S).unwrap(), "\u{950}");
    assert_eq!(encode(57002, "\u{950}", &S).unwrap(), [0xA1, 0xE9]);
    // Same code in other scripts.
    assert_eq!(decode(57003, &[0xA4], &S).unwrap(), "\u{985}");
    assert_eq!(decode(57004, &[0xA4], &S).unwrap(), "\u{B85}");
    assert_eq!(decode(57010, &[0xA4], &S).unwrap(), "\u{A85}");
    // Annex E-2: ATR + script code switches until the end of the row.
    assert_eq!(
        decode(57002, &[0xA4, 0xEF, 0x43, 0xA4, b'\n', 0xA4], &S).unwrap(),
        "\u{905}\u{985}\n\u{905}"
    );
    assert_eq!(
        encode(57002, "\u{905}\u{985}", &S).unwrap(),
        [0xA4, 0xEF, 0x43, 0xA4]
    );
    assert_eq!(
        encode(57002, "\u{985}\n\u{905}", &S).unwrap(),
        [0xEF, 0x43, 0xA4, b'\n', 0xA4]
    );
    // Annex E-1 display attributes are skipped; EXT (Vedic) has no mapping.
    assert_eq!(decode(57002, &[0xEF, 0x21, 0xA4], &S).unwrap(), "\u{905}");
    assert!(decode(57002, &[0xF0, 0xB8], &S).is_err());
}

// ------------------------------------------- code page facts (mapping files)

#[test]
fn well_known_mappings() {
    assert_eq!(encode(1252, "\u{20AC}", &S).unwrap(), [0x80]);
    assert!(decode(1252, &[0x81], &S).is_err()); // CP1252.TXT: UNDEFINED
    assert_eq!(
        decode(437, &[0xB0, 0xB1, 0xB2], &S).unwrap(),
        "\u{2591}\u{2592}\u{2593}"
    );
    assert_eq!(decode(37, &[0xC1, 0x81, 0xF0], &S).unwrap(), "Aa0");
    assert_eq!(encode(1140, "\u{20AC}", &S).unwrap(), [0x9F]);
    assert_eq!(
        decode(10000, &[0xDB, 0xF0], &S).unwrap(),
        "\u{20AC}\u{F8FF}"
    );
    assert_eq!(decode(20866, &[0xC1, 0xC2], &S).unwrap(), "\u{430}\u{431}");
    assert_eq!(decode(28605, &[0xA4], &S).unwrap(), "\u{20AC}");
    assert_eq!(
        decode(936, &[0xD6, 0xD0, 0xCE, 0xC4], &S).unwrap(),
        "\u{4E2D}\u{6587}"
    );
    assert_eq!(decode(949, &[0xC7, 0xD1], &S).unwrap(), "\u{D55C}");
    assert_eq!(decode(950, &[0xA4, 0xA4], &S).unwrap(), "\u{4E2D}");
    assert_eq!(decode(51932, &[0xC6, 0xFC], &S).unwrap(), "\u{65E5}");
    assert_eq!(decode(1361, &[0x88, 0x61], &S).unwrap(), "\u{AC00}");
    assert_eq!(decode(20261, &[0xC2, 0x65], &S).unwrap(), "\u{E9}"); // T.61 non-spacing acute + e
    // A lead byte followed by an ASCII byte rejects only the lead byte.
    assert_eq!(decode(932, &[0x81, 0x20], &lossy()).unwrap(), "\u{FFFD} ");
    assert_eq!(
        decode(932, &[0x81], &S),
        Err(Error::Undecodable {
            code_page: 932,
            position: 0,
            length: 1
        })
    );
}

/// IBM CCSID tables from ICU's icu-data (`ibm-1133_P100-1997.ucm`,
/// `ibm-895_P100-1995.ucm`, `ibm-1132_P100-1998.ucm`).
#[test]
fn ibm_lao_and_japanese_latin() {
    // 1133: Lao on an ASCII base; 1132 is the EBCDIC Lao page.
    assert_eq!(
        decode(1133, b"Ab\xA1\xA2\xA3\xB1", &S).unwrap(),
        "Ab\u{E81}\u{E82}\u{E84}\u{E9D}"
    );
    assert_eq!(encode(1133, "\u{E81}", &S).unwrap(), [0xA1]);
    assert!(decode(1133, &[0xA0], &S).is_err());
    // IBM's one decode-only (|3) entry: 0xDF reads as U+006B, which encodes as 0x6B.
    assert_eq!(decode(1133, &[0xDF], &S).unwrap(), "k");
    assert_eq!(encode(1133, "k", &S).unwrap(), b"k");
    assert_eq!(decode(1132, &[0xC1, 0x42], &S).unwrap(), "A\u{E81}");
    assert_eq!(
        CodePage::new(1132).unwrap().family(),
        utilify_codepages::Family::Ebcdic
    );

    // 895: JIS X 0201 Roman (ISO 646-JP), 7 bits: YEN SIGN at 0x5C and
    // OVERLINE at 0x7E; "\\" and "~" are not in the set.
    assert_eq!(decode(895, b"A\x5C\x7E", &S).unwrap(), "A\u{A5}\u{203E}");
    assert_eq!(encode(895, "\u{A5}\u{203E}", &S).unwrap(), [0x5C, 0x7E]);
    assert!(encode(895, "\\", &S).is_err());
    assert!(encode(895, "~", &S).is_err());
    assert!(decode(895, &[0x80], &S).is_err());
}

#[test]
fn errors_and_replacement() {
    let cp = CodePage::new(1252).unwrap();
    assert_eq!(
        cp.encode("ab\u{416}", &S),
        Err(Error::Unencodable {
            code_page: 1252,
            character: '\u{416}',
            position: 2
        })
    );
    assert_eq!(&*cp.encode("\u{416}", &lossy()).unwrap(), b"?");
    assert_eq!(
        &*cp.encode("\u{416}", &S.with_on_error(OnError::ReplaceWith('*')))
            .unwrap(),
        b"*"
    );
    assert_eq!(
        cp.encode("\u{416}", &S.with_on_error(OnError::ReplaceWith('\u{417}'))),
        Err(Error::UnencodableReplacement {
            code_page: 1252,
            character: '\u{417}'
        })
    );
    assert_eq!(
        cp.decode(&[0x81, 0x41], &S.with_on_error(OnError::ReplaceWith('#')))
            .unwrap(),
        "#A"
    );
    // EBCDIC: '?' is 0x6F there.
    assert_eq!(encode(37, "\u{416}", &lossy()).unwrap(), [0x6F]);
    assert_eq!(encode(99999, "", &S), Err(Error::UnknownCodePage(99999)));
    assert!(Error::UnknownCodePage(1).to_string().contains("unknown"));
}

// ------------------------------------------------ review regressions

/// RFC 2152 Rules 1-3: only Set D, Set O, SPACE, TAB, CR and LF may appear
/// directly; `\`, `~`, NUL, ESC and other controls must be base64-encoded.
#[test]
fn utf7_rejects_characters_not_allowed_directly() {
    for bad in [&b"\\"[..], b"~", b"\x00", b"\x1b", b"\x7f", b"\x0c"] {
        let e = decode(65000, bad, &S).unwrap_err();
        assert!(
            matches!(
                e,
                Error::Undecodable {
                    position: 0,
                    length: 1,
                    ..
                }
            ),
            "{bad:?} {e:?}"
        );
    }
    assert_eq!(
        decode(65000, b"a\\b~", &lossy()).unwrap(),
        "a\u{FFFD}b\u{FFFD}"
    );
    assert_eq!(
        decode(
            65000,
            b"a\\b",
            &Options::STRICT.with_on_error(OnError::ReplaceWith('#'))
        )
        .unwrap(),
        "a#b"
    );
    // The byte ending a shifted sequence is checked as well.
    assert!(decode(65000, b"+AH4~", &S).is_err());
    let direct = "AZaz09'(),-./:? !\"#$%&*;<=>@[]^_`{|}\t\r\n";
    assert_eq!(decode(65000, direct.as_bytes(), &S).unwrap(), direct);
    // The encoder writes them in base64, which decodes.
    let enc = encode(65000, "\\~\0\u{1b}", &S).unwrap();
    assert_eq!(decode(65000, &enc, &S).unwrap(), "\\~\0\u{1b}");
}

/// WHATWG Encoding §12.2.2 steps 2 and 5: SO, SI and ESC are errors, also
/// right after a state change (the code point is reprocessed in the new
/// state), after Japanese text, katakana (50221 `ESC ( I`) and SO (50222).
#[test]
fn iso_2022_jp_rejects_controls_after_a_state_change() {
    for cp in [50220, 50221, 50222] {
        for text in [
            "日\u{1b}",
            "日\u{e}",
            "日\u{f}",
            "\u{a5}\u{1b}",
            "ｱ\u{1b}",
            "\u{1b}",
        ] {
            let e = encode(cp, text, &S).unwrap_err();
            assert!(
                matches!(e, Error::Unencodable { character, .. } if character == text.chars().last().unwrap()),
                "{cp} {text:?} {e:?}"
            );
        }
        // Replaced: the replacement is encoded in the right state.
        assert_eq!(
            encode(cp, "日\u{1b}", &lossy()).unwrap(),
            b"\x1b$BF|\x1b(B?",
            "{cp}"
        );
        let with_kanji = Options::STRICT.with_on_error(OnError::ReplaceWith('日'));
        let enc = encode(cp, "日\u{1b}A\u{1b}", &with_kanji).unwrap();
        assert_eq!(enc, b"\x1b$BF|F|\x1b(BA\x1b$BF|\x1b(B", "{cp}");
        assert_eq!(decode(cp, &enc, &S).unwrap(), "日日A日");
        // Unencodable character inside Japanese text, replaced by Japanese:
        // no empty ESC ( B ESC $ B pair, which the decoder rejects.
        let enc = encode(cp, "日😀日", &with_kanji).unwrap();
        assert_eq!(enc, b"\x1b$BF|F|F|\x1b(B", "{cp}");
    }
    assert_eq!(
        encode(50221, "ｱ\u{1b}", &lossy()).unwrap(),
        b"\x1b(I1\x1b(B?"
    );
    assert_eq!(encode(50222, "ｱ\u{1b}", &lossy()).unwrap(), b"\x0e1\x0f?");
}

/// RFC 1557: `ESC $ ) C` must precede the first SO, also when the only
/// KS X 1001 characters are replacements; no designator without SO.
#[test]
fn iso_2022_kr_designates_for_replacement_characters() {
    let hangul = Options::STRICT.with_on_error(OnError::ReplaceWith('한'));
    let enc = encode(50225, "A\u{1b}", &hangul).unwrap();
    assert_eq!(enc, b"\x1b$)CA\x0eGQ\x0f");
    assert_eq!(decode(50225, &enc, &S).unwrap(), "A한");
    // Non-ASCII text whose characters are all replaced by ASCII.
    assert_eq!(encode(50225, "A\u{2603}", &lossy()).unwrap(), b"A?");
    assert_eq!(encode(50225, "한", &S).unwrap(), b"\x1b$)C\x0eGQ\x0f");
    // ISO-2022-CN and HZ already shift and designate per character.
    let hanzi = Options::STRICT.with_on_error(OnError::ReplaceWith('中'));
    let enc = encode(50227, "A\u{1b}", &hanzi).unwrap();
    assert_eq!(enc, b"A\x1b$)A\x0eVP\x0f");
    assert_eq!(decode(50227, &enc, &S).unwrap(), "A中");
    let enc = encode(52936, "A\u{2603}", &hanzi).unwrap();
    assert_eq!(enc, b"A~{VP~}");
    assert_eq!(decode(52936, &enc, &S).unwrap(), "A中");
    // A replacement newline resets the ISO-2022-CN designation per line.
    let nl = Options::STRICT.with_on_error(OnError::ReplaceWith('\n'));
    let enc = encode(50227, "中\u{2603}中", &nl).unwrap();
    assert_eq!(enc, b"\x1b$)A\x0eVP\x0f\n\x1b$)A\x0eVP\x0f");
    assert_eq!(decode(50227, &enc, &S).unwrap(), "中\n中");
}

/// IS 13194:1991 Annex E: the script returns to the default at the end of a
/// row; a replacement newline must do the same as a real one.
#[test]
fn iscii_replacement_newline_resets_the_script() {
    let nl = Options::STRICT.with_on_error(OnError::ReplaceWith('\n'));
    let enc = encode(57002, "অ\u{2603}অ", &nl).unwrap();
    assert_eq!(enc, b"\xef\x43\xa4\n\xef\x43\xa4");
    assert_eq!(decode(57002, &enc, &S).unwrap(), "অ\nঅ");
    // A non-ASCII replacement may switch script like any character.
    let bengali = Options::STRICT.with_on_error(OnError::ReplaceWith('অ'));
    let enc = encode(57002, "अ\u{2603}", &bengali).unwrap();
    assert_eq!(decode(57002, &enc, &S).unwrap(), "अঅ");
}

/// The two-byte codes of IS 13194:1991 (§6.3 halant, §6.5 nukta; the
/// sequences of Apple's DEVANAGA.TXT) are special codes, not equivalents of
/// the characters of their bytes: characters whose codes would form one are
/// kept apart by reselecting the script (ATR + DEF, Annex E-2).
#[test]
fn iscii_does_not_join_characters_into_two_byte_codes() {
    for (text, bytes) in [
        // Candrabindu + nukta would be OM.
        ("\u{901}\u{93C}", &[0xA1, 0xEF, 0x40, 0xE9][..]),
        // Two viramas would be an explicit halant (virama + ZWNJ).
        ("\u{94D}\u{94D}", &[0xE8, 0xEF, 0x40, 0xE8]),
        // Virama + nukta would be a soft halant (virama + ZWJ).
        ("\u{94D}\u{93C}", &[0xE8, 0xEF, 0x40, 0xE9]),
        // I + nukta would be vocalic L, vocalic R + nukta vocalic RR,
        // danda + nukta avagraha.
        ("\u{907}\u{93C}", &[0xA6, 0xEF, 0x40, 0xE9]),
        ("\u{90B}\u{93C}", &[0xAA, 0xEF, 0x40, 0xE9]),
        ("\u{964}\u{93C}", &[0xEA, 0xEF, 0x40, 0xE9]),
        // The two-byte codes themselves are written as such.
        ("\u{950}\u{93C}", &[0xA1, 0xE9, 0xE9]),
        ("\u{94D}\u{200C}\u{94D}", &[0xE8, 0xE8, 0xE8]),
        // A consonant + nukta is not a two-byte code: no separator.
        ("\u{915}\u{93C}", &[0xB3, 0xE9]),
    ] {
        assert_eq!(encode(57002, text, &S).unwrap(), bytes, "{text:?}");
        assert_eq!(decode(57002, bytes, &S).unwrap(), text, "{bytes:02X?}");
    }
    // In another script the separator reselects that script. Bengali has
    // no OM (U+09D0 is unassigned), so there candrabindu + nukta is two
    // codes and needs no separator; two viramas do.
    let enc = encode(57002, "\u{9CD}\u{9CD}", &S).unwrap();
    assert_eq!(enc, [0xEF, 0x43, 0xE8, 0xEF, 0x43, 0xE8]);
    assert_eq!(decode(57002, &enc, &S).unwrap(), "\u{9CD}\u{9CD}");
    // Default Bengali page: the default script is reselected with DEF.
    let enc = encode(57003, "\u{9CD}\u{9CD}", &S).unwrap();
    assert_eq!(enc, [0xE8, 0xEF, 0x40, 0xE8]);
    assert_eq!(decode(57003, &enc, &S).unwrap(), "\u{9CD}\u{9CD}");
    assert_eq!(encode(57003, "\u{981}\u{9BC}", &S).unwrap(), [0xA1, 0xE9]);
    assert_eq!(decode(57003, &[0xA1, 0xE9], &S).unwrap(), "\u{981}\u{9BC}");
}

/// A replacement character goes through the same check: replacing an
/// unencodable character between candrabindu and nukta, or with a nukta
/// after a candrabindu, must not produce OM.
#[test]
fn iscii_replacement_does_not_join_into_two_byte_codes() {
    let nukta = Options::STRICT.with_on_error(OnError::ReplaceWith('\u{93C}'));
    let enc = encode(57002, "\u{901}😀", &nukta).unwrap();
    assert_eq!(enc, [0xA1, 0xEF, 0x40, 0xE9]);
    assert_eq!(decode(57002, &enc, &S).unwrap(), "\u{901}\u{93C}");
    let virama = Options::STRICT.with_on_error(OnError::ReplaceWith('\u{94D}'));
    let enc = encode(57002, "\u{94D}😀😀", &virama).unwrap();
    assert_eq!(decode(57002, &enc, &S).unwrap(), "\u{94D}\u{94D}\u{94D}");
    let enc = encode(
        57002,
        "😀\u{93C}",
        &Options::STRICT.with_on_error(OnError::ReplaceWith('\u{901}')),
    )
    .unwrap();
    assert_eq!(decode(57002, &enc, &S).unwrap(), "\u{901}\u{93C}");
}

/// 51932 is EUC-JP as Windows implements it: the IANA CP51932
/// registration states it does not support JIS X 0212, so 0x8F is rejected
/// (one byte, and what follows decodes on its own). 20932 has JIS X 0212 in
/// Windows' two-byte layout (trail byte 0x21-0x7E) and no 0x8F sequences.
#[test]
fn euc_jp_without_jis0212() {
    let e = decode(51932, b"\x8f\xb0\xa1", &S).unwrap_err();
    assert_eq!(
        e,
        Error::Undecodable {
            code_page: 51932,
            position: 0,
            length: 1
        }
    );
    assert_eq!(
        decode(51932, b"\x8f\xb0\xa1", &lossy()).unwrap(),
        "\u{FFFD}\u{4E9C}"
    );
    assert!(encode(51932, "\u{4E02}", &S).is_err());
    assert_eq!(encode(20932, "\u{4E02}", &S).unwrap(), b"\xb0\x21");
    assert_eq!(decode(20932, b"\xb0\x21", &S).unwrap(), "\u{4E02}");
    assert!(decode(20932, b"\x8f\xb0\xa1", &S).is_err());
}

/// ISO 2022 (RFC 1557, RFC 1922): ESC, SO and SI are the encoding's own
/// control functions, so text containing them cannot be encoded, whatever
/// the current shift state; with replacement, the output stays decodable.
#[test]
fn iso_2022_kr_cn_reject_their_control_characters() {
    for (cp, letter) in [(50225, "한"), (50227, "中")] {
        for ctl in ['\u{1b}', '\u{e}', '\u{f}'] {
            for text in [
                format!("{ctl}"),
                format!("A{ctl}"),
                format!("{letter}{ctl}"),
                format!("{letter}{ctl}{letter}"),
            ] {
                let e = encode(cp, &text, &S).unwrap_err();
                assert!(
                    matches!(e, Error::Unencodable { character, .. } if character == ctl),
                    "{cp} {text:?} {e:?}"
                );
                let enc = encode(cp, &text, &lossy()).unwrap();
                assert_eq!(
                    decode(cp, &enc, &S).unwrap(),
                    text.replace(ctl, "?"),
                    "{cp} {text:?}"
                );
            }
            // A control as the replacement character is refused.
            let o = Options::STRICT.with_on_error(OnError::ReplaceWith(ctl));
            assert!(matches!(
                encode(cp, "\u{2603}", &o),
                Err(Error::UnencodableReplacement { .. })
            ));
        }
    }
}
