//! The std::io adapters, with short reads and writes, agree with the slice
//! APIs for decoding and encoding.
#![no_main]

use std::io::{Read, Write};

use libfuzzer_sys::fuzz_target;
use utilify_html_entities::{
    Context, DecodeOptions, EncodeOptions, StreamEncoder, decode_with, encode_with,
    io::{DecoderReader, DecoderWriter, EncoderReader, EncoderWriter},
};

/// Returns at most `.1` bytes per read.
struct Chunked<'a>(&'a [u8], usize);

impl Read for Chunked<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.0.len().min(self.1).min(buf.len());
        buf[..n].copy_from_slice(&self.0[..n]);
        self.0 = &self.0[n..];
        Ok(n)
    }
}

fn read_all(mut r: impl Read, step: usize) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut buf = vec![0; step];
    loop {
        let n = r.read(&mut buf)?;
        if n == 0 {
            return Ok(out);
        }
        out.extend_from_slice(&buf[..n]);
    }
}

fuzz_target!(|data: &[u8]| {
    let Some((&sel, input)) = data.split_first() else {
        return;
    };
    let step = 1 + usize::from(sel & 7);
    let ctx = if sel & 8 == 0 {
        Context::Text
    } else {
        Context::Attribute
    };
    let d = if sel & 16 == 0 {
        DecodeOptions::RECOVER
    } else {
        DecodeOptions::STRICT
    }
    .context(ctx);
    let e = [
        EncodeOptions::MINIMAL,
        EncodeOptions::ASCII_ONLY,
        EncodeOptions::NAMED,
        EncodeOptions::UNQUOTED_ATTRIBUTE,
    ][usize::from(sel >> 6)];

    let valid = std::str::from_utf8(input).ok();
    let want_d = valid.map(|s| decode_with(s, &d).map(|c| c.into_owned()));
    let want_e = valid.map(|s| encode_with(s, &e).into_owned());

    let got = read_all(DecoderReader::new(Chunked(input, step), d), step + 1);
    match (&want_d, got) {
        (Some(Ok(w)), Ok(g)) => assert_eq!(w.as_bytes(), &g[..]),
        (Some(Ok(_)), Err(err)) => panic!("{err}"),
        (_, Ok(_)) => panic!("expected an error"),
        (_, Err(_)) => {}
    }
    let mut w = DecoderWriter::new(Vec::new(), d);
    let r = input
        .chunks(step)
        .try_for_each(|c| w.write_all(c))
        .and_then(|()| w.finish());
    match (&want_d, r) {
        (Some(Ok(want)), Ok(())) => assert_eq!(want.as_bytes(), &w.into_inner()[..]),
        (Some(Ok(_)), Err(err)) => panic!("{err}"),
        (_, Ok(())) => panic!("expected an error"),
        (_, Err(_)) => {}
    }

    let got = read_all(EncoderReader::new(Chunked(input, step), e), step + 2);
    match (&want_e, got) {
        (Some(want), Ok(g)) => assert_eq!(want.as_bytes(), &g[..]),
        (Some(_), Err(err)) => panic!("{err}"),
        (None, Ok(_)) => panic!("expected an error"),
        (None, Err(_)) => {}
    }
    let mut w = EncoderWriter::new(Vec::new(), e);
    let r = input
        .chunks(step)
        .try_for_each(|c| w.write_all(c))
        .and_then(|()| w.finish());
    match (&want_e, r) {
        (Some(want), Ok(())) => assert_eq!(want.as_bytes(), &w.into_inner()[..]),
        (Some(_), Err(err)) => panic!("{err}"),
        (None, Ok(())) => panic!("expected an error"),
        (None, Err(_)) => {}
    }
    let mut enc = StreamEncoder::new(e);
    let mut out = String::new();
    let r = input
        .chunks(step)
        .try_for_each(|c| enc.push_bytes(c, &mut out))
        .and_then(|()| enc.finish(&mut out));
    assert_eq!(r.is_ok(), valid.is_some());
    if let Some(want) = &want_e {
        assert_eq!(&out, want);
    }
});
