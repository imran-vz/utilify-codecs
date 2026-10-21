//! `decode(encode(x)) == x` under every option combination, the output
//! contains no zero byte (apart from the delimiter), the length helpers,
//! slice API and incremental `Encoder` agree.
#![no_main]

mod common;

use libfuzzer_sys::fuzz_target;
use utilify_cobs::{
    Encoder, decode_with, encode_to_slice, encode_with, encoded_len, max_encoded_len,
};

fuzz_target!(|data: &[u8]| {
    let Some((&sel, raw)) = data.split_first() else {
        return;
    };
    let opts = common::options(sel);
    let enc = encode_with(raw, &opts);
    assert!(enc.len() <= max_encoded_len(raw.len(), &opts));
    assert_eq!(encoded_len(raw, &opts), enc.len());
    let body = if opts.has_delimiter() {
        assert_eq!(enc.last(), Some(&0));
        &enc[..enc.len() - 1]
    } else {
        &enc[..]
    };
    assert!(!body.contains(&0));
    let mut buf = vec![0u8; enc.len()];
    assert_eq!(encode_to_slice(raw, &mut buf, &opts), Ok(enc.len()));
    assert_eq!(buf, enc);
    assert_eq!(decode_with(&enc, &opts).as_deref(), Ok(raw));

    // Incremental encoder, fed in chunks chosen by the input itself.
    let mut out = Vec::new();
    let mut sink = |b: &[u8]| -> Result<(), utilify_cobs::Error> {
        out.extend_from_slice(b);
        Ok(())
    };
    let mut e = Encoder::new(opts);
    let sizes = common::chunks(&raw[..raw.len().min(8)]);
    let mut rest = raw;
    let mut i = 0;
    while !rest.is_empty() {
        let n = sizes[i % sizes.len()].min(rest.len());
        i += 1;
        e.encode(&rest[..n], &mut sink).1.unwrap();
        rest = &rest[n..];
    }
    e.finish(&mut sink).unwrap();
    assert_eq!(out, enc);
});
