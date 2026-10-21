//! Spec vectors: RFC 2047 §8 examples and the rules of §2, §4, §5, §6;
//! RFC 2231 §5 (language in encoded-words).
#![cfg(feature = "codepages")]
#![allow(clippy::unwrap_used, clippy::panic, missing_docs)]

use utilify_rfc2047::{
    Charset, Context, DecodeOptions, EncodeMode, EncodeOptions, Encoder, Encoding, Error,
    ErrorKind, decode, decode_with,
};

/// The kind and offset of an error.
fn err<T: std::fmt::Debug>(r: Result<T, Error>) -> (ErrorKind, usize) {
    let e = r.unwrap_err();
    (e.kind(), e.offset())
}

/// Encoder settings with a charset; everything encoded
/// ([`EncodeMode::Always`]).
#[derive(Clone)]
struct Enc {
    charset: Charset,
    opts: EncodeOptions,
}

impl Enc {
    fn new() -> Self {
        Self {
            charset: Charset::UTF_8,
            opts: EncodeOptions::new().with_mode(EncodeMode::Always),
        }
    }
    fn with_charset(mut self, charset: Charset) -> Self {
        self.charset = charset;
        self
    }
    fn with_encoding(mut self, encoding: Encoding) -> Self {
        self.opts = self.opts.with_encoding(encoding);
        self
    }
    fn with_language(mut self, language: &str) -> Self {
        self.opts = self.opts.with_language(language);
        self
    }
    fn with_folding(mut self, fold: bool) -> Self {
        self.opts = self.opts.with_folding(fold);
        self
    }
    fn with_first_line_offset(mut self, offset: usize) -> Self {
        self.opts = self.opts.with_first_line_offset(offset);
        self
    }
    fn with_max_word_length(mut self, max: usize) -> Self {
        self.opts = self.opts.with_max_word_length(max);
        self
    }
}

fn encode_with(text: &str, e: &Enc) -> Result<String, Error> {
    Encoder::new(e.charset)
        .with_options(e.opts.clone())
        .encode(text)
}

const STRUCTURED: DecodeOptions = DecodeOptions::STRICT.with_context(Context::Structured);
const ADDRESSES: DecodeOptions = DecodeOptions::STRICT.with_context(Context::AddressList);
const PHRASE: DecodeOptions = DecodeOptions::STRICT.with_context(Context::Phrase);

fn strict(s: &str) -> String {
    decode(s)
        .unwrap_or_else(|e| panic!("{s:?}: {e}"))
        .into_owned()
}
fn with(s: &str, opts: &DecodeOptions) -> String {
    decode_with(s, opts)
        .unwrap_or_else(|e| panic!("{s:?}: {e}"))
        .into_owned()
}
fn structured(s: &str) -> String {
    with(s, &STRUCTURED)
}
fn addresses(s: &str) -> String {
    with(s, &ADDRESSES)
}
fn lenient(s: &str) -> String {
    decode_with(s, &DecodeOptions::LENIENT)
        .unwrap()
        .into_owned()
}

/// RFC 2047 §8, the header examples (field bodies; the address parts are
/// structured-field syntax).
#[test]
fn section_8_headers() {
    let cases = [
        (
            "=?US-ASCII?Q?Keith_Moore?= <moore@cs.utk.edu>",
            "Keith Moore <moore@cs.utk.edu>",
        ),
        (
            "=?ISO-8859-1?Q?Keld_J=F8rn_Simonsen?= <keld@dkuug.dk>",
            "Keld Jørn Simonsen <keld@dkuug.dk>",
        ),
        (
            "=?ISO-8859-1?Q?Andr=E9?= Pirard <PIRARD@vm1.ulg.ac.be>",
            "André Pirard <PIRARD@vm1.ulg.ac.be>",
        ),
        (
            "=?ISO-8859-1?B?SWYgeW91IGNhbiByZWFkIHRoaXMgeW8=?=\r\n =?ISO-8859-2?B?dSB1bmRlcnN0YW5kIHRoZSBleGFtcGxlLg==?=",
            "If you can read this you understand the example.",
        ),
        (
            "=?ISO-8859-1?Q?Olle_J=E4rnefors?= <ojarnef@admin.kth.se>",
            "Olle Järnefors <ojarnef@admin.kth.se>",
        ),
        ("Time for ISO 10646?", "Time for ISO 10646?"),
        (
            "=?ISO-8859-1?Q?Patrik_F=E4ltstr=F6m?= <paf@nada.kth.se>",
            "Patrik Fältström <paf@nada.kth.se>",
        ),
        (
            "Nathaniel Borenstein <nsb@thumper.bellcore.com>\r\n      (=?iso-8859-8?b?7eXs+SDv4SDp7Oj08A==?=)",
            "Nathaniel Borenstein <nsb@thumper.bellcore.com>      (םולש ןב ילטפנ)",
        ),
    ];
    for (k, (input, expected)) in cases.into_iter().enumerate() {
        if k != 3 {
            assert_eq!(addresses(input), expected, "{input:?}");
            let lenient_addresses = DecodeOptions::LENIENT.with_context(Context::AddressList);
            assert_eq!(with(input, &lenient_addresses), expected, "{input:?}");
        }
        assert_eq!(lenient(input), expected, "{input:?}");
    }
    // The Subject example is unstructured text.
    assert_eq!(strict(cases[3].0), cases[3].1);
    // The From field with the comment: only the comment is decoded in a
    // structured field whose syntax is not parsed.
    assert_eq!(structured(cases[7].0), cases[7].1);
    assert_eq!(
        structured(cases[0].0),
        "=?US-ASCII?Q?Keith_Moore?= <moore@cs.utk.edu>"
    );
}

/// RFC 2047 §8, the comment table ("encoded form" / "displayed as").
#[test]
fn section_8_comments() {
    for (input, expected) in [
        ("(=?ISO-8859-1?Q?a?=)", "(a)"),
        ("(=?ISO-8859-1?Q?a?= b)", "(a b)"),
        ("(=?ISO-8859-1?Q?a?= =?ISO-8859-1?Q?b?=)", "(ab)"),
        ("(=?ISO-8859-1?Q?a?=  =?ISO-8859-1?Q?b?=)", "(ab)"),
        ("(=?ISO-8859-1?Q?a?=\r\n    =?ISO-8859-1?Q?b?=)", "(ab)"),
        ("(=?ISO-8859-1?Q?a_b?=)", "(a b)"),
        ("(=?ISO-8859-1?Q?a?= =?ISO-8859-2?Q?_b?=)", "(a b)"),
    ] {
        assert_eq!(structured(input), expected, "{input:?}");
        assert_eq!(addresses(input), expected, "{input:?}");
        assert_eq!(with(input, &PHRASE), expected, "{input:?}");
        // "if the same sequence were to occur in a '*text' field, the
        // 'displayed as' form would NOT be treated as encoded words, but be
        // identical to the 'encoded form'".
        assert_eq!(strict(input), input.replace("\r\n", ""), "{input:?}");
        // Lenient decoding ignores the separation rules.
        assert_eq!(lenient(input), expected, "{input:?}");
    }
    // Unstructured, separated by white space: decoded.
    assert_eq!(strict("( =?ISO-8859-1?Q?a?= )"), "( a )");
}

/// RFC 2231 §5.
#[test]
fn rfc2231_language() {
    assert_eq!(
        addresses("=?US-ASCII*EN?Q?Keith_Moore?= <moore@cs.utk.edu>"),
        "Keith Moore <moore@cs.utk.edu>"
    );
    assert_eq!(strict("=?utf-8*en-US?B?w6k=?="), "é");
    assert_eq!(strict("=?ISO-8859-1*i-default?Q?a?="), "a");
    for bad in [
        "=?US-ASCII*?Q?a?=",
        "=?US-ASCII*e_n?Q?a?=",
        "=?US-ASCII*toolongtag?Q?a?=",
        "=?US-ASCII*1a?Q?a?=",
    ] {
        assert_eq!(
            err(decode(bad.as_bytes())),
            (ErrorKind::InvalidLanguage, 0),
            "{bad}"
        );
    }
    // Lenient accepts any non-empty language.
    assert_eq!(lenient("=?US-ASCII*e_n?Q?a?="), "a");
    assert_eq!(lenient("=?US-ASCII*?Q?a?="), "=?US-ASCII*?Q?a?=");
}

/// §6.2: white space between adjacent encoded-words is ignored, white space
/// between a word and text is kept.
#[test]
fn adjacent_words() {
    assert_eq!(strict("=?UTF-8?Q?a?= \t =?UTF-8?Q?b?="), "ab");
    assert_eq!(
        strict("=?UTF-8?Q?a?=\r\n =?UTF-8?Q?b?=\r\n\t=?UTF-8?Q?c?="),
        "abc"
    );
    assert_eq!(strict("=?UTF-8?Q?a?= x =?UTF-8?Q?b?="), "a x b");
    assert_eq!(strict("x  =?UTF-8?Q?a?=  y"), "x  a  y");
    assert_eq!(strict("=?UTF-8?Q?a?=  "), "a  ");
    // A multi-octet character split across words is invalid in each word
    // (§5: "each 'encoded-word' MUST represent an integral number of
    // characters").
    assert!(decode(b"=?UTF-8?Q?=C3?= =?UTF-8?Q?=A9?=").is_err());
    let separate = DecodeOptions::LENIENT.with_join_adjacent(false);
    assert_eq!(
        with("=?UTF-8?Q?=C3?= =?UTF-8?Q?=A9?=", &separate),
        "\u{FFFD}\u{FFFD}"
    );
    // Joined (lenient default, or asked for), the character is recovered.
    assert_eq!(lenient("=?UTF-8?Q?=C3?= =?UTF-8?Q?=A9?="), "é");
    let joined = DecodeOptions::STRICT.with_join_adjacent(true);
    assert_eq!(with("=?UTF-8?Q?=C3?=\r\n =?utf-8?Q?=A9?=", &joined), "é");
}

/// RFC 5322 §2.2.3 unfolding of the text around encoded-words.
#[test]
fn unfolding() {
    assert_eq!(strict("Re: a\r\n b"), "Re: a b");
    assert_eq!(strict("a\r\n\r\n b"), "a\r\n b");
    assert_eq!(strict("a\nb"), "a\nb");
    assert_eq!(strict("a\n b"), "a\n b");
    assert_eq!(lenient("a\n b"), "a b");
    let no_unfold = DecodeOptions::STRICT.with_unfold(false);
    assert_eq!(
        decode_with(b"a\r\n b =?UTF-8?Q?c?=", &no_unfold).unwrap(),
        "a\r\n b c"
    );
}

/// §2 syntax, §4 encodings, case-insensitivity.
#[test]
fn syntax() {
    assert_eq!(strict("=?iso-8859-1?q?=E9?="), "é");
    assert_eq!(strict("=?UTF-8?b?4oKs?="), "€");
    assert_eq!(strict("=?UTF-8?Q?=3F=3D=5F?="), "?=_");
    // Not encoded-word shaped: ordinary text in every mode.
    for text in [
        "=?",
        "?=",
        "a =? b",
        "=?UTF-8?Q?a",
        "=?UTF-8?Q?a b?=",
        "=?UTF-8?Q",
        "50% =?off",
        "=?a?b",
    ] {
        assert_eq!(strict(text), text);
        assert_eq!(lenient(text), text);
    }
    let errors: [(&str, (ErrorKind, usize)); 11] = [
        ("=?UTF-8?X?a?=", (ErrorKind::UnknownEncoding, 0)),
        ("=?UTF-8?BB?a?=", (ErrorKind::UnknownEncoding, 0)),
        ("=??Q?a?=", (ErrorKind::InvalidCharsetName, 0)),
        ("=?UTF.8?Q?a?=", (ErrorKind::InvalidCharsetName, 0)),
        ("=?UTF-8?Q??=", (ErrorKind::EmptyEncodedText, 0)),
        ("=?UTF-8?Q?a?b?=", (ErrorKind::InvalidEncodedText, 11)),
        ("=?UTF-8?Q?=G9?=", (ErrorKind::InvalidEncodedText, 10)),
        ("=?UTF-8?Q?=4?=", (ErrorKind::InvalidEncodedText, 10)),
        ("x =?UTF-8?B?YQ?=", (ErrorKind::InvalidEncodedText, 14)),
        ("=?UTF-8?B?Y!==?=", (ErrorKind::InvalidEncodedText, 11)),
        ("ab =?x-unknown?Q?a?=", (ErrorKind::UnknownCharset, 3)),
    ];
    for (input, expected) in errors {
        assert_eq!(err(decode(input)), expected, "{input:?}");
        // Lenient: left as is.
        let expected = match input {
            "=?UTF-8?Q??=" => "",       // empty encoded-text accepted
            "=?UTF-8?Q?=G9?=" => "=G9", // invalid "=" kept (lenient "Q")
            "=?UTF-8?Q?=4?=" => "=4",
            "x =?UTF-8?B?YQ?=" => "x a", // missing padding accepted
            _ => input,
        };
        assert_eq!(lenient(input), expected, "{input:?}");
    }
    assert!(err(decode(b"=?UTF-8?Q?=FF?=")) == (ErrorKind::Undecodable, 0));
    // §6.1 (1): not a whole run between white space, so ordinary text
    // (strict); lenient decoding decodes it anyway.
    for (input, decoded) in [
        ("a=?UTF-8?Q?a?=", "aa"),
        ("=?UTF-8?Q?a?==?UTF-8?Q?b?=", "ab"),
        ("=?UTF-8?Q?a?=b", "ab"),
        ("Re:=?UTF-8?Q?a?=", "Re:a"),
    ] {
        assert_eq!(strict(input), input);
        assert_eq!(lenient(input), decoded);
    }
    assert_eq!(err(decode(b"caf\xE9")), (ErrorKind::InvalidUtf8, 3));
    assert_eq!(lenient("=?ISO-8859-1?q?=e9=?="), "é=");
    assert_eq!(strict("=?UTF-8?Q?=c3=a9?="), "é"); // RFC 2047 §4.2: "hexadecimal digits"
    assert_eq!(lenient("=?ISO-8859-1?q?=e9?="), "é");
    assert_eq!(lenient("=?UTF-8?B?YQ?="), "a");
    assert_eq!(
        decode_with(b"caf\xE9 =?UTF-8?Q?a?=", &DecodeOptions::LENIENT).unwrap(),
        "caf\u{FFFD} a"
    );
}

/// §2: "An 'encoded-word' may not be more than 75 characters long".
#[test]
fn length_limit() {
    let w75 = format!("=?UTF-8?Q?{}?=", "a".repeat(63));
    assert_eq!(w75.len(), 75);
    assert_eq!(strict(&w75), "a".repeat(63));
    let w76 = format!("=?UTF-8?Q?{}?=", "a".repeat(64));
    assert_eq!(
        err(decode(&w76)),
        (
            ErrorKind::WordTooLong {
                length: 76,
                max: 75
            },
            0
        )
    );
    assert_eq!(lenient(&w76), "a".repeat(64));
    let unlimited = DecodeOptions::STRICT.with_max_word_length(None);
    assert_eq!(
        decode_with(w76.as_bytes(), &unlimited).unwrap(),
        "a".repeat(64)
    );
}

/// §5: "These are the ONLY locations where an 'encoded-word' may appear":
/// not in an addr-spec, a quoted-string or a MIME parameter.
#[test]
fn placement() {
    // Address lists: display names and group names are phrases.
    for (input, expected) in [
        (
            "=?UTF-8?Q?admin?=@example.org",
            "=?UTF-8?Q?admin?=@example.org",
        ),
        ("<=?UTF-8?Q?a?=@example.org>", "<=?UTF-8?Q?a?=@example.org>"),
        (
            "=?UTF-8?Q?J=C3=B6rg?= <j@example.org>, =?UTF-8?Q?admin?=@example.org",
            "Jörg <j@example.org>, =?UTF-8?Q?admin?=@example.org",
        ),
        (
            "=?UTF-8?Q?Team?= : a@b, =?UTF-8?Q?B?= <b@c>;, x@y (=?UTF-8?Q?c?=)",
            "Team : a@b, B <b@c>;, x@y (c)",
        ),
        ("\"=?UTF-8?Q?a?=\" <a@b>", "\"=?UTF-8?Q?a?=\" <a@b>"),
        (
            "\"x\\\" =?UTF-8?Q?a?=\" =?UTF-8?Q?b?= <a@b>",
            "\"x\\\" =?UTF-8?Q?a?=\" b <a@b>",
        ),
        ("a@[=?UTF-8?Q?a?=]", "a@[=?UTF-8?Q?a?=]"),
    ] {
        assert_eq!(addresses(input), expected, "{input:?}");
    }
    let lenient_addresses = DecodeOptions::LENIENT.with_context(Context::AddressList);
    assert_eq!(
        with("=?UTF-8?Q?admin?=@example.org", &lenient_addresses),
        "=?UTF-8?Q?admin?=@example.org"
    );
    // Structured fields: only comments; MIME parameters stay as they are.
    for (input, expected) in [
        (
            "attachment; filename==?UTF-8?Q?a.txt?=",
            "attachment; filename==?UTF-8?Q?a.txt?=",
        ),
        (
            "text/plain; name=\"=?UTF-8?Q?a?=\" (=?UTF-8?Q?c?=)",
            "text/plain; name=\"=?UTF-8?Q?a?=\" (c)",
        ),
    ] {
        assert_eq!(structured(input), expected, "{input:?}");
        let lenient_structured = DecodeOptions::LENIENT.with_context(Context::Structured);
        assert_eq!(with(input, &lenient_structured), expected, "{input:?}");
    }
}

/// §5 (3): a word in a phrase "MUST be separated from any adjacent 'word',
/// 'text' or 'special' by 'linear-white-space'".
#[test]
fn phrase_separation() {
    for input in [
        "=?UTF-8?Q?a?=<a@b>",
        "x <a@b>, =?UTF-8?Q?a?=<a@b>",
        "\"q\"=?UTF-8?Q?a?= <a@b>",
        "=?UTF-8?Q?a?=(c) <a@b>",
    ] {
        assert!(
            matches!(
                decode_with(input.as_bytes(), &ADDRESSES).map_err(|e| e.kind()),
                Err(ErrorKind::NotDelimited)
            ),
            "{input:?}"
        );
    }
    assert_eq!(
        err(decode_with(b"=?UTF-8?Q?a?=<a@b>", &ADDRESSES)),
        (ErrorKind::NotDelimited, 0)
    );
    let lenient_addresses = DecodeOptions::LENIENT.with_context(Context::AddressList);
    assert_eq!(with("=?UTF-8?Q?a?=<a@b>", &lenient_addresses), "a<a@b>");
    // Part of a longer atom: not an encoded-word at all.
    assert_eq!(addresses("x=?UTF-8?Q?a?= <a@b>"), "x=?UTF-8?Q?a?= <a@b>");
    // Words of a phrase are separated by white space, including folding.
    assert_eq!(
        addresses("=?UTF-8?Q?a?= x\r\n =?UTF-8?Q?b?= =?UTF-8?Q?c?= <a@b>"),
        "a x bc <a@b>"
    );
    assert_eq!(with("=?UTF-8?Q?a?= =?UTF-8?Q?b?=", &PHRASE), "ab");
    assert!(err(decode_with(b"=?UTF-8?Q?a?=, b", &PHRASE)) == (ErrorKind::NotDelimited, 0));
}

/// §5 (2), with verified erratum 504: a "Q" word in a comment must not
/// contain "(", ")" or "\"; §5 (3): in a phrase only letters, digits and
/// `! * + - / = _`.
#[test]
fn q_restrictions() {
    // Comments.
    assert_eq!(structured("(=?UTF-8?Q?a\"b?=)"), "(a\"b)");
    assert_eq!(
        err(decode_with(b"(=?UTF-8?Q?a\\b?=)", &STRUCTURED)),
        (ErrorKind::InvalidEncodedText, 12)
    );
    assert_eq!(
        err(decode_with(b"(=?UTF-8?Q?a\\)b?=)", &STRUCTURED)),
        (ErrorKind::InvalidEncodedText, 12)
    );
    // Phrases.
    assert_eq!(
        addresses("=?UTF-8?Q?a!*+-/=3D_b?= <a@b>"),
        "a!*+-/= b <a@b>"
    );
    for (input, position) in [
        ("=?UTF-8?Q?a#b?= <a@b>", 11),
        ("=?UTF-8?Q?a'b?= <a@b>", 11),
        ("=?UTF-8?Q?a~?= <a@b>", 11),
    ] {
        assert_eq!(
            err(decode_with(input, &ADDRESSES)),
            (ErrorKind::InvalidEncodedText, position),
            "{input:?}"
        );
    }
    // With specials the text is not one atom: ordinary text (strict),
    // decoded leniently.
    assert_eq!(
        addresses("=?UTF-8?Q?A.B@C?= <a@b>"),
        "=?UTF-8?Q?A.B@C?= <a@b>"
    );
    let lenient_addresses = DecodeOptions::LENIENT.with_context(Context::AddressList);
    assert_eq!(
        with("=?UTF-8?Q?A.B@C?= <a@b>", &lenient_addresses),
        "A.B@C <a@b>"
    );
    // Unstructured text: any printable character but "?" and SPACE.
    assert_eq!(strict("=?UTF-8?Q?a\"b(\\)?="), "a\"b(\\)");
}

/// RFC 5322 §3.2.2: comments nest, contain quoted-pairs, and a quote is
/// ordinary text inside them.
#[test]
fn comments() {
    for (input, expected) in [
        ("(\" =?UTF-8?Q?a?=)", "(\" a)"),
        ("(\\\" =?UTF-8?Q?a?=)", "(\\\" a)"),
        ("(x (=?UTF-8?Q?a?=) =?UTF-8?Q?b?=)", "(x (a) b)"),
        ("((((=?UTF-8?Q?a?=))))", "((((a))))"),
        ("(\\(=?UTF-8?Q?a?=)", "(\\(=?UTF-8?Q?a?=)"),
        ("(x=?UTF-8?Q?a?=)", "(x=?UTF-8?Q?a?=)"),
        ("(=?UTF-8?Q?a?=", "(a"),
        ("\"(=?UTF-8?Q?a?=)\"", "\"(=?UTF-8?Q?a?=)\""),
        ("a) (=?UTF-8?Q?a?=)", "a) (a)"),
    ] {
        assert_eq!(structured(input), expected, "{input:?}");
    }
    // Deep nesting is iterative.
    let deep = format!(
        "{}=?UTF-8?Q?a?={}",
        "(".repeat(100_000),
        ")".repeat(100_000)
    );
    let got = std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(move || decode_with(&deep, &STRUCTURED).unwrap().into_owned())
        .unwrap()
        .join()
        .unwrap();
    assert_eq!(got.len(), 200_001);
}

/// Only CRLF followed by SPACE or TAB is folding white space (RFC 5322
/// §3.2.2); strict decoding does not treat other line breaks as white
/// space.
#[test]
fn line_breaks_between_words() {
    for input in [
        "=?UTF-8?Q?a?=\n=?UTF-8?Q?b?=",
        "=?UTF-8?Q?a?=\r\n=?UTF-8?Q?b?=",
        "=?UTF-8?Q?a?=\r=?UTF-8?Q?b?=",
    ] {
        assert_eq!(strict(input), input, "{input:?}");
        assert_eq!(lenient(input), "ab", "{input:?}");
    }
    assert_eq!(strict("=?UTF-8?Q?a?= \n =?UTF-8?Q?b?="), "a \n b");
    assert_eq!(strict("=?UTF-8?Q?a?=\r\n =?UTF-8?Q?b?="), "ab");
    assert_eq!(strict("=?UTF-8?Q?a?= \r\n\t =?UTF-8?Q?b?="), "ab");
}

#[test]
fn encoded_word_parse() {
    use utilify_rfc2047::EncodedWord;
    let w = EncodedWord::parse("=?ISO-8859-1?B?SWYgeW91IGNhbiByZWFkIHRoaXMgeW8=?=").unwrap();
    assert_eq!(w.encoding(), Encoding::B);
    assert_eq!(w.charset(), Some(Charset::ISO_8859_1));
    assert_eq!(w.decode_octets().unwrap(), b"If you can read this yo");
    assert_eq!(
        err(EncodedWord::parse("=?a?Q?b c?=")),
        (ErrorKind::Malformed, 7)
    );
    assert_eq!(
        err(EncodedWord::parse("=?a?Q?=")),
        (ErrorKind::Malformed, 0)
    );
    assert_eq!(err(EncodedWord::parse("=?=")), (ErrorKind::Malformed, 0));
    assert_eq!(err(EncodedWord::parse("x")), (ErrorKind::Malformed, 0));
}

/// Encoder: §8 examples reproduced, word length, character integrity.
#[test]
fn encoder() {
    let latin1 = Enc::new().with_charset(Charset::ISO_8859_1);
    assert_eq!(
        encode_with("Keld Jørn Simonsen", &latin1).unwrap(),
        "=?ISO-8859-1?Q?Keld_J=F8rn_Simonsen?="
    );
    assert_eq!(
        encode_with("André", &latin1).unwrap(),
        "=?ISO-8859-1?Q?Andr=E9?="
    );
    let ascii = Enc::new()
        .with_charset(Charset::US_ASCII)
        .with_language("EN");
    assert_eq!(
        encode_with("Keith Moore", &ascii).unwrap(),
        "=?US-ASCII*EN?Q?Keith_Moore?="
    );
    let hebrew = Enc::new()
        .with_charset(Charset::from_name("iso-8859-8").unwrap())
        .with_encoding(Encoding::B);
    assert_eq!(
        encode_with("םולש ןב ילטפנ", &hebrew).unwrap(),
        "=?ISO-8859-8?B?7eXs+SDv4SDp7Oj08A==?="
    );

    let long = "Ünïcödé ".repeat(20);
    for encoding in [Encoding::B, Encoding::Q] {
        for fold in [false, true] {
            let opts = Enc::new().with_encoding(encoding).with_folding(fold);
            let enc = encode_with(&long, &opts).unwrap();
            let sep = if fold { "\r\n " } else { " " };
            for word in enc.split(sep) {
                assert!(word.len() <= 75, "{word}");
                // Every word decodes on its own (whole characters).
                decode(word.as_bytes()).unwrap();
            }
            assert_eq!(strict(&enc), long);
        }
    }
    let jis = Enc::new().with_charset(Charset::from_name("ISO-2022-JP").unwrap());
    let text = "日本語のテキストを符号化する例です。".repeat(3);
    let enc = encode_with(&text, &jis).unwrap();
    for word in enc.split("\r\n ") {
        assert!(word.len() <= 75);
        assert!(word.ends_with("=1B=28B?="), "{word}"); // back to ASCII in each word
    }
    assert_eq!(strict(&enc), text);

    assert_eq!(
        err(encode_with("€", &latin1)),
        (ErrorKind::Unencodable { character: '€' }, 0)
    );
    assert_eq!(
        err(encode_with("a", &latin1.clone().with_language("e n"))),
        (ErrorKind::InvalidLanguage, 0)
    );
    assert_eq!(
        err(encode_with("ab", &latin1.clone().with_max_word_length(17))),
        (ErrorKind::NoRoom, 0)
    );
    assert_eq!(
        encode_with("ab", &latin1.clone().with_max_word_length(18)).unwrap(),
        "=?ISO-8859-1?Q?a?=\r\n =?ISO-8859-1?Q?b?="
    );
    assert_eq!(
        encode_with("ab", &latin1.with_max_word_length(18).with_folding(false)).unwrap(),
        "=?ISO-8859-1?Q?a?= =?ISO-8859-1?Q?b?="
    );
}

/// §2: "each line of a header field that contains one or more
/// 'encoded-word's is limited to 76 characters". Folding is the default.
#[test]
fn encoder_line_length() {
    let enc = utilify_rfc2047::encode(&"a".repeat(2000));
    let lines: Vec<&str> = enc.split("\r\n").collect();
    assert_eq!(lines.len(), 32);
    for (k, line) in lines.iter().enumerate() {
        assert!(line.len() <= 76, "{line}");
        assert_eq!(line.starts_with(' '), k > 0);
    }
    assert_eq!(strict(&enc), "a".repeat(2000));
    // Unfolded on request: one line of words separated by spaces.
    let flat = encode_with(&"a".repeat(2000), &Enc::new().with_folding(false)).unwrap();
    assert!(!flat.contains('\r'));
    assert_eq!(flat.split(' ').count(), 32);

    // The field name shortens the first word.
    let opts = Enc::new().with_first_line_offset("Subject: ".len());
    let enc = encode_with(&"a".repeat(200), &opts).unwrap();
    let first = enc.split("\r\n").next().unwrap();
    assert_eq!(first.len(), 76 - 9);
    assert_eq!(strict(&enc), "a".repeat(200));
    // No room at all on the first line and nothing to fold at: a fold
    // would add a SPACE to the text (RFC 5322 §2.2.3 keeps it), so NoRoom.
    let opts = Enc::new().with_first_line_offset(70);
    assert_eq!(err(encode_with("é", &opts)), (ErrorKind::NoRoom, 0));
    // With white space of its own, the text folds there.
    let enc = encode_with(" é", &opts).unwrap();
    assert_eq!(enc, "\r\n =?UTF-8?Q?=C3=A9?=");
    assert_eq!(err(encode_with("x é", &opts)), (ErrorKind::NoRoom, 0));
    assert_eq!(strict(&enc), " é");
    // Short text that fits stays on the first line.
    assert_eq!(
        encode_with("é", &Enc::new().with_first_line_offset(40)).unwrap(),
        "=?UTF-8?Q?=C3=A9?="
    );
}

/// Large maximum word lengths are capped (RFC 5322 §2.1.1: 998-character
/// lines) and encoding stays linear.
#[test]
fn encoder_long_words() {
    let opts = Enc::new().with_max_word_length(usize::MAX);
    let text = "é".repeat(200_000);
    let start = std::time::Instant::now();
    let enc = encode_with(&text, &opts).unwrap();
    assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
    for line in enc.split("\r\n") {
        assert!(line.trim_start().len() <= utilify_rfc2047::MAX_WORD_LENGTH);
    }
    let unlimited = DecodeOptions::STRICT.with_max_word_length(None);
    assert_eq!(with(&enc, &unlimited), text);
    // Stateful charsets re-encode at most a word per character.
    let jis = opts.with_charset(Charset::from_name("ISO-2022-JP").unwrap());
    let text = "日本語".repeat(20_000);
    let enc = encode_with(&text, &jis).unwrap();
    assert_eq!(with(&enc, &unlimited), text);
}

/// Words in the registered charsets carry only their repertoire.
#[test]
fn registered_charsets_in_words() {
    let gb2312 = Enc::new().with_charset(Charset::from_name("GB2312").unwrap());
    assert_eq!(
        err(encode_with("中丂", &gb2312)),
        (ErrorKind::Unencodable { character: '丂' }, 3)
    );
    assert!(err(decode(b"=?GB2312?Q?=81=40?=")) == (ErrorKind::Undecodable, 0));
    assert_eq!(lenient("=?GB2312?Q?=81=40?="), "丂");
    assert_eq!(lenient("=?EUC-KR?Q?=81A?="), "갂");
    let ucs2 = Enc::new().with_charset(Charset::from_name("ISO-10646-UCS-2").unwrap());
    assert!(matches!(
        encode_with("😀", &ucs2).map_err(|e| e.kind()),
        Err(ErrorKind::Unencodable { .. })
    ));
    assert!(matches!(
        decode(b"=?ISO-10646-UCS-2?B?2D3eAA==?=").map_err(|e| e.kind()),
        Err(ErrorKind::Undecodable)
    ));
}

/// §3: a code-switching charset must select ASCII again by the end of each
/// word.
#[test]
fn stateful_charsets_end_in_ascii() {
    for (input, ok) in [
        ("=?ISO-2022-JP?Q?=1B$B$=22?=", false),
        ("=?ISO-2022-JP?Q?=1B$B$=22=1B(B?=", true),
        ("=?ISO-2022-JP?Q?=1B$B$=22=1B(J?=", false),
        ("=?ISO-2022-JP?Q?=1B(Ja?=", false),
        ("=?ISO-2022-JP?Q?a?=", true),
        ("=?ISO-2022-KR?Q?=1B$)C=0E0!?=", false),
        ("=?ISO-2022-KR?Q?=1B$)C=0E0!=0F?=", true),
        ("=?HZ-GB-2312?Q?~{VP?=", false),
        ("=?HZ-GB-2312?Q?~{VP~}?=", true),
        ("=?HZ-GB-2312?Q?~~a?=", true),
        // UTF-7 (RFC 2152): a shifted run must be closed within the word.
        ("=?UTF-7?Q?+AOk?=", false),
        ("=?UNICODE-1-1-UTF-7?Q?+AOk?=", false),
        ("=?UTF-7?Q?+AOk-?=", true),
        ("=?UTF-7?Q?+AOk.?=", true),
        ("=?UTF-7?Q?a+-b?=", true),
    ] {
        let got = decode(input.as_bytes());
        if ok {
            got.unwrap_or_else(|e| panic!("{input}: {e}"));
        } else {
            assert_eq!(err(got), (ErrorKind::NotEndingInAscii, 0), "{input}");
        }
        // Lenient decoding does not check.
        decode_with(input.as_bytes(), &DecodeOptions::LENIENT).unwrap();
    }
    assert_eq!(lenient("=?ISO-2022-JP?Q?=1B$B$=22?="), "あ");
    assert_eq!(lenient("=?UTF-7?Q?+AOk?="), "é");
    // The encoder closes every shift in every word.
    for name in ["UTF-7", "UNICODE-1-1-UTF-7"] {
        let opts = Enc::new().with_charset(Charset::from_name(name).unwrap());
        for text in ["é", "éa", "aé", "é+x", &"é".repeat(60)] {
            let enc = encode_with(text, &opts).unwrap();
            assert_eq!(strict(&enc), text, "{enc}");
        }
    }
}

/// Strict = the registered charsets as their standards define them;
/// lenient = the Windows code page for each charset.
#[test]
fn registered_cjk_charsets_in_words() {
    for (input, strict_result, lenient_result) in [
        ("=?Shift_JIS?Q?=81=60?=", Some("\u{301C}"), "\u{FF5E}"),
        ("=?EUC-JP?Q?=A1=C1?=", Some("\u{301C}"), "\u{FF5E}"),
        (
            "=?ISO-2022-JP?Q?=1B$B!A=1B(B?=",
            Some("\u{301C}"),
            "\u{FF5E}",
        ),
        ("=?Windows-31J?Q?=81=60?=", Some("\u{FF5E}"), "\u{FF5E}"),
        ("=?KS_C_5601-1987?Q?=81A?=", None, "갂"),
        ("=?KS_C_5601-1987?Q?=B0=A1?=", Some("가"), "가"),
        ("=?Big5?Q?=A3=E1?=", None, "€"),
        ("=?Big5?Q?=F9=D6?=", None, "碁"),
        ("=?Big5?Q?=A4=A4?=", Some("中"), "中"),
    ] {
        match strict_result {
            Some(text) => assert_eq!(strict(input), text, "{input}"),
            None => assert!(
                matches!(
                    decode(input.as_bytes()).map_err(|e| e.kind()),
                    Err(ErrorKind::Undecodable)
                ),
                "{input}"
            ),
        }
        assert_eq!(lenient(input), lenient_result, "{input}");
    }
    let enc = |name: &str, text: &str| {
        encode_with(
            text,
            &Enc::new().with_charset(Charset::from_name(name).unwrap()),
        )
    };
    assert_eq!(
        enc("Shift_JIS", "\u{301C}").unwrap(),
        "=?Shift_JIS?Q?=81=60?="
    );
    assert!(enc("Shift_JIS", "\u{FF5E}").is_err());
    assert!(enc("KS_C_5601-1987", "갂").is_err());
    assert!(enc("Big5", "€").is_err());
    assert!(enc("Big5", "碁").is_err());
}

/// §2 syntax of `EncodedWord::parse`: printable ASCII encoded-text, and no
/// `\` in the charset (verified erratum 506 adds it to `especials`).
#[test]
fn encoded_word_syntax() {
    use utilify_rfc2047::EncodedWord;
    for (word, error) in [
        ("=?UTF-8?Q?é?=", (ErrorKind::InvalidEncodedText, 10)),
        ("=?UTF-8?Q?a\0?=", (ErrorKind::InvalidEncodedText, 11)),
        ("=?UTF-8?Q?a\x7F?=", (ErrorKind::InvalidEncodedText, 11)),
        ("=?UTF\\8?Q?a?=", (ErrorKind::InvalidCharsetName, 0)),
        ("=?UTF\08?Q?a?=", (ErrorKind::InvalidCharsetName, 0)),
    ] {
        assert_eq!(err(EncodedWord::parse(word)), error, "{word:?}");
        assert_eq!(err(decode(word)), error, "{word:?}");
    }
    assert_eq!(lenient("=?UTF\\8?Q?a?="), "=?UTF\\8?Q?a?=");
}

/// ISO-2022-CN and ISO-2022-CN-EXT are not supported (RFC 1922 §1.2 needs
/// CNS 11643): words in them behave like unknown charsets.
#[test]
fn iso_2022_cn_unsupported() {
    for name in ["ISO-2022-CN", "ISO-2022-CN-EXT"] {
        assert!(Charset::from_name(name).is_none(), "{name}");
        let word = format!("=?{name}?Q?=1B$=29G=0EG=28=5FP=0F?=");
        assert_eq!(err(decode(&word)), (ErrorKind::UnknownCharset, 0));
        assert_eq!(lenient(&word), word);
    }
}
