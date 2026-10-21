//! The allocation-free slice APIs agree with the `Vec` / `String` APIs for
//! any output buffer size, and never write past what they report.
#![no_main]

mod common;

use libfuzzer_sys::fuzz_target;
use utilify_base45::{ErrorKind, decoded_len_estimate};

fuzz_target!(|data: &[u8]| {
    let Some((&size, data)) = data.split_first() else {
        return;
    };
    let Some((opts, input)) = common::options(data) else {
        return;
    };
    let size = usize::from(size) * 3;

    // Decoding.
    let full = opts.decode(input);
    if let Ok(v) = &full {
        assert!(v.len() <= decoded_len_estimate(input.len()));
    }
    let mut buf = vec![0u8; size];
    match opts.decode_to_slice(input, &mut buf) {
        Ok(n) => assert_eq!(Ok(&buf[..n]), full.as_deref()),
        Err(e) if e.kind() == ErrorKind::OutputTooSmall => {
            assert!(full.map_or(true, |f| f.len() > size));
        }
        Err(e) => assert_eq!(Err(e), full),
    }
    let mut exact = vec![0u8; decoded_len_estimate(input.len())];
    let r = opts
        .decode_to_slice(input, &mut exact)
        .map(|n| exact[..n].to_vec());
    assert_eq!(r, opts.decode(input));

    // Encoding.
    let s = opts.encode(input);
    assert_eq!(opts.encoded_byte_len(input), Some(s.len()));
    let mut out = vec![0u8; size];
    match opts.encode_to_slice(input, &mut out) {
        Ok(n) => assert_eq!(&out[..n], s.as_bytes()),
        Err(e) => {
            assert_eq!(e.kind(), ErrorKind::OutputTooSmall);
            assert!(s.len() > size);
            assert!(e.position() < input.len());
        }
    }
    assert_eq!(opts.display(input).to_string(), s);
});
