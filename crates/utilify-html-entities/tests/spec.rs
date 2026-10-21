//! Spec vectors from the WHATWG HTML Living Standard, cited by section.
#![cfg(feature = "alloc")]
#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use ParseErrorKind::*;
use std::borrow::Cow;
use utilify_html_entities::{
    Context, DecodeOptions, EncodeOptions, Error, ErrorKind, EscapeSet, Names, Numeric,
    ParseErrorKind, Position, Unrepresentable, decode, decode_bytes, decode_into, decode_report,
    decode_report_to, decode_to, decode_with, encode, encode_display, encode_into, encode_to,
    encode_with, lookup, name_of, named_references,
};

/// The slice decoder's report, checked against the stream decoder fed one
/// byte at a time and in one piece.
fn report_in(input: &str, context: Context) -> (String, Vec<ParseErrorKind>) {
    let (s, e) = decode_report(input, context);
    let s = s.into_owned();
    for chunk in [1, 3, usize::MAX] {
        assert_eq!(
            common::stream_report(input.as_bytes(), context, chunk),
            Ok((s.clone(), e.clone())),
            "stream, chunk {chunk}: {input:?}"
        );
    }
    (s, e.into_iter().map(|e| e.kind()).collect())
}

fn report(input: &str) -> (String, Vec<ParseErrorKind>) {
    report_in(input, Context::Text)
}

fn report_attr(input: &str) -> (String, Vec<ParseErrorKind>) {
    report_in(input, Context::Attribute)
}

/// 13.5: the table is exactly entities.json (2,231 entries).
#[test]
fn table_matches_entities_json() {
    let j = common::load("whatwg/entities.json");
    let obj = j.obj();
    assert_eq!(obj.len(), 2231);
    assert_eq!(named_references().len(), obj.len());
    for (k, v) in obj {
        let name = k.strip_prefix('&').unwrap();
        let chars = v.get("characters").unwrap().str();
        let cps: String = v
            .get("codepoints")
            .unwrap()
            .arr()
            .iter()
            .map(|c| char::from_u32(c.num() as u32).unwrap())
            .collect();
        assert_eq!(chars, cps);
        assert_eq!(lookup(name), Some(chars), "{name}");
        // Every reference decodes on its own, in both contexts.
        let input = format!("&{name}");
        let (out, errs) = report(&input);
        assert_eq!(out, chars, "{name}");
        let expect_err = if name.ends_with(';') {
            vec![]
        } else {
            vec![MissingSemicolon]
        };
        assert_eq!(errs, expect_err, "{name}");
        assert_eq!(report_attr(&input).0, chars);
    }
    let mut names: Vec<_> = named_references().map(|(n, _)| n).collect();
    let sorted = names.clone();
    names.sort_unstable();
    assert_eq!(names, sorted);
}

/// 13.2.5.78, the note: "I'm &notit; I tell you" vs "I'm &notin; I tell you",
/// and the same in an attribute.
#[test]
fn named_reference_note() {
    assert_eq!(
        report("I'm &notit; I tell you"),
        ("I'm ¬it; I tell you".into(), vec![MissingSemicolon])
    );
    assert_eq!(
        report("I'm &notin; I tell you"),
        ("I'm ∉ I tell you".into(), vec![])
    );
    assert_eq!(
        report_attr("I'm &notit; I tell you"),
        ("I'm &notit; I tell you".into(), vec![])
    );
    assert!(decode("I'm &notit; I tell you").is_err());
    assert_eq!(
        decode("I'm &notin; I tell you").unwrap(),
        "I'm ∉ I tell you"
    );
}

/// 13.2.5.78: the attribute rule applies only without `;` and before `=` or
/// an alphanumeric.
#[test]
fn attribute_rule() {
    assert_eq!(report_attr("&not="), ("&not=".into(), vec![]));
    assert_eq!(report_attr("&not1"), ("&not1".into(), vec![]));
    assert_eq!(report_attr("&not "), ("¬ ".into(), vec![MissingSemicolon]));
    assert_eq!(report_attr("&not"), ("¬".into(), vec![MissingSemicolon]));
    assert_eq!(report_attr("&not;="), ("¬=".into(), vec![]));
    assert_eq!(report_attr("&lang="), ("&lang=".into(), vec![])); // no legacy form: no match
    assert_eq!(report("&not="), ("¬=".into(), vec![MissingSemicolon]));
    assert_eq!(
        decode_with("/a?b=1&copy=2&amp;c", &DecodeOptions::STRICT.attribute()).unwrap(),
        "/a?b=1&copy=2&c"
    );
}

/// 13.2.5.77 / 13.2.5.79: a `&` not followed by an alphanumeric or `#`, and
/// unknown names (an error only when followed by `;`).
#[test]
fn ambiguous_ampersand() {
    assert_eq!(report("a & b && c &"), ("a & b && c &".into(), vec![]));
    assert_eq!(report("&;"), ("&;".into(), vec![]));
    assert_eq!(report("&xyz"), ("&xyz".into(), vec![]));
    assert_eq!(
        report("&xyz;"),
        ("&xyz;".into(), vec![UnknownNamedCharacterReference])
    );
    assert_eq!(report("&xyz=;"), ("&xyz=;".into(), vec![]));
    assert_eq!(
        report("&Amp;"),
        ("&Amp;".into(), vec![UnknownNamedCharacterReference])
    );
    assert!(decode("a & b").is_ok());
}

/// 13.2.5.78: longest match, two-code-point values, legacy names.
#[test]
fn longest_match() {
    assert_eq!(report("&amp;"), ("&".into(), vec![]));
    assert_eq!(report("&ampx"), ("&x".into(), vec![MissingSemicolon]));
    assert_eq!(report("&amp;x"), ("&x".into(), vec![]));
    assert_eq!(
        report("&AElig&AElig;"),
        ("ÆÆ".into(), vec![MissingSemicolon])
    );
    assert_eq!(report("&nGt;"), ("\u{226B}\u{20D2}".into(), vec![]));
    assert_eq!(report("&fjlig;"), ("fj".into(), vec![]));
    assert_eq!(
        report("&CounterClockwiseContourIntegral;"),
        ("\u{2233}".into(), vec![])
    );
    assert_eq!(
        report("&frac12;&frac12"),
        ("½½".into(), vec![MissingSemicolon])
    );
    assert_eq!(report("&lt;&gt;&quot;&apos;"), ("<>\"'".into(), vec![]));
    assert_eq!(report("&notinx;"), ("¬inx;".into(), vec![MissingSemicolon]));
    // A very long alphanumeric run.
    let long = format!("&not{};", "a".repeat(1000));
    assert_eq!(
        report(&long),
        (format!("¬{};", "a".repeat(1000)), vec![MissingSemicolon])
    );
}

/// 13.2.5.80 to 13.2.5.83.
#[test]
fn numeric_states() {
    assert_eq!(
        report("&#65;&#x41;&#X41;&#x0041;&#00065;"),
        ("AAAAA".into(), vec![])
    );
    assert_eq!(report("&#x1F600;&#128512;"), ("😀😀".into(), vec![]));
    assert_eq!(report("&#65x"), ("Ax".into(), vec![MissingSemicolon]));
    assert_eq!(report("&#x41g;"), ("Ag;".into(), vec![MissingSemicolon]));
    assert_eq!(report("&#"), ("&#".into(), vec![AbsenceOfDigits]));
    assert_eq!(report("&#;"), ("&#;".into(), vec![AbsenceOfDigits]));
    assert_eq!(report("&#x;"), ("&#x;".into(), vec![AbsenceOfDigits]));
    assert_eq!(report("&#xg"), ("&#xg".into(), vec![AbsenceOfDigits]));
    assert_eq!(report("&#a"), ("&#a".into(), vec![AbsenceOfDigits]));
    assert_eq!(report("&#x&amp;"), ("&#x&".into(), vec![AbsenceOfDigits]));
    let huge = format!("&#{};", "9".repeat(500));
    assert_eq!(
        report(&huge),
        ("\u{FFFD}".into(), vec![OutsideUnicodeRange])
    );
}

/// 13.2.5.84 Numeric character reference end state.
#[test]
fn numeric_end_state() {
    assert_eq!(
        report("&#0;"),
        ("\u{FFFD}".into(), vec![NullCharacterReference])
    );
    assert_eq!(
        report("&#x110000;"),
        ("\u{FFFD}".into(), vec![OutsideUnicodeRange])
    );
    assert_eq!(
        report("&#x10FFFF;"),
        ("\u{10FFFF}".into(), vec![NoncharacterCharacterReference])
    );
    assert_eq!(
        report("&#xD800;"),
        ("\u{FFFD}".into(), vec![SurrogateCharacterReference])
    );
    assert_eq!(
        report("&#xDFFF;"),
        ("\u{FFFD}".into(), vec![SurrogateCharacterReference])
    );
    // A UTF-16 surrogate pair written as two references is not combined: each
    // surrogate reference becomes U+FFFD on its own.
    assert_eq!(
        report("&#xD83D;&#xDE00;"),
        (
            "\u{FFFD}\u{FFFD}".into(),
            vec![SurrogateCharacterReference, SurrogateCharacterReference]
        )
    );
    assert_eq!(
        report("&#55357;&#56832;"),
        (
            "\u{FFFD}\u{FFFD}".into(),
            vec![SurrogateCharacterReference, SurrogateCharacterReference]
        )
    );
    assert_eq!(
        report("&#xFDD0;"),
        ("\u{FDD0}".into(), vec![NoncharacterCharacterReference])
    );
    assert_eq!(
        report("&#xFFFE;"),
        ("\u{FFFE}".into(), vec![NoncharacterCharacterReference])
    );
    assert_eq!(
        report("&#x1FFFF;"),
        ("\u{1FFFF}".into(), vec![NoncharacterCharacterReference])
    );
    assert_eq!(report("&#xFFFD;"), ("\u{FFFD}".into(), vec![]));
    assert_eq!(
        report("&#13;"),
        ("\r".into(), vec![ControlCharacterReference])
    );
    assert_eq!(
        report("&#1;"),
        ("\u{1}".into(), vec![ControlCharacterReference])
    );
    assert_eq!(
        report("&#x7F;"),
        ("\u{7F}".into(), vec![ControlCharacterReference])
    );
    for ws in ["&#9;", "&#10;", "&#12;", "&#32;"] {
        assert_eq!(report(ws).1, vec![], "{ws}");
    }
    // The table: every row, and the five C1 values it doesn't list.
    let table = [
        (0x80, '\u{20AC}'),
        (0x82, '\u{201A}'),
        (0x83, '\u{0192}'),
        (0x84, '\u{201E}'),
        (0x85, '\u{2026}'),
        (0x86, '\u{2020}'),
        (0x87, '\u{2021}'),
        (0x88, '\u{02C6}'),
        (0x89, '\u{2030}'),
        (0x8A, '\u{0160}'),
        (0x8B, '\u{2039}'),
        (0x8C, '\u{0152}'),
        (0x8E, '\u{017D}'),
        (0x91, '\u{2018}'),
        (0x92, '\u{2019}'),
        (0x93, '\u{201C}'),
        (0x94, '\u{201D}'),
        (0x95, '\u{2022}'),
        (0x96, '\u{2013}'),
        (0x97, '\u{2014}'),
        (0x98, '\u{02DC}'),
        (0x99, '\u{2122}'),
        (0x9A, '\u{0161}'),
        (0x9B, '\u{203A}'),
        (0x9C, '\u{0153}'),
        (0x9E, '\u{017E}'),
        (0x9F, '\u{0178}'),
    ];
    for code in 0x80u32..=0x9F {
        let expected = table
            .iter()
            .find(|(c, _)| *c == code)
            .map(|(_, ch)| *ch)
            .unwrap_or_else(|| char::from_u32(code).unwrap());
        assert_eq!(
            report(&format!("&#x{code:X};")),
            (expected.to_string(), vec![ControlCharacterReference])
        );
        assert_eq!(report(&format!("&#{code};")).0, expected.to_string());
    }
}

/// Error positions: byte offset, line and column of the `&`; strict mode
/// returns the first.
#[test]
fn positions() {
    let (_, e) = decode_report("é &bogus;\r\n\r&#0;\n x&#0", Context::Text);
    let got: Vec<_> = e
        .iter()
        .map(|e| {
            let p = e.position();
            (e.kind(), p.offset, p.line, p.column)
        })
        .collect();
    assert_eq!(
        got,
        vec![
            (UnknownNamedCharacterReference, 3, 1, 3),
            (NullCharacterReference, 13, 3, 1),
            (MissingSemicolon, 20, 4, 3),
            (NullCharacterReference, 20, 4, 3),
        ]
    );
    let strict = decode("é &bogus; &#0;").unwrap_err();
    assert_eq!(strict, Error::from(e[0]));
    assert_eq!(strict.parse_error(), Some(e[0]));
    assert_eq!(
        strict.kind(),
        ErrorKind::Parse(UnknownNamedCharacterReference)
    );
    let utf8 = decode_bytes(b"ok\n \xC3", &DecodeOptions::RECOVER).unwrap_err();
    assert_eq!(utf8.kind(), ErrorKind::InvalidUtf8);
    let p = utf8.position().unwrap();
    assert_eq!((p.offset, p.line, p.column), (4, 2, 2));
    assert_eq!(
        e[0].to_string(),
        "unknown-named-character-reference at line 1, column 3 (byte 3)"
    );
    assert_eq!(
        strict.to_string(),
        "character reference parse error: unknown-named-character-reference at line 1, column 3 (byte 3)"
    );
    assert_eq!(Position::default(), Position::START);
    // source() is the parse error.
    let src = std::error::Error::source(&strict).unwrap();
    assert_eq!(src.to_string(), e[0].to_string());
    // Error codes round-trip through FromStr.
    for k in [
        AbsenceOfDigits,
        OutsideUnicodeRange,
        ControlCharacterReference,
        MissingSemicolon,
        NoncharacterCharacterReference,
        NullCharacterReference,
        SurrogateCharacterReference,
        UnknownNamedCharacterReference,
    ] {
        assert_eq!(k.code().parse::<ParseErrorKind>(), Ok(k));
    }
    assert!("eof-in-tag".parse::<ParseErrorKind>().is_err());
}

/// The `Cow` results borrow exactly when nothing was replaced.
#[test]
fn borrowing() {
    for s in ["", "plain", "a & b", "&bogus", "&#", "x&;"] {
        assert!(
            matches!(
                decode_with(s, &DecodeOptions::RECOVER),
                Ok(Cow::Borrowed(_))
            ),
            "{s:?}"
        );
        assert!(
            matches!(decode_report(s, Context::Text).0, Cow::Borrowed(_)),
            "{s:?}"
        );
    }
    assert!(matches!(decode("&amp;").unwrap(), Cow::Owned(_)));
    assert!(matches!(
        decode_bytes(b"plain", &DecodeOptions::STRICT).unwrap(),
        Cow::Borrowed(_)
    ));
    assert!(matches!(encode("plain é"), Cow::Borrowed(_)));
    assert!(matches!(encode("a<b"), Cow::Owned(_)));
    assert!(matches!(
        encode_with("plain", &EncodeOptions::UNQUOTED_ATTRIBUTE),
        Cow::Borrowed(_)
    ));
}

/// `_into` appends (and leaves the buffer alone on error); `_to` writes to
/// any `fmt::Write`.
#[test]
fn into_and_to() {
    let mut s = String::from("x");
    decode_into("&lt;&#62;", &mut s, &DecodeOptions::STRICT).unwrap();
    assert_eq!(s, "x<>");
    assert!(decode_into("&amp;&amp", &mut s, &DecodeOptions::STRICT).is_err());
    assert_eq!(s, "x<>");
    decode_into("&amp;&amp", &mut s, &DecodeOptions::RECOVER).unwrap();
    assert_eq!(s, "x<>&&");

    let mut s = String::new();
    decode_to("&eacute;!", &mut s, &DecodeOptions::STRICT).unwrap();
    assert_eq!(s, "é!");
    let mut s = String::new();
    let mut errs = Vec::new();
    decode_report_to("&amp &#0;", Context::Text, &mut s, |e| errs.push(e.kind())).unwrap();
    assert_eq!(s, "& \u{FFFD}");
    assert_eq!(errs, vec![MissingSemicolon, NullCharacterReference]);

    let mut s = String::from(">");
    encode_into("<&>", &mut s, &EncodeOptions::DEFAULT);
    assert_eq!(s, ">&lt;&amp;&gt;");
    let mut s = String::new();
    encode_to("a\u{A0}b", &mut s, &EncodeOptions::SERIALIZE_TEXT).unwrap();
    assert_eq!(s, "a&nbsp;b");
    assert_eq!(
        encode_display("<x>", &EncodeOptions::DEFAULT).to_string(),
        "&lt;x&gt;"
    );

    // A failing fmt::Write is reported as ErrorKind::Fmt.
    struct Fail;
    impl std::fmt::Write for Fail {
        fn write_str(&mut self, _: &str) -> std::fmt::Result {
            Err(std::fmt::Error)
        }
    }
    let e = decode_to("&amp;", &mut Fail, &DecodeOptions::STRICT).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Fmt);
    assert_eq!(e.position(), None);
    assert!(encode_to("&", &mut Fail, &EncodeOptions::DEFAULT).is_err());
}

/// 13.3 "escaping a string".
#[test]
fn serialization_escaping() {
    let s = "a&b\u{A0}<c>\"d'";
    assert_eq!(
        encode_with(s, &EncodeOptions::SERIALIZE_TEXT),
        "a&amp;b&nbsp;&lt;c&gt;\"d'"
    );
    assert_eq!(
        encode_with(s, &EncodeOptions::SERIALIZE_ATTRIBUTE),
        "a&amp;b&nbsp;&lt;c&gt;&quot;d'"
    );
}

/// 13.1.2.3: an unquoted attribute value must not contain ASCII whitespace,
/// `"`, `'`, `=`, `<`, `>` or `` ` ``.
#[test]
fn unquoted_attribute() {
    let s = "a b\tc\nd\x0Ce\"f'g=h<i>j`k&l\u{A0}é";
    let e = encode_with(s, &EncodeOptions::UNQUOTED_ATTRIBUTE);
    assert_eq!(
        e,
        "a&#32;b&#9;c&#10;d&#12;e&quot;f&apos;g&#61;h&lt;i&gt;j&#96;k&amp;l\u{A0}é"
    );
    assert!(!e.contains([' ', '\t', '\n', '\x0C', '\r', '"', '\'', '=', '<', '>', '`']));
    assert_eq!(
        decode_with(&e, &DecodeOptions::STRICT.attribute()).unwrap(),
        s
    );
    // CR has no valid reference (`&#13;` is a parse error, 13.2.5.84), so the
    // attribute-safe preset replaces it; with `Literal` it stays as is.
    assert_eq!(
        encode_with("a\rb", &EncodeOptions::UNQUOTED_ATTRIBUTE),
        "a&#65533;b"
    );
    let literal = EncodeOptions::UNQUOTED_ATTRIBUTE.unrepresentable(Unrepresentable::Literal);
    assert_eq!(encode_with("a\rb", &literal), "a\rb");
}

#[test]
fn encoding_options() {
    let s = "<é\u{1F600}&\t";
    assert_eq!(encode(s), "&lt;é\u{1F600}&amp;\t");
    assert_eq!(
        encode_with(s, &EncodeOptions::NAMED),
        "&lt;&eacute;&#128512;&amp;\t"
    );
    assert_eq!(
        encode_with(s, &EncodeOptions::NAMED.numeric(Numeric::Hex)),
        "&lt;&eacute;&#x1f600;&amp;\t"
    );
    assert_eq!(
        encode_with(s, &EncodeOptions::ASCII_ONLY),
        "&lt;&#xe9;&#x1f600;&amp;\t"
    );
    let all = EncodeOptions::DEFAULT.escape(EscapeSet::ALL);
    assert_eq!(encode_with("a\t", &all), "&#97;&Tab;");
    // Never a reference the decoder rejects: characters without a valid
    // reference stay literal (default) or become U+FFFD.
    assert_eq!(
        encode_with("\0\u{1}\r\u{80}\u{FFFF}", &all),
        "\0\u{1}\r\u{80}\u{FFFF}"
    );
    assert_eq!(
        encode_with(
            "\u{1}\u{9F}",
            &EncodeOptions::ASCII_ONLY.escape(EscapeSet::ALL)
        ),
        "&#xfffd;&#xfffd;"
    );
    assert_eq!(
        encode_with("a\t&", &all.names(Names::Basic)),
        "&#97;&#9;&amp;"
    );
    assert_eq!(
        encode_with("a\t&", &all.names(Names::None)),
        "&#97;&#9;&#38;"
    );
    assert_eq!(
        encode_with("a\t", &all.names(Names::None).numeric(Numeric::Hex)),
        "&#x61;&#x9;"
    );
    assert_eq!(
        encode_with(
            "a\t",
            &all.names(Names::None)
                .numeric(Numeric::Hex)
                .hex_min_digits(4)
                .hex_uppercase(true)
        ),
        "&#x0061;&#x0009;"
    );
    // Padding is capped at 8 digits.
    assert_eq!(
        encode_with(
            "a",
            &all.names(Names::None)
                .numeric(Numeric::Hex)
                .hex_min_digits(200)
        ),
        "&#x00000061;"
    );
    assert_eq!(encode_with("", &all), "");
    // Basic names.
    assert_eq!(
        encode_with("&<>\"'\u{A0}é", &all.names(Names::Basic)),
        "&amp;&lt;&gt;&quot;&apos;&nbsp;&#233;"
    );
    // Custom sets.
    let set = EscapeSet::NONE.with_ascii(b'a').with_nbsp(true);
    assert!(set.contains('a') && set.contains('\u{A0}') && !set.contains('b'));
    assert!(!set.with_ascii(0xFF).contains('\u{FF}'));
    assert!(EscapeSet::MINIMAL.without_ascii(b'&').contains('&'));
    assert_eq!(
        encode_with("&#", &EncodeOptions::DEFAULT.escape(EscapeSet::NONE)),
        "&amp;#"
    );
    assert!(EscapeSet::MINIMAL.with_non_ascii(true).contains('☃'));
    assert_eq!(EscapeSet::default(), EscapeSet::MINIMAL);
    assert_eq!(EncodeOptions::default(), EncodeOptions::MINIMAL);
    // Preferred names.
    for (c, n) in [
        ('&', "amp;"),
        ('<', "lt;"),
        ('\u{A0}', "nbsp;"),
        ('\u{A8}', "uml;"),
        ('\u{2026}', "hellip;"),
        ('\u{3A9}', "Omega;"),
        ('\u{2124}', "Zopf;"),
    ] {
        assert_eq!(name_of(c), Some(n));
    }
    assert_eq!(encode_with("\u{2124}|", &all), "&Zopf;&vert;");
}

/// The longest reference the encoder writes for one character, which bounds
/// the I/O adapters' output buffers.
#[test]
fn encoder_expansion_bound() {
    let all = EncodeOptions::DEFAULT.escape(EscapeSet::ALL);
    let mut worst = 0;
    let mut worst_per_byte = 0;
    for (_, v) in named_references() {
        for c in v.chars() {
            let s = c.to_string();
            let n = encode_with(&s, &all).len();
            worst = worst.max(n);
            worst_per_byte = worst_per_byte.max(n.div_ceil(s.len()));
        }
    }
    let hex8 = all
        .names(Names::None)
        .numeric(Numeric::Hex)
        .hex_min_digits(8);
    assert_eq!(encode_with("a", &hex8).len(), 12);
    assert!(worst <= 64, "{worst}");
    assert!(worst_per_byte <= 12, "{worst_per_byte}");
}

/// Every name the encoder writes decodes back to its character.
#[test]
fn encoder_names_decode() {
    let all = EncodeOptions::DEFAULT.escape(EscapeSet::ALL);
    let mut n = 0;
    for (_, v) in named_references() {
        let mut chars = v.chars();
        let (Some(c), None) = (chars.next(), chars.next()) else {
            continue;
        };
        let e = encode_with(v, &all);
        assert!(!e.starts_with("&#"), "{c:?} has a name");
        assert_eq!(decode(&e).unwrap(), v, "{e}");
        n += 1;
    }
    assert!(n > 2000);
}

/// Large inputs on a small (512 KiB) stack, in linear time.
#[test]
fn large_input_small_stack() {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let unit =
                "&notit;&#x1F600&amp;&bogus;&#99999999999;&&#;x&CounterClockwiseContourIntegral;";
            let input = unit.repeat(20_000);
            let start = std::time::Instant::now();
            let (out, errors) = decode_report(&input, Context::Text);
            assert!(out.len() > input.len() / 3);
            assert_eq!(errors.len(), 5 * 20_000);
            let enc = encode_with(&out, &EncodeOptions::DEFAULT.escape(EscapeSet::ALL));
            assert_eq!(decode_with(&enc, &DecodeOptions::RECOVER).unwrap(), out);
            // The stream decoder and the I/O adapters, in odd-sized chunks.
            assert_eq!(
                common::stream_report(input.as_bytes(), Context::Text, 4093),
                Ok((out.clone().into_owned(), errors.clone()))
            );
            #[cfg(feature = "std")]
            {
                let mut via_io = String::new();
                std::io::Read::read_to_string(
                    &mut utilify_html_entities::io::DecoderReader::new(
                        input.as_bytes(),
                        DecodeOptions::RECOVER,
                    ),
                    &mut via_io,
                )
                .unwrap();
                assert_eq!(via_io, out);
            }
            let long_name = format!("&{};", "a".repeat(1_000_000));
            assert_eq!(
                decode_with(&long_name, &DecodeOptions::RECOVER).unwrap(),
                long_name
            );
            let digits = format!("&#x{};", "f".repeat(1_000_000));
            assert_eq!(
                decode_with(&digits, &DecodeOptions::RECOVER).unwrap(),
                "\u{FFFD}"
            );
            assert!(start.elapsed().as_secs() < 20);
        })
        .unwrap()
        .join()
        .unwrap();
}
