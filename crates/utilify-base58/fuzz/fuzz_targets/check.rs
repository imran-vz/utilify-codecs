//! Base58Check: decoding never panics and agrees across APIs; encoding
//! round-trips.
#![no_main]
use libfuzzer_sys::fuzz_target;
use utilify_base58::Alphabet;

fuzz_target!(|data: &[u8]| {
    for a in [Alphabet::BITCOIN, Alphabet::RIPPLE] {
        let decoded = a.decode_check(data);
        let mut buf = vec![0u8; data.len()];
        match (&decoded, a.decode_check_to_slice(data, &mut buf)) {
            (Ok(v), Ok(n)) => {
                assert_eq!(&buf[..n], &v[..]);
                assert_eq!(a.encode_check(v).as_bytes(), data);
            }
            (Err(e), Err(f)) => assert_eq!(e, &f),
            (l, r) => panic!("disagree: {l:?} vs {r:?}"),
        }
        let text = a.encode_check(data);
        assert_eq!(a.decode_check(&text).as_deref(), Ok(data));
        let mut out = vec![0u8; a.max_encoded_check_len(data.len())];
        let n = a.encode_check_to_slice(data, &mut out).expect("fits");
        assert_eq!(&out[..n], text.as_bytes());
    }
});
