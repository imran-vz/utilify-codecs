//! The token reader never panics and agrees with `decode_prefix` on the
//! first object; the tokens it reads rewrite, in the same formats, to the
//! same bytes.
#![no_main]
use libfuzzer_sys::fuzz_target;
use utilify_msgpack::{DecodeOptions, EncodeOptions, TokenReader, TokenWriter};

fuzz_target!(|data: &[u8]| {
    for opts in [
        DecodeOptions::new(),
        DecodeOptions::new()
            .allow_invalid_utf8(true)
            .timestamps(false)
            .max_depth(64),
    ] {
        let mut r = TokenReader::with_options(data, &opts);
        let raw = EncodeOptions::new().allow_invalid_utf8(true).timestamps(false);
        let mut w = TokenWriter::with_options(Vec::new(), &raw).max_depth(opts.depth_limit());
        let mut first = None;
        loop {
            match r.next_token() {
                Ok(Some((format, token))) => {
                    w.write_as(format, token).expect("read tokens rewrite");
                    if r.depth() == 0 && first.is_none() {
                        first = Some(Ok(r.position()));
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    if first.is_none() {
                        first = Some(Err(e));
                    }
                    break;
                }
            }
        }
        let expect = opts.decode_prefix(data).map(|(_, n)| n);
        if !data.is_empty() {
            assert_eq!(first.expect("an outcome"), expect);
        }
        let complete = w.depth() == 0;
        let out = w.into_inner();
        assert_eq!(out[..], data[..out.len()]);
        if complete && r.next_token().is_ok() {
            assert_eq!(out.len(), data.len());
        }
    }
});
