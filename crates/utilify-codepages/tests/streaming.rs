//! Chunked conversion equals one-shot conversion: the same text or bytes,
//! the same error at the same stream position, for every page, error
//! policy and split.
#![allow(clippy::panic, clippy::unwrap_used, missing_docs)]
#![cfg(feature = "std")]

use proptest::prelude::*;
use utilify_codepages::{BomHandling, CodePage, Error, OnError, Options};

fn decode_chunked(
    cp: CodePage,
    opts: Options,
    bytes: &[u8],
    cuts: &[usize],
) -> Result<String, Error> {
    let mut d = cp.decoder(opts);
    let mut out = String::new();
    let mut start = 0;
    for &c in cuts {
        let c = c.clamp(start, bytes.len());
        d.decode_to_string(&bytes[start..c], &mut out, false)?;
        start = c;
    }
    d.decode_to_string(&bytes[start..], &mut out, true)?;
    Ok(out)
}

fn encode_chunked(
    cp: CodePage,
    opts: Options,
    text: &str,
    cuts: &[usize],
) -> Result<Vec<u8>, Error> {
    let mut e = cp.encoder(opts);
    let mut out = Vec::new();
    let mut start = 0;
    for &c in cuts {
        let mut c = c.clamp(start, text.len());
        while !text.is_char_boundary(c) {
            c += 1;
        }
        e.encode_to_vec(&text[start..c], &mut out, false)?;
        start = c;
    }
    e.encode_to_vec(&text[start..], &mut out, true)?;
    Ok(out)
}

fn one_shot_decode(cp: CodePage, opts: Options, bytes: &[u8]) -> Result<String, Error> {
    cp.decode(bytes, &opts).map(|c| c.into_owned())
}

fn one_shot_encode(cp: CodePage, opts: Options, text: &str) -> Result<Vec<u8>, Error> {
    cp.encode(text, &opts).map(|c| c.into_owned())
}

const POLICIES: [OnError; 3] = [OnError::Fail, OnError::Replace, OnError::ReplaceWith('#')];

/// Inputs that exercise every decoder's multi-byte and stateful paths.
fn samples(cp: CodePage) -> Vec<Vec<u8>> {
    let texts = [
        "Grüße, 日本語 テキスト ｱｲｳ 한국어 中文 + ~ \\ 😀 €",
        "अआ क्ष ॐ\nকখ\r\nઅ",
        "~{ +- +ZeVnLIqe- \u{1b}$B \u{1b}(J",
    ];
    let mut v: Vec<Vec<u8>> = texts
        .iter()
        .map(|t| cp.encode(t, &Options::REPLACE).unwrap().into_owned())
        .collect();
    v.push(b"\x1b$B$\"\x1b(B\x1b(I1\x1b$)C\x0eGQ\x0f\x1b$)A\x0eVP\x0f~{VP~}~~".to_vec());
    v.push(b"\xEF\xBB\xBF\xFF\xFE\x00\x00\xFE\xFF\x81\x30\x81\x30\x8F\xA1\xA1\x8E\xB1".to_vec());
    v.push(b"+2D0-+3gA- +JjrYPQ-+3gAmOg- +2D0-x+3gA- +2D0-+-+2D0-+!+2D0-".to_vec());
    v.push(b"+AOl- +2D0- +2D3eAA- \xE0\x80 \xF0\x9F\x98 \xEF\xA0\x41\xEF\x42\xF0\xA1".to_vec());
    v.push((0u8..=255).collect());
    v
}

#[test]
fn every_split_of_the_samples() {
    for cp in CodePage::all() {
        for bytes in samples(cp) {
            for on_error in POLICIES {
                for bom in [BomHandling::Keep, BomHandling::Remove, BomHandling::Sniff] {
                    let opts = Options::new().with_on_error(on_error).with_bom(bom);
                    let want = one_shot_decode(cp, opts, &bytes);
                    for cut in 0..=bytes.len() {
                        assert_eq!(
                            decode_chunked(cp, opts, &bytes, &[cut]),
                            want,
                            "{cp} {opts:?} cut {cut}"
                        );
                    }
                    let every: Vec<usize> = (0..bytes.len()).collect();
                    assert_eq!(
                        decode_chunked(cp, opts, &bytes, &every),
                        want,
                        "{cp} {opts:?} bytewise"
                    );
                }
            }
        }
    }
}

#[test]
fn every_split_of_the_texts() {
    let texts = [
        "Grüße, 日本語 テキスト ｱｲｳ 한국어 中文 + ~ \\ 😀 € \u{1b}",
        "अ\u{93C}आ क्\u{200C}ष ॐ\nকখ\r\nઅ\u{901}\u{93C}",
        "Hi Mom -☺-! A≢Α. +\u{2603}x\u{2603}'",
    ];
    for cp in CodePage::all() {
        for text in texts {
            for on_error in [
                OnError::Fail,
                OnError::Replace,
                OnError::ReplaceWith('\n'),
                OnError::CharRef,
            ] {
                let opts = Options::new().with_on_error(on_error);
                let want = one_shot_encode(cp, opts, text);
                for cut in 0..=text.len() {
                    assert_eq!(
                        encode_chunked(cp, opts, text, &[cut]),
                        want,
                        "{cp} {opts:?} cut {cut}"
                    );
                }
                let every: Vec<usize> = (0..text.len()).collect();
                assert_eq!(
                    encode_chunked(cp, opts, text, &every),
                    want,
                    "{cp} {opts:?} charwise"
                );
            }
        }
    }
}

/// A decoder that failed keeps failing until it is reset; one that
/// finished a stream starts over.
#[test]
fn errors_are_sticky_and_last_resets() {
    let cp = CodePage::new(65001).unwrap();
    let mut d = cp.decoder(Options::STRICT);
    let mut out = String::new();
    d.decode_to_string(b"ab", &mut out, false).unwrap();
    let e = d.decode_to_string(b"\xFF", &mut out, false).unwrap_err();
    assert_eq!(
        e,
        Error::Undecodable {
            code_page: 65001,
            position: 2,
            length: 1
        }
    );
    assert_eq!(d.decode_to_string(b"ok", &mut out, true), Err(e));
    d.reset();
    d.decode_to_string(b"ok", &mut out, true).unwrap();
    assert_eq!(d.position(), 0);
    d.decode_to_string(b"\xFF", &mut out, true).unwrap_err();

    let mut e = CodePage::new(20127).unwrap().encoder(Options::STRICT);
    let mut bytes = Vec::new();
    let err = e.encode_to_vec("abé", &mut bytes, false).unwrap_err();
    assert_eq!(err.position(), Some(2));
    assert_eq!(e.encode_to_vec("x", &mut bytes, true), Err(err));
}

/// Positions are stream offsets across chunks.
#[test]
fn positions_are_stream_offsets() {
    let cp = CodePage::new(65001).unwrap();
    let mut d = cp.decoder(Options::STRICT);
    let mut out = String::new();
    d.decode_to_string(b"abc\xE2\x82", &mut out, false).unwrap();
    assert_eq!(d.position(), 3);
    let e = d.decode_to_string(b"x", &mut out, true).unwrap_err();
    assert_eq!(
        e,
        Error::Undecodable {
            code_page: 65001,
            position: 3,
            length: 2
        }
    );
    assert_eq!(out, "abc");
}

fn page() -> impl Strategy<Value = CodePage> {
    let all: Vec<CodePage> = CodePage::all().collect();
    (0..all.len()).prop_map(move |i| all[i])
}

fn policy() -> impl Strategy<Value = Options> {
    (0..3usize, 0..3usize).prop_map(|(e, b)| {
        Options::new()
            .with_on_error([OnError::Fail, OnError::Replace, OnError::CharRef][e])
            .with_bom([BomHandling::Keep, BomHandling::Remove, BomHandling::Sniff][b])
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(3000))]

    #[test]
    fn random_chunks_decode(cp in page(), opts in policy(), bytes in proptest::collection::vec(any::<u8>(), 0..80), cuts in proptest::collection::vec(0usize..80, 0..6)) {
        let mut cuts = cuts;
        cuts.sort_unstable();
        prop_assert_eq!(decode_chunked(cp, opts, &bytes, &cuts), one_shot_decode(cp, opts, &bytes));
    }

    #[test]
    fn random_chunks_encode(cp in page(), opts in policy(), text in "\\PC{0,24}", cuts in proptest::collection::vec(0usize..100, 0..6)) {
        let mut cuts = cuts;
        cuts.sort_unstable();
        prop_assert_eq!(encode_chunked(cp, opts, &text, &cuts), one_shot_encode(cp, opts, &text));
    }

    /// Bytes from the page's own encoder, chunked: the decoder sees real
    /// multi-byte and shifted sequences split anywhere.
    #[test]
    fn random_chunks_of_encoded_text(cp in page(), text in "\\PC{0,24}", cuts in proptest::collection::vec(0usize..100, 0..6)) {
        let bytes = cp.encode(&text, &Options::REPLACE).unwrap().into_owned();
        let mut cuts = cuts;
        cuts.sort_unstable();
        prop_assert_eq!(decode_chunked(cp, Options::STRICT, &bytes, &cuts), one_shot_decode(cp, Options::STRICT, &bytes));
    }
}
