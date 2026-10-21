//! Property tests: round trips, stream == slice, no panics on arbitrary input.
#![cfg(feature = "std")]
#![allow(clippy::unwrap_used)]

mod common;

use std::borrow::Cow;
use std::io::{Read, Write};

use proptest::prelude::*;
use utilify_html_entities::{
    Context, DecodeOptions, EncodeOptions, Error, ErrorKind, EscapeSet, Names, Numeric,
    StreamDecoder, StreamEncoder, Unrepresentable, decode, decode_bytes, decode_into,
    decode_report, decode_report_to, decode_to, decode_with, encode_display, encode_into,
    encode_to, encode_with,
    io::{DecoderReader, DecoderWriter, EncoderReader, EncoderWriter},
};

/// Characters a numeric reference can't round-trip (13.2.5.84).
fn awkward(c: char) -> bool {
    let u = u32::from(c);
    u == 0
        || u == 0x0D
        || (u < 0x20 && !matches!(u, 0x09 | 0x0A | 0x0C))
        || (0x7F..=0x9F).contains(&u)
        || (0xFDD0..=0xFDEF).contains(&u)
        || (u & 0xFFFE) == 0xFFFE
}

fn text() -> impl Strategy<Value = String> {
    prop::collection::vec(
        prop_oneof![
            any::<char>(),
            prop::sample::select(vec![
                '&', ';', '#', 'x', 'a', '<', '"', '\'', '=', '0', '9', '\r', '\n', '\u{A0}'
            ]),
        ],
        0..40,
    )
    .prop_map(|v| v.into_iter().collect())
}

fn ref_soup() -> impl Strategy<Value = String> {
    prop::collection::vec(
        prop_oneof![
            Just("&".to_string()),
            Just("&#".to_string()),
            Just("&#x".to_string()),
            Just(";".to_string()),
            Just("=".to_string()),
            Just("\r\n".to_string()),
            "[a-zA-Z0-9]{1,8}",
            "[0-9a-fA-F]{1,12}",
            any::<char>().prop_map(String::from),
            prop::sample::select(vec![
                "amp", "not", "notin", "lt", "AElig", "nGt", "frac12", "Counter"
            ])
            .prop_map(String::from),
        ],
        0..20,
    )
    .prop_map(|v| v.concat())
}

fn escape_set() -> impl Strategy<Value = EscapeSet> {
    prop_oneof![
        prop::sample::select(vec![
            EscapeSet::MINIMAL,
            EscapeSet::ASCII_ONLY,
            EscapeSet::ALL,
            EscapeSet::SERIALIZE_TEXT,
            EscapeSet::SERIALIZE_ATTRIBUTE,
            EscapeSet::UNQUOTED_ATTRIBUTE,
        ]),
        (any::<u128>(), any::<bool>(), any::<bool>()).prop_map(|(m, nbsp, non_ascii)| {
            (0u8..128)
                .filter(|b| m >> b & 1 == 1)
                .fold(EscapeSet::NONE, |s, b| s.with_ascii(b))
                .with_nbsp(nbsp)
                .with_non_ascii(non_ascii)
        }),
    ]
}

fn encode_options() -> impl Strategy<Value = EncodeOptions> {
    (
        escape_set(),
        prop::sample::select(vec![Names::None, Names::Basic, Names::All]),
        prop::sample::select(vec![Numeric::Decimal, Numeric::Hex]),
        any::<bool>(),
        0u8..12,
    )
        .prop_map(|(e, n, num, up, w)| {
            EncodeOptions::DEFAULT
                .escape(e)
                .names(n)
                .numeric(num)
                .hex_uppercase(up)
                .hex_min_digits(w)
        })
}

fn context() -> impl Strategy<Value = Context> {
    prop::sample::select(vec![Context::Text, Context::Attribute])
}

/// The input must not contain characters the set escapes but a numeric
/// reference can't carry, nor an unescaped `&` (which could join the text
/// after it into a reference).
fn clean(s: &str, o: &EncodeOptions) -> String {
    s.chars()
        .filter(|&c| !(o.escape.contains(c) && awkward(c)))
        .filter(|&c| c != '&' || o.escape.contains('&'))
        .collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    #[test]
    fn round_trip(s in text(), o in encode_options()) {
        let s = clean(&s, &o);
        let e = encode_with(&s, &o);
        prop_assert_eq!(decode(&e).unwrap(), s.as_str());
        prop_assert_eq!(decode_with(&e, &DecodeOptions::STRICT.attribute()).unwrap(), s.as_str());
    }

    #[test]
    fn encode_entry_points_agree(s in text(), o in encode_options(), cut in any::<prop::sample::Index>()) {
        let whole = encode_with(&s, &o);
        let changes = |c: char| {
            o.escape.contains(c) && !(awkward(c) && o.unrepresentable == Unrepresentable::Literal)
        };
        prop_assert_eq!(matches!(whole, Cow::Borrowed(_)), !s.chars().any(changes));
        let mut a = String::from("^");
        encode_into(&s, &mut a, &o);
        prop_assert_eq!(&a[1..], &*whole);
        prop_assert_eq!(encode_display(&s, &o).to_string(), whole.as_ref());
        // Two chunks at a character boundary.
        let bounds: Vec<usize> = s.char_indices().map(|(i, _)| i).chain([s.len()]).collect();
        let at = bounds[cut.index(bounds.len())];
        let mut b = String::new();
        encode_to(&s[..at], &mut b, &o).unwrap();
        encode_to(&s[at..], &mut b, &o).unwrap();
        prop_assert_eq!(&b, &*whole);
        // Bytes, cut anywhere.
        let at = cut.index(s.len() + 1);
        let mut enc = StreamEncoder::new(o);
        let mut c = String::new();
        enc.push_bytes(&s.as_bytes()[..at], &mut c).unwrap();
        enc.push_bytes(&s.as_bytes()[at..], &mut c).unwrap();
        enc.finish(&mut c).unwrap();
        prop_assert_eq!(&c, &*whole);
    }

    /// The encoder never writes output its own strict decoder rejects.
    #[test]
    fn encoder_output_always_decodes(s in text(), o in encode_options(), replace in any::<bool>()) {
        let u = if replace { Unrepresentable::Replace } else { Unrepresentable::Literal };
        let o = o.unrepresentable(u);
        let e = encode_with(&s, &o);
        prop_assert!(decode(&e).is_ok(), "{:?}", e);
        prop_assert!(decode_with(&e, &DecodeOptions::STRICT.attribute()).is_ok());
        // Lossless with Literal.
        if !replace {
            prop_assert_eq!(decode(&e).unwrap(), s.as_str());
        }
    }

    #[test]
    fn minimal_output_has_no_specials(s in text()) {
        let e = encode_with(&s, &EncodeOptions::DEFAULT);
        prop_assert!(!e.contains(['<', '>', '"', '\'']));
        prop_assert!(encode_with(&s, &EncodeOptions::ASCII_ONLY).is_ascii());
        prop_assert!(encode_with(&s, &EncodeOptions::NAMED).is_ascii());
        let u = encode_with(&s, &EncodeOptions::UNQUOTED_ATTRIBUTE);
        prop_assert!(!u.contains([' ', '\t', '\n', '\x0C', '\r', '"', '\'', '=', '<', '>', '`']));
    }

    #[test]
    fn decoders_never_panic(s in ref_soup(), ctx in context()) {
        let (recovered, errors) = decode_report(&s, ctx);
        let strict = decode_with(&s, &DecodeOptions::STRICT.context(ctx));
        match errors.first() {
            None => prop_assert_eq!(strict.unwrap(), recovered.clone()),
            Some(e) => prop_assert_eq!(strict, Err(Error::from(*e))),
        }
        prop_assert_eq!(decode_with(&s, &DecodeOptions::RECOVER.context(ctx)).unwrap(), recovered.clone());
        prop_assert_eq!(matches!(recovered, Cow::Borrowed(_)), recovered == s);
        for e in &errors {
            prop_assert_eq!(s.as_bytes()[e.offset() as usize], b'&');
            let before = &s[..e.offset() as usize];
            let line = 1 + before.matches("\r\n").count()
                + before.matches('\r').count() - before.matches("\r\n").count()
                + before.matches('\n').count() - before.matches("\r\n").count();
            prop_assert_eq!(e.position().line, line as u64);
        }
        // The other entry points agree.
        let mut into = String::from("^");
        decode_into(&s, &mut into, &DecodeOptions::RECOVER.context(ctx)).unwrap();
        prop_assert_eq!(&into[1..], &*recovered);
        let mut to = String::new();
        decode_to(&s, &mut to, &DecodeOptions::RECOVER.context(ctx)).unwrap();
        prop_assert_eq!(&to, &*recovered);
        let mut to = String::new();
        let mut errs = Vec::new();
        decode_report_to(&s, ctx, &mut to, |e| errs.push(e)).unwrap();
        prop_assert_eq!((&to, &errs), (&recovered.clone().into_owned(), &errors));
        // Text without '&' is unchanged.
        if !s.contains('&') {
            prop_assert_eq!(decode(&s).unwrap(), s.as_str());
        }
    }

    #[test]
    fn stream_matches_slice(s in ref_soup(), ctx in context(), chunk in 1usize..9, cuts in prop::collection::vec(any::<prop::sample::Index>(), 0..6)) {
        let (text, errors) = decode_report(&s, ctx);
        let whole = Ok((text.into_owned(), errors));
        prop_assert_eq!(common::stream_report(s.as_bytes(), ctx, chunk), whole.clone());
        prop_assert_eq!(common::stream_report_str(&s, ctx, chunk), whole.clone());
        // Arbitrary cut points.
        let mut at: Vec<usize> = cuts.iter().map(|i| i.index(s.len() + 1)).collect();
        at.sort_unstable();
        let mut d = StreamDecoder::new(DecodeOptions::RECOVER.context(ctx));
        let mut out = String::new();
        let mut errs = Vec::new();
        let mut prev = 0;
        for &a in at.iter().chain([&s.len()]) {
            d.push_bytes_reporting(&s.as_bytes()[prev..a], &mut out, &mut |e| errs.push(e)).unwrap();
            prev = a;
        }
        d.finish_reporting(&mut out, &mut |e| errs.push(e)).unwrap();
        prop_assert_eq!(Ok((out, errs)), whole.clone());
        prop_assert_eq!(d.position(), utilify_html_entities::Position::START);
        // Strict streaming fails exactly like strict slice decoding.
        let mut d = StreamDecoder::new(DecodeOptions::STRICT.context(ctx));
        let mut out = String::new();
        let r = s.as_bytes().chunks(chunk).try_for_each(|c| d.push_bytes(c, &mut out)).and_then(|()| d.finish(&mut out));
        let slice = decode_with(&s, &DecodeOptions::STRICT.context(ctx));
        match slice {
            Ok(v) => { prop_assert_eq!(r, Ok(())); prop_assert_eq!(out, v.into_owned()); }
            Err(e) => prop_assert_eq!(r, Err(e)),
        }
    }

    #[test]
    fn io_adapters_match(s in ref_soup(), ctx in context(), o in encode_options(), chunk in 1usize..7) {
        let d = DecodeOptions::RECOVER.context(ctx);
        let expected = decode_with(&s, &d).unwrap().into_owned();
        // Reader, read in small pieces.
        let mut r = DecoderReader::new(Chunked(s.as_bytes(), chunk), d);
        let mut got = Vec::new();
        let mut buf = [0u8; 3];
        loop {
            let n = r.read(&mut buf).unwrap();
            if n == 0 { break; }
            got.extend_from_slice(&buf[..n]);
        }
        prop_assert_eq!(String::from_utf8(got).unwrap(), expected.clone());
        // Writer, written in small pieces.
        let mut w = DecoderWriter::new(Vec::new(), d);
        for c in s.as_bytes().chunks(chunk) { w.write_all(c).unwrap(); }
        w.finish().unwrap();
        prop_assert_eq!(String::from_utf8(w.into_inner()).unwrap(), expected);
        let expected = encode_with(&s, &o).into_owned();
        let mut got = String::new();
        EncoderReader::new(Chunked(s.as_bytes(), chunk), o).read_to_string(&mut got).unwrap();
        prop_assert_eq!(&got, &expected);
        let mut w = EncoderWriter::new(Vec::new(), o);
        for c in s.as_bytes().chunks(chunk) { w.write_all(c).unwrap(); }
        w.finish().unwrap();
        prop_assert_eq!(String::from_utf8(w.into_inner()).unwrap(), expected);
    }

    #[test]
    fn bytes_never_panic(b in prop::collection::vec(any::<u8>(), 0..64), chunk in 1usize..5) {
        let valid = std::str::from_utf8(&b).is_ok();
        for o in [DecodeOptions::STRICT, DecodeOptions::RECOVER] {
            let r = decode_bytes(&b, &o);
            if !valid {
                prop_assert_eq!(r.unwrap_err().kind(), ErrorKind::InvalidUtf8);
            }
        }
        // The streaming decoders find the same UTF-8 error at the same offset.
        let slice_err = std::str::from_utf8(&b).err().map(|e| e.valid_up_to() as u64);
        let r = common::stream_report(&b, Context::Text, chunk);
        match (r, slice_err) {
            (Ok(_), None) => {}
            (Err(e), Some(off)) => {
                prop_assert_eq!(e.kind(), ErrorKind::InvalidUtf8);
                prop_assert_eq!(e.position().unwrap().offset, off);
            }
            (r, off) => prop_assert!(false, "{:?} vs {:?}", r, off),
        }
        let mut enc = StreamEncoder::new(EncodeOptions::DEFAULT);
        let mut out = String::new();
        let r = b.chunks(chunk).try_for_each(|c| enc.push_bytes(c, &mut out)).and_then(|()| enc.finish(&mut out));
        match (r, slice_err) {
            (Ok(()), None) => {}
            (Err(e), Some(off)) => prop_assert_eq!(e.position().unwrap().offset, off),
            (r, off) => prop_assert!(false, "{:?} vs {:?}", r, off),
        }
    }
}

/// A reader that returns at most `.1` bytes per call.
struct Chunked<'a>(&'a [u8], usize);

impl Read for Chunked<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.0.len().min(self.1).min(buf.len());
        buf[..n].copy_from_slice(&self.0[..n]);
        self.0 = &self.0[n..];
        Ok(n)
    }
}
