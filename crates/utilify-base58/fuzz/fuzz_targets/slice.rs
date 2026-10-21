//! The allocation-free `_to_slice` APIs agree with the allocating ones for
//! every buffer size, in both directions, and never panic.
#![no_main]
use libfuzzer_sys::fuzz_target;
use utilify_base58::{Alphabet, DecodeErrorKind};

fuzz_target!(|data: &[u8]| {
    let Some((&size, rest)) = data.split_first() else {
        return;
    };
    let wide: String = ('α'..='ω')
        .chain('a'..='z')
        .chain('😀'..)
        .take(58)
        .collect();
    let wide = Alphabet::new(&wide).expect("58 distinct symbols");
    for a in [Alphabet::BITCOIN, Alphabet::RIPPLE, wide] {
        // Encode `rest` into a buffer of a fuzzed size around the exact one.
        let text = a.encode(rest);
        let len = (text.len() + usize::from(size % 8)).saturating_sub(4);
        let mut buf = vec![0u8; len];
        match a.encode_to_slice(rest, &mut buf) {
            Ok(n) => assert_eq!(&buf[..n], text.as_bytes()),
            Err(_) => assert!(len < text.len()),
        }
        // Decode `rest` as text into a buffer of a fuzzed size.
        let full = a.decode(rest);
        let mut out = vec![0u8; usize::from(size)];
        match (a.decode_to_slice(rest, &mut out), full) {
            (Ok(n), Ok(v)) => assert_eq!(&out[..n], &v[..]),
            (Err(e), Err(f)) => assert_eq!(e, f),
            (Err(e), Ok(v)) => {
                assert_eq!(e.kind(), DecodeErrorKind::BufferTooSmall);
                assert!(v.len() > out.len());
            }
            (Ok(_), Err(f)) => panic!("slice accepted what decode rejected: {f}"),
        }
        // Valid text built from the bytes always decodes into its exact size.
        let mapped: String = rest
            .iter()
            .map(|&b| a.symbols()[usize::from(b % 58)])
            .collect();
        let bytes = a.decode(&mapped).expect("all symbols valid");
        let mut exact = vec![0u8; bytes.len()];
        assert_eq!(a.decode_to_slice(&mapped, &mut exact), Ok(bytes.len()));
        assert_eq!(exact, bytes);
    }
});
