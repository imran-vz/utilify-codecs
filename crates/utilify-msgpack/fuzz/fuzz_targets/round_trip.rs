//! For any decodable input, encode(decode(x)) is canonical: decoding and
//! encoding it again gives the same bytes, never longer than the input.
#![no_main]
use libfuzzer_sys::fuzz_target;
use utilify_msgpack::{DecodeOptions, EncodeOptions};

fuzz_target!(|data: &[u8]| {
    let opts = DecodeOptions::new().allow_invalid_utf8(true);
    if let Ok(v) = opts.decode(data) {
        let raw = EncodeOptions::new().allow_invalid_utf8(true);
        let once = raw.encode(&v).expect("encode");
        assert!(once.len() <= data.len(), "smallest form is never longer");
        let again = raw
            .encode(&opts.decode(&once).expect("re-decode"))
            .expect("encode");
        assert_eq!(once, again);
    }
});
