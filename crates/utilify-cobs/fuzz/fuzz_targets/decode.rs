//! Decoding arbitrary bytes never panics, and every slice decoding entry
//! point agrees (Vec, length, slice, in place). When decoding succeeds,
//! re-encoding decodes to the same bytes.
#![no_main]

mod common;

use libfuzzer_sys::fuzz_target;
use utilify_cobs::{decode_in_place, decode_to_slice, decode_with, decoded_len, encode_with};

fuzz_target!(|data: &[u8]| {
    let Some((&sel, enc)) = data.split_first() else {
        return;
    };
    let opts = common::options(sel);
    let r = decode_with(enc, &opts);
    assert_eq!(decoded_len(enc, &opts).ok(), r.as_ref().ok().map(Vec::len));
    let mut buf = vec![0u8; (sel >> 4) as usize];
    if let (Ok(v), Ok(n)) = (&r, decode_to_slice(enc, &mut buf, &opts)) {
        assert_eq!(&buf[..n], &v[..]);
    }
    let mut in_place = enc.to_vec();
    match (&r, decode_in_place(&mut in_place, &opts)) {
        (Ok(v), Ok(n)) => assert_eq!(&in_place[..n], &v[..]),
        (Err(a), Err(b)) => {
            assert_eq!(a, &b);
            assert_eq!(in_place, enc);
        }
        (a, b) => panic!("{a:?} vs {b:?}"),
    }
    match r {
        Ok(raw) => {
            let re = encode_with(&raw, &opts);
            assert_eq!(decode_with(&re, &opts).as_ref(), Ok(&raw));
        }
        Err(e) => assert!(!e.to_string().is_empty()),
    }
});
