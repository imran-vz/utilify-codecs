//! The general API: tokens, borrowing, sinks, charset backends, the encoder's
//! modes and field folding, errors.
#![cfg(feature = "codepages")]
#![allow(clippy::unwrap_used, clippy::panic, missing_docs)]

use std::borrow::Cow;
use std::fmt;

use utilify_rfc2047::{
    BasicCharset, BasicCharsets, Charset, CharsetDecoder, CharsetEncoder, CharsetError, CodePages,
    Context, DecodeOptions, Decoder, EncodeMode, EncodeOptions, Encoder, Encoding, Error,
    ErrorKind, Placement, Strictness, TokenKind, decode, decode_with, encode, encode_with, tokens,
    unfold,
};

fn kinds(text: &str, opts: &DecodeOptions) -> Vec<(&'static str, String)> {
    tokens(text, opts)
        .map(|t| {
            let t = t.unwrap();
            let kind = match t.kind() {
                TokenKind::Text => "text",
                TokenKind::Space => "space",
                TokenKind::Word { .. } => "word",
                _ => "other",
            };
            (kind, t.as_str().to_owned())
        })
        .collect()
}

#[test]
fn tokens_kinds_and_offsets() {
    let s = |k: &'static str, t: &str| (k, t.to_owned());
    assert_eq!(
        kinds(
            "Re: =?UTF-8?Q?a?= \r\n =?UTF-8?Q?b?= x",
            &DecodeOptions::STRICT
        ),
        [
            s("text", "Re: "),
            s("word", "=?UTF-8?Q?a?="),
            s("space", " \r\n "),
            s("word", "=?UTF-8?Q?b?="),
            s("text", " x"),
        ]
    );
    assert!(kinds("", &DecodeOptions::STRICT).is_empty());
    assert_eq!(kinds("plain", &DecodeOptions::STRICT), [s("text", "plain")]);
    // Not a word where it stands: part of the text.
    assert_eq!(
        kinds("(=?UTF-8?Q?a?=)", &DecodeOptions::STRICT),
        [s("text", "(=?UTF-8?Q?a?=)")]
    );
    // Placements.
    let opts = DecodeOptions::STRICT.with_context(Context::AddressList);
    let placements: Vec<Placement> = tokens("=?UTF-8?Q?a?= <x@y> (=?UTF-8?Q?b?=)", &opts)
        .filter_map(|t| match t.unwrap().kind() {
            TokenKind::Word { placement, .. } => Some(placement),
            _ => None,
        })
        .collect();
    assert_eq!(placements, [Placement::Phrase, Placement::Comment]);
    // Offsets and words.
    let t: Vec<_> = tokens("x =?UTF-8?B?w6k=?=", &DecodeOptions::STRICT)
        .map(Result::unwrap)
        .collect();
    assert_eq!((t[1].offset(), t[1].end()), (2, 18));
    let word = t[1].word().unwrap();
    assert_eq!(word.as_str(), "=?UTF-8?B?w6k=?=");
    assert_eq!(word.to_string(), word.as_str());
    assert_eq!(word.encoding(), Encoding::B);
    assert!(t[0].word().is_none());
}

#[test]
fn tokens_errors_end_the_iteration() {
    let mut it = tokens("ok =?UTF-8?X?a?= =?UTF-8?Q?b?=", &DecodeOptions::STRICT);
    assert_eq!(it.next().unwrap().unwrap().as_str(), "ok ");
    let e = it.next().unwrap().unwrap_err();
    assert_eq!((e.kind(), e.offset()), (ErrorKind::UnknownEncoding, 3));
    assert!(it.next().is_none());
    assert!(it.next().is_none());
    // Lenient: malformed words are text.
    assert_eq!(
        kinds("ok =?UTF-8?X?a?= =?UTF-8?Q?b?=", &DecodeOptions::LENIENT),
        [
            ("text", "ok =?UTF-8?X?a?= ".to_owned()),
            ("word", "=?UTF-8?Q?b?=".to_owned())
        ]
    );
    // Tokens do not check charsets or encoded-text.
    assert_eq!(
        kinds("=?x-none?Q?=ZZ?=", &DecodeOptions::LENIENT)[0].0,
        "word"
    );
    let e = tokens(
        "=?UTF-8?Q?a?=<a@b>",
        &DecodeOptions::STRICT.with_context(Context::Phrase),
    )
    .next()
    .unwrap()
    .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::NotDelimited);
}

#[test]
fn borrowed_when_nothing_to_do() {
    for text in ["", "plain text", "a=b?c", "x\r\ny", "(comment) <a@b>"] {
        assert!(
            matches!(decode(text).unwrap(), Cow::Borrowed(t) if t == text),
            "{text:?}"
        );
    }
    let structured = DecodeOptions::STRICT.with_context(Context::Structured);
    assert!(matches!(
        decode_with("text/plain", &structured).unwrap(),
        Cow::Borrowed(_)
    ));
    let literal = DecodeOptions::STRICT
        .with_context(Context::Literal)
        .with_unfold(false);
    assert!(matches!(
        decode_with("from =?UTF-8?Q?a?=\r\n by x", &literal).unwrap(),
        Cow::Borrowed(_)
    ));
    // Unfolding or decoding allocates.
    assert!(matches!(decode("a\r\n b").unwrap(), Cow::Owned(t) if t == "a b"));
    assert!(matches!(decode("=?UTF-8?Q?a?=").unwrap(), Cow::Owned(_)));
    // Lenient input that is not UTF-8.
    assert_eq!(
        decode_with(b"caf\xE9", &DecodeOptions::LENIENT).unwrap(),
        "caf\u{FFFD}"
    );
}

#[test]
fn context_literal() {
    let opts = DecodeOptions::STRICT.with_context(Context::Literal);
    assert_eq!(
        decode_with("from =?UTF-8?Q?a?=\r\n by x", &opts).unwrap(),
        "from =?UTF-8?Q?a?= by x"
    );
    assert_eq!(Context::for_field("RECEIVED"), Context::Literal);
    assert_eq!(Context::for_field("Keywords"), Context::Phrase);
    assert_eq!(Context::for_field("resent-cc"), Context::AddressList);
    assert_eq!(Context::for_field("Message-ID"), Context::Structured);
    assert_eq!(Context::for_field("X-Mailer"), Context::Unstructured);
    assert_eq!(
        Context::for_field("Content-Description"),
        Context::Unstructured
    );
}

/// A sink that fails after `n` writes.
struct Failing(usize, String);

impl fmt::Write for Failing {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        if self.0 == 0 {
            return Err(fmt::Error);
        }
        self.0 -= 1;
        self.1.push_str(s);
        Ok(())
    }
}

#[test]
fn sinks() {
    let decoder = Decoder::new(CodePages, DecodeOptions::STRICT);
    let input = "a =?UTF-8?Q?b?= \r\n c";
    let mut s = String::from(">");
    decoder.decode_into(input, &mut s).unwrap();
    assert_eq!(s, ">a b  c");
    // Unchanged on error.
    let mut s = String::from(">");
    assert!(decoder.decode_into("a =?x?Q?b?=", &mut s).is_err());
    assert_eq!(s, ">");
    let mut f = Failing(100, String::new());
    decoder.decode_to_fmt(input, &mut f).unwrap();
    assert_eq!(f.1, "a b  c");
    let e = decoder
        .decode_to_fmt(input, &mut Failing(0, String::new()))
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Write);

    let encoder = Encoder::new(BasicCharset::Utf8);
    let mut s = String::from(">");
    encoder.encode_into("é", &mut s).unwrap();
    assert_eq!(s, ">=?UTF-8?Q?=C3=A9?=");
    let mut s = String::from(">");
    assert!(
        Encoder::new(BasicCharset::UsAscii)
            .encode_into("é", &mut s)
            .is_err()
    );
    assert_eq!(s, ">");
    let mut f = Failing(100, String::new());
    encoder.encode_to_fmt("a é", &mut f).unwrap();
    assert_eq!(f.1, "a =?UTF-8?Q?=C3=A9?=");
    let e = encoder
        .encode_to_fmt("a é", &mut Failing(0, String::new()))
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Write);
    let mut s = String::from(">");
    encoder.encode_field_into("X-A", "b", &mut s).unwrap();
    assert_eq!(s, ">X-A: b");
}

#[test]
fn join_adjacent() {
    let input = "=?UTF-8?Q?caf=C3?= =?utf-8?Q?=A9?= =?UTF-8?B?IQ==?=";
    let strict = DecodeOptions::STRICT;
    assert_eq!(decode(input).unwrap_err().kind(), ErrorKind::Undecodable);
    assert_eq!(
        decode_with(input, &strict.with_join_adjacent(true)).unwrap(),
        "café!"
    );
    // Different charsets or languages are not joined.
    let opts = DecodeOptions::LENIENT;
    assert_eq!(
        decode_with("=?UTF-8?Q?=C3?= =?ISO-8859-1?Q?=A9?=", &opts).unwrap(),
        "\u{FFFD}©"
    );
    assert_eq!(
        decode_with("=?UTF-8*en?Q?=C3?= =?UTF-8?Q?=A9?=", &opts).unwrap(),
        "\u{FFFD}\u{FFFD}"
    );
    // Text in between ends a group.
    assert_eq!(
        decode_with("=?UTF-8?Q?=C3?= x =?UTF-8?Q?=A9?=", &opts).unwrap(),
        "\u{FFFD} x \u{FFFD}"
    );
    // A group in an unknown charset stays as it is, white space included.
    assert_eq!(
        decode_with("a =?x-u?Q?b?= =?x-u?Q?c?= d", &opts).unwrap(),
        "a =?x-u?Q?b?= =?x-u?Q?c?= d"
    );
    // Never in code-switching or byte-order-mark charsets: each word
    // starts afresh (RFC 2047 §3, RFC 2781 §4.3).
    assert_eq!(
        decode_with("=?ISO-2022-JP?Q?=1B$B$?= =?ISO-2022-JP?Q?=22=1B(B?=", &opts).unwrap(),
        "\u{FFFD}\""
    );
    for (input, expected) in [
        ("=?UTF-16?Q?=FE=FF=00a?= =?UTF-16?Q?=FF=FEb=00?=", "ab"),
        ("=?UTF-16?Q?=FE=FF=00a?= =?UTF-16?Q?=FE=FF=00b?=", "ab"),
    ] {
        assert_eq!(decode(input).unwrap(), expected);
        assert_eq!(decode_with(input, &opts).unwrap(), expected);
    }
    // Words that decode on their own are never joined: a valid word
    // followed by a word starting with a stray continuation byte.
    assert_eq!(
        decode_with("=?UTF-8?Q?=C3=A9?= =?UTF-8?Q?=A9a?=", &opts).unwrap(),
        "é\u{FFFD}a"
    );
    // A split character inside longer text, across three words.
    assert_eq!(
        decode_with(
            "=?UTF-8?Q?a=F0=9F?= =?UTF-8?Q?=98?= =?UTF-8?Q?=80b?=",
            &opts
        )
        .unwrap(),
        "a😀b"
    );
    // At most four words are joined.
    assert_eq!(
        decode_with(
            "=?UTF-8?Q?=C3?= =?UTF-8?Q?=C3?= =?UTF-8?Q?=C3?= =?UTF-8?Q?=C3?= =?UTF-8?Q?=A9?=",
            &opts
        )
        .unwrap(),
        "\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}"
    );
}

#[test]
fn lenient_failed_words_keep_their_white_space() {
    let opts = DecodeOptions::LENIENT.with_join_adjacent(false);
    for (input, expected) in [
        ("=?UTF-8?Q?a?= =?x?Q?b?= =?UTF-8?Q?c?=", "a =?x?Q?b?= c"),
        (
            "=?UTF-8?Q?a?= =?UTF-8?B?!!!!?= =?UTF-8?Q?c?=",
            "a =?UTF-8?B?!!!!?= c",
        ),
        ("=?UTF-8?Q?a?=  =?UTF-8?Q?b?=", "ab"),
    ] {
        assert_eq!(decode_with(input, &opts).unwrap(), expected, "{input}");
    }
}

#[test]
fn error_details() {
    let e = decode("Subject text\r\n =?UTF-8?Q?=FF?=").unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Undecodable);
    assert_eq!((e.offset(), e.line(), e.column()), (15, 2, 2));
    assert_eq!(e.charset(), Some("UTF-8"));
    assert_eq!(
        e.charset_error(),
        Some(&CharsetError::Undecodable {
            position: 0,
            length: 1
        })
    );
    assert!(std::error::Error::source(&e).is_some());
    assert!(e.to_string().contains("byte 15"), "{e}");
    let io: std::io::Error = e.clone().into();
    assert_eq!(io.kind(), std::io::ErrorKind::InvalidData);
    let inner = io.get_ref().unwrap().downcast_ref::<Error>().unwrap();
    assert_eq!(inner, &e);

    let e = decode("=?ISO-2022-JP?Q?=1B$B$=22?=").unwrap_err();
    assert_eq!(e.kind(), ErrorKind::NotEndingInAscii);
    assert_eq!(
        e.charset_error(),
        Some(&CharsetError::NotEndingInAscii { position: 0 })
    );
    let e = decode(b"ab\n\xFF").unwrap_err();
    assert_eq!(
        (e.kind(), e.offset(), e.line(), e.column()),
        (ErrorKind::InvalidUtf8, 3, 2, 1)
    );
    // An unknown charset is reported before invalid encoded-text.
    let e = decode("=?x-none?Q?=ZZ?=").unwrap_err();
    assert_eq!(e.kind(), ErrorKind::UnknownCharset);
    // Every kind has a message.
    for kind_input in ["=?a?Q?b c?=", "=?=", "x"] {
        let e = utilify_rfc2047::EncodedWord::parse(kind_input).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Malformed);
        assert!(!e.to_string().is_empty());
    }
    fn send_sync<T: Send + Sync + 'static>() {}
    send_sync::<Error>();
    send_sync::<CharsetError>();
    send_sync::<Decoder<CodePages>>();
    send_sync::<Encoder<Charset>>();
    send_sync::<utilify_rfc2047::Tokens<'static>>();
}

/// A backend for one private charset.
struct Rot13;

impl CharsetDecoder for Rot13 {
    fn decode(
        &self,
        name: &str,
        octets: &[u8],
        _: Strictness,
        out: &mut String,
    ) -> Result<(), CharsetError> {
        if !name.eq_ignore_ascii_case("x-rot13") {
            return Err(CharsetError::UnknownCharset);
        }
        out.extend(octets.iter().map(|&b| match b {
            b'a'..=b'z' => char::from((b - b'a' + 13) % 26 + b'a'),
            _ => char::from(b),
        }));
        Ok(())
    }
}

impl CharsetEncoder for Rot13 {
    fn name(&self) -> &str {
        "x-rot13"
    }
    fn encode(&self, text: &str, out: &mut Vec<u8>) -> Result<(), CharsetError> {
        for (position, c) in text.char_indices() {
            match c {
                'a'..='z' => out.push((c as u8 - b'a' + 13) % 26 + b'a'),
                ' ' => out.push(b' '),
                _ => {
                    return Err(CharsetError::Unencodable {
                        position,
                        character: c,
                    });
                }
            }
        }
        Ok(())
    }
}

/// A charset name that is not a token.
struct BadName;

impl CharsetEncoder for BadName {
    fn name(&self) -> &str {
        "x*y"
    }
    fn encode(&self, text: &str, out: &mut Vec<u8>) -> Result<(), CharsetError> {
        out.extend_from_slice(text.as_bytes());
        Ok(())
    }
}

#[test]
fn custom_backends() {
    let both = Decoder::new((Rot13, BasicCharsets), DecodeOptions::STRICT);
    assert_eq!(
        both.decode("=?x-rot13?Q?uryyb?= =?UTF-8?Q?_=C3=A9?=")
            .unwrap(),
        "hello é"
    );
    assert_eq!(
        both.decode("=?KOI8-R?Q?a?=").unwrap_err().kind(),
        ErrorKind::UnknownCharset
    );
    // Trait objects and references.
    let dynamic: Box<dyn CharsetDecoder + Send + Sync> = Box::new(Rot13);
    assert_eq!(
        Decoder::new(dynamic, DecodeOptions::STRICT)
            .decode("=?x-rot13?Q?n?=")
            .unwrap(),
        "a"
    );
    assert_eq!(
        Decoder::new(&CodePages, DecodeOptions::STRICT)
            .decode("=?KOI8-R?Q?=F0?=")
            .unwrap(),
        "П"
    );
    // A stateful-by-default encoder (re-encodes each word) works too.
    let enc = Encoder::new(Rot13)
        .encode_field("Subject", "hello world")
        .unwrap();
    assert_eq!(enc, "Subject: hello world");
    let enc = Encoder::new(Rot13)
        .with_options(EncodeOptions::new().with_mode(EncodeMode::Always))
        .encode(&"ab ".repeat(40))
        .unwrap();
    assert!(enc.split("\r\n").all(|l| l.len() <= 76));
    assert_eq!(both.decode(&enc).unwrap(), "ab ".repeat(40));
    let e = Encoder::new(Rot13)
        .with_options(EncodeOptions::new().with_mode(EncodeMode::Always))
        .encode("ab!")
        .unwrap_err();
    assert_eq!(
        (e.kind(), e.offset()),
        (ErrorKind::Unencodable { character: '!' }, 2)
    );
    assert_eq!(e.charset(), Some("x-rot13"));
    let e = Encoder::new(BadName)
        .with_options(EncodeOptions::new().with_mode(EncodeMode::Always))
        .encode("a")
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InvalidCharsetName);
    let boxed: Box<dyn CharsetEncoder> = Box::new(BasicCharset::Iso8859_1);
    assert_eq!(
        Encoder::new(boxed).encode("é").unwrap(),
        "=?ISO-8859-1?Q?=E9?="
    );
}

/// The built-in charsets agree with `utilify-codepages` on every octet.
#[test]
fn basic_charsets_match_code_pages() {
    let all: Vec<u8> = (0..=255).collect();
    let mut samples: Vec<Vec<u8>> = vec![all.clone(), b"plain".to_vec()];
    samples.push("é€😀".as_bytes().to_vec());
    samples.push(b"\xC3".to_vec());
    samples.push(b"a\xF0\x9F\x98b\xED\xA0\x80".to_vec());
    for name in [
        "US-ASCII",
        "ISO-8859-1",
        "UTF-8",
        "latin1",
        "csASCII",
        "csUTF8",
    ] {
        for strictness in [Strictness::Strict, Strictness::Lenient] {
            for octets in &samples {
                let mut a = String::new();
                let mut b = String::new();
                let ra = BasicCharsets.decode(name, octets, strictness, &mut a);
                let rb = CodePages.decode(name, octets, strictness, &mut b);
                assert_eq!(ra.is_ok(), rb.is_ok(), "{name} {strictness:?} {octets:?}");
                if ra.is_ok() {
                    assert_eq!(a, b, "{name} {strictness:?}");
                } else {
                    assert_eq!(ra, rb, "{name} {strictness:?} {octets:?}");
                }
            }
        }
    }
    for c in ['a', 'é', 'ÿ', 'Ā', '€', '😀', '\0', '\u{7F}', '\u{80}'] {
        for basic in [
            BasicCharset::UsAscii,
            BasicCharset::Iso8859_1,
            BasicCharset::Utf8,
        ] {
            let mut a = Vec::new();
            let ra = basic.encode(&c.to_string(), &mut a);
            let cs = Charset::from_name(basic.mime_name()).unwrap();
            let rb = cs.encode(&c.to_string());
            assert_eq!(ra.is_ok(), rb.is_ok(), "{basic} {c:?}");
            if let Ok(b) = rb {
                assert_eq!(a, b);
            }
        }
    }
    assert_eq!("UTF-8".parse::<BasicCharset>(), Ok(BasicCharset::Utf8));
    assert_eq!(
        "KOI8-R".parse::<BasicCharset>(),
        Err(CharsetError::UnknownCharset)
    );
    assert_eq!("koi8-r".parse::<Charset>().unwrap().name(), "KOI8-R");
    assert_eq!("q".parse::<Encoding>().unwrap(), Encoding::Q);
    assert!("X".parse::<Encoding>().is_err());
}

#[test]
fn encoder_as_needed() {
    for (text, expected) in [
        ("Hello world", "Hello world"),
        ("Re: Grüße", "Re: =?UTF-8?Q?Gr=C3=BC=C3=9Fe?="),
        // Adjacent runs to encode are one encoded sequence (§6.2).
        ("é ü x", "=?UTF-8?Q?=C3=A9_=C3=BC?= x"),
        ("a\tb  é", "a\tb  =?UTF-8?Q?=C3=A9?="),
        // Text that looks like an encoded-word is encoded (§5).
        ("=?x?Q?y?=", "=?UTF-8?Q?=3D=3Fx=3FQ=3Fy=3F=3D?="),
        // Control characters, line breaks.
        ("a\r\nb", "=?UTF-8?Q?a=0D=0Ab?="),
        ("  lead", "  lead"),
        ("trail é  ", "trail =?UTF-8?Q?=C3=A9__?="),
    ] {
        assert_eq!(encode(text), expected, "{text:?}");
        assert_eq!(decode(&encode(text)).unwrap(), text, "{text:?}");
    }
    // Phrases: only atoms stay literal.
    let phrase = EncodeOptions::new().with_placement(Placement::Phrase);
    assert_eq!(
        encode_with("Doe, John", &phrase).unwrap(),
        "=?UTF-8?Q?Doe=2C?= John"
    );
    assert_eq!(encode_with("O'Neil", &phrase).unwrap(), "O'Neil");
    let as_phrase = DecodeOptions::STRICT.with_context(Context::Phrase);
    assert_eq!(
        decode_with(&encode_with("Doe, John", &phrase).unwrap(), &as_phrase).unwrap(),
        "Doe, John"
    );
    // Comments: no parentheses or backslashes.
    let comment = EncodeOptions::new().with_placement(Placement::Comment);
    assert_eq!(
        encode_with("a (b)", &comment).unwrap(),
        "a =?UTF-8?Q?=28b=29?="
    );
    // A literal longer than RFC 5322 allows on a line (998) is encoded.
    assert!(encode(&"x".repeat(999)).starts_with("=?UTF-8?Q?"));
    assert_eq!(encode(&"x".repeat(998)), "x".repeat(998));
    // After a fold the line also holds the white space before the run.
    let enc = encode(&format!("a {}", "x".repeat(991)));
    assert!(enc.contains("=?UTF-8?Q?"));
    assert!(enc.split("\r\n").all(|l| l.len() <= 998));
    let text = format!("a {}", "x".repeat(990));
    assert_eq!(encode(&text), format!("a\r\n {}", "x".repeat(990)));
}

/// Whatever the text, the default encoder keeps every line within 998
/// characters, lines with words within 76, and never drops input.
#[test]
fn encoder_never_drops_input() {
    let cases = [
        format!("{}é", " ".repeat(70)),
        format!("a{}é", " ".repeat(70)),
        " ".repeat(1000),
        format!("{}x", " ".repeat(1000)),
        format!("{} é", "x".repeat(997)),
        format!("é {}", "x".repeat(100)),
        format!("x{}y", "\t".repeat(500)),
        format!("é{}ü", " ".repeat(300)),
        "x".repeat(5000),
        " ".repeat(9),
        format!("a{}", " ".repeat(9)),
    ];
    for text in &cases {
        let enc = encode(text);
        assert_eq!(decode(&enc).unwrap(), *text, "{enc:?}");
        for line in enc.split("\r\n") {
            assert!(line.len() <= 998, "{}", line.len());
            assert!(line.len() <= 76 || !line.contains("=?"), "{line:?}");
            assert!(
                !line.is_empty() && line.bytes().any(|c| c != b' ' && c != b'\t')
                    || enc.split("\r\n").count() == 1,
                "white-space-only line in {enc:?}"
            );
        }
        let field = Encoder::new(BasicCharset::Utf8)
            .encode_field("Subject", text)
            .unwrap();
        assert!(field.split("\r\n").all(|l| l.len() <= 998), "{field:?}");
    }
    // Trailing white space counts toward the line (review round 2).
    for (text, offset) in [
        (format!("{} ", "x".repeat(998)), 0),
        (format!("{}{}", "x".repeat(998), " ".repeat(8)), 0),
        (format!("{}{}", "x".repeat(990), " ".repeat(8)), 0),
        (format!("{} ", "x".repeat(989)), 9),
        (format!("é {}{}", "x".repeat(990), " ".repeat(8)), 0),
        (format!("é {}{}", "x".repeat(989), " ".repeat(30)), 0),
        (" ".repeat(9), 70),
        (" ".repeat(2), 998),
        (format!(" {}", "é".repeat(20)), 998),
    ] {
        let opts = EncodeOptions::new().with_first_line_offset(offset);
        let enc = encode_with(&text, &opts).unwrap();
        for (k, line) in enc.split("\r\n").enumerate() {
            let len = line.len() + if k == 0 { offset } else { 0 };
            assert!(len <= 998 || line.is_empty() && k == 0, "{len} in {enc:?}");
            assert!(k == 0 || line.bytes().any(|c| c != b' '), "{enc:?}");
        }
        // Exactly the text: a fold uses white space the text has.
        assert_eq!(decode(&enc).unwrap(), text, "{enc:?}");
    }
    let field = Encoder::new(BasicCharset::Utf8)
        .encode_field("Subject", &"x".repeat(997))
        .unwrap();
    assert!(field.split("\r\n").all(|l| l.len() <= 998), "{field:?}");
    // Offsets are clamped; no overflow.
    // With no room after the offset and no white space of the text's own
    // to fold at, a body cannot be written without adding a SPACE: NoRoom.
    let opts = EncodeOptions::new().with_first_line_offset(usize::MAX);
    assert_eq!(opts.first_line_offset(), utilify_rfc2047::MAX_LINE_LENGTH);
    for text in [" ", "x", "é"] {
        let e = encode_with(text, &opts).unwrap_err();
        assert_eq!((e.kind(), e.offset()), (ErrorKind::NoRoom, 0), "{text:?}");
    }
    // A field folds in place of the space after the colon.
    let name = format!("X-{}", "n".repeat(990));
    let field = Encoder::new(BasicCharset::Utf8)
        .encode_field(&name, "é")
        .unwrap();
    assert_eq!(field, format!("{name}:\r\n =?UTF-8?Q?=C3=A9?="));
    let field = Encoder::new(BasicCharset::Utf8)
        .encode_field(&name, " ")
        .unwrap();
    assert_eq!(field, format!("{name}:  "));
    let name = format!("X-{}", "n".repeat(994));
    let field = Encoder::new(BasicCharset::Utf8)
        .encode_field(&name, " ")
        .unwrap();
    assert_eq!(field, format!("{name}:\r\n =?UTF-8?Q?_?="));
}

/// Impossible budgets fail before anything is written; caller buffers are
/// unchanged on error, capacity included.
#[test]
fn errors_leave_destinations_untouched() {
    let enc =
        Encoder::new(BasicCharset::Utf8).with_options(EncodeOptions::new().with_max_word_length(0));
    let mut out = String::new();
    let e = enc.encode_to_fmt("hello é", &mut out).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::NoRoom);
    assert_eq!(out, "");
    let mut s = String::from("x");
    assert!(enc.encode_field_into("Subject", "é", &mut s).is_err());
    assert_eq!(s, "x");
    let mut v = vec![42u8; 1 << 20];
    let cap = v.capacity();
    let w = utilify_rfc2047::EncodedWord::parse("=?UTF-8?B?!!!!?=").unwrap();
    assert!(
        w.decode_octets_into(Strictness::Strict, Placement::Text, &mut v)
            .is_err()
    );
    assert_eq!((v.len(), v.capacity()), (1 << 20, cap));
    let mut s = "y".repeat(1 << 20);
    let cap = s.capacity();
    let decoder = Decoder::new(CodePages, DecodeOptions::STRICT);
    assert!(decoder.decode_into("a =?UTF-8?Q?=FF?=", &mut s).is_err());
    assert_eq!((s.len(), s.capacity()), (1 << 20, cap));
    let mut f = String::new();
    assert!(
        decoder
            .decode_to_fmt("a =?UTF-8?Q?b?= =?UTF-8?Q?=FF?=", &mut f)
            .is_err()
    );
    assert_eq!(f, "");
    let mut s = String::from("z");
    assert!(
        BasicCharset::Utf8
            .decode_into(b"a\xFF", Strictness::Strict, &mut s)
            .is_err()
    );
    assert_eq!(s, "z");
    let mut v = b"z".to_vec();
    assert!(BasicCharset::UsAscii.encode("abé", &mut v).is_err());
    assert_eq!(v, b"z");
}

/// Encoding errors carry the line and column of the text being encoded.
#[test]
fn encoder_error_location() {
    let e = Encoder::new(BasicCharset::UsAscii)
        .with_options(EncodeOptions::new().with_mode(EncodeMode::Always))
        .encode("a\né")
        .unwrap_err();
    assert_eq!((e.offset(), e.line(), e.column()), (2, 2, 1));
}

#[test]
fn encoder_folding() {
    let text = "word ".repeat(30) + "é";
    let enc = encode(&text);
    for line in enc.split("\r\n") {
        assert!(line.len() <= 76, "{line:?}");
    }
    // Folding only inserts CRLF before existing white space.
    assert_eq!(unfold(&enc), text.replace('é', "=?UTF-8?Q?=C3=A9?="));
    // Line length option.
    let narrow = EncodeOptions::new().with_line_length(40);
    let enc = encode_with(&("é".repeat(30)), &narrow).unwrap();
    assert!(enc.split("\r\n").all(|l| l.len() <= 40), "{enc}");
    assert_eq!(decode(&enc).unwrap(), "é".repeat(30));
    assert_eq!(
        EncodeOptions::new().with_line_length(5000).line_length(),
        998
    );
    // Without folding: one line.
    let flat = EncodeOptions::new().with_folding(false);
    assert!(!encode_with(&text, &flat).unwrap().contains('\n'));
}

#[test]
fn encode_fields() {
    let utf8 = Encoder::new(BasicCharset::Utf8);
    assert_eq!(utf8.encode_field("Subject", "").unwrap(), "Subject:");
    assert_eq!(utf8.encode_field("Subject", "Hi").unwrap(), "Subject: Hi");
    for bad in ["", "Sub ject", "Sub:ject", "Subjé", &"x".repeat(998)] {
        assert_eq!(
            utf8.encode_field(bad, "x").unwrap_err().kind(),
            ErrorKind::InvalidFieldName,
            "{bad:?}"
        );
    }
    // A long field name leaves no room for a word on the first line.
    let name = "X-".to_owned() + &"n".repeat(70);
    let field = utf8.encode_field(&name, "é").unwrap();
    assert_eq!(field, format!("{name}:\r\n =?UTF-8?Q?=C3=A9?="));
    let b = Encoder::new(Charset::from_name("ISO-2022-JP").unwrap())
        .with_options(EncodeOptions::new().with_encoding(Encoding::B));
    let field = b
        .encode_field("Subject", &"日本語のテキスト".repeat(5))
        .unwrap();
    assert!(field.split("\r\n").all(|l| l.len() <= 76), "{field}");
    let body = &field["Subject: ".len()..];
    assert_eq!(decode(body).unwrap(), "日本語のテキスト".repeat(5));
}

#[test]
fn encoded_word_api() {
    let word = utilify_rfc2047::EncodedWord::parse("=?UTF-8?q?a(?=").unwrap();
    let mut octets = vec![b'>'];
    word.decode_octets_into(Strictness::Strict, Placement::Text, &mut octets)
        .unwrap();
    assert_eq!(octets, b">a(");
    // Not allowed in a comment (erratum 504); unchanged on error.
    let e = word
        .decode_octets_into(Strictness::Strict, Placement::Comment, &mut octets)
        .unwrap_err();
    assert_eq!((e.kind(), e.offset()), (ErrorKind::InvalidEncodedText, 11));
    assert_eq!(octets, b">a(");
    let mut text = String::new();
    word.decode_into(
        &BasicCharsets,
        Strictness::Strict,
        Placement::Text,
        &mut text,
    )
    .unwrap();
    assert_eq!(text, "a(");
    assert_eq!(word.decode().unwrap(), "a(");
    assert_eq!(word.charset(), Some(Charset::UTF_8));
    let e = utilify_rfc2047::EncodedWord::parse("=?x-none?Q?a?=")
        .unwrap()
        .decode()
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::UnknownCharset);
}

#[test]
fn options_accessors() {
    let d = DecodeOptions::new()
        .with_context(Context::Phrase)
        .with_unfold(false)
        .with_max_word_length(Some(100))
        .with_join_adjacent(true)
        .with_strictness(Strictness::Lenient);
    assert_eq!(d.context(), Context::Phrase);
    assert!(!d.unfold());
    assert_eq!(d.max_word_length(), Some(100));
    assert!(d.join_adjacent());
    assert_eq!(d.strictness(), Strictness::Lenient);
    assert_eq!(DecodeOptions::default(), DecodeOptions::STRICT);
    let e = EncodeOptions::default()
        .with_encoding(Encoding::B)
        .with_mode(EncodeMode::Always)
        .with_placement(Placement::Comment)
        .with_language("en")
        .with_folding(false)
        .with_first_line_offset(3)
        .with_max_word_length(5000);
    assert_eq!(e.encoding(), Encoding::B);
    assert_eq!(e.mode(), EncodeMode::Always);
    assert_eq!(e.placement(), Placement::Comment);
    assert_eq!(e.language(), Some("en"));
    assert!(!e.folding());
    assert_eq!(e.first_line_offset(), 3);
    assert_eq!(e.max_word_length(), utilify_rfc2047::MAX_WORD_LENGTH);
    assert_eq!(Encoding::B.to_string(), "B");
    let enc = Encoder::new(BasicCharset::Utf8).with_options(e.clone());
    assert_eq!(enc.options(), &e);
    assert_eq!(enc.charset(), &BasicCharset::Utf8);
    let dec = Decoder::new(BasicCharsets, d);
    assert_eq!(dec.options(), &d);
    assert_eq!(dec.charsets(), &BasicCharsets);
}

/// Deeply nested comments: decoded iteratively on a small stack, through
/// tokens and the decoder.
#[test]
fn deep_nesting_on_small_stack() {
    let deep = format!(
        "{}=?UTF-8?Q?a?={}",
        "(".repeat(200_000),
        ")".repeat(200_000)
    );
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(move || {
            let opts = DecodeOptions::STRICT.with_context(Context::Structured);
            assert_eq!(tokens(&deep, &opts).count(), 3);
            let decoded = decode_with(&deep, &opts).unwrap();
            assert_eq!(decoded.len(), 400_001);
            let opts = DecodeOptions::LENIENT.with_context(Context::AddressList);
            assert_eq!(decode_with(&deep, &opts).unwrap().len(), 400_001);
        })
        .unwrap()
        .join()
        .unwrap();
}
