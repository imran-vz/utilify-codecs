//! The stream decoder, with the input cut into arbitrary chunks (bytes and
//! str), agrees with the slice decoder: output, every error and its
//! position, strict failures and UTF-8 errors.
#![no_main]

use libfuzzer_sys::fuzz_target;
use utilify_html_entities::{
    Context, DecodeOptions, ErrorKind, StreamDecoder, decode_report, decode_with,
};

fuzz_target!(|data: &[u8]| {
    let Some((&sel, input)) = data.split_first() else {
        return;
    };
    let ctx = if sel & 1 == 0 {
        Context::Text
    } else {
        Context::Attribute
    };
    // Chunk sizes cycle through a pattern derived from `sel`.
    let sizes = [
        1 + usize::from(sel >> 5),
        1,
        2 + usize::from((sel >> 1) & 0x0F),
    ];
    let mut chunks = Vec::new();
    let mut at = 0;
    let mut k = 0;
    while at < input.len() {
        let n = sizes[k % 3].min(input.len() - at);
        chunks.push(&input[at..at + n]);
        at += n;
        k += 1;
    }

    let mut d = StreamDecoder::new(DecodeOptions::RECOVER.context(ctx));
    let mut out = String::new();
    let mut errs = Vec::new();
    let mut r = Ok(());
    for c in &chunks {
        r = d.push_bytes_reporting(c, &mut out, &mut |e| errs.push(e));
        if r.is_err() {
            break;
        }
    }
    if r.is_ok() {
        r = d.finish_reporting(&mut out, &mut |e| errs.push(e));
    }
    let s = match std::str::from_utf8(input) {
        Ok(s) => s,
        Err(e) => {
            let err = r.unwrap_err();
            assert_eq!(err.kind(), ErrorKind::InvalidUtf8);
            assert_eq!(err.position().unwrap().offset, e.valid_up_to() as u64);
            return;
        }
    };
    r.unwrap();
    let (text, errors) = decode_report(s, ctx);
    assert_eq!(out, text);
    assert_eq!(errs, errors);

    // Strict.
    let mut d = StreamDecoder::new(DecodeOptions::STRICT.context(ctx));
    let mut out = String::new();
    let r = chunks
        .iter()
        .try_for_each(|c| d.push_bytes(c, &mut out))
        .and_then(|()| d.finish(&mut out));
    match decode_with(s, &DecodeOptions::STRICT.context(ctx)) {
        Ok(v) => {
            assert_eq!(r, Ok(()));
            assert_eq!(out, v);
        }
        Err(e) => assert_eq!(r, Err(e)),
    }

    // &str chunks at character boundaries.
    let mut d = StreamDecoder::new(DecodeOptions::RECOVER.context(ctx));
    let mut out = String::new();
    let mut errs = Vec::new();
    let mut prev = 0;
    for (i, _) in s.char_indices().step_by(sizes[0]) {
        d.push_reporting(&s[prev..i], &mut out, &mut |e| errs.push(e))
            .unwrap();
        prev = i;
    }
    d.push_reporting(&s[prev..], &mut out, &mut |e| errs.push(e))
        .unwrap();
    d.finish_reporting(&mut out, &mut |e| errs.push(e)).unwrap();
    assert_eq!((out.as_str(), &errs), (&*text, &errors));
});
