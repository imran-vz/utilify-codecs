#![no_main]
//! decode(encode(x)) == x under every combination of options, through every
//! slice entry point.

use libfuzzer_sys::fuzz_target;
use utilify_base92::{
    Base92Display, Options, decode_into, decode_to_slice, decode_with, encode_to_slice,
    encode_with, encoded_len,
};

fuzz_target!(|data: &[u8]| {
    for i in 0..8 {
        let opts = Options::SPEC
            .empty_marker(i & 1 == 0)
            .strict(i & 2 == 0)
            .ignore_whitespace(i & 4 != 0);
        let s = encode_with(data, opts);
        assert_eq!(Some(s.len()), encoded_len(data.len(), opts));
        assert_eq!(Base92Display::with_options(data, opts).to_string(), s);
        let mut buf = vec![0u8; s.len()];
        assert_eq!(encode_to_slice(data, &mut buf, opts), Ok(s.len()));
        assert_eq!(buf, s.as_bytes());
        assert_eq!(decode_with(&s, opts).ok().as_deref(), Some(data));
        let mut v = vec![1, 2];
        assert_eq!(decode_into(&s, &mut v, opts), Ok(data.len()));
        assert_eq!(&v[2..], data);
        let mut out = vec![0u8; data.len()];
        assert_eq!(decode_to_slice(&s, &mut out, opts), Ok(data.len()));
        assert_eq!(out, data);
    }
});
